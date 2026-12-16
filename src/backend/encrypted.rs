//! Encrypted chats in the app: this computer's device keys, registering it as
//! a device of the account, one connection to the encrypted-chat server kept
//! up with reconnects, and turning that server's messages into the UI's.
//!
//! The server keeps no history of encrypted chats, so their messages are kept
//! on this computer (`store::save_e2ee_history`). Only messages that arrive
//! after this computer was set up can be read.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use super::media::EncryptedAccess;
use super::{Backend, Internal, backoff, store};
use crate::e2ee::binary::{GROUP_SERVER, Jid, MESSENGER_SERVER};
use crate::e2ee::client::{Client, DisconnectReason, Event, LoginInfo, Sent, SharedStore};
use anyhow::Context as _;

use super::media;
use crate::e2ee::convert::{Content, Draft, Incoming, MediaDetails, MessageRef, OutgoingMedia};
use crate::e2ee::media::{self as e2ee_media, MediaError, MediaKind};
use crate::e2ee::register::{self, Account, RegisterError};
use crate::e2ee::stanza::MessageInfo;
use crate::e2ee::store::{DeviceKeys, DeviceStore, StoreError};
use crate::model::{
    AttachmentKind, AttachmentSummary, ChatMessage, EncryptionState, ReplyTo, ThreadKey, UiEvent,
};
use crate::proto::http::HttpClient;
use crate::proto::http::config::PageConfig;

/// Changes to the device store are written this long after the first one.
const DEVICE_SAVE_DELAY: Duration = Duration::from_secs(1);
/// Changed chats are written this long after the first change.
const HISTORY_SAVE_DELAY: Duration = Duration::from_secs(2);
/// Messenger web's app id, used if the page does not give one.
const MESSENGER_WEB_APP_ID: i64 = 2_220_391_788_200_892;
/// Read receipts name at most this many messages.
const MAX_READ_IDS: usize = 50;

/// Shown for a message this computer could not decrypt.
pub(super) const UNDECRYPTABLE_TEXT: &str = "This encrypted message couldn't be read on this \
     computer. It may have been sent before this computer was set up for encrypted chats.";

/// What the Messenger page gives to start encrypted chats.
#[derive(Clone)]
pub(super) struct Seed {
    fbid: String,
    app_id: i64,
    cat: String,
    cat_expiry: i64,
    client_revision: u32,
    url: String,
    origin: String,
}

impl Seed {
    pub(super) fn from_page(page: &PageConfig, http: &HttpClient) -> Self {
        let init = &page.messenger_web_init;
        let app_id = [init.app_id, page.app_id.parse().unwrap_or(0)]
            .into_iter()
            .find(|&id| id > 0)
            .unwrap_or(MESSENGER_WEB_APP_ID);
        let revision = [page.site.client_revision, page.site.spin_r]
            .into_iter()
            .find(|&r| r > 0)
            .unwrap_or(0);
        Self {
            fbid: page.user_id.to_string(),
            app_id,
            cat: init.crypto_auth_token.clone(),
            cat_expiry: init.crypto_auth_token_expiration,
            client_revision: u32::try_from(revision).unwrap_or(0),
            url: http.endpoints().e2ee_ws_url.clone(),
            origin: http.endpoints().base.clone(),
        }
    }
}

/// What the encrypted-chat task tells the backend loop.
pub(super) enum Update {
    State(EncryptionState),
    /// Connected (with the client to send through) or not.
    Client(Option<Client>),
    /// The kept messages of every encrypted chat, read from disk; `generation`
    /// is the files' generation at that time (see `store::e2ee_generation`).
    History {
        chats: Vec<(ThreadKey, Vec<ChatMessage>)>,
        generation: u64,
    },
    Event(Box<Event>),
}

/// The device store the task opened, and the files' generation.
type DeviceSlot = Arc<OnceLock<(SharedStore, u64)>>;

/// The encrypted-chat connection of a session; stopped when dropped.
pub(super) struct Encrypted {
    task: JoinHandle<()>,
    retry: Arc<Notify>,
    client: Option<Client>,
    device: DeviceSlot,
    /// Messenger's web origin, sent to the media servers.
    origin: String,
}

impl Encrypted {
    pub(super) fn start(
        seed: Seed,
        http: HttpClient,
        out: mpsc::UnboundedSender<Internal>,
    ) -> Self {
        let retry = Arc::new(Notify::new());
        let device = DeviceSlot::default();
        let origin = seed.origin.clone();
        let task = tokio::spawn(run(seed, http, out, retry.clone(), device.clone()));
        Self {
            task,
            retry,
            client: None,
            device,
            origin,
        }
    }

    /// Reconnect now instead of waiting.
    pub(super) fn retry(&self) {
        self.retry.notify_one();
    }
}

impl Drop for Encrypted {
    fn drop(&mut self) {
        // The task's own copy of the client closes the connection as it ends.
        self.task.abort();
        // Write what the task had not saved yet: a lost session step would make
        // our next messages look like repeats to the people we write to.
        if let Some((device, generation)) = self.device.get() {
            let json = device.lock().expect("device store lock").to_json();
            if let Err(e) = store::save_e2ee_device(*generation, &json) {
                tracing::warn!(
                    error = format!("{e:#}"),
                    "could not save the encryption keys"
                );
            }
        }
    }
}

/// Closes the connection when the task ends, however it ends.
struct CloseOnDrop(Client);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        let client = self.0.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move { client.close().await });
        }
    }
}

/// Encrypted chats changed in memory and not yet written to disk.
#[derive(Default)]
pub(super) struct Kept {
    /// The files' generation once the kept messages are loaded: nothing is
    /// written before that, or the chats' older messages would be lost.
    generation: Option<u64>,
    dirty: HashSet<ThreadKey>,
    save_scheduled: bool,
}

struct Cat {
    token: String,
    /// Unix seconds; 0 when unknown.
    expiry: i64,
}

/// Why a connection ended.
enum End {
    Retry(String),
    /// The token was refused: get a new one first.
    NewToken(String),
    /// This computer is no longer a device of the account.
    LoggedOut(String),
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn describe(reason: &DisconnectReason) -> String {
    match reason {
        DisconnectReason::Connection(e) => e.clone(),
        DisconnectReason::Failure { code, message } if message.is_empty() => {
            format!("the server refused the connection ({code})")
        }
        DisconnectReason::Failure { code, message } => {
            format!("the server refused the connection ({code}: {message})")
        }
        DisconnectReason::StreamError(e) => format!("stream error ({e})"),
        DisconnectReason::KeepaliveTimeout => "the server stopped answering".into(),
        DisconnectReason::Closed => "closed".into(),
    }
}

fn end_of(reason: &DisconnectReason) -> End {
    let text = describe(reason);
    if reason.cat_invalid() {
        End::NewToken(text)
    } else if reason.logged_out() {
        End::LoggedOut(text)
    } else {
        End::Retry(text)
    }
}

/// The device store for `fbid` (new keys if there is none, or it belongs to
/// another account) and the kept messages. Returns the files' generation too.
#[allow(clippy::type_complexity)]
fn open(fbid: &str) -> anyhow::Result<(DeviceStore, Vec<(ThreadKey, Vec<ChatMessage>)>, u64)> {
    let existing = match store::load_e2ee_device()? {
        Some(json) => match DeviceStore::from_json(&json) {
            Ok(s) if s.fbid == fbid => Some(s),
            Ok(_) => {
                tracing::info!("encrypted chat keys belong to another account: starting over");
                None
            }
            Err(e @ StoreError::Version) => return Err(e.into()),
            Err(e) => {
                tracing::warn!(error = %e, "unreadable encrypted chat keys: starting over");
                None
            }
        },
        None => None,
    };
    let device = match existing {
        Some(d) => d,
        None => {
            // Another account's keys and messages go.
            store::delete_e2ee()?;
            let d = DeviceStore::new(fbid, DeviceKeys::generate());
            store::save_e2ee_device(store::e2ee_generation(), &d.to_json())?;
            d
        }
    };
    let generation = store::e2ee_generation();
    let mut history = Vec::new();
    for (thread, json) in store::load_e2ee_history()? {
        match serde_json::from_str::<Vec<ChatMessage>>(&json) {
            Ok(msgs) => history.push((thread, msgs)),
            Err(e) => tracing::warn!(thread, error = %e, "unreadable kept messages"),
        }
    }
    Ok((device, history, generation))
}

async fn save_device(store: &SharedStore, generation: u64) {
    let json = store.lock().expect("device store lock").to_json();
    let saved =
        tokio::task::spawn_blocking(move || store::save_e2ee_device(generation, &json)).await;
    match saved {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(
            error = format!("{e:#}"),
            "could not save the encryption keys"
        ),
        Err(e) => tracing::warn!(error = %e, "could not save the encryption keys"),
    }
}

/// Set up this computer, then keep it connected until the task is aborted.
async fn run(
    seed: Seed,
    http: HttpClient,
    out: mpsc::UnboundedSender<Internal>,
    retry: Arc<Notify>,
    slot: DeviceSlot,
) {
    let send = |u: Update| {
        let _ = out.send(Internal::Encrypted(u));
    };
    send(Update::State(EncryptionState::Starting));
    let fbid = seed.fbid.clone();
    let opened = tokio::task::spawn_blocking(move || open(&fbid)).await;
    let (device, chats, generation) = match opened {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            tracing::warn!(error = format!("{e:#}"), "encrypted chats could not start");
            send(Update::State(EncryptionState::Failed(format!("{e:#}"))));
            return;
        }
        Err(e) => {
            send(Update::State(EncryptionState::Failed(e.to_string())));
            return;
        }
    };
    send(Update::History { chats, generation });
    let store: SharedStore = Arc::new(Mutex::new(device));
    let _ = slot.set((store.clone(), generation));
    let mut cat = Cat {
        token: seed.cat.clone(),
        expiry: seed.cat_expiry,
    };
    let mut attempt = 0u32;
    // Set after registering again because the server logged this device out;
    // a second logout in a row stops trying.
    let mut new_device = false;
    loop {
        let (end, connected) = connect_once(&seed, &http, &store, &mut cat, generation, &out).await;
        send(Update::Client(None));
        save_device(&store, generation).await;
        if connected {
            attempt = 0;
            new_device = false;
        }
        attempt += 1;
        let error = match end {
            End::Retry(e) => e,
            End::NewToken(e) => {
                cat.token.clear();
                e
            }
            End::LoggedOut(e) => {
                if new_device {
                    send(Update::State(EncryptionState::Failed(format!(
                        "this computer was signed out of encrypted chats ({e})"
                    ))));
                    return;
                }
                tracing::warn!(error = %e, "this device was logged out of encrypted chats: registering again");
                new_device = true;
                *store.lock().expect("device store lock") =
                    DeviceStore::new(&seed.fbid, DeviceKeys::generate());
                save_device(&store, generation).await;
                continue;
            }
        };
        tracing::warn!(error = %error, attempt, "encrypted chats disconnected");
        send(Update::State(if attempt <= 1 {
            EncryptionState::Starting
        } else {
            EncryptionState::Failed(error)
        }));
        tokio::select! {
            _ = tokio::time::sleep(backoff(attempt)) => {},
            _ = retry.notified() => {},
        }
    }
}

/// Make sure the token is fresh and this computer is registered, connect, and
/// pass events on until the connection ends. Also says whether it got as far
/// as logging in.
async fn connect_once(
    seed: &Seed,
    http: &HttpClient,
    store: &SharedStore,
    cat: &mut Cat,
    generation: u64,
    out: &mpsc::UnboundedSender<Internal>,
) -> (End, bool) {
    let send = |u: Update| {
        let _ = out.send(Internal::Encrypted(u));
    };
    let stale = cat.token.is_empty() || (cat.expiry > 0 && cat.expiry <= now_secs() + 60);
    if stale && let Err(e) = refresh(http, cat).await {
        return (End::Retry(e), false);
    }
    let registered = store
        .lock()
        .expect("device store lock")
        .wa_device_id
        .is_some();
    if !registered {
        if let Err(end) = register_device(seed, http, store, cat).await {
            return (end, false);
        }
        save_device(store, generation).await;
    }

    let (tx, mut rx) = mpsc::unbounded_channel();
    let login = LoginInfo {
        fbid: seed.fbid.clone(),
        cat: cat.token.clone(),
        client_revision: seed.client_revision,
        url: seed.url.clone(),
        origin: seed.origin.clone(),
    };
    let client = match Client::connect(&login, store.clone(), tx).await {
        Ok(c) => CloseOnDrop(c),
        Err(e) => return (End::Retry(e.to_string()), false),
    };
    let mut connected = false;
    let mut save_at: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                None => return (End::Retry("the connection closed".into()), connected),
                Some(Event::Connected) => {
                    tracing::info!(jid = %client.0.own_jid(), "encrypted chats connected");
                    connected = true;
                    send(Update::Client(Some(client.0.clone())));
                    send(Update::State(EncryptionState::Ready));
                }
                Some(Event::StoreChanged) => {
                    save_at.get_or_insert_with(|| tokio::time::Instant::now() + DEVICE_SAVE_DELAY);
                }
                Some(Event::Disconnected(reason)) => return (end_of(&reason), connected),
                Some(ev) => send(Update::Event(Box::new(ev))),
            },
            _ = tokio::time::sleep_until(save_at.unwrap_or_else(tokio::time::Instant::now)),
                if save_at.is_some() =>
            {
                save_at = None;
                save_device(store, generation).await;
            }
        }
    }
}

async fn refresh(http: &HttpClient, cat: &mut Cat) -> Result<(), String> {
    let (token, expiry) = register::refresh_cat(http)
        .await
        .map_err(|e| format!("could not get an encryption token: {e}"))?;
    cat.token = token;
    cat.expiry = expiry;
    Ok(())
}

/// Register this computer as a device of the account (getting a new token
/// once if the current one is refused).
async fn register_device(
    seed: &Seed,
    http: &HttpClient,
    store: &SharedStore,
    cat: &mut Cat,
) -> Result<(), End> {
    let keys = store.lock().expect("device store lock").keys.clone();
    let device_keys = register::DeviceKeys {
        registration_id: keys.registration_id,
        identity_public: &keys.identity_public,
        signed_pre_key_id: keys.signed_pre_key_id,
        signed_pre_key_public: &keys.signed_pre_key_public,
        signed_pre_key_signature: &keys.signed_pre_key_signature,
        device_uuid: &keys.device_uuid,
    };
    let mut refreshed = false;
    loop {
        let account = Account {
            fbid: &seed.fbid,
            cat: &cat.token,
            app_id: seed.app_id,
        };
        match register::register(http, &account, &device_keys).await {
            Ok(device) => {
                tracing::info!(device, "registered this computer for encrypted chats");
                store.lock().expect("device store lock").wa_device_id = Some(device);
                return Ok(());
            }
            Err(RegisterError::Unauthorized) if !refreshed => {
                refreshed = true;
                refresh(http, cat).await.map_err(End::Retry)?;
            }
            Err(e) => return Err(End::Retry(e.to_string())),
        }
    }
}

// ---- Conversion between the encrypted-chat client and the UI ----

/// The chat a JID names: the other person's id for one-to-one chats, the
/// group's id for groups (the same keys Messenger uses for these chats).
pub(super) fn thread_of(chat: &Jid) -> Option<ThreadKey> {
    matches!(chat.server.as_str(), MESSENGER_SERVER | GROUP_SERVER)
        .then(|| chat.user.parse().ok())
        .flatten()
}

pub(super) fn chat_jid(thread: ThreadKey, is_group: bool) -> Jid {
    Jid::new(
        thread.to_string(),
        if is_group {
            GROUP_SERVER
        } else {
            MESSENGER_SERVER
        },
    )
}

/// How a message is named in a reaction, reply, edit or unsend.
pub(super) fn target_of(m: &ChatMessage) -> MessageRef {
    MessageRef {
        id: m.id.clone(),
        sender: format!("{}@{MESSENGER_SERVER}", m.sender_id),
    }
}

fn user_of(jid: &str) -> i64 {
    jid.parse::<Jid>()
        .ok()
        .and_then(|j| j.user.parse().ok())
        .unwrap_or(0)
}

fn media_title(kind: AttachmentKind, voice: bool) -> &'static str {
    match kind {
        _ if voice => "Voice message",
        AttachmentKind::Image => "Photo",
        AttachmentKind::Video => "Video",
        AttachmentKind::Audio => "Audio",
        AttachmentKind::Sticker => "Sticker",
        AttachmentKind::File => "File",
        AttachmentKind::Link | AttachmentKind::Other => "Attachment",
    }
}

/// An encrypted chat's photo, video, voice message or file. Its link is an
/// `e2ee:` link (the file's place and key) that the media loader decrypts;
/// photos and stickers show the file itself as their preview.
pub(super) fn attachment_of(
    kind: AttachmentKind,
    title: String,
    details: &MediaDetails,
) -> AttachmentSummary {
    let link = details.file.as_ref().map(|f| f.to_link());
    let preview = matches!(kind, AttachmentKind::Image | AttachmentKind::Sticker)
        .then(|| link.clone())
        .flatten();
    AttachmentSummary {
        preview_url: preview,
        width: details.width,
        height: details.height,
        duration_ms: i64::from(details.seconds) * 1000,
        ..AttachmentSummary::new(kind, title, link)
    }
}

/// Photos are sent with a thumbnail this big (WhatsApp's own size).
const THUMBNAIL_SIDE: u32 = 100;

/// How a file goes to an encrypted chat, and its MIME type. Only the formats
/// every Messenger app shows go as photos, videos or voice messages; anything
/// else (an MP3, a HEIC photo, a WebM video) goes as a file.
fn outgoing_kind(ftype: media::FileType, voice: bool) -> (MediaKind, &'static str) {
    match ftype.mime {
        _ if voice => (MediaKind::Audio, "audio/ogg; codecs=opus"),
        "image/jpeg" | "image/png" | "image/webp" | "image/gif" => (MediaKind::Image, ftype.mime),
        "video/mp4" => (MediaKind::Video, ftype.mime),
        mime => (MediaKind::Document, mime),
    }
}

/// What an incoming encrypted message does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Action {
    /// A message to show; `is_group` is used if its chat must be created.
    Show {
        message: ChatMessage,
        is_group: bool,
    },
    React {
        thread: ThreadKey,
        target: String,
        actor: i64,
        emoji: String,
    },
    Edit {
        thread: ThreadKey,
        target: String,
        actor: i64,
        text: String,
    },
    Unsend {
        thread: ThreadKey,
        target: String,
        actor: i64,
    },
}

/// Turn a decrypted message into what the app does with it (`me`: our id).
pub(super) fn action_of(info: &MessageInfo, incoming: Incoming, me: i64) -> Option<Action> {
    // Sent from another of our devices: the chat it went to is inside.
    let chat = match &incoming.sent_to {
        Some(dest) if info.from_me => dest.parse::<Jid>().ok()?,
        _ => info.chat.clone(),
    };
    let thread = thread_of(&chat)?;
    let is_group = chat.server == GROUP_SERVER;
    let actor = if info.from_me {
        me
    } else {
        info.sender.user.parse().ok()?
    };
    let mut message = ChatMessage {
        id: info.id.clone(),
        thread,
        sender_id: actor,
        timestamp_ms: info.timestamp * 1000,
        outgoing: info.from_me,
        reply_to: incoming.reply_to.as_ref().map(|r| ReplyTo {
            message_id: r.id.clone(),
            sender_id: user_of(&r.sender),
            sender_name: String::new(),
            text: "Message".into(),
        }),
        ..Default::default()
    };
    match incoming.content? {
        Content::Text(text) => message.text = text,
        Content::Media {
            kind,
            voice,
            caption,
            file_name,
            details,
        } => {
            message.text = caption;
            let kind = if voice { AttachmentKind::Audio } else { kind };
            let title = file_name
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| media_title(kind, voice).to_string());
            message
                .attachments
                .push(attachment_of(kind, title, &details));
        }
        Content::Link { text, url, title } => {
            message.text = if text.is_empty() { url.clone() } else { text };
            let title = if title.is_empty() { url.clone() } else { title };
            message.attachments.push(AttachmentSummary::new(
                AttachmentKind::Link,
                title,
                Some(url),
            ));
        }
        Content::Location {
            name,
            latitude,
            longitude,
        } => {
            message.text = if name.is_empty() {
                "Shared a location".into()
            } else {
                name
            };
            let url = format!(
                "https://www.openstreetmap.org/?mlat={latitude:.6}&mlon={longitude:.6}\
                 #map=16/{latitude:.6}/{longitude:.6}"
            );
            message.attachments.push(AttachmentSummary::new(
                AttachmentKind::Link,
                "Location",
                Some(url),
            ));
        }
        Content::Reaction { target, emoji } => {
            return Some(Action::React {
                thread,
                target: target.id,
                actor,
                emoji,
            });
        }
        Content::Edit { target, text } => {
            return Some(Action::Edit {
                thread,
                target: target.id,
                actor,
                text,
            });
        }
        Content::Revoke { target } => {
            return Some(Action::Unsend {
                thread,
                target: target.id,
                actor,
            });
        }
        Content::Unsupported(what) => {
            message.text = format!("This message ({what}) can't be shown in this app yet.");
        }
    }
    Some(Action::Show { message, is_group })
}

// ---- The backend side ----

impl Backend {
    /// The encrypted-chat client, when connected.
    fn e2ee_client(&self) -> Option<Client> {
        self.session
            .as_ref()
            .and_then(|s| s.encrypted.as_ref())
            .and_then(|e| e.client.clone())
    }

    pub(super) fn is_encrypted(&self, thread: ThreadKey) -> bool {
        self.mapper.thread(thread).is_some_and(|t| t.encrypted)
    }

    fn is_group(&self, thread: ThreadKey) -> bool {
        self.mapper.thread(thread).is_some_and(|t| t.is_group)
    }

    /// The chat to send to, and for groups the members Messenger lists for it
    /// (the encrypted-chat server's own list is preferred when it gives one).
    fn send_target(&self, thread: ThreadKey) -> (Jid, Vec<Jid>) {
        let is_group = self.is_group(thread);
        let members = if is_group {
            self.mapper
                .others_in(thread)
                .into_iter()
                .map(|id| Jid::new(id.to_string(), MESSENGER_SERVER))
                .collect()
        } else {
            Vec::new()
        };
        (chat_jid(thread, is_group), members)
    }

    /// Start encrypted chats for a session that just loaded its page.
    pub(super) fn start_encrypted(&mut self, seed: Seed, http: HttpClient) {
        self.kept = Kept::default();
        let encrypted = Encrypted::start(seed, http, self.internal_tx.clone());
        if let Some(s) = &mut self.session {
            s.encrypted = Some(encrypted);
        }
    }

    /// The client, or `None` after telling the user encrypted chats are offline.
    fn connected_e2ee(&self) -> Option<Client> {
        let client = self.e2ee_client();
        if client.is_none() {
            self.emit(UiEvent::Notice("Encrypted chats are not connected.".into()));
        }
        client
    }

    pub(super) fn on_encrypted(&mut self, update: Update) {
        match update {
            Update::State(state) => self.emit(UiEvent::Encryption(state)),
            Update::Client(client) => {
                if let Some(e) = self.session.as_mut().and_then(|s| s.encrypted.as_mut()) {
                    self.media
                        .set_encrypted(client.clone().map(|client| EncryptedAccess {
                            client,
                            origin: e.origin.clone(),
                        }));
                    e.client = client;
                }
            }
            Update::History { chats, generation } => {
                let mut events = Vec::new();
                for (thread, msgs) in chats {
                    let added = self.mapper.add_kept(thread, msgs);
                    if !added.is_empty() {
                        events.push(UiEvent::MessagesUpserted {
                            thread,
                            messages: added,
                        });
                    }
                }
                self.kept.generation = Some(generation);
                self.emit_all(events);
                if !self.kept.dirty.is_empty() {
                    self.schedule_save();
                }
            }
            Update::Event(ev) => self.on_encrypted_event(*ev),
        }
    }

    fn on_encrypted_event(&mut self, ev: Event) {
        match ev {
            Event::Message { info, message } => {
                if let Some(action) = action_of(&info, *message, self.mapper.me()) {
                    self.apply_action(action);
                }
            }
            Event::Undecryptable { info, error } => {
                tracing::debug!(id = %info.id, %error, "undecryptable encrypted message");
                let Some(thread) = thread_of(&info.chat) else {
                    return;
                };
                if self.mapper.message(thread, &info.id).is_some() {
                    return;
                }
                let sender_id = if info.from_me {
                    self.mapper.me()
                } else {
                    info.sender.user.parse().unwrap_or(0)
                };
                let message = ChatMessage {
                    id: info.id.clone(),
                    thread,
                    sender_id,
                    text: UNDECRYPTABLE_TEXT.into(),
                    timestamp_ms: info.timestamp * 1000,
                    outgoing: info.from_me,
                    ..Default::default()
                };
                self.apply_action(Action::Show {
                    message,
                    is_group: info.is_group,
                });
            }
            Event::Receipt {
                chat,
                sender,
                read,
                timestamp,
                ..
            } => {
                let (true, Some(thread)) = (read, thread_of(&chat)) else {
                    return;
                };
                let user: i64 = sender.user.parse().unwrap_or(0);
                let ev = if user == self.mapper.me() {
                    // Read on another of our devices.
                    self.mapper.mark_read(thread, timestamp * 1000)
                } else {
                    self.mapper.read_by(thread, user, timestamp * 1000)
                };
                if let Some(ev) = ev {
                    self.emit(ev);
                }
            }
            // Handled by the task.
            Event::Connected | Event::Disconnected(_) | Event::StoreChanged => {}
        }
    }

    pub(super) fn apply_action(&mut self, action: Action) {
        match action {
            Action::Show {
                mut message,
                is_group,
            } => {
                let thread = message.thread;
                if let Some(r) = &mut message.reply_to
                    && let Some(quoted) = self.mapper.reply_preview(thread, &r.message_id)
                {
                    *r = quoted;
                }
                let events = self.mapper.put_encrypted(message, is_group);
                self.emit_all(events);
                self.keep(thread);
            }
            Action::React {
                thread,
                target,
                actor,
                emoji,
            } => {
                if let Some(m) = self.mapper.set_reaction_of(thread, &target, actor, &emoji) {
                    self.emit_updated(m);
                }
            }
            Action::Edit {
                thread,
                target,
                actor,
                text,
            } => {
                let allowed = self
                    .mapper
                    .message(thread, &target)
                    .is_some_and(|m| m.sender_id == actor && !m.unsent);
                if allowed
                    && let Some((_, after)) = self.mapper.update_message(thread, &target, |m| {
                        m.text = text;
                        m.edited = true;
                    })
                {
                    self.emit_updated(after);
                }
            }
            Action::Unsend {
                thread,
                target,
                actor,
            } => {
                let allowed = self
                    .mapper
                    .message(thread, &target)
                    .is_some_and(|m| m.sender_id == actor);
                if allowed
                    && let Some((_, after)) =
                        self.mapper.update_message(thread, &target, make_unsent)
                {
                    self.emit_updated(after);
                }
            }
        }
    }

    fn emit_updated(&mut self, m: ChatMessage) {
        let thread = m.thread;
        self.emit(UiEvent::MessagesUpserted {
            thread,
            messages: vec![m],
        });
        self.keep(thread);
    }

    /// An encrypted chat changed: write it to disk soon.
    pub(super) fn keep(&mut self, thread: ThreadKey) {
        if !self.is_encrypted(thread) {
            return;
        }
        self.kept.dirty.insert(thread);
        self.schedule_save();
    }

    fn schedule_save(&mut self) {
        if self.kept.save_scheduled || self.kept.generation.is_none() {
            return;
        }
        self.kept.save_scheduled = true;
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(HISTORY_SAVE_DELAY).await;
            let _ = tx.send(Internal::SaveKept);
        });
    }

    pub(super) fn save_kept(&mut self) {
        self.kept.save_scheduled = false;
        let Some(generation) = self.kept.generation else {
            return;
        };
        let chats: Vec<(ThreadKey, String)> = self
            .kept
            .dirty
            .drain()
            .filter_map(|thread| {
                serde_json::to_string(&self.mapper.messages_of(thread))
                    .ok()
                    .map(|json| (thread, json))
            })
            .collect();
        if chats.is_empty() {
            return;
        }
        tokio::task::spawn_blocking(move || {
            for (thread, json) in chats {
                if let Err(e) = store::save_e2ee_history(generation, thread, &json) {
                    tracing::warn!(
                        thread,
                        error = format!("{e:#}"),
                        "could not keep encrypted messages"
                    );
                }
            }
        });
    }

    /// Logged out: forget the encrypted chats of this computer.
    pub(super) fn forget_encrypted(&mut self) {
        self.kept = Kept::default();
        self.media.set_encrypted(None);
        if let Err(e) = store::delete_e2ee() {
            tracing::warn!(
                error = format!("{e:#}"),
                "could not delete the encrypted chats"
            );
        }
        self.emit(UiEvent::Encryption(EncryptionState::Off));
    }

    pub(super) fn retry_encrypted(&self) {
        if let Some(e) = self.session.as_ref().and_then(|s| s.encrypted.as_ref()) {
            e.retry();
        }
    }

    /// An encrypted chat was opened: tell the others what we read.
    pub(super) fn open_encrypted(&mut self, thread: ThreadKey) {
        let unread = self.mapper.unread_from_others(thread);
        if unread.is_empty() {
            return;
        }
        let read_to = self.mapper.thread(thread).map_or(0, |t| t.last_activity_ms);
        if let Some(ev) = self.mapper.mark_read(thread, read_to) {
            self.emit(ev);
        }
        let Some(client) = self.e2ee_client() else {
            return;
        };
        let is_group = self.is_group(thread);
        let chat = chat_jid(thread, is_group);
        tokio::spawn(async move {
            // One receipt per sender in groups; all at once in one-to-one chats.
            let mut by_sender: Vec<(i64, Vec<String>)> = Vec::new();
            for (sender, id) in unread {
                let key = if is_group { sender } else { 0 };
                match by_sender.iter_mut().find(|(s, _)| *s == key) {
                    Some((_, ids)) => ids.push(id),
                    None => by_sender.push((key, vec![id])),
                }
            }
            for (sender, mut ids) in by_sender {
                if ids.len() > MAX_READ_IDS {
                    ids.drain(..ids.len() - MAX_READ_IDS);
                }
                let sender = (sender != 0).then(|| Jid::new(sender.to_string(), MESSENGER_SERVER));
                if let Err(e) = client.mark_read(&chat, sender.as_ref(), &ids).await {
                    tracing::debug!(thread, error = %e, "encrypted read receipt not sent");
                }
            }
        });
    }

    /// Send a text message to an encrypted chat (its pending copy is shown).
    pub(super) fn send_encrypted_text(
        &mut self,
        thread: ThreadKey,
        otid: String,
        text: String,
        reply_to: Option<String>,
    ) {
        let Some(client) = self.e2ee_client() else {
            let result = Err("Encrypted chats are not connected.".to_string());
            return self.on_internal(Internal::SendDone {
                thread,
                otid,
                result,
            });
        };
        let (chat, members) = self.send_target(thread);
        let reply = reply_to.and_then(|id| self.mapper.message(thread, &id).map(target_of));
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let draft = Draft::Text {
                text: &text,
                reply_to: reply.as_ref(),
            };
            let result = client.send(&chat, &draft, &members).await.map_err(|e| {
                tracing::warn!(thread, error = %e, "sending an encrypted message failed");
                e.to_string()
            });
            let _ = tx.send(Internal::EncryptedSent {
                thread,
                otid,
                result,
                attachment: None,
            });
        });
    }

    /// Encrypt, upload and send a photo, video, voice message or file to an
    /// encrypted chat (its pending copy is already shown). `filename` is the
    /// name the recipient sees; `voice` marks a recorded voice message.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn send_encrypted_file(
        &mut self,
        thread: ThreadKey,
        path: std::path::PathBuf,
        otid: String,
        ftype: media::FileType,
        voice: Option<super::Voice>,
        filename: String,
        title: String,
        reply_to: Option<String>,
    ) {
        let Some(client) = self.e2ee_client() else {
            let result = Err("Encrypted chats are not connected.".to_string());
            return self.on_internal(Internal::SendDone {
                thread,
                otid,
                result,
            });
        };
        let origin = self
            .session
            .as_ref()
            .and_then(|s| s.encrypted.as_ref())
            .map(|e| e.origin.clone())
            .unwrap_or_default();
        let (chat, members) = self.send_target(thread);
        let reply = reply_to.and_then(|id| self.mapper.message(thread, &id).map(target_of));
        let http = self.media.http().clone();
        let progress =
            super::upload_progress(self.ui.clone(), self.ctx.clone(), thread, otid.clone());
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result: anyhow::Result<(Sent, AttachmentSummary)> = async {
                let data = tokio::fs::read(&path).await.context("reading the file")?;
                let (kind, mime) = outgoing_kind(ftype, voice.is_some());
                let seconds = voice.as_ref().map_or(0, |v| {
                    u32::try_from((v.duration_ms + 999) / 1000).unwrap_or(0)
                });
                let generation = store::e2ee_generation();
                let (data, file, dims, thumbnail) = tokio::task::spawn_blocking(move || {
                    let file = e2ee_media::encrypt(&data, kind);
                    let (dims, thumbnail) = if kind == MediaKind::Image {
                        (
                            media::decoded_dimensions(&data),
                            media::jpeg_thumbnail(&data, THUMBNAIL_SIDE),
                        )
                    } else {
                        ((0, 0), None)
                    };
                    (data, file, dims, thumbnail)
                })
                .await?;

                let mut conn = client.media_conn(false).await?;
                let mut uploaded =
                    e2ee_media::upload(&http, &conn, &origin, &file, kind, Some(progress.clone()))
                        .await;
                if let Err(MediaError::Status(401 | 403)) = uploaded {
                    // The token expired early: ask for a new one once.
                    conn = client.media_conn(true).await?;
                    uploaded =
                        e2ee_media::upload(&http, &conn, &origin, &file, kind, Some(progress))
                            .await;
                }
                let uploaded = uploaded?;
                tracing::info!(thread, ?kind, size = data.len(), "encrypted file uploaded");

                let outgoing = OutgoingMedia {
                    kind,
                    direct_path: uploaded.direct_path,
                    object_id: uploaded.object_id,
                    media_key: file.media_key,
                    file_sha256: file.file_sha256,
                    file_enc_sha256: file.file_enc_sha256,
                    file_length: file.file_length,
                    mime: mime.to_string(),
                    file_name: (kind == MediaKind::Document).then(|| filename.clone()),
                    caption: None,
                    width: dims.0,
                    height: dims.1,
                    seconds,
                    thumbnail,
                    key_timestamp: now_secs(),
                };
                let draft = Draft::Media {
                    media: &outgoing,
                    reply_to: reply.as_ref(),
                };
                let sent = client.send(&chat, &draft, &members).await?;

                // Keep our copy where received files go, so the chat does not
                // depend on the original file staying where it was.
                let file_ref = outgoing.file_ref();
                let name = media::encrypted_cache_name(&file_ref);
                tokio::task::spawn_blocking(move || {
                    if let Err(e) = store::save_e2ee_media(generation, &name, &data) {
                        tracing::debug!(error = format!("{e:#}"), "sent file not kept");
                    }
                });
                let shown_kind = match kind {
                    MediaKind::Image | MediaKind::Sticker => AttachmentKind::Image,
                    MediaKind::Video => AttachmentKind::Video,
                    MediaKind::Audio => AttachmentKind::Audio,
                    MediaKind::Document => AttachmentKind::File,
                };
                let details = MediaDetails {
                    file: Some(file_ref),
                    width: dims.0,
                    height: dims.1,
                    seconds,
                };
                let mut attachment = attachment_of(shown_kind, title, &details);
                if let Some(v) = &voice {
                    attachment.duration_ms = v.duration_ms;
                }
                Ok((sent, attachment))
            }
            .await;
            let (result, attachment) = match result {
                Ok((sent, attachment)) => (Ok(sent), Some(attachment)),
                Err(e) => {
                    tracing::warn!(
                        thread,
                        error = format!("{e:#}"),
                        "sending an encrypted file failed"
                    );
                    (Err(format!("{e:#}")), None)
                }
            };
            let _ = tx.send(Internal::EncryptedSent {
                thread,
                otid,
                result,
                attachment,
            });
        });
    }

    /// The server took (or refused) an encrypted message we sent.
    pub(super) fn encrypted_sent(
        &mut self,
        thread: ThreadKey,
        otid: String,
        result: Result<Sent, String>,
        attachment: Option<AttachmentSummary>,
    ) {
        let sent = match result {
            Ok(sent) => sent,
            Err(e) => {
                return self.on_internal(Internal::SendDone {
                    thread,
                    otid,
                    result: Err(e),
                });
            }
        };
        // There is no server copy to wait for: the pending message becomes it.
        if let Some(pending) = self.mapper.message(thread, &otid).cloned() {
            let mut message = ChatMessage {
                id: sent.id.clone(),
                otid: Some(otid.clone()),
                pending: false,
                failed: false,
                ..pending
            };
            // A file we sent: from now on read from where received files are kept.
            if let Some(a) = attachment {
                message.attachments = vec![a];
            }
            self.emit(UiEvent::SendResult {
                thread,
                otid,
                result: Ok(sent.id),
            });
            let is_group = self.is_group(thread);
            self.apply_action(Action::Show { message, is_group });
        } else {
            self.emit(UiEvent::SendResult {
                thread,
                otid,
                result: Ok(sent.id),
            });
        }
    }

    /// React, edit or unsend in an encrypted chat: shown at once, undone if the
    /// server refuses it.
    pub(super) fn send_encrypted_change(&mut self, thread: ThreadKey, change: Change) {
        let Some(client) = self.connected_e2ee() else {
            return;
        };
        let Some(target) = self.mapper.message(thread, change.target()).cloned() else {
            return;
        };
        let (chat, members) = self.send_target(thread);
        let target_ref = target_of(&target);
        let tx = self.internal_tx.clone();
        match change {
            Change::React { emoji, .. } => {
                let previous = self
                    .mapper
                    .my_reaction(thread, &target.id)
                    .unwrap_or_default();
                let Some(updated) = self.mapper.set_my_reaction(thread, &target.id, &emoji) else {
                    return;
                };
                self.emit_updated(updated);
                let from_me = target.outgoing;
                tokio::spawn(async move {
                    let draft = Draft::Reaction {
                        target: &target_ref,
                        target_from_me: from_me,
                        emoji: &emoji,
                    };
                    if let Err(e) = client.send(&chat, &draft, &members).await {
                        tracing::warn!(thread, error = %e, "encrypted reaction failed");
                        let _ = tx.send(Internal::UndoReaction {
                            thread,
                            message_id: target.id,
                            previous,
                            error: format!("Could not react: {e}"),
                        });
                    }
                });
            }
            Change::Edit { text, .. } => {
                let Some((before, after)) = self.mapper.update_message(thread, &target.id, |m| {
                    m.text = text.clone();
                    m.edited = true;
                }) else {
                    return;
                };
                self.emit_updated(after);
                tokio::spawn(async move {
                    let draft = Draft::Edit {
                        target: &target_ref,
                        text: &text,
                    };
                    if let Err(e) = client.send(&chat, &draft, &members).await {
                        tracing::warn!(thread, error = %e, "encrypted edit failed");
                        let _ = tx.send(Internal::Undo {
                            message: Box::new(before),
                            error: format!("Could not edit the message: {e}"),
                        });
                    }
                });
            }
            Change::Unsend { .. } => {
                let Some((before, after)) =
                    self.mapper.update_message(thread, &target.id, make_unsent)
                else {
                    return;
                };
                self.emit_updated(after);
                tokio::spawn(async move {
                    let draft = Draft::Revoke {
                        target: &target_ref,
                    };
                    if let Err(e) = client.send(&chat, &draft, &members).await {
                        tracing::warn!(thread, error = %e, "encrypted unsend failed");
                        let _ = tx.send(Internal::Undo {
                            message: Box::new(before),
                            error: format!("Could not unsend the message: {e}"),
                        });
                    }
                });
            }
        }
    }
}

/// A change to an existing message of an encrypted chat.
pub(super) enum Change {
    React { message_id: String, emoji: String },
    Edit { message_id: String, text: String },
    Unsend { message_id: String },
}

impl Change {
    fn target(&self) -> &str {
        match self {
            Change::React { message_id, .. }
            | Change::Edit { message_id, .. }
            | Change::Unsend { message_id } => message_id,
        }
    }
}

/// What an unsent message keeps: nothing but its place.
fn make_unsent(m: &mut ChatMessage) {
    m.unsent = true;
    m.text.clear();
    m.attachments.clear();
    m.reactions.clear();
    m.reply_to = None;
    m.edited = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: i64 = 1;
    const BOB: i64 = 200;

    fn info(chat: &str, sender: &str, from_me: bool) -> MessageInfo {
        let chat: Jid = chat.parse().unwrap();
        MessageInfo {
            id: "3EB0AA".into(),
            is_group: chat.server == GROUP_SERVER,
            chat,
            sender: sender.parse().unwrap(),
            from_me,
            timestamp: 1_700_000_000,
        }
    }

    fn incoming(content: Content) -> Incoming {
        Incoming {
            content: Some(content),
            ..Default::default()
        }
    }

    #[test]
    fn chats_map_to_messenger_thread_keys() {
        assert_eq!(thread_of(&"200@msgr".parse().unwrap()), Some(200));
        assert_eq!(thread_of(&"200.3@msgr".parse().unwrap()), Some(200));
        assert_eq!(thread_of(&"98765@g.us".parse().unwrap()), Some(98765));
        assert_eq!(thread_of(&"200@s.whatsapp.net".parse().unwrap()), None);
        assert_eq!(chat_jid(200, false).to_string(), "200@msgr");
        assert_eq!(chat_jid(98765, true).to_string(), "98765@g.us");
    }

    #[test]
    fn text_from_someone() {
        let mut msg = incoming(Content::Text("hi".into()));
        msg.reply_to = Some(MessageRef {
            id: "3EB0QQ".into(),
            sender: "1.2@msgr".into(),
        });
        let Some(Action::Show { message, is_group }) =
            action_of(&info("200@msgr", "200.5@msgr", false), msg, ME)
        else {
            panic!("expected a message");
        };
        assert!(!is_group);
        assert_eq!(message.thread, BOB);
        assert_eq!(message.sender_id, BOB);
        assert_eq!(message.text, "hi");
        assert_eq!(message.timestamp_ms, 1_700_000_000_000);
        assert!(!message.outgoing);
        let reply = message.reply_to.unwrap();
        assert_eq!((reply.message_id.as_str(), reply.sender_id), ("3EB0QQ", ME));
    }

    #[test]
    fn our_message_from_another_device_goes_to_its_chat() {
        let mut msg = incoming(Content::Text("sent from my phone".into()));
        msg.sent_to = Some("300@msgr".into());
        let Some(Action::Show { message, .. }) =
            action_of(&info("1@msgr", "1.7@msgr", true), msg, ME)
        else {
            panic!("expected a message");
        };
        assert_eq!(message.thread, 300);
        assert_eq!(message.sender_id, ME);
        assert!(message.outgoing);
    }

    #[test]
    fn received_files_get_an_encrypted_link() {
        use crate::e2ee::media::MediaRef;
        let file = MediaRef {
            kind: MediaKind::Image,
            direct_path: "/v/t62/x.enc?ccb=1".into(),
            media_key: vec![5; 32],
            file_sha256: vec![6; 32],
            file_enc_sha256: vec![7; 32],
            mime: "image/jpeg".into(),
            file_length: 99,
        };
        let details = MediaDetails {
            file: Some(file.clone()),
            width: 800,
            height: 600,
            seconds: 0,
        };
        let photo = attachment_of(AttachmentKind::Image, "Photo".into(), &details);
        let link = photo.url.clone().unwrap();
        assert!(crate::model::is_encrypted_link(&link));
        assert_eq!(MediaRef::from_link(&link), Some(file.clone()));
        assert_eq!(photo.preview_url.as_deref(), Some(link.as_str()));
        assert_eq!((photo.width, photo.height), (800, 600));

        let voice = attachment_of(
            AttachmentKind::Audio,
            "Voice message".into(),
            &MediaDetails {
                file: Some(MediaRef {
                    kind: MediaKind::Audio,
                    ..file
                }),
                seconds: 4,
                ..Default::default()
            },
        );
        assert!(voice.url.is_some() && voice.preview_url.is_none());
        assert_eq!(voice.duration_ms, 4000);

        // No location in the message: shown by name, nothing to fetch.
        let unknown = attachment_of(
            AttachmentKind::File,
            "a.pdf".into(),
            &MediaDetails::default(),
        );
        assert_eq!(unknown.url, None);
    }

    #[test]
    fn outgoing_kinds() {
        use crate::model::AttachmentKind::{Audio, File, Image, Video};
        let t = |kind, mime| media::FileType { kind, mime };
        assert_eq!(
            outgoing_kind(t(Image, "image/jpeg"), false).0,
            MediaKind::Image
        );
        assert_eq!(
            outgoing_kind(t(Image, "image/heic"), false).0,
            MediaKind::Document
        );
        assert_eq!(
            outgoing_kind(t(Video, "video/mp4"), false).0,
            MediaKind::Video
        );
        assert_eq!(
            outgoing_kind(t(Video, "video/webm"), false).0,
            MediaKind::Document
        );
        assert_eq!(
            outgoing_kind(t(Audio, "audio/mpeg"), false).0,
            MediaKind::Document
        );
        assert_eq!(
            outgoing_kind(t(Audio, "audio/ogg"), true),
            (MediaKind::Audio, "audio/ogg; codecs=opus")
        );
        assert_eq!(
            outgoing_kind(t(File, "application/pdf"), false),
            (MediaKind::Document, "application/pdf")
        );
    }

    #[test]
    fn group_media_link_and_location() {
        let media = incoming(Content::Media {
            kind: AttachmentKind::Image,
            voice: false,
            caption: "look".into(),
            file_name: None,
            details: Default::default(),
        });
        let Some(Action::Show { message, is_group }) =
            action_of(&info("555@g.us", "200.1@msgr", false), media, ME)
        else {
            panic!("expected a message");
        };
        assert!(is_group);
        assert_eq!(message.thread, 555);
        assert_eq!(message.text, "look");
        assert_eq!(message.attachments[0].kind, AttachmentKind::Image);
        assert_eq!(message.attachments[0].title, "Photo");

        let voice = incoming(Content::Media {
            kind: AttachmentKind::Audio,
            voice: true,
            caption: String::new(),
            file_name: None,
            details: Default::default(),
        });
        let Some(Action::Show { message, .. }) =
            action_of(&info("200@msgr", "200@msgr", false), voice, ME)
        else {
            panic!("expected a message");
        };
        assert_eq!(message.attachments[0].title, "Voice message");

        let link = incoming(Content::Link {
            text: "see https://example.org".into(),
            url: "https://example.org".into(),
            title: String::new(),
        });
        let Some(Action::Show { message, .. }) =
            action_of(&info("200@msgr", "200@msgr", false), link, ME)
        else {
            panic!("expected a message");
        };
        assert_eq!(
            message.attachments[0].url.as_deref(),
            Some("https://example.org")
        );

        let place = incoming(Content::Location {
            name: String::new(),
            latitude: 48.8584,
            longitude: 2.2945,
        });
        let Some(Action::Show { message, .. }) =
            action_of(&info("200@msgr", "200@msgr", false), place, ME)
        else {
            panic!("expected a message");
        };
        assert_eq!(message.text, "Shared a location");
        assert!(
            message.attachments[0]
                .url
                .as_deref()
                .unwrap()
                .contains("mlat=48.858400&mlon=2.294500")
        );
    }

    #[test]
    fn reactions_edits_and_unsends_name_their_target() {
        let target = MessageRef {
            id: "3EB0T".into(),
            sender: "1@msgr".into(),
        };
        let react = incoming(Content::Reaction {
            target: target.clone(),
            emoji: "❤".into(),
        });
        assert_eq!(
            action_of(&info("200@msgr", "200.2@msgr", false), react, ME),
            Some(Action::React {
                thread: BOB,
                target: "3EB0T".into(),
                actor: BOB,
                emoji: "❤".into()
            })
        );
        let edit = incoming(Content::Edit {
            target: target.clone(),
            text: "fixed".into(),
        });
        assert_eq!(
            action_of(&info("200@msgr", "200@msgr", false), edit, ME),
            Some(Action::Edit {
                thread: BOB,
                target: "3EB0T".into(),
                actor: BOB,
                text: "fixed".into()
            })
        );
        let revoke = incoming(Content::Revoke { target });
        assert_eq!(
            action_of(&info("200@msgr", "200@msgr", false), revoke, ME),
            Some(Action::Unsend {
                thread: BOB,
                target: "3EB0T".into(),
                actor: BOB
            })
        );
    }

    #[test]
    fn protocol_only_messages_do_nothing() {
        let msg = Incoming {
            sender_key: Some(("555@g.us".into(), vec![1])),
            ..Default::default()
        };
        assert_eq!(
            action_of(&info("555@g.us", "200@msgr", false), msg, ME),
            None
        );
        let unsupported = incoming(Content::Unsupported("poll"));
        let Some(Action::Show { message, .. }) =
            action_of(&info("200@msgr", "200@msgr", false), unsupported, ME)
        else {
            panic!("expected a message");
        };
        assert!(message.text.contains("poll"));
    }

    #[test]
    fn targets_name_the_sender_without_device() {
        let m = ChatMessage {
            id: "3EB0X".into(),
            sender_id: BOB,
            ..Default::default()
        };
        assert_eq!(
            target_of(&m),
            MessageRef {
                id: "3EB0X".into(),
                sender: "200@msgr".into()
            }
        );
    }

    #[test]
    fn kept_messages_round_trip() {
        let m = ChatMessage {
            id: "3EB0X".into(),
            thread: BOB,
            sender_id: BOB,
            text: "hello".into(),
            timestamp_ms: 5,
            attachments: vec![AttachmentSummary::new(AttachmentKind::Image, "Photo", None)],
            reply_to: Some(ReplyTo {
                message_id: "3EB0W".into(),
                sender_id: ME,
                sender_name: "You".into(),
                text: "q".into(),
            }),
            reactions: vec![crate::model::Reaction {
                actor_id: ME,
                actor_name: "You".into(),
                emoji: "👍".into(),
            }],
            edited: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&vec![m.clone()]).unwrap();
        let back: Vec<ChatMessage> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, vec![m]);
        // Fields added later default when missing.
        let old: Vec<ChatMessage> = serde_json::from_str(r#"[{"id":"a","text":"t"}]"#).unwrap();
        assert_eq!(old[0].text, "t");
    }
}
