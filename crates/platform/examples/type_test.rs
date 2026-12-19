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
    match injector.apply(&Action::Type { text: "landfall test 123".to_string() }) {
        Ok(()) => println!("typed: landfall test 123"),
        Err(err) => {
            eprintln!("inject: {err:?}");
            std::process::exit(1);
        }
    }
}
