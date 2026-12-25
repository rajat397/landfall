//! The MCP tool catalog is pure data: names, side effects, and how a batch of
//! actions maps onto the safety gate.

use landfall_core::action::{Action, Button};
use landfall_core::policy::{Policy, SessionState, Verdict};
use landfall_core::tools::{batch_is_allowed, batch_verdicts, SideEffect, ToolName};

fn click() -> Action {
    Action::Click { x: 1, y: 1, button: Button::Left, count: 1 }
}

#[test]
fn catalog_is_exact_and_unique() {
    let names: Vec<&str> = ToolName::ALL.iter().map(|t| t.as_str()).collect();
    assert_eq!(
        names,
        ["desktop_status", "desktop_observe", "desktop_navigate", "desktop_act", "desktop_approve", "desktop_session"]
    );
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "tool names must be unique");
}

#[test]
fn only_act_and_navigate_inject_input() {
    for tool in ToolName::ALL {
        if tool == ToolName::Act || tool == ToolName::Navigate {
            assert_eq!(tool.side_effect(), SideEffect::Input);
        } else {
            assert_ne!(tool.side_effect(), SideEffect::Input);
        }
    }
}

#[test]
fn empty_batch_is_not_allowed() {
    assert!(!batch_is_allowed(&[], &SessionState::default(), &Policy::default()));
}

#[test]
fn click_needs_approval_by_default() {
    let actions = [click()];
    assert_eq!(
        batch_verdicts(&actions, &SessionState::default(), &Policy::default()),
        vec![Verdict::NeedsApproval]
    );
}

#[test]
fn preapproved_batch_is_allowed() {
    let state = SessionState { approvals_left: 1, ..SessionState::default() };
    assert!(batch_is_allowed(&[click()], &state, &Policy::default()));
}

#[test]
fn paused_batch_is_blocked() {
    let state = SessionState { paused: true, approvals_left: 9 };
    assert_eq!(
        batch_verdicts(&[Action::Wait { ms: 1 }], &state, &Policy::default()),
        vec![Verdict::Blocked]
    );
}

#[test]
fn one_budget_covers_the_whole_batch_by_design() {
    // Approval is per batch, not per action: the user approves what they see.
    let state = SessionState { approvals_left: 1, ..SessionState::default() };
    assert!(batch_is_allowed(&[click(), click(), click()], &state, &Policy::default()));
}

#[test]
fn one_blocked_action_blocks_the_batch() {
    let policy = Policy::default();
    let state = SessionState { approvals_left: 1, ..SessionState::default() };
    let actions = [click(), Action::Wait { ms: 1 }];
    // Click is allowed by the budget, navigation is allowed by default, so here
    // the batch passes; with a Deny on mutating it must not.
    assert!(batch_is_allowed(&actions, &state, &policy));
    let strict = Policy { mutating: landfall_core::policy::Approval::Deny, ..policy };
    assert!(!batch_is_allowed(&actions, &state, &strict));
}
