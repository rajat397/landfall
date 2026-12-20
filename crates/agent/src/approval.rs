//! The approval card: what the human sees before an action runs.
//!
//! Pure formatting, so the card is tested without a terminal. Typed text is
//! redacted by default; the caller decides whether to show it raw.

use landfall_core::action::{classify, Action, Button, Key, Modifiers};
use landfall_core::policy::{Policy, Risk};

/// The facts a human needs to decide.
#[derive(Clone, Debug)]
pub struct ApprovalRequest<'a> {
    pub request_id: u64,
    pub window: Option<&'a str>,
    pub intent: Option<&'a str>,
    pub actions: &'a [Action],
}

/// Render the card. Ends with the prompt, so the caller only reads a line.
pub fn render(request: &ApprovalRequest<'_>, policy: &Policy) -> String {
    let mut out = format!("Approval needed for request {}\n", request.request_id);
    if let Some(window) = request.window {
        out.push_str(&format!("Window: {window}\n"));
    }
    if let Some(intent) = request.intent {
        out.push_str(&format!("Intent: {intent}\n"));
    }
    let mut irreversible = false;
    for (index, action) in request.actions.iter().enumerate() {
        let risk = classify(action, policy);
        irreversible |= risk == Risk::Irreversible;
        out.push_str(&format!(
            "  {}. [{}] {}\n",
            index + 1,
            risk_label(risk),
            describe(action)
        ));
    }
    if irreversible {
        out.push_str("WARNING: this includes an irreversible action.\n");
    }
    out.push_str("[y]es [n]o: ");
    out
}

fn risk_label(risk: Risk) -> &'static str {
    match risk {
        Risk::ReadOnly => "read-only",
        Risk::Mutating => "mutating",
        Risk::Irreversible => "IRREVERSIBLE",
    }
}

/// Human-readable action, with typed text redacted.
fn describe(action: &Action) -> String {
    match action {
        Action::Move { x, y } => format!("move pointer to ({x}, {y})"),
        Action::Click { x, y, button, count } => format!(
            "click {} {} time(s) at ({x}, {y})",
            match button {
                Button::Left => "left",
                Button::Middle => "middle",
                Button::Right => "right",
            },
            (*count).max(1)
        ),
        Action::Scroll { dx, dy, .. } => format!("scroll by ({dx}, {dy})"),
        Action::Type { text } => format!("type \"<redacted, {} chars>\"", text.chars().count()),
        Action::Key { key, modifiers } => format!("press {}{}", modifier_prefix(*modifiers), key_name(*key)),
        Action::Wait { ms } => format!("wait {ms} ms"),
        Action::OpenApp { name } => format!("open app \"{name}\""),
    }
}

fn modifier_prefix(modifiers: Modifiers) -> String {
    let mut out = String::new();
    if modifiers.ctrl {
        out.push_str("ctrl+");
    }
    if modifiers.alt {
        out.push_str("alt+");
    }
    if modifiers.shift {
        out.push_str("shift+");
    }
    if modifiers.meta {
        out.push_str("meta+");
    }
    out
}

fn key_name(key: Key) -> String {
    match key {
        Key::Enter => "enter".into(),
        Key::Escape => "escape".into(),
        Key::Tab => "tab".into(),
        Key::Backspace => "backspace".into(),
        Key::Delete => "delete".into(),
        Key::Space => "space".into(),
        Key::Up => "up".into(),
        Key::Down => "down".into(),
        Key::Left => "left".into(),
        Key::Right => "right".into(),
        Key::Home => "home".into(),
        Key::End => "end".into(),
        Key::PageUp => "pageup".into(),
        Key::PageDown => "pagedown".into(),
        Key::Function(n) => format!("f{n}"),
        Key::Char(c) => c.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(actions: &[Action]) -> ApprovalRequest<'_> {
        ApprovalRequest { request_id: 7, window: Some("Editor"), intent: Some("fill in the form"), actions }
    }

    #[test]
    fn card_names_every_action_and_the_request() {
        let actions = [Action::Click { x: 1, y: 2, button: Button::Left, count: 1 }, Action::Wait { ms: 5 }];
        let card = render(&request(&actions), &Policy::default());
        assert!(card.contains("request 7"));
        assert!(card.contains("Window: Editor"));
        assert!(card.contains("Intent: fill in the form"));
        assert!(card.contains("1. [mutating] click left 1 time(s) at (1, 2)"));
        assert!(card.contains("2. [read-only] wait 5 ms"));
        assert!(card.ends_with("[y]es [n]o: "));
    }

    #[test]
    fn typed_text_is_redacted() {
        let actions = [Action::Type { text: "hunter2".into() }];
        let card = render(&request(&actions), &Policy::default());
        assert!(!card.contains("hunter2"));
        assert!(card.contains("redacted, 7 chars"));
    }

    #[test]
    fn irreversible_actions_are_warned_about() {
        let actions = [Action::Key {
            key: Key::Delete,
            modifiers: Modifiers { shift: true, ..Modifiers::default() },
        }];
        let card = render(&request(&actions), &Policy::default());
        assert!(card.contains("IRREVERSIBLE"));
        assert!(card.contains("WARNING"));
        assert!(card.contains("shift+delete"));
    }
}
