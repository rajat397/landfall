//! The approval popup: a small egui window over the tested `ApprovalUi` model.
//!
//! It prints the decision to stdout when the window closes (`Approve`, `Deny`
//! or `NoDecision`), so a shell can drive it:
//!
//! ```sh
//! decision=$(landfall-approval)   # user clicks; decision comes back
//! ```
//!
//! The window is X11-only for now (see Cargo.toml); under a Wayland session it
//! appears through XWayland.

use eframe::egui;
use landfall_agent::approval_ui::{ApprovalUi, UiInput};
use landfall_agent::supervisor::Decision;
use landfall_core::action::{Action, Button};
use landfall_core::policy::Policy;
use landfall_protocol::ActionDto;
use std::io::{IsTerminal, Read as _};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a request stays open before it counts as denied.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(60);

/// The request to show: piped JSON when stdin is not a terminal, else a demo.
fn load_model() -> ApprovalUi {
    if !std::io::stdin().is_terminal() {
        let mut input = String::new();
        if std::io::stdin().read_to_string(&mut input).is_ok() && !input.trim().is_empty() {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&input) {
                let request_id = value["request_id"].as_u64().unwrap_or(0);
                let actions: Vec<Action> = serde_json::from_value(value["actions"].clone())
                    .map(|dtos: Vec<ActionDto>| {
                        dtos.iter().filter_map(|d| d.to_core().ok()).collect()
                    })
                    .unwrap_or_default();
                return ApprovalUi::new(request_id, actions).with_context(
                    value["window"].as_str(),
                    value["intent"].as_str(),
                );
            }
        }
    }
    // No piped request: demonstrate the surface.
    let actions = vec![
        Action::Click { x: 100, y: 200, button: Button::Left, count: 1 },
        Action::Type { text: "hunter2".to_string() },
    ];
    ApprovalUi::new(0, actions)
        .with_context(Some("Firefox"), Some("fill in and submit the signup form"))
}

fn main() -> eframe::Result<()> {
    let model = load_model();
    let decision: Arc<Mutex<Option<Decision>>> = Arc::new(Mutex::new(None));
    let shared = Arc::clone(&decision);

    eframe::run_native(
        "Landfall - approval needed",
        eframe::NativeOptions::default(),
        Box::new(move |_cc| {
            Ok(Box::new(App {
                model,
                decision: shared,
                opened: Instant::now(),
            }))
        }),
    )?;

    match *decision.lock().expect("decision lock") {
        Some(decision) => println!("{decision:?}"),
        None => println!("NoDecision"),
    }
    Ok(())
}

struct App {
    model: ApprovalUi,
    decision: Arc<Mutex<Option<Decision>>>,
    opened: Instant,
}

impl App {
    fn decide(&mut self, input: UiInput, ctx: &egui::Context) {
        if let Some(decision) = self.model.handle(input) {
            *self.decision.lock().expect("decision lock") = Some(decision);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.opened.elapsed() > APPROVAL_TIMEOUT && self.model.decision().is_none() {
            self.decide(UiInput::Timeout, ctx);
        }
        // Keep the timeout meaningful even when nothing is clicked.
        ctx.request_repaint_after(Duration::from_millis(250));

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Landfall needs your approval");
            ui.label("A desktop action is waiting. Nothing has happened yet.");
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                ui.monospace(self.model.card(&Policy::default()));
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Approve  (Y)").clicked() {
                    self.decide(UiInput::Approve, ctx);
                }
                if ui.button("Deny  (N)").clicked() {
                    self.decide(UiInput::Deny, ctx);
                }
            });
            if self.model.actions().len() > 1 {
                ui.small(format!("{} actions in this batch", self.model.actions().len()));
            }
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Y)) {
            self.decide(UiInput::Approve, ctx);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::N)) {
            self.decide(UiInput::Deny, ctx);
        }
    }
}
