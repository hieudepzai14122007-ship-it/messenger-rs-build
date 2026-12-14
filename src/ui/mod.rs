//! egui user interface. Talks to the backend only through `UiCommand` / `UiEvent`.

mod chat_list;
mod conversation;
mod fonts;
mod login;
mod media;
mod status_bar;
mod store;
mod text;
mod theme;
mod widgets;

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use egui::{Align2, FontId, RichText};

use crate::model::{AttachmentSummary, ConnState, ThreadKey, UiCommand, UiEvent};
use conversation::ThreadView;
use login::LoginForm;
use store::Store;

/// How long a `Notice` stays in the status bar.
const NOTICE_TTL: Duration = Duration::from_secs(6);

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
    /// Photo shown in the full-window viewer.
    viewer: Option<AttachmentSummary>,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        tx: Sender<UiCommand>,
        rx: Receiver<UiEvent>,
    ) -> Self {
        fonts::install(&cc.egui_ctx);
        theme::install(&cc.egui_ctx);
        Self {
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
            viewer: None,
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
        self.selected = Some(key);
        self.view(key).on_open();
        self.send(UiCommand::OpenThread { thread: key });
    }

    fn reset_session(&mut self) {
        self.store.clear();
        self.views.clear();
        self.selected = None;
        self.confirm_logout = false;
        self.viewer = None;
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
                        self.login.busy = false;
                    }
                    ConnState::Connected => self.login.clear_secrets(),
                    _ => {}
                }
                self.state = Some(state);
            }
            UiEvent::Me { user_id, name } => self.store.me = Some((user_id, name)),
            UiEvent::ThreadsUpserted(threads) => self.store.upsert_threads(threads),
            UiEvent::ThreadRemoved(key) => {
                self.store.remove_thread(key);
                self.views.remove(&key);
                if self.selected == Some(key) {
                    self.selected = None;
                }
            }
            UiEvent::MessagesUpserted { thread, messages } => {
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
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.check_fonts(&ctx);
        self.media.begin_frame();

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
                self.status_bar_ui(ui, &state);
                if !self.store.has_threads()
                    && matches!(state, ConnState::LoadingPage | ConnState::Connecting)
                {
                    self.startup_ui(ui, "Loading your chats…");
                } else {
                    self.main_ui(ui);
                    self.viewer_ui(&ctx);
                }
            }
        }
        for key in self.media.take_requests() {
            self.send(UiCommand::LoadImage(key));
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

impl App {
    fn viewer_ui(&mut self, ctx: &egui::Context) {
        let Some(a) = self.viewer.clone() else {
            return;
        };
        let thumb = media::thumb_key(&a);
        let full = media::full_key(&a);
        // Look the thumbnail up first: it is shown while the full photo loads.
        let thumb_tex = thumb.and_then(|k| self.media.peek(&k).cloned());
        let lookup = full.as_ref().map(|k| self.media.get(k));
        match media::viewer_ui(ctx, &a, lookup, thumb_tex.as_ref()) {
            media::ViewerAction::None => {}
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
        egui::Panel::left("chat_list")
            .resizable(true)
            .default_size(330.0)
            .size_range(250.0..=480.0)
            .frame(egui::Frame::new().fill(p.sidebar_bg))
            .show(ui, |ui| self.chat_list_ui(ui));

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
