"""PreToolUse safety guard for Antigravity CLI (run_command).

Reads protojson hook input from stdin and outputs {"decision": "allow"} or
{"decision": "deny", "reason": "..."} to stdout.
"""
import json
import re
import sys

BLOCK_RULES = [
    (
        re.compile(r"\bgit\s+push\b[^\n]*?(?:--force(?!-with-lease)\b|\s-f\b)", re.IGNORECASE),
        "Blocked force-push (`git push --force` / `-f`). Use `--force-with-lease` or ask the user explicitly.",
    ),
    (
        re.compile(r"\brm\s+-[a-zA-Z]*r[a-zA-Z]*f[a-zA-Z]*\s+(?:/|~|\$HOME|C:[/\\]?)\s*(?:$|[;&|])", re.IGNORECASE),
        "Blocked destructive recursive delete on root/home directory.",
    ),
    (
        re.compile(r"\bfind\s+(?:/|~|/c|C:[/\\]?)(?:\s|$)", re.IGNORECASE),
        "Blocked broad `find` from root/home without `-maxdepth`. Use `mcp_agy-core_glob` or `rg --files` scoped to a directory.",
    ),
    (
        re.compile(r"\b(?:cat|type|Get-Content|gc|more|less|head|tail)\b[^\n]*?[\s\"'/\\]\.env(?:\.local|\.prod)?(?:[\s\"';&|]|$)", re.IGNORECASE),
        "Blocked printing `.env` secret file to stdout.",
    ),
]


def main():
    try:
        payload = json.load(sys.stdin)
    except Exception:
        print(json.dumps({"decision": "allow"}))
        return

    tool_call = payload.get("toolCall") or {}
    args = tool_call.get("args") or {}
    cmd = str(args.get("CommandLine") or args.get("command") or "")

    for pattern, reason in BLOCK_RULES:
        if pattern.search(cmd):
            if "find" in reason and "-maxdepth" in cmd.lower():
                continue
            print(json.dumps({"decision": "deny", "reason": reason}, ensure_ascii=False))
            return

    print(json.dumps({"decision": "allow"}))


if __name__ == "__main__":
    main()
