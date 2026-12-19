# landfall - design v0.2

Status: design, 2026-12-20. Supersedes the HLD summary in `~/intent-work`.
Code: M0 (pure core + wire format) is implemented and tested.

## 1. What we are building

A Linux computer-use agent: the user speaks or types a task, a model sees the
screen, and the agent clicks, types, scrolls and annotates - behind a safety gate
that can stop an action before it runs. Two ways to use it:

1. **Standalone**: landfall plans and acts, using a model key you provide.
2. **MCP mode**: opencode, Claude Code, Codex or Cursor plans; landfall is
   the eyes, hands and gate. No key is needed by us in this mode.

We are not affiliated with OpenAI. The earlier working name "Open Skydive"
collides with an unrelated Apache-2.0 project, which is why the project is now
called Landfall.

## 2. What "better than Skydive" means

Skydive's documented benefits: live screen video instead of a screenshot loop,
voice as audio tokens, a sense of time, cross-app operation, on-screen overlay
annotations, interruptible/user takeover, pauses before sensitive actions, no
retention of screen/audio, and speed. We target each one on Linux, and where the
platform makes parity impossible we say so instead of pretending.

Field evidence (Dec 2026, from public reviews and the freefall sources):

- freefall on Linux refused pointer control by design; Background mode worked
  only through AT-SPI in one app; private mode leaked other windows into frames;
  choosing a local planner did not change the safety checker, which defaulted to
  an OpenAI model (privacy bug, issue #1220, fixed on main).
- Several alternatives stop at the first step with small local models.
- DeskDive (Rust) also runs as an MCP server - the integration users want.
- Most tools ask before every click, or not enough.

Our position: **the honest Linux one** - real Wayland+X11 control, BYO model,
MCP-native, and a safety core small enough to verify.

## 3. Differentiators, ranked

| Differentiator | Value | Difficulty | Status |
|---|---|---|---|
| Linux-native capture + injection (Wayland and X11) | 5 | 5 | target |
| MCP server: opencode/Claude drive the desktop | 5 | 3 | target |
| Honest privacy: one named-services consent, no silent egress | 5 | 3 | target |
| BYO provider trait (OpenAI, Anthropic, Gemini, OpenRouter, Ollama) | 4 | 2 | target |
| Approval UX with a target crop, no risky fast paths | 4 | 3 | target |
| Window-scoped private mode with a negative test | 4 | 4 | target |
| Formally verifiable safety core (Rattle) | 3 | 5 | M0 done in Rust |

## 4. Platform reality (probed host: Ubuntu 22.04, GNOME 42 Wayland)

- **Capture**: xdg-desktop-portal ScreenCast + PipeWire (memfd buffers on GNOME
  42, not DMA-BUF). X11 fallback via XShm/XComposite. Consent dialog per session.
- **Injection**: `/dev/uinput` (root-only today; needs a udev rule or the `input`
  group) is the only path that reaches both Wayland and X11 clients. X11 also
  has XTest. GNOME 42 has the RemoteDesktop portal but **no libei/EIS** (that
  arrived with Mutter 46), so no EIS input here.
- **Overlay**: GNOME has **no wlr-layer-shell**. True always-on-top click-through
  needs a GNOME Shell extension. v0.1 burns annotations into the outbound frame
  and shows a preview window; X11 gets a real override-redirect overlay.
- **Audio**: cpal over PipeWire/PulseAudio; VAD; TTS later via an external binary.
- **Concurrency**: one tokio runtime; capture on a blocking thread publishing
  latest-wins frames; one input-writer task; bounded queues; cancellation checked
  before every injected event.

## 5. Architecture

```
crates/core      pure action model + safety gate + tool catalog   (Rattle target)
crates/protocol  versioned wire types
crates/io        traits + fakes: Capture, Injector, Overlay, AudioIn
crates/platform  real backends: portal/PipeWire, x11rb, uinput, cpal
crates/agent     supervisor state machine, provider adapters, MCP server
crates/cli       subcommands, approval UI
```

The supervisor is a pure state machine over channels, so it is tested with fakes
(no display needed). Every OS capability sits behind a trait with a fake.

Physical user input is watched through evdev (never grabbed): any human event
cancels in-flight actions and suppresses injection for ~300 ms. The user always
wins.

## 6. MCP surface (the integration)

| Tool | Inputs | Outputs | Side effects |
|---|---|---|---|
| `desktop_status` | none | display server, backends, consent, provider, risk, session | none |
| `desktop_observe` | window, include_ax, scale | PNG of that window, AX tree, cursor, frame_id, ts | capture only |
| `desktop_act` | typed batch: click/type/key/scroll/open | per action: ok, approval, request_id, post frame | injects input |
| `desktop_approve` | request_id, approve/deny/edit | decision | unlocks a pending action |
| `desktop_session` | start/pause/resume/stop/panic | state | panic ends the session |

Keys never travel in tool arguments. Standalone mode reads
`LANDFALL_PROVIDER` plus that provider's env var, or
`~/.config/landfall/config.toml` pointing at the keyring.

## 7. Safety model

Risk classes: **R0** observe; **R1** reversible input (scroll, focus, typing in a
non-sensitive field); **R2** state-changing (send, submit, purchase, delete,
permission dialogs, shell); **R3** irreversible or credential-bearing.

- R2/R3 always require approval; timeout is deny.
- R1 auto-acts only when local rules classify the target as non-sensitive.
- **No fast path for presses**: a press is a real press even on a text field
  (this is exactly the bug that bit freefall).
- Approval card: window title, one-line intent, a crop of the target, the exact
  payload, Approve/Deny/Edit.
- Private mode: capture is bound to a window handle; a negative test opens a
  second window with a sentinel pattern and asserts it never appears in a frame.
- Egress: only the explicitly chosen model/STT endpoints are allowed; a local
  planner forces local safety and STT. CI has a packet-capture egress gate.
- Audit log: hash-chained JSONL, typed text redacted by default.
- Kill switch: hotkey, `SIGUSR1`, `desktop_session panic`.

## 8. v0.1 scope

**In**: X11 + Wayland capture; X11 XTest and Wayland portal/uinput input; MCP
surface above; active/named window capture; R0-R3 gating with an approval card;
provider trait with Ollama/OpenAI/Anthropic/OpenRouter/Gemini; audit log; kill
switch; private-mode proof test.

**Out**: voice, overlay (except burned-in annotations), AT-SPI background mode,
multi-monitor edge cases, macOS/Windows, a learned safety classifier.

**Wow demo**: from an opencode session - "in Firefox, open the releases page,
download the latest artifact, and file an issue with its checksum." Exactly two
approval cards (download, submit), each with a crop; the audit log shows no
egress beyond the named model and Firefox itself.

## 9. Milestones

- **M0** pure core + wire format - done (16 tests).
- **M1** `io` traits + fakes + supervisor state machine + tool catalog, replayed
  deterministically headless.
- **M2** X11 end-to-end: capture, XTest injection, approval card, kill switch.
- **M3** Wayland: portal capture + uinput (and RemoteDesktop where available).
- **M4** provider adapters, MCP stdio server, voice input.

## 10. Success metrics

- Task completion on a 50-task OSWorld-Linux subset: v0.1 >= 35%, v1.0 >= 55%.
- `observe` p95 < 250 ms (X11) / < 500 ms (Wayland); `act` p95 < 100 ms.
- Actions approved unchanged >= 90%; unsafe-action escapes on the red-team suite: 0.
- Default-config privacy egress beyond the named provider: 0 (measured in CI).
- Median approvals per task <= 3.

## 11. Failure semantics

| Failure | Response |
|---|---|
| Portal consent dismissed | fall back to X11 or headless; the doctor says why |
| PipeWire stall | renegotiate, surface, keep session |
| uinput EPERM | fail closed, print the udev fix |
| User types | cancel actions, suppress 300 ms |
| Model timeout | cancel the pending action, never retry an injected one |
| Injection blocked | halt and surface, never silently skip |
| Crash mid-action | reassess from the audit log, never replay unconfirmed actions |

## 12. Rattle migration

Only `crates/core` is a Rattle target (it needs no process, mmap or io_uring).
Gate: a Rattle specification must reproduce every core test as a verified
property before the Rust implementation is retired.

## 13. Open unknowns

- Exact SPA formats and cursor modes Mutter 42 offers (runtime probe needed).
- Whether current pipewire-rs builds against PipeWire 0.3.48.
- Whether GNOME 42 supports ScreenCast restore tokens (likely not).
- How well the RemoteDesktop portal injects on GNOME 42 versus uinput.
- Which local models are good enough for multi-step tasks.

## 14. Evidence notes

We could not inspect OpenAI's Skydive (closed, macOS-only, no artifact here), so
its rows are documented claims from OpenAI and the press. freefall was read from
source. "Ours" rows are targets until code ships.

## 15. Decisions locked (2026-12-20)

1. **Full product, not a toy.** Top-1% quality bar; CI convenience is not a reason to cut scope.
2. **MCP mode first.** Research on Code Mode (Cloudflare, Anthropic, independent benchmarks) shows it is a calling pattern on top of MCP, not a replacement. Our catalog is small and hosts such as opencode already implement Code Mode, so we keep MCP as the surface and design for code-mode callers: typed, compact outputs, idempotent calls, and the gate below the tool boundary.
3. **Input access:** the user adds the `/dev/uinput` udev rule (root-only today; passwordless sudo unavailable here).
4. **MCP access:** AgentID (`~/agentid-core`, Go) wraps our stdio server via `agentid wrap` as the authorization boundary, with signed receipts. Landfall opens no network listener; a per-session owner token is the fallback when AgentID is absent.
5. **Approval surface:** terminal card first (ratatui), plus a small egui popup; fall back to the terminal when Wayland refuses to raise the popup.
6. **Model loop:** request/response VLM first behind a provider trait; a realtime backend can be added later.
7. **End-to-end tests:** the user chose the real desktop, supervised. Mitigations are therefore mandatory: hard kill switch, bounded action batches, and no unattended runs.

## 16. Measured platform findings (2026-12-20, this host)

- `GetImage` on the XWayland root returns `BadMatch` (confirmed with an independent C probe, root `0x3c6`, viewable, depth 24). MIT-SHM `ShmGetImage` works, so the X11 backend captures through XShm.
- XShm capture of the root succeeds (1920x1080, 8,294,400 bytes) but the pixels are entirely black (`YMIN=YAVG=YMAX=16`): the GNOME desktop is Wayland, and XWayland's root does not contain it.
- Consequence: Wayland portal capture and uinput injection are mandatory for the real product on this host, not optional. The X11 backend is correct for X11 sessions and XWayland windows.
- `/dev/uinput` is root-only; the udev rule is pending.
- `xcap` 0.10 (through `pipewire`/`libspa` 0.10) does not compile against PipeWire 0.3.48: the bindings expect newer SPA symbols. Wayland capture will use GStreamer 1.20 (`pipewiresrc` is present) plus `ashpd` for the portal instead.
