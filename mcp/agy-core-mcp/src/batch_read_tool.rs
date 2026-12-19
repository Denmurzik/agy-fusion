use crate::util::{normalize_win_path, truncate_head};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

const MAX_ITEMS: usize = 20;
const SOFT_MAX_WHOLE_LINES: usize = 200;
const DEFAULT_MAX_CHARS: usize = 9_000;
const HARD_MAX_CHARS: usize = 48_000;

pub fn schema() -> Value {
    json!({
        "name": "batch_read",
        "description": "Read up to 20 targeted file slices in a single tool call (saves turns and latency). Automatically caps unsliced files >200 lines to lines 1-200 to protect context.",
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        },
        "inputSchema": {
            "type": "object",
            "properties": {
                "reads": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 20,
                    "description": "List of file slices to read.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string", "description": "Absolute file path (Windows or /c/... MSYS)." },
                            "start_line": { "type": "integer", "description": "Optional 1-based inclusive start line." },
                            "end_line": { "type": "integer", "description": "Optional 1-based inclusive end line." }
                        },
                        "required": ["path"]
                    }
                },
                "max_chars": { "type": "integer", "description": "Max total characters returned (default 9000, max 48000)." }
            },
            "required": ["reads"]
        }
    })
}

fn read_single(raw_path: &str, start_line: Option<usize>, end_line: Option<usize>) -> String {
    let path = PathBuf::from(normalize_win_path(raw_path));
    if !path.exists() {
        return format!("=== {} ===\n[ERROR: file does not exist]", path.display());
    }
    if path.is_dir() {
        return format!("=== {} ===\n[ERROR: path is a directory; use mcp_agy-core_glob]", path.display());
    }

    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) => return format!("=== {} ===\n[ERROR: failed to read: {e}]", path.display()),
    };

    // Quick binary check (NUL byte in first 4KB)
    let sample_len = bytes.len().min(4096);
    if bytes[..sample_len].contains(&0) {
        return format!("=== {} ===\n[ERROR: binary file ({} bytes); skipped]", path.display(), bytes.len());
    }

    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    if total == 0 {
        return format!("=== {} (0 lines) ===\n(empty file)", path.display());
    }

    let mut s = start_line.unwrap_or(1);
    let mut capped_note = "";
    let mut e = match (start_line, end_line) {
        (_, Some(end)) => end,
        (Some(start), None) => {
            if total.saturating_sub(start) + 1 > SOFT_MAX_WHOLE_LINES {
                capped_note = " [soft-capped to 200 lines; pass end_line for more]";
                start + SOFT_MAX_WHOLE_LINES - 1
            } else {
                total
            }
        }
        (None, None) => {
            if total > SOFT_MAX_WHOLE_LINES {
                capped_note = " [soft-capped to 1-200; use outline/grep + start_line/end_line]";
                SOFT_MAX_WHOLE_LINES
            } else {
                total
            }
        }
    };

    if s == 0 {
        s = 1;
    }
    if s > total {
        return format!(
            "=== {} (total {} lines) ===\n[ERROR: start_line={} exceeds file length]",
            path.display(),
            total,
            s
        );
    }
    if e < s {
        return format!(
            "=== {} ===\n[ERROR: invalid line range start_line={} > end_line={}]",
            path.display(),
            s,
            e
        );
    }
    if e > total {
        e = total;
    }

    let mut out = String::new();
    out.push_str(&format!(
        "=== {} (lines {}-{} of {}){} ===\n",
        path.display(),
        s,
        e,
        total,
        capped_note
    ));
    for (offset, line) in lines[s - 1..e].iter().enumerate() {
        let lno = s + offset;
        let trimmed = line.strip_suffix('\r').unwrap_or(line);
        out.push_str(&format!("{lno}: {trimmed}\n"));
    }
    out.trim_end_matches('\n').to_string()
}

pub fn execute(args: &Value) -> Result<String, String> {
    let reads = args
        .get("reads")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "Missing or empty required array: reads".to_string())?;

    if reads.len() > MAX_ITEMS {
        return Err(format!("Too many reads ({}); max is {MAX_ITEMS}", reads.len()));
    }

    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1_000, HARD_MAX_CHARS))
        .unwrap_or(DEFAULT_MAX_CHARS);

    let mut blocks = Vec::with_capacity(reads.len());
    for (i, item) in reads.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            blocks.push(format!("=== reads[{i}] ===\n[ERROR: entry must be an object]"));
            continue;
        };
        let Some(path) = obj.get("path").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) else {
            blocks.push(format!("=== reads[{i}] ===\n[ERROR: missing path]"));
            continue;
        };
        let start = obj.get("start_line").and_then(|v| v.as_u64()).map(|n| n as usize);
        let end = obj.get("end_line").and_then(|v| v.as_u64()).map(|n| n as usize);
        blocks.push(read_single(path, start, end));
    }

    let joined = blocks.join("\n\n");
    Ok(truncate_head(&joined, max_chars, "batch_read"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn test_batch_read_slices_and_soft_cap() {
        let p = env::temp_dir().join("agy_core_batch_read_test.txt");
        let content: String = (1..=250).map(|i| format!("line_{i}\n")).collect();
        fs::write(&p, content).unwrap();

        let res = execute(&json!({
            "reads": [
                { "path": p.to_string_lossy(), "start_line": 10, "end_line": 12 },
                { "path": p.to_string_lossy() }
            ]
        }))
        .unwrap();
        let _ = fs::remove_file(&p);

        assert!(res.contains("lines 10-12 of 250"));
        assert!(res.contains("10: line_10"));
        assert!(res.contains("12: line_12"));
        assert!(res.contains("soft-capped to 1-200"));
        assert!(res.contains("200: line_200"));
        assert!(!res.contains("201: line_201"));
    }
}
