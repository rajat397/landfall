//! Wayland capture: xdg-desktop-portal ScreenCast -> PipeWire via GStreamer.
//!
//! The portal hands back a PipeWire node id and a file descriptor; GStreamer's
//! `pipewiresrc` consumes it and an `appsink` turns buffers into frames. This
//! avoids depending on a PipeWire binding matching the host's version - the
//! GStreamer plugin is built against the installed PipeWire already.
//!
//! The first call shows the portal's consent dialog; the user must share a
//! screen once. Nothing is captured before that.

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::{AppSink, AppSinkCallbacks};
use landfall_io::{Capture, Frame, IoError, IoResult};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::mpsc::{Receiver, SyncSender};
use std::time::{SystemTime, UNIX_EPOCH};

struct Sample {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

pub struct WaylandCapture {
    pipeline: gst::Pipeline,
    samples: Receiver<Sample>,
    // Kept open for the life of the pipeline; pipewiresrc uses the raw fd.
    _portal_fd: OwnedFd,
    /// PipeWire stream node id from the screencast session; the
    /// RemoteDesktop portal needs it to resolve absolute coordinates.
    stream_id: u32,
    width: u32,
    height: u32,
    seq: u64,
}

impl WaylandCapture {
    pub fn connect() -> IoResult<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(other)?;
        Self::connect_on(&runtime)
    }

    /// Connect using a caller-owned runtime. The zbus session connection
    /// spawns its I/O tasks on the first runtime that touches it; dropping
    /// that runtime wedges every later zbus user (they await replies on a
    /// connection whose tasks are dead). Callers combining capture with
    /// other portal clients must share one runtime for the process life.
    pub fn connect_on(runtime: &tokio::runtime::Runtime) -> IoResult<Self> {
        let (node, fd, width, height) = runtime.block_on(open_portal_stream())?;
        Self::from_stream(node, fd, width, height)
    }

    /// Build capture on an already-open portal stream. Used with the combined
    /// RemoteDesktop+ScreenCast session, where one portal session owns both
    /// the stream and the input devices.
    pub fn from_stream(
        node: u32,
        fd: std::os::fd::OwnedFd,
        width: u32,
        height: u32,
    ) -> IoResult<Self> {
        gst::init().map_err(other)?;

        let launch = format!(
            "pipewiresrc fd={} path={} do-timestamp=true ! videoconvert ! \
             video/x-raw,format=RGBA ! appsink name=sink sync=false max-buffers=2 drop=true",
            fd.as_raw_fd(),
            node
        );
        let pipeline = gst::parse::launch(&launch)
            .map_err(other)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| IoError::Unavailable)?;
        let sink = pipeline
            .by_name("sink")
            .ok_or(IoError::Unavailable)?
            .downcast::<AppSink>()
            .map_err(|_| IoError::Unavailable)?;

        let (tx, samples): (SyncSender<Sample>, Receiver<Sample>) = std::sync::mpsc::sync_channel(2);
        sink.set_callbacks(
            AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Error)?;
                    let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                    let caps = sample.caps().ok_or(gst::FlowError::Error)?;
                    let info = caps.structure(0).ok_or(gst::FlowError::Error)?;
                    let width = info.get::<i32>("width").map_err(|_| gst::FlowError::Error)? as u32;
                    let height = info.get::<i32>("height").map_err(|_| gst::FlowError::Error)? as u32;
                    let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
                    // Drop the newest sample if the consumer is behind.
                    let _ = tx.try_send(Sample { width, height, bytes: map.as_slice().to_vec() });
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );

        pipeline.set_state(gst::State::Playing).map_err(other)?;
        Ok(Self { pipeline, samples, _portal_fd: fd, stream_id: node, width, height, seq: 0 })
    }

    /// Logical size of the captured stream, for pointer coordinate space.
    pub fn geometry(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// PipeWire node id of the screencast stream (for portal absolute motion).
    pub fn stream_id(&self) -> u32 {
        self.stream_id
    }
}

impl WaylandCapture {
    fn frame(&mut self, sample: Sample) -> Frame {
        self.seq += 1;
        Frame {
            seq: self.seq,
            width: sample.width,
            height: sample.height,
            bytes: sample.bytes,
            ts_ms: now_ms(),
        }
    }
}

impl Capture for WaylandCapture {
    fn next_frame(&mut self) -> IoResult<Option<Frame>> {
        let sample = self
            .samples
            .recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|err| match err {
                std::sync::mpsc::RecvTimeoutError::Timeout => {
                    IoError::Other("capture timed out".to_string())
                }
                std::sync::mpsc::RecvTimeoutError::Disconnected => IoError::Closed,
            })?;
        Ok(Some(self.frame(sample)))
    }

    /// Waits in short slices so a pause/panic is noticed promptly.
    fn next_frame_cancellable(
        &mut self,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> IoResult<Option<Frame>> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(IoError::Other("capture cancelled".to_string()));
            }
            match self.samples.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(sample) => return Ok(Some(self.frame(sample))),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if std::time::Instant::now() < deadline => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    return Err(IoError::Other("capture timed out".to_string()))
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(IoError::Closed),
            }
        }
    }
}

impl Drop for WaylandCapture {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

async fn open_portal_stream() -> IoResult<(u32, OwnedFd, u32, u32)> {
    use ashpd::desktop::screencast::{
        CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, StartCastOptions,
    };
    use ashpd::desktop::CreateSessionOptions;

    let proxy = Screencast::new().await.map_err(other)?;
    let session = proxy.create_session(CreateSessionOptions::default()).await.map_err(other)?;
    // Reuse the portal's restore token so the share dialog is shown once.
    let restore = read_token();
    proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::EMBEDDED)
                .set_restore_token(restore.as_deref()),
        )
        .await
        .map_err(other)?;
    let request = proxy.start(&session, None, StartCastOptions::default()).await.map_err(other)?;
    let streams = request.response().map_err(other)?;
    if let Some(token) = streams.restore_token() {
        write_token(token);
    }
    let stream = streams.streams().first().ok_or(IoError::Unavailable)?;
    let node = stream.pipe_wire_node_id();
    let (width, height) = stream.size().unwrap_or((1920, 1080));
    let fd = proxy
        .open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default())
        .await
        .map_err(other)?;
    Ok((node, fd, width.max(1) as u32, height.max(1) as u32))
}

/// Where the portal's restore token is kept between runs.
fn token_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state")))?;
    Some(base.join("landfall").join("restore-token"))
}

fn read_token_from(path: &std::path::Path) -> Option<String> {
    let token = std::fs::read_to_string(path).ok()?;
    let token = token.trim().to_string();
    (!token.is_empty()).then_some(token)
}

fn write_token_to(path: &std::path::Path, token: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, token);
}

pub(crate) fn read_token() -> Option<String> {
    read_token_from(&token_path()?)
}

pub(crate) fn write_token(token: &str) {
    if let Some(path) = token_path() {
        write_token_to(&path, token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_token_round_trips() {
        let path = std::env::temp_dir().join(format!("landfall-token-{}", std::process::id()));
        write_token_to(&path, "  token-123\n");
        assert_eq!(read_token_from(&path).as_deref(), Some("token-123"));
        let _ = std::fs::remove_file(&path);
        assert_eq!(read_token_from(&path), None);
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn other(err: impl std::fmt::Debug) -> IoError {
    IoError::Other(format!("{err:?}"))
}
