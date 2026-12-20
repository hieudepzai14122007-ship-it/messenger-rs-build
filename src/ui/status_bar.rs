//! Bottom status bar: connection state, latest notice, log out.

use egui::{Align, Frame, Layout, Margin, RichText, Sense, Stroke, vec2};

use super::{App, theme};
use crate::model::{ConnState, UiCommand, UpdateState};

impl App {
    pub(super) fn status_bar_ui(&mut self, ui: &mut egui::Ui, state: &ConnState) {
        let p = theme::palette(ui.ctx());
        egui::Panel::bottom("status_bar")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.bar_bg)
                    .inner_margin(Margin::symmetric(12, 4))
                    .stroke(Stroke::new(1.0, p.separator)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(26.0);
                    let (color, label) = if self.backend_gone {
                        (p.error, "Backend stopped: see the log file".to_string())
                    } else {
                        match state {
                            ConnState::Connected => (p.ok, "Connected".to_string()),
                            ConnState::LoadingPage => (p.warn, "Loading…".to_string()),
                            ConnState::Connecting => (p.warn, "Connecting…".to_string()),
                            ConnState::Reconnecting { attempt, error } => {
                                (p.warn, format!("Reconnecting (attempt {attempt}): {error}"))
                            }
                            ConnState::LoggedOut => (p.text_weak, "Logged out".to_string()),
                            ConnState::Failed(reason) => (p.error, reason.clone()),
                        }
                    };
                    let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, color);
                    let reconnecting = matches!(state, ConnState::Reconnecting { .. });
                    let text_color = if reconnecting { p.warn } else { p.text_weak };
                    ui.add(
                        egui::Label::new(RichText::new(label).color(text_color).small()).truncate(),
                    );
                    if reconnecting && ui.small_button("Retry now").clicked() {
                        self.send(UiCommand::Retry);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !self.confirm_logout
                            && ui
                                .small_button("Settings")
                                .on_hover_text("Notifications, running in the background")
                                .clicked()
                        {
                            self.desktop.settings_open = true;
                        }
                        self.logout_controls(ui);
                        self.update_controls(ui);
                        if let Some((notice, _)) = &self.notice {
                            ui.separator();
                            ui.add(
                                egui::Label::new(RichText::new(notice).color(p.text).small())
                                    .truncate(),
                            );
                        }
                    });
                });
            });
    }

    /// "Check for updates"; "Update to build N" when GitHub has a newer build,
    /// its download progress, then "Restart to update".
    fn update_controls(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        match self.update.clone() {
            state @ (UpdateState::None | UpdateState::UpToDate | UpdateState::CheckFailed(_)) => {
                if !crate::update::enabled() {
                    return;
                }
                ui.separator();
                if ui
                    .small_button("Check for updates")
                    .on_hover_text("Look for a newer build of the app now.")
                    .clicked()
                {
                    self.update = UpdateState::Checking;
                    self.send(UiCommand::CheckForUpdates);
                } else if state == UpdateState::UpToDate {
                    ui.label(RichText::new("Up to date").color(p.ok).small());
                } else if let UpdateState::CheckFailed(reason) = state {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Could not check: {reason}"))
                                .color(p.error)
                                .small(),
                        )
                        .truncate(),
                    );
                }
            }
            UpdateState::Checking => {
                ui.separator();
                ui.label(
                    RichText::new("Checking for updates…")
                        .color(p.text_weak)
                        .small(),
                );
            }
            UpdateState::Available { build, notes } => {
                ui.separator();
                let button = egui::Button::new(
                    RichText::new(format!("Update to build {build}"))
                        .color(p.on_accent)
                        .small(),
                )
                .fill(p.accent);
                let tip = if notes.is_empty() {
                    "A newer version of the app is available.".to_string()
                } else {
                    format!("A newer version of the app is available.\n\n{notes}")
                };
                if ui.add(button).on_hover_text(tip).clicked() {
                    self.update = UpdateState::Downloading { done: 0, total: 0 };
                    self.send(UiCommand::InstallUpdate);
                }
            }
            UpdateState::Downloading { done, total } => {
                ui.separator();
                let text = match (done * 100).checked_div(total) {
                    Some(percent) => format!("Downloading update… {percent}%"),
                    None => "Downloading update…".to_string(),
                };
                ui.label(RichText::new(text).color(p.text_weak).small());
            }
            UpdateState::Ready { build } => {
                ui.separator();
                let button = egui::Button::new(
                    RichText::new("Restart to update")
                        .color(p.on_accent)
                        .small(),
                )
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
                ui.separator();
                if ui.small_button("Retry").clicked() {
                    self.send(UiCommand::InstallUpdate);
                    self.update = UpdateState::Downloading { done: 0, total: 0 };
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Update failed: {reason}"))
                            .color(p.error)
                            .small(),
                    )
                    .truncate(),
                );
            }
        }
    }

    fn logout_controls(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        if self.confirm_logout {
            if ui.small_button("Cancel").clicked() {
                self.confirm_logout = false;
            }
            let yes = egui::Button::new(RichText::new("Log out").color(p.on_accent).small())
                .fill(p.error);
            if ui.add(yes).clicked() {
                self.confirm_logout = false;
                self.send(UiCommand::Logout);
                self.reset_session();
            }
            ui.label(
                RichText::new("Log out and forget this session?")
                    .color(p.text)
                    .small(),
            );
        } else {
            if ui.small_button("Log out").clicked() {
                self.confirm_logout = true;
            }
            if let Some((_, name)) = &self.store.me {
                ui.label(RichText::new(name).color(p.text_weak).small());
            }
            // Which version runs, to see that an update took.
            let build = match crate::update::current_build() {
                0 => "local build".to_string(),
                n => format!("build {n}"),
            };
            ui.label(RichText::new(build).color(p.text_weak).small())
                .on_hover_text(concat!("Messenger native ", env!("CARGO_PKG_VERSION")));
        }
    }
}
