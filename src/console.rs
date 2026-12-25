//! Per-chat "console": shell commands a chat ran (Bash / PowerShell / Monitor), pure parsing from stream-json / transcript lines.
//!
//! Findings (checked against real transcripts and `hosts/<id>.out`, Claude Code 2.1.x, 2026-12):
//! * Input lines are the same JSON shapes in `~/.claude/projects/<p>/<session>.jsonl` and `hosts/<id>.out` (`stream_event` lines in
//!   `.out` are partial deltas: skip them). Only difference: the tool result's structured copy is `toolUseResult` in the transcript and
//!   `tool_use_result` in `.out`; both are read.
//! * Start: assistant `tool_use` named `Bash` / `PowerShell` (input `command`, `description`, optional `run_in_background:true`) or `Monitor`.
//!   The same tool_use id can appear in several assistant lines (one per content block): dedupe by id.
//! * Foreground end: user `tool_result` for that id. Structured result `{stdout, stderr, interrupted, ...}`; plain `content` is stdout+stderr.
//!   Non-zero exit = `is_error:true` and content starting `Exit code N`. Zero exit has NO exit-code field, so it is shown as 0.
//! * Background start: the tool_result arrives at once with `Command running in background with ID: <task> . Output is being written to:
//!   <path>.output` (structured: `backgroundTaskId`, empty stdout). That is NOT the end. The output file (under `%TEMP%/claude/<hash>/<session>/tasks/`)
//!   is the only live source: it is written while the command runs and survives the end. One moved there later (its time limit, a message that came)
//!   has the same field, but what it printed so far can stand before Claude Code's words. So the field alone says it, never the text (a README can hold
//!   such a line); the path is `backgroundOutputPath` (from 2.1.335 on; before that only in the text) and is taken only when it is [`own_output`].
//! * Background end: a `<task-notification>` (task-id, tool-use-id, output-file, status, summary) arrives as a user string message when the
//!   chat was idle, or as `queue-operation` `content` / `attachment` `queued_command` `prompt` mid-turn. status is `completed | failed | killed | stopped`;
//!   the exit code only appears in the summary text (`... completed (exit code 0)` / `failed with exit code 1`). `TaskStop` (input `task_id`) kills a task.
//! * LIVE vs LAST POLLED: transcript / `.out` carry NO output for a running background task. Live tail = read the `output_file` tail
//!   ([`read_file_tail`], [`refresh_live`]). If the file is gone (temp cleanup) the only text is what a `Read` of it returned, which the
//!   transcript holds as an ordinary tool_result and which is not linked back here.
//! * A foreground command writes to such a file too (`b<random>.output`, made when it starts, gone when it ends), but nothing in the stream names it:
//!   [`Parser::find_live`] takes the one file it can be, and none when there is a doubt (then its output shows when it finishes).
//! * Visible terminal (`--term-mcp`, server `terminal`): tool_use `mcp__terminal__run` (input `command`, `description`, `timeout_ms`); its result is
//!   plain text: the output, then a last line `Exit code N` with `is_error:true` for a non-zero exit. A `[Still running after N ms.` note means the
//!   command is still going (kept Running until the next prompt). `mcp__terminal__interrupt` is not a command.
//! * Not verified (guess): the exact tool_result text of `Monitor` (treated as background, closed by its notification).
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// Output kept per command for the views (the Commands log shows all of it): last lines / chars, and finished commands kept per chat.
pub const KEEP_LINES: usize = 200;
pub const KEEP_CHARS: usize = 16_000;
pub const KEEP_FINISHED: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell { Bash, PowerShell, Monitor, /// The `terminal` MCP server's `run` tool (a chat that runs its commands in a visible terminal).
    Terminal }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Foreground call not answered yet, or background task not reported finished.
    Running,
    /// Finished; exit code (0 when not reported, see module doc).
    Exited(i32),
    /// Non-zero exit, error result, or notification status `failed` (code if known).
    Failed(Option<i32>),
    /// Interrupted, `TaskStop`ped, or notification status `killed` / `stopped`.
    Killed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub tool_id: String,
    pub shell: Shell,
    pub command: String,
    pub description: String,
    pub background: bool,
    pub task_id: Option<String>,
    /// Where the output grows live: named by the stream for a background task, found by [`Parser::find_live`] for a foreground command.
    pub output_file: Option<String>,
    pub state: State,
    /// Last lines of output known from the stream (foreground result); for background use [`refresh_live`].
    pub output_tail: String,
    /// `output_tail` came from the live output file rather than the stream.
    pub live: bool,
    pub ts_start: Option<String>,
    pub ts_end: Option<String>,
}

impl Entry {
    pub fn is_running(&self) -> bool { self.state == State::Running }
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k).and_then(|x| x.as_str()) }

/// Last `max_lines` lines of `text`, at most `max_chars` chars (cut from the front), trailing blank lines dropped.
pub fn tail_text(text: &str, max_lines: usize, max_chars: usize) -> String {
    let t = text.replace("\r\n", "\n");
    let lines: Vec<&str> = t.trim_end().lines().collect();
    let from = lines.len().saturating_sub(max_lines);
    let joined = lines[from..].join("\n");
    let n = joined.chars().count();
    if n <= max_chars { joined } else { joined.chars().skip(n - max_chars).collect() }
}

fn result_text(block: &Value) -> String {
    match &block["content"] {
        Value::String(t) => t.clone(),
        Value::Array(a) => a.iter().filter_map(|c| s(c, "text")).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let a = text.find(&open)? + open.len();
    let b = text[a..].find(&format!("</{name}>"))? + a;
    Some(text[a..b].trim())
}

/// The background task a result's structured copy names. Claude Code writes that field, a command can't.
fn bg_task(sr: &Value) -> Option<&str> { s(sr, "backgroundTaskId").filter(|t| !t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-')) }

/// Where task `task` writes: Claude Code's own field, else (before 2.1.335) what the text says. Only an [`own_output`].
fn bg_path(sr: &Value, text: &str, task: &str) -> Option<String> {
    if let Some(p) = s(sr, "backgroundOutputPath") { return own_output(p, task); }
    text.rsplit("written to:").find_map(|p| own_output(&format!("{}.output", p.split_once(".output")?.0.trim()), task))
}

/// `path` when it is the output file of `task` under [`tasks_root`]. By its text alone: only asking about a path on another PC already signs in there.
fn own_output(path: &str, task: &str) -> Option<String> {
    static ROOTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    // (also the root's real name: TEMP can be a short one, `LONGNA~1`)
    let roots = ROOTS.get_or_init(|| {
        let root = tasks_root();
        let real = root.parent().and_then(|d| std::fs::canonicalize(d).ok()).map(|d| crate::trust::plain(&d).join("claude"));
        [Some(root), real].into_iter().flatten().map(|r| plain_name(&r.to_string_lossy())).collect()
    });
    roots.iter().any(|r| is_under(path, task, r)).then(|| path.to_string())
}

fn plain_name(path: &str) -> String { path.replace('/', "\\").to_lowercase() }

/// Is `path` `<root>\...\<task>.output`? `root` is a [`plain_name`]; one that isn't on a drive of this PC (`\\host\...`) has nothing under it.
fn is_under(path: &str, task: &str, root: &str) -> bool {
    let path = plain_name(path);
    let Some(rest) = path.strip_prefix(root).and_then(|p| p.strip_prefix('\\')).filter(|_| root.as_bytes().get(1) == Some(&b':')) else { return false };
    // (Windows drops dots and spaces at the end of a name, so `.. ` can be a `..` too)
    rest.split('\\').all(|n| !n.contains(':') && !n.trim_matches(['.', ' ']).is_empty()) && rest.rsplit('\\').next() == Some(&format!("{}.output", task.to_lowercase()))
}

fn exit_code_in(text: &str) -> Option<i32> {
    let i = text.rfind("exit code ").or_else(|| text.find("Exit code "))?;
    let d: String = text[i + 10..].trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    d.parse().ok()
}

/// One parsed `<task-notification>`.
#[derive(Debug, PartialEq)]
pub struct Notification { pub task_id: String, pub tool_id: Option<String>, pub output_file: Option<String>, pub status: String, pub summary: String }

/// All notifications inside one text (a message may hold several).
pub fn notifications(text: &str) -> Vec<Notification> {
    text.split("<task-notification>").skip(1).filter_map(|p| {
        let p = p.split("</task-notification>").next()?;
        Some(Notification {
            task_id: tag(p, "task-id").unwrap_or("").to_string(),
            tool_id: tag(p, "tool-use-id").map(String::from),
            output_file: tag(p, "output-file").map(String::from),
            status: tag(p, "status").unwrap_or("").to_string(),
            summary: tag(p, "summary").unwrap_or("").to_string(),
        })
    }).collect()
}

/// Texts of a line that may carry notifications (all three shapes).
fn notification_texts(e: &Value) -> Vec<&str> {
    let mut v = vec![];
    match s(e, "type") {
        Some("user") => {
            if let Some(c) = e["message"]["content"].as_str() { v.push(c); }
            for c in e["message"]["content"].as_array().into_iter().flatten() { if let Some(t) = s(c, "text") { v.push(t); } }
        }
        Some("queue-operation") => { if let Some(c) = s(e, "content") { v.push(c); } }
        Some("attachment") if s(&e["attachment"], "type") == Some("queued_command") => { if let Some(c) = s(&e["attachment"], "prompt") { v.push(c); } }
        _ => {}
    }
    v.into_iter().filter(|t| t.contains("<task-notification>")).collect()
}

/// A user line that is a typed prompt (not a tool result, a task notification or a meta line).
fn is_prompt(e: &Value) -> bool {
    if e["isMeta"].as_bool() == Some(true) { return false; }
    match &e["message"]["content"] {
        Value::String(t) => !t.contains("<task-notification>"),
        Value::Array(a) => !a.is_empty() && a.iter().all(|c| s(c, "type") != Some("tool_result")) && a.iter().any(|c| s(c, "type") == Some("text") && !s(c, "text").unwrap_or("").contains("<task-notification>")),
        _ => false,
    }
}

/// Keep every running entry and the last `finished` finished ones (order kept), so a long-running program never drops out.
pub fn keep_recent(entries: &mut Vec<Entry>, finished: usize) {
    let done = entries.iter().filter(|e| !e.is_running()).count();
    let mut skip = done.saturating_sub(finished);
    entries.retain(|e| if e.is_running() || skip == 0 { true } else { skip -= 1; false });
}

/// The chat's process is gone: nothing it started can still be running (no closing line will ever come).
pub fn settle_dead(entries: &mut [Entry]) {
    for en in entries.iter_mut().filter(|e| e.is_running()) { en.state = State::Killed; }
}

/// The tool name of the visible-terminal server's `run` (server `terminal`, see `termmcp.rs`).
pub const TERMINAL_RUN: &str = "mcp__terminal__run";

/// A `terminal` `run` result: text only, the exit code is the last line `Exit code N` of an error result.
fn terminal_result(en: &mut Entry, text: &str, is_err: bool, tail_lines: usize, ts: &Option<String>) {
    let (body, code) = match text.trim_end().rsplit_once('\n') {
        Some((b, last)) if is_err && last.starts_with("Exit code ") => (b, last["Exit code ".len()..].trim().parse::<i32>().ok()),
        None if is_err && text.trim().starts_with("Exit code ") => ("", text.trim()["Exit code ".len()..].trim().parse::<i32>().ok()),
        _ => (text, None),
    };
    en.output_tail = tail_text(body, tail_lines, KEEP_CHARS);
    if !is_err && text.contains("[Still running after ") { return; } // timed out, the command keeps running
    en.ts_end = ts.clone();
    en.state = if is_err { State::Failed(code) } else { State::Exited(0) };
}

/// [`parse_entries`] a piece at a time, for a transcript that grows: the lookups carry over between pieces, so each pass reads
/// only what was appended. `entries` is shared (`Arc`): a piece that changes nothing leaves it alone, and a change copies it only
/// while someone else (the snapshot) still holds the old one.
#[derive(Default)]
pub struct Parser {
    pub entries: std::sync::Arc<Vec<Entry>>,
    by_tool: HashMap<String, usize>,
    by_task: HashMap<String, usize>,
    /// TaskStop tool id -> task id, until its result comes.
    stops: HashMap<String, String>,
    /// Output file (len, mtime) last read per background entry (tool id), see [`Parser::refresh_live`].
    live_seen: HashMap<String, (u64, u64)>,
}

impl Parser {
    fn out(&mut self) -> &mut Vec<Entry> { std::sync::Arc::make_mut(&mut self.entries) }

    /// One transcript / `.out` line, in file order. True when an entry changed.
    pub fn feed(&mut self, e: &Value, tail_lines: usize) -> bool {
        if e["isSidechain"].as_bool() == Some(true) { return false; }
        let mut changed = false;
        let ts = s(e, "timestamp").map(String::from);
        for t in notification_texts(e) {
            for n in notifications(t) {
                let idx = n.tool_id.as_ref().and_then(|i| self.by_tool.get(i)).or_else(|| self.by_task.get(&n.task_id)).copied();
                let Some(i) = idx else { continue };
                let en = &mut self.out()[i];
                en.ts_end = ts.clone();
                if en.output_file.is_none() { let task = en.task_id.as_deref().unwrap_or(&n.task_id); en.output_file = n.output_file.as_deref().and_then(|p| own_output(p, task)); }
                let code = exit_code_in(&n.summary);
                en.state = match n.status.as_str() {
                    "completed" => State::Exited(code.unwrap_or(0)),
                    "killed" | "stopped" => State::Killed,
                    _ => State::Failed(code),
                };
                changed = true;
            }
        }
        let ty = s(e, "type").unwrap_or("");
        let content = e["message"]["content"].as_array();
        if ty == "user" && is_prompt(e) && self.entries.iter().any(|en| !en.background && en.is_running()) {
            // A new prompt means the turn ended: a foreground call still open was interrupted (its result never came).
            for en in self.out().iter_mut().filter(|en| !en.background && en.is_running()) { en.state = State::Killed; en.ts_end = ts.clone(); en.live = false; en.output_file = None; }
            changed = true;
        }
        if ty == "assistant" {
            for c in content.into_iter().flatten() {
                if s(c, "type") != Some("tool_use") { continue; }
                let id = s(c, "id").unwrap_or("").to_string();
                let name = s(c, "name").unwrap_or("");
                if name == "TaskStop" { if let Some(t) = s(&c["input"], "task_id") { self.stops.insert(id, t.to_string()); } continue; }
                let shell = match name { "Bash" => Shell::Bash, "PowerShell" => Shell::PowerShell, "Monitor" => Shell::Monitor, TERMINAL_RUN => Shell::Terminal, _ => continue };
                if id.is_empty() || self.by_tool.contains_key(&id) { continue; }
                let inp = &c["input"];
                self.by_tool.insert(id.clone(), self.entries.len());
                self.out().push(Entry {
                    tool_id: id, shell,
                    command: s(inp, "command").unwrap_or("").to_string(),
                    description: s(inp, "description").unwrap_or("").to_string(),
                    background: inp["run_in_background"].as_bool() == Some(true) || shell == Shell::Monitor,
                    task_id: None, output_file: None, state: State::Running, output_tail: String::new(), live: false,
                    ts_start: ts.clone(), ts_end: None,
                });
                changed = true;
            }
        } else if ty == "user" {
            for c in content.into_iter().flatten() {
                if s(c, "type") != Some("tool_result") { continue; }
                let Some(id) = s(c, "tool_use_id") else { continue };
                let is_err = c["is_error"].as_bool() == Some(true);
                if let Some(task) = self.stops.remove(id) {
                    if !is_err { if let Some(&i) = self.by_task.get(&task) { if self.entries[i].is_running() { let en = &mut self.out()[i]; en.state = State::Killed; en.ts_end = ts.clone(); changed = true; } } }
                    continue;
                }
                let Some(&i) = self.by_tool.get(id) else { continue };
                let text = result_text(c);
                let sr = if e["toolUseResult"].is_object() { &e["toolUseResult"] } else { &e["tool_use_result"] };
                let printed = || (sr["stdout"].is_string() || sr["stderr"].is_string()).then(|| {
                    let (o, er) = (s(sr, "stdout").unwrap_or(""), s(sr, "stderr").unwrap_or(""));
                    if er.is_empty() { o.to_string() } else if o.is_empty() { er.to_string() } else { format!("{o}\n{er}") }
                });
                if let Some(task) = bg_task(sr) {
                    self.by_task.insert(task.to_string(), i);
                    self.live_seen.remove(id);
                    let en = &mut self.out()[i];
                    en.background = true; en.task_id = Some(task.to_string()); // state stays Running
                    en.output_file = bg_path(sr, &text, task).or_else(|| own_output(en.output_file.as_deref()?, task)); // (else the one `find_live` found)
                    if let Some(t) = printed().filter(|t| !t.trim().is_empty()) { en.output_tail = tail_text(&t, tail_lines, KEEP_CHARS); en.live = false; } // until the file is read, or when it is gone
                    changed = true;
                    continue;
                }
                changed = true;
                self.live_seen.remove(id); // the stream's text replaced the live tail: read the output file again
                let en = &mut self.out()[i];
                if !en.background { en.live = false; en.output_file = None; }
                if en.shell == Shell::Terminal { terminal_result(en, &text, is_err, tail_lines, &ts); continue; }
                let body = printed().unwrap_or_else(|| text.clone());
                en.output_tail = tail_text(&body, tail_lines, KEEP_CHARS);
                en.ts_end = ts.clone();
                en.state = if sr["interrupted"].as_bool() == Some(true) { State::Killed }
                    else if is_err { State::Failed(text.strip_prefix("Exit code ").and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|d| d.parse().ok())) }
                    else { State::Exited(0) };
            }
        }
        changed
    }

    /// Feed a JSONL text (whole lines), ignoring unparsable lines and cheap-skipping `stream_event` deltas. True when an entry changed.
    pub fn feed_jsonl(&mut self, text: &str, tail_lines: usize) -> bool {
        let mut changed = false;
        for l in text.lines() {
            if l.starts_with(r#"{"type":"stream_event""#) { continue; }
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            changed |= self.feed(&v, tail_lines);
        }
        changed
    }

    /// [`keep_recent`] on the entries, the lookups cut to match. True when something was dropped.
    pub fn trim(&mut self, finished: usize) -> bool {
        if self.entries.iter().filter(|e| !e.is_running()).count() <= finished { return false; }
        keep_recent(self.out(), finished);
        self.by_tool = self.entries.iter().enumerate().map(|(i, e)| (e.tool_id.clone(), i)).collect();
        self.by_task = self.entries.iter().enumerate().filter_map(|(i, e)| Some((e.task_id.clone()?, i))).collect();
        let by_task = &self.by_task;
        self.stops.retain(|_, t| by_task.contains_key(t));
        let by_tool = &self.by_tool;
        self.live_seen.retain(|k, _| by_tool.contains_key(k));
        true
    }

    /// Find the output file of the foreground command that runs (see the module doc; IO: backend threads only). Only when no other command of the
    /// chat could own it: one runs, and one file with text in it that no background task has was made since it was asked for, or a little before (Claude Code
    /// starts a command while the rest of its message is still being written, and logs it after that). (A subagent's command can still be taken
    /// for it while its own waits for permission; its file goes when it ends, and then the next pass looks again.)
    pub fn find_live(&mut self, root: &Path, session: &str) {
        let mut open = self.entries.iter().enumerate().filter(|(_, e)| e.is_running() && e.shell != Shell::Terminal && (!e.background || e.task_id.is_none())); // (a known task's file is told by its name)
        let (Some((i, en)), None) = (open.next(), open.next()) else { return };
        if en.background || en.output_file.is_some() || session.is_empty() { return; }
        let Some(since) = en.ts_start.as_deref().and_then(crate::util::parse_iso) else { return };
        let mut found = vec![];
        for f in std::fs::read_dir(root).into_iter().flatten().flatten().filter_map(|d| std::fs::read_dir(d.path().join(session).join("tasks")).ok()).flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let Some(task) = name.strip_suffix(".output").filter(|t| t.starts_with('b') && !self.by_task.contains_key(*t)) else { continue };
            let Some(md) = f.metadata().ok().filter(|m| m.len() > 0) else { continue };
            let made = md.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64() * 1000.0);
            if made >= since - 30_000.0 && !task.is_empty() { found.push(f.path()); }
        }
        if let [p] = found.as_slice() { let p = p.to_string_lossy().into_owned(); self.out()[i].output_file = Some(p); }
    }

    /// [`refresh_live`], reading an entry's output file only when its size or time changed since the last read
    /// (IO: backend threads only). True when an entry changed.
    pub fn refresh_live(&mut self, tail_lines: usize) -> bool {
        let mut changed = false;
        for i in 0..self.entries.len() {
            let en = &self.entries[i];
            let Some(p) = en.output_file.as_ref().filter(|_| en.background || en.is_running()) else { continue };
            let Ok(md) = std::fs::metadata(p) else {
                if !en.background { let id = en.tool_id.clone(); let en = &mut self.out()[i]; en.output_file = None; en.live = false; en.output_tail.clear(); self.live_seen.remove(&id); changed = true; } // it ended (its result comes), or the file was another's
                continue
            };
            let sig = (md.len(), crate::util::mtime_ms(&md) as u64);
            if self.live_seen.get(&en.tool_id) == Some(&sig) { continue; }
            let (id, p) = (en.tool_id.clone(), p.clone());
            if let Some(t) = read_file_tail(Path::new(&p), 64 * 1024) {
                let tail = tail_text(&t, tail_lines, KEEP_CHARS);
                let live = en.background || !tail.is_empty(); // (`... | tail` writes nothing until it ends)
                if en.output_tail != tail || en.live != live { let en = &mut self.out()[i]; en.output_tail = tail; en.live = live; changed = true; }
            }
            self.live_seen.insert(id, sig);
        }
        changed
    }

    #[cfg(test)] // the one-shot form: tests compare the incremental `Parser` with it
    pub fn into_entries(self) -> Vec<Entry> { std::sync::Arc::try_unwrap(self.entries).unwrap_or_else(|a| (*a).clone()) }
}

/// Build the console entries (oldest first) from transcript / `.out` lines in file order. `tail_lines`: lines of output kept per entry.
#[cfg(test)] // the one-shot form: tests compare the incremental `Parser` with it
pub fn parse_entries(lines: &[Value], tail_lines: usize) -> Vec<Entry> {
    let mut p = Parser::default();
    for e in lines { p.feed(e, tail_lines); }
    p.into_entries()
}

/// Parse a JSONL text (transcript or `.out`), ignoring unparsable lines and cheap-skipping `stream_event` deltas.
#[cfg(test)] // the one-shot form: tests compare the incremental `Parser` with it
pub fn parse_jsonl(text: &str, tail_lines: usize) -> Vec<Entry> {
    let mut p = Parser::default();
    p.feed_jsonl(text, tail_lines);
    p.into_entries()
}

/// Where Claude Code keeps its commands' output files: `<here>/<hash>/<session>/tasks/`.
pub fn tasks_root() -> std::path::PathBuf { std::env::var_os("CLAUDE_CODE_TMPDIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("claude") }

/// Last `max_bytes` of a file as text (lossy; cut to a line start when it didn't start at 0). None if unreadable.
pub fn read_file_tail(path: &Path, max_bytes: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(max_bytes);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut b = vec![];
    f.read_to_end(&mut b).ok()?;
    // Cut to the first line start on the bytes, then make the String in place (valid UTF-8): one copy of the tail, not three.
    if start > 0 { match b.iter().position(|&c| c == b'\n') { Some(i) => { b.drain(..=i); } None => return Some(String::new()) } }
    Some(String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

/// Fill the live output tail of running background entries from their output file (IO: call from a backend thread, never the UI).
/// Finished background entries get their last output too, if the file is still there.
#[cfg(test)]
pub fn refresh_live(entries: &mut [Entry], tail_lines: usize) {
    for en in entries.iter_mut().filter(|e| e.background) {
        let Some(p) = &en.output_file else { continue };
        if let Some(t) = read_file_tail(Path::new(p), 64 * 1024) { en.output_tail = tail_text(&t, tail_lines, KEEP_CHARS); en.live = true; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tu(id: &str, name: &str, input: Value) -> Value { json!({"type":"assistant","timestamp":"t1","message":{"id":"m","content":[{"type":"tool_use","id":id,"name":name,"input":input}]}}) }
    fn tr(id: &str, content: &str, err: bool, sr: Value) -> Value { json!({"type":"user","timestamp":"t2","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":content,"is_error":err}]},"toolUseResult":sr}) }
    /// The path Claude Code gives the output of `task`.
    fn out_path(task: &str) -> String { tasks_root().join("0a1b").join("catz-console-test").join("tasks").join(format!("{task}.output")).display().to_string() }
    /// A background start as before 2.1.335: the path only in the text.
    fn bg(id: &str, task: &str) -> Value { tr(id, &format!("Command running in background with ID: {task}. Output is being written to: {}. You will be notified when it completes.", out_path(task)), false, json!({"stdout":"","stderr":"","backgroundTaskId":task})) }
    const NOTE: &str = "<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>tb</tool-use-id>\n<output-file>C:\\t\\b1.output</output-file>\n<status>completed</status>\n<summary>Background command \"srv\" completed (exit code 0)</summary>\n</task-notification>";

    #[test]
    fn foreground_ok_and_failed() {
        let l = vec![
            tu("a", "Bash", json!({"command":"echo hi","description":"say"})), tr("a", "hi", false, json!({"stdout":"hi","stderr":"","interrupted":false})),
            tu("a", "Bash", json!({"command":"echo hi"})), // duplicate id line
            tu("b", "PowerShell", json!({"command":"exit 3"})), tr("b", "Exit code 3\nboom", true, Value::Null),
            tu("c", "Bash", json!({"command":"sleep 9"})),
        ];
        let e = parse_entries(&l, 5);
        assert_eq!(e.len(), 3);
        assert_eq!((e[0].state, e[0].output_tail.as_str(), e[0].description.as_str()), (State::Exited(0), "hi", "say"));
        assert_eq!(e[1].state, State::Failed(Some(3)));
        assert_eq!(e[1].shell, Shell::PowerShell);
        assert!(e[2].is_running() && !e[2].background);
    }

    /// `find_live` + `refresh_live` for a command logged at `ms`.
    fn look_after(p: &mut Parser, root: &Path, ms: i64) -> bool {
        let (d, t) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
        let (z, era) = (d + 719_468, (d + 719_468).div_euclid(146_097)); // days -> date
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let (doy, y) = (doe - (365 * yoe + yoe / 4 - yoe / 100), yoe + era * 400);
        let mp = (5 * doy + 2) / 153;
        let (day, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
        let iso = format!("{:04}-{m:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z", if m <= 2 { y + 1 } else { y }, t / 3_600_000, t / 60_000 % 60, t / 1000 % 60, t % 1000);
        assert_eq!(crate::util::parse_iso(&iso), Some(ms as f64));
        p.out()[0].ts_start = Some(iso);
        p.find_live(root, "sess");
        p.refresh_live(5)
    }

    #[test]
    fn a_command_past_its_time_limit_goes_on_in_the_background() {
        let path = out_path("b7");
        let moved = format!("Command did not complete within its 590s timeout and was moved to the background (ID: b7). Output is being written to: {path}. You will be notified when it completes.");
        // what it printed so far can stand before it, also a path of its own
        for text in [moved.clone(), format!("Compiling x\n{moved}"), format!("written to: \\\\host.invalid\\share\\b7.output\n{moved}")] {
            for field in [Value::Null, json!(path)] {
                let e = parse_entries(&[tu("a", "Bash", json!({"command":"make"})), tr("a", &text, false, json!({"stdout":"","stderr":"","backgroundTaskId":"b7","backgroundOutputPath":field}))], 5);
                assert_eq!((e[0].background, e[0].is_running(), e[0].task_id.as_deref(), e[0].output_file.as_deref()), (true, true, Some("b7"), Some(path.as_str())), "{text}");
            }
        }
    }

    /// A command's output is anyone's text (a README): it can't make its command a background one, nor name a file to open.
    #[test]
    fn a_printed_start_line_opens_no_file() {
        let f = std::env::temp_dir().join(format!("catz-console-readme-{}.output", std::process::id()));
        std::fs::write(&f, "secret\n").unwrap();
        for start in ["Command running in background with ID: b1.", "Command did not complete within its 590s timeout and was moved to the background (ID: b1)."] {
            for path in [f.to_str().unwrap(), "\\\\host.invalid\\share\\b1.output"] {
                let text = format!("{start} Output is being written to: {path}. You will be notified");
                for sr in [json!({"stdout":text,"stderr":"","interrupted":false}), Value::Null] {
                    let mut p = Parser::default();
                    for l in [tu("a", "Bash", json!({"command":"cat README.md"})), tr("a", &text, false, sr)] { p.feed(&l, 5); }
                    let e = &p.entries[0];
                    assert_eq!((e.background, e.state, e.task_id.as_deref(), e.output_file.as_deref()), (false, State::Exited(0), None, None), "{text}");
                    assert!(!p.refresh_live(5) && p.entries[0].output_tail == text, "{text}");
                }
            }
        }
        let _ = std::fs::remove_file(f);
    }

    #[test]
    fn a_moved_command_keeps_what_it_printed_and_its_file() {
        let moved = tr("a", "Command was moved to the background (ID: b7) after running for 600s", false, json!({"stdout":"one\ntwo","stderr":"","backgroundTaskId":"b7"}));
        for (found, kept) in [(out_path("b7"), Some(out_path("b7"))), (out_path("b8"), None)] {
            let mut p = Parser::default();
            p.feed(&tu("a", "Bash", json!({"command":"make"})), 5);
            p.out()[0].output_file = Some(found);
            p.feed(&moved, 5);
            assert_eq!((p.entries[0].is_running(), &p.entries[0].output_file), (true, &kept));
            assert!(!p.refresh_live(5) && p.entries[0].output_tail == "one\ntwo", "its file is gone");
        }
    }

    #[test]
    fn only_a_tasks_own_output_file_is_opened() {
        let root = r"c:\temp\claude";
        for ok in [r"C:\Temp\claude\0a\s\tasks\b1.output", "c:/temp/claude/0a/s/tasks/B1.output"] { assert!(is_under(ok, "b1", root), "{ok}"); }
        for no in [r"\\host\share\b1.output", "//host/share/b1.output", r"\\?\C:\Temp\claude\0a\b1.output", r"\\?\UNC\host\share\b1.output", r"C:\Temp\claude\..\b1.output", r"C:\Temp\claude\0a\.. \..\..\b1.output",
            "C:/Temp/claude/../b1.output", r"C:\Temp\claude2\b1.output", r"C:\Temp\claude\0a\b2.output", r"C:\Temp\claude\0a\x.txt:b1.output", r"C:\Temp\claude\\b1.output", r"C:\Temp\claude", "b1.output", ""] { assert!(!is_under(no, "b1", root), "{no}"); }
        assert!(!is_under(r"\\host\t\claude\0a\b1.output", "b1", r"\\host\t\claude"), "a root on another PC");
        // the notification's path goes through the same check
        let end = |path: &str| parse_entries(&[tu("tb", "Bash", json!({"command":"srv","run_in_background":true})), json!({"type":"user","message":{"content":NOTE.replace("C:\\t\\b1.output", path)}})], 5).remove(0).output_file;
        assert_eq!((end(r"\\host.invalid\share\b1.output"), end(r"C:\t\b1.output"), end(&out_path("b2"))), (None, None, None));
        assert_eq!(end(&out_path("b1")), Some(out_path("b1")));
        // and Claude Code's own field
        let e = parse_entries(&[tu("a", "Bash", json!({"command":"make"})), tr("a", "", false, json!({"backgroundTaskId":"b1","backgroundOutputPath":r"\\host.invalid\share\b1.output"}))], 5);
        assert_eq!((e[0].is_running(), e[0].background, e[0].output_file.as_deref()), (true, true, None));
    }

    #[test]
    fn a_foreground_command_shows_its_output_live() {
        let root = std::env::temp_dir().join(format!("catz-console-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let tasks = root.join("0a1b").join("sess").join("tasks");
        std::fs::create_dir_all(&tasks).unwrap();
        let at = |mut v: Value, ts: &str| { v["timestamp"] = json!(ts); v };
        const OLD: &str = "2020-01-01T00:00:00.000Z";
        let run = |ts: &str| { let mut p = Parser::default(); p.feed(&at(tu("a", "Bash", json!({"command":"cargo build"})), ts), 5); p };
        let look = |p: &mut Parser| { p.find_live(&root, "sess"); p.refresh_live(5) };
        let file = |n: &str, t: &str| std::fs::write(tasks.join(n), t).unwrap();
        let mut p = run(OLD);
        file("a1.output", "an agent's");
        assert!(!look(&mut p) && !p.entries[0].live, "no file of its own yet");
        file("b1.output", "");
        assert!(!look(&mut p) && !p.entries[0].live, "nothing written yet");
        file("b1.output", "Compiling x\n");
        assert!(look(&mut p));
        assert_eq!((p.entries[0].live, p.entries[0].is_running(), p.entries[0].output_tail.as_str()), (true, true, "Compiling x"));
        file("b1.output", "Compiling x\nCompiling y\n");
        assert!(look(&mut p) && p.entries[0].output_tail.ends_with("y"));
        // it ends: the file goes, then its result comes
        std::fs::remove_file(tasks.join("b1.output")).unwrap();
        assert!(look(&mut p) && !p.entries[0].live && p.entries[0].output_tail.is_empty(), "it could have been a subagent's");
        p.feed(&tr("a", "done", false, json!({"stdout":"done","stderr":""})), 5);
        assert_eq!((p.entries[0].live, p.entries[0].output_file.is_none(), p.entries[0].output_tail.as_str()), (false, true, "done"));
        // logged some seconds after it started, with another's empty file beside it
        file("b1.output", "early"); file("b9.output", "");
        let mut p = run(OLD);
        let made = std::fs::metadata(tasks.join("b1.output")).unwrap().created().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
        assert!(look_after(&mut p, &root, made + 5000) && p.entries[0].output_tail == "early");
        let mut p = run(OLD);
        assert!(!look_after(&mut p, &root, made + 60_000), "too old to be its own");
        for n in ["b1.output", "b9.output"] { std::fs::remove_file(tasks.join(n)).unwrap(); }
        // a doubt: none is taken
        file("b2.output", "x");
        let mut p = run("2999-01-01T00:00:00.000Z");
        assert!(!look(&mut p), "a file from before it");
        let mut p = run(OLD);
        p.feed(&at(tu("b", "Bash", json!({"command":"ls"})), OLD), 5);
        assert!(!look(&mut p), "two commands run");
        file("b3.output", "y");
        assert!(!look(&mut run(OLD)), "two files");
        let mut p = Parser::default();
        for l in [tu("tb", "Bash", json!({"command":"srv","run_in_background":true})), bg("tb", "b2"), at(tu("a", "Bash", json!({"command":"make"})), OLD)] { p.feed(&l, 5); }
        look(&mut p);
        assert_eq!(p.entries[1].output_tail, "y", "the other one is a background task's");
        let mut p = Parser::default();
        for l in [tu("tb", "Bash", json!({"command":"srv","run_in_background":true})), tr("tb", "", false, json!({"backgroundTaskId":"b2"})), at(tu("a", "Bash", json!({"command":"make"})), OLD)] { p.feed(&l, 5); }
        look(&mut p);
        assert_eq!((p.entries[0].output_file.as_deref(), p.entries[1].output_tail.as_str()), (None, "y"), "also when that task's path isn't known");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn background_lifecycle_via_all_notification_shapes() {
        let start = vec![
            tu("tb", "Bash", json!({"command":"srv","run_in_background":true})),
            bg("tb", "b1"),
        ];
        let e = parse_entries(&start, 5);
        assert_eq!((e[0].background, e[0].is_running(), e[0].task_id.as_deref(), e[0].output_file.as_deref()), (true, true, Some("b1"), Some(out_path("b1").as_str())));
        let ends = [
            json!({"type":"user","message":{"content":NOTE}}),
            json!({"type":"queue-operation","operation":"enqueue","content":NOTE}),
            json!({"type":"attachment","attachment":{"type":"queued_command","prompt":NOTE}}),
        ];
        for end in ends {
            let mut l = start.clone(); l.push(end);
            assert_eq!(parse_entries(&l, 5)[0].state, State::Exited(0));
        }
        let mut l = start.clone();
        l.push(json!({"type":"queue-operation","content":NOTE.replace("completed (exit code 0)", "failed with exit code 1").replace("<status>completed", "<status>failed")}));
        assert_eq!(parse_entries(&l, 5)[0].state, State::Failed(Some(1)));
        let mut l = start.clone();
        l.push(tu("ts", "TaskStop", json!({"task_id":"b1"}))); l.push(tr("ts", "stopped", false, Value::Null));
        assert_eq!(parse_entries(&l, 5)[0].state, State::Killed);
    }

    #[test]
    fn stream_out_shape_and_jsonl() {
        let a = tu("a", "Bash", json!({"command":"ls"}));
        let mut r = tr("a", "x\ny", false, Value::Null);
        r["tool_use_result"] = json!({"stdout":"x\ny","stderr":"warn","interrupted":false});
        let t = format!("{}\n{{\"type\":\"stream_event\",\"event\":{{}}}}\nnot json\n{}\n{}\n", a, r, r["type"]);
        let e = parse_jsonl(&t, 5);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].output_tail, "x\ny\nwarn");
    }

    #[test]
    fn terminal_run_results() {
        let l = vec![
            tu("a", TERMINAL_RUN, json!({"command":"echo hi","description":"say hi"})), tr("a", "hi", false, Value::Null),
            tu("b", TERMINAL_RUN, json!({"command":"false"})), tr("b", "boom\nsecond line\nExit code 3", true, json!([{"type":"text","text":"x"}])),
            tu("c", TERMINAL_RUN, json!({"command":"sleep 999"})), tr("c", "partial\n[Still running after 1000 ms. The output above is what came so far.]", false, Value::Null),
            tu("i", "mcp__terminal__interrupt", json!({})), tr("i", "Sent Ctrl+C.", false, Value::Null),
            tu("d", TERMINAL_RUN, json!({"command":"x"})), tr("d", "Exit code 7", true, Value::Null),
            tu("e", TERMINAL_RUN, json!({"command":"y"})), tr("e", "A command is still running in the terminal.", true, Value::Null),
        ];
        let e = parse_entries(&l, 50);
        assert_eq!(e.len(), 5, "interrupt is not a command");
        assert!(e.iter().all(|x| x.shell == Shell::Terminal));
        assert_eq!((e[0].command.as_str(), e[0].description.as_str(), e[0].state, e[0].output_tail.as_str()), ("echo hi", "say hi", State::Exited(0), "hi"));
        assert_eq!((e[1].state, e[1].output_tail.as_str()), (State::Failed(Some(3)), "boom\nsecond line"));
        assert_eq!(e[2].state, State::Running);
        assert!(e[2].output_tail.contains("partial"));
        assert_eq!((e[3].state, e[3].output_tail.as_str()), (State::Failed(Some(7)), ""));
        assert_eq!(e[4].state, State::Failed(None));
        // A new prompt closes the timed-out command like any open foreground call.
        let mut l2 = l[4..6].to_vec();
        l2.push(json!({"type":"user","timestamp":"t3","message":{"role":"user","content":"next"}}));
        assert_eq!(parse_entries(&l2, 50)[0].state, State::Killed);
    }

    #[test]
    fn prompt_closes_open_foreground_only() {
        let l = vec![
            tu("f", "Bash", json!({"command":"sleep 99"})),
            tu("tb", "Bash", json!({"command":"srv","run_in_background":true})),
            bg("tb", "b1"),
            json!({"type":"user","message":{"content":NOTE.replace("tb", "zz").replace("b1", "zz")}}),
        ];
        let e = parse_entries(&l, 5);
        assert!(e[0].is_running() && e[1].is_running(), "a notification is not a prompt");
        let mut l2 = l.clone(); l2.push(json!({"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}));
        let e = parse_entries(&l2, 5);
        assert_eq!(e[0].state, State::Killed);
        assert!(e[1].is_running(), "background task outlives the turn");
    }

    #[test]
    fn keep_recent_never_drops_running() {
        let mut l = vec![tu("old", "Bash", json!({"command":"srv","run_in_background":true})),
            bg("old", "b1")];
        for i in 0..30 { let id = format!("c{i}"); l.push(tu(&id, "Bash", json!({"command":"ls"}))); l.push(tr(&id, "x", false, Value::Null)); }
        let mut e = parse_entries(&l, 5);
        keep_recent(&mut e, 20);
        assert_eq!(e.len(), 21);
        assert_eq!(e[0].tool_id, "old");
        assert_eq!(e[20].tool_id, "c29");
        settle_dead(&mut e);
        assert_eq!(e[0].state, State::Killed);
    }

    #[test]
    fn tails_and_live_file() {
        assert_eq!(tail_text("a\nb\nc\n\n", 2, 100), "b\nc");
        assert_eq!(tail_text("abcdef", 5, 3), "def");
        let task = format!("bcatz{}", std::process::id());
        let f = std::path::PathBuf::from(out_path(&task));
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "l1\nl2\nl3\n").unwrap();
        let l = [tu("tb", "Bash", json!({"command":"srv","run_in_background":true})), bg("tb", &task)];
        let mut p = Parser::default();
        for x in &l { p.feed(x, 2); }
        assert!(p.refresh_live(2) && p.entries[0].live && p.entries[0].output_tail == "l2\nl3");
        std::fs::write(&f, "l1\nl2\nl3\nl4\n").unwrap();
        assert!(p.refresh_live(2) && p.entries[0].output_tail == "l3\nl4", "it grows");
        std::fs::write(&f, "l1\nl2\nl3\n").unwrap();
        let mut e = parse_entries(&l, 2);
        refresh_live(&mut e, 2);
        let _ = std::fs::remove_file(&f);
        for d in f.ancestors().skip(1).take(3) { let _ = std::fs::remove_dir(d); } // (only when empty)
        assert!(e[0].live && e[0].is_running());
        assert_eq!(e[0].output_tail, "l2\nl3");
    }
}
