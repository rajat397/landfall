//! Window-scoped capture on X11.
//!
//! Reads one window's own drawable, so pixels of other windows stacked above
//! it are never returned. That is the property private mode needs, and
//! `tests/window_live.rs` checks it with an overlapping sentinel window.

use landfall_io::{Frame, IoError, IoResult};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, Window};
use x11rb::rust_connection::RustConnection;

/// Connect and return the root window.
pub fn connect() -> IoResult<(RustConnection, Window)> {
    let (conn, screen) = x11rb::connect(None).map_err(other)?;
    let root = conn.setup().roots[screen].root;
    Ok((conn, root))
}

/// Capture exactly this window's pixels.
pub fn capture(conn: &RustConnection, window: Window, seq: u64) -> IoResult<Frame> {
    let geometry = conn.get_geometry(window).map_err(other)?.reply().map_err(other)?;
    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, window, 0, 0, geometry.width, geometry.height, !0)
        .map_err(other)?
        .reply()
        .map_err(other)?;
    Ok(Frame {
        seq,
        width: u32::from(geometry.width),
        height: u32::from(geometry.height),
        bytes: reply.data,
        ts_ms: 0,
    })
}

fn other(err: impl std::fmt::Debug) -> IoError {
    IoError::Other(format!("{err:?}"))
}
