//! Procedurally drawn application icon (no image assets).
//!
//! The artwork is an original design: a round chat bubble with a short tail
//! at the bottom-left, filled with a diagonal Rust-orange to purple gradient,
//! three white "typing" dots, and an optional red unread badge with a white
//! ring at the top-right.
//!
//! Every shape is a signed distance field in canvas units (0..1, y pointing
//! down; negative inside). Anti-aliasing is analytic: a pixel's coverage is the
//! share of a one-pixel-wide box filter, taken across the edge, that lies
//! inside the shape. One distance evaluation per shape per pixel keeps a
//! 256 px render around a millisecond while edges stay smooth at every size.

/// Bubble body: a circle.
const BUBBLE_CENTER: Vec2 = Vec2::new(0.50, 0.46);
const BUBBLE_RADIUS: f32 = 0.42;

/// Tail: a triangle whose base sits inside the body and whose tip points to
/// the bottom-left.
const TAIL_BASE_OUTER: Vec2 = Vec2::new(0.14, 0.62);
const TAIL_BASE_INNER: Vec2 = Vec2::new(0.40, 0.84);
const TAIL_TIP: Vec2 = Vec2::new(0.12, 0.93);
/// Radius of the rounded tail tip.
const TAIL_TIP_ROUNDING: f32 = 0.016;
/// Width of the fillet where the tail joins the body.
const TAIL_FILLET: f32 = 0.10;

/// Typing dots.
const DOT_Y: f32 = 0.46;
const DOT_XS: [f32; 3] = [0.32, 0.50, 0.68];
const DOT_RADIUS: f32 = 0.055;

/// Unread badge: outer edge of the white ring, and the ring width. The red
/// disc fills what is inside the ring.
const BADGE_CENTER: Vec2 = Vec2::new(0.80, 0.20);
const BADGE_OUTER_RADIUS: f32 = 0.195;
const BADGE_RING: f32 = 0.032;

/// Gradient: share of the bubble's diagonal it spans (the rest is solid end
/// colours) and an easing exponent that keeps the orange end visible longer.
const GRADIENT_SPAN: f32 = 0.85;
const GRADIENT_EASE: f32 = 1.4;
/// Gradient lookup table resolution; entries are interpolated linearly.
const GRADIENT_STEPS: usize = 256;

const ORANGE: [u8; 3] = [0xF7, 0x4C, 0x00];
const PURPLE: [u8; 3] = [0x7B, 0x2F, 0xF7];
const BADGE_RED: [u8; 3] = [0xE4, 0x1E, 0x3F];
const WHITE: [f32; 3] = [1.0, 1.0, 1.0];

/// Returns straight (non-premultiplied) RGBA8 pixels, row-major, len = size*size*4.
pub fn render(size: u32, badge: bool) -> Vec<u8> {
    let n = size as usize;
    let mut pixels = vec![0u8; n * n * 4];
    if n == 0 {
        return pixels;
    }
    let scene = Scene::new(size, badge);
    for (row, line) in pixels.chunks_exact_mut(n * 4).enumerate() {
        let y = (row as f32 + 0.5) * scene.px;
        for (col, out) in line.chunks_exact_mut(4).enumerate() {
            let x = (col as f32 + 0.5) * scene.px;
            out.copy_from_slice(&scene.shade(Vec2::new(x, y)));
        }
    }
    pixels
}

/// Everything that depends on the output size, computed once per render.
struct Scene {
    /// Size of one pixel in canvas units.
    px: f32,
    inv_px: f32,
    /// Tail tip moved inwards so that, once rounded, the tail ends at `TAIL_TIP`.
    tail_core_tip: Vec2,
    /// Outside this box the tail cannot change any pixel, so it is skipped.
    tail_bounds: Bounds,
    /// Dots and ring never get thinner than about one pixel, so they stay
    /// visible at 16 px.
    dot_radius: f32,
    badge: Option<Badge>,
    gradient: Gradient,
}

#[derive(Clone, Copy)]
struct Badge {
    ring_radius: f32,
    red_radius: f32,
    red: [f32; 3],
}

impl Scene {
    fn new(size: u32, badge: bool) -> Self {
        let px = 1.0 / size as f32;
        let ring = BADGE_RING.max(0.75 * px);
        let tip_dir = ((TAIL_TIP - TAIL_BASE_OUTER).normalized()
            + (TAIL_TIP - TAIL_BASE_INNER).normalized())
        .normalized();
        let tail_core_tip = TAIL_TIP - tip_dir * TAIL_TIP_ROUNDING;
        // Beyond this distance from the tail, the smooth union equals the body
        // or is at least half a pixel outside: either way the tail is moot.
        let tail_margin = TAIL_TIP_ROUNDING + 1.25 * TAIL_FILLET + px;
        Scene {
            px,
            inv_px: size as f32,
            tail_core_tip,
            tail_bounds: Bounds::around(
                &[TAIL_BASE_OUTER, TAIL_BASE_INNER, tail_core_tip],
                tail_margin,
            ),
            dot_radius: DOT_RADIUS.max(px),
            badge: badge.then(|| Badge {
                ring_radius: BADGE_OUTER_RADIUS,
                red_radius: BADGE_OUTER_RADIUS - ring,
                red: unit_rgb(BADGE_RED),
            }),
            gradient: Gradient::new(),
        }
    }

    fn coverage(&self, distance: f32) -> f32 {
        (0.5 - distance * self.inv_px).clamp(0.0, 1.0)
    }

    fn shade(&self, p: Vec2) -> [u8; 4] {
        let mut pixel = Premul::default();

        let body = sd_circle(p, BUBBLE_CENTER, BUBBLE_RADIUS);
        let bubble = if self.tail_bounds.contains(p) {
            let tail = sd_triangle(p, TAIL_BASE_OUTER, TAIL_BASE_INNER, self.tail_core_tip)
                - TAIL_TIP_ROUNDING;
            smooth_min(body, tail, TAIL_FILLET)
        } else {
            body
        };
        let bubble = self.coverage(bubble);
        if bubble > 0.0 {
            pixel.over(self.gradient.at(p), bubble);
            if (p.y - DOT_Y).abs() < self.dot_radius + self.px {
                let dots = DOT_XS
                    .iter()
                    .map(|&x| sd_circle(p, Vec2::new(x, DOT_Y), self.dot_radius))
                    .fold(f32::INFINITY, f32::min);
                pixel.over(WHITE, self.coverage(dots));
            }
        }

        if let Some(badge) = self.badge {
            let reach = badge.ring_radius + self.px;
            let offset = p - BADGE_CENTER;
            if offset.x.abs() < reach && offset.y.abs() < reach {
                let d = offset.length();
                pixel.over(WHITE, self.coverage(d - badge.ring_radius));
                pixel.over(badge.red, self.coverage(d - badge.red_radius));
            }
        }

        pixel.to_rgba8()
    }
}

/// Diagonal gradient from orange (top-left) to purple (bottom-right) across
/// the bubble, mixed in linear light so the middle stays vivid. Colours are
/// precomputed into a small table so pixels need no `powf`.
struct Gradient {
    /// sRGB colours (0..1) for evenly spaced positions along the gradient.
    table: Vec<[f32; 3]>,
    start: f32,
    inv_len: f32,
}

impl Gradient {
    fn new() -> Self {
        let from = ORANGE.map(srgb_to_linear);
        let to = PURPLE.map(srgb_to_linear);
        let table = (0..GRADIENT_STEPS)
            .map(|i| {
                let t = (i as f32 / (GRADIENT_STEPS - 1) as f32).powf(GRADIENT_EASE);
                std::array::from_fn(|c| linear_to_srgb(from[c] + (to[c] - from[c]) * t))
            })
            .collect();
        // Project on the (1, 1) diagonal: x + y runs between the body's
        // top-left and bottom-right tangents, shortened to `GRADIENT_SPAN`.
        let reach = GRADIENT_SPAN * BUBBLE_RADIUS * std::f32::consts::SQRT_2;
        let mid = BUBBLE_CENTER.x + BUBBLE_CENTER.y;
        Gradient {
            table,
            start: mid - reach,
            inv_len: 1.0 / (2.0 * reach),
        }
    }

    fn at(&self, p: Vec2) -> [f32; 3] {
        let t = ((p.x + p.y - self.start) * self.inv_len).clamp(0.0, 1.0);
        let pos = t * (GRADIENT_STEPS - 1) as f32;
        let i = (pos as usize).min(GRADIENT_STEPS - 2);
        let f = pos - i as f32;
        let (a, b) = (self.table[i], self.table[i + 1]);
        std::array::from_fn(|c| a[c] + (b[c] - a[c]) * f)
    }
}

/// Premultiplied colour accumulator (sRGB components, 0..1).
#[derive(Clone, Copy, Default)]
struct Premul {
    rgb: [f32; 3],
    a: f32,
}

impl Premul {
    /// Composites `color` with the given coverage over the current value.
    fn over(&mut self, color: [f32; 3], coverage: f32) {
        if coverage <= 0.0 {
            return;
        }
        let keep = 1.0 - coverage;
        for (dst, src) in self.rgb.iter_mut().zip(color) {
            *dst = src * coverage + *dst * keep;
        }
        self.a = coverage + self.a * keep;
    }

    fn to_rgba8(self) -> [u8; 4] {
        let a = to_u8(self.a);
        if a == 0 {
            return [0; 4];
        }
        let inv = 1.0 / self.a;
        let [r, g, b] = self.rgb.map(|c| to_u8(c * inv));
        [r, g, b, a]
    }
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn unit_rgb(c: [u8; 3]) -> [f32; 3] {
    c.map(|v| v as f32 / 255.0)
}

fn srgb_to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn sd_circle(p: Vec2, center: Vec2, radius: f32) -> f32 {
    (p - center).length() - radius
}

/// Exact signed distance to a triangle (after Inigo Quilez).
fn sd_triangle(p: Vec2, p0: Vec2, p1: Vec2, p2: Vec2) -> f32 {
    let (e0, e1, e2) = (p1 - p0, p2 - p1, p0 - p2);
    let (v0, v1, v2) = (p - p0, p - p1, p - p2);
    let closest = |v: Vec2, e: Vec2| v - e * (v.dot(e) / e.dot(e)).clamp(0.0, 1.0);
    let (pq0, pq1, pq2) = (closest(v0, e0), closest(v1, e1), closest(v2, e2));
    let s = (e0.x * e2.y - e0.y * e2.x).signum();
    let dist2 = pq0.dot(pq0).min(pq1.dot(pq1)).min(pq2.dot(pq2));
    let side = (s * v0.cross(e0))
        .min(s * v1.cross(e1))
        .min(s * v2.cross(e2));
    -dist2.sqrt() * side.signum()
}

/// Polynomial smooth minimum: a union of two shapes with a fillet of width `k`.
fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// Axis-aligned box.
struct Bounds {
    min: Vec2,
    max: Vec2,
}

impl Bounds {
    /// The box around `points`, grown by `margin` on every side.
    fn around(points: &[Vec2], margin: f32) -> Self {
        let (mut min, mut max) = (points[0], points[0]);
        for p in points {
            min = Vec2::new(min.x.min(p.x), min.y.min(p.y));
            max = Vec2::new(max.x.max(p.x), max.y.max(p.y));
        }
        let grow = Vec2::new(margin, margin);
        Bounds {
            min: min - grow,
            max: max + grow,
        }
    }

    fn contains(&self, p: Vec2) -> bool {
        (self.min.x..=self.max.x).contains(&p.x) && (self.min.y..=self.max.y).contains(&p.y)
    }
}

#[derive(Clone, Copy, Debug)]
struct Vec2 {
    x: f32,
    y: f32,
}

impl Vec2 {
    const fn new(x: f32, y: f32) -> Self {
        Vec2 { x, y }
    }

    fn dot(self, o: Vec2) -> f32 {
        self.x * o.x + self.y * o.y
    }

    fn cross(self, o: Vec2) -> f32 {
        self.x * o.y - self.y * o.x
    }

    fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    fn normalized(self) -> Vec2 {
        self * (1.0 / self.length())
    }
}

impl std::ops::Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x + o.x, self.y + o.y)
    }
}

impl std::ops::Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x - o.x, self.y - o.y)
    }
}

impl std::ops::Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, k: f32) -> Vec2 {
        Vec2::new(self.x * k, self.y * k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZES: [u32; 5] = [16, 32, 64, 128, 256];

    fn pixel(buf: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    /// The pixel whose centre is closest to the canvas point (u, v).
    fn pixel_at(buf: &[u8], size: u32, u: f32, v: f32) -> [u8; 4] {
        let to_index = |t: f32| ((t * size as f32 - 0.5).round() as u32).min(size - 1);
        pixel(buf, size, to_index(u), to_index(v))
    }

    fn is_reddish([r, g, b, a]: [u8; 4]) -> bool {
        a > 200 && r > 190 && g < 80 && b < 100
    }

    #[test]
    fn buffer_length_matches_size() {
        for size in [0, 1, 2, 16, 32, 48, 64, 256] {
            for badge in [false, true] {
                assert_eq!(
                    render(size, badge).len(),
                    (size * size * 4) as usize,
                    "size {size}"
                );
            }
        }
    }

    #[test]
    fn corners_are_transparent() {
        for size in SIZES {
            for badge in [false, true] {
                let buf = render(size, badge);
                let last = size - 1;
                for (x, y) in [(0, 0), (last, 0), (0, last), (last, last)] {
                    assert_eq!(
                        pixel(&buf, size, x, y),
                        [0, 0, 0, 0],
                        "size {size}, badge {badge}, corner ({x}, {y})"
                    );
                }
            }
        }
    }

    #[test]
    fn dot_centres_are_opaque_white() {
        for size in [32, 64, 128, 256] {
            let buf = render(size, false);
            for x in DOT_XS {
                let [r, g, b, a] = pixel_at(&buf, size, x, DOT_Y);
                assert_eq!(a, 255, "size {size}, dot {x}");
                assert!(
                    r > 240 && g > 240 && b > 240,
                    "size {size}, dot {x}: {r} {g} {b}"
                );
            }
        }
    }

    #[test]
    fn bubble_is_opaque_gradient() {
        let buf = render(64, false);
        let top_left = pixel_at(&buf, 64, 0.30, 0.20);
        let bottom_right = pixel_at(&buf, 64, 0.72, 0.72);
        assert_eq!(top_left[3], 255);
        assert_eq!(bottom_right[3], 255);
        // Orange at the top-left, purple at the bottom-right.
        assert!(top_left[0] > top_left[2], "{top_left:?}");
        assert!(bottom_right[2] > bottom_right[0], "{bottom_right:?}");
    }

    #[test]
    fn badge_is_red_only_when_requested() {
        for size in SIZES {
            let on = pixel_at(&render(size, true), size, BADGE_CENTER.x, BADGE_CENTER.y);
            let off = pixel_at(&render(size, false), size, BADGE_CENTER.x, BADGE_CENTER.y);
            assert!(is_reddish(on), "size {size}: badge pixel {on:?}");
            assert!(!is_reddish(off), "size {size}: no-badge pixel {off:?}");
        }
    }

    #[test]
    fn badge_only_changes_its_own_area() {
        let size = 64;
        let (on, off) = (render(size, true), render(size, false));
        let margin = BADGE_OUTER_RADIUS + 1.5 / size as f32;
        for y in 0..size {
            for x in 0..size {
                let p = Vec2::new(
                    (x as f32 + 0.5) / size as f32,
                    (y as f32 + 0.5) / size as f32,
                );
                if (p - BADGE_CENTER).length() > margin {
                    assert_eq!(
                        pixel(&on, size, x, y),
                        pixel(&off, size, x, y),
                        "({x}, {y})"
                    );
                }
            }
        }
    }

    #[test]
    fn edges_are_anti_aliased() {
        // Along a row crossing the bubble's left edge there must be at least
        // one partially transparent pixel between empty and opaque.
        let size = 256;
        let buf = render(size, false);
        let row = (BUBBLE_CENTER.y * size as f32) as u32;
        let alphas: Vec<u8> = (0..size / 2)
            .map(|x| pixel(&buf, size, x, row)[3])
            .collect();
        assert!(alphas.iter().any(|&a| a > 0 && a < 255), "{alphas:?}");
    }
}
