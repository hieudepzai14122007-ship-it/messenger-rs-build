//! Encrypted chats in the app: this computer's device keys, registering it as
//! a device of the account, one connection to the encrypted-chat server kept
//! up with reconnects, and turning that server's messages into the UI's.
//!
//! The server keeps no history of encrypted chats, so their messages are kept
//! on this computer (`store::save_e2ee_history`). Only messages that arrive
//! after this computer was set up can be read.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;

use super::{Backend, Internal, backoff, store};
use crate::e2ee::binary::{GROUP_SERVER, Jid, MESSENGER_SERVER};
use crate::e2ee::client::{
    Client, DisconnectReason, Event, LoginInfo, RetryState, Sent, SharedStore,
};
use crate::e2ee::convert::{Content, Draft, Incoming, MessageRef};
use crate::e2ee::media;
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
/// After a failed write of the device store, the next try.
const SAVE_RETRY_DELAY: Duration = Duration::from_secs(30);
/// How long [`Encrypted::stop`] waits for the task, then for the connection.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// Messenger web's app id, used if the page does not give one.
const MESSENGER_WEB_APP_ID: i64 = 2_220_391_788_200_892;
/// Read receipts name at most this many messages.
const MAX_READ_IDS: usize = 50;

/// Shown for a message this computer could not decrypt.
pub(crate) const UNDECRYPTABLE_TEXT: &str = "This encrypted message couldn't be read on this \
     computer. It may have been sent before this computer was set up for encrypted chats.";

/// What the Messenger page gives to start encrypted chats.
#[derive(Clone)]
pub(super) struct Seed {
    fbid: String,
    pub(super) app_id: i64,
    /// The page's web session id: the encrypted backup names this computer by it.
    pub(super) registration_id: String,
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
            registration_id: init.session_id.clone(),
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
        chats: Vec<(ThreadKey, KeptChat)>,
        generation: u64,
    },
    Event(Box<Event>),
    Save(DeviceSave),
}

/// The device store the task opened, and its file.
struct DeviceFile {
    store: SharedStore,
    /// The files' generation when the store was read.
    generation: u64,
    /// Number of the newest copy taken of the store, and of the newest written:
    /// an older copy never lands on disk after a newer one.
    taken: AtomicU64,
    written: Mutex<u64>,
}

/// A copy of the device store to write.
struct Snapshot {
    number: u64,
    json: String,
}

impl DeviceFile {
    fn new(store: SharedStore, generation: u64) -> Self {
        Self {
            store,
            generation,
            taken: AtomicU64::new(0),
            written: Mutex::new(0),
        }
    }

    fn snapshot(&self) -> Snapshot {
        let store = self.store.lock().expect("device store lock");
        Snapshot {
            number: self.taken.fetch_add(1, Ordering::Relaxed) + 1,
            json: store.to_json(),
        }
    }

    /// Write `snapshot` unless a newer one is on disk. `false`: it failed.
    fn write(&self, snapshot: &Snapshot) -> bool {
        self.write_with(snapshot, |json| {
            store::save_e2ee_device(self.generation, json)
        })
    }

    fn write_with(
        &self,
        snapshot: &Snapshot,
        save: impl FnOnce(&str) -> anyhow::Result<()>,
    ) -> bool {
        let mut written = self.written.lock().expect("device file lock");
        if snapshot.number <= *written {
            return true;
        }
        match save(&snapshot.json) {
            Ok(()) => {
                *written = snapshot.number;
                true
            }
            Err(e) => {
                tracing::warn!(
                    error = format!("{e:#}"),
                    "could not save the encryption keys"
                );
                false
            }
        }
    }
}

/// Write the changed chats, then this copy of the device store, and answer
/// `done`. In that order: once the store on disk has read a message, the
/// message cannot be decrypted again.
pub(super) struct DeviceSave {
    device: Arc<DeviceFile>,
    snapshot: Snapshot,
    done: oneshot::Sender<bool>,
}

type DeviceSlot = Arc<OnceLock<Arc<DeviceFile>>>;

/// The encrypted-chat connection of a session; stopped when dropped.
pub(super) struct Encrypted {
    /// `None` once stopped.
    task: Option<JoinHandle<()>>,
    retry: Arc<Notify>,
    client: Option<Client>,
    device: DeviceSlot,
}

impl Encrypted {
    pub(super) fn start(
        seed: Seed,
        http: HttpClient,
        out: mpsc::UnboundedSender<Internal>,
    ) -> Self {
        let retry = Arc::new(Notify::new());
        let device = DeviceSlot::default();
        let task = tokio::spawn(run(seed, http, out, retry.clone(), device.clone()));
        Self {
            task: Some(task),
            retry,
            client: None,
            device,
        }
    }

    /// Whether the task still runs: it ends when encrypted chats failed for good.
    pub(super) fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// End the task and its connection, and wait for that (not for long), so no
    /// message or key change comes after. The device is saved on drop.
    pub(super) async fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = tokio::time::timeout(STOP_TIMEOUT, task).await;
        }
        if let Some(client) = self.client.take() {
            let _ = tokio::time::timeout(STOP_TIMEOUT, client.close()).await;
        }
    }

    /// Reconnect now instead of waiting.
    pub(super) fn retry(&self) {
        self.retry.notify_one();
    }

    /// This computer's encrypted-chat identity key pair, once the keys are open.
    pub(super) fn identity(&self) -> Option<crate::e2ee::signal::KeyPair> {
        let device = self.device.get()?;
        let keys = &device.store.lock().expect("device store lock").keys;
        Some(crate::e2ee::signal::KeyPair {
            private: keys.identity_private,
            public: keys.identity_public,
        })
    }
}

impl Drop for Encrypted {
    fn drop(&mut self) {
        // The task's own copy of the client closes the connection as it ends.
        if let Some(task) = &self.task {
            task.abort();
        }
        // Write what the task had not saved yet: a lost session step would make
        // our next messages look like repeats to the people we write to.
        if let Some(device) = self.device.get() {
            device.write(&device.snapshot());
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

/// What is kept on disk of an encrypted chat.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct KeptChat {
    messages: Vec<ChatMessage>,
    /// Ids of the messages removed for us only.
    #[serde(default)]
    removed: Vec<String>,
}

impl KeptChat {
    /// Only the list of messages unless some were removed: that is what every
    /// build reads.
    fn to_json(&self) -> serde_json::Result<String> {
        if self.removed.is_empty() {
            serde_json::to_string(&self.messages)
        } else {
            serde_json::to_string(self)
        }
    }

    fn from_json(json: &str) -> serde_json::Result<Self> {
        if json.trim_start().starts_with('[') {
            let messages = serde_json::from_str(json)?;
            Ok(Self {
                messages,
                removed: Vec::new(),
            })
        } else {
            serde_json::from_str(json)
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
    /// The write in progress: the next one waits for it, so an older copy of a
    /// chat can never land on disk after a newer one.
    last_write: Option<tokio::task::JoinHandle<()>>,
    /// Number of the newest write.
    writes: u64,
    unwritten: Arc<Mutex<Unwritten>>,
}

/// The chats handed to a write that are not on disk yet.
#[derive(Default)]
struct Unwritten {
    /// The newest write each chat was handed to.
    chats: HashMap<ThreadKey, u64>,
    /// Number of the newest write that ended.
    ended: u64,
}

impl Kept {
    /// The chat was deleted: nothing of it is left to write.
    pub(super) fn forget(&mut self, thread: ThreadKey) {
        self.dirty.remove(&thread);
        self.unwritten().chats.remove(&thread);
    }

    fn unwritten(&self) -> std::sync::MutexGuard<'_, Unwritten> {
        self.unwritten.lock().expect("unwritten chats lock")
    }

    /// Wait for the write in progress, so its files are on disk.
    pub(super) async fn finish(&mut self) {
        if let Some(write) = &mut self.last_write {
            let _ = write.await;
            self.last_write = None;
        }
    }

    /// The changed chats, and the ones an earlier write could not save, handed
    /// to a new write; returns its number.
    fn start_write(&mut self) -> (u64, Vec<ThreadKey>) {
        self.writes += 1;
        let number = self.writes;
        let mut unwritten = self.unwritten.lock().expect("unwritten chats lock");
        let ended = unwritten.ended;
        let failed = unwritten.chats.iter().filter(|(_, n)| **n <= ended);
        self.dirty.extend(failed.map(|(thread, _)| *thread));
        let chats: Vec<ThreadKey> = self.dirty.drain().collect();
        unwritten.chats.extend(chats.iter().map(|t| (*t, number)));
        (number, chats)
    }
}

/// Write `chats` as write `number`. `false` if they, or chats of an earlier
/// write, are not on disk.
fn write_chats(
    unwritten: &Mutex<Unwritten>,
    number: u64,
    chats: Vec<(ThreadKey, KeptChat)>,
    save: impl Fn(ThreadKey, &str) -> anyhow::Result<()>,
    delete: impl Fn(ThreadKey) -> anyhow::Result<()>,
) -> bool {
    let lock = || unwritten.lock().expect("unwritten chats lock");
    for (thread, chat) in chats {
        // Deleted since.
        if !lock().chats.contains_key(&thread) {
            continue;
        }
        let saved = chat
            .to_json()
            .map_err(anyhow::Error::from)
            .and_then(|json| save(thread, &json));
        let result = saved.and_then(|()| {
            let mut unwritten = lock();
            match unwritten.chats.get(&thread) {
                Some(n) if *n == number => {
                    unwritten.chats.remove(&thread);
                    Ok(())
                }
                // A newer copy is on its way.
                Some(_) => Ok(()),
                // Deleted while it was being written: its file must not stay.
                None => {
                    drop(unwritten);
                    delete(thread)
                }
            }
        });
        if let Err(e) = result {
            tracing::warn!(
                thread,
                error = format!("{e:#}"),
                "could not keep encrypted messages"
            );
        }
    }
    let mut unwritten = lock();
    unwritten.ended = number;
    unwritten.chats.values().all(|n| *n > number)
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

/// What `device.json` holds.
enum Stored {
    Ours(Box<DeviceStore>),
    /// The keys of another account.
    Other,
    Damaged,
}

fn read_device(json: &str, fbid: &str) -> Result<Stored, StoreError> {
    match DeviceStore::from_json(json) {
        Ok(s) if s.fbid == fbid => Ok(Stored::Ours(Box::new(s))),
        Ok(_) => Ok(Stored::Other),
        Err(e @ StoreError::Version) => Err(e),
        Err(e) => {
            tracing::warn!(error = %e, "unreadable encrypted chat keys: starting over");
            Ok(Stored::Damaged)
        }
    }
}

/// The device store for `fbid` (new keys if there is none, it is damaged, or
/// it belongs to another account) and the kept messages. Returns the files' generation too.
#[allow(clippy::type_complexity)]
fn open(fbid: &str) -> anyhow::Result<(DeviceStore, Vec<(ThreadKey, KeptChat)>, u64)> {
    let stored = store::load_e2ee_device()?
        .map(|json| read_device(&json, fbid))
        .transpose()?;
    let device = match stored {
        Some(Stored::Ours(d)) => *d,
        other => {
            match other {
                Some(Stored::Other) => {
                    tracing::info!("encrypted chat keys belong to another account: starting over");
                    // That account's keys and messages go.
                    store::delete_e2ee()?;
                }
                // Only the keys are lost: the kept messages exist nowhere else.
                Some(Stored::Damaged) => store::set_aside_e2ee_device()?,
                _ => {}
            }
            let d = DeviceStore::new(fbid, DeviceKeys::generate());
            store::save_e2ee_device(store::e2ee_generation(), &d.to_json())?;
            d
        }
    };
    let generation = store::e2ee_generation();
    let mut history = Vec::new();
    for (thread, json) in store::load_e2ee_history()? {
        match KeptChat::from_json(&json) {
            Ok(chat) => history.push((thread, chat)),
            Err(e) => tracing::warn!(thread, error = %e, "unreadable kept messages"),
        }
    }
    Ok((device, history, generation))
}

/// Copy the device store, off the async threads (it can be large).
async fn take_snapshot(device: &Arc<DeviceFile>) -> Option<Snapshot> {
    let device = device.clone();
    tokio::task::spawn_blocking(move || device.snapshot())
        .await
        .inspect_err(|e| tracing::warn!(error = %e, "could not save the encryption keys"))
        .ok()
}

/// Have the backend loop write the changed chats, then `snapshot`.
fn ask_save(
    device: &Arc<DeviceFile>,
    snapshot: Snapshot,
    out: &mpsc::UnboundedSender<Internal>,
) -> oneshot::Receiver<bool> {
    let (done, answer) = oneshot::channel();
    let _ = out.send(Internal::Encrypted(Update::Save(DeviceSave {
        device: device.clone(),
        snapshot,
        done,
    })));
    answer
}

/// Save the chats changed so far and the device store, and wait for it.
async fn save_device(device: &Arc<DeviceFile>, out: &mpsc::UnboundedSender<Internal>) {
    if let Some(snapshot) = take_snapshot(device).await {
        let _ = ask_save(device, snapshot, out).await;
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
    let device = Arc::new(DeviceFile::new(store.clone(), generation));
    let _ = slot.set(device.clone());
    // Kept over reconnects: other devices ask again for messages sent before.
    let mut resend = Arc::new(RetryState::default());
    let mut cat = Cat {
        token: seed.cat.clone(),
        expiry: seed.cat_expiry,
    };
    let mut attempt = 0u32;
    // Set after registering again because the server logged this device out;
    // a second logout in a row stops trying.
    let mut new_device = false;
    loop {
        let (end, connected) = connect_once(&seed, &http, &device, &mut cat, &resend, &out).await;
        send(Update::Client(None));
        save_device(&device, &out).await;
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
                resend = Arc::new(RetryState::default());
                save_device(&device, &out).await;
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
    device: &Arc<DeviceFile>,
    cat: &mut Cat,
    resend: &Arc<RetryState>,
    out: &mpsc::UnboundedSender<Internal>,
) -> (End, bool) {
    let store = &device.store;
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
        save_device(device, out).await;
    }

    let (tx, rx) = mpsc::unbounded_channel();
    let login = LoginInfo {
        fbid: seed.fbid.clone(),
        cat: cat.token.clone(),
        client_revision: seed.client_revision,
        url: seed.url.clone(),
        origin: seed.origin.clone(),
    };
    let client = match Client::connect(&login, store.clone(), tx, resend.clone()).await {
        Ok(c) => CloseOnDrop(c),
        Err(e) => return (End::Retry(e.to_string()), false),
    };
    let mut link = Link {
        out,
        client: Some(&client.0),
        connected: false,
        save_at: None,
        waiting: Vec::new(),
    };
    let end = follow(&mut link, rx, device).await;
    (end, link.connected)
}

/// A connection being followed: passes its events on to the backend loop, and
/// collects what asks for the device store to be saved.
struct Link<'a> {
    out: &'a mpsc::UnboundedSender<Internal>,
    client: Option<&'a Client>,
    connected: bool,
    /// When the changed device store is written at the latest.
    save_at: Option<tokio::time::Instant>,
    /// Who waits for everything up to now to be on disk ([`Event::Save`]).
    waiting: Vec<oneshot::Sender<bool>>,
}

impl Link<'_> {
    fn send(&self, u: Update) {
        let _ = self.out.send(Internal::Encrypted(u));
    }

    /// Handle one event; `Some` when it ends the connection.
    fn on_event(&mut self, ev: Event) -> Option<End> {
        match ev {
            Event::Connected => {
                self.connected = true;
                if let Some(client) = self.client {
                    tracing::info!(jid = %client.own_jid(), "encrypted chats connected");
                    self.send(Update::Client(Some(client.clone())));
                }
                self.send(Update::State(EncryptionState::Ready));
            }
            Event::StoreChanged => {
                self.save_at
                    .get_or_insert_with(|| tokio::time::Instant::now() + DEVICE_SAVE_DELAY);
            }
            Event::Save { done, .. } => self.waiting.push(done),
            Event::Disconnected(reason) => return Some(end_of(&reason)),
            ev => self.send(Update::Event(Box::new(ev))),
        }
        None
    }
}

/// Pass the connection's events on until it ends, and save the device store
/// as it changes: one write at a time, shared by all who asked before it.
async fn follow(
    link: &mut Link<'_>,
    mut rx: mpsc::UnboundedReceiver<Event>,
    device: &Arc<DeviceFile>,
) -> End {
    /// The write in progress, and who waits for it.
    struct Write {
        answer: oneshot::Receiver<bool>,
        waiting: Vec<oneshot::Sender<bool>>,
    }
    let mut write: Option<Write> = None;
    loop {
        let save_at = link.save_at;
        let due = tokio::select! {
            ev = rx.recv() => {
                let Some(ev) = ev else {
                    return End::Retry("the connection closed".into());
                };
                if let Some(end) = link.on_event(ev) {
                    return end;
                }
                false
            }
            saved = async { (&mut write.as_mut().expect("a write runs").answer).await },
                if write.is_some() =>
            {
                let saved = saved.unwrap_or(false);
                for done in write.take().into_iter().flat_map(|w| w.waiting) {
                    let _ = done.send(saved);
                }
                if !saved {
                    link.save_at
                        .get_or_insert_with(|| tokio::time::Instant::now() + SAVE_RETRY_DELAY);
                }
                false
            }
            _ = tokio::time::sleep_until(save_at.unwrap_or_else(tokio::time::Instant::now)),
                if save_at.is_some() && write.is_none() => true,
        };
        if write.is_some() || (!due && link.waiting.is_empty()) {
            continue;
        }
        let waiting = std::mem::take(&mut link.waiting);
        link.save_at = None;
        let Some(snapshot) = take_snapshot(device).await else {
            link.save_at = Some(tokio::time::Instant::now() + SAVE_RETRY_DELAY);
            continue;
        };
        // Messages decrypted while the copy was taken may be in it as read:
        // they go to the backend loop before the copy, so they are kept first.
        for _ in 0..rx.len() {
            if let Ok(ev) = rx.try_recv()
                && let Some(end) = link.on_event(ev)
            {
                return end;
            }
        }
        write = Some(Write {
            answer: ask_save(device, snapshot, link.out),
            waiting,
        });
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

/// The attachment of a received photo, video, voice message, file or
/// sticker. Its links are `e2ee-media:` references: the file is downloaded
/// and decrypted when it is shown or opened.
pub(super) fn media_attachment(
    kind: AttachmentKind,
    voice: bool,
    file_name: Option<String>,
    transport: &[u8],
) -> AttachmentSummary {
    let Some(m) = media::read_transport(kind, transport) else {
        // Nothing to download: a named placeholder.
        let kind = if voice { AttachmentKind::Audio } else { kind };
        let title = file_name.unwrap_or_else(|| media_title(kind, voice).to_string());
        return AttachmentSummary::new(kind, title, None);
    };
    // Messenger sends some photos (and GIFs) as videos with an image type.
    let kind = if kind == AttachmentKind::Video && m.file.mime.starts_with("image/") {
        AttachmentKind::Image
    } else {
        kind
    };
    let title = file_name.unwrap_or_else(|| media_title(kind, voice).to_string());
    let url = m.file.to_url();
    let preview_url = match kind {
        AttachmentKind::Image | AttachmentKind::Sticker => Some(url.clone()),
        AttachmentKind::Video => m.thumbnail.as_ref().map(media::MediaRef::to_url),
        _ => None,
    };
    AttachmentSummary {
        preview_url,
        width: m.width.min(20_000),
        height: m.height.min(20_000),
        duration_ms: i64::from(m.seconds) * 1000,
        ..AttachmentSummary::new(kind, title, Some(url))
    }
}

/// A file to send to an encrypted chat.
pub(super) struct OutgoingFile {
    pub path: std::path::PathBuf,
    /// Photo, sticker, video, voice message (`Audio`) or any other file (`File`).
    pub kind: AttachmentKind,
    pub mime: &'static str,
    /// Name shown for documents.
    pub file_name: String,
    /// Photos and stickers: their size, read before sending.
    pub width: u32,
    pub height: u32,
    /// Voice messages: their length.
    pub duration_ms: i64,
}

/// A sent file: the message, and the link to its uploaded copy (so it can
/// be opened like a received one).
pub(super) struct SentMedia {
    pub sent: Sent,
    pub url: Option<String>,
}

fn what(kind: AttachmentKind) -> &'static str {
    match kind {
        AttachmentKind::Image => "photo",
        AttachmentKind::Video => "video",
        AttachmentKind::Audio => "voice message",
        _ => "file",
    }
}

/// Encrypt, upload and send a file (whatsmeow `Upload`, then the message
/// mautrix-meta builds for its kind).
async fn send_media(
    client: &Client,
    http: &HttpClient,
    chat: &Jid,
    id: &str,
    file: &OutgoingFile,
    reply_to: Option<&MessageRef>,
) -> Result<SentMedia, String> {
    use crate::e2ee::convert::OutgoingMedia;
    let noun = what(file.kind);
    let cache = super::media::cache_generation();
    let data = tokio::fs::read(&file.path)
        .await
        .map_err(|e| format!("Could not read the {noun}: {e}"))?;
    let gif = file.kind == AttachmentKind::Image && file.mime == "image/gif";
    let (kind, media_kind) = match file.kind {
        // Messenger takes GIFs in a video message (mautrix-meta `reuploadMediaToWhatsApp`).
        AttachmentKind::Image if gif => (OutgoingMedia::Video, media::MediaKind::Video),
        AttachmentKind::Image => (OutgoingMedia::Image, media::MediaKind::Image),
        AttachmentKind::Sticker => (OutgoingMedia::Sticker, media::MediaKind::Image),
        AttachmentKind::Video => (OutgoingMedia::Video, media::MediaKind::Video),
        AttachmentKind::Audio => (OutgoingMedia::Voice, media::MediaKind::Audio),
        _ => (OutgoingMedia::Document, media::MediaKind::Document),
    };
    let (encrypted, video_info) = tokio::task::spawn_blocking(move || {
        let video_info = (kind == OutgoingMedia::Video && !gif).then(|| media::mp4_info(&data));
        let data = if kind == OutgoingMedia::Image {
            media::trim_png_trailer(&data)
        } else {
            &data[..]
        };
        (media::encrypt(data, media_kind), video_info)
    })
    .await
    .map_err(|e| e.to_string())?;
    let conn = client.media_conn().await.map_err(|e| e.to_string())?;
    let uploaded = media::upload(
        http.upload_http(),
        &conn,
        &http.endpoints().base,
        http.user_agent(),
        &encrypted,
    )
    .await
    .map_err(|e| format!("Could not upload the {noun}: {e}"))?;
    tracing::info!(
        size = encrypted.file_length,
        kind = noun,
        "encrypted media uploaded"
    );
    let now = now_secs();
    let transport = match kind {
        OutgoingMedia::Image => media::image_transport(
            &encrypted,
            &uploaded,
            file.mime,
            file.width,
            file.height,
            now,
        ),
        OutgoingMedia::Sticker => media::sticker_transport(
            &encrypted,
            &uploaded,
            file.mime,
            file.width,
            file.height,
            now,
        ),
        OutgoingMedia::Video if gif => media::gif_transport(
            &encrypted,
            &uploaded,
            file.mime,
            (file.width, file.height),
            now,
        ),
        OutgoingMedia::Video => {
            let (size, seconds) = video_info.unwrap_or_default();
            media::video_transport(&encrypted, &uploaded, file.mime, size, seconds, now)
        }
        OutgoingMedia::Voice => {
            let seconds = u32::try_from((file.duration_ms + 999) / 1000).unwrap_or(0);
            media::audio_transport(&encrypted, &uploaded, file.mime, seconds, now)
        }
        OutgoingMedia::Document => media::document_transport(&encrypted, &uploaded, file.mime, now),
    };
    let draft = Draft::Media {
        kind,
        transport: &transport,
        caption: "",
        file_name: &file.file_name,
        reply_to,
    };
    let sent = client.send_as(chat, &draft, id).await;
    let sent = sent.map_err(|e| e.to_string())?;
    let read_as = match kind {
        OutgoingMedia::Document => AttachmentKind::File,
        OutgoingMedia::Video => AttachmentKind::Video,
        _ => file.kind,
    };
    let url = match media::read_transport(read_as, &transport) {
        Some(m) => {
            // The file is here already: no need to download it to open it.
            let path = file.path.clone();
            let r = m.file.clone();
            let _ = tokio::task::spawn_blocking(move || super::media::keep_sent(&path, &r, cache))
                .await;
            Some(m.file.to_url())
        }
        None => None,
    };
    Ok(SentMedia { sent, url })
}

/// What an incoming encrypted message does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Action {
    /// A message to show; `is_group` is used if its chat must be created.
    Show {
        message: Box<ChatMessage>,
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
        /// Mentions in `text`, written `@<id>` until named.
        mentions: Vec<crate::model::Mention>,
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
    let origin = Origin {
        thread,
        is_group,
        id: info.id.clone(),
        actor,
        from_me: info.from_me,
        timestamp_ms: info.timestamp * 1000,
    };
    message_action(origin, incoming)
}

/// Who sent a message, where and when.
pub(super) struct Origin {
    pub thread: ThreadKey,
    pub is_group: bool,
    pub id: String,
    pub actor: i64,
    pub from_me: bool,
    pub timestamp_ms: i64,
}

/// What a decrypted message does in its chat (live or from the backup).
pub(super) fn message_action(origin: Origin, incoming: Incoming) -> Option<Action> {
    let Origin {
        thread,
        is_group,
        id,
        actor,
        from_me,
        timestamp_ms,
    } = origin;
    let mut message = ChatMessage {
        id,
        thread,
        sender_id: actor,
        timestamp_ms,
        outgoing: from_me,
        reply_to: incoming.reply_to.as_ref().map(|r| ReplyTo {
            message_id: r.id.clone(),
            sender_id: user_of(&r.sender),
            sender_name: String::new(),
            text: "Message".into(),
        }),
        ..Default::default()
    };
    let mentioned = incoming.mentioned;
    match incoming.content? {
        Content::Text(text) => message.text = text,
        Content::Media {
            kind,
            voice,
            caption,
            file_name,
            transport,
        } => {
            message.text = caption;
            message.attachments.push(media_attachment(
                kind,
                voice,
                file_name.filter(|n| !n.is_empty()),
                &transport,
            ));
        }
        Content::Link {
            text,
            url,
            title,
            description,
        } => {
            message.text = if text.is_empty() { url.clone() } else { text };
            let title = if title.is_empty() { url.clone() } else { title };
            message.attachments.push(AttachmentSummary {
                description,
                ..AttachmentSummary::new(AttachmentKind::Link, title, Some(url))
            });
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
            let (text, mentions) = crate::mentions::from_encrypted(&text, &mentioned);
            return Some(Action::Edit {
                thread,
                target: target.id,
                actor,
                text,
                mentions,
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
    if !mentioned.is_empty() {
        let (text, mentions) = crate::mentions::from_encrypted(&message.text, &mentioned);
        message.text = text;
        message.mentions = mentions;
    }
    Some(Action::Show {
        message: Box::new(message),
        is_group,
    })
}

// ---- The backend side ----

impl Backend {
    /// The encrypted-chat connection of the session, if started.
    pub(super) fn encrypted_task(&self) -> Option<&Encrypted> {
        self.session.as_ref().and_then(|s| s.encrypted.as_ref())
    }

    /// The encrypted-chat client, when connected.
    pub(super) fn e2ee_client(&self) -> Option<Client> {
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
                // Media of encrypted chats downloads through the connected client.
                let origin = self
                    .session
                    .as_ref()
                    .and_then(|s| s.http.as_ref())
                    .map(|h| h.endpoints().base.clone());
                let source = client
                    .clone()
                    .zip(origin)
                    .map(|(client, origin)| super::media::E2eeSource { client, origin });
                self.media.set_e2ee(source);
                if let Some(e) = self.session.as_mut().and_then(|s| s.encrypted.as_mut()) {
                    e.client = client;
                }
            }
            Update::History { chats, generation } => {
                let mut events = Vec::new();
                for (thread, chat) in chats {
                    // Removed before the kept messages were loaded.
                    if chat.messages.iter().any(|m| {
                        self.mapper.is_removed(thread, &m.id) && !chat.removed.contains(&m.id)
                    }) {
                        self.kept.dirty.insert(thread);
                    }
                    for id in self.mapper.add_removed(thread, chat.removed) {
                        events.push(UiEvent::MessageRemoved { thread, id });
                    }
                    let added = self.mapper.add_kept(thread, chat.messages);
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
            Update::Save(save) => self.write_kept(Some(save)),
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
                    message: Box::new(message),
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
            Event::ChatState(state) => {
                let user: i64 = state.sender.user.parse().unwrap_or(0);
                let Some(thread) = thread_of(&state.chat) else {
                    return;
                };
                // Our own other devices typing are not shown.
                if user == 0 || user == self.mapper.me() {
                    return;
                }
                let name = self
                    .mapper
                    .contact_name(user)
                    .unwrap_or_default()
                    .to_string();
                self.emit(UiEvent::Typing {
                    thread,
                    user_id: user,
                    name,
                    typing: state.composing,
                });
            }
            // Handled by the task.
            Event::Connected
            | Event::Disconnected(_)
            | Event::StoreChanged
            | Event::Save { .. } => {}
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
                let events = self.mapper.put_encrypted(*message, is_group);
                self.emit_all(events);
                self.keep(thread);
                self.ask_unknown_people();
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
                mut text,
                mut mentions,
            } => {
                let allowed = self
                    .mapper
                    .message(thread, &target)
                    .is_some_and(|m| m.sender_id == actor && !m.unsent);
                self.mapper.name_mentions(&mut text, &mut mentions);
                if allowed
                    && let Some((_, after)) = self.mapper.update_message(thread, &target, |m| {
                        m.text = text;
                        m.mentions = mentions;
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
        self.write_kept(None);
    }

    /// Write the changed chats, then the device store if asked (dropping
    /// `device` tells whoever asked that nothing was saved).
    fn write_kept(&mut self, device: Option<DeviceSave>) {
        let Some(generation) = self.kept.generation else {
            return;
        };
        let (number, chats) = self.kept.start_write();
        if chats.is_empty() && device.is_none() {
            return;
        }
        // Copy the messages here; turning them into JSON (whole chats, which can be
        // long) happens off the backend loop.
        let chats: Vec<(ThreadKey, KeptChat)> = chats
            .into_iter()
            .map(|thread| {
                let chat = KeptChat {
                    messages: self.mapper.messages_of(thread),
                    removed: self.mapper.removed_of(thread),
                };
                (thread, chat)
            })
            .collect();
        let unwritten = self.kept.unwritten.clone();
        let previous = self.kept.last_write.take();
        self.kept.last_write = Some(tokio::spawn(async move {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let _ = tokio::task::spawn_blocking(move || {
                let kept = write_chats(
                    &unwritten,
                    number,
                    chats,
                    |thread, json| store::save_e2ee_history(generation, thread, json),
                    store::delete_e2ee_history,
                );
                if let Some(d) = device {
                    let _ = d.done.send(kept && d.device.write(&d.snapshot));
                }
            })
            .await;
        }));
    }

    /// Logged out: forget the encrypted chats of this computer.
    pub(super) fn forget_encrypted(&mut self) {
        self.kept = Kept::default();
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

    /// Tell an encrypted chat we are typing, or stopped (mautrix-meta
    /// `HandleMatrixTyping`: a chat state to the chat's JID).
    pub(super) fn send_encrypted_typing(&mut self, thread: ThreadKey, typing: bool) {
        let Some(client) = self.e2ee_client() else {
            return;
        };
        let chat = chat_jid(thread, self.is_group(thread));
        tokio::spawn(async move {
            if let Err(e) = client.send_chat_state(&chat, typing).await {
                tracing::debug!(thread, error = %e, "typing indicator not sent");
            }
        });
    }

    /// An encrypted chat was opened: tell the others what we read, unless
    /// "Seen" is turned off.
    pub(super) fn open_encrypted(&mut self, thread: ThreadKey) {
        if !self.privacy.seen {
            return self.read_quietly(thread);
        }
        let unread = self.mapper.unread_from_others(thread);
        // Shown read even with no receipt to send (a chat marked unread here).
        let read_to = self.mapper.thread(thread).map_or(0, |t| t.last_activity_ms);
        if let Some(ev) = self.mapper.mark_read(thread, read_to) {
            self.emit(ev);
        }
        if unread.is_empty() {
            return;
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
    /// `otid`, which has the form of Messenger's ids, is its message id: tried
    /// again with the same one, nobody gets it twice.
    pub(super) fn send_encrypted_text(
        &mut self,
        thread: ThreadKey,
        otid: String,
        text: String,
        reply_to: Option<String>,
        mentions: Vec<crate::model::Mention>,
    ) {
        let Some(client) = self.e2ee_client() else {
            let result = Err("Encrypted chats are not connected.".to_string());
            return self.on_internal(Internal::SendDone {
                thread,
                otid,
                result,
            });
        };
        let chat = chat_jid(thread, self.is_group(thread));
        let reply = reply_to.and_then(|id| self.mapper.message(thread, &id).map(target_of));
        let tx = self.internal_tx.clone();
        let (text, mentioned) = crate::mentions::to_encrypted(&text, &mentions);
        tokio::spawn(async move {
            let draft = Draft::Text {
                text: &text,
                reply_to: reply.as_ref(),
                mentioned: &mentioned,
            };
            let result = client.send_as(&chat, &draft, &otid).await.map_err(|e| {
                tracing::warn!(thread, error = %e, "sending an encrypted message failed");
                e.to_string()
            });
            let _ = tx.send(Internal::EncryptedSent {
                thread,
                otid,
                result,
                media_url: None,
            });
        });
    }

    /// Send a file to an encrypted chat: encrypted on this computer, uploaded,
    /// then sent with its key (its pending copy is shown).
    pub(super) fn send_encrypted_file(
        &mut self,
        thread: ThreadKey,
        otid: String,
        file: OutgoingFile,
        reply_to: Option<String>,
    ) {
        let (Some(client), Some(http)) = (self.e2ee_client(), self.http().cloned()) else {
            let result = Err("Encrypted chats are not connected.".to_string());
            return self.on_internal(Internal::SendDone {
                thread,
                otid,
                result,
            });
        };
        let chat = chat_jid(thread, self.is_group(thread));
        let reply = reply_to.and_then(|id| self.mapper.message(thread, &id).map(target_of));
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result = send_media(&client, &http, &chat, &otid, &file, reply.as_ref())
                .await
                .map_err(|e| {
                    tracing::warn!(thread, error = %e, "sending an encrypted file failed");
                    e
                });
            let (result, media_url) = match result {
                Ok(m) => (Ok(m.sent), m.url),
                Err(e) => (Err(e), None),
            };
            let _ = tx.send(Internal::EncryptedSent {
                thread,
                otid,
                result,
                media_url,
            });
        });
    }

    /// The server took (or refused) an encrypted message we sent.
    pub(super) fn encrypted_sent(
        &mut self,
        thread: ThreadKey,
        otid: String,
        result: Result<Sent, String>,
        media_url: Option<String>,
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
            // The uploaded copy: opens (and is kept) like a received file.
            if let (Some(url), Some(a)) = (media_url, message.attachments.first_mut()) {
                // A sticker shows its file; the link it was picked by expires.
                if a.kind == AttachmentKind::Sticker {
                    a.preview_url = Some(url.clone());
                }
                a.url = Some(url);
            }
            self.emit(UiEvent::SendResult {
                thread,
                otid,
                result: Ok(sent.id),
            });
            let is_group = self.is_group(thread);
            self.apply_action(Action::Show {
                message: Box::new(message),
                is_group,
            });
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
        let chat = chat_jid(thread, self.is_group(thread));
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
                    if let Err(e) = client.send(&chat, &draft).await {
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
                    m.mentions = crate::mentions::carry_over(&m.text, &text, &m.mentions);
                    m.text = text.clone();
                    m.edited = true;
                }) else {
                    return;
                };
                // The mentions still in the text go with the edit.
                let (text, mentioned) = crate::mentions::to_encrypted(&after.text, &after.mentions);
                self.emit_updated(after);
                tokio::spawn(async move {
                    let draft = Draft::Edit {
                        target: &target_ref,
                        text: &text,
                        mentioned: &mentioned,
                    };
                    if let Err(e) = client.send(&chat, &draft).await {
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
                    if let Err(e) = client.send(&chat, &draft).await {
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
    fn received_media_links_to_its_file() {
        let up = media::Uploaded {
            direct_path: "/v/t62/f.enc?ccb=1".into(),
            object_id: "1".into(),
        };
        // A photo: shown from its file, with its size.
        let enc = media::encrypt(b"jpeg", media::MediaKind::Image);
        let t = media::image_transport(&enc, &up, "image/jpeg", 800, 600, 1);
        let a = media_attachment(AttachmentKind::Image, false, None, &t);
        let url = a.url.clone().unwrap();
        let r = media::MediaRef::from_url(&url).unwrap();
        assert_eq!(r.kind, media::MediaKind::Image);
        assert_eq!(a.preview_url.as_deref(), Some(url.as_str()));
        assert_eq!((a.title.as_str(), a.width, a.height), ("Photo", 800, 600));

        // A voice message: its length, played from its file.
        let enc = media::encrypt(b"ogg", media::MediaKind::Audio);
        let t = media::audio_transport(&enc, &up, "audio/ogg", 7, 1);
        let a = media_attachment(AttachmentKind::Audio, true, None, &t);
        assert_eq!((a.kind, a.duration_ms), (AttachmentKind::Audio, 7000));
        assert!(a.url.is_some() && a.preview_url.is_none());

        // A file keeps its name; a video with an image type is a photo.
        let enc = media::encrypt(b"%PDF", media::MediaKind::Document);
        let t = media::document_transport(&enc, &up, "application/pdf", 1);
        let a = media_attachment(AttachmentKind::File, false, Some("cv.pdf".into()), &t);
        assert_eq!((a.kind, a.title.as_str()), (AttachmentKind::File, "cv.pdf"));
        let enc = media::encrypt(b"gif", media::MediaKind::Video);
        let t = media::video_transport(&enc, &up, "image/gif", (0, 0), 0, 1);
        let a = media_attachment(AttachmentKind::Video, false, None, &t);
        assert_eq!(a.kind, AttachmentKind::Image);
    }

    #[test]
    fn group_media_link_and_location() {
        let media = incoming(Content::Media {
            kind: AttachmentKind::Image,
            voice: false,
            caption: "look".into(),
            file_name: None,
            transport: vec![1, 2],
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
            transport: Vec::new(),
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
            description: "An example".into(),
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
        assert_eq!(message.attachments[0].description, "An example");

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
                text: "fixed".into(),
                mentions: Vec::new(),
            })
        );
        // An edit's mentions come as "@<id>", named when it is applied.
        let mut edit = incoming(Content::Edit {
            target: target.clone(),
            text: "hi @7@msgr".into(),
        });
        edit.mentioned = vec!["7@msgr".into()];
        assert_eq!(
            action_of(&info("200@msgr", "200@msgr", false), edit, ME),
            Some(Action::Edit {
                thread: BOB,
                target: "3EB0T".into(),
                actor: BOB,
                text: "hi @7".into(),
                mentions: vec![crate::model::Mention {
                    start: 3,
                    len: 2,
                    user_id: 7,
                }],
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

    #[test]
    fn removed_messages_are_kept_with_the_chat() {
        let mut chat = KeptChat {
            messages: vec![ChatMessage {
                id: "a".into(),
                ..Default::default()
            }],
            removed: Vec::new(),
        };
        // Without removals: the plain list older builds wrote and read.
        let json = chat.to_json().unwrap();
        assert!(json.starts_with('['));
        assert_eq!(KeptChat::from_json(&json).unwrap(), chat);
        chat.removed = vec!["b".into()];
        let json = chat.to_json().unwrap();
        assert_eq!(KeptChat::from_json(&json).unwrap(), chat);
        assert!(KeptChat::from_json("[{").is_err());
    }

    fn device_file() -> Arc<DeviceFile> {
        let store = DeviceStore::new("1", DeviceKeys::generate());
        Arc::new(DeviceFile::new(Arc::new(Mutex::new(store)), 0))
    }

    #[test]
    fn an_older_copy_of_the_keys_never_replaces_a_newer_one() {
        let file = device_file();
        let (old, new) = (file.snapshot(), file.snapshot());
        let written = std::cell::RefCell::new(Vec::new());
        let save = |s: &Snapshot, ok: bool| {
            file.write_with(s, |_| {
                anyhow::ensure!(ok, "disk full");
                written.borrow_mut().push(s.number);
                Ok(())
            })
        };
        assert!(!save(&new, false));
        assert!(save(&new, true));
        assert!(save(&old, true));
        assert_eq!(*written.borrow(), [new.number]);
    }

    #[test]
    fn damaged_keys_are_not_taken_for_another_accounts() {
        let json = device_file().snapshot().json;
        assert!(matches!(read_device(&json, "1"), Ok(Stored::Ours(_))));
        assert!(matches!(read_device(&json, "2"), Ok(Stored::Other)));
        let cut = &json[..json.len() / 2];
        assert!(matches!(read_device(cut, "1"), Ok(Stored::Damaged)));
    }

    #[test]
    fn a_chat_that_could_not_be_written_is_written_again() {
        let mut kept = Kept::default();
        let none = |_| -> anyhow::Result<()> { panic!("nothing was deleted") };
        let with = |chats: Vec<ThreadKey>| {
            let empty = |t| (t, KeptChat::default());
            chats.into_iter().map(empty).collect()
        };
        kept.dirty.extend([1, 2]);
        let (n, chats) = kept.start_write();
        let ok = write_chats(
            &kept.unwritten,
            n,
            with(chats),
            |t, _| {
                anyhow::ensure!(t != 2, "disk full");
                Ok(())
            },
            none,
        );
        assert!(!ok);
        // Nothing new, but the failed one is still to be written.
        let (n, chats) = kept.start_write();
        assert_eq!(chats, [2]);
        assert!(write_chats(
            &kept.unwritten,
            n,
            with(chats),
            |_, _| Ok(()),
            none
        ));
        let (n, chats) = kept.start_write();
        assert!(chats.is_empty());
        assert!(write_chats(
            &kept.unwritten,
            n,
            with(chats),
            |_, _| Ok(()),
            none
        ));
    }

    #[test]
    fn a_deleted_chat_does_not_come_back_with_a_late_write() {
        let mut kept = Kept::default();
        kept.dirty.extend([1]);
        let (n, _) = kept.start_write();
        kept.forget(1);
        let chats = vec![(1, KeptChat::default())];
        let refuse = |_, _: &str| -> anyhow::Result<()> { panic!("it was deleted") };
        assert!(write_chats(
            &kept.unwritten,
            n,
            chats.clone(),
            refuse,
            |_| Ok(())
        ));
        // Deleted while its file is being written: the file goes again.
        kept.dirty.extend([1]);
        let (n, _) = kept.start_write();
        let deleted = std::cell::Cell::new(false);
        let unwritten = kept.unwritten.clone();
        let kept = std::cell::RefCell::new(kept);
        assert!(write_chats(
            &unwritten,
            n,
            chats,
            |t, _| {
                kept.borrow_mut().forget(t);
                Ok(())
            },
            |_| {
                deleted.set(true);
                Ok(())
            }
        ));
        assert!(deleted.get());
    }

    /// The next save the backend loop is asked for, and how many events came before.
    async fn next_save(out: &mut mpsc::UnboundedReceiver<Internal>) -> (usize, DeviceSave) {
        let mut events = 0;
        loop {
            match out.recv().await.expect("the task runs") {
                Internal::Encrypted(Update::Save(save)) => return (events, save),
                Internal::Encrypted(Update::Event(_)) => events += 1,
                _ => {}
            }
        }
    }

    fn message_event() -> Event {
        Event::Undecryptable {
            info: info("200@msgr", "200@msgr", false),
            error: String::new(),
        }
    }

    #[tokio::test]
    async fn saves_come_after_the_messages_and_share_a_write() {
        let device = device_file();
        let (tx, rx) = mpsc::unbounded_channel();
        let (out, mut backend) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut link = Link {
                out: &out,
                client: None,
                connected: false,
                save_at: None,
                waiting: Vec::new(),
            };
            follow(&mut link, rx, &device).await
        });
        let ask = |messages| {
            let (done, answer) = oneshot::channel();
            tx.send(message_event()).unwrap();
            tx.send(Event::Save { messages, done }).unwrap();
            answer
        };
        let first = ask(true);
        let (events, save) = next_save(&mut backend).await;
        assert_eq!(events, 1);
        // Asked while that write runs: these two share the next one.
        let mut second = ask(true);
        let third = ask(false);
        tokio::task::yield_now().await;
        save.done.send(true).unwrap();
        assert!(first.await.unwrap());
        assert!(second.try_recv().is_err());
        let (events, save) = next_save(&mut backend).await;
        assert_eq!(events, 2);
        save.done.send(false).unwrap();
        assert!(!second.await.unwrap());
        assert!(!third.await.unwrap());
        // The connection ends while a write runs: nobody is told it was saved.
        let last = ask(true);
        let (_, save) = next_save(&mut backend).await;
        tx.send(Event::Disconnected(DisconnectReason::Closed))
            .unwrap();
        assert!(matches!(task.await.unwrap(), End::Retry(_)));
        drop(save);
        assert!(last.await.is_err());
        assert!(backend.try_recv().is_err());
    }
}
