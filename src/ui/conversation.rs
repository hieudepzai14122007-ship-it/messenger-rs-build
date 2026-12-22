//! Right side: conversation header, message list and composer.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Galley, Id, Key, KeyboardShortcut, Margin,
    Modifiers, Rect, RichText, Sense, Stroke, TextEdit, pos2, vec2,
};

use super::info::Member;
use super::media::{self, Lookup, MediaCache, TileState};
use super::search::{self, Search};
use super::store::Typist;
use super::voice::{self, Voice};
use super::{App, emoji, fonts, link_card, reactions, text, theme, widgets};
use crate::model::{
    AttachmentKind, AttachmentSummary, ChatMessage, ConnState, EncryptionState, HistoryState,
    ImageKey, PastedImage, Presence, ReadReceipt, ReplyTo, ThreadKey, ThreadSummary, UiCommand,
};

/// Most files sent at once (picker or drop).
const MAX_FILES_AT_ONCE: usize = 10;
/// File types offered first in the picker.
const MEDIA_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "mp4", "mov", "m4v", "webm", "mkv", "3gp",
    "avi",
];

/// A gap this long between two messages shows a time separator.
const SEPARATOR_GAP_MS: i64 = 15 * 60_000;
/// Consecutive messages from the same sender within this window form one group.
const GROUP_GAP_MS: i64 = 5 * 60_000;
/// Wait this long between two `LoadOlder` requests.
const OLDER_DEBOUNCE: Duration = Duration::from_millis(800);
/// Give up waiting for `OlderLoaded` after this long (the spinner goes away, scrolling to
/// the top asks again).
const OLDER_TIMEOUT: Duration = Duration::from_secs(20);
/// Show "Loading messages…" this long after opening a chat with no messages.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

const SIDE_PAD: f32 = 16.0;
/// Space left of incoming bubbles for the sender's avatar.
const GUTTER: f32 = 36.0;
const BUBBLE_PAD: egui::Vec2 = egui::vec2(12.0, 8.0);
const TOP_STRIP: f32 = 40.0;
/// Encrypted chats have no history on the server.
const ENCRYPTED_HISTORY_NOTE: &str = "Only messages since this computer was set up are shown";
/// Messenger lets people edit a message for this long after sending it.
const EDIT_WINDOW_MS: i64 = 15 * 60_000;
/// "Typing" is sent again this often while typing, and "stopped" this long after the
/// last keystroke.
const TYPING_REFRESH: Duration = Duration::from_secs(4);
const TYPING_IDLE: Duration = Duration::from_secs(5);
/// A message we jumped to stays outlined this long.
const FLASH: Duration = Duration::from_millis(1600);
/// A jump to a message has ended by then (egui scrolls for 0.3 s at most).
const JUMP_SETTLES: Duration = Duration::from_millis(500);
/// Round action buttons next to a hovered message.
const ACTION_SIZE: f32 = 28.0;
const ACTION_GAP: f32 = 4.0;

/// UI state per conversation.
#[derive(Default)]
pub struct ThreadView {
    pub draft: String,
    opened_at: Option<Instant>,
    loading_older_since: Option<Instant>,
    /// `OlderLoaded { has_more: false }` received.
    exhausted: bool,
    last_older: Option<Instant>,
    /// First message laid out last frame and its y offset in the scrolled content.
    anchor: Option<(String, f32)>,
    /// Was the list scrolled to the bottom last frame?
    was_at_bottom: bool,
    /// Keep the newest message in view when the list grows (a new message,
    /// "Seen", the typing dots, a picture that finished loading).
    follow: bool,
    /// Height of the scrolled content and the scroll offset, last frame.
    content_height: f32,
    last_offset: f32,
    /// The list has reached the bottom since the chat was opened. Until then
    /// the top of the list is not a request for older history.
    settled: bool,
    /// When the chat last jumped to a message or the "New messages" line.
    jumped_at: Option<Instant>,
    /// Scroll offset to apply on the next frame.
    pending_offset: Option<f32>,
    scroll_to_bottom: bool,
    /// Files just sent: scroll down once their messages show up (they come
    /// back from the backend a frame or more later).
    pub(super) reveal: Vec<String>,
    focus_composer: bool,
    /// Put the text cursor at the end of the draft (it was filled in for us).
    cursor_to_end: bool,
    /// Height of the composer text last frame (the row is sized from it).
    composer_height: f32,
    /// The message the next one replies to (banner above the composer).
    pub(super) replying_to: Option<ReplyTo>,
    /// Editing one of our messages: its id, and the draft to put back afterwards.
    editing: Option<(String, String)>,
    /// The draft as the backend last heard it (kept with the cache).
    saved_draft: String,
    /// Search in this chat (Ctrl+F).
    pub(super) search: Option<Search>,
    /// Scroll this message into view on the next frame.
    scroll_to: Option<String>,
    /// A message outlined for a moment after jumping to it.
    flash: Option<(String, Instant)>,
    /// We told the chat we are typing: since when, and when we last said so.
    pub(super) typing_since: Option<Instant>,
    last_typing_sent: Option<Instant>,
    last_keystroke: Option<Instant>,
    /// A message waiting for the "unsend?" or "remove for you?" confirmation.
    confirm_remove: Option<Removal>,
    /// Height of each message row when it was last laid out, with the width and
    /// the [`MessageRow::fingerprint`] it was laid out for. Rows far outside the
    /// view take that much space without being laid out again every frame.
    row_heights: std::collections::HashMap<String, RowHeight>,
    /// The chat was opened unread: messages from others after this time (ms since
    /// the epoch) get a "New messages" line above them.
    pub(super) new_since: Option<i64>,
    /// Where to open the chat (the line or the bottom) is still to be decided:
    /// on the first frame its messages are there.
    divider_pending: bool,
    /// Scroll to that line (rather than the bottom) when the chat is laid out.
    scroll_to_divider: bool,
    /// People picked from the "@" list while typing the draft: (name, id).
    mention_picks: Vec<(String, i64)>,
    /// The "@" list is showing (Esc closes it, not the chat).
    mention_open: bool,
    /// Its highlighted row.
    mention_sel: usize,
    /// Esc closed the list for the "@" at this char index.
    mention_dismissed: Option<usize>,
    /// The misspelled word last right-clicked in the draft.
    spell_target: Option<super::spell::Target>,
}

/// Taking a message away: for everyone (unsend) or only for us.
#[derive(Debug, Clone, PartialEq)]
enum Removal {
    Everyone(String),
    ForMe(String),
}

impl Removal {
    fn id(&self) -> &str {
        match self {
            Removal::Everyone(id) | Removal::ForMe(id) => id,
        }
    }
}

/// At least this many messages under the "New messages" line: open the chat
/// there rather than at the bottom.
const DIVIDER_JUMP_MIN: usize = 5;

/// The first message from someone else newer than `since` (index and id): where
/// the "New messages" line goes.
pub(super) fn first_new(msgs: &[ChatMessage], since: i64) -> Option<(usize, &str)> {
    msgs.iter()
        .enumerate()
        .find(|(_, m)| !m.outgoing && m.timestamp_ms > since)
        .map(|(i, m)| (i, m.id.as_str()))
}

impl ThreadView {
    /// Is something open that Esc closes before the chat: the reply or edit
    /// banner, the search bar, the "unsend?" or "remove?" question?
    pub(super) fn has_banner_or_bar(&self) -> bool {
        self.replying_to.is_some()
            || self.mention_open
            || self.editing.is_some()
            || self.search.is_some()
            || self.confirm_remove.is_some()
    }
}

#[derive(Clone, Copy)]
struct RowHeight {
    width: f32,
    fingerprint: u64,
    height: f32,
}

/// Rows this far outside the view are still laid out, so a row is fresh by the
/// time it scrolls in.
const CULL_MARGIN: f32 = 600.0;

impl ThreadView {
    /// The chat is opened. `new_since`: it was unread, and read up to then.
    pub fn on_open(&mut self, new_since: Option<i64>) {
        self.opened_at = Some(Instant::now());
        self.new_since = new_since;
        self.divider_pending = new_since.is_some();
        self.scroll_to_divider = false;
        self.scroll_to_bottom = true;
        self.settled = false;
        self.jumped_at = None;
        self.reveal.clear();
        self.focus_composer = true;
        self.scroll_to = None;
        self.flash = None;
    }

    /// The newest message is on screen: the chat is laid out, and at the bottom.
    pub(super) fn shows_newest(&self) -> bool {
        self.settled && self.was_at_bottom
    }

    /// Show this message (found by a search) once the chat is laid out, instead
    /// of the newest one.
    pub(super) fn jump_to(&mut self, id: String) {
        self.scroll_to = Some(id);
        self.scroll_to_bottom = false;
        self.divider_pending = false;
    }

    /// After each layout: is the view where the user, not opening the chat, put
    /// it? At the bottom once, or a moment after a jump to a message (its
    /// animation starts at the top, which must not ask for older messages).
    fn settle(&mut self, reached_bottom: bool, jumped: bool, now: Instant) {
        if jumped {
            self.jumped_at = Some(now);
        }
        self.settled |= reached_bottom
            || self
                .jumped_at
                .is_some_and(|t| now.duration_since(t) > JUMP_SETTLES);
    }

    /// Once the messages are there: open on the "New messages" line when there
    /// are many new messages, otherwise at the bottom.
    fn place_divider(&mut self, msgs: &[ChatMessage]) {
        if !self.divider_pending || msgs.is_empty() {
            return;
        }
        self.divider_pending = false;
        let below = self
            .new_since
            .and_then(|s| first_new(msgs, s))
            .map_or(0, |(i, _)| msgs.len() - i);
        if below >= DIVIDER_JUMP_MIN && self.scroll_to_bottom {
            self.scroll_to_divider = true;
            self.scroll_to_bottom = false;
        }
    }

    /// Start replying to a message.
    fn reply_to(&mut self, quote: ReplyTo) {
        self.stop_editing();
        self.replying_to = Some(quote);
        self.focus_composer = true;
    }

    /// Put a message's text in the composer to change it.
    fn start_editing(&mut self, m: &ChatMessage) {
        self.replying_to = None;
        if self.editing.is_none() {
            let saved = std::mem::take(&mut self.draft);
            self.editing = Some((m.id.clone(), saved));
        } else if let Some((id, _)) = &mut self.editing {
            *id = m.id.clone();
        }
        self.draft = m.text.clone();
        // Its mentions, as if picked from the "@" list (not spell checked).
        // The put-aside draft's picks stay: only those in the text count.
        for x in &m.mentions {
            let Some(r) = crate::mentions::byte_range(&m.text, x) else {
                continue;
            };
            let Some(name) = m.text[r].strip_prefix('@') else {
                continue;
            };
            let pick = (name.to_string(), x.user_id);
            if !self.mention_picks.contains(&pick) {
                self.mention_picks.push(pick);
            }
        }
        self.focus_composer = true;
        self.cursor_to_end = true;
    }

    /// The chat's draft: while a message is being edited, the text put aside
    /// for it (the edited text is not a draft).
    pub(super) fn kept_draft(&self) -> &str {
        match &self.editing {
            Some((_, saved)) => saved,
            None => &self.draft,
        }
    }

    /// The draft, if it changed since the last call.
    pub(super) fn take_draft_change(&mut self) -> Option<String> {
        if self.kept_draft() == self.saved_draft {
            return None;
        }
        self.saved_draft = self.kept_draft().to_string();
        Some(self.saved_draft.clone())
    }

    /// A draft kept from the last run; what was typed since wins.
    pub(super) fn restore_draft(&mut self, text: String) {
        if self.draft.is_empty() && self.editing.is_none() {
            self.draft = text.clone();
            self.cursor_to_end = true;
        }
        self.saved_draft = text;
    }

    /// Leave edit mode and put the earlier draft back.
    fn stop_editing(&mut self) {
        if let Some((_, saved)) = self.editing.take() {
            self.draft = saved;
            self.cursor_to_end = true;
        }
    }

    pub(super) fn open_search(&mut self) {
        match &mut self.search {
            Some(s) => s.focus = true,
            None => self.search = Some(Search::opened()),
        }
    }

    /// Older messages may exist again (the encrypted chat backup was just
    /// unlocked): scrolling up asks for them even if this chat had run out.
    pub fn older_available(&mut self) {
        self.exhausted = false;
        self.last_older = None;
    }

    pub fn older_loaded(&mut self, has_more: bool) {
        self.loading_older_since = None;
        self.exhausted = !has_more;
        self.last_older = Some(Instant::now());
    }

    /// The start of the chat is here.
    pub(super) fn all_loaded(&self) -> bool {
        self.exhausted
    }

    /// No page of older messages is on its way, nor came in the last `gap`.
    pub(super) fn can_ask_older(&mut self, gap: Duration) -> bool {
        !self.loading_older() && self.last_older.is_none_or(|t| t.elapsed() >= gap)
    }

    /// A page of older messages was asked for.
    pub(super) fn asked_older(&mut self) {
        self.loading_older_since = Some(Instant::now());
        self.last_older = self.loading_older_since;
    }

    fn loading_older(&mut self) -> bool {
        if self
            .loading_older_since
            .is_some_and(|t| t.elapsed() > OLDER_TIMEOUT)
        {
            tracing::warn!("no OlderLoaded after {OLDER_TIMEOUT:?}");
            self.loading_older_since = None;
        }
        self.loading_older_since.is_some()
    }
}

enum Action {
    LoadOlder,
    Retry(String),
    /// React with an emoji ("" removes our reaction).
    React {
        id: String,
        emoji: String,
    },
    Reply(ReplyTo),
    Edit(String),
    AskUnsend(String),
    /// Ask before removing a message for us only.
    AskRemoveForMe(String),
    /// Our new choices in the poll of this message.
    VotePoll {
        id: String,
        options: Vec<i64>,
    },
    Copy(String),
    /// Open the "Forward" dialog for this message.
    Forward(String),
    /// Scroll to a message (a quote was clicked).
    JumpTo(String),
    /// Show a photo in the viewer.
    View(AttachmentSummary),
    /// Open (or save) a photo or video with the system.
    Media {
        url: String,
        filename: String,
        save: bool,
    },
    RetryImage(ImageKey),
}

struct Chip {
    label: String,
    url: Option<String>,
    /// A file of an encrypted chat: clicking saves it to Downloads under this name.
    save_as: Option<String>,
}

fn kind_label(kind: AttachmentKind) -> &'static str {
    match kind {
        AttachmentKind::Image => "Photo",
        AttachmentKind::Video => "Video",
        AttachmentKind::Audio => "Audio",
        AttachmentKind::File => "File",
        AttachmentKind::Sticker => "Sticker",
        AttachmentKind::Link => "Link",
        AttachmentKind::Other => "Attachment",
    }
}

/// Our own text message, confirmed, recent enough for Messenger to accept an edit.
fn can_edit(m: &ChatMessage, now_ms: i64) -> bool {
    m.outgoing
        && !m.pending
        && !m.failed
        && !m.unsent
        && !m.text.is_empty()
        && now_ms - m.timestamp_ms < EDIT_WINDOW_MS
}

/// Messages people can act on (react, reply, …): confirmed and not taken back.
fn actionable(m: &ChatMessage) -> bool {
    !m.pending && !m.failed && !m.unsent
}

/// What a reply to `m` quotes.
/// Puts `insert` where the text cursor of the text edit `id` is (replacing a
/// selection), or at the end when it has none, and moves the cursor after it.
fn insert_at_cursor(ctx: &egui::Context, id: Id, text: &mut String, insert: &str) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let end = text.chars().count();
    let (start, stop) = state.cursor.char_range().map_or((end, end), |r| {
        let i = |c: egui::text::CCursor| usize::from(c.index).min(end);
        (i(r.primary), i(r.secondary))
    });
    let after = emoji::replace_chars(text, start, stop, insert);
    let at = egui::text::CCursor::new(after);
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(at)));
    state.store(ctx, id);
}

/// Can this message be sent again elsewhere? Not before it is sent, not once
/// unsent, and not when it is only a sticker or something else we cannot send.
/// "Remove for you": a message Messenger has (not one still sending).
fn can_remove_for_me(m: &ChatMessage) -> bool {
    !m.pending && !m.failed
}

fn can_forward(m: &ChatMessage) -> bool {
    use crate::model::AttachmentKind as K;
    !m.pending
        && !m.failed
        && !m.unsent
        && (!m.text.trim().is_empty()
            || m.attachments
                .iter()
                .any(|a| matches!(a.kind, K::Image | K::Video | K::Audio | K::File | K::Link)))
}

fn quote_of(m: &ChatMessage) -> ReplyTo {
    let text = if !m.text.is_empty() {
        m.text.clone()
    } else if let Some(a) = m.attachments.first() {
        if voice::is_voice(a) {
            "Voice message".to_string()
        } else {
            kind_label(a.kind).to_string()
        }
    } else {
        "Message".to_string()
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

/// Pasted text that is really a list of copied files: every line a `file://` link, or
/// the path of a photo or video on this computer.
fn pasted_files(text: &str) -> Option<Vec<std::path::PathBuf>> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() || lines.len() > MAX_FILES_AT_ONCE * 3 {
        return None;
    }
    lines
        .iter()
        .map(|l| {
            if let Some(rest) = l.strip_prefix("file://") {
                let url = url::Url::parse(&format!("file://{rest}")).ok()?;
                url.to_file_path().ok()
            } else {
                let path = std::path::PathBuf::from(l);
                let ext = path.extension()?.to_str()?.to_ascii_lowercase();
                (path.is_absolute() && MEDIA_EXTENSIONS.contains(&ext.as_str()) && path.is_file())
                    .then_some(path)
            }
        })
        .collect()
}

fn same_group(a: &ChatMessage, b: &ChatMessage) -> bool {
    a.sender_id == b.sender_id
        && a.outgoing == b.outgoing
        && (b.timestamp_ms - a.timestamp_ms).abs() < GROUP_GAP_MS
}

impl App {
    pub(super) fn conversation_ui(&mut self, ui: &mut egui::Ui, key: ThreadKey) {
        let Some(thread) = self.store.thread(key).cloned() else {
            return;
        };
        let p = theme::palette(ui.ctx());
        let area = ui.max_rect();
        self.drop_files_ui(ui, key, area);
        self.paste_ui(ui, key);
        self.typing_tick(ui.ctx(), key);
        if ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::F)))
        {
            self.view(key).open_search();
        }

        let header = egui::Panel::top("conversation_header")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                let presence = self
                    .desktop
                    .prefs
                    .show_active
                    .then(|| self.store.presence_in(&thread))
                    .flatten();
                header_ui(ui, &thread, presence, self.info_open)
            })
            .inner;
        match header {
            HeaderClick::Search => self.view(key).open_search(),
            HeaderClick::Info => self.info_open = !self.info_open,
            HeaderClick::None => {}
        }
        if self.view(key).search.is_some() {
            let can_load_older = !self.view(key).exhausted;
            let view = self.views.entry(key).or_default();
            let action = egui::Panel::top("conversation_search")
                .resizable(false)
                .frame(Frame::new().fill(p.bg).inner_margin(Margin {
                    left: 16,
                    right: 16,
                    top: 0,
                    bottom: 8,
                }))
                .show(ui, |ui| match &mut view.search {
                    Some(s) => search::bar(ui, s, key, can_load_older),
                    None => search::BarAction::None,
                })
                .inner;
            match action {
                search::BarAction::None => {}
                search::BarAction::Close => {
                    view.search = None;
                    view.focus_composer = true;
                }
                search::BarAction::Show(id) => view.scroll_to = Some(id),
                search::BarAction::LoadOlder => {
                    if view.loading_older_since.is_none() {
                        view.asked_older();
                        self.send(UiCommand::LoadOlder { thread: key });
                    }
                }
            }
        }
        self.unsend_dialog(ui.ctx(), key);

        egui::Panel::bottom("composer")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| self.composer_ui(ui, &thread));

        egui::CentralPanel::no_frame()
            .frame(Frame::new().fill(p.bg))
            .show(ui, |ui| self.messages_ui(ui, &thread));
    }

    fn composer_ui(&mut self, ui: &mut egui::Ui, thread: &ThreadSummary) {
        let p = theme::palette(ui.ctx());
        if thread.encrypted {
            self.encryption_banner(ui);
            self.history_banner(ui);
        }

        let key = thread.key;
        if thread.blocked && !thread.is_group {
            // Its controls are not shown here.
            self.discard_recording();
            return self.blocked_bar(ui, thread);
        }
        if self.voice.recording_in(key) {
            let height = self
                .views
                .entry(key)
                .or_default()
                .composer_height
                .clamp(36.0, 140.0);
            match voice::recording_bar(ui, &self.voice, height) {
                voice::BarAction::None => {}
                voice::BarAction::Cancel => self.voice.cancel_recording(),
                voice::BarAction::Send => {
                    if let Some(end) = self.voice.finish_recording() {
                        self.voice_recorded(key, end);
                    }
                }
            }
            return;
        }
        if thread.request {
            self.request_bar(ui, thread);
        }
        self.composer_banner(ui, key);
        let mut send_now = false;
        let mut pick = false;
        let mut record = false;
        let mut edit_last = false;
        let mut typed = false;
        let mut sticker = None;
        let mut need = None;
        let mut new_poll = false;
        let mut spell_action = None;
        let composer_id = Id::unique(("composer", key));
        let mention_list = self.mention_keys(ui.ctx(), thread, composer_id);
        // Esc closes an open menu first.
        let menu_open = egui::Popup::is_any_open(ui.ctx());
        let spell_on = self.desktop.prefs.spell_check_on();
        if spell_on && !self.spell.ready() {
            let ctx = ui.ctx().clone();
            self.spell.load(move || ctx.request_repaint());
        }
        let langs = self.desktop.prefs.spell_langs();
        let personal = &self.desktop.prefs.dictionary;
        let speller = &mut self.spell;
        let view = self.views.entry(key).or_default();
        let editing = view.editing.is_some();
        let mut field_rect = None;
        let button_size = vec2(68.0, 36.0);
        let attach_size = vec2(36.0, 36.0);
        // A plain left-to-right row sized from last frame's text height: egui grows the row
        // to whatever height is requested, so asking for the 140 px maximum up front would
        // make the bar 140 px tall even for one line.
        let row_height = view.composer_height.clamp(button_size.y, 140.0);
        ui.horizontal(|ui| {
            // The row's full height up front, so the first button is centred like the last.
            ui.set_min_height(row_height);
            let gap = ui.spacing().item_spacing.x;
            let attach = egui::Button::new(RichText::new("📎").size(17.0).color(p.accent))
                .fill(p.field_bg)
                .corner_radius(CornerRadius::same(18))
                .min_size(attach_size);
            let hint = "Send photos or videos (or drop them here)";
            if ui.add(attach).on_hover_text(hint).clicked() {
                pick = true;
            }
            let mic = voice::round_button(ui, p.field_bg, "Record a voice message");
            voice::mic_icon(ui.painter(), mic.rect.center(), 17.0, p.accent);
            if mic.clicked() {
                record = true;
            }
            // Polls: in groups that are not encrypted.
            if thread.is_group && !thread.encrypted {
                let button = voice::round_button(ui, p.field_bg, "Create a poll");
                super::poll::poll_icon(ui.painter(), button.rect.center(), 16.0, p.accent);
                if button.clicked() {
                    new_poll = true;
                }
            }
            let text_width =
                (ui.available_width() - button_size.x - attach_size.x - 2.0 * gap).max(80.0);
            ui.allocate_ui(vec2(text_width, row_height), |ui| {
                let output = egui::ScrollArea::vertical()
                    .id_salt(("composer_scroll", key))
                    .max_height(140.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        let output = TextEdit::multiline(&mut view.draft)
                            .id(Id::unique(("composer", key)))
                            .hint_text("Aa")
                            .desired_rows(1)
                            .desired_width(text_width)
                            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                            .event_filter(composer_keys(!mention_list.is_empty()))
                            .frame(
                                Frame::new()
                                    .fill(p.field_bg)
                                    .corner_radius(CornerRadius::same(18))
                                    .inner_margin(Margin::symmetric(14, 8)),
                            )
                            .show(ui);
                        let response = &output.response;
                        field_rect = Some(response.rect);
                        if spell_on {
                            // A right-click moves the text cursor to where it lands: the
                            // word there is not being typed, so it stays checked.
                            let menu =
                                response.secondary_clicked() || response.context_menu_opened();
                            let cursor = output
                                .cursor_range
                                .filter(|_| response.has_focus() && !menu)
                                .map(|r| {
                                    super::spell::byte_of(&view.draft, usize::from(r.primary.index))
                                });
                            let skip =
                                super::spell::mention_ranges(&view.draft, &view.mention_picks);
                            let bad = super::spell::misspelled(
                                speller,
                                &view.draft,
                                cursor,
                                langs,
                                personal,
                                &skip,
                            );
                            super::spell::underline(
                                ui.painter(),
                                &output.galley,
                                output.galley_pos,
                                &view.draft,
                                &bad,
                                p.error,
                            );
                            if response.secondary_clicked() {
                                view.spell_target = response
                                    .interact_pointer_pos()
                                    .map(|at| output.galley.cursor_from_pos(at - output.galley_pos))
                                    .map(|c| {
                                        super::spell::byte_of(&view.draft, usize::from(c.index))
                                    })
                                    .and_then(|at| super::spell::word_at(&bad, at))
                                    .map(|range| {
                                        let word = view.draft[range.clone()].to_string();
                                        super::spell::Target {
                                            suggestions: speller.suggest(&word, langs),
                                            range,
                                            word,
                                        }
                                    });
                            }
                        } else if response.secondary_clicked() {
                            view.spell_target = None;
                        }
                        // Right-click anywhere in the box: the word's suggestions, if
                        // any, and "Check spelling" to turn it on or off.
                        let target = view.spell_target.as_ref().filter(|_| spell_on);
                        response.context_menu(|ui| {
                            if let Some(a) = super::spell::menu(ui, target, spell_on, p.text_weak) {
                                spell_action = Some((a, target.cloned()));
                            }
                        });
                        if std::mem::take(&mut view.focus_composer) {
                            response.request_focus();
                        }
                        if std::mem::take(&mut view.cursor_to_end) {
                            let mut state =
                                TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
                            let end = egui::text::CCursor::new(view.draft.chars().count());
                            state
                                .cursor
                                .set_char_range(Some(egui::text::CCursorRange::one(end)));
                            state.store(ui.ctx(), response.id);
                        }
                        typed = response.changed();
                        if response.has_focus() {
                            let (enter, esc, up) = ui.input(|i| {
                                (
                                    i.key_pressed(Key::Enter) && !i.modifiers.shift,
                                    i.key_pressed(Key::Escape),
                                    i.key_pressed(Key::ArrowUp) && i.modifiers.is_none(),
                                )
                            });
                            if enter {
                                send_now = true;
                            }
                            if esc && !menu_open {
                                // Esc leaves edit mode, then drops the reply.
                                if view.editing.is_some() {
                                    view.stop_editing();
                                } else {
                                    view.replying_to = None;
                                }
                            }
                            // Up in an empty composer edits our last message.
                            edit_last = up && view.draft.is_empty() && view.editing.is_none();
                        }
                    });
                let wanted = output.content_size.y;
                if (wanted - view.composer_height).abs() > 0.5 {
                    view.composer_height = wanted;
                    ui.ctx().request_repaint();
                }
            });

            let smile = voice::round_button(ui, p.field_bg, "Emoji and stickers");
            widgets::smiley_icon(ui.painter(), smile.rect.center(), 18.0, p.accent);
            let opened = smile.clicked();
            if opened {
                self.stickers.retry_failed();
            }
            let source = Some(emoji::StickerSource {
                shelf: &self.stickers,
                recent: &self.desktop.prefs.recent_stickers,
            });
            let picked = egui::Popup::menu(&smile)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .align(egui::RectAlign::TOP_END)
                .show(|ui| emoji::picker(ui, opened, source))
                .and_then(|r| r.inner);
            match picked {
                Some(emoji::Picked::Emoji(e)) => {
                    insert_at_cursor(ui.ctx(), Id::unique(("composer", key)), &mut view.draft, &e);
                    typed = true;
                }
                Some(emoji::Picked::Sticker(s)) => sticker = Some(s),
                Some(emoji::Picked::Need(n)) => need = Some(n),
                None => {}
            }

            let can_send = !view.draft.trim().is_empty();
            if !can_send && !editing {
                // An empty message box: Like, as in Messenger.
                let like = egui::Button::new(RichText::new("👍").size(20.0).color(p.accent))
                    .fill(p.field_bg)
                    .corner_radius(CornerRadius::same(18))
                    .min_size(button_size);
                if ui.add(like).on_hover_text("Send a Like").clicked() {
                    sticker = Some(super::stickers::like());
                }
                return;
            }
            let button = egui::Button::new(
                RichText::new(if editing { "Save" } else { "Send" })
                    .font(FontId::new(14.0, fonts::bold()))
                    .color(p.on_accent),
            )
            .fill(if can_send {
                p.accent
            } else {
                p.accent.gamma_multiply(0.4)
            })
            .corner_radius(CornerRadius::same(18))
            .min_size(button_size);
            if ui.add_enabled(can_send, button).clicked() {
                send_now = true;
            }
        });
        if let Some((action, target)) = spell_action {
            // Only a replaced word changes the text (and says we are typing).
            typed |= matches!(action, super::spell::Action::Replace(_));
            self.spell_picked(ui.ctx(), key, action, target);
        }
        if let Some(n) = need {
            self.stickers.asked(&n);
            self.send(match n {
                super::stickers::Need::Packs => UiCommand::LoadStickerPacks,
                super::stickers::Need::Pack(id) => UiCommand::LoadStickerPack { id },
            });
        }
        if let Some(s) = sticker {
            self.send_sticker(key, s);
        }
        if let Some(rect) = field_rect
            && !mention_list.is_empty()
            && let Some(i) = mention_popup(ui, rect, &mention_list, self.view(key).mention_sel)
        {
            self.pick_mention(ui.ctx(), key, composer_id, &mention_list[i]);
            typed = true;
        }
        if typed && !editing {
            self.typing_changed(key);
        }
        if edit_last {
            let last = self
                .store
                .messages(key)
                .iter()
                .rev()
                .find(|m| can_edit(m, text::now_ms()))
                .cloned();
            if let Some(m) = last {
                self.view(key).start_editing(&m);
            }
        }
        if send_now {
            if editing {
                self.save_edit(key);
            } else {
                self.send_draft(key);
            }
        }
        if pick {
            self.pick_files(key);
        }
        if new_poll {
            self.poll_draft = Some(super::poll::PollDraft::new(key));
        }
        if record && let Err(e) = self.voice.start_recording(key) {
            tracing::warn!(error = %e, "could not start recording");
            self.notice = Some((e, Instant::now()));
        }
    }

    /// Does what the spell-check menu asked for `target`.
    fn spell_picked(
        &mut self,
        ctx: &egui::Context,
        key: ThreadKey,
        action: super::spell::Action,
        target: Option<super::spell::Target>,
    ) {
        let view = self.views.entry(key).or_default();
        view.spell_target = None;
        let prefs = &mut self.desktop.prefs;
        match (action, target) {
            (super::spell::Action::Toggle, _) => {
                prefs.toggle_spell_check();
                self.desktop.save_prefs();
            }
            (super::spell::Action::Replace(with), Some(target)) => {
                // Only if the word is still where it was when the menu opened.
                if view.draft.get(target.range.clone()) == Some(target.word.as_str()) {
                    let start = view.draft[..target.range.start].chars().count();
                    view.draft.replace_range(target.range, &with);
                    // The text cursor goes after the new word.
                    let id = Id::unique(("composer", key));
                    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
                    let end = egui::text::CCursor::new(start + with.chars().count());
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    state.store(ctx, id);
                }
            }
            (super::spell::Action::Add, Some(target)) => {
                if crate::spell::add_word(&mut prefs.dictionary, &target.word) {
                    self.desktop.save_prefs();
                }
            }
            (super::spell::Action::Ignore, Some(target)) => self.spell.ignore(&target.word),
            (_, None) => {}
        }
    }

    /// The "@" list of a group chat's composer: the members matching what is typed
    /// after an "@" (empty when there is no list). Handles its keys (Up, Down,
    /// Enter or Tab to pick, Esc to close) before the text field sees them.
    fn mention_keys(&mut self, ctx: &egui::Context, thread: &ThreadSummary, id: Id) -> Vec<Member> {
        let key = thread.key;
        let members = if thread.is_group {
            // Who is an admin makes no difference here.
            super::info::members(self.store.receipts(key), &[], 0, |id| {
                self.store.nickname(key, id)
            })
        } else {
            Vec::new()
        };
        let focused = ctx.memory(|m| m.focused()) == Some(id);
        let cursor = TextEdit::load_state(ctx, id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| usize::from(r.primary.index));
        let view = self.views.entry(key).or_default();
        // That "@" is gone: a new one there opens the list again.
        if let Some(at) = view.mention_dismissed
            && view.draft.chars().nth(at) != Some('@')
        {
            view.mention_dismissed = None;
        }
        let query = match (focused, cursor) {
            (true, Some(c)) if !members.is_empty() && view.editing.is_none() => {
                super::mention_pick::typing_query(&view.draft, c)
            }
            _ => None,
        };
        let query = query.filter(|(at, q)| {
            view.mention_dismissed != Some(*at)
                && !super::mention_pick::is_picked(q, &view.mention_picks)
        });
        let list: Vec<Member> = query
            .as_ref()
            .map(|(_, q)| {
                super::mention_pick::candidates(&members, q)
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        view.mention_open = !list.is_empty();
        if list.is_empty() {
            view.mention_sel = 0;
            return list;
        }
        view.mention_sel = view.mention_sel.min(list.len() - 1);
        let (down, up, pick, esc) = ctx.input_mut(|i| {
            let none = Modifiers::NONE;
            (
                i.consume_key(none, Key::ArrowDown),
                i.consume_key(none, Key::ArrowUp),
                i.consume_key(none, Key::Enter) || i.consume_key(none, Key::Tab),
                i.consume_key(none, Key::Escape),
            )
        });
        if down {
            view.mention_sel = (view.mention_sel + 1) % list.len();
        }
        if up {
            view.mention_sel = (view.mention_sel + list.len() - 1) % list.len();
        }
        if esc {
            view.mention_dismissed = query.map(|(at, _)| at);
            view.mention_open = false;
            return Vec::new();
        }
        if pick {
            let m = list[view.mention_sel].clone();
            self.pick_mention(ctx, key, id, &m);
            return Vec::new();
        }
        list
    }

    /// Put "@Name " in place of the "@query" being typed.
    fn pick_mention(&mut self, ctx: &egui::Context, key: ThreadKey, id: Id, m: &Member) {
        let view = self.views.entry(key).or_default();
        let Some(cursor) = TextEdit::load_state(ctx, id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| usize::from(r.primary.index))
        else {
            return;
        };
        let Some((at, _)) = super::mention_pick::typing_query(&view.draft, cursor) else {
            return;
        };
        let name = m.name.trim().to_string();
        let after = emoji::replace_chars(&mut view.draft, at, cursor, &format!("@{name} "));
        let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(after),
            )));
        state.store(ctx, id);
        if !view
            .mention_picks
            .iter()
            .any(|(n, i)| *n == name && *i == m.id)
        {
            view.mention_picks.push((name, m.id));
        }
        view.mention_open = false;
        view.mention_sel = 0;
        view.focus_composer = true;
    }

    /// Above the composer of an encrypted chat while encrypted chats are not
    /// working: what is going on.
    fn encryption_banner(&self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let text = match &self.encryption {
            EncryptionState::Ready => return,
            EncryptionState::Off | EncryptionState::Starting => {
                "Connecting to encrypted chats…".to_string()
            }
            EncryptionState::Failed(e) => {
                format!("Encrypted chats are offline ({e}). Trying again…")
            }
        };
        Frame::new()
            .fill(p.field_bg)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(12.0, 14.0), Sense::hover());
                    widgets::lock_icon(ui.painter(), r.center(), 11.0, p.text_weak);
                    ui.add(egui::Label::new(super::weak(text, ui.ctx())).wrap());
                });
            });
        ui.add_space(6.0);
    }

    /// Above the composer of an encrypted chat while the account's encrypted
    /// backup can be restored: a field for the Messenger PIN.
    fn history_banner(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let (text, error, asking) = match &self.history {
            HistoryState::Unavailable | HistoryState::Ready => return,
            HistoryState::AskPin => (
                "Enter your Messenger PIN to see older messages from your encrypted chats.",
                None,
                true,
            ),
            HistoryState::WrongPin { attempts_left } => (
                "Enter your Messenger PIN to see older messages from your encrypted chats.",
                Some(match attempts_left {
                    Some(1) => "Wrong PIN. 1 try left.".to_string(),
                    Some(n) => format!("Wrong PIN. {n} tries left."),
                    None => "Wrong PIN.".to_string(),
                }),
                true,
            ),
            HistoryState::Restoring => ("Restoring older encrypted messages…", None, false),
            HistoryState::Failed(e) => (
                "Older encrypted messages can't be restored.",
                Some(e.clone()),
                false,
            ),
        };
        let mut submit = false;
        Frame::new()
            .fill(p.field_bg)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(12.0, 14.0), Sense::hover());
                    widgets::lock_icon(ui.painter(), r.center(), 11.0, p.text_weak);
                    ui.add(egui::Label::new(super::weak(text, ui.ctx())).wrap());
                    if matches!(self.history, HistoryState::Restoring) {
                        ui.spinner();
                    }
                });
                if let Some(error) = error {
                    ui.add(egui::Label::new(RichText::new(error).color(p.error).small()).wrap());
                }
                if asking {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let field = ui.add(
                            TextEdit::singleline(&mut self.pin)
                                .password(true)
                                .hint_text("6-digit PIN")
                                .char_limit(6)
                                .desired_width(110.0),
                        );
                        self.pin.retain(|c| c.is_ascii_digit());
                        let ready = self.pin.len() == 6;
                        let button = egui::Button::new(
                            RichText::new("Restore")
                                .font(FontId::new(13.0, fonts::bold()))
                                .color(p.on_accent),
                        )
                        .fill(if ready {
                            p.accent
                        } else {
                            p.accent.gamma_multiply(0.45)
                        })
                        .corner_radius(CornerRadius::same(8));
                        let clicked = ui.add_enabled(ready, button).clicked();
                        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        submit = ready && (clicked || entered);
                    });
                }
            });
        ui.add_space(6.0);
        if submit {
            let pin = std::mem::take(&mut self.pin);
            self.send(UiCommand::RestoreHistory { pin });
        }
    }

    /// "Replying to …" or "Editing message" above the composer, with a close button.
    fn composer_banner(&mut self, ui: &mut egui::Ui, key: ThreadKey) {
        let p = theme::palette(ui.ctx());
        let me = self.store.me.as_ref().map_or(0, |m| m.0);
        let view = self.views.entry(key).or_default();
        let (title, detail) = if view.editing.is_some() {
            ("Editing message".to_string(), String::new())
        } else if let Some(r) = &view.replying_to {
            let who = if r.sender_id == me && me != 0 {
                "yourself".to_string()
            } else if r.sender_name.is_empty() {
                "a message".to_string()
            } else {
                r.sender_name.clone()
            };
            (format!("Replying to {who}"), r.text.clone())
        } else {
            return;
        };
        let mut close = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let (bar, _) = ui.allocate_exact_size(vec2(3.0, 34.0), Sense::hover());
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), p.accent);
            ui.add_space(4.0);
            let text_w = (ui.available_width() - 40.0).max(60.0);
            ui.vertical(|ui| {
                ui.set_width(text_w);
                ui.label(
                    RichText::new(title)
                        .font(FontId::new(13.0, fonts::bold()))
                        .color(p.text),
                );
                let hint = if detail.is_empty() {
                    "Enter to save, Esc to cancel".to_string()
                } else {
                    detail
                };
                let g =
                    widgets::one_line(ui, &hint, FontId::proportional(12.5), p.text_weak, text_w);
                let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                ui.painter().galley(r.min, g, p.text_weak);
            });
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let x = widgets::icon_button(ui, 26.0, widgets::close_icon, p.text_weak, true)
                    .on_hover_text("Cancel (Esc)");
                close = x.clicked();
            });
        });
        ui.add_space(6.0);
        if close {
            let view = self.view(key);
            if view.editing.is_some() {
                view.stop_editing();
            } else {
                view.replying_to = None;
            }
            view.focus_composer = true;
        }
    }

    /// The draft changed: tell the chat we are typing (again every few seconds), or
    /// that we stopped when it was emptied.
    fn typing_changed(&mut self, key: ThreadKey) {
        // A message request is not told we are there until it is accepted.
        if self.store.thread(key).is_some_and(|t| t.request) {
            return;
        }
        let now = Instant::now();
        let view = self.view(key);
        let empty = view.draft.trim().is_empty();
        view.last_keystroke = Some(now);
        let send = if empty {
            view.typing_since.take().map(|_| false)
        } else if view
            .last_typing_sent
            .is_none_or(|t| t.elapsed() >= TYPING_REFRESH)
            || view.typing_since.is_none()
        {
            view.typing_since.get_or_insert(now);
            view.last_typing_sent = Some(now);
            Some(true)
        } else {
            None
        };
        if let Some(typing) = send {
            self.send(UiCommand::Typing {
                thread: key,
                typing,
            });
        }
    }

    /// Say we stopped typing a while after the last keystroke.
    fn typing_tick(&mut self, ctx: &egui::Context, key: ThreadKey) {
        let view = self.view(key);
        if view.typing_since.is_none() {
            return;
        }
        let idle = view.last_keystroke.map_or(TYPING_IDLE, |t| t.elapsed());
        if idle >= TYPING_IDLE {
            self.stop_typing(key);
        } else {
            ctx.request_repaint_after(TYPING_IDLE - idle);
        }
    }

    pub(super) fn stop_typing(&mut self, key: ThreadKey) {
        if self.view(key).typing_since.take().is_some() {
            self.send(UiCommand::Typing {
                thread: key,
                typing: false,
            });
        }
    }

    /// Ctrl+V with a picture (a screenshot, "Copy image" in a browser) sends it; so
    /// does pasting copied files (as file:// links, or paths of photos/videos, or
    /// from Windows Explorer).
    fn paste_ui(&mut self, ui: &egui::Ui, key: ThreadKey) {
        let empty_paste = ui.ctx().input(|i| {
            let held = i.modifiers.command || i.modifiers.shift;
            self.paste_watch
                .empty_paste(&i.events, held, Instant::now())
        });
        if self.voice.recording_in(key) || self.view(key).editing.is_some() {
            return;
        }
        // Pasted in a dialog or another text field: not for the chat.
        let ctx = ui.ctx();
        let composer = Id::unique(("composer", key));
        if ctx.memory(|m| m.top_modal_layer().is_some())
            || (ctx.text_edit_focused() && ctx.memory(|m| m.focused()) != Some(composer))
        {
            return;
        }
        let mut images = Vec::new();
        let mut files = Vec::new();
        ui.ctx().input_mut(|i| {
            i.events.retain(|e| match e {
                egui::Event::PasteImage(img) => {
                    images.push(img.clone());
                    false
                }
                egui::Event::Paste(text) => match pasted_files(text) {
                    Some(paths) => {
                        files.extend(paths);
                        false
                    }
                    None => true,
                },
                _ => true,
            });
        });
        if empty_paste {
            files.extend(crate::desktop::clipboard::copied_files());
        }
        for img in images {
            let [w, h] = img.resolution();
            let rgba: Vec<u8> = img
                .pixels()
                .iter()
                .flat_map(|c| c.to_srgba_unmultiplied())
                .collect();
            let otid = crate::model::new_otid();
            let view = self.view(key);
            view.reveal.push(otid.clone());
            let reply_to = view.replying_to.take().map(|r| r.message_id);
            tracing::info!(width = w, height = h, "sending a pasted image");
            self.send(UiCommand::SendPastedImage {
                thread: key,
                image: PastedImage {
                    width: w as u32,
                    height: h as u32,
                    rgba: rgba.into(),
                },
                otid,
                reply_to,
            });
        }
        if !files.is_empty() {
            self.send_files(key, files);
        }
    }

    /// "Unsend for everyone?" or "Remove for you?" before taking a message away.
    fn unsend_dialog(&mut self, ctx: &egui::Context, key: ThreadKey) {
        let Some(removal) = self.view(key).confirm_remove.clone() else {
            return;
        };
        let (title, body, button) = match removal {
            Removal::Everyone(_) => (
                "Unsend this message?",
                "It will be removed for everyone in the chat. They may have seen it already.",
                "Unsend",
            ),
            Removal::ForMe(_) if self.store.thread(key).is_some_and(|t| t.encrypted) => (
                "Remove for you?",
                "It will be removed on this computer only: this chat is end-to-end encrypted, \
                 so your phone and the others in the chat still show it.",
                "Remove",
            ),
            Removal::ForMe(_) => (
                "Remove for you?",
                "It will be removed for you. Others in the chat can still see it.",
                "Remove",
            ),
        };
        let p = theme::palette(ctx);
        let mut answer = None;
        let frame = Frame::popup(&ctx.global_style())
            .inner_margin(Margin::same(20))
            .corner_radius(CornerRadius::same(12));
        let modal = egui::Modal::new(Id::unique(("unsend", key)))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(
                    RichText::new(title)
                        .font(FontId::new(17.0, fonts::bold()))
                        .color(p.text),
                );
                ui.add_space(6.0);
                ui.label(RichText::new(body).color(p.text_weak));
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let unsend = egui::Button::new(
                        RichText::new(button)
                            .font(FontId::new(14.0, fonts::bold()))
                            .color(Color32::WHITE),
                    )
                    .fill(p.error)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(vec2(84.0, 32.0));
                    if ui.add(unsend).clicked() {
                        answer = Some(true);
                    }
                    let cancel = egui::Button::new("Cancel")
                        .corner_radius(CornerRadius::same(8))
                        .min_size(vec2(84.0, 32.0));
                    if ui.add(cancel).clicked() {
                        answer = Some(false);
                    }
                });
            });
        if modal.should_close() && answer.is_none() {
            answer = Some(false);
        }
        if let Some(yes) = answer {
            let view = self.view(key);
            view.confirm_remove = None;
            if view
                .editing
                .as_ref()
                .is_some_and(|(e, _)| e == removal.id())
            {
                view.stop_editing();
            }
            if yes {
                self.send(match removal {
                    Removal::Everyone(message_id) => UiCommand::Unsend {
                        thread: key,
                        message_id,
                    },
                    Removal::ForMe(message_id) => UiCommand::DeleteForMe {
                        thread: key,
                        message_id,
                    },
                });
            }
        }
    }

    /// Save the composer's text as the new text of the message being edited.
    fn save_edit(&mut self, key: ThreadKey) {
        // Offline the change would be refused: keep it in the composer.
        let online = if self.store.thread(key).is_some_and(|t| t.encrypted) {
            self.encryption == EncryptionState::Ready
        } else {
            self.state == Some(ConnState::Connected)
        };
        if !online {
            self.notice = Some(("Not connected.".into(), Instant::now()));
            return;
        }
        let view = self.views.entry(key).or_default();
        let text = view.draft.trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some((id, saved)) = view.editing.take() else {
            return;
        };
        view.draft = saved;
        let unchanged = self.store.message(key, &id).is_some_and(|m| m.text == text);
        if !unchanged {
            self.send(UiCommand::Edit {
                thread: key,
                message_id: id,
                text,
            });
        }
    }

    /// Files dragged over the window: show a hint; dropped: send them.
    fn drop_files_ui(&mut self, ui: &egui::Ui, key: ThreadKey, area: Rect) {
        let (hovering, dropped) = ui.input(|i| {
            (
                !i.raw.hovered_files.is_empty(),
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .collect::<Vec<_>>(),
            )
        });
        if hovering {
            let p = theme::palette(ui.ctx());
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                Id::unique("drop_overlay"),
            ));
            painter.rect_filled(area, CornerRadius::ZERO, p.bg.gamma_multiply(0.92));
            painter.rect_stroke(
                area.shrink(12.0),
                CornerRadius::same(16),
                Stroke::new(2.0, p.accent),
                egui::StrokeKind::Inside,
            );
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                "Drop photos or videos to send them",
                FontId::new(17.0, fonts::bold()),
                p.accent,
            );
        }
        if !dropped.is_empty() {
            self.send_files(key, dropped);
        }
    }

    fn pick_files(&mut self, key: ThreadKey) {
        let files = rfd::FileDialog::new()
            .set_title("Send photos or videos")
            .add_filter("Photos and videos", MEDIA_EXTENSIONS)
            .add_filter("All files", &["*"])
            .pick_files();
        if let Some(files) = files {
            self.send_files(key, files);
        }
    }

    /// Each file becomes its own message (like Messenger), in the order given.
    fn send_files(&mut self, key: ThreadKey, files: Vec<std::path::PathBuf>) {
        let files: Vec<_> = files.into_iter().filter(|f| f.is_file()).collect();
        if files.len() > MAX_FILES_AT_ONCE {
            self.notice = Some((
                format!("Sending the first {MAX_FILES_AT_ONCE} files only."),
                Instant::now(),
            ));
        }
        // A reply goes with the first file.
        let mut reply_to = self.view(key).replying_to.take().map(|r| r.message_id);
        for path in files.into_iter().take(MAX_FILES_AT_ONCE) {
            let otid = crate::model::new_otid();
            self.view(key).reveal.push(otid.clone());
            self.send(UiCommand::SendFile {
                thread: key,
                path,
                otid,
                reply_to: reply_to.take(),
            });
        }
        // No `scroll_to_bottom` here: the view jumps once the messages show up.
    }

    fn send_draft(&mut self, key: ThreadKey) {
        let view = self.views.entry(key).or_default();
        let text = view.draft.trim().to_string();
        if text.is_empty() {
            return;
        }
        let mentions = super::mention_pick::collect(&text, &view.mention_picks);
        view.mention_picks.clear();
        view.mention_dismissed = None;
        view.draft.clear();
        let reply = view.replying_to.take();
        self.send_text(key, text, reply, mentions);
    }

    /// Sends text to a chat: shows it at once as pending, then asks the
    /// backend. Used by the composer and by a notification's reply box.
    pub(super) fn send_text(
        &mut self,
        key: ThreadKey,
        text: String,
        reply: Option<ReplyTo>,
        mentions: Vec<crate::model::Mention>,
    ) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.stop_typing(key);
        // Answering: what came before is no longer new.
        let view = self.view(key);
        view.new_since = None;
        view.scroll_to_bottom = true;
        let otid = crate::model::new_otid();
        let (my_id, my_name) = self.store.me.clone().unwrap_or((0, "You".into()));
        let reply_to = reply.as_ref().map(|r| r.message_id.clone());
        self.store.add_pending(ChatMessage {
            id: otid.clone(),
            otid: Some(otid.clone()),
            thread: key,
            sender_id: my_id,
            sender_name: my_name,
            text: text.clone(),
            timestamp_ms: text::now_ms(),
            outgoing: true,
            pending: true,
            reply_to: reply,
            mentions: mentions.clone(),
            ..Default::default()
        });
        self.send(UiCommand::SendText {
            thread: key,
            text,
            otid,
            reply_to,
            mentions,
        });
    }

    /// Send a sticker (or Like), as a reply when one is being written.
    pub(super) fn send_sticker(&mut self, key: ThreadKey, sticker: crate::model::Sticker) {
        let view = self.view(key);
        let reply_to = view.replying_to.take().map(|r| r.message_id);
        view.scroll_to_bottom = true;
        view.new_since = None;
        self.stop_typing(key);
        let before = self.desktop.prefs.recent_stickers.clone();
        super::stickers::remember(&mut self.desktop.prefs.recent_stickers, &sticker);
        if before != self.desktop.prefs.recent_stickers {
            self.desktop.save_prefs();
        }
        let otid = crate::model::new_otid();
        self.store.sticker_sent(&otid, sticker.clone());
        self.send(UiCommand::SendSticker {
            thread: key,
            otid,
            sticker,
            reply_to,
        });
    }

    fn retry_send(&mut self, key: ThreadKey, old_otid: &str) {
        // An encrypted message keeps its id: when it did arrive and only the
        // answer was lost, nobody gets it twice.
        let encrypted = self.store.thread(key).is_some_and(|t| t.encrypted);
        let otid = if encrypted {
            old_otid.to_string()
        } else {
            crate::model::new_otid()
        };
        let file = self.store.failed_file(key, old_otid);
        if let Some((text, reply_to)) = self.store.retry(key, old_otid, &otid, text::now_ms()) {
            self.view(key).scroll_to_bottom = true;
            if let Some(sticker) = self.store.take_sticker(old_otid) {
                self.store.sticker_sent(&otid, sticker.clone());
                return self.send(UiCommand::SendSticker {
                    thread: key,
                    otid,
                    sticker,
                    reply_to,
                });
            }
            let cmd = match file {
                Some(path) => UiCommand::SendFile {
                    thread: key,
                    path,
                    otid,
                    reply_to,
                },
                None => UiCommand::SendText {
                    thread: key,
                    mentions: self
                        .store
                        .message(key, &otid)
                        .map(|m| m.mentions.clone())
                        .unwrap_or_default(),
                    text,
                    otid,
                    reply_to,
                },
            };
            self.send(cmd);
        }
    }

    fn messages_ui(&mut self, ui: &mut egui::Ui, thread: &ThreadSummary) {
        let p = theme::palette(ui.ctx());
        let key = thread.key;

        let now = text::now_ms();
        let (typists, typing_next) = self.store.typists(key);
        let store = &self.store;
        let media = &mut self.media;
        let voice = &mut self.voice;
        let view = self.views.entry(key).or_default();
        let msgs = store.messages(key);
        let me = store.me.as_ref().map_or(0, |m| m.0);
        if let Some(s) = &mut view.search
            && s.refresh(msgs)
        {
            view.scroll_to = s.selected().map(str::to_owned);
        }
        let query: Vec<char> = view.search.as_ref().map(Search::folded).unwrap_or_default();
        let current_match = view
            .search
            .as_ref()
            .and_then(|s| s.selected())
            .map(str::to_owned);
        if view
            .flash
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() > FLASH)
        {
            view.flash = None;
        }
        let flash = view.flash.as_ref().map(|(id, t)| (id.clone(), t.elapsed()));
        let my_reaction = |m: &ChatMessage| {
            m.reactions
                .iter()
                .find(|r| r.actor_id == me)
                .map(|r| r.emoji.clone())
        };

        if msgs.is_empty() && thread.encrypted {
            let rect = ui.available_rect_before_wrap();
            widgets::lock_icon(
                ui.painter(),
                rect.center() - vec2(0.0, 34.0),
                28.0,
                p.text_weak,
            );
            ui.painter().text(
                rect.center() + vec2(0.0, 6.0),
                Align2::CENTER_CENTER,
                "This chat is end-to-end encrypted",
                FontId::new(16.0, fonts::bold()),
                p.text,
            );
            ui.painter().text(
                rect.center() + vec2(0.0, 30.0),
                Align2::CENTER_CENTER,
                ENCRYPTED_HISTORY_NOTE,
                egui::TextStyle::Body.resolve(ui.style()),
                p.text_weak,
            );
            return;
        }
        if msgs.is_empty() {
            let rect = ui.available_rect_before_wrap();
            if view.opened_at.is_some_and(|t| t.elapsed() < OPEN_TIMEOUT) {
                super::centered_spinner(ui, "Loading messages…", p.text_weak);
            } else {
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "No messages yet. Say hi!",
                    egui::TextStyle::Body.resolve(ui.style()),
                    p.text_weak,
                );
            }
            return;
        }

        let mut actions = Vec::new();
        let loading_older = view.loading_older();
        let prev_anchor = view.anchor.take();
        let mut prev_anchor_new_y = None;
        let mut first_anchor = None;
        view.place_divider(msgs);
        let scroll_to_bottom = std::mem::take(&mut view.scroll_to_bottom);
        let divider = view
            .new_since
            .and_then(|s| first_new(msgs, s))
            .map(|(_, id)| id.to_owned());
        let mut revealed: Vec<String> = Vec::new();
        // Scrolled to a message this frame (search, a quote): stop following
        // the bottom, or growth below would pull the view back down.
        let mut jumped = false;

        let mut area = egui::ScrollArea::vertical()
            .id_salt(("messages", key))
            .auto_shrink(false)
            .stick_to_bottom(true);
        if let Some(offset) = view.pending_offset.take() {
            area = area.vertical_scroll_offset(offset);
        }

        let output = area.show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let content_top = ui.min_rect().top();
            let width = ui.available_width();

            // Top strip: spinner while loading older messages, or the start of the chat.
            let (strip, _) = ui.allocate_exact_size(vec2(width, TOP_STRIP), Sense::hover());
            if thread.encrypted {
                let galley = ui.painter().layout_no_wrap(
                    ENCRYPTED_HISTORY_NOTE.to_owned(),
                    FontId::proportional(12.0),
                    p.text_weak,
                );
                let lock_w = 14.0;
                let total = lock_w + galley.size().x;
                let left = strip.center().x - total / 2.0;
                widgets::lock_icon(
                    ui.painter(),
                    egui::pos2(left + 5.0, strip.center().y),
                    10.0,
                    p.text_weak,
                );
                ui.painter().galley(
                    egui::pos2(left + lock_w, strip.center().y - galley.size().y / 2.0),
                    galley,
                    p.text_weak,
                );
            } else if loading_older {
                ui.put(
                    Rect::from_center_size(strip.center(), vec2(20.0, 20.0)),
                    egui::Spinner::new().size(20.0),
                );
            } else if view.exhausted {
                ui.painter().text(
                    strip.center(),
                    Align2::CENTER_CENTER,
                    "Start of the conversation",
                    FontId::proportional(12.0),
                    p.text_weak,
                );
            }

            for (i, m) in msgs.iter().enumerate() {
                let prev = i.checked_sub(1).map(|j| &msgs[j]);
                let next = msgs.get(i + 1);
                let separator =
                    prev.is_none_or(|pm| m.timestamp_ms - pm.timestamp_ms > SEPARATOR_GAP_MS);
                let next_separator =
                    next.is_some_and(|nm| nm.timestamp_ms - m.timestamp_ms > SEPARATOR_GAP_MS);
                let first_in_group = separator || !prev.is_some_and(|pm| same_group(pm, m));
                let last_in_group = next_separator || !next.is_some_and(|nm| same_group(m, nm));

                if let Some(o) = m.otid.as_deref()
                    && view.reveal.iter().any(|r| r == o)
                {
                    revealed.push(o.to_owned());
                }
                let y = ui.cursor().top() - content_top;
                if first_anchor.is_none() {
                    first_anchor = Some((m.id.clone(), y));
                }
                if prev_anchor.as_ref().is_some_and(|(id, _)| *id == m.id) {
                    prev_anchor_new_y = Some(y);
                }

                if separator {
                    ui.add_space(if i == 0 { 4.0 } else { 14.0 });
                    let label = text::separator_label(now, m.timestamp_ms);
                    let (r, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(12.0),
                        p.text_weak,
                    );
                    ui.add_space(8.0);
                }

                if divider.as_deref() == Some(m.id.as_str()) {
                    let r = new_messages_line(ui, &p, width);
                    if std::mem::take(&mut view.scroll_to_divider) {
                        ui.scroll_to_rect_animation(
                            r.expand2(vec2(0.0, 8.0)),
                            Some(Align::TOP),
                            egui::style::ScrollAnimation::none(),
                        );
                        jumped = true;
                    }
                }

                let row = MessageRow {
                    msg: m,
                    is_group: thread.is_group,
                    first_in_group,
                    last_in_group,
                    now,
                    error: m.otid.as_deref().and_then(|o| store.send_error(o)),
                    progress: m.otid.as_deref().and_then(|o| store.upload_progress(o)),
                    me,
                    query: &query,
                    current_match: current_match.as_deref() == Some(m.id.as_str()),
                    flash: flash
                        .as_ref()
                        .filter(|(id, _)| *id == m.id)
                        .map(|(_, age)| 1.0 - age.as_secs_f32() / FLASH.as_secs_f32()),
                    editing: view.editing.as_ref().is_some_and(|(id, _)| *id == m.id),
                    my_reaction: my_reaction(m),
                    sender_picture: store.picture_of(thread.key, m.sender_id),
                    people: store.receipts(thread.key),
                    nicknames: store.nicknames(thread.key),
                };
                let top = ui.cursor().top();
                // Far outside the view and unchanged since it was last laid out: only
                // take its space (a long chat would otherwise be laid out in full on
                // every frame, 20 times a second while someone types).
                let fingerprint = row.fingerprint();
                let known = view
                    .row_heights
                    .get(&m.id)
                    .copied()
                    .filter(|h| h.width == width && h.fingerprint == fingerprint);
                let must_lay_out = row.current_match
                    || row.flash.is_some()
                    || row.editing
                    || view.scroll_to.as_deref() == Some(m.id.as_str());
                let culled = known.is_some_and(|h| {
                    let probe = Rect::from_x_y_ranges(0.0..=width, top..=top + h.height)
                        .translate(vec2(ui.min_rect().left(), 0.0))
                        .expand2(vec2(0.0, CULL_MARGIN));
                    !must_lay_out && !ui.is_rect_visible(probe)
                });
                if let (true, Some(h)) = (culled, known) {
                    ui.add_space(h.height);
                } else {
                    // Ids inside the row come from the message, so rows skipped
                    // above do not shift them (text selection, menus).
                    let shown = ui.push_id(&m.id, |ui| row.show(ui, &p, media, voice)).inner;
                    if let Some(action) = shown {
                        actions.push(action);
                    }
                    view.row_heights.insert(
                        m.id.clone(),
                        RowHeight {
                            width,
                            fingerprint,
                            height: ui.cursor().top() - top,
                        },
                    );
                }
                if view.scroll_to.as_deref() == Some(m.id.as_str()) {
                    let rect = Rect::from_x_y_ranges(0.0..=width, top..=ui.cursor().top());
                    ui.scroll_to_rect(rect, Some(Align::Center));
                    view.scroll_to = None;
                    jumped = true;
                    view.flash = Some((m.id.clone(), Instant::now()));
                }
                ui.add_space(if last_in_group { 10.0 } else { 2.0 });
            }
            if let Some(last) = msgs.last() {
                let nickname = |id| store.nickname(key, id);
                seen_line(ui, &p, last, store.receipts(key), nickname, thread.is_group);
            }
            if !typists.is_empty() {
                typing_bubble(ui, &p, &typists, thread.is_group);
            }
            ui.add_space(4.0);
            let height = ui.cursor().top() - content_top;
            let grew = height > view.content_height + 0.5;
            view.content_height = height;
            if scroll_to_bottom || !revealed.is_empty() {
                // Animate only "Jump to latest"; a chat being opened or a file we
                // just sent lands on the bottom at once (an animation can be
                // overtaken by content that grows meanwhile).
                if view.settled && revealed.is_empty() {
                    ui.scroll_to_cursor(Some(Align::BOTTOM));
                } else {
                    // Opening a chat: land on the latest message at once.
                    ui.scroll_to_cursor_animation(
                        Some(Align::BOTTOM),
                        egui::style::ScrollAnimation::none(),
                    );
                }
            } else if grew && view.follow && view.settled && !jumped && view.scroll_to.is_none() {
                // egui's own stick-to-bottom gives up after an animated scroll
                // that ends a fraction of a point short, so follow by hand.
                ui.scroll_to_cursor_animation(
                    Some(Align::BOTTOM),
                    egui::style::ScrollAnimation::none(),
                );
            }
        });

        if !typists.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        } else if let Some(next) = typing_next {
            ui.ctx().request_repaint_after(next);
        }
        if view.flash.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(30));
        }
        // A message to show that is not loaded (an old quote): say so.
        let missing = view.scroll_to.take();

        let offset = output.state.clamped_offset().y;
        let max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);

        // Keep the view still when messages were inserted above (older history).
        if let (Some((_, old_y)), Some(new_y)) = (&prev_anchor, prev_anchor_new_y) {
            let delta = new_y - old_y;
            if delta.abs() > 0.5 && !view.was_at_bottom && !scroll_to_bottom {
                view.pending_offset = Some(offset + delta);
                ui.ctx()
                    .request_discard("keep the scroll position after loading history");
            }
        }
        view.anchor = first_anchor;
        view.reveal.retain(|o| !revealed.contains(o));
        view.was_at_bottom = offset >= max_offset - 2.0;
        // Still following while at the bottom or on the way down to it (the
        // "Jump to latest" animation); scrolling up stops it.
        view.follow = scroll_to_bottom
            || !revealed.is_empty()
            || (!jumped
                && (view.was_at_bottom || (view.follow && offset >= view.last_offset - 0.1)));
        view.last_offset = offset;
        // A slow first frame must not read as "scrolled to the top".
        view.settle(
            view.was_at_bottom && !scroll_to_bottom,
            jumped,
            Instant::now(),
        );

        // Reached the top: ask for older messages, once.
        if offset <= 2.0
            && view.settled
            && view.pending_offset.is_none()
            && !view.exhausted
            && !loading_older
            && view.last_older.is_none_or(|t| t.elapsed() > OLDER_DEBOUNCE)
            && view
                .opened_at
                .is_some_and(|t| t.elapsed() > Duration::from_millis(300))
        {
            view.asked_older();
            actions.push(Action::LoadOlder);
        }

        // "Jump to latest" when scrolled far up.
        if max_offset - offset > 400.0 {
            let inner = output.inner_rect;
            let rect = Rect::from_center_size(
                pos2(inner.center().x, inner.bottom() - 26.0),
                vec2(140.0, 32.0),
            );
            let button = egui::Button::new(RichText::new("Jump to latest").color(p.accent))
                .fill(p.bg)
                .stroke(Stroke::new(1.0, p.separator))
                .corner_radius(CornerRadius::same(16));
            if ui.put(rect, button).clicked() {
                view.scroll_to_bottom = true;
                ui.ctx().request_repaint();
            }
        }

        if missing.is_some() {
            self.notice = Some((
                "That message isn't loaded. Scroll up to load older messages.".into(),
                Instant::now(),
            ));
        }
        for action in actions {
            match action {
                Action::LoadOlder => {
                    tracing::debug!(thread = key, "loading older messages");
                    self.send(UiCommand::LoadOlder { thread: key });
                }
                Action::Retry(otid) => self.retry_send(key, &otid),
                Action::React { id, emoji } => self.send(UiCommand::React {
                    thread: key,
                    message_id: id,
                    emoji,
                }),
                Action::Reply(quote) => self.view(key).reply_to(quote),
                Action::Edit(id) => {
                    if let Some(m) = self.store.message(key, &id).cloned() {
                        self.view(key).start_editing(&m);
                    }
                }
                Action::AskUnsend(id) => {
                    self.view(key).confirm_remove = Some(Removal::Everyone(id));
                }
                Action::AskRemoveForMe(id) => {
                    self.view(key).confirm_remove = Some(Removal::ForMe(id));
                }
                Action::VotePoll { id, options } => self.send(UiCommand::VotePoll {
                    thread: key,
                    message_id: id,
                    options,
                }),
                Action::Forward(id) => {
                    if let Some(m) = self.store.message(key, &id) {
                        let preview = quote_of(m).text;
                        self.forward = Some(super::forward::Forward::new(key, id, preview));
                    }
                }
                Action::Copy(text) => {
                    ui.ctx().copy_text(text);
                    self.notice = Some(("Copied.".into(), Instant::now()));
                }
                Action::JumpTo(id) => {
                    if self.store.message(key, &id).is_some() {
                        self.view(key).scroll_to = Some(id);
                        ui.ctx().request_repaint();
                    } else {
                        self.notice = Some((
                            "That message isn't loaded. Scroll up to load older messages.".into(),
                            Instant::now(),
                        ));
                    }
                }
                Action::View(a) => self.viewer = Some(a),
                Action::Media {
                    url,
                    filename,
                    save,
                } => {
                    self.notice = Some((
                        if save { "Saving…" } else { "Opening…" }.to_string(),
                        Instant::now(),
                    ));
                    self.send(UiCommand::OpenMedia {
                        url,
                        filename,
                        save,
                    });
                }
                Action::RetryImage(k) => self.media.retry(&k),
            }
        }
    }
}

/// What was clicked in the chat's header.
enum HeaderClick {
    None,
    Search,
    /// The info button, the picture or the name: show or hide the chat's details.
    Info,
}

/// The chat's name and kind (or when the other person was last active), the
/// search and info buttons. `info_open`: the details panel is shown (its
/// button is highlighted).
fn header_ui(
    ui: &mut egui::Ui,
    thread: &ThreadSummary,
    presence: Option<Presence>,
    info_open: bool,
) -> HeaderClick {
    let p = theme::palette(ui.ctx());
    let mut click = HeaderClick::None;
    ui.horizontal(|ui| {
        let (rect, avatar) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
        widgets::avatar(
            ui.painter(),
            rect.center(),
            20.0,
            &thread.name,
            thread.key,
            thread.picture_url.as_deref(),
        );
        let now = text::now_ms();
        if presence.is_some_and(|a| a.active_now(now)) {
            widgets::active_dot(ui.painter(), rect.center(), 20.0, p.bg, p.ok);
        }
        // "Active 5m ago" changes by itself: look again in a minute.
        if presence.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(60));
        }
        let mut info = avatar
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add_space(2.0);
            let name = ui.add(
                egui::Label::new(
                    RichText::new(&thread.name)
                        .font(FontId::new(16.0, fonts::bold()))
                        .color(p.text),
                )
                .truncate()
                .sense(Sense::click()),
            );
            info |= name
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
            let active = presence.and_then(|a| a.line(now));
            let subtitle = if thread.encrypted {
                "End-to-end encrypted"
            } else if thread.is_group {
                "Group chat"
            } else if let Some(line) = &active {
                line
            } else {
                "Messenger"
            };
            ui.horizontal(|ui| {
                if thread.encrypted {
                    let (r, _) = ui.allocate_exact_size(vec2(10.0, 12.0), Sense::hover());
                    widgets::lock_icon(ui.painter(), r.center(), 10.0, p.text_weak);
                }
                ui.label(RichText::new(subtitle).color(p.text_weak).small());
            });
        });
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
            if info_open {
                ui.painter()
                    .circle_filled(rect.center(), 18.0, p.accent.gamma_multiply(0.18));
            } else if resp.hovered() {
                ui.painter().circle_filled(rect.center(), 18.0, p.row_hover);
            }
            widgets::info_icon(ui.painter(), rect.center(), 18.0, p.accent);
            let tip = if info_open {
                "Hide chat details"
            } else {
                "Chat details"
            };
            info |= resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tip)
                .clicked();

            let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
            if resp.hovered() {
                ui.painter().circle_filled(rect.center(), 18.0, p.row_hover);
            }
            widgets::search_icon(ui.painter(), rect.center(), 16.0, p.accent);
            let tip = if cfg!(target_os = "macos") {
                "Search in this chat (\u{2318}F)"
            } else {
                "Search in this chat (Ctrl+F)"
            };
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tip)
                .clicked()
            {
                click = HeaderClick::Search;
            }
        });
        if info {
            click = HeaderClick::Info;
        }
    });
    click
}

/// A painted icon: painter, centre, size, colour.
type Icon = fn(&egui::Painter, egui::Pos2, f32, Color32);

struct MessageRow<'a> {
    msg: &'a ChatMessage,
    is_group: bool,
    first_in_group: bool,
    last_in_group: bool,
    now: i64,
    error: Option<&'a str>,
    progress: Option<f32>,
    /// Our user id.
    me: i64,
    /// The chat search, folded (empty: no search).
    query: &'a [char],
    /// This is the selected search hit.
    current_match: bool,
    /// Outline strength (1 → 0) after jumping here.
    flash: Option<f32>,
    /// Being edited in the composer.
    editing: bool,
    my_reaction: Option<String>,
    /// The sender's profile picture (incoming messages).
    sender_picture: Option<&'a str>,
    /// The people of the chat, for the names of who voted in a poll.
    people: &'a [crate::model::ReadReceipt],
    nicknames: Option<&'a std::collections::HashMap<i64, String>>,
}

impl MessageRow<'_> {
    /// Everything that can change the row's height. Search highlights, the
    /// flash and hover only repaint, and those rows are laid out anyway.
    fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let m = self.msg;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            &m.text,
            &m.sender_name,
            m.outgoing,
            m.pending,
            m.failed,
            m.edited,
            m.unsent,
            &m.mentions,
        )
            .hash(&mut h);
        (self.is_group, self.first_in_group, self.last_in_group).hash(&mut h);
        (self.error, self.progress.is_some(), &self.my_reaction).hash(&mut h);
        for a in &m.attachments {
            (
                &a.title,
                a.url.is_some(),
                a.preview_url.is_some(),
                a.width,
                a.height,
            )
                .hash(&mut h);
            a.local_path.hash(&mut h);
            // A link card's height depends on its texts.
            (&a.description, &a.source).hash(&mut h);
        }
        for r in &m.reactions {
            (r.actor_id, &r.emoji).hash(&mut h);
        }
        // A poll card's height depends on its texts.
        if let Some(poll) = &m.poll {
            poll.question.hash(&mut h);
            for o in &poll.options {
                o.text.hash(&mut h);
            }
        }
        m.reply_to
            .as_ref()
            .map(|r| (&r.message_id, &r.sender_name, &r.text))
            .hash(&mut h);
        h.finish()
    }

    /// One photo/video/sticker tile: paint it and handle clicks.
    fn tile(
        &self,
        ui: &mut egui::Ui,
        a: &AttachmentSummary,
        rect: Rect,
        index: usize,
        media: &mut MediaCache,
    ) -> Option<Action> {
        let m = self.msg;
        let clickable = matches!(a.kind, AttachmentKind::Image | AttachmentKind::Video);
        let id = Id::unique(("tile", &m.id, index));
        let sense = if clickable {
            Sense::click()
        } else {
            Sense::hover()
        };
        let resp = ui.interact(rect, id, sense);
        let key = media::thumb_key(a);
        let lookup = key.as_ref().map(|k| media.get(k));
        let load_failed = matches!(lookup, Some(Lookup::Failed(_)));
        media::paint_tile(
            ui,
            rect,
            a,
            TileState {
                lookup,
                progress: self.progress,
                pending: m.pending,
                failed: m.failed,
            },
            clickable && resp.hovered(),
        );
        if !clickable {
            return None;
        }
        let open = |save: bool| {
            a.url.clone().map(|url| Action::Media {
                url,
                filename: a.title.clone(),
                save,
            })
        };
        let mut action = None;
        let hint = match a.kind {
            AttachmentKind::Video if a.url.is_some() => "Play in your video player",
            AttachmentKind::Video => "Video",
            _ => "View photo",
        };
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let resp = if load_failed {
            resp.on_hover_text("Couldn't load. Click to retry")
        } else {
            resp.on_hover_text(hint)
        };
        if resp.clicked() {
            action = if load_failed {
                key.clone().map(Action::RetryImage)
            } else if a.kind == AttachmentKind::Image {
                Some(Action::View(a.clone()))
            } else {
                open(false)
            };
        }
        if a.url.is_some() {
            resp.context_menu(|ui| {
                if ui.button("Open in default app").clicked() {
                    action = open(false);
                    ui.close();
                }
                if ui.button("Save to Downloads").clicked() {
                    action = open(true);
                    ui.close();
                }
            });
        }
        action
    }

    /// The line above a message: who replied to whom, the group sender's name,
    /// "Edited".
    fn header_text(&self) -> Option<String> {
        let m = self.msg;
        let name_line = self.is_group && !m.outgoing && self.first_in_group;
        let reply = m.reply_to.as_ref().map(|r| {
            let me = self.me != 0;
            let who = if m.outgoing {
                "You".to_string()
            } else {
                m.sender_name.clone()
            };
            let target = if r.sender_id != 0 && r.sender_id == m.sender_id {
                if m.outgoing { "yourself" } else { "themself" }.to_string()
            } else if me && r.sender_id == self.me {
                "you".to_string()
            } else if r.sender_name.is_empty() {
                "a message".to_string()
            } else {
                r.sender_name.clone()
            };
            format!("{who} replied to {target}")
        });
        let base = reply.or_else(|| name_line.then(|| m.sender_name.clone()));
        match (base, m.edited) {
            (Some(b), true) => Some(format!("{b} \u{b7} Edited")),
            (Some(b), false) => Some(b),
            (None, true) => Some("Edited".to_string()),
            (None, false) => None,
        }
    }

    /// "You unsent a message": an outlined, empty bubble.
    fn show_unsent(&self, ui: &mut egui::Ui, p: &theme::Palette, max_w: f32) {
        let m = self.msg;
        let full_w = ui.available_width();
        let label = if m.outgoing {
            "You unsent a message".to_string()
        } else if m.sender_name.is_empty() {
            "A message was unsent".to_string()
        } else {
            format!("{} unsent a message", m.sender_name)
        };
        let g = widgets::one_line(
            ui,
            &label,
            FontId::proportional(13.5),
            p.text_weak,
            max_w - BUBBLE_PAD.x * 2.0,
        );
        let size = g.size() + BUBBLE_PAD * 2.0;
        let (row, _) = ui.allocate_exact_size(vec2(full_w, size.y), Sense::hover());
        let x = if m.outgoing {
            row.right() - SIDE_PAD - size.x
        } else {
            row.left() + SIDE_PAD + GUTTER
        };
        let bubble = Rect::from_min_size(pos2(x, row.top()), size);
        if ui.is_rect_visible(row) {
            ui.painter().rect_stroke(
                bubble,
                CornerRadius::same(18),
                Stroke::new(1.0, p.separator),
                egui::StrokeKind::Inside,
            );
            ui.painter().galley(bubble.min + BUBBLE_PAD, g, p.text_weak);
            if !m.outgoing && self.last_in_group {
                widgets::avatar(
                    ui.painter(),
                    pos2(row.left() + SIDE_PAD + 14.0, bubble.bottom() - 14.0),
                    14.0,
                    &m.sender_name,
                    m.sender_id,
                    self.sender_picture,
                );
            }
        }
    }

    /// Items of the message menu (right click, or the "more" button).
    fn menu_items(&self, ui: &mut egui::Ui, with_reactions: bool) -> Option<Action> {
        let m = self.msg;
        let mut action = None;
        if with_reactions {
            if let Some(emoji) = reactions::picker(ui, self.my_reaction.as_deref()) {
                action = Some(Action::React {
                    id: m.id.clone(),
                    emoji,
                });
                ui.close();
            }
            ui.separator();
        }
        if ui.button("Reply").clicked() {
            action = Some(Action::Reply(quote_of(m)));
            ui.close();
        }
        if !m.text.is_empty() && ui.button("Copy text").clicked() {
            action = Some(Action::Copy(m.text.clone()));
            ui.close();
        }
        if can_forward(m) && ui.button("Forward").clicked() {
            action = Some(Action::Forward(m.id.clone()));
            ui.close();
        }
        if m.outgoing && !m.text.is_empty() {
            let edit = ui
                .add_enabled(can_edit(m, self.now), egui::Button::new("Edit"))
                .on_disabled_hover_text("Messages can be edited for 15 minutes after sending.");
            if edit.clicked() {
                action = Some(Action::Edit(m.id.clone()));
                ui.close();
            }
        }
        if can_remove_for_me(m) && ui.button("Remove for you").clicked() {
            action = Some(Action::AskRemoveForMe(m.id.clone()));
            ui.close();
        }
        if m.outgoing {
            let unsend =
                egui::Button::new(RichText::new("Unsend").color(theme::palette(ui.ctx()).error));
            if ui.add(unsend).clicked() {
                action = Some(Action::AskUnsend(m.id.clone()));
                ui.close();
            }
        }
        action
    }

    /// React / reply / more, next to the message, while it is hovered (or one of its
    /// menus is open). Returns the right edge of the buttons, away from the message.
    fn action_buttons(
        &self,
        ui: &mut egui::Ui,
        p: &theme::Palette,
        content: Rect,
        hovered: bool,
        action: &mut Option<Action>,
    ) -> Option<f32> {
        let m = self.msg;
        let ids = [
            Id::unique(("react", &m.id)),
            Id::unique(("reply", &m.id)),
            Id::unique(("more", &m.id)),
        ];
        let open = |i: usize| egui::Popup::is_id_open(ui.ctx(), ids[i].with("popup"));
        if !hovered && !open(0) && !open(2) {
            return None;
        }
        let step = ACTION_SIZE + ACTION_GAP;
        let cy = content.center().y.min(content.top() + 40.0);
        let mut outer = 0.0;
        for (i, id) in ids.iter().enumerate() {
            let cx = if m.outgoing {
                content.left() - 8.0 - ACTION_SIZE / 2.0 - i as f32 * step
            } else {
                content.right() + 8.0 + ACTION_SIZE / 2.0 + i as f32 * step
            };
            outer = if m.outgoing {
                cx - ACTION_SIZE / 2.0
            } else {
                cx + ACTION_SIZE / 2.0
            };
            let rect = Rect::from_center_size(pos2(cx, cy), vec2(ACTION_SIZE, ACTION_SIZE));
            let resp = ui.interact(rect, *id, Sense::click());
            if resp.hovered() || open(i) {
                ui.painter()
                    .circle_filled(rect.center(), ACTION_SIZE / 2.0, p.row_hover);
            }
            let color = if resp.hovered() { p.text } else { p.text_weak };
            let (tip, icon): (&str, Icon) = match i {
                0 => ("React", widgets::smiley_icon),
                1 => ("Reply", widgets::reply_icon),
                _ => ("More", widgets::dots_icon),
            };
            icon(ui.painter(), rect.center(), 15.0, color);
            let resp = resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tip);
            match i {
                0 => {
                    let current = self.my_reaction.as_deref();
                    egui::Popup::menu(&resp).show(|ui| {
                        if let Some(emoji) = reactions::picker(ui, current) {
                            *action = Some(Action::React {
                                id: m.id.clone(),
                                emoji,
                            });
                            ui.close();
                        }
                    });
                }
                1 => {
                    if resp.clicked() {
                        *action = Some(Action::Reply(quote_of(m)));
                    }
                }
                _ => {
                    egui::Popup::menu(&resp).show(|ui| {
                        ui.set_min_width(140.0);
                        if let Some(a) = self.menu_items(ui, false) {
                            *action = Some(a);
                        }
                    });
                }
            }
        }
        Some(outer)
    }

    fn show(
        &self,
        ui: &mut egui::Ui,
        p: &theme::Palette,
        media: &mut MediaCache,
        voice: &mut Voice,
    ) -> Option<Action> {
        let m = self.msg;
        let mut action = None;
        let full_w = ui.available_width();
        let max_bubble_w = ((full_w - GUTTER - SIDE_PAD * 2.0) * 0.72).clamp(140.0, 560.0);
        let inner_max = max_bubble_w - BUBBLE_PAD.x * 2.0;

        if m.unsent {
            self.show_unsent(ui, p, max_bubble_w);
            return None;
        }

        // "Ann replied to you · Edited", or the sender's name in a group.
        if let Some(header) = self.header_text() {
            let g = widgets::one_line(
                ui,
                &header,
                FontId::proportional(12.0),
                p.text_weak,
                max_bubble_w,
            );
            let (r, _) = ui.allocate_exact_size(vec2(full_w, g.size().y + 3.0), Sense::hover());
            let x = if m.outgoing {
                r.right() - SIDE_PAD - 4.0 - g.size().x
            } else {
                r.left() + SIDE_PAD + GUTTER + 4.0
            };
            if m.reply_to.is_some() {
                let icon = if m.outgoing { x - 10.0 } else { x + 1.0 };
                widgets::reply_icon(
                    ui.painter(),
                    pos2(icon, r.top() + g.size().y / 2.0),
                    10.0,
                    p.text_weak,
                );
            }
            let x = if m.reply_to.is_some() && !m.outgoing {
                x + 14.0
            } else {
                x
            };
            ui.painter().galley(pos2(x, r.top()), g, p.text_weak);
        }

        // The quoted message, above the bubble, clickable.
        if let Some(quote) = &m.reply_to {
            const OVERLAP: f32 = 8.0;
            let g = widgets::wrapped_rows(
                ui,
                &quote.text,
                FontId::proportional(13.5),
                p.text_weak,
                inner_max,
                2,
            );
            let size = g.size() + vec2(BUBBLE_PAD.x * 2.0, BUBBLE_PAD.y * 2.0 + OVERLAP);
            let (r, _) = ui.allocate_exact_size(vec2(full_w, size.y - OVERLAP), Sense::hover());
            let x = if m.outgoing {
                r.right() - SIDE_PAD - size.x
            } else {
                r.left() + SIDE_PAD + GUTTER
            };
            let rect = Rect::from_min_size(pos2(x, r.top()), size);
            let click_rect = Rect::from_min_max(rect.min, pos2(rect.right(), r.bottom()));
            let resp = ui.interact(click_rect, Id::unique(("quote", &m.id)), Sense::click());
            let fill = if resp.hovered() {
                p.field_bg.gamma_multiply(0.8)
            } else {
                p.field_bg
            };
            ui.painter().rect_filled(rect, CornerRadius::same(16), fill);
            ui.painter().galley(rect.min + BUBBLE_PAD, g, p.text_weak);
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Show the original message")
                .clicked()
            {
                action = Some(Action::JumpTo(quote.message_id.clone()));
            }
        }

        let (fill, text_color, chip_fill) = if m.outgoing {
            (p.bubble_out, p.bubble_out_text, p.chip_out)
        } else {
            (p.bubble_in, p.bubble_in_text, p.chip_in)
        };
        let fill = if m.pending || m.failed {
            fill.gamma_multiply(0.6)
        } else {
            fill
        };

        // Lay out the content.
        let hits = text::find_folded(&m.text, self.query);
        let mentions: Vec<_> = m
            .mentions
            .iter()
            .filter_map(|x| crate::mentions::byte_range(&m.text, x))
            .collect();
        // A poll's message text only names the poll: the card shows it.
        let text_galley: Option<Arc<Galley>> =
            (!m.text.is_empty() && m.poll.is_none()).then(|| {
                if hits.is_empty() && mentions.is_empty() {
                    widgets::wrapped(
                        ui,
                        &m.text,
                        FontId::proportional(14.5),
                        text_color,
                        inner_max,
                    )
                } else {
                    let style = widgets::TextStyle {
                        font: FontId::proportional(14.5),
                        color: text_color,
                        // Our own bubbles are blue: mentions stay white there.
                        mention_color: if m.outgoing { text_color } else { p.accent },
                    };
                    widgets::wrapped_styled(
                        ui,
                        &m.text,
                        &style,
                        inner_max,
                        &hits,
                        self.current_match,
                        &mentions,
                    )
                }
            });
        // Links with a preview: cards under the message (see `link_card`).
        let cards: Vec<&AttachmentSummary> = m
            .attachments
            .iter()
            .filter(|a| link_card::is_card(a))
            .collect();
        let text_urls = text::find_urls(&m.text);
        // A link typed in the text and shown as a card is not listed again.
        let text_urls = if m.poll.is_some() || (!cards.is_empty() && text_urls.len() <= cards.len())
        {
            Vec::new()
        } else {
            text_urls
        };
        let chips: Vec<Chip> = m
            .attachments
            .iter()
            .filter(|a| !media::is_visual(a) && !voice::is_voice(a) && !link_card::is_card(a))
            .map(|a| Chip {
                label: format!("[{}] {}", kind_label(a.kind), a.title),
                url: a.url.clone(),
                save_as: a
                    .url
                    .as_deref()
                    .is_some_and(|u| u.starts_with(crate::e2ee::media::URL_SCHEME))
                    .then(|| a.title.clone()),
            })
            .chain(text_urls.into_iter().map(|u| Chip {
                label: format!(
                        "[Link] {}",
                        u.trim_start_matches("https://")
                            .trim_start_matches("http://")
                    ),
                url: Some(u.to_string()),
                save_as: None,
            }))
            .collect();
        let chip_pad = vec2(10.0, 5.0);
        let chip_galleys: Vec<Arc<Galley>> = chips
            .iter()
            .map(|c| {
                widgets::one_line(
                    ui,
                    &c.label,
                    FontId::proportional(13.5),
                    text_color,
                    inner_max - chip_pad.x * 2.0,
                )
            })
            .collect();
        let chip_gap = 4.0;
        let mut content = vec2(0.0, 0.0);
        if let Some(g) = &text_galley {
            content = g.size();
        }
        for (i, g) in chip_galleys.iter().enumerate() {
            content.x = content.x.max(g.size().x + chip_pad.x * 2.0);
            if i > 0 || text_galley.is_some() {
                content.y += chip_gap + 2.0;
            }
            content.y += g.size().y + chip_pad.y * 2.0;
        }
        let has_bubble = text_galley.is_some() || !chips.is_empty();
        let bubble_size = if has_bubble {
            content + BUBBLE_PAD * 2.0
        } else {
            egui::Vec2::ZERO
        };

        // Photos, videos, stickers and voice messages: tiles under the bubble, one
        // per line.
        let visuals: Vec<&AttachmentSummary> = m
            .attachments
            .iter()
            .filter(|a| media::is_visual(a) || voice::is_voice(a))
            .collect();
        let tile_gap = 4.0;
        let card_layouts: Vec<link_card::Card> = cards
            .iter()
            .map(|a| link_card::layout(ui, a, max_bubble_w, p))
            .collect();
        // A poll: a card after everything else.
        let poll_card = m
            .poll
            .as_ref()
            .map(|poll| super::poll::layout(ui, poll, max_bubble_w, p));
        // Tiles: the visuals, then the link cards.
        let tile_sizes: Vec<egui::Vec2> = visuals
            .iter()
            .map(|a| {
                if voice::is_voice(a) {
                    return voice::tile_size(max_bubble_w);
                }
                let loaded =
                    media::thumb_key(a).and_then(|k| media.peek(&k).map(|t| t.resolution()));
                media::tile_size(a, loaded, max_bubble_w)
            })
            .chain(card_layouts.iter().map(|c| c.size))
            .chain(poll_card.iter().map(|c| c.size))
            .collect();
        let mut total_h = bubble_size.y;
        for (i, t) in tile_sizes.iter().enumerate() {
            if has_bubble || i > 0 {
                total_h += tile_gap;
            }
            total_h += t.y;
        }
        // Reactions hang below the content, half outside it.
        let groups = reactions::groups(&m.reactions);
        let pill = (!groups.is_empty()).then(|| reactions::pill_size(ui, &groups));
        let pill_drop = if pill.is_some() { 14.0 } else { 0.0 };

        let (row, _) = ui.allocate_exact_size(vec2(full_w, total_h + pill_drop), Sense::hover());
        let left_of = |w: f32| {
            if m.outgoing {
                row.right() - SIDE_PAD - w
            } else {
                row.left() + SIDE_PAD + GUTTER
            }
        };
        let bubble = Rect::from_min_size(pos2(left_of(bubble_size.x), row.top()), bubble_size);
        let mut tile_rects = Vec::with_capacity(tile_sizes.len());
        let mut ty = row.top() + bubble_size.y;
        for (i, t) in tile_sizes.iter().enumerate() {
            if has_bubble || i > 0 {
                ty += tile_gap;
            }
            tile_rects.push(Rect::from_min_size(pos2(left_of(t.x), ty), *t));
            ty += t.y;
        }
        let content_rect = tile_rects
            .iter()
            .fold(has_bubble.then_some(bubble), |acc, r| {
                Some(acc.map_or(*r, |a| a.union(*r)))
            })
            .unwrap_or(bubble);

        if ui.is_rect_visible(row) {
            let big = 18;
            let small = 5;
            let joined_above = if self.first_in_group || m.reply_to.is_some() {
                big
            } else {
                small
            };
            let joined_below = if self.last_in_group { big } else { small };
            let corners = if m.outgoing {
                CornerRadius {
                    nw: big,
                    sw: big,
                    ne: joined_above,
                    se: joined_below,
                }
            } else {
                CornerRadius {
                    ne: big,
                    se: big,
                    nw: joined_above,
                    sw: joined_below,
                }
            };
            // Right click anywhere on the message: its menu (tiles keep their own).
            let can_act = actionable(m);
            if can_act {
                let resp =
                    ui.interact(content_rect, Id::unique(("content", &m.id)), Sense::click());
                resp.context_menu(|ui| {
                    if let Some(a) = self.menu_items(ui, true) {
                        action = Some(a);
                    }
                });
            }
            if has_bubble {
                ui.painter().rect_filled(bubble, corners, fill);
            }

            for (i, ((a, card), r)) in cards
                .iter()
                .zip(&card_layouts)
                .zip(&tile_rects[visuals.len()..])
                .enumerate()
            {
                let resp = ui.interact(*r, Id::unique(("card", &m.id, i)), Sense::click());
                let hovered = resp.hovered();
                link_card::paint(ui, *r, card, a, media, p, hovered);
                let url = a.url.clone().unwrap_or_default();
                let resp = resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(&url);
                if resp.clicked()
                    && let Some(url) = text::web_url(&url)
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                if can_act {
                    resp.context_menu(|ui| {
                        if let Some(a) = self.menu_items(ui, true) {
                            action = Some(a);
                        }
                    });
                }
            }
            if let (Some(poll), Some(card), Some(r)) = (&m.poll, &poll_card, tile_rects.last()) {
                let name_of = |id: i64| {
                    let person = || self.people.iter().find(|p| p.user_id == id);
                    self.nicknames
                        .and_then(|n| n.get(&id))
                        .or_else(|| person().map(|p| &p.name))
                        .map_or_else(|| "Someone".to_string(), Clone::clone)
                };
                let look = super::poll::Look {
                    me: self.me,
                    name_of: &name_of,
                    faded: m.pending || m.failed,
                };
                let id = Id::unique(("poll", &m.id));
                if let Some(options) = super::poll::paint(ui, *r, card, poll, &look, id, p) {
                    action = Some(Action::VotePoll {
                        id: m.id.clone(),
                        options,
                    });
                }
            }
            for (i, (a, r)) in visuals.iter().zip(&tile_rects).enumerate() {
                if voice::is_voice(a) {
                    let look = voice::TileLook {
                        outgoing: m.outgoing,
                        faded: m.pending || m.failed,
                    };
                    voice::tile(ui, *r, Id::unique(("voice", &m.id, i)), a, look, voice);
                } else if let Some(act) = self.tile(ui, a, *r, i, media) {
                    action = Some(act);
                }
            }

            // Sender avatar next to the last incoming message of a run.
            if !m.outgoing && self.last_in_group {
                widgets::avatar(
                    ui.painter(),
                    pos2(row.left() + SIDE_PAD + 14.0, content_rect.bottom() - 14.0),
                    14.0,
                    &m.sender_name,
                    m.sender_id,
                    self.sender_picture,
                );
            }

            let mut y = bubble.top() + BUBBLE_PAD.y;
            if let Some(g) = &text_galley {
                let r = Rect::from_min_size(pos2(bubble.left() + BUBBLE_PAD.x, y), g.size());
                let label = ui.put(r, egui::Label::new(g.clone()).selectable(true));
                if can_act {
                    label.context_menu(|ui| {
                        if let Some(a) = self.menu_items(ui, true) {
                            action = Some(a);
                        }
                    });
                }
                y += g.size().y;
            }
            for (i, (chip, g)) in chips.iter().zip(&chip_galleys).enumerate() {
                if i > 0 || text_galley.is_some() {
                    y += chip_gap + 2.0;
                }
                let r = Rect::from_min_size(
                    pos2(bubble.left() + BUBBLE_PAD.x, y),
                    g.size() + chip_pad * 2.0,
                );
                y = r.bottom();
                let id = Id::unique(("chip", &m.id, i));
                let sense = if chip.url.is_some() {
                    Sense::click()
                } else {
                    Sense::hover()
                };
                let response = ui.interact(r, id, sense);
                let hovered = chip.url.is_some() && response.hovered();
                let fill = if hovered {
                    chip_fill.gamma_multiply(1.15)
                } else {
                    chip_fill
                };
                ui.painter().rect_filled(r, CornerRadius::same(8), fill);
                ui.painter().galley(r.min + chip_pad, g.clone(), text_color);
                if hovered {
                    let underline_y = r.min.y + chip_pad.y + g.size().y;
                    ui.painter().hline(
                        r.min.x + chip_pad.x..=r.min.x + chip_pad.x + g.size().x,
                        underline_y,
                        Stroke::new(1.0, text_color),
                    );
                }
                if let (Some(url), Some(name)) = (&chip.url, &chip.save_as) {
                    let response = response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Save to Downloads");
                    if response.clicked() {
                        action = Some(Action::Media {
                            url: url.clone(),
                            filename: name.clone(),
                            save: true,
                        });
                    }
                } else if let Some(url) = &chip.url {
                    let response = response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(url);
                    if response.clicked()
                        && let Some(url) = text::web_url(url)
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                }
            }

            // Outline: the selected search hit, a message we jumped to, or the one
            // being edited.
            let outline = if self.editing || self.current_match {
                Some(1.0)
            } else {
                self.flash
            };
            if let Some(strength) = outline.filter(|s| *s > 0.0) {
                ui.painter().rect_stroke(
                    content_rect.expand(2.0),
                    CornerRadius::same(big + 2),
                    Stroke::new(2.0, p.accent.gamma_multiply(strength)),
                    egui::StrokeKind::Outside,
                );
            }

            // Reactions pill, over the bottom edge of the content.
            if let Some(size) = pill {
                let x = if m.outgoing {
                    content_rect.left() + 6.0
                } else {
                    content_rect.right() - size.x - 6.0
                };
                let x = x.max(row.left() + SIDE_PAD + GUTTER - 4.0);
                let rect = Rect::from_min_size(pos2(x, content_rect.bottom() - 6.0), size);
                let mine = self.my_reaction.is_some();
                reactions::pill(ui, rect, Id::unique(("pill", &m.id)), &groups, mine);
            }

            // React / reply / more, and the time, next to the hovered message.
            let hovered = ui.rect_contains_pointer(row);
            let edge = if can_act {
                self.action_buttons(ui, p, content_rect, hovered, &mut action)
            } else {
                None
            };
            if hovered {
                let label = text::separator_label(self.now, m.timestamp_ms);
                let g =
                    widgets::one_line(ui, &label, FontId::proportional(11.5), p.text_weak, 200.0);
                let x = match (m.outgoing, edge) {
                    (true, Some(e)) => e - 8.0 - g.size().x,
                    (true, None) => content_rect.left() - 10.0 - g.size().x,
                    (false, Some(e)) => e + 8.0,
                    (false, None) => content_rect.right() + 10.0,
                };
                let cy = content_rect.center().y.min(content_rect.top() + 40.0);
                if x > row.left() && x + g.size().x < row.right() {
                    ui.painter()
                        .galley(pos2(x, cy - g.size().y / 2.0), g, p.text_weak);
                }
            }

            // Failed: red "!" left of the bubble, clickable.
            if m.failed {
                let c = pos2(content_rect.left() - 14.0, content_rect.center().y);
                let r = Rect::from_center_size(c, vec2(18.0, 18.0));
                let resp = ui.interact(r, Id::unique(("retry_icon", &m.id)), Sense::click());
                ui.painter().circle_filled(c, 8.0, p.error);
                ui.painter().text(
                    c,
                    Align2::CENTER_CENTER,
                    "!",
                    FontId::new(12.0, fonts::bold()),
                    Color32::WHITE,
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Retry")
                    .clicked()
                {
                    action = m.otid.clone().map(Action::Retry);
                }
            }
        }
        // `ui.put` (the selectable text) moves the layout cursor back up to the
        // bottom of the text; the next row starts under this one.
        ui.advance_cursor_after_rect(row);

        // Status line under our own pending / failed messages.
        if m.outgoing && (m.pending || m.failed) {
            let (label, color) = if m.failed {
                ("Failed to send. Click to retry", p.error)
            } else {
                ("Sending…", p.text_weak)
            };
            if m.failed || self.last_in_group {
                let g = widgets::one_line(ui, label, FontId::proportional(11.5), color, full_w);
                ui.add_space(3.0);
                let (r, _) = ui.allocate_exact_size(vec2(full_w, g.size().y), Sense::hover());
                let text_rect =
                    Rect::from_min_size(pos2(r.right() - SIDE_PAD - g.size().x, r.top()), g.size());
                ui.painter().galley(text_rect.min, g, color);
                if m.failed {
                    let resp = ui.interact(text_rect, Id::unique(("retry", &m.id)), Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let resp = match self.error {
                        Some(reason) => resp.on_hover_text(reason),
                        None => resp,
                    };
                    if resp.clicked() {
                        action = m.otid.clone().map(Action::Retry);
                    }
                }
            }
        }
        action
    }
}

/// "Seen" / "Seen by Ann, Bob" / "Sent" under our message when it is the last one.
fn seen_line<'a>(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    last: &ChatMessage,
    receipts: &'a [ReadReceipt],
    nickname: impl Fn(i64) -> Option<&'a str>,
    is_group: bool,
) {
    if !last.outgoing || last.pending || last.failed || last.unsent {
        return;
    }
    let seers: Vec<&ReadReceipt> = receipts
        .iter()
        .filter(|r| r.watermark_ms >= last.timestamp_ms)
        .collect();
    let first_name = |r: &ReadReceipt| match nickname(r.user_id) {
        Some(nickname) => nickname.to_string(),
        None => r
            .name
            .split_whitespace()
            .last()
            .unwrap_or("Someone")
            .to_string(),
    };
    let label = match seers.len() {
        0 => "Sent".to_string(),
        _ if !is_group => "Seen".to_string(),
        n if n == receipts.len() && n > 3 => "Seen by everyone".to_string(),
        1..=3 => {
            let names: Vec<String> = seers.iter().map(|r| first_name(r)).collect();
            format!("Seen by {}", join_names(&names))
        }
        n => {
            let names: Vec<String> = seers.iter().take(2).map(|r| first_name(r)).collect();
            format!("Seen by {}, {} and {} others", names[0], names[1], n - 2)
        }
    };
    let width = ui.available_width();
    let g = widgets::one_line(
        ui,
        &label,
        FontId::proportional(11.5),
        p.text_weak,
        width / 2.0,
    );
    let avatars = seers.len().min(4);
    let (r, resp) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
    let mut x = r.right() - SIDE_PAD;
    for s in seers.iter().take(avatars) {
        widgets::avatar(
            ui.painter(),
            pos2(x - 7.0, r.center().y),
            7.0,
            &s.name,
            s.user_id,
            s.picture_url.as_deref(),
        );
        x -= 16.0;
    }
    let text_x = x - if avatars > 0 { 4.0 } else { 0.0 } - g.size().x;
    ui.painter().galley(
        pos2(text_x, r.center().y - g.size().y / 2.0),
        g,
        p.text_weak,
    );
    if !seers.is_empty() && is_group {
        let all: Vec<&str> = seers
            .iter()
            .map(|r| nickname(r.user_id).unwrap_or(&r.name))
            .collect();
        resp.on_hover_text(format!("Seen by {}", all.join(", ")));
    }
    ui.add_space(4.0);
}

/// "Ann", "Ann and Bob", "Ann, Bob and Chi".
fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Three bouncing dots in an incoming bubble while someone types.
/// The "@" list above the composer (`field`): the row clicked, if any.
fn mention_popup(ui: &egui::Ui, field: Rect, list: &[Member], selected: usize) -> Option<usize> {
    let p = theme::palette(ui.ctx());
    let mut clicked = None;
    egui::Area::new(Id::unique("mention_popup"))
        .order(egui::Order::Foreground)
        .pivot(Align2::LEFT_BOTTOM)
        .fixed_pos(field.left_top() - vec2(0.0, 6.0))
        .show(ui.ctx(), |ui| {
            Frame::popup(ui.style()).show(ui, |ui| {
                let width = field.width().clamp(200.0, 320.0);
                ui.set_width(width);
                for (i, m) in list.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
                    if i == selected || resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(6), p.row_hover);
                    }
                    let c = pos2(rect.left() + 18.0, rect.center().y);
                    widgets::avatar(ui.painter(), c, 13.0, &m.name, m.id, m.picture.as_deref());
                    // The mention is written with the real name.
                    let name = match &m.nickname {
                        Some(nickname) => format!("{} ({nickname})", m.name),
                        None => m.name.clone(),
                    };
                    let g = widgets::one_line(
                        ui,
                        &name,
                        FontId::proportional(14.0),
                        p.text,
                        width - 50.0,
                    );
                    ui.painter().galley(
                        pos2(c.x + 22.0, rect.center().y - g.size().y / 2.0),
                        g,
                        p.text,
                    );
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        clicked = Some(i);
                    }
                }
            });
        });
    clicked
}

/// The "New messages" line across the chat; returns its rect.
fn new_messages_line(ui: &mut egui::Ui, p: &theme::Palette, width: f32) -> Rect {
    ui.add_space(6.0);
    let (r, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    let g = widgets::one_line(
        ui,
        "New messages",
        FontId::new(12.0, fonts::bold()),
        p.accent,
        width,
    );
    let half = g.size().x / 2.0 + 10.0;
    let y = r.center().y;
    let stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.6));
    ui.painter()
        .hline(r.left() + SIDE_PAD..=r.center().x - half, y, stroke);
    ui.painter()
        .hline(r.center().x + half..=r.right() - SIDE_PAD, y, stroke);
    ui.painter()
        .galley(r.center() - g.size() / 2.0, g, p.accent);
    ui.add_space(6.0);
    r
}

fn typing_bubble(ui: &mut egui::Ui, p: &theme::Palette, typists: &[Typist], is_group: bool) {
    let width = ui.available_width();
    ui.add_space(4.0);
    if is_group {
        let names: Vec<String> = typists
            .iter()
            .map(|t| {
                t.name
                    .split_whitespace()
                    .last()
                    .unwrap_or("Someone")
                    .to_string()
            })
            .collect();
        let label = match names.len() {
            1 => format!("{} is typing", names[0]),
            2 | 3 => format!("{} are typing", join_names(&names)),
            n => format!("{n} people are typing"),
        };
        let g = widgets::one_line(ui, &label, FontId::proportional(12.0), p.text_weak, width);
        let (r, _) = ui.allocate_exact_size(vec2(width, g.size().y + 3.0), Sense::hover());
        ui.painter().galley(
            pos2(r.left() + SIDE_PAD + GUTTER + 4.0, r.top()),
            g,
            p.text_weak,
        );
    }
    let (row, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    let bubble = Rect::from_min_size(
        pos2(row.left() + SIDE_PAD + GUTTER, row.top()),
        vec2(60.0, 34.0),
    );
    ui.painter()
        .rect_filled(bubble, CornerRadius::same(17), p.bubble_in);
    let t = ui.input(|i| i.time) as f32;
    for i in 0..3 {
        let phase = t * std::f32::consts::TAU * 1.1 - i as f32 * 0.7;
        let up = phase.sin().max(0.0);
        let c = pos2(
            bubble.left() + 18.0 + i as f32 * 12.0,
            bubble.center().y - up * 3.0,
        );
        ui.painter()
            .circle_filled(c, 3.5, p.text_weak.gamma_multiply(0.45 + 0.55 * up));
    }
    if let Some(first) = typists.first() {
        widgets::avatar(
            ui.painter(),
            pos2(row.left() + SIDE_PAD + 14.0, bubble.center().y),
            14.0,
            &first.name,
            first.user_id,
            first.picture.as_deref(),
        );
    }
    ui.add_space(6.0);
}

/// The keys the composer keeps to itself. Esc cancels a reply or an edit, and Tab
/// picks from the "@" list: egui would move the focus away first.
fn composer_keys(mention_list_open: bool) -> egui::EventFilter {
    egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        escape: true,
        tab: mention_list_open,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_for_you_is_for_sent_messages() {
        let sent = ChatMessage {
            id: "mid.1".into(),
            ..Default::default()
        };
        assert!(can_remove_for_me(&sent));
        let pending = ChatMessage {
            pending: true,
            ..sent.clone()
        };
        assert!(!can_remove_for_me(&pending));
        let failed = ChatMessage {
            failed: true,
            ..sent.clone()
        };
        assert!(!can_remove_for_me(&failed));
        assert_eq!(Removal::ForMe("a".into()).id(), "a");
        assert_eq!(Removal::Everyone("b".into()).id(), "b");
    }

    #[test]
    fn new_messages_line_and_where_the_chat_opens() {
        let m = |id: &str, ts, outgoing| ChatMessage {
            id: id.into(),
            timestamp_ms: ts,
            outgoing,
            ..Default::default()
        };
        let msgs = [
            m("a", 10, false),
            m("b", 20, true),
            m("c", 30, true),
            m("d", 30, false),
            m("e", 40, false),
        ];
        // Our own messages and anything read are never "new".
        assert_eq!(first_new(&msgs, 20), Some((3, "d")));
        assert_eq!(first_new(&msgs, 30), Some((4, "e")));
        assert_eq!(first_new(&msgs, 40), None);
        assert_eq!(first_new(&[], 0), None);

        let mut v = ThreadView::default();
        v.on_open(Some(30));
        v.place_divider(&msgs);
        assert!(v.scroll_to_bottom && !v.scroll_to_divider);
        let many: Vec<ChatMessage> = (0..8).map(|i| m(&i.to_string(), i, false)).collect();
        v.on_open(Some(1));
        // Not loaded yet: decided once they are.
        v.place_divider(&[]);
        assert!(v.scroll_to_bottom && v.divider_pending);
        v.place_divider(&many);
        assert!(!v.scroll_to_bottom && v.scroll_to_divider);
        v.on_open(None);
        v.place_divider(&many);
        assert!(v.scroll_to_bottom && v.new_since.is_none());
    }

    #[test]
    fn esc_and_tab_reach_the_composer() {
        let focused_after = |key: Key, mention_list_open: bool| {
            let ctx = egui::Context::default();
            let (id, next) = (Id::unique("composer"), Id::unique("next"));
            let (mut text, mut other) = (String::new(), String::new());
            let mut frame = |events: Vec<egui::Event>, focus: bool| {
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let edit = egui::TextEdit::multiline(&mut text)
                        .id(id)
                        .event_filter(composer_keys(mention_list_open));
                    let r = ui.add(edit);
                    if focus {
                        r.request_focus();
                    }
                    ui.add(egui::TextEdit::singleline(&mut other).id(next));
                });
                // Nothing is painted: egui wants that said.
                out.textures_delta.clear();
            };
            frame(Vec::new(), true);
            frame(Vec::new(), false);
            let press = egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            frame(vec![press], false);
            frame(Vec::new(), false);
            ctx.memory(|m| m.focused()) == Some(id)
        };
        assert!(focused_after(Key::Escape, false));
        assert!(focused_after(Key::Tab, true));
        assert!(!focused_after(Key::Tab, false), "Tab still moves on");
    }

    #[test]
    fn older_messages_can_load_once_a_jump_has_ended() {
        let mut v = ThreadView::default();
        v.on_open(None);
        v.jump_to("a".into());
        let t = Instant::now();
        v.settle(false, true, t);
        v.settle(false, false, t + Duration::from_millis(100));
        assert!(!v.settled, "still scrolling there");
        v.settle(false, false, t + JUMP_SETTLES + Duration::from_millis(1));
        assert!(v.settled);
        // Opened again: undecided until it reaches the bottom.
        v.on_open(None);
        v.settle(false, false, t + JUMP_SETTLES * 2);
        assert!(!v.settled);
        v.settle(true, false, t + JUMP_SETTLES * 2);
        assert!(v.settled);
    }

    #[test]
    fn pasted_text_counts_as_files_only_when_every_line_is_one() {
        let dir = std::env::temp_dir().join(format!("mn-paste-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("a b.png");
        std::fs::write(&photo, b"x").unwrap();
        let uri = url::Url::from_file_path(&photo).unwrap().to_string();
        assert_eq!(pasted_files(&uri), Some(vec![photo.clone()]));
        let plain = photo.to_string_lossy().to_string();
        assert_eq!(pasted_files(&plain), Some(vec![photo.clone()]));
        assert_eq!(pasted_files(&format!("{uri}\nhello")), None);
        assert_eq!(pasted_files("hello there"), None);
        // A path that is not a photo/video stays text.
        let txt = dir.join("notes.txt");
        std::fs::write(&txt, b"x").unwrap();
        assert_eq!(pasted_files(&txt.to_string_lossy()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edit_window_and_names() {
        let now = 100 * 60_000;
        let m = ChatMessage {
            outgoing: true,
            text: "hi".into(),
            timestamp_ms: now - 60_000,
            ..Default::default()
        };
        assert!(can_edit(&m, now));
        assert!(!can_edit(&m, now + EDIT_WINDOW_MS));
        assert!(!can_edit(
            &ChatMessage {
                outgoing: false,
                ..m.clone()
            },
            now
        ));
        assert!(!can_edit(
            &ChatMessage {
                unsent: true,
                ..m.clone()
            },
            now
        ));
        let names = |v: &[&str]| join_names(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(names(&["Ann"]), "Ann");
        assert_eq!(names(&["Ann", "Bob"]), "Ann and Bob");
        assert_eq!(names(&["Ann", "Bob", "Chi"]), "Ann, Bob and Chi");
    }
}
