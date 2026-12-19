"""Reusable HydraFusion-style bounded parallel read-only critique workflow.

Run via `run_workflow(ScriptPath="<plugin_dir>/workflows/cascade_critique.py", Args={...})`.
Args:
  target (str, required): Brief description + file paths or git diff range (e.g. "git diff main..HEAD").
  checkpoint (str, optional): "plan" | "diff" | "tests" (default: "diff").
  angles (list[str], optional): Review angles (default: ["correctness", "tests", "security"]).
  max_tokens (int, optional): Total token cap including cache reads (default: 400000).
  max_seconds (int, optional): Wall-clock timeout in seconds (default: 240).
"""

target = args.get("target", "").strip()
if not target:
    raise ValueError("args['target'] is required (e.g. file paths or git diff range)")

checkpoint = args.get("checkpoint", "diff")
angles = args.get("angles") or ["correctness", "tests", "security"]
max_tokens = int(args.get("max_tokens", 400_000))
max_seconds = int(args.get("max_seconds", 240))

CRITIC_SCHEMA = {
    "type": "object",
    "properties": {
        "angle": {"type": "string"},
        "score": {"type": "integer", "minimum": 1, "maximum": 5},
        "verdict": {"type": "string", "enum": ["PASS", "MINOR_FIX", "ESCALATE"]},
        "findings": {
            "type": "array",
            "maxItems": 5,
            "items": {
                "type": "object",
                "properties": {
                    "location": {"type": "string"},
                    "severity": {"type": "string", "enum": ["high", "medium"]},
                    "issue": {"type": "string"},
                },
                "required": ["location", "severity", "issue"],
            },
        },
    },
    "required": ["angle", "score", "verdict", "findings"],
}

ANGLE_GUIDANCE = {
    "correctness": "Focus on logic bugs, edge cases, state invariants, error handling, and broken contracts.",
    "tests": "Focus on weak/tautological assertions, dishonest mocks, and missing failure-path coverage.",
    "security": "Focus on injection, auth/permission bypasses, unsafe shell/path handling, and secret leaks.",
    "architecture": "Focus on coupling, missing requirements, over-engineering, and migration/API risks.",
}


async def run_critique(scope):
    phase(f"Parallel Critique ({checkpoint})")

    def make_critic(angle):
        focus = ANGLE_GUIDANCE.get(angle, f"Focus strictly on {angle}.")
        prompt = (
            f"Checkpoint: {checkpoint}\n"
            f"Angle: {angle}\n"
            f"Target: {target}\n\n"
            f"{focus}\n"
            "Strictly read-only. Return Cascade score 1-5 (4-5=PASS, 3=MINOR_FIX, 1-2=ESCALATE) "
            "and at most 5 concrete, high-signal findings with exact file:line locations."
        )
        return agent(
            prompt,
            schema=CRITIC_SCHEMA,
            role=f"Critic: {angle}",
            type_name="critic",
            workspace="inherit",
            model="pro",
        )

    results = await parallel(angles, make_critic)
    spent = tokens_used(scope)
    log(
        f"Critique complete: angles={len(results)}, "
        f"total_tokens={spent['total_tokens']}, cache_read={spent['cache_read_tokens']}"
    )
    return results


try:
    reviews = await with_budget(
        run_critique,
        max_tokens=max_tokens,
        max_agents=len(angles),
        max_seconds=max_seconds,
    )
except BudgetExceeded as e:
    log(f"Budget exceeded: {e}")
    raise

min_score = min(r["score"] for r in reviews)
overall_verdict = (
    "ESCALATE"
    if min_score <= 2
    else ("MINOR_FIX" if min_score == 3 else "PASS")
)

log(f"Overall Cascade decision: score={min_score}/5 verdict={overall_verdict}")
for r in reviews:
    log(f"[{r['angle']}] {r['score']}/5 ({r['verdict']}) — {len(r['findings'])} finding(s)")
    for f in r["findings"]:
        log(f"  - ({f['severity']}) {f['location']}: {f['issue']}")
