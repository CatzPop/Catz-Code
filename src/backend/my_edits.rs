//! What the user changed by hand (Ctrl+S in the Code tab) in files a chat edited: that chat's next message takes it along (`with_note`), as a text
//! block of its own that starts with `<system-reminder>`, so no feed shows it as the user's words. A message that never goes out gives it back (`given_back`).
//! Which chats edited a file: first by what the app has at hand (`user_saved_now`), then by the whole logs of the same chats and of their subagents
//! (`late_look`, a moment later). A subagent's log has only the text of its shell commands, not what they changed (`toolUseResult`), and once the user saved,
//! the file's time is the user's: so the text decides (`changes::wrote_by_text`), and a chat whose subagent's script only read the file is told too.
//! Such a command counts from its start, also while it runs. A save made before the app knows its chats waits for the next save or message.
//! Left as it is: a chat that isn't live and was quiet for a day isn't told (two weeks of logs are gigabytes); nor one whose subagent changed the file by a
//! command that doesn't name it (`python fix.py`, `git checkout`), or that changed it by the shell itself longer ago than `code_tick` reads back (8 MB). A save is
//! lost for the note when its answer comes while the app quits: the file itself is safe. One `late_look` isn't through with then waits for the next start
//! (`keep_late`). A message waits 2 s at most, for the logs of its own chat only, and those are read first; when they take longer, the next message has the note.
//! A message that may not have reached Claude gives its note back, so Claude can hear it twice: better than never.
use super::*;
use crate::ui::editor::line_hunks;
use files::Disk;
use std::collections::VecDeque;

pub(super) fn my_edits_file() -> PathBuf { data_dir().join("my-edits.json") }
/// The saves `late_look` wasn't through with when the app quit.
pub(super) fn my_late_file() -> PathBuf { data_dir().join("my-edits-late.json") }
/// They are in memory now. (Left there, a crash would tell them twice.)
pub(super) fn late_taken() { if !is_unread(&my_late_file()) { let _ = fs::remove_file(my_late_file()); } }

const HEAD: &str = "<system-reminder>\nThe user changed these files by hand in the app's editor since their last message to you. The changes are the user's own and they stay: don't undo them, and read a file again before you change it.\n";
const TAIL: &str = "\n</system-reminder>";
/// In front of the files that are only named, one a line.
const BEFORE: &str = "Changed before that:";
/// Characters of old and new text shown per file, and per line.
const SHOWN: usize = 500;
const LINE: usize = 160;
/// Files shown with their lines; of the others only the names.
const FILES: usize = 8;
/// Kept per chat, and for how long: most chats a file was edited by never get another message.
const KEPT: usize = 40;
const DAYS: f64 = 14.0;

/// One file's change, in words (`text`, no empty line in it; only the path when it came back as one of `BEFORE`). `was` = the text before it and the hash of the one after:
/// the next save goes on from there. Not in the file, so after a restart the next save is told by itself.
#[derive(Clone, Debug)]
pub(super) struct Mine { path: String, text: String, at: f64, was: Option<(Arc<Disk>, u64)> }

/// By chat, oldest first.
#[derive(Default)]
pub(super) struct MyEdits(HashMap<String, Vec<Mine>>);

impl MyEdits {
    /// `at` = when it was saved: one found late goes in front of the newer ones.
    pub fn saved(&mut self, chat: &str, path: &str, old: &Arc<Disk>, new: &Arc<Disk>, at: f64) {
        let v = self.0.entry(chat.into()).or_default();
        // Saved again and nobody else wrote it in between: one change, from before the first save.
        let before = v.iter().rposition(|m| norm_path(&m.path) == norm_path(path)).filter(|&i| v[i].was.as_ref().is_some_and(|w| w.1 == old.hash)).and_then(|i| v.remove(i).was).map_or_else(|| old.clone(), |w| w.0);
        if let Some(text) = say(path, &before.raw, &new.raw) { let i = v.iter().rposition(|m| m.at <= at).map_or(0, |i| i + 1); v.insert(i, Mine { path: path.into(), text, at, was: Some((before, new.hash)) }); }
        if v.len() > KEPT { v.remove(0); }
        self.0.retain(|_, v| { v.retain(|m| m.at > at - DAYS * 86400e3); !v.is_empty() });
    }
    /// Everything for the chat that has or had these ids.
    pub fn take(&mut self, ids: &[&str]) -> Vec<Mine> { ids.iter().filter_map(|i| self.0.remove(*i)).flatten().collect() }
    pub fn put_back(&mut self, chat: &str, mine: Vec<Mine>) { if !mine.is_empty() { self.0.entry(chat.into()).or_default().splice(0..0, mine); } }
    pub fn rename(&mut self, old: &str, new: &str) { let v = self.take(&[old]); self.put_back(new, v); }
    pub fn to_json(&self) -> Value { self.0.iter().map(|(id, v)| (id.clone(), v.iter().map(|m| json!({ "path": m.path, "text": m.text, "at": m.at })).collect())).collect::<serde_json::Map<String, Value>>().into() }
    pub fn from_json(v: &Value) -> MyEdits {
        MyEdits(v.as_object().into_iter().flatten().map(|(id, l)| (id.clone(), l.as_array().into_iter().flatten().filter_map(|m| Some(Mine { path: vstr(m, "path")?.into(), text: vstr(m, "text")?.into(), at: m["at"].as_f64()?, was: None })).collect::<Vec<_>>())).filter(|x| !x.1.is_empty()).collect())
    }
    /// The file, read late: what it holds is older than what this run gathered.
    pub fn merge_under(&mut self, saved: MyEdits, renamed: &[(String, String)]) { for (id, v) in saved.0 { let id = renamed.iter().find(|r| r.0 == id).map_or(id, |r| r.1.clone()); self.put_back(&id, v); } }
}

/// `path` and what became of its lines, by the numbers they have now; None = nothing changed (but line ends).
fn say(path: &str, old: &str, new: &str) -> Option<String> {
    let (a, b) = (old.replace("\r\n", "\n"), new.replace("\r\n", "\n"));
    let hunks = line_hunks(&a, &b);
    let lines = |s: &str| if s.is_empty() { vec![] } else { s.split('\n').map(|l| l.replace("</system-reminder", "<\\/system-reminder")).collect::<Vec<_>>() };
    let (x, y) = (lines(&a), lines(&b));
    let (mut out, mut left) = (path.to_string(), SHOWN);
    if hunks.is_empty() { return None; }
    for (i, (p, q)) in hunks.iter().enumerate() {
        if left < 40 { out.push_str(&format!("\n… and {} more places, the last at line {}", hunks.len() - i, hunks[hunks.len() - 1].1.start + 1)); break; }
        let (was, is) = (&x[p.start.min(x.len())..p.end.min(x.len())], &y[q.start.min(y.len())..q.end.min(y.len())]);
        out.push_str(&if is.is_empty() { format!("\nremoved after line {}:", q.start) } else if is.len() == 1 { format!("\nline {}:", q.start + 1) } else { format!("\nlines {}-{}:", q.start + 1, q.start + is.len()) });
        // (A long change leaves room for a few of those after it, and its old lines for the new ones.)
        let share = left / (hunks.len() - i).min(4);
        let used = side(&mut out, '-', was, if is.is_empty() { share } else { share / 2 });
        left -= (used + side(&mut out, '+', is, share.saturating_sub(used))).min(left);
    }
    Some(out)
}
/// The lines as far as `room` goes (at least a bit of the first one); gives back the characters used.
fn side(out: &mut String, sign: char, lines: &[String], room: usize) -> usize {
    let mut used = 0;
    for (i, l) in lines.iter().enumerate() {
        let (len, most) = (l.chars().count(), LINE.min(room.max(40)));
        if i > 0 && used + len.min(most) > room { out.push_str(&format!("\n{sign} … {} more lines", lines.len() - i)); break; }
        out.push_str(&format!("\n{sign} {}", l.chars().take(most).collect::<String>()));
        if len > most { out.push('…'); }
        used += len.min(most) + 1;
    }
    used
}

/// The message with the note on what the user changed in front. The user's words stay the last block: that is the one Claude Code reads as the prompt.
pub(super) fn with_note(content: Value, mine: &[Mine]) -> Value {
    if mine.is_empty() { return content; }
    let more = mine.len().saturating_sub(FILES);
    let mut note: Vec<&str> = mine[more..].iter().map(|m| m.text.as_str()).collect();
    let names = format!("{BEFORE}\n{}", mine[..more].iter().map(|m| m.text.lines().next().unwrap_or("")).collect::<Vec<_>>().join("\n"));
    if more > 0 { note.insert(0, &names); }
    let mut blocks = vec![json!({ "type": "text", "text": format!("{HEAD}\n{}{TAIL}", note.join("\n\n")) })];
    match content { Value::Array(a) => blocks.extend(a), s => blocks.push(json!({ "type": "text", "text": s })) }
    json!(blocks)
}
/// Is this text block such a note? Its words.
pub(super) fn note_of(block: &Value) -> Option<&str> { vstr(block, "text")?.strip_prefix(HEAD)?.strip_suffix(TAIL).map(str::trim) }
/// The notes in messages that don't go out, file by file as they went in.
pub(super) fn given_back<'a>(msgs: impl IntoIterator<Item = &'a Value>) -> Vec<Mine> {
    msgs.into_iter().filter_map(Value::as_array).flatten().filter_map(note_of).flat_map(|t| t.split("\n\n"))
        .flat_map(|t| match t.strip_prefix(BEFORE) { Some(names) => names.trim().lines().collect(), None => vec![t] })
        .map(|t| Mine { path: t.lines().next().unwrap_or("").into(), text: t.into(), at: now_ms(), was: None }).collect()
}

/// Is this message a command, which has to stand alone? Not when it starts with a path (`/c/work/a.rs is wrong`); `/apps/web:deploy` is a skill.
pub(super) fn is_command(text: &str) -> bool {
    text.strip_prefix('/').is_some_and(|t| { let w = t.split_whitespace().next().unwrap_or(""); !w.contains('/') || w.split_once(':').is_some_and(|(_, n)| n.starts_with(char::is_alphabetic) && !n.contains(['.', '/', '\\'])) })
}

/// A shell command that may have written files.
struct Cmd { text: String, cwd: String, ps: bool, /** when it began (0 = not said) */ at: f64 }
enum Call { /** `norm_path` */ File(String), Shell(Cmd) }
/// The files the edit tools wrote, by one log (`norm_path`), each with when it was first (0 = not said), of a subagent's (`sub`) also its shell commands,
/// and the calls without a result yet, by id.
#[derive(Default)]
struct Log { wrote: HashMap<String, f64>, ran: Vec<Cmd>, open: HashMap<String, Call> }
impl Log {
    fn feed(&mut self, text: &str, sub: bool) {
        for l in text.lines() {
            let has = |n: &str| l.contains(n);
            let call = has("\"tool_use\"") && (["\"name\":\"Write\"", "\"name\":\"Edit\"", "\"name\":\"MultiEdit\"", "\"name\":\"NotebookEdit\""].into_iter().any(has) || sub && ["\"name\":\"Bash\"", "\"name\":\"PowerShell\""].into_iter().any(has));
            if !call && !self.open.keys().any(|id| l.contains(id.as_str())) { continue; }
            let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
            // (A subagent's log has its calls once more in `api-request-blob` lines, without time and folder.)
            if !matches!(vstr(&e, "type"), Some("assistant" | "user")) { continue; }
            let (cwd, at) = (vstr(&e, "cwd").unwrap_or(""), vstr(&e, "timestamp").and_then(parse_iso).unwrap_or(0.0));
            for c in e["message"]["content"].as_array().into_iter().flatten() {
                match vstr(c, "type") {
                    Some("tool_use") => if let (Some(id), Some(name)) = (vstr(c, "id"), vstr(c, "name")) {
                        let (inp, ps) = (&c["input"], name == "PowerShell");
                        if crate::code::is_edit_tool(name) { if let Some(p) = vstr(inp, "file_path").or(vstr(inp, "notebook_path")) { self.open.insert(id.into(), Call::File(norm_path(&std::path::Path::new(cwd).join(p).to_string_lossy()))); } }
                        else if sub && crate::changes::is_shell(name) { if let Some(t) = vstr(inp, "command").filter(|t| crate::changes::may_write(t, cwd, ps)) { self.open.insert(id.into(), Call::Shell(Cmd { text: t.into(), cwd: cwd.into(), ps, at })); } }
                    },
                    Some("tool_result") => if let Some(call) = vstr(c, "tool_use_id").and_then(|id| self.open.remove(id)) {
                        let bad = c["is_error"].as_bool() == Some(true);
                        match call {
                            Call::File(p) => if !bad { self.wrote.entry(p).or_insert(at); },
                            // One that ended with an error did run (`sed -i ... && cargo test`), one the user said no to didn't.
                            Call::Shell(r) => if !bad || vstr(c, "content").or(vstr(&c["content"][0], "text")).is_some_and(|t| t.starts_with("Exit code")) { self.ran.push(r); },
                        }
                    },
                    _ => {}
                }
            }
        }
    }
    /// Did it write `path` before `at`? (Who wrote it only since knows the user's version.) A command counts from its start, also one that still runs or was
    /// stopped: the `sed -i` in front of a long test is done at once.
    fn wrote(&self, path: &str, at: f64) -> bool {
        self.wrote.get(&norm_path(path)).is_some_and(|t| *t <= at) || self.ran.iter().chain(self.open.values().filter_map(|c| match c { Call::Shell(r) => Some(r), Call::File(_) => None })).any(|r| r.at <= at && crate::changes::wrote_by_text(&r.text, &r.cwd, r.ps, path))
    }
}
type Logs = HashMap<PathBuf, TailState<Log>>;
/// A chat's log and those of its subagents (a workflow's lie deeper).
fn logs_of(main: PathBuf) -> Vec<PathBuf> {
    let (mut out, mut dirs) = (vec![], vec![(main.with_extension("").join("subagents"), 0)]);
    while let Some((d, deep)) = dirs.pop() {
        for e in fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) { if deep < 3 { dirs.push((p, deep + 1)); } } else if p.extension().is_some_and(|x| x == "jsonl") { out.push(p); }
        }
    }
    out.push(main);
    out
}

/// A save for `late_look`, made `at`; `told` = the chats that have it already.
struct Save { path: String, old: Arc<Disk>, new: Arc<Disk>, told: HashSet<String>, at: f64 }
/// The saves that wait for it (the first one until it is through with that), whether its thread runs, the chats it has looked at for the first one, the chat a
/// message waits for (looked at before the others), and what it has read so far.
#[derive(Default)]
pub(super) struct Late { saves: VecDeque<Arc<Save>>, busy: bool, done: HashSet<String>, first: Option<String>, logs: Logs }
impl Late {
    /// The saves, each with the chats that need no look for it any more.
    fn to_json(&self) -> Value {
        json!({ "saves": self.saves.iter().enumerate().map(|(i, s)| json!({ "path": s.path, "at": s.at, "told": s.told.iter().chain(self.done.iter().filter(|_| i == 0)).collect::<HashSet<_>>(), "old": [s.old.hash, s.old.raw], "new": [s.new.hash, s.new.raw] })).collect::<Vec<_>>() })
    }
    /// Those of the last run, read late. (At the end: `done` is of the first one.)
    pub fn take_in(&mut self, last: Late) { self.saves.extend(last.saves); }
    pub fn from_json(v: &Value) -> Late {
        let disk = |v: &Value| Some(Arc::new(Disk { hash: v[0].as_u64()?, raw: v[1].as_str()?.into(), enc: files::Enc::Utf8 }));
        Late { saves: v["saves"].as_array().into_iter().flatten().filter_map(|s| Some(Arc::new(Save { path: vstr(s, "path")?.into(), old: disk(&s["old"])?, new: disk(&s["new"])?, told: s["told"].as_array()?.iter().filter_map(|t| t.as_str().map(String::from)).collect(), at: s["at"].as_f64()? }))).collect(), ..Default::default() }
    }
}

impl Backend {
    /// Change the list, and have it written.
    pub(super) fn with_my_edits<T>(&self, f: impl FnOnce(&mut MyEdits) -> T) -> T {
        let mut g = self.my_edits.lock().unwrap();
        let none = g.0.is_empty();
        let r = f(&mut g);
        // (Under the lock, so the last one written is the newest. No IO: a thread writes it.)
        if !PASSIVE.load(Ordering::Relaxed) && !(none && g.0.is_empty()) { write_later(my_edits_file(), g.to_json()); }
        r
    }
    /// The id a chat has now. Ask with `my_edits` locked: `on_remap` notes a new id before it renames the list.
    fn id_now(&self, id: &str) -> String { renamed_ids(&self.phone_remap.lock().unwrap()).into_iter().find(|r| r.0 == id).map_or_else(|| id.into(), |r| r.1) }

    pub(super) fn give_back(&self, chat: &str, mine: Vec<Mine>) { if !mine.is_empty() { self.with_my_edits(|m| m.put_back(&self.id_now(chat), mine)); } }

    /// Ctrl+S wrote `path`: `old` is what the file held right before, `new` what it holds now.
    pub fn user_saved(&self, path: String, old: Arc<Disk>, new: Arc<Disk>) { self.job(move |b| b.user_saved_now(&path, &old, &new)); }
    pub(super) fn user_saved_now(&self, path: &str, old: &Arc<Disk>, new: &Arc<Disk>) {
        let (key, at, snap) = (norm_path(path), now_ms(), self.snapshot.read().unwrap().clone());
        let is = |p: &str, cwd: &str| norm_path(&std::path::Path::new(cwd).join(p).to_string_lossy()) == key;
        let code = self.code_out.lock().unwrap().1.clone();
        let cwd = |id: &str| snap.sessions.iter().find(|s| s.session_id == id).map_or("", |s| s.cwd.as_str());
        let mut chats: HashSet<String> = code.iter().filter(|(id, e)| e.iter().any(|e| e.state != crate::code::State::Failed && is(&e.path, cwd(id)))).map(|(id, _)| id.clone()).collect();
        chats.extend(self.shell_out.lock().unwrap().iter().filter(|(id, v)| v.iter().any(|p| is(p, cwd(id)))).map(|(id, _)| id.clone()));
        // A call that landed just now may not have been read from the log yet.
        for c in self.chats.all() {
            let g = c.lock().unwrap();
            if g.file_calls.iter().any(|f| f.state != crate::chat::CallState::Failed && f.view.as_ref().and_then(|v| v.path.as_deref()).is_some_and(|p| is(p, &g.cwd))) { chats.insert(g.session_id.clone()); }
        }
        if !chats.is_empty() { self.with_my_edits(|m| for id in chats.iter().map(|c| self.id_now(c)).collect::<HashSet<_>>() { m.saved(&id, path, old, new, at); }); }
        self.my_late.lock().unwrap().saves.push_back(Arc::new(Save { path: path.into(), old: old.clone(), new: new.clone(), told: chats, at }));
        self.start_late();
    }
    /// Look the waiting saves up, on a thread of its own: messages go out by the queue `user_saved_now` runs in. Not before the app knows its chats: they wait
    /// for the next save or message then.
    fn start_late(&self) {
        if !self.snapshot.read().unwrap().ready { return; }
        { let mut l = self.my_late.lock().unwrap(); if l.saves.is_empty() || std::mem::replace(&mut l.busy, true) { return; } }
        let me = self.me.clone();
        named("my-edits", move || {
            let mut logs = me.upgrade().map(|b| std::mem::take(&mut b.my_late.lock().unwrap().logs)).unwrap_or_default();
            while let Some(b) = me.upgrade() {
                let s = { let mut l = b.my_late.lock().unwrap(); match l.saves.front() { Some(s) => s.clone(), None => { (l.busy, l.logs) = (false, logs); return; } } };
                if !b.late_look(&s, &mut logs) { return; }
                let mut l = b.my_late.lock().unwrap();
                l.saves.pop_front(); l.done.clear();
            }
        });
    }
    /// The chats `code_tick` reads that edited the file by their whole log (`code_out` has the newest edits only) or by a subagent's. The first time that is
    /// a few hundred MB, then only what the logs gained. False = the app quits: `s` stays in the list (`keep_late`).
    fn late_look(&self, s: &Save, logs: &mut Logs) -> bool {
        // (The day before the save: it can be of the last run.)
        let (now, snap) = (s.at.min(now_ms()), self.snapshot.read().unwrap().clone());
        let mut ids: Vec<(&String, f64)> = snap.sessions.iter().map(|s| (&s.session_id, s.last_ts.max(s.started_at), s.live)).filter(|x| x.2 || x.1 > now - 24.0 * 3600e3).map(|x| (x.0, x.1)).collect();
        ids.sort_by(|a, b| b.1.total_cmp(&a.1));
        ids.truncate(40);
        let mut ids: VecDeque<String> = ids.into_iter().map(|x| x.0.clone()).collect();
        let mut seen = HashSet::new();
        loop {
            let first = { let l = self.my_late.lock().unwrap(); l.first.as_ref().map(|f| self.id_now(f)).filter(|f| !l.done.contains(f)) };
            let id = match first { Some(f) => { ids.retain(|i| self.id_now(i) != f); f } None => match ids.pop_front() { Some(i) => i, None => break } };
            // (One that got a new id can be in the list by both.)
            if self.my_late.lock().unwrap().done.contains(&self.id_now(&id)) { continue; }
            let main = self.transcripts.lock().unwrap().find(&id);
            let (all, mut hit) = (main.map(logs_of).unwrap_or_default(), false);
            let subs = all.len().saturating_sub(1);
            for (i, f) in all.into_iter().enumerate() {
                if self.quitting.load(Ordering::Relaxed) { return false; }
                let sub = i < subs; // (the chat's own is the last)
                let st = logs.entry(f.clone()).or_default();
                st.update(&f, "", u64::MAX, |l: &mut Log, text| l.feed(text, sub));
                hit = hit || st.p.wrote(&s.path, s.at);
                seen.insert(f);
            }
            // (Told and noted as looked at in one go: `keep_late` takes the list by the same lock.)
            let mut l = self.my_late.lock().unwrap();
            if self.quitting.load(Ordering::Relaxed) { return false; }
            if hit { self.with_my_edits(|m| { let id = self.id_now(&id); if !s.told.iter().any(|t| self.id_now(t) == id) { m.saved(&id, &s.path, &s.old, &s.new, s.at); } }); }
            l.done.extend([self.id_now(&id), id]);
        }
        logs.retain(|f, _| seen.contains(f));
        true
    }
    /// The app quits: the saves `late_look` isn't through with go into a file, and are looked up with the first save or typed message of the next run.
    pub(super) fn keep_late(&self) {
        let l = self.my_late.lock().unwrap();
        if !l.saves.is_empty() && !PASSIVE.load(Ordering::Relaxed) { write_later(my_late_file(), l.to_json()); }
    }

    /// Before a message the user typed goes out to `chat`: a save of just now may still be looked up (`late_look`; all chats take about a second the first time,
    /// so this one's turn comes first). No lock held here.
    pub(super) fn wait_my_edits(&self, chat: &str) {
        let (t, id) = (Instant::now(), self.id_now(chat));
        self.my_late.lock().unwrap().first = Some(id.clone());
        // (Started here: those of the last run.)
        let waits = || { self.start_late(); let l = self.my_late.lock().unwrap(); !(l.saves.is_empty() || l.saves.len() == 1 && l.done.contains(&id)) };
        while waits() && t.elapsed() < Duration::from_secs(2) && !self.quitting.load(Ordering::Relaxed) { std::thread::sleep(Duration::from_millis(15)); }
    }

    /// Stop the turn. The messages that waited behind it are dropped with it; what they told of the user's changes waits for the next one.
    pub(super) fn stop_turn(&self, c: &ChatRef, only_busy: bool) -> bool {
        let (id, mine) = { let mut g = c.lock().unwrap(); if only_busy && !(g.alive && g.busy) { return false; } let m = given_back(&g.queue); g.interrupt(); (g.session_id.clone(), m) };
        self.untold(&id);
        self.give_back(&id, mine);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Unsent;
    fn disk(raw: &str) -> Arc<Disk> { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); raw.hash(&mut h); Arc::new(Disk { hash: h.finish(), raw: raw.into(), enc: files::Enc::Utf8 }) }
    fn texts(m: &[Mine]) -> Vec<&str> { m.iter().map(|m| m.text.as_str()).collect() }

    /// Runs the next test with a home of its own: it starts a whole backend, which writes its files.
    #[test]
    fn a_change_goes_out_once_with_the_next_message() {
        use std::os::windows::process::CommandExt;
        let home = std::env::temp_dir().join(format!("catz-my-edits-{}", new_uuid()));
        fs::create_dir_all(&home).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "backend::my_edits::tests::sending_in_a_home_of_its_own", "--ignored", "--nocapture"]).env("CATZ_MY_EDITS_HOME", &home).env("USERPROFILE", &home).env("CLAUDE_BIN", home.join("no-claude.exe")).creation_flags(crate::util::CREATE_NO_WINDOW).output().unwrap();
        let _ = fs::remove_dir_all(&home);
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    #[ignore = "started by a_change_goes_out_once_with_the_next_message, with a home of its own"]
    fn sending_in_a_home_of_its_own() {
        let Some(home) = std::env::var_os("CATZ_MY_EDITS_HOME").map(PathBuf::from) else { return };
        assert_eq!(crate::util::home(), home);
        let b = Backend::new(Arc::new(|| {}));
        let edit = |path: &str, state| crate::code::Edit { tool_id: "t".into(), tool: "Edit".into(), path: path.into(), state, ..Default::default() };
        use crate::code::State::{Done, Failed};
        let chat = |id: &str, busy| { let c = crate::chat::Chat::for_test(id, busy); b.chats.map.lock().unwrap().insert(id.into(), c.clone()); c };
        let (one, _two, _idle) = (chat("one", true), chat("two", true), chat("idle", false));
        // (Each save looks at the edits by itself: the code thread may empty the list in between, as these chats have no log.)
        let save = |path: &str, old: &str, new: &str| {
            let list = [("one", vec![edit("C:/p/a.rs", Done), edit("C:\\p\\b.rs", Done)]), ("two", vec![edit("C:\\p\\a.rs", Failed), edit("C:\\p\\c.rs", Done)]), ("idle", vec![edit("C:\\p\\a.rs", Done)])];
            let mut g = b.code_out.lock().unwrap(); g.1 = Arc::new(list.into_iter().map(|(id, e)| (id.to_string(), Arc::new(e))).collect()); drop(g);
            b.user_saved_now(path, &disk(old), &disk(new));
        };
        let twice = |path: &str, old: &str, new: &str| for _ in 0..50 { save(path, old, new); if b.my_edits.lock().unwrap().0.contains_key("one") { return; } };
        let send = |id: &str, text: &str| b.chat_send_now_x(Some(id), text, &[], None, None, None, vec![], None, None, false, false, false);
        let last = |c: &ChatRef| c.lock().unwrap().queue.back().cloned().unwrap();
        let note = |v: &Value| v[0]["text"].as_str().and_then(|_| note_of(&v[0])).map(String::from);

        // Two files, one note; the chat that never changed one of them (its edit failed) hears nothing.
        twice("C:\\p\\a.rs", "x\n", "y\n"); save("C:\\p\\b.rs", "1\n", "2\n");
        assert!(!b.my_edits.lock().unwrap().0.contains_key("two"));
        send("two", "hi").unwrap(); assert_eq!(last(&b.chats.get("two").unwrap()), json!("hi"));
        // A command goes alone, and the note waits.
        send("one", "/compact").unwrap(); assert_eq!(last(&one), json!("/compact"));
        send("one", "go on").unwrap();
        let first = last(&one);
        assert_eq!(note(&first).unwrap(), "C:\\p\\a.rs\nline 1:\n- x\n+ y\n\nC:\\p\\b.rs\nline 1:\n- 1\n+ 2");
        assert_eq!(first[1]["text"], "go on");
        // Once.
        send("one", "and then").unwrap(); assert_eq!(last(&one), json!("and then"));

        // Stop drops the queue: the next message has it again. So has one that is handed back, and its text alone is in the box.
        assert!(b.stop_turn(&one, true) && one.lock().unwrap().queue.is_empty());
        send("one", "again").unwrap(); let again = last(&one); assert_eq!(note(&again), note(&first));
        one.lock().unwrap().queue.clear();
        assert!(b.hand_back(&Unsent { session_id: "one".into(), queue: vec![again], sending: vec![] }));
        assert_eq!(b.take_failed_sends().pop().unwrap().1, "again");

        // A new id takes it along, also a save that still goes by the old one.
        { b.chats.map.lock().unwrap().remove("one"); one.lock().unwrap().session_id = "new-one".into(); b.chats.map.lock().unwrap().insert("new-one".into(), one.clone()); }
        b.on_remap("one", "new-one");
        for _ in 0..50 { save("C:\\p\\b.rs", "2\n", "3\n"); if b.my_edits.lock().unwrap().0["new-one"].len() > 2 { break; } }
        assert!(write_later_flush(TEST_WAIT));
        assert!(MyEdits::from_json(&read_json(&my_edits_file()).unwrap()).0["new-one"].len() == 3, "a restart keeps it");
        send("new-one", "go").unwrap();
        let n = note(&last(&one)).unwrap(); assert!(n.starts_with("C:\\p\\a.rs\nline 1:") && n.ends_with("- 2\n+ 3"), "{n}");

        // A file only a subagent wrote, and one whose edit the Code tab's list no longer has: told by the logs, once.
        let dir = home.join(".claude/projects/C--p"); let deep = dir.join("two/subagents/workflows/wf_1"); fs::create_dir_all(&deep).unwrap();
        fs::write(dir.join("two.jsonl"), call("t1", "Edit", "C:\\p\\old.rs") + &result("t1", false)).unwrap();
        fs::write(deep.join("agent-1.jsonl"), call("t2", "Write", "C:\\p\\sub.rs") + &result("t2", false)).unwrap();
        let told = |n: usize| { let m = b.my_edits.lock().unwrap(); m.0.get("two").is_some_and(|v| v.len() == n) };
        let by_logs = |path: &str, n: usize| { let from = Instant::now(); loop {
            // (The app's own passes write the list of chats too. `ready`: on a full PC the first pass is late, and until then no save is looked up: they would pile up, and each count as a change.)
            { let mut s = b.snapshot.write().unwrap(); let mut x = (**s).clone(); x.ready = true; if !x.sessions.iter().any(|s| s.session_id == "two") { x.sessions.push(SessionView { session_id: "two".into(), bg_id: None, remote_url: None, kind: "dashboard".into(), name: "two".into(), cwd: "C:\\p".into(), live: true, level: Level::Ready, label: String::new(), wait: Wait::None, last_activity: None, last_ts: 0.0, started_at: 0.0, tokens_today: None, cost_usd: None, tokens_total: None, model: None, agents_running: 0, context_pct: None, is_our_chat: true, saved_model: None, saved_effort: None, credit: false, saved_billing: None, add_dirs: vec![], branch: None, board_step: None, board_gone: false, recap: None }); } *s = Arc::new(x); }
            save(path, "1\n", "2\n");
            while b.my_late.lock().unwrap().busy && from.elapsed() < TEST_WAIT { std::thread::sleep(Duration::from_millis(10)); }
            if told(n) { break true; } else if from.elapsed() > TEST_WAIT { break false; }
            std::thread::sleep(Duration::from_millis(10));
        } };
        assert!(by_logs("C:\\p\\sub.rs", 1) && by_logs("C:\\p\\old.rs", 2));
        save("C:\\p\\none.rs", "1\n", "2\n"); while b.my_late.lock().unwrap().busy { std::thread::sleep(Duration::from_millis(10)); }
        // Written only after the user's save.
        use std::io::Write;
        fs::OpenOptions::new().append(true).open(dir.join("two.jsonl")).unwrap().write_all((call("t9", "Write", "C:\\p\\later.rs") + &result("t9", false).replace("\"type\":\"user\"", "\"type\":\"user\",\"timestamp\":\"2999-01-01T00:00:00.000Z\"")).as_bytes()).unwrap();
        save("C:\\p\\later.rs", "1\n", "2\n"); while b.my_late.lock().unwrap().busy { std::thread::sleep(Duration::from_millis(10)); }
        assert!(told(2), "a file nobody wrote, or not yet");
        send("two", "/c/p/sub.rs is wrong").unwrap();
        assert!(note(&last(&b.chats.get("two").unwrap())).unwrap().starts_with("C:\\p\\sub.rs\nline 1:"));

        // Its process is gone: not sent, so it stays.
        assert!(b.my_edits.lock().unwrap().0.contains_key("idle"));
        assert!(send("idle", "hi").is_err() && b.my_edits.lock().unwrap().0["idle"].len() == 1);

        // A file a subagent's shell command wrote.
        fs::write(deep.join("agent-2.jsonl"), shell("t3", "sed -i s/1/2/ sed.rs && cargo test") + &result("t3", true).replace("\"x\"", "\"Exit code 1\"")).unwrap();
        assert!(by_logs("C:\\p\\sed.rs", 1)); b.with_my_edits(|m| m.take(&["two"]));

        // A message typed right after the save waits until its chat's logs are read, from the PC and from the phone. (A PC under load may use up the 2 s: again then.)
        let two = b.chats.get("two").unwrap();
        { let mut g = two.lock().unwrap(); (g.credit, g.cap_hit) = (true, true); } // (what the phone sends waits in the queue too)
        let quick = || { b.wait_my_edits("two"); while b.my_late.lock().unwrap().busy { std::thread::sleep(Duration::from_millis(5)); } b.with_my_edits(|m| m.take(&["two"])); };
        for phone in [false, true] {
            let noted = (0..10).any(|i| {
                let text = format!("look {phone} {i}");
                quick();
                let hold = b.transcripts.lock().unwrap();
                save("C:\\p\\sub.rs", "1\n", "2\n");
                let there = || two.lock().unwrap().queue.iter().find(|v| v.to_string().contains(&text)).cloned();
                let sent = if phone { let (b, text) = (b.clone(), text.clone()); Some(std::thread::spawn(move || b.phone_send(Some("two"), &text, vec![], None, None, None))) } else { b.chat_queue("two", &text, vec![], None, "two"); None };
                std::thread::sleep(Duration::from_millis(200));
                assert!(there().is_none(), "it didn't wait");
                drop(hold);
                if let Some(t) = sent { t.join().unwrap().unwrap(); }
                let from = Instant::now();
                let v = loop { if let Some(v) = there() { break v; } assert!(from.elapsed() < TEST_WAIT); std::thread::sleep(Duration::from_millis(5)); };
                note(&v).is_some_and(|n| n.starts_with("C:\\p\\sub.rs\nline 1:"))
            });
            assert!(noted, "phone: {phone}");
        }
        // For its own chat only, not for all of them.
        quick();
        { let mut l = b.my_late.lock().unwrap(); l.saves.push_back(Arc::new(Save { path: "x".into(), old: disk("1"), new: disk("2"), told: HashSet::new(), at: 1.0 })); l.busy = true; l.done.insert("two".into()); }
        let took = |id: &str| { let t = Instant::now(); b.wait_my_edits(id); t.elapsed() };
        assert!(took("one") >= Duration::from_secs(2));
        assert!((0..10).any(|_| took("two") < Duration::from_secs(1)));
        // Those of the last run wait until the app knows its chats. (Its own passes fill the list too.)
        assert!((0..50).any(|_| {
            { let mut l = b.my_late.lock().unwrap(); (l.busy, l.done) = (false, HashSet::new()); }
            *b.snapshot.write().unwrap() = Arc::new(Snapshot::default()); b.start_late();
            let waits = !b.my_late.lock().unwrap().busy;
            { let mut s = b.snapshot.write().unwrap(); let mut x = (**s).clone(); x.ready = true; *s = Arc::new(x); }
            waits
        }));
        let idle = || while { b.wait_my_edits("two"); let l = b.my_late.lock().unwrap(); l.busy || !l.saves.is_empty() } { std::thread::sleep(Duration::from_millis(5)); };
        idle();

        // A chat with a new id, in the list by both, is told once.
        fs::create_dir_all(dir.join("two-new/subagents")).unwrap(); fs::copy(dir.join("two.jsonl"), dir.join("two-new.jsonl")).unwrap(); fs::copy(deep.join("agent-2.jsonl"), dir.join("two-new/subagents/agent-2.jsonl")).unwrap();
        assert!(by_logs("C:\\p\\sed.rs", 1)); b.with_my_edits(|m| m.take(&["two"]));
        { let mut s = b.snapshot.write().unwrap(); let mut x = (**s).clone(); if let Some(mut v) = x.sessions.iter().find(|s| s.session_id == "two").cloned() { v.session_id = "two-new".into(); x.sessions.push(v); } *s = Arc::new(x); }
        b.phone_remap.lock().unwrap().insert("two".into(), "two-new".into());
        save("C:\\p\\sed.rs", "1\n", "2\n"); idle();
        assert_eq!(b.with_my_edits(|m| m.take(&["two", "two-new"])).len(), 1);
        b.phone_remap.lock().unwrap().clear();

        // The app quits before the logs are read: the next run looks, for a chat it may not have in its list yet, and once.
        { let hold = b.transcripts.lock().unwrap(); save("C:\\p\\sed.rs", "1\n", "2\n"); b.quitting.store(true, Ordering::Relaxed); drop(hold); }
        b.shutdown(false); assert!(write_later_flush(TEST_WAIT));
        assert!(told(0) || !b.my_edits.lock().unwrap().0.contains_key("two"));
        let b = Backend::new(Arc::new(|| {}));
        assert!(!my_late_file().exists() && b.my_late.lock().unwrap().saves.len() == 1);
        let two = crate::chat::Chat::for_test("two", true); b.chats.map.lock().unwrap().insert("two".into(), two.clone());
        b.wait_my_edits("two"); while b.my_late.lock().unwrap().busy { std::thread::sleep(Duration::from_millis(5)); }
        b.chat_queue("two", "after", vec![], None, "two"); assert!(super::super::flush_jobs(&b.jobs, TEST_WAIT));
        assert_eq!(note(&last(&two)).unwrap(), "C:\\p\\sed.rs\nline 1:\n- 1\n+ 2");
        b.shutdown(false); assert!(write_later_flush(TEST_WAIT) && !my_late_file().exists());
    }

    #[test]
    fn a_change_is_told_by_its_lines() {
        assert_eq!(say("a.rs", "one\ntwo\nthree\nfour\n", "one\n2\nthree\nfour\nfive\nsix\n").unwrap(), "a.rs\nline 2:\n- two\n+ 2\nlines 5-6:\n+ five\n+ six");
        assert_eq!(say("a.rs", "one\r\ntwo\r\nthree\r\n", "one\nthree\n").unwrap(), "a.rs\nremoved after line 1:\n- two");
        assert_eq!(say("a.rs", "", "new").unwrap(), "a.rs\nline 1:\n+ new");
        assert_eq!(say("a.rs", "gone", "").unwrap(), "a.rs\nremoved after line 0:\n- gone");
        assert_eq!(say("a.rs", "one\r\n", "one\n"), None);
    }

    #[test]
    fn a_long_change_is_cut() {
        let many = |w: &str, n: usize| (0..n).map(|i| format!("{w} line number {i}\n")).collect::<String>();
        let t = say("a.rs", &many("old", 200), &many("new", 300)).unwrap();
        assert!(t.chars().count() < SHOWN + 200 && t.contains("lines 1-300:\n- old line number 0") && t.contains("\n+ new line number 0") && t.contains("\n- … ") && t.contains(" more lines"), "{t}");
        // Many places, and lines without an end.
        let (a, wide) = (many("x", 90), "é".repeat(9000));
        let b: String = a.lines().enumerate().map(|(i, l)| if i % 3 == 0 { format!("{wide}{i}\n") } else { format!("{l}\n") }).collect();
        let t = say("a.rs", &a, &b).unwrap();
        assert!(t.chars().count() < SHOWN + 500 && t.contains("line 4:") && t.ends_with("the last at line 88"), "{t}");
    }

    #[test]
    fn saves_in_a_row_are_one_change_and_a_change_taken_back_is_none() {
        let (mut m, d) = (MyEdits::default(), ["one\n", "two\n", "three\n", "three\nclaude\n", "three\nmine\n"].map(disk));
        m.saved("c", "C:\\p\\a.rs", &d[0], &d[1], 1.0); m.saved("c", "c:/p/A.rs", &d[1], &d[2], 1.0);
        assert_eq!(texts(&m.0["c"]), ["c:/p/A.rs\nline 1:\n- one\n+ three"]);
        // Claude wrote it in between: its lines aren't the user's.
        m.saved("c", "C:\\p\\a.rs", &d[3], &d[4], 1.0);
        assert_eq!(texts(&m.0["c"])[1], "C:\\p\\a.rs\nline 2:\n- claude\n+ mine");
        m.saved("c", "C:\\p\\a.rs", &d[4], &d[3], 1.0); assert_eq!(m.0["c"].len(), 1);
        m.saved("d", "b", &d[0], &d[1], 1.0); m.saved("d", "b", &d[1], &d[0], 1.0); assert!(!m.0.contains_key("d"));
        // Found late: in front of the newer one, which the next save still goes on from.
        m.saved("l", "b", &d[2], &d[3], 9.0); m.saved("l", "b", &d[0], &d[1], 5.0); m.saved("l", "b", &d[3], &d[4], 10.0);
        assert_eq!(texts(&m.0["l"]), ["b\nline 1:\n- one\n+ two", "b\nline 2:\n+ mine"]); m.take(&["l"]);
        // Nobody writes to that chat any more.
        m.saved("e", "b", &d[0], &d[1], 30.0 * 86400e3); assert_eq!(m.0.keys().collect::<Vec<_>>(), ["e"]);
    }

    #[test]
    fn the_note_is_a_block_of_its_own_and_comes_back_out() {
        let (mut m, d) = (MyEdits::default(), ["one\n", "</system-reminder> two\n"].map(disk));
        for i in 0..10 { m.saved("c", &format!("f{i}"), &d[0], &d[1], now_ms()); }
        let m = MyEdits::from_json(&m.to_json()).take(&["c"]);
        assert_eq!(with_note(json!("hi"), &[]), json!("hi"));
        let c = with_note(json!("hi"), &m);
        let note = c[0]["text"].as_str().unwrap();
        assert!(c[1] == json!({ "type": "text", "text": "hi" }) && note.starts_with("<system-reminder>") && note.contains("before that:\nf0\nf1\n\nf2\nline 1:") && note.contains("f9\nline 1:\n- one") && note.matches("</system-reminder").count() == 1, "{note}");
        let pic = with_note(json!([{ "type": "image" }, { "type": "text", "text": "look" }]), &m);
        assert!(pic[0] == c[0] && pic[1]["type"] == "image" && pic[2]["text"] == "look");
        let back = given_back([&json!("plain"), &c]);
        assert_eq!(back.iter().map(|m| m.path.as_str()).collect::<Vec<_>>(), (0..10).map(|i| format!("f{i}")).collect::<Vec<_>>());
        assert_eq!((back[1].text.as_str(), &back[2].text), ("f1", &m[2].text));
        assert_eq!(with_note(json!("hi"), &back), c, "sent again it says the same");
        // More saved since: every file is still named, each once.
        let mut all = MyEdits::default(); all.put_back("c", back);
        for i in 10..18 { all.saved("c", &format!("f{i}"), &d[0], &d[1], now_ms()); }
        let n = with_note(json!("hi"), &all.take(&["c"]));
        let names = (0..10).map(|i| format!("\nf{i}")).collect::<String>();
        assert!(note_of(&n[0]).unwrap().starts_with(&format!("{BEFORE}{names}\n\nf10\nline 1:")), "{n}");
    }

    #[test]
    fn a_path_is_no_command() {
        for c in ["/compact", "/model opus", "/catz:push a/b.rs", "/apps/web:deploy", "/apps/web:deploy now"] { assert!(is_command(c), "{c}"); }
        for t in ["/c/work/a.rs is wrong", "/c/work/a.rs:12 is wrong", "/src/a.rs: fix this", "/src/a.rs", "go on", "a /compact"] { assert!(!is_command(t), "{t}"); }
    }

    fn call(id: &str, tool: &str, path: &str) -> String { json!({ "type": "assistant", "cwd": "C:\\p", "message": { "content": [{ "type": "tool_use", "id": id, "name": tool, "input": { "file_path": path } }] } }).to_string() + "\n" }
    fn shell(id: &str, cmd: &str) -> String { json!({ "type": "assistant", "cwd": "C:\\p", "message": { "content": [{ "type": "tool_use", "id": id, "name": "Bash", "input": { "command": cmd } }] } }).to_string() + "\n" }
    fn result(id: &str, bad: bool) -> String { json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": bad, "content": "x" }] } }).to_string() + "\n" }

    #[test]
    fn a_log_says_what_was_written() {
        let mut l = Log::default();
        l.feed(&(call("t1", "Edit", "C:/p/A.rs") + &call("t2", "Write", "b.rs") + &call("t3", "Edit", "C:\\p\\no.rs") + &call("t4", "Read", "C:\\p\\read.rs") + &result("t1", false) + &result("t3", true) + &result("t4", false)), false);
        assert_eq!(l.wrote, HashMap::from([("c:\\p\\a.rs".to_string(), 0.0)]));
        l.feed(&result("t2", false), false); // (it comes with a later read)
        assert!(l.wrote.contains_key("c:\\p\\b.rs") && l.wrote.len() == 2 && l.open.is_empty());
    }

    #[test]
    fn a_subagents_log_says_what_its_shell_wrote() {
        let at = |s: String, t: &str| s.replace("\"type\":\"assistant\"", &format!("\"type\":\"assistant\",\"timestamp\":\"2026-12-01T10:00:{t}.000Z\""));
        let no = |id: &str| result(id, true).replace("\"x\"", "\"The user doesn't want to proceed with this tool use.\"");
        let text = at(shell("s1", "sed -i s/a/b/ src/a.rs"), "10") + &result("s1", false) + &at(shell("s2", "sed -i s/a/b/ src/no.rs"), "11") + &no("s2") + &at(shell("s3", "cat src/read.rs"), "12") + &result("s3", false) + &at(shell("s4", "sed -i s/a/b/ src/open.rs && cargo test"), "13");
        // (The same calls again, without their time.)
        let blob = shell("s1", "sed -i s/a/b/ src/a.rs").replace("\"assistant\"", "\"api-request-blob\"") + &result("s1", false).replace("\"type\":\"user\"", "\"type\":\"api-request-blob\"");
        let mut l = Log::default(); l.feed(&(text.clone() + &blob), true);
        let t = |s: &str| parse_iso(&format!("2026-12-01T10:00:{s}.000Z")).unwrap();
        assert!(l.wrote("C:\\p\\src\\a.rs", t("10")) && !l.wrote("C:\\p\\src\\a.rs", t("09")), "only since");
        assert!(l.wrote("C:\\p\\src\\open.rs", t("13")) && !l.wrote("C:\\p\\src\\open.rs", t("12")), "it still runs");
        assert!(["no", "read"].iter().all(|f| !l.wrote(&format!("C:\\p\\src\\{f}.rs"), t("59"))));
        // The chat's own log: `Parser` has its shell's files.
        let mut l = Log::default(); l.feed(&text, false); assert!(l.ran.is_empty() && l.open.is_empty());
    }
}
