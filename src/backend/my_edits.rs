//! What the user changed by hand (Ctrl+S in the Code tab) in files a chat edited: that chat's next message takes it along (`with_note`), as a text
//! block of its own that starts with `<system-reminder>`, so no feed shows it as the user's words. A message that never goes out gives it back (`given_back`).
use super::*;
use crate::ui::editor::line_hunks;
use files::Disk;

pub(super) fn my_edits_file() -> PathBuf { data_dir().join("my-edits.json") }

const HEAD: &str = "<system-reminder>\nThe user changed these files by hand in the app's editor since their last message to you. The changes are the user's own and they stay: don't undo them, and read a file again before you change it.\n";
const TAIL: &str = "\n</system-reminder>";
/// Characters of old and new text shown per file, and per line.
const SHOWN: usize = 500;
const LINE: usize = 160;
/// Files shown with their lines; of the others only the names.
const FILES: usize = 8;
/// Kept per chat, and for how long: most chats a file was edited by never get another message.
const KEPT: usize = 40;
const DAYS: f64 = 14.0;

/// One file's change, in words (`text`; `path` is empty when it came back out of a message). `was` = the text before it and the hash of the one after:
/// the next save goes on from there. Not in the file, so after a restart the next save is told by itself.
#[derive(Clone, Debug)]
pub(super) struct Mine { path: String, text: String, at: f64, was: Option<(Arc<Disk>, u64)> }

/// By chat, oldest first.
#[derive(Default)]
pub(super) struct MyEdits(HashMap<String, Vec<Mine>>);

impl MyEdits {
    pub fn saved(&mut self, chat: &str, path: &str, old: &Arc<Disk>, new: &Arc<Disk>, now: f64) {
        let v = self.0.entry(chat.into()).or_default();
        // Saved again and nobody else wrote it in between: one change, from before the first save.
        let before = v.iter().rposition(|m| norm_path(&m.path) == norm_path(path)).filter(|&i| v[i].was.as_ref().is_some_and(|w| w.1 == old.hash)).and_then(|i| v.remove(i).was).map_or_else(|| old.clone(), |w| w.0);
        if let Some(text) = say(path, &before.raw, &new.raw) { v.push(Mine { path: path.into(), text, at: now, was: Some((before, new.hash)) }); }
        if v.len() > KEPT { v.remove(0); }
        self.0.retain(|_, v| { v.retain(|m| m.at > now - DAYS * 86400e3); !v.is_empty() });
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
    let names = format!("Changed before that: {}", mine[..more].iter().map(|m| m.text.lines().next().unwrap_or("")).collect::<Vec<_>>().join(", "));
    if more > 0 { note.insert(0, &names); }
    let mut blocks = vec![json!({ "type": "text", "text": format!("{HEAD}\n{}{TAIL}", note.join("\n\n")) })];
    match content { Value::Array(a) => blocks.extend(a), s => blocks.push(json!({ "type": "text", "text": s })) }
    json!(blocks)
}
/// Is this text block such a note? Its words.
pub(super) fn note_of(block: &Value) -> Option<&str> { vstr(block, "text")?.strip_prefix(HEAD)?.strip_suffix(TAIL).map(str::trim) }
/// The notes in messages that don't go out.
pub(super) fn given_back<'a>(msgs: impl IntoIterator<Item = &'a Value>) -> Vec<Mine> {
    msgs.into_iter().filter_map(Value::as_array).flatten().filter_map(note_of).map(|t| Mine { path: String::new(), text: t.into(), at: now_ms(), was: None }).collect()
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
        let (key, snap) = (norm_path(path), self.snapshot.read().unwrap().clone());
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
        if chats.is_empty() { return; }
        self.with_my_edits(|m| for id in chats.iter().map(|c| self.id_now(c)).collect::<HashSet<_>>() { m.saved(&id, path, old, new, now_ms()); });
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
        for _ in 0..50 { save("C:\\p\\b.rs", "2\n", "3\n"); if b.my_edits.lock().unwrap().0["new-one"].len() > 1 { break; } }
        assert!(write_later_flush(Duration::from_secs(20)));
        assert!(MyEdits::from_json(&read_json(&my_edits_file()).unwrap()).0["new-one"].len() == 2, "a restart keeps it");
        send("new-one", "go").unwrap();
        let n = note(&last(&one)).unwrap(); assert!(n.starts_with("C:\\p\\a.rs\nline 1:") && n.ends_with("- 2\n+ 3"), "{n}");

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
        assert!(c[1] == json!({ "type": "text", "text": "hi" }) && note.starts_with("<system-reminder>") && note.contains("before that: f0, f1\n") && note.contains("f9\nline 1:\n- one") && note.matches("</system-reminder").count() == 1, "{note}");
        let pic = with_note(json!([{ "type": "image" }, { "type": "text", "text": "look" }]), &m);
        assert!(pic[0] == c[0] && pic[1]["type"] == "image" && pic[2]["text"] == "look");
        let back = given_back([&json!("plain"), &c]);
        assert!(back.len() == 1 && back[0].text.contains("f9\nline 1:"));
        assert_eq!(given_back([&with_note(json!("again"), &back)])[0].text, back[0].text);
    }
}
