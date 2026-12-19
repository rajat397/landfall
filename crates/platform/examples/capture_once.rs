//! Capture one Wayland frame and report its size and checksum.
//! Run: `cargo run --example capture_once` (the portal asks for consent first).

use landfall_io::Capture;
use landfall_platform::wayland::WaylandCapture;

fn main() {
    let mut capture = match WaylandCapture::connect() {
        Ok(capture) => capture,
        Err(err) => {
            eprintln!("capture: connect failed: {err:?}");
            std::process::exit(1);
        }
    };
    match capture.next_frame() {
        Ok(Some(frame)) => {
            let checksum: u64 = frame.bytes.iter().map(|b| u64::from(*b)).sum();
            let non_black = frame.bytes.chunks(4).filter(|p| p[0..3].iter().any(|b| *b != 0)).count();
            println!(
                "capture: {}x{} bytes={} checksum={} non_black_pixels={}",
                frame.width, frame.height, frame.bytes.len(), checksum, non_black
            );
        }
        Ok(None) => eprintln!("capture: stream ended"),
        Err(err) => {
            eprintln!("capture: frame failed: {err:?}");
            std::process::exit(1);
        }
    }
}
