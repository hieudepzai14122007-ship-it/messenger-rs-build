//! egui user interface. Talks to the backend only through `UiCommand` / `UiEvent`.

mod chat_list;
mod chats;
mod conversation;
pub mod desktop;
mod emoji;
mod export;
mod fonts;
mod forward;
mod group;
mod info;
mod keys;
mod link_card;
mod list_filter;
mod login;
mod media;
mod mention_pick;
mod new_chat;
mod pictures;
mod poll;
mod reactions;
mod report;
mod search;
mod search_all;
mod seen;
mod settings;
mod spell;
mod stickers;
mod store;
mod text;
mod theme;
mod voice;
mod widgets;

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use egui::{Align2, FontId, RichText};

use crate::model::{
    AttachmentSummary, ConnState, EncryptionState, HistoryState, ThreadKey, UiCommand, UiEvent,
    UpdateState,
};
use conversation::ThreadView;
use login::LoginForm;
use store::Store;

/// How long a `Notice` stays on screen (a toast at the bottom).
const NOTICE_TTL: Duration = Duration::from_secs(6);

/// The smallest window, in points.
pub const MIN_WINDOW: [f32; 2] = [640.0, 420.0];
/// The room an open chat needs next to the chat list or its details.
const CHAT_MIN_WIDTH: f32 = 320.0;

pub struct App {
    ctx: egui::Context,
    tx: Sender<UiCommand>,
    rx: Receiver<UiEvent>,
    /// `None` until the backend reports its first state.
    state: Option<ConnState>,
    backend_gone: bool,
    store: Store,
    selected: Option<ThreadKey>,
    views: HashMap<ThreadKey, ThreadView>,
    search: String,
    login: LoginForm,
    notice: Option<(String, Instant)>,
    confirm_logout: bool,
    fonts_checked: bool,
    media: media::MediaCache,
    /// Voice messages: playing, recording and their sound.
    voice: voice::Voice,
    /// Photo shown in the full-window viewer.
    viewer: Option<AttachmentSummary>,
    /// How encrypted chats are doing.
    encryption: EncryptionState,
    /// Restoring older encrypted messages with the Messenger PIN.
    history: HistoryState,
    /// The PIN being typed (cleared once sent).
    pin: String,
    /// A newer version of the app, and where installing it stands.
    update: UpdateState,
    /// The chat details panel is shown next to the open chat.
    info_open: bool,
    /// Photos and videos shown in the details panel ("Show more" adds some).
    info_media_shown: usize,
    /// The "Forward" dialog, while open.
    forward: Option<forward::Forward>,
    /// The text size the smallest window size was set for.
    window_min_for: u32,
    /// The "Export chat" dialog, while open.
    export: Option<export::Export>,
    /// The open "Report a problem" dialog.
    report: Option<report::Report>,
    /// Notices files pasted from Windows Explorer.
    paste_watch: crate::desktop::clipboard::PasteWatch,
    /// The chat last marked read while open, and its last activity then.
    seen_told: Option<(ThreadKey, i64)>,
    /// Scroll the chat list to this chat (opened from the keyboard).
    scroll_list_to: Option<ThreadKey>,
    /// Notifications, the tray, the unread badge, running in the background.
    desktop: desktop::Desktop,
    /// The "New message" dialog, while open.
    new_chat: Option<new_chat::NewChat>,
    /// A chat waiting for the "delete this chat?" answer.
    confirm_delete: Option<ThreadKey>,
    /// A one-to-one chat waiting for the "block them?" confirmation.
    confirm_block: Option<ThreadKey>,
    /// The "Create a poll" dialog, while open.
    poll_draft: Option<poll::PollDraft>,
    /// A group change waiting for a yes.
    group_confirm: Option<group::Confirm>,
    /// The group name being typed in the details panel.
    group_rename: Option<(ThreadKey, String)>,
    /// The sticker tray, loaded when the picker's Stickers tab opens.
    stickers: stickers::Shelf,
    /// Spell check for the message box (its dictionaries load the first time).
    spell: crate::spell::Speller,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        tx: Sender<UiCommand>,
        rx: Receiver<UiEvent>,
        launch: desktop::Launch,
    ) -> Self {
        fonts::install(&cc.egui_ctx);
        theme::install(&cc.egui_ctx);
        let desktop = desktop::Desktop::new(&cc.egui_ctx, launch);
        theme::apply(&cc.egui_ctx, desktop.prefs.theme);
        theme::set_text_size(&cc.egui_ctx, desktop.prefs.text_size);
        // First of all, so nothing goes out that is turned off.
        let _ = tx.send(UiCommand::SetPrivacy(desktop.prefs.privacy()));
        Self {
            desktop,
            ctx: cc.egui_ctx.clone(),
            tx,
            rx,
            state: None,
            backend_gone: false,
            store: Store::default(),
            selected: None,
            views: HashMap::new(),
            search: String::new(),
            login: LoginForm::default(),
            notice: None,
            confirm_logout: false,
            fonts_checked: false,
            media: media::MediaCache::default(),
            voice: voice::Voice::default(),
            viewer: None,
            encryption: EncryptionState::Off,
            history: HistoryState::Unavailable,
            pin: String::new(),
            update: UpdateState::None,
            new_chat: None,
            confirm_delete: None,
            confirm_block: None,
            poll_draft: None,
            group_confirm: None,
            group_rename: None,
            stickers: stickers::Shelf::default(),
            spell: crate::spell::Speller::default(),
            seen_told: None,
            scroll_list_to: None,
            forward: None,
            window_min_for: 100,
            export: None,
            report: None,
            paste_watch: Default::default(),
            info_open: false,
            info_media_shown: 0,
        }
    }

    fn send(&mut self, cmd: UiCommand) {
        if self.tx.send(cmd).is_err() && !self.backend_gone {
            tracing::error!("backend channel closed");
            self.backend_gone = true;
        }
    }

    fn view(&mut self, key: ThreadKey) -> &mut ThreadView {
        self.views.entry(key).or_default()
    }

    fn select_thread(&mut self, key: ThreadKey) {
        if self.selected == Some(key) {
            return;
        }
        self.leave_chat();
        self.selected = Some(key);
        self.info_media_shown = 0;
        let new_since = self
            .store
            .thread(key)
            .filter(|t| t.unread)
            .map(|t| t.read_watermark_ms);
        self.view(key).on_open(new_since);
        self.send(UiCommand::OpenThread { thread: key });
    }

    /// Closes the open chat, marking it read if `mark_seen` has not already
    /// (the user was scrolled up), unless the user was not looking at the window.
    fn leave_chat(&mut self) {
        let seen = !self.desktop.open_unseen && !self.desktop.open_due;
        if let Some(old) = self.close_selection()
            && seen
            && self.store.thread(old).is_some_and(|t| t.unread)
        {
            self.send(UiCommand::MarkRead { thread: old });
        }
    }

    /// Nothing is open any more. A recording ends with its chat: its controls
    /// are gone, and the microphone must not stay on without them.
    fn close_selection(&mut self) -> Option<ThreadKey> {
        self.discard_recording();
        self.desktop.open_unseen = false;
        self.desktop.open_due = false;
        let old = self.selected.take()?;
        self.stop_typing(old);
        Some(old)
    }

    /// Throws away a voice message being recorded, and says so.
    fn discard_recording(&mut self) {
        if self.voice.recording.is_some() {
            self.voice.cancel_recording();
            self.notice = Some(("Voice message discarded.".into(), Instant::now()));
        }
    }

    fn reset_session(&mut self) {
        self.encryption = EncryptionState::Off;
        self.history = HistoryState::Unavailable;
        self.pin.clear();
        self.store.clear();
        self.views.clear();
        self.selected = None;
        self.confirm_logout = false;
        self.new_chat = None;
        self.confirm_delete = None;
        self.confirm_block = None;
        self.poll_draft = None;
        self.group_confirm = None;
        self.group_rename = None;
        self.stickers.clear();
        self.viewer = None;
        self.forward = None;
        self.export = None;
        self.search.clear();
        self.seen_told = None;
        self.scroll_list_to = None;
        self.info_open = false;
        self.desktop.settings_open = false;
        self.voice.reset();
    }

    fn drain_events(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(event) => self.handle_event(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !self.backend_gone {
                        tracing::error!("backend stopped");
                        self.backend_gone = true;
                    }
                    break;
                }
            }
        }
    }

    fn handle_event(&mut self, event: UiEvent) {
        match event {
            UiEvent::State(state) => {
                tracing::debug!(?state, "connection state");
                match &state {
                    ConnState::LoggedOut | ConnState::Failed(_) => {
                        self.reset_session();
                        self.login.stop_waiting();
                        let ctx = self.ctx.clone();
                        self.show_if_hidden(&ctx);
                    }
                    ConnState::Connected => {
                        self.login.clear_secrets();
                        self.media.retry_failed();
                        // A chat opened before connecting (shown from the
                        // cache) loads its newest messages now.
                        if self.state != Some(ConnState::Connected)
                            && let Some(thread) = self.selected
                        {
                            // Opening it marks it read: only while the user
                            // looks, otherwise once they are back.
                            if self.window_focused() {
                                self.send(UiCommand::OpenThread { thread });
                            } else {
                                self.desktop.open_due = true;
                            }
                        }
                    }
                    _ => {}
                }
                self.state = Some(state);
            }
            UiEvent::Me { user_id, name } => {
                if self.desktop.prefs.set_owner(user_id) {
                    self.desktop.save_prefs();
                }
                self.store.me = Some((user_id, name));
            }
            UiEvent::PeopleFound { query, people } => {
                if let Some(dialog) = &mut self.new_chat {
                    dialog.answer(&query, people);
                }
            }
            UiEvent::ChatStarted(key) => self.chat_started(key),
            UiEvent::Drafts(drafts) => self.restore_drafts(drafts),
            UiEvent::Update(update) => self.update = update,
            UiEvent::ThreadsUpserted(threads) => self.store.upsert_threads(threads),
            UiEvent::ThreadRemoved(key) => {
                // Left, deleted (here or elsewhere) or moved to spam: its pin goes too.
                if list_filter::unpin(&mut self.desktop.prefs.pinned, key) {
                    self.desktop.save_prefs();
                }
                if self.selected == Some(key) {
                    self.close_selection();
                }
                self.store.remove_thread(key);
                self.views.remove(&key);
            }
            UiEvent::MessagesUpserted {
                thread,
                mut messages,
            } => {
                self.store.name_messages(thread, &mut messages);
                self.notify_new_messages(thread, &messages);
                if self.selected == Some(thread)
                    && messages.iter().any(|m| !m.outgoing)
                    && !self.window_focused()
                {
                    self.desktop.open_unseen = true;
                }
                self.store.upsert_messages(thread, messages);
            }
            UiEvent::MessageRemoved { thread, id } => self.store.remove_message(thread, &id),
            UiEvent::OlderLoaded { thread, has_more } => self.view(thread).older_loaded(has_more),
            UiEvent::SendResult {
                thread,
                otid,
                result,
            } => {
                if let Err(reason) = &result {
                    tracing::warn!(thread, %reason, "send failed");
                }
                self.store.apply_send_result(thread, &otid, result);
            }
            UiEvent::UploadProgress {
                otid, sent, total, ..
            } => self.store.set_upload_progress(&otid, sent, total),
            UiEvent::ImageLoaded { key, result } => {
                let ctx = self.ctx.clone();
                self.media.insert(&ctx, key, result);
            }
            UiEvent::AudioLoaded { source, result } => {
                if let Err(e) = &result {
                    tracing::debug!(error = %e, "audio not loaded");
                }
                self.voice.loaded(source, result);
            }
            UiEvent::Presence { clear, people } => self.store.set_presence(clear, people),
            UiEvent::Typing {
                thread,
                user_id,
                name,
                typing,
            } => {
                let nickname = self.store.nickname(thread, user_id);
                let name = nickname.map_or(name, str::to_string);
                self.store.set_typing(thread, user_id, name, typing);
            }
            UiEvent::Nicknames { thread, nicknames } => {
                self.store.set_nicknames(thread, nicknames);
            }
            UiEvent::StickerPacks(packs) => self.stickers.packs_loaded(packs),
            UiEvent::StickerPackLoaded { id, stickers } => {
                self.stickers.pack_loaded(id, stickers);
                // Saved links expire: keep the recent ones fresh.
                if self
                    .stickers
                    .refresh_recent(&mut self.desktop.prefs.recent_stickers)
                {
                    self.desktop.save_prefs();
                }
            }
            UiEvent::GroupAdmins { thread, admins } => self.store.set_admins(thread, admins),
            UiEvent::ReadReceipts { thread, receipts } => {
                self.store.set_receipts(thread, receipts);
            }
            UiEvent::Encryption(state) => {
                tracing::debug!(?state, "encrypted chats");
                self.encryption = state;
            }
            UiEvent::History(state) => {
                tracing::debug!(?state, "encrypted chat history");
                if state == HistoryState::Ready && self.history != HistoryState::Ready {
                    for view in self.views.values_mut() {
                        view.older_available();
                    }
                }
                self.history = state;
            }
            UiEvent::Notice(text) => {
                tracing::info!(notice = %text);
                self.notice = Some((text, Instant::now()));
            }
        }
    }

    fn check_fonts(&mut self, ctx: &egui::Context) {
        if self.fonts_checked {
            return;
        }
        self.fonts_checked = true;
        let sample = "Nguyễn Thị Hằng đã gửi một ảnh ơư";
        let ok = ctx.fonts_mut(|f| f.has_glyphs(&FontId::proportional(14.0), sample));
        if !ok {
            tracing::warn!("the UI font lacks some Vietnamese glyphs; set MESSENGER_FONT");
        }
    }

    /// Remembers a text size set with the keyboard (egui's own Ctrl + and
    /// Ctrl -), within the sizes that keep the app usable.
    fn keep_text_size(&mut self, ctx: &egui::Context) {
        let size = theme::text_size(ctx);
        if size != self.desktop.prefs.text_size {
            theme::set_text_size(ctx, size);
            self.desktop.prefs.text_size = size;
            self.desktop.save_prefs();
        }
        // The smallest window grows with the text: it is in egui's points.
        if self.window_min_for != size {
            self.window_min_for = size;
            let screen = ctx
                .input(|i| i.viewport().monitor_size)
                .filter(|s| s.x > 0.0 && s.y > 0.0)
                .map_or(egui::Vec2::INFINITY, |s| s * 0.9);
            let min = egui::Vec2::from(MIN_WINDOW).min(screen);
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min));
        }
    }

    fn startup_ui(&self, ui: &mut egui::Ui, message: &str) {
        let p = theme::palette(ui.ctx());
        egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(p.bg))
            .show(ui, |ui| centered_spinner(ui, message, p.text_weak));
    }
}

/// A spinner with a caption in the middle of the available space.
fn centered_spinner(ui: &mut egui::Ui, message: &str, color: egui::Color32) {
    let rect = ui.available_rect_before_wrap();
    let center = rect.center();
    ui.put(
        egui::Rect::from_center_size(center - egui::vec2(0.0, 16.0), egui::vec2(28.0, 28.0)),
        egui::Spinner::new().size(28.0),
    );
    ui.painter().text(
        center + egui::vec2(0.0, 18.0),
        Align2::CENTER_CENTER,
        message,
        egui::TextStyle::Body.resolve(ui.style()),
        color,
    );
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // A copy started from now on waits for this one to end.
        crate::desktop::instance::stop_answering();
        // Close the command channel: the backend then saves and stops, which
        // `main` waits for.
        self.tx = std::sync::mpsc::channel().0;
        // With Cmd+Q the process ends right after this, without going back to
        // `main`.
        #[cfg(target_os = "macos")]
        crate::backend::wait_for_shutdown(std::time::Duration::from_secs(5));
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();
        self.desktop_tick(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_close_request(&ctx);
        self.quit_shortcut(&ctx);
        self.keep_text_size(&ctx);
        self.check_fonts(&ctx);
        self.media.begin_frame();
        self.voice.begin_frame();
        self.voice_tick();
        let esc_closes_chat = self.esc_closes_chat(&ctx);

        // Repaint when the notice should disappear (no continuous repaint).
        if let Some((_, at)) = &self.notice {
            let age = at.elapsed();
            if age >= NOTICE_TTL {
                self.notice = None;
            } else {
                ctx.request_repaint_after(NOTICE_TTL - age);
            }
        }

        match self.state.clone() {
            None if self.backend_gone => self.login_ui(
                ui,
                Some("The backend stopped. See the log file for details."),
            ),
            None => self.startup_ui(ui, "Starting…"),
            Some(ConnState::LoggedOut) => self.login_ui(ui, None),
            Some(ConnState::Failed(reason)) => self.login_ui(ui, Some(&reason)),
            Some(state) => {
                if !self.store.has_threads()
                    && matches!(state, ConnState::LoadingPage | ConnState::Connecting)
                {
                    self.startup_ui(ui, "Loading your chats…");
                } else {
                    self.main_ui(ui);
                    self.viewer_ui(&ctx);
                    self.settings_dialog(&ctx);
                    self.delete_dialog(&ctx);
                    self.block_dialog(&ctx);
                    self.poll_dialog(&ctx);
                    self.group_dialog(&ctx);
                    self.new_chat_dialog(&ctx);
                    self.forward_dialog(&ctx);
                    self.export_dialog(&ctx);
                    self.report_dialog(&ctx);
                    self.sync_drafts();
                    self.mark_seen(&ctx);
                    if esc_closes_chat {
                        self.close_chat();
                    }
                }
            }
        }
        pictures::sync(&ctx, &mut self.media);
        for key in self.media.take_requests() {
            self.send(UiCommand::LoadImage(key));
        }
        for source in self.voice.take_requests() {
            self.send(UiCommand::LoadAudio(source));
        }
        self.notice_toast(&ctx);
        if let Some(every) = self.voice.wants_repaint() {
            ctx.request_repaint_after(every);
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

impl App {
    /// Playback errors, and a recording that stopped by itself.
    fn voice_tick(&mut self) {
        if let Some(e) = self.voice.take_error() {
            self.notice = Some((e, Instant::now()));
        }
        let thread = self.voice.recording.as_ref().map(|r| r.thread);
        if let (Some(thread), Some(end)) = (thread, self.voice.poll_recording()) {
            self.voice_recorded(thread, end);
        }
    }

    /// Send a finished recording, or say why there is nothing to send.
    fn voice_recorded(&mut self, thread: ThreadKey, end: voice::RecEnd) {
        match end {
            voice::RecEnd::Send(clip) => {
                let otid = crate::model::new_otid();
                self.view(thread).reveal.push(otid.clone());
                tracing::info!(
                    duration_ms = clip.duration_ms,
                    bytes = clip.ogg.len(),
                    "sending a voice message"
                );
                let reply_to = self.view(thread).replying_to.take().map(|r| r.message_id);
                self.send(UiCommand::SendVoice {
                    thread,
                    clip,
                    otid,
                    reply_to,
                });
            }
            voice::RecEnd::Problem(text) => self.notice = Some((text, Instant::now())),
        }
    }

    fn viewer_ui(&mut self, ctx: &egui::Context) {
        let Some(a) = self.viewer.clone() else {
            return;
        };
        // The chat's photos and videos, oldest first, to move through.
        let mut gallery = self
            .selected
            .map(|k| info::shared(self.store.messages(k)).media)
            .unwrap_or_default();
        gallery.reverse();
        let pos = media::gallery_pos(&gallery, &a);
        // Ask for the neighbours now, so moving to them is instant.
        if let Some((i, _)) = pos {
            for n in [i.wrapping_sub(1), i + 1] {
                if let Some(key) = gallery.get(n).and_then(media::full_key) {
                    self.media.get(&key);
                }
            }
        }
        let thumb = media::thumb_key(&a);
        let full = media::full_key(&a);
        // Look the thumbnail up first: it is shown while the full photo loads.
        let thumb_tex = thumb.and_then(|k| self.media.peek(&k).cloned());
        let lookup = full.as_ref().map(|k| self.media.get(k));
        match media::viewer_ui(ctx, &a, lookup, thumb_tex.as_ref(), pos) {
            media::ViewerAction::None => {}
            media::ViewerAction::Step(step) => {
                if let Some((i, _)) = pos
                    && let Some(next) = gallery.get(i.wrapping_add_signed(step as isize))
                {
                    self.viewer = Some(next.clone());
                }
            }
            media::ViewerAction::Close => self.viewer = None,
            media::ViewerAction::Open | media::ViewerAction::Save if a.url.is_none() => {}
            action => {
                let save = matches!(action, media::ViewerAction::Save);
                self.send(UiCommand::OpenMedia {
                    url: a.url.clone().unwrap_or_default(),
                    filename: a.title.clone(),
                    save,
                });
                self.notice = Some((
                    if save { "Saving…" } else { "Opening…" }.to_string(),
                    Instant::now(),
                ));
            }
        }
    }

    fn main_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        // Large text leaves less room: the open chat keeps enough for its
        // message box.
        let list_max = (ui.available_width() - CHAT_MIN_WIDTH).clamp(220.0, 480.0);
        egui::Panel::left("chat_list")
            .resizable(true)
            .default_size(330.0)
            .size_range(list_max.min(250.0)..=list_max)
            .frame(egui::Frame::new().fill(p.sidebar_bg))
            .show(ui, |ui| self.chat_list_ui(ui));

        if let Some(key) = self.selected
            && self.store.thread(key).is_some()
        {
            // Without room for both, the details take the chat's place.
            let covers = ui.available_width() < info::PANEL_WIDTH + CHAT_MIN_WIDTH;
            self.info_panel(ui, key, covers);
            if covers && self.info_open {
                return;
            }
        }

        egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(p.bg))
            .show(ui, |ui| match self.selected {
                Some(key) if self.store.thread(key).is_some() => self.conversation_ui(ui, key),
                _ => {
                    let rect = ui.available_rect_before_wrap();
                    ui.painter().text(
                        rect.center() - egui::vec2(0.0, 12.0),
                        Align2::CENTER_CENTER,
                        "Select a chat to start messaging",
                        FontId::new(17.0, fonts::bold()),
                        p.text,
                    );
                    ui.painter().text(
                        rect.center() + egui::vec2(0.0, 14.0),
                        Align2::CENTER_CENTER,
                        "Your conversations appear on the left.",
                        egui::TextStyle::Body.resolve(ui.style()),
                        p.text_weak,
                    );
                }
            });
    }
}

/// Text in the weak colour.
fn weak(s: impl Into<String>, ctx: &egui::Context) -> RichText {
    RichText::new(s).color(theme::palette(ctx).text_weak)
}
