// Reading Claude Code transcripts (~/.claude/projects/<dir>/<session>.jsonl): feed, summary, prompts, subagents.
use crate::util::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum FeedKind { User, Claude, Tool }

#[derive(Clone, Debug)]
pub struct FeedItem {
    pub kind: FeedKind,
    pub text: String,
    pub ts: f64,
    pub tool_id: Option<String>,
    pub done: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub file: PathBuf,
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
}

/// What Claude did in a session, counted over its whole transcript (subagent side-chains excluded).
/// `partial` stays false here; it's for counts that only cover part of a session.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub commands: usize, pub reads: usize, pub edits: usize, pub searches: usize, pub web: usize, pub agents: usize, pub other: usize,
    pub files_read: usize, pub files_changed: usize, pub prompts: usize, pub replies: usize, pub first_ts: f64, pub partial: bool,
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
#[derive(Default)]
struct StatsAcc { offset: u64, seen: HashSet<String>, read: HashSet<String>, changed: HashSet<String>, st: Stats }

impl StatsAcc {
    fn add(&mut self, kind: FeedKind, text: &str, ts: f64, file: Option<&str>) {
        let st = &mut self.st;
        if st.first_ts == 0.0 && ts > 0.0 { st.first_ts = ts; }
        let key = |a: &str| a.to_lowercase().replace('\\', "/");
        match kind {
            FeedKind::User => st.prompts += 1,
            FeedKind::Claude => st.replies += 1,
            FeedKind::Tool => match tool_cat(text) {
                ToolCat::Command => st.commands += 1,
                ToolCat::Read => { st.reads += 1; if let Some(f) = file { self.read.insert(key(f)); } }
                ToolCat::Edit => { st.edits += 1; if let Some(f) = file { self.changed.insert(key(f)); } }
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
        match vstr(e, "type") {
            Some("user") => {
                if let Some(c) = m["content"].as_str() { if !is_noise(c) { self.add(FeedKind::User, "", ts, None); } }
                let arr = m["content"].as_array();
                let mut counted = false;
                for c in arr.into_iter().flatten() {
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
    rest: String,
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

#[derive(Default)]
pub struct Transcripts {
    paths: HashMap<String, PathBuf>,
    summaries: HashMap<(String, usize), (u64, f64, Arc<Summary>)>,
    prompts: HashMap<PathBuf, Prompts>,
    sub_tails: HashMap<PathBuf, (f64, Option<String>, Option<String>)>,
    stats: HashMap<PathBuf, StatsAcc>,
}

fn is_noise(t: &str) -> bool {
    let t = t.trim_start();
    ["<command", "<local-command", "<system-reminder", "<task-notification", "<cross-session", "[Image: source:"].iter().any(|p| t.starts_with(p))
}

impl Transcripts {
    pub fn find(&mut self, session_id: &str) -> Option<PathBuf> {
        if let Some(p) = self.paths.get(session_id) { if p.exists() { return Some(p.clone()); } }
        let name = format!("{session_id}.jsonl");
        for d in fs::read_dir(projects_dir()).ok()?.flatten() {
            let f = d.path().join(&name);
            if f.exists() { self.paths.insert(session_id.to_string(), f.clone()); return Some(f); }
        }
        None
    }

    /// Summary of a session; `max_items` feed entries with up to `text_limit` chars each. Cached by size+mtime.
    pub fn summarize(&mut self, session_id: &str, max_items: usize, text_limit: usize) -> Option<Arc<Summary>> {
        let file = self.find(session_id)?;
        let md = fs::metadata(&file).ok()?;
        let (size, mt) = (md.len(), mtime_ms(&md));
        let key = (session_id.to_string(), max_items * 100_000 + text_limit);
        if let Some((s, m, v)) = self.summaries.get(&key) { if *s == size && *m == mt { return Some(v.clone()); } }
        let v = Arc::new(summarize_file(&file, max_items, text_limit, mt));
        self.summaries.insert(key, (size, mt, v.clone()));
        Some(v)
    }

    /// Every prompt you typed in a session; reads the whole file once, then only new bytes.
    pub fn prompts(&mut self, file: &Path) -> Prompts {
        let r = self.prompts.entry(file.to_path_buf()).or_default();
        let Ok(size) = fs::metadata(file).map(|m| m.len()) else { return r.clone() };
        if size < r.offset { *r = Prompts::default(); }
        if size == r.offset { return r.clone(); }
        if let Some((text, new_off)) = read_from(file, r.offset, size) {
            let text = std::mem::take(&mut r.rest) + &text;
            r.offset = new_off;
            for l in text.split('\n') {
                if !l.contains("\"type\":\"user\"") && !l.contains("-title\"") { continue; }
                let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
                let ty = vstr(&e, "type").unwrap_or("");
                if ty == "ai-title" { if let Some(t) = vstr(&e, "aiTitle") { r.ai_title = Some(t.into()); } }
                if ty == "custom-title" { if let Some(t) = vstr(&e, "customTitle") { r.custom_title = Some(t.into()); } }
                if ty != "user" || e["isSidechain"].as_bool() == Some(true) || e["isMeta"].as_bool() == Some(true) { continue; }
                let c = &e["message"]["content"];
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
        }
        r.clone()
    }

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

    /// Drop caches for transcripts we no longer look at (keeps a long-running app small).
    /// What Claude did over the whole session (for the chat HUD). Reads the file once, then only new bytes.
    pub fn stats(&mut self, session_id: &str) -> Stats {
        let Some(file) = self.find(session_id) else { return Stats::default() };
        let size = fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        let acc = self.stats.entry(file.clone()).or_default();
        if size < acc.offset { *acc = StatsAcc::default(); } // rewritten
        if size > acc.offset {
            if let Some((text, off)) = read_from(&file, acc.offset, size) {
                for l in text.split('\n') { if let Ok(v) = serde_json::from_str::<Value>(l) { acc.feed_line(&v); } }
                acc.offset = off;
            }
        }
        acc.st.clone()
    }

    pub fn trim(&mut self, keep: &HashSet<String>) {
        self.summaries.retain(|k, _| keep.contains(&k.0));
    }
}

const TAIL_BYTES: u64 = 256 * 1024;

fn summarize_file(file: &Path, max_items: usize, text_limit: usize, mtime: f64) -> Summary {
    let full = text_limit > 900;
    // The open chat reads more: screenshots in a transcript are huge lines that would leave only a few steps in 256 KB.
    let entries = read_tail(file, if full { 3 * 1024 * 1024 } else { TAIL_BYTES });
    let mut feed: Vec<FeedItem> = vec![];
    let mut tool_uses: Vec<(String, String)> = vec![];
    let mut results: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut s = Summary { file: file.to_path_buf(), mtime, ..Default::default() };
    let mut last_ts = None;
    for e in &entries {
        let ts = vstr(e, "timestamp").and_then(parse_iso);
        if ts.is_some() { last_ts = ts; }
        let ts = ts.unwrap_or(0.0);
        if e["isSidechain"].as_bool() == Some(true) { continue; }
        let ty = vstr(e, "type").unwrap_or("");
        if ty == "custom-title" { if let Some(t) = vstr(e, "customTitle") { s.custom_title = Some(t.into()); } }
        if ty == "ai-title" { if let Some(t) = vstr(e, "aiTitle") { s.ai_title = Some(t.into()); } }
        let m = &e["message"];
        if m.is_null() { continue; }
        if ty == "user" {
            if let Some(c) = m["content"].as_str() {
                if !is_noise(c) {
                    s.last_user_prompt = Some(clip(c, 300));
                    s.api_error = None;
                    feed.push(FeedItem { kind: FeedKind::User, text: cut(c, if full { 6000 } else { 600 }), ts, tool_id: None, done: false });
                }
            } else if let Some(arr) = m["content"].as_array() {
                // Images you attached are top-level blocks (a tool's screenshots sit inside its tool_result).
                let imgs = arr.iter().filter(|c| vstr(c, "type") == Some("image")).count();
                let mut tag = (imgs > 0).then(|| if imgs == 1 { "[image attached]".to_string() } else { format!("[{imgs} images attached]") });
                for c in arr {
                    match vstr(c, "type") {
                        Some("tool_result") => { if let Some(id) = vstr(c, "tool_use_id") { results.insert(id.into()); } }
                        Some("text") => {
                            let t = vstr(c, "text").unwrap_or("");
                            if !is_noise(t) {
                                s.last_user_prompt = Some(clip(t, 300));
                                s.api_error = None;
                                let body = cut(t, if full { 6000 } else { 600 });
                                let text = match tag.take() { Some(g) => format!("{g}

{body}"), None => body };
                                feed.push(FeedItem { kind: FeedKind::User, text, ts, tool_id: None, done: false });
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(g) = tag {
                    s.last_user_prompt = Some(g.clone());
                    s.api_error = None;
                    feed.push(FeedItem { kind: FeedKind::User, text: g, ts, tool_id: None, done: false });
                }
            }
        } else if ty == "assistant" {
            if let Some(md) = vstr(m, "model") { if md != "<synthetic>" { s.model = Some(md.into()); } }
            if e["isApiErrorMessage"].as_bool() == Some(true) {
                let t = m["content"].as_array().into_iter().flatten().find_map(|c| vstr(c, "text")).unwrap_or("");
                s.api_error = Some((vstr(e, "error").unwrap_or("").to_string(), clip(t, 200)));
            } else if vstr(m, "model") != Some("<synthetic>") { s.api_error = None; }
            let mid = vstr(m, "id").unwrap_or("");
            for c in m["content"].as_array().into_iter().flatten() {
                let ct = vstr(c, "type").unwrap_or("");
                let key = format!("{}:{}", mid, vstr(c, "id").map(String::from).unwrap_or_else(|| format!("{ct}{}", vstr(c, "text").unwrap_or("").chars().take(40).collect::<String>())));
                if !seen.insert(key) { continue; }
                if ct == "text" {
                    let t = vstr(c, "text").unwrap_or("");
                    if !t.trim().is_empty() {
                        feed.push(FeedItem { kind: FeedKind::Claude, text: if full { cut(t, text_limit) } else { clip(t, text_limit) }, ts, tool_id: None, done: false });
                    }
                } else if ct == "tool_use" {
                    let id = vstr(c, "id").unwrap_or("").to_string();
                    let d = describe_tool(vstr(c, "name").unwrap_or("?"), &c["input"]);
                    tool_uses.push((id.clone(), d.clone()));
                    feed.push(FeedItem { kind: FeedKind::Tool, text: d, ts, tool_id: Some(id), done: false });
                }
            }
        }
    }
    for f in feed.iter_mut() { if let Some(id) = &f.tool_id { f.done = results.contains(id); } }
    let pending = tool_uses.iter().rev().find(|(id, _)| !results.contains(id));
    s.pending_tool = pending.map(|p| p.1.clone());
    s.last_activity = if let Some(p) = &s.pending_tool { Some(format!("Running {p}")) } else {
        feed.last().map(|f| format!("{}{}", match f.kind { FeedKind::Tool => "Last: ", FeedKind::User => "You: ", FeedKind::Claude => "" }, clip(&f.text, 200)))
    };
    s.last_ts = last_ts.unwrap_or(mtime);
    let n = feed.len();
    s.feed = if max_items == 0 { vec![] } else { feed.split_off(n.saturating_sub(max_items)) };
    // Keep "any Claude reply" knowledge even when the feed is trimmed to 0.
    if max_items == 0 && feed.iter().any(|f| f.kind == FeedKind::Claude) {
        if let Some(c) = feed.iter().rev().find(|f| f.kind == FeedKind::Claude) { s.feed.push(c.clone()); }
    }
    s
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
    /// Real transcripts from this PC (skipped if they've been deleted).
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
