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
}
