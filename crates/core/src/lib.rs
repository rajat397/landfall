#![forbid(unsafe_code)]
//! Pure core of skydive-linux.
//!
//! This crate has no I/O, no clock, no randomness and no dependencies, so it
//! can be specified and verified in Rattle later. Everything that touches the
//! machine (screen, input, audio, model) lives outside it.

pub mod action;
pub mod policy;

pub use action::{classify, Action, Button, Key, Modifiers, Risk};
pub use policy::{decide, Approval, Policy, SessionState, Verdict};
