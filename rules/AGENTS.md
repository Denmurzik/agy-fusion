# AGY Fusion — Context Economy & Code Mode Rules

## 1. Context Economy (Search-First, Slice-Only)
- **Never dump whole files** (`>220` lines) into the main conversation. Locate targets first with `mcp_agy-core_grep` (`output_mode="files_with_matches"` first, then targeted `content` with `head_limit`), `mcp_agy-core_glob` (`tree=true` or `pattern`), or `mcp_agy-core_outline` (symbol map with line numbers before reading large files); inside `/swarm` workers without MCP, fall back to `rg -l` / `rg -n -m 30` / `rg --files`.
- **Prefer `mcp_agy-core_batch_read`** to read multiple targeted file slices in a single tool call, **`mcp_agy-core_multi_edit`** for atomic multi-hunk edits, and **`mcp_agy-core_fetch_url`** for reading docs/web pages.
- **Never re-read** an unchanged file or line slice that is already in context.
- **Keep command output small at the source**: prefer `head`, `tail`, `rg -m`, `git --no-pager diff --stat`, `pytest -q --tb=short`, or a short filter instead of printing raw logs.
- **Runtime Join & Filter (Code Mode discipline)**: when a task requires correlating `>5` files, logs, diffs, or manifests, use `mcp_agy-core_code_exec` (preloaded read-only Python runtime with `glob`, `grep`, `read_lines`, `read_text`, `json_load`, `git_diff`, `git_status`, `table` and 4000-char output cap) or `run_workflow` so joins/filtering happen in RAM and return only a `<=40`-line summary to context.
- **Prefix Cache stability**: avoid switching model/effort or toggling MCP servers mid-session on long tasks; start a fresh session for unrelated work.

## 2. Subagent Offloading
- When exploration, log analysis, or codebase mapping needs **>3 files** or multi-step searching, delegate to `invoke_subagent(TypeName="recon")` instead of filling the main context with raw reads.
- For complex plans (`3+` files), non-trivial diffs, or reviewing tests **before running them**, delegate to `invoke_subagent(TypeName="critic")` (strictly read-only Cascade `1–5` critic).
- Require subagents to return concise findings (`<=20` lines, `file:line` references, no pasted code blocks).
