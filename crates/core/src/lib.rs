#![forbid(unsafe_code)]
//! Pure core of landfall.
//!
//! This crate has no I/O, no clock, no randomness and no dependencies, so it
//! can be specified and verified in Rattle later. Everything that touches the
//! machine (screen, input, audio, model) lives outside it.

pub mod action;
pub mod policy;
pub mod tools;

pub use action::{classify, Action, Button, Key, Modifiers, Risk};
pub use policy::{decide, Approval, Policy, SessionState, Verdict};
pub use tools::{batch_is_allowed, batch_verdicts, SideEffect, ToolName};
