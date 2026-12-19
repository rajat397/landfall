//! The fakes are the contract every real backend must satisfy.

use landfall_core::action::{Action, Button, Key, Modifiers};
use landfall_io::{
    Annotation, AudioChunk, AudioIn, Capture, FakeAudioIn, FakeCapture, FakeInjector, FakeOverlay,
    Frame, Injector, IoError, Overlay,
};

fn frame(seq: u64) -> Frame {
    Frame { seq, width: 2, height: 2, bytes: vec![0; 4], ts_ms: seq * 10 }
}

#[test]
fn fake_capture_yields_frames_then_none() {
    let mut cap = FakeCapture::new(vec![frame(1), frame(2)]);
    assert_eq!(cap.next_frame().unwrap().unwrap().seq, 1);
    assert_eq!(cap.next_frame().unwrap().unwrap().seq, 2);
    assert!(cap.next_frame().unwrap().is_none());
}

#[test]
fn fake_injector_records_actions_in_order() {
    let mut inj = FakeInjector::default();
    let a = Action::Click { x: 1, y: 2, button: Button::Left, count: 1 };
    let b = Action::Key { key: Key::Enter, modifiers: Modifiers::default() };
    inj.apply(&a).unwrap();
    inj.apply(&b).unwrap();
    assert_eq!(inj.taken().to_vec(), vec![a, b]);
}

#[test]
fn fake_injector_fails_closed() {
    let mut inj = FakeInjector::failing(IoError::PermissionDenied);
    assert_eq!(inj.apply(&Action::Wait { ms: 1 }).unwrap_err(), IoError::PermissionDenied);
    assert!(inj.taken().is_empty(), "a failed action must not be recorded as taken");
}

#[test]
fn fake_overlay_records_annotations() {
    let mut ov = FakeOverlay::default();
    let note = Annotation { x: 0, y: 0, w: 10, h: 10, text: "click here".into() };
    ov.draw(&[note.clone()]).unwrap();
    assert_eq!(ov.drawn(), &[note]);
}

#[test]
fn fake_audio_yields_chunks_then_none() {
    let mut au = FakeAudioIn::new(vec![AudioChunk {
        seq: 1,
        sample_rate: 16000,
        channels: 1,
        ts_ms: 0,
        samples: vec![0; 320],
    }]);
    assert_eq!(au.next_chunk().unwrap().unwrap().seq, 1);
    assert!(au.next_chunk().unwrap().is_none());
}
