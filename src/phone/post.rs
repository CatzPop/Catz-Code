// Phone view: POST handlers and the checks they share (which ids the phone may use, our chats only, no-tokens runs).
use super::*;

/// {enabled?, url?, showNames?, boards?}: change the alert settings. Only http(s) URLs are kept.
pub(super) fn post_alerts(v: &Value) -> PostResult {
    if passive() { return Err(no_tokens("Changing alerts")); }
    let mut s = crate::notify::load();
    if let Some(x) = v["enabled"].as_bool() { s.enabled = x; }
    if let Some(x) = v["showNames"].as_bool() { s.show_names = x; }
    if let Some(x) = v["boards"].as_bool() { s.boards = x; }
    if let Some(u) = v.get("url") {
        let u = u.as_str().ok_or_else(|| bad("The URL must be text"))?.trim();
        if u.len() > 300 { return Err(bad("That URL is too long")); }
        if !u.is_empty() && !(u.starts_with("https://") || u.starts_with("http://")) { return Err(bad("The URL must start with http:// or https://")); }
        s.url = u.to_string();
    }
    if s.enabled && s.url.is_empty() { return Err(bad("Enter the ntfy topic URL first")); }
    crate::notify::save(&s);
    Ok(json!({ "ok": true, "alerts": alerts_json() }))
}

/// Live sessions that aren't our chats are open in a terminal or running in the background: reply there.
pub(super) fn can_send(s: &crate::backend::SessionView) -> bool { s.is_our_chat || !s.live }

/// A session id the phone may use: in the current snapshot (or one of our chats), following a remap if the chat changed id.
pub(super) fn resolve(b: &Backend, id: &str) -> Option<String> {
    let snap = b.snapshot.read().unwrap().clone();
    let mut id = id.to_string();
    for _ in 0..4 {
        if snap.sessions.iter().any(|s| s.session_id == id) || b.chats.get(&id).is_some() { return Some(id); }
        let next = b.phone_remap.lock().unwrap().get(&id).cloned()?;
        id = next;
    }
    None
}
pub(super) type PostResult = Result<Value, (u16, String)>;
pub(super) fn bad(e: impl Into<String>) -> (u16, String) { (400, e.into()) }
pub(super) fn gone() -> (u16, String) { (404, "That chat isn't on the dashboard any more".into()) }

/// {id?, text, files?, project?, mode?, model?}: reply to a chat (id), or start a new one in one of the dashboard's projects.
/// `files` = ids from `/api/upload`.
pub(super) fn post_send(b: &Backend, v: &Value) -> PostResult {
    let text = vstr(v, "text").unwrap_or("").trim();
    let has_files = v.get("files").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    if text.is_empty() && !has_files { return Err(bad("Type a message first")); }
    if text.len() > 32 * 1024 { return Err(bad("Message is too long")); }
    // Checked before anything else so a bad id fails the same way in every run; images are decoded only at the end.
    if let Some(a) = v.get("files").and_then(Value::as_array) {
        if a.len() > super::upload::MAX_FILES { return Err(bad(format!("Attach at most {} files", super::upload::MAX_FILES))); }
        if a.iter().any(|f| f.as_str().and_then(super::upload::path_of).is_none()) { return Err(bad("An attached file is gone, attach it again")); }
    }
    if let Some(id) = vstr(v, "id").filter(|s| !s.is_empty()) {
        let id = resolve(b, id).ok_or_else(gone)?;
        let snap = b.snapshot.read().unwrap().clone();
        if snap.sessions.iter().find(|s| s.session_id == id).is_some_and(|sv| !can_send(sv)) {
            return Err(bad("This one is open in a terminal on the PC. Reply there, or use the Claude app link."));
        }
        let (images, text) = super::upload::take(v, text)?;
        let id = b.phone_send(Some(&id), &text, images, None, None, None).map_err(bad)?;
        return Ok(json!({ "id": id }));
    }
    let want = vstr(v, "project").unwrap_or("");
    let snap = b.snapshot.read().unwrap().clone();
    let proj = snap.projects.iter().find(|p| !want.is_empty() && norm_path(&p.path) == norm_path(want)).ok_or_else(|| bad("Pick one of your projects"))?;
    let mode = vstr(v, "mode").filter(|m| !m.is_empty()).unwrap_or("auto");
    if !MODES.iter().any(|(m, _)| *m == mode) { return Err(bad("Unknown permission mode")); }
    let model = vstr(v, "model").unwrap_or("");
    if !crate::models::known(model) { return Err(bad("Unknown model")); }
    let model = Some(model.to_string()).filter(|m| !m.is_empty());
    let area = crate::topics::normalize(vstr(v, "area").unwrap_or(""));
    if !area.is_empty() && !snap.topics.exists(&proj.path, &area) { return Err(bad("That area doesn't exist")); }
    let (images, text) = super::upload::take(v, text)?;
    let id = b.phone_send(None, &text, images, Some(&proj.path), Some(mode.to_string()), model).map_err(bad)?;
    if !area.is_empty() { b.chat_set_topic(&id, &proj.path, &area); }
    Ok(json!({ "id": id }))
}

/// {id, request, allow?, always?, message?}: answer a permission prompt, or a question (allow=false + message, like the PC).
pub(super) fn post_answer(b: &Backend, v: &Value) -> PostResult {
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let req = vstr(v, "request").filter(|r| !r.is_empty() && r.len() < 200).ok_or_else(|| bad("Missing request"))?;
    let msg = vstr(v, "message").map(str::trim).filter(|m| !m.is_empty());
    if msg.is_some_and(|m| m.len() > 16 * 1024) { return Err(bad("Answer is too long")); }
    let allow = v["allow"].as_bool() == Some(true) && msg.is_none();
    b.phone_answer(&id, req, allow, allow && v["always"].as_bool() == Some(true), msg).map_err(bad)?;
    Ok(json!({ "ok": true }))
}

/// {id}: stop the current turn.
pub(super) fn post_stop(b: &Backend, v: &Value) -> PostResult {
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    if b.phone_interrupt(&id) { Ok(json!({ "ok": true })) } else { Err(bad("That chat isn't running")) }
}

/// A chat the phone may change settings of: in the snapshot or running, and one of ours (not a terminal session).
pub(super) fn our_chat(b: &Backend, v: &Value) -> Result<String, (u16, String)> {
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let snap = b.snapshot.read().unwrap().clone();
    let ours = b.chats.get(&id).is_some() || snap.sessions.iter().any(|s| s.session_id == id && s.is_our_chat);
    if ours { Ok(id) } else { Err(bad("That chat isn't one the dashboard runs")) }
}

/// {id, mode}: save a chat's permission mode (applies when it next starts, like the PC).
pub(super) fn post_mode(b: &Backend, v: &Value) -> PostResult {
    let id = our_chat(b, v)?;
    let mode = vstr(v, "mode").unwrap_or("");
    if !MODES.iter().any(|(m, _)| *m == mode) { return Err(bad("Unknown permission mode")); }
    if crate::backend::PASSIVE.load(Ordering::Relaxed) { return Err(bad("Changing settings is off in a no-tokens run")); }
    b.set_chat_mode(&id, mode);
    Ok(json!({ "ok": true }))
}

/// {id, model}: switch a chat's model from its next turn.
pub(super) fn post_model(b: &Backend, v: &Value) -> PostResult {
    let id = our_chat(b, v)?;
    let model = vstr(v, "model").unwrap_or("");
    if !crate::models::known(model) { return Err(bad("Unknown model")); }
    if crate::backend::PASSIVE.load(Ordering::Relaxed) { return Err(bad("Changing settings is off in a no-tokens run")); }
    b.set_chat_model(&id, model);
    Ok(json!({ "ok": true }))
}

/// {id}: close a dashboard chat (it can be picked up again by typing to it).
/// Same path as the header's Restart button: chat hosts keep running, the new copy reattaches them.
pub(super) fn post_restart() -> PostResult {
    if crate::backend::PASSIVE.load(Ordering::Relaxed) { return Err(bad("Restart is off in a no-tokens run")); }
    crate::RESTART_CLICKED.store(true, Ordering::SeqCst);
    Ok(json!({ "ok": true }))
}

pub(super) fn post_close(b: &Backend, v: &Value) -> PostResult {
    let id = our_chat(b, v)?;
    if crate::backend::PASSIVE.load(Ordering::Relaxed) { return Err(bad("Closing is off in a no-tokens run")); }
    b.chat_close(&id);
    Ok(json!({ "ok": true }))
}

pub(super) fn passive() -> bool { crate::backend::PASSIVE.load(Ordering::Relaxed) }
pub(super) fn no_tokens(what: &str) -> (u16, String) { bad(format!("{what} is off in a no-tokens run")) }
pub(super) fn ok() -> PostResult { Ok(json!({ "ok": true })) }

/// The dashboard project named by `project` (its saved path).
pub(super) fn project_of(snap: &crate::backend::Snapshot, v: &Value) -> Result<String, (u16, String)> {
    let want = vstr(v, "project").unwrap_or("");
    snap.projects.iter().find(|p| !want.is_empty() && norm_path(&p.path) == norm_path(want)).map(|p| p.path.clone()).ok_or_else(|| bad("Pick one of your projects"))
}

/// A short piece of typed text (a name, a title, a goal): trimmed, not empty, at most `max` bytes.
pub(super) fn text_of<'a>(v: &'a Value, key: &str, max: usize, what: &str) -> Result<&'a str, (u16, String)> {
    let t = vstr(v, key).unwrap_or("").trim();
    if t.is_empty() { return Err(bad(format!("{what} is empty"))); }
    if t.len() > max { return Err(bad(format!("{what} is too long"))); }
    Ok(t)
}

/// {project, op?, step?, mode?, model?, on?, goal?, status?}: the Dev board's buttons. `op`:
/// start (default: one to-do step of an unlocked stage) · stage (every to-do step of the current stage) · run (auto-advance on + stage) ·
/// auto (`on`) · retry (a step whose chat stopped) · resolve (a new chat finishes a stuck step) · set (`status` todo|done) ·
/// plan (`goal` -> a chat that writes steps) · regroup · anyway (ignore the limit pause; no project needed) ·
/// stopcheck (`steps`: every step the check was shown for; stops that check, a step's own or the shared run; refused when that check is over, whatever else runs).
pub(super) fn post_board(b: &Backend, v: &Value) -> PostResult {
    use crate::board::{Status, TaskState};
    let op = vstr(v, "op").filter(|o| !o.is_empty()).unwrap_or("start");
    if !["start", "stage", "run", "auto", "retry", "resolve", "set", "plan", "regroup", "anyway", "fix", "recheck", "stopcheck"].contains(&op) { return Err(bad("Unknown board action")); }
    if op == "anyway" { if passive() { return Err(no_tokens("Starting steps")); } b.board_start_anyway(); return ok(); }
    let snap = b.snapshot.read().unwrap().clone();
    let path = project_of(&snap, v)?;
    if op == "stopcheck" && passive() { return Err(no_tokens("Stopping a check")); }
    let mode = vstr(v, "mode").filter(|m| !m.is_empty()).unwrap_or("auto");
    if !MODES.iter().any(|(m, _)| *m == mode) { return Err(bad("Unknown permission mode")); }
    let model = vstr(v, "model").unwrap_or("");
    if !crate::models::known(model) { return Err(bad("Unknown model")); }
    let (mode, model) = (Some(mode.to_string()), Some(model.to_string()).filter(|m| !m.is_empty()));
    if op == "plan" {
        let goal = text_of(v, "goal", 8 * 1024, "The goal")?;
        if passive() { return Err(no_tokens("Planning")); }
        b.board_plan_sel(&path, goal, mode, model, false);
        return ok();
    }
    let (key, bd) = snap.boards.iter().find(|(k, _)| norm_path(k) == norm_path(&path)).map(|(k, bd)| (k.clone(), bd.clone())).ok_or_else(|| bad("That project has no board"))?;
    if op == "stopcheck" {
        let ids: Vec<u32> = v["steps"].as_array().into_iter().flatten().filter_map(|n| n.as_u64().and_then(|n| u32::try_from(n).ok())).collect();
        if ids.is_empty() { return Err(bad("Missing steps")); }
        return if b.board_check_stop(&key, &ids) { ok() } else { Err(bad("That check is over already")) };
    }
    let broken = || bd.errors.first().map(|e| bad(format!("Board file needs fixing first: {e}")));
    if op == "auto" {
        let Some(on) = v["on"].as_bool() else { return Err(bad("Missing on")) };
        if on { if let Some(e) = broken() { return Err(e); } }
        if passive() { return Err(no_tokens("Changing the board")); }
        b.board_auto_set(&path, on, mode, model);
        return ok();
    }
    if op == "regroup" {
        if let Some(e) = broken() { return Err(e); }
        if passive() { return Err(no_tokens("Regrouping")); }
        b.board_regroup_sel(&path, mode, model, false);
        return ok();
    }
    if op == "stage" || op == "run" {
        if let Some(e) = broken() { return Err(e); }
        // Not a step whose `Not-before:` date is still to come: the board starts it on that day.
        let today = crate::board::local_today();
        let ids: Vec<u32> = bd.current_stage().and_then(|i| bd.stages.get(i)).map(|st| st.steps.iter().copied().filter(|id| bd.step(*id).is_some_and(|s| s.status == Status::Todo) && bd.held_until(*id, today).is_none()).collect()).unwrap_or_default();
        if ids.is_empty() && op == "stage" { return Err(bad("Nothing in the current stage is waiting to start")); }
        if passive() { return Err(no_tokens("Starting steps")); }
        if op == "run" { b.board_auto_set(&path, true, mode.clone(), model.clone()); }
        let n = ids.len();
        if n > 0 { b.board_start_many(&path, ids, mode, model); }
        return Ok(json!({ "ok": true, "started": n }));
    }
    // `step`: the internal id (a number, what the page sends) or the ref as written in BOARD.md ("7.2", "124", "step 7.2").
    let id = match &v["step"] {
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| bad("Missing step"))?,
        Value::String(r) if !r.trim().is_empty() => bd.id_for_ref(r, None).ok_or_else(|| bad("That step isn't on the board"))?,
        _ => return Err(bad("Missing step")),
    };
    let step = bd.step(id).ok_or_else(|| bad("That step isn't on the board"))?;
    let state = snap.board_tasks.get(&key).and_then(|t| t.get(&id)).map(|t| t.state);
    // Its chat finished and its check or review is under way: the dashboard finishes it, nothing to carry on with or resolve.
    let pending = state.is_some_and(|s| crate::board::check_pending(s, snap.board_auto.checks.get(&key).and_then(|c| c.get(&id))));
    if pending && (op == "retry" || op == "resolve") { return Err(bad("That step's check or review is under way; the dashboard ticks it off when it passes")); }
    // It passed and waits for its merge: the dashboard starts no chat and no check for it (a toast there would be on the PC only).
    let merge_waits = step.worktree && snap.board_auto.checks.get(&key).and_then(|c| c.get(&id)).is_some_and(|c| matches!(&c.phase, crate::board::CheckPhase::Paused(w) if w == crate::board::MERGE_WAITS));
    if merge_waits && (op == "resolve" || op == "recheck") { return Err(bad(format!("Nothing to do: {}", crate::board::MERGE_WAITS))); }
    match op {
        "start" => {
            if step.status != Status::Todo { return Err(bad("That step is already started or done")); }
            if bd.needs_ok(id, crate::board::local_today()) { return Err(bad("That step needs your OK: read it and start it on the PC")); }
            { let today = crate::board::local_today(); if let Some(d) = bd.held_until(id, today) { return Err(bad(format!("Starts {} (its Not-before: date)", crate::board::date_text(d, today)))); } }
            { let w = bd.open_needs(id); if !w.is_empty() { return Err(bad(format!("Waits on step {}", w.iter().map(|n| bd.step_ref(*n)).collect::<Vec<_>>().join(", ")))); } }
            if let Some(e) = broken() { return Err(e); }
            if passive() { return Err(no_tokens("Starting steps")); }
            b.board_start_quiet(&path, id, mode, model); // not `board_start`: that one opens the chat on the PC
        }
        "retry" => {
            if !matches!(state, Some(TaskState::Failed | TaskState::Check | TaskState::Paused)) { return Err(bad("That step has nothing to carry on with")); }
            if passive() { return Err(no_tokens("Starting steps")); }
            b.board_retry(&path, id, mode, model);
        }
        "recheck" => {
            if step.status == Status::Done { return Err(bad("That step is already done")); }
            if bd.check_for(id).is_none() { return Err(bad("That step has no check")); }
            if passive() { return Err(no_tokens("Running a check")); }
            b.board_check_rerun(&path, id);
        }
        "fix" => {
            let failed = snap.board_auto.checks.get(&key).and_then(|c| c.get(&id)).and_then(|c| c.result.as_ref()).is_some_and(|r| !r.passed());
            if !failed { return Err(bad("That step has no failed check to fix")); }
            if passive() { return Err(no_tokens("Fixing")); }
            b.board_check_fix(&path, id);
        }
        "resolve" => {
            if step.status == Status::Done { return Err(bad("That step is already done")); }
            if let Some(e) = broken() { return Err(e); }
            if passive() { return Err(no_tokens("Starting steps")); }
            b.board_resolve_sel(&path, id, mode, model, false);
        }
        _ => { // set
            let status = match vstr(v, "status") { Some("todo") => Status::Todo, Some("done") => Status::Done, _ => return Err(bad("Unknown status")) };
            if let Some(e) = broken() { return Err(e); }
            if passive() { return Err(no_tokens("Changing the board")); }
            b.board_set(&path, id, status);
        }
    }
    ok()
}

/// {id}: take a chat off the dashboard (stops it if it is ours; its transcript stays on disk). Same as the PC's ✕ on a chat row.
pub(super) fn post_delete(b: &Backend, v: &Value) -> PostResult {
    if passive() { return Err(no_tokens("Deleting")); } // first: `chat_delete` has no guard of its own
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let snap = b.snapshot.read().unwrap().clone();
    if snap.sessions.iter().any(|s| s.session_id == id && s.live && !s.is_our_chat) { return Err(bad("That one is open in a terminal on the PC. Close it there.")); }
    b.chat_delete(&id);
    ok()
}

/// Which of `ids` "Clear done" may delete: finished chats, by the PC button's rule (`home_layout` `Layout::done`), minus sessions open in a
/// terminal (`post_delete` refuses those too). A chat that got busy, needs you or failed since the page listed it stays.
fn clearable(snap: &crate::backend::Snapshot, ids: &[String]) -> Vec<String> {
    use crate::{backend::Level, home_layout::{status_of, Status}};
    let want: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
    snap.sessions.iter().filter(|s| want.contains(s.session_id.as_str()) && can_send(s) && status_of(s) == Status::Done && s.level != Level::Failed && !snap.stopped_early.contains(&s.session_id)).map(|s| s.session_id.clone()).collect()
}

/// {ids}: the PC sidebar's "Clear done" for the finished chats the page lists. Ids that are gone or no longer finished are skipped.
pub(super) fn post_cleardone(b: &Backend, v: &Value) -> PostResult {
    if passive() { return Err(no_tokens("Deleting")); } // first: `chat_delete_many` has no guard of its own
    let ids: Vec<String> = v["ids"].as_array().ok_or_else(|| bad("Missing ids"))?.iter().filter_map(Value::as_str).filter_map(|id| resolve(b, id)).collect();
    let snap = b.snapshot.read().unwrap().clone();
    let ids = clearable(&snap, &ids);
    b.chat_delete_many(&ids);
    Ok(json!({ "ok": true, "deleted": ids.len() }))
}

/// {id, effort}: a chat's effort level (an idle running chat restarts with it, like on the PC).
pub(super) fn post_effort(b: &Backend, v: &Value) -> PostResult {
    if passive() { return Err(no_tokens("Changing settings")); } // first: `set_chat_effort` has no guard of its own
    let id = our_chat(b, v)?;
    let effort = vstr(v, "effort").unwrap_or("");
    if !EFFORTS.iter().any(|(e, _)| *e == effort) { return Err(bad("Unknown effort level")); }
    b.set_chat_effort(&id, effort);
    ok()
}

/// Stop every chat that is mid-turn ("Pause all").
pub(super) fn post_stopall(b: &Backend) -> PostResult {
    if passive() { return Err(no_tokens("Stopping chats")); }
    let n = b.busy_chat_count();
    b.chat_interrupt_all();
    Ok(json!({ "ok": true, "stopped": n }))
}

/// {id, project, area}: file a chat under an area of its project ("" = no area).
pub(super) fn post_area(b: &Backend, v: &Value) -> PostResult {
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let snap = b.snapshot.read().unwrap().clone();
    let path = project_of(&snap, v)?;
    let area = crate::topics::normalize(vstr(v, "area").unwrap_or(""));
    if !area.is_empty() && !snap.topics.exists(&path, &area) { return Err(bad("That area doesn't exist")); }
    if passive() { return Err(no_tokens("Moving chats")); }
    b.chat_set_topic(&id, &path, &area);
    ok()
}

/// {project, op: add|rename|delete, path, name?}: edit a project's areas. Deleting an area keeps its chats (they move up).
pub(super) fn post_topic(b: &Backend, v: &Value) -> PostResult {
    let snap = b.snapshot.read().unwrap().clone();
    let project = project_of(&snap, v)?;
    let path = crate::topics::normalize(text_of(v, "path", 200, "The area name")?);
    if path.is_empty() { return Err(bad("The area name is empty")); }
    match vstr(v, "op").unwrap_or("") {
        "add" => {
            if snap.topics.exists(&project, &path) { return Err(bad("That area already exists")); }
            if passive() { return Err(no_tokens("Changing areas")); }
            b.topic_add(&project, &path);
        }
        "rename" => {
            let name = text_of(v, "name", 80, "The new name")?;
            if name.contains('/') { return Err(bad("A name can't contain /")); }
            if !snap.topics.exists(&project, &path) { return Err(bad("That area doesn't exist")); }
            if passive() { return Err(no_tokens("Changing areas")); }
            b.topic_rename(&project, &path, name);
        }
        "delete" => {
            if !snap.topics.exists(&project, &path) { return Err(bad("That area doesn't exist")); }
            if passive() { return Err(no_tokens("Changing areas")); }
            b.topic_delete(&project, &path);
        }
        _ => return Err(bad("Unknown area action")),
    }
    ok()
}

/// {a, b, on}: link two chats so they can message each other, or unlink them.
pub(super) fn post_link(b: &Backend, v: &Value) -> PostResult {
    let x = vstr(v, "a").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let y = vstr(v, "b").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    if x == y { return Err(bad("Pick two different chats")); }
    let Some(on) = v["on"].as_bool() else { return Err(bad("Missing on")) };
    if passive() { return Err(no_tokens("Linking chats")); }
    if on { b.link_add(&x, &y); } else { b.link_remove(&x, &y); }
    ok()
}

/// {project, area, op: add|state|remove|next, title?, id?, state?}: an area's plan parts ("" = the whole project).
/// `next` asks the area's newest chat to plan the first part still to do.
pub(super) fn post_plan(b: &Backend, v: &Value) -> PostResult {
    let snap = b.snapshot.read().unwrap().clone();
    let project = project_of(&snap, v)?;
    let area = crate::topics::normalize(vstr(v, "area").unwrap_or(""));
    if area.len() > 200 || (!area.is_empty() && !snap.topics.exists(&project, &area)) { return Err(bad("That area doesn't exist")); }
    let part = || v["id"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|id| snap.plans.parts(&project, &area).iter().any(|p| p.id == *id)).ok_or_else(|| bad("That part isn't in the plan"));
    match vstr(v, "op").unwrap_or("") {
        "add" => {
            let title = text_of(v, "title", 200, "The part's title")?;
            if passive() { return Err(no_tokens("Changing the plan")); }
            b.plan_add_part(&project, &area, title);
        }
        "state" => {
            let id = part()?;
            let state = vstr(v, "state").and_then(crate::plan::PartState::parse).ok_or_else(|| bad("Unknown state"))?;
            if passive() { return Err(no_tokens("Changing the plan")); }
            b.plan_update_part(&project, &area, id, crate::plan::PartUpdate { state: Some(state), ..Default::default() });
        }
        "remove" => {
            let id = part()?;
            if passive() { return Err(no_tokens("Changing the plan")); }
            b.plan_remove_part(&project, &area, id);
        }
        "next" => {
            if snap.plans.next_todo(&project, &area).is_none() { return Err(bad("No part left to plan in this area")); }
            if crate::backend::area_chat(&snap, &project, &area).is_none() { return Err(bad("This area has no chat yet: start one in it first")); }
            if passive() { return Err(no_tokens("Planning")); }
            b.plan_next_part(&project, &area);
        }
        _ => return Err(bad("Unknown plan action")),
    }
    ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clear_done_takes_only_listed_finished_chats() {
        let mut snap = crate::home_demo::demo_snapshot();
        let all: Vec<String> = snap.sessions.iter().map(|s| s.session_id.clone()).collect();
        let done = clearable(&snap, &all);
        assert!(!done.is_empty() && done.len() < all.len());
        for s in snap.sessions.iter().filter(|s| done.contains(&s.session_id)) { assert!(crate::home_layout::status_of(s) == crate::home_layout::Status::Done && can_send(s)); }
        assert_eq!(clearable(&snap, &done[..1]), done[..1], "only what the page listed");
        assert!(clearable(&snap, &[]).is_empty() && clearable(&snap, &["nope".into()]).is_empty());
        snap.stopped_early.insert(done[0].clone());
        assert!(!clearable(&snap, &all).contains(&done[0]), "a chat that stopped early stays");
    }
}
