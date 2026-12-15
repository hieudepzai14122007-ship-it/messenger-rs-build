//! Right side: conversation header, message list and composer.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Galley, Id, Key, KeyboardShortcut, Margin,
    Modifiers, Rect, RichText, Sense, Stroke, TextEdit, pos2, vec2,
};

use super::media::{self, Lookup, MediaCache, TileState};
use super::voice::{self, Voice};
use super::{App, fonts, text, theme, widgets};
use crate::model::{
    AttachmentKind, AttachmentSummary, ChatMessage, ImageKey, ThreadKey, ThreadSummary, UiCommand,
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
    /// The list has reached the bottom since the chat was opened. Until then
    /// the top of the list is not a request for older history.
    settled: bool,
    /// Scroll offset to apply on the next frame.
    pending_offset: Option<f32>,
    scroll_to_bottom: bool,
    /// Files just sent: scroll down once their messages show up (they come
    /// back from the backend a frame or more later).
    pub(super) reveal: Vec<String>,
    focus_composer: bool,
    /// Height of the composer text last frame (the row is sized from it).
    composer_height: f32,
}

impl ThreadView {
    pub fn on_open(&mut self) {
        self.opened_at = Some(Instant::now());
        self.scroll_to_bottom = true;
        self.settled = false;
        self.reveal.clear();
        self.focus_composer = true;
    }

    pub fn older_loaded(&mut self, has_more: bool) {
        self.loading_older_since = None;
        self.exhausted = !has_more;
        self.last_older = Some(Instant::now());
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
        if !thread.encrypted {
            self.drop_files_ui(ui, key, area);
        }

        egui::Panel::top("conversation_header")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| header_ui(ui, &thread));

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
            Frame::new()
                .fill(p.field_bg)
                .corner_radius(CornerRadius::same(18))
                .inner_margin(Margin::symmetric(14, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(14.0, 16.0), Sense::hover());
                        widgets::lock_icon(ui.painter(), r.center(), 12.0, p.text_weak);
                        ui.label(super::weak(
                            "End-to-end encrypted chats are not supported yet (coming in stage 3)",
                            ui.ctx(),
                        ));
                    });
                });
            return;
        }

        let key = thread.key;
        if self.voice.recording_in(key) {
            let height = self.views.entry(key).or_default().composer_height.clamp(36.0, 140.0);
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
        let mut send_now = false;
        let mut pick = false;
        let mut record = false;
        let view = self.views.entry(key).or_default();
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
            if ui
                .add(attach)
                .on_hover_text("Send photos or videos (or drop them here)")
                .clicked()
            {
                pick = true;
            }
            let mic = voice::round_button(ui, p.field_bg, "Record a voice message");
            voice::mic_icon(ui.painter(), mic.rect.center(), 17.0, p.accent);
            if mic.clicked() {
                record = true;
            }
            let text_width = (ui.available_width() - button_size.x - gap).max(80.0);
            ui.allocate_ui(vec2(text_width, row_height), |ui| {
                let output = egui::ScrollArea::vertical()
                    .id_salt(("composer_scroll", key))
                    .max_height(140.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        let response = ui.add(
                            TextEdit::multiline(&mut view.draft)
                                .id(Id::unique(("composer", key)))
                                .hint_text("Aa")
                                .desired_rows(1)
                                .desired_width(text_width)
                                .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                                .frame(
                                    Frame::new()
                                        .fill(p.field_bg)
                                        .corner_radius(CornerRadius::same(18))
                                        .inner_margin(Margin::symmetric(14, 8)),
                                ),
                        );
                        if std::mem::take(&mut view.focus_composer) {
                            response.request_focus();
                        }
                        if response.has_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift)
                        {
                            send_now = true;
                        }
                    });
                let wanted = output.content_size.y;
                if (wanted - view.composer_height).abs() > 0.5 {
                    view.composer_height = wanted;
                    ui.ctx().request_repaint();
                }
            });

            let can_send = !view.draft.trim().is_empty();
            let button = egui::Button::new(
                RichText::new("Send")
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
        if send_now {
            self.send_draft(key);
        }
        if pick {
            self.pick_files(key);
        }
        if record && let Err(e) = self.voice.start_recording(key) {
            tracing::warn!(error = %e, "could not start recording");
            self.notice = Some((e, Instant::now()));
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
        for path in files.into_iter().take(MAX_FILES_AT_ONCE) {
            let otid = crate::model::new_otid();
            self.view(key).reveal.push(otid.clone());
            self.send(UiCommand::SendFile {
                thread: key,
                path,
                otid,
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
        view.draft.clear();
        view.scroll_to_bottom = true;
        let otid = crate::model::new_otid();
        let (my_id, my_name) = self.store.me.clone().unwrap_or((0, "You".into()));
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
            failed: false,
            attachments: Vec::new(),
        });
        self.send(UiCommand::SendText {
            thread: key,
            text,
            otid,
        });
    }

    fn retry_send(&mut self, key: ThreadKey, old_otid: &str) {
        let otid = crate::model::new_otid();
        let file = self.store.failed_file(key, old_otid);
        if let Some(text) = self.store.retry(key, old_otid, &otid, text::now_ms()) {
            self.view(key).scroll_to_bottom = true;
            let cmd = match file {
                Some(path) => UiCommand::SendFile {
                    thread: key,
                    path,
                    otid,
                },
                None => UiCommand::SendText {
                    thread: key,
                    text,
                    otid,
                },
            };
            self.send(cmd);
        }
    }

    fn messages_ui(&mut self, ui: &mut egui::Ui, thread: &ThreadSummary) {
        let p = theme::palette(ui.ctx());
        let key = thread.key;
        if thread.encrypted {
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
                "Its messages can't be shown in this version yet.",
                egui::TextStyle::Body.resolve(ui.style()),
                p.text_weak,
            );
            return;
        }

        let now = text::now_ms();
        let store = &self.store;
        let media = &mut self.media;
        let voice = &mut self.voice;
        let view = self.views.entry(key).or_default();
        let msgs = store.messages(key);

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
        let scroll_to_bottom = std::mem::take(&mut view.scroll_to_bottom);
        let mut revealed: Vec<String> = Vec::new();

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
            if loading_older {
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

                let row = MessageRow {
                    msg: m,
                    is_group: thread.is_group,
                    first_in_group,
                    last_in_group,
                    now,
                    error: m.otid.as_deref().and_then(|o| store.send_error(o)),
                    progress: m.otid.as_deref().and_then(|o| store.upload_progress(o)),
                };
                if let Some(action) = row.show(ui, &p, media, voice) {
                    actions.push(action);
                }
                ui.add_space(if last_in_group { 10.0 } else { 2.0 });
            }
            ui.add_space(4.0);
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
            }
        });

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
        // A slow first frame must not read as "scrolled to the top".
        view.settled |= view.was_at_bottom && !scroll_to_bottom;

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
            view.loading_older_since = Some(Instant::now());
            view.last_older = view.loading_older_since;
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

        for action in actions {
            match action {
                Action::LoadOlder => {
                    tracing::debug!(thread = key, "loading older messages");
                    self.send(UiCommand::LoadOlder { thread: key });
                }
                Action::Retry(otid) => self.retry_send(key, &otid),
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

fn header_ui(ui: &mut egui::Ui, thread: &ThreadSummary) {
    let p = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
        widgets::avatar(ui.painter(), rect.center(), 20.0, &thread.name, thread.key);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(&thread.name)
                        .font(FontId::new(16.0, fonts::bold()))
                        .color(p.text),
                )
                .truncate(),
            );
            let subtitle = if thread.encrypted {
                "End-to-end encrypted"
            } else if thread.is_group {
                "Group chat"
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
    });
}

struct MessageRow<'a> {
    msg: &'a ChatMessage,
    is_group: bool,
    first_in_group: bool,
    last_in_group: bool,
    now: i64,
    error: Option<&'a str>,
    progress: Option<f32>,
}

impl MessageRow<'_> {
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

        // Sender name above the first incoming message of a group chat run.
        if self.is_group && !m.outgoing && self.first_in_group {
            let g = widgets::one_line(
                ui,
                &m.sender_name,
                FontId::proportional(12.0),
                p.text_weak,
                max_bubble_w,
            );
            let (r, _) = ui.allocate_exact_size(vec2(full_w, g.size().y + 3.0), Sense::hover());
            ui.painter().galley(
                pos2(r.left() + SIDE_PAD + GUTTER + 12.0, r.top()),
                g,
                p.text_weak,
            );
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
        let text_galley: Option<Arc<Galley>> = (!m.text.is_empty()).then(|| {
            widgets::wrapped(
                ui,
                &m.text,
                FontId::proportional(14.5),
                text_color,
                inner_max,
            )
        });
        let chips: Vec<Chip> = m
            .attachments
            .iter()
            .filter(|a| !media::is_visual(a) && !voice::is_voice(a))
            .map(|a| Chip {
                label: format!("[{}] {}", kind_label(a.kind), a.title),
                url: a.url.clone(),
            })
            .chain(text::find_urls(&m.text).into_iter().map(|u| Chip {
                label: format!(
                        "[Link] {}",
                        u.trim_start_matches("https://")
                            .trim_start_matches("http://")
                    ),
                url: Some(u.to_string()),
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
            .collect();
        let mut total_h = bubble_size.y;
        for (i, t) in tile_sizes.iter().enumerate() {
            if has_bubble || i > 0 {
                total_h += tile_gap;
            }
            total_h += t.y;
        }

        let (row, _) = ui.allocate_exact_size(vec2(full_w, total_h), Sense::hover());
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
            let joined_above = if self.first_in_group { big } else { small };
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
            if has_bubble {
                ui.painter().rect_filled(bubble, corners, fill);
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
                );
            }

            let mut y = bubble.top() + BUBBLE_PAD.y;
            if let Some(g) = &text_galley {
                let r = Rect::from_min_size(pos2(bubble.left() + BUBBLE_PAD.x, y), g.size());
                ui.put(r, egui::Label::new(g.clone()).selectable(true));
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
                if let Some(url) = &chip.url {
                    let response = response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(url);
                    if response.clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                }
            }

            // Time next to the hovered message.
            if ui.rect_contains_pointer(row) {
                let label = text::separator_label(self.now, m.timestamp_ms);
                let g =
                    widgets::one_line(ui, &label, FontId::proportional(11.5), p.text_weak, 200.0);
                let x = if m.outgoing {
                    content_rect.left() - 10.0 - g.size().x
                } else {
                    content_rect.right() + 10.0
                };
                if x > row.left() && x + g.size().x < row.right() {
                    ui.painter().galley(
                        pos2(x, content_rect.center().y - g.size().y / 2.0),
                        g,
                        p.text_weak,
                    );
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
