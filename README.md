# AGY Fusion

Production multi-agent coding kit for **Antigravity CLI (`agy 1.6.1+`)**, combining `/swarm` parallel wave orchestration, Copilot Fusion / Rubber Duck review discipline, zero-token lifecycle hooks, and a local Rust **Code Mode** MCP server (`agy-core-mcp`).

## What's Included

| Component | Path | Purpose |
|---|---|---|
| **`teamlead` skill** | `skills/teamlead/` (`SKILL.md`, `sdd.md`, `scripts/test-lock*`) | `/swarm` orchestrator: unlimited parallel waves, hybrid workspace isolation (`inherit` vs `share`), calibrated Gemini model ladder (`Light: gemini-helium-high`, `Default: gemini-helium-xhigh`, `Strongest: gemini-4-neon-high` / `xhigh`), Cascade `1–5` gate, 3+1 Rubber Duck checkpoints (including test review **before running**), and cache-safe `kill + fresh rescue`. |
| **Read-only subagents** | `agents/critic.md`, `agents/recon.md` | Strictly read-only `critic` (`pro`, Cascade `1–5`, max 5 `file:line` findings) and fast `recon` (`flash`, `<=20`-line codebase summaries). |
| **Bounded critique workflow** | `workflows/cascade_critique.py` | Reusable `run_workflow` Python template with `with_budget(max_tokens, max_agents, max_seconds)`, `tokens_used()`, `parallel()` multi-angle critique (`correctness`, `tests`, `security`), and strict JSON schema. |
| **Zero-token lifecycle hooks** | `hooks.json`, `hooks/pre_tool_guard.py`, `hooks/post_edit_syntax.py` | `PreToolUse` safety guard (`deny` on `git push --force`, `rm -rf /`, broad `find /` without `-maxdepth`, printing `.env`) + `PostToolUse` instant syntax check for `.py`, `.json`, `.toml`, `.js/.mjs/.cjs`. |
| **Context & Code Mode rules** | `rules/AGENTS.md` | Search-first / slice-only discipline, Runtime Join & Filter (Code Mode), and Prefix Cache stability. |
| **Rust Code Mode MCP server** | `mcp/agy-core-mcp/` | Zero-bloat local Rust MCP server (only `serde_json` dependency) providing `code_exec` (preloaded read-only Python runtime with `glob`, `grep`, `read_lines`, `read_text`, `json_load`, `git_diff`, `git_status`, `table`, 4000-char cap), `grep`, `glob`, `batch_read`, `outline`, `multi_edit` (atomic, ±15-line unique anchor tolerance), and `fetch_url` (HTML→Markdown + TLS retry). Read-only tools advertise MCP `readOnlyHint: true` for `agy 1.6.1+` Auto mode. |

---

## 1. Install the Plugin

```bash
agy plugin install https://github.com/Denmurzik/agy-fusion
```

Or validate directly before installing:

```bash
agy plugin validate https://github.com/Denmurzik/agy-fusion --strict
```

Requires **Python 3.10+** in `PATH` (for `hooks/*.py` and `code_exec`) and **ripgrep (`rg`)** in `PATH`.

---

## 2. Build & Enable `agy-core-mcp` (Optional, Recommended)

No prebuilt binaries are committed — compile the Rust MCP server natively for your OS (Windows, macOS, or Linux; requires Rust / `cargo`):

```bash
git clone https://github.com/Denmurzik/agy-fusion.git
cd agy-fusion/mcp/agy-core-mcp
cargo test
cargo build --release
```

Copy the compiled binary (`target/release/agy-core-mcp` or `agy-core-mcp.exe`) to a stable path (e.g. `~/.gemini/config/bin/`) and register it in `~/.gemini/config/mcp_config.json`:

```json
{
  "mcpServers": {
    "agy-core": {
      "command": "/path/to/agy-core-mcp",
      "disabled": false,
      "timeoutSeconds": 600,
      "tools": {
        "batch_read": { "eager": true },
        "code_exec":  { "eager": true },
        "fetch_url":  { "eager": true },
        "glob":       { "eager": true },
        "grep":       { "eager": true },
        "multi_edit": { "eager": true },
        "outline":    { "eager": true }
      }
    }
  }
}
```

Restart `agy` (start a new session) so the hooks, agents, skills, and MCP server load.

---

## License

MIT — see [LICENSE](./LICENSE).
