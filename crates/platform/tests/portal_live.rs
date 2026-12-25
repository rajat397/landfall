//! Live combined-portal session tests. Ignored by default: they need a
//! Wayland session and (the first time) portal consent.
//! Run: `cargo test -p landfall-platform --test portal_live -- --ignored`

use landfall_core::action::Action;
use landfall_io::Injector;

#[test]
#[ignore = "needs a Wayland session and portal consent"]
fn combined_session_opens_a_stream() {
    let runtime = landfall_platform::portal_input::shared_runtime().expect("runtime");
    let (injector, stream) =
        landfall_platform::portal_input::PortalInjector::connect_combined_on(runtime)
            .expect("combined session");
    assert!(stream.node > 0);
    assert!(stream.size.0 > 0 && stream.size.1 > 0);
    let (w, h) = injector.input_size();
    assert_eq!((w, h), stream.size);
}

#[test]
#[ignore = "needs a Wayland session; moves the real pointer"]
fn combined_session_absolute_motion_applies() {
    let runtime = landfall_platform::portal_input::shared_runtime().expect("runtime");
    let (mut injector, stream) =
        landfall_platform::portal_input::PortalInjector::connect_combined_on(runtime)
            .expect("combined session");
    injector.apply(&Action::Move { x: 960, y: 540 }).expect("motion");
    assert_eq!(injector.pointer_position(), Some((960, 540)));
    let _ = stream;
}
