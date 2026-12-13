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
        ShowDiff { chat, out_of_scope } => b.request_diff(&chat, out_of_scope),
        // state-only ones were applied by the caller; NewChat is handled as an `Exit`
        SelectChat(_) | OpenChat(_) | SelectProject(_) | SelectArea { .. } | OpenPlan { .. } | SetTab(_) | SetMode(_) | SetCondensed(_) | ToggleArea(_) | ToggleFold(_) | EditArea { .. } | NewChat { .. } | RenameProject { .. } | SelectTerm(_) | GitPop(_) => {}
        NewTerm { project } => b.term_open(&project),
        CloseTerm(id) => b.term_close(&id),
        Git { project, op } => b.git_run(&project, op),
    }
}

/// Draw the whole window. `demo` is `--demo`: names starting with "home" swap in `home_demo` data and never touch the backend.
pub fn draw(ui: &mut egui::Ui, snap: &Arc<Snapshot>, v: &mut HomeView, b: &Backend, demo: Option<&str>, chat_w: Option<f32>, app: &mut dyn FnMut(&mut egui::Ui, Slot)) -> Option<Exit> {
    let now = crate::util::now_ms();
    let demo_home = demo.filter(|d| d.starts_with("home"));
    let (snap, asks): (Arc<Snapshot>, HashMap<String, Ask>) = match demo_home {
        Some(name) => {
            if v.demo.as_ref().is_none_or(|d| d.0 != name) { v.demo = crate::home_demo::demo_by_name(name).map(|(s, a)| (name.to_string(), Arc::new(s), a));
                if let (Ok(t), Some((_, s, _))) = (std::env::var("HOME_SHOT_GIT"), &v.demo) { if let Some(p) = s.projects.iter().find(|p| p.name == t) { v.st.git_pop = Some(hl::GitPop { project: p.path.clone(), msg: String::new(), anchor: egui::Rect::NOTHING }); } } // shots of the git popover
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
        .frame(egui::Frame::new().fill(Color32::from_rgba_unmultiplied(9, 11, 15, 190)).inner_margin(Margin::same(0))).show(ui, |ui| {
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
    let git_busy = if demo_home.is_some() { None } else { v.st.git_pop.as_ref().and_then(|g| b.git_busy(&g.project)) };
    git_popover(ui.ctx(), &snap, &mut v.st, git_busy, now, &mut acts);
    for a in acts {
        if let HomeAction::NewChat { project } = &a { exit = exit.or(Some(Exit::NewChat(project.clone()))); continue; }
        // With a chat panel open the inspector (and its Chat tab) is hidden: picking another chat swaps the panel to it.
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

/// The git popover next to a project's git line (mockups/git-designs.html #2): the counts in words, the changed files, a commit box and
/// the buttons that fit the repo's state. Esc or a click elsewhere closes it. `busy` = the git action running on this repo right now.
fn git_popover(ctx: &egui::Context, snap: &Snapshot, st: &mut HomeState, busy: Option<&'static str>, now: f64, acts: &mut Vec<HomeAction>) {
    use crate::backend::GitOp;
    use crate::home_tree::{GIT_CHANGED, GIT_PULL, GIT_PUSH};
    use crate::ui::{BAD, DIM, OK};
    let Some(mut gp) = st.git_pop.take() else { return };
    let Some(g) = snap.git.get(&gp.project) else { return }; // not a repo (any more): closed
    if !gp.anchor.is_finite() { st.git_pop = Some(gp); return; } // the tree hasn't drawn the line yet
    let name = snap.projects.iter().find(|p| p.path == gp.project).map(|p| p.name.clone()).unwrap_or_default();
    let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let idle = busy.is_none();
    let project = gp.project.clone();
    let mut act = |op: GitOp| acts.push(HomeAction::Git { project: project.clone(), op });
    let area = egui::Area::new(egui::Id::new("home_git_pop")).order(egui::Order::Foreground).fixed_pos(egui::pos2(gp.anchor.max.x + 10.0, gp.anchor.min.y - 46.0)).show(ctx, |ui| {
        egui::Frame::new().fill(Color32::from_rgb(0x22, 0x27, 0x35)).stroke(egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 34))).corner_radius(11.0).inner_margin(Margin::symmetric(13, 11))
            .shadow(egui::Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(120) }).show(ui, |ui| {
            ui.set_width(256.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(&name).size(14.0).strong().color(TEXT));
                ui.label(RichText::new(&g.branch).monospace().size(11.0).color(DIM));
            });
            let row = |ui: &mut egui::Ui, k: &str, v: String, c: Color32| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(k).size(12.0).color(DIM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ui.label(RichText::new(v).size(12.0).strong().color(c)); });
                });
            };
            let commits = |n: u32| format!("{n} commit{}", if n == 1 { "" } else { "s" });
            ui.add_space(3.0);
            row(ui, "Changed files", g.changed().to_string(), if g.changed() > 0 { GIT_CHANGED } else { TEXT });
            if g.upstream {
                row(ui, "To push", if g.ahead > 0 { commits(g.ahead) } else { "nothing".into() }, if g.ahead > 0 { GIT_PUSH } else { TEXT });
                row(ui, "Behind", if g.behind > 0 { commits(g.behind) } else { "no".into() }, if g.diverged() { BAD } else if g.behind > 0 { GIT_PULL } else { OK });
                row(ui, "Fetched", crate::git::ago(now, g.fetched), TEXT);
            } else { row(ui, "Remote", "none (nothing to push to)".into(), DIM); }
            if g.conflicts > 0 { row(ui, "Conflicts", g.conflicts.to_string(), BAD); }
            if g.changed() > 0 {
                ui.add_space(4.0);
                for f in g.files.iter().take(6) { ui.add(egui::Label::new(RichText::new(f).monospace().size(10.5).color(DIM)).truncate()); }
                if g.changed() > 6 { ui.label(RichText::new(format!("+ {} more", g.changed() - 6)).size(10.5).color(DIM)); }
                ui.add_space(4.0);
                let r = ui.add_enabled(idle, egui::TextEdit::singleline(&mut gp.msg).desired_width(f32::INFINITY).hint_text("Commit message"));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ok = idle && !gp.msg.trim().is_empty();
                let clicked = ui.add_enabled_ui(ok, |ui| look::button(ui, &format!("Commit all {}", g.changed()), Btn::Primary, true).on_hover_text("Commits every changed file in this repo, also other chats' work")).inner.clicked();
                if ok && (clicked || enter) { act(GitOp::Commit(gp.msg.trim().to_string())); gp.msg.clear(); }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if let Some(b) = busy { ui.spinner(); ui.label(RichText::new(b).size(12.0).color(DIM)); return; }
                if g.diverged() {
                    let clean = g.changed() == 0;
                    if ui.add_enabled_ui(clean, |ui| look::button(ui, "Merge", Btn::Primary, true).on_hover_text("Merge the remote's commits into yours (undone if they conflict)").on_disabled_hover_text("Commit your changes first")).inner.clicked() { act(GitOp::Merge); }
                } else if g.behind > 0 {
                    if look::button(ui, &format!("Pull {}", g.behind), Btn::Primary, true).clicked() { act(GitOp::Pull); }
                } else if g.ahead > 0 && look::button(ui, &format!("Push {}", g.ahead), if g.changed() > 0 { Btn::Normal } else { Btn::Primary }, true).clicked() { act(GitOp::Push); }
                if g.upstream && look::button(ui, "Fetch", Btn::Ghost, true).on_hover_text("Ask the remote what's new (changes nothing here)").clicked() { act(GitOp::Fetch); }
            });
        });
    });
    if let Some(p) = ctx.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None }) { if !area.response.rect.contains(p) && !gp.anchor.contains(p) { close = true; } }
    if !close { st.git_pop = Some(gp); }
}
