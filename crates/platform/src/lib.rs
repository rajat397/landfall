//! Real OS backends for Landfall.
//!
//! This is the only layer allowed to talk to the operating system. The
//! Wayland/uinput backend joins X11 here once the udev rule is in place.

pub mod audio;
pub mod launch;
pub mod overlay;
pub mod portal_input;
pub mod takeover;
pub mod uinput;
pub mod wayland;
pub mod window;
pub mod x11;
