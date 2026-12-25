# Using Landfall with a coding agent

Landfall speaks MCP over stdio. Any MCP client (opencode, Claude Code, Codex,
Cursor) can spawn it; the client's model plans, Landfall provides screen access,
input and the safety gate.

## 1. Plain MCP (no authorization layer)

The server command is:

```sh
/home/rajat/projects/landfall/target/debug/landfall mcp
```

- On Wayland it captures through the ScreenCast portal and injects through
  uinput (needs the udev rule and the `input` group).
- On X11 it uses XShm capture and XTest injection.
- It opens no network listener.

In an MCP client's config, register it as a local/stdio server whose command is
the path above with the single argument `mcp`. The exact JSON key differs per
client and version - check your client's MCP docs rather than copying a snippet
that may be stale.

On first use the portal asks you to share a screen. Nothing is captured before
you agree.

## 2. With AgentID (authorization + receipts)

AgentID wraps a downstream MCP server, checks each call against a signed
mandate, and records a receipt. Its own docs (`~/agentid-core/docs/TRY-IT.md`)
show the verified stdio pattern:

```sh
# build once
cd ~/agentid-core && go build -o /tmp/landfall-test/bin/agentid ./cmd/agentid

# wrap Landfall (config file shape is in TRY-IT.md, "Level 2")
TRYIT_DOWNSTREAM_TOKEN=tryit-secret /tmp/landfall-test/bin/agentid wrap \
    --config /tmp/landfall-test/mcp.json \
    -- /home/rajat/projects/landfall/target/debug/landfall mcp
```

The client then talks to the AgentID wrapper, never to Landfall directly.
Credentials stay at the gate; Landfall sees only authorized calls.

Verified 2026-12-20 with `agentid mint-dev` and `agentid wrap -- landfall mcp`:
all five `desktop_*` tools mapped, but since the dev delegation does not
permit `landfall` actions, `desktop_status` was denied with a signed receipt
and the Landfall child process saw nothing (empty stderr). That is the
boundary's deny-by-default behaviour working. Permitting the tools needs a
signed mandate.

Mandate policy (approved):
- `desktop.status`, `desktop.observe`: read, allowed.
- `desktop.act`: write at the AgentID layer (side-effect tools must route to an HTTP downstream, which ours do not); Landfall's own gate always requires human approval for it.
- `desktop.session`: write, allowed (panic must stay reachable).
- `desktop.approve`: not mapped at all - the approval channel is human-only.

After compiling the mandate: `config check` reports `config ok: 4 tools, mode
enforce`. Wrapped calls to `desktop_status` and `desktop_act` both reached the
Landfall child, each with a signed receipt, and the act call was still stopped
by Landfall's gate. So the layers are: AgentID decides what the agent may do,
Landfall decides what this action may do now, and the human decides the rest.

## 3. Tool surface

| Tool | Side effect | Notes |
|---|---|---|
| `desktop_status` | none | mode, pending approval, tool list |
| `desktop_observe` | screen capture | frame metadata (pixels next) |
| `desktop_act` | input injection | whole batch gated; one blocked action blocks all |
| `desktop_approve` | none | approve/deny a pending request id |
| `desktop_session` | session state | start/pause/resume/stop/panic |

## 4. Safety expectations

- R2/R3 actions wait for approval; an approval timeout denies.
- Any physical mouse/keyboard input pauses the session and cancels a pending
  approval.
- `desktop_session panic` halts everything.

## 5. Verified model endpoints (2026-12-20)

| Endpoint | Model | Result |
|---|---|---|
| `https://integrate.api.nvidia.com/v1` | `nvidia/nemotron-3.5-lightning-30b-a3b` | works - returned a real `Ask` step |
| `https://integrate.api.nvidia.com/v1` | `nvidia/nemotron-3.5-bolt-e4b` | 502 upstream |
| `https://integrate.api.nvidia.com/v1` | `google/gemma-3-*` | 404, not available to this account |
| `https://openrouter.ai/api/v1` | `google/gemma-4-*-it:free` | 429, shared free pool |
| `https://generativelanguage.googleapis.com/v1beta/openai` | `gemini-3.8-flash` | **works with vision** - correctly described the captured screen |
| `https://integrate.api.nvidia.com/v1` | `nvidia/nemotron-3-nano-omni-30b-a3b-reasoning` | 503 (multimodal safety screening) |

Run: `LANDFALL_BASE_URL=... LANDFALL_MODEL=... LANDFALL_API_KEY=... landfall plan "<goal>"`.
Keys are read from opencode's auth store at test time and never written to the repo.

## AgentID status

Disabled for now (2026-12-25, operator decision): Landfall runs without the
AgentID wrapper until the core functionalities are verified end to end. The
mandate smoke script (`tools/agentid_smoke.sh`) is kept working so the
boundary can be re-enabled without redoing the integration.
