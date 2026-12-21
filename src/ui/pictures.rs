//! Profile pictures for avatars.
//!
//! Avatars are drawn in many places, most of them free functions with no access to
//! the [`MediaCache`]. They ask this book instead ([`get`]), which lives in the egui
//! context. Once a frame, [`sync`] looks the wanted pictures up in the cache (which
//! fetches them through the backend like any other image) and keeps the ready ones.
//! The book holds its own handles, so a picture stays valid even if the cache drops
//! it; pictures not drawn for a while are let go.

use std::collections::{HashMap, HashSet};

use egui::{Color32, Mesh, Pos2, Shape, TextureHandle, TextureId, Vec2, pos2, vec2};

use super::media::{Lookup, MediaCache};
use crate::model::{ImageKey, MediaSource};

/// Pictures are decoded at this size: sharp for a 36 pt avatar on a 2x screen.
pub const SIDE: u32 = 128;
/// A picture not drawn for this many frames is let go.
const KEEP_FRAMES: u64 = 600;

#[derive(Clone, Default)]
struct Book {
    frame: u64,
    /// Ready pictures and the frame they were last drawn in.
    ready: HashMap<String, (TextureHandle, u64)>,
    /// Asked for this frame, not ready yet.
    wanted: HashSet<String>,
}

fn book_id() -> egui::Id {
    egui::Id::unique("profile-pictures")
}

/// The cache key of a profile picture.
pub fn key(url: &str) -> ImageKey {
    ImageKey {
        source: MediaSource::Url(url.to_string()),
        max_side: SIDE,
    }
}

/// The picture at `url`, if it is loaded. Otherwise it is asked for, and the caller
/// draws initials meanwhile.
pub fn get(ctx: &egui::Context, url: Option<&str>) -> Option<Picture> {
    let url = url.filter(|u| !u.is_empty())?;
    ctx.data_mut(|d| {
        let book = d.get_temp_mut_or_default::<Book>(book_id());
        let frame = book.frame;
        match book.ready.get_mut(url) {
            Some((tex, used)) => {
                *used = frame;
                Some(Picture::of(tex))
            }
            None => {
                book.wanted.insert(url.to_string());
                None
            }
        }
    })
}

/// Once a frame, after drawing: fetch what was asked for, let old pictures go.
pub fn sync(ctx: &egui::Context, media: &mut MediaCache) {
    let mut book = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Book>(book_id())));
    let frame = book.frame;
    let mut added = false;
    for url in std::mem::take(&mut book.wanted) {
        if let Lookup::Ready(tex) = media.get(&key(&url)) {
            book.ready.insert(url, (tex.clone(), frame));
            added = true;
        }
    }
    book.ready
        .retain(|_, (_, used)| frame.saturating_sub(*used) <= KEEP_FRAMES);
    book.frame += 1;
    ctx.data_mut(|d| d.insert_temp(book_id(), book));
    if added {
        ctx.request_repaint();
    }
}

/// A loaded picture: its texture and size in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    pub id: TextureId,
    pub size: Vec2,
}

impl Picture {
    fn of(tex: &TextureHandle) -> Self {
        let [w, h] = tex.resolution();
        Self {
            id: tex.id(),
            size: vec2(w as f32, h as f32),
        }
    }

    /// The picture as a disc of `radius` at `center`, cropped to its middle square,
    /// with a soft edge one pixel wide.
    pub fn disc(&self, center: Pos2, radius: f32) -> Shape {
        Shape::mesh(disc_mesh(self.id, self.size, center, radius))
    }
}

/// The UV rectangle of the middle square of an image `size` (min, max).
fn square_uv(size: Vec2) -> (Pos2, Pos2) {
    if size.x <= 0.0 || size.y <= 0.0 {
        return (pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    if size.x > size.y {
        let w = size.y / size.x;
        let x = (1.0 - w) / 2.0;
        (pos2(x, 0.0), pos2(x + w, 1.0))
    } else {
        let h = size.x / size.y;
        let y = (1.0 - h) / 2.0;
        (pos2(0.0, y), pos2(1.0, y + h))
    }
}

fn disc_mesh(tex: TextureId, size: Vec2, center: Pos2, radius: f32) -> Mesh {
    let (uv_min, uv_max) = square_uv(size);
    let uv_center = pos2((uv_min.x + uv_max.x) / 2.0, (uv_min.y + uv_max.y) / 2.0);
    let uv_half = vec2((uv_max.x - uv_min.x) / 2.0, (uv_max.y - uv_min.y) / 2.0);
    let segments = ((radius * 2.5) as u32).clamp(24, 96);
    // A fan to `inner`, then a ring fading from opaque to clear over the last pixel.
    let feather = 1.0;
    let inner = (radius - feather / 2.0).max(0.5);
    let outer = radius + feather / 2.0;
    let mut mesh = Mesh::with_texture(tex);
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: uv_center,
        color: Color32::WHITE,
    });
    for i in 0..segments {
        let a = std::f32::consts::TAU * i as f32 / segments as f32;
        let dir = vec2(a.cos(), a.sin());
        for (r, color) in [(inner, Color32::WHITE), (outer, Color32::TRANSPARENT)] {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: center + dir * r,
                uv: uv_center + dir * (r.min(radius) / radius) * uv_half,
                color,
            });
        }
    }
    for i in 0..segments {
        let j = (i + 1) % segments;
        let (in_i, out_i) = (1 + 2 * i, 2 + 2 * i);
        let (in_j, out_j) = (1 + 2 * j, 2 + 2 * j);
        mesh.add_triangle(0, in_i, in_j);
        mesh.add_triangle(in_i, out_i, out_j);
        mesh.add_triangle(in_i, out_j, in_j);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_uv_crops_the_middle() {
        assert_eq!(
            square_uv(vec2(100.0, 100.0)),
            (pos2(0.0, 0.0), pos2(1.0, 1.0))
        );
        let (a, b) = square_uv(vec2(200.0, 100.0));
        assert_eq!((a.x, b.x, a.y, b.y), (0.25, 0.75, 0.0, 1.0));
        let (a, b) = square_uv(vec2(100.0, 400.0));
        assert_eq!((a.x, b.x, a.y, b.y), (0.0, 1.0, 0.375, 0.625));
        assert_eq!(square_uv(vec2(0.0, 5.0)), (pos2(0.0, 0.0), pos2(1.0, 1.0)));
    }

    #[test]
    fn disc_stays_inside_its_circle_and_texture() {
        let c = pos2(50.0, 50.0);
        let m = disc_mesh(TextureId::default(), vec2(300.0, 200.0), c, 20.0);
        assert!(m.is_valid());
        for v in &m.vertices {
            assert!((v.pos - c).length() <= 20.5 + 1e-3);
            assert!((0.0..=1.0).contains(&v.uv.x) && (0.0..=1.0).contains(&v.uv.y));
        }
        // Every opaque vertex but the centre is on the inner ring.
        let opaque = m
            .vertices
            .iter()
            .filter(|v| v.color == Color32::WHITE)
            .count();
        assert_eq!(opaque * 2 - 1, m.vertices.len());
    }

    #[test]
    fn book_asks_then_keeps_ready_pictures() {
        let ctx = egui::Context::default();
        let mut media = MediaCache::default();
        assert_eq!(get(&ctx, Some("https://pic/1")), None);
        assert_eq!(get(&ctx, None), None);
        assert_eq!(get(&ctx, Some("")), None);
        sync(&ctx, &mut media);
        assert_eq!(media.take_requests(), vec![key("https://pic/1")]);
        let img = crate::model::DecodedImage {
            width: 2,
            height: 2,
            rgba: vec![255u8; 16].into(),
        };
        media.insert(&ctx, key("https://pic/1"), Ok(img));
        assert_eq!(get(&ctx, Some("https://pic/1")), None);
        sync(&ctx, &mut media);
        let pic = get(&ctx, Some("https://pic/1")).expect("ready");
        assert_eq!(pic.size, vec2(2.0, 2.0));
        // Not drawn for a long time: let go.
        for _ in 0..=KEEP_FRAMES + 1 {
            sync(&ctx, &mut media);
        }
        let book = ctx.data_mut(|d| d.get_temp::<Book>(book_id())).unwrap();
        assert!(book.ready.is_empty());
    }
}
