//! Private-mode proof: capturing window A must never return window B's pixels,
//! even when B is stacked exactly on top of A.
//! Ignored by default: needs an X display.
//! Run: `DISPLAY=:0 cargo test -p landfall-platform --test window_live -- --ignored`

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    ConnectionExt as _, CreateWindowAux, WindowClass,
};

const BLUE: u32 = 0x0000ff;
const RED: u32 = 0xff0000;

fn make_window(
    conn: &impl Connection,
    root: u32,
    x: i16,
    y: i16,
    color: u32,
) -> u32 {
    let id = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(color).override_redirect(1);
    conn.create_window(0, id, root, x, y, 100, 100, 0, WindowClass::INPUT_OUTPUT, 0, &aux)
        .unwrap();
    conn.map_window(id).unwrap();
    id
}

#[test]
#[ignore = "needs an X display"]
fn captures_only_the_target_window() {
    let (conn, root) = landfall_platform::window::connect().expect("connect");
    let target = make_window(&conn, root, 10, 10, BLUE);
    // The sentinel is red and exactly covers the target.
    let sentinel = make_window(&conn, root, 10, 10, RED);
    conn.flush().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(400));

    let frame = landfall_platform::window::capture(&conn, target, 1).expect("capture");
    assert_eq!(frame.bytes.len(), 100 * 100 * 4);
    // X11 ZPixmap is BGRX: blue = [255,0,0], red = [0,0,255].
    let red_pixels = frame
        .bytes
        .chunks_exact(4)
        .filter(|p| p[2] > 200 && p[0] < 50)
        .count();
    assert_eq!(red_pixels, 0, "the sentinel window leaked into the capture");
    let blue_pixels = frame.bytes.chunks_exact(4).filter(|p| p[0] > 200).count();
    assert!(blue_pixels > 9000, "expected the target's own pixels, got {blue_pixels}");

    conn.destroy_window(target).unwrap();
    conn.destroy_window(sentinel).unwrap();
    conn.flush().unwrap();
}
