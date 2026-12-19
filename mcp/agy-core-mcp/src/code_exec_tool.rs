use crate::util::{find_rg_exe, resolve_target_path, run_streaming, truncate_head};
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static RUN_SEQ: AtomicU64 = AtomicU64::new(1);

const PYTHON_PRELUDE: &str = r#"import builtins as _builtins
import collections
from collections import Counter, defaultdict
import itertools
import json
import math
import os
import pathlib
from pathlib import Path
import re
import shutil
import subprocess
import sys

CWD = Path.cwd()
_RG_EXE = os.environ.get("AGY_RG_EXE", "rg")
_ALLOW_WRITE = os.environ.get("AGY_ALLOW_WRITE", "0") == "1"

if not _ALLOW_WRITE:
    _orig_open = _builtins.open

    def _ro_open(file, mode="r", *args, **kwargs):
        if any(flag in str(mode) for flag in ("w", "a", "x", "+")):
            raise PermissionError(
                f"code_exec is read-only by default (mode={mode!r} on {file!r}); pass allow_write=true to mutate files"
            )
        return _orig_open(file, mode, *args, **kwargs)

    _builtins.open = _ro_open
    Path.write_text = lambda self, *a, **kw: (_ for _ in ()).throw(
        PermissionError("code_exec is read-only by default; pass allow_write=true")
    )
    Path.write_bytes = lambda self, *a, **kw: (_ for _ in ()).throw(
        PermissionError("code_exec is read-only by default; pass allow_write=true")
    )
    Path.unlink = lambda self, *a, **kw: (_ for _ in ()).throw(
        PermissionError("code_exec is read-only by default; pass allow_write=true")
    )
    for _fn in ("remove", "unlink", "rmdir", "rename", "replace"):
        setattr(
            os,
            _fn,
            lambda *a, _n=_fn, **kw: (_ for _ in ()).throw(
                PermissionError(f"os.{_n} blocked in read-only code_exec; pass allow_write=true")
            ),
        )
    for _fn in ("rmtree", "move"):
        setattr(
            shutil,
            _fn,
            lambda *a, _n=_fn, **kw: (_ for _ in ()).throw(
                PermissionError(f"shutil.{_n} blocked in read-only code_exec; pass allow_write=true")
            ),
        )


def _run_cmd(args, cwd=None):
    res = subprocess.run(
        args,
        cwd=str(cwd) if cwd else None,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    return res.stdout


def glob(pattern=None, path=None, max_depth=None, limit=500):
    args = [_RG_EXE, "--files"]
    if pattern:
        args += ["-g", pattern]
    if max_depth is not None:
        args += ["--max-depth", str(max_depth)]
    if path:
        args.append(str(path))
    out = _run_cmd(args)
    lines = [ln for ln in out.splitlines() if ln.strip()]
    return lines[:limit] if limit else lines


def grep(pattern, path=None, glob=None, fixed=False, ignore_case=False, max_count=200):
    args = [_RG_EXE, "--no-heading", "--line-number", "--color=never"]
    if fixed:
        args.append("-F")
    if ignore_case:
        args.append("-i")
    if glob:
        args += ["-g", glob]
    args.append(pattern)
    if path:
        args.append(str(path))
    out = _run_cmd(args)
    results = []
    for ln in out.splitlines():
        parts = ln.split(":", 2)
        if len(parts) == 3 and parts[1].isdigit():
            results.append({"path": parts[0], "line": int(parts[1]), "text": parts[2]})
        elif len(parts) == 2 and parts[0].isdigit():
            results.append({"path": str(path or ""), "line": int(parts[0]), "text": parts[1]})
        if max_count and len(results) >= max_count:
            break
    return results


def read_lines(path, start=1, end=None):
    p = Path(path)
    with _builtins.open(p, "r", encoding="utf-8", errors="replace") as f:
        lines = f.read().splitlines()
    s = max(1, int(start)) - 1
    e = int(end) if end is not None else len(lines)
    return lines[s:e]


def read_text(path, start=1, end=None):
    return "\n".join(read_lines(path, start=start, end=end))


def json_load(path):
    with _builtins.open(Path(path), "r", encoding="utf-8", errors="replace") as f:
        return json.load(f)


def git_diff(rev_range=None, stat=False, path=None):
    args = ["git", "--no-pager", "diff"]
    if stat:
        args.append("--stat")
    if rev_range:
        args.append(str(rev_range))
    if path:
        args += ["--", str(path)]
    return _run_cmd(args)


def git_status():
    out = _run_cmd(["git", "--no-pager", "status", "--porcelain"])
    return [ln for ln in out.splitlines() if ln.strip()]


def table(rows, headers=None, max_rows=50):
    rows = list(rows)[:max_rows]
    if not rows:
        return "(empty)"
    if headers is None and isinstance(rows[0], dict):
        headers = list(rows[0].keys())
        rows = [[r.get(h, "") for h in headers] for r in rows]
    lines = []
    if headers:
        lines.append("| " + " | ".join(str(h) for h in headers) + " |")
        lines.append("| " + " | ".join("---" for _ in headers) + " |")
    for r in rows:
        lines.append("| " + " | ".join(str(c).replace("\n", " ") for c in r) + " |")
    return "\n".join(lines)


_user_code_path = os.environ["AGY_USER_CODE_PATH"]
with _builtins.open(_user_code_path, "r", encoding="utf-8") as _uf:
    _user_src = _uf.read()

exec(compile(_user_src, "<code_exec>", "exec"), globals())
"#;

pub fn schema() -> Value {
    json!({
        "name": "code_exec",
        "description": "Code Mode runtime: execute a short Python 3 script locally with preloaded codebase helpers (glob, grep, read_lines, read_text, json_load, git_diff, git_status, table, CWD) so multi-file joins, filtering, and aggregation run in RAM and return only a compact summary. Read-only by default (pass allow_write=true to mutate files).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "code": {
                    "type": "string",
                    "description": "Python 3 code to execute. Print only the final compact summary."
                },
                "cwd": {
                    "type": "string",
                    "description": "Optional working directory (Windows or /c/... MSYS path)."
                },
                "timeout_sec": {
                    "type": "integer",
                    "description": "Execution timeout in seconds (default 20, max 60)."
                },
                "max_chars": {
                    "type": "integer",
                    "description": "Max output characters returned to context (default 4000, max 24000; full output spills to temp log)."
                },
                "allow_write": {
                    "type": "boolean",
                    "description": "Default false (read-only guard blocks file writes/deletes). Set true only when intentionally writing files."
                }
            },
            "required": ["code"]
        }
    })
}

fn find_python_exe() -> String {
    if let Ok(p) = env::var("AGY_PYTHON_PATH") {
        if !p.trim().is_empty() {
            return p;
        }
    }
    if cfg!(windows) {
        "python".to_string()
    } else {
        "python3".to_string()
    }
}

fn make_temp_pair() -> Result<(PathBuf, PathBuf), String> {
    let dir = env::temp_dir().join("agy-core");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create temp dir: {e}"))?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let runner = dir.join(format!("code_runner-{ts}-{pid}-{seq}.py"));
    let user_code = dir.join(format!("code_user-{ts}-{pid}-{seq}.py"));
    Ok((runner, user_code))
}

pub fn execute(args: &Value) -> Result<String, String> {
    let code = args
        .get("code")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing required parameter: code".to_string())?;
    if code.trim().is_empty() {
        return Err("Parameter 'code' cannot be empty".to_string());
    }

    let (cwd, _explicit) = resolve_target_path(args.get("cwd").and_then(|v| v.as_str()));
    if !cwd.is_dir() {
        return Err(format!("Working directory does not exist: {}", cwd.display()));
    }

    let timeout_sec = args
        .get("timeout_sec")
        .and_then(|v| v.as_u64())
        .unwrap_or(20)
        .clamp(1, 60);
    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .unwrap_or(4000)
        .clamp(256, 24_000) as usize;
    let allow_write = args
        .get("allow_write")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let (runner_path, user_code_path) = make_temp_pair()?;
    fs::write(&runner_path, PYTHON_PRELUDE)
        .map_err(|e| format!("Failed to write runner script: {e}"))?;
    fs::write(&user_code_path, code)
        .map_err(|e| format!("Failed to write user script: {e}"))?;

    let rg_exe = find_rg_exe();
    let py_exe = find_python_exe();
    let user_code_str = user_code_path.to_string_lossy().into_owned();
    let allow_write_str = if allow_write { "1" } else { "0" };

    let run_args = vec![
        "-B".to_string(),
        "-X".to_string(),
        "utf8".to_string(),
        runner_path.to_string_lossy().into_owned(),
    ];
    let envs = [
        ("PYTHONIOENCODING", "utf-8"),
        ("PYTHONUTF8", "1"),
        ("PYTHONDONTWRITEBYTECODE", "1"),
        ("AGY_RG_EXE", rg_exe.as_str()),
        ("AGY_USER_CODE_PATH", user_code_str.as_str()),
        ("AGY_ALLOW_WRITE", allow_write_str),
    ];

    let res = run_streaming(
        &py_exe,
        &run_args,
        Some(&cwd),
        &envs,
        timeout_sec * 1000,
        256 * 1024,
    );

    let _ = fs::remove_file(&runner_path);
    let _ = fs::remove_file(&user_code_path);

    if let Some(err) = res.spawn_error {
        return Err(format!("Failed to spawn Python ({py_exe}): {err}"));
    }

    if res.timed_out {
        return Err(format!(
            "code_exec timed out after {timeout_sec}s\n{}",
            truncate_head(&res.stdout, max_chars.min(2000), "code_exec_timeout")
        ));
    }

    let mut combined = String::new();
    if !res.stdout.is_empty() {
        combined.push_str(res.stdout.trim_end_matches(['\r', '\n']));
    }
    if !res.stderr.trim().is_empty() {
        if !combined.is_empty() {
            combined.push_str("\n\n");
        }
        combined.push_str("[stderr]\n");
        combined.push_str(res.stderr.trim_end_matches(['\r', '\n']));
    }
    if combined.is_empty() {
        combined.push_str("(no output)");
    }

    let capped = truncate_head(&combined, max_chars, "code_exec");
    if res.exit_code != 0 {
        return Err(format!("code_exec exited with code {}:\n{}", res.exit_code, capped));
    }
    Ok(capped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_code_exec_basic_and_table() {
        let out = execute(&json!({
            "code": "rows = [{'k': 'a', 'v': 1}, {'k': 'b', 'v': 2}]\nprint(table(rows))"
        }))
        .expect("basic code_exec should succeed");
        assert!(out.contains("| k | v |"));
        assert!(out.contains("| a | 1 |"));
    }

    #[test]
    fn test_code_exec_readonly_blocks_write() {
        let err = execute(&json!({
            "code": "open('should_not_exist_12345.tmp', 'w').write('x')"
        }))
        .expect_err("write must be blocked in read-only mode");
        assert!(err.contains("PermissionError"));
    }

    #[test]
    fn test_code_exec_helpers_glob_and_read() {
        let cwd = env::current_dir().unwrap().to_string_lossy().into_owned();
        let out = execute(&json!({
            "cwd": cwd,
            "code": "files = glob('*.toml', max_depth=2)\nprint(len(files), files[0] if files else '')"
        }))
        .expect("glob helper should succeed");
        assert!(out.contains("Cargo.toml"));
    }
}
