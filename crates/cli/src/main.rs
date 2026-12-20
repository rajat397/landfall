//! The `landfall` binary.
//!
//! `landfall mcp` speaks MCP over stdio. On Wayland it captures through the
//! ScreenCast portal and injects through uinput; on X11 it uses XShm and XTest.
//! It opens no network listener: the client that spawns it is the only way in,
//! and AgentID can wrap it for authorization and receipts.

use landfall_agent::mcp::{Approver, McpServer};
use landfall_agent::planner::{OpenAiCompatible, PlanContext, Planner, Transport};
use landfall_agent::supervisor::{Decision, Supervisor};
use landfall_core::action::Action;
use landfall_core::policy::Policy;
use landfall_io::{Capture, Injector};
use landfall_platform::uinput::UinputInjector;
use landfall_platform::wayland::WaylandCapture;
use landfall_platform::x11::X11;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let outcome = match args.get(1).map(String::as_str) {
        Some("mcp") => run_mcp(),
        Some("plan") => {
            let goal = args[2..].join(" ");
            if goal.trim().is_empty() {
                Err("usage: landfall plan <goal>".to_string())
            } else {
                run_plan(&goal)
            }
        }
        Some("run") => {
            let goal = args[2..].join(" ");
            if goal.trim().is_empty() {
                Err("usage: landfall run <goal>".to_string())
            } else {
                run_agent(&goal)
            }
        }
        _ => Err(
            "usage: landfall mcp | landfall plan <goal>\n\n\
             mcp  speaks MCP over stdio (Wayland: portal + uinput; X11: XShm + XTest)\n\
             plan asks a model for the next step of a goal"
                .to_string(),
        ),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("landfall: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Blocking HTTP through ureq. The only networked code in the binary.
struct UreqTransport;

impl Transport for UreqTransport {
    fn post_json(
        &mut self,
        url: &str,
        headers: &[(String, String)],
        body: &str,
    ) -> Result<String, String> {
        let mut request = ureq::post(url);
        for (name, value) in headers {
            request = request.set(name, value);
        }
        match request.send_string(body) {
            Ok(response) => response.into_string().map_err(|e| e.to_string()),
            // Keep the server's own explanation; "404" alone is useless.
            Err(ureq::Error::Status(code, response)) => {
                let detail = response.into_string().unwrap_or_default();
                Err(format!("HTTP {code}: {}", detail.trim()))
            }
            Err(err) => Err(err.to_string()),
        }
    }
}

/// One planning step against an OpenAI-compatible endpoint.
///
/// Configuration comes from the environment so keys never appear in argv:
/// LANDFALL_BASE_URL (default the local Ollama), LANDFALL_MODEL,
/// LANDFALL_API_KEY (optional for local models).
fn run_plan(goal: &str) -> Result<(), String> {
    let base = std::env::var("LANDFALL_BASE_URL")
        .unwrap_or_else(|_| "http://localhost:11434/v1".to_string());
    let model = std::env::var("LANDFALL_MODEL").unwrap_or_else(|_| "qwen2.5:3b".to_string());
    let key = std::env::var("LANDFALL_API_KEY").unwrap_or_default();
    let mut planner = OpenAiCompatible::new(UreqTransport, base, model, key);
    let context = PlanContext { goal: goal.to_string(), ..PlanContext::default() };
    let step = planner.next(&context)?;
    println!("{step:?}");
    Ok(())
}

/// Asks the human on the controlling terminal, a channel the model cannot see
/// or write. No terminal means no approval.
struct TtyApprover;

impl Approver for TtyApprover {
    fn ask(&mut self, request_id: u64, actions: &[Action]) -> Option<Decision> {
        use std::io::{BufRead, Write};
        let tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").ok()?;
        let mut out = &tty;
        let request =
            landfall_agent::approval::ApprovalRequest { request_id, window: None, intent: None, actions };
        write!(out, "\n{}", landfall_agent::approval::render(&request, &Policy::default())).ok()?;
        out.flush().ok()?;
        let mut line = String::new();
        std::io::BufReader::new(&tty).read_line(&mut line).ok()?;
        match line.trim() {
            "y" | "yes" => Some(Decision::Approve),
            "n" | "no" => Some(Decision::Deny),
            _ => None,
        }
    }
}

fn build_server() -> Result<McpServer, String> {
    let wayland = std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland");
    let (capture, injector): (Box<dyn Capture>, Box<dyn Injector>) = if wayland {
        let capture = WaylandCapture::connect().map_err(|e| format!("wayland capture: {e:?}"))?;
        let (width, height) = capture.geometry();
        let injector = UinputInjector::create(width, height).map_err(|e| {
            format!("uinput injector: {e:?} (needs the udev rule and the input group)")
        })?;
        (Box::new(capture), Box::new(injector))
    } else {
        let capture = X11::connect().map_err(|e| format!("x11 capture: {e:?}"))?;
        let injector = X11::connect().map_err(|e| format!("x11 injector: {e:?}"))?;
        (Box::new(capture), Box::new(injector))
    };
    // Supervised runs without a terminal can pre-approve a number of batches.
    // Never a default: LANDFALL_AUTO_APPROVE must be set explicitly.
    let approvals = std::env::var("LANDFALL_AUTO_APPROVE")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    Ok(McpServer::new(
        Supervisor::new(Policy::default()).with_approvals(approvals),
        capture,
        injector,
        Box::new(TtyApprover),
    ))
}

fn run_mcp() -> Result<(), String> {
    build_server()?
        .serve(std::io::BufReader::new(std::io::stdin()), std::io::stdout().lock())
        .map_err(|e| e.to_string())
}

/// Standalone mode: the model plans, Landfall sees, gates and acts.
fn run_agent(goal: &str) -> Result<(), String> {
    let mut server = build_server()?;
    let base = std::env::var("LANDFALL_BASE_URL")
        .unwrap_or_else(|_| "http://localhost:11434/v1".to_string());
    let model = std::env::var("LANDFALL_MODEL").unwrap_or_else(|_| "qwen2.5:3b".to_string());
    let key = std::env::var("LANDFALL_API_KEY").unwrap_or_default();
    let mut planner = OpenAiCompatible::new(UreqTransport, base, model, key);
    let outcome = server.run_plan(&mut planner, goal, 20, std::env::var("LANDFALL_NO_IMAGE").is_err())?;
    println!("{outcome}");
    Ok(())
}
