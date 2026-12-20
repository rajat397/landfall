//! Live X11 capture. Ignored by default: it needs a display.
//! Run: `DISPLAY=:0 cargo test -p landfall-platform --test x11_live -- --ignored`

use landfall_io::Capture;

#[test]
#[ignore = "needs an X display"]
fn captures_a_frame_from_the_display() {
    let mut capture = landfall_platform::x11::X11::connect().expect("connect to the display");
    let frame = capture.next_frame().expect("capture").expect("a frame");
    assert!(frame.width > 0 && frame.height > 0);
    // Four bytes per pixel for the supported depths.
    assert_eq!(frame.bytes.len(), frame.width as usize * frame.height as usize * 4);
    assert!(frame.seq >= 1);
}

#[test]
#[ignore = "needs an X display"]
fn successive_frames_advance_the_sequence() {
    let mut capture = landfall_platform::x11::X11::connect().expect("connect to the display");
    let first = capture.next_frame().expect("capture").expect("a frame").seq;
    let second = capture.next_frame().expect("capture").expect("a frame").seq;
    assert!(second > first);
}
