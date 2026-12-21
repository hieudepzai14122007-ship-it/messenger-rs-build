//! Small painted pieces: avatars, the lock icon, single-line truncated text.

use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, FontId, Galley, Painter, Pos2, Rect, Stroke, Ui, pos2, vec2};

use super::{fonts, text, theme};

/// Round avatar: the profile picture at `picture` once it is loaded, initials
/// until then (and when there is none).
pub fn avatar(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    name: &str,
    seed: i64,
    picture: Option<&str>,
) {
    if let Some(pic) = super::pictures::get(painter.ctx(), picture) {
        painter.add(pic.disc(center, radius));
        return;
    }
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

/// The green "active now" dot on the lower right of an avatar of `radius`,
/// ringed with `ring` (the colour behind the avatar).
pub fn active_dot(painter: &Painter, center: Pos2, radius: f32, ring: Color32, green: Color32) {
    let dot = (radius * 0.28).max(4.0);
    let at = center + vec2(1.0, 1.0) * (radius * std::f32::consts::FRAC_1_SQRT_2);
    painter.circle_filled(at, dot + 2.0, ring);
    painter.circle_filled(at, dot, green);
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

/// How [`wrapped_styled`] draws text.
pub struct TextStyle {
    pub font: FontId,
    pub color: Color32,
    /// The colour of @mentions (drawn bold).
    pub mention_color: Color32,
}

/// Lay out `s` wrapped at `max_width`, with search `hits` highlighted (`current`:
/// the selected hit) and `mentions` in bold. Ranges are byte ranges of `s`; ones
/// that overlap or do not fit are ignored.
pub fn wrapped_styled(
    ui: &Ui,
    s: &str,
    style: &TextStyle,
    max_width: f32,
    hits: &[std::ops::Range<usize>],
    current: bool,
    mentions: &[std::ops::Range<usize>],
) -> Arc<Galley> {
    use egui::text::TextFormat;
    let fits = |r: &std::ops::Range<usize>| {
        r.start < r.end
            && r.end <= s.len()
            && s.is_char_boundary(r.start)
            && s.is_char_boundary(r.end)
    };
    let hits: Vec<_> = hits.iter().filter(|r| fits(r)).collect();
    let mentions: Vec<_> = mentions.iter().filter(|r| fits(r)).collect();
    // Every place the style can change.
    let mut cuts: Vec<usize> = vec![0, s.len()];
    for r in hits.iter().chain(&mentions) {
        cuts.push(r.start);
        cuts.push(r.end);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let bold = FontId::new(style.font.size, super::fonts::bold());
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width.max(1.0);
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a == b {
            continue;
        }
        let inside = |rs: &[&std::ops::Range<usize>]| rs.iter().any(|r| r.start <= a && b <= r.end);
        let mention = inside(&mentions);
        let mut format = if mention {
            TextFormat::simple(bold.clone(), style.mention_color)
        } else {
            TextFormat::simple(style.font.clone(), style.color)
        };
        if inside(&hits) {
            format.background = if current {
                Color32::from_rgb(0xFF, 0x9F, 0x2E)
            } else {
                Color32::from_rgb(0xFF, 0xE0, 0x66)
            };
            format.color = Color32::from_rgb(0x1C, 0x1E, 0x21);
        }
        job.append(&s[a..b], 0.0, format);
    }
    ui.painter().layout_job(job)
}

/// Lay out `s` wrapped at `max_width`, at most `rows` lines (cut with "…").
pub fn wrapped_rows(
    ui: &Ui,
    s: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple(s.to_owned(), font, color, max_width.max(1.0));
    job.wrap.max_rows = rows;
    ui.painter().layout_job(job)
}

/// A magnifying glass, `size` points across, centred on `center`.
pub fn search_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.32;
    let c = center - vec2(size * 0.1, size * 0.1);
    let stroke = Stroke::new(size * 0.12, color);
    painter.circle_stroke(c, r, stroke);
    let d = std::f32::consts::FRAC_1_SQRT_2;
    painter.line_segment(
        [
            c + vec2(r * d, r * d),
            center + vec2(size * 0.42, size * 0.42),
        ],
        Stroke::new(size * 0.15, color),
    );
}

/// A smiley face (the "react" button), `size` points across.
pub fn smiley_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    painter.circle_stroke(center, r, Stroke::new(size * 0.09, color));
    let eye = size * 0.07;
    painter.circle_filled(center + vec2(-r * 0.36, -r * 0.25), eye, color);
    painter.circle_filled(center + vec2(r * 0.36, -r * 0.25), eye, color);
    let points: Vec<Pos2> = (0..=8)
        .map(|i| {
            let a = std::f32::consts::PI * (0.2 + 0.6 * i as f32 / 8.0);
            center + vec2(r * 0.55 * a.cos(), r * 0.15 + r * 0.38 * a.sin())
        })
        .collect();
    painter.add(egui::Shape::line(points, Stroke::new(size * 0.09, color)));
}

/// A curved "reply" arrow, `size` points across.
pub fn reply_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let s = size / 2.0;
    let stroke = Stroke::new(size * 0.1, color);
    // Shaft: from the right, curving down at the end.
    let points: Vec<Pos2> = (0..=8)
        .map(|i| {
            let t = i as f32 / 8.0;
            let a = std::f32::consts::PI * (1.5 + 0.5 * t);
            pos2(
                center.x + s * 0.2 + s * 0.55 * a.cos(),
                center.y + s * 0.15 + s * 0.55 * (a.sin() + 1.0),
            )
        })
        .collect();
    let start = pos2(center.x - s * 0.7, center.y - s * 0.4);
    let mut shaft = vec![start, pos2(center.x + s * 0.2, start.y)];
    shaft.extend(points.iter().skip(1));
    painter.add(egui::Shape::line(shaft, stroke));
    // Head.
    painter.line_segment([start, start + vec2(s * 0.4, -s * 0.38)], stroke);
    painter.line_segment([start, start + vec2(s * 0.4, s * 0.38)], stroke);
}

/// An "×" (close), `size` points across. Painted: "✕" is missing from many fonts.
/// A painted icon: painter, centre, size, colour.
pub type IconFn = fn(&Painter, Pos2, f32, Color32);

/// A bin (delete), `size` points across.
pub fn trash_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    let stroke = Stroke::new(size * 0.1, color);
    // Lid and handle.
    let lid = center.y - r * 0.55;
    painter.line_segment(
        [pos2(center.x - r * 0.8, lid), pos2(center.x + r * 0.8, lid)],
        stroke,
    );
    painter.line_segment(
        [
            pos2(center.x - r * 0.25, lid),
            pos2(center.x - r * 0.25, lid - r * 0.25),
        ],
        stroke,
    );
    painter.line_segment(
        [
            pos2(center.x - r * 0.25, lid - r * 0.25),
            pos2(center.x + r * 0.25, lid - r * 0.25),
        ],
        stroke,
    );
    painter.line_segment(
        [
            pos2(center.x + r * 0.25, lid - r * 0.25),
            pos2(center.x + r * 0.25, lid),
        ],
        stroke,
    );
    // The can, narrowing to the bottom.
    let bottom = center.y + r * 0.85;
    painter.line_segment(
        [
            pos2(center.x - r * 0.6, lid),
            pos2(center.x - r * 0.45, bottom),
        ],
        stroke,
    );
    painter.line_segment(
        [
            pos2(center.x + r * 0.6, lid),
            pos2(center.x + r * 0.45, bottom),
        ],
        stroke,
    );
    painter.line_segment(
        [
            pos2(center.x - r * 0.45, bottom),
            pos2(center.x + r * 0.45, bottom),
        ],
        stroke,
    );
}

/// An "i" in a circle (details), `size` points across.
pub fn info_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    let w = size * 0.09;
    painter.circle_stroke(center, r - w / 2.0, Stroke::new(w, color));
    painter.circle_filled(center + vec2(0.0, -r * 0.42), w * 0.75, color);
    painter.line_segment(
        [center + vec2(0.0, -r * 0.12), center + vec2(0.0, r * 0.5)],
        Stroke::new(w * 1.1, color),
    );
}

pub fn close_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let d = size * 0.32;
    let stroke = Stroke::new(size * 0.11, color);
    painter.line_segment([center + vec2(-d, -d), center + vec2(d, d)], stroke);
    painter.line_segment([center + vec2(-d, d), center + vec2(d, -d)], stroke);
}

/// A chevron pointing up, `size` points across.
pub fn chevron_up_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    chevron(painter, center, size, color, -1.0);
}

/// A chevron pointing down, `size` points across.
pub fn chevron_down_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    chevron(painter, center, size, color, 1.0);
}

fn chevron(painter: &Painter, center: Pos2, size: f32, color: Color32, dir: f32) {
    let (w, h) = (size * 0.36, size * 0.18 * dir);
    painter.add(egui::Shape::line(
        vec![
            center + vec2(-w, -h),
            center + vec2(0.0, h),
            center + vec2(w, -h),
        ],
        Stroke::new(size * 0.11, color),
    ));
}

/// A round, frameless button showing a painted icon; `size` points across.
pub fn icon_button(
    ui: &mut Ui,
    size: f32,
    icon: fn(&Painter, Pos2, f32, Color32),
    color: Color32,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), sense);
    let hover = ui.visuals().widgets.hovered.weak_bg_fill;
    if enabled && resp.hovered() {
        ui.painter().circle_filled(rect.center(), size / 2.0, hover);
    }
    icon(ui.painter(), rect.center(), size * 0.55, color);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// A push pin (a pinned chat), `size` points tall, leaning right.
pub fn pin_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    let dir = vec2(0.5, -0.866); // up and to the right
    let side = vec2(-dir.y, dir.x);
    let head = center + dir * r * 0.35;
    // The head: a short wide bar with a cap.
    painter.line_segment(
        [head - side * r * 0.42, head + side * r * 0.42],
        Stroke::new(size * 0.16, color),
    );
    painter.line_segment(
        [head, head + dir * r * 0.55],
        Stroke::new(size * 0.24, color),
    );
    // The needle.
    painter.line_segment(
        [head, center - dir * r * 0.95],
        Stroke::new(size * 0.09, color),
    );
}

/// One check mark, `size` points across.
pub fn check_mark(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    painter.add(egui::Shape::line(
        vec![
            center + vec2(-0.5 * r, 0.0),
            center + vec2(-0.15 * r, 0.38 * r),
            center + vec2(0.55 * r, -0.42 * r),
        ],
        Stroke::new(size * 0.14, color),
    ));
}

/// Two check marks (mark everything read), `size` points across.
pub fn double_check_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    let stroke = Stroke::new(size * 0.1, color);
    for dx in [-0.28, 0.12] {
        let c = center + vec2(dx * r, 0.0);
        painter.add(egui::Shape::line(
            vec![
                c + vec2(-0.45 * r, 0.0),
                c + vec2(-0.12 * r, 0.35 * r),
                c + vec2(0.55 * r, -0.4 * r),
            ],
            stroke,
        ));
    }
}

/// A gear (Settings), `size` points across: a ring with eight teeth.
pub fn gear_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    painter.circle_stroke(center, r * 0.52, Stroke::new(size * 0.15, color));
    let tooth = Stroke::new(size * 0.19, color);
    for i in 0..8 {
        let a = std::f32::consts::TAU * i as f32 / 8.0;
        let dir = vec2(a.cos(), a.sin());
        painter.line_segment([center + dir * r * 0.6, center + dir * r * 0.98], tooth);
    }
}

/// Two people side by side (a group), `size` points across.
pub fn people_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    let stroke = Stroke::new(size * 0.09, color);
    // The one behind, at the right, then the one in front, at the left.
    for (dx, scale) in [(r * 0.32, 0.8), (-r * 0.22, 1.0)] {
        let head = center + vec2(dx, -r * 0.28 * scale);
        painter.circle_stroke(head, r * 0.24 * scale, stroke);
        let w = r * 0.42 * scale;
        let top = head.y + r * 0.34 * scale;
        let bottom = center.y + r * 0.48;
        let shoulders = [
            pos2(head.x - w, bottom),
            pos2(head.x - w, top + w * 0.5),
            pos2(head.x - w * 0.5, top),
            pos2(head.x + w * 0.5, top),
            pos2(head.x + w, top + w * 0.5),
            pos2(head.x + w, bottom),
        ];
        painter.add(egui::Shape::line(shoulders.to_vec(), stroke));
    }
}

/// A pencil writing on a sheet (the "new chat" button), `size` points across.
pub fn compose_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    let stroke = Stroke::new(size * 0.11, color);
    // The sheet: a square open at its top right, where the pencil is.
    let (l, t, rt, b) = (
        center.x - r * 0.85,
        center.y - r * 0.6,
        center.x + r * 0.6,
        center.y + r * 0.85,
    );
    painter.line_segment([pos2(center.x - r * 0.05, t), pos2(l, t)], stroke);
    painter.line_segment([pos2(l, t), pos2(l, b)], stroke);
    painter.line_segment([pos2(l, b), pos2(rt, b)], stroke);
    painter.line_segment([pos2(rt, b), pos2(rt, center.y + r * 0.05)], stroke);
    // The pencil, from its tip in the sheet to the top right corner.
    let tip = center + vec2(-r * 0.2, r * 0.2);
    let end = center + vec2(r * 0.9, -r * 0.9);
    painter.line_segment([tip, end], Stroke::new(size * 0.17, color));
}

/// A bell with a slash (notifications muted), `size` points across.
pub fn muted_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    let stroke = Stroke::new(size * 0.12, color);
    // Dome and sides.
    let top = center + vec2(0.0, -r * 0.45);
    painter.circle_stroke(top + vec2(0.0, r * 0.2), r * 0.42, stroke);
    painter.line_segment(
        [
            center + vec2(-r * 0.42, -r * 0.05),
            center + vec2(-r * 0.6, r * 0.5),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + vec2(r * 0.42, -r * 0.05),
            center + vec2(r * 0.6, r * 0.5),
        ],
        stroke,
    );
    // Rim and clapper.
    painter.line_segment(
        [
            center + vec2(-r * 0.75, r * 0.5),
            center + vec2(r * 0.75, r * 0.5),
        ],
        stroke,
    );
    painter.circle_filled(center + vec2(0.0, r * 0.78), r * 0.16, color);
    // The slash.
    painter.line_segment(
        [
            center + vec2(-r * 0.9, -r * 0.9),
            center + vec2(r * 0.9, r * 0.9),
        ],
        Stroke::new(size * 0.12, color),
    );
}

/// Three dots in a row (the "more" button), `size` points across.
pub fn dots_icon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    for i in -1..=1 {
        painter.circle_filled(
            center + vec2(i as f32 * size * 0.34, 0.0),
            size * 0.1,
            color,
        );
    }
}
