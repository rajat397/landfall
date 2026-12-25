//! X11 backend: read the root window, inject through XTest.
//!
//! The first real backend on purpose: X11 needs no portals or special
//! permissions. Capture uses `GetImage` for correctness; MIT-SHM is a later
//! optimization. Injection goes through the XTest extension, which reaches X11
//! and XWayland clients.
//!
//! Under a Wayland session this sees only the XWayland root, so Wayland-native
//! windows are invisible here. That is a property of X11, not a bug to paper
//! over; the Wayland backend is the answer.

use landfall_core::action::{Action, Button, Key, Modifiers};
use landfall_io::{Capture, Frame, Injector, IoError, IoResult};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    ConnectionExt as _, ImageFormat, Window, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT,
    KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::shm::{self, ConnectionExt as _};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

/// A System V shared-memory segment the X server writes images into.
///
/// `GetImage` on this XWayland root returns BadMatch (confirmed with a C
/// probe), while MIT-SHM works, so capture goes through ShmGetImage.
struct Shm {
    id: libc::c_int,
    addr: *mut u8,
    size: usize,
    seg: shm::Seg,
}

/// Keysyms we need by name (X11 keysym values).
const KS_SHIFT_L: u32 = 0xffe1;
const KS_CONTROL_L: u32 = 0xffe3;
const KS_ALT_L: u32 = 0xffe9;
const KS_SUPER_L: u32 = 0xffeb;

pub struct X11 {
    conn: RustConnection,
    root: Window,
    width: u16,
    height: u16,
    seq: u64,
    shm: Shm,
    /// keysym -> (keycode, needs shift)
    keys: HashMap<u32, (u8, bool)>,
    shift_keycode: Option<u8>,
    ctrl_keycode: Option<u8>,
    alt_keycode: Option<u8>,
    meta_keycode: Option<u8>,
}

impl X11 {
    pub fn connect() -> IoResult<Self> {
        let (conn, screen_num) = x11rb::connect(None).map_err(|_| IoError::Unavailable)?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let geom = conn.get_geometry(root).map_err(other)?.reply().map_err(other)?;
        // The SHM buffer assumes four bytes per pixel.
        if screen.root_depth != 24 && screen.root_depth != 32 {
            return Err(IoError::Unavailable);
        }

        let min = conn.setup().min_keycode;
        let max = conn.setup().max_keycode;
        let mapping = conn
            .get_keyboard_mapping(min, max - min + 1)
            .map_err(other)?
            .reply()
            .map_err(other)?;
        let per_keycode = mapping.keysyms_per_keycode as usize;
        let mut keys = HashMap::new();
        for (index, chunk) in mapping.keysyms.chunks(per_keycode).enumerate() {
            let keycode = min + index as u8;
            for (level, &keysym) in chunk.iter().enumerate() {
                if keysym != 0 {
                    keys.entry(keysym).or_insert((keycode, level == 1));
                }
            }
        }
        let lookup = |keysym: u32| keys.get(&keysym).map(|(code, _)| *code);

        // Four bytes per pixel is the ZPixmap layout for the 24-bit root.
        let size = usize::from(geom.width) * usize::from(geom.height) * 4;
        // SAFETY: shmget/shmat are plain SysV calls; the segment is private and
        // owned by this process. The pointer is only read after a completed
        // ShmGetImage and is detached in Drop.
        let id = unsafe { libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600) };
        if id < 0 {
            return Err(IoError::Unavailable);
        }
        let addr = unsafe { libc::shmat(id, std::ptr::null(), 0) } as *mut u8;
        if addr as isize == -1 {
            unsafe { libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut()) };
            return Err(IoError::Unavailable);
        }
        let seg = conn.generate_id().map_err(other)?;
        conn.shm_attach(seg, id as u32, false).map_err(other)?;

        Ok(Self {
            conn,
            root,
            width: geom.width,
            height: geom.height,
            seq: 0,
            shm: Shm { id, addr, size, seg },
            shift_keycode: lookup(KS_SHIFT_L),
            ctrl_keycode: lookup(KS_CONTROL_L),
            alt_keycode: lookup(KS_ALT_L),
            meta_keycode: lookup(KS_SUPER_L),
            keys,
        })
    }

    pub fn geometry(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    fn motion(&self, x: i16, y: i16) -> IoResult<()> {
        self.conn
            .xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, self.root, x, y, 0)
            .map(|_| ()).map_err(other)
    }

    fn button(&self, number: u8, down: bool) -> IoResult<()> {
        let kind = if down { BUTTON_PRESS_EVENT } else { BUTTON_RELEASE_EVENT };
        self.conn
            .xtest_fake_input(kind, number, 0, self.root, 0, 0, 0)
            .map(|_| ()).map_err(other)
    }

    fn key(&self, keycode: u8, down: bool) -> IoResult<()> {
        let kind = if down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT };
        self.conn
            .xtest_fake_input(kind, keycode, 0, self.root, 0, 0, 0)
            .map(|_| ()).map_err(other)
    }

    fn tap_keysym(&self, keysym: u32) -> IoResult<()> {
        let (keycode, needs_shift) = self
            .keys
            .get(&keysym)
            .copied()
            .ok_or_else(|| IoError::Other(format!("no keycode for keysym {keysym:#x}")))?;
        let shift = needs_shift.then_some(self.shift_keycode).flatten();
        if let Some(code) = shift {
            self.key(code, true)?;
        }
        self.key(keycode, true)?;
        self.key(keycode, false)?;
        if let Some(code) = shift {
            self.key(code, false)?;
        }
        Ok(())
    }

    fn with_modifiers(&self, modifiers: Modifiers, body: impl FnOnce(&Self) -> IoResult<()>) -> IoResult<()> {
        let held: Vec<u8> = [
            (modifiers.ctrl, self.ctrl_keycode),
            (modifiers.alt, self.alt_keycode),
            (modifiers.shift, self.shift_keycode),
            (modifiers.meta, self.meta_keycode),
        ]
        .iter()
        .filter_map(|(on, code)| if *on { *code } else { None })
        .collect();
        let mut pressed: Vec<u8> = Vec::new();
        for code in &held {
            if let Err(err) = self.key(*code, true) {
                // Never leave a modifier held because a later one failed.
                for code in pressed.iter().rev() {
                    let _ = self.key(*code, false);
                }
                return Err(err);
            }
            pressed.push(*code);
        }
        let result = body(self);
        let mut release: IoResult<()> = Ok(());
        for code in pressed.iter().rev() {
            if let Err(err) = self.key(*code, false) {
                release = release.and(Err(err));
            }
        }
        // Prefer the body's error: it explains why the keys were held.
        result.and(release)
    }
}

fn keysym(key: Key) -> u32 {
    match key {
        Key::Enter => 0xff0d,
        Key::Escape => 0xff1b,
        Key::Tab => 0xff09,
        Key::Backspace => 0xff08,
        Key::Delete => 0xffff,
        Key::Space => 0x20,
        Key::Up => 0xff52,
        Key::Down => 0xff54,
        Key::Left => 0xff51,
        Key::Right => 0xff53,
        Key::Home => 0xff50,
        Key::End => 0xff57,
        Key::PageUp => 0xff55,
        Key::PageDown => 0xff56,
        Key::Function(n) => 0xffbeu32 + u32::from(n.saturating_sub(1)),
        Key::Char(c) => {
            let code = c as u32;
            // Latin-1 keysyms equal the code point; everything else is offset.
            if code > 0x7f {
                0x0100_0000 | code
            } else {
                code
            }
        }
    }
}

impl Capture for X11 {
    fn next_frame(&mut self) -> IoResult<Option<Frame>> {
        self.conn
            .shm_get_image(
                self.root,
                0,
                0,
                self.width,
                self.height,
                !0,
                ImageFormat::Z_PIXMAP.into(),
                self.shm.seg,
                0,
            )
            .map_err(other)?
            .reply()
            .map_err(other)?;
        // check() round-trips, so the server has written the whole image.
        // SAFETY: the segment is `size` bytes and was fully written by the
        // server; we copy it out before returning.
        let bytes = unsafe { std::slice::from_raw_parts(self.shm.addr, self.shm.size) }.to_vec();
        self.seq += 1;
        Ok(Some(Frame {
            seq: self.seq,
            width: u32::from(self.width),
            height: u32::from(self.height),
            bytes: bgrx_to_rgba(&bytes),
            ts_ms: now_ms(),
        }))
    }
}

impl Injector for X11 {
    /// Exact root-window pointer position from the server itself.
    fn pointer_position(&self) -> Option<(i32, i32)> {
        use x11rb::protocol::xproto::ConnectionExt as _;
        let reply = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some((reply.root_x.into(), reply.root_y.into()))
    }

    fn input_size(&self) -> (u32, u32) {
        (u32::from(self.width), u32::from(self.height))
    }

    fn apply(&mut self, action: &Action) -> IoResult<()> {
        match action {
            Action::Move { x, y } => self.motion(*x as i16, *y as i16)?,
            Action::Click { x, y, button, count } => {
                self.motion(*x as i16, *y as i16)?;
                let number = match button {
                    Button::Left => 1,
                    Button::Middle => 2,
                    Button::Right => 3,
                };
                for _ in 0..(*count).max(1) {
                    self.button(number, true)?;
                    self.button(number, false)?;
                }
            }
            Action::Scroll { dx, dy, .. } => {
                // X11 legacy wheel buttons: 4/5 vertical, 6/7 horizontal.
                let vertical = if *dy > 0 { 5 } else { 4 };
                let horizontal = if *dx > 0 { 7 } else { 6 };
                for _ in 0..dy.unsigned_abs() {
                    self.button(vertical, true)?;
                    self.button(vertical, false)?;
                }
                for _ in 0..dx.unsigned_abs() {
                    self.button(horizontal, true)?;
                    self.button(horizontal, false)?;
                }
            }
            Action::Key { key, modifiers } => {
                self.with_modifiers(*modifiers, |this| this.tap_keysym(keysym(*key)))?;
            }
            Action::Type { text } => {
                for ch in text.chars() {
                    self.tap_keysym(keysym(Key::Char(ch)))?;
                }
            }
            Action::Wait { ms } => std::thread::sleep(Duration::from_millis(u64::from(*ms))),
            Action::OpenApp { name } => { crate::launch::launch_app(name).map(|_| ())?; }
            Action::OpenUrl { url } => { crate::launch::open_url(url).map(|_| ())?; }
        }
        self.conn.flush().map(|_| ()).map_err(other)
    }
}

/// X's ZPixmap on a 24-bit visual is BGRX; Landfall frames are RGBA.
fn bgrx_to_rgba(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for px in data.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgrx_becomes_rgba() {
        assert_eq!(bgrx_to_rgba(&[1, 2, 3, 0, 4, 5, 6, 9]), vec![3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn non_ascii_keysym_is_offset() {
        assert_eq!(keysym(Key::Char('é')), 0x0100_00e9);
        assert_eq!(keysym(Key::Char('a')), 0x61);
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        // SAFETY: detach the mapping we attached and mark the segment for
        // removal; the server's attach ends with the connection.
        unsafe {
            libc::shmdt(self.shm.addr as *const libc::c_void);
            libc::shmctl(self.shm.id, libc::IPC_RMID, std::ptr::null_mut());
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn other(err: impl std::fmt::Debug) -> IoError {
    IoError::Other(format!("{err:?}"))
}
