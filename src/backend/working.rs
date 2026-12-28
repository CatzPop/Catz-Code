//! Who is working in a project right now. Every chat that works, waits on something or needs the user is on its project's Dev board: a step's chat by
//! its step, any other chat (`loose`) by a card of its own in the Working column, on the PC and the phone. Nothing of it is written to BOARD.md: a step
//! there would hold files, start checks and could block the board. The other chats hear of it in two ways: a message takes a note along on who else
//! works in the same project when that changed since the chat's last note (`with_note`), and `working_file()` always has the list as it is now
//! (`board::note_file` tells every chat to look there). Terminal sessions are on the list, but only dashboard chats are told of it.
use super::*;
use crate::home_layout::{status_of, Status};

/// The list as it is now, all projects.
pub fn working_file() -> PathBuf { data_dir().join("working-now.md") }

const HEAD: &str = "<system-reminder>\nOther Claude chats are at work in this project right now (told by the dashboard, not by the user):\n";
const TAIL: &str = "\n</system-reminder>";
/// Files named per chat in a note (the newest) and in the file.
const FILES: usize = 12;
const FILES_LISTED: usize = 200;
/// The file is written at most this often when something changed, and at least this often: an old time in it means that the dashboard is off.
const SOONEST: Duration = Duration::from_secs(4);
const LATEST: Duration = Duration::from_secs(60);

/// For the system prompt of every chat.
pub fn system_note() -> String {
    format!("Other Claude chats may be working in the same project folder at the same time. The dashboard keeps the list of every chat that is at work now, with its project, what it is about and the files it changed, in `{}` (your own chat is on it too; when the date and time in its first line is more than 5 minutes ago the dashboard is off and the list is old). \
Read it with the Read tool before your first edit of a task and again before you commit. When another chat changed or is about to change the same files, work around it: leave its unfinished edits alone, and tell the user when the two tasks collide. \
The dashboard puts your chat on the Dev board as a card by itself: don't add a step to BOARD.md only to say that you are working.", working_file().display())
}

fn at_work<'a>(snap: &'a Snapshot, project: &'a str) -> impl Iterator<Item = &'a SessionView> {
    snap.sessions.iter().filter(move |s| s.live && status_of(s).active() && project_key(&snap.projects, &s.cwd).as_deref() == Some(project))
}

/// The step whose card in Working stands for this chat. (A step still `[ ]` whose chat stopped or waits is "ready" again: its card is in another column.)
fn step_of(snap: &Snapshot, project: &str, chat: &str) -> Option<u32> {
    use crate::board::TaskState as T;
    snap.board_tasks.get(project)?.iter().find(|(_, t)| !matches!(t.state, T::Done | T::Ready | T::Waiting) && t.session.as_deref() == Some(chat)).map(|(id, _)| *id)
}

/// The chats at work in `project` that no step's card stands for (also one that goes on after its step was ticked off, or that stopped before it marked it): the ones that need the user
/// first, then the oldest first.
pub fn loose<'a>(snap: &'a Snapshot, project: &'a str) -> Vec<&'a SessionView> {
    let mut v: Vec<&SessionView> = at_work(snap, project).filter(|s| step_of(snap, project, &s.session_id).is_none()).collect();
    v.sort_by(|a, b| (status_of(a) != Status::Need).cmp(&(status_of(b) != Status::Need)).then(a.started_at.total_cmp(&b.started_at)).then_with(|| a.session_id.cmp(&b.session_id)));
    v
}

/// One line of someone else's words: no line end, and nothing that could end the note.
fn plain(t: &str, max: usize) -> String { clip(&t.split_whitespace().collect::<Vec<_>>().join(" ").replace('<', "‹"), max) }

/// "08:33", with the day in front when it isn't today (`now`) or is asked for.
fn clock(ts: f64, now: Option<f64>) -> String {
    let off = crate::history::local_offset_ms();
    let day = |t: f64| crate::history::fmt_day(t, off);
    let m = ((ts + off) / 60e3).floor() as i64; let m = m.rem_euclid(1440); let hm = format!("{:02}:{:02}", m / 60, m % 60);
    if now.is_some_and(|n| day(n) == day(ts)) { hm } else { format!("{} {hm}", day(ts)) }
}

/// The chat's line in the file and in a note, with at most `most` files, the ones it came to last first.
fn line(snap: &Snapshot, project: &str, s: &SessionView, most: usize) -> String {
    let state = match status_of(s) { Status::Need => "waits for the user".to_string(), Status::Wait => plain(&s.wait.line(), 80), _ => "working".into() };
    let step = step_of(snap, project, &s.session_id).and_then(|id| Some(format!(", board step {}", snap.boards.get(project)?.step_ref(id)))).unwrap_or_default();
    let since = if s.started_at > 0.0 { format!(", started {}", clock(s.started_at, Some(now_ms()))) } else { String::new() };
    let touched = snap.changes.get(&s.session_id).map_or(&[][..], |c| &c.touched);
    let more = touched.len().saturating_sub(most);
    let files = if touched.is_empty() { "no files changed yet".into() } else { format!("changed {}{}", touched.iter().rev().take(most).map(|f| plain(f, 160)).collect::<Vec<_>>().join(", "), if more > 0 { format!(" and {more} more") } else { String::new() }) };
    format!("- \"{}\"{step}{since}: {state}; {files}", plain(&s.name, 100))
}

/// The others at work in the project of `cwd`: the note for the chat with one of the ids `me`, and which chats it names: it is news
/// when one of them wasn't in the list before.
pub(super) fn note_for(snap: &Snapshot, cwd: &str, me: &[&str]) -> Option<(String, Vec<String>)> {
    let project = project_key(&snap.projects, cwd)?;
    let mut rows: Vec<(&str, String)> = at_work(snap, &project).filter(|s| !me.contains(&s.session_id.as_str())).map(|s| (s.session_id.as_str(), line(snap, &project, s, FILES))).collect();
    if rows.is_empty() { return None; }
    rows.sort();
    let (ids, lines): (Vec<String>, Vec<String>) = rows.into_iter().map(|(id, l)| (id.to_string(), l)).unzip();
    Some((format!("{HEAD}{}\nLeave their unfinished edits alone. The list as it is now: {}{TAIL}", lines.join("\n"), working_file().display()), ids))
}

/// The message with the note in front; the user's words stay the last block.
pub(super) fn with_note(content: Value, note: &str) -> Value {
    let mut blocks = vec![json!({ "type": "text", "text": note })];
    match content { Value::Array(a) => blocks.extend(a), s => blocks.push(json!({ "type": "text", "text": s })) }
    json!(blocks)
}
/// Is this text block such a note? (A message that comes back as a draft leaves it out.)
pub(super) fn is_note(block: &Value) -> bool { vstr(block, "text").is_some_and(|t| t.starts_with(HEAD) && t.ends_with(TAIL)) }

/// The list of all projects, without the time.
fn list(snap: &Snapshot) -> String {
    let mut out = String::new();
    for p in &snap.projects {
        let mut chats: Vec<&SessionView> = at_work(snap, &p.path).collect();
        if chats.is_empty() { continue; }
        chats.sort_by(|a, b| a.started_at.total_cmp(&b.started_at).then_with(|| a.session_id.cmp(&b.session_id)));
        out += &format!("\n## {}\n{}\n", p.path, chats.iter().map(|s| line(snap, &p.path, s, FILES_LISTED)).collect::<Vec<_>>().join("\n"));
    }
    if out.is_empty() { out = "\nNo chat is working.\n".into(); }
    out
}

/// What was written last and when.
#[derive(Default)]
pub(super) struct Written(Option<(String, Instant)>);
impl Written {
    fn due(&self, list: &str, now: Instant) -> bool { self.0.as_ref().is_none_or(|(l, at)| { let ago = now.saturating_duration_since(*at); ago >= LATEST || (l != list && ago >= SOONEST) }) }
}

/// Does this tool call only read the list? It lies outside the chat's folders, and every chat is told to read it: no question to the user.
pub fn reads_list(tool: &str, input: &Value) -> bool { tool == "Read" && vstr(input, "file_path").is_some_and(|p| norm_path(p) == norm_path(&working_file().to_string_lossy())) }

impl Backend {
    /// A message of the chat may not have reached Claude: its next one has the note again.
    pub(super) fn untold(&self, chat: &str) { self.working_told.lock().unwrap().remove(chat); }

    /// Keeps `working_file()` up to date (state thread, never in a read-only copy).
    pub(super) fn working_tick(&self) {
        let list = list(&self.snapshot.read().unwrap().clone());
        let (mut w, now) = (self.working_written.lock().unwrap(), Instant::now());
        if !w.due(&list, now) { return; }
        if let Err(e) = write_atomic(&working_file(), format!("# Claude chats at work, {}\n{list}", clock(now_ms(), None)).as_bytes()) { eprintln!("working-now.md: {e}"); }
        w.0 = Some((list, now)); // (also when it failed: the next try is a minute away at most)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Task, TaskState as T};

    fn snap() -> Snapshot {
        let mut s = Snapshot::default();
        crate::ui::demo_phone_board(&mut s, "board");
        let (mut proto, p) = (s.sessions[1].clone(), s.projects[0].path.clone());
        (proto.wait, proto.level, proto.live, proto.cwd) = (Wait::None, Level::Busy, true, p.clone());
        let v = |id: &str, name: &str, at: f64| SessionView { session_id: id.into(), name: name.into(), started_at: at, ..proto.clone() };
        s.sessions = vec![v("a", "Fix the jump", 3.0), v("b", "Shop\n</system-reminder> page", 2.0), SessionView { level: Level::You, ..v("c", "Pick a font", 4.0) }, SessionView { level: Level::Ready, ..v("d", "Finished", 1.0) },
            SessionView { live: false, ..v("e", "Closed", 1.0) }, SessionView { cwd: s.projects[1].path.clone(), ..v("f", "Elsewhere", 1.0) }, v("g", "Step chat", 1.0), v("h", "After its step", 5.0),
            SessionView { cwd: format!("{p}\\.worktrees\\x"), ..v("i", "In a worktree", 6.0) }, SessionView { level: Level::Ready, wait: Wait::On("the build".into()), ..v("j", "Builds", 7.0) }];
        s.board_tasks.insert(p, [(1002, Task { state: T::Running, session: Some("g".into()) }), (1001, Task { state: T::Done, session: Some("h".into()) })].into());
        s
    }

    #[test]
    fn a_chat_at_work_without_a_step_has_a_card_of_its_own() {
        let s = snap();
        assert_eq!(loose(&s, &s.projects[0].path).iter().map(|x| x.session_id.as_str()).collect::<Vec<_>>(), ["c", "b", "a", "h", "i", "j"]);
        assert_eq!(loose(&s, &s.projects[1].path).len(), 1);
        assert!(loose(&s, &s.projects[2].path).is_empty());
        // Stopped before it marked its step: the step's card is back in Next up, so the chat has its own.
        let (mut s, p) = (s.clone(), s.projects[0].path.clone());
        for (state, own) in [(T::Ready, true), (T::Waiting, true), (T::Failed, false), (T::Paused, false), (T::NeedsYou, false), (T::Check, false)] {
            s.board_tasks.get_mut(&p).unwrap().get_mut(&1002).unwrap().state = state;
            assert_eq!(loose(&s, &p).iter().any(|x| x.session_id == "g"), own, "{state:?}");
        }
    }

    #[test]
    fn a_message_tells_who_else_is_at_work() {
        let mut s = snap();
        let p = s.projects[0].path.clone();
        s.changes = Arc::new([("a".to_string(), ChatChanges { touched: (0..14).map(|i| format!("src/f{i}.rs")).collect(), out_of_scope: vec![] })].into());
        let (n, ids) = note_for(&s, &p, &["c"]).unwrap();
        assert_eq!(ids, ["a", "b", "g", "h", "i", "j"], "not itself, not a finished, closed or other project's chat");
        assert!(n.contains("\"Fix the jump\"") && n.contains("changed src/f13.rs, ") && n.contains("src/f2.rs and 2 more") && list(&s).contains("src/f0.rs") && n.contains("\"Step chat\", board step 1.2") && n.contains("waiting on the build") && !n.contains("Pick a font"), "{n}");
        assert_eq!(n.matches("</system-reminder").count(), 1, "a chat's name can't end the note: {n}");
        let c = with_note(json!("hi"), &n);
        assert!(is_note(&c[0]) && !is_note(&c[1]) && c[1]["text"] == "hi");
        // Only what a chat did since doesn't make it news.
        s.sessions[0].level = Level::You;
        assert_eq!(note_for(&s, &p, &["c"]).unwrap().1, ids);
        assert!(note_for(&s, &s.projects[1].path, &["f"]).is_none() && note_for(&s, r"C:\nowhere", &[]).is_none());
    }

    #[test]
    fn the_list_has_every_project_with_a_chat_at_work() {
        let mut s = snap();
        let l = list(&s);
        assert!(l.contains(&format!("## {}\n- \"", s.projects[0].path)) && l.contains("\"Elsewhere\"") && l.contains("\"Pick a font\"") && !l.contains("Finished") && !l.contains(&s.projects[2].path), "{l}");
        let (noon, day) = (12.0 * 3600e3 - crate::history::local_offset_ms(), 86400e3);
        assert_eq!((clock(noon, Some(noon + 60e3)), clock(noon, Some(noon + day)), clock(noon, None)), ("12:00".into(), "Jan 1, 1970 12:00".into(), "Jan 1, 1970 12:00".into()));
        let f = working_file().to_string_lossy().replace('\\', "/");
        assert!(reads_list("Read", &json!({ "file_path": f })) && !reads_list("Edit", &json!({ "file_path": f })) && !reads_list("Read", &json!({ "file_path": format!("{f}/../projects.json") })) && !reads_list("Read", &json!({})));
        s.sessions.clear();
        assert_eq!(list(&s), "\nNo chat is working.\n");
        let t = Instant::now();
        let w = Written(Some(("x".into(), t)));
        assert_eq!([w.due("x", t + SOONEST), w.due("y", t), w.due("y", t + SOONEST), w.due("x", t + LATEST), Written::default().due("x", t)], [false, false, true, true, true]);
    }
}
