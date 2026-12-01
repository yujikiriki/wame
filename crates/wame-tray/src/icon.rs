//! Menu-bar template glyph (FR-032).
//!
//! [`glyph`] returns a 36×36 RGBA speech bubble. Every red, green and blue
//! byte is black (0). The mark lives in the alpha channel so macOS can draw
//! the image as a template on light and dark menu bars.

/// A 36×36 black speech-bubble template, packed as `R, G, B, A`.
///
/// The buffer is `36 * 36 * 4` bytes. Opaque pixels (alpha 255) form the
/// bubble and its tail; every other pixel is fully transparent. The function
/// is pure: no I/O, no clock, no process state.
pub fn glyph() -> Vec<u8> {
    const SIZE: usize = 36;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            if covered(x as i32, y as i32) {
                rgba[(y * SIZE + x) * 4 + 3] = 255;
            }
        }
    }
    rgba
}

/// Inclusive pixel bounds of the bubble body, and its corner radius.
const BODY_LEFT: i32 = 4;
const BODY_TOP: i32 = 2;
const BODY_RIGHT: i32 = 31;
const BODY_BOTTOM: i32 = 22;
const BODY_RADIUS: i32 = 6;

/// Tail triangle. The base sits inside the body; the tip points down-left.
const TAIL_A: (i32, i32) = (8, 18);
const TAIL_B: (i32, i32) = (17, 18);
const TAIL_C: (i32, i32) = (9, 33);

/// Whether pixel `(x, y)` lies in the speech bubble.
fn covered(x: i32, y: i32) -> bool {
    in_body(x, y) || in_tail(x, y)
}

fn in_body(x: i32, y: i32) -> bool {
    if !(BODY_LEFT..=BODY_RIGHT).contains(&x) || !(BODY_TOP..=BODY_BOTTOM).contains(&y) {
        return false;
    }
    let inner_x = (BODY_LEFT + BODY_RADIUS..=BODY_RIGHT - BODY_RADIUS).contains(&x);
    let inner_y = (BODY_TOP + BODY_RADIUS..=BODY_BOTTOM - BODY_RADIUS).contains(&y);
    if inner_x || inner_y {
        return true;
    }
    let cx = if x < BODY_LEFT + BODY_RADIUS {
        BODY_LEFT + BODY_RADIUS
    } else {
        BODY_RIGHT - BODY_RADIUS
    };
    let cy = if y < BODY_TOP + BODY_RADIUS {
        BODY_TOP + BODY_RADIUS
    } else {
        BODY_BOTTOM - BODY_RADIUS
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= BODY_RADIUS * BODY_RADIUS
}

fn in_tail(x: i32, y: i32) -> bool {
    let (ax, ay) = TAIL_A;
    let (bx, by) = TAIL_B;
    let (cx, cy) = TAIL_C;
    let ab = cross(bx - ax, by - ay, x - ax, y - ay);
    let bc = cross(cx - bx, cy - by, x - bx, y - by);
    let ca = cross(ax - cx, ay - cy, x - cx, y - cy);
    (ab >= 0 && bc >= 0 && ca >= 0) || (ab <= 0 && bc <= 0 && ca <= 0)
}

fn cross(ax: i32, ay: i32, bx: i32, by: i32) -> i32 {
    ax * by - ay * bx
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: usize = 36;
    const PIXELS: usize = SIDE * SIDE;
    const RGBA_LEN: usize = PIXELS * 4;

    #[test]
    fn glyph_length_is_36_square_rgba() {
        assert_eq!(RGBA_LEN, 5184);
        assert_eq!(glyph().len(), 5184);
    }

    #[test]
    fn glyph_rgb_bytes_are_black() {
        let buf = glyph();
        assert_eq!(buf.len(), RGBA_LEN);
        for pixel in buf.as_chunks::<4>().0 {
            assert_eq!(
                &pixel[..3],
                &[0, 0, 0],
                "a template image carries its mark in alpha only"
            );
        }
    }

    #[test]
    fn glyph_alpha_covers_more_than_10_and_less_than_90_percent() {
        let buf = glyph();
        let covered = buf
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] > 0)
            .count();
        assert!(
            covered * 100 > PIXELS * 10,
            "alpha covers {covered}/{PIXELS} pixels; need more than 10%"
        );
        assert!(
            covered * 100 < PIXELS * 90,
            "alpha covers {covered}/{PIXELS} pixels; need less than 90%"
        );
    }
}
