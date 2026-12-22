//! The UI's copy of what the backend told it, plus our own pending messages.
//!
//! Reconciliation rules (see `model.rs`):
//! - threads are matched by key, messages by id, or by otid for pending ones;
//! - a pending message we created locally has `id == otid` until the server copy
//!   (`MessagesUpserted` with the same otid) or `SendResult` arrives.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::model::{ChatMessage, Presence, ReadReceipt, Sticker, ThreadKey, ThreadSummary};

/// A typing indicator goes away this long after the last "typing" from the server
/// (it repeats them every ~3 s while someone types).
const TYPING_TIMEOUT: Duration = Duration::from_secs(6);

/// What a reply shows in place of a message that was unsent.
pub const UNSENT_QUOTE: &str = "Message unsent";

/// Someone typing in a chat.
#[derive(Debug, Clone)]
pub struct Typist {
    pub user_id: i64,
    pub name: String,
    pub picture: Option<String>,
    until: Instant,
}

#[derive(Default)]
pub struct Store {
    pub me: Option<(i64, String)>,
    threads: HashMap<ThreadKey, ThreadSummary>,
    /// Thread keys, most recent activity first. Rebuilt lazily.
    order: Vec<ThreadKey>,
    order_dirty: bool,
    /// Messages per thread, oldest first.
    messages: HashMap<ThreadKey, Vec<ChatMessage>>,
    /// Why a send failed, by otid.
    send_errors: HashMap<String, String>,
    /// Stickers being sent or that failed, by otid, to send them again.
    stickers: HashMap<String, Sticker>,
    /// Upload progress (0..=1) of files being sent, by otid.
    uploads: HashMap<String, f32>,
    /// The other people's read positions, per chat.
    receipts: HashMap<ThreadKey, Vec<ReadReceipt>>,
    /// The admins of each group, us included.
    admins: HashMap<ThreadKey, Vec<i64>>,
    typing: HashMap<ThreadKey, Vec<Typist>>,
    /// When people were last on Messenger, by user id.
    presence: HashMap<i64, Presence>,
}

impl Store {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn thread(&self, key: ThreadKey) -> Option<&ThreadSummary> {
        self.threads.get(&key)
    }

    pub fn has_threads(&self) -> bool {
        !self.threads.is_empty()
    }

    pub fn threads(&self) -> impl Iterator<Item = &ThreadSummary> {
        self.threads.values()
    }

    /// Unread chats, not counting message requests.
    pub fn unread_count(&self) -> usize {
        self.threads
            .values()
            .filter(|t| t.unread && !t.request)
            .count()
    }

    /// Message requests waiting for an answer.
    pub fn request_count(&self) -> usize {
        self.threads.values().filter(|t| t.request).count()
    }

    /// Thread keys sorted by last activity, newest first.
    pub fn sorted_keys(&mut self) -> &[ThreadKey] {
        if self.order_dirty {
            let mut keys: Vec<ThreadKey> = self.threads.keys().copied().collect();
            keys.sort_by(|a, b| {
                let (ta, tb) = (&self.threads[a], &self.threads[b]);
                tb.last_activity_ms
                    .cmp(&ta.last_activity_ms)
                    .then_with(|| b.cmp(a))
            });
            self.order = keys;
            self.order_dirty = false;
        }
        &self.order
    }

    pub fn upsert_threads(&mut self, threads: Vec<ThreadSummary>) {
        for t in threads {
            self.threads.insert(t.key, t);
        }
        self.order_dirty = true;
    }

    pub fn remove_thread(&mut self, key: ThreadKey) {
        self.threads.remove(&key);
        self.messages.remove(&key);
        self.order_dirty = true;
    }

    /// Every chat whose messages are here (in no particular order).
    /// Chats whose messages are loaded.
    pub fn thread_keys(&self) -> impl Iterator<Item = ThreadKey> + '_ {
        self.messages.keys().copied()
    }

    pub fn messages(&self, thread: ThreadKey) -> &[ChatMessage] {
        self.messages.get(&thread).map_or(&[], Vec::as_slice)
    }

    pub fn message(&self, thread: ThreadKey, id: &str) -> Option<&ChatMessage> {
        self.messages(thread).iter().find(|m| m.id == id)
    }

    pub fn receipts(&self, thread: ThreadKey) -> &[ReadReceipt] {
        self.receipts.get(&thread).map_or(&[], Vec::as_slice)
    }

    pub fn admins(&self, thread: ThreadKey) -> &[i64] {
        self.admins.get(&thread).map_or(&[], Vec::as_slice)
    }

    pub fn set_admins(&mut self, thread: ThreadKey, admins: Vec<i64>) {
        self.admins.insert(thread, admins);
    }

    pub fn set_receipts(&mut self, thread: ThreadKey, receipts: Vec<ReadReceipt>) {
        self.receipts.insert(thread, receipts);
    }

    /// Someone's profile picture, as seen from a chat: a member's, or in a
    /// one-to-one chat the other person's (the chat's picture).
    pub fn picture_of(&self, thread: ThreadKey, user_id: i64) -> Option<&str> {
        let member = self
            .receipts(thread)
            .iter()
            .find(|r| r.user_id == user_id)
            .and_then(|r| r.picture_url.as_deref());
        member.or_else(|| {
            self.thread(thread)
                .filter(|t| !t.is_group && t.key == user_id)
                .and_then(|t| t.picture_url.as_deref())
        })
    }

    pub fn set_presence(&mut self, clear: bool, people: Vec<Presence>) {
        if clear {
            self.presence.clear();
        }
        for p in people {
            self.presence.insert(p.user_id, p);
        }
    }

    /// The other person's presence in a one-to-one chat (whose key is their
    /// user id). Nothing for groups, nor for encrypted chats, whose WhatsApp
    /// presence isn't asked for (mautrix-meta doesn't either).
    pub fn presence_in(&self, thread: &ThreadSummary) -> Option<Presence> {
        if thread.is_group || thread.encrypted {
            return None;
        }
        self.presence.get(&thread.key).copied()
    }

    pub fn set_typing(&mut self, thread: ThreadKey, user_id: i64, name: String, typing: bool) {
        let picture = self.picture_of(thread, user_id).map(str::to_string);
        let list = self.typing.entry(thread).or_default();
        list.retain(|t| t.user_id != user_id);
        if typing {
            list.push(Typist {
                user_id,
                name,
                picture,
                until: Instant::now() + TYPING_TIMEOUT,
            });
        }
    }

    /// Who is typing in a chat now, and when that next changes by itself.
    pub fn typists(&mut self, thread: ThreadKey) -> (Vec<Typist>, Option<Duration>) {
        let now = Instant::now();
        let Some(list) = self.typing.get_mut(&thread) else {
            return (Vec::new(), None);
        };
        list.retain(|t| t.until > now);
        let next = list.iter().map(|t| t.until - now).min();
        (list.clone(), next)
    }

    pub fn upload_progress(&self, otid: &str) -> Option<f32> {
        self.uploads.get(otid).copied()
    }

    pub fn set_upload_progress(&mut self, otid: &str, sent: u64, total: u64) {
        let f = if total == 0 {
            1.0
        } else {
            (sent as f64 / total as f64) as f32
        };
        self.uploads.insert(otid.to_string(), f.clamp(0.0, 1.0));
    }

    /// The file of a failed media message, to send it again.
    pub fn failed_file(&self, thread: ThreadKey, otid: &str) -> Option<PathBuf> {
        self.messages(thread)
            .iter()
            .find(|m| m.failed && m.otid.as_deref() == Some(otid))?
            .attachments
            .iter()
            .find_map(|a| a.local_path.clone())
    }

    /// A sticker is being sent.
    pub fn sticker_sent(&mut self, otid: &str, sticker: Sticker) {
        self.stickers.insert(otid.to_string(), sticker);
    }

    /// The sticker of a failed message, to send it again.
    pub fn take_sticker(&mut self, otid: &str) -> Option<Sticker> {
        self.stickers.remove(otid)
    }

    pub fn send_error(&self, otid: &str) -> Option<&str> {
        self.send_errors.get(otid).map(String::as_str)
    }

    /// Insert or update messages. Returns true if a message was added that is newer than
    /// everything we had (i.e. something new at the bottom of the conversation).
    pub fn upsert_messages(&mut self, thread: ThreadKey, incoming: Vec<ChatMessage>) -> bool {
        // Someone whose message arrives has stopped typing.
        if let Some(typists) = self.typing.get_mut(&thread) {
            typists.retain(|t| {
                !incoming
                    .iter()
                    .any(|m| !m.outgoing && m.sender_id == t.user_id && m.timestamp_ms > 0)
            });
        }
        // Replies quoting a message that was edited or unsent show the change.
        let requoted: Vec<(String, String)> = incoming
            .iter()
            .filter_map(|m| {
                if m.unsent {
                    Some((m.id.clone(), UNSENT_QUOTE.to_string()))
                } else if m.edited && !m.text.is_empty() {
                    Some((m.id.clone(), m.text.clone()))
                } else {
                    None
                }
            })
            .collect();
        let list = self.messages.entry(thread).or_default();
        let newest_before = list.last().map(|m| m.timestamp_ms);
        let mut added_newer = false;
        for msg in incoming {
            let by_id = list.iter().position(|m| m.id == msg.id);
            let by_otid = || {
                let otid = msg.otid.as_deref()?;
                list.iter().position(|m| m.otid.as_deref() == Some(otid))
            };
            match by_id.or_else(by_otid) {
                Some(i) => {
                    // A late pending echo must not undo a confirmed or failed message.
                    if msg.pending && !list[i].pending {
                        continue;
                    }
                    if !msg.pending
                        && !msg.failed
                        && let Some(otid) = &msg.otid
                    {
                        self.send_errors.remove(otid);
                    }
                    list[i] = msg;
                }
                None => {
                    if newest_before.is_none_or(|t| msg.timestamp_ms >= t) {
                        added_newer = true;
                    }
                    list.push(msg);
                }
            }
        }
        list.sort_by_key(|m| m.timestamp_ms);
        for (id, text) in &requoted {
            for m in list.iter_mut() {
                if let Some(q) = &mut m.reply_to
                    && q.message_id == *id
                {
                    q.text.clone_from(text);
                }
            }
        }
        added_newer
    }

    pub fn remove_message(&mut self, thread: ThreadKey, id: &str) {
        if let Some(list) = self.messages.get_mut(&thread) {
            list.retain(|m| m.id != id);
        }
    }

    /// A message we are sending (pending, `id == otid`).
    pub fn add_pending(&mut self, msg: ChatMessage) {
        let thread = msg.thread;
        self.upsert_messages(thread, vec![msg]);
    }

    pub fn apply_send_result(
        &mut self,
        thread: ThreadKey,
        otid: &str,
        result: Result<String, String>,
    ) {
        self.uploads.remove(otid);
        if result.is_ok() {
            self.stickers.remove(otid);
        }
        let Some(list) = self.messages.get_mut(&thread) else {
            return;
        };
        let Some(i) = list.iter().position(|m| m.otid.as_deref() == Some(otid)) else {
            return;
        };
        match result {
            Ok(mid) => {
                self.send_errors.remove(otid);
                if list.iter().enumerate().any(|(j, m)| j != i && m.id == mid) {
                    // The server copy already arrived without our otid: drop the local one.
                    list.remove(i);
                } else {
                    let m = &mut list[i];
                    m.id = mid;
                    m.pending = false;
                    m.failed = false;
                }
            }
            Err(reason) => {
                let m = &mut list[i];
                m.pending = false;
                m.failed = true;
                self.send_errors.insert(otid.to_string(), reason);
            }
        }
    }

    /// Turn a failed message back into a pending one with the otid to send it
    /// with (which can be the one it had).
    /// Returns the text to send again and the message it replies to.
    pub fn retry(
        &mut self,
        thread: ThreadKey,
        old_otid: &str,
        new_otid: &str,
        now_ms: i64,
    ) -> Option<(String, Option<String>)> {
        let list = self.messages.get_mut(&thread)?;
        let m = list
            .iter_mut()
            .find(|m| m.failed && m.otid.as_deref() == Some(old_otid))?;
        m.id = new_otid.to_string();
        m.otid = Some(new_otid.to_string());
        m.pending = true;
        m.failed = false;
        m.timestamp_ms = now_ms;
        let text = m.text.clone();
        let reply_to = m.reply_to.as_ref().map(|r| r.message_id.clone());
        list.sort_by_key(|m| m.timestamp_ms);
        self.send_errors.remove(old_otid);
        self.uploads.remove(old_otid);
        Some((text, reply_to))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, otid: Option<&str>, ts: i64, pending: bool) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            otid: otid.map(Into::into),
            thread: 1,
            sender_id: 7,
            sender_name: "Me".into(),
            text: format!("text {id}"),
            timestamp_ms: ts,
            outgoing: true,
            pending,
            failed: false,
            ..Default::default()
        }
    }

    fn thread(key: ThreadKey, last: i64) -> ThreadSummary {
        ThreadSummary {
            key,
            name: format!("t{key}"),
            snippet: String::new(),
            last_activity_ms: last,
            unread: false,
            is_group: false,
            encrypted: false,
            picture_url: None,
            muted_until_ms: 0,
            request: false,
            read_watermark_ms: 0,
            blocked: false,
        }
    }

    #[test]
    fn threads_sorted_newest_first_and_upserted_by_key() {
        let mut s = Store::default();
        s.upsert_threads(vec![thread(1, 10), thread(2, 30), thread(3, 20)]);
        assert_eq!(s.sorted_keys(), &[2, 3, 1]);
        s.upsert_threads(vec![thread(1, 40)]);
        assert_eq!(s.sorted_keys(), &[1, 2, 3]);
        s.remove_thread(2);
        assert_eq!(s.sorted_keys(), &[1, 3]);
    }

    #[test]
    fn server_copy_replaces_pending_by_otid() {
        let mut s = Store::default();
        s.upsert_messages(1, vec![msg("mid.a", None, 100, false)]);
        s.add_pending(msg("o1", Some("o1"), 200, true));
        // Pending echo from the backend: no duplicate.
        s.upsert_messages(1, vec![msg("o1", Some("o1"), 201, true)]);
        assert_eq!(s.messages(1).len(), 2);
        // Server copy.
        s.upsert_messages(1, vec![msg("mid.b", Some("o1"), 205, false)]);
        let list = s.messages(1);
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].id, "mid.b");
        assert!(!list[1].pending);
        // SendResult afterwards is harmless.
        s.apply_send_result(1, "o1", Ok("mid.b".into()));
        assert_eq!(s.messages(1).len(), 2);
        // A late pending echo does not undo the confirmation.
        s.upsert_messages(1, vec![msg("o1", Some("o1"), 201, true)]);
        assert!(!s.messages(1)[1].pending);
    }

    #[test]
    fn send_result_first_then_server_copy() {
        let mut s = Store::default();
        s.add_pending(msg("o1", Some("o1"), 200, true));
        s.apply_send_result(1, "o1", Ok("mid.x".into()));
        assert_eq!(s.messages(1)[0].id, "mid.x");
        assert!(!s.messages(1)[0].pending);
        s.upsert_messages(1, vec![msg("mid.x", Some("o1"), 210, false)]);
        assert_eq!(s.messages(1).len(), 1);
    }

    #[test]
    fn server_copy_without_otid_dedupes_on_send_result() {
        let mut s = Store::default();
        s.add_pending(msg("o1", Some("o1"), 200, true));
        s.upsert_messages(1, vec![msg("mid.x", None, 210, false)]);
        assert_eq!(s.messages(1).len(), 2);
        s.apply_send_result(1, "o1", Ok("mid.x".into()));
        assert_eq!(s.messages(1).len(), 1);
        assert_eq!(s.messages(1)[0].id, "mid.x");
    }

    #[test]
    fn failure_and_retry() {
        let mut s = Store::default();
        s.add_pending(msg("o1", Some("o1"), 200, true));
        s.apply_send_result(1, "o1", Err("boom".into()));
        assert!(s.messages(1)[0].failed);
        assert_eq!(s.send_error("o1"), Some("boom"));
        let (text, reply_to) = s.retry(1, "o1", "o2", 300).unwrap();
        assert_eq!(text, "text o1");
        assert_eq!(reply_to, None);
        let m = &s.messages(1)[0];
        assert!(m.pending && !m.failed);
        assert_eq!(m.id, "o2");
        assert_eq!(s.send_error("o1"), None);
        assert!(s.retry(1, "o1", "o3", 400).is_none());
    }

    #[test]
    fn a_message_can_be_sent_again_under_its_own_id() {
        let mut s = Store::default();
        s.add_pending(msg("o1", Some("o1"), 200, true));
        s.apply_send_result(1, "o1", Err("offline".into()));
        assert!(s.retry(1, "o1", "o1", 300).is_some());
        assert!(s.send_error("o1").is_none());
        s.apply_send_result(1, "o1", Ok("o1".into()));
        s.upsert_messages(1, vec![msg("o1", Some("o1"), 310, false)]);
        let list = s.messages(1);
        assert_eq!(list.len(), 1);
        assert!(!list[0].pending && !list[0].failed);
    }

    #[test]
    fn a_failed_sticker_is_kept_to_send_again() {
        let mut s = Store::default();
        let sticker = Sticker {
            id: "5".into(),
            ..Default::default()
        };
        for otid in ["o1", "o2"] {
            s.sticker_sent(otid, sticker.clone());
            s.add_pending(msg(otid, Some(otid), 200, true));
        }
        s.apply_send_result(1, "o1", Err("offline".into()));
        s.apply_send_result(1, "o2", Ok("mid.b".into()));
        assert_eq!(s.take_sticker("o1"), Some(sticker));
        assert_eq!(s.take_sticker("o2"), None);
    }

    #[test]
    fn typing_stops_when_their_message_arrives() {
        let mut s = Store::default();
        s.set_typing(1, 9, "Bob".into(), true);
        s.set_typing(1, 8, "Ann".into(), true);
        assert_eq!(s.typists(1).0.len(), 2);
        let mut m = msg("mid.z", None, 50, false);
        m.outgoing = false;
        m.sender_id = 9;
        s.upsert_messages(1, vec![m]);
        let (left, next) = s.typists(1);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].name, "Ann");
        assert!(next.is_some_and(|d| d <= TYPING_TIMEOUT));
        s.set_typing(1, 8, String::new(), false);
        assert!(s.typists(1).0.is_empty());
    }

    #[test]
    fn quotes_follow_edits_and_unsends() {
        let mut s = Store::default();
        let mut reply = msg("r", None, 20, false);
        reply.reply_to = Some(crate::model::ReplyTo {
            message_id: "a".into(),
            text: "old".into(),
            ..Default::default()
        });
        s.upsert_messages(1, vec![msg("a", None, 10, false), reply]);
        let mut a = msg("a", None, 10, false);
        a.text = "new".into();
        a.edited = true;
        s.upsert_messages(1, vec![a.clone()]);
        let quote = |s: &Store| s.messages(1)[1].reply_to.clone().unwrap().text;
        assert_eq!(quote(&s), "new");
        a.text.clear();
        a.unsent = true;
        s.upsert_messages(1, vec![a]);
        assert_eq!(quote(&s), UNSENT_QUOTE);
    }

    #[test]
    fn older_messages_are_sorted_in_front() {
        let mut s = Store::default();
        assert!(s.upsert_messages(1, vec![msg("c", None, 30, false)]));
        assert!(!s.upsert_messages(
            1,
            vec![msg("a", None, 10, false), msg("b", None, 20, false)]
        ));
        let ids: Vec<_> = s.messages(1).iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert!(s.upsert_messages(1, vec![msg("d", None, 40, false)]));
    }
}
