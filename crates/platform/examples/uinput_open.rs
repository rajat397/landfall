//! Opens the virtual input device and drops it, emitting nothing.
//! Run: `sg input -c 'cargo run --example uinput_open'`

use landfall_platform::uinput::UinputInjector;

fn main() {
    match UinputInjector::create(1920, 1080) {
        Ok(_) => println!("uinput: device created and dropped, no events emitted"),
        Err(err) => {
            eprintln!("uinput: failed: {err:?}");
            std::process::exit(1);
        }
    }
}
