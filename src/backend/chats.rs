use super::*;

pub(super) fn is_mid_turn(c: &ChatRef) -> bool { let g = c.lock().unwrap(); g.busy || !g.pending.is_empty() || !g.queue.is_empty() }
// ---------- AI titles ----------
pub(super) const TITLE_STEPS: [usize; 4] = [1, 3, 8, 20];
pub(super) fn title_step(n: usize) -> usize { TITLE_STEPS.iter().rev().find(|&&x| n >= x).copied().unwrap_or(0) }

#[derive(Default)]
pub(super) struct Titles { pub(super) mine: Value, pub(super) queue: Vec<(String, usize, String)>, pub(super) busy: bool }

impl Titles {
    pub(super) fn entry(&mut self, id: &str) -> Value { self.mine.get(id).cloned().unwrap_or(Value::Null) }
}


impl Backend {
    // ---------- titles ----------
    pub(super) fn want_title(&self, id: &str, sum: &Summary) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let up = self.transcripts.lock().unwrap().prompts(&sum.file);
        let ai = sum.ai_title.clone().or(up.ai_title.clone());
        let custom = sum.custom_title.clone().or(up.custom_title.clone());
        let mut t = self.titles.lock().unwrap();
        if t.queue.iter().any(|q| q.0 == id) { return; }
        let entry = t.entry(id);
        if ai.is_some() && entry.is_null() { return; } // Claude Code already named it
        if let Some(c) = &custom {
            let hist: Vec<&str> = entry["history"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
            let meta = chat_meta(id);
            if !hist.contains(&c.as_str()) && Some(c.as_str()) != vstr(&meta, "firstName") && Some(c.as_str()) != vstr(&meta, "name") { return; } // you named it
        }
        if up.count == 0 || !sum.feed.iter().any(|f| f.kind == FeedKind::Claude) { return; }
        let step = title_step(up.count);
        if step as u64 <= entry["step"].as_u64().unwrap_or(0) || entry["failedAt"].as_f64().unwrap_or(0.0) > now_ms() - 600e3 { return; }
        let mut asked: Vec<String> = vec![];
        for p in up.first.iter().chain(up.last.iter()) { if !asked.contains(p) { asked.push(p.clone()); } }
        let mut lines: Vec<String> = asked.into_iter().map(|p| format!("User: {p}")).collect();
        lines.extend(last_replies(sum, 3).into_iter().map(|r| format!("Claude: {r}")));
        t.queue.push((id.to_string(), step, lines.join("\n")));
        drop(t);
        self.pump_titles();
    }

    pub(super) fn pump_titles(&self) {
        let mut t = self.titles.lock().unwrap();
        if t.busy || t.queue.is_empty() { return; }
        let (id, step, convo) = t.queue[0].clone();
        t.busy = true;
        drop(t);
        let me = self.arc();
        std::thread::spawn(move || {
            let res = (|| -> Option<String> {
                let mut c = claude_cmd();
                c.args(["-p", "--model", "haiku", "--tools", "", "--strict-mcp-config", "--setting-sources", "",
                    "--disable-slash-commands", "--no-session-persistence", "--effort", "low", "--system-prompt",
                    "You name chat conversations. Given a conversation, reply with ONLY a short title (2-6 words, no quotes, no trailing period) describing what it is currently about. Prefer the most recent topic if it changed."])
                    .current_dir(std::env::temp_dir());
                let (ok, stdout, _) = run_timeout(c, Some(format!("Conversation:
{convo}

Title:")), 60)?;
                if !ok { return None; }
                let text = String::from_utf8_lossy(&stdout).into_owned();
                let line = text.lines().map(str::trim).filter(|l| !l.is_empty()).last()?.to_string();
                let t = clip(&line, 60);
                let t = t.trim_matches(|c: char| "\"'#*. ".contains(c)).to_string();
                if t.is_empty() || t.to_lowercase().starts_with("error") || t.to_lowercase().starts_with("api error") { None } else { Some(t) }
            })();
            let mut tl = me.titles.lock().unwrap();
            let prev = tl.mine.get(&id).cloned().unwrap_or(json!({}));
            if !tl.mine.is_object() { tl.mine = json!({}); }
            match res {
                Some(title) => {
                    let mut hist: Vec<Value> = prev["history"].as_array().cloned().unwrap_or_default();
                    if let Some(n) = vstr(&chat_meta(&id), "name") { hist.push(json!(n)); }
                    hist.push(json!(title));
                    let n = hist.len(); let hist: Vec<Value> = hist.into_iter().skip(n.saturating_sub(12)).collect();
                    tl.mine[&id] = json!({ "title": title, "step": step, "at": now_ms(), "history": hist });
                    if let Some(c) = me.chats.get(&id) { c.lock().unwrap().name = Some(title.clone()); }
                    if chat_meta(&id).get("name").is_some() { chat_meta_set(&id, json!({ "name": title })); }
                }
                None => { let mut p = prev; if !p.is_object() { p = json!({}); } p["failedAt"] = json!(now_ms()); tl.mine[&id] = p; }
            }
            write_json(&titles_file(), &tl.mine);
            tl.queue.retain(|q| q.0 != id);
            tl.busy = false;
            drop(tl);
            me.pump_titles();
            me.poke();
        });
    }

    // ---------- actions (called from the UI thread; slow work goes to threads) ----------
    pub(super) fn is_live_elsewhere(&self, id: &str) -> bool {
        if self.chats.get(id).is_some_and(|c| c.lock().unwrap().alive) { return false; }
        fs::read_dir(sessions_dir()).into_iter().flatten().flatten().any(|e| {
            read_json(&e.path()).is_some_and(|s| vstr(&s, "sessionId") == Some(id) && pid_alive(s["pid"].as_u64().unwrap_or(0) as u32))
        })
    }

    /// `model` / `add_dirs` None = what this chat used last time (chat-meta), else Claude Code's default / none.
    pub(super) fn start_chat(&self, id: &str, resume: bool, cwd: &str, name: Option<String>, mode: Option<String>, model: Option<String>, add_dirs: Option<Vec<String>>) -> Result<ChatRef, String> {
        let meta = chat_meta(id);
        let mode = mode.or(vstr(&meta, "permissionMode").map(Into::into)).unwrap_or_else(|| "auto".into());
        let name = name.or(vstr(&meta, "name").map(Into::into));
        let model = model.or(vstr(&meta, "model").map(Into::into)).filter(|m| !m.is_empty());
        let effort = vstr(&meta, "effort").filter(|e| !e.is_empty()).map(String::from);
        let add_dirs: Vec<String> = add_dirs.unwrap_or_else(|| meta_dirs(&meta)).into_iter().filter(|d| is_dir(d) && !same_path(d, cwd)).collect();
        chat_meta_set(id, json!({ "permissionMode": mode, "name": name, "cwd": cwd, "model": model.clone().unwrap_or_default(), "addDirs": add_dirs }));
        // Set once when a board step starts the chat (`chat_send_now`); every resume runs as the same agent.
        let agent = vstr(&meta, "agent").filter(|a| !a.is_empty()).map(String::from);
        let (on_change, on_remap) = self.chat_hooks();
        self.chats.start(StartOpts { session_id: id.into(), resume, cwd: cwd.into(), name, permission_mode: mode, model, effort, add_dirs, agent, on_remap: Some(on_remap) }, on_change)
    }

    /// What a chat calls when it changes / when its session id is remapped.
    pub(super) fn chat_hooks(&self) -> (Arc<dyn Fn() + Send + Sync>, OnRemap) {
        let repaint = self.repaint.clone();
        let me = self.me.clone();
        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { if let Some(b) = me.upgrade() { b.feed_key.lock().unwrap().clear(); } repaint(); });
        let me = self.me.clone();
        let on_remap: OnRemap = Arc::new(move |old: &str, new: &str| { if let Some(b) = me.upgrade() { b.on_remap(old, new); } });
        (on_change, on_remap)
    }

    /// Dashboard start: find the chat hosts still running (`hosts/*.json`), drop the files of dead ones, and reattach
    /// the rest as dashboard chats with their saved chat-meta (name, mode, model, folders; the board step is read from
    /// chat-meta by `build_state` as for any chat). Runs on the state thread before its first rebuild.
    pub(super) fn reattach_hosts(&self) {
        let dir = crate::chathost::hosts_dir();
        for h in crate::chat::scan_hosts(&dir, &pid_alive, &crate::chat::ping_host) {
            let Some(hc) = h.chat.clone() else { eprintln!("chat host {} runs a chat that can't be identified; left alone", h.host_id); continue };
            if self.chats.get(&hc.session_id).is_some() { continue; }
            let meta = chat_meta(&hc.session_id);
            let cwd = vstr(&meta, "cwd").filter(|c| !c.is_empty()).map(String::from).unwrap_or_else(|| hc.cwd.clone());
            let mode = vstr(&meta, "permissionMode").map(String::from).or(hc.permission_mode.clone()).unwrap_or_else(|| "auto".into());
            let model = vstr(&meta, "model").map(String::from).or(hc.model.clone()).filter(|m| !m.is_empty());
            let add_dirs: Vec<String> = meta_dirs(&meta).into_iter().filter(|d| !same_path(d, &cwd)).collect();
            let (on_change, on_remap) = self.chat_hooks();
            let opts = StartOpts { session_id: hc.session_id.clone(), resume: true, cwd, name: vstr(&meta, "name").map(Into::into), permission_mode: mode, model, effort: vstr(&meta, "effort").filter(|e| !e.is_empty()).map(String::from), add_dirs, agent: vstr(&meta, "agent").filter(|a| !a.is_empty()).map(String::from), on_remap: Some(on_remap) };
            self.chats.reattach(&dir, &h, hc, opts, on_change);
        }
    }

    /// Claude reported a different session id than the one we started the chat with: follow it.
    pub(super) fn on_remap(&self, old: &str, new: &str) {
        { let mut m = self.phone_remap.lock().unwrap(); if m.len() > 500 { m.clear(); } m.insert(old.to_string(), new.to_string()); }
        { let mut q = self.select_queue.lock().unwrap(); for x in q.iter_mut() { if x == old { *x = new.to_string(); } } }
        let was_selected = { let mut sel = self.selected.lock().unwrap(); if sel.as_deref() == Some(old) { *sel = Some(new.to_string()); true } else { false } };
        if was_selected { self.select_queue.lock().unwrap().push(new.to_string()); }
        self.links.lock().unwrap().rename_chat(old, new);
        { let mut t = self.link_told.lock().unwrap(); *t = t.drain().map(|(a, b)| (if a == old { new.to_string() } else { a }, if b == old { new.to_string() } else { b })).collect(); }
        { let mut p = self.plans.lock().unwrap(); if p.projects.values().flat_map(|m| m.values()).flatten().any(|x| x.chat.as_deref() == Some(old)) { Arc::make_mut(&mut p).rename_chat(old, new); } }
        self.save_links(); self.save_plans();
        // Carry the chat's name/mode over to the new id (no locks held here).
        let meta = chat_meta(old);
        if meta.as_object().is_some_and(|m| !m.is_empty()) && chat_meta(new).as_object().is_none_or(|m| m.is_empty()) { chat_meta_set(new, meta); }
        self.feed_key.lock().unwrap().clear();
        self.poke();
        (self.repaint)();
    }

    /// Send a message: to a running chat, by resuming a session here, or as a brand-new chat (session_id None).
    /// Returns at once; the work runs on the action worker. A new chat's id arrives via `take_select`,
    /// and a failure via `take_failed_sends` plus an error toast.
    /// `add_dirs`: extra folders for a brand-new chat (ignored for existing ones).
    pub fn chat_send(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, draft_key: &str) {
        self.chat_send_e(session_id, text, images, cwd, mode, model, add_dirs, None, draft_key)
    }

    /// Like `chat_send`, with the effort level picked for a new chat.
    pub fn chat_send_e(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, effort: Option<String>, draft_key: &str) {
        self.chat_send_area(session_id, text, images, cwd, mode, model, add_dirs, effort, String::new(), draft_key)
    }

    /// `chat_send_e` that also files a brand-new chat under `area` (of project `cwd`) once it has started: the area goes with
    /// this very send, so no other chat started at the same moment can take it.
    pub fn chat_send_area(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, effort: Option<String>, area: String, draft_key: &str) {
        let (sid, orig, cwd, key) = (session_id.map(String::from), text.to_string(), cwd.map(String::from), draft_key.to_string());
        self.job(move |b| match b.chat_send_now_e(sid.as_deref(), &orig, &images, cwd.as_deref(), mode, model, add_dirs, None, effort, true) {
            Ok(id) => {
                if sid.is_none() && !area.is_empty() { if let Some(p) = cwd.as_deref() { b.chat_set_topic(&id, p, &area); } }
                b.user_spoke(&id); (b.repaint)() // a new chat's id is already in select_queue
            }
            Err(e) => {
                b.failed_sends.lock().unwrap().push((key, orig, images));
                b.toast(e, true);
                (b.repaint)();
            }
        });
    }

    pub(super) fn chat_send_now(&self, session_id: Option<&str>, text: &str, images: &[crate::attach::Image], cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, agent: Option<String>, select: bool) -> Result<String, String> {
        self.chat_send_now_e(session_id, text, images, cwd, mode, model, add_dirs, agent, None, select)
    }

    /// `effort`: `--effort` level for a brand-new chat (None / empty = Claude Code's default); existing chats keep their saved one.
    pub(super) fn chat_send_now_e(&self, session_id: Option<&str>, text: &str, images: &[crate::attach::Image], cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, agent: Option<String>, effort: Option<String>, select: bool) -> Result<String, String> {
        let text = text.trim();
        if text.is_empty() && images.is_empty() { return Err("Type a message first".into()); }
        let existing = session_id.and_then(|id| self.chats.get(id));
        let chat = match (session_id, existing) {
            (Some(id), Some(c)) if c.lock().unwrap().alive => {
                // Folders changed while Claude was mid-turn: they only apply at launch, so restart before this message.
                let stale = { let g = c.lock().unwrap(); g.add_dirs != meta_dirs(&chat_meta(id)).into_iter().filter(|d| is_dir(d) && !same_path(d, &g.cwd)).collect::<Vec<_>>() };
                if stale && !is_mid_turn(&c) { self.restart_chat(id, &c)? } else { c }
            }
            (Some(id), prev) => {
                if self.is_live_elsewhere(id) { return Err("That session is still open in another window. Reply there or use the claude.ai link.".into()); }
                let snap = self.snapshot.read().unwrap().clone();
                let known = snap.sessions.iter().find(|s| s.session_id == id);
                let cwd = cwd.map(String::from).or(known.map(|k| k.cwd.clone())).unwrap_or_default();
                if !is_dir(&cwd) { return Err("Folder not found for this session".into()); }
                let (prev_name, prev_mode) = match &prev { Some(p) => { let g = p.lock().unwrap(); (g.name.clone(), Some(g.permission_mode.clone())) } None => (None, None) };
                let name = prev_name.or(vstr(&chat_meta(id), "name").map(Into::into)).or(known.map(|k| k.name.clone()));
                self.start_chat(id, true, &cwd, name, mode.or(prev_mode), None, None)?
            }
            (None, _) => {
                let cwd = cwd.unwrap_or("");
                if !is_dir(cwd) { return Err("Pick a project folder".into()); }
                let id = new_uuid();
                // `start_chat` reads the agent from chat-meta, so resumes keep it too.
                if let Some(a) = agent.filter(|a| !a.is_empty()) { chat_meta_set(&id, json!({ "agent": a })); }
                if let Some(e) = effort.filter(|e| !e.is_empty()) { chat_meta_set(&id, json!({ "effort": e })); }
                self.start_chat(&id, false, cwd, None, mode, model, Some(add_dirs))?
            }
        };
        // Linked chats learn once how to reach their peer: the note rides on the next prompt.
        let (note, told) = session_id.map(|id| self.link_note(id)).unwrap_or_default();
        let (id, first_name) = {
            let mut g = chat.lock().unwrap();
            // Like the Claude app: an unnamed chat takes its title from your first message.
            let first_name = if g.name.is_none() {
                let n = if text.is_empty() { if images.len() > 1 { format!("{} images", images.len()) } else { "Image".into() } } else { clip(text, 48) };
                g.name = Some(n.clone()); Some(n)
            } else { None };
            g.send(crate::attach::content(&format!("{note}{text}"), images))?;
            // Queue a new chat for selection under its lock: a remap swaps the id under this lock too,
            // so either we read the new id or on_remap rewrites our queued old one.
            if session_id.is_none() && select { self.select_queue.lock().unwrap().push(g.session_id.clone()); }
            (g.session_id.clone(), first_name)
        };
        if !told.is_empty() { self.link_told.lock().unwrap().extend(told); }
        // File write only after the chat lock is released.
        if let Some(n) = first_name { chat_meta_set(&id, json!({ "name": n, "firstName": n })); }
        self.feed_key.lock().unwrap().clear();
        self.poke();
        Ok(id)
    }

    pub fn chat_answer(&self, id: &str, request_id: &str, allow: bool, always: bool, message: Option<&str>) {
        let r = match self.chats.get(id) { Some(c) => c.lock().unwrap().answer(request_id, allow, always, message), None => Err("That request is no longer waiting".into()) };
        if let Err(e) = r { self.toast(e, true); }
        // The main loop rebuilds the feed first when poked, so the card clears without waiting on build_state.
        self.feed_key.lock().unwrap().clear();
        self.poke();
    }

    pub fn chat_interrupt(&self, id: &str) {
        if let Some(c) = self.chats.get(id) { c.lock().unwrap().interrupt(); self.toast("Stopping…", false); }
    }

    /// `/now`: stop the current turn and send this message next (the interrupted turn's result releases it).
    /// Not busy: same as a normal send.
    pub fn chat_send_now_interrupting(&self, id: &str, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, draft_key: &str) {
        if let Some(c) = self.chats.get(id) {
            let mut g = c.lock().unwrap();
            if g.alive && g.busy { g.interrupt(); }
        }
        self.chat_send(Some(id), text, images, cwd, None, None, vec![], draft_key);
    }

    pub fn busy_chat_count(&self) -> usize { self.chats.all().iter().filter(|c| c.lock().unwrap().busy).count() }

    /// Interrupt every chat that is mid-turn (queued messages are dropped, like a single Stop).
    pub fn chat_interrupt_all(&self) {
        let mut n = 0;
        for c in self.chats.all() {
            let mut g = c.lock().unwrap();
            if g.busy { g.interrupt(); n += 1; }
        }
        self.toast(if n == 0 { "No chat is working".to_string() } else { format!("Pausing {n} chat{}…", if n == 1 { "" } else { "s" }) }, false);
        self.poke();
    }

    /// Remove a chat from the dashboard (home view ✕): stops it if it is ours, then hides it until it has new activity.
    /// The transcript stays on disk.
    pub fn chat_delete(&self, id: &str) {
        let name = self.snapshot.read().unwrap().sessions.iter().find(|s| s.session_id == id).map(|s| s.name.clone()).unwrap_or_default();
        // The board step's git worktree this chat ran in, if it did: read before the chat is dropped from the list.
        let worktree = { let snap = self.snapshot.read().unwrap().clone(); snap.sessions.iter().find(|s| s.session_id == id).and_then(|s| { let p = project_key(&snap.projects, &s.cwd)?; chat_worktree(&p, &s.cwd, s.board_step).map(|n| (p, n)) }) };
        if self.chats.get(id).is_some() { self.chat_close_quiet(id); }
        { let mut k = self.kept.lock().unwrap(); k.kept.remove(id); k.deleted.insert(id.to_string(), now_ms()); }
        let peers: Vec<(String, String)> = self.links.lock().unwrap().links.iter().filter(|l| l.a == id || l.b == id).map(|l| (l.a.clone(), l.b.clone())).collect();
        // File IO (kept list, links) off the UI thread.
        self.job(move |b| { b.save_kept(); for (x, y) in peers { b.link_remove(&x, &y); } });
        { let mut w = self.snapshot.write().unwrap(); let mut snap = (**w).clone(); snap.sessions.retain(|s| s.session_id != id); *w = Arc::new(snap); }
        (self.repaint)();
        self.toast(format!("Deleted \"{}\" from the dashboard (its transcript stays on disk)", clip(&name, 40)), false);
        self.poke();
        if let Some((project, step)) = worktree { self.worktree_cleanup(project, step); }
    }

    /// A chat of board step `step` was deleted from the dashboard: remove the step's git worktree and its merged branch when the board is
    /// done with them (`worktree_done_with`, then `worktree::remove_merged`: never forced, all or nothing, only a branch that is merged).
    /// A closed chat keeps its worktree: it can still be picked back up there.
    /// Own thread: git runs, and the deleted chat's process needs a moment to leave the folder, so it tries a few times.
    pub(super) fn worktree_cleanup(&self, project: String, step: u32) {
        if PASSIVE.load(Ordering::Relaxed) || self.quitting.load(Ordering::Relaxed) { return; }
        let me = self.me.clone();
        std::thread::spawn(move || {
            for attempt in 0..6 {
                std::thread::sleep(Duration::from_secs(if attempt == 0 { 1 } else { 3 }));
                let Some(b) = me.upgrade() else { return };
                if PASSIVE.load(Ordering::Relaxed) || b.quitting.load(Ordering::Relaxed) { return; }
                let snap = b.snapshot.read().unwrap().clone();
                let Some(key) = snap.boards.keys().find(|k| same_path(k, &project)).cloned() else { return };
                let dir = crate::worktree::dir(std::path::Path::new(&key), step).to_string_lossy().into_owned();
                let cwds: Vec<&str> = snap.sessions.iter().map(|s| s.cwd.as_str()).collect();
                if !worktree_done_with(snap.boards.get(&key).and_then(|bd| bd.step(step)), snap.board_auto.checks.get(&key).and_then(|c| c.get(&step)), &dir, &cwds) { return; }
                match crate::worktree::remove_merged(std::path::Path::new(&key), step) {
                    crate::worktree::Cleanup::Removed => { b.toast(format!("Step {step}: its worktree and branch {} were removed (the work is in the main tree)", crate::worktree::branch_name(step)), false); b.poke(); return; }
                    crate::worktree::Cleanup::Nothing => return,
                    crate::worktree::Cleanup::InUse if attempt < 5 => {}
                    crate::worktree::Cleanup::InUse => { b.toast(format!("Step {step}'s worktree was kept: something is still open in {dir}"), false); return; }
                    crate::worktree::Cleanup::Kept(why) => { b.toast(format!("Step {step}'s worktree was kept: {why}"), false); return; }
                }
            }
        });
    }

    pub fn chat_close(&self, id: &str) {
        self.chat_close_quiet(id);
        self.toast("Closed. Type to it again any time to pick it back up.", false);
        self.poke();
    }

    pub(super) fn chat_close_quiet(&self, id: &str) {
        let removed = self.chats.map.lock().unwrap().remove(id); // map guard dropped here, before we lock the chat
        let mut entry = None;
        if let Some(c) = removed { let mut g = c.lock().unwrap(); entry = Some(json!({ "sessionId": id, "cwd": g.cwd, "name": g.name, "startedAt": g.started_at })); g.kill(); }
        // Put it straight into the cached closed list instead of forcing a full transcript rescan per close:
        // closing many chats in a row used to rescan every project folder each time and the rows flickered.
        if let Some(e) = entry { let mut c = self.closed.lock().unwrap(); c.1.retain(|s| vstr(s, "sessionId") != Some(id)); c.1.push(e); }
        // Show it closed right away; the full state rebuild (slow) confirms it a moment later.
        { let mut w = self.snapshot.write().unwrap(); let mut snap = (**w).clone();
          if let Some(s) = snap.sessions.iter_mut().find(|s| s.session_id == id) { s.live = false; s.is_our_chat = false; s.level = Level::Done; s.label = "Closed".into(); s.agents_running = 0; }
          *w = Arc::new(snap); }
        (self.repaint)();
    }

    pub fn set_chat_mode(&self, id: &str, mode: &str) {
        let (jid, jmode) = (id.to_string(), mode.to_string());
        self.job(move |_| chat_meta_set(&jid, json!({ "permissionMode": jmode })));
        if let Some(c) = self.chats.get(id) {
            let alive = { let mut g = c.lock().unwrap(); g.permission_mode = mode.into(); g.alive };
            let msg = if alive { "Permission mode saved; it applies the next time this chat starts" } else { "Permission mode saved" };
            self.toast(msg, false);
        }
    }

    /// Switch a chat's model ("" = default). A running chat switches from its next turn, without restarting.
    pub fn set_chat_model(&self, id: &str, model: &str) {
        let (id, model) = (id.to_string(), model.to_string());
        // On the job worker: the settings files are read for "Default", never on the UI thread or under the chat lock.
        self.job(move |b| {
            chat_meta_set(&id, json!({ "model": model }));
            let label = crate::ui::MODELS.iter().find(|m| m.0 == model).map_or(model.as_str(), |m| m.1);
            // "Default" on a live process: asking for no model may not reset it, so switch to what the settings name (if any).
            let alive = b.chats.get(&id).is_some_and(|c| {
                let cwd = c.lock().unwrap().cwd.clone();
                let want = if model.is_empty() { crate::util::default_model_setting(&cwd) } else { Some(model.clone()) };
                let mut g = c.lock().unwrap(); g.alive && g.set_model(want.as_deref()).is_ok()
            });
            b.toast(if alive { format!("Switched to {label}: it answers from your next message") } else { format!("{label} saved: used when this chat starts again") }, false);
            b.feed_key.lock().unwrap().clear();
            b.poke();
        });
    }

    /// Set a chat's effort level ("" = default). `--effort` is a launch flag, so an idle running chat is restarted
    /// (same session, the conversation carries on); a busy one gets it the next time it starts.
    pub fn set_chat_effort(&self, id: &str, effort: &str) {
        let (id, effort) = (id.to_string(), effort.to_string());
        self.job(move |b| {
            chat_meta_set(&id, json!({ "effort": effort }));
            let label = if effort.is_empty() { "default".to_string() } else { effort.clone() };
            let c = b.chats.get(&id).filter(|c| c.lock().unwrap().alive);
            match c {
                None => b.toast(format!("Effort {label} saved: used when this chat starts again"), false),
                Some(c) if is_mid_turn(&c) => b.toast(format!("Effort {label} saved: Claude is mid-turn, so it applies the next time this chat starts"), false),
                Some(c) => match b.restart_chat(&id, &c) {
                    Ok(_) => b.toast(format!("Effort {label}: Claude restarted for this chat; the conversation carries on."), false),
                    Err(e) => b.toast(e, true),
                },
            }
            b.feed_key.lock().unwrap().clear();
            b.poke();
            (b.repaint)();
        });
    }

    /// Set a chat's extra folders. Claude only takes these at launch, so an idle running chat is restarted
    /// (same session, the conversation carries on); a busy one gets them the next time it starts.
    pub fn set_chat_dirs(&self, id: &str, dirs: Vec<String>) {
        let id = id.to_string();
        self.job(move |b| {
            chat_meta_set(&id, json!({ "addDirs": dirs }));
            let c = b.chats.get(&id).filter(|c| c.lock().unwrap().alive);
            match c {
                None => b.toast("Folders saved: used when this chat starts again", false),
                Some(c) if is_mid_turn(&c) => b.toast("Folders saved: Claude is mid-turn, so they apply with your next message after this turn", false),
                Some(c) => match b.restart_chat(&id, &c) {
                    Ok(_) => b.toast(format!("Folders updated ({} extra). Claude restarted for this chat; the conversation carries on.", dirs.len()), false),
                    Err(e) => b.toast(e, true),
                },
            }
            b.feed_key.lock().unwrap().clear();
            b.poke();
            (b.repaint)();
        });
    }

    /// Restart a running, idle chat in place (same session, `--resume`) so it picks up its saved folders.
    pub(super) fn restart_chat(&self, id: &str, c: &ChatRef) -> Result<ChatRef, String> {
        let (cwd, name, mode) = { let g = c.lock().unwrap(); (g.cwd.clone(), g.name.clone(), g.permission_mode.clone()) };
        let removed = self.chats.map.lock().unwrap().remove(id); // map guard dropped before we lock the chat
        let old = removed.unwrap_or_else(|| c.clone());
        old.lock().unwrap().kill();
        // Never two claudes on one session: the new one starts only once the old one has really exited (lock not held while waiting).
        if !crate::chat::Chats::wait_ended(&old, Duration::from_secs(10)) { return Err("Claude for this chat didn't stop in time, so it wasn't restarted. Try again in a moment.".into()); }
        self.start_chat(id, true, &cwd, name, Some(mode), None, None)
    }

}
