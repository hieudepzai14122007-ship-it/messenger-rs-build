//! Turns Lightspeed tables into the UI's chats and messages, and keeps the little
//! state needed for that (contact names, thread rows, recent messages).

use std::collections::{HashMap, HashSet};

use crate::model::{
    AttachmentKind, AttachmentSummary, ChatMessage, Mention, Person, Poll, PollVote, Presence,
    ReadReceipt, ReplyTo, ThreadKey, ThreadSummary, UiEvent,
};
use crate::proto::table::{LsTable, PollData, PollEventType, ThreadType, WrappedMessage};

use super::polls;

/// Messages kept per thread (older ones are dropped from memory, not from the UI).
const MAX_MESSAGES_PER_THREAD: usize = 3000;

/// Thread types that are end-to-end encrypted (not readable until stage 3).
fn is_encrypted_type(t: i64) -> bool {
    matches!(t, 7 | 8 | 13 | 15 | 16)
}

/// Encrypted chats over the WhatsApp protocol (the ones this app reads).
fn is_whatsapp_type(t: i64) -> bool {
    matches!(t, 15 | 16)
}

/// `ONE_TO_ONE`, and `ENCRYPTED_OVER_WA_ONE_TO_ONE`, which it can become.
const ONE_TO_ONE: i64 = 1;
const ENCRYPTED_ONE_TO_ONE: i64 = 15;

/// One-to-one thread types (everything else is shown as a group).
fn is_one_to_one_type(t: i64) -> bool {
    matches!(t, 1 | 7 | 10 | 13 | 15 | 201)
}

/// Messenger attachment type numbers.
fn attachment_kind(t: i64) -> AttachmentKind {
    match t {
        1 | 10 | 15 => AttachmentKind::Sticker,
        2 | 3 | 8 => AttachmentKind::Image,
        4 | 9 => AttachmentKind::Video,
        5 | 12 => AttachmentKind::Audio,
        6 => AttachmentKind::File,
        7 => AttachmentKind::Link,
        _ => AttachmentKind::Other,
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Contact {
    name: String,
    first_name: String,
    picture: Option<String>,
}

/// The thread columns the chat list needs, from either kind of thread row.
struct ThreadInput<'a> {
    key: ThreadKey,
    thread_type: i64,
    /// Name given by the server (empty for 1:1 chats).
    own_name: &'a str,
    snippet: &'a str,
    last_activity_ms: i64,
    read_watermark_ms: i64,
    picture: &'a str,
    mute_expire_time_ms: i64,
    /// Messenger's folder: "inbox", "pending" (a message request), "spam", ...
    folder: &'a str,
    /// We blocked the other person (one-to-one chats): `None` when the row
    /// doesn't say, which keeps what we knew.
    blocked: Option<bool>,
}

/// The reason Messenger gives for "can't reply" when we blocked the other
/// person (mautrix-meta reads `LSChangeViewerStatus` this way).
const BLOCKED: &str = "blocked";
/// The folder of one-to-one chats with people we blocked (mautrix-meta
/// `folderBlocked`).
const FOLDER_BLOCKED: &str = "blocked";

/// Whether a thread row says we blocked the other person, as mautrix-meta
/// reads it: the "blocked" folder, else the person's contact row in the same
/// table (`blocks`), else nothing.
fn blocked_on_load(folder: &str, key: ThreadKey, blocks: &HashMap<i64, bool>) -> Option<bool> {
    if folder == FOLDER_BLOCKED {
        return Some(true);
    }
    blocks.get(&key).copied()
}

/// Messenger's folder of message requests (mautrix-meta `folderPending`).
const FOLDER_PENDING: &str = "pending";
/// Its folder of spam (`folderSpam`): such chats are not shown.
const FOLDER_SPAM: &str = "spam";
/// Its folder of one-to-one chats that moved to end-to-end encryption
/// (`folderE2EECutover`).
const FOLDER_E2EE_CUTOVER: &str = "e2ee_cutover";
/// Why we can't reply in a group we are no longer in.
const NOT_SUBSCRIBED: &str = "viewer_not_subscribed";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct ThreadRow {
    summary: ThreadSummary,
    /// Name given by the server (empty for 1:1 chats).
    own_name: String,
    read_watermark_ms: i64,
    /// Messenger thread type (needed by the typing indicator).
    thread_type: i64,
    /// The preview was taken from our messages, not given by the server.
    guessed_snippet: bool,
    /// Marked unread here (Messenger has no such mark): unread until read.
    #[serde(default)]
    marked_unread: bool,
    /// Read up to here without telling Messenger (0: never). Its own read
    /// position stays behind, so it must not make the chat unread again.
    #[serde(default)]
    read_here_ms: i64,
}

impl ThreadRow {
    fn refresh_unread(&mut self) {
        self.summary.read_watermark_ms = self.read_watermark_ms;
        self.summary.unread =
            self.marked_unread || self.summary.last_activity_ms > self.read_watermark_ms;
    }

    /// Read up to `ms` (here or on another device): a newer read also ends a
    /// mark as unread.
    fn read_to(&mut self, ms: i64) {
        if ms > self.read_watermark_ms {
            self.read_watermark_ms = ms;
            self.marked_unread = false;
        }
        self.refresh_unread();
    }
}

/// The message columns the UI needs, from any kind of message row.
struct MessageRow<'a> {
    thread_key: i64,
    message_id: &'a str,
    offline_threading_id: &'a str,
    sender_id: i64,
    text: &'a str,
    timestamp_ms: i64,
    is_unsent: bool,
    edit_count: i64,
    reply_source_id: &'a str,
    reply_message_text: &'a str,
    reply_snippet: &'a str,
    reply_to_user_id: i64,
    reply_attachment_type: i64,
    mention_ids: &'a str,
    mention_offsets: &'a str,
    mention_lengths: &'a str,
    mention_types: &'a str,
    /// From a history page (an upsert row).
    history: bool,
}

macro_rules! message_row_from {
    ($fn:ident, $ty:ty, $history:literal) => {
        fn $fn(m: &'a $ty) -> Self {
            Self {
                thread_key: m.thread_key,
                message_id: &m.message_id,
                offline_threading_id: &m.offline_threading_id,
                sender_id: m.sender_id,
                text: &m.text,
                timestamp_ms: m.timestamp_ms,
                is_unsent: m.is_unsent,
                edit_count: m.edit_count,
                reply_source_id: &m.reply_source_id,
                reply_message_text: &m.reply_message_text,
                reply_snippet: &m.reply_snippet,
                reply_to_user_id: m.reply_to_user_id,
                reply_attachment_type: i64::from(m.reply_attachment_type),
                mention_ids: &m.mention_ids,
                mention_offsets: &m.mention_offsets,
                mention_lengths: &m.mention_lengths,
                mention_types: &m.mention_types,
                history: $history,
            }
        }
    };
}

impl<'a> MessageRow<'a> {
    message_row_from!(from_upsert, crate::proto::table::LsUpsertMessage, true);
    message_row_from!(from_insert, crate::proto::table::LsInsertMessage, false);
    message_row_from!(
        from_delete_then_insert,
        crate::proto::table::LsDeleteThenInsertMessage,
        false
    );
}

/// What a quoted message without text shows.
fn reply_kind_label(attachment_type: i64) -> Option<&'static str> {
    (attachment_type > 0).then(|| kind_label(attachment_kind(attachment_type)))
}

/// An older-history page that was asked for.
struct OlderPage {
    /// Which request it is: the late end of an earlier one must not end it.
    request: u64,
    /// The time of the message it was asked before (none: an empty chat).
    before_ms: Option<i64>,
    /// Older messages received since.
    found: usize,
}

#[derive(Default)]
pub struct Mapper {
    me: i64,
    contacts: HashMap<i64, Contact>,
    threads: HashMap<ThreadKey, ThreadRow>,
    messages: HashMap<ThreadKey, HashMap<String, ChatMessage>>,
    /// Threads waiting for an older-history page.
    older_pending: HashMap<ThreadKey, OlderPage>,
    /// Numbers the older-history requests.
    older_requests: u64,
    /// The oldest message `trim` dropped from each chat (time, id): the UI
    /// still shows it, so paging back goes on from there.
    trimmed: HashMap<ThreadKey, (i64, String)>,
    has_more_before: HashMap<ThreadKey, bool>,
    /// Read positions of the other people in each chat: contact id -> watermark.
    /// Its keys are also the chat's members (without us).
    receipts: HashMap<ThreadKey, HashMap<i64, i64>>,
    /// The admins of each group, us included.
    admins: HashMap<ThreadKey, HashSet<i64>>,
    /// The nicknames people have in each chat, us included.
    nicknames: HashMap<ThreadKey, HashMap<i64, String>>,
    /// Messages of encrypted chats removed for us only, by id. Messenger has no
    /// such request for them in what is ported, so this computer remembers:
    /// the backup or a message sent again must not bring them back.
    removed: HashMap<ThreadKey, HashSet<String>>,
    /// People whose name was already asked for (asked once per session).
    asked_contacts: HashSet<i64>,
    /// "Hybrid" chats: an encrypted chat that the chat list also names by a
    /// Facebook thread key. Facebook key -> the chat's own key (the other
    /// person's id, or the group's), which encrypted messages use.
    hybrid: HashMap<ThreadKey, ThreadKey>,
    /// The encrypted thread type (15 or 16, or 0 when not said) of those chats:
    /// their Facebook rows may give another type.
    wa_types: HashMap<ThreadKey, i64>,
    /// Chats shown from the cache whose newest messages were not loaded yet
    /// this run: the ids of their cached messages.
    stale: HashMap<ThreadKey, HashSet<String>>,
    /// Stale chats whose newest page was asked for: the next messages for
    /// them replace the cached ones.
    refreshing: HashSet<ThreadKey>,
    /// Text typed in a chat and not sent yet.
    drafts: HashMap<ThreadKey, String>,
    /// Chats in Messenger's spam folder: not shown, and nothing of them
    /// (messages, receipts, typing) goes to the UI, so they never notify.
    spam: HashSet<ThreadKey>,
    /// Polls to ask Messenger for in full (chat, poll id), taken by the backend.
    poll_fetches: Vec<(ThreadKey, i64)>,
    /// Polls asked for in full, and when (MX `pollQueries`): only their
    /// snapshots are taken.
    poll_requests: HashMap<i64, i64>,
    /// Chats Messenger named without sending their row, taken by the backend.
    thread_fetches: Vec<ThreadKey>,
}

/// A chat list preview to put back: its text, and whether it was guessed
/// from our messages.
pub type Preview = (String, bool);

/// Chats kept in the cache, newest first.
const CACHED_THREADS: usize = 300;
/// Chats whose newest messages are kept in the cache, newest first.
const CACHED_CHATS_WITH_MESSAGES: usize = 60;
/// Newest messages kept per chat in the cache.
const CACHED_MESSAGES: usize = 40;
/// Bumped when the cache's layout changes: an older cache is ignored.
const CACHE_VERSION: u32 = 7;

/// What the app keeps between runs so it opens with the chat list (names,
/// pictures, previews) and the newest messages of recent chats, before
/// anything arrives from Messenger.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Snapshot {
    version: u32,
    me: i64,
    name: String,
    contacts: HashMap<i64, Contact>,
    threads: Vec<ThreadRow>,
    messages: HashMap<ThreadKey, Vec<ChatMessage>>,
    has_more_before: HashMap<ThreadKey, bool>,
    receipts: HashMap<ThreadKey, HashMap<i64, i64>>,
    hybrid: HashMap<ThreadKey, ThreadKey>,
    wa_types: HashMap<ThreadKey, i64>,
    drafts: HashMap<ThreadKey, String>,
    #[serde(default)]
    admins: HashMap<ThreadKey, HashSet<i64>>,
    #[serde(default)]
    nicknames: HashMap<ThreadKey, HashMap<i64, String>>,
    #[serde(default)]
    removed: HashMap<ThreadKey, HashSet<String>>,
}

impl Snapshot {
    pub fn me(&self) -> i64 {
        self.me
    }

    /// Our own name, shown in Settings.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn with_name(mut self, name: &str) -> Self {
        self.name = name.to_owned();
        self
    }
}

/// A pixel size from the server (0 when missing or nonsense).
fn dimension(v: i64) -> u32 {
    u32::try_from(v).ok().filter(|&v| v <= 20_000).unwrap_or(0)
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_string())
}

impl Mapper {
    pub fn new(me: i64) -> Self {
        Self {
            me,
            ..Default::default()
        }
    }

    pub fn me(&self) -> i64 {
        self.me
    }

    /// The cache to save: the newest chats, the newest messages of the most
    /// recent ones, and the names of everyone in them.
    pub fn snapshot(&self) -> Snapshot {
        let mut threads: Vec<&ThreadRow> = self.threads.values().collect();
        threads.sort_by_key(|t| std::cmp::Reverse(t.summary.last_activity_ms));
        threads.truncate(CACHED_THREADS);
        let mut messages = HashMap::new();
        let mut has_more_before = HashMap::new();
        for t in threads.iter().take(CACHED_CHATS_WITH_MESSAGES) {
            let key = t.summary.key;
            let mut kept = self.messages_of(key);
            if kept.is_empty() {
                continue;
            }
            let cut = kept.len().saturating_sub(CACHED_MESSAGES);
            kept.drain(..cut);
            has_more_before.insert(key, cut > 0 || self.has_more_before(key));
            messages.insert(key, kept);
        }
        let keys: HashSet<ThreadKey> = threads.iter().map(|t| t.summary.key).collect();
        Snapshot {
            version: CACHE_VERSION,
            me: self.me,
            name: String::new(),
            contacts: self.contacts.clone(),
            threads: threads.into_iter().cloned().collect(),
            messages,
            has_more_before,
            receipts: self
                .receipts
                .iter()
                .filter(|(k, _)| keys.contains(k))
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            hybrid: self
                .hybrid
                .iter()
                .filter(|(_, own)| keys.contains(own))
                .map(|(fb, own)| (*fb, *own))
                .collect(),
            wa_types: self
                .wa_types
                .iter()
                .filter(|(k, _)| keys.contains(k))
                .map(|(k, v)| (*k, *v))
                .collect(),
            drafts: self.drafts.clone(),
            admins: self
                .admins
                .iter()
                .filter(|(k, a)| keys.contains(k) && !a.is_empty())
                .map(|(k, a)| (*k, a.clone()))
                .collect(),
            nicknames: self
                .nicknames
                .iter()
                .filter(|(k, n)| keys.contains(k) && !n.is_empty())
                .map(|(k, n)| (*k, n.clone()))
                .collect(),
            removed: self.removed.clone(),
        }
    }

    /// The state a cache brings back (`None` if it is from another version),
    /// and the events that show it.
    pub fn from_snapshot(s: Snapshot) -> Option<(Self, Vec<UiEvent>)> {
        if s.version != CACHE_VERSION || s.me == 0 {
            return None;
        }
        let mut m = Mapper::new(s.me);
        m.contacts = s.contacts;
        m.receipts = s.receipts;
        m.admins = s.admins;
        m.nicknames = s.nicknames;
        m.removed = s.removed;
        m.hybrid = s.hybrid;
        m.wa_types = s.wa_types;
        m.has_more_before = s.has_more_before;
        m.drafts = s.drafts;
        for t in s.threads {
            m.threads.insert(t.summary.key, t);
        }
        for (thread, list) in s.messages {
            if !m.threads.contains_key(&thread) {
                continue;
            }
            // Encrypted chats are not paged from the server: what we have is all.
            if !m.threads[&thread].summary.encrypted {
                m.stale
                    .insert(thread, list.iter().map(|msg| msg.id.clone()).collect());
            }
            m.messages.insert(
                thread,
                list.into_iter().map(|msg| (msg.id.clone(), msg)).collect(),
            );
        }
        let mut summaries: Vec<ThreadSummary> =
            m.threads.values().map(|t| t.summary.clone()).collect();
        summaries.sort_by_key(|t| std::cmp::Reverse(t.last_activity_ms));
        let mut events = vec![UiEvent::ThreadsUpserted(summaries)];
        if !m.drafts.is_empty() {
            let mut drafts: Vec<(ThreadKey, String)> =
                m.drafts.iter().map(|(k, d)| (*k, d.clone())).collect();
            drafts.sort_unstable();
            events.push(UiEvent::Drafts(drafts));
        }
        let mut keys: Vec<ThreadKey> = m.messages.keys().copied().collect();
        keys.sort_unstable();
        for thread in keys {
            events.push(UiEvent::MessagesUpserted {
                thread,
                messages: m.messages_of(thread),
            });
        }
        // Of every chat, with cached messages or not: they are its member list
        // too, and only changes are sent later.
        let mut keys: Vec<ThreadKey> = m.receipts.keys().copied().collect();
        keys.sort_unstable();
        for thread in keys {
            let receipts = m.receipts_of(thread);
            if !receipts.is_empty() {
                events.push(UiEvent::ReadReceipts { thread, receipts });
            }
        }
        let mut keys: Vec<ThreadKey> = m.admins.keys().copied().collect();
        keys.sort_unstable();
        events.extend(keys.into_iter().map(|thread| m.admins_of(thread)));
        let mut keys: Vec<ThreadKey> = m.nicknames.keys().copied().collect();
        keys.sort_unstable();
        events.extend(keys.into_iter().map(|thread| m.nicknames_of(thread)));
        Some((m, events))
    }

    /// Connected again as `me`: keep what is shown, forget what was only
    /// for the last connection.
    pub fn reconnected(&mut self, me: i64) {
        if self.me != me {
            *self = Mapper::new(me);
            return;
        }
        self.older_pending.clear();
        self.asked_contacts.clear();
        self.refreshing.clear();
    }

    /// Whether opening this chat should load its newest messages: none are
    /// here yet, or only cached ones.
    pub fn needs_newest(&self, thread: ThreadKey) -> bool {
        !self.has_messages(thread) || self.stale.contains_key(&thread)
    }

    /// The newest messages of a cached chat were asked for.
    pub fn expect_newest(&mut self, thread: ThreadKey) {
        if self.stale.contains_key(&thread) {
            self.refreshing.insert(thread);
        }
    }

    /// The newest messages asked for did not come: the cached ones stay as
    /// they are until the chat is loaded again.
    pub fn newest_failed(&mut self, thread: ThreadKey) {
        self.refreshing.remove(&thread);
    }

    /// Cached messages of a refreshed chat that the newest page did not
    /// bring back (deleted, or older than the page with a gap between):
    /// drop them, so what is shown has no holes. Scrolling up loads the
    /// older ones again.
    fn settle_refreshed(&mut self, thread: ThreadKey, arrived: &HashSet<String>) -> Vec<UiEvent> {
        if !self.refreshing.remove(&thread) {
            // News for a chat that is still only cached: keep the cache, the
            // newest page is loaded when the chat is opened.
            return Vec::new();
        }
        let Some(cached) = self.stale.remove(&thread) else {
            return Vec::new();
        };
        let mut events = Vec::new();
        if let Some(msgs) = self.messages.get_mut(&thread) {
            for id in cached {
                if !arrived.contains(&id) && msgs.remove(&id).is_some() {
                    events.push(UiEvent::MessageRemoved { thread, id });
                }
            }
        }
        if !events.is_empty() {
            self.has_more_before.insert(thread, true);
            self.trimmed.remove(&thread);
        }
        events
    }

    /// Put back a message as it was before an optimistic change.
    pub fn restore(&mut self, msg: ChatMessage) -> ChatMessage {
        self.messages
            .entry(msg.thread)
            .or_default()
            .insert(msg.id.clone(), msg.clone());
        msg
    }

    pub fn contact_name(&self, id: i64) -> Option<&str> {
        self.contacts
            .get(&id)
            .map(|c| c.name.as_str())
            .filter(|n| !n.is_empty())
    }

    pub fn thread(&self, key: ThreadKey) -> Option<&ThreadSummary> {
        self.threads.get(&key).map(|t| &t.summary)
    }

    /// The encrypted chats of the chat list, the newest first.
    pub fn encrypted_threads(&self) -> Vec<ThreadKey> {
        let mut list: Vec<&ThreadSummary> = self
            .threads
            .values()
            .map(|r| &r.summary)
            .filter(|t| t.encrypted)
            .collect();
        list.sort_by_key(|t| (std::cmp::Reverse(t.last_activity_ms), t.key));
        list.into_iter().map(|t| t.key).collect()
    }

    /// Messenger's thread type and whether it is a group (for the typing indicator).
    pub fn thread_kind(&self, key: ThreadKey) -> Option<(i64, bool)> {
        self.threads
            .get(&key)
            .map(|t| (t.thread_type, t.summary.is_group))
    }

    pub fn message(&self, thread: ThreadKey, id: &str) -> Option<&ChatMessage> {
        self.messages.get(&thread)?.get(id)
    }

    /// Name shown for a person: "You" for us.
    fn person_name(&self, id: i64) -> String {
        if id == self.me {
            "You".to_string()
        } else {
            self.contact_name(id).unwrap_or_default().to_string()
        }
    }

    /// The quote shown above a reply to `id`, from the message we have.
    pub fn reply_preview(&self, thread: ThreadKey, id: &str) -> Option<ReplyTo> {
        let m = self.message(thread, id)?;
        Some(ReplyTo {
            message_id: id.to_string(),
            sender_id: m.sender_id,
            sender_name: self.person_name(m.sender_id),
            text: quote_text(m),
        })
    }

    /// Change a message we have and return (before, after), for an optimistic update.
    pub fn update_message(
        &mut self,
        thread: ThreadKey,
        id: &str,
        f: impl FnOnce(&mut ChatMessage),
    ) -> Option<(ChatMessage, ChatMessage)> {
        let m = self.messages.get_mut(&thread)?.get_mut(id)?;
        let before = m.clone();
        f(m);
        Some((before, m.clone()))
    }

    /// Our own reaction to a message, if any.
    pub fn my_reaction(&self, thread: ThreadKey, id: &str) -> Option<String> {
        self.message(thread, id)?
            .reactions
            .iter()
            .find(|r| r.actor_id == self.me)
            .map(|r| r.emoji.clone())
    }

    /// Set (or with an empty emoji, remove) our reaction; returns the updated message.
    pub fn set_my_reaction(
        &mut self,
        thread: ThreadKey,
        id: &str,
        emoji: &str,
    ) -> Option<ChatMessage> {
        let (me, name) = (self.me, self.person_name(self.me));
        self.update_message(thread, id, |m| set_reaction(m, me, name, emoji))
            .map(|(_, after)| after)
    }

    /// Oldest known message of a thread: (timestamp, id), the reference for paging back.
    /// (Placeholders, with time 0, are not messages yet.)
    pub fn oldest_message(&self, thread: ThreadKey) -> Option<(i64, String)> {
        self.messages
            .get(&thread)
            .into_iter()
            .flat_map(|m| m.values())
            .filter(|m| !m.pending && !m.failed && m.timestamp_ms > 0)
            .map(|m| (m.timestamp_ms, &m.id))
            .chain(self.trimmed.get(&thread).map(|(ts, id)| (*ts, id)))
            .min_by_key(|(ts, _)| *ts)
            .map(|(ts, id)| (ts, id.clone()))
    }

    pub fn has_messages(&self, thread: ThreadKey) -> bool {
        self.messages
            .get(&thread)
            .is_some_and(|m| m.values().any(|m| m.timestamp_ms > 0))
    }

    pub fn has_more_before(&self, thread: ThreadKey) -> bool {
        self.has_more_before.get(&thread).copied().unwrap_or(true)
    }

    /// Remember that the page before `oldest_message` was requested for this
    /// thread. Returns the request's number, for `older_done`.
    pub fn expect_older(&mut self, thread: ThreadKey) -> u64 {
        self.older_requests += 1;
        let page = OlderPage {
            request: self.older_requests,
            before_ms: self.oldest_message(thread).map(|(ts, _)| ts),
            found: 0,
        };
        self.older_pending.insert(thread, page);
        self.older_requests
    }

    /// Called when older-history request `request` failed or brought nothing.
    /// Nothing when it was answered, or another one was made since.
    pub fn older_done(&mut self, thread: ThreadKey, request: u64) -> Option<UiEvent> {
        if self.older_pending.get(&thread)?.request != request {
            return None;
        }
        self.older_pending.remove(&thread);
        Some(UiEvent::OlderLoaded {
            thread,
            has_more: self.has_more_before(thread),
        })
    }

    fn display_name(&self, key: ThreadKey, own_name: &str, one_to_one: bool) -> String {
        if !own_name.is_empty() {
            return own_name.to_string();
        }
        if one_to_one {
            return self.contact_name(key).unwrap_or_default().to_string();
        }
        self.members_name(key)
    }

    /// The short name of a person: their first name when we know it.
    fn short_name(&self, id: i64) -> Option<&str> {
        let c = self.contacts.get(&id)?;
        [c.first_name.as_str(), c.name.as_str()]
            .into_iter()
            .find(|n| !n.is_empty())
    }

    /// The other people of a chat we know of: its members, and the senders of
    /// the messages we have (encrypted groups have no member rows).
    fn members(&self, key: ThreadKey) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .receipts
            .get(&key)
            .into_iter()
            .flat_map(|r| r.keys().copied())
            .chain(
                self.messages
                    .get(&key)
                    .into_iter()
                    .flat_map(|m| m.values().map(|m| m.sender_id)),
            )
            .filter(|&id| id != self.me && id != 0)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// What Messenger shows for a group without a name: its members' names,
    /// "Anna, Ben and Chris" or "Anna, Ben and 3 others". Empty when no
    /// member's name is known yet.
    fn members_name(&self, key: ThreadKey) -> String {
        let mut names: Vec<&str> = self
            .members(key)
            .into_iter()
            .filter_map(|id| self.short_name(id))
            .collect();
        names.sort_unstable();
        match names.as_slice() {
            [] => String::new(),
            [a] => a.to_string(),
            [a, b] => format!("{a} and {b}"),
            [a, b, c] => format!("{a}, {b} and {c}"),
            [a, b, rest @ ..] => format!("{a}, {b} and {} others", rest.len()),
        }
    }

    /// Rename a group without its own name after its members; true if the name changed.
    fn name_group(&mut self, key: ThreadKey) -> bool {
        let name = self.members_name(key);
        match self.threads.get_mut(&key) {
            Some(row)
                if row.summary.is_group
                    && row.own_name.is_empty()
                    && !name.is_empty()
                    && row.summary.name != name =>
            {
                row.summary.name = name;
                true
            }
            _ => false,
        }
    }

    /// People shown in the chat list or as senders whose name we do not know
    /// and have not asked for yet; they are marked as asked.
    pub fn take_unknown_people(&mut self) -> Vec<i64> {
        let mut out: Vec<i64> = Vec::new();
        for (key, row) in &self.threads {
            let ids = if row.summary.is_group {
                self.members(*key)
            } else {
                vec![*key]
            };
            out.extend(ids.into_iter().filter(|id| {
                *id != self.me
                    && self.contact_name(*id).is_none()
                    && !self.asked_contacts.contains(id)
            }));
        }
        out.sort_unstable();
        out.dedup();
        self.asked_contacts.extend(out.iter().copied());
        out
    }

    /// Chats to load, under the keys Messenger gave (MX
    /// `VerifyThreadExistsEvent`); one can come again until its row arrives.
    pub fn take_thread_fetches(&mut self) -> Vec<ThreadKey> {
        std::mem::take(&mut self.thread_fetches)
    }

    /// Learn that the Facebook thread `fb` is the encrypted chat `own`; a row
    /// already shown under `fb` moves to `own`.
    fn add_hybrid(
        &mut self,
        fb: ThreadKey,
        own: ThreadKey,
        wa_type: i64,
        events: &mut Vec<UiEvent>,
        changed: &mut HashSet<ThreadKey>,
    ) {
        if fb == own || own == 0 || fb == 0 {
            return;
        }
        self.hybrid.insert(fb, own);
        let known = self.wa_types.entry(own).or_insert(0);
        if wa_type != 0 {
            *known = wa_type;
        }
        if let Some(mut row) = self.threads.remove(&fb) {
            events.push(UiEvent::ThreadRemoved(fb));
            changed.remove(&fb);
            if !self.threads.contains_key(&own) {
                row.thread_type = self.wa_type_of(own, row.thread_type);
                let one_to_one = is_one_to_one_type(row.thread_type);
                row.summary.key = own;
                row.summary.encrypted = true;
                row.summary.is_group = !one_to_one;
                row.summary.name = self.display_name(own, &row.own_name, one_to_one);
                if one_to_one && row.summary.picture_url.is_none() {
                    row.summary.picture_url =
                        self.contacts.get(&own).and_then(|c| c.picture.clone());
                }
                self.threads.insert(own, row);
            }
            changed.insert(own);
        }
        if let Some(msgs) = self.messages.remove(&fb) {
            let into = self.messages.entry(own).or_default();
            for (id, mut m) in msgs {
                m.thread = own;
                into.entry(id).or_insert(m);
            }
        }
        if let Some(ids) = self.removed.remove(&fb) {
            self.removed.entry(own).or_default().extend(ids);
        }
        if let Some(draft) = self.drafts.remove(&fb) {
            self.drafts.entry(own).or_insert(draft);
        }
    }

    /// The thread type to keep for `key` when a row gives `given`: an
    /// encrypted chat stays encrypted even when its Facebook row says otherwise.
    fn wa_type_of(&self, key: ThreadKey, given: i64) -> i64 {
        if is_whatsapp_type(given) {
            return given;
        }
        if let Some(row) = self.threads.get(&key)
            && is_whatsapp_type(row.thread_type)
        {
            return row.thread_type;
        }
        match self.wa_types.get(&key) {
            Some(&t) if t != 0 => t,
            Some(_) if is_one_to_one_type(given) => 15,
            Some(_) => 16,
            None => given,
        }
    }

    fn upsert_thread(&mut self, mut t: ThreadInput<'_>) {
        t.thread_type = self.wa_type_of(t.key, t.thread_type);
        let key = t.key;
        if t.folder == FOLDER_E2EE_CUTOVER {
            // The unencrypted past of a chat we know as encrypted, under the
            // same key: it must not take back the newer times and preview.
            if let Some(row) = self.threads.get_mut(&key)
                && is_whatsapp_type(row.thread_type)
                && row.summary.last_activity_ms > t.last_activity_ms
            {
                row.summary.blocked = t.blocked.unwrap_or(row.summary.blocked);
                return;
            }
            // MX `markPortalAsEncrypted`.
            if t.thread_type == ONE_TO_ONE {
                t.thread_type = ENCRYPTED_ONE_TO_ONE;
            }
        }
        let one_to_one = is_one_to_one_type(t.thread_type);
        let name = self.display_name(key, t.own_name, one_to_one);
        let picture = non_empty(t.picture).or_else(|| {
            if one_to_one {
                self.contacts.get(&key).and_then(|c| c.picture.clone())
            } else {
                None
            }
        });
        // Encrypted chats come with an empty preview: keep the one taken from
        // their messages.
        let old = self.threads.get(&key);
        let guessed = t.snippet.is_empty()
            && old.is_some_and(|r| {
                r.guessed_snippet || (r.summary.encrypted && !r.summary.snippet.is_empty())
            });
        let read_here_ms = old.map_or(0, |r| r.read_here_ms);
        let read_watermark_ms = t.read_watermark_ms.max(read_here_ms);
        // Read further on another device: that ends the mark.
        let marked_unread =
            old.is_some_and(|r| r.marked_unread && read_watermark_ms <= r.read_watermark_ms);
        let was_blocked = old.is_some_and(|r| r.summary.blocked);
        let snippet = match old {
            Some(r) if guessed => r.summary.snippet.clone(),
            _ => t.snippet.to_string(),
        };
        let summary = ThreadSummary {
            key,
            name,
            snippet,
            last_activity_ms: t.last_activity_ms,
            unread: marked_unread || t.last_activity_ms > read_watermark_ms,
            is_group: !one_to_one,
            encrypted: is_encrypted_type(t.thread_type),
            picture_url: picture,
            muted_until_ms: t.mute_expire_time_ms,
            request: t.folder == FOLDER_PENDING,
            read_watermark_ms,
            blocked: one_to_one && t.blocked.unwrap_or(was_blocked),
            real_name: None,
        };
        self.threads.insert(
            key,
            ThreadRow {
                summary,
                own_name: t.own_name.to_string(),
                read_watermark_ms,
                thread_type: t.thread_type,
                guessed_snippet: guessed,
                marked_unread,
                read_here_ms,
            },
        );
    }

    /// Process one table and return what the UI must update.
    pub fn apply(&mut self, t: &LsTable) -> Vec<UiEvent> {
        let mut events = Vec::new();
        let mut changed_threads: HashSet<ThreadKey> = HashSet::new();
        let mut touched: HashMap<ThreadKey, HashSet<String>> = HashMap::new();
        // Ids of the message rows in this table, per chat.
        let mut arrived: HashMap<ThreadKey, HashSet<String>> = HashMap::new();

        // 0. Hybrid chats: rows that name an encrypted chat by its Facebook key
        // are applied to the chat's own key (mautrix-meta `MapWhatsAppThreadKey`).
        for h in &t.ls_verify_hybrid_thread_exists {
            let ty = i64::from(h.thread_type);
            let ty = if is_whatsapp_type(ty) {
                ty
            } else if h.is_group_thread {
                16
            } else {
                0
            };
            self.add_hybrid(
                h.thread_key,
                h.thread_jid,
                ty,
                &mut events,
                &mut changed_threads,
            );
        }
        for m in &t.ls_update_thread_authority_and_mapping_with_otid_from_jid {
            self.add_hybrid(
                m.thread_key,
                m.thread_jid,
                0,
                &mut events,
                &mut changed_threads,
            );
        }
        // The keys as Messenger gave them.
        let verified_keys: Vec<ThreadKey> = t
            .ls_verify_thread_exists
            .iter()
            .map(|v| v.thread_key)
            .collect();
        // Deleting the Facebook side of an encrypted chat leaves the encrypted
        // one (MX `handleDeleteThread` does not look the key up).
        let deleted: Vec<ThreadKey> = t
            .ls_delete_thread
            .iter()
            .map(|d| d.thread_key)
            .filter(|k| !self.hybrid.contains_key(k))
            .collect();
        let mapped;
        let t = if self.hybrid.is_empty() {
            t
        } else {
            let mut copy = t.clone();
            copy.map_threads(|k| self.hybrid.get(&k).copied().unwrap_or(k));
            mapped = copy;
            &mapped
        };
        // Chats this table has news of: a delete of one of them is half of a
        // delete-then-insert (MX `activeThreads`).
        let active: HashSet<ThreadKey> = t
            .ls_verify_thread_exists
            .iter()
            .map(|r| r.thread_key)
            .chain(t.ls_update_or_insert_thread.iter().map(|r| r.thread_key))
            .chain(t.ls_insert_new_message_range.iter().map(|r| r.thread_key))
            .chain(t.ls_delete_then_insert_thread.iter().map(|r| r.thread_key))
            .chain(
                t.ls_update_thread_authority_and_mapping_with_otid_from_jid
                    .iter()
                    .map(|r| r.thread_jid),
            )
            .chain(
                t.ls_verify_hybrid_thread_exists
                    .iter()
                    .map(|r| r.thread_jid),
            )
            .collect();
        // Chats with a row here (MX `tk.Sync`).
        let with_row: HashSet<ThreadKey> = t
            .ls_delete_then_insert_thread
            .iter()
            .map(|r| r.thread_key)
            .chain(t.ls_update_or_insert_thread.iter().map(|r| r.thread_key))
            .collect();
        // Chats that go away with this table: groups we left, deleted chats.
        let mut gone: HashSet<ThreadKey> = HashSet::new();
        let mut changed_receipts: HashSet<ThreadKey> = HashSet::new();
        let mut changed_admins: HashSet<ThreadKey> = HashSet::new();
        let mut changed_nicknames: HashSet<ThreadKey> = HashSet::new();

        // 1. Contacts first: threads and messages below use their names.
        let mut new_contacts = Vec::new();
        // Whom we blocked, as the contact rows say (mautrix-meta: the
        // verify rows, read last, win).
        let mut blocks: HashMap<i64, bool> = HashMap::new();
        for c in &t.ls_delete_then_insert_contact {
            blocks.insert(c.id, c.blocked_by_viewer_status != 0);
        }
        for c in &t.ls_verify_contact_row_exists {
            blocks.insert(
                c.contact_id,
                c.is_blocked || c.blocked_by_viewer_status != 0,
            );
        }
        let names_before: HashMap<i64, String> = t
            .ls_verify_contact_row_exists
            .iter()
            .map(|c| c.contact_id)
            .chain(t.ls_delete_then_insert_contact.iter().map(|c| c.id))
            .filter_map(|id| Some((id, self.contact_name(id)?.to_string())))
            .collect();
        for c in &t.ls_verify_contact_row_exists {
            self.contacts.insert(
                c.contact_id,
                Contact {
                    name: c.name.clone(),
                    first_name: c.first_name.clone(),
                    picture: non_empty(&c.profile_picture_url),
                },
            );
            new_contacts.push(c.contact_id);
        }
        for c in &t.ls_delete_then_insert_contact {
            self.contacts.insert(
                c.id,
                Contact {
                    name: c.name.clone(),
                    first_name: c.first_name.clone(),
                    picture: non_empty(&c.profile_picture_url),
                },
            );
            new_contacts.push(c.id);
        }
        // Only a name, for members of a chat: never replaces a full contact row.
        for c in &t.ls_verify_contact_participant_exist {
            if c.name.is_empty() || self.contact_name(c.contact_id).is_some() {
                continue;
            }
            let contact = self.contacts.entry(c.contact_id).or_default();
            contact.name = c.name.clone();
            new_contacts.push(c.contact_id);
        }
        // The member lists they are in show the new names.
        let renamed: HashSet<i64> = new_contacts
            .iter()
            .copied()
            .filter(|id| self.contact_name(*id) != names_before.get(id).map(String::as_str))
            .collect();
        if !renamed.is_empty() {
            changed_receipts.extend(
                self.receipts
                    .iter()
                    .filter(|(_, seen)| seen.keys().any(|id| renamed.contains(id)))
                    .map(|(k, _)| *k),
            );
        }
        // Messages shown without their sender's name get it.
        let named: HashSet<i64> = new_contacts
            .iter()
            .copied()
            .filter(|id| self.contact_name(*id).is_some())
            .collect();
        if !named.is_empty() {
            for (thread, msgs) in &mut self.messages {
                for m in msgs.values_mut() {
                    if m.sender_name.is_empty() && named.contains(&m.sender_id) {
                        let c = &self.contacts[&m.sender_id];
                        m.sender_name = c.name.clone();
                        touched.entry(*thread).or_default().insert(m.id.clone());
                    }
                }
            }
        }
        for id in new_contacts {
            if let Some(row) = self.threads.get_mut(&id)
                && row.own_name.is_empty()
                && !row.summary.is_group
            {
                let c = &self.contacts[&id];
                if c.name.is_empty() {
                    continue;
                }
                row.summary.name = c.name.clone();
                if row.summary.picture_url.is_none() {
                    row.summary.picture_url = c.picture.clone();
                }
                changed_threads.insert(id);
            }
        }

        // 2. Threads.
        for th in &t.ls_delete_then_insert_thread {
            // Spam is not shown (as mautrix-meta does not bridge it).
            if th.folder_name == FOLDER_SPAM {
                events.extend(self.move_to_spam(th.thread_key));
                continue;
            }
            if th.thread_type == ThreadType::GROUP_THREAD
                && th.cannot_reply_reason == NOT_SUBSCRIBED
            {
                gone.insert(th.thread_key);
                continue;
            }
            self.leave_spam(th.thread_key, &mut touched);
            self.upsert_thread(ThreadInput {
                key: th.thread_key,
                thread_type: i64::from(th.thread_type),
                own_name: &th.thread_name,
                snippet: &th.snippet,
                last_activity_ms: th.last_activity_timestamp_ms,
                read_watermark_ms: th.last_read_watermark_timestamp_ms,
                picture: &th.thread_picture_url,
                mute_expire_time_ms: th.mute_expire_time_ms,
                folder: &th.folder_name,
                blocked: blocked_on_load(&th.folder_name, th.thread_key, &blocks),
            });
            changed_threads.insert(th.thread_key);
        }
        for th in &t.ls_update_or_insert_thread {
            // Spam is not shown (as mautrix-meta does not bridge it).
            if th.folder_name == FOLDER_SPAM {
                events.extend(self.move_to_spam(th.thread_key));
                continue;
            }
            if th.thread_type == ThreadType::GROUP_THREAD
                && th.cannot_reply_reason == NOT_SUBSCRIBED
            {
                gone.insert(th.thread_key);
                continue;
            }
            self.leave_spam(th.thread_key, &mut touched);
            self.upsert_thread(ThreadInput {
                key: th.thread_key,
                thread_type: i64::from(th.thread_type),
                own_name: &th.thread_name,
                snippet: &th.snippet,
                last_activity_ms: th.last_activity_timestamp_ms,
                read_watermark_ms: th.last_read_watermark_timestamp_ms,
                picture: &th.thread_picture_url,
                mute_expire_time_ms: th.mute_expire_time_ms,
                folder: &th.folder_name,
                blocked: blocked_on_load(&th.folder_name, th.thread_key, &blocks),
            });
            changed_threads.insert(th.thread_key);
        }
        self.verify_threads(
            t,
            &verified_keys,
            &with_row,
            &blocks,
            &mut changed_threads,
            &mut touched,
        );
        // MX `handleMoveThreadToE2EE`: it is encrypted from now on, and so is
        // what we send to it.
        for m in &t.ls_move_thread_to_e2ee_cutover_folder {
            if let Some(row) = self.threads.get_mut(&m.thread_key)
                && row.thread_type == ONE_TO_ONE
            {
                row.thread_type = ENCRYPTED_ONE_TO_ONE;
                row.summary.encrypted = true;
                changed_threads.insert(m.thread_key);
            }
        }
        // Message requests accepted (or made) on another device.
        for r in &t.ls_delete_message_request {
            if !with_row.contains(&r.thread_key) && self.set_request(r.thread_key, false).is_some()
            {
                changed_threads.insert(r.thread_key);
            }
        }
        for r in &t.ls_delete_then_insert_message_request {
            // Status 1: in the message requests folder.
            let request = r.message_request_status == 1;
            if self.set_request(r.thread_key, request).is_some() {
                changed_threads.insert(r.thread_key);
            }
        }
        for s in &t.ls_update_thread_snippet {
            if let Some(row) = self.threads.get_mut(&s.thread_key) {
                // Messenger has no preview of encrypted chats: keep ours.
                if s.snippet.is_empty() && row.summary.encrypted {
                    continue;
                }
                row.summary.snippet = s.snippet.clone();
                row.guessed_snippet = false;
                changed_threads.insert(s.thread_key);
            }
        }
        // Blocked or unblocked (mautrix-meta: "blocked" or "", other reasons
        // say nothing about blocking).
        for v in &t.ls_change_viewer_status {
            let blocked = match v.cannot_reply_reason.as_str() {
                BLOCKED => true,
                "" => false,
                _ => continue,
            };
            if let Some(row) = self.threads.get_mut(&v.thread_key)
                && !row.summary.is_group
            {
                row.summary.blocked = blocked;
                changed_threads.insert(v.thread_key);
            }
        }
        if let Some(e) = presence_event(t) {
            events.push(e);
        }
        for m in &t.ls_update_thread_mute_setting {
            if let Some(row) = self.threads.get_mut(&m.thread_key) {
                row.summary.muted_until_ms = m.mute_expire_time_ms;
                changed_threads.insert(m.thread_key);
            }
        }
        for n in &t.ls_sync_update_thread_name {
            if let Some(row) = self.threads.get_mut(&n.thread_key) {
                row.own_name = n.thread_name.clone();
                if !n.thread_name.is_empty() {
                    row.summary.name = n.thread_name.clone();
                }
                changed_threads.insert(n.thread_key);
            }
        }
        for p in &t.ls_set_thread_image_url {
            if let Some(row) = self.threads.get_mut(&p.thread_key)
                && row.summary.is_group
            {
                row.summary.picture_url = non_empty(&p.image_url);
                changed_threads.insert(p.thread_key);
            }
        }
        let reads = t
            .ls_mark_thread_read
            .iter()
            .map(|r| (r.thread_key, r.last_read_watermark_timestamp_ms))
            .chain(
                t.ls_mark_thread_read_v2
                    .iter()
                    .map(|r| (r.thread_key, r.last_read_watermark_timestamp_ms)),
            );
        for (thread, ms) in reads {
            if let Some(row) = self.threads.get_mut(&thread) {
                row.read_to(ms);
                changed_threads.insert(thread);
            }
        }
        for r in &t.ls_update_read_receipt {
            if r.contact_id != self.me {
                let seen = self.receipts.entry(r.thread_key).or_default();
                let w = seen.entry(r.contact_id).or_default();
                if r.read_watermark_timestamp_ms > *w {
                    *w = r.read_watermark_timestamp_ms;
                    changed_receipts.insert(r.thread_key);
                }
            } else if let Some(row) = self.threads.get_mut(&r.thread_key) {
                // Our own read receipt from another device.
                row.read_to(r.read_watermark_timestamp_ms);
                changed_threads.insert(r.thread_key);
            }
        }
        for p in &t.ls_add_participant_id_to_group_thread {
            if self.set_admin(p.thread_key, p.contact_id, p.is_admin) {
                changed_admins.insert(p.thread_key);
            }
            if self.set_nickname(p.thread_key, p.contact_id, &p.nickname) {
                changed_nicknames.insert(p.thread_key);
            }
            if p.contact_id == self.me {
                continue;
            }
            let seen = self.receipts.entry(p.thread_key).or_default();
            let before = seen.get(&p.contact_id).copied();
            let after = before.unwrap_or(0).max(p.read_watermark_timestamp_ms);
            if before != Some(after) {
                seen.insert(p.contact_id, after);
                changed_receipts.insert(p.thread_key);
            }
        }
        for p in &t.ls_overwrite_all_thread_participants_admin_status {
            let everyone: Vec<i64> = self
                .receipts
                .get(&p.thread_key)
                .into_iter()
                .flat_map(|people| people.keys().copied())
                .chain([self.me])
                .collect();
            for user in everyone {
                if self.set_admin(p.thread_key, user, p.is_admin) {
                    changed_admins.insert(p.thread_key);
                }
            }
        }
        for p in &t.ls_update_thread_participant_admin_status {
            if self.set_admin(p.thread_key, p.contact_id, p.is_admin) {
                changed_admins.insert(p.thread_key);
            }
        }
        for p in &t.ls_remove_participant_from_thread {
            if self.set_admin(p.thread_key, p.participant_id, false) {
                changed_admins.insert(p.thread_key);
            }
            // We left, or were removed (MX `handleSelfLeaveThread`).
            if p.participant_id == self.me {
                if !active.contains(&p.thread_key) {
                    gone.insert(p.thread_key);
                }
                continue;
            }
            if let Some(seen) = self.receipts.get_mut(&p.thread_key)
                && seen.remove(&p.participant_id).is_some()
            {
                changed_receipts.insert(p.thread_key);
            }
        }

        // 3. Messages (upsertMessage and insertMessage rows have the same columns).
        // (deleteThenInsertMessage is how an unsend arrives.)
        let rows = t
            .ls_upsert_message
            .iter()
            .map(MessageRow::from_upsert)
            .chain(t.ls_insert_message.iter().map(MessageRow::from_insert))
            .chain(
                t.ls_delete_then_insert_message
                    .iter()
                    .map(MessageRow::from_delete_then_insert),
            )
            .collect::<Vec<_>>();
        // Messages whose attachments come with this table, each with its id.
        let with_attachments: HashSet<&str> = t
            .ls_insert_blob_attachment
            .iter()
            .map(|a| (&a.message_id, &a.attachment_fbid))
            .chain(
                t.ls_insert_xma_attachment
                    .iter()
                    .map(|a| (&a.message_id, &a.attachment_fbid)),
            )
            .chain(
                t.ls_insert_sticker_attachment
                    .iter()
                    .map(|a| (&a.message_id, &a.attachment_fbid)),
            )
            .filter(|(_, id)| !id.is_empty())
            .map(|(message, _)| message.as_str())
            .collect();
        // Messenger's own previews in this table, and the time they hold up to.
        let mut previews: HashMap<ThreadKey, i64> = HashMap::new();
        for (key, snippet, at) in t
            .ls_delete_then_insert_thread
            .iter()
            .map(|r| (r.thread_key, &r.snippet, r.last_activity_timestamp_ms))
            .chain(
                t.ls_update_or_insert_thread
                    .iter()
                    .map(|r| (r.thread_key, &r.snippet, r.last_activity_timestamp_ms)),
            )
            .chain(
                t.ls_update_thread_snippet
                    .iter()
                    .map(|r| (r.thread_key, &r.snippet, i64::MAX)),
            )
        {
            if !snippet.is_empty() {
                let until = previews.entry(key).or_insert(at);
                *until = at.max(*until);
            }
        }
        // The message each preview is to be made of, once its attachments are
        // there (step 4).
        let mut newest: HashMap<ThreadKey, &str> = HashMap::new();
        for m in &rows {
            let outgoing = m.sender_id == self.me;
            let reply_to = (!m.reply_source_id.is_empty()).then(|| {
                let cached = self.reply_preview(m.thread_key, m.reply_source_id);
                let text = [m.reply_message_text, m.reply_snippet]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| cached.as_ref().map(|c| c.text.clone()))
                    .or_else(|| reply_kind_label(m.reply_attachment_type).map(Into::into))
                    .unwrap_or_else(|| "Message".to_string());
                let sender_id = match m.reply_to_user_id {
                    0 => cached.as_ref().map_or(0, |c| c.sender_id),
                    id => id,
                };
                ReplyTo {
                    message_id: m.reply_source_id.to_string(),
                    sender_id,
                    sender_name: if sender_id == 0 {
                        String::new()
                    } else {
                        self.person_name(sender_id)
                    },
                    text,
                }
            });
            let msg = ChatMessage {
                id: m.message_id.to_string(),
                otid: non_empty(m.offline_threading_id),
                thread: m.thread_key,
                sender_id: m.sender_id,
                sender_name: self.person_name(m.sender_id),
                text: if m.is_unsent {
                    String::new()
                } else {
                    m.text.to_string()
                },
                timestamp_ms: m.timestamp_ms,
                outgoing,
                reply_to: reply_to.filter(|_| !m.is_unsent),
                edited: m.edit_count > 0 && !m.is_unsent,
                unsent: m.is_unsent,
                mentions: if m.is_unsent {
                    Vec::new()
                } else {
                    crate::mentions::parse(
                        m.text,
                        m.mention_ids,
                        m.mention_offsets,
                        m.mention_lengths,
                        m.mention_types,
                        m.thread_key,
                    )
                },
                ..Default::default()
            };
            let thread_msgs = self.messages.entry(m.thread_key).or_default();
            // Keep attachments and reactions that arrived earlier for the same message.
            let mut msg = msg;
            if let Some(old) = thread_msgs.get(&msg.id) {
                if !msg.unsent {
                    msg.attachments = old.attachments.clone();
                    // Cached without ids by an older version: the ones in this
                    // table are the same.
                    if with_attachments.contains(m.message_id) {
                        msg.attachments.retain(|a| !a.id.is_empty());
                    }
                }
                // A history page brings all the reactions a message has (step
                // 5): others were taken back since.
                if !m.history {
                    msg.reactions = old.reactions.clone();
                }
                msg.poll = old.poll.clone();
            }
            thread_msgs.insert(msg.id.clone(), msg);
            touched
                .entry(m.thread_key)
                .or_default()
                .insert(m.message_id.to_string());
            arrived
                .entry(m.thread_key)
                .or_default()
                .insert(m.message_id.to_string());
            if let Some(page) = self.older_pending.get_mut(&m.thread_key)
                && page.before_ms.is_none_or(|before| m.timestamp_ms < before)
            {
                page.found += 1;
            }
            // Keep the chat list fresh even when the server sends no thread row.
            if let Some(row) = self.threads.get_mut(&m.thread_key)
                && m.timestamp_ms >= row.summary.last_activity_ms
            {
                // Messenger's own preview of this very message says more.
                let known = m.timestamp_ms == row.summary.last_activity_ms
                    && !m.is_unsent
                    && !row.summary.snippet.is_empty();
                let given = previews
                    .get(&m.thread_key)
                    .is_some_and(|until| m.timestamp_ms <= *until);
                if !known && !given {
                    newest.insert(m.thread_key, m.message_id);
                }
                row.summary.last_activity_ms = m.timestamp_ms;
                if outgoing {
                    row.read_to(m.timestamp_ms);
                }
                row.refresh_unread();
                changed_threads.insert(m.thread_key);
            }
        }

        // 4. Attachments (linked to messages by id).
        let mut attach = |thread: ThreadKey, message_id: &str, a: AttachmentSummary| {
            let thread_msgs = self.messages.entry(thread).or_default();
            let msg = thread_msgs
                .entry(message_id.to_string())
                .or_insert_with(|| placeholder(thread, message_id));
            if msg.unsent {
                return;
            }
            // Its links are signed anew each time it is loaded: the id says
            // which one it is.
            let known = msg
                .attachments
                .iter()
                .position(|b| *b == a || (!a.id.is_empty() && b.id == a.id && b.kind == a.kind));
            match known {
                Some(i) => msg.attachments[i] = a,
                None => msg.attachments.push(a),
            }
            touched
                .entry(thread)
                .or_default()
                .insert(message_id.to_string());
        };
        for a in &t.ls_insert_blob_attachment {
            let kind = attachment_kind(i64::from(a.attachment_type));
            let url = non_empty(&a.playable_url).or_else(|| non_empty(&a.preview_url));
            let title = if a.filename.is_empty() {
                kind_label(kind).to_string()
            } else {
                a.filename.clone()
            };
            let preview_url = match kind {
                AttachmentKind::Image | AttachmentKind::Video | AttachmentKind::Sticker => {
                    non_empty(&a.preview_url)
                        .or_else(|| non_empty(&a.preview_url_large))
                        .or_else(|| {
                            (kind != AttachmentKind::Video)
                                .then(|| non_empty(&a.playable_url))
                                .flatten()
                        })
                }
                _ => None,
            };
            attach(
                a.thread_key,
                &a.message_id,
                AttachmentSummary {
                    id: a.attachment_fbid.clone(),
                    preview_url,
                    width: dimension(a.preview_width),
                    height: dimension(a.preview_height),
                    duration_ms: a.playable_duration_ms.max(0),
                    ..AttachmentSummary::new(kind, title, url)
                },
            );
        }
        for a in &t.ls_insert_xma_attachment {
            // A poll's card: the poll is shown instead (step 4b).
            if t.ls_insert_attachment_cta
                .iter()
                .any(|c| c.attachment_fbid == a.attachment_fbid && c.type_.starts_with("xma_poll_"))
            {
                continue;
            }
            let title = [&a.title_text, &a.subtitle_text, &a.filename]
                .into_iter()
                .find(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| "Shared content".to_string());
            let url = non_empty(&a.action_url)
                .or_else(|| non_empty(&a.playable_url))
                .or_else(|| non_empty(&a.preview_url));
            // The card under the message: what Messenger says about the link, and
            // the picture it made for it (on Meta's servers: no website is asked).
            let description = [&a.description_text, &a.subtitle_text]
                .into_iter()
                .find(|s| !s.is_empty() && **s != title)
                .cloned()
                .unwrap_or_default();
            let preview = non_empty(&a.preview_url)
                .filter(|_| !a.preview_url_mime_type.starts_with("video/"));
            attach(
                a.thread_key,
                &a.message_id,
                AttachmentSummary {
                    id: a.attachment_fbid.clone(),
                    preview_url: preview,
                    width: dimension(a.preview_width),
                    height: dimension(a.preview_height),
                    description,
                    source: a.source_text.clone(),
                    ..AttachmentSummary::new(AttachmentKind::Link, title, url)
                },
            );
        }
        for a in &t.ls_insert_sticker_attachment {
            let title = if a.accessibility_summary_text.is_empty() {
                "Sticker".to_string()
            } else {
                a.accessibility_summary_text.clone()
            };
            let preview = non_empty(&a.preview_url)
                .or_else(|| non_empty(&a.image_url))
                .or_else(|| non_empty(&a.playable_url));
            attach(
                a.thread_key,
                &a.message_id,
                AttachmentSummary {
                    id: a.attachment_fbid.clone(),
                    preview_url: preview.clone(),
                    width: dimension(a.preview_width),
                    height: dimension(a.preview_height),
                    ..AttachmentSummary::new(AttachmentKind::Sticker, title, preview)
                },
            );
        }

        for (thread, id) in newest {
            if let Some(msg) = self.messages.get(&thread).and_then(|m| m.get(id))
                && let Some(row) = self.threads.get_mut(&thread)
            {
                row.summary.snippet = snippet_of(msg);
            }
        }

        // 4b. Polls: started, given options, voted in, or loaded in full.
        let poll_news = if polls::has_poll_rows(t) {
            polls::poll_messages(t)
        } else {
            Vec::new()
        };
        for w in &poll_news {
            if let Some(id) = self.apply_poll(w) {
                touched.entry(w.thread_key).or_default().insert(id);
            }
        }
        for snap in t.wrap_poll_data() {
            if let Some((thread, id)) = self.apply_poll_snapshot(&snap) {
                touched.entry(thread).or_default().insert(id);
            }
        }

        // 5. Reactions and edits.
        for r in &t.ls_upsert_reaction {
            let name = self.person_name(r.actor_id);
            let msg = self
                .messages
                .entry(r.thread_key)
                .or_default()
                .entry(r.message_id.clone())
                .or_insert_with(|| placeholder(r.thread_key, &r.message_id));
            set_reaction(msg, r.actor_id, name, &r.reaction);
            touched
                .entry(r.thread_key)
                .or_default()
                .insert(r.message_id.clone());
        }
        for r in &t.ls_delete_reaction {
            if let Some(msg) = self
                .messages
                .get_mut(&r.thread_key)
                .and_then(|m| m.get_mut(&r.message_id))
            {
                set_reaction(msg, r.actor_id, String::new(), "");
                touched
                    .entry(r.thread_key)
                    .or_default()
                    .insert(r.message_id.clone());
            }
        }
        for e in &t.ls_edit_message {
            // The row names no thread: find the message.
            let found = self
                .messages
                .iter_mut()
                .find_map(|(k, msgs)| msgs.get_mut(&e.message_id).map(|m| (*k, m)));
            if let Some((thread, msg)) = found
                && !msg.unsent
            {
                // The edit row has no mentions: keep those still in the text.
                msg.mentions = crate::mentions::carry_over(&msg.text, &e.text, &msg.mentions);
                msg.text = e.text.clone();
                msg.edited = e.edit_count > 0;
                touched
                    .entry(thread)
                    .or_default()
                    .insert(e.message_id.clone());
            }
        }
        for ty in &t.ls_update_typing_indicator {
            if ty.sender_id != self.me {
                events.push(UiEvent::Typing {
                    thread: ty.thread_key,
                    user_id: ty.sender_id,
                    name: self.person_name(ty.sender_id),
                    typing: ty.is_typing,
                });
            }
        }

        // 6. Deletions.
        for d in &t.ls_delete_message {
            if let Some(msgs) = self.messages.get_mut(&d.thread_key) {
                msgs.remove(&d.message_id);
            }
            if let Some(ids) = touched.get_mut(&d.thread_key) {
                ids.remove(&d.message_id);
            }
            events.push(UiEvent::MessageRemoved {
                thread: d.thread_key,
                id: d.message_id.clone(),
            });
        }
        // (The web client deletes a chat with `ls_delete_partial_thread`.)
        gone.extend(
            deleted
                .into_iter()
                .chain(t.ls_delete_partial_thread.iter().map(|d| d.thread_key))
                .filter(|k| !active.contains(k)),
        );
        for thread in &gone {
            events.extend(self.remove_thread(*thread));
            changed_threads.remove(thread);
            changed_receipts.remove(thread);
            touched.remove(thread);
            arrived.remove(thread);
        }

        // 7. History paging.
        let mut older_done = Vec::new();
        for r in &t.ls_insert_new_message_range {
            self.has_more_before.insert(r.thread_key, r.has_more_before);
            // The page we asked for, unless it is of newer messages (as MX
            // `handleUpsertMessages` compares them).
            let ours = self.older_pending.get(&r.thread_key).is_some_and(|p| {
                p.before_ms
                    .is_none_or(|before| r.max_timestamp_ms_template <= before)
            });
            if ours {
                self.older_pending.remove(&r.thread_key);
                older_done.push((r.thread_key, r.has_more_before));
            }
        }
        for r in &t.ls_update_existing_message_range {
            // About another place in the chat than the one we asked for.
            if self
                .older_pending
                .get(&r.thread_key)
                .is_some_and(|p| p.before_ms.is_some_and(|before| before != r.timestamp_ms))
            {
                continue;
            }
            if let Some(page) = self.older_pending.remove(&r.thread_key) {
                let has_more = page.found > 0 && !(r.unknown_bool2 && !r.unknown_bool3);
                self.has_more_before.insert(r.thread_key, has_more);
                older_done.push((r.thread_key, has_more));
            }
        }

        // Refreshed cached chats: drop what the newest page did not confirm.
        for (thread, ids) in &arrived {
            events.extend(self.settle_refreshed(*thread, ids));
        }

        // Groups without a name are named after their members, who may have
        // changed (or been named) by anything above.
        let unnamed: Vec<ThreadKey> = self
            .threads
            .iter()
            .filter(|(_, r)| r.summary.is_group && r.own_name.is_empty())
            .map(|(k, _)| *k)
            .collect();
        for key in unnamed {
            if self.name_group(key) {
                changed_threads.insert(key);
            }
        }

        // Emit: threads, then messages, then paging results.
        if !changed_threads.is_empty() {
            let mut list: Vec<ThreadSummary> = changed_threads
                .iter()
                .filter_map(|k| self.threads.get(k))
                .map(|r| r.summary.clone())
                .collect();
            list.sort_by_key(|t| std::cmp::Reverse(t.last_activity_ms));
            events.insert(0, UiEvent::ThreadsUpserted(list));
        }
        for (thread, ids) in touched {
            let Some(msgs) = self.messages.get(&thread) else {
                continue;
            };
            let mut out: Vec<ChatMessage> = ids
                .iter()
                .filter_map(|id| msgs.get(id))
                .filter(|m| m.timestamp_ms > 0)
                .cloned()
                .collect();
            if out.is_empty() {
                continue;
            }
            out.sort_by_key(|m| m.timestamp_ms);
            events.push(UiEvent::MessagesUpserted {
                thread,
                messages: out,
            });
        }
        for (thread, has_more) in older_done {
            events.push(UiEvent::OlderLoaded { thread, has_more });
        }
        for thread in changed_receipts {
            events.push(UiEvent::ReadReceipts {
                thread,
                receipts: self.receipts_of(thread),
            });
        }
        // Not of a group that is gone (we left it).
        changed_admins.retain(|key| self.threads.contains_key(key));
        for thread in changed_admins {
            events.push(self.admins_of(thread));
        }
        changed_nicknames.retain(|key| self.threads.contains_key(key));
        for thread in changed_nicknames {
            events.push(self.nicknames_of(thread));
        }
        self.drop_spam(&mut events);
        self.trim();
        events
    }

    /// The chat is in the spam folder: hide it. Messenger has no copy of
    /// encrypted messages, so those are kept.
    fn move_to_spam(&mut self, thread: ThreadKey) -> Option<UiEvent> {
        self.spam.insert(thread);
        let encrypted = self
            .threads
            .get(&thread)
            .filter(|r| is_whatsapp_type(r.thread_type))
            .map(|r| r.thread_type);
        if let Some(ty) = encrypted {
            self.wa_types.insert(thread, ty);
        }
        let kept = encrypted.and_then(|_| self.messages.remove(&thread));
        let removed = self.removed.remove(&thread);
        let ev = self.remove_thread(thread);
        if let Some(kept) = kept {
            self.messages.insert(thread, kept);
        }
        if let Some(removed) = removed {
            self.removed.insert(thread, removed);
        }
        ev
    }

    /// The chat is not in the spam folder (any more): show what was kept of it.
    fn leave_spam(&mut self, thread: ThreadKey, touched: &mut HashMap<ThreadKey, HashSet<String>>) {
        if self.spam.remove(&thread)
            && let Some(kept) = self.messages.get(&thread)
        {
            touched
                .entry(thread)
                .or_default()
                .extend(kept.keys().cloned());
        }
    }

    /// Chats Messenger names without sending their row (MX
    /// `VerifyThreadExistsEvent`): those we don't have are asked for. Until the
    /// row comes, a one-to-one chat with a new message is shown as far as it is
    /// known, and so is every message request, which must not notify.
    fn verify_threads(
        &mut self,
        t: &LsTable,
        keys: &[ThreadKey],
        with_row: &HashSet<ThreadKey>,
        blocks: &HashMap<i64, bool>,
        changed: &mut HashSet<ThreadKey>,
        touched: &mut HashMap<ThreadKey, HashSet<String>>,
    ) {
        for (v, &given) in t.ls_verify_thread_exists.iter().zip(keys) {
            let key = v.thread_key;
            if key == 0
                || v.thread_type == ThreadType::FOLDER
                || with_row.contains(&key)
                || self.threads.contains_key(&key)
            {
                continue;
            }
            if v.folder_name == FOLDER_SPAM {
                self.spam.insert(key);
                continue;
            }
            if v.folder_name.is_empty() && self.spam.contains(&key) {
                continue;
            }
            self.leave_spam(key, touched);
            self.thread_fetches.push(given);
            let has_message = t.ls_insert_message.iter().any(|m| m.thread_key == key);
            if v.folder_name == FOLDER_PENDING || (v.thread_type.is_one_to_one() && has_message) {
                self.upsert_thread(ThreadInput {
                    key,
                    thread_type: i64::from(v.thread_type),
                    own_name: "",
                    snippet: "",
                    last_activity_ms: 0,
                    read_watermark_ms: 0,
                    picture: "",
                    mute_expire_time_ms: 0,
                    folder: &v.folder_name,
                    blocked: blocked_on_load(&v.folder_name, key, blocks),
                });
                changed.insert(key);
            }
        }
    }

    /// Forgets what came for chats in the spam folder and leaves it out of
    /// `events` (their rows may come in the same sync as their messages).
    fn drop_spam(&mut self, events: &mut Vec<UiEvent>) {
        if self.spam.is_empty() {
            return;
        }
        for key in &self.spam {
            if self.threads.remove(key).is_some() {
                events.push(UiEvent::ThreadRemoved(*key));
            }
            // (Encrypted ones are kept: see `move_to_spam`.)
            if !self.wa_types.contains_key(key) {
                self.messages.remove(key);
            }
            self.receipts.remove(key);
            self.admins.remove(key);
            self.nicknames.remove(key);
        }
        let spam = &self.spam;
        events.retain_mut(|e| match e {
            UiEvent::MessagesUpserted { thread, .. }
            | UiEvent::MessageRemoved { thread, .. }
            | UiEvent::OlderLoaded { thread, .. }
            | UiEvent::Typing { thread, .. }
            | UiEvent::GroupAdmins { thread, .. }
            | UiEvent::Nicknames { thread, .. }
            | UiEvent::ReadReceipts { thread, .. } => !spam.contains(thread),
            UiEvent::ThreadsUpserted(list) => {
                list.retain(|t| !spam.contains(&t.key));
                !list.is_empty()
            }
            _ => true,
        });
    }

    /// Notes whether `user` is an admin of a group. Returns whether that is new.
    fn set_admin(&mut self, thread: ThreadKey, user: i64, admin: bool) -> bool {
        if admin {
            return self.admins.entry(thread).or_default().insert(user);
        }
        self.admins
            .get_mut(&thread)
            .is_some_and(|a| a.remove(&user))
    }

    /// The admins of a group, for the UI.
    fn admins_of(&self, thread: ThreadKey) -> UiEvent {
        let mut admins: Vec<i64> = self
            .admins
            .get(&thread)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        admins.sort_unstable();
        UiEvent::GroupAdmins { thread, admins }
    }

    /// What someone is called in a chat (MX `wrapChatMember`: the member row
    /// says, an empty one means none). True if it changed.
    fn set_nickname(&mut self, thread: ThreadKey, user: i64, nickname: &str) -> bool {
        let nickname = nickname.trim();
        if nickname.is_empty() {
            return self
                .nicknames
                .get_mut(&thread)
                .is_some_and(|n| n.remove(&user).is_some());
        }
        let names = self.nicknames.entry(thread).or_default();
        names.insert(user, nickname.to_string()).as_deref() != Some(nickname)
    }

    /// The nicknames of a chat, for the UI.
    fn nicknames_of(&self, thread: ThreadKey) -> UiEvent {
        let mut nicknames: Vec<(i64, String)> = self
            .nicknames
            .get(&thread)
            .into_iter()
            .flatten()
            .map(|(id, n)| (*id, n.clone()))
            .collect();
        nicknames.sort_unstable();
        UiEvent::Nicknames { thread, nicknames }
    }

    /// The other people of a chat, with their names and read positions (0 for
    /// those who have read nothing yet: the chat details list every member).
    pub fn receipts_of(&self, thread: ThreadKey) -> Vec<ReadReceipt> {
        let mut out: Vec<ReadReceipt> = self
            .receipts
            .get(&thread)
            .into_iter()
            .flatten()
            .filter(|&(&id, _)| id != self.me)
            .map(|(&id, &w)| ReadReceipt {
                user_id: id,
                name: self.person_name(id),
                watermark_ms: w,
                picture_url: self.contacts.get(&id).and_then(|c| c.picture.clone()),
            })
            .collect();
        out.sort_by_key(|r| (std::cmp::Reverse(r.watermark_ms), r.user_id));
        out
    }

    /// A message we are sending, shown before the server confirms it.
    pub fn pending_message(
        &mut self,
        thread: ThreadKey,
        otid: &str,
        text: &str,
        reply_to: Option<&str>,
    ) -> ChatMessage {
        let msg = ChatMessage {
            id: otid.to_string(),
            otid: Some(otid.to_string()),
            thread,
            sender_id: self.me,
            sender_name: "You".to_string(),
            text: text.to_string(),
            timestamp_ms: crate::proto::socket::now_ms(),
            outgoing: true,
            pending: true,
            reply_to: reply_to.and_then(|id| self.reply_preview(thread, id)),
            ..Default::default()
        };
        self.messages
            .entry(thread)
            .or_default()
            .insert(msg.id.clone(), msg.clone());
        msg
    }

    /// A sticker being sent, shown at once: Like as a big 👍, another sticker
    /// as its picture.
    pub fn pending_sticker(
        &mut self,
        thread: ThreadKey,
        otid: &str,
        sticker: &crate::model::Sticker,
        reply_to: Option<&str>,
    ) -> ChatMessage {
        let like = sticker.id == crate::model::LIKE_STICKER_ID.to_string();
        let mut msg = self.pending_message(thread, otid, if like { "👍" } else { "" }, reply_to);
        if !like {
            let url = Some(sticker.url.clone()).filter(|u| !u.is_empty());
            msg.attachments = vec![AttachmentSummary {
                preview_url: url.clone(),
                width: dimension(sticker.width),
                height: dimension(sticker.height),
                ..AttachmentSummary::new(AttachmentKind::Sticker, sticker.label.clone(), url)
            }];
            self.messages
                .entry(thread)
                .or_default()
                .insert(msg.id.clone(), msg.clone());
        }
        msg
    }

    /// Give the pending message `otid` its @mentions; returns the updated copy.
    pub fn mention_in_pending(
        &mut self,
        thread: ThreadKey,
        otid: &str,
        mentions: Vec<crate::model::Mention>,
    ) -> Option<ChatMessage> {
        let m = self.messages.get_mut(&thread)?.get_mut(otid)?;
        m.mentions = mentions;
        Some(m.clone())
    }

    /// A file we are sending, shown before the server confirms it.
    pub fn pending_media(
        &mut self,
        thread: ThreadKey,
        otid: &str,
        attachment: AttachmentSummary,
        reply_to: Option<&str>,
    ) -> ChatMessage {
        let mut msg = self.pending_message(thread, otid, "", reply_to);
        msg.attachments.push(attachment);
        self.messages
            .entry(thread)
            .or_default()
            .insert(msg.id.clone(), msg.clone());
        msg
    }

    /// The server confirmed (Ok(id)) or rejected a pending message.
    pub fn resolve_pending(
        &mut self,
        thread: ThreadKey,
        otid: &str,
        result: &Result<String, String>,
    ) {
        let Some(msgs) = self.messages.get_mut(&thread) else {
            return;
        };
        match result {
            Ok(_) => {
                // The server copy (keyed by its real id) replaces the pending one.
                msgs.remove(otid);
            }
            Err(_) => {
                if let Some(m) = msgs.get_mut(otid) {
                    m.pending = false;
                    m.failed = true;
                }
            }
        }
    }

    /// Every message of a chat, oldest first (to keep encrypted chats on disk).
    pub fn messages_of(&self, thread: ThreadKey) -> Vec<ChatMessage> {
        let mut out: Vec<ChatMessage> = self
            .messages
            .get(&thread)
            .into_iter()
            .flat_map(|m| m.values())
            .filter(|m| !m.pending && !m.failed && m.timestamp_ms > 0)
            .cloned()
            .collect();
        out.sort_by_key(|m| m.timestamp_ms);
        out
    }

    /// Whether this message of an encrypted chat was removed for us.
    pub fn is_removed(&self, thread: ThreadKey, id: &str) -> bool {
        self.removed.get(&thread).is_some_and(|r| r.contains(id))
    }

    /// The messages of an encrypted chat removed for us, sorted (to keep on disk).
    pub fn removed_of(&self, thread: ThreadKey) -> Vec<String> {
        let mut ids: Vec<String> = self
            .removed
            .get(&thread)
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Remember that these messages were removed for us, and drop the ones we
    /// have (an older cache can still hold them). Returns those dropped.
    pub fn add_removed(&mut self, thread: ThreadKey, ids: Vec<String>) -> Vec<String> {
        if ids.is_empty() {
            return Vec::new();
        }
        let mut dropped = Vec::new();
        if let Some(msgs) = self.messages.get_mut(&thread) {
            dropped.extend(ids.iter().filter(|id| msgs.remove(*id).is_some()).cloned());
        }
        self.removed.entry(thread).or_default().extend(ids);
        dropped
    }

    /// Add messages kept on disk, without replacing copies that arrived since.
    /// Returns the ones added.
    pub fn add_kept(&mut self, thread: ThreadKey, kept: Vec<ChatMessage>) -> Vec<ChatMessage> {
        let msgs = self.messages.entry(thread).or_default();
        let removed = self.removed.get(&thread);
        let mut added = Vec::new();
        for mut m in kept {
            if msgs.contains_key(&m.id) || removed.is_some_and(|r| r.contains(&m.id)) {
                continue;
            }
            m.thread = thread;
            msgs.insert(m.id.clone(), m.clone());
            added.push(m);
        }
        added.sort_by_key(|m| m.timestamp_ms);
        added
    }

    /// Writes the names of people mentioned as `@<id>` (encrypted messages).
    pub fn name_mentions(&self, text: &mut String, mentions: &mut [Mention]) {
        crate::mentions::name(text, mentions, |id| {
            self.contact_name(id).map(str::to_string)
        });
    }

    /// A message of an encrypted chat (they do not come in Lightspeed tables):
    /// store it, replacing the pending copy with the same otid, and bring its
    /// chat up to date (creating it if the chat list does not have it yet).
    pub fn put_encrypted(&mut self, mut msg: ChatMessage, is_group: bool) -> Vec<UiEvent> {
        let thread = msg.thread;
        if self.is_removed(thread, &msg.id) {
            return Vec::new();
        }
        msg.sender_name = self.person_name(msg.sender_id);
        // People @mentioned arrive as "@<id>": write their names.
        crate::mentions::name(&mut msg.text, &mut msg.mentions, |id| {
            self.contact_name(id).map(str::to_string)
        });
        if let Some(r) = &mut msg.reply_to
            && r.sender_id != 0
        {
            r.sender_name = self.person_name(r.sender_id);
        }
        let contact = (!is_group)
            .then(|| self.contacts.get(&thread).cloned())
            .flatten()
            .unwrap_or_default();
        let msgs = self.messages.entry(thread).or_default();
        if let Some(otid) = &msg.otid
            && *otid != msg.id
        {
            msgs.remove(otid);
        }
        if let Some(old) = msgs.get(&msg.id) {
            msg.reactions = old.reactions.clone();
        }
        msgs.insert(msg.id.clone(), msg.clone());
        if self.spam.contains(&thread) {
            // Not shown, but kept: Messenger has no copy.
            self.wa_types
                .entry(thread)
                .or_insert(if is_group { 16 } else { 15 });
            return Vec::new();
        }

        let row = self.threads.entry(thread).or_insert_with(|| ThreadRow {
            summary: ThreadSummary {
                key: thread,
                name: contact.name,
                snippet: String::new(),
                last_activity_ms: 0,
                unread: false,
                is_group,
                encrypted: true,
                picture_url: contact.picture,
                muted_until_ms: 0,
                request: false,
                read_watermark_ms: 0,
                blocked: false,
                real_name: None,
            },
            own_name: String::new(),
            read_watermark_ms: 0,
            // Messenger's encrypted one-to-one and group thread types.
            thread_type: if is_group { 16 } else { 15 },
            guessed_snippet: false,
            marked_unread: false,
            read_here_ms: 0,
        });
        let mut changed = false;
        // The chat list may know this chat as an unencrypted one (from before
        // the switch to end-to-end encryption): it is encrypted now, so what
        // is sent to it goes encrypted.
        if !is_whatsapp_type(row.thread_type) {
            row.thread_type = if is_group { 16 } else { 15 };
            row.summary.encrypted = true;
            row.summary.is_group = is_group;
            changed = true;
        }
        if msg.timestamp_ms >= row.summary.last_activity_ms {
            row.summary.last_activity_ms = msg.timestamp_ms;
            row.summary.snippet = snippet_of(&msg);
            row.guessed_snippet = false;
            if msg.outgoing {
                row.read_to(msg.timestamp_ms);
            }
            row.refresh_unread();
            changed = true;
        } else if row.summary.snippet.is_empty() || row.guessed_snippet {
            // An older message (restored from the backup): the chat list has no
            // preview for encrypted chats, so show the newest message we have,
            // without touching the time or the unread state.
            let newest = self.messages[&thread]
                .values()
                .filter(|m| !m.pending && !m.failed && m.timestamp_ms > 0)
                .max_by_key(|m| m.timestamp_ms);
            if let Some(newest) = newest {
                let snippet = snippet_of(newest);
                if snippet != row.summary.snippet {
                    row.summary.snippet = snippet;
                    row.guessed_snippet = true;
                    changed = true;
                }
            }
        }
        if self.name_group(thread) {
            changed = true;
        }
        let mut events = Vec::new();
        if changed {
            events.push(UiEvent::ThreadsUpserted(vec![
                self.threads[&thread].summary.clone(),
            ]));
        }
        events.push(UiEvent::MessagesUpserted {
            thread,
            messages: vec![msg],
        });
        self.trim();
        events
    }

    /// Set someone's reaction to a message (an empty emoji removes it).
    pub fn set_reaction_of(
        &mut self,
        thread: ThreadKey,
        id: &str,
        actor_id: i64,
        emoji: &str,
    ) -> Option<ChatMessage> {
        let name = self.person_name(actor_id);
        self.update_message(thread, id, |m| set_reaction(m, actor_id, name, emoji))
            .map(|(_, after)| after)
    }

    /// Someone else read a chat up to `ms` (receipts of encrypted chats).
    pub fn read_by(&mut self, thread: ThreadKey, user: i64, ms: i64) -> Option<UiEvent> {
        let w = self
            .receipts
            .entry(thread)
            .or_default()
            .entry(user)
            .or_default();
        if ms <= *w {
            return None;
        }
        *w = ms;
        Some(UiEvent::ReadReceipts {
            thread,
            receipts: self.receipts_of(thread),
        })
    }

    /// We read a chat up to `ms`, here or on another device.
    pub fn mark_read(&mut self, thread: ThreadKey, ms: i64) -> Option<UiEvent> {
        let row = self.threads.get_mut(&thread)?;
        let was_unread = row.summary.unread;
        row.read_watermark_ms = row.read_watermark_ms.max(ms);
        row.marked_unread = false;
        row.refresh_unread();
        (was_unread != row.summary.unread)
            .then(|| UiEvent::ThreadsUpserted(vec![row.summary.clone()]))
    }

    /// Shows the chat read up to its last message, here only (a message request,
    /// or "Seen" turned off in Settings): Messenger is not told.
    pub fn read_here(&mut self, thread: ThreadKey) -> Option<UiEvent> {
        let row = self.threads.get_mut(&thread)?;
        let ts = row.summary.last_activity_ms;
        row.read_here_ms = row.read_here_ms.max(ts);
        self.mark_read(thread, ts)
    }

    /// Show a chat as unread until it is read (kept on this computer only).
    pub fn mark_unread(&mut self, thread: ThreadKey) -> Option<UiEvent> {
        let row = self.threads.get_mut(&thread)?;
        if row.summary.unread {
            return None;
        }
        row.marked_unread = true;
        row.refresh_unread();
        Some(UiEvent::ThreadsUpserted(vec![row.summary.clone()]))
    }

    /// What a message says about a poll, applied to the poll's message.
    /// Returns that message's id when it changed.
    fn apply_poll(&mut self, u: &WrappedMessage) -> Option<String> {
        if u.poll_event_type == PollEventType::CREATE {
            let new = polls::started(u)?;
            let msg = self
                .messages
                .get_mut(&u.thread_key)?
                .get_mut(&u.message_id)?;
            let poll = match &mut msg.poll {
                // Again (history, or the cache): keep the votes we have.
                Some(p) if p.id == new.id => {
                    p.question.clone_from(&new.question);
                    if !p.fetched {
                        p.options.clone_from(&new.options);
                        p.fetched = new.fetched;
                    }
                    p
                }
                slot => slot.insert(new),
            };
            if !poll.fetched {
                self.poll_fetches.push((u.thread_key, u.poll_id));
            }
            return Some(u.message_id.clone());
        }
        let pending = self.poll_requests.contains_key(&u.poll_id);
        let (id, poll) = self.poll_mut(u.thread_key, u.poll_id)?;
        let fetched = poll.fetched;
        let previous_ms = poll.votes.get(&u.sender_id).map_or(0, |v| v.timestamp_ms);
        let changed = match u.poll_event_type {
            PollEventType::ADD_OPTION => polls::add_options(poll, u),
            PollEventType::VOTE if fetched => polls::apply_vote(poll, u),
            _ => false,
        };
        // MX `fetchPollForVote`: ask for the whole poll when we don't have it
        // in full, are already asking, or a newer vote names no choice.
        let blank = u.poll_votes.is_empty() && u.poll_removals.is_empty();
        let missed = u.poll_event_type == PollEventType::VOTE
            && (!fetched || pending || (blank && previous_ms < u.timestamp_ms / 1000 * 1000));
        if missed {
            self.poll_fetches.push((u.thread_key, u.poll_id));
        }
        changed.then_some(id)
    }

    /// A poll's full state arrived: applied to its message, in whichever chat,
    /// if we asked for it (MX `wrapPollSnapshot`).
    fn apply_poll_snapshot(&mut self, snap: &PollData) -> Option<(ThreadKey, String)> {
        let requested = self.poll_requests.remove(&snap.poll_id)?;
        let thread = self.messages.iter().find_map(|(k, msgs)| {
            msgs.values()
                .any(|m| m.poll.as_ref().is_some_and(|p| p.id == snap.poll_id))
                .then_some(*k)
        })?;
        let (id, poll) = self.poll_mut(thread, snap.poll_id)?;
        polls::apply_snapshot(poll, snap, requested).then_some((thread, id))
    }

    /// The message that started poll `poll_id` in `thread`, and its poll.
    fn poll_mut(&mut self, thread: ThreadKey, poll_id: i64) -> Option<(String, &mut Poll)> {
        self.messages
            .get_mut(&thread)?
            .values_mut()
            .find_map(|m| match &mut m.poll {
                Some(p) if p.id == poll_id => Some((m.id.clone(), p)),
                _ => None,
            })
    }

    /// Polls to load in full, each once.
    pub fn take_poll_fetches(&mut self) -> Vec<(ThreadKey, i64)> {
        let mut out = std::mem::take(&mut self.poll_fetches);
        out.sort_unstable();
        out.dedup();
        out
    }

    /// A poll is being asked for in full, at `now_ms`.
    pub fn poll_asked(&mut self, poll: i64, now_ms: i64) {
        self.poll_requests.insert(poll, now_ms);
    }

    /// Our own choices in a poll, shown at once, made at `now_ms`: our vote
    /// before, the message after, the poll's id and the choices to send
    /// (sorted, real options). `None` when the poll is not there or not
    /// loaded in full yet.
    pub fn set_poll_choices(
        &mut self,
        thread: ThreadKey,
        message_id: &str,
        options: &[i64],
        now_ms: i64,
    ) -> Option<(Option<PollVote>, ChatMessage, i64, Vec<i64>)> {
        let me = self.me;
        let m = self.messages.get_mut(&thread)?.get_mut(message_id)?;
        let poll = m.poll.as_mut().filter(|p| p.fetched)?;
        let before = poll.votes.get(&me).cloned();
        let chosen = polls::set_choices(poll, me, options, now_ms);
        let id = poll.id;
        Some((before, m.clone(), id, chosen))
    }

    /// Our vote made at `made_ms` was refused: put back our vote from
    /// before, unless we voted again since. Other people's votes stay. The
    /// message when it changed.
    pub fn undo_poll_choices(
        &mut self,
        thread: ThreadKey,
        message_id: &str,
        before: Option<PollVote>,
        made_ms: i64,
    ) -> Option<ChatMessage> {
        let me = self.me;
        let m = self.messages.get_mut(&thread)?.get_mut(message_id)?;
        let poll = m.poll.as_mut()?;
        if poll.votes.get(&me).map(|v| v.timestamp_ms) != Some(made_ms) {
            return None;
        }
        match before {
            Some(vote) => poll.votes.insert(me, vote),
            None => poll.votes.remove(&me),
        };
        Some(m.clone())
    }

    /// Remove a message for us only. When it was the chat's newest, the
    /// list's preview becomes the newest one left. The message, and the
    /// preview it had (with whether it was guessed) to put back on failure.
    pub fn remove_for_me(
        &mut self,
        thread: ThreadKey,
        id: &str,
    ) -> Option<(ChatMessage, Option<Preview>, Vec<UiEvent>)> {
        let msgs = self.messages.get_mut(&thread)?;
        let removed = msgs.remove(id)?;
        let newest = msgs
            .values()
            .filter(|m| !m.pending && !m.failed && m.timestamp_ms > 0)
            .max_by_key(|m| m.timestamp_ms);
        let was_newest = newest.is_none_or(|n| n.timestamp_ms <= removed.timestamp_ms);
        let snippet = newest.map(snippet_of).unwrap_or_default();
        let mut old = None;
        let mut events = Vec::new();
        if was_newest
            && let Some(row) = self.threads.get_mut(&thread)
            && row.summary.snippet != snippet
        {
            old = Some((
                std::mem::replace(&mut row.summary.snippet, snippet),
                row.guessed_snippet,
            ));
            row.guessed_snippet = true;
            events.push(UiEvent::ThreadsUpserted(vec![row.summary.clone()]));
        }
        Some((removed, old, events))
    }

    /// Put back a chat's preview (a removal was refused).
    pub fn put_back_snippet(
        &mut self,
        thread: ThreadKey,
        snippet: String,
        guessed: bool,
    ) -> Option<UiEvent> {
        let row = self.threads.get_mut(&thread)?;
        row.summary.snippet = snippet;
        row.guessed_snippet = guessed;
        Some(UiEvent::ThreadsUpserted(vec![row.summary.clone()]))
    }

    /// The person at the other end of a one-to-one chat: the chat's own key,
    /// or for an encrypted chat (which may go by another key) the one other
    /// person in it.
    pub fn other_person(&self, thread: ThreadKey) -> Option<i64> {
        let row = self.threads.get(&thread)?;
        if row.summary.is_group {
            return None;
        }
        if !row.summary.encrypted {
            return Some(thread);
        }
        match self.members(thread).as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    }

    /// We blocked or unblocked the person in a one-to-one chat.
    pub fn set_blocked(&mut self, thread: ThreadKey, blocked: bool) -> Option<UiEvent> {
        let row = self.threads.get_mut(&thread)?;
        if row.summary.is_group || row.summary.blocked == blocked {
            return None;
        }
        row.summary.blocked = blocked;
        Some(UiEvent::ThreadsUpserted(vec![row.summary.clone()]))
    }

    /// The chat's mute changed (see `ThreadSummary::muted_until_ms`).
    pub fn set_muted(&mut self, thread: ThreadKey, until_ms: i64) -> Option<UiEvent> {
        let row = self.threads.get_mut(&thread)?;
        if row.summary.muted_until_ms == until_ms {
            return None;
        }
        row.summary.muted_until_ms = until_ms;
        Some(UiEvent::ThreadsUpserted(vec![row.summary.clone()]))
    }

    /// The chat is a message request, or no longer one (accepted here; the
    /// sync's thread row says so too).
    pub fn set_request(&mut self, thread: ThreadKey, request: bool) -> Option<UiEvent> {
        let row = self.threads.get_mut(&thread)?;
        if row.summary.request == request {
            return None;
        }
        row.summary.request = request;
        Some(UiEvent::ThreadsUpserted(vec![row.summary.clone()]))
    }

    /// The Facebook key that names this chat in Messenger's requests, and the
    /// sync group of those requests: an encrypted chat goes by the Facebook key
    /// of its hybrid row in group 95 (MX `HandleMute`), when one is known.
    pub fn request_key(&self, thread: ThreadKey) -> Option<(ThreadKey, i64)> {
        let row = self.threads.get(&thread)?;
        if !row.summary.encrypted {
            return Some((thread, 1));
        }
        self.hybrid
            .iter()
            .find(|(_, own)| **own == thread)
            .map(|(fb, _)| (*fb, 95))
    }

    /// The chat was deleted: forget it and its messages. (Its Facebook key
    /// stays known, as mautrix-meta keeps it: a row that comes back under that
    /// key is still this encrypted chat.)
    pub fn remove_thread(&mut self, thread: ThreadKey) -> Option<UiEvent> {
        self.messages.remove(&thread);
        self.removed.remove(&thread);
        self.receipts.remove(&thread);
        self.admins.remove(&thread);
        self.nicknames.remove(&thread);
        self.drafts.remove(&thread);
        self.stale.remove(&thread);
        self.refreshing.remove(&thread);
        self.older_pending.remove(&thread);
        self.has_more_before.remove(&thread);
        self.trimmed.remove(&thread);
        self.threads.remove(&thread)?;
        Some(UiEvent::ThreadRemoved(thread))
    }

    /// A new one-to-one chat with someone found by a search, shown until
    /// Messenger sends its row (which then replaces this one). Encrypted when
    /// it was started as an encrypted chat.
    pub fn start_chat(&mut self, person: &Person, encrypted: bool, now_ms: i64) -> UiEvent {
        let key = person.id;
        // Wanted now, even if it was in the spam folder.
        self.spam.remove(&key);
        let row = self.threads.entry(key).or_insert_with(|| ThreadRow {
            summary: ThreadSummary {
                key,
                name: person.name.clone(),
                snippet: String::new(),
                last_activity_ms: now_ms,
                unread: false,
                is_group: false,
                encrypted,
                picture_url: person.picture_url.clone(),
                muted_until_ms: 0,
                request: false,
                read_watermark_ms: 0,
                blocked: false,
                real_name: None,
            },
            own_name: String::new(),
            read_watermark_ms: now_ms,
            // `ENCRYPTED_OVER_WA_ONE_TO_ONE`, or `ONE_TO_ONE`.
            thread_type: if encrypted { 15 } else { 1 },
            guessed_snippet: false,
            marked_unread: false,
            read_here_ms: 0,
        });
        UiEvent::ThreadsUpserted(vec![row.summary.clone()])
    }

    /// A group we just made, shown until Messenger sends its row: its people
    /// (named in the list until the group has a name) and `name`.
    pub fn start_group(
        &mut self,
        key: ThreadKey,
        people: &[Person],
        name: &str,
        now_ms: i64,
    ) -> UiEvent {
        for p in people {
            self.contacts.entry(p.id).or_insert_with(|| Contact {
                name: p.name.clone(),
                first_name: String::new(),
                picture: p.picture_url.clone(),
            });
            self.receipts
                .entry(key)
                .or_default()
                .entry(p.id)
                .or_insert(0);
        }
        let name = name.trim().to_string();
        let shown = self.display_name(key, &name, false);
        let row = self.threads.entry(key).or_insert_with(|| ThreadRow {
            summary: ThreadSummary {
                key,
                name: shown,
                snippet: String::new(),
                last_activity_ms: now_ms,
                unread: false,
                is_group: true,
                encrypted: false,
                picture_url: None,
                muted_until_ms: 0,
                request: false,
                read_watermark_ms: 0,
                blocked: false,
                real_name: None,
            },
            own_name: name,
            read_watermark_ms: now_ms,
            // `GROUP_THREAD`.
            thread_type: 2,
            guessed_snippet: false,
            marked_unread: false,
            read_here_ms: 0,
        });
        UiEvent::ThreadsUpserted(vec![row.summary.clone()])
    }

    /// Keep (or, empty, forget) the text typed in a chat and not sent yet.
    /// True when it changed.
    pub fn set_draft(&mut self, thread: ThreadKey, text: String) -> bool {
        if text.trim().is_empty() {
            return self.drafts.remove(&thread).is_some();
        }
        if self.drafts.get(&thread) == Some(&text) {
            return false;
        }
        self.drafts.insert(thread, text);
        true
    }

    pub fn unread_from_others(&self, thread: ThreadKey) -> Vec<(i64, String)> {
        let Some(row) = self.threads.get(&thread) else {
            return Vec::new();
        };
        let mut out: Vec<(i64, i64, String)> = self
            .messages
            .get(&thread)
            .into_iter()
            .flat_map(|m| m.values())
            .filter(|m| !m.outgoing && m.timestamp_ms > row.read_watermark_ms)
            .map(|m| (m.timestamp_ms, m.sender_id, m.id.clone()))
            .collect();
        out.sort();
        out.into_iter().map(|(_, s, id)| (s, id)).collect()
    }

    fn trim(&mut self) {
        for (thread, msgs) in &mut self.messages {
            if msgs.len() <= MAX_MESSAGES_PER_THREAD {
                continue;
            }
            // Messenger has no copy of encrypted messages, and their file is
            // written from here: keep them all.
            if self.wa_types.contains_key(thread)
                || self
                    .threads
                    .get(thread)
                    .is_some_and(|r| r.summary.encrypted)
            {
                continue;
            }
            let mut ts: Vec<i64> = msgs.values().map(|m| m.timestamp_ms).collect();
            ts.sort_unstable();
            let cutoff = ts[ts.len() - MAX_MESSAGES_PER_THREAD];
            let oldest = msgs
                .values()
                .filter(|m| !m.pending && !m.failed && m.timestamp_ms > 0)
                .min_by_key(|m| m.timestamp_ms)
                .filter(|m| m.timestamp_ms < cutoff);
            if let Some(m) = oldest
                && self
                    .trimmed
                    .get(thread)
                    .is_none_or(|(ts, _)| m.timestamp_ms < *ts)
            {
                self.trimmed.insert(*thread, (m.timestamp_ms, m.id.clone()));
            }
            msgs.retain(|_, m| m.timestamp_ms >= cutoff || m.pending);
        }
    }
}

/// An empty message that attachments or reactions can hang on until its row arrives
/// (timestamp 0: never shown).
/// Who is active, from the table's presence rows. Neither messagix nor
/// mautrix-meta reads these rows, so only what the field names say is used:
/// `status` is logged, not guessed at.
fn presence_event(t: &LsTable) -> Option<UiEvent> {
    let clear = t
        .ls_truncate_presence_database
        .iter()
        .any(|r| r.should_truncate);
    let rows = &t.ls_delete_then_insert_contact_presence;
    if !clear && rows.is_empty() {
        return None;
    }
    let people = rows
        .iter()
        .filter(|r| r.contact_id != 0)
        .map(|r| {
            tracing::debug!(status = r.status, "presence row");
            Presence {
                user_id: r.contact_id,
                last_active_ms: r.last_active_timestamp_ms,
                active_until_ms: r.expiration_timestamp_ms,
            }
        })
        .collect();
    Some(UiEvent::Presence { clear, people })
}

fn placeholder(thread: ThreadKey, id: &str) -> ChatMessage {
    ChatMessage {
        id: id.to_string(),
        thread,
        ..Default::default()
    }
}

/// Set, replace or (with an empty emoji) remove one person's reaction.
fn set_reaction(m: &mut ChatMessage, actor_id: i64, actor_name: String, emoji: &str) {
    m.reactions.retain(|r| r.actor_id != actor_id);
    if !emoji.is_empty() {
        m.reactions.push(crate::model::Reaction {
            actor_id,
            actor_name,
            emoji: emoji.to_string(),
        });
    }
}

/// What a quote of `m` shows: its text, or what kind of attachment it is.
fn quote_text(m: &ChatMessage) -> String {
    if m.unsent {
        return "Unsent message".to_string();
    }
    if !m.text.is_empty() {
        return m.text.clone();
    }
    m.attachments
        .first()
        .map(|a| kind_label(a.kind).to_string())
        .unwrap_or_else(|| "Message".to_string())
}

/// What the chat list shows for a message.
fn snippet_of(m: &ChatMessage) -> String {
    if m.unsent {
        let who = if m.outgoing { "You" } else { "Someone" };
        return format!("{who} unsent a message");
    }
    let what = if m.text.is_empty() {
        quote_text(m)
    } else {
        m.text.clone()
    };
    if m.outgoing {
        format!("You: {what}")
    } else {
        what
    }
}

fn kind_label(kind: AttachmentKind) -> &'static str {
    match kind {
        AttachmentKind::Image => "Photo",
        AttachmentKind::Video => "Video",
        AttachmentKind::Audio => "Voice message",
        AttachmentKind::File => "File",
        AttachmentKind::Sticker => "Sticker",
        AttachmentKind::Link => "Link",
        AttachmentKind::Other => "Attachment",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::table::*;

    const ME: i64 = 1;
    const BOB: i64 = 200;
    const GROUP: i64 = 900;

    fn thread(key: i64, kind: ThreadType, name: &str, activity: i64, read: i64) -> LsTable {
        let mut t = LsTable::default();
        t.ls_delete_then_insert_thread
            .push(LsDeleteThenInsertThread {
                thread_key: key,
                thread_type: kind,
                thread_name: name.into(),
                snippet: "snip".into(),
                last_activity_timestamp_ms: activity,
                last_read_watermark_timestamp_ms: read,
                ..Default::default()
            });
        t
    }

    fn contact(id: i64, name: &str) -> LsVerifyContactRowExists {
        LsVerifyContactRowExists {
            contact_id: id,
            name: name.into(),
            profile_picture_url: format!("https://pic/{id}"),
            ..Default::default()
        }
    }

    fn message(thread: i64, id: &str, sender: i64, text: &str, ts: i64) -> LsInsertMessage {
        LsInsertMessage {
            thread_key: thread,
            message_id: id.into(),
            sender_id: sender,
            text: text.into(),
            timestamp_ms: ts,
            ..Default::default()
        }
    }

    fn threads_of(events: &[UiEvent]) -> Vec<ThreadSummary> {
        events
            .iter()
            .filter_map(|e| match e {
                UiEvent::ThreadsUpserted(l) => Some(l.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn messages_of(events: &[UiEvent]) -> Vec<ChatMessage> {
        events
            .iter()
            .filter_map(|e| match e {
                UiEvent::MessagesUpserted { messages, .. } => Some(messages.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn encrypted(id: &str, from: i64, text: &str, ts: i64) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            thread: BOB,
            sender_id: from,
            text: text.into(),
            timestamp_ms: ts,
            outgoing: from == ME,
            ..Default::default()
        }
    }

    fn removed(events: &[UiEvent]) -> Vec<ThreadKey> {
        events
            .iter()
            .filter_map(|e| match e {
                UiEvent::ThreadRemoved(k) => Some(*k),
                _ => None,
            })
            .collect()
    }

    /// A history page with one photo message.
    fn photo_page(url: &str, fbid: &str) -> LsTable {
        let mut t = LsTable::default();
        t.ls_upsert_message.push(LsUpsertMessage {
            thread_key: GROUP,
            message_id: "mid.1".into(),
            sender_id: BOB,
            timestamp_ms: 20,
            ..Default::default()
        });
        t.ls_insert_blob_attachment.push(LsInsertBlobAttachment {
            thread_key: GROUP,
            message_id: "mid.1".into(),
            attachment_type: AttachmentType(2),
            attachment_fbid: fbid.into(),
            preview_url: url.into(),
            ..Default::default()
        });
        t
    }

    #[test]
    fn a_photo_loaded_again_is_not_shown_twice() {
        let mut m = Mapper::new(ME);
        // Kept by a version that did not know the id.
        m.apply(&photo_page("https://pic/a?sig=1", ""));
        m.apply(&photo_page("https://pic/a?sig=2", "77"));
        m.apply(&photo_page("https://pic/a?sig=3", "77"));
        let got = &m.message(GROUP, "mid.1").unwrap().attachments;
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].preview_url.as_deref(), Some("https://pic/a?sig=3"));
        // Another photo of the same message stays beside it.
        let mut t = photo_page("https://pic/b", "78");
        t.ls_upsert_message.clear();
        m.apply(&t);
        assert_eq!(m.message(GROUP, "mid.1").unwrap().attachments.len(), 2);
    }

    #[test]
    fn a_message_removed_here_never_comes_back() {
        let mut m = Mapper::new(ME);
        m.put_encrypted(encrypted("a", BOB, "one", 10), false);
        m.put_encrypted(encrypted("b", BOB, "two", 20), false);
        m.remove_for_me(BOB, "b").unwrap();
        assert!(m.add_removed(BOB, vec!["b".into()]).is_empty());
        assert_eq!(m.thread(BOB).unwrap().snippet, "one");

        // Sent again, in the kept messages, or changed later.
        assert!(
            m.put_encrypted(encrypted("b", BOB, "two", 20), false)
                .is_empty()
        );
        let kept = vec![encrypted("b", BOB, "two", 20), encrypted("c", BOB, "0", 5)];
        let added = m.add_kept(BOB, kept);
        assert_eq!(added.len(), 1);
        assert!(m.set_reaction_of(BOB, "b", BOB, "👍").is_none());
        assert_eq!(m.removed_of(BOB), ["b"]);

        // The cache remembers it, and an older cache that has the message
        // loses it once the kept messages are read.
        let (back, _) = Mapper::from_snapshot(m.snapshot()).unwrap();
        assert!(back.is_removed(BOB, "b") && back.message(BOB, "b").is_none());
        let mut old = Mapper::new(ME);
        old.put_encrypted(encrypted("b", BOB, "two", 20), false);
        assert_eq!(old.add_removed(BOB, vec!["b".into(), "x".into()]), ["b"]);
        assert!(old.message(BOB, "b").is_none());

        // A deleted chat starts over.
        m.remove_thread(BOB);
        assert!(!m.is_removed(BOB, "b"));
    }

    #[test]
    fn a_history_page_takes_back_removed_reactions() {
        let mut m = Mapper::new(ME);
        let mut t = photo_page("https://pic/a", "77");
        t.ls_upsert_reaction.push(LsUpsertReaction {
            thread_key: GROUP,
            message_id: "mid.1".into(),
            actor_id: BOB,
            reaction: "👍".into(),
            ..Default::default()
        });
        m.apply(&t);
        assert_eq!(m.message(GROUP, "mid.1").unwrap().reactions.len(), 1);
        m.apply(&photo_page("https://pic/a", "77"));
        assert!(m.message(GROUP, "mid.1").unwrap().reactions.is_empty());
    }

    #[test]
    fn a_message_not_there_yet_is_no_reference_for_paging() {
        let mut m = Mapper::new(ME);
        let mut t = LsTable::default();
        t.ls_upsert_reaction.push(LsUpsertReaction {
            thread_key: GROUP,
            message_id: "mid.9".into(),
            actor_id: BOB,
            reaction: "👍".into(),
            ..Default::default()
        });
        m.apply(&t);
        assert!(!m.has_messages(GROUP) && m.needs_newest(GROUP));
        assert!(m.oldest_message(GROUP).is_none());
    }

    #[test]
    fn a_photo_or_our_own_message_makes_the_preview() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        m.apply(&photo_page("https://pic/a", "77"));
        assert_eq!(m.thread(GROUP).unwrap().snippet, "Photo");
        let mut t = LsTable::default();
        t.ls_insert_message
            .push(message(GROUP, "mid.2", ME, "mine", 30));
        m.apply(&t);
        assert_eq!(m.thread(GROUP).unwrap().snippet, "You: mine");
        // Messenger's own preview in the same table stays.
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "Team", 40, 30);
        t.ls_insert_message
            .push(message(GROUP, "mid.3", BOB, "hey", 40));
        m.apply(&t);
        assert_eq!(m.thread(GROUP).unwrap().snippet, "snip");
    }

    #[test]
    fn reading_on_another_device_reaches_this_one() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 20, 10));
        let mut t = LsTable::default();
        t.ls_mark_thread_read_v2.push(LsMarkThreadReadV2 {
            thread_key: BOB,
            last_read_watermark_timestamp_ms: 20,
            ..Default::default()
        });
        assert!(!threads_of(&m.apply(&t))[0].unread);
        // Marked unread here, then read further there.
        m.mark_unread(BOB);
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 20, 20));
        assert!(m.thread(BOB).unwrap().unread, "nothing new was read");
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 30, 30));
        assert!(!m.thread(BOB).unwrap().unread);
    }

    #[test]
    fn a_delete_beside_a_new_row_or_of_the_facebook_side_keeps_the_chat() {
        const FB: i64 = 777_000;
        let mut m = Mapper::new(ME);
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "Team", 20, 10);
        t.ls_delete_thread.push(LsDeleteThread {
            thread_key: GROUP,
            ..Default::default()
        });
        assert!(removed(&m.apply(&t)).is_empty());
        assert!(m.thread(GROUP).is_some());

        // Bob's encrypted chat, whose old Facebook thread is deleted.
        let mut t = thread(FB, ThreadType::ONE_TO_ONE, "", 50, 10);
        t.ls_verify_hybrid_thread_exists
            .push(LsVerifyHybridThreadExists {
                thread_key: FB,
                thread_jid: BOB,
                thread_type: ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE,
                ..Default::default()
            });
        m.apply(&t);
        let mut t = LsTable::default();
        t.ls_delete_thread.push(LsDeleteThread {
            thread_key: FB,
            ..Default::default()
        });
        assert!(removed(&m.apply(&t)).is_empty());
        // Deleted on another device.
        let mut t = LsTable::default();
        for thread_key in [FB, GROUP] {
            t.ls_delete_partial_thread.push(LsDeletePartialThread {
                thread_key,
                ..Default::default()
            });
        }
        let mut gone = removed(&m.apply(&t));
        gone.sort_unstable();
        assert_eq!(gone, [BOB, GROUP]);
        // A row that comes back under the Facebook key is still encrypted.
        m.apply(&thread(FB, ThreadType::ONE_TO_ONE, "", 60, 10));
        assert!(m.thread(FB).is_none() && m.thread(BOB).unwrap().encrypted);
    }

    #[test]
    fn groups_we_left_go_away() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        let mut t = LsTable::default();
        t.ls_remove_participant_from_thread
            .push(LsRemoveParticipantFromThread {
                thread_key: GROUP,
                participant_id: ME,
                ..Default::default()
            });
        assert_eq!(removed(&m.apply(&t)), [GROUP]);
        // The sync at the next start still names it.
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10);
        t.ls_delete_then_insert_thread[0].cannot_reply_reason = NOT_SUBSCRIBED.into();
        t.ls_insert_message
            .push(message(GROUP, "mid.1", BOB, "bye", 10));
        let ev = m.apply(&t);
        assert!(threads_of(&ev).is_empty() && messages_of(&ev).is_empty());
        assert!(m.thread(GROUP).is_none());
    }

    #[test]
    fn chats_named_without_their_row_are_asked_for() {
        const CAROL: i64 = 300;
        const DAN: i64 = 400;
        let mut m = Mapper::new(ME);
        let mut t = LsTable::default();
        for (thread_key, folder) in [(BOB, "inbox"), (CAROL, FOLDER_PENDING), (DAN, FOLDER_SPAM)] {
            t.ls_verify_thread_exists.push(LsVerifyThreadExists {
                thread_key,
                thread_type: ThreadType::ONE_TO_ONE,
                folder_name: folder.into(),
                ..Default::default()
            });
            t.ls_insert_message.push(message(
                thread_key,
                &format!("mid.{thread_key}"),
                thread_key,
                "hi",
                20,
            ));
        }
        let ev = m.apply(&t);
        assert_eq!(m.take_thread_fetches(), [BOB, CAROL]);
        let list = threads_of(&ev);
        assert_eq!(list.len(), 2);
        assert!(
            list.iter().all(|t| t.request == (t.key == CAROL)),
            "a message request does not notify: {list:?}"
        );
        assert!(messages_of(&ev).iter().all(|m| m.thread != DAN));
        // Known now: not asked for again.
        m.apply(&t);
        assert!(m.take_thread_fetches().is_empty());
    }

    #[test]
    fn only_one_to_one_chats_moved_to_encryption_become_encrypted() {
        let cutover = |key, ty| {
            let mut t = thread(key, ty, "", 20, 10);
            t.ls_delete_then_insert_thread[0].folder_name = FOLDER_E2EE_CUTOVER.into();
            t
        };
        let moved = |thread_key| {
            let mut t = LsTable::default();
            t.ls_move_thread_to_e2ee_cutover_folder
                .push(LsMoveThreadToE2eeCutoverFolder {
                    thread_key,
                    ..Default::default()
                });
            t
        };
        // By its folder.
        let mut m = Mapper::new(ME);
        m.apply(&cutover(BOB, ThreadType::ONE_TO_ONE));
        assert_eq!(m.thread_kind(BOB), Some((15, false)));
        assert!(m.thread(BOB).unwrap().encrypted);
        m.apply(&cutover(GROUP, ThreadType::GROUP_THREAD));
        assert_eq!(m.thread_kind(GROUP), Some((2, true)));
        assert!(!m.thread(GROUP).unwrap().encrypted);
        // By a move, on its own or beside the row.
        let mut m = Mapper::new(ME);
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 20, 10));
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 20, 10));
        assert!(!m.thread(BOB).unwrap().encrypted);
        assert!(threads_of(&m.apply(&moved(BOB)))[0].encrypted);
        assert!(m.apply(&moved(GROUP)).is_empty());
        assert!(!m.thread(GROUP).unwrap().encrypted);
        // The plain row that comes later does not take it back.
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 30, 10));
        assert!(m.thread(BOB).unwrap().encrypted);
        // Any other folder leaves a plain chat plain.
        let mut t = thread(300, ThreadType::ONE_TO_ONE, "", 20, 10);
        t.ls_delete_then_insert_thread[0].folder_name = "inbox".into();
        m.apply(&t);
        assert!(!m.thread(300).unwrap().encrypted);
    }

    #[test]
    fn the_old_side_of_an_encrypted_chat_changes_neither_time_nor_preview() {
        let mut m = Mapper::new(ME);
        m.put_encrypted(encrypted("e1", BOB, "new one", 100), false);
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 20, 20);
        t.ls_delete_then_insert_thread[0].folder_name = FOLDER_E2EE_CUTOVER.into();
        m.apply(&t);
        let th = m.thread(BOB).unwrap();
        assert_eq!((th.snippet.as_str(), th.last_activity_ms), ("new one", 100));
        assert!(th.encrypted && th.unread);
        // Its own row has no preview: ours stays.
        let mut t = thread(BOB, ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE, "", 100, 100);
        t.ls_delete_then_insert_thread[0].snippet.clear();
        t.ls_update_thread_snippet.push(LsUpdateThreadSnippet {
            thread_key: BOB,
            ..Default::default()
        });
        m.apply(&t);
        assert_eq!(m.thread(BOB).unwrap().snippet, "new one");
    }

    #[test]
    fn a_chat_that_gets_its_encrypted_key_keeps_its_draft() {
        const FB: i64 = 777_000;
        let mut m = Mapper::new(ME);
        m.apply(&thread(FB, ThreadType::ONE_TO_ONE, "", 10, 10));
        m.set_draft(FB, "to be sent".into());
        let mut t = LsTable::default();
        t.ls_verify_hybrid_thread_exists
            .push(LsVerifyHybridThreadExists {
                thread_key: FB,
                thread_jid: BOB,
                ..Default::default()
            });
        m.apply(&t);
        assert_eq!(m.drafts.get(&BOB).map(String::as_str), Some("to be sent"));
        assert!(!m.drafts.contains_key(&FB));
    }

    #[test]
    fn encrypted_messages_in_spam_are_kept_but_not_shown() {
        let mut m = Mapper::new(ME);
        m.put_encrypted(encrypted("e1", BOB, "hi", 10), false);
        let ty = ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE;
        let mut t = thread(BOB, ty, "", 10, 10);
        t.ls_delete_then_insert_thread[0].folder_name = FOLDER_SPAM.into();
        m.apply(&t);
        assert!(
            m.put_encrypted(encrypted("e2", BOB, "buy", 20), false)
                .is_empty()
        );
        assert!(m.apply(&LsTable::default()).is_empty());
        assert!(m.thread(BOB).is_none());
        assert_eq!(
            m.messages_of(BOB).len(),
            2,
            "their file is written from here"
        );
        // Not spam after all.
        assert_eq!(messages_of(&m.apply(&thread(BOB, ty, "", 20, 10))).len(), 2);
        // A chat we start ourselves is not spam either.
        m.apply(&t);
        let bob = Person {
            id: BOB,
            name: "Bob".into(),
            picture_url: None,
            detail: String::new(),
        };
        m.start_chat(&bob, true, 30);
        assert!(
            !m.put_encrypted(encrypted("e3", BOB, "ok", 40), false)
                .is_empty()
        );
    }

    #[test]
    fn requests_accepted_elsewhere_and_group_pictures_show() {
        let mut m = Mapper::new(ME);
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 10, 10);
        t.ls_delete_then_insert_thread[0].folder_name = FOLDER_PENDING.into();
        m.apply(&t);
        // Beside a row, the row's folder says it.
        t.ls_delete_message_request.push(LsDeleteMessageRequest {
            thread_key: BOB,
            ..Default::default()
        });
        m.apply(&t);
        assert!(m.thread(BOB).unwrap().request);
        t.ls_delete_then_insert_thread.clear();
        assert!(!threads_of(&m.apply(&t))[0].request);
        let mut t = LsTable::default();
        t.ls_delete_then_insert_message_request
            .push(LsDeleteThenInsertMessageRequest {
                thread_key: BOB,
                message_request_status: 1,
                ..Default::default()
            });
        assert!(threads_of(&m.apply(&t))[0].request);

        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        let mut t = LsTable::default();
        for thread_key in [GROUP, BOB] {
            t.ls_set_thread_image_url.push(LsSetThreadImageUrl {
                thread_key,
                image_url: "https://pic/new".into(),
                ..Default::default()
            });
        }
        let list = threads_of(&m.apply(&t));
        assert_eq!(list.len(), 1, "only groups have one");
        assert_eq!(list[0].picture_url.as_deref(), Some("https://pic/new"));
    }

    #[test]
    fn member_lists_get_names_that_arrive_later() {
        let receipts = |ev: &[UiEvent]| -> Vec<ReadReceipt> {
            ev.iter()
                .filter_map(|e| match e {
                    UiEvent::ReadReceipts { receipts, .. } => Some(receipts.clone()),
                    _ => None,
                })
                .flatten()
                .collect()
        };
        let mut m = Mapper::new(ME);
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10);
        t.ls_add_participant_id_to_group_thread
            .push(LsAddParticipantIdToGroupThread {
                thread_key: GROUP,
                contact_id: BOB,
                ..Default::default()
            });
        assert_eq!(receipts(&m.apply(&t))[0].name, "");
        let mut t = LsTable::default();
        t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
        assert_eq!(receipts(&m.apply(&t))[0].name, "Bob");
        assert!(receipts(&m.apply(&t)).is_empty(), "nothing new");
        // From the cache too, for a chat without messages.
        let (_, ev) = Mapper::from_snapshot(m.snapshot()).unwrap();
        assert_eq!(receipts(&ev)[0].name, "Bob");
    }

    #[test]
    fn a_failed_load_keeps_the_cached_messages() {
        let (mut m, _) = Mapper::from_snapshot(cached_world().snapshot()).unwrap();
        m.expect_newest(BOB);
        m.newest_failed(BOB);
        let mut t = LsTable::default();
        t.ls_insert_message
            .push(message(BOB, "m50", BOB, "new", 500));
        m.apply(&t);
        assert!(m.message(BOB, "m10").is_some() && m.needs_newest(BOB));
    }

    #[test]
    fn one_to_one_chats_take_the_contact_name_and_picture() {
        let mut m = Mapper::new(ME);
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 10, 5);
        t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
        let list = threads_of(&m.apply(&t));
        assert_eq!(list.len(), 1);
        let th = &list[0];
        assert_eq!(th.name, "Bob");
        assert_eq!(th.picture_url.as_deref(), Some("https://pic/200"));
        assert!(!th.is_group && !th.encrypted);
        assert!(th.unread, "activity after the read watermark");
    }

    #[test]
    fn contact_arriving_after_the_thread_renames_it() {
        let mut m = Mapper::new(ME);
        let first = threads_of(&m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 10, 10)));
        assert_eq!(first[0].name, "");
        assert!(!first[0].unread);
        let mut t = LsTable::default();
        t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
        let list = threads_of(&m.apply(&t));
        assert_eq!(list[0].name, "Bob");
        assert_eq!(m.contact_name(BOB), Some("Bob"));
    }

    #[test]
    fn groups_keep_their_own_name_and_e2ee_chats_are_flagged() {
        let mut m = Mapper::new(ME);
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "Team", 20, 0);
        t.ls_delete_then_insert_thread.push(
            thread(BOB, ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE, "", 30, 30)
                .ls_delete_then_insert_thread[0]
                .clone(),
        );
        t.ls_verify_contact_row_exists
            .push(contact(GROUP, "Not the group"));
        let list = threads_of(&m.apply(&t));
        // Newest first.
        assert_eq!(list.iter().map(|t| t.key).collect::<Vec<_>>(), [BOB, GROUP]);
        assert!(list[0].encrypted && !list[0].is_group);
        assert_eq!(list[1].name, "Team");
        assert!(list[1].is_group && !list[1].encrypted);
    }

    #[test]
    fn unnamed_groups_are_named_after_their_members() {
        let mut m = Mapper::new(ME);
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "", 20, 0);
        for (id, first, name) in [(300, "Ngoc", "Ngoc Minh"), (301, "", "Phong")] {
            t.ls_verify_contact_row_exists
                .push(LsVerifyContactRowExists {
                    first_name: first.into(),
                    ..contact(id, name)
                });
        }
        for id in [ME, 300, 301] {
            t.ls_add_participant_id_to_group_thread
                .push(LsAddParticipantIdToGroupThread {
                    thread_key: GROUP,
                    contact_id: id,
                    ..Default::default()
                });
        }
        let list = threads_of(&m.apply(&t));
        assert_eq!(list[0].name, "Ngoc and Phong");

        // A member arriving later renames it; a real name wins.
        let mut t = LsTable::default();
        t.ls_add_participant_id_to_group_thread
            .push(LsAddParticipantIdToGroupThread {
                thread_key: GROUP,
                contact_id: 302,
                ..Default::default()
            });
        t.ls_verify_contact_participant_exist
            .push(LsVerifyContactParticipantExist {
                contact_id: 302,
                thread_key: GROUP,
                name: "Anna".into(),
                ..Default::default()
            });
        assert_eq!(threads_of(&m.apply(&t))[0].name, "Anna, Ngoc and Phong");
        let mut t = LsTable::default();
        t.ls_add_participant_id_to_group_thread
            .push(LsAddParticipantIdToGroupThread {
                thread_key: GROUP,
                contact_id: 303,
                ..Default::default()
            });
        t.ls_verify_contact_row_exists.push(contact(303, "Zoe"));
        assert_eq!(threads_of(&m.apply(&t))[0].name, "Anna, Ngoc and 2 others");
        let mut t = LsTable::default();
        t.ls_sync_update_thread_name.push(LsSyncUpdateThreadName {
            thread_key: GROUP,
            thread_name: "Team".into(),
            ..Default::default()
        });
        assert_eq!(threads_of(&m.apply(&t))[0].name, "Team");
    }

    #[test]
    fn encrypted_groups_are_named_after_senders_and_unknown_people_are_asked_once() {
        let mut m = Mapper::new(ME);
        let msg = |id: &str, from: i64, ts: i64| ChatMessage {
            id: id.into(),
            thread: GROUP,
            sender_id: from,
            text: "hi".into(),
            timestamp_ms: ts,
            ..Default::default()
        };
        let evs = m.put_encrypted(msg("a", 300, 10), true);
        assert_eq!(threads_of(&evs)[0].name, "");
        m.put_encrypted(msg("b", 301, 11), true);
        assert_eq!(m.take_unknown_people(), [300, 301]);
        assert!(m.take_unknown_people().is_empty());

        // The asked contacts arrive: the chat and the messages get names.
        let mut t = LsTable::default();
        t.ls_delete_then_insert_contact
            .push(LsDeleteThenInsertContact {
                id: 300,
                name: "Ngoc Minh".into(),
                first_name: "Ngoc".into(),
                ..Default::default()
            });
        let evs = m.apply(&t);
        assert_eq!(threads_of(&evs)[0].name, "Ngoc");
        let msgs = messages_of(&evs);
        assert_eq!(msgs.len(), 1);
        assert_eq!(
            (msgs[0].id.as_str(), msgs[0].sender_name.as_str()),
            ("a", "Ngoc Minh")
        );
    }

    #[test]
    fn hybrid_chats_are_shown_under_their_own_key() {
        const FB: i64 = 777_000;
        let mut m = Mapper::new(ME);
        // The chat list names Bob's encrypted chat by a Facebook thread key,
        // with a plain one-to-one type; the mapping says it is Bob's.
        let mut t = thread(FB, ThreadType::ONE_TO_ONE, "", 50, 10);
        t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
        t.ls_verify_hybrid_thread_exists
            .push(LsVerifyHybridThreadExists {
                thread_key: FB,
                thread_jid: BOB,
                thread_type: ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE,
                ..Default::default()
            });
        t.ls_insert_message.push(message(FB, "m1", BOB, "hi", 50));
        let evs = m.apply(&t);
        let list = threads_of(&evs);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].key, BOB);
        assert_eq!(list[0].name, "Bob");
        assert!(list[0].encrypted && !list[0].is_group);
        assert!(m.thread(FB).is_none());
        assert_eq!(messages_of(&evs)[0].thread, BOB);
        // Later rows under the Facebook key keep going to Bob's chat, still encrypted.
        let evs = m.apply(&thread(FB, ThreadType::ONE_TO_ONE, "", 60, 10));
        assert_eq!(threads_of(&evs)[0].key, BOB);
        assert!(m.thread(BOB).unwrap().encrypted);
        assert_eq!(m.thread_kind(BOB), Some((15, false)));

        // A mapping that arrives after the row moves it.
        const FB2: i64 = 888_000;
        const CAROL: i64 = 300;
        m.apply(&thread(FB2, ThreadType::ONE_TO_ONE, "", 70, 10));
        assert!(m.thread(FB2).is_some());
        let mut t = LsTable::default();
        t.ls_update_thread_authority_and_mapping_with_otid_from_jid
            .push(LsUpdateThreadAuthorityAndMappingWithOtidFromJid {
                thread_jid: CAROL,
                thread_key: FB2,
                ..Default::default()
            });
        let evs = m.apply(&t);
        assert!(evs.iter().any(|e| matches!(e, UiEvent::ThreadRemoved(FB2))));
        assert_eq!(threads_of(&evs)[0].key, CAROL);
        assert_eq!(m.thread_kind(CAROL), Some((15, false)));
        assert!(m.thread(FB2).is_none());
    }

    #[test]
    fn a_chat_becomes_encrypted_when_encrypted_messages_arrive() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 10, 10));
        assert!(!m.thread(BOB).unwrap().encrypted);
        let evs = m.put_encrypted(
            ChatMessage {
                id: "e1".into(),
                thread: BOB,
                sender_id: BOB,
                text: "secret".into(),
                timestamp_ms: 5,
                ..Default::default()
            },
            false,
        );
        assert!(threads_of(&evs)[0].encrypted);
        assert_eq!(m.thread_kind(BOB), Some((15, false)));
        // The chat list's row does not make it unencrypted again.
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 20, 10));
        assert!(m.thread(BOB).unwrap().encrypted);
    }

    #[test]
    fn restored_messages_give_encrypted_chats_a_preview() {
        let mut m = Mapper::new(ME);
        // Encrypted chats come with no preview, and a time newer than the backup.
        let mut t = thread(BOB, ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE, "", 100, 100);
        t.ls_delete_then_insert_thread[0].snippet.clear();
        m.apply(&t);
        let msg = |id: &str, text: &str, ts: i64| ChatMessage {
            id: id.into(),
            thread: BOB,
            sender_id: BOB,
            text: text.into(),
            timestamp_ms: ts,
            ..Default::default()
        };
        let evs = m.put_encrypted(msg("b", "newer", 50), false);
        let row = &threads_of(&evs)[0];
        assert_eq!(row.snippet, "newer");
        assert_eq!((row.last_activity_ms, row.unread), (100, false));
        // An older one does not replace it; nothing changes, so no update.
        let evs = m.put_encrypted(msg("a", "older", 40), false);
        assert!(threads_of(&evs).is_empty());
        assert_eq!(m.thread(BOB).unwrap().snippet, "newer");
        // The thread row again, still without a preview, keeps ours.
        m.apply(&t);
        assert_eq!(m.thread(BOB).unwrap().snippet, "newer");
        // A preview from the server wins.
        m.apply(&thread(
            BOB,
            ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE,
            "",
            100,
            100,
        ));
        m.put_encrypted(msg("c", "newest restored", 60), false);
        assert_eq!(m.thread(BOB).unwrap().snippet, "snip");
        assert_eq!(m.encrypted_threads(), [BOB]);
    }

    #[test]
    fn messages_update_the_chat_list_and_mark_our_own_as_read() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        let mut t = LsTable::default();
        t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
        t.ls_insert_message
            .push(message(GROUP, "mid.1", BOB, "hello", 20));
        let ev = m.apply(&t);
        let th = &threads_of(&ev)[0];
        assert_eq!(
            (th.snippet.as_str(), th.last_activity_ms, th.unread),
            ("hello", 20, true)
        );
        let msgs = messages_of(&ev);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].sender_name, "Bob");
        assert!(!msgs[0].outgoing);

        // Our own message (from another device) moves the read watermark too.
        let mut t = LsTable::default();
        t.ls_insert_message
            .push(message(GROUP, "mid.2", ME, "hi", 30));
        let ev = m.apply(&t);
        let th = &threads_of(&ev)[0];
        assert!(!th.unread);
        let msgs = messages_of(&ev);
        assert_eq!(msgs[0].sender_name, "You");
        assert!(msgs[0].outgoing);

        // Marked read elsewhere.
        m.apply(&{
            let mut t = LsTable::default();
            t.ls_insert_message
                .push(message(GROUP, "mid.3", BOB, "again", 40));
            t
        });
        assert!(m.thread(GROUP).unwrap().unread);
        let mut t = LsTable::default();
        t.ls_mark_thread_read.push(LsMarkThreadRead {
            thread_key: GROUP,
            last_read_watermark_timestamp_ms: 40,
            ..Default::default()
        });
        m.apply(&t);
        assert!(!m.thread(GROUP).unwrap().unread);
    }

    #[test]
    fn pending_message_is_replaced_or_marked_failed() {
        let mut m = Mapper::new(ME);
        let p = m.pending_message(GROUP, "7000", "hi", None);
        assert!(p.pending && p.outgoing && p.id == "7000");
        assert!(m.has_messages(GROUP));
        // Not a paging reference while pending.
        assert_eq!(m.oldest_message(GROUP), None);

        // The server echo carries the otid and the real id.
        let mut t = LsTable::default();
        let mut echo = message(GROUP, "mid.$real", ME, "hi", 50);
        echo.offline_threading_id = "7000".into();
        t.ls_insert_message.push(echo);
        let msgs = messages_of(&m.apply(&t));
        assert_eq!(msgs[0].otid.as_deref(), Some("7000"));
        m.resolve_pending(GROUP, "7000", &Ok("mid.$real".into()));
        assert_eq!(m.oldest_message(GROUP), Some((50, "mid.$real".into())));
        assert_eq!(m.messages[&GROUP].len(), 1);

        m.pending_message(GROUP, "7001", "lost", None);
        m.resolve_pending(GROUP, "7001", &Err("no network".into()));
        let failed = &m.messages[&GROUP]["7001"];
        assert!(failed.failed && !failed.pending);
    }

    #[test]
    fn attachments_join_their_message_in_any_order() {
        let mut m = Mapper::new(ME);
        // The attachment row comes first, the message row in a later table.
        let mut t = LsTable::default();
        t.ls_insert_blob_attachment.push(LsInsertBlobAttachment {
            thread_key: GROUP,
            message_id: "mid.p".into(),
            attachment_type: AttachmentType::IMAGE,
            preview_url: "https://img/p.jpg".into(),
            ..Default::default()
        });
        // No timestamp yet: not shown.
        assert!(messages_of(&m.apply(&t)).is_empty());

        let mut t = LsTable::default();
        t.ls_insert_message
            .push(message(GROUP, "mid.p", BOB, "", 60));
        t.ls_insert_blob_attachment.push(LsInsertBlobAttachment {
            thread_key: GROUP,
            message_id: "mid.p".into(),
            attachment_type: AttachmentType::VIDEO,
            filename: "clip.mp4".into(),
            playable_url: "https://vid/clip.mp4".into(),
            preview_url: "https://vid/thumb.jpg".into(),
            preview_width: 1280,
            preview_height: 720,
            playable_duration_ms: 14_000,
            ..Default::default()
        });
        let msgs = messages_of(&m.apply(&t));
        assert_eq!(msgs.len(), 1);
        let a = &msgs[0].attachments;
        assert_eq!(a.len(), 2);
        assert_eq!(
            (a[0].kind, a[0].title.as_str()),
            (AttachmentKind::Image, "Photo")
        );
        assert_eq!(a[0].url.as_deref(), Some("https://img/p.jpg"));
        assert_eq!(
            (a[1].kind, a[1].title.as_str()),
            (AttachmentKind::Video, "clip.mp4")
        );
        // Videos: the file to play, plus a thumbnail and its size for the tile.
        assert_eq!(a[1].url.as_deref(), Some("https://vid/clip.mp4"));
        assert_eq!(a[1].preview_url.as_deref(), Some("https://vid/thumb.jpg"));
        assert_eq!(
            (a[1].width, a[1].height, a[1].duration_ms),
            (1280, 720, 14_000)
        );
        // Photos: the picture itself is the preview.
        assert_eq!(a[0].preview_url.as_deref(), Some("https://img/p.jpg"));
    }

    #[test]
    fn voice_messages_keep_their_audio_and_length() {
        let mut m = Mapper::new(ME);
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10);
        t.ls_insert_message
            .push(message(GROUP, "mid.v", BOB, "", 60));
        t.ls_insert_blob_attachment.push(LsInsertBlobAttachment {
            thread_key: GROUP,
            message_id: "mid.v".into(),
            attachment_type: AttachmentType::AUDIO,
            filename: "audioclip-1734240000000-4520.mp4".into(),
            playable_url: "https://cdn/audioclip.mp4".into(),
            playable_duration_ms: 4520,
            ..Default::default()
        });
        let msgs = messages_of(&m.apply(&t));
        let a = &msgs[0].attachments[0];
        assert_eq!(a.kind, AttachmentKind::Audio);
        assert_eq!(a.url.as_deref(), Some("https://cdn/audioclip.mp4"));
        assert_eq!(a.duration_ms, 4520);
        // Nothing to draw: the chat shows a player instead.
        assert_eq!(a.preview_source(), None);
    }

    #[test]
    fn replies_reactions_edits_and_unsends() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        let mut t = LsTable::default();
        t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
        t.ls_insert_message
            .push(message(GROUP, "mid.1", BOB, "lunch?", 20));
        // Our reply, quoting Bob, arriving before its quoted text is known.
        let mut reply = message(GROUP, "mid.2", ME, "yes!", 30);
        reply.reply_source_id = "mid.1".into();
        reply.reply_to_user_id = BOB;
        t.ls_insert_message.push(reply);
        // A reaction to a message we don't have yet waits for it.
        t.ls_upsert_reaction.push(LsUpsertReaction {
            thread_key: GROUP,
            message_id: "mid.3".into(),
            actor_id: BOB,
            reaction: "\u{2764}".into(),
            ..Default::default()
        });
        let ev = m.apply(&t);
        let msgs = messages_of(&ev);
        assert_eq!(msgs.len(), 2, "the reaction placeholder is not shown");
        let r = msgs[1].reply_to.as_ref().unwrap();
        assert_eq!(
            (
                r.message_id.as_str(),
                r.sender_name.as_str(),
                r.text.as_str()
            ),
            ("mid.1", "Bob", "lunch?")
        );
        assert_eq!(m.reply_preview(GROUP, "mid.2").unwrap().sender_name, "You");

        let mut t = LsTable::default();
        t.ls_insert_message
            .push(message(GROUP, "mid.3", ME, "see you", 40));
        let ev = m.apply(&t);
        let msgs = messages_of(&ev);
        assert_eq!(msgs[0].reactions.len(), 1);
        assert_eq!(msgs[0].reactions[0].actor_name, "Bob");

        // Bob changes his reaction, then we react, then Bob removes his.
        let mut t = LsTable::default();
        t.ls_upsert_reaction.push(LsUpsertReaction {
            thread_key: GROUP,
            message_id: "mid.3".into(),
            actor_id: BOB,
            reaction: "\u{1f606}".into(),
            ..Default::default()
        });
        m.apply(&t);
        let after = m.set_my_reaction(GROUP, "mid.3", "\u{1f44d}").unwrap();
        assert_eq!(after.reactions.len(), 2);
        assert_eq!(m.my_reaction(GROUP, "mid.3").as_deref(), Some("\u{1f44d}"));
        let mut t = LsTable::default();
        t.ls_delete_reaction.push(LsDeleteReaction {
            thread_key: GROUP,
            message_id: "mid.3".into(),
            actor_id: BOB,
            ..Default::default()
        });
        let ev = m.apply(&t);
        let r = &messages_of(&ev)[0].reactions;
        assert_eq!((r.len(), r[0].actor_id), (1, ME));

        // An edit names only the message.
        let mut t = LsTable::default();
        t.ls_edit_message.push(LsEditMessage {
            message_id: "mid.3".into(),
            text: "see you at 12".into(),
            edit_count: 1,
            ..Default::default()
        });
        let ev = m.apply(&t);
        let e = &messages_of(&ev)[0];
        assert_eq!((e.text.as_str(), e.edited), ("see you at 12", true));

        // An unsend: the message stays as an empty placeholder.
        let mut t = LsTable::default();
        t.ls_delete_then_insert_message
            .push(LsDeleteThenInsertMessage {
                thread_key: GROUP,
                message_id: "mid.3".into(),
                sender_id: ME,
                timestamp_ms: 40,
                is_unsent: true,
                ..Default::default()
            });
        let ev = m.apply(&t);
        let u = &messages_of(&ev)[0];
        assert!(u.unsent && u.text.is_empty() && !u.edited);
        assert_eq!(
            m.reply_preview(GROUP, "mid.3").unwrap().text,
            "Unsent message"
        );
        assert_eq!(threads_of(&ev)[0].snippet, "You unsent a message");

        // Optimistic changes can be undone.
        let (before, after) = m
            .update_message(GROUP, "mid.2", |x| x.text = "changed".into())
            .unwrap();
        assert_eq!(
            (before.text.as_str(), after.text.as_str()),
            ("yes!", "changed")
        );
        assert_eq!(m.restore(before).text, "yes!");
        assert_eq!(m.message(GROUP, "mid.2").unwrap().text, "yes!");
    }

    #[test]
    fn read_receipts_and_typing() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        let mut t = LsTable::default();
        t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
        for (who, w) in [(ME, 50), (BOB, 30), (300, 0)] {
            t.ls_add_participant_id_to_group_thread
                .push(LsAddParticipantIdToGroupThread {
                    thread_key: GROUP,
                    contact_id: who,
                    read_watermark_timestamp_ms: w,
                    ..Default::default()
                });
        }
        let ev = m.apply(&t);
        let receipts = ev
            .iter()
            .find_map(|e| match e {
                UiEvent::ReadReceipts { thread, receipts } if *thread == GROUP => {
                    Some(receipts.clone())
                }
                _ => None,
            })
            .expect("receipts");
        // Not us; people who have read nothing come last, with no read position.
        assert_eq!(receipts.len(), 2);
        assert_eq!(
            (receipts[0].name.as_str(), receipts[0].watermark_ms),
            ("Bob", 30)
        );
        assert_eq!((receipts[1].user_id, receipts[1].watermark_ms), (300, 0));

        let mut t = LsTable::default();
        t.ls_update_read_receipt.push(LsUpdateReadReceipt {
            thread_key: GROUP,
            contact_id: BOB,
            read_watermark_timestamp_ms: 60,
            ..Default::default()
        });
        // An older receipt changes nothing.
        t.ls_update_read_receipt.push(LsUpdateReadReceipt {
            thread_key: GROUP,
            contact_id: BOB,
            read_watermark_timestamp_ms: 20,
            ..Default::default()
        });
        t.ls_update_typing_indicator.push(LsUpdateTypingIndicator {
            thread_key: GROUP,
            sender_id: BOB,
            is_typing: true,
            ..Default::default()
        });
        t.ls_update_typing_indicator.push(LsUpdateTypingIndicator {
            thread_key: GROUP,
            sender_id: ME,
            is_typing: true,
            ..Default::default()
        });
        let ev = m.apply(&t);
        assert!(ev.iter().any(|e| matches!(
            e,
            UiEvent::ReadReceipts { receipts, .. } if receipts[0].watermark_ms == 60
        )));
        let typing: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                UiEvent::Typing {
                    user_id,
                    name,
                    typing,
                    ..
                } => Some((*user_id, name.clone(), *typing)),
                _ => None,
            })
            .collect();
        assert_eq!(typing, [(BOB, "Bob".to_string(), true)]);
        assert_eq!(
            m.thread_kind(GROUP),
            Some((i64::from(ThreadType::GROUP_THREAD), true))
        );
    }

    #[test]
    fn deletes_remove_messages_and_threads() {
        let mut m = Mapper::new(ME);
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10);
        t.ls_insert_message
            .push(message(GROUP, "mid.1", BOB, "x", 5));
        m.apply(&t);
        let mut t = LsTable::default();
        t.ls_delete_message.push(LsDeleteMessage {
            thread_key: GROUP,
            message_id: "mid.1".into(),
            ..Default::default()
        });
        let ev = m.apply(&t);
        assert!(matches!(&ev[..], [UiEvent::MessageRemoved { id, .. }] if id == "mid.1"));
        assert!(!m.has_messages(GROUP));

        let mut t = LsTable::default();
        t.ls_delete_thread.push(LsDeleteThread {
            thread_key: GROUP,
            ..Default::default()
        });
        let ev = m.apply(&t);
        assert!(matches!(&ev[..], [UiEvent::ThreadRemoved(GROUP)]));
        assert!(m.thread(GROUP).is_none());
    }

    #[test]
    fn older_history_paging() {
        let mut m = Mapper::new(ME);
        assert!(m.has_more_before(GROUP), "unknown threads may have history");
        m.expect_older(GROUP);
        let mut t = LsTable::default();
        t.ls_insert_message
            .push(message(GROUP, "mid.old", BOB, "old", 1));
        t.ls_update_existing_message_range
            .push(LsUpdateExistingMessageRange {
                thread_key: GROUP,
                ..Default::default()
            });
        let ev = m.apply(&t);
        assert!(
            ev.iter().any(|e| matches!(
                e,
                UiEvent::OlderLoaded {
                    thread: GROUP,
                    has_more: true
                }
            )),
            "{ev:?}"
        );

        // A page that brings nothing ends the history.
        let first = m.expect_older(GROUP);
        let mut t = LsTable::default();
        t.ls_update_existing_message_range
            .push(LsUpdateExistingMessageRange {
                thread_key: GROUP,
                timestamp_ms: 7,
                ..Default::default()
            });
        m.apply(&t);
        assert!(m.has_more_before(GROUP), "about another place in the chat");
        t.ls_update_existing_message_range[0].timestamp_ms = 1;
        m.apply(&t);
        assert!(!m.has_more_before(GROUP));

        // A request that failed reports the current state once; the late end
        // of an earlier one does not.
        let request = m.expect_older(GROUP);
        assert!(m.older_done(GROUP, first).is_none());
        assert!(matches!(
            m.older_done(GROUP, request),
            Some(UiEvent::OlderLoaded {
                has_more: false,
                ..
            })
        ));
        assert!(m.older_done(GROUP, request).is_none());

        // A page can also come as a new range; one of newer messages is not it.
        let mut newer = LsTable::default();
        newer
            .ls_insert_new_message_range
            .push(LsInsertNewMessageRange {
                thread_key: GROUP,
                max_timestamp_ms_template: 50,
                has_more_before: true,
                ..Default::default()
            });
        let mut page = newer.clone();
        page.ls_insert_new_message_range[0].max_timestamp_ms_template = 1;
        m.expect_older(GROUP);
        let done = |ev: &[UiEvent]| ev.iter().any(|e| matches!(e, UiEvent::OlderLoaded { .. }));
        assert!(!done(&m.apply(&newer)));
        assert!(done(&m.apply(&page)));
    }

    #[test]
    fn long_threads_are_trimmed_but_pending_messages_stay() {
        let mut m = Mapper::new(ME);
        m.pending_message(GROUP, "keep", "pending", None);
        // Pending messages are timestamped "now"; make it the oldest on purpose.
        m.messages
            .get_mut(&GROUP)
            .unwrap()
            .get_mut("keep")
            .unwrap()
            .timestamp_ms = 0;
        let mut t = LsTable::default();
        for i in 0..(MAX_MESSAGES_PER_THREAD as i64 + 50) {
            t.ls_insert_message
                .push(message(GROUP, &format!("mid.{i}"), BOB, "x", i + 1));
        }
        m.apply(&t);
        let msgs = &m.messages[&GROUP];
        assert_eq!(msgs.len(), MAX_MESSAGES_PER_THREAD + 1);
        assert!(msgs.contains_key("keep"));
        assert!(!msgs.contains_key("mid.0"));
        // The UI still shows the dropped ones: paging goes on before them.
        assert_eq!(m.oldest_message(GROUP), Some((1, "mid.0".into())));
    }

    #[test]
    fn long_encrypted_chats_are_kept_whole() {
        let mut m = Mapper::new(ME);
        m.put_encrypted(encrypted("e", BOB, "hi", 1), false);
        let many: Vec<ChatMessage> = (0..MAX_MESSAGES_PER_THREAD as i64 + 50)
            .map(|i| encrypted(&format!("e{i}"), BOB, "x", 2 + i))
            .collect();
        m.add_kept(BOB, many);
        m.apply(&LsTable::default());
        assert_eq!(m.messages_of(BOB).len(), MAX_MESSAGES_PER_THREAD + 51);
    }

    #[test]
    fn encrypted_messages_create_their_chat_and_are_kept() {
        let mut m = Mapper::new(ME);
        m.apply(&{
            let mut t = LsTable::default();
            t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
            t
        });
        let msg = |id: &str, from: i64, text: &str, ts: i64| ChatMessage {
            id: id.into(),
            thread: BOB,
            sender_id: from,
            text: text.into(),
            timestamp_ms: ts,
            outgoing: from == ME,
            ..Default::default()
        };
        // A chat the list does not have yet is created, named after the contact.
        let evs = m.put_encrypted(msg("a", BOB, "hi", 10), false);
        let list = threads_of(&evs);
        assert_eq!(list.len(), 1);
        assert!(list[0].encrypted && !list[0].is_group && list[0].unread);
        assert_eq!(
            (list[0].name.as_str(), list[0].snippet.as_str()),
            ("Bob", "hi")
        );
        assert_eq!(messages_of(&evs)[0].sender_name, "Bob");

        // Our pending copy is replaced by the sent one.
        m.pending_message(BOB, "o1", "yo", None);
        let mut sent = msg("b", ME, "yo", 20);
        sent.otid = Some("o1".into());
        let evs = m.put_encrypted(sent, false);
        assert_eq!(threads_of(&evs)[0].snippet, "You: yo");
        assert!(!threads_of(&evs)[0].unread);
        assert!(m.message(BOB, "o1").is_none());
        assert_eq!(
            m.messages_of(BOB)
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );

        // Kept messages from disk fill in without replacing newer copies.
        let added = m.add_kept(
            BOB,
            vec![msg("z", BOB, "old", 1), msg("a", BOB, "stale", 10)],
        );
        assert_eq!(added.len(), 1);
        assert_eq!(m.message(BOB, "a").unwrap().text, "hi");
        assert_eq!(m.messages_of(BOB).len(), 3);
    }

    #[test]
    fn spam_chats_send_nothing_to_the_ui() {
        let mut m = Mapper::new(ME);
        // Shown, then moved to spam with a new message in the same sync.
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 10, 10));
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 20, 10);
        t.ls_delete_then_insert_thread[0].folder_name = FOLDER_SPAM.into();
        t.ls_insert_message
            .push(message(BOB, "s1", BOB, "buy now", 20));
        let events = m.apply(&t);
        assert!(
            matches!(events[..], [UiEvent::ThreadRemoved(BOB)]),
            "{events:?}"
        );
        assert!(m.thread(BOB).is_none() && m.messages_of(BOB).is_empty());

        // Later messages and typing of the spam chat go nowhere.
        let mut t = LsTable::default();
        t.ls_insert_message
            .push(message(BOB, "s2", BOB, "again", 30));
        t.ls_update_typing_indicator.push(LsUpdateTypingIndicator {
            thread_key: BOB,
            sender_id: BOB,
            is_typing: true,
            ..Default::default()
        });
        assert!(m.apply(&t).is_empty());

        // Moved back to the inbox: shown again.
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 40, 10);
        t.ls_insert_message
            .push(message(BOB, "s3", BOB, "hello", 40));
        let events = m.apply(&t);
        assert_eq!(threads_of(&events).len(), 1);
        assert_eq!(messages_of(&events).len(), 1);
    }

    #[test]
    fn encrypted_receipts_and_reading() {
        let mut m = Mapper::new(ME);
        let msg = |id: &str, ts: i64| ChatMessage {
            id: id.into(),
            thread: BOB,
            sender_id: BOB,
            timestamp_ms: ts,
            ..Default::default()
        };
        m.put_encrypted(msg("a", 10), false);
        m.put_encrypted(msg("b", 20), false);
        assert_eq!(
            m.unread_from_others(BOB),
            [(BOB, "a".to_string()), (BOB, "b".to_string())]
        );
        let Some(UiEvent::ThreadsUpserted(list)) = m.mark_read(BOB, 20) else {
            panic!("the chat should change");
        };
        assert!(!list[0].unread);
        assert!(m.unread_from_others(BOB).is_empty());
        assert!(m.mark_read(BOB, 20).is_none());

        // Read here only (a message request): up to the last message.
        m.put_encrypted(msg("c", 25), false);
        assert!(m.thread(BOB).unwrap().unread);
        assert!(m.read_here(BOB).is_some());
        assert!(!m.thread(BOB).unwrap().unread);
        assert!(m.read_here(BOB).is_none());

        // Bob read our messages; an older receipt changes nothing.
        let Some(UiEvent::ReadReceipts { receipts, .. }) = m.read_by(BOB, BOB, 30) else {
            panic!("expected receipts");
        };
        assert_eq!(receipts[0].watermark_ms, 30);
        assert!(m.read_by(BOB, BOB, 25).is_none());

        // Someone else's reaction.
        let r = m.set_reaction_of(BOB, "a", BOB, "😮").unwrap();
        assert_eq!(r.reactions[0].actor_id, BOB);
        assert!(
            m.set_reaction_of(BOB, "a", BOB, "")
                .unwrap()
                .reactions
                .is_empty()
        );
    }

    /// A Mapper with Bob's chat, its 50 messages, and an encrypted chat.
    fn cached_world() -> Mapper {
        let mut m = Mapper::new(ME);
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 1_000, 1_000);
        t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
        for i in 0..50 {
            t.ls_insert_message.push(message(
                BOB,
                &format!("m{i}"),
                BOB,
                &format!("hi {i}"),
                100 + i,
            ));
        }
        m.apply(&t);
        m.put_encrypted(
            ChatMessage {
                id: "e1".into(),
                thread: 300,
                sender_id: 300,
                text: "secret".into(),
                timestamp_ms: 2_000,
                ..Default::default()
            },
            false,
        );
        m
    }

    fn through_disk(m: &Mapper) -> Snapshot {
        let json = serde_json::to_string(&m.snapshot().with_name("Me Myself")).unwrap();
        serde_json::from_str(&json).unwrap()
    }

    #[test]
    fn the_cache_brings_back_chats_names_and_the_newest_messages() {
        let m = cached_world();
        let snap = through_disk(&m);
        assert_eq!((snap.me(), snap.name()), (ME, "Me Myself"));
        let (back, events) = Mapper::from_snapshot(snap).unwrap();

        let list = threads_of(&events);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].key, 300, "newest chat first");
        let bob = list.iter().find(|t| t.key == BOB).unwrap();
        assert_eq!(bob.name, "Bob");
        assert_eq!(bob.picture_url.as_deref(), Some("https://pic/200"));
        assert_eq!(back.contact_name(BOB), Some("Bob"));

        let shown = messages_of(&events);
        let bobs: Vec<&ChatMessage> = shown.iter().filter(|m| m.thread == BOB).collect();
        assert_eq!(bobs.len(), CACHED_MESSAGES);
        assert_eq!(bobs.last().unwrap().id, "m49", "the newest ones are kept");
        assert!(back.has_more_before(BOB), "older ones can be loaded again");
        assert!(shown.iter().any(|m| m.id == "e1" && m.text == "secret"));
        assert!(back.thread(300).unwrap().encrypted);
    }

    #[test]
    fn a_chat_read_quietly_stays_read_when_messenger_sends_its_row_again() {
        // "Seen" is off: Messenger is never told, so its row says unread.
        let row = |activity| thread(BOB, ThreadType::ONE_TO_ONE, "Bob", activity, 100);
        let mut m = Mapper::new(ME);
        let mut t = row(200);
        t.ls_insert_message.push(message(BOB, "m1", BOB, "hi", 200));
        m.apply(&t);
        assert!(m.thread(BOB).unwrap().unread);
        assert!(m.read_here(BOB).is_some());
        assert!(!m.thread(BOB).unwrap().unread);

        m.apply(&row(200));
        assert!(!m.thread(BOB).unwrap().unread);
        // And after a restart.
        let (mut m, _) = Mapper::from_snapshot(through_disk(&m)).unwrap();
        m.apply(&row(200));
        assert!(!m.thread(BOB).unwrap().unread);
        // A new message makes it unread again.
        m.apply(&row(300));
        assert!(m.thread(BOB).unwrap().unread);
    }

    #[test]
    fn nicknames_follow_the_server_and_survive_a_restart() {
        fn nicknames(events: &[UiEvent]) -> Option<Vec<(i64, String)>> {
            events.iter().rev().find_map(|e| match e {
                UiEvent::Nicknames {
                    thread: GROUP,
                    nicknames,
                } => Some(nicknames.clone()),
                _ => None,
            })
        }
        let member = |user, nickname: &str| LsAddParticipantIdToGroupThread {
            thread_key: GROUP,
            contact_id: user,
            nickname: nickname.into(),
            ..Default::default()
        };
        let mut m = Mapper::new(ME);
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10);
        t.ls_add_participant_id_to_group_thread
            .extend([member(ME, "Chief"), member(BOB, "Bobby")]);
        let both = vec![(ME, "Chief".to_string()), (BOB, "Bobby".to_string())];
        let mut both_sorted = both.clone();
        both_sorted.sort_unstable();
        assert_eq!(nicknames(&m.apply(&t)), Some(both_sorted.clone()));
        assert_eq!(nicknames(&m.apply(&t)), None, "nothing new");

        let (mut m, events) = Mapper::from_snapshot(m.snapshot()).unwrap();
        assert_eq!(nicknames(&events), Some(both_sorted));

        // An empty one takes it away.
        let mut t = LsTable::default();
        t.ls_add_participant_id_to_group_thread
            .push(member(BOB, ""));
        assert_eq!(nicknames(&m.apply(&t)), Some(vec![(ME, "Chief".into())]));
    }

    #[test]
    fn group_admins_follow_the_server_and_survive_a_restart() {
        fn admins(events: &[UiEvent]) -> Option<Vec<i64>> {
            events.iter().rev().find_map(|e| match e {
                UiEvent::GroupAdmins { thread, admins } if *thread == GROUP => Some(admins.clone()),
                _ => None,
            })
        }
        let member = |user, is_admin| LsAddParticipantIdToGroupThread {
            thread_key: GROUP,
            contact_id: user,
            is_admin,
            ..Default::default()
        };
        let status = |user, is_admin| LsUpdateThreadParticipantAdminStatus {
            thread_key: GROUP,
            contact_id: user,
            is_admin,
            ..Default::default()
        };
        let mut m = Mapper::new(ME);
        let mut t = thread(GROUP, ThreadType::GROUP_THREAD, "Us", 200, 200);
        t.ls_add_participant_id_to_group_thread =
            vec![member(ME, true), member(BOB, false), member(300, false)];
        assert_eq!(admins(&m.apply(&t)), Some(vec![ME]));

        let mut t = LsTable::default();
        t.ls_update_thread_participant_admin_status
            .push(status(BOB, true));
        assert_eq!(admins(&m.apply(&t)), Some(vec![ME, BOB]));
        assert_eq!(admins(&m.apply(&t)), None, "nothing new");

        let (mut m, events) = Mapper::from_snapshot(through_disk(&m)).unwrap();
        assert_eq!(admins(&events), Some(vec![ME, BOB]));

        // Someone who leaves is no admin any more.
        let mut t = LsTable::default();
        t.ls_remove_participant_from_thread
            .push(LsRemoveParticipantFromThread {
                thread_key: GROUP,
                participant_id: BOB,
                ..Default::default()
            });
        assert_eq!(admins(&m.apply(&t)), Some(vec![ME]));
    }

    #[test]
    fn cached_chats_load_their_newest_messages_when_opened() {
        let (mut m, _) = Mapper::from_snapshot(through_disk(&cached_world())).unwrap();
        assert!(m.needs_newest(BOB));
        // Encrypted chats are never paged from the server.
        assert!(!m.needs_newest(300));

        // News while the chat is only cached: the cache stays.
        let mut live = LsTable::default();
        live.ls_insert_message
            .push(message(BOB, "m50", BOB, "new", 500));
        let events = m.apply(&live);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, UiEvent::MessageRemoved { .. }))
        );
        assert!(m.message(BOB, "m10").is_some());
        assert!(m.needs_newest(BOB));

        // The newest page: m48 and m49 are in it, the rest of the cache is
        // older than the page (or deleted) and goes, so nothing has a hole.
        m.expect_newest(BOB);
        let mut page = LsTable::default();
        for (id, ts) in [("m48", 148), ("m49", 149), ("m50", 500), ("m51", 600)] {
            page.ls_insert_message.push(message(BOB, id, BOB, "x", ts));
        }
        let events = m.apply(&page);
        let removed: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                UiEvent::MessageRemoved { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(removed.len(), CACHED_MESSAGES - 2);
        assert!(removed.contains(&"m10") && !removed.contains(&"m48"));
        assert!(m.message(BOB, "m10").is_none());
        assert!(m.message(BOB, "m51").is_some());
        assert!(!m.needs_newest(BOB));
        assert!(m.has_more_before(BOB));
    }

    #[test]
    fn a_cache_from_another_layout_or_account_is_not_used() {
        let mut snap = through_disk(&cached_world());
        snap.version = CACHE_VERSION + 1;
        assert!(Mapper::from_snapshot(snap).is_none());
        assert!(Mapper::from_snapshot(Snapshot::default()).is_none());

        let (mut m, _) = Mapper::from_snapshot(through_disk(&cached_world())).unwrap();
        m.reconnected(ME);
        assert!(m.thread(BOB).is_some(), "same account: keep what is shown");
        m.reconnected(ME + 1);
        assert!(m.thread(BOB).is_none(), "another account starts empty");
        assert_eq!(m.me(), ME + 1);
    }

    #[test]
    fn a_chat_marked_unread_stays_so_until_it_is_read() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 100, 100));
        assert!(!m.thread(BOB).unwrap().unread);
        assert!(matches!(
            m.mark_unread(BOB),
            Some(UiEvent::ThreadsUpserted(_))
        ));
        assert!(m.thread(BOB).unwrap().unread);
        assert!(m.mark_unread(BOB).is_none(), "already unread");

        // Messenger sends the row again with the same read position: still unread.
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 100, 100));
        assert!(m.thread(BOB).unwrap().unread);
        // ... and the mark is kept in the cache.
        let (mut m, _) = Mapper::from_snapshot(through_disk(&m)).unwrap();
        assert!(m.thread(BOB).unwrap().unread);

        // Read on another device, later than before: the mark ends.
        let mut t = LsTable::default();
        t.ls_mark_thread_read.push(LsMarkThreadRead {
            thread_key: BOB,
            last_read_watermark_timestamp_ms: 150,
            ..Default::default()
        });
        m.apply(&t);
        assert!(!m.thread(BOB).unwrap().unread);

        // Opening it here ends it too.
        m.mark_unread(BOB);
        assert!(m.mark_read(BOB, 100).is_some());
        assert!(!m.thread(BOB).unwrap().unread);
    }

    #[test]
    fn mute_delete_and_the_key_of_requests() {
        const FB: i64 = 777_000;
        let mut m = Mapper::new(ME);
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 100, 100));
        let mut t = thread(FB, ThreadType::ONE_TO_ONE, "", 50, 10);
        t.ls_verify_hybrid_thread_exists
            .push(LsVerifyHybridThreadExists {
                thread_key: FB,
                thread_jid: BOB,
                thread_type: ThreadType::ENCRYPTED_OVER_WA_ONE_TO_ONE,
                ..Default::default()
            });
        t.ls_insert_message.push(message(FB, "m1", BOB, "hi", 50));
        m.apply(&t);

        // A normal chat goes by its own key in group 1; an encrypted one by
        // its Facebook key in group 95.
        assert_eq!(m.request_key(GROUP), Some((GROUP, 1)));
        assert_eq!(m.request_key(BOB), Some((FB, 95)));
        assert_eq!(m.request_key(12345), None);

        assert!(m.set_muted(GROUP, -1).is_some());
        assert!(m.thread(GROUP).unwrap().is_muted(0));
        assert!(m.set_muted(GROUP, -1).is_none(), "no change");

        // Accepting a message request shows at once.
        assert!(m.set_request(GROUP, true).is_some());
        assert!(m.thread(GROUP).unwrap().request);
        assert!(m.set_request(GROUP, false).is_some());
        assert!(m.set_request(GROUP, false).is_none(), "no change");

        m.set_draft(BOB, "half a thought".into());
        assert!(matches!(
            m.remove_thread(BOB),
            Some(UiEvent::ThreadRemoved(BOB))
        ));
        assert!(m.thread(BOB).is_none());
        assert!(m.messages_of(BOB).is_empty());
        assert!(m.snapshot().drafts.is_empty(), "its draft goes too");
        assert!(m.remove_thread(BOB).is_none());
    }

    #[test]
    fn a_new_chat_is_shown_until_its_row_arrives_and_an_old_one_is_kept() {
        let person = Person {
            id: BOB,
            name: "Bob".into(),
            picture_url: None,
            detail: String::new(),
        };
        let mut m = Mapper::new(ME);
        let UiEvent::ThreadsUpserted(list) = m.start_chat(&person, true, 5_000) else {
            panic!("a new chat is shown");
        };
        assert_eq!(list[0].key, BOB);
        assert_eq!(list[0].name, "Bob");
        assert!(list[0].encrypted && !list[0].unread && !list[0].is_group);
        // Its Facebook row does not make it unencrypted.
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 5_000, 5_000));
        assert!(m.thread(BOB).unwrap().encrypted);

        let mut m = Mapper::new(ME);
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 100, 50));
        m.start_chat(&person, true, 5_000);
        let t = m.thread(BOB).unwrap();
        assert!(
            !t.encrypted && t.unread,
            "an existing chat is left as it is"
        );
    }

    #[test]
    fn a_poll_arrives_as_a_card_and_takes_votes() {
        const POLL: i64 = 4242;
        let mut m = Mapper::new(ME);
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        let mut t = LsTable::default();
        t.ls_insert_message
            .push(message(GROUP, "mid.p", BOB, "Bob created a poll", 20));
        t.ls_add_poll_for_thread.push(LsAddPollForThread {
            poll_id: POLL,
            thread_key: GROUP,
            last_update_message_id: "mid.p".into(),
            last_update_message_event_type: PollEventType::CREATE,
            ..Default::default()
        });
        t.ls_insert_xma_attachment.push(LsInsertXmaAttachment {
            thread_key: GROUP,
            message_id: "mid.p".into(),
            attachment_fbid: POLL.to_string(),
            title_text: "Poll".into(),
            list_items_description_text: "Lunch?".into(),
            list_item_id1: 1,
            list_item_title_text1: "Phở".into(),
            list_item_id2: 2,
            list_item_title_text2: "Bún".into(),
            ..Default::default()
        });
        t.ls_insert_attachment_cta.push(LsInsertAttachmentCta {
            attachment_fbid: POLL.to_string(),
            type_: "xma_poll_details_card".into(),
            ..Default::default()
        });
        let ev = m.apply(&t);
        let msg = &messages_of(&ev)[0];
        let poll = msg.poll.as_ref().expect("a poll");
        assert_eq!(poll.question, "Lunch?");
        assert_eq!(poll.options.len(), 2);
        assert!(msg.attachments.is_empty(), "the poll's card is the poll");
        // From the card only: it is loaded in full, once.
        assert!(!poll.fetched);
        assert_eq!(m.take_poll_fetches(), [(GROUP, POLL)]);
        assert!(m.take_poll_fetches().is_empty());
        // Votes wait for the full poll (and ask for it again).
        let mut v = LsTable::default();
        v.ls_insert_message
            .push(message(GROUP, "mid.v", BOB, "Bob voted", 30));
        v.ls_add_poll_vote_v2.push(LsAddPollVote {
            option_id: 2,
            poll_id: POLL,
            contact_id: BOB,
            thread_key: GROUP,
            message_id: "mid.v".into(),
            message_event_type: PollEventType::VOTE,
            ..Default::default()
        });
        m.apply(&v);
        assert_eq!(m.take_poll_fetches(), [(GROUP, POLL)]);
        m.poll_asked(POLL, 0);
        // The full poll arrives, then the vote counts.
        let mut full = LsTable::default();
        full.ls_handle_placeholder_poll_data
            .push(LsHandlePlaceholderPollData {
                poll_id: POLL,
                ..Default::default()
            });
        for (id, text) in [(1, "Phở"), (2, "Bún"), (3, "Cơm")] {
            full.ls_add_poll_option.push(LsAddPollOption {
                option_id: id,
                poll_id: POLL,
                option_text: text.into(),
                sort_key_creation_timestamp: id,
                ..Default::default()
            });
        }
        let ev = m.apply(&full);
        let poll = messages_of(&ev)[0].poll.clone().unwrap();
        assert!(poll.fetched);
        assert_eq!(poll.options.len(), 3);
        let ev = m.apply(&v);
        let poll = messages_of(&ev)
            .into_iter()
            .find_map(|m| m.poll.clone())
            .expect("the poll changed");
        assert_eq!(poll.choices_of(BOB), [2]);
        // The poll stays when its message comes again.
        m.apply(&t);
        let kept = m.message(GROUP, "mid.p").unwrap().poll.clone().unwrap();
        assert_eq!(kept.choices_of(BOB), [2]);
        assert_eq!(kept.options.len(), 3);
        // Our own vote, at once.
        let (before, after, id, chosen) = m.set_poll_choices(GROUP, "mid.p", &[3, 1], 99).unwrap();
        assert_eq!(before, None);
        assert_eq!((id, chosen.as_slice()), (POLL, &[1, 3][..]));
        assert_eq!(after.poll.unwrap().choices_of(ME), [1, 3]);
        // Refused: ours is taken back, Bob's stays.
        assert!(
            m.undo_poll_choices(GROUP, "mid.p", None, 98).is_none(),
            "not this vote"
        );
        let undone = m.undo_poll_choices(GROUP, "mid.p", None, 99).unwrap();
        let poll = undone.poll.unwrap();
        assert!(poll.choices_of(ME).is_empty());
        assert_eq!(poll.choices_of(BOB), [2]);
    }

    #[test]
    fn blocking_shows_from_the_thread_row_and_from_viewer_status() {
        let mut m = Mapper::new(ME);
        // A thread row's "can't reply" reason says nothing about blocking
        // (mautrix-meta reads it only from viewer status rows).
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 10, 10);
        t.ls_delete_then_insert_thread[0].cannot_reply_reason = "blocked".into();
        assert!(!threads_of(&m.apply(&t))[0].blocked);
        // The "blocked" folder does.
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 10, 10);
        t.ls_delete_then_insert_thread[0].folder_name = "blocked".into();
        let ev = m.apply(&t);
        assert!(
            threads_of(&ev)[0].blocked,
            "a chat that loads already blocked"
        );
        // A row that says nothing keeps it blocked (the next sync).
        let ev = m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 20, 20));
        assert!(threads_of(&ev)[0].blocked, "still blocked after a resync");
        // The person's contact row in the same table says it too.
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 30, 30);
        t.ls_verify_contact_row_exists.push(contact(BOB, "Bob"));
        assert!(!threads_of(&m.apply(&t))[0].blocked, "unblocked elsewhere");
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 40, 40);
        t.ls_delete_then_insert_contact
            .push(LsDeleteThenInsertContact {
                id: BOB,
                blocked_by_viewer_status: 1,
                ..Default::default()
            });
        assert!(threads_of(&m.apply(&t))[0].blocked);
        let mut t = thread(BOB, ThreadType::ONE_TO_ONE, "", 50, 50);
        let mut c = contact(BOB, "Bob");
        c.is_blocked = true;
        t.ls_verify_contact_row_exists.push(c);
        t.ls_delete_then_insert_contact
            .push(LsDeleteThenInsertContact {
                id: BOB,
                ..Default::default()
            });
        assert!(
            threads_of(&m.apply(&t))[0].blocked,
            "the verify row is read last"
        );
        let status = |reason: &str| {
            let mut t = LsTable::default();
            t.ls_change_viewer_status.push(LsChangeViewerStatus {
                thread_key: BOB,
                cannot_reply_reason: reason.into(),
                ..Default::default()
            });
            t
        };
        assert!(!threads_of(&m.apply(&status("")))[0].blocked);
        assert!(threads_of(&m.apply(&status("blocked")))[0].blocked);
        // Other reasons say nothing about blocking.
        assert!(threads_of(&m.apply(&status("viewer_not_subscribed"))).is_empty());
        assert!(m.thread(BOB).unwrap().blocked);
        // Groups are never "blocked".
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        let mut t = status("blocked");
        t.ls_change_viewer_status[0].thread_key = GROUP;
        m.apply(&t);
        assert!(!m.thread(GROUP).unwrap().blocked);
    }

    #[test]
    fn presence_rows_say_who_is_active() {
        let mut m = Mapper::new(ME);
        assert!(
            !m.apply(&LsTable::default())
                .iter()
                .any(|e| matches!(e, UiEvent::Presence { .. }))
        );
        let mut t = LsTable::default();
        t.ls_delete_then_insert_contact_presence
            .push(LsDeleteThenInsertContactPresence {
                contact_id: BOB,
                status: 2,
                last_active_timestamp_ms: 1_000,
                expiration_timestamp_ms: 2_000,
                ..Default::default()
            });
        t.ls_delete_then_insert_contact_presence
            .push(LsDeleteThenInsertContactPresence::default());
        let ev = m.apply(&t);
        let people = ev.iter().find_map(|e| match e {
            UiEvent::Presence { clear, people } => Some((*clear, people.clone())),
            _ => None,
        });
        assert_eq!(
            people,
            Some((
                false,
                vec![Presence {
                    user_id: BOB,
                    last_active_ms: 1_000,
                    active_until_ms: 2_000,
                }]
            )),
            "a row without a contact is skipped"
        );
        let mut t = LsTable::default();
        t.ls_truncate_presence_database
            .push(LsTruncatePresenceDatabase {
                should_truncate: true,
                ..Default::default()
            });
        assert!(m.apply(&t).iter().any(|e| matches!(
            e,
            UiEvent::Presence { clear: true, people } if people.is_empty()
        )));
    }

    #[test]
    fn we_block_the_other_person_and_can_take_it_back() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(BOB, ThreadType::ONE_TO_ONE, "", 10, 10));
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        assert_eq!(m.other_person(BOB), Some(BOB));
        assert_eq!(m.other_person(GROUP), None);
        assert_eq!(m.other_person(12345), None);
        assert!(matches!(
            m.set_blocked(BOB, true),
            Some(UiEvent::ThreadsUpserted(t)) if t[0].blocked
        ));
        assert!(m.set_blocked(BOB, true).is_none(), "no change");
        assert!(m.set_blocked(GROUP, true).is_none());
        assert!(m.set_blocked(BOB, false).is_some());
        assert!(!m.thread(BOB).unwrap().blocked);
    }

    #[test]
    fn a_message_removed_for_us_comes_back_if_messenger_refuses() {
        let mut m = Mapper::new(ME);
        m.apply(&thread(GROUP, ThreadType::GROUP_THREAD, "Team", 10, 10));
        let mut t = LsTable::default();
        t.ls_insert_message
            .push(message(GROUP, "mid.1", BOB, "lunch?", 20));
        m.apply(&t);
        t.ls_insert_message
            .push(message(GROUP, "mid.2", BOB, "phở!", 30));
        m.apply(&t);
        // Not the newest: the preview stays.
        let (gone, old, events) = m.remove_for_me(GROUP, "mid.1").expect("it was there");
        assert!(old.is_none() && events.is_empty());
        assert!(m.message(GROUP, "mid.1").is_none());
        assert!(m.remove_for_me(GROUP, "mid.1").is_none(), "only once");
        assert!(m.remove_for_me(GROUP, "mid.9").is_none());
        m.restore(gone);
        assert_eq!(m.message(GROUP, "mid.1").unwrap().text, "lunch?");
        // The newest: the preview becomes the one before, and can come back.
        let before = m.thread(GROUP).unwrap().snippet.clone();
        let (gone, old, events) = m.remove_for_me(GROUP, "mid.2").unwrap();
        assert_eq!(threads_of(&events)[0].snippet, "lunch?");
        let (text, guessed) = old.expect("the old preview");
        assert_eq!(text, before);
        m.restore(gone);
        m.put_back_snippet(GROUP, text, guessed).unwrap();
        assert_eq!(m.thread(GROUP).unwrap().snippet, before);
    }

    #[test]
    fn a_new_group_is_shown_with_its_people_until_its_row_arrives() {
        let person = |id, name: &str| Person {
            id,
            name: name.into(),
            picture_url: None,
            detail: String::new(),
        };
        let people = [person(BOB, "Bob Lee"), person(300, "Lan Tran")];
        let mut m = Mapper::new(ME);
        let UiEvent::ThreadsUpserted(list) = m.start_group(GROUP, &people, "", 5_000) else {
            panic!("a new group is shown");
        };
        assert!(list[0].is_group && !list[0].encrypted);
        assert!(
            list[0].name.contains("Bob") && list[0].name.contains("Lan"),
            "{}",
            list[0].name
        );
        assert_eq!(m.members(GROUP), [BOB, 300]);

        let mut m = Mapper::new(ME);
        m.start_group(GROUP, &people, "  Trip  ", 5_000);
        assert_eq!(m.thread(GROUP).unwrap().name, "Trip");
        // Messenger's row takes over.
        m.apply(&thread(
            GROUP,
            ThreadType::GROUP_THREAD,
            "Trip 2026",
            6_000,
            6_000,
        ));
        assert_eq!(m.thread(GROUP).unwrap().name, "Trip 2026");
    }

    #[test]
    fn drafts_are_kept_with_the_cache() {
        let mut m = cached_world();
        assert!(m.set_draft(BOB, "see you".into()));
        assert!(!m.set_draft(BOB, "see you".into()), "unchanged");
        assert!(!m.set_draft(300, "  ".into()), "blank is no draft");
        let (_, events) = Mapper::from_snapshot(through_disk(&m)).unwrap();
        assert!(
            events
                .iter()
                .any(|e| *e == UiEvent::Drafts(vec![(BOB, "see you".into())]))
        );
        assert!(m.set_draft(BOB, String::new()), "sent: forgotten");
        assert!(m.snapshot().drafts.is_empty());
    }
}
