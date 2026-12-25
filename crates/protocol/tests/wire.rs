//! Golden round-trip tests for the wire format (M0 acceptance).

use landfall_core::action::{Action, Button, Key, Modifiers};
use landfall_protocol::{ActionDto, AudioChunk, ButtonDto, Envelope, Event, FrameMeta, PROTOCOL_VERSION};

#[test]
fn envelope_round_trips() {
    let env = Envelope {
        v: PROTOCOL_VERSION,
        seq: 7,
        event: Event::Action(ActionDto::Click { x: 3, y: 4, button: ButtonDto::Left, count: 1 }),
    };
    let json = serde_json::to_string(&env).unwrap();
    let back: Envelope = serde_json::from_str(&json).unwrap();
    assert_eq!(env, back);
    assert!(json.contains("\"v\":1"));
}

#[test]
fn core_actions_convert_round_trip() {
    let actions = vec![
        Action::Move { x: 1, y: 2 },
        Action::Click { x: 3, y: 4, button: Button::Right, count: 2 },
        Action::Scroll { x: 5, y: 6, dx: -1, dy: 7 },
        Action::Type { text: "hi".into() },
        Action::Key { key: Key::Enter, modifiers: Modifiers { ctrl: true, ..Modifiers::default() } },
        Action::Wait { ms: 50 },
        Action::OpenApp { name: "files".into() },
        Action::OpenUrl { url: "https://example.com/x".into() },
    ];
    for action in actions {
        let dto = ActionDto::from(&action);
        let json = serde_json::to_string(&dto).unwrap();
        let parsed: ActionDto = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.to_core().unwrap(), action, "{json}");
    }
}

#[test]
fn unknown_button_and_key_strings_are_rejected() {
    let bad: Result<ActionDto, _> =
        serde_json::from_str(r#"{"kind":"click","x":0,"y":0,"button":"laser","count":1}"#);
    assert!(bad.is_err(), "an unknown button must not deserialize");
    let bad = ActionDto::Key { key: "char:ab".into(), ctrl: false, alt: false, shift: false, meta: false };
    assert!(bad.to_core().is_err());
    let bad = ActionDto::Key { key: "wat".into(), ctrl: false, alt: false, shift: false, meta: false };
    assert!(bad.to_core().is_err());
}

#[test]
fn frame_and_audio_metadata_round_trip() {
    let frame = FrameMeta { seq: 3, width: 1280, height: 720, format: "jpeg".into(), ts_ms: 1234 };
    let json = serde_json::to_string(&frame).unwrap();
    assert_eq!(serde_json::from_str::<FrameMeta>(&json).unwrap(), frame);

    let audio = AudioChunk { seq: 1, sample_rate: 16000, channels: 1, ts_ms: 99, len: 640 };
    let json = serde_json::to_string(&audio).unwrap();
    assert_eq!(serde_json::from_str::<AudioChunk>(&json).unwrap(), audio);
}

#[test]
fn unknown_version_is_rejected_on_decode() {
    let json = r#"{"v":999,"seq":1,"event":{"type":"ack"}}"#;
    let parsed: Result<Envelope, _> = serde_json::from_str(json);
    assert!(parsed.is_err(), "a future protocol version must not be silently accepted");
}
