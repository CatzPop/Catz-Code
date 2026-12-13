// Home view (spec: mockups/redesign-7.html): the tree (`home_tree`) in the middle, the inspector (`home_inspector`) on the right.
// This file only composes them and turns `HomeAction`s into backend commands. Switched on by the ui-pref `uiMode: "home"`.
use crate::backend::{Backend, Snapshot};
use crate::home_layout::{self as hl, Ask, AskKind, HomeAction, HomeState, Mode, Status};
use crate::look::{self, Btn};
use crate::ui::{BG, TEXT};
use eframe::egui::{self, Color32, Margin, RichText};
use std::collections::HashMap;
use std::sync::Arc;

/// What the home view wants the classic UI to do (the home view itself has no new-chat form).
#[derive(Debug, PartialEq)]
pub enum Exit { NewChat(Option<String>), OpenChat(String), RenameProject(String, String), /** open (or close) the Git pane of this project */ OpenGit(String),
    /// A chat row's "open beside" button: the chat goes to the second pane.
    OpenBeside(String),
    /// The sidebar header's move button: the tree column one place left (-1) or right (+1).
    MoveCol(Col, i32) }

/// One of the three columns under the top bar: the sidebar tree or pane A (0) / B (1). Their order is the user's (`ui/panes.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Col { Tree, Pane(usize) }
fn c_id(c: Col) -> &'static str { match c { Col::Tree => "home_col_tree", Col::Pane(0) => "home_col_a", Col::Pane(_) => "home_col_b" } }

/// The sidebar's "A- [slider] A+" row: the size factor as a percentage from 100 to 180. True while it changes.
pub fn size_row(ui: &mut egui::Ui, scale: &mut f32) -> bool {
    let mut pct = (hl::Dims::clamp_scale(*scale) * 100.0).round();
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new("A").size(10.5).color(crate::ui::DIM));
        ui.spacing_mut().slider_width = (ui.available_width() - 62.0).clamp(40.0, 220.0);
        let r = ui.add(egui::Slider::new(&mut pct, hl::SCALE_MIN * 100.0..=hl::SCALE_MAX * 100.0).step_by(5.0).show_value(false)).on_hover_text("Size of the sidebar's text and rows");
        ui.label(RichText::new("A").size(16.0).color(crate::ui::DIM));
        ui.label(RichText::new(format!("{}%", pct as i32)).size(10.5).color(crate::ui::DIM));
        if r.changed() { *scale = pct / 100.0; changed = true; }
    });
    changed
}

/// The sidebar column's body: the tree in a scroll area, and (tree mode) the size row under it.
fn tree_body(ui: &mut egui::Ui, l: &hl::Layout, st: &mut HomeState, scale: &mut f32, acts: &mut Vec<HomeAction>, side: bool) {
    let foot = if side { 32.0 } else { 0.0 };
    let sa = if side { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
    sa.id_salt("home-tree").auto_shrink([false, false]).max_height((ui.available_height() - foot).max(40.0)).show(ui, |ui| { acts.extend(crate::home_tree::show(ui, l, st)); });
    if side { egui::Frame::new().inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| { size_row(ui, scale); }); }
}

/// What the app draws inside the home view: its part of the top bar, or a pane (chat, new chat, Dev board, Usage, terminal, Git)
/// with whether its column can move left / right, and the terminals (a terminal pane draws them).
pub enum Slot<'a> { Bar, Filters, Pane(usize, (bool, bool), &'a mut crate::ui::terminal_view::TermsUi) }

/// What a column header's buttons asked for: `mv` -1 / +1 = move the column left / right, `close` = ✕.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub struct Ctl { pub mv: i32, pub close: bool }

/// A column header's ‹ › (and ✕ for a pane) at the right end of its row; call inside a right-to-left layout.
/// `moves`: can the column move left / right (a button that can't is greyed, never hidden).
pub fn pane_ctl(ui: &mut egui::Ui, moves: (bool, bool), close: bool) -> Ctl {
    let mut o = Ctl::default();
    ui.spacing_mut().item_spacing.x = 2.0;
    if close && look::button(ui, "✕", Btn::Ghost, true).on_hover_text("Close (Esc)").clicked() { o.close = true; }
    if look::chevron_button(ui, 1, moves.1).on_hover_text("Move this column one place right").clicked() { o.mv = 1; }
    if look::chevron_button(ui, -1, moves.0).on_hover_text("Move this column one place left").clicked() { o.mv = -1; }
    o
}

#[derive(Default)]
pub struct HomeView {
    st: HomeState,
    /// `--shot --demo home*`: the fake data, built once.
    demo: Option<(String, Arc<Snapshot>, HashMap<String, Ask>)>,
    /// Chat panel width the user dragged out (None = automatic: the tree gets what it needs, the chat the rest).
    pub user_w: Option<f32>,
    /// Chat ids in the tree's drawing order (last frame): what J/K walk.
    pub order: Vec<String>,
    /// Sidebar size factor (`hl::SCALE_MIN..=SCALE_MAX`; the app sets it from ui-prefs `sideScale`, the sidebar's slider changes it) and the width the user dragged out (None = automatic).
    pub scale: f32,
    pub side_w: Option<f32>,
}
impl HomeView {
    pub fn state(&mut self) -> &mut HomeState { &mut self.st }
    pub fn selected(&self) -> Option<&str> { self.st.sel_chat.as_deref() }
}

/// Needs-you details: the chat's real pending request when it has one, else what the activity line says.
fn real_asks(b: &Backend, snap: &Snapshot) -> HashMap<String, Ask> {
    let mut out = HashMap::new();
    for s in snap.sessions.iter().filter(|s| hl::status_of(s) == Status::Need) {
        let mut ask = hl::derive_ask(s);
        if let Some(c) = b.chats.get(&s.session_id) {
            if let Some(p) = c.lock().unwrap().pending.first() {
                ask.request_id = Some(p.request_id.clone());
                if p.tool == "AskUserQuestion" { ask.kind = AskKind::Question; } else { ask.kind = AskKind::Permission; if !p.summary.is_empty() { ask.code = Some(p.summary.clone()); } }
            }
        }
        out.insert(s.session_id.clone(), ask);
    }
    out
}

fn first_request(b: &Backend, chat: &str) -> Option<String> { b.chats.get(chat).and_then(|c| c.lock().unwrap().pending.first().map(|p| p.request_id.clone())) }

fn run(b: &Backend, snap: &Snapshot, a: HomeAction) {
    use HomeAction::*;
    match a {
        Allow { chat, request_id } => { if let Some(r) = request_id.or_else(|| first_request(b, &chat)) { b.chat_answer(&chat, &r, true, false, None); } }
        Deny { chat, request_id } => { if let Some(r) = request_id.or_else(|| first_request(b, &chat)) { b.chat_answer(&chat, &r, false, false, None); } }
        Answer { chat, request_id, text } => { if let Some(r) = request_id.or_else(|| first_request(b, &chat)) { b.chat_answer(&chat, &r, false, false, Some(&text)); } }
        SendReply { chat, text } => { let cwd = snap.sessions.iter().find(|s| s.session_id == chat).map(|s| s.cwd.clone()); b.chat_send(Some(&chat), &text, vec![], cwd.as_deref(), None, None, vec![], &chat); }
        DeleteChat(id) => b.chat_delete(&id),
        CloseChat(id) => b.chat_close(&id),
        OpenFolder(path) => b.open_folder(&path),
        OpenUrl(u) => b.open_url(&u),
        RemoveProject(path) => b.remove_project(&path),
        MoveProject { path, dir } => b.move_project(&path, dir),
        MoveProjectBefore { path, before } => b.move_project_before(&path, before.as_deref()),
        AddLink { a, b: other } => b.link_add(&a, &other),
        RemoveLink { a, b: other } => b.link_remove(&a, &other),
        TopicAdd { project, path } => b.topic_add(&project, &path),
        TopicRename { project, path, name } => b.topic_rename(&project, &path, &name),
        TopicMove { project, path, parent } => b.topic_move(&project, &path, &parent),
        TopicDelete { project, path } => b.topic_delete(&project, &path),
        SetChatTopic { chat, project, path } => b.chat_set_topic(&chat, &project, &path),
        PlanAddPart { project, area, title } => b.plan_add_part(&project, &area, &title),
        PlanRemovePart { project, area, id } => b.plan_remove_part(&project, &area, id),
        PlanNextPart { project, area } => b.plan_next_part(&project, &area),
        ShowDiff { chat, out_of_scope } => b.request_diff(&chat, out_of_scope),
        // state-only ones were applied by the caller; NewChat is handled as an `Exit`
        SelectChat(_) | OpenChat(_) | OpenBeside(_) | SelectProject(_) | SelectArea { .. } | OpenPlan { .. } | SetTab(_) | SetMode(_) | SetCondensed(_) | ToggleArea(_) | ToggleFold(_) | EditArea { .. } | NewChat { .. } | RenameProject { .. } | SelectTerm(_) | OpenGit(_) => {}
        NewTerm { project } => b.term_open(&project),
        CloseTerm(id) => b.term_close(&id),
    }
}

/// Draw the whole window. `demo` is `--demo`: names starting with "home" swap in `home_demo` data and never touch the backend.
/// `shown`: the panes drawn this frame (none = the inspector takes the right side); `cols`: the columns left to right.
pub fn draw(ui: &mut egui::Ui, snap: &Arc<Snapshot>, v: &mut HomeView, b: &Backend, demo: Option<&str>, shown: [bool; 2], cols: [Col; 3], app: &mut dyn FnMut(&mut egui::Ui, Slot) -> Vec<HomeAction>) -> Option<Exit> {
    let now = crate::util::now_ms();
    let demo_home = demo.filter(|d| d.starts_with("home"));
    let (snap, asks): (Arc<Snapshot>, HashMap<String, Ask>) = match demo_home {
        Some(name) => {
            if v.demo.as_ref().is_none_or(|d| d.0 != name) { v.demo = crate::home_demo::demo_by_name(name).map(|(s, a)| (name.to_string(), Arc::new(s), a));
                if let Ok(t) = std::env::var("HOME_SHOT_TAB") { if let Some(t) = hl::Tab::ALL.into_iter().find(|x| x.label().eq_ignore_ascii_case(&t)) { v.st.tab = t; } } // shots of a non-default tab
                if let (Ok(t), Some((_, s, _))) = (std::env::var("HOME_SHOT_CHAT"), &v.demo) { if let Some(c) = s.sessions.iter().find(|c| c.name == t) { v.st.sel_chat = Some(c.session_id.clone()); } }
            }
            match &v.demo { Some((_, s, a)) => (s.clone(), a.clone()), None => (snap.clone(), real_asks(b, snap)) }
        }
        None => (snap.clone(), real_asks(b, snap)),
    };
    if demo_home.is_none() {
        // A chat's session id is remapped on init: follow it, else fix_selection would jump to another chat.
        let mut cur = v.st.sel_chat.clone();
        for _ in 0..4 {
            let Some(id) = cur.clone() else { break };
            if snap.sessions.iter().any(|s| s.session_id == id) { break; }
            let Some(n) = b.phone_remap.lock().unwrap().get(&id).cloned() else { break };
            cur = Some(n);
        }
        if cur != v.st.sel_chat && cur.as_ref().is_some_and(|id| snap.sessions.iter().any(|s| &s.session_id == id)) { v.st.sel_chat = cur; }
    }
    v.st.fix_selection(&snap);
    if demo_home.is_none() { if let Some((id, t)) = b.chat_diff.lock().unwrap().clone() { if v.st.diff.as_ref().is_some_and(|(c, _)| *c == id) { v.st.diff_text = t; } } }
    let full = ui.ctx().content_rect();
    ui.painter().rect_filled(full, 0.0, BG);
    let mut exit = None;
    let mut acts: Vec<HomeAction> = vec![];

    egui::Panel::top("home_bar").show_separator_line(false).frame(egui::Frame::new().fill(Color32::from_rgba_unmultiplied(14, 16, 22, 178)).inner_margin(Margin::symmetric(18, 8))).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Catz Code").size(16.0).strong().color(TEXT));
            ui.add_space(14.0);
            for (m, label) in [(Mode::Tree, "Tree"), (Mode::Status, "By status")] { if look::seg_item(ui, label, v.st.mode == m, None).clicked() { acts.push(HomeAction::SetMode(m)); } }
            ui.add_space(6.0);
            // The app's search box and All / Needs me / Working (chat density, hide closed and the project filter are in its ••• menu).
            app(ui, Slot::Filters);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if look::button(ui, "+ New chat", Btn::Primary, true).on_hover_text("Ctrl+N").clicked() { acts.push(HomeAction::NewChat { project: v.st.sel_project.clone() }); }
                // The app's part of the bar (menu, Usage, Dev board, slim meters), right of the filters.
                app(ui, Slot::Bar);
            });
        });
    });

    // Right side: the inspector when no pane is open, else the three columns (tree, pane A, pane B) in the user's order.
    // Tree mode: the sidebar is `dims.width` wide (automatic = `SIDE_W` times the size factor, or what the user dragged) and the panes share the rest of the window.
    // Status mode (three columns of chats): the panes' width is dragged by the user, else automatic: the columns keep what they need, the panes get the rest.
    let side = v.st.mode == Mode::Tree;
    let n = shown.iter().filter(|x| **x).count();
    let max_w = (full.width() - 320.0).max(300.0);
    let dims = hl::Dims::new(v.scale, v.side_w, full.width() * 0.5);
    let w = if side { (full.width() - dims.width).max(300.0) } else { v.user_w.unwrap_or_else(|| (full.width() - hl::tree_min_width(v.st.mode) - 30.0).max(0.0)).clamp(if n > 0 { 420.0 * n as f32 } else { 340.0_f32 }.min(max_w), max_w) };
    let mut l = hl::Layout::default();
    // The edge between the tree and the rest that the user drags (status mode).
    let mut drag_edge: Option<(f32, f32, bool)> = None; // (x, top, tree is left of it)
    let mut tree_rect = egui::Rect::NOTHING;
    let tree_frame = egui::Frame::new().inner_margin(if side { Margin::symmetric(0, 6) } else { Margin::symmetric(14, 10) });
    if n == 0 {
        let panel = egui::Panel::right("home_inspector").resizable(false).exact_size(w).show_separator_line(false)
        .frame(egui::Frame::new().fill(Color32::from_rgba_unmultiplied(9, 11, 15, 190)).inner_margin(Margin::same(0))).show(ui, |ui| {
            // The layout is built here (not in the centre) because the inspector needs it too and the centre's width is known: window minus this panel.
            let avail = (full.width() - w - 2.0).max(300.0);
            l = hl::build_dims(&snap, &asks, &v.st, avail, now, &dims);
            acts.extend(crate::home_inspector::show(ui, &snap, &asks, &mut v.st, &l, now));
        });
        drag_edge = Some((panel.response.rect.left(), panel.response.rect.top(), true));
        v.order = l.chat_order();
        tree_rect = egui::CentralPanel::default().frame(tree_frame).show(ui, |ui| { tree_body(ui, &l, &mut v.st, &mut v.scale, &mut acts, side); }).response.rect;
    } else {
        l = hl::build_dims(&snap, &asks, &v.st, (full.width() - w - 2.0).max(300.0), now, &dims);
        v.order = l.chat_order();
        let drawn: Vec<Col> = cols.iter().copied().filter(|c| match c { Col::Tree => true, Col::Pane(i) => shown[*i] }).collect();
        let can = |c: Col, dir: i32| drawn.iter().position(|x| *x == c).is_some_and(|p| { let q = p as i32 + dir; q >= 0 && (q as usize) < drawn.len() });
        let pane_frame = egui::Frame::new().fill(Color32::from_rgba_unmultiplied(9, 11, 15, 190)).stroke(egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 18))).inner_margin(Margin::same(0));
        let tree_w = (full.width() - w).max(0.0);
        for (k, c) in drawn.iter().copied().enumerate() {
            let moves = (can(c, -1), can(c, 1));
            let frame = if c == Col::Tree { tree_frame } else { pane_frame };
            let mut add = |ui: &mut egui::Ui| match c {
                Col::Tree => {
                    // The sidebar's header row: its move buttons (the panes carry theirs in their own first row).
                    let mut ctl = Ctl::default();
                    egui::Frame::new().inner_margin(Margin { left: if side { 12 } else { 0 }, right: if side { 6 } else { 0 }, top: 0, bottom: 2 }).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Projects").font(look::semibold(12.0)).color(crate::ui::DIM));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ctl = pane_ctl(ui, moves, false); });
                        });
                    });
                    if ctl.mv != 0 { exit = Some(Exit::MoveCol(Col::Tree, ctl.mv)); }
                    tree_body(ui, &l, &mut v.st, &mut v.scale, &mut acts, side);
                }
                Col::Pane(i) => acts.extend(app(ui, Slot::Pane(i, moves, &mut v.st.terms))),
            };
            // Each column is a panel from the left; the last one takes what is left. An id per column keeps two panes' widgets apart.
            let r = if k + 1 == drawn.len() { egui::CentralPanel::default().frame(frame).show(ui, |ui| { ui.push_id(c_id(c), |ui| add(ui)); }).response.rect }
                else { egui::Panel::left(c_id(c)).resizable(false).exact_size(if c == Col::Tree { tree_w } else { w / n as f32 }).show_separator_line(false).frame(frame).show(ui, |ui| { ui.push_id(c_id(c), |ui| add(ui)); }).response.rect };
            if c == Col::Tree { tree_rect = r; }
        }
        // Status mode: the tree's inner edge drags (only when the tree is the first or the last column).
        if drawn.first() == Some(&Col::Tree) { drag_edge = Some((tree_rect.right(), tree_rect.top(), true)); } else if drawn.last() == Some(&Col::Tree) { drag_edge = Some((tree_rect.left(), tree_rect.top(), false)); } else if side { drag_edge = Some((tree_rect.right(), tree_rect.top(), true)); }
    }
    // Tree mode: the sidebar's edge that faces the panes drags its width (200 px .. half the window); a double-click fits the widest row at the current size.
    // Not covered by a selftest (needs the pointer).
    if side { if let Some((x, top, tree_left)) = drag_edge {
        let strip = if tree_left { egui::Rect::from_min_max(egui::pos2(x - 1.0, top), egui::pos2(x + 5.0, full.bottom())) } else { egui::Rect::from_min_max(egui::pos2(x - 5.0, top), egui::pos2(x + 1.0, full.bottom())) };
        let h = ui.interact(strip, egui::Id::new("home_side_resize"), egui::Sense::click_and_drag());
        if h.hovered() || h.dragged() { ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal); ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(x - 1.0, strip.top()), egui::pos2(x + 1.0, full.bottom())), 0.0, Color32::from_rgba_unmultiplied(120, 170, 255, 120)); }
        if h.dragged() { if let Some(p) = h.interact_pointer_pos() { let nw = if tree_left { p.x - tree_rect.left() } else { tree_rect.right() - p.x }; v.side_w = Some(hl::Dims::new(v.scale, Some(nw), full.width() * 0.5).width); } }
        if h.double_clicked() {
            let measure = |t: &str, size: f32, bold: bool| ui.painter().layout_no_wrap(t.to_owned(), if bold { look::semibold(size) } else { egui::FontId::proportional(size) }, Color32::WHITE).size().x;
            v.side_w = Some(hl::Dims::new(v.scale, Some(hl::fit_width(&l, &measure)), full.width() * 0.5).width);
        }
    } }
    // Drag strip on that edge; double-click returns to automatic. (Not in tree mode: see above.)
    if let Some((x, top, tree_left)) = drag_edge.filter(|_| !side) {
        let strip = egui::Rect::from_min_max(egui::pos2(x - 3.0, top), egui::pos2(x + 4.0, full.bottom()));
        let h = ui.interact(strip, egui::Id::new("home_chat_resize"), egui::Sense::click_and_drag());
        if h.hovered() || h.dragged() { ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal); ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(x - 1.0, strip.top()), egui::pos2(x + 1.0, full.bottom())), 0.0, Color32::from_rgba_unmultiplied(120, 170, 255, 120)); }
        if h.dragged() { if let Some(p) = h.interact_pointer_pos() { v.user_w = Some((if tree_left { full.right() - p.x } else { p.x - full.left() }).clamp(340.0_f32.min(max_w), max_w)); } }
        if h.double_clicked() { v.user_w = None; }
    }

    area_dialog(ui.ctx(), &mut v.st, &mut acts);
    for a in acts {
        if let HomeAction::NewChat { project } = &a { exit = exit.or(Some(Exit::NewChat(project.clone()))); continue; }
        // With a pane open the inspector (and its Chat tab) is hidden: picking another chat opens it in the chat pane.
        if let (HomeAction::SelectChat(id), true) = (&a, n > 0) { exit = exit.or(Some(Exit::OpenChat(id.clone()))); }
        if let HomeAction::OpenBeside(id) = &a { exit = exit.or(Some(Exit::OpenBeside(id.clone()))); continue; }
        if let HomeAction::OpenGit(p) = &a { exit = exit.or(Some(Exit::OpenGit(p.clone()))); continue; }
        if let HomeAction::RenameProject { path, name } = &a { exit = exit.or(Some(Exit::RenameProject(path.clone(), name.clone()))); continue; }
        if let HomeAction::OpenChat(id) = &a { exit = exit.or(Some(Exit::OpenChat(id.clone()))); }
        if v.st.apply(&a) { continue; }
        if demo_home.is_none() { run(b, &snap, a); }
    }
    exit
}

/// The add / rename area box (a small centred window). Enter or OK sends `TopicAdd` / `TopicRename`; Esc or Cancel closes it.
fn area_dialog(ctx: &egui::Context, st: &mut HomeState, acts: &mut Vec<HomeAction>) {
    let Some(mut ed) = st.area_edit.take() else { return };
    let renaming = ed.path.is_some();
    let check = crate::topics::check_name(&ed.text);
    let (mut ok, mut cancel) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    egui::Window::new(if renaming { "Rename area" } else { "New area" }).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut ed.text).desired_width(240.0).hint_text("Area name"));
        if !r.has_focus() && !r.lost_focus() { r.request_focus(); }
        if r.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) { ok = true; }
        if let (Err(e), false) = (&check, ed.text.trim().is_empty()) { ui.label(RichText::new(e.as_str()).size(11.5).color(crate::ui::BAD)); }
        ui.horizontal(|ui| {
            if ui.add_enabled(check.is_ok(), egui::Button::new(if renaming { "Rename" } else { "Add" })).clicked() { ok = true; }
            if ui.button("Cancel").clicked() { cancel = true; }
        });
    });
    if cancel { return; }
    if ok {
        if let Ok(name) = check {
            acts.push(match &ed.path {
                Some(p) => HomeAction::TopicRename { project: ed.project.clone(), path: p.clone(), name },
                None => HomeAction::TopicAdd { project: ed.project.clone(), path: name },
            });
            return;
        }
    }
    st.area_edit = Some(ed);
}
