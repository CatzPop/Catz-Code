//! What the user changed by hand (Ctrl+S in the Code tab) in files a chat edited: that chat's next message takes it along (`with_note`), as a text
//! block of its own that starts with `<system-reminder>`, so no feed shows it as the user's words. A message that never goes out gives it back (`given_back`).
//! Which chats edited a file: first by what the app has at hand (`user_saved_now`), then by the whole logs of the same chats and of their subagents
//! (`late_look`, a moment later). Left as it is: a chat that isn't live and was quiet for a day isn't told (two weeks of logs are gigabytes), nor one whose
//! subagent changed the file by a shell command. A save is lost for the note when its answer comes while the app quits, or the app quits within the moment
//! `late_look` takes: the file itself is safe, and quitting shouldn't wait for logs. A message that may not have reached Claude gives its note back, so Claude
//! can hear it twice: better than never.
use super::*;
use crate::ui::editor::line_hunks;
use files::Disk;
use std::collections::VecDeque;

pub(super) fn my_edits_file() -> PathBuf { data_dir().join("my-edits.json") }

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

/// The files the edit tools wrote, by one log (`norm_path`), each with when it was first (0 = not said), and the calls without a result yet, by id.
#[derive(Default)]
struct Log { wrote: HashMap<String, f64>, open: HashMap<String, String> }
impl Log {
    fn feed(&mut self, text: &str) {
        for l in text.lines() {
            let call = l.contains("\"tool_use\"") && ["\"name\":\"Write\"", "\"name\":\"Edit\"", "\"name\":\"MultiEdit\"", "\"name\":\"NotebookEdit\""].iter().any(|n| l.contains(n));
            if !call && !self.open.keys().any(|id| l.contains(id.as_str())) { continue; }
            let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
            for c in e["message"]["content"].as_array().into_iter().flatten() {
                match vstr(c, "type") {
                    Some("tool_use") if vstr(c, "name").is_some_and(crate::code::is_edit_tool) => if let (Some(id), Some(p)) = (vstr(c, "id"), vstr(&c["input"], "file_path").or(vstr(&c["input"], "notebook_path"))) {
                        self.open.insert(id.into(), norm_path(&std::path::Path::new(vstr(&e, "cwd").unwrap_or("")).join(p).to_string_lossy()));
                    },
                    Some("tool_result") => if let Some(p) = vstr(c, "tool_use_id").and_then(|id| self.open.remove(id)) { if c["is_error"].as_bool() != Some(true) { self.wrote.entry(p).or_insert_with(|| vstr(&e, "timestamp").and_then(parse_iso).unwrap_or(0.0)); } },
                    _ => {}
                }
            }
        }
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
/// The saves that wait for it, whether its thread runs, and what it has read so far.
#[derive(Default)]
pub(super) struct Late { saves: VecDeque<Save>, busy: bool, logs: Logs }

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
        // (A thread of its own: messages go out by the queue this runs in.)
        { let mut l = self.my_late.lock().unwrap(); l.saves.push_back(Save { path: path.into(), old: old.clone(), new: new.clone(), told: chats, at }); if std::mem::replace(&mut l.busy, true) { return; } }
        let me = self.me.clone();
        named("my-edits", move || {
            let mut logs = me.upgrade().map(|b| std::mem::take(&mut b.my_late.lock().unwrap().logs)).unwrap_or_default();
            while let Some(b) = me.upgrade() {
                let s = { let mut l = b.my_late.lock().unwrap(); match l.saves.pop_front() { Some(s) => s, None => { (l.busy, l.logs) = (false, logs); return; } } };
                b.late_look(s, &mut logs);
            }
        });
    }
    /// The chats `code_tick` reads that edited the file by their whole log (`code_out` has the newest edits only) or by a subagent's. The first time that is
    /// a few hundred MB, then only what the logs gained.
    fn late_look(&self, s: Save, logs: &mut Logs) {
        let (key, now, snap) = (norm_path(&s.path), now_ms(), self.snapshot.read().unwrap().clone());
        let mut ids: Vec<(&String, f64)> = snap.sessions.iter().map(|s| (&s.session_id, s.last_ts.max(s.started_at), s.live)).filter(|x| x.2 || x.1 > now - 24.0 * 3600e3).map(|x| (x.0, x.1)).collect();
        ids.sort_by(|a, b| b.1.total_cmp(&a.1));
        ids.truncate(40);
        let mut seen = HashSet::new();
        for (id, _) in ids {
            let Some(main) = self.transcripts.lock().unwrap().find(id) else { continue };
            let mut hit = false;
            for f in logs_of(main) {
                if self.quitting.load(Ordering::Relaxed) { return; }
                let st = logs.entry(f.clone()).or_default();
                st.update(&f, "", u64::MAX, |l: &mut Log, text| l.feed(text));
                hit |= st.p.wrote.get(&key).is_some_and(|t| *t <= s.at); // (who wrote it only since knows the user's version)
                seen.insert(f);
            }
            if hit { self.with_my_edits(|m| { let id = self.id_now(id); if !s.told.iter().any(|t| self.id_now(t) == id) { m.saved(&id, &s.path, &s.old, &s.new, s.at); } }); }
        }
        logs.retain(|f, _| seen.contains(f));
    }

    /// Before a message the user typed goes out: a save of just now may still be looked up (`late_look`; the first one takes about a second). No lock held here.
    pub(super) fn wait_my_edits(&self) {
        let t = Instant::now();
        while self.my_late.lock().unwrap().busy && t.elapsed() < Duration::from_secs(2) && !self.quitting.load(Ordering::Relaxed) { std::thread::sleep(Duration::from_millis(15)); }
    }

    /// Stop the turn. The messages that waited behind it are dropped with it; what they told of the user's changes waits for the next one.
    pub(super) fn stop_turn(&self, c: &ChatRef, only_busy: bool) -> bool {
        let (id, mine) = { let mut g = c.lock().unwrap(); if only_busy && !(g.alive && g.busy) { return false; } let m = given_back(&g.queue); g.interrupt(); (g.session_id.clone(), m) };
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
        assert!(write_later_flush(Duration::from_secs(20)));
        assert!(MyEdits::from_json(&read_json(&my_edits_file()).unwrap()).0["new-one"].len() == 3, "a restart keeps it");
        send("new-one", "go").unwrap();
        let n = note(&last(&one)).unwrap(); assert!(n.starts_with("C:\\p\\a.rs\nline 1:") && n.ends_with("- 2\n+ 3"), "{n}");

        // A file only a subagent wrote, and one whose edit the Code tab's list no longer has: told by the logs, once.
        let dir = home.join(".claude/projects/C--p"); let deep = dir.join("two/subagents/workflows/wf_1"); fs::create_dir_all(&deep).unwrap();
        fs::write(dir.join("two.jsonl"), call("t1", "Edit", "C:\\p\\old.rs") + &result("t1", false)).unwrap();
        fs::write(deep.join("agent-1.jsonl"), call("t2", "Write", "C:\\p\\sub.rs") + &result("t2", false)).unwrap();
        let told = |n: usize| { let m = b.my_edits.lock().unwrap(); m.0.get("two").is_some_and(|v| v.len() == n) };
        let by_logs = |path: &str, n: usize| (0..100).any(|_| {
            // (The app's own passes write the list of chats too.)
            { let mut s = b.snapshot.write().unwrap(); let mut x = (**s).clone(); if !x.sessions.iter().any(|s| s.session_id == "two") { x.sessions.push(SessionView { session_id: "two".into(), bg_id: None, remote_url: None, kind: "dashboard".into(), name: "two".into(), cwd: "C:\\p".into(), live: true, level: Level::Ready, label: String::new(), wait: Wait::None, last_activity: None, last_ts: 0.0, started_at: 0.0, tokens_today: None, cost_usd: None, tokens_total: None, model: None, agents_running: 0, context_pct: None, is_our_chat: true, saved_model: None, saved_effort: None, credit: false, saved_billing: None, add_dirs: vec![], branch: None, board_step: None, board_gone: false, recap: None }); } *s = Arc::new(x); }
            save(path, "1\n", "2\n");
            for _ in 0..500 { if !b.my_late.lock().unwrap().busy { break; } std::thread::sleep(Duration::from_millis(10)); }
            told(n)
        });
        assert!(by_logs("C:\\p\\sub.rs", 1) && by_logs("C:\\p\\old.rs", 2));
        save("C:\\p\\none.rs", "1\n", "2\n"); while b.my_late.lock().unwrap().busy { std::thread::sleep(Duration::from_millis(10)); }
        // Written only after the user's save.
        use std::io::Write;
        fs::OpenOptions::new().append(true).open(dir.join("two.jsonl")).unwrap().write_all((call("t9", "Write", "C:\\p\\later.rs") + &result("t9", false).replace("\"type\":\"user\"", "\"type\":\"user\",\"timestamp\":\"2999-01-01T00:00:00.000Z\"")).as_bytes()).unwrap();
        save("C:\\p\\later.rs", "1\n", "2\n"); b.wait_my_edits();
        assert!(!b.my_late.lock().unwrap().busy && told(2), "a file nobody wrote, or not yet");
        send("two", "/c/p/sub.rs is wrong").unwrap();
        assert!(note(&last(&b.chats.get("two").unwrap())).unwrap().starts_with("C:\\p\\sub.rs\nline 1:"));

        // Its process is gone: not sent, so it stays.
        assert!(b.my_edits.lock().unwrap().0.contains_key("idle"));
        assert!(send("idle", "hi").is_err() && b.my_edits.lock().unwrap().0["idle"].len() == 1);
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
    fn result(id: &str, bad: bool) -> String { json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": bad, "content": "x" }] } }).to_string() + "\n" }

    #[test]
    fn a_log_says_what_was_written() {
        let mut l = Log::default();
        l.feed(&(call("t1", "Edit", "C:/p/A.rs") + &call("t2", "Write", "b.rs") + &call("t3", "Edit", "C:\\p\\no.rs") + &call("t4", "Read", "C:\\p\\read.rs") + &result("t1", false) + &result("t3", true) + &result("t4", false)));
        assert_eq!(l.wrote, HashMap::from([("c:\\p\\a.rs".to_string(), 0.0)]));
        l.feed(&result("t2", false)); // (it comes with a later read)
        assert!(l.wrote.contains_key("c:\\p\\b.rs") && l.wrote.len() == 2 && l.open.is_empty());
    }
}
