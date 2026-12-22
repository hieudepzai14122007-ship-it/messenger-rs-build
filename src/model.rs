//! App-level data shared by the backend (protocol) and the UI.
//! The UI only ever sees these types, never raw protocol tables.

use std::path::PathBuf;
use std::sync::Arc;

/// Messenger thread (conversation) identifier.
pub type ThreadKey = i64;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ThreadSummary {
    pub key: ThreadKey,
    /// Display name: group name, or the other person's name for 1:1 chats.
    pub name: String,
    /// Preview of the last message.
    pub snippet: String,
    pub last_activity_ms: i64,
    pub unread: bool,
    pub is_group: bool,
    /// End-to-end encrypted chat: its messages travel through the encrypted-chat
    /// server and are kept on this computer (the server keeps no history of them).
    pub encrypted: bool,
    pub picture_url: Option<String>,
    /// Notifications for this chat are muted: 0 when not, -1 until unmuted,
    /// otherwise until this time (ms since the epoch), as Messenger gives it.
    #[serde(default)]
    pub muted_until_ms: i64,
    /// A message request: someone not connected to us wrote, and we have not
    /// accepted yet (Messenger's "pending" folder).
    #[serde(default)]
    pub request: bool,
    /// Messages up to this time (ms since the epoch) are read by us.
    #[serde(default)]
    pub read_watermark_ms: i64,
    /// One-to-one chats: we blocked this person, so neither can message the
    /// other.
    #[serde(default)]
    pub blocked: bool,
    /// One-to-one chats: the other person's own name when `name` is the
    /// nickname they have in this chat (set by the UI only).
    #[serde(skip)]
    pub real_name: Option<String>,
}

impl ThreadSummary {
    /// Muted at `now_ms` (ms since the epoch).
    pub fn is_muted(&self, now_ms: i64) -> bool {
        self.muted_until_ms < 0 || self.muted_until_ms > now_ms
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AttachmentKind {
    Image,
    Video,
    Audio,
    File,
    Sticker,
    Link,
    Other,
}

pub use crate::proto::stickers::{Sticker, StickerPack};

/// What the others are told about us.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Privacy {
    /// That we have seen their messages.
    pub seen: bool,
    /// That we are typing.
    pub typing: bool,
}

impl Default for Privacy {
    fn default() -> Self {
        Self {
            seen: true,
            typing: true,
        }
    }
}

/// Messenger's Like (the thumbs-up of the Send button), the sticker id
/// messagix knows as `facebookThumbsUpSmallStickerID`.
pub const LIKE_STICKER_ID: i64 = 369_239_263_222_822;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AttachmentSummary {
    pub kind: AttachmentKind,
    /// File name, link title or a short description.
    pub title: String,
    /// The full file (photo, video, document) or a link's target.
    pub url: Option<String>,
    /// Image shown in the chat: the photo itself, a video's thumbnail or a sticker.
    pub preview_url: Option<String>,
    /// Pixel size of the preview; 0 when unknown.
    pub width: u32,
    pub height: u32,
    /// Length of a video or voice message; 0 when unknown.
    pub duration_ms: i64,
    /// A file on this computer that we are sending, shown until the server copy arrives.
    pub local_path: Option<PathBuf>,
    /// A link's description, from the preview Messenger made of it; empty otherwise.
    #[serde(default)]
    pub description: String,
    /// The site a link is on, as Messenger names it ("youtube.com"); empty when
    /// not given.
    #[serde(default)]
    pub source: String,
    /// Messenger's id of it (its links change each time it is loaded); empty
    /// when it has none.
    #[serde(default)]
    pub id: String,
}

impl AttachmentSummary {
    pub fn new(kind: AttachmentKind, title: impl Into<String>, url: Option<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            url,
            preview_url: None,
            width: 0,
            height: 0,
            duration_ms: 0,
            local_path: None,
            description: String::new(),
            source: String::new(),
            id: String::new(),
        }
    }

    /// Where to get the picture shown in the chat, if there is one.
    pub fn preview_source(&self) -> Option<MediaSource> {
        if let Some(p) = &self.local_path
            && matches!(self.kind, AttachmentKind::Image | AttachmentKind::Sticker)
        {
            return Some(MediaSource::File(p.clone()));
        }
        self.preview_url.clone().map(MediaSource::Url)
    }
}

/// Where an image comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MediaSource {
    Url(String),
    File(PathBuf),
}

/// An image to decode, scaled down so that neither side exceeds `max_side`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageKey {
    pub source: MediaSource,
    pub max_side: u32,
}

/// A decoded image, RGBA8, not premultiplied.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

/// Audio ready to play: mono, 48 kHz.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedAudio {
    pub samples: Arc<[i16]>,
}

impl DecodedAudio {
    pub fn duration_ms(&self) -> i64 {
        (self.samples.len() as u64 * 1000 / crate::audio::RATE as u64) as i64
    }
}

/// A recorded voice message: Opus in Ogg, its length and a loudness value per
/// 100 ms (0..=1) for the waveform.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceClip {
    pub ogg: Arc<[u8]>,
    pub duration_ms: i64,
    pub levels: Vec<f32>,
}

/// The earlier message a reply quotes.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ReplyTo {
    pub message_id: String,
    /// Who wrote the quoted message; 0 when unknown.
    pub sender_id: i64,
    pub sender_name: String,
    /// Its text, or a short description ("Photo") when it has none.
    pub text: String,
}

/// One person's reaction to a message (Messenger allows one per person).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Reaction {
    pub actor_id: i64,
    pub actor_name: String,
    pub emoji: String,
}

/// Someone else's read position in a chat.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadReceipt {
    pub user_id: i64,
    pub name: String,
    /// Messages up to this time are seen.
    pub watermark_ms: i64,
    /// Their profile picture.
    pub picture_url: Option<String>,
}

/// A photo pasted from the clipboard: RGBA8, not premultiplied.
#[derive(Clone, PartialEq)]
pub struct PastedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

// Not derived: logs of the command would hold every pixel.
impl std::fmt::Debug for PastedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PastedImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba.len())
            .finish()
    }
}

/// Serializable because encrypted chats are kept on this computer.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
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
    /// The message this one replies to.
    pub reply_to: Option<ReplyTo>,
    pub reactions: Vec<Reaction>,
    /// Changed by its sender after it was sent.
    pub edited: bool,
    /// Taken back by its sender: shown as a placeholder, without content.
    pub unsent: bool,
    /// People @mentioned in the text.
    pub mentions: Vec<Mention>,
    /// The poll this message started, shown as a card.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll: Option<Poll>,
}

/// A poll, as mautrix-meta keeps it with the message that started it.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Poll {
    pub id: i64,
    pub question: String,
    pub options: Vec<PollOption>,
    /// Each person's choices, by user id.
    pub votes: std::collections::BTreeMap<i64, PollVote>,
    /// The options and votes are complete (MX `PollFetched`): votes can be
    /// counted, and cast.
    pub fetched: bool,
    /// When the options last changed (ms since the epoch).
    pub updated_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct PollOption {
    pub id: i64,
    pub text: String,
}

/// Someone's choices in a poll: option ids, sorted, and when they chose.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct PollVote {
    pub options: Vec<i64>,
    pub timestamp_ms: i64,
}

impl Poll {
    /// How many people chose `option`.
    pub fn count(&self, option: i64) -> usize {
        self.votes
            .values()
            .filter(|v| v.options.contains(&option))
            .count()
    }

    /// The options `user` chose.
    pub fn choices_of(&self, user: i64) -> &[i64] {
        self.votes.get(&user).map_or(&[], |v| v.options.as_slice())
    }

    /// The people who chose `option`.
    pub fn voters(&self, option: i64) -> Vec<i64> {
        self.votes
            .iter()
            .filter(|(_, v)| v.options.contains(&option))
            .map(|(&id, _)| id)
            .collect()
    }
}

/// The longest a poll's question or option may be, in UTF-16 units
/// (mautrix-meta `PollStartToMeta`).
pub const POLL_TEXT_MAX: usize = 140;

/// What is wrong with a new poll, as mautrix-meta `PollStartToMeta` checks
/// it; `None` when it can be sent. Options are taken trimmed, and empty
/// ones are left out first (they are the dialog's blank rows).
pub fn poll_problem(question: &str, options: &[String]) -> Option<&'static str> {
    let units = |s: &str| s.encode_utf16().count();
    let question = question.trim();
    if question.is_empty() {
        return Some("Ask a question.");
    }
    if units(question) > POLL_TEXT_MAX {
        return Some("The question is too long (140 characters at most).");
    }
    let options: Vec<&str> = options
        .iter()
        .map(|o| o.trim())
        .filter(|o| !o.is_empty())
        .collect();
    if options.len() < 2 {
        return Some("Add at least two options.");
    }
    if options.iter().any(|o| units(o) > POLL_TEXT_MAX) {
        return Some("An option is too long (140 characters at most).");
    }
    if options
        .iter()
        .enumerate()
        .any(|(i, o)| options[..i].contains(o))
    {
        return Some("Two options are the same.");
    }
    None
}

/// Someone @mentioned in a message: `len` characters of its text from `start`
/// (characters, not bytes), and who (the chat's id for "@everyone").
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Mention {
    pub start: usize,
    pub len: usize,
    pub user_id: i64,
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

/// How encrypted chats are doing on this computer.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum EncryptionState {
    /// Not started (logged out, or the page is still loading).
    #[default]
    Off,
    /// Setting this computer up as a device of the account, or connecting.
    Starting,
    Ready,
    /// Not working right now (tried again in the background).
    Failed(String),
}

/// Restoring the older messages of encrypted chats from Messenger's encrypted
/// backup, unlocked with the account's 6-digit PIN.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum HistoryState {
    /// Not known yet, or the account has no backup: nothing to show.
    #[default]
    Unavailable,
    /// The account has a backup: the PIN can unlock it.
    AskPin,
    /// The PIN was wrong; `attempts_left` when Messenger says.
    WrongPin { attempts_left: Option<i64> },
    /// Checking the PIN and setting this computer up to read the backup.
    Restoring,
    /// Older messages are read from the backup as chats are opened and scrolled.
    Ready,
    /// The PIN can no longer be tried (too many wrong tries), or restoring
    /// failed for good; the reason is shown.
    Failed(String),
}

/// UI -> backend.
#[derive(Debug, Clone, PartialEq)]
pub enum UiCommand {
    /// Cookies pasted by the user (header string, JSON export or cookies.txt).
    Login {
        cookies: String,
    },
    /// Open facebook.com's login page in a window and log in with its cookies.
    LoginWithFacebook,
    Logout,
    /// The user opened a chat: make sure its recent messages are loaded.
    OpenThread {
        thread: ThreadKey,
    },
    /// The user left a chat that got new messages while it was open: mark them
    /// read.
    MarkRead {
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
        /// Id of the message this one replies to.
        reply_to: Option<String>,
        /// People @mentioned in `text`.
        mentions: Vec<Mention>,
    },
    /// Send a photo, video or other file as its own message.
    SendFile {
        thread: ThreadKey,
        path: PathBuf,
        otid: String,
        reply_to: Option<String>,
    },
    /// Send a message again in another chat: its text, then its photos, videos and
    /// files (re-uploaded, so it works between any kinds of chats).
    Forward {
        from: ThreadKey,
        message_id: String,
        to: ThreadKey,
    },
    /// Send a recorded voice message.
    SendVoice {
        thread: ThreadKey,
        clip: VoiceClip,
        otid: String,
        reply_to: Option<String>,
    },
    /// Send a photo pasted from the clipboard (saved as PNG first).
    SendPastedImage {
        thread: ThreadKey,
        image: PastedImage,
        otid: String,
        reply_to: Option<String>,
    },
    /// React to a message; an empty `emoji` removes our reaction.
    React {
        thread: ThreadKey,
        message_id: String,
        emoji: String,
    },
    /// Take back one of our messages for everyone.
    Unsend {
        thread: ThreadKey,
        message_id: String,
    },
    /// Start a poll in a chat (not encrypted). Options are sent trimmed,
    /// without the empty ones.
    CreatePoll {
        thread: ThreadKey,
        question: String,
        options: Vec<String>,
    },
    /// Our choices in a poll, in full (empty: none).
    VotePoll {
        thread: ThreadKey,
        message_id: String,
        options: Vec<i64>,
    },
    /// Remove a message from our own view of the chat; the others still
    /// see it. Not in encrypted chats.
    DeleteForMe {
        thread: ThreadKey,
        message_id: String,
    },
    /// Change the text of one of our messages.
    Edit {
        thread: ThreadKey,
        message_id: String,
        text: String,
    },
    /// What the others may be told about us; sent first of all, and again
    /// when it changes in Settings.
    SetPrivacy(Privacy),
    /// We started (true) or stopped (false) typing in a chat.
    Typing {
        thread: ThreadKey,
        typing: bool,
    },
    /// Download (or read) and decode an image; answered with `ImageLoaded`.
    LoadImage(ImageKey),
    /// Download (or read) and decode a voice message or audio file; answered with
    /// `AudioLoaded`.
    LoadAudio(MediaSource),
    /// Download a photo or video, then open it in the system's default app, or save it
    /// in the Downloads folder.
    OpenMedia {
        url: String,
        filename: String,
        save: bool,
    },
    /// Mute a chat's notifications until `until_ms` (ms since the epoch), -1
    /// until unmuted, 0 to unmute.
    Mute {
        thread: ThreadKey,
        until_ms: i64,
    },
    /// Block (or unblock) the person in a one-to-one chat.
    SetBlocked {
        thread: ThreadKey,
        blocked: bool,
    },
    /// Show a chat as unread again. Messenger has no way to say this, so it
    /// stays on this computer, until the chat is opened.
    MarkUnread {
        thread: ThreadKey,
    },
    /// Delete a chat, on Messenger too.
    DeleteThread {
        thread: ThreadKey,
    },
    /// Accept a message request: the chat joins the main list, and its
    /// sender may see that it was read.
    AcceptRequest {
        thread: ThreadKey,
    },
    /// Rename a group chat.
    RenameGroup {
        thread: ThreadKey,
        name: String,
    },
    /// Add people (user ids) to a group chat.
    AddMembers {
        thread: ThreadKey,
        people: Vec<i64>,
    },
    /// Remove someone from a group chat.
    RemoveMember {
        thread: ThreadKey,
        user_id: i64,
    },
    /// Change a group chat's photo to this file, or remove it.
    SetGroupPhoto {
        thread: ThreadKey,
        photo: Option<PathBuf>,
    },
    /// Make someone an admin of a group chat, or no longer one.
    SetAdmin {
        thread: ThreadKey,
        user_id: i64,
        admin: bool,
    },
    /// Leave a group chat; it leaves the list once Messenger says so.
    LeaveGroup {
        thread: ThreadKey,
    },
    /// Send a sticker (Messenger's Like is `LIKE_STICKER_ID`).
    SendSticker {
        thread: ThreadKey,
        otid: String,
        sticker: Sticker,
        reply_to: Option<String>,
    },
    /// Load the sticker packs in the user's tray; answered with `StickerPacks`.
    LoadStickerPacks,
    /// Load the stickers in a pack; answered with `StickerPackLoaded`.
    LoadStickerPack {
        id: String,
    },
    /// Make a group with these people (2 or more), named `name` if it is not
    /// empty; answered with `ChatStarted`.
    CreateGroup {
        people: Vec<Person>,
        name: String,
    },
    /// Find people to start a chat with; answered with `PeopleFound`.
    SearchPeople {
        query: String,
    },
    /// Open the chat with someone found by `SearchPeople`, starting it if there
    /// is none yet; answered with `ChatStarted`.
    StartChat {
        person: Person,
    },
    /// The text typed in a chat and not sent yet (empty: none), kept with
    /// the cache so it is still there after a restart.
    SetDraft {
        thread: ThreadKey,
        text: String,
    },
    /// Reconnect now after a failure.
    Retry,
    /// Look for a newer build now (the app also looks on its own).
    CheckForUpdates,
    /// Download the offered update and put it in place.
    InstallUpdate,
    /// Unlock the encrypted chat backup with the Messenger PIN (6 digits).
    RestoreHistory {
        pin: String,
    },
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
    /// Upload progress of a file we are sending (pending message `otid`).
    UploadProgress {
        thread: ThreadKey,
        otid: String,
        sent: u64,
        total: u64,
    },
    ImageLoaded {
        key: ImageKey,
        result: Result<DecodedImage, String>,
    },
    AudioLoaded {
        source: MediaSource,
        result: Result<DecodedAudio, String>,
    },
    /// Someone started or stopped typing in a chat.
    Typing {
        thread: ThreadKey,
        user_id: i64,
        name: String,
        typing: bool,
    },
    /// Where the other people of a chat have read up to (all of them, replacing
    /// what the UI had for this chat).
    ReadReceipts {
        thread: ThreadKey,
        receipts: Vec<ReadReceipt>,
    },
    /// The admins of a group chat, us included (all of them, replacing what
    /// the UI had).
    GroupAdmins {
        thread: ThreadKey,
        admins: Vec<i64>,
    },
    /// The nicknames people have in a chat, ours included: user id and
    /// nickname (all of them, replacing what the UI had). Every other event
    /// gives people's own names.
    Nicknames {
        thread: ThreadKey,
        nicknames: Vec<(i64, String)>,
    },
    /// Encrypted chats started, stopped or failed.
    Encryption(EncryptionState),
    /// Where restoring older encrypted messages stands.
    History(HistoryState),
    /// Where updating the app stands.
    Update(UpdateState),
    /// Short message, shown as a toast at the bottom of the window.
    Notice(String),
    /// The answer to `LoadStickerPacks`.
    StickerPacks(Result<Vec<StickerPack>, String>),
    /// The answer to `LoadStickerPack`.
    StickerPackLoaded {
        id: String,
        stickers: Result<Vec<Sticker>, String>,
    },
    /// The answer to `SearchPeople`: the people found, or why the search failed.
    PeopleFound {
        query: String,
        people: Result<Vec<Person>, String>,
    },
    /// The chat asked for with `StartChat` is in the list now: open it.
    ChatStarted(ThreadKey),
    /// Drafts kept from the last run.
    Drafts(Vec<(ThreadKey, String)>),
    /// When people were last on Messenger. `clear`: forget what was known
    /// first (Messenger emptied its presence list).
    Presence {
        clear: bool,
        people: Vec<Presence>,
    },
}

/// How long "Active Xm ago" is shown: after a day, nothing is.
pub const ACTIVE_SHOWN_FOR_MS: i64 = 24 * 60 * 60 * 1000;

/// When someone was last on Messenger, from its presence rows
/// (`LSDeleteThenInsertContactPresence`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Presence {
    pub user_id: i64,
    /// `last_active_timestamp_ms`; 0 when unknown.
    pub last_active_ms: i64,
    /// `expiration_timestamp_ms`: they count as active until then.
    pub active_until_ms: i64,
}

impl Presence {
    pub fn active_now(&self, now_ms: i64) -> bool {
        self.active_until_ms > now_ms
    }

    /// "Active now", "Active 5m ago", "Active 3h ago", or nothing when it's
    /// unknown or more than a day ago.
    pub fn line(&self, now_ms: i64) -> Option<String> {
        if self.active_now(now_ms) {
            return Some("Active now".into());
        }
        if self.last_active_ms <= 0 {
            return None;
        }
        let ago = (now_ms - self.last_active_ms).max(0);
        if ago >= ACTIVE_SHOWN_FOR_MS {
            return None;
        }
        let minutes = (ago / 60_000).max(1);
        Some(if minutes < 60 {
            format!("Active {minutes}m ago")
        } else {
            format!("Active {}h ago", minutes / 60)
        })
    }
}

/// Someone found by a people search.
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    /// Their user id, which is also the key of a one-to-one chat with them.
    pub id: i64,
    pub name: String,
    pub picture_url: Option<String>,
    /// A line about them from Messenger ("Friends", a mutual friend, ...).
    pub detail: String,
}

/// A newer version of the app, from its GitHub releases.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum UpdateState {
    /// Not asked: nothing to show.
    #[default]
    None,
    /// Looking for a newer build because the user asked.
    Checking,
    /// The user asked and this is the newest build.
    UpToDate,
    /// The user asked and GitHub could not be asked.
    CheckFailed(String),
    Available {
        build: u64,
        notes: String,
    },
    Downloading {
        done: u64,
        total: u64,
    },
    /// Installed: runs from the next start.
    Ready {
        build: u64,
    },
    Failed(String),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_poll_needs_a_question_and_two_different_options() {
        assert_eq!(poll_problem("Lunch?", &opts(&["Pho", "Bun cha"])), None);
        assert_eq!(
            poll_problem("   ", &opts(&["Pho", "Bun cha"])),
            Some("Ask a question.")
        );
        assert_eq!(
            poll_problem("Lunch?", &opts(&["Pho", "  ", ""])),
            Some("Add at least two options.")
        );
        assert_eq!(
            poll_problem("Lunch?", &opts(&["Pho", " Pho "])),
            Some("Two options are the same.")
        );
        // Empty rows are left out, not counted.
        assert_eq!(poll_problem("Lunch?", &opts(&["Pho", "", "Com"])), None);
    }

    #[test]
    fn presence_says_active_now_then_how_long_ago() {
        let now = 10 * ACTIVE_SHOWN_FOR_MS;
        let p = |last: i64, until: i64| Presence {
            user_id: 1,
            last_active_ms: last,
            active_until_ms: until,
        };
        assert_eq!(p(now, now + 1).line(now).as_deref(), Some("Active now"));
        assert!(p(now, now + 1).active_now(now));
        assert!(!p(now, now).active_now(now));
        // Just gone: never "0m".
        assert_eq!(
            p(now - 5_000, 0).line(now).as_deref(),
            Some("Active 1m ago")
        );
        assert_eq!(
            p(now - 12 * 60_000, now - 60_000).line(now).as_deref(),
            Some("Active 12m ago")
        );
        assert_eq!(
            p(now - 3 * 3_600_000 - 1, 0).line(now).as_deref(),
            Some("Active 3h ago")
        );
        assert_eq!(p(now - ACTIVE_SHOWN_FOR_MS, 0).line(now), None);
        assert_eq!(p(0, 0).line(now), None);
    }

    #[test]
    fn poll_texts_are_measured_in_utf16_units() {
        let at_max = "a".repeat(POLL_TEXT_MAX);
        let over = "a".repeat(POLL_TEXT_MAX + 1);
        assert_eq!(poll_problem(&at_max, &opts(&["x", "y"])), None);
        assert!(poll_problem(&over, &opts(&["x", "y"])).is_some());
        assert!(poll_problem("Q", &opts(&["x", &over])).is_some());
        // An emoji is two UTF-16 units: 70 of them fill the limit.
        let emoji = "😀".repeat(POLL_TEXT_MAX / 2);
        assert_eq!(poll_problem(&emoji, &opts(&["x", "y"])), None);
        let emoji_over = "😀".repeat(POLL_TEXT_MAX / 2 + 1);
        assert!(poll_problem(&emoji_over, &opts(&["x", "y"])).is_some());
    }
}
