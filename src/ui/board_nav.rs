// Dev board: the list of projects and plans that drops down from the button on top of the board.
use super::*;
use crate::board::{Board, Status};

/// Where a click in the list goes.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Nav { Board(String), /** a plan of the open board; None = all of them */ Plan(Option<u32>) }

/// What a row shows at its right end.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum End { None, Left(usize), AllDone, /** steps that wait for the user */ You(usize), /** steps being worked on */ Busy(usize) }

/// The end of the row for the steps `only` picks: your turn, else running, else how many are left.
pub(super) fn end_of(snap: &Snapshot, path: &str, b: &Board, only: &dyn Fn(u32) -> bool) -> End {
    use crate::board::TaskState as T;
    let checks = snap.board_auto.checks.get(path);
    let (mut you, mut run) = (0, 0);
    for (id, x) in snap.board_tasks.get(path).into_iter().flatten().filter(|(id, _)| only(**id)) {
        let c = checks.and_then(|c| c.get(id));
        let ts = crate::board::shown_state(x, c);
        match ts {
            T::Running => run += 1,
            T::NeedsYou | T::Failed | T::Check if !crate::board::waits_on_dashboard(ts, b.step(*id), c) => you += 1,
            _ => {}
        }
    }
    let steps = || b.steps.iter().filter(|s| only(s.id));
    let left = steps().filter(|s| s.status != Status::Done).count();
    if you > 0 { End::You(you) } else if run > 0 { End::Busy(run) } else if left > 0 { End::Left(left) } else if steps().next().is_some() { End::AllDone } else { End::None }
}

/// The end of a project's row: its steps, and its chats at work that are no step's (`backend::loose`), also without a board.
pub(super) fn end_of_all(snap: &Snapshot, path: &str, b: Option<&Board>) -> End {
    let chats = crate::backend::loose(snap, path);
    let you = chats.iter().filter(|s| super::board_kanban::chat_needs(s)).count();
    let busy = chats.len() - you;
    match b.map_or(End::None, |b| end_of(snap, path, b, &|_| true)) { End::You(n) => End::You(n + you), _ if you > 0 => End::You(you), End::Busy(n) => End::Busy(n + busy), _ if busy > 0 => End::Busy(busy), e => e }
}

/// The plans in the list: the ones with work left, and the picked one. None when there would be nothing to choose between.
pub(super) fn feature_tabs(b: &Board, picked: Option<u32>) -> Vec<&crate::board::Feature> {
    let open = |s: &&crate::board::Step| s.status != Status::Done;
    let out: Vec<_> = b.features.iter().filter(|f| picked == Some(f.num) || b.steps.iter().filter(open).any(|s| b.feature_of(s.id).is_some_and(|x| x.num == f.num))).collect();
    let loose = b.steps.iter().filter(open).any(|s| b.feature_of(s.id).is_none());
    if out.len() + loose as usize >= 2 || picked.is_some() { out } else { vec![] }
}

pub(super) fn plan_name(f: &crate::board::Feature) -> String { if f.title.is_empty() { format!("Plan {}", f.num) } else { f.title.clone() } }

/// `t` wrapped at words into at most `rows` rows, the last one cut with "…".
pub(super) fn wrapped(ui: &egui::Ui, t: &str, font: egui::FontId, col: Color32, w: f32, rows: usize) -> Arc<egui::Galley> {
    let mut j = egui::text::LayoutJob::single_section(t.to_string(), egui::TextFormat { font_id: font, color: col, ..Default::default() });
    j.wrap = egui::text::TextWrapping { max_width: w.max(10.0), max_rows: rows, break_anywhere: false, overflow_character: Some('…') };
    ui.fonts_mut(|f| f.layout_job(j))
}

/// One row of the list: the whole name (over more rows if it must), lit when it is what the board shows.
fn nav_row(ui: &mut egui::Ui, salt: impl std::hash::Hash + std::fmt::Debug, name: &str, indent: f32, on: bool, strong: bool, end: End) -> egui::Response {
    let (words, badge) = match end {
        End::None => (String::new(), None),
        End::Left(n) => (format!("{n} left"), None),
        End::AllDone => ("done".into(), None),
        End::You(n) => (String::new(), Some((n, YOU))),
        End::Busy(n) => (String::new(), Some((n, BUSY))),
    };
    let w = ui.available_width();
    let eg = ui.painter().layout_no_wrap(words, egui::FontId::proportional(12.5), *DIM2);
    let end_w = if badge.is_some() { 19.0 } else { eg.size().x };
    let size = if indent > 0.0 { 13.5 } else { 14.0 };
    let g = wrapped(ui, name, if on || strong { semibold(size) } else { egui::FontId::proportional(size) }, Color32::PLACEHOLDER, w - indent - 20.0 - end_w - 8.0, 3);
    let (full, _) = ui.allocate_exact_size(Vec2::new(w, (g.size().y + 12.0).max(34.0)), Sense::hover());
    let rect = full.with_min_x(full.left() + indent);
    let r = ui.interact(rect, ui.scope_id().with(("board_nav", salt)), Sense::click());
    let (p, y) = (ui.painter(), rect.center().y);
    if on || r.hovered() { p.rect_filled(rect, 8.0, white(if on { 0.12 } else { 0.05 })); }
    if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    p.galley(egui::pos2(rect.left() + 10.0, y - g.size().y / 2.0), g, if on || strong || r.hovered() { *TEXT } else { *DIM });
    let right = rect.right() - 10.0;
    if let Some((n, c)) = badge {
        let b = egui::Rect::from_center_size(egui::pos2(right - 9.5, y), Vec2::splat(19.0));
        p.rect_filled(b, 9.5, c);
        p.text(b.center(), egui::Align2::CENTER_CENTER, n.min(99).to_string(), bold(11.0), Color32::from_rgb(0x14, 0x10, 0x06));
    } else { p.galley(egui::pos2(right - eg.size().x, y - eg.size().y / 2.0), eg, *DIM2); }
    r
}

fn end_tip(end: End) -> &'static str {
    match end { End::You(_) => "\nYellow: steps and chats that wait for you", End::Busy(_) => "\nBlue: steps being worked on, and other chats at work", _ => "" }
}

impl Ui {
    /// The plan the user picked on this board (`Prefs::board_plans`); None = all of them, also once that plan is gone from the file.
    pub(super) fn board_plan_of(&self, path: &str, b: &Board) -> Option<u32> { self.prefs.board_plans.get(path).copied().filter(|n| b.features.iter().any(|f| f.num == *n)) }

    /// Every project: the boards that have steps (work left first, in project order), the open one with its plans under it, then the
    /// projects without steps and the closed boards.
    pub(super) fn board_nav(&mut self, ui: &mut egui::Ui, snap: &Snapshot, cur: &str) -> Option<Nav> {
        let mut go = None;
        ui.spacing_mut().item_spacing.y = 2.0;
        let closed = |me: &Self, p: &Project| me.prefs.closed_boards.contains(&p.path);
        let mut rows: Vec<(&Project, Option<&Arc<Board>>)> = snap.projects.iter().filter_map(|p| {
            let b = snap.boards.get(&p.path).filter(|_| !closed(self, p));
            (p.path == cur || b.is_some_and(|b| !b.steps.is_empty())).then_some((p, b))
        }).collect();
        rows.sort_by_key(|(_, b)| b.is_some_and(|b| !b.steps.is_empty() && b.done() >= b.steps.len()));
        for (p, b) in rows {
            let Some(b) = b else { nav_row(ui, &p.path, &p.name, 0.0, true, true, end_of_all(snap, &p.path, None)).on_hover_text(&p.path); continue };
            let (open, end) = (p.path == cur, end_of_all(snap, &p.path, Some(b)));
            let feat = self.board_plan_of(&p.path, b);
            let plans = if open { feature_tabs(b, feat) } else { vec![] };
            let tip = format!("{} of {} steps done{}\n{}", b.done(), b.steps.len(), end_tip(end), p.path);
            if nav_row(ui, &p.path, &p.name, 0.0, open && plans.is_empty(), open, end).on_hover_text(tip).clicked() { go = Some(if open { Nav::Plan(None) } else { Nav::Board(p.path.clone()) }); }
            if plans.is_empty() { continue; }
            let left = b.steps.len() - b.done();
            if nav_row(ui, (&p.path, 0u32), "All plans", 14.0, feat.is_none(), false, if left > 0 { End::Left(left) } else { End::AllDone }).on_hover_text("The steps of every plan on this board").clicked() { go = Some(Nav::Plan(None)); }
            for f in plans {
                let mine = |id: u32| b.feature_of(id).is_some_and(|x| x.num == f.num);
                let (name, end) = (plan_name(f), end_of(snap, &p.path, b, &mine));
                let (n, d) = b.steps.iter().filter(|s| mine(s.id)).fold((0, 0), |(n, d), s| (n + 1, d + (s.status == Status::Done) as usize));
                let tip = format!("Plan {}: {name}\n{d} of {n} steps done{}{}{}", f.num, end_tip(end), if f.note.trim().is_empty() { "" } else { "\n\n" }, f.note.trim());
                if nav_row(ui, (&p.path, f.num), &name, 14.0, feat == Some(f.num), false, end).on_hover_text(tip).clicked() { go = Some(Nav::Plan(Some(f.num))); }
            }
            ui.add_space(6.0);
        }
        let cap = |ui: &mut egui::Ui, t: &str| { ui.add_space(10.0); ui.horizontal(|ui| { ui.add_space(10.0); ui.label(RichText::new(t).size(12.0).color(DIM2)); }); };
        let without: Vec<&Project> = snap.projects.iter().filter(|p| p.path != cur && snap.boards.get(&p.path).is_none_or(|b| b.steps.is_empty() && !closed(self, p))).collect();
        let shut: Vec<&Project> = snap.projects.iter().filter(|p| snap.boards.contains_key(&p.path) && closed(self, p)).collect();
        if !without.is_empty() { cap(ui, "No steps yet"); }
        for p in without { if nav_row(ui, ("new", &p.path), &p.name, 0.0, false, false, end_of_all(snap, &p.path, None)).on_hover_text(format!("Plan a board for {}\n{}", p.name, p.path)).clicked() { go = Some(Nav::Board(p.path.clone())); } }
        if !shut.is_empty() { cap(ui, "Closed boards"); }
        for p in shut { if nav_row(ui, ("shut", &p.path), &p.name, 0.0, false, false, End::None).on_hover_text(format!("Open the board again\n{}", p.path)).clicked() {
            self.prefs.closed_boards.remove(&p.path); self.prefs.save();
            go = Some(Nav::Board(p.path.clone()));
        } }
        go
    }

    /// The button that says which project and plan are open; a click drops the list (`board_nav`) down.
    pub(super) fn board_picker(&mut self, ui: &mut egui::Ui, snap: &Snapshot, cur: &str, name: &str) -> Option<Nav> {
        let plan = snap.boards.get(cur).and_then(|b| { let n = self.board_plan_of(cur, b); if feature_tabs(b, n).is_empty() { None } else { Some(n.and_then(|n| b.features.iter().find(|f| f.num == n)).map_or_else(|| "All plans".into(), plan_name)) } });
        let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(560.0), 36.0), Sense::click());
        let r = r.on_hover_text("Go to another project or plan.\nOpening a chat brings its project's board up by itself.");
        if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
        let y = rect.center().y;
        ui.painter().rect(rect, 9.0, if r.hovered() { *PANEL3 } else { *PANEL2 }, Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
        let c = egui::pos2(rect.right() - 17.0, y);
        ui.painter().add(egui::Shape::line(vec![c + Vec2::new(-4.0, -2.0), c + Vec2::new(0.0, 2.5), c + Vec2::new(4.0, -2.0)], Stroke::new(1.5, *DIM)));
        let g = wrapped(ui, if name.is_empty() { "Pick a board" } else { name }, semibold(14.5), *TEXT, rect.width() * if plan.is_some() { 0.45 } else { 0.85 }, 1);
        let x = rect.left() + 12.0 + g.size().x;
        ui.painter().galley(egui::pos2(rect.left() + 12.0, y - g.size().y / 2.0), g, *TEXT);
        if let Some(t) = plan {
            ui.painter().text(egui::pos2(x + 8.0, y), egui::Align2::LEFT_CENTER, "›", egui::FontId::proportional(14.5), *DIM);
            let g = wrapped(ui, &t, egui::FontId::proportional(14.5), *TEXT, rect.right() - 32.0 - x - 22.0, 1);
            ui.painter().galley(egui::pos2(x + 22.0, y - g.size().y / 2.0), g, *TEXT);
        }
        let room = (ui.max_rect().bottom() - rect.bottom() - 24.0).max(160.0);
        let mut go = None;
        egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).width(rect.width() - 14.0).show(|ui| {
            // The menu's own area is only ~400 px high; the least height makes the list as long as the pane allows.
            egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| go = self.board_nav(ui, snap, cur));
            if go.is_some() { ui.close(); }
        });
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picked_plan_is_kept_in_the_prefs() {
        let mut p = Prefs::from_json(&json!({}));
        assert!(p.board_plans.is_empty());
        p.board_plans.insert(r"F:\Game".into(), 12);
        assert_eq!(Prefs::from_json(&p.to_json()).board_plans, p.board_plans);
        // A damaged value is left out, the others stay.
        assert_eq!(Prefs::from_json(&json!({ "boardPlans": { "a": 3, "b": "x", "c": -1 } })).board_plans, [("a".to_string(), 3)].into());
    }

    #[test]
    fn a_row_ends_with_what_matters_most() {
        use crate::board::{Task, TaskState as T};
        let b = crate::board::parse("# Feature 1: A\n# Stage 1: A\n## [x] 1. a\nFiles: none\nArea: X\n## [~] 2. b\nFiles: none\nArea: X\n## [ ] 3. c\nFiles: none\nArea: X\n# Feature 2: B\n# Stage 1: A\n## [~] 1. a\nFiles: none\nArea: X\n# Feature 3: C\n# Stage 1: A\n## [x] 1. a\nFiles: none\nArea: X\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        let mut snap = Snapshot::default();
        let end = |s: &Snapshot, n: u32| end_of(s, "p", &b, &|id| n == 0 || id / 1000 == n);
        // No states yet: what is left.
        assert_eq!([0, 1, 2, 3].map(|n| end(&snap, n)), [End::Left(3), End::Left(2), End::Left(1), End::AllDone]);
        let t = |state| Task { state, session: Some("s".into()) };
        snap.board_tasks.insert("p".into(), [(1001, t(T::Done)), (1002, t(T::Running)), (1003, t(T::Waiting)), (2001, t(T::NeedsYou)), (3001, t(T::Done))].into_iter().collect());
        // Your turn wins over running, for the plan it is in and for the whole board.
        assert_eq!([0, 1, 2, 3].map(|n| end(&snap, n)), [End::You(1), End::Busy(1), End::You(1), End::AllDone]);
        assert_eq!(end_of(&snap, "p", &b, &|_| false), End::None);
        // A project's row counts its chats that are no steps too, also when it has no board.
        let mut s = Snapshot::default();
        demo_phone_board(&mut s, "board");
        let (p, one) = (s.projects[0].path.clone(), s.sessions[1].clone());
        s.sessions = [Level::Busy, Level::Busy, Level::You].iter().enumerate().map(|(i, l)| SessionView { session_id: format!("c{i}"), cwd: p.clone(), live: true, level: *l, wait: Wait::None, ..one.clone() }).collect();
        s.board_tasks.clear();
        assert_eq!((end_of_all(&s, &p, Some(&b)), end_of_all(&s, &p, None)), (End::You(1), End::You(1)));
        s.sessions.pop();
        assert_eq!((end_of_all(&s, &p, Some(&b)), end_of_all(&s, &p, None)), (End::Busy(2), End::Busy(2)));
        s.board_tasks.insert(p.clone(), [(1002, t(T::Running))].into());
        assert_eq!(end_of_all(&s, &p, Some(&b)), End::Busy(3));
        s.sessions.clear(); s.board_tasks.clear();
        assert_eq!((end_of_all(&s, &p, Some(&b)), end_of_all(&s, &p, None)), (End::Left(3), End::None));
    }
}
