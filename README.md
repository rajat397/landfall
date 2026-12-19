# open-skydive

A Linux computer-use agent in the spirit of OpenAI's Skydive: you describe a task
by voice or text, the agent sees your screen, clicks/types/scrolls for you, draws
annotations over the app, and a safety gate can stop an action before it runs.

**Not affiliated with OpenAI.** "Skydive" here is a working name for a Linux
reimplementation of the same idea; OpenAI's Skydive is a macOS ChatGPT feature.

Status: **M0 (pure core) complete.** The I/O crates are designed but not built.
The full v0.2 design - competitive position, platform reality, MCP surface,
safety model and milestones - is in [DESIGN.md](DESIGN.md).

## Why Rust first, not Rattle

The running system needs Wayland/X11 capture, PipeWire audio, `/dev/uinput`
injection, async I/O and threads. Rattle (Anthropic's verified Rust-like
language, research preview) targets x86-64 Linux only and its standard library
does not yet cover process spawning, `mmap`/`io_uring`, or this ecosystem.

What *is* verifiable is the part where a bug is a security bug: the safety gate.
`crates/core` is pure, dependency-free and `#![forbid(unsafe_code)]`, so it can be
specified and verified in Rattle later, with the Rust implementation kept as the
oracle until a verified version passes the same tests.

## Workspace

```
crates/core/      pure safety + action model          <- Rattle-verifiable target
crates/protocol/  versioned wire types (serde)
```

`core` has no I/O, no clock and no randomness:

- `action`: the primitive actions (`Move`, `Click`, `Scroll`, `Type`, `Key`, `Wait`,
  `OpenApp`) and their risk (`ReadOnly`, `Mutating`, `Irreversible`).
- `policy`: `decide(action, session_state, policy) -> Allowed | NeedsApproval | Blocked`.

Read-only is deliberately narrow (pointer motion, scrolling, waiting, unmodified
navigation keys). Anything unrecognized is at least `Mutating`, so a new action
fails safe rather than open. A paused session blocks everything.

## Build and test

```sh
cargo test          # 16 tests: policy behaviour + wire round-trips
cargo clippy --all-targets -- -D warnings
```

## Roadmap

- M0: pure core + wire format (done).
- M1: mock model backend driving a fake injector; deterministic session replay.
- M2: X11 end-to-end (capture, uinput injection, overlay, mic) with kill switch.
- M3: OpenAI Realtime backend + voice.
- M4: Wayland portal capture and RemoteDesktop input, with a capability doctor.

## Platform notes (probed on this machine)

Ubuntu 22.04, GNOME on Wayland (X11 available), PipeWire + PulseAudio, GStreamer
and FFmpeg present. `/dev/uinput` exists but is root-only: injection needs a udev
rule or the `input` group. Screen capture on Wayland goes through the
`xdg-desktop-portal` ScreenCast consent dialog.

## Design lineage

The voice pipeline follows AgentTape's durable rules: a pure planner with
adapters around it, provenance on every artifact, and measured outputs rather
than assumed ones. The frame/audio metadata in `protocol` carries sequence and
timestamp fields for the same reason.

## License

Apache-2.0 (declared in `Cargo.toml`; `LICENSE` file pending).
