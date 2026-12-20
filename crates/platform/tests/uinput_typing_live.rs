//! Live uinput typing, verified by reading our own virtual device back.
//! Ignored by default: it needs /dev/uinput (input group) and /dev/input read.
//!
//! Run: `sg input -c 'cargo test -p landfall-platform --test uinput_typing_live -- --ignored'`
//!
//! The emitted events go to the virtual device; this test opens that device's
//! event node as an independent reader and asserts the KEY_A press/release.
//! Nothing is sent to the real desktop, because the virtual device only
//! produces events and no application reads it in this test.

use evdev::KeyCode;
use landfall_core::action::Action;
use landfall_io::Injector;
use std::time::{Duration, Instant};

#[test]
#[ignore = "needs /dev/uinput and /dev/input access"]
fn typing_emits_key_events_on_the_virtual_device() {
    let mut injector = landfall_platform::uinput::UinputInjector::create(1920, 1080)
        .expect("create the virtual device");
    // Let the kernel register the device before looking it up.
    std::thread::sleep(Duration::from_millis(400));

    let (path, device) = evdev::enumerate()
        .find(|(_, device)| device.name() == Some("landfall virtual input"))
        .expect("the virtual device is visible in /dev/input");
    drop(device);
    let mut reader = evdev::Device::open(&path).expect("open the event node");
    reader.set_nonblocking(true).expect("nonblocking");

    injector
        .apply(&Action::Type { text: "a".to_string() })
        .expect("type");

    let deadline = Instant::now() + Duration::from_secs(2);
    let (mut press, mut release) = (false, false);
    while Instant::now() < deadline && !(press && release) {
        if let Ok(events) = reader.fetch_events() {
            for event in events {
                if event.event_type() == evdev::EventType::KEY && event.code() == KeyCode::KEY_A.0 {
                    match event.value() {
                        1 => press = true,
                        0 => release = true,
                        _ => {}
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(press, "KEY_A press was not emitted");
    assert!(release, "KEY_A release was not emitted");
}
