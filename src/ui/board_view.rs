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
            let shown = |id: &u32, x: &crate::board::Task| crate::board::shown_state(x, checks.and_then(|c| c.get(id)));
            let you = t.iter().filter(|(id, x)| matches!(shown(id, x), T::NeedsYou | T::Failed | T::Check) && !crate::board::check_pending(x.state, checks.and_then(|c| c.get(*id)))).count();
            let run = t.iter().filter(|(id, x)| shown(id, x) == T::Running).count();
            if you > 0 { Some((you, YOU)) } else if run > 0 { Some((run, BUSY)) } else { None }
        });
        self.pane_head(ui, "Dev board", |me, ui| {
            let color = |i: usize| PROJECT_COLORS[i % PROJECT_COLORS.len()];
            let without: Vec<&Project> = snap.projects.iter().filter(|p| !snap.boards.contains_key(&p.path)).collect();
            let closed: Vec<&Project> = snap.projects.iter().filter(|p| snap.boards.contains_key(&p.path) && me.prefs.closed_boards.contains(&p.path)).collect();
            ui.spacing_mut().item_spacing.x = 4.0;
            // One line of whole chips, what doesn't fit is in the + menu; boards with work left first, finished ones after.
            let mut chips: Vec<&(usize, &Project, &Arc<crate::board::Board>)> = with.iter().filter(|x| !x.2.steps.is_empty() || x.1.path == cur).collect();
            chips.sort_by_key(|x| !x.2.steps.is_empty() && x.2.done() >= x.2.steps.len());
            // Name, done/total (None: no board yet), open, badge, path.
            let mut strip: Vec<(&str, Option<(usize, usize)>, bool, Option<(usize, Color32)>, &str)> = chips.iter().map(|(_, p, b)| (p.name.as_str(), Some((b.done(), b.steps.len())), p.path == cur, badge_of(&p.path), p.path.as_str())).collect();
            // A project without a board, picked to plan one: lit so the bar still says where you are.
            if !cur.is_empty() && !with.iter().any(|x| x.1.path == cur) { strip.push((&pname, None, true, None, &cur)); }
            let room = (ui.max_rect().right() - ui.cursor().left() - 44.0).max(60.0);
            let widths: Vec<f32> = strip.iter().map(|c| head_chip_parts(ui, c.0, c.1, c.2, c.3.is_some(), room).2).collect();
            let fits = whole_chips(&widths, strip.iter().position(|c| c.2), room, 4.0);
            for ((name, count, on, badge, path), _) in strip.iter().zip(&fits).filter(|x| *x.1) {
                if head_chip(ui, name, *count, *on, *badge, room).on_hover_text(*path).clicked() && count.is_some() { go = Some(path.to_string()); }
            }
            let hidden: Vec<&(usize, &Project, &Arc<crate::board::Board>)> = chips.iter().zip(&fits).filter(|x| !*x.1).map(|x| *x.0).collect();
            let empty: Vec<&(usize, &Project, &Arc<crate::board::Board>)> = with.iter().filter(|x| x.2.steps.is_empty() && x.1.path != cur).collect();
            let r = head_chip(ui, "", None, false, None, room).on_hover_text(format!("{}Start a new board, open an empty one or reopen a closed one", if hidden.is_empty() { String::new() } else { format!("{} more with steps. ", hidden.len()) }));
            let mut reopen: Option<String> = None;
            egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                if !hidden.is_empty() {
                    ui.label(RichText::new("More boards").size(11.5).color(DIM2));
                    for (i, p, b) in &hidden {
                        if board_chip(ui, &p.name, color(*i), b.done(), b.steps.len(), false, badge_of(&p.path)).on_hover_text(&p.path).clicked() { go = Some(p.path.clone()); ui.close(); }
                    }
                    if !(empty.is_empty() && without.is_empty()) { ui.add_space(4.0); }
                }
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
            // Wraps beside the button: in a narrow pane one line would run past the right edge.
            ui.add(egui::Label::new(RichText::new("Uses the model and permission mode picked on the new-chat screen.").size(11.5).color(DIM2)).wrap());
        });
        sent
    }

    /// One board: the title row, a tab per plan (`# Feature`) and the notices, then the steps as lists (`list_view`); with the map picked
    /// (`Prefs::board_map`, not in a pane narrower than `LISTS_W`) "Your turn", the map and the picked step's card instead.
    /// States come from `Snapshot.board_tasks`, as `board::shown_state` words them.
    pub(super) fn pipeline(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, b: &crate::board::Board, mode: &Option<String>, model: &Option<String>) {
        use crate::board::{Status, TaskState as T};
        use BoardAct as Act;
        let writable = b.errors.is_empty();
        let narrow = ui.available_width() < LISTS_W;
        let lists = narrow || !self.prefs.board_map;
        let tasks = snap.board_tasks.get(&p.path);
        let state = |id: u32| tasks.and_then(|t| t.get(&id)).map(|t| crate::board::shown_state(t, snap.board_auto.checks.get(&p.path).and_then(|c| c.get(&id)))).unwrap_or_else(|| crate::board::task_state(b.step(id).map_or(Status::Todo, |s| s.status), b.stage_of(id).is_some_and(|i| b.stage_locked(i)), None));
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
        // The plan whose tab is picked (None = all of them): only its steps are drawn.
        let feat_id = egui::Id::unique(("board_feature", &p.path));
        let feat: Option<u32> = ui.data(|d| d.get_temp::<Option<u32>>(feat_id)).flatten().filter(|n| b.features.iter().any(|f| f.num == *n));
        let only = |id: u32| feat.is_none() || b.feature_of(id).map(|f| f.num) == feat;
        let pick: Option<u32> = self.board_pick.get(&p.path).copied().filter(|id| b.step(*id).is_some() && only(*id))
            .or_else(|| b.steps.iter().map(|s| s.id).find(|id| only(*id) && state(*id) != T::Done)); // all done: no card until a step is clicked
        let today = crate::board::local_today();
        let parts = parts_of(b, &state, today);
        // Only a station the user clicked lights up its line of needs and what it unlocks; the rest dims.
        let lit_pick: Option<u32> = self.board_pick.get(&p.path).copied().filter(|id| b.step(*id).is_some());
        // What a task says about itself and its buttons (main one first, "mark done" last): shared by its card and the prompt pane.
        let info = |id: u32, ts: T| -> (String, Color32, Vec<StepAct>) {
            let sid = tasks.and_then(|t| t.get(&id)).and_then(|t| t.session.as_ref());
            let sess = sid.and_then(|id| snap.sessions.iter().find(|s| s.session_id == *id));
            let (note, note_col): (String, Color32) = match ts {
                T::Failed => (sess.map(|s| s.label.clone()).unwrap_or_else(|| "Its chat stopped on an error".into()), BAD),
                T::NeedsYou => (sess.map(|s| s.last_activity.clone().unwrap_or_else(|| s.label.clone())).unwrap_or_else(|| "Its chat is waiting for you".into()), YOU),
                // The reviewer's reason when it is what stopped the step.
                T::Check if sid.is_none() => (match auto.checks.get(&p.path).and_then(|c| c.get(&id)).map(|c| &c.phase) { Some(crate::board::CheckPhase::Paused(w)) => format!("Stuck: no board chat is on it ({w}). \"Resolve\" opens a new chat that finishes it"), _ => "Stuck: no board chat is on it".into() }, YOU),
                T::Check => (match auto.checks.get(&p.path).and_then(|c| c.get(&id)).map(|c| &c.phase) {
                    Some(crate::board::CheckPhase::Paused(w)) if w.starts_with(crate::gate::REVIEW_SAYS) => format!("Needs review: {}", &w[crate::gate::REVIEW_SAYS.len()..]),
                    Some(crate::board::CheckPhase::Reviewing) => "Its chat ended · the reviewer is reading it".into(),
                    Some(crate::board::CheckPhase::Queued) => "Its chat ended · its check waits its turn".into(),
                    Some(crate::board::CheckPhase::Running) => match run.filter(|r| r.steps.contains(&id)) { Some(r) => format!("Its chat ended · check running · {}", mins((now - r.started) / 1000.0)), None => "Its chat ended · check running".into() },
                    _ => "Its chat ended without marking the step done".into() }, if pending(id) { *DIM } else { YOU }),
                T::Paused => (match auto.resume_at.get(&p.path).and_then(|m| m.get(&id)) { Some(t) => format!("Hit the usage limit · continues by itself {}", at_or_in(*t)), None => sess.map(|s| s.label.clone()).unwrap_or_else(|| "Its chat hit the usage limit".into()) }, YOU),
                T::Ready | T::Waiting if held.contains(&id) => (match crate::board::queue_time(auto.pause) { Some(t) => format!("Queued · starts {} (limit reset)", at_or_in(t)), None => "Queued · starts by itself when the pause ends".into() }, *DIM),
                T::Running if sid.is_none() => ("Marked in progress by hand: no board chat to open".into(), *DIM),
                T::Waiting => (wait_note(b, id), *DIM2),
                // Ticked off, but the reviewer named a part nobody verified.
                T::Done => (unverified(snap, &p.path, id).map(|w| format!("Unverified: {w}")).unwrap_or_default(), YOU),
                _ => (String::new(), *DIM),
            };
            let mut acts: Vec<StepAct> = match ts {
                T::Done => vec![("Open chat", Btn::Normal, Act::Open, "The chat that worked on this step")],
                T::Running => vec![("Open chat", Btn::Normal, Act::Open, "The chat working on this step")],
                T::NeedsYou => vec![("Answer", Btn::You, Act::Open, "Open its chat: it's waiting for you")],
                T::Failed => vec![("Retry", Btn::You, Act::Retry, "Tell the same chat to carry on from where it stopped"), ("Open chat", Btn::Normal, Act::Open, "See what went wrong")],
                T::Check if pending(id) => vec![("Open chat", Btn::Normal, Act::Open, "Its check or review is under way; the dashboard ticks the step off itself")],
                T::Check => vec![("Review", Btn::You, Act::Open, "Open its chat and see how far it got")],
                T::Paused => vec![("Continue", Btn::You, Act::Retry, "Tell the same chat to carry on from where it stopped"), ("Open chat", Btn::Normal, Act::Open, "The chat that worked on this step")],
                T::Ready => vec![("Start", Btn::Normal, Act::Start, "Open a new chat in this project that works on this step")],
                T::Waiting if b.needs_ok(id, today) && parts.waits.get(&id).is_none_or(|w| w.is_empty()) => vec![("Start", Btn::Normal, Act::Start, "Open a new chat that works on this step. Read it first: it was left for you to decide")],
                T::Waiting => vec![("Start anyway", Btn::Normal, Act::Start, "Start it now, before what it waits on is done")],
            };
            if sid.is_none() { acts.retain(|a| !matches!(a.2, Act::Open)); }
            if held.contains(&id) && matches!(ts, T::Ready | T::Waiting) { acts.insert(0, ("Start now anyway", Btn::Normal, Act::Anyway, "Ignore the limit pause and start the queued steps now")); }
            let (note, note_col) = match b.step(id).filter(|s| s.worktree) {
                Some(st) => { let (m, files) = worktree_merge(st, auto.checks.get(&p.path).and_then(|c| c.get(&id)));
                    let mut w = format!("Worktree board/{id} · {m}"); if !files.is_empty() { w += &format!(" in {}", files.join(", ")); }
                    (if note.is_empty() { w } else { format!("{note} · {w}") }, if matches!(m, "merge conflict" | "merge failed") { BAD } else { note_col }) }
                None => (note, note_col) };
            if matches!(ts, T::Running | T::NeedsYou | T::Failed | T::Check | T::Paused) && !pending(id) { acts.push(("Resolve", if ts == T::Check && sid.is_none() { Btn::You } else { Btn::Normal }, Act::Resolve, "Open a new chat that checks what's really finished, completes the rest and ticks the step off. Works even while another chat is on it")); }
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
        let (done, total) = (b.done(), b.steps.len());
        let count = |f: &dyn Fn(T) -> bool| b.steps.iter().filter(|s| f(state(s.id))).count();
        let run_n = count(&|t| t == T::Running);
        let you_n = b.steps.iter().filter(|s| matches!(state(s.id), T::NeedsYou | T::Failed | T::Check) && !pending(s.id)).count();
        let wide = ui.available_width() >= 760.0;
        let file = crate::board::path_for(&p.path).to_string_lossy().to_string();
        let plan_id = egui::Id::unique(("board_plan_open", &p.path));
        let mut plan_open = ui.data(|d| d.get_temp::<bool>(plan_id).unwrap_or(false));
        const HELP: &str = "Each row is a step: one piece of work that one chat does. Click it to read it.\nYour turn: it stopped and waits for you. Now: a chat is working on it.\nNext and Later: they wait for other steps. Needs your OK: nothing starts it until you do.\n\"Map\" draws the same steps with lines for what waits for what.\nTip: in any dashboard chat in a project you can also just say \"do step 3\".";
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
                if !narrow && button(ui, if lists { "Map" } else { "List" }, Btn::Ghost, true).on_hover_text(if lists { "Show the steps as a map with lines: what waits for what" } else { "Show the steps as a plain list" }).clicked() { self.prefs.board_map = lists; self.prefs.save(); }
                if wide && button(ui, "+ Plan steps", if plan_open { Btn::Normal } else { Btn::Ghost }, true).on_hover_text("Describe more work; Claude adds the steps to this board (it won't start them)").clicked() { plan_open = !plan_open; }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 9.0;
                    let w = ui.available_width();
                    let cw = ui.painter().layout_no_wrap(format!("{done}/{total}"), semibold(12.5), *DIM).size().x + 9.0;
                    ui.scope(|ui| {
                        // Narrow: the name gets all the room the controls leave (the lists say what runs and what waits for you).
                        ui.set_max_width(if narrow { (w - cw).max(24.0) } else { (w * 0.4).max(90.0) });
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
                    if run_n + you_n > 0 && (!narrow || ui.painter().layout_job(job.clone()).size().x <= ui.available_width()) { ui.add(egui::Label::new(job).truncate()); }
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
        // "All" and a tab per plan (`# Feature`) with work left: a click shows only its steps. Finished plans have none (their steps are
        // under "Done"), and a board with a single plan needs no tabs.
        let tabs = feature_tabs(b, feat);
        if !tabs.is_empty() {
            ui.add_space(6.0);
            let mut go: Option<Option<u32>> = None;
            let max_w = ui.available_width();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                if head_chip(ui, "All", None, feat.is_none(), None, max_w).on_hover_text("The steps of every plan on this board").clicked() { go = Some(None); }
                for f in tabs {
                    let ids: Vec<u32> = b.steps.iter().filter(|s| b.feature_of(s.id).is_some_and(|x| x.num == f.num)).map(|s| s.id).collect();
                    let fd = ids.iter().filter(|id| b.step(**id).is_some_and(|s| s.status == Status::Done)).count();
                    let you = ids.iter().filter(|id| matches!(state(**id), T::NeedsYou | T::Failed | T::Check) && !pending(**id)).count();
                    let title = if f.title.is_empty() { "Plan" } else { f.title.as_str() };
                    let tip = format!("Plan {}: {title}\n{fd} of {} steps done{}{}", f.num, ids.len(), if f.note.trim().is_empty() { "" } else { "\n\n" }, f.note.trim());
                    if head_chip(ui, &format!("{}  {}", f.num, cut(title, 22)), Some((fd, ids.len())), feat == Some(f.num), (you > 0).then_some((you, YOU)), max_w).on_hover_text(tip).clicked() { go = Some(if feat == Some(f.num) { None } else { Some(f.num) }); }
                }
            });
            if let Some(f) = go { ui.data_mut(|d| d.insert_temp(feat_id, f)); self.board_pick.remove(&p.path); }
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
                let head = match pz.until.map(crate::util::clock_or_in) { Some(w) if w.starts_with("in ") => format!("Paused: resets {w}"), Some(w) => format!("Paused until {w}"), None => "Paused until the limit resets".into() };
                let mut job = egui::text::LayoutJob::default();
                job.append(&head, 0.0, egui::TextFormat { font_id: semibold(12.5), color: YOU, ..Default::default() });
                let mut rest = format!("   {} limit at {}%.", if pz.weekly { "Weekly" } else { "5-hour" }, pz.pct.round() as i64);
                if !held.is_empty() { rest += &format!(" {} task{} start{} then.", held.len(), if held.len() == 1 { "" } else { "s" }, if held.len() == 1 { "s" } else { "" }); } else { rest += " Nothing new starts; running chats keep going."; }
                job.append(&rest, 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.5), color: *TEXT, ..Default::default() });
                let text = |ui: &mut egui::Ui| {
                    let l = egui::Label::new(job);
                    ui.add(if narrow { l.wrap() } else { l.truncate() }).on_hover_text(format!("The {} limit is at {}%. Nothing new starts; running chats keep going.", if pz.weekly { "weekly" } else { "5-hour" }, pz.pct.round() as i64));
                };
                let anyway = |ui: &mut egui::Ui| if button(ui, "Start now anyway", Btn::Normal, true).on_hover_text("Stop waiting for this limit: waiting starts go now, and new ones start right away until it resets").clicked() { self.b.board_start_anyway(); };
                let drop = |ui: &mut egui::Ui| if !held.is_empty() && button(ui, "Don't start them", Btn::Ghost, true).on_hover_text("Forget the starts that are waiting on this board").clicked() { self.b.board_unhold(&p.path); };
                // One line with the buttons at its right end; in a narrow pane they go under the whole sentence.
                if narrow {
                    text(ui);
                    ui.horizontal_wrapped(|ui| { ui.spacing_mut().item_spacing.x = 8.0; anyway(ui); drop(ui); });
                } else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| { drop(ui); anyway(ui); ui.with_layout(Layout::left_to_right(Align::Center), text); });
                    });
                }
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
        let sect = |id: u32| section(state(id), pending(id), writable && (!auto_on || held.contains(&id)), b.needs_ok(id, today), parts.part.get(&id).copied().unwrap_or(3));
        if lists {
            self.list_view(ui, snap, p, b, &only, &state, &sect, &info, &parts, lit_pick, &mut hit);
        } else {
            // "Your turn": every step that waits for a click, with that click (the map itself has no buttons). "Ready to start": the
            // ready steps while nothing starts them by itself. A click on the name picks the step.
            for (which, cap, cap_col) in [(Sect::Turn, "Your turn", YOU), (Sect::Start, "Ready to start", *DIM)] {
                let turn: Vec<u32> = b.steps.iter().map(|s| s.id).filter(|id| only(*id) && sect(*id) == which).collect();
                if turn.is_empty() { continue; }
                const H: f32 = 34.0;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                    ui.spacing_mut().interact_size.y = H;
                    let cg = ui.painter().layout_no_wrap(cap.into(), semibold(12.5), cap_col);
                    let (cr, _) = ui.allocate_exact_size(Vec2::new(cg.size().x + 4.0, H), Sense::hover());
                    ui.painter().galley(egui::pos2(cr.left(), cr.center().y - cg.size().y / 2.0), cg, cap_col);
                    for (i, id) in turn.iter().enumerate() {
                        let ts = state(*id);
                        let Some(act) = info(*id, ts).2.into_iter().next().filter(|a| !matches!(a.1, Btn::Ghost)) else { continue };
                        let title = b.step(*id).map(|s| s.title.as_str()).unwrap_or("");
                        let mut job = egui::text::LayoutJob::default();
                        job.append(&b.step_ref(*id), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: *DIM2, ..Default::default() });
                        job.append(&format!("  {}", cut(title, 26)), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.5), color: *TEXT, ..Default::default() });
                        let tg = ui.painter().layout_job(job);
                        // Its size is known before it is placed, so an item that doesn't fit goes to the next line.
                        let bw = ui.painter().layout_no_wrap(act.0.into(), semibold(12.5), *TEXT).size().x + 20.0;
                        let (r, _) = ui.allocate_exact_size(Vec2::new(11.0 + tg.size().x + 8.0 + bw + 3.0, H), Sense::hover());
                        ui.painter().rect(r, 10.0, white(0.02), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
                        let salt = ui.scope_id().with(("board_turn", &p.path, *id, i));
                        let name = ui.interact(r.with_max_x(r.right() - bw - 7.0), salt, Sense::click()).on_hover_text(format!("{}. {}\n{}", b.step_ref(*id), title, task_word(ts)));
                        if name.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                        if name.clicked() { self.board_pick.insert(p.path.clone(), *id); }
                        ui.painter().galley(egui::pos2(r.left() + 11.0, r.center().y - tg.size().y / 2.0), tg, *TEXT);
                        if end_button(ui, r.with_max_x(r.right() - 3.0), salt, act, writable).1 { hit = Some((*id, act.2)); }
                    }
                });
                ui.add_space(6.0);
            }
            self.metro_view(ui, p, b, &only, &state, &parts, pick, lit_pick, snap);
            if let Some(st) = pick.and_then(|id| b.step(id)) {
                let ts = state(st.id);
                let (note, note_col, acts) = info(st.id, ts);
                self.board_detail(ui, snap, p, st, ts, &note, note_col, &acts, writable, &mut hit);
            }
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

    /// The board as lists: "Your turn", "Ready to start", "Now", "Next", "Later" and "Needs your OK", each with its count and what it
    /// means, one row per step (`only` = the picked plan's) with its state and its button at the right end, then "N done" (a click lists
    /// the finished ones, as on the map). A click on a row opens its card right under it, a second click closes it.
    #[allow(clippy::too_many_arguments)]
    fn list_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, b: &crate::board::Board, only: &dyn Fn(u32) -> bool, state: &dyn Fn(u32) -> crate::board::TaskState, sect: &dyn Fn(u32) -> Sect, info: &dyn Fn(u32, crate::board::TaskState) -> (String, Color32, Vec<StepAct>), parts: &Parts, lit_pick: Option<u32>, hit: &mut Option<(u32, BoardAct)>) {
        use egui::{pos2, vec2};
        let writable = b.errors.is_empty();
        let held: &[u32] = snap.board_auto.held.get(&p.path).map_or(&[], |v| v.as_slice());
        let pending = |id: u32| crate::board::check_pending(state(id), snap.board_auto.checks.get(&p.path).and_then(|c| c.get(&id)));
        let fold_id = done_shown_id(&p.path);
        let shown = ui.data(|d| d.get_temp::<bool>(fold_id).unwrap_or(false));
        let (groups, hidden_n) = list_rows(b, only, sect, shown, lit_pick);
        let today = crate::board::local_today();
        let w = ui.available_width();
        let num_w = b.steps.iter().map(|s| ui.painter().layout_no_wrap(b.step_ref(s.id), egui::FontId::proportional(12.5), *DIM2).size().x).fold(16.0, f32::max) + 12.0;
        let gap = ui.spacing().item_spacing.y;
        let (mut toggle, mut clicked) = (false, None);
        // A card opened by a click elsewhere (a feature heading) is scrolled into view, once.
        let seen_id = ui.scope_id().with(("board_list_seen", &p.path));
        let fresh = lit_pick.is_some() && ui.data(|d| d.get_temp::<Option<u32>>(seen_id)).flatten() != lit_pick;
        ui.data_mut(|d| d.insert_temp(seen_id, lit_pick));
        // Every row is allocated at the pane's width and its text cut to it: nothing here can make the pane's content wider.
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, (which, rows)) in groups.iter().enumerate() {
            if i > 0 { ui.add_space(14.0); }
            // The list's name, how many steps, and in grey what being in it means.
            let (cap, cap_col, means) = match which {
                Sect::Turn => ("Your turn", YOU, "stopped until you act"),
                Sect::Start => ("Ready to start", *TEXT, "nothing in the way, start them when you like"),
                Sect::Now => ("Now", BUSY, "being worked on"),
                Sect::Next => ("Next", *TEXT, "can start as soon as the steps above are done"),
                Sect::Later => ("Later", *TEXT, "waits for steps that haven't started"),
                Sect::Ok => ("Needs your OK", *TEXT, "never starts by itself: click one to read it, then start or delete it"),
                Sect::Done => ("Done", *TEXT, ""),
            };
            let (cr, _) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
            let cg = ui.painter().layout_no_wrap(cap.into(), semibold(13.5), cap_col);
            let ng = ui.painter().layout_no_wrap(rows.len().to_string(), egui::FontId::proportional(12.5), *DIM);
            let end = cr.left() + cg.size().x + 7.0 + ng.size().x;
            ui.painter().galley(pos2(cr.left(), cr.center().y - cg.size().y / 2.0), cg, cap_col);
            ui.painter().galley(pos2(end - ng.size().x, cr.center().y - ng.size().y / 2.0), ng, *DIM);
            let mg = ui.painter().layout_no_wrap(means.into(), egui::FontId::proportional(12.0), *DIM2);
            if end + 12.0 + mg.size().x <= cr.right() { ui.painter().galley(pos2(end + 12.0, cr.center().y - mg.size().y / 2.0), mg, *DIM2); }
            ui.painter().line_segment([cr.left_bottom(), cr.right_bottom()], Stroke::new(1.0, LINE));
            if *which == Sect::Done && shown {
                let hr = egui::Rect::from_min_size(pos2(end + 4.0, cr.top()), vec2(44.0, cr.height()));
                let r = ui.interact(hr, ui.scope_id().with(("board_list_hide", &p.path)), Sense::click()).on_hover_text("Fold the finished steps into one row again");
                if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                ui.painter().text(pos2(hr.left() + 8.0, hr.center().y), egui::Align2::LEFT_CENTER, "Hide", semibold(12.5), if r.hovered() { *TEXT } else { *DIM });
                toggle |= r.clicked();
            }
            for &ix in rows {
                let st = &b.steps[ix];
                // A file with a problem can have the same number twice: the second one gets an id of its own, and no card.
                let nth = b.steps[..ix].iter().filter(|s| s.id == st.id).count();
                let (ts, lit) = (state(st.id), lit_pick == Some(st.id) && nth == 0);
                let (note, note_col, acts) = info(st.id, ts);
                let act = acts.first().copied().filter(|a| matches!(which, Sect::Turn | Sect::Start) && a.1 != Btn::Ghost);
                let (rect, _) = ui.allocate_exact_size(vec2(w, if act.is_some() { 37.0 } else { 33.0 }), Sense::hover());
                let salt = ui.scope_id().with(("board_row", &p.path, st.id, nth));
                let spent = snap.tokens.step_total(&p.path, st.id);
                let mut tip = step_tip(b, st, ts, spent);
                if act.is_some() { tip += &format!("\n{}", task_word(ts)); }
                let unv = unverified(snap, &p.path, st.id);
                if let Some(w) = unv { tip += &format!("\nUnverified: {w}"); }
                // The row first, its button after it: the button gets its own clicks.
                let r = ui.interact(rect, salt, Sense::click()).on_hover_text(tip);
                if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                if r.clicked() { clicked = Some(st.id); }
                if lit || r.hovered() { ui.painter().rect_filled(rect.expand2(vec2(8.0, 0.0)), 8.0, white(if lit { 0.07 } else { 0.04 })); }
                let mut right = rect.right();
                if let Some(a) = act { let (x, go) = end_button(ui, rect, salt, a, writable); if go { *hit = Some((st.id, a.2)); } right = x - 10.0; }
                // The state word, left of the button if there is one. Left out where the list's name says it all, or beside a button in a narrow pane.
                if !matches!(which, Sect::Ok | Sect::Start) && (act.is_none() || w >= LISTS_W) {
                    let stuck = ts == crate::board::TaskState::Check && snap.board_tasks.get(&p.path).and_then(|t| t.get(&st.id)).is_some_and(|t| t.session.is_none());
                    // Two or three numbers, then "+4": the rest is in the row's hover text and its card.
                    let (word, wc, font) = state_word(b, st.id, ts, unv.is_some(), pending(st.id), stuck, held.contains(&st.id), spent, parts, today, &|t, f| ui.painter().layout_no_wrap(t.into(), f, *DIM).size().x <= (w * 0.42).min(150.0));
                    let gl = ui.painter().layout_no_wrap(word, font, wc);
                    right -= gl.size().x;
                    ui.painter().galley(pos2(right, rect.center().y - gl.size().y / 2.0), gl, wc);
                }
                let ng = ui.painter().layout_no_wrap(b.step_ref(st.id), egui::FontId::proportional(12.5), *DIM2);
                ui.painter().galley(pos2(rect.left(), rect.center().y - ng.size().y / 2.0), ng, *DIM2);
                let tc = if lit || matches!(which, Sect::Turn | Sect::Start | Sect::Now) { *TEXT } else { *DIM };
                let mut job = egui::text::LayoutJob::simple_singleline(st.title.clone(), egui::FontId::proportional(13.0), tc);
                job.wrap = egui::text::TextWrapping { max_width: (right - 10.0 - rect.left() - num_w).max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let tg = ui.painter().layout_job(job);
                ui.painter().galley(pos2(rect.left() + num_w, rect.center().y - tg.size().y / 2.0), tg, tc);
                if lit {
                    ui.spacing_mut().item_spacing.y = gap;
                    self.board_detail(ui, snap, p, st, ts, &note, note_col, &acts, writable, hit);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(8.0);
                    // At most a pane's height of it, from the row down.
                    if fresh { let mut cr = rect; cr.max.y = ui.min_rect().bottom().min(rect.top() + ui.clip_rect().height() - 20.0).max(rect.bottom()); ui.scroll_to_rect(cr, None); }
                }
            }
        }
        if hidden_n > 0 {
            if !groups.is_empty() { ui.add_space(12.0); }
            let (rect, _) = ui.allocate_exact_size(vec2(w, 33.0), Sense::hover());
            let r = ui.interact(rect, ui.scope_id().with(("board_list_done", &p.path)), Sense::click()).on_hover_text("Finished steps: click to list them");
            if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); ui.painter().rect_filled(rect.expand2(vec2(8.0, 0.0)), 8.0, white(0.04)); }
            ui.painter().circle_filled(pos2(rect.left() + 6.0, rect.center().y), 5.0, OK);
            ui.painter().text(pos2(rect.left() + 20.0, rect.center().y), egui::Align2::LEFT_CENTER, format!("{hidden_n} done"), egui::FontId::proportional(13.0), if r.hovered() { *TEXT } else { *DIM });
            toggle |= r.clicked();
        }
        ui.spacing_mut().item_spacing.y = gap;
        if toggle { ui.data_mut(|d| d.insert_temp(fold_id, !shown)); }
        else if let Some(id) = clicked { if lit_pick == Some(id) { self.board_pick.remove(&p.path); } else { self.board_pick.insert(p.path.clone(), id); } }
    }

    /// The board as a metro map on a time line: `board_metro::build_fit` lays the steps out in the parts of `Parts::part` left to right
    /// (done, now, next, later), each under a caption with its count, the pills as wide as the pane allows; inside a part a step sits
    /// right of what it needs and a chain stays on one row. The finished steps are one "N done" station until it is clicked.
    /// A station is a pill: state ring, number, name and a quiet state word ("needs 1.2"); no buttons on the map, the ones that need a
    /// click are in the "Your turn" row above it. A line takes the state of the step it comes from (green solid = done, blue moving
    /// dashes = running, dashed = not finished); one step's lines share one rail. A clicked station lights up what it needs and what
    /// it unlocks and dims the rest; its card opens below the map.
    #[allow(clippy::too_many_arguments)]
    fn metro_view(&mut self, ui: &mut egui::Ui, p: &Project, b: &crate::board::Board, only: &dyn Fn(u32) -> bool, state: &dyn Fn(u32) -> crate::board::TaskState, parts: &Parts, pick: Option<u32>, lit_pick: Option<u32>, snap: &Snapshot) {
        use crate::board::TaskState as T;
        use egui::{pos2, vec2, Pos2, Shape};
        let held: &[u32] = snap.board_auto.held.get(&p.path).map_or(&[], |v| v.as_slice());
        // A finished chat whose check or review is under way draws as running: it waits on the dashboard, not the user.
        let pending = |id: u32| crate::board::check_pending(state(id), snap.board_auto.checks.get(&p.path).and_then(|c| c.get(&id)));
        use crate::board_metro::FOLD;
        // The finished steps are one "N done" station (a finished step the user clicked stays beside it); a click on it shows them.
        let fold_id = done_shown_id(&p.path);
        let shown = ui.data(|d| d.get_temp::<bool>(fold_id).unwrap_or(false));
        let steps = map_steps(b, only, &parts.part, shown, lit_pick);
        let done_n = parts.part.iter().filter(|x| *x.1 == 0 && only(*x.0)).count();
        let hidden_n = done_n - steps.iter().filter(|s| parts.part.get(&s.0) == Some(&0)).count();
        // Measured here: inside the scroll area the width is the map's own.
        let m = crate::board_metro::build_fit(&steps, &|id| if id == FOLD { 0 } else { parts.part.get(&id).copied().unwrap_or(3) }, ui.available_width());
        if m.nodes.is_empty() { return; }
        let today = crate::board::local_today();
        let mut toggle = false;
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
            // A caption strip over the map: Done / Now / Next / Later and how many, over their columns.
            const CAP: f32 = 26.0;
            let (rect, bg) = ui.allocate_exact_size(vec2(m.size.x.max(ui.available_width()), m.size.y.max(40.0) + CAP), Sense::click());
            bg_clicked = bg.clicked();
            let o = rect.min.to_vec2() + vec2(0.0, CAP);
            let painter = ui.painter_at(rect);
            for &(part, c0, c1) in &m.parts {
                // The folded station says its own number.
                let count = if part == 0 { if hidden_n > 0 { 0 } else { done_n } } else { m.nodes.iter().filter(|n| n.col >= c0 && n.col <= c1).count() };
                let word = match part { 0 => "Done", 1 => "Now", 2 => "Next", _ => "Later" };
                let gl = painter.layout_no_wrap(if count > 0 { format!("{word} {count}") } else { word.into() }, egui::FontId::proportional(12.5), *DIM);
                let at = pos2(o.x + m.cols[c0].0, rect.min.y + 4.0);
                let end = at.x + gl.size().x;
                painter.galley(at, gl, *DIM);
                if part == 0 && shown {
                    let hr = egui::Rect::from_min_size(pos2(end + 4.0, rect.min.y), vec2(44.0, CAP));
                    let r = ui.interact(hr, ui.scope_id().with("metro-hide"), Sense::click()).on_hover_text("Fold the finished steps into one station again");
                    if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                    painter.text(pos2(hr.left() + 8.0, at.y), egui::Align2::LEFT_TOP, "Hide", semibold(12.5), if r.hovered() { *TEXT } else { *DIM });
                    toggle |= r.clicked();
                }
            }
            let mut moving = false;
            // Lines first, stations over them.
            for e in &m.edges {
                let fs = if e.from == FOLD { T::Done } else { state(e.from) };
                let lit_line = on(e.from) && on(e.to);
                let strong = lit_pick.is_some() && lit_line;
                let base = match fs { T::Done => OK, T::Running => BUSY, T::Check if pending(e.from) => BUSY, T::Ready => alpha(*TEXT, 0.7), s => task_color(s) };
                let stroke = Stroke::new(if strong { 2.5 } else { 1.5 }, if lit_line { alpha(base, 0.85) } else { alpha(base, 0.12) });
                let pts: Vec<Pos2> = e.path.iter().map(|q| *q + o).collect();
                match fs {
                    T::Done => { painter.add(Shape::line(pts.clone(), stroke)); }
                    T::Running => { moving = true; painter.extend(Shape::dashed_line_with_offset(&pts, stroke, &[9.0], &[6.0], (t * 22.0).rem_euclid(15.0))); }
                    _ => { painter.extend(Shape::dashed_line(&pts, stroke, 4.0, 5.0)); }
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
                if n.id == FOLD {
                    let pr = n.hit.translate(o);
                    let r = ui.interact(pr, ui.scope_id().with(("metro", FOLD)), Sense::click()).on_hover_text("Finished steps: click to show them on the map");
                    if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                    toggle |= r.clicked();
                    let d = |c: Color32| if on(FOLD) { c } else { alpha(c, 0.22) };
                    painter.rect(pr, pr.height() / 2.0, BG, Stroke::NONE, egui::StrokeKind::Inside);
                    painter.rect(pr, pr.height() / 2.0, white(if r.hovered() { 0.07 } else { 0.03 }), Stroke::new(1.0, d(LINE2)), egui::StrokeKind::Inside);
                    painter.circle_filled(pos2(pr.left() + 16.0, pr.center().y), 6.0, d(OK));
                    painter.text(pos2(pr.left() + 31.0, pr.center().y), egui::Align2::LEFT_CENTER, format!("{hidden_n} done"), egui::FontId::proportional(12.5), d(*TEXT));
                    continue;
                }
                let Some(st) = b.step(n.id) else { continue };
                let ts = state(n.id);
                let col = if pending(n.id) { BUSY } else { task_color(ts) };
                let d = |c: Color32| if on(n.id) { c } else { alpha(c, 0.22) };
                let pr = n.hit.translate(o);
                let r = ui.interact(pr, ui.id().with(("metro", n.id)), Sense::click());
                if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                let spent = snap.tokens.step_total(&p.path, n.id);
                let mut tip = step_tip(b, st, ts, spent);
                let unv = unverified(snap, &p.path, n.id);
                if let Some(w) = unv { tip += &format!("\nUnverified: {w}"); }
                if r.clone().on_hover_text(tip).clicked() { clicked = Some(n.id); }
                // The pill: quiet for done, outlined in the state colour when picked.
                let quiet = matches!(ts, T::Done | T::Waiting);
                let rad = pr.height() / 2.0;
                if pick == Some(n.id) { painter.rect_stroke(pr.expand(3.0), rad + 3.0, Stroke::new(3.0, alpha(col, 0.18)), egui::StrokeKind::Inside); }
                let fill = if ts == T::Done { white(0.02) } else if r.hovered() { white(0.07) } else { white(0.04) };
                let edge = if pick == Some(n.id) { Stroke::new(1.5, d(col)) } else { Stroke::new(1.0, d(if quiet { LINE } else { LINE2 })) };
                painter.rect(pr, rad, BG, Stroke::NONE, egui::StrokeKind::Inside);
                painter.rect(pr, rad, fill, edge, egui::StrokeKind::Inside);
                // Ring
                let c = pos2(pr.left() + 15.0, pr.center().y);
                match ts {
                    T::Done => { painter.circle_filled(c, 6.0, d(col)); }
                    _ => { painter.circle_stroke(c, 5.2, Stroke::new(2.6, d(col))); }
                }
                // Right end: what it waits on, or a quiet state word (done: its tokens).
                let mut right_w = 0.0;
                let rx = pr.right() - 13.0;
                let stuck = ts == T::Check && snap.board_tasks.get(&p.path).and_then(|t| t.get(&n.id)).is_some_and(|t| t.session.is_none());
                let (word, wc, font) = state_word(b, n.id, ts, unv.is_some(), pending(n.id), stuck, held.contains(&n.id), spent, parts, today, &|t, f| painter.layout_no_wrap(t.into(), f, *DIM).size().x <= pr.width() * 0.42);
                if !word.is_empty() {
                    let gl = painter.layout_no_wrap(word, font, d(wc));
                    right_w = gl.size().x + 10.0;
                    painter.galley(pos2(rx - gl.size().x, pr.center().y - gl.size().y / 2.0), gl, wc);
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
        if toggle { ui.data_mut(|d| d.insert_temp(fold_id, !shown)); }
        else if let Some(id) = clicked { if lit_pick == Some(id) { self.board_pick.remove(&p.path); } else { self.board_pick.insert(p.path.clone(), id); } }
        else if bg_clicked { self.board_pick.remove(&p.path); }
    }

    /// The picked step's card under the map: one header (state glyph, number and name, its main buttons, "•••" for Mark done /
    /// Delete), a line with its state, note, tokens and agent, then tabs: Prompt, Last turn, Check, Stage wrap-up (the ones it has).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn board_detail(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, st: &crate::board::Step, ts: crate::board::TaskState, note: &str, note_col: Color32, acts: &[StepAct], writable: bool, hit: &mut Option<(u32, BoardAct)>) {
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
            // The step's name, its state and place in the feature on the left, the buttons right of them (narrow: on a row below).
            let title = |ui: &mut egui::Ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 4.0);
                ui.spacing_mut().interact_size.y = 22.0;
                let num = bd.map_or_else(|| st.id.to_string(), |b| b.step_ref(st.id));
                ui.label(RichText::new(format!("{num}  {}", st.title)).font(semibold(14.5)).color(TEXT));
                let stuck = ts == T::Check && snap.board_tasks.get(&p.path).and_then(|t| t.get(&st.id)).is_some_and(|t| t.session.is_none());
                if pending(st.id) { pill(ui, "checking", BUSY, true); } else if stuck { pill(ui, "stuck", YOU, true); } else if bd.is_some_and(|b| b.needs_ok(st.id, crate::board::local_today())) { pill(ui, "needs your OK", *DIM, false); } else { pill(ui, task_word(ts), task_color(ts), !matches!(ts, T::Ready | T::Waiting)); }
                // "Quick replies 2/5": the place of a step in a `# Feature`.
                if let Some(f) = bd.and_then(|b| feature_line(b, st.id)) { ui.label(RichText::new(f).size(12.0).color(DIM2)); }
            };
            let btns_w = 40.0 + acts.iter().filter(|a| a.1 != Btn::Ghost).map(|a| ui.painter().layout_no_wrap(a.0.into(), semibold(12.5), *TEXT).size().x + 26.0).sum::<f32>();
            let full = ui.available_width();
            let narrow = full - btns_w < 320.0;
            if narrow { ui.horizontal_wrapped(|ui| title(ui)); ui.add_space(4.0); }
            ui.horizontal_top(|ui| {
                if !narrow { ui.allocate_ui_with_layout(Vec2::new(full - btns_w, 30.0), Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| { ui.set_min_width(full - btns_w); title(ui) }); }
                let lay = if narrow { Layout::left_to_right(Align::Center).with_main_wrap(true) } else { Layout::right_to_left(Align::Center) };
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 30.0), lay, |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let main = |ui: &mut egui::Ui, hit: &mut Option<(u32, BoardAct)>| {
                        let mut list: Vec<_> = acts.iter().filter(|a| a.1 != Btn::Ghost).collect();
                        if !narrow { list.reverse(); }
                        for (label, look, act, tip) in list {
                            let on = writable || matches!(act, Act::Open);
                            if ui.add_enabled_ui(on, |ui| button(ui, label, *look, true)).inner.on_hover_text(if on { *tip } else { "Fix the board file first" }).clicked() { *hit = Some((st.id, *act)); }
                        }
                    };
                    if narrow { main(ui, hit); }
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
                    if !narrow { main(ui, hit); }
                });
            });
            // A second line only when it says something: the note, the tokens, the agent picker.
            let spent = snap.tokens.step_total(&p.path, st.id);
            let list = snap.agents.get(&p.path).cloned().unwrap_or_default();
            let agents = writable && matches!(ts, T::Ready | T::Waiting) && (!list.is_empty() || st.agent.is_some());
            if !note.is_empty() || spent > 0 || agents { ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if !note.is_empty() { ui.label(RichText::new(note).size(12.5).color(note_col)); }
                if spent > 0 { ui.label(RichText::new(format!("{} tokens", crate::util::fmt_tokens(spent))).size(12.0).color(DIM2)); }
                // Which Claude Code agent the step's new chat runs as: its `Agent:` line, or what's picked here.
                if agents {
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
            }); }
            if self.board_del.as_ref().is_some_and(|d| d.0 == p.path && d.1 == st.id) {
                ui.add_space(6.0);
                notice(ui, BAD, |ui| {
                    ui.horizontal_wrapped(|ui| {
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
            // The space beside each label gives way first in a narrow card.
            let text_w: f32 = tabs.iter().map(|t| ui.painter().layout_no_wrap(t.1.into(), semibold(12.5), *TEXT).size().x + if t.2.is_some() { 11.0 } else { 0.0 } + 2.0).sum();
            let pad = ((ui.available_width() - text_w) / tabs.len() as f32 / 2.0).clamp(3.0, 11.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (t, label, dot) in &tabs {
                    let on = *t == tab;
                    let g = ui.painter().layout_no_wrap(label.to_string(), if on { semibold(12.5) } else { egui::FontId::proportional(12.5) }, *TEXT);
                    let w = g.size().x + 2.0 * pad + if dot.is_some() { 11.0 } else { 0.0 };
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
                    let col = if on || resp.hovered() { *TEXT } else { *DIM };
                    if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                    ui.painter().galley(egui::pos2(r.left() + pad, r.center().y - g.size().y / 2.0), g.clone(), col);
                    if let Some(c) = dot { ui.painter().circle_filled(egui::pos2(r.left() + pad + g.size().x + 7.0, r.center().y + 1.0), 3.5, *c); }
                    if on { ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(r.left() + pad - 5.0_f32.min(pad), r.bottom() - 2.0), egui::pos2(r.right() - pad + 5.0_f32.min(pad), r.bottom())), 1.0, *TEXT); }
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
                    let (word, col) = match &g.phase { P::Running => ("Check running", BUSY), P::Queued => ("Check waiting its turn", BUSY), P::Reviewing => ("Reviewer is reading how its chat ended", BUSY), P::Passed if plain => ("Reviewed: done", OK), P::Passed => ("Check passed", OK), P::Fixing if g.result.is_some() && !failed => ("Reviewer objected, its chat is on it", YOU), P::Fixing => ("Check failed, fix sent to the chat", YOU), P::Retrying if g.attempt.resumes > 0 => ("Its chat stopped on an API error and was told to carry on", YOU), P::Retrying => ("Check failed, started again one level up", YOU), P::Waiting => ("Check failed outside this step's files, waiting for other chats", YOU),
                        P::Paused(w) if w.starts_with(crate::gate::REVIEW_SAYS) => ("Needs review", YOU), P::Paused(_) if plain => ("Review needs you", BAD), P::Paused(_) => ("Check needs you", BAD) };
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new(word).font(semibold(12.5)).color(col));
                        let att = format!("effort {} · fix {}/{}{}", g.attempt.effort.as_deref().unwrap_or("default"), g.attempt.fixes.min(crate::gate::MAX_FIX_ROUNDS), crate::gate::MAX_FIX_ROUNDS, if g.retries > 0 { format!(" · retried {}×", g.retries) } else { String::new() });
                        ui.label(RichText::new(att).size(12.0).color(DIM));
                        if !g.command.is_empty() { ui.label(RichText::new(&g.command).size(12.0).color(DIM2).monospace()); }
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
                    // Only the buttons that can be clicked now: Stop while a shared run stands for this step, else Fix it / Re-run once it ended.
                    let idle = writable && !matches!(g.phase, P::Running | P::Queued | P::Reviewing);
                    if idle || mine.is_some() {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if idle && failed && button(ui, "Fix it", Btn::You, true).on_hover_text("Send this check's output to the step's chat and ask it to fix it").clicked() { *hit = Some((st.id, Act::Fix)); }
                            if idle && button(ui, if plain { "Review again" } else { "Re-run check" }, Btn::Normal, true).on_hover_text("Run the check again now, with the fix rounds back. With an API key, the reviewer then reads the chat's last message again").clicked() { *hit = Some((st.id, Act::Rerun)); }
                            if mine.is_some() && button(ui, "Stop check", Btn::Normal, true).on_hover_text("Stop this check run now. Its steps then wait for \"Re-run check\"").clicked() { *hit = Some((st.id, Act::Stop)); }
                        });
                    }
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
    if b.needs_ok(id, today) { return if w.is_empty() { "Never starts by itself: it needs your OK".into() } else { format!("Never starts by itself: it needs your OK · waits on {w}") }; }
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

/// `look::task_color` with "to check" in amber: on the board amber is every state that waits for a click, and only that.
fn task_color(s: crate::board::TaskState) -> Color32 { if s == crate::board::TaskState::Check { YOU } else { crate::look::task_color(s) } }

/// Where the board's steps go, worked out once per frame for the map and the lists.
struct Parts {
    /// Step -> 0 done, 1 now (running or waiting for you), 2 next (ready, or it waits only on steps of "now" or on a date), 3 later
    /// (or held for the user's OK).
    part: HashMap<u32, u8>,
    /// Waiting step -> the steps it waits on (it needs them, or they hold a file it edits).
    waits: HashMap<u32, Vec<u32>>,
}
fn parts_of(b: &crate::board::Board, state: &dyn Fn(u32) -> crate::board::TaskState, today: u32) -> Parts {
    use crate::board::TaskState as T;
    let now = |id: u32| !matches!(state(id), T::Done | T::Ready | T::Waiting);
    let waits: HashMap<u32, Vec<u32>> = b.steps.iter().filter(|s| state(s.id) == T::Waiting).map(|s| (s.id, b.waits_list(s.id, |y| b.is_working(y)).into_iter().map(|(y, _)| y).collect())).collect();
    let part = b.steps.iter().map(|s| (s.id, match state(s.id) {
        T::Done => 0,
        T::Ready => 2,
        T::Waiting => if !b.needs_ok(s.id, today) && waits[&s.id].iter().all(|w| now(*w)) { 2 } else { 3 },
        _ => 1,
    })).collect();
    Parts { part, waits }
}

/// The steps the map draws, with their needs. Unless `shown`, the finished ones fold into one station (`board_metro::FOLD`), except
/// `keep` (a finished step the user clicked). A "now" step (or `keep`) that needs a folded one gets its line from that station. A finished step gets no
/// line from an open one (it was started anyway or ticked off by hand): that would move it out of "Done", and "Hide" with it.
/// `only` = the steps of the picked plan; a line from another plan's step is left out with that step.
fn map_steps(b: &crate::board::Board, only: &dyn Fn(u32) -> bool, part: &HashMap<u32, u8>, shown: bool, keep: Option<u32>) -> Vec<(u32, Vec<u32>)> {
    use crate::board_metro::FOLD;
    let part = |id: u32| part.get(&id).copied().unwrap_or(3);
    let hidden = |id: u32| !shown && part(id) == 0 && keep != Some(id);
    let mut out: Vec<(u32, Vec<u32>)> = vec![];
    if b.steps.iter().any(|s| only(s.id) && hidden(s.id)) { out.push((FOLD, vec![])); }
    for s in b.steps.iter().filter(|s| only(s.id) && !hidden(s.id)) {
        let (folded, mut needs): (Vec<u32>, Vec<u32>) = b.needs(s.id).into_iter().filter(|n| only(*n)).partition(|n| hidden(*n));
        if part(s.id) == 0 { needs.retain(|n| part(*n) == 0); }
        if !folded.is_empty() && part(s.id) <= 1 { needs.insert(0, FOLD); }
        out.push((s.id, needs));
    }
    crate::board_metro::reduce(&out)
}

/// What a waiting step waits on, as words: "waits for 1.2, 1.3", "starts Jun 1" for a date still to come, "needs your OK" for one held
/// for the user. Names fewer steps ("waits for 1.2 +2") until it `fits`.
fn wait_words(b: &crate::board::Board, id: u32, waits: &[u32], today: u32, fits: &dyn Fn(&str) -> bool) -> String {
    if b.needs_ok(id, today) { return "needs your OK".into(); }
    if let Some(d) = b.held_until(id, today) { return format!("starts {}", crate::board::date_text(d, today)); }
    if waits.is_empty() { return "waiting".into(); }
    let text = |n: usize| {
        let ids = waits[..n].iter().map(|w| b.step_ref(*w)).collect::<Vec<_>>().join(", ");
        if n < waits.len() { format!("waits for {ids} +{}", waits.len() - n) } else { format!("waits for {ids}") }
    };
    (1..=waits.len()).rev().map(text).find(|t| fits(t)).unwrap_or_else(|| text(1))
}

/// Where "the finished steps are shown" is kept, shared by the map and the lists.
fn done_shown_id(path: &str) -> egui::Id { egui::Id::unique(("metro-done-shown", path)) }

/// What the reviewer said was not verified in a ticked step.
fn unverified<'a>(snap: &'a Snapshot, path: &str, id: u32) -> Option<&'a str> { snap.board_unverified.get(path)?.get(&id).map(String::as_str) }

/// The quiet word at the right end of a step's pill or row, with its colour and font (done: its tokens, or "unverified"). `stuck` = the
/// board stopped on it and no chat is on it. `fits` = the text has room.
#[allow(clippy::too_many_arguments)]
fn state_word(b: &crate::board::Board, id: u32, ts: crate::board::TaskState, unverified: bool, pending: bool, stuck: bool, held: bool, spent: u64, parts: &Parts, today: u32, fits: &dyn Fn(&str, egui::FontId) -> bool) -> (String, Color32, egui::FontId) {
    use crate::board::TaskState as T;
    let (plain, strong) = (egui::FontId::proportional(12.0), semibold(12.0));
    match ts {
        T::Done if unverified => ("unverified".into(), YOU, plain),
        T::Done => (if spent > 0 { crate::util::fmt_tokens(spent) } else { String::new() }, *DIM2, plain),
        T::Waiting => (wait_words(b, id, parts.waits.get(&id).map_or(&[], |w| w.as_slice()), today, &|t| fits(t, plain.clone())), *DIM, plain),
        T::Ready => (if held { "held up" } else { "ready" }.into(), *DIM, plain),
        T::Check if pending => ("checking".into(), BUSY, strong),
        T::Check if stuck => ("stuck".into(), YOU, strong),
        T::NeedsYou => ("asks you".into(), task_color(ts), strong),
        T::Paused => ("hit limit".into(), task_color(ts), strong),
        _ => (task_word(ts).into(), task_color(ts), strong),
    }
}

/// The plans that get a tab: the ones with work left, and the picked one. None when there would be nothing to choose between.
fn feature_tabs(b: &crate::board::Board, picked: Option<u32>) -> Vec<&crate::board::Feature> {
    let open = |s: &&crate::board::Step| s.status != crate::board::Status::Done;
    let out: Vec<_> = b.features.iter().filter(|f| picked == Some(f.num) || b.steps.iter().filter(open).any(|s| b.feature_of(s.id).is_some_and(|x| x.num == f.num))).collect();
    let loose = b.steps.iter().filter(open).any(|s| b.feature_of(s.id).is_none());
    if out.len() + loose as usize >= 2 || picked.is_some() { out } else { vec![] }
}

/// The list a step is in: "Your turn" and "Ready to start" are the ones with a button.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sect { Turn, Start, Now, Next, Later, Ok, Done }
/// `pending` = its check or review is under way; `startable` = the user would have to start it (nothing starts it by itself now);
/// `ok` = it is held for the user's word (`Board::needs_ok`).
fn section(ts: crate::board::TaskState, pending: bool, startable: bool, ok: bool, part: u8) -> Sect {
    use crate::board::TaskState as T;
    match ts {
        T::Done => Sect::Done,
        T::NeedsYou | T::Failed | T::Check | T::Paused if !pending => Sect::Turn,
        T::Ready if startable => Sect::Start,
        T::Waiting if ok => Sect::Ok,
        _ => match part { 0 | 1 => Sect::Now, 2 => Sect::Next, _ => Sect::Later },
    }
}

/// Which header chips are drawn in `room`: the open one always, the others in order while they fit whole beside it.
fn whole_chips(widths: &[f32], open: Option<usize>, room: f32, gap: f32) -> Vec<bool> {
    let mut left = room - open.map_or(0.0, |i| widths[i] + gap);
    widths.iter().enumerate().map(|(i, w)| {
        if open == Some(i) { return true; }
        let fits = *w <= left;
        if fits { left -= w + gap; }
        fits
    }).collect()
}

/// What a board's chip in the pane's header holds: its name (cut with "…" when the chip would be wider than `max_w`), "3/14", and its width with the badge.
fn head_chip_parts(ui: &egui::Ui, name: &str, count: Option<(usize, usize)>, on: bool, badge: bool, max_w: f32) -> (Arc<egui::Galley>, Arc<egui::Galley>, f32) {
    let cg = ui.painter().layout_no_wrap(count.map(|(d, t)| format!("{d}/{t}")).unwrap_or_default(), egui::FontId::proportional(12.0), *DIM);
    let rest = 24.0 + if count.is_some() { 7.0 + cg.size().x } else { 0.0 } + if badge { 24.0 } else { 0.0 };
    let g = super::git_view::fit(ui, name, if on { semibold(13.0) } else { egui::FontId::proportional(13.0) }, *TEXT, max_w - rest);
    let w = rest + g.size().x;
    (g, cg, w)
}

/// A board's chip in the pane's header, neutral: the open one is lit, only the badge has a colour. No name = the "+" at the end.
fn head_chip(ui: &mut egui::Ui, name: &str, count: Option<(usize, usize)>, on: bool, badge: Option<(usize, Color32)>, max_w: f32) -> egui::Response {
    let (g, cg, w) = head_chip_parts(ui, name, count, on, badge.is_some(), max_w);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(if name.is_empty() { 30.0 } else { w }, 30.0), Sense::click());
    let (p, hov, y) = (ui.painter(), resp.hovered(), rect.center().y);
    if on || hov { p.rect_filled(rect, 8.0, white(if on { 0.12 } else { 0.05 })); }
    let col = if on || hov { *TEXT } else { *DIM };
    if name.is_empty() {
        let (c, s) = (rect.center(), Stroke::new(1.5, col));
        p.line_segment([egui::pos2(c.x - 4.5, c.y), egui::pos2(c.x + 4.5, c.y)], s);
        p.line_segment([egui::pos2(c.x, c.y - 4.5), egui::pos2(c.x, c.y + 4.5)], s);
    }
    let (x, cw) = (rect.left() + 12.0, cg.size().x);
    let cx = x + g.size().x + 7.0;
    p.galley_with_override_text_color(egui::pos2(x, y - g.size().y / 2.0), g, col);
    p.galley(egui::pos2(cx, y - cg.size().y / 2.0), cg, *DIM);
    if let Some((n, c)) = badge {
        let r = egui::Rect::from_min_size(egui::pos2(cx + cw + 7.0, y - 8.5), Vec2::splat(17.0));
        p.rect_filled(r, 8.5, c);
        p.text(r.center(), egui::Align2::CENTER_CENTER, n.min(99).to_string(), bold(10.5), Color32::from_rgb(0x14, 0x10, 0x06));
    }
    if hov { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    resp
}

/// Under this inner width the board is always lists (`Ui::list_view`), also with the map picked.
const LISTS_W: f32 = 690.0;

/// The lists' rows in the order they are drawn, as indexes into `b.steps` (empty lists left out), and how many finished steps are folded
/// away. The fold is the map's (`map_steps`): unless `shown`, a finished step has a row only when it is `keep`, the one the user clicked.
/// `only` = the steps of the picked plan.
fn list_rows(b: &crate::board::Board, only: &dyn Fn(u32) -> bool, sect: &dyn Fn(u32) -> Sect, shown: bool, keep: Option<u32>) -> (Vec<(Sect, Vec<usize>)>, usize) {
    let of = |which: Sect| (0..b.steps.len()).filter(|i| only(b.steps[*i].id) && sect(b.steps[*i].id) == which).collect::<Vec<_>>();
    let mut out: Vec<(Sect, Vec<usize>)> = [Sect::Turn, Sect::Start, Sect::Now, Sect::Next, Sect::Later, Sect::Ok, Sect::Done].map(|w| (w, of(w))).into();
    let done = &mut out[6].1;
    let all = done.len();
    done.retain(|i| shown || keep == Some(b.steps[*i].id));
    let hidden = all - done.len();
    out.retain(|g| !g.1.is_empty());
    (out, hidden)
}

/// A step's hover text on the map and in the lists: number, name, place in its feature, tokens and what it waits on.
fn step_tip(b: &crate::board::Board, st: &crate::board::Step, ts: crate::board::TaskState, spent: u64) -> String {
    let mut tip = format!("{}. {}", b.step_ref(st.id), st.title);
    if let Some(f) = feature_line(b, st.id) { tip += &format!("\n{f}"); }
    if spent > 0 { tip += &format!("\n{} tokens", crate::util::fmt_tokens(spent)); }
    if ts == crate::board::TaskState::Waiting { tip += &format!("\n{}", wait_note(b, st.id)); }
    tip
}

/// A step's button at the right end of `rect` (a row, or an item of "Your turn"): its left edge and whether it was clicked.
fn end_button(ui: &mut egui::Ui, rect: egui::Rect, salt: egui::Id, (label, look, act, tip): StepAct, writable: bool) -> (f32, bool) {
    let on = writable || matches!(act, BoardAct::Open);
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(salt.with("btn")).layout(Layout::right_to_left(Align::Center)));
    let r = c.add_enabled_ui(on, |ui| button(ui, label, look, true)).inner.on_hover_text(if on { tip } else { "Fix the board file first" });
    (r.rect.left(), r.clicked())
}

/// A step's button: its text, look, what it does and its hover text.
type StepAct = (&'static str, Btn, BoardAct, &'static str);
/// What a button on a board step does.
#[derive(Clone, Copy)]
pub(super) enum BoardAct { Open, Start, Retry, Resolve, Delete, Fix, Rerun, Stop, Anyway, Set(crate::board::Status) }

#[cfg(test)]
mod tests {
    #[test]
    fn header_chips_are_whole_or_left_out() {
        use super::whole_chips;
        assert_eq!(whole_chips(&[132.0, 80.0], Some(0), 216.0, 4.0), [true, true]);
        assert_eq!(whole_chips(&[132.0, 80.0], Some(0), 215.0, 4.0), [true, false]);
        // the open one has its place whatever comes before it; a shorter one takes the room a long one leaves
        assert_eq!(whole_chips(&[100.0, 90.0, 40.0], Some(1), 140.0, 4.0), [false, true, true]);
        assert_eq!(whole_chips(&[200.0], Some(0), 60.0, 4.0), [true]);
        assert_eq!(whole_chips(&[50.0, 50.0], None, 60.0, 4.0), [true, false]);
        assert!(whole_chips(&[], None, 60.0, 4.0).is_empty());
    }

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

    /// A board and its steps' states, no chats: [x] done, [~] running, [ ] ready or waiting.
    fn board(text: &str, today: u32) -> (crate::board::Board, std::collections::HashMap<u32, crate::board::TaskState>) {
        let b = crate::board::parse(text);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        let st = b.tasks_on(|_| None, today).into_iter().map(|(id, t)| (id, t.state)).collect();
        (b, st)
    }
    const FOLD: u32 = crate::board_metro::FOLD;

    #[test]
    fn done_steps_fold_into_one_station() {
        let (b, st) = board("# Stage 1: A\n## [x] 1. a\nFiles: none\nArea: X\n## [x] 2. b\nNeeds: 1\nFiles: none\nArea: X\n## [~] 3. c\nNeeds: 1, 2\nFiles: none\nArea: X\n## [ ] 4. d\nNeeds: 3\nFiles: none\nArea: X\n## [ ] 5. e\nNeeds: 4\nFiles: none\nArea: X\n## [ ] 6. f\nNeeds: 2\nFiles: none\nArea: X\n", 20261221);
        let p = super::parts_of(&b, &|id| st[&id], 20261221);
        let part = |id: u32| p.part[&id];
        // 4 waits only on a running step: next. 5 waits on a step that hasn't started: later. 6 is ready.
        assert_eq!([part(1), part(2), part(3), part(4), part(5), part(6)], [0, 0, 1, 2, 3, 2]);
        // Two folded needs are one line; a ready step gets none.
        assert_eq!(super::map_steps(&b, &|_| true, &p.part, false, None), vec![(FOLD, vec![]), (3, vec![FOLD]), (4, vec![3]), (5, vec![4]), (6, vec![])]);
        // A clicked finished step stays, behind the station.
        assert_eq!(super::map_steps(&b, &|_| true, &p.part, false, Some(2)), vec![(FOLD, vec![]), (2, vec![FOLD]), (3, vec![2]), (4, vec![3]), (5, vec![4]), (6, vec![2])]);
        assert_eq!(super::map_steps(&b, &|_| true, &p.part, true, None).len(), 6);
        assert!(super::map_steps(&b, &|_| true, &p.part, true, None).iter().all(|s| s.0 != FOLD));
    }

    /// A step finished before one it needs (started anyway, or ticked off by hand) stays under "Done": that caption holds "Hide".
    #[test]
    fn a_done_step_that_needs_an_open_one_stays_in_done() {
        let (b, st) = board("# Stage 1: A\n## [~] 1. a\nFiles: none\nArea: X\n## [x] 2. b\nNeeds: 1\nFiles: none\nArea: X\n## [ ] 3. c\nNeeds: 2\nFiles: none\nArea: X\n", 20261221);
        let p = super::parts_of(&b, &|id| st[&id], 20261221);
        for (shown, keep) in [(true, None), (false, Some(2))] {
            let steps = super::map_steps(&b, &|_| true, &p.part, shown, keep);
            let m = crate::board_metro::build_fit(&steps, &|id| p.part.get(&id).copied().unwrap_or(0), 900.0);
            assert_eq!(m.parts.iter().map(|x| x.0).collect::<Vec<_>>(), [0, 1, 2]);
            assert_eq!(m.node(2).unwrap().col, 0);
        }
    }

    #[test]
    fn a_finished_board_is_only_the_fold_station() {
        let (b, st) = board("## [x] 1. a\nArea: X\n## [x] 2. b\nArea: X\n", 20261221);
        let p = super::parts_of(&b, &|id| st[&id], 20261221);
        let steps = super::map_steps(&b, &|_| true, &p.part, false, None);
        assert_eq!(steps, vec![(FOLD, vec![])]);
        let m = crate::board_metro::build_fit(&steps, &|id| p.part.get(&id).copied().unwrap_or(0), 900.0);
        assert_eq!((m.nodes.len(), m.nodes[0].id, m.edges.len(), m.parts.len()), (1, FOLD, 0, 1));
    }

    #[test]
    fn wait_words_name_fewer_steps_until_they_fit() {
        let (b, st) = board("# Feature 1: A\n# Stage 1: A\n## [~] 1. a\nFiles: src/a.rs\nArea: X\n## [~] 2. b\nFiles: none\nArea: X\n## [~] 3. c\nFiles: none\nArea: X\n## [ ] 4. d\nNeeds: 1, 2, 3\nFiles: none\nArea: X\n## [ ] 5. e\nFiles: src/a.rs\nArea: X\n## [ ] 6. f\nNot-before: 2099-06-01\nFiles: none\nArea: X\n", 20990101);
        let p = super::parts_of(&b, &|id| st[&id], 20261221);
        let w = |id: u32, max: usize| super::wait_words(&b, id, &p.waits[&id], 20990101, &|t| t.len() <= max);
        assert_eq!([w(1004, 99), w(1004, 21), w(1004, 3)], ["waits for 1.1, 1.2, 1.3", "waits for 1.1, 1.2 +1", "waits for 1.1 +2"]);
        // 5 only waits for a file, 6 only for a date: both are "next".
        assert_eq!((w(1005, 99), w(1006, 99)), ("waits for 1.1".to_string(), "starts Jun 1".to_string()));
        assert_eq!((p.part[&1005], p.part[&1006]), (2, 2));
    }

    #[test]
    fn every_step_is_in_one_list() {
        use {super::{section, Sect as S}, crate::board::TaskState as T};
        assert_eq!([T::NeedsYou, T::Failed, T::Check, T::Paused].map(|t| section(t, false, false, false, 1)), [S::Turn; 4]);
        assert_eq!((section(T::Check, true, false, false, 1), section(T::Running, false, false, false, 1)), (S::Now, S::Now));
        assert_eq!((section(T::Ready, false, true, false, 2), section(T::Ready, false, false, false, 2)), (S::Start, S::Next));
        assert_eq!((section(T::Waiting, false, false, false, 2), section(T::Waiting, false, false, false, 3), section(T::Done, false, true, false, 0)), (S::Next, S::Later, S::Done));
        // Held for the user's word: its own list, also once its chat runs it is just "now".
        assert_eq!((section(T::Waiting, false, false, true, 3), section(T::Running, false, false, true, 1)), (S::Ok, S::Now));
    }

    #[test]
    fn a_picked_plan_shows_only_its_steps() {
        use super::{feature_tabs, list_rows, section, Sect as S};
        let (b, st) = board("# Feature 1: A\n# Stage 1: A\n## [x] 1. a\nFiles: none\nArea: X\n# Feature 2: B\n# Stage 1: A\n## [x] 1. a\nFiles: none\nArea: X\n## [~] 2. b\nNeeds: 1.1\nFiles: none\nArea: X\n# Feature 3: C\n# Stage 1: A\n## [ ] 1. a\nNeeds: 2.2\nFiles: none\nArea: X\n## [ ] 2. b\nNot-before: 2099-01-01\nFiles: none\nArea: X\n", 20261221);
        let nums = |pick| feature_tabs(&b, pick).iter().map(|f| f.num).collect::<Vec<_>>();
        // The finished plan has a tab only while it is the picked one.
        assert_eq!((nums(None), nums(Some(1))), (vec![2, 3], vec![1, 2, 3]));
        let p = super::parts_of(&b, &|id| st[&id], 20261221);
        let sect = |id: u32| section(st[&id], false, false, b.needs_ok(id, 20261221), p.part[&id]);
        assert_eq!(list_rows(&b, &|id| id / 1000 == 3, &sect, false, None), (vec![(S::Next, vec![3]), (S::Ok, vec![4])], 0));
        assert_eq!(list_rows(&b, &|id| id / 1000 == 2, &sect, false, None), (vec![(S::Now, vec![2])], 1));
        // On the map a need from another plan leaves with its step.
        assert_eq!(super::map_steps(&b, &|id| id / 1000 == 3, &p.part, false, None), vec![(3001, vec![]), (3002, vec![])]);
        // One plan and nothing else open: no tabs.
        let one = crate::board::parse("## [x] 1. a\nArea: X\n# Feature 1: A\n# Stage 1: A\n## [ ] 1. a\nFiles: none\nArea: X\n");
        assert!(feature_tabs(&one, None).is_empty());
    }

    #[test]
    fn list_rows_fold_the_finished_steps_like_the_map() {
        use super::{list_rows, section, Sect as S};
        let rows = |text: &str, shown: bool, keep: Option<u32>| {
            let (b, st) = board(text, 20261221);
            let p = super::parts_of(&b, &|id| st[&id], 20261221);
            list_rows(&b, &|_| true, &|id| section(st[&id], false, true, false, p.part[&id]), shown, keep)
        };
        let t = "# Stage 1: A\n## [x] 1. a\nFiles: none\nArea: X\n## [x] 2. b\nFiles: none\nArea: X\n## [~] 3. c\nFiles: none\nArea: X\n## [ ] 4. d\nNeeds: 3\nFiles: none\nArea: X\n## [ ] 5. e\nNeeds: 4\nFiles: none\nArea: X\n## [ ] 6. f\nNeeds: 2\nFiles: none\nArea: X\n";
        let open = vec![(S::Start, vec![5]), (S::Now, vec![2]), (S::Next, vec![3]), (S::Later, vec![4])];
        assert_eq!(rows(t, false, None), (open.clone(), 2));
        // A clicked finished step keeps its row; a clicked open one changes nothing.
        assert_eq!(rows(t, false, Some(2)), ([open.clone(), vec![(S::Done, vec![1])]].concat(), 1));
        assert_eq!(rows(t, false, Some(3)), (open.clone(), 2));
        assert_eq!(rows(t, true, None), ([open, vec![(S::Done, vec![0, 1])]].concat(), 0));
        // A finished board is only the "N done" row.
        assert_eq!(rows("## [x] 1. a\nArea: X\n## [x] 2. b\nArea: X\n", false, None), (vec![], 2));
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

