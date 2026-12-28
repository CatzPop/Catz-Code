// Dev board: the steps as four columns, Done / Working / Next up / Future; the ones without room fold to a strip. Design 2 in
// mockups/board-kanban.html.
use super::*;
use super::board_nav::wrapped;
use super::board_view::{end_button, held_words, mins, row_words, state_say, step_tip, unverified, BoardAct, Parts, Sect, StepAct};
use crate::board::{Board, Status, TaskState};

pub(super) const COLS: [&str; 4] = ["Done", "Working", "Next up", "Future"];
const DONE: usize = 0;
const WORKING: usize = 1;
const NEXT: usize = 2;
/// A folded column, the space between columns, and the least width of an open one while a second is open.
const STRIP: f32 = 58.0;
const GAP: f32 = 7.0;
const OPEN_MIN: f32 = 400.0;

/// The column a list belongs to.
fn col_of(s: Sect) -> usize { match s { Sect::Done => DONE, Sect::Turn | Sect::Now => WORKING, Sect::Start | Sect::Next => NEXT, Sect::Later | Sect::Ok => 3 } }

/// The steps of each column as (list, index into `b.steps`): what needs a click first, then in board order; the newest finished step on top.
pub(super) fn columns(b: &Board, only: &dyn Fn(u32) -> bool, sect: &dyn Fn(u32) -> Sect) -> [Vec<(Sect, usize)>; 4] {
    let mut out: [Vec<(Sect, usize)>; 4] = Default::default();
    for which in [Sect::Turn, Sect::Now, Sect::Start, Sect::Next, Sect::Later, Sect::Ok, Sect::Done] {
        out[col_of(which)].extend((0..b.steps.len()).filter(|i| only(b.steps[*i].id) && sect(b.steps[*i].id) == which).map(|i| (which, i)));
    }
    out[DONE].reverse();
    out
}

/// How many columns can be open at width `w`.
fn room(w: f32) -> usize { (2..=4).rev().find(|n| { let n = *n as f32; (w - (4.0 - n) * (STRIP + GAP) - (n - 1.0) * GAP) / n >= OPEN_MIN }).unwrap_or(1) }

/// Which columns are open: the one the user clicked (also when it is empty), then the ones that hold something, what goes on now first.
fn open_cols(counts: [usize; 4], picked: Option<usize>, room: usize) -> [bool; 4] {
    let mut out = [false; 4];
    let full = [WORKING, NEXT, 3, DONE].into_iter().filter(|c| counts[*c] > 0 && picked != Some(*c));
    for c in picked.into_iter().chain(full).take(room) { out[c] = true; }
    if out == [false; 4] { out[WORKING] = true; }
    out
}

/// What dropping a step's card on column `to` does, and the words for it; None = nothing (what a step waits for decides between
/// "Next up" and "Future", not the user's hand).
fn drop_act(from: Sect, acts: &[StepAct], to: usize) -> Option<(BoardAct, &'static str)> {
    match (col_of(from), to) {
        (DONE, NEXT) => Some((BoardAct::Set(Status::Todo), "Drop to put it back to do")),
        (NEXT | 3, WORKING) => acts.iter().find(|a| matches!(a.2, BoardAct::Start)).map(|a| (a.2, "Drop to start it")),
        (WORKING..=3, DONE) => Some((BoardAct::Set(Status::Done), "Drop to tick it off")),
        _ => None,
    }
}

/// "2 need you", "3 working", "4 next", "1 needs your OK": what goes on, for the line above the columns. `chats` = the cards that are no steps.
pub(super) fn summary(cols: &[Vec<(Sect, usize)>; 4], chats: &[&SessionView]) -> Vec<(String, Color32)> {
    let need = chats.iter().filter(|s| chat_needs(s)).count();
    let you = cols[WORKING].iter().filter(|x| x.0 == Sect::Turn).count() + need;
    let busy = cols[WORKING].len() + chats.len() - you;
    let mut out = vec![];
    if you > 0 { out.push((format!("{you} need{} you", if you == 1 { "s" } else { "" }), YOU)); }
    if busy > 0 { out.push((format!("{busy} working"), BUSY)); }
    if !cols[NEXT].is_empty() { out.push((format!("{} next", cols[NEXT].len()), *TEXT)); }
    let ok = cols[3].iter().filter(|x| x.0 == Sect::Ok).count();
    if ok > 0 { out.push((format!("{ok} need{} your OK", if ok == 1 { "s" } else { "" }), *TEXT)); }
    let all: usize = cols.iter().map(Vec::len).sum();
    if all > 0 { out.push((format!("{} of {all} done", cols[DONE].len()), *DIM)); }
    out
}

/// How long a chat has been going: "6 min", "2 h 5 min".
fn since(secs: f64) -> String { if secs < 3600.0 { mins(secs) } else { let m = (secs / 60.0) as u64; format!("{} h {} min", m / 60, m % 60) } }

/// A step's card in the air.
#[derive(Clone)]
struct Held { path: String, id: u32, from: Sect }

impl Ui {
    /// The columns, `h` high together with the clicked step's card, which opens under them over the whole width (its ✕ or a second click
    /// on the step closes it). A click on a folded column opens it, in place of the one that was open. A card can be dragged (`drop_act`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn kanban_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, b: &Board, with_plan: bool, cols: &[Vec<(Sect, usize)>; 4], chats: &[&SessionView], state: &dyn Fn(u32) -> TaskState, info: &dyn Fn(u32, TaskState) -> (String, Color32, Vec<StepAct>), parts: &Parts, lit_pick: Option<u32>, h: f32, hit: &mut Option<(u32, BoardAct)>) {
        use egui::{pos2, vec2, Rect};
        let writable = b.errors.is_empty();
        let w = ui.available_width();
        let pick_id = egui::Id::unique(("board_col", &p.path));
        let picked = ui.data(|d| d.get_temp::<usize>(pick_id));
        let open = open_cols([0, 1, 2, 3].map(|c| cols[c].len() + if c == WORKING { chats.len() } else { 0 }), picked, room(w));
        let n_open = open.iter().filter(|o| **o).count() as f32;
        let open_w = (w - (4.0 - n_open) * STRIP - 3.0 * GAP) / n_open;
        // The step's card takes what it needs (measured the frame before), at most a bit over half.
        let step = lit_pick.and_then(|id| b.step(id));
        let sheet_id = egui::Id::unique(("board_sheet_h", &p.path, lit_pick));
        let sheet_h = step.map_or(0.0, |_| ui.data(|d| d.get_temp::<f32>(sheet_id)).unwrap_or(260.0).clamp(90.0, (h * 0.58).max(180.0)));
        let cols_h = (h - if step.is_some() { sheet_h + 8.0 } else { 0.0 }).max(170.0);
        let (area, _) = ui.allocate_exact_size(vec2(w, cols_h), Sense::hover());
        let held = egui::DragAndDrop::payload::<Held>(ui.ctx()).filter(|d| d.path == p.path && writable);
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let mut words = "";
        let mut x = area.left();
        for c in 0..4 {
            let rect = Rect::from_min_size(pos2(x, area.top()), vec2(if open[c] { open_w } else { STRIP }, cols_h));
            x = rect.right() + GAP;
            ui.painter().rect(rect, 11.0, white(0.028), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
            let mine: &[&SessionView] = if c == WORKING { chats } else { &[] };
            if open[c] {
                self.kanban_col(ui, snap, p, b, with_plan, c, &cols[c], mine, rect, state, info, parts, lit_pick, hit);
            } else if strip(ui, &p.path, c, &cols[c], mine, rect, &|ix| { let id = b.steps[ix].id; card_col(state(id), c, pending(snap, p, state(id), id)) }) {
                ui.data_mut(|d| d.insert_temp(pick_id, c));
            }
            if let Some((d, (act, say))) = held.as_ref().and_then(|d| Some((d, drop_act(d.from, &info(d.id, state(d.id)).2, c)?))) {
                let over = pointer.is_some_and(|q| rect.contains(q));
                ui.painter().rect_stroke(rect, 11.0, Stroke::new(if over { 2.0 } else { 1.0 }, white(if over { 0.75 } else { 0.3 })), egui::StrokeKind::Inside);
                if over {
                    words = say;
                    if ui.input(|i| i.pointer.any_released()) { *hit = Some((d.id, act)); egui::DragAndDrop::clear_payload(ui.ctx()); }
                }
            }
        }
        // The card in the air: its name and what letting go does.
        if let (Some(d), Some(q)) = (&held, pointer) {
            let layer = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("board_drag")));
            let g = wrapped(ui, b.step(d.id).map_or("", |s| s.title.as_str()), semibold(14.0), *TEXT, 230.0, 2);
            let r = Rect::from_min_size(q + vec2(10.0, 8.0), vec2(250.0, g.size().y + 34.0));
            layer.rect(r, 8.0, *PANEL3, Stroke::new(1.0, white(0.3)), egui::StrokeKind::Inside);
            let th = g.size().y;
            layer.galley(r.min + vec2(10.0, 7.0), g, *TEXT);
            layer.text(r.min + vec2(10.0, 11.0 + th), egui::Align2::LEFT_TOP, if words.is_empty() { "Drag it to a lit column" } else { words }, egui::FontId::proportional(12.5), *DIM);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let Some(st) = step else { return };
        ui.add_space(8.0 - ui.spacing().item_spacing.y);
        let (sheet, _) = ui.allocate_exact_size(vec2(w, sheet_h), Sense::hover());
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(sheet).id_salt(("board_sheet", &p.path, st.id)));
        let ts = state(st.id);
        let (note, note_col, acts) = info(st.id, ts);
        let out = egui::ScrollArea::vertical().id_salt("sheet").auto_shrink([false, true]).max_height(sheet_h).show(&mut c, |ui| {
            let x = ui.allocate_response(vec2(ui.available_width(), 26.0), Sense::hover()).rect;
            let r = ui.interact(Rect::from_min_max(pos2(x.right() - 34.0, x.top()), x.max), ui.scope_id().with("sheet_x"), Sense::click()).on_hover_text("Close this step");
            if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
            let (m, s) = (r.rect.center(), Stroke::new(1.5, if r.hovered() { *TEXT } else { *DIM }));
            for v in [vec2(4.0, 4.0), vec2(4.0, -4.0)] { ui.painter().line_segment([m - v, m + v], s); }
            let col = cols.iter().position(|c| c.iter().any(|y| b.steps[y.1].id == st.id));
            ui.painter().text(pos2(x.left() + 2.0, x.center().y), egui::Align2::LEFT_CENTER, col.map_or("", |c| COLS[c]), semibold(13.0), *DIM);
            if r.clicked() { self.board_pick.remove(&p.path); }
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(-8.0); // `board_detail` starts with a gap of its own
            ui.scope(|ui| { ui.spacing_mut().item_spacing.y = 6.0; self.board_detail(ui, snap, p, st, ts, &note, note_col, &acts, writable, hit); });
        });
        if (ui.data(|d| d.get_temp::<f32>(sheet_id)).unwrap_or(0.0) - out.content_size.y).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(sheet_id, out.content_size.y));
            ui.ctx().request_repaint();
        }
    }

    /// An open column: its name and count, then a card per step, and in "Working" one per chat at work without a step.
    #[allow(clippy::too_many_arguments)]
    fn kanban_col(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, b: &Board, with_plan: bool, c: usize, steps: &[(Sect, usize)], chats: &[&SessionView], rect: egui::Rect, state: &dyn Fn(u32) -> TaskState, info: &dyn Fn(u32, TaskState) -> (String, Color32, Vec<StepAct>), parts: &Parts, lit_pick: Option<u32>, hit: &mut Option<(u32, BoardAct)>) {
        use egui::{pos2, vec2};
        let y = rect.top() + 20.0;
        ui.painter().rect_filled(egui::Rect::from_center_size(pos2(rect.left() + 18.0, y), vec2(10.0, 10.0)), 3.0, col_color(c));
        ui.painter().text(pos2(rect.left() + 31.0, y), egui::Align2::LEFT_CENTER, COLS[c], bold(15.0), *TEXT);
        ui.painter().text(pos2(rect.right() - 14.0, y), egui::Align2::RIGHT_CENTER, (steps.len() + chats.len()).to_string(), semibold(14.0), *DIM);
        let list = egui::Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 38.0), pos2(rect.right() - 4.0, rect.bottom() - 4.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list).id_salt(("board_col", &p.path, c)));
        let (today, now, writable) = (crate::board::local_today(), now_ms(), b.errors.is_empty());
        egui::ScrollArea::vertical().id_salt("cards").auto_shrink([false, false]).max_height(list.height()).show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 7.0;
            let w = ui.available_width() - 4.0;
            let (need, rest): (Vec<&SessionView>, Vec<&SessionView>) = chats.iter().copied().partition(|s| chat_needs(s));
            for s in need { if chat_card(ui, snap, s, w) { self.select(Sel::Session(s.session_id.clone())); } }
            if steps.is_empty() && chats.is_empty() { ui.label(RichText::new(["Nothing finished yet", "No chat is working", "Nothing is waiting to start", "Nothing planned after this"][c]).size(13.0).color(DIM)); }
            for &(which, ix) in steps {
                let st = &b.steps[ix];
                // A file with a problem can have the same number twice: the second one gets an id of its own.
                let nth = b.steps[..ix].iter().filter(|s| s.id == st.id).count();
                let (ts, lit) = (state(st.id), lit_pick == Some(st.id));
                let task = snap.board_tasks.get(&p.path).and_then(|t| t.get(&st.id));
                let sid = task.and_then(|t| t.session.as_ref());
                let pend = pending(snap, p, ts, st.id);
                let act = info(st.id, ts).2.first().copied().filter(|a| matches!(which, Sect::Turn | Sect::Start) && a.1 != Btn::Ghost);
                let ng = ui.painter().layout_no_wrap(b.step_ref(st.id), egui::FontId::proportional(12.0), *DIM2);
                let btn_w = act.map_or(0.0, |a| ui.painter().layout_no_wrap(a.0.into(), semibold(12.5), *TEXT).size().x + 34.0);
                let text_w = w - 26.0 - btn_w.max(ng.size().x + 8.0);
                let quiet = c == DONE;
                let tg = wrapped(ui, &st.title, if quiet { egui::FontId::proportional(13.5) } else { semibold(14.5) }, *TEXT, text_w, 3);
                // Under the name: how it stands in its colour (a working chat: what it does and for how long), then its plan and what it waits for.
                let unv = unverified(snap, &p.path, st.id);
                let (mut say, say_col) = card_say(snap, p, st.id, which, ts, sid);
                if ts == TaskState::Running && !pend {
                    let sess = sid.and_then(|id| snap.sessions.iter().find(|s| s.session_id == *id));
                    let time = sess.filter(|s| s.started_at > 0.0 && now > s.started_at).map(|s| since((now - s.started_at) / 1000.0));
                    say = [Some(say).filter(|s| !s.is_empty()), time].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                }
                let mut job = egui::text::LayoutJob::default();
                let mut line = |t: &str, col: Color32| if !t.is_empty() { let nl = if job.is_empty() { "" } else { "\n" }; job.append(&format!("{nl}{t}"), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.5), color: col, ..Default::default() }); };
                line(&say, say_col);
                if !quiet { line(&row_words(b, st.id, ts, with_plan, held_words(&snap.board_auto, &p.path, st.id), parts, today), *DIM); }
                job.wrap = egui::text::TextWrapping { max_width: text_w.max(10.0), max_rows: 3, break_anywhere: false, overflow_character: Some('…') };
                let sg = (!job.is_empty()).then(|| ui.painter().layout_job(job));
                let text_h = tg.size().y + sg.as_ref().map_or(0.0, |g| g.size().y + 2.0);
                let (r, _) = ui.allocate_exact_size(vec2(w, (text_h + 16.0).max(if act.is_some() { 46.0 } else { 34.0 })), Sense::hover());
                if !ui.is_rect_visible(r) { continue; }
                let mut tip = step_tip(b, st, ts, snap.tokens.step_total(&p.path, st.id));
                if let Some(u) = unv { tip += &format!("\nUnverified: {u}"); }
                let salt = ui.scope_id().with(("board_card", &p.path, st.id, nth));
                let resp = ui.interact(r, salt, if writable { Sense::click_and_drag() } else { Sense::click() }).on_hover_text(tip);
                if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                if resp.clicked() { if lit { self.board_pick.remove(&p.path); } else { self.board_pick.insert(p.path.clone(), st.id); } }
                if resp.drag_started_by(egui::PointerButton::Primary) { egui::DragAndDrop::set_payload(ui.ctx(), Held { path: p.path.clone(), id: st.id, from: which }); }
                let edge = card_col(ts, c, pend);
                ui.painter().rect_filled(r, 8.0, edge);
                ui.painter().rect_filled(r.with_min_x(r.left() + 4.0), CornerRadius { nw: 5, sw: 5, ne: 8, se: 8 }, if lit || resp.hovered() { *PANEL3 } else { *PANEL2 });
                if lit { ui.painter().rect_stroke(r, 8.0, Stroke::new(1.0, white(0.45)), egui::StrokeKind::Inside); }
                let at = pos2(r.left() + 14.0, r.center().y - text_h / 2.0);
                if let Some(g) = sg { ui.painter().galley(at + vec2(0.0, tg.size().y + 2.0), g, *DIM); }
                ui.painter().galley(at, tg, if quiet { *DIM } else { *TEXT });
                match act {
                    Some(a) => if end_button(ui, r.with_max_x(r.right() - 9.0), salt, a, writable).1 { *hit = Some((st.id, a.2)); },
                    None => { ui.painter().galley(pos2(r.right() - 10.0 - ng.size().x, r.top() + 9.0), ng, *DIM2); }
                }
            }
            for s in rest { if chat_card(ui, snap, s, w) { self.select(Sel::Session(s.session_id.clone())); } }
        });
    }
}

/// A chat's card that has no step stands with what needs the user.
pub(super) fn chat_needs(s: &SessionView) -> bool { crate::home_layout::status_of(s) == crate::home_layout::Status::Need }

/// The line under the name of such a card, its colour and the card's edge, here and on the phone. (How long it has been going is added where it is drawn.)
pub(super) fn chat_say(snap: &Snapshot, s: &SessionView) -> (String, Color32, Color32) {
    use crate::home_layout::Status as S;
    let up = |t: String| { let mut c = t.chars(); cut(&c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect()), 80) };
    match crate::home_layout::status_of(s) {
        S::Need if s.level == Level::Failed => (cut(&s.label, 80), BAD, BAD),
        S::Need => { let w = s.wait.line(); (if w.is_empty() { "Needs you".into() } else { up(w) }, YOU, YOU) }
        S::Wait => (up(s.wait.line()), *DIM, BUSY),
        _ => (snap.last_action.get(&s.session_id).map(|a| cut(a, 60)).unwrap_or_default(), state_say(TaskState::Running, false, false, false).1, BUSY),
    }
}

/// The card of a chat at work that no step stands for (`backend::loose`). True = clicked: the chat opens.
pub(super) fn chat_card(ui: &mut egui::Ui, snap: &Snapshot, s: &SessionView, w: f32) -> bool {
    use egui::{pos2, vec2};
    let (say, col, edge) = chat_say(snap, s);
    let now = now_ms();
    let time = (crate::home_layout::status_of(s) == crate::home_layout::Status::Work && s.started_at > 0.0 && now > s.started_at).then(|| since((now - s.started_at) / 1000.0));
    let line = [Some(say).filter(|t| !t.is_empty()), time].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let tag = ui.painter().layout_no_wrap("chat".into(), egui::FontId::proportional(12.0), *DIM2);
    let text_w = w - 34.0 - tag.size().x;
    let tg = wrapped(ui, &s.name, semibold(14.5), *TEXT, text_w, 3);
    let sg = (!line.is_empty()).then(|| wrapped(ui, &line, egui::FontId::proportional(12.5), col, text_w, 2));
    let text_h = tg.size().y + sg.as_ref().map_or(0.0, |g| g.size().y + 2.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, (text_h + 16.0).max(34.0)), Sense::hover());
    if !ui.is_rect_visible(r) { return false; }
    let resp = ui.interact(r, ui.scope_id().with(("board_chat", &s.session_id)), Sense::click()).on_hover_text(format!("{}\nA chat that isn't a step of this board. It leaves the board when it is finished.\nClick to open it", s.name));
    if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    ui.painter().rect_filled(r, 8.0, edge);
    ui.painter().rect_filled(r.with_min_x(r.left() + 4.0), CornerRadius { nw: 5, sw: 5, ne: 8, se: 8 }, if resp.hovered() { *PANEL3 } else { *PANEL2 });
    let at = pos2(r.left() + 14.0, r.center().y - text_h / 2.0);
    if let Some(g) = sg { ui.painter().galley(at + vec2(0.0, tg.size().y + 2.0), g, *DIM); }
    ui.painter().galley(at, tg, *TEXT);
    ui.painter().galley(pos2(r.right() - 10.0 - tag.size().x, r.top() + 9.0), tag, *DIM2);
    resp.clicked()
}

/// The first line under a card's name and its colour, here and on the phone. A step that is being worked on says what its chat does (how
/// long it has been going is added where it is drawn: that changes every second).
pub(super) fn card_say(snap: &Snapshot, p: &Project, id: u32, which: Sect, ts: TaskState, chat: Option<&String>) -> (String, Color32) {
    let pend = pending(snap, p, ts, id);
    if which == Sect::Ok { return ("Needs your OK".into(), *TEXT); }
    if ts == TaskState::Done && unverified(snap, &p.path, id).is_some() { return ("Not verified".into(), YOU); }
    let (say, col) = state_say(ts, pend, merge_waits(snap, p, id), ts == TaskState::Check && chat.is_none());
    if ts == TaskState::Running && !pend { return (chat.and_then(|c| snap.last_action.get(c)).map(|a| cut(a, 60)).unwrap_or_default(), col); }
    (say.to_string(), col)
}

/// Step `id`, shown in the state `ts`, waits on the dashboard and not the user.
pub(super) fn pending(snap: &Snapshot, p: &Project, ts: TaskState, id: u32) -> bool { let (st, c) = step_check(snap, p, id); crate::board::waits_on_dashboard(ts, st, c) }
/// It passed, and its merge waits for git (`board::merge_waits`).
pub(super) fn merge_waits(snap: &Snapshot, p: &Project, id: u32) -> bool { let (st, c) = step_check(snap, p, id); crate::board::merge_waits(st, c) }
fn step_check<'a>(snap: &'a Snapshot, p: &Project, id: u32) -> (Option<&'a crate::board::Step>, Option<&'a crate::board::StepCheck>) {
    (snap.boards.get(&p.path).and_then(|b| b.step(id)), snap.board_auto.checks.get(&p.path).and_then(|c| c.get(&id)))
}

fn col_color(c: usize) -> Color32 { match c { DONE => OK, WORKING => BUSY, NEXT => *TEXT, _ => *DIM2 } }

/// The edge of a step's card and its bar on a folded column: red = failed, amber = waits for you, else the column's colour.
pub(super) fn card_col(ts: TaskState, c: usize, pending: bool) -> Color32 {
    if c != WORKING { return col_color(c); }
    match ts { _ if pending => BUSY, TaskState::Failed => BAD, TaskState::NeedsYou | TaskState::Paused | TaskState::Check => YOU, _ => BUSY }
}

/// A folded column: how many, its name down the side, a bar per step while there is room. True = clicked.
fn strip(ui: &mut egui::Ui, path: &str, c: usize, steps: &[(Sect, usize)], chats: &[&SessionView], rect: egui::Rect, bar: &dyn Fn(usize) -> Color32) -> bool {
    use egui::{pos2, vec2};
    let r = ui.interact(rect, ui.scope_id().with(("board_strip", path, c)), Sense::click()).on_hover_text(format!("{}: {} step{}{}\nClick to open", COLS[c], steps.len(), if steps.len() == 1 { "" } else { "s" }, match chats.len() { 0 => String::new(), 1 => ", 1 chat".into(), n => format!(", {n} chats") }));
    if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); ui.painter().rect_filled(rect, 11.0, white(0.05)); }
    let x = rect.center().x;
    ui.painter().text(pos2(x, rect.top() + 24.0), egui::Align2::CENTER_CENTER, (steps.len() + chats.len()).to_string(), bold(20.0), if steps.is_empty() && chats.is_empty() { *DIM2 } else { *TEXT });
    let g = ui.painter().layout_no_wrap(COLS[c].into(), semibold(14.5), *TEXT);
    let (gw, gh) = (g.size().x, g.size().y);
    // Turned a quarter: the text's own top left corner is the turning point, so it ends up at the top right.
    ui.painter().add(egui::epaint::TextShape::new(pos2(x + gh / 2.0, rect.top() + 44.0), g, *TEXT).with_angle(std::f32::consts::FRAC_PI_2));
    let mut y = rect.top() + 44.0 + gw + 12.0;
    for col in steps.iter().map(|s| bar(s.1)).chain(chats.iter().map(|s| if chat_needs(s) { if s.level == Level::Failed { BAD } else { YOU } } else { BUSY })) {
        if y + 8.0 > rect.bottom() - 10.0 { break; }
        ui.painter().rect_filled(egui::Rect::from_min_size(pos2(x - 13.0, y), vec2(26.0, 7.0)), 2.5, col);
        y += 11.0;
    }
    r.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_on_now_is_open_first() {
        // Beside a chat one column fits, in a wide pane two, on a very wide one all four.
        assert_eq!([room(540.0), room(1104.0), room(1300.0), room(1700.0)], [1, 2, 3, 4]);
        let o = |counts, pick, room| open_cols(counts, pick, room).iter().enumerate().filter(|x| *x.1).map(|x| x.0).collect::<Vec<_>>();
        assert_eq!((o([5, 2, 1, 9], None, 1), o([5, 2, 1, 9], None, 2)), (vec![1], vec![1, 2]));
        // Nothing runs: the first column that holds something, never an empty page.
        assert_eq!((o([63, 0, 0, 10], None, 1), o([63, 0, 0, 0], None, 1), o([0, 0, 0, 0], None, 2)), (vec![3], vec![0], vec![1]));
        // The user's click wins, also on an empty column; with room for two "Working" stays beside it.
        assert_eq!((o([5, 2, 1, 9], Some(3), 1), o([5, 2, 1, 9], Some(3), 2), o([5, 2, 0, 9], Some(2), 1)), (vec![3], vec![1, 3], vec![2]));
    }

    #[test]
    fn each_list_has_its_column() {
        let b = crate::board::parse("## [x] 1. a\nArea: X\n## [x] 2. b\nArea: X\n## [~] 3. c\nArea: X\n## [~] 4. d\nArea: X\n## [ ] 5. e\nArea: X\n## [ ] 6. f\nArea: X\n## [ ] 7. g\nArea: X\n");
        let sect = |id: u32| match id { 1 | 2 => Sect::Done, 3 => Sect::Now, 4 => Sect::Turn, 5 => Sect::Next, 6 => Sect::Later, _ => Sect::Ok };
        let c = columns(&b, &|_| true, &sect);
        // The newest finished step first; the one that waits for you above the one that runs.
        assert_eq!(c.each_ref().map(|c| c.iter().map(|x| b.steps[x.1].id).collect::<Vec<_>>()), [vec![2, 1], vec![4, 3], vec![5], vec![6, 7]]);
        assert_eq!(summary(&c, &[]).into_iter().map(|x| x.0).collect::<Vec<_>>(), ["1 needs you", "1 working", "1 next", "1 needs your OK", "2 of 7 done"]);
        assert_eq!(columns(&b, &|id| id == 6, &sect).map(|c| c.len()), [0, 0, 0, 1]);
        // Chats at work without a step count along; what each says and its edge.
        let mut snap = Snapshot::default();
        demo_phone_board(&mut snap, "board");
        let chat = |level, wait| SessionView { live: true, level, wait, label: "Limit hit".into(), ..snap.sessions[0].clone() };
        let (work, you, stopped, on) = (chat(Level::Busy, Wait::None), chat(Level::You, Wait::Reply("a yes".into())), chat(Level::Failed, Wait::None), chat(Level::Ready, Wait::On("the build".into())));
        assert_eq!(summary(&c, &[&work, &you, &on]).into_iter().map(|x| x.0).take(2).collect::<Vec<_>>(), ["2 need you", "3 working"]);
        let say = |s: &SessionView| { let (t, _, edge) = chat_say(&snap, s); (t, edge) };
        assert_eq!([say(&you), say(&stopped), say(&on)], [("Needs your reply · a yes".into(), YOU), ("Limit hit".into(), BAD), ("Waiting on the build".into(), BUSY)]);
        assert_eq!(say(&work).1, BUSY);
    }

    #[test]
    fn a_dropped_card_does_only_what_the_column_means() {
        let start: Vec<StepAct> = vec![("Start now anyway", Btn::Normal, BoardAct::Anyway, ""), ("Start", Btn::Normal, BoardAct::Start, "")];
        let d = |from, to| drop_act(from, &start, to).map(|a| a.0);
        assert_eq!([d(Sect::Next, 1), d(Sect::Ok, 1), d(Sect::Later, 1)], [Some(BoardAct::Start); 3]);
        assert_eq!([d(Sect::Now, 0), d(Sect::Turn, 0), d(Sect::Ok, 0)], [Some(BoardAct::Set(Status::Done)); 3]);
        assert_eq!(d(Sect::Done, 2), Some(BoardAct::Set(Status::Todo)));
        // Its own column, "Future", or back from "Working": nothing. A finished step is never started again by a drop.
        assert_eq!([d(Sect::Now, 1), d(Sect::Next, 3), d(Sect::Ok, 2), d(Sect::Now, 2), d(Sect::Done, 1), d(Sect::Done, 0)], [None; 6]);
    }

    #[test]
    fn how_long_a_chat_has_been_going() { assert_eq!([since(30.0), since(400.0), since(7500.0)], ["under a minute", "6 min", "2 h 5 min"]); }
}
