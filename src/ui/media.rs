//! Pictures in the UI: a texture cache fed by `LoadImage` / `ImageLoaded`, the media tiles
//! drawn in messages, and the full-size viewer.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{
    Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, TextureHandle, TextureOptions,
    pos2, vec2,
};

use super::{fonts, theme};
use crate::model::{AttachmentKind, AttachmentSummary, DecodedImage, ImageKey, MediaSource};

/// Thumbnails are decoded at this size (sharp on 2x screens for 320 px tiles).
pub const THUMB_SIDE: u32 = 640;
/// Size for the full-screen viewer.
pub const FULL_SIDE: u32 = 2048;
/// Decoded pixels kept in GPU textures before the least recently used are dropped.
const BUDGET_PIXELS: u64 = 48_000_000;
/// The backend always answers; this is a safety net.
const LOAD_TIMEOUT: Duration = Duration::from_secs(90);

/// Largest tile in a message.
pub const TILE_MAX: egui::Vec2 = egui::vec2(300.0, 320.0);
const STICKER_MAX: f32 = 120.0;

enum State {
    Loading(Instant),
    Ready(TextureHandle),
    Failed(String),
}

struct Entry {
    state: State,
    last_used: u64,
}

pub enum Lookup<'a> {
    Loading,
    Ready(&'a TextureHandle),
    Failed(&'a str),
}

pub struct MediaCache {
    entries: HashMap<ImageKey, Entry>,
    frame: u64,
    pixels: u64,
    budget: u64,
    /// Keys to ask the backend for after this frame.
    requests: Vec<ImageKey>,
}

impl Default for MediaCache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            frame: 0,
            pixels: 0,
            budget: BUDGET_PIXELS,
            requests: Vec::new(),
        }
    }
}

impl MediaCache {
    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// The image for `key`, asking the backend for it the first time.
    pub fn get(&mut self, key: &ImageKey) -> Lookup<'_> {
        let frame = self.frame;
        let expired = matches!(
            self.entries.get(key),
            Some(Entry { state: State::Loading(at), .. }) if at.elapsed() > LOAD_TIMEOUT
        );
        if expired {
            self.entries.insert(
                key.clone(),
                Entry {
                    state: State::Failed("timed out".into()),
                    last_used: frame,
                },
            );
        }
        if !self.entries.contains_key(key) {
            self.requests.push(key.clone());
            self.entries.insert(
                key.clone(),
                Entry {
                    state: State::Loading(Instant::now()),
                    last_used: frame,
                },
            );
        }
        let e = self.entries.get_mut(key).expect("just inserted");
        e.last_used = frame;
        match &e.state {
            State::Loading(_) => Lookup::Loading,
            State::Ready(t) => Lookup::Ready(t),
            State::Failed(r) => Lookup::Failed(r),
        }
    }

    /// The texture if it is already loaded (does not ask for it).
    pub fn peek(&mut self, key: &ImageKey) -> Option<&TextureHandle> {
        let frame = self.frame;
        match self.entries.get_mut(key) {
            Some(Entry {
                state: State::Ready(t),
                last_used,
            }) => {
                *last_used = frame;
                Some(t)
            }
            _ => None,
        }
    }

    /// Forget a failed image so the next `get` asks again.
    pub fn retry(&mut self, key: &ImageKey) {
        if matches!(
            self.entries.get(key),
            Some(Entry {
                state: State::Failed(_),
                ..
            })
        ) {
            self.entries.remove(key);
        }
    }

    /// Forget every failed image: back online, they may load now.
    pub fn retry_failed(&mut self) {
        self.entries
            .retain(|_, e| !matches!(e.state, State::Failed(_)));
    }

    pub fn take_requests(&mut self) -> Vec<ImageKey> {
        std::mem::take(&mut self.requests)
    }

    pub fn insert(
        &mut self,
        ctx: &egui::Context,
        key: ImageKey,
        result: Result<DecodedImage, String>,
    ) {
        let state = match result {
            Ok(img) => {
                let size = [img.width as usize, img.height as usize];
                let max_side = ctx.input(|i| i.max_texture_side);
                if img.rgba.len() != size[0] * size[1] * 4 {
                    State::Failed("bad image data".into())
                } else if size[0] > max_side || size[1] > max_side {
                    State::Failed("too large for the graphics card".into())
                } else {
                    let color = egui::ColorImage::from_rgba_unmultiplied(size, &img.rgba);
                    let name = format!("media-{}", self.frame);
                    self.pixels += u64::from(img.width) * u64::from(img.height);
                    State::Ready(ctx.load_texture(name, color, TextureOptions::LINEAR))
                }
            }
            Err(reason) => State::Failed(reason),
        };
        if let Some(old) = self.entries.insert(
            key,
            Entry {
                state,
                last_used: self.frame,
            },
        ) {
            self.forget(&old.state);
        }
        self.evict();
    }

    fn forget(&mut self, state: &State) {
        if let State::Ready(t) = state {
            let [w, h] = t.resolution();
            self.pixels = self.pixels.saturating_sub((w * h) as u64);
        }
    }

    /// Drop the least recently used textures (not the ones drawn this frame) until the
    /// budget is met.
    fn evict(&mut self) {
        while self.pixels > self.budget {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, e)| matches!(e.state, State::Ready(_)) && e.last_used < self.frame)
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            let Some(k) = oldest else { break };
            if let Some(e) = self.entries.remove(&k) {
                self.forget(&e.state);
            }
        }
    }

    #[cfg(test)]
    fn pixels(&self) -> u64 {
        self.pixels
    }
}

/// Is this attachment shown as a picture (rather than a chip)?
pub fn is_visual(a: &AttachmentSummary) -> bool {
    match a.kind {
        AttachmentKind::Image | AttachmentKind::Sticker => a.preview_source().is_some(),
        AttachmentKind::Video => true,
        _ => false,
    }
}

pub fn thumb_key(a: &AttachmentSummary) -> Option<ImageKey> {
    a.preview_source().map(|source| ImageKey {
        source,
        max_side: THUMB_SIDE,
    })
}

/// Key for the viewer: the full photo when there is one, else the preview.
pub fn full_key(a: &AttachmentSummary) -> Option<ImageKey> {
    let source = match (&a.local_path, &a.url) {
        (Some(p), _) => MediaSource::File(p.clone()),
        (None, Some(u)) if a.kind == AttachmentKind::Image => MediaSource::Url(u.clone()),
        _ => a.preview_source()?,
    };
    Some(ImageKey {
        source,
        max_side: FULL_SIDE,
    })
}

/// On-screen size of a tile: the picture's aspect ratio inside `TILE_MAX` (or 120 px for
/// stickers), never wider than `max_w`.
pub fn tile_size(a: &AttachmentSummary, loaded: Option<[usize; 2]>, max_w: f32) -> egui::Vec2 {
    let (w, h) = match (a.width, a.height, loaded) {
        (w, h, _) if w > 0 && h > 0 => (w as f32, h as f32),
        (_, _, Some([w, h])) if w > 0 && h > 0 => (w as f32, h as f32),
        _ if a.kind == AttachmentKind::Sticker => (STICKER_MAX, STICKER_MAX),
        // Unknown size: a 4:3 tile filling the box.
        _ => (TILE_MAX.x * 4.0, TILE_MAX.x * 3.0),
    };
    let bound = if a.kind == AttachmentKind::Sticker {
        vec2(STICKER_MAX, STICKER_MAX)
    } else {
        vec2(TILE_MAX.x.min(max_w), TILE_MAX.y)
    };
    let scale = (bound.x / w).min(bound.y / h);
    let scale = if a.kind == AttachmentKind::Sticker {
        scale
    } else {
        // Small pictures keep their size, but tiles never get tiny.
        scale.min(1.0).max(64.0 / w.min(h))
    };
    vec2(
        (w * scale).clamp(48.0, bound.x),
        (h * scale).clamp(48.0, bound.y),
    )
}

/// "0:14", "1:02:03".
pub fn format_duration(ms: i64) -> String {
    let s = (ms.max(0) + 500) / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub struct TileState<'a> {
    pub lookup: Option<Lookup<'a>>,
    /// Upload progress 0..=1 of a pending file, if it is being sent.
    pub progress: Option<f32>,
    pub pending: bool,
    pub failed: bool,
}

/// Paint one media tile.
pub fn paint_tile(
    ui: &egui::Ui,
    rect: Rect,
    a: &AttachmentSummary,
    state: TileState<'_>,
    hovered: bool,
) {
    let p = theme::palette(ui.ctx());
    let radius = CornerRadius::same(14);
    let painter = ui.painter();
    let sticker = a.kind == AttachmentKind::Sticker;
    match &state.lookup {
        Some(Lookup::Ready(t)) => {
            egui::Image::new(*t)
                .corner_radius(if sticker { CornerRadius::ZERO } else { radius })
                .paint_at(ui, rect);
        }
        Some(Lookup::Loading) => {
            painter.rect_filled(rect, radius, p.field_bg);
            if rect.width() >= 40.0 {
                let r = Rect::from_center_size(rect.center(), vec2(22.0, 22.0));
                egui::Spinner::new()
                    .size(22.0)
                    .color(p.text_weak)
                    .paint_at(ui, r);
            }
        }
        Some(Lookup::Failed(_)) | None => {
            painter.rect_filled(rect, radius, p.field_bg);
            let label = match (a.kind, &state.lookup) {
                (AttachmentKind::Video, None) => String::new(),
                (_, Some(Lookup::Failed(_))) => "Couldn't load. Click to retry".into(),
                _ => a.title.clone(),
            };
            if !label.is_empty() {
                painter.text(
                    rect.center()
                        + vec2(
                            0.0,
                            if a.kind == AttachmentKind::Video {
                                34.0
                            } else {
                                0.0
                            },
                        ),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(12.0),
                    p.text_weak,
                );
            }
        }
    }

    if a.kind == AttachmentKind::Video {
        if matches!(state.lookup, Some(Lookup::Ready(_))) {
            painter.rect_filled(rect, radius, Color32::from_black_alpha(40));
        }
        let c = rect.center();
        let r = 22.0;
        painter.circle_filled(
            c,
            r,
            Color32::from_black_alpha(if hovered { 170 } else { 130 }),
        );
        let tri = vec![
            c + vec2(-6.0, -10.0),
            c + vec2(-6.0, 10.0),
            c + vec2(11.0, 0.0),
        ];
        painter.add(egui::Shape::convex_polygon(
            tri,
            Color32::WHITE,
            Stroke::NONE,
        ));
        if a.duration_ms > 0 {
            let text = format_duration(a.duration_ms);
            let g = painter.layout_no_wrap(text, FontId::new(11.5, fonts::bold()), Color32::WHITE);
            let pill = Rect::from_min_size(
                pos2(rect.left() + 8.0, rect.bottom() - 8.0 - g.size().y - 4.0),
                g.size() + vec2(10.0, 4.0),
            );
            painter.rect_filled(pill, CornerRadius::same(8), Color32::from_black_alpha(140));
            painter.galley(pill.min + vec2(5.0, 2.0), g, Color32::WHITE);
        }
    } else if hovered && !sticker {
        painter.rect_filled(rect, radius, Color32::from_white_alpha(18));
    }

    // Sending: dim the tile and show the upload progress.
    if state.pending || state.failed {
        painter.rect_filled(rect, radius, Color32::from_black_alpha(90));
        let label = if state.failed {
            "Not sent".to_string()
        } else {
            match state.progress {
                Some(f) if f < 1.0 => format!("Uploading {:.0}%", f * 100.0),
                Some(_) => "Sending…".to_string(),
                None => "Preparing…".to_string(),
            }
        };
        painter.text(
            pos2(rect.center().x, rect.bottom() - 18.0),
            Align2::CENTER_CENTER,
            label,
            FontId::new(12.0, fonts::bold()),
            Color32::WHITE,
        );
        if let Some(f) = state.progress.filter(|_| !state.failed) {
            let bar = Rect::from_min_size(
                pos2(rect.left() + 10.0, rect.bottom() - 6.0),
                vec2(rect.width() - 20.0, 3.0),
            );
            painter.rect_filled(bar, CornerRadius::same(2), Color32::from_white_alpha(60));
            let mut done = bar;
            done.set_width(bar.width() * f.clamp(0.0, 1.0));
            painter.rect_filled(done, CornerRadius::same(2), Color32::WHITE);
        }
    }
}

/// What the viewer asked for this frame.
pub enum ViewerAction {
    None,
    Close,
    Open,
    Save,
    /// The previous (-1) or next (1) photo of the chat.
    Step(i32),
}

/// Where a photo is among the chat's photos and videos: (index, count), oldest first.
pub type GalleryPos = (usize, usize);

/// `current`'s place in `gallery` (oldest first), if it is there and not alone.
pub fn gallery_pos(
    gallery: &[AttachmentSummary],
    current: &AttachmentSummary,
) -> Option<GalleryPos> {
    let i = gallery.iter().position(|g| g == current)?;
    (gallery.len() > 1).then_some((i, gallery.len()))
}

/// Full-window photo viewer. `full` is the large picture if loaded, `thumb` the small
/// one; `gallery` where it is among the chat's photos (arrows to move).
pub fn viewer_ui(
    ctx: &egui::Context,
    a: &AttachmentSummary,
    full: Option<Lookup<'_>>,
    thumb: Option<&TextureHandle>,
    gallery: Option<GalleryPos>,
) -> ViewerAction {
    let screen = ctx.content_rect();
    let mut action = ViewerAction::None;
    egui::Area::new(egui::Id::unique("media_viewer"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, backdrop) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(225));

            let bar_h = 52.0;
            let area = rect.shrink2(vec2(24.0, 0.0)).with_min_y(rect.top() + bar_h);
            let area = area.with_max_y(rect.bottom() - 24.0);
            let tex = match &full {
                Some(Lookup::Ready(t)) => Some(*t),
                _ => thumb,
            };
            if let Some(t) = tex {
                let size = t.resolution_vec2();
                let scale = (area.width() / size.x).min(area.height() / size.y).min(
                    // Do not blow small pictures up past 2x.
                    2.0,
                );
                let img_rect = Rect::from_center_size(area.center(), size * scale);
                egui::Image::new(t).paint_at(ui, img_rect);
            }
            match &full {
                Some(Lookup::Loading) => {
                    egui::Spinner::new()
                        .size(28.0)
                        .color(Color32::WHITE)
                        .paint_at(ui, Rect::from_center_size(area.center(), vec2(28.0, 28.0)));
                }
                Some(Lookup::Failed(reason)) if tex.is_none() => {
                    ui.painter().text(
                        area.center(),
                        Align2::CENTER_CENTER,
                        format!("Couldn't load this photo: {reason}"),
                        FontId::proportional(14.0),
                        Color32::WHITE,
                    );
                }
                _ => {}
            }

            // Top bar: name on the left, buttons on the right.
            ui.painter().text(
                pos2(rect.left() + 20.0, rect.top() + bar_h / 2.0),
                Align2::LEFT_CENTER,
                &a.title,
                FontId::new(14.0, fonts::bold()),
                Color32::WHITE,
            );
            // Buttons are painted by hand: egui's Button wraps short labels
            // inside a fixed rect, and "✕" is missing from many UI fonts.
            let mut x = rect.right() - 16.0;
            let mut button = |label: Option<&str>, hint: &str, ui: &mut egui::Ui| {
                let font = FontId::proportional(14.0);
                let galley = label.map(|l| {
                    ui.painter()
                        .layout_no_wrap(l.to_owned(), font.clone(), Color32::WHITE)
                });
                let w = galley.as_ref().map_or(32.0, |g| g.size().x + 28.0);
                let r = Rect::from_min_size(pos2(x - w, rect.top() + 10.0), vec2(w, 32.0));
                x -= w + 8.0;
                let resp = ui
                    .interact(r, egui::Id::unique(("viewer_button", hint)), Sense::click())
                    .on_hover_text(hint)
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                let alpha = if resp.hovered() { 56 } else { 28 };
                let painter = ui.painter();
                painter.rect_filled(r, CornerRadius::same(16), Color32::from_white_alpha(alpha));
                match galley {
                    Some(g) => painter.galley(r.center() - g.size() / 2.0, g, Color32::WHITE),
                    None => {
                        let (c, d) = (r.center(), 5.5);
                        let stroke = egui::Stroke::new(1.8, Color32::WHITE);
                        painter.line_segment([c + vec2(-d, -d), c + vec2(d, d)], stroke);
                        painter.line_segment([c + vec2(-d, d), c + vec2(d, -d)], stroke);
                    }
                }
                resp.clicked()
            };
            if button(None, "Close (Esc)", ui) {
                action = ViewerAction::Close;
            }
            if a.url.is_some() {
                if button(Some("Open"), "Open in your default app", ui) {
                    action = ViewerAction::Open;
                }
                if button(Some("Save"), "Save to your Downloads folder", ui) {
                    action = ViewerAction::Save;
                }
            }
            // Previous / next, and where we are.
            if let Some((i, n)) = gallery {
                ui.painter().text(
                    pos2(rect.center().x, rect.top() + bar_h / 2.0),
                    Align2::CENTER_CENTER,
                    format!("{} / {n}", i + 1),
                    FontId::proportional(14.0),
                    Color32::from_white_alpha(200),
                );
                for (step, x) in [(-1, rect.left() + 40.0), (1, rect.right() - 40.0)] {
                    let enabled = if step < 0 { i > 0 } else { i + 1 < n };
                    if !enabled {
                        continue;
                    }
                    let r = Rect::from_center_size(pos2(x, area.center().y), vec2(44.0, 44.0));
                    let hint = if step < 0 {
                        "Previous (←)"
                    } else {
                        "Next (→)"
                    };
                    let resp = ui
                        .interact(r, egui::Id::unique(("viewer_nav", step)), Sense::click())
                        .on_hover_text(hint)
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let alpha = if resp.hovered() { 70 } else { 36 };
                    let painter = ui.painter();
                    painter.circle_filled(r.center(), 22.0, Color32::from_white_alpha(alpha));
                    let (c, d) = (r.center(), 6.0);
                    let s = step as f32;
                    painter.add(egui::Shape::line(
                        vec![
                            c + vec2(s * -d * 0.5 + 0.0, -d),
                            c + vec2(s * d * 0.5, 0.0),
                            c + vec2(s * -d * 0.5, d),
                        ],
                        egui::Stroke::new(2.2, Color32::WHITE),
                    ));
                    if resp.clicked() {
                        action = ViewerAction::Step(step);
                    }
                }
            }
            if backdrop.clicked() && matches!(action, ViewerAction::None) {
                action = ViewerAction::Close;
            }
        });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        action = ViewerAction::Close;
    }
    if let Some((i, n)) = gallery {
        let (left, right) = ctx.input_mut(|inp| {
            (
                inp.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
                inp.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
            )
        });
        if left && i > 0 {
            action = ViewerAction::Step(-1);
        } else if right && i + 1 < n {
            action = ViewerAction::Step(1);
        }
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_positions() {
        let a = |n: &str| {
            AttachmentSummary::new(AttachmentKind::Image, n, Some(format!("https://x/{n}")))
        };
        let gallery = [a("1"), a("2"), a("3")];
        assert_eq!(gallery_pos(&gallery, &a("1")), Some((0, 3)));
        assert_eq!(gallery_pos(&gallery, &a("3")), Some((2, 3)));
        assert_eq!(gallery_pos(&gallery, &a("9")), None);
        // Alone: no arrows.
        assert_eq!(gallery_pos(&[a("1")], &a("1")), None);
    }

    fn att(kind: AttachmentKind, w: u32, h: u32) -> AttachmentSummary {
        AttachmentSummary {
            width: w,
            height: h,
            preview_url: Some("https://x/p.jpg".into()),
            ..AttachmentSummary::new(kind, "a", Some("https://x/full".into()))
        }
    }

    #[test]
    fn tiles_keep_the_aspect_ratio_inside_the_box() {
        let s = tile_size(&att(AttachmentKind::Image, 1200, 900), None, 1000.0);
        assert_eq!(s, vec2(300.0, 225.0));
        let s = tile_size(&att(AttachmentKind::Image, 900, 1600), None, 1000.0);
        assert_eq!(s, vec2(180.0, 320.0));
        // Narrow window.
        let s = tile_size(&att(AttachmentKind::Image, 1200, 900), None, 200.0);
        assert_eq!(s, vec2(200.0, 150.0));
        // Unknown size: 4:3, or the loaded texture's size.
        let s = tile_size(&att(AttachmentKind::Video, 0, 0), None, 1000.0);
        assert_eq!(s, vec2(300.0, 225.0));
        let s = tile_size(&att(AttachmentKind::Image, 0, 0), Some([100, 100]), 1000.0);
        assert_eq!(s, vec2(100.0, 100.0));
        let s = tile_size(&att(AttachmentKind::Sticker, 0, 0), None, 1000.0);
        assert_eq!(s, vec2(120.0, 120.0));
        // Extreme panorama stays usable.
        let s = tile_size(&att(AttachmentKind::Image, 4000, 100), None, 1000.0);
        assert!(s.x <= 300.0 && s.y >= 48.0, "{s:?}");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(14_000), "0:14");
        assert_eq!(format_duration(62_400), "1:02");
        assert_eq!(format_duration(3_723_000), "1:02:03");
        assert_eq!(format_duration(-5), "0:00");
    }

    #[test]
    fn keys_prefer_local_files_and_full_photos() {
        let a = att(AttachmentKind::Image, 10, 10);
        assert_eq!(
            thumb_key(&a).unwrap().source,
            MediaSource::Url("https://x/p.jpg".into())
        );
        assert_eq!(
            full_key(&a).unwrap().source,
            MediaSource::Url("https://x/full".into())
        );
        let v = att(AttachmentKind::Video, 10, 10);
        // A video's full file is not an image: the viewer uses the thumbnail.
        assert_eq!(
            full_key(&v).unwrap().source,
            MediaSource::Url("https://x/p.jpg".into())
        );
        let local = AttachmentSummary {
            local_path: Some("/tmp/a.png".into()),
            ..AttachmentSummary::new(AttachmentKind::Image, "a.png", None)
        };
        assert!(is_visual(&local));
        assert_eq!(
            thumb_key(&local).unwrap().source,
            MediaSource::File("/tmp/a.png".into())
        );
        let file = AttachmentSummary::new(AttachmentKind::File, "a.pdf", None);
        assert!(!is_visual(&file));
        // Videos always get a tile (a dark one without a thumbnail).
        assert!(is_visual(&AttachmentSummary::new(
            AttachmentKind::Video,
            "v.mp4",
            None
        )));
    }

    #[test]
    fn cache_requests_once_and_evicts_old_textures() {
        let ctx = egui::Context::default();
        let mut c = MediaCache {
            budget: 2_500_000,
            ..Default::default()
        };
        let key = |i: u32| ImageKey {
            source: MediaSource::Url(format!("https://x/{i}")),
            max_side: THUMB_SIDE,
        };
        c.begin_frame();
        assert!(matches!(c.get(&key(1)), Lookup::Loading));
        assert!(matches!(c.get(&key(1)), Lookup::Loading));
        assert_eq!(c.take_requests(), vec![key(1)]);

        let img = |w: u32, h: u32| DecodedImage {
            width: w,
            height: h,
            rgba: vec![0u8; (w * h * 4) as usize].into(),
        };
        c.insert(&ctx, key(1), Ok(img(1000, 1000)));
        assert!(matches!(c.get(&key(1)), Lookup::Ready(_)));
        c.insert(&ctx, key(2), Err("404".into()));
        assert!(matches!(c.get(&key(2)), Lookup::Failed("404")));
        c.retry(&key(2));
        assert!(matches!(c.get(&key(2)), Lookup::Loading));

        c.insert(&ctx, key(2), Err("offline".into()));
        c.take_requests();
        c.retry_failed();
        assert!(c.peek(&key(1)).is_some(), "loaded ones stay");
        assert!(matches!(c.get(&key(2)), Lookup::Loading));
        assert_eq!(c.take_requests(), vec![key(2)]);

        // 3 x 1 M pixels > budget: the least recently used one goes, the others stay.
        c.begin_frame();
        c.insert(&ctx, key(3), Ok(img(1000, 1000)));
        c.begin_frame();
        let _ = c.get(&key(3));
        c.insert(&ctx, key(4), Ok(img(1000, 1000)));
        assert!(c.pixels() <= c.budget);
        assert!(c.peek(&key(1)).is_none(), "oldest evicted");
        assert!(c.peek(&key(3)).is_some());
        assert!(c.peek(&key(4)).is_some());
        // Bigger than the GPU allows, or a bad buffer: refused, not uploaded.
        c.insert(&ctx, key(6), Ok(img(4096, 16)));
        assert!(matches!(c.get(&key(6)), Lookup::Failed(_)));
        c.insert(
            &ctx,
            key(5),
            Ok(DecodedImage {
                width: 10,
                height: 10,
                rgba: vec![0u8; 3].into(),
            }),
        );
        assert!(matches!(c.get(&key(5)), Lookup::Failed(_)));
    }
}
