//! "Report a problem" (Settings → Help): shows what would be sent, to copy or
//! to save. The app sends nothing itself.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, CornerRadius, FontId, Frame, Id, Layout, Margin, RichText, ScrollArea,
    TextEdit, vec2,
};

use super::{App, fonts, theme};
use crate::model::{EncryptionState, HistoryState};
use crate::report::{self, Scrubber};

/// How long the button says "Copied".
const COPIED_FOR: Duration = Duration::from_secs(2);

pub(super) struct Report {
    text: String,
    copied: Option<Instant>,
}

impl App {
    pub(super) fn open_report(&mut self, ctx: &egui::Context) {
        self.report = Some(Report {
            text: self.report_text(ctx),
            copied: None,
        });
    }

    fn report_text(&self, ctx: &egui::Context) -> String {
        // Everyone the app knows by name.
        let threads = self
            .store
            .threads()
            .flat_map(|t| [Some(&t.name), t.real_name.as_ref()]);
        let scrubber = Scrubber::new(
            threads
                .flatten()
                .chain(self.store.people_names())
                .map(String::as_str),
        );
        let connection = self.connection_label(&theme::palette(ctx)).1;
        let encryption = match &self.encryption {
            EncryptionState::Off => "off".to_string(),
            EncryptionState::Starting => "connecting".to_string(),
            EncryptionState::Ready => "connected".to_string(),
            EncryptionState::Failed(e) => format!("failed: {}", scrubber.scrub(e)),
        };
        let history = match &self.history {
            HistoryState::Unavailable => "no backup".to_string(),
            HistoryState::AskPin | HistoryState::WrongPin { .. } => "waiting for the PIN".into(),
            HistoryState::Restoring => "restoring".to_string(),
            HistoryState::Ready => "ready".to_string(),
            HistoryState::Failed(e) => format!("failed: {}", scrubber.scrub(e)),
        };
        let chats = self.store.threads().count();
        let encrypted = self.store.threads().filter(|t| t.encrypted).count();
        let prefs = &self.desktop.prefs;
        let on = |b: bool| if b { "on" } else { "off" };
        let build = match crate::update::current_build() {
            0 => "local build".to_string(),
            n => format!("build {n}"),
        };

        let mut out = String::from("Messenger (native) problem report\n\n");
        let mut line = |name: &str, value: &str| {
            let _ = writeln!(out, "{name}: {value}");
        };
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M UTC");
        line("Made", &now.to_string());
        line(
            "Version",
            &format!("{}, {build}", env!("CARGO_PKG_VERSION")),
        );
        line("System", &report::system());
        line("Connection", &scrubber.scrub(&connection));
        line("Encrypted chats", &encryption);
        line("Encrypted chat backup", &history);
        line("Chats", &format!("{chats} ({encrypted} encrypted)"));
        let window = ctx.content_rect().size().round();
        line(
            "Window",
            &format!(
                "{} x {}, scale {:.2}, text size {}%",
                window.x,
                window.y,
                ctx.pixels_per_point(),
                prefs.text_size
            ),
        );
        line(
            "Settings",
            &format!(
                "notifications {}, tray {}, spell check {}, seen {}, typing {}, active {}",
                on(prefs.notifications),
                on(prefs.run_in_background),
                on(prefs.spell_check),
                on(prefs.send_seen),
                on(prefs.send_typing),
                on(prefs.show_active)
            ),
        );
        let log = crate::log_file_path()
            .map(|path| scrubber.log(&report::read_log(&path)))
            .unwrap_or_default();
        out.push_str("\nWarnings and errors, oldest first (times in UTC):\n");
        out.push_str(if log.is_empty() { "none\n" } else { &log });
        out
    }

    pub(super) fn report_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut report) = self.report.take() else {
            return;
        };
        let p = theme::palette(ctx);
        let mut close = false;
        let mut save = false;
        let frame = Frame::popup(&ctx.global_style())
            .inner_margin(Margin::same(20))
            .corner_radius(CornerRadius::same(12));
        let room = ctx.content_rect().size();
        let modal = egui::Modal::new(Id::unique("report"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width((room.x - 80.0).clamp(280.0, 620.0));
                ui.label(
                    RichText::new("Report a problem")
                        .font(FontId::new(17.0, fonts::bold()))
                        .color(p.text),
                );
                ui.add_space(6.0);
                let hint = "Copy this and send it to the developer with a few words about what \
                            went wrong. Messages, names, links and ids are left out; have a look \
                            before you send it. Nothing is sent from here.";
                ui.label(RichText::new(hint).color(p.text_weak));
                ui.add_space(10.0);
                ScrollArea::vertical()
                    .max_height((room.y - 260.0).clamp(100.0, 380.0))
                    .show(ui, |ui| {
                        // Can be selected, not changed.
                        TextEdit::multiline(&mut report.text.as_str())
                            .font(FontId::monospace(12.0))
                            .desired_width(f32::INFINITY)
                            .show(ui);
                    });
                ui.add_space(14.0);
                let row = vec2(ui.available_width(), 32.0);
                ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                    let copied = report.copied.is_some_and(|at| at.elapsed() < COPIED_FOR);
                    let label = if copied { "Copied" } else { "Copy" };
                    let copy = egui::Button::new(
                        RichText::new(label)
                            .font(FontId::new(14.0, fonts::bold()))
                            .color(Color32::WHITE),
                    )
                    .fill(p.accent)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(vec2(84.0, 32.0));
                    if ui.add(copy).clicked() {
                        ctx.copy_text(report.text.clone());
                        report.copied = Some(Instant::now());
                        ctx.request_repaint_after(COPIED_FOR);
                    }
                    let button = |text| {
                        egui::Button::new(text)
                            .corner_radius(CornerRadius::same(8))
                            .min_size(vec2(84.0, 32.0))
                    };
                    save = ui.add(button("Save to Downloads")).clicked();
                    close = ui.add(button("Close")).clicked();
                });
            });
        if save {
            let name = chrono::Local::now().format("Messenger report %Y-%m-%d.txt");
            let saved =
                crate::backend::media::save_private(&name.to_string(), report.text.as_bytes());
            let notice = match saved {
                Ok(path) => format!("Saved to {}", path.display()),
                Err(e) => format!("Could not save the report: {e:#}"),
            };
            self.notice = Some((notice, Instant::now()));
        }
        if !close && !modal.should_close() {
            self.report = Some(report);
        }
    }
}
