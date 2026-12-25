//! The approval popup's logic, separate from any toolkit.
//!
//! A UI front end (egui, or the terminal card) only renders [`ApprovalUi::card`]
//! and forwards [`UiInput`] values. Every rule - one decision per request, a
//! timeout denies, an edit replaces the payload but keeps the request open -
//! lives here and is tested without a display.

use crate::approval::{render, ApprovalRequest};
use crate::supervisor::Decision;
use landfall_core::action::Action;
use landfall_core::policy::Policy;

/// What the user did in the popup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiInput {
    Approve,
    Deny,
    /// The user changed the actions before deciding.
    Edit(Vec<Action>),
    /// The approval window closed.
    Timeout,
}

/// One pending request and what has been decided about it.
#[derive(Clone, Debug)]
pub struct ApprovalUi {
    request_id: u64,
    actions: Vec<Action>,
    window: Option<String>,
    intent: Option<String>,
    decided: Option<Decision>,
}

impl ApprovalUi {
    pub fn new(request_id: u64, actions: Vec<Action>) -> Self {
        Self { request_id, actions, window: None, intent: None, decided: None }
    }

    /// What the user needs to judge the request: where it happens and why.
    pub fn with_context(mut self, window: Option<&str>, intent: Option<&str>) -> Self {
        self.window = window.map(str::to_string);
        self.intent = intent.map(str::to_string);
        self
    }

    pub fn request_id(&self) -> u64 {
        self.request_id
    }

    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    pub fn decision(&self) -> Option<Decision> {
        self.decided
    }

    /// The card to draw. Pure, so a UI can render it anywhere.
    pub fn card(&self, policy: &Policy) -> String {
        let request = ApprovalRequest {
            request_id: self.request_id,
            window: self.window.as_deref(),
            intent: self.intent.as_deref(),
            actions: &self.actions,
        };
        render(&request, policy)
    }

    /// Apply one input. The first decision wins; later inputs change nothing.
    pub fn handle(&mut self, input: UiInput) -> Option<Decision> {
        if self.decided.is_none() {
            match input {
                UiInput::Approve => self.decided = Some(Decision::Approve),
                UiInput::Deny | UiInput::Timeout => self.decided = Some(Decision::Deny),
                UiInput::Edit(actions) => self.actions = actions,
            }
        }
        self.decided
    }
}

/// Parse the popup binary's stdout: `Approve`, `Deny`, anything else is None.
pub fn parse_popup_output(text: &str) -> Option<Decision> {
    match text.trim() {
        "Approve" => Some(Decision::Approve),
        "Deny" => Some(Decision::Deny),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use landfall_core::action::Button;

    fn click() -> Action {
        Action::Click { x: 1, y: 2, button: Button::Left, count: 1 }
    }

    #[test]
    fn the_first_decision_wins() {
        let mut ui = ApprovalUi::new(1, vec![click()]);
        assert_eq!(ui.handle(UiInput::Approve), Some(Decision::Approve));
        assert_eq!(ui.handle(UiInput::Deny), Some(Decision::Approve));
        assert_eq!(ui.decision(), Some(Decision::Approve));
    }

    #[test]
    fn timeout_denies() {
        let mut ui = ApprovalUi::new(2, vec![click()]);
        assert_eq!(ui.handle(UiInput::Timeout), Some(Decision::Deny));
    }

    #[test]
    fn edit_replaces_the_payload_and_stays_open() {
        let mut ui = ApprovalUi::new(3, vec![click()]);
        assert_eq!(ui.handle(UiInput::Edit(vec![Action::Wait { ms: 1 }])), None);
        assert_eq!(ui.actions(), &[Action::Wait { ms: 1 }]);
        assert_eq!(ui.handle(UiInput::Approve), Some(Decision::Approve));
    }

    #[test]
    fn popup_output_parses_strictly() {
        assert_eq!(parse_popup_output("Approve\n"), Some(Decision::Approve));
        assert_eq!(parse_popup_output("Deny"), Some(Decision::Deny));
        assert_eq!(parse_popup_output("NoDecision"), None);
        assert_eq!(parse_popup_output(""), None);
        assert_eq!(parse_popup_output("approve"), None);
    }

    #[test]
    fn context_is_shown_when_provided() {
        let ui = ApprovalUi::new(5, vec![click()])
            .with_context(Some("Firefox"), Some("send the signup form"));
        let card = ui.card(&Policy::default());
        assert!(card.contains("Window: Firefox"));
        assert!(card.contains("Intent: send the signup form"));
    }

    #[test]
    fn the_card_shows_the_request_and_the_actions() {
        let ui = ApprovalUi::new(9, vec![click()]);
        let card = ui.card(&Policy::default());
        assert!(card.contains("request 9"));
        assert!(card.contains("click left"));
    }
}
