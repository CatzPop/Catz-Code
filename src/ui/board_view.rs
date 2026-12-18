// Dev board: the pipeline / metro view of a project's BOARD.md and the step detail under it.
use super::*;

impl Ui {
    // ---------- dev board ----------
    /// One project's board (`<project>/BOARD.md`) as a pipeline, with a tab per board on top.
    /// `project` "" = the first board with work left; a path without a board = the "plan a new board" screen for it.
    pub(super) fn board_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str) {
        let model = Some(self.prefs.model.clone()).filter(|m| !m.is_empty());
        let mode = Some(self.prefs.mode.clone());
        // Tabs go in project order (the maps have none).
        let with: Vec<(usize, &Project, &Arc<crate::board::Board>)> = snap.projects.iter().enumerate().filter(|(_, p)| !self.prefs.closed_boards.contains(&p.path)).filter_map(|(i, p)| snap.boards.get(&p.path).map(|b| (i, p, b))).collect();
        let cur: String = if !project.is_empty() { project.to_string() } else { with.iter().find(|x| x.2.done() < x.2.steps.len()).or(with.first()).map(|x| x.1.path.clone()).unwrap_or_default() };
        let pname = snap.projects.iter().find(|p| p.path == cur).map(|p| p.name.clone()).unwrap_or_else(|| basename(&cur));
        if with.iter().any(|x| x.1.path == cur) { self.board_plan_proj_last = cur.clone(); }
        let mut go: Option<String> = None;
        // The pane's header row: "Dev board", a condensed chip for every open board with steps (the open one lit),
        // a + menu (empty boards, new board in a project, closed boards), ‹ › ✕.
        // Badge: tasks waiting on the user (yellow), else the ones running (blue).
        let badge_of = |path: &str| snap.board_tasks.get(path).and_then(|t| {
            use crate::board::TaskState as T;
            let checks = snap.board_auto.checks.get(path);
            let you = t.iter().filter(|(id, x)| matches!(x.state, T::NeedsYou | T::Failed | T::Check) && !crate::board::check_pending(x.state, checks.and_then(|c| c.get(*id)))).count();
            let run = t.values().filter(|x| x.state == T::Running).count();
            if you > 0 { Some((you, YOU)) } else if run > 0 { Some((run, BUSY)) } else { None }
        });
        self.pane_head(ui, "Dev board", |me, ui| {
            let color = |i: usize| PROJECT_COLORS[i % PROJECT_COLORS.len()];
            let without: Vec<&Project> = snap.projects.iter().filter(|p| !snap.boards.contains_key(&p.path)).collect();
            let closed: Vec<&Project> = snap.projects.iter().filter(|p| snap.boards.contains_key(&p.path) && me.prefs.closed_boards.contains(&p.path)).collect();
            ui.spacing_mut().item_spacing.x = 4.0;
            // One line that scrolls sideways (wheel or drag) instead of wrapping; boards with work left first, finished ones after.
            let mut chips: Vec<&(usize, &Project, &Arc<crate::board::Board>)> = with.iter().filter(|x| !x.2.steps.is_empty() || x.1.path == cur).collect();
            chips.sort_by_key(|x| !x.2.steps.is_empty() && x.2.done() >= x.2.steps.len());
            egui::ScrollArea::horizontal().id_salt("board_chips").max_width((ui.max_rect().right() - ui.cursor().left() - 44.0).max(60.0)).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                // Bring the open board's chip into view when the open board changes (picked from elsewhere, e.g. the sidebar).
                let seen_id = egui::Id::unique(("board_chips_seen", me.cur_pane));
                let moved = ui.ctx().data(|d| d.get_temp::<String>(seen_id)).as_deref() != Some(cur.as_str());
                if moved { ui.ctx().data_mut(|d| d.insert_temp(seen_id, cur.clone())); }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (i, p, b) in chips.iter().map(|x| **x) {
                        let r = board_chip(ui, &p.name, color(i), b.done(), b.steps.len(), p.path == cur, badge_of(&p.path)).on_hover_text(&p.path);
                        if r.clicked() { go = Some(p.path.clone()); }
                        if p.path == cur && moved { r.scroll_to_me(None); }
                    }
                    // A project without a board, picked to plan one: lit so the bar still says where you are.
                    if !cur.is_empty() && !with.iter().any(|x| x.1.path == cur) { board_chip(ui, &pname, *DIM2, 0, 0, true, None).on_hover_text(&cur); }
                });
            });
            let empty: Vec<&(usize, &Project, &Arc<crate::board::Board>)> = with.iter().filter(|x| x.2.steps.is_empty() && x.1.path != cur).collect();
            let r = board_chip(ui, "", *DIM2, 0, 0, false, None).on_hover_text("Start a new board, open an empty one or reopen a closed one");
            let mut reopen: Option<String> = None;
            egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                if !empty.is_empty() {
                    ui.label(RichText::new("Empty boards").size(11.5).color(DIM2));
                    for (i, p, b) in &empty {
                        if board_chip(ui, &p.name, color(*i), b.done(), b.steps.len(), false, None).on_hover_text(&p.path).clicked() { go = Some(p.path.clone()); ui.close(); }
                    }
                }
                if !without.is_empty() {
                    if !empty.is_empty() { ui.add_space(4.0); }
                    ui.label(RichText::new("New board in").size(11.5).color(DIM2));
                    for p in &without { if ui.selectable_label(p.path == cur, &p.name).clicked() { go = Some(p.path.clone()); ui.close(); } }
                }
                if !closed.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Closed boards").size(11.5).color(DIM2));
                    for p in &closed { if ui.selectable_label(false, format!("Reopen {}", p.name)).on_hover_text(&p.path).clicked() { reopen = Some(p.path.clone()); ui.close(); } }
                }
            });
            if let Some(p) = reopen { me.prefs.closed_boards.remove(&p); me.prefs.save(); go = Some(p); }
        });
        egui::ScrollArea::vertical().id_salt(("board", &cur)).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(18, 10)).show(ui, |ui| {
                if let Some((_, p, b)) = with.iter().find(|x| x.1.path == cur) {
                    self.pipeline(ui, snap, p, b, &mode, &model);
                    ui.add_space(10.0);
                    ui.label(RichText::new("Click a station to see its prompt, what it needs and what it unlocks. Steps on different lines run at the same time. Tip: in any dashboard chat in a project you can also just say \"do step 3\".").size(11.5).color(DIM2));
                } else if cur.is_empty() {
                    ui.label(RichText::new("Dev board").font(bold(21.0)).color(TEXT));
                    ui.add_space(6.0);
                    ui.label(RichText::new("No boards yet. For work that takes more than one session (a game, a big feature), have Claude write the plan as numbered steps instead of prompts to paste. Each project gets a board here: start a step in a new chat with one click, or tell a chat \"do step 2\", and Claude ticks it off when it's done.").size(13.0).color(DIM));
                } else {
                    ui.label(RichText::new(format!("New board for {pname}")).font(bold(21.0)).color(TEXT));
                    ui.add_space(6.0);
                    ui.label(RichText::new(format!("No board in {pname} yet. Describe what you want to build below and Claude writes the steps into {pname}\\BOARD.md.")).size(13.0).color(DIM));
                }
                // Plan box
                ui.add_space(18.0);
                if self.board_plan_proj.is_empty() || !snap.projects.iter().any(|p| p.path == self.board_plan_proj) { self.board_plan_proj = self.default_project(snap); }
                let target = if cur.is_empty() { self.board_plan_proj.clone() } else { cur.clone() };
                let has = snap.boards.contains_key(&target);
                ui.horizontal(|ui| {
                    caps(ui, if has { "Plan more steps" } else { "Plan with Claude" }, *DIM);
                    if cur.is_empty() {
                        let tn = snap.projects.iter().find(|p| p.path == target).map(|p| p.name.clone()).unwrap_or_else(|| "Pick a project".into());
                        egui::ComboBox::from_id_salt("board_plan_proj").selected_text(format!("in {tn}")).show_ui(ui, |ui| {
                            for p in &snap.projects { if ui.selectable_label(p.path == target, &p.name).clicked() { self.board_plan_proj = p.path.clone(); } }
                        });
                    }
                });
                ui.add_space(6.0);
                let key = format!("board:{target}");
                let te_id = egui::Id::unique(("board_goal", &cur));
                let focused = ui.memory(|m| m.has_focus(te_id));
                let draft = self.drafts.entry(key.clone()).or_default();
                let user_h = crate::look::box_height(ui.ctx(), "board");
                let mut te_h = 0.0;
                let frame = input_frame(focused, 12, Margin::same(10)).show(ui, |ui| {
                    te_h = ui.add(egui::TextEdit::multiline(draft).id(te_id).frame(egui::Frame::NONE).desired_rows(3).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, user_h.unwrap_or(0.0)))
                        .hint_text("Describe what you want to build. Claude breaks it into steps on the board; it won't start the work.")).rect.height();
                });
                crate::look::size_grip(ui, "board", frame.response.rect, te_h, false, 40.0, 900.0);
                ui.add_space(6.0);
                let ready = !target.is_empty() && self.drafts.get(&key).is_some_and(|d| !d.trim().is_empty());
                ui.horizontal(|ui| {
                    if ui.add_enabled_ui(ready, |ui| button(ui, "Plan it", Btn::Primary, true)).inner.on_hover_text("Opens a new chat that writes the steps").clicked() {
                        let goal = self.drafts.remove(&key).unwrap_or_default();
                        if self.prefs.closed_boards.remove(&target) { self.prefs.save(); } // planning into a closed board opens it again
                        self.b.board_plan(&target, goal.trim(), mode.clone(), model.clone());
                    }
                    ui.label(RichText::new("Uses the model and permission mode picked on the new-chat screen.").size(11.5).color(DIM2));
                });
            });
        });
        if let Some(p) = go { self.select(Sel::Board(p)); }
    }

    /// The board as lists: each stage is a list left to right, its tasks are cards in it, and the picked task's
    /// prompt and buttons sit below. States come from `Snapshot.board_tasks`.
    pub(super) fn pipeline(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, b: &crate::board::Board, mode: &Option<String>, model: &Option<String>) {
        use crate::board::{Status, TaskState as T};
        use BoardAct as Act;
        let writable = b.errors.is_empty();
        let tasks = snap.board_tasks.get(&p.path);
        let state = |id: u32| tasks.and_then(|t| t.get(&id)).map(|t| t.state).unwrap_or_else(|| crate::board::task_state(b.step(id).map_or(Status::Todo, |s| s.status), b.stage_of(id).is_some_and(|i| b.stage_locked(i)), None));
        let n = b.stages.len();
        let auto = &snap.board_auto;
        let auto_on = auto.on.contains(&p.path);
        // A shared check run under way shows its minutes: they move without a new snapshot.
        let run = auto.runs.get(&p.path);
        let now = now_ms();
        if run.is_some() { ui.ctx().request_repaint_after(Duration::from_secs(5)); }
        // Starts that wait for the limit pause to end.
        let held: &[u32] = auto.held.get(&p.path).map_or(&[], |v| v.as_slice());
        let at_or_in = |ts: f64| { let w = crate::util::clock_or_in(ts); if w.starts_with("in ") { w } else { format!("at {w}") } };
        // A finished chat whose check or review is still under way: waits on the dashboard, not the user.
        let pending = |id: u32| crate::board::check_pending(state(id), auto.checks.get(&p.path).and_then(|c| c.get(&id)));
        let lead = b.current_stage().unwrap_or(n);
        let pick: Option<u32> = self.board_pick.get(&p.path).copied().filter(|id| b.step(*id).is_some())
            .or_else(|| b.steps.iter().map(|s| s.id).find(|id| state(*id) != T::Done).or(b.steps.first().map(|s| s.id)));
        // Only a station the user clicked lights up its line of needs and what it unlocks; the rest dims.
        let lit_pick: Option<u32> = self.board_pick.get(&p.path).copied().filter(|id| b.step(*id).is_some());
        // What a task says about itself and its buttons (main one first, "mark done" last): shared by its card and the prompt pane.
        let info = |id: u32, ts: T| -> (String, Color32, Vec<(&'static str, Btn, Act, &'static str)>) {
            let sid = tasks.and_then(|t| t.get(&id)).and_then(|t| t.session.as_ref());
            let sess = sid.and_then(|id| snap.sessions.iter().find(|s| s.session_id == *id));
            let (note, note_col): (String, Color32) = match ts {
                T::Failed => (sess.map(|s| s.label.clone()).unwrap_or_else(|| "Its chat stopped on an error".into()), BAD),
                T::NeedsYou => (sess.map(|s| s.last_activity.clone().unwrap_or_else(|| s.label.clone())).unwrap_or_else(|| "Its chat is waiting for you".into()), YOU),
                // The reviewer's reason when it is what stopped the step.
                T::Check => (match auto.checks.get(&p.path).and_then(|c| c.get(&id)).map(|c| &c.phase) {
                    Some(crate::board::CheckPhase::Paused(w)) if w.starts_with(crate::gate::REVIEW_SAYS) => format!("Needs review: {}", &w[crate::gate::REVIEW_SAYS.len()..]),
                    Some(crate::board::CheckPhase::Reviewing) => "Its chat ended · the reviewer is reading it".into(),
                    Some(crate::board::CheckPhase::Queued) => "Its chat ended · its check waits its turn".into(),
                    Some(crate::board::CheckPhase::Running) => match run.filter(|r| r.steps.contains(&id)) { Some(r) => format!("Its chat ended · check running · {}", mins((now - r.started) / 1000.0)), None => "Its chat ended · check running".into() },
                    _ => "Its chat ended without marking the step done".into() }, if pending(id) { *DIM } else { YOU }),
                T::Paused => (match auto.resume_at.get(&p.path).and_then(|m| m.get(&id)) { Some(t) => format!("Hit the usage limit · continues by itself {}", at_or_in(*t)), None => sess.map(|s| s.label.clone()).unwrap_or_else(|| "Its chat hit the usage limit".into()) }, YOU),
                T::Ready | T::Waiting if held.contains(&id) => (match crate::board::queue_time(auto.pause) { Some(t) => format!("Queued · starts {} (limit reset)", at_or_in(t)), None => "Queued · starts by itself when the pause ends".into() }, YOU),
                T::Running if sid.is_none() => ("Marked in progress by hand: no board chat to open".into(), *DIM),
                T::Waiting => (format!("Waits on {}", waits_on(b, id)), *DIM2),
                _ => (String::new(), *DIM),
            };
            let mut acts: Vec<(&'static str, Btn, Act, &'static str)> = match ts {
                T::Done => vec![("Open chat", Btn::Normal, Act::Open, "The chat that worked on this step")],
                T::Running => vec![("Open chat", Btn::Normal, Act::Open, "The chat working on this step")],
                T::NeedsYou => vec![("Answer", Btn::Primary, Act::Open, "Open its chat: it's waiting for you")],
                T::Failed => vec![("Retry", Btn::Primary, Act::Retry, "Tell the same chat to carry on from where it stopped"), ("Open chat", Btn::Normal, Act::Open, "See what went wrong")],
                T::Check if pending(id) => vec![("Open chat", Btn::Normal, Act::Open, "Its check or review is under way; the dashboard ticks the step off itself")],
                T::Check => vec![("Review", Btn::Primary, Act::Open, "Open its chat and see how far it got")],
                T::Paused => vec![("Continue", Btn::Primary, Act::Retry, "Tell the same chat to carry on from where it stopped"), ("Open chat", Btn::Normal, Act::Open, "The chat that worked on this step")],
                T::Ready => vec![("Start", Btn::Primary, Act::Start, "Open a new chat in this project that works on this step")],
                T::Waiting => vec![("Start anyway", Btn::Normal, Act::Start, "Start it now, before what it waits on is done")],
            };
            if sid.is_none() { acts.retain(|a| !matches!(a.2, Act::Open)); }
            if held.contains(&id) && matches!(ts, T::Ready | T::Waiting) { acts.insert(0, ("Start now anyway", Btn::Primary, Act::Anyway, "Ignore the limit pause and start the queued steps now")); }
            let (note, note_col) = match b.step(id).filter(|s| s.worktree) {
                Some(st) => { let (m, files) = worktree_merge(st, auto.checks.get(&p.path).and_then(|c| c.get(&id)));
                    let mut w = format!("Worktree board/{id} · {m}"); if !files.is_empty() { w += &format!(" in {}", files.join(", ")); }
                    (if note.is_empty() { w } else { format!("{note} · {w}") }, if matches!(m, "merge conflict" | "merge failed") { BAD } else { note_col }) }
                None => (note, note_col) };
            if matches!(ts, T::Running | T::NeedsYou | T::Failed | T::Check | T::Paused) && !pending(id) { acts.push(("Resolve", Btn::Normal, Act::Resolve, "Open a new chat that checks what's really finished, completes the rest and ticks the step off. Works even while another chat is on it")); }
            acts.push(if ts == T::Done { ("Mark not done", Btn::Ghost, Act::Set(Status::Todo), "Put this step back to do") } else { ("Mark done", Btn::Ghost, Act::Set(Status::Done), "Tick this step off yourself") });
            acts.push(("Delete", Btn::Ghost, Act::Delete, "Take this step off the board (removes it from BOARD.md)"));
            (note, note_col, acts)
        };
        let mut hit: Option<(u32, Act)> = None;

        // One row: plan name, progress and the controls. Narrow: the rare buttons fold into "•••" and the path goes.
        let mut intro = b.intro.lines();
        let plan = intro.next().unwrap_or("").trim_start_matches("Board:").trim();
        let notes = intro.collect::<Vec<_>>().join("\n");
        let pcol = PROJECT_COLORS[snap.projects.iter().position(|x| x.path == p.path).unwrap_or(0) % PROJECT_COLORS.len()];
        let (done, total) = (b.done(), b.steps.len());
        let count = |f: &dyn Fn(T) -> bool| b.steps.iter().filter(|s| f(state(s.id))).count();
        let run_n = count(&|t| t == T::Running);
        let you_n = b.steps.iter().filter(|s| matches!(state(s.id), T::NeedsYou | T::Failed | T::Check) && !pending(s.id)).count();
        let (wide, show_path) = (ui.available_width() >= 900.0, ui.available_width() >= 1100.0);
        let file = crate::board::path_for(&p.path).to_string_lossy().to_string();
        let mut tool: Option<&str> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if wide {
                    if button(ui, "Close board", Btn::Ghost, true).on_hover_text("Take this board off the Dev board. BOARD.md stays in the project; reopen it from \"+ New board\".").clicked() { tool = Some("close"); }
                    if button(ui, "Open file", Btn::Ghost, true).on_hover_text(&file).clicked() { tool = Some("open"); }
                    if writable && (total > 0 || b.staged) {
                        if button(ui, "Clear all", Btn::Ghost, true).on_hover_text("Remove every step and stage from BOARD.md; the title and notes at the top stay").clicked() { tool = Some("all"); }
                        if done > 0 && button(ui, "Clear done", Btn::Ghost, true).on_hover_text("Remove the finished steps from BOARD.md, and stages left with no step; the rest stay").clicked() { tool = Some("done"); }
                    }
                } else {
                    let r = button(ui, "•••", Btn::Ghost, true).on_hover_text("Clear done, Clear all, Open file, Close board");
                    egui::Popup::menu(&r).show(|ui| {
                        ui.set_min_width(150.0);
                        if writable && done > 0 && ui.button("Clear done").on_hover_text("Remove the finished steps from BOARD.md, and stages left with no step; the rest stay").clicked() { tool = Some("done"); ui.close(); }
                        if writable && (total > 0 || b.staged) && ui.button("Clear all").on_hover_text("Remove every step and stage from BOARD.md; the title and notes at the top stay").clicked() { tool = Some("all"); ui.close(); }
                        if ui.button("Open file").on_hover_text(&file).clicked() { tool = Some("open"); ui.close(); }
                        if ui.button("Close board").on_hover_text("Take this board off the Dev board. BOARD.md stays in the project; reopen it from \"+ New board\".").clicked() { tool = Some("close"); ui.close(); }
                    });
                }
                if writable && auto_on {
                    // Stuck while running by itself (a restart, a check paused): ready steps nobody started, checks that wait for you.
                    let stuck: Vec<u32> = b.steps.iter().map(|s| s.id).filter(|id| state(*id) == T::Ready && !held.contains(id)).collect();
                    let mut paused: Vec<u32> = auto.checks.get(&p.path).map(|m| m.iter().filter(|(_, c)| matches!(c.phase, crate::board::CheckPhase::Paused(_))).map(|(id, _)| *id).collect()).unwrap_or_default();
                    paused.sort();
                    if auto.pause.is_none() && (!stuck.is_empty() || !paused.is_empty()) && button(ui, "Resume", Btn::Primary, true).on_hover_text("Starts every ready step that hasn't started (after a restart the board doesn't start them by itself) and runs paused checks again.\nAlso starts steps in a stage with a failed or to-check step.").clicked() {
                        if !stuck.is_empty() { self.b.board_start_many(&p.path, stuck, mode.clone(), model.clone()); }
                        for id in paused { self.b.board_check_rerun(&p.path, id); }
                    }
                    if crate::look::switch(ui, true, "Runs by itself").on_hover_text("On: a step starts by itself as soon as everything it needs is done.\nIt never goes past a failed or to-check step, and waits while a usage limit is nearly full.\nClick to stop after the steps that are running now.").clicked() { self.b.board_auto_set(&p.path, false, mode.clone(), model.clone()); }
                } else if writable && lead < n {
                    if button(ui, "Run board", Btn::Primary, true).on_hover_text("Starts every ready step now, each in its own chat, then each next step by itself as soon as everything it needs is done.\nIt never goes past a failed or to-check step, and waits while a usage limit is nearly full.\nIts chats use the model and permission mode picked on the new-chat screen.").clicked() {
                        self.b.board_auto_set(&p.path, true, mode.clone(), model.clone());
                        let ids: Vec<u32> = b.steps.iter().map(|s| s.id).filter(|id| state(*id) == T::Ready && !held.contains(id)).collect();
                        if !ids.is_empty() { self.b.board_start_many(&p.path, ids, mode.clone(), model.clone()); }
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 9.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 5.0, pcol);
                    let w = ui.available_width();
                    ui.scope(|ui| {
                        ui.set_max_width((w * 0.45).max(90.0));
                        let t = ui.add(egui::Label::new(RichText::new(if plan.is_empty() { p.name.as_str() } else { plan }).font(bold(15.0)).color(TEXT)).truncate());
                        if !notes.trim().is_empty() { t.on_hover_text(notes.trim()); }
                    });
                    if show_path { ui.add(egui::Label::new(RichText::new(&p.path).size(11.5).color(DIM2)).truncate()); }
                    let mut job = egui::text::LayoutJob::default();
                    let mut part = |t: String, f: egui::FontId, c: Color32| job.append(&t, 0.0, egui::TextFormat { font_id: f, color: c, ..Default::default() });
                    part(format!("{done} of {total} done"), semibold(12.5), if total > 0 && done == total { OK } else { *DIM });
                    if run_n > 0 { part(format!("  ·  {run_n} running"), egui::FontId::proportional(12.5), BUSY); }
                    if you_n > 0 { part(format!("  ·  {you_n} need{} you", if you_n == 1 { "s" } else { "" }), egui::FontId::proportional(12.5), YOU); }
                    ui.add(egui::Label::new(job).truncate());
                });
            });
        });
        // One heading per `# Feature`: its number, title and progress. A click picks its first step not done; a finished feature goes quiet.
        if !b.features.is_empty() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(16.0, 4.0);
                for f in &b.features {
                    let ids: Vec<u32> = b.steps.iter().filter(|s| b.feature_of(s.id).is_some_and(|x| x.num == f.num)).map(|s| s.id).collect();
                    let fd = ids.iter().filter(|id| b.step(**id).is_some_and(|s| s.status == crate::board::Status::Done)).count();
                    let all = !ids.is_empty() && fd == ids.len();
                    let mut job = egui::text::LayoutJob::default();
                    let fmt = |font: egui::FontId, color: Color32| egui::TextFormat { font_id: font, color, ..Default::default() };
                    job.append(&format!("{}  ", f.num), 0.0, fmt(egui::FontId::proportional(12.0), *DIM2));
                    job.append(if f.title.is_empty() { "Feature" } else { f.title.as_str() }, 0.0, fmt(semibold(12.5), if all { *DIM } else { *TEXT }));
                    job.append(&format!("  {fd}/{}", ids.len()), 0.0, fmt(egui::FontId::proportional(12.0), if all { OK } else { *DIM }));
                    let r = ui.add(egui::Label::new(job).sense(Sense::click()));
                    let tip = if f.note.trim().is_empty() { format!("Feature {}: {fd} of {} steps done", f.num, ids.len()) } else { format!("Feature {}: {fd} of {} steps done\n\n{}", f.num, ids.len(), f.note.trim()) };
                    if r.on_hover_text(tip).clicked() {
                        if let Some(id) = ids.iter().copied().find(|id| state(*id) != T::Done).or(ids.first().copied()) { self.board_pick.insert(p.path.clone(), id); }
                    }
                }
            });
        }
        match tool {
            Some("close") => {
                if auto_on { self.b.board_auto_set(&p.path, false, mode.clone(), model.clone()); }
                self.prefs.closed_boards.insert(p.path.clone()); self.prefs.save(); self.board_plan_proj_last.clear();
                self.select(Sel::Board(String::new()));
            }
            Some("open") => self.b.open_file(&file),
            Some("all") => self.board_clear = Some((p.path.clone(), false)),
            Some("done") => self.board_clear = Some((p.path.clone(), true)),
            _ => {}
        }
        if let Some((_, only_done)) = self.board_clear.clone().filter(|c| c.0 == p.path) {
            ui.add_space(8.0);
            egui::Frame::new().fill(alpha(BAD, 0.08)).stroke(Stroke::new(1.0, alpha(BAD, 0.35))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let (n, msg) = if only_done { (b.done(), "finished step") } else { (b.steps.len(), "step") };
                    let running = if only_done { String::new() } else { " Running steps lose their place on the board; their chats keep going.".into() };
                    let stages = if only_done { " and stages left empty" } else { " and every stage" };
                    ui.label(RichText::new(format!("Remove {n} {msg}{}{stages} from BOARD.md?{running}", if n == 1 { "" } else { "s" })).font(semibold(12.5)).color(BAD));
                    if button(ui, "Clear", Btn::Normal, true).clicked() { self.b.board_clear(&p.path, only_done); self.board_pick.remove(&p.path); self.board_clear = None; }
                    if button(ui, "Cancel", Btn::Ghost, true).clicked() { self.board_clear = None; }
                });
            });
        }
        if !writable {
            ui.add_space(8.0);
            egui::Frame::new().fill(alpha(BAD, 0.08)).stroke(Stroke::new(1.0, alpha(BAD, 0.35))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("BOARD.md has a problem. It's shown as it is: nothing here changes it or starts chats until the file is fixed.").font(semibold(12.5)).color(BAD));
                for e in &b.errors { ui.label(RichText::new(e).size(12.5).color(TEXT)); }
            });
        }
        if let Some(pz) = auto.pause {
            ui.add_space(6.0);
            egui::Frame::new().fill(alpha(YOU, 0.08)).stroke(Stroke::new(1.0, alpha(YOU, 0.35))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                // One line: the buttons stay on the right, the sentence is cut when the pane is narrow.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !held.is_empty() && button(ui, "Don't start them", Btn::Ghost, true).on_hover_text("Forget the starts that are waiting on this board").clicked() { self.b.board_unhold(&p.path); }
                        if button(ui, "Start now anyway", Btn::Normal, true).on_hover_text("Stop waiting for this limit: waiting starts go now, and new ones start right away until it resets").clicked() { self.b.board_start_anyway(); }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let head = match pz.until.map(crate::util::clock_or_in) { Some(w) if w.starts_with("in ") => format!("Paused: resets {w}"), Some(w) => format!("Paused until {w}"), None => "Paused until the limit resets".into() };
                            let mut job = egui::text::LayoutJob::default();
                            job.append(&head, 0.0, egui::TextFormat { font_id: semibold(12.5), color: YOU, ..Default::default() });
                            let mut rest = format!("   {} limit at {}%.", if pz.weekly { "Weekly" } else { "5-hour" }, pz.pct.round() as i64);
                            if !held.is_empty() { rest += &format!(" {} task{} start{} then.", held.len(), if held.len() == 1 { "" } else { "s" }, if held.len() == 1 { "s" } else { "" }); } else { rest += " Nothing new starts; running chats keep going."; }
                            job.append(&rest, 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.5), color: *TEXT, ..Default::default() });
                            ui.add(egui::Label::new(job).truncate()).on_hover_text(format!("The {} limit is at {}%. Nothing new starts; running chats keep going.", if pz.weekly { "weekly" } else { "5-hour" }, pz.pct.round() as i64));
                        });
                    });
                });
            });
        }
        ui.add_space(8.0);

        // The board runs one chat at a time: offer to regroup it.
        if let (true, Some(left)) = (writable, b.serial_open()) {
            egui::Frame::new().fill(alpha(BUSY, 0.07)).stroke(Stroke::new(1.0, alpha(BUSY, 0.3))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 7)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                    ui.label(RichText::new("One chat at a time").font(semibold(12.5)).color(BUSY));
                    ui.label(RichText::new(if b.staged { format!("{left} stages not started yet hold one step each, so they run one after another.") } else { format!("This board has no stages, so its {left} steps left run one after another.") }).size(12.5).color(TEXT));
                    if button(ui, "Regroup", Btn::Normal, true).on_hover_text("Opens a chat that reads the steps not started yet and puts the ones that don't need each other or the same files into the same stage.\nDone and running steps stay as they are; it doesn't start any work.").clicked() { self.b.board_regroup(&p.path, mode.clone(), model.clone()); }
                });
            });
            ui.add_space(8.0);
        }
        self.metro_view(ui, p, b, &state, &info, pick, lit_pick, writable, &mut hit, snap);
        if let Some((id, act)) = hit {
            match act {
                Act::Open => if let Some(s) = tasks.and_then(|t| t.get(&id)).and_then(|t| t.session.clone()) { self.select(Sel::Session(s)); },
                Act::Start => self.b.board_start(&p.path, id, mode.clone(), model.clone()),
                Act::Retry => self.b.board_retry(&p.path, id, mode.clone(), model.clone()),
                Act::Resolve => self.b.board_resolve(&p.path, id, mode.clone(), model.clone()),
                Act::Delete => self.board_del = Some((p.path.clone(), id)),
                Act::Fix => self.b.board_check_fix(&p.path, id),
                Act::Rerun => self.b.board_check_rerun(&p.path, id),
                Act::Stop => self.b.board_check_stop(&p.path),
                Act::Anyway => self.b.board_start_anyway(),
                Act::Set(s) => self.b.board_set(&p.path, id, s),
            }
        }
    }

    /// The board as a metro map on a time line: `board_metro::build_parts` lays the steps out in four parts left to right (done, now =
    /// running or waiting for you, next = ready, later = waiting on other steps), each under a caption; inside a part a step sits right
    /// of what it needs and a chain stays on one row. Every line ends in an arrow at the step it unlocks.
    /// Station ring in the state colour (filled = done, dashed = waiting), name above, action or "waits on" chips below; the line
    /// out of a station takes that station's state (green solid = done, blue moving dashes = running, dashed = not finished).
    /// A clicked station lights up what it needs and what it unlocks and dims the rest; its prompt opens below the map.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn metro_view(&mut self, ui: &mut egui::Ui, p: &Project, b: &crate::board::Board, state: &dyn Fn(u32) -> crate::board::TaskState, info: &dyn Fn(u32, crate::board::TaskState) -> (String, Color32, Vec<(&'static str, Btn, BoardAct, &'static str)>), pick: Option<u32>, lit_pick: Option<u32>, writable: bool, hit: &mut Option<(u32, BoardAct)>, snap: &Snapshot) {
        use crate::board::TaskState as T;
        use egui::{pos2, vec2, Pos2, Shape};
        let held: &[u32] = snap.board_auto.held.get(&p.path).map_or(&[], |v| v.as_slice());
        // A finished chat whose check or review is under way draws as running: it waits on the dashboard, not the user.
        let pending = |id: u32| crate::board::check_pending(state(id), snap.board_auto.checks.get(&p.path).and_then(|c| c.get(&id)));
        let g = crate::board_metro::Geom::default();
        let raw: Vec<(u32, Vec<u32>)> = b.steps.iter().map(|s| (s.id, b.needs(s.id))).collect();
        let part = |id: u32| match state(id) { T::Done => 0, T::Ready => 2, T::Waiting => 3, _ => 1 };
        let m = crate::board_metro::build_parts(&crate::board_metro::reduce(&raw), &part, &g);
        if m.nodes.is_empty() { return; }
        // The clicked station, what it needs (all the way back) and what it unlocks (all the way on).
        let lit: Option<HashSet<u32>> = lit_pick.map(|id| {
            let mut set: HashSet<u32> = [id].into();
            for fwd in [false, true] {
                let mut todo = vec![id];
                while let Some(x) = todo.pop() {
                    for e in &m.edges {
                        let (a, z) = if fwd { (e.from, e.to) } else { (e.to, e.from) };
                        if a == x && set.insert(z) { todo.push(z); }
                    }
                }
            }
            set
        });
        let on = |id: u32| lit.as_ref().is_none_or(|l| l.contains(&id));
        let t = ui.input(|i| i.time) as f32;
        let mut clicked: Option<u32> = None;
        let mut bg_clicked = false;
        egui::ScrollArea::horizontal().id_salt(("metro", &p.path)).auto_shrink([false, true]).show(ui, |ui| {
            // A caption strip over the map: DONE / NOW / NEXT / LATER over their columns, a faint divider between two parts.
            const CAP: f32 = 18.0;
            let (rect, bg) = ui.allocate_exact_size(vec2(m.size.x.max(ui.available_width()), m.size.y.max(70.0) + CAP), Sense::click());
            bg_clicked = bg.clicked();
            let o = rect.min.to_vec2() + vec2(0.0, CAP);
            let painter = ui.painter_at(rect);
            let colx = |c: usize| o.x + g.x0 + c as f32 * g.col_w;
            for (k, &(part, c0, _)) in m.parts.iter().enumerate() {
                let (word, col) = match part { 0 => ("DONE", OK), 1 => ("NOW", BUSY), 2 => ("NEXT", *TEXT), _ => ("LATER", *DIM) };
                let left = if k == 0 { rect.min.x + 12.0 } else { colx(c0) - g.col_w / 2.0 + 12.0 };
                painter.text(pos2(left, rect.min.y + 4.0), egui::Align2::LEFT_TOP, word, semibold(11.0), alpha(col, 0.85));
                if k > 0 { let x = colx(c0) - g.col_w / 2.0; painter.line_segment([pos2(x, rect.min.y + 2.0), pos2(x, rect.max.y - 2.0)], Stroke::new(1.0, alpha(*TEXT, 0.08))); }
            }
            let mut moving = false;
            // Lines first, stations over them.
            for e in &m.edges {
                let fs = state(e.from);
                let lit_line = on(e.from) && on(e.to);
                let strong = lit_pick.is_some() && lit_line;
                let base = match fs { T::Done => OK, T::Running => BUSY, T::Check if pending(e.from) => BUSY, T::Ready => alpha(*TEXT, 0.7), s => task_color(s) };
                let stroke = Stroke::new(if strong { 4.5 } else { 3.0 }, if lit_line { alpha(base, 0.85) } else { alpha(base, 0.12) });
                let pts: Vec<Pos2> = e.path.iter().map(|q| *q + o).collect();
                match fs {
                    T::Done => { painter.add(Shape::line(pts.clone(), stroke)); }
                    T::Running => { moving = true; painter.extend(Shape::dashed_line_with_offset(&pts, stroke, &[9.0], &[6.0], (t * 22.0).rem_euclid(15.0))); }
                    _ => { painter.extend(Shape::dashed_line(&pts, stroke, 3.0, 7.0)); }
                }
                // Arrow head just outside the ring of the step this line unlocks.
                if let [.., a, z] = pts[..] {
                    let d = (z - a).normalized();
                    let tip = z - d * 11.5;
                    let (back, side) = (tip - d * 9.0, vec2(-d.y, d.x) * 5.0);
                    painter.add(Shape::convex_polygon(vec![tip, back + side, back - side], stroke.color, Stroke::NONE));
                }
            }
            if moving { ui.ctx().request_repaint_after(Duration::from_millis(50)); }
            // A long board opens on the step you are at, not at step 1 (once per board while this window lives).
            let seen = egui::Id::new(("metro-seen", &p.path));
            if !ui.data(|d| d.get_temp::<bool>(seen).unwrap_or(false)) {
                ui.data_mut(|d| d.insert_temp(seen, true));
                if let Some(n) = pick.and_then(|id| m.node(id)) { ui.scroll_to_rect(n.hit.translate(o).expand2(vec2(120.0, 0.0)), Some(Align::Center)); }
            }
            for n in &m.nodes {
                let Some(st) = b.step(n.id) else { continue };
                let ts = state(n.id);
                let col = if pending(n.id) { BUSY } else { task_color(ts) };
                let d = |c: Color32| if on(n.id) { c } else { alpha(c, 0.22) };
                let c = n.center + o;
                let r = ui.interact(n.hit.translate(o), ui.id().with(("metro", n.id)), Sense::click());
                if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                if r.clone().on_hover_text(match feature_line(b, st.id) { Some(f) => format!("{}. {}\n{f}", b.step_ref(st.id), st.title), None => format!("{}. {}", b.step_ref(st.id), st.title) }).clicked() { clicked = Some(n.id); }
                // Ring
                if pick == Some(n.id) { painter.circle_stroke(c, 11.5, Stroke::new(2.0, white(0.35))); }
                match ts {
                    T::Done => { painter.circle_filled(c, 9.0, d(col)); }
                    T::Waiting => {
                        painter.circle_filled(c, 9.0, BG);
                        let ring: Vec<Pos2> = (0..=24).map(|k| { let a = k as f32 / 24.0 * std::f32::consts::TAU; c + vec2(a.cos(), a.sin()) * 8.0 }).collect();
                        painter.extend(Shape::dashed_line(&ring, Stroke::new(2.0, d(col)), 3.0, 3.0));
                    }
                    _ => { painter.circle_filled(c, 9.0, BG); painter.circle_stroke(c, 7.5, Stroke::new(3.5, d(col))); }
                }
                // Name above
                let quiet = matches!(ts, T::Done | T::Waiting);
                let mut job = egui::text::LayoutJob::default();
                job.append(&format!("{}  ", b.step_ref(st.id)), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: d(*DIM2), ..Default::default() });
                job.append(&st.title, 0.0, egui::TextFormat { font_id: if quiet { egui::FontId::proportional(12.5) } else { semibold(12.5) }, color: d(if quiet { *DIM } else { *TEXT }), ..Default::default() });
                let spent = snap.tokens.step_total(&p.path, n.id);
                if spent > 0 { job.append(&format!("  {}", crate::util::fmt_tokens(spent)), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(11.0), color: d(*DIM2), ..Default::default() }); }
                job.wrap = egui::text::TextWrapping { max_width: n.label_w, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let gal = painter.layout_job(job);
                let tr = egui::Rect::from_min_size(pos2(c.x - gal.size().x / 2.0, c.y - g.label_gap - gal.size().y), gal.size());
                painter.rect_filled(tr.expand2(vec2(4.0, 1.0)), 4.0, BG);
                painter.galley(tr.min, gal, *TEXT);
                // Below: what it waits on, or what to do
                let by = c.y + g.label_gap;
                let small = egui::FontId::proportional(11.5);
                if ts == T::Waiting {
                    let open = b.waits_list(n.id, |y| b.is_working(y));
                    let lead = painter.layout_no_wrap("waits on".into(), small.clone(), d(*DIM2));
                    // As many chips as fit under the ring without touching a line: long names first, then short, then just the ids.
                    let budget = n.below_w - lead.size().x - 8.0;
                    let mut best: (Vec<(String, Color32)>, usize) = (vec![], 0);
                    for cutn in [18usize, 8, 0] {
                        let chips: Vec<(String, Color32)> = open.iter().take(4).map(|(x, f)| (match f { Some(f) if cutn > 0 => format!("{}: {}", b.step_ref(*x), cut(f, cutn)), _ => b.step_ref(*x) }, task_color(state(*x)))).collect();
                        let (mut acc, mut k) = (0.0, 0);
                        for (i, (s, _)) in chips.iter().enumerate() {
                            let w = painter.layout_no_wrap(s.clone(), semibold(11.0), *DIM).size().x + 14.0;
                            let more = (open.len() - i - 1 > 0) as usize as f32 * 30.0;
                            if acc + w + more > budget { break; }
                            acc += w; k += 1;
                        }
                        best = (chips, k);
                        if best.1 >= open.len().min(4).min(2) { break; }
                    }
                    let (mut shown, k) = best;
                    let k = k.max(1).min(shown.len());
                    shown.truncate(k);
                    if open.len() > k { shown.push((format!("+{}", open.len() - k), *DIM2)); }
                    let chips: Vec<_> = shown.iter().map(|(s, cc)| (painter.layout_no_wrap(s.clone(), semibold(11.0), d(*cc)), *cc)).collect();
                    let total = lead.size().x + chips.iter().map(|(g, _)| g.size().x + 14.0).sum::<f32>();
                    let mut x = c.x - total / 2.0;
                    painter.rect_filled(egui::Rect::from_min_size(pos2(x - 4.0, by), vec2(total + 8.0, 16.0)), 4.0, BG);
                    painter.galley(pos2(x, by + 8.0 - lead.size().y / 2.0), lead.clone(), *DIM2);
                    x += lead.size().x;
                    for (gl, cc) in chips {
                        let w = gl.size().x + 10.0;
                        let cr = egui::Rect::from_min_size(pos2(x + 4.0, by), vec2(w, 16.0));
                        painter.rect_filled(cr, 8.0, d(alpha(cc, 0.18)));
                        painter.galley(cr.center() - gl.size() / 2.0, gl, cc);
                        x += w + 4.0;
                    }
                } else if ts != T::Done {
                    let (_, _, acts) = info(n.id, ts);
                    let main = acts.first().copied().filter(|a| matches!(a.2, BoardAct::Start | BoardAct::Open | BoardAct::Retry) && !matches!(ts, T::Running));
                    let (text, tc, act) = match (ts, main) {
                        (T::Ready, _) if held.contains(&n.id) => ("held up".to_string(), YOU, None),
                        (T::Running, _) => ("running".to_string(), BUSY, None),
                        (_, Some(a)) => (a.0.to_string(), col, Some(a)),
                        _ => (task_word(ts).to_string(), col, None),
                    };
                    let gl = painter.layout_no_wrap(text, semibold(11.5), d(tc));
                    let pr = egui::Rect::from_center_size(pos2(c.x, by + 8.0), vec2(gl.size().x + 16.0, 16.0));
                    if let Some((label, _, a, tip)) = act {
                        let en = writable || matches!(a, BoardAct::Open);
                        let pr_r = ui.interact(pr, ui.id().with(("metro-act", n.id)), if en { Sense::click() } else { Sense::hover() });
                        if pr_r.hovered() && en { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                        painter.rect_filled(pr, 9.0, d(alpha(tc, if pr_r.hovered() && en { 0.34 } else { 0.18 })));
                        painter.rect_stroke(pr, 9.0, Stroke::new(1.0, d(alpha(tc, 0.5))), egui::StrokeKind::Inside);
                        if pr_r.on_hover_text(if en { tip } else { "Fix the board file first" }).clicked() && en { *hit = Some((n.id, a)); }
                        let _ = label;
                    }
                    painter.galley(pr.center() - gl.size() / 2.0, gl, tc);
                }
            }
        });
        if let Some(id) = clicked { if lit_pick == Some(id) { self.board_pick.remove(&p.path); } else { self.board_pick.insert(p.path.clone(), id); } }
        else if bg_clicked { self.board_pick.remove(&p.path); }
        if let Some(st) = pick.and_then(|id| b.step(id)) {
            let ts = state(st.id);
            let (note, note_col, acts) = info(st.id, ts);
            self.board_detail(ui, snap, p, st, ts, &note, note_col, &acts, writable, hit);
        }
    }

    /// The picked step: its state, buttons and prompt, drawn right under its stage.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn board_detail(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, st: &crate::board::Step, ts: crate::board::TaskState, note: &str, note_col: Color32, acts: &[(&'static str, Btn, BoardAct, &'static str)], writable: bool, hit: &mut Option<(u32, BoardAct)>) {
        use {crate::board::TaskState as T, BoardAct as Act};
        let pending = |id: u32| crate::board::check_pending(ts, snap.board_auto.checks.get(&p.path).and_then(|c| c.get(&id)));
        let bd = snap.boards.get(&p.path).map(|b| b.as_ref());
        let sref = |id: u32| bd.map_or_else(|| id.to_string(), |b| b.step_ref(id));
        ui.add_space(6.0);
        egui::Frame::new().fill(*PANEL2).stroke(Stroke::new(1.0, alpha(*ACCENT, 0.45))).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(12, 10)).outer_margin(Margin { left: 14, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.push_id(("board_det", &p.path, st.id), |ui| {
            ui.horizontal_top(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (label, look, act, tip) in acts.iter().rev() {
                        let on = writable || matches!(act, Act::Open);
                        if ui.add_enabled_ui(on, |ui| button(ui, label, *look, true)).inner.on_hover_text(if on { *tip } else { "Fix the board file first" }).clicked() { *hit = Some((st.id, *act)); }
                    }
                    ui.add_space(6.0);
                    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = 9.0;
                        ui.vertical(|ui| { ui.add_space(2.0); task_glyph(ui, ts); });
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 5.0;
                            // "Quick replies 2/5" over the title of a step in a `# Feature`; the title starts with the number as written ("2. ...").
                            if let Some(f) = bd.and_then(|b| feature_line(b, st.id)) { ui.label(RichText::new(f).font(semibold(11.5)).color(DIM)); }
                            let num = bd.map_or_else(|| st.id.to_string(), |b| b.step_ref(st.id));
                            ui.add(egui::Label::new(RichText::new(format!("{num}. {}", st.title)).font(semibold(15.0)).color(TEXT)).wrap());
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if pending(st.id) { pill(ui, "checking", BUSY, true); } else { pill(ui, task_word(ts), task_color(ts), !matches!(ts, T::Ready | T::Waiting)); }
                                if !note.is_empty() { ui.label(RichText::new(note).size(12.5).color(note_col)); }
                                let spent = snap.tokens.step_total(&p.path, st.id);
                                if spent > 0 { ui.label(RichText::new(format!("{} tokens", crate::util::fmt_tokens(spent))).size(12.0).color(DIM2)); }
                            });
                            // Which Claude Code agent the step's new chat runs as: its `Agent:` line, or what's picked here.
                            let list = snap.agents.get(&p.path).cloned().unwrap_or_default();
                            if writable && matches!(ts, T::Ready | T::Waiting) && (!list.is_empty() || st.agent.is_some()) {
                                let picked = self.b.board_agent(&p.path, st.id);
                                let sugg = st.agent.clone();
                                let cur = picked.clone().or(sugg.clone()).filter(|a| !a.is_empty());
                                let text = match &cur {
                                    Some(a) if !list.contains(a) => format!("Agent: {a} (not found, starts without)"),
                                    Some(a) => format!("Agent: {a}{}", if picked.is_none() { " (suggested)" } else { "" }),
                                    None => "Agent: none".to_string(),
                                };
                                let mut set: Option<Option<String>> = None;
                                egui::ComboBox::from_id_salt(("board_agent", &p.path, st.id)).selected_text(RichText::new(text).size(12.5)).show_ui(ui, |ui| {
                                    if ui.selectable_label(cur.is_none(), "None (plain Claude)").clicked() { set = Some(if sugg.is_none() { None } else { Some(String::new()) }); }
                                    for a in &list {
                                        let s = sugg.as_deref() == Some(a.as_str());
                                        if ui.selectable_label(cur.as_deref() == Some(a.as_str()), if s { format!("{a} (suggested)") } else { a.clone() }).clicked() { set = Some(if s { None } else { Some(a.clone()) }); }
                                    }
                                }).response.on_hover_text("The Claude Code agent this step's chat starts as (claude --agent). Agents come from .claude/agents in the project or your user folder.");
                                if let Some(v) = set { self.b.board_set_agent(&p.path, st.id, v); }
                            }
                        });
                    });
                });
            });
            // What its chat's last turn did (the same note as the chat's Activity tab).
            if let Some(r) = snap.board_tasks.get(&p.path).and_then(|t| t.get(&st.id)).and_then(|t| t.session.as_ref()).and_then(|sid| snap.sessions.iter().find(|s| s.session_id == *sid)).and_then(|s| s.recap.as_deref()) {
                ui.add_space(4.0);
                crate::look::fold(ui, ui.scope_id().with("fold_turn"), "Its chat's last turn", r, true, |ui| { ui.add(egui::Label::new(RichText::new(r).size(12.5).color(TEXT)).wrap()); });
            }
            // The wrap-up of the step's stage, once the whole stage is finished (a note for the user; it isn't in BOARD.md).
            if let Some(w) = snap.boards.get(&p.path).and_then(|b| b.stage_of(st.id).map(|i| crate::board::stage_key(b, i))).and_then(|k| snap.board_auto.wraps.get(&p.path).and_then(|m| m.get(&k))) {
                ui.add_space(4.0);
                crate::look::fold(ui, ui.scope_id().with("fold_wrap"), "Stage wrap-up", w, true, |ui| { ui.add(egui::Label::new(RichText::new(w).size(12.5).color(TEXT)).wrap()); });
            }
            if let Some(g) = snap.board_auto.checks.get(&p.path).and_then(|m| m.get(&st.id)) {
                use crate::board::CheckPhase as P;
                ui.add_space(8.0);
                let failed = g.result.as_ref().is_some_and(|r| !r.passed());
                // A step with no check of its own is here for the reviewer alone (a worktree step: for its merge).
                let plain = g.command.is_empty() && !st.worktree;
                // `Checks: shared`: the one run under way in this project, and whether it stands for this step.
                let run = snap.board_auto.runs.get(&p.path);
                let mine = run.filter(|r| g.phase == P::Running && r.steps.contains(&st.id));
                let (word, col) = match &g.phase { P::Running => ("Check running", BUSY), P::Queued => ("Check waiting its turn", BUSY), P::Reviewing => ("Reviewer is reading how its chat ended", BUSY), P::Passed if plain => ("Reviewed: done", OK), P::Passed => ("Check passed", OK), P::Fixing if g.result.is_some() && !failed => ("Reviewer objected, its chat is on it", YOU), P::Fixing => ("Check failed, fix sent to the chat", YOU), P::Retrying => ("Check failed, started again one level up", YOU), P::Waiting => ("Check failed outside this step's files, waiting for other chats", YOU),
                    P::Paused(w) if w.starts_with(crate::gate::REVIEW_SAYS) => ("Needs review", YOU), P::Paused(_) if plain => ("Review needs you", BAD), P::Paused(_) => ("Check needs you", BAD) };
                egui::Frame::new().fill(alpha(col, 0.07)).stroke(Stroke::new(1.0, alpha(col, 0.35))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new(word).font(semibold(12.5)).color(col));
                        let att = format!("effort {} · fix {}/{}{}", g.attempt.effort.as_deref().unwrap_or("default"), g.attempt.fixes.min(crate::gate::MAX_FIX_ROUNDS), crate::gate::MAX_FIX_ROUNDS, if g.retries > 0 { format!(" · retried {}×", g.retries) } else { String::new() });
                        ui.label(RichText::new(att).size(12.0).color(DIM));
                        if !g.command.is_empty() { ui.label(RichText::new(format!("`{}`", g.command)).size(12.0).color(DIM2).monospace()); }
                    });
                    if let P::Paused(why) = &g.phase { ui.label(RichText::new(why).size(12.0).color(col)); }
                    if let Some(r) = mine { ui.label(RichText::new(run_line(r, st.id, now_ms(), &sref)).size(12.0).color(if r.overdue { YOU } else { *DIM })); }
                    else if let (P::Queued, Some(r)) = (&g.phase, run) { ui.label(RichText::new(wait_line(r, &sref)).size(12.0).color(DIM)); }
                    // No run under way and it still waits: a step is fixing a failed check, and the next run starts when that fix is in.
                    else if let (P::Queued, false, Some(fixing)) = (&g.phase, st.worktree, snap.board_auto.fix_holds.get(&p.path)) { ui.label(RichText::new(format!("Waits until the fix in {} is in", step_list(fixing, &sref))).size(12.0).color(DIM)); }
                    if let Some(r) = g.result.as_ref().filter(|_| !g.command.is_empty()) {
                        let what = match &r.outcome { crate::gate::Outcome::Exited(0) => "exit 0".to_string(), crate::gate::Outcome::Exited(c) => format!("exit {c}"), crate::gate::Outcome::TimedOut => "timed out".to_string(), crate::gate::Outcome::NotStarted(e) => format!("could not start: {e}") };
                        ui.label(RichText::new(format!("Last run: {what}")).size(12.0).color(DIM));
                        if !r.tail.trim().is_empty() {
                            let last = r.tail.trim_end().lines().last().unwrap_or("");
                            crate::look::fold(ui, ui.scope_id().with("fold_chk"), "Check output", last, failed, |ui| {
                                egui::ScrollArea::vertical().id_salt(("board_chk", &p.path, st.id)).max_height(130.0).show(ui, |ui| { ui.add(egui::Label::new(RichText::new(r.tail.trim_end()).size(11.5).monospace().color(DIM)).wrap()); });
                            });
                        }
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(writable && failed && !matches!(g.phase, P::Running | P::Queued | P::Reviewing), |ui| { if button(ui, "Fix it", Btn::Primary, true).on_hover_text("Send this check's output to the step's chat and ask it to fix it").clicked() { *hit = Some((st.id, Act::Fix)); } });
                        ui.add_enabled_ui(writable && !matches!(g.phase, P::Running | P::Queued | P::Reviewing), |ui| { if button(ui, if plain { "Review again" } else { "Re-run check" }, Btn::Normal, true).on_hover_text("Run the check again now, with the fix rounds back. With an API key, the reviewer then reads the chat's last message again").clicked() { *hit = Some((st.id, Act::Rerun)); } });
                        // Only a shared run can be stopped; a step waiting behind it sees the button greyed.
                        if run.is_some() && matches!(g.phase, P::Running | P::Queued) { ui.add_enabled_ui(mine.is_some(), |ui| { if button(ui, "Stop check", Btn::Normal, true).on_hover_text("Stop this check run now. Its steps then wait for \"Re-run check\"").clicked() { *hit = Some((st.id, Act::Stop)); } }); }
                    });
                });
            }
            if self.board_del.as_ref().is_some_and(|d| d.0 == p.path && d.1 == st.id) {
                ui.add_space(8.0);
                egui::Frame::new().fill(alpha(BAD, 0.08)).stroke(Stroke::new(1.0, alpha(BAD, 0.35))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(match bd.and_then(|b| feature_line(b, st.id)) { Some(f) => format!("Delete step {} ({f})? It's removed from BOARD.md.", sref(st.id)), None => format!("Delete step {}? It's removed from BOARD.md.", sref(st.id)) }).font(semibold(12.5)).color(BAD));
                        if button(ui, "Delete", Btn::Normal, true).clicked() { self.b.board_delete(&p.path, st.id); self.board_pick.remove(&p.path); self.board_del = None; }
                        if button(ui, "Cancel", Btn::Ghost, true).clicked() { self.board_del = None; }
                    });
                });
            }
            ui.add_space(4.0);
            if st.body.is_empty() { ui.label(RichText::new("No prompt written for this step.").size(12.5).color(DIM2)); }
            else {
                // Open while the step hasn't started (it's what will be sent); folded once a chat is on it or it's done.
                let md = &mut self.md;
                crate::look::fold(ui, ui.scope_id().with("fold_prompt"), "Step prompt", &st.body, matches!(ts, T::Ready | T::Waiting), |ui| { CommonMarkViewer::new().show(ui, md, &st.body); });
            }
        });
        });
    }
}

/// A worktree step's merge state for the board: ("not merged yet" | "merging" | "merged" | "merge conflict" | "merge failed", conflicting files).
pub fn worktree_merge(st: &crate::board::Step, g: Option<&crate::board::StepCheck>) -> (&'static str, Vec<String>) {
    use crate::board::CheckPhase as P;
    match g.map(|g| &g.phase) {
        Some(P::Paused(w)) if w.contains("merging") => match w.split_once("conflicts in ") {
            Some((_, r)) => ("merge conflict", r.split(';').next().unwrap_or("").split(", ").map(str::to_string).filter(|f| !f.is_empty()).collect()),
            None => ("merge failed", vec![]) },
        // Only the board's own merge counts: a step ticked off by hand (or by its chat while the check still runs) may have its work on the branch only.
        Some(P::Passed) if st.status == crate::board::Status::Done => ("merged", vec![]),
        Some(P::Passed) => ("merging", vec![]),
        _ => ("not merged yet", vec![]),
    }
}

/// Seconds as whole minutes for the check lines ("6 min"); under a minute says so.
fn mins(secs: f64) -> String { if secs < 60.0 { "under a minute".into() } else { format!("{} min", (secs / 60.0) as u64) } }

/// "step 4" / "steps 4, 7.2": each id as written in BOARD.md (`r` = `Board::step_ref`).
fn step_list(ids: &[u32], r: &dyn Fn(u32) -> String) -> String { format!("step{} {}", if ids.len() == 1 { "" } else { "s" }, ids.iter().map(|i| r(*i)).collect::<Vec<_>>().join(", ")) }

/// "Quick replies 2/5" for a step under a `# Feature` heading; None for a step above every feature heading (its number says it all).
fn feature_line(b: &crate::board::Board, id: u32) -> Option<String> { b.feature_of(id).map(|_| b.step_label(id)) }

/// `Board::waits_on` with the steps as written in BOARD.md ("7.1, 0.124: src/a.rs" reads "7.1, 124: src/a.rs"); the internal id never shows.
fn waits_on(b: &crate::board::Board, id: u32) -> String {
    b.waits_list(id, |y| b.is_working(y)).iter().map(|(y, f)| match f { Some(f) => format!("{}: {f}", b.step_ref(*y)), None => b.step_ref(*y) }).collect::<Vec<_>>().join(", ")
}

/// The line under "Check running" on a `Checks: shared` board, for step `id` that the run stands for: which steps share the run
/// (left out when it is this step alone), how long it has run, how long it usually takes (once a run has passed) and when it is stopped.
fn run_line(run: &CheckRun, id: u32, now: f64, r: &dyn Fn(u32) -> String) -> String {
    let mut parts: Vec<String> = Vec::new();
    // "about under a minute" reads wrong: a short check is just "under a minute".
    let about = |u: u32| if u < 60 { "" } else { "about " };
    if run.steps.iter().any(|s| *s != id) { parts.push(format!("One run for {}", step_list(&run.steps, r))); }
    parts.push(format!("{} so far", mins((now - run.started).max(0.0) / 1000.0)));
    match run.usual { Some(u) if run.overdue => parts.push(format!("longer than usual ({}{})", about(u), mins(u as f64))), Some(u) => parts.push(format!("usually {}{}", about(u), mins(u as f64))), None if run.overdue => parts.push("longer than usual".into()), None => {} }
    parts.push(format!("stopped at {}", mins(run.limit as f64)));
    parts.join(" · ")
}

/// What a step whose check waits its turn waits on, while another run is under way.
fn wait_line(run: &CheckRun, r: &dyn Fn(u32) -> String) -> String { format!("Waits for the check of {} to finish", step_list(&run.steps, r)) }

/// What a button on a board step does.
#[derive(Clone, Copy)]
pub(super) enum BoardAct { Open, Start, Retry, Resolve, Delete, Fix, Rerun, Stop, Anyway, Set(crate::board::Status) }

#[cfg(test)]
mod tests {
    #[test]
    fn run_line_texts() {
        use super::run_line;
        let now = 1_000_000_000.0;
        let run = |steps: &[u32], ago_s: f64, usual, overdue| crate::backend::CheckRun { steps: steps.to_vec(), started: now - ago_s * 1000.0, usual, limit: 25 * 60, overdue };
        let n = |i: u32| i.to_string();
        // Several steps share the run.
        assert_eq!(run_line(&run(&[4, 7], 6.0 * 60.0 + 20.0, Some(8 * 60), false), 4, now, &n), "One run for steps 4, 7 · 6 min so far · usually about 8 min · stopped at 25 min");
        // This step alone: just the times.
        assert_eq!(run_line(&run(&[4], 6.0 * 60.0, Some(8 * 60), false), 4, now, &n), "6 min so far · usually about 8 min · stopped at 25 min");
        // No passing run yet: nothing to compare with.
        assert_eq!(run_line(&run(&[4], 30.0, None, false), 4, now, &n), "under a minute so far · stopped at 25 min");
        // Well past the usual time.
        assert_eq!(run_line(&run(&[4, 7], 19.0 * 60.0, Some(8 * 60), true), 7, now, &n), "One run for steps 4, 7 · 19 min so far · longer than usual (about 8 min) · stopped at 25 min");
        // A check that takes seconds, and one past its time with nothing to compare with.
        assert_eq!(run_line(&run(&[4], 30.0, Some(40), false), 4, now, &n), "under a minute so far · usually under a minute · stopped at 25 min");
        assert_eq!(run_line(&run(&[4], 3.0 * 60.0, Some(40), true), 4, now, &n), "3 min so far · longer than usual (under a minute) · stopped at 25 min");
        assert_eq!(run_line(&run(&[4], 3.0 * 60.0, None, true), 4, now, &n), "3 min so far · longer than usual · stopped at 25 min");
        // A clock that went back never shows a negative time.
        assert_eq!(run_line(&run(&[4], -90.0, None, false), 4, now, &n), "under a minute so far · stopped at 25 min");
    }

    #[test]
    fn wait_line_texts() {
        let run = |steps: &[u32]| crate::backend::CheckRun { steps: steps.to_vec(), started: 0.0, usual: None, limit: 600, overdue: false };
        let n = |i: u32| i.to_string();
        assert_eq!(super::wait_line(&run(&[4, 7]), &n), "Waits for the check of steps 4, 7 to finish");
        assert_eq!(super::wait_line(&run(&[4]), &n), "Waits for the check of step 4 to finish");
    }

    #[test]
    fn feature_steps_show_their_written_ref() {
        let b = crate::board::parse("# Board: t\n\n## [x] 124. Old\nArea: X\n\n# Feature 7: Quick replies\n# Stage 1: A\n## [x] 1. Store\nArea: X\n## [ ] 2. Buttons\nNeeds: 1\nArea: X\n## [ ] 3. Phone\nFiles: src/a.rs\nArea: X\n\n# Stage 2: B\n## [ ] 4. Docs\nNeeds: 2, 0.124\nFiles: src/a.rs\nArea: X\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        let r = |i: u32| b.step_ref(i);
        assert_eq!((super::feature_line(&b, 7002), super::feature_line(&b, 124)), (Some("Quick replies 2/4".to_string()), None));
        assert_eq!(super::step_list(&[7002, 124], &r), "steps 7.2, 124");
        let run = crate::backend::CheckRun { steps: vec![7002, 7003], started: 0.0, usual: None, limit: 600, overdue: false };
        assert_eq!(super::wait_line(&run, &r), "Waits for the check of steps 7.2, 7.3 to finish");
        // Step 7.4 waits on 7.2 (a need) and 7.3 (holds its file); the internal ids never show.
        assert_eq!(super::waits_on(&b, 7004), "7.2, 7.3: src/a.rs");
    }

    #[test]
    fn worktree_merge_states() {
        use crate::board::{parse, CheckPhase as P, StepCheck};
        let mk = |phase| StepCheck { phase, attempt: crate::gate::Attempt::new(None, None), retries: 0, command: String::new(), result: None, at: 0.0 };
        let b = parse("# Board: t\n\n## [x] 1. a\nWorktree: yes\n\n## [~] 2. b\nWorktree: yes\n");
        let (done, open) = (b.step(1).unwrap(), b.step(2).unwrap());
        assert!(done.worktree && open.worktree);
        // The pause texts are the ones `Backend::board_gate_apply` writes.
        let conflict = mk(P::Paused("merging board/2 into the main tree conflicts in src/a.rs, b.txt; resolve it (in D:/p/.worktrees/board-2 or in the main tree), then use \"Re-run check\"".into()));
        assert_eq!(super::worktree_merge(open, Some(&conflict)), ("merge conflict", vec!["src/a.rs".to_string(), "b.txt".to_string()]));
        let failed = mk(P::Paused("merging board/2 failed: the main tree has uncommitted changes (src/x.rs); commit or stash them first; fix that, then use \"Re-run check\"".into()));
        assert_eq!(super::worktree_merge(open, Some(&failed)), ("merge failed", vec![]));
        assert_eq!(super::worktree_merge(open, Some(&mk(P::Paused("the fix rounds are used up at the highest effort".into())))).0, "not merged yet");
        assert_eq!(super::worktree_merge(open, Some(&mk(P::Passed))).0, "merging");
        assert_eq!(super::worktree_merge(done, Some(&mk(P::Passed))).0, "merged");
        // Ticked off by hand, or by its chat while the check still runs: the board hasn't merged the branch.
        assert_eq!(super::worktree_merge(done, None).0, "not merged yet");
        assert_eq!(super::worktree_merge(done, Some(&mk(P::Running))).0, "not merged yet");
        assert_eq!(super::worktree_merge(open, None).0, "not merged yet");
    }
}

