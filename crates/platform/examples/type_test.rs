//! Types a harmless test string into the focused window through uinput.
//! Run only with a text editor focused: `sg input -c '... cargo run --example type_test'`

use landfall_core::action::Action;
use landfall_io::Injector;
use landfall_platform::uinput::UinputInjector;

fn main() {
    let mut injector = match UinputInjector::create(1920, 1080) {
        Ok(injector) => injector,
        Err(err) => {
            eprintln!("uinput: {err:?}");
            std::process::exit(1);
        }
    };
    // Give the compositor a moment to enumerate the new virtual device.
    std::thread::sleep(std::time::Duration::from_millis(400));
    match injector.apply(&Action::Type { text: "landfall test 123".to_string() }) {
        Ok(()) => {
            // Let the compositor deliver the events before the device disappears.
            std::thread::sleep(std::time::Duration::from_millis(400));
            println!("typed: landfall test 123");
        }
        Err(err) => {
            eprintln!("inject: {err:?}");
            std::process::exit(1);
        }
    }
}
