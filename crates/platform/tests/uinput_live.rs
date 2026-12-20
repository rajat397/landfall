//! Live uinput device creation. Ignored by default: it needs /dev/uinput access.
//! Run: `sg input -c 'cargo test -p landfall-platform --test uinput_live -- --ignored'`
//!
//! It only creates and drops the virtual device; it emits no input events.

#[test]
#[ignore = "needs /dev/uinput access (input group)"]
fn creates_a_virtual_input_device() {
    let device = landfall_platform::uinput::UinputInjector::create(1920, 1080);
    assert!(device.is_ok(), "create failed: {:?}", device.err());
}
