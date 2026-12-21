# Landfall

A Linux computer-use agent. Describe a task by voice or text, and it sees your
screen, clicks/types/scrolls for you, annotates what it is about to do, and stops
for your approval on risky actions.

Landfall is an independent project, not affiliated with OpenAI. OpenAI's Skydive
is a macOS ChatGPT feature; Landfall is the open, Linux-first counterpart.

**Status: research preview.** The spine works end to end; several capabilities
are partial. [DESIGN.md](DESIGN.md) has the full design, and
[status/landfall.json](status/landfall.json) tracks each item honestly - an item
is only `done` when a command that proves it passes.

## What works

| Capability | State |
|---|---|
| See the screen | Wayland ScreenCast portal capture (verified non-black); X11 XShm capture (X11 sessions) |
| Understand it | Gemini vision verified; OpenAI chat, OpenAI Responses, Anthropic Messages, Gemini native and opencode-server adapters |
| Hear you | microphone capture, WAV packaging, transcription request/parse (live check is provider-dependent) |
| Act | uinput typing confirmed on a real desktop, plus clicks/scroll/keys; XTest on X11 |
| Annotate | X11 highlight overlay, confirmed on screen |
| Stay safe | pure safety gate, human-only approval channel, hash-chained audit log, AgentID mandate boundary |
| Integrate | MCP over stdio; can also plan through a local `opencode serve` |

## Quick start

```sh
./install.sh          # deps, Rust, release build, /dev/uinput, opencode entry
```

Then log out and back in once if the installer added you to the `input` group,
and start your MCP client.

## Use

```sh
landfall mcp                     # MCP server over stdio
landfall run "<goal>"            # standalone: capture, plan, gate, act
landfall plan "<goal>"           # one planning step
landfall voice                   # speak; prints the transcript
landfall listen                  # microphone levels, nothing stored
landfall overlay-demo            # draw a highlight box for two seconds
```

Model configuration comes from the environment (`LANDFALL_PROVIDER`,
`LANDFALL_MODEL`, `LANDFALL_API`, `LANDFALL_BASE_URL`, `LANDFALL_API_KEY`).
Without an exported endpoint, Landfall reads opencode's `auth.json`. Keys are
never printed and never stored in the repository.

## Crates

| Crate | Contents |
|---|---|
| `core` | Pure action model, risk classification, safety gate, tool catalog (Rattle-verifiable target) |
| `protocol` | Versioned wire types |
| `io` | OS-boundary traits and deterministic fakes |
| `platform` | Real backends: X11, Wayland portal, uinput, cpal audio, overlay |
| `agent` | Supervisor state machine, MCP server, planner adapters, approval model, audit log |
| `approval-ui` | The approval popup |
| `cli` | The `landfall` binary |

## Safety

- Risky actions wait for a human; the approval channel is separate from the
  model-facing MCP surface, and an absent channel means denial.
- Any physical mouse/keyboard input pauses the session and cancels a pending
  approval; a panic command halts everything.
- Typed text is redacted in the audit log by default.

Nothing here is security-audited. Do not point it at a desktop holding accounts
you cannot afford to lose.

## Docs

[DESIGN.md](DESIGN.md) - design and decisions ·
[docs/INTEGRATION.md](docs/INTEGRATION.md) - MCP clients and the AgentID wrapper

## License

Apache-2.0 - see [LICENSE](LICENSE).
