// An open chat: its feed, pending permission/question cards, the HUD and the "now" card.
use super::*;
use crate::transcript::FeedItem;

/// The slot's view is no longer the chat `id`.
fn left_chat(view: Option<&Sel>, id: &str) -> bool { !matches!(view, Some(Sel::Session(x)) if x == id) }

impl Ui {
    // ---------- session detail ----------
    pub(super) fn detail(&mut self, ui: &mut egui::Ui, snap: &Snapshot, id: &str, cx: &mut crate::home::DockCx) {
        // The tab shown in this pane: None = the chat itself, else one of its inspector tabs, drawn here in place of the feed.
        let active = self.chat_tab.get(&self.cur_pane).copied();
        let mut feed = self.b.feed_for(id);
        let built = feed.session_id == id;
        if built { self.keep_feed(id, &feed); } else if let Some(f) = self.seen_feed(id) { feed = f; }
        if let Some(which) = self.demo.as_deref().filter(|d| *d != "many") { feed = Arc::new(demo_feed(&feed, id, which)); }
        if id.starts_with("home-") { feed = Arc::new(public_feed(snap, id)); } // public mode: a made-up conversation
        let s = snap.sessions.iter().find(|s| s.session_id == id).cloned();
        // A feed built before this selection is stale: its text shows at once (`has_feed`), but its pending cards may be answered by now. They wait
        // for a newer version; fall back after one backend cycle (poke → build_state → build_feed) in case it had nothing new to rebuild (its
        // change key didn't move).
        let fresh = self.sel_mark.get(&self.cur_pane).is_none_or(|(v, at)| feed.version > *v || at.elapsed() > Duration::from_millis(400));
        let has_feed = !feed.session_id.is_empty();
        let ready_feed = feed.session_id == id && fresh && (built || self.demo.is_some() || self.prefs.public);
        if has_feed && !ready_feed { ui.ctx().request_repaint_after(Duration::from_millis(200)); }
        if ready_feed {
            // Forget answers/selections/answered marks for this session's requests that are no longer pending.
            let pending: HashSet<&str> = feed.chat.iter().flat_map(|c| c.pending.iter().map(|p| p.request_id.as_str())).collect();
            let gone: Vec<String> = self.req_owner.iter().filter(|(r, o)| o.as_str() == id && !pending.contains(r.as_str())).map(|(r, _)| r.clone()).collect();
            for r in gone { self.req_owner.remove(&r); self.answers.remove(&r); self.qsel.remove(&r); self.answered.remove(&r); }
        }
        let chat = if ready_feed { feed.chat.clone() } else { feed.chat.clone().map(|c| ChatView { pending: vec![], ..c }) };
        // (no feed yet: what the chat list says, so Ctrl+Enter still queues and Stop is there)
        let busy = chat.as_ref().map_or_else(|| !has_feed && s.as_ref().is_some_and(|s| s.is_our_chat && s.live && s.level == Level::Busy), |c| c.busy);
        let name = s.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| "Session".into());
        let working = turn_running(chat.as_ref().map(|c| c.busy), s.as_ref().map(|s| (s.live, s.level)));
        // Waiting on you (a permission card or question) wins over working: the chat is still mid-turn then.
        let asking_you = chat.as_ref().is_some_and(|c| c.pending.iter().any(|p| !self.answered.contains(&p.request_id))) || s.as_ref().is_some_and(|s| s.level == Level::You);
        let level = if asking_you { Level::You } else if working { Level::Busy } else { s.as_ref().map_or(Level::Done, |s| s.level) };

        // Header: one row shared with the inspector (`home_inspector::chat_head`: dot, name, state, tabs, facts, ⋯, ✕), then the controls.
        let (pname, parea) = cx.l.chat(id).map(|c| (c.project_name.clone(), c.area.clone())).unwrap_or_default();
        egui::Panel::top("dhead").show_separator_line(false).frame(egui::Frame::new()).show(ui, |ui| {
            let st = if has_feed { feed.stats.clone() } else { Default::default() };
            let model = feed.model.as_deref().filter(|_| has_feed).or(s.as_ref().and_then(|s| s.model.as_deref()));
            let facts = crate::home_inspector::head_facts(&pname, &parea, model, s.as_ref().and_then(|s| s.context_pct), s.as_ref().and_then(|s| crate::util::chat_spend(s.cost_usd, s.tokens_total)));
            // Branch, time, commands, files changed, folder: the facts' hover.
            let hover = s.as_ref().map(|s| {
                let plus = if st.partial { "+" } else { "" };
                let start = if s.started_at > 0.0 { s.started_at } else { st.first_ts };
                let end = if working { now_ms() } else { s.last_ts.max(start) }; // stops ticking once Claude is done
                let mut v = Vec::new();
                if let Some(b) = s.branch.as_deref().filter(|b| !b.is_empty()) { v.push(format!("branch: {b}")); }
                if start > 0.0 { v.push(fmt_dur((end - start) / 1000.0)); }
                if st.commands > 0 { v.push(format!("{}{plus} cmds", st.commands)); }
                if st.files_changed > 0 { v.push(format!("{}{plus} files", st.files_changed)); }
                if !s.cwd.is_empty() { v.push(s.cwd.clone()); }
                crate::home_inspector::join_facts(&v)
            }).unwrap_or_default();
            let state = s.as_ref().map(|s| (s.label.clone(), level_color(s.level)));
            let head = crate::home_inspector::Head { dot: level_color(level), title: &name, state, facts, hover, ctl: Some(self.pane_moves), float: self.pane_float, grab: !self.pane_float && !self.pane_solo };
            let alive = chat.as_ref().is_some_and(|c| c.alive);
            let out = crate::home_inspector::chat_head(ui, &head, active, |ui| {
                use crate::home_inspector::menu_row;
                let Some(s) = &s else { return };
                if menu_row(ui, "Open folder", !s.cwd.is_empty()) { self.b.open_folder(&s.cwd); }
                if menu_row(ui, "Copy id", true) { ui.ctx().copy_text(s.session_id.clone()); self.b.toast("Session id copied", false); }
                if let Some(cur) = s.branch.as_deref().filter(|_| s.is_our_chat || !s.live) { self.git_rows(ui, id, &s.cwd, cur); }
                if alive && menu_row(ui, "Stop chat (type to it again to pick it back up)", true) { self.close_chat(ui.ctx(), id); }
            });
            // A click on a tab shows it here, in place of the feed ("Chat" brings the feed back); a copy of that tab pulled out
            // earlier comes back with it. A tab's label held down is the start of a possible drag (`dock::Drag`): dropped somewhere,
            // it becomes a pane of its own; "Chat" held down drags this pane.
            let slot = self.cur_pane;
            match out.tab {
                Some(None) => { self.chat_tab.remove(&slot); }
                Some(Some(t)) => self.show_tab_here(id, t),
                None => {}
            }
            let mut ctl = out.ctl;
            match out.tab_grab {
                Some(None) => ctl.grab = true,
                Some(Some(t)) => self.grab(dock::Held::Tab(id.to_string(), t)),
                None => {}
            }
            self.take_ctl(ctl);
            // A background run's or closed terminal session's own buttons, on the Chat tab; any other chat has none (no empty row then).
            if active.is_some() { return; }
            let to_type = |s: &SessionView| s.is_our_chat || !s.live;
            if let Some(s) = s.as_ref().filter(|s| s.bg_id.is_some() || (!s.live && !s.is_our_chat) || (s.remote_url.is_some() && to_type(s))) {
                egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 8, bottom: 8 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    if let Some(bg) = &s.bg_id {
                        if s.live && button(ui, "⤵ Continue here", Btn::Primary, false).on_hover_text("Stop the background run and continue it as a chat here").clicked() { self.b.take_over(bg, &s.session_id, &s.cwd, &s.name); }
                        if s.live && button(ui, "⌨ Open in terminal", Btn::Normal, false).clicked() { self.b.attach(bg, &s.cwd, &s.name); }
                        if button(ui, "📜 Terminal output", Btn::Normal, false).on_hover_text("Terminal output of this background run").clicked() { self.logs = Some(bg.clone()); self.b.fetch_logs(bg); }
                        if s.live && button(ui, "■ Stop", Btn::Danger, false).clicked() { self.b.stop_bg(bg); }
                    }
                    if let Some(u) = s.remote_url.as_ref().filter(|_| to_type(s)) { if button(ui, "Reply on claude.ai", Btn::Normal, false).on_hover_text("Reply to this terminal session from the browser").clicked() { self.b.open_url(u); } }
                    if !s.live && !s.is_our_chat && button(ui, "⌨ Resume in terminal", Btn::Normal, false).clicked() { self.b.resume_in_terminal(&s.session_id, &s.cwd, &s.name); }
                });
                });
            }
        });

        if let Some(t) = active {
            // Public mode: the home view's own demo snapshot lacks the made-up edits (`public_code`).
            let tab_snap = if self.prefs.public && self.demo.is_none() { snap } else { cx.snap };
            let out = crate::home_inspector::show_tab(ui, tab_snap, cx.asks, cx.st, cx.l, id, t, cx.now);
            cx.acts.extend(out);
            return;
        }

        // Can you type here? Our chats, closed sessions, and finished background runs, yes. Live terminals, no.
        let can_type = match &s {
            Some(s) => s.is_our_chat || !s.live,
            None => true,
        };

        // Composer + pending prompts at the bottom.
        let under_head = ui.available_height();
        let narrow = ui.available_width() < crate::home::CTL_COMPACT_W;
        let project = cx.l.chat(id).map(|c| c.project.clone()).unwrap_or_default();
        egui::Panel::bottom("composer").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 8, bottom: 14 })).show(ui, |ui| {
            if let Some(c) = &chat {
                let pending: Vec<_> = c.pending.iter().filter(|p| !self.answered.contains(&p.request_id)).cloned().collect();
                if !pending.is_empty() {
                    // Tall prompts (long commands, several questions) scroll here instead of pushing the composer off-screen.
                    // In a low window they stop where the composer needs its room, so nothing is drawn over the header.
                    let max_h = (ui.ctx().content_rect().height() * 0.5).max(160.0).min(under_head - 166.0).max(100.0); // the composer and its "Next:" chips
                    egui::ScrollArea::vertical().id_salt(("pending", id)).max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                        for p in &pending {
                            self.req_owner.insert(p.request_id.clone(), id.to_string());
                            self.pending_card(ui, id, p, max_h); ui.add_space(9.0);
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
                // A long normal chat (not a board step's, which ends on its own): every message re-reads the whole context, so say so once it's big.
                let step_chat = s.as_ref().is_some_and(|s| s.board_step.is_some()) && self.demo.as_deref() != Some("long");
                if can_type && !busy && !step_chat && c.context > crate::chat::size_limit(CONTEXT_HINT, c.window) {
                    // One row: the button right, the text left of it (wraps in a narrow pane; the row grows with it).
                    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if button(ui, "Compact", Btn::Ghost, false).on_hover_text("Send /compact: Claude sums up the conversation so far and carries on from the summary").clicked() {
                            self.b.chat_send(Some(id), "/compact", vec![], s.as_ref().map(|s| s.cwd.as_str()), None, None, vec![], id);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(format!("{} of context: every message re-reads it. A new chat, or Compact, makes each next one cheaper.", tok_short(c.context))).size(11.5).color(DIM)).wrap());
                        });
                    });
                    ui.add_space(4.0);
                }
            }
            // What the chat needs from you, in its own words (a pending request has its card above instead).
            if let Some(s) = &s {
                let ask = crate::home_inspector::chat_ask(s, cx.asks, snap.stopped_early.contains(id), chat.as_ref().is_some_and(|c| !c.pending.is_empty()), busy);
                if let Some(a) = ask { crate::home_inspector::chat_ask_box(ui, s, &a); }
            }
            if can_type {
                // The project's saved prompts as "Next:" chips: a click fills the box.
                if let Some(t) = crate::home_inspector::next_chips(ui, &project) { self.drafts.insert(id.to_string(), t); self.focus_composer = true; }
                // The chat's pickers sit in the box's bar, next to Send, where they take effect (picked here, applied after the borrow of self).
                let pickers = ChatPickers { id, mode: chat.as_ref().map(|c| c.permission_mode.clone()), s: s.as_ref(), running_model: chat.as_ref().and_then(|c| c.model.clone()), default_credit: self.api_chat_credit, projects: &snap.projects };
                let mut pick = None;
                let sent = self.composer(ui, id, busy, busy, |ui| pick = pickers.show(ui, narrow, busy));
                match pick {
                    Some(ChatPick::Mode(v)) => self.b.set_chat_mode(id, v),
                    Some(ChatPick::Model(v)) => self.b.set_chat_model(id, &v),
                    Some(ChatPick::Effort(v)) => self.b.set_chat_effort(id, v),
                    Some(ChatPick::Billing(v)) => self.b.set_chat_billing(id, v),
                    Some(ChatPick::Dirs(DirAct::Add)) => self.pick_folders(ui.ctx(), Some(id.to_string())),
                    Some(ChatPick::Dirs(DirAct::Set(_, l))) => self.b.set_chat_dirs(id, l),
                    Some(ChatPick::Dirs(DirAct::None)) | None => {}
                }
                if sent {
                    let text = self.drafts.remove(id).unwrap_or_default();
                    let text = self.with_paths(id, text);
                    let images = self.attach.remove(id).unwrap_or_default();
                    let cwd = s.as_ref().map(|s| s.cwd.as_str());
                    let t = text.trim();
                    let cmd = |c: &str| t.strip_prefix(c).filter(|r| r.is_empty() || r.starts_with(char::is_whitespace));
                    if cmd("/stop").is_some() { self.b.chat_interrupt(id); }
                    else if let Some(rest) = cmd("/now") {
                        if rest.trim().is_empty() && images.is_empty() { self.b.toast("Type the message after /now", false); self.drafts.insert(id.to_string(), text); }
                        else { self.b.chat_send_now_interrupting(id, rest.trim(), images, cwd, id); }
                    }
                    // Busy chat: Enter goes into the running turn with a quick side reply; Ctrl+Enter (or Ctrl+click Send) waits for the turn to end.
                    else if busy && ui.input(|i| i.modifiers.command) { self.b.chat_queue(id, &text, images, cwd, id); }
                    else { self.b.chat_send(Some(id), &text, images, cwd, None, None, vec![], id); }
                }
            } else if let Some(s) = &s {
                let (msg, why) = if s.bg_id.is_some() { ("Running in the background. Continue here to type to it.", "Continue here (top of this chat) moves it into Catz Code; its conversation carries over.") }
                    else { ("Open in a terminal window. Type there, or close it to reply here.", "Two Claudes can't share one conversation at once. Once you close that window you can type to it here.") };
                egui::Frame::new().fill(white(0.025)).stroke(Stroke::new(1.0, LINE2)).corner_radius(CornerRadius::same(12)).inner_margin(Margin { left: 14, right: 8, top: 7, bottom: 7 }).show(ui, |ui| {
                    // One row: the button right, the text left of it (wraps in a narrow pane; the row grows with it).
                    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if let Some(u) = &s.remote_url { if button(ui, "Reply on claude.ai", Btn::Normal, false).on_hover_text("Reply to this terminal session from the browser").clicked() { self.b.open_url(u); } }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| { ui.add(egui::Label::new(RichText::new(msg).size(13.0).color(DIM)).wrap()).on_hover_text(why); });
                    });
                });
            }
        });

        // Subagents: one line above the card / message box; a click opens the list over it.
        // A prompt waiting for an answer comes first: with too little room left above it the line is left out.
        let over_composer = ui.available_height();
        if has_feed && !feed.subagents.is_empty() && over_composer >= 90.0 {
            egui::Panel::bottom("agents").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 4, bottom: 0 })).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                if self.agents_open {
                    egui::Frame::new().fill(white(0.025)).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical().max_height((over_composer - 66.0).clamp(24.0, 200.0)).id_salt(("agents_scroll", id)).show(ui, |ui| {
                            for a in &feed.subagents {
                                ui.horizontal_wrapped(|ui| {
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
                }
                if agents_line(ui, id, &feed.subagents, self.agents_open).clicked() { self.agents_open = !self.agents_open; }
            });
        }

        // Feed. The chat was just opened and has none yet: the text that was here stays for these few frames, as a picture (nothing in it can be clicked).
        let frame = ui.ctx().cumulative_frame_nr();
        let held = if has_feed { None } else { self.held_chat(frame) };
        let old_id = held.as_ref().map(|h| h.0.clone());
        let id = old_id.as_deref().unwrap_or(id);
        let (feed, has_feed, chat, s, working) = match held {
            Some((_, f)) => {
                ui.visuals_mut().disabled_alpha = 1.0; ui.disable();
                ui.ctx().request_repaint_after(Duration::from_millis(50));
                let (c, s) = (f.chat.clone(), snap.sessions.iter().find(|s| s.session_id == id).cloned());
                let working = turn_running(c.as_ref().map(|c| c.busy), s.as_ref().map(|s| (s.live, s.level)));
                (f, true, c, s, working)
            }
            None => (feed, has_feed, chat, s, working),
        };
        if has_feed { self.feed_drawn.insert(self.cur_pane, (id.to_string(), frame)); }
        let live_file = cx.st.code_live.get(id).filter(|l| working && crate::ui::code_view::writes_file(l)).cloned();
        if live_file.is_none() && !cx.st.code_live.contains_key(id) { cx.st.code.forget_typed(id); }
        let cwd = s.as_ref().map(|s| s.cwd.clone()).unwrap_or_default();
        // Not `asking_you`: that is also true after a finished turn that ended on a question.
        let under_way = working || chat.as_ref().is_some_and(|c| !c.pending.is_empty()) || s.as_ref().is_some_and(|s| s.wait == Wait::Ok);
        let mut files_act: Option<FilesAct> = None; // a click on a "files changed" line
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 10, top: 4, bottom: 0 })).show(ui, |ui| {
            let mut drawn_at = 0.0;
            let out = egui::ScrollArea::vertical().id_salt(("feed", id)).stick_to_bottom(true).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                drawn_at = viewport.min.y;
                ui.set_width(ui.available_width() - 8.0);
                let origin = ui.cursor().top();
                if self.row_cache.len() > 4000 { self.row_cache.clear(); }
                if !has_feed && self.sel_mark.get(&self.cur_pane).is_some_and(|m| m.1.elapsed() < FEED_WAIT) { ui.ctx().request_repaint_after(FEED_WAIT); return; } // (no word that only flashes)
                if !has_feed { ui.horizontal(|ui| { avatar(ui, 28.0, true); ui.label(RichText::new("Loading…").color(DIM)); }); return; }
                if feed.feed.is_empty() && chat.as_ref().is_none_or(|c| !c.busy) { ui.label(RichText::new("No messages yet.").italics().color(DIM2)); }
                let maxw = ui.available_width();
                // The timeline rail goes under everything: reserve its slot now, fill it once the node positions are known.
                let rail = ui.painter().add(egui::Shape::Noop);
                let mut nodes: Vec<Option<(egui::Pos2, Color32)>> = Vec::with_capacity(feed.feed.len() + 1); // None breaks the rail
                let (mut prev_tool, mut prev_user) = (false, false);
                // egui drops a text selection as soon as a label holding one of its ends is not drawn on screen. While text is
                // selected, the rows it may span (every row seen on screen since it began) are laid out even when scrolled away,
                // invisible and click-through, so both ends stay reached and copy gets the whole text.
                let sel_key = ui.scope_id().with(("feed_sel", id));
                let selecting = ui.ctx().plugin::<egui::text_selection::LabelSelectionState>().lock().has_selection();
                let sel: Option<(usize, usize)> = if selecting { ui.data(|d| d.get_temp(sel_key)) } else { None };
                let mut seen: Option<(usize, usize)> = None;
                let on_screen = |y: f32, h: f32| y < viewport.max.y && y + h > viewport.min.y;
                let keep = |i: usize| sel.is_some_and(|(lo, hi)| (lo..=hi).contains(&i));
                // Finished runs of tool steps are one line each (a click opens it).
                let failed = failed_steps(snap, id);
                let folds = folds(&feed.feed, &failed, &self.steps_open, under_way);
                let mut next_fold = folds.iter().peekable();
                let mut fold: Option<&Fold> = None;
                let secs_of = |m: &FeedItem| m.tool_id.as_ref().and_then(|t| chat.as_ref().and_then(|c| c.tool_secs.get(t))).copied();
                let note = |i: usize, s: &mut Option<(usize, usize)>| *s = Some(s.map_or((i, i), |(lo, hi)| (lo.min(i), hi.max(i))));
                // What each finished turn changed: a line under it, so before the item that follows its last one.
                let turns = self.turns_of(id, &feed, snap.code.get(id));
                let mut next_turn = turns.iter().peekable();
                for (i, m) in feed.feed.iter().enumerate() {
                    // Two automatic ids at every item, line or not (as for the fold lines below).
                    match next_turn.next_if(|t| t.end + 1 == i) { Some(t) => files_act = self.files_line(ui, snap, id, s.as_ref(), t, maxw).or(files_act.take()), None => ui.skip_ahead_auto_ids(2) }
                    let (is_tool, is_user) = (matches!(m.kind, FeedKind::Tool), matches!(m.kind, FeedKind::User));
                    // Tool steps stay tight; text gets air around it, most of it around what the user said.
                    // A quick side reply (`done` on a Claude line, `Backend::with_asides`) sits close under the message it answers.
                    let side_reply = m.done && m.kind == FeedKind::Claude && prev_user;
                    if i > 0 { ui.add_space(if is_tool && prev_tool { 0.0 } else if side_reply { 10.0 } else if is_user || prev_user { 22.0 } else { 10.0 }); }
                    (prev_tool, prev_user) = (is_tool, is_user);
                    // Every item uses up two more automatic ids, drawn or not: folding a run must not change the ids of the rows after it
                    // (a text selection there would be lost).
                    if fold.is_some_and(|f| !f.run.contains(&i)) { fold = None; }
                    match next_fold.next_if(|f| f.run.start == i) {
                        Some(f) => {
                            fold = Some(f);
                            let first = f.run.clone().find_map(|k| feed.feed[k].tool_id.as_deref()).unwrap_or_default();
                            let text = || fold_text(&f.done.iter().map(|&k| (feed.feed[k].text.as_str(), secs_of(&feed.feed[k]))).collect::<Vec<_>>());
                            let r = fold_line(ui, egui::Id::unique(("steps", self.cur_pane, id, first)), text, f.open, maxw);
                            if r.clicked() {
                                for t in f.run.clone().filter_map(|k| feed.feed[k].tool_id.as_ref()) { if f.open { self.steps_open.remove(t); } else { self.steps_open.insert(t.clone()); } }
                                // At the end of the feed the view sticks there, and the opened steps would push the line out of sight.
                                ui.scroll_to_rect(r.rect, None);
                            }
                        }
                        None => ui.skip_ahead_auto_ids(1),
                    }
                    if fold.is_some_and(|f| !f.open && f.done.contains(&i)) { ui.skip_ahead_auto_ids(1); nodes.push(None); continue; }
                    let key = { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); let secs = secs_of(m);
                        (id, i, &m.text, m.done, is_tool && working, maxw as i32 / 4, is_tool, is_user, secs.map(f64::to_bits), feed.pics.get(&i).map_or(0, Vec::len)).hash(&mut h); h.finish() };
                    // Known height and well outside the viewport: reserve the space instead of laying it out (and parsing its Markdown) every frame.
                    let y = ui.cursor().top() - origin;
                    let cached = self.row_cache.get(&key).copied();
                    let hide = keep(i) && cached.is_some_and(|(hgt, _)| !on_screen(y, hgt));
                    if let Some((hgt, node)) = cached.filter(|(hgt, _)| !keep(i) && (y + hgt < viewport.min.y - 600.0 || y > viewport.max.y + 600.0)) {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(1.0, hgt), Sense::hover());
                        nodes.push(node.map(|(d, c)| (r.min + d, c)));
                        continue;
                    }
                    // Same ids as when shown (no extra scope); unclipped so egui sees its labels, painting nothing, taking no clicks.
                    let out = ui.push_id(i, |ui| { if hide { ui.set_clip_rect(egui::Rect::EVERYTHING); ui.set_opacity(0.0); ui.disable(); } match m.kind {
                        FeedKind::User => { term_user(ui, &m.text, feed.pics.get(&i).map_or(&[][..], Vec::as_slice), maxw); None }
                        FeedKind::Claude => { self.claude_text(ui, &m.text, maxw); None }
                        FeedKind::Tool => { let bad = m.tool_id.as_deref().is_some_and(|t| failed.contains(t)); term_tool(ui, &m.text, m.done, bad, working, secs_of(m), if fold.is_some() { TEXT_X + 10.0 } else { 0.0 }, maxw); None }
                    } });
                    if on_screen(y, out.response.rect.height()) { note(i, &mut seen); }
                    let (node, top) = (out.inner, out.response.rect.min);
                    self.row_cache.insert(key, (out.response.rect.height(), node.map(|(p, c)| (p - top, c))));
                    nodes.push(node);
                }
                if let Some(t) = next_turn.next().filter(|_| !under_way) { files_act = self.files_line(ui, snap, id, s.as_ref(), t, maxw).or(files_act.take()); }
                // Selecting: widen what the selection may span by what is on screen now. Not selecting: start from what is on screen.
                let span = match (sel, seen) { (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))), (a, b) => a.or(b) };
                ui.data_mut(|d| match span { Some(s) => { d.insert_temp(sel_key, s); } None => { d.remove::<(usize, usize)>(sel_key); } });
                let draft = chat.as_ref().map(|c| c.draft.clone()).filter(|d| !d.is_empty());
                let asking = chat.as_ref().is_some_and(|c| !c.pending.is_empty());
                let mut shown = draft.is_some();
                if let Some(d) = draft {
                    ui.add_space(8.0);
                    self.claude_text(ui, &d, maxw);
                    nodes.push(None);
                }
                // The file Claude is writing right now, typed out as it streams (the same view as the Code tab's end).
                if let Some(l) = live_file.as_ref() {
                    ui.add_space(8.0);
                    crate::ui::code_view::live_box(ui, &mut cx.st.code, id, &cwd, l, (maxw - 8.0).min(MSG_COL + 160.0));
                    nodes.push(None);
                    shown = true;
                }
                // Stays under streaming text too, so the turn's time and tokens are always in view while it works.
                if working && !asking {
                    ui.add_space(8.0);
                    let turn = feed.feed.iter().rposition(|f| f.kind == FeedKind::User && !f.done); // not a message sent mid-turn (an aside)
                    let since = turn.map(|i| feed.feed[i].ts).filter(|t| *t > 0.0);
                    // Steps this turn; unknown (0, hidden) when the turn started before the loaded part of the feed.
                    let steps = turn.map_or(0, |i| feed.feed[i + 1..].iter().filter(|f| f.kind == FeedKind::Tool).count());
                    let current = feed.feed.iter().rev().take_while(|f| f.kind == FeedKind::Tool).find(|f| !f.done).map(|f| f.text.clone());
                    term_now(ui, current.as_deref(), since, steps, s.as_ref().and_then(|s| crate::util::chat_spend(s.cost_usd, s.tokens_total)), chat.as_ref().and_then(|c| c.turn_tokens).map_or(0, |t| t.1), shown); nodes.push(None);
                }
                let mut shapes = vec![];
                for w in nodes.windows(2) { if let [Some((a, ca)), Some((b, cb))] = w { shapes.push(rail_segment(*a, *ca, *b, *cb, 0.0)); } }
                ui.painter().set(rail, egui::Shape::Vec(shapes));
                ui.add_space(14.0);
            });
            // The scroll area sticks to the end only after drawing: a chat just opened would show its top for one frame. Draw this frame again.
            if (out.state.offset().y - drawn_at).abs() > out.inner_rect.height() { ui.ctx().request_discard("the chat's feed jumped to its end"); }
        });
        match files_act {
            Some(FilesAct::Review) => self.show_tab_here(id, crate::home_layout::Tab::Code),
            Some(FilesAct::Commit(project, paths)) => if let Some(st) = snap.git.get(&project) { self.git_commit_files(&project, st, &paths); },
            Some(FilesAct::Push(text)) => self.send_push(id, &cwd, &text),
            None => {}
        }
    }

    /// After each frame. `asked` = the chat whose building row was clicked: its pane (open by now) shows its Console, if a command there has live
    /// output and no pane of its own shows it already. `own` = the slots and chats that were switched so: the next chat in such a slot starts on its feed.
    pub fn output_tab(&mut self, own: &mut Vec<(usize, String)>, asked: Option<String>) {
        let t = crate::home_layout::Tab::Commands;
        own.retain(|(i, id)| {
            if self.chat_tab.get(i) != Some(&t) { return false; } // the user picked another tab since
            let left = left_chat(self.panes.views.get(*i), id);
            if left { self.chat_tab.remove(i); }
            !left
        });
        let Some(id) = asked else { return };
        let live = id.starts_with("home-") || self.b.snapshot.read().unwrap().console.get(&id).is_some_and(|v| v.iter().any(|e| e.is_running() && e.live));
        if !live || self.panes.find(&Sel::Tab(id.clone(), t)).is_some() { return; }
        let Some(i) = self.panes.find(&Sel::Session(id.clone())) else { return };
        if self.chat_tab.get(&i) != Some(&t) { self.chat_tab.insert(i, t); own.push((i, id)); }
    }

    /// Show the chat's tab `t` in the pane being drawn, in place of the feed; a copy of that tab pulled out earlier comes back with it.
    fn show_tab_here(&mut self, id: &str, t: crate::home_layout::Tab) {
        self.chat_tab.insert(self.cur_pane, t);
        if let Some(j) = self.panes.find(&Sel::Tab(id.to_string(), t)) { self.set_pane(j, Sel::None); }
    }

    /// `turn_files` of the feed in the pane being drawn, counted again only when the feed or the chat's edits changed.
    fn turns_of(&mut self, id: &str, feed: &FeedView, edits: Option<&Arc<Vec<crate::code::Edit>>>) -> Arc<Vec<TurnFiles>> {
        let Some(edits) = edits else { self.turn_files.remove(&self.cur_pane); return Arc::default() };
        if let Some(c) = self.turn_files.get(&self.cur_pane).filter(|c| c.chat == id && c.version == feed.version && Arc::ptr_eq(&c.edits, edits)) { return c.turns.clone(); }
        let turns = Arc::new(turn_files(&feed.feed, &feed.stats, edits));
        self.turn_files.insert(self.cur_pane, TurnFilesOf { chat: id.to_string(), version: feed.version, edits: edits.clone(), turns: turns.clone() });
        turns
    }

    /// The line under a finished turn: how many files it changed, which, and what to do with them. Its height depends on the width alone,
    /// and it uses up two automatic ids of `ui`, on screen or not.
    fn files_line(&mut self, ui: &mut egui::Ui, snap: &Snapshot, id: &str, s: Option<&SessionView>, t: &TurnFiles, maxw: f32) -> Option<FilesAct> {
        const BTN_H: f32 = 30.0;
        ui.add_space(14.0);
        let w = YOU_INDENT + you_w(maxw) + 26.0 - TEXT_X; // to the right edge of your message's box (its margins and border: 26)
        let wide = w >= 520.0;
        let (row, _) = ui.allocate_exact_size(Vec2::new(maxw, if wide { 46.0 } else { 78.0 }), Sense::hover());
        let rect = egui::Rect::from_min_size(row.min + Vec2::new(TEXT_X, 0.0), Vec2::new(w, row.height()));
        if !ui.is_rect_visible(rect) { ui.skip_ahead_auto_ids(1); return None; }
        ui.painter().rect(rect, 10.0, *PANEL, Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
        let mut act = None;

        // The buttons: at the right end, or in a row of their own.
        let (left, right) = (rect.left() + 14.0, rect.right() - 9.0);
        let line_y = if wide { rect.center().y } else { rect.top() + 20.0 };
        let btn_y = if wide { rect.center().y } else { rect.bottom() - 10.0 - BTN_H / 2.0 };
        let btns = egui::Rect::from_min_max(egui::pos2(left, btn_y - BTN_H / 2.0), egui::pos2(right, btn_y + BTN_H / 2.0));
        let cid = egui::Id::unique(("turn_files", self.cur_pane, id, &t.id));
        let layout = if wide { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) };
        let mut c = ui.new_child(egui::UiBuilder::new().id(cid).max_rect(btns).layout(layout));
        c.spacing_mut().item_spacing.x = 8.0;
        let btn = |ui: &mut egui::Ui, text: &str| { let tw = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.0), *TEXT).size().x; git_view::sized_button(ui, text, false, Vec2::new((tw + 26.0).ceil(), BTN_H)) };
        for b in if wide { [2, 1, 0] } else { [0, 1, 2] } { match b {
            0 => if btn(&mut c, "Review").on_hover_text("See this chat's changes in its Code tab").clicked() { act = Some(FilesAct::Review); },
            1 => {
                let project = s.and_then(|s| project_key(&snap.projects, &s.cwd)).unwrap_or_default();
                let worktree = s.is_some_and(|s| chat_worktree(&project, &s.cwd, s.board_step).is_some());
                let paths: Vec<String> = t.files.iter().map(|f| f.0.clone()).collect();
                let why = git_view::commit_block(snap.git.get(&project), &project, worktree, &paths);
                let r = c.add_enabled_ui(why.is_none(), |ui| btn(ui, "Commit").on_hover_text("Open Git with these files ticked").on_disabled_hover_text(why.unwrap_or_default())).inner;
                if r.clicked() { act = Some(FilesAct::Commit(project, paths)); }
            }
            _ => if let Some(cur) = s.filter(|s| s.is_our_chat || !s.live).and_then(|s| s.branch.as_deref()) {
                let r = btn(&mut c, "Push…").on_hover_text(format!("Tell Claude to commit and push this chat's work (now on {cur})"));
                let send = egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.push_body(ui, id, cur)).and_then(|p| p.inner);
                if let Some(text) = send { act = Some(FilesAct::Push(text)); }
            }
        } }

        // How many, + and −, and the paths as far as they fit; all of them in the hover.
        let end = if wide { c.min_rect().left() - 12.0 } else { right - 5.0 };
        let cwd = s.map_or("", |s| s.cwd.as_str());
        let (n, plus) = (t.files.len(), if t.more { "+" } else { "" });
        let (added, removed) = t.files.iter().fold((0, 0), |a, f| (a.0 + f.1, a.1 + f.2));
        let mono = egui::FontId::monospace(12.0);
        let names = t.files.iter().map(|f| crate::code::short_path(&f.0, cwd)).collect::<Vec<_>>().join(", ");
        let mut x = left;
        for (text, font, col, gap) in [(format!("{n}{plus} file{} changed", if n == 1 && !t.more { "" } else { "s" }), semibold(13.5), *TEXT, 10.0), (format!("+{added}"), mono.clone(), OK, 8.0), (format!("−{removed}"), mono.clone(), BAD, 10.0), (names, mono, *DIM, 0.0)] {
            if end - x < 24.0 { break; }
            let g = git_view::fit(ui, &text, font, col, end - x);
            let gw = g.size().x;
            ui.painter().galley(egui::pos2(x, line_y - g.size().y / 2.0), g, col);
            x += gw + gap;
        }
        let hit = egui::Rect::from_min_max(egui::pos2(left, line_y - 14.0), egui::pos2(x.min(end), line_y + 14.0));
        ui.interact(hit, cid.with("files"), Sense::hover()).on_hover_ui(|ui| {
            const MAX: usize = 25;
            for (path, a, d) in t.files.iter().take(MAX) { ui.label(RichText::new(format!("{}  +{a} −{d}", crate::code::short_path(path, cwd))).family(egui::FontFamily::Monospace).size(12.0)); }
            if n > MAX { ui.label(RichText::new(format!("and {} more", n - MAX)).size(12.0).color(DIM)); }
            if t.more { ui.label(RichText::new("The start of this turn is no longer loaded: it may have changed more files").size(12.0).color(DIM)); }
        });
        act
    }

    /// What Claude said: plain text on the page (no bubble, no avatar), in a reading column.
    pub(super) fn claude_text(&mut self, ui: &mut egui::Ui, text: &str, maxw: f32) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add(egui::Label::new(RichText::new("●").family(egui::FontFamily::Monospace).size(MSG_FONT).color(TERM_ACC)).selectable(false));
            ui.vertical(|ui| {
                ui.set_max_width((maxw.min(MSG_COL) - 24.0).max(120.0));
                super::md::show(ui, text, MSG_FONT);
            });
        });
    }

    /// `max_h`: the height the cards may take; long questions scroll inside the card so its answer row stays in view.
    pub(super) fn pending_card(&mut self, ui: &mut egui::Ui, id: &str, p: &Pending, max_h: f32) {
        egui::Frame::new().fill(Color32::from_rgb(0x1b, 0x19, 0x12)).stroke(Stroke::new(1.0, alpha(YOU, 0.5))).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if p.tool == "AskUserQuestion" {
                let qs: Vec<Value> = p.input["questions"].as_array().cloned().unwrap_or_default();
                let sel = self.qsel.entry(p.request_id.clone()).or_insert_with(|| vec![HashSet::new(); qs.len()]);
                let single = qs.len() == 1 && qs[0]["multiSelect"].as_bool() != Some(true);
                let mut quick: Option<String> = None;
                egui::ScrollArea::vertical().id_salt(("questions", &p.request_id)).max_height((max_h - 90.0).max(60.0)).auto_shrink([false, true]).show(ui, |ui| for (qi, q) in qs.iter().enumerate() {
                    if qi > 0 { ui.add_space(12.0); }
                    // The question is the heading; "Pick any" goes on its own line when it doesn't fit behind it.
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(vstr(q, "question").unwrap_or("")).font(semibold(15.0)).color(TEXT));
                        if q["multiSelect"].as_bool() == Some(true) { ui.label(RichText::new("Pick any").size(12.5).color(DIM)); }
                    });
                    ui.add_space(3.0);
                    // Answers in columns of one width, as tall as the tallest of their row; one column in a narrow pane.
                    let opts: Vec<&Value> = q["options"].as_array().into_iter().flatten().collect();
                    let (gap, pad) = (8.0, Vec2::new(12.0, 8.0));
                    let full = ui.available_width();
                    let cols = answer_cols(full, opts.len());
                    let w = ((full - gap * (cols - 1) as f32) / cols as f32).floor();
                    for (ri, line) in opts.chunks(cols).enumerate() {
                        let texts: Vec<_> = line.iter().map(|o| {
                            let l = ui.painter().layout(vstr(o, "label").unwrap_or("").to_string(), semibold(13.5), *TEXT, w - pad.x * 2.0);
                            let d = vstr(o, "description").filter(|d| !d.is_empty()).map(|d| ui.painter().layout(d.to_string(), egui::FontId::proportional(12.5), *DIM, w - pad.x * 2.0));
                            (l, d)
                        }).collect();
                        let h = texts.iter().map(|(l, d)| l.size().y + d.as_ref().map_or(0.0, |d| d.size().y + 2.0)).fold(0.0, f32::max) + pad.y * 2.0;
                        let (area, _) = ui.allocate_exact_size(Vec2::new(full, h.max(34.0)), Sense::hover());
                        for (ci, (o, (l, d))) in line.iter().zip(texts).enumerate() {
                            let oi = ri * cols + ci;
                            let on = sel[qi].contains(&oi);
                            let label = vstr(o, "label").unwrap_or("");
                            let rect = egui::Rect::from_min_size(area.min + Vec2::new((w + gap) * ci as f32, 0.0), Vec2::new(w, area.height()));
                            let r = ui.interact(rect, egui::Id::unique(("opt", &p.request_id, qi, oi)), Sense::click());
                            let hov = r.hovered();
                            ui.painter().rect(rect, 9.0, if on { alpha(YOU, 0.13) } else { white(if hov { 0.07 } else { 0.035 }) }, Stroke::new(1.0, if on { YOU } else if hov { alpha(YOU, 0.5) } else { LINE2 }), egui::StrokeKind::Inside);
                            let at = rect.min + pad;
                            let below = at + Vec2::new(0.0, l.size().y + 2.0);
                            ui.painter().galley(at, l, *TEXT);
                            if let Some(d) = d { ui.painter().galley(below, d, *DIM); }
                            if hov { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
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
                    }
                });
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
                        if button(ui, label, Btn::You, false).clicked() { go = true; }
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
            ui.add(egui::Label::new(RichText::new(perm_title(&p.tool)).font(semibold(15.0)).color(TEXT)).wrap());
            if let Some(d) = p.description.as_deref().filter(|d| !d.is_empty()) { ui.add(egui::Label::new(RichText::new(d).size(12.5).color(DIM)).wrap()); }
            let (main, detail) = perm_text(&p.tool, &p.input, &p.summary);
            ui.add_space(4.0);
            egui::Frame::new().fill(Color32::from_rgba_unmultiplied(0, 0, 0, 77)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(9, 7)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(170.0).id_salt(("perm", &p.request_id)).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&main).family(egui::FontFamily::Monospace).size(12.5).color(TEXT)).wrap().selectable(true));
                    if !detail.is_empty() {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(&detail).family(egui::FontFamily::Monospace).size(12.0).color(DIM)).wrap().selectable(true));
                    }
                });
            });
            ui.add_space(6.0);
            let ans = self.answers.entry(p.request_id.clone()).or_default();
            let mut act: Option<(bool, bool, Option<String>)> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(7.0, 6.0);
                if button(ui, "Allow", Btn::You, false).clicked() { act = Some((true, false, None)); }
                if button(ui, "Always allow", Btn::Normal, false).on_hover_text("Don't ask again for this kind of action in this chat").clicked() { act = Some((true, true, None)); }
                if button(ui, "Deny", Btn::Normal, false).clicked() { act = Some((false, false, None)); }
            });
            ui.add_space(4.0);
            // The text field has its own row; Reply shows once there is something to send.
            ui.horizontal(|ui| {
                let aid = egui::Id::unique(("ans", &p.request_id));
                let focused = ui.memory(|m| m.has_focus(aid));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !ans.trim().is_empty() && button(ui, "Reply", Btn::Normal, false).clicked() { act = Some((false, false, Some(ans.clone()))); }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        input_frame(focused, 9, Margin::symmetric(9, 6)).show(ui, |ui| {
                            let r = ui.add(egui::TextEdit::singleline(ans).id(aid).frame(egui::Frame::NONE).hint_text("Or tell Claude what to do instead").desired_width(f32::INFINITY));
                            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !ans.trim().is_empty() { act = Some((false, false, Some(ans.clone()))); }
                        });
                    });
                });
            });
            if let Some((allow, always, msg)) = act { self.answers.remove(&p.request_id); self.answered.insert(p.request_id.clone()); self.b.chat_answer(id, &p.request_id, allow, always, msg.as_deref()); }
        });
    }
}

/// The subagents line: dot, "2 subagents working", what they do (cut at the pane's edge). The whole row is the button.
fn agents_line(ui: &mut egui::Ui, id: &str, agents: &[crate::transcript::Subagent], open: bool) -> egui::Response {
    let running: Vec<&str> = agents.iter().filter(|a| a.state == "running").map(|a| a.description.as_str()).collect();
    let n = if running.is_empty() { agents.len() } else { running.len() };
    let title = format!("{n} subagent{}{}", if n == 1 { "" } else { "s" }, if running.is_empty() { ", none working" } else { " working" });
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
    let r = ui.interact(rect, egui::Id::unique(("agents_line", id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if r.hovered() { p.rect_filled(rect, 8.0, white(0.05)); }
    let y = rect.center().y;
    p.circle_filled(egui::pos2(rect.left() + 11.0, y), 4.5, if running.is_empty() { DONE } else { BUSY });
    let t = p.layout_no_wrap(title, egui::FontId::proportional(13.0), if running.is_empty() { *DIM } else { *TEXT });
    let mut x = rect.left() + 24.0;
    p.galley(egui::pos2(x, y - t.size().y / 2.0), t.clone(), *TEXT);
    x += t.size().x + 10.0;
    // A small chevron at the end: down = click opens the list, up = it is open.
    let (cx, d) = (rect.right() - 14.0, if open { -2.0 } else { 2.0 });
    p.add(egui::Shape::line(vec![egui::pos2(cx - 4.0, y - d), egui::pos2(cx, y + d), egui::pos2(cx + 4.0, y - d)], Stroke::new(1.4, *DIM)));
    let room = cx - 14.0 - x;
    if !running.is_empty() && room > 60.0 {
        let mut job = egui::text::LayoutJob::simple_singleline(running.join(", "), egui::FontId::proportional(13.0), *DIM);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let g = p.layout_job(job);
        p.galley(egui::pos2(x, y - g.size().y / 2.0), g, *DIM);
    }
    r.on_hover_text(if open { "Hide the subagents" } else { "Show the subagents and what each one is doing" })
}

/// Columns for `n` answers in a card `w` px wide: all beside each other when each gets 190 px, else as many as fit (four go 2 x 2, not 3 + 1).
fn answer_cols(w: f32, n: usize) -> usize {
    let fit = (((w + 8.0) / 198.0) as usize).max(1);
    if n <= fit { n.max(1) } else if n == 4 && fit == 3 { 2 } else { fit }
}

/// The heading of a permission card.
fn perm_title(tool: &str) -> String {
    match tool {
        "Bash" | "PowerShell" => "Run a command?".into(),
        "Edit" | "MultiEdit" | "NotebookEdit" => "Edit a file?".into(),
        "Write" => "Write a file?".into(),
        t => format!("Use {t}?"),
    }
}

/// Reading column of the chat feed, its text size, and the gaps around messages (user message / Claude text next to tool steps).
pub(super) const MSG_COL: f32 = 740.0;
pub(super) const MSG_FONT: f32 = 15.0;
pub(super) const MSG_GAP: f32 = 32.0;
const TERM_ACC: Color32 = Color32::from_rgb(0xd9, 0x77, 0x57);
pub(super) const TEXT_GAP: f32 = 20.0;

/// The texture of a small picture in the feed, kept in egui's memory (`Ui::thumbs` drops what is no longer in a message box).
fn thumb_tex(ctx: &egui::Context, t: &crate::attach::Thumb) -> egui::TextureHandle {
    let id = egui::Id::unique(("feed_thumb", t.uid));
    if let Some(h) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) { return h; }
    let h = ctx.load_texture(format!("feed_thumb{}", t.uid), (*t.img).clone(), egui::TextureOptions::LINEAR); // (not under `data_mut`: it takes the context's lock too)
    ctx.data_mut(|d| d.insert_temp(id, h.clone()));
    h
}

/// Terminal look: what the user said, as a `> text` line. `pics`: the pictures sent with it, shown in place of the "[image attached]" note.
fn term_user(ui: &mut egui::Ui, text: &str, pics: &[crate::attach::Thumb], maxw: f32) {
    let text = if pics.is_empty() { text } else { crate::attach::split_tag(text).1 };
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
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(YOU_INDENT);
        egui::Frame::new().fill(*PANEL2).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
            ui.set_width(you_w(maxw));
            // The frame inherits the row's horizontal layout: stack the tag above the text.
            ui.vertical(|ui| {
                ui.label(RichText::new("YOU").family(egui::FontFamily::Monospace).size(10.5).color(DIM));
                ui.add_space(5.0);
                if !pics.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(8.0);
                        for t in pics {
                            let tex = thumb_tex(ui.ctx(), t);
                            let (rect, _) = ui.allocate_exact_size(tex.size_vec2(), Sense::hover());
                            ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                            ui.painter().rect_stroke(rect, CornerRadius::same(2), Stroke::new(1.0, LINE2), egui::StrokeKind::Outside);
                        }
                    });
                    if !text.is_empty() { ui.add_space(8.0); }
                }
                if pics.is_empty() || !text.is_empty() { ui.add(egui::Label::new(RichText::new(text).family(egui::FontFamily::Monospace).size(13.5).color(Color32::WHITE)).wrap().selectable(true)); }
            });
        });
    });
}

/// Where the box of your message starts, and how wide the text in it is.
const YOU_INDENT: f32 = 64.0;
fn you_w(maxw: f32) -> f32 { ((maxw.min(MSG_COL) - 24.0).max(120.0) - 24.0 - YOU_INDENT).max(100.0) }

/// Tool ids of the chat's steps known to have failed: its edits and its commands (the feed doesn't say, so a failed read or search isn't known).
pub(super) fn failed_steps<'a>(snap: &'a Snapshot, id: &str) -> HashSet<&'a str> {
    let code = snap.code.get(id).into_iter().flat_map(|v| v.iter()).filter(|e| e.state == crate::code::State::Failed).map(|e| e.tool_id.as_str());
    let console = snap.console.get(id).into_iter().flat_map(|v| v.iter()).filter(|e| matches!(e.state, crate::console::State::Failed(_))).map(|e| e.tool_id.as_str());
    code.chain(console).collect()
}

/// Terminal look: one tool step as `  ⎿ Verb detail`, with ✓ when done (✕ = it failed) and a blinking dot while it runs. `indent`: under a fold line.
fn term_tool(ui: &mut egui::Ui, text: &str, done: bool, failed: bool, working: bool, secs: Option<f64>, indent: f32, maxw: f32) {
    let (col, verb) = tool_style(text);
    let running = !done && working;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(maxw, 18.0), Sense::hover());
    let p = ui.painter().clone();
    let f = egui::FontId::monospace(12.5);
    let mut x = rect.left() + 4.0 + indent;
    let g = p.layout_no_wrap("⎿ ".into(), f.clone(), *DIM2);
    let y = rect.center().y;
    p.galley(egui::Pos2::new(x, y - g.size().y / 2.0), g.clone(), *DIM2); x += g.size().x;
    let vc = if !done && !working { alpha(col, 0.5) } else { col };
    let vg = p.layout_no_wrap(verb, f.clone(), vc);
    let vw = vg.size().x;
    p.galley(egui::Pos2::new(x, y - vg.size().y / 2.0), vg, vc); x += vw + 8.0;
    let detail = text.split_once(": ").map_or("", |t| t.1).replace('\n', " ");
    let mut job = egui::text::LayoutJob::single_section(detail, egui::TextFormat { font_id: f, color: if running { *TEXT } else { *DIM }, ..Default::default() });
    // How long the tool ran (seen live by this dashboard only), right-aligned before the ✓.
    let tg = secs.map(|s| p.layout_no_wrap(fmt_secs(s), egui::FontId::monospace(11.0), *DIM2));
    let tw = tg.as_ref().map_or(0.0, |g| g.size().x + 8.0);
    job.wrap = egui::text::TextWrapping { max_width: (rect.right() - 24.0 - tw - x).max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let dg = ui.fonts_mut(|fo| fo.layout_job(job));
    p.galley(egui::Pos2::new(x, y - dg.size().y / 2.0), dg, *DIM);
    if let Some(g) = tg { p.galley(egui::Pos2::new(rect.right() - 20.0 - g.size().x, y - g.size().y / 2.0), g, *DIM2); }
    let r = egui::Pos2::new(rect.right() - 10.0, y);
    if failed { let d = 3.5; for s in [1.0, -1.0] { p.line_segment([r + Vec2::new(-d, -d * s), r + Vec2::new(d, d * s)], Stroke::new(1.5, BAD)); } }
    else if done { p.text(r, egui::Align2::CENTER_CENTER, "✓", egui::FontId::proportional(12.0), OK); }
    else if running { if blink(ui, rect) { p.circle_filled(r, 3.0, TERM_ACC); } }
    resp.on_hover_text(text);
}

/// A run of neighbouring tool steps folded into one line: `run` = the feed indexes it spans, `done` = the finished, successful steps the
/// line stands for (hidden while it is closed). Failed and unfinished steps of the run always show under it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fold { pub(super) run: std::ops::Range<usize>, pub(super) done: Vec<usize>, open: bool }

/// The folds of a feed, in order. A run with fewer than two finished ok steps stays as it is. So does the last run of a turn that is
/// `under_way`: its steps show as they come and fold when the turn ends or the next run begins. `failed` / `open` hold tool ids
/// (feed indexes shift): a run is open when any of its steps is in `open`.
pub(super) fn folds(feed: &[FeedItem], failed: &HashSet<&str>, open: &HashSet<String>, under_way: bool) -> Vec<Fold> {
    let mut out = vec![];
    let last = if under_way { feed.iter().rposition(|m| m.kind == FeedKind::Tool || turn_start(m)).filter(|&i| feed[i].kind == FeedKind::Tool) } else { None };
    let mut i = 0;
    while i < feed.len() {
        let start = i;
        while i < feed.len() && feed[i].kind == FeedKind::Tool { i += 1; }
        if i == start { i += 1; continue; }
        if last.is_some_and(|l| (start..i).contains(&l)) { continue; }
        let id = |k: usize| feed[k].tool_id.as_deref();
        let done: Vec<usize> = (start..i).filter(|&k| feed[k].done && id(k).is_some_and(|t| !failed.contains(t))).collect();
        if done.len() >= 2 { out.push(Fold { run: start..i, done, open: (start..i).any(|k| id(k).is_some_and(|t| open.contains(t))) }); }
    }
    out
}

/// A message that starts a turn (`done` on one marks an aside, sent while Claude was working).
fn turn_start(m: &FeedItem) -> bool { m.kind == FeedKind::User && !m.done }

/// The files one turn of the feed changed. `end` = the turn's last feed index; `id` = the tool id of its last edit (a cut feed loses the
/// first ones, so this one stays the same); `files` = (path with `/`, lines added, removed), the file edited first on top;
/// `more` = the turn changed more than is known here ("6+ files").
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TurnFiles { pub(super) end: usize, id: String, pub(super) files: Vec<(String, usize, usize)>, pub(super) more: bool }

/// A pane's `turn_files` with what they were counted from: the chat, its feed's version and its edits (held, so their address can't be reused).
pub(super) struct TurnFilesOf { chat: String, version: u64, edits: Arc<Vec<crate::code::Edit>>, turns: Arc<Vec<TurnFiles>> }

/// A click on a turn's "files changed" line; done once the feed is drawn. Commit = (project, the turn's files), Push = the message to Claude.
enum FilesAct { Review, Commit(String, Vec<String>), Push(String) }

/// The turns of a feed that changed files, in order. `edits` = the chat's `Snapshot.code`, oldest first; only finished ones count.
/// The feed may have lost its older steps: when the chat has had a single turn every edit is that turn's; otherwise the first turn says `more`.
pub(super) fn turn_files(feed: &[FeedItem], stats: &crate::transcript::Stats, edits: &[crate::code::Edit]) -> Vec<TurnFiles> {
    use crate::transcript::{tool_cat, ToolCat};
    // (tool id -> turn, each turn's last feed index); steps before the first prompt left in the feed are a turn too.
    let mut turn_of: HashMap<&str, usize> = HashMap::new();
    let mut ends: Vec<usize> = vec![];
    for (i, m) in feed.iter().enumerate() {
        if i == 0 || turn_start(m) { ends.push(i); }
        let t = ends.len() - 1;
        ends[t] = i;
        if let Some(id) = m.tool_id.as_deref() { turn_of.insert(id, t); }
    }
    if ends.is_empty() { return vec![]; }
    let only = stats.prompts.saturating_sub(stats.mid_turn) == 1 && ends.len() == 1;
    let shown = feed.iter().filter(|m| m.kind == FeedKind::Tool && tool_cat(&m.text) == ToolCat::Edit).count();
    // (Of the shell's steps only those that changed files say anything: one of them the feed no longer has.)
    let more = !only && (stats.edits > shown || edits.iter().any(|e| crate::changes::is_shell(&e.tool) && !turn_of.contains_key(e.tool_id.as_str())));
    let mut turns: Vec<TurnFiles> = ends.into_iter().enumerate().map(|(t, end)| TurnFiles { end, id: String::new(), files: vec![], more: more && t == 0 }).collect();
    // A full list has dropped its oldest: every turn up to the oldest one left may miss some.
    for shell in [false, true] {
        let mut of = edits.iter().filter(|e| crate::changes::is_shell(&e.tool) == shell);
        let Some(oldest) = of.next().filter(|_| of.count() + 1 >= crate::code::KEEP_EDITS) else { continue };
        let last = turn_of.get(oldest.tool_id.as_str()).copied().unwrap_or(0);
        for t in &mut turns[..=last] { t.more = true; }
    }
    for e in edits.iter().filter(|e| e.state == crate::code::State::Done && !e.path.is_empty()) {
        let Some(t) = (if only { Some(0) } else { turn_of.get(e.tool_id.as_str()).copied() }) else { continue };
        let (path, (added, removed)) = (e.path.replace('\\', "/"), e.counts());
        let turn = &mut turns[t];
        turn.id = e.tool_id.clone();
        turn.more |= e.rest > 0;
        match turn.files.iter_mut().find(|f| f.0.to_lowercase() == path.to_lowercase()) { Some(f) => { f.1 += added; f.2 += removed; } None => turn.files.push((path, added, removed)) }
    }
    turns.retain(|t| !t.files.is_empty());
    turns
}

/// What a fold line says about its steps: "Edited 2 files, ran 1 command · 15s". Kinds in the order they first came; a file read or
/// edited twice counts once. The time only when it is known for every step.
pub(super) fn fold_text(steps: &[(&str, Option<f64>)]) -> String {
    use crate::transcript::{tool_cat, ToolCat};
    let mut kinds: Vec<(ToolCat, Vec<&str>)> = vec![];
    for (text, _) in steps {
        let (name, detail) = text.split_once(": ").unwrap_or((text, ""));
        let cat = if name == "run" { ToolCat::Command } else { tool_cat(text) }; // `run`: the terminal MCP server's command tool
        let k = match kinds.iter().position(|k| k.0 == cat) { Some(k) => k, None => { kinds.push((cat, vec![])); kinds.len() - 1 } };
        if matches!(cat, ToolCat::Read | ToolCat::Edit) && !detail.is_empty() && kinds[k].1.contains(&detail) { continue; }
        kinds[k].1.push(detail);
    }
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let times = |n: usize| if n == 1 { "once".to_string() } else { format!("{n} times") };
    let parts: Vec<String> = kinds.iter().map(|(cat, v)| { let n = v.len(); match cat {
        ToolCat::Read => format!("read {n} file{}", s(n)), ToolCat::Edit => format!("edited {n} file{}", s(n)), ToolCat::Command => format!("ran {n} command{}", s(n)),
        ToolCat::Search => format!("searched {}", times(n)), ToolCat::Web => format!("used the web {}", times(n)), ToolCat::Agent => format!("sent {n} agent{}", s(n)),
        ToolCat::Other => format!("{n} other step{}", s(n)),
    } }).collect();
    let mut t = parts.join(", ");
    if let Some(c) = t.get(..1).map(str::to_uppercase) { t.replace_range(..1, &c); }
    if let Some(sum) = steps.iter().map(|x| x.1).sum::<Option<f64>>() { t.push_str(&format!("  ·  {}", fmt_secs(sum))); }
    t
}

/// The line of a folded run, 30 px high: a triangle and what the steps were. `id` is its own, so a click survives the feed shifting.
fn fold_line(ui: &mut egui::Ui, id: egui::Id, text: impl FnOnce() -> String, open: bool, maxw: f32) -> egui::Response {
    let (row, _) = ui.allocate_exact_size(Vec2::new(maxw, FOLD_H), Sense::hover());
    let left = row.left() + TEXT_X;
    if !ui.is_rect_visible(row) { return ui.interact(egui::Rect::from_min_size(egui::pos2(left - 9.0, row.top()), Vec2::new(60.0, FOLD_H)), id, Sense::click()); }
    let mut job = egui::text::LayoutJob::simple_singleline(text(), egui::FontId::proportional(13.5), *DIM);
    job.wrap = egui::text::TextWrapping { max_width: (row.right() - left - 22.0).max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let hit = egui::Rect::from_min_max(egui::pos2(left - 9.0, row.top()), egui::pos2(left + 13.0 + g.size().x + 9.0, row.bottom()));
    let resp = ui.interact(hit, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    if resp.hovered() { p.rect_filled(hit, 7.0, PANEL); }
    let c = egui::pos2(left + 3.0, row.center().y);
    let tri = if open { [Vec2::new(-4.5, -2.5), Vec2::new(4.5, -2.5), Vec2::new(0.0, 3.0)] } else { [Vec2::new(-2.5, -4.5), Vec2::new(3.0, 0.0), Vec2::new(-2.5, 4.5)] };
    p.add(egui::Shape::convex_polygon(tri.map(|v| c + v).to_vec(), *DIM, Stroke::NONE));
    p.galley(egui::pos2(left + 13.0, row.center().y - g.size().y / 2.0), g, *DIM);
    resp.on_hover_text(if open { "Hide these steps" } else { "Show these steps" })
}
/// Height of a fold line, and where the text of a reply starts (after its bullet).
const FOLD_H: f32 = 30.0;
const TEXT_X: f32 = 19.0;

/// Is a turn under way? Our own chat's turn state wins (`chat_busy`); the session's level only stands in without one
/// (outside chats, or before the feed is loaded). A finished step chat whose check is running is `Level::Busy` ("Checking")
/// for the lists, but its turn is over: no working line, no ticking clock.
pub(crate) fn turn_running(chat_busy: Option<bool>, sess: Option<(bool, Level)>) -> bool {
    chat_busy.unwrap_or_else(|| sess.is_some_and(|(live, l)| live && l == Level::Busy))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checking_step_chat_is_not_working() {
        assert!(!turn_running(Some(false), Some((true, Level::Busy))), "turn over, check running");
        assert!(turn_running(Some(true), Some((true, Level::Ready))));
        assert!(turn_running(None, Some((true, Level::Busy))), "outside chat working");
        assert!(!turn_running(None, Some((false, Level::Busy))));
        assert!(!turn_running(None, None));
    }
    fn item(kind: FeedKind, text: &str, id: &str, done: bool) -> FeedItem { FeedItem { kind, text: text.into(), ts: 0.0, tool_id: (!id.is_empty()).then(|| id.to_string()), done } }
    fn tool(id: &str, done: bool) -> FeedItem { item(FeedKind::Tool, "Bash: x", id, done) }
    fn user() -> FeedItem { item(FeedKind::User, "go", "", false) }
    fn say() -> FeedItem { item(FeedKind::Claude, "ok", "", false) }
    #[test]
    fn steps_fold_two_or_more_finished() {
        let none = HashSet::new();
        let feed = [user(), tool("a", true), say(), tool("b", true), tool("c", true), tool("d", true), tool("e", false), say()];
        let f = folds(&feed, &HashSet::from(["c"]), &none, false);
        assert_eq!(f, [Fold { run: 3..7, done: vec![3, 5], open: false }], "a lone step stays; the failed and the unfinished one show");
        assert!(folds(&feed, &HashSet::from(["b", "c"]), &none, false).is_empty(), "one ok step left: nothing to fold");
        assert!(folds(&feed, &HashSet::new(), &HashSet::from(["e".to_string()]), false)[0].open, "any step of the run opens it");
        assert!(folds(&[], &HashSet::new(), &none, true).is_empty());
    }
    fn edit(id: &str, path: &str, added: usize, removed: usize) -> crate::code::Edit {
        let lines = std::iter::repeat_n("+x".to_string(), added).chain(std::iter::repeat_n("-x".to_string(), removed)).collect();
        crate::code::Edit { tool_id: id.into(), tool: "Edit".into(), path: path.into(), hunks: vec![crate::code::Hunk { old_start: 1, new_start: 1, lines }], state: crate::code::State::Done, ..Default::default() }
    }
    fn edit_step(id: &str) -> FeedItem { item(FeedKind::Tool, "Edit: x", id, true) }
    fn stats(prompts: usize, edits: usize) -> crate::transcript::Stats { crate::transcript::Stats { prompts, edits, ..Default::default() } }
    #[test]
    fn turn_files_sums_each_turn() {
        use crate::code::State;
        let feed = [user(), edit_step("a"), edit_step("b"), item(FeedKind::User, "aside", "", true), edit_step("c"), say(), user(), say(), user(), edit_step("d"), edit_step("e"), edit_step("f"), say()];
        let edits = [edit("a", "C:\\P\\src\\B.rs", 2, 1), edit("b", "C:\\P\\a.rs", 1, 0), edit("c", "c:/p/src/b.rs", 3, 4), edit("d", "C:\\P\\a.rs", 5, 0),
            crate::code::Edit { state: State::Failed, ..edit("e", "C:\\P\\no.rs", 9, 9) }, crate::code::Edit { state: State::Running, ..edit("f", "C:\\P\\no.rs", 9, 9) }];
        assert_eq!(turn_files(&feed, &stats(3, 6), &edits), [
            TurnFiles { end: 5, id: "c".into(), files: vec![("C:/P/src/B.rs".into(), 5, 5), ("C:/P/a.rs".into(), 1, 0)], more: false },
            TurnFiles { end: 12, id: "d".into(), files: vec![("C:/P/a.rs".into(), 5, 0)], more: false },
        ], "an aside stays in its turn, a turn without edits has no line, failed and running edits don't count");
        assert!(turn_files(&[], &stats(1, 1), &edits).is_empty());
    }
    #[test]
    fn turn_files_of_a_cut_feed() {
        let edits = [edit("a", "a.rs", 1, 0), edit("b", "b.rs", 1, 0), edit("c", "c.rs", 1, 0)];
        let n = |t: &[TurnFiles]| t.iter().map(|t| (t.end, t.id.clone(), t.files.len(), t.more)).collect::<Vec<_>>();
        // One prompt: every edit is this turn's, also "a", which the feed dropped.
        assert_eq!(n(&turn_files(&[user(), edit_step("b"), edit_step("c")], &stats(1, 3), &edits)), [(2, "c".into(), 3, false)]);
        // More prompts: whose "a" was isn't known; the feed starts in the middle of a turn.
        let feed = [edit_step("b"), say(), user(), edit_step("c")];
        assert_eq!(n(&turn_files(&feed, &stats(4, 3), &edits)), [(1, "b".into(), 1, true), (3, "c".into(), 1, false)]);
        // The first turn shows no edit: the turn after it doesn't take over its `more`.
        assert_eq!(n(&turn_files(&[user(), say(), user(), edit_step("c")], &stats(4, 3), &edits)), [(3, "c".into(), 1, false)]);
        // A full list has dropped edits, also of a chat with one prompt.
        let full: Vec<_> = (0..crate::code::KEEP_EDITS).map(|i| edit(&format!("e{i}"), "a.rs", 1, 0)).collect();
        assert_eq!(n(&turn_files(&[user(), say()], &stats(1, 900), &full)), [(1, format!("e{}", full.len() - 1), 1, true)]);
    }
    /// A message sent mid-turn counts as a prompt but starts no turn: the only turn's edits are still all its own.
    #[test]
    fn turn_files_of_one_turn_with_a_message_in_it() {
        let feed = [user(), item(FeedKind::User, "also this", "", true), edit_step("c")];
        let st = crate::transcript::Stats { mid_turn: 1, ..stats(2, 3) };
        let t = turn_files(&feed, &st, &[edit("a", "a.rs", 1, 0), edit("c", "c.rs", 1, 0)]);
        assert_eq!(t.iter().map(|t| (t.files.len(), t.more)).collect::<Vec<_>>(), [(2, false)]);
    }
    #[test]
    fn turn_files_says_more_when_shell_steps_are_gone() {
        let sh = |id: &str, path: &str| crate::code::Edit { tool: "Bash".into(), ..edit(id, path, 1, 0) };
        let feed = [tool("b", true), say(), user(), tool("c", true)];
        let more = |edits: &[crate::code::Edit], prompts| turn_files(&feed, &stats(prompts, 0), edits).iter().map(|t| (t.files.len(), t.more)).collect::<Vec<_>>();
        assert_eq!(more(&[sh("a", "a.rs"), sh("b", "b.rs"), sh("c", "c.rs")], 3), [(1, true), (1, false)], "the feed no longer has step a");
        assert_eq!(more(&[sh("b", "b.rs"), sh("c", "c.rs")], 3), [(1, false), (1, false)]);
        assert_eq!(more(&[sh("b", "b.rs"), crate::code::Edit { rest: 7, ..sh("c", "c.rs") }], 3), [(1, false), (1, true)], "a big commit lists only some of its files");
        let full: Vec<_> = (0..crate::code::KEEP_EDITS).map(|_| sh("c", "c.rs")).collect();
        assert_eq!(more(&full, 3), [(1, true)], "a full list lost some of the last turn too");
    }
    #[test]
    fn last_run_stays_open_while_the_turn_runs() {
        let none = HashSet::new();
        let mut feed = vec![user(), tool("a", true), tool("b", true), say(), tool("c", true), tool("d", true), say()];
        let runs = |feed: &[FeedItem], under_way| folds(feed, &HashSet::new(), &none, under_way).iter().map(|f| f.run.clone()).collect::<Vec<_>>();
        assert_eq!(runs(&feed, true), [1..3], "text after it doesn't end the turn");
        assert_eq!(runs(&feed, false), [1..3, 4..6]);
        feed.push(item(FeedKind::User, "also this", "", true));
        assert_eq!(runs(&feed, true), [1..3], "an aside doesn't start a turn");
        feed.push(user());
        assert_eq!(runs(&feed, true), [1..3, 4..6], "a new turn without steps yet: the old ones stay folded");
    }
    #[test]
    fn fold_line_says_what_ran() {
        assert_eq!(fold_text(&[("Read: src/main.rs", Some(0.4)), ("Grep: biome in src/", Some(1.2))]), "Read 1 file, searched once  ·  1.6s");
        assert_eq!(fold_text(&[("Edit: src/main.rs", Some(2.8)), ("Bash: cargo test", Some(12.3))]), "Edited 1 file, ran 1 command  ·  15s");
        assert_eq!(fold_text(&[("Read: a", Some(1.0)), ("Read: a", None), ("Read: b", Some(1.0)), ("Glob: *", None), ("Grep: x", None)]), "Read 2 files, searched 2 times", "no time unless every step has one");
        assert_eq!(fold_text(&[("run: cargo test", None), ("Skill", None), ("TodoWrite", None), ("WebFetch: u", None), ("Agent: a", None)]), "Ran 1 command, 2 other steps, used the web once, sent 1 agent");
    }
    #[test]
    fn answers_share_even_columns() {
        assert_eq!([1, 2, 3, 4].map(|n| answer_cols(1060.0, n)), [1, 2, 3, 4]);
        assert_eq!([2, 3, 4].map(|n| answer_cols(620.0, n)), [2, 3, 2], "four go 2 x 2");
        assert_eq!([1, 3].map(|n| answer_cols(320.0, n)), [1, 1], "a narrow pane stacks them");
        assert_eq!(answer_cols(-5.0, 0), 1);
    }
}

/// A tool's run time: `0.4s`, `12s`, `2m 05s`.
fn fmt_secs(s: f64) -> String { if s < 10.0 { format!("{s:.1}s") } else { fmt_dur(s) } }

/// Terminal look: the working line at the end of the feed, `● Verb… (12s · 3 steps)` with a blinking block.
/// The "working" line at the end of the feed: time, steps and tokens of the turn under way. `quiet` = text or a file is
/// streaming above it, so no "thinking it through" under it.
/// `spend`: the whole chat's cost or tokens (`util::chat_spend`), the same text as its header and row (it steps up as each API call
/// ends); `ctx`: how much context the latest call read (0 = unknown).
fn term_now(ui: &mut egui::Ui, current: Option<&str>, since: Option<f64>, steps: usize, spend: Option<String>, ctx: u64, quiet: bool) {
    // Only the block blinks (twice a second) and the clock ticks (each second): frames at the blink's flips, not ~20 a second.
    let on = blink(ui, ui.available_rect_before_wrap());
    let v = VERBS[(now_ms() / 5000.0) as usize % VERBS.len()];
    let mut meta = vec![];
    if let Some(s) = since { meta.push(fmt_dur((now_ms() - s) / 1000.0)); }
    if steps > 0 { meta.push(format!("{steps} step{}", if steps == 1 { "" } else { "s" })); }
    if let Some(x) = spend { meta.push(x); }
    if ctx > 0 { meta.push(format!("{} context", tok_short(ctx))); }
    // A narrow pane drops the last parts instead of running off its edge; measured with the longest verb, so they don't come and go with it.
    let cell = ui.painter().layout_no_wrap("0".into(), egui::FontId::monospace(12.5), TERM_ACC).size().x.max(1.0);
    let room = (ui.available_width() / cell) as usize;
    let head = VERBS.iter().map(|v| v.chars().count()).max().unwrap_or(0) + 5; // "● ", "…" and the block
    while !meta.is_empty() && head + 3 + meta.join(" · ").chars().count() > room { meta.pop(); }
    let tail = if meta.is_empty() { String::new() } else { format!(" ({})", meta.join(" · ")) };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(RichText::new(format!("● {v}…{tail}")).family(egui::FontFamily::Monospace).size(12.5).color(TERM_ACC));
        if on { ui.label(RichText::new(" █").family(egui::FontFamily::Monospace).size(12.5).color(TERM_ACC)); }
        else { ui.label(RichText::new("  ").family(egui::FontFamily::Monospace).size(12.5)); }
    });
    if current.is_none() && !quiet { ui.label(RichText::new("  ⎿ thinking it through").family(egui::FontFamily::Monospace).size(12.0).color(DIM2)); }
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
    let w = if text.len() > 600 { wrap } else { (ui.painter().layout(text.to_string(), font.clone(), *TEXT, wrap).size().x.ceil() + 1.0).min(wrap) };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space((col - w - px * 2.0).max(0.0));
        egui::Frame::new().fill(*PANEL2).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(14)).inner_margin(Margin::symmetric(px as i8, py as i8)).show(ui, |ui| {
            ui.set_width(w);
            ui.add(egui::Label::new(RichText::new(text).font(font).color(TEXT)).wrap().selectable(true));
        });
    });
    ui.add_space(-1.0);
    ui.allocate_ui_with_layout(Vec2::new(col, 14.0), Layout::right_to_left(Align::Center), |ui| { ui.add_space(4.0); ui.label(RichText::new(when).size(11.0).color(DIM2)); });
}

/// Context (tokens the latest call read) above which a normal chat shows the quiet "new chat or Compact" line under its feed (less on a model with a small window: `chat::size_limit`).
const CONTEXT_HINT: u64 = 250_000;

/// "840", "1.8k", "48k", "1.2M": a live counter that still moves at small sizes.
fn tok_short(n: u64) -> String {
    if n < 1000 { n.to_string() } else if n < 10_000 { format!("{:.1}k", n as f64 / 1e3) } else if n < 1_000_000 { format!("{}k", n / 1000) } else { format!("{:.1}M", n as f64 / 1e6) }
}

/// "45s", "12m", "3h 05m", "2d 4h".
pub(crate) fn fmt_dur(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s < 60 { format!("{s}s") } else if s < 3600 { format!("{}m", s / 60) } else if s < 86400 { format!("{}h {:02}m", s / 3600, s % 3600 / 60) } else { format!("{}d {}h", s / 86400, s % 86400 / 3600) }
}

/// The live "what Claude is doing now" card at the end of the timeline, with orbiting sparks around the avatar.
pub(super) fn now_card(ui: &mut egui::Ui, current: Option<&str>, since: Option<f64>, steps: usize, maxw: f32) -> egui::Pos2 {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 9.0;
        let av = avatar(ui, 28.0, true);
        orbiters(ui, av.center(), 21.0, [BUSY, MAYBE, *ACCENT2]);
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

/// Rounded suggestion pill on the new-chat screen (CSS .suggest button).
pub(super) fn suggestion(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(12.5), *DIM);
    let (rect, resp) = ui.allocate_exact_size(g.size() + Vec2::new(26.0, 10.0), Sense::click());
    let h = resp.hovered();
    let rect = if h { rect.translate(Vec2::new(0.0, -1.0)) } else { rect };
    ui.painter().rect(rect, rect.height() / 2.0, white(if h { 0.06 } else { 0.04 }), Stroke::new(1.0, if h { alpha(*ACCENT, 0.65) } else { LINE2 }), egui::StrokeKind::Inside);
    ui.painter().galley_with_override_text_color(rect.center() - g.size() / 2.0, g, if h { *TEXT } else { *DIM });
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
        if i == 23 { p.rect_filled(bar.expand(2.0), 3.0, alpha(*ACCENT2, 0.25)); }
        let mut m = egui::Mesh::default();
        m.colored_vertex(bar.left_top(), alpha(*ACCENT2, a)); m.colored_vertex(bar.right_top(), alpha(*ACCENT2, a));
        m.colored_vertex(bar.right_bottom(), alpha(*ACCENT, a)); m.colored_vertex(bar.left_bottom(), alpha(*ACCENT, a));
        m.add_triangle(0, 1, 2); m.add_triangle(0, 2, 3);
        p.add(egui::Shape::mesh(m));
    }
}
