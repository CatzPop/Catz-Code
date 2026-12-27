use super::*;

// ---------- persisted small files ----------
pub(super) fn projects_file() -> PathBuf { data_dir().join("projects.json") }
pub(super) fn chat_meta_file() -> PathBuf { data_dir().join("chat-meta.json") }
pub(super) fn board_auto_file() -> PathBuf { data_dir().join("board-auto.json") }
pub(super) fn board_checks_file() -> PathBuf { data_dir().join("board-checks.json") }
pub(super) fn links_file() -> PathBuf { data_dir().join("links.json") }
pub(super) fn topics_file() -> PathBuf { data_dir().join("topics.json") }
pub(super) fn plans_file() -> PathBuf { data_dir().join("plans.json") }
pub(super) fn kept_file() -> PathBuf { data_dir().join("kept-chats.json") }

/// Chats stay listed until the user deletes them: every chat once shown is `kept` (it skips the 2-day / 30-day "too old" cuts);
/// a deleted one is hidden until it gets new activity after the delete (`deleted` = id -> delete time, ms). Transcripts are never touched.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct KeptChats { #[serde(default)] pub kept: HashSet<String>, #[serde(default)] pub deleted: HashMap<String, f64> }
impl KeptChats {
    pub(super) fn from_json(v: &Value) -> Self {
        KeptChats {
            kept: v["kept"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect(),
            deleted: v["deleted"].as_object().into_iter().flatten().filter_map(|(id, at)| Some((id.clone(), at.as_f64()?))).collect(),
        }
    }
    /// The file, read late, goes under what this run gathered. A chat deleted before the start was listed (and so kept) again meanwhile:
    /// its delete counts; if it really came back, `hides` drops the mark at the next pass.
    pub(super) fn merge_under(&mut self, saved: KeptChats) {
        for (id, at) in saved.deleted { self.kept.remove(&id); self.deleted.entry(id).or_insert(at); }
        for id in saved.kept { if !self.deleted.contains_key(&id) { self.kept.insert(id); } }
    }
    /// Hide a deleted chat? It comes back (and the mark is dropped) once it works / needs you again or has activity after the delete.
    pub fn hides(&mut self, id: &str, active: bool, last_ts: f64) -> bool {
        let Some(&at) = self.deleted.get(id) else { return false };
        if active || last_ts > at + 2000.0 { self.deleted.remove(id); return false; }
        true
    }
}

/// The toggles in `board-auto.json`.
pub(super) fn board_auto_from(v: &Value) -> HashMap<String, (Option<String>, Option<String>)> {
    v["boards"].as_object().into_iter().flatten().map(|(k, x)| (k.clone(), (vstr(x, "mode").map(String::from), vstr(x, "model").map(String::from)))).collect()
}
// ---------- board-auto.json "queue": starts held for the limit, the continue times of limit-stopped chats and the last look, so a restart keeps them ----------
pub(super) fn queue_to_json(held: &[crate::board::Held], resume: &[(u32, crate::board::Resume)]) -> Value {
    json!({
        "held": held.iter().map(|h| json!({ "id": h.id, "auto": h.auto, "mode": h.mode, "model": h.model, "at": h.at })).collect::<Vec<_>>(),
        "resume": resume.iter().map(|(id, r)| json!({ "id": id, "session": r.session, "seen": r.seen, "at": r.at })).collect::<Vec<_>>(),
    })
}

pub(super) fn queue_from_json(v: &Value) -> (Vec<crate::board::Held>, Vec<(u32, crate::board::Resume)>) {
    let held = v["held"].as_array().into_iter().flatten().filter_map(|h| Some(crate::board::Held {
        id: h["id"].as_u64()? as u32, auto: h["auto"].as_bool().unwrap_or(false), mode: vstr(h, "mode").map(String::from), model: vstr(h, "model").map(String::from), at: h["at"].as_f64(),
    })).collect();
    let resume = v["resume"].as_array().into_iter().flatten().filter_map(|r| {
        let at = r["at"].as_f64()?;
        Some((r["id"].as_u64()? as u32, crate::board::Resume { session: vstr(r, "session")?.to_string(), seen: r["seen"].as_f64().unwrap_or(at), at: Some(at), sent: false }))
    }).collect();
    (held, resume)
}

/// The board's last look (`SavedLook`), saved as "look" in its `queue` entry: `prev` as step -> state name.
pub(super) fn look_to_json(l: &crate::board::SavedLook) -> Value {
    json!({ "prev": l.prev.iter().map(|(id, t)| (id.to_string(), json!(t.key()))).collect::<serde_json::Map<String, Value>>(), "worked": l.worked, "follow": l.follow })
}

pub(super) fn look_from_json(v: &Value) -> crate::board::SavedLook {
    let ids = |k: &str| v[k].as_array().into_iter().flatten().filter_map(|x| x.as_u64().map(|x| x as u32)).collect::<Vec<u32>>();
    let mut prev: Vec<(u32, crate::board::TaskState)> = v["prev"].as_object().into_iter().flatten().filter_map(|(id, t)| Some((id.parse().ok()?, crate::board::TaskState::from_key(t.as_str()?)?))).collect();
    prev.sort_by_key(|x| x.0);
    crate::board::SavedLook { prev, worked: ids("worked"), follow: ids("follow") }
}

// ---------- board-checks.json: each step's check state, so a restart keeps the attempts and the last output ----------
pub(super) fn check_to_json(c: &crate::board::StepCheck) -> Value {
    use crate::board::CheckPhase as P;
    use crate::gate::Outcome as O;
    let (phase, reason) = match &c.phase { P::Running => ("running", ""), P::Queued => ("queued", ""), P::Reviewing => ("reviewing", ""), P::Fixing => ("fixing", ""), P::Retrying => ("retrying", ""), P::Waiting => ("waiting", ""), P::Passed => ("passed", ""), P::Paused(r) => ("paused", r.as_str()) };
    let mut v = json!({ "phase": phase, "reason": reason, "effort": c.attempt.effort, "model": c.attempt.model, "fixes": c.attempt.fixes, "reruns": c.attempt.reruns, "asks": c.attempt.asks, "resumes": c.attempt.resumes, "restarts": c.attempt.restarts, "retries": c.retries, "command": c.command, "at": c.at });
    if let Some(r) = &c.result {
        let (o, code, msg) = match &r.outcome { O::Exited(n) => ("exited", *n, String::new()), O::TimedOut => ("timeout", 0, String::new()), O::NotStarted(m) => ("notstarted", 0, m.clone()) };
        // A passed check's output is of no use any more.
        v["result"] = json!({ "outcome": o, "code": code, "message": msg, "tail": if c.phase == crate::board::CheckPhase::Passed { "" } else { r.tail.as_str() }, "files": r.files });
    }
    v
}

pub(super) fn check_from_json(v: &Value) -> Option<crate::board::StepCheck> {
    use crate::board::CheckPhase as P;
    use crate::gate::Outcome as O;
    let phase = match vstr(v, "phase")? {
        "fixing" => P::Fixing, "retrying" => P::Retrying, "passed" => P::Passed,
        "paused" => P::Paused(vstr(v, "reason").unwrap_or("").to_string()),
        // The check, the review or the wait for the other chats was cut short by the restart.
        _ => P::Paused(crate::board::RESTARTED.into()),
    };
    let result = v.get("result").filter(|r| r.is_object()).map(|r| crate::gate::CheckResult {
        outcome: match vstr(r, "outcome") { Some("timeout") => O::TimedOut, Some("notstarted") => O::NotStarted(vstr(r, "message").unwrap_or("").to_string()), _ => O::Exited(r["code"].as_i64().unwrap_or(-1) as i32) },
        tail: vstr(r, "tail").unwrap_or("").to_string(),
        files: r["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect(),
    });
    let s = |k: &str| vstr(v, k).filter(|x| !x.is_empty());
    Some(crate::board::StepCheck {
        phase, retries: v["retries"].as_u64().unwrap_or(0) as u32, command: vstr(v, "command").unwrap_or("").to_string(), result, at: v["at"].as_f64().unwrap_or(0.0),
        attempt: crate::gate::Attempt { restarts: v["restarts"].as_u64().unwrap_or(0) as u32, effort: s("effort").map(Into::into), model: s("model").map(Into::into), fixes: v["fixes"].as_u64().unwrap_or(0) as u32, reruns: v["reruns"].as_u64().unwrap_or(0) as u32, asks: v["asks"].as_u64().unwrap_or(0) as u32, resumes: v["resumes"].as_u64().unwrap_or(0) as u32 },
    })
}

/// An action of the gate that waits for BOARD.md, saved as "owed" in its step's gate. None = one that a restart drops (`AutoMem::saved_owed`).
fn owed_to_json(a: &crate::gate::Action, merged: bool) -> Option<Value> {
    use crate::gate::Action as A;
    let mut v = match a {
        A::Done => json!({ "do": "done" }),
        A::Fix { prompt } => json!({ "do": "fix", "prompt": prompt }),
        A::Ask { prompt } => json!({ "do": "ask", "prompt": prompt }),
        A::Retry { effort, model } => json!({ "do": "retry", "effort": effort, "model": model }),
        A::Resume => json!({ "do": "resume" }),
        A::Pause { reason } => json!({ "do": "pause", "reason": reason }),
        A::WaitForSiblings | A::Recheck => return None,
    };
    v["merged"] = json!(merged);
    Some(v)
}

fn owed_from_json(v: &Value) -> Option<(crate::gate::Action, bool)> {
    use crate::gate::Action as A;
    let s = |k: &str| vstr(v, k).map(String::from);
    let a = match vstr(v, "do")? {
        "done" => A::Done, "fix" => A::Fix { prompt: s("prompt")? }, "ask" => A::Ask { prompt: s("prompt")? },
        "retry" => A::Retry { effort: s("effort")?, model: s("model") }, "resume" => A::Resume, "pause" => A::Pause { reason: s("reason")? },
        _ => return None,
    };
    Some((a, v["merged"].as_bool().unwrap_or(false)))
}

/// `board-checks.json`: every step's gate with what it still owes ("owed", "reopen", "merge"), how long the shared runs took ("times"), and the
/// started steps whose [~] isn't in BOARD.md yet ("starts").
pub(super) fn board_checks_json(mem: &HashMap<String, crate::board::AutoMem>) -> Value {
    let (mut projects, mut times, mut starts) = (serde_json::Map::new(), serde_json::Map::new(), serde_json::Map::new());
    for (path, m) in mem {
        let owed = m.saved_owed();
        if !m.gates.is_empty() {
            let mut steps: serde_json::Map<String, Value> = m.gates.iter().map(|(id, c)| (id.to_string(), check_to_json(c))).collect();
            for (id, o) in &owed.gates {
                let Some(g) = steps.get_mut(&id.to_string()) else { continue };
                if let Some(a) = o.action.as_ref().and_then(|(a, merged)| owed_to_json(a, *merged)) { g["owed"] = a; }
                if o.reopen { g["reopen"] = json!(true); }
                if let Some(c) = &o.merge { g["merge"] = json!(c); }
            }
            projects.insert(path.clone(), Value::Object(steps));
        }
        if !m.pass_secs.is_empty() { times.insert(path.clone(), json!(m.pass_secs)); }
        if !owed.starts.is_empty() { starts.insert(path.clone(), json!(owed.starts)); }
    }
    json!({ "projects": projects, "times": times, "starts": starts })
}

/// The saved checks (`v` = `board-checks.json`) and queues (`auto` = `board-auto.json`), one `AutoMem` per project that has any (the rest
/// of an `AutoMem` is memory only).
pub(super) fn board_mem_from(v: &Value, auto: &Value) -> HashMap<String, crate::board::AutoMem> {
    let mut mem: HashMap<String, crate::board::AutoMem> = v["projects"].as_object().into_iter().flatten().filter_map(|(path, steps)| {
        let gates: HashMap<u32, crate::board::StepCheck> = steps.as_object()?.iter().filter_map(|(id, c)| Some((id.parse().ok()?, check_from_json(c)?))).collect();
        // What a gate still owes (missing = nothing, as in a file from before this was saved).
        let owed = steps.as_object()?.iter().filter_map(|(id, c)| Some((id.parse().ok()?, crate::board::Owed { action: owed_from_json(&c["owed"]), reopen: c["reopen"].as_bool().unwrap_or(false), merge: vstr(c, "merge").map(String::from) }))).collect();
        (!gates.is_empty()).then(|| { let mut m = crate::board::AutoMem::with_gates(gates); m.restore_owed(crate::board::SavedOwed { gates: owed, starts: vec![] }); (path.clone(), m) })
    }).collect();
    // Started steps whose [~] still has to be written.
    for (path, t) in v["starts"].as_object().into_iter().flatten() {
        let starts: Vec<u32> = t.as_array().into_iter().flatten().filter_map(|x| x.as_u64().map(|x| x as u32)).collect();
        if !starts.is_empty() { mem.entry(path.clone()).or_default().restore_owed(crate::board::SavedOwed { gates: vec![], starts }); }
    }
    // How long each project's shared check runs took (`Checks: shared`).
    for (path, t) in v["times"].as_object().into_iter().flatten() {
        let secs: Vec<u32> = t.as_array().into_iter().flatten().filter_map(|x| x.as_u64().map(|x| x as u32)).collect();
        if !secs.is_empty() { mem.entry(path.clone()).or_default().pass_secs = secs; }
    }
    // The queue (starts held for the limit, continue times) lives in board-auto.json next to the toggles.
    for (path, q) in auto["queue"].as_object().into_iter().flatten() {
        let (held, resume) = queue_from_json(q);
        if !held.is_empty() || !resume.is_empty() { mem.entry(path.clone()).or_default().restore_queue(held, resume); }
        let look = look_from_json(&q["look"]);
        if look != crate::board::SavedLook::default() { mem.entry(path.clone()).or_default().restore_look(look); }
    }
    mem
}
/// What a late read of `board-checks.json` / `board-auto.json` gave goes under what this run has: nothing already there is replaced.
pub(super) fn merge_board_mem(mem: &mut HashMap<String, crate::board::AutoMem>, saved: HashMap<String, crate::board::AutoMem>) {
    for (path, s) in saved {
        let Some(m) = mem.get_mut(&path) else { mem.insert(path, s); continue };
        let ((held, resume), look) = (s.saved_queue(), s.saved_look());
        m.restore_queue(held, resume);
        if m.saved_look() == crate::board::SavedLook::default() { m.restore_look(look); }
        if m.pass_secs.is_empty() { m.pass_secs = s.pass_secs.clone(); }
        m.merge_gates(s);
    }
}
/// A board file couldn't be read yet: the automation waits (without its gates and queue it would check and start steps again).
pub(super) fn boards_unread() -> bool { is_unread(&board_auto_file()) || is_unread(&board_checks_file()) }

pub(super) fn titles_file() -> PathBuf { data_dir().join("titles.json") }

/// One-time import of titles left behind by the retired web dashboard (newer entry wins), then drop the file.
/// Titles that can't be read now: nothing is written, the import waits for the next start.
pub(super) fn import_web_titles(src: &std::path::Path, titles: &std::path::Path) {
    let Some(web) = read_json(src).filter(|v| v.is_object()) else { return };
    let Ok(mine) = load_saved(titles, LOAD_TRIES, false) else { return };
    let mut mine = mine.unwrap_or(json!({}));
    if let (Some(m), Some(w)) = (mine.as_object_mut(), web.as_object()) {
        for (k, v) in w {
            if v["at"].as_f64().unwrap_or(0.0) > m.get(k).map_or(0.0, |e| e["at"].as_f64().unwrap_or(0.0)) { m.insert(k.clone(), v.clone()); }
        }
    }
    if write_atomic(titles, serde_json::to_string_pretty(&mine).unwrap_or_default().as_bytes()).is_ok() { let _ = fs::remove_file(src); }
}

// ---------- a saved JSON object that is read again and again (chat-meta.json, projects.json) ----------
/// The file and the last good read of it. A read that fails (locked, damaged) gives the last good value; an update that can't be saved
/// is kept, shows in what readers get, and goes in with the next `flush` that works.
pub(super) struct SavedObject { file: PathBuf, state: Mutex<SavedState>, /** held over a whole read-change-write */ write: Mutex<()>, retrying: AtomicBool }
#[derive(Default)]
struct SavedState {
    /// Size and mtime of the file `base` came from (None = read it again).
    stamp: Option<(u64, std::time::SystemTime)>,
    /// What the file held when it was last read or written. None = never read yet.
    base: Option<Arc<Value>>,
    /// There is no file (or a damaged one was moved aside).
    missing: bool,
    /// Updates not in the file yet, oldest first: (keys, fields to set in each).
    pending: Vec<(Vec<String>, Value)>,
    /// `base` with `pending` on top, while there are any.
    view: Option<Arc<Value>>,
    /// The last read failed: don't spend the retries again at each look.
    failed: bool,
}
impl SavedState {
    /// There is no file, but this run knows what was in it.
    fn lost(&self) -> bool { self.missing && self.base.as_ref().is_some_and(|b| b.as_object().is_some_and(|m| !m.is_empty())) }
    fn view(&mut self) -> Arc<Value> {
        let base = self.base.clone().unwrap_or_else(|| Arc::new(json!({})));
        if self.pending.is_empty() { return base; }
        self.view.get_or_insert_with(|| Arc::new(with_updates(&base, &self.pending))).clone()
    }
}
fn with_updates(base: &Value, updates: &[(Vec<String>, Value)]) -> Value {
    let mut all = if base.is_object() { base.clone() } else { json!({}) };
    for (ids, update) in updates {
        for id in ids {
            let entry = all.as_object_mut().unwrap().entry(id.clone()).or_insert(json!({}));
            if let (Some(e), Some(u)) = (entry.as_object_mut(), update.as_object()) { for (k, v) in u { e.insert(k.clone(), v.clone()); } }
        }
    }
    all
}
impl SavedObject {
    pub(super) fn new(file: PathBuf) -> Self { SavedObject { file, state: Mutex::default(), write: Mutex::new(()), retrying: AtomicBool::new(false) } }
    fn state(&self) -> std::sync::MutexGuard<'_, SavedState> { self.state.lock().unwrap_or_else(|e| e.into_inner()) }
    /// Read the file again if it changed.
    fn refresh(&self, s: &mut SavedState) -> Result<(), String> {
        // The stamp is taken before reading, so a write meanwhile shows as a newer stamp next time.
        let stamp = fs::metadata(&self.file).ok().and_then(|m| m.modified().ok().map(|t| (m.len(), t)));
        if s.base.is_some() && stamp.is_some() && s.stamp == stamp { return Ok(()); }
        let r = load_saved(&self.file, if s.base.is_some() || s.failed { 1 } else { LOAD_TRIES }, PASSIVE.load(Ordering::Relaxed));
        s.failed = r.is_err();
        match r? {
            Some(v) => { s.base = Some(Arc::new(v)); s.view = None; s.stamp = stamp; s.missing = false; }
            // Gone or damaged under a running dashboard: what was read before stays, and `put_back` / the next write saves it again.
            None => { s.base.get_or_insert_with(|| Arc::new(json!({}))); s.stamp = None; s.missing = true; }
        }
        Ok(())
    }
    /// The newest value there is; `{}` only when the file was never read.
    pub(super) fn get(&self) -> Arc<Value> { let mut s = self.state(); let _ = self.refresh(&mut s); s.view() }
    /// The value to change and `replace`: an error when the file can't be read now.
    pub(super) fn read(&self) -> Result<Arc<Value>, String> { let mut s = self.state(); self.refresh(&mut s)?; Ok(s.view()) }
    /// Was it read at least once (or is there no file)? false = `get` gives `{}` for a file that holds more.
    pub(super) fn known(&self) -> bool { let mut s = self.state(); let _ = self.refresh(&mut s); s.base.is_some() }
    pub(super) fn missing(&self) -> bool { let s = self.state(); s.base.is_some() && s.missing }
    /// Write a whole new value.
    pub(super) fn replace(&self, v: Value) -> Result<(), String> {
        let _w = self.write.lock().unwrap_or_else(|e| e.into_inner());
        self.save(v, 0)
    }
    /// Only for this run, not in the file.
    pub(super) fn remember(&self, v: Value) { let mut s = self.state(); s.base = Some(Arc::new(v)); s.view = None; }
    /// Write `v`, which has the `n` oldest updates in it. The caller holds `write`; readers are not held up by the file.
    fn save(&self, v: Value, n: usize) -> Result<(), String> {
        let text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
        write_atomic(&self.file, text.as_bytes()).map_err(|e| format!("{} can't be written: {e}", self.file.display()))?;
        let mut s = self.state();
        s.base = Some(Arc::new(v)); s.stamp = None; s.missing = false; s.view = None;
        s.pending.drain(..n);
        Ok(())
    }
    /// Set the fields of `update` in every entry of `ids`. On an error the update is kept for the next `flush`.
    pub(super) fn set(&self, ids: &[String], update: Value) -> Result<(), String> {
        { let mut s = self.state(); s.pending.push((ids.to_vec(), update)); s.view = None; }
        self.flush()
    }
    /// Bring the kept updates into the file; ones that change nothing write nothing.
    pub(super) fn flush(&self) -> Result<(), String> {
        let _w = self.write.lock().unwrap_or_else(|e| e.into_inner());
        let (base, pending, missing) = {
            let mut s = self.state();
            if s.pending.is_empty() && !s.lost() { return Ok(()); } // another thread's flush took ours along
            self.refresh(&mut s)?;
            (s.base.clone().unwrap_or_default(), s.pending.clone(), s.missing)
        };
        let all = with_updates(&base, &pending);
        if all == *base && !missing { let mut s = self.state(); s.pending.drain(..pending.len()); s.view = None; return Ok(()); }
        self.save(all, pending.len())
    }
    /// Save the last good value again when the file is gone (deleted, or damaged and moved aside), so a restart finds it.
    pub(super) fn put_back(&self) {
        if PASSIVE.load(Ordering::Relaxed) || !self.state().lost() { return; }
        if let Err(e) = self.flush() { eprintln!("{e}"); }
    }
    /// After a failed `set`: one thread tries again until the updates are in the file.
    fn retry(&'static self) {
        if self.retrying.swap(true, Ordering::SeqCst) { return; }
        named("saved-retry", move || {
            let mut wait = 1;
            loop {
                std::thread::sleep(Duration::from_secs(wait));
                wait = (wait * 2).min(30);
                // Let go before the try: an update that fails right after it starts its own thread, or finds this one going on.
                self.retrying.store(false, Ordering::SeqCst);
                if self.flush().is_ok() || self.retrying.swap(true, Ordering::SeqCst) { return; }
            }
        });
    }
}

static PROJECTS: std::sync::LazyLock<SavedObject> = std::sync::LazyLock::new(|| SavedObject::new(projects_file()));
pub(super) fn projects_from(v: &Value) -> Vec<Project> {
    v["projects"].as_array().into_iter().flatten().filter_map(|p| Some(Project { name: vstr(p, "name")?.into(), path: vstr(p, "path")?.into() })).collect()
}
pub(super) fn projects_to_json(list: &[Project]) -> Value { json!({ "projects": list.iter().map(|p| json!({ "name": p.name, "path": p.path })).collect::<Vec<_>>() }) }
/// false = `projects.json` is there but was never read, so `load_projects` gives nothing.
pub(super) fn projects_known() -> bool { PROJECTS.known() }
/// The list for an editor that saves it back: an error when the file can't be read now.
pub(super) fn projects_to_edit() -> Result<Vec<Project>, String> { PROJECTS.read()?; Ok(load_projects()) }
/// The saved list; the last good one while the file can't be read.
pub fn load_projects() -> Vec<Project> {
    let mut list = projects_from(&PROJECTS.get());
    PROJECTS.put_back();
    if list.is_empty() && PROJECTS.missing() {
        // Seed from folders Claude Code already knows.
        if let Some(cj) = read_json(&home().join(".claude.json")) {
            let mut seen = HashSet::new();
            for k in cj["projects"].as_object().into_iter().flat_map(|o| o.keys()) {
                let p = k.replace('/', "\\");
                let low = p.to_lowercase();
                if low.contains("appdata") || low.contains("scratch") || low.contains("temp") || p.len() <= 3 || !is_dir(&p) { continue; }
                if seen.insert(norm_path(&p)) { list.push(Project { name: basename(&p), path: p }); }
            }
            list.sort_by(|a, b| a.path.cmp(&b.path));
            if PASSIVE.load(Ordering::Relaxed) || save_projects(&list).is_err() { PROJECTS.remember(projects_to_json(&list)); }
        }
    }
    list
}
pub(super) fn save_projects(list: &[Project]) -> Result<(), String> { crate::trust::settle()?; PROJECTS.replace(projects_to_json(list)) }

pub(super) fn meta_dirs(m: &Value) -> Vec<String> { m["addDirs"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() }
/// The chat runs its commands in a visible terminal (`terminal` MCP server): set when the chat is created, read at every start / reattach.
pub(super) fn meta_terminal(m: &Value) -> bool { m["terminal"].as_bool() == Some(true) }
pub(super) fn same_path(a: &str, b: &str) -> bool { let n = |s: &str| s.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase(); n(a) == n(b) }

pub fn chat_meta(id: &str) -> Value { chat_meta_all().get(id).cloned().unwrap_or(json!({})) }
static CHAT_META: std::sync::LazyLock<SavedObject> = std::sync::LazyLock::new(|| SavedObject::new(chat_meta_file()));
/// The whole chat-meta file (400 KB+), parsed again only when its size or mtime changed (every state pass reads it).
/// While it can't be read: the last good one, with the updates that wait to be saved.
pub(super) fn chat_meta_all() -> Arc<Value> { let v = CHAT_META.get(); CHAT_META.put_back(); v }
/// On quit: one more try for updates that couldn't be saved yet.
pub(super) fn chat_meta_flush() { if let Err(e) = CHAT_META.flush() { eprintln!("{e}"); } }
/// false = the file is there but was never read: an empty entry then says nothing about the chat.
pub(super) fn chat_meta_known() -> bool { CHAT_META.known() }
pub(super) fn chat_meta_set(id: &str, update: Value) { chat_meta_set_many(&[id.to_string()], update) }

/// The same update on several chats, one write.
pub(super) fn chat_meta_set_many(ids: &[String], update: Value) {
    if ids.is_empty() { return; }
    if let Err(e) = CHAT_META.set(ids, update) { eprintln!("{e}"); CHAT_META.retry(); }
}

/// Held by a save of `kept-chats.json` from the copy to the end of the write, and by its late merge.
static KEPT_SAVE: Mutex<()> = Mutex::new(());
/// The same for `links.json`, `topics.json` and `plans.json`.
static LINKS_SAVE: Mutex<()> = Mutex::new(());
static TOPICS_SAVE: Mutex<()> = Mutex::new(());
static PLANS_SAVE: Mutex<()> = Mutex::new(());
/// false = `topics.json` couldn't be read yet: the tree lacks what it holds, so nothing is filed by it. Ask before copying the tree.
pub(super) fn topics_known() -> bool { !is_unread(&topics_file()) }

/// Chat ids that changed this run (old -> new, one entry per step), each with the id it has now.
pub(super) fn renamed_ids(map: &HashMap<String, String>) -> Vec<(String, String)> {
    map.keys().map(|old| {
        let mut id = old;
        for _ in 0..map.len() { match map.get(id) { Some(n) => id = n, None => break } }
        (old.clone(), id.clone())
    }).collect()
}


/// Entries only the file has go into `mine`; one that both have stays as it is in memory.
pub(super) fn merge_under(mine: &mut Value, saved: &Value) {
    if !mine.is_object() { *mine = json!({}); }
    if let (Some(m), Some(s)) = (mine.as_object_mut(), saved.as_object()) { for (k, v) in s { m.entry(k.clone()).or_insert_with(|| v.clone()); } }
}

impl Backend {
    // ---------- chat-to-chat links, console, topics, plan (steps 45-47 wired up) ----------
    // Each save holds its own save lock while it copies the state and writes, so two threads saving at once can't
    // land an older copy last; the data lock itself is only held for the copy, never across the file write.
    pub(super) fn save_links(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let _g = LINKS_SAVE.lock().unwrap();
        let v = self.links.lock().unwrap().to_json();
        if let Ok(s) = serde_json::to_string_pretty(&v) { let _ = write_atomic(&links_file(), s.as_bytes()); }
    }
    pub(super) fn save_plans(&self) {
        let _g = PLANS_SAVE.lock().unwrap();
        let p = self.plans.lock().unwrap().clone(); p.save(&plans_file(), PASSIVE.load(Ordering::Relaxed));
    }
    pub(super) fn save_kept(&self) {
        let _g = KEPT_SAVE.lock().unwrap();
        let s = serde_json::to_string(&*self.kept.lock().unwrap());
        if let Ok(s) = s { if !PASSIVE.load(Ordering::Relaxed) { let _ = write_atomic(&kept_file(), s.as_bytes()); } }
    }
    pub(super) fn save_topics(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let _g = TOPICS_SAVE.lock().unwrap();
        let t = self.topics.lock().unwrap().clone();
        if let Err(e) = t.save(&topics_file()) { self.toast(format!("Couldn't save topics: {e}"), true); }
    }

    /// Save `board-auto.json`: the toggles (`boards`) and the queue (`queue`: held starts and continue times per project) on the job worker.
    /// The state is copied there too, so the last write always has the newest.
    pub(super) fn board_auto_save(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        self.job(move |b| {
        let all = b.board_auto.lock().unwrap().clone();
        let queue: serde_json::Map<String, Value> = b.board_mem.lock().unwrap().iter().filter_map(|(k, m)| {
            let ((held, resume), look) = (m.saved_queue(), m.saved_look());
            let has_look = look != crate::board::SavedLook::default();
            (!held.is_empty() || !resume.is_empty() || has_look).then(|| {
                let mut q = queue_to_json(&held, &resume);
                if has_look { q["look"] = look_to_json(&look); }
                (k.clone(), q)
            })
        }).collect();
        let errors = b.board_errors.lock().unwrap().to_json();
        write_json(&board_auto_file(), &json!({
            "boards": all.iter().map(|(k, v)| (k.clone(), json!({ "mode": v.0, "model": v.1 }))).collect::<serde_json::Map<String, Value>>(),
            "queue": queue,
            "errors": errors,
        }));
        });
    }

    /// Save every step's check state (`board-checks.json`) on the job worker.
    pub(super) fn board_checks_save(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        self.job(|b| b.board_checks_write());
    }
    /// The same at once, for a job that is on the worker already (at a quit nothing queued after it is waited for).
    pub(super) fn board_checks_write(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let v = board_checks_json(&self.board_mem.lock().unwrap());
        write_json(&board_checks_file(), &v);
    }

    /// Files that couldn't be read at the start (`load_or_mark`): tried again until they can, then what they hold goes under what this run
    /// gathered meanwhile, and saving is on again. Each merge lets the mark go under the lock its memory has, so no save gets in between.
    pub(super) fn load_unread_files(&self) {
        type Merge = fn(&Backend, &Value);
        // JSON of the wrong shape is damage too: moved aside, not merged as empty and written over.
        let sound = |f: &std::path::Path, v: &Value| if f == topics_file() { crate::topics::Topics::parse(v.clone()).is_some() } else if f == plans_file() { crate::plan::Plans::parse(v.clone()).is_some() } else { true };
        let mut left: Vec<(PathBuf, Merge)> = vec![
            (titles_file(), |b, v| {
                let mine = { let mut t = b.titles.lock().unwrap(); merge_under(&mut t.mine, v); set_unread(&titles_file(), false); t.mine.clone() };
                if !PASSIVE.load(Ordering::Relaxed) { write_json(&titles_file(), &mine); }
            }),
            (turn_states_file(), |b, v| {
                let mut t = b.turn_states.lock().unwrap();
                for (id, x) in TurnStates::from_json(v).known { t.known.entry(id).or_insert(x); }
                set_unread(&turn_states_file(), false);
            }),
            (notes_file(), |b, v| {
                let mut x = b.extras.lock().unwrap();
                for (id, n) in Extras::from_json(v).known { x.known.entry(id).or_insert(n); }
                set_unread(&notes_file(), false);
            }),
            (my_edits::my_edits_file(), |b, v| {
                b.with_my_edits(|m| { m.merge_under(my_edits::MyEdits::from_json(v), &renamed_ids(&b.phone_remap.lock().unwrap())); set_unread(&my_edits::my_edits_file(), false); });
            }),
            (my_edits::my_late_file(), |b, v| {
                b.my_late.lock().unwrap().take_in(my_edits::Late::from_json(v)); set_unread(&my_edits::my_late_file(), false);
                if !PASSIVE.load(Ordering::Relaxed) { my_edits::late_taken(); }
            }),
            (kept_file(), |b, v| {
                { let _g = KEPT_SAVE.lock().unwrap(); b.kept.lock().unwrap().merge_under(KeptChats::from_json(v)); set_unread(&kept_file(), false); }
                b.save_kept();
            }),
            (board_auto_file(), |b, v| {
                { let mut on = b.board_auto.lock().unwrap(); for (k, x) in board_auto_from(v) { on.entry(k).or_insert(x); } }
                b.board_errors.lock().unwrap().merge_under(board_ops::BoardErrors::from_json(&v["errors"]));
                { let mut m = b.board_mem.lock().unwrap(); merge_board_mem(&mut m, board_mem_from(&json!({}), v)); set_unread(&board_auto_file(), false); }
                b.board_auto_save();
            }),
            (board_checks_file(), |b, v| {
                { let mut m = b.board_mem.lock().unwrap(); merge_board_mem(&mut m, board_mem_from(v, &json!({}))); set_unread(&board_checks_file(), false); }
                b.board_checks_save();
            }),
            (links_file(), |b, v| {
                let mut saved = crate::links::Links::from_json(v);
                {
                    let _g = LINKS_SAVE.lock().unwrap();
                    let mut l = b.links.lock().unwrap();
                    // Read under the lock: `on_remap` notes a new id before it renames the links here.
                    for (old, new) in renamed_ids(&b.phone_remap.lock().unwrap()) { saved.rename_chat(&old, &new); }
                    l.merge_under(saved);
                    set_unread(&links_file(), false);
                }
                b.save_links();
            }),
            (topics_file(), |b, v| {
                let saved = crate::topics::Topics::parse(v.clone()).unwrap_or_default();
                let remaps = {
                    let _g = TOPICS_SAVE.lock().unwrap();
                    let mut t = b.topics.lock().unwrap();
                    let r = Arc::make_mut(&mut t).merge_under(saved);
                    set_unread(&topics_file(), false);
                    r
                };
                b.save_topics();
                for (project, r) in &remaps { b.apply_topic_remap(project, r); }
                b.file_late_steps();
                b.feed_key.lock().unwrap().clear();
            }),
            (plans_file(), |b, v| {
                let mut saved = crate::plan::Plans::parse(v.clone()).unwrap_or_default();
                {
                    let _g = PLANS_SAVE.lock().unwrap();
                    let mut p = b.plans.lock().unwrap();
                    for (old, new) in renamed_ids(&b.phone_remap.lock().unwrap()) { saved.rename_chat(&old, &new); }
                    Arc::make_mut(&mut p).merge_under(saved);
                    set_unread(&plans_file(), false);
                }
                b.save_plans();
            }),
        ];
        left.retain(|(f, _)| is_unread(f));
        if left.is_empty() { return; }
        let me = self.me.clone();
        named("late-files", move || {
            let mut wait = 1;
            while !left.is_empty() {
                std::thread::sleep(Duration::from_secs(wait));
                wait = (wait * 2).min(30);
                let Some(b) = me.upgrade() else { return };
                if b.quitting.load(Ordering::Relaxed) { return; }
                left.retain(|(f, merge)| match crate::util::load_saved_json(f, 1, PASSIVE.load(Ordering::Relaxed), |v| sound(f, &v).then_some(v)) {
                    Ok(v) => { merge(&b, &v.unwrap_or(json!({}))); b.poke(); false }
                    Err(_) => true,
                });
            }
        });
    }

}

#[cfg(test)]
mod saved_file_tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;
    /// An empty folder of its own for each test, gone at the end.
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir { let d = std::env::temp_dir().join(format!("catz-saved-{name}-{}", std::process::id())); let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap(); Dir(d) }
        fn file(&self, v: Value) -> PathBuf { let p = self.0.join("a.json"); fs::write(&p, v.to_string()).unwrap(); p }
        fn bad(&self) -> usize { fs::read_dir(&self.0).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".bad-")).count() }
    }
    impl Drop for Dir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    /// Another program has the file open: `share` 0 = nobody else gets at it, 4 (FILE_SHARE_DELETE) = it can't be read, but a rename over it works.
    fn lock(p: &Path, share: u32) -> fs::File { fs::OpenOptions::new().read(true).share_mode(share).open(p).unwrap() }
    fn on_disk(p: &Path) -> Value { serde_json::from_slice(&fs::read(p).unwrap()).unwrap() }
    fn ids(x: &str) -> Vec<String> { vec![x.to_string()] }
    fn list(x: &[&str]) -> Vec<Project> { x.iter().map(|n| Project { name: n.to_string(), path: format!("D:\\{n}") }).collect() }
    fn names(v: &Value) -> Vec<String> { projects_from(v).into_iter().map(|p| p.name).collect() }

    #[test]
    fn chat_meta_locked_keeps_the_entries_and_the_update() {
        let d = Dir::new("meta-locked");
        let f = d.file(json!({ "a": { "name": "A" }, "b": { "name": "B" } }));
        let o = SavedObject::new(f.clone());
        // It can't be read, but a write would get through: the one that wiped it.
        let held = lock(&f, 4);
        assert!(!o.known());
        assert!(o.set(&ids("a"), json!({ "mode": "plan" })).is_err());
        assert_eq!(*o.get(), json!({ "a": { "mode": "plan" } }), "readers see the update meanwhile");
        drop(held);
        assert_eq!(on_disk(&f), json!({ "a": { "name": "A" }, "b": { "name": "B" } }));
        o.flush().unwrap();
        let want = json!({ "a": { "name": "A", "mode": "plan" }, "b": { "name": "B" } });
        assert_eq!((on_disk(&f), &*o.get(), o.known()), (want.clone(), &want, true));
        // Locked again after a good read and a change by someone else: the last good value, and the update waits for the file as it is then.
        fs::write(&f, json!({ "a": { "name": "Other" } }).to_string()).unwrap();
        let held = lock(&f, 0);
        assert!(o.set(&ids("b"), json!({ "mode": "auto" })).is_err());
        assert_eq!((o.get()["a"]["name"].clone(), o.get()["b"]["mode"].clone()), (json!("A"), json!("auto")));
        drop(held);
        o.set(&ids("c"), json!({ "name": "C" })).unwrap();
        assert_eq!(on_disk(&f), json!({ "a": { "name": "Other" }, "b": { "mode": "auto" }, "c": { "name": "C" } }));
        assert_eq!(d.bad(), 0);
    }
    #[test]
    fn chat_meta_full_of_nul_is_moved_aside_and_the_last_good_value_comes_back() {
        let d = Dir::new("meta-nul");
        let f = d.file(json!({ "a": { "name": "A" } }));
        let o = SavedObject::new(f.clone());
        assert_eq!(o.get()["a"]["name"], "A");
        fs::write(&f, [0u8; 300]).unwrap();
        o.set(&ids("b"), json!({ "name": "B" })).unwrap();
        assert_eq!((on_disk(&f), d.bad()), (json!({ "a": { "name": "A" }, "b": { "name": "B" } }), 1));
        // Never read before: starts empty, the damaged file is kept.
        fs::write(&f, [0u8; 300]).unwrap();
        std::thread::sleep(Duration::from_millis(2)); // its own `.bad-<ms>` name
        let o = SavedObject::new(f.clone());
        o.set(&ids("b"), json!({ "name": "B" })).unwrap();
        assert_eq!((on_disk(&f), d.bad()), (json!({ "b": { "name": "B" } }), 2));
    }
    #[test]
    fn chat_meta_missing_is_made_and_no_change_writes_nothing() {
        let d = Dir::new("meta-missing");
        let o = SavedObject::new(d.0.join("a.json"));
        assert_eq!((&*o.get(), o.known(), o.missing()), (&json!({}), true, true));
        o.set(&ids("a"), json!({ "name": "A" })).unwrap();
        assert_eq!(on_disk(&o.file), json!({ "a": { "name": "A" } }));
        fs::write(&o.file, " {\"a\":{\"name\":\"A\"}}").unwrap();
        o.set(&ids("a"), json!({ "name": "A" })).unwrap();
        assert_eq!(fs::read(&o.file).unwrap()[0], b' ', "written again though nothing changed");
    }

    #[test]
    fn titles_locked_at_the_start_are_not_written_over() {
        let d = Dir::new("titles-locked");
        let f = d.file(json!({ "a": { "title": "A" }, "b": { "title": "B" } }));
        let held = lock(&f, 0);
        let mut mine = load_or_mark(&f, false);
        drop(held);
        mine["a"] = json!({ "title": "New" });
        write_json(&f, &mine);
        assert_eq!(on_disk(&f), json!({ "a": { "title": "A" }, "b": { "title": "B" } }));
        // The late read (`load_unread_files`).
        assert!(is_unread(&f));
        merge_under(&mut mine, &load_saved(&f, 1, false).unwrap().unwrap());
        set_unread(&f, false);
        write_json(&f, &mine);
        assert_eq!(on_disk(&f), json!({ "a": { "title": "New" }, "b": { "title": "B" } }));
    }
    #[test]
    fn titles_full_of_nul_are_moved_aside() {
        let d = Dir::new("titles-nul");
        let f = d.0.join("a.json");
        fs::write(&f, [0u8; 300]).unwrap();
        // A read-only copy moves nothing and never writes.
        assert!(load_saved(&f, 1, true).is_err() && f.exists() && d.bad() == 0);
        assert_eq!((load_or_mark(&f, false), is_unread(&f), f.exists(), d.bad()), (json!({}), false, false, 1));
        // The same for bad UTF-8 and for JSON that isn't an object.
        for (i, b) in [&b"{\"a\":\"\xff\"}"[..], b"[1]", b""].into_iter().enumerate() {
            std::thread::sleep(Duration::from_millis(2));
            fs::write(&f, b).unwrap();
            assert_eq!((load_saved(&f, 1, false), d.bad()), (Ok(None), i + 2));
        }
    }
    #[test]
    fn titles_missing_start_empty_and_are_saved() {
        let d = Dir::new("titles-missing");
        let f = d.0.join("a.json");
        assert_eq!((load_or_mark(&f, false), is_unread(&f)), (json!({}), false));
        write_json(&f, &json!({ "a": 1 }));
        assert_eq!(load_or_mark(&f, false), json!({ "a": 1 }));
        fs::write(&f, "\u{feff}{\"a\":2}").unwrap();
        assert_eq!(load_or_mark(&f, false), json!({ "a": 2 }), "a BOM is no damage");
    }
    #[test]
    fn the_web_titles_wait_while_the_titles_are_locked() {
        let d = Dir::new("titles-import");
        let (f, web) = (d.file(json!({ "a": { "title": "A", "at": 5.0 } })), d.0.join("web.json"));
        fs::write(&web, json!({ "a": { "title": "Old", "at": 1.0 }, "w": { "title": "W", "at": 1.0 } }).to_string()).unwrap();
        let held = lock(&f, 4);
        import_web_titles(&web, &f);
        drop(held);
        assert_eq!((on_disk(&f), web.exists()), (json!({ "a": { "title": "A", "at": 5.0 } }), true));
        import_web_titles(&web, &f);
        assert_eq!((on_disk(&f), web.exists()), (json!({ "a": { "title": "A", "at": 5.0 }, "w": { "title": "W", "at": 1.0 } }), false));
    }

    #[test]
    fn projects_locked_stop_the_editor() {
        let d = Dir::new("projects-locked");
        let f = d.file(projects_to_json(&list(&["one", "two"])));
        let o = SavedObject::new(f.clone());
        let held = lock(&f, 4);
        assert!(o.read().is_err() && !o.known() && !o.missing());
        drop(held);
        assert_eq!((names(&o.read().unwrap()), names(&on_disk(&f))), (vec!["one".to_string(), "two".into()], vec!["one".to_string(), "two".into()]));
        // Changed elsewhere, then locked: the state pass keeps the last good list, an editor still stops.
        fs::write(&f, projects_to_json(&list(&["one", "two", "three"])).to_string()).unwrap();
        let held = lock(&f, 4);
        assert!(o.read().is_err());
        assert_eq!(names(&o.get()).len(), 2);
        drop(held);
        assert_eq!(names(&o.get()).len(), 3);
    }
    #[test]
    fn projects_full_of_nul_keep_the_last_good_list() {
        let d = Dir::new("projects-nul");
        let f = d.file(projects_to_json(&list(&["one"])));
        let o = SavedObject::new(f.clone());
        assert_eq!(names(&o.get()), ["one"]);
        fs::write(&f, [0u8; 300]).unwrap();
        assert_eq!((names(&o.get()), f.exists()), (vec!["one".to_string()], false));
        o.put_back(); // no edit needed: a restart must find the list
        assert_eq!((names(&on_disk(&f)), d.bad()), (vec!["one".to_string()], 1));
        std::thread::sleep(Duration::from_millis(2));
        fs::write(&f, [0u8; 300]).unwrap();
        let mut l = projects_from(&o.read().unwrap());
        l.extend(list(&["two"]));
        o.replace(projects_to_json(&l)).unwrap();
        assert_eq!((names(&on_disk(&f)), d.bad()), (vec!["one".to_string(), "two".into()], 2));
    }
    #[test]
    fn projects_missing_can_be_seeded() {
        let d = Dir::new("projects-missing");
        let o = SavedObject::new(d.0.join("a.json"));
        assert!(names(&o.get()).is_empty() && o.missing());
        o.replace(projects_to_json(&list(&["one"]))).unwrap();
        assert_eq!((names(&o.get()), names(&on_disk(&o.file)), o.missing()), (vec!["one".to_string()], vec!["one".to_string()], false));
    }

    #[test]
    fn renamed_ids_follow_every_step() {
        let map: HashMap<String, String> = [("a", "b"), ("b", "c"), ("x", "y")].map(|(o, n)| (o.to_string(), n.to_string())).into();
        let mut r = renamed_ids(&map);
        r.sort();
        assert_eq!(r, [("a", "c"), ("b", "c"), ("x", "y")].map(|(o, n)| (o.to_string(), n.to_string())));
        // An id that came back must not hang it.
        assert_eq!(renamed_ids(&[("a", "b"), ("b", "a")].map(|(o, n)| (o.to_string(), n.to_string())).into()).len(), 2);
    }

    /// What is read late goes under what this run gathered.
    #[test]
    fn late_reads_go_under_the_memory() {
        let mut k = KeptChats { kept: ["shown", "gone"].map(String::from).into(), deleted: [("now".to_string(), 9.0)].into() };
        k.merge_under(KeptChats::from_json(&json!({ "kept": ["old", "now"], "deleted": { "gone": 5.0, "now": 1.0 } })));
        assert_eq!((k.kept, k.deleted), (["shown", "old"].map(String::from).into(), [("gone".to_string(), 5.0), ("now".to_string(), 9.0)].into()));
        let gate = |why: &str| json!({ "phase": "paused", "reason": why });
        let mem = |v: Value| board_mem_from(&v, &json!({ "queue": { "P": { "held": [{ "id": 4 }], "look": { "prev": {}, "worked": [7], "follow": [] } } } }));
        let mut m = board_mem_from(&json!({ "projects": { "P": { "1": gate("new") } } }), &json!({}));
        merge_board_mem(&mut m, mem(json!({ "projects": { "P": { "1": gate("old"), "2": gate("old") }, "Q": { "3": gate("old") } }, "times": { "P": [60] } })));
        let why = |p: &str, id: u32| match &m[p].gates[&id].phase { crate::board::CheckPhase::Paused(w) => w.clone(), _ => String::new() };
        assert_eq!((why("P", 1), why("P", 2), why("Q", 3)), ("new".into(), "old".into(), "old".into()));
        assert_eq!((m["P"].pass_secs.clone(), m["P"].held.len(), m["P"].saved_look().worked), (vec![60], 1, vec![7]));
        // A gate brings along what it owes, but not to a step that has a newer gate; nor does a started step need one.
        let owes = |why: &str| json!({ "phase": "paused", "reason": why, "reopen": true });
        let mut m = board_mem_from(&json!({ "projects": { "P": { "1": gate("new") } } }), &json!({}));
        merge_board_mem(&mut m, mem(json!({ "projects": { "P": { "1": owes("old"), "2": owes("old") } }, "starts": { "P": [5] } })));
        assert_eq!(m["P"].saved_owed(), crate::board::SavedOwed { gates: vec![(2, crate::board::Owed { action: None, reopen: true, merge: None })], starts: vec![5] });
    }

    /// What still waited for BOARD.md at the quit is due at the first look after the start.
    #[test]
    fn what_waits_for_the_board_survives_a_restart() {
        use crate::{board::{AutoMem, ChatState, GateCtx, Owed, SavedOwed}, gate::{Action, CheckResult, End, Outcome}};
        let b = crate::board::parse("# Board: t\n## [~] 1. a\n## [~] 2. b\nWorktree: yes\n## [x] 3. c\n## [~] 4. d\n## [ ] 5. e\n## [~] 6. f\n");
        let ctx = GateCtx { effort: None, model: None, files: None, command: "cargo test" };
        let restart = |m: &AutoMem| {
            let saved = board_checks_json(&HashMap::from([("P".to_string(), m.clone())])).to_string();
            board_mem_from(&serde_json::from_str(&saved).unwrap(), &json!({})).remove("P").unwrap()
        };
        let at = 1766400000123.456; // (a real time has a fraction, which JSON may round)
        let mut m = AutoMem::default();
        for (id, merged) in [(1, false), (2, true)] {
            m.gate_begin(id, &ctx, at);
            assert_eq!(m.gate_decide(id, End::Finished, Some(CheckResult { outcome: Outcome::Exited(0), tail: String::new(), files: vec![] }), &ctx, at), Action::Done);
            m.keep_undone(id, Action::Done, merged, at, at);
        }
        m.gate_begin(3, &ctx, at);
        m.gate_pause(3, "the reviewer asks for a look", at);
        m.keep_reopen(3, at);
        m.gate_begin(4, &ctx, at);
        let fix = m.gate_decide(4, End::Finished, Some(CheckResult { outcome: Outcome::Exited(1), tail: "boom".into(), files: vec![] }), &ctx, at);
        assert!(matches!(fix, Action::Fix { .. }));
        m.keep_undone(4, fix.clone(), false, at, at);
        m.keep_start(5, at);
        // Its check goes again: a restart pauses it, so nothing is left to do.
        m.gate_begin(6, &ctx, at);
        m.keep_undone(6, Action::Recheck, false, at, at);
        let chats = HashMap::from([(5, ChatState::Busy)]);
        // Also when each was just being tried.
        let mut trying = m.clone();
        trying.undone_due(&b, 1e15); trying.reopen_due(&b, 1e15); trying.starts_due(&b, &chats, 1e15);
        for old in [m, trying] {
            let mut m = restart(&restart(&old));
            assert_eq!((m.undone_merged(1), m.undone_merged(2)), (false, true));
            assert_eq!(m.undone_due(&b, at), [(1, Action::Done), (2, Action::Done), (4, fix.clone())]);
            assert_eq!((m.reopen_due(&b, at), m.starts_due(&b, &chats, at)), (vec![3], vec![5]));
            // Done: the next restart has none of it.
            for id in [1, 2, 4] { m.undone_over(id); }
            m.reopen_over(3);
            m.start_written(5, at);
            assert_eq!(restart(&m).saved_owed(), SavedOwed::default());
        }
        // A file from before: a passed gate on a [~] step owes nothing (the user may have reopened it).
        let mut old = board_mem_from(&json!({ "projects": { "P": { "1": { "phase": "passed", "at": 5.0 } } } }), &json!({})).remove("P").unwrap();
        assert!(old.undone_due(&b, 1e15).is_empty() && old.reopen_due(&b, 1e15).is_empty());
        // Every action that is kept comes back as it was.
        for a in [Action::Done, fix, Action::Ask { prompt: "p".into() }, Action::Retry { effort: "high".into(), model: None }, Action::Retry { effort: "high".into(), model: Some("opus".into()) }, Action::Resume, Action::Pause { reason: "r".into() }] {
            assert_eq!(owed_from_json(&owed_to_json(&a, true).unwrap()), Some((a, true)));
        }
        assert_eq!(Owed { action: owed_from_json(&json!({ "do": "later" })), reopen: false, merge: None }, Owed::default());
        // A merge that waits, with the commit that was checked (a file from before has no such key: nothing waits).
        let mut m = crate::board::AutoMem::default(); m.gate_begin(1, &crate::board::GateCtx { effort: None, model: None, files: None, command: "x" }, 1.0); m.check_tip(1, "c1".into()); assert!(m.merge_wait(1, 2.0));
        let mut v = board_checks_json(&HashMap::from([("P".to_string(), m)]));
        let back = |v: &Value| { let m = board_mem_from(v, &json!({})); (m["P"].merge_stands(1), m["P"].saved_owed().gates) };
        assert_eq!(back(&v), (true, vec![(1, Owed { merge: Some("c1".into()), ..Default::default() })]));
        v["projects"]["P"]["1"].as_object_mut().unwrap().remove("merge"); assert_eq!(back(&v), (false, vec![]));
    }
}
