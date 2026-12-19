use std::env;
use std::fs;
use std::io::Read;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
static SPILL_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn find_rg_exe() -> String {
    if let Ok(p) = env::var("AGY_RG_PATH") {
        if !p.trim().is_empty() {
            return p;
        }
    }
    let home = env::var("USERPROFILE").unwrap_or_default();
    let candidates = [
        format!("{home}\\AppData\\Local\\Microsoft\\WinGet\\Links\\rg.exe"),
        "C:\\Program Files\\ripgrep\\rg.exe".to_string(),
        "C:\\msys64\\ucrt64\\bin\\rg.exe".to_string(),
    ];
    for c in candidates {
        if Path::new(&c).is_file() {
            return c;
        }
    }
    "rg".to_string()
}

pub fn normalize_win_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if trimmed.is_empty() {
        return String::new();
    }
    // /cygdrive/c/foo -> C:\foo
    if let Some(rest) = trimmed.strip_prefix("/cygdrive/") {
        let mut chars = rest.chars();
        if let Some(drive) = chars.next() {
            if drive.is_ascii_alphabetic() {
                let tail: String = chars.collect();
                if tail.is_empty() || tail.starts_with('/') {
                    return format!("{}:{}", drive.to_ascii_uppercase(), tail.replace('/', "\\"));
                }
            }
        }
    }
    // /c/foo -> C:\foo
    if trimmed.starts_with('/') && trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        if bytes[1].is_ascii_alphabetic() && (trimmed.len() == 2 || bytes[2] == b'/') {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            let tail = if trimmed.len() > 2 {
                trimmed[2..].replace('/', "\\")
            } else {
                "\\".to_string()
            };
            return format!("{drive}:{tail}");
        }
    }
    trimmed.to_string()
}

pub fn resolve_target_path(raw: Option<&str>) -> (PathBuf, bool) {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            let norm = normalize_win_path(s);
            let p = PathBuf::from(norm);
            let abs = if p.is_absolute() {
                p
            } else {
                env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(p)
            };
            (abs, true)
        }
        None => (env::current_dir().unwrap_or_else(|_| PathBuf::from(".")), false),
    }
}

pub fn is_broad_home_or_root(dir: &Path) -> bool {
    let norm = dir
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase();
    if norm.is_empty() || (norm.len() == 2 && norm.as_bytes()[1] == b':') {
        return true;
    }
    if let Ok(home) = env::var("USERPROFILE") {
        let nh = home.replace('/', "\\").trim_end_matches('\\').to_lowercase();
        if norm == nh {
            return true;
        }
    }
    false
}

fn spill_dir() -> PathBuf {
    env::temp_dir().join("agy-core")
}

pub fn write_spill_log(prefix: &str, text: &str) -> String {
    let dir = spill_dir();
    let _ = fs::create_dir_all(&dir);
    // Opportunistic cleanup of logs older than 24h (max 40 checks)
    if let Ok(rd) = fs::read_dir(&dir) {
        let now = SystemTime::now();
        for entry in rd.flatten().take(40) {
            if let Ok(meta) = entry.metadata() {
                if let Ok(mtime) = meta.modified() {
                    if now.duration_since(mtime).unwrap_or_default() > Duration::from_secs(86400) {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
        }
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = SPILL_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let path = dir.join(format!("{prefix}-{ts}-{pid}-{seq}.log"));
    let _ = fs::write(&path, text);
    path.to_string_lossy().to_string()
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

pub fn truncate_head(text: &str, max_chars: usize, spill_prefix: &str) -> String {
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_string();
    }
    let spill = write_spill_log(spill_prefix, text);
    let byte_limit = text
        .char_indices()
        .nth(max_chars)
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    let mut cut = byte_limit;
    if let Some(nl) = text[..byte_limit].rfind('\n') {
        if nl > byte_limit / 2 {
            cut = nl;
        }
    }
    cut = floor_char_boundary(text, cut);
    format!(
        "{}\n\n[... truncated at {}/{} chars. Full output: {} — inspect with mcp_agy-core_grep or read_file(StartLine/EndLine) ...]",
        &text[..cut],
        text[..cut].chars().count(),
        char_count,
        spill
    )
}

pub fn kill_tree_windows(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill")
            .args(["-9", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub struct RunResult {
    pub exit_code: i32,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub spawn_error: Option<String>,
}

fn read_capped<R: Read>(mut reader: R, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let mut capped = false;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < max_bytes {
                    let take = (max_bytes - out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                    if take < n {
                        capped = true;
                    }
                } else {
                    capped = true;
                }
            }
            Err(_) => break,
        }
    }
    (out, capped)
}

pub fn run_streaming(
    exe: &str,
    args: &[String],
    cwd: Option<&Path>,
    envs: &[(&str, &str)],
    timeout_ms: u64,
    max_capture_bytes: usize,
) -> RunResult {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return RunResult {
                exit_code: -1,
                timed_out: false,
                stdout: String::new(),
                stderr: String::new(),
                spawn_error: Some(e.to_string()),
            };
        }
    };

    let pid = child.id();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let h_out = thread::spawn(move || {
        stdout_pipe
            .map(|r| read_capped(r, max_capture_bytes))
            .unwrap_or_else(|| (Vec::new(), false))
    });
    let h_err = thread::spawn(move || {
        stderr_pipe
            .map(|r| read_capped(r, max_capture_bytes / 2))
            .unwrap_or_else(|| (Vec::new(), false))
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut timed_out = false;
    let exit_code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(-1),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    kill_tree_windows(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    break -1;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break -1,
        }
    };

    let (out_bytes, _cap_out) = h_out.join().unwrap_or_else(|_| (Vec::new(), false));
    let (err_bytes, _cap_err) = h_err.join().unwrap_or_else(|_| (Vec::new(), false));

    RunResult {
        exit_code,
        timed_out,
        stdout: String::from_utf8_lossy(&out_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&err_bytes).into_owned(),
        spawn_error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_win_path() {
        assert_eq!(normalize_win_path("/c/D/ПАК/home"), "C:\\D\\ПАК\\home");
        assert_eq!(normalize_win_path("/cygdrive/d/work"), "D:\\work");
        assert_eq!(normalize_win_path("C:\\Users\\alice"), "C:\\Users\\alice");
    }

    #[test]
    fn test_truncate_utf8_cyrillic_safe() {
        let s = "Привет мир!\n".repeat(500);
        let out = truncate_head(&s, 200, "test_h");
        assert!(out.contains("truncated"));
    }
}
