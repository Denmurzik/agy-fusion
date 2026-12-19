use crate::util::normalize_win_path;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

pub fn schema() -> Value {
    json!({
        "name": "multi_edit",
        "description": "Atomic multi-hunk file editor. Validates every edit before writing (all-or-nothing), enforces unique match by default (replace_all=false), supports optional start_line/end_line anchors, and transparently preserves Windows CRLF/LF and UTF-8 BOM.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Absolute path to the file to edit." },
                "edits": {
                    "type": "array",
                    "minItems": 1,
                    "description": "Ordered list of replacements applied sequentially in memory before atomic write. Optional start_line/end_line anchors refer to the original file lines (auto-adjusted as earlier hunks add/remove lines).",
                    "items": {
                        "type": "object",
                        "properties": {
                            "old_text": { "type": "string", "description": "Exact text to find (LF/CRLF normalized automatically)." },
                            "new_text": { "type": "string", "description": "Replacement text." },
                            "replace_all": { "type": "boolean", "description": "If false (default), fails when old_text matches more than once." },
                            "start_line": { "type": "integer", "description": "Optional 1-based inclusive start line to scope the match." },
                            "end_line": { "type": "integer", "description": "Optional 1-based inclusive end line to scope the match." }
                        },
                        "required": ["old_text", "new_text"]
                    }
                },
                "dry_run": { "type": "boolean", "description": "Validate all edits and return summary without writing to disk." }
            },
            "required": ["path", "edits"]
        }
    })
}

struct EditHunk {
    old_text: String,
    new_text: String,
    replace_all: bool,
    start_line: Option<usize>,
    end_line: Option<usize>,
}

fn line_number_at_byte(content: &str, byte_idx: usize) -> usize {
    content[..byte_idx].bytes().filter(|&b| b == b'\n').count() + 1
}

fn line_byte_bounds(content: &str, start_line: Option<usize>, end_line: Option<usize>) -> Result<(usize, usize), String> {
    if start_line.is_none() && end_line.is_none() {
        return Ok((0, content.len()));
    }
    let mut line_starts = vec![0usize];
    for (i, b) in content.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(i + 1);
        }
    }
    let total_lines = line_starts.len();
    let s = start_line.unwrap_or(1);
    let e = end_line.unwrap_or(total_lines);
    if s == 0 || e == 0 || s > e {
        return Err(format!("Invalid line range: start_line={s}, end_line={e}"));
    }
    if s > total_lines {
        return Err(format!("start_line={s} exceeds file length ({total_lines} lines)"));
    }
    let start_byte = line_starts[s - 1];
    let end_byte = if e >= total_lines {
        content.len()
    } else {
        line_starts[e]
    };
    Ok((start_byte, end_byte))
}

fn map_orig_line(orig_to_curr: &[usize], orig_line: usize, total_curr_lines: usize) -> usize {
    if orig_to_curr.len() <= 1 {
        return orig_line.min(total_curr_lines.max(1));
    }
    let idx = orig_line.min(orig_to_curr.len() - 1);
    orig_to_curr[idx].clamp(1, total_curr_lines.max(1))
}

fn shift_orig_map(orig_to_curr: &mut [usize], match_end_curr: usize, line_delta: isize) {
    if line_delta == 0 {
        return;
    }
    for entry in orig_to_curr.iter_mut().skip(1) {
        if *entry > match_end_curr {
            *entry = (*entry as isize + line_delta).max(1) as usize;
        }
    }
}

fn apply_edits_in_memory(initial: &str, edits: &[EditHunk]) -> Result<(String, usize), String> {
    let mut buf = initial.to_string();
    let mut total_replacements = 0usize;
    let initial_lines = initial.bytes().filter(|&b| b == b'\n').count() + 1;
    let mut orig_to_curr: Vec<usize> = (0..=initial_lines).collect();

    for (idx, edit) in edits.iter().enumerate() {
        if edit.old_text.is_empty() {
            return Err(format!("edit[{idx}]: old_text cannot be empty"));
        }

        let curr_lines = buf.bytes().filter(|&b| b == b'\n').count() + 1;
        let adj_start = edit.start_line.map(|l| map_orig_line(&orig_to_curr, l, curr_lines));
        let adj_end = edit.end_line.map(|l| map_orig_line(&orig_to_curr, l, curr_lines));

        let (mut range_start, mut range_end) = line_byte_bounds(&buf, adj_start, adj_end)
            .map_err(|e| format!("edit[{idx}]: {e}"))?;
        let mut match_offsets: Vec<usize> = buf[range_start..range_end]
            .match_indices(&edit.old_text)
            .map(|(rel, _)| range_start + rel)
            .collect();

        // Fallback to raw caller-supplied lines if they already accounted for prior shifts
        if match_offsets.is_empty() && (adj_start != edit.start_line || adj_end != edit.end_line) {
            if let Ok((raw_s, raw_e)) = line_byte_bounds(&buf, edit.start_line, edit.end_line) {
                let raw_matches: Vec<usize> = buf[raw_s..raw_e]
                    .match_indices(&edit.old_text)
                    .map(|(rel, _)| raw_s + rel)
                    .collect();
                if !raw_matches.is_empty() {
                    range_start = raw_s;
                    range_end = raw_e;
                    match_offsets = raw_matches;
                }
            }
        }

        // Soft ±15-line tolerance when a caller's narrow line anchor drifted slightly,
        // ONLY if old_text matches uniquely (1 time) in the expanded neighborhood.
        if match_offsets.is_empty()
            && !edit.replace_all
            && (adj_start.is_some() || adj_end.is_some())
        {
            let exp_s = adj_start.map(|l| l.saturating_sub(15).max(1));
            let exp_e = adj_end.map(|l| (l + 15).min(curr_lines));
            if let Ok((es, ee)) = line_byte_bounds(&buf, exp_s, exp_e) {
                let near_matches: Vec<usize> = buf[es..ee]
                    .match_indices(&edit.old_text)
                    .map(|(rel, _)| es + rel)
                    .collect();
                if near_matches.len() == 1 {
                    range_start = es;
                    range_end = ee;
                    match_offsets = near_matches;
                }
            }
        }

        if match_offsets.is_empty() {
            let first_line = edit.old_text.lines().next().unwrap_or("").trim();
            let mut hint = String::new();
            if first_line.len() >= 6 {
                let near: Vec<usize> = buf
                    .lines()
                    .enumerate()
                    .filter(|(_, l)| l.contains(first_line))
                    .take(3)
                    .map(|(i, _)| i + 1)
                    .collect();
                if !near.is_empty() {
                    hint = format!(" (first line fragment found near lines: {:?})", near);
                }
            }
            return Err(format!(
                "edit[{idx}]: old_text not found in range {:?}..={:?}{hint}. No changes were written.",
                edit.start_line, edit.end_line
            ));
        }

        if match_offsets.len() > 1 && !edit.replace_all {
            let lines: Vec<usize> = match_offsets
                .iter()
                .map(|&off| line_number_at_byte(&buf, off))
                .collect();
            return Err(format!(
                "edit[{idx}]: old_text matched {} times at lines {:?}, but replace_all is false. Pass start_line/end_line, include more context in old_text, or set replace_all=true. No changes were written.",
                match_offsets.len(),
                lines
            ));
        }

        let old_newlines = edit.old_text.bytes().filter(|&b| b == b'\n').count();
        let new_newlines = edit.new_text.bytes().filter(|&b| b == b'\n').count();
        let per_match_delta = new_newlines as isize - old_newlines as isize;

        let applied_offsets: Vec<usize> = if edit.replace_all {
            match_offsets.clone()
        } else {
            vec![match_offsets[0]]
        };

        // Update orig->curr line map in reverse order so earlier shifts don't perturb match positions
        for &off in applied_offsets.iter().rev() {
            let match_start_line = line_number_at_byte(&buf, off);
            let match_end_line = match_start_line + old_newlines;
            shift_orig_map(&mut orig_to_curr, match_end_line, per_match_delta);
        }

        let slice = &buf[range_start..range_end];
        let replaced_slice = if edit.replace_all {
            total_replacements += match_offsets.len();
            slice.replace(&edit.old_text, &edit.new_text)
        } else {
            total_replacements += 1;
            slice.replacen(&edit.old_text, &edit.new_text, 1)
        };

        let mut next = String::with_capacity(buf.len() + replaced_slice.len());
        next.push_str(&buf[..range_start]);
        next.push_str(&replaced_slice);
        next.push_str(&buf[range_end..]);
        buf = next;
    }

    Ok((buf, total_replacements))
}

pub fn execute(args: &Value) -> Result<String, String> {
    let raw_path = args
        .get("path")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Missing required parameter: path".to_string())?;
    let path = PathBuf::from(normalize_win_path(raw_path));
    if !path.is_file() {
        return Err(format!("File does not exist: {}", path.display()));
    }

    let edits_arr = args
        .get("edits")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "Missing or empty required array: edits".to_string())?;

    let dry_run = args.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(false);

    let mut edits = Vec::with_capacity(edits_arr.len());
    for (i, item) in edits_arr.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| format!("edits[{i}] must be an object"))?;
        let old_raw = obj
            .get("old_text")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("edits[{i}] missing string old_text"))?;
        let new_raw = obj
            .get("new_text")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("edits[{i}] missing string new_text"))?;
        let replace_all = obj.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
        let start_line = obj.get("start_line").and_then(|v| v.as_u64()).map(|n| n as usize);
        let end_line = obj.get("end_line").and_then(|v| v.as_u64()).map(|n| n as usize);
        edits.push(EditHunk {
            old_text: old_raw.replace("\r\n", "\n"),
            new_text: new_raw.replace("\r\n", "\n"),
            replace_all,
            start_line,
            end_line,
        });
    }

    let raw_bytes = fs::read(&path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    let raw_text = String::from_utf8(raw_bytes)
        .map_err(|_| format!("File is not valid UTF-8: {}", path.display()))?;

    let has_bom = raw_text.starts_with('\u{FEFF}');
    let body = if has_bom { &raw_text[3..] } else { &raw_text };
    let crlf_count = body.matches("\r\n").count();
    let lf_total = body.matches('\n').count();
    let use_crlf = crlf_count > 0 && crlf_count * 2 >= lf_total;

    let normalized = body.replace("\r\n", "\n");
    let lines_before = normalized.lines().count();

    let (updated_lf, total_repl) = apply_edits_in_memory(&normalized, &edits)?;
    let lines_after = updated_lf.lines().count();
    let line_delta = lines_after as isize - lines_before as isize;

    if !dry_run {
        let mut final_text = String::with_capacity(updated_lf.len() + if use_crlf { lines_after } else { 0 } + 3);
        if has_bom {
            final_text.push('\u{FEFF}');
        }
        if use_crlf {
            final_text.push_str(&updated_lf.replace('\n', "\r\n"));
        } else {
            final_text.push_str(&updated_lf);
        }

        // Write via sibling temp file + replace, fallback to direct write on Windows lock quirks
        let tmp = path.with_extension(format!(
            "{}.agy_tmp_{}",
            path.extension().and_then(|s| s.to_str()).unwrap_or("tmp"),
            std::process::id()
        ));
        if fs::write(&tmp, final_text.as_bytes()).is_ok() {
            if fs::rename(&tmp, &path).is_err() {
                let _ = fs::remove_file(&tmp);
                fs::write(&path, final_text.as_bytes())
                    .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
            }
        } else {
            fs::write(&path, final_text.as_bytes())
                .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
        }
    }

    let mode = if dry_run { "DRY RUN OK" } else { "Applied" };
    let eol = if use_crlf { "CRLF" } else { "LF" };
    Ok(format!(
        "{mode}: {} hunk(s), {} replacement(s) in {} (lines: {} -> {}, delta: {:+}, EOL preserved: {})",
        edits.len(),
        total_repl,
        path.display(),
        lines_before,
        lines_after,
        line_delta,
        eol
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unique_enforcement_and_line_anchor() {
        let doc = "alpha\nbeta\nalpha\ngamma\n";
        let err = apply_edits_in_memory(
            doc,
            &[EditHunk {
                old_text: "alpha".into(),
                new_text: "ALPHA".into(),
                replace_all: false,
                start_line: None,
                end_line: None,
            }],
        )
        .unwrap_err();
        assert!(err.contains("matched 2 times"));
        assert!(err.contains("[1, 3]"));

        // Line anchor disambiguates line 3 cleanly
        let (out, n) = apply_edits_in_memory(
            doc,
            &[EditHunk {
                old_text: "alpha".into(),
                new_text: "ALPHA".into(),
                replace_all: false,
                start_line: Some(3),
                end_line: Some(3),
            }],
        )
        .unwrap();
        assert_eq!(n, 1);
        assert_eq!(out, "alpha\nbeta\nALPHA\ngamma\n");
    }

    #[test]
    fn test_atomicity_on_second_hunk_failure() {
        let doc = "line1\nline2\n";
        let res = apply_edits_in_memory(
            doc,
            &[
                EditHunk {
                    old_text: "line1".into(),
                    new_text: "ONE".into(),
                    replace_all: false,
                    start_line: None,
                    end_line: None,
                },
                EditHunk {
                    old_text: "missing".into(),
                    new_text: "X".into(),
                    replace_all: false,
                    start_line: None,
                    end_line: None,
                },
            ],
        );
        assert!(res.is_err());
    }

    #[test]
    fn test_line_anchors_survive_earlier_line_shifts() {
        let doc = "l1\nl2\nDUP\nl4\nl5\nl6\nDUP\nl8\n";
        let (out, n) = apply_edits_in_memory(
            doc,
            &[
                // Expands line 2 by +3 lines (shifts original line 7 -> line 10)
                EditHunk {
                    old_text: "l2".into(),
                    new_text: "l2a\nl2b\nl2c\nl2d".into(),
                    replace_all: false,
                    start_line: Some(2),
                    end_line: Some(2),
                },
                // Uses original line number 7 for the second DUP
                EditHunk {
                    old_text: "DUP".into(),
                    new_text: "SECOND".into(),
                    replace_all: false,
                    start_line: Some(7),
                    end_line: Some(7),
                },
                // Deletes lines 4..5 (-1 line), using original coordinates
                EditHunk {
                    old_text: "l4\nl5".into(),
                    new_text: "l45".into(),
                    replace_all: false,
                    start_line: Some(4),
                    end_line: Some(5),
                },
                // Targets original line 8 after both +3 and -1 shifts
                EditHunk {
                    old_text: "l8".into(),
                    new_text: "LAST".into(),
                    replace_all: false,
                    start_line: Some(8),
                    end_line: Some(8),
                },
            ],
        )
        .unwrap();
        assert_eq!(n, 4);
        assert_eq!(out, "l1\nl2a\nl2b\nl2c\nl2d\nDUP\nl45\nl6\nSECOND\nLAST\n");
    }

    #[test]
    fn test_soft_line_anchor_tolerance_unique_only() {
        let src = (1..=30).map(|i| format!("line_{i}")).collect::<Vec<_>>().join("\n") + "\n";
        // Target is at line 15, caller passed drifted anchor 8..10 (within ±15, unique)
        let (out, n) = apply_edits_in_memory(
            &src,
            &[EditHunk {
                old_text: "line_15".into(),
                new_text: "LINE_FIFTEEN".into(),
                replace_all: false,
                start_line: Some(8),
                end_line: Some(10),
            }],
        )
        .expect("unique match within ±15 lines should succeed");
        assert_eq!(n, 1);
        assert!(out.contains("LINE_FIFTEEN"));

        // Ambiguous: 2 identical lines within ±15 neighborhood must still fail safely
        let dup_src = "a\nb\nDUP\nc\nd\ne\nDUP\nf\n";
        let err = apply_edits_in_memory(
            dup_src,
            &[EditHunk {
                old_text: "DUP".into(),
                new_text: "ONE".into(),
                replace_all: false,
                start_line: Some(4),
                end_line: Some(5),
            }],
        )
        .expect_err("ambiguous match within ±15 lines must fail");
        assert!(err.contains("old_text not found"));
    }
}
