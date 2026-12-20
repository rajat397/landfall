//! Live Wayland capture. Ignored by default: it needs a Wayland session and
//! (the first time) portal consent.
//! Run: `cargo test -p landfall-platform --test wayland_live -- --ignored`

use landfall_io::Capture;

#[test]
#[ignore = "needs a Wayland session and portal consent"]
fn captures_a_non_black_frame_from_the_portal() {
    let mut capture = landfall_platform::wayland::WaylandCapture::connect().expect("connect");
    let frame = capture.next_frame().expect("capture").expect("a frame");
    assert!(frame.width > 0 && frame.height > 0);
    assert_eq!(frame.bytes.len(), frame.width as usize * frame.height as usize * 4);
    assert!(frame.bytes.iter().any(|b| *b != 0), "the frame must not be all black");
}
