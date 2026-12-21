//! Link previews: a card under a message that shares a link, with the picture,
//! title, description and site Messenger gave for it. Nothing is fetched from the
//! linked website: a card shows only what came with the message (its picture is on
//! Meta's servers, like every other picture in a chat).

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, CornerRadius, FontId, Galley, Rect, Stroke, Ui, pos2, vec2};

use super::fonts;
use super::media::{self, Lookup, MediaCache};
use super::theme::Palette;
use crate::model::{AttachmentKind, AttachmentSummary};

const MAX_WIDTH: f32 = 280.0;
const PAD: f32 = 10.0;
const RADIUS: u8 = 14;
/// Picture height when Messenger did not give its size.
const DEFAULT_IMAGE_H: f32 = 140.0;

/// Is `a` shown as a card (a link with somewhere to go)?
pub fn is_card(a: &AttachmentSummary) -> bool {
    a.kind == AttachmentKind::Link && a.url.as_deref().is_some_and(|u| !u.is_empty())
}

/// A card laid out for one width.
pub struct Card {
    pub size: egui::Vec2,
    image_h: f32,
    title: Arc<Galley>,
    description: Option<Arc<Galley>>,
    site: Arc<Galley>,
}

/// The site a link is on: what Messenger calls it, else the link's host (the real
/// one when Facebook's redirect wraps it), without "www.".
pub fn site(a: &AttachmentSummary) -> String {
    if !a.source.trim().is_empty() {
        return a.source.trim().to_string();
    }
    let url = a.url.as_deref().unwrap_or_default();
    let target = unwrap_redirect(url).unwrap_or_else(|| url.to_string());
    host(&target).to_string()
}

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit('@').next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host)
}

/// The link inside Facebook's "l.facebook.com/l.php?u=…" redirect, if it is one.
fn unwrap_redirect(url: &str) -> Option<String> {
    let h = host(url);
    if !matches!(h, "l.facebook.com" | "lm.facebook.com" | "l.messenger.com") {
        return None;
    }
    let query = url.split_once('?')?.1.split('#').next()?;
    let value = query.split('&').find_map(|kv| kv.strip_prefix("u="))?;
    Some(percent_decode(value))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                    None => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Height of the card's picture at `width` (0 without one).
fn image_height(a: &AttachmentSummary, width: f32) -> f32 {
    if a.preview_url.is_none() {
        return 0.0;
    }
    if a.width > 0 && a.height > 0 {
        (width * a.height as f32 / a.width as f32).clamp(90.0, 200.0)
    } else {
        DEFAULT_IMAGE_H
    }
}

fn wrapped(ui: &Ui, s: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(s.replace('\n', " "), TextFormat::simple(font, color));
    job.wrap = TextWrapping {
        max_width: width.max(1.0),
        max_rows: rows,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

/// Lays out the card of `a` for a message `max_w` wide.
pub fn layout(ui: &Ui, a: &AttachmentSummary, max_w: f32, p: &Palette) -> Card {
    let width = MAX_WIDTH.min(max_w).max(160.0);
    let inner = width - 2.0 * PAD;
    let image_h = image_height(a, width);
    let site = site(a);
    let title_text = if a.title.trim().is_empty() {
        a.url.clone().unwrap_or_default()
    } else {
        a.title.clone()
    };
    let title = wrapped(
        ui,
        &title_text,
        FontId::new(14.0, fonts::bold()),
        p.bubble_in_text,
        inner,
        2,
    );
    let description = (!a.description.trim().is_empty()).then(|| {
        wrapped(
            ui,
            &a.description,
            FontId::proportional(12.5),
            p.text_weak,
            inner,
            2,
        )
    });
    let site = wrapped(
        ui,
        &site.to_uppercase(),
        FontId::proportional(11.0),
        p.text_weak,
        inner,
        1,
    );
    let mut h = image_h + PAD + site.size().y + 3.0 + title.size().y + PAD;
    if let Some(d) = &description {
        h += 3.0 + d.size().y;
    }
    Card {
        size: vec2(width, h),
        image_h,
        title,
        description,
        site,
    }
}

/// Paints the card of `a` in `rect`. `hovered`: the pointer is on it.
pub fn paint(
    ui: &Ui,
    rect: Rect,
    card: &Card,
    a: &AttachmentSummary,
    media_cache: &mut MediaCache,
    p: &Palette,
    hovered: bool,
) {
    let painter = ui.painter_at(rect.expand(1.0));
    let fill = if hovered {
        p.bubble_in.gamma_multiply(0.92)
    } else {
        p.bubble_in
    };
    painter.rect_filled(rect, CornerRadius::same(RADIUS), fill);
    if card.image_h > 0.0 {
        let image_rect = Rect::from_min_size(rect.min, vec2(rect.width(), card.image_h));
        let top = CornerRadius {
            nw: RADIUS,
            ne: RADIUS,
            sw: 0,
            se: 0,
        };
        let texture = media::thumb_key(a).and_then(|k| match media_cache.get(&k) {
            Lookup::Ready(t) => Some(t.clone()),
            _ => None,
        });
        match texture {
            Some(t) => {
                // Fill the frame, cropping what overflows.
                let size = t.resolution_vec2();
                let (tw, th) = (size.x.max(1.0), size.y.max(1.0));
                let frame = image_rect.width() / image_rect.height();
                let uv = if tw / th > frame {
                    let d = (1.0 - frame * th / tw) / 2.0;
                    Rect::from_min_max(pos2(d, 0.0), pos2(1.0 - d, 1.0))
                } else {
                    let d = (1.0 - tw / th / frame) / 2.0;
                    Rect::from_min_max(pos2(0.0, d), pos2(1.0, 1.0 - d))
                };
                egui::Image::from_texture(&t)
                    .uv(uv)
                    .corner_radius(top)
                    .paint_at(ui, image_rect);
            }
            None => {
                painter.rect_filled(image_rect, top, p.field_bg);
            }
        }
    }
    let mut y = rect.top() + card.image_h + PAD;
    let x = rect.left() + PAD;
    painter.galley(pos2(x, y), card.site.clone(), p.text_weak);
    y += card.site.size().y + 3.0;
    painter.galley(pos2(x, y), card.title.clone(), p.bubble_in_text);
    if hovered {
        // Underline the first line of the title, like a link.
        let w = card
            .title
            .rows
            .first()
            .map_or(card.title.size().x, |r| r.rect().width());
        let line_y = y + card.title.rows.first().map_or(16.0, |r| r.rect().bottom());
        painter.hline(x..=x + w, line_y, Stroke::new(1.0, p.bubble_in_text));
    }
    y += card.title.size().y;
    if let Some(d) = &card.description {
        painter.galley(pos2(x, y + 3.0), d.clone(), p.text_weak);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(url: &str) -> AttachmentSummary {
        AttachmentSummary::new(AttachmentKind::Link, "A page", Some(url.into()))
    }

    #[test]
    fn site_names() {
        assert_eq!(site(&link("https://www.example.com/a/b?c")), "example.com");
        let wrapped =
            link("https://l.facebook.com/l.php?u=https%3A%2F%2Fwww.rust-lang.org%2Flearn&h=AT0");
        assert_eq!(site(&wrapped), "rust-lang.org");
        let named = AttachmentSummary {
            source: "YouTube".into(),
            ..link("https://youtu.be/x")
        };
        assert_eq!(site(&named), "YouTube");
    }

    #[test]
    fn cards_are_links_with_a_target() {
        assert!(is_card(&link("https://example.com")));
        assert!(!is_card(&AttachmentSummary::new(
            AttachmentKind::Link,
            "x",
            None
        )));
        assert!(!is_card(&AttachmentSummary::new(
            AttachmentKind::File,
            "x",
            Some("https://cdn/f".into())
        )));
    }

    #[test]
    fn picture_height_follows_its_shape() {
        let mut a = link("https://example.com");
        assert_eq!(image_height(&a, 280.0), 0.0);
        a.preview_url = Some("https://cdn/p.jpg".into());
        assert_eq!(image_height(&a, 280.0), DEFAULT_IMAGE_H);
        (a.width, a.height) = (1200, 630);
        assert!((image_height(&a, 280.0) - 147.0).abs() < 0.5);
        (a.width, a.height) = (100, 1000);
        assert_eq!(image_height(&a, 280.0), 200.0);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b%2Fc+d%zz"), "a b/c d%zz");
        assert_eq!(percent_decode("%E1%BB%9F"), "ở");
        assert_eq!(percent_decode("end%2"), "end%2");
    }
}
