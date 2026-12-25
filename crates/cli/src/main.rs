//! The `landfall` binary.
//!
//! `landfall mcp` speaks MCP over stdio. On Wayland it captures through the
//! ScreenCast portal and injects through uinput; on X11 it uses XShm and XTest.
//! It opens no network listener: the client that spawns it is the only way in,
//! and AgentID can wrap it for authorization and receipts.

use landfall_agent::approval::TtyApprover;
use landfall_agent::approval_ui::parse_popup_output;
use landfall_agent::mcp::Approver;
use landfall_agent::supervisor::Decision;
use landfall_core::action::Action;
use landfall_protocol::ActionDto;
use landfall_agent::mcp::McpServer;
use landfall_agent::planner::{AnthropicMessages, Gemini, OpenAiCompatible, OpenAiResponses, OpenCodeServer, PlanContext, Planner, Transport};
use landfall_agent::supervisor::Supervisor;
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
        Some("listen") => run_listen(),
        Some("overlay-demo") => run_overlay_demo(),
        Some("click-here") => run_click_here(),
        Some("open") => match args.get(2) {
            Some(name) => run_open(name),
            None => Err("usage: landfall open <app name>".to_string()),
        },
        Some("transcribe") => match args.get(2) {
            Some(path) => run_transcribe(path),
            None => Err("usage: landfall transcribe <file.wav>".to_string()),
        },
        Some("voice") => run_voice(),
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
        let mut attempt = 0u32;
        loop {
            // Without a deadline a stalled provider blocks the whole loop.
            let mut request = ureq::post(url).timeout(std::time::Duration::from_secs(60));
            for (name, value) in headers {
                request = request.set(name, value);
            }
            match request.send_string(body) {
                Ok(response) => return response.into_string().map_err(|e| e.to_string()),
                // Provider capacity is transient: retry a bounded number of
                // times, out loud, and never silently.
                Err(ureq::Error::Status(code @ (429 | 503), response)) if attempt < 3 => {
                    let detail = response.into_string().unwrap_or_default();
                    eprintln!(
                        "landfall: provider busy ({code}) - retrying: {}",
                        detail.lines().next().unwrap_or("").trim()
                    );
                    // Free-tier cooldowns are minute-scale; 2s/4s cannot cover them.
                    let delays = [3u64, 12u64, 45u64];
                    std::thread::sleep(std::time::Duration::from_secs(delays[attempt as usize]));
                    attempt += 1;
                }
                // Keep the server's own explanation; "404" alone is useless.
                Err(ureq::Error::Status(code, response)) => {
                    let detail = response.into_string().unwrap_or_default();
                    return Err(format!("HTTP {code}: {}", detail.trim()));
                }
                Err(err) => return Err(err.to_string()),
            }
        }
    }
}

/// One planning step against an OpenAI-compatible endpoint.
///
/// Configuration comes from the environment so keys never appear in argv:
/// LANDFALL_BASE_URL (default the local Ollama), LANDFALL_MODEL,
/// LANDFALL_API_KEY (optional for local models).
/// Locate opencode's credential store.
fn auth_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
        })?;
    Some(base.join("opencode").join("auth.json"))
}

/// Build the planner from the environment, falling back to opencode's own
/// provider credentials when no endpoint is exported.
///
/// LANDFALL_BASE_URL / LANDFALL_API_KEY win; otherwise LANDFALL_PROVIDER
/// (default "opencode") selects from auth.json. LANDFALL_MODEL names the model.
fn planner() -> Result<Box<dyn Planner>, String> {
    if std::env::var("LANDFALL_API").as_deref() == Ok("opencode-server") {
        let base = std::env::var("LANDFALL_BASE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:4096".to_string());
        let mut adapter = OpenCodeServer::new(UreqTransport, base);
        if let (Ok(provider), Ok(model)) = (
            std::env::var("LANDFALL_OPENCODE_PROVIDER"),
            std::env::var("LANDFALL_OPENCODE_MODEL"),
        ) {
            adapter = adapter.with_model(provider, model);
        }
        return Ok(Box::new(adapter));
    }
    let (base, key) = match (
        std::env::var("LANDFALL_BASE_URL"),
        std::env::var("LANDFALL_API_KEY"),
    ) {
        (Ok(base), Ok(key)) => (base, key),
        _ => {
            let provider =
                std::env::var("LANDFALL_PROVIDER").unwrap_or_else(|_| "opencode".to_string());
            let path = auth_path().ok_or(
                "no LANDFALL_BASE_URL/LANDFALL_API_KEY and no opencode auth.json to fall back to",
            )?;
            let auth = std::fs::read_to_string(&path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            let config = landfall_agent::providers::resolve(&provider, &auth)?;
            (config.base_url, config.api_key)
        }
    };
    let model = match std::env::var("LANDFALL_MODEL") {
        Ok(model) => model,
        // opencode's gateway serves different model families over different
        // protocols, so there is no safe default there.
        Err(_) if base.contains("opencode.ai") => {
            return Err(
                "set LANDFALL_MODEL: opencode's gateway serves OpenAI, Anthropic and Gemini \
                 models over different APIs, and this build speaks only the OpenAI-compatible one"
                    .to_string(),
            )
        }
        Err(_) => "qwen2.5:3b".to_string(),
    };
    match std::env::var("LANDFALL_API").as_deref() {
        Ok("gemini") => Ok(Box::new(Gemini::new(UreqTransport, base, model, key))),
        Ok("responses") => Ok(Box::new(OpenAiResponses::new(UreqTransport, base, model, key))),
        Ok("anthropic") => Ok(Box::new(AnthropicMessages::new(UreqTransport, base, model, key))),
        _ => Ok(Box::new(OpenAiCompatible::new(UreqTransport, base, model, key))),
    }
}

fn run_plan(goal: &str) -> Result<(), String> {
    let mut planner = planner()?;
    let context = PlanContext { goal: goal.to_string(), ..PlanContext::default() };
    let step = planner.next_with_retry(&context)?;
    println!("{step:?}");
    Ok(())
}

/// Read the microphone briefly and print levels. Nothing is stored.
fn run_listen() -> Result<(), String> {
    use landfall_agent::audio::rms;
    use landfall_io::AudioIn;
    let mut mic =
        landfall_platform::audio::CpalAudioIn::open().map_err(|e| format!("microphone: {e}"))?;
    let mut count = 0;
    for _ in 0..10 {
        match mic.next_chunk() {
            Ok(Some(chunk)) => {
                println!(
                    "chunk {}: {} samples at {} Hz, level {:.0}",
                    chunk.seq,
                    chunk.samples.len(),
                    chunk.sample_rate,
                    rms(&chunk.samples)
                );
                count += 1;
            }
            Ok(None) | Err(_) => break,
        }
    }
    println!("captured {count} chunks (nothing stored)");
    Ok(())
}

/// Record a few seconds, then transcribe them with Gemini. Nothing is stored.
fn run_voice() -> Result<(), String> {
    use landfall_agent::audio::Chunker;
    use landfall_io::AudioIn;
    use base64::Engine as _;

    let mut mic =
        landfall_platform::audio::CpalAudioIn::open().map_err(|e| format!("microphone: {e}"))?;
    let mut chunker = Chunker::new(4096);
    let mut samples: Vec<i16> = Vec::new();
    let (mut rate, mut channels) = (16000u32, 1u8);
    eprintln!("landfall: listening for about three seconds...");
    while samples.len() < 48000 {
        match mic.next_chunk() {
            Ok(Some(chunk)) => {
                rate = chunk.sample_rate;
                channels = chunk.channels;
                for complete in chunker.push(&chunk.samples) {
                    samples.extend(complete);
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
    if samples.is_empty() {
        return Err("no audio captured".to_string());
    }

    let wav = landfall_agent::voice::wav(&samples, rate, channels);
    let encoded = base64::engine::general_purpose::STANDARD.encode(wav);
    println!("{}", transcribe_wav(&encoded)?);
    Ok(())
}

/// Send base64 WAV to the configured model and return the transcript.
fn transcribe_wav(encoded: &str) -> Result<String, String> {
    // Through opencode's server, the model, key and quota are opencode's own.
    if std::env::var("LANDFALL_API").as_deref() == Ok("opencode-server") {
        let base = std::env::var("LANDFALL_BASE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:4096".to_string());
        let mut server = OpenCodeServer::new(UreqTransport, base);
        if let (Ok(provider), Ok(model)) = (
            std::env::var("LANDFALL_OPENCODE_PROVIDER"),
            std::env::var("LANDFALL_OPENCODE_MODEL"),
        ) {
            server = server.with_model(provider, model);
        }
        return server.transcribe(encoded);
    }
    let provider = std::env::var("LANDFALL_PROVIDER").unwrap_or_else(|_| "google".to_string());
    let path = auth_path().ok_or("no opencode auth.json for the API key")?;
    let auth = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let key = landfall_agent::providers::resolve(&provider, &auth)?.api_key;
    let base = std::env::var("LANDFALL_BASE_URL")
        .unwrap_or_else(|_| "https://generativelanguage.googleapis.com/v1beta".to_string());
    let model = std::env::var("LANDFALL_MODEL").unwrap_or_else(|_| "gemini-3.8-flash".to_string());
    let url = format!("{}/models/{model}:generateContent", base.trim_end_matches('/'));
    let headers = vec![
        ("x-goog-api-key".to_string(), key),
        ("Content-Type".to_string(), "application/json".to_string()),
    ];
    let body = landfall_agent::voice::transcription_body(encoded);
    let response = UreqTransport.post_json(&url, &headers, &body)?;
    landfall_agent::voice::parse_transcription(&response)
}

/// Transcribe an existing WAV file (no microphone).
fn run_transcribe(path: &str) -> Result<(), String> {
    use base64::Engine as _;
    let bytes = std::fs::read(path).map_err(|e| format!("read {path}: {e}"))?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    println!("{}", transcribe_wav(&encoded)?);
    Ok(())
}

/// Draw a highlight box for two seconds, then clear it.
fn run_overlay_demo() -> Result<(), String> {
    use landfall_io::Overlay;
    let mut overlay = landfall_platform::overlay::X11Overlay::connect()
        .map_err(|e| format!("overlay: {e}"))?;
    let note = landfall_io::Annotation { x: 100, y: 100, w: 400, h: 300, text: String::new() };
    overlay.draw(&[note]).map_err(|e| format!("overlay: {e}"))?;
    std::thread::sleep(std::time::Duration::from_secs(2));
    overlay.draw(&[]).map_err(|e| format!("overlay: {e}"))?;
    println!("overlay: drawn and cleared");
    Ok(())
}

/// Left-click once where the pointer already is. Does not move it.
fn run_click_here() -> Result<(), String> {
    let mut injector = landfall_platform::uinput::UinputInjector::create(1920, 1080)
        .map_err(|e| format!("uinput: {e:?}"))?;
    std::thread::sleep(std::time::Duration::from_millis(300));
    injector.click_here().map_err(|e| format!("inject: {e:?}"))?;
    println!("clicked at the current pointer position");
    Ok(())
}

/// Launch an application by desktop-entry name (your own terminal, ungated).
fn run_open(name: &str) -> Result<(), String> {
    let pid = landfall_platform::launch::launch_app(name).map_err(|e| format!("launch: {e}"))?;
    println!("launched {name:?} (launcher pid {pid})");
    Ok(())
}

/// Ask the human in the popup window (the floating dialog). The request
/// travels over the child's stdin, so the model never sees this channel, and
/// any failure to run it means no approval.
struct PopupApprover;

impl Approver for PopupApprover {
    fn ask(&mut self, request_id: u64, actions: &[Action]) -> Option<Decision> {
        use std::io::Write as _;
        let exe = std::env::current_exe().ok()?;
        let popup = exe.parent()?.join("landfall-approval");
        let payload = serde_json::json!({
            "request_id": request_id,
            "window": null,
            "intent": null,
            "actions": actions.iter().map(ActionDto::from).collect::<Vec<_>>(),
        })
        .to_string();
        let mut child = std::process::Command::new(popup)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        child.stdin.as_mut()?.write_all(payload.as_bytes()).ok()?;
        let output = child.wait_with_output().ok()?;
        parse_popup_output(&String::from_utf8_lossy(&output.stdout))
    }
}

fn build_server() -> Result<McpServer, String> {
    let wayland = std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland");
    let (capture, injector): (Box<dyn Capture>, Box<dyn Injector>) = if wayland {
        // One runtime for every portal client in this process: zbus
        // connection tasks live on the first runtime that touches them,
        // and a dropped runtime wedges later portal calls forever.
        let runtime = landfall_platform::portal_input::shared_runtime()
            .map_err(|e| format!("portal runtime: {e:?}"))?;
        // Preferred: one combined session owns both the stream and the
        // devices, which is the only shape where absolute motion is valid.
        // Fall back to separate capture + devices-only input (relative
        // motion), then to uinput, rather than failing to start.
        match landfall_platform::portal_input::PortalInjector::connect_combined_on(runtime.clone()) {
            Ok((portal, stream)) => {
                eprintln!(
                    "landfall: combined portal session (stream {} at logical {:?}, absolute motion)",
                    stream.node, stream.position
                );
                let capture = WaylandCapture::from_stream(
                    stream.node,
                    stream.fd,
                    stream.size.0,
                    stream.size.1,
                )
                .map_err(|e| format!("wayland capture: {e:?}"))?;
                (Box::new(capture), Box::new(portal) as Box<dyn landfall_io::Injector>)
            }
            Err(combined_err) => {
                eprintln!("landfall: combined portal session unavailable ({combined_err:?}); using separate sessions");
                let capture = WaylandCapture::connect_on(&runtime)
                    .map_err(|e| format!("wayland capture: {e:?}"))?;
                let (width, height) = capture.geometry();
                // Portal input first: compositor-trusted, no kernel device or
                // udev rule. uinput is the fallback for environments without a
                // RemoteDesktop portal backend.
                let injector: Box<dyn landfall_io::Injector> =
                    match landfall_platform::portal_input::PortalInjector::connect_on(runtime.clone(), capture.stream_id(), width, height) {
                        Ok(portal) => {
                            eprintln!("landfall: input via RemoteDesktop portal (stream {})", capture.stream_id());
                            Box::new(portal)
                        }
                        Err(e) => {
                            eprintln!("landfall: portal input unavailable ({e:?}); falling back to uinput");
                            Box::new(UinputInjector::create(width, height).map_err(|e| {
                                format!("uinput injector: {e:?} (needs the udev rule and the input group)")
                            })?)
                        }
                    };
                (Box::new(capture), injector)
            }
        }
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
    // The floating popup is the default human channel when its binary sits
    // next to this one; LANDFALL_APPROVER=tty forces the terminal card.
    let approver: Box<dyn Approver> = {
        let want_tty = std::env::var("LANDFALL_APPROVER").as_deref() == Ok("tty");
        let sibling = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|d| d.join("landfall-approval").exists()))
            .unwrap_or(false);
        if want_tty || !sibling {
            Box::new(TtyApprover)
        } else {
            Box::new(PopupApprover)
        }
    };
    let server = McpServer::new(
        Supervisor::new(Policy::default()).with_approvals(approvals),
        capture,
        injector,
        approver,
    );
    match landfall_platform::takeover::spawn(server.preempt_flag()) {
        Ok(count) => eprintln!("landfall: watching {count} input device(s) for user takeover"),
        Err(_) => eprintln!("landfall: takeover watcher unavailable (no readable input devices)"),
    }
    Ok(server)
}

fn run_mcp() -> Result<(), String> {
    build_server()?
        .serve(std::io::BufReader::new(std::io::stdin()), std::io::stdout().lock())
        .map_err(|e| e.to_string())
}

/// Standalone mode: the model plans, Landfall sees, gates and acts.
fn run_agent(goal: &str) -> Result<(), String> {
    let mut server = build_server()?;
    let mut planner = planner()?;
    let outcome =
        server.run_plan(planner.as_mut(), goal, 20, std::env::var("LANDFALL_NO_IMAGE").is_err())?;
    println!("{outcome}");
    Ok(())
}
