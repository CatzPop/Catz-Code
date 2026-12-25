//! Quality gate: what happens when a board step's chat finishes.
//! `run`/`spawn` run the step's check command in the project folder (worker thread, timeout, last lines + exit code + files named in the output).
//! `decide` is pure: pass -> done; fail -> the output goes back to the same chat as a fix prompt (max `MAX_FIX_ROUNDS`), then the step is retried
//! one effort level up (`next_rung`: low -> medium -> high -> xhigh -> Opus), then paused for the user. A failure that only names files outside the
//! step's `Files:` waits for sibling chats in the repo to finish before the step is blamed. No backend glue here (board step 84).
use std::collections::VecDeque;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

pub const CHECK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const TAIL_LINES: usize = 80;
/// Fix prompts sent to the same chat per attempt before the step is retried one level up.
pub const MAX_FIX_ROUNDS: u32 = 2;
const MAX_LINE: usize = 400;
const MAX_FILES: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The command ran and exited with this code (0 = pass).
    Exited(i32),
    TimedOut,
    /// The command could not be started (the message says why): nothing a fix prompt can change.
    NotStarted(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CheckResult {
    pub outcome: Outcome,
    /// The last `TAIL_LINES` lines of stdout + stderr (colors stripped, long lines cut).
    pub tail: String,
    /// Project-relative files named anywhere in the output (lower case, `/`), see `scan_paths`. Capped.
    pub files: Vec<String>,
}

impl CheckResult {
    pub fn passed(&self) -> bool { self.outcome == Outcome::Exited(0) }
    pub fn code(&self) -> Option<i32> { if let Outcome::Exited(c) = self.outcome { Some(c) } else { None } }
}

// ---------- runner ----------

/// Run `cmd` through the shell in `project` and wait (blocking: call from a worker thread, see `spawn`). Never panics.
pub fn run(project: &str, cmd: &str, timeout: Duration) -> CheckResult {
    run_until(project, cmd, timeout, &std::sync::atomic::AtomicBool::new(false), false).unwrap_or(CheckResult { outcome: Outcome::TimedOut, tail: String::new(), files: vec![] })
}

/// A line that opens a compiler diagnostic of this kind: `warning: ...`, `warning[...]`, `error: ...`, `error[E0308]: ...`.
fn opens(line: &str, kind: &str) -> bool { line.strip_prefix(kind).is_some_and(|r| r.starts_with(':') || r.starts_with('[')) }

/// `run` that can be stopped: None = `cancel` was set while it ran (the whole process tree is killed, as on a timeout).
/// `skip_warnings` = files named inside a compiler warning (from its `warning:` line to the next blank line) don't count as named:
/// a warning never fails a check, so it says nothing about whose failure it is.
pub fn run_until(project: &str, cmd: &str, timeout: Duration, cancel: &std::sync::atomic::AtomicBool, skip_warnings: bool) -> Option<CheckResult> {
    let fail = |m: String| Some(CheckResult { outcome: Outcome::NotStarted(m), tail: String::new(), files: vec![] });
    if !crate::util::is_dir(project) { return fail(format!("project folder not found: {project}")); }
    if cmd.trim().is_empty() { return fail("empty check command".into()); }
    run_in(shell(cmd), project, cmd, timeout, cancel, skip_warnings)
}

/// How long a check may run on a clean copy at least: the first run there builds everything from nothing.
pub const CLEAN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// `run_until` in a clean copy of the project (`worktree::clean_copy`), which has a build folder of its own: one set for the whole PC would be
/// the shared one again.
pub fn run_clean(dir: &str, cmd: &str, timeout: Duration, cancel: &std::sync::atomic::AtomicBool) -> Option<CheckResult> {
    let mut c = shell(cmd);
    c.env_remove("CARGO_TARGET_DIR").env_remove("CARGO_BUILD_TARGET_DIR");
    run_in(c, dir, cmd, timeout, cancel, true)
}

fn run_in(mut c: Command, project: &str, cmd: &str, timeout: Duration, cancel: &std::sync::atomic::AtomicBool, skip_warnings: bool) -> Option<CheckResult> {
    let fail = |m: String| Some(CheckResult { outcome: Outcome::NotStarted(m), tail: String::new(), files: vec![] });
    c.current_dir(project).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).env("NO_COLOR", "1").env("CARGO_TERM_COLOR", "never");
    let mut child = match c.spawn() { Ok(c) => c, Err(e) => return fail(format!("could not start the check: {e}")) };
    #[cfg(windows)]
    crate::util::adopt_child(&child);
    #[cfg(windows)]
    let family = crate::util::Family::of(&child);
    let Some(out) = child.stdout.take() else { let _ = child.kill(); return fail("no output pipe".into()); };
    let (mut tail, mut files) = (VecDeque::<String>::new(), Vec::<String>::new());
    let mut warning = false;
    let mut take = |line: &[u8]| {
        let line = crate::util::strip_ansi(&String::from_utf8_lossy(line));
        let line = crate::util::cut(line.trim_end(), MAX_LINE);
        let head = line.trim_start();
        if head.is_empty() || opens(head, "error") { warning = false; } else if opens(head, "warning") { warning = true; }
        for p in if skip_warnings && warning { vec![] } else { scan_paths(&line, project) } { if files.len() < MAX_FILES && !files.contains(&p) { files.push(p); } }
        if tail.len() == TAIL_LINES { tail.pop_front(); }
        tail.push_back(line);
    };
    let deadline = Instant::now() + timeout;
    let (mut stopped, mut gone) = (false, true);
    // (First the tree: a process begun before the family was made is only in there.)
    let kill = |c: &mut std::process::Child| {
        let dead = kill_tree(c);
        #[cfg(windows)]
        { gone = family.as_ref().map_or(dead, |f| f.end(crate::util::GONE_WAIT) && dead); }
        #[cfg(not(windows))]
        { gone = dead; }
    };
    let mut part: Vec<u8> = vec![]; // a line whose end hasn't come yet
    let (status, whole) = crate::util::drain_child(&mut child, vec![Box::new(out)],
        || { stopped = cancel.load(std::sync::atomic::Ordering::Relaxed); stopped || Instant::now() >= deadline }, kill,
        |_, bytes| for piece in bytes.split_inclusive(|b| *b == b'\n') {
            part.extend_from_slice(piece);
            if piece.ends_with(b"\n") { take(&part); part.clear(); }
        });
    if !part.is_empty() { take(&part); }
    if !whole { take(b"[the rest of the output couldn't be read]"); }
    if !gone { eprintln!("a stopped check left processes running: {cmd}"); take(LEFT_RUNNING.as_bytes()); }
    let tail = tail.into_iter().collect::<Vec<_>>().join("\n");
    if stopped { return None; }
    let outcome = match status { Some(st) => { let code = st.code().unwrap_or(-1); cant_run(cmd, code, &tail).map_or(Outcome::Exited(code), Outcome::NotStarted) } None => Outcome::TimedOut };
    Some(CheckResult { outcome, tail, files })
}

/// Why a command that ended with `code` could not run at all: the shell didn't find a program or script it names (127 from `sh`/`bash`, 9009
/// or its own message from cmd.exe, which exits with 1). None = it ran. A fix prompt can't help there: the `Check:` line is what's wrong.
fn cant_run(cmd: &str, code: i32, tail: &str) -> Option<String> {
    let mut last = tail.lines().rev().map(str::trim).filter(|l| !l.is_empty());
    let (end, before) = (last.next().unwrap_or(""), last.next().unwrap_or(""));
    let unknown = not_found(tail);
    // (Named in the command itself: a script the check runs may call a program that isn't there, and that is the code's fault.)
    let named = || before.strip_prefix('\'').and_then(|b| b.split('\'').next()).is_some_and(|p| names(&expand_tilde(cmd, &crate::util::home().to_string_lossy()), p, |k| std::env::var(k).ok()));
    if !(code == 127 || code == 9009 || (code == 1 && unknown && named())) { return None; }
    let said = if unknown { before.trim_end_matches(',') } else { end };
    Some(format!("a program or script that `{cmd}` needs was not found (exit code {code}){}", if said.is_empty() { String::new() } else { format!(": {said}") }))
}

/// The output ends with cmd.exe saying it doesn't know a program.
pub fn not_found(tail: &str) -> bool {
    let mut last = tail.lines().rev().map(str::trim).filter(|l| !l.is_empty());
    last.next() == Some("operable program or batch file.") && last.next().is_some_and(|l| l.ends_with("is not recognized as an internal or external command,"))
}

/// The command itself calls program `p`, as cmd.exe names it in its message (with the quotes around it, if any). As an argument it doesn't
/// count: in `npm run lint` a missing `lint` is the script's.
fn names(cmd: &str, p: &str, get: impl Fn(&str) -> Option<String>) -> bool {
    let p = p.trim_matches(['"', '`']);
    // (cmd.exe ends the name at these too: `./x` is `.` to it.)
    !p.is_empty() && called(&expand_vars(cmd, get)).iter().any(|w| w.trim_matches(['\'', '`']).strip_prefix(p).is_some_and(|r| r.is_empty() || r.starts_with(['/', ',', ';', '='])))
}

/// The words of a cmd.exe command (variables filled in) that stand where a program is called, without quotes: the first one of each command
/// in it. Of `if ...`, `call ...` and the like every word, and what a quoted one calls (`cmd /c "a && b"`): where the program stands there
/// isn't worked out. (Nor what a variable holds that the command sets itself: `set T=x&& call %T%`.)
fn called(cmd: &str) -> Vec<String> {
    let lead = |w: &str| ["if", "for", "do", "else", "call", "start", "cmd", "cmd.exe"].iter().any(|k| w.eq_ignore_ascii_case(k));
    let (mut out, mut seg, mut quoted, mut depth, mut prev) = (vec![], vec![String::new()], false, 0, ' ');
    // (A word that starts with `>` is where the output goes.)
    let mut end = |seg: &mut Vec<String>| { let w: Vec<String> = std::mem::replace(seg, vec![String::new()]).into_iter().filter(|w| !w.is_empty() && !w.starts_with('>')).collect(); if w.first().is_some_and(|f| lead(f)) { for x in w.iter().filter(|x| x.contains(|c: char| c.is_whitespace() || "&|(<>".contains(c))) { out.extend(called(x)); } out.extend(w); } else { out.extend(w.into_iter().next()); } };
    for c in cmd.chars() {
        let at = seg.len() - 1; // the word being read
        let blank = at == 0 && seg[0].is_empty();
        match c {
            '"' => quoted = !quoted,
            _ if quoted => seg[at].push(c),
            '^' => continue,
            '@' if blank => {}
            '&' if matches!(prev, '<' | '>') => seg[at].push(c), // `2>&1`
            '&' | '|' => end(&mut seg),
            '(' if blank || lead(&seg[0]) => { depth += 1; end(&mut seg); }
            ')' if depth > 0 => { depth -= 1; end(&mut seg); }
            '<' | '>' => { if seg[at].chars().all(|c| c.is_ascii_digit()) { seg[at].clear(); } if seg[at].is_empty() { seg[at].push('>'); } else if seg[at] != ">" { seg.push(">".into()); } }
            c if c.is_whitespace() => if !seg[at].is_empty() && seg[at] != ">" { seg.push(String::new()); },
            _ => seg[at].push(c),
        }
        prev = c;
    }
    end(&mut seg);
    out
}

/// `%NAME%` as cmd.exe puts it in: a name `get` doesn't know stays as it is.
fn expand_vars(cmd: &str, get: impl Fn(&str) -> Option<String>) -> String {
    let (mut out, mut rest) = (String::new(), cmd);
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        match rest.find('%').and_then(|j| Some((j, get(&rest[..j]).filter(|_| j > 0)?))) { Some((j, v)) => { out.push_str(&v); rest = &rest[j + 1..]; } None => out.push('%') }
    }
    out + rest
}

/// `run` on its own thread; the result arrives on the channel (UI/automation threads never block on a check).
pub fn spawn(project: &str, cmd: &str, timeout: Duration) -> Receiver<CheckResult> {
    let (tx, rx) = mpsc::channel();
    let (p, c) = (project.to_string(), cmd.to_string());
    std::thread::spawn(move || { let _ = tx.send(run(&p, &c, timeout)); });
    rx
}

#[cfg(windows)]
fn shell(cmd: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new("cmd.exe");
    // `(...) 2>&1` so a `a && b` chain has stderr in the same pipe; `/S` strips exactly the outer quotes.
    c.raw_arg(format!("/S /C \"({}) 2>&1\"", expand_tilde(cmd, &crate::util::home().to_string_lossy())));
    // Below normal, and so is all it starts: a build must not slow down what the user is doing. (Not in the chats' shared job: its memory cap isn't for checks.)
    c.creation_flags(crate::util::CREATE_NO_WINDOW | windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS);
    c
}
#[cfg(not(windows))]
fn shell(cmd: &str) -> Command { let mut c = Command::new("sh"); c.arg("-c").arg(format!("({cmd}) 2>&1")); c }

/// The last line of a stopped check's output when some of its processes wouldn't end.
const LEFT_RUNNING: &str = "[the check was stopped, but some of its processes are still running]";

/// How long `taskkill` gets for a check's process tree: many seconds on a busy PC.
#[cfg(windows)]
const TREE_WAIT: Duration = Duration::from_secs(60);
/// Whether the shell itself is gone.
#[cfg(windows)]
fn kill_tree(child: &mut std::process::Child) -> bool {
    use std::os::windows::process::CommandExt;
    // `child.kill()` would leave cargo & co. running under cmd.exe.
    // (Every wait here has an end: the check's time limit is over, and nothing may hold its thread any longer.)
    if let Ok(mut t) = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).creation_flags(crate::util::CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        && !crate::util::wait_at_most(&mut t, TREE_WAIT) { let _ = t.kill(); }
    let _ = child.kill();
    crate::util::wait_at_most(child, crate::util::GONE_WAIT)
}
#[cfg(not(windows))]
fn kill_tree(child: &mut std::process::Child) -> bool { let _ = child.kill(); child.wait().is_ok() }

/// cmd.exe doesn't expand `~`: replace a word starting with `~/` or `~\` (or a lone `~`) by the home folder, with `\` (quoted when it has spaces).
pub fn expand_tilde(cmd: &str, home: &str) -> String {
    let mut out = String::with_capacity(cmd.len() + 16);
    let mut word_start = true;
    let mut it = cmd.char_indices().peekable();
    while let Some((i, ch)) = it.next() {
        let at_word = word_start;
        word_start = ch.is_whitespace() || matches!(ch, '(' | '&' | '|' | ';' | '"' | '=');
        if ch == '~' && at_word && cmd[i + 1..].chars().next().is_none_or(|n| matches!(n, '/' | '\\') || n.is_whitespace() || matches!(n, ')' | '&' | '|' | ';' | '"')) {
            // Take the rest of this word (up to whitespace / shell punctuation) as the path under home.
            let rest: String = cmd[i + 1..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, ')' | '&' | '|' | ';' | '"')).collect();
            for _ in 0..rest.chars().count() { it.next(); }
            let full = format!("{}{}", home.trim_end_matches(['\\', '/']), rest).replace('/', "\\");
            if full.contains(' ') { out.push('"'); out.push_str(&full); out.push('"'); } else { out.push_str(&full); }
            word_start = false;
        } else { out.push(ch); }
    }
    out
}

// ---------- files named in the output ----------

/// Project-relative files named in one line of check output (`src/a.rs:12:5`, `--> src/b.rs:3`, `at ./c.rs:9`, `src\d.rs(4)`).
/// Paths outside the project (std/registry frames, `/rustc/...`, other folders), build output (`target/`) and URLs are left out: they say nothing about the step.
pub fn scan_paths(line: &str, project: &str) -> Vec<String> {
    let root = project.replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
    let mut out: Vec<String> = vec![];
    for tok in line.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '\'' | '"' | '`' | ',' | ';' | '<' | '>' | '[' | ']' | '=' | '|')) {
        let t = tok.trim_start_matches(|c: char| matches!(c, ':' | '*' | '!')).trim_end_matches(|c: char| matches!(c, ':' | '.' | '*' | '!'));
        if t.is_empty() || t.contains("://") { continue; }
        // `path:12:5` -> `path` (a drive letter's `:` is at index 1 and stays).
        let mut p = t.replace('\\', "/");
        while let Some(i) = p.rfind(':') { if i > 1 && p[i + 1..].chars().all(|c| c.is_ascii_digit()) { p.truncate(i); } else { break; } }
        let mut p = p.to_ascii_lowercase();
        if !root.is_empty() && p.starts_with(&root) && p[root.len()..].starts_with('/') { p = p[root.len() + 1..].to_string(); }
        while let Some(x) = p.strip_prefix("./") { p = x.to_string(); }
        if p.starts_with('/') || p.starts_with("../") || p.chars().nth(1) == Some(':') || p.starts_with("target/") || p.contains("/.cargo/") || p.contains("/.rustup/") { continue; }
        if !p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '/' | '+' | '@')) { continue; }
        // The last part must look like `name.ext`: letters first in the extension (not `1.80.0`), a real stem.
        let last = p.rsplit('/').next().unwrap_or("");
        let Some((stem, ext)) = last.rsplit_once('.') else { continue };
        if stem.is_empty() || ext.is_empty() || ext.len() > 8 || !ext.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) { continue; }
        if !out.contains(&p) { out.push(p); }
    }
    out
}

/// `*` matches any run of characters, `/` included.
fn glob(p: &[u8], s: &[u8]) -> bool {
    let (mut pi, mut si, mut star, mut mark) = (0, 0, None, 0);
    while si < s.len() {
        if pi < p.len() && p[pi] != b'*' && p[pi] == s[si] { pi += 1; si += 1; }
        else if pi < p.len() && p[pi] == b'*' { star = Some(pi); mark = si; pi += 1; }
        else if let Some(st) = star { pi = st + 1; mark += 1; si = mark; }
        else { return false; }
    }
    while pi < p.len() && p[pi] == b'*' { pi += 1; }
    pi == p.len()
}

/// Whether `path` (lower case, `/`) is one of the files a step's `Files:` entries name: the file itself, a folder holding it, a `*` pattern
/// that reaches it (or a folder above it), or a bare name (`ui.rs`, no `/`) in any folder. Mirrors the `Files:` rules of `board.rs`.
pub fn in_scope(path: &str, files: &[String]) -> bool {
    let path = path.trim_start_matches("./");
    files.iter().any(|f| {
        let f = f.trim_end_matches('/');
        if f.is_empty() { return false; }
        let under = |dir: &str| path == dir || path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
        if !f.contains('*') { return under(f) || (!f.contains('/') && path.rsplit('/').next() == Some(f)); }
        let dirs = || path.match_indices('/').map(|(i, _)| &path[..i]);
        let hit = |pat: &str| glob(pat.as_bytes(), path.as_bytes()) || dirs().any(|d| glob(pat.as_bytes(), d.as_bytes()));
        hit(f) || (!f.contains('/') && hit(&format!("*/{f}")))
    })
}

/// Every file the failed check names lies outside the step's `Files:`: some sibling chat in the repo probably broke it, not this step.
/// False when the list is unknown (`None`: could be anything), when the output names no file, or when any named file is the step's.
pub fn all_outside(result: &CheckResult, files: Option<&[String]>) -> bool {
    let Some(files) = files else { return false };
    !result.files.is_empty() && result.files.iter().all(|f| !in_scope(f, files))
}

// ---------- a failed check on a clean copy ----------

/// Files with uncommitted changes, as one step sees them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loose {
    /// Its chat changed them, or its `Files:` names them: a clean copy of the last commit lacks this work and can't speak for the step.
    pub own: Vec<String>,
    /// Everybody else's.
    pub others: Vec<String>,
    /// Something is known about the step's own files (else its own work may be among `others`).
    pub known: bool,
}

impl Loose {
    /// `dirty`, `touched` and `files`: lower case, `/`, from the project folder. BOARD.md is left out: the dashboard and every chat write it.
    pub fn of(dirty: &[String], touched: &[String], files: Option<&[String]>) -> Loose {
        // (`touched` may name a folder or a wildcard, as a shell command did.)
        let (own, others) = dirty.iter().filter(|f| *f != "board.md").cloned().partition(|f| in_scope(f, touched) || files.is_some_and(|l| in_scope(f, l)));
        Loose { own, others, known: files.is_some() || !touched.is_empty() }
    }
    /// A pass on a clean copy of the last commit is a pass of this step, and may tell something the run in the shared folder didn't.
    pub fn clean_tells(&self) -> bool { self.known && self.own.is_empty() && !self.others.is_empty() }

    /// What the step's chat is told with a fix prompt. `clean` = the commit on whose clean copy the check failed too.
    pub fn note(&self, clean: Option<(&str, &CheckResult)>) -> Option<String> {
        if self.others.is_empty() { return None; }
        let list = |v: &[String]| format!("{}{}", v.iter().take(12).cloned().collect::<Vec<_>>().join(", "), if v.len() > 12 { format!(" and {} more", v.len() - 12) } else { String::new() });
        let mut s = format!("The check ran in the shared project folder, where these uncommitted files are not known to be yours: {}. If the failure comes from another chat's uncommitted files, message that chat to commit them or take them out of the folder; don't change them yourself.", list(&self.others));
        if let Some((sha, r)) = clean {
            let end: Vec<&str> = r.tail.lines().rev().take(40).collect();
            s += &format!(" The check failed on a clean copy of the last commit ({sha}) as well. When the errors there are about the code, they are in what is committed; the copy has no files that git ignores, so an error about a missing file may only come from that. Its last output:\n```\n{}\n```", end.into_iter().rev().collect::<Vec<_>>().join("\n"));
        }
        else if !self.own.is_empty() { s += &format!(" Your own uncommitted files ({}) kept the check from being tried on a clean copy of the last commit: commit them once they are finished.", list(&self.own)); }
        Some(s)
    }
}

/// Whether a failed check is worth another run on a clean copy: it ran and failed, or something it needs was missing (another chat may have
/// moved it). Not one stopped at its time limit, and not a command that names the project folder itself: it would look there again.
pub fn clean_worth(r: &CheckResult, cmd: &str, project: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
    let ran = match &r.outcome { Outcome::Exited(c) => *c != 0, Outcome::NotStarted(_) => !r.tail.trim().is_empty(), Outcome::TimedOut => false };
    let (cmd, dir) = (norm(&expand_tilde(cmd, &crate::util::home().to_string_lossy())), norm(project));
    // (`C:/app` is `/c/app` in Git Bash.)
    ran && !cmd.contains(&dir) && !dir.split_once(":/").is_some_and(|(drive, rest)| cmd.contains(&format!("/{drive}/{rest}")))
}

// ---------- shared checks: one run for several steps (`Checks: shared`) ----------

/// One of the steps a shared check run stood for.
pub struct Covered<'a> {
    pub id: u32,
    /// The step's `Files:` (None = unknown).
    pub files: Option<&'a [String]>,
    /// Files its chat wrote or edited (lower case, `/`).
    pub touched: &'a [String],
    /// When its check was asked for (ms): the later, the more recent its work.
    pub at: f64,
}

/// Whose failure a failed shared run is: the steps that get it to deal with (the rest wait for them and are checked again).
/// A step owns the failure when the output names a file that is its own (`Files:`) or that its chat changed. No step owns any named
/// file (or none is named): the step that finished last gets it, alone: one chat sorts out a failure that may come from how the steps combine.
/// Never empty for a run that stood for a step.
pub fn blame(result: &CheckResult, covered: &[Covered]) -> Vec<u32> {
    if covered.len() <= 1 { return covered.iter().map(|c| c.id).collect(); }
    let owns = |c: &Covered| result.files.iter().any(|f| c.files.is_some_and(|l| in_scope(f, l)) || c.touched.iter().any(|t| t == f));
    let owners: Vec<u32> = covered.iter().filter(|c| owns(c)).map(|c| c.id).collect();
    if !owners.is_empty() { return owners; }
    covered.iter().max_by(|a, b| a.at.total_cmp(&b.at).then(a.id.cmp(&b.id))).map(|c| vec![c.id]).unwrap_or_default()
}

/// How long this project's check usually takes: the median of its last passing runs (seconds). None = no passing run yet.
pub fn usual(pass_secs: &[u32]) -> Option<u32> {
    let mut v = pass_secs.to_vec();
    v.sort_unstable();
    v.get(v.len().checked_sub(1)? / 2).copied()
}

/// How long a shared check may run: the board's `Check-timeout:`, else three times the usual run (10 minutes to an hour), else 10 minutes.
pub fn limit(explicit: Option<u32>, usual: Option<u32>) -> Duration {
    match (explicit, usual) {
        (Some(s), _) => Duration::from_secs(s as u64),
        (None, Some(u)) => Duration::from_secs((u as u64 * 3).clamp(CHECK_TIMEOUT.as_secs(), 3600)),
        (None, None) => CHECK_TIMEOUT,
    }
}

/// A run that is well past the usual time (twice it, and at least 3 minutes over): worth telling the user.
pub fn overdue(elapsed_secs: u64, usual: Option<u32>) -> bool { usual.is_some_and(|u| elapsed_secs > (u as u64 * 2).max(u as u64 + 180)) }

/// The last line of a timed-out check's output when its limit wasn't the default (`mark_timeout`).
const TIMEOUT_MARK: &str = "[stopped at the check's time limit: ";

/// Note in a timed-out result how long the check was given (only when that isn't `CHECK_TIMEOUT`), for the texts that name it.
pub fn mark_timeout(r: &mut CheckResult, limit: Duration) {
    if r.outcome == Outcome::TimedOut && limit != CHECK_TIMEOUT { r.tail = format!("{}\n{TIMEOUT_MARK}{} minutes]", r.tail.trim_end(), mins(limit.as_secs())).trim_start().to_string(); }
}

/// Seconds as whole minutes, to the nearest one.
pub fn mins(secs: u64) -> u64 { (secs + 30) / 60 }

/// How many minutes a timed-out check was given: what `mark_timeout` noted, else the default.
pub fn timed_out_mins(r: &CheckResult) -> u64 {
    r.tail.lines().last().and_then(|l| l.strip_prefix(TIMEOUT_MARK)).and_then(|l| l.split(' ').next()).and_then(|n| n.parse().ok()).unwrap_or(CHECK_TIMEOUT.as_secs() / 60)
}

// ---------- escalation ----------

/// One rung up: effort low -> medium -> high -> xhigh, then the same effort on Opus, then None (pause). No/unknown effort counts as medium
/// (Claude Code's default). A model that is already Opus (or Fable, which is above it) is the top. Returns (effort, model) of the next attempt.
pub fn next_rung(effort: Option<&str>, model: Option<&str>) -> Option<(String, Option<String>)> {
    let e = effort.map(|e| e.trim().to_ascii_lowercase());
    let top = model.is_some_and(|m| { let m = m.to_ascii_lowercase(); m.contains("opus") || m.contains("fable") });
    let up = match e.as_deref() {
        Some("low") => "medium",
        Some("high") => "xhigh",
        Some("xhigh") => return (!top).then(|| ("xhigh".to_string(), Some("opus".to_string()))),
        _ => "high", // Some("medium"), None, anything else
    };
    Some((up.to_string(), model.map(str::to_string)))
}

/// The chat's current attempt at a step. A retry starts a new attempt with no fix rounds used.
#[derive(Clone, Debug, PartialEq)]
pub struct Attempt { /** times its check was started again after a crash cut it short, since the last one that gave a result */ pub restarts: u32, pub effort: Option<String>, pub model: Option<String>, pub fixes: u32, /** checks run again since the last fix because the failure looked like no code's fault */ pub reruns: u32, /** times the reviewer's doubt went back to the chat (`Action::Ask`) */ pub asks: u32, /** times in a row the chat was told to carry on after an API error (`Action::Resume`); a turn that ends normally starts the count again */ pub resumes: u32 }

impl Attempt {
    pub fn new(effort: Option<&str>, model: Option<&str>) -> Attempt { Attempt { restarts: 0, effort: effort.map(str::to_string), model: model.map(str::to_string), fixes: 0, reruns: 0, asks: 0, resumes: 0 } }
    /// Record what `decide` said once it has been carried out.
    pub fn apply(&mut self, a: &Action) {
        match a {
            Action::Fix { .. } => { self.fixes += 1; self.reruns = 0; }
            Action::Retry { effort, model } => { self.effort = Some(effort.clone()); self.model = model.clone(); self.fixes = 0; self.reruns = 0; self.asks = 0; self.resumes = 0; self.restarts = 0; }
            Action::Recheck => self.reruns += 1,
            Action::Ask { .. } => self.asks += 1,
            Action::Resume => self.resumes += 1,
            Action::Done | Action::WaitForSiblings | Action::Pause { .. } => {}
        }
    }
}

/// How the step's chat ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// It finished its turn normally: the check decides.
    Finished,
    /// It stopped early or crashed (no result, an error, gave up): the check isn't run, the step is retried one level up.
    StoppedEarly,
    /// Its turn stopped on an API error (server error, overloaded, no network): the same chat carries on where it was.
    ApiError,
    /// Its turn stopped because Claude Code isn't logged in: nothing gets further before the user logs in.
    LoginNeeded,
}

impl End {
    /// How a chat that failed ended, by the API error its transcript stops on (`Summary::api_error`: kind, message; None = no error there).
    pub fn of_failed(api_error: Option<&(String, String)>) -> End {
        match api_error.map(|e| e.0.as_str()) {
            // The API refuses what the chat sends (it grew too long, say): it would refuse it again, so the step needs a new chat.
            None | Some("invalid_request") => End::StoppedEarly,
            Some("authentication_failed") => End::LoginNeeded,
            Some(_) => End::ApiError,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Mark the step [x].
    Done,
    /// Send `prompt` to the same chat, then run the check again when it finishes.
    Fix { prompt: String },
    /// The failure points outside this step's files and siblings are still working: run the check again when they have finished.
    WaitForSiblings,
    /// The check passed but the reviewer doubts the step is finished: send `prompt` (its doubt) to the same chat, then check and review again.
    /// Uses no fix round (`Attempt::asks` counts it).
    Ask { prompt: String },
    /// Start the step again (new chat) at this effort/model.
    Retry { effort: String, model: Option<String> },
    /// Tell the same chat to carry on from where it stopped (an API error ended its turn). Uses no fix round (`Attempt::resumes` counts it).
    Resume,
    /// Stop automation on this step for the user.
    Pause { reason: String },
    /// Run the check again as it is: the failure didn't look like any code's fault (triage said "flaky"). Uses no fix round.
    Recheck,
}

pub struct Input<'a> {
    pub end: End,
    /// The check's result; None = the step has no check (`Check: none` / no line).
    pub result: Option<&'a CheckResult>,
    pub attempt: &'a Attempt,
    /// The step's `Files:` (None = unknown).
    pub files: Option<&'a [String]>,
    /// Another chat in the same repo is still working.
    pub siblings_busy: bool,
    /// The check command, for the fix prompt.
    pub command: &'a str,
    /// The reviewer's word, asked once the check passed; None = no reviewer (off, or the backend goes by the check alone).
    pub verdict: Option<&'a Verdict>,
    /// What the triage call made of a failed check; None = not asked (off, or it didn't answer): the file-name rule decides, as before.
    pub triage: Option<&'a Triage>,
}

/// Whose fault a failed check is, as one API call read its output (`backend/chats.rs` `ask_triage`).
#[derive(Clone, Debug, PartialEq)]
pub enum Triage {
    /// The step's own work (also the answer when it can't tell): the output goes back to its chat.
    Mine,
    /// Other work in the repo broke it (why).
    Other(String),
    /// Nothing in the code: network, a locked file, a missing tool, a timeout with no error (why).
    Flaky(String),
}

/// The program a failed build couldn't write because it is running (Windows locks a running exe): the linker's LNK1104 on an `.exe` or
/// `.dll`, as when another chat's `cargo test` still runs the same test exe. None when the output has any other error too, and for a
/// LNK1104 on a `.lib`/`.obj` (a missing library: that is the code's).
pub fn locked_exe(r: &CheckResult) -> Option<&str> {
    if !matches!(r.outcome, Outcome::Exited(c) if c != 0) { return None; }
    let mut found = None;
    for l in r.tail.lines().map(str::trim) {
        if l.starts_with("error") && !l.starts_with("error: linking with") && !l.starts_with("error: could not compile") { return None; }
        let l = l.strip_prefix("= note: ").unwrap_or(l);
        if !l.starts_with("LINK : fatal error LNK1104:") { continue; }
        let path = l.split('\'').nth(1)?;
        let low = path.to_ascii_lowercase();
        if !low.ends_with(".exe") && !low.ends_with(".dll") { return None; }
        found = Some(path);
    }
    found
}

/// What `locked_exe` means for the step: nothing in its code, run the check again. No API call needed.
pub fn locked_triage(r: &CheckResult) -> Option<Triage> {
    let path = locked_exe(r)?;
    Some(Triage::Flaky(format!("{} couldn't be rebuilt because it was still running, maybe in another chat's test run", path.rsplit(['\\', '/']).next().unwrap_or(path))))
}

/// How long a check that hit a locked exe waits for it before it runs again.
pub const UNLOCK_WAIT: Duration = Duration::from_secs(5 * 60);

/// Wait until nothing runs `path` any more (it can be opened for writing, or is gone), at most `max` or until `stop` (blocks: the check's thread only).
pub fn wait_unlocked(path: &str, max: Duration, stop: impl Fn() -> bool) {
    let end = Instant::now() + max;
    // 32 = ERROR_SHARING_VIOLATION. (Opened without truncating: the file isn't changed.)
    while std::fs::OpenOptions::new().write(true).open(path).is_err_and(|e| e.raw_os_error() == Some(32)) && Instant::now() < end && !stop() { std::thread::sleep(Duration::from_millis(250)); }
}

/// A step its chat already ticked off goes back to "in progress" when the gate stops on it for the user with the work unproven: the reviewer
/// asked for a look, or its check failed and wasn't sent back for a fix (a flaky failure that came twice). Else the next stage would start on it.
pub fn reopens(action: &Action, verdict: Option<&Verdict>, triage: Option<&Triage>, check_failed: bool) -> bool {
    // (A doubt that goes back to the chat reopens too: the message may be held by the plan limit, and the step must not stay ticked meanwhile.)
    matches!(action, Action::Ask { .. }) || matches!(action, Action::Pause { reason } if reason.starts_with(COULD_NOT_RUN)) || matches!(action, Action::Pause { .. }) && (matches!(verdict, Some(Verdict::Review(_) | Verdict::Doubt(_))) || (check_failed && matches!(triage, Some(Triage::Flaky(_)))))
}

/// A failure that looks like no code's fault is run again this many times (per fix round) before the step waits for the user.
pub const MAX_RERUNS: u32 = 1;

/// What the reviewer said about a step whose chat finished and whose check passed (one API call with no tools: `backend/chats.rs` `ask_judge`).
/// It only ever leads to the step being ticked off or paused for the user; it never edits the plan.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Done,
    /// Done, but something the step's text asked to verify was not (what, one line): ticked off as `Done`; the text is kept with the step's chat.
    Unverified(String),
    /// A person should look (why, one line): the step waits for the user at once.
    Review(String),
    /// The reviewer answered "review" (why) and the chat isn't waiting on the user: the chat gets the doubt first (`MAX_ASKS` times),
    /// and only a doubt that is still there after its answer waits for the user.
    Doubt(String),
    /// It could not be asked (why): the step is never ticked off on its word.
    Unavailable(String),
}

/// How a pause reason starts when the check itself couldn't run.
const COULD_NOT_RUN: &str = "the check could not run: ";

/// How a pause reason starts when the reviewer asked for it (the board words such a step "Needs review").
pub const REVIEW_SAYS: &str = "the reviewer says: ";

pub fn decide(i: &Input) -> Action {
    match i.end {
        End::Finished => {}
        End::StoppedEarly => return escalate(i.attempt, "stopped early"),
        // Neither is the step's difficulty: a new chat one level up would throw its work away and stop on the same error.
        End::ApiError if i.attempt.resumes < MAX_RESUMES => return Action::Resume,
        End::ApiError => return Action::Pause { reason: "its chat keeps stopping on an API error; use \"Retry\" to go on in the same chat when that is over".into() },
        End::LoginNeeded => return Action::Pause { reason: "its chat stopped because Claude Code isn't logged in; log in, then use \"Retry\" to go on in the same chat".into() },
    }
    let Some(r) = i.result else { return reviewed(i) };
    if r.passed() { return reviewed(i); }
    if let Outcome::NotStarted(why) = &r.outcome { return Action::Pause { reason: format!("{COULD_NOT_RUN}{why}") }; }
    if let Some(Triage::Flaky(why)) = i.triage {
        return if i.attempt.reruns < MAX_RERUNS { Action::Recheck } else { Action::Pause { reason: format!("the check keeps failing on something that doesn't look like the step's code ({why}); sort that out, then use \"Re-run check\"") } };
    }
    // A sibling chat in the repo can break the check: wait for siblings and look again. Whose fault it is: the triage's word when there is one,
    // else the rule (nothing the check names is this step's). Never without a busy sibling: the wait would end at once and check again, for ever.
    // (`r` is the run in the project folder, also when it failed on a clean copy too: that one may name files only because something git ignores is missing.)
    let others = match i.triage { Some(Triage::Mine) => false, Some(Triage::Other(_)) => true, _ => all_outside(r, i.files) };
    if i.siblings_busy && others { return Action::WaitForSiblings; }
    if i.attempt.fixes < MAX_FIX_ROUNDS { return Action::Fix { prompt: fix_prompt(i.command, r, i.attempt.fixes + 1) }; }
    escalate(i.attempt, "the check still fails after the fixes")
}

/// A chat that stops on an API error is told to carry on this many times in a row before the step waits for the user.
pub const MAX_RESUMES: u32 = 3;

/// The reviewer's doubt goes back to the step's chat this many times (per attempt) before the step waits for the user.
pub const MAX_ASKS: u32 = 1;

/// The check passed (or there is none): the reviewer has the last word. Its "review" uses no fix round and no retry: the chat is asked
/// once to finish or explain (`Verdict::Doubt`), then the step waits for the user.
fn reviewed(i: &Input) -> Action {
    match i.verdict {
        Some(Verdict::Doubt(why)) if i.attempt.asks < MAX_ASKS => Action::Ask { prompt: ask_prompt(why) },
        Some(Verdict::Doubt(why)) => Action::Pause { reason: format!("{REVIEW_SAYS}{why}") },
        Some(Verdict::Review(why)) => Action::Pause { reason: format!("{REVIEW_SAYS}{why}") },
        Some(Verdict::Unavailable(why)) => Action::Pause { reason: format!("the reviewer could not be asked ({why}); look at it yourself, then use \"Mark done\" or \"Review again\"") },
        Some(Verdict::Done | Verdict::Unverified(_)) | None => Action::Done,
    }
}

fn escalate(a: &Attempt, why: &str) -> Action {
    match next_rung(a.effort.as_deref(), a.model.as_deref()) {
        Some((effort, model)) => Action::Retry { effort, model },
        None => Action::Pause { reason: format!("{why}; already at the top effort on Opus") },
    }
}

/// The message that goes back to the step's chat when its check passed but the reviewer would not tick the step off.
pub fn ask_prompt(why: &str) -> String {
    format!("The board's reviewer read how this step's chat ended and would not mark the step done: {why}\n\nIf part of the step is not finished, finish it now. If part of it can't be finished in this chat, hand it over the way the board rules say (a follow-up step that needs this one, and a Done/Left note on this step). If the step is in fact finished, change nothing.\n\nEither way, end with a short report the reviewer can go by: what was done for each part of the step, why any file outside the step's own was edited, what was verified and what wasn't. Don't ask the user anything unless only they can decide it. If the reviewer still isn't satisfied after this, the step waits for the user.")
}

/// The message that goes back to the step's chat when the check fails.
pub fn fix_prompt(command: &str, r: &CheckResult, round: u32) -> String {
    let what = match &r.outcome {
        Outcome::Exited(c) => format!("failed (exit code {c})"),
        Outcome::TimedOut => format!("did not finish within {} minutes and was stopped", timed_out_mins(r)),
        Outcome::NotStarted(m) => format!("could not start: {m}"),
    };
    // (Without the note `mark_timeout` left: the minutes are in the sentence already.)
    let tail = r.tail.rfind(TIMEOUT_MARK).filter(|i| !r.tail[*i..].contains('\n')).map_or(r.tail.as_str(), |i| &r.tail[..i]).trim_end();
    let tail = if tail.trim().is_empty() { "(no output)" } else { tail };
    format!("The check `{command}` {what} (fix {round} of {MAX_FIX_ROUNDS}). Fix what it reports in your step's files, run the check yourself, and stop when it passes. Last output:\n```\n{tail}\n```")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn res(outcome: Outcome, files: &[&str]) -> CheckResult { CheckResult { outcome, tail: "boom".into(), files: files.iter().map(|s| s.to_string()).collect() } }
    fn failed(files: &[&str]) -> CheckResult { res(Outcome::Exited(101), files) }
    fn fs(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }
    fn input<'a>(end: End, result: Option<&'a CheckResult>, attempt: &'a Attempt, files: Option<&'a [String]>, siblings_busy: bool) -> Input<'a> {
        Input { end, result, attempt, files, siblings_busy, command: "cargo test", verdict: None, triage: None }
    }

    #[test]
    fn triage_decides_whose_failure_it_is() {
        let (bad_mine, bad_out) = (failed(&["src/a.rs"]), failed(&["src/z.rs"]));
        let files = fs(&["src/a.rs"]);
        let dec = |r: &CheckResult, a: &Attempt, busy: bool, t: Option<&Triage>| decide(&Input { triage: t, ..input(End::Finished, Some(r), a, Some(&files), busy) });
        let a = Attempt::new(Some("low"), None);
        let (mine, other, flaky) = (Triage::Mine, Triage::Other("src/z.rs is step 4's".into()), Triage::Flaky("crates.io timed out".into()));
        // "mine" beats the file-name rule; "other" waits only while a sibling works (else the chat gets it, as before).
        assert_eq!(dec(&bad_out, &a, true, None), Action::WaitForSiblings);
        assert!(matches!(dec(&bad_out, &a, true, Some(&mine)), Action::Fix { .. }));
        assert_eq!(dec(&bad_mine, &a, true, Some(&other)), Action::WaitForSiblings);
        assert!(matches!(dec(&bad_mine, &a, false, Some(&other)), Action::Fix { .. }), "no busy sibling: never a wait");
        // "flaky": the check runs again once without a fix round, then the step waits for the user. A fix round gives the re-run back.
        assert_eq!(dec(&bad_mine, &a, false, Some(&flaky)), Action::Recheck);
        let mut b = a.clone(); b.apply(&Action::Recheck);
        assert_eq!((b.fixes, b.reruns), (0, 1));
        assert!(matches!(dec(&bad_mine, &b, true, Some(&flaky)), Action::Pause { reason } if reason.contains("crates.io timed out")));
        assert!(matches!(dec(&bad_mine, &b, false, Some(&mine)), Action::Fix { .. }));
        b.apply(&Action::Fix { prompt: String::new() });
        assert_eq!((b.fixes, b.reruns), (1, 0));
        // A step its chat had ticked off is opened again when the flaky failure pauses it (and when the reviewer asks for a look), not otherwise.
        let mut again = a.clone(); again.apply(&Action::Recheck);
        let pause = dec(&bad_mine, &again, true, Some(&flaky));
        assert!(reopens(&pause, None, Some(&flaky), true) && reopens(&Action::Pause { reason: "x".into() }, Some(&Verdict::Review("y".into())), None, false));
        assert!(!reopens(&Action::Recheck, None, Some(&flaky), true) && !reopens(&Action::Pause { reason: "x".into() }, None, Some(&mine), true) && !reopens(&Action::Pause { reason: "x".into() }, Some(&Verdict::Unavailable("z".into())), None, false) && !reopens(&Action::Done, Some(&Verdict::Done), None, false));
        // A check that passed or couldn't start isn't triaged.
        assert_eq!(dec(&res(Outcome::Exited(0), &[]), &a, false, Some(&flaky)), Action::Done);
        assert!(matches!(dec(&res(Outcome::NotStarted("no shell".into()), &[]), &a, false, Some(&flaky)), Action::Pause { .. }));
    }

    #[test]
    fn a_locked_test_exe_is_never_a_fix_prompt() {
        let out = |tail: &str| CheckResult { outcome: Outcome::Exited(101), tail: tail.into(), files: vec!["src/a.rs".into()] };
        // As cargo prints it when another `cargo test` still runs the exe.
        let real = r#"   Compiling catz-code v0.1.0 (F:\Catz Code)
error: linking with `link.exe` failed: exit code: 1104
  |
  = note: "C:\\Program Files (x86)\\Microsoft Visual Studio\\link.exe" "/NOLOGO" "<28 object files omitted>"
  = note: some arguments are omitted. use `--verbose` to show all linker arguments
  = note: LINK : fatal error LNK1104: cannot open file 'F:\Catz Code\target\debug\deps\catz_code-ec631b85.exe'

error: could not compile `catz-code` (bin "catz-code" test) due to 1 previous error"#;
        let r = out(real);
        assert_eq!(locked_exe(&r), Some(r"F:\Catz Code\target\debug\deps\catz_code-ec631b85.exe"));
        let t = locked_triage(&r);
        assert!(matches!(&t, Some(Triage::Flaky(w)) if w.starts_with("catz_code-ec631b85.exe ")), "{t:?}");
        // The check runs again; still locked: the step waits for the user. No fix round is used either time.
        let mut a = Attempt::new(Some("low"), None);
        let files = fs(&["src/a.rs"]);
        let dec = |a: &Attempt| decide(&Input { triage: t.as_ref(), ..input(End::Finished, Some(&r), a, Some(&files), false) });
        assert_eq!(dec(&a), Action::Recheck);
        a.apply(&Action::Recheck);
        let act = dec(&a);
        assert!(matches!(act, Action::Pause { .. }) && a.fixes == 0 && reopens(&act, None, t.as_ref(), true), "{act:?}");
        // Not a locked exe: a missing library, another error beside it, a test that only prints the words, a run that passed or timed out.
        assert_eq!(locked_triage(&out(&real.replace("ec631b85.exe'", "ec631b85.lib'"))), None);
        assert_eq!(locked_triage(&out(&format!("error[E0308]: mismatched types\n --> src/a.rs:1:1\n{real}"))), None);
        assert_eq!(locked_triage(&out("assertion failed: LINK : fatal error LNK1104: cannot open file 'x.exe'\nerror: test failed, to rerun pass `--bin x`")), None);
        assert_eq!(locked_triage(&CheckResult { outcome: Outcome::Exited(0), ..r.clone() }), None);
        assert_eq!(locked_triage(&CheckResult { outcome: Outcome::TimedOut, ..r.clone() }), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_running_exe_is_waited_for() {
        use std::os::windows::process::CommandExt;
        let exe = std::env::temp_dir().join(format!("catz-locked-{}.exe", std::process::id()));
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &exe).unwrap();
        let path = exe.to_string_lossy().into_owned();
        let mut child = Command::new(&exe).args(["-n", "30", "127.0.0.1"]).creation_flags(crate::util::CREATE_NO_WINDOW).stdout(Stdio::null()).spawn().unwrap();
        // Still running: it waits as long as it may, and stops when told to.
        let t = Instant::now(); wait_unlocked(&path, Duration::from_millis(600), || false); let waited = t.elapsed();
        let t = Instant::now(); wait_unlocked(&path, Duration::from_secs(20), || true); let told = t.elapsed();
        let _ = child.kill(); let _ = child.wait();
        // Over, or no such file: it goes on.
        let t = Instant::now(); wait_unlocked(&path, Duration::from_secs(20), || false); let over = t.elapsed();
        let _ = std::fs::remove_file(&exe);
        let t = Instant::now(); wait_unlocked(&path, Duration::from_secs(20), || false); let gone = t.elapsed();
        assert!(waited >= Duration::from_millis(600), "{waited:?}");
        assert!([told, over, gone].iter().all(|d| *d < Duration::from_secs(10)), "{told:?} {over:?} {gone:?}");
    }

    #[test]
    fn the_reviewer_has_the_last_word_only_after_a_pass() {
        let a = Attempt::new(Some("low"), None);
        let (ok, bad) = (res(Outcome::Exited(0), &[]), failed(&["src/a.rs"]));
        let with = |r: Option<&CheckResult>, v: &Verdict| decide(&Input { verdict: Some(v), ..input(End::Finished, r, &a, None, false) });
        assert_eq!(with(Some(&ok), &Verdict::Done), Action::Done);
        assert_eq!(with(None, &Verdict::Done), Action::Done);
        // Done with something unverified is still done: ticked off, never opened again.
        let un = Verdict::Unverified("the click".into());
        assert_eq!((with(Some(&ok), &un), with(None, &un)), (Action::Done, Action::Done));
        assert!(matches!(with(Some(&bad), &un), Action::Fix { .. }));
        assert!(!reopens(&Action::Done, Some(&un), None, false) && !reopens(&Action::Pause { reason: "x".into() }, Some(&un), None, false));
        assert_eq!(with(Some(&ok), &Verdict::Review("tests were skipped".into())), Action::Pause { reason: format!("{REVIEW_SAYS}tests were skipped") });
        assert!(matches!(with(Some(&ok), &Verdict::Unavailable("this month's API cap is reached".into())), Action::Pause { reason } if reason.contains("API cap") && !reason.starts_with(REVIEW_SAYS)), "never done on a reviewer that didn't answer");
        // A failing check is the chat's to fix first: the reviewer isn't what decides.
        assert!(matches!(with(Some(&bad), &Verdict::Done), Action::Fix { .. }));
        // A review costs no fix round and doesn't climb the ladder.
        let top = Attempt { restarts: 0, effort: Some("xhigh".into()), model: Some("opus".into()), fixes: MAX_FIX_ROUNDS, reruns: 0, asks: 0, resumes: 0 };
        assert_eq!(decide(&Input { verdict: Some(&Verdict::Done), ..input(End::Finished, Some(&ok), &top, None, false) }), Action::Done);
        assert!(matches!(decide(&Input { verdict: Some(&Verdict::Done), ..input(End::StoppedEarly, None, &a, None, false) }), Action::Retry { .. }));
    }

    #[test]
    fn a_doubt_goes_back_to_the_chat_once_before_the_step_waits_for_the_user() {
        let mut a = Attempt { restarts: 0, effort: Some("xhigh".into()), model: Some("opus".into()), fixes: MAX_FIX_ROUNDS, reruns: 0, asks: 0, resumes: 0 };
        let (ok, bad, doubt) = (res(Outcome::Exited(0), &[]), failed(&["src/a.rs"]), Verdict::Doubt("never says the tiers were done".into()));
        let with = |a: &Attempt, r: Option<&CheckResult>| decide(&Input { verdict: Some(&doubt), ..input(End::Finished, r, a, None, false) });
        // The first doubt is the chat's to answer, at any effort and with every fix round used: it costs neither.
        let act = with(&a, Some(&ok));
        assert!(matches!(&act, Action::Ask { prompt } if prompt.contains("never says the tiers were done")), "{act:?}");
        assert!(reopens(&act, Some(&doubt), None, false));
        a.apply(&act);
        assert_eq!((a.asks, a.fixes, a.effort.as_deref()), (1, MAX_FIX_ROUNDS, Some("xhigh")));
        // Still there after the chat's answer: the step waits for the user, worded as a review, and opens again.
        let act = with(&a, Some(&ok));
        assert_eq!(act, Action::Pause { reason: format!("{REVIEW_SAYS}never says the tiers were done") });
        assert!(reopens(&act, Some(&doubt), None, false));
        // The same for a step with no check; a failing check is still the check's business; a new attempt may be asked again.
        assert!(matches!(with(&Attempt::new(None, None), None), Action::Ask { .. }) && matches!(with(&a, None), Action::Pause { .. }));
        assert!(matches!(with(&Attempt::new(None, None), Some(&bad)), Action::Fix { .. }));
        a.apply(&Action::Retry { effort: "xhigh".into(), model: None });
        assert_eq!(a.asks, 0);
    }

    // ----- decide -----

    #[test]
    fn pass_is_done_and_no_check_is_done() {
        let a = Attempt::new(Some("low"), None);
        let ok = res(Outcome::Exited(0), &[]);
        assert_eq!(decide(&input(End::Finished, Some(&ok), &a, None, false)), Action::Done);
        assert_eq!(decide(&input(End::Finished, None, &a, None, false)), Action::Done);
    }

    #[test]
    fn fail_sends_a_fix_prompt_twice_then_retries_one_effort_up() {
        let mut a = Attempt::new(Some("medium"), Some("sonnet"));
        let bad = failed(&["src/a.rs"]);
        let files = fs(&["src/a.rs"]);
        for round in 1..=2 {
            let act = decide(&input(End::Finished, Some(&bad), &a, Some(&files), false));
            let Action::Fix { prompt } = &act else { panic!("round {round}: {act:?}") };
            assert!(prompt.contains("cargo test") && prompt.contains("exit code 101") && prompt.contains("boom") && prompt.contains(&format!("fix {round} of 2")));
            a.apply(&act);
        }
        assert_eq!(a.fixes, 2);
        let act = decide(&input(End::Finished, Some(&bad), &a, Some(&files), false));
        assert_eq!(act, Action::Retry { effort: "high".into(), model: Some("sonnet".into()) });
        a.apply(&act);
        assert_eq!((a.effort.as_deref(), a.fixes), (Some("high"), 0), "a retry starts with fresh fix rounds");
        assert!(matches!(decide(&input(End::Finished, Some(&bad), &a, Some(&files), false)), Action::Fix { .. }));
    }

    #[test]
    fn stopped_early_retries_without_running_the_check() {
        let a = Attempt::new(Some("low"), None);
        assert_eq!(decide(&input(End::StoppedEarly, None, &a, None, false)), Action::Retry { effort: "medium".into(), model: None });
        // Even a passing result does not save a chat that stopped early.
        let ok = res(Outcome::Exited(0), &[]);
        assert_eq!(decide(&input(End::StoppedEarly, Some(&ok), &a, None, false)), Action::Retry { effort: "medium".into(), model: None });
    }

    #[test]
    fn an_api_error_carries_on_in_the_same_chat_a_few_times_then_pauses() {
        let e = |k: &str| End::of_failed(Some(&(k.to_string(), "text".to_string())));
        assert_eq!((e("server_error"), e("unknown"), e("authentication_failed"), End::of_failed(None)), (End::ApiError, End::ApiError, End::LoginNeeded, End::StoppedEarly));
        assert_eq!(e("invalid_request"), End::StoppedEarly, "a chat the API refuses (too long) is refused again: only a new one helps");
        let mut a = Attempt::new(Some("low"), None);
        for n in 1..=MAX_RESUMES {
            let act = decide(&input(End::ApiError, None, &a, None, false));
            assert_eq!(act, Action::Resume, "try {n}");
            a.apply(&act);
        }
        assert_eq!((a.resumes, a.fixes, a.effort.as_deref()), (MAX_RESUMES, 0, Some("low")), "same attempt, no fix round used");
        assert!(matches!(decide(&input(End::ApiError, None, &a, None, false)), Action::Pause { .. }), "never a new chat");
        // A login error waits for the user at once; a new attempt gets its tries back.
        assert!(matches!(decide(&input(End::LoginNeeded, None, &Attempt::new(Some("low"), None), None, false)), Action::Pause { .. }));
        a.apply(&Action::Retry { effort: "medium".into(), model: None });
        assert_eq!(a.resumes, 0);
    }

    #[test]
    fn whole_ladder_ends_on_opus_then_pauses() {
        let mut a = Attempt::new(Some("low"), Some("sonnet"));
        let mut seen = vec![];
        loop {
            let act = decide(&input(End::StoppedEarly, None, &a, None, false));
            match &act {
                Action::Retry { effort, model } => seen.push((effort.clone(), model.clone())),
                Action::Pause { reason } => { assert!(reason.contains("stopped early") && reason.contains("Opus")); break; }
                x => panic!("{x:?}"),
            }
            a.apply(&act);
            assert!(seen.len() <= 5, "must terminate");
        }
        assert_eq!(seen, vec![("medium".into(), Some("sonnet".into())), ("high".into(), Some("sonnet".into())), ("xhigh".into(), Some("sonnet".into())), ("xhigh".into(), Some("opus".into()))]);
    }

    #[test]
    fn exhausted_fixes_at_the_top_pause() {
        let a = Attempt { restarts: 0, effort: Some("xhigh".into()), model: Some("opus".into()), fixes: MAX_FIX_ROUNDS, reruns: 0, asks: 0, resumes: 0 };
        let bad = failed(&[]);
        let act = decide(&input(End::Finished, Some(&bad), &a, None, false));
        let Action::Pause { reason } = act else { panic!("{act:?}") };
        assert!(reason.contains("still fails"));
    }

    #[test]
    fn check_that_cannot_start_pauses_at_once() {
        let a = Attempt::new(Some("low"), None);
        let r = res(Outcome::NotStarted("no such folder".into()), &[]);
        let Action::Pause { reason } = decide(&input(End::Finished, Some(&r), &a, None, false)) else { panic!() };
        assert!(reason.contains("no such folder"));
    }

    #[test]
    fn timeout_is_a_failure_with_a_fix_prompt() {
        let a = Attempt::new(Some("low"), None);
        let r = res(Outcome::TimedOut, &[]);
        let Action::Fix { prompt } = decide(&input(End::Finished, Some(&r), &a, None, false)) else { panic!() };
        assert!(prompt.contains("10 minutes"));
    }

    #[test]
    fn sibling_breakage_waits_instead_of_blaming_the_step() {
        let a = Attempt::new(Some("low"), None);
        let files = fs(&["src/gate.rs"]);
        let other = failed(&["src/board.rs", "src/history.rs"]);
        assert_eq!(decide(&input(End::Finished, Some(&other), &a, Some(&files), true)), Action::WaitForSiblings);
        // Siblings are done and it still fails: now the step is blamed.
        assert!(matches!(decide(&input(End::Finished, Some(&other), &a, Some(&files), false)), Action::Fix { .. }));
        // Any one of the named files is this step's: blamed at once.
        let mixed = failed(&["src/board.rs", "src/gate.rs"]);
        assert!(matches!(decide(&input(End::Finished, Some(&mixed), &a, Some(&files), true)), Action::Fix { .. }));
        // Output names no file / the step's list is unknown: can't say it is a sibling's.
        assert!(matches!(decide(&input(End::Finished, Some(&failed(&[])), &a, Some(&files), true)), Action::Fix { .. }));
        assert!(matches!(decide(&input(End::Finished, Some(&other), &a, None, true)), Action::Fix { .. }));
        // `Files: none` = edits nothing, so every named file is a sibling's.
        assert_eq!(decide(&input(End::Finished, Some(&other), &a, Some(&[]), true)), Action::WaitForSiblings);
    }

    #[test]
    fn waiting_does_not_use_up_a_fix_round() {
        let mut a = Attempt::new(Some("low"), None);
        a.apply(&Action::WaitForSiblings);
        assert_eq!(a.fixes, 0);
    }

    // ----- ladder -----

    #[test]
    fn next_rung_cases() {
        let up = |e: Option<&str>, m: Option<&str>| next_rung(e, m);
        assert_eq!(up(Some("low"), None), Some(("medium".into(), None)));
        assert_eq!(up(Some("Medium"), Some("haiku")), Some(("high".into(), Some("haiku".into()))));
        assert_eq!(up(Some("high"), None), Some(("xhigh".into(), None)));
        assert_eq!(up(None, None), Some(("high".into(), None)));
        assert_eq!(up(Some("weird"), None), Some(("high".into(), None)));
        assert_eq!(up(Some("xhigh"), None), Some(("xhigh".into(), Some("opus".into()))));
        assert_eq!(up(Some("xhigh"), Some("sonnet")), Some(("xhigh".into(), Some("opus".into()))));
        assert_eq!(up(Some("xhigh"), Some("opus")), None);
        assert_eq!(up(Some("xhigh"), Some("claude-opus-5-6")), None);
        assert_eq!(up(Some("xhigh"), Some("fable")), None);
        // Opus below xhigh still climbs the effort first.
        assert_eq!(up(Some("low"), Some("opus")), Some(("medium".into(), Some("opus".into()))));
    }

    // ----- files named in output -----

    #[test]
    fn scan_paths_finds_project_files_only() {
        let root = "D:\\Projects\\Claude\\dashboard-native";
        let s = |l: &str| scan_paths(l, root);
        assert_eq!(s("error[E0425]: cannot find value `x` in this scope\n"), Vec::<String>::new());
        assert_eq!(s("  --> src/board.rs:12:5"), vec!["src/board.rs"]);
        assert_eq!(s("thread 'tests::a' panicked at src\\Gate.rs:99:9:"), vec!["src/gate.rs"]);
        assert_eq!(s("at D:\\Projects\\Claude\\dashboard-native\\src\\history.rs:7"), vec!["src/history.rs"]);
        assert_eq!(s("at D:/projects/claude/dashboard-native/src/ui.rs:7:1"), vec!["src/ui.rs"]);
        assert_eq!(s("scripts/statusline.js(14)"), vec!["scripts/statusline.js"]);
        assert_eq!(s("./src/a.rs and src/b.rs, src/a.rs"), vec!["src/a.rs", "src/b.rs"]);
        // Not evidence about the step: outside the project, build output, URLs, versions, docs.
        assert!(s("at C:\\Users\\x\\.cargo\\registry\\src\\index\\foo-1.0\\src\\lib.rs:3").is_empty());
        assert!(s("at /rustc/abc123/library/core/src/panicking.rs:72:5").is_empty());
        assert!(s("see https://doc.rust-lang.org/book/ch01.html").is_empty());
        assert!(s("target/debug/deps/catz_code-1a2b.exe").is_empty());
        assert!(s("Compiling catz-code v0.1.0 (D:\\Projects\\Claude\\dashboard-native) with rustc 1.80.0").is_empty());
        assert!(s("finished in 3.2s").is_empty());
    }

    #[test]
    fn scope_matching() {
        let f = |v: &[&str]| fs(v);
        assert!(in_scope("src/gate.rs", &f(&["src/gate.rs"])));
        assert!(!in_scope("src/gate.rs", &f(&["src/gate"])));
        assert!(in_scope("assets/icons/a.svg", &f(&["assets/icons/"])));
        assert!(in_scope("assets/icons/a.svg", &f(&["assets"])));
        assert!(!in_scope("assets2/a.svg", &f(&["assets"])));
        assert!(in_scope("src/phone.html", &f(&["src/phone.*"])));
        assert!(!in_scope("src/phones.html", &f(&["src/phone.*"])));
        assert!(in_scope("src/deep/ui.rs", &f(&["ui.rs"])), "a bare name is that name in any folder");
        assert!(!in_scope("src/guide.rs", &f(&["ui.rs"])));
        assert!(in_scope("src/x/y.rs", &f(&["src/*"])));
        assert!(in_scope("src/home.rs", &f(&["src/a.rs", "src/home*"])));
        assert!(!in_scope("src/home.rs", &[]));
        assert!(in_scope("src/foo.bak-1", &f(&["*.bak-*"])));
    }

    #[test]
    fn all_outside_rules() {
        let files = fs(&["src/gate.rs"]);
        assert!(all_outside(&failed(&["src/a.rs"]), Some(&files)));
        assert!(!all_outside(&failed(&["src/a.rs", "src/gate.rs"]), Some(&files)));
        assert!(!all_outside(&failed(&[]), Some(&files)));
        assert!(!all_outside(&failed(&["src/a.rs"]), None));
    }

    // ----- tilde -----

    #[test]
    fn tilde_expands_per_word() {
        let h = "C:\\Users\\me";
        assert_eq!(expand_tilde("~/.cargo/bin/cargo check && ~/.cargo/bin/cargo test", h), "C:\\Users\\me\\.cargo\\bin\\cargo check && C:\\Users\\me\\.cargo\\bin\\cargo test");
        assert_eq!(expand_tilde("echo a~b ~x ~", h), "echo a~b ~x C:\\Users\\me");
        assert_eq!(expand_tilde("cargo test --manifest-path ~/p/Cargo.toml", h), "cargo test --manifest-path C:\\Users\\me\\p\\Cargo.toml");
        assert_eq!(expand_tilde("~/bin/x", "C:\\Users\\my name"), "\"C:\\Users\\my name\\bin\\x\"");
        assert_eq!(expand_tilde("npm test", h), "npm test");
    }

    #[test]
    fn whose_uncommitted_files_they_are() {
        let dirty = fs(&["board.md", "src/a.rs", "src/b.rs", "docs/x.md"]);
        let l = Loose::of(&dirty, &fs(&["docs/x.md"]), Some(&fs(&["src/a.rs"])));
        assert_eq!((l.own.clone(), l.others.clone()), (fs(&["src/a.rs", "docs/x.md"]), fs(&["src/b.rs"])));
        assert!(!l.clean_tells(), "its own work isn't in the last commit");
        let n = l.note(None).unwrap();
        assert!(n.contains("not known to be yours: src/b.rs.") && n.contains("message that chat to commit them or take them out") && n.contains("(src/a.rs, docs/x.md) kept the check"), "{n}");
        // All of its own is committed: a clean copy can tell. A folder or wildcard from a shell command counts as touched.
        let l = Loose::of(&dirty[..3], &[], Some(&fs(&["src/c.rs"])));
        assert!(l.clean_tells() && l.note(Some(("abc1234", &failed(&[])))).is_some_and(|n| n.contains("clean copy of the last commit (abc1234) as well") && n.contains("```\nboom\n```")));
        assert!(Loose::of(&dirty, &fs(&["src", "docs/*.md"]), None).others.is_empty());
        // Nothing is known about the step's files: its own work may be among them. Only its own, or nothing: no second run either.
        assert!(!Loose::of(&dirty, &[], None).clean_tells() && Loose::of(&dirty, &[], Some(&[])).clean_tells());
        let l = Loose::of(&dirty[..1], &[], Some(&[]));
        assert!(!l.clean_tells() && l.note(None).is_none());
    }

    #[test]
    fn what_is_worth_a_clean_run() {
        let w = |r: &CheckResult, cmd: &str| clean_worth(r, cmd, "C:\\demo\\app");
        assert!(w(&failed(&[]), "cargo test") && w(&res(Outcome::NotStarted("not found".into()), &[]), "bash check.sh"));
        assert!(!w(&res(Outcome::Exited(0), &[]), "cargo test") && !w(&res(Outcome::TimedOut, &[]), "cargo test"));
        assert!(!w(&failed(&[]), "cargo test --manifest-path c:/Demo/App/Cargo.toml") && !w(&failed(&[]), "bash /c/demo/app/check.sh"));
        let home = crate::util::home().join("app").to_string_lossy().into_owned();
        assert!(!clean_worth(&failed(&[]), "cargo test --manifest-path ~/app/Cargo.toml", &home));
        assert!(!w(&CheckResult { outcome: Outcome::NotStarted("no folder".into()), tail: String::new(), files: vec![] }, "cargo test"));
    }

    #[test]
    fn a_command_that_is_not_found_is_no_failure_of_the_code() {
        let d = std::env::temp_dir().to_string_lossy().into_owned();
        let t = Duration::from_secs(60);
        for cmd in ["catz-no-such-program --test", "echo a && catz-no-such-program", "exit 127", "exit 9009"] {
            let r = run(&d, cmd, t);
            assert!(matches!(&r.outcome, Outcome::NotStarted(w) if w.contains("was not found")), "{cmd}: {r:?}");
            let act = decide(&input(End::Finished, Some(&r), &Attempt::new(None, None), None, false));
            assert!(matches!(&act, Action::Pause { reason } if reason.starts_with("the check could not run: ")) && reopens(&act, None, None, true), "a ticked step opens again");
        }
        // A program that a script of the check calls isn't there: the step's chat can fix that.
        assert_eq!(cant_run("npm test", 1, "> run\n'jset' is not recognized as an internal or external command,\noperable program or batch file."), None);
        // Named through a variable: cmd.exe says it with the variable filled in.
        let r = run(&d, "%SystemRoot%\\catz-no-such-program --test", t);
        assert!(matches!(&r.outcome, Outcome::NotStarted(_)), "{r:?}");
        let var = |k: &str| (k == "A").then(|| "x y".to_string());
        assert_eq!([expand_vars("%A%\\b 50% %B% %A%", var), expand_vars("%%A%", var), expand_vars("a%", var)], ["x y\\b 50% %B% x y", "%x y", "a%"]);
        let env = |k: &str| match k { "PATH" => Some("C:\\Demo\\VS code (x86)\\bin".to_string()), "TOOL" => Some("frob".into()), "QUOTED" => Some("\"frob\"".into()), "ARGS" => Some("frob --x".into()), "EXT" => Some(".cmd".into()), "DIR" => Some("C:\\Demo".into()), _ => None };
        // (What cmd.exe itself prints for each, tried on Windows 11.)
        for (c, p) in [("%TOOL% --test", "frob"), ("%DIR%\\x\\frob --test", "C:\\Demo\\x\\frob"), ("\"%TOOL%\" --test", "\"frob\""), ("%TOOL%>out.txt", "frob"), ("%ARGS% x", "frob"), ("%QUOTED% --test", "\"frob\""), ("frob%EXT% --test", "frob.cmd"), ("%NOPE% x", "%NOPE%"),
            ("./frob x", "."), ("bin/frob.sh", "bin"), ("frob,x", "frob"), ("@frob x", "frob"), ("fr^ob x", "frob"), ("2>nul frob x", "frob"), ("> nul frob x", "frob"), ("npm test 2>&1 | frob", "frob"), ("npm test&&frob", "frob"), ("(cd x && frob)", "frob"),
            ("call frob x", "frob"), ("cmd /c frob x", "frob"), ("if exist a.txt (npm test) else frob x", "frob"), ("if exist a.txt (frob x)", "frob"), ("\"my frob\" x", "\"my frob\""), ("call \"my frob\" x", "\"my frob\""),
            ("cmd /c \"frob x\"", "frob"), ("cmd /c \"cd web && frob test\"", "frob"), ("2>&1 frob x", "frob"), ("for /f %i in ('frob x') do echo %i", "frob"), ("`frob` --test", "`frob`"), ("echo \">\"& frob x", "frob"), ("cmd /c \"cd&&frob\"", "frob"), ("cmd /c \"(frob)\"", "frob"), ("cmd /c 2^>^&1 frob x", "frob")] { assert!(names(c, p, env), "{c}"); }
        // Called by a script of the check, not by the check: the code's fault, also when the check has the word as an argument.
        for (c, p) in [("npm test", "\"\""), ("npm run lint", "lint"), ("npm run lint", "\"lint\""), ("cmd /c \"cd web && npm run lint\"", "lint"), ("npm run check -- %ARGS%", "frob"), ("npm run a(b) frob", "frob"), ("npm test >frob", "frob"), ("frobnicate x", "frob"), ("set PATH=%PATH%;tools&& npm test", "code"), ("", "frob")] { assert!(!names(c, p, env), "{c}"); }
        // A test that only prints the words, or fails by itself, did run.
        for cmd in ["exit 1", "echo 'x' is not recognized as an internal or external command, && exit 1"] { assert_eq!(run(&d, cmd, t).outcome, Outcome::Exited(1), "{cmd}"); }
    }

    #[cfg(windows)]
    #[test]
    fn a_check_runs_below_normal_priority() {
        use std::os::windows::io::AsRawHandle;
        let mut c = shell(sleep_cmd()).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
        let p = unsafe { windows_sys::Win32::System::Threading::GetPriorityClass(c.as_raw_handle() as _) };
        kill_tree(&mut c);
        assert_eq!(p, windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS);
    }

    // ----- runner (real shell; temp folder) -----

    fn tmp() -> String {
        let d = std::env::temp_dir().join(format!("gate-test-{}", crate::util::new_uuid()));
        std::fs::create_dir_all(&d).unwrap();
        d.to_string_lossy().into_owned()
    }
    /// Runs for ten minutes, so `STOPPED_BY` can leave a busy PC lots of time (`taskkill` alone can take many seconds there) and
    /// still tell a stopped command from one that was waited for.
    /// A program that is ended while it still starts, or finds no memory, must fail with its exit code and not with a box on the user's screen.
    /// (Asked of a check's shell that never runs: one that did show a box would show it to whoever runs the tests.)
    #[cfg(windows)]
    #[test]
    fn what_a_check_starts_shows_no_error_box() {
        use std::os::windows::{io::AsRawHandle, process::CommandExt};
        #[link(name = "ntdll")]
        unsafe extern "system" { fn NtQueryInformationProcess(process: *mut std::ffi::c_void, class: i32, info: *mut u32, size: u32, len: *mut u32) -> i32; }
        const DEFAULT_HARD_ERROR_MODE: i32 = 12; // its lowest bit is 1 while the boxes are on (the other way round than in `SetErrorMode`)
        let mut c = shell("exit 0").creation_flags(crate::util::CREATE_NO_WINDOW | windows_sys::Win32::System::Threading::CREATE_SUSPENDED).spawn().unwrap();
        let mut mode = 0u32;
        let r = unsafe { NtQueryInformationProcess(c.as_raw_handle(), DEFAULT_HARD_ERROR_MODE, &mut mode, 4, std::ptr::null_mut()) };
        let _ = c.kill();
        let _ = c.wait();
        assert_eq!((r, mode & 1), (0, 0), "mode {mode:#x}");
    }

    fn sleep_cmd() -> &'static str { if cfg!(windows) { "ping -n 600 127.0.0.1 > nul" } else { "sleep 600" } }
    const STOPPED_BY: Duration = Duration::from_secs(90);

    #[test]
    fn shared_run_blame() {
        let (fa, fb) = (fs(&["src/a.rs"]), fs(&["src/b/"]));
        let (ta, tb, none) = (fs(&["src/a.rs", "docs/x.md"]), fs(&["src/b/y.rs"]), fs(&[]));
        let two = [Covered { id: 1, files: Some(&fa), touched: &ta, at: 10.0 }, Covered { id: 2, files: Some(&fb), touched: &tb, at: 20.0 }];
        // The step whose file the output names gets it; the other waits.
        assert_eq!(blame(&failed(&["src/a.rs"]), &two), [1]);
        assert_eq!(blame(&failed(&["src/b/deep/z.rs"]), &two), [2], "a folder in Files: covers what is in it");
        assert_eq!(blame(&failed(&["src/a.rs", "src/b/y.rs"]), &two), [1, 2], "both named: each fixes its own");
        // A file outside every step's Files: goes to the step whose chat changed it.
        assert_eq!(blame(&failed(&["docs/x.md"]), &two), [1]);
        // Nobody's file, or no file at all: the step that finished last, alone.
        assert_eq!(blame(&failed(&["src/other.rs"]), &two), [2]);
        assert_eq!(blame(&failed(&[]), &two), [2]);
        let tie = [Covered { id: 7, files: None, touched: &none, at: 5.0 }, Covered { id: 3, files: None, touched: &none, at: 5.0 }];
        assert_eq!(blame(&failed(&["src/a.rs"]), &tie), [7], "unknown Files: own nothing; a tie goes to the higher step");
        // One step, or none: no choice to make.
        assert_eq!(blame(&failed(&["src/zzz.rs"]), &two[..1]), [1]);
        assert!(blame(&failed(&[]), &[]).is_empty());
    }

    #[test]
    fn timeout_texts_name_the_limit_that_was_used() {
        let mut r = res(Outcome::TimedOut, &[]);
        mark_timeout(&mut r, CHECK_TIMEOUT);
        assert_eq!((r.tail.as_str(), timed_out_mins(&r)), ("boom", 10), "the default limit leaves the output as it is");
        assert!(fix_prompt("cargo test", &r, 1).contains("did not finish within 10 minutes"));
        mark_timeout(&mut r, Duration::from_secs(25 * 60));
        assert_eq!((r.tail.as_str(), timed_out_mins(&r)), ("boom\n[stopped at the check's time limit: 25 minutes]", 25));
        assert!(fix_prompt("cargo test", &r, 1).contains("did not finish within 25 minutes"));
        let mut failed_run = failed(&[]);
        mark_timeout(&mut failed_run, Duration::from_secs(60));
        assert_eq!(failed_run.tail, "boom", "only a timeout is marked");
        // To the nearest minute; and a check that printed nothing still says so in the fix prompt.
        let mut quiet = CheckResult { outcome: Outcome::TimedOut, tail: String::new(), files: vec![] };
        mark_timeout(&mut quiet, Duration::from_secs(690));
        assert_eq!(timed_out_mins(&quiet), 12);
        let p = fix_prompt("cargo test", &quiet, 1);
        assert!(p.contains("within 12 minutes") && p.contains("(no output)") && !p.contains("[stopped at"), "{p}");
        assert!(!fix_prompt("cargo test", &r, 1).contains("[stopped at") && fix_prompt("cargo test", &r, 1).contains("boom"));
    }

    #[test]
    fn shared_run_times() {
        assert_eq!((usual(&[]), usual(&[480]), usual(&[600, 420, 480]), usual(&[400, 500, 480, 2000])), (None, Some(480), Some(480), Some(480)));
        assert_eq!(limit(Some(1500), Some(480)), Duration::from_secs(1500), "the board's line wins");
        assert_eq!((limit(None, None), limit(None, Some(60)), limit(None, Some(480)), limit(None, Some(3000))), (CHECK_TIMEOUT, CHECK_TIMEOUT, Duration::from_secs(1440), Duration::from_secs(3600)));
        assert!(!overdue(9999, None) && !overdue(960, Some(480)) && overdue(961, Some(480)));
        assert!(!overdue(240, Some(60)) && overdue(241, Some(60)), "a short check gets 3 minutes of slack");
    }

    #[test]
    fn a_timeout_with_no_triage_is_never_a_fix_on_the_flaky_path() {
        // What a shared run hands to `decide` for a run stopped at its time limit: once more, then the user; no fix prompt, no retry.
        let t = res(Outcome::TimedOut, &["src/a.rs"]);
        let fl = Triage::Flaky("timed out after 25 minutes".into());
        let mut a = Attempt::new(Some("medium"), None);
        let mut i = input(End::Finished, Some(&t), &a, None, false);
        i.triage = Some(&fl);
        assert_eq!(decide(&i), Action::Recheck);
        a.apply(&Action::Recheck);
        let mut i = input(End::Finished, Some(&t), &a, None, false);
        i.triage = Some(&fl);
        let act = decide(&i);
        assert!(matches!(&act, Action::Pause { reason } if reason.contains("timed out after 25 minutes")), "{act:?}");
        assert!(reopens(&act, None, Some(&fl), true), "a ticked step opens again: the next stage must not start on it");
    }

    #[test]
    fn run_can_be_stopped_and_kills_the_tree() {
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        let d = std::env::temp_dir().to_string_lossy().into_owned();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(700)); c2.store(true, Ordering::Relaxed); });
        // A grandchild that would run for minutes: the stop must not wait for it.
        let cmd = format!("echo started && {}", sleep_cmd());
        let t0 = Instant::now();
        let r = run_until(&d, &cmd, Duration::from_secs(120), &cancel, false);
        assert!(r.is_none(), "{r:?}");
        assert!(t0.elapsed() < STOPPED_BY, "stopped after {:?}", t0.elapsed());
        // Not stopped: the same call is a plain run.
        let ok = run_until(&d, "echo fine", Duration::from_secs(30), &AtomicBool::new(false), false).unwrap();
        assert!(ok.passed() && ok.tail.contains("fine"));
    }

    /// `start /b` in a shell that is gone at once: `taskkill /T` doesn't find what it started, which keeps the output open.
    #[cfg(windows)]
    #[test]
    fn the_limit_ends_a_check_whose_grandchild_keeps_the_output_open() {
        let d = tmp();
        let t = Instant::now();
        let r = run(&d, "echo begun& cmd /c start /b ping -n 600 127.0.0.1& ping -n 600 127.0.0.1 > nul", Duration::from_secs(3));
        assert!(r.outcome == Outcome::TimedOut && r.tail.starts_with("begun"), "{r:?}");
        assert!(t.elapsed() < STOPPED_BY, "{:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What the check started goes with it, also what `taskkill /T` can't find: left alone it would build on beside the next run.
    #[cfg(windows)]
    #[test]
    fn the_limit_ends_what_the_check_left_behind() {
        let d = tmp();
        let r = run(&d, "cmd /c start /b ping -n 600 127.0.0.1 > left.txt& ping -n 600 127.0.0.1 > nul", Duration::from_secs(3));
        assert!(r.outcome == Outcome::TimedOut && !r.tail.contains(LEFT_RUNNING), "{r:?}");
        // (Its output file can't be removed while it runs.)
        let left = std::path::Path::new(&d).join("left.txt");
        assert!(std::fs::metadata(&left).unwrap().len() > 0, "it had begun");
        std::fs::remove_file(&left).expect("it is gone with the check");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn files_named_in_warnings_can_be_left_out() {
        use std::sync::atomic::AtomicBool;
        let d = std::env::temp_dir().to_string_lossy().into_owned();
        let blank = if cfg!(windows) { "echo." } else { "echo" };
        let cmd = format!("echo warning: unused variable && echo   --^> src/warn.rs:3:9 && {blank} && echo error[E0308]: mismatched types && echo   --^> src/bad.rs:7:1 && {blank} && echo warning[lint]: old && echo error: right after it && echo   --^> src/bad2.rs:1:1 && exit 1");
        let cmd = if cfg!(windows) { cmd } else { cmd.replace("--^>", "'-->'") };
        let all = run_until(&d, &cmd, Duration::from_secs(30), &AtomicBool::new(false), false).unwrap();
        assert_eq!(all.files, ["src/warn.rs", "src/bad.rs", "src/bad2.rs"], "{}", all.tail);
        let errs = run_until(&d, &cmd, Duration::from_secs(30), &AtomicBool::new(false), true).unwrap();
        assert_eq!(errs.files, ["src/bad.rs", "src/bad2.rs"], "{}", errs.tail);
        assert_eq!(errs.outcome, Outcome::Exited(1));
    }

    #[test]
    fn runs_pass_and_fail_with_exit_code_and_output() {
        let d = tmp();
        let ok = run(&d, "echo fine", Duration::from_secs(30));
        assert!(ok.passed() && ok.tail.contains("fine"), "{ok:?}");
        let bad = run(&d, "echo src/x.rs:4:1 broke && exit 3", Duration::from_secs(30));
        assert_eq!(bad.code(), Some(3), "{bad:?}");
        assert!(bad.tail.contains("broke") && bad.files == vec!["src/x.rs"], "{bad:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn keeps_only_the_last_lines() {
        let d = tmp();
        let cmd = if cfg!(windows) { "for /L %i in (1,1,200) do @echo line%i" } else { "seq 1 200 | sed 's/^/line/'" };
        let r = run(&d, cmd, Duration::from_secs(60));
        let lines: Vec<&str> = r.tail.lines().collect();
        assert_eq!(lines.len(), TAIL_LINES, "{r:?}");
        assert_eq!(lines.last().copied(), Some("line200"));
        assert_eq!(lines[0], "line121");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn stderr_is_captured_and_a_timeout_kills_it() {
        let d = tmp();
        let r = run(&d, "echo oops 1>&2 && exit 1", Duration::from_secs(30));
        assert!(r.tail.contains("oops") && r.code() == Some(1), "{r:?}");
        let t = Instant::now();
        let r = run(&d, sleep_cmd(), Duration::from_millis(400));
        assert_eq!(r.outcome, Outcome::TimedOut);
        assert!(t.elapsed() < STOPPED_BY, "timeout must not wait for the command: {:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_folder_or_empty_command_does_not_start() {
        assert!(matches!(run("Z:\\no\\such\\folder", "echo x", Duration::from_secs(5)).outcome, Outcome::NotStarted(_)));
        let d = tmp();
        assert!(matches!(run(&d, "  ", Duration::from_secs(5)).outcome, Outcome::NotStarted(_)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn spawn_delivers_on_the_channel() {
        let d = tmp();
        let rx = spawn(&d, "echo hi", Duration::from_secs(30));
        let r = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(r.passed());
        let _ = std::fs::remove_dir_all(&d);
    }
}
