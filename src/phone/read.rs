// Phone view: GET JSON builders (state, feed, search, prompts, console, history, alerts).
use super::*;

/// The phone's own search handle; the index thread starts on the first search (read-only on the transcripts).
pub(super) fn searcher() -> &'static crate::search::Search { static S: std::sync::OnceLock<crate::search::Search> = std::sync::OnceLock::new(); S.get_or_init(crate::search::Search::start) }

/// Full-text hits for `text`, asked of the index thread and polled briefly for the answer.
pub(super) fn search_json(text: &str) -> Value {
    let text = text.trim().to_string();
    if text.chars().count() < 2 { return json!({ "query": text, "ready": true, "hits": [] }); }
    let s = searcher();
    s.query(&text);
    let until = Instant::now() + Duration::from_millis(1500);
    let mut r = s.results();
    while r.query != text && Instant::now() < until { std::thread::sleep(Duration::from_millis(40)); r = s.results(); }
    let hits: Vec<Value> = if r.query == text { r.hits.iter().take(60).map(|h| json!({ "id": h.chat_id, "project": h.project, "snippet": h.snippet, "time": h.time })).collect() } else { vec![] };
    json!({ "query": text, "ready": r.ready && r.query == text, "hits": hits })
}

/// Saved prompts for a chat's project (`id`) or a dashboard project folder (`project`); None when neither is known.
pub(super) fn prompts_json(b: &Backend, id: Option<&str>, project: Option<&str>) -> Option<Value> {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(crate::prompts::init);
    let snap = b.snapshot.read().unwrap().clone();
    let key = if let Some(id) = id {
        let id = resolve(b, id)?;
        let s = snap.sessions.iter().find(|s| s.session_id == id)?;
        crate::backend::project_key(&snap.projects, &s.cwd)
    } else {
        let p = project?;
        Some(snap.projects.iter().find(|x| norm_path(&x.path) == norm_path(p))?.path.clone())
    };
    let list: Vec<Value> = crate::prompts::get(key.as_deref().unwrap_or("")).iter().take(40).map(|p| json!({ "label": p.label, "text": p.text })).collect();
    Some(json!({ "prompts": list }))
}
pub(super) fn level_str(l: Level) -> &'static str { match l { Level::You => "you", Level::Busy => "busy", Level::Ready => "done", Level::Done => "closed", Level::Failed => "failed" } }

/// The home tree's word for a chat (`home_layout::status_of`), so the phone sorts and colours chats like the PC.
pub(super) fn status_str(s: &crate::backend::SessionView) -> &'static str {
    use crate::home_layout::Status as S;
    match crate::home_layout::status_of(s) { S::Need => "need", S::Work => "work", S::Wait => "wait", S::Done | S::Planned => "done" }
}
/// What a live chat waits on, as the PC writes it on its row ("needs a decision · which layout"); None when it waits on nothing.
pub(super) fn wait_json(s: &crate::backend::SessionView) -> Value {
    use crate::backend::Wait as W;
    if !s.live { return Value::Null; }
    let kind = match &s.wait { W::None => return Value::Null, W::Ok => "ok", W::Reply(_) => "reply", W::Decision(_) => "decision", W::On(_) => "on" };
    json!({ "kind": kind, "line": cut(&s.wait.line(), 200) })
}

/// A chat's board step as the phone shows it: "7.2 (Quick replies 2/5)", or the written ref alone ("124") when the step has no feature or its
/// board isn't found (a worktree chat outside the project folder; ids from 1000 up are always feature*1000 + n).
pub(super) fn board_step_text(snap: &crate::backend::Snapshot, cwd: &str, id: u32) -> String {
    let bd = crate::backend::project_key(&snap.projects, cwd).and_then(|k| snap.boards.iter().find(|(p, _)| norm_path(p) == norm_path(&k)).map(|(_, bd)| bd.clone()));
    match bd {
        Some(bd) if bd.feature_of(id).is_some() && bd.step(id).is_some() => format!("{} ({})", bd.step_ref(id), bd.step_label(id)),
        Some(bd) => bd.step_ref(id),
        None if id >= 1000 => format!("{}.{}", id / 1000, id % 1000),
        None => id.to_string(),
    }
}

/// The demo board the page shows on made-up projects instead of the real ones: set by `--phone-selftest` alone, once its checks are through.
pub(super) static DEMO_BOARD: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub(super) fn state_json(b: &Backend) -> Value {
    let mut snap = b.snapshot.read().unwrap().clone();
    if let Some(d) = DEMO_BOARD.get() { crate::ui::demo_phone_board(Arc::make_mut(&mut snap), d); }
    let project = |cwd: &str| snap.projects.iter().find(|p| norm_path(&p.path) == norm_path(cwd)).map(|p| p.name.clone()).unwrap_or_else(|| basename(cwd));
    // Finished chats not looked at on the PC yet (its green dot; read only, the PC's own file).
    let seen = crate::seen::Seen::peek();
    let closed = crate::ui::phone_view::closed_boards();
    let sessions: Vec<Value> = snap.sessions.iter().map(|s| json!({
        "spend": crate::util::chat_spend(s.cost_usd, s.tokens_total), "unseen": seen.as_ref().is_some_and(|x| x.is_new(s)),
        "id": s.session_id, "name": s.name, "project": project(&s.cwd), "level": level_str(s.level), "label": s.label,
        "activity": s.last_activity, "ts": s.last_ts.max(s.started_at), "start": s.started_at, "live": s.live, "kind": s.kind,
        "model": s.model.as_deref().map(pretty_model), "agents": s.agents_running,
        "canSend": can_send(s), "remote": if can_send(s) { None } else { s.remote_url.clone() },
        "ctx": s.context_pct, "branch": s.branch, "boardStep": s.board_step.filter(|_| !s.board_gone), "boardRef": s.board_step.filter(|_| !s.board_gone).map(|n| board_step_text(&snap, &s.cwd, n)),
        "topic": snap.chat_topics.get(&s.session_id), "lastAction": snap.last_action.get(&s.session_id),
        "ppath": crate::backend::project_key(&snap.projects, &s.cwd), "ours": s.is_our_chat, "stopped": snap.stopped_early.contains(&s.session_id),
        "ask": if s.level == Level::You { ask_json(b, &s.session_id) } else { Value::Null },
        "status": status_str(s), "wait": wait_json(s), "credit": s.credit, "uncommitted": snap.uncommitted.get(&s.session_id),
    })).collect();
    let lim = |l: &Option<crate::usage::Limit>| l.as_ref().map(|l| json!({ "pct": l.pct, "resets": l.resets_at, "stale": l.stale }));
    let win = |w: &crate::usage::Window| json!({ "in": w.input, "out": w.output, "cache": w.cache_read + w.cache_write, "req": w.requests });
    let usage = json!({ "five": lim(&snap.limits.five_hour), "week": lim(&snap.limits.seven_day), "fable": lim(&snap.limits.fable),
        "h5": win(&snap.usage.last5h), "today": win(&snap.usage.today), "d7": win(&snap.usage.last7d),
        "hourly": snap.usage.hourly });
    // Boards: only projects the dashboard lists. `state` is the same word the PC board shows.
    let mut boards: Vec<Value> = Vec::new();
    let today = crate::board::local_today();
    for p in &snap.projects {
        let Some((key, bd)) = snap.boards.iter().find(|(k, _)| norm_path(k) == norm_path(&p.path)) else { continue };
        let tasks = snap.board_tasks.get(key);
        let checks = snap.board_auto.checks.get(key);
        let step_tokens = snap.tokens.by_step.get(key);
        let stages: Vec<Value> = bd.stages.iter().enumerate().map(|(i, st)| json!({ "title": st.title, "locked": bd.stage_locked(i), "done": bd.stage_done(i), "feature": st.feature, "featureTitle": st.feature.and_then(|f| bd.features.iter().find(|x| x.num == f)).map(|f| f.title.clone()),
            "steps": st.steps.iter().filter_map(|id| bd.step(*id)).map(|s| { let t = tasks.and_then(|t| t.get(&s.id));
                json!({ "unverified": snap.board_unverified.get(key).and_then(|m| m.get(&s.id)).map(|w| cut(w, 300)), "check": checks.and_then(|c| c.get(&s.id)).map(check_json), "hasCheck": bd.check_for(s.id).is_some(), "worktree": s.worktree.then(|| { let (m, f) = crate::ui::worktree_merge(s, checks.and_then(|c| c.get(&s.id))); json!({ "branch": crate::worktree::branch_name(s.id), "merge": m, "files": f }) }), "tokens": step_tokens.and_then(|m| m.get(&s.id)).map(tokens_json), "id": s.id, "ref": bd.step_ref(s.id), "label": bd.step_label(s.id), "title": s.title, "body": cut(&s.body, 1200), "status": match s.status { crate::board::Status::Todo => "todo", crate::board::Status::Working => "working", crate::board::Status::Done => "done" },
                    "state": format!("{:?}", t.map(|t| crate::board::shown_state(t, checks.and_then(|c| c.get(&s.id)))).unwrap_or(crate::board::TaskState::Ready)).to_lowercase(), "needsOk": bd.needs_ok(s.id, today), "pending": t.is_some_and(|t| { let c = checks.and_then(|c| c.get(&s.id)); crate::board::waits_on_dashboard(crate::board::shown_state(t, c), Some(s), c) }), "mergeWaits": crate::board::merge_waits(Some(s), checks.and_then(|c| c.get(&s.id))).then_some(crate::ui::MERGE_SAYS), "session": t.and_then(|t| t.session.clone()), "area": s.area, "agent": s.agent, "startsOn": bd.held_until(s.id, today).map(|d| crate::board::date_text(d, today)), "needs": bd.open_needs(s.id), "needRefs": bd.open_needs(s.id).iter().map(|y| bd.step_ref(*y)).collect::<Vec<_>>(),
                    "waits": bd.waits_list(s.id, |y| bd.is_working(y)).iter().map(|(y, f)| match f { Some(f) => format!("{}: {f}", bd.step_ref(*y)), None => bd.step_ref(*y) }).collect::<Vec<_>>().join(", ") }) }).collect::<Vec<_>>() })).collect();
        boards.push(json!({ "project": p.name, "path": p.path, "intro": cut(&bd.intro, 400), "done": bd.done(), "total": bd.steps.len(), "stages": stages, "bad": bd.errors.first(),
            "view": crate::ui::phone_view::board(&snap, p, bd), "closed": closed.contains(&p.path), "auto": snap.board_auto.on.contains(key), "shared": bd.shared_checks, "trustWaits": snap.board_auto.trust_waits.get(key).map(|w| w.iter().map(|(id, f)| (*id, f.as_ref().map(crate::ui::wait_says))).collect::<std::collections::BTreeMap<_, _>>()), "fixHolds": snap.board_auto.fix_holds.get(key), "fixHoldRefs": snap.board_auto.fix_holds.get(key).map(|h| h.iter().map(|y| bd.step_ref(*y)).collect::<Vec<_>>()), "runs": snap.board_auto.runs_in(key).map(|r| json!({ "steps": r.steps, "stepRefs": r.steps.iter().map(|y| bd.step_ref(*y)).collect::<Vec<_>>(), "started": r.started, "usual": r.usual, "limit": r.limit, "overdue": r.overdue })).collect::<Vec<_>>(), "current": bd.current_stage(), "serial": bd.serial_open().is_some(),
            "held": snap.board_auto.held.get(key).cloned().unwrap_or_default(), "heldAt": snap.board_auto.held.get(key).map(|h| h.iter().filter_map(|id| Some((id.to_string(), json!(snap.board_auto.starts_at(key, *id)?)))).collect::<serde_json::Map<String, Value>>()).unwrap_or_default(),
            "areaTokens": snap.tokens.by_area.get(key).map(|m| m.iter().map(|(a, w)| (a.clone(), tokens_json(w))).collect::<serde_json::Map<String, Value>>()).unwrap_or_default() }));
    }
    // Windows is low on memory: how much is left, in words.
    let low_mem = snap.board_auto.low_mem.map(|l| l.words());
    let pause = snap.board_auto.pause.map(|p| json!({ "pct": p.pct, "weekly": p.weekly, "until": p.until }));
    // The git line of the home tree: counts only (file lists stay on the PC).
    let projects: Vec<Value> = snap.projects.iter().map(|p| json!({ "name": p.name, "path": p.path, "used": snap.project_used.get(&p.path),
        "git": snap.git.iter().find(|(k, g)| !g.ask && norm_path(k) == norm_path(&p.path)).map(|(_, g)| json!({ "branch": g.branch, "upstream": g.upstream, "gone": g.gone, "ahead": g.ahead, "behind": g.behind, "changed": g.files.len(), "conflicts": g.conflicts })) })).collect();
    // Boards that an error in their file stops, also one that couldn't be read at all (it isn't in `boards`).
    let broken: Vec<Value> = snap.projects.iter().filter_map(|p| Some(json!({ "project": p.name, "path": p.path, "error": snap.board_auto.broken.get(&p.path)? }))).collect();
    let modes: Vec<Value> = MODES.iter().map(|(v, l)| json!({ "v": v, "l": l })).collect();
    let models: Vec<Value> = crate::models::list().into_iter().map(|(v, l)| json!({ "v": v, "l": l })).collect();
    let efforts: Vec<Value> = EFFORTS.iter().map(|(v, l)| json!({ "v": v, "l": l })).collect();
    // Links, topic tree, plan parts and shell commands (read only): the same data the PC's new home view shows.
    let links: Vec<Value> = snap.links.iter().map(|l| json!({ "a": l.a, "b": l.b, "budget": l.budget, "max": l.max_budget, "queued": l.queued })).collect();
    let topics = serde_json::to_value(&snap.topics.projects).unwrap_or(Value::Null);
    let plans = serde_json::to_value(&snap.plans.projects).unwrap_or(Value::Null);
    let console: serde_json::Map<String, Value> = snap.console.iter().map(|(id, v)| (id.clone(), Value::Array(v.iter().rev().take(1).map(|e| console_json(e, 160, 160)).collect()))).collect();
    // The PC's Home page: the same lists by the same rules.
    let unseen = seen.as_ref().map(|x| x.unseen(&snap.sessions)).unwrap_or_default();
    let home = crate::ui::phone_view::home(&snap, &crate::home_inspector::home_page(&snap, &std::collections::HashMap::new(), &unseen, &closed, now_ms()));
    json!({ "ready": snap.ready, "home": home, "sessions": sessions, "projects": projects, "modes": modes, "models": models, "usage": usage, "boards": boards, "pause": pause, "stuck": b.stuck_note(), "broken": broken, "lowMem": low_mem, "now": now_ms(),
        "links": links, "topics": topics, "plans": plans, "console": console, "efforts": efforts })
}

pub(super) fn tokens_json(w: &crate::history::Tokens) -> Value { json!({ "in": w.input, "out": w.output, "cache": w.cache_read + w.cache_write, "req": w.requests }) }

/// A step's check for the board card: phase word, attempt, and the last result (its output tail, cut short).
pub(super) fn check_json(c: &crate::board::StepCheck) -> Value {
    use crate::board::CheckPhase as P;
    let (phase, why) = match &c.phase { P::Running => ("running", None), P::Queued => ("queued", None), P::Reviewing => ("reviewing", None), P::Fixing if c.result.as_ref().is_some_and(|r| r.passed()) => ("asked", None), P::Fixing if c.runs_again() => ("again", None), P::Fixing => ("fixing", None), P::Retrying if c.attempt.resumes > 0 => ("resumed", None), P::Retrying => ("retrying", None), P::Waiting => ("waiting", None), P::Passed => ("passed", None), P::Paused(w) => ("paused", Some(w.clone())) };
    let result = c.result.as_ref().map(|r| {
        let t = r.tail.trim_end(); let n = t.chars().count();
        let tail: String = if n > 3000 { t.chars().skip(n - 3000).collect() } else { t.to_string() };
        let outcome = match &r.outcome { crate::gate::Outcome::Exited(_) => "exited", crate::gate::Outcome::TimedOut => "timeout", crate::gate::Outcome::NotStarted(_) => "notstarted" };
        json!({ "outcome": outcome, "code": r.code(), "passed": r.passed(), "tail": tail, "files": r.files.iter().take(12).collect::<Vec<_>>() })
    });
    json!({ "phase": phase, "why": why, "effort": c.attempt.effort, "model": c.attempt.model, "fixes": c.attempt.fixes, "retries": c.retries, "command": cut(&c.command, 300), "result": result })
}

/// Settings of the ntfy phone alerts (`notify.rs`) for the phone's own settings sheet.
pub(super) fn alerts_json() -> Value { let s = crate::notify::load(); json!({ "enabled": s.enabled, "url": s.url, "showNames": s.show_names, "boards": s.boards }) }

/// What a chat is waiting for, for the answer buttons on its row: its first pending request (None = it isn't one of our chats, or nothing pending).
pub(super) fn ask_json(b: &Backend, id: &str) -> Value {
    let Some(c) = b.chats.get(id) else { return Value::Null };
    let g = c.lock().unwrap();
    let Some(p) = g.pending.first() else { return Value::Null };
    json!({ "request": p.request_id, "tool": p.tool, "question": p.tool == "AskUserQuestion", "summary": ask_text(p), "description": p.description, "more": g.pending.len().saturating_sub(1) })
}

/// The row's words for a request. The page offers Allow there only when they fit in full, so they must name the target (path, host) too.
fn ask_text(p: &crate::chat::Pending) -> String { crate::util::ask_text(&p.tool, &p.input, &p.summary) }

/// Saved token history for the Usage tab (24 hourly, 7 + 30 daily, 12 monthly bars).
pub(super) fn history_json(b: &Backend) -> Value {
    let snap = b.snapshot.read().unwrap().clone();
    let h = &snap.history;
    let bars = |v: &[crate::history::Bar]| v.iter().map(|x| json!({ "l": x.label, "t": x.tip, "out": x.w.output, "in": x.w.input, "cache": x.w.cache_read + x.w.cache_write, "req": x.w.requests })).collect::<Vec<_>>();
    let hour: Vec<Value> = snap.usage.last_hour.iter().map(|w| json!({ "out": w.output, "in": w.input, "cache": w.cache_read + w.cache_write, "req": w.requests })).collect();
    json!({ "split": crate::ui::phone_view::usage(&snap), "loaded": h.loaded, "since": h.since, "hour": hour, "h24": bars(&h.hours24), "d7": bars(&h.days7), "d30": bars(&h.days30), "m12": bars(&h.months12) })
}

/// A chat's shell commands with their output tails (the Console tab), newest last.
pub(super) fn console_full_json(b: &Backend, id: &str) -> Option<Value> {
    let id = resolve(b, id)?;
    let snap = b.snapshot.read().unwrap().clone();
    let list: Vec<Value> = snap.console.get(&id).map(|v| v.iter().rev().take(30).rev().map(|e| console_json(e, 1500, 4000)).collect()).unwrap_or_default();
    Some(json!({ "id": id, "entries": list }))
}

/// The chat's Code tab (`code_view` on the PC): every file it wrote or edited, newest first, and the edits of `file` (a path from that list,
/// or the newest file when None) with their diff lines, cut at `CODE_LINES` so a huge Write can't stall the phone.
pub(super) fn code_json(b: &Backend, id: &str, file: Option<&str>) -> Option<Value> {
    const CODE_LINES: usize = 1500;
    let id = resolve(b, id)?;
    let snap = b.snapshot.read().unwrap().clone();
    let cwd = snap.sessions.iter().find(|s| s.session_id == id).map(|s| s.cwd.clone()).unwrap_or_default();
    let edits: &[crate::code::Edit] = snap.code.get(&id).map_or(&[][..], |e| &e[..]);
    let files = crate::code::files(edits);
    let key = |p: &str| p.replace('\\', "/").to_lowercase();
    let pick = file.and_then(|f| files.iter().find(|x| key(&x.path) == key(f))).or(files.first());
    let list: Vec<Value> = files.iter().take(200).map(|f| json!({ "path": f.path, "short": crate::code::short_path(&f.path, &cwd), "added": f.added, "removed": f.removed, "edits": f.edits.len(), "running": f.running, "failed": f.failed, "last": f.last })).collect();
    let mut left = CODE_LINES;
    let shown: Vec<Value> = pick.map(|f| f.edits.iter().rev().filter_map(|i| edits.get(*i)).map(|e| {
        let (a, r) = e.counts();
        let hunks: Vec<Value> = e.hunks.iter().map(|h| { let n = h.lines.len().min(left); left -= n; json!({ "old": h.old_start, "new": h.new_start, "lines": h.lines[..n].iter().map(|l| cut(l, 400)).collect::<Vec<_>>(), "more": h.lines.len() - n }) }).collect();
        json!({ "tool": e.tool, "created": e.created, "state": match e.state { crate::code::State::Running => "running", crate::code::State::Done => "done", crate::code::State::Failed => "failed" },
            "error": cut(&e.error, 300), "added": a, "removed": r, "secs": e.secs(), "ts": e.ts_start, "cut": e.cut, "hunks": hunks })
    }).collect()).unwrap_or_default();
    Some(json!({ "id": id, "files": list, "file": pick.map(|f| f.path.clone()), "edits": shown, "key": format!("{}.{}.{}", edits.len(), edits.iter().filter(|e| e.state == crate::code::State::Running).count(),crate::code::sig(edits)) }))
}

pub(super) fn console_json(e: &crate::console::Entry, cmd: usize, tail: usize) -> Value {
    use crate::console::State;
    let (state, code) = match e.state { State::Running => ("running", None), State::Exited(c) => ("exited", Some(c)), State::Failed(c) => ("failed", c), State::Killed => ("killed", None) };
    let t = e.output_tail.trim_end();
    // The END of the output is what matters (the error, the last line), so cut from the front.
    let tail_cut: String = { let n = t.chars().count(); if n > tail { t.chars().skip(n - tail).collect() } else { t.to_string() } };
    json!({ "command": cut(&e.command, cmd), "description": cut(&e.description, 200), "state": state, "code": code, "background": e.background, "live": e.live, "tail": tail_cut })
}


pub(super) fn pending_json(p: &crate::chat::Pending) -> Value {
    // The same words as the PC's card, the command whole: a cut would hide the end of what Allow runs.
    let (main, detail) = perm_text(&p.tool, &p.input, &p.summary);
    let questions = if p.tool == "AskUserQuestion" { p.input["questions"].clone() } else { Value::Null };
    json!({ "id": p.request_id, "tool": p.tool, "summary": main, "detail": detail, "description": p.description,
        "canAlways": p.suggestions.is_some(), "questions": questions })
}

pub(super) fn chat_name(b: &Backend, id: &str) -> Option<String> { b.chats.get(id).and_then(|c| c.lock().unwrap().name.clone()) }

/// `since`: the feed's key the page has, then `_` and the key of the pictures it has (`pics_key`); either may be empty.
pub(super) fn feed_json(b: &Backend, id: &str, since: &str) -> Option<Value> {
    let (since, has_pics) = since.split_once('_').unwrap_or((since, ""));
    let id = resolve(b, id)?;
    let snap = b.snapshot.read().unwrap().clone();
    let sv = snap.sessions.iter().find(|s| s.session_id == id);
    let (sum, chat): (_, Option<PhoneChat>) = b.phone_feed(&id);
    let level = match (&chat, sv) {
        (Some(c), _) if !c.pending.is_empty() => Level::You,
        (Some(c), _) if c.busy => Level::Busy,
        (_, Some(sv)) => sv.level,
        _ => Level::Busy, // a brand-new chat that isn't in the snapshot yet
    };
    let name = sv.map(|s| s.name.clone()).or_else(|| chat_name(b, &id)).unwrap_or_else(|| "New chat".into());
    let send_ok = sv.is_none_or(can_send);
    let head = json!({ "id": id, "name": name, "level": level_str(level), "label": sv.map(|s| s.label.clone()).unwrap_or_default(),
        "live": sv.is_some_and(|s| s.live) || chat.as_ref().is_some_and(|c| c.alive),
        "model": sv.and_then(|s| s.model.as_deref()).map(pretty_model), "agents": sv.map_or(0, |s| s.agents_running),
        "project": sv.map(|s| basename(&s.cwd)), "canSend": send_ok, "remote": if send_ok { None } else { sv.and_then(|s| s.remote_url.clone()) },
        "busy": chat.as_ref().is_some_and(|c| c.busy), "queued": chat.as_ref().map_or(0, |c| c.queued),
        "ctx": sv.and_then(|s| s.context_pct), "branch": sv.and_then(|s| s.branch.clone()), "ours": chat.is_some() || sv.is_some_and(|s| s.is_our_chat),
        "savedModel": sv.and_then(|s| s.saved_model.clone()), "effort": sv.and_then(|s| s.saved_effort.clone()),
        "ppath": sv.and_then(|s| crate::backend::project_key(&snap.projects, &s.cwd)), "topic": snap.chat_topics.get(&id), "spend": sv.and_then(|s| crate::util::chat_spend(s.cost_usd, s.tokens_total)),
        "stopped": snap.stopped_early.contains(&id), "boardStep": sv.and_then(|s| s.board_step.filter(|_| !s.board_gone)), "boardRef": sv.and_then(|s| s.board_step.filter(|_| !s.board_gone).map(|n| board_step_text(&snap, &s.cwd, n))),
        "changes": snap.changes.get(&id).map(|c| json!({ "touched": c.touched.iter().take(60).collect::<Vec<_>>(), "more": c.touched.len().saturating_sub(60), "outOfScope": c.out_of_scope.iter().take(60).collect::<Vec<_>>() })),
        "mode": chat.as_ref().map(|c| c.mode.clone()), "error": chat.as_ref().and_then(|c| c.error.clone()),
        // The PC's Activity tab: the same facts, in the same order; plus the row's status and what it waits on.
        "status": sv.map_or("work", status_str), "wait": sv.map_or(Value::Null, wait_json), "credit": sv.is_some_and(|s| s.credit),
        "facts": sv.map(|s| s.recap.iter().map(|r| json!(["Last turn", cut(r, 480)])).chain(crate::home_inspector::facts(s, s.level == Level::Failed || snap.stopped_early.contains(&id), now_ms()).into_iter().map(|(k, v)| json!([k, cut(&v, 300)]))).collect::<Vec<_>>()),
        "lastAction": snap.last_action.get(&id).filter(|a| !a.is_empty()).cloned().or_else(|| sv.and_then(|s| s.last_activity.clone())).map(|a| cut(&a, 300)),
        "cmds": snap.console.get(&id).map_or(0, |v| v.len()),
        // The open chat's header facts right of the tabs, as `ui/chat_view.rs` writes them ("7m · 23 cmds · 8 files · 21k out").
        "headLine": sv.map(|s| {
            let st = b.phone_stats(&id);
            let plus = if st.partial { "+" } else { "" };
            let start = if s.started_at > 0.0 { s.started_at } else { st.first_ts };
            let end = if chat.as_ref().is_some_and(|c| c.busy) || s.level == Level::Busy { now_ms() } else { s.last_ts.max(start) };
            let mut v = Vec::new();
            if start > 0.0 { v.push(crate::ui::chat_view::fmt_dur((end - start) / 1000.0)); }
            if st.commands > 0 { v.push(format!("{}{plus} cmds", st.commands)); }
            if st.files_changed > 0 { v.push(format!("{}{plus} files", st.files_changed)); }
            crate::home_inspector::join_facts(&v)
        }),
        "subagents": (if sv.is_some_and(|s| s.live) { b.phone_subagents(&id, true) } else { Vec::new() }).iter().take(30).map(|a| json!({ "what": cut(&a.description, 160), "state": a.state, "model": a.model.as_deref().map(pretty_model), "doing": a.last_activity.as_deref().map(|t| cut(t, 160)), "type": a.agent_type })).collect::<Vec<_>>() });
    let pend: Vec<Value> = chat.as_ref().map(|c| c.pending.iter().map(pending_json).collect()).unwrap_or_default();
    let pend_ids = chat.as_ref().map(|c| c.pending.iter().map(|p| p.request_id.as_str()).collect::<Vec<_>>().join(",")).unwrap_or_default();
    let (mtime, n) = sum.as_ref().map_or((0, 0), |s| (s.mtime as u64, s.feed.len()));
    let asides = chat.as_ref().map_or(&[][..], |c| c.asides.as_slice());
    // As in the PC's chat view: a turn that asks for permission is still under way.
    let under_way = crate::ui::chat_view::turn_running(chat.as_ref().map(|c| c.busy), sv.map(|s| (s.live, s.level))) || !pend.is_empty() || sv.is_some_and(|s| s.wait == crate::backend::Wait::Ok);
    let sent: Vec<crate::attach::Sent> = b.pics.lock().unwrap().get(&id).cloned().map(|s| s.lock().unwrap().clone()).unwrap_or_default();
    // Everything the page shows is in the key, so a replaced prompt or a level change is never skipped as "same".
    let key = feed_key(&(format!("{mtime}.{n}.{}.{level:?}", aside_sig(asides))
        + &format!(".{}.{}.{}.{pend_ids}.{}.{}.{}", head["queued"], head["busy"], head["error"].as_str().map_or(0, |e| e.len()), head["mode"].as_str().unwrap_or("-"), head["savedModel"].as_str().unwrap_or("-"), head["ctx"].as_f64().map_or(0, |c| c as u64))
        + &format!(".{}.{}.{}.{}", head["effort"].as_str().unwrap_or("-"), head["topic"].as_str().unwrap_or("-"), head["changes"]["touched"].as_array().map_or(0, |a| a.len()), head["changes"]["outOfScope"].as_array().map_or(0, |a| a.len()))
        + &format!(".{}", crate::ui::phone_view::feed_sig(&snap, &id, under_way))
        + &format!(".{}", sent_sig(&sent))));
    if !since.is_empty() && since == key { return Some(json!({ "head": head, "key": key, "same": true })); }
    let feed = feed_with(sum.as_ref().map_or(&[][..], |s| s.feed.as_slice()), asides);
    let extra = crate::ui::phone_view::feed(&snap, &id, &feed, &b.phone_stats(&id), under_way, chat.as_ref().map_or(&Default::default(), |c| &c.tool_secs));
    let pics = Backend::pics_in(&feed, &sent);
    let mut v = json!({ "head": head, "key": key, "items": feed_items(&feed, &pics), "extra": extra, "pend": pend });
    // The pictures themselves only when the page has other ones: a feed is asked for again at every step of a turn.
    let pk = pics_key(&pics);
    if pk != has_pics { v["pics"] = pics_json(&pics); v["picsKey"] = json!(pk); }
    Some(v)
}

type Pics = HashMap<usize, Vec<crate::attach::Thumb>>;

/// The messages sent with pictures, for the feed key: one's pictures can come in after its line is shown.
fn sent_sig(sent: &[crate::attach::Sent]) -> String { sent.iter().flat_map(|s| &s.thumbs).map(|t| t.uid.to_string()).collect::<Vec<_>>().join(",") }

/// Which pictures a feed shows; "" = none. Their numbers start again with the app, so its start is in it.
fn pics_key(pics: &Pics) -> String {
    static START: std::sync::LazyLock<u64> = std::sync::LazyLock::new(|| now_ms() as u64);
    if pics.is_empty() { return String::new(); }
    let mut ids: Vec<u64> = pics.values().flatten().map(|t| t.uid).collect();
    ids.sort_unstable();
    feed_key(&format!("{}.{ids:?}", *START))
}

/// The pictures by their number, as `data:` addresses.
fn pics_json(pics: &Pics) -> Value {
    use base64::Engine;
    let png = |c: &eframe::egui::ColorImage| {
        let px: Vec<u8> = c.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
        let mut out = Vec::new();
        image::RgbaImage::from_raw(c.size[0] as u32, c.size[1] as u32, px)?.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
        Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&out)))
    };
    Value::Object(pics.values().flatten().filter_map(|t| Some((t.uid.to_string(), json!(png(&t.img)?)))).collect())
}

/// What of a chat's asides the feed shows (each one, and whether and how long its reply is), for the feed key.
fn aside_sig(asides: &[crate::chat::Aside]) -> String {
    asides.iter().map(|a| format!("{}:{}", a.id, a.reply.as_ref().map_or(0, |r| r.0.len() + 1))).collect::<Vec<_>>().join(",")
}

/// The feed the page shows: the transcript plus the messages sent into the running turn and their quick side replies,
/// placed like the PC's (`Backend::with_asides`): the reply is Claude's line right under your message.
fn feed_with(feed: &[crate::transcript::FeedItem], asides: &[crate::chat::Aside]) -> Vec<crate::transcript::FeedItem> {
    let mut feed = feed.to_vec();
    Backend::with_asides(&mut feed, asides);
    feed
}
/// `pics`: a message's small pictures by its index (`Backend::pics_in`). It gets their numbers (`pics`) and its words without the note on them (`w`).
fn feed_items(feed: &[crate::transcript::FeedItem], pics: &Pics) -> Vec<Value> {
    feed.iter().enumerate().map(|(i, f)| {
        let mut v = json!({
            "k": match f.kind { FeedKind::User => "user", FeedKind::Claude => "claude", FeedKind::Tool => "tool" },
            "t": f.text, "ts": f.ts, "done": f.done,
        });
        if let Some(p) = pics.get(&i) { v["pics"] = p.iter().map(|t| t.uid).collect(); v["w"] = json!(crate::attach::split_tag(&f.text).1); }
        v
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Aside, AsideState};
    use crate::transcript::FeedItem;

    #[test]
    fn permission_card_and_row_name_the_target() {
        let p = |tool: &str, input: Value| crate::chat::Pending { request_id: "r".into(), tool: tool.into(), summary: describe_tool(tool, &input), input, description: None, suggestions: None };
        let write = p("mcp__fs__write_file", json!({ "content": "x".repeat(4000), "path": "C:/secret/key.txt" }));
        let run = p("mcp__ssh__run", json!({ "command": "reboot", "host": "nas" }));
        let v = pending_json(&write);
        assert_eq!(v["summary"], "write_file");
        assert!(v["detail"].as_str().unwrap_or("").starts_with("path: C:/secret/key.txt\ncontent: xxx"), "{v}");
        let v = pending_json(&run);
        assert_eq!((v["summary"].as_str(), v["detail"].as_str()), (Some("reboot"), Some("host: nas")));
        let long = format!("echo {} && rm x", "a".repeat(3000));
        let v = pending_json(&p("Bash", json!({ "command": long })));
        assert_eq!((v["summary"].as_str(), v["detail"].as_str()), (Some(long.as_str()), Some("")), "the command arrives whole, once");
        assert!(ask_text(&write).starts_with("write_file\npath: C:/secret/key.txt\n"));
        assert_eq!(ask_text(&write).chars().count(), 301, "cut: the page offers no Allow on the row");
        assert_eq!(ask_text(&run), "reboot\nhost: nas");
        assert_eq!(ask_text(&p("Edit", json!({ "file_path": "a.rs", "new_string": "b" }))), "Edit: a.rs");
    }
    #[test]
    fn check_told_to_carry_on_has_its_own_word() {
        use crate::{board::{CheckPhase as P, StepCheck}, gate::{Attempt, CheckResult, Outcome}};
        let word = |phase, resumes, code: Option<i32>| check_json(&StepCheck { phase, attempt: Attempt { resumes, ..Attempt::new(None, None) }, retries: 0, command: "cargo test".into(),
            result: code.map(|c| CheckResult { outcome: Outcome::Exited(c), tail: String::new(), files: vec![] }), at: 0.0 })["phase"].as_str().unwrap_or("").to_string();
        assert_eq!(word(P::Retrying, 1, None), "resumed");
        assert_eq!(word(P::Retrying, 1, Some(101)), "resumed", "an older failed run doesn't change it");
        assert_eq!(word(P::Retrying, 0, Some(101)), "retrying");
        assert_eq!((word(P::Fixing, 1, Some(101)), word(P::Fixing, 0, Some(0))), ("fixing".into(), "asked".into()));
        assert_eq!(word(P::Fixing, 0, None), "again", "its result was dropped: nothing failed");
    }
    #[test]
    fn side_reply_shows_under_its_message_and_moves_the_key() {
        let it = |kind, text: &str, ts| FeedItem { kind, text: text.into(), ts, tool_id: None, done: true };
        let feed = vec![it(FeedKind::User, "run the tests", 1000.0), it(FeedKind::Tool, "Bash: cargo test", 2000.0), it(FeedKind::Tool, "Read: x.rs", 9000.0)];
        let mut a = Aside { id: 1, uuid: "u1".into(), text: "how's it going?".into(), ts: 3000.0, state: AsideState::Asking, reply: None };
        let asking = aside_sig(std::slice::from_ref(&a));
        let items = feed_items(&feed_with(&feed, std::slice::from_ref(&a)), &Pics::new());
        let ks: Vec<&str> = items.iter().map(|v| v["k"].as_str().unwrap_or("")).collect();
        assert_eq!(ks, ["user", "tool", "user", "tool"], "the message shows at once, in time order");
        assert_eq!(items[2]["t"], "how's it going?");
        a.state = AsideState::Done; a.reply = Some(("Going well, running the tests.".into(), 4000.0));
        assert_ne!(aside_sig(std::slice::from_ref(&a)), asking, "a reply coming in changes the feed key");
        let items = feed_items(&feed_with(&feed, std::slice::from_ref(&a)), &Pics::new());
        let ks: Vec<&str> = items.iter().map(|v| v["k"].as_str().unwrap_or("")).collect();
        assert_eq!(ks, ["user", "tool", "user", "claude", "tool"], "the reply is Claude's line right under the message");
        assert_eq!(items[3]["t"], "Going well, running the tests.");
        assert_eq!(aside_sig(&[]), "", "no asides: the key part is empty");
    }
    #[test]
    fn a_message_carries_its_small_pictures() {
        use crate::attach::{from_bytes, test_png, Sent};
        use base64::Engine;
        let it = |kind, text: &str, ts| FeedItem { kind, text: text.into(), ts, tool_id: None, done: false };
        let mine = |id: &str, text: &str, ts| FeedItem { tool_id: Some(id.into()), ..it(FeedKind::User, text, ts) };
        let sent = |id: &str, c: u8| Sent { key: c as u64, id: Some(id.into()), thumbs: vec![from_bytes(&test_png([c, 0, 0]), "a.png").unwrap().small()] };
        let show = Backend::pics_in;
        let all = [sent("a", 1), sent("b", 2), sent("c", 3)];
        let feed = [mine("a", "[image attached]\n\nlook at this", 100_100.0), it(FeedKind::Claude, "A cat.", 150_000.0), mine("b", "[image attached]", 200_100.0), mine("c", "[image attached]", 300_100.0)];
        let pics = show(&feed, &all);
        let items = feed_items(&feed, &pics);
        let uid = |i: usize| all[i].thumbs[0].uid;
        assert_eq!((&items[0]["pics"], &items[0]["w"]), (&json!([uid(0)]), &json!("look at this")));
        assert_eq!((&items[2]["pics"], &items[2]["w"], &items[3]["pics"]), (&json!([uid(1)]), &json!(""), &json!([uid(2)])));
        assert!(items[1].get("pics").is_none());
        // The picture itself, as the page draws it.
        let v = pics_json(&pics);
        assert_eq!(v.as_object().map(|o| o.len()), Some(3));
        let url = v[uid(1).to_string()].as_str().unwrap().strip_prefix("data:image/png;base64,").unwrap();
        let img = image::load_from_memory(&base64::engine::general_purpose::STANDARD.decode(url).unwrap()).unwrap().to_rgba8();
        assert_eq!((img.width().max(img.height()) <= 96, img.get_pixel(5, 5).0), (true, [2, 0, 0, 255]));
        // The first two lines are cut off: the last message keeps its own picture, not the older one's.
        assert_eq!(show(&feed[3..], &all).get(&0).map(|t| t[0].uid), Some(uid(2)));
        // The newest isn't in the transcript yet: the one before it keeps its own.
        let cut = show(&feed[..3], &all);
        assert_eq!((cut.len(), cut[&2][0].uid), (2, uid(1)));
        // Two without words queued in one turn, only the first has its line yet: it shows its own picture, not the second's.
        let waiting = [sent("b", 2), Sent { id: None, ..sent("", 3) }];
        assert_eq!(show(&feed[2..3], &waiting).get(&0).map(|t| t[0].uid), Some(waiting[0].thumbs[0].uid));
        // The keys: a picture more changes both, a step more leaves the pictures' one, and `since` takes the two together.
        assert_ne!(sent_sig(&all[..2]), sent_sig(&all));
        assert_ne!(pics_key(&cut), pics_key(&pics));
        assert_eq!(pics_key(&show(&feed, &all)), pics_key(&pics));
        assert_eq!(pics_key(&Pics::new()), "");
        let since = format!("{}_{}", feed_key("a"), pics_key(&pics));
        assert!(query_ok(&since) && since.split_once('_') == Some((feed_key("a").as_str(), pics_key(&pics).as_str())));
    }
}
