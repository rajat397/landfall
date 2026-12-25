//! Draw annotations into a frame's pixels.
//!
//! The Wayland overlay cannot be a user-facing layer on GNOME (no layer-shell
//! in the design's terms), but the model can still be shown what we mean: a
//! border drawn into the frame it receives. Pure and tested pixel by pixel.

use landfall_io::{Annotation, Frame};

/// Thickness of the drawn border, in pixels.
pub const THICKNESS: u32 = 3;

/// Draw the border of every annotation into an RGBA frame.
/// Returns how many were drawn; ones outside the frame are skipped.
pub fn draw(frame: &mut Frame, annotations: &[Annotation], color: [u8; 4]) -> usize {
    let (width, height) = (frame.width, frame.height);
    let mut drawn = 0;
    for note in annotations {
        if note.x >= width || note.y >= height || note.w == 0 || note.h == 0 {
            continue;
        }
        let x0 = note.x;
        let y0 = note.y;
        let x1 = (note.x + note.w).min(width) - 1;
        let y1 = (note.y + note.h).min(height) - 1;
        let t = THICKNESS.min((x1 - x0 + 1) / 2).min((y1 - y0 + 1) / 2).max(1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let on_border = x < x0 + t || x + t > x1 || y < y0 + t || y + t > y1;
                if on_border {
                    put(&mut frame.bytes, width, height, x, y, color);
                }
            }
        }
        drawn += 1;
    }
    drawn
}

/// Crosshair through `(x, y)`: a horizontal and vertical line of the given
/// radius, so a model can read the exact pixel a marker refers to.
pub fn draw_crosshair(frame: &mut Frame, x: u32, y: u32, color: [u8; 4], radius: u32) {
    if x >= frame.width || y >= frame.height {
        return;
    }
    let x0 = x.saturating_sub(radius);
    let x1 = (x + radius).min(frame.width - 1);
    let y0 = y.saturating_sub(radius);
    let y1 = (y + radius).min(frame.height - 1);
    for px in x0..=x1 {
        put(&mut frame.bytes, frame.width, frame.height, px, y, color);
    }
    for py in y0..=y1 {
        put(&mut frame.bytes, frame.width, frame.height, x, py, color);
    }
}

/// Edge ruler: ticks every 100 frame pixels along the top and left edges,
/// so positions in an annotated frame can be read off numerically.
pub fn draw_ruler(frame: &mut Frame, color: [u8; 4]) {
    let tick = 12.min(frame.width).min(frame.height);
    let mut x = 0;
    while x < frame.width {
        for y in 0..tick {
            put(&mut frame.bytes, frame.width, frame.height, x, y, color);
        }
        x += 100;
    }
    let mut y = 0;
    while y < frame.height {
        for px in 0..tick {
            put(&mut frame.bytes, frame.width, frame.height, px, y, color);
        }
        y += 100;
    }
}

/// Nearest-neighbour crop of `size`x`size` frame pixels around `(cx, cy)`,
/// upscaled by `scale`. Coordinates clamp at the edges (replicated), so the
/// output is always exactly `size*scale` square. Used for cursor close-ups:
/// the arrow/hand glyph enlarged enough for a model to identify explicitly.
pub fn crop(frame: &Frame, cx: u32, cy: u32, size: u32, scale: u32) -> Option<Frame> {
    if frame.width == 0 || frame.height == 0 || size == 0 || scale == 0 {
        return None;
    }
    let half = size / 2;
    let out_w = size.checked_mul(scale)?;
    let mut bytes = vec![0u8; (out_w * out_w * 4) as usize];
    for oy in 0..out_w {
        let sy = (cy + oy / scale).saturating_sub(half).min(frame.height - 1);
        for ox in 0..out_w {
            let sx = (cx + ox / scale).saturating_sub(half).min(frame.width - 1);
            let si = ((sy * frame.width + sx) * 4) as usize;
            let di = ((oy * out_w + ox) * 4) as usize;
            bytes[di..di + 4].copy_from_slice(&frame.bytes[si..si + 4]);
        }
    }
    Some(Frame {
        seq: frame.seq,
        width: out_w,
        height: out_w,
        bytes,
        ts_ms: frame.ts_ms,
    })
}

fn put(bytes: &mut [u8], width: u32, height: u32, x: u32, y: u32, color: [u8; 4]) {
    if x >= width || y >= height {
        return;
    }
    let index = ((y * width + x) * 4) as usize;
    if let Some(pixel) = bytes.get_mut(index..index + 4) {
        pixel.copy_from_slice(&color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32) -> Frame {
        Frame {
            seq: 1,
            width,
            height,
            bytes: vec![0; (width * height * 4) as usize],
            ts_ms: 0,
        }
    }

    fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * frame.width + x) * 4) as usize;
        frame.bytes[index..index + 4].try_into().unwrap()
    }

    #[test]
    fn draws_a_border_but_not_the_inside() {
        let mut f = frame(20, 20);
        let red = [255, 0, 0, 255];
        assert_eq!(draw(&mut f, &[Annotation { x: 4, y: 4, w: 10, h: 10, text: String::new() }], red), 1);
        assert_eq!(pixel(&f, 4, 4), red); // corner
        assert_eq!(pixel(&f, 13, 4), red); // top edge
        assert_eq!(pixel(&f, 13, 13), red); // far corner
        assert_eq!(pixel(&f, 9, 9), [0, 0, 0, 0]); // inside untouched
        assert_eq!(pixel(&f, 0, 0), [0, 0, 0, 0]); // outside untouched
    }

    #[test]
    fn clamps_to_the_frame() {
        let mut f = frame(4, 4);
        let red = [1, 2, 3, 255];
        assert_eq!(draw(&mut f, &[Annotation { x: 2, y: 2, w: 100, h: 100, text: String::new() }], red), 1);
        assert_eq!(pixel(&f, 3, 3), red);
    }

    #[test]
    fn skips_annotations_outside_the_frame() {
        let mut f = frame(4, 4);
        let count = draw(&mut f, &[Annotation { x: 9, y: 9, w: 2, h: 2, text: String::new() }], [1, 1, 1, 1]);
        assert_eq!(count, 0);
        assert!(f.bytes.iter().all(|b| *b == 0));
    }

    #[test]
    fn tiny_frames_are_fully_covered() {
        let mut f = frame(2, 2);
        let red = [255, 0, 0, 255];
        draw(&mut f, &[Annotation { x: 0, y: 0, w: 2, h: 2, text: String::new() }], red);
        for y in 0..2 {
            for x in 0..2 {
                assert_eq!(pixel(&f, x, y), red);
            }
        }
    }

    #[test]
    fn crosshair_marks_center_and_arms() {
        let mut f = frame(20, 20);
        let red = [255, 0, 0, 255];
        draw_crosshair(&mut f, 10, 8, red, 3);
        assert_eq!(pixel(&f, 10, 8), red);
        assert_eq!(pixel(&f, 7, 8), red);
        assert_eq!(pixel(&f, 13, 8), red);
        assert_eq!(pixel(&f, 10, 5), red);
        assert_eq!(pixel(&f, 10, 11), red);
        assert_eq!(pixel(&f, 10, 12), [0, 0, 0, 0]);
    }

    #[test]
    fn ruler_ticks_every_100px() {
        let mut f = frame(250, 120);
        let red = [255, 0, 0, 255];
        draw_ruler(&mut f, red);
        assert_eq!(pixel(&f, 0, 0), red);
        assert_eq!(pixel(&f, 100, 5), red);
        assert_eq!(pixel(&f, 200, 11), red);
        assert_eq!(pixel(&f, 150, 5), [0, 0, 0, 0]);
        assert_eq!(pixel(&f, 5, 100), red);
        assert_eq!(pixel(&f, 5, 110), [0, 0, 0, 0]);
    }

    #[test]
    fn crop_upscales_nearest_around_center() {
        let mut f = frame(4, 4);
        // Distinct pixel at (1,1).
        let idx = ((1 * 4 + 1) * 4) as usize;
        f.bytes[idx..idx + 4].copy_from_slice(&[9, 8, 7, 255]);
        let c = crop(&f, 1, 1, 2, 3).expect("crop");
        assert_eq!((c.width, c.height), (6, 6));
        // (1,1) is the center-ish source pixel: its 3x3 block is all [9,8,7,255].
        assert_eq!(pixel(&c, 4, 4), [9, 8, 7, 255]);
        assert_eq!(pixel(&c, 0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn crop_clamps_at_edges() {
        let f = frame(4, 4);
        let c = crop(&f, 0, 0, 96, 2).expect("crop");
        assert_eq!((c.width, c.height), (192, 192));
    }
}
