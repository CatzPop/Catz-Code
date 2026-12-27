// Reading Claude Code transcripts (~/.claude/projects/<dir>/<session>.jsonl): feed, summary, prompts, subagents.
use crate::util::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FeedKind { User, Claude, Tool }

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FeedItem {
    pub kind: FeedKind,
    pub text: String,
    pub ts: f64,
    /// A tool line: the call's id. Your line: the message's id in the log (`uuid`; the one `Chat::write_message` gave it), or several with a
    /// space between (`merged_sends`).
    pub tool_id: Option<String>,
    /// A tool line: it has its result. Your line: sent while Claude was working, so it starts no turn. Claude's: a quick side reply (`Backend::with_asides`).
    pub done: bool,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Summary {
    pub file: PathBuf,
    /// The last one that started a turn: not a message sent into it.
    pub last_user_prompt: Option<String>,
    pub last_activity: Option<String>,
    pub pending_tool: Option<String>,
    pub last_ts: f64,
    pub mtime: f64,
    pub model: Option<String>,
    pub custom_title: Option<String>,
    pub ai_title: Option<String>,
    pub feed: Vec<FeedItem>,
    /// Set when the last thing in the chat is Claude Code's own error note (limit hit, login, server error)
    /// instead of a real reply: (error kind, message). The turn stopped early; it did not finish.
    pub api_error: Option<(String, String)>,
    /// The turn ended on a question for you (an open AskUserQuestion/plan approval, or a last reply ending in "?").
    pub asks_you: bool,
    /// The reply the chat ends on (start and end of it when long); None when the last thing isn't Claude's text.
    pub reply_end: Option<String>,
    /// What the chat itself said its turn ended on: the inside of the closing reply's `<state>` line ("done", "reply: go-ahead to push").
    pub told: Option<String>,
    /// When it said so (0 without a state line). Not `last_ts`: Claude Code writes lines of its own after a turn has ended.
    #[serde(default)]
    pub told_at: f64,
    /// The closing reply of the turn before the last prompt (start and end of it when long): when the last turn only answered a
    /// question typed into the chat, this is the report the reviewer should still see. None when that turn ended on a tool call.
    pub reply_before: Option<String>,
    /// The last turn never got to its end: the transcript stops at a prompt, a tool call or its result, a text Claude meant to go on
    /// after, an interruption, or an API error. False when it finished, and when there is nothing to tell it by.
    #[serde(default)]
    pub cut_off: bool,
}

/// Told to every dashboard chat (`board::note_file`): end each turn with a state line. `split_state` takes it back out of the text.
pub const STATE_NOTE: &str = "This chat runs in a dashboard that shows the user which of their chats need them. End the last message of every turn with one line of its own, as the very last line, in exactly one of these forms (the dashboard reads it and hides it from the user):
<state>done</state>
<state>reply: what you need from the user, at most 8 words</state>
<state>decision: the choice the user has to make, at most 8 words</state>
<state>waiting: what you are waiting on, at most 6 words</state>
Pick by what has to happen next, not by what you did:
- reply: you cannot go on, or the task cannot be completed, until the user does or says something: gives a go-ahead, checks or runs something only they can, gives information. If the user has to act, it is reply (or decision) even when other things are pending too.
- decision: you ask the user to choose between options, or to approve a plan you have not carried out. When you offer options to pick from, it is decision, not reply.
- waiting: the task is not finished and continues without the user: a background command you will be notified about, another chat, a pull request, a review or CI run by someone else. Name the thing.
- done: everything else. The work is finished or the question answered. Notes about what was not tested, optional offers and suggestions are still done.
Write the line on every turn, also after a short answer. Never mention or explain it, and never put it anywhere but the end.";

/// Takes the closing `<state>…</state>` line off a reply: (the text without it, what it says). A line still being typed
/// (no closing tag yet) is cut off as well, so it never flashes in the live draft. Text that only mentions the tag is left alone.
const WRAP: [char; 3] = ['`', '*', '_'];
pub fn split_state(t: &str) -> (&str, Option<&str>) {
    let Some(i) = t.rfind("<state>") else { return (t, None) };
    let rest = &t[i + "<state>".len()..];
    let one_line = |x: &str| x.len() <= 200 && !x.contains('\n');
    match rest.find("</state>") {
        // Wrapped in backticks or bold by habit: still the line.
        Some(j) if rest[j + "</state>".len()..].trim().trim_matches(WRAP).trim().is_empty() && one_line(&rest[..j]) => (t[..i].trim_end_matches(WRAP).trim_end(), Some(rest[..j].trim())),
        None if one_line(rest) && t[..i].trim_end_matches(WRAP).ends_with('\n') => (t[..i].trim_end_matches(WRAP).trim_end(), None),
        _ => (t, None),
    }
}

/// What Claude did in a session, counted over its whole transcript (subagent side-chains excluded).
/// `partial`: more of the transcript is still to be read; the counts are those of the last complete read (zeros before the first), never half ones.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub commands: usize, pub reads: usize, pub edits: usize, pub searches: usize, pub web: usize, pub agents: usize, pub other: usize,
    pub files_read: usize, pub files_changed: usize, pub prompts: usize, pub replies: usize, pub first_ts: f64, pub partial: bool,
    /// Of the prompts, those sent into a running turn: they started none.
    pub mid_turn: usize,
}

/// Tool family from a described tool ("Bash: ls" -> "Bash"), shared by the stats and the UI timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolCat { Command, Read, Edit, Search, Web, Agent, Other }

pub fn tool_cat(text: &str) -> ToolCat {
    match text.split(':').next().unwrap_or("").trim() {
        "Bash" | "PowerShell" | "BashOutput" | "KillShell" | "execute_luau" => ToolCat::Command,
        "Read" | "NotebookRead" | "script_read" => ToolCat::Read,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "multi_edit" => ToolCat::Edit,
        "Grep" | "Glob" | "script_grep" | "script_search" | "search_game_tree" | "ToolSearch" => ToolCat::Search,
        "WebFetch" | "WebSearch" | "http_get" => ToolCat::Web,
        "Agent" | "Task" | "subagent" => ToolCat::Agent,
        _ => ToolCat::Other,
    }
}


/// Running totals for a whole transcript, fed only the bytes appended since last time.
/// `full` = the totals when the whole file was last read; `reading` = `st` is past them but not at the end yet.
#[derive(Default)]
struct StatsAcc { offset: u64, seen: HashSet<String>, shells: crate::changes::Shells, read: HashSet<String>, changed: HashSet<String>, st: Stats, full: Stats, reading: bool, used: Option<std::time::Instant> }

/// The background commands and monitors a chat started that haven't reported back yet, followed through the whole transcript and fed only
/// the bytes appended since last time. (Counted from the summary's 256 KB tail, a job was forgotten as soon as one screenshot came
/// after its start, and the board sent a chat back that was still waiting on it: 2026-12-23.)
#[derive(Default)]
struct BgJobs { offset: u64, /** tool call id -> when it started */ open: HashMap<String, f64>, /** task id (from the start message) -> tool call id */ task: HashMap<String, String>, /** every call that started one: a line written twice opens nothing again */ seen: HashSet<String> }

/// A task whose end was never reported (its notice got lost, the session restarted) stops counting after this.
pub const JOB_STALE_MS: f64 = 2.0 * 3600e3;

impl BgJobs {
    /// Whether a line can say anything about a job: cheap words, so screenshots and the rest are never parsed.
    fn wants(&self, l: &str) -> bool {
        ["run_in_background", "\"Monitor\"", "<task-notification", "\"TaskStop\"", "\"KillShell\"", MOVED].iter().any(|k| l.contains(k)) || self.open.keys().any(|id| l.contains(id.as_str()))
    }

    fn feed_line(&mut self, e: &Value) {
        if e["isSidechain"].as_bool() == Some(true) { return; }
        let (ty, m) = (vstr(e, "type").unwrap_or(""), &e["message"]);
        let blocks = || m["content"].as_array().into_iter().flatten();
        // A finished background task reports back as a <task-notification> naming the tool call that started it: a user
        // message when Claude was idle, a queued command (queue-operation + attachment, no message) when it came mid-turn.
        let mut texts: Vec<&str> = vec![];
        if ty == "user" { texts.extend(m["content"].as_str()); texts.extend(blocks().filter_map(|c| vstr(c, "text"))); }
        if ty == "queue-operation" { texts.extend(vstr(e, "content")); }
        if ty == "attachment" && vstr(&e["attachment"], "type") == Some("queued_command") { texts.extend(vstr(&e["attachment"], "prompt")); }
        for t in texts.into_iter().filter(|t| t.trim_start().starts_with("<task-notification")) {
            for part in t.split("<tool-use-id>").skip(1) { if let Some(id) = part.split("</tool-use-id>").next() { self.open.remove(id.trim()); } }
            // A monitor's notices name only the task. Its events don't end it; a status, or the notice that it expired or ended, does.
            let over = t.contains("<status>") || t.contains("Monitor expired") || t.contains("Monitor ended") || t.contains("Monitor stopped");
            if over { for part in t.split("<task-id>").skip(1) { if let Some(tool) = part.split("</task-id>").next().and_then(|id| self.task.get(id.trim())) { self.open.remove(tool); } } }
        }
        for c in blocks() {
            match (ty, vstr(c, "type")) {
                ("user", Some("tool_result")) => if let Some(id) = vstr(c, "tool_use_id") {
                    // A denied/failed background call never started, so no notification will close it.
                    if c["is_error"].as_bool() == Some(true) { self.open.remove(id); }
                    else if self.open.contains_key(id) { if let Some(task) = bg_task_id(&c["content"]) { self.task.insert(task, id.into()); } }
                    // A command Claude Code moved to the background by itself runs on from here (the chat didn't ask for it, so its call says nothing).
                    else if let Some(task) = moved_task_id(e, &c["content"]) { if self.seen.insert(id.into()) {
                        self.open.insert(id.into(), vstr(e, "timestamp").and_then(parse_iso).unwrap_or(0.0));
                        self.task.insert(task, id.into());
                    } }
                },
                ("assistant", Some("tool_use")) => {
                    let (id, name) = (vstr(c, "id").unwrap_or(""), vstr(c, "name").unwrap_or(""));
                    if (c["input"]["run_in_background"].as_bool() == Some(true) || name == "Monitor") && self.seen.insert(id.into()) { self.open.insert(id.into(), vstr(e, "timestamp").and_then(parse_iso).unwrap_or(0.0)); }
                    if name == "TaskStop" || name == "KillShell" { if let Some(tool) = vstr(&c["input"], "task_id").or(vstr(&c["input"], "shell_id")).and_then(|t| self.task.get(t)) { self.open.remove(tool); } }
                }
                _ => {}
            }
        }
    }

    fn running(&self) -> usize { let now = now_ms(); self.open.values().filter(|&&at| at <= 0.0 || now - at < JOB_STALE_MS).count() }
}

/// How much of a transcript one `stats_step`, `jobs_step`, `prompts_step` or `titles_step` reads: the lock around it is held for one piece, not for a
/// 150 MB file.
pub const STATS_PIECE: u64 = 4 << 20;

/// What the next piece of a transcript held.
enum Piece {
    /// Whole lines, the offset after them, and whether there is more to read now.
    Lines(String, u64, bool),
    /// Nothing whole left: all is read, or a last line is still being written.
    End,
    /// The file can't be read now: not the end, but no reason to ask again at once.
    Unreadable,
}

/// The whole lines in the next `piece` bytes from `offset` (more bytes only for a line longer than that).
fn read_piece(file: &Path, offset: u64, size: u64, piece: u64) -> Piece {
    let mut want = piece.max(1);
    while offset < size {
        let end = offset.saturating_add(want).min(size);
        match read_from(file, offset, end) {
            Some((text, off)) => return Piece::Lines(text, off, end < size),
            None if end < size => want = want.saturating_mul(2), // no whole line in it: one longer than the piece
            None => return if fs::File::open(file).is_err() { Piece::Unreadable } else { Piece::End },
        }
    }
    Piece::End
}

/// A file as `StatsAcc` counts it.
fn file_key(p: &str) -> String { p.to_lowercase().replace('\\', "/") }

impl StatsAcc {
    /// The end is reached: these are the full counts now.
    fn finished(&mut self) -> Stats { self.full = self.st.clone(); self.shown() }
    fn shown(&self) -> Stats { Stats { partial: self.reading, ..self.full.clone() } }

    fn add(&mut self, kind: FeedKind, text: &str, ts: f64, file: Option<&str>) {
        let st = &mut self.st;
        if st.first_ts == 0.0 && ts > 0.0 { st.first_ts = ts; }
        match kind {
            FeedKind::User => st.prompts += 1,
            FeedKind::Claude => st.replies += 1,
            FeedKind::Tool => match tool_cat(text) {
                ToolCat::Command => st.commands += 1,
                ToolCat::Read => { st.reads += 1; if let Some(f) = file { self.read.insert(file_key(f)); } }
                ToolCat::Edit => { st.edits += 1; if let Some(f) = file { self.changed.insert(file_key(f)); } }
                ToolCat::Search => st.searches += 1,
                ToolCat::Web => st.web += 1,
                ToolCat::Agent => st.agents += 1,
                ToolCat::Other => st.other += 1,
            },
        }
        st.files_read = self.read.len();
        st.files_changed = self.changed.len();
    }

    fn feed_line(&mut self, e: &Value) {
        if e["isSidechain"].as_bool() == Some(true) { return; }
        let ts = vstr(e, "timestamp").and_then(parse_iso).unwrap_or(0.0);
        let m = &e["message"];
        self.shells.ended(e); // (its files counted when it went to the background; only so it isn't kept)
        if mid_turn(e).is_some() { self.add(FeedKind::User, "", ts, None); self.st.mid_turn += 1; }
        match vstr(e, "type") {
            Some("user") => {
                if let Some(c) = m["content"].as_str() { if !is_noise(c) { self.add(FeedKind::User, "", ts, None); } }
                let arr = m["content"].as_array();
                let mut counted = false;
                for c in arr.into_iter().flatten() {
                    // The files a shell command changed count too: here those its own log line has, in `stats_step` the rest.
                    for f in self.shells.result(e, c).into_iter().flat_map(|r| r.files) { self.changed.insert(file_key(&f.path)); self.st.files_changed = self.changed.len(); }
                    if vstr(c, "type") == Some("text") && !is_noise(vstr(c, "text").unwrap_or("")) { self.add(FeedKind::User, "", ts, None); counted = true; }
                }
                // An image-only message is still a message from you.
                if !counted && arr.into_iter().flatten().any(|c| vstr(c, "type") == Some("image")) { self.add(FeedKind::User, "", ts, None); }
            }
            Some("assistant") => {
                let mid = vstr(m, "id").unwrap_or("");
                for c in m["content"].as_array().into_iter().flatten() {
                    match vstr(c, "type") {
                        Some("tool_use") => {
                            let id = vstr(c, "id").unwrap_or("");
                            if !id.is_empty() && !self.seen.insert(id.to_string()) { continue; }
                            self.shells.call(e, c);
                            let d = describe_tool(vstr(c, "name").unwrap_or("?"), &c["input"]);
                            // Which file it touched (Roblox Studio tools call it target_file).
                            let file = ["file_path", "notebook_path", "target_file", "path"].iter().find_map(|k| vstr(&c["input"], k)).filter(|f| !f.is_empty());
                            self.add(FeedKind::Tool, &d, ts, file);
                        }
                        Some("text") if !vstr(c, "text").unwrap_or("").trim().is_empty() => {
                            if self.seen.insert(format!("{mid}:t{}", vstr(c, "text").unwrap_or("").chars().take(40).collect::<String>())) { self.add(FeedKind::Claude, "", ts, None); }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Prompts {
    offset: u64,
    pub count: usize,
    pub first: Vec<String>,
    pub last: Vec<String>,
    pub ai_title: Option<String>,
    pub custom_title: Option<String>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Subagent {
    pub id: String,
    pub description: String,
    pub agent_type: Option<String>,
    pub background: bool,
    pub state: &'static str, // running | quiet | done | stopped
    pub mtime: f64,
    pub model: Option<String>,
    pub last_activity: Option<String>,
}

/// A transcript's custom + AI title so far and the byte read up to (`Transcripts::titles`). Saved by size so a start reads only
/// what was appended: reading every kept chat's whole transcript again cost GBs of disk after each reboot.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct TitleScan { o: u64, #[serde(default, skip_serializing_if = "Option::is_none")] c: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] a: Option<String>,
    /// More was there after the last piece: `c` and `a` may be old ones.
    #[serde(skip)] half: bool }

/// The saved title scans: `<data>/title-scan.json`.
pub fn title_scan_file() -> PathBuf { data_dir().join("title-scan.json") }

/// The saved list summaries: `<data>/summary-scan.json`. Without it a start read and parsed a 256 KB tail of every listed
/// transcript (~1000: 2 s warm, 9 s after a reboot).
pub fn summary_scan_file() -> PathBuf { data_dir().join("summary-scan.json") }

/// The summary limits the list asks for (`summarize_ttl(id, 8, 900, ..)`): only these are saved, never the open chat's big ones.
const LIST_KEY: usize = 8 * 100_000 + 900;

/// The code that wrote saved summaries, as a hash of the two source files that make them (this one and `util.rs`): changed code may read
/// transcripts differently, so it starts over. Any other build keeps them (an exe stamp threw them away on every update).
fn build_stamp() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| format!("src-{SRC_HASH:016x}"))
}
/// FNV-1a over both sources, worked out by the compiler (the text itself isn't in the exe).
#[allow(long_running_const_eval)]
const SRC_HASH: u64 = src_hash(include_bytes!("util.rs"), src_hash(include_bytes!("transcript.rs"), 0xcbf2_9ce4_8422_2325));
const fn src_hash(b: &[u8], mut h: u64) -> u64 {
    let mut i = 0;
    while i < b.len() { h = (h ^ b[i] as u64).wrapping_mul(0x0100_0000_01b3); i += 1; }
    h
}

#[derive(serde::Deserialize)]
struct SummaryScanIn { stamp: String, s: HashMap<String, (u64, f64, Summary)> }
#[derive(serde::Serialize)]
struct SummaryScanOut<'a> { stamp: &'a str, s: HashMap<&'a str, (u64, f64, &'a Summary)> }

/// The list summaries to save, taken under the lock; `bytes` serializes them outside it.
pub struct SummarySave { pub path: PathBuf, stamp: String, items: Vec<(String, u64, f64, Arc<Summary>)> }
impl SummarySave {
    pub fn bytes(&self) -> Option<Vec<u8>> {
        let s = self.items.iter().map(|(id, size, mt, v)| (id.as_str(), (*size, *mt, &**v))).collect();
        serde_json::to_vec(&SummaryScanOut { stamp: &self.stamp, s }).ok()
    }
}

#[derive(Default)]
pub struct Transcripts {
    /// Where the title scans are saved (None = memory only: tests, and nothing given). Read on the first `titles` call.
    title_store: Option<PathBuf>,
    title_scan: HashMap<PathBuf, TitleScan>,
    /// (loaded, changed since the last save, last save).
    title_state: (bool, bool, Option<std::time::Instant>),
    paths: HashMap<String, PathBuf>,
    /// (size, mtime, summary, last asked for), by (session, limits).
    summaries: HashMap<(String, usize), (u64, f64, Arc<Summary>, std::time::Instant)>,
    /// Where the list's summaries (`LIST_KEY`) are saved (None = memory only). Read on the first `summarize_ttl` call.
    sum_store: Option<PathBuf>,
    /// (loaded, changed since the last save, last save).
    sum_state: (bool, bool, Option<std::time::Instant>),
    prompts: HashMap<PathBuf, Prompts>,
    sub_tails: HashMap<PathBuf, (f64, Option<String>, Option<String>)>,
    stats: HashMap<PathBuf, StatsAcc>,
    jobs: HashMap<PathBuf, BgJobs>,
    /// Last size + mtime seen per file, and when: closed chats' files don't change, so they're looked at less often.
    stat_at: HashMap<PathBuf, (std::time::Instant, u64, f64)>,
}

/// What a note the board puts into a running turn starts with (`backend/board_ops.rs` `early_note`, `cap_note`): nobody typed it.
pub const DASH_NOTE: &str = "Note from the dashboard: ";

fn is_noise(t: &str) -> bool {
    let t = t.trim_start();
    ["<command", "<local-command", "<system-reminder", "<task-notification", "<cross-session", "[Image: source:"].iter().any(|p| t.starts_with(p))
}

/// A message you sent into a running turn: Claude Code logs it as a queued command where the turn took it in, never as a `user` line too. Its content
/// (a text, or blocks) and the id it went out with. None = another line, or a queued command that isn't yours: a task's notice, another chat's
/// message (`isMeta`), the board's note.
pub fn mid_turn(e: &Value) -> Option<(&Value, Option<&str>)> {
    let a = &e["attachment"];
    if vstr(e, "type") != Some("attachment") || vstr(a, "type") != Some("queued_command") || vstr(a, "commandMode") != Some("prompt") || [e, a].iter().any(|x| x["isMeta"].as_bool() == Some(true)) { return None; }
    let c = &a["prompt"];
    let words = |t: &str| !t.trim().is_empty() && !is_noise(t) && !t.starts_with(DASH_NOTE);
    let yours = c.as_str().is_some_and(words) || c.as_array().into_iter().flatten().any(|b| match vstr(b, "type") { Some("text") => vstr(b, "text").is_some_and(words), t => t == Some("image") });
    yours.then(|| (c, vstr(a, "source_uuid")))
}

impl Transcripts {
    /// Every transcript a directory listing just showed (path, size, mtime), so `find` needn't try each project folder for each chat:
    /// ~2,850 chats x 146 folders were seconds of every start. A chat in two folders (a moved project): the newer file, then the bigger one, then the first listed.
    pub fn seed(&mut self, listed: &[(PathBuf, u64, f64)]) {
        let mut best: HashMap<String, &(PathBuf, u64, f64)> = HashMap::with_capacity(listed.len());
        for f in listed {
            let Some(id) = f.0.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
            let e = best.entry(id).or_insert(f);
            if (f.2, f.1) > (e.2, e.1) { *e = f; }
        }
        let now = std::time::Instant::now();
        for (id, f) in best {
            // A path found before stays: the listing can lag behind a file that is being written, `stat` can't.
            if self.paths.contains_key(&id) { continue; }
            self.stat_at.entry(f.0.clone()).or_insert((now, f.1, f.2));
            self.paths.insert(id, f.0.clone());
        }
    }

    pub fn find(&mut self, session_id: &str) -> Option<PathBuf> {
        if let Some(p) = self.paths.get(session_id) { if p.exists() { return Some(p.clone()); } }
        let name = format!("{session_id}.jsonl");
        for d in fs::read_dir(projects_dir()).ok()?.flatten() {
            let f = d.path().join(&name);
            if f.exists() { self.paths.insert(session_id.to_string(), f.clone()); return Some(f); }
        }
        None
    }

    /// Size + mtime of `file`, read again only when the last look is older than `ttl` (zero = always).
    fn stat(&mut self, file: &Path, ttl: std::time::Duration) -> Option<(u64, f64)> {
        // A file written in the last 2 minutes (a chat that just ended) is always looked at.
        if let Some((at, size, mt)) = self.stat_at.get(file) { if !ttl.is_zero() && at.elapsed() < ttl && *mt < now_ms() - 120_000.0 { return Some((*size, *mt)); } }
        let md = fs::metadata(file).ok();
        match md { Some(md) => { let v = (md.len(), mtime_ms(&md)); self.stat_at.insert(file.to_path_buf(), (std::time::Instant::now(), v.0, v.1)); Some(v) } None => { self.stat_at.remove(file); None } }
    }

    /// A session's transcript and its size + mtime (`ttl` as in `stat`); a path that went away is looked up again.
    fn locate(&mut self, session_id: &str, ttl: std::time::Duration) -> Option<(PathBuf, u64, f64)> {
        if let Some(p) = self.paths.get(session_id).cloned() {
            if let Some((size, mt)) = self.stat(&p, ttl) { return Some((p, size, mt)); }
            self.paths.remove(session_id);
        }
        let p = self.find(session_id)?;
        let (size, mt) = self.stat(&p, std::time::Duration::ZERO)?;
        Some((p, size, mt))
    }

    /// Mtime of a session's transcript, looked at again only after `ttl`.
    pub fn mtime_ttl(&mut self, session_id: &str, ttl: std::time::Duration) -> Option<f64> { self.locate(session_id, ttl).map(|x| x.2) }

    /// Summary of a session; `max_items` feed entries with up to `text_limit` chars each. Cached by size+mtime.
    pub fn summarize(&mut self, session_id: &str, max_items: usize, text_limit: usize) -> Option<Arc<Summary>> { self.summarize_ttl(session_id, max_items, text_limit, std::time::Duration::ZERO) }

    /// `summarize` that trusts the last size + mtime for `ttl` (for chats that aren't running).
    pub fn summarize_ttl(&mut self, session_id: &str, max_items: usize, text_limit: usize, ttl: std::time::Duration) -> Option<Arc<Summary>> {
        self.load_summaries();
        let (file, size, mt) = self.locate(session_id, ttl)?;
        let key = (session_id.to_string(), max_items * 100_000 + text_limit);
        let now = std::time::Instant::now();
        // Within a microsecond: a saved mtime may come back from JSON one bit off.
        if let Some((s, m, v, used)) = self.summaries.get_mut(&key) { if *s == size && (*m - mt).abs() < 1e-3 && v.file == file { *used = now; return Some(v.clone()); } }
        let v = Arc::new(summarize_file(&file, max_items, text_limit, mt));
        if key.1 == LIST_KEY { self.sum_state.1 = true; }
        self.summaries.insert(key, (size, mt, v.clone(), now));
        Some(v)
    }

    /// Saves the list summaries in `store` (`summary_scan_file()`), read on the first `summarize_ttl` call.
    pub fn with_summary_store(mut self, store: PathBuf) -> Self { self.sum_store = Some(store); self }

    fn load_summaries(&mut self) {
        if self.sum_state.0 { return; }
        self.sum_state.0 = true;
        let Some(store) = &self.sum_store else { return };
        let Ok(text) = fs::read_to_string(store) else { return };
        match serde_json::from_str::<SummaryScanIn>(text.trim_start_matches('\u{feff}')) {
            Ok(m) if m.stamp == build_stamp() => {
                let now = std::time::Instant::now();
                for (id, (size, mt, v)) in m.s { self.summaries.entry((id, LIST_KEY)).or_insert((size, mt, Arc::new(v), now)); }
            }
            Ok(_) => {} // another build's: read the transcripts again, the next save replaces it
            // Never overwrite a file we couldn't read: move it aside (a torn copy).
            Err(_) if crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) => {}
            Err(_) => { let _ = fs::rename(store, store.with_file_name(format!("summary-scan.bad-{}.json", now_ms() as u64))); }
        }
    }

    /// The list summaries to save, when they changed and the last save is 5 minutes old (the first one at once): running chats
    /// change all the time, and the file is a few MB. Call `bytes` and write outside the lock.
    pub fn summary_scan_save(&mut self) -> Option<SummarySave> {
        let path = self.sum_store.clone()?;
        if !self.sum_state.1 || self.sum_state.2.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(300)) { return None; }
        let items = self.summaries.iter().filter(|(k, _)| k.1 == LIST_KEY).map(|(k, v)| (k.0.clone(), v.0, v.1, v.2.clone())).collect();
        self.sum_state.1 = false;
        self.sum_state.2 = Some(std::time::Instant::now());
        Some(SummarySave { path, stamp: build_stamp().to_string(), items })
    }

    /// Title scans saved in `store` (`title_scan_file()`), read lazily on a backend thread.
    pub fn with_title_store(store: PathBuf) -> Self { Transcripts { title_store: Some(store), ..Default::default() } }

    fn load_title_scan(&mut self) {
        if self.title_state.0 { return; }
        self.title_state.0 = true;
        let Some(store) = &self.title_store else { return };
        let Ok(text) = fs::read_to_string(store) else { return };
        match serde_json::from_str::<HashMap<String, TitleScan>>(text.trim_start_matches('\u{feff}')) {
            Ok(m) => self.title_scan = m.into_iter().map(|(k, v)| (PathBuf::from(k), v)).collect(),
            // Never overwrite a file we couldn't read: move it aside (a newer build's format, or a torn copy).
            Err(_) if crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) => {}
            Err(_) => { let _ = fs::rename(store, store.with_file_name(format!("title-scan.bad-{}.json", now_ms() as u64))); }
        }
    }

    /// The title scans to save, when they changed and the last save is a minute old (the first one at once). Write them outside the lock.
    pub fn title_scan_bytes(&mut self) -> Option<(PathBuf, Vec<u8>)> {
        let store = self.title_store.clone()?;
        if !self.title_state.1 || self.title_state.2.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(60)) { return None; }
        let m: HashMap<String, &TitleScan> = self.title_scan.iter().map(|(k, v)| (k.to_string_lossy().into_owned(), v)).collect();
        let bytes = serde_json::to_vec(&m).ok()?;
        self.title_state.1 = false;
        self.title_state.2 = Some(std::time::Instant::now());
        Some((store, bytes))
    }

    /// (custom title, AI title) of a transcript: the whole file once (then saved), later only new bytes; trusts the last size for `ttl`.
    /// At most `piece` bytes a call, like `stats_step`; also returns whether to call again now. No titles until the end is reached.
    pub fn titles_step(&mut self, file: &Path, ttl: std::time::Duration, piece: u64) -> ((Option<String>, Option<String>), bool) {
        self.load_title_scan();
        let Some((size, _)) = self.stat(file, ttl) else { return ((None, None), false) };
        let r = self.title_scan.entry(file.to_path_buf()).or_default();
        let mut changed = false;
        if size < r.o { *r = TitleScan::default(); changed = true; } // rewritten
        let mut more = false;
        match read_piece(file, r.o, size, piece) {
            Piece::Lines(text, off, m) => {
                for l in text.split('\n') {
                    if !l.contains("-title\"") { continue; }
                    let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
                    match vstr(&e, "type") {
                        Some("ai-title") => if let Some(t) = vstr(&e, "aiTitle") { r.a = Some(t.into()); },
                        Some("custom-title") => if let Some(t) = vstr(&e, "customTitle") { r.c = Some(t.into()); },
                        _ => {}
                    }
                }
                (r.o, r.half, more, changed) = (off, m, m, true);
            }
            Piece::End => r.half = false,
            Piece::Unreadable => {} // what was known at the last end still counts, a half read doesn't
        }
        let out = if r.half { (None, None) } else { (r.c.clone(), r.a.clone()) };
        if changed { self.title_state.1 = true; }
        (out, more)
    }

    /// `titles_step` to the end.
    #[cfg(test)]
    fn titles(&mut self, file: &Path, ttl: std::time::Duration) -> (Option<String>, Option<String>) { loop { let (t, more) = self.titles_step(file, ttl, STATS_PIECE); if !more { return t; } } }

    /// Every prompt you typed in a session; reads the whole file once, then only new bytes: at most `piece` of them a call, like
    /// `stats_step`. (None, true) = call again now for the next piece; (None, false) = it can't be read now.
    pub fn prompts_step(&mut self, file: &Path, piece: u64) -> (Option<Prompts>, bool) {
        let r = self.prompts.entry(file.to_path_buf()).or_default();
        let Ok(size) = fs::metadata(file).map(|m| m.len()) else { return (None, false) };
        if size < r.offset { *r = Prompts::default(); } // rewritten
        let (text, off, more) = match read_piece(file, r.offset, size, piece) {
            Piece::Lines(text, off, more) => (text, off, more),
            Piece::End => return (Some(r.clone()), false),
            Piece::Unreadable => return (None, false),
        };
        for l in text.split('\n') {
            if !l.contains("\"type\":\"user\"") && !l.contains("-title\"") && !l.contains("\"queued_command\"") { continue; }
            let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
            let ty = vstr(&e, "type").unwrap_or("");
            if ty == "ai-title" { if let Some(t) = vstr(&e, "aiTitle") { r.ai_title = Some(t.into()); } }
            if ty == "custom-title" { if let Some(t) = vstr(&e, "customTitle") { r.custom_title = Some(t.into()); } }
            let mid = mid_turn(&e);
            if (ty != "user" && mid.is_none()) || e["isSidechain"].as_bool() == Some(true) || e["isMeta"].as_bool() == Some(true) { continue; }
            let c = mid.map_or(&e["message"]["content"], |m| m.0);
            let texts: Vec<&str> = if let Some(s) = c.as_str() { vec![s] } else if let Some(a) = c.as_array() {
                a.iter().filter(|b| vstr(b, "type") == Some("text")).filter_map(|b| vstr(b, "text")).collect()
            } else { vec![] };
            for t in texts {
                if t.trim().is_empty() || is_noise(t) { continue; }
                r.count += 1;
                if r.first.len() < 2 { r.first.push(clip(t, 350)); }
                r.last.push(clip(t, 350));
                if r.last.len() > 6 { r.last.remove(0); }
            }
        }
        r.offset = off;
        if more { (None, true) } else { (Some(r.clone()), false) }
    }

    /// `prompts_step` to the end.
    #[cfg(test)]
    fn prompts(&mut self, file: &Path) -> Prompts { loop { let (p, more) = self.prompts_step(file, STATS_PIECE); if !more { return p.unwrap(); } } }

    pub fn subagents(&mut self, session_id: &str, session_live: bool, detail: bool) -> Vec<Subagent> {
        let Some(file) = self.find(session_id) else { return vec![] };
        let dir = file.with_extension("").join("subagents");
        let Ok(rd) = fs::read_dir(&dir) else { return vec![] };
        let now = now_ms();
        let mut out: Vec<(Subagent, PathBuf)> = vec![];
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(".meta.json") else { continue };
            let Some(meta) = read_json(&ent.path()) else { continue };
            let jf = dir.join(format!("{stem}.jsonl"));
            let mtime = fs::metadata(&jf).map(|m| mtime_ms(&m)).unwrap_or(0.0);
            let state = if meta["finished"].as_bool() == Some(true) { "done" } else if !session_live { "stopped" } else if now - mtime < 180_000.0 { "running" } else { "quiet" };
            out.push((Subagent {
                id: stem.trim_start_matches("agent-").to_string(),
                description: vstr(&meta, "description").or(vstr(&meta, "agentType")).unwrap_or("Subagent").to_string(),
                agent_type: vstr(&meta, "agentType").map(Into::into),
                background: vstr(&meta, "requestShape") == Some("background"),
                state, mtime, model: vstr(&meta, "model").map(Into::into), last_activity: None,
            }, jf));
        }
        out.sort_by(|a, b| ((a.0.state != "running") as u8).cmp(&((b.0.state != "running") as u8)).then(b.0.mtime.partial_cmp(&a.0.mtime).unwrap_or(std::cmp::Ordering::Equal)));
        out.truncate(30);
        let mut list = Vec::with_capacity(out.len());
        for (i, (mut a, jf)) in out.into_iter().enumerate() {
            if detail && (i < 12 || a.state == "running") {
                let hit = match self.sub_tails.get(&jf) {
                    Some(h) if h.0 == a.mtime => h.clone(),
                    _ => {
                        let (mut lm, mut last) = (None, None);
                        for e in read_tail(&jf, 512 * 1024) {
                            if vstr(&e, "type") != Some("assistant") { continue; }
                            let m = &e["message"];
                            if let Some(md) = vstr(m, "model") { if md != "<synthetic>" { lm = Some(md.to_string()); } }
                            for c in m["content"].as_array().into_iter().flatten() {
                                match vstr(c, "type") {
                                    Some("tool_use") => last = Some(describe_tool(vstr(c, "name").unwrap_or("?"), &c["input"])),
                                    Some("text") => if let Some(t) = vstr(c, "text") { if !t.trim().is_empty() { last = Some(clip(t, 160)); } },
                                    _ => {}
                                }
                            }
                        }
                        let h = (a.mtime, lm, last);
                        self.sub_tails.insert(jf.clone(), h.clone());
                        h
                    }
                };
                if hit.1.is_some() { a.model = hit.1; }
                a.last_activity = hit.2.map(|s| clip(&s, 160));
            }
            list.push(a);
        }
        list
    }

    /// What Claude did over the whole session (for the chat HUD). Reads the file once, then only new bytes: at most `piece` of them a call
    /// (more only for a line longer than that). Returns the counts and whether to call again now for the next piece; until the end is
    /// reached the counts are `partial`. `shell` = the files the chat's shell commands changed (full paths, `code::Parser::touched`): the log
    /// line has only some of them, disk and commits the rest; each file counts once.
    pub fn stats_step(&mut self, session_id: &str, piece: u64, shell: &[String]) -> (Stats, bool) {
        let (mut st, more) = self.stats_read(session_id, piece);
        if !st.partial && !shell.is_empty() {
            let had = self.paths.get(session_id).and_then(|f| self.stats.get(f)).map(|a| &a.changed);
            let new: HashSet<String> = shell.iter().map(|p| file_key(p)).filter(|p| !had.is_some_and(|h| h.contains(p))).collect();
            st.files_changed += new.len();
        }
        (st, more)
    }

    fn stats_read(&mut self, session_id: &str, piece: u64) -> (Stats, bool) {
        let Some(file) = self.find(session_id) else { return (Stats::default(), false) };
        let acc = self.stats.entry(file.clone()).or_default();
        acc.used = Some(std::time::Instant::now());
        let Ok(size) = fs::metadata(&file).map(|m| m.len()) else { return (acc.shown(), false) };
        if size < acc.offset { *acc = StatsAcc { used: acc.used, ..Default::default() }; } // rewritten
        acc.reading = false;
        match read_piece(&file, acc.offset, size, piece) {
            Piece::Lines(text, off, more) => {
                for l in text.split('\n') { if let Ok(v) = serde_json::from_str::<Value>(l) { acc.feed_line(&v); } }
                (acc.offset, acc.reading) = (off, more);
            }
            Piece::End => {}
            Piece::Unreadable => { acc.reading = true; return (acc.shown(), false); }
        }
        if acc.reading { (acc.shown(), true) } else { (acc.finished(), false) }
    }

    /// `stats_step` to the end.
    #[cfg(test)]
    fn stats(&mut self, session_id: &str) -> Stats { loop { let (s, more) = self.stats_step(session_id, STATS_PIECE, &[]); if !more { return s; } } }

    /// How many background jobs a session still has running (`BgJobs`), and whether to call again now for the next piece, like
    /// `stats_step`: until then the count is a half one. Counted as of the list's summary (when there is one), so the two agree: a job
    /// that reports back just after it isn't taken for a chat that says "waiting" with nothing running.
    pub fn jobs_step(&mut self, session_id: &str, piece: u64) -> (usize, bool) {
        let Some(file) = self.find(session_id) else { return (0, false) };
        let known = self.summaries.get(&(session_id.to_string(), LIST_KEY)).filter(|x| x.2.file == file).map(|x| x.0);
        let Some(size) = known.or_else(|| fs::metadata(&file).ok().map(|m| m.len())) else { return (0, false) };
        let j = self.jobs.entry(file.clone()).or_default();
        if size < j.offset { *j = BgJobs::default(); } // rewritten
        let mut more = false;
        if let Piece::Lines(text, off, m) = read_piece(&file, j.offset, size, piece) {
            for l in text.split('\n') { if j.wants(l) { if let Ok(e) = serde_json::from_str::<Value>(l) { j.feed_line(&e); } } }
            (j.offset, more) = (off, m);
        }
        (j.running(), more)
    }

    /// Drop caches for transcripts we no longer look at (keeps a long-running app small).
    /// `keep` = sessions whose summaries stay; `listed` = every session still listed (or open): the per-file caches
    /// (paths, prompts, stats, stat times, subagent tails) of any other session are dropped so a long run stays small.
    /// `open` = chats open in a pane: everything of theirs stays. Of other chats, the large feed summaries (a closed pane's, the
    /// phone's) and the whole-session stats go once nobody asked for them a while; asked again, they are read again.
    pub fn trim(&mut self, keep: &HashSet<String>, listed: &HashSet<String>, open: &HashSet<String>) {
        const BIG_IDLE: std::time::Duration = std::time::Duration::from_secs(120);
        const STATS_IDLE: std::time::Duration = std::time::Duration::from_secs(600);
        self.summaries.retain(|k, v| keep.contains(&k.0) && (k.1 % 100_000 <= 900 || open.contains(&k.0) || v.3.elapsed() < BIG_IDLE));
        self.paths.retain(|k, _| listed.contains(k));
        let files: HashSet<&PathBuf> = self.paths.values().collect();
        let open_files: HashSet<&PathBuf> = open.iter().filter_map(|id| self.paths.get(id)).collect();
        let sub_dirs: HashSet<PathBuf> = files.iter().map(|f| f.with_extension("").join("subagents")).collect();
        self.prompts.retain(|f, _| files.contains(f));
        // Saved title scans go only once loaded (a first pass that never asked for titles drops nothing).
        if self.title_state.0 { self.title_scan.retain(|f, _| files.contains(f)); }
        self.stats.retain(|f, a| files.contains(f) && (open_files.contains(f) || a.used.is_none_or(|u| u.elapsed() < STATS_IDLE)));
        self.jobs.retain(|f, _| files.contains(f));
        self.stat_at.retain(|f, _| files.contains(f));
        self.sub_tails.retain(|jf, _| jf.parent().is_some_and(|p| sub_dirs.contains(p)));
    }
}

const TAIL_BYTES: u64 = 256 * 1024;

/// Messages still waiting when a turn ended, which Claude Code (2.1.354) logs as one line: their blocks in a row, the last one's id as `uuid`
/// and the others' in `mergedSendUuids`, in order. Each message is its pictures, then its words: (ids, pictures, words) per message, or all of
/// them as one when the blocks don't say whose they are (a picture without words, then a message without a picture).
/// Text Claude Code put in is left out. None = not such a line, or one with a tool's result or nothing of yours in it.
fn merged_sends(e: &Value) -> Option<Vec<(String, usize, String)>> {
    let mut ids: Vec<&str> = e["mergedSendUuids"].as_array().filter(|a| !a.is_empty())?.iter().filter_map(|v| v.as_str()).collect();
    ids.push(vstr(e, "uuid")?);
    let mut rows: Vec<(usize, &str)> = vec![];
    let mut imgs = 0;
    for b in e["message"]["content"].as_array()? {
        match vstr(b, "type") {
            Some("image") => imgs += 1,
            Some("text") => { let t = vstr(b, "text").unwrap_or(""); if !is_noise(t) { rows.push((std::mem::take(&mut imgs), t)); } }
            Some("tool_result") => return None,
            _ => {}
        }
    }
    if imgs > 0 { rows.push((imgs, "")); }
    if rows.is_empty() { return None; }
    if rows.len() == ids.len() { return Some(ids.iter().zip(rows).map(|(id, (n, t))| (id.to_string(), n, t.trim().to_string())).collect()); }
    let words = rows.iter().map(|r| r.1.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
    Some(vec![(ids.join(" "), rows.iter().map(|r| r.0).sum(), words)])
}

fn summarize_file(file: &Path, max_items: usize, text_limit: usize, mtime: f64) -> Summary {
    let full = text_limit > 900;
    // The open chat reads more: screenshots in a transcript are huge lines that would leave only a few steps in 256 KB.
    const FULL_TAIL: u64 = 3 * 1024 * 1024;
    let mut entries = read_tail(file, if full { FULL_TAIL } else { TAIL_BYTES });
    let mut pinned = false;
    // A long session's tail no longer reaches the start: pin your original prompt on top.
    if full && fs::metadata(file).map(|m| m.len() > FULL_TAIL + 512 * 1024).unwrap_or(false) {
        let first = read_head(file, 256 * 1024).into_iter().find(|e| {
            vstr(e, "type") == Some("user") && e["isSidechain"].as_bool() != Some(true) && e["isMeta"].as_bool() != Some(true)
                && match &e["message"]["content"] {
                    Value::String(c) => !is_noise(c),
                    Value::Array(a) => a.iter().any(|c| vstr(c, "type") == Some("text") && !is_noise(vstr(c, "text").unwrap_or(""))),
                    _ => false,
                }
        });
        if let Some(e) = first { entries.insert(0, e); pinned = true; }
    }
    let mut feed: Vec<FeedItem> = vec![];
    let mut tool_uses: Vec<(String, String)> = vec![];
    let mut results: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut ask_tools: HashSet<String> = HashSet::new();
    let mut mids: HashSet<usize> = HashSet::new(); // your lines sent mid-turn, by their place in `feed`
    let mut s = Summary { file: file.to_path_buf(), mtime, ..Default::default() };
    let mut last_ts = None;
    let mut last_text: Option<&str> = None;
    let mut text_ts = 0.0; // when `last_text` was written
    let mut before: Option<&str> = None; // the closing reply of the turn before the last prompt
    for e in &entries {
        let ts = vstr(e, "timestamp").and_then(parse_iso);
        if ts.is_some() { last_ts = ts; }
        let ts = ts.unwrap_or(0.0);
        if e["isSidechain"].as_bool() == Some(true) { continue; }
        let ty = vstr(e, "type").unwrap_or("");
        if ty == "custom-title" { if let Some(t) = vstr(e, "customTitle") { s.custom_title = Some(t.into()); } }
        if ty == "ai-title" { if let Some(t) = vstr(e, "aiTitle") { s.ai_title = Some(t.into()); } }
        let m = &e["message"];
        let mid = mid_turn(e);
        if m.is_null() && mid.is_none() { continue; }
        // isMeta = text Claude Code injected (skill bodies, hook context), not something you typed.
        if mid.is_some() || (ty == "user" && e["isMeta"].as_bool() != Some(true)) {
            let (content, uuid) = mid.unwrap_or_else(|| (&m["content"], vstr(e, "uuid")));
            let (from, asked) = (feed.len(), s.last_user_prompt.clone());
            // A compaction's summary is no prompt: the turn is as far as it was before it.
            let prompt = e["isCompactSummary"].as_bool() != Some(true);
            if let Some(c) = content.as_str() {
                if !is_noise(c) {
                    s.last_user_prompt = Some(clip(c, 300));
                    s.api_error = None; s.cut_off |= prompt; if last_text.is_some() { before = last_text.take(); }
                    feed.push(FeedItem { kind: FeedKind::User, text: cut(c, if full { 6000 } else { 600 }), ts, tool_id: uuid.map(Into::into), done: false });
                }
            } else if let Some(rows) = merged_sends(e) {
                for (ids, imgs, words) in rows {
                    let text = crate::attach::feed_text(&words, imgs);
                    s.last_user_prompt = Some(clip(if words.is_empty() { &text } else { &words }, 300));
                    s.api_error = None; s.cut_off |= prompt; if last_text.is_some() { before = last_text.take(); }
                    feed.push(FeedItem { kind: FeedKind::User, text: cut(&text, if full { 6000 } else { 600 }), ts, tool_id: Some(ids), done: false });
                }
            } else if let Some(arr) = content.as_array() {
                // Images you attached are top-level blocks (a tool's screenshots sit inside its tool_result).
                let imgs = arr.iter().filter(|c| vstr(c, "type") == Some("image")).count();
                let mut tag = (imgs > 0).then(|| if imgs == 1 { "[image attached]".to_string() } else { format!("[{imgs} images attached]") });
                for c in arr {
                    match vstr(c, "type") {
                        Some("tool_result") => { s.cut_off = true; if let Some(id) = vstr(c, "tool_use_id") { results.insert(id.into()); } }
                        Some("text") => {
                            let t = vstr(c, "text").unwrap_or("");
                            if !is_noise(t) {
                                s.last_user_prompt = Some(clip(t, 300));
                                s.api_error = None; s.cut_off |= prompt; if last_text.is_some() { before = last_text.take(); }
                                let body = cut(t, if full { 6000 } else { 600 });
                                let text = match tag.take() { Some(g) => format!("{g}

{body}"), None => body };
                                feed.push(FeedItem { kind: FeedKind::User, text, ts, tool_id: uuid.map(Into::into), done: false });
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(g) = tag {
                    s.last_user_prompt = Some(g.clone());
                    s.api_error = None; s.cut_off |= prompt; if last_text.is_some() { before = last_text.take(); }
                    feed.push(FeedItem { kind: FeedKind::User, text: g, ts, tool_id: uuid.map(Into::into), done: false });
                }
            }
            // The turn is still about what it was asked first.
            if mid.is_some() { mids.extend(from..feed.len()); s.last_user_prompt = asked; }
        } else if ty == "assistant" {
            if let Some(md) = vstr(m, "model") { if md != "<synthetic>" { s.model = Some(md.into()); } }
            if e["isApiErrorMessage"].as_bool() == Some(true) {
                let t = m["content"].as_array().into_iter().flatten().find_map(|c| vstr(c, "text")).unwrap_or("");
                s.api_error = Some((vstr(e, "error").unwrap_or("").to_string(), clip(t, 200)));
                s.cut_off = true;
            } else if vstr(m, "model") != Some("<synthetic>") {
                s.api_error = None;
                // `stop_reason` says whether the turn ends with this message; null = the message never completed. A line without one: a text ends it.
                let last = m["content"].as_array().and_then(|a| a.last());
                s.cut_off = match m.get("stop_reason") {
                    Some(Value::String(r)) => matches!(r.as_str(), "tool_use" | "pause_turn" | "max_tokens"),
                    Some(_) => last.and_then(|c| vstr(c, "text")).is_none_or(|t| split_state(t).1.is_none()),
                    None => last.is_none_or(|c| vstr(c, "type") != Some("text")),
                };
            }
            let mid = vstr(m, "id").unwrap_or("");
            for c in m["content"].as_array().into_iter().flatten() {
                let ct = vstr(c, "type").unwrap_or("");
                let key = format!("{}:{}", mid, vstr(c, "id").map(String::from).unwrap_or_else(|| format!("{ct}{}", vstr(c, "text").unwrap_or("").chars().take(40).collect::<String>())));
                if !seen.insert(key) { continue; }
                if ct == "text" {
                    let t = vstr(c, "text").unwrap_or("");
                    if !t.trim().is_empty() {
                        (last_text, text_ts) = (Some(t), ts);
                        let t = split_state(t).0; // its state line is for the dashboard, not the reader
                        if !t.trim().is_empty() { feed.push(FeedItem { kind: FeedKind::Claude, text: if full { cut(t, text_limit) } else { clip(t, text_limit) }, ts, tool_id: None, done: false }); }
                    }
                } else if ct == "tool_use" {
                    let id = vstr(c, "id").unwrap_or("").to_string();
                    let d = describe_tool(vstr(c, "name").unwrap_or("?"), &c["input"]);
                    let name = vstr(c, "name").unwrap_or("");
                    if name == "AskUserQuestion" || name == "ExitPlanMode" { ask_tools.insert(id.clone()); }
                    tool_uses.push((id.clone(), d.clone()));
                    last_text = None;
                    feed.push(FeedItem { kind: FeedKind::Tool, text: d, ts, tool_id: Some(id), done: false });
                }
            }
        }
    }
    for (i, f) in feed.iter_mut().enumerate() { if let Some(id) = &f.tool_id { f.done = results.contains(id); } f.done |= mids.contains(&i); }
    let pending = tool_uses.iter().rev().find(|(id, _)| !results.contains(id));
    s.pending_tool = pending.map(|p| p.1.clone());
    s.last_activity = if let Some(p) = &s.pending_tool { Some(format!("Running {p}")) } else {
        feed.last().map(|f| format!("{}{}", match f.kind { FeedKind::Tool => "Last: ", FeedKind::User => "You: ", FeedKind::Claude => "" }, clip(&f.text, 200)))
    };
    let (last_text, told) = match last_text.map(split_state) { Some((t, told)) => (Some(t).filter(|t| !t.trim().is_empty()), told), None => (None, None) };
    s.told = told.filter(|_| s.api_error.is_none()).map(str::to_string);
    s.told_at = if s.told.is_some() { text_ts } else { 0.0 };
    s.asks_you = tool_uses.iter().any(|(id, _)| ask_tools.contains(id) && !results.contains(id))
        || last_text.is_some_and(|t| t.trim_end().trim_end_matches(['*', '_', ')', '"', '`']).ends_with('?')); // the whole reply: the feed's copy is cut short
    s.reply_end = last_text.filter(|_| s.api_error.is_none()).map(|t| reply_ends(t.trim(), 400, 1600));
    s.reply_before = before.map(|t| split_state(t).0.trim()).filter(|t| !t.is_empty() && s.reply_end.is_some()).map(|t| reply_ends(t, 300, 1300));
    s.last_ts = last_ts.unwrap_or(mtime);
    let n = feed.len();
    let pin = (pinned && n > max_items && max_items > 0).then(|| feed[0].clone());
    s.feed = if max_items == 0 { vec![] } else { feed.split_off(n.saturating_sub(max_items)) };
    if let Some(p) = pin { s.feed.insert(0, p); }
    // Keep "any Claude reply" knowledge even when the feed is trimmed to 0.
    if max_items == 0 && feed.iter().any(|f| f.kind == FeedKind::Claude) {
        if let Some(c) = feed.iter().rev().find(|f| f.kind == FeedKind::Claude) { s.feed.push(c.clone()); }
    }
    s
}

/// A reply as it is being typed, without its state line: also when only the start of the tag has arrived.
pub fn hide_state(t: &str) -> &str {
    let c = split_state(t).0;
    match c.rfind('\n') { Some(i) if !c[i + 1..].is_empty() && "<state>".starts_with(&c[i + 1..]) => c[..i].trim_end(), _ => c }
}

/// The task id in a background start message: "Command running in background with ID: b1. ..." / "Monitor started (task b1, ...".
fn bg_task_id(content: &Value) -> Option<String> {
    let text = result_text(content)?;
    task_id_at(text.split_once("Command running in background with ID:").or(text.split_once("Monitor started (task"))?.1)
}

/// What Claude Code says when it moves a running command to the background by itself, in a line that starts with "Command ": "Command did
/// not complete within its 120s timeout and was moved to the background (ID: b1). ...", "Command was moved to the background (ID: b1) after
/// running for 600s, ..." or "... so that a message that arrived while it was running can reach you; ...". The command's output so far can stand before it.
const MOVED: &str = "was moved to the background (ID: ";

/// The task id when a tool result (`content`, in the transcript line `e`) says its command was moved to the background. Not when a command
/// only printed such a line (a log): Claude Code notes the task of a real one beside the result.
fn moved_task_id(e: &Value, content: &Value) -> Option<String> {
    let own = &e["toolUseResult"];
    if own.is_object() && !own["backgroundTaskId"].is_string() { return None; }
    result_text(content)?.lines().rev().filter(|l| l.starts_with("Command ")).find_map(|l| task_id_at(l.split_once(MOVED)?.1))
}

/// The text of a tool result.
fn result_text(content: &Value) -> Option<String> {
    match content { Value::String(t) => Some(t.clone()), Value::Array(a) => Some(a.iter().filter_map(|c| vstr(c, "text")).collect::<Vec<_>>().join("\n")), _ => None }
}

/// The task id `rest` starts with.
fn task_id_at(rest: &str) -> Option<String> {
    let id: String = rest.trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    (!id.is_empty()).then_some(id)
}

/// A long reply cut to its first `head` and last `tail` characters (how a turn ended is in its last lines).
fn reply_ends(t: &str, head: usize, tail: usize) -> String {
    let n = t.chars().count();
    if n <= head + tail { return t.to_string(); }
    format!("{}
[…]
{}", t.chars().take(head).collect::<String>(), t.chars().skip(n - tail).collect::<String>())
}

/// The last few Claude replies (for title generation) from a summary.
pub fn last_replies(s: &Summary, n: usize) -> Vec<String> {
    s.feed.iter().filter(|f| f.kind == FeedKind::Claude).rev().take(n).map(|f| clip(&f.text, 350)).collect::<Vec<_>>().into_iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sum(rel: &str) -> Option<Summary> {
        let p = projects_dir().join(rel);
        p.exists().then(|| summarize_file(&p, 8, 900, 0.0))
    }
    fn jobs(p: &Path) -> usize { let mut t = Transcripts::default(); t.paths.insert("s".into(), p.into()); t.jobs_step("s", STATS_PIECE).0 }
    /// Real transcripts from this PC (skipped if they've been deleted).
    #[test]
    fn background_task_closes_on_any_notification_shape() {
        let start = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_bg1","name":"Bash","input":{"command":"x","run_in_background":true}}]}}"#;
        let started = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_bg1","content":"Monitor started (task b1, expires in 30m unless the source ends first). You will be notified on each event."}]}}"#;
        let note = r#"<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>toolu_bg1</tool-use-id>\n<status>completed</status>\n</task-notification>"#;
        let ends = [
            ("none", String::new(), 1),
            ("user", format!(r#"{{"type":"user","message":{{"role":"user","content":"{note}"}}}}"#), 0),
            ("queued", format!(r#"{{"type":"queue-operation","operation":"enqueue","content":"{note}"}}"#), 0),
            ("attached", format!(r#"{{"type":"attachment","isSidechain":false,"attachment":{{"type":"queued_command","prompt":"{note}","commandMode":"task-notification"}}}}"#), 0),
            ("denied", r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_bg1","is_error":true,"content":"denied"}]}}"#.to_string(), 0),
            ("other-task", format!(r#"{{"type":"queue-operation","operation":"enqueue","content":"{}"}}"#, note.replace("toolu_bg1", "toolu_bg2")), 1),
            // A monitor's notices carry only its task id: an event leaves it running, its expiry ends it. So does stopping the task.
            ("monitor-event", format!(r#"{started}{nl}{{"type":"user","message":{{"role":"user","content":"<task-notification>\n<task-id>b1</task-id>\n<summary>Monitor event: x</summary>\n<event>line seen</event>\n</task-notification>"}}}}"#, nl = "\n"), 1),
            ("monitor-expired", format!(r#"{started}{nl}{{"type":"queue-operation","operation":"enqueue","content":"<task-notification>\n<task-id>b1</task-id>\n<summary>Monitor event: x</summary>\n<event>[Monitor expired after 30m with no events delivered.]</event>\n</task-notification>"}}"#, nl = "\n"), 0),
            ("task-status", format!(r#"{started}{nl}{{"type":"user","message":{{"role":"user","content":"<task-notification>\n<task-id>b1</task-id>\n<status>completed</status>\n</task-notification>"}}}}"#, nl = "\n"), 0),
            ("stopped", format!(r#"{started}{nl}{{"type":"assistant","message":{{"role":"assistant","content":[{{"type":"tool_use","id":"toolu_stop","name":"TaskStop","input":{{"task_id":"b1"}}}}]}}}}"#, nl = "\n"), 0),
            ("other-monitor", format!(r#"{started}{nl}{{"type":"user","message":{{"role":"user","content":"<task-notification>\n<task-id>b2</task-id>\n<event>[Monitor expired after 30m]</event>\n</task-notification>"}}}}"#, nl = "\n"), 1),
        ];
        for (tag, end, open) in ends {
            let p = std::env::temp_dir().join(format!("catz-transcript-test-{}-{tag}.jsonl", std::process::id()));
            fs::write(&p, format!("{start}\n{end}\n")).unwrap();
            let n = jobs(&p);
            let _ = fs::remove_file(&p);
            assert_eq!(n, open, "{tag}");
        }
        // A task started long ago whose end was never reported no longer counts.
        let p = std::env::temp_dir().join(format!("catz-transcript-test-{}-old.jsonl", std::process::id()));
        fs::write(&p, start.replace(r#""type":"assistant","#, r#""type":"assistant","timestamp":"2026-12-02T06:08:43.543Z","#)).unwrap();
        let n = jobs(&p);
        let _ = fs::remove_file(&p);
        assert_eq!(n, 0, "old");
    }

    /// A command Claude Code moved to the background by itself counts from there on, in each of its wordings, until its end is told.
    #[test]
    fn a_command_moved_to_the_background_is_a_job() {
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_m","name":"Bash","input":{"command":"cargo test"}}]}}"#.to_string();
        let result = |text: &str, own: Value| serde_json::json!({ "type": "user", "toolUseResult": own, "message": { "content": [{ "type": "tool_result", "tool_use_id": "toolu_m", "is_error": false, "content": text }] } }).to_string();
        let own = || serde_json::json!({ "stdout": "", "backgroundTaskId": "bm1" });
        let timeout = "Command did not complete within its 120s timeout and was moved to the background (ID: bm1). Output is being written to: C:\\t\\bm1.output.";
        let moved = result(timeout, own());
        let end = serde_json::json!({ "type": "queue-operation", "operation": "enqueue", "content": "<task-notification>\n<task-id>bm1</task-id>\n<tool-use-id>toolu_m</tool-use-id>\n<status>completed</status>\n</task-notification>" }).to_string();
        let stop = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_s","name":"TaskStop","input":{"task_id":"bm1"}}]}}"#.to_string();
        let blocks = serde_json::json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "toolu_m", "content": [{ "type": "text", "text": "Compiling" }, { "type": "text", "text": timeout }] }] } }).to_string();
        let cases = [
            ("timeout", vec![moved.clone()], 1),
            ("maximum", vec![result("Command was moved to the background (ID: bm1) after running for 600s, the maximum for a foreground command.", own())], 1),
            ("message", vec![result("Command was moved to the background (ID: bm1) so that a message that arrived while it was running can reach you; it was not interrupted.", own())], 1),
            ("after-output", vec![result(&format!("running 9 tests\n\n{timeout}\nSession cwd remains C:\\t"), own())], 1),
            ("no-own-field", vec![result(timeout, Value::Null)], 1),
            ("blocks", vec![blocks], 1),
            ("ended", vec![moved.clone(), end.clone()], 0),
            ("stopped", vec![moved.clone(), stop], 0),
            ("written-twice", vec![moved.clone(), end, moved], 0),
            // A log that is only printed or quoted is no job.
            ("printed", vec![result(timeout, serde_json::json!({ "stdout": timeout }))], 0),
            ("quoted", vec![result(&format!("12: {timeout}"), Value::Null)], 0),
            ("plain", vec![result("test result: ok", own())], 0),
        ];
        for (tag, lines, open) in cases {
            let p = std::env::temp_dir().join(format!("catz-transcript-moved-{}-{tag}.jsonl", std::process::id()));
            fs::write(&p, format!("{call}\n{}\n", lines.join("\n"))).unwrap();
            let n = jobs(&p);
            let _ = fs::remove_file(&p);
            assert_eq!(n, open, "{tag}");
        }
    }

    /// `told_at` is the time of the closing reply, not of a line Claude Code writes after it.
    #[test]
    fn told_at_is_when_the_chat_said_it() {
        let say = |t: &str| format!(r#"{{"type":"assistant","timestamp":"2026-12-02T06:00:00.000Z","message":{{"id":"m1","content":[{{"type":"text","text":"{t}"}}]}}}}"#);
        let after = r#"{"type":"system","subtype":"turn_duration","timestamp":"2026-12-02T06:05:00.000Z"}"#;
        for (tag, text, want) in [("done", r"Built.\n\n<state>done</state>", "2026-12-02T06:00:00.000Z"), ("none", "Built.", "")] {
            let p = std::env::temp_dir().join(format!("catz-transcript-toldat-{}-{tag}.jsonl", std::process::id()));
            fs::write(&p, format!("{}\n{after}\n", say(text))).unwrap();
            let s = summarize_file(&p, 8, 900, 0.0);
            let _ = fs::remove_file(&p);
            assert_eq!((s.told_at, Some(s.last_ts)), (parse_iso(want).unwrap_or(0.0), parse_iso("2026-12-02T06:05:00.000Z")), "{tag}");
        }
    }

    /// A job counts however much was written after its start: its start behind the summary's tail, more than one piece, a line longer than
    /// a piece, a last line still being written. Its end is seen when it comes, and a line written twice doesn't start it again.
    #[test]
    fn a_job_is_followed_past_the_tail_and_in_pieces() {
        use std::io::Write;
        let p = std::env::temp_dir().join(format!("catz-transcript-jobs-{}.jsonl", std::process::id()));
        let start = |n: u32| format!("{{\"type\":\"assistant\",\"message\":{{\"id\":\"m{n}\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"toolu_{n}\",\"name\":\"Bash\",\"input\":{{\"run_in_background\":true}}}}]}}}}\n");
        let end = |n: u32| format!("{{\"type\":\"queue-operation\",\"operation\":\"enqueue\",\"content\":\"<task-notification>\\n<tool-use-id>toolu_{n}</tool-use-id>\\n<status>completed</status>\"}}\n");
        let shot = format!("{{\"type\":\"user\",\"message\":{{\"content\":\"{}\"}}}}\n", "A".repeat(TAIL_BYTES as usize + 1000));
        fs::write(&p, format!("{}{}{shot}{}", start(1), start(2), end(1))).unwrap();
        let mut t = Transcripts::default();
        t.paths.insert("s".into(), p.clone());
        let mut run = |more: &str| {
            write!(fs::OpenOptions::new().append(true).open(&p).unwrap(), "{more}").unwrap();
            for _ in 0..1000 { let (n, more) = t.jobs_step("s", 300); if !more { return n; } }
            panic!("never ends");
        };
        assert_eq!(run(""), 1);
        assert_eq!(run(&start(1)), 1, "a line written twice");
        let e = end(2);
        assert_eq!(run(&e[..40]), 1, "half a line");
        assert_eq!(run(&e[40..]), 0);
        fs::write(&p, start(3)).unwrap();
        assert_eq!(t.jobs_step("s", 300), (1, false), "rewritten: from the start again");
        let _ = fs::remove_file(&p);
        assert_eq!(t.jobs_step("s", 300).1, false);
    }

    #[test]
    fn state_line_is_read_and_hidden() {
        assert_eq!(split_state("All pushed.\n\n<state>done</state>"), ("All pushed.", Some("done")));
        assert_eq!(split_state("Ready.\n<state> reply: go-ahead to push </state>\n"), ("Ready.", Some("reply: go-ahead to push")));
        assert_eq!(split_state("<state>waiting: PR #50</state>"), ("", Some("waiting: PR #50")));
        assert_eq!(split_state("No line here."), ("No line here.", None));
        assert_eq!(split_state("Pushed **it**.\n`<state>done</state>`"), ("Pushed **it**.", Some("done")));
        assert_eq!(split_state("Pushed.\n\n**<state>waiting: CI run</state>**\n"), ("Pushed.", Some("waiting: CI run")));
        assert_eq!(hide_state("Pushed.\n`<state>wai"), "Pushed.");
        // Text that only talks about the tag is left alone; only the closing line counts.
        assert_eq!(split_state("The <state>done</state> line goes last."), ("The <state>done</state> line goes last.", None));
        assert_eq!(split_state("Use <state> for it.\nMore text."), ("Use <state> for it.\nMore text.", None));
        assert_eq!(split_state("a\n<state>done</state>\nb\n<state>reply: x</state>"), ("a\n<state>done</state>\nb", Some("reply: x")));
        // While it is being typed, nothing of it shows.
        for part in ["Done.\n<", "Done.\n<sta", "Done.\n<state>", "Done.\n<state>rep", "Done.\n<state>reply: x</sta", "Done.\n<state>reply: x</state>"] { assert_eq!(hide_state(part), "Done.", "{part:?}"); }
        assert_eq!(hide_state("a < b\nc <"), "a < b\nc <");
        assert_eq!(hide_state("Done.\n<stage"), "Done.\n<stage");
        // In a transcript: the feed and the reply text lose the line, `told` keeps what it said; a tool call or a new prompt after it clears it.
        let say = |t: &str| format!(r#"{{"type":"assistant","message":{{"id":"m{}","role":"assistant","model":"claude","content":[{{"type":"text","text":"{t}"}}]}}}}"#, t.len());
        let tool = r#"{"type":"assistant","message":{"id":"mt","role":"assistant","model":"claude","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"ls"}}]}}"#;
        let cases = [
            ("told", say(r"Pushed the branch.\n\n<state>reply: OK to open the PR</state>"), Some("reply: OK to open the PR"), Some("Pushed the branch."), "Pushed the branch."),
            ("only-line", say("<state>done</state>"), Some("done"), None, ""),
            ("none", say("Pushed the branch."), None, Some("Pushed the branch."), "Pushed the branch."),
            ("then-tool", format!("{}\n{tool}", say(r"Checking.\n<state>done</state>")), None, None, "Checking."),
        ];
        for (tag, body, told, reply, shown) in cases {
            let p = std::env::temp_dir().join(format!("catz-transcript-state-{}-{tag}.jsonl", std::process::id()));
            fs::write(&p, body).unwrap();
            let s = summarize_file(&p, 8, 900, 0.0);
            let _ = fs::remove_file(&p);
            assert_eq!((s.told.as_deref(), s.reply_end.as_deref()), (told, reply), "{tag}");
            assert_eq!(s.feed.iter().filter(|f| f.kind == FeedKind::Claude).map(|f| f.text.as_str()).collect::<Vec<_>>().join("|"), shown, "{tag}");
            assert!(!s.asks_you, "{tag}");
        }
        assert!(!STATE_NOTE.contains("opened or started something"), "an opened game or page made chats say they need the user when they don't");
        assert!(STATE_NOTE.contains("<state>done</state>") && crate::board::system_note().len() > 100);
    }

    /// Spends tokens (three small Haiku calls): `cargo test state_note_live -- --ignored --nocapture` shows whether a chat given the note ends on a state line.
    #[test]
    #[ignore]
    fn state_note_live() {
        let note = std::env::temp_dir().join(format!("catz-state-note-{}.md", std::process::id()));
        fs::write(&note, STATE_NOTE).unwrap();
        // One with a tool, on the default model: the line has to come at the end of the turn, not before the tool call.
        let mut c = crate::util::claude_cmd();
        c.args(["-p", "--tools", "Glob", "--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands", "--no-session-persistence", "--append-system-prompt-file"]).arg(&note).current_dir(std::env::temp_dir());
        let out = crate::util::run_timeout(c, Some("Use the Glob tool to list *.md files in the current folder, then tell me how many there are in one sentence.".to_string()), 120).map(|(_, o, _)| String::from_utf8_lossy(&o).into_owned()).unwrap_or_default();
        let (text, told) = split_state(out.trim());
        println!("-- tool turn: told={told:?}\n   {}", text.replace('\n', " / "));
        for prompt in ["What is 17 * 3? One short sentence.", "I want a logo colour for my app. Offer me exactly two options and ask which one I want. Do nothing else.", "Pretend you just opened pull request #12 and can only continue after a maintainer merges it. Tell me that in one sentence."] {
            let mut c = crate::util::claude_cmd();
            c.args(["-p", "--model", "haiku", "--tools", "", "--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands", "--no-session-persistence", "--append-system-prompt-file"]).arg(&note).current_dir(std::env::temp_dir());
            let out = crate::util::run_timeout(c, Some(prompt.to_string()), 90).map(|(_, o, _)| String::from_utf8_lossy(&o).into_owned()).unwrap_or_default();
            let (text, told) = split_state(out.trim());
            println!("-- told={told:?}\n   {}", text.replace('\n', " / "));
        }
        let _ = fs::remove_file(&note);
    }

    /// Your lines carry the log's id of the message (pictures and asides are matched by it), and never count as a finished tool.
    #[test]
    fn your_lines_carry_the_messages_id() {
        let f = std::env::temp_dir().join(format!("cd-ids-{}.jsonl", std::process::id()));
        let line = |id: &str, content: serde_json::Value| serde_json::json!({ "type": "user", "uuid": id, "timestamp": "2026-01-01T10:00:00.000Z", "message": { "role": "user", "content": content } }).to_string();
        let pic = serde_json::json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "aa" } });
        let text = [line("m1", "hi".into()), line("m2", serde_json::json!([pic])), line("m3", serde_json::json!([pic, { "type": "text", "text": "x".repeat(7000) }]))].join("\n");
        std::fs::write(&f, text + "\n").unwrap();
        let s = summarize_file(&f, 400, 6000, 1.0);
        let _ = std::fs::remove_file(&f);
        assert_eq!(s.feed.iter().map(|x| (x.tool_id.as_deref(), x.done)).collect::<Vec<_>>(), [(Some("m1"), false), (Some("m2"), false), (Some("m3"), false)]);
        assert!(s.feed[2].text.starts_with("[image attached]") && s.feed[2].text.len() < 7000, "cut, and still known by its id");
    }

    #[test]
    fn messages_logged_as_one_line_are_told_apart() {
        let pic = || serde_json::json!({ "type": "image" });
        let say = |t: &str| serde_json::json!({ "type": "text", "text": t });
        let line = |merged: &[&str], content: Vec<Value>| serde_json::json!({ "uuid": "z", "mergedSendUuids": merged, "message": { "content": content } });
        let row = |ids: &str, n: usize, t: &str| (ids.to_string(), n, t.to_string());
        assert_eq!(merged_sends(&line(&["a", "b"], vec![pic(), say("look at this"), pic(), pic(), say("and these"), pic()])), Some(vec![row("a", 1, "look at this"), row("b", 2, "and these"), row("z", 1, "")]));
        // A picture without words, then words without a picture: one row for all.
        assert_eq!(merged_sends(&line(&["a", "b"], vec![pic(), say("look at this"), pic(), say("words only")])), Some(vec![row("a b z", 2, "look at this\n\nwords only")]));
        // What Claude Code put in is nobody's message; a tool's result is left to the usual way.
        let note = "<system-reminder>\nx\n</system-reminder>";
        assert_eq!(merged_sends(&line(&["a"], vec![say(note), pic(), say("one"), say("two")])), Some(vec![row("a", 1, "one"), row("z", 0, "two")]));
        assert_eq!(merged_sends(&line(&["a"], vec![say(note)])), None);
        assert_eq!(merged_sends(&line(&["a"], vec![serde_json::json!({ "type": "tool_result", "tool_use_id": "t" }), say("one"), say("two")])), None);
        assert_eq!(merged_sends(&line(&[], vec![say("hi")])), None);
        assert_eq!(merged_sends(&serde_json::json!({ "uuid": "z", "message": { "content": [say("hi")] } })), None);
    }

    /// The note on what the user changed by hand (`backend/my_edits.rs`) goes in front of a message: no feed, count or prompt list has it.
    #[test]
    fn a_note_in_front_of_a_message_is_not_the_users_words() {
        let f = std::env::temp_dir().join(format!("catz-note-block-{}.jsonl", crate::util::new_uuid()));
        let note = serde_json::json!({ "type": "text", "text": "<system-reminder>\nThe user changed a.rs\n</system-reminder>" });
        let line = |c: Vec<Value>| serde_json::json!({ "type": "user", "uuid": "u", "message": { "role": "user", "content": c } }).to_string();
        fs::write(&f, format!("{}\n{}\n", line(vec![note.clone(), serde_json::json!({ "type": "text", "text": "go on" })]), line(vec![note, serde_json::json!({ "type": "image" }), serde_json::json!({ "type": "text", "text": "look" })]))).unwrap();
        let s = summarize_file(&f, 400, 6000, 1.0);
        assert_eq!(s.feed.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["go on", "[image attached]\n\nlook"]);
        assert_eq!(s.last_user_prompt.as_deref(), Some("look"));
        let p = Transcripts::default().prompts(&f);
        assert_eq!((p.count, p.first), (2, vec!["go on".to_string(), "look".to_string()]));
        let _ = fs::remove_file(&f);
    }

    /// A message sent into a running turn is logged as a queued command: it is your line (marked as one that starts no turn) and counts as a prompt.
    /// Task notices, other chats' messages and the board's own notes come the same way and are nobody's words.
    #[test]
    fn a_message_sent_mid_turn_is_your_line() {
        let f = std::env::temp_dir().join(format!("catz-mid-turn-{}.jsonl", crate::util::new_uuid()));
        let note = serde_json::json!({ "type": "text", "text": "<system-reminder>\nThe user changed a.rs\n</system-reminder>" });
        let say = |t: &str| serde_json::json!({ "type": "text", "text": t });
        let queued = |id: &str, mode: &str, prompt: Value| serde_json::json!({ "type": "attachment", "isSidechain": false, "uuid": format!("line-{id}"), "timestamp": "2026-01-01T10:00:05.000Z",
            "attachment": { "type": "queued_command", "prompt": prompt, "source_uuid": id, "commandMode": mode, "timestamp": "2026-01-01T10:00:05.000Z" } });
        let user = |id: &str, c: Value| serde_json::json!({ "type": "user", "uuid": id, "timestamp": "2026-01-01T10:00:00.000Z", "message": { "role": "user", "content": c } });
        let call = |id: &str| serde_json::json!({ "type": "assistant", "timestamp": "2026-01-01T10:00:01.000Z", "message": { "id": format!("m{id}"), "stop_reason": "tool_use", "content": [{ "type": "tool_use", "id": id, "name": "Bash", "input": { "command": "ls" } }] } });
        let result = |id: &str| user("r", serde_json::json!([{ "type": "tool_result", "tool_use_id": id, "content": "ok" }]));
        let mut peer = queued("p", "prompt", "Another chat says hi".into()); peer["attachment"]["isMeta"] = true.into();
        let mut side = queued("s", "prompt", "in a subagent".into()); side["isSidechain"] = true.into();
        let lines = [user("u1", "fix it".into()), call("t1"), result("t1"),
            queued("q1", "prompt", "how is it going".into()),
            queued("n1", "task-notification", "<task-notification>\n<task-id>b1</task-id>\n</task-notification>".into()),
            queued("n2", "prompt", "<task-notification>\n<task-id>b1</task-id>\n</task-notification>".into()),
            queued("n3", "prompt", format!("{DASH_NOTE}this chat is at 152k tokens").into()), peer, side,
            call("t2"), result("t2"),
            queued("q2", "prompt", serde_json::json!([note, say("and the docs")])),
            queued("q3", "prompt", serde_json::json!([note, { "type": "image" }, say("look")])),
            queued("q4", "prompt", serde_json::json!([{ "type": "image" }])),
            queued("q5", "prompt", serde_json::json!([note]))];
        let write = |n: usize| fs::write(&f, lines[..n].iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        write(lines.len());
        let s = summarize_file(&f, 400, 6000, 1.0);
        let got: Vec<_> = s.feed.iter().filter(|i| i.kind == FeedKind::User).map(|i| (i.text.as_str(), i.tool_id.as_deref().unwrap(), i.done)).collect();
        assert_eq!(got, [("fix it", "u1", false), ("how is it going", "q1", true), ("and the docs", "q2", true), ("[image attached]\n\nlook", "q3", true), ("[image attached]", "q4", true)]);
        assert_eq!(s.feed.iter().position(|i| i.text == "how is it going"), Some(2), "after the step it came in behind");
        assert!(s.cut_off && s.last_user_prompt.as_deref() == Some("fix it"), "what the turn is about");
        let mut t = Transcripts::default();
        let p = t.prompts(&f);
        assert_eq!((p.count, p.last), (4, ["fix it", "how is it going", "and the docs", "look"].map(String::from).to_vec()), "(a picture alone has no words to tell)");
        t.paths.insert("s".into(), f.clone());
        let st = t.stats("s");
        assert_eq!((st.prompts, st.mid_turn), (5, 4));
        // The turn went on after it and ended.
        write(4);
        let end = serde_json::json!({ "type": "assistant", "message": { "id": "e", "stop_reason": "end_turn", "content": [say("Both done.")] } });
        fs::OpenOptions::new().append(true).open(&f).and_then(|mut o| std::io::Write::write_all(&mut o, format!("{end}\n").as_bytes())).unwrap();
        let s = summarize_file(&f, 8, 900, 1.0);
        let _ = fs::remove_file(&f);
        assert!(!s.cut_off && s.last_user_prompt.as_deref() == Some("fix it") && s.reply_end.as_deref() == Some("Both done."));
    }

    #[test]
    fn a_turn_that_was_cut_off_is_told_from_a_finished_one() {
        let user = |t: &str| format!(r#"{{"type":"user","message":{{"role":"user","content":"{t}"}}}}"#);
        let claude = |id: &str, stop: &str, block: &str| format!(r#"{{"type":"assistant","message":{{"id":"{id}","role":"assistant","model":"claude","stop_reason":{stop},"content":[{block}]}}}}"#);
        let text = |id: &str, stop: &str, t: &str| claude(id, stop, &format!(r#"{{"type":"text","text":"{t}"}}"#));
        let call = |id: &str| claude(id, r#""tool_use""#, &format!(r#"{{"type":"tool_use","id":"t{id}","name":"Bash","input":{{"command":"ls"}}}}"#));
        let result = |id: &str| format!(r#"{{"type":"user","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t{id}","content":"ok"}}]}}}}"#);
        let end = r#""end_turn""#;
        let go = user("Do step 1");
        let done = format!("{go}\n{}\n{}\n{}", call("a"), result("a"), text("b", end, "Step done."));
        let error = r#"{"type":"assistant","isApiErrorMessage":true,"error":"rate_limit","message":{"id":"e","role":"assistant","model":"<synthetic>","stop_reason":"stop_sequence","content":[{"type":"text","text":"You've hit your limit"}]}}"#;
        let resumed = r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"Continue from where you left off."}}
{"type":"assistant","message":{"id":"r","role":"assistant","model":"<synthetic>","stop_reason":"stop_sequence","content":[{"type":"text","text":"No response requested."}]}}"#;
        let summary = r#"{"type":"user","isCompactSummary":true,"message":{"role":"user","content":"This session is being continued from a previous conversation"}}"#;
        let cases = [
            ("finished", done.clone(), false),
            ("only-state-line", format!("{go}\n{}", text("b", end, "<state>done</state>")), false),
            ("prompt", go.clone(), true),
            ("tool-running", format!("{go}\n{}", call("a")), true),
            ("tool-result", format!("{go}\n{}\n{}", call("a"), result("a")), true),
            // Text before a tool call that was never written, and text whose message never completed.
            ("text-before-tool", format!("{go}\n{}", text("a", r#""tool_use""#, "Let me look.")), true),
            ("half-a-message", format!("{go}\n{}", text("a", "null", "Found the cause; checking")), true),
            ("thinking", format!("{go}\n{}", claude("a", "null", r#"{"type":"thinking","thinking":"hm"}"#)), true),
            ("interrupted", format!("{go}\n{}\n{}", text("a", "null", "Looking"), user("[Request interrupted by user]")), true),
            ("api-error", format!("{go}\n{}\n{}\n{error}", call("a"), result("a")), true),
            ("next-prompt", format!("{done}\n{}", user("One more thing")), true),
            // A call the first process never answered stays unanswered after the chat was picked up again and finished.
            ("picked-up", format!("{go}\n{}\n{}\n{}", call("a"), user("Carry on with board step 1"), text("b", end, "Step done.")), false),
            ("resumed-only", format!("{go}\n{}\n{resumed}", call("a")), true),
            ("resumed-finished", format!("{done}\n{resumed}"), false),
            // Not a turn of its own: a background task's notice, a slash command, a compaction (by hand after a turn, or in the middle of one).
            ("notice", format!("{done}\n{}", user("<task-notification>\\n<task-id>a</task-id>")), false),
            ("compacted", format!("{done}\n{summary}\n{}\n{}", user("<command-name>/compact</command-name>"), user("<local-command-stdout>Compacted </local-command-stdout>")), false),
            ("compacted-midturn", format!("{go}\n{}\n{}\n{summary}", call("a"), result("a")), true),
            ("subagent", format!(r#"{done}
{{"type":"user","isSidechain":true,"message":{{"role":"user","content":"Look into it"}}}}"#), false),
            // Nothing to tell it by.
            ("empty", String::new(), false),
            ("no-stop-reason", format!(r#"{go}
{{"type":"assistant","message":{{"id":"m","role":"assistant","model":"claude","content":[{{"type":"text","text":"Step done."}}]}}}}"#), false),
        ];
        let mut wrong = vec![];
        for (tag, body, want) in cases {
            let p = std::env::temp_dir().join(format!("catz-transcript-cut-{}-{tag}.jsonl", std::process::id()));
            fs::write(&p, body).unwrap();
            let s = summarize_file(&p, 8, 900, 0.0);
            let _ = fs::remove_file(&p);
            if s.cut_off != want { wrong.push(tag); }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    #[test]
    fn reply_end_is_the_closing_reply_only() {
        let say = |t: &str| format!(r#"{{"type":"assistant","message":{{"id":"m{}","role":"assistant","model":"claude","content":[{{"type":"text","text":"{t}"}}]}}}}"#, t.len());
        let tool = r#"{"type":"assistant","message":{"id":"mt","role":"assistant","model":"claude","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"ls"}}]}}"#;
        let user = r#"{"type":"user","message":{"role":"user","content":"next thing"}}"#;
        let long = "a".repeat(500) + &"b".repeat(3000) + "the end";
        let cases = [
            ("reply", format!("{}\n", say("Pushed. Waiting for your go-ahead.")), Some("Pushed. Waiting for your go-ahead.".to_string())),
            ("then-tool", format!("{}\n{tool}\n", say("Let me look.")), None),
            ("then-user", format!("{}\n{user}\n", say("All done.")), None),
            ("long", format!("{}\n", say(&long)), Some(format!("{}\n[…]\n{}the end", "a".repeat(400), "b".repeat(1593)))),
        ];
        for (tag, body, want) in cases {
            let p = std::env::temp_dir().join(format!("catz-transcript-reply-{}-{tag}.jsonl", std::process::id()));
            fs::write(&p, body).unwrap();
            let s = summarize_file(&p, 8, 900, 0.0);
            let _ = fs::remove_file(&p);
            assert_eq!(s.reply_end, want, "{tag}");
        }
        // A question typed into a finished step's chat: the report before it is kept (without its state line) beside the answer.
        let ask = r#"{"type":"user","message":{"role":"user","content":"Why does it say review?"}}"#;
        let befores = [
            ("asked", format!("{}\n{ask}\n{}\n", say(r"Step done, committed.\n<state>done</state>"), say(r"Waiting on the check.\n<state>waiting: board check</state>")), Some("Step done, committed.")),
            ("tool-ended", format!("{tool}\n{ask}\n{}\n", say("Waiting on the check.")), None),
            ("one-turn", format!("{}\n", say("Step done.")), None),
            ("unanswered", format!("{}\n{ask}\n", say("Step done.")), None),
        ];
        for (tag, body, want) in befores {
            let p = std::env::temp_dir().join(format!("catz-transcript-before-{}-{tag}.jsonl", std::process::id()));
            fs::write(&p, body).unwrap();
            let s = summarize_file(&p, 8, 900, 0.0);
            let _ = fs::remove_file(&p);
            assert_eq!(s.reply_before.as_deref(), want, "{tag}");
        }
        // A long reply that ends on a question still counts as asking (the feed keeps only its start).
        for (tag, text, asks) in [("long-q", "x ".repeat(1500) + "Shall I push it?", true), ("long-done", "x ".repeat(1500) + "Pushed.", false), ("q-then-more", "Shall I push? ".to_string() + &"x ".repeat(1500), false)] {
            let p = std::env::temp_dir().join(format!("catz-transcript-reply-{}-{tag}.jsonl", std::process::id()));
            fs::write(&p, say(&text)).unwrap();
            let s = summarize_file(&p, 8, 900, 0.0);
            let _ = fs::remove_file(&p);
            assert_eq!(s.asks_you, asks, "{tag}");
        }
    }

    /// The list's summaries are saved: a new start (another `Transcripts`) with the file unchanged (same size, mtime) reads none
    /// of it; a changed file, another build's save and the open chat's big summary are read again; an unreadable save is moved aside.
    #[test]
    fn list_summaries_are_saved_and_reused() {
        let dir = std::env::temp_dir().join(format!("catz-summary-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (p, store) = (dir.join("s.jsonl"), dir.join("summary-scan.json"));
        let zero = std::time::Duration::ZERO;
        let line = "{\"type\":\"user\",\"timestamp\":\"2026-12-21T10:00:00.123Z\",\"message\":{\"content\":\"hello there\"}}\n";
        fs::write(&p, line).unwrap();
        let fresh = || { let mut t = Transcripts::default().with_summary_store(store.clone()); t.paths.insert("s".into(), p.clone()); t };
        let mut t = fresh();
        assert_eq!(t.summarize_ttl("s", 8, 900, zero).unwrap().last_user_prompt.as_deref(), Some("hello there"));
        t.summarize("s", 400, 6000);
        let save = t.summary_scan_save().expect("first save at once");
        assert!(t.summary_scan_save().is_none(), "nothing new to save");
        assert_eq!(save.items.len(), 1, "only the list's summary");
        fs::write(&save.path, save.bytes().unwrap()).unwrap();
        // Junk the bytes but keep the size and mtime: the saved summary must come back without reading them.
        let mt = fs::metadata(&p).unwrap().modified().unwrap();
        fs::write(&p, "x".repeat(line.len())).unwrap();
        fs::File::options().write(true).open(&p).unwrap().set_modified(mt).unwrap();
        let mut t = fresh();
        assert_eq!(t.summarize_ttl("s", 8, 900, zero).unwrap().last_user_prompt.as_deref(), Some("hello there"));
        assert_eq!(t.summarize("s", 400, 6000).unwrap().last_user_prompt, None, "the big one isn't saved");
        // Another build's save: read again.
        let other = String::from_utf8(fs::read(&store).unwrap()).unwrap().replacen(build_stamp(), "other-build", 1);
        fs::write(&store, other).unwrap();
        assert_eq!(fresh().summarize_ttl("s", 8, 900, zero).unwrap().last_user_prompt, None);
        // Changed file: read again.
        fs::write(&p, line.replace("hello", "bye")).unwrap();
        assert_eq!(t.summarize_ttl("s", 8, 900, zero).unwrap().last_user_prompt.as_deref(), Some("bye there"));
        // A save it can't read is moved aside.
        fs::write(&store, "not json").unwrap();
        assert_eq!(fresh().summarize_ttl("s", 8, 900, zero).unwrap().last_user_prompt.as_deref(), Some("bye there"));
        assert!(!store.exists() && fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("summary-scan.bad-")));
        let _ = fs::remove_dir_all(&dir);
    }

    /// A listing seeds paths, sizes and mtimes: nothing is searched or stat'ed for them; of two copies the newer wins, then the bigger, then
    /// the first; a path already in use stays.
    #[test]
    fn a_listing_seeds_the_paths() {
        let f = |p: &str, size: u64, mt: f64| (PathBuf::from(p), size, mt);
        let mut t = Transcripts::default();
        t.paths.insert("used".into(), PathBuf::from("X/used.jsonl"));
        t.seed(&[f("A/one.jsonl", 5, 1000.0), f("A/moved.jsonl", 9, 1000.0), f("B/moved.jsonl", 5, 2000.0), f("A/copy.jsonl", 5, 1000.0), f("B/copy.jsonl", 5, 1000.0),
            f("A/grown.jsonl", 5, 1000.0), f("B/grown.jsonl", 6, 1000.0), f("A/used.jsonl", 5, 9000.0)]);
        let at = |t: &Transcripts, id: &str| t.paths[id].to_string_lossy().into_owned();
        assert_eq!(["one", "moved", "copy", "grown", "used"].map(|i| at(&t, i)), ["A/one.jsonl", "B/moved.jsonl", "A/copy.jsonl", "B/grown.jsonl", "X/used.jsonl"]);
        // None of these files exist: the answer can only come from the listing.
        assert_eq!(t.mtime_ttl("moved", std::time::Duration::from_secs(60)), Some(2000.0));
    }

    /// `titles` is saved by size: a new start (another `Transcripts`) reads only what was appended, a rewritten file from the
    /// start, and an unreadable save is moved aside instead of overwritten.
    #[test]
    fn title_scan_is_saved_and_read_incrementally() {
        let dir = std::env::temp_dir().join(format!("catz-title-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (p, store) = (dir.join("s.jsonl"), dir.join("title-scan.json"));
        let zero = std::time::Duration::ZERO;
        fs::write(&p, "{\"type\":\"user\",\"message\":{\"content\":\"hi\"}}\n{\"type\":\"ai-title\",\"aiTitle\":\"Fix it\"}\n").unwrap();
        let mut t = Transcripts::with_title_store(store.clone());
        assert_eq!(t.titles(&p, zero), (None, Some("Fix it".into())));
        let (path, bytes) = t.title_scan_bytes().expect("first save at once");
        assert!(t.title_scan_bytes().is_none(), "nothing new to save");
        fs::write(&path, &bytes).unwrap();
        // A restart: the custom title appended since is read from the saved offset on (the bytes before it are replaced by junk
        // to prove they aren't read again).
        let size = fs::metadata(&p).unwrap().len() as usize;
        let mut f = fs::OpenOptions::new().append(true).open(&p).unwrap();
        use std::io::Write;
        writeln!(f, "{{\"type\":\"custom-title\",\"customTitle\":\"Mine\"}}").unwrap();
        drop(f);
        let mut raw = fs::read(&p).unwrap();
        raw[..size - 1].copy_from_slice(&vec![b'x'; size - 1]);
        fs::write(&p, &raw).unwrap();
        let mut t = Transcripts::with_title_store(store.clone());
        assert_eq!(t.titles(&p, zero), (Some("Mine".into()), Some("Fix it".into())));
        // Rewritten shorter: read again from the start.
        fs::write(&p, "{\"type\":\"ai-title\",\"aiTitle\":\"New\"}\n").unwrap();
        assert_eq!(t.titles(&p, zero), (None, Some("New".into())));
        // A save it can't read is moved aside; the title is read from the transcript.
        fs::write(&store, "not json").unwrap();
        let mut t = Transcripts::with_title_store(store.clone());
        assert_eq!(t.titles(&p, zero), (None, Some("New".into())));
        assert!(!store.exists() && fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("title-scan.bad-")));
        let _ = fs::remove_dir_all(&dir);
    }

    /// `prompts` and `stats` read in pieces, then only what was appended; a half-written last line waits for its newline.
    #[test]
    fn prompts_and_stats_read_incrementally() {
        let p = std::env::temp_dir().join(format!("catz-transcript-prompts-{}.jsonl", std::process::id()));
        let user = |t: &str| format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{t}\"}}}}\n");
        let tool = |id: &str| format!("{{\"type\":\"assistant\",\"message\":{{\"id\":\"m{id}\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"{id}\",\"name\":\"Read\",\"input\":{{\"file_path\":\"C:\\\\a.rs\"}}}}]}}}}\n");
        fs::write(&p, format!("{}{}{}{{\"type\":\"ai-title\",\"aiTitle\":\"Fix it\"}}\n{}{{\"type\":\"user\",\"mess", user("one"), tool("t1"), user("two"), user("three"))).unwrap();
        let mut t = Transcripts::default();
        t.paths.insert("s".into(), p.clone());
        let r = t.prompts(&p);
        assert_eq!((r.count, r.first.clone(), r.last.clone(), r.ai_title.as_deref()), (3, vec!["one".to_string(), "two".into()], vec!["one".to_string(), "two".into(), "three".into()], Some("Fix it")));
        assert_eq!((t.stats("s").prompts, t.stats("s").reads), (3, 1));
        let mut f = fs::OpenOptions::new().append(true).open(&p).unwrap();
        use std::io::Write;
        write!(f, "age\":{{\"role\":\"user\",\"content\":\"four\"}}}}\n{}", tool("t2")).unwrap();
        drop(f);
        let r = t.prompts(&p);
        assert_eq!((r.count, r.last.last().map(String::as_str)), (4, Some("four")));
        assert_eq!((t.stats("s").prompts, t.stats("s").reads), (4, 2));
        // Idle stats and big summaries stay while the chat is open in a pane, and go once it isn't.
        t.summarize("s", 400, 6000);
        let long_ago = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(900)).unwrap();
        t.stats.get_mut(&p).unwrap().used = Some(long_ago);
        for v in t.summaries.values_mut() { v.3 = long_ago; }
        let ids: HashSet<String> = ["s".to_string()].into();
        t.trim(&ids, &ids, &ids);
        assert!(t.stats.contains_key(&p) && t.summaries.len() == 1, "open");
        t.trim(&ids, &ids, &HashSet::new());
        assert!(!t.stats.contains_key(&p) && t.summaries.is_empty(), "closed");
        let _ = fs::remove_file(&p);
    }

    /// The head's "N files": the log's and those disk and commits showed, each once.
    #[test]
    fn stats_count_the_shells_files() {
        let p = std::env::temp_dir().join(format!("catz-transcript-shell-{}.jsonl", std::process::id()));
        fs::write(&p, "{\"type\":\"assistant\",\"message\":{\"id\":\"m\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t\",\"name\":\"Edit\",\"input\":{\"file_path\":\"D:\\\\Proj\\\\a.rs\"}}]}}\n").unwrap();
        let mut t = Transcripts::default();
        t.paths.insert("s".into(), p.clone());
        let mut n = |shell: &[&str]| t.stats_step("s", STATS_PIECE, &shell.iter().map(|s| s.to_string()).collect::<Vec<_>>()).0.files_changed;
        assert_eq!((n(&[]), n(&["d:/proj/A.rs", "D:\\Proj\\b.rs", "D:/Proj/B.rs"]), n(&[])), (1, 2, 1));
        let _ = fs::remove_file(&p);
    }

    /// A background command's files count from its start, and it isn't kept once it is over (or stopped).
    #[test]
    fn stats_let_go_of_background_commands_that_ended() {
        let mut a = StatsAcc::default();
        let feed = |a: &mut StatsAcc, l: &str| a.feed_line(&serde_json::from_str(l).unwrap());
        for id in ["t1", "t2", "t3"] {
            feed(&mut a, &format!(r#"{{"type":"assistant","cwd":"D:\\Proj","message":{{"id":"m","content":[{{"type":"tool_use","id":"{id}","name":"Bash","input":{{"command":"fix a.rs"}}}}]}}}}"#));
            feed(&mut a, &format!(r#"{{"type":"user","toolUseResult":{{"backgroundTaskId":"b","bashEditDiff":{{"changedFiles":["D:\\Proj\\a.rs"]}}}},"message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","content":"x"}}]}}}}"#));
        }
        assert_eq!((a.st.files_changed, a.shells.running()), (1, 3));
        for (id, s) in [("t1", "completed"), ("t2", "killed")] { feed(&mut a, &format!(r#"{{"type":"queue-operation","content":"<task-notification><tool-use-id>{id}</tool-use-id><status>{s}</status></task-notification>"}}"#)); }
        assert_eq!((a.st.files_changed, a.shells.running()), (1, 1));
    }

    /// `stats_step` in small pieces: no half counts on the way, a line longer than a piece is read whole, a half-written last line
    /// and a file that can't be read end the loop, and later only what was appended is read.
    #[test]
    fn stats_are_read_in_pieces() {
        use std::io::Write;
        let p = std::env::temp_dir().join(format!("catz-transcript-pieces-{}.jsonl", std::process::id()));
        let user = |t: &str| format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{t}\"}}}}\n");
        const PIECE: u64 = 200;
        let long = user(&"x".repeat(5000)); // many pieces long
        fs::write(&p, format!("{}{long}{}{{\"type\":\"user\",\"mess", user("one").repeat(10), user("two").repeat(400))).unwrap();
        let mut t = Transcripts::default();
        t.paths.insert("s".into(), p.clone());
        let run = |t: &mut Transcripts, before: usize| {
            let mut calls = 1;
            loop {
                let from = t.stats.get(&p).map_or(0, |a| a.offset);
                let (s, more) = t.stats_step("s", PIECE, &[]);
                assert_eq!(s.partial, more);
                if !more { return (s.prompts, calls); }
                assert_eq!(s.prompts, before, "half counts");
                let read = t.stats[&p].offset - from;
                assert!(read > 0 && read <= 3 * long.len() as u64, "{read}: the long line took the rest of the file with it");
                calls += 1;
                assert!(calls < 1000, "never ends");
            }
        };
        let (n, calls) = run(&mut t, 0);
        assert_eq!(n, 411);
        assert!(calls > 50, "{calls} calls");
        assert_eq!(run(&mut t, 411), (411, 1), "the half line waits for its end");
        let mut f = fs::OpenOptions::new().append(true).open(&p).unwrap();
        write!(f, "age\":{{\"content\":\"three\"}}}}\n{}", user("four").repeat(10)).unwrap();
        drop(f);
        let (n, calls) = run(&mut t, 411);
        assert!(n == 422 && calls > 1, "{n} {calls}");
        // The long line as the last one.
        let mut f = fs::OpenOptions::new().append(true).open(&p).unwrap();
        write!(f, "{long}").unwrap();
        drop(f);
        assert_eq!(run(&mut t, 422).0, 423);
        // Gone: the last full counts, and no "call again".
        fs::remove_file(&p).unwrap();
        let (s, more) = t.stats_step("s", PIECE, &[]);
        assert!(!more && (s.prompts == 423 || s.prompts == 0), "{s:?}");
    }

    /// `prompts_step` and `titles_step` in small pieces end up with what one go gives, hand out nothing half read on the way, and read a
    /// line longer than a piece whole without the rest of the file.
    #[test]
    fn prompts_and_titles_are_read_in_pieces() {
        use std::io::Write;
        let p = std::env::temp_dir().join(format!("catz-transcript-prompt-pieces-{}.jsonl", std::process::id()));
        let user = |t: &str| format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{t}\"}}}}\n");
        let ai = |t: &str| format!("{{\"type\":\"ai-title\",\"aiTitle\":\"{t}\"}}\n");
        let custom = |t: &str| format!("{{\"type\":\"custom-title\",\"customTitle\":\"{t}\"}}\n");
        const PIECE: u64 = 200;
        const ZERO: std::time::Duration = std::time::Duration::ZERO;
        let long = user(&"long ".repeat(1000)); // many pieces long
        let many = |n: usize| (0..n).map(|i| user(&format!("p{i}"))).collect::<String>();
        let append = |s: &str| fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(s.as_bytes()).unwrap();
        fs::write(&p, format!("{}{}{}{long}{}{}{}{{\"type\":\"user\",\"mess", user("one"), ai("Old"), custom("Old mine"), many(100), ai("New"), custom("Mine"))).unwrap();
        let mut t = Transcripts::default();
        // Both to the end; the number of `prompts_step` calls.
        let run = |t: &mut Transcripts| {
            let mut calls = 0;
            let r = loop {
                let from = t.prompts.get(&p).map_or(0, |r| r.offset);
                let (r, more) = t.prompts_step(&p, PIECE);
                calls += 1;
                let read = t.prompts[&p].offset - from;
                assert!(read <= 3 * long.len() as u64, "{read}: the long line took the rest of the file with it");
                if !more { break r.expect("read to the end"); }
                assert!(r.is_none() && read > 0 && calls < 1000, "half a result, or no end");
            };
            let mut n = 0;
            let titles = loop {
                let (x, more) = t.titles_step(&p, ZERO, PIECE);
                n += 1;
                if !more { break x; }
                assert!(x == (None, None) && n < 1000, "half a result, or no end");
            };
            let mut whole = Transcripts::default();
            assert_eq!(format!("{r:?}"), format!("{:?}", whole.prompts(&p)), "not what one go gives");
            assert_eq!(titles, whole.titles(&p, ZERO));
            (r, titles, calls)
        };
        let (r, titles, calls) = run(&mut t);
        assert!(calls > 20, "{calls} calls");
        assert_eq!((r.count, r.first[0].as_str(), r.last.len(), r.last[5].as_str()), (102, "one", 6, "p99"));
        assert_eq!((r.custom_title.as_deref(), r.ai_title.as_deref()), (Some("Mine"), Some("New")));
        assert_eq!(titles, (Some("Mine".into()), Some("New".into())));
        assert_eq!(run(&mut t).2, 1, "the half line waits for its end");
        // Its end, more after it, and the long line as the last one.
        append(&format!("age\":{{\"content\":\"three\"}}}}\n{}{}{long}", many(20), ai("Newest")));
        let (r, titles, _) = run(&mut t);
        assert_eq!((r.count, titles.1.as_deref()), (124, Some("Newest")));
        // Gone in the middle of a read: nothing, and no "call again".
        append(&many(100));
        assert!(t.prompts_step(&p, PIECE).1 && t.titles_step(&p, ZERO, PIECE).1);
        let size = fs::metadata(&p).unwrap().len();
        fs::remove_file(&p).unwrap();
        assert!(matches!(t.prompts_step(&p, PIECE), (None, false)));
        assert_eq!(t.titles_step(&p, ZERO, PIECE), ((None, None), false));
        // The same when its size is still trusted (`ttl`), so the read itself fails.
        t.stat_at.insert(p.clone(), (std::time::Instant::now(), size, 0.0));
        assert_eq!(t.titles_step(&p, std::time::Duration::from_secs(60), PIECE), ((None, None), false));
    }

    #[test]
    fn limit_hit_is_seen_until_a_real_reply() {
        if let Some(s) = sum("d--VOD-Review/35f9a86b-892e-408e-92fa-59e9b9b5dc6f.jsonl") {
            let (kind, text) = s.api_error.expect("ends on a limit hit");
            assert_eq!(kind, "rate_limit");
            assert!(text.starts_with("You've hit your 5-hour limit"), "{text}");
        }
        if let Some(s) = sum("d--VOD-Review/b93f5d52-2310-4e2d-b2c7-adf6dd3ee7db.jsonl") { assert!(s.api_error.is_none(), "{:?}", s.api_error); }
        if let Some(s) = sum("d--Roblox-Project/c73a25ef-9cc3-4490-983d-6e4a8eecf967.jsonl") { assert_eq!(s.api_error.map(|e| e.0).as_deref(), Some("authentication_failed")); }
    }
}
