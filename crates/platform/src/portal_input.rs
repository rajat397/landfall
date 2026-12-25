//! Wayland input through the xdg-desktop-portal RemoteDesktop interface.
//!
//! This is the compositor-trusted path: Mutter itself synthesizes the
//! input events, so absolute pointer motion lands at the exact logical
//! coordinates requested (no libinput acceleration between command and
//! cursor), and keyboard keysyms are translated by the compositor's own
//! keymap. No kernel uinput device, no udev rule, no sudo: the only
//! privilege involved is the user's one-time consent dialog, exactly
//! like screen sharing. This is how gnome-remote-desktop drives GNOME.
//!
//! Coordinates: portal absolute motion takes logical coordinates of the
//! screencast stream (see `Stream::position`); on a single-output
//! session at scale 1 those are the frame pixels. Landfall's action
//! coordinates are frame pixels, and `input_size` reports the stream
//! size the caller captured, so the mapping is explicit in observe
//! metadata (`input_mapping`) rather than assumed.

use ashpd::desktop::remote_desktop::{
    DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions, StartOptions as RdStartOptions,
};
use ashpd::desktop::Session;
use landfall_core::action::{Action, Button, Key as KeyAction, Modifiers};
use landfall_io::{Injector, IoError, IoResult};
use tokio::runtime::Runtime;

/// X11 keysym for a character, for `NotifyKeyboardKeysym`. ASCII and
/// Latin-1 codepoints are their own keysyms; beyond that, X11 Unicode
/// keysyms are `0x01000000 + codepoint`. Control characters with named
/// keysyms are mapped explicitly; other controls return `None` (fail
/// closed rather than typing the wrong thing, mirroring uinput).
pub fn keysym_for_char(c: char) -> Option<i32> {
    Some(match c {
        '\n' | '\r' => 0xff0d, // XK_Return
        '\t' => 0xff09,        // XK_Tab
        '\x1b' => 0xff1b,      // XK_Escape
        '\x7f' => 0xff08,      // XK_BackSpace
        c if (' '..='\u{7e}').contains(&c) || ('\u{a0}'..='\u{ff}').contains(&c) => c as i32,
        c if !c.is_control() => 0x0100_0000 + c as i32,
        _ => return None,
    })
}

/// X11 keysym for a named Landfall key.
pub fn keysym_for_key(key: &KeyAction) -> Option<i32> {
    Some(match key {
        KeyAction::Enter => 0xff0d,
        KeyAction::Escape => 0xff1b,
        KeyAction::Tab => 0xff09,
        KeyAction::Backspace => 0xff08,
        KeyAction::Delete => 0xffff,
        KeyAction::Space => 0x20,
        KeyAction::Up => 0xff52,
        KeyAction::Down => 0xff54,
        KeyAction::Left => 0xff51,
        KeyAction::Right => 0xff53,
        KeyAction::Home => 0xff50,
        KeyAction::End => 0xff57,
        KeyAction::PageUp => 0xff55,
        KeyAction::PageDown => 0xff56,
        KeyAction::Function(n) => {
            if (1..=12).contains(n) {
                0xffbe + (*n as i32 - 1)
            } else {
                return None;
            }
        }
        KeyAction::Char(c) => keysym_for_char(*c)?,
    })
}

/// Modifier keysyms in press order (shift last is unnecessary; the
/// compositor tracks each independently). Release in reverse.
pub fn modifier_keysyms(m: &Modifiers) -> Vec<i32> {
    let mut v = Vec::new();
    if m.ctrl {
        v.push(0xffe3); // Control_L
    }
    if m.alt {
        v.push(0xffe9); // Alt_L
    }
    if m.meta {
        v.push(0xffeb); // Super_L
    }
    if m.shift {
        v.push(0xffe1); // Shift_L
    }
    v
}

/// Relative delta from `from` to `to`, in logical pixels for
/// `NotifyPointerMotion`.
pub fn relative_delta(from: (i32, i32), to: (i32, i32)) -> (f64, f64) {
    ((to.0 - from.0) as f64, (to.1 - from.1) as f64)
}

/// Input pixels -> portal-normalized coordinates in [0, 1].
pub fn normalized(x: u32, y: u32, width: u32, height: u32) -> (f64, f64) {
    (
        x as f64 / width.max(1) as f64,
        y as f64 / height.max(1) as f64,
    )
}

/// Action coordinates -> logical coordinates for `NotifyPointerMotionAbsolute`.
///
/// The portal expects coordinates in the stream's logical space, so the input
/// point is scaled from the input size into the stream size and offset by the
/// stream's logical position. At scale 1 with a single output this is the
/// identity plus the output offset.
pub fn absolute_point(
    x: u32,
    y: u32,
    input: (u32, u32),
    stream_position: (i32, i32),
    stream_size: (u32, u32),
) -> (f64, f64) {
    let scale_x = stream_size.0.max(1) as f64 / input.0.max(1) as f64;
    let scale_y = stream_size.1.max(1) as f64 / input.1.max(1) as f64;
    (
        stream_position.0 as f64 + x as f64 * scale_x,
        stream_position.1 as f64 + y as f64 * scale_y,
    )
}

fn linux_button(b: Button) -> i32 {
    match b {
        Button::Left => 0x110,   // BTN_LEFT
        Button::Middle => 0x112, // BTN_MIDDLE
        Button::Right => 0x111,  // BTN_RIGHT
    }
}

/// A current-thread runtime to own portal connections for the process
/// life. zbus spawns connection tasks on the first runtime that uses
/// them; a second runtime awaiting replies on that connection hangs.
pub fn shared_runtime() -> IoResult<std::sync::Arc<Runtime>> {
    Ok(std::sync::Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(other)?,
    ))
}

/// The screencast side of a combined session: everything capture needs.
pub struct CombinedStream {
    pub node: u32,
    pub fd: std::os::fd::OwnedFd,
    /// Logical position of the stream in the compositor.
    pub position: (i32, i32),
    /// Logical size of the stream in the compositor.
    pub size: (u32, u32),
}

pub struct PortalInjector {
    runtime: std::sync::Arc<Runtime>,
    portal: RemoteDesktop,
    session: Session<RemoteDesktop>,
    stream_id: u32,
    width: u32,
    height: u32,
    /// Logical geometry of the stream this session also casts.
    stream_position: (i32, i32),
    stream_size: (u32, u32),
    /// True only when the stream was selected inside this session.
    absolute: bool,
    pos: (i32, i32),
}

impl PortalInjector {
    /// Open a RemoteDesktop session against an existing screencast
    /// stream. Shows the portal consent dialog once; the user allows
    /// keyboard+pointer control. Fails closed if either device type is
    /// not granted.
    pub fn connect(stream_id: u32, width: u32, height: u32) -> IoResult<Self> {
        Self::connect_on(shared_runtime()?, stream_id, width, height)
    }

    pub fn connect_on(
        runtime: std::sync::Arc<Runtime>,
        stream_id: u32,
        width: u32,
        height: u32,
    ) -> IoResult<Self> {
        let (portal, session) = runtime.block_on(async {
            eprintln!("landfall: portal_input: RemoteDesktop::new()...");
            let portal = RemoteDesktop::new().await.map_err(other)?;
            eprintln!("landfall: portal_input: create_session()...");
            let session = portal
                .create_session(Default::default())
                .await
                .map_err(other)?;
            eprintln!("landfall: portal_input: session created, select_devices()...");
            portal
                .select_devices(
                    &session,
                    SelectDevicesOptions::default()
                        .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
                        .set_restore_token(read_rd_token().as_deref()),
                )
                .await
                .map_err(other)?
                .response()
                .map_err(other)?;
            eprintln!("landfall: portal_input: devices selected, start()...");
            let selected = portal
                .start(&session, None, RdStartOptions::default())
                .await
                .map_err(other)?
                .response()
                .map_err(other)?;
            eprintln!("landfall: portal_input: start responded");
            if let Some(tok) = selected.restore_token() {
                write_rd_token(tok);
            }
            let granted = selected.devices();
            if !granted.contains(DeviceType::KEYBOARD) || !granted.contains(DeviceType::POINTER) {
                return Err(IoError::Other(format!(
                    "portal granted devices {granted:?}, need keyboard+pointer"
                )));
            }
            Ok::<_, IoError>((portal, session))
        })?;
        Ok(Self {
            runtime,
            portal,
            session,
            stream_id,
            width,
            height,
            stream_position: (0, 0),
            stream_size: (width, height),
            absolute: false,
            pos: (0, 0),
        })
    }

    /// One combined session: devices *and* a ScreenCast stream selected on the
    /// same RemoteDesktop session. Only this shape makes
    /// `NotifyPointerMotionAbsolute` valid - the backend rejects absolute
    /// motion against a stream from a different session with
    /// "Invalid position".
    ///
    /// Returns the injector plus the stream capture needs. Cursor mode stays
    /// EMBEDDED for now: METADATA cursor state is not yet parsed out of the
    /// GStreamer buffers, and embedded rendering must not regress.
    pub fn connect_combined_on(
        runtime: std::sync::Arc<Runtime>,
    ) -> IoResult<(Self, CombinedStream)> {
        use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions};

        let (portal, session, stream) = runtime.block_on(async {
            eprintln!("landfall: portal_input: combined session create_session()...");
            let portal = RemoteDesktop::new().await.map_err(other)?;
            let session = portal.create_session(Default::default()).await.map_err(other)?;
            portal
                .select_devices(
                    &session,
                    SelectDevicesOptions::default()
                        .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
                        .set_restore_token(read_rd_token().as_deref()),
                )
                .await
                .map_err(other)?
                .response()
                .map_err(other)?;
            eprintln!("landfall: portal_input: combined session select_sources()...");
            let cast = Screencast::new().await.map_err(other)?;
            cast.select_sources(
                &session,
                SelectSourcesOptions::default()
                    .set_cursor_mode(CursorMode::EMBEDDED)
                    .set_restore_token(crate::wayland::read_token().as_deref()),
            )
            .await
            .map_err(other)?;
            eprintln!("landfall: portal_input: combined session start()...");
            let selected = portal
                .start(&session, None, RdStartOptions::default())
                .await
                .map_err(other)?
                .response()
                .map_err(other)?;
            let granted = selected.devices();
            if !granted.contains(DeviceType::KEYBOARD) || !granted.contains(DeviceType::POINTER) {
                return Err(IoError::Other(format!(
                    "portal granted devices {granted:?}, need keyboard+pointer"
                )));
            }
            if let Some(token) = selected.restore_token() {
                write_rd_token(token);
            }
            let stream = selected.streams().first().ok_or(IoError::Unavailable)?;
            let combined = CombinedStream {
                node: stream.pipe_wire_node_id(),
                fd: cast
                    .open_pipe_wire_remote(&session, Default::default())
                    .await
                    .map_err(other)?,
                position: stream.position().unwrap_or((0, 0)),
                size: {
                    let (w, h) = stream.size().unwrap_or((1920, 1080));
                    (w.max(1) as u32, h.max(1) as u32)
                },
            };
            Ok::<_, IoError>((portal, session, combined))
        })?;

        let injector = Self {
            width: stream.size.0,
            height: stream.size.1,
            stream_position: stream.position,
            stream_size: stream.size,
            absolute: true,
            runtime,
            portal,
            session,
            stream_id: stream.node,
            pos: (stream.position.0, stream.position.1),
        };
        Ok((injector, stream))
    }
}

impl Injector for PortalInjector {
    /// Portal absolute motion is exact by construction (the compositor
    /// warps its own pointer), so the last commanded position is the
    /// rendered position. `desktop_observe`'s cursor crop verifies it.
    fn pointer_position(&self) -> Option<(i32, i32)> {
        Some(self.pos)
    }

    fn input_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn apply(&mut self, action: &Action) -> IoResult<()> {
        match action {
            Action::Wait { ms } => {
                std::thread::sleep(std::time::Duration::from_millis(u64::from(*ms)));
                Ok(())
            }
            Action::OpenApp { name } => crate::launch::launch_app(name).map(|_| ()),
            Action::OpenUrl { url } => crate::launch::open_url(url).map(|_| ()),
            Action::Move { x, y } => {
                self.motion(*x, *y)?;
                Ok(())
            }
            Action::Click { x, y, button, count } => {
                self.motion(*x, *y)?;
                for _ in 0..(*count).max(1) {
                    self.button(linux_button(*button), KeyState::Pressed)?;
                    self.button(linux_button(*button), KeyState::Released)?;
                }
                Ok(())
            }
            Action::Scroll { x, y, dx, dy } => {
                self.motion(*x, *y)?;
                if *dy != 0 {
                    self.axis_discrete(true, *dy)?;
                }
                if *dx != 0 {
                    self.axis_discrete(false, *dx)?;
                }
                Ok(())
            }
            Action::Type { text } => {
                for ch in text.chars() {
                    let ks = keysym_for_char(ch)
                        .ok_or_else(|| IoError::Other(format!("no keysym for {ch:?}")))?;
                    self.keysym(ks, KeyState::Pressed)?;
                    self.keysym(ks, KeyState::Released)?;
                }
                Ok(())
            }
            Action::Key { key, modifiers } => {
                let ks = keysym_for_key(key)
                    .ok_or_else(|| IoError::Other(format!("no keysym for {key:?}")))?;
                let mods = modifier_keysyms(modifiers);
                for m in &mods {
                    self.keysym(*m, KeyState::Pressed)?;
                }
                self.keysym(ks, KeyState::Pressed)?;
                self.keysym(ks, KeyState::Released)?;
                for m in mods.iter().rev() {
                    self.keysym(*m, KeyState::Released)?;
                }
                Ok(())
            }
        }
    }
}

impl PortalInjector {
    fn motion(&mut self, x: u32, y: u32) -> IoResult<()> {
        // Combined sessions support exact absolute motion. If the backend
        // still rejects it, fall back to relative motion once and stay there:
        // a wrong absolute warp is worse than a calibrated relative path.
        if self.absolute {
            let (lx, ly) = absolute_point(
                x,
                y,
                (self.width, self.height),
                self.stream_position,
                self.stream_size,
            );
            let absolute = self.runtime.block_on(self.portal.notify_pointer_motion_absolute(
                &self.session,
                self.stream_id,
                lx,
                ly,
                Default::default(),
            ));
            match absolute {
                Ok(()) => {
                    self.pos = (x as i32, y as i32);
                    return Ok(());
                }
                Err(err) => {
                    eprintln!("landfall: portal absolute motion failed ({err:?}); using relative motion");
                    self.absolute = false;
                }
            }
        }
        // Relative motion needs no stream and is compositor-trusted. Landfall
        // tracks the commanded position and emits deltas; desktop_navigate
        // closes the loop against the rendered glyph, absorbing accel/scale.
        let (dx, dy) = relative_delta(self.pos, (x as i32, y as i32));
        self.runtime
            .block_on(self.portal.notify_pointer_motion(
                &self.session,
                dx,
                dy,
                Default::default(),
            ))
            .map_err(other)?;
        self.pos = (x as i32, y as i32);
        Ok(())
    }

    fn button(&self, button: i32, state: KeyState) -> IoResult<()> {
        self.runtime
            .block_on(self.portal.notify_pointer_button(
                &self.session,
                button,
                state,
                Default::default(),
            ))
            .map_err(other)
    }

    fn keysym(&self, keysym: i32, state: KeyState) -> IoResult<()> {
        // Rapid press/release pairs lose modifier synthesis on some
        // backends (shifted chars arrive unshifted, caps invert). A
        // short hold between press and release lets the compositor's
        // keymap state settle; typing 300 chars costs ~15s worst case.
        if state == KeyState::Pressed {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        self.runtime
            .block_on(self.portal.notify_keyboard_keysym(
                &self.session,
                keysym,
                state,
                Default::default(),
            ))
            .map_err(other)
    }

    fn axis_discrete(&self, vertical: bool, steps: i32) -> IoResult<()> {
        use ashpd::desktop::remote_desktop::Axis;
        let axis = if vertical { Axis::Vertical } else { Axis::Horizontal };
        self.runtime
            .block_on(self.portal.notify_pointer_axis_discrete(
                &self.session,
                axis,
                steps,
                Default::default(),
            ))
            .map_err(other)
    }
}

/// RemoteDesktop restore token: consent once per machine, not per run
/// (same pattern as the screencast token in wayland.rs).
fn rd_token_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state")))?;
    Some(base.join("landfall").join("rd-restore-token"))
}

fn read_rd_token() -> Option<String> {
    let tok = std::fs::read_to_string(rd_token_path()?).ok()?.trim().to_string();
    (!tok.is_empty()).then_some(tok)
}

fn write_rd_token(token: &str) {
    if let Some(path) = rd_token_path() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, token);
    }
}

fn other(err: impl std::fmt::Debug) -> IoError {
    IoError::Other(format!("{err:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_chars_are_their_own_keysyms() {
        assert_eq!(keysym_for_char('a'), Some(0x61));
        assert_eq!(keysym_for_char('$'), Some(0x24));
        assert_eq!(keysym_for_char('+'), Some(0x2b));
        assert_eq!(keysym_for_char(' '), Some(0x20));
        assert_eq!(keysym_for_char('A'), Some(0x41));
    }

    #[test]
    fn named_keysyms_for_whitespace_and_control() {
        assert_eq!(keysym_for_char('\n'), Some(0xff0d));
        assert_eq!(keysym_for_char('\t'), Some(0xff09));
        assert_eq!(keysym_for_char('\x07'), None); // BEL: fail closed
    }

    #[test]
    fn unicode_beyond_latin1_uses_unicode_keysym_space() {
        assert_eq!(keysym_for_char('\u{20ac}'), Some(0x0100_20ac));
        assert_eq!(keysym_for_char('\u{e9}'), Some(0xe9));
    }

    #[test]
    fn named_keys_map_to_x11_keysyms() {
        assert_eq!(keysym_for_key(&KeyAction::Enter), Some(0xff0d));
        assert_eq!(keysym_for_key(&KeyAction::Backspace), Some(0xff08));
        assert_eq!(keysym_for_key(&KeyAction::PageDown), Some(0xff56));
        assert_eq!(keysym_for_key(&KeyAction::Function(1)), Some(0xffbe));
        assert_eq!(keysym_for_key(&KeyAction::Char('x')), Some(0x78));
        assert_eq!(keysym_for_key(&KeyAction::Function(13)), None);
    }

    #[test]
    fn relative_delta_is_target_minus_current() {
        assert_eq!(relative_delta((0, 0), (1410, 385)), (1410.0, 385.0));
        assert_eq!(relative_delta((1410, 385), (1400, 400)), (-10.0, 15.0));
    }

    #[test]
    fn absolute_point_is_identity_at_scale_one_with_offset() {
        let (x, y) = absolute_point(1410, 385, (1920, 1080), (1920, 0), (1920, 1080));
        assert_eq!((x, y), (3330.0, 385.0));
    }

    #[test]
    fn absolute_point_scales_between_input_and_stream() {
        // Input space is a 3840-wide frame; the stream is logical 1920.
        let (x, y) = absolute_point(1920, 540, (3840, 2160), (0, 0), (1920, 1080));
        assert_eq!((x, y), (960.0, 270.0));
    }

    #[test]
    fn normalized_maps_pixels_to_unit_range() {
        assert_eq!(normalized(0, 0, 1920, 1080), (0.0, 0.0));
        assert_eq!(normalized(960, 540, 1920, 1080), (0.5, 0.5));
        let (x, y) = normalized(1410, 385, 1920, 1080);
        assert!((x - 0.734375).abs() < 1e-9 && (y - 0.35648148).abs() < 1e-6);
    }

    #[test]
    fn modifiers_expand_in_press_order() {
        let m = Modifiers { ctrl: true, alt: true, shift: true, meta: true };
        assert_eq!(modifier_keysyms(&m), vec![0xffe3, 0xffe9, 0xffeb, 0xffe1]);
        assert!(modifier_keysyms(&Modifiers::default()).is_empty());
    }
}
