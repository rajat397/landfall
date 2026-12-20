//! The session supervisor: a pure state machine.
//!
//! It owns the session mode, the pending approval request and the remaining
//! approval budget, and turns events into effects. It performs no I/O, so the
//! whole session logic is testable headless; the runtime that carries out the
//! effects lives elsewhere.
//!
//! Safety invariants:
//! - nothing is injected unless every action in the batch is allowed;
//! - a physical user input pauses the session and cancels a pending approval;
//! - an approval that arrives after a pause is discarded;
//! - an approval for an unknown request id is ignored, never applied.

use landfall_core::action::{classify, Action, Risk};
use landfall_core::policy::{Policy, SessionState, Verdict};
use landfall_core::tools::batch_verdicts;

/// The session's high-level mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Idle,
    Running,
    Paused,
    Stopped,
}

/// A request the user or the MCP client makes about the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Start,
    Pause,
    Resume,
    Stop,
    Panic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Deny,
}

/// Everything that can happen to the supervisor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Command(Command),
    /// The planner wants to run a batch of actions.
    Proposal(Vec<Action>),
    /// The user answered an approval request.
    Approval { request_id: u64, decision: Decision },
    /// The approval window expired.
    ApprovalTimedOut { request_id: u64 },
    /// The user touched the mouse or keyboard.
    PhysicalInput,
}

/// What the runtime should do as a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Inject(Action),
    AskApproval { request_id: u64, actions: Vec<Action> },
    Notice(Notice),
}

/// User-visible state changes, also useful in the audit log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Running,
    Paused,
    Stopped,
    Blocked,
    ProposalEmpty,
    ApprovalDenied,
    ApprovalTimedOut,
    ApprovalCancelled,
    ApprovalPending,
}

#[derive(Clone, Debug)]
struct Pending {
    request_id: u64,
    actions: Vec<Action>,
}

#[derive(Clone, Debug)]
pub struct Supervisor {
    policy: Policy,
    mode: Mode,
    approvals_left: u32,
    next_request: u64,
    pending: Option<Pending>,
}

impl Supervisor {
    pub fn new(policy: Policy) -> Self {
        Self { policy, mode: Mode::Idle, approvals_left: 0, next_request: 0, pending: None }
    }

    /// Pre-approve `n` batches (used when the user says "go ahead").
    pub fn with_approvals(mut self, n: u32) -> Self {
        self.approvals_left = n;
        self
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Remaining pre-approved batches (one per batch, not per action).
    pub fn approvals_left(&self) -> u32 {
        self.approvals_left
    }

    /// The request id currently waiting for an answer, if any.
    pub fn pending(&self) -> Option<u64> {
        self.pending.as_ref().map(|p| p.request_id)
    }

    pub fn handle(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Command(Command::Start) if self.mode == Mode::Idle => {
                self.mode = Mode::Running;
                vec![Effect::Notice(Notice::Running)]
            }
            Event::Command(Command::Pause) if self.mode == Mode::Running => {
                let mut effects = self.cancel_pending();
                self.mode = Mode::Paused;
                effects.push(Effect::Notice(Notice::Paused));
                effects
            }
            Event::Command(Command::Resume) if self.mode == Mode::Paused => {
                self.mode = Mode::Running;
                vec![Effect::Notice(Notice::Running)]
            }
            Event::Command(Command::Stop) | Event::Command(Command::Panic) => {
                self.cancel_pending();
                self.mode = Mode::Stopped;
                vec![Effect::Notice(Notice::Stopped)]
            }
            Event::PhysicalInput if self.mode == Mode::Running => {
                let mut effects = self.cancel_pending();
                self.mode = Mode::Paused;
                effects.push(Effect::Notice(Notice::Paused));
                effects
            }
            Event::Proposal(actions) => self.propose(actions),
            Event::Approval { request_id, decision } => self.answer(request_id, decision),
            Event::ApprovalTimedOut { request_id } => {
                if self.take_pending(request_id) {
                    vec![Effect::Notice(Notice::ApprovalTimedOut)]
                } else {
                    vec![]
                }
            }
            _ => vec![],
        }
    }

    fn propose(&mut self, actions: Vec<Action>) -> Vec<Effect> {
        if self.mode != Mode::Running {
            return vec![Effect::Notice(Notice::Blocked)];
        }
        if actions.is_empty() {
            return vec![Effect::Notice(Notice::ProposalEmpty)];
        }
        let state = SessionState { paused: false, approvals_left: self.approvals_left };
        let verdicts = batch_verdicts(&actions, &state, &self.policy);
        if verdicts.iter().any(|v| *v == Verdict::Blocked) {
            return vec![Effect::Notice(Notice::Blocked)];
        }
        if verdicts.iter().any(|v| *v == Verdict::NeedsApproval) {
            // Never replace a request the user may already be looking at.
            if self.pending.is_some() {
                return vec![Effect::Notice(Notice::ApprovalPending)];
            }
            let request_id = self.next_request;
            self.next_request += 1;
            self.pending = Some(Pending { request_id, actions: actions.clone() });
            return vec![Effect::AskApproval { request_id, actions }];
        }
        let used_budget = actions.iter().any(|a| classify(a, &self.policy) != Risk::ReadOnly);
        if used_budget {
            self.approvals_left = self.approvals_left.saturating_sub(1);
        }
        actions.into_iter().map(Effect::Inject).collect()
    }

    fn answer(&mut self, request_id: u64, decision: Decision) -> Vec<Effect> {
        let matches = self.pending.as_ref().is_some_and(|p| p.request_id == request_id);
        if !matches {
            return vec![];
        }
        // A pause between asking and answering voids the approval.
        if self.mode != Mode::Running {
            self.pending = None;
            return vec![Effect::Notice(Notice::Blocked)];
        }
        let pending = self.pending.take().expect("checked above");
        match decision {
            Decision::Approve => pending.actions.into_iter().map(Effect::Inject).collect(),
            Decision::Deny => vec![Effect::Notice(Notice::ApprovalDenied)],
        }
    }

    fn take_pending(&mut self, request_id: u64) -> bool {
        if self.pending.as_ref().is_some_and(|p| p.request_id == request_id) {
            self.pending = None;
            true
        } else {
            false
        }
    }

    fn cancel_pending(&mut self) -> Vec<Effect> {
        if self.pending.take().is_some() {
            vec![Effect::Notice(Notice::ApprovalCancelled)]
        } else {
            vec![]
        }
    }
}
