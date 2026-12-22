//! Settings: the gear in the top-left corner opens a dialog with the account
//! (log out), the connection, notifications, running in the background and
//! updates. A dot on the gear says when something there needs a look.

use std::time::Instant;

use egui::{
    Align, Color32, CornerRadius, FontId, Frame, Id, Margin, RichText, ScrollArea, Sense, Stroke,
    vec2,
};

use super::{App, fonts, theme, widgets};
use crate::desktop::autostart;
use crate::model::{ConnState, UiCommand, UpdateState};

impl App {
    /// What the gear's dot says: its colour and the reason, when something
    /// needs a look (the connection, an update).
    fn settings_attention(&self, p: &theme::Palette) -> Option<(Color32, String)> {
        if self.backend_gone {
            return Some((p.error, "The app stopped working: see Settings".into()));
        }
        match &self.state {
            Some(ConnState::Failed(_)) => return Some((p.error, "Not connected".into())),
            Some(ConnState::Reconnecting { .. }) => {
                return Some((p.warn, "Reconnecting…".into()));
            }
            Some(ConnState::Connecting | ConnState::LoadingPage) => {
                return Some((p.warn, "Connecting…".into()));
            }
            _ => {}
        }
        match &self.update {
            UpdateState::Available { build, .. } => {
                Some((p.accent, format!("Build {build} is available")))
            }
            UpdateState::Ready { .. } => Some((p.ok, "Restart to finish updating".into())),
            UpdateState::Failed(_) => Some((p.error, "The update failed".into())),
            _ => None,
        }
    }

    /// The gear button that opens Settings.
    pub(super) fn settings_button(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let size = 30.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
        if resp.hovered() {
            let hover = ui.visuals().widgets.hovered.weak_bg_fill;
            ui.painter().circle_filled(rect.center(), size / 2.0, hover);
        }
        widgets::gear_icon(ui.painter(), rect.center(), size * 0.6, p.text_weak);
        let attention = self.settings_attention(&p);
        if let Some((color, _)) = &attention {
            let dot = rect.center() + vec2(size * 0.27, -size * 0.27);
            ui.painter().circle_filled(dot, 4.5, p.sidebar_bg);
            ui.painter().circle_filled(dot, 3.5, *color);
        }
        let tip = match &attention {
            Some((_, why)) => format!("Settings ({why})"),
            None => "Settings".to_string(),
        };
        if resp
            .on_hover_text(tip)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.desktop.settings_open = true;
        }
    }

    /// The Settings dialog.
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
        // Room for the title and the buttons: the rest scrolls in a small window.
        let body_height = (ctx.content_rect().height() - 170.0).max(160.0);
        let modal = egui::Modal::new(Id::unique("settings"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(
                    RichText::new("Settings")
                        .font(FontId::new(17.0, fonts::bold()))
                        .color(p.text),
                );
                ui.add_space(12.0);
                ScrollArea::vertical()
                    .max_height(body_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        self.account_section(ui, &p);
                        ui.add_space(14.0);
                        self.appearance_section(ui, &p);
                        ui.add_space(14.0);
                        self.spelling_section(ui, &p);
                        ui.add_space(14.0);
                        self.notifications_section(ui, &p);
                        ui.add_space(14.0);
                        self.privacy_section(ui, &p);
                        ui.add_space(14.0);
                        self.active_section(ui, &p);
                        ui.add_space(14.0);
                        self.background_section(ui, &p);
                        ui.add_space(14.0);
                        self.updates_section(ui, &p);
                        ui.add_space(14.0);
                        self.help_section(ui, &p);
                    });
                ui.add_space(16.0);
                // One button high: it would take all the height the dialog had before,
                // which then never shrinks (after the text size changed, say).
                let row = vec2(ui.available_width(), 32.0);
                ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(Align::Center), |ui| {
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
        if after.theme != before.theme {
            theme::apply(ctx, after.theme);
        }
        if after.text_size != before.text_size {
            theme::set_text_size(ctx, after.text_size);
        }
        if after.privacy() != before.privacy() {
            // Said while it still can be: nobody keeps seeing "typing…".
            if !after.send_typing
                && let Some(open) = self.selected
            {
                self.stop_typing(open);
            }
            self.send(UiCommand::SetPrivacy(after.privacy()));
        }
        if after.notifications != before.notifications {
            self.set_notifications(after.notifications);
        } else if self.desktop.prefs != before {
            self.desktop.save_prefs();
        }
        if close {
            self.desktop.settings_open = false;
            self.confirm_logout = false;
        }
        if self.desktop.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Who is logged in, the connection, and logging out.
    fn account_section(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        section(ui, "Account", p.text);
        let (color, label) = self.connection_label(p);
        ui.horizontal(|ui| {
            if let Some((_, name)) = &self.store.me {
                ui.label(RichText::new(name).color(p.text));
                ui.add_space(6.0);
            }
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, color);
            ui.add(egui::Label::new(RichText::new(label).color(p.text_weak)).wrap());
        });
        if matches!(self.state, Some(ConnState::Reconnecting { .. }))
            && ui.button("Retry now").clicked()
        {
            self.send(UiCommand::Retry);
        }
        ui.add_space(4.0);
        if self.confirm_logout {
            ui.label(RichText::new("Log out and forget this session?").color(p.text));
            ui.horizontal(|ui| {
                let yes =
                    egui::Button::new(RichText::new("Log out").color(p.on_accent)).fill(p.error);
                if ui.add(yes).clicked() {
                    self.confirm_logout = false;
                    self.desktop.settings_open = false;
                    self.send(UiCommand::Logout);
                    self.reset_session();
                }
                if ui.button("Cancel").clicked() {
                    self.confirm_logout = false;
                }
            });
        } else if ui.button("Log out").clicked() {
            self.confirm_logout = true;
        }
    }

    /// The connection's colour and words, as the status bar used to show them.
    pub(super) fn connection_label(&self, p: &theme::Palette) -> (Color32, String) {
        if self.backend_gone {
            return (p.error, "The app stopped working: see the log file".into());
        }
        match &self.state {
            Some(ConnState::Connected) => (p.ok, "Connected".into()),
            Some(ConnState::LoadingPage) => (p.warn, "Loading…".into()),
            Some(ConnState::Connecting) => (p.warn, "Connecting…".into()),
            Some(ConnState::Reconnecting { attempt, error }) => {
                (p.warn, format!("Reconnecting (attempt {attempt}): {error}"))
            }
            Some(ConnState::LoggedOut) | None => (p.text_weak, "Logged out".into()),
            Some(ConnState::Failed(reason)) => (p.error, reason.clone()),
        }
    }

    fn appearance_section(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        use crate::desktop::prefs::ThemeChoice;
        section(ui, "Appearance", p.text);
        let choice = &mut self.desktop.prefs.theme;
        ui.horizontal(|ui| {
            ui.selectable_value(choice, ThemeChoice::System, "Follow system");
            ui.selectable_value(choice, ThemeChoice::Light, "Light");
            ui.selectable_value(choice, ThemeChoice::Dark, "Dark");
        });
        ui.add_space(4.0);
        let size = &mut self.desktop.prefs.text_size;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Text size").color(p.text));
            for percent in theme::TEXT_SIZES {
                ui.selectable_value(size, percent, format!("{percent}%"));
            }
        });
        let keys = if cfg!(target_os = "macos") {
            "Cmd + and Cmd - change it too, Cmd 0 puts it back."
        } else {
            "Ctrl + and Ctrl - change it too, Ctrl 0 puts it back."
        };
        hint(ui, keys, p.text_weak);
    }

    fn spelling_section(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let prefs = &mut self.desktop.prefs;
        section(ui, "Spelling", p.text);
        ui.checkbox(
            &mut prefs.spell_check,
            "Underline misspelled words in the message box",
        );
        ui.add_enabled_ui(prefs.spell_check, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.checkbox(&mut prefs.spell_english, "English");
                ui.checkbox(&mut prefs.spell_vietnamese, "Vietnamese");
            });
        });
        let words = prefs.dictionary.len();
        hint(
            ui,
            "Right-click an underlined word for suggestions.",
            p.text_weak,
        );
        if words > 0 {
            ui.horizontal(|ui| {
                hint(
                    ui,
                    &format!(
                        "{words} word{} in your dictionary.",
                        if words == 1 { "" } else { "s" }
                    ),
                    p.text_weak,
                );
                if ui.small_button("Clear").clicked() {
                    prefs.dictionary.clear();
                }
            });
        }
    }

    fn notifications_section(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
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
    }

    fn privacy_section(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let prefs = &mut self.desktop.prefs;
        section(ui, "Privacy", p.text);
        ui.checkbox(
            &mut prefs.send_seen,
            "Tell people when I've seen their messages",
        );
        ui.checkbox(&mut prefs.send_typing, "Show people when I'm typing");
        if !prefs.send_seen {
            hint(
                ui,
                "Chats you read here stay unread on your phone and on messenger.com.",
                p.text_weak,
            );
        }
    }

    fn active_section(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        section(ui, "Active status", p.text);
        ui.checkbox(
            &mut self.desktop.prefs.show_active,
            "Show when people are active",
        );
        hint(
            ui,
            "Who can see that you're active is set in Messenger's own settings.",
            p.text_weak,
        );
    }

    fn background_section(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let can_background = self.desktop.can_run_in_background();
        let prefs = &mut self.desktop.prefs;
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
    }

    fn help_section(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        section(ui, "Help", p.text);
        if ui
            .button("Report a problem…")
            .on_hover_text("See recent errors and app details, to copy or save.")
            .clicked()
        {
            self.desktop.settings_open = false;
            self.open_report(ui.ctx());
        }
    }

    /// Which build runs; checking for, downloading and installing a newer one.
    fn updates_section(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        section(ui, "Updates", p.text);
        let build = match crate::update::current_build() {
            0 => "This is a local build".to_string(),
            n => format!("This is build {n}"),
        };
        ui.label(RichText::new(build).color(p.text_weak))
            .on_hover_text(concat!("Messenger native ", env!("CARGO_PKG_VERSION")));
        if !crate::update::enabled() {
            hint(
                ui,
                "Updates are turned off (MESSENGER_NO_UPDATES).",
                p.text_weak,
            );
            return;
        }
        match self.update.clone() {
            state @ (UpdateState::None | UpdateState::UpToDate | UpdateState::CheckFailed(_)) => {
                ui.horizontal(|ui| {
                    if ui
                        .button("Check for updates")
                        .on_hover_text("Look for a newer build of the app now.")
                        .clicked()
                    {
                        self.update = UpdateState::Checking;
                        self.send(UiCommand::CheckForUpdates);
                    } else if state == UpdateState::UpToDate {
                        ui.label(RichText::new("Up to date").color(p.ok));
                    }
                });
                if let UpdateState::CheckFailed(reason) = state {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Could not check: {reason}")).color(p.error),
                        )
                        .wrap(),
                    );
                }
            }
            UpdateState::Checking => {
                ui.label(RichText::new("Checking for updates…").color(p.text_weak));
            }
            UpdateState::Available { build, notes } => {
                let button = egui::Button::new(
                    RichText::new(format!("Update to build {build}")).color(p.on_accent),
                )
                .fill(p.accent);
                if ui.add(button).clicked() {
                    self.update = UpdateState::Downloading { done: 0, total: 0 };
                    self.send(UiCommand::InstallUpdate);
                }
                if !notes.is_empty() {
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(p.field_bg)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(8))
                        .stroke(Stroke::NONE)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(notes).small().color(p.text)).wrap(),
                            );
                        });
                }
            }
            UpdateState::Downloading { done, total } => {
                let text = match (done * 100).checked_div(total) {
                    Some(percent) => format!("Downloading update… {percent}%"),
                    None => "Downloading update…".to_string(),
                };
                ui.label(RichText::new(text).color(p.text_weak));
            }
            UpdateState::Ready { build } => {
                let button =
                    egui::Button::new(RichText::new("Restart to update").color(p.on_accent))
                        .fill(p.ok);
                if ui
                    .add(button)
                    .on_hover_text(format!("Build {build} is installed: restart to use it."))
                    .clicked()
                {
                    crate::update::restart_on_exit();
                    self.quit(ui.ctx());
                }
            }
            UpdateState::Failed(reason) => {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Update failed: {reason}")).color(p.error),
                    )
                    .wrap(),
                );
                if ui.button("Retry").clicked() {
                    self.send(UiCommand::InstallUpdate);
                    self.update = UpdateState::Downloading { done: 0, total: 0 };
                }
            }
        }
    }

    /// The latest notice ("Copied.", a failed send…), floating at the bottom of
    /// the window until it times out.
    pub(super) fn notice_toast(&self, ctx: &egui::Context) {
        let Some((text, _)) = &self.notice else {
            return;
        };
        let p = theme::palette(ctx);
        egui::Area::new(Id::unique("notice_toast"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -88.0))
            .interactable(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.bar_bg)
                    .stroke(Stroke::new(1.0, p.separator))
                    .corner_radius(CornerRadius::same(18))
                    .inner_margin(Margin::symmetric(16, 9))
                    .shadow(ui.visuals().popup_shadow)
                    .show(ui, |ui| {
                        ui.set_max_width(460.0);
                        ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
                    });
            });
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
