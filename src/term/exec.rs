//! Run one command in a live terminal and know when it ended (board step 84). No egui; pure parts are unit-tested, the real shells in `--term-selftest`.
//!
//! `Exec::run(command, timeout)` types the command into a `Session` that has a shell at its prompt, then reads the output back from the
//! terminal itself (a private `vt100` parser fed from `Session::tap`, so the UI's scroll position, the 5000-line scrollback and wrapped
//! rows don't matter) until an end marker with a random nonce and the exit code shows up.
//!
//! Which shell, fixed here (`pick_shell`): Git Bash (`bash --login -i`, `CHERE_INVOKING=1` so it stays in the cwd) when installed, because that
//! is the syntax Claude writes; else pwsh, Windows PowerShell, cmd, the same order as `backend/terms.rs` `shell_cmdline`.
//!
//! The typed text (`wire`), one logical line per Enter, the marker is the LAST thing on it and is built so the shell's echo of it never matches
//! `@@<nonce>:<digits>@@`; the printed marker does (the echo shows `%s %d` / `$__ce` / `%^errorlevel%`, the printed one shows the number):
//! - bash: `CMD; printf '@@%s:%d@@\n' NONCE "$?"`. A command that ends in `&` is joined with a space, one that is multi-line or contains `#`
//!   goes in a group (`{ CMD` / `}; printf ...`) so a trailing comment can't swallow the marker. Tabs are typed as Ctrl+V Tab (no completion),
//!   Ctrl+E Ctrl+U first clears a half-typed line, `set +H` (no `!` history expansion) is typed once before the first command.
//! - PowerShell: `CMD; $__cz=$?; $__ce=if($__cz){0}elseif($LASTEXITCODE){$LASTEXITCODE}else{1}; $global:LASTEXITCODE=$null; "@@NONCE:$__ce@@"`;
//!   multi-line or `#`: `. {` / `CMD` / `}; ...`.
//! - cmd: `CMD & call echo @@NONCE:%^errorlevel%@@` (`%^errorlevel%` survives the first expansion, `call` expands it after CMD ran). Single line only.
//!
//! The output is every logical line after the echo of the typed text and before the marker (text before the marker on its own line counts, so
//! output without a final newline works), trimmed, capped from the front at `MAX_OUTPUT_CHARS`. Exit code is the marker's number.
//! Known limits (say so in reports): a command that reads stdin eats nothing of the marker (it is on the same line) but blocks until the user
//! or `interrupt` answers; a syntax error or Ctrl+C aborts the whole typed line so no marker is printed: `Finished { exit: None }` is returned
//! when the shell's prompt is back (see `prompt_back`), else the command shows as still running until the timeout; a command that prints its own
//! marker needs the random nonce, which only the typed echo contains. Tabs become spaces for PowerShell and cmd (they would complete); the watch
//! parser stays attached until the command ended, so a command that timed out keeps one extra parse of the terminal's output until `busy()`,
//! `run` or `interrupt` notices it ended. `interrupt` sends Ctrl+C even when nothing of ours is running (it also clears a half-typed line).
//! A Ctrl+C makes the terminal throw away input the shell hasn't read, and Git Bash needs about half a second for one typed line (more on a busy
//! PC): `interrupt` first waits until the typed line was taken in (else bash loses its Enter and hangs without a prompt) and the command had
//! time to start (else bash loses the Ctrl+C), and the next command is typed only when the shell has answered the Ctrl+C (else that command is what gets lost).
use super::{nz, Session, Tap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Most characters of output returned; more is cut from the front (the tail is what shows how it ended).
pub const MAX_OUTPUT_CHARS: usize = 30_000;
/// Rows the private parser keeps. More output than this loses its start (reported as `cut`).
const WATCH_ROWS: usize = 4000;
/// How long the terminal must be silent before "the prompt is back" counts.
const PROMPT_QUIET: Duration = Duration::from_millis(600);
/// How long the very first command (the readiness check) may take: Git Bash's login scripts and PowerShell's start are slow.
const READY_TIMEOUT: Duration = Duration::from_secs(25);
const POLL: Duration = Duration::from_millis(15);
/// Output must have been silent this long before a command is typed.
const SETTLE: Duration = Duration::from_millis(80);
/// How long the shell gets to start a silent program after it read the line: Git Bash loses a Ctrl+C that comes in between.
const STARTING: Duration = Duration::from_millis(500);
/// The most `interrupt` waits for the shell to take in the typed line: a PC that stalls can need seconds for it.
const ECHO_WAIT: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 10 });
/// The most `interrupt` waits for the command to start after that, and the next command for the shell's answer to a Ctrl+C.
const CTRL_C_WAIT: Duration = Duration::from_secs(3);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

// ---------------------------------------------------------------- shells

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell { Bash, PowerShell, Cmd }

impl Shell {
    /// The shell a pty command line starts (`"C:\Program Files\Git\bin\bash.exe" --login -i` is Bash). None = not one of the three.
    pub fn from_cmdline(cmdline: &str) -> Option<Shell> {
        let c = cmdline.trim_start();
        let prog = if let Some(r) = c.strip_prefix('"') { r.split('"').next().unwrap_or("") } else { c.split_whitespace().next().unwrap_or("") };
        let stem = std::path::Path::new(prog).file_stem()?.to_string_lossy().to_ascii_lowercase();
        match stem.as_str() { "bash" | "sh" => Some(Shell::Bash), "pwsh" | "powershell" => Some(Shell::PowerShell), "cmd" => Some(Shell::Cmd), _ => None }
    }
}

/// What to start for a terminal that runs commands for a chat.
#[derive(Clone, Debug)]
pub struct ShellSpec { pub shell: Shell, pub cmdline: String, pub env: Vec<(String, String)> }

fn find_on_path(name: &str) -> Option<PathBuf> { std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file()) }

/// Git for Windows' bash (never `C:\Windows\System32\bash.exe`, that is WSL).
pub fn git_bash() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = Vec::new();
    for v in ["ProgramFiles", "ProgramFiles(x86)"] { if let Some(d) = std::env::var_os(v) { c.push(PathBuf::from(d).join(r"Git\bin\bash.exe")); } }
    if let Some(d) = std::env::var_os("LOCALAPPDATA") { c.push(PathBuf::from(d).join(r"Programs\Git\bin\bash.exe")); }
    if let Some(git) = find_on_path("git.exe") { // Git\cmd\git.exe or Git\mingw64\bin\git.exe
        for up in [2usize, 3] { if let Some(root) = git.ancestors().nth(up) { c.push(root.join(r"bin\bash.exe")); } }
    }
    c.into_iter().find(|p| p.is_file())
}

pub fn pick_shell() -> ShellSpec {
    if let Some(b) = git_bash() { return ShellSpec { shell: Shell::Bash, cmdline: format!("\"{}\" --login -i", b.display()), env: vec![("CHERE_INVOKING".into(), "1".into())] }; }
    let fixed = PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe");
    if let Some(p) = find_on_path("pwsh.exe").or_else(|| fixed.is_file().then_some(fixed)) { return ShellSpec { shell: Shell::PowerShell, cmdline: format!("\"{}\" -NoLogo", p.display()), env: vec![] }; }
    if let Some(p) = find_on_path("powershell.exe") { return ShellSpec { shell: Shell::PowerShell, cmdline: format!("\"{}\" -NoLogo", p.display()), env: vec![] }; }
    ShellSpec { shell: Shell::Cmd, cmdline: format!("\"{}\"", std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into())), env: vec![] }
}

// ---------------------------------------------------------------- results

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The command ended. `exit` None = no marker came but the shell's prompt is back (syntax error, Ctrl+C): the code is unknown.
    Finished { output: String, exit: Option<i32>, cut: bool },
    /// Timed out; the command is still running (`interrupt` stops it, `run` says Busy until it ended).
    Running { output: String, cut: bool },
    /// The terminal's shell exited.
    SessionEnded { output: String, cut: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExecError {
    /// A command is still running from an earlier `run` that timed out: call `interrupt` (or wait and retry).
    Busy,
    /// The terminal's shell is not running.
    Dead,
    /// The shell did not answer the first (readiness) command within `READY_TIMEOUT`.
    NotReady,
    Unsupported(String),
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecError::Busy => write!(f, "a previous command is still running in the terminal: call interrupt (Ctrl+C) first"),
            ExecError::Dead => write!(f, "the terminal's shell has exited"),
            ExecError::NotReady => write!(f, "the terminal's shell did not respond"),
            ExecError::Unsupported(s) => write!(f, "{s}"),
        }
    }
}

// ---------------------------------------------------------------- pure: wire, marker, text

/// What gets typed for one command.
#[derive(Clone, Debug)]
pub struct Wire {
    pub bytes: Vec<u8>,
    /// The typed lines, as the shell echoes them (one logical line each).
    pub lines: Vec<String>,
    /// The first typed line: what follows the prompt on the echo row.
    pub first: String,
    /// From the nonce to the end of the last typed line: this text is in the echo and never in the printed marker.
    pub tail: String,
}

/// `\r\n` -> `\n`, control characters out (a stray Ctrl+C or Esc would act on the shell), tabs kept, blank edges trimmed.
fn clean(command: &str) -> String {
    let s: String = command.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| *c == '\n' || *c == '\t' || !c.is_control()).collect();
    s.trim_matches(|c| c == '\n' || c == ' ' || c == '\t').trim_end().to_string()
}

pub fn wire(shell: Shell, command: &str, nonce: &str) -> Result<Wire, ExecError> {
    let cmd = clean(command);
    let multi = cmd.contains('\n');
    let lines: Vec<String> = match shell {
        Shell::Bash => {
            let marker = format!("printf '@@%s:%d@@\\n' {nonce} \"$?\"");
            if cmd.is_empty() { vec![marker] }
            else if !multi && !cmd.contains('#') && !cmd.ends_with(';') { // a trailing `;` may be find's `\;`: only the group below keeps it that
                let sep = if cmd.ends_with('&') && !cmd.ends_with("&&") { " " } else { "; " };
                vec![format!("{cmd}{sep}{marker}")]
            } else {
                let mut v: Vec<String> = cmd.split('\n').map(str::to_string).collect();
                v[0] = format!("{{ {}", v[0]);
                v.push(format!("}}; {marker}"));
                v
            }
        }
        Shell::PowerShell => {
            let marker = format!("$__cz=$?; $__ce=if($__cz){{0}}elseif($LASTEXITCODE){{$LASTEXITCODE}}else{{1}}; $global:LASTEXITCODE=$null; \"@@{nonce}:$__ce@@\"");
            let cmd = cmd.replace('\t', "    ");
            if cmd.is_empty() { vec![marker] }
            else if !multi && !cmd.contains('#') { vec![format!("{cmd}; {marker}")] }
            else {
                let mut v: Vec<String> = cmd.split('\n').map(str::to_string).collect();
                v[0] = format!(". {{ {}", v[0]);
                v.push(format!("}}; {marker}"));
                v
            }
        }
        Shell::Cmd => {
            if multi { return Err(ExecError::Unsupported("cmd.exe takes one line per command".into())); }
            let marker = format!("call echo @@{nonce}:%^errorlevel%@@");
            let cmd = cmd.replace('\t', " ");
            // after `if` / `for` a following `&` belongs to the statement's body (once per iteration, or not at all): parentheses end it
            let body = cmd.split(|c: char| c.is_whitespace() || "&|(".contains(c)).any(|t| t.eq_ignore_ascii_case("if") || t.eq_ignore_ascii_case("for"));
            if cmd.is_empty() { vec![marker] } else if body { vec![format!("({cmd}) & {marker}")] } else { vec![format!("{cmd} & {marker}")] }
        }
    };
    let mut bytes: Vec<u8> = Vec::new();
    if shell == Shell::Bash { bytes.extend_from_slice(b"\x05\x15"); } // Ctrl+E Ctrl+U: whatever was half typed is gone
    for l in &lines {
        for ch in l.chars() {
            if ch == '\t' && shell == Shell::Bash { bytes.push(0x16); } // Ctrl+V: a literal tab, not completion
            let mut b = [0u8; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
        }
        bytes.push(b'\r');
    }
    let last = lines.last().map(String::as_str).unwrap_or("");
    let tail = last.find(nonce).map(|i| last[i..].to_string()).unwrap_or_default();
    let first = lines.first().cloned().unwrap_or_default();
    Ok(Wire { bytes, lines, tail, first })
}

/// The printed marker `@@<nonce>:<int>@@` in `text`: (byte offset where it starts, exit code). The typed echo never matches (see module doc).
pub fn find_marker(text: &str, nonce: &str) -> Option<(usize, i32)> {
    let key = format!("@@{nonce}:");
    let mut from = 0;
    while let Some(i) = text[from..].find(&key) {
        let at = from + i;
        let rest = &text[at + key.len()..];
        let digits = rest.char_indices().take_while(|&(k, c)| c.is_ascii_digit() || (k == 0 && c == '-')).count();
        if digits > 0 && rest[digits..].starts_with("@@") { if let Ok(n) = rest[..digits].parse::<i32>() { return Some((at, n)); } }
        from = at + key.len();
    }
    None
}

/// First logical line that holds the end of the typed text: where the echo ends.
fn echo_end(lines: &[String], tail: &str) -> Option<usize> { if tail.is_empty() { None } else { lines.iter().position(|l| l.contains(tail)) } }

/// The output lines `lines[start..end]` plus `last` (text before the marker), blank edges and trailing spaces trimmed, capped from the front.
/// Returns (text, cut). A cut text starts with a note saying how much was left out.
fn build_output(lines: &[String], start: usize, end: usize, last: Option<&str>, already_cut: bool) -> (String, bool) {
    let mut v: Vec<String> = lines.get(start..end.min(lines.len())).unwrap_or(&[]).iter().map(|l| l.trim_end().to_string()).collect();
    if let Some(l) = last { if !l.trim().is_empty() { v.push(l.trim_end().to_string()); } }
    while v.last().is_some_and(|l| l.is_empty()) { v.pop(); }
    let lead = v.iter().take_while(|l| l.is_empty()).count();
    v.drain(..lead);
    let total = v.len();
    let mut chars: usize = v.iter().map(|l| l.chars().count() + 1).sum();
    let mut drop = 0;
    while chars > MAX_OUTPUT_CHARS && drop + 1 < v.len() { chars -= v[drop].chars().count() + 1; drop += 1; }
    v.drain(..drop);
    if let Some(l) = v.first_mut() { // one huge line: keep its end
        let n = l.chars().count();
        if n > MAX_OUTPUT_CHARS { *l = l.chars().skip(n - MAX_OUTPUT_CHARS).collect(); drop += 1; }
    }
    let cut = drop > 0 || already_cut;
    let mut text = v.join("\n");
    if cut { text = format!("[... earlier output not shown{}]\n{text}", if drop > 0 && !already_cut { format!(": {drop} of {total} lines") } else { String::new() }); }
    (text, cut)
}

/// Does `left` (the row up to the cursor) look like `shell`'s prompt?
fn looks_like_prompt(shell: Shell, left: &str) -> bool {
    let t = left.trim_end();
    match shell {
        Shell::Bash => false, // the prompt is user-defined: only "same as before the command" counts
        Shell::PowerShell => t.starts_with("PS ") && t.ends_with('>'),
        Shell::Cmd => { let b = t.as_bytes(); b.len() > 3 && b[0].is_ascii_alphabetic() && &t[1..3] == ":\\" && t.ends_with('>') }
    }
}

/// Is `left` (the row up to the cursor) the prompt that stood there before (`prompt`), or one that reads like it?
fn is_prompt(shell: Shell, left: &str, prompt: &str) -> bool { let l = left.trim_end(); !l.is_empty() && (l == prompt.trim_end() || looks_like_prompt(shell, l)) }

fn new_nonce() -> String {
    use std::hash::{BuildHasher, Hasher};
    static N: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher(); // random keys per process
    h.write_u64(N.fetch_add(1, Ordering::Relaxed));
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    format!("cz{:010x}", h.finish() & 0xff_ffff_ffff)
}

// ---------------------------------------------------------------- the private screen

/// A `vt100` parser that started as a copy of the session's screen and hears every byte after that. Its scrollback is ours alone.
struct Watch {
    parser: Mutex<vt100::Parser>,
    seq: AtomicU64,
    last: Mutex<Instant>,
}

struct Grab { rows: Vec<(String, bool)>, cursor_row: usize, cursor_col: usize, /** the cursor row's text left of the cursor */ left: String, first: usize, cut: bool }

struct Line { text: String, first_row: usize, last_row: usize }

/// Rows joined into logical lines: a row that wrapped continues on the next.
fn logical(rows: &[(String, bool)]) -> Vec<Line> {
    let mut v: Vec<Line> = Vec::new();
    let mut cur: Option<Line> = None;
    for (i, (t, wrapped)) in rows.iter().enumerate() {
        match cur.as_mut() { Some(l) => { l.text.push_str(t); l.last_row = i; } None => cur = Some(Line { text: t.clone(), first_row: i, last_row: i }) }
        if !*wrapped { v.extend(cur.take()); }
    }
    v.extend(cur);
    v
}

impl Watch {
    fn new(cols: u16, rows: u16, state: &[u8]) -> Arc<Watch> {
        let mut p = vt100::Parser::new(nz(rows), nz(cols), WATCH_ROWS);
        p.process(state);
        Arc::new(Watch { parser: Mutex::new(p), seq: AtomicU64::new(0), last: Mutex::new(Instant::now()) })
    }
    fn feed(&self, b: &[u8]) {
        lock(&self.parser).process(b);
        self.seq.fetch_add(1, Ordering::Relaxed);
        *lock(&self.last) = Instant::now();
    }
    fn quiet_for(&self) -> Duration { lock(&self.last).elapsed() }
    /// The session was resized: do the same here (best effort: the console repaints for the new size, bytes parsed in between use the old one).
    fn sync_size(&self, cols: u16, rows: u16) {
        let mut p = lock(&self.parser);
        let (r, c) = p.screen().size();
        if (c.get(), r.get()) != (cols, rows) { p.set_size(nz(rows), nz(cols)); }
    }
    fn screen_rows(&self) -> usize { lock(&self.parser).screen().size().0.get() as usize }
    /// Cursor row on the screen.
    fn cursor_row(&self) -> usize {
        let mut p = lock(&self.parser);
        let s = p.screen_mut();
        s.set_scrollback(0);
        s.cursor_position().0 as usize
    }
    /// The cursor row's text left of the cursor.
    fn left(&self) -> String { self.grab(0, Some(0)).left }
    /// Rows from absolute row `from` (0 = the first row after the parser started) to the bottom, or only the last `bottom` of them. If the
    /// scrollback filled up the start is gone (`cut`): you get what is left, minus the oldest screenful, which may still be what was on the
    /// screen before the command.
    fn grab(&self, from: usize, bottom: Option<usize>) -> Grab {
        let mut p = lock(&self.parser);
        let s = p.screen_mut();
        s.set_scrollback(0);
        let (r, c) = (s.size().0.get() as usize, s.size().1.get());
        let len = s.scrollback_len();
        let cut = len >= s.scrollback_capacity();
        let (crow, ccol) = s.cursor_position();
        let left: String = s.rows(0, c).nth(crow as usize).unwrap_or_default().chars().take(ccol as usize).collect();
        let total = len + r;
        let lo = if cut { r.min(total) } else { from.min(total) };
        let first = bottom.map_or(lo, |n| lo.max(total.saturating_sub(n)));
        let mut rows: Vec<(String, bool)> = Vec::new();
        let mut at = first;
        while at < total {
            let off = len.saturating_sub(at);
            s.set_scrollback(off);
            let w = len - off.min(len); // absolute row shown at the top of this window
            let texts: Vec<String> = s.rows(0, c).collect();
            for (i, t) in texts.into_iter().enumerate().skip(at - w) { rows.push((t, s.row_wrapped(i as u16))); }
            at = w + r;
        }
        s.set_scrollback(0);
        Grab { rows, cursor_row: (len + crow as usize).saturating_sub(first), cursor_col: ccol as usize, left, first, cut }
    }
}

// ---------------------------------------------------------------- one running command

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ended { Marker(i32), PromptBack }

struct Pending {
    watch: Arc<Watch>,
    _tap: Tap,
    shell: Shell,
    nonce: String,
    tail: String,
    echo_lines: usize,
    first: String,
    /// First row of the command, absolute in the watch.
    baseline: usize,
    /// The watch's change counter when `prompt_back` last looked (it looks once per quiet period).
    checked_seq: AtomicU64,
    /// The complete echo was on the screen once (the command may have cleared it since).
    echoed: AtomicBool,
    /// The row left of the cursor when the command was typed.
    prompt: String,
    /// When a Ctrl+C went out although the echo was not complete: the terminal threw the rest of the typed line away, so its end never shows.
    wiped: Mutex<Option<Instant>>,
}

struct View { lines: Vec<String>, echo_end: Option<usize>, cursor_line: usize, left: String, cursor_col: usize, cut: bool }

impl Pending {
    fn view(&self) -> View {
        let g = self.watch.grab(self.baseline, None);
        let ls = logical(&g.rows);
        let cursor_line = ls.iter().position(|l| l.first_row <= g.cursor_row && g.cursor_row <= l.last_row).unwrap_or(ls.len().saturating_sub(1));
        let lines: Vec<String> = ls.into_iter().map(|l| l.text).collect();
        let echo_end = echo_end(&lines, &self.tail);
        View { lines, echo_end, cursor_line, left: g.left, cursor_col: g.cursor_col, cut: g.cut }
    }

    /// Has it ended? Marker first (cheap: only the bottom of the screen), then "the prompt is back".
    fn poll(&self) -> Option<Ended> {
        let g = self.watch.grab(self.baseline, Some(self.watch.screen_rows() + 8));
        for l in logical(&g.rows) {
            if let Some((_, code)) = find_marker(&l.text, &self.nonce) { return Some(Ended::Marker(code)); }
            if l.text.contains(&self.tail) { self.echoed.store(true, Ordering::Relaxed); }
        }
        if let Some(at) = lock(&self.wiped).filter(|_| !self.echoed.load(Ordering::Relaxed)) {
            let quiet = self.watch.quiet_for();
            if quiet >= PROMPT_QUIET && (quiet < at.elapsed() || at.elapsed() >= CTRL_C_WAIT) && is_prompt(self.shell, &g.left, &self.prompt) { return Some(Ended::PromptBack); }
        }
        let seq = self.watch.seq.load(Ordering::Relaxed);
        if self.watch.quiet_for() >= PROMPT_QUIET && self.checked_seq.swap(seq, Ordering::Relaxed) != seq && self.prompt_back() { return Some(Ended::PromptBack); }
        None
    }

    /// The echo is complete, the cursor sits below it on a row that reads like the prompt did in front of the typed text, and nothing has moved
    /// for a while: the shell is back at its prompt without having printed the marker (the typed line was aborted).
    fn prompt_back(&self) -> bool {
        let v = self.view();
        let Some(e) = v.echo_end else { return false };
        if v.cursor_line <= e { return false; }
        let Some(prompt) = v.lines.iter().take(e + 1).find_map(|l| l.find(&self.first).map(|i| l[..i].trim_end().to_string())) else { return false };
        let (left, n) = (v.left.trim_end(), prompt.chars().count());
        let same = !prompt.is_empty() && left == prompt && v.cursor_col >= n && v.cursor_col <= n + 2;
        same || (!left.is_empty() && v.cursor_col <= left.chars().count() + 2 && looks_like_prompt(self.shell, left))
    }

    /// Does the command run? The echo is complete and the cursor has left it (the shell read the Enter), and there is output, or `STARTING` went by.
    fn started(&self) -> bool {
        let v = self.view();
        let Some(e) = v.echo_end else { // the command scrolled it away, or cleared the screen: maybe before `poll` saw it, then the prompt it was typed at is gone too
            let sign: String = self.prompt.chars().take(2).collect(); // not all of it: it may end in half-typed text that is gone now
            if !sign.trim().is_empty() && v.lines.first().is_some_and(|l| !l.starts_with(sign.trim_end())) { self.echoed.store(true, Ordering::Relaxed); }
            return v.cut || self.echoed.load(Ordering::Relaxed);
        };
        self.echoed.store(true, Ordering::Relaxed);
        v.cursor_line > e && (self.watch.quiet_for() >= STARTING || v.lines[e + 1..].iter().any(|l| !l.trim().is_empty()))
    }

    /// Output so far (no end seen): everything after the echo.
    fn partial(&self) -> (String, bool) {
        let v = self.view();
        match v.echo_end { Some(e) => build_output(&v.lines, e + 1, v.lines.len(), None, v.cut), None => (String::new(), v.cut) }
    }

    fn finish(&self, how: Ended) -> Outcome {
        let v = self.view();
        let start = v.echo_end.unwrap_or(self.echo_lines.saturating_sub(1).min(v.lines.len().saturating_sub(1))) + 1;
        match how {
            Ended::Marker(code) => {
                let hit = v.lines.iter().enumerate().skip(start).find_map(|(i, l)| find_marker(l, &self.nonce).map(|(at, _)| (i, at)));
                let (output, cut) = match hit {
                    Some((i, at)) => build_output(&v.lines, start, i, Some(&v.lines[i][..at]), v.cut),
                    None => build_output(&v.lines, start, v.lines.len(), None, v.cut), // marker seen a moment ago, then scrolled: best effort
                };
                Outcome::Finished { output, exit: Some(code), cut }
            }
            Ended::PromptBack if v.echo_end.is_none() && !self.echoed.load(Ordering::Relaxed) => Outcome::Finished { output: String::new(), exit: None, cut: false }, // wiped before it ran
            Ended::PromptBack => {
                let (output, cut) = build_output(&v.lines, start, v.cursor_line, None, v.cut);
                Outcome::Finished { output, exit: None, cut }
            }
        }
    }
}

// ---------------------------------------------------------------- the runner

/// Runs commands one at a time in a terminal session whose shell sits at its prompt. Cheap to share by reference; every method may be
/// called from any thread, `run` blocks for up to its timeout.
pub struct Exec {
    session: Session,
    shell: Shell,
    state: Mutex<Option<Arc<Pending>>>,
    ready: AtomicBool,
    fixed_nonce: Option<String>,
    /// When `interrupt` last sent a Ctrl+C that no command was typed after.
    ctrl_c: Mutex<Option<Instant>>,
    /// The row left of the cursor when the last command was typed: the shell's prompt.
    prompt: Mutex<String>,
}

impl Exec {
    pub fn new(session: Session, shell: Shell) -> Exec { Exec { session, shell, state: Mutex::new(None), ready: AtomicBool::new(false), fixed_nonce: None, ctrl_c: Mutex::new(None), prompt: Mutex::new(String::new()) } }

    /// Same nonce for every command (self-tests that need to print marker look-alikes). Never use it for real work.
    pub fn with_fixed_nonce(mut self, nonce: &str) -> Exec { self.fixed_nonce = Some(nonce.to_string()); self }

    pub fn shell(&self) -> Shell { self.shell }

    /// Type `command`, wait up to `timeout` for it to end. The very first call also checks that the shell answers (up to `READY_TIMEOUT`).
    pub fn run(&self, command: &str, timeout: Duration) -> Result<Outcome, ExecError> {
        self.ensure_ready()?;
        self.start(command, timeout)
    }

    /// Is an earlier command still running (it timed out and has not ended since)?
    pub fn busy(&self) -> bool {
        let mut st = lock(&self.state);
        match st.as_ref() { Some(p) if p.poll().is_none() => true, Some(_) => { *st = None; false } None => false }
    }

    /// Ctrl+C. If a command was running, wait up to `wait` for it to end and say how it went (`Running` = it did not stop); None = nothing was running.
    /// A command typed a moment ago is first left to start (up to `ECHO_WAIT` more).
    pub fn interrupt(&self, wait: Duration) -> Option<Outcome> {
        let p = lock(&self.state).clone();
        if let Some(p) = &p {
            let t = Instant::now();
            while self.session.alive() && !p.started() && t.elapsed() < if p.echoed.load(Ordering::Relaxed) { CTRL_C_WAIT } else { ECHO_WAIT } { std::thread::sleep(POLL); }
            if !p.echoed.load(Ordering::Relaxed) { *lock(&p.wiped) = Some(Instant::now()); }
        }
        *lock(&self.ctrl_c) = Some(Instant::now());
        self.session.send(b"\x03");
        p.map(|p| self.wait(&p, Instant::now() + wait))
    }

    /// Has the shell dealt with the Ctrl+C sent at `at`: something came since, and its prompt is there or nothing more comes?
    fn answered(&self, at: Instant) -> bool {
        let idle = self.session.idle_for();
        idle < at.elapsed() && (idle >= PROMPT_QUIET || (idle >= SETTLE && self.at_prompt()))
    }

    /// Does the cursor's row read like the prompt the last command was typed at?
    fn at_prompt(&self) -> bool {
        let (_tap, watch) = self.session.tap(|state, cols, rows| (Arc::new(|_: &[u8]| {}) as super::TapFn, Watch::new(cols, rows, state)));
        is_prompt(self.shell, &watch.left(), &lock(&self.prompt))
    }

    fn ensure_ready(&self) -> Result<(), ExecError> {
        if self.ready.load(Ordering::SeqCst) { return Ok(()); }
        let init = if self.shell == Shell::Bash { "set +H" } else { "" };
        match self.start(init, READY_TIMEOUT)? {
            Outcome::Finished { .. } => { self.ready.store(true, Ordering::SeqCst); Ok(()) }
            Outcome::Running { .. } => { *lock(&self.state) = None; Err(ExecError::NotReady) }
            Outcome::SessionEnded { .. } => Err(ExecError::Dead),
        }
    }

    fn start(&self, command: &str, timeout: Duration) -> Result<Outcome, ExecError> {
        if !self.session.alive() { return Err(ExecError::Dead); }
        let p = {
            let mut st = lock(&self.state);
            if let Some(old) = st.as_ref() { if old.poll().is_none() { return Err(ExecError::Busy); } *st = None; }
            let nonce = self.fixed_nonce.clone().unwrap_or_else(new_nonce);
            let w = wire(self.shell, command, &nonce)?;
            if let Some(at) = lock(&self.ctrl_c).take() { while self.session.alive() && at.elapsed() < CTRL_C_WAIT && !self.answered(at) { std::thread::sleep(POLL); } }
            // The previous command's prompt may still be arriving: start from a settled screen, or the "row before typing" is wrong.
            let settle = Instant::now();
            while self.session.idle_for() < SETTLE && settle.elapsed() < Duration::from_secs(1) { std::thread::sleep(POLL); }
            let (tap, watch) = self.session.tap(|state, cols, rows| { // the screen as it is now; every byte after it goes to the same parser
                let watch = Watch::new(cols, rows, state);
                let w2 = watch.clone();
                (Arc::new(move |b: &[u8]| w2.feed(b)) as super::TapFn, watch)
            });
            let baseline = watch.cursor_row();
            let prompt = watch.left();
            *lock(&self.prompt) = prompt.clone();
            let p = Arc::new(Pending { watch, _tap: tap, shell: self.shell, nonce, tail: w.tail.clone(), echo_lines: w.lines.len(), first: w.first.clone(), baseline, checked_seq: AtomicU64::new(u64::MAX), echoed: AtomicBool::new(false), prompt, wiped: Mutex::new(None) });
            *st = Some(p.clone());
            self.session.send(&w.bytes);
            p
        };
        Ok(self.wait(&p, Instant::now() + timeout))
    }

    fn wait(&self, p: &Arc<Pending>, until: Instant) -> Outcome {
        loop {
            let (cols, rows) = self.session.size();
            p.watch.sync_size(cols, rows);
            if let Some(e) = p.poll() { self.clear(p); return p.finish(e); }
            if !self.session.alive() {
                self.clear(p);
                let (output, cut) = p.partial();
                return Outcome::SessionEnded { output, cut };
            }
            if Instant::now() >= until { let (output, cut) = p.partial(); return Outcome::Running { output, cut }; }
            std::thread::sleep(POLL);
        }
    }

    fn clear(&self, p: &Arc<Pending>) {
        let mut st = lock(&self.state);
        if st.as_ref().is_some_and(|s| Arc::ptr_eq(s, p)) { *st = None; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::Link;
    use std::collections::VecDeque;

    /// What the scripted shell does with the next typed command.
    enum Reply { Out(&'static str, i32), /** error text, then the prompt, no marker (an aborted line) */ Abort(&'static str), /** runs until `finish` */ Hang }

    /// A stand-in for Git Bash at a three-row `$ ` prompt: echoes what is typed (a `> ` after each unfinished line), answers the typed marker line
    /// with the next scripted reply. Real shells are in `--term-selftest`; this makes the screen handling deterministic.
    struct FakeBash { session: std::sync::OnceLock<Session>, typed: Mutex<Vec<u8>>, script: Mutex<VecDeque<Reply>>, nonce: Mutex<String>, echoed: Mutex<Vec<String>> }

    const PROMPT: &str = "\r\nuser@host ~\r\n$ ";

    impl FakeBash {
        fn new(cols: u16, rows: u16) -> (Arc<FakeBash>, Session) {
            let f = Arc::new(FakeBash { session: Default::default(), typed: Default::default(), script: Default::default(), nonce: Default::default(), echoed: Default::default() });
            let s = Session::attach(f.clone(), cols, rows, Arc::new(|| {}));
            let _ = f.session.set(s.clone());
            s.feed(PROMPT.as_bytes());
            (f, s)
        }
        fn say(&self, then: Reply) { lock(&self.script).push_back(then); }
        fn out(&self, text: &str) { self.session.get().unwrap().feed(text.replace('\n', "\r\n").as_bytes()); }
        /// The shell finishes whatever is running: marker, prompt.
        fn finish(&self, exit: i32) { let n = lock(&self.nonce).clone(); self.out(&format!("@@{n}:{exit}@@\n")); self.out(PROMPT); }
    }

    impl Link for FakeBash {
        fn write(&self, b: &[u8]) {
            let mut t = lock(&self.typed);
            t.extend_from_slice(b);
            while let Some(i) = t.iter().position(|&c| c == b'\r') {
                let raw: Vec<u8> = t.drain(..=i).collect();
                let line = String::from_utf8_lossy(&raw[..raw.len() - 1]).replace(['\x05', '\x15', '\x16'], "");
                lock(&self.echoed).push(line.clone());
                self.out(&format!("{line}\n"));
                let Some(n) = line.split("'@@%s:%d@@\\n' ").nth(1).and_then(|r| r.split_whitespace().next()) else { self.out("> "); continue };
                *lock(&self.nonce) = n.to_string();
                match lock(&self.script).pop_front().unwrap_or(Reply::Out("", 0)) {
                    Reply::Out(text, exit) => { self.out(text); self.finish(exit); }
                    Reply::Abort(err) => { self.out(&format!("{err}\n")); self.out(PROMPT); }
                    Reply::Hang => {}
                }
            }
        }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
    }

    fn exec() -> (Arc<FakeBash>, Exec) {
        let (f, s) = FakeBash::new(100, 30);
        let x = Exec::new(s, Shell::Bash);
        x.ready.store(true, Ordering::SeqCst); // skip the readiness command: the script is for the test's own commands
        (f, x)
    }
    const T: Duration = Duration::from_secs(5);
    fn fin(o: Result<Outcome, ExecError>) -> (String, Option<i32>, bool) { match o { Ok(Outcome::Finished { output, exit, cut }) => (output, exit, cut), other => panic!("not finished: {other:?}") } }

    #[test]
    fn exit_codes_and_the_text_between_echo_and_marker() {
        let (f, x) = exec();
        f.say(Reply::Out("hello\n", 0));
        assert_eq!(fin(x.run("echo hello", T)), ("hello".into(), Some(0), false));
        f.say(Reply::Out("", 3));
        assert_eq!(fin(x.run("false", T)), (String::new(), Some(3), false));
        f.say(Reply::Out("one\ntwo\n\nfour\n", 0));
        assert_eq!(fin(x.run("a\nb", T)), ("one\ntwo\n\nfour".into(), Some(0), false), "interior blank lines stay, edges go");
        let typed = lock(&f.echoed).clone();
        assert!(typed.iter().any(|l| l.starts_with("echo hello; printf '@@%s:%d@@\\n' cz")), "{typed:?}");
        assert!(typed.iter().any(|l| l == "{ a") && typed.iter().any(|l| l.starts_with("}; printf ")), "{typed:?}");
    }

    #[test]
    fn output_without_a_final_newline_and_marker_look_alikes() {
        let (f, x) = exec();
        f.say(Reply::Out("abc", 0));
        assert_eq!(fin(x.run("printf abc", T)).0, "abc");
        f.say(Reply::Out("@@czdead0000:9@@\n@@%s:%d@@\n@@x:1@@\nlast\n", 0));
        assert_eq!(fin(x.run("cat file", T)), ("@@czdead0000:9@@\n@@%s:%d@@\n@@x:1@@\nlast".into(), Some(0), false));
    }

    #[test]
    fn a_long_line_comes_back_as_one_line() {
        let (f, x) = exec();
        let long: &'static str = Box::leak(format!("{}\n", "y".repeat(250)).into_boxed_str());
        f.say(Reply::Out(long, 0));
        assert_eq!(fin(x.run(&format!("echo {}", "x".repeat(250)), T)).0, "y".repeat(250), "the echo wraps over three rows, the output over three more");
    }

    #[test]
    fn more_than_the_cap_is_cut_from_the_front() {
        let (f, x) = exec();
        let big: &'static str = Box::leak((1..=9000).map(|i| format!("line {i}\n")).collect::<String>().into_boxed_str());
        f.say(Reply::Out(big, 0));
        let (out, exit, cut) = fin(x.run("seq", T));
        assert!(cut && exit == Some(0) && out.starts_with("[... earlier output not shown") && out.ends_with("\nline 9000") && out.len() <= MAX_OUTPUT_CHARS + 100, "{} bytes, ends {:?}", out.len(), &out[out.len().saturating_sub(20)..]);
    }

    #[test]
    fn timeout_leaves_it_running_and_run_says_busy_until_it_ends() {
        let (f, x) = exec();
        f.say(Reply::Hang);
        match x.run("sleep 30", Duration::from_millis(400)) { Ok(Outcome::Running { cut: false, .. }) => {} o => panic!("{o:?}") }
        assert!(x.busy());
        assert_eq!(x.run("echo x", T), Err(ExecError::Busy));
        assert!(ExecError::Busy.to_string().contains("interrupt"));
        f.out("partial\n");
        match x.run("echo x", T) { Err(ExecError::Busy) => {} o => panic!("{o:?}") }
        f.finish(130);
        assert!(!x.busy(), "the late marker is noticed");
        f.say(Reply::Out("x\n", 0));
        assert_eq!(fin(x.run("echo x", T)).0, "x");
    }

    #[test]
    fn interrupt_sends_ctrl_c_and_reports_what_came_so_far() {
        let (f, x) = exec();
        assert!(x.interrupt(Duration::from_millis(100)).is_none(), "nothing running");
        f.out(PROMPT);
        f.say(Reply::Hang);
        let r = x.run("sleep 30", Duration::from_millis(300)).unwrap();
        assert!(matches!(r, Outcome::Running { .. }));
        f.out("working...\n");
        let g = f.clone();
        std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(200)); g.finish(130); });
        match x.interrupt(T) { Some(Outcome::Finished { output, exit: Some(130), .. }) => assert_eq!(output, "working..."), o => panic!("{o:?}") }
        assert_eq!(*lock(&f.typed), b"\x03", "Ctrl+C was typed");
    }

    /// A bash that takes 4 ms per typed character, and a terminal that throws away what it hasn't read when a Ctrl+C comes, as the real ones do.
    /// `sleep` runs until the Ctrl+C; one that arrives in the middle of a line leaves bash without a prompt, one that comes while `sleep` is being started is lost.
    struct SlowBash { session: std::sync::OnceLock<Session>, input: Mutex<VecDeque<u8>>, ctrl_c: AtomicBool, over: AtomicBool }

    impl Link for SlowBash {
        fn write(&self, b: &[u8]) {
            for &c in b { if c == 3 { lock(&self.input).clear(); self.ctrl_c.store(true, Ordering::SeqCst); } else { lock(&self.input).push_back(c); } }
        }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
    }

    impl SlowBash {
        fn start() -> (Arc<SlowBash>, Exec) {
            let b = Arc::new(SlowBash { session: Default::default(), input: Default::default(), ctrl_c: AtomicBool::new(false), over: AtomicBool::new(false) });
            let s = Session::attach(b.clone(), 100, 30, Arc::new(|| {}));
            let _ = b.session.set(s.clone());
            s.feed(PROMPT.as_bytes());
            let b2 = b.clone();
            std::thread::spawn(move || b2.live());
            let x = Exec::new(s, Shell::Bash);
            x.ready.store(true, Ordering::SeqCst);
            (b, x)
        }
        fn live(&self) {
            let s = self.session.get().unwrap();
            let (mut line, mut sleeping) = (String::new(), false);
            while !self.over.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(4));
                if self.ctrl_c.load(Ordering::SeqCst) {
                    if !line.is_empty() { s.feed(b"^C"); return; }
                    std::thread::sleep(Duration::from_millis(150)); // its answer takes a moment, and what was typed until then is gone
                    lock(&self.input).clear();
                    self.ctrl_c.store(false, Ordering::SeqCst);
                    sleeping = false;
                    s.feed(b"\r\n");
                    std::thread::sleep(Duration::from_millis(120)); // the prompt itself runs git
                    s.feed(PROMPT.as_bytes());
                    continue;
                }
                if sleeping { continue; }
                match lock(&self.input).pop_front() {
                    None | Some(5) | Some(0x15) => {}
                    Some(b'\r') => {
                        let l = std::mem::take(&mut line);
                        s.feed(b"\r\n");
                        if l.starts_with("sleep") { std::thread::sleep(Duration::from_millis(100)); self.ctrl_c.store(false, Ordering::SeqCst); sleeping = true; continue; }
                        let nonce = l.split("'@@%s:%d@@\\n' ").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("").to_string();
                        s.feed(format!("{}\r\n@@{nonce}:0@@\r\n{PROMPT}", l.split(';').next().unwrap_or("").trim_start_matches("echo ")).as_bytes());
                    }
                    Some(c) => { line.push(c as char); s.feed(&[c]); }
                }
            }
        }
    }
    impl Drop for Over { fn drop(&mut self) { self.0.over.store(true, Ordering::SeqCst); } }
    struct Over(Arc<SlowBash>);

    #[test]
    fn a_ctrl_c_to_a_command_that_cleared_the_screen_goes_out_at_once() {
        let (f, x) = exec();
        f.say(Reply::Hang);
        assert!(matches!(x.run("watch it", Duration::from_millis(100)), Ok(Outcome::Running { .. })));
        f.out("\x1b[2J\x1b[Hall quiet");
        let t = Instant::now();
        x.interrupt(Duration::ZERO);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        assert_eq!(*lock(&f.typed), b"\x03");
    }

    #[test]
    fn a_screen_cleared_before_the_echo_was_seen_does_not_hold_the_ctrl_c_back() {
        let x = Exec::new(Session::fake(PROMPT.as_bytes(), 100, 30), Shell::Bash);
        x.ready.store(true, Ordering::SeqCst);
        assert!(matches!(x.run("clear; sleep 30", Duration::from_millis(50)), Ok(Outcome::Running { .. })));
        x.session.feed(b"clear; sleep 30; and the rest\r\n\x1b[2J\x1b[H");
        let t = Instant::now();
        x.interrupt(Duration::ZERO);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    }

    #[test]
    fn a_line_the_ctrl_c_wiped_does_not_stay_busy() {
        let x = Exec::new(Session::fake(PROMPT.as_bytes(), 100, 30), Shell::Bash); // a shell that never gets to read the line
        x.ready.store(true, Ordering::SeqCst);
        assert!(matches!(x.run("sleep 30", Duration::from_millis(50)), Ok(Outcome::Running { .. })));
        assert!(x.busy(), "no Ctrl+C yet: it may still be read");
        assert_eq!(x.interrupt(T), Some(Outcome::Finished { output: String::new(), exit: None, cut: false }));
        assert!(!x.busy());
    }

    #[test]
    fn a_ctrl_c_waits_until_the_shell_has_started_the_typed_command() {
        let (b, x) = SlowBash::start();
        let _over = Over(b);
        assert!(matches!(x.run("sleep 30", Duration::from_millis(40)), Ok(Outcome::Running { .. })));
        match x.interrupt(T) { Some(Outcome::Finished { exit: None, .. }) => {} o => panic!("{o:?}") }
        assert_eq!(fin(x.run("echo after", T)), ("after".into(), Some(0), false));
    }

    #[test]
    fn a_command_right_after_a_ctrl_c_waits_for_the_shells_answer() {
        let (b, x) = SlowBash::start();
        let _over = Over(b);
        assert_eq!(fin(x.run("echo one", T)).0, "one");
        std::thread::sleep(Duration::from_millis(100)); // the prompt is quiet: nothing on the screen says "wait"
        assert!(x.interrupt(T).is_none());
        let t = Instant::now();
        assert_eq!(fin(x.run("echo two", T)), ("two".into(), Some(0), false));
        assert!(t.elapsed() < CTRL_C_WAIT, "{:?}: the prompt was recognized", t.elapsed());
    }

    #[test]
    fn an_aborted_line_ends_by_the_prompt_coming_back() {
        let (f, x) = exec();
        f.say(Reply::Abort("bash: syntax error near unexpected token `;'"));
        let t = Instant::now();
        let (out, exit, _) = fin(x.run("echo (", T));
        assert_eq!(exit, None);
        assert!(out.starts_with("bash: syntax error"), "{out:?}");
        assert!(t.elapsed() >= PROMPT_QUIET, "only after the screen went quiet");
    }

    #[test]
    fn a_dead_shell_ends_the_run() {
        let (f, x) = exec();
        f.say(Reply::Hang);
        let s = f.session.get().unwrap().clone();
        std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(200)); s.finish(Some(5)); });
        assert!(matches!(x.run("exit 5", T), Ok(Outcome::SessionEnded { .. })));
        assert_eq!(x.run("echo x", T), Err(ExecError::Dead));
    }

    #[test]
    fn the_watch_starts_as_a_copy_of_the_screen_and_replay_is_not_heard() {
        let s = Session::fake(b"first\r\nsecond \x1b[31mred\x1b[0m\r\nthird", 20, 5);
        s.set_scrollback(0);
        let (_tap, w) = s.tap(|state, c, r| { let w = Watch::new(c, r, state); let w2 = w.clone(); (Arc::new(move |b: &[u8]| w2.feed(b)) as super::super::TapFn, w) });
        assert_eq!(w.grab(0, None).rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["first", "second red", "third", "", ""]);
        assert_eq!(w.cursor_row(), 2);
        s.feed(b"\r\nlive");
        s.replay(b"\r\nnot heard");
        let g = w.grab(0, None);
        assert_eq!(g.rows[3].0, "live");
        assert_eq!(g.rows.len(), 5);
        drop(_tap);
        s.feed(b"x");
        assert_eq!(w.grab(0, None).rows[3].0, "live", "a dropped tap hears nothing more");
    }

    #[test]
    fn a_full_scrollback_never_shows_what_was_on_screen_before_the_command() {
        let s = Session::fake(b"@@cz1:0@@\r\n$ ", 100, 30); // the previous command's marker is still on screen
        let (_tap, w) = s.tap(|state, c, r| { let w = Watch::new(c, r, state); let w2 = w.clone(); (Arc::new(move |b: &[u8]| w2.feed(b)) as super::super::TapFn, w) });
        let base = w.cursor_row();
        let mut fed = 0;
        while lock(&w.parser).screen().scrollback_len() < WATCH_ROWS { s.feed(format!("row {fed}\r\n").as_bytes()); fed += 1; }
        let g = w.grab(base, None);
        assert!(g.cut && !g.rows.iter().any(|(t, _)| t.contains("@@cz1:")), "{} rows", g.rows.len());
        assert!(!w.grab(base, Some(38)).rows.iter().any(|(t, _)| t.contains("@@cz1:")));
        assert_eq!(w.grab(base, Some(38)).rows.len(), 38);
        s.feed(b"x\r\n");
        assert_eq!(w.grab(base, Some(5)).rows.len(), 5);
    }

    #[test]
    fn the_watch_follows_a_resize_of_the_session() {
        let s = Session::fake(b"abc", 40, 10);
        let (_tap, w) = s.tap(|state, c, r| { let w = Watch::new(c, r, state); let w2 = w.clone(); (Arc::new(move |b: &[u8]| w2.feed(b)) as super::super::TapFn, w) });
        assert_eq!(w.screen_rows(), 10);
        w.sync_size(60, 12);
        assert_eq!(w.screen_rows(), 12);
        w.sync_size(60, 12); // same size: nothing happens
        assert_eq!(lock(&w.parser).screen().size().1.get(), 60);
    }

    #[test]
    fn wire_text_per_shell() {
        let w = wire(Shell::Bash, "echo hi", "cz1").unwrap();
        assert_eq!(w.lines, ["echo hi; printf '@@%s:%d@@\\n' cz1 \"$?\""]);
        assert_eq!(w.bytes, b"\x05\x15echo hi; printf '@@%s:%d@@\\n' cz1 \"$?\"\r");
        assert_eq!(w.tail, "cz1 \"$?\"");
        assert!(!w.lines[0].contains("@@cz1:"), "the echo must not look like the printed marker");
        assert_eq!(wire(Shell::Bash, "sleep 5 &", "cz1").unwrap().lines, ["sleep 5 & printf '@@%s:%d@@\\n' cz1 \"$?\""]);
        assert_eq!(wire(Shell::Bash, "find . -exec ls {} \\;", "cz1").unwrap().lines, ["{ find . -exec ls {} \\;", "}; printf '@@%s:%d@@\\n' cz1 \"$?\""], "a trailing ; may belong to the command");
        assert_eq!(wire(Shell::Bash, "ls # list", "cz1").unwrap().lines, ["{ ls # list", "}; printf '@@%s:%d@@\\n' cz1 \"$?\""]);
        assert_eq!(wire(Shell::Bash, "for i in 1 2; do\r\n\techo $i\r\ndone\r\n\r\n", "cz1").unwrap().lines, ["{ for i in 1 2; do", "\techo $i", "done", "}; printf '@@%s:%d@@\\n' cz1 \"$?\""]);
        assert!(wire(Shell::Bash, "for i in 1; do\n\techo $i\ndone", "cz1").unwrap().bytes.windows(2).any(|p| p == b"\x16\t"), "tabs are typed literally");
        assert_eq!(wire(Shell::Bash, "echo a\x03\x1b[31mb", "cz1").unwrap().lines[0], "echo a[31mb; printf '@@%s:%d@@\\n' cz1 \"$?\"", "control characters never reach the shell");
        assert_eq!(wire(Shell::Bash, "", "cz1").unwrap().lines, ["printf '@@%s:%d@@\\n' cz1 \"$?\""]);
        let p = wire(Shell::PowerShell, "Get-Date", "cz2").unwrap();
        assert!(p.lines[0].starts_with("Get-Date; $__cz=$?;") && p.lines[0].ends_with("\"@@cz2:$__ce@@\"") && p.tail.starts_with("cz2:$__ce"), "{:?}", p.lines);
        assert!(!p.lines[0].contains("@@cz2:0") && find_marker(&p.lines[0], "cz2").is_none());
        assert_eq!(wire(Shell::PowerShell, "a # c", "cz2").unwrap().lines[0], ". { a # c");
        let c = wire(Shell::Cmd, "dir", "cz3").unwrap();
        assert_eq!(c.lines, ["dir & call echo @@cz3:%^errorlevel%@@"]);
        assert!(find_marker(&c.lines[0], "cz3").is_none());
        assert_eq!(wire(Shell::Cmd, "for %i in (1 2) do @echo %i", "cz3").unwrap().lines, ["(for %i in (1 2) do @echo %i) & call echo @@cz3:%^errorlevel%@@"]);
        assert_eq!(wire(Shell::Cmd, "cd x & IF exist y echo z", "cz3").unwrap().lines[0], "(cd x & IF exist y echo z) & call echo @@cz3:%^errorlevel%@@");
        assert_eq!(wire(Shell::Cmd, "echo diff", "cz3").unwrap().lines, ["echo diff & call echo @@cz3:%^errorlevel%@@"]);
        assert!(matches!(wire(Shell::Cmd, "a\nb", "cz3"), Err(ExecError::Unsupported(_))));
    }

    #[test]
    fn marker_parsing() {
        assert_eq!(find_marker("x @@cz1:0@@ y", "cz1"), Some((2, 0)));
        assert_eq!(find_marker("@@cz1:-1073741510@@", "cz1"), Some((0, -1073741510)));
        assert_eq!(find_marker("@@cz1:12@@", "cz2"), None, "another nonce");
        assert_eq!(find_marker("@@cz1:@@ @@cz1:x@@ @@cz1:3", "cz1"), None, "no digits, or not closed");
        assert_eq!(find_marker("@@cz1:x@@ then @@cz1:7@@", "cz1"), Some((15, 7)), "skips look-alikes, finds the real one");
        assert_eq!(find_marker("printf '@@%s:%d@@\\n' cz1 \"$?\"", "cz1"), None);
    }

    #[test]
    fn output_trimming_and_cap() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(build_output(&l(&["echo", "", "a  ", "", "b", "", ""]), 1, 7, None, false), ("a\n\nb".into(), false));
        assert_eq!(build_output(&l(&["echo", "x"]), 1, 2, Some("tail "), false).0, "x\ntail");
        assert_eq!(build_output(&l(&["echo"]), 1, 1, Some("  "), false).0, "");
        let many: Vec<String> = (0..10_000).map(|i| format!("{i:09}")).collect();
        let (t, cut) = build_output(&many, 0, many.len(), None, false);
        assert!(cut && t.len() < MAX_OUTPUT_CHARS + 100 && t.ends_with("000009999") && t.starts_with("[... earlier output not shown: "), "{}", &t[..60]);
        let (t, cut) = build_output(&l(&[&"z".repeat(MAX_OUTPUT_CHARS + 500)]), 0, 1, None, false);
        assert!(cut && t.len() < MAX_OUTPUT_CHARS + 100, "{}", t.len());
        assert!(build_output(&l(&["a"]), 0, 1, None, true).1, "an emulator cut is passed on");
    }

    #[test]
    fn rows_join_into_logical_lines() {
        let rows: Vec<(String, bool)> = [("aaa", true), ("bbb", true), ("cc", false), ("", false), ("d", false)].iter().map(|(t, w)| (t.to_string(), *w)).collect();
        let ls = logical(&rows);
        assert_eq!(ls.iter().map(|l| (l.text.as_str(), l.first_row, l.last_row)).collect::<Vec<_>>(), [("aaabbbcc", 0, 2), ("", 3, 3), ("d", 4, 4)]);
        assert_eq!(logical(&[("x".to_string(), true)]).len(), 1, "a last row that wraps on is still a line");
    }

    #[test]
    fn shells_and_nonces() {
        assert_eq!(Shell::from_cmdline("\"C:\\Program Files\\Git\\bin\\bash.exe\" --login -i"), Some(Shell::Bash));
        assert_eq!(Shell::from_cmdline("\"C:\\Program Files\\PowerShell\\7\\pwsh.exe\" -NoLogo"), Some(Shell::PowerShell));
        assert_eq!(Shell::from_cmdline("powershell.exe -NoLogo"), Some(Shell::PowerShell));
        assert_eq!(Shell::from_cmdline("\"C:\\WINDOWS\\system32\\cmd.exe\""), Some(Shell::Cmd));
        assert_eq!(Shell::from_cmdline("nu.exe"), None);
        let a: std::collections::HashSet<String> = (0..200).map(|_| new_nonce()).collect();
        assert_eq!(a.len(), 200);
        assert!(a.iter().all(|n| n.len() == 12 && n.starts_with("cz") && n[2..].chars().all(|c| c.is_ascii_hexdigit())));
        let p = pick_shell();
        assert_eq!(Shell::from_cmdline(&p.cmdline), Some(p.shell));
    }
}
