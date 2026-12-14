//! App-level data shared by the backend (protocol) and the UI.
//! The UI only ever sees these types, never raw protocol tables.

/// Messenger thread (conversation) identifier.
pub type ThreadKey = i64;

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadSummary {
    pub key: ThreadKey,
    /// Display name: group name, or the other person's name for 1:1 chats.
    pub name: String,
    /// Preview of the last message.
    pub snippet: String,
    pub last_activity_ms: i64,
    pub unread: bool,
    pub is_group: bool,
    /// End-to-end encrypted 1:1 chat. Not supported until stage 3: shown read-only with a notice.
    pub encrypted: bool,
    pub picture_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Image,
    Video,
    Audio,
    File,
    Sticker,
    Link,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentSummary {
    pub kind: AttachmentKind,
    /// File name, link title or a short description.
    pub title: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    /// Server message id ("mid.$..."), or the otid while still pending.
    pub id: String,
    /// Offline threading id chosen by the sender; links a pending message to its server copy.
    pub otid: Option<String>,
    pub thread: ThreadKey,
    pub sender_id: i64,
    pub sender_name: String,
    pub text: String,
    pub timestamp_ms: i64,
    pub outgoing: bool,
    /// Sent by us, not yet confirmed by the server.
    pub pending: bool,
    pub failed: bool,
    pub attachments: Vec<AttachmentSummary>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConnState {
    /// No saved session: show the login screen.
    LoggedOut,
    LoadingPage,
    Connecting,
    Connected,
    Reconnecting {
        attempt: u32,
        error: String,
    },
    /// Unrecoverable (e.g. cookies expired): show the error and the login screen.
    Failed(String),
}

/// UI -> backend.
#[derive(Debug, Clone, PartialEq)]
pub enum UiCommand {
    /// Cookies pasted by the user (header string, JSON export or cookies.txt).
    Login {
        cookies: String,
    },
    Logout,
    /// The user opened a chat: make sure its recent messages are loaded.
    OpenThread {
        thread: ThreadKey,
    },
    /// Scrolled to the top: fetch older messages.
    LoadOlder {
        thread: ThreadKey,
    },
    SendText {
        thread: ThreadKey,
        text: String,
        otid: String,
    },
    /// Reconnect now after a failure.
    Retry,
}

/// Backend -> UI.
#[derive(Debug, Clone, PartialEq)]
pub enum UiEvent {
    State(ConnState),
    Me {
        user_id: i64,
        name: String,
    },
    /// Insert or update these threads (matched by key).
    ThreadsUpserted(Vec<ThreadSummary>),
    ThreadRemoved(ThreadKey),
    /// Insert or update these messages (matched by id, or by otid for pending ones).
    MessagesUpserted {
        thread: ThreadKey,
        messages: Vec<ChatMessage>,
    },
    MessageRemoved {
        thread: ThreadKey,
        id: String,
    },
    /// Older history finished loading for a thread.
    OlderLoaded {
        thread: ThreadKey,
        has_more: bool,
    },
    /// Outcome of a SendText: Ok(server message id) or Err(reason).
    SendResult {
        thread: ThreadKey,
        otid: String,
        result: Result<String, String>,
    },
    /// Short message for the status bar.
    Notice(String),
}

/// Random offline threading id, the same shape Messenger's web client uses:
/// (unix ms << 22) | 22 random bits.
pub fn new_otid() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let rand_bits = (rand::random::<u32>() & 0x3f_ffff) as i64;
    ((ms << 22) | rand_bits).to_string()
}
