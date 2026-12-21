//! Wayland-capable injection through `/dev/uinput`.
//!
//! A virtual absolute pointer plus keyboard is created once; actions are
//! translated to input events and emitted. This works for both Wayland and X11
//! clients because it sits below the display server.
//!
//! Text typing needs a keyboard-layout table and is not implemented yet;
//! `Type` and character keys return an error rather than typing the wrong thing.

use evdev::uinput::VirtualDevice;
use evdev::{AbsInfo, AbsoluteAxisCode, AttributeSet, EventType, InputEvent, KeyCode, RelativeAxisCode, SynchronizationCode, UinputAbsSetup};
use landfall_core::action::{Action, Button, Key as KeyAction, Modifiers};
use landfall_io::{Injector, IoError, IoResult};

pub struct UinputInjector {
    device: VirtualDevice,
    width: u32,
    height: u32,
}

impl UinputInjector {
    pub fn create(width: u32, height: u32) -> IoResult<Self> {
        let mut keys = AttributeSet::<KeyCode>::new();
        for key in [
            KeyCode::BTN_LEFT,
            KeyCode::BTN_MIDDLE,
            KeyCode::BTN_RIGHT,
            KeyCode::KEY_LEFTSHIFT,
            KeyCode::KEY_LEFTCTRL,
            KeyCode::KEY_LEFTALT,
            KeyCode::KEY_LEFTMETA,
            KeyCode::KEY_ENTER,
            KeyCode::KEY_ESC,
            KeyCode::KEY_TAB,
            KeyCode::KEY_BACKSPACE,
            KeyCode::KEY_DELETE,
            KeyCode::KEY_SPACE,
            KeyCode::KEY_UP,
            KeyCode::KEY_DOWN,
            KeyCode::KEY_LEFT,
            KeyCode::KEY_RIGHT,
            KeyCode::KEY_HOME,
            KeyCode::KEY_END,
            KeyCode::KEY_PAGEUP,
            KeyCode::KEY_PAGEDOWN,
        ] {
            keys.insert(key);
        }

        // The kernel drops key events for codes the device did not declare,
        // so every key the layout can emit must be advertised.
        for byte in 0x20u8..=0x7e {
            if let Some((code, _)) = char_key(byte as char) {
                keys.insert(code);
            }
        }
        keys.insert(KeyCode::KEY_ENTER);
        keys.insert(KeyCode::KEY_TAB);

        let mut rel = AttributeSet::<RelativeAxisCode>::new();
        rel.insert(RelativeAxisCode::REL_WHEEL);
        rel.insert(RelativeAxisCode::REL_HWHEEL);

        let x_axis = UinputAbsSetup::new(AbsoluteAxisCode::ABS_X, AbsInfo::new(0, 0, width as i32, 0, 0, 0));
        let y_axis = UinputAbsSetup::new(AbsoluteAxisCode::ABS_Y, AbsInfo::new(0, 0, height as i32, 0, 0, 0));

        let device = VirtualDevice::builder()
            .map_err(other)?
            .name("landfall virtual input")
            .with_keys(&keys)
            .map_err(other)?
            .with_relative_axes(&rel)
            .map_err(other)?
            .with_absolute_axis(&x_axis)
            .map_err(other)?
            .with_absolute_axis(&y_axis)
            .map_err(other)?
            .build()
            .map_err(other)?;

        Ok(Self { device, width, height })
    }

    /// Press and release the left button at the pointer's current position,
    /// without moving it. The human decides where the pointer is.
    pub fn click_here(&mut self) -> IoResult<()> {
        self.device
            .emit(&[
                key_event(KeyCode::BTN_LEFT, true),
                key_event(KeyCode::BTN_LEFT, false),
                syn(),
            ])
            .map_err(other)
    }
}

fn key_event(key: KeyCode, down: bool) -> InputEvent {
    InputEvent::new(EventType::KEY.0, key.0, i32::from(down))
}

fn syn() -> InputEvent {
    InputEvent::new(EventType::SYNCHRONIZATION.0, SynchronizationCode::SYN_REPORT.0, 0)
}

fn button(button: Button) -> KeyCode {
    match button {
        Button::Left => KeyCode::BTN_LEFT,
        Button::Middle => KeyCode::BTN_MIDDLE,
        Button::Right => KeyCode::BTN_RIGHT,
    }
}

fn named(key: KeyAction) -> Option<KeyCode> {
    Some(match key {
        KeyAction::Enter => KeyCode::KEY_ENTER,
        KeyAction::Escape => KeyCode::KEY_ESC,
        KeyAction::Tab => KeyCode::KEY_TAB,
        KeyAction::Backspace => KeyCode::KEY_BACKSPACE,
        KeyAction::Delete => KeyCode::KEY_DELETE,
        KeyAction::Space => KeyCode::KEY_SPACE,
        KeyAction::Up => KeyCode::KEY_UP,
        KeyAction::Down => KeyCode::KEY_DOWN,
        KeyAction::Left => KeyCode::KEY_LEFT,
        KeyAction::Right => KeyCode::KEY_RIGHT,
        KeyAction::Home => KeyCode::KEY_HOME,
        KeyAction::End => KeyCode::KEY_END,
        KeyAction::PageUp => KeyCode::KEY_PAGEUP,
        KeyAction::PageDown => KeyCode::KEY_PAGEDOWN,
        KeyAction::Function(_) | KeyAction::Char(_) => return None,
    })
}

fn modifier_events(modifiers: Modifiers, down: bool) -> Vec<InputEvent> {
    let mut out = Vec::new();
    for (on, key) in [
        (modifiers.ctrl, KeyCode::KEY_LEFTCTRL),
        (modifiers.alt, KeyCode::KEY_LEFTALT),
        (modifiers.shift, KeyCode::KEY_LEFTSHIFT),
        (modifiers.meta, KeyCode::KEY_LEFTMETA),
    ] {
        if on {
            out.push(key_event(key, down));
        }
    }
    out
}

/// The event sequence for one action, ending in SYN_REPORT.
///
/// Pure, so it is tested without touching `/dev/uinput`.
pub fn events_for(action: &Action, width: u32, height: u32) -> IoResult<Vec<InputEvent>> {
    let mut out = Vec::new();
    match action {
        Action::Move { x, y } => {
            out.push(InputEvent::new(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0, clamp(*x, width)));
            out.push(InputEvent::new(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_Y.0, clamp(*y, height)));
        }
        Action::Click { x, y, button: b, count } => {
            out.push(InputEvent::new(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0, clamp(*x, width)));
            out.push(InputEvent::new(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_Y.0, clamp(*y, height)));
            for _ in 0..(*count).max(1) {
                out.push(key_event(button(*b), true));
                out.push(key_event(button(*b), false));
            }
        }
        Action::Scroll { dx, dy, .. } => {
            if *dy != 0 {
                out.push(InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_WHEEL.0, *dy));
            }
            if *dx != 0 {
                out.push(InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_HWHEEL.0, *dx));
            }
        }
        Action::Key { key, modifiers } => {
            out.extend(modifier_events(*modifiers, true));
            match key {
                KeyAction::Char(c) => push_char(&mut out, *c, modifiers.shift)?,
                _ => {
                    let code = named(*key)
                        .ok_or_else(|| IoError::Other("uinput has no keycode for this key".into()))?;
                    out.push(key_event(code, true));
                    out.push(key_event(code, false));
                }
            }
            out.extend(modifier_events(*modifiers, false));
        }
        Action::Type { text } => {
            for ch in text.chars() {
                push_char(&mut out, ch, false)?;
            }
        }
        Action::Wait { ms } => {
            // Waiting is not an input event; the caller sleeps.
            let _ = ms;
            return Ok(out);
        }
        Action::OpenApp { .. } => return Err(IoError::Unavailable),
    }
    out.push(syn());
    Ok(out)
}

/// US-layout keycode for a character, and whether Shift is needed.
fn char_key(c: char) -> Option<(KeyCode, bool)> {
    // Linux keycodes are not contiguous, so letters are listed explicitly.
    let letter = match c.to_ascii_lowercase() {
        'a' => Some(KeyCode::KEY_A),
        'b' => Some(KeyCode::KEY_B),
        'c' => Some(KeyCode::KEY_C),
        'd' => Some(KeyCode::KEY_D),
        'e' => Some(KeyCode::KEY_E),
        'f' => Some(KeyCode::KEY_F),
        'g' => Some(KeyCode::KEY_G),
        'h' => Some(KeyCode::KEY_H),
        'i' => Some(KeyCode::KEY_I),
        'j' => Some(KeyCode::KEY_J),
        'k' => Some(KeyCode::KEY_K),
        'l' => Some(KeyCode::KEY_L),
        'm' => Some(KeyCode::KEY_M),
        'n' => Some(KeyCode::KEY_N),
        'o' => Some(KeyCode::KEY_O),
        'p' => Some(KeyCode::KEY_P),
        'q' => Some(KeyCode::KEY_Q),
        'r' => Some(KeyCode::KEY_R),
        's' => Some(KeyCode::KEY_S),
        't' => Some(KeyCode::KEY_T),
        'u' => Some(KeyCode::KEY_U),
        'v' => Some(KeyCode::KEY_V),
        'w' => Some(KeyCode::KEY_W),
        'x' => Some(KeyCode::KEY_X),
        'y' => Some(KeyCode::KEY_Y),
        'z' => Some(KeyCode::KEY_Z),
        _ => None,
    };
    if let Some(code) = letter {
        return Some((code, c.is_ascii_uppercase()));
    }
    let (code, shift) = match c {
        '1' => (KeyCode::KEY_1, false),
        '!' => (KeyCode::KEY_1, true),
        '2' => (KeyCode::KEY_2, false),
        '@' => (KeyCode::KEY_2, true),
        '3' => (KeyCode::KEY_3, false),
        '#' => (KeyCode::KEY_3, true),
        '4' => (KeyCode::KEY_4, false),
        '$' => (KeyCode::KEY_4, true),
        '5' => (KeyCode::KEY_5, false),
        '%' => (KeyCode::KEY_5, true),
        '6' => (KeyCode::KEY_6, false),
        '^' => (KeyCode::KEY_6, true),
        '7' => (KeyCode::KEY_7, false),
        '&' => (KeyCode::KEY_7, true),
        '8' => (KeyCode::KEY_8, false),
        '*' => (KeyCode::KEY_8, true),
        '9' => (KeyCode::KEY_9, false),
        '(' => (KeyCode::KEY_9, true),
        '0' => (KeyCode::KEY_0, false),
        ')' => (KeyCode::KEY_0, true),
        ' ' => (KeyCode::KEY_SPACE, false),
        '-' => (KeyCode::KEY_MINUS, false),
        '_' => (KeyCode::KEY_MINUS, true),
        '=' => (KeyCode::KEY_EQUAL, false),
        '+' => (KeyCode::KEY_EQUAL, true),
        '[' => (KeyCode::KEY_LEFTBRACE, false),
        '{' => (KeyCode::KEY_LEFTBRACE, true),
        ']' => (KeyCode::KEY_RIGHTBRACE, false),
        '}' => (KeyCode::KEY_RIGHTBRACE, true),
        '\\' => (KeyCode::KEY_BACKSLASH, false),
        '|' => (KeyCode::KEY_BACKSLASH, true),
        ';' => (KeyCode::KEY_SEMICOLON, false),
        ':' => (KeyCode::KEY_SEMICOLON, true),
        '\'' => (KeyCode::KEY_APOSTROPHE, false),
        '"' => (KeyCode::KEY_APOSTROPHE, true),
        ',' => (KeyCode::KEY_COMMA, false),
        '<' => (KeyCode::KEY_COMMA, true),
        '.' => (KeyCode::KEY_DOT, false),
        '>' => (KeyCode::KEY_DOT, true),
        '/' => (KeyCode::KEY_SLASH, false),
        '?' => (KeyCode::KEY_SLASH, true),
        '`' => (KeyCode::KEY_GRAVE, false),
        '~' => (KeyCode::KEY_GRAVE, true),
        '\n' => (KeyCode::KEY_ENTER, false),
        '\t' => (KeyCode::KEY_TAB, false),
        _ => return None,
    };
    Some((code, shift))
}

/// Emit a character, pressing Shift only if it is needed and not already held.
fn push_char(out: &mut Vec<InputEvent>, c: char, shift_held: bool) -> IoResult<()> {
    let (code, needs_shift) =
        char_key(c).ok_or_else(|| IoError::Other(format!("no US-layout key for {c:?}")))?;
    let press_shift = needs_shift && !shift_held;
    if press_shift {
        out.push(key_event(KeyCode::KEY_LEFTSHIFT, true));
    }
    out.push(key_event(code, true));
    out.push(key_event(code, false));
    if press_shift {
        out.push(key_event(KeyCode::KEY_LEFTSHIFT, false));
    }
    // One frame per character: libinput consumes events per SYN_REPORT.
    out.push(syn());
    Ok(())
}

fn clamp(value: u32, max: u32) -> i32 {
    value.min(max.saturating_sub(1)) as i32
}

impl Injector for UinputInjector {
    fn apply(&mut self, action: &Action) -> IoResult<()> {
        if let Action::Wait { ms } = action {
            std::thread::sleep(std::time::Duration::from_millis(u64::from(*ms)));
            return Ok(());
        }
        let events = events_for(action, self.width, self.height)?;
        self.device.emit(&events).map_err(other)
    }
}

fn other(err: impl std::fmt::Debug) -> IoError {
    IoError::Other(format!("{err:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_clamps_to_the_screen_and_syncs() {
        let events = events_for(&Action::Move { x: 5000, y: 10 }, 1920, 1080).unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].value(), 1919);
        assert_eq!(events[1].value(), 10);
        assert_eq!(events[2].code(), SynchronizationCode::SYN_REPORT.0);
    }

    #[test]
    fn click_emits_press_release() {
        let events = events_for(
            &Action::Click { x: 1, y: 2, button: Button::Right, count: 2 },
            100,
            100,
        )
        .unwrap();
        let presses: Vec<i32> = events
            .iter()
            .filter(|e| e.event_type() == EventType::KEY && e.code() == KeyCode::BTN_RIGHT.0)
            .map(|e| e.value())
            .collect();
        assert_eq!(presses, [1, 0, 1, 0]);
    }

    #[test]
    fn scroll_uses_wheel_axes() {
        let events = events_for(&Action::Scroll { x: 0, y: 0, dx: -2, dy: 3 }, 100, 100).unwrap();
        assert_eq!(events[0].code(), RelativeAxisCode::REL_WHEEL.0);
        assert_eq!(events[0].value(), 3);
        assert_eq!(events[1].code(), RelativeAxisCode::REL_HWHEEL.0);
        assert_eq!(events[1].value(), -2);
    }

    #[test]
    fn modifiers_wrap_the_key() {
        let events = events_for(
            &Action::Key { key: KeyAction::Enter, modifiers: Modifiers { ctrl: true, ..Modifiers::default() } },
            100,
            100,
        )
        .unwrap();
        let codes: Vec<u16> = events.iter().map(|e| e.code()).collect();
        assert_eq!(codes[0], KeyCode::KEY_LEFTCTRL.0);
        assert_eq!(codes[1], KeyCode::KEY_ENTER.0);
        assert_eq!(codes[2], KeyCode::KEY_ENTER.0);
        assert_eq!(codes[3], KeyCode::KEY_LEFTCTRL.0);
    }

    #[test]
    fn ascii_typing_maps_to_a_us_layout() {
        let events = events_for(&Action::Type { text: "Hi!".into() }, 100, 100).unwrap();
        let codes: Vec<u16> = events.iter().map(|e| e.code()).collect();
        // One SYN per character: "H" = shift,H,H,shift,SYN; "i" = I,I,SYN;
        // "!" = shift,1,1,shift,SYN; then the action's final SYN.
        assert_eq!(codes[0], KeyCode::KEY_LEFTSHIFT.0);
        assert_eq!(codes[1], KeyCode::KEY_H.0);
        assert_eq!(codes[3], KeyCode::KEY_LEFTSHIFT.0);
        assert_eq!(codes[5], KeyCode::KEY_I.0);
        assert_eq!(codes[8], KeyCode::KEY_LEFTSHIFT.0);
        assert_eq!(codes[9], KeyCode::KEY_1.0);
        assert_eq!(codes[13], 0); // SYN_REPORT at the end of the action
    }

    #[test]
    fn unsupported_characters_fail_closed() {
        assert!(events_for(&Action::Type { text: "é".into() }, 100, 100).is_err());
    }
}
