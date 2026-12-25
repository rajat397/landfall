//! Versioned wire format for landfall.
//!
//! The agent, analyzer and CLI speak this format over HTTP/JSON. Versioning is
//! explicit and decoding rejects unknown versions instead of guessing.

use serde::{Deserialize, Serialize};
use landfall_core::action::{Action, Button, Key, Modifiers};

pub const PROTOCOL_VERSION: u32 = 1;

/// One message on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "EnvelopeRaw", into = "EnvelopeRaw")]
pub struct Envelope {
    pub v: u32,
    pub seq: u64,
    pub event: Event,
}

#[derive(Serialize, Deserialize)]
struct EnvelopeRaw {
    v: u32,
    seq: u64,
    event: Event,
}

impl From<Envelope> for EnvelopeRaw {
    fn from(e: Envelope) -> Self {
        EnvelopeRaw { v: e.v, seq: e.seq, event: e.event }
    }
}

impl TryFrom<EnvelopeRaw> for Envelope {
    type Error = String;
    fn try_from(raw: EnvelopeRaw) -> Result<Self, String> {
        if raw.v != PROTOCOL_VERSION {
            return Err(format!("unsupported protocol version {} (this build speaks {})", raw.v, PROTOCOL_VERSION));
        }
        Ok(Envelope { v: raw.v, seq: raw.seq, event: raw.event })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Action(ActionDto),
    Ack,
    Frame(FrameMeta),
    Audio(AudioChunk),
    Error { message: String },
}

/// Metadata for one encoded screen frame. Pixels are sent separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameMeta {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub ts_ms: u64,
}

/// Metadata for one chunk of microphone audio.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioChunk {
    pub seq: u64,
    pub sample_rate: u32,
    pub channels: u8,
    pub ts_ms: u64,
    pub len: u32,
}

/// Wire mirror of [`skydive_core::action::Button`].
///
/// A closed enum on purpose: an unknown button string fails at deserialization
/// instead of surviving until the action runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonDto {
    Left,
    Middle,
    Right,
}

impl From<Button> for ButtonDto {
    fn from(button: Button) -> Self {
        match button {
            Button::Left => ButtonDto::Left,
            Button::Middle => ButtonDto::Middle,
            Button::Right => ButtonDto::Right,
        }
    }
}

impl From<ButtonDto> for Button {
    fn from(button: ButtonDto) -> Self {
        match button {
            ButtonDto::Left => Button::Left,
            ButtonDto::Middle => Button::Middle,
            ButtonDto::Right => Button::Right,
        }
    }
}

/// Wire mirror of [`Action`].
///
/// The core stays serde-free on purpose; this crate owns the encoding, and
/// `to_core` is the single place where wire strings become typed keys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionDto {
    Move { x: u32, y: u32 },
    Click { x: u32, y: u32, button: ButtonDto, count: u8 },
    Scroll { x: u32, y: u32, dx: i32, dy: i32 },
    Type { text: String },
    Key { key: String, ctrl: bool, alt: bool, shift: bool, meta: bool },
    Wait { ms: u32 },
    OpenApp { name: String },
    OpenUrl { url: String },
}

impl From<&Action> for ActionDto {
    fn from(a: &Action) -> Self {
        match a.clone() {
            Action::Move { x, y } => ActionDto::Move { x, y },
            Action::Click { x, y, button, count } => ActionDto::Click {
                x,
                y,
                button: ButtonDto::from(button),
                count,
            },
            Action::Scroll { x, y, dx, dy } => ActionDto::Scroll { x, y, dx, dy },
            Action::Type { text } => ActionDto::Type { text },
            Action::Key { key, modifiers } => ActionDto::Key {
                key: encode_key(key),
                ctrl: modifiers.ctrl,
                alt: modifiers.alt,
                shift: modifiers.shift,
                meta: modifiers.meta,
            },
            Action::Wait { ms } => ActionDto::Wait { ms },
            Action::OpenApp { name } => ActionDto::OpenApp { name },
            Action::OpenUrl { url } => ActionDto::OpenUrl { url },
        }
    }
}

impl ActionDto {
    /// Decode to the typed core action. Unknown strings are errors, never
    /// silently mapped to a default.
    pub fn to_core(&self) -> Result<Action, String> {
        Ok(match self.clone() {
            ActionDto::Move { x, y } => Action::Move { x, y },
            ActionDto::Click { x, y, button, count } => Action::Click {
                x,
                y,
                button: button.into(),
                count,
            },
            ActionDto::Scroll { x, y, dx, dy } => Action::Scroll { x, y, dx, dy },
            ActionDto::Type { text } => Action::Type { text },
            ActionDto::Key { key, ctrl, alt, shift, meta } => Action::Key {
                key: decode_key(&key)?,
                modifiers: Modifiers { ctrl, alt, shift, meta },
            },
            ActionDto::Wait { ms } => Action::Wait { ms },
            ActionDto::OpenApp { name } => Action::OpenApp { name },
            ActionDto::OpenUrl { url } => Action::OpenUrl { url },
        })
    }
}

fn encode_key(k: Key) -> String {
    match k {
        Key::Enter => "enter".into(),
        Key::Escape => "escape".into(),
        Key::Tab => "tab".into(),
        Key::Backspace => "backspace".into(),
        Key::Delete => "delete".into(),
        Key::Space => "space".into(),
        Key::Up => "up".into(),
        Key::Down => "down".into(),
        Key::Left => "left".into(),
        Key::Right => "right".into(),
        Key::Home => "home".into(),
        Key::End => "end".into(),
        Key::PageUp => "pageup".into(),
        Key::PageDown => "pagedown".into(),
        Key::Function(n) => format!("f{n}"),
        Key::Char(c) => format!("char:{c}"),
    }
}

fn decode_key(s: &str) -> Result<Key, String> {
    Ok(match s {
        "enter" => Key::Enter,
        "escape" => Key::Escape,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "space" => Key::Space,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        other => {
            if let Some(rest) = other.strip_prefix("char:") {
                let mut chars = rest.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Key::Char(c),
                    _ => return Err(format!("char key must be exactly one character: {other:?}")),
                }
            } else if let Some(n) = other.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                Key::Function(n)
            } else {
                return Err(format!("unknown key {other:?}"));
            }
        }
    })
}
