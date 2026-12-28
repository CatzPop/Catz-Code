// Dashboard chats: `claude -p --input-format stream-json` processes we keep stdin open to.
// Each runs inside a detached chat host (chathost.rs); we are its client, so a chat outlives a dropped connection
// and a dashboard restart: on start the dashboard finds its hosts again (`scan_hosts`) and reattaches (`Chats::reattach`).
// Permission prompts arrive as `control_request` lines and are answered from the UI.
use crate::chathost::{self, ClientMsg, HostInfo, HostMsg, Procs};
use crate::usage::save_stream_limits;
use crate::util::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Pending {
    pub request_id: String,
    pub tool: String,
    pub summary: String,
    pub input: Value,
    pub description: Option<String>,
    pub suggestions: Option<Value>,
}

/// A tool call Claude is writing right now: its input streams in as pieces of JSON (`input_json_delta`).
#[derive(Clone, Debug, Default)]
pub struct LiveTool { pub id: String, pub name: String, pub json: String, pub started: f64, pub written: Option<f64> }

/// What the chat pane shows of a `LiveTool`: the code being written, decoded from the unfinished JSON.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveView {
    /// The tool_use id (the Code tab shows the transcript's copy instead once it has one).
    pub id: String,
    pub name: String,
    pub path: Option<String>,
    /// The last `LIVE_LINES` lines of the text being written (Write content, Edit new text, a command).
    pub code: String,
    /// Line number of the first line of `code` (1-based) and how many lines there are in all.
    pub first: usize, pub lines: usize,
    /// Characters written so far in all (`code` may be only the tail); the Code tab types them out one by one up to this.
    pub total: usize,
    /// Edit: the text being replaced (its first lines).
    pub old: Option<String>,
    /// The whole text being replaced (Edit; empty for a Write) and all of the new one so far, once that has begun: the Code tab puts it into the file.
    pub full: Option<Arc<(String, String)>>,
    pub started: f64, pub written: Option<f64>,
}

/// A call that writes a file, from its first letter on: the Code tab keeps it in the text until it is known how it ended. One message may hold several,
/// and `live_tool` is only the newest.
#[derive(Clone, Debug)]
pub struct FileCall { pub id: String, pub state: CallState, /** All of it, once it is written to its end. */ pub view: Option<Arc<LiveView>>,
    /// Not run yet for sure: it waits for the user's OK, or its turn comes after a call that isn't through (`Chat::hold_calls`).
    pub held: bool }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallState { Open, Done, /** Its result said so, or there was none when the turn went on or ended. */ Failed }
/// File calls kept per chat (the oldest go).
const FILE_CALLS: usize = 60;

/// Lines of a live tool call kept for the Code tab (the newest).
pub const LIVE_LINES: usize = 400;

/// The field of a tool's input that holds the text worth watching.
fn live_field(tool: &str) -> &'static [&'static str] {
    match tool {
        "Write" => &["content"],
        "Edit" | "MultiEdit" => &["new_string"],
        "NotebookEdit" => &["new_source"],
        "Bash" | "PowerShell" | "mcp__terminal__run" => &["command"],
        _ => &[],
    }
}

/// The value of string field `key` in a JSON object that may still be cut off: decodes escapes up to the closing quote or the
/// end of what has arrived (an escape cut in half is left out). The last occurrence wins (MultiEdit's latest edit).
/// None when the field hasn't started yet.
pub fn partial_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let mut at = None;
    let mut from = 0;
    while let Some(i) = json[from..].find(&pat) {
        let s = from + i;
        // A key starts right after `{`, `,` or whitespace; inside a string value its quotes would be escaped.
        let ok = json[..s].trim_end().ends_with(['{', ',']);
        let rest = json[s + pat.len()..].trim_start();
        if ok { if let Some(r) = rest.strip_prefix(':') { if let Some(v) = r.trim_start().strip_prefix('"') { at = Some(json.len() - v.len()); } } }
        from = s + pat.len();
    }
    let v = &json[at?..];
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => break,
            '\\' => match it.next() {
                Some('n') => out.push('\n'), Some('t') => out.push('\t'), Some('r') => {}, Some('b') => {}, Some('f') => {},
                Some('u') => {
                    let h: String = it.by_ref().take(4).collect();
                    if h.len() < 4 { break; }
                    match u32::from_str_radix(&h, 16).ok().and_then(char::from_u32) { Some(ch) => out.push(ch), None => out.push('\u{fffd}') }
                }
                Some(o) => out.push(o),
                None => break,
            },
            _ => out.push(c),
        }
    }
    Some(out)
}

impl LiveTool {
    /// None = nothing worth showing for this tool (yet).
    pub fn view(&self) -> Option<LiveView> {
        let edit = self.name == "Edit" || self.name == "MultiEdit";
        // An Edit shows the text it replaces while that streams, before the new text starts.
        let code = live_field(&self.name).iter().find_map(|k| partial_str(&self.json, k)).or_else(|| (edit && partial_str(&self.json, "old_string").is_some()).then(String::new))?;
        let all: Vec<&str> = code.split('\n').collect();
        let lines = all.len();
        let first = lines.saturating_sub(LIVE_LINES);
        let old = if edit { partial_str(&self.json, "old_string").map(|o| o.split('\n').take(6).collect::<Vec<_>>().join("\n")) } else { None };
        let full = match self.name.as_str() { "Write" => Some((String::new(), code.clone())), "Edit" => partial_str(&self.json, "new_string").map(|n| (partial_str(&self.json, "old_string").unwrap_or_default(), n)), _ => None }.map(Arc::new);
        let path = partial_str(&self.json, "file_path").or_else(|| partial_str(&self.json, "notebook_path")).filter(|p| !p.is_empty());
        Some(LiveView { id: self.id.clone(), name: self.name.clone(), path, code: all[first..].join("\n"), first: first + 1, lines, total: code.chars().count(), old, full, started: self.started, written: self.written })
    }
}

/// Tokens of the turn under way, from the main thread's stream (subagents not counted). Claude sends a message's real output
/// count only when that message ends, so until then it is guessed from the streamed characters (~4 per token).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TurnTokens {
    /// A turn is under way (first message_start after a result).
    pub open: bool,
    /// Output of this turn's finished API calls.
    done_out: u64,
    /// The current call: output reported at its start / end (None = not ended yet), characters streamed so far.
    msg_out: u64,
    msg_final: Option<u64>,
    msg_chars: u64,
    /// Context the latest call read (input + cache read + cache write).
    pub context: u64,
}

impl TurnTokens {
    pub fn output(&self) -> u64 { self.done_out + self.msg_final.unwrap_or(self.msg_out.max(self.msg_chars / 4)) }
    fn message_start(&mut self, usage: &Value) {
        if self.open { self.done_out = self.output(); } else { *self = TurnTokens { open: true, ..Default::default() }; }
        let n = |k: &str| usage[k].as_u64().unwrap_or(0);
        let ctx = n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens");
        if ctx > 0 { self.context = ctx; }
        (self.msg_out, self.msg_final, self.msg_chars) = (n("output_tokens"), None, 0);
    }
}

/// The context window of a model by its name, for a chat whose CLI hasn't reported one yet (it does so only when a turn ends, and a board
/// step is often one long turn). Only the 200k ones of the docs (2026-12-24): the older 4.x models without `[1m]`. None = 1M, or not known.
fn documented_window(model: &str) -> Option<u64> {
    let m = model.to_lowercase();
    if m.ends_with("[1m]") { return None; }
    let old = ["haiku-4", "sonnet-4", "opus-4"].iter().any(|f| m.contains(f)) && !["opus-4-7", "opus-4-8"].iter().any(|f| m.contains(f));
    old.then_some(200_000)
}

/// A model name without its `[1m]` and its date (`-20251001`): the CLI's init, stream and `modelUsage` don't all write them.
fn bare_model(m: &str) -> &str {
    let m = m.strip_suffix("[1m]").unwrap_or(m);
    m.rsplit_once('-').filter(|(_, d)| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit())).map_or(m, |x| x.0)
}

/// The context size a chat should stay under: `cap`, or 75% of its model's window when that is less (Claude compacts by itself near the window's end).
pub fn size_limit(cap: u64, window: Option<u64>) -> u64 { window.map_or(cap, |w| cap.min(w / 4 * 3)) }

/// A message sent into a running turn (`Chat::inject`): the turn picks it up at its next tool boundary, and a forked side call
/// (`backend/chats.rs` `start_aside`) answers it at once in 1-3 sentences. Kept in memory only (the fork leaves no session file).
#[derive(Clone, Debug, PartialEq)]
pub struct Aside {
    pub id: u64,
    /// The id the message went out with (`Chat::write_message`).
    pub uuid: String,
    /// What you wrote, as the feed shows it (`attach::feed_text`: pictures are noted in front of it), and when.
    pub text: String,
    pub ts: f64,
    pub state: AsideState,
    /// The side call's answer and when it came; None = none (yet, or dropped).
    pub reply: Option<(String, f64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsideState {
    /// Not asked yet (another side call of this chat is running).
    Waiting,
    /// Its side call is running.
    Asking,
    /// Answered, or dropped: the turn ended first (its final message answers it) or the side call failed.
    Done,
}

/// What one side call asks: the asides it covers (oldest first), their texts and the content blocks that go in front: their pictures, and the
/// note on what the user changed by hand (`backend/my_edits.rs`), which the session the side call reads doesn't have yet.
#[derive(Clone, Debug, PartialEq)]
pub struct AsideAsk { pub ids: Vec<u64>, pub texts: Vec<String>, pub blocks: Vec<Value> }

/// What of a message's content (`attach::content`, `my_edits::with_note`) its side call gets besides the words: the pictures and the note in front.
fn aside_blocks(content: &Value) -> Vec<Value> {
    content.as_array().into_iter().flatten().filter(|b| is_image(b) || vstr(b, "text").is_some_and(|t| t.starts_with("<system-reminder>"))).cloned().collect()
}
fn is_image(block: &Value) -> bool { vstr(block, "type") == Some("image") }

/// Asides kept per chat (the oldest go).
const ASIDES_KEPT: usize = 20;

/// What a chat's own stream says about work that ends with its process (`stay_open`). Only from the lines and the times in them, so a replay
/// after a dashboard restart gives the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signs {
    /// The last turn ended with `<state>done</state>`.
    pub done: bool,
    /// When the last turn ended (its `result` line, ms). None = no turn yet, or the line doesn't say.
    pub quiet_since: Option<f64>,
    /// When the turn under way started (its `init` line).
    turn_from: Option<f64>,
    /// When the first turn started: Claude Code has its MCP servers going by then.
    first_turn: Option<f64>,
    /// A task ended after the last turn: Claude Code starts a turn for that by itself.
    stirred: bool,
    /// Messages Claude Code took in and isn't through with (its own word for each, by their ids).
    commands: HashSet<String>,
    /// How many tasks Claude Code's list of background tasks (commands, subagents, workflows) had last.
    listed: usize,
    /// Tasks that started and didn't end, also those in the foreground.
    tasks: HashSet<String>,
    /// Calls of the tools in `HELD_BY` without a result yet, and which tool.
    calls: HashMap<String, String>,
    /// Task ids of the `Monitor`s that didn't end.
    monitors: HashSet<String>,
    wakes: Vec<Wake>,
    /// When the first tool was called (ms): what the process started before that isn't the work of a tool.
    first_tool: Option<f64>,
    /// The permission mode, and whether it was another one before.
    mode: Option<String>,
    mode_moved: bool,
    /// A line, or a part of one that counts here, couldn't be read.
    unread: bool,
}
/// Something that will start a turn by itself, as long as the process lives.
#[derive(Clone, Debug, PartialEq)]
struct Wake {
    /// The id of a `CronCreate`. None = a `ScheduleWakeup` (there is one at most, a new one takes its place).
    cron: Option<String>,
    /// When it comes (ms). None = again and again, or not known.
    due: Option<f64>,
}
/// Tools whose result says that something goes on (or ends) that no other line of the stream tells.
const HELD_BY: [&str; 7] = ["Monitor", "ScheduleWakeup", "CronCreate", "CronDelete", "TaskStop", "EnterPlanMode", "ExitPlanMode"];

impl Signs {
    fn read(&mut self, m: &Value) {
        let at = |k: &str| vstr(m, k).and_then(parse_iso);
        let blocks = |kind: &'static str| m["message"]["content"].as_array().into_iter().flatten().filter(move |b| vstr(b, "type") == Some(kind));
        match (vstr(m, "type").unwrap_or(""), vstr(m, "subtype").unwrap_or("")) {
            ("system", "init") => {
                let from = at("written_at").unwrap_or(0.0);
                if let Some(quiet) = self.quiet_since { self.woke(quiet, from); }
                self.turn_from = Some(from);
                self.first_turn.get_or_insert(from);
                if let Some(p) = vstr(m, "permissionMode") { self.mode_moved |= self.mode.as_deref().is_some_and(|o| o != p); self.mode = Some(p.into()); }
            }
            ("system", "background_tasks_changed") => match m["tasks"].as_array() { Some(t) => self.listed = t.len(), None => self.unread = true },
            ("system", "task_started") => match vstr(m, "task_id") { Some(t) => { self.tasks.insert(t.into()); } None => self.unread = true },
            // Only one that says how it ended: a `Monitor` also reports what it saw, without a status.
            ("system", "task_notification") if matches!(vstr(m, "status"), Some("completed" | "failed" | "stopped" | "killed")) => { self.task_over(vstr(m, "task_id")); self.stirred |= self.turn_from.is_none(); }
            ("command_lifecycle", _) => match (vstr(m, "command_uuid"), vstr(m, "state")) {
                (Some(id), Some("completed" | "cancelled")) => { self.commands.remove(id); }
                (Some(id), _) => { self.commands.insert(id.into()); }
                _ => self.unread = true,
            },
            ("assistant", _) => for b in blocks("tool_use") {
                self.first_tool.get_or_insert(at("timestamp").unwrap_or(0.0));
                if let (Some(id), Some(n)) = (vstr(b, "id"), vstr(b, "name")) { if HELD_BY.contains(&n) { self.calls.insert(id.into(), n.into()); } }
            },
            ("user", _) => {
                // (The readable result stands next to the message, so it is known whose it is only when there is one.)
                let one = blocks("tool_result").count() == 1;
                for b in blocks("tool_result") {
                    let Some(tool) = vstr(b, "tool_use_id").and_then(|id| self.calls.remove(id)) else { continue };
                    if b["is_error"].as_bool() != Some(true) { self.held(&tool, if one { &m["tool_use_result"] } else { &Value::Null }); }
                }
            }
            ("result", _) => {
                self.done = m["is_error"].as_bool() != Some(true) && vstr(m, "result").and_then(|t| crate::transcript::split_state(t).1).is_some_and(|s| s.eq_ignore_ascii_case("done"));
                self.quiet_since = at("written_at");
                (self.turn_from, self.stirred) = (None, false);
            }
            _ => {}
        }
    }
    /// A turn starts at `from`, the last one ended at `quiet`. No line says that a wakeup came. It comes at its time, or when the turn that runs then is
    /// over (seen in transcripts). So one that was due a minute or more ago with no turn since has come before; and one that fell due since
    /// the last turn ended is this turn. One due during a turn may still wait behind a message of the user's: it stays until a later turn tells.
    fn woke(&mut self, quiet: f64, from: f64) {
        self.wakes.retain(|w| w.due.is_none_or(|d| from <= d.max(quiet) + 60e3));
        let this = self.wakes.iter().enumerate().filter_map(|(i, w)| Some((i, w.due.filter(|d| *d > quiet && *d <= from)?))).min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, _)) = this { self.wakes.remove(i); }
    }
    fn task_over(&mut self, id: Option<&str>) { if let Some(id) = id { self.tasks.remove(id); self.monitors.remove(id); } }
    /// A call of one of `HELD_BY` went through; `r` = its result. What can't be read counts as something that never ends.
    fn held(&mut self, tool: &str, r: &Value) {
        match tool {
            "Monitor" => { self.monitors.insert(vstr(r, "taskId").unwrap_or("").into()); }
            // (A resumed chat gets the mode it is saved with.)
            "EnterPlanMode" | "ExitPlanMode" => self.mode_moved = true,
            "TaskStop" => self.task_over(vstr(r, "task_id")),
            "CronDelete" => if let Some(id) = vstr(r, "id") { self.wakes.retain(|w| w.cron.as_deref() != Some(id)); },
            "CronCreate" => self.wakes.push(Wake { cron: Some(vstr(r, "id").unwrap_or("").into()), due: r["nextFireAt"].as_f64().filter(|_| r["recurring"].as_bool() == Some(false)) }),
            _ => {
                let due = r["scheduledFor"].as_f64().filter(|d| *d > 0.0);
                let stopped = r["stopped"].as_bool() == Some(true);
                if stopped || due.is_some() { self.wakes.retain(|w| w.cron.is_some()); }
                if !stopped { self.wakes.push(Wake { cron: None, due }); }
            }
        }
    }
}

/// What only the app around a chat knows. None = not known (yet), which keeps the chat open.
#[derive(Clone, Copy, Debug, Default)]
pub struct Around {
    /// The app shows it as waiting for something, or its second look at the "done" isn't through or says otherwise.
    pub doubt: Option<bool>,
    /// Background jobs its transcript has running.
    pub jobs: Option<usize>,
    /// It is a board step's chat and the step's check or merge is still to come (also a paused one).
    pub step_waits: Option<bool>,
    /// There is text or a picture in its message box.
    pub unsent: Option<bool>,
    /// It is open in a pane, tab or window.
    pub on_screen: Option<bool>,
}

/// All that says whether a chat's process can end without a loss.
#[derive(Clone, Debug)]
pub struct IdleIn {
    pub alive: bool,
    /// The host's log was read to its end after a dashboard restart.
    pub replayed: bool,
    pub turn: bool,
    pub asks: bool,
    /// Messages that wait, or are on their way.
    pub queued: bool,
    /// An answer allowed something for this process only, or nobody knows any more what an answer allowed.
    pub allowed: bool,
    pub signs: Signs,
    pub around: Around,
    /// What runs in the chat's job. None = the host didn't tell.
    pub procs: Option<Procs>,
}

/// Why a chat's process must not be ended.
#[derive(Clone, Debug, PartialEq)]
pub enum StayOpen {
    /// It has ended already, or is about to.
    Ended,
    /// This can't be told now.
    Unknown(&'static str),
    Turn, Asks, Queued, NotDone, Doubt, Task, Monitor, Wakeup, Allowed, Mode, Step, Unsent, OnScreen,
    /// Quiet for less than `REST_AFTER_MS`.
    Early,
    /// A program the chat started still runs (its exe).
    Program(String),
}

/// How long an idle chat keeps its process (the user's choice, 2026-12-25). Claude's prompt cache of these chats lasts an hour, so after that a
/// resume reads no more tokens anew than the open process would.
pub const REST_AFTER_MS: f64 = 60.0 * 60e3;

/// The reason to keep a chat's process, None = it is idle: ending it loses nothing, its next message resumes it. Any doubt is a reason.
/// It doesn't look at how long the chat has been quiet (`Signs::quiet_since`).
pub fn stay_open(i: &IdleIn) -> Option<StayOpen> {
    use StayOpen::*;
    let (s, a) = (&i.signs, &i.around);
    let known = |v: Option<bool>, what, why| match v { None => Some(Unknown(what)), Some(true) => Some(why), Some(false) => None };
    let when = |on: bool, why| on.then_some(why);
    when(!i.alive, Ended)
        .or_else(|| when(!i.replayed, Unknown("its log")))
        .or_else(|| when(s.unread, Unknown("a line of its stream")))
        .or_else(|| when(i.turn, Turn))
        .or_else(|| when(i.asks, Asks))
        .or_else(|| when(i.queued, Queued))
        .or_else(|| when(!s.done, NotDone))
        .or_else(|| when(s.quiet_since.is_none(), Unknown("when its turn ended")))
        .or_else(|| known(a.doubt, "how its turn ended", Doubt))
        .or_else(|| when(s.listed > 0 || !s.tasks.is_empty(), Task))
        .or_else(|| known(a.jobs.map(|n| n > 0), "its jobs", Task))
        .or_else(|| when(!s.calls.is_empty(), Unknown("what a call of it came to")))
        .or_else(|| when(!s.monitors.is_empty(), Monitor))
        .or_else(|| when(!s.wakes.is_empty(), Wakeup))
        .or_else(|| when(i.allowed, Allowed))
        .or_else(|| when(s.mode_moved, Mode))
        .or_else(|| known(a.step_waits, "its step", Step))
        .or_else(|| known(a.unsent, "its message box", Unsent))
        .or_else(|| known(a.on_screen, "what is on screen", OnScreen))
        // (Asked before the last turn ended: that turn can have started something since.)
        .or_else(|| match i.procs.as_ref().filter(|p| s.quiet_since.is_some_and(|q| p.at >= q)) { None => Some(Unknown("its programs")), Some(p) => own_program(p, s.first_turn, s.first_tool).map(Program) })
}

/// The first program in a chat's job that the chat itself may have started. Not one: `claude`, a console window's `conhost.exe`, Claude Code's own search
/// server, and its MCP servers: what `claude` started before the first turn, with what that started before the first tool call (looked at on 2026-12-25: they
/// start with it, a tool never before its call is in the stream). So a program of a hook or of a `/command` counts, what an MCP server starts later
/// (a browser with a page open), and one whose parent is gone.
fn own_program(p: &Procs, first_turn: Option<f64>, first_tool: Option<f64>) -> Option<String> {
    let by: HashMap<u32, &chathost::Proc> = p.list.iter().map(|x| (x.pid, x)).collect();
    let claude = by.get(&p.claude_pid);
    // The child of `claude` that `x` comes from (or is).
    let top = |x: &'_ chathost::Proc| -> Option<u64> {
        let mut x = by.get(&x.pid)?;
        for _ in 0..by.len() {
            // (A "parent" that started later only got its number.)
            let up = by.get(&x.parent).filter(|up| up.started > 0 && up.started <= x.started)?;
            if up.pid == p.claude_pid { return Some(x.started); }
            x = up;
        }
        None
    };
    // FILETIME ticks -> Unix ms.
    let ms = |t: u64| t as f64 / 1e4 - 11_644_473_600_000.0;
    let search = |x: &chathost::Proc| claude.is_some_and(|c| c.name == x.name) && x.cmd.split_whitespace().any(|w| w == "--ant-search-server");
    let its_own = |x: &chathost::Proc| x.pid == p.claude_pid || x.name == "conhost.exe" || top(x).is_some_and(|t| search(x) || (first_turn.is_some_and(|f| ms(t) < f) && first_tool.is_none_or(|f| ms(x.started) < f)));
    p.list.iter().find(|x| !its_own(x)).map(|x| if x.name.is_empty() { format!("process {}", x.pid) } else { x.name.clone() })
}

pub struct Chat {
    pub session_id: String,
    pub cwd: String,
    pub name: Option<String>,
    pub alive: bool,
    pub busy: bool,
    pub draft: String,
    /// The tool call being written or run right now (cleared when its result comes back or the next message starts).
    pub live_tool: Option<LiveTool>,
    /// The calls that write a file, oldest first, also those that are over.
    pub file_calls: Vec<FileCall>,
    /// The ids of the calls of the message under way that have no result yet, in their order.
    msg_calls: Vec<String>,
    /// Tool run times seen live: (tool_use id, input finished ms, result ms; 0 = still running). Not from replays (wrong clock), capped.
    pub tool_times: Vec<(String, f64, f64)>,
    /// Tokens of the turn under way (kept after it ends until the next one starts).
    pub turn_tokens: TurnTokens,
    /// The main model's context window: what the CLI reported at a turn's end, before that `documented_window`. None = not known.
    pub window: Option<u64>,
    /// The model `window` is about, with its `[1m]` (`model` loses that at the first message).
    window_of: String,
    /// The model picked while a turn runs: that turn goes on with the old one, so `window` moves when the stream names it or the turn ends.
    window_next: Option<String>,
    pub pending: Vec<Pending>,
    /// Messages waiting for the turn to end, saved in `hosts/<host_id>.queue` (`save_queue` after every change), so a restart keeps them.
    pub queue: VecDeque<Value>,
    /// Messages on their way to the host, with the number of their stdin line: gone from here once the host has them (`delivered`).
    sending: VecDeque<(u64, Value)>,
    /// What an earlier dashboard left in `sending`: it may have reached Claude, so it is handed back instead of sent.
    leftover: Vec<Value>,
    /// The queue went to another process (`take_queue`): who took it looks after the saved file.
    queue_moved: bool,
    /// The saved queue couldn't be read at reattach (locked): the outbox must not write over it.
    queue_unread: bool,
    /// Stdin lines written so far. The client numbers them the same way (`ClientMsg::Stdin.seq`, from 1 in sending order).
    lines: u64,
    pub started_at: f64,
    pub permission_mode: String,
    pub model: Option<String>,
    /// Extra folders Claude can use besides `cwd` (`--add-dir`, fixed for the life of the process).
    pub add_dirs: Vec<String>,
    pub error: Option<String>,
    /// The last turn ended with an error, or the process died: the work stopped there. `error` also holds notes that say nothing of the kind
    /// (a model switch that didn't work, the credit cap).
    pub died: bool,
    /// Request ids of our `set_model` calls still waiting for an answer.
    model_reqs: Vec<String>,
    /// Permission request id -> its tool_use id (when Claude sends one), so a later tool result clears the prompt.
    tool_ids: HashMap<String, String>,
    /// Requests answered before a dashboard restart (`<host_id>.answered`): a replayed prompt with one of these ids is not shown again.
    answered: HashSet<String>,
    /// What the stream says about work that ends with the process.
    pub signs: Signs,
    /// Replayed prompts of which nobody noted an answer: what it allowed isn't known.
    unnoted: HashSet<String>,
    /// Ids of messages sent that Claude Code didn't say it took in (`Signs::commands` has them from there on).
    untaken: HashSet<String>,
    /// An answer allowed something for this process only (or an older dashboard took it, which didn't note that).
    allowed: bool,
    /// The host's log was read to its end (`Chats::reattach`).
    replayed: bool,
    stderr: String,
    stopping: bool,
    /// Its process was ended because the chat is idle (`rest`): it still counts as open, and the next message resumes it.
    pub rested: bool,
    /// A message is on its way to it (`want`).
    wanted: bool,
    /// To the outbox thread (`run_outbox`). Sending never does IO, so it is fine under the chat lock. None = ended.
    /// The only sender: the outbox ends when this one goes, so never clone it.
    out: Option<Sender<Out>>,
    /// The host's own id (`hosts/<host_id>.json`), fixed for its life; not the session id, which can be remapped.
    host_id: String,
    host_pid: u32,
    /// The process was started with the API key in its environment (bills the API credit, not the plan); fixed for its life.
    pub credit: bool,
    /// A credit chat's last result put this month's tally at the cap: queued messages wait (never sent on the key) until the chat restarts on the plan.
    pub cap_hit: bool,
    /// Messages sent into a running turn, with their quick side replies (newest last).
    pub asides: Vec<Aside>,
    aside_seq: u64,
    /// The blocks (`AsideAsk::blocks`) of the next side call (not in `Aside`, which every feed build clones): the pictures of asides not asked yet, and
    /// every note of this turn's, as its session has a message only once the turn took it in.
    aside_blocks: Vec<Value>,
    /// This chat's messages with pictures, for the feed (`Backend::pics_of`).
    pub pics: crate::attach::SentPics,
}

pub type ChatRef = Arc<Mutex<Chat>>;

#[derive(Default, Clone)]
pub struct Chats { pub map: Arc<Mutex<HashMap<String, ChatRef>>> }

/// Called as `(old_id, new_id)` when Claude's init message reports a different session id than we started with.
pub type OnRemap = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Messages Claude never got, or may not have got. Also what `hosts/<host_id>.queue` holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Unsent {
    #[serde(default)] pub session_id: String,
    /// Never sent (message contents, oldest first).
    #[serde(default)] pub queue: Vec<Value>,
    /// Given to the connection, but the host hasn't said it has them: they may have reached Claude. Older than `queue`, except one typed into a running turn (`Chat::inject`).
    #[serde(default)] pub sending: Vec<Value>,
}
impl Unsent { pub fn is_empty(&self) -> bool { self.queue.is_empty() && self.sending.is_empty() } }
/// Called (no locks held) with messages that will not be sent, to give them back to the user. false = not taken (quitting):
/// the saved file then stays for the next start.
pub type OnUnsent = Arc<dyn Fn(&Unsent) -> bool + Send + Sync>;

/// What a chat gives its outbox thread, in order. `Flush` is answered once everything before it is through (`Chats::flush`).
enum Out { Msg(ClientMsg), Queue(Unsent), Flush(Sender<()>) }

/// A chat's outbox: saves the queue and passes messages on to the connection, in the order they came, so a message is
/// marked as `sending` on disk before its line goes out. Ends when the chat has ended and everything is through.
/// `unread`: the file holds an earlier queue nobody could read; nothing is saved until that one is out of the way. Returned: it still isn't.
fn run_outbox(rx: std::sync::mpsc::Receiver<Out>, to: Sender<ClientMsg>, dir: &Path, host_id: &str, mut unread: bool) -> bool {
    for o in rx {
        match o {
            Out::Msg(m) => { let _ = to.send(m); }
            Out::Queue(u) => { unread = unread && !set_queue_aside(dir, host_id); if !unread { write_queue(dir, host_id, &u); } }
            Out::Flush(done) => { let _ = done.send(()); }
        }
    }
    unread && !set_queue_aside(dir, host_id)
}
pub struct StartOpts {
    pub session_id: String, pub resume: bool, pub cwd: String, pub name: Option<String>, pub permission_mode: String, pub model: Option<String>,
    /// `--effort` level (low|medium|high|xhigh|max); None = Claude Code's default.
    pub effort: Option<String>,
    pub add_dirs: Vec<String>,
    /// Claude Code agent the chat runs as (`--agent`), passed again on every resume.
    pub agent: Option<String>,
    /// Run the chat's commands in a visible terminal (`terminal` MCP server) instead of Claude's `Bash` / `PowerShell`; chat-meta `terminal`.
    pub terminal: bool,
    /// Run on the API credit: the host gets `--api-credit` and puts the saved key in `claude`'s environment (`chathost::run_from_args`).
    /// The caller has weighed key and cap (`anthropic::resolve_chat`).
    pub credit: bool,
    /// User-scope MCP servers this chat must not start (`mcp::denied`), passed as a `--settings` file.
    pub deny_mcp: Vec<String>,
    /// The chat's messages with pictures (`Backend::pics_of`): there before anyone can send to it.
    pub pics: crate::attach::SentPics,
    pub on_remap: Option<OnRemap>,
    pub on_unsent: Option<OnUnsent>,
}

/// What the dashboard saves next to a host's files (`hosts/<host_id>.chat.json`), so a restarted dashboard knows
/// which chat a host runs. Name, mode, model and folders come from chat-meta; these are only the fallback.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostChat {
    pub session_id: String,
    pub cwd: String,
    #[serde(default)] pub started_at: f64,
    #[serde(default)] pub permission_mode: Option<String>,
    #[serde(default)] pub model: Option<String>,
    /// The host's `claude` runs with the API key in its environment (bills the API credit, not the plan). Older files: false.
    #[serde(default)] pub credit: bool,
}

pub fn chat_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.chat.json")) }
pub fn answered_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.answered")) }
/// Do these `updatedPermissions` of an answer end with the process? (Those with another destination are in a settings file.)
fn for_this_process(p: &Value) -> bool {
    !p.is_null() && p.as_array().is_none_or(|a| a.iter().any(|s| vstr(s, "type") == Some("setMode") || !matches!(vstr(s, "destination"), Some("userSettings" | "projectSettings" | "localSettings"))))
}
/// `<id>.answered`: the request ids, and whether one of the answers was for that process only. An id without its second line is from an older dashboard.
fn read_answered(text: &str) -> (HashSet<String>, bool) {
    let (notes, ids): (HashSet<&str>, HashSet<&str>) = text.lines().map(str::trim).filter(|l| !l.is_empty()).partition(|l| l.contains(' '));
    let allowed = ids.iter().any(|id| !notes.contains(format!("{id} lasts").as_str()));
    (ids.into_iter().map(String::from).collect(), allowed)
}
/// A message just reached host `id`: if it is a permission answer, remember its request id in `<id>.answered`, and in a line of its own (an older
/// dashboard takes each line for an id) whether what it allowed `lasts` or was for the `process` only.
fn record_answered(dir: &Path, id: &str, m: &ClientMsg) {
    use std::io::Write;
    let ClientMsg::Stdin { line, .. } = m else { return };
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    if vstr(&v, "type") != Some("control_response") { return; }
    let Some(rid) = vstr(&v["response"], "request_id") else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(answered_path(dir, id)) {
        let note = if for_this_process(&v["response"]["response"]["updatedPermissions"]) { "process" } else { "lasts" };
        let _ = f.write_all(format!("{rid}\n{rid} {note}\n").as_bytes());
    }
}
fn write_host_chat(dir: &Path, id: &str, hc: &HostChat) {
    let tmp = dir.join(format!("{id}.chat.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, serde_json::to_vec(hc).unwrap_or_default()).is_ok() { let _ = std::fs::rename(&tmp, chat_path(dir, id)); }
}
/// `<id>.cost` of a credit chat's host: how much of the session's running `total_cost_usd` is already in the monthly tally (`{"talliedTo":N}`;
/// `{}` = a resumed process whose first result isn't in yet). Per host, so a replay after a dashboard restart never adds a turn twice
/// and a turn that ended while no dashboard was attached is added on reattach.
pub fn cost_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.cost")) }
fn read_tallied(dir: &Path, id: &str) -> Option<f64> { serde_json::from_slice::<Value>(&std::fs::read(cost_path(dir, id)).ok()?).ok()?.get("talliedTo")?.as_f64() }
fn write_tallied(dir: &Path, id: &str, v: Option<f64>) {
    let tmp = dir.join(format!("{id}.cost.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, json!({ "talliedTo": v }).to_string()).is_ok() { let _ = std::fs::rename(&tmp, cost_path(dir, id)); }
}
/// A credit chat's `result` line: add what is new to this month's tally. True = the month's cap is now reached.
fn tally_result(dir: &Path, id: &str, m: &Value) -> bool {
    if let Some(cum) = m["total_cost_usd"].as_f64().filter(|c| c.is_finite()) {
        let (add, to) = crate::anthropic::turn_cost(read_tallied(dir, id), cum, crate::anthropic::result_estimate(m, ""));
        crate::anthropic::record_chat_cost(add);
        write_tallied(dir, id, Some(to));
    }
    crate::anthropic::cap_reached()
}
pub fn queue_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.queue")) }
/// A few tries, 50 ms apart: a virus scanner or indexer can hold a file for a moment. Short, because a `{kill}` waits behind a save.
fn few_tries<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    for _ in 0..4 { match f() { Err(e) if e.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(50)), r => return r } }
    f()
}
/// Save what host `id`'s chat still has to send; nothing = no file. A save that fails removes the file: an old one could send a message twice.
pub fn write_queue(dir: &Path, id: &str, u: &Unsent) {
    if u.is_empty() { return remove_queue(dir, id); }
    let data = serde_json::to_vec(u).unwrap_or_default();
    if let Err(e) = few_tries(|| write_atomic(&queue_path(dir, id), &data)) { eprintln!("chat host {id}: the queue could not be saved: {e}"); remove_queue(dir, id); }
}
pub fn remove_queue(dir: &Path, id: &str) {
    if let Err(e) = few_tries(|| std::fs::remove_file(queue_path(dir, id))) { if e.kind() != std::io::ErrorKind::NotFound { eprintln!("chat host {id}: the saved queue could not be removed: {e}"); } }
}
/// The saved queue of host `id` (none = empty). A damaged file is moved aside (`<id>.queue.bad-<ms>`).
/// Err = the file is still there and can't be used now (locked): it must not be written over or removed (`set_queue_aside`).
fn read_queue(dir: &Path, id: &str) -> Result<Unsent, String> {
    let p = queue_path(dir, id);
    let e = match few_tries(|| std::fs::read(&p)) {
        Ok(b) => match serde_json::from_slice::<Unsent>(&b) {
            Ok(u) => return Ok(u),
            Err(e) => match std::fs::rename(&p, dir.join(format!("{id}.queue.bad-{}", now_ms() as u64))) { Ok(()) => { eprintln!("chat host {id}: the saved queue is damaged ({e}), moved aside"); return Ok(Unsent::default()); } Err(e) => e },
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Unsent::default()),
        Err(e) => e,
    };
    eprintln!("chat host {id}: the saved queue can't be read now: {e}");
    Err(e.to_string())
}
/// Give a saved queue that couldn't be read a name of its own (`<id>-<ms>.queue`, no host), so the next start hands it back (`dead_queues`).
fn set_queue_aside(dir: &Path, id: &str) -> bool {
    match std::fs::rename(queue_path(dir, id), dir.join(format!("{id}-{}.queue", now_ms() as u64))) { Ok(()) => true, Err(e) => e.kind() == std::io::ErrorKind::NotFound }
}
/// Saved queues of hosts that are gone (no `<id>.json`; call after `scan_hosts`): host id and what was left.
pub fn dead_queues(dir: &Path) -> Vec<(String, Unsent)> {
    dir_files(dir).iter().filter_map(|n| n.strip_suffix(".queue")).filter(|id| !chathost::info_path(dir, id).exists())
        .filter_map(|id| Some((id.to_string(), read_queue(dir, id).ok()?))).collect()
}

/// Every file the dashboard or the host keeps for host `id` (the host removes `<id>.json` itself when it ends), except its
/// `<id>.queue`: that holds messages you wrote, and goes only once they are sent or handed back (`dead_queues`).
fn remove_host_files(dir: &Path, id: &str) {
    for p in [chathost::info_path(dir, id), chathost::log_path(dir, id), chathost::err_path(dir, id), chathost::exit_path(dir, id), chat_path(dir, id), answered_path(dir, id), cost_path(dir, id)] { let _ = std::fs::remove_file(p); }
}

/// Which chat a host runs: the saved `<id>.chat.json`, else the session id and folder from the init line in its log.
pub fn host_chat(dir: &Path, id: &str) -> Option<HostChat> {
    if let Some(hc) = std::fs::read(chat_path(dir, id)).ok().and_then(|b| serde_json::from_slice::<HostChat>(&b).ok()).filter(|h| !h.session_id.is_empty()) { return Some(hc); }
    let log = std::fs::read(chathost::log_path(dir, id)).ok()?;
    String::from_utf8_lossy(&log).lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|m| vstr(m, "type") == Some("system") && vstr(m, "subtype") == Some("init"))
        .and_then(|m| Some(HostChat { session_id: vstr(&m, "session_id")?.into(), cwd: vstr(&m, "cwd").unwrap_or("").into(), started_at: 0.0,
            permission_mode: vstr(&m, "permissionMode").map(Into::into), model: vstr(&m, "model").map(Into::into),
            credit: cost_path(dir, id).exists() })) // a credit host's `<id>.cost` is written before it starts, so a lost `.chat.json` doesn't turn it into an untallied plan chat
}

/// What a dashboard start does with a host it finds.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum HostFate {
    /// Alive, answers, same wire protocol: reattach.
    Attach,
    /// Its process is gone: its files are stale.
    Drop,
    /// Alive but silent, or an older protocol: leave it running and its files alone (never kill a host we can't talk to).
    Leave,
}
pub fn host_fate(alive: bool, pong: bool, compatible: bool) -> HostFate {
    if !alive { HostFate::Drop } else if pong && compatible { HostFate::Attach } else { HostFate::Leave }
}

/// Files of a host that ended while no dashboard was attached (no `<id>.json` left) are removed once this old.
const ORPHAN_AGE: Duration = Duration::from_secs(600);

#[derive(Debug, Clone)]
pub struct FoundHost { pub host_id: String, pub info: HostInfo, pub chat: Option<HostChat> }

/// Look at every `hosts/<id>.json`: drop the files of hosts whose process is dead, return the ones to reattach.
/// `alive(pid)` / `ping(info)` are passed in so the tests can fake them (live: `pid_alive`, `ping_host`).
/// A live pid counts only if it is still that host (`chathost::is_our_host`: a reused pid is a dead host).
/// Also removes leftover log/err/chat files of hosts that ended long ago. Never kills anything.
pub fn scan_hosts(dir: &Path, alive: &dyn Fn(u32) -> bool, ping: &dyn Fn(&HostInfo) -> bool) -> Vec<FoundHost> {
    scan_hosts_with(dir, &|i: &HostInfo| alive(i.pid) && chathost::is_our_host(i), ping)
}

/// `<id>.json` names in `dir` (not `<id>.chat.json`, nor a temp file) with their file names.
fn host_ids(names: &[String]) -> impl Iterator<Item = &str> { names.iter().filter_map(|n| n.strip_suffix(".json").filter(|id| !id.is_empty() && !id.contains('.'))) }
fn dir_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.file_name().to_string_lossy().into_owned()).collect()
}

/// Every host in `dir` that is running (whatever its protocol, answering or not), for stopping them all.
pub fn running_hosts(dir: &Path) -> Vec<(String, HostInfo)> {
    let names = dir_files(dir);
    host_ids(&names).filter_map(|id| Some((id.to_string(), chathost::read_info(dir, id).filter(chathost::host_alive)?))).collect()
}

fn scan_hosts_with(dir: &Path, alive: &dyn Fn(&HostInfo) -> bool, ping: &dyn Fn(&HostInfo) -> bool) -> Vec<FoundHost> {
    let names = dir_files(dir);
    let mut found = vec![];
    for id in host_ids(&names) {
        let Some(info) = chathost::read_info(dir, id) else { continue }; // unreadable: leave it
        let live = alive(&info);
        match host_fate(live, live && ping(&info), chathost::protocol_compatible(&info)) {
            HostFate::Drop => remove_host_files(dir, id),
            HostFate::Attach => found.push(FoundHost { host_id: id.to_string(), chat: host_chat(dir, id), info }),
            HostFate::Leave => eprintln!("chat host {id} (pid {}) is running but can't be reattached; left alone", info.pid),
        }
    }
    let now = std::time::SystemTime::now();
    for n in &names {
        let Some((id, ext)) = n.split_once('.') else { continue };
        if !(matches!(ext, "out" | "err" | "exit" | "chat.json" | "answered" | "cost") || ext.starts_with("queue.tmp")) || chathost::info_path(dir, id).exists() { continue; }
        let old = std::fs::metadata(dir.join(n)).and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age > ORPHAN_AGE);
        if old { let _ = std::fs::remove_file(dir.join(n)); }
    }
    found
}

/// Is a host alive and talking? Token + `{ping}` on a short connection of its own (no attach, so it takes no client's place).
pub fn ping_host(info: &HostInfo) -> bool {
    use std::io::{BufRead, BufReader, Write};
    (0..3).any(|i| {
        if i > 0 { std::thread::sleep(Duration::from_millis(300)); }
        let Ok(s) = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], info.port)), Duration::from_millis(500)) else { return false };
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
        let msg = format!("{}\n{}\n", info.token, serde_json::to_string(&ClientMsg::Ping).unwrap_or_default());
        if (&s).write_all(msg.as_bytes()).is_err() { return false; }
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).is_ok() && chathost::parse_host(&line) == Ok(HostMsg::Pong)
    })
}

impl Chat {
    #[allow(clippy::too_many_arguments)]
    fn new(session_id: String, cwd: String, name: Option<String>, permission_mode: String, model: Option<String>, add_dirs: Vec<String>, started_at: f64,
        out: Option<Sender<Out>>, host_id: String, host_pid: u32) -> Chat {
        let window = model.as_deref().and_then(documented_window);
        let window_of = model.clone().unwrap_or_default();
        Chat { window, window_of, window_next: None, session_id, cwd, name, alive: true, busy: false, draft: String::new(), live_tool: None, file_calls: vec![], msg_calls: vec![], tool_times: vec![], turn_tokens: TurnTokens::default(), pending: vec![], queue: VecDeque::new(), sending: VecDeque::new(), leftover: vec![], queue_moved: false, queue_unread: false, lines: 0, started_at, permission_mode, model, add_dirs,
            error: None, died: false, model_reqs: vec![], tool_ids: HashMap::new(), answered: HashSet::new(), signs: Signs::default(), unnoted: HashSet::new(), untaken: HashSet::new(), allowed: false, replayed: true, stderr: String::new(), stopping: false, rested: false, wanted: false, out, host_id, host_pid, credit: false, cap_hit: false, asides: vec![], aside_seq: 0, aside_blocks: vec![], pics: Default::default() }
    }

    /// Send a message you typed. Mid-turn it goes to Claude at once (not queued): the running turn picks it up at its next tool
    /// boundary and answers it in its final message, and an `Aside` records it for a quick side reply. true = it went into a
    /// running turn (start a side call). Not mid-turn: a plain `send`.
    pub fn inject(&mut self, content: Value, text: &str) -> Result<bool, String> {
        // A credit chat past the month's cap adds nothing to a turn on the key: it waits in the queue like before.
        if !self.busy || (self.credit && self.cap_hit) { return self.send(content).map(|_| false); }
        self.wanted = false;
        let blocks = aside_blocks(&content);
        let Some(uuid) = self.write_message(content) else { return Err("Claude for this chat has stopped. Send again to restart it.".into()) };
        self.aside_seq += 1;
        let text = crate::attach::feed_text(text, blocks.iter().filter(|b| is_image(b)).count());
        self.aside_blocks.extend(blocks);
        self.asides.push(Aside { id: self.aside_seq, uuid, text, ts: now_ms(), state: AsideState::Waiting, reply: None });
        if self.asides.len() > ASIDES_KEPT { let cut = self.asides.len() - ASIDES_KEPT; self.asides.drain(..cut); }
        Ok(true)
    }

    /// A note from the dashboard into the running turn (the board's context cap): written to stdin at once, folded in at the turn's next
    /// tool boundary like `inject`, but never queued, never a new turn and no `Aside` (nobody typed it, no side call). false = not sent:
    /// no turn is running, a credit chat is past the cap, or Claude for this chat has stopped.
    pub fn nudge(&mut self, text: &str) -> bool {
        if !self.busy || !self.turn_tokens.open || (self.credit && self.cap_hit) { return false; }
        let id = new_uuid();
        let ok = self.write(&json!({ "type": "user", "uuid": &id, "message": { "role": "user", "content": text } }));
        if ok { self.untaken.insert(id); }
        ok
    }

    /// The next side call to start, if any: none while one runs or once the turn is over; else every waiting aside in one call.
    pub fn take_aside(&mut self) -> Option<AsideAsk> {
        if !self.busy || !self.alive || self.asides.iter().any(|a| a.state == AsideState::Asking) { return None; }
        let mut ask = AsideAsk { ids: vec![], texts: vec![], blocks: vec![] };
        for a in self.asides.iter_mut().filter(|a| a.state == AsideState::Waiting) { a.state = AsideState::Asking; ask.ids.push(a.id); ask.texts.push(a.text.clone()); }
        ask.blocks = self.aside_blocks.clone();
        self.aside_blocks.retain(|b| !is_image(b));
        (!ask.ids.is_empty()).then_some(ask)
    }

    /// What `stay_open` needs to know. No IO: the host was asked before (`chathost::ask_procs`), without the chat's lock.
    pub fn idle_in(&self, around: Around, procs: Option<Procs>) -> IdleIn {
        IdleIn { alive: self.alive && !self.stopping, replayed: self.replayed, turn: self.busy || self.turn_tokens.open || self.signs.turn_from.is_some() || self.signs.stirred, asks: !self.pending.is_empty(),
            queued: self.wanted || !self.queue.is_empty() || !self.sending.is_empty() || !self.leftover.is_empty() || self.queue_unread || !self.model_reqs.is_empty() || !self.untaken.is_empty() || !self.signs.commands.is_empty(),
            allowed: self.allowed || !self.unnoted.is_empty(), signs: self.signs.clone(), around, procs }
    }

    /// End the process of an idle chat (`stay_open`) that has been quiet for `REST_AFTER_MS`; the chat itself stays (`rested`). Looked at and done
    /// under one lock, so no message comes in between. Returned: why it stays open.
    pub fn rest(&mut self, now: f64, around: Around, procs: Option<Procs>) -> Option<StayOpen> {
        let why = stay_open(&self.idle_in(around, procs)).or_else(|| self.signs.quiet_since.is_none_or(|q| now - q < REST_AFTER_MS).then_some(StayOpen::Early));
        if why.is_none() { self.rested = true; self.kill(); }
        why
    }
    pub fn host_id(&self) -> &str { &self.host_id }
    /// Its last turn ended at `quiet` with "done", and Claude is through with every message.
    #[cfg(test)]
    pub fn settled_for_test(&mut self, quiet: f64) { (self.signs.done, self.signs.quiet_since) = (true, Some(quiet)); self.untaken.clear(); }
    /// A message is about to be sent: from here on the process isn't ended for being idle. false = it was, and the message needs a new one.
    pub fn want(&mut self) -> bool { self.wanted = !self.rested; self.wanted }
    /// A chat that was `rested` when the dashboard closed: no process, its next message resumes it.
    /// `credit` = its next message is billed to the API key.
    #[allow(clippy::too_many_arguments)]
    pub fn resting(session_id: String, cwd: String, name: Option<String>, permission_mode: String, model: Option<String>, add_dirs: Vec<String>, started_at: f64, credit: bool) -> ChatRef {
        let mut c = Chat::new(session_id, cwd, name, permission_mode, model, add_dirs, started_at, None, String::new(), 0);
        (c.alive, c.rested, c.credit) = (false, true, credit);
        Arc::new(Mutex::new(c))
    }
    /// What the feed shows of the process before this one and no transcript has.
    fn carry_on(&mut self, was: &Chat) {
        (self.asides, self.aside_seq, self.tool_times) = (was.asides.clone(), was.aside_seq, was.tool_times.clone());
        self.turn_tokens = TurnTokens { open: false, ..was.turn_tokens };
        // Switched between a model and its `[1m]` meanwhile: the stream's names don't tell the two apart (`window_streamed`), so the old window would stay.
        let (a, b) = (&self.window_of, &was.window_of);
        if bare_model(a) != bare_model(b) || a.ends_with("[1m]") == b.ends_with("[1m]") { (self.window, self.window_of) = (was.window, was.window_of.clone()); }
    }

    /// No result comes any more for the file calls that have none.
    fn end_calls(&mut self) { for c in self.file_calls.iter_mut().filter(|c| c.state == CallState::Open) { (c.state, c.held) = (CallState::Failed, false); } }
    /// Which file calls can't have run yet: one that waits for an OK, and all behind a call without a result (a command that runs, or waits itself), as Claude
    /// Code starts one that changes something only once those before it are through. (A subagent's prompt or result says nothing of them: its call isn't in
    /// the message.)
    fn hold_calls(&mut self) {
        let asked = |id: &String| self.pending.iter().any(|p| self.tool_ids.get(&p.request_id) == Some(id));
        let wait = &self.msg_calls[usize::from(!self.msg_calls.first().is_some_and(asked)).min(self.msg_calls.len())..];
        for c in &mut self.file_calls { c.held = c.state == CallState::Open && wait.contains(&c.id); }
    }
    /// The file calls of a chat that said these lines.
    #[cfg(test)]
    pub fn calls_after(lines: &[Value]) -> Vec<FileCall> { let mut c = tests::blank(); for l in lines { c.on_message(l, false); } c.file_calls }
    /// A chat in the middle of a turn (or idle), with no process behind it.
    #[cfg(test)]
    pub fn for_test(id: &str, busy: bool) -> ChatRef { let mut c = tests::blank(); (c.session_id, c.busy) = (id.into(), busy); Arc::new(Mutex::new(c)) }
    /// The turn is over: asides not answered yet never will be (a side call still running is ignored when it returns).
    fn drop_asides(&mut self) { self.aside_blocks.clear(); for a in self.asides.iter_mut().filter(|a| a.state != AsideState::Done) { a.state = AsideState::Done; } }

    /// A side call came back (`reply` None = it failed). Only asides still asking take it (the turn may have ended first):
    /// the newest of them shows the reply, the others it covered are done.
    pub fn aside_answered(&mut self, ids: &[u64], reply: Option<String>) {
        let at = now_ms();
        let newest = self.asides.iter().filter(|a| ids.contains(&a.id) && a.state == AsideState::Asking).map(|a| a.id).max();
        for a in self.asides.iter_mut().filter(|a| ids.contains(&a.id) && a.state == AsideState::Asking) {
            a.state = AsideState::Done;
            if Some(a.id) == newest { a.reply = reply.clone().map(|r| (r, at)); }
        }
    }

    /// Note the pictures of a message that is about to be sent or queued, for the feed; `write_message` adds its id. One that never goes
    /// out keeps none, so no line shows its pictures.
    pub fn note_pics(&self, content: &Value, thumbs: Vec<crate::attach::Thumb>) {
        if thumbs.is_empty() { return; }
        let mut p = self.pics.lock().unwrap();
        p.push(crate::attach::Sent { key: crate::attach::content_key(content), id: None, thumbs });
        if p.len() > crate::attach::SENT_KEPT { p.remove(0); }
    }

    /// Queue one stdin line for the host. false = this chat has ended.
    fn write(&mut self, v: &Value) -> bool {
        let ok = self.out.as_ref().is_some_and(|t| t.send(Out::Msg(ClientMsg::stdin(v.to_string()))).is_ok());
        if ok { self.lines += 1; }
        ok
    }

    /// Write a user message. It is saved as `sending` before its line goes out and until the host has it: if this app ends in between, the
    /// next start hands it back, and never sends it twice. Returns the id it went out with: Claude Code (2.1.354) logs the message under it,
    /// as its own line's `uuid` or, taken into a running turn, as the `source_uuid` of a queued command. None = this chat has ended.
    fn write_message(&mut self, content: Value) -> Option<String> {
        let id = new_uuid();
        let line = json!({ "type": "user", "uuid": &id, "message": { "role": "user", "content": &content } });
        let key = content.as_array().is_some_and(|c| c.iter().any(is_image)).then(|| crate::attach::content_key(&content));
        self.sending.push_back((self.lines + 1, content));
        self.save_queue();
        if !self.write(&line) { self.sending.pop_back(); return None; }
        self.untaken.insert(id.clone());
        if let Some(k) = key { if let Some(s) = self.pics.lock().unwrap().iter_mut().find(|s| s.id.is_none() && s.key == k) { s.id = Some(id.clone()); } }
        Some(id)
    }

    /// Everything that isn't known to have reached the host.
    fn unsent(&self) -> Unsent {
        Unsent { session_id: self.session_id.clone(), queue: self.queue.iter().cloned().collect(), sending: self.leftover.iter().chain(self.sending.iter().map(|s| &s.1)).cloned().collect() }
    }
    /// Have the outbox save the queue as it is now (no IO here). After every change to `queue`, `sending`, `leftover` or the session id.
    fn save_queue(&self) { if let Some(t) = &self.out { let _ = t.send(Out::Queue(self.unsent())); } }

    /// Send the oldest queued message.
    fn send_next(&mut self) {
        let Some(next) = self.queue.pop_front() else { return };
        if let Err(e) = self.send(next.clone()) { self.queue.push_front(next); self.save_queue(); self.error = Some(e); }
    }

    /// The host has stdin line `seq` (and every one before it).
    fn delivered(&mut self, seq: u64) {
        let n = self.sending.len();
        self.sending.retain(|s| s.0 > seq);
        if self.sending.len() != n { self.save_queue(); }
    }

    /// A turn is over: the next queued message starts, unless the month's credit cap holds this chat.
    fn turn_over(&mut self) {
        if self.credit && self.cap_hit {
            // Past the monthly cap nothing more starts on the key: queued messages wait, and the next send restarts this chat on the plan.
            let q = self.queue.len();
            let note = format!("This month's API credit cap is reached. {}Your next message continues this chat on the plan.", if q > 0 { format!("{q} queued message{} wait{}. ", if q > 1 { "s" } else { "" }, if q > 1 { "" } else { "s" }) } else { String::new() });
            self.error = Some(match self.error.take() { Some(e) => format!("{e}\n{note}"), None => note });
        } else { self.send_next(); }
    }

    /// The replay is through. If its last turn is over, no live line will release what is queued, so it goes now.
    fn release_after_replay(&mut self) { if !self.busy && self.pending.is_empty() && !self.queue.is_empty() { self.turn_over(); } }

    /// What an earlier dashboard may already have sent, to hand back; `leftover_taken` once that is done.
    fn leftover(&self) -> Option<Unsent> { (!self.leftover.is_empty()).then(|| Unsent { session_id: self.session_id.clone(), queue: vec![], sending: self.leftover.clone() }) }
    fn leftover_taken(&mut self) { self.leftover.clear(); self.save_queue(); }

    /// Take the waiting messages for another process of this chat. The saved file (host id returned) still holds them: the caller
    /// removes it once they have a new place.
    pub fn take_queue(&mut self) -> (String, Vec<Value>) {
        self.queue_moved = !self.queue.is_empty();
        (self.host_id.clone(), self.queue.drain(..).collect())
    }

    /// Take over messages from another process of this chat: the first one starts now, the rest queue. Returns them if this chat has ended.
    pub fn send_all(&mut self, msgs: Vec<Value>) -> Vec<Value> {
        if self.out.is_none() { return msgs; }
        self.queue.extend(msgs);
        if self.busy { self.save_queue(); } else { self.send_next(); }
        vec![]
    }

    /// Send (or queue, if Claude is mid-turn) a user message.
    /// `content` is a plain string or a list of content blocks (text + images).
    pub fn send(&mut self, content: Value) -> Result<(), String> {
        self.wanted = false;
        if self.busy { self.queue.push_back(content); self.save_queue(); return Ok(()); }
        self.busy = true;
        self.error = None;
        self.died = false;
        if self.write_message(content).is_none() {
            self.busy = false;
            return Err("Claude for this chat has stopped. Send again to restart it.".into());
        }
        Ok(())
    }

    pub fn answer(&mut self, request_id: &str, allow: bool, always: bool, message: Option<&str>) -> Result<(), String> {
        let Some(idx) = self.pending.iter().position(|p| p.request_id == request_id) else { return Err("That request is no longer waiting".into()) };
        let p = self.pending[idx].clone();
        let response = if allow {
            let mut r = json!({ "behavior": "allow", "updatedInput": p.input });
            if always { if let Some(s) = &p.suggestions { r["updatedPermissions"] = s.clone(); } }
            r
        } else {
            let msg = match message.map(str::trim).filter(|m| !m.is_empty()) {
                Some(m) => format!("The user replied instead of approving: {m}"),
                None => "The user denied this action.".into(),
            };
            json!({ "behavior": "deny", "message": msg })
        };
        // Written to `<host_id>.answered` by the connection thread once it has reached the host (`record_answered`), so a
        // dashboard restart doesn't ask again, but an answer that never got there is asked again.
        if !self.write(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request_id, "response": &response } })) {
            return Err("Claude for this chat has stopped".into());
        }
        self.allowed |= for_this_process(&response["updatedPermissions"]);
        self.unnoted.remove(request_id);
        self.pending.remove(idx);
        self.tool_ids.remove(request_id);
        self.hold_calls();
        Ok(())
    }

    pub fn interrupt(&mut self) {
        if !self.queue.is_empty() { self.queue.clear(); self.save_queue(); }
        self.write(&json!({ "type": "control_request", "request_id": new_uuid(), "request": { "subtype": "interrupt" } }));
    }

    /// Switch the model of the running process; it applies from the next turn. `None` = Claude Code's default.
    pub fn set_model(&mut self, model: Option<&str>) -> Result<(), String> {
        let rid = new_uuid();
        let mut req = json!({ "subtype": "set_model" });
        if let Some(m) = model { req["model"] = json!(m); }
        if !self.write(&json!({ "type": "control_request", "request_id": rid, "request": req })) { return Err("Claude for this chat has stopped".into()); }
        self.model_reqs.push(rid);
        if let Some(m) = model { self.model = Some(m.into()); } // shown right away; the answer (or the next turn) corrects it
        Ok(())
    }

    /// Ask the host to end `claude` (queued; the connection thread sends it, reconnecting if needed).
    pub fn kill(&mut self) {
        self.stopping = true;
        if let Some(t) = &self.out { let _ = t.send(Out::Msg(ClientMsg::Kill)); }
    }

    /// The process is gone (`failed` = it wasn't a clean exit). `err_file` = the host's stderr file, else what came over the connection.
    /// Returns what was not sent, to hand back.
    fn ended(&mut self, failed: bool, err_file: &str) -> Unsent {
        let (left, unsent) = (self.unsent(), self.queue.len());
        self.alive = false; self.busy = false; self.pending.clear(); self.draft.clear(); self.live_tool = None; self.end_calls(); self.out = None; self.drop_asides();
        self.queue.clear(); self.sending.clear(); self.leftover.clear();
        if self.stopping { return left; }
        let stderr = if err_file.trim().is_empty() { self.stderr.trim() } else { err_file.trim() };
        if failed { self.died = true; self.error = Some(clip(if stderr.is_empty() { "Claude exited unexpectedly" } else { stderr }, 400)); }
        if unsent > 0 { let e = format!("{unsent} queued message{} not sent.", if unsent > 1 { "s were" } else { " was" }); self.error = Some(match &self.error { Some(x) => format!("{x}\n{e}"), None => e }); }
        left
    }

    /// The chat runs `model` now: another one than `window` is about means another window.
    fn window_model(&mut self, model: &str) {
        if self.window_of != model { self.window = documented_window(model); self.window_of = model.into(); }
    }

    /// A call of the main model starts; the stream names it without `[1m]`, so the fuller name known already counts when it is the same model.
    fn window_streamed(&mut self, model: &str) {
        if bare_model(&self.window_of) == bare_model(model) { return; }
        let next = self.window_next.take_if(|n| bare_model(n) == bare_model(model));
        self.window_model(next.as_deref().unwrap_or(model));
    }

    /// A `result` line's `modelUsage` lists every model of the session (subagents, the advisor): take the main model's window.
    fn window_reported(&mut self, usage: &Value) {
        let Some(o) = usage.as_object() else { return };
        let of = &self.window_of;
        let u = o.get(of).or_else(|| o.iter().find(|(k, _)| bare_model(k) == bare_model(of)).map(|x| x.1));
        if let Some(w) = u.and_then(|u| u["contextWindow"].as_u64()).filter(|w| *w > 0) { self.window = Some(w); }
    }

    /// One stdout line from Claude. `replay` = an old line from the host's log, read again after a dashboard restart:
    /// it rebuilds the state (busy, pending prompts, model) but has no side effects (no limit readings, no queued sends).
    fn on_message(&mut self, m: &Value, replay: bool) -> Option<String> {
        let mut new_id = None;
        self.signs.read(m);
        match vstr(m, "type").unwrap_or("") {
            "system" => {
                if vstr(m, "subtype") == Some("init") {
                    if let Some(md) = vstr(m, "model") { self.model = Some(md.into()); self.window_model(md); }
                    if let Some(sid) = vstr(m, "session_id") { if sid != self.session_id { new_id = Some(sid.to_string()); } }
                }
                // `/compact` done (CLI 2.1.350: `{"subtype":"compact_boundary","compact_metadata":{"pre_tokens":…,"post_tokens":…}}`): the next call reads only the summary.
                if vstr(m, "subtype") == Some("compact_boundary") { if let Some(p) = m["compact_metadata"]["post_tokens"].as_u64() { self.turn_tokens.context = p; } }
            }
            "stream_event" => {
                if !m["parent_tool_use_id"].is_null() { return None; } // subagent streams
                let e = &m["event"];
                match vstr(e, "type") {
                    // Claude also starts turns on its own (background agents/tasks reporting back), not only when you send.
                    Some("message_start") => { self.busy = true; self.draft.clear(); self.live_tool = None; self.end_calls(); self.msg_calls.clear(); self.turn_tokens.message_start(&e["message"]["usage"]); if let Some(md) = vstr(&e["message"], "model") { self.model = Some(md.into()); self.window_streamed(md); } }
                    Some("message_delta") => { if let Some(o) = e["usage"]["output_tokens"].as_u64() { self.turn_tokens.msg_final = Some(o); } }
                    Some("content_block_delta") if vstr(&e["delta"], "type") == Some("text_delta") => { let t = vstr(&e["delta"], "text").unwrap_or(""); self.turn_tokens.msg_chars += t.chars().count() as u64; self.draft.push_str(t); }
                    Some("content_block_delta") if vstr(&e["delta"], "type") == Some("thinking_delta") => { self.turn_tokens.msg_chars += vstr(&e["delta"], "thinking").map_or(0, |t| t.chars().count() as u64); }
                    Some("content_block_start") if vstr(&e["content_block"], "type") == Some("tool_use") => {
                        let b = &e["content_block"];
                        if let Some(id) = vstr(b, "id") { self.msg_calls.push(id.into()); }
                        if let (Some("Write" | "Edit"), Some(id)) = (vstr(b, "name"), vstr(b, "id")) {
                            if self.file_calls.len() >= FILE_CALLS { self.file_calls.remove(0); }
                            self.file_calls.push(FileCall { id: id.into(), state: CallState::Open, view: None, held: false });
                        }
                        self.live_tool = Some(LiveTool { id: vstr(b, "id").unwrap_or("").into(), name: vstr(b, "name").unwrap_or("").into(), json: String::new(), started: now_ms(), written: None });
                    }
                    Some("content_block_delta") if vstr(&e["delta"], "type") == Some("input_json_delta") => {
                        self.turn_tokens.msg_chars += vstr(&e["delta"], "partial_json").map_or(0, |t| t.chars().count() as u64);
                        if let Some(t) = self.live_tool.as_mut().filter(|t| t.written.is_none()) { t.json.push_str(vstr(&e["delta"], "partial_json").unwrap_or("")); }
                    }
                    Some("content_block_stop") => {
                        if let Some(t) = self.live_tool.as_mut().filter(|t| t.written.is_none()) {
                            let now = now_ms();
                            t.written = Some(now);
                            if let Some(c) = self.file_calls.iter_mut().find(|c| c.id == t.id) { c.view = t.view().map(Arc::new); }
                            if !replay && !t.id.is_empty() {
                                if self.tool_times.len() >= 300 { self.tool_times.drain(..100); }
                                self.tool_times.push((t.id.clone(), now, 0.0));
                            }
                        }
                    }
                    _ => {}
                }
            }
            "assistant" => { self.busy = true; self.draft.clear(); }
            // A tool result: the prompt for that tool was answered. Our answers aren't in the log, so in a replay a result also
            // clears the prompts Claude sent without a tool id.
            "user" if m["parent_tool_use_id"].is_null() => {
                for b in m["message"]["content"].as_array().into_iter().flatten().filter(|b| vstr(b, "type") == Some("tool_result")) {
                    if let Some(c) = self.file_calls.iter_mut().find(|c| vstr(b, "tool_use_id") == Some(c.id.as_str())) { c.state = if b["is_error"].as_bool() == Some(true) { CallState::Failed } else { CallState::Done }; }
                }
                let done: Vec<&str> = m["message"]["content"].as_array().into_iter().flatten().filter(|b| vstr(b, "type") == Some("tool_result")).filter_map(|b| vstr(b, "tool_use_id")).collect();
                if !done.is_empty() {
                    self.msg_calls.retain(|id| !done.contains(&id.as_str()));
                    if self.live_tool.as_ref().is_some_and(|t| done.contains(&t.id.as_str())) { self.live_tool = None; }
                    if !replay { let now = now_ms(); for t in self.tool_times.iter_mut().filter(|t| t.2 == 0.0 && done.contains(&t.0.as_str())) { t.2 = now; } }
                    let ids = &self.tool_ids;
                    self.pending.retain(|p| match ids.get(&p.request_id) { Some(t) => !done.contains(&t.as_str()), None => !replay });
                    self.tool_ids.retain(|_, t| !done.contains(&t.as_str()));
                }
            }
            "control_request" => {
                let r = &m["request"];
                let rid = vstr(m, "request_id").unwrap_or("");
                if vstr(r, "subtype") == Some("can_use_tool") && !self.answered.contains(rid) {
                    if replay { self.unnoted.insert(rid.into()); }
                    let tool = vstr(r, "tool_name").unwrap_or("?").to_string();
                    if let Some(t) = vstr(r, "tool_use_id") { self.tool_ids.insert(rid.into(), t.into()); }
                    self.pending.push(Pending {
                        request_id: rid.into(),
                        summary: describe_tool(&tool, &r["input"]),
                        tool, input: r["input"].clone(),
                        description: vstr(r, "description").map(Into::into),
                        suggestions: r.get("permission_suggestions").filter(|v| !v.is_null()).cloned(),
                    });
                    // The app's own list of chats at work, which it tells every chat to read.
                    if !replay && crate::backend::reads_list(vstr(r, "tool_name").unwrap_or(""), &r["input"]) { let _ = self.answer(rid, true, false, None); }
                }
            }
            "control_response" => {
                let r = &m["response"];
                let rid = vstr(r, "request_id").unwrap_or("");
                if let Some(i) = self.model_reqs.iter().position(|x| x == rid) {
                    self.model_reqs.remove(i);
                    if vstr(r, "subtype") == Some("success") { if let Some(md) = vstr(&r["response"], "model") { self.model = Some(md.into()); if self.busy { self.window_next = Some(md.into()); } else { self.window_model(md); } } }
                    else { self.error = Some(format!("Couldn't switch model: {}", vstr(r, "error").unwrap_or("unknown error"))); }
                }
            }
            "command_lifecycle" => { self.untaken.remove(vstr(m, "command_uuid").unwrap_or("")); }
            "control_cancel_request" => { let id = vstr(m, "request_id").unwrap_or(""); self.pending.retain(|p| p.request_id != id); self.tool_ids.remove(id); self.unnoted.remove(id); }
            "result" => {
                self.busy = false;
                self.turn_tokens.open = false;
                self.window_reported(&m["modelUsage"]);
                if let Some(n) = self.window_next.take() { self.window_model(&n); }
                self.draft.clear();
                self.live_tool = None;
                self.end_calls();
                // The turn is over, so nothing it asked can still be waiting.
                self.pending.clear();
                self.tool_ids.clear();
                // The final message answered what was sent into the turn: a side call still waiting or running is dropped.
                self.drop_asides();
                self.died = m["is_error"].as_bool() == Some(true);
                if self.died { if let Some(r) = vstr(m, "result") { self.error = Some(clip(r, 400)); } }
                if !replay { self.turn_over(); }
            }
            _ => {}
        }
        self.hold_calls();
        new_id
    }
}

/// `claude` arguments of a chat. `note`: the board's system-prompt file (how the project task board works, so "do step 3" means something in any
/// chat; a file because claude.cmd would mangle newlines; only when the project has a BOARD.md; every chat is also told to end its turns with a
/// state line, `transcript::STATE_NOTE`). `mcp_cfg`: the `terminal` server's config of a chat that runs its commands in a visible terminal;
/// then Claude's own `Bash` and `PowerShell` are off. Variadic flags (`--disallowedTools`, `--mcp-config`) are followed by another flag or
/// nothing, and carry no commas: a `claude.cmd` shim would split them. `settings`: the `--settings` file with the MCP servers it must not start.
pub fn claude_args(o: &StartOpts, note: Option<&Path>, mcp_cfg: Option<&Path>, settings: Option<&Path>) -> Vec<String> {
    let mut args: Vec<String> = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
        "--include-partial-messages", "--permission-prompt-tool", "stdio", "--permission-mode", o.permission_mode.as_str()].map(String::from).into();
    if o.resume { args.extend(["--resume".into(), o.session_id.clone()]); } else { args.extend(["--session-id".into(), o.session_id.clone()]); }
    if let Some(n) = &o.name { args.extend(["-n".into(), n.clone()]); }
    if let Some(m) = &o.model { args.extend(["--model".into(), m.clone()]); }
    if let Some(e) = &o.effort { args.extend(["--effort".into(), e.clone()]); }
    for d in &o.add_dirs { args.push(format!("--add-dir={d}")); }
    if let Some(a) = &o.agent { args.extend(["--agent".into(), a.clone()]); }
    if let Some(f) = note { args.extend(["--append-system-prompt-file".into(), f.to_string_lossy().into_owned()]); }
    if let Some(s) = settings { args.extend(["--settings".into(), s.to_string_lossy().into_owned()]); }
    if let Some(c) = mcp_cfg { args.extend(["--disallowedTools".into(), "Bash".into(), "PowerShell".into(), format!("--mcp-config={}", c.to_string_lossy())]); }
    args
}

/// The MCP config of the `terminal` server: this exe as `--term-mcp` for chat `chat_id` (its folder and title decide the terminal).
pub fn terminal_config(exe: &Path, chat_id: &str, cwd: &str, title: &str) -> Value {
    json!({ "mcpServers": { "terminal": { "type": "stdio", "command": exe.to_string_lossy(), "args": ["--term-mcp", "--chat", chat_id, "--cwd", cwd, "--title", title] } } })
}

/// Write that config to `<data>/mcp/<chat id>.json` (a file, not a string: quotes in a command line get mangled) and return its path.
fn write_terminal_config(exe: &Path, chat_id: &str, cwd: &str, title: &str) -> std::io::Result<PathBuf> {
    let dir = data_dir().join("mcp");
    std::fs::create_dir_all(&dir)?;
    let p = dir.join(format!("{chat_id}.json"));
    write_atomic(&p, &serde_json::to_vec_pretty(&terminal_config(exe, chat_id, cwd, title)).unwrap_or_default())?;
    Ok(p)
}

impl Chats {
    pub fn get(&self, id: &str) -> Option<ChatRef> { self.map.lock().unwrap().get(id).cloned() }

    pub fn start(&self, o: StartOpts, on_change: Arc<dyn Fn() + Send + Sync>) -> Result<ChatRef, String> {
        // Chat that runs its commands in a visible terminal: the MCP config names this build's host copy of the exe (it survives rebuilds
        // while this chat's host runs from it, see `chathost::host_exe_copy`).
        let mcp_cfg = if o.terminal {
            let exe = std::env::current_exe().map_err(|e| format!("Couldn't start Claude: {e}"))?;
            let exe = chathost::host_exe_copy(&chathost::hosts_dir().join("bin"), &exe).unwrap_or(exe);
            Some(write_terminal_config(&exe, &o.session_id, &o.cwd, o.name.as_deref().unwrap_or("")).map_err(|e| format!("Couldn't set up the terminal: {e}"))?)
        } else { None };
        // A file we can't write only costs memory (every server starts as before), so it doesn't stop the chat.
        let settings = crate::mcp::write_settings(&o.session_id, &o.deny_mcp).unwrap_or_else(|e| { eprintln!("mcp settings for {}: {e}", o.session_id); None });
        let args = claude_args(&o, crate::board::note_file(crate::board::is_there(std::path::Path::new(&o.cwd))).as_deref(), mcp_cfg.as_deref(), settings.as_deref());
        // The host runs `claude` (this exe with `--chat-host`); a fresh host id per start, so a restart never meets the old host's files.
        let dir = chathost::hosts_dir();
        let host_id = new_uuid();
        let exe = std::env::current_exe().map_err(|e| format!("Couldn't start Claude: {e}"))?;
        // A credit chat's tally baseline is written before its host starts: a new session has cost nothing yet, a resumed one carries earlier cost.
        if o.credit { write_tallied(&dir, &host_id, if o.resume { None } else { Some(0.0) }); }
        #[cfg(not(test))]
        let host_pid = chathost::spawn_detached(&exe, &host_id, &o.cwd, &args, o.credit).map_err(|e| format!("Couldn't start Claude: {e}"))?;
        #[cfg(test)]
        let host_pid = { let _ = (exe, args); tests::start_fake(&dir, &host_id, &o.session_id) };
        chathost::wait_ready(&dir, &host_id, host_pid, Duration::from_secs(20))?;
        // Which chat this host runs, for a dashboard that restarts while it lives.
        let hc = HostChat { session_id: o.session_id.clone(), cwd: o.cwd.clone(), started_at: now_ms(), permission_mode: Some(o.permission_mode.clone()), model: o.model.clone(), credit: o.credit };
        write_host_chat(&dir, &host_id, &hc);
        let (tx, rx) = channel::<Out>();
        let mut chat = Chat::new(o.session_id, o.cwd, o.name, o.permission_mode, o.model, o.add_dirs, hc.started_at, Some(tx), host_id, host_pid);
        chat.credit = o.credit;
        chat.pics = o.pics;
        if let Some(was) = self.get(&chat.session_id) { chat.carry_on(&was.lock().unwrap()); }
        Ok(self.attach(chat, rx, dir, hc, 0, o.on_remap, o.on_unsent, on_change).0)
    }

    /// A host found by `scan_hosts` after a dashboard restart: rebuild its chat (name, mode, model and folders from `o`,
    /// i.e. chat-meta) and attach from offset 0. The log is replayed to rebuild busy / pending prompts / model; this waits
    /// (up to 5 s) until the replay is through, so the first snapshot already shows the chat as it is.
    pub fn reattach(&self, dir: &Path, h: &FoundHost, hc: HostChat, o: StartOpts, on_change: Arc<dyn Fn() + Send + Sync>) -> ChatRef {
        let replay_to = std::fs::metadata(chathost::log_path(dir, &h.host_id)).map(|m| m.len()).unwrap_or(0);
        let (answered, allowed) = read_answered(&std::fs::read_to_string(answered_path(dir, &h.host_id)).unwrap_or_default());
        let (tx, rx) = channel::<Out>();
        let started = if hc.started_at > 0.0 { hc.started_at } else { now_ms() };
        let mut chat = Chat::new(o.session_id, o.cwd, o.name, o.permission_mode, o.model, o.add_dirs, started, Some(tx), h.host_id.clone(), h.info.pid);
        (chat.answered, chat.allowed, chat.replayed) = (answered, allowed, replay_to == 0);
        chat.pics = o.pics;
        chat.credit = hc.credit;
        // Messages the earlier dashboard still had to send: the queue goes on (`release_after_replay`), the ones it may have sent are handed back.
        match read_queue(dir, &h.host_id) { Ok(u) => { chat.queue = u.queue.into(); chat.leftover = u.sending; } Err(_) => chat.queue_unread = true }
        if replay_to == 0 {
            // Nothing to replay, so nothing in `attach` would do this.
            chat.cap_hit = chat.credit && crate::anthropic::cap_reached();
            chat.release_after_replay();
            if chat.leftover().is_some_and(|u| o.on_unsent.as_ref().is_some_and(|f| f(&u))) { chat.leftover_taken(); }
        }
        let (c, caught_up) = self.attach(chat, rx, dir.to_path_buf(), hc, replay_to, o.on_remap, o.on_unsent, on_change);
        let t = Instant::now();
        while !caught_up.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(20)); }
        c
    }

    /// Put `chat` in the map and run its outbox and connection threads. Lines before byte `replay_to` of the log are a replay.
    /// Returns the chat and a flag set once the replay is through (or the chat ended).
    #[allow(clippy::too_many_arguments)]
    fn attach(&self, chat: Chat, out_rx: std::sync::mpsc::Receiver<Out>, dir: PathBuf, mut hc: HostChat, replay_to: u64, on_remap: Option<OnRemap>,
        on_unsent: Option<OnUnsent>, on_change: Arc<dyn Fn() + Send + Sync>) -> (ChatRef, Arc<AtomicBool>) {
        let (sid, host_id, host_pid, credit, unread) = (chat.session_id.clone(), chat.host_id.clone(), chat.host_pid, chat.credit, chat.queue_unread);
        let chat = Arc::new(Mutex::new(chat));
        self.map.lock().unwrap().insert(sid, chat.clone());
        let caught_up = Arc::new(AtomicBool::new(replay_to == 0));
        let (tx, rx) = channel::<ClientMsg>();
        let outbox = { let (dir, host_id) = (dir.clone(), host_id.clone()); std::thread::spawn(move || run_outbox(out_rx, tx, &dir, &host_id, unread)) };
        let hand_back = move |u: &Unsent| on_unsent.as_ref().is_some_and(|f| f(u));

        // The connection: attach from offset 0, one JSON message per stdout line, reattach on a drop while the host lives.
        { let chat = chat.clone(); let map = self.map.clone(); let caught = caught_up.clone();
          std::thread::spawn(move || {
            let stopping = || chat.lock().unwrap().stopping;
            // The host's log offset of each line tells the replay (before `replay_to`) from live lines.
            let mut on_line = |off: u64, line: &str| {
                let replay = off < replay_to;
                let seen = off + line.len() as u64 + 1; // end of this line (exact unless the line wasn't valid UTF-8)
                if let Ok(m) = serde_json::from_str::<Value>(line) {
                    // A credit chat's finished turn goes into the monthly tally first (file IO, so not under the chat lock); the cap it may have reached
                    // is in place before `on_message` decides whether a queued message may start.
                    if credit && vstr(&m, "type") == Some("result") { let hit = tally_result(&dir, &host_id, &m); chat.lock().unwrap().cap_hit = hit; }
                    // The plan limits go to their shared file, also before the lock.
                    if !replay && vstr(&m, "type") == Some("rate_limit_event") { let w = &m["rate_limit_info"]["unifiedWindows"]; if !w.is_null() { save_stream_limits(w); } }
                    let new_id = chat.lock().unwrap().on_message(&m, replay);
                    if let Some(nid) = new_id {
                        // Never hold a chat lock while taking the map lock (stop_all locks map -> chat).
                        let old = { let mut c = chat.lock().unwrap(); let old = std::mem::replace(&mut c.session_id, nid.clone()); if !c.unsent().is_empty() { c.save_queue(); } old };
                        // Only our own entry goes: a newer chat may already be stored under the old id.
                        { let mut mp = map.lock().unwrap(); if mp.get(&old).is_some_and(|c| Arc::ptr_eq(c, &chat)) { mp.remove(&old); } mp.insert(nid.clone(), chat.clone()); }
                        hc.session_id = nid.clone();
                        write_host_chat(&dir, &host_id, &hc);
                        if let Some(f) = &on_remap { f(&old, &nid); }
                    }
                } else if !line.trim().is_empty() { chat.lock().unwrap().signs.unread = true; }
                // Replayed lines are shown once, when the replay is through; live lines right away.
                let through = !caught.load(Ordering::SeqCst) && (!replay || seen >= replay_to);
                if through {
                    let hit = credit && crate::anthropic::cap_reached(); // a file read, so before the lock
                    let mut c = chat.lock().unwrap(); c.cap_hit = hit; c.replayed = true; c.release_after_replay();
                }
                if !replay || through { caught.store(true, Ordering::SeqCst); on_change(); }
                if through { let left = chat.lock().unwrap().leftover(); if left.is_some_and(|u| hand_back(&u)) { chat.lock().unwrap().leftover_taken(); } }
            };
            // stderr: keep the last few KB for error messages.
            let mut on_err = |text: &str| {
                let mut c = chat.lock().unwrap();
                c.stderr.push_str(text);
                if c.stderr.len() > 4000 { let cut = c.stderr.len() - 4000; let cut = (cut..c.stderr.len()).find(|i| c.stderr.is_char_boundary(*i)).unwrap_or(0); c.stderr.drain(..cut); }
            };
            let mut on_sent = |m: &ClientMsg| {
                record_answered(&dir, &host_id, m);
                if let ClientMsg::Stdin { seq, .. } = m { chat.lock().unwrap().delivered(*seq); }
            };
            let end = chathost::run_client(&dir, &host_id, host_pid, &rx, &stopping, &mut on_line, &mut on_err, &mut on_sent);
            // Ended. Read the host's stderr file (it has what came before we attached) before taking the lock.
            let err_file = std::fs::read_to_string(chathost::err_path(&dir, &host_id)).unwrap_or_default();
            let failed = match end { chathost::ClientEnd::Exit(code) => code.is_some_and(|x| x != 0), chathost::ClientEnd::HostGone => true };
            let (left, moved) = { let mut c = chat.lock().unwrap(); (c.ended(failed, &err_file), c.queue_moved) };
            caught.store(true, Ordering::SeqCst);
            on_change();
            // What was not sent goes back to the user. The outbox first: it may still be saving, and would write the file again.
            let unread = outbox.join().unwrap_or(false);
            if (left.is_empty() || hand_back(&left)) && !moved && !unread { remove_queue(&dir, &host_id); }
            // The chat is over: its host files are no longer needed (best effort; the host removes `<id>.json` itself).
            for p in [chathost::log_path(&dir, &host_id), chathost::err_path(&dir, &host_id), chathost::exit_path(&dir, &host_id), chat_path(&dir, &host_id), answered_path(&dir, &host_id)] { let _ = std::fs::remove_file(p); }
          }); }
        (chat, caught_up)
    }

    pub fn all(&self) -> Vec<ChatRef> { self.map.lock().unwrap().values().cloned().collect() }
    /// A chat of this dashboard runs (or ran) in host `host_id`, so it looks after that host's files.
    pub fn runs_host(&self, host_id: &str) -> bool { self.all().iter().any(|c| c.lock().unwrap().host_id == host_id) }

    /// Wait (blocking, up to `limit` for all chats together) until every live chat's outbox has saved what its queue was at this call.
    /// Messages on their way to a host then get up to half of `limit` to arrive, so the next start doesn't hand back one that did; one that
    /// doesn't arrive stays saved. No lock is held while waiting. false = a save was still under way after `limit`.
    pub fn flush(&self, limit: Duration) -> bool {
        let (end, arrive_by) = (Instant::now() + limit, Instant::now() + limit / 2);
        if !self.flush_saves(end) { return false; }
        let on_the_way = || self.all().iter().any(|c| { let c = c.lock().unwrap(); c.out.is_some() && !c.sending.is_empty() });
        if !on_the_way() { return true; }
        while on_the_way() && Instant::now() < arrive_by { std::thread::sleep(Duration::from_millis(10)); }
        self.flush_saves(end) // what arrived leaves the file
    }
    fn flush_saves(&self, end: Instant) -> bool {
        let (tx, rx) = channel::<()>();
        let asked = self.all().iter().filter(|c| c.lock().unwrap().out.as_ref().is_some_and(|o| o.send(Out::Flush(tx.clone())).is_ok())).count();
        drop(tx); // an outbox that is gone then ends the wait instead of using up the limit
        (0..asked).all(|_| rx.recv_timeout(end.saturating_duration_since(Instant::now())).is_ok())
    }

    /// Stop every chat now (quitting). Besides the queued kill, each live host gets `{kill}` on a direct connection,
    /// because the process may exit before a connection thread sends it; a host that can't be reached is ended by pid.
    /// Hosts of no chat we know (left by an earlier run, an older protocol, or silent) are stopped the same way: the tray item
    /// promises every chat stops. A pid is only ever ended while it is still that host (`chathost::stop_host`).
    pub fn stop_all(&self) {
        let mut hosts = vec![];
        for c in self.all() { let mut g = c.lock().unwrap(); g.kill(); if g.alive { hosts.push((g.host_id.clone(), g.host_pid, true)); } }
        let dir = chathost::hosts_dir();
        // Unknown hosts may not take our `{kill}` (older protocol) or not read it (silent): ended by pid (its job takes `claude` along).
        for (id, info) in running_hosts(&dir) { if !hosts.iter().any(|(h, _, _)| *h == id) { hosts.push((id, info.pid, false)); } }
        let ts: Vec<_> = hosts.into_iter().map(|(id, pid, direct)| { let dir = dir.clone(); std::thread::spawn(move || chathost::stop_host(&dir, &id, pid, direct)) }).collect();
        for t in ts { let _ = t.join(); }
    }

    /// Wait (blocking, up to `limit`) until `chat` has ended, i.e. its `claude` has exited or its host is gone. Off the UI thread only.
    /// false = still running after `limit`.
    pub fn wait_ended(chat: &ChatRef, limit: Duration) -> bool {
        let t = Instant::now();
        loop {
            if !chat.lock().unwrap().alive { return true; }
            if t.elapsed() >= limit { return false; }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("catz-chat-test-{tag}-{}", new_uuid())); std::fs::create_dir_all(&d).unwrap(); d }
    fn info(pid: u32, protocol: u32) -> HostInfo { HostInfo { port: 1, token: "t".into(), pid, version: "0".into(), protocol, started: 0 } }
    fn put(dir: &Path, name: &str, body: &str) { std::fs::write(dir.join(name), body).unwrap(); }
    fn age(dir: &Path, name: &str, secs: u64) {
        let f = std::fs::OpenOptions::new().write(true).open(dir.join(name)).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(secs)).unwrap();
    }

    #[test]
    fn fates() {
        assert_eq!(host_fate(false, false, true), HostFate::Drop);
        assert_eq!(host_fate(false, true, true), HostFate::Drop);
        assert_eq!(host_fate(true, true, true), HostFate::Attach);
        assert_eq!(host_fate(true, false, true), HostFate::Leave); // alive but silent: never deleted or killed
        assert_eq!(host_fate(true, true, false), HostFate::Leave); // older protocol: let it finish
    }

    #[test]
    fn scan_drops_dead_hosts_and_finds_live_ones() {
        let dir = temp_dir("scan");
        let p = chathost::PROTOCOL;
        // live: pid 100, answers. Its chat file says which session it runs.
        put(&dir, "live.json", &serde_json::to_string(&info(100, p)).unwrap());
        write_host_chat(&dir, "live", &HostChat { session_id: "s-live".into(), cwd: "C:\\p".into(), started_at: 5.0, permission_mode: Some("auto".into()), model: None, credit: false });
        put(&dir, "live.out", "");
        // dead: pid 200 is gone -> every file of it goes.
        put(&dir, "dead.json", &serde_json::to_string(&info(200, p)).unwrap());
        for ext in ["out", "err", "chat.json", "answered"] { put(&dir, &format!("dead.{ext}"), "x"); }
        // silent: pid 300 alive but no pong -> left alone.
        put(&dir, "silent.json", &serde_json::to_string(&info(300, p)).unwrap());
        put(&dir, "silent.out", "x");
        // old protocol: alive, answers, left alone.
        put(&dir, "old.json", &serde_json::to_string(&info(400, p + 1)).unwrap());
        // no chat file: the session comes from the init line of its log.
        put(&dir, "noside.json", &serde_json::to_string(&info(500, p)).unwrap());
        put(&dir, "noside.out", "{\"type\":\"stream_event\"}\n{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-init\",\"cwd\":\"C:\\\\q\",\"model\":\"claude-x\"}\n");
        // garbage json: left alone.
        put(&dir, "junk.json", "not json");
        // orphans (no <id>.json): old ones go, fresh ones stay; temp files are not hosts.
        put(&dir, "gone.out", "x"); age(&dir, "gone.out", 3600);
        put(&dir, "gone.chat.json", "{}"); age(&dir, "gone.chat.json", 3600);
        put(&dir, "fresh.out", "x");
        put(&dir, "live.json.123.tmp", "x");

        let alive = |i: &HostInfo| i.pid != 200;
        let ping = |i: &HostInfo| i.pid != 300;
        let mut found = scan_hosts_with(&dir, &alive, &ping);
        found.sort_by(|a, b| a.host_id.cmp(&b.host_id));
        let ids: Vec<&str> = found.iter().map(|f| f.host_id.as_str()).collect();
        assert_eq!(ids, ["live", "noside"]);
        assert_eq!(found[0].chat.as_ref().map(|c| (c.session_id.as_str(), c.started_at)), Some(("s-live", 5.0)));
        assert_eq!(found[1].chat.as_ref().map(|c| (c.session_id.as_str(), c.cwd.as_str(), c.model.as_deref())), Some(("s-init", "C:\\q", Some("claude-x"))));
        let exists = |n: &str| dir.join(n).exists();
        for ext in ["json", "out", "err", "chat.json", "answered"] { assert!(!exists(&format!("dead.{ext}")), "dead.{ext} should be gone"); }
        for n in ["live.json", "live.chat.json", "live.out", "silent.json", "silent.out", "old.json", "junk.json", "fresh.out", "live.json.123.tmp"] { assert!(exists(n), "{n} should stay"); }
        assert!(!exists("gone.out") && !exists("gone.chat.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    pub(super) fn blank() -> Chat { Chat::new("s1".into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, None, "h".into(), 0) }
    fn ask(rid: &str, tool_id: Option<&str>) -> Value {
        let mut r = json!({ "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" } });
        if let Some(t) = tool_id { r["tool_use_id"] = json!(t); }
        json!({ "type": "control_request", "request_id": rid, "request": r })
    }
    fn result_for(tool_id: &str) -> Value { json!({ "type": "user", "parent_tool_use_id": null, "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": tool_id }] } }) }

    #[test]
    fn replay_rebuilds_state_without_old_prompts() {
        let mut c = blank();
        c.answered.insert("r-answered".into());
        let lines = [
            json!({ "type": "system", "subtype": "init", "session_id": "s1", "model": "claude-opus" }),
            json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": { "model": "claude-opus" } } }),
            ask("r1", Some("tu1")), result_for("tu1"),            // answered, then its tool ran
            ask("r2", None), result_for("tu2"),                   // no tool id: a later result clears it in a replay
            ask("r-answered", Some("tu3")),                       // answered before the restart, tool still running
            json!({ "type": "result", "is_error": false }),       // turn over
            json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": {} } }),
            ask("r4", Some("tu4")),                               // still waiting for you
        ];
        for l in &lines { assert_eq!(c.on_message(l, true), None); }
        assert!(c.busy);
        assert_eq!(c.model.as_deref(), Some("claude-opus"));
        assert_eq!(c.pending.iter().map(|p| p.request_id.as_str()).collect::<Vec<_>>(), ["r4"]);
        // An init with another session id asks for a remap.
        assert_eq!(c.on_message(&json!({ "type": "system", "subtype": "init", "session_id": "s2" }), true).as_deref(), Some("s2"));
    }

    /// A host left running by an earlier dashboard (fake claude: prints an init, a turn start and a prompt, then echoes stdin):
    /// the scan pings it for real, reattach replays the log into the same state, and the chat is live again.
    #[test]
    fn reattach_to_a_running_host() {
        let dir = temp_dir("reattach");
        let mut cmd = std::process::Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", concat!(
            "[Console]::Out.WriteLine('{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-e2e\",\"cwd\":\"C:\\\\p\",\"model\":\"claude-x\"}');",
            "[Console]::Out.WriteLine('{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":{\"type\":\"message_start\",\"message\":{}}}');",
            "[Console]::Out.WriteLine('{\"type\":\"control_request\",\"request_id\":\"r1\",\"request\":{\"subtype\":\"can_use_tool\",\"tool_name\":\"Bash\",\"tool_use_id\":\"tu1\",\"input\":{\"command\":\"ls\"}}}');",
            "while (($l = [Console]::In.ReadLine()) -ne $null) { [Console]::Out.WriteLine($l) }")]);
        let d2 = dir.clone();
        let host = std::thread::spawn(move || chathost::run_host(chathost::HostOpts { dir: d2, id: "h1".into(), cmd, grace: Duration::from_millis(200) }));
        wait_for("the host and its last line", || std::fs::read_to_string(chathost::log_path(&dir, "h1")).is_ok_and(|l| l.contains("can_use_tool") && l.ends_with('\n')) && chathost::read_info(&dir, "h1").is_some());

        let found = scan_hosts(&dir, &pid_alive, &ping_host);
        assert_eq!(found.len(), 1);
        let hc = found[0].chat.clone().expect("session from the log's init line");
        assert_eq!(hc.session_id, "s-e2e");
        let chats = Chats::default();
        let changes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ch = changes.clone();
        let opts = StartOpts { session_id: hc.session_id.clone(), resume: true, cwd: hc.cwd.clone(), name: Some("kept name".into()), permission_mode: "auto".into(), model: None, effort: None, add_dirs: vec![], agent: None, terminal: false, credit: false, deny_mcp: vec![], pics: Default::default(), on_remap: None, on_unsent: None };
        let c = chats.reattach(&dir, &found[0], hc, opts, Arc::new(move || { ch.fetch_add(1, Ordering::SeqCst); }));
        wait_for("the replay", || changes.load(Ordering::SeqCst) > 0);
        { let g = c.lock().unwrap();
          assert!(g.alive && g.busy, "replayed turn start");
          assert_eq!(g.pending.iter().map(|p| p.request_id.as_str()).collect::<Vec<_>>(), ["r1"]);
          assert_eq!((g.model.as_deref(), g.name.as_deref()), (Some("claude-x"), Some("kept name"))); }
        assert!(chats.get("s-e2e").is_some());
        assert_eq!(changes.load(Ordering::SeqCst), 1, "the replay is shown once");
        // Live again: what we send reaches claude (echoed back as its own output).
        assert!(c.lock().unwrap().write(&json!({ "type": "result", "is_error": false })));
        wait_for("the live line", || !c.lock().unwrap().busy);
        assert!(c.lock().unwrap().pending.is_empty());
        // Reading the app's own list of chats at work is answered by itself; any other file still asks.
        let read = |rid: &str, p: &str| json!({ "type": "control_request", "request_id": rid, "request": { "subtype": "can_use_tool", "tool_name": "Read", "input": { "file_path": p } } });
        assert!(c.lock().unwrap().write(&read("r-list", &data_dir().join("working-now.md").to_string_lossy())));
        assert!(c.lock().unwrap().write(&read("r-other", "C:\\else\\a.txt")));
        wait_for("the other question", || c.lock().unwrap().pending.iter().any(|p| p.request_id == "r-other"));
        wait_for("the answer", || std::fs::read_to_string(answered_path(&dir, "h1")).is_ok_and(|t| t.contains("r-list")));
        assert_eq!(c.lock().unwrap().pending.iter().map(|p| p.request_id.clone()).collect::<Vec<_>>(), ["r-other"]);
        c.lock().unwrap().kill();
        wait_for("the kill", || !c.lock().unwrap().alive);
        assert_eq!(host.join().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- when a chat is idle (`stay_open`) ----

    /// A line at minute `min` of a made-up day (each kind has its own field for the time).
    fn at(min: u32, mut l: Value) -> Value {
        let k = if matches!(l["type"].as_str(), Some("assistant" | "user")) { "timestamp" } else { "written_at" };
        l[k] = json!(iso(min));
        l
    }
    fn iso(min: u32) -> String { format!("2026-01-05T{:02}:{:02}:00.000Z", 10 + min / 60, min % 60) }
    fn ms(min: u32) -> f64 { parse_iso(&iso(min)).unwrap() }
    fn begin(min: u32) -> Value { at(min, json!({ "type": "system", "subtype": "init", "session_id": "s1", "permissionMode": "auto" })) }
    fn end(min: u32, state: &str) -> Value { at(min, json!({ "type": "result", "is_error": false, "result": format!("Built it.\n\n<state>{state}</state>") })) }
    fn call(min: u32, id: &str, tool: &str) -> Value { at(min, json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_use", "id": id, "name": tool, "input": {} }] } })) }
    fn came(min: u32, id: &str, r: Value) -> Value { let mut l = result_for(id); l["tool_use_result"] = r; at(min, l) }
    fn sys(min: u32, sub: &str, mut l: Value) -> Value { l["type"] = json!("system"); l["subtype"] = json!(sub); at(min, l) }
    fn list(min: u32, ids: &[&str]) -> Value { sys(min, "background_tasks_changed", json!({ "tasks": ids.iter().map(|i| json!({ "task_id": i, "task_type": "local_bash" })).collect::<Vec<_>>() })) }
    fn started(min: u32, id: &str) -> Value { sys(min, "task_started", json!({ "task_id": id, "tool_use_id": "tu1", "task_type": "local_bash" })) }
    fn over(min: u32, id: &str) -> Value { sys(min, "task_notification", json!({ "task_id": id, "status": "completed" })) }
    /// A turn with a command in the foreground and one in the background, all over at minute 9.
    fn a_done_turn() -> Vec<Value> {
        vec![begin(0), call(2, "tu1", "Bash"), started(2, "t1"), over(3, "t1"), result_for("tu1"), call(4, "tu2", "Bash"), started(4, "t2"), list(4, &["t2"]), result_for("tu2"), over(8, "t2"), list(8, &[]), end(9, "done")]
    }
    /// The same with `more` before the last line.
    fn done_with(more: Vec<Value>) -> Vec<Value> { let mut v = a_done_turn(); let last = v.pop().unwrap(); v.extend(more); v.push(last); v }
    fn proc(pid: u32, parent: u32, sec: i32, name: &str, cmd: &str) -> chathost::Proc { chathost::Proc { pid, parent, started: ((ms(0) + sec as f64 * 1e3 + 11_644_473_600_000.0) * 1e4) as u64, name: name.into(), cmd: cmd.into() } }
    /// What a quiet chat has: Claude, two MCP servers (one through a shell) and the search server, which starts late.
    fn its_own() -> Procs {
        Procs { at: ms(70), claude_pid: 10, list: vec![proc(10, 1, -9, "claude.exe", "claude.exe -p"), proc(11, 10, -9, "conhost.exe", ""), proc(12, 10, -8, "node.exe", "node mcp.js"),
            proc(13, 10, -8, "cmd.exe", "cmd /c mcp.bat"), proc(14, 13, 2, "server.exe", "server"), proc(15, 10, 400, "claude.exe", "rg --ant-search-server")] }
    }
    fn nothing_around() -> Around { Around { doubt: Some(false), jobs: Some(0), step_waits: Some(false), unsent: Some(false), on_screen: Some(false) } }
    fn why(lines: &[Value], replay: bool) -> Option<StayOpen> {
        let mut c = blank();
        for l in lines { c.on_message(l, replay); }
        stay_open(&c.idle_in(nothing_around(), Some(its_own())))
    }

    #[test]
    fn a_chat_with_nothing_left_is_idle() {
        assert_eq!(why(&a_done_turn(), false), None);
        // No list of background tasks ever came, and no tool was called.
        assert_eq!(why(&[begin(0), end(9, "done")], false), None);
        let mut c = blank();
        for l in a_done_turn() { c.on_message(&l, false); }
        assert_eq!(c.signs.quiet_since, Some(ms(9)));
    }

    /// Each reason that isn't in the stream: one thing changed on an idle chat.
    #[test]
    fn each_thing_around_a_chat_keeps_it_open() {
        use StayOpen::*;
        let mut c = blank();
        for l in a_done_turn() { c.on_message(&l, false); }
        let idle = c.idle_in(nothing_around(), Some(its_own()));
        assert_eq!(stay_open(&idle), None);
        type Change = fn(&mut IdleIn);
        let cases: [(Change, StayOpen); 18] = [
            (|i| i.alive = false, Ended),
            (|i| i.replayed = false, Unknown("its log")),
            (|i| i.signs.unread = true, Unknown("a line of its stream")),
            (|i| i.turn = true, Turn),
            (|i| i.asks = true, Asks),
            (|i| i.queued = true, Queued),
            (|i| i.allowed = true, Allowed),
            (|i| i.around.doubt = Some(true), Doubt),
            (|i| i.around.doubt = None, Unknown("how its turn ended")),
            (|i| i.around.jobs = Some(1), Task),
            (|i| i.around.jobs = None, Unknown("its jobs")),
            (|i| i.around.step_waits = Some(true), Step),
            (|i| i.around.step_waits = None, Unknown("its step")),
            (|i| i.around.unsent = Some(true), Unsent),
            (|i| i.around.unsent = None, Unknown("its message box")),
            (|i| i.around.on_screen = Some(true), OnScreen),
            (|i| i.around.on_screen = None, Unknown("what is on screen")),
            (|i| i.procs.as_mut().unwrap().at = ms(8), Unknown("its programs")), // asked before the turn ended
        ];
        for (n, (change, want)) in cases.into_iter().enumerate() { let mut i = idle.clone(); change(&mut i); assert_eq!(stay_open(&i), Some(want), "case {n}"); }
        // What the chat itself holds: a turn, a prompt, a queued message (also at the credit cap), one on its way, a stop asked for.
        let changes: [(fn(&mut Chat), StayOpen); 6] = [
            (|c| c.busy = true, Turn), (|c| { c.on_message(&ask("r1", None), false); }, Asks),
            (|c| { c.queue.push_back(json!("next")); c.credit = true; c.cap_hit = true; }, Queued), (|c| c.sending.push_back((1, json!("x"))), Queued),
            (|c| { c.untaken.insert("u1".into()); }, Queued), (|c| c.stopping = true, Ended)];
        for (n, (change, want)) in changes.into_iter().enumerate() {
            let mut c = blank();
            for l in a_done_turn() { c.on_message(&l, false); }
            change(&mut c);
            assert_eq!(stay_open(&c.idle_in(nothing_around(), Some(its_own()))), Some(want), "chat {n}");
        }
    }

    /// Ended an hour after its last turn, not before, and only without a message on its way; then a message needs a new process.
    #[test]
    fn an_idle_chat_rests_after_an_hour() {
        let chat = || { let mut c = blank(); for l in a_done_turn() { c.on_message(&l, false); } c };
        let mut c = chat();
        assert_eq!(c.rest(ms(68), nothing_around(), Some(its_own())), Some(StayOpen::Early));
        assert!(!c.rested && !c.stopping && c.want());
        assert_eq!(c.rest(ms(69), nothing_around(), Some(its_own())), Some(StayOpen::Queued), "a message is about to be sent");
        let mut c = chat();
        assert_eq!(c.rest(ms(69), Around { unsent: Some(true), ..nothing_around() }, Some(its_own())), Some(StayOpen::Unsent));
        assert_eq!(c.rest(ms(69), nothing_around(), Some(its_own())), None);
        assert!(c.rested && c.stopping && !c.want());
        assert_eq!(c.rest(ms(70), nothing_around(), Some(its_own())), Some(StayOpen::Ended));
    }

    /// The context window goes along to the next process, not to the same model with another window.
    #[test]
    fn a_resumed_chat_keeps_its_window_unless_its_size_was_switched() {
        let of = |model: &str, window: Option<u64>| { let mut c = blank(); c.window_of = model.into(); c.window = window; c };
        let after = |was: &str, now: &str| { let mut c = of(now, documented_window(now)); c.carry_on(&of(was, Some(1_000_000))); (c.window, c.window_of) };
        assert_eq!(after("claude-sonnet-4-5[1m]", "claude-sonnet-4-5"), (Some(200_000), "claude-sonnet-4-5".into()));
        assert_eq!(after("claude-sonnet-4-5", "claude-sonnet-4-5[1m]"), (None, "claude-sonnet-4-5[1m]".into()));
        for now in ["claude-sonnet-4-5[1m]", "", "sonnet"] { assert_eq!(after("claude-sonnet-4-5[1m]", now), (Some(1_000_000), "claude-sonnet-4-5[1m]".into()), "{now}"); }
    }

    /// Each reason in the stream, live and from a replay: the same.
    #[test]
    fn each_sign_in_the_stream_keeps_a_chat_open_also_after_a_replay() {
        use StayOpen::*;
        let monitor = || vec![call(5, "m", "Monitor"), came(5, "m", json!({ "taskId": "mon1", "timeoutMs": 60000, "persistent": false }))];
        let wakeup = |due: u32| vec![call(5, "w", "ScheduleWakeup"), came(5, "w", json!({ "scheduledFor": ms(due), "clampedDelaySeconds": 1200 }))];
        let cron = |again: bool| vec![call(5, "k", "CronCreate"), came(5, "k", json!({ "id": "cron1", "recurring": again, "nextFireAt": ms(30) }))];
        let and = |mut a: Vec<Value>, b: Vec<Value>| { a.extend(b); a };
        let later = |mut a: Vec<Value>, from: u32| { a.extend([begin(from), end(from + 1, "done")]); a };
        let said = |state: &str| at(6, json!({ "type": "command_lifecycle", "command_uuid": "u1", "state": state }));
        let failed = |id: &str| at(5, json!({ "type": "user", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": true }] }, "tool_use_result": "Error: no" }));
        let cases: Vec<(&str, Vec<Value>, Option<StayOpen>)> = vec![
            ("a turn under way", { let mut v = a_done_turn(); v.extend([begin(10), call(10, "tu3", "Bash")]); v }, Some(Turn)),
            ("a turn that only just started", { let mut v = a_done_turn(); v.push(begin(10)); v }, Some(Turn)),
            ("a task that ended after the turn", { let mut v = a_done_turn(); v.push(over(10, "t9")); v }, Some(Turn)),
            ("a message not taken up yet", { let mut v = a_done_turn(); v.push(said("queued")); v }, Some(Queued)),
            ("a message that was", done_with(vec![said("queued"), said("started"), said("completed")]), None),
            ("no turn yet", vec![], Some(NotDone)),
            ("waits for the user", vec![begin(0), end(9, "reply: go-ahead to push")], Some(NotDone)),
            ("waits for something", vec![begin(0), end(9, "waiting: the build")], Some(NotDone)),
            ("no closing line", vec![begin(0), at(9, json!({ "type": "result", "is_error": false, "result": "Built it." }))], Some(NotDone)),
            ("an error", vec![begin(0), at(9, json!({ "type": "result", "is_error": true, "result": "x\n<state>done</state>" }))], Some(NotDone)),
            ("no time on the last line", vec![begin(0), json!({ "type": "result", "result": "x\n<state>done</state>" })], Some(Unknown("when its turn ended"))),
            ("a background command", done_with(vec![started(5, "t3"), list(5, &["t3"])]), Some(Task)),
            ("a task that is only in the list", done_with(vec![list(5, &["t3"])]), Some(Task)),
            ("a task without an end", done_with(vec![started(5, "t3")]), Some(Task)),
            ("a list that can't be read", done_with(vec![sys(5, "background_tasks_changed", json!({}))]), Some(Unknown("a line of its stream"))),
            ("a monitor", done_with(monitor()), Some(Monitor)),
            ("a monitor that saw something", done_with(and(monitor(), vec![sys(6, "task_notification", json!({ "task_id": "mon1" }))])), Some(Monitor)),
            ("a monitor that ended", done_with(and(monitor(), vec![over(6, "mon1")])), None),
            ("a monitor that was stopped", done_with(and(monitor(), vec![call(6, "s", "TaskStop"), came(6, "s", json!({ "message": "Stopped", "task_id": "mon1" }))])), None),
            ("a monitor that didn't start", done_with(vec![call(5, "m", "Monitor"), failed("m")]), None),
            ("a call without a result", done_with(vec![call(5, "m", "Monitor")]), Some(Unknown("what a call of it came to"))),
            ("a wakeup", done_with(wakeup(30)), Some(Wakeup)),
            ("a turn before the wakeup", later(done_with(wakeup(30)), 20), Some(Wakeup)),
            ("a turn that ran when it was due", { let mut v = done_with(wakeup(30)); v.extend([begin(20), end(40, "done")]); v }, Some(Wakeup)),
            ("and a message right after that turn", { let mut v = done_with(wakeup(30)); v.extend([begin(20), end(40, "done"), begin(40), end(41, "done")]); v }, Some(Wakeup)),
            ("and a turn long after that", { let mut v = done_with(wakeup(30)); v.extend([begin(20), end(40, "done"), begin(50), end(51, "done")]); v }, None),
            ("two for the same minute, one turn", later(done_with(and(cron(false), wakeup(30))), 30), Some(Wakeup)),
            ("a plan that was approved", done_with(vec![call(5, "p", "ExitPlanMode"), came(5, "p", json!({ "plan": "x" }))]), Some(Mode)),
            ("a wakeup that came", later(done_with(wakeup(30)), 30), None),
            ("a wakeup that was cancelled", done_with(and(wakeup(30), vec![call(6, "x", "ScheduleWakeup"), came(6, "x", json!({ "scheduledFor": 0, "stopped": true }))])), None),
            ("a wakeup that can't be read", later(done_with(vec![call(5, "w", "ScheduleWakeup"), came(5, "w", json!("Next wakeup scheduled"))]), 50), Some(Wakeup)),
            ("a one-time cron", done_with(cron(false)), Some(Wakeup)),
            ("a one-time cron that came", later(done_with(cron(false)), 31), None),
            ("a cron again and again", later(done_with(cron(true)), 50), Some(Wakeup)),
            ("a cron that was deleted", done_with(and(cron(true), vec![call(6, "d", "CronDelete"), came(6, "d", json!({ "id": "cron1" }))])), None),
            ("another cron was deleted", done_with(and(cron(true), vec![call(6, "d", "CronDelete"), came(6, "d", json!({ "id": "cron2" }))])), Some(Wakeup)),
            ("another mode", { let mut v = a_done_turn(); let mut b = begin(20); b["permissionMode"] = json!("plan"); v.extend([b, end(21, "done")]); v }, Some(Mode)),
        ];
        for (what, lines, want) in cases {
            let (mut live, mut again) = (blank(), blank());
            for l in &lines { live.on_message(l, false); again.on_message(l, true); }
            assert_eq!(live.signs, again.signs, "{what}");
            assert_eq!((why(&lines, false), why(&lines, true)), (want.clone(), want), "{what}");
        }
    }

    #[test]
    fn a_program_the_chat_started_keeps_it_open() {
        let of = |more: Vec<chathost::Proc>| { let mut p = its_own(); p.list.extend(more); own_program(&p, Some(ms(0)), Some(ms(2))) };
        assert_eq!(of(vec![]), None);
        for (what, p) in [
            ("a command", proc(20, 10, 300, "bash.exe", "bash -c x")),
            ("a game whose shell has ended", proc(20, 99, 300, "game.exe", "game")),
            ("the same with a number that another one has now", proc(20, 15, 300, "game.exe", "game")),
            ("a browser an MCP server opened", proc(20, 12, 300, "chrome.exe", "chrome")),
            ("started early, but not by Claude", proc(20, 99, -7, "tool.exe", "tool")),
            ("a server of a hook, before the first tool", proc(20, 10, 5, "server.exe", "server")),
            ("only named like the search server", proc(20, 10, 300, "game.exe", "game --ant-search-server")),
        ] { assert_eq!(of(vec![p.clone()]), Some(p.name), "{what}"); }
        assert_eq!(of(vec![chathost::Proc { pid: 20, ..Default::default() }]), Some("process 20".into()), "one Windows says nothing about");
        // A first call without a time: then nothing counts as started before it.
        assert_eq!(own_program(&its_own(), Some(ms(0)), Some(0.0)), Some("node.exe".into()));
        assert_eq!(own_program(&its_own(), Some(0.0), None), Some("node.exe".into()));
    }

    /// "Always allow" that ends with the process is known after a restart; an answer an older dashboard noted, or nobody, counts as one.
    #[test]
    fn an_answer_for_the_session_keeps_a_chat_open() {
        let dir = temp_dir("allowed");
        let rule = |to: &str| json!([{ "type": "addRules", "behavior": "allow", "destination": to, "rules": [{ "toolName": "Bash" }] }]);
        let note = |id: &str, rid: &str, p: Value| record_answered(&dir, id, &ClientMsg::stdin(json!({ "type": "control_response", "response": { "request_id": rid, "response": { "behavior": "allow", "updatedPermissions": p } } }).to_string()));
        let read = |id: &str| read_answered(&std::fs::read_to_string(answered_path(&dir, id)).unwrap());
        note("a", "r1", Value::Null);
        note("a", "r2", rule("localSettings"));
        assert_eq!(read("a"), (HashSet::from(["r1".into(), "r2".into()]), false));
        note("a", "r3", rule("session"));
        assert_eq!(read("a"), (HashSet::from(["r1".into(), "r2".into(), "r3".into()]), true));
        put(&dir, "b.answered", "r1\n");
        assert_eq!(read("b"), (HashSet::from(["r1".into()]), true));
        assert_eq!(read_answered(""), (HashSet::new(), false));
        assert!(for_this_process(&json!([{ "type": "setMode", "mode": "acceptEdits", "destination": "localSettings" }])));

        // Answered live.
        for (always, want) in [(false, false), (true, true)] {
            let mut c = blank();
            let (tx, _rx) = channel::<Out>();
            c.out = Some(tx);
            let mut q = ask("r1", Some("tu1"));
            q["request"]["permission_suggestions"] = rule("session");
            c.on_message(&q, false);
            c.answer("r1", true, always, None).unwrap();
            assert_eq!(c.idle_in(nothing_around(), None).allowed, want);
        }
        // In a replay: a prompt whose tool went on without a note of the answer. One that was taken back, or is noted, is fine.
        let after = |lines: &[Value]| { let mut c = blank(); c.answered.insert("r-noted".into()); for l in lines { c.on_message(l, true); } c.idle_in(nothing_around(), None).allowed };
        assert!(after(&[ask("r1", Some("tu1")), result_for("tu1")]));
        assert!(!after(&[ask("r1", Some("tu1")), json!({ "type": "control_cancel_request", "request_id": "r1" })]));
        assert!(!after(&[ask("r-noted", Some("tu1")), result_for("tu1")]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// All of it on a running host: the chat found again after a restart is idle by its replayed log and its host's own list; a line that isn't JSON
    /// and a host that doesn't know the question keep it open.
    #[test]
    fn a_reattached_chat_is_idle_by_its_log_and_its_hosts_list() {
        let dir = temp_dir("idle");
        let now = |mut l: Value| { l["written_at"] = json!("2026-01-05T10:00:00.000Z"); l };
        let host = fake_host(&dir, "h1", &[init_line("s-idle"), now(json!({ "type": "result", "is_error": false, "result": "Built.\n<state>done</state>" }))]);
        let found = found_host(&dir);
        let mut o = opts(false);
        o.session_id = "s-idle".into();
        let c = Chats::default().reattach(&dir, &found, found.chat.clone().unwrap(), o, Arc::new(|| {}));
        replayed(&c);
        let procs = chathost::ask_procs(&found.info, TEST_WAIT);
        assert!(procs.is_some());
        let input = |p| c.lock().unwrap().idle_in(nothing_around(), p);
        assert_eq!(stay_open(&input(procs.clone())), None, "{procs:?}");
        assert_eq!(stay_open(&input(None)), Some(StayOpen::Unknown("its programs")), "a host that doesn't answer");
        // (The fake Claude says back what it gets.)
        { let c = c.lock().unwrap(); c.out.as_ref().unwrap().send(Out::Msg(ClientMsg::stdin("not JSON"))).unwrap(); }
        wait_for("the line", || c.lock().unwrap().signs.unread);
        stop_fake(&c, host);
        assert_eq!(stay_open(&input(procs)), Some(StayOpen::Ended));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn opts(terminal: bool) -> StartOpts { StartOpts { session_id: "sid".into(), resume: false, cwd: r"D:\proj".into(), name: Some("n".into()), permission_mode: "auto".into(), model: Some("haiku".into()), effort: None, add_dirs: vec![], agent: None, terminal, credit: false, deny_mcp: vec![], pics: Default::default(), on_remap: None, on_unsent: None } }

    /// A chat host in this process running a fake claude: prints `lines`, then echoes each stdin line and answers it with a `result`.
    /// Returns once the log holds them all.
    fn fake_host(dir: &Path, id: &str, lines: &[Value]) -> std::thread::JoinHandle<i32> {
        let mut script: String = lines.iter().map(|l| format!("[Console]::Out.WriteLine('{}');", l.to_string().replace('"', "\\\""))).collect();
        script.push_str("while (($l = [Console]::In.ReadLine()) -ne $null) { [Console]::Out.WriteLine($l); [Console]::Out.WriteLine('{\\\"type\\\":\\\"result\\\",\\\"is_error\\\":false}') }");
        let mut cmd = std::process::Command::new("powershell");
        std::os::windows::process::CommandExt::raw_arg(&mut cmd, format!("-NoProfile -NonInteractive -Command \"{script}\""));
        let opts = chathost::HostOpts { dir: dir.to_path_buf(), id: id.into(), cmd, grace: Duration::from_millis(200) };
        let host = std::thread::spawn(move || chathost::run_host(opts));
        let want: u64 = lines.iter().map(|l| l.to_string().len() as u64 + 1).sum();
        wait_for("the fake host", || std::fs::metadata(chathost::log_path(dir, id)).map(|m| m.len()).unwrap_or(0) >= want && chathost::read_info(dir, id).is_some());
        host
    }
    use crate::backend::TEST_WAIT;
    fn wait_for(what: &str, ok: impl Fn() -> bool) { let t = Instant::now(); while !ok() { assert!(t.elapsed() < TEST_WAIT, "waited too long for {what}"); std::thread::sleep(Duration::from_millis(20)); } }
    /// `reattach` itself waits 5 s at most for the replay.
    fn replayed(c: &ChatRef) { wait_for("the replay", || c.lock().unwrap().replayed); }
    fn init_line(sid: &str) -> Value { json!({ "type": "system", "subtype": "init", "session_id": sid, "cwd": "C:\\p" }) }
    fn turn_start() -> Value { json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": {} } }) }
    fn turn_end() -> Value { json!({ "type": "result", "is_error": false }) }
    /// How often the fake claude got a message with this text (it echoes what it gets into the log).
    fn got(dir: &Path, id: &str, text: &str) -> usize { std::fs::read_to_string(chathost::log_path(dir, id)).unwrap_or_default().matches(&format!("\"content\":\"{text}\"")).count() }
    /// What `Chats::start` runs in a test: a chat that said it is done long ago. Only in a home of its own.
    pub(super) fn start_fake(dir: &Path, id: &str, sid: &str) -> u32 {
        assert!(std::env::var_os("CATZ_SHELL_HOME").is_some(), "a test started a chat in the real home");
        fake_host(dir, id, &[init_line(sid), json!({ "type": "result", "is_error": false, "result": "Built.\n<state>done</state>", "written_at": "2026-01-05T10:00:00.000Z" })]);
        std::process::id()
    }
    fn found_host(dir: &Path) -> FoundHost { let mut f = scan_hosts(dir, &pid_alive, &ping_host); assert_eq!(f.len(), 1); f.remove(0) }
    fn stop_fake(c: &ChatRef, host: std::thread::JoinHandle<i32>) { c.lock().unwrap().kill(); wait_for("the kill", || !c.lock().unwrap().alive); host.join().unwrap(); }

    /// Messages an earlier dashboard left queued go out after a restart: in order, one per turn, each once.
    #[test]
    fn a_saved_queue_is_sent_once_after_a_restart() {
        let dir = temp_dir("queue-restart");
        let host = fake_host(&dir, "h1", &[init_line("sid"), turn_start(), turn_end()]); // the turn ended while no dashboard ran
        put(&dir, "h1.queue", r#"{"session_id":"sid","queue":["first queued","second queued"]}"#);
        let f = found_host(&dir);
        let c = Chats::default().reattach(&dir, &f, f.chat.clone().unwrap(), opts(false), Arc::new(|| {}));
        wait_for("both messages", || got(&dir, "h1", "second queued") == 1 && !c.lock().unwrap().busy);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!((got(&dir, "h1", "first queued"), got(&dir, "h1", "second queued")), (1, 1));
        let log = std::fs::read_to_string(chathost::log_path(&dir, "h1")).unwrap();
        assert!(log.find("first queued") < log.find("second queued"));
        wait_for("the queue file to go", || !dir.join("h1.queue").exists());
        stop_fake(&c, host);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A message queued while the replay still reads busy goes out when the replay ends idle (nothing live would ever release it).
    #[test]
    fn a_message_queued_during_the_replay_is_released() {
        let dir = temp_dir("queue-replay");
        // The init with another id calls `on_remap` in the middle of the replay, when the old turn still reads as running.
        let host = fake_host(&dir, "h1", &[init_line("sid"), turn_start(), init_line("sid2"), turn_end()]);
        let f = found_host(&dir);
        let chats = Chats::default();
        let ch = chats.clone();
        let mut o = opts(false);
        o.on_remap = Some(Arc::new(move |_, new| { let c = ch.get(new).unwrap(); let mut g = c.lock().unwrap(); assert!(g.busy); g.send(json!("typed early")).unwrap(); assert_eq!(g.queue.len(), 1); }));
        let c = chats.reattach(&dir, &f, HostChat { session_id: "sid".into(), ..Default::default() }, o, Arc::new(|| {}));
        wait_for("the message", || got(&dir, "h1", "typed early") == 1);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(got(&dir, "h1", "typed early"), 1);
        stop_fake(&c, host);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn saved(dir: &Path, id: &str) -> Option<Unsent> { serde_json::from_slice(&std::fs::read(queue_path(dir, id)).ok()?).ok() }
    /// An `on_unsent` hook that keeps what it gets, and takes it (or not).
    fn taker(take: bool) -> (Option<OnUnsent>, Arc<Mutex<Vec<Unsent>>>) {
        let got = Arc::new(Mutex::new(vec![]));
        let g = got.clone();
        (Some(Arc::new(move |u: &Unsent| { g.lock().unwrap().push(u.clone()); take })), got)
    }

    /// A message the last dashboard was sending may have reached Claude: it is handed back, not sent again; the queue behind it goes on.
    /// Both with a log to replay and with an empty one.
    #[test]
    fn a_message_that_may_have_gone_is_handed_back_not_sent() {
        for (tag, lines) in [("replay", vec![init_line("sid"), turn_start(), turn_end()]), ("empty", vec![])] {
            let dir = temp_dir(&format!("queue-sending-{tag}"));
            let host = fake_host(&dir, "h1", &lines);
            put(&dir, "h1.queue", r#"{"session_id":"sid","queue":["next"],"sending":["maybe sent"]}"#);
            let f = found_host(&dir);
            let (mut o, (hook, back)) = (opts(false), taker(true));
            o.on_unsent = hook;
            let hc = HostChat { session_id: "sid".into(), ..Default::default() };
            let c = Chats::default().reattach(&dir, &f, hc, o, Arc::new(|| {}));
            wait_for("the queued message", || got(&dir, "h1", "next") == 1);
            wait_for("the queue file to go", || !dir.join("h1.queue").exists());
            stop_fake(&c, host);
            assert_eq!(got(&dir, "h1", "maybe sent"), 0, "{tag}");
            assert_eq!(*back.lock().unwrap(), [Unsent { session_id: "sid".into(), queue: vec![], sending: vec![json!("maybe sent")] }], "{tag}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Queued messages are on disk while they wait, under the session id Claude reports, and Stop removes them there too.
    #[test]
    fn stop_clears_the_saved_queue() {
        let dir = temp_dir("queue-stop");
        let host = fake_host(&dir, "h1", &[init_line("sid2"), turn_start()]);
        put(&dir, "h1.queue", r#"{"session_id":"sid","queue":["kept"]}"#);
        let c = Chats::default().reattach(&dir, &found_host(&dir), HostChat { session_id: "sid".into(), ..Default::default() }, opts(false), Arc::new(|| {}));
        wait_for("the new session id in the file", || saved(&dir, "h1").is_some_and(|u| u.session_id == "sid2" && u.queue == [json!("kept")]));
        c.lock().unwrap().send(json!("typed later")).unwrap();
        wait_for("the second message", || saved(&dir, "h1").is_some_and(|u| u.queue == [json!("kept"), json!("typed later")]));
        c.lock().unwrap().interrupt();
        wait_for("the queue file to go", || !dir.join("h1.queue").exists());
        wait_for("the stopped turn", || !c.lock().unwrap().busy);
        assert_eq!((got(&dir, "h1", "kept"), got(&dir, "h1", "typed later")), (0, 0));
        stop_fake(&c, host);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The process ends with messages queued: they are handed back once and the file goes; not taken (quitting), the file stays.
    #[test]
    fn a_chat_that_ends_hands_its_queue_back() {
        for take in [true, false] {
            let dir = temp_dir("queue-ended");
            let host = fake_host(&dir, "h1", &[init_line("sid"), turn_start()]);
            let (mut o, (hook, back)) = (opts(false), taker(take));
            o.on_unsent = hook;
            let c = Chats::default().reattach(&dir, &found_host(&dir), HostChat { session_id: "sid".into(), ..Default::default() }, o, Arc::new(|| {}));
            replayed(&c);
            c.lock().unwrap().send(json!("waiting")).unwrap();
            stop_fake(&c, host);
            let want = Unsent { session_id: "sid".into(), queue: vec![json!("waiting")], sending: vec![] };
            wait_for("the hand-back", || !back.lock().unwrap().is_empty());
            wait_for("the clean-up", || !chathost::log_path(&dir, "h1").exists()); // the thread's last step
            assert_eq!(*back.lock().unwrap(), [want.clone()]);
            assert_eq!(saved(&dir, "h1"), (!take).then_some(want), "taken: {take}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A dead host's files go, its saved queue doesn't: `dead_queues` finds it. A live host's queue is left to its chat, a damaged file moves aside.
    #[test]
    fn a_dead_hosts_queue_is_found_and_kept() {
        let dir = temp_dir("queue-dead");
        let body = r#"{"session_id":"s","queue":["a"],"sending":["b"]}"#;
        for (id, pid) in [("dead", 200), ("live", 100)] {
            put(&dir, &format!("{id}.json"), &serde_json::to_string(&info(pid, chathost::PROTOCOL)).unwrap());
            put(&dir, &format!("{id}.queue"), body);
        }
        put(&dir, "gone.queue", "{ half"); age(&dir, "gone.queue", 3600);
        put(&dir, "gone.queue.tmp9-1", "x"); age(&dir, "gone.queue.tmp9-1", 3600);
        assert_eq!(scan_hosts_with(&dir, &|i: &HostInfo| i.pid != 200, &|_| true).len(), 1);
        assert!(!dir.join("dead.json").exists() && !dir.join("gone.queue.tmp9-1").exists());
        let mut dead = dead_queues(&dir); dead.sort_by(|a, b| a.0.cmp(&b.0));
        // The damaged one holds nothing we can use: an empty entry, its file kept aside.
        assert_eq!(dead, [("dead".to_string(), Unsent { session_id: "s".into(), queue: vec![json!("a")], sending: vec![json!("b")] }), ("gone".to_string(), Unsent::default())]);
        let mut left = dir_files(&dir); left.sort();
        assert_eq!(left.iter().map(|n| n.split("bad-").next().unwrap()).collect::<Vec<_>>(), ["dead.queue", "gone.queue.", "live.json", "live.queue"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A saved queue that is locked while the chat is reattached is never written over: once it is free it gets a name of its own,
    /// under which the next start finds it, and saving goes on.
    #[test]
    fn a_locked_queue_file_is_not_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = temp_dir("queue-locked");
        let host = fake_host(&dir, "h1", &[init_line("sid"), turn_start()]);
        let f = found_host(&dir);
        let old = r#"{"session_id":"sid","queue":["old"]}"#;
        put(&dir, "h1.queue", old);
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(queue_path(&dir, "h1")).unwrap();
        let c = Chats::default().reattach(&dir, &f, HostChat { session_id: "sid".into(), ..Default::default() }, opts(false), Arc::new(|| {}));
        replayed(&c);
        c.lock().unwrap().send(json!("new 1")).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        drop(lock);
        assert_eq!(std::fs::read_to_string(queue_path(&dir, "h1")).unwrap(), old);
        c.lock().unwrap().send(json!("new 2")).unwrap();
        wait_for("the new queue", || saved(&dir, "h1").is_some_and(|u| u.queue == [json!("new 1"), json!("new 2")]));
        let dead = dead_queues(&dir);
        assert!(dead.len() == 1 && dead[0].0.starts_with("h1-") && dead[0].1.queue == [json!("old")], "{dead:?}");
        stop_fake(&c, host);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Quitting waits for a queue that is still being saved, but not past the limit, and not for a chat that has ended.
    #[test]
    fn flush_waits_for_a_slow_save_up_to_the_limit() {
        let dir = temp_dir("queue-flush");
        let chats = Chats::default();
        let add = |id: &str, out| { let c = Arc::new(Mutex::new(Chat::new(id.into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, out, id.into(), 0))); chats.map.lock().unwrap().insert(id.into(), c.clone()); c };
        assert!(chats.flush(Duration::ZERO), "no chats");
        add("ended", None);
        assert!(chats.flush(Duration::ZERO), "nothing to wait for");
        // The real outbox behind a gate: each save waits until it is let through.
        let ((tx, slow), (pass, rx), (go, gate), (to, _conn)) = (channel::<Out>(), channel::<Out>(), channel::<()>(), channel::<ClientMsg>());
        std::thread::spawn(move || for o in slow { if matches!(o, Out::Queue(_)) { let _ = gate.recv(); } let _ = pass.send(o); });
        let outbox = { let dir = dir.clone(); std::thread::spawn(move || run_outbox(rx, to, &dir, "slow", false)) };
        let c = add("slow", Some(tx));
        c.lock().unwrap().busy = true;
        c.lock().unwrap().send(json!("typed just before Quit")).unwrap();
        let t = Instant::now();
        assert!(!chats.flush(Duration::from_millis(50)), "the save is not through");
        assert!(t.elapsed() >= Duration::from_millis(50) && t.elapsed() < Duration::from_secs(10), "gave up at the limit: {:?}", t.elapsed());
        assert!(saved(&dir, "slow").is_none());
        let opener = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(100)); go.send(()).unwrap(); });
        assert!(chats.flush(TEST_WAIT));
        assert_eq!(saved(&dir, "slow").unwrap().queue, [json!("typed just before Quit")]);
        opener.join().unwrap();
        c.lock().unwrap().out = None;
        outbox.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A message sent straight to Claude (to an idle chat, or into a running turn) is in the saved queue until the host has acked it, so
    /// quitting while the host can't be reached doesn't lose it. The host here is attached but silent until it is let go.
    #[test]
    fn a_direct_send_is_saved_until_the_host_has_it() {
        use std::io::{BufRead, BufReader, Write};
        let dir = temp_dir("direct-send");
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let me = std::process::id();
        let i = HostInfo { port: l.local_addr().unwrap().port(), token: "tok".into(), pid: me, version: "x".into(), protocol: chathost::PROTOCOL, started: chathost::process_started(me).unwrap() };
        put(&dir, "h1.json", &serde_json::to_string(&i).unwrap());
        let (go, gate) = channel::<()>();
        // Says hello once let go, then acks each numbered line (the first message only once let go again), and ends on the kill.
        let host = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            gate.recv().unwrap();
            let say = |m: Value| { let _ = (&s).write_all(format!("{m}\n").as_bytes()); };
            say(json!({ "t": "hello", "protocol": chathost::PROTOCOL, "version": "x", "claude_pid": 1, "log_len": 0, "acks": true }));
            let mut texts = vec![];
            for line in BufReader::new(&s).lines().map_while(Result::ok).skip(1) { // the token
                match chathost::parse_client(&line) {
                    Ok(ClientMsg::Stdin { line, seq }) => {
                        texts.push(serde_json::from_str::<Value>(&line).unwrap()["message"]["content"].clone());
                        if texts.len() == 2 { gate.recv().unwrap(); }
                        say(json!({ "t": "ack", "seq": seq }));
                    }
                    Ok(ClientMsg::Kill) => { say(json!({ "t": "exit", "code": 0 })); break; }
                    _ => {}
                }
            }
            texts
        });
        let chats = Chats::default();
        let hc = HostChat { session_id: "sid".into(), ..Default::default() };
        let c = chats.reattach(&dir, &FoundHost { host_id: "h1".into(), info: i, chat: Some(hc.clone()) }, hc, opts(false), Arc::new(|| {}));
        let on_disk = |sending: &[Value]| assert_eq!(saved(&dir, "h1"), Some(Unsent { session_id: "sid".into(), queue: vec![], sending: sending.to_vec() }));
        assert!(c.lock().unwrap().write(&json!({ "type": "control_request" }))); // line 1 is not a message
        c.lock().unwrap().send(json!("to an idle chat")).unwrap();
        // (Again when a save took longer: it waits for the disk, and a busy one can take seconds.)
        let flushed = || wait_for("the save", || chats.flush(Duration::from_secs(2)));
        flushed(); // though the host has nothing yet
        on_disk(&[json!("to an idle chat")]);
        assert_eq!(c.lock().unwrap().inject(json!("mid-turn"), "mid-turn"), Ok(true));
        flushed();
        on_disk(&[json!("to an idle chat"), json!("mid-turn")]);
        // The host takes the lines but acks only line 1: that clears neither message.
        go.send(()).unwrap();
        flushed();
        on_disk(&[json!("to an idle chat"), json!("mid-turn")]);
        // Acked while the flush waits: when it returns the file is gone, so the next start hands nothing back.
        let opener = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(100)); go.send(()).unwrap(); });
        assert!(chats.flush(TEST_WAIT));
        assert!(!queue_path(&dir, "h1").exists(), "{:?}", saved(&dir, "h1"));
        opener.join().unwrap();
        c.lock().unwrap().kill();
        assert_eq!(host.join().unwrap(), [Value::Null, json!("to an idle chat"), json!("mid-turn")]);
        wait_for("the end", || !c.lock().unwrap().alive);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The release after a replay: a credit chat at the cap holds its queue. Else the message is saved as `sending` before its line goes out,
    /// and leaves the file once the host has it. Then: handing a queue over to another process of the chat.
    #[test]
    fn release_after_a_replay_keeps_the_cap_and_saves_before_it_sends() {
        let chat = || { let (tx, rx) = channel::<Out>(); (Chat::new("s1".into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, Some(tx), "h".into(), 0), rx) };
        let (mut c, rx) = chat();
        c.queue.extend([json!("one"), json!("two")]);
        c.credit = true; c.cap_hit = true;
        c.release_after_replay();
        assert!(!c.busy && c.queue.len() == 2 && rx.try_recv().is_err(), "held at the cap");
        assert!(c.error.as_deref().is_some_and(|e| e.contains("2 queued messages wait")), "{:?}", c.error);
        c.cap_hit = false;
        c.pending.push(Pending { request_id: "r".into(), tool: "Bash".into(), summary: String::new(), input: json!({}), description: None, suggestions: None });
        c.release_after_replay();
        assert!(rx.try_recv().is_err(), "a prompt still waits for an answer");
        c.pending.clear();
        c.write(&json!({ "type": "control_request" })); let _ = rx.try_recv(); // another line before it: not the message
        c.release_after_replay();
        assert!(c.busy && c.error.is_none());
        assert!(matches!(rx.try_recv(), Ok(Out::Queue(u)) if u.sending == [json!("one")] && u.queue == [json!("two")]), "saved first");
        assert!(matches!(rx.try_recv(), Ok(Out::Msg(ClientMsg::Stdin { line, .. })) if line.contains("one")), "then sent");
        c.release_after_replay();
        c.delivered(1);
        assert!(rx.try_recv().is_err(), "one per turn, and line 1 was not the message");
        c.delivered(2);
        assert!(matches!(rx.try_recv(), Ok(Out::Queue(u)) if u.sending.is_empty() && u.queue == [json!("two")]));

        c.busy = false;
        let (host, moved) = c.take_queue();
        assert!(host == "h" && c.queue_moved && c.ended(false, "").is_empty() && rx.try_recv().is_err(), "the saved file stays until the messages have a new place");
        assert_eq!(c.send_all(moved.clone()), moved, "an ended chat takes none");
        let (mut n, rx) = chat();
        assert!(n.send_all(vec![json!("two"), json!("three")]).is_empty() && n.busy && n.queue == [json!("three")]);
        assert!(matches!(rx.try_recv(), Ok(Out::Queue(u)) if u.sending == [json!("two")] && u.queue == [json!("three")]));
    }

    #[test]
    fn terminal_chat_args_turn_shell_tools_off_and_load_the_server() {
        let plain = claude_args(&opts(false), None, None, None);
        assert!(!plain.iter().any(|a| a.contains("mcp") || a == "--disallowedTools"), "off by default: {plain:?}");
        let cfg = Path::new(r"C:\d\mcp\sid.json");
        let a = claude_args(&opts(true), Some(Path::new(r"C:\n.md")), Some(cfg), None);
        let i = a.iter().position(|x| x == "--disallowedTools").expect("tools disallowed");
        assert_eq!(&a[i + 1..i + 3], ["Bash", "PowerShell"]); // separate words, no comma a claude.cmd shim could split
        assert_eq!(a[i + 3], r"--mcp-config=C:\d\mcp\sid.json");
        assert!(a[i + 3].starts_with("--"), "a variadic flag must be followed by a flag, never a value");
        assert_eq!(a.iter().filter(|x| *x == "--disallowedTools").count(), 1);
        // The rest is the same as for a chat without it (resume too).
        let mut o = opts(true); o.resume = true;
        let r = claude_args(&o, None, Some(cfg), None);
        assert!(r.windows(2).any(|w| w == ["--resume", "sid"]) && r.contains(&"--disallowedTools".to_string()));
        assert_eq!(&claude_args(&opts(true), None, None, None), &plain, "without a config file nothing is added");
    }

    #[test]
    fn mcp_deny_list_goes_in_as_a_settings_file() {
        let a = claude_args(&opts(false), None, None, Some(Path::new(r"C:\d\mcp\sid.settings.json")));
        assert!(a.windows(2).any(|w| w == ["--settings", r"C:\d\mcp\sid.settings.json"]), "{a:?}");
        assert!(!a.iter().any(|x| x == "--strict-mcp-config"), "strict would drop the claude.ai connectors too");
    }

    #[test]
    fn terminal_config_runs_this_exe_as_the_terminal_server() {
        let c = terminal_config(Path::new(r"C:\h\bin\catz-host-1.exe"), "sid", r"D:\proj", "My chat");
        let s = &c["mcpServers"]["terminal"];
        assert_eq!((s["type"].as_str(), s["command"].as_str()), (Some("stdio"), Some(r"C:\h\bin\catz-host-1.exe")));
        assert_eq!(s["args"], json!(["--term-mcp", "--chat", "sid", "--cwd", r"D:\proj", "--title", "My chat"]));
        assert_eq!(c.as_object().unwrap().len(), 1);
        // What the ask box shows for the permission prompt of its `run`: the command.
        assert_eq!(describe_tool("mcp__terminal__run", &json!({ "command": "cargo test", "description": "x" })), "run: cargo test");
    }

    #[test]
    fn live_results_keep_untagged_prompts() {
        let mut c = blank();
        c.on_message(&ask("a", None), false);
        c.on_message(&ask("b", Some("tb")), false);
        c.on_message(&result_for("tother"), false);
        assert_eq!(c.pending.len(), 2); // live: an unrelated result clears nothing
        c.on_message(&result_for("tb"), false);
        assert_eq!(c.pending.iter().map(|p| p.request_id.as_str()).collect::<Vec<_>>(), ["a"]);
        c.on_message(&json!({ "type": "result" }), false);
        assert!(c.pending.is_empty() && !c.busy);
    }

    /// `died` is about the turn and the process; a note in `error` alone doesn't set it, and the next turn clears it.
    #[test]
    fn only_a_failed_turn_or_process_counts_as_died() {
        let (tx, _rx) = channel::<Out>();
        let mut c = Chat::new("s1".into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, Some(tx), "h".into(), 0);
        c.model_reqs.push("m1".into());
        c.on_message(&json!({ "type": "control_response", "response": { "subtype": "error", "request_id": "m1", "error": "no such model" } }), false);
        assert!(c.error.is_some() && !c.died, "a model switch that failed");
        c.credit = true; c.cap_hit = true;
        c.on_message(&json!({ "type": "result", "is_error": false }), false);
        assert!(c.error.as_deref().is_some_and(|e| e.contains("cap")) && !c.died, "the credit cap note");
        // Also from the log after a restart; a good turn after it clears it, and so does the next message.
        c.on_message(&json!({ "type": "result", "is_error": true, "result": "API Error: 500" }), true);
        assert!(c.died);
        c.on_message(&json!({ "type": "result", "is_error": false }), true);
        assert!(!c.died);
        c.on_message(&json!({ "type": "result", "is_error": true }), false);
        assert!(c.died, "an error without a text");
        c.send(json!("again")).unwrap();
        assert!(!c.died);
        // The process ends.
        c.ended(false, "");
        assert!(!c.died && !c.alive);
        c.ended(true, "boom");
        assert!(c.died && c.error.as_deref() == Some("boom"));
        c.died = false; c.error = None; c.stopping = true;
        c.ended(true, "");
        assert!(!c.died && c.error.is_none(), "we stopped it");
    }

    /// A credit chat past the monthly cap never starts a queued message on the key; a plan chat (or a credit chat under the cap) still does.
    #[test]
    fn credit_chat_at_the_cap_holds_its_queue() {
        let (tx, rx) = channel::<Out>();
        let mut c = Chat::new("s1".into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, Some(tx), "h".into(), 0);
        let queued = |c: &mut Chat| { c.busy = true; c.queue.push_back(json!("next")); };
        // credit, cap reached: held, and the chat says why
        c.credit = true; c.cap_hit = true; queued(&mut c);
        c.on_message(&json!({ "type": "result", "is_error": false }), false);
        assert!(!c.busy && c.queue.len() == 1 && rx.try_recv().is_err(), "nothing was sent");
        assert!(c.error.as_deref().is_some_and(|e| e.contains("cap") && e.contains("1 queued message waits") && e.contains("plan")), "{:?}", c.error);
        // a replayed result (dashboard restart) changes nothing
        c.error = None; c.busy = true;
        c.on_message(&json!({ "type": "result", "is_error": false }), true);
        assert_eq!(c.queue.len(), 1); assert!(c.error.is_none());
        // credit, under the cap: the queue goes on as usual
        let (tx2, _rx2) = channel::<Out>();
        let mut c2 = Chat::new("s2".into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, Some(tx2), "h".into(), 0);
        c2.credit = true; queued(&mut c2);
        c2.on_message(&json!({ "type": "result", "is_error": false }), false);
        assert!(c2.queue.is_empty() && c2.busy, "the queued message started");
        // plan chat: the cap flag is irrelevant
        let (tx3, _rx3) = channel::<Out>();
        let mut c3 = Chat::new("s3".into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, Some(tx3), "h".into(), 0);
        c3.cap_hit = true; queued(&mut c3);
        c3.on_message(&json!({ "type": "result", "is_error": false }), false);
        assert!(c3.queue.is_empty() && c3.busy);
    }

    /// A message sent mid-turn goes to Claude at once (not the queue) and starts one side call at a time; the turn's end drops
    /// a side call that hasn't answered; an idle chat sends as before and starts none.
    #[test]
    fn mid_turn_message_goes_in_now_and_gets_one_side_call_at_a_time() {
        let (tx, rx) = channel::<Out>();
        let mut c = Chat::new("s1".into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, Some(tx), "h".into(), 0);
        let sent = |rx: &std::sync::mpsc::Receiver<Out>| std::iter::from_fn(|| rx.try_recv().ok()).filter(|o| matches!(o, Out::Msg(_))).count();
        // idle: a plain send, no side call
        assert_eq!(c.inject(json!("hi"), "hi"), Ok(false));
        assert!(c.busy && c.asides.is_empty() && sent(&rx) == 1);
        assert_eq!(c.take_aside(), None);
        // busy: written now, not queued; one aside, asked once
        assert_eq!(c.inject(json!("how's it going?"), " how's it going? "), Ok(true));
        assert!(c.queue.is_empty() && sent(&rx) == 1, "went straight to Claude");
        let a = c.take_aside().expect("a side call starts");
        assert_eq!(a.texts, ["how's it going?"]);
        assert_eq!(c.take_aside(), None, "one side call per chat at a time");
        // two more while it runs: they wait, then go together in the next call
        c.inject(json!("also add tests"), "also add tests").unwrap();
        c.inject(json!([{ "type": "image" }]), "").unwrap();
        assert_eq!(c.take_aside(), None);
        c.aside_answered(&a.ids, Some("Going well, running the tests.".into()));
        assert_eq!(c.asides[0].reply.as_ref().map(|r| r.0.as_str()), Some("Going well, running the tests."));
        let b = c.take_aside().expect("the waiting ones are asked next");
        assert_eq!(b.texts, ["also add tests", "[image attached]"]);
        assert_eq!(b.blocks, [json!({ "type": "image" })], "the side call gets the picture");
        assert!(a.blocks.is_empty() && c.aside_blocks.is_empty(), "kept only until it is asked");
        // what the user changed by hand goes along: the session the side call reads doesn't have it yet
        let note = json!({ "type": "text", "text": "<system-reminder>\nThe user changed a.rs\n</system-reminder>" });
        c.aside_answered(&b.ids, None);
        c.inject(json!([note, { "type": "image" }, { "type": "text", "text": "see my change?" }]), "see my change?").unwrap();
        let b = c.take_aside().unwrap();
        assert_eq!((b.texts, b.blocks), (vec!["[image attached]\n\nsee my change?".to_string()], vec![note.clone(), json!({ "type": "image" })]));
        // (and with the next ones of this turn, which may not have taken that message in yet; its picture doesn't)
        c.aside_answered(&b.ids, None);
        c.inject(json!("what did I change?"), "what did I change?").unwrap();
        let b = c.take_aside().unwrap();
        assert_eq!((&b.texts[..], &b.blocks[..]), (&["what did I change?".to_string()][..], &[note][..]));
        // the turn ends before it answers: dropped, and a late answer is ignored
        c.on_message(&json!({ "type": "result", "is_error": false }), false);
        assert!(!c.busy && c.aside_blocks.is_empty() && c.asides.iter().all(|x| x.state == AsideState::Done));
        c.aside_answered(&b.ids, Some("late".into()));
        assert!(c.asides[1..].iter().all(|x| x.reply.is_none()), "an answer after the turn ended is not shown");
        assert_eq!(c.take_aside(), None, "no side call once the turn is over");
        // a failed side call leaves no reply
        c.busy = true; c.inject(json!("q"), "q").unwrap();
        let d = c.take_aside().unwrap(); c.aside_answered(&d.ids, None);
        assert!(c.asides.last().is_some_and(|x| x.state == AsideState::Done && x.reply.is_none()));
        // a credit chat past the cap, mid-turn (a turn Claude started on its own): queued, nothing more on the key
        let _ = sent(&rx);
        c.busy = true; c.credit = true; c.cap_hit = true;
        assert_eq!(c.inject(json!("more"), "more"), Ok(false));
        assert!(c.queue.len() == 1 && sent(&rx) == 0);
        // ended chat: nothing to write to
        c.credit = false; c.cap_hit = false;
        c.out = None;
        assert!(c.inject(json!("x"), "x").is_err());
    }

    /// A message's pictures get the id its stdin line has, once that is written: at once, or when the queue lets it go. A message that
    /// never goes out (Stop, a chat that ends) gets none, so a later one with the same words can't show its pictures.
    #[test]
    fn pictures_get_the_id_their_message_went_out_with() {
        let (tx, rx) = channel::<Out>();
        let mut c = Chat::new("s1".into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, Some(tx), "h".into(), 0);
        let lines = |rx: &std::sync::mpsc::Receiver<Out>| std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|o| match o { Out::Msg(ClientMsg::Stdin { line, .. }) => serde_json::from_str::<Value>(&line).ok(), _ => None }).filter(|v| v["type"] == "user").map(|v| v["uuid"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let pic = |n: u8| crate::attach::from_bytes(&crate::attach::test_png([n, 2, 3]), "a.png").unwrap();
        let (a, b, q, d) = (pic(1), pic(2), pic(3), pic(4));
        let msg = |p: &crate::attach::Image| crate::attach::content("", std::slice::from_ref(p));
        let note = |c: &Chat, p: &crate::attach::Image| c.note_pics(&msg(p), vec![p.small()]);
        let ids = |c: &Chat| c.pics.lock().unwrap().iter().map(|s| (s.thumbs[0].uid, s.id.clone())).collect::<Vec<_>>();
        note(&c, &a); c.send(msg(&a)).unwrap();
        note(&c, &q); c.send(msg(&q)).unwrap(); // (queued)
        note(&c, &b); assert_eq!(c.inject(msg(&b), ""), Ok(true));
        let out = lines(&rx);
        assert_eq!(ids(&c), [(a.uid, Some(out[0].clone())), (q.uid, None), (b.uid, Some(out[1].clone()))]);
        assert_eq!(c.asides[0].uuid, out[1]);
        c.on_message(&json!({ "type": "result", "is_error": false }), false);
        let next = lines(&rx);
        assert_eq!(ids(&c)[1], (q.uid, Some(next[0].clone())), "the queue let it go");
        // Queued, then stopped; the next one of the same words keeps to its own.
        let r = pic(5);
        note(&c, &r); c.send(msg(&r)).unwrap();
        c.interrupt();
        c.on_message(&json!({ "type": "result", "is_error": false }), false);
        note(&c, &d); c.send(msg(&d)).unwrap();
        let last = lines(&rx);
        assert_eq!(ids(&c)[3..], [(r.uid, None), (d.uid, Some(last[0].clone()))]);
    }

    /// The board's context-cap note goes into a running turn only: never queued, never a new turn, no aside (so no side call either).
    #[test]
    fn nudge_goes_only_into_a_running_turn() {
        let (tx, rx) = channel::<Out>();
        let mut c = Chat::new("s1".into(), "C:\\p".into(), None, "auto".into(), None, vec![], 0.0, Some(tx), "h".into(), 0);
        let sent = |rx: &std::sync::mpsc::Receiver<Out>| std::iter::from_fn(|| rx.try_recv().ok()).filter(|o| matches!(o, Out::Msg(_))).count();
        assert!(!c.nudge("wrap up") && !c.busy && sent(&rx) == 0, "idle: nothing sent, no turn started");
        c.busy = true;
        assert!(!c.nudge("wrap up") && sent(&rx) == 0, "busy but no API call seen yet in this turn");
        c.on_message(&json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": { "usage": { "input_tokens": 1, "cache_read_input_tokens": 160_000, "output_tokens": 1 } } } }), false);
        assert!(c.nudge("wrap up") && sent(&rx) == 1);
        assert!(c.queue.is_empty() && c.asides.is_empty() && c.take_aside().is_none(), "no queue entry, no aside, no side call");
        c.credit = true; c.cap_hit = true;
        assert!(!c.nudge("wrap up") && sent(&rx) == 0, "a credit chat past the month's cap adds nothing on the key");
        c.credit = false; c.cap_hit = false;
        c.on_message(&json!({ "type": "result", "is_error": false }), false);
        assert!(!c.nudge("wrap up") && sent(&rx) == 0, "the turn is over");
        c.busy = true; c.turn_tokens.open = true; c.out = None;
        assert!(!c.nudge("wrap up"), "ended chat");
    }

    #[test]
    fn host_chat_file_keeps_the_billing_and_old_files_mean_plan() {
        let hc = HostChat { session_id: "s".into(), credit: true, ..Default::default() };
        assert!(serde_json::from_slice::<HostChat>(&serde_json::to_vec(&hc).unwrap()).unwrap().credit);
        assert!(!serde_json::from_str::<HostChat>(r#"{"session_id":"s","cwd":"C:/p"}"#).unwrap().credit, "a file from before this feature is a plan chat");
    }

    #[test]
    fn partial_str_reads_unfinished_json() {
        assert_eq!(partial_str(r#"{"file_path":"a.rs","content":"fn main() {\n    pri"#, "content").as_deref(), Some("fn main() {\n    pri"));
        assert_eq!(partial_str(r#"{"file_path":"a.rs","content":"x\"y\" \u00e9z"}"#, "content").as_deref(), Some("x\"y\" éz"));
        assert_eq!(partial_str(r#"{"content":"ab\"#, "content").as_deref(), Some("ab"), "an escape cut in half is left out");
        assert_eq!(partial_str(r#"{"content":"ab\u00"#, "content").as_deref(), Some("ab"));
        assert_eq!(partial_str(r#"{"file_path":"a.rs","con"#, "content"), None, "field not started");
        // A value that mentions the key is not the key.
        assert_eq!(partial_str(r#"{"old_string":"\"new_string\": \"no\"","new_string":"yes"#, "new_string").as_deref(), Some("yes"));
        assert_eq!(partial_str(r#"{"edits":[{"new_string":"one"},{"new_string":"two"#, "new_string").as_deref(), Some("two"), "MultiEdit: the latest edit");
    }

    #[test]
    fn live_tool_streams_then_clears_on_its_result() {
        let mut c = blank();
        let ev = |e: Value| json!({ "type": "stream_event", "parent_tool_use_id": null, "event": e });
        c.on_message(&ev(json!({ "type": "message_start", "message": {} })), false);
        c.on_message(&ev(json!({ "type": "content_block_start", "index": 1, "content_block": { "type": "tool_use", "id": "t1", "name": "Write", "input": {} } })), false);
        for p in [r#"{"file_pa"#, r#"th":"src/a.rs","con"#, r#"tent":"l1\nl2\n"#, r#"l3"}"#] {
            c.on_message(&ev(json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "input_json_delta", "partial_json": p } })), false);
        }
        let v = c.live_tool.as_ref().and_then(|t| t.view()).expect("a view while writing");
        assert_eq!((v.name.as_str(), v.path.as_deref(), v.code.as_str(), v.first, v.lines, v.written.is_none()), ("Write", Some("src/a.rs"), "l1\nl2\nl3", 1, 3, true));
        c.on_message(&ev(json!({ "type": "content_block_stop", "index": 1 })), false);
        assert!(c.live_tool.as_ref().is_some_and(|t| t.written.is_some()));
        assert_eq!(c.tool_times.iter().map(|t| (t.0.as_str(), t.2)).collect::<Vec<_>>(), [("t1", 0.0)]);
        c.on_message(&result_for("t1"), false);
        assert!(c.live_tool.is_none());
        assert!(c.tool_times[0].2 >= c.tool_times[0].1 && c.tool_times[0].2 > 0.0);
        // A replay rebuilds nothing timed.
        let mut r = blank();
        r.on_message(&ev(json!({ "type": "content_block_start", "content_block": { "type": "tool_use", "id": "t2", "name": "Read" } })), true);
        r.on_message(&ev(json!({ "type": "content_block_stop" })), true);
        assert!(r.tool_times.is_empty());
        assert!(r.live_tool.as_ref().is_some_and(|t| t.view().is_none()), "Read has nothing to watch");
    }

    /// Several calls in one message: each is open until its own result, whatever the order; without one it ends with the turn, or the next message.
    #[test]
    fn file_calls_are_open_until_their_own_result() {
        use CallState::*;
        let ev = |e: Value| json!({ "type": "stream_event", "parent_tool_use_id": null, "event": e });
        let write = |c: &mut Chat, id: &str, name: &str, end: bool| {
            c.on_message(&ev(json!({ "type": "content_block_start", "content_block": { "type": "tool_use", "id": id, "name": name } })), false);
            c.on_message(&ev(json!({ "type": "content_block_delta", "delta": { "type": "input_json_delta", "partial_json": r#"{"file_path":"a.rs","old_string":"x","new_string":"y"}"# } })), false);
            if end { c.on_message(&ev(json!({ "type": "content_block_stop" })), false); }
        };
        let is = |c: &Chat| c.file_calls.iter().map(|c| (c.id.clone(), c.state, c.view.is_some())).collect::<Vec<_>>();
        let start = json!({ "type": "message_start", "message": {} });
        let mut c = blank(); c.on_message(&ev(start.clone()), false);
        write(&mut c, "t1", "Edit", true); write(&mut c, "t2", "Edit", true); write(&mut c, "t3", "Read", true); write(&mut c, "t4", "Edit", false);
        assert_eq!(is(&c), [("t1".into(), Open, true), ("t2".into(), Open, true), ("t4".into(), Open, false)]);
        assert_eq!(c.file_calls[0].view.as_ref().unwrap().full.as_deref(), Some(&("x".to_string(), "y".to_string())));
        c.on_message(&result_for("t2"), false);
        c.on_message(&json!({ "type": "user", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": "no" }] } }), false);
        assert_eq!(c.file_calls.iter().map(|c| c.state).collect::<Vec<_>>(), [Failed, Done, Open]);
        c.on_message(&json!({ "type": "result", "is_error": false }), false); assert_eq!(c.file_calls[2].state, Failed, "stopped");
        write(&mut c, "t5", "Write", true); c.on_message(&ev(start), false); assert_eq!(c.file_calls[3].state, Failed, "the message was begun again");
        for i in 0..99 { write(&mut c, &format!("n{i}"), "Edit", true); } assert_eq!((c.file_calls.len(), c.file_calls.last().unwrap().id.as_str()), (FILE_CALLS, "n98"));
    }

    /// A call the user is asked about hasn't run, nor have those behind it in the message; a subagent's prompt, and one that names no call, says nothing.
    #[test]
    fn file_calls_are_held_while_the_user_is_asked() {
        let ev = |e: Value| json!({ "type": "stream_event", "parent_tool_use_id": null, "event": e });
        let start = |c: &mut Chat, calls: &[(&str, &str)]| {
            c.on_message(&ev(json!({ "type": "message_start", "message": {} })), false);
            for (id, name) in calls { c.on_message(&ev(json!({ "type": "content_block_start", "content_block": { "type": "tool_use", "id": id, "name": name } })), false); c.on_message(&ev(json!({ "type": "content_block_stop" })), false); }
        };
        let held = |c: &Chat| c.file_calls.iter().filter(|c| c.held).map(|c| c.id.clone()).collect::<Vec<_>>().join(" ");
        let mut c = blank(); start(&mut c, &[("e1", "Edit"), ("b", "Bash"), ("e2", "Write"), ("e3", "Edit")]); assert_eq!(held(&c), "e2 e3", "behind a call without a result");
        c.on_message(&ask("r0", Some("of-a-subagent")), false); c.on_message(&ask("r1", None), false); assert_eq!(held(&c), "e2 e3");
        c.on_message(&ask("r2", Some("e1")), false); assert_eq!(held(&c), "e1 e2 e3");
        c.on_message(&json!({ "type": "control_cancel_request", "request_id": "r2" }), false); assert_eq!(held(&c), "e2 e3"); c.on_message(&result_for("e1"), false);
        // Another tool's prompt.
        c.on_message(&ask("r3", Some("b")), false); assert_eq!(held(&c), "e2 e3"); c.on_message(&result_for("b"), false); assert_eq!(held(&c), "e3");
        c.on_message(&ask("r4", Some("e2")), false); assert_eq!(held(&c), "e2 e3");
        // Still being written while the first one is asked about.
        c.on_message(&ev(json!({ "type": "content_block_start", "content_block": { "type": "tool_use", "id": "e4", "name": "Edit" } })), false); assert_eq!(held(&c), "e2 e3 e4");
        // The user says yes: from then on it may be in the file.
        let (tx, _rx) = std::sync::mpsc::channel(); c.out = Some(tx); c.answer("r4", true, false, None).unwrap(); assert_eq!(held(&c), "e3 e4"); c.on_message(&result_for("e2"), false); assert_eq!(held(&c), "e4");
        c.on_message(&ask("r5", Some("e3")), false); assert_eq!(held(&c), "e3 e4"); c.on_message(&json!({ "type": "result", "is_error": false }), false); assert_eq!(held(&c), "");
        start(&mut c, &[("e5", "Edit")]); c.on_message(&ask("r6", Some("e5")), false); assert_eq!(held(&c), "e5"); c.ended(false, ""); assert_eq!(held(&c), "");
    }

    /// Nobody is asked, but a call before it runs: an edit's turn comes with the results of all calls before it, also of those that write no file.
    #[test]
    fn file_calls_are_held_behind_a_call_that_runs() {
        let mut c = blank(); let held = |c: &Chat| c.file_calls.iter().filter(|c| c.held).map(|c| c.id.clone()).collect::<Vec<_>>().join(" ");
        let begin = |c: &mut Chat, id: &str, name: &str| { c.on_message(&json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "content_block_start", "content_block": { "type": "tool_use", "id": id, "name": name } } }), false); };
        let message = json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": {} } });
        c.on_message(&message, false); begin(&mut c, "b", "Bash"); begin(&mut c, "a", "Agent"); begin(&mut c, "e1", "Edit"); assert_eq!(held(&c), "e1");
        let mut sub = result_for("b"); sub["parent_tool_use_id"] = json!("a"); c.on_message(&sub, false); assert_eq!(held(&c), "e1", "a subagent's result");
        c.on_message(&result_for("a"), false); assert_eq!(held(&c), "e1", "one of the two still runs"); c.on_message(&result_for("b"), false); assert_eq!(held(&c), "");
        // One that begins once those before it are through, and one behind it; then the next message.
        begin(&mut c, "e2", "Write"); assert_eq!(held(&c), "e2"); c.on_message(&result_for("e1"), false); assert_eq!(held(&c), "");
        begin(&mut c, "e3", "Edit"); c.on_message(&message, false); begin(&mut c, "e4", "Edit"); assert_eq!(held(&c), "", "nothing of the message before counts");
    }

    #[test]
    fn window_is_documented_until_the_cli_reports_it() {
        let init = |m: &str| json!({ "type": "system", "subtype": "init", "model": m });
        let start = |m: &str| json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": { "model": m } } });
        let result = |u: Value| json!({ "type": "result", "is_error": false, "modelUsage": u });
        let mut c = blank();
        c.on_message(&init("claude-haiku-4-5-20251001"), false);
        assert_eq!(c.window, Some(200_000), "known in the first turn");
        c.on_message(&result(json!({ "claude-opus-5-6": { "contextWindow": 1_000_000 }, "claude-haiku-4-5-20251001": { "contextWindow": 180_000 } })), false);
        assert_eq!(c.window, Some(180_000), "the main model's, not the subagent's");
        c.on_message(&init("claude-haiku-4-5-20251001"), false);
        c.on_message(&start("claude-haiku-4-5-20251001"), false);
        assert_eq!(c.window, Some(180_000), "the same model keeps what was reported");
        c.on_message(&result(json!({})), false);
        c.on_message(&json!({ "type": "result", "is_error": false }), false);
        assert_eq!(c.window, Some(180_000), "a result without it changes nothing");
        c.on_message(&start("claude-opus-5-6"), false);
        assert_eq!(c.window, None, "switched to a 1M model");
        // The stream names the model without its [1m]: still the long window.
        c.on_message(&init("claude-opus-4-6[1m]"), false);
        c.on_message(&start("claude-opus-4-6"), false);
        assert_eq!(c.window, None);
        c.on_message(&result(json!({ "claude-opus-4-6": { "contextWindow": 200_000 }, "claude-opus-4-6[1m]": { "contextWindow": 1_000_000 } })), false);
        assert_eq!(c.window, Some(1_000_000), "the exact name first");
        // A dated name in the stream is the same model.
        c.on_message(&init("claude-sonnet-4-5[1m]"), false);
        c.on_message(&start("claude-sonnet-4-5-20250929"), false);
        assert_eq!(c.window, None, "no 200k for a [1m] chat");
        c.on_message(&result(json!({ "claude-sonnet-4-5-20250929": { "contextWindow": 1_000_000 } })), false);
        assert_eq!(c.window, Some(1_000_000));
        // Another model picked mid-turn: the running turn keeps its window, the next one gets the new model's.
        let picked = |c: &mut Chat, m: &str| { c.model_reqs.push("m1".into()); c.on_message(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": "m1", "response": { "model": m } } }), false); };
        c.on_message(&start("claude-sonnet-4-5-20250929"), false);
        picked(&mut c, "claude-haiku-4-5");
        c.on_message(&start("claude-sonnet-4-5-20250929"), false);
        assert_eq!(c.window, Some(1_000_000), "still the old model's turn");
        c.on_message(&result(json!({})), false);
        assert_eq!(c.window, Some(200_000), "the turn is over");
        c.on_message(&start("claude-haiku-4-5"), false);
        picked(&mut c, "claude-opus-4-6[1m]");
        c.on_message(&start("claude-opus-4-6"), false);
        assert_eq!(c.window, None, "the stream names the new model: its [1m] counts");
        c.on_message(&result(json!({})), false);
        picked(&mut c, "claude-opus-4-6");
        assert_eq!(c.window, Some(200_000), "picked between turns: at once");
        for (m, w) in [("claude-opus-4-6", Some(200_000)), ("claude-sonnet-4-6", Some(200_000)), ("claude-opus-4-7", None), ("claude-opus-4-8", None), ("claude-haiku-5-5", None), ("claude-sonnet-5", None), ("my-proxy-model", None)] { assert_eq!(documented_window(m), w, "{m}"); }
        assert_eq!((size_limit(250_000, None), size_limit(250_000, Some(1_000_000)), size_limit(250_000, Some(200_000)), size_limit(100_000, Some(200_000))), (250_000, 250_000, 150_000, 100_000));
    }

    #[test]
    fn turn_tokens_count_live_then_reset_next_turn() {
        let mut c = blank();
        let ev = |e: Value| json!({ "type": "stream_event", "parent_tool_use_id": null, "event": e });
        let start = |inp: u64, read: u64| ev(json!({ "type": "message_start", "message": { "usage": { "input_tokens": inp, "cache_read_input_tokens": read, "cache_creation_input_tokens": 0, "output_tokens": 1 } } }));
        c.on_message(&start(10, 5000), false);
        assert_eq!((c.turn_tokens.open, c.turn_tokens.context, c.turn_tokens.output()), (true, 5010, 1));
        c.on_message(&ev(json!({ "type": "content_block_delta", "delta": { "type": "text_delta", "text": "x".repeat(400) } })), false);
        assert_eq!(c.turn_tokens.output(), 100, "guessed from characters while the call streams");
        c.on_message(&ev(json!({ "type": "message_delta", "usage": { "output_tokens": 120 } })), false);
        assert_eq!(c.turn_tokens.output(), 120, "the real count once the call ends");
        // Second call of the same turn: adds up, context moves on.
        c.on_message(&start(3, 5200), false);
        c.on_message(&ev(json!({ "type": "content_block_delta", "delta": { "type": "input_json_delta", "partial_json": "y".repeat(40) } })), false);
        assert_eq!((c.turn_tokens.context, c.turn_tokens.output()), (5203, 130));
        // A subagent's stream is not counted.
        c.on_message(&json!({ "type": "stream_event", "parent_tool_use_id": "t9", "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": "z".repeat(4000) } } }), false);
        assert_eq!(c.turn_tokens.output(), 130);
        c.on_message(&json!({ "type": "result", "subtype": "success", "is_error": false }), false);
        assert!(!c.turn_tokens.open);
        assert_eq!(c.turn_tokens.context, 5203, "the last context stays after the turn");
        c.on_message(&json!({ "type": "system", "subtype": "compact_boundary", "compact_metadata": { "trigger": "manual", "pre_tokens": 5203, "post_tokens": 900 } }), false);
        assert_eq!(c.turn_tokens.context, 900, "/compact: the compacted size");
        c.on_message(&start(1, 6000), false);
        assert_eq!((c.turn_tokens.open, c.turn_tokens.context, c.turn_tokens.output()), (true, 6001, 1), "a new turn starts from zero");
    }

    #[test]
    fn live_view_keeps_the_last_lines() {
        let n = LIVE_LINES + 18;
        let body: Vec<String> = (1..=n).map(|i| format!("line {i}")).collect();
        let t = LiveTool { name: "Write".into(), json: format!("{{\"content\":{}", serde_json::to_string(&body.join("\n")).unwrap().trim_end_matches('"')), ..Default::default() };
        let v = t.view().unwrap();
        assert_eq!((v.first, v.lines, v.code.lines().count()), (n - LIVE_LINES + 1, n, LIVE_LINES));
        assert!(v.code.ends_with(&format!("line {n}")));
    }

    #[test]
    fn live_edit_shows_the_old_text_before_the_new_starts() {
        let t = LiveTool { name: "Edit".into(), json: r#"{"file_path":"a.rs","old_string":"let x = 1;\nlet y"#.into(), ..Default::default() };
        let v = t.view().expect("an Edit is shown while its old text streams");
        assert_eq!((v.code.as_str(), v.old.as_deref(), v.path.as_deref()), ("", Some("let x = 1;\nlet y"), Some("a.rs")));
        let t = LiveTool { name: "Edit".into(), json: r#"{"file_path":"a.rs","old_str"#.into(), ..Default::default() };
        assert!(t.view().is_none(), "nothing to show yet");
    }
}
