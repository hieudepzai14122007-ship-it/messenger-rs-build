//! The encrypted-chat client: one connection to the chat server, the stanzas
//! that keep it alive and acknowledged, decryption of incoming messages and
//! encryption of outgoing ones for every device of every participant.
//!
//! Ported from whatsmeow (`client.go`, `message.go`, `receipt.go`,
//! `prekeys.go`, `sendfb.go`, `keepalive.go`, `connectionevents.go`,
//! `notification.go`; MPL-2.0). Reconnecting is the caller's job: when the
//! connection ends, [`Event::Disconnected`] says why and the client is spent.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use prost::Message as _;
use tokio::sync::{Mutex, mpsc, oneshot};
use tracing::{debug, info, warn};

use super::binary::{self, GROUP_SERVER, Jid, MESSENGER_SERVER, Node};
use super::convert::{self, Draft, FB_MESSAGE_VERSION, Incoming};
use super::pb::wa6;
use super::signal::{self, Ciphertext, PreKeyBundle, ProtocolAddress, SenderKeyName};
use super::socket::{ConnectOptions, NoiseSocket, SocketError, SocketEvent};
use super::stanza::{self, MessageInfo};
use super::store::DeviceStore;
use crate::proto::http::useragent::{BROWSER_NAME, OS_NAME, USER_AGENT};

/// How long the server gets to answer an info query or a sent message.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(75);
const KEEPALIVE_MIN_MS: u64 = 20_000;
const KEEPALIVE_MAX_MS: u64 = 30_000;
const KEEPALIVE_DEADLINE: Duration = Duration::from_secs(10);
/// How long the backend gets to save the keys before something is sent.
const SAVE_TIMEOUT: Duration = Duration::from_secs(10);
/// Prekeys topped up after connecting when the server has fewer than this.
const MIN_PRE_KEYS: u64 = 5;
const WANTED_PRE_KEYS: usize = 50;
/// The first upload of a new device fills the server's stock.
const INITIAL_PRE_KEYS: usize = 812;
/// Nack codes (whatsmeow `receipt.go`).
const NACK_PARSING_ERROR: u32 = 487;
const NACK_UNRECOGNIZED_STANZA: u32 = 488;
const NACK_INVALID_PROTOBUF: u32 = 491;

pub type SharedStore = Arc<StdMutex<DeviceStore>>;

/// Who logs in and where.
#[derive(Clone)]
pub struct LoginInfo {
    pub fbid: String,
    /// The crypto auth token from the Messenger page (or a refresh).
    pub cat: String,
    /// The page's client revision, sent as the app version.
    pub client_revision: u32,
    pub url: String,
    /// Messenger's web origin.
    pub origin: String,
}

impl std::fmt::Debug for LoginInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginInfo")
            .field("fbid", &self.fbid)
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("this device is not registered for encrypted chats yet")]
    NotRegistered,
    #[error(transparent)]
    Socket(#[from] SocketError),
    #[error("the encrypted chat connection is closed")]
    Closed,
    #[error("the encrypted chat server did not answer in time")]
    Timeout,
    #[error("{0}")]
    Server(String),
    #[error("{0}")]
    Stanza(#[from] stanza::StanzaError),
    #[error("encryption failed: {0}")]
    Signal(#[from] signal::Error),
    #[error("{0}")]
    Unsupported(&'static str),
    /// Sending anyway could reuse a message key after a crash.
    #[error("the encryption keys could not be saved, so nothing was sent")]
    NotSaved,
}

/// Why the connection ended.
#[derive(Debug, Clone, PartialEq)]
pub enum DisconnectReason {
    /// The network dropped or the server closed the socket: reconnect.
    Connection(String),
    /// The server refused the login with this code. 413/414 mean the crypto
    /// auth token expired or is invalid (refresh it), and 400 is seen after
    /// outages with a token gone bad; 401/403/406 mean this device was logged
    /// out, 415/418 that the server does not know it (register again).
    Failure { code: u32, message: String },
    /// A `<stream:error>` (code 515 asks for a plain reconnect).
    StreamError(String),
    /// The keepalive went unanswered.
    KeepaliveTimeout,
    /// [`Client::close`] was called.
    Closed,
}

impl DisconnectReason {
    pub fn cat_invalid(&self) -> bool {
        match self {
            Self::Failure { code, .. } => matches!(code, 400 | 413 | 414),
            Self::StreamError(code) => matches!(code.as_str(), "413" | "414"),
            _ => false,
        }
    }

    pub fn logged_out(&self) -> bool {
        matches!(
            self,
            Self::Failure {
                code: 401 | 403 | 406 | 415 | 418,
                ..
            }
        )
    }
}

/// What the client reports.
#[derive(Debug)]
pub enum Event {
    /// Logged in; messages flow.
    Connected,
    Disconnected(DisconnectReason),
    Message {
        info: MessageInfo,
        message: Box<Incoming>,
    },
    /// A message we could not decrypt (sent before this device existed, or a
    /// broken session; the sender's device is asked to try again).
    Undecryptable {
        info: MessageInfo,
        error: String,
    },
    /// Delivery (`read: false`) or read receipts from `sender` in `chat`.
    Receipt {
        chat: Jid,
        sender: Jid,
        ids: Vec<String>,
        read: bool,
        timestamp: i64,
    },
    /// Someone started or stopped typing.
    ChatState(stanza::ChatState),
    /// The device store changed and should be saved.
    StoreChanged,
    /// Answer `done` once everything reported before this is on disk: the kept
    /// chats first (when `messages` is true), then the device store. True when
    /// saved, false when not; dropping `done` counts as not saved.
    Save {
        messages: bool,
        done: oneshot::Sender<bool>,
    },
}

/// A message the server accepted.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub id: String,
    /// Server time, Unix seconds (ours when the server gives none).
    pub timestamp: i64,
}

/// What retry receipts need to know about earlier messages. It outlives a
/// connection: a device may ask again long after we reconnected.
#[derive(Default)]
pub struct RetryState {
    /// Retry receipts sent per message id (give up after a few).
    retries: StdMutex<HashMap<String, u32>>,
    /// Messages we sent lately, to encrypt again for a device that could not
    /// read one (it sends a retry receipt).
    sent: StdMutex<std::collections::VecDeque<SentCopy>>,
    /// Retry receipts answered per (device, message id).
    resent: StdMutex<HashMap<(String, String), u32>>,
    /// When the session with a device was last started over for a retry.
    recreated: StdMutex<HashMap<String, std::time::Instant>>,
}

impl RetryState {
    /// The message `id` that a device asks for again. Others only get what was
    /// sent to the chat they ask from (`from`), as whatsmeow looks it up; our
    /// own devices took part in every chat.
    fn sent_copy(&self, id: &str, from: &Jid, own: &Jid) -> Option<SentCopy> {
        let sent = self.sent.lock().expect("sent lock");
        let copy = sent.iter().rev().find(|m| {
            m.id == id
                && if from.server == GROUP_SERVER || m.chat.server == GROUP_SERVER {
                    m.chat == *from
                } else {
                    from.user == own.user || m.chat.user == from.user
                }
        })?;
        Some(copy.clone())
    }

    fn keep(&self, copy: SentCopy) {
        let mut sent = self.sent.lock().expect("sent lock");
        if sent.len() >= SENT_KEPT {
            sent.pop_front();
        }
        sent.push_back(copy);
    }

    /// The stanza of a message the server never answered.
    fn unanswered(&self, id: &str, chat: &Jid) -> Option<Encrypted> {
        let sent = self.sent.lock().expect("sent lock");
        let copy = sent.iter().rev().find(|m| m.id == id && m.chat == *chat)?;
        copy.unanswered.clone()
    }

    fn answered(&self, id: &str) {
        let mut sent = self.sent.lock().expect("sent lock");
        for copy in sent.iter_mut().filter(|m| m.id == id) {
            copy.unanswered = None;
        }
    }
}

/// Replies that wait until what they confirm is saved.
type HeldReplies = (oneshot::Receiver<bool>, Vec<Node>);

struct Inner {
    socket: NoiseSocket,
    store: SharedStore,
    own: Jid,
    events: mpsc::UnboundedSender<Event>,
    waiters: StdMutex<HashMap<String, oneshot::Sender<Node>>>,
    id_prefix: String,
    counter: AtomicU64,
    closed: AtomicBool,
    keepalive_failed: AtomicBool,
    /// Receipts and acks of messages, sent in order once saved.
    held: mpsc::UnboundedSender<HeldReplies>,
    /// One send at a time: sessions and sender keys advance per message.
    send_lock: Mutex<()>,
    /// Devices per user, until a device notification says otherwise.
    devices: StdMutex<HashMap<String, Vec<Jid>>>,
    /// Members per group, until a group notification says otherwise.
    groups: StdMutex<HashMap<String, Vec<Jid>>>,
    retry: Arc<RetryState>,
    /// Where to upload media, while it is valid.
    media_conn: StdMutex<Option<super::media::MediaConn>>,
}

/// Cheap to clone; all clones share the connection.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

/// Sent messages kept for retry receipts (whatsmeow keeps 256 too).
const SENT_KEPT: usize = 256;
/// Retry receipts answered per device and message before giving up.
const MAX_RESENDS: u32 = 10;
/// A device asking again (retry 2+) gets a fresh session at most this often.
const RECREATE_SESSION_EVERY: Duration = Duration::from_secs(3600);

/// What is needed to encrypt a sent message again for one device.
#[derive(Clone)]
struct SentCopy {
    id: String,
    chat: Jid,
    payload: super::pb::transport::Payload,
    franking_tag: Vec<u8>,
    stanza_type: &'static str,
    media_type: Option<&'static str>,
    /// Until the server answers.
    unanswered: Option<Encrypted>,
}

/// A message ready to go out.
#[derive(Clone)]
struct Encrypted {
    /// The marshaled `<message>` stanza.
    stanza: Vec<u8>,
    /// Hash of the devices it was encrypted for.
    phash: String,
    members: Vec<Jid>,
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The login payload Messenger's web client sends (mautrix-meta `getClientPayload`).
pub fn client_payload(login: &LoginInfo, device: u16) -> wa6::ClientPayload {
    wa6::ClientPayload {
        username: login.fbid.parse().ok(),
        passive: Some(false),
        user_agent: Some(wa6::UserAgent {
            platform: Some(wa6::Platform::BlueWeb as i32),
            app_version: Some(wa6::AppVersion {
                primary: Some(302),
                secondary: Some(0),
                tertiary: Some(login.client_revision),
            }),
            mcc: Some("000".into()),
            mnc: Some("000".into()),
            os_version: Some(String::new()),
            manufacturer: Some(OS_NAME.into()),
            device: Some(BROWSER_NAME.into()),
            os_build_number: Some(String::new()),
            release_channel: Some(wa6::ReleaseChannel::Release as i32),
            locale_language_iso_639_1: Some("en".into()),
            locale_country_iso_3166_1_alpha_2: Some("en".into()),
        }),
        connect_type: Some(wa6::ConnectType::WifiUnknown as i32),
        connect_reason: Some(wa6::ConnectReason::UserActivated as i32),
        device: Some(u32::from(device)),
        product: Some(wa6::Product::Messenger as i32),
        fb_cat: Some(login.cat.clone().into_bytes()),
        fb_user_agent: Some(USER_AGENT.as_bytes().to_vec()),
        pull: Some(true),
    }
}

/// The Signal address of a device.
pub fn address_of(jid: &Jid) -> ProtocolAddress {
    ProtocolAddress::new(jid.signal_address_user(), u32::from(jid.device))
}

fn bundle_of(b: &stanza::Bundle) -> PreKeyBundle {
    PreKeyBundle {
        registration_id: b.registration_id,
        device_id: u32::from(b.jid.device),
        pre_key: b.pre_key,
        signed_pre_key_id: b.signed_pre_key.0,
        signed_pre_key: b.signed_pre_key.1,
        signed_pre_key_signature: b.signed_pre_key.2,
        identity_key: b.identity,
    }
}

impl Client {
    /// Connect and log in. Events, starting with [`Event::Connected`] once the
    /// server accepts us, arrive on `events`. `retry` is shared by the
    /// connections of one registered device.
    pub async fn connect(
        login: &LoginInfo,
        store: SharedStore,
        events: mpsc::UnboundedSender<Event>,
        retry: Arc<RetryState>,
    ) -> Result<Self, ClientError> {
        let (device, noise_key) = {
            let s = store.lock().expect("device store lock");
            (
                s.wa_device_id.ok_or(ClientError::NotRegistered)?,
                s.keys.noise_private,
            )
        };
        let payload = client_payload(login, device).encode_to_vec();
        let verify =
            |key: &[u8; 32], msg: &[u8], sig: &[u8; 64]| signal::verify_signature(key, msg, sig);
        let (socket, frames) = NoiseSocket::connect(
            ConnectOptions {
                url: &login.url,
                origin: &login.origin,
                user_agent: USER_AGENT,
                noise_key,
                client_payload: payload,
            },
            &verify,
        )
        .await?;
        let mut own = Jid::new(login.fbid.clone(), MESSENGER_SERVER);
        own.device = device;
        Ok(Self::start(socket, frames, store, own, events, retry))
    }

    fn start(
        socket: NoiseSocket,
        frames: mpsc::Receiver<SocketEvent>,
        store: SharedStore,
        own: Jid,
        events: mpsc::UnboundedSender<Event>,
        retry: Arc<RetryState>,
    ) -> Self {
        let mut prefix = [0u8; 2];
        rand::fill(&mut prefix);
        let (held, replies) = mpsc::unbounded_channel();
        tokio::spawn(send_when_saved(socket.clone(), replies));
        let client = Client {
            inner: Arc::new(Inner {
                socket,
                store,
                own,
                events,
                waiters: StdMutex::new(HashMap::new()),
                id_prefix: format!("{}.{}-", prefix[0], prefix[1]),
                counter: AtomicU64::new(0),
                closed: AtomicBool::new(false),
                keepalive_failed: AtomicBool::new(false),
                held,
                send_lock: Mutex::new(()),
                devices: StdMutex::new(HashMap::new()),
                groups: StdMutex::new(HashMap::new()),
                media_conn: StdMutex::new(None),
                retry,
            }),
        };
        tokio::spawn(client.clone().read_loop(frames));
        client
    }

    /// Our own device JID, `fbid.N@msgr`.
    pub fn own_jid(&self) -> &Jid {
        &self.inner.own
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Relaxed)
    }

    pub async fn close(&self) {
        self.inner.closed.store(true, Ordering::Relaxed);
        self.inner.socket.close().await;
    }

    fn emit(&self, event: Event) {
        let _ = self.inner.events.send(event);
    }

    /// Wait until the device store is on disk. Needed before anything made
    /// with it goes out: after a crash the old store would use the same
    /// message keys again.
    async fn save(&self) -> Result<(), ClientError> {
        let (done, saved) = oneshot::channel();
        self.emit(Event::Save {
            messages: false,
            done,
        });
        match tokio::time::timeout(SAVE_TIMEOUT, saved).await {
            Ok(Ok(true)) => Ok(()),
            _ => Err(ClientError::NotSaved),
        }
    }

    /// Send these once everything emitted so far is on disk. The server drops
    /// a message we confirm, so an unsaved one must stay unconfirmed: it comes
    /// again on the next connection.
    fn reply_when_saved(&self, replies: Vec<Node>) {
        let (done, saved) = oneshot::channel();
        self.emit(Event::Save {
            messages: true,
            done,
        });
        let _ = self.inner.held.send((saved, replies));
    }

    fn next_id(&self) -> String {
        let n = self.inner.counter.fetch_add(1, Ordering::Relaxed) + 1;
        format!("{}{n}", self.inner.id_prefix)
    }

    async fn send_node(&self, node: &Node) -> Result<(), ClientError> {
        debug!(stanza = %node, "Sending encrypted chat stanza");
        self.inner.socket.send(&binary::marshal(node)).await?;
        Ok(())
    }

    /// Send a stanza and wait for the response with the same id.
    async fn request(&self, id: &str, node: &Node, timeout: Duration) -> Result<Node, ClientError> {
        debug!(stanza = %node, "Sending encrypted chat stanza");
        self.request_raw(id, &binary::marshal(node), timeout).await
    }

    async fn request_raw(
        &self,
        id: &str,
        stanza: &[u8],
        timeout: Duration,
    ) -> Result<Node, ClientError> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .waiters
            .lock()
            .expect("waiters lock")
            .insert(id.to_owned(), tx);
        if let Err(e) = self.inner.socket.send(stanza).await {
            self.inner.waiters.lock().expect("waiters lock").remove(id);
            return Err(e.into());
        }
        let resp = tokio::time::timeout(timeout, rx).await;
        self.inner.waiters.lock().expect("waiters lock").remove(id);
        match resp {
            Ok(Ok(node)) => match stanza::iq_error(&node) {
                Some(e) => Err(ClientError::Server(e)),
                None => Ok(node),
            },
            Ok(Err(_)) => Err(ClientError::Closed),
            Err(_) => Err(ClientError::Timeout),
        }
    }

    async fn iq(&self, build: impl FnOnce(&str) -> Node) -> Result<Node, ClientError> {
        let id = self.next_id();
        let node = build(&id);
        self.request(&id, &node, REQUEST_TIMEOUT).await
    }

    async fn read_loop(self, mut frames: mpsc::Receiver<SocketEvent>) {
        let keepalive = tokio::spawn(self.clone().keepalive_loop());
        let reason = loop {
            match frames.recv().await {
                Some(SocketEvent::Frame(frame)) => match binary::unmarshal(&frame) {
                    Ok(node) => {
                        if let Some(reason) = self.handle(node).await {
                            break reason;
                        }
                    }
                    Err(e) => warn!(error = %e, "Undecodable encrypted chat stanza"),
                },
                Some(SocketEvent::Closed(reason)) => break DisconnectReason::Connection(reason),
                None => break DisconnectReason::Connection("connection ended".into()),
            }
        };
        keepalive.abort();
        let reason = if self.inner.closed.swap(true, Ordering::Relaxed)
            && matches!(reason, DisconnectReason::Connection(_))
        {
            DisconnectReason::Closed
        } else if self.inner.keepalive_failed.load(Ordering::Relaxed)
            && matches!(reason, DisconnectReason::Connection(_))
        {
            DisconnectReason::KeepaliveTimeout
        } else {
            reason
        };
        self.inner.socket.close().await;
        // Fail every pending request.
        self.inner.waiters.lock().expect("waiters lock").clear();
        info!(?reason, "Encrypted chat connection ended");
        self.emit(Event::Disconnected(reason));
    }

    async fn keepalive_loop(self) {
        loop {
            let jitter = {
                let mut b = [0u8; 8];
                rand::fill(&mut b);
                u64::from_le_bytes(b) % (KEEPALIVE_MAX_MS - KEEPALIVE_MIN_MS)
            };
            tokio::time::sleep(Duration::from_millis(KEEPALIVE_MIN_MS + jitter)).await;
            let id = self.next_id();
            match self
                .request(&id, &stanza::ping(&id), KEEPALIVE_DEADLINE)
                .await
            {
                // Any answer will do.
                Ok(_) | Err(ClientError::Server(_)) => {}
                Err(ClientError::Timeout) => {
                    warn!("Encrypted chat keepalive timed out");
                    self.inner.keepalive_failed.store(true, Ordering::Relaxed);
                    // Closing the socket ends the read loop, which reports it.
                    self.inner.socket.close().await;
                    return;
                }
                Err(_) => return,
            }
        }
    }

    /// Handle one stanza; `Some` ends the connection.
    async fn handle(&self, node: Node) -> Option<DisconnectReason> {
        if let Some(id) = stanza::response_id(&node) {
            let waiter = self.inner.waiters.lock().expect("waiters lock").remove(id);
            if let Some(tx) = waiter {
                let _ = tx.send(node);
                return None;
            }
        }
        match node.tag.as_str() {
            "success" => {
                info!("Encrypted chats connected");
                let client = self.clone();
                tokio::spawn(async move { client.after_login().await });
            }
            "failure" => {
                let code = node.attr_u64("reason").unwrap_or(0) as u32;
                let message = node.attr_str("message").unwrap_or_default().to_owned();
                return Some(DisconnectReason::Failure { code, message });
            }
            "stream:error" => {
                let code = node.attr_str("code").unwrap_or_default();
                let conflict = node.child("conflict").and_then(|c| c.attr_str("type"));
                return Some(DisconnectReason::StreamError(match conflict {
                    Some(t) => format!("{code} conflict {t}"),
                    None => code.to_owned(),
                }));
            }
            "iq" => {
                // The server pings us too.
                if matches!(node.attr_str("type"), Some("get" | "set"))
                    && node.attr_str("xmlns") == Some("urn:xmpp:ping")
                {
                    let _ = self.send_node(&stanza::iq_result(&node)).await;
                }
            }
            "message" => self.handle_message(&node).await,
            "receipt" => self.handle_receipt(&node).await,
            "notification" => self.handle_notification(&node).await,
            "call" => {
                let _ = self.send_node(&stanza::ack(&node, None)).await;
            }
            "chatstate" => match stanza::parse_chat_state(&node) {
                Some(state) => self.emit(Event::ChatState(state)),
                None => debug!("Ignoring a chat state we can't read"),
            },
            "ib" | "ack" | "presence" => {}
            other => debug!(tag = other, "Ignoring encrypted chat stanza"),
        }
        None
    }

    /// whatsmeow `handleConnectSuccess`: top up prekeys, go active.
    async fn after_login(&self) {
        if let Err(e) = self.ensure_pre_keys().await {
            warn!(error = %e, "Could not upload encrypted chat prekeys");
        }
        let active = self
            .iq(|id| stanza::iq(id, "passive", "set", vec![Node::new("active")]))
            .await;
        if let Err(e) = active {
            warn!(error = %e, "Could not mark the encrypted chat connection active");
        }
        self.emit(Event::Connected);
    }

    async fn ensure_pre_keys(&self) -> Result<(), ClientError> {
        let resp = self.iq(stanza::prekey_count).await?;
        let server_count = stanza::parse_prekey_count(&resp).unwrap_or(0);
        let local = self
            .inner
            .store
            .lock()
            .expect("store lock")
            .uploaded_pre_key_count();
        debug!(server_count, local, "Encrypted chat prekeys");
        if server_count < MIN_PRE_KEYS || local < MIN_PRE_KEYS as usize {
            let initial = server_count == 0 && local == 0;
            self.upload_pre_keys(if initial {
                INITIAL_PRE_KEYS
            } else {
                WANTED_PRE_KEYS
            })
            .await?;
        }
        Ok(())
    }

    async fn upload_pre_keys(&self, count: usize) -> Result<(), ClientError> {
        let (keys, registration, identity, signed) = {
            let mut s = self.inner.store.lock().expect("store lock");
            let keys = s.pre_keys_to_upload(count);
            let k = &s.keys;
            (
                keys,
                k.registration_id,
                k.identity_public,
                (
                    k.signed_pre_key_id,
                    k.signed_pre_key_public,
                    k.signed_pre_key_signature,
                ),
            )
        };
        self.emit(Event::StoreChanged);
        // A prekey lost after its upload makes the first message with it unreadable.
        self.save().await?;
        info!(count = keys.len(), "Uploading encrypted chat prekeys");
        self.iq(|id| {
            stanza::prekey_upload(
                id,
                registration,
                &identity,
                &keys,
                (signed.0, &signed.1, &signed.2),
            )
        })
        .await?;
        self.inner
            .store
            .lock()
            .expect("store lock")
            .mark_uploaded(&keys);
        self.emit(Event::StoreChanged);
        Ok(())
    }

    async fn handle_notification(&self, node: &Node) {
        let _ = self.send_node(&stanza::ack(node, None)).await;
        match node.attr_str("type") {
            Some("encrypt") => {
                if let Some(count) = node.child("count").and_then(|c| c.attr_u64("value")) {
                    if count < MIN_PRE_KEYS {
                        let client = self.clone();
                        tokio::spawn(async move {
                            if let Err(e) = client.upload_pre_keys(WANTED_PRE_KEYS).await {
                                warn!(error = %e, "Could not upload encrypted chat prekeys");
                            }
                        });
                    }
                } else if node.child("identity").is_some()
                    && let Some(from) = node.attr_jid("from")
                {
                    // Their keys changed (new phone, reinstall): start over with them.
                    info!(user = %from.user, "Encrypted chat identity changed");
                    self.inner
                        .store
                        .lock()
                        .expect("store lock")
                        .forget_user(&from.user);
                    self.emit(Event::StoreChanged);
                }
            }
            Some("w:gp2") => {
                // Someone joined or left: ask for the members again next time.
                if let Some(from) = node.attr_jid("from") {
                    self.inner
                        .groups
                        .lock()
                        .expect("groups lock")
                        .remove(&from.user);
                }
            }
            Some("devices" | "fbid:devices") => {
                if let Some(from) = node.attr_jid("from") {
                    self.inner
                        .devices
                        .lock()
                        .expect("devices lock")
                        .remove(&from.user);
                }
            }
            _ => {}
        }
    }

    async fn handle_receipt(&self, node: &Node) {
        let _ = self.send_node(&stanza::ack(node, None)).await;
        let kind = node.attr_str("type").unwrap_or_default();
        let Some(from) = node.attr_jid("from") else {
            return;
        };
        if from.server == GROUP_SERVER && node.attr_jid("participant").is_none() {
            for r in stanza::grouped_receipts(node) {
                self.emit(Event::Receipt {
                    chat: from.clone(),
                    sender: r.user,
                    ids: vec![r.id],
                    read: r.read,
                    timestamp: r.timestamp.unwrap_or_else(now_secs),
                });
            }
            return;
        }
        let Some(id) = node.attr_str("id") else {
            return;
        };
        let (chat, sender) = match from.server.as_str() {
            GROUP_SERVER => (
                from.clone(),
                node.attr_jid("participant").unwrap_or_default(),
            ),
            _ => (from.to_non_ad(), from.clone()),
        };
        let mut ids = vec![id.to_owned()];
        if let Some(list) = node.child("list") {
            ids.extend(
                list.children_by_tag("item")
                    .filter_map(|i| i.attr_str("id"))
                    .map(str::to_owned),
            );
        }
        if kind == "retry" {
            // A device could not decrypt something we sent: encrypt it
            // again for that device.
            let client = self.clone();
            let node = node.clone();
            tokio::spawn(async move {
                if let Err(e) = client.answer_retry(&node, &from, &sender).await {
                    warn!(device = %sender, error = %e, "Could not send a message again");
                }
            });
            return;
        }
        let Some(read) = stanza::receipt_read(kind) else {
            return;
        };
        self.emit(Event::Receipt {
            chat,
            sender,
            ids,
            read,
            timestamp: node.attr_i64("t").unwrap_or_else(now_secs),
        });
    }

    async fn handle_message(&self, node: &Node) {
        let info = match stanza::parse_message_info(node, &self.inner.own.user) {
            Ok(info) => info,
            Err(e) => {
                warn!(error = %e, "Unparseable encrypted message");
                let _ = self
                    .send_node(&stanza::ack(node, Some(NACK_PARSING_ERROR)))
                    .await;
                return;
            }
        };
        let encs: Vec<&Node> = node.children_by_tag("enc").collect();
        if encs.is_empty() {
            if node.child("unavailable").is_some() {
                self.emit(Event::Undecryptable {
                    info,
                    error: "the message is not available on this device".into(),
                });
                self.reply_when_saved(vec![stanza::ack(node, None)]);
            } else {
                let _ = self
                    .send_node(&stanza::ack(node, Some(NACK_UNRECOGNIZED_STANZA)))
                    .await;
            }
            return;
        }

        let mut protobuf_failed = false;
        for enc in encs {
            let result = self.decrypt_one(&info, enc);
            self.emit(Event::StoreChanged);
            match result {
                Ok(Some(message)) => {
                    protobuf_failed = false;
                    if message.content.is_some() {
                        self.emit(Event::Message {
                            info: info.clone(),
                            message: Box::new(message),
                        });
                    }
                }
                Ok(None) => {}
                Err(DecryptError::Duplicate) => {
                    debug!(id = %info.id, "Ignoring an already decrypted message");
                }
                Err(DecryptError::Protobuf(e)) => {
                    warn!(id = %info.id, error = %e, "Undecodable encrypted message");
                    protobuf_failed = true;
                }
                Err(DecryptError::Signal(e)) => {
                    warn!(id = %info.id, sender = %info.sender, error = %e, "Could not decrypt a message");
                    // Reactions, edits and unsends ask not to be shown when they fail.
                    if !hidden_on_failure(node) {
                        self.emit(Event::Undecryptable {
                            info: info.clone(),
                            error: e.to_string(),
                        });
                    }
                    let mut replies: Vec<Node> =
                        self.retry_receipt(node, &info).into_iter().collect();
                    replies.push(stanza::ack(node, None));
                    self.reply_when_saved(replies);
                    return;
                }
            }
        }
        let reply = if protobuf_failed {
            stanza::ack(node, Some(NACK_INVALID_PROTOBUF))
        } else {
            stanza::delivery_receipt(node, info.from_me)
        };
        self.reply_when_saved(vec![reply]);
    }

    /// Decrypt one `<enc>` child. `Ok(None)`: nothing to show (unknown type).
    fn decrypt_one(
        &self,
        info: &MessageInfo,
        enc: &Node,
    ) -> Result<Option<Incoming>, DecryptError> {
        let Some(ciphertext) = enc.content_bytes() else {
            return Ok(None);
        };
        let version = enc.attr_u64("v").unwrap_or(2);
        let address = address_of(&info.sender);
        let mut store = self.inner.store.lock().expect("store lock");
        let plaintext = match enc.attr_str("type") {
            Some("pkmsg") => {
                store.decrypt_prekey(&address, ciphertext, enc.attr_str("state") != Some("false"))
            }
            Some("msg") => signal::decrypt_whisper(&mut *store, &address, ciphertext),
            Some("skmsg") if info.is_group => {
                let name = SenderKeyName::new(info.chat.to_string(), address.clone());
                signal::group::decrypt(&mut *store, &name, ciphertext)
            }
            other => {
                warn!(enc_type = ?other, "Unhandled encrypted message type");
                return Ok(None);
            }
        }
        .map_err(|e| match e {
            signal::Error::DuplicateMessage => DecryptError::Duplicate,
            e => DecryptError::Signal(e),
        })?;
        if version != u64::from(FB_MESSAGE_VERSION) {
            // Version 2 is WhatsApp's own message format, which Messenger chats do not use.
            return Err(DecryptError::Protobuf(format!(
                "unsupported message version {version}"
            )));
        }
        let message =
            convert::decode(&plaintext).map_err(|e| DecryptError::Protobuf(e.to_string()))?;
        if let Some((group, skdm)) = &message.sender_key
            && info.is_group
        {
            let name = SenderKeyName::new(info.chat.to_string(), address);
            if let Err(e) = signal::group::process_distribution_message(&mut *store, &name, skdm) {
                warn!(%group, error = %e, "Bad sender key from a group member");
            }
        }
        Ok(Some(message))
    }

    /// Ask the sender's device to encrypt the message again (whatsmeow
    /// `sendRetryReceipt`); from the second try on, include our keys so it
    /// can start a fresh session.
    fn retry_receipt(&self, node: &Node, info: &MessageInfo) -> Option<Node> {
        // A message sent again says which try it is, should we have restarted since.
        let tries = node.child("enc").and_then(|e| e.attr_u64("count"));
        let count = {
            let mut retries = self.inner.retry.retries.lock().expect("retries lock");
            let n = retries
                .entry(info.id.clone())
                .or_insert(tries.unwrap_or(0).min(5) as u32);
            *n += 1;
            *n
        };
        if count >= 5 {
            return None;
        }
        let keys = if count > 1 {
            let mut s = self.inner.store.lock().expect("store lock");
            let (id, public) = s.pre_key_to_give();
            let k = &s.keys;
            Some(Node::new("keys").children(vec![
                Node::new("type").bytes(vec![signal::DJB_TYPE]),
                Node::new("identity").bytes(k.identity_public.to_vec()),
                Node::new("key").children(vec![
                    Node::new("id").bytes(id.to_be_bytes()[1..].to_vec()),
                    Node::new("value").bytes(public.to_vec()),
                ]),
                Node::new("skey").children(vec![
                    Node::new("id").bytes(k.signed_pre_key_id.to_be_bytes()[1..].to_vec()),
                    Node::new("value").bytes(k.signed_pre_key_public.to_vec()),
                    Node::new("signature").bytes(k.signed_pre_key_signature.to_vec()),
                ]),
                // Messenger devices have no account signature: an empty identity.
                Node::new("device-identity").bytes(empty_device_identity()),
            ]))
        } else {
            None
        };
        let registration = self
            .inner
            .store
            .lock()
            .expect("store lock")
            .keys
            .registration_id;
        let mut receipt = stanza::delivery_receipt(node, false).attr("type", "retry");
        let mut retry = Node::new("retry")
            .attr("count", count.to_string())
            .attr("id", info.id.as_str())
            .attr("v", "1");
        if let Some(t) = node.attrs.get("t") {
            retry = retry.attr("t", t.clone());
        }
        let mut children = vec![
            retry,
            Node::new("registration").bytes(registration.to_be_bytes().to_vec()),
        ];
        children.extend(keys);
        receipt = receipt.children(children);
        Some(receipt)
    }

    /// Devices of these users (cached), minus this device.
    async fn devices_of(&self, users: &[Jid]) -> Result<Vec<Jid>, ClientError> {
        let mut out = Vec::new();
        let mut missing = Vec::new();
        {
            let cache = self.inner.devices.lock().expect("devices lock");
            for u in users {
                match cache.get(&u.user) {
                    Some(d) => out.extend(d.iter().cloned()),
                    None => missing.push(u.to_non_ad()),
                }
            }
        }
        for chunk in missing.chunks(15) {
            let resp = self.iq(|id| stanza::fb_devices_query(id, chunk)).await?;
            let found = stanza::parse_fb_devices(&resp)?;
            let mut cache = self.inner.devices.lock().expect("devices lock");
            for u in chunk {
                let theirs: Vec<Jid> = found.iter().filter(|d| d.user == u.user).cloned().collect();
                // Nobody has no devices for long: ask again next time.
                if !theirs.is_empty() {
                    cache.insert(u.user.clone(), theirs.clone());
                }
                out.extend(theirs);
            }
        }
        out.retain(|d| *d != self.inner.own);
        Ok(out)
    }

    /// Start sessions with devices we have none with. Without their keys the
    /// message still goes to the others, as in whatsmeow.
    async fn ensure_sessions(&self, devices: &[Jid]) -> Result<(), ClientError> {
        let missing: Vec<Jid> = {
            let s = self.inner.store.lock().expect("store lock");
            devices
                .iter()
                .filter(|d| !s.has_session(&address_of(d)))
                .cloned()
                .collect()
        };
        if missing.is_empty() {
            return Ok(());
        }
        let resp = self.iq(|id| stanza::prekey_fetch(id, &missing)).await;
        let bundles = match resp {
            Ok(resp) => stanza::parse_prekey_bundles(&resp).map_err(ClientError::from),
            Err(e @ (ClientError::Closed | ClientError::Socket(_))) => return Err(e),
            Err(e) => Err(e),
        };
        let bundles = match bundles {
            Ok(b) => b,
            Err(e) => {
                warn!(error = %e, devices = missing.len(), "Could not get prekeys");
                return Ok(());
            }
        };
        let mut store = self.inner.store.lock().expect("store lock");
        for bundle in bundles {
            match bundle {
                Ok(b) => {
                    let address = address_of(&b.jid);
                    if let Err(e) = store.start_session(&address, &bundle_of(&b)) {
                        warn!(device = %b.jid, error = %e, "Bad prekey bundle");
                    }
                }
                Err(e) => warn!(error = %e, "No prekeys for a device"),
            }
        }
        Ok(())
    }

    /// Where to upload media: asked once, then reused until it expires.
    pub async fn media_conn(&self) -> Result<super::media::MediaConn, ClientError> {
        if let Some(conn) = self
            .inner
            .media_conn
            .lock()
            .expect("media conn lock")
            .as_ref()
            .filter(|c| c.is_fresh())
        {
            return Ok(conn.clone());
        }
        let resp = self.iq(stanza::media_conn).await?;
        if let Some(e) = stanza::iq_error(&resp) {
            return Err(ClientError::Server(format!(
                "the server gave no media upload place ({e})"
            )));
        }
        let conn = super::media::parse_media_conn(&resp)
            .ok_or_else(|| ClientError::Server("the server gave no media upload place".into()))?;
        *self.inner.media_conn.lock().expect("media conn lock") = Some(conn.clone());
        Ok(conn)
    }

    /// The members of a group (`id@g.us`), asked once and then reused.
    async fn group_members(&self, group: &Jid) -> Result<Vec<Jid>, ClientError> {
        if let Some(members) = self
            .inner
            .groups
            .lock()
            .expect("groups lock")
            .get(&group.user)
        {
            return Ok(members.clone());
        }
        let resp = self.iq(|id| stanza::group_info_query(id, group)).await?;
        if let Some(e) = stanza::iq_error(&resp) {
            return Err(ClientError::Server(format!(
                "the server did not say who is in this group ({e})"
            )));
        }
        let mut members: Vec<Jid> = stanza::parse_group_members(&resp)?
            .into_iter()
            .filter(|m| m.server == MESSENGER_SERVER)
            .collect();
        let own = self.inner.own.to_non_ad();
        if !members.contains(&own) {
            members.push(own);
        }
        self.inner
            .groups
            .lock()
            .expect("groups lock")
            .insert(group.user.clone(), members.clone());
        Ok(members)
    }

    /// Encrypt and send `draft` to a one-to-one chat (`fbid@msgr`) or a
    /// group (`id@g.us`).
    ///
    /// One-to-one: the message is encrypted for each device of both people.
    /// Group (whatsmeow `sendGroupV3`): it is encrypted once with our sender
    /// key, and every member device gets that key in a pairwise message.
    pub async fn send(&self, chat: &Jid, draft: &Draft<'_>) -> Result<Sent, ClientError> {
        self.send_as(chat, draft, &stanza::new_message_id()).await
    }

    /// `send` with a chosen message id. Trying again with the id of a message
    /// whose answer was lost sends the very same stanza (whatsmeow
    /// `retryFrame`), so that whoever has it already does not get it twice.
    pub async fn send_as(
        &self,
        chat: &Jid,
        draft: &Draft<'_>,
        id: &str,
    ) -> Result<Sent, ClientError> {
        let _guard = self.inner.send_lock.lock().await;
        let Encrypted {
            stanza,
            phash,
            members,
        } = match self.inner.retry.unanswered(id, chat) {
            Some(encrypted) => encrypted,
            None => self.encrypt(chat, draft, id).await?,
        };
        let resp = self.request_raw(id, &stanza, REQUEST_TIMEOUT).await;
        if matches!(resp, Ok(_) | Err(ClientError::Server(_))) {
            self.inner.retry.answered(id);
        }
        let resp = resp?;
        let is_group = chat.server == GROUP_SERVER;
        if let Some(code) = resp.attr_u64("error") {
            if is_group {
                // Perhaps the members changed: ask again next time.
                self.inner
                    .groups
                    .lock()
                    .expect("groups lock")
                    .remove(&chat.user);
            }
            return Err(ClientError::Server(format!(
                "the server refused the message ({code})"
            )));
        }
        debug!(%chat, %id, "Sent an encrypted message");
        if resp.attr_str("phash").is_some_and(|p| p != phash) {
            // Someone added or removed a device (or a member): look again next time.
            info!(%chat, %id, "The server knows other devices for this chat: asking again next time");
            let mut cache = self.inner.devices.lock().expect("devices lock");
            for member in &members {
                cache.remove(&member.user);
            }
            drop(cache);
            if is_group {
                self.inner
                    .groups
                    .lock()
                    .expect("groups lock")
                    .remove(&chat.user);
            }
        }
        Ok(Sent {
            id: id.to_owned(),
            timestamp: resp.attr_i64("t").unwrap_or_else(now_secs),
        })
    }

    /// Encrypt `draft` and keep a copy for retry receipts.
    async fn encrypt(
        &self,
        chat: &Jid,
        draft: &Draft<'_>,
        id: &str,
    ) -> Result<Encrypted, ClientError> {
        let is_group = match chat.server.as_str() {
            MESSENGER_SERVER => false,
            GROUP_SERVER => true,
            _ => {
                return Err(ClientError::Unsupported(
                    "this kind of encrypted chat cannot be sent to",
                ));
            }
        };
        let mut franking_key = [0u8; 32];
        rand::fill(&mut franking_key);
        let chat_str = chat.to_string();
        let out = convert::encode(
            draft,
            &chat_str,
            franking_key,
            chrono::Utc::now().timestamp_millis(),
        );

        let members = if is_group {
            self.group_members(chat).await?
        } else {
            vec![chat.to_non_ad(), self.inner.own.to_non_ad()]
        };
        let devices = self.devices_of(&members).await?;
        self.ensure_sessions(&devices).await?;
        let mut participants = Vec::with_capacity(devices.len());
        // Reaching only our own devices is not enough, unless this chat is
        // with ourselves.
        let own = &self.inner.own.user;
        let mut reached = members.iter().all(|m| m.user == *own);
        let group = {
            let mut store = self.inner.store.lock().expect("store lock");
            let sender_key = if is_group {
                let name = SenderKeyName::new(chat_str.clone(), address_of(&self.inner.own));
                let skdm = signal::group::create_distribution_message(&mut *store, &name)
                    .map_err(|e| ClientError::Server(format!("no group key: {e}")))?;
                Some((name, skdm))
            } else {
                None
            };
            for device in &devices {
                let address = address_of(device);
                if !store.has_session(&address) {
                    continue;
                }
                // Our other devices also learn which chat this went to.
                let sent_to = (device.user == self.inner.own.user).then_some(chat_str.as_str());
                let plaintext = match &sender_key {
                    Some((_, skdm)) => convert::transport_for_device(
                        None,
                        sent_to,
                        Some((chat_str.as_str(), skdm.as_slice())),
                    ),
                    None => convert::transport_for_device(Some(&out.payload), sent_to, None),
                };
                match signal::encrypt(&mut *store, &address, &plaintext) {
                    Ok(ct) => {
                        reached |= device.user != *own;
                        participants.push(stanza::encrypted_for(
                            device,
                            matches!(ct, Ciphertext::PreKey(_)),
                            ct.into_bytes(),
                            // Groups carry the media type on the shared part only.
                            if is_group { None } else { out.media_type },
                            out.hide_on_failure,
                        ));
                    }
                    Err(e) => warn!(%device, error = %e, "Could not encrypt for a device"),
                }
            }
            match &sender_key {
                Some((name, _)) => {
                    let plaintext = convert::group_transport(&out.payload, id);
                    let ciphertext = signal::group::encrypt(&mut *store, name, &plaintext)
                        .map_err(|e| {
                            ClientError::Server(format!("group encryption failed: {e}"))
                        })?;
                    Some(ciphertext)
                }
                None => None,
            }
        };
        self.emit(Event::StoreChanged);
        if participants.is_empty() || !reached {
            return Err(ClientError::Server(if is_group {
                "none of the group members' devices can receive encrypted messages".into()
            } else {
                "none of the recipient's devices can receive encrypted messages".into()
            }));
        }
        self.save().await?;
        let phash = stanza::participant_hash(&{
            let mut all = devices.clone();
            all.push(self.inner.own.clone());
            all
        });
        let mut trace_id = [0u8; 16];
        rand::fill(&mut trace_id);
        let node = stanza::message(stanza::Envelope {
            id,
            to: chat,
            stanza_type: out.stanza_type,
            edit: out.edit,
            hide_on_failure: out.hide_on_failure,
            participants,
            franking_tag: &out.franking_tag,
            trace_id,
            group: group.map(|ciphertext| stanza::GroupPart {
                ciphertext,
                media_type: out.media_type,
                phash: phash.clone(),
            }),
        });
        debug!(stanza = %node, devices = devices.len(), "Sending an encrypted message");
        let encrypted = Encrypted {
            stanza: binary::marshal(&node),
            phash,
            members,
        };
        self.inner.retry.keep(SentCopy {
            id: id.to_owned(),
            chat: chat.clone(),
            payload: out.payload,
            franking_tag: out.franking_tag,
            stanza_type: out.stanza_type,
            media_type: out.media_type,
            unanswered: Some(encrypted.clone()),
        });
        Ok(encrypted)
    }

    /// Answer a retry receipt from `device` (whatsmeow `handleRetryReceipt`):
    /// start the session over with the keys it sent (or fresh ones when it
    /// keeps failing), and send it the message again, with our sender key in
    /// groups. `from` is the group, or the device itself.
    async fn answer_retry(
        &self,
        receipt: &Node,
        from: &Jid,
        device: &Jid,
    ) -> Result<(), ClientError> {
        let Some(retry) = receipt.child("retry") else {
            return Err(ClientError::Server("retry receipt without details".into()));
        };
        let Some(id) = retry.attr_str("id").or_else(|| receipt.attr_str("id")) else {
            return Err(ClientError::Server(
                "retry receipt without a message id".into(),
            ));
        };
        let count = retry.attr_u64("count").unwrap_or(1);
        let Some(copy) = self.inner.retry.sent_copy(id, from, &self.inner.own) else {
            info!(%id, %device, "Retry receipt for a message we no longer have");
            return Ok(());
        };
        {
            let mut resent = self.inner.retry.resent.lock().expect("resent lock");
            let n = resent
                .entry((device.to_string(), id.to_owned()))
                .or_default();
            *n += 1;
            if *n > MAX_RESENDS {
                warn!(%id, %device, "Too many retry receipts: not sending again");
                return Ok(());
            }
        }
        let is_group = copy.chat.server == GROUP_SERVER;
        let address = address_of(device);
        let _guard = self.inner.send_lock.lock().await;

        // The keys to start over with: in the receipt, or asked for.
        let bundle = if receipt.child("keys").is_some() {
            Some(stanza::parse_bundle(receipt, device.clone())?)
        } else if self.should_recreate_session(device, count) {
            let resp = self
                .iq(|iq_id| stanza::prekey_fetch(iq_id, std::slice::from_ref(device)))
                .await?;
            stanza::parse_prekey_bundles(&resp)?
                .into_iter()
                .find_map(Result::ok)
        } else {
            None
        };
        let chat_str = copy.chat.to_string();
        let (prekey, ciphertext) = {
            let mut store = self.inner.store.lock().expect("store lock");
            if let Some(b) = &bundle {
                store
                    .start_session(&address, &bundle_of(b))
                    .map_err(|e| ClientError::Server(format!("bad keys from {device}: {e}")))?;
            }
            if !store.has_session(&address) {
                return Err(ClientError::Server(format!("no session with {device}")));
            }
            let skdm = if is_group {
                let name = SenderKeyName::new(chat_str.clone(), address_of(&self.inner.own));
                Some(
                    signal::group::create_distribution_message(&mut *store, &name)
                        .map_err(|e| ClientError::Server(format!("no group key: {e}")))?,
                )
            } else {
                None
            };
            let sent_to = (device.user == self.inner.own.user).then_some(chat_str.as_str());
            let plaintext = convert::transport_for_device(
                Some(&copy.payload),
                sent_to,
                skdm.as_deref().map(|k| (chat_str.as_str(), k)),
            );
            let ct = signal::encrypt(&mut *store, &address, &plaintext)
                .map_err(|e| ClientError::Server(format!("encryption failed: {e}")))?;
            (matches!(ct, Ciphertext::PreKey(_)), ct.into_bytes())
        };
        self.emit(Event::StoreChanged);
        self.save().await?;
        let node = stanza::resend(stanza::Resend {
            receipt,
            id,
            timestamp: retry
                .attr_i64("t")
                .or_else(|| receipt.attr_i64("t"))
                .unwrap_or_else(now_secs),
            retry_count: count,
            stanza_type: copy.stanza_type,
            media_type: copy.media_type,
            is_group,
            prekey,
            ciphertext,
            franking_tag: &copy.franking_tag,
        });
        self.send_node(&node).await?;
        info!(%id, %device, retry = count, new_keys = bundle.is_some(), "Sent a message again");
        Ok(())
    }

    /// Whether to fetch fresh keys for a device that asks again without
    /// sending its own (whatsmeow `shouldRecreateSession`).
    fn should_recreate_session(&self, device: &Jid, count: u64) -> bool {
        let has_session = self
            .inner
            .store
            .lock()
            .expect("store lock")
            .has_session(&address_of(device));
        let mut recreated = self.inner.retry.recreated.lock().expect("recreated lock");
        let now = std::time::Instant::now();
        if !has_session {
            recreated.insert(device.to_string(), now);
            return true;
        }
        if count < 2 {
            return false;
        }
        let due = recreated
            .get(&device.to_string())
            .is_none_or(|t| now.duration_since(*t) > RECREATE_SESSION_EVERY);
        if due {
            recreated.insert(device.to_string(), now);
        }
        due
    }

    /// Tell `sender` (in `chat`) that we read these messages.
    /// Tell a chat we are typing, or stopped (whatsmeow `SendChatPresence`).
    pub async fn send_chat_state(&self, chat: &Jid, composing: bool) -> Result<(), ClientError> {
        self.send_node(&stanza::chat_state(chat, composing)).await
    }

    pub async fn mark_read(
        &self,
        chat: &Jid,
        sender: Option<&Jid>,
        ids: &[String],
    ) -> Result<(), ClientError> {
        match stanza::read_receipt(chat, sender, ids, now_secs()) {
            Some(node) => self.send_node(&node).await,
            None => Ok(()),
        }
    }
}

/// Send held replies in order, each once the backend says it saved. Ends with
/// the client.
async fn send_when_saved(socket: NoiseSocket, mut held: mpsc::UnboundedReceiver<HeldReplies>) {
    while let Some((saved, replies)) = held.recv().await {
        if saved.await != Ok(true) {
            warn!("A message could not be saved: not confirming it");
            continue;
        }
        for node in replies {
            debug!(stanza = %node, "Sending encrypted chat stanza");
            if let Err(e) = socket.send(&binary::marshal(&node)).await {
                debug!(error = %e, "Could not confirm a message");
            }
        }
    }
}

#[derive(Debug)]
enum DecryptError {
    Duplicate,
    Signal(signal::Error),
    Protobuf(String),
}

/// Whether the sender asked for no placeholder if the message cannot be decrypted.
fn hidden_on_failure(message: &Node) -> bool {
    message
        .children_by_tag("enc")
        .chain(message.children_by_tag("meta"))
        .any(|n| n.attr_str("decrypt-fail") == Some("hide"))
}

/// `ADVSignedDeviceIdentity` with an empty details field and zeroed
/// signatures, which is what Messenger devices present (mautrix-meta).
fn empty_device_identity() -> Vec<u8> {
    let mut out = Vec::new();
    // details (1): empty bytes.
    out.extend_from_slice(&[0x0a, 0]);
    // accountSignatureKey (2): 32 zero bytes; accountSignature (3) and deviceSignature (4): 64.
    out.extend_from_slice(&[0x12, 32]);
    out.extend_from_slice(&[0; 32]);
    out.extend_from_slice(&[0x1a, 64]);
    out.extend_from_slice(&[0; 64]);
    out.extend_from_slice(&[0x22, 64]);
    out.extend_from_slice(&[0; 64]);
    out
}

#[cfg(test)]
mod tests {
    use super::super::socket::testing::{Peer, pair};
    use super::super::store::DeviceKeys;
    use super::*;

    fn login() -> LoginInfo {
        LoginInfo {
            fbid: "100001".into(),
            cat: "token".into(),
            client_revision: 1_000_000_123,
            url: String::new(),
            origin: String::new(),
        }
    }

    #[test]
    fn login_payload_matches_the_web_client() {
        let p = client_payload(&login(), 17);
        assert_eq!(p.username, Some(100001));
        assert_eq!(p.device, Some(17));
        assert_eq!(p.product, Some(1));
        assert_eq!(p.fb_cat.as_deref(), Some(&b"token"[..]));
        assert_eq!(p.pull, Some(true));
        assert_eq!(p.passive, Some(false));
        let ua = p.user_agent.unwrap();
        assert_eq!(ua.platform, Some(32));
        assert_eq!(ua.app_version.unwrap().tertiary, Some(1_000_000_123));
        assert_eq!(ua.device.as_deref(), Some(BROWSER_NAME));
    }

    #[test]
    fn disconnect_reasons() {
        let f = |code| DisconnectReason::Failure {
            code,
            message: String::new(),
        };
        assert!(f(413).cat_invalid() && f(414).cat_invalid() && !f(401).cat_invalid());
        assert!(f(401).logged_out() && f(403).logged_out() && !f(503).logged_out());
        assert!(f(400).cat_invalid() && !f(400).logged_out());
        assert!(f(415).logged_out() && f(418).logged_out());
        let stream = |code: &str| DisconnectReason::StreamError(code.into());
        assert!(stream("413").cat_invalid() && !stream("515").cat_invalid());
    }

    /// A client on a local connection, with the server's side in our hands.
    struct Rig {
        client: Client,
        events: mpsc::UnboundedReceiver<Event>,
        server: Peer,
    }

    fn device(user: &str, n: u16) -> Jid {
        let mut jid = Jid::new(user, MESSENGER_SERVER);
        jid.device = n;
        jid
    }

    async fn rig(retry: Arc<RetryState>) -> Rig {
        let (socket, frames, server) = pair().await;
        let store = DeviceStore::new("100", DeviceKeys::generate());
        let (tx, events) = mpsc::unbounded_channel();
        let store = Arc::new(StdMutex::new(store));
        let client = Client::start(socket, frames, store, device("100", 7), tx, retry);
        Rig {
            client,
            events,
            server,
        }
    }

    impl Rig {
        /// The next save asked for; other events are skipped.
        async fn save_asked(&mut self) -> (bool, oneshot::Sender<bool>) {
            loop {
                if let Event::Save { messages, done } = self.events.recv().await.unwrap() {
                    return (messages, done);
                }
            }
        }

        async fn received(&mut self) -> Node {
            let frame = tokio::time::timeout(Duration::from_secs(5), self.server.recv());
            binary::unmarshal(&frame.await.expect("a stanza")).unwrap()
        }

        async fn hears_nothing(&mut self) {
            let frame = tokio::time::timeout(Duration::from_millis(200), self.server.recv());
            assert!(frame.await.is_err());
        }

        /// A session with a device of `user`, which is returned.
        fn meet(&self, user: &str) -> DeviceStore {
            let mut them = DeviceStore::new(user, DeviceKeys::generate());
            let bundle = PreKeyBundle {
                registration_id: 1,
                device_id: 1,
                pre_key: Some(them.pre_key_to_give()),
                signed_pre_key_id: them.keys.signed_pre_key_id,
                signed_pre_key: them.keys.signed_pre_key_public,
                signed_pre_key_signature: them.keys.signed_pre_key_signature,
                identity_key: them.keys.identity_public,
            };
            let address = address_of(&device(user, 1));
            let mut store = self.client.inner.store.lock().unwrap();
            store.start_session(&address, &bundle).unwrap();
            drop(store);
            self.knows(user, vec![device(user, 1)]);
            them
        }

        fn knows(&self, user: &str, devices: Vec<Jid>) {
            let mut cache = self.client.inner.devices.lock().unwrap();
            cache.insert(user.into(), devices);
        }

        fn sends(&self, id: &'static str) -> tokio::task::JoinHandle<Result<Sent, ClientError>> {
            let client = self.client.clone();
            tokio::spawn(async move {
                let draft = Draft::Text {
                    text: "hi",
                    reply_to: None,
                    mentioned: &[],
                };
                let chat = Jid::new("200", MESSENGER_SERVER);
                client.send_as(&chat, &draft, id).await
            })
        }
    }

    fn incoming(id: &str) -> Node {
        Node::new("message")
            .attr("id", id)
            .attr("from", device("200", 1))
            .attr("type", "text")
            .attr("t", "1700000000")
            .children(vec![
                Node::new("enc")
                    .attr("v", "3")
                    .attr("type", "msg")
                    .bytes(vec![1, 2, 3]),
            ])
    }

    #[tokio::test]
    async fn a_message_is_confirmed_only_once_saved() {
        let mut rig = rig(Arc::default()).await;
        // Unreadable messages: each asks for a resend, then is acked.
        rig.server.send(&binary::marshal(&incoming("A"))).await;
        rig.server.send(&binary::marshal(&incoming("B"))).await;
        let (messages, a) = rig.save_asked().await;
        assert!(messages);
        let (_, b) = rig.save_asked().await;
        b.send(true).unwrap();
        rig.hears_nothing().await;
        // A was not saved: the server must send it again.
        a.send(false).unwrap();
        let retry = rig.received().await;
        assert_eq!(retry.tag, "receipt");
        assert_eq!(retry.attr_str("id"), Some("B"));
        let ack = rig.received().await;
        assert_eq!((ack.tag.as_str(), ack.attr_str("id")), ("ack", Some("B")));
        rig.hears_nothing().await;
    }

    #[tokio::test]
    async fn retry_receipts_count_on_and_never_share_a_pre_key() {
        let rig = rig(Arc::default()).await;
        let count = |r: &Node| r.child("retry").unwrap().attr_u64("count");
        let key = |r: &Node| {
            let key = r.child("keys")?.child("key")?.child("value")?;
            Some(key.content_bytes()?.to_vec())
        };
        let ask = |node: &Node| {
            let info = stanza::parse_message_info(node, "100").unwrap();
            rig.client.retry_receipt(node, &info)
        };
        assert_eq!(key(&ask(&incoming("A")).unwrap()), None);
        ask(&incoming("B"));
        let a = ask(&incoming("A")).unwrap();
        let b = ask(&incoming("B")).unwrap();
        assert_eq!((count(&a), count(&b)), (Some(2), Some(2)));
        assert!(key(&a).is_some());
        assert_ne!(key(&a), key(&b));
        // A second try that comes after a restart.
        let mut again = incoming("C");
        let enc = Node::new("enc").attr("type", "msg").attr("count", "2");
        again = again.children(vec![enc]);
        assert_eq!(count(&ask(&again).unwrap()), Some(3));
    }

    #[tokio::test]
    async fn nothing_is_sent_with_unsaved_keys() {
        let mut rig = rig(Arc::default()).await;
        rig.meet("200");
        rig.knows("100", vec![]);
        let sending = rig.sends("1");
        let (messages, done) = rig.save_asked().await;
        assert!(!messages);
        rig.hears_nothing().await;
        done.send(false).unwrap();
        assert!(matches!(sending.await.unwrap(), Err(ClientError::NotSaved)));
        rig.hears_nothing().await;
    }

    #[tokio::test]
    async fn a_lost_answer_is_retried_with_the_same_stanza() {
        let retry = Arc::<RetryState>::default();
        let mut first = rig(retry.clone()).await;
        first.meet("200");
        first.knows("100", vec![]);
        let sending = first.sends("1");
        first.save_asked().await.1.send(true).unwrap();
        let lost = first.received().await;
        assert_eq!(lost.tag, "message");
        drop(first.server);
        assert!(sending.await.unwrap().is_err());

        // The next connection: nothing is encrypted again.
        let mut second = rig(retry).await;
        let sending = second.sends("1");
        assert_eq!(second.received().await, lost);
        let ack = Node::new("ack").attr("id", "1").attr("class", "message");
        let ack = binary::marshal(&ack.attr("t", "1700000000"));
        second.server.send(&ack).await;
        assert_eq!(sending.await.unwrap().unwrap().timestamp, 1_700_000_000);
        let chat = Jid::new("200", MESSENGER_SERVER);
        assert!(second.client.inner.retry.unanswered("1", &chat).is_none());
        // And a device of that person may still ask for it again.
        let own = second.client.own_jid();
        let asker = device("200", 1);
        assert!(
            second
                .client
                .inner
                .retry
                .sent_copy("1", &asker, own)
                .is_some()
        );
    }

    #[tokio::test]
    async fn reaching_only_our_own_devices_is_an_error() {
        let mut rig = rig(Arc::default()).await;
        rig.meet("100");
        rig.knows("200", vec![]);
        let sending = rig.sends("1");
        let err = sending.await.unwrap().unwrap_err().to_string();
        assert!(err.contains("recipient's devices"), "{err}");
        rig.hears_nothing().await;
    }

    #[test]
    fn sent_messages_are_only_for_their_chat() {
        let retry = RetryState::default();
        let group: Jid = "555@g.us".parse().unwrap();
        for (id, chat) in [
            ("1", Jid::new("200", MESSENGER_SERVER)),
            ("2", group.clone()),
        ] {
            retry.keep(SentCopy {
                id: id.into(),
                chat,
                payload: Default::default(),
                franking_tag: vec![],
                stanza_type: "text",
                media_type: None,
                unanswered: None,
            });
        }
        let own = device("100", 7);
        let has = |id, from: &Jid| retry.sent_copy(id, from, &own).is_some();
        assert!(has("1", &device("200", 3)) && has("1", &device("100", 0)));
        assert!(!has("1", &device("300", 0)) && !has("1", &group));
        assert!(has("2", &group) && !has("2", &device("300", 0)));
    }

    #[tokio::test]
    async fn a_dead_connection_is_reported_as_such() {
        let mut rig = rig(Arc::default()).await;
        // What the keepalive does when the server is silent.
        let inner = &rig.client.inner;
        inner.keepalive_failed.store(true, Ordering::Relaxed);
        inner.socket.close().await;
        let end = tokio::time::timeout(Duration::from_secs(5), rig.events.recv()).await;
        assert!(matches!(
            end,
            Ok(Some(Event::Disconnected(
                DisconnectReason::KeepaliveTimeout
            )))
        ));
    }

    #[test]
    fn empty_device_identity_layout() {
        let id = empty_device_identity();
        assert_eq!(id.len(), 2 + 34 + 66 + 66);
        assert_eq!(&id[..4], &[0x0a, 0, 0x12, 32]);
    }

    /// What `send` does for a group, end to end: the member gets our sender
    /// key in a key-only pairwise message, then reads the shared message.
    #[test]
    fn group_messages_reach_a_member_through_our_sender_key() {
        use signal::{IdentityKeyPair, InMemoryStore};
        let mut ours = InMemoryStore::new(IdentityKeyPair::generate(), 1);
        let mut theirs = InMemoryStore::new(IdentityKeyPair::generate(), 2);
        let group = "555@g.us";
        let mut me = Jid::new("100001", MESSENGER_SERVER);
        me.device = 7;
        let name = SenderKeyName::new(group.to_owned(), address_of(&me));

        let skdm = signal::group::create_distribution_message(&mut ours, &name).unwrap();
        // The same key every time, so members who already have it keep reading.
        assert_eq!(
            signal::group::create_distribution_message(&mut ours, &name).unwrap(),
            skdm
        );
        let handout = convert::transport_for_device(None, None, Some((group, skdm.as_slice())));
        let got = convert::decode(&handout).unwrap();
        let (got_group, got_key) = got.sender_key.unwrap();
        assert_eq!(got_group, group);
        signal::group::process_distribution_message(&mut theirs, &name, &got_key).unwrap();

        for text in ["first", "second"] {
            let out = convert::encode(
                &Draft::Text {
                    text,
                    reply_to: None,
                    mentioned: &[],
                },
                group,
                [3; 32],
                0,
            );
            let ct = signal::group::encrypt(
                &mut ours,
                &name,
                &convert::group_transport(&out.payload, "ID"),
            )
            .unwrap();
            let plain = signal::group::decrypt(&mut theirs, &name, &ct).unwrap();
            assert_eq!(
                convert::decode(&plain).unwrap().content,
                Some(convert::Content::Text(text.into()))
            );
        }
    }

    #[test]
    fn addresses_use_the_device_number() {
        let mut jid = Jid::new("100002", MESSENGER_SERVER);
        jid.device = 9;
        assert_eq!(address_of(&jid).to_string(), "100002:9");
    }
}
