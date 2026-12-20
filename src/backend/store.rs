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
    pub(super) fn load(file: &std::path::Path) -> Self {
        let Ok(s) = fs::read_to_string(file) else { return Self::default() };
        match serde_json::from_str(s.trim_start_matches('\u{feff}')) {
            Ok(k) => k,
            Err(_) => { let _ = fs::rename(file, file.with_extension(format!("bad-{}.json", now_ms() as u64))); Self::default() } // never overwrite what we couldn't read
        }
    }
    /// Hide a deleted chat? It comes back (and the mark is dropped) once it works / needs you again or has activity after the delete.
    pub fn hides(&mut self, id: &str, active: bool, last_ts: f64) -> bool {
        let Some(&at) = self.deleted.get(id) else { return false };
        if active || last_ts > at + 2000.0 { self.deleted.remove(id); return false; }
        true
    }
}

pub(super) fn load_board_auto() -> HashMap<String, (Option<String>, Option<String>)> {
    let v = read_json(&board_auto_file()).unwrap_or(json!({}));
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
    let mut v = json!({ "phase": phase, "reason": reason, "effort": c.attempt.effort, "model": c.attempt.model, "fixes": c.attempt.fixes, "reruns": c.attempt.reruns, "asks": c.attempt.asks, "retries": c.retries, "command": c.command, "at": c.at });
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
        attempt: crate::gate::Attempt { effort: s("effort").map(Into::into), model: s("model").map(Into::into), fixes: v["fixes"].as_u64().unwrap_or(0) as u32, reruns: v["reruns"].as_u64().unwrap_or(0) as u32, asks: v["asks"].as_u64().unwrap_or(0) as u32 },
    })
}

/// The saved checks, one `AutoMem` per project that has any (the rest of an `AutoMem` is memory only).
pub(super) fn load_board_mem() -> HashMap<String, crate::board::AutoMem> {
    let file = board_checks_file();
    let v = read_json(&file).unwrap_or_else(|| {
        // Never overwrite what couldn't be read: the next save would.
        if file.exists() && !PASSIVE.load(Ordering::Relaxed) { let _ = fs::rename(&file, file.with_extension(format!("bad-{}.json", now_ms() as u64))); }
        json!({})
    });
    let mut mem: HashMap<String, crate::board::AutoMem> = v["projects"].as_object().into_iter().flatten().filter_map(|(path, steps)| {
        let gates: HashMap<u32, crate::board::StepCheck> = steps.as_object()?.iter().filter_map(|(id, c)| Some((id.parse().ok()?, check_from_json(c)?))).collect();
        (!gates.is_empty()).then(|| (path.clone(), crate::board::AutoMem::with_gates(gates)))
    }).collect();
    // How long each project's shared check runs took (`Checks: shared`).
    for (path, t) in v["times"].as_object().into_iter().flatten() {
        let secs: Vec<u32> = t.as_array().into_iter().flatten().filter_map(|x| x.as_u64().map(|x| x as u32)).collect();
        if !secs.is_empty() { mem.entry(path.clone()).or_default().pass_secs = secs; }
    }
    // The queue (starts held for the limit, continue times) lives in board-auto.json next to the toggles.
    let auto = read_json(&board_auto_file()).unwrap_or(json!({}));
    for (path, q) in auto["queue"].as_object().into_iter().flatten() {
        let (held, resume) = queue_from_json(q);
        if !held.is_empty() || !resume.is_empty() { mem.entry(path.clone()).or_default().restore_queue(held, resume); }
        let look = look_from_json(&q["look"]);
        if look != crate::board::SavedLook::default() { mem.entry(path.clone()).or_default().restore_look(look); }
    }
    mem
}

pub(super) fn titles_file() -> PathBuf { data_dir().join("titles.json") }

/// One-time import of titles left behind by the retired web dashboard (newer entry wins), then drop the file.
pub(super) fn import_web_titles() {
    let src = data_dir().join("titles-web-import.json");
    let Some(web) = read_json(&src).filter(|v| v.is_object()) else { return };
    let mut mine = read_json(&titles_file()).filter(|v| v.is_object()).unwrap_or(json!({}));
    if let (Some(m), Some(w)) = (mine.as_object_mut(), web.as_object()) {
        for (k, v) in w {
            if v["at"].as_f64().unwrap_or(0.0) > m.get(k).map_or(0.0, |e| e["at"].as_f64().unwrap_or(0.0)) { m.insert(k.clone(), v.clone()); }
        }
    }
    write_json(&titles_file(), &mine);
    let _ = fs::remove_file(&src);
}

pub fn load_projects() -> Vec<Project> {
    let v = read_json(&projects_file()).unwrap_or(json!({}));
    let mut list: Vec<Project> = v["projects"].as_array().into_iter().flatten().filter_map(|p| Some(Project { name: vstr(p, "name")?.into(), path: vstr(p, "path")?.into() })).collect();
    if list.is_empty() && !projects_file().exists() {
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
            save_projects(&list);
        }
    }
    list
}
pub(super) fn save_projects(list: &[Project]) {
    write_json(&projects_file(), &json!({ "projects": list.iter().map(|p| json!({ "name": p.name, "path": p.path })).collect::<Vec<_>>() }));
}

pub(super) fn meta_dirs(m: &Value) -> Vec<String> { m["addDirs"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() }
/// The chat runs its commands in a visible terminal (`terminal` MCP server): set when the chat is created, read at every start / reattach.
pub(super) fn meta_terminal(m: &Value) -> bool { m["terminal"].as_bool() == Some(true) }
pub(super) fn same_path(a: &str, b: &str) -> bool { let n = |s: &str| s.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase(); n(a) == n(b) }

pub fn chat_meta(id: &str) -> Value { chat_meta_all().get(id).cloned().unwrap_or(json!({})) }
/// The whole chat-meta file (400 KB+), parsed again only when its size or mtime changed (every state pass reads it).
pub(super) fn chat_meta_all() -> Arc<Value> {
    static CACHE: Mutex<Option<((u64, std::time::SystemTime), Arc<Value>)>> = Mutex::new(None);
    let file = chat_meta_file();
    let stamp = fs::metadata(&file).ok().and_then(|m| m.modified().ok().map(|t| (m.len(), t)));
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some(st), Some((cs, v))) = (stamp, c.as_ref()) { if *cs == st { return v.clone(); } }
    // The stamp was taken before reading, so a write meanwhile shows as a newer stamp next time. An unreadable file is never cached.
    match read_json(&file) {
        Some(v) => { let v = Arc::new(v); *c = stamp.map(|st| (st, v.clone())); v }
        None => { *c = None; Arc::new(json!({})) }
    }
}
pub(super) fn chat_meta_set(id: &str, update: Value) { chat_meta_set_many(&[id.to_string()], update) }

/// The same update on several chats, one write.
pub(super) fn chat_meta_set_many(ids: &[String], update: Value) {
    if ids.is_empty() { return; }
    // Read-modify-write from several threads: serialize so no update is lost.
    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = (*chat_meta_all()).clone();
    if !all.is_object() { all = json!({}); }
    for id in ids {
        let entry = all.as_object_mut().unwrap().entry(id.clone()).or_insert(json!({}));
        if let (Some(e), Some(u)) = (entry.as_object_mut(), update.as_object()) { for (k, v) in u { e.insert(k.clone(), v.clone()); } }
    }
    write_json(&chat_meta_file(), &all);
}


impl Backend {
    // ---------- chat-to-chat links, console, topics, plan (steps 45-47 wired up) ----------
    // Each save holds its own save lock while it copies the state and writes, so two threads saving at once can't
    // land an older copy last; the data lock itself is only held for the copy, never across the file write.
    pub(super) fn save_links(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        static SAVE: Mutex<()> = Mutex::new(());
        let _g = SAVE.lock().unwrap();
        let v = self.links.lock().unwrap().to_json();
        if let Ok(s) = serde_json::to_string_pretty(&v) { let _ = write_atomic(&links_file(), s.as_bytes()); }
    }
    pub(super) fn save_plans(&self) {
        static SAVE: Mutex<()> = Mutex::new(());
        let _g = SAVE.lock().unwrap();
        let p = self.plans.lock().unwrap().clone(); p.save(&plans_file(), PASSIVE.load(Ordering::Relaxed));
    }
    pub(super) fn save_kept(&self) {
        static SAVE: Mutex<()> = Mutex::new(());
        let _g = SAVE.lock().unwrap();
        let s = serde_json::to_string(&*self.kept.lock().unwrap());
        if let Ok(s) = s { if !PASSIVE.load(Ordering::Relaxed) { let _ = write_atomic(&kept_file(), s.as_bytes()); } }
    }
    pub(super) fn save_topics(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        static SAVE: Mutex<()> = Mutex::new(());
        let _g = SAVE.lock().unwrap();
        let t = self.topics.lock().unwrap().clone();
        if let Err(e) = t.save(&topics_file()) { self.toast(format!("Couldn't save topics: {e}"), true); }
    }

    /// Save `board-auto.json`: the toggles (`boards`) and the queue (`queue`: held starts and continue times per project) on the job worker.
    /// Never call it with the `board_mem` lock held.
    pub(super) fn board_auto_save(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let all = self.board_auto.lock().unwrap().clone();
        let queue: serde_json::Map<String, Value> = self.board_mem.lock().unwrap().iter().filter_map(|(k, m)| {
            let ((held, resume), look) = (m.saved_queue(), m.saved_look());
            let has_look = look != crate::board::SavedLook::default();
            (!held.is_empty() || !resume.is_empty() || has_look).then(|| {
                let mut q = queue_to_json(&held, &resume);
                if has_look { q["look"] = look_to_json(&look); }
                (k.clone(), q)
            })
        }).collect();
        self.job(move |_| write_json(&board_auto_file(), &json!({
            "boards": all.iter().map(|(k, v)| (k.clone(), json!({ "mode": v.0, "model": v.1 }))).collect::<serde_json::Map<String, Value>>(),
            "queue": queue,
        })));
    }

    /// Save every step's check state (`board-checks.json`) on the job worker.
    pub(super) fn board_checks_save(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let all: serde_json::Map<String, Value> = self.board_mem.lock().unwrap().iter().filter(|(_, m)| !m.gates.is_empty())
            .map(|(k, m)| (k.clone(), Value::Object(m.gates.iter().map(|(id, c)| (id.to_string(), check_to_json(c))).collect()))).collect();
        let times: serde_json::Map<String, Value> = self.board_mem.lock().unwrap().iter().filter(|(_, m)| !m.pass_secs.is_empty()).map(|(k, m)| (k.clone(), json!(m.pass_secs))).collect();
        self.job(move |_| write_json(&board_checks_file(), &json!({ "projects": all, "times": times })));
    }

}
