//! The MCP server: newline-delimited JSON-RPC over stdio.
//!
//! It owns no platform code. Capture and injection arrive as trait objects, so
//! the protocol layer is tested with fakes and the real backends are wired in
//! by the binary. Every tool call is routed through the supervisor, which means
//! the safety gate applies even to actions proposed from inside model-written
//! code (Code Mode callers).

use crate::audit::AuditLog;
use crate::planner::{PlanContext, PlanStep, Planner};
use crate::supervisor::{Command, Decision, Effect, Event, Mode, Notice, Supervisor};
use landfall_core::action::{Action, Button};
use landfall_core::tools::ToolName;
use base64::Engine as _;
use landfall_io::{Capture, Frame, Injector};
use landfall_protocol::ActionDto;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

/// MCP protocol revision this server speaks.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// The human approval channel.
///
/// Deliberately separate from MCP: the model can call tools, but it can
/// neither see nor write this channel. `None` means no human is reachable, and
/// the request is denied (fail closed).
pub trait Approver {
    fn ask(&mut self, request_id: u64, actions: &[Action]) -> Option<Decision>;
}

/// Scripted approver for headless tests.
pub struct FakeApprover {
    decision: Option<Decision>,
    pub asked: Vec<u64>,
}

impl FakeApprover {
    pub fn new(decision: Option<Decision>) -> Self {
        Self { decision, asked: Vec::new() }
    }
}

impl Approver for FakeApprover {
    fn ask(&mut self, request_id: u64, _actions: &[Action]) -> Option<Decision> {
        self.asked.push(request_id);
        self.decision
    }
}

pub struct McpServer {
    supervisor: Supervisor,
    capture: Box<dyn Capture>,
    injector: Box<dyn Injector>,
    approver: Box<dyn Approver>,
    /// Raised by the reader thread when the user asks to pause or panic, so a
    /// running batch can be interrupted instead of waiting for it to finish.
    preempt: Arc<AtomicBool>,
    /// Optional hash-chained record of what ran and how it was decided.
    audit: Option<AuditLog<Box<dyn Write + Send>>>,
    /// Last captured frame and when. Reused for 300 ms so repeat observes in
    /// one model turn do not each pay a capture + encode.
    last_frame: Option<(Frame, std::time::Instant)>,
}

impl McpServer {
    pub fn new(
        supervisor: Supervisor,
        capture: Box<dyn Capture>,
        injector: Box<dyn Injector>,
        approver: Box<dyn Approver>,
    ) -> Self {
        Self {
            supervisor,
            capture,
            injector,
            approver,
            preempt: Arc::new(AtomicBool::new(false)),
            audit: None,
            last_frame: None,
        }
    }

    /// Record actions and verdicts to `writer` as a hash-chained log.
    pub fn with_audit(mut self, writer: Box<dyn Write + Send>) -> Self {
        self.audit = Some(AuditLog::new(writer));
        self
    }

    /// The flag the takeover watcher raises on physical input.
    pub fn preempt_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.preempt)
    }

    /// Capture a frame, reusing a just-taken one. On a timeout (a settled
    /// screen emits no damage frames) nudge the pointer 1px to force damage
    /// and retry once.
    fn grab_frame(&mut self) -> landfall_io::IoResult<Option<Frame>> {
        if let Some((frame, taken)) = &self.last_frame {
            if taken.elapsed() < std::time::Duration::from_millis(300) {
                return Ok(Some(frame.clone()));
            }
        }
        let result = self.capture.next_frame_cancellable(&self.preempt);
        let result = match result {
            Err(err) if err.to_string().contains("timed out") => {
                if let Some((x, y)) = self.injector.pointer_position() {
                    let _ = self.injector.apply(&Action::Move {
                        x: (x.max(0) as u32).saturating_add(1),
                        y: y.max(0) as u32,
                    });
                }
                self.capture.next_frame_cancellable(&self.preempt)
            }
            other => other,
        };
        if let Ok(Some(frame)) = &result {
            self.last_frame = Some((frame.clone(), std::time::Instant::now()));
        }
        result
    }

    fn record(&mut self, tool: &str, detail: &str, verdict: &str) {
        if let Some(audit) = &mut self.audit {
            let _ = audit.record(now_ms(), tool, detail, verdict);
        }
    }

    /// Handle one JSON-RPC line. Returns a response line, or `None` for
    /// notifications (which have no `id`).
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let value: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => return Some(error_response(Value::Null, -32700, "parse error")),
        };
        let id = value.get("id").cloned();
        let method = match value.get("method").and_then(Value::as_str) {
            Some(method) => method.to_string(),
            None => {
                return id.map(|id| error_response(id, -32600, "invalid request"));
            }
        };
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        let outcome = self.dispatch(&method, params);
        let id = id?;
        Some(match outcome {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
            Err((code, message)) => error_response(id, code, &message),
        })
    }

    /// Serve until EOF. Each response is flushed before the next read.
    ///
    /// A reader thread owns the input so that a pause/panic request is noticed
    /// while an earlier action is still running (see `preempt`).
    pub fn serve<R: BufRead + Send + 'static, W: Write>(
        &mut self,
        reader: R,
        mut writer: W,
    ) -> std::io::Result<()> {
        let (tx, lines) = mpsc::channel::<String>();
        let preempt = Arc::clone(&self.preempt);
        std::thread::spawn(move || {
            let mut reader = reader;
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if is_control(&line) {
                            preempt.store(true, Ordering::SeqCst);
                        }
                        if tx.send(line.clone()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        for line in lines {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(response) = self.handle_line(trimmed) {
                writeln!(writer, "{response}")?;
                writer.flush()?;
            }
        }
        Ok(())
    }

    /// Standalone loop: capture, plan, gate, act - until the planner is done,
    /// asks something, or the step cap is hit.
    ///
    /// The safety gate is the same one the MCP path uses: the planner has no
    /// privileged route to the injector.
    pub fn run_plan(
        &mut self,
        planner: &mut dyn Planner,
        goal: &str,
        max_steps: u32,
        include_image: bool,
    ) -> Result<String, String> {
        let started = self.supervisor.handle(Event::Command(Command::Start));
        let _ = self.run_effects(started);
        let mut context = PlanContext { goal: goal.to_string(), ..PlanContext::default() };
        for _ in 0..max_steps {
            let frame = match self.grab_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => return Err("capture ended".to_string()),
                Err(err) => return Err(format!("capture failed: {err}")),
            };
            eprintln!("landfall: captured frame {} ({}x{})", frame.seq, frame.width, frame.height);
            context.observation = Some(format!("{}x{}", frame.width, frame.height));
            // Text-only models reject image parts, so it is the caller's call.
            context.image = if include_image {
                Some(encode_for_model(&frame).ok_or("could not encode the frame")?)
            } else {
                None
            };
            let step = planner.next_with_retry(&context)?;
            eprintln!("landfall: step {step:?}");
            match step {
                PlanStep::Act(actions) => {
                    let effects = self.supervisor.handle(Event::Proposal(actions.clone()));
                    let result = self.run_effects(effects);
                    context.history.push(format!("{actions:?} -> {result}"));
                }
                PlanStep::Ask(text) => return Ok(format!("ask: {text}")),
                PlanStep::Done(text) => return Ok(text),
            }
        }
        Err(format!("step cap {max_steps} reached"))
    }

    fn dispatch(&mut self, method: &str, params: Value) -> Result<Value, (i64, String)> {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "landfall", "version": env!("CARGO_PKG_VERSION")},
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tool_definitions()})),
            "tools/call" => self.call_tool(params),
            other => Err((-32601, format!("method not found: {other}"))),
        }
    }

    fn call_tool(&mut self, params: Value) -> Result<Value, (i64, String)> {
        // Physical input wins before anything else is decided.
        if self.preempt.swap(false, Ordering::SeqCst) {
            let _ = self.supervisor.handle(Event::Command(Command::Pause));
        }
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or((-32602, "missing tool name".to_string()))?
            .to_string();
        let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let structured = match name.as_str() {
            "desktop_status" => json!({
                "mode": mode_str(self.supervisor.mode()),
                "pending": self.supervisor.pending(),
                "tools": ToolName::ALL.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
            }),
            "desktop_session" => {
                let command = match args.get("command").and_then(Value::as_str) {
                    Some("start") => Command::Start,
                    Some("pause") => Command::Pause,
                    Some("resume") => Command::Resume,
                    Some("stop") => Command::Stop,
                    Some("panic") => Command::Panic,
                    Some(other) => return Err((-32602, format!("unknown command {other:?}"))),
                    None => return Err((-32602, "missing command".to_string())),
                };
                let effects = self.supervisor.handle(Event::Command(command));
                let results = self.run_effects(effects);
                let pointer = match self.injector.pointer_position() {
                    Some((x, y)) => json!({"x": x, "y": y, "synced": true}),
                    None => serde_json::Value::Null,
                };
                json!({"mode": mode_str(self.supervisor.mode()), "results": results, "pointer": pointer})
            }
            "desktop_act" => {
                let actions = parse_actions(&args)?;
                let effects = self.supervisor.handle(Event::Proposal(actions));
                let results = self.run_effects(effects);
                json!({"mode": mode_str(self.supervisor.mode()), "results": results})
            }
            // The model must never be able to approve its own actions, so this
            // path no longer reaches the supervisor. Approvals come from the
            // human channel (`Approver`) only.
            "desktop_approve" => json!({
                "notice": "approvals are handled by the user on the terminal, not over MCP",
                "pending": self.supervisor.pending(),
            }),
            "desktop_navigate" => {
                // Calibration moves the real pointer: only in a running session.
                match self.supervisor.mode() {
                    Mode::Running => {}
                    Mode::Idle => return Ok(tool_error("session not running; call desktop_session start first")),
                    _ => return Ok(tool_error("session is not active; start desktop_session first")),
                }
                let tx = args["x"].as_i64().unwrap_or(0) as i32;
                let ty = args["y"].as_i64().unwrap_or(0) as i32;
                let tol = args.get("tolerance").and_then(Value::as_i64).unwrap_or(3).clamp(0, 500);
                let max_iters = args.get("max_iters").and_then(Value::as_i64).unwrap_or(6).clamp(1, 12) as usize;
                let then_click = args.get("then_click").and_then(Value::as_bool).unwrap_or(false);
                let (iw, ih) = self.injector.input_size();
                let mut before = match self.capture.next_frame_cancellable(&self.preempt) {
                    Ok(Some(f)) => f,
                    Ok(None) => return Ok(tool_error("capture stream ended")),
                    Err(e) => return Ok(tool_error(&format!("capture failed: {e}"))),
                };
                let target_in = (tx, ty);
                let mut commanded = target_in;
                let mut attempts: Vec<Value> = Vec::new();
                let mut prev: Option<((i32, i32), (i32, i32))> = None; // (commanded, detected) last iteration
                let mut success = false;
                let mut final_detected: Option<(i32, i32)> = None;
                let mut clicked = false;
                for i in 0..max_iters {
                    if self.preempt.load(Ordering::SeqCst) {
                        attempts.push(json!({"iteration": i + 1, "notice": "preempted by user takeover"}));
                        break;
                    }
                    let effects = self.supervisor.handle(Event::Proposal(vec![Action::Move {
                        x: commanded.0.max(0) as u32,
                        y: commanded.1.max(0) as u32,
                    }]));
                    self.run_effects(effects);
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    let after = match self.capture.next_frame_cancellable(&self.preempt) {
                        Ok(Some(f)) => f,
                        _ => break,
                    };
                    let (fw, fh) = (after.width as i32, after.height as i32);
                    let to_frame = |(ix, iy): (i32, i32)| -> (i32, i32) {
                        (
                            if iw > 0 { ((ix.max(0) as i64 * fw as i64) / iw as i64) as i32 } else { ix },
                            if ih > 0 { ((iy.max(0) as i64 * fh as i64) / ih as i64) as i32 } else { iy },
                        )
                    };
                    let target_f = to_frame(target_in);
                    let expected_f = to_frame(commanded);
                    let detected = crate::navigate::detect_cursor(&before, &after, expected_f, 220);
                    let mut entry = json!({
                        "iteration": i + 1,
                        "commanded": {"x": commanded.0, "y": commanded.1},
                        "detected_frame": detected.map(|(x, y)| json!({"x": x, "y": y})).unwrap_or(Value::Null),
                    });
                    match detected {
                        None => {
                            entry["error"] = json!("cursor not detected in frame diff; pointer may be ignored by the compositor");
                            attempts.push(entry);
                            before = after;
                            break;
                        }
                        Some(d) => {
                            final_detected = Some(d);
                            let errx = (target_f.0 - d.0) as f64;
                            let erry = (target_f.1 - d.1) as f64;
                            let dist = errx.hypot(erry).round() as i64;
                            entry["error_px"] = json!(dist);
                            let gain = match prev {
                                Some((pc, pd)) => crate::navigate::secant_gain(pc, pd, expected_f, d),
                                None => (1.0, 1.0),
                            };
                            entry["gain"] = json!({"x": gain.0, "y": gain.1});
                            attempts.push(entry);
                            before = after;
                            if dist <= tol {
                                success = true;
                                break;
                            }
                            let next_f = crate::navigate::next_command_with_gain(expected_f, d, target_f, gain);
                            prev = Some((expected_f, d));
                            commanded = if iw > 0 && ih > 0 {
                                (
                                    ((next_f.0.max(0) as i64 * iw as i64) / fw.max(1) as i64) as i32,
                                    ((next_f.1.max(0) as i64 * ih as i64) / fh.max(1) as i64) as i32,
                                )
                            } else {
                                next_f
                            };
                        }
                    }
                }
                if success && then_click {
                    let effects = self.supervisor.handle(Event::Proposal(vec![Action::Click {
                        x: commanded.0.max(0) as u32,
                        y: commanded.1.max(0) as u32,
                        button: Button::Left,
                        count: 1,
                    }]));
                    self.run_effects(effects);
                    clicked = true;
                }
                let nav = json!({
                    "target": {"x": tx, "y": ty},
                    "success": success,
                    "tolerance_px": tol,
                    "iterations": attempts,
                    "final_detected_frame": final_detected.map(|(x, y)| json!({"x": x, "y": y})).unwrap_or(Value::Null),
                    "final_commanded": {"x": commanded.0, "y": commanded.1},
                    "clicked": clicked,
                });
                return Ok(json!({
                    "content": [{"type": "text", "text": nav.to_string()}],
                    "structuredContent": {"navigate": nav},
                    "isError": !success,
                }));
            }
            "desktop_observe" => {
                // A paused or stopped session must not keep watching the screen.
                if matches!(self.supervisor.mode(), Mode::Paused | Mode::Stopped) {
                    return Ok(json!({
                        "content": [{"type": "text", "text": "capture refused: session is not active"}],
                        "structuredContent": {"error": "session is not active"},
                        "isError": true,
                    }));
                }
                match self.grab_frame() {
                Ok(Some(mut frame)) => {
                    // Explicit pointer state: where the injector last put the
                    // cursor, mapped into this frame's pixels. The cursor
                    // glyph itself is rendered into the frame (embedded
                    // mode); these numbers mean a model never has to guess
                    // its position by eyeballing the picture.
                    let (iw, ih) = self.injector.input_size();
                    let frame_cursor = self.injector.pointer_position().map(|(ix, iy)| {
                        let fx = if iw > 0 {
                            ((ix.max(0) as u32).saturating_mul(frame.width) / iw).min(frame.width.saturating_sub(1))
                        } else {
                            ix.max(0) as u32
                        };
                        let fy = if ih > 0 {
                            ((iy.max(0) as u32).saturating_mul(frame.height) / ih).min(frame.height.saturating_sub(1))
                        } else {
                            iy.max(0) as u32
                        };
                        (ix, iy, fx, fy)
                    });
                    // Optional region marker, drawn into the pixels the model sees.
                    if let Some(note) = args.get("annotate") {
                        let annotation = landfall_io::Annotation {
                            x: note["x"].as_u64().unwrap_or(0) as u32,
                            y: note["y"].as_u64().unwrap_or(0) as u32,
                            w: note["w"].as_u64().unwrap_or(0) as u32,
                            h: note["h"].as_u64().unwrap_or(0) as u32,
                            text: String::new(),
                        };
                        // Annotated frames also carry a 100px ruler and a
                        // crosshair at the known cursor position, so target
                        // coordinates can be read straight off the pixels.
                        // Ruler first: the caller's region stays on top.
                        crate::annotate::draw_ruler(&mut frame, [255, 255, 0, 255]);
                        crate::annotate::draw(&mut frame, &[annotation], [255, 0, 0, 255]);
                        if let Some((_, _, fx, fy)) = frame_cursor {
                            crate::annotate::draw_crosshair(&mut frame, fx, fy, [255, 255, 0, 255], 24);
                        }
                    }
                    let jpeg = match encode_for_model(&frame) {
                        Some(jpeg) => jpeg,
                        None => return Ok(tool_error("could not encode the frame")),
                    };
                    let mut meta = json!({
                        "seq": frame.seq,
                        "width": frame.width,
                        "height": frame.height,
                        "ts_ms": frame.ts_ms,
                        "bytes_len": frame.bytes.len(),
                    });
                    meta["cursor"] = match frame_cursor {
                        Some((ix, iy, fx, fy)) => json!({
                            "x": ix, "y": iy, "frame_x": fx, "frame_y": fy,
                            "synced": true, "rendered": "embedded-in-frame",
                            "shape": "see-cursor-crop",
                        }),
                        None => json!({
                            "x": null, "y": null, "synced": false,
                            "rendered": "embedded-in-frame", "shape": "unknown",
                        }),
                    };
                    meta["input_mapping"] = json!({
                        "input_width": iw,
                        "input_height": ih,
                        "frame_width": frame.width,
                        "frame_height": frame.height,
                        "scale_x": if iw > 0 { bearer(frame.width as f64 / iw as f64) } else { serde_json::Value::Null },
                        "scale_y": if ih > 0 { bearer(frame.height as f64 / ih as f64) } else { serde_json::Value::Null },
                    });
                    // The model needs the picture, not only its size.
                    let image = json!({
                        "type": "image",
                        "data": jpeg,
                        "mimeType": "image/jpeg",
                    });
                    let mut content = vec![
                        serde_json::Value::Object([("type".to_string(), serde_json::json!("text")), ("text".to_string(), serde_json::json!(meta.to_string()))].into_iter().collect()),
                        image,
                    ];
                    // Enlarged cursor close-up: the exact glyph (arrow, hand,
                    // text, ...) at the reported position, so hover/click
                    // state is explicit instead of inferred from full-frame
                    // pixels at reading size.
                    if let Some((_, _, fx, fy)) = frame_cursor {
                        if let Some(crop) = crate::annotate::crop(&frame, fx, fy, 96, 4) {
                            if let Some(crop_png) = encode_png(&crop) {
                                content.push(json!({"type": "text", "text": format!("cursor crop: 96x96 frame pixels around ({fx},{fy}), scaled 4x, nearest-neighbour")}));
                                content.push(json!({
                                    "type": "image",
                                    "data": base64::engine::general_purpose::STANDARD.encode(crop_png),
                                    "mimeType": "image/png",
                                }));
                            }
                        }
                    }
                    return Ok(json!({
                        "content": content,
                        "structuredContent": meta,
                        "isError": false,
                    }));
                }
                Ok(None) => json!({"frame": null}),
                Err(err) => return Ok(tool_error(&format!("capture failed: {err}"))),
                }
            }
            other => return Err((-32601, format!("unknown tool: {other}"))),
        };
        Ok(json!({
            "content": [{"type": "text", "text": structured.to_string()}],
            "structuredContent": structured,
            "isError": false,
        }))
    }

    fn run_effects(&mut self, effects: Vec<Effect>) -> Value {
        let mut out = Vec::new();
        for effect in effects {
            // A pause/panic that arrived while an earlier effect ran wins.
            if self.preempt.swap(false, Ordering::SeqCst) {
                let _ = self.supervisor.handle(Event::Command(Command::Pause));
                out.push(json!({"notice": "preempted"}));
                break;
            }
            match effect {
                Effect::Inject(action) => {
                    self.last_frame = None;
                    // Waiting is sliced so a preemption is noticed promptly.
                    if let Action::Wait { ms } = &action {
                        let mut left = u64::from(*ms);
                        while left > 0 && !self.preempt.load(Ordering::SeqCst) {
                            let step = left.min(20);
                            std::thread::sleep(std::time::Duration::from_millis(step));
                            left -= step;
                        }
                        if self.preempt.load(Ordering::SeqCst) {
                            let _ = self.supervisor.handle(Event::Command(Command::Pause));
                            out.push(json!({"notice": "preempted"}));
                            break;
                        }
                        out.push(json!({"waited": ms}));
                        continue;
                    }
                    let encoded = encode_action(&action);
                    match self.injector.apply(&action) {
                        Ok(()) => {
                            self.record("act", &format!("{action:?}"), "injected");
                            out.push(json!({"injected": encoded}));
                        }
                        Err(err) => {
                            self.record("act", &format!("{action:?}"), "failed");
                            out.push(json!({"error": format!("{err:?}")}));
                            break;
                        }
                    }
                }
                Effect::AskApproval { request_id, actions } => {
                    let decision = self.approver.ask(request_id, &actions);
                    let verdict = match decision {
                        Some(Decision::Approve) => "approved",
                        Some(Decision::Deny) => "denied",
                        None => "no_channel",
                    };
                    self.record("approve", &format!("request {request_id}"), verdict);
                    let follow = match decision {
                        Some(decision) => {
                            self.supervisor.handle(Event::Approval { request_id, decision })
                        }
                        None => self.supervisor.handle(Event::ApprovalTimedOut { request_id }),
                    };
                    out.push(json!({
                        "approval_request": request_id,
                        "decision": match decision {
                            Some(Decision::Approve) => "approve",
                            Some(Decision::Deny) => "deny",
                            None => "none",
                        },
                        "actions": actions.iter().map(encode_action).collect::<Vec<_>>(),
                    }));
                    if let Value::Array(more) = self.run_effects(follow) {
                        out.extend(more);
                    }
                }
                Effect::Notice(notice) => out.push(json!({"notice": notice_str(&notice)})),
            }
        }
        Value::Array(out)
    }
}

/// A tool result that reports failure honestly (`isError: true`).
fn tool_error(message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "structuredContent": {"error": message},
        "isError": true,
    })
}

fn bearer(v: f64) -> serde_json::Value {
    serde_json::json!(v)
}

/// Encode a captured frame as PNG. Frames are RGBA, four bytes per pixel.
fn encode_png(frame: &Frame) -> Option<Vec<u8>> {
    use image::ImageEncoder as _;
    // The encoder panics on a mismatched buffer, so validate first.
    let expected = (frame.width as usize).checked_mul(frame.height as usize)?.checked_mul(4)?;
    if frame.bytes.len() != expected {
        return None;
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&frame.bytes, frame.width, frame.height, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(out)
}

/// A frame small enough to send to a model: at most 1280 wide, JPEG.
///
/// Full-resolution PNGs are wasteful and some providers' safety screening
/// times out on them. Returns base64.
pub fn encode_for_model(frame: &Frame) -> Option<String> {
    use image::ImageEncoder as _;
    let expected = (frame.width as usize).checked_mul(frame.height as usize)?.checked_mul(4)?;
    if frame.bytes.len() != expected {
        return None;
    }
    let rgba = image::RgbaImage::from_raw(frame.width, frame.height, frame.bytes.clone())?;
    let rgb = image::DynamicImage::ImageRgba8(rgba).to_rgb8();
    let scaled = if rgb.width() > 1280 {
        let height = (u64::from(rgb.height()) * 1280 / u64::from(rgb.width())).max(1) as u32;
        image::imageops::resize(&rgb, 1280, height, image::imageops::FilterType::Triangle)
    } else {
        rgb
    };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 70)
        .encode_image(&scaled)
        .ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(out))
}

fn encode_action(action: &Action) -> Value {
    serde_json::to_value(ActionDto::from(action)).unwrap_or(Value::Null)
}

fn parse_actions(args: &Value) -> Result<Vec<Action>, (i64, String)> {
    let items = args
        .get("actions")
        .and_then(Value::as_array)
        .ok_or((-32602, "actions must be an array".to_string()))?;
    let mut actions = Vec::with_capacity(items.len());
    for item in items {
        let dto: ActionDto = serde_json::from_value(item.clone())
            .map_err(|err| (-32602, format!("bad action: {err}")))?;
        actions.push(dto.to_core().map_err(|err| (-32602, err))?);
    }
    Ok(actions)
}

/// True for a pause/panic/stop request, so the reader can raise the flag early.
fn is_control(line: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    if value.get("method").and_then(Value::as_str) != Some("tools/call") {
        return false;
    }
    let params = value.get("params");
    if params.and_then(|p| p.get("name")).and_then(Value::as_str) != Some("desktop_session") {
        return false;
    }
    matches!(
        params
            .and_then(|p| p.get("arguments"))
            .and_then(|a| a.get("command"))
            .and_then(Value::as_str),
        Some("pause") | Some("panic") | Some("stop")
    )
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn mode_str(mode: Mode) -> &'static str {
    match mode {
        Mode::Idle => "idle",
        Mode::Running => "running",
        Mode::Paused => "paused",
        Mode::Stopped => "stopped",
    }
}

fn notice_str(notice: &Notice) -> &'static str {
    match notice {
        Notice::Running => "running",
        Notice::Paused => "paused",
        Notice::Stopped => "stopped",
        Notice::Blocked => "blocked",
        Notice::ProposalEmpty => "proposal_empty",
        Notice::ApprovalDenied => "approval_denied",
        Notice::ApprovalTimedOut => "approval_timed_out",
        Notice::ApprovalCancelled => "approval_cancelled",
        Notice::ApprovalPending => "approval_pending",
    }
}

fn empty_schema() -> Value {
    json!({"type": "object", "properties": {}, "additionalProperties": false})
}

/// One definition per catalog entry, so `tools/list` can never drift from
/// `ToolName::ALL`.
fn tool_definitions() -> Value {
    Value::Array(
        ToolName::ALL
            .iter()
            .map(|tool| {
                let (description, schema) = match tool {
                    ToolName::Status => (
                        "Report the session mode, any pending approval request, and the tool list.",
                        empty_schema(),
                    ),
                    ToolName::Observe => (
                        "Capture the screen as a JPEG image (downscaled), optionally marking a region.",
                        json!({
                            "type": "object",
                            "properties": {"annotate": {
                                "type": "object",
                                "properties": {
                                    "x": {"type": "integer"}, "y": {"type": "integer"},
                                    "w": {"type": "integer"}, "h": {"type": "integer"}
                                },
                                "required": ["x", "y", "w", "h"],
                                "additionalProperties": false
                            }},
                            "additionalProperties": false
                        }),
                    ),
                    ToolName::Navigate => (
                        "Closed-loop pointer navigation: move to (x,y) in input coordinates, measure the rendered cursor from frame pixels, correct, and repeat until within tolerance. Optionally click on arrival. Fails honestly when the pointer does not move.",
                        json!({
                            "type": "object",
                            "properties": {
                                "x": {"type": "integer"},
                                "y": {"type": "integer"},
                                "tolerance": {"type": "integer"},
                                "max_iters": {"type": "integer"},
                                "then_click": {"type": "boolean"}
                            },
                            "required": ["x", "y"],
                            "additionalProperties": false
                        }),
                    ),
                    ToolName::Act => (
                        "Propose a batch of input actions. Each action passes the safety gate; the whole batch runs only if every action is allowed.",
                        json!({
                            "type": "object",
                            "properties": {"actions": {"type": "array", "items": {"type": "object"}, "minItems": 1}},
                            "required": ["actions"],
                            "additionalProperties": false
                        }),
                    ),
                    ToolName::Approve => (
                        "Report the pending approval request. Approvals are made by the user on the terminal, never over MCP.",
                        empty_schema(),
                    ),
                    ToolName::Session => (
                        "Start, pause, resume, stop or panic the desktop session.",
                        json!({
                            "type": "object",
                            "properties": {"command": {"type": "string", "enum": ["start", "pause", "resume", "stop", "panic"]}},
                            "required": ["command"],
                            "additionalProperties": false
                        }),
                    ),
                };
                json!({"name": tool.as_str(), "description": description, "inputSchema": schema})
            })
            .collect(),
    )
}

fn error_response(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

#[cfg(test)]
mod tests {
    use super::is_control;

    #[test]
    fn pause_and_panic_are_control() {
        for command in ["pause", "panic", "stop"] {
            let line = format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"desktop_session","arguments":{{"command":"{command}"}}}}}}"#
            );
            assert!(is_control(&line), "{command}");
        }
    }

    #[test]
    fn ordinary_lines_are_not_control() {
        assert!(!is_control(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"desktop_observe","arguments":{}}}"#
        ));
        assert!(!is_control(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"desktop_session","arguments":{"command":"start"}}}"#
        ));
        assert!(!is_control(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#));
        assert!(!is_control("not json"));
    }

    #[test]
    fn physical_input_pauses_the_session_before_the_next_call() {
        use super::*;
        let mut server = McpServer::new(
            Supervisor::new(landfall_core::policy::Policy::default()),
            Box::new(landfall_io::FakeCapture::new(vec![])),
            Box::new(landfall_io::FakeInjector::default()),
            Box::new(FakeApprover::new(None)),
        );
        let start = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"desktop_session","arguments":{"command":"start"}}}"#;
        let _ = server.handle_line(start);
        server.preempt.store(true, Ordering::SeqCst);
        let status = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"desktop_status","arguments":{}}}"#;
        let out = server.handle_line(status).expect("response");
        let value: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["result"]["structuredContent"]["mode"], "paused");
    }

    #[test]
    fn model_frames_are_downscaled_jpeg() {
        use base64::Engine as _;
        let frame = landfall_io::Frame { seq: 1, width: 2, height: 2, bytes: vec![0; 16], ts_ms: 0 };
        let data = super::encode_for_model(&frame).expect("encode");
        let bytes = base64::engine::general_purpose::STANDARD.decode(data).unwrap();
        assert_eq!(&bytes[..2], &[0xff, 0xd8], "JPEG magic");
    }
}
