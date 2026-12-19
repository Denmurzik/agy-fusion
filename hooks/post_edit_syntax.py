"""PostToolUse fast syntax checker for edited/written files (.py, .json, .toml, .js/.mjs/.cjs).

Outputs {} when valid (leaves original tool result untouched) or
{"overwriteResult": "..."} when a syntax error is detected.
"""
import ast
import json
import pathlib
import subprocess
import sys

try:
    import tomllib
except ImportError:
    tomllib = None


def check_file(path: pathlib.Path) -> str | None:
    ext = path.suffix.lower()
    if ext not in {".py", ".json", ".toml", ".js", ".mjs", ".cjs"}:
        return None
    if not path.is_file() or path.stat().st_size > 2 * 1024 * 1024:
        return None

    if ext == ".py":
        src = path.read_text(encoding="utf-8", errors="replace")
        try:
            ast.parse(src, filename=str(path))
        except SyntaxError as e:
            # run_workflow scripts allow top-level await; retry wrapped in async def
            if "outside async function" in str(e):
                try:
                    indented = "async def _wf():\n" + "\n".join("    " + ln for ln in src.splitlines())
                    ast.parse(indented, filename=str(path))
                    return None
                except SyntaxError as e2:
                    return f"Python SyntaxError at line {e2.lineno}: {e2.msg}"
            return f"Python SyntaxError at line {e.lineno}: {e.msg}"
        return None

    if ext == ".json":
        src = path.read_text(encoding="utf-8-sig", errors="replace")
        try:
            json.loads(src)
        except json.JSONDecodeError as e:
            return f"JSONDecodeError at line {e.lineno}, col {e.colno}: {e.msg}"
        return None

    if ext == ".toml" and tomllib is not None:
        src = path.read_text(encoding="utf-8-sig", errors="replace")
        try:
            tomllib.loads(src)
        except Exception as e:
            return f"TOML syntax error: {e}"
        return None

    if ext in {".js", ".mjs", ".cjs"}:
        try:
            res = subprocess.run(
                ["node", "--check", str(path)],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=4,
            )
            if res.returncode != 0:
                err = (res.stderr or res.stdout).strip().splitlines()[:6]
                return "Node syntax check failed:\n" + "\n".join(err)
        except Exception:
            return None

    return None


def main():
    try:
        payload = json.load(sys.stdin)
    except Exception:
        print("{}")
        return

    if payload.get("error"):
        print("{}")
        return

    tool_call = payload.get("toolCall") or {}
    args = tool_call.get("args") or {}
    raw_path = args.get("Path") or args.get("path")
    if not raw_path:
        print("{}")
        return

    err = check_file(pathlib.Path(str(raw_path)))
    if err:
        msg = f"Edit/write succeeded, BUT PostToolUse syntax check FAILED for {raw_path}:\n{err}\nFix this syntax error before proceeding."
        print(json.dumps({"overwriteResult": msg}, ensure_ascii=False))
    else:
        print("{}")


if __name__ == "__main__":
    main()
