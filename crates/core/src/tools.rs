//! The MCP tool catalog as pure data.
//!
//! The names and side effects here are the contract that the MCP server, the
//! AgentID wrapper and the documentation all share. Batches of actions are
//! mapped onto the safety gate in `policy`; this module adds no new rules.

use crate::action::Action;
use crate::policy::{decide, Policy, SessionState, Verdict};

/// The five tools Landfall exposes over MCP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolName {
    Status,
    Observe,
    Navigate,
    Act,
    Approve,
    Session,
}

/// What a tool can touch outside the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideEffect {
    /// Reads or changes nothing on the machine.
    None,
    /// Reads the screen.
    Capture,
    /// Injects input events.
    Input,
    /// Starts, pauses or ends the agent session.
    Session,
}

impl ToolName {
    pub const ALL: [ToolName; 6] =
        [ToolName::Status, ToolName::Observe, ToolName::Navigate, ToolName::Act, ToolName::Approve, ToolName::Session];

    pub fn as_str(self) -> &'static str {
        match self {
            ToolName::Status => "desktop_status",
            ToolName::Observe => "desktop_observe",
            ToolName::Navigate => "desktop_navigate",
            ToolName::Act => "desktop_act",
            ToolName::Approve => "desktop_approve",
            ToolName::Session => "desktop_session",
        }
    }

    pub fn side_effect(self) -> SideEffect {
        match self {
            ToolName::Status | ToolName::Approve => SideEffect::None,
            ToolName::Observe => SideEffect::Capture,
            ToolName::Navigate | ToolName::Act => SideEffect::Input,
            ToolName::Session => SideEffect::Session,
        }
    }
}

/// The gate's verdict for each action of a batch, in order.
pub fn batch_verdicts(actions: &[Action], state: &SessionState, policy: &Policy) -> Vec<Verdict> {
    actions.iter().map(|action| decide(action, state, policy)).collect()
}

/// True only if the batch is non-empty and every action is allowed now.
///
/// An empty batch is not "allowed": it is a malformed request. Approval is per
/// batch, not per action - one pre-approved budget covers every action in it -
/// and the caller consumes that budget once after acting.
pub fn batch_is_allowed(actions: &[Action], state: &SessionState, policy: &Policy) -> bool {
    !actions.is_empty()
        && batch_verdicts(actions, state, policy).iter().all(|v| *v == Verdict::Allowed)
}
