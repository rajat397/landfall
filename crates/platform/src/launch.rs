//! Application launching through desktop entries.
//!
//! Launching is not motor control: it belongs with semantic actions, not
//! pixels. A name is resolved against `.desktop` entries and activated with
//! `gtk-launch`, which hands off to GDesktopAppInfo (correct session, env and
//! single-instance behaviour). No shell is involved at any point, and the
//! resolved id can only ever come from a real entry on disk.

use landfall_io::{IoError, IoResult};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopEntry {
    /// Desktop id without the `.desktop` suffix, e.g. `google-chrome`.
    pub id: String,
    pub name: String,
}

/// Parse the fields we need from one `.desktop` file's `[Desktop Entry]` group.
/// Localized `Name[...]=` keys are ignored.
pub fn parse_desktop_entry(content: &str) -> Option<String> {
    let mut in_entry = false;
    let mut name: Option<String> = None;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(value) = line.strip_prefix("Name=") {
            name = Some(value.trim().to_string());
        }
        if line == "Hidden=true" || line == "NoDisplay=true" {
            return None;
        }
    }
    name.filter(|name| !name.is_empty())
}

/// Resolve a user-supplied app name to a desktop id.
///
/// Order: exact id, exact display name, then a unique case-insensitive
/// substring of the display name or id. Ambiguity is a miss, not a guess.
pub fn resolve(name: &str, entries: &[DesktopEntry]) -> Option<String> {
    let wanted = name.trim().to_ascii_lowercase();
    if wanted.is_empty() {
        return None;
    }
    let by_id = entries.iter().find(|e| e.id.to_ascii_lowercase() == wanted);
    if let Some(entry) = by_id {
        return Some(entry.id.clone());
    }
    let by_name = entries.iter().find(|e| e.name.to_ascii_lowercase() == wanted);
    if let Some(entry) = by_name {
        return Some(entry.id.clone());
    }
    let partial: Vec<&DesktopEntry> = entries
        .iter()
        .filter(|e| {
            e.name.to_ascii_lowercase().contains(&wanted)
                || e.id.to_ascii_lowercase().contains(&wanted)
        })
        .collect();
    (partial.len() == 1).then(|| partial[0].id.clone())
}

/// Reject anything that could escape the resolver or become an option.
pub fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains('/')
        && !name.contains('\\')
        && !name.chars().any(|c| c.is_control())
}

fn application_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(std::path::PathBuf::from(home).join(".local/share/applications"));
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(std::path::PathBuf::from(xdg).join("applications"));
    }
    for base in ["/usr/local/share", "/usr/share"] {
        dirs.push(std::path::PathBuf::from(base).join("applications"));
    }
    if let Ok(xdg_dirs) = std::env::var("XDG_DATA_DIRS") {
        for dir in xdg_dirs.split(':').filter(|d| !d.is_empty()) {
            dirs.push(std::path::PathBuf::from(dir).join("applications"));
        }
    }
    dirs
}

/// All launchable desktop entries visible on this machine.
pub fn scan_entries() -> Vec<DesktopEntry> {
    scan()
}

fn scan() -> Vec<DesktopEntry> {
    let mut out: Vec<DesktopEntry> = Vec::new();
    for dir in application_dirs() {
        let Ok(read) = std::fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
                continue;
            };
            if out.iter().any(|e: &DesktopEntry| e.id == id) {
                continue; // earlier dir (user) shadows later (system)
            }
            let Ok(content) = std::fs::read_to_string(&path) else { continue };
            if let Some(name) = parse_desktop_entry(&content) {
                out.push(DesktopEntry { id, name });
            }
        }
    }
    out
}

/// Only http(s) URLs may be opened: no file://, no shell tricks.
pub fn valid_url(url: &str) -> bool {
    let url = url.trim();
    (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() > 8
        && url.len() <= 4000
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Open a URL in the default browser via xdg-open. Returns the opener's pid.
pub fn open_url(url: &str) -> IoResult<u32> {
    if !valid_url(url) {
        return Err(IoError::Other(format!("refusing to open {url:?}")));
    }
    let mut launcher = Command::new("xdg-open");
    launcher
        .arg(url.trim())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match launcher.spawn() {
        Ok(mut child) => {
            let pid = child.id();
            let _ = child.try_wait();
            Ok(pid)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(IoError::Unavailable),
        Err(err) => Err(IoError::Other(err.to_string())),
    }
}

/// Resolve and launch an application by name. Returns the launcher's pid.
pub fn launch_app(name: &str) -> IoResult<u32> {
    if !valid_name(name) {
        return Err(IoError::Other(format!("invalid application name {name:?}")));
    }
    let entries = scan();
    let id = resolve(name, &entries)
        .ok_or_else(|| IoError::Other(format!("no desktop application matches {name:?}")))?;

    let mut launcher = Command::new("gtk-launch");
    launcher
        .arg(&id)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut command = match launcher.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(IoError::Unavailable);
        }
        Err(err) => return Err(IoError::Other(err.to_string())),
    };
    // gtk-launch hands off and exits; reap it if it already has.
    let _ = command.try_wait();
    let pid = command.id();
    Ok(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str) -> DesktopEntry {
        DesktopEntry { id: id.into(), name: name.into() }
    }

    #[test]
    fn parses_name_and_skips_hidden() {
        assert_eq!(
            parse_desktop_entry("[Desktop Entry]\nName=Google Chrome\nExec=chrome\n"),
            Some("Google Chrome".into())
        );
        assert_eq!(parse_desktop_entry("[Desktop Entry]\nName=X\nHidden=true\n"), None);
        assert_eq!(parse_desktop_entry("[Other]\nName=X\n"), None);
        // localized name does not shadow the plain one
        assert_eq!(
            parse_desktop_entry("[Desktop Entry]\nName[de]=Chrom\nName=Chrome\n"),
            Some("Chrome".into())
        );
    }

    #[test]
    fn resolves_by_id_then_name_then_unique_substring() {
        let entries = vec![
            entry("google-chrome", "Google Chrome"),
            entry("org.gnome.gedit", "Text Editor"),
            entry("org.gnome.Calculator", "Calculator"),
        ];
        assert_eq!(resolve("google-chrome", &entries).as_deref(), Some("google-chrome"));
        assert_eq!(resolve("Google Chrome", &entries).as_deref(), Some("google-chrome"));
        assert_eq!(resolve("gedit", &entries).as_deref(), Some("org.gnome.gedit"));
        assert_eq!(resolve("calc", &entries).as_deref(), Some("org.gnome.Calculator"));
    }

    #[test]
    fn ambiguous_or_missing_names_do_not_resolve() {
        let entries = vec![entry("a-mail", "Mail One"), entry("b-mail", "Mail Two")];
        assert_eq!(resolve("mail", &entries), None);
        assert_eq!(resolve("no-such-app", &entries), None);
        assert_eq!(resolve("  ", &entries), None);
    }

    #[test]
    fn only_plain_http_urls_are_valid() {
        assert!(valid_url("https://example.com/a?b=1"));
        assert!(valid_url("http://127.0.0.1:4097/session"));
        assert!(!valid_url("file:///etc/passwd"));
        assert!(!valid_url("javascript:alert(1)"));
        assert!(!valid_url("https://exa mple.com"));
        assert!(!valid_url("-oProxyCommand=evil"));
        assert!(!valid_url(""));
    }

    #[test]
    fn dangerous_names_are_invalid() {
        assert!(!valid_name(""));
        assert!(!valid_name("../evil"));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("-rf"));
        assert!(!valid_name("bad\u{0}name"));
        assert!(valid_name("Google Chrome"));
        assert!(valid_name("gedit"));
    }
}
