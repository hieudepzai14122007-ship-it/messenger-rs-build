//! Backend: runs the protocol on a tokio runtime in a background thread and talks
//! to the UI through two channels of `model` types.

mod chats;
pub mod demo;
mod encrypted;
/// Shown for an encrypted message that could not be read (yet).
pub(crate) use encrypted::UNDECRYPTABLE_TEXT;
mod history;
mod mapper;
mod media;
mod polls;
mod stickers;
pub(crate) mod store;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use crate::model::{
    AttachmentKind, AttachmentSummary, ChatMessage, ConnState, EncryptionState, ThreadKey,
    UiCommand, UiEvent, UpdateState,
};
use crate::proto::client::{
    Client, ClientConfig, ClientEvent, apply_page_sync, parent_thread_keys,
};
use crate::proto::dgw::{DgwError, Socket, SocketOptions};
use crate::proto::http::mercury::Waveform;
use crate::proto::http::{Cookies, HttpClient, load_messages_page};
use crate::proto::sync::{CHANNEL_CONTACT, CHANNEL_MAILBOX, SyncParams, SyncState};
use crate::proto::table::LsTable;
use crate::update;
use chats::GroupChange;
use mapper::Mapper;

/// Contact rows asked for in one request.
const CONTACTS_PER_REQUEST: usize = 10;
/// How often the cache is written while things change.
const CACHE_SAVE_EVERY: Duration = Duration::from_secs(30);
/// First look for an update this long after start, then this often.
const UPDATE_FIRST_CHECK: Duration = Duration::from_secs(5);
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

/// Disconnected when the backend thread ends (see [`wait_for_shutdown`]).
static SHUTDOWN: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>> =
    std::sync::Mutex::new(None);

/// Wait (at most `limit`) for the backend to finish once the UI has closed:
/// it saves the cache and the kept encrypted messages on its way out.
pub fn wait_for_shutdown(limit: Duration) {
    let done = SHUTDOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(done) = done {
        let _ = done.recv_timeout(limit);
    }
}

/// Start the real backend. Returns the UI's ends of the two channels.
pub fn spawn(
    ctx: egui::Context,
) -> (
    std::sync::mpsc::Sender<UiCommand>,
    std::sync::mpsc::Receiver<UiEvent>,
) {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<UiCommand>();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<UiEvent>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    *SHUTDOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(done_rx);
    std::thread::Builder::new()
        .name("backend".into())
        .spawn(move || {
            let _done = done_tx;
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ev_tx.send(UiEvent::State(ConnState::Failed(format!(
                        "could not start: {e}"
                    ))));
                    ctx.request_repaint();
                    return;
                }
            };
            // Bridge the UI's blocking channel into the async world.
            let (async_cmd_tx, async_cmd_rx) = mpsc::unbounded_channel();
            std::thread::Builder::new()
                .name("backend-commands".into())
                .spawn(move || {
                    while let Ok(cmd) = cmd_rx.recv() {
                        if async_cmd_tx.send(cmd).is_err() {
                            break;
                        }
                    }
                })
                .expect("spawn command bridge");
            rt.block_on(Backend::new(ctx, ev_tx).run(async_cmd_rx));
        })
        .expect("spawn backend thread");
    (cmd_tx, ev_rx)
}

/// Results of background work, fed back into the main loop.
/// A voice message to send: its length and loudness every 100 ms (worked out from
/// the file when empty).
/// What forwarding a message sends.
#[derive(Debug, Default, PartialEq)]
struct ForwardPlan {
    /// The text, with the links of link attachments it does not already contain.
    text: String,
    /// Photos, videos, audio and files, sent again one by one.
    files: Vec<AttachmentSummary>,
    /// Attachments that cannot be sent again (stickers, unknown kinds).
    skipped: usize,
}

impl ForwardPlan {
    fn of(m: &ChatMessage) -> Self {
        let mut plan = Self {
            text: m.text.trim().to_string(),
            ..Self::default()
        };
        if m.unsent {
            return Self::default();
        }
        for a in &m.attachments {
            match a.kind {
                AttachmentKind::Link => match a.url.as_deref().map(str::trim) {
                    Some(url) if !url.is_empty() && !plan.text.contains(url) => {
                        if !plan.text.is_empty() {
                            plan.text.push('\n');
                        }
                        plan.text.push_str(url);
                    }
                    Some(url) if !url.is_empty() => {}
                    _ => plan.skipped += 1,
                },
                AttachmentKind::Image
                | AttachmentKind::Video
                | AttachmentKind::Audio
                | AttachmentKind::File
                    if a.url.is_some() || a.preview_url.is_some() || a.local_path.is_some() =>
                {
                    plan.files.push(a.clone());
                }
                _ => plan.skipped += 1,
            }
        }
        plan
    }

    fn is_empty(&self) -> bool {
        self.text.is_empty() && self.files.is_empty()
    }
}

struct Voice {
    duration_ms: i64,
    levels: Vec<f32>,
}

impl Voice {
    async fn waveform(self, ogg: &[u8]) -> Waveform {
        let Voice {
            mut duration_ms,
            mut levels,
        } = self;
        if levels.is_empty() {
            let ogg = ogg.to_vec();
            let decoded =
                tokio::task::spawn_blocking(move || crate::audio::decode::decode(&ogg)).await;
            if let Ok(Ok(audio)) = decoded {
                duration_ms = audio.duration_ms();
                let bars = (duration_ms / 100).clamp(1, 9000) as usize;
                levels = crate::audio::peaks(&audio.samples, bars);
            }
        }
        Waveform::new(&levels, duration_ms)
    }
}

enum Internal {
    State(ConnState),
    /// What GitHub's latest release is (`None`: nothing newer).
    /// `asked`: the user clicked "Check for updates", so say what came of it.
    UpdateChecked {
        found: Result<Option<update::Release>, String>,
        asked: bool,
    },
    /// The update was put in place (or not).
    UpdateInstalled(Result<u64, String>),
    /// The login window closed: the session cookies, or `None` if the user
    /// closed it first.
    LoginWindowClosed(Result<Option<String>, String>),
    Ready {
        client: Client,
        http: HttpClient,
        me: i64,
        name: String,
        page: Option<Box<LsTable>>,
        encrypted: Box<encrypted::Seed>,
    },
    SendDone {
        thread: ThreadKey,
        otid: String,
        result: Result<String, String>,
    },
    OlderDone {
        thread: ThreadKey,
    },
    /// A pasted photo was saved as a file: send it.
    PastedSaved {
        thread: ThreadKey,
        path: std::path::PathBuf,
        otid: String,
        reply_to: Option<String>,
    },
    /// A forwarded attachment is on disk: send it.
    ForwardFile {
        thread: ThreadKey,
        path: std::path::PathBuf,
        otid: String,
        /// A voice message's length (Ogg Opus files only), to send it as one.
        voice_ms: Option<i64>,
    },
    /// An unsend or edit failed: put the message back as it was.
    Undo {
        message: Box<ChatMessage>,
        error: String,
    },
    /// A reaction failed: put our previous one back.
    UndoReaction {
        thread: ThreadKey,
        message_id: String,
        previous: String,
        error: String,
    },
    Expired,
    /// From the encrypted-chat task.
    Encrypted(encrypted::Update),
    /// An encrypted message was sent (or not).
    EncryptedSent {
        thread: ThreadKey,
        otid: String,
        result: Result<crate::e2ee::client::Sent, String>,
        /// For a file: the link to its uploaded copy.
        media_url: Option<String>,
    },
    /// Time to write the changed encrypted chats to disk.
    SaveKept,
    /// A chat action (mute, delete, search, new chat) came back.
    Chats(chats::Done),
    /// From restoring encrypted chat history (`session` drops stale answers).
    History {
        session: u64,
        update: history::Update,
    },
}

struct Backend {
    ctx: egui::Context,
    ui: std::sync::mpsc::Sender<UiEvent>,
    internal_tx: mpsc::UnboundedSender<Internal>,
    internal_rx: Option<mpsc::UnboundedReceiver<Internal>>,
    client_tx: mpsc::UnboundedSender<ClientEvent>,
    client_rx: Option<mpsc::UnboundedReceiver<ClientEvent>>,
    session: Option<Session>,
    mapper: Mapper,
    media: media::Media,
    kept: encrypted::Kept,
    history: history::History,
    /// Our own name, for the cache.
    my_name: String,
    /// Chats or messages changed since the cache was last written.
    cache_dirty: std::cell::Cell<bool>,
    /// The cache write under way, if any.
    cache_write: Option<JoinHandle<()>>,
    /// The newer build GitHub offers, until it is installed.
    update: Option<update::Release>,
    /// An update is being downloaded.
    updating: bool,
    /// The build already put in place (it runs from the next start).
    installed: u64,
    /// Polls being loaded in full, by id.
    polls_loading: std::collections::HashSet<i64>,
}

struct Session {
    supervisor: JoinHandle<()>,
    retry: Arc<Notify>,
    client: Option<Client>,
    http: Option<HttpClient>,
    connected: bool,
    /// Encrypted chats, once the page is loaded (stopped when dropped).
    encrypted: Option<encrypted::Encrypted>,
}

impl Backend {
    fn new(ctx: egui::Context, ui: std::sync::mpsc::Sender<UiEvent>) -> Self {
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();
        let (client_tx, client_rx) = mpsc::unbounded_channel();
        let media = media::Media::new(ui.clone(), ctx.clone());
        Self {
            ctx,
            ui,
            internal_tx,
            internal_rx: Some(internal_rx),
            client_tx,
            client_rx: Some(client_rx),
            session: None,
            mapper: Mapper::new(0),
            media,
            kept: encrypted::Kept::default(),
            history: history::History::default(),
            my_name: String::new(),
            cache_dirty: std::cell::Cell::new(false),
            cache_write: None,
            update: None,
            updating: false,
            installed: 0,
            polls_loading: std::collections::HashSet::new(),
        }
    }

    fn emit(&self, ev: UiEvent) {
        self.note_change(&ev);
        let _ = self.ui.send(ev);
        self.ctx.request_repaint();
    }

    fn emit_all(&self, evs: Vec<UiEvent>) {
        for ev in evs {
            self.note_change(&ev);
            let _ = self.ui.send(ev);
        }
        self.ctx.request_repaint();
    }

    /// Mark the cache out of date when chats or messages change.
    fn note_change(&self, ev: &UiEvent) {
        if matches!(
            ev,
            UiEvent::ThreadsUpserted(_)
                | UiEvent::ThreadRemoved(_)
                | UiEvent::MessagesUpserted { .. }
                | UiEvent::MessageRemoved { .. }
                | UiEvent::ReadReceipts { .. }
        ) {
            self.cache_dirty.set(true);
        }
    }

    /// Show the chats kept from the last run, before anything is loaded,
    /// if they belong to the account `user` (from the saved cookies).
    async fn load_cache(&mut self, user: Option<i64>) {
        let loaded = tokio::task::spawn_blocking(store::load_cache).await;
        let json = match loaded {
            Ok(Ok(Some(json))) => json,
            Ok(Ok(None)) => return,
            Ok(Err(e)) => {
                tracing::warn!(error = format!("{e:#}"), "the cache is unreadable");
                return;
            }
            Err(_) => return,
        };
        let snapshot: mapper::Snapshot = match serde_json::from_str(&json) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "the cache is damaged");
                return;
            }
        };
        if user.is_some_and(|u| u != snapshot.me()) {
            return;
        }
        let name = snapshot.name().to_owned();
        let Some((mapper, events)) = Mapper::from_snapshot(snapshot) else {
            return;
        };
        tracing::info!("showing the chats kept from the last run");
        self.mapper = mapper;
        self.my_name = name.clone();
        self.emit(UiEvent::Me {
            user_id: self.mapper.me(),
            name,
        });
        self.emit_all(events);
        self.emit(UiEvent::State(ConnState::LoadingPage));
        self.cache_dirty.set(false);
    }

    /// Write the cache (off the backend loop) if it is out of date.
    fn save_cache(&mut self) {
        if !self.cache_dirty.get() || self.mapper.me() == 0 {
            return;
        }
        self.cache_dirty.set(false);
        let snapshot = self.mapper.snapshot().with_name(&self.my_name);
        let generation = store::cache_generation();
        let previous = self.cache_write.take();
        let write = tokio::spawn(async move {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let _ = tokio::task::spawn_blocking(move || {
                let saved = serde_json::to_string(&snapshot)
                    .map_err(anyhow::Error::from)
                    .and_then(|json| store::save_cache(generation, &json));
                if let Err(e) = saved {
                    tracing::warn!(error = format!("{e:#}"), "could not write the cache");
                }
            })
            .await;
        });
        self.cache_write = Some(write);
    }

    /// Look for a newer build now, because the user asked.
    fn check_for_updates(&mut self) {
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let found = match update::http_client() {
                Ok(http) => update::check(&http).await,
                Err(e) => Err(e),
            };
            let _ = tx.send(Internal::UpdateChecked {
                found: found.map_err(|e| format!("{e:#}")),
                asked: true,
            });
        });
    }

    /// Download the offered build and put it in place of this one.
    fn install_update(&mut self) {
        let Some(release) = self.update.clone() else {
            return;
        };
        if self.updating {
            return;
        }
        self.updating = true;
        let tx = self.internal_tx.clone();
        let ui = self.ui.clone();
        let ctx = self.ctx.clone();
        tokio::spawn(async move {
            let mut shown = None;
            let result = match update::http_client() {
                Ok(http) => {
                    update::install(&http, &release, |done, total| {
                        // Each whole percent, not each chunk.
                        let percent = done * 100 / total.max(1);
                        if shown != Some(percent) {
                            shown = Some(percent);
                            let _ =
                                ui.send(UiEvent::Update(UpdateState::Downloading { done, total }));
                            ctx.request_repaint();
                        }
                    })
                    .await
                }
                Err(e) => Err(e),
            };
            let _ = tx.send(Internal::UpdateInstalled(
                result.map(|()| release.build).map_err(|e| format!("{e:#}")),
            ));
        });
    }

    /// Logged out: the cache goes too.
    fn forget_cache(&mut self) {
        if let Some(write) = self.cache_write.take() {
            write.abort();
        }
        self.cache_dirty.set(false);
        if let Err(e) = store::delete_cache() {
            tracing::warn!(error = %e, "could not delete the cache");
        }
    }

    async fn run(mut self, mut cmds: mpsc::UnboundedReceiver<UiCommand>) {
        let mut internal = self.internal_rx.take().expect("run once");
        let mut client_events = self.client_rx.take().expect("run once");

        match store::load_cookies() {
            Ok(Some(c)) => {
                self.load_cache(c.user_id()).await;
                self.start_session(c);
            }
            Ok(None) => self.emit(UiEvent::State(ConnState::LoggedOut)),
            Err(e) => {
                tracing::warn!(error = %e, "saved session unreadable");
                self.emit(UiEvent::State(ConnState::LoggedOut));
            }
        }

        if update::enabled() {
            let tx = self.internal_tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(UPDATE_FIRST_CHECK).await;
                let Ok(http) = update::http_client() else {
                    return;
                };
                loop {
                    let found = update::check(&http).await.map_err(|e| format!("{e:#}"));
                    if tx
                        .send(Internal::UpdateChecked {
                            found,
                            asked: false,
                        })
                        .is_err()
                    {
                        return;
                    }
                    tokio::time::sleep(UPDATE_CHECK_EVERY).await;
                }
            });
        }
        let mut cache_timer = tokio::time::interval(CACHE_SAVE_EVERY);
        cache_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = cache_timer.tick() => self.save_cache(),
                cmd = cmds.recv() => match cmd {
                    Some(cmd) => self.guarded("a command", |b| b.on_command(cmd)),
                    None => break, // the UI closed
                },
                Some(ev) = internal.recv() => self.guarded("a background result", |b| b.on_internal(ev)),
                Some(ev) = client_events.recv() => self.guarded("a server event", |b| b.on_client_event(ev)),
            }
        }
        self.stop_session().await;
    }

    fn start_session(&mut self, cookies: Cookies) {
        let retry = Arc::new(Notify::new());
        let supervisor = tokio::spawn(supervise(
            cookies,
            self.internal_tx.clone(),
            self.client_tx.clone(),
            retry.clone(),
        ));
        self.session = Some(Session {
            supervisor,
            retry,
            client: None,
            http: None,
            connected: false,
            encrypted: None,
        });
    }

    async fn stop_session(&mut self) {
        self.save_kept();
        // The app is closing: wait for the cache, so the next start has it.
        self.save_cache();
        if let Some(write) = self.cache_write.take() {
            let _ = write.await;
        }
        if let Some(s) = self.session.take() {
            s.supervisor.abort();
            if let Some(c) = s.client {
                c.disconnect().await;
            }
        }
        self.mapper = Mapper::new(0);
    }

    /// The HTTP client of a connected session (for uploads).
    fn http(&self) -> Option<&HttpClient> {
        self.session
            .as_ref()
            .filter(|s| s.connected)
            .and_then(|s| s.http.as_ref())
    }

    fn client(&self) -> Option<&Client> {
        self.session
            .as_ref()
            .filter(|s| s.connected)
            .and_then(|s| s.client.as_ref())
    }

    /// The user read a chat: show it as read here at once, and tell Messenger.
    /// Messenger does not always echo our own read back, so waiting for it
    /// left the chat unread in the list after switching to another one.
    /// The chat is a message request: no read receipts go out until it is
    /// accepted, and what is sent from it accepts it.
    fn is_request(&self, thread: ThreadKey) -> bool {
        self.mapper.thread(thread).is_some_and(|t| t.request)
    }

    fn mark_read(&mut self, thread: ThreadKey) {
        if self.is_request(thread) {
            // Shown read here; the sender is not told until it is accepted.
            if let Some(ev) = self.mapper.read_here(thread) {
                self.emit(ev);
            }
            return;
        }
        if self.is_encrypted(thread) {
            return self.open_encrypted(thread);
        }
        let Some(ts) = self
            .mapper
            .thread(thread)
            .filter(|t| t.unread)
            .map(|t| t.last_activity_ms)
        else {
            return;
        };
        let Some(client) = self.client().cloned() else {
            // Offline: Messenger can't be told, but a mark made here ends.
            if let Some(ev) = self.mapper.mark_read(thread, 0) {
                self.emit(ev);
            }
            return;
        };
        if let Some(ev) = self.mapper.mark_read(thread, ts) {
            self.emit(ev);
        }
        tokio::spawn(async move {
            if let Err(e) = client.mark_read(thread, ts).await {
                tracing::debug!(thread, error = %e, "mark read failed");
            }
        });
    }

    /// Ask Messenger for the names of people shown without one (chats with
    /// "?" as their name, unnamed groups, senders), a few at a time.
    fn ask_unknown_people(&mut self) {
        let Some(client) = self.client().cloned() else {
            return;
        };
        let ids = self.mapper.take_unknown_people();
        if ids.is_empty() {
            return;
        }
        tracing::debug!(count = ids.len(), "asking for unknown contacts");
        tokio::spawn(async move {
            for chunk in ids.chunks(CONTACTS_PER_REQUEST) {
                if let Err(e) = client.fetch_contacts(chunk).await {
                    tracing::debug!(error = %e, "fetching contacts failed");
                }
            }
        });
    }

    /// Run one handler; a bug that panics in it loses that one step and is reported,
    /// instead of ending the backend (and with it the app) for the rest of the run.
    fn guarded(&mut self, what: &str, f: impl FnOnce(&mut Self)) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        if let Err(payload) = result {
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown error".into());
            tracing::error!(what, panic = %msg, "a backend handler panicked");
            self.emit(UiEvent::Notice(format!(
                "Something went wrong while handling {what}. Please report it with the log file."
            )));
        }
    }

    fn on_command(&mut self, cmd: UiCommand) {
        match cmd {
            UiCommand::Login { cookies } => match Cookies::parse(&cookies) {
                Ok(c) if c.is_logged_in() => {
                    if let Some(s) = self.session.take() {
                        s.supervisor.abort();
                    }
                    self.mapper = Mapper::new(0);
                    self.kept = encrypted::Kept::default();
                    self.emit(UiEvent::Encryption(EncryptionState::Off));
                    self.stop_history();
                    self.start_session(c);
                }
                Ok(_) => self.emit(UiEvent::State(ConnState::Failed(
                    "These cookies are not logged in: c_user and xs are both needed.".into(),
                ))),
                Err(e) => self.emit(UiEvent::State(ConnState::Failed(format!(
                    "Could not read the cookies: {e}"
                )))),
            },
            UiCommand::LoginWithFacebook => {
                let tx = self.internal_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::login_window::ask().map_err(|e| format!("{e:#}"));
                    let _ = tx.send(Internal::LoginWindowClosed(result));
                });
            }
            UiCommand::Logout => {
                if let Some(s) = self.session.take() {
                    s.supervisor.abort();
                    if let Some(c) = s.client {
                        tokio::spawn(async move { c.disconnect().await });
                    }
                }
                if let Err(e) = store::delete_cookies() {
                    tracing::warn!(error = %e, "could not delete the saved session");
                }
                self.stop_history();
                self.forget_encrypted();
                self.forget_cache();
                self.media.set_e2ee(None);
                media::clear_cache();
                self.mapper = Mapper::new(0);
                self.emit(UiEvent::State(ConnState::LoggedOut));
            }
            UiCommand::SendFile {
                thread,
                path,
                otid,
                reply_to,
            } => {
                // A voice message being sent again after a failure.
                let voice = media::is_voice_file(&path).then(|| Voice {
                    duration_ms: std::fs::read(&path)
                        .ok()
                        .and_then(|b| crate::audio::decode::ogg_opus_duration_ms(&b))
                        .unwrap_or(0),
                    levels: Vec::new(),
                });
                self.send_file(thread, path, otid, voice, reply_to)
            }
            UiCommand::SendPastedImage {
                thread,
                image,
                otid,
                reply_to,
            } => {
                let tx = self.internal_tx.clone();
                let ui = self.ui.clone();
                let ctx = self.ctx.clone();
                tokio::task::spawn_blocking(move || match media::save_pasted(&otid, &image) {
                    Ok(path) => {
                        let _ = tx.send(Internal::PastedSaved {
                            thread,
                            path,
                            otid,
                            reply_to,
                        });
                    }
                    Err(e) => {
                        tracing::warn!(error = format!("{e:#}"), "could not save a pasted image");
                        let _ = ui.send(UiEvent::Notice(format!(
                            "Could not use the pasted image: {e:#}"
                        )));
                        ctx.request_repaint();
                    }
                });
            }
            UiCommand::SendVoice {
                thread,
                clip,
                otid,
                reply_to,
            } => match media::save_voice(&otid, &clip.ogg) {
                Ok(path) => {
                    let voice = Voice {
                        duration_ms: clip.duration_ms,
                        levels: clip.levels,
                    };
                    self.send_file(thread, path, otid, Some(voice), reply_to);
                }
                Err(e) => {
                    tracing::warn!(error = format!("{e:#}"), "could not save a voice message");
                    self.emit(UiEvent::Notice(format!(
                        "Could not save the voice message: {e:#}"
                    )));
                }
            },
            UiCommand::LoadImage(key) => self.media.load_image(key),
            UiCommand::LoadAudio(source) => self.media.load_audio(source),
            UiCommand::OpenMedia {
                url,
                filename,
                save,
            } => self.media.open(url, filename, save),
            UiCommand::Forward {
                from,
                message_id,
                to,
            } => self.forward(from, &message_id, to),
            UiCommand::Retry => {
                if let Some(s) = &self.session {
                    s.retry.notify_one();
                    self.retry_encrypted();
                } else if let Ok(Some(c)) = store::load_cookies() {
                    self.start_session(c);
                }
            }
            UiCommand::OpenThread { thread } => {
                if self.is_encrypted(thread) {
                    self.history_opened(thread);
                    return self.open_encrypted(thread);
                }
                let Some(client) = self.client().cloned() else {
                    return;
                };
                let load = self.mapper.needs_newest(thread);
                if load {
                    self.mapper.expect_newest(thread);
                }
                if load {
                    tokio::spawn(async move {
                        if let Err(e) = client.fetch_messages(thread, None).await {
                            tracing::warn!(thread, error = %e, "loading the chat failed");
                        }
                    });
                }
                self.mark_read(thread);
            }
            UiCommand::MarkRead { thread } => self.mark_read(thread),
            UiCommand::MarkUnread { thread } => self.mark_unread(thread),
            UiCommand::Mute { thread, until_ms } => self.mute(thread, until_ms),
            UiCommand::SetBlocked { thread, blocked } => self.set_blocked(thread, blocked),
            UiCommand::DeleteThread { thread } => self.delete_thread(thread),
            UiCommand::AcceptRequest { thread } => self.accept_request(thread),
            UiCommand::RenameGroup { thread, name } => {
                self.change_group(thread, GroupChange::Rename(name));
            }
            UiCommand::AddMembers { thread, people } => {
                self.change_group(thread, GroupChange::Add(people));
            }
            UiCommand::RemoveMember { thread, user_id } => {
                self.change_group(thread, GroupChange::Remove(user_id));
            }
            UiCommand::LeaveGroup { thread } => self.change_group(thread, GroupChange::Leave),
            UiCommand::SendSticker {
                thread,
                otid,
                sticker,
                reply_to,
            } => self.send_sticker(thread, otid, sticker, reply_to),
            UiCommand::LoadStickerPacks => self.load_sticker_packs(),
            UiCommand::LoadStickerPack { id } => self.load_sticker_pack(id),
            UiCommand::SearchPeople { query } => self.search_people(query),
            UiCommand::StartChat { person } => self.start_chat(person),
            UiCommand::CreateGroup { people, name } => self.create_group(people, name),
            UiCommand::SetDraft { thread, text } => self.set_draft(thread, text),
            UiCommand::LoadOlder { thread } => {
                if self.is_encrypted(thread) {
                    // Older messages come from the backup, once restored.
                    if self.history_older(thread) {
                        return;
                    }
                    // Everything this computer has is already shown.
                    return self.emit(UiEvent::OlderLoaded {
                        thread,
                        has_more: false,
                    });
                }
                let Some(client) = self.client().cloned() else {
                    self.emit(UiEvent::OlderLoaded {
                        thread,
                        has_more: true,
                    });
                    return;
                };
                if !self.mapper.has_more_before(thread) {
                    self.emit(UiEvent::OlderLoaded {
                        thread,
                        has_more: false,
                    });
                    return;
                }
                let before = self.mapper.oldest_message(thread);
                self.mapper.expect_older(thread);
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    if let Err(e) = client.fetch_messages(thread, before).await {
                        tracing::warn!(thread, error = %e, "loading older messages failed");
                    } else {
                        // Give the pages time to arrive on the sync stream.
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                    let _ = tx.send(Internal::OlderDone { thread });
                });
            }
            UiCommand::React {
                thread,
                message_id,
                emoji,
            } if self.is_encrypted(thread) => self.send_encrypted_change(
                thread,
                encrypted::Change::React {
                    emoji: crate::proto::socket::strip_variation_selectors(&emoji),
                    message_id,
                },
            ),
            UiCommand::React {
                thread,
                message_id,
                emoji,
            } => self.react(thread, message_id, emoji),
            UiCommand::Unsend { thread, message_id } if self.is_encrypted(thread) => {
                self.send_encrypted_change(thread, encrypted::Change::Unsend { message_id })
            }
            UiCommand::Unsend { thread, message_id } => {
                let Some(client) = self.connected_client() else {
                    return;
                };
                let Some((before, after)) = self.mapper.update_message(thread, &message_id, |m| {
                    m.unsent = true;
                    m.text.clear();
                    m.attachments.clear();
                    m.reactions.clear();
                    m.reply_to = None;
                    m.edited = false;
                }) else {
                    return;
                };
                self.emit(UiEvent::MessagesUpserted {
                    thread,
                    messages: vec![after],
                });
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    if let Err(e) = client.unsend(&message_id).await {
                        tracing::warn!(thread, error = format!("{e:#}"), "unsend failed");
                        let _ = tx.send(Internal::Undo {
                            message: Box::new(before),
                            error: format!("Could not unsend the message: {e:#}"),
                        });
                    }
                });
            }
            UiCommand::CreatePoll {
                thread,
                question,
                options,
            } => self.create_poll(thread, question, options),
            UiCommand::VotePoll {
                thread,
                message_id,
                options,
            } => self.vote_poll(thread, message_id, options),
            UiCommand::DeleteForMe { thread, .. } if self.is_encrypted(thread) => {
                // The UI does not offer it: there is no such request for
                // encrypted chats in what is ported.
                tracing::warn!(thread, "delete for me asked in an encrypted chat");
            }
            UiCommand::DeleteForMe { thread, message_id } => self.delete_for_me(thread, message_id),
            UiCommand::Edit {
                thread,
                message_id,
                text,
            } if self.is_encrypted(thread) => {
                self.send_encrypted_change(thread, encrypted::Change::Edit { message_id, text })
            }
            UiCommand::Edit {
                thread,
                message_id,
                text,
            } => {
                let Some(client) = self.connected_client() else {
                    return;
                };
                let Some((before, after)) = self.mapper.update_message(thread, &message_id, |m| {
                    m.mentions = crate::mentions::carry_over(&m.text, &text, &m.mentions);
                    m.text = text.clone();
                    m.edited = true;
                }) else {
                    return;
                };
                self.emit(UiEvent::MessagesUpserted {
                    thread,
                    messages: vec![after],
                });
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    if let Err(e) = client.edit(&message_id, &text).await {
                        tracing::warn!(thread, error = format!("{e:#}"), "edit failed");
                        let _ = tx.send(Internal::Undo {
                            message: Box::new(before),
                            error: format!("Could not edit the message: {e:#}"),
                        });
                    }
                });
            }
            UiCommand::Typing { thread, typing } => {
                if self.is_encrypted(thread) {
                    return self.send_encrypted_typing(thread, typing);
                }
                let (Some(client), Some((thread_type, is_group))) =
                    (self.client().cloned(), self.mapper.thread_kind(thread))
                else {
                    return;
                };
                tokio::spawn(async move {
                    if let Err(e) = client
                        .set_typing(thread, thread_type, is_group, typing)
                        .await
                    {
                        tracing::debug!(thread, error = %e, "typing indicator not sent");
                    }
                });
            }
            UiCommand::RestoreHistory { pin } => self.restore_history(pin),
            UiCommand::CheckForUpdates => self.check_for_updates(),
            UiCommand::InstallUpdate => self.install_update(),
            UiCommand::SendText {
                thread,
                text,
                otid,
                reply_to,
                mentions,
            } => {
                let mut pending =
                    self.mapper
                        .pending_message(thread, &otid, &text, reply_to.as_deref());
                if !mentions.is_empty()
                    && let Some(m) = self
                        .mapper
                        .mention_in_pending(thread, &otid, mentions.clone())
                {
                    pending = m;
                }
                self.emit(UiEvent::MessagesUpserted {
                    thread,
                    messages: vec![pending],
                });
                if self.is_encrypted(thread) {
                    return self.send_encrypted_text(thread, otid, text, reply_to, mentions);
                }
                let mention_data = crate::mentions::to_data(&text, &mentions);
                let from_requests = self.is_request(thread);
                let Some(client) = self.client().cloned() else {
                    let result = Err("Not connected.".to_string());
                    self.on_internal(Internal::SendDone {
                        thread,
                        otid,
                        result,
                    });
                    return;
                };
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    let result = client
                        .send_text(
                            thread,
                            &otid,
                            &text,
                            reply_to.as_deref(),
                            mention_data,
                            from_requests,
                        )
                        .await
                        .map_err(|e| format!("{e:#}"));
                    if let Err(e) = &result {
                        tracing::warn!(thread, error = %e, "send failed");
                    }
                    let _ = tx.send(Internal::SendDone {
                        thread,
                        otid,
                        result,
                    });
                });
            }
        }
    }

    /// Send a message again in another chat: its text (with the links it carried),
    /// then each photo, video and file, downloaded and uploaded again. This works
    /// between any two chats, encrypted or not.
    fn forward(&mut self, from: ThreadKey, message_id: &str, to: ThreadKey) {
        let Some(message) = self.mapper.message(from, message_id) else {
            self.emit(UiEvent::Notice("That message is no longer here.".into()));
            return;
        };
        let plan = ForwardPlan::of(message);
        if plan.is_empty() {
            self.emit(UiEvent::Notice("This message cannot be forwarded.".into()));
            return;
        }
        if plan.skipped > 0 {
            self.emit(UiEvent::Notice(
                "Stickers and some attachments cannot be forwarded: the rest was sent.".into(),
            ));
        }
        tracing::info!(from, to, files = plan.files.len(), "forwarding a message");
        if !plan.text.is_empty() {
            self.on_command(UiCommand::SendText {
                thread: to,
                text: plan.text,
                otid: crate::model::new_otid(),
                reply_to: None,
                mentions: Vec::new(),
            });
        }
        for a in plan.files {
            let media = self.media.clone();
            let tx = self.internal_tx.clone();
            let ui = self.ui.clone();
            let ctx = self.ctx.clone();
            let otid = crate::model::new_otid();
            tokio::spawn(async move {
                match media.fetch_for_forward(&a, &otid).await {
                    Ok(path) => {
                        // Sent as a voice message only when it is one we can send as
                        // such (Ogg Opus); other audio goes as a file.
                        let voice_ms = (a.kind == AttachmentKind::Audio
                            && read_head(&path).starts_with(b"OggS"))
                        .then_some(a.duration_ms);
                        let _ = tx.send(Internal::ForwardFile {
                            thread: to,
                            path,
                            otid,
                            voice_ms,
                        });
                    }
                    Err(e) => {
                        tracing::warn!(error = format!("{e:#}"), "could not forward a file");
                        let _ = ui.send(UiEvent::Notice(format!(
                            "Could not forward “{}”: {e:#}",
                            a.title
                        )));
                        ctx.request_repaint();
                    }
                }
            });
        }
    }

    /// The client, or `None` after telling the user we are offline.
    fn connected_client(&self) -> Option<Client> {
        let client = self.client().cloned();
        if client.is_none() {
            self.emit(UiEvent::Notice("Not connected.".into()));
        }
        client
    }

    /// Show our reaction at once, then send it; undone if Messenger refuses it.
    fn react(&mut self, thread: ThreadKey, message_id: String, emoji: String) {
        let Some(client) = self.connected_client() else {
            return;
        };
        let emoji = crate::proto::socket::strip_variation_selectors(&emoji);
        let previous = self
            .mapper
            .my_reaction(thread, &message_id)
            .unwrap_or_default();
        let Some(updated) = self.mapper.set_my_reaction(thread, &message_id, &emoji) else {
            return;
        };
        self.emit(UiEvent::MessagesUpserted {
            thread,
            messages: vec![updated],
        });
        let me = self.mapper.me();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            if let Err(e) = client.react(thread, &message_id, me, &emoji).await {
                tracing::warn!(thread, error = format!("{e:#}"), "reaction failed");
                let _ = tx.send(Internal::UndoReaction {
                    thread,
                    message_id,
                    previous,
                    error: format!("Could not react: {e:#}"),
                });
            }
        });
    }

    /// Upload a file and send it as its own message (pending until confirmed), or as
    /// a voice message.
    fn send_file(
        &mut self,
        thread: ThreadKey,
        path: std::path::PathBuf,
        otid: String,
        voice: Option<Voice>,
        reply_to: Option<String>,
    ) {
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        let head = read_head(&path);
        let ftype = media::detect(&path, &head);
        let (title, filename) = match &voice {
            // Named like the clips Messenger's own apps record.
            Some(_) => (
                "Voice message".to_string(),
                format!("audioclip-{}.ogg", crate::proto::socket::now_ms()),
            ),
            None => (filename.clone(), filename),
        };
        let size = std::fs::metadata(&path).map(|m| m.len());
        let (width, height) = if ftype.kind == AttachmentKind::Image {
            media::image_dimensions(&path).unwrap_or((0, 0))
        } else {
            (0, 0)
        };
        let attachment = AttachmentSummary {
            width,
            height,
            duration_ms: voice.as_ref().map_or(0, |v| v.duration_ms),
            local_path: Some(path.clone()),
            ..AttachmentSummary::new(ftype.kind, title, None)
        };
        let pending = self
            .mapper
            .pending_media(thread, &otid, attachment, reply_to.as_deref());
        self.emit(UiEvent::MessagesUpserted {
            thread,
            messages: vec![pending],
        });

        let refuse = |this: &mut Self, reason: String| {
            this.on_internal(Internal::SendDone {
                thread,
                otid: otid.clone(),
                result: Err(reason),
            });
        };
        let size = match size {
            Ok(n) => n,
            Err(e) => return refuse(self, format!("Could not read the file: {e}")),
        };
        if size > media::MAX_UPLOAD_BYTES {
            return refuse(
                self,
                format!(
                    "This file is {:.1} MB; Messenger accepts up to 25 MB.",
                    size as f64 / (1024.0 * 1024.0)
                ),
            );
        }
        if self.is_encrypted(thread) {
            // Messenger takes voice messages but not audio files, and plays
            // MP4 and QuickTime videos only: the rest go as documents.
            let playable = matches!(ftype.mime, "video/mp4" | "video/quicktime" | "video/3gpp");
            let (kind, mime) = match (&voice, ftype.kind) {
                (Some(_), _) => (AttachmentKind::Audio, "audio/ogg; codecs=opus"),
                (None, AttachmentKind::Image) => (ftype.kind, ftype.mime),
                (None, AttachmentKind::Video) if playable => (ftype.kind, ftype.mime),
                (None, _) => (AttachmentKind::File, ftype.mime),
            };
            let file = encrypted::OutgoingFile {
                path,
                kind,
                mime,
                file_name: filename,
                width,
                height,
                duration_ms: voice.as_ref().map_or(0, |v| v.duration_ms),
            };
            return self.send_encrypted_file(thread, otid, file, reply_to);
        }
        let (Some(client), Some(http)) = (self.client().cloned(), self.http().cloned()) else {
            return refuse(self, "Not connected.".into());
        };

        let tx = self.internal_tx.clone();
        let from_requests = self.is_request(thread);
        let progress = upload_progress(self.ui.clone(), self.ctx.clone(), thread, otid.clone());
        tokio::spawn(async move {
            let result: Result<String> = async {
                let data = tokio::fs::read(&path).await.context("reading the file")?;
                let waveform = match voice {
                    Some(v) => Some(v.waveform(&data).await),
                    None => None,
                };
                let uploaded = http
                    .upload_media(
                        thread,
                        &filename,
                        ftype.mime,
                        &data,
                        waveform.as_ref(),
                        Some(progress),
                    )
                    .await?;
                tracing::info!(thread, kind = ?ftype.kind, size = data.len(), "file uploaded");
                client
                    .send_media(
                        thread,
                        &otid,
                        vec![uploaded.fbid()],
                        reply_to.as_deref(),
                        from_requests,
                    )
                    .await
            }
            .await;
            let result = result.map_err(|e| {
                tracing::warn!(thread, error = format!("{e:#}"), "sending a file failed");
                format!("{e:#}")
            });
            let _ = tx.send(Internal::SendDone {
                thread,
                otid,
                result,
            });
        });
    }

    fn on_internal(&mut self, ev: Internal) {
        match ev {
            Internal::Chats(done) => self.on_chats(done),
            Internal::UpdateChecked { found, asked } => match found {
                Ok(Some(release)) => {
                    if self.updating {
                        return;
                    }
                    if release.build <= self.installed {
                        // Already downloaded: it runs from the next start.
                        if asked {
                            self.emit(UiEvent::Update(UpdateState::Ready {
                                build: self.installed,
                            }));
                        }
                        return;
                    }
                    if self
                        .update
                        .as_ref()
                        .is_some_and(|r| r.build == release.build)
                    {
                        if asked {
                            self.emit(UiEvent::Update(UpdateState::Available {
                                build: release.build,
                                notes: release.notes.clone(),
                            }));
                        }
                        return;
                    }
                    tracing::info!(build = release.build, "an update is available");
                    self.emit(UiEvent::Update(UpdateState::Available {
                        build: release.build,
                        notes: release.notes.clone(),
                    }));
                    self.update = Some(release);
                }
                Ok(None) => {
                    if asked {
                        self.emit(UiEvent::Update(UpdateState::UpToDate));
                    }
                }
                Err(e) => {
                    tracing::info!(error = %e, "could not look for updates");
                    // Quietly when the app looked on its own: the next check may work.
                    if asked {
                        self.emit(UiEvent::Update(UpdateState::CheckFailed(e)));
                    }
                }
            },
            Internal::LoginWindowClosed(result) => match result {
                Ok(Some(cookies)) => {
                    tracing::info!("logged in through the login window");
                    self.on_command(UiCommand::Login { cookies });
                }
                // Closed before logging in: back to the login screen.
                Ok(None) if self.session.is_none() => {
                    self.emit(UiEvent::State(ConnState::LoggedOut));
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "login window failed");
                    self.emit(UiEvent::State(ConnState::Failed(e)));
                }
            },
            Internal::UpdateInstalled(result) => {
                self.updating = false;
                match result {
                    Ok(build) => {
                        tracing::info!(build, "update installed");
                        self.update = None;
                        self.installed = build;
                        self.emit(UiEvent::Update(UpdateState::Ready { build }));
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "update failed");
                        self.emit(UiEvent::Update(UpdateState::Failed(e)));
                    }
                }
            }
            Internal::State(state) => {
                if let Some(s) = &mut self.session {
                    s.connected = state == ConnState::Connected;
                }
                let connected = state == ConnState::Connected;
                self.emit(UiEvent::State(state));
                if connected {
                    self.ask_unknown_people();
                }
            }
            Internal::Ready {
                client,
                http,
                me,
                name,
                page,
                encrypted,
            } => {
                // Keep what is shown (from the cache, or the last connection)
                // when it is the same account: the page updates it.
                self.mapper.reconnected(me);
                self.my_name = name.clone();
                if let Some(s) = &mut self.session {
                    s.client = Some(client);
                    s.http = Some(http.clone());
                }
                self.emit(UiEvent::Me { user_id: me, name });
                if let Some(page) = page {
                    let evs = self.mapper.apply(&page);
                    self.emit_all(evs);
                    self.load_polls();
                }
                let account = history::Account {
                    fbid: me,
                    app_id: encrypted.app_id.to_string(),
                    registration_id: encrypted.registration_id.clone(),
                };
                self.start_encrypted(*encrypted, http.clone());
                self.start_history(account, http);
            }
            Internal::SendDone {
                thread,
                otid,
                result,
            } => {
                self.mapper.resolve_pending(thread, &otid, &result);
                self.emit(UiEvent::SendResult {
                    thread,
                    otid,
                    result,
                });
            }
            Internal::OlderDone { thread } => {
                if let Some(ev) = self.mapper.older_done(thread) {
                    self.emit(ev);
                }
            }
            Internal::PastedSaved {
                thread,
                path,
                otid,
                reply_to,
            } => self.send_file(thread, path, otid, None, reply_to),
            Internal::ForwardFile {
                thread,
                path,
                otid,
                voice_ms,
            } => {
                let voice = voice_ms.map(|duration_ms| Voice {
                    duration_ms,
                    levels: Vec::new(),
                });
                self.send_file(thread, path, otid, voice, None);
            }
            Internal::Undo { message, error } => {
                let restored = self.mapper.restore(*message);
                let thread = restored.thread;
                self.emit(UiEvent::MessagesUpserted {
                    thread,
                    messages: vec![restored],
                });
                self.keep(thread);
                self.emit(UiEvent::Notice(error));
            }
            Internal::UndoReaction {
                thread,
                message_id,
                previous,
                error,
            } => {
                if let Some(m) = self.mapper.set_my_reaction(thread, &message_id, &previous) {
                    self.emit(UiEvent::MessagesUpserted {
                        thread,
                        messages: vec![m],
                    });
                    self.keep(thread);
                }
                self.emit(UiEvent::Notice(error));
            }
            Internal::Encrypted(update) => self.on_encrypted(update),
            Internal::EncryptedSent {
                thread,
                otid,
                result,
                media_url,
            } => self.encrypted_sent(thread, otid, result, media_url),
            Internal::SaveKept => self.save_kept(),
            Internal::History { session, update } => self.on_history(session, update),
            Internal::Expired => {
                if let Some(s) = self.session.take() {
                    s.supervisor.abort();
                }
                self.stop_history();
                self.save_kept();
                self.emit(UiEvent::Encryption(EncryptionState::Off));
                if let Err(e) = store::delete_cookies() {
                    tracing::warn!(error = %e, "could not delete the expired session");
                }
                self.emit(UiEvent::State(ConnState::Failed(
                    "Your Facebook session expired. Log in again with fresh cookies.".into(),
                )));
            }
        }
    }

    fn on_client_event(&mut self, ev: ClientEvent) {
        match ev {
            ClientEvent::Table(table) => {
                if !table.unknown.is_empty() {
                    tracing::debug!(unknown = ?table.unknown, "unhandled table functions");
                }
                let evs = self.mapper.apply(&table);
                self.emit_all(evs);
                self.load_polls();
                self.ask_unknown_people();
                if !table.ls_delete_then_insert_thread.is_empty()
                    || !table.ls_update_or_insert_thread.is_empty()
                {
                    self.prefetch_history();
                }
            }
            ClientEvent::Connected { reconnect } => {
                tracing::info!(reconnect, "connected and synced");
                if !reconnect && let Some(client) = self.client().cloned() {
                    // Fill the chat list a bit beyond the first page.
                    tokio::spawn(async move {
                        for _ in 0..2 {
                            match client.fetch_more_threads(1).await {
                                Ok(true) => tokio::time::sleep(Duration::from_millis(500)).await,
                                Ok(false) => break,
                                Err(e) => {
                                    tracing::debug!(error = %e, "fetching more chats failed");
                                    break;
                                }
                            }
                        }
                    });
                }
            }
        }
    }
}

/// The first bytes of a file, for type detection.
fn read_head(path: &std::path::Path) -> Vec<u8> {
    use std::io::Read;
    let mut head = vec![0u8; 32];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    head.truncate(n);
    head
}

/// Reports upload progress to the UI, at most once per percent.
fn upload_progress(
    ui: std::sync::mpsc::Sender<UiEvent>,
    ctx: egui::Context,
    thread: ThreadKey,
    otid: String,
) -> crate::proto::http::mercury::Progress {
    let last = std::sync::atomic::AtomicU64::new(u64::MAX);
    Arc::new(move |sent, total| {
        let pct = sent * 100 / total.max(1);
        if last.swap(pct, std::sync::atomic::Ordering::Relaxed) != pct {
            let _ = ui.send(UiEvent::UploadProgress {
                thread,
                otid: otid.clone(),
                sent,
                total,
            });
            ctx.request_repaint();
        }
    })
}

fn is_auth_error(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<DgwError>()
            .is_some_and(DgwError::is_unauthorized)
    }) || crate::proto::http::is_session_expired(e)
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(match attempt {
        0 | 1 => 2,
        2 => 5,
        3 => 10,
        4 => 30,
        _ => 60,
    })
}

/// Load the page, then keep the socket connected until the task is aborted.
async fn supervise(
    cookies: Cookies,
    internal: mpsc::UnboundedSender<Internal>,
    client_events: mpsc::UnboundedSender<ClientEvent>,
    retry: Arc<Notify>,
) {
    let state = |s: ConnState| {
        let _ = internal.send(Internal::State(s));
    };

    // 1. The messages page: configs, tokens and the first chats.
    let mut attempt = 0u32;
    let (client, http) = loop {
        state(if attempt == 0 {
            ConnState::LoadingPage
        } else {
            ConnState::Reconnecting {
                attempt,
                error: "loading Messenger".into(),
            }
        });
        match prepare(&cookies, &internal, client_events.clone()).await {
            Ok(v) => break v,
            Err(e) if is_auth_error(&e) => {
                tracing::warn!(error = %e, "session rejected");
                let _ = internal.send(Internal::Expired);
                return;
            }
            Err(e) => {
                attempt += 1;
                tracing::warn!(
                    error = format!("{e:#}"),
                    attempt,
                    "loading the messages page failed"
                );
                state(ConnState::Reconnecting {
                    attempt,
                    error: format!("{e:#}"),
                });
                tokio::select! {
                    _ = tokio::time::sleep(backoff(attempt)) => {},
                    _ = retry.notified() => {},
                }
            }
        }
    };
    drop(http);

    // 2. The realtime socket, reconnecting as needed.
    let mut attempt = 0u32;
    loop {
        state(if attempt == 0 {
            ConnState::Connecting
        } else {
            ConnState::Reconnecting {
                attempt,
                error: "connecting".into(),
            }
        });
        let error = match client.connect().await {
            Ok(()) => {
                attempt = 0;
                state(ConnState::Connected);
                let reason = client.socket().closed().await;
                if reason.is_unauthorized() {
                    let _ = internal.send(Internal::Expired);
                    return;
                }
                reason.to_string()
            }
            Err(e) if is_auth_error(&e) => {
                let _ = internal.send(Internal::Expired);
                return;
            }
            Err(e) => {
                client.disconnect().await;
                format!("{e:#}")
            }
        };
        attempt += 1;
        tracing::warn!(error = %error, attempt, "disconnected");
        state(ConnState::Reconnecting { attempt, error });
        tokio::select! {
            _ = tokio::time::sleep(backoff(attempt)) => {},
            _ = retry.notified() => {},
        }
    }
}

/// Page load and client setup (MX LoadMessagesPage + setupConfigs).
async fn prepare(
    cookies: &Cookies,
    internal: &mpsc::UnboundedSender<Internal>,
    client_events: mpsc::UnboundedSender<ClientEvent>,
) -> Result<(Client, HttpClient)> {
    let http = HttpClient::new(cookies.clone()).context("creating the HTTP client")?;
    let (page, table) = load_messages_page(&http).await?;
    // Cookies may have been refreshed by the server.
    if let Err(e) = store::save_cookies(&http.cookies()) {
        tracing::warn!(error = %e, "could not save the session");
    }

    let mut sync = SyncState::new();
    sync.params = SyncParams {
        mailbox: page.sync_params.mailbox.clone(),
        contact: page.sync_params.contact.clone(),
        e2ee: page.sync_params.e2ee.clone(),
    };
    let had_page_sync = table
        .as_ref()
        .is_some_and(|t| apply_page_sync(&mut sync, t));
    if !had_page_sync || sync.cursor(1).is_empty() {
        // MX syncs these over GraphQL here; asking the socket with sync params
        // returns the same snapshot.
        tracing::info!(
            had_page_sync,
            "no usable page sync data, syncing from scratch"
        );
        sync.reset_to_sync_params(1, CHANNEL_MAILBOX);
        sync.reset_to_sync_params(2, CHANNEL_CONTACT);
        sync.reset_to_sync_params(95, CHANNEL_CONTACT);
    }
    let ptks = table.as_ref().map(parent_thread_keys).unwrap_or_default();

    let cfg = ClientConfig {
        app_id: page.app_id.clone(),
        version_id: page.version_id,
        parent_thread_keys: ptks,
    };
    let socket = Socket::new(SocketOptions {
        ws_url: http.endpoints().dgw_lightspeed_wss(),
        origin: http.endpoints().base.clone(),
        cookie_header: http.cookies().header(),
        user_agent: http.user_agent().to_string(),
        facebook: true,
        logging_id: page.dgw_logging_id,
        app_stream_group: page.dgw_app_stream_group.clone(),
        app_id: page.app_id.clone(),
        user_id: page.user_id.to_string(),
        device_id: store::device_id(page.device_id.as_deref()),
    });
    let client = Client::new(socket, cfg, sync, client_events);
    let _ = internal.send(Internal::Ready {
        client: client.clone(),
        http: http.clone(),
        me: page.user_id,
        name: page.name.clone(),
        page: table.map(Box::new),
        encrypted: Box::new(encrypted::Seed::from_page(&page, &http)),
    });
    Ok((client, http))
}

#[cfg(test)]
mod forward_tests {
    use super::*;

    fn attachment(kind: AttachmentKind, url: Option<&str>) -> AttachmentSummary {
        AttachmentSummary::new(kind, "x", url.map(str::to_string))
    }

    #[test]
    fn text_and_files_are_sent_again_links_go_in_the_text() {
        let m = ChatMessage {
            text: "  look  ".into(),
            attachments: vec![
                attachment(AttachmentKind::Image, Some("https://cdn/p.jpg")),
                attachment(AttachmentKind::Link, Some("https://example.com/a")),
                attachment(AttachmentKind::Sticker, Some("https://cdn/s.png")),
                attachment(AttachmentKind::File, None),
            ],
            ..Default::default()
        };
        let plan = ForwardPlan::of(&m);
        assert_eq!(plan.text, "look\nhttps://example.com/a");
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].kind, AttachmentKind::Image);
        // The sticker, and the file with nothing to download.
        assert_eq!(plan.skipped, 2);
    }

    #[test]
    fn a_link_already_in_the_text_is_not_repeated() {
        let m = ChatMessage {
            text: "see https://example.com/a".into(),
            attachments: vec![attachment(
                AttachmentKind::Link,
                Some("https://example.com/a"),
            )],
            ..Default::default()
        };
        let plan = ForwardPlan::of(&m);
        assert_eq!(plan.text, "see https://example.com/a");
        assert_eq!(plan.skipped, 0);
    }

    #[test]
    fn unsent_and_sticker_only_messages_send_nothing() {
        let unsent = ChatMessage {
            text: "gone".into(),
            unsent: true,
            ..Default::default()
        };
        assert!(ForwardPlan::of(&unsent).is_empty());
        let sticker = ChatMessage {
            attachments: vec![attachment(
                AttachmentKind::Sticker,
                Some("https://cdn/s.png"),
            )],
            ..Default::default()
        };
        let plan = ForwardPlan::of(&sticker);
        assert!(plan.is_empty());
        assert_eq!(plan.skipped, 1);
    }
}
