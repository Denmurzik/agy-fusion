use crate::util::{run_streaming, truncate_head};
use serde_json::{json, Value};

const DEFAULT_MAX_CHARS: usize = 12_000;
const HARD_MAX_CHARS: usize = 40_000;
const DEFAULT_TIMEOUT_SEC: u64 = 20;
const MAX_TIMEOUT_SEC: u64 = 60;

pub fn schema() -> Value {
    json!({
        "name": "fetch_url",
        "description": "Fetch an HTTP/HTTPS URL via native Windows curl (respects system proxy/VPN/TLS), convert HTML to compact Markdown by default, and cap output with spill log.",
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": true
        },
        "inputSchema": {
            "type": "object",
            "properties": {
                "url": { "type": "string", "description": "HTTP or HTTPS URL to fetch." },
                "raw": { "type": "boolean", "description": "If true, skip HTML->Markdown conversion and return raw response body." },
                "max_chars": { "type": "integer", "description": "Max output characters (default 12000, max 40000)." },
                "timeout_sec": { "type": "integer", "description": "Request timeout in seconds (default 20, max 60)." },
                "headers": {
                    "type": "object",
                    "description": "Optional HTTP request headers map (e.g. {'Accept': 'application/json'})."
                }
            },
            "required": ["url"]
        }
    })
}

fn split_curl_headers_and_body(raw: &str) -> (String, String, &str) {
    // With `curl -L -D -`, redirected responses prepend multiple HTTP header blocks separated by \r\n\r\n or \n\n.
    let mut rest = raw;
    let mut last_status = String::new();
    let mut last_ct = String::new();

    loop {
        if !(rest.starts_with("HTTP/") || rest.starts_with("http/")) {
            break;
        }
        let sep_pos = rest
            .find("\r\n\r\n")
            .map(|p| (p, 4))
            .or_else(|| rest.find("\n\n").map(|p| (p, 2)));
        let Some((pos, sep_len)) = sep_pos else {
            break;
        };
        let header_block = &rest[..pos];
        let mut lines = header_block.lines();
        if let Some(first) = lines.next() {
            last_status = first.trim().to_string();
        }
        last_ct.clear();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                if k.trim().eq_ignore_ascii_case("content-type") {
                    last_ct = v.trim().to_string();
                }
            }
        }
        rest = &rest[pos + sep_len..];
    }

    (last_status, last_ct, rest)
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(rel_semi) = s[i..].find(';') {
                if rel_semi <= 12 {
                    let ent = &s[i + 1..i + rel_semi];
                    let decoded: Option<char> = match ent {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" | "#39" => Some('\''),
                        "nbsp" => Some(' '),
                        "mdash" => Some('—'),
                        "ndash" => Some('–'),
                        "hellip" => Some('…'),
                        "copy" => Some('©'),
                        _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                            u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                        }
                        _ if ent.starts_with('#') => {
                            ent[1..].parse::<u32>().ok().and_then(char::from_u32)
                        }
                        _ => None,
                    };
                    if let Some(ch) = decoded {
                        out.push(ch);
                        i += rel_semi + 1;
                        continue;
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn extract_href(tag_body: &str) -> Option<String> {
    let lower = tag_body.to_lowercase();
    let pos = lower.find("href=")?;
    let after = tag_body[pos + 5..].trim_start();
    if let Some(rest) = after.strip_prefix('"') {
        let end = rest.find('"')?;
        Some(rest[..end].to_string())
    } else if let Some(rest) = after.strip_prefix('\'') {
        let end = rest.find('\'')?;
        Some(rest[..end].to_string())
    } else {
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        Some(after[..end].to_string())
    }
}

pub fn html_to_markdown(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let bytes = html.as_bytes();
    let mut i = 0usize;
    let mut skip_tag: Option<&'static str> = None;
    let mut in_pre = false;
    let mut pending_href: Option<String> = None;
    let mut link_text = String::new();

    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Skip HTML comments
            if html[i..].starts_with("<!--") {
                if let Some(end) = html[i + 4..].find("-->") {
                    i += 4 + end + 3;
                    continue;
                }
            }
            if let Some(rel_gt) = html[i..].find('>') {
                let raw_tag = &html[i + 1..i + rel_gt];
                i += rel_gt + 1;

                let trimmed = raw_tag.trim();
                let is_close = trimmed.starts_with('/');
                let body = if is_close { trimmed[1..].trim() } else { trimmed };
                let name = body
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_lowercase();

                if let Some(skip) = skip_tag {
                    if is_close && name == skip {
                        skip_tag = None;
                    }
                    continue;
                }

                if !is_close {
                    match name.as_str() {
                        "script" => { skip_tag = Some("script"); continue; }
                        "style" => { skip_tag = Some("style"); continue; }
                        "noscript" => { skip_tag = Some("noscript"); continue; }
                        "svg" => { skip_tag = Some("svg"); continue; }
                        "template" => { skip_tag = Some("template"); continue; }
                        "h1" => out.push_str("\n\n# "),
                        "h2" => out.push_str("\n\n## "),
                        "h3" => out.push_str("\n\n### "),
                        "h4" | "h5" | "h6" => out.push_str("\n\n#### "),
                        "p" | "div" | "section" | "article" | "header" | "footer" | "tr" | "blockquote" => {
                            out.push('\n');
                        }
                        "br" => out.push('\n'),
                        "hr" => out.push_str("\n---\n"),
                        "li" => out.push_str("\n- "),
                        "pre" => {
                            in_pre = true;
                            out.push_str("\n```\n");
                        }
                        "code" if !in_pre => out.push('`'),
                        "td" | "th" => out.push_str(" | "),
                        "a" => {
                            if let Some(href) = extract_href(body) {
                                if href.starts_with("http://") || href.starts_with("https://") || href.starts_with('/') {
                                    pending_href = Some(href);
                                    link_text.clear();
                                }
                            }
                        }
                        _ => {}
                    }
                } else {
                    match name.as_str() {
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" => out.push('\n'),
                        "pre" => {
                            in_pre = false;
                            out.push_str("\n```\n");
                        }
                        "code" if !in_pre => out.push('`'),
                        "a" => {
                            if let Some(href) = pending_href.take() {
                                let lt = decode_entities(link_text.trim());
                                if !lt.is_empty() && lt != href {
                                    out.push_str(&format!("[{lt}]({href})"));
                                } else if !lt.is_empty() {
                                    out.push_str(&lt);
                                }
                                link_text.clear();
                            }
                        }
                        _ => {}
                    }
                }
                continue;
            }
        }

        if skip_tag.is_some() {
            let ch = html[i..].chars().next().unwrap();
            i += ch.len_utf8();
            continue;
        }

        // Collect text until next '<'
        let next_lt = html[i..].find('<').map(|p| i + p).unwrap_or(html.len());
        let chunk = &html[i..next_lt];
        i = next_lt;

        if pending_href.is_some() {
            link_text.push_str(chunk);
        } else if in_pre {
            out.push_str(&decode_entities(chunk));
        } else {
            // Collapse whitespace runs to single spaces
            let decoded = decode_entities(chunk);
            let mut prev_ws = out.ends_with(char::is_whitespace);
            for ch in decoded.chars() {
                if ch.is_whitespace() {
                    if !prev_ws {
                        out.push(' ');
                        prev_ws = true;
                    }
                } else {
                    out.push(ch);
                    prev_ws = false;
                }
            }
        }
    }

    // Collapse >=3 consecutive newlines into 2 and trim trailing spaces per line
    let mut cleaned = Vec::new();
    let mut blank_run = 0usize;
    for line in out.lines() {
        let t = line.trim_end();
        if t.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !cleaned.is_empty() {
                cleaned.push(String::new());
            }
        } else {
            blank_run = 0;
            cleaned.push(t.to_string());
        }
    }
    cleaned.join("\n").trim().to_string()
}

pub fn execute(args: &Value) -> Result<String, String> {
    let url = args
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing required parameter: url".to_string())?;

    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("URL must start with http:// or https://".to_string());
    }

    let raw_mode = args.get("raw").and_then(|v| v.as_bool()).unwrap_or(false);
    let max_chars = args
        .get("max_chars")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(500, HARD_MAX_CHARS))
        .unwrap_or(DEFAULT_MAX_CHARS);
    let timeout_sec = args
        .get("timeout_sec")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(2, MAX_TIMEOUT_SEC))
        .unwrap_or(DEFAULT_TIMEOUT_SEC);

    let mut curl_args = vec![
        "-sSL".to_string(),
        "--compressed".to_string(),
        "--max-time".to_string(),
        timeout_sec.to_string(),
        "-D".to_string(),
        "-".to_string(),
        "-A".to_string(),
        "agy-core-mcp/1.0".to_string(),
    ];

    if let Some(hdrs) = args.get("headers").and_then(|v| v.as_object()) {
        for (k, v) in hdrs {
            if let Some(vs) = v.as_str() {
                curl_args.push("-H".to_string());
                curl_args.push(format!("{k}: {vs}"));
            }
        }
    }
    curl_args.push("--".to_string());
    curl_args.push(url.to_string());

    let curl_exe = if std::path::Path::new("C:\\Windows\\System32\\curl.exe").is_file() {
        "C:\\Windows\\System32\\curl.exe"
    } else {
        "curl"
    };

    let mut res = run_streaming(curl_exe, &curl_args, None, &[], (timeout_sec + 5) * 1000, 4 * 1024 * 1024);
    if res.spawn_error.is_none() && !res.timed_out && res.exit_code == 35 {
        let mut retry_args = vec!["--http1.1".to_string(), "--tlsv1.2".to_string()];
        retry_args.extend(curl_args.iter().cloned());
        res = run_streaming(curl_exe, &retry_args, None, &[], (timeout_sec + 5) * 1000, 4 * 1024 * 1024);
    }
    if let Some(err) = res.spawn_error {
        return Err(format!("Failed to execute curl: {err}"));
    }
    if res.timed_out {
        return Err(format!("fetch_url timed out after {timeout_sec}s: {url}"));
    }
    if res.exit_code != 0 && res.stdout.is_empty() {
        return Err(format!("curl failed (exit {}): {}", res.exit_code, res.stderr.trim()));
    }

    let (status, content_type, body) = split_curl_headers_and_body(&res.stdout);
    let is_html = content_type.to_lowercase().contains("text/html")
        || (!raw_mode && body.trim_start().starts_with("<!DOCTYPE html"));

    let rendered = if is_html && !raw_mode {
        html_to_markdown(body)
    } else {
        body.to_string()
    };

    let header = format!(
        "URL: {url}\nStatus: {} | Content-Type: {} | Chars: {}\n---\n",
        if status.is_empty() { "unknown" } else { &status },
        if content_type.is_empty() { "unknown" } else { &content_type },
        rendered.chars().count()
    );
    let truncated = truncate_head(&rendered, max_chars, "fetch");
    Ok(format!("{header}{truncated}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_html_to_markdown() {
        let html = r#"<html><head><style>body{color:red}</style><script>alert(1)</script></head>
            <body><h1>Title &amp; Co</h1><p>Read <a href="https://example.com">docs</a>.</p>
            <ul><li>One</li><li>Two</li></ul><pre>fn main() {}</pre></body></html>"#;
        let md = html_to_markdown(html);
        assert!(md.contains("# Title & Co"));
        assert!(md.contains("[docs](https://example.com)"));
        assert!(md.contains("- One"));
        assert!(md.contains("fn main() {}"));
        assert!(!md.contains("alert(1)"));
        assert!(!md.contains("color:red"));
    }
}
