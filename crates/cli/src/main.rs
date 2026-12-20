//! The `landfall` binary.
//!
//! `landfall mcp` speaks MCP over stdio. On Wayland it captures through the
//! ScreenCast portal and injects through uinput; on X11 it uses XShm and XTest.
//! It opens no network listener: the client that spawns it is the only way in,
//! and AgentID can wrap it for authorization and receipts.

use landfall_agent::mcp::{Approver, McpServer};
use landfall_agent::supervisor::{Decision, Supervisor};
use landfall_core::action::Action;
use landfall_core::policy::Policy;
use landfall_io::{Capture, Injector};
use landfall_platform::uinput::UinputInjector;
use landfall_platform::wayland::WaylandCapture;
use landfall_platform::x11::X11;
use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("mcp") => match run_mcp() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("landfall: {err}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("usage: landfall mcp\n\nSpeaks MCP over stdio (Wayland: portal + uinput; X11: XShm + XTest).");
            ExitCode::FAILURE
        }
    }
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

fn run_mcp() -> Result<(), String> {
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

    let supervisor = Supervisor::new(Policy::default());
    let mut server = McpServer::new(supervisor, capture, injector, Box::new(TtyApprover));
    server
        .serve(std::io::BufReader::new(std::io::stdin()), std::io::stdout().lock())
        .map_err(|e| e.to_string())
}
