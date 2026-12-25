//! MCP protocol behaviour over newline-delimited JSON.

use landfall_agent::mcp::{FakeApprover, McpServer};
use landfall_agent::planner::{PlanContext, PlanStep, Planner};
use landfall_agent::supervisor::{Decision, Supervisor};
use landfall_core::action::{Action, Button};
use landfall_core::policy::Policy;
use landfall_io::{Capture, FakeCapture, FakeInjector, Frame, Injector, IoError};
use serde_json::{json, Value};

fn server_with_capture(capture: FakeCapture, approver: FakeApprover) -> McpServer {
    McpServer::new(
        Supervisor::new(Policy::default()),
        Box::new(capture),
        Box::new(FakeInjector::default()),
        Box::new(approver),
    )
}

fn server_with(approver: FakeApprover) -> McpServer {
    server_with_capture(
        FakeCapture::new(vec![Frame { seq: 1, width: 2, height: 2, bytes: vec![0; 16], ts_ms: 10 }]),
        approver,
    )
}

fn server() -> McpServer {
    server_with(FakeApprover::new(Some(Decision::Approve)))
}

/// A capture that can feed a multi-step loop.
fn frames(count: usize) -> FakeCapture {
    FakeCapture::new(
        (0..count)
            .map(|i| Frame {
                seq: i as u64 + 1,
                width: 2,
                height: 2,
                bytes: vec![0; 16],
                ts_ms: i as u64,
            })
            .collect(),
    )
}

fn request(s: &mut McpServer, id: u64, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
    let out = s.handle_line(&line).expect("a request must get a response");
    serde_json::from_str(&out).unwrap()
}

fn call(s: &mut McpServer, id: u64, name: &str, arguments: Value) -> Value {
    request(s, id, "tools/call", json!({"name": name, "arguments": arguments}))
}

#[test]
fn initialize_reports_server_info() {
    let mut s = server();
    let r = request(&mut s, 1, "initialize", json!({}));
    assert_eq!(r["result"]["serverInfo"]["name"], "landfall");
    assert!(r["result"]["protocolVersion"].is_string());
    assert!(r["result"]["capabilities"]["tools"].is_object());
}

#[test]
fn tools_list_matches_the_catalog() {
    let mut s = server();
    let r = request(&mut s, 2, "tools/list", json!({}));
    let names: Vec<&str> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["desktop_status", "desktop_observe", "desktop_navigate", "desktop_act", "desktop_approve", "desktop_session"]
    );
}

#[test]
fn status_starts_idle() {
    let mut s = server();
    let r = call(&mut s, 3, "desktop_status", json!({}));
    assert_eq!(r["result"]["structuredContent"]["mode"], "idle");
}

#[test]
fn session_start_runs() {
    let mut s = server();
    let r = call(&mut s, 4, "desktop_session", json!({"command": "start"}));
    assert_eq!(r["result"]["structuredContent"]["mode"], "running");
    let r = call(&mut s, 5, "desktop_status", json!({}));
    assert_eq!(r["result"]["structuredContent"]["mode"], "running");
}

fn click_action() -> Value {
    json!({"actions": [{"kind": "click", "x": 1, "y": 2, "button": "left", "count": 1}]})
}

#[test]
fn an_approving_human_channel_injects() {
    let mut s = server();
    call(&mut s, 6, "desktop_session", json!({"command": "start"}));
    let r = call(&mut s, 7, "desktop_act", click_action());
    let results = r["result"]["structuredContent"]["results"].as_array().unwrap();
    assert_eq!(results[0]["approval_request"], 0);
    assert_eq!(results[0]["decision"], "approve");
    assert_eq!(results[1]["injected"]["kind"], "click");
}

#[test]
fn a_denying_human_channel_injects_nothing() {
    let mut s = server_with(FakeApprover::new(Some(Decision::Deny)));
    call(&mut s, 6, "desktop_session", json!({"command": "start"}));
    let r = call(&mut s, 7, "desktop_act", click_action());
    let results = r["result"]["structuredContent"]["results"].as_array().unwrap();
    assert_eq!(results[0]["decision"], "deny");
    assert!(results.iter().all(|v| v.get("injected").is_none()));
}

#[test]
fn no_human_channel_means_no_approval() {
    let mut s = server_with(FakeApprover::new(None));
    call(&mut s, 6, "desktop_session", json!({"command": "start"}));
    let r = call(&mut s, 7, "desktop_act", click_action());
    let results = r["result"]["structuredContent"]["results"].as_array().unwrap();
    assert_eq!(results[0]["decision"], "none");
    assert!(results.iter().all(|v| v.get("injected").is_none()));
}

#[test]
fn mcp_approve_cannot_unlock_an_action() {
    let mut s = server_with(FakeApprover::new(None));
    call(&mut s, 6, "desktop_session", json!({"command": "start"}));
    call(&mut s, 7, "desktop_act", click_action());
    let r = call(&mut s, 8, "desktop_approve", json!({"request_id": 0, "decision": "approve"}));
    assert!(r["result"]["structuredContent"]["notice"].is_string());
    assert!(r["result"]["structuredContent"].get("results").is_none());
}

#[test]
fn act_while_idle_is_blocked() {
    let mut s = server();
    let r = call(&mut s, 9, "desktop_act", json!({"actions": [{"kind": "wait", "ms": 1}]}));
    assert_eq!(r["result"]["structuredContent"]["results"][0]["notice"], "blocked");
}

#[test]
fn observe_returns_frame_metadata() {
    let mut s = server();
    let r = call(&mut s, 10, "desktop_observe", json!({}));
    assert_eq!(r["result"]["structuredContent"]["seq"], 1);
    assert_eq!(r["result"]["structuredContent"]["bytes_len"], 16);
}

#[test]
fn observe_reports_cursor_and_input_mapping() {
    let mut s = server();
    let r = call(&mut s, 11, "desktop_observe", json!({}));
    let meta = &r["result"]["structuredContent"];
    // Cursor is rendered into the frame pixels (embedded); explicit state
    // must still be reported so a model need not guess pixel positions.
    assert_eq!(meta["cursor"]["rendered"], "embedded-in-frame");
    assert!(meta["input_mapping"]["frame_width"].is_number());
    assert!(meta["input_mapping"]["input_width"].is_number());
}

struct CountingCapture {
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    frames: std::collections::VecDeque<Frame>,
}

impl Capture for CountingCapture {
    fn next_frame(&mut self) -> landfall_io::IoResult<Option<Frame>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self.frames.pop_front())
    }
}

struct FlakyCapture {
    calls: usize,
}

impl Capture for FlakyCapture {
    fn next_frame(&mut self) -> landfall_io::IoResult<Option<Frame>> {
        self.calls += 1;
        if self.calls == 1 {
            return Err(landfall_io::IoError::Other("capture timed out".into()));
        }
        Ok(Some(Frame { seq: 7, width: 2, height: 2, bytes: vec![0; 16], ts_ms: 0 }))
    }
}

#[test]
fn repeat_observe_within_300ms_reuses_the_frame() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    let calls = Arc::new(AtomicUsize::new(0));
    let frames: std::collections::VecDeque<Frame> = (0..4)
        .map(|i| Frame { seq: i, width: 2, height: 2, bytes: vec![0; 16], ts_ms: 0 })
        .collect();
    let mut s = McpServer::new(
        Supervisor::new(Policy::default()),
        Box::new(CountingCapture { calls: Arc::clone(&calls), frames }),
        Box::new(FakeInjector::default()),
        Box::new(FakeApprover::new(None)),
    );
    call(&mut s, 50, "desktop_observe", json!({}));
    call(&mut s, 51, "desktop_observe", json!({}));
    assert_eq!(calls.load(Ordering::SeqCst), 1, "second observe must reuse the cached frame");
    // an injected action invalidates the cache
    call(&mut s, 52, "desktop_session", json!({"command": "start"}));
    call(&mut s, 53, "desktop_act", json!({"actions": [{"kind": "wait", "ms": 1}]}));
    call(&mut s, 54, "desktop_observe", json!({}));
    assert_eq!(calls.load(Ordering::SeqCst), 2, "observe after an action must recapture");
}

struct RecordingInjector {
    taken: std::sync::Arc<std::sync::Mutex<Vec<Action>>>,
}

impl Injector for RecordingInjector {
    fn apply(&mut self, action: &Action) -> landfall_io::IoResult<()> {
        self.taken.lock().unwrap().push(action.clone());
        Ok(())
    }
    fn pointer_position(&self) -> Option<(i32, i32)> {
        Some((10, 10))
    }
}

#[test]
fn a_capture_timeout_nudges_the_pointer_and_retries() {
    let taken = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut s = McpServer::new(
        Supervisor::new(Policy::default()),
        Box::new(FlakyCapture { calls: 0 }),
        Box::new(RecordingInjector { taken: std::sync::Arc::clone(&taken) }),
        Box::new(FakeApprover::new(None)),
    );
    let r = call(&mut s, 60, "desktop_observe", json!({}));
    assert_eq!(r["result"]["isError"], false, "{r}");
    let taken = taken.lock().unwrap();
    assert!(taken.iter().any(|a| matches!(a, Action::Move { x: 11, y: 10 })), "{taken:?}");
}

#[test]
fn observe_capture_error_is_flagged() {
    let mut s = server_with_capture(FakeCapture::failing(IoError::Unavailable), FakeApprover::new(None));
    let r = call(&mut s, 30, "desktop_observe", json!({}));
    assert_eq!(r["result"]["isError"], true);
    assert!(r["result"]["structuredContent"]["error"].is_string());
}

#[test]
fn observe_encode_error_is_flagged() {
    // A 2x2 frame with one pixel of data cannot be encoded.
    let bad = Frame { seq: 1, width: 2, height: 2, bytes: vec![0; 4], ts_ms: 0 };
    let mut s = server_with_capture(FakeCapture::new(vec![bad]), FakeApprover::new(None));
    let r = call(&mut s, 31, "desktop_observe", json!({}));
    assert_eq!(r["result"]["isError"], true);
}

#[test]
fn observe_is_refused_after_pause() {
    let mut s = server();
    call(&mut s, 21, "desktop_session", json!({"command": "start"}));
    call(&mut s, 22, "desktop_session", json!({"command": "pause"}));
    let r = call(&mut s, 23, "desktop_observe", json!({}));
    assert_eq!(r["result"]["isError"], true);
}

#[test]
fn observe_can_mark_a_region() {
    use base64::Engine as _;
    let mut s = server();
    let r = call(
        &mut s,
        32,
        "desktop_observe",
        json!({"annotate": {"x": 0, "y": 0, "w": 2, "h": 2}}),
    );
    let content = r["result"]["content"].as_array().unwrap();
    let image = content.iter().find(|p| p["type"] == "image").expect("an image part");
    let data = base64::engine::general_purpose::STANDARD
        .decode(image["data"].as_str().unwrap())
        .unwrap();
    let decoded = image::load_from_memory(&data).unwrap().to_rgba8();
    let pixel = decoded.get_pixel(0, 0).0;
    assert!(pixel[0] > 200 && pixel[1] < 80 && pixel[2] < 80, "marked pixel should be red: {pixel:?}");
}

#[test]
fn unknown_method_is_an_error() {
    let mut s = server();
    let r = request(&mut s, 11, "does/not/exist", json!({}));
    assert_eq!(r["error"]["code"], -32601);
}

#[test]
fn unknown_tool_is_an_error() {
    let mut s = server();
    let r = call(&mut s, 12, "nope", json!({}));
    assert_eq!(r["error"]["code"], -32601);
}

#[test]
fn malformed_json_is_a_parse_error() {
    let mut s = server();
    let r: Value = serde_json::from_str(&s.handle_line("{not json").unwrap()).unwrap();
    assert_eq!(r["error"]["code"], -32700);
}

struct Scripted {
    steps: Vec<PlanStep>,
}

impl Planner for Scripted {
    fn next(&mut self, _context: &PlanContext) -> Result<PlanStep, String> {
        if self.steps.is_empty() {
            return Err("no more steps".into());
        }
        Ok(self.steps.remove(0))
    }
}

struct AlwaysActing;

impl Planner for AlwaysActing {
    fn next(&mut self, _context: &PlanContext) -> Result<PlanStep, String> {
        Ok(PlanStep::Act(vec![Action::Wait { ms: 1 }]))
    }
}

#[test]
fn run_plan_acts_then_finishes() {
    let mut s = server_with_capture(frames(5), FakeApprover::new(Some(Decision::Approve)));
    let mut planner = Scripted {
        steps: vec![
            PlanStep::Act(vec![Action::Click { x: 1, y: 2, button: Button::Left, count: 1 }]),
            PlanStep::Done("all set".into()),
        ],
    };
    assert_eq!(s.run_plan(&mut planner, "goal", 5, true).unwrap(), "all set");
}

#[test]
fn run_plan_stops_at_the_step_cap() {
    let mut s = server_with_capture(frames(5), FakeApprover::new(Some(Decision::Approve)));
    let err = s.run_plan(&mut AlwaysActing, "goal", 3, true).unwrap_err();
    assert!(err.contains("step cap"), "{err}");
}

#[test]
fn run_plan_reports_an_ask() {
    let mut s = server_with(FakeApprover::new(Some(Decision::Approve)));
    let mut planner = Scripted { steps: vec![PlanStep::Ask("which app?".into())] };
    assert_eq!(s.run_plan(&mut planner, "goal", 5, true).unwrap(), "ask: which app?");
}

#[test]
fn audit_records_actions_and_verifies() {
    let path = std::env::temp_dir().join(format!("landfall-audit-{}.jsonl", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    let mut s = server().with_audit(Box::new(file));
    call(&mut s, 40, "desktop_session", json!({"command": "start"}));
    call(&mut s, 41, "desktop_act", click_action());
    drop(s);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"verdict\":\"injected\""), "{text}");
    assert!(landfall_agent::audit::verify(text.as_bytes()).unwrap() >= 1);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn notifications_get_no_response() {
    let mut s = server();
    let line = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();
    assert!(s.handle_line(&line).is_none());
}

#[test]
fn observe_delivers_a_jpeg_image() {
    use base64::Engine as _;
    let mut s = server();
    let r = call(&mut s, 20, "desktop_observe", json!({}));
    let content = r["result"]["content"].as_array().unwrap();
    let image = content.iter().find(|p| p["type"] == "image").expect("an image part");
    assert_eq!(image["mimeType"], "image/jpeg");
    let data = base64::engine::general_purpose::STANDARD
        .decode(image["data"].as_str().unwrap())
        .unwrap();
    assert_eq!(&data[..2], &[0xff, 0xd8], "JPEG magic");
    let decoded = image::load_from_memory(&data).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (2, 2));
}

fn blob_frame(x: u32, y: u32) -> Frame {
    let mut bytes = vec![0u8; (200 * 200 * 4) as usize];
    for i in 0..6 {
        let idx = (((y + i) * 200 + x) * 4) as usize;
        bytes[idx..idx + 4].copy_from_slice(&[255, 255, 255, 255]);
    }
    Frame { seq: 1, width: 200, height: 200, bytes, ts_ms: 0 }
}

#[test]
fn navigate_converges_under_a_distorted_transform() {
    // Scripted renderings for target (100,100): each commanded move lands
    // short (transform ~0.5x+offset); integral correction must converge.
    let frames = vec![
        blob_frame(20, 20),
        blob_frame(60, 60),
        blob_frame(80, 80),
        blob_frame(90, 90),
        blob_frame(95, 95),
        blob_frame(98, 98),
    ];
    let mut s = server_with_capture(FakeCapture::new(frames), FakeApprover::new(Some(Decision::Approve)));
    call(&mut s, 40, "desktop_session", json!({"command": "start"}));
    let r = call(&mut s, 41, "desktop_navigate", json!({"x": 100, "y": 100, "tolerance": 3, "max_iters": 6}));
    let nav = &r["result"]["structuredContent"]["navigate"];
    assert_eq!(nav["success"], true, "nav: {nav}");
    assert_eq!(nav["iterations"].as_array().unwrap().len(), 5);
    assert_eq!(nav["final_detected_frame"]["x"], 98);
    assert_eq!(nav["final_detected_frame"]["y"], 98);
    assert_eq!(r["result"]["isError"], false);
}

#[test]
fn navigate_fails_honestly_when_the_pointer_never_moves() {
    let frames = vec![blob_frame(20, 20), blob_frame(20, 20), blob_frame(20, 20)];
    let mut s = server_with_capture(FakeCapture::new(frames), FakeApprover::new(Some(Decision::Approve)));
    call(&mut s, 42, "desktop_session", json!({"command": "start"}));
    let r = call(&mut s, 43, "desktop_navigate", json!({"x": 100, "y": 100}));
    let nav = &r["result"]["structuredContent"]["navigate"];
    assert_eq!(nav["success"], false, "nav: {nav}");
    assert_eq!(r["result"]["isError"], true);
}
