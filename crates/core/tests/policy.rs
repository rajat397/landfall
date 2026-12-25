//! Behavioural specification of the safety core.
//!
//! These tests are the acceptance criteria for M0. They are written against
//! the intended public API and are expected to fail (RED) until the modules
//! exist.

use landfall_core::action::{classify, Action, Button, Key, Modifiers};
use landfall_core::policy::{decide, Approval, Policy, Risk, SessionState, Verdict};

fn click() -> Action {
    Action::Click { x: 10, y: 20, button: Button::Left, count: 1 }
}

fn nav_key() -> Action {
    Action::Key { key: Key::Right, modifiers: Modifiers::default() }
}

fn shift_delete() -> Action {
    Action::Key { key: Key::Delete, modifiers: Modifiers { shift: true, ..Modifiers::default() } }
}

fn sample_actions() -> Vec<Action> {
    vec![
        Action::Move { x: 1, y: 2 },
        click(),
        Action::Scroll { x: 0, y: 0, dx: 0, dy: -3 },
        Action::Type { text: "hello".to_string() },
        Action::Wait { ms: 10 },
        nav_key(),
        shift_delete(),
        Action::OpenApp { name: "settings".to_string() },
        Action::OpenUrl { url: "https://example.com".into() },
    ]
}

#[test]
fn navigation_and_observation_are_readonly() {
    assert_eq!(classify(&nav_key(), &Policy::default()), Risk::ReadOnly);
    assert_eq!(classify(&Action::Move { x: 1, y: 2 }, &Policy::default()), Risk::ReadOnly);
    assert_eq!(
        classify(&Action::Scroll { x: 0, y: 0, dx: 0, dy: 1 }, &Policy::default()),
        Risk::ReadOnly
    );
}

#[test]
fn clicks_and_typing_are_mutating() {
    let policy = Policy::default();
    assert_eq!(classify(&click(), &policy), Risk::Mutating);
    assert_eq!(classify(&Action::Type { text: "hi".into() }, &policy), Risk::Mutating);
}

#[test]
fn configured_chords_are_irreversible() {
    let policy = Policy::default();
    assert_eq!(classify(&shift_delete(), &policy), Risk::Irreversible);
    assert_eq!(
        classify(
            &Action::Key { key: Key::Function(4), modifiers: Modifiers { alt: true, ..Modifiers::default() } },
            &policy
        ),
        Risk::Irreversible
    );
}

#[test]
fn policy_can_clear_irreversible_chords() {
    let policy = Policy { irreversible_chords: vec![], ..Policy::default() };
    assert_eq!(classify(&shift_delete(), &policy), Risk::Mutating);
}

#[test]
fn paused_blocks_every_action() {
    let state = SessionState { paused: true, ..SessionState::default() };
    for action in sample_actions() {
        assert_eq!(decide(&action, &state, &Policy::default()), Verdict::Blocked, "{action:?}");
    }
}

#[test]
fn readonly_is_allowed_by_default() {
    let state = SessionState::default();
    assert_eq!(decide(&nav_key(), &state, &Policy::default()), Verdict::Allowed);
}

#[test]
fn mutating_asks_by_default() {
    let state = SessionState::default();
    assert_eq!(decide(&click(), &state, &Policy::default()), Verdict::NeedsApproval);
}

#[test]
fn preapproved_budget_allows_mutating() {
    let state = SessionState { approvals_left: 1, ..SessionState::default() };
    assert_eq!(decide(&click(), &state, &Policy::default()), Verdict::Allowed);
}

#[test]
fn irreversible_is_blocked_when_policy_denies() {
    let policy = Policy { irreversible: Approval::Deny, ..Policy::default() };
    assert_eq!(decide(&shift_delete(), &SessionState::default(), &policy), Verdict::Blocked);
}

#[test]
fn irreversible_asks_without_budget_and_allows_with_it() {
    let policy = Policy::default();
    assert_eq!(decide(&shift_delete(), &SessionState::default(), &policy), Verdict::NeedsApproval);
    let state = SessionState { approvals_left: 1, ..SessionState::default() };
    assert_eq!(decide(&shift_delete(), &state, &policy), Verdict::Allowed);
}

#[test]
fn extra_modifiers_do_not_evade_an_irreversible_chord() {
    let action = Action::Key {
        key: Key::Delete,
        modifiers: Modifiers { shift: true, ctrl: true, ..Modifiers::default() },
    };
    assert_eq!(classify(&action, &Policy::default()), Risk::Irreversible);
}

#[test]
fn character_keys_are_mutating() {
    let action = Action::Key { key: Key::Char('a'), modifiers: Modifiers::default() };
    assert_eq!(classify(&action, &Policy::default()), Risk::Mutating);
}

#[test]
fn decide_is_total_and_never_panics() {
    // Exhaustive over the sample set under every combination of policy modes
    // and session flags. A panic fails the test.
    let modes = [Approval::Auto, Approval::Ask, Approval::Deny];
    for m1 in modes {
        for m2 in modes {
            let policy = Policy { readonly: m1, mutating: m2, irreversible: m1, ..Policy::default() };
            for paused in [false, true] {
                for approvals_left in [0, 1] {
                    let state = SessionState { paused, approvals_left };
                    for action in sample_actions() {
                        let _ = decide(&action, &state, &policy);
                    }
                }
            }
        }
    }
}

#[test]
fn allowed_implies_policy_permits_the_risk() {
    // Invariant: an Allowed verdict is never returned for a risk whose mode is
    // Deny, and never while paused.
    let policy = Policy { mutating: Approval::Deny, ..Policy::default() };
    let state = SessionState { approvals_left: 9, ..SessionState::default() };
    assert_ne!(decide(&click(), &state, &policy), Verdict::Allowed);
}
