//! The actions an agent may take, and their base risk.
//!
//! Everything here is pure data: no coordinates are validated against a screen
//! and nothing is executed. The boundary crates translate these values into
//! real input events.

use crate::policy::Policy;

/// Keyboard modifiers held during a key press.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl Modifiers {
    pub fn is_empty(&self) -> bool {
        !(self.ctrl || self.alt || self.shift || self.meta)
    }

    /// True when `self` holds every modifier in `required` (superset match),
    /// which makes chord matching conservative: extra modifiers do not evade it.
    pub fn contains(&self, required: &Modifiers) -> bool {
        (self.ctrl || !required.ctrl)
            && (self.alt || !required.alt)
            && (self.shift || !required.shift)
            && (self.meta || !required.meta)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Function(u8),
    Char(char),
}

impl Key {
    /// Keys that only move a cursor or selection and cannot modify content.
    pub fn is_navigation(&self) -> bool {
        matches!(
            self,
            Key::Up
                | Key::Down
                | Key::Left
                | Key::Right
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
                | Key::Tab
        )
    }
}

/// One primitive input action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Move { x: u32, y: u32 },
    Click { x: u32, y: u32, button: Button, count: u8 },
    Scroll { x: u32, y: u32, dx: i32, dy: i32 },
    Type { text: String },
    Key { key: Key, modifiers: Modifiers },
    Wait { ms: u32 },
    OpenApp { name: String },
    OpenUrl { url: String },
}

/// How much an action can change the user's machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    /// Observes or navigates; cannot change content.
    ReadOnly,
    /// Changes state, generally recoverable.
    Mutating,
    /// Known-destructive: permanent delete, closing unsaved work, quitting.
    Irreversible,
}

/// Classify `action` against `policy`.
///
/// Read-only is deliberately narrow: only pointer motion, scrolling, waiting
/// and unmodified navigation keys qualify. Everything unrecognized is at least
/// `Mutating`, so a new action variant fails safe rather than open.
pub fn classify(action: &Action, policy: &Policy) -> Risk {
    match action {
        Action::Move { .. } | Action::Scroll { .. } | Action::Wait { .. } => Risk::ReadOnly,
        Action::Key { key, modifiers } if modifiers.is_empty() && key.is_navigation() => {
            Risk::ReadOnly
        }
        Action::Key { key, modifiers }
            if policy
                .irreversible_chords
                .iter()
                .any(|(k, m)| k == key && modifiers.contains(m)) =>
        {
            Risk::Irreversible
        }
        Action::Click { .. } | Action::Type { .. } | Action::Key { .. } | Action::OpenApp { .. }
        | Action::OpenUrl { .. } => {
            Risk::Mutating
        }
    }
}
