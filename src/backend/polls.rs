// Ported from mautrix-meta (pkg/msgconv/poll.go and pkg/connector/polls.go),
// AGPL-3.0-or-later.
//! Polls kept with the message that started them, changed as mautrix-meta's
//! msgconv does from what messagix `WrapMessages` and `WrapPollData` find in
//! a table (ported in `proto::table::wrapped`).

use std::collections::BTreeMap;

use super::Internal;
use super::chats::Done;
use crate::model::{Poll, PollOption, PollVote, ThreadKey, UiEvent, poll_problem};
use crate::proto::socket::now_ms;
use crate::proto::table::{LsTable, PollData, WrappedMessage};

/// The table has poll rows (wrapping its messages is only worth it then).
pub(super) fn has_poll_rows(t: &LsTable) -> bool {
    !(t.ls_add_poll_for_thread.is_empty()
        && t.ls_update_poll_admin_message_summary.is_empty()
        && t.ls_verify_poll_exists.is_empty()
        && t.ls_add_poll_option.is_empty()
        && t.ls_add_poll_option_v2.is_empty()
        && t.ls_add_poll_vote.is_empty()
        && t.ls_add_poll_vote_v2.is_empty()
        && t.ls_remove_poll_vote_v2.is_empty()
        && t.ls_handle_placeholder_poll_data.is_empty())
}

/// The messages of a table that say something about a poll, in the order they
/// were sent: history pages come newest first, and votes and new options build
/// on what came before.
pub(super) fn poll_messages(t: &LsTable) -> Vec<WrappedMessage> {
    let (upsert, insert) = t.wrap_messages();
    let mut out: Vec<WrappedMessage> = insert
        .into_iter()
        .chain(upsert.into_values().flat_map(|u| u.messages))
        .filter(|w| w.poll_id != 0)
        .collect();
    out.sort_by_key(|w| w.timestamp_ms);
    out
}

fn options_of(w: &WrappedMessage) -> Vec<PollOption> {
    w.poll_options
        .iter()
        .map(|o| PollOption {
            id: o.option_id,
            text: o.text.clone(),
        })
        .collect()
}

/// A new poll from its creation message (MX `convertPoll`); `None` without
/// a question or options.
pub(super) fn started(w: &WrappedMessage) -> Option<Poll> {
    if w.poll_question.is_empty() || w.poll_options.is_empty() {
        return None;
    }
    Some(Poll {
        id: w.poll_id,
        question: w.poll_question.clone(),
        options: options_of(w),
        votes: BTreeMap::new(),
        fetched: w.poll_options_complete && !w.is_upsert,
        updated_ms: w.timestamp_ms,
    })
}

/// New or renamed options (MX `ConvertPollEdit`). True when it changed.
pub(super) fn add_options(poll: &mut Poll, w: &WrappedMessage) -> bool {
    if poll.id != w.poll_id
        || w.poll_options.is_empty()
        || (!w.poll_options_complete && poll.updated_ms >= w.timestamp_ms)
    {
        return false;
    }
    for o in options_of(w) {
        match poll.options.iter_mut().find(|e| e.id == o.id) {
            Some(e) => e.text = o.text,
            None => poll.options.push(o),
        }
    }
    poll.fetched |= w.poll_options_complete;
    poll.updated_ms = poll.updated_ms.max(w.timestamp_ms);
    true
}

/// Someone's vote (MX `convertPollVote` with `ApplyPollVote`). True when it
/// changed; a vote older than what we have, or by someone else than the
/// message's sender, changes nothing.
pub(super) fn apply_vote(poll: &mut Poll, w: &WrappedMessage) -> bool {
    let sender = w.sender_id;
    if (w.poll_votes.is_empty() && w.poll_removals.is_empty())
        || w.poll_votes
            .iter()
            .chain(&w.poll_removals)
            .any(|v| v.contact_id != sender)
    {
        return false;
    }
    let previous = poll.votes.get(&sender).cloned().unwrap_or_default();
    if previous.timestamp_ms > w.timestamp_ms {
        return false;
    }
    let mut chosen = previous.options;
    chosen.retain(|o| !w.poll_removals.iter().any(|r| r.option_id == *o));
    chosen.extend(w.poll_votes.iter().map(|v| v.option_id));
    chosen.sort_unstable();
    chosen.dedup();
    poll.votes.insert(
        sender,
        PollVote {
            options: chosen,
            timestamp_ms: w.timestamp_ms,
        },
    );
    true
}

/// The poll's full state arrived, which we asked for at `requested_ms` (MX
/// `ConvertPollSnapshot`, then `ReconcilePollVotes`). Its options, plus any
/// we had that it lacks. Its votes are taken whole when the poll was not
/// loaded yet; after that only for people whose vote we have is no newer
/// than the request. True when the poll changed; a snapshot without
/// options changes nothing.
pub(super) fn apply_snapshot(poll: &mut Poll, data: &PollData, requested_ms: i64) -> bool {
    if poll.id != data.poll_id || data.options.is_empty() {
        return false;
    }
    let before = poll.clone();
    let mut options: Vec<PollOption> = data
        .options
        .iter()
        .map(|o| PollOption {
            id: o.option_id,
            text: o.text.clone(),
        })
        .collect();
    for o in &poll.options {
        if !options.iter().any(|n| n.id == o.id) {
            options.push(o.clone());
        }
    }
    poll.options = options;
    if !poll.fetched {
        poll.votes = data
            .votes
            .iter()
            .map(|(&who, chosen)| {
                let vote = PollVote {
                    options: chosen.clone(),
                    timestamp_ms: data.vote_timestamps.get(&who).copied().unwrap_or(0),
                };
                (who, vote)
            })
            .collect();
    }
    poll.fetched = true;
    reconcile_votes(poll, data, requested_ms);
    *poll != before
}

/// MX `ReconcilePollVotes`: the snapshot's choices win over votes we have
/// from before the request; newer votes stay as they are.
fn reconcile_votes(poll: &mut Poll, data: &PollData, requested_ms: i64) {
    for (&who, chosen) in &data.votes {
        let previous = poll.votes.get(&who).cloned().unwrap_or_default();
        if previous.timestamp_ms <= requested_ms && previous.options != *chosen {
            let at = data.vote_timestamps.get(&who).copied().unwrap_or(0);
            poll.votes.insert(
                who,
                PollVote {
                    options: chosen.clone(),
                    timestamp_ms: previous.timestamp_ms.max(at),
                },
            );
        }
    }
    for (who, vote) in &mut poll.votes {
        if !data.votes.contains_key(who)
            && !vote.options.is_empty()
            && vote.timestamp_ms <= requested_ms
        {
            vote.options.clear();
        }
    }
}

/// Our own choices, at once (sorted, without repeats, only options the poll
/// has, as MX `PollVoteToMeta` sends them).
pub(super) fn set_choices(poll: &mut Poll, me: i64, options: &[i64], now_ms: i64) -> Vec<i64> {
    let mut chosen: Vec<i64> = options
        .iter()
        .copied()
        .filter(|o| poll.options.iter().any(|p| p.id == *o))
        .collect();
    chosen.sort_unstable();
    chosen.dedup();
    // An empty choice is kept with its time, so an older snapshot doesn't
    // bring the vote back.
    poll.votes.insert(
        me,
        PollVote {
            options: chosen.clone(),
            timestamp_ms: now_ms,
        },
    );
    chosen
}

/// Waits between the tries to load a poll (MX `requestPoll`: 3 tries, the
/// second after 1 s, the third after 2 s).
const LOAD_RETRY: [std::time::Duration; 2] = [
    std::time::Duration::from_secs(1),
    std::time::Duration::from_secs(2),
];

impl super::Backend {
    /// Start a poll (MX `PollStartToMeta`). It shows once Messenger sends
    /// its message.
    pub(super) fn create_poll(
        &mut self,
        thread: ThreadKey,
        question: String,
        options: Vec<String>,
    ) {
        if self.is_encrypted(thread) {
            return self.emit(UiEvent::Notice(
                "Polls can't be made in encrypted chats yet.".into(),
            ));
        }
        if let Some(problem) = poll_problem(&question, &options) {
            return self.emit(UiEvent::Notice(problem.into()));
        }
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(super::chats::OFFLINE.into()));
        };
        let question = question.trim().to_string();
        let options: Vec<String> = options
            .iter()
            .map(|o| o.trim().to_string())
            .filter(|o| !o.is_empty())
            .collect();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            if let Err(e) = client.create_poll(thread, &question, &options).await {
                let _ = tx.send(Internal::Chats(Done::PollRefused(format!("{e:#}"))));
            }
        });
    }

    /// Our choices in a poll: shown at once, put back if Messenger refuses.
    pub(super) fn vote_poll(&mut self, thread: ThreadKey, message_id: String, options: Vec<i64>) {
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(super::chats::OFFLINE.into()));
        };
        let made_ms = now_ms();
        let Some((before, after, poll, chosen)) =
            self.mapper
                .set_poll_choices(thread, &message_id, &options, made_ms)
        else {
            return self.emit(UiEvent::Notice(
                "The poll is still loading: try again shortly.".into(),
            ));
        };
        self.emit(UiEvent::MessagesUpserted {
            thread,
            messages: vec![after],
        });
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            if let Err(e) = client.vote_poll(thread, poll, &chosen).await {
                tracing::warn!(thread, error = format!("{e:#}"), "poll vote failed");
                let _ = tx.send(Internal::Chats(Done::VoteRefused {
                    thread,
                    message_id,
                    before,
                    made_ms,
                    error: format!("Could not vote: {e:#}"),
                }));
            }
        });
    }

    /// Ask for the polls the mapper is missing, each once at a time (MX
    /// `requestPoll`). The answer comes as a table, applied as any other.
    pub(super) fn load_polls(&mut self) {
        // Not connected: they wait until we are.
        let Some(client) = self.client().cloned() else {
            return;
        };
        for (thread, poll) in self.mapper.take_poll_fetches() {
            if !self.polls_loading.insert(poll) {
                continue;
            }
            self.mapper.poll_asked(poll, now_ms());
            let client = client.clone();
            let tx = self.internal_tx.clone();
            tokio::spawn(async move {
                for attempt in 0..=LOAD_RETRY.len() {
                    if attempt > 0 {
                        tokio::time::sleep(LOAD_RETRY[attempt - 1]).await;
                    }
                    match client.fetch_poll(thread, poll).await {
                        Ok(()) => break,
                        Err(e) => tracing::warn!(
                            poll,
                            attempt = attempt + 1,
                            error = format!("{e:#}"),
                            "loading a poll failed"
                        ),
                    }
                }
                let _ = tx.send(Internal::Chats(Done::PollLoaded(poll)));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PollOption;
    use crate::proto::table::*;

    const T: i64 = 900;
    const POLL: i64 = 555;
    const BOB: i64 = 2;

    fn insert(id: &str, sender: i64, ts: i64) -> LsInsertMessage {
        LsInsertMessage {
            thread_key: T,
            message_id: id.into(),
            sender_id: sender,
            timestamp_ms: ts,
            ..Default::default()
        }
    }

    fn option(id: i64, text: &str, created: i64) -> LsAddPollOption {
        LsAddPollOption {
            option_id: id,
            poll_id: POLL,
            option_text: text.into(),
            sort_key_creation_timestamp: created,
            ..Default::default()
        }
    }

    /// A table with a new poll: its message, row, card and options.
    fn new_poll() -> LsTable {
        let mut t = LsTable::default();
        t.ls_insert_message.push(insert("mid.p", BOB, 100));
        t.ls_add_poll_for_thread.push(LsAddPollForThread {
            poll_id: POLL,
            thread_key: T,
            last_update_message_id: "mid.p".into(),
            last_update_message_event_type: PollEventType::CREATE,
            ..Default::default()
        });
        t.ls_insert_xma_attachment.push(LsInsertXmaAttachment {
            thread_key: T,
            message_id: "mid.p".into(),
            attachment_fbid: POLL.to_string(),
            list_items_description_text: "Lunch?".into(),
            list_item_id1: 1,
            list_item_title_text1: "Phở".into(),
            ..Default::default()
        });
        t.ls_insert_attachment_cta.push(LsInsertAttachmentCta {
            attachment_fbid: POLL.to_string(),
            type_: "xma_poll_details_card".into(),
            ..Default::default()
        });
        // Out of order: sorted by creation time.
        t.ls_add_poll_option.push(option(2, "Bún chả", 20));
        t.ls_add_poll_option.push(option(1, "Phở", 10));
        t
    }

    fn vote_row(event: PollEventType, who: i64, opt: i64, id: &str) -> LsAddPollVote {
        LsAddPollVote {
            option_id: opt,
            poll_id: POLL,
            contact_id: who,
            thread_key: T,
            message_id: id.into(),
            message_event_type: event,
            ..Default::default()
        }
    }

    fn the_poll() -> Poll {
        started(&poll_messages(&new_poll())[0]).unwrap()
    }

    /// A vote message by Bob at `ts`: chosen and unchosen options.
    fn vote(ts: i64, votes: &[i64], removals: &[i64]) -> WrappedMessage {
        let row = |o: &i64| vote_row(PollEventType::VOTE, BOB, *o, "mid.v");
        WrappedMessage {
            message: insert("mid.v", BOB, ts),
            poll_id: POLL,
            poll_event_type: PollEventType::VOTE,
            poll_votes: votes.iter().map(row).collect(),
            poll_removals: removals.iter().map(row).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_new_poll_has_its_question_and_options_in_order() {
        let t = new_poll();
        assert!(has_poll_rows(&t));
        let poll = the_poll();
        assert_eq!(poll.question, "Lunch?");
        let texts: Vec<_> = poll.options.iter().map(|o| o.text.as_str()).collect();
        assert_eq!(texts, ["Phở", "Bún chả"]);
        assert!(poll.fetched, "the option rows are all of them");
        assert_eq!(poll.id, POLL);
    }

    #[test]
    fn without_option_rows_the_card_gives_options_and_the_poll_is_fetched_later() {
        let mut t = new_poll();
        t.ls_add_poll_option.clear();
        let poll = started(&poll_messages(&t)[0]).unwrap();
        assert_eq!(
            poll.options,
            [PollOption {
                id: 1,
                text: "Phở".into()
            }]
        );
        assert!(!poll.fetched);
        // A card that is not a poll's gives no question.
        t.ls_insert_attachment_cta[0].type_ = "xma_web_url".into();
        assert!(started(&poll_messages(&t)[0]).is_none());
    }

    #[test]
    fn messages_without_poll_rows_are_not_polls() {
        let mut t = LsTable::default();
        t.ls_insert_message.push(insert("mid.1", BOB, 1));
        assert!(!has_poll_rows(&t));
        assert!(poll_messages(&t).is_empty());
    }

    #[test]
    fn a_vote_with_a_new_option_adds_it_then_votes() {
        let mut t = LsTable::default();
        t.ls_insert_message.push(insert("mid.v", BOB, 200));
        t.ls_add_poll_option_v2.push(LsAddPollOptionV2 {
            option_id: 3,
            poll_id: POLL,
            option_text: "Cơm tấm".into(),
            thread_key: T,
            message_id: "mid.v".into(),
            message_event_type: PollEventType::ADD_VOTED_OPTION,
            ..Default::default()
        });
        t.ls_add_poll_vote_v2
            .push(vote_row(PollEventType::ADD_VOTED_OPTION, BOB, 3, "mid.v"));
        let u = poll_messages(&t);
        assert_eq!(u.len(), 2);
        assert_eq!(u[0].poll_event_type, PollEventType::ADD_OPTION);
        assert_eq!(u[1].poll_event_type, PollEventType::VOTE);

        let mut poll = the_poll();
        assert!(add_options(&mut poll, &u[0]));
        assert!(apply_vote(&mut poll, &u[1]));
        assert_eq!(poll.options.len(), 3);
        assert_eq!(poll.choices_of(BOB), [3]);
        assert_eq!(poll.count(3), 1);
    }

    #[test]
    fn votes_change_the_senders_choices_only_forward_in_time() {
        let mut poll = the_poll();
        assert!(apply_vote(&mut poll, &vote(10, &[2, 1], &[])));
        assert_eq!(poll.choices_of(BOB), [1, 2]);
        assert!(apply_vote(&mut poll, &vote(20, &[], &[1])));
        assert_eq!(poll.choices_of(BOB), [2]);
        assert!(!apply_vote(&mut poll, &vote(15, &[1], &[])), "older");
        assert!(!apply_vote(&mut poll, &vote(30, &[], &[])), "empty");
        let mut other = vote(30, &[1], &[]);
        other.poll_votes[0].contact_id = 7;
        assert!(
            !apply_vote(&mut poll, &other),
            "someone else's vote in Bob's message"
        );
        assert_eq!(poll.voters(2), [BOB]);
    }

    #[test]
    fn a_snapshot_has_everyones_choices_and_completes_the_poll() {
        let mut t = LsTable::default();
        t.ls_handle_placeholder_poll_data
            .push(LsHandlePlaceholderPollData {
                poll_id: POLL,
                ..Default::default()
            });
        t.ls_add_poll_option.push(option(2, "Bún chả", 20));
        t.ls_add_poll_option.push(option(1, "Phở", 10));
        for (who, opt, ts) in [(BOB, 2, 5), (BOB, 1, 9), (BOB, 2, 7), (3, 1, 4)] {
            t.ls_add_poll_vote.push(LsAddPollVote {
                option_id: opt,
                poll_id: POLL,
                contact_id: who,
                timestamp_ms: ts,
                ..Default::default()
            });
        }
        let snaps = t.wrap_poll_data();
        assert_eq!(snaps.len(), 1);

        let mut t = new_poll();
        t.ls_add_poll_option.clear();
        let mut poll = started(&poll_messages(&t)[0]).unwrap();
        poll.options.push(PollOption {
            id: 9,
            text: "Old".into(),
        });
        assert!(apply_snapshot(&mut poll, &snaps[0], 1_000));
        assert!(poll.fetched);
        let ids: Vec<i64> = poll.options.iter().map(|o| o.id).collect();
        assert_eq!(ids, [1, 2, 9]);
        assert_eq!(
            poll.votes[&BOB],
            PollVote {
                options: vec![1, 2],
                timestamp_ms: 9
            }
        );
        assert_eq!(poll.count(1), 2);
    }

    /// A snapshot of the poll: (who, option, when) votes.
    fn snapshot(votes: &[(i64, i64, i64)]) -> PollData {
        let mut t = LsTable::default();
        t.ls_handle_placeholder_poll_data
            .push(LsHandlePlaceholderPollData {
                poll_id: POLL,
                ..Default::default()
            });
        t.ls_add_poll_option.push(option(1, "Phở", 10));
        t.ls_add_poll_option.push(option(2, "Bún chả", 20));
        for &(who, opt, ts) in votes {
            t.ls_add_poll_vote.push(LsAddPollVote {
                option_id: opt,
                poll_id: POLL,
                contact_id: who,
                timestamp_ms: ts,
                ..Default::default()
            });
        }
        t.wrap_poll_data().remove(0)
    }

    #[test]
    fn a_later_snapshot_keeps_votes_newer_than_the_request() {
        let mut poll = the_poll();
        assert!(poll.fetched);
        // Bob voted before we asked; we voted after.
        assert!(apply_vote(&mut poll, &vote(100, &[1], &[])));
        set_choices(&mut poll, 1, &[2], 600);
        // Asked at 500: the snapshot has Bob on 2, someone on 1, us on nothing.
        assert!(apply_snapshot(
            &mut poll,
            &snapshot(&[(BOB, 2, 150), (3, 1, 120)]),
            500
        ));
        assert_eq!(poll.choices_of(BOB), [2], "the snapshot wins: older vote");
        assert_eq!(poll.votes[&BOB].timestamp_ms, 150);
        assert_eq!(poll.choices_of(3), [1]);
        assert_eq!(poll.choices_of(1), [2], "ours is newer than the request");
        // A vote we have from before the request that the snapshot lacks
        // is taken back.
        assert!(apply_snapshot(&mut poll, &snapshot(&[(3, 1, 120)]), 500));
        assert!(poll.choices_of(BOB).is_empty());
        assert_eq!(poll.choices_of(1), [2]);
        // Nothing new: unchanged.
        assert!(!apply_snapshot(&mut poll, &snapshot(&[(3, 1, 120)]), 500));
    }

    #[test]
    fn a_snapshot_without_options_or_for_another_poll_changes_nothing() {
        let mut poll = the_poll();
        poll.fetched = false;
        let mut empty = snapshot(&[(BOB, 1, 5)]);
        empty.options.clear();
        assert!(!apply_snapshot(&mut poll, &empty, 500));
        assert!(!poll.fetched);
        let mut other = snapshot(&[]);
        other.poll_id = POLL + 1;
        assert!(!apply_snapshot(&mut poll, &other, 500));
    }

    #[test]
    fn poll_news_of_a_page_is_read_oldest_first() {
        let mut t = LsTable::default();
        for (id, ts) in [("mid.new", 300), ("mid.mid", 200), ("mid.old", 100)] {
            t.ls_insert_message.push(insert(id, BOB, ts));
            t.ls_add_poll_vote_v2.push(LsAddPollVote {
                option_id: 1,
                poll_id: POLL,
                contact_id: BOB,
                thread_key: T,
                message_id: id.into(),
                message_event_type: PollEventType::VOTE,
                ..Default::default()
            });
        }
        let ids: Vec<String> = poll_messages(&t)
            .iter()
            .map(|w| w.message_id.clone())
            .collect();
        assert_eq!(ids, ["mid.old", "mid.mid", "mid.new"]);
    }

    #[test]
    fn our_choices_are_sorted_and_only_real_options() {
        let mut poll = the_poll();
        assert_eq!(set_choices(&mut poll, 1, &[2, 99, 1, 2], 50), [1, 2]);
        assert_eq!(poll.choices_of(1), [1, 2]);
        assert!(set_choices(&mut poll, 1, &[], 60).is_empty());
        assert!(poll.choices_of(1).is_empty());
        assert_eq!(poll.votes[&1].timestamp_ms, 60, "kept with its time");
    }

    #[test]
    fn options_are_added_or_renamed_but_not_by_older_news() {
        let mut poll = the_poll();
        let news = |ts| WrappedMessage {
            message: insert("mid.o", BOB, ts),
            poll_id: POLL,
            poll_event_type: PollEventType::ADD_OPTION,
            poll_options: vec![crate::proto::table::PollOption {
                option_id: 1,
                text: "Phở bò".into(),
            }],
            ..Default::default()
        };
        assert!(!add_options(&mut poll, &news(50)), "older than the poll");
        assert!(add_options(&mut poll, &news(150)));
        assert_eq!(poll.options[0].text, "Phở bò");
        assert_eq!(poll.options.len(), 2);
    }
}
