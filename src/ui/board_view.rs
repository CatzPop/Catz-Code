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
                } else if cur.is_empty() {
                    ui.label(RichText::new("Dev board").font(bold(21.0)).color(TEXT));
                    ui.add_space(6.0);
                    ui.label(RichText::new("No boards yet. For work that takes more than one session (a game, a big feature), have Claude write the plan as numbered steps instead of prompts to paste. Each project gets a board here: start a step in a new chat with one click, or tell a chat \"do step 2\", and Claude ticks it off when it's done.").size(13.0).color(DIM));
                } else {
                    ui.label(RichText::new(format!("New board for {pname}")).font(bold(21.0)).color(TEXT));
                    ui.add_space(6.0);
                    ui.label(RichText::new(format!("No board in {pname} yet. Describe what you want to build below and Claude writes the steps into {pname}\\BOARD.md.")).size(13.0).color(DIM));
                }
                // No board yet: the plan box is the screen. A board has it behind "+ Plan steps".
                if !with.iter().any(|x| x.1.path == cur) {
                    ui.add_space(18.0);
                    self.plan_box(ui, snap, &cur, &mode, &model);
                }
            });
        });
        if let Some(p) = go { self.select(Sel::Board(p)); }
    }

    /// "Plan more steps" / "Plan with Claude": the goal box and "Plan it". `cur` "" = no board picked (a project picker shows).
    /// Returns true when a plan was sent.
    fn plan_box(&mut self, ui: &mut egui::Ui, snap: &Snapshot, cur: &str, mode: &Option<String>, model: &Option<String>) -> bool {
        let mut sent = false;
        if self.board_plan_proj.is_empty() || !snap.projects.iter().any(|p| p.path == self.board_plan_proj) { self.board_plan_proj = self.default_project(snap); }
        let target = if cur.is_empty() { self.board_plan_proj.clone() } else { cur.to_string() };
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
        let te_id = egui::Id::unique(("board_goal", cur));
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
                sent = true;
            }
            ui.label(RichText::new("Uses the model and permission mode picked on the new-chat screen.").size(11.5).color(DIM2));
        });
        sent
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
                T::Waiting => (wait_note(b, id), *DIM2),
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

        // One row: plan name, progress (a segment per step in its state colour) and the controls: "+ Plan steps", the run switch, "?"
        // and "•••" (Clear done, Clear all, Open file, Close board). Narrow: "+ Plan steps" and the help go into "•••" too.
        let mut intro = b.intro.lines();
        let plan = intro.next().unwrap_or("").trim_start_matches("Board:").trim();
        let notes = intro.collect::<Vec<_>>().join("\n");
        let pcol = PROJECT_COLORS[snap.projects.iter().position(|x| x.path == p.path).unwrap_or(0) % PROJECT_COLORS.len()];
        let (done, total) = (b.done(), b.steps.len());
        let count = |f: &dyn Fn(T) -> bool| b.steps.iter().filter(|s| f(state(s.id))).count();
        let run_n = count(&|t| t == T::Running);
        let you_n = b.steps.iter().filter(|s| matches!(state(s.id), T::NeedsYou | T::Failed | T::Check) && !pending(s.id)).count();
        let wide = ui.available_width() >= 760.0;
        let file = crate::board::path_for(&p.path).to_string_lossy().to_string();
        let plan_id = egui::Id::unique(("board_plan_open", &p.path));
        let mut plan_open = ui.data(|d| d.get_temp::<bool>(plan_id).unwrap_or(false));
        const HELP: &str = "Click a station to see its prompt, what it needs and what it unlocks. Steps on different lines run at the same time.\nSteps that need a click wait in the \"Your turn\" row.\nTip: in any dashboard chat in a project you can also just say \"do step 3\".";
        let mut tool: Option<&str> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = button(ui, "•••", Btn::Ghost, true).on_hover_text("More: clear steps, open BOARD.md, close the board");
                egui::Popup::menu(&r).show(|ui| {
                    ui.set_min_width(170.0);
                    if !wide && ui.button("+ Plan steps").on_hover_text("Describe more work; Claude adds the steps to this board").clicked() { plan_open = !plan_open; ui.close(); }
                    if !wide { ui.button("Help").on_hover_text(HELP); ui.separator(); }
                    if writable && done > 0 && ui.button("Clear done").on_hover_text("Remove the finished steps from BOARD.md, and stages left with no step; the rest stay").clicked() { tool = Some("done"); ui.close(); }
                    if writable && (total > 0 || b.staged) && ui.button("Clear all").on_hover_text("Remove every step and stage from BOARD.md; the title and notes at the top stay").clicked() { tool = Some("all"); ui.close(); }
                    if writable && (done > 0 || total > 0 || b.staged) { ui.separator(); }
                    if ui.button("Open BOARD.md").on_hover_text(&file).clicked() { tool = Some("open"); ui.close(); }
                    if ui.button("Close board").on_hover_text("Take this board off the Dev board. BOARD.md stays in the project; reopen it from \"+ New board\".").clicked() { tool = Some("close"); ui.close(); }
                });
                if wide {
                    let (qr, qresp) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::hover());
                    let hov = qresp.hovered();
                    ui.painter().circle_stroke(qr.center(), 9.5, Stroke::new(1.0, if hov { LINE2 } else { LINE }));
                    ui.painter().text(qr.center(), egui::Align2::CENTER_CENTER, "?", semibold(12.0), if hov { *TEXT } else { *DIM });
                    qresp.on_hover_text(HELP);
                }
                if writable && auto_on {
                    // Stuck while running by itself (a restart, a check paused): ready steps nobody started, checks that wait for you.
                    let stuck: Vec<u32> = b.steps.iter().map(|s| s.id).filter(|id| state(*id) == T::Ready && !held.contains(id)).collect();
                    let mut paused: Vec<u32> = auto.checks.get(&p.path).map(|m| m.iter().filter(|(_, c)| matches!(c.phase, crate::board::CheckPhase::Paused(_))).map(|(id, _)| *id).collect()).unwrap_or_default();
                    paused.sort();
                    if crate::look::switch(ui, true, "Runs by itself").on_hover_text("On: a step starts by itself as soon as everything it needs is done.\nIt never goes past a failed or to-check step, and waits while a usage limit is nearly full.\nClick to stop after the steps that are running now.").clicked() { self.b.board_auto_set(&p.path, false, mode.clone(), model.clone()); }
                    if auto.pause.is_none() && (!stuck.is_empty() || !paused.is_empty()) && button(ui, "Resume", Btn::Primary, true).on_hover_text("Starts every ready step that hasn't started now (the board starts them by itself within a minute, but not one whose start didn't take, whose old chat stopped, or that sits in a stage with a failed or to-check step) and runs paused checks again.").clicked() {
                        if !stuck.is_empty() { self.b.board_start_many(&p.path, stuck, mode.clone(), model.clone()); }
                        for id in paused { self.b.board_check_rerun(&p.path, id); }
                    }
                } else if writable && lead < n {
                    if button(ui, "Run board", Btn::Primary, true).on_hover_text("Starts every ready step now, each in its own chat, then each next step by itself as soon as everything it needs is done.\nIt never goes past a failed or to-check step, and waits while a usage limit is nearly full.\nIts chats use the model and permission mode picked on the new-chat screen.").clicked() {
                        self.b.board_auto_set(&p.path, true, mode.clone(), model.clone());
                        let ids: Vec<u32> = b.steps.iter().map(|s| s.id).filter(|id| state(*id) == T::Ready && !held.contains(id)).collect();
                        if !ids.is_empty() { self.b.board_start_many(&p.path, ids, mode.clone(), model.clone()); }
                    }
                }
                if wide && button(ui, "+ Plan steps", if plan_open { Btn::Normal } else { Btn::Ghost }, true).on_hover_text("Describe more work; Claude adds the steps to this board (it won't start them)").clicked() { plan_open = !plan_open; }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 9.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 5.0, pcol);
                    let w = ui.available_width();
                    ui.scope(|ui| {
                        ui.set_max_width((w * 0.4).max(90.0));
                        let t = ui.add(egui::Label::new(RichText::new(if plan.is_empty() { p.name.as_str() } else { plan }).font(bold(15.0)).color(TEXT)).truncate());
                        t.on_hover_text(if notes.trim().is_empty() { p.path.clone() } else { format!("{}\n\n{}", p.path, notes.trim()) });
                    });
                    ui.label(RichText::new(format!("{done}/{total}")).font(semibold(12.5)).color(if total > 0 && done == total { OK } else { *DIM })).on_hover_text(format!("{done} of {total} steps done"));
                    // One segment per step, in board order, in its state colour.
                    if total > 0 && ui.available_width() > 120.0 {
                        let bw = (ui.available_width() * 0.35).min(total as f32 * 16.0).max(40.0);
                        let (br, _) = ui.allocate_exact_size(Vec2::new(bw, 6.0), Sense::hover());
                        let seg = bw / total as f32;
                        let gap = if seg > 6.0 { 2.0 } else { 0.0 };
                        for (i, s) in b.steps.iter().enumerate() {
                            let ts = state(s.id);
                            let c = if pending(s.id) { BUSY } else if matches!(ts, T::Ready | T::Waiting) { white(0.12) } else { task_color(ts) };
                            let x = br.left() + i as f32 * seg;
                            ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(x, br.top()), egui::pos2(x + seg - gap, br.bottom())), 1.5, c);
                        }
                    }
                    let mut job = egui::text::LayoutJob::default();
                    let mut part = |t: String, c: Color32| job.append(&t, 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.5), color: c, ..Default::default() });
                    if run_n > 0 { part(format!("{run_n} running"), BUSY); }
                    if you_n > 0 { if run_n > 0 { part("  ·  ".into(), *DIM2); } part(format!("{you_n} need{} you", if you_n == 1 { "s" } else { "" }), YOU); }
                    if run_n + you_n > 0 { ui.add(egui::Label::new(job).truncate()); }
                });
            });
        });
        if plan_open != ui.data(|d| d.get_temp::<bool>(plan_id).unwrap_or(false)) { ui.data_mut(|d| d.insert_temp(plan_id, plan_open)); }
        if plan_open {
            ui.add_space(6.0);
            egui::Frame::new().fill(*PANEL2).stroke(Stroke::new(1.0, LINE2)).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.plan_box(ui, snap, &p.path, mode, model) { ui.data_mut(|d| d.insert_temp(plan_id, false)); }
            });
        }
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
            notice(ui, BAD, |ui| {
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
            notice(ui, BAD, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("BOARD.md has a problem. It's shown as it is: nothing here changes it or starts chats until the file is fixed.").font(semibold(12.5)).color(BAD));
                for e in &b.errors { ui.label(RichText::new(e).size(12.5).color(TEXT)); }
            });
        }
        if let Some(pz) = auto.pause {
            ui.add_space(6.0);
            notice(ui, YOU, |ui| {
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
            notice(ui, BUSY, |ui| {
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
        // "Your turn": every step that waits for a click, with that click (the map itself has no buttons). Ready steps show here
        // while nothing starts them by itself. A click on the name picks the step.
        let turn: Vec<(u32, T)> = b.steps.iter().map(|s| (s.id, state(s.id))).filter(|(id, ts)| !pending(*id) && match ts {
            T::NeedsYou | T::Failed | T::Check | T::Paused => true,
            T::Ready => writable && (!auto_on || held.contains(id)),
            _ => false,
        }).collect();
        if !turn.is_empty() {
            let names = ui.available_width() >= 700.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                caps(ui, "Your turn", *DIM2);
                ui.add_space(4.0);
                for (id, ts) in &turn {
                    let (_, _, acts) = info(*id, *ts);
                    let Some(&(label, look, act, tip)) = acts.first().filter(|a| !matches!(a.1, Btn::Ghost)) else { continue };
                    let col = task_color(*ts);
                    egui::Frame::new().fill(white(0.035)).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(8)).inner_margin(Margin { left: 9, right: 3, top: 2, bottom: 2 }).show(ui, |ui| {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.0, col);
                            let title = b.step(*id).map(|s| s.title.as_str()).unwrap_or("");
                            let mut job = egui::text::LayoutJob::default();
                            job.append(&b.step_ref(*id), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: *DIM2, ..Default::default() });
                            if names { job.append(&format!("  {}", cut(title, 26)), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.5), color: *TEXT, ..Default::default() }); }
                            let r = ui.add(egui::Label::new(job).sense(Sense::click())).on_hover_text(format!("{}. {}\n{}", b.step_ref(*id), title, task_word(*ts)));
                            if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                            if r.clicked() { self.board_pick.insert(p.path.clone(), *id); }
                            let en = writable || matches!(act, Act::Open);
                            if ui.add_enabled_ui(en, |ui| button(ui, label, look, true)).inner.on_hover_text(if en { tip } else { "Fix the board file first" }).clicked() { hit = Some((*id, act)); }
                        });
                    });
                }
            });
            ui.add_space(6.0);
        }
        self.metro_view(ui, p, b, &state, pick, lit_pick, snap);
        if let Some(st) = pick.and_then(|id| b.step(id)) {
            let ts = state(st.id);
            let (note, note_col, acts) = info(st.id, ts);
            self.board_detail(ui, snap, p, st, ts, &note, note_col, &acts, writable, &mut hit);
        }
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
    /// running or waiting for you, next = ready, later = waiting on other steps), each under a caption with its count; inside a part a
    /// step sits right of what it needs and a chain stays on one row. Every line ends in an arrow at the step it unlocks.
    /// A station is a pill: state ring, number, name and a quiet state word (or the "waits on" chips); no buttons on the map, the
    /// ones that need a click are in the "Your turn" row above it. A line takes the state of the step it comes from (green solid =
    /// done, blue moving dashes = running, dotted = not finished); one step's lines share one rail. A clicked station lights up what
    /// it needs and what it unlocks and dims the rest; its card opens below the map. A board with many finished steps folds them away.
    pub(super) fn metro_view(&mut self, ui: &mut egui::Ui, p: &Project, b: &crate::board::Board, state: &dyn Fn(u32) -> crate::board::TaskState, pick: Option<u32>, lit_pick: Option<u32>, snap: &Snapshot) {
        use crate::board::TaskState as T;
        use egui::{pos2, vec2, Pos2, Shape};
        let held: &[u32] = snap.board_auto.held.get(&p.path).map_or(&[], |v| v.as_slice());
        // A finished chat whose check or review is under way draws as running: it waits on the dashboard, not the user.
        let pending = |id: u32| crate::board::check_pending(state(id), snap.board_auto.checks.get(&p.path).and_then(|c| c.get(&id)));
        let g = crate::board_metro::Geom::default();
        // More than FOLD finished steps fold into one line above the map (the picked step stays on it); a click shows them again.
        const FOLD: usize = 6;
        let done_ids: HashSet<u32> = b.steps.iter().map(|s| s.id).filter(|id| state(*id) == T::Done).collect();
        let fold_id = egui::Id::unique(("metro-done-shown", &p.path));
        let shown = ui.data(|d| d.get_temp::<bool>(fold_id).unwrap_or(false));
        let folded = done_ids.len() > FOLD && !shown;
        let hide = |id: u32| folded && done_ids.contains(&id) && pick != Some(id);
        if done_ids.len() > FOLD {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 5.0, OK);
                ui.label(RichText::new(format!("{} done", done_ids.len())).font(semibold(12.5)).color(OK));
                if button(ui, if folded { "Show them" } else { "Fold them away" }, Btn::Ghost, true).on_hover_text(if folded { "Draw the finished steps on the map again" } else { "Keep the map to the steps still to do" }).clicked() { ui.data_mut(|d| d.insert_temp(fold_id, folded)); }
            });
        }
        let raw: Vec<(u32, Vec<u32>)> = b.steps.iter().filter(|s| !hide(s.id)).map(|s| (s.id, b.needs(s.id).into_iter().filter(|x| !hide(*x)).collect())).collect();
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
            // A caption strip over the map: DONE / NOW / NEXT / LATER and how many, over their columns; a faint divider between two parts.
            const CAP: f32 = 20.0;
            let (rect, bg) = ui.allocate_exact_size(vec2(m.size.x.max(ui.available_width()), m.size.y.max(40.0) + CAP), Sense::click());
            bg_clicked = bg.clicked();
            let o = rect.min.to_vec2() + vec2(0.0, CAP);
            let painter = ui.painter_at(rect);
            let colx = |c: usize| o.x + g.x0 + c as f32 * g.col_w;
            for (k, &(part, c0, c1)) in m.parts.iter().enumerate() {
                let (word, col) = match part { 0 => ("DONE", OK), 1 => ("NOW", BUSY), 2 => ("NEXT", *TEXT), _ => ("LATER", *DIM) };
                let count = m.nodes.iter().filter(|n| n.col >= c0 && n.col <= c1).count();
                let left = colx(c0) - g.pill_w / 2.0;
                let mut job = egui::text::LayoutJob::default();
                job.append(word, 0.0, egui::TextFormat { font_id: semibold(11.0), color: alpha(col, 0.85), extra_letter_spacing: 0.8, ..Default::default() });
                job.append(&format!("  {count}"), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(11.0), color: *DIM2, ..Default::default() });
                painter.galley(pos2(left + 4.0, rect.min.y + 2.0), painter.layout_job(job), *TEXT);
                if k > 0 { let x = colx(c0) - g.col_w / 2.0; painter.line_segment([pos2(x, rect.min.y + 2.0), pos2(x, rect.max.y - 2.0)], Stroke::new(1.0, alpha(*TEXT, 0.06))); }
            }
            let mut moving = false;
            // Lines first, stations over them.
            for e in &m.edges {
                let fs = state(e.from);
                let lit_line = on(e.from) && on(e.to);
                let strong = lit_pick.is_some() && lit_line;
                let base = match fs { T::Done => OK, T::Running => BUSY, T::Check if pending(e.from) => BUSY, T::Ready => alpha(*TEXT, 0.7), s => task_color(s) };
                let stroke = Stroke::new(if strong { 3.5 } else { 2.5 }, if lit_line { alpha(base, 0.85) } else { alpha(base, 0.12) });
                let pts: Vec<Pos2> = e.path.iter().map(|q| *q + o).collect();
                match fs {
                    T::Done => { painter.add(Shape::line(pts.clone(), stroke)); }
                    T::Running => { moving = true; painter.extend(Shape::dashed_line_with_offset(&pts, stroke, &[9.0], &[6.0], (t * 22.0).rem_euclid(15.0))); }
                    _ => { painter.extend(Shape::dashed_line(&pts, stroke, 2.0, 6.0)); }
                }
                // Arrow head touching the pill of the step this line unlocks.
                if let [.., a, z] = pts[..] {
                    let d = (z - a).normalized();
                    let tip = z - d * 1.0;
                    let (back, side) = (tip - d * 8.0, vec2(-d.y, d.x) * 4.5);
                    painter.add(Shape::convex_polygon(vec![tip, back + side, back - side], stroke.color, Stroke::NONE));
                }
            }
            if moving { ui.ctx().request_repaint_after(Duration::from_millis(50)); }
            // A long board opens on the step you are at, not at step 1 (once per board while this window lives).
            let seen = egui::Id::new(("metro-seen", &p.path));
            if !ui.data(|d| d.get_temp::<bool>(seen).unwrap_or(false)) {
                ui.data_mut(|d| d.insert_temp(seen, true));
                if let Some(n) = pick.and_then(|id| m.node(id)) { ui.scroll_to_rect(n.hit.translate(o).expand2(vec2(60.0, 0.0)), None); }
            }
            for n in &m.nodes {
                let Some(st) = b.step(n.id) else { continue };
                let ts = state(n.id);
                let col = if pending(n.id) { BUSY } else { task_color(ts) };
                let d = |c: Color32| if on(n.id) { c } else { alpha(c, 0.22) };
                let pr = n.hit.translate(o);
                let r = ui.interact(pr, ui.id().with(("metro", n.id)), Sense::click());
                if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                let spent = snap.tokens.step_total(&p.path, n.id);
                let mut tip = format!("{}. {}", b.step_ref(st.id), st.title);
                if let Some(f) = feature_line(b, st.id) { tip += &format!("\n{f}"); }
                if spent > 0 { tip += &format!("\n{} tokens", crate::util::fmt_tokens(spent)); }
                if r.clone().on_hover_text(tip).clicked() { clicked = Some(n.id); }
                // The pill: quiet for done, outlined in the state colour when picked.
                let quiet = matches!(ts, T::Done | T::Waiting);
                let rad = g.pill_h / 2.0;
                if pick == Some(n.id) { painter.rect_stroke(pr.expand(3.0), rad + 3.0, Stroke::new(3.0, alpha(col, 0.18)), egui::StrokeKind::Inside); }
                let fill = if ts == T::Done { white(0.02) } else if r.hovered() { white(0.07) } else { white(0.04) };
                let edge = if pick == Some(n.id) { Stroke::new(1.5, d(col)) } else { Stroke::new(1.0, d(if quiet { LINE } else { LINE2 })) };
                painter.rect(pr, rad, BG, Stroke::NONE, egui::StrokeKind::Inside);
                painter.rect(pr, rad, fill, edge, egui::StrokeKind::Inside);
                // Ring
                let c = pos2(pr.left() + 15.0, pr.center().y);
                match ts {
                    T::Done => { painter.circle_filled(c, 6.0, d(col)); }
                    T::Waiting => {
                        let ring: Vec<Pos2> = (0..=20).map(|k| { let a = k as f32 / 20.0 * std::f32::consts::TAU; c + vec2(a.cos(), a.sin()) * 5.5 }).collect();
                        painter.extend(Shape::dashed_line(&ring, Stroke::new(1.8, d(col)), 2.5, 2.5));
                    }
                    _ => { painter.circle_stroke(c, 5.2, Stroke::new(2.6, d(col))); }
                }
                // Right end: what it waits on, or a quiet state word (done: its tokens).
                let small = egui::FontId::proportional(11.5);
                let mut right_w = 0.0;
                let rx = pr.right() - 10.0;
                if ts == T::Waiting {
                    let open = b.waits_list(n.id, |y| b.is_working(y));
                    // A `Not-before:` date still to come is the first chip ("Dec 28"), then the steps it waits on.
                    let today = crate::board::local_today();
                    let date = b.held_until(n.id, today).map(|d| (crate::board::date_text(d, today), task_color(T::Waiting)));
                    let room = if date.is_some() { 1 } else { 2 };
                    let mut chips: Vec<(String, Color32)> = date.into_iter().chain(open.iter().take(room).map(|(x, _)| (b.step_ref(*x), task_color(state(*x))))).collect();
                    if open.len() > room { chips.push((format!("+{}", open.len() - room), *DIM2)); }
                    let mut x = rx;
                    for (s, cc) in chips.iter().rev() {
                        let gl = painter.layout_no_wrap(s.clone(), semibold(11.0), d(*cc));
                        let cr = egui::Rect::from_min_max(pos2(x - gl.size().x - 10.0, pr.center().y - 8.0), pos2(x, pr.center().y + 8.0));
                        if !s.starts_with('+') { painter.rect_filled(cr, 8.0, d(alpha(*cc, 0.18))); }
                        painter.galley(cr.center() - gl.size() / 2.0, gl, *cc);
                        x = cr.left() - 3.0;
                    }
                    right_w = rx - x;
                } else {
                    let (word, wc) = match ts {
                        T::Done if spent > 0 => (crate::util::fmt_tokens(spent), *DIM2),
                        T::Done => (String::new(), *DIM2),
                        T::Ready if held.contains(&n.id) => ("held up".into(), YOU),
                        T::Check if pending(n.id) => ("checking".into(), BUSY),
                        T::NeedsYou => ("asks you".into(), col),
                        T::Paused => ("hit limit".into(), col),
                        _ => (task_word(ts).into(), if ts == T::Ready { *DIM } else { col }),
                    };
                    if !word.is_empty() {
                        let gl = painter.layout_no_wrap(word, if ts == T::Done { small.clone() } else { semibold(11.5) }, d(wc));
                        right_w = gl.size().x + 6.0;
                        painter.galley(pos2(rx - gl.size().x, pr.center().y - gl.size().y / 2.0), gl, wc);
                    }
                }
                // Number and name, cut to what is left.
                let mut job = egui::text::LayoutJob::default();
                job.append(&format!("{}  ", b.step_ref(st.id)), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: d(*DIM2), ..Default::default() });
                job.append(&st.title, 0.0, egui::TextFormat { font_id: if quiet { egui::FontId::proportional(12.5) } else { semibold(12.5) }, color: d(if quiet { *DIM } else { *TEXT }), ..Default::default() });
                let tx = c.x + 12.0;
                job.wrap = egui::text::TextWrapping { max_width: (rx - right_w - tx).max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let gal = painter.layout_job(job);
                painter.galley(pos2(tx, pr.center().y - gal.size().y / 2.0), gal, *TEXT);
            }
        });
        if let Some(id) = clicked { if lit_pick == Some(id) { self.board_pick.remove(&p.path); } else { self.board_pick.insert(p.path.clone(), id); } }
        else if bg_clicked { self.board_pick.remove(&p.path); }
    }

    /// The picked step's card under the map: one header (state glyph, number and name, its main buttons, "•••" for Mark done /
    /// Delete), a line with its state, note, tokens and agent, then tabs: Prompt, Last turn, Check, Stage wrap-up (the ones it has).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn board_detail(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, st: &crate::board::Step, ts: crate::board::TaskState, note: &str, note_col: Color32, acts: &[(&'static str, Btn, BoardAct, &'static str)], writable: bool, hit: &mut Option<(u32, BoardAct)>) {
        use {crate::board::TaskState as T, BoardAct as Act};
        let pending = |id: u32| crate::board::check_pending(ts, snap.board_auto.checks.get(&p.path).and_then(|c| c.get(&id)));
        let bd = snap.boards.get(&p.path).map(|b| b.as_ref());
        let sref = |id: u32| bd.map_or_else(|| id.to_string(), |b| b.step_ref(id));
        let recap = snap.board_tasks.get(&p.path).and_then(|t| t.get(&st.id)).and_then(|t| t.session.as_ref()).and_then(|sid| snap.sessions.iter().find(|s| s.session_id == *sid)).and_then(|s| s.recap.clone());
        // The wrap-up of the step's stage, once the whole stage is finished (a note for the user; it isn't in BOARD.md).
        let wrap = snap.boards.get(&p.path).and_then(|b| b.stage_of(st.id).map(|i| crate::board::stage_key(b, i))).and_then(|k| snap.board_auto.wraps.get(&p.path).and_then(|m| m.get(&k))).cloned();
        let check = snap.board_auto.checks.get(&p.path).and_then(|m| m.get(&st.id));
        ui.add_space(8.0);
        egui::Frame::new().fill(*PANEL2).stroke(Stroke::new(1.0, LINE2)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.push_id(("board_det", &p.path, st.id), |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let rare: Vec<_> = acts.iter().filter(|a| a.1 == Btn::Ghost).collect();
                    if !rare.is_empty() {
                        let r = button(ui, "•••", Btn::Ghost, true).on_hover_text(rare.iter().map(|a| a.0).collect::<Vec<_>>().join(", "));
                        egui::Popup::menu(&r).show(|ui| {
                            ui.set_min_width(140.0);
                            for (label, _, act, tip) in &rare {
                                if ui.add_enabled(writable, egui::Button::new(*label)).on_hover_text(if writable { *tip } else { "Fix the board file first" }).clicked() { *hit = Some((st.id, *act)); ui.close(); }
                            }
                        });
                    }
                    for (label, look, act, tip) in acts.iter().filter(|a| a.1 != Btn::Ghost).rev() {
                        let on = writable || matches!(act, Act::Open);
                        if ui.add_enabled_ui(on, |ui| button(ui, label, *look, true)).inner.on_hover_text(if on { *tip } else { "Fix the board file first" }).clicked() { *hit = Some((st.id, *act)); }
                    }
                    ui.add_space(6.0);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 9.0;
                        task_glyph(ui, ts);
                        let num = bd.map_or_else(|| st.id.to_string(), |b| b.step_ref(st.id));
                        let mut job = egui::text::LayoutJob::default();
                        job.append(&format!("{num}. {}", st.title), 0.0, egui::TextFormat { font_id: semibold(14.5), color: *TEXT, ..Default::default() });
                        // "Quick replies 2/5" after the title of a step in a `# Feature`.
                        if let Some(f) = bd.and_then(|b| feature_line(b, st.id)) { job.append(&format!("   {f}"), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: *DIM2, ..Default::default() }); }
                        ui.add(egui::Label::new(job).wrap());
                    });
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.add_space(27.0);
                ui.spacing_mut().item_spacing.x = 10.0;
                if pending(st.id) { pill(ui, "checking", BUSY, true); } else { pill(ui, task_word(ts), task_color(ts), !matches!(ts, T::Ready | T::Waiting)); }
                if !note.is_empty() { ui.label(RichText::new(note).size(12.5).color(note_col)); }
                let spent = snap.tokens.step_total(&p.path, st.id);
                if spent > 0 { ui.label(RichText::new(format!("{} tokens", crate::util::fmt_tokens(spent))).size(12.0).color(DIM2)); }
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
            if self.board_del.as_ref().is_some_and(|d| d.0 == p.path && d.1 == st.id) {
                ui.add_space(6.0);
                notice(ui, BAD, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(match bd.and_then(|b| feature_line(b, st.id)) { Some(f) => format!("Delete step {} ({f})? It's removed from BOARD.md.", sref(st.id)), None => format!("Delete step {}? It's removed from BOARD.md.", sref(st.id)) }).font(semibold(12.5)).color(BAD));
                        if button(ui, "Delete", Btn::Normal, true).clicked() { self.b.board_delete(&p.path, st.id); self.board_pick.remove(&p.path); self.board_del = None; }
                        if button(ui, "Cancel", Btn::Ghost, true).clicked() { self.board_del = None; }
                    });
                });
            }
            // Tabs. Opens on: a check that needs you or runs, else the prompt while the step hasn't started, else its chat's last turn.
            use crate::board::CheckPhase as P;
            #[derive(Clone, Copy, PartialEq)]
            enum Tab { Prompt, Turn, Check, Wrap }
            let mut tabs: Vec<(Tab, &str, Option<Color32>)> = vec![(Tab::Prompt, "Prompt", None)];
            if recap.is_some() { tabs.push((Tab::Turn, "Last turn", None)); }
            let check_col = check.map(|g| match &g.phase { P::Running | P::Queued | P::Reviewing => BUSY, P::Passed => OK, P::Paused(w) if w.starts_with(crate::gate::REVIEW_SAYS) => YOU, P::Paused(_) => BAD, _ => YOU });
            if let Some(c) = check_col { tabs.push((Tab::Check, "Check", Some(c))); }
            if wrap.is_some() { tabs.push((Tab::Wrap, "Stage wrap-up", None)); }
            let tab_id = ui.id().with("tab");
            let first = if check.is_some_and(|g| !matches!(g.phase, P::Passed)) { Tab::Check } else if matches!(ts, T::Ready | T::Waiting) || recap.is_none() { Tab::Prompt } else { Tab::Turn };
            let mut tab = ui.data(|d| d.get_temp::<u8>(tab_id)).and_then(|k| tabs.iter().map(|t| t.0).find(|t| *t as u8 == k)).unwrap_or(first);
            ui.add_space(8.0);
            let (line_y, mut picked) = (ui.cursor().top() + 30.0, None);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (t, label, dot) in &tabs {
                    let on = *t == tab;
                    let g = ui.painter().layout_no_wrap(label.to_string(), if on { semibold(12.5) } else { egui::FontId::proportional(12.5) }, *TEXT);
                    let w = g.size().x + 22.0 + if dot.is_some() { 11.0 } else { 0.0 };
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
                    let col = if on || resp.hovered() { *TEXT } else { *DIM };
                    if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                    ui.painter().galley(egui::pos2(r.left() + 11.0, r.center().y - g.size().y / 2.0), g.clone(), col);
                    if let Some(c) = dot { ui.painter().circle_filled(egui::pos2(r.left() + 11.0 + g.size().x + 7.0, r.center().y + 1.0), 3.5, *c); }
                    if on { ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(r.left() + 6.0, r.bottom() - 2.0), egui::pos2(r.right() - 6.0, r.bottom())), 1.0, *ACCENT); }
                    if resp.clicked() { picked = Some(*t); }
                }
            });
            ui.painter().line_segment([egui::pos2(ui.min_rect().left(), line_y), egui::pos2(ui.max_rect().right(), line_y)], Stroke::new(1.0, LINE));
            if let Some(t) = picked { tab = t; ui.data_mut(|d| d.insert_temp(tab_id, t as u8)); }
            ui.add_space(8.0);
            match tab {
                Tab::Prompt => {
                    if st.body.is_empty() { ui.label(RichText::new("No prompt written for this step.").size(12.5).color(DIM2)); }
                    else { let md = &mut self.md; CommonMarkViewer::new().show(ui, md, &st.body); }
                }
                // What its chat's last turn did (the same note as the chat's Activity tab).
                Tab::Turn => { if let Some(r) = &recap { ui.add(egui::Label::new(RichText::new(r).size(12.5).color(TEXT)).wrap()); } }
                Tab::Wrap => { if let Some(w) = &wrap { ui.add(egui::Label::new(RichText::new(w).size(12.5).color(TEXT)).wrap()); } }
                Tab::Check => if let Some(g) = check {
                    let failed = g.result.as_ref().is_some_and(|r| !r.passed());
                    // A step with no check of its own is here for the reviewer alone (a worktree step: for its merge).
                    let plain = g.command.is_empty() && !st.worktree;
                    // `Checks: shared`: the one run under way in this project, and whether it stands for this step.
                    let run = snap.board_auto.runs.get(&p.path);
                    let mine = run.filter(|r| g.phase == P::Running && r.steps.contains(&st.id));
                    let (word, col) = match &g.phase { P::Running => ("Check running", BUSY), P::Queued => ("Check waiting its turn", BUSY), P::Reviewing => ("Reviewer is reading how its chat ended", BUSY), P::Passed if plain => ("Reviewed: done", OK), P::Passed => ("Check passed", OK), P::Fixing if g.result.is_some() && !failed => ("Reviewer objected, its chat is on it", YOU), P::Fixing => ("Check failed, fix sent to the chat", YOU), P::Retrying => ("Check failed, started again one level up", YOU), P::Waiting => ("Check failed outside this step's files, waiting for other chats", YOU),
                        P::Paused(w) if w.starts_with(crate::gate::REVIEW_SAYS) => ("Needs review", YOU), P::Paused(_) if plain => ("Review needs you", BAD), P::Paused(_) => ("Check needs you", BAD) };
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
                },
            }
        });
        });
    }
}

/// A slim tinted line with a bar on its left edge in `col`: the board's notices (paused, one chat at a time, BOARD.md problem,
/// clear / delete confirms) and the check box in a step's card.
fn notice(ui: &mut egui::Ui, col: Color32, add: impl FnOnce(&mut egui::Ui)) {
    let r = egui::Frame::new().fill(alpha(col, 0.07)).corner_radius(CornerRadius::same(6)).inner_margin(Margin { left: 14, right: 10, top: 5, bottom: 5 }).show(ui, |ui| { ui.set_width(ui.available_width()); add(ui) }).response.rect;
    ui.painter().rect_filled(egui::Rect::from_min_max(r.left_top(), egui::pos2(r.left() + 3.0, r.bottom())), CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, col);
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

/// A waiting step's note: "Waits on 3, 4: src/ui.rs"; a `Not-before:` date still to come goes first ("Starts Dec 28", "Starts Dec 28 · waits on 3").
fn wait_note(b: &crate::board::Board, id: u32) -> String { wait_note_on(b, id, crate::board::local_today()) }
fn wait_note_on(b: &crate::board::Board, id: u32, today: u32) -> String {
    let w = waits_on(b, id);
    match b.held_until(id, today) {
        Some(d) if w.is_empty() => format!("Starts {}", crate::board::date_text(d, today)),
        Some(d) => format!("Starts {} · waits on {w}", crate::board::date_text(d, today)),
        None => format!("Waits on {w}"),
    }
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
    fn a_dated_step_says_when_it_starts() {
        let b = crate::board::parse("# Feature 1: A\n# Stage 1: A\n## [ ] 1. a\nFiles: none\nArea: X\n## [ ] 2. b\nNot-before: 2026-12-28\nFiles: none\nArea: X\n## [ ] 3. c\nNeeds: 1\nNot-before: 2027-01-03\nFiles: none\nArea: X\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!(super::wait_note_on(&b, 1002, 20261218), "Starts Dec 28");
        assert_eq!(super::wait_note_on(&b, 1003, 20261218), "Starts Jan 3 2027 · waits on 1.1");
        assert_eq!(super::wait_note_on(&b, 1003, 20270103), "Waits on 1.1");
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

