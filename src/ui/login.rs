//! Login screen: facebook.com's login page in a window, or cookies from a
//! browser session.

use egui::{
    Align, Color32, CornerRadius, FontId, Frame, Key, Layout, Margin, RichText, Stroke, TextEdit,
    vec2,
};

use super::{App, fonts, theme, widgets};
use crate::model::UiCommand;

#[derive(Default)]
pub struct LoginForm {
    c_user: String,
    xs: String,
    show_xs: bool,
    pasted: String,
    /// Login sent, waiting for the backend.
    pub busy: bool,
    /// The Facebook login window is open (part of `busy`).
    window_open: bool,
}

impl LoginForm {
    /// What to send in `UiCommand::Login`: the pasted text as-is, or `c_user=..; xs=..`.
    fn cookies(&self) -> Option<String> {
        let pasted = self.pasted.trim();
        if !pasted.is_empty() {
            return Some(pasted.to_string());
        }
        let c_user = clean_value(&self.c_user, "c_user");
        let xs = clean_value(&self.xs, "xs");
        (!c_user.is_empty() && !xs.is_empty()).then(|| format!("c_user={c_user}; xs={xs}"))
    }

    /// The backend answered (logged out or failed): the form can be used again.
    pub fn stop_waiting(&mut self) {
        self.busy = false;
        self.window_open = false;
    }

    /// Forget the secrets once logged in.
    pub fn clear_secrets(&mut self) {
        *self = Self::default();
    }
}

/// Trim whitespace, quotes and a pasted `name=` prefix.
fn clean_value<'a>(value: &'a str, name: &str) -> &'a str {
    let v = value.trim().trim_end_matches(';').trim();
    let v = v
        .strip_prefix(name)
        .and_then(|rest| rest.trim_start().strip_prefix('='))
        .map_or(v, str::trim);
    v.trim_matches('"')
}

impl App {
    /// "Log in with Facebook": opens facebook.com's login page in a window.
    fn facebook_login(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let waiting = self.login.busy && self.login.window_open;
        let label = if waiting {
            "Waiting for the Facebook window…"
        } else {
            "Log in with Facebook"
        };
        let ready = !self.login.busy;
        let button = egui::Button::new(
            RichText::new(label)
                .font(FontId::new(15.0, fonts::bold()))
                .color(p.on_accent),
        )
        .fill(if ready {
            p.accent
        } else {
            p.accent.gamma_multiply(0.45)
        })
        .corner_radius(CornerRadius::same(8))
        .min_size(vec2(ui.available_width(), 38.0));
        if ui.add_enabled(ready, button).clicked() {
            self.login.busy = true;
            self.login.window_open = true;
            self.send(UiCommand::LoginWithFacebook);
        }
        ui.add_space(4.0);
        let hint = if waiting {
            "Log in in the window that opened (it may be behind this one). It closes by itself \
             once you are in."
        } else {
            "Opens facebook.com's own login page. Your password goes only to Facebook; this app \
             keeps just the session, like the cookies below."
        };
        ui.add(egui::Label::new(super::weak(hint, ui.ctx()).small()).wrap());
    }

    pub(super) fn login_ui(&mut self, ui: &mut egui::Ui, error: Option<&str>) {
        let p = theme::palette(ui.ctx());
        let dark = ui.visuals().dark_mode;
        let page_bg = if dark {
            p.bg
        } else {
            Color32::from_rgb(0xF0, 0xF2, 0xF5)
        };
        egui::CentralPanel::no_frame()
            .frame(Frame::new().fill(page_bg))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.add_space(32.0);
                        ui.vertical_centered(|ui| {
                            let width = ui.available_width().min(540.0);
                            ui.set_max_width(width);
                            Frame::new()
                                .fill(p.sidebar_bg)
                                .stroke(Stroke::new(1.0, p.separator))
                                .corner_radius(CornerRadius::same(16))
                                .inner_margin(Margin::same(28))
                                .show(ui, |ui| {
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        self.login_card(ui, error);
                                    });
                                });
                        });
                        ui.add_space(32.0);
                    });
            });
    }

    fn login_card(&mut self, ui: &mut egui::Ui, error: Option<&str>) {
        let p = theme::palette(ui.ctx());
        let bold = |size: f32| FontId::new(size, fonts::bold());

        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 18.0, p.accent);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "m",
                bold(22.0),
                Color32::WHITE,
            );
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(
                    RichText::new("Log in to Messenger")
                        .font(bold(22.0))
                        .color(p.text),
                );
                ui.label(super::weak("Native desktop client", ui.ctx()));
            });
        });
        ui.add_space(12.0);

        Frame::new()
            .fill(p.warn.gamma_multiply(0.12))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(
                        "This is an unofficial client: Meta may lock or restrict accounts that use it.",
                    )
                    .color(p.warn),
                );
            });
        ui.add_space(14.0);

        if crate::login_window::available() {
            self.facebook_login(ui);
            ui.add_space(10.0);
            widgets::labelled_rule(
                ui,
                "or use cookies from your browser",
                p.text_weak,
                p.separator,
            );
            ui.add_space(8.0);
        }

        ui.label(
            RichText::new("How to get your cookies")
                .font(bold(15.5))
                .color(p.text),
        );
        ui.add_space(2.0);
        let steps = [
            "Log in to facebook.com in your web browser.",
            "Open the developer tools (F12), then Application (Chrome, Edge) or Storage \
             (Firefox) › Cookies › https://www.facebook.com.",
            "Copy the values of c_user and xs (optionally also datr and fr).",
        ];
        for (i, step) in steps.iter().enumerate() {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(format!("{}.", i + 1)).color(p.text_weak));
                ui.add(egui::Label::new(*step).wrap());
            });
        }
        ui.add(
            egui::Label::new(super::weak(
                "Or export all cookies with a cookie-editor browser extension and paste the JSON \
                 in the box below (a Cookie header or cookies.txt works too).",
                ui.ctx(),
            ))
            .wrap(),
        );
        ui.add_space(14.0);

        let mut submit = false;
        let field_frame = Frame::new()
            .fill(p.field_bg)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 7));
        let label_w = 56.0;
        ui.horizontal(|ui| {
            ui.add_sized(
                [label_w, 30.0],
                egui::Label::new(RichText::new("c_user").color(p.text)),
            );
            let r = ui.add(
                TextEdit::singleline(&mut self.login.c_user)
                    .hint_text("e.g. 100012345678901")
                    .frame(field_frame)
                    .desired_width(f32::INFINITY),
            );
            submit |= r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        });
        ui.horizontal(|ui| {
            ui.add_sized(
                [label_w, 30.0],
                egui::Label::new(RichText::new("xs").color(p.text)),
            );
            let show = if self.login.show_xs { "Hide" } else { "Show" };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(show).clicked() {
                    self.login.show_xs = !self.login.show_xs;
                }
                let r = ui.add(
                    TextEdit::singleline(&mut self.login.xs)
                        .password(!self.login.show_xs)
                        .hint_text("e.g. 12%3AAbCdEf…")
                        .frame(field_frame)
                        .desired_width(f32::INFINITY),
                );
                submit |= r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            });
        });

        ui.add_space(8.0);
        widgets::labelled_rule(ui, "or paste everything", p.text_weak, p.separator);
        ui.add_space(6.0);
        ui.add(
            TextEdit::multiline(&mut self.login.pasted)
                .hint_text(
                    "c_user=…; xs=…; datr=…; fr=…\n\nor the JSON exported by a cookie-editor extension",
                )
                .font(egui::TextStyle::Monospace)
                .frame(field_frame)
                .desired_rows(5)
                .desired_width(f32::INFINITY),
        );
        if !self.login.pasted.trim().is_empty()
            && (!self.login.c_user.is_empty() || !self.login.xs.is_empty())
        {
            ui.label(
                super::weak(
                    "The pasted cookies are used; the two fields above are ignored.",
                    ui.ctx(),
                )
                .small(),
            );
        }

        if let Some(err) = error {
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(err).color(p.error)).wrap());
        }

        ui.add_space(14.0);
        let cookies = self.login.cookies();
        let ready = cookies.is_some() && !self.login.busy;
        let label = if self.login.busy {
            "Logging in…"
        } else {
            "Log in"
        };
        let button = egui::Button::new(RichText::new(label).font(bold(15.0)).color(p.on_accent))
            .fill(if ready {
                p.accent
            } else {
                p.accent.gamma_multiply(0.45)
            })
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(ui.available_width(), 38.0));
        let clicked = ui.add_enabled(ready, button).clicked();
        if self.login.busy {
            ui.add_space(6.0);
            ui.vertical_centered(|ui| ui.spinner());
        }
        if (clicked || submit)
            && ready
            && let Some(cookies) = cookies
        {
            self.login.busy = true;
            self.send(UiCommand::Login { cookies });
        }

        ui.add_space(12.0);
        ui.add(
            egui::Label::new(
                super::weak(
                    "Tip: don't log out of facebook.com in that browser afterwards, it would end \
                     this session too. Closing the tab is fine.",
                    ui.ctx(),
                )
                .small(),
            )
            .wrap(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_cookie_header() {
        let mut f = LoginForm {
            c_user: " 1000123 ".into(),
            xs: "xs=12%3Aabc;".into(),
            ..Default::default()
        };
        assert_eq!(f.cookies().as_deref(), Some("c_user=1000123; xs=12%3Aabc"));
        f.xs.clear();
        assert_eq!(f.cookies(), None);
        f.pasted = " [{\"name\":\"c_user\"}] ".into();
        assert_eq!(f.cookies().as_deref(), Some("[{\"name\":\"c_user\"}]"));
    }

    #[test]
    fn cleans_values() {
        assert_eq!(clean_value("\"abc\"", "xs"), "abc");
        assert_eq!(clean_value("c_user = 42", "c_user"), "42");
        assert_eq!(clean_value("xsyz", "xs"), "xsyz");
    }
}
