//! Quality gate: what happens when a board step's chat finishes.
//! `run`/`spawn` run the step's check command in the project folder (worker thread, timeout, last lines + exit code + files named in the output).
//! `decide` is pure: pass -> done; fail -> the output goes back to the same chat as a fix prompt (max `MAX_FIX_ROUNDS`), then the step is retried
//! one effort level up (`next_rung`: low -> medium -> high -> xhigh -> Opus), then paused for the user. A failure that only names files outside the
//! step's `Files:` waits for sibling chats in the repo to finish before the step is blamed. No backend glue here (board step 84).
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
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
    let fail = |m: String| CheckResult { outcome: Outcome::NotStarted(m), tail: String::new(), files: vec![] };
    if !crate::util::is_dir(project) { return fail(format!("project folder not found: {project}")); }
    if cmd.trim().is_empty() { return fail("empty check command".into()); }
    let mut c = shell(cmd);
    c.current_dir(project).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).env("NO_COLOR", "1").env("CARGO_TERM_COLOR", "never");
    let mut child = match c.spawn() { Ok(c) => c, Err(e) => return fail(format!("could not start the check: {e}")) };
    #[cfg(windows)]
    crate::util::adopt_child(&child);
    let Some(out) = child.stdout.take() else { let _ = child.kill(); return fail("no output pipe".into()); };
    let tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
    let files: Arc<Mutex<Vec<String>>> = Arc::default();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    {
        let (tail, files, root) = (tail.clone(), files.clone(), project.to_string());
        std::thread::spawn(move || {
            let mut r = BufReader::new(out);
            let mut buf = vec![];
            loop {
                buf.clear();
                match r.read_until(b'\n', &mut buf) { Ok(0) | Err(_) => break, Ok(_) => {} }
                let line = crate::util::strip_ansi(&String::from_utf8_lossy(&buf));
                let line = crate::util::cut(line.trim_end(), MAX_LINE);
                for p in scan_paths(&line, &root) {
                    let mut f = files.lock().unwrap();
                    if f.len() < MAX_FILES && !f.contains(&p) { f.push(p); }
                }
                let mut t = tail.lock().unwrap();
                if t.len() == TAIL_LINES { t.pop_front(); }
                t.push_back(line);
            }
            let _ = done_tx.send(());
        });
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => { kill_tree(&mut child); break None; }
        }
    };
    // The process is gone; give the reader a bounded time to hit EOF (a grandchild may hold the pipe), then use what arrived.
    let _ = done_rx.recv_timeout(Duration::from_secs(2));
    let tail = tail.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n");
    let files = files.lock().unwrap().clone();
    let outcome = match status { Some(st) => Outcome::Exited(st.code().unwrap_or(-1)), None => Outcome::TimedOut };
    CheckResult { outcome, tail, files }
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
    c.creation_flags(crate::util::CREATE_NO_WINDOW);
    c
}
#[cfg(not(windows))]
fn shell(cmd: &str) -> Command { let mut c = Command::new("sh"); c.arg("-c").arg(format!("({cmd}) 2>&1")); c }

#[cfg(windows)]
fn kill_tree(child: &mut std::process::Child) {
    use std::os::windows::process::CommandExt;
    // `child.kill()` would leave cargo & co. running under cmd.exe.
    let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).creation_flags(crate::util::CREATE_NO_WINDOW).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = child.kill();
    let _ = child.wait();
}
#[cfg(not(windows))]
fn kill_tree(child: &mut std::process::Child) { let _ = child.kill(); let _ = child.wait(); }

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
pub struct Attempt { pub effort: Option<String>, pub model: Option<String>, pub fixes: u32, /** checks run again since the last fix because the failure looked like no code's fault */ pub reruns: u32 }

impl Attempt {
    pub fn new(effort: Option<&str>, model: Option<&str>) -> Attempt { Attempt { effort: effort.map(str::to_string), model: model.map(str::to_string), fixes: 0, reruns: 0 } }
    /// Record what `decide` said once it has been carried out.
    pub fn apply(&mut self, a: &Action) {
        match a {
            Action::Fix { .. } => { self.fixes += 1; self.reruns = 0; }
            Action::Retry { effort, model } => { self.effort = Some(effort.clone()); self.model = model.clone(); self.fixes = 0; self.reruns = 0; }
            Action::Recheck => self.reruns += 1,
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
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Mark the step [x].
    Done,
    /// Send `prompt` to the same chat, then run the check again when it finishes.
    Fix { prompt: String },
    /// The failure points outside this step's files and siblings are still working: run the check again when they have finished.
    WaitForSiblings,
    /// Start the step again (new chat) at this effort/model.
    Retry { effort: String, model: Option<String> },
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

/// A step its chat already ticked off goes back to "in progress" when the gate stops on it for the user with the work unproven: the reviewer
/// asked for a look, or its check failed and wasn't sent back for a fix (a flaky failure that came twice). Else the next stage would start on it.
pub fn reopens(action: &Action, verdict: Option<&Verdict>, triage: Option<&Triage>, check_failed: bool) -> bool {
    matches!(action, Action::Pause { .. }) && (matches!(verdict, Some(Verdict::Review(_))) || (check_failed && matches!(triage, Some(Triage::Flaky(_)))))
}

/// A failure that looks like no code's fault is run again this many times (per fix round) before the step waits for the user.
pub const MAX_RERUNS: u32 = 1;

/// What the reviewer said about a step whose chat finished and whose check passed (one API call with no tools: `backend/chats.rs` `ask_judge`).
/// It only ever leads to the step being ticked off or paused for the user; it never edits the plan.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Done,
    /// A person should look (why, one line).
    Review(String),
    /// It could not be asked (why): the step is never ticked off on its word.
    Unavailable(String),
}

/// How a pause reason starts when the reviewer asked for it (the board words such a step "Needs review").
pub const REVIEW_SAYS: &str = "the reviewer says: ";

pub fn decide(i: &Input) -> Action {
    if i.end == End::StoppedEarly { return escalate(i.attempt, "stopped early"); }
    let Some(r) = i.result else { return reviewed(i) };
    if r.passed() { return reviewed(i); }
    if let Outcome::NotStarted(why) = &r.outcome { return Action::Pause { reason: format!("the check could not run: {why}") }; }
    if let Some(Triage::Flaky(why)) = i.triage {
        return if i.attempt.reruns < MAX_RERUNS { Action::Recheck } else { Action::Pause { reason: format!("the check keeps failing on something that doesn't look like the step's code ({why}); sort that out, then use \"Re-run check\"") } };
    }
    // A sibling chat in the repo can break the check: wait for siblings and look again. Whose fault it is: the triage's word when there is one,
    // else the rule (nothing the check names is this step's). Never without a busy sibling: the wait would end at once and check again, for ever.
    let others = match i.triage { Some(Triage::Mine) => false, Some(Triage::Other(_)) => true, _ => all_outside(r, i.files) };
    if i.siblings_busy && others { return Action::WaitForSiblings; }
    if i.attempt.fixes < MAX_FIX_ROUNDS { return Action::Fix { prompt: fix_prompt(i.command, r, i.attempt.fixes + 1) }; }
    escalate(i.attempt, "the check still fails after the fixes")
}

/// The check passed (or there is none): the reviewer has the last word. Its "review" uses no fix round and no retry: the step waits for the user.
fn reviewed(i: &Input) -> Action {
    match i.verdict {
        Some(Verdict::Review(why)) => Action::Pause { reason: format!("{REVIEW_SAYS}{why}") },
        Some(Verdict::Unavailable(why)) => Action::Pause { reason: format!("the reviewer could not be asked ({why}); look at it yourself, then use \"Mark done\" or \"Review again\"") },
        Some(Verdict::Done) | None => Action::Done,
    }
}

fn escalate(a: &Attempt, why: &str) -> Action {
    match next_rung(a.effort.as_deref(), a.model.as_deref()) {
        Some((effort, model)) => Action::Retry { effort, model },
        None => Action::Pause { reason: format!("{why}; already at the top effort on Opus") },
    }
}

/// The message that goes back to the step's chat when the check fails.
pub fn fix_prompt(command: &str, r: &CheckResult, round: u32) -> String {
    let what = match &r.outcome {
        Outcome::Exited(c) => format!("failed (exit code {c})"),
        Outcome::TimedOut => format!("did not finish within {} minutes and was stopped", CHECK_TIMEOUT.as_secs() / 60),
        Outcome::NotStarted(m) => format!("could not start: {m}"),
    };
    let tail = if r.tail.trim().is_empty() { "(no output)" } else { r.tail.as_str() };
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
    fn the_reviewer_has_the_last_word_only_after_a_pass() {
        let a = Attempt::new(Some("low"), None);
        let (ok, bad) = (res(Outcome::Exited(0), &[]), failed(&["src/a.rs"]));
        let with = |r: Option<&CheckResult>, v: &Verdict| decide(&Input { verdict: Some(v), ..input(End::Finished, r, &a, None, false) });
        assert_eq!(with(Some(&ok), &Verdict::Done), Action::Done);
        assert_eq!(with(None, &Verdict::Done), Action::Done);
        assert_eq!(with(Some(&ok), &Verdict::Review("tests were skipped".into())), Action::Pause { reason: format!("{REVIEW_SAYS}tests were skipped") });
        assert!(matches!(with(Some(&ok), &Verdict::Unavailable("this month's API cap is reached".into())), Action::Pause { reason } if reason.contains("API cap") && !reason.starts_with(REVIEW_SAYS)), "never done on a reviewer that didn't answer");
        // A failing check is the chat's to fix first: the reviewer isn't what decides.
        assert!(matches!(with(Some(&bad), &Verdict::Done), Action::Fix { .. }));
        // A review costs no fix round and doesn't climb the ladder.
        let top = Attempt { effort: Some("xhigh".into()), model: Some("opus".into()), fixes: MAX_FIX_ROUNDS, reruns: 0 };
        assert_eq!(decide(&Input { verdict: Some(&Verdict::Done), ..input(End::Finished, Some(&ok), &top, None, false) }), Action::Done);
        assert!(matches!(decide(&Input { verdict: Some(&Verdict::Done), ..input(End::StoppedEarly, None, &a, None, false) }), Action::Retry { .. }));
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
        let a = Attempt { effort: Some("xhigh".into()), model: Some("opus".into()), fixes: MAX_FIX_ROUNDS, reruns: 0 };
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
        assert_eq!(up(Some("xhigh"), Some("claude-opus-5-5")), None);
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

    // ----- runner (real shell; temp folder) -----

    fn tmp() -> String {
        let d = std::env::temp_dir().join(format!("gate-test-{}", crate::util::new_uuid()));
        std::fs::create_dir_all(&d).unwrap();
        d.to_string_lossy().into_owned()
    }
    fn sleep_cmd() -> &'static str { if cfg!(windows) { "ping -n 30 127.0.0.1 > nul" } else { "sleep 30" } }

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
        assert!(t.elapsed() < Duration::from_secs(15), "timeout must not wait for the command: {:?}", t.elapsed());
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
