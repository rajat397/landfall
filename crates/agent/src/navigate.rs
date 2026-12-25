//! Closed-loop pointer calibration.
//!
//! A commanded pointer position and the position the compositor actually
//! renders are not the same thing: virtual-pointer motion goes through
//! libinput acceleration and output scaling, so blind moves land off
//! target. This module measures the *rendered* cursor from frame pixels
//! (the glyph itself, embedded in the frame) and computes the next command
//! that should land it on target. Iterating move → measure → correct
//! converges whenever the transform is monotonic, and fails honestly when
//! the pointer does not move at all.

use landfall_io::Frame;

/// Smallest changed-pixel cluster treated as a cursor glyph. Real arrow/
/// hand glyphs are a few hundred pixels; text caret blink and clock
/// digits are far smaller or far larger.
const MIN_GLYPH_PIXELS: usize = 4;
/// Largest cluster still plausibly a glyph (plus a few anti-aliased edges).
const MAX_GLYPH_PIXELS: usize = 5000;
/// Per-channel difference above which a pixel counts as changed.
const DIFF_THRESHOLD: i32 = 16;

/// Locate the rendered cursor hotspot in `after`, given the frame from
/// before the move. The cursor glyph appears/disappears between frames;
/// the changed-pixel cluster nearest `expected` (frame coordinates) is
/// the new glyph, and its topmost row is the hotspot (arrow tip / finger
/// tip). Returns `None` when nothing glyph-like moved near `expected`.
pub fn detect_cursor(
    before: &Frame,
    after: &Frame,
    expected: (i32, i32),
    search_radius: i32,
) -> Option<(i32, i32)> {
    if before.width == 0 || before.width != after.width || before.height != after.height {
        return None;
    }
    let (w, h) = (before.width as usize, before.height as usize);
    let mut changed: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let (a, b) = (&before.bytes[i..i + 4], &after.bytes[i..i + 4]);
            if a.iter().zip(b.iter()).any(|(p, q)| (*p as i32 - *q as i32).abs() > DIFF_THRESHOLD) {
                changed.insert((x as u32, y as u32));
            }
        }
    }
    if changed.is_empty() {
        return None;
    }
    let mut best: Option<(i64, (i32, i32))> = None;
    while let Some(&start) = changed.iter().next() {
        // Flood-fill one connected component (4-neighbour).
        let mut stack = vec![start];
        changed.remove(&start);
        let mut pixels: Vec<(u32, u32)> = Vec::new();
        while let Some((x, y)) = stack.pop() {
            pixels.push((x, y));
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if changed.remove(&(nx, ny)) {
                    stack.push((nx, ny));
                }
            }
        }
        if !(MIN_GLYPH_PIXELS..=MAX_GLYPH_PIXELS).contains(&pixels.len()) {
            continue;
        }
        // Cursor glyphs are compact (arrow ~12x19, hand ~18x22). Wide or
        // tall changed regions are text/UI updates, not the cursor; live
        // desktops false-positive on those constantly (terminal output,
        // tab badges), so reject anything glyph-implausible.
        let min_x = pixels.iter().map(|p| p.0).min().unwrap();
        let max_x = pixels.iter().map(|p| p.0).max().unwrap();
        let min_y0 = pixels.iter().map(|p| p.1).min().unwrap();
        let max_y = pixels.iter().map(|p| p.1).max().unwrap();
        if max_x - min_x + 1 > 48 || max_y - min_y0 + 1 > 48 {
            continue;
        }
        let min_y = pixels.iter().map(|p| p.1).min().unwrap();
        let top: Vec<u32> = pixels.iter().filter(|p| p.1 <= min_y + 1).map(|p| p.0).collect();
        let hx = (top.iter().sum::<u32>() / top.len().max(1) as u32) as i32;
        let hy = min_y as i32;
        let dx = hx - expected.0;
        let dy = hy - expected.1;
        let dist = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
        if dist > (search_radius as i64) * (search_radius as i64) {
            continue;
        }
        if best.as_ref().is_none_or(|(bd, _)| dist < *bd) {
            best = Some((dist, (hx, hy)));
        }
    }
    best.map(|(_, p)| p)
}

/// Per-axis secant gain: rendered delta per commanded delta between the
/// last two moves, clamped to a sane band. Pointer acceleration makes
/// this differ wildly from 1.0 (measured 1.5-2.9x under GNOME), and a
/// plain integral correction overshoots whenever gain exceeds ~2.
pub fn secant_gain(
    prev_commanded: (i32, i32),
    prev_detected: (i32, i32),
    commanded: (i32, i32),
    detected: (i32, i32),
) -> (f64, f64) {
    let axis = |dc: i32, dr: i32| -> f64 {
        if dc.abs() < 8 {
            1.0
        } else {
            (dr as f64 / dc as f64).clamp(0.3, 3.0)
        }
    };
    (
        axis(commanded.0 - prev_commanded.0, detected.0 - prev_detected.0),
        axis(commanded.1 - prev_commanded.1, detected.1 - prev_detected.1),
    )
}

/// Next command with gain compensation: shift by error/gain per axis.
pub fn next_command_with_gain(
    commanded: (i32, i32),
    detected: (i32, i32),
    target: (i32, i32),
    gain: (f64, f64),
) -> (i32, i32) {
    (
        commanded.0 + ((target.0 - detected.0) as f64 / gain.0).round() as i32,
        commanded.1 + ((target.1 - detected.1) as f64 / gain.1).round() as i32,
    )
}

/// Next commanded position given where the cursor actually rendered.
/// Same coordinate space for all three points (frame or input — the
/// caller converts). Integral correction: shift the command by the
/// observed error; converges under any monotonic per-axis transform.
pub fn next_command(commanded: (i32, i32), detected: (i32, i32), target: (i32, i32)) -> (i32, i32) {
    (
        commanded.0 + (target.0 - detected.0),
        commanded.1 + (target.1 - detected.1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_with_blob(w: u32, h: u32, blob: Option<(u32, u32)>) -> Frame {
        let mut bytes = vec![0u8; (w * h * 4) as usize];
        if let Some((bx, by)) = blob {
            for i in 0..6 {
                let idx = (((by + i) * w + bx) * 4) as usize;
                bytes[idx..idx + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        Frame { seq: 1, width: w, height: h, bytes, ts_ms: 0 }
    }

    #[test]
    fn detects_the_new_glyph_position() {
        let before = frame_with_blob(200, 200, Some((20, 20)));
        let after = frame_with_blob(200, 200, Some((60, 60)));
        assert_eq!(detect_cursor(&before, &after, (100, 100), 400), Some((60, 60)));
    }

    #[test]
    fn identical_frames_detect_nothing() {
        let before = frame_with_blob(200, 200, Some((20, 20)));
        let after = frame_with_blob(200, 200, Some((20, 20)));
        assert_eq!(detect_cursor(&before, &after, (20, 20), 400), None);
    }

    #[test]
    fn picks_the_cluster_nearest_the_expected_position() {
        // Old glyph at (90,90) disappears, new one appears at (30,30):
        // both are changed clusters; expected (35,35) must win the new one.
        let before = frame_with_blob(200, 200, Some((90, 90)));
        let after = frame_with_blob(200, 200, Some((30, 30)));
        assert_eq!(detect_cursor(&before, &after, (35, 35), 400), Some((30, 30)));
    }

    #[test]
    fn secant_gain_estimates_accel_from_last_move() {
        // Live-measured shape: cmd delta (340,-178) rendered (698,-510).
        let g = secant_gain((1410, 385), (1070, 563), (1750, 207), (1768, 53));
        assert!((g.0 - 2.05).abs() < 0.01, "{g:?}");
        assert!((g.1 - 2.87).abs() < 0.01, "{g:?}");
        assert_eq!(
            next_command_with_gain((1750, 207), (1768, 53), (1410, 385), g),
            (1576, 323)
        );
    }

    #[test]
    fn secant_gain_defaults_to_one_without_a_baseline_move() {
        let g = secant_gain((100, 100), (90, 90), (104, 102), (95, 95));
        assert_eq!(g, (1.0, 1.0)); // deltas < 8px: no reliable estimate
    }

    #[test]
    fn wide_ui_diffs_are_not_mistaken_for_the_cursor() {
        // A 100px-wide text-line change near the expected point must not
        // be reported as the cursor glyph.
        let before = frame_with_blob(200, 200, None);
        let mut after = frame_with_blob(200, 200, None);
        for x in 40..140 {
            let idx = ((100 * 200 + x) * 4) as usize;
            after.bytes[idx..idx + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
        assert_eq!(detect_cursor(&before, &after, (90, 100), 400), None);
    }

    #[test]
    fn correction_shifts_by_the_observed_error() {
        assert_eq!(next_command((100, 100), (60, 60), (100, 100)), (140, 140));
        assert_eq!(next_command((140, 140), (80, 80), (100, 100)), (160, 160));
    }
}
