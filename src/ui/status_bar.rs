//! Bottom status bar: connection state, latest notice, log out.

use egui::{Align, Frame, Layout, Margin, RichText, Sense, Stroke, vec2};

use super::{App, theme};
use crate::model::{ConnState, UiCommand};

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
                        self.logout_controls(ui);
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
        }
    }
}
