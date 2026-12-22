//! Lightspeed requests sent over the DGW socket: tasks (send a message, fetch
//! threads, ...), database sync queries, and the request envelope around them.
//!
//! The JSON shapes follow mautrix-meta's `pkg/messagix/socket` (AGPL-3.0): field
//! names, field order and which fields are omitted when empty all matter, because
//! the server validates them.

use std::sync::atomic::{AtomicI64, AtomicU16, Ordering};

use serde::{Deserialize, Serialize};

use crate::model::ThreadKey;

/// Activity timestamp that means "newest first, start from the top".
pub const TOP_OF_INBOX_TS: i64 = 9_999_999_999_999;

/// `source` of a send task: sent from an open chat in the inbox.
pub const SOURCE_MESSENGER_INBOX_IN_THREAD: i64 = 65537;
/// MX `table.MESSENGER_INBOX_PENDING_REQUESTS`: sent from a message request,
/// which accepts it.
pub const SOURCE_MESSENGER_INBOX_PENDING_REQUESTS: i64 = 65546;
/// `send_type` values.
pub const SEND_TYPE_TEXT: i64 = 1;
pub const SEND_TYPE_MEDIA: i64 = 3;
/// MX `table.STICKER`.
pub const SEND_TYPE_STICKER: i64 = 2;
/// `initiating_source`: the Facebook inbox.
pub const INITIATING_SOURCE_FACEBOOK_INBOX: i64 = 1;

/// Lightspeed request `type`: task batch, answered with a table.
pub const LS_TYPE_TASKS: u8 = 3;
/// Lightspeed request `type`: stateless task, no answer.
pub const LS_TYPE_STATELESS: u8 = 4;
/// Database query that carries sync params.
pub const LS_TYPE_DB_SYNC_PARAMS: u8 = 1;
/// Database query that carries a cursor.
pub const LS_TYPE_DB_CURSOR: u8 = 2;

/// Unix time in milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Epoch id used by every payload: (unix ms << 22) | 22 random bits.
pub fn epoch_id() -> i64 {
    (now_ms() << 22) | (rand::random::<u32>() & 0x3f_ffff) as i64
}

/// One kind of task: a label (numeric string), a queue and a JSON payload.
pub trait Task: Serialize {
    fn label(&self) -> &str;
    fn queue_name(&self) -> String;
}

/// Send a message: text, or uploaded media (`attachment_fbids`).
#[derive(Debug, Clone, Serialize)]
pub struct SendMessageTask {
    pub thread_id: i64,
    #[serde(with = "i64_as_string")]
    pub otid: i64,
    pub source: i64,
    pub send_type: i64,
    #[serde(rename = "attachment_fbids", skip_serializing_if = "Vec::is_empty")]
    pub attachment_fbids: Vec<i64>,
    pub sync_group: i64,
    #[serde(rename = "reply_metadata", skip_serializing_if = "Option::is_none")]
    pub reply_metadata: Option<ReplyMetadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mention_data: Option<MentionData>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub hot_emoji_size: i32,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub sticker_id: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub initiating_source: i64,
    pub skip_url_preview_gen: i32,
    pub text_has_links: i32,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub strip_forwarded_msg_caption: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub forwarded_msg_id: String,
    pub multitab_env: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub attribution_app_id: i64,
}

impl SendMessageTask {
    /// Make this message a reply to an earlier one (MX `ToMeta`: source type 1, type 0).
    pub fn replying_to(mut self, message_id: Option<&str>) -> Self {
        self.reply_metadata = message_id
            .filter(|id| !id.is_empty())
            .map(|id| ReplyMetadata {
                reply_source_id: id.to_string(),
                reply_source_type: 1,
                reply_type: 0,
            });
        self
    }

    /// A plain text message, with the same defaults the web client uses.
    pub fn text(thread: ThreadKey, otid: i64, text: impl Into<String>) -> Self {
        Self {
            thread_id: thread,
            otid,
            source: SOURCE_MESSENGER_INBOX_IN_THREAD,
            send_type: SEND_TYPE_TEXT,
            attachment_fbids: Vec::new(),
            sync_group: 1,
            reply_metadata: None,
            mention_data: None,
            text: text.into(),
            hot_emoji_size: 0,
            sticker_id: 0,
            initiating_source: INITIATING_SOURCE_FACEBOOK_INBOX,
            skip_url_preview_gen: 0,
            text_has_links: 0,
            strip_forwarded_msg_caption: 0,
            forwarded_msg_id: String::new(),
            multitab_env: 0,
            url: String::new(),
            attribution_app_id: 0,
        }
    }

    /// Sent from a message request: replying accepts it (MX `ToMeta`).
    pub fn sent_from_requests(mut self, request: bool) -> Self {
        if request {
            self.source = SOURCE_MESSENGER_INBOX_PENDING_REQUESTS;
        }
        self
    }

    /// A sticker from the user's tray, as MX `ToMeta` sends it (`SendType`
    /// STICKER and its id).
    pub fn sticker(thread: ThreadKey, otid: i64, sticker_id: i64) -> Self {
        Self {
            send_type: SEND_TYPE_STICKER,
            sticker_id,
            ..Self::text(thread, otid, "")
        }
    }

    /// Uploaded photos/videos (ids from the upload endpoint), as MX `ToMeta` sends them.
    pub fn media(thread: ThreadKey, otid: i64, fbids: Vec<i64>) -> Self {
        Self {
            send_type: SEND_TYPE_MEDIA,
            attachment_fbids: fbids,
            ..Self::text(thread, otid, "")
        }
    }
}

impl Task for SendMessageTask {
    fn label(&self) -> &str {
        "46"
    }
    fn queue_name(&self) -> String {
        self.thread_id.to_string()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ReplyMetadata {
    pub reply_source_id: String,
    pub reply_source_type: i64,
    pub reply_type: i64,
}

/// Comma-separated lists, one entry per mention.
#[derive(Debug, Clone, Serialize)]
pub struct MentionData {
    pub mention_ids: String,
    pub mention_offsets: String,
    pub mention_lengths: String,
    pub mention_types: String,
}

/// React to a message, or remove our reaction (empty `reaction`).
#[derive(Debug, Clone, Serialize)]
pub struct SendReactionTask {
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub thread_key: i64,
    pub timestamp_ms: i64,
    pub message_id: String,
    pub actor_id: i64,
    /// Unicode emoji without variation selectors; empty removes the reaction.
    pub reaction: String,
    /// Always null.
    pub reaction_style: Option<()>,
    pub sync_group: i64,
    pub send_attribution: i64,
}

impl SendReactionTask {
    pub fn new(thread: ThreadKey, message_id: &str, actor_id: i64, reaction: &str) -> Self {
        Self {
            thread_key: thread,
            timestamp_ms: now_ms(),
            message_id: message_id.to_string(),
            actor_id,
            reaction: strip_variation_selectors(reaction),
            reaction_style: None,
            sync_group: 1,
            send_attribution: SOURCE_MESSENGER_INBOX_IN_THREAD,
        }
    }
}

impl Task for SendReactionTask {
    fn label(&self) -> &str {
        "29"
    }
    fn queue_name(&self) -> String {
        serde_json::to_string(&["reaction", self.message_id.as_str()])
            .expect("strings always serialize")
    }
}

/// Emoji as Messenger stores reactions: without U+FE0E / U+FE0F (MX does the same).
pub fn strip_variation_selectors(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{fe0e}' | '\u{fe0f}'))
        .collect()
}

/// Unsend one of our messages for everyone.
#[derive(Debug, Clone, Serialize)]
pub struct DeleteMessageTask {
    pub message_id: String,
}

impl Task for DeleteMessageTask {
    fn label(&self) -> &str {
        "33"
    }
    fn queue_name(&self) -> String {
        "unsend_message".to_string()
    }
}

/// Change the text of one of our messages.
#[derive(Debug, Clone, Serialize)]
pub struct EditMessageTask {
    pub message_id: String,
    pub text: String,
}

impl Task for EditMessageTask {
    fn label(&self) -> &str {
        "742"
    }
    fn queue_name(&self) -> String {
        "edit_message".to_string()
    }
}

/// Typing indicator; sent as a stateless task (no queue, no answer).
#[derive(Debug, Clone, Serialize)]
pub struct UpdatePresenceTask {
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub thread_key: i64,
    pub is_group_thread: i64,
    pub is_typing: i64,
    pub attribution: i64,
    pub sync_group: i64,
    pub thread_type: i64,
}

impl Task for UpdatePresenceTask {
    fn label(&self) -> &str {
        "3"
    }
    fn queue_name(&self) -> String {
        String::new()
    }
}

/// Mark a thread read up to a timestamp.
#[derive(Debug, Clone, Serialize)]
pub struct ThreadMarkReadTask {
    pub thread_id: i64,
    pub last_read_watermark_ts: i64,
    pub sync_group: i64,
}

impl Task for ThreadMarkReadTask {
    fn label(&self) -> &str {
        "21"
    }
    fn queue_name(&self) -> String {
        self.thread_id.to_string()
    }
}

/// Mute a thread's notifications: until `mute_expire_time_ms` (ms since the
/// epoch), -1 until unmuted, 0 to unmute. Go: `MuteThreadTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct MuteThreadTask {
    pub thread_key: i64,
    /// 0
    pub mailbox_type: i64,
    pub mute_expire_time_ms: i64,
    /// 1, or 95 for an encrypted chat (named by its Facebook key).
    pub sync_group: i64,
}

impl Task for MuteThreadTask {
    fn label(&self) -> &str {
        "144"
    }
    fn queue_name(&self) -> String {
        self.thread_key.to_string()
    }
}

/// Mute a thread's calls; MX sends it together with `MuteThreadTask`.
/// Go: `MuteCallsFromThreadTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct MuteCallsFromThreadTask {
    pub thread_key: i64,
    pub mailbox_type: i64,
    pub mute_calls_expire_time_ms: i64,
    pub request_id: String,
    pub sync_group: i64,
}

impl Task for MuteCallsFromThreadTask {
    fn label(&self) -> &str {
        "229"
    }
    fn queue_name(&self) -> String {
        self.thread_key.to_string()
    }
}

/// Delete a chat (for us). Go: `DeleteThreadTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct DeleteThreadTask {
    pub thread_key: i64,
    /// 0
    pub remove_type: i64,
    /// 1, or 95 for an encrypted chat (named by its Facebook key).
    pub sync_group: i64,
}

impl Task for DeleteThreadTask {
    fn label(&self) -> &str {
        "146"
    }
    fn queue_name(&self) -> String {
        self.thread_key.to_string()
    }
}

/// Accept a message request. Go: `AcceptMessageRequestTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct AcceptMessageRequestTask {
    pub thread_key: i64,
    /// 1, or 95 for an encrypted chat (named by its Facebook key).
    pub sync_group: i64,
    /// Instagram's folder; always null on Messenger.
    pub ig_folder: Option<i64>,
}

impl Task for AcceptMessageRequestTask {
    fn label(&self) -> &str {
        "66"
    }
    fn queue_name(&self) -> String {
        "message_request".into()
    }
}

/// Rename a group. Go: `RenameThreadTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct RenameThreadTask {
    pub thread_key: i64,
    pub thread_name: String,
    /// 1
    pub sync_group: i64,
}

impl Task for RenameThreadTask {
    fn label(&self) -> &str {
        "32"
    }
    fn queue_name(&self) -> String {
        self.thread_key.to_string()
    }
}

/// Add people to a group. Go: `AddParticipantsTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct AddParticipantsTask {
    pub thread_key: i64,
    pub contact_ids: Vec<i64>,
    /// 1
    pub sync_group: i64,
}

impl Task for AddParticipantsTask {
    fn label(&self) -> &str {
        "23"
    }
    fn queue_name(&self) -> String {
        self.thread_key.to_string()
    }
}

/// Remove someone from a group; ourselves to leave it. Go:
/// `RemoveParticipantTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct RemoveParticipantTask {
    pub thread_id: i64,
    pub contact_id: i64,
    /// 1
    pub sync_group: i64,
}

impl Task for RemoveParticipantTask {
    fn label(&self) -> &str {
        "140"
    }
    fn queue_name(&self) -> String {
        "remove_participant_v2".into()
    }
}

/// Change a group's photo. Go: `SetThreadImageTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct SetThreadImageTask {
    pub thread_key: i64,
    /// An uploaded photo; 0 (left out) removes the group's photo.
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub image_id: i64,
    /// 1
    pub sync_group: i64,
}

impl Task for SetThreadImageTask {
    fn label(&self) -> &str {
        "37"
    }
    fn queue_name(&self) -> String {
        "thread_image".into()
    }
}

/// Make someone an admin of a group, or no longer one. Go: `UpdateAdminTask`
/// (socket/threads.go), which messagix defines but mautrix-meta never sends.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateAdminTask {
    pub thread_key: i64,
    pub contact_id: i64,
    /// 1 or 0
    pub is_admin: i64,
}

impl Task for UpdateAdminTask {
    fn label(&self) -> &str {
        "25"
    }
    fn queue_name(&self) -> String {
        "admin_status".into()
    }
}

/// Make a group. Go: `CreateGroupPayload` (socket/threads.go); MX
/// `CreateGroup` sends source 0 and send type 8.
#[derive(Debug, Clone, Serialize)]
pub struct CreateGroupPayload {
    /// A new epoch id: the group's key until Messenger gives the real one.
    pub thread_id: i64,
    pub otid: String,
    pub source: i64,
    pub send_type: i64,
}

/// Go: `CreateGroupTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct CreateGroupTask {
    pub participants: Vec<i64>,
    pub send_payload: CreateGroupPayload,
}

impl CreateGroupTask {
    /// MX `CreateGroup`: new epoch ids for the thread and the otid.
    pub fn new(participants: Vec<i64>) -> Self {
        Self {
            participants,
            send_payload: CreateGroupPayload {
                thread_id: epoch_id(),
                otid: epoch_id().to_string(),
                source: 0,
                send_type: 8,
            },
        }
    }
}

impl Task for CreateGroupTask {
    fn label(&self) -> &str {
        "130"
    }
    fn queue_name(&self) -> String {
        self.send_payload.thread_id.to_string()
    }
}

/// Delete a message for ourselves only. Go: `DeleteMessageMeOnlyTask`
/// (socket/messages.go).
#[derive(Debug, Clone, Serialize)]
pub struct DeleteMessageMeOnlyTask {
    #[serde(skip_serializing_if = "is_zero")]
    pub thread_key: i64,
    pub message_id: String,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

impl Task for DeleteMessageMeOnlyTask {
    fn label(&self) -> &str {
        "155"
    }
    fn queue_name(&self) -> String {
        "155".into()
    }
}

/// Block (action 1) or unblock (0) someone. Go: `SetUserBlockStatusTask`
/// (socket/contacts.go), as MX `HandleMatrixBlockUser` sends it.
#[derive(Debug, Clone, Serialize)]
pub struct SetUserBlockStatusTask {
    pub blockee_id: i64,
    pub request_id: String,
    pub is_messenger_note_block: bool,
    pub user_block_action: i64,
}

impl Task for SetUserBlockStatusTask {
    fn label(&self) -> &str {
        "334"
    }
    fn queue_name(&self) -> String {
        "native_sync_block".into()
    }
}

/// Start a poll. Go: `CreatePollTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct CreatePollTask {
    pub question_text: String,
    pub thread_key: i64,
    pub options: Vec<String>,
    /// 1
    pub sync_group: i64,
}

impl Task for CreatePollTask {
    fn label(&self) -> &str {
        "163"
    }
    fn queue_name(&self) -> String {
        "poll_creation".into()
    }
}

/// Vote in a poll: the options picked, sorted. Go: `UpdatePollTask`
/// (socket/threads.go); its empty lists are sent as `[]`.
#[derive(Debug, Clone, Serialize)]
pub struct UpdatePollTask {
    pub thread_key: i64,
    pub poll_id: i64,
    pub added_options: Vec<std::collections::BTreeMap<String, i64>>,
    pub selected_options: Vec<i64>,
    /// 1
    pub sync_group: i64,
}

impl Task for UpdatePollTask {
    fn label(&self) -> &str {
        "164"
    }
    fn queue_name(&self) -> String {
        "poll_update".into()
    }
}

/// Ask for a poll's options and votes. Go: `PollPointQueryTask`
/// (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct PollPointQueryTask {
    pub thread_key: i64,
    pub poll_id: i64,
    /// 1
    pub sync_group: i64,
    pub is_cm_poll: i64,
}

impl Task for PollPointQueryTask {
    fn label(&self) -> &str {
        "170"
    }
    fn queue_name(&self) -> String {
        "poll_point_query".into()
    }
}

/// Search people (and chats) by name. Go: `SearchUserTask` (socket/contacts.go).
/// MX sends a secondary copy of each search too, and ignores its answer.
#[derive(Debug, Clone, Serialize)]
pub struct SearchUserTask {
    pub query: String,
    /// `table::SearchType` values.
    pub supported_types: Vec<i64>,
    /// null
    pub session_id: Option<serde_json::Value>,
    pub surface_type: i64,
    /// null
    pub selected_participants: Option<Vec<i64>>,
    pub group_id: Option<i64>,
    pub community_id: Option<i64>,
    pub query_id: Option<i64>,
    #[serde(skip)]
    pub secondary: bool,
}

impl SearchUserTask {
    /// The search MX's `SearchUsers` sends (pkg/connector/startchat.go): contacts,
    /// groups, pages, non-contacts, the four Instagram kinds and community chats.
    pub fn people(query: &str) -> Self {
        Self {
            query: query.to_string(),
            supported_types: vec![1, 3, 4, 2, 6, 7, 8, 9, 13],
            session_id: None,
            surface_type: 5,
            selected_participants: None,
            group_id: None,
            community_id: None,
            query_id: None,
            secondary: false,
        }
    }
}

impl Task for SearchUserTask {
    fn label(&self) -> &str {
        if self.secondary { "31" } else { "30" }
    }
    fn queue_name(&self) -> String {
        if self.secondary {
            "search_secondary".to_string()
        } else {
            format!(r#"["search_primary",{}]"#, now_ms())
        }
    }
}

/// Start an encrypted one-to-one chat with `wa_jid` (the person's id). The
/// answer issues more tasks (`LSIssueNewTask`) to run next.
/// Go: `CreateWhatsAppThreadTask` (socket/threads.go).
#[derive(Debug, Clone, Serialize)]
pub struct CreateWhatsAppThreadTask {
    pub wa_jid: i64,
    pub offline_thread_key: i64,
    /// 15: `ENCRYPTED_OVER_WA_ONE_TO_ONE`.
    pub thread_type: i64,
    /// 0: `INBOX`.
    pub folder_type: i64,
    pub bump_timestamp_ms: i64,
    /// 0
    pub tam_thread_subtype: i64,
}

impl Task for CreateWhatsAppThreadTask {
    fn label(&self) -> &str {
        "388"
    }
    fn queue_name(&self) -> String {
        self.offline_thread_key.to_string()
    }
}

/// A task the server asked us to run (`LSIssueNewTask`), sent back as it came:
/// its label, queue and raw JSON payload. Go: `LSIssueNewTask.Create`.
#[derive(Debug, Clone)]
pub struct IssuedTask {
    pub label: String,
    pub queue: String,
    pub payload: Box<serde_json::value::RawValue>,
}

impl IssuedTask {
    /// `None` when the payload is not JSON.
    pub fn new(label: String, queue: String, payload: &str) -> Option<Self> {
        let payload = serde_json::value::RawValue::from_string(payload.to_string()).ok()?;
        Some(Self {
            label,
            queue,
            payload,
        })
    }
}

impl Serialize for IssuedTask {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.payload.serialize(s)
    }
}

impl Task for IssuedTask {
    fn label(&self) -> &str {
        &self.label
    }
    fn queue_name(&self) -> String {
        self.queue.clone()
    }
}

/// Fetch a page of messages older than a reference message.
#[derive(Debug, Clone, Serialize)]
pub struct FetchMessagesTask {
    pub thread_key: i64,
    pub direction: i64,
    pub reference_timestamp_ms: i64,
    pub reference_message_id: String,
    pub sync_group: i64,
    pub cursor: String,
}

impl Task for FetchMessagesTask {
    fn label(&self) -> &str {
        "228"
    }
    fn queue_name(&self) -> String {
        format!("mrq.{}", self.thread_key)
    }
}

/// Load a thread that has no messages locally (used instead of FetchMessagesTask
/// when there is no reference message yet).
#[derive(Debug, Clone, Serialize)]
pub struct CreateThreadTask {
    pub thread_fbid: i64,
    pub force_upsert: i32,
    pub use_open_messenger_transport: i32,
    pub sync_group: i32,
    pub metadata_only: i32,
    pub preview_only: i32,
}

impl CreateThreadTask {
    pub fn new(thread: ThreadKey) -> Self {
        Self {
            thread_fbid: thread,
            force_upsert: 0,
            use_open_messenger_transport: 0,
            sync_group: 1,
            metadata_only: 0,
            preview_only: 0,
        }
    }
}

impl Task for CreateThreadTask {
    fn label(&self) -> &str {
        "209"
    }
    fn queue_name(&self) -> String {
        self.thread_fbid.to_string()
    }
}

/// Ask for a person's contact row (name, picture); it comes back as a
/// `LSDeleteThenInsertContact` row. Go: `GetContactsFullTask` (socket/contacts.go).
#[derive(Debug, Clone, Serialize)]
pub struct GetContactsFullTask {
    pub contact_id: i64,
}

impl Task for GetContactsFullTask {
    fn label(&self) -> &str {
        "207"
    }
    fn queue_name(&self) -> String {
        "cpq_v2".to_string()
    }
}

/// Fetch a page of threads (chat list).
#[derive(Debug, Clone, Serialize)]
pub struct FetchThreadsTask {
    pub is_after: i32,
    pub parent_thread_key: i64,
    pub reference_thread_key: i64,
    pub reference_activity_timestamp: i64,
    pub additional_pages_to_fetch: i32,
    /// A cursor string, or null.
    pub cursor: Option<String>,
    pub messaging_tag: Option<String>,
    pub sync_group: i64,
}

impl Task for FetchThreadsTask {
    fn label(&self) -> &str {
        "145"
    }
    fn queue_name(&self) -> String {
        "trq".to_string()
    }
}

/// One task inside a task batch.
#[derive(Debug, Clone, Serialize)]
pub struct TaskData {
    pub failure_count: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub payload: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub queue_name: String,
    pub task_id: i64,
}

#[derive(Debug, Clone, Serialize)]
struct TaskPayload<'a> {
    epoch_id: i64,
    #[serde(skip_serializing_if = "str::is_empty")]
    data_trace_id: &'a str,
    #[serde(skip_serializing_if = "<[TaskData]>::is_empty")]
    tasks: &'a [TaskData],
    version_id: String,
}

/// Database sync query (the init payload of a persistent stream).
#[derive(Debug, Clone, Serialize)]
pub struct DatabaseQuery {
    pub database: i64,
    pub last_applied_cursor: Option<String>,
    pub sync_params: Option<String>,
    pub epoch_id: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub data_trace_id: String,
    /// Raw JSON number (the LS schema version).
    pub version: serde_json::Number,
    pub failure_count: Option<i64>,
}

/// Envelope of every Lightspeed request sent over the socket.
#[derive(Debug, Clone, Serialize)]
struct LsRequest<'a> {
    app_id: &'a str,
    payload: &'a str,
    request_id: u16,
    #[serde(rename = "type")]
    kind: u8,
}

/// A response frame: `payload` is a JSON string with the `steps`, `sp` its dependencies.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PublishResponse {
    // Server-pushed frames send `"request_id":null`; `default` alone only covers a missing key.
    #[serde(default, deserialize_with = "crate::proto::null_default")]
    pub request_id: i64,
    #[serde(default, deserialize_with = "crate::proto::null_default")]
    pub payload: String,
    #[serde(default, deserialize_with = "crate::proto::null_default")]
    pub sp: Vec<String>,
    #[serde(default, deserialize_with = "crate::proto::null_default")]
    #[allow(dead_code)] // part of the frame; not needed by the client
    pub target: i64,
}

#[cfg(test)]
mod null_frame_test {
    use super::*;
    #[test]
    fn null_fields_parse_as_defaults() {
        let r = PublishResponse::parse_frame(
            br#"{"request_id":null,"payload":"{}","sp":null,"target":null}"#,
        )
        .unwrap();
        assert_eq!(
            (r.request_id, r.payload.as_str(), r.sp.len(), r.target),
            (0, "{}", 0, 0)
        );
        let r = PublishResponse::parse_frame(br#"{"request_id":7,"payload":null}"#).unwrap();
        assert_eq!((r.request_id, r.payload.as_str()), (7, ""));
    }
}

impl PublishResponse {
    pub fn parse_frame(frame: &[u8]) -> serde_json::Result<Self> {
        serde_json::from_slice(frame)
    }
}

/// Counters shared by every request of one client: request (packet) ids and task ids.
#[derive(Debug, Default)]
pub struct Counters {
    packets: AtomicU16,
    tasks: AtomicI64,
}

impl Counters {
    /// Next request id; never 0.
    pub fn next_request_id(&self) -> u16 {
        loop {
            let id = self.packets.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if id != 0 {
                return id;
            }
        }
    }

    pub fn next_task_id(&self) -> i64 {
        self.tasks.fetch_add(1, Ordering::Relaxed) + 1
    }
}

/// Collects tasks into one batch payload.
pub struct TaskBatch<'c> {
    counters: &'c Counters,
    tasks: Vec<TaskData>,
}

impl<'c> TaskBatch<'c> {
    pub fn new(counters: &'c Counters) -> Self {
        Self {
            counters,
            tasks: Vec::new(),
        }
    }

    /// Add a task and return its task id.
    pub fn add<T: Task>(&mut self, task: &T) -> i64 {
        let task_id = self.counters.next_task_id();
        self.tasks.push(TaskData {
            failure_count: None,
            label: task.label().to_string(),
            payload: serde_json::to_string(task).expect("task payloads always serialize"),
            queue_name: task.queue_name(),
            task_id,
        });
        task_id
    }

    /// The batch payload JSON (`{"epoch_id":..,"tasks":[..],"version_id":".."}`).
    pub fn finish(self, version_id: i64) -> String {
        let payload = TaskPayload {
            epoch_id: epoch_id(),
            data_trace_id: "",
            tasks: &self.tasks,
            version_id: version_id.to_string(),
        };
        serde_json::to_string(&payload).expect("task batch always serializes")
    }
}

/// Payload of a stateless task (request type 4): `{"label","payload","version"}`,
/// the version as a string (MX `StatelessTaskData`).
pub fn stateless_task<T: Task>(task: &T, version_id: i64) -> String {
    #[derive(Serialize)]
    struct Stateless<'a> {
        label: &'a str,
        payload: String,
        version: String,
    }
    debug_assert!(
        task.queue_name().is_empty(),
        "stateful task sent as stateless"
    );
    serde_json::to_string(&Stateless {
        label: task.label(),
        payload: serde_json::to_string(task).expect("task payloads always serialize"),
        version: version_id.to_string(),
    })
    .expect("stateless task always serializes")
}

/// Wrap a payload in the Lightspeed request envelope. Returns the bytes and the request id.
pub fn encode_ls_request(
    counters: &Counters,
    app_id: &str,
    payload: &str,
    kind: u8,
) -> (Vec<u8>, u16) {
    let request_id = counters.next_request_id();
    let req = LsRequest {
        app_id,
        payload,
        request_id,
        kind,
    };
    (
        serde_json::to_vec(&req).expect("request always serializes"),
        request_id,
    )
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

/// Go's `json:",string"` on an int64: written as a JSON string.
mod i64_as_string {
    use serde::Serializer;

    pub fn serialize<S: Serializer>(v: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_text_task_json_matches_web_client_shape() {
        let t = SendMessageTask::text(123, 7_000_000_000_000_000_001, "hi");
        let json = serde_json::to_string(&t).unwrap();
        assert_eq!(
            json,
            r#"{"thread_id":123,"otid":"7000000000000000001","source":65537,"send_type":1,"sync_group":1,"text":"hi","initiating_source":1,"skip_url_preview_gen":0,"text_has_links":0,"multitab_env":0}"#
        );
        assert_eq!(t.queue_name(), "123");
        assert_eq!(t.label(), "46");

        // Media: send_type 3, the ids as JSON numbers (exact beyond 2^53), no text.
        let t = SendMessageTask::media(123, 7_000_000_000_000_000_001, vec![9007199254740993]);
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            r#"{"thread_id":123,"otid":"7000000000000000001","source":65537,"send_type":3,"attachment_fbids":[9007199254740993],"sync_group":1,"initiating_source":1,"skip_url_preview_gen":0,"text_has_links":0,"multitab_env":0}"#
        );
    }

    #[test]
    fn reply_reaction_unsend_edit_and_typing_shapes() {
        let t = SendMessageTask::text(5, 7, "ok").replying_to(Some("mid.$abc"));
        let v: serde_json::Value = serde_json::to_value(&t).unwrap();
        assert_eq!(
            v["reply_metadata"],
            serde_json::json!({"reply_source_id":"mid.$abc","reply_source_type":1,"reply_type":0})
        );
        let t = SendMessageTask::text(5, 7, "ok").replying_to(Some(""));
        assert!(
            serde_json::to_value(&t)
                .unwrap()
                .get("reply_metadata")
                .is_none()
        );

        let mut r = SendReactionTask::new(5, "mid.$abc", 42, "\u{2764}\u{fe0f}");
        r.timestamp_ms = 1000;
        let v: serde_json::Value = serde_json::to_value(&r).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "thread_key": 5, "timestamp_ms": 1000, "message_id": "mid.$abc",
                "actor_id": 42, "reaction": "\u{2764}", "reaction_style": null,
                "sync_group": 1, "send_attribution": 65537
            })
        );
        assert!(
            serde_json::to_string(&r)
                .unwrap()
                .starts_with(r#"{"thread_key":5,"timestamp_ms""#)
        );
        assert_eq!(r.label(), "29");
        assert_eq!(r.queue_name(), r#"["reaction","mid.$abc"]"#);

        let d = DeleteMessageTask {
            message_id: "mid.$x".into(),
        };
        assert_eq!(
            serde_json::to_string(&d).unwrap(),
            r#"{"message_id":"mid.$x"}"#
        );
        assert_eq!(
            (d.label(), d.queue_name().as_str()),
            ("33", "unsend_message")
        );

        let e = EditMessageTask {
            message_id: "mid.$x".into(),
            text: "fixed".into(),
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"message_id":"mid.$x","text":"fixed"}"#
        );
        assert_eq!(
            (e.label(), e.queue_name().as_str()),
            ("742", "edit_message")
        );

        let p = UpdatePresenceTask {
            thread_key: 5,
            is_group_thread: 0,
            is_typing: 1,
            attribution: 0,
            sync_group: 1,
            thread_type: 1,
        };
        let payload = stateless_task(&p, 99);
        let v: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(v["label"], "3");
        assert_eq!(v["version"], "99");
        assert_eq!(
            v["payload"],
            r#"{"thread_key":5,"is_group_thread":0,"is_typing":1,"attribution":0,"sync_group":1,"thread_type":1}"#
        );
    }

    #[test]
    fn fetch_threads_task_keeps_nulls() {
        let t = FetchThreadsTask {
            is_after: 0,
            parent_thread_key: -1,
            reference_thread_key: 0,
            reference_activity_timestamp: TOP_OF_INBOX_TS,
            additional_pages_to_fetch: 0,
            cursor: None,
            messaging_tag: None,
            sync_group: 95,
        };
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            r#"{"is_after":0,"parent_thread_key":-1,"reference_thread_key":0,"reference_activity_timestamp":9999999999999,"additional_pages_to_fetch":0,"cursor":null,"messaging_tag":null,"sync_group":95}"#
        );
        assert_eq!(t.queue_name(), "trq");
    }

    #[test]
    fn batch_and_envelope() {
        let c = Counters::default();
        let mut b = TaskBatch::new(&c);
        let id = b.add(&ThreadMarkReadTask {
            thread_id: 5,
            last_read_watermark_ts: 10,
            sync_group: 1,
        });
        assert_eq!(id, 1);
        let payload = b.finish(42);
        let v: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(v["version_id"], "42");
        assert!(v.get("data_trace_id").is_none());
        let task = &v["tasks"][0];
        assert_eq!(task["failure_count"], serde_json::Value::Null);
        assert_eq!(task["label"], "21");
        assert_eq!(task["queue_name"], "5");
        assert_eq!(task["task_id"], 1);
        assert_eq!(
            task["payload"],
            r#"{"thread_id":5,"last_read_watermark_ts":10,"sync_group":1}"#
        );
        let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys.len(), 3);

        let (req, rid) = encode_ls_request(&c, "123", &payload, LS_TYPE_TASKS);
        assert_eq!(rid, 1);
        let r: serde_json::Value = serde_json::from_slice(&req).unwrap();
        assert_eq!(r["app_id"], "123");
        assert_eq!(r["type"], 3);
        assert_eq!(r["request_id"], 1);
        assert_eq!(r["payload"], payload);
    }

    #[test]
    fn request_ids_skip_zero() {
        let c = Counters::default();
        c.packets.store(u16::MAX, Ordering::Relaxed);
        assert_eq!(c.next_request_id(), 1);
    }

    #[test]
    fn database_query_shape() {
        let q = DatabaseQuery {
            database: 1,
            last_applied_cursor: Some("abc".into()),
            sync_params: None,
            epoch_id: 9,
            data_trace_id: String::new(),
            version: serde_json::Number::from(7i64),
            failure_count: None,
        };
        assert_eq!(
            serde_json::to_string(&q).unwrap(),
            r#"{"database":1,"last_applied_cursor":"abc","sync_params":null,"epoch_id":9,"version":7,"failure_count":null}"#
        );
    }

    #[test]
    fn epoch_id_has_time_in_high_bits() {
        let e = epoch_id();
        let ms = e >> 22;
        assert!((now_ms() - ms).abs() < 5_000);
    }

    #[test]
    fn chat_action_tasks_match_messagix() {
        let mute = MuteThreadTask {
            thread_key: 5,
            mailbox_type: 0,
            mute_expire_time_ms: -1,
            sync_group: 1,
        };
        assert_eq!(
            serde_json::to_string(&mute).unwrap(),
            r#"{"thread_key":5,"mailbox_type":0,"mute_expire_time_ms":-1,"sync_group":1}"#
        );
        assert_eq!((mute.label(), mute.queue_name().as_str()), ("144", "5"));

        let calls = MuteCallsFromThreadTask {
            thread_key: 5,
            mailbox_type: 0,
            mute_calls_expire_time_ms: -1,
            request_id: "r".into(),
            sync_group: 95,
        };
        assert_eq!(
            serde_json::to_string(&calls).unwrap(),
            r#"{"thread_key":5,"mailbox_type":0,"mute_calls_expire_time_ms":-1,"request_id":"r","sync_group":95}"#
        );
        assert_eq!((calls.label(), calls.queue_name().as_str()), ("229", "5"));

        let delete = DeleteThreadTask {
            thread_key: 5,
            remove_type: 0,
            sync_group: 1,
        };
        assert_eq!(
            serde_json::to_string(&delete).unwrap(),
            r#"{"thread_key":5,"remove_type":0,"sync_group":1}"#
        );
        assert_eq!((delete.label(), delete.queue_name().as_str()), ("146", "5"));

        let search = SearchUserTask::people("bob");
        assert_eq!(
            serde_json::to_string(&search).unwrap(),
            r#"{"query":"bob","supported_types":[1,3,4,2,6,7,8,9,13],"session_id":null,"surface_type":5,"selected_participants":null,"group_id":null,"community_id":null,"query_id":null}"#
        );
        assert_eq!(search.label(), "30");
        assert!(search.queue_name().starts_with(r#"["search_primary","#));
        let mut secondary = search.clone();
        secondary.secondary = true;
        assert_eq!(
            (secondary.label(), secondary.queue_name().as_str()),
            ("31", "search_secondary")
        );

        let create = CreateWhatsAppThreadTask {
            wa_jid: 5,
            offline_thread_key: 9,
            thread_type: 15,
            folder_type: 0,
            bump_timestamp_ms: 7,
            tam_thread_subtype: 0,
        };
        assert_eq!(
            serde_json::to_string(&create).unwrap(),
            r#"{"wa_jid":5,"offline_thread_key":9,"thread_type":15,"folder_type":0,"bump_timestamp_ms":7,"tam_thread_subtype":0}"#
        );
        assert_eq!((create.label(), create.queue_name().as_str()), ("388", "9"));
    }

    #[test]
    fn sticker_send_task_has_the_sticker_type_and_id() {
        let task = SendMessageTask::sticker(5, 7, 369_239_263_222_822);
        let v = serde_json::to_value(&task).unwrap();
        assert_eq!(v["send_type"], 2);
        assert_eq!(v["sticker_id"], 369_239_263_222_822_i64);
        assert_eq!(v["otid"], "7");
        assert!(v.get("text").is_none());
        assert_eq!(task.queue_name(), "5");
    }

    #[test]
    fn message_request_tasks_match_messagix() {
        let accept = AcceptMessageRequestTask {
            thread_key: 5,
            sync_group: 95,
            ig_folder: None,
        };
        assert_eq!(
            serde_json::to_string(&accept).unwrap(),
            r#"{"thread_key":5,"sync_group":95,"ig_folder":null}"#
        );
        assert_eq!(
            (accept.label(), accept.queue_name().as_str()),
            ("66", "message_request")
        );
        // A reply from a request goes from the requests folder.
        let reply = SendMessageTask::text(5, 7, "hi").sent_from_requests(true);
        assert_eq!(reply.source, 65546);
        assert_eq!(
            SendMessageTask::text(5, 7, "hi")
                .sent_from_requests(false)
                .source,
            65537
        );
    }

    #[test]
    fn group_tasks_match_messagix() {
        let rename = RenameThreadTask {
            thread_key: 5,
            thread_name: "Book \"club\"".into(),
            sync_group: 1,
        };
        assert_eq!(
            serde_json::to_string(&rename).unwrap(),
            r#"{"thread_key":5,"thread_name":"Book \"club\"","sync_group":1}"#
        );
        assert_eq!((rename.label(), rename.queue_name().as_str()), ("32", "5"));

        let add = AddParticipantsTask {
            thread_key: 5,
            contact_ids: vec![11, 12],
            sync_group: 1,
        };
        assert_eq!(
            serde_json::to_string(&add).unwrap(),
            r#"{"thread_key":5,"contact_ids":[11,12],"sync_group":1}"#
        );
        assert_eq!((add.label(), add.queue_name().as_str()), ("23", "5"));

        let remove = RemoveParticipantTask {
            thread_id: 5,
            contact_id: 11,
            sync_group: 1,
        };
        assert_eq!(
            serde_json::to_string(&remove).unwrap(),
            r#"{"thread_id":5,"contact_id":11,"sync_group":1}"#
        );
        assert_eq!(
            (remove.label(), remove.queue_name().as_str()),
            ("140", "remove_participant_v2")
        );

        let mut photo = SetThreadImageTask {
            thread_key: 5,
            image_id: 9,
            sync_group: 1,
        };
        assert_eq!(
            serde_json::to_string(&photo).unwrap(),
            r#"{"thread_key":5,"image_id":9,"sync_group":1}"#
        );
        photo.image_id = 0;
        assert_eq!(
            serde_json::to_string(&photo).unwrap(),
            r#"{"thread_key":5,"sync_group":1}"#
        );
        assert_eq!(
            (photo.label(), photo.queue_name().as_str()),
            ("37", "thread_image")
        );

        let admin = UpdateAdminTask {
            thread_key: 5,
            contact_id: 11,
            is_admin: 1,
        };
        assert_eq!(
            serde_json::to_string(&admin).unwrap(),
            r#"{"thread_key":5,"contact_id":11,"is_admin":1}"#
        );
        assert_eq!(
            (admin.label(), admin.queue_name().as_str()),
            ("25", "admin_status")
        );
    }

    #[test]
    fn new_tasks_match_messagix() {
        let group = CreateGroupTask {
            participants: vec![11, 12],
            send_payload: CreateGroupPayload {
                thread_id: 99,
                otid: "77".into(),
                source: 0,
                send_type: 8,
            },
        };
        assert_eq!(
            serde_json::to_string(&group).unwrap(),
            r#"{"participants":[11,12],"send_payload":{"thread_id":99,"otid":"77","source":0,"send_type":8}}"#
        );
        assert_eq!((group.label(), group.queue_name().as_str()), ("130", "99"));
        let fresh = CreateGroupTask::new(vec![1]);
        assert!(fresh.send_payload.thread_id > 0);
        assert_eq!(fresh.send_payload.send_type, 8);

        let me_only = DeleteMessageMeOnlyTask {
            thread_key: 5,
            message_id: "mid.1".into(),
        };
        assert_eq!(
            serde_json::to_string(&me_only).unwrap(),
            r#"{"thread_key":5,"message_id":"mid.1"}"#
        );
        assert_eq!(
            (me_only.label(), me_only.queue_name().as_str()),
            ("155", "155")
        );
        let no_thread = DeleteMessageMeOnlyTask {
            thread_key: 0,
            message_id: "mid.1".into(),
        };
        // `omitempty` in messagix.
        assert_eq!(
            serde_json::to_string(&no_thread).unwrap(),
            r#"{"message_id":"mid.1"}"#
        );

        let block = SetUserBlockStatusTask {
            blockee_id: 7,
            request_id: "r".into(),
            is_messenger_note_block: false,
            user_block_action: 1,
        };
        assert_eq!(
            serde_json::to_string(&block).unwrap(),
            r#"{"blockee_id":7,"request_id":"r","is_messenger_note_block":false,"user_block_action":1}"#
        );
        assert_eq!(
            (block.label(), block.queue_name().as_str()),
            ("334", "native_sync_block")
        );

        let poll = CreatePollTask {
            question_text: "Lunch?".into(),
            thread_key: 5,
            options: vec!["Pho".into(), "Bun cha".into()],
            sync_group: 1,
        };
        assert_eq!(
            serde_json::to_string(&poll).unwrap(),
            r#"{"question_text":"Lunch?","thread_key":5,"options":["Pho","Bun cha"],"sync_group":1}"#
        );
        assert_eq!(
            (poll.label(), poll.queue_name().as_str()),
            ("163", "poll_creation")
        );

        let vote = UpdatePollTask {
            thread_key: 5,
            poll_id: 8,
            added_options: Vec::new(),
            selected_options: vec![2, 3],
            sync_group: 1,
        };
        assert_eq!(
            serde_json::to_string(&vote).unwrap(),
            r#"{"thread_key":5,"poll_id":8,"added_options":[],"selected_options":[2,3],"sync_group":1}"#
        );
        assert_eq!(
            (vote.label(), vote.queue_name().as_str()),
            ("164", "poll_update")
        );

        let query = PollPointQueryTask {
            thread_key: 5,
            poll_id: 8,
            sync_group: 1,
            is_cm_poll: 0,
        };
        assert_eq!(
            serde_json::to_string(&query).unwrap(),
            r#"{"thread_key":5,"poll_id":8,"sync_group":1,"is_cm_poll":0}"#
        );
        assert_eq!(
            (query.label(), query.queue_name().as_str()),
            ("170", "poll_point_query")
        );
    }

    #[test]
    fn issued_tasks_go_back_as_they_came() {
        let raw = r#"{"thread_fbid":12,"force_upsert":0}"#;
        let t = IssuedTask::new("209".into(), "12".into(), raw).unwrap();
        assert_eq!(serde_json::to_string(&t).unwrap(), raw);
        assert_eq!((t.label(), t.queue_name().as_str()), ("209", "12"));
        assert!(IssuedTask::new("1".into(), "q".into(), "not json").is_none());
    }
}
