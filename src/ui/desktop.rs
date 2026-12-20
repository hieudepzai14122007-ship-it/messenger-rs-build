//! The UI's side of the desktop integration (`crate::desktop`): notifications
//! for new messages, the unread count in the title, Dock badge and tray,
//! closing to the tray, and the Settings dialog that turns these on and off.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{Align, Color32, CornerRadius, FontId, Frame, Id, Margin, RichText, vec2};

use super::{App, fonts, text, theme};
use crate::desktop::notify::{self, Filter, Situation};
use crate::desktop::prefs::Prefs;
use crate::desktop::tray::Tray;
use crate::desktop::{self, DesktopEvent, Events, autostart, badge, instance};
use crate::model::{ChatMessage, ConnState, ThreadKey};

/// Started with the computer while the panel's tray isn't up yet: how long to
/// stay hidden waiting for it before showing the window after all.
const TRAY_WAIT: Duration = Duration::from_secs(20);

/// The window title; "(3) " goes in front with unread chats.
pub const TITLE: &str = "Messenger (native)";

/// How the app was started.
pub struct Launch {
    /// `--background`: start hidden in the tray (autostart).
    pub background: bool,
    /// The single-instance guard, when this copy holds it.
    pub instance: Option<instance::Primary>,
}

pub(super) struct Desktop {
    pub prefs: Prefs,
    events: Events,
    rx: Receiver<DesktopEvent>,
    filter: Filter,
    tray: Option<Tray>,
    /// Kept so the next copy can start once this one is gone.
    _instance: Option<instance::Primary>,
    start_hidden: bool,
    started: bool,
    /// Hidden at start while no tray shows the icon yet: show the window if
    /// none comes by then.
    tray_deadline: Option<Instant>,
    /// The window is hidden in the tray (or minimized, where it can't hide).
    hidden: bool,
    /// When it was hidden.
    hidden_at: Option<Instant>,
    /// Whether the window had the focus at the last tick (`None` before the first).
    was_focused: Option<bool>,
    /// Closing for real: don't hide.
    quitting: bool,
    /// The unread count last shown, to change the title only when it changes.
    shown_unread: Option<usize>,
    pub settings_open: bool,
}

impl Desktop {
    pub fn new(ctx: &egui::Context, launch: Launch) -> Self {
        let (events, rx) = Events::new(ctx.clone());
        let mut prefs = Prefs::load();
        // The system's autostart entry is the truth (it may have been removed
        // by hand, or by the uninstaller).
        prefs.start_on_login = autostart::is_enabled();
        badge::init();
        notify::init();
        let tray = Tray::start(events.clone(), prefs.notifications);
        let mut instance = launch.instance;
        if let Some(i) = instance.as_mut() {
            i.serve(events.clone());
        }
        Self {
            prefs,
            events,
            rx,
            filter: Filter::new(text::now_ms()),
            tray,
            _instance: instance,
            start_hidden: launch.background,
            started: false,
            tray_deadline: None,
            hidden: false,
            hidden_at: None,
            was_focused: None,
            quitting: false,
            shown_unread: None,
            settings_open: false,
        }
    }

    fn save_prefs(&self) {
        if let Err(e) = self.prefs.save() {
            tracing::warn!(error = %e, "could not save the settings");
        }
    }

    /// Closing the window can keep the app running: a tray shows the icon that
    /// brings it back (or, on Wayland, the window is only minimized).
    pub fn can_run_in_background(&self) -> bool {
        self.tray.as_ref().is_some_and(Tray::is_online)
    }
}

impl App {
    /// Runs every frame, also while the window is hidden (from `logic`).
    pub(super) fn desktop_tick(&mut self, ctx: &egui::Context) {
        if !self.desktop.started {
            self.desktop.started = true;
            // Logged out: the login screen must be seen, tray or not.
            let logged_out = matches!(
                self.state,
                Some(ConnState::LoggedOut | ConnState::Failed(_))
            );
            if self.desktop.start_hidden && self.desktop.tray.is_some() && !logged_out {
                tracing::info!("starting in the background");
                self.hide_window(ctx);
                if !self.desktop.can_run_in_background() {
                    self.desktop.tray_deadline = Some(Instant::now() + TRAY_WAIT);
                    // A hidden window runs `logic` only when woken from
                    // another thread: a delayed repaint asked for here would
                    // not come.
                    let events = self.desktop.events.clone();
                    let _ = std::thread::Builder::new()
                        .name("tray-wait".into())
                        .spawn(move || {
                            std::thread::sleep(TRAY_WAIT + Duration::from_millis(100));
                            events.wake();
                        });
                }
            }
        }
        if let Some(deadline) = self.desktop.tray_deadline {
            if self.desktop.can_run_in_background() || !self.desktop.hidden {
                self.desktop.tray_deadline = None;
            } else if Instant::now() >= deadline {
                tracing::info!("no tray came up: showing the window");
                self.desktop.tray_deadline = None;
                self.show_window(ctx);
            }
        }
        // Where hiding only minimizes (Wayland), the user brings the window back
        // from the taskbar or dock, not through us: it is shown once it gets
        // the focus. Only a change counts, and not right after hiding, while
        // the window may still be getting or losing the focus it had.
        let focused = ctx.input(|i| i.viewport().focused == Some(true));
        let settled = self
            .desktop
            .hidden_at
            .is_some_and(|at| at.elapsed() > Duration::from_secs(1));
        if focused
            && self.desktop.was_focused == Some(false)
            && self.desktop.hidden
            && settled
            && !desktop::can_hide_window()
        {
            self.desktop.hidden = false;
        }
        self.desktop.was_focused = Some(focused);
        while let Ok(event) = self.desktop.rx.try_recv() {
            match event {
                DesktopEvent::Show => self.show_window(ctx),
                DesktopEvent::OpenThread(thread) => {
                    self.show_window(ctx);
                    if self.store.thread(thread).is_some() {
                        self.select_thread(thread);
                    }
                }
                DesktopEvent::ToggleNotifications => {
                    self.set_notifications(!self.desktop.prefs.notifications);
                }
                DesktopEvent::Quit => self.quit(ctx),
            }
        }
        let unread = self.unread_unmuted();
        if self.desktop.shown_unread != Some(unread) {
            self.desktop.shown_unread = Some(unread);
            let title = match unread {
                0 => TITLE.to_string(),
                n => format!("({n}) {TITLE}"),
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
            badge::set_count(unread);
            if let Some(tray) = self.desktop.tray.as_mut() {
                tray.set_unread(unread);
            }
        }
    }

    /// Unread chats that are not muted. The chat open in the shown window
    /// counts as read, as in the chat list.
    fn unread_unmuted(&self) -> usize {
        let now = text::now_ms();
        let reading = self.selected.filter(|_| !self.desktop.hidden);
        self.store
            .threads()
            .filter(|t| t.unread && !t.is_muted(now) && Some(t.key) != reading)
            .count()
    }

    /// The window asked to close (✕, Alt+F4, ⌘W): hide it in the tray instead
    /// when running in the background. Called from `ui`, where the request is seen.
    pub(super) fn handle_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.desktop.quitting {
            return;
        }
        let logged_in = matches!(
            self.state,
            Some(
                ConnState::LoadingPage
                    | ConnState::Connecting
                    | ConnState::Connected
                    | ConnState::Reconnecting { .. }
            )
        );
        if self.desktop.prefs.run_in_background
            && self.desktop.can_run_in_background()
            && logged_in
            && !self.backend_gone
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_window(ctx);
            if !self.desktop.prefs.told_about_tray {
                self.desktop.prefs.told_about_tray = true;
                self.desktop.save_prefs();
                notify::show(
                    notify::Alert {
                        thread: 0,
                        title: "Still running in the background".into(),
                        body: "You'll get notified of new messages. To quit, use Quit in the \
                               tray icon's menu. You can change this in Settings."
                            .into(),
                    },
                    &self.desktop.events,
                );
            }
        }
    }

    /// Ctrl+Q quits (macOS has ⌘Q in its app menu).
    pub(super) fn quit_shortcut(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_os = "macos"))]
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Q)) {
            self.quit(ctx);
        }
        #[cfg(target_os = "macos")]
        let _ = ctx;
    }

    /// Close for real, even when closing normally hides the window.
    pub(super) fn quit(&mut self, ctx: &egui::Context) {
        self.desktop.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        if let Some(thread) = self.selected {
            self.stop_typing(thread);
        }
        // The recording is only watched while the window shows: never keep the
        // microphone on behind the user's back.
        if self.voice.recording.is_some() {
            self.voice.cancel_recording();
            self.notice = Some(("Voice message discarded.".into(), Instant::now()));
        }
        self.desktop.hidden = true;
        self.desktop.hidden_at = Some(Instant::now());
        if desktop::can_hide_window() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    }

    pub(super) fn show_window(&mut self, ctx: &egui::Context) {
        self.desktop.hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// The session ended while the window was hidden: show the login screen.
    pub(super) fn show_if_hidden(&mut self, ctx: &egui::Context) {
        self.desktop.start_hidden = false;
        if self.desktop.hidden {
            self.show_window(ctx);
        }
    }

    fn set_notifications(&mut self, on: bool) {
        self.desktop.prefs.notifications = on;
        self.desktop.save_prefs();
        if let Some(tray) = self.desktop.tray.as_mut() {
            tray.set_notifications(on);
        }
    }

    /// The user sees the window and it has the keyboard.
    fn window_focused(&self) -> bool {
        !self.desktop.hidden
            && self.ctx.input(|i| {
                let v = i.viewport();
                v.focused.unwrap_or(false) && v.minimized != Some(true)
            })
    }

    /// New messages from the backend, before they are stored: notify of the
    /// ones that are news.
    pub(super) fn notify_new_messages(&mut self, thread: ThreadKey, messages: &[ChatMessage]) {
        let focused = self.window_focused();
        let situation = Situation {
            enabled: self.desktop.prefs.notifications,
            preview: self.desktop.prefs.notification_preview,
            looking: focused && self.selected == Some(thread),
            now_ms: text::now_ms(),
        };
        let store = &self.store;
        let alert = self.desktop.filter.check(
            store.thread(thread),
            messages,
            // A placeholder for an encrypted message not decrypted yet doesn't
            // count: its decrypted version (same id) is the news.
            |id| {
                store
                    .message(thread, id)
                    .is_some_and(|m| m.text != crate::backend::UNDECRYPTABLE_TEXT)
            },
            situation,
        );
        if let Some(alert) = alert {
            notify::show(alert, &self.desktop.events);
            if !focused && !self.desktop.hidden {
                // Flash the taskbar button / bounce the Dock icon once.
                self.ctx
                    .send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                        egui::UserAttentionType::Informational,
                    ));
            }
        }
    }

    /// The Settings dialog (from the status bar).
    pub(super) fn settings_dialog(&mut self, ctx: &egui::Context) {
        if !self.desktop.settings_open {
            return;
        }
        let p = theme::palette(ctx);
        let before = self.desktop.prefs.clone();
        let mut close = false;
        let frame = Frame::popup(&ctx.global_style())
            .inner_margin(Margin::same(20))
            .corner_radius(CornerRadius::same(12));
        let can_background = self.desktop.can_run_in_background();
        let modal = egui::Modal::new(Id::unique("settings"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.label(
                    RichText::new("Settings")
                        .font(FontId::new(17.0, fonts::bold()))
                        .color(p.text),
                );
                ui.add_space(12.0);
                let prefs = &mut self.desktop.prefs;

                section(ui, "Notifications", p.text);
                ui.checkbox(
                    &mut prefs.notifications,
                    "Show a notification when a new message arrives",
                );
                ui.add_enabled_ui(prefs.notifications, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        ui.checkbox(
                            &mut prefs.notification_preview,
                            "Show who wrote and what they said",
                        );
                    });
                });
                hint(
                    ui,
                    "Muted chats and the chat you're reading never notify.",
                    p.text_weak,
                );
                ui.add_space(12.0);

                section(ui, "Background", p.text);
                ui.add_enabled_ui(can_background, |ui| {
                    ui.checkbox(
                        &mut prefs.run_in_background,
                        "Keep running in the tray when the window is closed",
                    )
                    .on_disabled_hover_text(
                        "No tray (notification area) shows the app's icon on this desktop.",
                    );
                });
                if !can_background {
                    hint(
                        ui,
                        "No tray on this desktop: closing the window quits.",
                        p.text_weak,
                    );
                }
                ui.checkbox(
                    &mut prefs.start_on_login,
                    "Start when I log in to this computer",
                );
                hint(
                    ui,
                    if can_background {
                        "It starts hidden in the tray."
                    } else {
                        "It opens its window."
                    },
                    p.text_weak,
                );
                ui.add_space(16.0);

                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let done = egui::Button::new(
                        RichText::new("Done")
                            .font(FontId::new(14.0, fonts::bold()))
                            .color(Color32::WHITE),
                    )
                    .fill(p.accent)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(vec2(84.0, 32.0));
                    if ui.add(done).clicked() {
                        close = true;
                    }
                    let quit = egui::Button::new("Quit Messenger")
                        .corner_radius(CornerRadius::same(8))
                        .min_size(vec2(84.0, 32.0));
                    if ui.add(quit).clicked() {
                        close = true;
                        self.desktop.quitting = true;
                    }
                });
            });
        if modal.should_close() {
            close = true;
        }

        let after = self.desktop.prefs.clone();
        if after.start_on_login != before.start_on_login {
            if let Err(e) = autostart::set_enabled(after.start_on_login) {
                self.notice = Some((
                    format!("Could not change starting with the computer: {e}"),
                    Instant::now(),
                ));
            }
            self.desktop.prefs.start_on_login = autostart::is_enabled();
        }
        if after.notifications != before.notifications {
            self.set_notifications(after.notifications);
        } else if self.desktop.prefs != before {
            self.desktop.save_prefs();
        }
        if close {
            self.desktop.settings_open = false;
        }
        if self.desktop.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn section(ui: &mut egui::Ui, title: &str, color: Color32) {
    ui.label(
        RichText::new(title)
            .font(FontId::new(14.0, fonts::bold()))
            .color(color),
    );
    ui.add_space(4.0);
}

fn hint(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).small().color(color));
}
