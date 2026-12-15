//! Turns Lightspeed tables into the UI's chats and messages, and keeps the little
//! state needed for that (contact names, thread rows, recent messages).

use std::collections::{HashMap, HashSet};

use crate::model::{
    AttachmentKind, AttachmentSummary, ChatMessage, ThreadKey, ThreadSummary, UiEvent,
};
use crate::proto::table::LsTable;

/// Messages kept per thread (older ones are dropped from memory, not from the UI).
const MAX_MESSAGES_PER_THREAD: usize = 3000;

/// Thread types that are end-to-end encrypted (not readable until stage 3).
fn is_encrypted_type(t: i64) -> bool {
    matches!(t, 7 | 8 | 13 | 15 | 16)
}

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

#[derive(Debug, Clone, Default)]
struct Contact {
    name: String,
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
}

#[derive(Debug, Clone)]
struct ThreadRow {
    summary: ThreadSummary,
    /// Name given by the server (empty for 1:1 chats).
    own_name: String,
    read_watermark_ms: i64,
}

/// The message columns the UI needs, from either kind of message row.
struct MessageRow<'a> {
    thread_key: i64,
    message_id: &'a str,
    offline_threading_id: &'a str,
    sender_id: i64,
    text: &'a str,
    timestamp_ms: i64,
    is_unsent: bool,
}

macro_rules! message_row_from {
    ($fn:ident, $ty:ty) => {
        fn $fn(m: &'a $ty) -> Self {
            Self {
                thread_key: m.thread_key,
                message_id: &m.message_id,
                offline_threading_id: &m.offline_threading_id,
                sender_id: m.sender_id,
                text: &m.text,
                timestamp_ms: m.timestamp_ms,
                is_unsent: m.is_unsent,
            }
        }
    };
}

impl<'a> MessageRow<'a> {
    message_row_from!(from_upsert, crate::proto::table::LsUpsertMessage);
    message_row_from!(from_insert, crate::proto::table::LsInsertMessage);
}

#[derive(Default)]
pub struct Mapper {
    me: i64,
    contacts: HashMap<i64, Contact>,
    threads: HashMap<ThreadKey, ThreadRow>,
    messages: HashMap<ThreadKey, HashMap<String, ChatMessage>>,
    /// Threads waiting for an older-history page, with messages received since.
    older_pending: HashMap<ThreadKey, usize>,
    has_more_before: HashMap<ThreadKey, bool>,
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

    pub fn contact_name(&self, id: i64) -> Option<&str> {
        self.contacts
            .get(&id)
            .map(|c| c.name.as_str())
            .filter(|n| !n.is_empty())
    }

    pub fn thread(&self, key: ThreadKey) -> Option<&ThreadSummary> {
        self.threads.get(&key).map(|t| &t.summary)
    }

    /// Oldest known message of a thread: (timestamp, id), the reference for paging back.
    pub fn oldest_message(&self, thread: ThreadKey) -> Option<(i64, String)> {
        self.messages
            .get(&thread)?
            .values()
            .filter(|m| !m.pending && !m.failed)
            .min_by_key(|m| m.timestamp_ms)
            .map(|m| (m.timestamp_ms, m.id.clone()))
    }

    pub fn has_messages(&self, thread: ThreadKey) -> bool {
        self.messages.get(&thread).is_some_and(|m| !m.is_empty())
    }

    pub fn has_more_before(&self, thread: ThreadKey) -> bool {
        self.has_more_before.get(&thread).copied().unwrap_or(true)
    }

    /// Remember that an older-history page was requested for this thread.
    pub fn expect_older(&mut self, thread: ThreadKey) {
        self.older_pending.insert(thread, 0);
    }

    /// Called when an older-history request failed or brought nothing.
    pub fn older_done(&mut self, thread: ThreadKey) -> Option<UiEvent> {
        self.older_pending.remove(&thread)?;
        Some(UiEvent::OlderLoaded {
            thread,
            has_more: self.has_more_before(thread),
        })
    }

    fn display_name(&self, key: ThreadKey, own_name: &str, one_to_one: bool) -> String {
        if !own_name.is_empty() {
            return own_name.to_string();
        }
        if one_to_one && let Some(n) = self.contact_name(key) {
            return n.to_string();
        }
        String::new()
    }

    fn upsert_thread(&mut self, t: ThreadInput<'_>) {
        let key = t.key;
        let one_to_one = is_one_to_one_type(t.thread_type);
        let name = self.display_name(key, t.own_name, one_to_one);
        let picture = non_empty(t.picture).or_else(|| {
            if one_to_one {
                self.contacts.get(&key).and_then(|c| c.picture.clone())
            } else {
                None
            }
        });
        let summary = ThreadSummary {
            key,
            name,
            snippet: t.snippet.to_string(),
            last_activity_ms: t.last_activity_ms,
            unread: t.last_activity_ms > t.read_watermark_ms,
            is_group: !one_to_one,
            encrypted: is_encrypted_type(t.thread_type),
            picture_url: picture,
        };
        self.threads.insert(
            key,
            ThreadRow {
                summary,
                own_name: t.own_name.to_string(),
                read_watermark_ms: t.read_watermark_ms,
            },
        );
    }

    /// Process one table and return what the UI must update.
    pub fn apply(&mut self, t: &LsTable) -> Vec<UiEvent> {
        let mut events = Vec::new();
        let mut changed_threads: HashSet<ThreadKey> = HashSet::new();
        let mut touched: HashMap<ThreadKey, HashSet<String>> = HashMap::new();

        // 1. Contacts first: threads and messages below use their names.
        let mut new_contacts = Vec::new();
        for c in &t.ls_verify_contact_row_exists {
            self.contacts.insert(
                c.contact_id,
                Contact {
                    name: c.name.clone(),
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
                    picture: non_empty(&c.profile_picture_url),
                },
            );
            new_contacts.push(c.id);
        }
        for id in new_contacts {
            if let Some(row) = self.threads.get_mut(&id)
                && row.own_name.is_empty()
                && !row.summary.is_group
            {
                let c = &self.contacts[&id];
                row.summary.name = c.name.clone();
                if row.summary.picture_url.is_none() {
                    row.summary.picture_url = c.picture.clone();
                }
                changed_threads.insert(id);
            }
        }

        // 2. Threads.
        for th in &t.ls_delete_then_insert_thread {
            self.upsert_thread(ThreadInput {
                key: th.thread_key,
                thread_type: i64::from(th.thread_type),
                own_name: &th.thread_name,
                snippet: &th.snippet,
                last_activity_ms: th.last_activity_timestamp_ms,
                read_watermark_ms: th.last_read_watermark_timestamp_ms,
                picture: &th.thread_picture_url,
            });
            changed_threads.insert(th.thread_key);
        }
        for th in &t.ls_update_or_insert_thread {
            self.upsert_thread(ThreadInput {
                key: th.thread_key,
                thread_type: i64::from(th.thread_type),
                own_name: &th.thread_name,
                snippet: &th.snippet,
                last_activity_ms: th.last_activity_timestamp_ms,
                read_watermark_ms: th.last_read_watermark_timestamp_ms,
                picture: &th.thread_picture_url,
            });
            changed_threads.insert(th.thread_key);
        }
        for s in &t.ls_update_thread_snippet {
            if let Some(row) = self.threads.get_mut(&s.thread_key) {
                row.summary.snippet = s.snippet.clone();
                changed_threads.insert(s.thread_key);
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
        for r in &t.ls_mark_thread_read {
            if let Some(row) = self.threads.get_mut(&r.thread_key) {
                row.read_watermark_ms = row
                    .read_watermark_ms
                    .max(r.last_read_watermark_timestamp_ms);
                row.summary.unread = row.summary.last_activity_ms > row.read_watermark_ms;
                changed_threads.insert(r.thread_key);
            }
        }
        for r in &t.ls_update_read_receipt {
            // Our own read receipt from another device.
            if r.contact_id == self.me
                && let Some(row) = self.threads.get_mut(&r.thread_key)
            {
                row.read_watermark_ms = row.read_watermark_ms.max(r.read_watermark_timestamp_ms);
                row.summary.unread = row.summary.last_activity_ms > row.read_watermark_ms;
                changed_threads.insert(r.thread_key);
            }
        }

        // 3. Messages (upsertMessage and insertMessage rows have the same columns).
        let rows = t
            .ls_upsert_message
            .iter()
            .map(MessageRow::from_upsert)
            .chain(t.ls_insert_message.iter().map(MessageRow::from_insert))
            .collect::<Vec<_>>();
        for m in &rows {
            let outgoing = m.sender_id == self.me;
            let text = if m.is_unsent {
                "(message unsent)".to_string()
            } else {
                m.text.to_string()
            };
            let msg = ChatMessage {
                id: m.message_id.to_string(),
                otid: non_empty(m.offline_threading_id),
                thread: m.thread_key,
                sender_id: m.sender_id,
                sender_name: if outgoing {
                    "You".to_string()
                } else {
                    self.contact_name(m.sender_id)
                        .unwrap_or_default()
                        .to_string()
                },
                text,
                timestamp_ms: m.timestamp_ms,
                outgoing,
                pending: false,
                failed: false,
                attachments: Vec::new(),
            };
            let thread_msgs = self.messages.entry(m.thread_key).or_default();
            // Keep attachments that arrived earlier for the same message.
            let attachments = thread_msgs
                .get(&msg.id)
                .map(|old| old.attachments.clone())
                .unwrap_or_default();
            let mut msg = msg;
            msg.attachments = attachments;
            thread_msgs.insert(msg.id.clone(), msg);
            touched
                .entry(m.thread_key)
                .or_default()
                .insert(m.message_id.to_string());
            if let Some(n) = self.older_pending.get_mut(&m.thread_key) {
                *n += 1;
            }
            // Keep the chat list fresh even when the server sends no thread row.
            if let Some(row) = self.threads.get_mut(&m.thread_key)
                && m.timestamp_ms >= row.summary.last_activity_ms
            {
                row.summary.last_activity_ms = m.timestamp_ms;
                if !m.text.is_empty() {
                    row.summary.snippet = m.text.to_string();
                }
                if outgoing {
                    row.read_watermark_ms = row.read_watermark_ms.max(m.timestamp_ms);
                }
                row.summary.unread = row.summary.last_activity_ms > row.read_watermark_ms;
                changed_threads.insert(m.thread_key);
            }
        }

        // 4. Attachments (linked to messages by id).
        let mut attach = |thread: ThreadKey, message_id: &str, a: AttachmentSummary| {
            let thread_msgs = self.messages.entry(thread).or_default();
            let msg = thread_msgs
                .entry(message_id.to_string())
                .or_insert_with(|| ChatMessage {
                    id: message_id.to_string(),
                    otid: None,
                    thread,
                    sender_id: 0,
                    sender_name: String::new(),
                    text: String::new(),
                    timestamp_ms: 0,
                    outgoing: false,
                    pending: false,
                    failed: false,
                    attachments: Vec::new(),
                });
            if !msg.attachments.contains(&a) {
                msg.attachments.push(a);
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
                    preview_url,
                    width: dimension(a.preview_width),
                    height: dimension(a.preview_height),
                    duration_ms: a.playable_duration_ms.max(0),
                    ..AttachmentSummary::new(kind, title, url)
                },
            );
        }
        for a in &t.ls_insert_xma_attachment {
            let title = [&a.title_text, &a.subtitle_text, &a.filename]
                .into_iter()
                .find(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| "Shared content".to_string());
            let url = non_empty(&a.action_url)
                .or_else(|| non_empty(&a.playable_url))
                .or_else(|| non_empty(&a.preview_url));
            attach(
                a.thread_key,
                &a.message_id,
                AttachmentSummary::new(AttachmentKind::Link, title, url),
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
                    preview_url: preview.clone(),
                    width: dimension(a.preview_width),
                    height: dimension(a.preview_height),
                    ..AttachmentSummary::new(AttachmentKind::Sticker, title, preview)
                },
            );
        }

        // 5. Deletions.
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
        for d in &t.ls_delete_thread {
            self.threads.remove(&d.thread_key);
            self.messages.remove(&d.thread_key);
            changed_threads.remove(&d.thread_key);
            touched.remove(&d.thread_key);
            events.push(UiEvent::ThreadRemoved(d.thread_key));
        }

        // 6. History paging.
        for r in &t.ls_insert_new_message_range {
            self.has_more_before.insert(r.thread_key, r.has_more_before);
        }
        let mut older_done = Vec::new();
        for r in &t.ls_update_existing_message_range {
            if let Some(found) = self.older_pending.remove(&r.thread_key) {
                let has_more = found > 0 && !(r.unknown_bool2 && !r.unknown_bool3);
                self.has_more_before.insert(r.thread_key, has_more);
                older_done.push((r.thread_key, has_more));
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
        self.trim();
        events
    }

    /// A message we are sending, shown before the server confirms it.
    pub fn pending_message(&mut self, thread: ThreadKey, otid: &str, text: &str) -> ChatMessage {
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
            failed: false,
            attachments: Vec::new(),
        };
        self.messages
            .entry(thread)
            .or_default()
            .insert(msg.id.clone(), msg.clone());
        msg
    }

    /// A file we are sending, shown before the server confirms it.
    pub fn pending_media(
        &mut self,
        thread: ThreadKey,
        otid: &str,
        attachment: AttachmentSummary,
    ) -> ChatMessage {
        let mut msg = self.pending_message(thread, otid, "");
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

    fn trim(&mut self) {
        for msgs in self.messages.values_mut() {
            if msgs.len() <= MAX_MESSAGES_PER_THREAD {
                continue;
            }
            let mut ts: Vec<i64> = msgs.values().map(|m| m.timestamp_ms).collect();
            ts.sort_unstable();
            let cutoff = ts[ts.len() - MAX_MESSAGES_PER_THREAD];
            msgs.retain(|_, m| m.timestamp_ms >= cutoff || m.pending);
        }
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
        let p = m.pending_message(GROUP, "7000", "hi");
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

        m.pending_message(GROUP, "7001", "lost");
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
        m.expect_older(GROUP);
        let mut t = LsTable::default();
        t.ls_update_existing_message_range
            .push(LsUpdateExistingMessageRange {
                thread_key: GROUP,
                ..Default::default()
            });
        m.apply(&t);
        assert!(!m.has_more_before(GROUP));

        // A request that failed reports the current state once.
        m.expect_older(GROUP);
        assert!(matches!(
            m.older_done(GROUP),
            Some(UiEvent::OlderLoaded {
                has_more: false,
                ..
            })
        ));
        assert!(m.older_done(GROUP).is_none());
    }

    #[test]
    fn long_threads_are_trimmed_but_pending_messages_stay() {
        let mut m = Mapper::new(ME);
        m.pending_message(GROUP, "keep", "pending");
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
    }
}
