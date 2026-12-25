//! A chat's code changes for the Code tab: every Write / Edit / MultiEdit / NotebookEdit it made, in order, as diff hunks, and the files its shell
//! commands changed (one `Edit` per file, `tool` = Bash / PowerShell): from the log line, and with `Parser::look` from disk and git.
//! Pure: built from transcript lines (`~/.claude/projects/<p>/<session>.jsonl`). The tool result carries Claude Code's own
//! `structuredPatch` (unified hunks with real line numbers); until it arrives (or when a call failed) the hunks come from the
//! tool's input, without line numbers. Lines that can't matter are skipped before JSON parsing (`wanted`).
use crate::changes::{ShellFile, ShellRun, Shells};
use serde_json::Value;

/// Edits kept per chat (the newest; the edit tools' and the shell's each have this many, so a commit's files push out no Edit), and lines kept per
/// edit (a huge Write keeps its start).
pub const KEEP_EDITS: usize = 300;
pub const KEEP_LINES: usize = 3000;

/// One diff hunk: `lines` start with ' ' (context), '-' (removed) or '+' (added). Starts are 1-based; 0 = unknown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hunk { pub old_start: usize, pub new_start: usize, pub lines: Vec<String> }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State { #[default] Running, Done, Failed }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    pub tool_id: String,
    /// Write, Edit, MultiEdit, NotebookEdit; Bash, PowerShell (then several edits can have one `tool_id`).
    pub tool: String,
    pub path: String,
    pub hunks: Vec<Hunk>,
    /// A Write of a file that didn't exist before.
    pub created: bool,
    /// Lines left out past `KEEP_LINES`.
    pub cut: usize,
    pub ts_start: Option<f64>,
    pub ts_end: Option<f64>,
    pub state: State,
    /// The error text of a failed call (first line).
    pub error: String,
    /// Further files the same command changed that aren't listed (a commit past `changes::COMMIT_FILES`; the last hunk says so).
    pub rest: usize,
}

impl Edit {
    /// (lines added, lines removed).
    pub fn counts(&self) -> (usize, usize) {
        let mut a = (0, 0);
        for l in self.hunks.iter().flat_map(|h| &h.lines) { match l.as_bytes().first() { Some(b'+') => a.0 += 1, Some(b'-') => a.1 += 1, _ => {} } }
        a
    }
    /// Seconds from the call to its result.
    pub fn secs(&self) -> Option<f64> { Some((self.ts_end? - self.ts_start?) / 1000.0).filter(|s| *s >= 0.0) }
}

/// One file in the tab's list: its edits (indexes into the edit list, oldest first) and their totals.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileSum { pub path: String, pub added: usize, pub removed: usize, pub edits: Vec<usize>, pub last: f64, pub running: bool, pub failed: usize }

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k).and_then(|x| x.as_str()) }

pub fn is_edit_tool(name: &str) -> bool { matches!(name, "Write" | "Edit" | "MultiEdit" | "NotebookEdit") }

/// Every line becomes `prefix + line`, cut at `KEEP_LINES` (returns how many were left out).
fn prefixed(text: &str, prefix: char, out: &mut Vec<String>, budget: &mut usize) -> usize {
    let mut cut = 0;
    if text.is_empty() { return 0; }
    for l in text.trim_end_matches('\n').split('\n') {
        if *budget == 0 { cut += 1; continue; }
        *budget -= 1;
        out.push(format!("{prefix}{}", l.trim_end_matches('\r')));
    }
    cut
}

/// Hunks from a tool's input (no line numbers): what it asked to replace and with what.
fn from_input(tool: &str, inp: &Value) -> (Vec<Hunk>, usize) {
    let mut budget = KEEP_LINES;
    let mut cut = 0;
    let mut pair = |old: &str, new: &str, budget: &mut usize| {
        let mut lines = vec![];
        cut += prefixed(old, '-', &mut lines, budget);
        cut += prefixed(new, '+', &mut lines, budget);
        Hunk { old_start: 0, new_start: 0, lines }
    };
    let hunks = match tool {
        "Write" => vec![pair("", s(inp, "content").unwrap_or(""), &mut budget)],
        "Edit" => vec![pair(s(inp, "old_string").unwrap_or(""), s(inp, "new_string").unwrap_or(""), &mut budget)],
        "MultiEdit" => inp["edits"].as_array().into_iter().flatten().map(|e| pair(s(e, "old_string").unwrap_or(""), s(e, "new_string").unwrap_or(""), &mut budget)).collect(),
        "NotebookEdit" => vec![pair("", s(inp, "new_source").unwrap_or(""), &mut budget)],
        _ => vec![],
    };
    (hunks, cut)
}

/// Hunks from Claude Code's `structuredPatch` (real line numbers). None when there is none.
fn from_patch(p: &Value) -> Option<(Vec<Hunk>, usize)> {
    let arr = p.as_array().filter(|a| !a.is_empty())?;
    let mut budget = KEEP_LINES;
    let mut cut = 0;
    let hunks = arr.iter().map(|h| {
        let n = |k: &str| h[k].as_u64().unwrap_or(0) as usize;
        let mut lines = vec![];
        for l in h["lines"].as_array().into_iter().flatten().filter_map(|l| l.as_str()) {
            if budget == 0 { cut += 1; continue; }
            budget -= 1;
            lines.push(if l.is_empty() { " ".to_string() } else { l.trim_end_matches('\r').to_string() });
        }
        Hunk { old_start: n("oldStart"), new_start: n("newStart"), lines }
    }).collect();
    Some((hunks, cut))
}

/// Could this transcript line hold an edit call or its result? Cheap text test before parsing JSON.
fn wanted(line: &str) -> bool {
    line.contains("\"tool_use\"") && ["\"name\":\"Write\"", "\"name\":\"Edit\"", "\"name\":\"MultiEdit\"", "\"name\":\"NotebookEdit\"", "\"name\":\"Bash\"", "\"name\":\"PowerShell\""].iter().any(|n| line.contains(n))
        || line.contains("\"tool_result\"") || line.contains("<task-notification")
}

/// What stands in for the lines of a file the shell changed when nobody logged them (a context line: it counts as none).
const NO_LINES: &str = " (changed by a shell command; its lines weren't logged)";

/// Is this only the word that a file changed (and not also of further files)?
fn no_lines(e: &Edit) -> bool { e.rest == 0 && e.hunks.len() == 1 && e.hunks[0].lines == [NO_LINES] }

/// Changes when anything the edits show does: a commit's lines can take the place of an edit without any, and a new edit that of a dropped one.
pub fn sig(edits: &[Edit]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for e in edits { (&e.tool_id, &e.path, e.state as u8, e.ts_end.map(|t| t as u64), no_lines(e), e.hunks.len(), e.hunks.iter().map(|h| h.lines.len()).sum::<usize>()).hash(&mut h); }
    h.finish()
}

/// The edit of one file by the shell command `run`.
fn shell_edit(run: &ShellRun, f: ShellFile) -> Edit {
    let (hunks, cut) = from_patch(&f.patch).unwrap_or_else(|| (vec![Hunk { lines: vec![NO_LINES.into()], ..Default::default() }], 0));
    let at = |t: f64| (t > 0.0).then_some(t);
    Edit { tool_id: run.id.clone(), tool: run.tool.clone(), path: f.path, hunks, created: f.created, cut, ts_start: at(run.start), ts_end: at(run.end), state: State::Done, error: String::new(), rest: 0 }
}

/// [`parse_lines`] a piece at a time, for a transcript that grows: each pass reads only what was appended. `edits` is shared
/// (`Arc`): a piece without edit lines leaves it alone, and a change copies it only while someone else still holds the old one.
#[derive(Default)]
pub struct Parser { pub edits: std::sync::Arc<Vec<Edit>>, /** every file the shell changed (full paths, first seen first), also those `trim` dropped or a big commit didn't list */ pub touched: std::sync::Arc<Vec<String>>, /** the paths in it ([`crate::util::norm_path`]), each with the command that brought it in */ had: std::collections::HashMap<String, String>, /** the newest finished shell commands that may have written files, for `Repos::shells` */ pub ran: Vec<std::sync::Arc<ShellRun>>, by_id: std::collections::HashMap<String, usize>, shells: Shells, /** finished shell commands `look` hasn't seen */ runs: Vec<ShellRun> }

impl Parser {
    /// One transcript line, in file order. True when an edit was added or changed.
    pub fn feed(&mut self, e: &Value) -> bool {
        if e["isSidechain"].as_bool() == Some(true) { return false; }
        let mut changed = false;
        let ts = s(e, "timestamp").and_then(crate::util::parse_iso);
        let content = e["message"]["content"].as_array();
        for run in self.shells.ended(e) { self.keep(&run); self.runs.push(run); }
        match s(e, "type") {
            Some("assistant") => for c in content.into_iter().flatten() {
                if s(c, "type") != Some("tool_use") { continue; }
                let name = s(c, "name").unwrap_or("");
                if !is_edit_tool(name) { self.shells.call(e, c); continue; }
                let id = s(c, "id").unwrap_or("").to_string();
                if id.is_empty() || self.by_id.contains_key(&id) { continue; }
                let inp = &c["input"];
                let (hunks, cut) = from_input(name, inp);
                let path = s(inp, "file_path").or_else(|| s(inp, "notebook_path")).unwrap_or("").to_string();
                self.by_id.insert(id.clone(), self.edits.len());
                std::sync::Arc::make_mut(&mut self.edits).push(Edit { tool_id: id, tool: name.into(), path, hunks, created: false, cut, ts_start: ts, ts_end: None, state: State::Running, error: String::new(), rest: 0 });
                changed = true;
            },
            Some("user") => for c in content.into_iter().flatten() {
                if s(c, "type") != Some("tool_result") { continue; }
                if let Some(mut run) = self.shells.result(e, c) {
                    // (The run waits for `look`, which needs the paths, and the lines only to compare them with a merge's.)
                    let lines = run.brings();
                    let files: Vec<ShellFile> = run.files.iter_mut().map(|f| ShellFile { path: f.path.clone(), created: f.created, patch: if lines { f.patch.clone() } else { f.patch.take() } }).collect();
                    self.touch(files.iter().map(|f| (run.id.as_str(), f.path.as_str())));
                    self.keep(&run);
                    if !files.is_empty() { changed = true; std::sync::Arc::make_mut(&mut self.edits).extend(files.into_iter().map(|f| shell_edit(&run, f))); }
                    self.runs.push(run); // (one that runs on comes again when it is over)
                    continue;
                }
                let Some(&i) = s(c, "tool_use_id").and_then(|id| self.by_id.get(id)) else { continue };
                let ed = &mut std::sync::Arc::make_mut(&mut self.edits)[i];
                changed = true;
                ed.ts_end = ts;
                if c["is_error"].as_bool() == Some(true) {
                    ed.state = State::Failed;
                    let text = match &c["content"] { Value::String(t) => t.clone(), Value::Array(a) => a.iter().filter_map(|b| s(b, "text")).collect::<Vec<_>>().join("\n"), _ => String::new() };
                    ed.error = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").replace("<tool_use_error>", "").replace("</tool_use_error>", "").trim().to_string();
                    continue;
                }
                ed.state = State::Done;
                let r = if e["toolUseResult"].is_object() { &e["toolUseResult"] } else { &e["tool_use_result"] };
                if s(r, "type") == Some("create") { ed.created = true; }
                if let Some((h, cut)) = from_patch(&r["structuredPatch"]) { ed.hunks = h; ed.cut = cut; }
                else if ed.created { for h in &mut ed.hunks { h.new_start = 1; } } // a new file: its lines are 1..n
            },
            _ => {}
        }
        changed
    }

    /// Feed a transcript text (whole lines), skipping lines that can't hold an edit. True when an edit was added or changed.
    pub fn feed_jsonl(&mut self, text: &str) -> bool {
        let mut changed = false;
        for l in text.lines().filter(|l| wanted(l)) { if let Ok(v) = serde_json::from_str::<Value>(l) { changed |= self.feed(&v); } }
        changed
    }

    /// Add to `touched`: (command, path).
    fn touch<'a>(&mut self, paths: impl IntoIterator<Item = (&'a str, &'a str)>) {
        for (id, p) in paths { if let std::collections::hash_map::Entry::Vacant(v) = self.had.entry(crate::util::norm_path(p)) { v.insert(id.to_string()); std::sync::Arc::make_mut(&mut self.touched).push(p.to_string()); } }
    }

    /// Add to `ran`.
    fn keep(&mut self, run: &ShellRun) {
        self.ran.extend(run.trace());
        let over = self.ran.len().saturating_sub(KEEP_EDITS);
        self.ran.drain(..over);
    }

    /// Are there commands `look` has no answer on yet? (Not one that only waits for the user's yes to one more folder it went into.)
    pub fn waits(&self) -> bool { self.runs.iter().any(|r| !r.answered()) }
    /// Is there one that isn't answered for all it went into, also where git is off?
    pub fn open(&self) -> bool { !self.runs.is_empty() }
    /// Are there some that don't wait for the user's yes to their folder (`Repos::holds`)?
    pub fn due(&self, repos: &mut crate::changes::Repos) -> bool { self.runs.iter().any(|r| !repos.holds(r) && !(r.late() && self.unanswered(&r.id, &self.runs))) }
    /// Does the first look at the background command `id` still wait? The last one goes by what that found.
    fn unanswered(&self, id: &str, runs: &[ShellRun]) -> bool { runs.iter().any(|r| r.id == id && !r.late() && !r.answered()) }

    /// What the edit tools wrote, for `Repos::edits`: (file, start, end).
    pub fn written(&self) -> impl Iterator<Item = (&str, f64, f64)> { self.edits.iter().filter(|e| is_edit_tool(&e.tool) && e.state == State::Done).filter_map(|e| Some((e.path.as_str(), e.ts_start?, e.ts_end?))) }

    /// Ask disk and git about the shell commands fed since the last call (`Repos::more`): the log often misses what they changed. Runs git and
    /// waits: once `time` is up the rest is left for the next call, and so is a command git gave no answer on. True when an edit or a path was added, or one
    /// taken away that a merge had written.
    /// `chat` = whose transcript this is.
    pub fn look(&mut self, chat: &str, repos: &mut crate::changes::Repos, time: std::time::Duration) -> bool {
        let from = std::time::Instant::now();
        let key = crate::util::norm_path;
        let mut new: Vec<Edit> = vec![];
        let (mut waiting, mut rest, mut lined) = (vec![], vec![], vec![]);
        let mut brought: Vec<(String, String)> = vec![]; // command and file: from the log, but a merge wrote it
        let mut runs = std::mem::take(&mut self.runs).into_iter();
        while from.elapsed() < time {
            let Some(mut run) = runs.next() else { break };
            if run.late() && self.unanswered(&run.id, &waiting) { waiting.push(run); continue; }
            let end = run.end;
            // (Its first look can have been a moment ago.)
            run.files.retain(|f| !brought.contains(&(run.id.clone(), key(&f.path))));
            let known = |p: &str| {
                let mut lines = std::collections::HashSet::new();
                for e in self.edits.iter().chain(&new).filter(|e| e.state == State::Done && e.ts_start.unwrap_or(0.0) <= end && key(&e.path) == key(p)) {
                    if e.cut > 0 { return None; } // not all of its lines are here to compare with
                    lines.extend(e.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.starts_with(['+', '-'])).cloned());
                }
                Some(lines)
            };
            let Some(mut more) = repos.more(chat, &mut run, known) else { waiting.push(run); continue };
            // A file the chat's own Edit wrote while a background command ran isn't that command's.
            more.files.retain(|f| !(f.patch.is_null() && self.edits.iter().any(|e| is_edit_tool(&e.tool) && e.state != State::Failed && e.ts_start.is_some_and(|t| t >= run.start && t <= run.end) && key(&e.path) == key(&f.path))));
            // Found when it went to the background, and again now that it is over; or before the user's yes to another folder it went into.
            let shown = |f: &ShellFile| self.edits.iter().chain(&new).any(|e| e.tool_id == run.id && key(&e.path) == key(&f.path)) && !brought.contains(&(run.id.clone(), key(&f.path)));
            more.files.retain(|f| !(f.patch.is_null() && shown(f)));
            // (The last look finds the commits of the first one again, also when the first waited for the user's yes to one of its folders: only what neither listed nor counted.)
            let unlisted: Vec<&String> = more.rest.iter().filter(|p| !self.edits.iter().chain(&new).any(|e| e.tool_id == run.id && key(&e.path) == key(p))).collect();
            let mut left = unlisted.len().saturating_sub(self.edits.iter().chain(&new).filter(|e| e.tool_id == run.id).map(|e| e.rest).sum());
            if left > 0 && more.files.is_empty() { left -= 1; more.files.push(ShellFile { path: unlisted[0].clone(), created: false, patch: Value::Null }); }
            // Shown without lines when it went to the background, and now a commit has them.
            let now: Vec<(String, String)> = more.files.iter().filter(|f| !f.patch.is_null()).map(|f| (run.id.clone(), key(&f.path))).collect();
            new.retain(|e| !(no_lines(e) && now.contains(&(e.tool_id.clone(), key(&e.path)))));
            lined.extend(now);
            let first = new.len();
            new.extend(more.files.into_iter().map(|f| shell_edit(&run, f)));
            // (The word of the rest goes to a file of the commit, not to one only named, which can still get its lines.)
            let at = (first..new.len()).rev().find(|i| !no_lines(&new[*i])).or(new.len().checked_sub(1));
            if left > 0 { if let Some(e) = at.map(|i| &mut new[i]) { e.rest = left; e.hunks.push(Hunk { lines: vec![format!(" ({left} more files of this commit aren't listed)")], ..Default::default() }); } }
            rest.extend(more.rest.into_iter().map(|p| (run.id.clone(), p)));
            brought.extend(more.brought.iter().map(|p| (run.id.clone(), key(p))));
            if run.waits() { waiting.push(run); }
        }
        self.runs = waiting.into_iter().chain(runs).collect();
        if !brought.is_empty() {
            for (id, p) in &brought {
                self.shells.forget(id, |f| key(f) == *p);
                for r in self.runs.iter_mut().filter(|r| r.id == *id) { r.files.retain(|f| key(&f.path) != *p); }
            }
            std::sync::Arc::make_mut(&mut self.edits).retain(|e| !brought.contains(&(e.tool_id.clone(), key(&e.path))));
            self.index();
            // (A path another command changed too stays.)
            for (id, p) in &brought {
                if self.had.get(p) != Some(id) || self.edits.iter().any(|e| crate::changes::is_shell(&e.tool) && key(&e.path) == *p) { continue; }
                self.had.remove(p);
                std::sync::Arc::make_mut(&mut self.touched).retain(|t| key(t) != *p);
            }
        }
        let had = self.touched.len();
        self.touch(new.iter().map(|e| (e.tool_id.as_str(), e.path.as_str())).chain(rest.iter().map(|(id, p)| (id.as_str(), p.as_str()))));
        if new.is_empty() { return self.touched.len() > had || !brought.is_empty(); }
        let v = std::sync::Arc::make_mut(&mut self.edits);
        v.retain(|e| !(no_lines(e) && lined.contains(&(e.tool_id.clone(), key(&e.path)))));
        v.extend(new);
        v.sort_by(|a, b| a.ts_start.unwrap_or(0.0).total_cmp(&b.ts_start.unwrap_or(0.0)));
        self.index();
        true
    }

    fn index(&mut self) { self.by_id = self.edits.iter().enumerate().filter(|(_, e)| is_edit_tool(&e.tool)).map(|(i, e)| (e.tool_id.clone(), i)).collect(); }

    /// Keep the newest `KEEP_EDITS` of the edit tools and as many of the shell, the lookup cut to match. True when something was dropped.
    pub fn trim(&mut self) -> bool {
        let shell = self.edits.iter().filter(|e| crate::changes::is_shell(&e.tool)).count();
        let mut over = [(self.edits.len() - shell).saturating_sub(KEEP_EDITS), shell.saturating_sub(KEEP_EDITS)];
        if over == [0, 0] { return false; }
        std::sync::Arc::make_mut(&mut self.edits).retain(|e| { let n = &mut over[crate::changes::is_shell(&e.tool) as usize]; if *n > 0 { *n -= 1; false } else { true } });
        self.index();
        true
    }

    pub fn into_edits(mut self) -> Vec<Edit> { self.trim(); std::sync::Arc::try_unwrap(self.edits).unwrap_or_else(|a| (*a).clone()) }
}

/// The edits in transcript lines (file order), oldest first, at most `KEEP_EDITS` of a kind.
pub fn parse_lines(lines: &[Value]) -> Vec<Edit> {
    let mut p = Parser::default();
    for e in lines { p.feed(e); }
    p.into_edits()
}

/// Parse a transcript text, skipping lines that can't hold an edit.
pub fn parse_jsonl(text: &str) -> Vec<Edit> {
    let mut p = Parser::default();
    p.feed_jsonl(text);
    p.into_edits()
}

/// The files of `edits`, the one changed last first. Paths compare case-insensitively with either slash (Windows).
pub fn files(edits: &[Edit]) -> Vec<FileSum> {
    let key = |p: &str| p.replace('\\', "/").to_lowercase();
    let mut out: Vec<FileSum> = vec![];
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, e) in edits.iter().enumerate() {
        if e.path.is_empty() { continue; }
        let k = key(&e.path);
        let j = *at.entry(k).or_insert_with(|| { out.push(FileSum { path: e.path.clone(), ..Default::default() }); out.len() - 1 });
        let f = &mut out[j];
        f.edits.push(i);
        if e.state == State::Failed { f.failed += 1; } else { let (a, r) = e.counts(); f.added += a; f.removed += r; }
        f.running |= e.state == State::Running;
        f.last = f.last.max(e.ts_start.unwrap_or(0.0));
    }
    // Newest first; the order the edits came in breaks ties (no timestamps in tests / demo data).
    let order: Vec<usize> = { let mut o: Vec<usize> = (0..out.len()).collect(); o.sort_by(|a, b| { let (fa, fb) = (&out[*a], &out[*b]); fb.last.total_cmp(&fa.last).then(fb.edits.last().cmp(&fa.edits.last())) }); o };
    order.into_iter().map(|i| out[i].clone()).collect()
}

/// `path` shown relative to `cwd` when it lies inside it (forward slashes), else as it is.
pub fn short_path(path: &str, cwd: &str) -> String {
    let (p, c) = (path.replace('\\', "/"), cwd.replace('\\', "/"));
    let c = c.trim_end_matches('/');
    if !c.is_empty() && p.len() > c.len() + 1 && p.get(..c.len()).is_some_and(|h| h.eq_ignore_ascii_case(c)) && p.as_bytes()[c.len()] == b'/' { p[c.len() + 1..].to_string() } else { p }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(id: &str, name: &str, input: Value, ts: &str) -> Value {
        json!({ "type": "assistant", "timestamp": ts, "message": { "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } })
    }
    fn result(id: &str, r: Value, ts: &str) -> Value {
        json!({ "type": "user", "timestamp": ts, "toolUseResult": r, "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": "ok" }] } })
    }

    #[test]
    fn edits_from_input_then_patch() {
        let lines = vec![
            call("t1", "Edit", json!({ "file_path": "C:\\p\\src\\a.rs", "old_string": "let x = 1;", "new_string": "let x = 2;\nlet y = 3;" }), "2026-12-14T10:00:00.000Z"),
            call("t2", "Write", json!({ "file_path": "C:\\p\\new.txt", "content": "one\ntwo\n" }), "2026-12-14T10:00:05.000Z"),
            call("t3", "Read", json!({ "file_path": "C:\\p\\x" }), "2026-12-14T10:00:06.000Z"),
        ];
        let e = parse_lines(&lines);
        assert_eq!(e.len(), 2, "Read is not an edit");
        assert_eq!(e[0].hunks[0].lines, ["-let x = 1;", "+let x = 2;", "+let y = 3;"]);
        assert_eq!((e[0].state, e[0].counts(), e[0].hunks[0].new_start), (State::Running, (2, 1), 0));
        assert_eq!(e[1].hunks[0].lines, ["+one", "+two"]);

        let mut lines = lines;
        lines.push(result("t1", json!({ "filePath": "C:\\p\\src\\a.rs", "structuredPatch": [{ "oldStart": 9, "oldLines": 3, "newStart": 9, "newLines": 4, "lines": [" fn f() {", "-let x = 1;", "+let x = 2;", "+let y = 3;", " }"] }] }), "2026-12-14T10:00:02.500Z"));
        lines.push(result("t2", json!({ "type": "create", "filePath": "C:\\p\\new.txt", "content": "one\ntwo\n", "structuredPatch": [] }), "2026-12-14T10:00:05.400Z"));
        let e = parse_lines(&lines);
        assert_eq!((e[0].state, e[0].hunks[0].old_start, e[0].hunks[0].new_start, e[0].hunks[0].lines.len()), (State::Done, 9, 9, 5));
        assert_eq!(e[0].secs(), Some(2.5));
        assert!(e[1].created && e[1].hunks[0].new_start == 1, "a new file numbers from 1");
        let f = files(&e);
        assert_eq!(f.iter().map(|f| (f.path.as_str(), f.added, f.removed)).collect::<Vec<_>>(), [("C:\\p\\new.txt", 2, 0), ("C:\\p\\src\\a.rs", 2, 1)]);
    }

    #[test]
    fn failed_multi_and_same_file() {
        let lines = vec![
            call("a", "MultiEdit", json!({ "file_path": "C:/p/b.rs", "edits": [{ "old_string": "x", "new_string": "y" }, { "old_string": "p", "new_string": "q\nr" }] }), "2026-12-14T10:00:00Z"),
            call("b", "Edit", json!({ "file_path": "c:\\P\\B.rs", "old_string": "zz", "new_string": "ww" }), "2026-12-14T10:01:00Z"),
            json!({ "type": "user", "timestamp": "2026-12-14T10:01:01Z", "message": { "content": [{ "type": "tool_result", "tool_use_id": "b", "is_error": true, "content": "<tool_use_error>String to replace not found in file.</tool_use_error>" }] } }),
        ];
        let e = parse_lines(&lines);
        assert_eq!(e[0].hunks.len(), 2);
        assert_eq!((e[1].state, e[1].error.as_str()), (State::Failed, "String to replace not found in file."));
        let f = files(&e);
        assert_eq!(f.len(), 1, "same file, other case and slashes");
        assert_eq!((f[0].edits.clone(), f[0].added, f[0].removed, f[0].failed, f[0].running), (vec![0, 1], 3, 2, 1, true));
    }

    #[test]
    fn jsonl_skips_other_lines_and_caps() {
        let big: String = (0..KEEP_LINES + 10).map(|i| format!("l{i}\n")).collect();
        let text = [
            json!({ "type": "user", "message": { "content": "hello" } }).to_string(),
            call("w", "Write", json!({ "file_path": "f", "content": big }), "2026-12-14T10:00:00Z").to_string(),
            "not json".into(),
        ].join("\n");
        let e = parse_jsonl(&text);
        assert_eq!((e.len(), e[0].hunks[0].lines.len(), e[0].cut), (1, KEEP_LINES, 10));
    }

    #[test]
    fn short_paths() {
        assert_eq!(short_path("C:\\Users\\José\\a.rs", "D:/Projects/x"), "C:/Users/José/a.rs", "the folder's length falls inside the é");
        assert_eq!(short_path("D:\\Proj\\src\\a.rs", "d:\\proj"), "src/a.rs");
        assert_eq!(short_path("D:\\Projx\\a.rs", "D:\\Proj"), "D:/Projx/a.rs");
        assert_eq!(short_path("E:/o.rs", ""), "E:/o.rs");
    }
}
