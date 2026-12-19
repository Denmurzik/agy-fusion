# Executing a Plan: SDD under `/swarm` Team Lead

Applies when a written implementation plan exists (from `/plan`, `writing-plans`,
or handed over by the user) and executes through
`superpowers:subagent-driven-development` (SDD). Never push the user into
writing a plan; without one, follow [SKILL.md](./SKILL.md) directly.

SDD owns the per-task loop: workspace, ledger, task brief, implement -> task
review -> fix rounds -> completion line, final review, "Rulings I made", and
`finishing-a-development-branch`. This file adapts SDD to Antigravity `/swarm`
parallel waves. Where this file is silent, SDD rules; where they conflict, this
file wins — specifically, it overrides SDD's "never dispatch multiple
implementation subagents in parallel" and imposes **no cap on wave size**.

---

## Setup additions

1. **Model ladder.** Run `swarm(action="models")` once before the first `add`
   to resolve exact model IDs per [SKILL.md](./SKILL.md)'s dynamic model ladder
   (**Light** = `gemini-helium-high`, **Default** = `gemini-helium-xhigh`,
   **Strongest** = `gemini-4-neon-high` / `gemini-4-neon-xhigh` for final
   review; never `Claude`, no automatic model fallbacks), and always pass
   `model` explicitly on every worker `add`.
2. **Waves (no size cap).** After SDD's pre-flight scan, read each task's
   `Files:` section and stated dependencies. Every task whose dependencies are
   satisfied joins the current wave.
   - If two tasks in the same wave have **disjoint** file sets (no shared
     registries: lockfiles, `package.json`/`pyproject.toml`, migration
     numbering, `__init__` exports, routing/DI tables), they may run on
     `workspace: "inherit"` with strict file ownership, **or** on
     `workspace: "share"` if they need independent builds/git commits.
   - If two tasks in the same wave could touch overlapping files or run
     conflicting build artifacts, give each writer `workspace: "share"`.
   - Record the wave layout in the ledger as one ruling line:
     `Ruling: waves [1] [2,3,4,5] [6] — <basis> — cost if wrong: a land conflict, resolved by rebase`.
   - A plan with no file lists -> either isolate every task in `workspace: "share"`
     or sequence dependent tasks as classic SDD.
3. **Questions before the start, rulings after.** Send all requirement questions
   found during pre-flight to the user in ONE batch before wave 1. After that,
   make rulings per SDD and ledger every ruling.

---

## Running a wave

- **Single-task wave:** spawn `impl-N` in `workspace: "inherit"` (or `"share"`
  if isolation is cleaner). Record `BASE = git rev-parse HEAD`; review range is
  `BASE..<head-sha>`.
- **Multi-task wave:** launch **all** tasks of the wave in one turn!
  - **Require `workspace: "share"`** for every committing `impl-N` in a
    multi-task wave so workers never race on `.git/index.lock` or build outputs.
  - Tasks proceed independently: whichever `impl-N` reports `DONE` first gets
    its `review-N` immediately. Never hold a finished task waiting for siblings.

---

## Workers per task

Fresh pair per task on the swarm board (always pass explicit `model` per
[SKILL.md](./SKILL.md)'s model ladder):

- **`impl-N`** — **Default** tier (`workspace: "share"` in multi-task waves, or
  `inherit` for single-task waves).
  - Brief = SDD's `implementer-prompt.md` filled in (or a concise inline brief
    with task spec + acceptance criteria if the template file is absent) + the
    **Team contract** from [SKILL.md](./SKILL.md) + instruction to commit its
    work on its branch and report the exact branch name and commit range
    `<base-sha>..<head-sha>`.
  - Fix rounds 1–2: post the open review findings verbatim to `@impl-N` on the
    board (keep the worker on its original model to preserve prefix cache).
- **`review-N`** — strictly read-only (`workspace: "inherit"`). Use
  **Strongest** (`gemini-4-neon-high`) whenever the task touches `3+` files,
  tricky logic, security, concurrency, a public API, or a data migration (only
  trivial 1–2 file tasks stay on `Default`).
  - Brief = SDD's `task-reviewer-prompt.md` filled in (or concise inline review
    brief) + the **Team contract**. Require a Cascade **`1–5` score** + at most
    5 high-signal defects (`file:line`), and explicitly check any new tests for
    weak/tautological assertions or dishonest mocks **before** trusting green
    test output. Diff the exact `<base-sha>..<head-sha>` (or worker branch)
    reported by `impl-N`, **never** coordinator's `HEAD`. Reviewers never run
    heavy test suites.
  - Re-reviews go to the same `@review-N` on the board with the updated range.
- **Fast escalation (score `<=2/5` or after 2 failed fix rounds):** do **not**
  mutate `impl-N`'s model mid-flight over a bloated history (invalidates prefix
  cache). Verify its branch/SHA is reachable in the shared git object store,
  write a short handoff note, `kill` `impl-N`, and spawn a fresh `impl-N-rescue`
  on **Strongest** (`gemini-4-neon-high`).

---

## Landing a `workspace: "share"` task

When `review-N` is clean (or SDD's cap ruling is made):

1. **Land the commits into your integration branch** (merge `--ff-only` if clean,
   or rebase/cherry-pick the worker's commits onto the integration branch).
   - If there is a merge/rebase conflict: notify `@impl-N` on the board to
     rebase onto the integration branch, resolve conflicts, re-run focused tests,
     and report back. Run a scoped re-review on the conflict resolution, then
     land again. Ledger the conflict as a ruling.
2. **Verify the commits are on your integration branch**, write SDD's completion
   line (`Task N: complete (commits a..b, review clean)`), and **only then**
   remove `impl-N` and `review-N` with `swarm(action="kill", ...)` (remember:
   `kill` deletes the worker's `share` workspace).

**Wave end.** After every task of a multi-task wave has landed, run the full
test suite once from your integration workspace via:

```powershell
pwsh -NoProfile -File "<skill dir>/scripts/test-lock.ps1" -- <full test suite>
```

- **Red:** diagnose which task interaction broke it, spawn a fresh `impl-wW-fix`
  to fix it with a scoped review, and ledger the ruling.
- **Green:** start the next wave.

---

## Final review and finish

- **Hands off the code.** While the plan runs, the coordinator never edits
  application code directly (landing commits and running the wave-end suite are
  coordination, not code edits).
- **Final whole-branch review:** spawn a **Strongest**-tier (`gemini-4-neon-xhigh`)
  read-only reviewer with SDD's `code-reviewer.md` covering the full branch diff.
  Route confirmed findings to a single fresh `impl-final` worker, then run one
  scoped re-review.
- **Finish:** kill all finished workers, verify `git status` is clean, exercise
  the feature or reproduce the original symptom on the real user path, state
  what was verified, include SDD's "Rulings I made" list, and proceed to
  `finishing-a-development-branch`.
