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
pub enum Exit { NewChat(Option<String>), OpenChat(String), RenameProject(String, String) }

/// What the app draws inside the home view: its part of the top bar, or the right panel (chat, new chat, Dev board, Usage).
pub enum Slot { Bar, Filters, Panel }

#[derive(Default)]
pub struct HomeView {
    st: HomeState,
    /// `--shot --demo home*`: the fake data, built once.
    demo: Option<(String, Arc<Snapshot>, HashMap<String, Ask>)>,
    /// Chat panel width the user dragged out (None = automatic: the tree gets what it needs, the chat the rest).
    pub user_w: Option<f32>,
    /// Chat ids in the tree's drawing order (last frame): what J/K walk.
    pub order: Vec<String>,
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
        // state-only ones were applied by the caller; NewChat is handled as an `Exit`
        SelectChat(_) | OpenChat(_) | SelectProject(_) | SelectArea { .. } | OpenPlan { .. } | SetTab(_) | SetMode(_) | SetCondensed(_) | ToggleArea(_) | ToggleFold(_) | EditArea { .. } | NewChat { .. } | RenameProject { .. } => {}
    }
}

/// Draw the whole window. `demo` is `--demo`: names starting with "home" swap in `home_demo` data and never touch the backend.
pub fn draw(ui: &mut egui::Ui, snap: &Arc<Snapshot>, v: &mut HomeView, b: &Backend, demo: Option<&str>, chat_w: Option<f32>, app: &mut dyn FnMut(&mut egui::Ui, Slot)) -> Option<Exit> {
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
            egui::ComboBox::from_id_salt("home_chat_density").selected_text(if v.st.condensed { "Chats: condensed" } else { "Chats: full" }).show_ui(ui, |ui| {
                if ui.selectable_label(!v.st.condensed, "Full").clicked() { acts.push(HomeAction::SetCondensed(false)); }
                if ui.selectable_label(v.st.condensed, "Condense all").clicked() { acts.push(HomeAction::SetCondensed(true)); }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if look::button(ui, "+ New chat", Btn::Primary, true).on_hover_text("Ctrl+N").clicked() { acts.push(HomeAction::NewChat { project: v.st.sel_project.clone() }); }
                // The app's part of the bar (menu, Dev board, Usage, meters), right of the counts.
                app(ui, Slot::Bar);
            });
        });
    });

    // Second bar row: search, All / Needs me / Working, hide closed, project.
    egui::Panel::top("home_filters").show_separator_line(false).frame(egui::Frame::new().fill(Color32::from_rgba_unmultiplied(14, 16, 22, 150)).inner_margin(Margin::symmetric(18, 5))).show(ui, |ui| {
        ui.horizontal(|ui| app(ui, Slot::Filters));
    });

    // Right panel width (chat and inspector share it): dragged by the user, else automatic: the tree keeps what it needs, the panel gets the rest.
    let max_w = (full.width() - 320.0).max(300.0);
    let w = v.user_w.unwrap_or_else(|| (full.width() - hl::tree_min_width(v.st.mode) - 30.0).max(0.0)).clamp(if chat_w.is_some() { 420.0_f32 } else { 340.0_f32 }.min(max_w), max_w);
    let mut l = hl::Layout::default();
    let panel_left: Option<egui::Rect>;
    // A chat panel (drawn by the app before this) takes the right side; the inspector gives way to it.
    if chat_w.is_some() {
        // After the bar, so the bar spans the whole window; the inspector gives way to this panel.
        let panel = egui::Panel::right("home_chat").resizable(false).exact_size(w).show_separator_line(false)
            .frame(egui::Frame::new().fill(Color32::from_rgb(14, 16, 22)).stroke(egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 18))).inner_margin(Margin::same(0)))
            .show(ui, |ui| app(ui, Slot::Panel));
        panel_left = Some(panel.response.rect);
        l = hl::build(&snap, &asks, &v.st, (full.width() - w - 2.0).max(300.0), now);
    }
    else {
        let panel = egui::Panel::right("home_inspector").resizable(false).exact_size(w).show_separator_line(false)
        .frame(egui::Frame::new().fill(Color32::from_rgba_unmultiplied(9, 11, 15, 190)).inner_margin(Margin::symmetric(14, 12))).show(ui, |ui| {
            // The layout is built here (not in the centre) because the inspector needs it too and the centre's width is known: window minus this panel.
            let avail = (full.width() - w - 2.0).max(300.0);
            l = hl::build(&snap, &asks, &v.st, avail, now);
            acts.extend(crate::home_inspector::show(ui, &snap, &asks, &mut v.st, &l, now));
        });
        panel_left = Some(panel.response.rect);
    }
    // Drag strip on the panel's left edge; double-click returns to automatic.
    if let Some(r) = panel_left {
        let strip = egui::Rect::from_min_max(egui::pos2(r.left() - 3.0, r.top()), egui::pos2(r.left() + 4.0, r.bottom()));
        let h = ui.interact(strip, egui::Id::new("home_chat_resize"), egui::Sense::click_and_drag());
        if h.hovered() || h.dragged() { ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal); ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(r.left() - 1.0, r.top()), egui::pos2(r.left() + 1.0, r.bottom())), 0.0, Color32::from_rgba_unmultiplied(120, 170, 255, 120)); }
        if h.dragged() { if let Some(p) = h.interact_pointer_pos() { v.user_w = Some((full.right() - p.x).clamp(340.0_f32.min(max_w), max_w)); } }
        if h.double_clicked() { v.user_w = None; }
    }
    v.order = l.chat_order();
    egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin::symmetric(14, 10))).show(ui, |ui| {
        egui::ScrollArea::both().id_salt("home-tree").auto_shrink([false, false]).show(ui, |ui| { acts.extend(crate::home_tree::show(ui, &l, &mut v.st)); });
    });

    area_dialog(ui.ctx(), &mut v.st, &mut acts);
    for a in acts {
        if let HomeAction::NewChat { project } = &a { exit = exit.or(Some(Exit::NewChat(project.clone()))); continue; }
        // With a chat panel open the inspector (and its Open chat button) is hidden: picking another chat swaps the panel to it.
        if let (HomeAction::SelectChat(id), Some(_)) = (&a, chat_w) { exit = exit.or(Some(Exit::OpenChat(id.clone()))); }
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
