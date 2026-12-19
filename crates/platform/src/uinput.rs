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
            let code = named(*key)
                .ok_or_else(|| IoError::Other("uinput has no layout table for this key yet".into()))?;
            out.extend(modifier_events(*modifiers, true));
            out.push(key_event(code, true));
            out.push(key_event(code, false));
            out.extend(modifier_events(*modifiers, false));
        }
        Action::Type { .. } => {
            return Err(IoError::Other("uinput text typing needs a layout table; not implemented yet".into()))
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
    fn char_typing_fails_closed_for_now() {
        assert!(events_for(&Action::Type { text: "hi".into() }, 100, 100).is_err());
        assert!(events_for(
            &Action::Key { key: KeyAction::Char('a'), modifiers: Modifiers::default() },
            100,
            100
        )
        .is_err());
    }
}
