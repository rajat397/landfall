//! Behavioural spec of the supervisor: a pure state machine that decides what
//! runs, what waits for approval, and what never runs.

use landfall_agent::supervisor::{Command, Decision, Effect, Event, Mode, Notice, Supervisor};
use landfall_core::action::{Action, Button, Key, Modifiers};
use landfall_core::policy::{Approval, Policy};

fn click() -> Action {
    Action::Click { x: 1, y: 2, button: Button::Left, count: 1 }
}

fn wait() -> Action {
    Action::Wait { ms: 5 }
}

fn nav() -> Action {
    Action::Key { key: Key::Right, modifiers: Modifiers::default() }
}

fn shift_delete() -> Action {
    Action::Key { key: Key::Delete, modifiers: Modifiers { shift: true, ..Modifiers::default() } }
}

fn running() -> Supervisor {
    let mut s = Supervisor::new(Policy::default());
    let _ = s.handle(Event::Command(Command::Start));
    s
}

#[test]
fn starts_idle_then_runs() {
    let mut s = Supervisor::new(Policy::default());
    assert_eq!(s.mode(), Mode::Idle);
    assert_eq!(s.handle(Event::Command(Command::Start)), vec![Effect::Notice(Notice::Running)]);
    assert_eq!(s.mode(), Mode::Running);
}

#[test]
fn readonly_proposal_injects_directly() {
    let mut s = running();
    assert_eq!(
        s.handle(Event::Proposal(vec![nav(), wait()])),
        vec![Effect::Inject(nav()), Effect::Inject(wait())]
    );
}

#[test]
fn mutating_proposal_asks_then_approve_injects() {
    let mut s = running();
    let effects = s.handle(Event::Proposal(vec![click()]));
    assert_eq!(effects, vec![Effect::AskApproval { request_id: 0, actions: vec![click()] }]);
    assert_eq!(s.pending(), Some(0));
    assert_eq!(
        s.handle(Event::Approval { request_id: 0, decision: Decision::Approve }),
        vec![Effect::Inject(click())]
    );
    assert_eq!(s.pending(), None);
}

#[test]
fn deny_injects_nothing() {
    let mut s = running();
    s.handle(Event::Proposal(vec![click()]));
    assert_eq!(
        s.handle(Event::Approval { request_id: 0, decision: Decision::Deny }),
        vec![Effect::Notice(Notice::ApprovalDenied)]
    );
}

#[test]
fn blocked_batch_injects_nothing() {
    let policy = Policy { irreversible: Approval::Deny, ..Policy::default() };
    let mut s = Supervisor::new(policy);
    s.handle(Event::Command(Command::Start));
    assert_eq!(
        s.handle(Event::Proposal(vec![wait(), shift_delete()])),
        vec![Effect::Notice(Notice::Blocked)]
    );
}

#[test]
fn preapproved_budget_injects_and_is_consumed() {
    let mut s = Supervisor::new(Policy::default()).with_approvals(1);
    s.handle(Event::Command(Command::Start));
    assert_eq!(s.handle(Event::Proposal(vec![click()])), vec![Effect::Inject(click())]);
    assert!(matches!(
        s.handle(Event::Proposal(vec![click()])).as_slice(),
        [Effect::AskApproval { .. }]
    ));
}

#[test]
fn physical_input_pauses_and_cancels_pending() {
    let mut s = running();
    s.handle(Event::Proposal(vec![click()]));
    assert_eq!(
        s.handle(Event::PhysicalInput),
        vec![Effect::Notice(Notice::ApprovalCancelled), Effect::Notice(Notice::Paused)]
    );
    assert_eq!(s.mode(), Mode::Paused);
    assert_eq!(s.pending(), None);
}

#[test]
fn paused_proposal_is_blocked() {
    let mut s = running();
    s.handle(Event::Command(Command::Pause));
    assert_eq!(s.handle(Event::Proposal(vec![wait()])), vec![Effect::Notice(Notice::Blocked)]);
}

#[test]
fn approval_after_pause_is_discarded() {
    let mut s = running();
    s.handle(Event::Proposal(vec![click()]));
    s.handle(Event::Command(Command::Pause));
    assert_eq!(s.handle(Event::Approval { request_id: 0, decision: Decision::Approve }), vec![]);
}

#[test]
fn timeout_denies() {
    let mut s = running();
    s.handle(Event::Proposal(vec![click()]));
    assert_eq!(
        s.handle(Event::ApprovalTimedOut { request_id: 0 }),
        vec![Effect::Notice(Notice::ApprovalTimedOut)]
    );
    assert_eq!(s.pending(), None);
}

#[test]
fn mismatched_request_id_is_ignored() {
    let mut s = running();
    s.handle(Event::Proposal(vec![click()]));
    assert_eq!(s.handle(Event::Approval { request_id: 99, decision: Decision::Approve }), vec![]);
    assert_eq!(s.pending(), Some(0), "the real request must still be pending");
}

#[test]
fn panic_halts_and_clears() {
    let mut s = running();
    s.handle(Event::Proposal(vec![click()]));
    assert_eq!(s.handle(Event::Command(Command::Panic)), vec![Effect::Notice(Notice::Stopped)]);
    assert_eq!(s.mode(), Mode::Stopped);
    assert_eq!(s.pending(), None);
    assert_eq!(s.handle(Event::Proposal(vec![wait()])), vec![Effect::Notice(Notice::Blocked)]);
}

#[test]
fn a_second_proposal_does_not_overwrite_a_pending_approval() {
    let mut s = running();
    s.handle(Event::Proposal(vec![click()]));
    assert_eq!(
        s.handle(Event::Proposal(vec![Action::Type { text: "x".into() }])),
        vec![Effect::Notice(Notice::ApprovalPending)]
    );
    assert_eq!(s.pending(), Some(0), "the original request is still the one pending");
}

#[test]
fn empty_proposal_is_rejected() {
    let mut s = running();
    assert_eq!(s.handle(Event::Proposal(vec![])), vec![Effect::Notice(Notice::ProposalEmpty)]);
}
