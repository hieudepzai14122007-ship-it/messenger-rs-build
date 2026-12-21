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
use super::device::Sessionless;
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
}

/// Why the connection ended.
#[derive(Debug, Clone, PartialEq)]
pub enum DisconnectReason {
    /// The network dropped or the server closed the socket: reconnect.
    Connection(String),
    /// The server refused the login with this code. 413/414 mean the crypto
    /// auth token expired or is invalid (refresh it); 401/403/406 mean this
    /// device was logged out (register again).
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
        matches!(
            self,
            Self::Failure {
                code: 413 | 414,
                ..
            }
        )
    }

    pub fn logged_out(&self) -> bool {
        matches!(
            self,
            Self::Failure {
                code: 401 | 403 | 406,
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
}

/// A message the server accepted.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub id: String,
    /// Server time, Unix seconds (ours when the server gives none).
    pub timestamp: i64,
}

struct Inner {
    socket: NoiseSocket,
    store: SharedStore,
    own: Jid,
    events: mpsc::UnboundedSender<Event>,
    waiters: StdMutex<HashMap<String, oneshot::Sender<Node>>>,
    id_prefix: String,
    counter: AtomicU64,
    closed: AtomicBool,
    /// One send at a time: sessions and sender keys advance per message.
    send_lock: Mutex<()>,
    /// Devices per user, until a device notification says otherwise.
    devices: StdMutex<HashMap<String, Vec<Jid>>>,
    /// Members per group, until a group notification says otherwise.
    groups: StdMutex<HashMap<String, Vec<Jid>>>,
    /// Retry receipts sent per message id (give up after a few).
    retries: StdMutex<HashMap<String, u32>>,
    /// Messages we sent lately, to encrypt again for a device that could not
    /// read one (it sends a retry receipt).
    sent: StdMutex<std::collections::VecDeque<SentCopy>>,
    /// Retry receipts answered per (device, message id).
    resent: StdMutex<HashMap<(String, String), u32>>,
    /// When the session with a device was last started over for a retry.
    recreated: StdMutex<HashMap<String, std::time::Instant>>,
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
    /// server accepts us, arrive on `events`.
    pub async fn connect(
        login: &LoginInfo,
        store: SharedStore,
        events: mpsc::UnboundedSender<Event>,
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
        let mut prefix = [0u8; 2];
        rand::fill(&mut prefix);
        let mut own = Jid::new(login.fbid.clone(), MESSENGER_SERVER);
        own.device = device;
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
                send_lock: Mutex::new(()),
                devices: StdMutex::new(HashMap::new()),
                groups: StdMutex::new(HashMap::new()),
                media_conn: StdMutex::new(None),
                retries: StdMutex::new(HashMap::new()),
                sent: StdMutex::new(std::collections::VecDeque::new()),
                resent: StdMutex::new(HashMap::new()),
                recreated: StdMutex::new(HashMap::new()),
            }),
        };
        tokio::spawn(client.clone().read_loop(frames));
        Ok(client)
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
        let (tx, rx) = oneshot::channel();
        self.inner
            .waiters
            .lock()
            .expect("waiters lock")
            .insert(id.to_owned(), tx);
        if let Err(e) = self.send_node(node).await {
            self.inner.waiters.lock().expect("waiters lock").remove(id);
            return Err(e);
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
                Ok(_) => {}
                Err(ClientError::Timeout) => {
                    warn!("Encrypted chat keepalive timed out");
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
        let (Some(from), Some(id)) = (node.attr_jid("from"), node.attr_str("id")) else {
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
        let read = match kind {
            "" | "delivery" => false,
            "read" | "read-self" => true,
            "retry" => {
                // A device could not decrypt something we sent: encrypt it
                // again for that device.
                let client = self.clone();
                let node = node.clone();
                tokio::spawn(async move {
                    if let Err(e) = client.answer_retry(&node, &sender).await {
                        warn!(device = %sender, error = %e, "Could not send a message again");
                    }
                });
                return;
            }
            _ => return,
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
                let _ = self.send_node(&stanza::ack(node, None)).await;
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
                    self.send_retry_receipt(node, &info).await;
                    let _ = self.send_node(&stanza::ack(node, None)).await;
                    return;
                }
            }
        }
        let reply = if protobuf_failed {
            stanza::ack(node, Some(NACK_INVALID_PROTOBUF))
        } else {
            stanza::delivery_receipt(node, info.from_me)
        };
        let _ = self.send_node(&reply).await;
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
            Some("pkmsg") if enc.attr_str("state") == Some("false") => {
                signal::decrypt_prekey(&mut Sessionless(&mut store), &address, ciphertext)
            }
            Some("pkmsg") => signal::decrypt_prekey(&mut *store, &address, ciphertext),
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
    async fn send_retry_receipt(&self, node: &Node, info: &MessageInfo) {
        let count = {
            let mut retries = self.inner.retries.lock().expect("retries lock");
            let n = retries.entry(info.id.clone()).or_insert(0);
            *n += 1;
            *n
        };
        if count >= 5 {
            return;
        }
        let keys = if count > 1 {
            let mut s = self.inner.store.lock().expect("store lock");
            let (id, public) = s.pre_keys_to_upload(1)[0];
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
        if let Err(e) = self.send_node(&receipt).await {
            warn!(error = %e, "Could not send a retry receipt");
        }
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
                cache.insert(u.user.clone(), theirs.clone());
                out.extend(theirs);
            }
        }
        out.retain(|d| *d != self.inner.own);
        Ok(out)
    }

    /// Start sessions with devices we have none with.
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
        let resp = self.iq(|id| stanza::prekey_fetch(id, &missing)).await?;
        let mut store = self.inner.store.lock().expect("store lock");
        for bundle in stanza::parse_prekey_bundles(&resp)? {
            match bundle {
                Ok(b) => {
                    let address = address_of(&b.jid);
                    if let Err(e) =
                        signal::process_prekey_bundle(&mut *store, &address, &bundle_of(&b))
                    {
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
        let is_group = match chat.server.as_str() {
            MESSENGER_SERVER => false,
            GROUP_SERVER => true,
            _ => {
                return Err(ClientError::Unsupported(
                    "this kind of encrypted chat cannot be sent to",
                ));
            }
        };
        let _guard = self.inner.send_lock.lock().await;
        let id = stanza::new_message_id();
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
                    Ok(ct) => participants.push(stanza::encrypted_for(
                        device,
                        matches!(ct, Ciphertext::PreKey(_)),
                        ct.into_bytes(),
                        // Groups carry the media type on the shared part only.
                        if is_group { None } else { out.media_type },
                        out.hide_on_failure,
                    )),
                    Err(e) => warn!(%device, error = %e, "Could not encrypt for a device"),
                }
            }
            match &sender_key {
                Some((name, _)) => {
                    let plaintext = convert::group_transport(&out.payload, &id);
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
        if participants.is_empty() {
            return Err(ClientError::Server(if is_group {
                "none of the group members' devices can receive encrypted messages".into()
            } else {
                "none of the recipient's devices can receive encrypted messages".into()
            }));
        }
        let expected = stanza::participant_hash(&{
            let mut all = devices.clone();
            all.push(self.inner.own.clone());
            all
        });
        let mut trace_id = [0u8; 16];
        rand::fill(&mut trace_id);
        let node = stanza::message(stanza::Envelope {
            id: &id,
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
                phash: expected.clone(),
            }),
        });
        {
            let mut sent = self.inner.sent.lock().expect("sent lock");
            if sent.len() >= SENT_KEPT {
                sent.pop_front();
            }
            sent.push_back(SentCopy {
                id: id.clone(),
                chat: chat.clone(),
                payload: out.payload.clone(),
                franking_tag: out.franking_tag.clone(),
                stanza_type: out.stanza_type,
                media_type: out.media_type,
            });
        }
        let resp = self.request(&id, &node, REQUEST_TIMEOUT).await?;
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
        debug!(
            %chat,
            %id,
            devices = devices.len(),
            "Sent an encrypted message"
        );
        if resp.attr_str("phash").is_some_and(|p| p != expected) {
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
            id,
            timestamp: resp.attr_i64("t").unwrap_or_else(now_secs),
        })
    }

    /// Answer a retry receipt from `device` (whatsmeow `handleRetryReceipt`):
    /// start the session over with the keys it sent (or fresh ones when it
    /// keeps failing), and send it the message again, with our sender key in
    /// groups.
    async fn answer_retry(&self, receipt: &Node, device: &Jid) -> Result<(), ClientError> {
        let Some(retry) = receipt.child("retry") else {
            return Err(ClientError::Server("retry receipt without details".into()));
        };
        let Some(id) = retry.attr_str("id").or_else(|| receipt.attr_str("id")) else {
            return Err(ClientError::Server(
                "retry receipt without a message id".into(),
            ));
        };
        let count = retry.attr_u64("count").unwrap_or(1);
        let Some(copy) = self
            .inner
            .sent
            .lock()
            .expect("sent lock")
            .iter()
            .rev()
            .find(|m| m.id == id)
            .cloned()
        else {
            info!(%id, %device, "Retry receipt for a message this run did not send");
            return Ok(());
        };
        {
            let mut resent = self.inner.resent.lock().expect("resent lock");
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
                let keys = bundle_of(b);
                let mut started = signal::process_prekey_bundle(&mut *store, &address, &keys);
                if matches!(started, Err(signal::Error::UntrustedIdentity(_))) {
                    // A reinstalled app: trust its new key, as whatsmeow does.
                    store.forget_identity(&address);
                    started = signal::process_prekey_bundle(&mut *store, &address, &keys);
                }
                started.map_err(|e| ClientError::Server(format!("bad keys from {device}: {e}")))?;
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
        let mut recreated = self.inner.recreated.lock().expect("recreated lock");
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
