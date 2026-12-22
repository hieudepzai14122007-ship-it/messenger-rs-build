//! Demo backend: a believable fake Messenger session with no network access.
//!
//! Same contract as `backend::spawn`: a thread reads [`UiCommand`]s and answers with
//! [`UiEvent`]s, calling `ctx.request_repaint()` after each event.
//!
//! What it simulates:
//! - LoadingPage -> Connecting -> Connected, `Me`, 12 chats (groups and 1:1s, some unread,
//!   Vietnamese and English). One is end-to-end encrypted: it works like the others, has
//!   no older history (like on a newly set up computer) and starts with a message that
//!   could not be decrypted.
//! - A page of recent messages on `OpenThread`, two older pages on `LoadOlder`.
//! - `SendText`: echoed as pending, confirmed after 600 ms; every 5th send fails.
//! - `SendFile`: a pending photo/video with a fake upload progress, then confirmed.
//! - `SendVoice`: the same for a recorded voice message (kept in the temp folder).
//! - Voice messages from others play a voice-like sound made up here (`demo:voice`).
//! - Photos, videos and stickers have pictures drawn here (`demo:` URLs); local files
//!   being sent are decoded for real.
//! - Replies, reactions, edits and unsends act on the demo chats; pasted images are
//!   sent like files.
//! - After you send a message in the open chat, the other side "sees" it, types and
//!   answers (sometimes quoting you or reacting to your message).
//! - Some messages start with reactions, quotes or an "edited" mark.
//! - An incoming message in some chat every ~20 s.
//! - Typing `/disconnect` in any chat simulates a dropped connection (Retry reconnects),
//!   `/expire` simulates expired cookies (back to the login screen).

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::model::{
    AttachmentKind, AttachmentSummary, ChatMessage, ConnState, DecodedAudio, DecodedImage,
    EncryptionState, ImageKey, LIKE_STICKER_ID, MediaSource, Person, Poll, PollOption, PollVote,
    Presence, Privacy, Reaction, ReadReceipt, ReplyTo, Sticker, StickerPack, ThreadKey,
    ThreadSummary, UiCommand, UiEvent,
};

/// The chat whose latest message follows a voice message.
const VOICE_CHAT: &str = "Nguyễn Thị Hằng";
/// The chat that is a message request (someone who is not a friend).
const REQUEST_CHAT: &str = "Kevin Tran";
/// Nicknames: the chat, whose, and what they are called there.
const NICKNAMES: &[(&str, &str, &str)] = &[
    ("Sarah Johnson", "Sarah Johnson", "Sunny Sarah"),
    ("Team Rust Hà Nội", "Đỗ Minh Tuấn", "Sếp Tuấn"),
];
/// The group with a poll in it.
const POLL_CHAT: &str = "Team Rust Hà Nội";

/// Demo session that starts logged in (`--demo`).
pub fn spawn(ctx: egui::Context) -> (Sender<UiCommand>, Receiver<UiEvent>) {
    start(ctx, true)
}

/// Demo session that starts at the login screen (`--demo-login`). Any cookies containing
/// `c_user` and `xs` log in; `xs=expired` fails like expired cookies would.
pub fn spawn_logged_out(ctx: egui::Context) -> (Sender<UiCommand>, Receiver<UiEvent>) {
    start(ctx, false)
}

fn start(ctx: egui::Context, logged_in: bool) -> (Sender<UiCommand>, Receiver<UiEvent>) {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("demo-backend".into())
        .spawn(move || Demo::new(ctx, ev_tx).run(cmd_rx, logged_in))
        .expect("spawn demo backend thread");
    (cmd_tx, ev_rx)
}

pub(crate) const MY_ID: i64 = 100_004_211_337;
const MY_NAME: &str = "Minh Trần";
const PAGE_SIZE: usize = 18;
const OLDER_PAGES: usize = 2;
const SEND_DELAY: Duration = Duration::from_millis(600);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Vi,
    En,
}

/// Who shows as active in the demo: (chat, minutes since they were active;
/// 0 for active now).
const DEMO_ACTIVE: &[(&str, i64)] = &[
    ("Nguyễn Thị Hằng", 0),
    ("Sarah Johnson", 0),
    ("Lê Hoàng Phúc", 12),
];

struct DemoThread {
    summary: ThreadSummary,
    lang: Lang,
    /// Other participants (id, name).
    people: Vec<(i64, String)>,
    /// Messages the UI may see (recent page + older pages already served), oldest first.
    messages: Vec<ChatMessage>,
    /// Older pages not served yet; the last one is the next to serve.
    older: Vec<Vec<ChatMessage>>,
    /// Where the other people have read up to.
    receipts: Vec<ReadReceipt>,
    /// The admins of a group: its first member, and us in the group with a poll.
    admins: Vec<i64>,
}

#[derive(Debug)]
enum Action {
    Connecting,
    Connected,
    OpenDone(ThreadKey),
    OlderDone(ThreadKey),
    SendDone {
        thread: ThreadKey,
        otid: String,
        text: String,
        attachments: Vec<AttachmentSummary>,
        reply_to: Option<ReplyTo>,
        fail: bool,
    },
    /// One step of a fake upload (`step` of 10).
    Upload {
        thread: ThreadKey,
        otid: String,
        attachment: AttachmentSummary,
        reply_to: Option<ReplyTo>,
        total: u64,
        step: u64,
    },
    /// The other side of a chat reads what we sent.
    Seen(ThreadKey),
    /// Someone starts typing an answer.
    TypingStart(ThreadKey, i64),
    /// ... and sends it, maybe quoting or reacting to our message `mine`.
    Answer {
        thread: ThreadKey,
        who: i64,
        mine: String,
    },
    Incoming,
    Reconnect(u32),
}

struct Demo {
    ctx: egui::Context,
    tx: Sender<UiEvent>,
    rng: Rng,
    threads: Vec<DemoThread>,
    timers: Vec<(Instant, Action)>,
    sends: u32,
    /// @mentions of messages being sent, by otid.
    sending_mentions: HashMap<String, Vec<crate::model::Mention>>,
    open: Option<ThreadKey>,
    logged_in: bool,
    connected: bool,
    next_mid: u64,
    /// Chats where a scripted answer is on its way.
    answering: Vec<ThreadKey>,
    privacy: Privacy,
}

impl Demo {
    fn new(ctx: egui::Context, tx: Sender<UiEvent>) -> Self {
        let seed = now_ms() as u64 ^ 0x9e37_79b9_7f4a_7c15;
        let mut demo = Self {
            ctx,
            tx,
            rng: Rng(seed | 1),
            threads: Vec::new(),
            timers: Vec::new(),
            sends: 0,
            sending_mentions: HashMap::new(),
            open: None,
            logged_in: false,
            connected: false,
            next_mid: 1,
            answering: Vec::new(),
            privacy: Privacy::default(),
        };
        demo.threads = demo.make_threads();
        demo
    }

    fn run(mut self, rx: Receiver<UiCommand>, logged_in: bool) {
        if logged_in {
            self.begin_login();
        } else {
            self.emit(UiEvent::State(ConnState::LoggedOut));
        }
        loop {
            let timeout = self
                .timers
                .iter()
                .map(|(at, _)| at.saturating_duration_since(Instant::now()))
                .min()
                .unwrap_or(Duration::from_secs(3600));
            match rx.recv_timeout(timeout) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.fire_due_timers();
        }
    }

    /// The people in `DEMO_ACTIVE`, as Messenger's presence rows would say.
    fn demo_presence(&self) -> UiEvent {
        let now = now_ms();
        let people = DEMO_ACTIVE
            .iter()
            .filter_map(|&(name, minutes)| {
                let t = self.threads.iter().find(|t| t.summary.name == name)?;
                let last_active_ms = now - minutes * 60_000;
                Some(Presence {
                    user_id: t.summary.key,
                    last_active_ms,
                    active_until_ms: if minutes == 0 { now + 3_600_000 } else { 0 },
                })
            })
            .collect();
        UiEvent::Presence {
            clear: true,
            people,
        }
    }

    fn emit(&self, event: UiEvent) {
        if self.tx.send(event).is_ok() {
            self.ctx.request_repaint();
        }
    }

    fn after(&mut self, delay: Duration, action: Action) {
        self.timers.push((Instant::now() + delay, action));
    }

    fn fire_due_timers(&mut self) {
        let now = Instant::now();
        let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.timers)
            .into_iter()
            .partition(|(at, _)| *at <= now);
        self.timers = rest;
        let mut due = due;
        due.sort_by_key(|(at, _)| *at);
        for (_, action) in due {
            self.fire(action);
        }
    }

    fn handle(&mut self, cmd: UiCommand) {
        // A draft is typed text: not even demo text goes in the log.
        if !matches!(cmd, UiCommand::SetDraft { .. }) {
            tracing::debug!(?cmd, "demo backend command");
        }
        match cmd {
            UiCommand::LoginWithFacebook => {
                self.handle(UiCommand::Login {
                    cookies: "c_user=1; xs=demo".into(),
                });
            }
            UiCommand::Login { cookies } => {
                if self.logged_in {
                    return;
                }
                if cookies.trim().is_empty() {
                    self.emit(UiEvent::State(ConnState::Failed(
                        "No cookies were given.".into(),
                    )));
                } else if !cookies.contains("c_user") {
                    self.emit(UiEvent::State(ConnState::Failed(
                        "The c_user cookie is missing.".into(),
                    )));
                } else if !cookies.contains("xs") {
                    self.emit(UiEvent::State(ConnState::Failed(
                        "The xs cookie is missing.".into(),
                    )));
                } else if cookies.contains("expired") {
                    self.emit(UiEvent::State(ConnState::LoadingPage));
                    std::thread::sleep(Duration::from_millis(500));
                    self.emit(UiEvent::State(ConnState::Failed(
                        "Session expired: Facebook did not accept these cookies. \
                         Log in again in your browser and copy fresh ones."
                            .into(),
                    )));
                } else {
                    self.begin_login();
                }
            }
            UiCommand::Logout => {
                self.logged_in = false;
                self.connected = false;
                self.open = None;
                self.timers.clear();
                self.emit(UiEvent::State(ConnState::LoggedOut));
            }
            UiCommand::OpenThread { thread } => {
                self.open = Some(thread);
                self.after(Duration::from_millis(250), Action::OpenDone(thread));
            }
            UiCommand::MarkRead { thread } => {
                if let Some(t) = self.thread_mut(thread)
                    && t.summary.unread
                {
                    t.summary.unread = false;
                    t.summary.read_watermark_ms = t.summary.last_activity_ms;
                    let summary = t.summary.clone();
                    self.emit(UiEvent::ThreadsUpserted(vec![summary]));
                }
            }
            UiCommand::SetBlocked { thread, blocked } => {
                if let Some(t) = self.thread_mut(thread)
                    && !t.summary.is_group
                {
                    t.summary.blocked = blocked;
                    let summary = t.summary.clone();
                    self.emit(UiEvent::ThreadsUpserted(vec![summary]));
                }
            }
            UiCommand::Mute { thread, until_ms } => {
                if let Some(t) = self.thread_mut(thread) {
                    t.summary.muted_until_ms = until_ms;
                    let summary = t.summary.clone();
                    self.emit(UiEvent::ThreadsUpserted(vec![summary]));
                }
            }
            UiCommand::MarkUnread { thread } => {
                if let Some(t) = self.thread_mut(thread)
                    && !t.summary.unread
                {
                    t.summary.unread = true;
                    let summary = t.summary.clone();
                    self.emit(UiEvent::ThreadsUpserted(vec![summary]));
                }
            }
            UiCommand::DeleteThread { thread } => {
                self.threads.retain(|t| t.summary.key != thread);
                self.answering.retain(|&k| k != thread);
                if self.open == Some(thread) {
                    self.open = None;
                }
                self.emit(UiEvent::ThreadRemoved(thread));
            }
            UiCommand::AcceptRequest { thread } => {
                if let Some(t) = self.thread_mut(thread) {
                    t.summary.request = false;
                    let summary = t.summary.clone();
                    self.emit(UiEvent::ThreadsUpserted(vec![summary]));
                }
            }
            UiCommand::RenameGroup { thread, name } => {
                if let Some(t) = self.thread_mut(thread) {
                    t.summary.name = name;
                    let summary = t.summary.clone();
                    self.emit(UiEvent::ThreadsUpserted(vec![summary]));
                }
            }
            UiCommand::AddMembers { thread, people } => {
                let named: Vec<(i64, String)> = people
                    .into_iter()
                    .filter_map(|id| self.name_of(id).map(|name| (id, name)))
                    .collect();
                if let Some(t) = self.thread_mut(thread) {
                    for (id, name) in named {
                        if t.people.iter().any(|(p, _)| *p == id) {
                            continue;
                        }
                        t.receipts.push(ReadReceipt {
                            user_id: id,
                            name: name.clone(),
                            watermark_ms: 0,
                            picture_url: demo_face(&name),
                        });
                        t.people.push((id, name));
                    }
                    self.emit_receipts(thread);
                }
            }
            UiCommand::SetGroupPhoto { thread, photo } => {
                if let Some(t) = self.thread_mut(thread) {
                    // The demo shows a drawn one: only made-up pictures have links here.
                    t.summary.picture_url = photo.and_then(|_| demo_face("Group photo"));
                    let summary = t.summary.clone();
                    self.emit(UiEvent::ThreadsUpserted(vec![summary]));
                }
            }
            UiCommand::SetAdmin {
                thread,
                user_id,
                admin,
            } => {
                if let Some(t) = self.thread_mut(thread) {
                    t.admins.retain(|&a| a != user_id);
                    if admin {
                        t.admins.push(user_id);
                    }
                    let admins = t.admins.clone();
                    self.emit(UiEvent::GroupAdmins { thread, admins });
                }
            }
            UiCommand::RemoveMember { thread, user_id } => {
                if let Some(t) = self.thread_mut(thread) {
                    t.people.retain(|(id, _)| *id != user_id);
                    t.receipts.retain(|r| r.user_id != user_id);
                    self.emit_receipts(thread);
                }
            }
            UiCommand::LeaveGroup { thread } => {
                self.threads.retain(|t| t.summary.key != thread);
                self.answering.retain(|&k| k != thread);
                if self.open == Some(thread) {
                    self.open = None;
                }
                self.emit(UiEvent::ThreadRemoved(thread));
            }
            UiCommand::LoadStickerPacks => {
                let packs = DEMO_STICKER_PACKS
                    .iter()
                    .map(|(id, name)| StickerPack {
                        id: (*id).into(),
                        name: (*name).into(),
                    })
                    .collect();
                self.emit(UiEvent::StickerPacks(Ok(packs)));
            }
            UiCommand::LoadStickerPack { id } => {
                let label = DEMO_STICKER_PACKS
                    .iter()
                    .find(|(p, _)| *p == id)
                    .map_or("Sticker", |(_, name)| name);
                let stickers = (1..=16)
                    .map(|n| Sticker {
                        id: format!("{id}{n:02}"),
                        label: format!("{label} {n}"),
                        url: format!("demo:sticker/{id}-{n}?240x240"),
                        width: 240,
                        height: 240,
                        pack: String::new(),
                    })
                    .collect();
                self.emit(UiEvent::StickerPackLoaded {
                    id,
                    stickers: Ok(stickers),
                });
            }
            UiCommand::SendSticker {
                thread,
                otid,
                sticker,
                reply_to,
            } => {
                let reply_to = reply_to.and_then(|id| self.quote(thread, &id));
                let like = sticker.id == LIKE_STICKER_ID.to_string();
                let attachment = if like {
                    demo_media(
                        AttachmentKind::Sticker,
                        "Like",
                        "sticker/thumbs-up",
                        (120, 120),
                    )
                } else {
                    let url = Some(sticker.url.clone());
                    AttachmentSummary {
                        preview_url: url.clone(),
                        width: 240,
                        height: 240,
                        ..AttachmentSummary::new(AttachmentKind::Sticker, sticker.label, url)
                    }
                };
                let pending = ChatMessage {
                    id: otid.clone(),
                    otid: Some(otid.clone()),
                    thread,
                    sender_id: MY_ID,
                    sender_name: MY_NAME.into(),
                    text: if like { "👍".into() } else { String::new() },
                    timestamp_ms: now_ms(),
                    outgoing: true,
                    pending: true,
                    attachments: if like {
                        Vec::new()
                    } else {
                        vec![attachment.clone()]
                    },
                    reply_to: reply_to.clone(),
                    ..Default::default()
                };
                self.emit(UiEvent::MessagesUpserted {
                    thread,
                    messages: vec![pending],
                });
                self.after(
                    SEND_DELAY,
                    Action::SendDone {
                        thread,
                        otid,
                        text: String::new(),
                        attachments: vec![attachment],
                        reply_to,
                        fail: !self.connected,
                    },
                );
            }
            UiCommand::SearchPeople { query } => {
                let people = self.find_people(&query);
                self.emit(UiEvent::PeopleFound {
                    query,
                    people: Ok(people),
                });
            }
            UiCommand::StartChat { person } => self.start_chat(person),
            UiCommand::CreateGroup { people, name } => self.create_group(people, name),
            // Demo drafts live in the UI only.
            UiCommand::SetDraft { .. } => {}
            UiCommand::LoadOlder { thread } => {
                self.after(Duration::from_millis(900), Action::OlderDone(thread));
            }
            UiCommand::SendText {
                thread,
                text,
                otid,
                reply_to,
                mentions,
            } => {
                self.sends += 1;
                let fail = self.sends.is_multiple_of(5) || !self.connected;
                let reply_to = reply_to.and_then(|id| self.quote(thread, &id));
                // Echo the pending copy, like the real backend may do.
                let pending = ChatMessage {
                    id: otid.clone(),
                    otid: Some(otid.clone()),
                    thread,
                    sender_id: MY_ID,
                    sender_name: MY_NAME.into(),
                    text: text.clone(),
                    timestamp_ms: now_ms(),
                    outgoing: true,
                    pending: true,
                    failed: false,
                    attachments: Vec::new(),
                    reply_to: reply_to.clone(),
                    mentions: mentions.clone(),
                    ..Default::default()
                };
                self.sending_mentions.insert(otid.clone(), mentions);
                self.emit(UiEvent::MessagesUpserted {
                    thread,
                    messages: vec![pending],
                });
                self.after(
                    SEND_DELAY,
                    Action::SendDone {
                        thread,
                        otid,
                        text,
                        attachments: Vec::new(),
                        reply_to,
                        fail,
                    },
                );
            }
            UiCommand::SendFile {
                thread,
                path,
                otid,
                reply_to,
            } => self.send_demo_file(thread, path, otid, reply_to),
            UiCommand::Forward {
                from,
                message_id,
                to,
            } => {
                let found = self
                    .threads
                    .iter()
                    .find(|t| t.summary.key == from)
                    .and_then(|t| t.messages.iter().find(|m| m.id == message_id))
                    .cloned();
                let Some(m) = found else {
                    self.emit(UiEvent::Notice("That message is no longer here.".into()));
                    return;
                };
                // The demo sends the copy in one go (the real backend re-sends the
                // text, then each file).
                let otid = crate::model::new_otid();
                let pending = ChatMessage {
                    id: otid.clone(),
                    otid: Some(otid.clone()),
                    thread: to,
                    sender_id: MY_ID,
                    sender_name: MY_NAME.into(),
                    text: m.text.clone(),
                    timestamp_ms: now_ms(),
                    outgoing: true,
                    pending: true,
                    attachments: m.attachments.clone(),
                    ..Default::default()
                };
                self.emit(UiEvent::MessagesUpserted {
                    thread: to,
                    messages: vec![pending],
                });
                self.after(
                    SEND_DELAY,
                    Action::SendDone {
                        thread: to,
                        otid,
                        text: m.text,
                        attachments: m.attachments,
                        reply_to: None,
                        fail: false,
                    },
                );
            }
            UiCommand::SendPastedImage {
                thread,
                image,
                otid,
                reply_to,
            } => {
                let dir = std::env::temp_dir().join("messenger-native-demo");
                let path = dir.join(format!("pasted-{otid}.png"));
                let saved = super::media::encode_png(&image).and_then(|png| {
                    std::fs::create_dir_all(&dir)?;
                    std::fs::write(&path, png)?;
                    Ok(())
                });
                match saved {
                    Ok(()) => self.send_demo_file(thread, path, otid, reply_to),
                    Err(e) => self.emit(UiEvent::Notice(format!(
                        "Could not use the pasted image: {e:#}"
                    ))),
                }
            }
            UiCommand::React {
                thread,
                message_id,
                emoji,
            } => {
                let emoji = crate::proto::socket::strip_variation_selectors(&emoji);
                self.change_message(thread, &message_id, |m| {
                    m.reactions.retain(|r| r.actor_id != MY_ID);
                    if !emoji.is_empty() {
                        m.reactions.push(Reaction {
                            actor_id: MY_ID,
                            actor_name: "You".into(),
                            emoji,
                        });
                    }
                });
            }
            UiCommand::Unsend { thread, message_id } => {
                self.change_message(thread, &message_id, |m| {
                    m.unsent = true;
                    m.text.clear();
                    m.attachments.clear();
                    m.reactions.clear();
                    m.reply_to = None;
                    m.edited = false;
                });
            }
            UiCommand::CreatePoll {
                thread,
                question,
                options,
            } => self.create_poll(thread, question, options),
            UiCommand::VotePoll {
                thread,
                message_id,
                options,
            } => {
                self.change_message(thread, &message_id, |m| {
                    if let Some(p) = &mut m.poll {
                        super::polls::set_choices(p, MY_ID, &options, now_ms());
                    }
                });
            }
            UiCommand::DeleteForMe { thread, message_id } => {
                if let Some(t) = self.thread_mut(thread) {
                    t.messages.retain(|m| m.id != message_id);
                }
                self.emit(UiEvent::MessageRemoved {
                    thread,
                    id: message_id,
                });
            }
            UiCommand::Edit {
                thread,
                message_id,
                text,
            } => {
                self.change_message(thread, &message_id, |m| {
                    m.mentions = crate::mentions::carry_over(&m.text, &text, &m.mentions);
                    m.text = text;
                    m.edited = true;
                });
            }
            UiCommand::SetPrivacy(privacy) => self.privacy = privacy,
            UiCommand::Typing { .. } if !self.privacy.typing => {}
            UiCommand::Typing { thread, typing } => {
                tracing::debug!(thread, typing, "demo: we are typing");
            }
            UiCommand::SendVoice {
                thread,
                clip,
                otid,
                reply_to,
            } => {
                let reply_to = reply_to.and_then(|id| self.quote(thread, &id));
                let dir = std::env::temp_dir().join("messenger-native-demo");
                let path = dir.join(format!("voice-{otid}.ogg"));
                if let Err(e) =
                    std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, &*clip.ogg))
                {
                    self.emit(UiEvent::Notice(format!(
                        "Could not save the voice message: {e}"
                    )));
                    return;
                }
                let attachment = AttachmentSummary {
                    duration_ms: clip.duration_ms,
                    local_path: Some(path),
                    ..AttachmentSummary::new(AttachmentKind::Audio, "Voice message", None)
                };
                let pending = ChatMessage {
                    id: otid.clone(),
                    otid: Some(otid.clone()),
                    thread,
                    sender_id: MY_ID,
                    sender_name: MY_NAME.into(),
                    text: String::new(),
                    timestamp_ms: now_ms(),
                    outgoing: true,
                    pending: true,
                    failed: false,
                    attachments: vec![attachment.clone()],
                    reply_to: reply_to.clone(),
                    ..Default::default()
                };
                self.emit(UiEvent::MessagesUpserted {
                    thread,
                    messages: vec![pending],
                });
                self.fire(Action::Upload {
                    thread,
                    otid,
                    attachment,
                    reply_to,
                    total: clip.ogg.len() as u64,
                    step: 0,
                });
            }
            UiCommand::LoadAudio(source) => {
                let tx = self.tx.clone();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    let result = load_demo_audio(&source);
                    let _ = tx.send(UiEvent::AudioLoaded { source, result });
                    ctx.request_repaint();
                });
            }
            UiCommand::LoadImage(key) => {
                let tx = self.tx.clone();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    let result = load_demo_image(&key);
                    let _ = tx.send(UiEvent::ImageLoaded { key, result });
                    ctx.request_repaint();
                });
            }
            UiCommand::OpenMedia { save, .. } => {
                self.emit(UiEvent::Notice(format!(
                    "Demo mode: nothing to {}.",
                    if save { "save" } else { "open" }
                )));
            }
            UiCommand::CheckForUpdates => {
                self.emit(UiEvent::Update(crate::model::UpdateState::UpToDate));
            }
            UiCommand::InstallUpdate => {}
            UiCommand::RestoreHistory { .. } => {
                self.emit(UiEvent::Notice(
                    "Demo mode: there is no encrypted chat backup to restore.".into(),
                ));
            }
            UiCommand::Retry => {
                if self.logged_in && !self.connected {
                    self.timers
                        .retain(|(_, a)| !matches!(a, Action::Reconnect(_)));
                    self.emit(UiEvent::State(ConnState::Connecting));
                    self.after(Duration::from_millis(800), Action::Connected);
                }
            }
        }
    }

    fn send_demo_file(
        &mut self,
        thread: ThreadKey,
        path: std::path::PathBuf,
        otid: String,
        reply_to: Option<String>,
    ) {
        let reply_to = reply_to.and_then(|id| self.quote(thread, &id));
        let head = std::fs::read(&path)
            .map(|b| b[..b.len().min(32)].to_vec())
            .unwrap_or_default();
        let ftype = super::media::detect(&path, &head);
        let (width, height) = super::media::image_dimensions(&path).unwrap_or((0, 0));
        let total = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let voice = name.starts_with("voice-") && name.ends_with(".ogg");
        let attachment = AttachmentSummary {
            width,
            height,
            duration_ms: if voice {
                std::fs::read(&path)
                    .ok()
                    .and_then(|b| crate::audio::decode::ogg_opus_duration_ms(&b))
                    .unwrap_or(0)
            } else {
                0
            },
            local_path: Some(path.clone()),
            ..AttachmentSummary::new(
                ftype.kind,
                if voice { "Voice message".into() } else { name },
                None,
            )
        };
        let pending = ChatMessage {
            id: otid.clone(),
            otid: Some(otid.clone()),
            thread,
            sender_id: MY_ID,
            sender_name: MY_NAME.into(),
            text: String::new(),
            timestamp_ms: now_ms(),
            outgoing: true,
            pending: true,
            failed: false,
            attachments: vec![attachment.clone()],
            reply_to: reply_to.clone(),
            ..Default::default()
        };
        self.emit(UiEvent::MessagesUpserted {
            thread,
            messages: vec![pending],
        });
        self.fire(Action::Upload {
            thread,
            otid,
            attachment,
            reply_to,
            total,
            step: 0,
        });
    }

    /// The quote shown above a reply to `id`.
    fn quote(&self, thread: ThreadKey, id: &str) -> Option<ReplyTo> {
        let t = self.threads.iter().find(|t| t.summary.key == thread)?;
        t.messages.iter().find(|m| m.id == id).map(quote_of)
    }

    /// Change a message of a demo chat and send the new version to the UI.
    fn change_message(&mut self, thread: ThreadKey, id: &str, f: impl FnOnce(&mut ChatMessage)) {
        let Some(t) = self.thread_mut(thread) else {
            return;
        };
        let Some(m) = t.messages.iter_mut().find(|m| m.id == id) else {
            return;
        };
        f(m);
        let m = m.clone();
        self.emit(UiEvent::MessagesUpserted {
            thread,
            messages: vec![m],
        });
    }

    fn begin_login(&mut self) {
        self.logged_in = true;
        self.emit(UiEvent::State(ConnState::LoadingPage));
        self.after(Duration::from_millis(500), Action::Connecting);
    }

    fn fire(&mut self, action: Action) {
        match action {
            Action::Connecting => {
                self.emit(UiEvent::Me {
                    user_id: MY_ID,
                    name: MY_NAME.into(),
                });
                let summaries = self.threads.iter().map(|t| t.summary.clone()).collect();
                self.emit(UiEvent::ThreadsUpserted(summaries));
                for t in self.threads.iter().filter(|t| t.summary.is_group) {
                    self.emit(UiEvent::GroupAdmins {
                        thread: t.summary.key,
                        admins: t.admins.clone(),
                    });
                }
                for (chat, person, nickname) in NICKNAMES {
                    let Some(t) = self.threads.iter().find(|t| t.summary.name == *chat) else {
                        continue;
                    };
                    let member = t.people.iter().find(|(_, name)| name == person);
                    let mut nicknames =
                        vec![(member.map_or(MY_ID, |(id, _)| *id), nickname.to_string())];
                    if t.summary.is_group {
                        nicknames.push((MY_ID, "Newbie".into()));
                    } else {
                        // A real one-to-one chat goes by the person's id.
                        nicknames.push((t.summary.key, nickname.to_string()));
                    }
                    self.emit(UiEvent::Nicknames {
                        thread: t.summary.key,
                        nicknames,
                    });
                }
                self.emit(UiEvent::State(ConnState::Connecting));
                self.after(Duration::from_millis(900), Action::Connected);
            }
            Action::Connected => {
                let first = !self.connected
                    && !self
                        .timers
                        .iter()
                        .any(|(_, a)| matches!(a, Action::Incoming));
                self.connected = true;
                self.emit(UiEvent::State(ConnState::Connected));
                self.emit(UiEvent::Encryption(EncryptionState::Ready));
                if first {
                    self.emit(UiEvent::Notice(
                        "Demo mode: all chats and people here are made up.".into(),
                    ));
                    self.emit(self.demo_presence());
                    let delay = self.incoming_delay();
                    self.after(delay, Action::Incoming);
                }
            }
            Action::OpenDone(key) => {
                let Some(t) = self.thread_mut(key) else {
                    return;
                };
                t.summary.unread = false;
                let messages = t.messages.clone();
                let summary = t.summary.clone();
                let receipts = t.receipts.clone();
                self.emit(UiEvent::ThreadsUpserted(vec![summary]));
                self.emit(UiEvent::MessagesUpserted {
                    thread: key,
                    messages,
                });
                self.emit(UiEvent::ReadReceipts {
                    thread: key,
                    receipts,
                });
            }
            Action::OlderDone(key) => {
                let Some(t) = self.thread_mut(key) else {
                    return;
                };
                let page = t.older.pop().unwrap_or_default();
                let has_more = !t.older.is_empty();
                let mut all = page.clone();
                all.append(&mut t.messages);
                t.messages = all;
                if !page.is_empty() {
                    self.emit(UiEvent::MessagesUpserted {
                        thread: key,
                        messages: page,
                    });
                }
                self.emit(UiEvent::OlderLoaded {
                    thread: key,
                    has_more,
                });
            }
            Action::SendDone {
                thread,
                otid,
                text,
                attachments,
                reply_to,
                fail,
            } => self.finish_send(thread, otid, text, attachments, reply_to, fail),
            Action::Upload {
                thread,
                otid,
                attachment,
                reply_to,
                total,
                step,
            } => {
                if !self.connected {
                    self.finish_send(thread, otid, String::new(), Vec::new(), None, true);
                    return;
                }
                self.emit(UiEvent::UploadProgress {
                    thread,
                    otid: otid.clone(),
                    sent: total * step / 10,
                    total,
                });
                let next = if step < 10 {
                    Action::Upload {
                        thread,
                        otid,
                        attachment,
                        reply_to,
                        total,
                        step: step + 1,
                    }
                } else {
                    Action::SendDone {
                        thread,
                        otid,
                        text: String::new(),
                        attachments: vec![attachment],
                        reply_to,
                        fail: false,
                    }
                };
                self.after(Duration::from_millis(150), next);
            }
            Action::Seen(key) => {
                let ts = now_ms();
                let Some(t) = self.thread_mut(key) else {
                    return;
                };
                for r in &mut t.receipts {
                    r.watermark_ms = r.watermark_ms.max(ts);
                }
                let receipts = t.receipts.clone();
                self.emit(UiEvent::ReadReceipts {
                    thread: key,
                    receipts,
                });
            }
            Action::TypingStart(key, who) => self.typing(key, who, true),
            Action::Answer { thread, who, mine } => {
                self.answering.retain(|k| *k != thread);
                self.typing(thread, who, false);
                if !self.connected {
                    return;
                }
                // Sometimes a reaction to our message, sometimes a quote of it.
                let roll = self.rng.below(3);
                if roll == 0 {
                    let emoji = ["\u{2764}", "\u{1f606}", "\u{1f44d}"][self.rng.below(3)];
                    let name = self.person(thread, who);
                    self.change_message(thread, &mine, |m| {
                        m.reactions.retain(|r| r.actor_id != who);
                        m.reactions.push(Reaction {
                            actor_id: who,
                            actor_name: name,
                            emoji: emoji.into(),
                        });
                    });
                }
                let quote = (roll == 1).then(|| self.quote(thread, &mine)).flatten();
                self.incoming_in(thread, Some(who), quote);
            }
            Action::Incoming => {
                if self.connected {
                    self.incoming();
                }
                let delay = self.incoming_delay();
                self.after(delay, Action::Incoming);
            }
            Action::Reconnect(attempt) => {
                if self.connected || !self.logged_in {
                    return;
                }
                let error = if attempt == 1 {
                    "connection reset by peer"
                } else {
                    "dial wss://gateway.facebook.com: timed out"
                };
                self.emit(UiEvent::State(ConnState::Reconnecting {
                    attempt,
                    error: error.into(),
                }));
                self.emit(UiEvent::Encryption(EncryptionState::Failed(error.into())));
                if attempt < 3 {
                    self.after(
                        Duration::from_secs(2 * u64::from(attempt)),
                        Action::Reconnect(attempt + 1),
                    );
                }
            }
        }
    }

    fn finish_send(
        &mut self,
        thread: ThreadKey,
        otid: String,
        text: String,
        attachments: Vec<AttachmentSummary>,
        reply_to: Option<ReplyTo>,
        fail: bool,
    ) {
        if fail {
            let reason = if self.connected {
                "Demo: every 5th message fails to send."
            } else {
                "Not connected."
            };
            self.emit(UiEvent::SendResult {
                thread,
                otid,
                result: Err(reason.into()),
            });
            return;
        }
        let mid = self.mid();
        let ts = now_ms();
        let mentions = self.sending_mentions.remove(&otid).unwrap_or_default();
        let Some(t) = self.thread_mut(thread) else {
            return;
        };
        let msg = ChatMessage {
            id: mid.clone(),
            otid: Some(otid.clone()),
            thread,
            sender_id: MY_ID,
            sender_name: MY_NAME.into(),
            text: text.clone(),
            timestamp_ms: ts,
            outgoing: true,
            pending: false,
            failed: false,
            attachments,
            reply_to,
            mentions,
            ..Default::default()
        };
        t.messages.push(msg.clone());
        t.summary.snippet = snippet_for(t.lang, false, &msg);
        t.summary.last_activity_ms = ts;
        t.summary.unread = false;
        let summary = t.summary.clone();
        self.emit(UiEvent::MessagesUpserted {
            thread,
            messages: vec![msg],
        });
        self.emit(UiEvent::SendResult {
            thread,
            otid,
            result: Ok(mid.clone()),
        });
        self.emit(UiEvent::ThreadsUpserted(vec![summary]));

        match text.trim() {
            "/disconnect" => {
                self.connected = false;
                self.after(Duration::from_millis(300), Action::Reconnect(1));
            }
            "/expire" => {
                self.logged_in = false;
                self.connected = false;
                self.timers.clear();
                self.emit(UiEvent::State(ConnState::Failed(
                    "Session expired: Facebook logged this session out. Log in again.".into(),
                )));
            }
            _ if self.open == Some(thread) && !self.answering.contains(&thread) => {
                // The other side reads it, types for a while and answers.
                let Some(t) = self.thread_mut(thread) else {
                    return;
                };
                let who = t.people[0].0;
                self.answering.push(thread);
                self.after(Duration::from_millis(1_200), Action::Seen(thread));
                self.after(
                    Duration::from_millis(2_400),
                    Action::TypingStart(thread, who),
                );
                self.after(
                    Duration::from_millis(6_500),
                    Action::Answer {
                        thread,
                        who,
                        mine: mid,
                    },
                );
            }
            _ => {}
        }
    }

    fn person(&self, thread: ThreadKey, id: i64) -> String {
        self.threads
            .iter()
            .find(|t| t.summary.key == thread)
            .and_then(|t| t.people.iter().find(|p| p.0 == id))
            .map(|p| p.1.clone())
            .unwrap_or_default()
    }

    fn typing(&mut self, thread: ThreadKey, who: i64, typing: bool) {
        let name = self.person(thread, who);
        self.emit(UiEvent::Typing {
            thread,
            user_id: who,
            name,
            typing,
        });
    }

    fn incoming(&mut self) {
        let candidates: Vec<usize> = (0..self.threads.len())
            .filter(|&i| !self.answering.contains(&self.threads[i].summary.key))
            .collect();
        if candidates.is_empty() {
            return;
        }
        let idx = candidates[self.rng.below(candidates.len())];
        let key = self.threads[idx].summary.key;
        self.incoming_in(key, None, None);
    }

    /// A new message from someone in a chat (`who`, or anyone), maybe quoting a message.
    fn incoming_in(&mut self, key: ThreadKey, who: Option<i64>, quote: Option<ReplyTo>) {
        let Some(idx) = self.threads.iter().position(|t| t.summary.key == key) else {
            return;
        };
        let mid = self.mid();
        let ts = now_ms();
        let (who, text, attachment) = {
            let t = &self.threads[idx];
            let who = who
                .and_then(|id| t.people.iter().find(|p| p.0 == id).cloned())
                .unwrap_or_else(|| t.people[self.rng.below(t.people.len())].clone());
            let pool = if t.lang == Lang::Vi {
                VI_LINES
            } else {
                EN_LINES
            };
            let text = pool[self.rng.below(pool.len())].to_string();
            let attachment =
                (quote.is_none() && self.rng.below(6) == 0).then(|| photo(t.lang, &mut self.rng));
            (who, text, attachment)
        };
        let t = &mut self.threads[idx];
        let (text, attachments) = match attachment {
            Some(a) => (String::new(), vec![a]),
            None => (text, Vec::new()),
        };
        let msg = ChatMessage {
            id: mid,
            otid: None,
            thread: key,
            sender_id: who.0,
            sender_name: who.1.clone(),
            text: text.clone(),
            timestamp_ms: ts,
            outgoing: false,
            pending: false,
            failed: false,
            attachments,
            reply_to: quote,
            ..Default::default()
        };
        t.messages.push(msg.clone());
        t.summary.snippet = snippet_for(t.lang, t.summary.is_group, &msg);
        t.summary.last_activity_ms = ts;
        // Also in the open chat: the UI says when it is read.
        t.summary.unread = true;
        // Writing a message means having read the chat.
        if let Some(r) = t.receipts.iter_mut().find(|r| r.user_id == who.0) {
            r.watermark_ms = ts;
        }
        let summary = t.summary.clone();
        let receipts = t.receipts.clone();
        tracing::debug!(thread = key, "demo incoming message");
        self.emit(UiEvent::MessagesUpserted {
            thread: key,
            messages: vec![msg],
        });
        self.emit(UiEvent::ThreadsUpserted(vec![summary]));
        self.emit(UiEvent::ReadReceipts {
            thread: key,
            receipts,
        });
    }

    fn incoming_delay(&mut self) -> Duration {
        Duration::from_millis(17_000 + self.rng.below(6_000) as u64)
    }

    /// Everyone in the one-to-one demo chats, and a few people with no chat
    /// yet, whose name has `query` in it.
    /// The name of someone the demo knows: in a chat, or one of the people
    /// a search can find.
    fn name_of(&self, id: i64) -> Option<String> {
        self.threads
            .iter()
            .flat_map(|t| &t.people)
            .find(|(p, _)| *p == id)
            .map(|(_, name)| name.clone())
            .or_else(|| {
                let i = usize::try_from(id - 300_000).ok()?;
                NEW_PEOPLE.get(i).map(|(name, _)| (*name).to_string())
            })
    }

    fn emit_receipts(&mut self, thread: ThreadKey) {
        if let Some(t) = self.threads.iter().find(|t| t.summary.key == thread) {
            let receipts = t.receipts.clone();
            self.emit(UiEvent::ReadReceipts { thread, receipts });
        }
    }

    fn find_people(&self, query: &str) -> Vec<Person> {
        let query = query.trim().to_lowercase();
        let in_chats = self
            .threads
            .iter()
            .filter(|t| !t.summary.is_group)
            .filter_map(|t| t.people.first())
            .map(|(id, name)| (*id, name.clone(), "Friends on Messenger"));
        let others = NEW_PEOPLE
            .iter()
            .enumerate()
            .map(|(i, (name, detail))| (300_000 + i as i64, (*name).to_string(), *detail));
        in_chats
            .chain(others)
            .filter(|(_, name, _)| !query.is_empty() && name.to_lowercase().contains(&query))
            .map(|(id, name, detail)| Person {
                id,
                picture_url: demo_face(&name),
                name,
                detail: detail.into(),
            })
            .collect()
    }

    /// Open the chat with someone found: theirs, or a new empty one.
    fn start_chat(&mut self, person: Person) {
        let existing = self
            .threads
            .iter()
            .find(|t| !t.summary.is_group && t.people.first().is_some_and(|p| p.0 == person.id))
            .or_else(|| self.threads.iter().find(|t| t.summary.key == person.id))
            .map(|t| t.summary.key);
        if let Some(key) = existing {
            self.emit(UiEvent::ChatStarted(key));
            return;
        }
        let thread = DemoThread {
            summary: ThreadSummary {
                key: person.id,
                name: person.name.clone(),
                snippet: String::new(),
                last_activity_ms: now_ms(),
                unread: false,
                is_group: false,
                encrypted: true,
                picture_url: person.picture_url.clone(),
                muted_until_ms: 0,
                request: false,
                read_watermark_ms: 0,
                blocked: false,
                real_name: None,
            },
            lang: Lang::En,
            people: vec![(person.id, person.name)],
            messages: Vec::new(),
            older: Vec::new(),
            receipts: Vec::new(),
            admins: Vec::new(),
        };
        self.emit(UiEvent::ThreadsUpserted(vec![thread.summary.clone()]));
        self.threads.push(thread);
        self.emit(UiEvent::ChatStarted(person.id));
    }

    /// A new group with these people, empty.
    fn create_group(&mut self, people: Vec<Person>, name: String) {
        let key = 9_000_000 + self.threads.len() as i64;
        let name = match name.trim() {
            "" => people
                .iter()
                .map(|p| p.name.split_whitespace().next().unwrap_or(&p.name))
                .collect::<Vec<_>>()
                .join(", "),
            n => n.to_string(),
        };
        let receipts = people
            .iter()
            .map(|p| ReadReceipt {
                user_id: p.id,
                name: p.name.clone(),
                watermark_ms: 0,
                picture_url: demo_face(&p.name),
            })
            .collect();
        let thread = DemoThread {
            summary: ThreadSummary {
                key,
                name,
                snippet: String::new(),
                last_activity_ms: now_ms(),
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
            lang: Lang::En,
            people: people.into_iter().map(|p| (p.id, p.name)).collect(),
            messages: Vec::new(),
            older: Vec::new(),
            receipts,
            admins: vec![MY_ID],
        };
        self.emit(UiEvent::ThreadsUpserted(vec![thread.summary.clone()]));
        self.threads.push(thread);
        self.emit_receipts(key);
        self.emit(UiEvent::GroupAdmins {
            thread: key,
            admins: vec![MY_ID],
        });
        self.emit(UiEvent::ChatStarted(key));
    }

    fn thread_mut(&mut self, key: ThreadKey) -> Option<&mut DemoThread> {
        self.threads.iter_mut().find(|t| t.summary.key == key)
    }

    fn mid(&mut self) -> String {
        self.next_mid += 1;
        format!("mid.$demo{:016x}", self.next_mid ^ 0x5bd1_e995_0000)
    }

    // ---------------------------------------------------------------------------------------
    // Fake data

    fn make_threads(&mut self) -> Vec<DemoThread> {
        let now = now_ms();
        let min = 60_000;
        let mut out = Vec::new();
        for (i, spec) in SPECS.iter().enumerate() {
            let key = 1_000_000_000_000 + i as i64 * 7_919;
            let people: Vec<(i64, String)> = spec
                .people
                .iter()
                .enumerate()
                .map(|(j, n)| (200_000 + i as i64 * 100 + j as i64, (*n).to_string()))
                .collect();
            let last_ts = now - spec.minutes_ago * min;
            let mut t = DemoThread {
                summary: ThreadSummary {
                    key,
                    name: spec.name.into(),
                    snippet: String::new(),
                    last_activity_ms: last_ts,
                    unread: spec.unread,
                    is_group: spec.people.len() > 1,
                    encrypted: spec.encrypted,
                    picture_url: match spec.people {
                        [one] => demo_face(one),
                        _ => None,
                    },
                    muted_until_ms: 0,
                    request: false,
                    read_watermark_ms: 0,
                    blocked: false,
                    real_name: None,
                },
                lang: spec.lang,
                people,
                messages: Vec::new(),
                older: Vec::new(),
                receipts: Vec::new(),
                admins: Vec::new(),
            };
            if t.summary.is_group {
                t.admins.push(t.people[0].0);
                if spec.name == POLL_CHAT {
                    t.admins.push(MY_ID);
                }
            }
            // The latest message is scripted so it matches the snippet.
            let last = self.scripted_last(&t, spec, last_ts);
            t.summary.snippet = snippet_for(t.lang, t.summary.is_group, &last);
            let mut page = self.random_page(&t, last_ts, PAGE_SIZE - 1);
            if spec.name == VOICE_CHAT {
                let voice = ChatMessage {
                    id: self.mid(),
                    otid: None,
                    thread: t.summary.key,
                    sender_id: t.people[0].0,
                    sender_name: t.people[0].1.clone(),
                    text: String::new(),
                    timestamp_ms: last_ts - 40_000,
                    outgoing: false,
                    pending: false,
                    failed: false,
                    attachments: vec![voice_message(t.lang, 9, 7)],
                    ..Default::default()
                };
                page.push(voice);
            }
            self.decorate(&t, &mut page);
            if spec.name == POLL_CHAT {
                page.push(self.demo_poll(&t, last_ts - 90_000));
            }
            page.push(last);
            if spec.encrypted {
                // Demo encrypted chats stay text only.
                page.retain(|m| m.attachments.is_empty() && m.reply_to.is_none());
                // Sent before this computer was set up: it can't be read here.
                let first_ts = page.first().map_or(last_ts, |m| m.timestamp_ms);
                let lost = ChatMessage {
                    id: self.mid(),
                    thread: t.summary.key,
                    sender_id: t.people[0].0,
                    sender_name: t.people[0].1.clone(),
                    text: super::encrypted::UNDECRYPTABLE_TEXT.into(),
                    timestamp_ms: first_ts - 3 * min,
                    ..Default::default()
                };
                page.insert(0, lost);
            }
            let mut oldest = page.first().map_or(last_ts, |m| m.timestamp_ms);
            t.messages = page;
            // Encrypted chats have no history before this computer was set up.
            let older_pages = if spec.encrypted { 0 } else { OLDER_PAGES };
            for _ in 0..older_pages {
                let mut older = self.random_page(&t, oldest, PAGE_SIZE);
                self.decorate(&t, &mut older);
                oldest = older.first().map_or(oldest, |m| m.timestamp_ms);
                t.older.insert(0, older);
            }
            // Everyone has read the chat up to the end, except in chats with news
            // for us... and in every third one, where our last message waits.
            let latest = t.messages.last().map_or(last_ts, |m| m.timestamp_ms);
            let read_up_to = if i % 3 == 1 { latest - 1 } else { latest };
            // Our own read position: unread chats have news since then (a group
            // several messages, so it opens on the "New messages" line).
            t.summary.read_watermark_ms = if spec.unread {
                let back = if t.summary.is_group { 7 } else { 2 };
                let n = t.messages.len();
                t.messages
                    .get(n.saturating_sub(back))
                    .map_or(0, |m| m.timestamp_ms)
            } else {
                latest
            };
            t.receipts = t
                .people
                .iter()
                .map(|(id, name)| ReadReceipt {
                    user_id: *id,
                    name: name.clone(),
                    watermark_ms: read_up_to,
                    picture_url: demo_face(name),
                })
                .collect();
            if spec.name == REQUEST_CHAT {
                // A stranger's first message, nothing before it.
                t.summary.request = true;
                t.messages.drain(..t.messages.len().saturating_sub(1));
                t.older.clear();
                for m in &mut t.messages {
                    m.reply_to = None;
                }
                for r in &mut t.receipts {
                    r.watermark_ms = 0;
                }
                t.summary.read_watermark_ms = 0;
            }
            out.push(t);
        }
        out
    }

    /// A poll in a group, with some votes in already.
    fn demo_poll(&mut self, t: &DemoThread, ts: i64) -> ChatMessage {
        let (id, name) = t.people[1].clone();
        let option = |id, text: &str| PollOption {
            id,
            text: text.into(),
        };
        let vote = |options: Vec<i64>| PollVote {
            options,
            timestamp_ms: ts + 1_000,
        };
        let votes = [
            (t.people[0].0, vote(vec![1])),
            (t.people[1].0, vote(vec![1, 3])),
            (t.people[2].0, vote(vec![2])),
        ]
        .into_iter()
        .collect();
        ChatMessage {
            id: self.mid(),
            thread: t.summary.key,
            sender_id: id,
            sender_name: name,
            text: "Rust meetup next week: which evening?".into(),
            timestamp_ms: ts,
            poll: Some(Poll {
                id: 7_001,
                question: "Rust meetup next week: which evening?".into(),
                options: vec![
                    option(1, "Tuesday"),
                    option(2, "Wednesday"),
                    option(3, "Thursday"),
                ],
                votes,
                fetched: true,
                updated_ms: ts,
            }),
            ..Default::default()
        }
    }

    /// Our new poll, as its message.
    fn create_poll(&mut self, thread: ThreadKey, question: String, options: Vec<String>) {
        if let Some(problem) = crate::model::poll_problem(&question, &options) {
            return self.emit(UiEvent::Notice(problem.into()));
        }
        let now = now_ms();
        let question = question.trim().to_string();
        let options = options
            .iter()
            .map(|o| o.trim())
            .filter(|o| !o.is_empty())
            .enumerate()
            .map(|(i, text)| PollOption {
                id: i as i64 + 1,
                text: text.to_string(),
            })
            .collect();
        let msg = ChatMessage {
            id: self.mid(),
            thread,
            sender_id: MY_ID,
            sender_name: MY_NAME.into(),
            text: question.clone(),
            timestamp_ms: now,
            outgoing: true,
            poll: Some(Poll {
                id: now,
                question,
                options,
                fetched: true,
                updated_ms: now,
                ..Poll::default()
            }),
            ..Default::default()
        };
        let Some(t) = self.thread_mut(thread) else {
            return;
        };
        t.messages.push(msg.clone());
        t.summary.snippet = format!("You created a poll: {}", msg.text);
        t.summary.last_activity_ms = now;
        let summary = t.summary.clone();
        self.emit(UiEvent::MessagesUpserted {
            thread,
            messages: vec![msg],
        });
        self.emit(UiEvent::ThreadsUpserted(vec![summary]));
    }

    fn scripted_last(&mut self, t: &DemoThread, spec: &Spec, ts: i64) -> ChatMessage {
        let (sender_id, sender_name, outgoing) = match spec.last_from {
            Some(i) => (t.people[i].0, t.people[i].1.clone(), false),
            None => (MY_ID, MY_NAME.to_string(), true),
        };
        let attachments = match spec.last_attachment {
            Some(AttachmentKind::Image) => vec![demo_media(
                AttachmentKind::Image,
                "IMG_20241214_183012.jpg",
                "photo/183012",
                (1200, 900),
            )],
            Some(AttachmentKind::File) => vec![AttachmentSummary::new(
                AttachmentKind::File,
                "Báo cáo quý 4.pdf",
                Some("https://example.com/files/bao-cao-quy-4.pdf".into()),
            )],
            // A shared link with the preview Messenger makes for it.
            Some(AttachmentKind::Link) => vec![AttachmentSummary {
                preview_url: Some("demo:piranesi?800x420".into()),
                width: 800,
                height: 420,
                description: "A novel about a man who lives in a house of endless halls \
                              and tides."
                    .into(),
                source: "en.wikipedia.org".into(),
                ..AttachmentSummary::new(
                    AttachmentKind::Link,
                    "Piranesi (novel) - Wikipedia",
                    Some("https://en.wikipedia.org/wiki/Piranesi_(novel)".into()),
                )
            }],
            _ => Vec::new(),
        };
        ChatMessage {
            id: self.mid(),
            otid: None,
            thread: t.summary.key,
            sender_id,
            sender_name,
            text: spec.last_text.into(),
            timestamp_ms: ts,
            outgoing,
            pending: false,
            failed: false,
            attachments,
            ..Default::default()
        }
    }

    /// `n` messages ending a little before `before_ms`, oldest first.
    fn random_page(&mut self, t: &DemoThread, before_ms: i64, n: usize) -> Vec<ChatMessage> {
        let pool = if t.lang == Lang::Vi {
            VI_LINES
        } else {
            EN_LINES
        };
        let long = if t.lang == Lang::Vi { VI_LONG } else { EN_LONG };
        let mut ts = before_ms;
        let mut out = Vec::with_capacity(n);
        let mut last_outgoing = self.rng.below(2) == 0;
        for _ in 0..n {
            // Mostly short gaps, sometimes hours.
            let gap_min = if self.rng.below(7) == 0 {
                90 + self.rng.below(60 * 20)
            } else {
                1 + self.rng.below(9)
            };
            ts -= gap_min as i64 * 60_000 + self.rng.below(50_000) as i64;
            // Runs of messages from the same side, like real chats.
            let outgoing = if self.rng.below(3) == 0 {
                !last_outgoing
            } else {
                last_outgoing
            };
            last_outgoing = outgoing;
            let (sender_id, sender_name) = if outgoing {
                (MY_ID, MY_NAME.to_string())
            } else {
                t.people[self.rng.below(t.people.len())].clone()
            };
            let roll = self.rng.below(14);
            let (text, attachments) = match roll {
                0 => (String::new(), vec![photo(t.lang, &mut self.rng)]),
                1 => (String::new(), vec![other_attachment(t.lang, &mut self.rng)]),
                2 => (long[self.rng.below(long.len())].to_string(), Vec::new()),
                _ => (pool[self.rng.below(pool.len())].to_string(), Vec::new()),
            };
            out.push(ChatMessage {
                id: self.mid(),
                otid: None,
                thread: t.summary.key,
                sender_id,
                sender_name,
                text,
                timestamp_ms: ts,
                outgoing,
                pending: false,
                failed: false,
                attachments,
                ..Default::default()
            });
        }
        out.reverse();
        out
    }
}

impl Demo {
    /// Sprinkle reactions, quotes and edits over a page of made-up messages.
    fn decorate(&mut self, t: &DemoThread, page: &mut [ChatMessage]) {
        const EMOJI: [&str; 6] = [
            "\u{2764}",
            "\u{1f606}",
            "\u{1f62e}",
            "\u{1f622}",
            "\u{1f620}",
            "\u{1f44d}",
        ];
        for i in 0..page.len() {
            if page[i].text.is_empty() && page[i].attachments.is_empty() {
                continue;
            }
            if self.rng.below(5) == 0 {
                let n = 1 + self.rng.below(t.people.len().min(3));
                for k in 0..n {
                    let (actor_id, actor_name) = if k == 0 && !page[i].outgoing {
                        (MY_ID, "You".to_string())
                    } else {
                        t.people[self.rng.below(t.people.len())].clone()
                    };
                    if page[i].reactions.iter().any(|r| r.actor_id == actor_id) {
                        continue;
                    }
                    let emoji = EMOJI[self.rng.below(EMOJI.len())].to_string();
                    page[i].reactions.push(Reaction {
                        actor_id,
                        actor_name,
                        emoji,
                    });
                }
            }
            if i >= 2 && self.rng.below(9) == 0 {
                let j = i - 1 - self.rng.below(i.min(4));
                let q = quote_of(&page[j]);
                page[i].reply_to = Some(q);
            }
            if page[i].outgoing && !page[i].text.is_empty() && self.rng.below(12) == 0 {
                page[i].edited = true;
            }
        }
    }
}

/// What a reply shows of the message it quotes.
fn quote_of(m: &ChatMessage) -> ReplyTo {
    let text = if m.unsent {
        "Unsent message".to_string()
    } else if !m.text.is_empty() {
        m.text.clone()
    } else {
        match m.attachments.first().map(|a| a.kind) {
            Some(AttachmentKind::Image) => "Photo",
            Some(AttachmentKind::Video) => "Video",
            Some(AttachmentKind::Audio) => "Voice message",
            Some(AttachmentKind::Sticker) => "Sticker",
            Some(_) => "Attachment",
            None => "Message",
        }
        .to_string()
    };
    ReplyTo {
        message_id: m.id.clone(),
        sender_id: m.sender_id,
        sender_name: if m.outgoing {
            "You".to_string()
        } else {
            m.sender_name.clone()
        },
        text,
    }
}

fn snippet_for(lang: Lang, is_group: bool, m: &ChatMessage) -> String {
    let who = if m.outgoing {
        if lang == Lang::Vi { "Bạn" } else { "You" }.to_string()
    } else {
        m.sender_name
            .split_whitespace()
            .last()
            .unwrap_or(&m.sender_name)
            .to_string()
    };
    if m.text.is_empty()
        && let Some(a) = m.attachments.first()
    {
        let what = match (lang, a.kind) {
            (Lang::Vi, AttachmentKind::Image) => "đã gửi một ảnh.",
            (Lang::Vi, AttachmentKind::Video) => "đã gửi một video.",
            (Lang::Vi, AttachmentKind::Sticker) => "đã gửi một nhãn dán.",
            (Lang::Vi, AttachmentKind::Audio) => "đã gửi một tin nhắn thoại.",
            (Lang::Vi, _) => "đã gửi một tệp đính kèm.",
            (Lang::En, AttachmentKind::Image) => "sent a photo.",
            (Lang::En, AttachmentKind::Video) => "sent a video.",
            (Lang::En, AttachmentKind::Sticker) => "sent a sticker.",
            (Lang::En, AttachmentKind::Audio) => "sent a voice message.",
            (Lang::En, _) => "sent an attachment.",
        };
        return format!("{who} {what}");
    }
    let text = first_line(&m.text);
    if m.outgoing || is_group {
        format!("{who}: {text}")
    } else {
        text.to_string()
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

fn photo(lang: Lang, rng: &mut Rng) -> AttachmentSummary {
    let n = 1000 + rng.below(9000);
    let title = match lang {
        Lang::Vi => format!("Ảnh {n}.jpg"),
        Lang::En => format!("IMG_{n}.jpg"),
    };
    let size = if n.is_multiple_of(3) {
        (900, 1200)
    } else {
        (1200, 900)
    };
    demo_media(AttachmentKind::Image, &title, &format!("photo/{n}"), size)
}

/// A photo, video or sticker whose picture the demo draws itself (`demo:` URLs).
fn demo_media(
    kind: AttachmentKind,
    title: &str,
    name: &str,
    size: (u32, u32),
) -> AttachmentSummary {
    let url = match kind {
        AttachmentKind::Sticker => None,
        _ => Some(format!("https://example.com/{name}")),
    };
    AttachmentSummary {
        preview_url: Some(format!("demo:{name}?{}x{}", size.0, size.1)),
        width: size.0,
        height: size.1,
        duration_ms: if kind == AttachmentKind::Video {
            14_000
        } else {
            0
        },
        ..AttachmentSummary::new(kind, title, url)
    }
}

/// A voice message of `seconds` whose sound the demo makes up (`demo:voice` URLs).
fn voice_message(lang: Lang, seconds: u32, seed: u32) -> AttachmentSummary {
    let title = match lang {
        Lang::Vi => "Tin nhắn thoại",
        Lang::En => "Voice message",
    };
    AttachmentSummary {
        duration_ms: i64::from(seconds) * 1000,
        ..AttachmentSummary::new(
            AttachmentKind::Audio,
            title,
            Some(format!("demo:voice?{seconds}&{seed}")),
        )
    }
}

fn other_attachment(lang: Lang, rng: &mut Rng) -> AttachmentSummary {
    let vi = lang == Lang::Vi;
    match rng.below(5) {
        0 => AttachmentSummary {
            preview_url: Some("demo:rust-blog?1200x630".into()),
            width: 1200,
            height: 630,
            description: "The Rust team is happy to announce a new version of Rust.".into(),
            source: "blog.rust-lang.org".into(),
            ..AttachmentSummary::new(
                AttachmentKind::Link,
                "Rust 1.88.0 is out",
                Some("https://blog.rust-lang.org/".into()),
            )
        },
        1 => AttachmentSummary::new(
            AttachmentKind::File,
            if vi {
                "Lịch trình Đà Lạt.pdf"
            } else {
                "Trip itinerary.pdf"
            },
            Some("https://example.com/files/itinerary.pdf".into()),
        ),
        2 => voice_message(lang, 3 + rng.below(25) as u32, rng.below(1000) as u32),
        3 => demo_media(
            AttachmentKind::Video,
            "VID_20241130.mp4",
            "video/20241130",
            (1280, 720),
        ),
        _ => demo_media(
            AttachmentKind::Sticker,
            if vi {
                "Nhãn dán"
            } else {
                "Thumbs up sticker"
            },
            "sticker/thumbs-up",
            (120, 120),
        ),
    }
}

/// The demo's sticker tray: (pack id, name).
const DEMO_STICKER_PACKS: &[(&str, &str)] = &[
    ("1001", "Happy faces"),
    ("1002", "Cool cats"),
    ("1003", "Party time"),
];

/// People found by the demo's new-chat search who have no chat yet.
const NEW_PEOPLE: &[(&str, &str)] = &[
    ("Phạm Quốc Bảo", "Lives in Hà Nội"),
    ("Emma Wilson", "2 mutual friends"),
    ("Đỗ Thu Trang", "Works at Viettel"),
    ("Lucas Martin", "Studied at RMIT University"),
];

struct Spec {
    name: &'static str,
    lang: Lang,
    /// Other participants; more than one makes it a group.
    people: &'static [&'static str],
    minutes_ago: i64,
    unread: bool,
    encrypted: bool,
    /// Index into `people` of who sent the last message, `None` for me.
    last_from: Option<usize>,
    last_text: &'static str,
    last_attachment: Option<AttachmentKind>,
}

const SPECS: &[Spec] = &[
    Spec {
        name: "Nguyễn Thị Hằng",
        lang: Lang::Vi,
        people: &["Nguyễn Thị Hằng"],
        minutes_ago: 2,
        unread: true,
        encrypted: false,
        last_from: Some(0),
        last_text: "Tối nay đi ăn phở không? 🍜",
        last_attachment: None,
    },
    Spec {
        name: "Gia đình 🏠",
        lang: Lang::Vi,
        people: &["Mẹ", "Bố", "Chị Hương"],
        minutes_ago: 14,
        unread: false,
        encrypted: false,
        last_from: Some(0),
        last_text: "Nhớ mặc áo ấm nhé con, mai trời rét đấy",
        last_attachment: None,
    },
    Spec {
        name: "Sarah Johnson",
        lang: Lang::En,
        people: &["Sarah Johnson"],
        minutes_ago: 38,
        unread: false,
        encrypted: false,
        last_from: None,
        last_text: "See you at 3pm then!",
        last_attachment: None,
    },
    Spec {
        name: "Team Rust Hà Nội",
        lang: Lang::Vi,
        people: &["Đỗ Minh Tuấn", "Vũ Thu Trang", "Hoàng Long", "Ngô Bảo Châu"],
        minutes_ago: 65,
        unread: true,
        encrypted: false,
        last_from: Some(0),
        last_text: "",
        last_attachment: Some(AttachmentKind::Image),
    },
    Spec {
        name: "Trần Văn Đức",
        lang: Lang::Vi,
        people: &["Trần Văn Đức"],
        minutes_ago: 160,
        unread: false,
        encrypted: true,
        last_from: Some(0),
        last_text: "Ok, tối nay mình gọi lại cho bạn nhé",
        last_attachment: None,
    },
    Spec {
        name: "Book club 📚",
        lang: Lang::En,
        people: &["Emma Wilson", "Lucas Martin", "Priya Patel"],
        minutes_ago: 5 * 60,
        unread: false,
        encrypted: false,
        last_from: Some(0),
        last_text: "Next pick: Piranesi. Thoughts?",
        last_attachment: Some(AttachmentKind::Link),
    },
    Spec {
        name: "Lê Hoàng Phúc",
        lang: Lang::Vi,
        people: &["Lê Hoàng Phúc"],
        minutes_ago: 9 * 60,
        unread: false,
        encrypted: false,
        last_from: None,
        last_text: "Ok anh, để em xem lại rồi báo anh sau nhé",
        last_attachment: None,
    },
    Spec {
        name: "Mai Phương",
        lang: Lang::Vi,
        people: &["Mai Phương"],
        minutes_ago: 26 * 60,
        unread: true,
        encrypted: false,
        last_from: Some(0),
        last_text: "Cảm ơn bạn nhiều nha! Hôm nào mình mời cà phê ☕",
        last_attachment: None,
    },
    Spec {
        name: "Weekend hiking crew",
        lang: Lang::En,
        people: &["Tom Becker", "Aisha Khan", "Jonas Berg", "Chloé Dubois"],
        minutes_ago: 3 * 24 * 60,
        unread: false,
        encrypted: false,
        last_from: Some(0),
        last_text: "Weather looks great for Saturday ⛰️",
        last_attachment: None,
    },
    Spec {
        name: "David Kim",
        lang: Lang::En,
        people: &["David Kim"],
        minutes_ago: 6 * 24 * 60,
        unread: false,
        encrypted: false,
        last_from: Some(0),
        last_text: "Haha that's hilarious 😂",
        last_attachment: None,
    },
    Spec {
        name: "Lớp 12A1 – Hội cựu học sinh",
        lang: Lang::Vi,
        people: &[
            "Phạm Thu Thảo",
            "Bùi Quang Vinh",
            "Lý Thanh Tâm",
            "Đặng Gia Hân",
        ],
        minutes_ago: 12 * 24 * 60,
        unread: false,
        encrypted: false,
        last_from: Some(0),
        last_text: "Họp lớp 20/12 ở nhà hàng Sen nhé mọi người, nhớ xác nhận giúp mình!",
        last_attachment: None,
    },
    Spec {
        name: "Phạm Quốc Bảo",
        lang: Lang::Vi,
        people: &["Phạm Quốc Bảo"],
        minutes_ago: 40 * 24 * 60,
        unread: false,
        encrypted: false,
        last_from: None,
        last_text: "",
        last_attachment: Some(AttachmentKind::File),
    },
    Spec {
        name: REQUEST_CHAT,
        lang: Lang::En,
        people: &[REQUEST_CHAT],
        minutes_ago: 50,
        unread: true,
        encrypted: false,
        last_from: Some(0),
        last_text: "Hi! I found you through the Rust Vietnam group. Are you still running the meetup?",
        last_attachment: None,
    },
];

const VI_LINES: &[&str] = &[
    "Chào bạn, dạo này thế nào?",
    "Mình vừa đi làm về 😅",
    "Cuối tuần này rảnh không?",
    "Để mình xem lịch đã nhé",
    "Ok, hẹn gặp lúc 7 giờ tối nhé!",
    "Hôm nay trời Hà Nội lạnh quá 🥶",
    "Bạn ăn tối chưa?",
    "Chưa, đang định gọi đồ ăn",
    "Gửi mình file báo cáo với",
    "Cảm ơn nhiều nha 🙏",
    "Haha đúng rồi đó",
    "Tuần sau mình vào Sài Gòn",
    "Nhớ mang áo khoác nhé",
    "Mình đặt bàn ở quán phở Thìn rồi",
    "Được đó, nghe hấp dẫn ghê",
    "Đừng quên sinh nhật mẹ thứ Bảy này nha",
    "Ừ, mình nhớ mà",
    "Có ai thấy chìa khoá xe của mình không?",
    "Tối nay xem bóng đá không? ⚽",
    "Việt Nam thắng rồi!!! 🎉",
    "Sáng mai mấy giờ xuất phát?",
    "Khoảng 6 rưỡi nhé, đi sớm cho đỡ tắc đường",
    "Tuyệt vời 👍",
    "Mình đang ở quán cà phê đầu ngõ",
];

const VI_LONG: &[&str] = &[
    "Mình nghĩ là chúng ta nên xuất phát sớm hơn một chút, khoảng 6 giờ sáng, để tránh nắng \
     và kịp xuống núi trước khi trời tối. Mọi người thấy sao?",
    "Hôm qua mình đọc được một bài viết rất hay về cách nấu phở bò chuẩn vị Hà Nội: \
     nước dùng phải ninh xương ít nhất 8 tiếng,\nquế và hồi nướng thơm trước khi cho vào.",
];

const EN_LINES: &[&str] = &[
    "Hey! How's it going?",
    "Running 10 minutes late, sorry!",
    "Did you see the game last night?",
    "Let's grab coffee tomorrow ☕",
    "Sounds good to me",
    "Can you send me the slides?",
    "Sure, give me a sec",
    "That's hilarious 😂",
    "Happy birthday!! 🎂",
    "I'll be there at 3pm",
    "Have you tried the new ramen place?",
    "Not yet, is it good?",
    "Absolutely, best broth in town",
    "Thanks for your help today 🙏",
    "No worries at all",
    "What time works for you?",
    "Weekend plans?",
    "Probably hiking if the weather holds",
    "Just landed ✈️",
    "Welcome back!",
    "On my way",
    "👍",
];

const EN_LONG: &[&str] = &[
    "Quick update: the venue confirmed our booking for Saturday, but they need the final \
     headcount by Thursday evening. Can everyone reply here so I can send it over?",
    "I finally finished the book. The ending was not what I expected at all,\n\
     and I'm still thinking about it. Let's talk about it on Sunday!",
];

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// xorshift64*: deterministic enough for fake data, no API churn.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

/// A made-up profile picture for someone in the demo, drawn by `draw_demo_picture`.
/// Some people have none, so their initials show, as for real accounts.
fn demo_face(name: &str) -> Option<String> {
    let seed = name
        .bytes()
        .fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let slug: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    (seed % 4 != 0).then(|| format!("demo:face-{slug}?128x128"))
}

/// Answer a `LoadImage` in the demo: local files are decoded for real, `demo:` pictures
/// are drawn, anything else would need the network.
fn load_demo_image(key: &ImageKey) -> Result<DecodedImage, String> {
    match &key.source {
        MediaSource::File(path) => std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| super::media::decode(&b, key.max_side).map_err(|e| format!("{e:#}"))),
        MediaSource::Url(url) => match url.strip_prefix("demo:") {
            Some(spec) => Ok(draw_demo_picture(spec, key.max_side)),
            None => Err("Demo mode: no network.".into()),
        },
    }
}

/// Answer a `LoadAudio` in the demo: local files are decoded for real, `demo:voice`
/// messages are made up.
fn load_demo_audio(source: &MediaSource) -> Result<DecodedAudio, String> {
    match source {
        MediaSource::File(path) => std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| crate::audio::decode::decode(&b).map_err(|e| format!("{e:#}"))),
        MediaSource::Url(url) => match url.strip_prefix("demo:voice?") {
            Some(spec) => {
                let (secs, seed) = spec.split_once('&').unwrap_or((spec, "1"));
                let secs = secs.parse::<u32>().unwrap_or(5).clamp(1, 120);
                let seed = seed.parse::<u64>().unwrap_or(1);
                Ok(DecodedAudio {
                    samples: babble(secs, seed).into(),
                })
            }
            None => Err("Demo mode: no network.".into()),
        },
    }
}

/// Something that sounds like someone talking: voiced syllables with a moving
/// pitch and vowel colour, grouped into words with pauses.
fn babble(seconds: u32, seed: u64) -> Vec<i16> {
    use std::f32::consts::TAU;
    let rate = crate::audio::RATE as f32;
    let n = (seconds * crate::audio::RATE) as usize;
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut out = Vec::with_capacity(n);
    // (start, length, pitch, first formant, second formant) per syllable.
    let mut syllables = Vec::new();
    let mut t = 0.25f32;
    let total = seconds as f32;
    while t < total - 0.3 {
        for _ in 0..1 + rng.below(4) {
            let len = 0.12 + rng.below(160) as f32 / 1000.0;
            if t + len > total - 0.2 {
                break;
            }
            let vowel = [
                (730.0, 1090.0),
                (530.0, 1840.0),
                (270.0, 2290.0),
                (570.0, 840.0),
                (300.0, 870.0),
            ][rng.below(5)];
            syllables.push((t, len, 190.0 + rng.below(70) as f32, vowel.0, vowel.1));
            t += len + 0.02;
        }
        t += 0.12 + rng.below(350) as f32 / 1000.0;
    }
    let mut phase = 0f32;
    let mut current = 0;
    for i in 0..n {
        let time = i as f32 / rate;
        while current + 1 < syllables.len() && time > syllables[current].0 + syllables[current].1 {
            current += 1;
        }
        let Some(&(start, len, f0, f1, f2)) = syllables.get(current) else {
            out.push(0);
            continue;
        };
        let x = (time - start) / len;
        let env = if (0.0..=1.0).contains(&x) {
            (x * 8.0).min(1.0) * ((1.0 - x) * 5.0).min(1.0)
        } else {
            0.0
        };
        // Pitch falls a little over each syllable, with a slight wobble.
        let pitch = f0 * (1.0 - 0.12 * x.clamp(0.0, 1.0)) * (1.0 + 0.01 * (time * 31.0).sin());
        phase = (phase + pitch / rate).fract();
        let mut v = 0.0;
        if env > 0.0 {
            for k in 1..=24 {
                let f = pitch * k as f32;
                if f > 4000.0 {
                    break;
                }
                let weight = |c: f32, bw: f32| 1.0 / (1.0 + ((f - c) / bw).powi(2));
                let a = (weight(f1, 120.0) + 0.6 * weight(f2, 180.0) + 0.15) / k as f32;
                v += a * (TAU * k as f32 * phase).sin();
            }
        }
        out.push((v * env * 0.35 * 32767.0).clamp(-32768.0, 32767.0) as i16);
    }
    out
}

/// A small landscape (photos and videos) or a smiley (stickers), `name?WxH`.
fn draw_demo_picture(spec: &str, max_side: u32) -> DecodedImage {
    let (name, size) = spec.split_once('?').unwrap_or((spec, "640x480"));
    let (w, h) = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
        .unwrap_or((640, 480));
    let scale = (max_side as f32 / w.max(h) as f32).min(1.0);
    let (w, h) = (
        ((w as f32 * scale) as u32).max(1),
        ((h as f32 * scale) as u32).max(1),
    );
    let seed = name
        .bytes()
        .fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let hue = (seed % 360) as f32;
    let sticker = name.starts_with("sticker");
    let face = name.starts_with("face");
    let video = name.starts_with("video");
    let aspect = h as f32 / w as f32;
    let mut px = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let rgba: [f32; 4] = if face {
                // Head and shoulders on a coloured background.
                let head = ((fx - 0.5).powi(2) + (fy - 0.4).powi(2)).sqrt() < 0.19;
                let body = ((fx - 0.5).powi(2) / 0.12 + (fy - 1.02).powi(2) / 0.16) < 1.0;
                let c = if head || body {
                    hsv(hue + 30.0, 0.25, 0.97)
                } else {
                    hsv(hue, 0.55, 0.75 - 0.2 * fy)
                };
                [c[0], c[1], c[2], 1.0]
            } else if sticker {
                let (dx, dy) = (fx - 0.5, fy - 0.5);
                let r = (dx * dx + dy * dy).sqrt();
                let eye = ((fx - 0.36).powi(2) + (fy - 0.4).powi(2)).sqrt() < 0.05
                    || ((fx - 0.64).powi(2) + (fy - 0.4).powi(2)).sqrt() < 0.05;
                let smile = (r - 0.25).abs() < 0.03 && fy > 0.55;
                if r > 0.46 {
                    [0.0, 0.0, 0.0, 0.0]
                } else if eye || smile {
                    [0.25, 0.15, 0.05, 1.0]
                } else if name.contains("thumbs") {
                    [1.0, 0.8, 0.2, 1.0]
                } else {
                    // The picker's stickers: one colour each.
                    let c = hsv(hue, 0.55, 1.0);
                    [c[0], c[1], c[2], 1.0]
                }
            } else {
                let hills = 0.62 + 0.08 * (fx * 9.0 + seed as f32).sin();
                let sun = ((fx - 0.72).powi(2) + ((fy - 0.28) * aspect).powi(2)).sqrt() < 0.09;
                let dark = if video { 0.55 } else { 1.0 };
                let c = if sun {
                    [1.0, 0.92, 0.6]
                } else if fy > hills {
                    hsv(hue + 120.0, 0.45, 0.55 - 0.2 * (fy - hills))
                } else {
                    hsv(hue, 0.35 + 0.3 * fy, 0.95 - 0.25 * fy)
                };
                [c[0] * dark, c[1] * dark, c[2] * dark, 1.0]
            };
            let i = ((y * w + x) * 4) as usize;
            for (k, v) in rgba.iter().enumerate() {
                px[i + k] = (v.clamp(0.0, 1.0) * 255.0) as u8;
            }
        }
    }
    DecodedImage {
        width: w,
        height: h,
        rgba: px.into(),
    }
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}
