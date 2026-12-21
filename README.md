# Landfall

**A Linux computer-use agent that sees the screen, hears you, and acts.**

![license](https://img.shields.io/badge/license-Apache--2.0-blue)
![platform](https://img.shields.io/badge/platform-Linux-lightgrey)
![language](https://img.shields.io/badge/language-Rust-orange)
![status](https://img.shields.io/badge/status-research%20preview-yellow)

Wayland or X11 capture, mic transcription, uinput input, inside your MCP client
with your own model keys. Human-only approval and a hash-chained audit log
included.

## Why this exists

Desktop agents usually mean macOS, and the Linux ones break on Wayland or let
the model approve its own actions. Landfall captures the screen and the mic,
injects input through uinput, and routes every action past a human-only
approval channel with a hash-chained audit log. Models can drive computers now;
the trust boundary is what is missing.

## Features

- **Works on Wayland and X11** - portal capture for sight, uinput for input.
- **Drops into your agent** - opencode, Claude Code, Codex or Cursor, with your own model keys.
- **Approval stays human-only** - off the model-facing surface, with a hash-chained audit log.
- **You see what it sees** - `desktop_observe` returns the frame as an image, optionally marking a region.

## Install

Debian / Ubuntu, through a signed apt repository:

```sh
curl -fsSL https://rajat397.github.io/landfall/apt/key.asc \
  | sudo gpg --dearmor -o /usr/share/keyrings/landfall.gpg
echo "deb [signed-by=/usr/share/keyrings/landfall.gpg] \
https://rajat397.github.io/landfall/apt stable main" \
  | sudo tee /etc/apt/sources.list.d/landfall.list
sudo apt update && sudo apt install landfall
```

Any other Linux, from the release tarball:

```sh
curl -fsSL https://raw.githubusercontent.com/rajat397/landfall/main/scripts/bootstrap.sh | bash
```

Both set up `/dev/uinput` access through the package's udev rule (uaccess, so
no re-login). Register the MCP server with your client afterwards, or from
source run `./install.sh`, which does it for opencode.

Then, in an MCP client, call `desktop_status`, `desktop_observe` (share your
screen once when the portal asks), `desktop_session` and `desktop_act`.

## Use

| Command | What it does |
|---|---|
| `landfall mcp` | MCP server over stdio |
| `landfall run "<goal>"` | standalone: capture, plan, gate, act |
| `landfall plan "<goal>"` | one planning step |
| `landfall voice` | speak; prints the transcript |
| `landfall listen` | microphone levels, nothing stored |
| `landfall overlay-demo` | highlight a region for two seconds |

Model configuration comes from the environment (`LANDFALL_PROVIDER`,
`LANDFALL_MODEL`, `LANDFALL_API`, `LANDFALL_BASE_URL`, `LANDFALL_API_KEY`).
Without an exported endpoint, Landfall reads opencode's `auth.json`. Keys are
never printed and never stored in the repository.

## How it works

`see -> plan -> gate -> act`: capture a frame, ask a model for one step, put
every action through the safety gate, then inject it. A physical key press or
the panic command stops it.

| Crate | Contents |
|---|---|
| `core` | Pure action model, risk classification, safety gate, tool catalog (designed to be verifiable) |
| `protocol` | Versioned wire types |
| `io` | OS-boundary traits and deterministic fakes |
| `platform` | Real backends: X11, Wayland portal, uinput, cpal audio, overlay, takeover watcher |
| `agent` | Supervisor, MCP server, planner adapters, approval model, audit log |
| `approval-ui` | The approval popup |
| `cli` | The `landfall` binary |

## Status

Research preview. Being honest about the line:

**Working:** Wayland portal capture and window-scoped X11 capture; uinput
typing; PNG frames delivered to the model with optional region marking; the MCP
server and supervisor; the approval model and popup; the hash-chained audit log;
planner adapters for OpenAI chat, OpenAI Responses, Gemini native, Anthropic
Messages and a local opencode server.

**In progress:** live voice transcription, live clicks/scroll, an egress check in
CI, and private mode on Wayland (the portal decides what is shared there).

[`DESIGN.md`](DESIGN.md) has the full design, and
[`status/landfall.json`](status/landfall.json) tracks each item: an item counts
as done only when a command that proves it passes.

## Safety

- Risky actions wait for a human; the approval channel is separate from the
  model-facing MCP surface, and no channel means denial.
- Any physical keyboard input pauses the session, and a panic command halts it.
- Typed text is redacted in the audit log by default.
- No screen or audio is retained by default.

Not security-audited. Do not point it at a desktop holding accounts you cannot
afford to lose.

## Docs

[DESIGN.md](DESIGN.md) - design and decisions ·
[docs/INTEGRATION.md](docs/INTEGRATION.md) - MCP clients and the AgentID wrapper ·
[landing page](https://rajat397.github.io/landfall/)

Independent project, not affiliated with OpenAI.

## License

Apache-2.0 - see [LICENSE](LICENSE).
