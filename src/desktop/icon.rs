//! The tray icon, drawn in code: a chat bubble in the app's accent colour, with
//! a red dot when there are unread chats.

/// The bubble's blue (the UI's light-theme accent).
const BUBBLE: [u8; 3] = [0x0A, 0x7C, 0xFF];
const DOT: [u8; 3] = [0xF0, 0x2D, 0x3A];

/// A square RGBA8 image (not premultiplied), `size` pixels wide.
pub fn rgba(size: u32, unread: bool) -> Vec<u8> {
    let n = size as usize;
    let mut out = vec![0u8; n * n * 4];
    // 4×4 samples per pixel for smooth edges.
    const SS: usize = 4;
    for y in 0..n {
        for x in 0..n {
            let mut cover = [0.0f32; 4]; // bubble, chat dots, red dot, red dot ring
            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (x as f32 + (sx as f32 + 0.5) / SS as f32) / n as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / SS as f32) / n as f32;
                    if in_bubble(u, v) {
                        cover[0] += 1.0;
                    }
                    if in_chat_dots(u, v) {
                        cover[1] += 1.0;
                    }
                    if unread {
                        let d = ((u - 0.80).powi(2) + (v - 0.20).powi(2)).sqrt();
                        if d < 0.20 {
                            cover[2] += 1.0;
                        } else if d < 0.27 {
                            cover[3] += 1.0;
                        }
                    }
                }
            }
            let total = (SS * SS) as f32;
            let [bubble, dots, dot, ring] = cover.map(|c| c / total);
            // Paint back to front: bubble, white chat dots, a clear ring
            // around the red dot (so it stands out), the red dot.
            let mut px = [0.0f32; 4];
            blend(&mut px, BUBBLE, bubble);
            blend(&mut px, [255, 255, 255], dots.min(bubble));
            if ring > 0.0 {
                px[3] *= 1.0 - ring;
            }
            blend(&mut px, DOT, dot);
            let i = (y * n + x) * 4;
            for c in 0..3 {
                out[i + c] = (px[c] * 255.0).round() as u8;
            }
            out[i + 3] = (px[3] * 255.0).round() as u8;
        }
    }
    out
}

/// Source-over blend of an opaque colour with coverage `a` onto `px`
/// (straight alpha).
fn blend(px: &mut [f32; 4], rgb: [u8; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let out_a = a + px[3] * (1.0 - a);
    for c in 0..3 {
        let src = rgb[c] as f32 / 255.0;
        px[c] = (src * a + px[c] * px[3] * (1.0 - a)) / out_a;
    }
    px[3] = out_a;
}

/// A round bubble with a tail at the bottom left.
fn in_bubble(u: f32, v: f32) -> bool {
    let (cx, cy, r) = (0.5, 0.47, 0.42);
    if (u - cx).powi(2) + (v - cy).powi(2) <= r * r {
        return true;
    }
    // Tail: a triangle from the circle's lower left to the corner.
    let (ax, ay, bx, by, px, py) = (0.16, 0.66, 0.40, 0.86, 0.10, 0.96);
    let s = |x1: f32, y1: f32, x2: f32, y2: f32| (u - x2) * (y1 - y2) - (x1 - x2) * (v - y2);
    let d1 = s(ax, ay, bx, by);
    let d2 = s(bx, by, px, py);
    let d3 = s(px, py, ax, ay);
    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(neg && pos)
}

/// Three dots across the middle of the bubble.
fn in_chat_dots(u: f32, v: f32) -> bool {
    [0.30, 0.5, 0.70]
        .iter()
        .any(|cx| (u - cx).powi(2) + (v - 0.47).powi(2) <= 0.065 * 0.065)
}

/// ARGB32 in network byte order, as StatusNotifierItem wants.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn argb(size: u32, unread: bool) -> Vec<u8> {
    let mut px = rgba(size, unread);
    for p in px.chunks_exact_mut(4) {
        p.rotate_right(1);
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(img: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [img[i], img[i + 1], img[i + 2], img[i + 3]]
    }

    #[test]
    fn bubble_corners_and_dot() {
        let size = 32;
        let plain = rgba(size, false);
        assert_eq!(plain.len(), 32 * 32 * 4);
        // Corners are clear, the bubble's edge is blue, the middle dot white.
        assert_eq!(at(&plain, size, 31, 31)[3], 0);
        assert_eq!(at(&plain, size, 31, 0)[3], 0);
        assert_eq!(at(&plain, size, 16, 4), [0x0A, 0x7C, 0xFF, 255]);
        assert_eq!(at(&plain, size, 16, 15), [255, 255, 255, 255]);
        // The unread version has the red dot top right.
        let unread = rgba(size, true);
        assert_eq!(at(&unread, size, 26, 6), [0xF0, 0x2D, 0x3A, 255]);
        assert_eq!(at(&unread, size, 31, 31)[3], 0);
    }
}
