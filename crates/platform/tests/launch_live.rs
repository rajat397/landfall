//! Live app-lauch tests. Ignored by default: they touch the real desktop.
//! Run: `cargo test -p landfall-platform --test launch_live -- --ignored`

#[test]
#[ignore = "needs desktop entries on this machine"]
fn chrome_resolves_to_its_desktop_id() {
    let entries = landfall_platform::launch::scan_entries();
    assert!(
        !entries.is_empty(),
        "no desktop entries found"
    );
    assert_eq!(
        landfall_platform::launch::resolve("Google Chrome", &entries).as_deref(),
        Some("google-chrome")
    );
}

#[test]
#[ignore = "launches a real application window"]
fn launches_a_text_editor() {
    let pid = landfall_platform::launch::launch_app("gedit").expect("launch gedit");
    assert!(pid > 0);
    // Best effort: gtk-launch may have handed off already.
    let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
}
