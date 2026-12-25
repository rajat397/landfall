#![forbid(unsafe_code)]
//! OS boundary traits for Landfall, with deterministic fakes.
//!
//! The supervisor depends on these traits only, never on a real backend, so a
//! whole session can be replayed headless. Real backends (X11, the Wayland
//! portal, uinput, cpal) live in `landfall-platform` and implement the same
//! traits.

use landfall_core::action::Action;
use std::collections::VecDeque;

/// One captured screen frame. `bytes` is encoded in the format the capture
/// backend negotiated (e.g. JPEG or raw BGRA); the caller decodes it.
///
/// This is the in-process transport type. `landfall-protocol` has the JSON wire
/// mirror (`FrameMeta`), which carries metadata only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub ts_ms: u64,
}

/// One chunk of microphone audio, 16-bit PCM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioChunk {
    pub seq: u64,
    pub sample_rate: u32,
    pub channels: u8,
    pub ts_ms: u64,
    pub samples: Vec<i16>,
}

/// A rectangle to draw, with optional label text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub text: String,
}

/// Every way a backend can fail. Failures are typed so the supervisor can fail
/// closed and print an actionable message instead of guessing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IoError {
    /// The backend is not available on this host.
    Unavailable,
    /// The OS refused access (permissions, portal consent).
    PermissionDenied,
    /// The stream or device ended.
    Closed,
    /// Anything else, with the backend's own text.
    Other(String),
}

impl std::fmt::Display for IoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IoError::Unavailable => write!(f, "the backend is not available on this host"),
            IoError::PermissionDenied => write!(f, "permission denied"),
            IoError::Closed => write!(f, "the stream or device ended"),
            IoError::Other(text) => write!(f, "{text}"),
        }
    }
}

impl std::error::Error for IoError {}

pub type IoResult<T> = Result<T, IoError>;

pub trait Capture {
    /// The next frame, or `None` if the stream ended.
    fn next_frame(&mut self) -> IoResult<Option<Frame>>;

    /// Like [`Capture::next_frame`], but gives up (with an error) once `cancel`
    /// is raised. Backends that can wait should override this; the default
    /// keeps backends that cannot interrupt correct, just not preemptible.
    fn next_frame_cancellable(
        &mut self,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> IoResult<Option<Frame>> {
        let _ = cancel;
        self.next_frame()
    }
}

pub trait Injector {
    /// Apply one action. A failure must leave the machine state unknown, so the
    /// caller must stop the batch rather than continue.
    fn apply(&mut self, action: &Action) -> IoResult<()>;

    /// The pointer position this injector last commanded, in input
    /// coordinates, when it is known exactly. Backends that cannot know
    /// (or have not synced) return `None`; callers must not guess.
    fn pointer_position(&self) -> Option<(i32, i32)> {
        None
    }

    /// The input coordinate space size `(width, height)`, or `(0, 0)` when
    /// unknown. Observation code uses this to map frame pixels to input
    /// coordinates explicitly instead of assuming they coincide.
    fn input_size(&self) -> (u32, u32) {
        (0, 0)
    }
}

pub trait Overlay {
    fn draw(&mut self, annotations: &[Annotation]) -> IoResult<()>;
}

pub trait AudioIn {
    fn next_chunk(&mut self) -> IoResult<Option<AudioChunk>>;
}

// --- Fakes: deterministic, no OS access, used by the supervisor's tests. ---

/// Replays a fixed list of frames, or fails every call with a fixed error.
#[derive(Clone, Debug, Default)]
pub struct FakeCapture {
    frames: VecDeque<Frame>,
    fail: Option<IoError>,
}

impl FakeCapture {
    pub fn new(frames: Vec<Frame>) -> Self {
        Self { frames: frames.into(), fail: None }
    }

    pub fn failing(error: IoError) -> Self {
        Self { frames: VecDeque::new(), fail: Some(error) }
    }
}

impl Capture for FakeCapture {
    fn next_frame(&mut self) -> IoResult<Option<Frame>> {
        if let Some(error) = &self.fail {
            return Err(error.clone());
        }
        Ok(self.frames.pop_front())
    }
}

/// Records applied actions, or fails every call with a fixed error.
#[derive(Clone, Debug, Default)]
pub struct FakeInjector {
    taken: Vec<Action>,
    fail: Option<IoError>,
}

impl FakeInjector {
    pub fn failing(error: IoError) -> Self {
        Self { taken: Vec::new(), fail: Some(error) }
    }

    pub fn taken(&self) -> &[Action] {
        &self.taken
    }
}

impl Injector for FakeInjector {
    fn apply(&mut self, action: &Action) -> IoResult<()> {
        if let Some(error) = &self.fail {
            return Err(error.clone());
        }
        self.taken.push(action.clone());
        Ok(())
    }
}

/// Records drawn annotations.
#[derive(Clone, Debug, Default)]
pub struct FakeOverlay {
    drawn: Vec<Annotation>,
}

impl FakeOverlay {
    pub fn drawn(&self) -> &[Annotation] {
        &self.drawn
    }
}

impl Overlay for FakeOverlay {
    fn draw(&mut self, annotations: &[Annotation]) -> IoResult<()> {
        self.drawn.extend_from_slice(annotations);
        Ok(())
    }
}

/// Replays a fixed list of audio chunks.
#[derive(Clone, Debug, Default)]
pub struct FakeAudioIn {
    chunks: VecDeque<AudioChunk>,
}

impl FakeAudioIn {
    pub fn new(chunks: Vec<AudioChunk>) -> Self {
        Self { chunks: chunks.into() }
    }
}

impl AudioIn for FakeAudioIn {
    fn next_chunk(&mut self) -> IoResult<Option<AudioChunk>> {
        Ok(self.chunks.pop_front())
    }
}
