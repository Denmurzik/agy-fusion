use crate::util::{
    find_rg_exe, is_broad_home_or_root, resolve_target_path, run_streaming, truncate_head,
};
use serde_json::{json, Value};

const DEFAULT_HEAD_LIMIT: usize = 40;
const MAX_HEAD_LIMIT: usize = 150;
const DEFAULT_MAX_CHARS: usize = 8_000;
const HARD_MAX_CHARS: usize = 24_000;

pub fn schema() -> Value {
    json!({
        "name": "grep",
        "description": "Fast ripgrep search. Defaults to output_mode='files_with_matches' and head_limit=40 to protect context. Supports regex, fixed_strings, glob/type filters, and content with context lines.",
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        },
        "inputSchema": {
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Regex (or literal if fixed_strings=true) pattern to search for." },
                "path": { "type": "string", "description": "Directory or file path to search (defaults to current directory)." },
                "glob": { "type": "string", "description": "File glob filter passed to rg -g (e.g. '*.ts', '!*.test.ts')." },
                "type": { "type": "string", "description": "Ripgrep file type filter (e.g. 'ts', 'rust', 'py', 'cpp')." },
                "output_mode": {
                    "type": "string",
                    "enum": ["files_with_matches", "content", "count"],
                    "description": "Default: 'files_with_matches'. Use 'content' for matching lines with line numbers, 'count' for match counts per file."
                },
                "ignore_case": { "type": "boolean", "description": "Case-insensitive search (-i)." },
                "fixed_strings": { "type": "boolean", "description": "Treat pattern as literal string (-F)." },
                "multiline": { "type": "boolean", "description": "Enable multiline matching (-U --multiline-dotall)." },
                "before": { "type": "integer", "description": "Context lines before match (-B, content mode only)." },
                "after": { "type": "integer", "description": "Context lines after match (-A, content mode only)." },
                "context": { "type": "integer", "description": "Context lines around match (-C, content mode only)." },
                "head_limit": { "type": "integer", "description": "Max output lines to return (default 40, max 150)." },
                "max_chars": { "type": "integer", "description": "Max output characters (default 8000, max 24000)." }
            },
            "required": ["pattern"]
        }
    })
}

pub fn execute(args: &Value) -> Result<String, String> {
    let pattern = args
        .get("pattern")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing required parameter: pattern".to_string())?;

    let (target, _explicit) = resolve_target_path(args.get("path").and_then(|v| v.as_str()));
    if !target.exists() {
        return Err(format!("Path does not exist: {}", target.display()));
    }

    let mode = args
        .get("output_mode")
        .and_then(|v| v.as_str())
        .unwrap_or("files_with_matches");

    let head_limit = args
        .get("head_limit")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, MAX_HEAD_LIMIT))
        .unwrap_or(DEFAULT_HEAD_LIMIT);

    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(500, HARD_MAX_CHARS))
        .unwrap_or(DEFAULT_MAX_CHARS);

    let glob_filter = args.get("glob").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let type_filter = args.get("type").and_then(|v| v.as_str()).filter(|s| !s.is_empty());

    let mut rg_args: Vec<String> = vec![
        "--color=never".to_string(),
        "--no-heading".to_string(),
        "--max-columns=300".to_string(),
        "--max-columns-preview".to_string(),
    ];

    match mode {
        "files_with_matches" => rg_args.push("-l".to_string()),
        "count" => rg_args.push("-c".to_string()),
        "content" => rg_args.push("-n".to_string()),
        other => return Err(format!("Invalid output_mode: {other}")),
    }

    if args.get("ignore_case").and_then(|v| v.as_bool()).unwrap_or(false) {
        rg_args.push("-i".to_string());
    }
    if args.get("fixed_strings").and_then(|v| v.as_bool()).unwrap_or(false) {
        rg_args.push("-F".to_string());
    }
    if args.get("multiline").and_then(|v| v.as_bool()).unwrap_or(false) {
        rg_args.push("-U".to_string());
        rg_args.push("--multiline-dotall".to_string());
    }
    if mode == "content" {
        if let Some(c) = args.get("context").and_then(|v| v.as_u64()) {
            rg_args.push("-C".to_string());
            rg_args.push(c.min(20).to_string());
        } else {
            if let Some(b) = args.get("before").and_then(|v| v.as_u64()) {
                rg_args.push("-B".to_string());
                rg_args.push(b.min(20).to_string());
            }
            if let Some(a) = args.get("after").and_then(|v| v.as_u64()) {
                rg_args.push("-A".to_string());
                rg_args.push(a.min(20).to_string());
            }
        }
    }

    if let Some(g) = glob_filter {
        rg_args.push("-g".to_string());
        rg_args.push(g.to_string());
    }
    if let Some(t) = type_filter {
        rg_args.push("-t".to_string());
        rg_args.push(t.to_string());
    }

    let mut depth_note = "";
    if target.is_dir() && is_broad_home_or_root(&target) && glob_filter.is_none() && type_filter.is_none() {
        rg_args.push("--max-depth".to_string());
        rg_args.push("4".to_string());
        depth_note = "[note: broad root/home path auto-capped to --max-depth 4; pass a project subdirectory for deeper search]\n";
    }

    rg_args.push("--".to_string());
    rg_args.push(pattern.to_string());
    rg_args.push(target.to_string_lossy().into_owned());

    let res = run_streaming(&find_rg_exe(), &rg_args, None, &[], 30_000, 4 * 1024 * 1024);
    if let Some(err) = res.spawn_error {
        return Err(format!("Failed to execute rg: {err}"));
    }
    if res.timed_out {
        return Err("grep timed out after 30s; narrow the path or glob filter.".to_string());
    }
    if res.exit_code == 1 && res.stdout.trim().is_empty() {
        return Ok(format!("{depth_note}No matches found."));
    }
    if res.exit_code > 1 && res.stdout.trim().is_empty() {
        return Err(format!("rg error (exit {}): {}", res.exit_code, res.stderr.trim()));
    }

    let lines: Vec<&str> = res.stdout.lines().collect();
    let total = lines.len();
    let shown = total.min(head_limit);
    let mut out = String::new();
    if !depth_note.is_empty() {
        out.push_str(depth_note);
    }
    out.push_str(&lines[..shown].join("\n"));
    if total > shown {
        out.push_str(&format!(
            "\n\n[... showing {shown} of {total} lines (head_limit={head_limit}). Narrow path/glob or raise head_limit up to {MAX_HEAD_LIMIT}.]"
        ));
    }
    if !res.stderr.trim().is_empty() && res.exit_code != 0 {
        let warn: String = res.stderr.lines().take(3).collect::<Vec<_>>().join("\n");
        out.push_str(&format!("\n[rg warnings]: {warn}"));
    }

    Ok(truncate_head(&out, max_chars, "grep"))
}
