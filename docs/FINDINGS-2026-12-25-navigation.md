# Findings: pixel/cursor navigation is the wrong primary loop (2026-12-25)

Context: an attempt to post a prepared X draft (`@cognarch`) by driving the
real desktop — first via AgentTape (Playwright recorder), then via Landfall
MCP over stdio — produced a chain of failures that are more valuable than the
post itself. This doc records what happened, with evidence, why it happens
from first principles, what was shipped into Landfall during the session, and
the redesign the original Landfall session should continue from.

Companion log: `~/intent-work/x-growth/iterations.md` (passes 6–10) and
`status/landfall.json` (updated items: `live-click-scroll-keys`,
`explicit-cursor-observe`, new `byok-planner-robustness`).

## Verdict

Screenshots + pixel coordinates + frame-by-frame cursor nudging are the wrong
*primary* control abstraction for an LLM. Pixels are evidence, not control
semantics. The correct layering is: semantic state (windows, focus,
accessibility/DOM tree, element values) → semantic actions (invoke, set-text,
fill-by-role) → state-based verification. Pixels keep three jobs: discovery
where no semantic tree exists, fallback motor control for canvas-like
surfaces, and human-debuggable evidence. Cursor position/shape are state and
must arrive as structured telemetry, never eyeballed from a frame.

## First principles

**Pointer/cursor.** The compositor owns a logical pointer position, a
pointer-focus surface, and a cursor sprite chosen by the hovered client
(arrow/hand/I-beam via `set_cursor`). Devices never set position: mice and
touchpads report *relative deltas* that libinput integrates through the
user's acceleration profile, clamped to logical output geometry. Absolute
positioning is a different device class (tablet/touch, direct-bound, no
hover). There is no “warp to pixel” primitive for pointer-class devices in
Wayland — it must be synthesized by feedback, or granted by a trusted backend
that warps its own virtual pointer (RemoteDesktop portal absolute motion).

**Screen/landscape.** Three coordinate spaces exist and are routinely
conflated: physical panel pixels, logical compositor coordinates (panel ÷
scale factor, plus per-output offsets), and stream pixels (ScreenCast frame
size, possibly scaled again). Frames are damage-driven: a static screen
emits nothing, so capture starves exactly when the model most wants a fresh
look. Keyboard focus and pointer focus are separate, compositor-held, and
*invisible in pixels* at any usable zoom.

**Human control.** Hand → evdev deltas → libinput accel → Mutter-integrated
position → hover feedback (cursor shape change) → click on the focused
surface. Keys: scancode → xkb keysym (layout + modifiers) → keyboard-focus
surface. Every step is compositor-trusted because the device is physical.

## What happened, fault by fault

| # | Fault | Evidence | Root cause |
|---|-------|----------|------------|
| 1 | Portal calls hang forever after first use | `RemoteDesktop::new()` never returned; stage logs stopped there | zbus shared-connection tasks spawn on the first tokio runtime (screencast's, dropped after connect); later runtimes await replies nobody processes. **Fixed:** one shared runtime owned by PortalInjector (`connect_on`), capture via `connect_on` too. |
| 2 | uinput pointer motion ignored | Pointer stayed at user's resting spot across differing Move targets; typing into focused terminal left input empty | ABS-only virtual mouse is not a pointer libinput/Mutter honors; patched to REL_X/Y + corner-slam sync (unit-tested) — still not observed reaching clients on GNOME 42.9. Device caps verified correct via sysfs (REL bits + key bitmap present). |
| 3 | Portal absolute motion: “Invalid position” | Both logical-px (1410,385) and normalized (0.734,0.356) rejected | Absolute motion requires a stream selected *inside the same RemoteDesktop session* (combined ScreenCast+RemoteDesktop session per ashpd docs). Devices-only RD session has no valid stream. Raw D-Bus probe (CreateSession→SelectDevices→Start) succeeds instantly with no dialog on GNOME 42 — backend is innocent; Landfall's separate-session shape is wrong. |
| 4 | Relative motion ≠ commanded | Live navigate: cmd (1410,385) → rendered (1070,563); cmd delta (340,−178) → rendered delta (698,−510): accel gain 1.5–2.9×, asymmetric | libinput acceleration transforms relative deltas; magnitude-dependent, so integral correction oscillates (gain >2 unstable). Secant gain estimation shipped to compensate. |
| 5 | Frame-diff cursor detection false-positives | Identical detected coordinates recur across runs — (1219,533), (1725,54) — including the user's own resting cursor changing arrow→hand at the media icon | Live UI diffs (terminal output, badges, hover shape changes) are indistinguishable from glyph motion at glyph scale. Bbox-size filter + 220px search radius shipped; still not trustworthy on a live desktop. |
| 6 | Typing garbles shifted characters | `$8.6B+` → `48.6b=`; case inversions (`deC`, `scALe`, `wITH`) | Rapid keysym press/release loses modifier synthesis (portal keysym path and/or uinput batching). 25ms press-hold delay added; fidelity in Chrome compose still unverified. |
| 7 | Focus is invisible in pixels | Alt+Tab landed on a second terminal window; the draft text was typed into the agent chat instead of Chrome | Keyboard focus is compositor state with ~no pixel footprint. Any coordinate-click plan that doesn't first establish/verify focus will eventually type into the wrong window. |
| 8 | Static-screen frame starvation | Capture waits (10s timeout) when nothing on screen changes | PipeWire ScreenCast is damage-driven; a settled desktop emits no frames. Calibration loops that “move then look” must force damage or accept timeout-as-signal. |

## What shipped into Landfall this session

- **REL pointer motion** (`crates/platform/src/uinput.rs`): REL_X/Y device, corner-slam sync, tracked position; unit tests incl. first-move slam and delta chaining.
- **Explicit cursor observe** (`crates/agent/src/annotate.rs`, `mcp.rs`): default frame is exact untouched pixels (cursor embedded); structured `cursor{x,y,frame_x,frame_y,synced,rendered,shape}`, `input_mapping{scale_x/y}`, annotated mode adds 100px ruler + cursor crosshair, and every observe with a known cursor includes a 96px@4× cursor crop so arrow-vs-hand is explicit. `desktop_act` reports resulting `pointer`.
- **`desktop_navigate`** (`crates/agent/src/navigate.rs`, MCP handler): frame-diff glyph detection, integral correction upgraded to **secant gain** from the last move pair, tolerance/max_iters, optional click-on-arrival at the corrected command, honest failure with per-iteration log. Integration tests: converges under scripted distorted transform; fails honestly when pointer never moves.
- **PortalInjector** (`crates/platform/src/portal_input.rs`): RemoteDesktop session (keyboard+pointer, restore-token reuse), relative pointer motion, evdev-button clicks, keysym typing (ASCII/Latin-1 identity, Unicode keysym space, fail-closed controls), modifier chords, axis-discrete scroll. Absolute motion present but backend-rejected until combined-session rework (see below). Wired portal-first in Wayland `build_server` with uinput fallback + stderr warning.
- **Shared-runtime fix** (above): `portal_input::shared_runtime()`, `WaylandCapture::connect_on`, `PortalInjector::connect_on`.
- **BYOK planner robustness** (`crates/agent/src/planner.rs`): balanced-brace `extract_json` (string/escape aware; trailing-brace prose no longer breaks parsing), `Planner::next_with_retry` (2 retries with error fed back via history), wired into both `landfall plan` and server `run_plan`. Live-verified against a FreeLLMAPI Anthropic-compatible gateway using Claude Code's configured endpoint/token/model: `landfall plan` returned `Act([Click { x: 580, y: 300, .. }])`. Note the adapter expects base URL including `/v1` (Claude Code convention is host-root; append `/v1` when bridging).

All suites green at time of writing (`landfall-agent`, `-platform`, `-core`, `-io`); release binary rebuilt and installed to `~/.local/bin/landfall` (previous binary backed up as `landfall.bak-20261225`). Probe/runner scripts used live were throwaway Python MCP/D-Bus clients under `/tmp/opencode/` (may not persist); the facts above are the durable part.

## The redesign to continue from

1. **One combined portal session.** Create session via RemoteDesktop; select devices *and* ScreenCast sources on that same session; start once. Absolute motion then works against `response.streams()[0]`, compositor-warped to exact logical coordinates — no accel, no calibration error. This replaces relative-motion-plus-secant as the primary path (keep the loop as verifier).
2. **CursorMode::METADATA parsing.** Exact compositor cursor position + bitmap per frame replaces diff detection entirely; shape (arrow/hand/text) comes from the bitmap the compositor sends, reported as structured state. This kills fault #5 at the root.
3. **Semantic observe/act as primary.** Add window/focus enumeration and AT-SPI tree summary to observe; add semantic actions (invoke element by name/role, set text, focus window) resolved via AT-SPI on desktop and DOM/CDP in browsers. Pixels become thumbnail-for-gist + on-demand exact crop. Every act returns resulting semantic state (element value, focus owner), so verification is a query, not a screenshot reading.
4. **Typing integrity.** Decide keysym-vs-keycode empirically on GNOME 42 (portal keycode path with explicit modifier keysyms may beat keysym translation), keep press-hold delays, and add a clipboard-paste action as the exact-text path (portal Clipboard interface where available). Verify by reading back the target’s value semantically, never by eye.
5. **End-user setup, no sudo.** Single binary in `~/.local/bin`; capture+input via preinstalled portal services; one consent dialog with restore-token reuse (both portals); uinput only as a loudly-labelled fallback. `install.sh`’s apt/udev steps become optional legacy path, not the front door.
6. **Process.** Navigation becomes: semantic locate → (motor fallback: absolute portal move) → verify via METADATA cursor + semantic state → act → verify state transition. The calibration loop remains as a diagnostic, not the mechanism.

## Open unknowns

- Why exactly Mutter 42.9 ignores Landfall’s uinput keyboard/pointer despite correct sysfs capabilities (needs libinput device dump on a running session; `libinput` tooling not installed here).
- Whether portal keysym typing reaches clients when focus is guaranteed (test was confounded by focus).
- Whether combined-session absolute coordinates are logical pixels or normalized on this backend version (probe said “Invalid position” for both only because the stream was invalid; retest after step 1).
- Fractional-scaling mapping (frame px ↔ logical px ↔ input) on this display: measured scale_x/y = 1.0 in observe metadata, so not a factor in the failures above.

## Bottom line

Landfall’s gate, audit, and safety model were never the problem. The problem was asking a language model to steer a cursor through a sensor (pixels) that hides focus, distorts motion, and drowns the signal in UI churn. Give the model compositor-trusted absolute input, exact cursor telemetry, and semantic state/actions — and pixels return to their proper job: evidence for humans.

## Follow-up shipped (Landfall session, same day)

- **Combined portal session (redesign step 1):** `PortalInjector::connect_combined_on`
  creates one RemoteDesktop session, selects devices *and* ScreenCast sources
  on it, starts once, and opens the PipeWire remote from that same session.
  `WaylandCapture::from_stream` consumes that stream. `motion()` now calls
  `NotifyPointerMotionAbsolute` with logical coordinates computed by the pure,
  tested `absolute_point` (stream position + input->logical scaling), and
  falls back to relative motion once if the backend still rejects it.
- **Live verification:** `portal_live` ignored tests pass on GNOME 42 — the
  combined session opens a stream, and absolute motion applies with no
  fallback warning printed. The server builder tries combined first, then
  the separate-session flow, then uinput.
- Still open from the redesign: CursorMode::METADATA parsing (cursor stays
  EMBEDDED for now), the semantic observe/act layer, and typing-integrity
  confirmation. Fault #3's root cause (stream not in the RD session) is fixed;
  faults #5 (diff-based cursor detection) and #6 (keysym garbling) remain
  mitigated by the navigate loop and press-hold delay, not eliminated.
- **App launching (semantic act):** `platform::launch` resolves a name to a
  desktop entry (exact id, exact name, unique substring; ambiguous is a
  miss), validates it, and activates it with `gtk-launch` — no shell. Wired
  into every injector's `OpenApp` arm, so it stays behind the approval gate,
  and exposed as `landfall open <name>`. Live-verified: "Google Chrome"
  resolved to `google-chrome` and a Chrome process started.
- **Speed fixes:** `desktop_observe` returns a downscaled JPEG (the model
  never needed 1080p PNG), caches frames for 300 ms/invalidation on inject,
  and on capture timeout nudges the pointer 1px to force damage and retries
  once. `OpenUrl` is a semantic action (xdg-open, http/https only) so opening
  a site is one gated action, not typed pixels. The approval popup is wired
  as the default approver (`PopupApprover`): the real request goes to the
  popup binary on stdin, the decision comes back on stdout, model-invisible;
  TTY remains the fallback (`LANDFALL_APPROVER=tty`).
- Still open: semantic DOM/AT-SPI reading (pixels remain the read path for
  browsers), clipboard-paste exact text (no wl-copy/xclip on this host),
  CursorMode::METADATA parsing.
