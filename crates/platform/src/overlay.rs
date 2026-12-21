//! X11 overlay: draw a highlight border around a region.
//!
//! Each annotation becomes four thin override-redirect windows (top, bottom,
//! left, right) with a solid colour. That needs no compositing, no ARGB visual
//! and no shape extension, and it is input-transparent in practice because the
//! strips sit exactly on the border, not over the target.
//!
//! Under a Wayland session these appear through XWayland. GNOME has no
//! layer-shell, so this is the honest first overlay; GNOME-native always-on-top
//! needs a shell extension.

use landfall_io::{Annotation, IoResult, Overlay};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, Window, WindowClass};
use x11rb::rust_connection::RustConnection;

const THICKNESS: u16 = 3;
const COLOR: u32 = 0x00e01b24; // red

pub struct X11Overlay {
    conn: RustConnection,
    root: Window,
    shown: Vec<Window>,
}

impl X11Overlay {
    pub fn connect() -> IoResult<Self> {
        let (conn, screen_num) = x11rb::connect(None).map_err(other)?;
        let root = conn.setup().roots[screen_num].root;
        Ok(Self { conn, root, shown: Vec::new() })
    }

    fn strip(&self, x: i16, y: i16, width: u16, height: u16) -> IoResult<Window> {
        let id = self.conn.generate_id().map_err(other)?;
        let aux = CreateWindowAux::new()
            .background_pixel(COLOR)
            .override_redirect(1);
        self.conn
            .create_window(
                x11rb::COPY_FROM_PARENT as u8,
                id,
                self.root,
                x,
                y,
                width,
                height,
                0,
                WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &aux,
            )
            .map_err(other)?;
        self.conn.map_window(id).map_err(other)?;
        Ok(id)
    }

    fn clear(&mut self) {
        for window in self.shown.drain(..) {
            let _ = self.conn.destroy_window(window);
        }
        let _ = self.conn.flush();
    }
}

impl Overlay for X11Overlay {
    fn draw(&mut self, annotations: &[Annotation]) -> IoResult<()> {
        self.clear();
        for note in annotations {
            let (x, y) = (note.x as i16, note.y as i16);
            let (w, h) = (note.w.max(u32::from(THICKNESS)) as u16, note.h.max(u32::from(THICKNESS)) as u16);
            let t = THICKNESS;
            let strips = [
                (x, y, w, t),                    // top
                (x, y + (h - t) as i16, w, t),    // bottom
                (x, y, t, h),                    // left
                (x + (w - t) as i16, y, t, h),    // right
            ];
            for (sx, sy, sw, sh) in strips {
                self.shown.push(self.strip(sx, sy, sw, sh)?);
            }
        }
        self.conn.flush().map_err(other)
    }
}

impl Drop for X11Overlay {
    fn drop(&mut self) {
        self.clear();
    }
}

fn other(err: impl std::fmt::Debug) -> landfall_io::IoError {
    landfall_io::IoError::Other(format!("{err:?}"))
}
