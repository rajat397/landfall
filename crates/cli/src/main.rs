//! The `landfall` binary.
//!
//! `landfall mcp` speaks MCP over stdio, backed by X11. It opens no network
//! listener: the client that spawns it is the only way in, and AgentID can wrap
//! it for authorization and receipts.

use landfall_agent::mcp::McpServer;
use landfall_agent::supervisor::Supervisor;
use landfall_core::policy::Policy;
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
            eprintln!("usage: landfall mcp\n\nSpeaks MCP over stdio using the X11 backend (needs DISPLAY).");
            ExitCode::FAILURE
        }
    }
}

fn run_mcp() -> Result<(), String> {
    let capture = X11::connect().map_err(|e| format!("capture: {e:?}"))?;
    let injector = X11::connect().map_err(|e| format!("injector: {e:?}"))?;
    let supervisor = Supervisor::new(Policy::default());
    let mut server = McpServer::new(supervisor, Box::new(capture), Box::new(injector));
    server
        .serve(std::io::stdin().lock(), std::io::stdout().lock())
        .map_err(|e| e.to_string())
}
