use crate::util::normalize_win_path;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

const DEFAULT_MAX_ITEMS: usize = 120;
const HARD_MAX_ITEMS: usize = 300;

pub fn schema() -> Value {
    json!({
        "name": "outline",
        "description": "Fast structural symbol map of a source/doc file (functions, classes, interfaces, structs, traits, impls, methods, markdown headings, config sections) with 1-based line numbers. Supports TS/JS/Angular, Rust, Python, C/C++, Go, Markdown, TOML/YAML/JSON.",
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        },
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Absolute path to the file." },
                "max_items": { "type": "integer", "description": "Max symbols to return (default 120, max 300)." }
            },
            "required": ["path"]
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    TsJs,
    Rust,
    Python,
    Cpp,
    Go,
    Markdown,
    Toml,
    Json,
    Yaml,
    Generic,
}

fn detect_lang(path: &Path) -> Lang {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => Lang::TsJs,
        "rs" => Lang::Rust,
        "py" | "pyi" => Lang::Python,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => Lang::Cpp,
        "go" => Lang::Go,
        "md" | "mdx" | "markdown" => Lang::Markdown,
        "toml" | "ini" | "cfg" => Lang::Toml,
        "json" | "jsonc" => Lang::Json,
        "yml" | "yaml" => Lang::Yaml,
        _ => Lang::Generic,
    }
}

fn leading_spaces(s: &str) -> usize {
    s.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 2 } else { 1 })
        .sum()
}

fn compact_sig(s: &str) -> String {
    let t = s.trim();
    let cut = t
        .strip_suffix('{')
        .map(str::trim_end)
        .unwrap_or(t);
    if cut.chars().count() > 110 {
        let prefix: String = cut.chars().take(107).collect();
        format!("{prefix}...")
    } else {
        cut.to_string()
    }
}

fn starts_with_word(s: &str, word: &str) -> bool {
    if let Some(rest) = s.strip_prefix(word) {
        rest.is_empty() || rest.starts_with(|c: char| !c.is_alphanumeric() && c != '_')
    } else {
        false
    }
}

fn is_control_keyword(s: &str) -> bool {
    for kw in [
        "if", "else", "for", "while", "switch", "catch", "return", "throw", "new", "delete",
        "sizeof", "typeof", "await", "yield", "case", "default", "do", "try", "finally",
    ] {
        if starts_with_word(s, kw) {
            return true;
        }
    }
    false
}

fn match_ts_js(trimmed: &str, indent: usize) -> bool {
    if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('*') || trimmed.starts_with("/*") {
        return false;
    }
    // Angular / TS decorators
    if trimmed.starts_with("@Component")
        || trimmed.starts_with("@Injectable")
        || trimmed.starts_with("@Directive")
        || trimmed.starts_with("@Pipe")
        || trimmed.starts_with("@NgModule")
        || trimmed.starts_with("@Controller")
    {
        return true;
    }
    let mut s = trimmed;
    for prefix in ["export ", "default ", "declare ", "abstract ", "async "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
        }
    }
    for kw in ["function", "class", "interface", "type", "enum", "namespace"] {
        if starts_with_word(s, kw) {
            return true;
        }
    }
    // Top-level exported or arrow functions: `const foo = (...) =>` or `const foo = async (...) =>`
    if indent <= 2 && (starts_with_word(s, "const") || starts_with_word(s, "let")) {
        if (s.contains("=>") || s.contains("= function")) && s.contains('=') {
            return true;
        }
    }
    // Test blocks
    if indent <= 2 && (trimmed.starts_with("describe(") || trimmed.starts_with("it(") || trimmed.starts_with("test(")) {
        return true;
    }
    // Class methods (indented 2..4 spaces)
    if (2..=4).contains(&indent) && !is_control_keyword(trimmed) {
        let mut m = trimmed;
        for modw in ["public ", "private ", "protected ", "readonly ", "static ", "override ", "async ", "get ", "set "] {
            if let Some(rest) = m.strip_prefix(modw) {
                m = rest.trim_start();
            }
        }
        if !is_control_keyword(m) && m.contains('(') && (m.ends_with('{') || m.contains("): ")) {
            let before_paren = m.split('(').next().unwrap_or("").trim();
            if !before_paren.is_empty()
                && before_paren.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '<' || c == '>' || c == ',' || c == ' ')
            {
                return true;
            }
        }
    }
    false
}

fn match_rust(trimmed: &str) -> bool {
    if trimmed.is_empty() || trimmed.starts_with("//") {
        return false;
    }
    if trimmed == "#[test]" || trimmed == "#[cfg(test)]" {
        return true;
    }
    let mut s = trimmed;
    if let Some(rest) = s.strip_prefix("pub") {
        let r = rest.trim_start();
        if r.starts_with('(') {
            if let Some(close) = r.find(')') {
                s = r[close + 1..].trim_start();
            }
        } else if rest.starts_with(char::is_whitespace) {
            s = r;
        }
    }
    for modw in ["default ", "unsafe ", "async ", "const ", "extern "] {
        if let Some(rest) = s.strip_prefix(modw) {
            // Keep `const NAME: ...` as well if top-level const, handled below
            if modw == "const " && !rest.trim_start().starts_with("fn ") && !rest.trim_start().starts_with("unsafe ") {
                break;
            }
            s = rest.trim_start();
        }
    }
    for kw in ["fn", "struct", "enum", "trait", "impl", "mod", "type", "macro_rules!"] {
        if kw == "macro_rules!" {
            if s.starts_with("macro_rules!") {
                return true;
            }
        } else if starts_with_word(s, kw) {
            return true;
        }
    }
    false
}

fn match_python(trimmed: &str) -> bool {
    starts_with_word(trimmed, "class")
        || starts_with_word(trimmed, "def")
        || trimmed.starts_with("async def ")
}

fn match_cpp(trimmed: &str, indent: usize) -> bool {
    if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with('*') {
        return false;
    }
    for kw in ["namespace", "class", "struct", "enum", "union", "using", "template"] {
        if starts_with_word(trimmed, kw) && !trimmed.ends_with(';') {
            return true;
        }
        if (kw == "class" || kw == "struct" || kw == "enum") && starts_with_word(trimmed, kw) && trimmed.contains('{') {
            return true;
        }
    }
    // Function/method definitions (opening `{` on same line or `)` at end at indent <= 4)
    if indent <= 4 && !is_control_keyword(trimmed) && trimmed.contains('(') && !trimmed.ends_with(';') {
        if trimmed.ends_with('{') || trimmed.ends_with(')') || trimmed.ends_with("const") || trimmed.ends_with("override") || trimmed.ends_with("noexcept") {
            let before = trimmed.split('(').next().unwrap_or("").trim();
            if !before.is_empty() && !before.contains('=') && !before.starts_with("return") {
                return true;
            }
        }
    }
    false
}

fn match_go(trimmed: &str) -> bool {
    starts_with_word(trimmed, "func") || starts_with_word(trimmed, "type")
}

fn match_markdown(trimmed: &str) -> bool {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=4).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ')
}

fn extract_outline(content: &str, lang: Lang, max_items: usize) -> (Vec<String>, usize) {
    let mut items = Vec::new();
    let mut total_matched = 0usize;
    let mut in_code_fence = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let lno = idx + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        let indent = leading_spaces(line);

        let matched = match lang {
            Lang::TsJs => match_ts_js(trimmed, indent),
            Lang::Rust => match_rust(trimmed),
            Lang::Python => match_python(trimmed),
            Lang::Cpp => match_cpp(trimmed, indent),
            Lang::Go => match_go(trimmed),
            Lang::Markdown => {
                if trimmed.starts_with("```") {
                    in_code_fence = !in_code_fence;
                    false
                } else {
                    !in_code_fence && match_markdown(trimmed)
                }
            }
            Lang::Toml => trimmed.starts_with('[') && trimmed.ends_with(']'),
            Lang::Json => indent == 2 && trimmed.starts_with('"') && trimmed.contains("\":"),
            Lang::Yaml => indent == 0 && !trimmed.is_empty() && !trimmed.starts_with('#') && trimmed.contains(':'),
            Lang::Generic => match_ts_js(trimmed, indent) || match_python(trimmed) || match_rust(trimmed),
        };

        if matched {
            total_matched += 1;
            if items.len() < max_items {
                let pad = if matches!(lang, Lang::Python | Lang::TsJs | Lang::Rust | Lang::Cpp) && indent >= 2 {
                    "  "
                } else {
                    ""
                };
                items.push(format!("L{lno}: {pad}{}", compact_sig(trimmed)));
            }
        }
    }

    (items, total_matched)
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

    let max_items = args
        .get("max_items")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(10, HARD_MAX_ITEMS))
        .unwrap_or(DEFAULT_MAX_ITEMS);

    let bytes = fs::read(&path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let total_lines = text.lines().count();
    let lang = detect_lang(&path);

    let (items, total_matched) = extract_outline(&text, lang, max_items);
    if items.is_empty() {
        return Ok(format!(
            "{} ({} lines): no structural symbols detected.",
            path.display(),
            total_lines
        ));
    }

    let mut out = format!(
        "{} ({} lines, {} symbols):\n{}",
        path.display(),
        total_lines,
        total_matched,
        items.join("\n")
    );
    if total_matched > items.len() {
        out.push_str(&format!(
            "\n[... showing {} of {} symbols (max_items={max_items})]",
            items.len(),
            total_matched
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_outline_rust_and_ts() {
        let rs = "pub struct Foo {}\nimpl Foo {\n    pub async fn run(&self) {\n    }\n}\n";
        let (items, n) = extract_outline(rs, Lang::Rust, 50);
        assert_eq!(n, 3);
        assert!(items[0].starts_with("L1: pub struct Foo"));
        assert!(items[2].contains("pub async fn run"));

        let ts = "@Component({ selector: 'app' })\nexport class ArenaComp {\n  async placeOrder(id: string) {\n    if (id) {}\n  }\n}\n";
        let (ts_items, ts_n) = extract_outline(ts, Lang::TsJs, 50);
        assert_eq!(ts_n, 3);
        assert!(ts_items[0].contains("@Component"));
        assert!(ts_items[1].contains("export class ArenaComp"));
        assert!(ts_items[2].contains("placeOrder"));
    }

    #[test]
    fn test_outline_markdown_skips_code_fences() {
        let md = "# Top\n```bash\n# comment\n```\n## Real Section\n";
        let (items, n) = extract_outline(md, Lang::Markdown, 50);
        assert_eq!(n, 2);
        assert_eq!(items[0], "L1: # Top");
        assert_eq!(items[1], "L5: ## Real Section");
    }
}
