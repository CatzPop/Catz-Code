use super::*;

/// A turn that stopped because the plan's usage limit was hit (it can simply be continued after the reset).
pub(super) fn is_limit_stop(kind: &str, text: &str) -> bool { kind == "rate_limit" || text.to_lowercase().contains("limit") }

/// A session as a board step's chat. `limit` = its last turn stopped on the usage limit.
pub(super) fn board_chat_state(level: Level, limit: bool) -> crate::board::ChatState {
    use crate::board::ChatState as C;
    match level { Level::Busy => C::Busy, Level::You => C::NeedsYou, Level::Failed => if limit { C::LimitHit } else { C::Failed }, Level::Ready | Level::Done => C::Finished }
}

/// The level the boards see a chat by, from the one shown, and whether it stopped on the usage limit (then it is continued after the
/// reset). A chat whose process is gone shows as closed either way; its step isn't finished when it `died` (`Chat::died`, only while the
/// dashboard still holds the chat) or its transcript stops in the middle of a turn (`Summary::cut_off`).
fn board_level(shown: Level, live: bool, died: bool, sum: Option<&Summary>) -> (Level, bool) {
    if live || !(died || sum.is_some_and(|x| x.cut_off)) { return (shown, false); }
    (Level::Failed, sum.and_then(|x| x.api_error.as_ref()).is_some_and(|(kind, text)| is_limit_stop(kind, text)))
}

/// Does the process of a file in `sessions_dir()` still run? One that was ended by force leaves its file, and Windows gives its id to another
/// program later: `procStart` tells them apart.
pub(super) fn session_runs(s: &Value) -> bool {
    let pid = s["pid"].as_u64().unwrap_or(0) as u32;
    let saved = s["procStart"].as_u64().or_else(|| s["procStart"].as_str()?.parse().ok());
    pid_alive(pid) && saved.zip(crate::chathost::process_started(pid)).is_none_or(|(a, b)| a == b)
}

/// Background jobs a chat still has running. The lock is let go between pieces (the first look reads the whole transcript).
pub(super) fn jobs_running(t: &Mutex<Transcripts>, id: &str) -> usize {
    loop { let (n, more) = t.lock().unwrap().jobs_step(id, crate::transcript::STATS_PIECE); if !more { return n; } }
}

/// What a chat whose turn ended still waits on when jobs it started run on (`jobs` counts them): it is working, not finished, unless it
/// said it is done or needs the user (`told`, or a closing question).
fn job_wait(x: &Summary, told: Option<&Wait>, now: f64, jobs: impl FnOnce() -> usize) -> Option<Wait> {
    let waits = match told { Some(w) => matches!(w, Wait::On(_)), None => !x.asks_you };
    if !waits || now - x.mtime >= crate::transcript::JOB_STALE_MS { return None; }
    let n = jobs();
    (n > 0).then(|| Wait::On(format!("{n} background task{}", if n > 1 { "s" } else { "" })))
}

/// What the reviewer said was not verified in each ticked step, from the meta (`meta` = the whole file) of the step's chat: a step
/// started afresh has a new chat without it.
pub(super) fn unverified_steps(boards: &HashMap<String, Arc<crate::board::Board>>, tasks: &HashMap<String, HashMap<u32, crate::board::Task>>, meta: &Value) -> HashMap<String, HashMap<u32, String>> {
    boards.iter().filter_map(|(path, b)| {
        let chats = tasks.get(path)?;
        let m: HashMap<u32, String> = b.steps.iter().filter(|s| s.status == crate::board::Status::Done)
            .filter_map(|s| Some((s.id, super::board_ops::unverified_of(&meta[chats.get(&s.id)?.session.as_ref()?])?))).collect();
        (!m.is_empty()).then(|| (path.clone(), m))
    }).collect()
}

/// What a finished step chat shows while the dashboard still checks or reviews its step (it reads as working, not done), or None.
/// Shown only: the boards keep seeing the chat as finished.
pub(super) fn checking_label(level: Level, state: crate::board::TaskState, check: Option<&crate::board::StepCheck>) -> Option<&'static str> {
    use crate::board::CheckPhase as P;
    if level != Level::Ready || !crate::board::check_pending(state, check) { return None; }
    Some(match check?.phase { P::Queued => "Check queued", P::Running => "Checking", P::Reviewing => "Reviewing", P::Fixing => "Fixing", P::Retrying => "Retrying", P::Waiting => "Check waits on other chats", P::Passed | P::Paused(_) => return None })
}

/// A deleted chat (at `at`, ms) whose transcript was last written at `mt`: nothing in it is newer than the delete (same slack as `KeptChats::hides`).
fn still_deleted(mt: f64, at: f64) -> bool { mt <= at + 2000.0 }

/// Badge text for a turn that stopped early: "Limit hit · resets 6:50am", or a short name for other errors.
pub(super) fn stop_label(kind: &str, text: &str) -> String {
    if is_limit_stop(kind, text) {
        let resets = text.split("resets ").nth(1).map(|r| r.split('(').next().unwrap_or(r).trim()).filter(|r| !r.is_empty());
        return match resets { Some(r) => format!("Limit hit · resets {r}"), None => "Limit hit".into() };
    }
    match kind { "authentication_failed" => "Stopped · login needed".into(), _ => "Stopped · error".into() }
}

pub(super) fn level_of(s: &Sess, sum: Option<&Summary>) -> (Level, String) {
    let status = s.status.as_str();
    if !s.live {
        let l = match status { "done" => "Finished", "closed" => "Closed", "stopped" => "Stopped", x => x };
        return (Level::Done, l.to_string());
    }
    let low = status.to_lowercase();
    if ["wait", "input", "permission", "block", "ask", "approv"].iter().any(|k| low.contains(k)) { return (Level::You, "Needs you".into()); }
    if status == "idle" { return (Level::Ready, "Done".into()); }
    if status == "busy" {
        if let Some(sum) = sum {
            let quiet = now_ms() - sum.mtime;
            if sum.pending_tool.is_some() && quiet > 120_000.0 { return (Level::Busy, format!("Working · tool running {}m", (quiet / 60000.0).round())); }
        }
        return (Level::Busy, "Working".into());
    }
    (Level::Busy, if status.is_empty() { "Working".into() } else { status.into() })
}

/// The project (its path as listed in `projects`) a folder belongs to: exact match, else the deepest project that contains it.
/// Project path -> last use (ms): the newest `*.jsonl` in its `~/.claude/projects/<cwd with every non-alphanumeric as '-'>` folder (re-read at most once a minute),
/// or a newer chat in `sessions`.
fn project_used(projects: &[Project], sessions: &[SessionView]) -> Arc<HashMap<String, f64>> {
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, HashMap<String, f64>)>> = std::sync::Mutex::new(None);
    let mut c = CACHE.lock().unwrap();
    if c.as_ref().is_none_or(|(t, m)| t.elapsed() > std::time::Duration::from_secs(60) || projects.iter().any(|p| !m.contains_key(&p.path))) {
        let root = crate::util::projects_dir();
        let m = projects.iter().map(|p| {
            let dir: String = p.path.trim_end_matches(['/', '\\']).chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
            let newest = fs::read_dir(root.join(dir)).into_iter().flatten().flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
                .filter_map(|e| e.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64() * 1000.0).fold(0.0, f64::max);
            (p.path.clone(), newest)
        }).collect();
        *c = Some((std::time::Instant::now(), m));
    }
    let mut m = c.as_ref().map(|x| x.1.clone()).unwrap_or_default();
    drop(c);
    for s in sessions { if let Some(k) = project_key(projects, &s.cwd) { let t = m.entry(k).or_default(); *t = t.max(s.last_ts.max(s.started_at)); } }
    Arc::new(m)
}

pub fn project_key(projects: &[Project], cwd: &str) -> Option<String> {
    // Asked for every shown chat from several places each state pass (~8 ms of allocations with 800 shown): answers are kept per
    // folder while the project list stays the same.
    use std::hash::{Hash, Hasher};
    static MEMO: Mutex<Option<(u64, HashMap<String, Option<String>>)>> = Mutex::new(None);
    let sig = { let mut h = std::collections::hash_map::DefaultHasher::new(); for p in projects { p.path.hash(&mut h); } h.finish() };
    if let Some((s, m)) = MEMO.lock().unwrap().as_ref() { if *s == sig { if let Some(v) = m.get(cwd) { return v.clone(); } } }
    let v = project_key_of(projects, cwd);
    let mut g = MEMO.lock().unwrap();
    let m = match g.as_mut() { Some((s, m)) if *s == sig && m.len() < 4096 => m, _ => { *g = Some((sig, HashMap::new())); &mut g.as_mut().unwrap().1 } };
    m.insert(cwd.to_string(), v.clone());
    v
}

fn project_key_of(projects: &[Project], cwd: &str) -> Option<String> {
    let c = norm_path(cwd);
    projects.iter().filter(|p| { let n = norm_path(&p.path); !n.is_empty() && (c == n || c.starts_with(&format!("{n}\\"))) })
        .max_by_key(|p| norm_path(&p.path).len()).map(|p| p.path.clone())
}

/// The text `request_diff` shows. Runs git and waits.
fn diff_text(snap: &Snapshot, chat: &str, out_of_scope: bool) -> String {
    let none = || "No changes against HEAD.".to_string();
    let (Some(s), Some(c)) = (snap.sessions.iter().find(|s| s.session_id == chat), snap.changes.get(chat)) else { return none() };
    // Git runs in the listed projects only: another folder's repo may be somebody else's, and its config names programs git starts.
    let Some(project) = project_key(&snap.projects, &s.cwd) else { return "This chat's folder isn't in a listed project, so its changes aren't compared with git here.".into() };
    // A path outside the project (absolute) is not in this repo's diff.
    let paths: Vec<String> = (if out_of_scope { &c.out_of_scope } else { &c.touched }).iter().filter(|p| !p.contains(':') && !p.starts_with('/')).cloned().collect();
    if paths.is_empty() { return none(); }
    let Some(step) = chat_worktree(&project, &s.cwd, s.board_step) else {
        let text = crate::changes::diff(&project, "HEAD", &paths);
        return if text.trim().is_empty() { none() } else { text };
    };
    // A step in its own worktree commits its work there, so against HEAD it always looks unchanged: it is compared with the commit its branch started from.
    let branch = crate::worktree::branch_name(step);
    if !std::path::Path::new(&s.cwd).is_dir() { return format!("The worktree of {branch} is gone, so its changes can't be shown here. What was merged is in the main tree's history."); }
    let text = crate::changes::diff(&s.cwd, crate::worktree::base(std::path::Path::new(&project), step).as_deref().unwrap_or("HEAD"), &paths);
    if text.trim().is_empty() { format!("No changes on {branch} since it started.") } else { text }
}

/// What a chat did last, for one line: its newest shell command (running or not), else its last activity text.
pub fn last_action_line(console: Option<&[crate::console::Entry]>, activity: Option<&str>) -> Option<String> {
    if let Some(e) = console.and_then(|c| c.last()) {
        let first = e.command.lines().next().unwrap_or("").trim();
        let verb = match e.state { crate::console::State::Running => "Running", crate::console::State::Exited(_) => "Ran", crate::console::State::Failed(_) => "Failed", crate::console::State::Killed => "Stopped" };
        if !first.is_empty() { return Some(format!("{verb}: {}", clip(first, 90))); }
    }
    activity.filter(|a| !a.is_empty()).map(|a| clip(a, 120))
}

/// When the backend started (`startup:` lines in crash.log).
pub(super) static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
/// The startup passes logged so far: 1 = the list shown, 2 = the titles filled.
static STARTUP_LOGGED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The closed sessions `recent_closed` lists: when they were last scanned, the list, and the chats closed since that scan began
/// (it may have missed them).
pub(super) struct Closed(pub(super) Instant, pub(super) Vec<Value>, pub(super) Vec<Value>);
impl Closed {
    /// A chat just closed: listed at once, and kept through a scan that is running.
    pub(super) fn add(&mut self, entry: Value) { for l in [&mut self.1, &mut self.2] { put_closed(l, entry.clone()); } }
}
fn put_closed(list: &mut Vec<Value>, entry: Value) { list.retain(|s| s["sessionId"] != entry["sessionId"]); list.push(entry); }
/// The list, scanned again when it is over 15 s old. `closed` is free while `scan` reads (closing a chat takes it on the UI thread);
/// a chat closed meanwhile is in the new list too. One scan at a time: the caller holds the scan cache.
fn scan_closed(closed: &Mutex<Closed>, scan: impl FnOnce() -> Vec<Value>) -> Vec<Value> {
    { let mut c = closed.lock().unwrap(); if c.0.elapsed() < Duration::from_secs(15) { return c.1.clone(); } c.2.clear(); }
    let mut list = scan();
    let mut c = closed.lock().unwrap();
    for e in &c.2 { put_closed(&mut list, e.clone()); }
    c.0 = Instant::now();
    c.1 = list.clone();
    list
}

/// A chat that isn't running takes its folder from its chat-meta entry: the last `cwd` in its transcript is wherever its shell had moved to,
/// and resumed there it would lose its project folder and its board step.
fn saved_cwd(meta: &Value, seen: String) -> String { vstr(meta, "cwd").filter(|c| !c.is_empty()).map_or(seen, String::from) }

/// Marks `key` as what chat `id`'s feed shows, before it is built and with `keys` let go: a `clear()` during the build then still forces the
/// next one (marked after, it would be lost). False = the feed shows it already.
fn claim_key(keys: &Mutex<HashMap<String, String>>, id: &str, key: &str) -> bool {
    let mut k = keys.lock().unwrap();
    if k.get(id).is_some_and(|x| x == key) { return false; }
    k.insert(id.into(), key.into());
    true
}

/// `recent_closed`'s per-transcript result by mtime, saved to `closed-scan.json`.
#[derive(Default)]
pub(super) struct ClosedScan { files: HashMap<std::path::PathBuf, (f64, Option<Value>)>, dirty: bool, saved: Option<Instant> }
pub(super) fn closed_scan_file() -> std::path::PathBuf { data_dir().join("closed-scan.json") }
impl ClosedScan {
    /// `{ path: [mtime, entry or null] }`; a file that can't be read is moved aside, never overwritten.
    pub(super) fn load(path: &std::path::Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else { return Self::default() };
        let Ok(Value::Object(m)) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
            if !PASSIVE.load(Ordering::Relaxed) { let _ = fs::rename(path, path.with_file_name(format!("closed-scan.bad-{}.json", now_ms() as u64))); }
            return Self::default();
        };
        let files = m.into_iter().filter_map(|(k, v)| { let a = v.as_array()?; Some((std::path::PathBuf::from(k), (a.first()?.as_f64()?, a.get(1).filter(|x| x.is_object()).cloned()))) }).collect();
        ClosedScan { files, dirty: false, saved: None }
    }
    /// Bytes to save when changed and the last save is a minute old (the first at once).
    pub(super) fn take_bytes(&mut self) -> Option<Vec<u8>> {
        if !self.dirty || self.saved.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) { return None; }
        let m: serde_json::Map<String, Value> = self.files.iter().map(|(k, (mt, v))| (k.to_string_lossy().into_owned(), json!([mt, v]))).collect();
        self.dirty = false; self.saved = Some(Instant::now());
        serde_json::to_vec(&m).ok()
    }
}

/// The live chats that just finished or started needing you, by their level in the pass before (`last`, updated).
/// A held pass (`build_state(true)`) neither tells nor leaves its levels: what it saw came from before the chats were reattached,
/// and the first full pass would chime "finished" for a chat it wrongly saw working.
fn new_notices(last: &mut HashMap<String, Level>, out: &[SessionView], hold: bool) -> Vec<Notice> {
    if hold { return vec![]; }
    let first = last.is_empty();
    let mut notices = vec![];
    for s in out {
        let prev = last.insert(s.session_id.clone(), s.level);
        // Also Ready -> You: the answer on how a turn ended can come after the chat already showed as finished.
        if !first && s.live && ((prev == Some(Level::Busy) && matches!(s.level, Level::Ready | Level::You | Level::Failed)) || (prev == Some(Level::Ready) && s.level == Level::You)) {
            notices.push(Notice { session_id: s.session_id.clone(), level: s.level });
        }
    }
    notices
}

#[cfg(test)]
pub(super) mod notice_tests {
    use super::*;
    pub(in crate::backend) fn chat(id: &str, level: Level) -> SessionView {
        SessionView { session_id: id.into(), bg_id: None, remote_url: None, kind: "dashboard".into(), name: id.into(), cwd: String::new(), live: true, level, label: String::new(), wait: Wait::None,
            last_activity: None, last_ts: 0.0, started_at: 0.0, tokens_today: None, cost_usd: None, tokens_total: None, model: None, agents_running: 0, context_pct: None, is_our_chat: true,
            saved_model: None, saved_effort: None, credit: false, saved_billing: None, add_dirs: vec![], branch: None, board_step: None, board_gone: false, recap: None }
    }
    #[test]
    fn a_held_pass_leaves_no_levels_behind() {
        let mut last = HashMap::new();
        let mut pass = |a: Level, b: Level, hold: bool| new_notices(&mut last, &[chat("a", a), chat("b", b)], hold).into_iter().map(|n| (n.session_id, n.level)).collect::<Vec<_>>();
        assert!(pass(Level::Busy, Level::Ready, true).is_empty());
        assert!(pass(Level::Ready, Level::You, false).is_empty(), "the first full pass compares with nothing, not with the held pass");
        assert!(pass(Level::Busy, Level::You, false).is_empty());
        assert!(pass(Level::Ready, Level::Ready, true).is_empty(), "a held pass tells nothing");
        assert_eq!(pass(Level::Ready, Level::You, false), [("a".to_string(), Level::Ready)], "a turn that really ended still tells");
    }
}

#[cfg(test)]
mod dead_chat_tests {
    use super::*;
    use crate::board::{gate_look, parse, AutoMem, ChatState as C, GateAct, GATE_SETTLE_MS};

    /// What the board makes of a step chat, the way `build_state` works it out.
    fn state(status: &str, live: bool, died: bool, sum: Option<&Summary>) -> C {
        let s = Sess { session_id: "s1".into(), pid: 0, cwd: "C:\\x".into(), kind: "dashboard".into(), bg_id: None, live, status: status.into(), name: None, started_at: 0.0, bridge: None, chat: None };
        let (level, limit) = board_level(level_of(&s, sum).0, live, died, sum);
        board_chat_state(level, limit)
    }
    fn stopped_on(kind: &str, text: &str) -> Summary { Summary { cut_off: true, api_error: Some((kind.into(), text.into())), ..Default::default() } }
    /// What happens to step 1 once its working chat has ended up in `end`.
    fn acts(end: C) -> Vec<GateAct> {
        let b = parse("# Board: t\nCheck: cargo test\n\n## [~] 1. one\nFiles: a.rs\n");
        let mut m = AutoMem::default();
        let one = |c: C| HashMap::from([(1u32, c)]);
        assert!(gate_look(&mut m, &b, &one(C::Busy), true, 0.0).is_empty() && gate_look(&mut m, &b, &one(end), true, 1.0).is_empty());
        gate_look(&mut m, &b, &one(end), true, 2.0 + GATE_SETTLE_MS)
    }

    #[test]
    fn a_step_chat_that_died_failed_and_its_check_does_not_run() {
        let dead = state("closed", false, true, None);
        assert_eq!(dead, C::Failed);
        assert_eq!(acts(dead), [GateAct::Stopped(1)]);
        // Its turn had stopped on the usage limit before the process went: still continued after the reset.
        assert_eq!(state("closed", false, true, Some(&stopped_on("rate_limit", "You've hit your limit"))), C::LimitHit);
    }

    /// No `Chat` in memory (its host died while the dashboard was closed, or it was closed in the middle of its turn): the transcript says it.
    #[test]
    fn a_closed_step_chat_cut_off_mid_turn_failed_and_its_check_does_not_run() {
        let cut = state("closed", false, false, Some(&Summary { cut_off: true, ..Default::default() }));
        assert_eq!(cut, C::Failed);
        assert_eq!(acts(cut), [GateAct::Stopped(1)]);
        // Its last turn stopped on an error, or on the usage limit (continued after the reset, no check), and it was closed after.
        assert_eq!(state("closed", false, false, Some(&stopped_on("server_error", "API Error: 500"))), C::Failed);
        let limit = state("closed", false, false, Some(&stopped_on("rate_limit", "You've hit your limit")));
        assert_eq!(limit, C::LimitHit);
        assert_eq!(acts(limit), []);
    }

    /// Beyond chat a0434eb7, 2026-12-24T00:50-00:53Z: two jobs, one reports back, a screenshot bigger than the summary's tail, "waiting" with
    /// the other job still running. It was checked, reviewed and sent back.
    #[test]
    fn a_step_chat_that_waits_on_its_job_is_checked_only_after_the_job_ended() {
        use std::io::Write;
        let p = std::env::temp_dir().join(format!("catz-waiting-job-{}.jsonl", std::process::id()));
        let start = |n: u32| json!({ "type": "assistant", "message": { "id": format!("s{n}"), "stop_reason": "tool_use", "content": [{ "type": "tool_use", "id": format!("toolu_{n}"), "name": "Bash", "input": { "command": "x", "run_in_background": true } }] } });
        let started = |n: u32| json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": format!("toolu_{n}"), "content": format!("Command running in background with ID: b{n}. Output is being written to: x"), "is_error": false }] } });
        let note = |n: u32| json!({ "type": "user", "message": { "content": format!("<task-notification>\n<task-id>b{n}</task-id>\n<tool-use-id>toolu_{n}</tool-use-id>\n<status>completed</status>\n</task-notification>") } });
        let says = |id: &str, t: &str| json!({ "type": "assistant", "message": { "id": id, "stop_reason": "end_turn", "content": [{ "type": "text", "text": t }] } });
        let shot = json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "toolu_shot", "content": [{ "type": "image", "source": { "type": "base64", "data": "A".repeat(327_000) } }] }] } });
        fs::write(&p, "").unwrap();
        let t = Mutex::new(Transcripts::default());
        t.lock().unwrap().seed(&[(p.clone(), 0, 0.0)]);
        let id = p.file_stem().unwrap().to_string_lossy().into_owned();
        // The chat is idle after these lines: what the board makes of it, the way `build_state` works it out.
        let after = |lines: &[Value]| {
            let mut f = fs::OpenOptions::new().append(true).open(&p).unwrap();
            for l in lines { writeln!(f, "{l}").unwrap(); }
            drop(f);
            let sum = t.lock().unwrap().summarize(&id, 8, 900).unwrap();
            let told = sum.told.as_deref().and_then(parse_turn_state);
            assert!(told.is_some(), "{:?}", sum.told);
            if job_wait(&sum, told.as_ref(), now_ms(), || jobs_running(&t, &id)).is_some() { C::Busy } else { state("idle", true, false, Some(&sum)) }
        };
        let two = after(&[start(1), started(1), start(2), started(2), says("a", "Two left.\n\n<state>waiting: last test flights</state>")]);
        assert_eq!((two, acts(two)), (C::Busy, vec![]));
        let one = after(&[note(1), shot, says("b", "Only the memory runs are left.\n\n<state>waiting: the two memory test flights</state>")]);
        assert_eq!((one, acts(one)), (C::Busy, vec![]), "sent to the reviewer with its job still running");
        // It reports back between the reading of the summary and the counting: the two still agree, no pass sees a finished chat.
        writeln!(fs::OpenOptions::new().append(true).open(&p).unwrap(), "{}", note(2)).unwrap();
        assert_eq!(jobs_running(&t, &id), 1);
        // The last job is over. Still saying "waiting", with nothing left that runs, doesn't keep it from the reviewer.
        for end in ["All flown.\n\n<state>done</state>", "Nothing runs any more.\n\n<state>waiting: another chat</state>"] {
            let over = after(&[says(end, end)]);
            assert_eq!((over, acts(over)), (C::Finished, vec![GateAct::Check { id: 1, command: "cargo test".into() }]), "{end}");
        }
        let _ = fs::remove_file(&p);
    }

    /// Jobs count only for a chat that waits: one that said done, asks something, or went quiet hours ago isn't even looked up.
    #[test]
    fn a_job_keeps_only_a_waiting_chat_working() {
        let sum = |asks_you: bool| Summary { asks_you, mtime: 1e9, ..Default::default() };
        let (on, one) = (Wait::On("a build".into()), Some(Wait::On("1 background task".into())));
        assert_eq!(job_wait(&sum(false), Some(&on), 1e9, || 1), one);
        assert_eq!(job_wait(&sum(false), None, 1e9, || 1), one);
        assert_eq!(job_wait(&sum(false), Some(&on), 1e9, || 0), None);
        let never = || -> usize { panic!("looked up") };
        assert_eq!(job_wait(&sum(true), None, 1e9, never), None);
        for told in [Wait::None, Wait::Reply("x".into()), Wait::Decision("x".into())] { assert_eq!(job_wait(&sum(false), Some(&told), 1e9, never), None); }
        assert_eq!(job_wait(&sum(false), Some(&on), 1e9 + 2.0 * 3600e3, never), None);
    }

    #[test]
    fn a_step_chat_that_finished_and_was_closed_is_finished() {
        assert_eq!(state("closed", false, false, None), C::Finished, "no transcript to tell by");
        let closed = state("closed", false, false, Some(&Summary { told: Some("done".into()), ..Default::default() }));
        assert_eq!(closed, C::Finished);
        assert_eq!(acts(closed), [GateAct::Check { id: 1, command: "cargo test".into() }]);
    }

    /// A chat that still runs goes by its own status, whatever its last turn or its transcript so far say.
    #[test]
    fn a_running_chat_goes_by_its_status() {
        assert_eq!(["idle", "busy", "needs permission"].map(|s| state(s, true, true, Some(&Summary { cut_off: true, ..Default::default() }))), [C::Finished, C::Busy, C::NeedsYou]);
    }
}

#[cfg(test)]
mod closed_scan_tests {
    use super::*;
    /// What the skip leaves out is only what `hides` would have hidden anyway: no message in a file is newer than its last write.
    #[test]
    fn a_skipped_deleted_chat_would_have_been_hidden() {
        let at = 1_000_000.0;
        for mt in [0.0, at, at + 2000.0, at + 2001.0, at + 60_000.0] {
            let mut k = KeptChats::default();
            k.deleted.insert("c".into(), at);
            assert_eq!(still_deleted(mt, at), k.hides("c", false, mt), "{mt}");
        }
    }
    /// Saved and loaded again, every entry still matches its file's real mtime (so a start reads no tails), and the throttle holds.
    #[test]
    fn closed_scan_round_trips_real_mtimes() {
        let dir = std::env::temp_dir().join(format!("catz-closed-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut c = ClosedScan::default();
        for i in 0..50 {
            let p = dir.join(format!("{i}.jsonl"));
            fs::write(&p, "{}\n").unwrap();
            let mt = mtime_ms(&fs::metadata(&p).unwrap());
            c.files.insert(p.clone(), (mt, (i % 2 == 0).then(|| json!({ "sessionId": i.to_string(), "cwd": "C:\\x", "name": null, "startedAt": mt }))));
        }
        c.dirty = true;
        let store = dir.join("closed-scan.json");
        fs::write(&store, c.take_bytes().expect("first save at once")).unwrap();
        c.dirty = true;
        assert!(c.take_bytes().is_none(), "at most once a minute");
        let back = ClosedScan::load(&store);
        assert_eq!(back.files.len(), 50);
        for (p, (mt, v)) in &back.files {
            let real = mtime_ms(&fs::metadata(p).unwrap());
            assert!((mt - real).abs() < 1e-3, "{p:?}: {mt} vs {real}");
            // The entry's own floats may come back one bit off too (harmless for a start time): compare the rest.
            let id = |v: &Option<Value>| v.as_ref().map(|v| (v["sessionId"].clone(), v["cwd"].clone()));
            assert_eq!(id(v), id(&c.files[p].1));
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

/// `CATZ_PROF=1`: each `build_state` / `console_tick` pass writes where its time went to stderr (the log; a `--shot` copy's stderr).
pub(super) struct Prof { on: bool, t0: Instant, last: Instant, parts: Vec<(&'static str, Duration)> }
impl Prof {
    pub(super) fn new() -> Self {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let now = Instant::now();
        Prof { on: *ON.get_or_init(|| std::env::var_os("CATZ_PROF").is_some()), t0: now, last: now, parts: vec![] }
    }
    /// Time since the last mark (or the start) goes to `name`.
    pub(super) fn mark(&mut self, name: &'static str) { if self.on { let now = Instant::now(); self.add(name, now - self.last); self.last = now; } }
    /// Time of `f` goes to `name` (summed over calls), without moving the mark.
    pub(super) fn time<R>(&mut self, name: &'static str, f: impl FnOnce() -> R) -> R {
        if !self.on { return f(); }
        let t = Instant::now(); let r = f(); let d = t.elapsed(); self.add(name, d); self.last += d; r
    }
    fn add(&mut self, name: &'static str, d: Duration) { match self.parts.iter_mut().find(|p| p.0 == name) { Some(p) => p.1 += d, None => self.parts.push((name, d)) } }
    pub(super) fn done(self, what: &str, extra: &str) {
        if !self.on { return; }
        let parts: Vec<String> = self.parts.iter().map(|(n, d)| format!("{n}={:.1}", d.as_secs_f64() * 1000.0)).collect();
        eprintln!("prof {:.0} {what} {:.1}ms {extra} | {}", now_ms(), self.t0.elapsed().as_secs_f64() * 1000.0, parts.join(" "));
    }
}

/// One chat's transcript as a panel tick (console, code, changes) has read it: which file, how far (None = not yet), what the
/// parse depends on (`key`, e.g. the root paths are named from) and the panel's parse so far (`p`). Each pass reads only what the
/// file gained, as `Transcripts::prompts` does.
#[derive(Default)]
pub(super) struct TailState<P> { path: PathBuf, key: String, offset: Option<u64>, pub p: P }

impl<P: Default> TailState<P> {
    /// Hand `feed` the complete lines added to `path` since the last call, in pieces. The first call starts at the last `first_max`
    /// bytes (from a line start); another file or `key`, or a file that shrank, starts over with a fresh `p`. A last line still
    /// being written waits for the next call. True when it started over.
    pub(super) fn update(&mut self, path: &std::path::Path, key: &str, first_max: u64, mut feed: impl FnMut(&mut P, &str)) -> bool {
        let Ok(len) = fs::metadata(path).map(|m| m.len()) else { return false };
        let mut fresh = false;
        if self.path != path || self.key != key || self.offset.is_some_and(|o| len < o) {
            *self = TailState { path: path.to_path_buf(), key: key.to_string(), offset: None, p: P::default() };
            fresh = true;
        }
        let (start, mut cut) = match self.offset { Some(o) => (o, false), None => { let s = len.saturating_sub(first_max); (s, s > 0) } };
        if start >= len { return fresh; }
        let p = &mut self.p;
        let read = read_lines_from(path, start, len, |text| {
            // A first read from inside the file starts mid-line: skip to the next line.
            let text = if cut { cut = false; text.find('\n').map_or("", |i| &text[i + 1..]) } else { text };
            feed(p, text);
            true
        });
        if let Some(off) = read { self.offset = Some(off); }
        fresh
    }
}

/// The console tick's parse of one chat, and (for a chat whose process is gone) the copy with its running commands settled.
#[derive(Default)]
pub(super) struct ConsoleTail { pub parser: crate::console::Parser, pub dead: Option<Arc<Vec<crate::console::Entry>>> }

/// Everything an open chat's `ChatView` shows, for its feed key: a chat's change rebuilds its feed (and wakes the window) only when one of these moved.
pub(super) fn chat_view_sig(c: &ChatView) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (c.alive, c.busy, &c.draft, &c.error, &c.permission_mode, c.queued, &c.model, c.credit, c.turn_tokens, c.context, c.window).hash(&mut h);
    let mut ts: Vec<(&String, u64)> = c.tool_secs.iter().map(|(k, v)| (k, v.to_bits())).collect(); ts.sort(); ts.hash(&mut h);
    format!("{:?}", c.pending).hash(&mut h);
    h.finish()
}

/// Cheap fingerprint of the console map, to see whether anything a viewer could notice changed.
pub fn console_sig(m: &HashMap<String, Arc<Vec<crate::console::Entry>>>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut ids: Vec<&String> = m.keys().collect(); ids.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for id in ids { id.hash(&mut h); for e in m[id].iter() { let b = e.output_tail.as_bytes(); (&e.tool_id, format!("{:?}", e.state), b.len(), &b[b.len().saturating_sub(256)..], e.live).hash(&mut h); } } // the end too: a tail at its size cap keeps its length while it changes
    h.finish()
}

/// Topic changes a structure edit causes in chat-meta: (chat id, new path) for every chat of `project` whose stored topic moves.
pub fn remap_meta_topics(all_meta: &Value, project: &str, r: &crate::topics::Remap) -> Vec<(String, String)> {
    all_meta.as_object().into_iter().flatten().filter(|(_, m)| vstr(m, "topicProject") == Some(project))
        .filter_map(|(id, m)| { let old = vstr(m, "topic")?; let new = r.apply(old); (new != crate::topics::normalize(old)).then(|| (id.clone(), new)) }).collect()
}

/// Read the `links-inbox/` folder into the link queue (each file is deleted whether it was accepted or not).
/// Returns how many messages were queued and the refusals (sender, why).
#[cfg(test)]
pub fn drain_inbox(links: &mut crate::links::Links, dir: &std::path::Path, now: f64) -> (usize, Vec<(String, &'static str)>) {
    let files = read_inbox(dir);
    let r = enqueue_inbox(links, &files, now);
    for (f, _) in &files { let _ = fs::remove_file(f); }
    r
}

/// `--send` files waiting in the inbox, read without holding any lock.
pub(super) fn read_inbox(dir: &std::path::Path) -> Vec<(PathBuf, Option<crate::links::Message>)> {
    crate::links::list_inbox(dir).into_iter().map(|f| { let m = crate::links::read_inbox_file(&f); (f, m) }).collect()
}

/// Queue what `read_inbox` found: (queued, refused (from, why)).
pub(super) fn enqueue_inbox(links: &mut crate::links::Links, files: &[(PathBuf, Option<crate::links::Message>)], now: f64) -> (usize, Vec<(String, &'static str)>) {
    let (mut ok, mut refused) = (0, vec![]);
    for m in files.iter().filter_map(|(_, m)| m.as_ref()) {
        match links.enqueue(&m.from, &m.to, &m.text, now) { Ok(()) => ok += 1, Err(e) => refused.push((m.from.clone(), e.why())) }
    }
    (ok, refused)
}

/// The chat that "plan next part" talks to: the newest chat of the project filed under `area` that the dashboard may send to.
pub fn area_chat(snap: &Snapshot, project: &str, area: &str) -> Option<String> {
    snap.sessions.iter()
        .filter(|s| (s.is_our_chat || !s.live) && project_key(&snap.projects, &s.cwd).as_deref() == Some(project) && snap.chat_topics.get(&s.session_id).map(String::as_str).unwrap_or("") == area)
        .max_by(|a, b| a.last_ts.max(a.started_at).total_cmp(&b.last_ts.max(b.started_at))).map(|s| s.session_id.clone())
}

/// A step chat to file once `topics.json` could be read: what `file_step_chat` was called with.
pub(super) struct LateFiling { project: String, step: crate::board::Step, stage: String, sid: String, remapped: Option<String> }

impl Backend {
    /// Name and project of a chat, for the "from chat X (project Y)" label.
    pub(super) fn who(&self, id: &str) -> crate::links::Who {
        let snap = self.snapshot.read().unwrap().clone();
        let Some(s) = snap.sessions.iter().find(|s| s.session_id == id) else { return crate::links::Who::default() };
        let project = project_key(&snap.projects, &s.cwd).and_then(|k| snap.projects.iter().find(|p| p.path == k).map(|p| p.name.clone())).unwrap_or_else(|| basename(&s.cwd));
        crate::links::Who { name: s.name.clone(), project }
    }

    /// Text to put before the next prompt of `id`: how to reach each linked peer it hasn't been told about yet.
    /// Also returns the (chat, peer) pairs to mark as told once the prompt really went out.
    pub(super) fn link_note(&self, id: &str) -> (String, Vec<(String, String)>) {
        let peers = self.links.lock().unwrap().peers(id);
        let new: Vec<String> = { let t = self.link_told.lock().unwrap(); peers.into_iter().filter(|p| !t.contains(&(id.to_string(), p.clone()))).collect() };
        if new.is_empty() { return (String::new(), vec![]); }
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "catz-code.exe".into());
        let mut note = String::new();
        for p in &new { note.push_str(&format!("[{}]\n", crate::links::instructions(id, p, &self.who(p), &exe))); }
        note.push('\n');
        (note, new.into_iter().map(|p| (id.to_string(), p)).collect())
    }

    /// The user wrote in this chat: its links get their message budget back.
    pub(super) fn user_spoke(&self, id: &str) {
        let changed = { let mut l = self.links.lock().unwrap(); let before: Vec<u32> = l.links.iter().map(|k| k.budget).collect(); l.user_spoke(id); before != l.links.iter().map(|k| k.budget).collect::<Vec<_>>() };
        if changed { self.save_links(); self.poke(); }
    }

    /// Once a second from the state thread: `--send` files -> queue, then deliver to chats whose turn has ended.
    pub(super) fn links_tick(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; } // a `--shot` copy must never eat the running dashboard's messages
        let dir = crate::links::inbox_dir(&data_dir());
        let now = now_ms();
        // File reads/deletes and the chat locks (busy check) happen outside the links lock.
        // While links.json can't be read every message would be refused as "not linked" and lost: they wait in the inbox.
        let files = if dir.exists() && !is_unread(&links_file()) { read_inbox(&dir) } else { vec![] };
        let ((queued, refused), targets) = { let mut l = self.links.lock().unwrap(); (enqueue_inbox(&mut l, &files, now), l.queued_to()) };
        for (f, _) in &files { let _ = fs::remove_file(f); }
        let busy: HashMap<String, Option<bool>> = targets.into_iter().map(|t| { let b = self.chat_busy(&t); (t, b) }).collect();
        // A recipient queued after the check above counts as busy: it waits for the next tick.
        let (ready, _gone) = self.links.lock().unwrap().take_ready(&|id| busy.get(id).copied().unwrap_or(Some(true)));
        for (from, why) in &refused { let w = self.who(from); self.toast(format!("Message from \"{}\" refused: {why}", w.name), true); }
        if queued > 0 || !refused.is_empty() { self.save_links(); }
        if ready.is_empty() { return; }
        for d in ready {
            let text = crate::links::format_delivery(&d, &self.who(&d.from));
            self.job(move |b| match b.chat_send_now(Some(&d.to), &text, &[], None, None, None, vec![], None, false) {
                Ok(_) => b.wake(),
                Err(e) => { let w = b.who(&d.to); b.toast(format!("Couldn't deliver a chat message to \"{}\": {e}", w.name), true); }
            });
        }
        self.poke();
    }

    /// Once a second: apply `--areas-import` files from `areas-inbox/` (add missing areas only) and say what happened.
    pub(super) fn areas_tick(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; } // a `--shot` copy must never eat the running dashboard's import
        let dir = crate::topics::inbox_dir(&data_dir());
        if !dir.exists() { return; }
        let texts = crate::topics::drain_inbox(&dir);
        if texts.is_empty() { return; }
        let known: Vec<String> = load_projects().into_iter().map(|p| p.path).collect();
        for text in texts {
            let msg = match crate::topics::parse_seed(&text) {
                Ok(seed) => {
                    let r = { let mut g = self.topics.lock().unwrap(); let mut t = (**g).clone(); let r = t.import(&seed, &known); if r.added > 0 { *g = Arc::new(t); } r };
                    if r.added > 0 { self.save_topics(); self.feed_key.lock().unwrap().clear(); self.poke(); self.wake(); }
                    r.text()
                }
                Err(e) => e,
            };
            let _ = fs::write(data_dir().join("areas-last-import.txt"), &msg);
            self.toast(msg, false);
        }
    }

    /// File chat `id` (project `project`) under `area`, creating the area when it is missing. Writes the chat's meta: the user's later moves overwrite it.
    pub(super) fn file_chat(&self, id: &str, project: &str, area: &str) {
        let area = crate::topics::normalize(area);
        if area.is_empty() { return; }
        let canon = {
            let mut g = self.topics.lock().unwrap();
            if let Some(c) = g.canonical(project, &area) { c } else {
                let mut t = (**g).clone();
                match t.add(project, &area) { Ok(c) => { *g = Arc::new(t); drop(g); self.save_topics(); c } Err(e) => { drop(g); self.toast(format!("Couldn't create area \"{area}\": {e}"), true); return; } }
            }
        };
        chat_meta_set(id, json!({ "topic": canon, "topicProject": project }));
        self.feed_key.lock().unwrap().clear();
    }

    /// File a chat started for a board step (under its new id `sid` and, once init remapped it, `remapped`).
    /// While `topics.json` can't be read it waits for it (`file_late_steps`).
    pub(super) fn file_step_chat(&self, project: &str, step: &crate::board::Step, stage: &str, sid: &str, remapped: Option<&str>) {
        let (area, from_line) = {
            let t = self.topics.lock().unwrap();
            // Under the tree's lock, as the late read lets the mark go: nothing is queued after the queue was emptied.
            if !topics_known() { self.late_filing.lock().unwrap().push(LateFiling { project: project.into(), step: step.clone(), stage: stage.into(), sid: sid.into(), remapped: remapped.map(Into::into) }); return; }
            t.step_area(project, step.area.as_deref(), stage)
        };
        self.file_chat(sid, project, &area);
        if let Some(n) = remapped { self.file_chat(n, project, &area); }
        if !from_line {
            self.toast(format!("Step {} has no Area: line; its chat is filed under \"{area}\"", step.id), true);
            // Filed by a guess: with the helpers on, the model may still move it to the area that fits (`build_state`).
            chat_meta_set(sid, json!({ "topicGuess": true }));
            if let Some(n) = remapped { chat_meta_set(n, json!({ "topicGuess": true })); }
        }
    }

    /// `topics.json` is read at last: file the step chats that waited for it, except one the user has filed meanwhile.
    pub(super) fn file_late_steps(&self) {
        let late = std::mem::take(&mut *self.late_filing.lock().unwrap());
        for l in late {
            let remapped = l.remapped.or_else(|| self.phone_remap.lock().unwrap().get(&l.sid).cloned());
            if chat_meta(remapped.as_deref().unwrap_or(&l.sid)).get("topic").is_some() { continue; }
            self.file_step_chat(&l.project, &l.step, &l.stage, &l.sid, remapped.as_deref());
        }
    }

    /// Some(true) while the chat is mid-turn (or has a prompt open / input queued), Some(false) when a message may be handed over
    /// (a stopped chat that is still known counts: sending resumes it), None for a chat the dashboard doesn't know.
    pub(super) fn chat_busy(&self, id: &str) -> Option<bool> {
        // (One that is closing for being idle takes no message until its process has ended.)
        if let Some(c) = self.chats.get(id) { let (alive, rested) = { let g = c.lock().unwrap(); (g.alive, g.rested) }; if alive { return Some(rested || is_mid_turn(&c)); } }
        self.snapshot.read().unwrap().sessions.iter().any(|s| s.session_id == id).then_some(false)
    }

    /// Refresh `console_out` from the transcripts of live and recent chats. Own thread: reads files (only what each transcript
    /// gained since the last pass, see `TailState`).
    pub(super) fn console_tick(&self) {
        let mut prof = Prof::new();
        let (mut n_read, mut n_changed) = (0usize, 0usize);
        let snap = self.snapshot.read().unwrap().clone();
        // The builds in this PC's build queue: only a chat that works, or waits for what it started, can have one.
        if crate::buildq::tick(snap.sessions.iter().any(|s| s.live && matches!(crate::home_layout::status_of(s), crate::home_layout::Status::Work | crate::home_layout::Status::Wait))) { self.wake(); }
        prof.mark("buildq");
        let now = now_ms();
        let mut ids: Vec<(&String, f64, bool)> = snap.sessions.iter().filter(|s| s.live || s.last_ts > now - 6.0 * 3600e3).map(|s| (&s.session_id, s.last_ts.max(s.started_at), s.live)).collect();
        ids.sort_by(|a, b| b.1.total_cmp(&a.1));
        ids.truncate(30);
        // Taken out for the pass (no lock across IO); only this thread uses it.
        let mut parsed = std::mem::take(&mut *self.console_parsed.lock().unwrap());
        let mut out: HashMap<String, Arc<Vec<crate::console::Entry>>> = HashMap::new();
        let mut kept: HashSet<String> = HashSet::new();
        for (id, _, live) in ids {
            if self.quitting.load(Ordering::Relaxed) { return; }
            let Some(path) = prof.time("find", || self.transcripts.lock().unwrap().find(id)) else { continue };
            kept.insert(id.clone());
            let st = parsed.entry(id.clone()).or_default();
            let mut changed = false;
            let mut read = 0usize;
            let fresh = prof.time("read+parse", || st.update(&path, "", 3 * 1024 * 1024, |c: &mut ConsoleTail, text| { read += text.len(); changed |= c.parser.feed_jsonl(text, crate::console::KEEP_LINES); }));
            n_read += read;
            changed |= fresh;
            let c = &mut st.p;
            if changed { prof.time("trim", || c.parser.trim(crate::console::KEEP_FINISHED)); }
            changed |= prof.time("live", || { if live { c.parser.find_live(&crate::console::tasks_root(), id); } c.parser.refresh_live(crate::console::KEEP_LINES) });
            n_changed += changed as usize;
            // A chat whose process is gone shows its running commands as stopped: a copy, kept until something changes.
            let entries = if live || !c.parser.entries.iter().any(|e| e.is_running()) { c.dead = None; c.parser.entries.clone() } else {
                if changed || c.dead.is_none() { let mut v = (*c.parser.entries).clone(); crate::console::settle_dead(&mut v); c.dead = Some(Arc::new(v)); }
                c.dead.clone().unwrap_or_default()
            };
            if !entries.is_empty() { out.insert(id.clone(), entries); }
        }
        prof.mark("loop-rest");
        parsed.retain(|k, _| kept.contains(k));
        *self.console_parsed.lock().unwrap() = parsed;
        let sig = console_sig(&out);
        prof.mark("sig");
        let changed = { let mut g = self.console_out.lock().unwrap(); let ch = g.0 != sig; if ch { *g = (sig, Arc::new(out)); } ch };
        if changed { self.poke(); }
        prof.done("console", &format!("chats={} read={}KB changed={n_changed} poke={changed}", kept.len(), n_read >> 10));
    }

    /// Refresh `code_out`: the code edits of live and recent (24 h) chats, from their transcripts, and what their shell commands changed
    /// (`Parser::look`). Own thread: reads files (only what each transcript gained since the last pass) and runs git.
    pub(super) fn code_tick(&self) {
        let snap = self.snapshot.read().unwrap().clone();
        let now = now_ms();
        let mut ids: Vec<(&String, f64)> = snap.sessions.iter().filter(|s| s.live || s.last_ts.max(s.started_at) > now - 24.0 * 3600e3).map(|s| (&s.session_id, s.last_ts.max(s.started_at))).collect();
        ids.sort_by(|a, b| b.1.total_cmp(&a.1));
        ids.truncate(40); // as `changes_tick`, which takes the shell's files from here
        static REPOS: std::sync::LazyLock<Mutex<crate::changes::Repos>> = std::sync::LazyLock::new(Default::default);
        let mut repos = REPOS.lock().unwrap();
        let mut parsed = std::mem::take(&mut *self.code_parsed.lock().unwrap());
        let mut out: HashMap<String, Arc<Vec<crate::code::Edit>>> = HashMap::new();
        let mut shell: HashMap<String, Arc<Vec<String>>> = HashMap::new();
        let mut kept: HashSet<String> = HashSet::new();
        for (id, _) in ids {
            if self.quitting.load(Ordering::Relaxed) { return; }
            let Some(path) = self.transcripts.lock().unwrap().find(id) else { continue };
            kept.insert(id.clone());
            let st = parsed.entry(id.clone()).or_default();
            let mut changed = false;
            st.update(&path, "", 8 * 1024 * 1024, |p: &mut crate::code::Parser, text| { changed |= p.feed_jsonl(text); });
            if changed { st.p.trim(); }
            if !st.p.edits.is_empty() { out.insert(id.clone(), st.p.edits.clone()); }
            if !st.p.touched.is_empty() { shell.insert(id.clone(), st.p.touched.clone()); }
        }
        parsed.retain(|k, _| kept.contains(k));
        // After a start git can take long on a cold disk: what the log has shows at once, the rest comes with this and the next passes.
        self.code_publish(out.clone(), shell.clone());
        let (from, budget) = (Instant::now(), Duration::from_secs(1));
        let mut more = false;
        // While the project list can't be read nothing would count as a project's: the commands wait. (Not `snap`'s list: it can be from before.)
        let known = projects_known();
        if known { repos.projects(load_projects().into_iter().map(|p| p.path)); }
        if known && parsed.values().any(|st| st.p.due(&mut repos)) {
            repos.edits(parsed.iter().flat_map(|(id, st)| st.p.written().map(move |(f, from, to)| (id.as_str(), f, from, to))));
            repos.shells(parsed.iter().flat_map(|(id, st)| st.p.ran.iter().map(move |r| (id.as_str(), r))));
        }
        for (id, st) in parsed.iter_mut().filter(|_| known) {
            if self.quitting.load(Ordering::Relaxed) { return; }
            if st.p.look(id, &mut repos, budget.saturating_sub(from.elapsed())) { st.p.trim(); if !st.p.edits.is_empty() { out.insert(id.clone(), st.p.edits.clone()); } shell.insert(id.clone(), st.p.touched.clone()); more = true; }
        }
        *self.code_parsed.lock().unwrap() = parsed;
        if more { self.code_publish(out, shell); }
    }

    /// The files a chat's shell commands changed, as far as the last `code_tick` knows.
    pub(super) fn shell_files(&self, id: &str) -> Arc<Vec<String>> { self.shell_out.lock().unwrap().get(id).cloned().unwrap_or_default() }

    fn code_publish(&self, out: HashMap<String, Arc<Vec<crate::code::Edit>>>, shell: HashMap<String, Arc<Vec<String>>>) {
        // (Before the poke: the feed it rebuilds counts these.)
        let paths = { let mut g = self.shell_out.lock().unwrap(); let n = |m: &HashMap<String, Arc<Vec<String>>>| m.values().map(|v| v.len()).sum::<usize>(); let ch = n(&g) != n(&shell); *g = shell; ch };
        let sig = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            // (Every edit: a commit's files come in between older ones.)
            let mut v: Vec<_> = out.iter().map(|(k, e)| (k, crate::code::sig(e))).collect();
            v.sort(); v.hash(&mut h); h.finish()
        };
        let changed = { let mut g = self.code_out.lock().unwrap(); let ch = g.0 != sig; if ch { *g = (sig, Arc::new(out)); } ch };
        if changed || paths { self.poke(); }
    }

    /// The calls that write a file, of all chats of the app: how each stands (`Chat::file_calls`). No IO.
    pub fn file_calls(&self) -> Vec<crate::chat::FileCall> {
        let chats: Vec<crate::chat::ChatRef> = self.chats.map.lock().unwrap().values().cloned().collect();
        chats.iter().flat_map(|c| c.lock().unwrap().file_calls.clone()).collect()
    }

    /// Refresh `live_code` from the running chats (no IO; each chat lock held only to copy its view). True when it changed,
    /// or when what the UI reads from the chats themselves did: the number of busy chats (the top bar's "Pause all · N") and each
    /// chat's first pending request (the home's needs-you card, `home::real_asks`).
    pub(super) fn live_tick(&self) -> bool {
        use std::hash::{Hash, Hasher};
        // (the map lock is let go before any chat lock is taken; the id is read under the chat lock, it may have been remapped)
        let chats: Vec<crate::chat::ChatRef> = self.chats.map.lock().unwrap().values().cloned().collect();
        let mut m = HashMap::new();
        let (mut busy, mut asks) = (0usize, Vec::new());
        for c in chats {
            let g = c.lock().unwrap();
            if g.busy { busy += 1; }
            if let Some(p) = g.pending.first() { asks.push((g.session_id.clone(), p.request_id.clone(), p.tool.clone(), p.summary.clone())); }
            if let Some(v) = g.live_tool.as_ref().filter(|_| g.busy).and_then(|t| t.view()) { m.insert(g.session_id.clone(), v); }
        }
        asks.sort();
        let seen = { let mut h = std::collections::hash_map::DefaultHasher::new(); (busy, &asks).hash(&mut h); h.finish() };
        let seen_moved = self.chats_seen.swap(seen, Ordering::SeqCst) != seen;
        let mut g = self.live_code.lock().unwrap();
        if seen_moved && **g == m { return true; }
        if **g == m { return false; }
        *g = Arc::new(m);
        true
    }

    /// Refresh `changes_out`: the files each live or recent (24 h) chat touched, from its transcript and `shell_out`. Own thread: reads files.
    pub(super) fn changes_tick(&self) {
        let snap = self.snapshot.read().unwrap().clone();
        let now = now_ms();
        let mut chats: Vec<&SessionView> = snap.sessions.iter().filter(|s| s.live || s.last_ts.max(s.started_at) > now - 24.0 * 3600e3).collect();
        chats.sort_by(|a, b| b.last_ts.max(b.started_at).total_cmp(&a.last_ts.max(a.started_at)));
        chats.truncate(40);
        let mut parsed = std::mem::take(&mut *self.changes_parsed.lock().unwrap());
        let mut out: HashMap<String, ChatChanges> = HashMap::new();
        let mut kept: HashSet<String> = HashSet::new();
        for s in chats {
            if self.quitting.load(Ordering::Relaxed) { return; }
            let Some(path) = self.transcripts.lock().unwrap().find(&s.session_id) else { continue };
            kept.insert(s.session_id.clone());
            let project = project_key(&snap.projects, &s.cwd).unwrap_or_else(|| s.cwd.clone());
            // A step's chat in its own git worktree names its files from there (as its `Files:` line does), not from the project folder.
            let root = if chat_worktree(&project, &s.cwd, s.board_step).is_some() { s.cwd.clone() } else { project.clone() };
            let st = parsed.entry(s.session_id.clone()).or_default();
            // Paths are named from the root: another root reads the transcript again.
            st.update(&path, &root, 8 * 1024 * 1024, |touched: &mut Vec<String>, text| { crate::changes::add_touched_jsonl(touched, text, &root); });
            // (Not kept in `st`: a file the log listed for a command can turn out to be its merge's.)
            let mut touched = st.p.clone();
            crate::changes::add_shell_paths(&mut touched, &self.shell_files(&s.session_id), &root);
            if touched.is_empty() { continue; }
            let files = s.board_step.filter(|_| !s.board_gone).and_then(|id| snap.boards.iter().find(|(p, _)| same_path(p, &project)).and_then(|(_, b)| b.steps.iter().find(|st| st.id == id)).and_then(|st| st.files.clone()));
            out.insert(s.session_id.clone(), chat_changes(touched, files.as_deref()));
        }
        parsed.retain(|k, _| kept.contains(k));
        *self.changes_parsed.lock().unwrap() = parsed;
        let sig = {
            use std::hash::{Hash, Hasher};
            let mut ids: Vec<&String> = out.keys().collect(); ids.sort();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for id in ids { (id, &out[id].touched, &out[id].out_of_scope).hash(&mut h); }
            h.finish()
        };
        let changed = { let mut g = self.changes_out.lock().unwrap(); let ch = g.0 != sig; if ch { *g = (sig, Arc::new(out)); } ch };
        if changed { self.poke(); }
    }

    /// Ask for the `git diff` of what a chat touched (`out_of_scope`: only the files outside its step's `Files:`).
    /// The text lands in `chat_diff` (None while git runs); a newer request for another chat drops this reply.
    pub fn request_diff(&self, chat: &str, out_of_scope: bool) {
        let chat = chat.to_string();
        *self.chat_diff.lock().unwrap() = Some((chat.clone(), None));
        self.job(move |b| {
            let snap = b.snapshot.read().unwrap().clone();
            let text = diff_text(&snap, &chat, out_of_scope);
            { let mut g = b.chat_diff.lock().unwrap(); if g.as_ref().is_some_and(|(id, _)| *id == chat) { *g = Some((chat.clone(), Some(text))); } }
            b.wake();
        });
    }

    pub fn link_add(&self, a: &str, b: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (a, b) = (a.to_string(), b.to_string());
        self.job(move |s| {
            let r = s.links.lock().unwrap().add(&a, &b, now_ms());
            match r { Ok(()) => { s.save_links(); s.poke(); s.wake(); } Err(e) => s.toast(e.why(), true) }
        });
    }

    pub fn link_remove(&self, a: &str, b: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (a, b) = (a.to_string(), b.to_string());
        self.job(move |s| {
            s.links.lock().unwrap().remove(&a, &b);
            s.link_told.lock().unwrap().retain(|(x, y)| !((x == &a && y == &b) || (x == &b && y == &a)));
            s.save_links(); s.poke(); s.wake();
        });
    }

    /// Apply a topic structure edit to everything that stores topic paths: chat-meta (every chat of the project) and the plan areas.
    pub(super) fn apply_topic_remap(&self, project: &str, r: &crate::topics::Remap) {
        let mut by_topic: HashMap<String, Vec<String>> = HashMap::new();
        for (id, new) in remap_meta_topics(&chat_meta_all(), project, r) { by_topic.entry(new).or_default().push(id); }
        for (new, ids) in by_topic { chat_meta_set_many(&ids, json!({ "topic": new })); }
        { let mut p = self.plans.lock().unwrap(); Arc::make_mut(&mut p).remap(project, r); }
        self.save_plans();
    }

    /// Put a chat under a topic of `project` ("" = project root). The topic must exist.
    pub fn chat_set_topic(&self, id: &str, project: &str, path: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (id, project, path) = (id.to_string(), project.to_string(), crate::topics::normalize(path));
        self.job(move |s| {
            // (Taken as it is while the saved areas can't be read.)
            if !path.is_empty() && { let t = s.topics.lock().unwrap(); topics_known() && !t.exists(&project, &path) } { s.toast("That topic doesn't exist", true); return; }
            chat_meta_set(&id, json!({ "topic": path, "topicProject": project, "topicGuess": false })); // the user's own choice: never refiled
            s.feed_key.lock().unwrap().clear(); s.poke(); s.wake();
        });
    }

    pub(super) fn plan_edit(&self, f: impl FnOnce(&mut crate::plan::Plans) -> Result<(), String> + Send + 'static) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        self.job(move |s| {
            let r = { let mut g = s.plans.lock().unwrap(); let mut p = (**g).clone(); let r = f(&mut p); if r.is_ok() { *g = Arc::new(p); } r };
            match r { Ok(()) => { s.save_plans(); s.poke(); s.wake(); } Err(e) => s.toast(e, true) }
        });
    }
    /// "Plan next part": ask the area's chat to plan the first part still to do. Sent once, now, because the user clicked
    /// (queued behind the chat's current turn if it is busy); nothing starts the work and nothing repeats. The part becomes "doing".
    pub fn plan_next_part(&self, project: &str, area: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (project, area) = (project.to_string(), crate::topics::normalize(area));
        self.job(move |s| {
            let (part, prompt) = {
                let g = s.plans.lock().unwrap();
                let Some(p) = g.next_todo(&project, &area).cloned() else { drop(g); s.toast("No part left to plan in this area", true); return };
                let prompt = crate::plan::next_part_prompt(&area, g.parts(&project, &area), &p);
                (p, prompt)
            };
            let snap = s.snapshot.read().unwrap().clone();
            let Some(chat) = area_chat(&snap, &project, &area) else { s.toast("This area has no chat yet: start one in it first", true); return };
            match s.chat_send_now(Some(&chat), &prompt, &[], None, None, None, vec![], None, false) {
                Ok(id) => {
                    { let mut g = s.plans.lock().unwrap(); let _ = Arc::make_mut(&mut g).update_part(&project, &area, part.id, crate::plan::PartUpdate { state: Some(crate::plan::PartState::Doing), chat: Some(Some(id)), ..Default::default() }); }
                    s.save_plans(); s.poke(); s.wake();
                }
                Err(e) => s.toast(e, true),
            }
        });
    }

    /// `hold`: leave our own chats out (see `build_state`).
    pub(super) fn collect_sessions(&self, hold: bool) -> Vec<Sess> {
        let mut by_id: HashMap<String, Sess> = HashMap::new();
        let mut order: Vec<String> = vec![];
        let mut put = |m: &mut HashMap<String, Sess>, s: Sess| { if !m.contains_key(&s.session_id) { order.push(s.session_id.clone()); } m.insert(s.session_id.clone(), s); };
        for e in fs::read_dir(sessions_dir()).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") { continue; }
            let Some(s) = read_json(&p) else { continue };
            let Some(sid) = vstr(&s, "sessionId") else { continue };
            let pid = s["pid"].as_u64().unwrap_or(0) as u32;
            if !session_runs(&s) { continue; }
            let kind = vstr(&s, "kind").unwrap_or("interactive");
            let is_bg = kind == "bg" || kind == "background" || s.get("jobId").is_some_and(|j| !j.is_null());
            put(&mut by_id, Sess {
                session_id: sid.into(), pid, cwd: vstr(&s, "cwd").unwrap_or("").into(),
                kind: if is_bg { "background".into() } else { kind.into() },
                bg_id: if is_bg { vstr(&s, "jobId").map(Into::into) } else { None },
                live: true, status: vstr(&s, "status").unwrap_or("").into(), name: vstr(&s, "name").map(Into::into),
                started_at: s["startedAt"].as_f64().unwrap_or(0.0), bridge: vstr(&s, "bridgeSessionId").map(Into::into), chat: None,
            });
        }
        for b in self.bg_list.lock().unwrap().iter() {
            let Some(sid) = vstr(b, "sessionId") else { continue };
            let bkind = vstr(b, "kind").unwrap_or("");
            if let Some(prev) = by_id.get_mut(sid) {
                // The session file is fresher for busy/idle, but only `claude agents` reports blocked states.
                if let Some(st) = vstr(b, "status") { if st != "busy" && st != "idle" { prev.status = st.into(); } }
                if prev.bg_id.is_none() && bkind == "background" { prev.bg_id = vstr(b, "id").map(Into::into); }
                continue;
            }
            let pid = b["pid"].as_u64().unwrap_or(0) as u32;
            if bkind == "interactive" && !pid_alive(pid) { continue; }
            let state = vstr(b, "state").unwrap_or("");
            put(&mut by_id, Sess {
                session_id: sid.into(), pid, cwd: vstr(b, "cwd").unwrap_or("").into(), kind: bkind.into(),
                bg_id: if bkind == "background" { vstr(b, "id").map(Into::into) } else { None },
                live: if bkind == "background" { !matches!(state, "done" | "stopped" | "failed") } else { true },
                status: vstr(b, "status").or(vstr(b, "state")).unwrap_or("").into(), name: vstr(b, "name").map(Into::into),
                started_at: b["startedAt"].as_f64().unwrap_or(0.0), bridge: None, chat: None,
            });
        }
        for c in if hold { vec![] } else { self.chats.all() } {
            let g = c.lock().unwrap();
            // Closed for being idle (`Chat::rest`): its row stays as it was. Taken up in a terminal since: that one is shown.
            if g.rested && !g.alive && by_id.get(&g.session_id).is_some_and(|s| s.live) { continue; }
            let open = g.alive || g.rested;
            let status = if !g.pending.is_empty() { "needs permission" } else if g.busy { "busy" } else if open { "idle" } else { "closed" };
            let prev = by_id.remove(&g.session_id);
            let s = Sess {
                session_id: g.session_id.clone(), pid: prev.as_ref().map_or(0, |p| p.pid), cwd: g.cwd.clone(), kind: "dashboard".into(), bg_id: None,
                live: open, status: status.into(), name: g.name.clone().or(prev.as_ref().and_then(|p| p.name.clone())),
                started_at: g.started_at, bridge: None, chat: Some(c.clone()),
            };
            drop(g);
            put(&mut by_id, s);
        }
        for s in self.recent_closed() {
            let Some(sid) = vstr(&s, "sessionId") else { continue };
            if by_id.contains_key(sid) { continue; }
            put(&mut by_id, Sess {
                session_id: sid.into(), pid: 0, cwd: vstr(&s, "cwd").unwrap_or("").into(), kind: "closed".into(), bg_id: None, live: false,
                status: "closed".into(), name: vstr(&s, "name").map(Into::into), started_at: s["startedAt"].as_f64().unwrap_or(0.0), bridge: None, chat: None,
            });
        }
        // Past dashboard chats that aren't running show as chats you can type to.
        let meta = chat_meta_all();
        for s in by_id.values_mut() {
            if !s.live && s.chat.is_none() {
                if let Some(m) = meta.get(&s.session_id) {
                    s.kind = "dashboard".into(); s.bg_id = None; s.status = "closed".into();
                    s.cwd = saved_cwd(m, std::mem::take(&mut s.cwd));
                    if let Some(n) = vstr(m, "name") { s.name = Some(n.into()); }
                }
            }
        }
        order.into_iter().filter_map(|id| by_id.remove(&id)).collect()
    }

    /// Sessions whose terminal was closed, from transcripts touched in the last 30 days.
    pub(super) fn recent_closed(&self) -> Vec<Value> {
        // Saved (`closed-scan.json`, by mtime) so a start doesn't read a 64 KB tail of every transcript of the month again.
        static CACHE: std::sync::OnceLock<Mutex<ClosedScan>> = std::sync::OnceLock::new();
        let mut cache = CACHE.get_or_init(|| Mutex::new(ClosedScan::load(&closed_scan_file()))).lock().unwrap();
        let (mut listed, mut save) = (vec![], None);
        let list = scan_closed(&self.closed, || {
            let kept: HashSet<String> = self.kept.lock().unwrap().kept.clone();
            let list = Self::read_closed(&mut cache, &kept, &mut listed);
            if !PASSIVE.load(Ordering::Relaxed) { save = cache.take_bytes(); }
            list
        });
        drop(cache);
        self.transcripts.lock().unwrap().seed(&listed);
        if let Some(bytes) = save { let _ = write_atomic(&closed_scan_file(), &bytes); }
        list
    }

    /// Goes over every transcript for `recent_closed` (`kept` chats skip the 30-day cut); `listed` gets each file's size and mtime.
    fn read_closed(cache: &mut ClosedScan, kept: &HashSet<String>, listed: &mut Vec<(std::path::PathBuf, u64, f64)>) -> Vec<Value> {
        // 30 days (Claude Code's own transcript cleanup); per-file results are cached by mtime so the 15 s rescan stays cheap.
        let cutoff = now_ms() - 30.0 * 24.0 * 3600e3;
        let mut list = vec![];
        let mut seen: HashSet<std::path::PathBuf> = HashSet::new();
        for d in fs::read_dir(projects_dir()).into_iter().flatten().flatten() {
            for f in fs::read_dir(d.path()).into_iter().flatten().flatten() {
                let p = f.path();
                if p.extension().is_none_or(|x| x != "jsonl") { continue; }
                let Ok(md) = f.metadata() else { continue };
                let mt = mtime_ms(&md);
                if mt < cutoff && !p.file_stem().is_some_and(|s| kept.contains(&*s.to_string_lossy())) { continue; }
                seen.insert(p.clone());
                listed.push((p.clone(), md.len(), mt));
                // Within a microsecond: a saved mtime may come back from JSON one bit off.
                if let Some((m, v)) = cache.files.get(&p) { if (*m - mt).abs() < 1e-3 { if let Some(v) = v { list.push(v.clone()); } continue; } }
                cache.dirty = true;
                let tail = read_tail(&p, 64 * 1024);
                let Some(cwd) = tail.iter().rev().find_map(|e| vstr(e, "cwd")) else { cache.files.insert(p, (mt, None)); continue };
                let low = cwd.to_lowercase();
                if low.contains("appdata") || low.contains("\\temp") { cache.files.insert(p, (mt, None)); continue; }
                let title = tail.iter().rev().find(|e| matches!(vstr(e, "type"), Some("custom-title" | "ai-title" | "summary")));
                let name = title.and_then(|t| vstr(t, "customTitle").or(vstr(t, "aiTitle")).or(vstr(t, "title")).or(vstr(t, "summary")));
                let born = md.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
                let v = json!({ "sessionId": p.file_stem().unwrap().to_string_lossy(), "cwd": cwd, "name": name, "startedAt": born });
                cache.files.insert(p, (mt, Some(v.clone())));
                list.push(v);
            }
        }
        let before = cache.files.len();
        cache.files.retain(|p, _| seen.contains(p));
        if cache.files.len() != before { cache.dirty = true; }
        list
    }

    /// `meta` = this session's chat-meta entry (the caller already has the whole file loaded).
    /// `quick` (the first snapshot): skip reading whole transcripts for titles; the next rebuild fills them in.
    pub(super) fn best_title(&self, id: &str, sum: Option<&Summary>, fallback: String, meta: &Value, quick: bool, ttl: Duration) -> String {
        // Piece by piece, so the open chat's feed gets `transcripts` in between.
        let up = sum.filter(|_| !quick).map(|s| loop {
            let (up, more) = self.transcripts.lock().unwrap().titles_step(&s.file, ttl, crate::transcript::STATS_PIECE);
            if !more { break up; }
            std::thread::sleep(Duration::from_millis(1)); // the lock isn't fair (see `phone_stats`)
        }).unwrap_or_default();
        let custom = sum.and_then(|s| s.custom_title.clone()).or(up.0);
        let ai = sum.and_then(|s| s.ai_title.clone()).or(up.1);
        let t = self.titles.lock().unwrap().entry(id);
        let hist: Vec<&str> = t["history"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        let custom = custom.filter(|c| !hist.contains(&c.as_str()) && Some(c.as_str()) != vstr(&meta, "firstName") && Some(c.as_str()) != vstr(&meta, "name"));
        custom.or(vstr(&t, "title").map(Into::into)).or(ai).unwrap_or(fallback)
    }

    /// `hold`: a first look taken while the chat hosts are being reattached; shows it but starts nothing on the boards. A chat in the
    /// middle of its replay reads as busy, idle or asking at random, so this pass goes by Claude's own session files, without our chats.
    pub(super) fn build_state(&self, hold: bool) {
        let mut prof = Prof::new();
        // The first two passes of the real app write where their time went to crash.log (a slow start after a reboot shows its cause).
        if !PASSIVE.load(Ordering::Relaxed) && STARTUP_LOGGED.load(Ordering::Relaxed) < 2 { prof.on = true; }
        let sessions = self.collect_sessions(hold);
        prof.mark("collect");
        *self.live_ids.lock().unwrap() = sessions.iter().filter(|s| s.live).map(|s| s.session_id.clone()).collect();
        let (mut limits, readings) = plan_limits_and_readings(); // before the usage: it counts from when these windows opened
        { let (mut log, now) = (self.limit_log.lock().unwrap(), now_ms()); log.record(readings, now, PASSIVE.load(Ordering::Relaxed)); limits.look_ahead(&log, now); }
        // Don't wait for a running scan (the first one reads a week of transcripts): show the last summary instead.
        let usage = match self.usage.try_lock() {
            Ok(u) => { let s = u.summary_for(&limits); *self.usage_last.lock().unwrap() = s.clone(); s }
            Err(_) => self.usage_last.lock().unwrap().clone(),
        };
        let now = now_ms();
        let mut out = vec![];
        let mut want_titles = vec![];
        let mut limit_stopped: HashSet<String> = HashSet::new();
        let mut board_levels: HashMap<String, Level> = HashMap::new(); // chats the boards see by another level than the one shown
        // Without the chats' saved entries no chat is filed and no step looks started: the board and the filing below wait for them.
        let meta_known = chat_meta_known();
        let all_meta = chat_meta_all();
        prof.mark("usage+meta");
        let quick = !self.snapshot.read().unwrap().ready; // first snapshot: get the window filled fast
        // Work on a copy; a delete clicked meanwhile (`chat_delete`) is merged back at the end.
        let (mut kept, kept_at_start) = { let k = self.kept.lock().unwrap(); (KeptChats { kept: k.kept.clone(), deleted: k.deleted.clone() }, k.deleted.clone()) };
        let mut stopped_early: HashSet<String> = HashSet::new();
        let mut looked: HashSet<String> = HashSet::new(); // summarized this pass, shown or not: their cached summaries stay
        let (prev_changes, extras) = (self.snapshot.read().unwrap().changes.clone(), extras_on());
        self.extras_flag.store(extras, Ordering::Relaxed);
        for s in &sessions {
            let is_kept = kept.kept.contains(&s.session_id);
            // Old closed sessions are never shown unless kept: skip reading their transcripts (the first pass used to read all 30 days).
            if !is_kept && !s.live && s.chat.is_none() && s.started_at <= now - 2.0 * 86400e3 {
                let mt = prof.time("old-mtime", || self.transcripts.lock().unwrap().mtime_ttl(&s.session_id, Duration::from_secs(60)));
                if mt.is_some_and(|mt| mt <= now - 2.0 * 86400e3) { continue; }
            }
            // Deleted and nothing written since: `hides` below would drop it, so don't read it. (The cut above misses it when a folder move gave
            // the file a new creation time.)
            if !s.live && s.chat.is_none() && let Some(&at) = kept.deleted.get(&s.session_id) {
                let mt = prof.time("old-mtime", || self.transcripts.lock().unwrap().mtime_ttl(&s.session_id, Duration::from_secs(20)));
                if mt.is_some_and(|mt| still_deleted(mt, at)) { continue; }
            }
            let m = &all_meta[&s.session_id];
            // A chat that isn't running doesn't change: its files are looked at again only every 20 s.
            let ttl = if s.live || s.chat.is_some() { Duration::ZERO } else { Duration::from_secs(20) };
            let sum = prof.time("summarize", || self.transcripts.lock().unwrap().summarize_ttl(&s.session_id, 8, 900, ttl));
            looked.insert(s.session_id.clone());
            let sl = prof.time("statusline", || crate::usage::session_status_line_ttl(&s.session_id, ttl));
            let agents_running = if s.live { prof.time("subagents", || self.transcripts.lock().unwrap().subagents(&s.session_id, true, false).iter().filter(|a| a.state == "running").count()) } else { 0 };
            let (mut level, mut label) = level_of(s, sum.as_deref());
            if level == Level::Ready { if let Some((kind, text)) = sum.as_ref().and_then(|x| x.api_error.as_ref()) { level = Level::Failed; label = stop_label(kind, text); if is_limit_stop(kind, text) { limit_stopped.insert(s.session_id.clone()); } } }
            // A chat that died or was closed in the middle of its turn is not a finished step.
            let (seen, limit) = board_level(level, s.live, s.chat.as_ref().is_some_and(|c| c.lock().unwrap().died), sum.as_deref());
            if seen != level { board_levels.insert(s.session_id.clone(), seen); }
            if limit { limit_stopped.insert(s.session_id.clone()); }
            // What it waits on. A permission prompt or an open question comes from the chat itself; in-process waits (subagents, background tasks) keep it Busy.
            let mut wait = Wait::None;
            if level == Level::You {
                let asks = s.chat.as_ref().and_then(|c| c.lock().unwrap().pending.first().map(|p| p.tool == "AskUserQuestion" || p.tool == "ExitPlanMode"));
                let prompt = { let low = s.status.to_lowercase(); low.contains("permission") || low.contains("approv") }; // a terminal session at a permission prompt
                wait = match asks { Some(true) => Wait::Decision(String::new()), Some(false) => Wait::Ok, None if prompt => Wait::Ok, None => Wait::Reply(String::new()) };
            }
            if level == Level::Ready && agents_running > 0 { level = Level::Busy; label =format!("{agents_running} subagent{} working", if agents_running > 1 { "s" } else { "" }); }
            if level == Level::Ready {
                if let Some(x) = sum.as_ref() {
                    // What the chat itself said its turn ended on (its `<state>` line) beats every guess. The boards keep going by the old sign
                    // (a reply ending in "?"), whatever is shown here, so nothing new can stall them.
                    let old = if x.asks_you { Level::You } else { Level::Ready };
                    let told = x.told.as_deref().and_then(parse_turn_state);
                    if let Some(w) = prof.time("jobs", || job_wait(x, told.as_ref(), now, || jobs_running(&self.transcripts, &s.session_id))) { level = Level::Busy; wait = w; }
                    else if let Some(w) = told {
                        // A board step has its own reviewer; any other chat that says done or waiting, but reads like it needs you, gets a second look.
                        let (second, asking) = if m["boardStep"].is_null() { self.second_look(&s.session_id, x, &w, extras && now - x.last_ts < RECAP_FRESH_MS) } else { (None, false) };
                        if asking && now - x.mtime < 15_000.0 { level = Level::Busy; label = "Working".into(); } // as below: the column and the notice come once
                        else { (level, wait) = told_end(w, second, now - x.last_ts); }
                    }
                    else {
                        // A chat that doesn't say (a terminal session, or one started before chats were told to): Haiku reads how the reply ended.
                        match prof.time("turn_state", || self.turn_state(&s.session_id, x)) {
                            (Some(Wait::None), _) => {}
                            (Some(Wait::On(_)), _) => {} // a guessed wait on something else was wrong too often (status summaries, old notes): only the chat's own word or a real background task counts
                            (Some(w), _) => { if !matches!(w, Wait::On(_)) { level = Level::You; } wait = w; }
                            // Still asking, right after the turn ended: stay "Working" so the notice and the column come once, with the answer.
                            (None, true) if now - x.mtime < 45_000.0 => { level = Level::Busy; label = "Working".into(); }
                            (None, _) => if x.asks_you { level = Level::You; wait = Wait::Reply(String::new()); },
                        }
                    }
                    if level != old && level != Level::Busy { board_levels.insert(s.session_id.clone(), old); }
                }
            }
            if let Some(l) = wait.label() { label = l; }
            // A closed chat isn't always a finished one: what it said it still waited on goes with it (its label stays "Closed").
            if !s.live && m["boardStep"].is_null() { wait = sum.as_ref().and_then(|x| x.told.as_deref()).and_then(parse_turn_state).unwrap_or_default(); }
            let fallback = s.name.clone().or(sum.as_ref().and_then(|x| x.last_user_prompt.as_ref().map(|p| clip(p, 48)))).unwrap_or_else(|| s.session_id.chars().take(8).collect());
            let chat_model = s.chat.as_ref().and_then(|c| { let g = c.lock().unwrap(); if g.busy { g.model.clone() } else { None } });
            let last_ts = sum.as_ref().map(|x| x.last_ts).unwrap_or(0.0);
            let v = SessionView {
                session_id: s.session_id.clone(), bg_id: s.bg_id.clone(),
                remote_url: s.bridge.as_ref().filter(|b| s.kind != "dashboard" && s.live && b.starts_with("session_") && b[8..].chars().all(|c| c.is_ascii_alphanumeric())).map(|b| format!("https://claude.ai/code/{b}")),
                kind: s.kind.clone(), name: prof.time("title", || self.best_title(&s.session_id, sum.as_deref(), fallback, m, quick, ttl)), cwd: s.cwd.clone(), live: s.live, level, label, wait,
                last_activity: sum.as_ref().and_then(|x| x.last_activity.clone()), last_ts, started_at: s.started_at,
                tokens_today: usage.per_session_today.get(&s.session_id).copied(), cost_usd: usage.per_session_cost.get(&s.session_id).copied(), tokens_total: usage.per_session_tokens.get(&s.session_id).copied(),
                model: chat_model.or(sum.as_ref().and_then(|x| x.model.clone())).or(sl.as_ref().and_then(|x| x.model.clone())),
                agents_running, context_pct: sl.and_then(|x| x.context_pct), is_our_chat: s.chat.is_some(),
                saved_model: vstr(m, "model").map(Into::into),
                saved_effort: vstr(m, "effort").filter(|e| !e.is_empty()).map(Into::into),
                credit: s.chat.as_ref().map(|c| c.lock().unwrap().credit).unwrap_or_else(|| vstr(m, "billing") == Some("credit")),
                saved_billing: vstr(m, "billing").filter(|b| !b.is_empty()).map(Into::into),
                add_dirs: meta_dirs(m),
                branch: prof.time("branch", || crate::util::git_branch_ttl(&s.cwd, Duration::from_secs(5))),
                board_step: m["boardStep"].as_u64().map(|x| x as u32),
                board_gone: m["boardGone"].as_bool().unwrap_or(false),
                // A note on the turn that just ended. Asked only for chats that finished lately (a restart must not ask about every old chat)
                // and not in the first seconds (a turn that goes on at once would cost a call for nothing).
                // A note that was written stays for as long as that reply is the chat's last (also closed, also after a restart).
                recap: prof.time("recap", || sum.as_ref().and_then(|x| self.recap(&s.session_id, x, prev_changes.get(&s.session_id).map(|c| c.touched.as_slice()),
                    extras && level == Level::Ready && (s.live || s.chat.is_some()) && (RECAP_SETTLE_MS..RECAP_FRESH_MS).contains(&(now - x.mtime))))),
            };
            let active = s.live && matches!(level, Level::You | Level::Busy | Level::Failed);
            if level == Level::Failed || (!s.live && sum.as_ref().is_some_and(|x| x.api_error.is_some())) { stopped_early.insert(s.session_id.clone()); }
            if kept.hides(&s.session_id, active, last_ts) { continue; }
            if is_kept || s.live || (last_ts.max(s.started_at)) > now - 2.0 * 86400e3 {
                if s.live || last_ts > now - 6.0 * 3600e3 { if let Some(sum) = &sum { want_titles.push((s.session_id.clone(), sum.clone())); } }
                out.push(v);
            }
        }
        prof.mark("sessions-rest");
        let n_looked = looked.len();
        for (id, sum) in want_titles { self.want_title(&id, &sum); }
        // Every chat shown once stays until the user deletes it. A delete made while this pass ran wins (merge, don't overwrite).
        let new_ids: Vec<String> = out.iter().map(|s| s.session_id.clone()).filter(|id| !kept.kept.contains(id)).collect();
        let undeleted: Vec<String> = kept_at_start.keys().filter(|id| !kept.deleted.contains_key(*id)).cloned().collect();
        {
            let mut k = self.kept.lock().unwrap();
            let mut dirty = !new_ids.is_empty();
            for id in new_ids { if !k.deleted.contains_key(&id) { k.kept.insert(id); } }
            // Came back (new activity) during this pass: drop the mark, unless it was deleted again meanwhile.
            for id in undeleted { if k.deleted.get(&id) == kept_at_start.get(&id) { k.deleted.remove(&id); dirty = true; } }
            // Deleted while this pass ran: keep it out of this snapshot too.
            out.retain(|s| !k.deleted.get(&s.session_id).is_some_and(|at| s.last_ts <= *at + 2000.0));
            drop(k);
            if dirty { self.save_kept(); }
        }
        // Notices: a live session that just finished or started needing you.
        {
            let notices = new_notices(&mut self.last_levels.lock().unwrap(), &out, hold);
            if !notices.is_empty() { self.notices.lock().unwrap().extend(notices); }
        }
        { // The open chat stays cached even when it isn't in the list.
            let mut listed: HashSet<String> = sessions.iter().map(|s| s.session_id.clone()).collect();
            let open: HashSet<String> = self.selected.lock().unwrap().iter().cloned().collect();
            listed.extend(open.iter().cloned());
            let (save, sums) = { let mut t = self.transcripts.lock().unwrap(); t.trim(&looked, &listed, &open); if PASSIVE.load(Ordering::Relaxed) { (None, None) } else { (t.title_scan_bytes(), t.summary_scan_save()) } };
            if let Some((path, bytes)) = save { let _ = write_atomic(&path, &bytes); }
            if let Some(s) = sums { if let Some(bytes) = s.bytes() { let _ = write_atomic(&s.path, &bytes); } }
        }
        prof.mark("kept+notices+trim");
        let f = self.fable.lock().unwrap().clone();
        let projects_known = projects_known();
        let projects = load_projects();
        let (boards, board_why) = { let mut c = self.boards.lock().unwrap(); (c.load(&projects.iter().map(|p| p.path.clone()).collect::<Vec<_>>()), c.why()) };
        prof.mark("boards-load");
        // A step's chat = the newest session the board started for it in that project.
        let board_chats: HashMap<String, HashMap<u32, (String, crate::board::ChatState)>> = boards.iter().map(|(path, b)| (path.clone(), b.steps.iter().filter_map(|st| out.iter().filter(|s| s.board_step == Some(st.id) && !s.board_gone && (same_path(&s.cwd, path) || (st.worktree && same_path(&s.cwd, &crate::worktree::dir(std::path::Path::new(path), st.id).to_string_lossy()))))
            .max_by(|a, b| a.last_ts.max(a.started_at).total_cmp(&b.last_ts.max(b.started_at)))
            .map(|s| (st.id, (s.session_id.clone(), board_chat_state(board_levels.get(&s.session_id).copied().unwrap_or(s.level), limit_stopped.contains(&s.session_id)))))).collect())).collect();
        let board_tasks: HashMap<String, HashMap<u32, crate::board::Task>> = boards.iter().map(|(path, b)| (path.clone(), b.tasks(|id| board_chats.get(path).and_then(|c| c.get(&id)).cloned()))).collect();
        let board_unverified = unverified_steps(&boards, &board_tasks, &all_meta);
        prof.mark("board-tasks");
        let held_look = hold || !meta_known || !projects_known || boards_unread();
        let (mut board_auto, starts, continues, gate_work) = self.board_auto_tick(&boards, &board_tasks, &board_chats, &out, &limits, now, held_look);
        let stopped = self.board_errors_tick(&boards, &board_why, &mut board_auto, now, held_look);
        prof.mark("board-auto");
        // A step chat whose check or review is under way shows as working (after the boards read it: they still see it finished).
        for (path, chats) in &board_chats {
            for (id, (sid, _)) in chats {
                let Some(t) = board_tasks.get(path).and_then(|t| t.get(id)) else { continue };
                let Some(s) = out.iter_mut().find(|s| &s.session_id == sid) else { continue };
                if let Some(l) = checking_label(s.level, t.state, board_auto.checks.get(path).and_then(|c| c.get(id))) { s.level = Level::Busy; s.wait = Wait::None; s.label = l.into(); }
            }
        }
        let history = self.history.lock().unwrap().clone();
        let agents = boards.keys().map(|p| (p.clone(), crate::board::agents(p))).collect();
        let topics_known = topics_known(); // before the copy: true = the copy has what the file holds
        let topics = self.topics.lock().unwrap().clone();
        let plans = self.plans.lock().unwrap().clone();
        let console = self.console_out.lock().unwrap().1.clone();
        let code = self.code_out.lock().unwrap().1.clone();
        let links: Vec<LinkView> = { let l = self.links.lock().unwrap(); l.links.iter().map(|k| LinkView { a: k.a.clone(), b: k.b.clone(), budget: k.budget, max_budget: k.max_budget, queued: l.queued_for(&k.a) + l.queued_for(&k.b) }).collect() };
        prof.mark("misc");
        // Chats nobody has filed (ours, or finished ones; no `topic` in their meta, not even ""): once named, file by the best area match. A chat the user filed is never touched.
        // The word match runs in a read-only copy too (so `--bench` and `CATZ_PROF` see its cost); only filing and asking are skipped there.
        let passive = PASSIVE.load(Ordering::Relaxed);
        let mut auto_filed: HashMap<String, String> = HashMap::new();
        {
            // What `suggest` learns from: each project's filed chats (topic, title), grouped once a pass (each unfiled chat used to scan
            // every shown chat: ~60 ms a pass with 800 shown), with a hash of the group and the project's areas.
            let mut learned_by: HashMap<String, (Vec<(&str, &str, &str)>, u64)> = HashMap::new();
            for s in &out {
                let Some(t) = vstr(&all_meta[&s.session_id], "topic").filter(|t| !t.is_empty()) else { continue };
                let Some(k) = project_key(&projects, &s.cwd) else { continue };
                learned_by.entry(k).or_default().0.push((s.session_id.as_str(), t, s.name.as_str()));
            }
            let group_sig = |key: &str, g: &[(&str, &str, &str)]| { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); (key, g, topics.paths(key)).hash(&mut h); h.finish() };
            for (k, g) in learned_by.iter_mut() { g.1 = group_sig(k, &g.0); }
            // Chats whose match found nothing, by the hash of what it read: skipped until that changes. Taken out for the pass (filing
            // writes files); all forgotten every 5 minutes, so a full pass still comes now and then.
            let mut no_match = std::mem::replace(&mut *self.no_area_match.lock().unwrap(), (Instant::now(), HashMap::new()));
            if no_match.0.elapsed() > Duration::from_secs(300) { no_match = (Instant::now(), HashMap::new()); }
            let mut candidates: HashSet<&str> = HashSet::new();
            for s in out.iter().filter(|s| meta_known && topics_known && (s.is_our_chat || !s.live) && (all_meta[&s.session_id].get("topic").is_none() || all_meta[&s.session_id]["topicGuess"] == true) && s.name.as_str() != s.session_id.chars().take(8).collect::<String>()) {
                let Some(key) = project_key(&projects, &s.cwd) else { continue };
                candidates.insert(&s.session_id);
                let title = match vstr(&all_meta[&s.session_id], "firstName").filter(|f| *f != s.name.as_str()) { Some(f) => format!("{} {f}", s.name), None => s.name.clone() }; // the first message names the chat too
                let guessed = all_meta[&s.session_id]["topicGuess"] == true; // a step chat filed under a guess: the word match was already used
                if !guessed {
                    let (group, gsig) = learned_by.get(&key).map(|(g, h)| (g.as_slice(), *h)).unwrap_or_else(|| (&[], group_sig(&key, &[])));
                    let sig = { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); (gsig, &title).hash(&mut h); h.finish() };
                    if no_match.1.get(&s.session_id) != Some(&sig) {
                        let learned: Vec<(&str, &str)> = group.iter().filter(|g| g.0 != s.session_id).map(|g| (g.1, g.2)).collect();
                        match topics.suggest(&key, &title, &learned) {
                            Some(area) => { no_match.1.remove(&s.session_id); if !passive { self.file_chat(&s.session_id, &key, &area); auto_filed.insert(s.session_id.clone(), area); } continue; }
                            None => { no_match.1.insert(s.session_id.clone(), sig); }
                        }
                    }
                }
                if passive { continue; }
                // No word match: with the helpers on, the model picks from the project's areas, once per title. Only chats active lately (not every old one after a restart).
                let paths = topics.paths(&key);
                if paths.is_empty() || !(s.live || now - s.last_ts < RECAP_FRESH_MS) { continue; }
                let akey = reply_key(&format!("{title}\n{}", paths.join("\n")));
                let ans = self.extras.lock().unwrap().get_or_queue(ExtraKind::Area, &s.session_id, akey, extras, || area_question(&title, &paths));
                match ans {
                    // An area that still exists; "" = it found none (a guessed one then stays where it is).
                    Some(a) => if let Some(area) = (!a.is_empty()).then(|| topics.canonical(&key, &a)).flatten() {
                        self.file_chat(&s.session_id, &key, &area); if guessed { chat_meta_set(&s.session_id, json!({ "topicGuess": false })); } auto_filed.insert(s.session_id.clone(), area);
                    } else if guessed { chat_meta_set(&s.session_id, json!({ "topicGuess": false })); },
                    None => if extras { self.pump_extras(); },
                }
            }
            no_match.1.retain(|id, _| candidates.contains(id.as_str()));
            *self.no_area_match.lock().unwrap() = no_match;
        }
        prof.mark("auto-file");
        let chat_topics: HashMap<String, String> = out.iter().filter_map(|s| {
            let key = project_key(&projects, &s.cwd)?;
            let t = topics.resolve(&key, auto_filed.get(&s.session_id).map(String::as_str).or(vstr(&all_meta[&s.session_id], "topic")).unwrap_or(""));
            if t.is_empty() { None } else { Some((s.session_id.clone(), t)) }
        }).collect();
        prof.mark("chat_topics");
        let last_action: HashMap<String, String> = out.iter().filter_map(|s| last_action_line(console.get(&s.session_id).map(|v| v.as_slice()), s.last_activity.as_deref()).map(|l| (s.session_id.clone(), l))).collect();
        crate::buildq::set_acts(out.iter().filter(|s| s.live && s.level == Level::Busy).map(|s| (s.session_id.clone(), crate::buildq::act_word(s.last_activity.as_deref().unwrap_or(""), console.get(&s.session_id).map_or(&[], |v| v.as_slice())))).collect());
        let (changes_sig, changes) = { let c = self.changes_out.lock().unwrap(); (c.0, c.1.clone()) };
        let (git_sig, git) = { let c = self.git_out.lock().unwrap(); (c.0, c.1.clone()) };
        prof.mark("last_action");
        let uncommitted = super::gitops::uncommitted(&out, &projects, &changes, &git);
        prof.mark("uncommitted");
        let tokens = Arc::new(token_totals(&out, &projects, &chat_topics, &self.history_sessions.lock().unwrap()));
        prof.mark("tokens");
        let project_used = project_used(&projects, &out);
        prof.mark("project_used");
        let (mcp_servers, mcp_set, mcp_used) = (crate::mcp::user_servers(), crate::mcp::load_choices(), crate::mcp::used().map(Arc::new));
        // How long a start took to fill the window (first pass) and the titles (second), in crash.log: the slow part after a reboot.
        {
            let stage = if quick { 1 } else { 2 };
            if STARTUP_LOGGED.fetch_max(stage, Ordering::Relaxed) < stage && (!PASSIVE.load(Ordering::Relaxed) || prof.on) {
                eprintln!("startup: {} {:.1} s after start ({} chats, this pass {:.1} s)", if quick { "list shown" } else { "titles filled" }, START.elapsed().as_secs_f64(), out.len(), prof.t0.elapsed().as_secs_f64());
            }
        }
        let snap = Snapshot { project_used, mcp_servers, mcp_set, mcp_used, ready: true, sessions: out, projects, usage, history, limits, fable_checking: f.0, fable_error: f.1, boards, board_why, board_tasks, board_unverified, board_auto, agents, links, console, code, topics, chat_topics, plans, last_action, stopped_early, changes, git, uncommitted, tokens };
        // Repaint only if something you could see changed.
        let sig = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            // Named parts, so `CATZ_PROF` can say which one moved.
            let mut parts: Vec<(&'static str, u64)> = vec![];
            macro_rules! cut { ($n:expr) => { parts.push(($n, std::mem::take(&mut h).finish())) } }
            for s in &snap.sessions { (&s.session_id, &s.last_activity).hash(&mut h); } cut!("sess.act");
            for s in &snap.sessions { (s.last_ts as u64).hash(&mut h); } cut!("sess.ts");
            for s in &snap.sessions { s.context_pct.map(|x| x as u64).hash(&mut h); } cut!("sess.ctx");
            for s in &snap.sessions { (s.level as u8, s.live, &s.label).hash(&mut h); s.wait.hash(&mut h); } cut!("sess.level");
            for s in &snap.sessions { (&s.session_id, &s.name, &s.model, &s.kind, &s.saved_model, &s.add_dirs).hash(&mut h); s.branch.hash(&mut h); s.saved_effort.hash(&mut h); s.recap.hash(&mut h); s.credit.hash(&mut h); s.saved_billing.hash(&mut h); } cut!("sess");
            for l in [&snap.limits.five_hour, &snap.limits.seven_day, &snap.limits.fable] { l.as_ref().map(|l| ((l.pct * 10.0) as i64, l.resets_at.map(|r| r as i64), l.stale)).hash(&mut h); } snap.limits.outlook.map(|o| o.map(|o| o.rounded())).hash(&mut h); cut!("limits");
            (snap.usage.today.output, snap.usage.today.requests, snap.fable_checking, &snap.fable_error, snap.projects.len()).hash(&mut h); cut!("usage");
            let mut bs: Vec<_> = snap.boards.iter().map(|(k, b)| (k, &b.raw)).collect(); bs.sort(); bs.hash(&mut h);
            let mut why: Vec<_> = snap.board_why.iter().collect(); why.sort(); why.hash(&mut h);
            let mut un: Vec<_> = snap.board_unverified.iter().flat_map(|(k, m)| m.iter().map(move |(id, w)| (k, *id, w))).collect(); un.sort(); un.hash(&mut h); cut!("boards");
            let a = &snap.board_auto;
            let mut on: Vec<_> = a.on.iter().collect(); on.sort(); on.hash(&mut h);
            a.pause.map(|p| ((p.pct * 10.0) as i64, p.weekly, p.until.map(|u| u as i64))).hash(&mut h);
            a.low_mem.map(|l| l.free >> 30).hash(&mut h); // (whole GB: the number moves all the time)
            let mut held: Vec<_> = a.held.iter().collect(); held.sort(); held.hash(&mut h);
            let mut broken: Vec<_> = a.broken.iter().collect(); broken.sort(); broken.hash(&mut h);
            let mut tw: Vec<_> = a.trust_waits.iter().collect(); tw.sort(); tw.hash(&mut h); let mut st: Vec<_> = a.stuck.iter().collect(); st.sort(); st.hash(&mut h);
            let mut at: Vec<(&String, u32, i64)> = a.held_at.iter().flat_map(|(k, m)| m.iter().map(move |(id, t)| (k, *id, *t as i64))).collect(); at.sort(); at.hash(&mut h);
            let mut res: Vec<(&String, u32, i64)> = a.resume_at.iter().flat_map(|(k, m)| m.iter().map(move |(id, t)| (k, *id, *t as i64))).collect(); res.sort(); res.hash(&mut h);
            let mut wr: Vec<(&String, &String, usize)> = a.wraps.iter().flat_map(|(k, m)| m.iter().map(move |(s, t)| (k, s, t.len()))).collect(); wr.sort(); wr.hash(&mut h);
            let mut chk: Vec<String> = a.checks.iter().flat_map(|(k, m)| m.iter().map(move |(id, c)| format!("{k}|{id}|{:?}|{:?}|{}|{:?}", c.phase, c.attempt, c.retries, c.result.as_ref().map(|r| (&r.outcome, r.tail.len()))))).collect(); chk.sort(); chk.hash(&mut h); cut!("auto");
            snap.links.iter().map(|l| (&l.a, &l.b, l.budget, l.queued)).collect::<Vec<_>>().hash(&mut h); cut!("links");
            format!("{:?}{:?}", snap.topics, snap.plans).hash(&mut h);
            let mut ct: Vec<_> = snap.chat_topics.iter().collect(); ct.sort(); ct.hash(&mut h); cut!("topics");
            console_sig(&snap.console).hash(&mut h); cut!("console");
            self.code_out.lock().unwrap().0.hash(&mut h); cut!("code");
            changes_sig.hash(&mut h); cut!("changes"); git_sig.hash(&mut h); cut!("git");
            let mut st: Vec<(&String, u32, u64, u64)> = snap.tokens.by_step.iter().flat_map(|(k, m)| m.iter().map(move |(id, w)| (k, *id, w.output, w.input))).collect(); st.sort(); st.hash(&mut h);
            let mut ar: Vec<(&String, &String, u64, u64)> = snap.tokens.by_area.iter().flat_map(|(k, m)| m.iter().map(move |(a, w)| (k, a, w.output, w.input))).collect(); ar.sort(); ar.hash(&mut h); cut!("tokens");
            parts
        };
        let sig = { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); sig.hash(&mut h); (h.finish(), sig) };
        let (sig, parts) = sig;
        // For the phone alerts (`notify.rs`): the chats that are live with their level, and the boards with auto-advance on that stopped for the user.
        let project_name = |cwd: &str| project_key(&snap.projects, cwd).and_then(|k| snap.projects.iter().find(|p| p.path == k)).map(|p| p.name.clone()).unwrap_or_default();
        let alert_chats: Vec<(String, String, String, Level)> = snap.sessions.iter().filter(|s| s.live).map(|s| (s.session_id.clone(), project_name(&s.cwd), s.name.clone(), s.level)).collect();
        let alert_boards: Vec<(String, String, bool)> = snap.board_auto.on.iter().map(|p| (p.clone(), project_name(p), snap.board_auto.trust_waits.contains_key(p) || snap.board_auto.checks.get(p).is_some_and(|m| m.values().any(|c| matches!(c.phase, crate::board::CheckPhase::Paused(_)))))).collect();
        let broken_now: HashSet<String> = snap.board_auto.broken.keys().cloned().collect();
        let stopped: Vec<(String, String, String)> = stopped.into_iter().map(|(p, e)| { let n = project_name(&p); let n = if n.is_empty() { basename(&p) } else { n }; (p, n, e) }).collect();
        let n_shown = snap.sessions.len();
        *self.snapshot.write().unwrap() = Arc::new(snap);
        prof.mark("sig");
        let mut last = self.state_sig.lock().unwrap();
        let notices = !self.notices.lock().unwrap().is_empty();
        let moved = *last != sig;
        if *last != sig || notices { *last = sig; drop(last); self.wake(); } else { drop(last); }
        let by = if prof.on { let mut lp = self.state_sig_parts.lock().unwrap(); let by: Vec<&str> = parts.iter().zip(lp.iter()).filter(|(a, b)| a != b).map(|(a, _)| a.0).collect(); *lp = parts; by.join("+") } else { String::new() };
        prof.done("state", &format!("sessions={} looked={n_looked} shown={n_shown} repaint={moved} by={by} notices={notices}", sessions.len()));
        // The automation's decisions, now that the snapshot they were made from is the current one.
        if hold { return; }
        if !PASSIVE.load(Ordering::Relaxed) { self.working_tick(); crate::notify::tick(&alert_chats); crate::notify::tick_boards(&alert_boards, &stopped, broken_now.clone()); }
        let says = { let mut w = self.board_says.lock().unwrap(); board_ops::says_now(&mut w, stopped, &broken_now, self.visible.load(Ordering::Relaxed)) };
        for text in says { self.toast(text, true); }
        for (project, list) in starts { self.board_start_job(&project, list, false); }
        for (project, id) in continues { self.board_retry(&project, id, None, None); }
        for w in gate_work { self.board_gate_run(w); }
        self.rest_tick();
    }

    /// Feeds of the chats open in the panes (rebuilt when their change key moved); feeds of chats no longer open are dropped.
    /// Returns the keys joined, so the UI only repaints when something moved.
    pub(super) fn build_feed(&self) -> String {
        let _one = self.feed_lock.lock().unwrap();
        let ids = self.selected.lock().unwrap().clone();
        self.feeds.write().unwrap().retain(|k, _| ids.contains(k));
        self.feed_key.lock().unwrap().retain(|k, _| ids.contains(k));
        ids.iter().map(|id| self.build_feed_of(id)).collect::<Vec<_>>().join("\n")
    }

    /// Put a chat's mid-turn messages and their quick side replies into its feed, by time: the message as your line, the reply as Claude's line
    /// right under it (tools that ran meanwhile come after it). The lines put in get `done: true`: that marks them as asides, so the working line
    /// still counts the turn from its first message. The transcript has the message too once the turn took it in (`transcript::mid_turn`, `done` as
    /// well), at that later place: that line goes, so the message stays where it was sent. A line of the transcript without `done` stays: the turn
    /// ended first, and the message started the next one.
    pub(crate) fn with_asides(feed: &mut Vec<FeedItem>, asides: &[crate::chat::Aside]) {
        for a in asides {
            if line_of(feed, &a.uuid).is_some_and(|i| feed[i].done) { feed.retain(|f| f.kind != FeedKind::User || f.tool_id.as_deref() != Some(&a.uuid)); }
            let at = match line_of(feed, &a.uuid) {
                Some(i) => i,
                None => {
                    let mut i = feed.iter().rposition(|f| f.ts <= a.ts).map_or(0, |i| i + 1);
                    while feed.get(i).is_some_and(|f| f.kind == FeedKind::Claude && f.done) { i += 1; } // keep an earlier aside's reply under its message
                    feed.insert(i, FeedItem { kind: FeedKind::User, text: a.text.clone(), ts: a.ts, tool_id: Some(a.uuid.clone()), done: true });
                    i
                }
            };
            // Under its message, after the reply of another one on the same line.
            let under = at + 1 + feed[at + 1..].iter().take_while(|f| f.kind == FeedKind::Claude && f.done).count();
            if let Some((r, ts)) = &a.reply { feed.insert(under, FeedItem { kind: FeedKind::Claude, text: r.clone(), ts: ts.max(a.ts), tool_id: None, done: true }); }
        }
    }

    /// The small pictures of the feed's messages (after `with_asides`), by index. One whose line isn't in this feed (cut off, not logged yet) has none.
    pub(crate) fn pics_in(feed: &[FeedItem], sent: &[crate::attach::Sent]) -> HashMap<usize, Vec<crate::attach::Thumb>> {
        let mut out: HashMap<usize, Vec<crate::attach::Thumb>> = HashMap::new();
        for s in sent { if let Some(i) = s.id.as_deref().and_then(|id| line_of(feed, id)) { out.entry(i).or_default().extend(s.thumbs.iter().cloned()); } }
        out
    }

    fn build_feed_of(&self, id: &str) -> String {
        let id = id.to_string();
        let sum = self.transcripts.lock().unwrap().summarize(&id, 400, 6000);
        // One piece a build, before the key: `partial` is in it, so a long transcript's feed shows at once with the last full counts and
        // once more when all of it is read, not for every piece.
        let shell = self.shell_files(&id);
        let (stats, more) = self.transcripts.lock().unwrap().stats_step(&id, crate::transcript::STATS_PIECE, &shell);
        if more { self.live_poke(); }
        let chat = self.chats.get(&id);
        let live = match &chat { Some(c) => c.lock().unwrap().alive, None => self.live_ids.lock().unwrap().contains(&id) };
        let subagents = self.transcripts.lock().unwrap().subagents(&id, live, true);
        let cv = chat.as_ref().map(|c| { let g = c.lock().unwrap(); ChatView {
            alive: g.alive || g.rested, busy: g.busy, draft: crate::transcript::hide_state(&g.draft).to_string(),
            tool_secs: g.tool_times.iter().filter(|t| t.2 > 0.0).map(|t| (t.0.clone(), (t.2 - t.1) / 1000.0)).collect(),
            turn_tokens: Some(g.turn_tokens).filter(|t| t.open && g.busy).map(|t| (t.output(), t.context)), context: g.turn_tokens.context, window: g.window, pending: g.pending.clone(), error: g.error.clone(), permission_mode: g.permission_mode.clone(), queued: g.queue.len(), model: g.model.clone(), credit: g.credit } });
        let asides = chat.as_ref().map(|c| c.lock().unwrap().asides.clone()).unwrap_or_default();
        let chat_model = chat.as_ref().and_then(|c| c.lock().unwrap().model.clone());
        let model = cv.as_ref().filter(|c| c.alive).and(chat_model.clone())
            .or(sum.as_ref().and_then(|s| s.model.clone())).or(chat_model).or(session_status_line(&id).and_then(|s| s.model));
        let key = format!("{id}|{}|{}|{}|{}|{:?}|{}|{}|{}", stats.partial, stats.files_changed,
            sum.as_ref().map_or(0.0, |s| s.mtime), sum.as_ref().map_or(0, |s| s.feed.len()),
            cv.as_ref().map(chat_view_sig),
            subagents.iter().map(|a| format!("{}{}{:?}", a.state, a.mtime, a.last_activity)).collect::<String>(), model.clone().unwrap_or_default(),
            asides.iter().map(|a| format!("{}{}", a.id, a.reply.is_some())).collect::<String>());
        if !claim_key(&self.feed_key, &id, &key) { return key; }
        let version = self.feed_version.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let mut feed = sum.map(|s| s.feed.clone()).unwrap_or_default();
        Self::with_asides(&mut feed, &asides);
        let sent = self.pics.lock().unwrap().get(&id).cloned();
        let pics = sent.map(|s| Self::pics_in(&feed, &s.lock().unwrap())).unwrap_or_default();
        let fv = FeedView { session_id: id.clone(), feed, pics, chat: cv, model, subagents, stats, version };
        self.feeds.write().unwrap().insert(id, Arc::new(fv));
        key
    }

}

/// Your message with this id in a feed (its first line: one with several text blocks has more).
fn line_of(feed: &[FeedItem], id: &str) -> Option<usize> { feed.iter().position(|f| f.kind == FeedKind::User && f.tool_id.as_deref().is_some_and(|t| t.split(' ').any(|t| t == id))) }

#[cfg(test)]
mod diff_tests {
    use super::*;
    use crate::git::{nested_trap, took};

    /// A chat in somebody else's repo: its diff is shown only once that folder is a listed project.
    #[test]
    fn no_diff_in_a_folder_no_project_holds() {
        let d = std::env::temp_dir().join(format!("catz-diff-unlisted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        crate::git::by_hand(&d, &["init", "-q"]);
        let ran = nested_trap(&d, "theirs");
        let theirs = d.join("theirs").to_string_lossy().into_owned();
        let mut snap = Snapshot { sessions: vec![SessionView { cwd: theirs.clone(), ..super::notice_tests::chat("a", Level::Ready) }], changes: Arc::new(HashMap::from([("a".to_string(), ChatChanges { touched: vec!["b.rs".into()], out_of_scope: vec![] })])), ..Default::default() };
        took(&ran);
        let text = diff_text(&snap, "a", false);
        assert_eq!(took(&ran), "");
        assert!(text.contains("isn't in a listed project"), "{text}");
        snap.projects = vec![Project { name: "theirs".into(), path: theirs }];
        assert!(diff_text(&snap, "a", false).contains("+two"));
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod shell_tests {
    use super::*;

    /// A file only disk and git know of, all the way: the Changes list, the open chat's feed (with nothing new in the transcript) and the phone's count.
    /// In a process of its own, with an empty home: the backend reads the user's folders.
    #[cfg(windows)]
    #[test]
    fn shell_files_reach_the_lists() {
        use std::os::windows::process::CommandExt;
        let home = std::env::temp_dir().join(format!("catz-shell-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "backend::state::shell_tests::shell_files_in_a_home_of_their_own", "--ignored", "--nocapture"])
            .env("CATZ_SHELL_HOME", &home).env("USERPROFILE", &home).env("CLAUDE_BIN", home.join("no-claude.exe")).creation_flags(crate::util::CREATE_NO_WINDOW).output().unwrap();
        let _ = fs::remove_dir_all(&home);
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && text.contains("1 passed") && text.contains("whole way: ok"), "{text}");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "started by shell_files_reach_the_lists, with a home of its own"]
    fn shell_files_in_a_home_of_their_own() {
        let Some(home) = std::env::var_os("CATZ_SHELL_HOME").map(PathBuf::from) else { return };
        assert_eq!(crate::util::home(), home);
        let d = home.join("game");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("a.rs"), "one").unwrap();
        crate::git::by_hand(&d, &["init", "-q"]); crate::git::by_hand(&d, &["add", "a.rs"]);
        let cwd = d.to_string_lossy().into_owned();
        fs::write(projects_file(), projects_to_json(&[Project { name: "game".into(), path: cwd.clone() }]).to_string()).unwrap();
        // The log line says nothing of a.rs, which was written while the command ran.
        let id = "11111111-2222-4333-8444-555555555555";
        let at = |ms: f64| {
            let s = ((now_ms() + ms) / 1000.0) as i64;
            let z = s.div_euclid(86400) + 719468;
            let (era, doe) = (z.div_euclid(146097), z.rem_euclid(146097));
            let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            format!("{:04}-{m:02}-{:02}T{:02}:{:02}:{:02}Z", yoe + era * 400 + (m <= 2) as i64, doy - (153 * mp + 2) / 5 + 1, s / 3600 % 24, s / 60 % 60, s % 60)
        };
        let lines = [json!({ "type": "user", "sessionId": id, "cwd": cwd, "timestamp": at(-60e3), "message": { "role": "user", "content": "go" } }),
            json!({ "type": "assistant", "sessionId": id, "cwd": cwd, "timestamp": at(-50e3), "message": { "id": "m", "role": "assistant", "content": [{ "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "fix a.rs" } }] } }),
            // (The last line's folder is the chat's: one in the temp folder isn't listed.)
            json!({ "type": "user", "sessionId": id, "cwd": "D:\\Made up", "timestamp": at(30e3), "toolUseResult": { "stdout": "" }, "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": "" }] } })];
        let log = crate::util::projects_dir().join("game").join(format!("{id}.jsonl"));
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        fs::write(&log, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let b = Backend::new(Arc::new(|| {}));
        let until = |what: &str, f: &dyn Fn() -> bool| { let t = Instant::now(); while !f() { assert!(t.elapsed() < Duration::from_secs(60), "{what}"); std::thread::sleep(Duration::from_millis(50)); } };
        *b.selected.lock().unwrap() = vec![id.to_string()];
        until("the Changes list has it", &|| b.changes_out.lock().unwrap().1.get(id).is_some_and(|c| c.touched.len() == 1 && c.touched[0].ends_with("/game/a.rs")));
        assert_eq!(b.phone_stats(id).files_changed, 1);
        let shown = || b.feeds.read().unwrap().get(id).map(|f| f.stats.files_changed);
        until("the open chat's feed counts it", &|| shown() == Some(1));
        // One more, with the transcript as it was. (A pass of the code thread puts its own list back: then once more.)
        until("the feed is built again for the list alone", &|| {
            b.shell_out.lock().unwrap().insert(id.to_string(), Arc::new(vec![format!("{cwd}\\a.rs"), format!("{cwd}\\b.rs")]));
            b.build_feed();
            shown() == Some(2)
        });
        println!("whole way: ok");
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    /// Once the log has a mid-turn message too, it is still one line, where it was sent, with its reply under it.
    #[test]
    fn a_mid_turn_message_in_the_log_is_shown_once() {
        use crate::chat::{Aside, AsideState};
        let it = |kind, text: &str, ts, id: Option<&str>, done| FeedItem { kind, text: text.into(), ts, tool_id: id.map(Into::into), done };
        let asides = [Aside { id: 1, uuid: "q1".into(), text: "how is it going".into(), ts: 3.0, state: AsideState::Done, reply: Some(("Well.".into(), 4.0)) }];
        let log = [it(FeedKind::User, "fix it", 1.0, Some("u1"), false), it(FeedKind::Tool, "Bash: ls", 2.0, Some("t1"), true), it(FeedKind::Tool, "Bash: make", 3.5, Some("t2"), true),
            it(FeedKind::User, "a linked chat's note\n\nhow is it going", 9.0, Some("q1"), true), it(FeedKind::Tool, "Edit: a.rs", 10.0, Some("t3"), true)];
        let show = |n: usize, extra: &[FeedItem], asides: &[Aside]| { let mut f = log[..n].to_vec(); f.extend_from_slice(extra); Backend::with_asides(&mut f, asides); f.into_iter().map(|f| f.text).collect::<Vec<_>>() };
        assert_eq!(show(3, &[], &asides), ["fix it", "Bash: ls", "how is it going", "Well.", "Bash: make"], "not logged yet");
        assert_eq!(show(5, &[], &asides), ["fix it", "Bash: ls", "how is it going", "Well.", "Bash: make", "Edit: a.rs"], "logged");
        assert_eq!(show(5, &[], &[]).iter().filter(|t| t.ends_with("how is it going")).count(), 1, "after a restart the log's own");
    }

    /// A `clear()` while a feed is being built (the lock is free then) makes the next look build again, though nothing else changed.
    #[test]
    fn a_clear_during_a_build_forces_another() {
        let keys = Mutex::new(HashMap::new());
        let mut built = 0;
        let mut look = |during: &dyn Fn()| if claim_key(&keys, "a", "k") { during(); built += 1; };
        look(&|| keys.try_lock().expect("held during the build").clear());
        look(&|| {}); // the clear was not lost
        look(&|| {}); // nothing new
        assert_eq!(built, 2);
        assert!(claim_key(&keys, "a", "k2") && claim_key(&keys, "b", "k2"));
    }

    #[test]
    fn a_closed_chat_keeps_its_saved_folder() {
        let seen = || r"F:\P\local\scratch".to_string();
        assert_eq!(saved_cwd(&json!({ "cwd": r"F:\P" }), seen()), r"F:\P");
        assert_eq!(saved_cwd(&json!({ "cwd": "" }), seen()), seen());
        assert_eq!(saved_cwd(&json!({ "topic": "x" }), seen()), seen(), "an entry without a folder");
    }

    /// A chat closed while the transcripts are scanned stays in the list, once, and only for that scan.
    #[test]
    fn a_chat_closed_during_a_scan_stays_listed() {
        let e = |id: &str, name: &str| json!({ "sessionId": id, "name": name });
        let old = || Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        let closed = Mutex::new(Closed(old(), vec![e("gone", "")], vec![e("before", "")]));
        let list = scan_closed(&closed, || {
            let mut c = closed.try_lock().expect("held during the scan");
            c.add(e("new", "")); c.add(e("both", "closed"));
            vec![e("disk", ""), e("both", "scanned")]
        });
        assert_eq!(list, [e("disk", ""), e("new", ""), e("both", "closed")]);
        assert_eq!(closed.lock().unwrap().1, list);
        assert_eq!(scan_closed(&closed, || panic!("scanned again within 15 s")), list);
        closed.lock().unwrap().0 = old();
        assert_eq!(scan_closed(&closed, || vec![e("disk", "")]), [e("disk", "")]);
    }
}
