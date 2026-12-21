//! Physical-input takeover watcher.
//!
//! Watches every keyboard-like input device and raises a flag on a real key
//! press, so the supervisor can pause before doing anything else. Our own
//! virtual device is excluded by name, or the injected events would pause us.
//!
//! Reading `/dev/input/event*` needs membership of the `input` group; without
//! readable devices this returns `Unavailable` and the caller must say so
//! rather than pretend the takeover works.

use landfall_io::{IoError, IoResult};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The name of the device we inject through.
pub const VIRTUAL_DEVICE: &str = "landfall virtual input";

/// True for anything that is not our own virtual device.
pub fn is_physical(name: Option<&str>) -> bool {
    name != Some(VIRTUAL_DEVICE)
}

/// Start one watcher thread per physical keyboard-like device.
/// Returns how many devices are watched.
pub fn spawn(flag: Arc<AtomicBool>) -> IoResult<usize> {
    let mut watched = 0;
    for (_, mut device) in evdev::enumerate() {
        if !is_physical(device.name()) {
            continue;
        }
        if !device.supported_events().contains(evdev::EventType::KEY) {
            continue;
        }
        let flag = Arc::clone(&flag);
        std::thread::spawn(move || loop {
            match device.fetch_events() {
                Ok(events) => {
                    for event in events {
                        if event.event_type() == evdev::EventType::KEY && event.value() == 1 {
                            flag.store(true, Ordering::SeqCst);
                        }
                    }
                }
                // A device disappearing or erroring should not spin.
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
            }
        });
        watched += 1;
    }
    if watched == 0 {
        return Err(IoError::Unavailable);
    }
    Ok(watched)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_virtual_device_is_not_physical_input() {
        assert!(!is_physical(Some(VIRTUAL_DEVICE)));
        assert!(is_physical(Some("AT Translated Set 2 keyboard")));
        assert!(is_physical(None));
    }
}
