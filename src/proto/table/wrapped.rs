// Ported from mautrix-meta's messagix (pkg/messagix/table/wrappedmessage.go and
// wrappedpoll.go), AGPL-3.0-or-later.
//! Messages joined with their attachments, reactions and poll data (Go `WrapMessages`,
//! `WrapPollData`).
//!
//! Go links rows with shared pointers; here the messages live in an arena (`Vec`) addressed by
//! index while they are being assembled, and are moved out at the end. The observable result is
//! the same: an attachment goes to whichever message currently owns the message id in the lookup
//! map (insert rows win over upsert rows with the same id).

use std::collections::{BTreeMap, HashMap};
use std::ops::{Deref, DerefMut};

use serde::{Deserialize, Serialize};

use super::{
    LsAddPollOption, LsAddPollVote, LsInsertAttachment, LsInsertAttachmentCta,
    LsInsertBlobAttachment, LsInsertMessage, LsInsertNewMessageRange, LsInsertStickerAttachment,
    LsInsertXmaAttachment, LsTable, LsUpsertReaction, PollEventType,
};

/// Go `PollOption` (wrappedpoll.go:8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollOption {
    #[serde(rename = "id")]
    pub option_id: i64,
    pub text: String,
}

/// Go `PollData` (wrappedpoll.go:13): a poll with its options and votes by contact id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PollData {
    pub poll_id: i64,
    pub options: Vec<PollOption>,
    /// Contact id -> chosen option ids (sorted, deduplicated).
    pub votes: HashMap<i64, Vec<i64>>,
    /// Contact id -> latest vote timestamp (ms).
    pub vote_timestamps: HashMap<i64, i64>,
}

/// Go `UpsertMessages` (wrappedmessage.go:12): a backfilled message range of one thread.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UpsertMessages {
    pub range: Option<LsInsertNewMessageRange>,
    pub messages: Vec<WrappedMessage>,
    /// The thread's read watermark covers the whole range.
    pub mark_read: bool,
}

impl UpsertMessages {
    /// Go `Join` (wrappedmessage.go:18): append `other`'s messages (an older page) and take its
    /// lower range bound. (Go's nil receiver/argument cases map to `Option` combinators.)
    pub fn join(mut self, other: UpsertMessages) -> UpsertMessages {
        self.messages.extend(other.messages);
        if let (Some(range), Some(other_range)) = (self.range.as_mut(), other.range.as_ref()) {
            range.has_more_before = other_range.has_more_before;
            range.min_timestamp_ms_template = other_range.min_timestamp_ms_template;
            range.min_timestamp_ms = other_range.min_timestamp_ms;
            range.min_message_id = other_range.min_message_id.clone();
        }
        self
    }

    /// Go `GetThreadKey` (wrappedmessage.go:32).
    pub fn get_thread_key(&self) -> i64 {
        if let Some(range) = &self.range {
            range.thread_key
        } else if let Some(first) = self.messages.first() {
            first.thread_key
        } else {
            0
        }
    }
}

/// Go `WrappedXMA` (wrappedmessage.go:278): an XMA attachment and its default CTA, if any.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct WrappedXma {
    pub xma: LsInsertXmaAttachment,
    pub cta: Option<LsInsertAttachmentCta>,
}

impl Deref for WrappedXma {
    type Target = LsInsertXmaAttachment;

    fn deref(&self) -> &Self::Target {
        &self.xma
    }
}

/// Go `WrappedMessage` (wrappedmessage.go:258). Go embeds `*LSInsertMessage`; here it is the
/// `message` field, also reachable through `Deref` (`wrapped.thread_key`, `wrapped.text`...).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct WrappedMessage {
    pub message: LsInsertMessage,
    pub is_upsert: bool,
    pub blob_attachments: Vec<LsInsertBlobAttachment>,
    pub attachments: Vec<LsInsertAttachment>,
    pub xma_attachments: Vec<WrappedXma>,
    pub stickers: Vec<LsInsertStickerAttachment>,
    pub reactions: Vec<LsUpsertReaction>,
    pub poll_id: i64,
    pub poll_event_type: PollEventType,
    pub poll_question: String,
    pub poll_options: Vec<PollOption>,
    pub poll_options_complete: bool,
    pub poll_votes: Vec<LsAddPollVote>,
    pub poll_removals: Vec<LsAddPollVote>,

    pub thread_id: String,
    pub is_subthread_start: bool,
}

impl WrappedMessage {
    fn new(message: LsInsertMessage, is_upsert: bool) -> Self {
        WrappedMessage {
            message,
            is_upsert,
            ..Default::default()
        }
    }
}

impl Deref for WrappedMessage {
    type Target = LsInsertMessage;

    fn deref(&self) -> &Self::Target {
        &self.message
    }
}

impl DerefMut for WrappedMessage {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.message
    }
}

/// `UpsertMessages` while it is assembled: messages are arena indices.
struct PendingUpsert {
    range: LsInsertNewMessageRange,
    messages: Vec<usize>,
    mark_read: bool,
}

/// `LsAddPollOption` rows stably sorted by creation sort key (wrappedmessage.go:128).
fn sorted_poll_options(options: &[LsAddPollOption]) -> Vec<&LsAddPollOption> {
    let mut sorted: Vec<&LsAddPollOption> = options.iter().collect();
    sorted.sort_by_key(|o| o.sort_key_creation_timestamp);
    sorted
}

impl LsTable {
    /// Go `WrapMessages` (wrappedmessage.go:41).
    ///
    /// Returns the upserted message ranges by thread key (`ls_insert_new_message_range` +
    /// `ls_upsert_message`, i.e. history pages) and the newly inserted messages
    /// (`ls_insert_message`), each joined with its blob/XMA/sticker attachments, reactions (for
    /// upserts) and poll data.
    pub fn wrap_messages(&self) -> (BTreeMap<i64, UpsertMessages>, Vec<WrappedMessage>) {
        let mut arena: Vec<WrappedMessage> = Vec::new();
        let mut message_map: HashMap<String, usize> =
            HashMap::with_capacity(self.ls_insert_message.len() + self.ls_upsert_message.len());

        let mut upsert: BTreeMap<i64, PendingUpsert> = BTreeMap::new();
        for rng in &self.ls_insert_new_message_range {
            upsert.insert(
                rng.thread_key,
                PendingUpsert {
                    range: rng.clone(),
                    messages: Vec::new(),
                    mark_read: false,
                },
            );
        }

        // TODO (from Go) are there other places that might have read receipts for upserts?
        for read in &self.ls_mark_thread_read {
            if let Some(u) = upsert.get_mut(&read.thread_key) {
                u.mark_read = u.range.max_timestamp_ms <= read.last_read_watermark_timestamp_ms;
            }
        }
        for read in &self.ls_mark_thread_read_v2 {
            if let Some(u) = upsert.get_mut(&read.thread_key) {
                u.mark_read = u.range.max_timestamp_ms <= read.last_read_watermark_timestamp_ms;
            }
        }
        for thread in &self.ls_delete_then_insert_thread {
            if let Some(u) = upsert.get_mut(&thread.thread_key) {
                u.mark_read = u.range.max_timestamp_ms <= thread.last_read_watermark_timestamp_ms;
            }
        }

        for msg in &self.ls_upsert_message {
            if message_map.contains_key(&msg.message_id) {
                continue;
            }
            let idx = arena.len();
            arena.push(WrappedMessage::new(msg.to_insert(), true));
            match upsert.get_mut(&msg.thread_key) {
                Some(chat_upsert) => chat_upsert.messages.push(idx),
                None => tracing::warn!(
                    thread_id = msg.thread_key,
                    message_id = %msg.message_id,
                    "Got upsert message for thread without corresponding message range"
                ),
            }
            message_map.insert(msg.message_id.clone(), idx);
        }

        if !self.ls_upsert_message.is_empty() {
            // Bundle upserted reactions with their messages; they are also processed separately
            // by callers (deduplicated there).
            for reaction in &self.ls_upsert_reaction {
                if let Some(&idx) = message_map.get(&reaction.message_id)
                    && arena[idx].is_upsert
                {
                    arena[idx].reactions.push(reaction.clone());
                }
            }
        }

        let mut insert: Vec<usize> = Vec::with_capacity(self.ls_insert_message.len());
        for msg in &self.ls_insert_message {
            let idx = arena.len();
            arena.push(WrappedMessage::new(msg.clone(), false));
            insert.push(idx);
            message_map.insert(msg.message_id.clone(), idx);
        }

        // Finds the message with `id` if it belongs to `thread_key`.
        let find =
            |map: &HashMap<String, usize>, arena: &[WrappedMessage], id: &str, thread_key: i64| {
                map.get(id)
                    .copied()
                    .filter(|&idx| arena[idx].thread_key == thread_key)
            };

        for poll in &self.ls_add_poll_for_thread {
            if let Some(idx) = find(
                &message_map,
                &arena,
                &poll.last_update_message_id,
                poll.thread_key,
            ) {
                arena[idx].poll_id = poll.poll_id;
                arena[idx].poll_event_type = poll.last_update_message_event_type;
            }
        }
        for update in &self.ls_update_poll_admin_message_summary {
            if let Some(idx) = find(&message_map, &arena, &update.message_id, update.thread_key) {
                arena[idx].poll_id = update.poll_id;
                arena[idx].poll_event_type = update.message_event_type;
            }
        }
        for poll in &self.ls_verify_poll_exists {
            if let Some(idx) = find(&message_map, &arena, &poll.message_id, poll.thread_key) {
                arena[idx].poll_id = poll.poll_id;
                arena[idx].poll_event_type = poll.message_event_type;
            }
        }

        // Go iterates the map in random order; use arena order so the result is deterministic.
        let mut mapped: Vec<usize> = message_map.values().copied().collect();
        mapped.sort_unstable();
        let mut poll_creations: HashMap<i64, usize> = HashMap::new();
        for idx in mapped {
            let msg = &arena[idx];
            if msg.poll_id != 0 && msg.poll_event_type == PollEventType::CREATE {
                poll_creations.insert(msg.poll_id, idx);
            }
        }
        for option in sorted_poll_options(&self.ls_add_poll_option) {
            if let Some(&idx) = poll_creations.get(&option.poll_id) {
                arena[idx].poll_options.push(PollOption {
                    option_id: option.option_id,
                    text: option.option_text.clone(),
                });
                arena[idx].poll_options_complete = true;
            }
        }
        for option in &self.ls_add_poll_option_v2 {
            if let Some(idx) = find(&message_map, &arena, &option.message_id, option.thread_key) {
                let msg = &mut arena[idx];
                msg.poll_id = option.poll_id;
                msg.poll_event_type = option.message_event_type;
                msg.poll_options.push(PollOption {
                    option_id: option.option_id,
                    text: option.option_text.clone(),
                });
            }
        }
        for vote in &self.ls_add_poll_vote_v2 {
            if let Some(idx) = find(&message_map, &arena, &vote.message_id, vote.thread_key) {
                let msg = &mut arena[idx];
                msg.poll_id = vote.poll_id;
                msg.poll_event_type = vote.message_event_type;
                msg.poll_votes.push(vote.clone());
            }
        }
        for vote in &self.ls_remove_poll_vote_v2 {
            if let Some(idx) = find(&message_map, &arena, &vote.message_id, vote.thread_key) {
                let msg = &mut arena[idx];
                msg.poll_id = vote.poll_id;
                msg.poll_event_type = vote.message_event_type;
                msg.poll_removals.push(vote.clone());
            }
        }

        for blob in &self.ls_insert_blob_attachment {
            match message_map.get(&blob.message_id) {
                Some(&idx) => arena[idx].blob_attachments.push(blob.clone()),
                None => tracing::warn!(
                    message_id = %blob.message_id,
                    attachment_id = %blob.attachment_fbid,
                    "Got blob attachment in table without corresponding message"
                ),
            }
        }
        for att in &self.ls_insert_attachment {
            match message_map.get(&att.message_id) {
                Some(&idx) => arena[idx].attachments.push(att.clone()),
                None => tracing::warn!(
                    message_id = %att.message_id,
                    attachment_id = %att.attachment_fbid,
                    "Got attachment in table without corresponding message"
                ),
            }
        }
        let mut cta_map: HashMap<&str, &LsInsertAttachmentCta> =
            HashMap::with_capacity(self.ls_insert_attachment_cta.len());
        for cta in &self.ls_insert_attachment_cta {
            cta_map.insert(&cta.attachment_fbid, cta);
        }
        for xma in &self.ls_insert_xma_attachment {
            let Some(&idx) = message_map.get(&xma.message_id) else {
                tracing::warn!(
                    message_id = %xma.message_id,
                    attachment_id = %xma.attachment_fbid,
                    "Got XMA attachment in table without corresponding message"
                );
                continue;
            };
            let cta = cta_map
                .get(xma.attachment_fbid.as_str())
                .map(|c| (*c).clone());
            let is_poll_xma = cta
                .as_ref()
                .is_some_and(|c| c.type_.starts_with("xma_poll_"));
            let msg = &mut arena[idx];
            msg.xma_attachments.push(WrappedXma {
                xma: xma.clone(),
                cta,
            });
            if is_poll_xma && xma.attachment_fbid == msg.poll_id.to_string() {
                msg.poll_question = xma.list_items_description_text.clone();
                if msg.poll_options.is_empty() && msg.poll_event_type == PollEventType::CREATE {
                    for option in [
                        PollOption {
                            option_id: xma.list_item_id1,
                            text: xma.list_item_title_text1.clone(),
                        },
                        PollOption {
                            option_id: xma.list_item_id2,
                            text: xma.list_item_title_text2.clone(),
                        },
                        PollOption {
                            option_id: xma.list_item_id3,
                            text: xma.list_item_title_text3.clone(),
                        },
                    ] {
                        if option.option_id != 0 {
                            msg.poll_options.push(option);
                        }
                    }
                }
            }
        }

        split_poll_updates(&mut arena, &mut insert);
        for chat_upsert in upsert.values_mut() {
            split_poll_updates(&mut arena, &mut chat_upsert.messages);
        }

        for sticker in &self.ls_insert_sticker_attachment {
            match message_map.get(&sticker.message_id) {
                Some(&idx) => arena[idx].stickers.push(sticker.clone()),
                None => tracing::warn!(
                    message_id = %sticker.message_id,
                    attachment_id = %sticker.attachment_fbid,
                    "Got sticker attachment in table without corresponding message"
                ),
            }
        }

        // Every arena index is in at most one list, so the messages can be moved out.
        let mut slots: Vec<Option<WrappedMessage>> = arena.into_iter().map(Some).collect();
        let mut take = |idx: usize| {
            slots
                .get_mut(idx)
                .and_then(Option::take)
                .unwrap_or_default()
        };
        let insert: Vec<WrappedMessage> = insert.into_iter().map(&mut take).collect();
        let upsert: BTreeMap<i64, UpsertMessages> = upsert
            .into_iter()
            .map(|(thread_key, u)| {
                let messages = u.messages.into_iter().map(&mut take).collect();
                (
                    thread_key,
                    UpsertMessages {
                        range: Some(u.range),
                        messages,
                        mark_read: u.mark_read,
                    },
                )
            })
            .collect();
        (upsert, insert)
    }

    /// Go `WrapPollData` (wrappedpoll.go:20): polls announced by `ls_handle_placeholder_poll_data`
    /// with their options (by creation order) and votes; polls without options are dropped.
    pub fn wrap_poll_data(&self) -> Vec<PollData> {
        let mut by_id: HashMap<i64, usize> = HashMap::new();
        let mut polls: Vec<PollData> = Vec::new();
        for placeholder in &self.ls_handle_placeholder_poll_data {
            by_id.entry(placeholder.poll_id).or_insert_with(|| {
                polls.push(PollData {
                    poll_id: placeholder.poll_id,
                    ..Default::default()
                });
                polls.len() - 1
            });
        }
        for opt in sorted_poll_options(&self.ls_add_poll_option) {
            if let Some(&i) = by_id.get(&opt.poll_id) {
                polls[i].options.push(PollOption {
                    option_id: opt.option_id,
                    text: opt.option_text.clone(),
                });
            }
        }
        for vote in &self.ls_add_poll_vote {
            if let Some(&i) = by_id.get(&vote.poll_id) {
                let data = &mut polls[i];
                data.votes
                    .entry(vote.contact_id)
                    .or_default()
                    .push(vote.option_id);
                let ts = data.vote_timestamps.entry(vote.contact_id).or_insert(0);
                *ts = (*ts).max(vote.timestamp_ms);
            }
        }
        for data in &mut polls {
            for selection in data.votes.values_mut() {
                selection.sort_unstable();
                selection.dedup();
            }
        }
        polls.retain(|data| !data.options.is_empty());
        polls
    }
}

/// Go `splitPollUpdates` (wrappedmessage.go:231): a poll update message that carries both new
/// options and votes becomes two messages (an ADD_OPTION one before the VOTE one).
fn split_poll_updates(arena: &mut Vec<WrappedMessage>, msgs: &mut Vec<usize>) {
    let mut i = 0;
    while i < msgs.len() {
        let msg = &mut arena[msgs[i]];
        if msg.poll_event_type != PollEventType::ADD_VOTED_OPTION
            && msg.poll_event_type != PollEventType::MULTIPLE_UPDATES
        {
            i += 1;
            continue;
        } else if msg.poll_votes.len() + msg.poll_removals.len() == 0 {
            msg.poll_event_type = PollEventType::ADD_OPTION;
            i += 1;
            continue;
        }
        msg.poll_event_type = PollEventType::VOTE;
        if !msg.poll_options.is_empty() {
            let options = WrappedMessage {
                message: msg.message.clone(),
                is_upsert: msg.is_upsert,
                poll_id: msg.poll_id,
                poll_event_type: PollEventType::ADD_OPTION,
                poll_question: msg.poll_question.clone(),
                poll_options: std::mem::take(&mut msg.poll_options),
                ..Default::default()
            };
            arena.push(options);
            msgs.insert(i, arena.len() - 1);
            i += 1;
        }
        i += 1;
    }
}
