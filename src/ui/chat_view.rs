// An open chat: its feed, pending permission/question cards, the HUD and the "now" card.
use super::*;

impl Ui {
    // ---------- session detail ----------
    pub(super) fn detail(&mut self, ui: &mut egui::Ui, snap: &Snapshot, id: &str) {
        let mut feed = self.b.feed.read().unwrap().clone();
        if let Some(which) = self.demo.as_deref().filter(|d| *d != "many") { feed = Arc::new(demo_feed(&feed, id, which)); }
        if id.starts_with("home-") { feed = Arc::new(public_feed(snap, id)); } // public mode: a made-up conversation
        let s = snap.sessions.iter().find(|s| s.session_id == id).cloned();
        // A feed built before this selection is stale (old pending cards). Wait for a newer version; fall back
        // after one backend cycle (poke → build_state → build_feed) in case it had nothing new to rebuild (its change key didn't move).
        let fresh = feed.version > self.sel_feed_version || self.sel_at.elapsed() > Duration::from_millis(400);
        let ready_feed = feed.session_id == id && fresh;
        if feed.session_id == id && !fresh { ui.ctx().request_repaint_after(Duration::from_millis(200)); }
        if ready_feed {
            // Forget answers/selections/answered marks for this session's requests that are no longer pending.
            let pending: HashSet<&str> = feed.chat.iter().flat_map(|c| c.pending.iter().map(|p| p.request_id.as_str())).collect();
            let gone: Vec<String> = self.req_owner.iter().filter(|(r, o)| o.as_str() == id && !pending.contains(r.as_str())).map(|(r, _)| r.clone()).collect();
            for r in gone { self.req_owner.remove(&r); self.answers.remove(&r); self.qsel.remove(&r); self.answered.remove(&r); }
        }
        let chat = if ready_feed { feed.chat.clone() } else { None };
        let busy = chat.as_ref().is_some_and(|c| c.busy);
        let name = s.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| "Session".into());
        let working = busy || s.as_ref().is_some_and(|s| s.live && s.level == Level::Busy);
        // Waiting on you (a permission card or question) wins over working: the chat is still mid-turn then.
        let asking_you = chat.as_ref().is_some_and(|c| c.pending.iter().any(|p| !self.answered.contains(&p.request_id))) || s.as_ref().is_some_and(|s| s.level == Level::You);
        let level = if asking_you { Level::You } else if working { Level::Busy } else { s.as_ref().map_or(Level::Done, |s| s.level) };
        living_bg(ui, ui.max_rect(), level, working || asking_you);

        // Header
        egui::Panel::top("dhead").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 14, bottom: 10 })).show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(s) = &s { orb_sized(ui, level, s.live || working, 24.0); }
                ui.scope(|ui| {
                    let room = if chat.as_ref().is_some_and(|c| c.alive) { 330.0 } else { 200.0 };
                    ui.set_max_width((ui.available_width() - room).max(120.0));
                    ui.add(egui::Label::new(RichText::new(&name).font(bold(19.0)).color(TEXT)).truncate());
                });
                if let Some(m) = feed.model.as_ref().filter(|_| ready_feed) { model_pill(ui, &pretty_model(m)).on_hover_text(format!("Model Claude is using right now: {m}")); }
                if let Some(b) = s.as_ref().and_then(|s| s.branch.as_ref()) { model_pill(ui, &format!("branch: {b}")).on_hover_text(format!("Git branch checked out in this chat's folder: {b}")); }
                if let Some(s) = &s { badge(ui, &s.label, level_color(s.level), s.level != Level::Done); }
                if chat.as_ref().is_some_and(|c| c.alive) {
                    ui.add_space(4.0);
                    if button(ui, "✕ Close chat", Btn::Normal, false).on_hover_text("Stop this chat's Claude process. Type to it again to pick it back up.").clicked() { self.b.chat_close(id); }
                }
            });
            if let Some(s) = &s {
                let mut place = format!("📁 {}", s.cwd);
                if !s.add_dirs.is_empty() { place.push_str(&format!(" + {}", s.add_dirs.join(", "))); }
                place.push_str(&format!("   ·   {}", kind_label(&s.kind)));
                if let Some(c) = &chat { place.push_str(&format!("   ·   permissions: {}", c.permission_mode)); }
                if s.started_at > 0.0 { place.push_str(&format!("   ·   started {}", ago(s.started_at))); }
                ui.add(egui::Label::new(RichText::new(place).size(11.5).color(DIM)).truncate());
                ui.add_space(9.0);
                hud(ui, s, &feed, ready_feed, working);
                ui.add_space(9.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    if let Some(bg) = &s.bg_id {
                        if s.live && button(ui, "⤵ Continue here", Btn::Primary, false).on_hover_text("Stop the background run and continue it as a chat here").clicked() { self.b.take_over(bg, &s.session_id, &s.cwd, &s.name); }
                        if s.live && button(ui, "⌨ Open in terminal", Btn::Normal, false).clicked() { self.b.attach(bg, &s.cwd, &s.name); }
                        if button(ui, "📜 Terminal output", Btn::Normal, false).on_hover_text("Terminal output of this background run").clicked() { self.logs = Some(bg.clone()); self.b.fetch_logs(bg); }
                        if s.live && button(ui, "■ Stop", Btn::Danger, false).clicked() { self.b.stop_bg(bg); }
                    }
                    if let Some(u) = &s.remote_url { if button(ui, "Open / reply on claude.ai ↗", Btn::Primary, false).on_hover_text("Reply to this terminal session from the browser").clicked() { self.b.open_url(u); } }
                    if !s.live && !s.is_our_chat && button(ui, "⌨ Resume in terminal", Btn::Normal, false).clicked() { self.b.resume_in_terminal(&s.session_id, &s.cwd, &s.name); }
                    if let Some(c) = &chat {
                        let ml = MODES.iter().find(|m| m.0 == c.permission_mode).map_or(c.permission_mode.as_str(), |m| m.1).to_string();
                        egui::ComboBox::from_id_salt("chat_mode").selected_text(ml).show_ui(ui, |ui| {
                            for (v, l) in MODES { if ui.selectable_label(c.permission_mode == v, l).clicked() { self.b.set_chat_mode(id, v); } }
                        });
                    }
                    if s.is_our_chat || !s.live {
                        // Model: a running chat switches live from its next turn; otherwise it's used when the chat starts again.
                        let cur = chat.as_ref().and_then(|c| c.model.clone()).or(s.saved_model.clone()).unwrap_or_default();
                        // The picked entry: a saved choice that's in the list as typed (custom names, opusplan), else the alias of the running model.
                        let cur_alias = s.saved_model.clone().filter(|m| !m.is_empty() && crate::models::known(m)).unwrap_or_else(|| model_alias(&cur).to_string());
                        let ml = if cur_alias.is_empty() && !cur.is_empty() { pretty_model(&cur) } else { if cur_alias.is_empty() { default_model_label(&s.cwd) } else { crate::models::label(&cur_alias) } };
                        let dflt = default_model_label(&s.cwd);
                        let (r, pick) = model_combo(ui, "chat_model", ml, &cur_alias, &dflt, None);
                        if let Some(v) = pick.filter(|v| *v != cur_alias) { self.b.set_chat_model(id, &v); }
                        r.on_hover_text("Switch this chat's model. A running chat keeps its conversation and uses the new model from your next message.");
                        let cur_eff = s.saved_effort.clone().unwrap_or_default();
                        let el = EFFORTS.iter().find(|e| e.0 == cur_eff).map_or("Default effort", |e| e.1);
                        egui::ComboBox::from_id_salt("chat_effort").selected_text(el).show_ui(ui, |ui| {
                            for (v, l) in EFFORTS { if ui.selectable_label(cur_eff == v, l).clicked() && cur_eff != v { self.b.set_chat_effort(id, v); } }
                        }).response.on_hover_text("How hard Claude thinks. An idle chat restarts to apply it (the conversation carries on); a busy one uses it from its next start.");
                        let mut main = s.cwd.clone();
                        match folders_combo(ui, "chat_dirs", &mut main, &s.add_dirs, &snap.projects, false) {
                            DirAct::Add => self.pick_folders(ui.ctx(), Some(id.to_string())),
                            DirAct::Set(_, l) => self.b.set_chat_dirs(id, l),
                            DirAct::None => {}
                        }
                    }
                    if let Some(cur) = s.branch.clone().filter(|_| s.is_our_chat || !s.live) { self.git_buttons(ui, id, &s.cwd, &cur); }
                    if button(ui, "📁 Folder", Btn::Ghost, false).clicked() { self.b.open_folder(&s.cwd); }
                    if button(ui, "⧉ Copy id", Btn::Ghost, false).clicked() { ui.ctx().copy_text(s.session_id.clone()); self.b.toast("Session id copied", false); }
                });
            }
        });

        // Can you type here? Our chats, closed sessions, and finished background runs, yes. Live terminals, no.
        let can_type = match &s {
            Some(s) => s.is_our_chat || !s.live,
            None => true,
        };

        // Composer + pending prompts at the bottom.
        let under_head = ui.available_height();
        egui::Panel::bottom("composer").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 8, bottom: 14 })).show(ui, |ui| {
            if let Some(c) = &chat {
                let pending: Vec<_> = c.pending.iter().filter(|p| !self.answered.contains(&p.request_id)).cloned().collect();
                if !pending.is_empty() {
                    // Tall prompts (long commands, several questions) scroll here instead of pushing the composer off-screen.
                    // In a low window they stop where the composer needs its room, so nothing is drawn over the header.
                    let max_h = (ui.ctx().content_rect().height() * 0.5).max(160.0).min(under_head - 130.0).max(100.0);
                    egui::ScrollArea::vertical().id_salt(("pending", id)).max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                        for p in &pending {
                            self.req_owner.insert(p.request_id.clone(), id.to_string());
                            self.pending_card(ui, id, p); ui.add_space(9.0);
                        }
                    });
                }
                // A "You've hit your … limit" error stays on the chat until its next send; hide it once that limit has reset.
                let stale_limit = |e: &str| {
                    let low = e.to_lowercase();
                    if !low.contains("hit your") || !low.contains("limit") { return false; }
                    let l = if low.contains("week") { &snap.limits.seven_day } else if low.contains("fable") || low.contains("opus") { &snap.limits.fable } else { &snap.limits.five_hour };
                    !l.as_ref().is_some_and(|l| !l.stale && l.pct >= 100.0)
                };
                if let Some(e) = c.error.as_ref().filter(|e| !stale_limit(e)) {
                    egui::Frame::new().fill(alpha(BAD, 0.08)).stroke(Stroke::new(1.0, alpha(BAD, 0.35))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(10, 7)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(format!("⚠ {e}")).size(12.5).color(Color32::from_rgb(0xff, 0x9a, 0x9a)));
                    });
                    ui.add_space(8.0);
                }
                if c.queued > 0 { ui.label(RichText::new(format!("{} message{} queued", c.queued, if c.queued > 1 { "s" } else { "" })).size(11.5).color(DIM)); }
            }
            if can_type {
                if self.composer(ui, id, busy, busy, |_| {}) {
                    let text = self.drafts.remove(id).unwrap_or_default();
                    let images = self.attach.remove(id).unwrap_or_default();
                    let cwd = s.as_ref().map(|s| s.cwd.as_str());
                    let t = text.trim();
                    let cmd = |c: &str| t.strip_prefix(c).filter(|r| r.is_empty() || r.starts_with(char::is_whitespace));
                    if cmd("/stop").is_some() { self.b.chat_interrupt(id); }
                    else if let Some(rest) = cmd("/now") {
                        if rest.trim().is_empty() && images.is_empty() { self.b.toast("Type the message after /now", false); self.drafts.insert(id.to_string(), text); }
                        else { self.b.chat_send_now_interrupting(id, rest.trim(), images, cwd, id); }
                    }
                    else { self.b.chat_send(Some(id), &text, images, cwd, None, None, vec![], id); }
                }
            } else if let Some(s) = &s {
                let msg = if s.bg_id.is_some() { "⚙ This is running in the background. Click Continue here to move it into the dashboard so you can type to it. Its conversation carries over." }
                    else { "⌨ This session is open in a terminal window, and two Claudes can't share one conversation at once. Reply in that window, or use Open / reply on claude.ai to type from the browser. Once you close that window you can type to it here." };
                egui::Frame::new().fill(white(0.025)).stroke(Stroke::new(1.0, LINE2)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(13, 11)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(msg).size(12.5).color(DIM));
                });
            }
        });

        // Subagents
        // A prompt waiting for an answer comes first: with too little room left above it the list is left out instead of drawn over it.
        let over_composer = ui.available_height();
        if ready_feed && !feed.subagents.is_empty() && over_composer >= 90.0 {
            egui::Panel::top("agents").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 0, bottom: 6 })).show(ui, |ui| {
                egui::Frame::new().fill(white(0.025)).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let running = feed.subagents.iter().filter(|a| a.state == "running").count();
                    let title = if running > 0 { format!("🤖 Subagents · {running} running · {} total", feed.subagents.len()) } else { format!("🤖 Subagents · {}", feed.subagents.len()) };
                    let r = egui::CollapsingHeader::new(RichText::new(title).size(12.5).color(if running > 0 { BUSY } else { DIM })).id_salt("agents_hdr").open(Some(self.agents_open)).show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height((over_composer - 66.0).clamp(24.0, 160.0)).id_salt("agents_scroll").show(ui, |ui| {
                            for a in &feed.subagents {
                                ui.horizontal(|ui| {
                                    let col = match a.state { "running" => BUSY, "done" => OK, _ => DONE };
                                    dot(ui, col, a.state == "running");
                                    ui.label(RichText::new(&a.description).size(12.5).color(TEXT));
                                    let mut meta = String::new();
                                    if let Some(m) = &a.model { meta.push_str(&pretty_model(m)); meta.push_str(" · "); }
                                    meta.push_str(match a.state { "quiet" => "no activity for a while", x => x });
                                    if a.state != "running" && a.mtime > 0.0 { meta.push(' '); meta.push_str(&ago(a.mtime)); }
                                    ui.label(RichText::new(meta).size(11.5).color(DIM));
                                });
                                if let Some(l) = &a.last_activity { ui.add(egui::Label::new(RichText::new(format!("    {l}")).size(11.5).color(DIM2)).truncate()); }
                            }
                        });
                    });
                    if r.header_response.clicked() { self.agents_open = !self.agents_open; }
                });
            });
        }

        // Feed
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 10, top: 4, bottom: 0 })).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(("feed", id)).stick_to_bottom(true).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                ui.set_width(ui.available_width() - 8.0);
                let origin = ui.cursor().top();
                if self.row_cache.len() > 4000 { self.row_cache.clear(); }
                if !ready_feed { ui.horizontal(|ui| { avatar(ui, 28.0, true); ui.label(RichText::new("Loading…").color(DIM)); }); return; }
                if feed.feed.is_empty() && chat.as_ref().is_none_or(|c| !c.busy) { ui.label(RichText::new("No messages yet.").italics().color(DIM2)); }
                let maxw = ui.available_width();
                // The timeline rail goes under everything: reserve its slot now, fill it once the node positions are known.
                let rail = ui.painter().add(egui::Shape::Noop);
                let mut nodes: Vec<Option<(egui::Pos2, Color32)>> = Vec::with_capacity(feed.feed.len() + 1); // None breaks the rail
                let (mut prev_tool, mut prev_user) = (false, false);
                for (i, m) in feed.feed.iter().enumerate() {
                    let (is_tool, is_user) = (matches!(m.kind, FeedKind::Tool), matches!(m.kind, FeedKind::User));
                    // Tool steps stay tight; text gets air around it, most of it around what the user said.
                    if i > 0 { ui.add_space(if is_tool && prev_tool { 0.0 } else if is_user || prev_user { 22.0 } else { 10.0 }); }
                    (prev_tool, prev_user) = (is_tool, is_user);
                    let key = { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); (id, i, &m.text, m.done, is_tool && working, maxw as i32 / 4, is_tool, is_user).hash(&mut h); h.finish() };
                    // Known height and well outside the viewport: reserve the space instead of laying it out (and parsing its Markdown) every frame.
                    let y = ui.cursor().top() - origin;
                    if let Some(&(hgt, node)) = self.row_cache.get(&key).filter(|(hgt, _)| y + hgt < viewport.min.y - 600.0 || y > viewport.max.y + 600.0) {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(1.0, hgt), Sense::hover());
                        nodes.push(node.map(|(d, c)| (r.min + d, c)));
                        continue;
                    }
                    let out = ui.push_id(i, |ui| match m.kind {
                        FeedKind::User => { term_user(ui, &m.text, maxw); None }
                        FeedKind::Claude => { self.claude_text(ui, &m.text, maxw); None }
                        FeedKind::Tool => { term_tool(ui, &m.text, m.done, working, maxw); None }
                    });
                    let (node, top) = (out.inner, out.response.rect.min);
                    self.row_cache.insert(key, (out.response.rect.height(), node.map(|(p, c)| (p - top, c))));
                    nodes.push(node);
                }
                let draft = chat.as_ref().map(|c| c.draft.clone()).filter(|d| !d.is_empty());
                let asking = chat.as_ref().is_some_and(|c| !c.pending.is_empty());
                if let Some(d) = draft {
                    ui.add_space(8.0);
                    self.claude_text(ui, &d, maxw);
                    nodes.push(None);
                } else if working && !asking {
                    ui.add_space(8.0);
                    let turn = feed.feed.iter().rposition(|f| f.kind == FeedKind::User);
                    let since = turn.map(|i| feed.feed[i].ts).filter(|t| *t > 0.0);
                    // Steps this turn; unknown (0, hidden) when the turn started before the loaded part of the feed.
                    let steps = turn.map_or(0, |i| feed.feed[i + 1..].iter().filter(|f| f.kind == FeedKind::Tool).count());
                    let current = feed.feed.iter().rev().take_while(|f| f.kind == FeedKind::Tool).find(|f| !f.done).map(|f| f.text.clone());
                    term_now(ui, current.as_deref(), since, steps); nodes.push(None);
                }
                let mut shapes = vec![];
                for w in nodes.windows(2) { if let [Some((a, ca)), Some((b, cb))] = w { shapes.push(rail_segment(*a, *ca, *b, *cb, 0.0)); } }
                ui.painter().set(rail, egui::Shape::Vec(shapes));
                ui.add_space(14.0);
            });
        });
    }

    /// What Claude said: plain text on the page (no bubble, no avatar), in a reading column.
    pub(super) fn claude_text(&mut self, ui: &mut egui::Ui, text: &str, maxw: f32) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new("●").family(egui::FontFamily::Monospace).size(MSG_FONT).color(TERM_ACC));
            ui.vertical(|ui| {
                ui.set_max_width((maxw.min(MSG_COL) - 24.0).max(120.0));
                ui.style_mut().text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(MSG_FONT));
                CommonMarkViewer::new().show(ui, &mut self.md, text);
            });
        });
    }

    pub(super) fn pending_card(&mut self, ui: &mut egui::Ui, id: &str, p: &Pending) {
        egui::Frame::new().fill(Color32::from_rgb(0x24, 0x22, 0x1e)).stroke(Stroke::new(1.0, alpha(YOU, 0.55))).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(13, 11))
            .shadow(Shadow { offset: [0, 0], blur: 24, spread: 0, color: alpha(YOU, 0.15) }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if p.tool == "AskUserQuestion" {
                let qs: Vec<Value> = p.input["questions"].as_array().cloned().unwrap_or_default();
                ui.label(RichText::new(if qs.len() > 1 { format!("💬 Claude has {} questions", qs.len()) } else { "💬 Claude has a question".into() }).font(semibold(14.0)).color(TEXT));
                let sel = self.qsel.entry(p.request_id.clone()).or_insert_with(|| vec![HashSet::new(); qs.len()]);
                let single = qs.len() == 1 && qs[0]["multiSelect"].as_bool() != Some(true);
                let mut quick: Option<String> = None;
                for (qi, q) in qs.iter().enumerate() {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if let Some(h) = vstr(q, "header") { caps(ui, h, YOU); }
                        ui.label(RichText::new(vstr(q, "question").unwrap_or("")).color(TEXT));
                        if q["multiSelect"].as_bool() == Some(true) { ui.label(RichText::new("(pick any)").size(11.5).color(DIM)); }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        for (oi, o) in q["options"].as_array().into_iter().flatten().enumerate() {
                            let on = sel[qi].contains(&oi);
                            let label = vstr(o, "label").unwrap_or("");
                            let oid = egui::Id::unique(("opt", &p.request_id, qi, oi));
                            let hov = ui.ctx().read_response(oid).is_some_and(|r| r.hovered());
                            let mut fr = egui::Frame::new().fill(if on { alpha(YOU, 0.18) } else { white(if hov { 0.06 } else { 0.04 }) })
                                .stroke(Stroke::new(1.0, if on { YOU } else if hov { alpha(ACCENT, 0.65) } else { LINE2 }))
                                .corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(11, 5));
                            if on { fr = fr.shadow(Shadow { offset: [0, 0], blur: 0, spread: 1, color: YOU }); }
                            // Measure first so the option wraps to the next row as a whole (CSS .opt, max-width 260px).
                            let desc = vstr(o, "description");
                            let lw = ui.painter().layout_no_wrap(label.to_string(), semibold(13.0), TEXT).size().x;
                            let dw = desc.map_or(0.0, |d| ui.painter().layout_no_wrap(d.to_string(), egui::FontId::proportional(11.5), DIM).size().x);
                            let inner_w = lw.max(dw).min(238.0).ceil() + 1.0;
                            if oi > 0 && ui.available_width() < inner_w + 24.0 { ui.end_row(); }
                            let rect = fr.show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(inner_w);
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    ui.add(egui::Label::new(RichText::new(label).font(semibold(13.0)).color(TEXT)).wrap().selectable(false));
                                    if let Some(d) = desc { ui.add(egui::Label::new(RichText::new(d).size(11.5).color(DIM)).wrap().selectable(false)); }
                                });
                            }).response.rect;
                            let r = ui.interact(rect, oid, Sense::click());
                            if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                            if r.clicked() {
                                if single {
                                    // Sends right away; keep anything typed in the answer box as a note.
                                    let mut msg = format!("{} → {}", vstr(q, "question").unwrap_or(""), label);
                                    let note = self.answers.get(&p.request_id).map(|a| a.trim()).unwrap_or("");
                                    if !note.is_empty() { msg.push('\n'); msg.push_str(note); }
                                    quick = Some(msg);
                                }
                                else if q["multiSelect"].as_bool() == Some(true) { if on { sel[qi].remove(&oi); } else { sel[qi].insert(oi); } }
                                else { sel[qi].clear(); sel[qi].insert(oi); }
                            }
                        }
                    });
                }
                if let Some(msg) = quick {
                    self.qsel.remove(&p.request_id); self.answers.remove(&p.request_id); self.answered.insert(p.request_id.clone());
                    self.b.chat_answer(id, &p.request_id, false, false, Some(&msg));
                    return;
                }
                ui.add_space(10.0);
                let ans = self.answers.entry(p.request_id.clone()).or_default();
                let mut go = false;
                ui.horizontal(|ui| {
                    let aid = egui::Id::unique(("ans", &p.request_id));
                    let focused = ui.memory(|m| m.has_focus(aid));
                    let label = if qs.len() > 1 { "Send answers" } else { "Send answer" };
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, label, Btn::Primary, false).clicked() { go = true; }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            input_frame(focused, 9, Margin::symmetric(9, 4)).show(ui, |ui| {
                                let r = ui.add(egui::TextEdit::singleline(ans).id(aid).frame(egui::Frame::NONE).hint_text(if single { "Or type your own answer" } else { "Add a note, or type your own answer" }).desired_width(f32::INFINITY));
                                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) { go = true; }
                            });
                        });
                    });
                });
                if go {
                    let sel = self.qsel.get(&p.request_id).cloned().unwrap_or_default();
                    let own = ans.trim().to_string();
                    let lines: Vec<Option<String>> = qs.iter().enumerate().map(|(qi, q)| {
                        let s = sel.get(qi)?;
                        if s.is_empty() { return None; }
                        let mut idx: Vec<_> = s.iter().copied().collect(); idx.sort();
                        let labels: Vec<&str> = idx.iter().filter_map(|&oi| vstr(&q["options"][oi], "label")).collect();
                        Some(format!("{} → {}", vstr(q, "question").unwrap_or(""), labels.join(", ")))
                    }).collect();
                    if own.is_empty() && lines.iter().any(|l| l.is_none()) { self.b.toast("Answer every question, or type your own answer", true); }
                    else {
                        let mut parts: Vec<String> = lines.into_iter().flatten().collect();
                        if !own.is_empty() { parts.push(own); }
                        self.qsel.remove(&p.request_id); self.answers.remove(&p.request_id); self.answered.insert(p.request_id.clone());
                        self.b.chat_answer(id, &p.request_id, false, false, Some(&parts.join("\n")));
                    }
                }
                return;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                icon_box(ui, &p.tool);
                ui.label(RichText::new(format!("Claude wants to use {}", p.tool)).font(semibold(14.0)).color(TEXT));
                if let Some(d) = &p.description { ui.label(RichText::new(format!("· {d}")).color(DIM)); }
            });
            let detail = vstr(&p.input, "command").map(String::from)
                .or(vstr(&p.input, "content").map(|c| cut(c, 1500)))
                .or(vstr(&p.input, "new_string").map(|c| cut(c, 1500)))
                .unwrap_or_else(|| cut(&serde_json::to_string_pretty(&p.input).unwrap_or_default(), 1500));
            ui.add_space(4.0);
            egui::Frame::new().fill(Color32::from_rgba_unmultiplied(0, 0, 0, 77)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(9, 7)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(170.0).id_salt(("perm", &p.request_id)).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&p.summary).family(egui::FontFamily::Monospace).size(12.0).color(TEXT)).wrap().selectable(true));
                    if !p.summary.contains(&detail.chars().take(60).collect::<String>()) {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(&detail).family(egui::FontFamily::Monospace).size(12.0).color(DIM)).wrap().selectable(true));
                    }
                });
            });
            ui.add_space(6.0);
            let ans = self.answers.entry(p.request_id.clone()).or_default();
            let mut act: Option<(bool, bool, Option<String>)> = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if button(ui, "✓ Allow", Btn::Primary, false).clicked() { act = Some((true, false, None)); }
                if button(ui, "Always allow", Btn::Normal, false).on_hover_text("Don't ask again for this kind of action in this chat").clicked() { act = Some((true, true, None)); }
                if button(ui, "Deny", Btn::Normal, false).clicked() { act = Some((false, false, None)); }
                let aid = egui::Id::unique(("ans", &p.request_id));
                let focused = ui.memory(|m| m.has_focus(aid));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Reply", Btn::Normal, false).clicked() && !ans.trim().is_empty() { act = Some((false, false, Some(ans.clone()))); }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        input_frame(focused, 9, Margin::symmetric(9, 4)).show(ui, |ui| {
                            let r = ui.add(egui::TextEdit::singleline(ans).id(aid).frame(egui::Frame::NONE).hint_text("…or tell Claude what to do instead").desired_width(f32::INFINITY));
                            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !ans.trim().is_empty() { act = Some((false, false, Some(ans.clone()))); }
                        });
                    });
                });
            });
            if let Some((allow, always, msg)) = act { self.answers.remove(&p.request_id); self.answered.insert(p.request_id.clone()); self.b.chat_answer(id, &p.request_id, allow, always, msg.as_deref()); }
        });
    }
}

/// Reading column of the chat feed, its text size, and the gaps around messages (user message / Claude text next to tool steps).
pub(super) const MSG_COL: f32 = 740.0;
pub(super) const MSG_FONT: f32 = 15.0;
pub(super) const MSG_GAP: f32 = 32.0;
const TERM_ACC: Color32 = Color32::from_rgb(0xd9, 0x77, 0x57);
pub(super) const TEXT_GAP: f32 = 20.0;

/// Terminal look: what the user said, as a `> text` line.
fn term_user(ui: &mut egui::Ui, text: &str, maxw: f32) {
    // A huge prompt laid out in full every frame freezes the feed: show the start, note the rest.
    const SHOW_MAX: usize = 3000;
    let cut;
    let text = if text.len() > SHOW_MAX {
        let mut e = SHOW_MAX; while !text.is_char_boundary(e) { e -= 1; }
        cut = format!("{}

… {} more characters not shown here (the whole prompt was sent)", &text[..e], text.chars().count() - text[..e].chars().count());
        cut.as_str()
    } else { text };
    // Your lines sit in a tinted box with a "You" tag, so they never read like Claude's plain text.
    let w = (maxw.min(MSG_COL) - 24.0).max(120.0);
    egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
        ui.set_width(w - 24.0);
        ui.label(RichText::new("YOU").family(egui::FontFamily::Monospace).size(10.5).color(DIM));
        ui.add_space(2.0);
        ui.add(egui::Label::new(RichText::new(text).family(egui::FontFamily::Monospace).size(13.5).color(Color32::WHITE)).wrap().selectable(true));
    });
}

/// Terminal look: one tool step as `  ⎿ Verb detail`, with ✓ when done and a blinking dot while it runs.
fn term_tool(ui: &mut egui::Ui, text: &str, done: bool, working: bool, maxw: f32) {
    let (col, verb) = tool_style(text);
    let running = !done && working;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(maxw, 18.0), Sense::hover());
    let p = ui.painter().clone();
    let f = egui::FontId::monospace(12.5);
    let mut x = rect.left() + 4.0;
    let g = p.layout_no_wrap("⎿ ".into(), f.clone(), DIM2);
    let y = rect.center().y;
    p.galley(egui::Pos2::new(x, y - g.size().y / 2.0), g.clone(), DIM2); x += g.size().x;
    let vc = if !done && !working { alpha(col, 0.5) } else { col };
    let vg = p.layout_no_wrap(verb, f.clone(), vc);
    let vw = vg.size().x;
    p.galley(egui::Pos2::new(x, y - vg.size().y / 2.0), vg, vc); x += vw + 8.0;
    let detail = text.split_once(": ").map_or("", |t| t.1).replace('\n', " ");
    let mut job = egui::text::LayoutJob::single_section(detail, egui::TextFormat { font_id: f, color: if running { TEXT } else { DIM }, ..Default::default() });
    job.wrap = egui::text::TextWrapping { max_width: (rect.right() - 24.0 - x).max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let dg = ui.fonts_mut(|fo| fo.layout_job(job));
    p.galley(egui::Pos2::new(x, y - dg.size().y / 2.0), dg, DIM);
    let r = egui::Pos2::new(rect.right() - 10.0, y);
    if done { p.text(r, egui::Align2::CENTER_CENTER, "✓", egui::FontId::proportional(12.0), OK); }
    else if running { if (animate(ui, rect) * 2.0) as i64 % 2 == 0 { p.circle_filled(r, 3.0, TERM_ACC); } }
    resp.on_hover_text(text);
}

/// Terminal look: the working line at the end of the feed, `● Verb… (12s · 3 steps)` with a blinking block.
fn term_now(ui: &mut egui::Ui, current: Option<&str>, since: Option<f64>, steps: usize) {
    let t = animate(ui, ui.available_rect_before_wrap());
    let v = VERBS[(now_ms() / 5000.0) as usize % VERBS.len()];
    let mut meta = vec![];
    if let Some(s) = since { meta.push(fmt_dur((now_ms() - s) / 1000.0)); }
    if steps > 0 { meta.push(format!("{steps} step{}", if steps == 1 { "" } else { "s" })); }
    let tail = if meta.is_empty() { String::new() } else { format!(" ({})", meta.join(" · ")) };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(RichText::new(format!("● {v}…{tail}")).family(egui::FontFamily::Monospace).size(12.5).color(TERM_ACC));
        if (t * 2.0) as i64 % 2 == 0 { ui.label(RichText::new(" █").family(egui::FontFamily::Monospace).size(12.5).color(TERM_ACC)); }
        else { ui.label(RichText::new("  ").family(egui::FontFamily::Monospace).size(12.5)); }
    });
    if current.is_none() { ui.label(RichText::new("  ⎿ thinking it through").family(egui::FontFamily::Monospace).size(12.0).color(DIM2)); }
}

/// What the user said: a quiet bubble on the right of the reading column, as wide as its text, the time under it.
pub(super) fn user_bubble(ui: &mut egui::Ui, text: &str, when: &str, maxw: f32) {
    let col = maxw.min(MSG_COL);
    let (px, py) = (16.0, 11.0);
    let font = egui::FontId::proportional(MSG_FONT);
    let wrap = (col * 0.85 - px * 2.0).max(80.0);
    // A huge prompt laid out in full every frame freezes the feed (no scrolling): show the start, note the rest.
    const SHOW_MAX: usize = 3000;
    let cut;
    let text = if text.len() > SHOW_MAX {
        let mut e = SHOW_MAX; while !text.is_char_boundary(e) { e -= 1; }
        cut = format!("{}\n\n… {} more characters not shown here (the whole prompt was sent)", &text[..e], text.chars().count() - text[..e].chars().count());
        cut.as_str()
    } else { text };
    let w = if text.len() > 600 { wrap } else { (ui.painter().layout(text.to_string(), font.clone(), TEXT, wrap).size().x.ceil() + 1.0).min(wrap) };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space((col - w - px * 2.0).max(0.0));
        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(14)).inner_margin(Margin::symmetric(px as i8, py as i8)).show(ui, |ui| {
            ui.set_width(w);
            ui.add(egui::Label::new(RichText::new(text).font(font).color(TEXT)).wrap().selectable(true));
        });
    });
    ui.add_space(-1.0);
    ui.allocate_ui_with_layout(Vec2::new(col, 14.0), Layout::right_to_left(Align::Center), |ui| { ui.add_space(4.0); ui.label(RichText::new(when).size(11.0).color(DIM2)); });
}

/// "45s", "12m", "3h 05m", "2d 4h".
pub(super) fn fmt_dur(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s < 60 { format!("{s}s") } else if s < 3600 { format!("{}m", s / 60) } else if s < 86400 { format!("{}h {:02}m", s / 3600, s % 3600 / 60) } else { format!("{}d {}h", s / 86400, s % 86400 / 3600) }
}

/// The chat's mission HUD: big coloured stat tiles for what Claude has done, and a bar with the mix of it.
pub(super) fn hud(ui: &mut egui::Ui, s: &SessionView, feed: &FeedView, ready: bool, working: bool) {
    let st = if ready { feed.stats.clone() } else { Default::default() };
    let plus = if st.partial { "+" } else { "" };
    let n = |v: usize| format!("{v}{plus}");
    let start = if s.started_at > 0.0 { s.started_at } else { st.first_ts };
    let end = if working { now_ms() } else { s.last_ts.max(start) }; // stops ticking once Claude is done
    let time = if start > 0.0 { fmt_dur((end - start) / 1000.0) } else { "—".into() };
    let mut tiles: Vec<(&str, String, String, Color32, String)> = vec![
        ("Time", time, if working { "so far" } else { "total" }.into(), YOU, "How long this session has been going".into()),
        ("Commands", n(st.commands), String::new(), OK, "Shell commands Claude ran".into()),
        ("Files changed", n(st.files_changed), format!("{} edits", st.edits), ACCENT2, "Different files Claude edited or wrote".into()),
        ("Files read", n(st.files_read), format!("{} reads", st.reads), BUSY, "Different files Claude opened".into()),
    ];
    if let Some((o, i)) = s.tokens_today { tiles.push(("Tokens today", fmt_tokens(o), "out".into(), MAYBE, format!("{} out / {} in today", fmt_tokens(o), fmt_tokens(i)))); }
    if let Some(c) = s.context_pct { tiles.push(("Context", format!("{}%", c.round()), "used".into(), bar_color(c), "How full Claude's memory of this chat is".into())); }
    if !feed.subagents.is_empty() {
        let run = feed.subagents.iter().filter(|a| a.state == "running").count();
        tiles.push(("Agents", feed.subagents.len().to_string(), if run > 0 { format!("{run} running") } else { String::new() }, PINK, "Helper agents this session started".into()));
    }
    tiles.push(("Searches", n(st.searches + st.web), if st.web > 0 { format!("{} web", st.web) } else { String::new() }, CYAN, "Code and file searches, plus web lookups".into()));
    let gap = 8.0;
    let avail = ui.available_width();
    // One row only (a second row would eat the feed in small windows): drop tiles from the end, least important last in the list.
    let fit = (((avail + gap) / (100.0 + gap)).floor() as usize).max(1);
    tiles.truncate(fit);
    let per_row = tiles.len() as f32;
    let w = ((avail - gap * (per_row - 1.0)) / per_row).floor();
    let note = if st.partial { "\n(Long chat: counts cover its most recent part, hence the +.)" } else { "" };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
        for (label, value, sub, col, tip) in &tiles {
            stat_tile(ui, w, label, value, sub, *col).on_hover_text(format!("{tip}{note}"));
        }
    });
    let parts = [(st.commands as f32, OK, "commands"), (st.reads as f32, BUSY, "reads"), (st.edits as f32, ACCENT2, "edits"),
        (st.searches as f32, CYAN, "searches"), (st.web as f32, MAYBE, "web"), (st.agents as f32, PINK, "agents"), (st.other as f32, YOU, "other")];
    if parts.iter().any(|p| p.0 > 0.0) { ui.add_space(6.0); mix_bar(ui, &parts); }
}

/// The live "what Claude is doing now" card at the end of the timeline, with orbiting sparks around the avatar.
pub(super) fn now_card(ui: &mut egui::Ui, current: Option<&str>, since: Option<f64>, steps: usize, maxw: f32) -> egui::Pos2 {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 9.0;
        let av = avatar(ui, 28.0, true);
        orbiters(ui, av.center(), 21.0, [BUSY, MAYBE, ACCENT2]);
        let r = egui::Frame::new().fill(alpha(BUSY, 0.08)).stroke(Stroke::new(1.0, alpha(BUSY, 0.5))).corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(14, 10)).shadow(Shadow { offset: [0, 0], blur: 28, spread: 0, color: alpha(BUSY, 0.22) })
            .show(ui, |ui| ui.vertical(|ui| {
                ui.set_width((maxw * 0.96 - 37.0 - 28.0).clamp(180.0, 620.0));
                ui.spacing_mut().item_spacing.y = 5.0;
                ui.horizontal(|ui| {
                    let v = VERBS[(now_ms() / 5000.0) as usize % VERBS.len()];
                    let t = animate(ui, ui.min_rect());
                    let shine = ((t * std::f32::consts::PI).sin() * 0.5 + 0.5) * 0.8;
                    ui.label(RichText::new(format!("{v}…")).font(bold(16.0)).color(Color32::from_rgb(0xa5, 0xd3, 0xff).lerp_to_gamma(Color32::WHITE, shine)));
                    dots(ui);
                });
                match current {
                    Some(cur) => {
                        let (col, verb) = tool_style(cur);
                        ui.horizontal(|ui| {
                            pill(ui, &verb, col, true);
                            let d = cur.split_once(": ").map_or(cur, |x| x.1).replace('\n', " ");
                            ui.add(egui::Label::new(RichText::new(d).size(12.0).color(TEXT).family(egui::FontFamily::Monospace)).truncate());
                        });
                    }
                    None => { ui.label(RichText::new("Thinking it through").size(12.5).color(DIM)); }
                }
                let mut meta = vec![];
                if let Some(t) = since { meta.push(format!("⏱ this turn {}", fmt_dur((now_ms() - t) / 1000.0))); }
                if steps > 0 { meta.push(format!("{steps} step{} so far", if steps == 1 { "" } else { "s" })); }
                if !meta.is_empty() { ui.label(RichText::new(meta.join("   ·   ")).size(11.5).color(DIM)); }
            })).response.rect;
        sweep(ui, r);
        av.center()
    }).inner
}

/// Tool glyph in a tinted box, coloured like its timeline node.
pub(super) fn icon_box(ui: &mut egui::Ui, tool: &str) {
    let (col, _) = tool_style(tool);
    let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
    ui.painter().rect(r, 6.0, alpha(col, 0.2), Stroke::new(1.0, alpha(col, 0.6)), egui::StrokeKind::Inside);
    tool_icon(ui.painter(), r.center(), tool, col.lerp_to_gamma(Color32::WHITE, 0.45));
}

/// Rounded suggestion pill on the new-chat screen (CSS .suggest button).
pub(super) fn suggestion(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(12.5), DIM);
    let (rect, resp) = ui.allocate_exact_size(g.size() + Vec2::new(26.0, 10.0), Sense::click());
    let h = resp.hovered();
    let rect = if h { rect.translate(Vec2::new(0.0, -1.0)) } else { rect };
    ui.painter().rect(rect, rect.height() / 2.0, white(if h { 0.06 } else { 0.04 }), Stroke::new(1.0, if h { alpha(ACCENT, 0.65) } else { LINE2 }), egui::StrokeKind::Inside);
    ui.painter().galley_with_override_text_color(rect.center() - g.size() / 2.0, g, if h { TEXT } else { DIM });
    if h { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    resp
}


/// 24 hourly bars with the web's orange gradient (CSS .spark).
pub(super) fn sparkline(ui: &mut egui::Ui, hourly: &[u64; 24]) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(132.0, 30.0), Sense::hover());
    let max = (*hourly.iter().max().unwrap_or(&1)).max(1) as f32;
    let gap = 2.0;
    let w = (rect.width() - gap * 23.0) / 24.0;
    let p = ui.painter();
    for (i, &v) in hourly.iter().enumerate() {
        let h = ((v as f32 / max) * rect.height()).max(rect.height() * 0.06);
        let x = rect.left() + i as f32 * (w + gap);
        let bar = egui::Rect::from_min_max(egui::pos2(x, rect.bottom() - h), egui::pos2(x + w, rect.bottom()));
        let a = if i == 23 { 1.0 } else { 0.8 };
        if i == 23 { p.rect_filled(bar.expand(2.0), 3.0, alpha(ACCENT2, 0.25)); }
        let mut m = egui::Mesh::default();
        m.colored_vertex(bar.left_top(), alpha(ACCENT2, a)); m.colored_vertex(bar.right_top(), alpha(ACCENT2, a));
        m.colored_vertex(bar.right_bottom(), alpha(ACCENT, a)); m.colored_vertex(bar.left_bottom(), alpha(ACCENT, a));
        m.add_triangle(0, 1, 2); m.add_triangle(0, 2, 3);
        p.add(egui::Shape::mesh(m));
    }
}
