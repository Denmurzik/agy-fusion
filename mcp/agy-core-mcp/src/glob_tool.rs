use crate::util::{
    find_rg_exe, is_broad_home_or_root, resolve_target_path, run_streaming, truncate_head,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

const DEFAULT_LIMIT: usize = 60;
const MAX_LIMIT: usize = 200;
const DEFAULT_MAX_CHARS: usize = 6_000;
const HARD_MAX_CHARS: usize = 20_000;

pub fn schema() -> Value {
    json!({
        "name": "glob",
        "description": "Fast gitignore-aware file finder (rg --files) with optional compact directory tree view (tree=true). Caps results to keep context small.",
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        },
        "inputSchema": {
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Optional glob pattern (e.g. '*.rs', 'src/**/*.ts')." },
                "path": { "type": "string", "description": "Base directory to list (defaults to current directory)." },
                "max_depth": { "type": "integer", "description": "Maximum directory depth." },
                "include_hidden": { "type": "boolean", "description": "Include hidden files/dirs (still ignores .git)." },
                "tree": { "type": "boolean", "description": "Render results as a compact indented directory tree instead of flat paths." },
                "limit": { "type": "integer", "description": "Max entries to return (default 60, max 200)." },
                "max_chars": { "type": "integer", "description": "Max output characters (default 6000, max 20000)." }
            }
        }
    })
}

#[derive(Default)]
struct TreeNode {
    children: BTreeMap<String, TreeNode>,
    is_file: bool,
}

impl TreeNode {
    fn insert(&mut self, parts: &[&str]) {
        if let Some((first, rest)) = parts.split_first() {
            let child = self.children.entry((*first).to_string()).or_default();
            if rest.is_empty() {
                child.is_file = true;
            } else {
                child.insert(rest);
            }
        }
    }

    fn render(&self, prefix: &str, lines: &mut Vec<String>, limit: usize) {
        let len = self.children.len();
        for (idx, (name, node)) in self.children.iter().enumerate() {
            if lines.len() >= limit {
                return;
            }
            let is_last = idx + 1 == len;
            let branch = if is_last { "└── " } else { "├── " };
            let suffix = if node.is_file && node.children.is_empty() {
                ""
            } else {
                "/"
            };
            lines.push(format!("{prefix}{branch}{name}{suffix}"));
            if !node.children.is_empty() {
                let next_prefix = format!("{prefix}{}", if is_last { "    " } else { "│   " });
                node.render(&next_prefix, lines, limit);
            }
        }
    }
}

fn render_tree(base: &Path, files: &[String], limit: usize) -> (String, usize) {
    let mut root = TreeNode::default();
    let base_str = base.to_string_lossy().replace('/', "\\");
    let base_trimmed = base_str.trim_end_matches('\\');

    for f in files {
        let norm = f.replace('/', "\\");
        let rel = norm
            .strip_prefix(base_trimmed)
            .map(|s| s.trim_start_matches('\\'))
            .unwrap_or(&norm);
        let parts: Vec<&str> = rel.split('\\').filter(|p| !p.is_empty()).collect();
        if !parts.is_empty() {
            root.insert(&parts);
        }
    }

    let mut lines = Vec::new();
    lines.push(format!("{}/ ({} files)", base.display(), files.len()));
    root.render("", &mut lines, limit + 1);
    let rendered = lines.len().saturating_sub(1);
    (lines.join("\n"), rendered)
}

pub fn execute(args: &Value) -> Result<String, String> {
    let (target, _explicit) = resolve_target_path(args.get("path").and_then(|v| v.as_str()));
    if !target.exists() {
        return Err(format!("Path does not exist: {}", target.display()));
    }

    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, MAX_LIMIT))
        .unwrap_or(DEFAULT_LIMIT);
    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(500, HARD_MAX_CHARS))
        .unwrap_or(DEFAULT_MAX_CHARS);
    let tree_mode = args.get("tree").and_then(|v| v.as_bool()).unwrap_or(false);
    let include_hidden = args.get("include_hidden").and_then(|v| v.as_bool()).unwrap_or(false);
    let pattern = args.get("pattern").and_then(|v| v.as_str()).filter(|s| !s.is_empty());

    let mut max_depth = args.get("max_depth").and_then(|v| v.as_u64());
    let mut depth_note = "";
    if max_depth.is_none() && target.is_dir() && is_broad_home_or_root(&target) {
        max_depth = Some(3);
        depth_note = "[note: broad root/home path auto-capped to max_depth=3; pass a project subdirectory or explicit max_depth]\n";
    }

    let mut rg_args = vec![
        "--files".to_string(),
        "--color=never".to_string(),
        "--sort=path".to_string(),
        "-g".to_string(),
        "!.git/**".to_string(),
    ];
    if include_hidden {
        rg_args.push("--hidden".to_string());
    }
    if let Some(d) = max_depth {
        rg_args.push("--max-depth".to_string());
        rg_args.push(d.clamp(1, 32).to_string());
    }
    if let Some(pat) = pattern {
        rg_args.push("-g".to_string());
        rg_args.push(pat.to_string());
    }
    rg_args.push(target.to_string_lossy().into_owned());

    let res = run_streaming(&find_rg_exe(), &rg_args, None, &[], 20_000, 4 * 1024 * 1024);
    if let Some(err) = res.spawn_error {
        return Err(format!("Failed to execute rg --files: {err}"));
    }
    if res.timed_out {
        return Err("glob timed out after 20s; narrow path or set max_depth.".to_string());
    }

    let files: Vec<String> = res
        .stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToString::to_string)
        .collect();

    if files.is_empty() {
        if res.exit_code > 1 && !res.stderr.trim().is_empty() {
            return Err(format!("rg --files error: {}", res.stderr.trim()));
        }
        return Ok(format!("{depth_note}No matching files found."));
    }

    let total = files.len();
    let out = if tree_mode {
        let (tree_txt, shown) = render_tree(&target, &files, limit);
        if total > shown {
            format!("{depth_note}{tree_txt}\n\n[... tree capped at {limit} entries out of {total} files]")
        } else {
            format!("{depth_note}{tree_txt}")
        }
    } else {
        let shown = total.min(limit);
        let mut s = String::new();
        if !depth_note.is_empty() {
            s.push_str(depth_note);
        }
        s.push_str(&files[..shown].join("\n"));
        if total > shown {
            s.push_str(&format!(
                "\n\n[... showing {shown} of {total} files (limit={limit}). Narrow pattern/path or raise limit up to {MAX_LIMIT}.]"
            ));
        }
        s
    };

    Ok(truncate_head(&out, max_chars, "glob"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_tree() {
        let files = vec![
            "C:\\proj\\src\\main.rs".to_string(),
            "C:\\proj\\src\\util.rs".to_string(),
            "C:\\proj\\Cargo.toml".to_string(),
        ];
        let (txt, _) = render_tree(Path::new("C:\\proj"), &files, 20);
        assert!(txt.contains("Cargo.toml"));
        assert!(txt.contains("src/"));
        assert!(txt.contains("main.rs"));
    }
}
