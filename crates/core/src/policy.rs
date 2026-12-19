//! The safety gate: a pure decision function.
//!
//! `decide` is deterministic and depends only on its three arguments, so the
//! same inputs always produce the same verdict. It performs no I/O and reads no
//! clock; the caller records the verdict in an audit log outside this crate.
//! This is the module intended to be specified and verified in Rattle.

use crate::action::{classify, Action, Key, Modifiers};
pub use crate::action::Risk;

/// What the policy wants done with a given risk level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    /// Act without asking.
    Auto,
    /// Act if a pre-approved budget exists, otherwise ask the user.
    Ask,
    /// Never act.
    Deny,
}

/// Static configuration of the safety gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub readonly: Approval,
    pub mutating: Approval,
    pub irreversible: Approval,
    /// Key chords treated as irreversible even though they are "just keys".
    pub irreversible_chords: Vec<(Key, Modifiers)>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            readonly: Approval::Auto,
            mutating: Approval::Ask,
            irreversible: Approval::Ask,
            irreversible_chords: vec![
                (Key::Delete, Modifiers { shift: true, ..Modifiers::default() }),
                (Key::Function(4), Modifiers { alt: true, ..Modifiers::default() }),
            ],
        }
    }
}

/// Per-session state that can change the verdict.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionState {
    /// Set when the user takes over or the kill switch fires.
    pub paused: bool,
    /// Remaining actions the user pre-approved (e.g. "yes, do this step").
    pub approvals_left: u32,
}

/// Outcome of the safety gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    NeedsApproval,
    Blocked,
}

/// Decide whether `action` may run now.
///
/// Order matters: a paused session blocks everything, and the risk is mapped
/// to the policy's mode for that risk before the approval budget is consulted.
pub fn decide(action: &Action, state: &SessionState, policy: &Policy) -> Verdict {
    if state.paused {
        return Verdict::Blocked;
    }
    let mode = match classify(action, policy) {
        Risk::ReadOnly => policy.readonly,
        Risk::Mutating => policy.mutating,
        Risk::Irreversible => policy.irreversible,
    };
    match mode {
        Approval::Auto => Verdict::Allowed,
        Approval::Deny => Verdict::Blocked,
        Approval::Ask if state.approvals_left > 0 => Verdict::Allowed,
        Approval::Ask => Verdict::NeedsApproval,
    }
}
