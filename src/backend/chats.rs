//! What the user does to whole chats: mute, mark unread, delete, start a new
//! one with someone found by a search, and drafts.

use std::collections::HashSet;

use super::{Backend, Internal, store};
use crate::model::{Person, ThreadKey, UiEvent};
use crate::proto::socket::now_ms;
use crate::proto::table::LsInsertSearchResult;

/// Shown when something needs the connection and there is none.
pub(super) const OFFLINE: &str = "Not connected to Messenger: try again once connected.";

/// What came back from Messenger for a chat action.
#[derive(Debug)]
pub(super) enum Done {
    Muted {
        thread: ThreadKey,
        /// The mute before, put back if this failed.
        before: i64,
        result: Result<(), String>,
    },
    Deleted {
        thread: ThreadKey,
        result: Result<(), String>,
    },
    Blocked {
        thread: ThreadKey,
        blocked: bool,
        /// What the chat showed before: put back if Messenger refuses.
        before: bool,
        result: Result<(), String>,
    },
    Accepted {
        thread: ThreadKey,
        result: Result<(), String>,
    },
    PeopleFound {
        query: String,
        result: Result<Vec<Person>, String>,
    },
    ChatStartFailed(String),
    /// Messenger refused a new poll.
    PollRefused(String),
    /// A poll's loading ended (well or not): it may be asked for again.
    PollLoaded(i64),
    /// Messenger refused our vote made at `made_ms`: put back the one before.
    VoteRefused {
        thread: ThreadKey,
        message_id: String,
        before: Option<crate::model::PollVote>,
        made_ms: i64,
        error: String,
    },
    /// Messenger refused to remove a message for us: it comes back, with the
    /// chat's preview from before when that changed.
    RemoveRefused {
        message: Box<crate::model::ChatMessage>,
        snippet: Option<super::mapper::Preview>,
        error: String,
    },
    GroupCreated {
        people: Vec<Person>,
        name: String,
        result: Result<ThreadKey, String>,
    },
    Group {
        thread: ThreadKey,
        change: GroupChange,
        result: Result<(), String>,
    },
}

/// A change to a group chat. What changed comes back through the sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GroupChange {
    Rename(String),
    Add(Vec<i64>),
    Remove(i64),
    Leave,
    /// The photo to use, or none to remove it.
    Photo(Option<std::path::PathBuf>),
    Admin {
        user: i64,
        admin: bool,
    },
}

impl GroupChange {
    /// What to say when Messenger refused it.
    fn failed(&self) -> &'static str {
        match self {
            GroupChange::Rename(_) => "Could not rename the group.",
            GroupChange::Add(_) => "Could not add them to the group.",
            GroupChange::Remove(_) => "Could not remove them from the group.",
            GroupChange::Leave => "Could not leave the group.",
            GroupChange::Photo(_) => "Could not change the group's photo.",
            GroupChange::Admin { admin: true, .. } => "Could not make them an admin.",
            GroupChange::Admin { admin: false, .. } => "Could not remove them as an admin.",
        }
    }
}

/// The people a search found that a chat can be started with, each once (MX
/// `SearchUsers`): one-to-one results that can be messaged.
pub(super) fn people_from(rows: &[LsInsertSearchResult]) -> Vec<Person> {
    let mut seen = HashSet::new();
    rows.iter()
        .filter(|r| {
            let can_message =
                r.can_viewer_message || (r.other_user_id != 0 && r.blocked_by_viewer_status == 0);
            r.thread_type.is_one_to_one() && can_message
        })
        .filter_map(|r| {
            let id = r.get_fbid();
            (id != 0 && seen.insert(id)).then(|| Person {
                id,
                name: r.display_name.clone(),
                picture_url: (!r.profile_pic_url.is_empty()).then(|| r.profile_pic_url.clone()),
                detail: r.context_line.clone(),
            })
        })
        .collect()
}

/// Uploads a group's new photo, as mautrix-meta `HandleMatrixRoomAvatar`
/// does: its id, or 0 with no photo (which removes the group's).
async fn upload_photo(
    link: Option<super::Link>,
    thread: ThreadKey,
    photo: Option<&std::path::PathBuf>,
) -> anyhow::Result<i64> {
    use anyhow::Context;
    let Some(path) = photo else {
        return Ok(0);
    };
    let data = tokio::fs::read(path).await.context("reading the photo")?;
    let mime = super::media::group_photo_type(path, &data)?;
    let upload = |http: crate::proto::http::HttpClient| {
        let data = &data;
        async move {
            http.upload_media(thread, "avatar.jpg", mime, data, None, None)
                .await
        }
    };
    let mut link = link.context("Not connected.")?;
    let live = link.wait().await?;
    let uploaded = match upload(live.http).await {
        // As for files: with a fresh page, once more.
        Err(e) if super::wants_reload(&e) => match link.reloaded(live.page).await {
            Some(live) => upload(live.http).await?,
            None => return Err(e),
        },
        done => done?,
    };
    Ok(uploaded.fbid())
}

impl Backend {
    /// Mute (or unmute) a chat. It shows at once and is put back if Messenger
    /// refuses.
    pub(super) fn mute(&mut self, thread: ThreadKey, until_ms: i64) {
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(OFFLINE.into()));
        };
        let Some((key, sync_group)) = self.mapper.request_key(thread) else {
            return self.emit(UiEvent::Notice(
                "This chat can't be muted from here yet.".into(),
            ));
        };
        let before = self.mapper.thread(thread).map_or(0, |t| t.muted_until_ms);
        if let Some(ev) = self.mapper.set_muted(thread, until_ms) {
            self.emit(ev);
        }
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result = client
                .mute(key, sync_group, until_ms)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Internal::Chats(Done::Muted {
                thread,
                before,
                result,
            }));
        });
    }

    /// Block or unblock the person in a one-to-one chat (MX
    /// `HandleMatrixBlockUser`). It shows at once and is put back if
    /// Messenger refuses.
    pub(super) fn set_blocked(&mut self, thread: ThreadKey, blocked: bool) {
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(OFFLINE.into()));
        };
        let Some(user) = self.mapper.other_person(thread) else {
            return self.emit(UiEvent::Notice(
                "Only the person in a one-to-one chat can be blocked.".into(),
            ));
        };
        // Already so (a second click): nothing to ask, nothing to undo.
        let Some(ev) = self.mapper.set_blocked(thread, blocked) else {
            return;
        };
        self.emit(ev);
        let before = !blocked;
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result = client
                .set_blocked(user, blocked)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Internal::Chats(Done::Blocked {
                thread,
                blocked,
                before,
                result,
            }));
        });
    }

    /// Show a chat as unread again, on this computer.
    pub(super) fn mark_unread(&mut self, thread: ThreadKey) {
        if let Some(ev) = self.mapper.mark_unread(thread) {
            self.emit(ev);
        }
    }

    /// Delete a chat on Messenger; it leaves the list once Messenger says so.
    pub(super) fn delete_thread(&mut self, thread: ThreadKey) {
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(OFFLINE.into()));
        };
        // An encrypted chat with no known Facebook key goes by its own key,
        // as MX does.
        let (key, sync_group) = self.mapper.request_key(thread).unwrap_or((thread, 1));
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result = client
                .delete_thread(key, sync_group)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Internal::Chats(Done::Deleted { thread, result }));
        });
    }

    /// Remove a message for us only: gone at once, back if Messenger says no.
    pub(super) fn delete_for_me(&mut self, thread: ThreadKey, message_id: String) {
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(OFFLINE.into()));
        };
        let Some((message, snippet, events)) = self.mapper.remove_for_me(thread, &message_id)
        else {
            return;
        };
        self.emit(UiEvent::MessageRemoved {
            thread,
            id: message_id.clone(),
        });
        for ev in events {
            self.emit(ev);
        }
        self.keep(thread);
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            if let Err(e) = client.delete_for_me(thread, &message_id).await {
                tracing::warn!(thread, error = format!("{e:#}"), "delete for me failed");
                let _ = tx.send(Internal::Chats(Done::RemoveRefused {
                    message: Box::new(message),
                    snippet,
                    error: format!("Could not remove the message: {e:#}"),
                }));
            }
        });
    }

    /// Remove a message of an encrypted chat from this computer. WhatsApp says
    /// so to its other devices with an app state change; whatsmeow only reads
    /// those (`events.DeleteForMe`) and mautrix-meta uses none, so there is
    /// nothing to port: our other devices keep the message.
    pub(super) fn remove_here(&mut self, thread: ThreadKey, message_id: String) {
        let Some((_, _, events)) = self.mapper.remove_for_me(thread, &message_id) else {
            return;
        };
        self.mapper.add_removed(thread, vec![message_id.clone()]);
        self.emit(UiEvent::MessageRemoved {
            thread,
            id: message_id,
        });
        self.emit_all(events);
        self.keep(thread);
    }

    /// Accept a message request (MX `HandleMatrixAcceptMessageRequest`: an
    /// encrypted chat goes by its Facebook key, in sync group 95).
    pub(super) fn accept_request(&mut self, thread: ThreadKey) {
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(OFFLINE.into()));
        };
        let (key, sync_group) = self.mapper.request_key(thread).unwrap_or((thread, 1));
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result = client
                .accept_request(key, sync_group)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Internal::Chats(Done::Accepted { thread, result }));
        });
    }

    /// Rename a group, add or remove people, or leave it. Encrypted groups
    /// are not changed from here: they use WhatsApp's group protocol.
    pub(super) fn change_group(&mut self, thread: ThreadKey, change: GroupChange) {
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(OFFLINE.into()));
        };
        let group = self
            .mapper
            .thread(thread)
            .is_some_and(|t| t.is_group && !t.encrypted);
        if !group {
            return self.emit(UiEvent::Notice(
                "This chat can't be changed from here.".into(),
            ));
        }
        let me = self.mapper.me();
        let tx = self.internal_tx.clone();
        let link = self.link();
        tokio::spawn(async move {
            let result = match &change {
                GroupChange::Photo(photo) => match upload_photo(link, thread, photo.as_ref()).await
                {
                    Ok(id) => client.set_thread_image(thread, id).await,
                    Err(e) => Err(e),
                },
                GroupChange::Admin { user, admin } => client.set_admin(thread, *user, *admin).await,
                GroupChange::Rename(name) => client.rename_thread(thread, name).await,
                GroupChange::Add(people) => client.add_participants(thread, people).await,
                GroupChange::Remove(user) => client.remove_participant(thread, *user).await,
                GroupChange::Leave => client.remove_participant(thread, me).await,
            }
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Internal::Chats(Done::Group {
                thread,
                change,
                result,
            }));
        });
    }

    pub(super) fn search_people(&mut self, query: String) {
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::PeopleFound {
                query,
                people: Err(OFFLINE.into()),
            });
        };
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result = client
                .search_people(&query)
                .await
                .map(|rows| people_from(&rows))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Internal::Chats(Done::PeopleFound { query, result }));
        });
    }

    /// Make a group (MX `CreateGroup`), then name it with a rename. Groups
    /// made here are not encrypted, as MX makes them.
    pub(super) fn create_group(&mut self, people: Vec<Person>, name: String) {
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(OFFLINE.into()));
        };
        if people.len() < 2 {
            return self.emit(UiEvent::Notice(
                "Pick at least two people for a group.".into(),
            ));
        }
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let ids: Vec<i64> = people.iter().map(|p| p.id).collect();
            let result = client
                .create_group(&ids)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Internal::Chats(Done::GroupCreated {
                people,
                name,
                result,
            }));
        });
    }

    /// Open the chat with `person`: the one in the list, or a new one. A new
    /// chat is encrypted when this computer can send encrypted messages, as
    /// new one-to-one chats on Messenger are.
    pub(super) fn start_chat(&mut self, person: Person) {
        let key = person.id;
        if self.mapper.thread(key).is_some() {
            return self.emit(UiEvent::ChatStarted(key));
        }
        let Some(client) = self.client().cloned() else {
            return self.emit(UiEvent::Notice(OFFLINE.into()));
        };
        let encrypted = self.e2ee_client().is_some();
        let ev = self.mapper.start_chat(&person, encrypted, now_ms());
        self.emit(ev);
        self.emit(UiEvent::ChatStarted(key));
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            if let Err(e) = client.start_chat(key, encrypted).await {
                let _ = tx.send(Internal::Chats(Done::ChatStartFailed(format!("{e:#}"))));
            }
        });
    }

    pub(super) fn set_draft(&mut self, thread: ThreadKey, text: String) {
        if self.mapper.set_draft(thread, text) {
            self.cache_dirty.set(true);
        }
    }

    pub(super) fn on_chats(&mut self, done: Done) {
        match done {
            Done::Muted {
                thread,
                before,
                result: Err(e),
            } => {
                tracing::warn!(thread, error = %e, "mute failed");
                if let Some(ev) = self.mapper.set_muted(thread, before) {
                    self.emit(ev);
                }
                self.emit(UiEvent::Notice("Could not change the chat's mute.".into()));
            }
            Done::Muted { .. } => {}
            Done::Blocked {
                thread,
                blocked,
                before,
                result: Err(e),
            } => {
                tracing::warn!(thread, blocked, error = %e, "block change failed");
                if let Some(ev) = self.mapper.set_blocked(thread, before) {
                    self.emit(ev);
                }
                let what = if blocked { "block" } else { "unblock" };
                self.emit(UiEvent::Notice(format!("Could not {what} them: {e}")));
            }
            Done::Blocked { .. } => {}
            Done::Group {
                thread,
                change: GroupChange::Leave,
                result: Ok(()),
            } => {
                if let Some(ev) = self.mapper.remove_thread(thread) {
                    self.emit(ev);
                }
            }
            Done::Group { result: Ok(()), .. } => {}
            Done::Group {
                thread,
                change,
                result: Err(e),
            } => {
                tracing::warn!(thread, error = %e, "group change failed");
                self.emit(UiEvent::Notice(change.failed().into()));
            }
            Done::Deleted {
                thread,
                result: Ok(()),
            } => {
                let encrypted = self.is_encrypted(thread);
                if let Some(ev) = self.mapper.remove_thread(thread) {
                    self.emit(ev);
                }
                if encrypted {
                    self.kept.forget(thread);
                    if let Err(e) = store::delete_e2ee_history(thread) {
                        tracing::warn!(thread, error = %e, "could not delete the chat's messages");
                    }
                }
            }
            Done::Deleted {
                thread,
                result: Err(e),
            } => {
                tracing::warn!(thread, error = %e, "delete failed");
                self.emit(UiEvent::Notice("Could not delete the chat.".into()));
            }
            Done::Accepted {
                thread,
                result: Ok(()),
            } => {
                // The sync moves it out of the requests too; shown at once.
                if let Some(ev) = self.mapper.set_request(thread, false) {
                    self.emit(ev);
                }
                // It was open to be accepted: read here, and told below.
                if let Some(ev) = self.mapper.read_here(thread) {
                    self.emit(ev);
                }
                // What was seen of it may be shown as seen now.
                let read_to = self.mapper.thread(thread).map(|t| t.last_activity_ms);
                if let (Some(client), Some(ts), false) = (
                    self.client().cloned().filter(|_| self.privacy.seen),
                    read_to,
                    self.is_encrypted(thread),
                ) {
                    tokio::spawn(async move {
                        if let Err(e) = client.mark_read(thread, ts).await {
                            tracing::debug!(thread, error = %e, "mark read failed");
                        }
                    });
                }
            }
            Done::Accepted {
                thread,
                result: Err(e),
            } => {
                tracing::warn!(thread, error = %e, "accepting a message request failed");
                self.emit(UiEvent::Notice(
                    "Could not accept the message request.".into(),
                ));
            }
            Done::PeopleFound { query, result } => {
                if let Err(e) = &result {
                    tracing::warn!(error = %e, "people search failed");
                }
                self.emit(UiEvent::PeopleFound {
                    query,
                    people: result.map_err(|_| "The search failed.".to_string()),
                });
            }
            Done::GroupCreated {
                people,
                name,
                result: Ok(key),
            } => {
                let ev = self.mapper.start_group(key, &people, &name, now_ms());
                self.emit(ev);
                // Its people, for the chat's details.
                self.emit(UiEvent::ReadReceipts {
                    thread: key,
                    receipts: self.mapper.receipts_of(key),
                });
                self.emit(UiEvent::ChatStarted(key));
                if !name.trim().is_empty() {
                    self.change_group(key, GroupChange::Rename(name.trim().to_string()));
                }
            }
            Done::GroupCreated { result: Err(e), .. } => {
                tracing::warn!(error = %e, "creating a group failed");
                self.emit(UiEvent::Notice(format!("Could not create the group: {e}")));
            }
            Done::PollRefused(e) => {
                tracing::warn!(error = %e, "creating a poll failed");
                self.emit(UiEvent::Notice(format!("Could not create the poll: {e}")));
            }
            Done::PollLoaded(poll) => {
                self.polls_loading.remove(&poll);
            }
            Done::VoteRefused {
                thread,
                message_id,
                before,
                made_ms,
                error,
            } => {
                if let Some(m) = self
                    .mapper
                    .undo_poll_choices(thread, &message_id, before, made_ms)
                {
                    self.emit(UiEvent::MessagesUpserted {
                        thread,
                        messages: vec![m],
                    });
                    self.keep(thread);
                }
                self.emit(UiEvent::Notice(error));
            }
            Done::RemoveRefused {
                message,
                snippet,
                error,
            } => {
                let restored = self.mapper.restore(*message);
                let thread = restored.thread;
                self.emit(UiEvent::MessagesUpserted {
                    thread,
                    messages: vec![restored],
                });
                if let Some((text, guessed)) = snippet
                    && let Some(ev) = self.mapper.put_back_snippet(thread, text, guessed)
                {
                    self.emit(ev);
                }
                self.keep(thread);
                self.emit(UiEvent::Notice(error));
            }
            Done::ChatStartFailed(e) => {
                tracing::warn!(error = %e, "starting the chat failed");
                self.emit(UiEvent::Notice(
                    "Messenger did not start the chat: your first message may not arrive.".into(),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::table::{SearchType, ThreadType};

    fn result(id: &str, other: i64, kind: ThreadType, can_message: bool) -> LsInsertSearchResult {
        LsInsertSearchResult {
            result_id: id.into(),
            other_user_id: other,
            thread_type: kind,
            type_: SearchType::CONTACT,
            display_name: format!("Person {id}"),
            profile_pic_url: String::new(),
            context_line: "Friends".into(),
            can_viewer_message: can_message,
            ..Default::default()
        }
    }

    #[test]
    fn people_are_one_to_one_results_that_can_be_messaged_once_each() {
        let rows = vec![
            result("10", 0, ThreadType::ONE_TO_ONE, true),
            // The same person again, from another section.
            result("10", 0, ThreadType::ONE_TO_ONE, true),
            // A group is not a person.
            result("20", 0, ThreadType::GROUP_THREAD, true),
            // Can't be messaged, and not reachable through other_user_id.
            result("30", 0, ThreadType::ONE_TO_ONE, false),
            // Reachable: other_user_id set and not blocked.
            result("x", 40, ThreadType::ONE_TO_ONE, false),
        ];
        let people = people_from(&rows);
        let ids: Vec<i64> = people.iter().map(|p| p.id).collect();
        assert_eq!(ids, [10, 40]);
        assert_eq!(people[0].name, "Person 10");
        assert_eq!(people[0].picture_url, None);
        assert_eq!(people[0].detail, "Friends");
    }
}
