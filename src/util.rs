// Small shared helpers: paths, JSON files, process checks, text formatting.
use serde_json::Value;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\"))
}
pub fn claude_dir() -> PathBuf { home().join(".claude") }
pub fn sessions_dir() -> PathBuf { claude_dir().join("sessions") }
pub fn projects_dir() -> PathBuf { claude_dir().join("projects") }
pub fn status_dir() -> PathBuf { claude_dir().join("dashboard").join("status") }
/// Where this app keeps its own state (separate from the Node dashboard's files).
pub fn data_dir() -> PathBuf {
    let d = test_copy().unwrap_or_else(|| claude_dir().join("dashboard").join("native"));
    let _ = fs::create_dir_all(&d);
    d
}
/// `CATZ_TEST_COPY=<folder>`: this is a second copy to try starting, crashing and quitting on, beside the running app. It has its own data
/// folder and single-instance names, is `PASSIVE`, serves no phone and keeps its window off the screen.
pub fn test_copy() -> Option<PathBuf> { std::env::var_os("CATZ_TEST_COPY").filter(|v| !v.is_empty()).map(PathBuf::from) }
/// The Node dashboard's folder, used once to import projects / chat names.

/// Full path of the claude executable (GUI apps can have a thinner PATH than a terminal).
pub fn claude_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = std::env::var_os("CLAUDE_BIN") { return PathBuf::from(p); }
        let local = home().join(".local").join("bin").join("claude.exe");
        if local.exists() { return local; }
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                for name in ["claude.exe", "claude.cmd"] {
                    let f = dir.join(name);
                    if f.exists() { return f; }
                }
            }
        }
        PathBuf::from("claude")
    })
}

pub fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

pub fn mtime_ms(md: &fs::Metadata) -> f64 {
    md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

pub fn read_json(p: &Path) -> Option<Value> {
    let s = fs::read_to_string(p).ok()?;
    serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()
}

pub fn write_json(p: &Path, v: &Value) {
    // Write to a temp file then rename, so a crash never leaves half a file.
    if let Ok(s) = serde_json::to_string_pretty(v) { let _ = write_atomic(p, s.as_bytes()); }
}

/// Tries of `load_saved` for a caller that has nothing to fall back on: about 150 ms in all.
pub const LOAD_TRIES: u32 = 4;
/// One of the app's own saved files (a JSON object). `Ok(None)` = there is none. `Err` = it is there but gave nothing (locked by another
/// program, or damaged and not movable): never take that for an empty file, the next save would wipe it. A damaged one is moved aside
/// (`<name>.bad-<ms>.json`) and then counts as none; a `passive` copy moves nothing.
pub fn load_saved(p: &Path, tries: u32, passive: bool) -> Result<Option<Value>, String> {
    load_saved_as(p, tries, passive, |b| serde_json::from_slice(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b)).ok().filter(Value::is_object))
}
/// `load_saved` for a file of any format: `parse` gives None for a damaged one.
pub fn load_saved_as<T>(p: &Path, tries: u32, passive: bool, parse: impl FnOnce(&[u8]) -> Option<T>) -> Result<Option<T>, String> {
    let mut left = tries.max(1);
    let bytes = loop { // bytes, not text: bad UTF-8 is damage, not a file that can't be read now
        match fs::read(p) {
            Ok(b) => break b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => { left -= 1; if left == 0 { return Err(format!("{} can't be read: {e}", p.display())); } }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    if let Some(v) = parse(&bytes) { return Ok(Some(v)); }
    if passive { return Err(format!("{} is damaged", p.display())); }
    let bad = p.with_extension(format!("bad-{}.{}", now_ms() as u64, p.extension().unwrap_or_default().to_string_lossy()));
    fs::rename(p, &bad).map_err(|e| format!("{} is damaged and can't be moved aside: {e}", p.display()))?;
    eprintln!("{} is damaged, kept as {}", p.display(), bad.display());
    Ok(None)
}

/// Files whose content is kept in memory but couldn't be read yet: `write_atomic` refuses them, since memory doesn't hold what they do.
static UNREAD: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);
pub fn is_unread(p: &Path) -> bool { UNREAD.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|x| x == p) }
pub fn set_unread(p: &Path, on: bool) {
    let mut g = UNREAD.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|x| x != p);
    if on { g.push(p.to_path_buf()); }
}
/// `load_saved` for a file that is kept in memory from the start on: one that can't be read is marked (`set_unread`) and reads as empty.
pub fn load_or_mark(p: &Path, passive: bool) -> Value {
    match load_saved(p, LOAD_TRIES, passive) {
        Ok(v) => v.unwrap_or_else(|| serde_json::json!({})),
        Err(e) => { eprintln!("{e}"); set_unread(p, true); serde_json::json!({}) }
    }
}
/// `load_saved_as` for a JSON object that `parse` turns into its own type (None = damaged).
pub fn load_saved_json<T>(p: &Path, tries: u32, passive: bool, parse: impl Fn(Value) -> Option<T>) -> Result<Option<T>, String> {
    load_saved_as(p, tries, passive, |b| serde_json::from_slice(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b)).ok().filter(Value::is_object).and_then(&parse))
}
/// `load_or_mark` for such a file: one that can't be read is marked and gives the default.
pub fn load_or_mark_json<T: Default>(p: &Path, passive: bool, parse: impl Fn(Value) -> Option<T>) -> T {
    load_saved_json(p, LOAD_TRIES, passive, parse).unwrap_or_else(|e| { eprintln!("{e}"); set_unread(p, true); None }).unwrap_or_default()
}
/// On a worker thread, after a failed read: wait until the file can be read. None = it is gone, or damaged and moved aside.
pub fn load_when_readable<T>(p: &Path, passive: bool, parse: impl Fn(Value) -> Option<T>) -> Option<T> {
    let mut wait = 1;
    loop {
        std::thread::sleep(std::time::Duration::from_secs(wait));
        wait = (wait * 2).min(30);
        if let Ok(v) = load_saved_json(p, 1, passive, &parse) { return v; }
    }
}
/// For tests: another program has the file open. It can't be read, but a rename over it works (4 = FILE_SHARE_DELETE).
#[cfg(test)]
pub fn hold_locked(p: &Path) -> fs::File { use std::os::windows::fs::OpenOptionsExt; fs::OpenOptions::new().read(true).share_mode(4).open(p).unwrap() }

/// A temp name next to `p` that no other process or thread writing `p` at the same time uses.
pub fn tmp_for(p: &Path) -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    p.with_file_name(format!("{name}.tmp{}-{n}", std::process::id()))
}

/// Write via a unique temp file + rename, so readers never see half a file and two writers never share a temp file.
/// Flushed to the disk before the rename: without it a power cut can leave the new name on a file full of NUL bytes.
/// A file that couldn't be read yet (`set_unread`) is refused.
pub fn write_atomic(p: &Path, data: &[u8]) -> std::io::Result<()> {
    if is_unread(p) { return Err(std::io::Error::other("what the file holds isn't read yet")); }
    let tmp = tmp_for(p);
    let written = fs::File::create(&tmp).and_then(|mut f| { f.write_all(data)?; f.sync_all() }); // the handle is closed before the rename
    if let Err(e) = written.and_then(|_| fs::rename(&tmp, p)) { let _ = fs::remove_file(&tmp); return Err(e); }
    Ok(())
}

/// Add `v` as one line to the log `p` and take out lines whose `at` (ms) is more than `keep_ms` before `v`'s. For logs that get a line now and then.
pub fn log_line(p: &Path, v: &Value, keep_ms: f64) -> std::io::Result<()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let from = v["at"].as_f64().unwrap_or(0.0) - keep_ms;
    let old = |l: &str| serde_json::from_str::<Value>(l).ok().and_then(|x| x["at"].as_f64()).is_some_and(|at| at < from);
    let text = match fs::read(p) { Ok(b) => String::from_utf8_lossy(&b).into_owned(), Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(), Err(e) => return Err(e) };
    // (The oldest line comes first.)
    if text.lines().next().is_some_and(old) {
        let kept: String = text.lines().filter(|l| !old(l)).map(|l| format!("{l}\n")).collect();
        return write_atomic(p, format!("{kept}{v}\n").as_bytes());
    }
    let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    fs::OpenOptions::new().append(true).create(true).open(p)?.write_all(format!("{gap}{v}\n").as_bytes())
}

/// Parse ISO-8601 timestamps like "2026-11-18T14:04:22.856Z" into epoch ms.
pub fn parse_iso(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.len() < 19 { return None; }
    let num = |a: usize, n: usize| -> Option<i64> { std::str::from_utf8(&b[a..a + n]).ok()?.parse().ok() };
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 2)?, num(8, 2)?, num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let mut frac = 0.0;
    let mut i = 19;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let st = i;
        while i < b.len() && b[i].is_ascii_digit() { i += 1; }
        if let Ok(f) = format!("0.{}", &s[st..i]).parse::<f64>() { frac = f; }
    }
    let mut off_min = 0i64;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') && b.len() >= i + 6 {
        let sign = if b[i] == b'-' { -1 } else { 1 };
        off_min = sign * (num(i + 1, 2)? * 60 + num(i + 4, 2)?);
    }
    // Days from civil (Howard Hinnant's algorithm).
    let (yy, mm) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = if yy >= 0 { yy } else { yy - 399 } / 400;
    let yoe = yy - era * 400;
    let doy = (153 * mm + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + h * 3600 + mi * 60 + se - off_min * 60;
    Some(secs as f64 * 1000.0 + frac * 1000.0)
}

/// Read the last `bytes` of a JSONL file and parse each complete line.
pub fn read_tail(file: &Path, bytes: u64) -> Vec<Value> {
    let Ok(mut f) = fs::File::open(file) else { return vec![] };
    let Ok(size) = f.metadata().map(|m| m.len()) else { return vec![] };
    let start = size.saturating_sub(bytes);
    if f.seek(SeekFrom::Start(start)).is_err() { return vec![]; }
    let mut buf = Vec::with_capacity((size - start) as usize);
    if f.read_to_end(&mut buf).is_err() { return vec![]; }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split('\n');
    if start > 0 { lines.next(); } // first line is probably partial
    lines.filter_map(|l| if l.trim().is_empty() { None } else { serde_json::from_str(l).ok() }).collect()
}

/// Read the first `bytes` of a JSONL file and parse each complete line.
pub fn read_head(file: &Path, bytes: u64) -> Vec<Value> {
    let Ok(f) = fs::File::open(file) else { return vec![] };
    let mut buf = Vec::new();
    if f.take(bytes).read_to_end(&mut buf).is_err() { return vec![]; }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.split('\n').collect();
    lines.pop(); // last piece is probably partial or empty
    lines.into_iter().filter_map(|l| if l.trim().is_empty() { None } else { serde_json::from_str(l).ok() }).collect()
}

/// Read newly appended bytes of a file from `offset`; returns complete lines and the new offset.
pub fn read_from(file: &Path, offset: u64, size: u64) -> Option<(String, u64)> {
    let mut f = fs::File::open(file).ok()?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = Vec::with_capacity((size - offset) as usize);
    f.take(size - offset).read_to_end(&mut buf).ok()?;
    let last_nl = buf.iter().rposition(|&c| c == b'\n')?;
    buf.truncate(last_nl);
    // Valid UTF-8 (the usual case) becomes the String in place: no second copy of a big read.
    let text = String::from_utf8(buf).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Some((text, offset + last_nl as u64 + 1))
}

/// `read_from` in pieces of at most 16 MB of whole lines (a scan over GBs of transcripts never holds a whole file);
/// `f` gets each piece and returns false to stop. Returns the offset after the last line handed over (None = nothing read).
pub fn read_lines_from(file: &Path, offset: u64, size: u64, mut f: impl FnMut(&str) -> bool) -> Option<u64> {
    const CHUNK: u64 = 16 << 20;
    let mut off = offset;
    while off < size {
        let end = (off + CHUNK).min(size);
        let (text, new_off) = match read_from(file, off, end) {
            Some(x) => x,
            None if end < size => match read_from(file, off, size) { Some(x) => x, None => break }, // one line longer than a piece
            None => break,
        };
        off = new_off;
        if !f(&text) { break; }
    }
    (off > offset).then_some(off)
}

/// Run the calling thread at background priority (CPU and disk), for the scans over every transcript.
pub fn background_priority() {
    #[cfg(windows)] unsafe { use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN}; SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN); }
}

/// Collapse whitespace and cut to `n` characters.
pub fn clip(s: &str, n: usize) -> String {
    let mut out = String::with_capacity(s.len().min(n * 4));
    let mut count = 0;
    let mut ws = false;
    for ch in s.trim().chars() {
        if ch.is_whitespace() { ws = true; continue; }
        if ws && count > 0 { if count >= n { break; } out.push(' '); count += 1; }
        ws = false;
        if count >= n { out.push('…'); return out; }
        out.push(ch);
        count += 1;
    }
    out
}

/// Cut keeping newlines (for message bodies).
pub fn cut(s: &str, n: usize) -> String {
    let t = s.trim();
    match t.char_indices().nth(n) { Some((i, _)) => format!("{}…", &t[..i]), None => t.to_string() }
}

pub fn vstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k).and_then(|x| x.as_str()) }

/// "Bash: cargo build" style one-liner for a tool call.
pub fn describe_tool(name: &str, input: &Value) -> String {
    let mut short = name;
    if let Some(rest) = name.strip_prefix("mcp__") {
        short = rest.rsplit("__").next().unwrap_or(rest);
    }
    let arg = ["command", "description", "file_path", "pattern", "url", "query", "prompt"]
        .iter().find_map(|k| vstr(input, k)).unwrap_or("");
    if arg.is_empty() { short.to_string() } else { format!("{}: {}", short, clip(arg, 140)) }
}

/// What a permission card (PC and phone) says the tool will do: the command whole, else the short form; under it (dim) what would be written, and for
/// tools whose fields we don't know (MCP…) every other field, so the target (path, host) is never left out. Short fields come first and
/// each is cut on its own: a long text can't push the target out.
pub fn perm_text(tool: &str, input: &Value, summary: &str) -> (String, String) {
    let command = vstr(input, "command");
    let main = command.unwrap_or(summary).to_string();
    let mut parts: Vec<String> = Vec::new();
    match tool {
        "Bash" | "PowerShell" if command.is_some() => if input["dangerouslyDisableSandbox"].as_bool() == Some(true) { parts.push("Runs outside the sandbox".into()); },
        "Edit" | "Write" => {
            // The short form cuts a long path, and its end is the file's name.
            if let Some(f) = vstr(input, "file_path").filter(|f| !main.contains(f)) { parts.push(f.into()); }
            if let Some(c) = vstr(input, "content").or(vstr(input, "new_string")) { parts.push(cut(c, 1500)); }
        }
        _ => {
            let mut fields: Vec<String> = input.as_object().into_iter().flatten().filter(|(k, _)| *k != "command" || command.is_none())
                .map(|(k, v)| format!("{k}: {}", cut(&v.as_str().map_or_else(|| v.to_string(), String::from), 1500))).collect();
            fields.sort_by_key(|f| f.chars().count() > 300);
            parts = fields;
        }
    }
    (main, parts.join("\n"))
}

/// A permission request in a row's words (phone row, home view): `perm_text` in one piece, so the target (path, host) is in it, cut to 300.
/// An edit is its whole path; what it writes is read in the chat. Allow may stand beside it only when `ask_row` says it is shown in full.
pub fn ask_text(tool: &str, input: &Value, summary: &str) -> String {
    if matches!(tool, "Edit" | "Write") {
        return cut(&match vstr(input, "file_path") { Some(f) if !summary.contains(f) => format!("{tool}: {f}"), _ => summary.to_string() }, 300);
    }
    let (main, detail) = perm_text(tool, input, summary);
    cut(&if detail.is_empty() { main } else { format!("{main}\n{detail}") }, 300)
}

/// What a home row shows of an `ask_text`, and whether that is all of it (same limits as the phone's row in phone.html: 150 characters, 3 lines).
pub fn ask_row(text: &str) -> (String, bool) {
    if text.chars().count() <= 150 && text.split('\n').count() <= 3 { return (text.to_string(), true); }
    let head: String = text.split('\n').take(3).collect::<Vec<_>>().join("\n").chars().take(150).collect();
    (format!("{} …", head.trim_end()), false)
}

pub fn pretty_model(m: &str) -> String {
    if m.is_empty() { return String::new(); }
    let mut x = m.trim_start_matches("claude-").to_string();
    if x.to_lowercase().ends_with("[1m]") { x.truncate(x.len() - 4); }
    let parts: Vec<&str> = x.split('-').collect();
    if parts.len() >= 2 && parts[0].chars().all(|c| c.is_ascii_alphabetic()) && parts[1].chars().all(|c| c.is_ascii_digit()) && !parts[1].is_empty() && parts[1].len() < 4 {
        let mut name: String = parts[0][..1].to_uppercase();
        name.push_str(&parts[0][1..]);
        let mut s = format!("{} {}", name, parts[1]);
        if let Some(p) = parts.get(2) { if p.len() < 4 && p.chars().all(|c| c.is_ascii_digit()) { s.push('.'); s.push_str(p); } }
        return s;
    }
    if m.chars().count() > 24 { format!("{}…", m.chars().take(24).collect::<String>()) } else { m.to_string() }
}

pub fn ago(ts: f64) -> String {
    if ts <= 0.0 { return String::new(); }
    let s = ((now_ms() - ts) / 1000.0).max(0.0);
    if s < 45.0 { "just now".into() }
    else if s < 3600.0 { format!("{}m ago", (s / 60.0).round() as i64) }
    else if s < 86400.0 { format!("{}h ago", (s / 3600.0).round() as i64) }
    else { format!("{}d ago", (s / 86400.0).round() as i64) }
}

/// A coming time as you'd say it: "3:40pm" when it's within 20 hours, otherwise "in 2d 3h".
pub fn clock_or_in(ts: f64) -> String {
    let ahead = ts - now_ms();
    if ahead >= 20.0 * 3600e3 { return format!("in {}", until(ts)); }
    let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st) };
    let min = ((st.wHour as f64 * 60.0 + st.wMinute as f64 + st.wSecond as f64 / 60.0 + ahead.max(0.0) / 60e3).round() as i64).rem_euclid(1440);
    let (h, m) = (min / 60, min % 60);
    format!("{}:{m:02}{}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "am" } else { "pm" })
}

pub fn until(ts: f64) -> String {
    let s = ((ts - now_ms()) / 1000.0).max(0.0);
    if s < 3600.0 { format!("{}m", (s / 60.0).ceil() as i64) }
    else if s < 86400.0 { format!("{}h {}m", (s / 3600.0) as i64, ((s % 3600.0) / 60.0) as i64) }
    else { format!("{}d {}h", (s / 86400.0) as i64, ((s % 86400.0) / 3600.0) as i64) }
}

pub fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000_000 { format!("{:.2}B", n as f64 / 1e9) }
    else if n >= 1_000_000 { format!("{:.1}M", n as f64 / 1e6) }
    else if n >= 1000 { format!("{:.0}k", n as f64 / 1e3) }
    else { n.to_string() }
}

/// What a chat's row, header, working line and the phone show for its usage: its cost at API prices (true) or the new tokens it used,
/// cache reads left out (false, `pricing::line_tokens`). Settings > Chats; the UI stores the pref here each frame.
pub static SHOW_COST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// A chat's usage the way the user picked to see it: "$5.38" or "12.4M tokens"; None when that number isn't known (or is 0).
pub fn chat_spend(cost: Option<f64>, tokens: Option<u64>) -> Option<String> {
    if SHOW_COST.load(std::sync::atomic::Ordering::Relaxed) { cost.filter(|c| *c > 0.0).map(fmt_usd) } else { tokens.filter(|t| *t > 0).map(|t| format!("{} tokens", fmt_tokens(t))) }
}

/// What a chat would cost on the API: "$0.42", "$12.30", "$1,234", "<$0.01".
pub fn fmt_usd(v: f64) -> String {
    if v < 0.005 { return if v > 0.0 { "<$0.01".into() } else { "$0.00".into() }; }
    if v < 100.0 { return format!("${v:.2}"); }
    let s = format!("{:.0}", v);
    let mut out = String::from("$");
    for (i, ch) in s.chars().enumerate() { if i > 0 && (s.len() - i) % 3 == 0 { out.push(','); } out.push(ch); }
    out
}

pub fn norm_path(p: &str) -> String { p.replace('/', "\\").trim_end_matches('\\').to_lowercase() }

pub fn is_dir(p: &str) -> bool { !p.is_empty() && Path::new(p).is_dir() }

/// `git_branch`, read again only when the last look at `dir` is older than `ttl` (many chats share a few folders).
pub fn git_branch_ttl(dir: &str, ttl: std::time::Duration) -> Option<String> {
    use std::{collections::HashMap, sync::Mutex, time::Instant};
    static CACHE: Mutex<Option<HashMap<String, (Instant, Option<String>)>>> = Mutex::new(None);
    if let Some((at, b)) = CACHE.lock().unwrap().get_or_insert_default().get(dir) { if at.elapsed() < ttl { return b.clone(); } }
    let b = git_branch(dir);
    CACHE.lock().unwrap().get_or_insert_default().insert(dir.to_string(), (Instant::now(), b.clone()));
    b
}

/// The git dir that the text of the `.git` file in `d` names (`gitdir: <path>`: a worktree, a submodule). None = none, or it lies on a network
/// path or device that `d` itself isn't on: Windows signs in with the user's account to any host whose path is opened, and the file may be somebody else's.
pub(crate) fn git_file_dir(d: &Path, text: &str) -> Option<PathBuf> {
    let to = d.join(text.trim().strip_prefix("gitdir:")?.trim()); // (`join` takes a full path as it is)
    // (`\??\UNC\host\share`, Windows' inner name of a share: a folder `??` of this drive to Rust. No file can have that name.)
    if to.components().any(|c| c.as_os_str() == "??") { return None; }
    // (`d` can be on a network drive with a letter: its real path names the share.)
    (on_share_of(&to, d) || fs::canonicalize(d).is_ok_and(|d| on_share_of(&to, &d))).then_some(to)
}
/// Is `to` on a drive with a letter, or on the network share that `d` is on, too? Goes by the names alone: nothing is opened.
pub(crate) fn on_share_of(to: &Path, d: &Path) -> bool {
    use std::path::{Component, Prefix};
    // The share a path is on, lower case; "" = a drive of this PC.
    let share = |p: &Path| match p.components().next() {
        Some(Component::Prefix(x)) => match x.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => Some(String::new()),
            // (`//?/UNC/host/share`, with these slashes, is a "host" `?` to Rust and a network path to Windows)
            Prefix::UNC(h, s) | Prefix::VerbatimUNC(h, s) if h != "?" && h != "." => Some(format!("{}\\{}", h.to_string_lossy(), s.to_string_lossy()).to_lowercase()),
            _ => None,
        },
        _ => if p.to_string_lossy().starts_with(['/', '\\']) { None } else { Some(String::new()) },
    };
    share(to).is_some_and(|s| s.is_empty() || share(d) == Some(s))
}

/// Current git branch of the repo that holds `dir`, read straight from .git/HEAD (no git process).
/// Detached HEAD gives "detached @ <short sha>". None = not in a git repo, or a link leads to another PC (nobody was asked yet whether they trust the folder).
pub fn git_branch(dir: &str) -> Option<String> {
    if dir.is_empty() { return None; }
    let mut cur = Some(Path::new(dir));
    while let Some(d) = cur {
        let g = d.join(".git");
        let off = |p: &Path| crate::git::link_away(p, Path::new(dir)).is_some();
        if fs::symlink_metadata(&g).is_ok() && off(&g) { return None; }
        let git_dir = if g.is_dir() { Some(g) } else if g.is_file() {
            Some(git_file_dir(d, &fs::read_to_string(&g).ok()?)?)
        } else { None };
        if let Some(gd) = git_dir {
            let head = gd.join("HEAD");
            if off(&head) { return None; }
            let head = fs::read_to_string(head).ok()?;
            let head = head.trim();
            return Some(match head.strip_prefix("ref:") {
                Some(r) => r.trim().strip_prefix("refs/heads/").unwrap_or(r.trim()).to_string(),
                None => format!("detached @ {}", &head[..head.len().min(7)]),
            });
        }
        cur = d.parent();
    }
    None
}

pub fn basename(p: &str) -> String {
    Path::new(p.trim_end_matches(['\\', '/'])).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string())
}

// ---------- Windows process helpers ----------
#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 { return false; }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() { return GetLastError() == ERROR_ACCESS_DENIED; }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE as u32
    }
}

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Whether Windows puts a box on screen when a program can't start ("... was unable to start correctly (0xc0000142)"), for this process and
/// all it starts from now on. Off: the program just ends with that code. A stopped check needs it off: its hidden console ends with it, and
/// what was still starting on that console fails like this.
/// (Only `SEM_FAILCRITICALERRORS`: `SEM_NOGPFAULTERRORBOX` would also keep crashes out of Windows' own crash reports.)
#[cfg(windows)]
pub fn error_boxes(on: bool) {
    use windows_sys::Win32::System::Diagnostics::Debug::{GetErrorMode, SetErrorMode, SEM_FAILCRITICALERRORS};
    unsafe { SetErrorMode(if on { GetErrorMode() & !SEM_FAILCRITICALERRORS } else { GetErrorMode() | SEM_FAILCRITICALERRORS }); }
}
/// The tests start and stop programs too, and have no `main` of ours: the C runtime calls this before theirs.
#[cfg(all(test, windows))]
#[used]
#[unsafe(link_section = ".CRT$XCU")]
static NO_ERROR_BOXES_IN_TESTS: extern "C" fn() = { extern "C" fn off() { error_boxes(false); } off };

/// A Command for claude that never flashes a console window.
pub fn claude_cmd() -> std::process::Command {
    let mut c = std::process::Command::new(claude_bin());
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(CREATE_NO_WINDOW); }
    // An ANTHROPIC_API_KEY in this app's environment would make claude bill the API instead of the plan: never pass it on.
    c.env_remove("ANTHROPIC_API_KEY");
    c
}

/// `claude_cmd()` for a chat's process. Only a chat that runs on the API credit passes `Some(key)` (a chat host started with `--api-credit`
/// reads it from the key file): it goes in this child's environment, never on a command line. `None` keeps `claude_cmd()`'s stripped
/// environment, so the chat bills the plan. (The chat's own Bash inherits the key too; `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1` would hide it
/// but made Bash ask approval for commands that use a variable, so it is left off; the key file is readable by a chat's Bash anyway.)
pub fn claude_cmd_with_key(key: Option<&str>) -> std::process::Command {
    let mut c = claude_cmd();
    if let Some(k) = key { c.env("ANTHROPIC_API_KEY", k); }
    c
}

/// Kill-on-close job object: children we start die with the app instead of lingering, and so does all they start: nothing can leave it. Not for a
/// command that may open the user's browser: `run_own`.
#[cfg(windows)]
pub fn adopt_child(child: &std::process::Child) {
    static JOB: OnceLock<Option<Family>> = OnceLock::new();
    if let Some(job) = JOB.get_or_init(|| { let j = Family::empty()?; j.end_with_app(true); Some(j) }) { job.take_in(child); }
}

/// A child and all it starts, also what lost its parent by then (`taskkill /T` can't find that). Doesn't end them by itself: `end` does.
#[cfg(windows)]
pub struct Family(windows_sys::Win32::Foundation::HANDLE);
// (A job's handle belongs to no thread.)
#[cfg(windows)] unsafe impl Send for Family {}
#[cfg(windows)] unsafe impl Sync for Family {}
#[cfg(windows)]
impl Family {
    /// Right after the start (and after `adopt_child`: this job goes inside that one): what it has started before that isn't in it.
    pub fn of(child: &std::process::Child) -> Option<Self> { let f = Self::empty()?; f.take_in(child).then_some(f) }
    fn empty() -> Option<Self> {
        let j = unsafe { windows_sys::Win32::System::JobObjects::CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        (!j.is_null()).then_some(Family(j))
    }
    fn take_in(&self, child: &std::process::Child) -> bool {
        use std::os::windows::io::AsRawHandle;
        unsafe { windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(self.0, child.as_raw_handle() as _) != 0 }
    }
    /// Whether Windows ends them all, at once and in no order, when this is dropped or the app is gone, also by a crash. It can be changed while they run.
    fn end_with_app(&self, on: bool) -> bool {
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            if on { info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE; }
            SetInformationJobObject(self.0, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of_val(&info) as u32) != 0
        }
    }
    /// The command is over: what it left running goes with the app, but not when the user's browser is there. That one is on its own then, with all else
    /// that was left: what the user started from it can't be told from what a hook left behind. (By its program alone, not by a window: Edge stays without
    /// one, and opens the next in the same process.)
    /// `over`: false = only nobody waits for it any more (its time was up). Then it all goes with the app, until its git is done.
    fn leave(self, over: bool, web: Option<&Browser>) {
        if self.alive() == Some(0) || ((over || !self.git_runs()) && self.let_go(web)) { return; }
        // (Asked again when the app quits: a sign-in that nobody waits for any more can still open it.)
        let mut left = LEFT.lock().unwrap();
        left.retain(|(f, _)| f.alive() != Some(0));
        left.push((self, over));
    }
    /// Whether a git runs among them, or a helper of its own (`git-remote-https`, `git-credential-manager`).
    fn git_runs(&self) -> bool { self.members(None).is_some_and(|v| v.iter().any(|m| m.handle.as_ref().and_then(image_of).and_then(|p| Some(p.file_name()?.to_string_lossy().to_lowercase().starts_with("git"))) == Some(true))) }
    /// Whether the browser is there (or Windows doesn't say): then none of them ends with the app any more.
    fn let_go(&self, web: Option<&Browser>) -> bool { self.members(web).is_none_or(|v| v.iter().any(|m| m.web)) && self.end_with_app(false) }
    /// How many of them run. None = Windows doesn't say.
    fn alive(&self) -> Option<u32> {
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let mut i: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            (QueryInformationJobObject(self.0, JobObjectBasicAccountingInformation, &mut i as *mut _ as *mut _, std::mem::size_of_val(&i) as u32, std::ptr::null_mut()) != 0).then_some(i.ActiveProcesses)
        }
    }
    /// End them all and wait until they are gone, `most` at the longest. Whether they are.
    pub fn end(&self, most: std::time::Duration) -> bool {
        unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1); }
        let until = std::time::Instant::now() + most;
        loop {
            match self.alive() { Some(0) => return true, None => return false, _ => {} }
            if std::time::Instant::now() >= until { return false; }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    /// `end`, but from `child` down, each only when what started it is gone: no program gets to see that one it waits for was cut off. (`end` alone goes
    /// in no order one can count on.) A browser as `keep` says and what it started live on. Whether all others are gone.
    pub fn end_from_the_top(&self, child: &mut std::process::Child, most: std::time::Duration, keep: Option<&Browser>) -> bool { self.end_all_but(Some(child), most, keep) }
    /// The same when `child` can be gone already (None).
    fn end_all_but(&self, child: Option<&mut std::process::Child>, most: std::time::Duration, keep: Option<&Browser>) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};
        let until = std::time::Instant::now() + most;
        let left = || until.saturating_duration_since(std::time::Instant::now());
        let end = |v: &[Member]| {
            for h in v.iter().filter_map(|m| m.handle.as_ref()) { unsafe { TerminateProcess(h.as_raw_handle(), 1); } }
            v.iter().filter_map(|m| m.handle.as_ref()).all(|h| unsafe { WaitForSingleObject(h.as_raw_handle(), left().as_millis() as u32) } == 0)
        };
        // (What is gone starts nothing more, so a look after that misses none of its children. Its handle is held: no other process gets its number.)
        let (mut last, mut held, mut gone) = (vec![], vec![], true);
        if let Some(c) = child { let _ = c.kill(); last.push(c.id()); gone = wait_at_most(c, left()); }
        let mut none = false;
        loop {
            // (Windows won't even list them, ten times in a row: all at once, then, the browser too. Left like that on purpose: a PC that is this far gone
            // gives nothing to go by, and the push has to end. A hook ended like that has failed, which stops a push too.)
            let Some(all) = self.members(keep) else { return self.end(left()) };
            let spared = all.iter().any(|m| m.kept);
            let (kept, rest): (Vec<Member>, Vec<Member>) = all.into_iter().partition(|m| m.kept);
            let young: Vec<Member> = kept.into_iter().filter(|m| m.young).collect();
            let (others, barred): (Vec<Member>, Vec<Member>) = rest.into_iter().partition(|m| m.can_end);
            // Only what can't be ended by itself is left, or a browser that may still show itself.
            if others.is_empty() && !(young.is_empty() && barred.is_empty()) {
                // (The job can end those: that takes all in it, so not with a browser among them.)
                if !spared { return self.end(left()); }
                // (No time to wait for its window: it goes. It started while all else was being ended, so it's hardly a sign-in's.)
                if left().is_zero() { end(&young); return barred.is_empty(); }
                none = false;
                std::thread::sleep(std::time::Duration::from_millis(50));
                continue;
            }
            // (Twice: one that went during the look can have started another.)
            if others.is_empty() { if none { return true; } none = true; std::thread::sleep(std::time::Duration::from_millis(20)); continue; }
            none = false;
            // (Something won't go. The rest must not go on without it.)
            if left().is_zero() { if !spared { return self.end(left()); } end(&others); end(&young); return false; }
            // Their children, and when there are none any more, what lost its parent before (or has one that can't be ended), from its own top down.
            let ids: Vec<u32> = others.iter().map(|m| m.pid).collect();
            let (next, rest): (Vec<Member>, Vec<Member>) = others.into_iter().partition(|m| last.contains(&m.parent));
            let next: Vec<Member> = if !gone { next.into_iter().chain(rest).collect() } else if next.is_empty() {
                let (tops, below): (Vec<Member>, Vec<Member>) = rest.into_iter().partition(|m| !ids.contains(&m.parent));
                if tops.is_empty() { below } else { tops }
            } else { next };
            gone = end(&next);
            last = next.iter().map(|m| m.pid).collect();
            held.extend(next);
        }
    }
    /// All that run in it now. None = Windows doesn't say, also not when asked again. (One it won't open is asked for again too: it can be on its way out.)
    fn members(&self, keep: Option<&Browser>) -> Option<Vec<Member>> {
        let mut got = None;
        for i in 0..10 {
            if i > 0 { std::thread::sleep(std::time::Duration::from_millis(50)); }
            let Some(v) = self.members_now(keep) else { continue };
            let whole = v.iter().all(|m| m.can_end || m.kept);
            got = Some(v);
            if whole { break; }
        }
        got
    }
    fn members_now(&self, keep: Option<&Browser>) -> Option<Vec<Member>> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::{Foundation::{GetLastError, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, INVALID_HANDLE_VALUE}, System::{JobObjects::*, Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE}}};
        const TH32CS_SNAPPROCESS: u32 = 2;
        unsafe {
            // `JOBOBJECT_BASIC_PROCESS_ID_LIST`: two u32 (how many there are, how many are here), then the numbers.
            let mut list = vec![0usize; 1 + 256];
            while QueryInformationJobObject(self.0, JobObjectBasicProcessIdList, list.as_mut_ptr() as *mut _, std::mem::size_of_val(&list[..]) as u32, std::ptr::null_mut()) == 0 {
                if GetLastError() != ERROR_MORE_DATA || list.len() > 1 << 16 { return None; }
                list = vec![0; list.len() * 4];
            }
            let n = *(list.as_ptr() as *const u32).add(1) as usize;
            let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if s == INVALID_HANDLE_VALUE { return None; }
            let s = OwnedHandle::from_raw_handle(s);
            let mut e: ProcessEntry = std::mem::zeroed();
            e.size = std::mem::size_of::<ProcessEntry>() as u32;
            let mut parents = std::collections::HashMap::new();
            let mut more = Process32FirstW(s.as_raw_handle(), &mut e) != 0;
            if !more { return None; }
            while more { parents.insert(e.pid, e.parent); more = Process32NextW(s.as_raw_handle(), &mut e) != 0; }
            let mut out = vec![];
            for &pid in &list[1..][..n.min(list.len() - 1)] {
                let pid = pid as u32;
                let mut h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                let can_end = !h.is_null();
                if !can_end {
                    if GetLastError() == ERROR_INVALID_PARAMETER { continue; } // (that one is gone)
                    h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid); // (at least what it is)
                }
                let handle = (!h.is_null()).then(|| OwnedHandle::from_raw_handle(h));
                if let Some(h) = &handle {
                    // (Its number can be a stranger's by now.)
                    let mut ours = 0;
                    if IsProcessInJob(h.as_raw_handle(), self.0, &mut ours) == 0 { return None; }
                    if ours == 0 { continue; }
                }
                let web = keep.is_some_and(|k| handle.as_ref().and_then(image_of).is_some_and(|p| k.is(&p)));
                out.push(Member { pid, parent: parents.get(&pid).copied().unwrap_or(0), born: handle.as_ref().and_then(born), handle, can_end, web, kept: false, young: false });
            }
            real_parents(&mut out);
            if let Some(k) = keep && out.iter().any(|m| m.web) { k.spare(&mut out); }
            Some(out)
        }
    }
}
/// One process of a `Family`. `born` = when it started (FILETIME ticks), `can_end` = Windows lets us, `web` = it runs the user's browser, `kept` = it isn't
/// to be ended, `young` = only because it started just now.
struct Member { pid: u32, parent: u32, born: Option<u64>, handle: Option<std::os::windows::io::OwnedHandle>, can_end: bool, web: bool, kept: bool, young: bool }
/// Windows names a parent by a number, and gives that to another process once the parent is gone: one that started after its "child" isn't its parent.
fn real_parents(all: &mut [Member]) {
    let born: std::collections::HashMap<u32, u64> = all.iter().filter_map(|m| Some((m.pid, m.born?))).collect();
    for m in all { if born.get(&m.parent).zip(m.born).is_some_and(|(p, own)| *p > own) { m.parent = 0; } }
}
/// Which browser `Family::end_from_the_top` leaves open: the user's, that a sign-in opened. By now it can have tabs of the user's.
/// A hook can start the same program, to run tests in. Nobody sees that one, so it is told by its windows: headless Chrome and Firefox have none that is
/// visible (looked at on 2026-12-25), one with a minimized window or on another desktop has. A hook's browser that does show a window stays, on purpose:
/// it can't be told from the user's, who can close it.
pub struct Browser<'a> {
    /// What Windows opens a link with.
    pub exe: PathBuf,
    /// The processes that have a visible window. None = Windows doesn't say: then all count as seen.
    pub shown: &'a dyn Fn() -> Option<std::collections::HashSet<u32>>,
    /// One that started less than this ago may still be about to open its window.
    pub grace: std::time::Duration,
}
impl Browser<'_> {
    /// Is `image` this browser? Also one in a folder beside it that is named after a version: `exe` can be a launcher that is gone by now (`Opera\launcher.exe`
    /// starts `Opera\58.0.3135.65\opera.exe`). Not all that lies beside it: that can be System32.
    fn is(&self, image: &Path) -> bool {
        let low = |p: &Path| p.to_string_lossy().to_lowercase();
        let version = |n: &str| n.contains('.') && n.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        let in_version = || { let d = image.parent()?; Some(version(d.file_name()?.to_str()?) && low(d.parent()?) == low(self.exe.parent()?)) };
        low(image) == low(&self.exe) || in_version() == Some(true)
    }
    /// Mark what is `kept`: each browser with all it started, by the windows of all of them. (Firefox starts itself anew: the window is its child's.)
    fn spare(&self, all: &mut [Member]) {
        const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| (d.as_nanos() / 100) as u64) + UNIX_EPOCH_TICKS;
        let shown = (self.shown)();
        let at: std::collections::HashMap<u32, usize> = all.iter().enumerate().map(|(i, m)| (m.pid, i)).collect();
        // The topmost browser each one comes from.
        let top: Vec<Option<usize>> = (0..all.len()).map(|i| {
            let (mut i, mut top) = (i, None);
            for _ in 0..all.len() { if all[i].web { top = Some(i); } match at.get(&all[i].parent) { Some(&p) => i = p, None => break } }
            top
        }).collect();
        let seen: Vec<usize> = (0..all.len()).filter(|&i| shown.as_ref().is_none_or(|s| s.contains(&all[i].pid))).filter_map(|i| top[i]).collect();
        let young: Vec<bool> = all.iter().map(|m| m.born.is_none_or(|b| now.saturating_sub(b) < (self.grace.as_nanos() / 100) as u64)).collect();
        for (m, top) in all.iter_mut().zip(top) { if let Some(t) = top { let seen = seen.contains(&t); m.kept = seen || young[t]; m.young = !seen && young[t]; } }
    }
}
/// The processes that have a visible window (a minimized one counts). None = Windows doesn't say.
fn shown() -> Option<std::collections::HashSet<u32>> {
    use windows_sys::Win32::{Foundation::{HWND, LPARAM}, UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible}};
    type Pids = std::collections::HashSet<u32>;
    unsafe extern "system" fn each(w: HWND, to: LPARAM) -> i32 {
        unsafe { if IsWindowVisible(w) != 0 { let mut pid = 0; GetWindowThreadProcessId(w, &mut pid); (*(to as *mut Pids)).insert(pid); } }
        1
    }
    let mut v = Pids::new();
    (unsafe { EnumWindows(Some(each), &mut v as *mut Pids as LPARAM) } != 0).then_some(v)
}
/// When a process started (FILETIME ticks).
fn born(h: &std::os::windows::io::OwnedHandle) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    let mut t = [windows_sys::Win32::Foundation::FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
    let [c, e, k, u] = &mut t;
    let ok = unsafe { windows_sys::Win32::System::Threading::GetProcessTimes(h.as_raw_handle(), c, e, k, u) } != 0;
    ok.then(|| ((t[0].dwHighDateTime as u64) << 32) | t[0].dwLowDateTime as u64)
}
/// The program a process runs.
fn image_of(h: &std::os::windows::io::OwnedHandle) -> Option<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    let (mut buf, mut n) = (vec![0u16; 32768], 32768u32);
    let ok = unsafe { windows_sys::Win32::System::Threading::QueryFullProcessImageNameW(h.as_raw_handle(), 0, buf.as_mut_ptr(), &mut n) } != 0;
    ok.then(|| std::ffi::OsString::from_wide(&buf[..n as usize]).into())
}
/// The user's web browser: what Windows opens a link with.
fn browser() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE};
    let what: Vec<u16> = "https\0".encode_utf16().collect();
    let (mut buf, mut n) = (vec![0u16; 32768], 32768u32);
    let ok = unsafe { AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, what.as_ptr(), std::ptr::null(), buf.as_mut_ptr(), &mut n) } == 0;
    (ok && n > 1).then(|| std::ffi::OsString::from_wide(&buf[..n as usize - 1]).into())
}
/// `PROCESSENTRY32W`
#[repr(C)]
struct ProcessEntry { size: u32, usage: u32, pid: u32, heap: usize, module: u32, threads: u32, parent: u32, priority: i32, flags: u32, exe: [u16; 260] }
#[cfg(windows)]
impl Drop for Family { fn drop(&mut self) { unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0); } } }

pub fn new_uuid() -> String { uuid::Uuid::new_v4().to_string() }

#[link(name = "kernel32")]
unsafe extern "system" {
    fn PeekNamedPipe(pipe: *mut std::ffi::c_void, buf: *mut std::ffi::c_void, size: u32, read: *mut u32, waiting: *mut u32, left: *mut u32) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut std::ffi::c_void;
    fn Process32FirstW(snapshot: *mut std::ffi::c_void, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: *mut std::ffi::c_void, entry: *mut ProcessEntry) -> i32;
}

/// Wait for `child` to end, but not for longer than `most`: one that was killed can stay for good, held by a driver or a dead network drive.
/// Whether it ended.
pub fn wait_at_most(child: &mut std::process::Child, most: std::time::Duration) -> bool {
    let until = std::time::Instant::now() + most;
    loop {
        if !matches!(child.try_wait(), Ok(None)) { return true; }
        if std::time::Instant::now() >= until { return false; }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
/// How long a killed process gets to be gone before nobody waits for it any more.
pub const GONE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
fn users_browser() -> Option<Browser<'static>> {
    #[cfg(test)] if let Some(exe) = tests_pipe::WEB.get() { return Some(Browser { exe: exe.clone(), shown: &|| None, grace: std::time::Duration::ZERO }); }
    browser().map(|exe| Browser { exe, shown: &shown, grace: BROWSER_WAIT })
}
/// How long a browser gets to open its window (`Browser::grace`). Shorter than `GONE_WAIT`: a stop waits for that.
const BROWSER_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The reading end of a child's stdout or stderr.
pub trait OutPipe: Read + std::os::windows::io::AsRawHandle {}
impl<T: Read + std::os::windows::io::AsRawHandle> OutPipe for T {}

/// How many bytes wait in the pipe (reading that many doesn't block). None = every process that could write to it has closed it.
fn waiting(p: &dyn OutPipe) -> std::io::Result<Option<usize>> {
    #[cfg(test)]
    { if tests_pipe::UNREADABLE.get() { return Err(std::io::Error::other("unreadable (test)")); } }
    let (mut n, null) = (0u32, std::ptr::null_mut::<u32>());
    if unsafe { PeekNamedPipe(p.as_raw_handle(), std::ptr::null_mut(), 0, null, &mut n, null) } != 0 { return Ok(Some(n as usize)); }
    let e = std::io::Error::last_os_error();
    if e.kind() == std::io::ErrorKind::BrokenPipe { Ok(None) } else { Err(e) }
}

/// Wait for `child` to end and hand what comes out of its `pipes` to `sink` (which pipe, bytes). `stop` is asked again and again: true = `kill` it.
/// Returns its exit status (None = it was stopped) and whether all it wrote was read.
/// The pipes are read on this very thread: whatever a process wrote is in them by the time it is gone, so one more look after that has all of
/// it, however busy the PC is. (Reader threads that got no CPU for a while once made an empty answer look like a full one.) Whatever still has
/// a pipe open then is something the child started and left behind: it gets a moment, and never holds this up for longer.
pub fn drain_child(child: &mut std::process::Child, pipes: Vec<Box<dyn OutPipe>>, mut stop: impl FnMut() -> bool, kill: impl FnOnce(&mut std::process::Child), mut sink: impl FnMut(usize, &[u8])) -> (Option<std::process::ExitStatus>, bool) {
    use std::time::{Duration, Instant};
    let mut open: Vec<Option<Box<dyn OutPipe>>> = pipes.into_iter().map(Some).collect();
    let mut whole = true;
    let mut buf = vec![0u8; 64 * 1024];
    // Takes what waits in the pipes right now and no more (something may write to them without end): whether there was anything.
    let mut pull = |open: &mut [Option<Box<dyn OutPipe>>]| {
        let mut got = false;
        for (i, slot) in open.iter_mut().enumerate() {
            let Some(p) = slot else { continue };
            let mut left = match waiting(p.as_ref()) { Ok(Some(n)) => n, Ok(None) => { *slot = None; continue } Err(_) => { whole = false; *slot = None; continue } };
            while left > 0 {
                let most = left.min(buf.len());
                match p.read(&mut buf[..most]) {
                    Ok(n) if n > 0 => { sink(i, &buf[..n]); left -= n; got = true; }
                    _ => { whole = false; *slot = None; break; }
                }
            }
        }
        got
    };
    #[cfg(test)]
    { if tests_pipe::LATE.get() { let _ = child.wait(); std::thread::sleep(Duration::from_millis(2500)); } }
    let mut nap = 1;
    let status = loop {
        let got = pull(&mut open);
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if !stop() => if got { nap = 1; } else { std::thread::sleep(Duration::from_millis(nap)); nap = (nap * 2).min(50); },
            _ => { kill(child); break None; }
        }
    };
    pull(&mut open);
    let until = Instant::now() + Duration::from_secs(2);
    while open.iter().any(|p| p.is_some()) && Instant::now() < until { if !pull(&mut open) { std::thread::sleep(Duration::from_millis(10)); } }
    (status, whole)
}

/// What `run_timeout` gives as stderr (with "it failed") for a command whose output couldn't be read to the end, whatever it exited with.
pub const CUT_SHORT: &[u8] = b"its output couldn't be read to the end";

/// `run_timeout` without a deadline: it waits until the command ends.
pub const NO_LIMIT: u64 = u64::MAX;

/// Run a command with a deadline (kills it if it hangs). Returns (success, stdout, stderr). Success = it exited with 0 and this is all it
/// wrote. Stopped at the deadline: stderr is "timed out". Output that was cut: stderr is `CUT_SHORT`.
/// Only the process started here is stopped, not what that one started: the git in the PATH on Windows is such a one, and the real git goes on.
pub fn run_timeout(mut cmd: std::process::Command, stdin_data: Option<String>, secs: u64) -> Option<(bool, Vec<u8>, Vec<u8>)> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    cmd.stdin(if stdin_data.is_some() { Stdio::piped() } else { Stdio::null() });
    piped(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    #[cfg(windows)]
    adopt_child(&child);
    let deadline = Instant::now().checked_add(Duration::from_secs(secs)); // (None: `NO_LIMIT`)
    if let (Some(data), Some(mut si)) = (stdin_data, child.stdin.take()) {
        // (On a thread: a program that answers while it reads would wait for us as we wait for it, and one that never reads would hold us past the deadline.)
        std::thread::spawn(move || { let _ = si.write_all(data.as_bytes()); });
    }
    answer(child, || deadline.is_some_and(|d| Instant::now() >= d), |c| { let _ = c.kill(); wait_at_most(c, GONE_WAIT); b"timed out" })
}
fn piped(cmd: &mut std::process::Command) { cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()); }
/// What a command started with `piped` gives, as `run_timeout` returns it. One that is stopped (`stop`, `kill`) has what `kill` gives as stderr.
fn answer(mut child: std::process::Child, stop: impl FnMut() -> bool, kill: impl FnOnce(&mut std::process::Child) -> &'static [u8]) -> Option<(bool, Vec<u8>, Vec<u8>)> {
    let pipes: Vec<Box<dyn OutPipe>> = vec![Box::new(child.stdout.take()?), Box::new(child.stderr.take()?)];
    let (mut out, mut err, mut stopped) = (vec![], vec![], &b""[..]);
    let (status, whole) = drain_child(&mut child, pipes, stop, |c| stopped = kill(c), |i, b| if i == 0 { out.extend_from_slice(b) } else { err.extend_from_slice(b) });
    Some(match status {
        None => (false, out, stopped.to_vec()),
        Some(_) if !whole => (false, out, CUT_SHORT.to_vec()),
        Some(s) => (s.success(), out, err),
    })
}

/// Lets one thread stop the command another one runs with `run_stoppable`.
#[derive(Default)]
pub struct Stop(Mutex<StopAt>);
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum StopAt { /** it hasn't started (or can't be stopped) */ #[default] Before, Runs(std::time::Instant), Asked, Over }
impl Stop {
    pub fn at(&self) -> StopAt { *self.0.lock().unwrap() }
    /// Stop it, if it runs. Whether it does.
    pub fn ask(&self) -> bool { let mut at = self.0.lock().unwrap(); let runs = matches!(*at, StopAt::Runs(_)); if runs { *at = StopAt::Asked; } runs }
}
/// `run_stoppable`'s stderr for a command that was stopped, and for one that was to be but some of it wouldn't end.
pub const STOPPED: &[u8] = b"stopped";
pub const NOT_STOPPED: &[u8] = b"not stopped";

/// Run a command for as long as it takes, or until `stop` is asked: then it ends with all it started, from the top down
/// (`Family::end_from_the_top`), but for the user's browser: a sign-in opened it, and by now it can have tabs of the user's. Returns what `run_timeout` does.
pub fn run_stoppable(cmd: std::process::Command, stop: &Stop) -> Option<(bool, Vec<u8>, Vec<u8>)> { run_own(cmd, Some(stop), NO_LIMIT) }

/// `run_timeout` for a command that may open the user's browser for a sign-in, one that `stop` can end too: the browser outlives the app.
/// All it starts is in a job of its own. When the app quits it ends as `stop` ends it (`quit_commands`), and only then, or when it is over, the job lets the browser
/// go. Until then the job still ends all with the app: after a crash nobody else could, and a hook that writes to an app that is gone is cut off, after which
/// git pushes unchecked. So a crash during the push of a sign-in takes the browser along, which can bring its tabs back.
pub fn run_own(mut cmd: std::process::Command, stop: Option<&Stop>, secs: u64) -> Option<(bool, Vec<u8>, Vec<u8>)> {
    use std::os::windows::process::CommandExt;
    use std::time::{Duration, Instant};
    const CREATE_SUSPENDED: u32 = 4;
    let mut counted = Some(Counted::new());
    if quit_by().is_some() { return Some((false, vec![], STOPPED.to_vec())); }
    cmd.stdin(std::process::Stdio::null()).creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    piped(&mut cmd);
    let child = cmd.spawn().ok()?;
    // (It stands still until it is in there: the git in the PATH starts the real one at once.)
    let mut family = Family::empty().filter(|f| f.end_with_app(true) && f.take_in(&child));
    if family.is_none() { adopt_child(&child); }
    if let (Some(s), Some(_)) = (stop, &family) { *s.0.lock().unwrap() = StopAt::Runs(Instant::now()); }
    crate::chathost::resume_process(&child);
    let deadline = Instant::now().checked_add(Duration::from_secs(secs)); // (None: `NO_LIMIT`)
    let web = users_browser();
    let ended = || stop.is_some_and(|s| s.at() == StopAt::Asked) || quit_by().is_some();
    let mut over = true;
    let r = answer(child, || ended() || deadline.is_some_and(|d| Instant::now() >= d), |c| {
        if !ended() { let _ = c.kill(); wait_at_most(c, GONE_WAIT); over = false; return b"timed out"; }
        let Some(f) = family.take() else { return NOT_STOPPED };
        let all = f.end_from_the_top(c, quit_by().map_or(GONE_WAIT, |by| by.saturating_duration_since(Instant::now())), web.as_ref());
        // (Now: a browser can hold its output open, and `answer` then waits for that. The app may be waiting for this.)
        f.leave(true, web.as_ref());
        counted = None;
        if all { STOPPED } else { NOT_STOPPED }
    });
    if let Some(f) = family { f.leave(over, web.as_ref()); }
    if let Some(s) = stop { let mut at = s.0.lock().unwrap(); if matches!(*at, StopAt::Runs(_)) { *at = StopAt::Over; } }
    r
}
/// How many of `run_own`'s commands run, and what the ones that nobody waits for any more left (`Family::leave`; true = that one is over).
static OWN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LEFT: Mutex<Vec<(Family, bool)>> = Mutex::new(vec![]);
struct Counted;
impl Counted { fn new() -> Self { OWN.fetch_add(1, std::sync::atomic::Ordering::SeqCst); Counted } }
impl Drop for Counted { fn drop(&mut self) { OWN.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); } }

/// How long `run_own`'s commands get to end when the app quits: more than `BROWSER_WAIT`, and with the other waits of `Backend::shutdown` still under the 20 s a
/// restarted copy gives this process.
const QUIT_WAIT: std::time::Duration = std::time::Duration::from_secs(6);
static QUIT_BY: OnceLock<std::time::Instant> = OnceLock::new();
fn quit_by() -> Option<std::time::Instant> { QUIT_BY.get().copied() }
/// The app quits: `run_own`'s commands end now, and no more of them start. The app has to `wait` for that before it is gone.
pub fn quit_commands() -> QuitCommands { QuitCommands(*QUIT_BY.get_or_init(|| std::time::Instant::now() + QUIT_WAIT)) }
#[must_use]
pub struct QuitCommands(std::time::Instant);
impl QuitCommands {
    /// false = some still run (they go with the app).
    pub fn wait(self) -> bool {
        let runs = || OWN.load(std::sync::atomic::Ordering::SeqCst) > 0;
        while runs() && std::time::Instant::now() < self.0 + std::time::Duration::from_millis(500) { std::thread::sleep(std::time::Duration::from_millis(10)); }
        let web = users_browser();
        for (f, over) in LEFT.lock().unwrap().iter().filter(|(f, _)| f.alive() != Some(0)) {
            if !over && f.git_runs() { f.end_all_but(None, self.0.saturating_duration_since(std::time::Instant::now()), web.as_ref()); }
            f.let_go(web.as_ref());
        }
        !runs()
    }
}

/// Drop terminal escape sequences (colors, cursor moves) so CLI output reads as plain text.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' { if c != '\r' || it.peek() != Some(&'\n') { out.push(c); } continue; }
        match it.next() {
            Some('[') => { for c in it.by_ref() { if ('@'..='~').contains(&c) { break; } } } // CSI: params then a final byte
            Some(']') => { while let Some(c) = it.next() { if c == '\x07' || (c == '\x1b' && it.next_if_eq(&'\\').is_some()) { break; } } } // OSC: ends at BEL or ST
            _ => {}
        }
    }
    out
}

/// Minimal PNG writer (stored deflate blocks, no compression) for `--shot`. `rgba` is premultiplied
/// egui Color32 data; screenshots are opaque so it's written as-is.
pub fn write_png(path: &str, w: u32, h: u32, rgba: &[eframe::egui::Color32]) -> std::io::Result<()> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in data { c ^= b as u32; for _ in 0..8 { c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 }; } }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec(); body.extend_from_slice(data);
        out.extend(&body); out.extend(crc32(&body).to_be_bytes());
    }
    let mut raw = Vec::with_capacity((w * 4 + 1) as usize * h as usize);
    for y in 0..h as usize {
        raw.push(0);
        for p in &rgba[y * w as usize..(y + 1) * w as usize] { raw.extend([p.r(), p.g(), p.b(), 255]); }
    }
    let mut z = vec![0x78, 0x01];
    for (i, block) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        z.push(last as u8);
        z.extend((block.len() as u16).to_le_bytes()); z.extend((!(block.len() as u16)).to_le_bytes());
        z.extend(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw { a = (a + x as u32) % 65521; b = (b + a) % 65521; }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = w.to_be_bytes().to_vec(); ihdr.extend(h.to_be_bytes()); ihdr.extend([8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr); chunk(&mut out, b"IDAT", &z); chunk(&mut out, b"IEND", &[]);
    std::fs::write(path, out)
}

/// The `model` Claude Code uses when no `--model` is passed: the project's `.claude/settings.local.json`, then
/// `.claude/settings.json`, then `~/.claude/settings.json`. None = nothing configured.
pub fn default_model_setting(cwd: &str) -> Option<String> {
    let mut files = vec![];
    if !cwd.is_empty() { files.push(Path::new(cwd).join(".claude").join("settings.local.json")); files.push(Path::new(cwd).join(".claude").join("settings.json")); }
    files.push(claude_dir().join("settings.json"));
    files.iter().find_map(|f| read_json(f).and_then(|v| vstr(&v, "model").filter(|m| !m.is_empty()).map(String::from)))
}

/// `default_model_setting` as a label ("Default (Sonnet)"). Cached for a few seconds (called per frame).
pub fn default_model_label(cwd: &str) -> String {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Instant;
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, String)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((t, s)) = cache.lock().unwrap().get(cwd) { if t.elapsed().as_secs() < 5 { return s.clone(); } }
    let label = match default_model_setting(cwd) {
        Some(m) => { let low = m.to_lowercase(); let a = ["opus", "fable", "sonnet", "haiku"].iter().find(|a| low == **a).map(|a| { let mut c = a.chars(); c.next().unwrap().to_uppercase().chain(c).collect::<String>() }); format!("Default ({})", a.unwrap_or_else(|| pretty_model(&m))) }
        None => "Default model".into(),
    };
    cache.lock().unwrap().insert(cwd.into(), (Instant::now(), label.clone()));
    label
}

#[cfg(test)]
mod write_tests {
    use super::*;
    /// A write replaces the file; one that can't (the target is open elsewhere without sharing) leaves it as it was, with no temp file behind.
    #[test]
    fn a_write_replaces_the_file_or_leaves_it_alone() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = std::env::temp_dir().join(format!("catz-write-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let p = d.join("a.json");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        assert!(write_atomic(&p, b"three").is_err());
        drop(held);
        assert_eq!((fs::read(&p).unwrap(), fs::read_dir(&d).unwrap().count()), (b"two".to_vec(), 1));
        let _ = fs::remove_dir_all(&d);
    }
    /// What the flush costs: `cargo test --release write_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn write_cost() {
        let d = std::env::temp_dir().join(format!("catz-write-cost-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        for kb in [1usize, 800, 8000] {
            let (p, data) = (d.join("a"), vec![b'x'; kb << 10]);
            let t = std::time::Instant::now();
            for _ in 0..20 { write_atomic(&p, &data).unwrap(); }
            println!("{kb} KB: {:?} a write", t.elapsed() / 20);
        }
        let _ = fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
pub(crate) mod tests_pipe {
    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};
    thread_local! {
        /// The commands of this test are first read long after they are gone, as on a PC too busy to get to it.
        pub static LATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The output of this test's commands can't be read.
        pub static UNREADABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    /// Stands in for the user's browser in `run_own`, in a test's own process. All its processes count as seen.
    pub static WEB: OnceLock<PathBuf> = OnceLock::new();
    fn cmd(line: &str) -> Command {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd.exe");
        c.raw_arg(format!("/S /C \"{line}\"")).creation_flags(CREATE_NO_WINDOW);
        c
    }

    #[test]
    fn output_read_late_is_still_whole() {
        LATE.set(true);
        let r = run_timeout(cmd("echo the answer& echo a word on stderr 1>&2"), None, 600);
        LATE.set(false);
        let (ok, out, err) = r.unwrap();
        assert!(ok && out == b"the answer\r\n" && err.starts_with(b"a word on stderr"), "{ok} {:?} {:?}", String::from_utf8_lossy(&out), String::from_utf8_lossy(&err));
    }

    #[test]
    fn output_that_is_cut_is_no_success() {
        UNREADABLE.set(true);
        let r = run_timeout(cmd("echo the answer"), None, 600);
        UNREADABLE.set(false);
        assert_eq!(r.unwrap(), (false, vec![], CUT_SHORT.to_vec()));
    }

    #[test]
    fn long_output_comes_whole_and_in_order() {
        let f = std::env::temp_dir().join(format!("catz-long-{}.txt", std::process::id()));
        let text: String = (0..300_000).map(|i| format!("{i}\r\n")).collect(); // ~2.3 MB, many times what a pipe holds
        fs::write(&f, &text).unwrap();
        let (ok, out, _) = run_timeout(cmd(&format!("type \"{}\"", f.display())), None, 600).unwrap();
        let _ = fs::remove_file(&f);
        assert!(ok && out == text.as_bytes(), "{ok}, {} of {} bytes", out.len(), text.len());
    }

    /// A command that never reads what it is given (more than the pipe holds) is stopped at its limit like any other.
    #[test]
    fn a_command_that_never_reads_its_stdin_is_stopped() {
        // (ping itself, not through cmd: only the process started here is stopped. It ends by itself after five minutes: a write that waited for it comes back then, also as "timed out", so the time counts.)
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("ping.exe");
        c.args(["-n", "300", "127.0.0.1"]).creation_flags(CREATE_NO_WINDOW);
        let t = Instant::now();
        let (ok, _, err) = run_timeout(c, Some("x".repeat(1 << 20)), 2).unwrap();
        let took = t.elapsed();
        assert!(!ok && err == b"timed out", "{ok} {:?}", String::from_utf8_lossy(&err));
        assert!(took >= Duration::from_secs(2) && took < Duration::from_secs(150), "{took:?}");
    }

    /// Stdin arrives whole and ends, a short one and one so long that the command answers before it has read it all.
    #[test]
    fn a_command_gets_all_of_its_stdin() {
        for lines in [1, 150_000] {
            let text: String = (0..lines).map(|i| format!("{i}\r\n")).collect();
            let (ok, out, _) = run_timeout(cmd("findstr ."), Some(text.clone()), 600).unwrap();
            assert!(ok && out == text.as_bytes(), "{ok}, {} of {} bytes", out.len(), text.len());
        }
    }

    #[test]
    fn a_wait_ends_at_its_limit() {
        let mut c = cmd("ping -n 600 127.0.0.1 > nul").spawn().unwrap();
        let all = Family::of(&c).unwrap();
        let t = Instant::now();
        assert!(!wait_at_most(&mut c, Duration::from_millis(300)) && t.elapsed() >= Duration::from_millis(300));
        c.kill().unwrap();
        assert!(wait_at_most(&mut c, Duration::from_secs(120)));
        assert!(all.end(Duration::from_secs(120)), "its ping, which would keep the output of `cargo test | ...` open for ten minutes");
    }

    /// A folder of its own with copies of `cmd` at these places, that stand in for programs which start others.
    fn stand_ins(tag: &str, at: &[&str]) -> (PathBuf, Vec<PathBuf>) {
        let dir = std::env::temp_dir().join(format!("catz-{tag}-{}", new_uuid()));
        let all: Vec<PathBuf> = at.iter().map(|p| dir.join(p)).collect();
        for p in &all { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::copy(std::env::var("ComSpec").unwrap(), p).unwrap(); }
        (dir, all)
    }
    /// (Windows can hold on to a program's file for a moment after its last process is gone.)
    fn clear(dir: &Path) { for _ in 0..100 { if fs::remove_dir_all(dir).is_ok() { return; } std::thread::sleep(Duration::from_millis(50)); } }
    const PING: &str = "ping -n 600 127.0.0.1 > nul";
    /// Starts a stand-in for a browser, `web`, and is gone (as `cmd` runs it; a command line with it goes through `with_web`). It gets a hidden console of its
    /// own: a real one has none. On the console of the command that is stopped it ended with that (0xc0000142) when it was still starting, on a busy PC.
    fn opens() -> String { format!("\"{}\" --exact util::tests_pipe::opens_a_browser --ignored > nul", std::env::current_exe().unwrap().display()) }
    fn with_web(line: &str, web: &Path) -> Command { let mut c = cmd(line); c.env("CATZ_WEB", web); c }
    fn runs(m: &Member, exe: &str) -> bool { m.handle.as_ref().and_then(image_of).is_some_and(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(exe))) }
    /// Wait until `n` of them run `exe`.
    fn until_run(all: &Family, exe: &str, n: usize) {
        let t = Instant::now();
        while all.members(None).unwrap().iter().filter(|m| runs(m, exe)).count() != n { assert!(t.elapsed() < Duration::from_secs(120), "{exe}"); std::thread::sleep(Duration::from_millis(50)); }
    }

    /// Stopped from the top: also what lost its parent goes, but not the browser a sign-in opened, nor what that one started. The same browser without
    /// a window goes: a hook runs its tests in it.
    #[test]
    fn a_stopped_command_leaves_the_browser_open() {
        assert!(browser().is_none_or(|b| b.is_absolute()), "{:?}", browser());
        let (dir, web) = stand_ins("browser", &["browser.exe"]);
        let mut c = with_web(&format!("{0}& {0}& cmd /c start /b {PING}& {PING}", opens()), &web[0]).spawn().unwrap();
        let all = Family::of(&c).unwrap();
        until_run(&all, "ping.exe", 4);
        let seen = all.members(None).unwrap().iter().find(|m| runs(m, "browser.exe")).unwrap().pid;
        let keep = Browser { exe: web[0].clone(), shown: &|| Some([seen].into()), grace: Duration::ZERO };
        assert!(all.end_from_the_top(&mut c, Duration::from_secs(120), Some(&keep)));
        let left = all.members(Some(&keep)).unwrap();
        let of = |exe: &str| left.iter().filter(|m| runs(m, exe)).map(|m| (m.pid == seen, m.parent == seen)).collect::<Vec<_>>();
        assert_eq!((of("browser.exe"), of("ping.exe"), left.iter().all(|m| m.kept)), (vec![(true, false)], vec![(false, true)], true));
        assert!(all.end(Duration::from_secs(120)));
        clear(&dir);
    }

    /// The browser is one that a launcher started which is gone by now (`opens`). And one that has only just started gets a moment to show its window.
    #[test]
    fn a_stopped_command_leaves_a_launched_browser_open() {
        for (shows, grace, most) in [(true, 100, 120), (false, 3, 120), (false, 100, 10)] {
            let (dir, web) = stand_ins("launched", &["launcher.exe", "58.0.3135.65/opera.exe"]);
            let mut c = with_web(&format!("{}& {PING}", opens()), &web[1]).spawn().unwrap();
            let all = Family::of(&c).unwrap();
            until_run(&all, "ping.exe", 2);
            let web_pid = all.members(None).unwrap().iter().find(|m| runs(m, "opera.exe")).unwrap().pid;
            let looks = std::cell::Cell::new(0);
            // (Its window comes late, or never.)
            let shown = || { looks.set(looks.get() + 1); Some(if shows && looks.get() > 5 { [web_pid].into() } else { Default::default() }) };
            let keep = Browser { exe: web[0].clone(), shown: &shown, grace: Duration::from_secs(grace) };
            assert!(all.end_from_the_top(&mut c, Duration::from_secs(most), Some(&keep)));
            assert!(looks.get() > 5 || !shows);
            // (At the end of its time it doesn't wait for the last ones to be gone.)
            if !shows { until_run(&all, "opera.exe", 0); until_run(&all, "ping.exe", 0); }
            let left = all.members(None).unwrap();
            assert_eq!((left.iter().filter(|m| runs(m, "opera.exe")).count(), left.iter().filter(|m| runs(m, "ping.exe")).count()), if shows { (1, 1) } else { (0, 0) });
            assert!(all.end(Duration::from_secs(120)));
            clear(&dir);
        }
    }

    /// One that Windows won't open: the others end as ever, and the browser stays, also when that one won't go (then the stop says so). Without a browser
    /// the job ends it.
    #[test]
    fn a_process_that_cant_be_opened_does_not_take_the_browser_along() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::{Security::*, System::Threading::OpenProcess};
        const WRITE_DAC: u32 = 0x40000;
        // Nobody may do anything with it from here on.
        let bar = |pid: u32| unsafe {
            let h = OwnedHandle::from_raw_handle(OpenProcess(WRITE_DAC, 0, pid));
            let (mut acl, mut sd): (ACL, SECURITY_DESCRIPTOR) = (std::mem::zeroed(), std::mem::zeroed());
            let p = &mut sd as *mut _ as PSECURITY_DESCRIPTOR;
            assert!(InitializeAcl(&mut acl, std::mem::size_of::<ACL>() as u32, 2) != 0 && InitializeSecurityDescriptor(p, 1) != 0 && SetSecurityDescriptorDacl(p, 1, &acl, 0) != 0);
            assert!(SetKernelObjectSecurity(h.as_raw_handle(), DACL_SECURITY_INFORMATION, p) != 0);
        };
        for (web_there, barred, goes) in [(true, "barred.exe", true), (true, "ping.exe", false), (false, "ping.exe", true)] {
            let (dir, web) = stand_ins("barred", &["browser.exe", "barred.exe"]);
            let first = if web_there { format!("{}& ", opens()) } else { String::new() };
            let mut c = with_web(&format!("{first}start /b {} /c {PING}& {PING}", web[1].display()), &web[0]).spawn().unwrap();
            let all = Family::of(&c).unwrap();
            until_run(&all, "ping.exe", 2 + web_there as usize);
            let now = all.members(None).unwrap();
            let shell = now.iter().find(|m| runs(m, "barred.exe")).unwrap().pid;
            let pid = if barred == "ping.exe" { now.iter().find(|m| runs(m, barred) && m.parent == shell).unwrap().pid } else { shell };
            drop(now);
            bar(pid);
            assert!(all.members(None).unwrap().iter().any(|m| m.pid == pid && !m.can_end), "it can still be opened");
            let keep = Browser { exe: web[0].clone(), shown: &|| None, grace: Duration::ZERO };
            // (`cmd` ends by itself when its ping is gone. A ping goes on.)
            assert_eq!(all.end_from_the_top(&mut c, Duration::from_secs(if goes { 120 } else { 5 }), Some(&keep)), goes);
            let left = all.members(None).unwrap();
            assert_eq!(left.iter().any(|m| m.pid == pid && !m.can_end), !goes);
            assert_eq!((left.iter().filter(|m| runs(m, "browser.exe")).count(), left.iter().filter(|m| runs(m, "ping.exe")).count()), if web_there { (1, 1) } else { (0, 0) });
            assert!(all.end(Duration::from_secs(120)));
            clear(&dir);
        }
    }

    /// A push or a fetch opens a browser, and the app ends: by quitting, by a crash, or once the push is over. Whose processes live on then. The app and the
    /// browser are stand-ins, git and its hook are real.
    #[test]
    fn a_sign_ins_browser_outlives_the_app() {
        use std::os::windows::process::CommandExt;
        let web = &["browser.exe", "ping.exe"][..];
        // (A crash during the push takes the browser along: `run_own` says why. "left": the hook leaves something else running. "slow": a fetch whose time was up before the end of the sign-in: its git goes on until the app quits.)
        let one = |how: &str, lives: &[&str]| {
            let (home, exe) = stand_ins(&format!("quit-{how}"), &["browser.exe"]);
            let me = std::env::current_exe().unwrap();
            // (The git in the PATH as the app gets it.)
            let git = crate::git::through_wrapper(crate::git::program);
            let path = std::env::join_paths(git.parent().map(Path::to_path_buf).into_iter().chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
            // (Into a file: the browser holds it open.)
            let log = fs::File::create(home.join("log")).unwrap();
            let mut app = Command::new(&me).args(["--exact", "util::tests_pipe::an_app_that_ends", "--ignored", "--nocapture"]).env("PATH", path)
                .env("CATZ_TEST_HOME", &home).env("USERPROFILE", &home).env_remove("CATZ_TEST_COPY").env("CLAUDE_BIN", home.join("no-claude.exe")).env("CATZ_END", how).env("CATZ_ME", &me).env("CATZ_WEB", &exe[0])
                .stdin(std::process::Stdio::null()).stdout(log.try_clone().unwrap()).stderr(log).creation_flags(CREATE_NO_WINDOW).spawn().unwrap();
            let all = Family::of(&app).unwrap();
            let ended = wait_at_most(&mut app, Duration::from_secs(300));
            let said = fs::read_to_string(home.join("log")).unwrap();
            let live = || { let mut v: Vec<String> = all.members(None).unwrap().iter().filter_map(|m| Some(image_of(m.handle.as_ref()?)?.file_name()?.to_string_lossy().to_lowercase())).filter(|n| n != "conhost.exe").collect(); v.sort(); v };
            let t = Instant::now();
            while ended && live() != lives && t.elapsed() < Duration::from_secs(20) { std::thread::sleep(Duration::from_millis(50)); }
            std::thread::sleep(Duration::from_secs(1));
            let left = live();
            let base = fs::read_to_string(home.join("base")).map(PathBuf::from);
            if ended && ["quit", "crash"].contains(&how) { let base = base.as_ref().unwrap(); crate::git::tests::never_went_out(base, &base.join("one")); }
            assert!(all.end(Duration::from_secs(120)));
            if let Ok(b) = base { clear(&b); }
            clear(&home);
            assert!(ended && said.contains("the app ends"), "{how}: {said}");
            assert_eq!(left, lives, "{how}: {said}");
        };
        std::thread::scope(|s| for (how, lives) in [("quit", web), ("fetch", web), ("slow", web), ("over", web), ("crash", &[]), ("left", &[])] { s.spawn(move || one(how, lives)); });
    }
    #[test]
    #[ignore = "started by a_sign_ins_browser_outlives_the_app, with a home of its own"]
    fn an_app_that_ends() {
        use crate::backend::{Backend, GitOp};
        let (Some(home), Ok(how)) = (crate::ui::own_home(), std::env::var("CATZ_END")) else { return };
        WEB.set(std::env::var_os("CATZ_WEB").unwrap().into()).unwrap();
        let b = Backend::new(std::sync::Arc::new(|| {}));
        let (base, dir, d) = crate::git::tests::slow_push_repo(&format!("end-{how}"));
        fs::write(home.join("base"), base.to_string_lossy().as_bytes()).unwrap();
        let (hook, opens) = (dir.join(".git/hooks/pre-push"), "\"$CATZ_ME\" --exact util::tests_pipe::opens_a_browser --ignored");
        let slow = fs::read_to_string(&hook).unwrap();
        fs::write(&hook, match how.as_str() { "over" => format!("#!/bin/sh\n{opens}\nexit 0\n"), "left" => "#!/bin/sh\nping -n 600 127.0.0.1 > /dev/null 2>&1 &\nexit 0\n".into(), _ => slow.replacen('\n', &format!("\n{opens}\n"), 1) }).unwrap();
        if ["fetch", "slow"].contains(&how.as_str()) {
            let ssh = format!("{opens}; echo x > '{}'; sleep 60; false", dir.join(".git/looking").to_string_lossy().replace('\\', "/"));
            for (k, v) in [("remote.origin.url", "ssh://example.invalid/x"), ("core.sshCommand", &ssh)] { assert!(Command::new("git").args(["-C", &d, "config", k, v]).status().unwrap().success()); }
        }
        if how == "slow" {
            let mut c = Command::new("git"); c.args(["-C", &d, "fetch"]);
            assert_eq!(run_own(c, None, 3).unwrap(), (false, vec![], b"timed out".to_vec()));
        } else { b.git_run(&d, if how == "fetch" { GitOp::Fetch } else { GitOp::Push }); }
        if ["over", "left"].contains(&how.as_str()) { while b.git_busy(&d).is_some() { std::thread::sleep(Duration::from_millis(20)); } } else { crate::git::tests::in_the_hook(&dir); }
        println!("{:?}", b.toasts.lock().unwrap().iter().map(|t| t.text.clone()).collect::<Vec<_>>());
        if ["quit", "fetch", "slow"].contains(&how.as_str()) { let t = Instant::now(); b.shutdown(false); println!("shut down in {:?}", t.elapsed()); }
        println!("the app ends");
        std::process::exit(0);
    }
    /// See `opens`.
    #[test]
    #[ignore = "started by the commands of other tests"]
    fn opens_a_browser() {
        use std::os::windows::process::CommandExt;
        let Some(web) = std::env::var_os("CATZ_WEB") else { return };
        Command::new(web).raw_arg(format!("/c {PING}")).creation_flags(CREATE_NO_WINDOW).spawn().unwrap();
    }

    /// What is spared, told from numbers, times and windows alone.
    #[test]
    fn a_browser_is_told_by_its_windows_and_its_real_children() {
        let m = |pid, parent, born, web| Member { pid, parent, born: Some(born), handle: None, can_end: true, web, kept: false, young: false };
        let spared = |mut all: Vec<Member>, seen: Option<Vec<u32>>, grace: u64| {
            real_parents(&mut all);
            Browser { exe: "C:/b.exe".into(), shown: &|| seen.clone().map(|s| s.into_iter().collect()), grace: Duration::from_secs(grace) }.spare(&mut all);
            all.iter().filter(|m| m.kept).map(|m| (m.pid, m.young)).collect::<Vec<_>>()
        };
        // 1 = git, 2 = a browser, 3 = what it started (the window is that one's), 4 = older than 2, so the child of an earlier 2, 5 = its child.
        let all = || vec![m(1, 0, 10, false), m(2, 1, 50, true), m(3, 2, 60, true), m(4, 2, 40, false), m(5, 4, 70, false)];
        assert_eq!(spared(all(), Some(vec![3]), 0), [(2, false), (3, false)]);
        assert_eq!(spared(all(), Some(vec![1, 4, 5, 99]), 0), []);
        assert_eq!(spared(all(), None, 0), [(2, false), (3, false)], "Windows doesn't say");
        assert_eq!(spared(all(), Some(vec![]), 1 << 40), [(2, true), (3, true)], "it only just started");
        // Two that go round in a circle (their times aren't known) end the look too.
        let round = |pid, parent| Member { born: None, ..m(pid, parent, 0, true) };
        assert_eq!(spared(vec![round(7, 8), round(8, 7)], Some(vec![]), 0).len(), 2);

        let is = |exe: &str, image: &str| Browser { exe: exe.into(), shown: &|| None, grace: Duration::ZERO }.is(Path::new(image));
        assert!(is(r"C:\Apps\Web\web.exe", r"c:\apps\web\WEB.exe") && is(r"C:\Apps\Opera\launcher.exe", r"C:\Apps\Opera\58.0.3135.65\opera.exe"));
        for other in [r"C:\Windows\System32\cmd.exe", r"C:\Windows\System32\1033\x.exe", r"C:\Windows\System32\a\1.0\x.exe", r"C:\1.0\x.exe"] { assert!(!is(r"C:\Windows\System32\launch.exe", other), "{other}"); }
    }

    /// (The window is one of a pixel, far off the screen, and never active.)
    #[test]
    fn a_visible_window_is_seen() {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let (class, me): (Vec<u16>, u32) = ("STATIC\0".encode_utf16().collect(), std::process::id());
        let null = std::ptr::null_mut();
        let w = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), std::ptr::null(), WS_POPUP, -32000, -32000, 1, 1, null, null, null, std::ptr::null()) };
        assert!(!w.is_null());
        let hidden = shown().unwrap().contains(&me);
        unsafe { ShowWindow(w, SW_SHOWNOACTIVATE); }
        let there = shown().unwrap().contains(&me);
        unsafe { DestroyWindow(w); }
        assert_eq!((hidden, there), (false, true));
    }

    /// What a command leaves running with its pipes open neither holds up the answer nor spoils it.
    #[test]
    fn a_process_left_behind_does_not_hold_the_answer_up() {
        // (It goes on for ten minutes, or until the file is gone: it holds the output of the test run open too.)
        let f = std::env::temp_dir().join(format!("catz-left-{}.txt", new_uuid()));
        fs::write(&f, "").unwrap();
        let t = Instant::now();
        let (ok, out, _) = run_timeout(cmd(&format!("echo the answer& start /b cmd /c for /l %i in (1,1,600) do @if exist {} ping -n 2 127.0.0.1", f.display())), None, 900).unwrap();
        let took = t.elapsed();
        let _ = fs::remove_file(&f);
        assert!(ok && out.starts_with(b"the answer\r\n"), "{ok} {:?}", String::from_utf8_lossy(&out));
        assert!(took < Duration::from_secs(300), "{took:?}");
    }
}

#[cfg(test)]
mod git_branch_tests {
    use super::*;
    /// `//./C:/x` is opened as a device path, as `//host/share` is as a network path: neither is on this PC's drives by name.
    #[test]
    fn a_git_file_is_followed_on_the_drives_only() {
        let d = std::env::temp_dir().join(format!("catz-gitfile-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for p in ["main/.git/worktrees/x", "wt/sub"] { fs::create_dir_all(d.join(p)).unwrap(); }
        let git_dir = d.join("main/.git/worktrees/x");
        fs::write(git_dir.join("HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        let full = git_dir.to_string_lossy().replace('\\', "/");
        let branch = |to: &str| { fs::write(d.join("wt/.git"), format!("gitdir: {to}\n")).unwrap(); git_branch(&d.join("wt/sub").to_string_lossy()) };
        for to in [full.as_str(), &full.replace('/', "\\"), "../main/.git/worktrees/x", &format!(r"\\?\{}", full.replace('/', "\\"))] { assert_eq!(branch(to).as_deref(), Some("feat/x"), "{to}"); }
        assert!(fs::read_to_string(format!("//./{full}/HEAD")).is_ok(), "Windows opens it");
        assert_eq!(branch(&format!("//./{full}")), None);
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    fn a_git_file_is_not_followed_to_another_host() {
        let to = |d: &str, p: &str| git_file_dir(Path::new(d), &format!("gitdir: {p}\n")).map(|p| p.join("HEAD").to_string_lossy().replace('\\', "/"));
        for p in ["//host/share/x", r"\\host\share\x", r"/\host/share", r"\\?\UNC\host\share\x", "//?/UNC/host/share/x", "//./UNC/host/share/x", r"\\.\UNC\host\share", r"\\?\GLOBALROOT\Device\Mup\host\share", "//host@80/share", r"\??\UNC\host\share", "/??/UNC/host/share"] {
            for d in [r"C:\p", "C:/p", r"\\?\C:\p", r"\\nas\work\p", "//nas/work/p", r"\\?\UNC\nas\work\p", r"\\host\other\p"] { assert_eq!(to(d, p), None, "{p} from {d}"); }
        }
        // Not a share to Rust: it stays on the drive, or isn't followed.
        for p in ["//host", "///host/share", "/x"] { for d in ["C:/p", "//nas/work/p"] { if let Some(t) = to(d, p) { assert!(t.starts_with("C:") || t.starts_with("//nas/work/"), "{p} from {d}: {t}"); } } }
        // The folder is on that share itself, by any of its names.
        for (d, p) in [("//nas/work/p", r"\\NAS\Work\main\.git\worktrees\p"), (r"\\nas\work\p", "//nas/work/main/.git/worktrees/p"), (r"\\?\UNC\nas\work\p", "//nas/work/main/.git/worktrees/p"), ("//nas/work/p", "../main/.git/worktrees/p"), ("//nas/work/p", "D:/main/.git/worktrees/p"), ("C:/p", "../main/.git/worktrees/p")] { assert!(to(d, p).is_some_and(|t| t.to_lowercase().ends_with("main/.git/worktrees/p/head")), "{p} from {d}"); }
    }
}

#[cfg(test)]
mod default_model_tests {
    use super::*;
    #[test]
    fn default_label_follows_local_then_project_settings() {
        let d = std::env::temp_dir().join(format!("catz-dm-{}", std::process::id()));
        let c = d.join(".claude");
        fs::create_dir_all(&c).unwrap();
        let p = d.to_string_lossy().to_string();
        fs::write(c.join("settings.json"), r#"{"model":"haiku"}"#).unwrap();
        assert_eq!(default_model_label(&p), "Default (Haiku)");
        let d2 = d.join("b"); fs::create_dir_all(d2.join(".claude")).unwrap();
        let p2 = d2.to_string_lossy().to_string();
        fs::write(d2.join(".claude").join("settings.json"), r#"{"model":"haiku"}"#).unwrap();
        fs::write(d2.join(".claude").join("settings.local.json"), r#"{"model":"opus"}"#).unwrap();
        assert_eq!(default_model_label(&p2), "Default (Opus)");
        let _ = fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod perm_text_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn permission_card_names_the_target() {
        let t = |tool: &str, input: Value| perm_text(tool, &input, &describe_tool(tool, &input));
        let long = "x".repeat(4000);
        let (main, d) = t("mcp__fs__write_file", json!({ "content": long, "path": "C:/secret/key.txt" }));
        assert_eq!(main, "write_file");
        assert!(d.starts_with("path: C:/secret/key.txt\ncontent: xxx"), "the path is above the long text: {d}");
        assert_eq!(t("mcp__ssh__run", json!({ "command": "reboot", "host": "nas", "force": true })), ("reboot".into(), "force: true\nhost: nas".into()));
        assert!(t("NotebookEdit", json!({ "new_source": long, "notebook_path": "a.ipynb" })).1.starts_with("notebook_path: a.ipynb"));
        assert_eq!(t("Bash", json!({ "command": "ls", "description": "List", "timeout": 5 })), ("ls".into(), String::new()));
        assert_eq!(t("Bash", json!({ "command": "ls", "dangerouslyDisableSandbox": true })).1, "Runs outside the sandbox");
        assert_eq!(t("Write", json!({ "file_path": "a.rs", "content": "hi" })), ("Write: a.rs".into(), "hi".into()));
        let deep = format!("C:/{}/end.rs", "d".repeat(200));
        assert_eq!(t("Edit", json!({ "file_path": deep, "old_string": "a", "new_string": "b" })).1, format!("{deep}\nb"));
    }
    #[test]
    fn row_text_is_whole_or_says_it_is_not() {
        let t = |tool: &str, input: Value| ask_text(tool, &input, &describe_tool(tool, &input));
        assert_eq!(t("Edit", json!({ "file_path": "a.rs", "new_string": "b" })), "Edit: a.rs");
        let deep = format!("C:/{}/end.rs", "d".repeat(200));
        let e = t("Edit", json!({ "file_path": deep, "new_string": "b" }));
        assert!(e.ends_with("/end.rs") && !ask_row(&e).1, "a long path is whole in the text and too long for a row: {e}");
        assert_eq!(ask_row("reboot\nhost: nas"), ("reboot\nhost: nas".into(), true));
        assert_eq!(ask_row("a\nb\nc\nd"), ("a\nb\nc …".into(), false));
        assert!(ask_row(&"x".repeat(150)).1 && !ask_row(&"x".repeat(151)).1);
    }
}
