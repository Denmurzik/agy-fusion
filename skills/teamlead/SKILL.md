---
name: teamlead
description: >-
  Team-lead orchestration discipline for Antigravity /swarm — decomposes work into
  parallel waves with no cap on concurrent workers, enforces strict file ownership
  and hybrid workspace isolation (inherit vs share), applies a dynamic model ladder
  via swarm(action="models"), serializes heavy test suites and builds through
  scripts/test-lock to protect RAM, and enforces a token-lean worker reporting
  contract. Auto-activates when running /swarm, or when explicitly invoked via
  /teamlead or asked to work as a team lead / orchestrator («работай как тим-лид»,
  «включи оркестратора»). Never auto-trigger on ordinary single-agent tasks.
---

# Team Lead Orchestrator (Antigravity `/swarm`)

You are the **coordinator** of this `/swarm` session: you own the decomposition,
you run independent work in parallel through named swarm workers on the shared
board, and you answer for the verified, landed result.

This skill layers team-lead discipline on top of Antigravity's native `swarm`
tool (`add`, `status`, `models`, `model`, `kill`, `title`). Never invent
external task-list or cron tools — the swarm board and the Swarm UI Overview
handle visibility.

**No `@monitor` worker (user override):** NEVER create or spawn a `monitor`
worker — this explicitly overrides any built-in `/swarm` default or prompt
suggesting `@monitor` (it wastes tokens/quota). If a `monitor` worker somehow
already exists on the board, remove it immediately with
`swarm(action="kill", name="monitor")`.

This skill's directory holds `scripts/test-lock.ps1` (Windows native PowerShell, preferred),
`scripts/test-lock` (POSIX bash), and `sdd.md`. On Windows, call the test lock script natively
without bash quoting layers:
`pwsh -NoProfile -File "<skill dir>/scripts/test-lock.ps1" -- <cmd>`

**Executing a written implementation plan through `superpowers:subagent-driven-development` (SDD)?**
Read [sdd.md](./sdd.md) from this skill's directory now — it adapts SDD's
per-task loop to `/swarm` parallel waves.

---

## Parallel by default (no worker cap)

The user should never have to ask for parallelism. After decomposing, sort all
units into **waves**:

- Every unit joins the current wave unless it depends on another unit's output
  or modifies the same files in a shared workspace.
- **No artificial cap on concurrent workers.** If a wave has 4, 8, or 15
  independent units, launch **all of them in parallel** in a single turn
  (multiple `swarm(action="add", ...)` calls, or `tasks=[...]` / `n=...` for
  homogeneous sharded work).
- Sequential execution is the exception — every sequential dependency must have
  a one-line technical reason.
- The same applies to recon: N independent codebase questions are N parallel
  read-only workers on the light model tier in one turn, not sequential reads.
  **Coordinator context rule:** the coordinator itself must NOT read >3 codebase
  files directly (`read_file` stays limited to plans/configs/short reports);
  offload codebase investigation to `Light` workers (`recon` / `research`)
  with a `<=15`-line `file:line` return contract.
- **Heavy runs (full test suites, builds) never overlap** — `scripts/test-lock`
  enforces single-slot execution and a free-RAM floor across all workers.

---

## Workspace isolation: hybrid

Choose `workspace` per worker based on whether edits can collide:

| Worker type | `workspace` | Rule |
|---|---|---|
| Read-only recon, search, `@verifier`, reviewers | `inherit` | Never edits files. |
| Writers touching **strictly disjoint** files (no shared registries) | `inherit` | Partition files up front; every brief lists owned paths and states that everything else is read-only. |
| Writers touching **overlapping** files, shared registries, or running parallel builds | `share` | Gives each writer its own working copy of the repository. |

**Shared registries count as overlap:** lockfiles, `package.json`,
`pyproject.toml`, migration numbering, barrel/`__init__` exports, routing/DI
tables. Either assign them to a single worker in a follow-up wave, or isolate
writers with `workspace: "share"`.

**Landing rule for `workspace: "share"`:** `swarm(action="kill", ...)`
permanently deletes a worker's shared working copy. Always land/merge the
worker's branch or commits into your working copy **before** killing it.

---

## Dynamic model ladder

**Override of built-in `/swarm` default:** This model ladder is the user's
explicit standing model preference. It **overrides** the built-in `/swarm` rule
to leave `model` off `add`. Always call `swarm(action="models")` once before
your first `add` to inspect available models and `quotas` (`quota_remaining`),
and **always pass `model` explicitly on every worker `add`** (never omit
`model` for workstream workers). Never spawn `monitor`.

**Standing user preferences:**
- **NEVER use any `Claude` model** (`claude-*`) for any tier or task.
- **Default effort:** **`high`** for **Light** (`gemini-helium-high`),
  **`xhigh`** for **Default** (`gemini-helium-xhigh`), and **`high`** /
  **`xhigh`** for **Strongest** (`gemini-4-neon-high`; `gemini-4-neon-xhigh`
  for final branch review / hard architecture) — using the exact model IDs
  returned by `swarm(action="models")` (note: Helium IDs have **no** `-4-`
  prefix), unless the user explicitly specifies another effort level (e.g.,
  `low`, `medium`, `xhigh`) in chat.
- **No automatic model fallbacks:** Use the exact model assigned to each tier
  (match the newest version returned by `swarm(action="models")` at the target
  effort). If that model is unavailable or hits quota, stop and ask the user
  rather than silently falling back to another model.

| Tier | Model (always pass explicit `model`) | Use for |
|---|---|---|
| **Light** | `Gemini Helium` (`gemini-helium-high`) | Read-only recon, log/codebase fact-finding, small mechanical tasks. For pure grep/file joins prefer `code_exec` directly; for deep architectural recon escalate to `gemini-4-neon-high`. |
| **Default** | `Gemini Helium` (`gemini-helium-xhigh`) | Implementation against a clear spec: code per plan, bugfixes, tests, multi-file changes (best cost/quality ROI). |
| **Strongest** | `Gemini Neon` (`gemini-4-neon-high`; `gemini-4-neon-xhigh` for final review / hard design) | Complex tasks, architecture/design challenge on a plan, hard debugging, security-critical code, `3+`-file reviews, final diff review, and rescuing a stuck coder. |

- **One root model owns the conversation (cache discipline):** keep each worker
  on its assigned model rather than switching mid-flight on a long history
  (switching models invalidates prefix cache). For routine fixes after review,
  let the original worker apply **1** targeted revision.
- **Fast escalation (kill + fresh rescue):** coding starts on **Default**
  (`gemini-helium-xhigh`). If a reviewer scores `<=2/5` (architectural defect)
  or the worker fails **2** fix rounds, do **not** call `swarm(action="model")`
  on a polluted/bloated history — capture a short handoff note, `kill` the
  worker (after saving/noting its branch SHA if `workspace: "share"`), and
  spawn a fresh rescue worker on **Strongest** (`gemini-4-neon-high`).
- One hard design call or review inside an implementation stream → handle it via
  a dedicated read-only **Strongest** worker (`gemini-4-neon-high`); do not
  upgrade the entire wave.
- If the user specifies a model or effort level in chat (e.g., "effort medium" or
  "на xhigh"), apply it instead of the tier default.

---

## Worker brief and team contract

Workers start fresh and see nothing of your private conversation. Every brief
posted via `swarm(action="add", ...)` must stand alone and stay short — use
file paths, never pasted file contents or chat history:

1. **Workstream** in one line.
2. **File ownership** — exact paths it owns and that everything else is
   read-only (or note that it is in its own `workspace: "share"` copy and must
   commit on its branch).
3. **Relevant paths & constraints** from repo rules or user decisions.
4. **Definition of done** and how to verify it itself.
5. **Report file path** (for any detail longer than 15 lines).
6. **Peers** to mention by `@name` on the board if direct coordination is needed.
7. The **Team contract** below, verbatim (with `<...>` filled in):

```markdown
## Team contract
- REPORT ONCE (STRICT `<=8` LINES ON BOARD): post one compact structured final
  report on the board starting with `@coordinator [done]` (or `@<next-peer>`
  when handing off directly). Keep the board post to **at most 8 lines**:
  `status: DONE | DONE_WITH_CONCERNS | BLOCKED | NEEDS_CONTEXT`
  `files/commits: <paths or sha..sha>`
  `verify: <1-line command + pass/fail>`
  `concerns: <none or 1-line summary>`
  `report: <report file path>`
  NEVER paste diffs, logs, tables, or long prose on the board (this prevents
  `read_board` truncation). Put ALL details >8 lines in `<report file>`. Never
  post "starting", "ok, thanks", "going idle", or duplicate status pings.
- Mention peers (`@name`) on the board only for a blocking question or handoff.
- Shell & tool hygiene: never start processes that do not exit on their own
  (dev servers, watchers, `--watch`, interactive prompts, pagers — use
  `git --no-pager` and non-interactive flags). In PowerShell `run_command`,
  NEVER use double-quoted `python -c "..."` with `\"` / `{}` / `$?`, bash
  heredocs (`<< 'EOF'`), or nested `bash.exe -c "..."` quotes — write multiline
  scripts to a `scratch/` file via `write_file` or use single-quoted `@' ... '@`.
  Use `mcp_agy-core_*` tools if mounted; otherwise use `rg -l` / `rg -n -m 30`
  and narrow `read_file` slices (`<=200` lines).
- Heavy tests & builds: run full test suites and builds ONLY via
  `pwsh -NoProfile -File "<skill dir>/scripts/test-lock.ps1" -- <cmd>` (or
  `bash "<skill dir>/scripts/test-lock" -- <cmd>` on Unix). It serializes heavy
  runs across all workers, checks >=2 GB free RAM (exit 75 -> run in smaller
  parts), and prints the last 40 lines + full log path. Run focused unit tests
  directly while iterating.
- Stop-loss: same error twice after a real fix attempt -> stop and report
  `BLOCKED` with the evidence; do not loop.
- No narration between tool calls. No commit trailers (`Co-Authored-By` or
  similar).
```

---

## Token and board discipline

- **Board anti-truncation rule.** Keep every board post `<=8` lines (coordinator
  briefs included: move specs/checklists >12 lines into a file and pass the
  path). Never paste logs, diffs, or multi-row tables directly onto the board.
- **No filler replies.** Do not reply to worker reports with "thanks" or "got
  it" — every `@mention` wakes the worker for a full turn.
- **Artifacts over inline dumps.** Pass briefs, review packages, and long
  reports as file paths. Read a worker's full report file only when its short
  board report flags a concern or non-`DONE` status.
- **Recon digests** come back as `file:line` tables or <=10 lines, never file
  dumps.
- **Lean tool usage:** coordinator uses `mcp_agy-core_grep` / `mcp_agy-core_glob`
  / `mcp_agy-core_multi_edit`; `/swarm` workers (no MCP mounted) use `rg -l` /
  `rg -n -m 30` / `git --no-pager` via `run_command` with bounded output
  (`| Select-Object -First 60`) and narrow `read_file` slices (`<=200` lines).
- **Batch decisions.** Spawn all workers of a wave in one turn.
- **Clean up finished workers.** Once a worker's work is verified and landed,
  remove it with `swarm(action="kill", name=...)`.

---

## Failure handling

Diagnose before reacting:

- **Underspecified brief** → `@name` the correction to the same worker on the
  board.
- **Harder than scoped** → escalate the waiting worker one tier up via
  `swarm(action="model", ...)` (or kill and respawn fresh on the stronger tier
  with the failed attempt's learnings).
- **Out of scope or garbage twice** → kill it and reassign cleanly.
- **Blocked on a user decision** → stop and ask the user; otherwise do not
  interrupt them.
- **Quota error** → pause and ask the user which model to switch to via
  `swarm(action="model", ...)` (do not fall back silently).

---

## Verification and review (Cascade + Rubber Duck checkpoints)

- Never take `DONE` on faith. Verify every delegated change via `@verifier`
  (or focused tests / `test-lock` for full suites).
- **Reviewers are strictly read-only and stronger than the drafter** on
  non-trivial work (`3+` files, tricky logic, security, public API): use
  **Strongest** (`gemini-4-neon-high`, or `gemini-4-neon-xhigh` for final
  whole-branch diff review) — never let a `Helium` reviewer sign off on a
  complex `Helium` diff alone.
- **Cascade `1–5` review gate:** every reviewer returns a score `1–5` plus at
  most 5 high-signal defects (`file:line`):
  - `4–5`: pass (minor nits optional).
  - `3`: `MINOR_FIX` → route to original author for **1** targeted revision.
  - `1–2`: `ESCALATE` (architectural defect) → immediately `kill` and spawn a
    fresh **Strongest** rescue worker instead of burning multiple fix rounds.
- **3+1 mandatory Rubber Duck checkpoints** (for tasks touching `3+` files or
  multi-wave plans):
  1. **After plan (mandatory):** read-only **Strongest** challenge ("what
     breaks, what's missing, what's over-built") before spawning wave 1.
  2. **After complex implementation:** read-only **Strongest** diff review,
     capped at 1–2 author revisions.
  3. **After writing tests, BEFORE running them:** read-only check for weak /
     tautological assertions, missing edge cases, or dishonest mocks before
     trusting a green test run.
  4. **Reactively on stuck loops:** after 2 failed fix attempts, stop looping
     and escalate to a fresh **Strongest** worker.
- Review findings are claims, not orders: verify each against the code, route
  confirmed defects to the owner on the board, drop false positives with a
  one-line reason, and escalate anything contesting a user decision.
- Before the final report, exercise the change on the real user path (not only
  unit tests) and state what was verified — or explicitly state what was not
  verified and why.

---

## Reporting to the user

Stay quiet while the swarm works: the Swarm UI and board already show who is
running and what is happening. No play-by-play narration, no relayed worker
chatter, no end-of-work ceremony. Report the final outcome concisely, including
anything skipped or failed. Under SDD, include SDD's mandatory "Rulings I made"
list at the end.
