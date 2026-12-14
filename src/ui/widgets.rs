//! Small painted pieces: avatars, the lock icon, single-line truncated text.

use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, FontId, Galley, Painter, Pos2, Rect, Stroke, Ui, pos2, vec2};

use super::{fonts, text, theme};

/// Round avatar with initials.
pub fn avatar(painter: &Painter, center: Pos2, radius: f32, name: &str, seed: i64) {
    painter.circle_filled(center, radius, theme::avatar_color(seed));
    let initials = text::initials(name);
    let size = if initials.chars().count() > 1 {
        radius * 0.72
    } else {
        radius * 0.85
    };
    painter.text(
        center + vec2(0.0, radius * 0.02),
        Align2::CENTER_CENTER,
        initials,
        FontId::new(size, fonts::bold()),
        Color32::WHITE,
    );
}

/// A small padlock, `size` points tall, centred on `center`.
pub fn lock_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let body = Rect::from_center_size(
        center + vec2(0.0, size * 0.2),
        vec2(size * 0.7, size * 0.52),
    );
    painter.rect_filled(body, size * 0.1, color);
    let r = size * 0.22;
    let c = pos2(center.x, body.top());
    let steps = 10;
    let mut points = Vec::with_capacity(steps + 3);
    points.push(pos2(c.x - r, body.top() + 0.5));
    for i in 0..=steps {
        let a = std::f32::consts::PI * (1.0 + i as f32 / steps as f32);
        points.push(pos2(c.x + r * a.cos(), c.y - size * 0.08 + r * a.sin()));
    }
    points.push(pos2(c.x + r, body.top() + 0.5));
    painter.add(egui::Shape::line(points, Stroke::new(size * 0.12, color)));
}

/// Lay out `s` on one line, cut with "…" at `max_width`.
pub fn one_line(ui: &Ui, s: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(s.replace('\n', " "), font, color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(1.0));
    ui.painter().layout_job(job)
}

/// Lay out `s` wrapped at `max_width`.
pub fn wrapped(ui: &Ui, s: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let job = LayoutJob::simple(s.to_owned(), font, color, max_width.max(1.0));
    ui.painter().layout_job(job)
}

/// A thin horizontal rule with a centred label: "──── or ────".
pub fn labelled_rule(ui: &mut Ui, label: &str, color: Color32, line: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), egui::Sense::hover());
    let galley = one_line(
        ui,
        label,
        egui::TextStyle::Small.resolve(ui.style()),
        color,
        rect.width(),
    );
    let mid = rect.center();
    let half = galley.size().x / 2.0 + 10.0;
    let stroke = Stroke::new(1.0, line);
    ui.painter()
        .hline(rect.left()..=mid.x - half, mid.y, stroke);
    ui.painter()
        .hline(mid.x + half..=rect.right(), mid.y, stroke);
    ui.painter()
        .galley(mid - galley.size() / 2.0, galley, color);
}
