//! Older messages of encrypted chats, read from Messenger's encrypted backup
//! once the user unlocks it with their 6-digit Messenger PIN.
//!
//! The PIN unlocks the backup's recovery code in Meta's HSMs; with it this
//! computer joins the backup as a device of its own (kept, sealed, in
//! `store::save_e2ee_backup`). Pages of a chat's messages are then fetched as
//! the chat is opened and scrolled up, decrypted here, and shown and kept like
//! the messages that arrive live. Ported from mautrix-meta's securehistory.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::encrypted::{Action, Origin, UNDECRYPTABLE_TEXT, message_action};
use super::{Backend, Internal, backoff, store};
use crate::e2ee::convert::Content;
use crate::e2ee::history::archive::{self, Restored};
use crate::e2ee::history::device::{self, Device, Epoch};
use crate::e2ee::history::vesta::{self, Backup};
use crate::e2ee::history::{HistoryError, is_valid_pin};
use crate::e2ee::signal::KeyPair;
use crate::model::{HistoryState, ThreadKey, UiEvent};
use crate::proto::http::HttpClient;

/// Messages asked for per page.
const PAGE_SIZE: usize = 30;
/// Asking "before now" leaves this much room for a clock running behind.
const CLOCK_SLACK_MS: i64 = 60_000;
/// Looking for the backup is tried this many times before waiting for the
/// next chat to be opened.
const CHECK_ATTEMPTS: u32 = 5;
/// A chat stops asking for older pages after this many failures in a row
/// (until it is opened again).
const PAGE_FAILURES: u32 = 3;
/// Encrypted chats whose newest page loads at the same time in the background.
const PREFETCH_PARALLEL: usize = 2;

/// What the account and session give to read the backup.
#[derive(Clone)]
pub(super) struct Account {
    pub fbid: i64,
    pub app_id: String,
    pub registration_id: String,
}

/// Where a chat's history stands.
#[derive(Default)]
struct Cursor {
    /// `None` before the first page; then `Some(timestamp)` to ask older
    /// messages from, or `Some(None)` when there are no more.
    next: Option<Option<i64>>,
    loading: bool,
    /// The UI asked for older messages and waits for `OlderLoaded`.
    older_waiting: bool,
    /// Pages that failed in a row.
    failures: u32,
}

/// The backup device as saved: whose it is, so another account's is not used.
#[derive(Serialize, Deserialize)]
struct Saved {
    fbid: String,
    device: Device,
}

/// The history side of a session.
#[derive(Default)]
pub(super) struct History {
    /// Counts sessions: answers from an earlier one are dropped.
    session: u64,
    account: Option<Account>,
    http: Option<HttpClient>,
    state: HistoryState,
    backup: Option<Backup>,
    device: Option<Device>,
    restoring: bool,
    /// Looking for the backup is in progress / failed (tried again later).
    checking: bool,
    check_failed: bool,
    threads: HashMap<ThreadKey, Cursor>,
    /// The encrypted chat opened last: its history is loaded once restored.
    open: Option<ThreadKey>,
    /// Encrypted chats whose newest page loads in the background once the
    /// backup is unlocked (newest chats first), and those queued already.
    prefetch: VecDeque<ThreadKey>,
    queued: HashSet<ThreadKey>,
}

/// Answers of the background work.
pub(super) enum Update {
    /// What this computer has: a saved backup device, or a backup to unlock.
    Checked {
        device: Option<Device>,
        backup: Option<Backup>,
        /// The lookup failed (not "no backup"): try again later.
        failed: bool,
    },
    Restored(Result<Device, HistoryError>),
    Page {
        thread: ThreadKey,
        result: Result<Page, HistoryError>,
    },
}

pub(super) struct Page {
    messages: Vec<Restored>,
    older: Option<i64>,
    /// Epochs the page brought that the device did not have.
    epochs: Vec<Epoch>,
}

fn send(out: &mpsc::UnboundedSender<Internal>, session: u64, update: Update) {
    let _ = out.send(Internal::History { session, update });
}

fn load_saved(fbid: i64) -> Option<Device> {
    let json = match store::load_e2ee_backup() {
        Ok(Some(json)) => json,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!(error = format!("{e:#}"), "could not read the backup device");
            return None;
        }
    };
    match serde_json::from_str::<Saved>(&json) {
        Ok(saved) if saved.fbid == fbid.to_string() && !saved.device.id.is_empty() => {
            Some(saved.device)
        }
        Ok(_) => None,
        Err(e) => {
            tracing::warn!(error = %e, "unreadable backup device");
            None
        }
    }
}

fn save(fbid: i64, device: &Device) {
    let saved = Saved {
        fbid: fbid.to_string(),
        device: device.clone(),
    };
    let generation = store::e2ee_generation();
    let written = serde_json::to_string(&saved)
        .map_err(anyhow::Error::from)
        .and_then(|json| store::save_e2ee_backup(generation, &json));
    if let Err(e) = written {
        tracing::warn!(error = format!("{e:#}"), "could not save the backup device");
    }
}

/// MX securehistory, end to end: the PIN to a device of the backup.
async fn restore(
    http: HttpClient,
    backup: Backup,
    pin: String,
    account: Account,
    armadillo: KeyPair,
) -> Result<Device, HistoryError> {
    let code = vesta::recover_pin(&http, &backup, &pin).await?;
    let virtual_device = device::get_virtual_device(&http, &backup, account.fbid, &code).await?;
    let epochs = virtual_device.derive_epochs()?;
    let enrollment =
        virtual_device.prepare_device(&backup.id, &account.registration_id, &armadillo, epochs)?;
    device::add_device(&http, enrollment).await
}

async fn fetch_page(
    http: HttpClient,
    account: Account,
    device: Device,
    thread: ThreadKey,
    is_group: bool,
    before_ms: i64,
) -> Result<Page, HistoryError> {
    let thread_id = thread.to_string();
    let range = archive::fetch_messages(
        &http,
        &account.app_id,
        &device,
        &thread_id,
        true,
        before_ms,
        PAGE_SIZE,
    )
    .await?;
    // Epochs the page brings may be needed for its own messages. An edge
    // that does not check out is left out; the rest still apply.
    let reader = match &range.epochs {
        Some(set) => {
            let (updated, errors) = device.with_epochs(set);
            for e in errors {
                tracing::warn!(thread, error = %e, "a backup epoch did not check out");
            }
            updated
        }
        None => device.clone(),
    };
    let messages = range.decrypt(&reader, &thread_id, account.fbid, is_group);
    let epochs = reader
        .epochs
        .into_values()
        .filter(|e| !device.epochs.contains_key(&e.id))
        .collect();
    Ok(Page {
        messages,
        older: range.older(),
        epochs,
    })
}

/// What a restored message and the reactions and edits kept with it do.
/// An unsent message is left out. One that names no target is about the
/// message it is kept with (as MX `convertArchiveMessage`).
pub(super) fn restored_actions(
    r: Restored,
    thread: ThreadKey,
    is_group: bool,
    me: i64,
) -> Vec<Action> {
    let main = r.message;
    let revoked = r.supplementals.iter().any(|s| {
        s.sender_id == main.sender_id
            && matches!(&s.incoming.content, Some(Content::Revoke { target }) if target.id.is_empty() || target.id == main.message_id)
    });
    if revoked {
        return Vec::new();
    }
    let origin = |id: String, actor: i64, timestamp_ms: i64| Origin {
        thread,
        is_group,
        id,
        actor,
        from_me: actor == me,
        timestamp_ms,
    };
    let mut actions = Vec::new();
    let target = main.message_id.clone();
    let author = main.sender_id;
    actions.extend(message_action(
        origin(main.message_id, main.sender_id, main.timestamp_ms),
        main.incoming,
    ));
    let mut supplementals = r.supplementals;
    supplementals.sort_by_key(|s| s.timestamp_ms);
    for mut s in supplementals {
        if let Some(Content::Reaction { target: t, .. } | Content::Edit { target: t, .. }) =
            &mut s.incoming.content
            && t.id.is_empty()
        {
            t.id = target.clone();
        }
        let keep = match &s.incoming.content {
            Some(Content::Reaction { target: t, .. }) => t.id == target,
            Some(Content::Edit { target: t, .. }) => t.id == target && s.sender_id == author,
            _ => false,
        };
        if keep {
            actions.extend(message_action(
                origin(s.message_id, s.sender_id, s.timestamp_ms),
                s.incoming,
            ));
        }
    }
    actions
}

impl Backend {
    fn set_history_state(&mut self, state: HistoryState) {
        if self.history.state != state {
            self.history.state = state.clone();
            self.emit(UiEvent::History(state));
        }
    }

    /// A new session loaded its page: look for a saved backup device, or a backup.
    pub(super) fn start_history(&mut self, account: Account, http: HttpClient) {
        let session = self.history.session + 1;
        self.history = History {
            session,
            account: Some(account.clone()),
            http: Some(http.clone()),
            ..Default::default()
        };
        self.emit(UiEvent::History(HistoryState::Unavailable));
        self.check_backup();
    }

    /// Look for a saved backup device, else ask Messenger for the backup;
    /// a failed lookup is tried again a few times, then when a chat is opened.
    fn check_backup(&mut self) {
        let (Some(account), Some(http)) = (self.history.account.clone(), self.history.http.clone())
        else {
            return;
        };
        if self.history.checking {
            return;
        }
        self.history.checking = true;
        self.history.check_failed = false;
        let session = self.history.session;
        let out = self.internal_tx.clone();
        tokio::spawn(async move {
            let fbid = account.fbid;
            let saved = tokio::task::spawn_blocking(move || load_saved(fbid))
                .await
                .ok()
                .flatten();
            if saved.is_some() {
                let update = Update::Checked {
                    device: saved,
                    backup: None,
                    failed: false,
                };
                return send(&out, session, update);
            }
            let mut attempt = 0;
            let (backup, failed) = loop {
                attempt += 1;
                match vesta::get_backup(&http).await {
                    Ok(b) => break (Some(b), false),
                    Err(HistoryError::NoBackup) => break (None, false),
                    Err(e @ HistoryError::LoggedOut) => {
                        tracing::info!(error = %e, "could not look for an encrypted chat backup");
                        break (None, true);
                    }
                    Err(e) => {
                        tracing::info!(attempt, error = %e, "could not look for an encrypted chat backup");
                        if attempt >= CHECK_ATTEMPTS || out.is_closed() {
                            break (None, true);
                        }
                        tokio::time::sleep(backoff(attempt)).await;
                    }
                }
            };
            let update = Update::Checked {
                device: None,
                backup,
                failed,
            };
            send(&out, session, update);
        });
    }

    /// Logged out or the session ended.
    pub(super) fn stop_history(&mut self) {
        self.history = History {
            session: self.history.session + 1,
            ..Default::default()
        };
        self.emit(UiEvent::History(HistoryState::Unavailable));
    }

    /// The user entered their PIN.
    pub(super) fn restore_history(&mut self, pin: String) {
        let pin = pin.trim().to_string();
        if !is_valid_pin(&pin) {
            return self.emit(UiEvent::Notice("The PIN is 6 digits.".into()));
        }
        if self.history.restoring {
            return;
        }
        let (Some(backup), Some(account), Some(http)) = (
            self.history.backup.clone(),
            self.history.account.clone(),
            self.history.http.clone(),
        ) else {
            return self.emit(UiEvent::Notice(
                "This account has no encrypted chat backup.".into(),
            ));
        };
        let Some(identity) = self.encrypted_task().and_then(|e| e.identity()) else {
            return self.emit(UiEvent::Notice(
                "Encrypted chats are still starting. Try again in a moment.".into(),
            ));
        };
        self.history.restoring = true;
        self.set_history_state(HistoryState::Restoring);
        let out = self.internal_tx.clone();
        let session = self.history.session;
        tokio::spawn(async move {
            let result = restore(http, backup, pin, account, identity).await;
            send(&out, session, Update::Restored(result));
        });
    }

    /// An encrypted chat was opened: load its newest backed-up messages once.
    pub(super) fn history_opened(&mut self, thread: ThreadKey) {
        self.history.open = Some(thread);
        if self.history.check_failed {
            self.check_backup();
        }
        let cursor = self.history.threads.entry(thread).or_default();
        // Opening the chat again gives a failing chat another chance.
        cursor.failures = 0;
        let first = cursor.next.is_none() && !cursor.loading;
        if first {
            self.fetch_history(thread, None);
        }
    }

    /// Scrolled to the top of an encrypted chat. False when the backup has
    /// nothing more (or is not restored): the caller says so to the UI.
    pub(super) fn history_older(&mut self, thread: ThreadKey) -> bool {
        if self.history.device.is_none() {
            return false;
        }
        let cursor = self.history.threads.entry(thread).or_default();
        match cursor.next {
            _ if cursor.failures >= PAGE_FAILURES => false,
            _ if cursor.loading => {
                cursor.older_waiting = true;
                true
            }
            Some(None) => false,
            Some(Some(before)) => {
                cursor.older_waiting = true;
                self.fetch_history(thread, Some(before));
                true
            }
            None => {
                cursor.older_waiting = true;
                self.fetch_history(thread, None);
                true
            }
        }
    }

    /// Ask for the page of `thread` before `before` (now when `None`).
    fn fetch_history(&mut self, thread: ThreadKey, before: Option<i64>) {
        let (Some(device), Some(account), Some(http)) = (
            self.history.device.clone(),
            self.history.account.clone(),
            self.history.http.clone(),
        ) else {
            return;
        };
        let is_group = self.mapper.thread(thread).is_some_and(|t| t.is_group);
        let cursor = self.history.threads.entry(thread).or_default();
        if cursor.loading {
            return;
        }
        cursor.loading = true;
        let before_ms = before.unwrap_or_else(|| crate::proto::socket::now_ms() + CLOCK_SLACK_MS);
        let out = self.internal_tx.clone();
        let session = self.history.session;
        tokio::spawn(async move {
            let result = fetch_page(http, account, device, thread, is_group, before_ms).await;
            send(&out, session, Update::Page { thread, result });
        });
    }

    pub(super) fn on_history(&mut self, session: u64, update: Update) {
        if session != self.history.session {
            return;
        }
        match update {
            Update::Checked {
                device,
                backup,
                failed,
            } => {
                self.history.checking = false;
                self.history.check_failed = failed;
                if let Some(device) = device {
                    self.history.device = Some(device);
                    self.set_history_state(HistoryState::Ready);
                    if let Some(thread) = self.history.open {
                        self.history_opened(thread);
                    }
                    self.prefetch_history();
                } else if let Some(backup) = backup {
                    self.history.backup = Some(backup);
                    self.set_history_state(HistoryState::AskPin);
                }
            }
            Update::Restored(result) => {
                self.history.restoring = false;
                match result {
                    Ok(device) => {
                        tracing::info!("this computer joined the encrypted chat backup");
                        if let Some(account) = &self.history.account {
                            save(account.fbid, &device);
                        }
                        self.history.device = Some(device);
                        self.history.threads.clear();
                        self.set_history_state(HistoryState::Ready);
                        self.emit(UiEvent::Notice(
                            "PIN accepted: loading the messages of your encrypted chats.".into(),
                        ));
                        self.history.queued.clear();
                        self.history.prefetch.clear();
                        if let Some(thread) = self.history.open {
                            self.history_opened(thread);
                        }
                        self.prefetch_history();
                    }
                    Err(e) => self.restore_failed(e),
                }
            }
            Update::Page { thread, result } => {
                self.history_page(thread, result);
                self.pump_prefetch();
            }
        }
    }

    /// Queue the newest page of every encrypted chat not loaded yet (the chat
    /// list shows them empty until then), and start loading. Called once the
    /// backup is unlocked and when more chats arrive.
    pub(super) fn prefetch_history(&mut self) {
        if self.history.device.is_none() {
            return;
        }
        for thread in self.mapper.encrypted_threads() {
            if !self.history.threads.contains_key(&thread) && self.history.queued.insert(thread) {
                self.history.prefetch.push_back(thread);
            }
        }
        self.pump_prefetch();
    }

    /// Start queued pages while fewer than `PREFETCH_PARALLEL` are loading.
    fn pump_prefetch(&mut self) {
        if self.history.device.is_none() {
            return;
        }
        let mut loading = self.history.threads.values().filter(|c| c.loading).count();
        while loading < PREFETCH_PARALLEL {
            let Some(thread) = self.history.prefetch.pop_front() else {
                break;
            };
            // Opened (and so loaded) in the meantime.
            if self.history.threads.contains_key(&thread) {
                continue;
            }
            self.fetch_history(thread, None);
            loading += 1;
        }
    }

    fn restore_failed(&mut self, e: HistoryError) {
        tracing::warn!(error = %e, "restoring encrypted chat history failed");
        match e {
            HistoryError::Recovery {
                attempts_remaining: Some(n),
                ..
            } if n <= 0 => self.set_history_state(HistoryState::Failed(
                "Too many wrong PINs: Messenger locked the backup. Reset your PIN in Messenger's \
                 settings, then log in again."
                    .into(),
            )),
            HistoryError::Recovery {
                code,
                attempts_remaining,
            } if code == vesta::WRONG_PIN => {
                // Shown again even when the attempts left did not change.
                self.history.state = HistoryState::Restoring;
                self.set_history_state(HistoryState::WrongPin {
                    attempts_left: attempts_remaining,
                });
            }
            // The HSM refused for another reason (busy, rate limited…): not a
            // wrong PIN, so the user is not pushed to try other PINs.
            HistoryError::Recovery { code, .. } => {
                self.set_history_state(HistoryState::AskPin);
                self.emit(UiEvent::Notice(format!(
                    "Messenger could not check the PIN right now ({code}). Try again later."
                )));
            }
            HistoryError::NoBackup => {
                self.history.backup = None;
                self.set_history_state(HistoryState::Unavailable);
            }
            HistoryError::Unavailable => self.set_history_state(HistoryState::Failed(
                "Messenger does not offer restoring to this session.".into(),
            )),
            other => {
                self.set_history_state(HistoryState::AskPin);
                self.emit(UiEvent::Notice(format!(
                    "Could not restore encrypted chat history: {other}"
                )));
            }
        }
    }

    fn history_page(&mut self, thread: ThreadKey, result: Result<Page, HistoryError>) {
        let cursor = self.history.threads.entry(thread).or_default();
        cursor.loading = false;
        let waiting = std::mem::take(&mut cursor.older_waiting);
        let page = match result {
            Ok(page) => page,
            Err(e) => {
                let has_more = match e {
                    HistoryError::ThreadNotFound => {
                        cursor.next = Some(None);
                        false
                    }
                    HistoryError::ArchiveDeleted | HistoryError::BackupMismatch => {
                        self.backup_reset();
                        false
                    }
                    // Maybe only for now (network, server): the UI may ask
                    // again, until too many pages failed in a row.
                    other => {
                        tracing::warn!(thread, error = %other, "loading backed-up messages failed");
                        cursor.failures += 1;
                        cursor.failures < PAGE_FAILURES
                    }
                };
                if waiting {
                    self.emit(UiEvent::OlderLoaded { thread, has_more });
                }
                return;
            }
        };
        cursor.next = Some(page.older);
        cursor.failures = 0;
        // Merged into the device as it is now: pages of other chats may have
        // added epochs since this one was asked for.
        if !page.epochs.is_empty()
            && let Some(device) = &mut self.history.device
        {
            for epoch in page.epochs {
                device.epochs.entry(epoch.id.clone()).or_insert(epoch);
            }
            if let Some(account) = &self.history.account {
                save(account.fbid, device);
            }
        }
        let count = page.messages.len();
        self.show_restored(thread, page.messages);
        tracing::debug!(
            thread,
            count,
            more = page.older.is_some(),
            "backed-up messages loaded"
        );
        if waiting {
            self.emit(UiEvent::OlderLoaded {
                thread,
                has_more: page.older.is_some(),
            });
        }
    }

    /// Put a page of restored messages in their chat, without making it unread.
    fn show_restored(&mut self, thread: ThreadKey, messages: Vec<Restored>) {
        let is_group = self.mapper.thread(thread).is_some_and(|t| t.is_group);
        let was_unread = self.mapper.thread(thread).is_some_and(|t| t.unread);
        let me = self.mapper.me();
        for r in messages {
            // One removed for us stays removed.
            // A message this computer already has stays as it is, with its
            // reactions and edits: those arrived live too, and the backup can
            // be behind them. A placeholder for one it could not decrypt is
            // replaced.
            let known = |id: &str| {
                self.mapper.is_removed(thread, id)
                    || self
                        .mapper
                        .message(thread, id)
                        .is_some_and(|m| m.text != UNDECRYPTABLE_TEXT)
            };
            if known(&r.message.message_id) || r.message.other_id.as_deref().is_some_and(known) {
                continue;
            }
            for action in restored_actions(r, thread, is_group, me) {
                self.apply_action(action);
            }
        }
        if !was_unread {
            let read_to = self.mapper.thread(thread).map_or(0, |t| t.last_activity_ms);
            if let Some(ev) = self.mapper.mark_read(thread, read_to) {
                self.emit(ev);
            }
        }
    }

    /// The backup was reset (a new PIN, or deleted): forget this computer's
    /// device in it and look again.
    fn backup_reset(&mut self) {
        tracing::info!("the encrypted chat backup was reset");
        if let Err(e) = store::delete_e2ee_backup() {
            tracing::warn!(
                error = format!("{e:#}"),
                "could not delete the backup device"
            );
        }
        self.emit(UiEvent::Notice(
            "Messenger's encrypted chat backup changed: enter your PIN again to restore older messages."
                .into(),
        ));
        if let (Some(account), Some(http)) =
            (self.history.account.clone(), self.history.http.clone())
        {
            let open = self.history.open;
            self.start_history(account, http);
            self.history.open = open;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::convert::{Incoming, MessageRef};
    use crate::e2ee::history::archive::Item;

    fn item(id: &str, sender: i64, ts: i64, content: Content) -> Item {
        Item {
            message_id: id.into(),
            other_id: None,
            sender_id: sender,
            timestamp_ms: ts,
            incoming: Incoming {
                content: Some(content),
                ..Default::default()
            },
        }
    }

    fn target(id: &str) -> MessageRef {
        MessageRef {
            id: id.into(),
            sender: String::new(),
        }
    }

    #[test]
    fn a_restored_message_comes_with_its_reactions_and_edits() {
        let r = Restored {
            message: item("m1", 5, 1000, Content::Text("hi".into())),
            supplementals: vec![
                item(
                    "e2",
                    5,
                    3000,
                    Content::Edit {
                        target: target("m1"),
                        text: "hello!".into(),
                    },
                ),
                item(
                    "e1",
                    5,
                    2000,
                    Content::Edit {
                        target: target("m1"),
                        text: "hello".into(),
                    },
                ),
                // Only the sender edits their message; reactions name it.
                item(
                    "e3",
                    6,
                    4000,
                    Content::Edit {
                        target: target("m1"),
                        text: "no".into(),
                    },
                ),
                item(
                    "r1",
                    6,
                    1500,
                    Content::Reaction {
                        target: target("m1"),
                        emoji: "👍".into(),
                    },
                ),
                item(
                    "r2",
                    6,
                    1600,
                    Content::Reaction {
                        target: target("other"),
                        emoji: "😮".into(),
                    },
                ),
            ],
        };
        let actions = restored_actions(r, 5, false, 9);
        assert_eq!(actions.len(), 4);
        assert!(matches!(&actions[0], Action::Show { message, .. }
            if message.id == "m1" && message.text == "hi" && !message.outgoing && message.timestamp_ms == 1000));
        assert!(matches!(&actions[1], Action::React { actor: 6, emoji, .. } if emoji == "👍"));
        assert!(matches!(&actions[2], Action::Edit { text, .. } if text == "hello"));
        assert!(matches!(&actions[3], Action::Edit { text, .. } if text == "hello!"));
    }

    #[test]
    fn supplementals_without_a_target_are_about_their_message() {
        let restored = |content| Restored {
            message: item("m1", 5, 1000, Content::Text("hi".into())),
            supplementals: vec![item("s", 5, 2000, content)],
        };
        let actions = restored_actions(
            restored(Content::Reaction {
                target: target(""),
                emoji: "👍".into(),
            }),
            5,
            false,
            9,
        );
        assert!(matches!(&actions[1], Action::React { target, .. } if target == "m1"));
        let actions = restored_actions(
            restored(Content::Edit {
                target: target(""),
                text: "hello".into(),
            }),
            5,
            false,
            9,
        );
        assert!(matches!(&actions[1], Action::Edit { target, .. } if target == "m1"));
        let unsent = restored(Content::Revoke { target: target("") });
        assert!(restored_actions(unsent, 5, false, 9).is_empty());
    }

    #[test]
    fn unsent_messages_are_left_out_and_ours_are_outgoing() {
        let unsent = Restored {
            message: item("m1", 9, 1000, Content::Text("oops".into())),
            supplementals: vec![item(
                "u",
                9,
                2000,
                Content::Revoke {
                    target: target("m1"),
                },
            )],
        };
        assert!(restored_actions(unsent, 5, false, 9).is_empty());
        let ours = Restored {
            message: item("m2", 9, 1000, Content::Text("mine".into())),
            supplementals: vec![],
        };
        assert!(
            matches!(&restored_actions(ours, 5, false, 9)[0], Action::Show { message, .. } if message.outgoing)
        );
    }

    #[test]
    fn saved_devices_belong_to_their_account() {
        let saved = Saved {
            fbid: "7".into(),
            device: Device {
                id: "d".into(),
                ..Default::default()
            },
        };
        let json = serde_json::to_string(&saved).unwrap();
        let back: Saved = serde_json::from_str(&json).unwrap();
        assert_eq!(back.fbid, "7");
        assert_eq!(back.device.id, "d");
    }
}
