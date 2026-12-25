// Home view (spec: mockups/redesign-7.html): the tree (`home_tree`) in the middle, the inspector (`home_inspector`) on the right.
// This file only composes them and turns `HomeAction`s into backend commands. Switched on by the ui-pref `uiMode: "home"`.
use crate::backend::{Backend, Snapshot};
use crate::home_layout::{self as hl, Ask, AskKind, HomeAction, HomeState, Mode, Status};
use crate::look::{self, Btn};
use crate::ui::{BG, TEXT};
use eframe::egui::{self, Color32, Margin, RichText};
use crate::home_inspector::{self as hi, PageAct};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// What the home view wants the app to do (it has no new-chat form or panes of its own).
#[derive(Debug, PartialEq)]
pub enum Exit { NewChat(Option<String>), OpenChat(String), RenameProject(String, String), /** the project's MCP servers window */ ProjectMcp(String), /** open (or close) the Git pane of this project */ OpenGit(String), /** open (or close) the Builds view */ OpenBuilds,
    /// "Catz Code" in the bar: the Home page; the open panes stay as they are, hidden until one is asked for (or Esc).
    Home,
    /// A chat's ✕ or "Stop chat": close it (the app asks first when it is working).
    CloseChat(String),
    /// A chat row's "open beside" button: the chat goes to a pane of its own.
    OpenBeside(String),
    /// A tab's label in the inspector is held down: the start of a possible drag (`ui::dock::Drag`); dropped, that tab of that chat becomes a pane.
    TearTab(String, crate::home_layout::Tab) }

/// Ctrl + mouse wheel: the text size factor times what the wheel asks (egui's smoothed zoom), damped to about 10 % a notch.
pub fn wheel_scale(scale: f32, zoom: f32) -> f32 { if zoom == 1.0 || !zoom.is_finite() || zoom <= 0.0 { scale } else { hl::Dims::clamp_scale(scale * zoom.powf(0.4)) } }

/// The sidebar column's body: the "Your turn" lines (tree mode, only while a chat waits on you; they stay put, a bar under them drags their height), then the tree in a scroll area.
/// Tree mode: Ctrl + mouse wheel over it changes its text size (`scale`, saved in ui-prefs by the app; the same factor as ••• › Text size and Settings). Not covered by a selftest (needs the wheel).
fn tree_body(ui: &mut egui::Ui, l: &hl::Layout, st: &mut HomeState, scale: &mut f32, acts: &mut Vec<HomeAction>, side: bool) {
    if side && ui.rect_contains_pointer(ui.max_rect()) { *scale = wheel_scale(*scale, ui.input(|i| i.zoom_delta())); }
    if side { acts.extend(crate::home_tree::your_turn(ui, l, st)); }
    let sa = if side { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
    sa.id_salt("home-tree").auto_shrink([false, false]).max_height(ui.available_height().max(40.0)).show(ui, |ui| { acts.extend(crate::home_tree::show(ui, l, st)); });
}

/// What the app draws inside the home view: its part of the top bar, the whole dock (sidebar + every docked pane, `ui/dock.rs`),
/// or one pane alone beside the sidebar (narrow window).
pub enum Slot<'a, 'b> { Bar, Filters, Dock(&'a mut DockCx<'b>), Pane(usize, &'a mut DockCx<'b>) }

/// What a pane (docked or in its own window) and the sidebar need from the home view while they are drawn.
pub struct DockCx<'a> {
    pub snap: &'a Arc<Snapshot>, pub asks: &'a HashMap<String, Ask>, pub l: &'a hl::Layout, pub st: &'a mut HomeState, pub scale: &'a mut f32, pub acts: &'a mut Vec<HomeAction>, pub now: f64,
    /// Tree mode (the sidebar keeps `side_w` pixels) or status mode (it takes its share of the row).
    pub side: bool, pub side_w: f32,
    /// Set by the dock when the user dragged the sidebar's edge: its new width.
    pub side_w_out: Option<f32>,
}
impl DockCx<'_> {
    /// The sidebar as a pane: its header row ("Projects", grip to drag it, ‹ ›) and the tree. `dock`: it sits in the dock (can be dragged).
    pub fn side_pane(&mut self, ui: &mut egui::Ui, moves: (bool, bool), dock: bool) -> Ctl {
        let side = self.side;
        let mut ctl = Ctl::default();
        egui::Frame::new().inner_margin(if side { Margin::symmetric(0, 6) } else { Margin::symmetric(14, 10) }).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin { left: if side { 8 } else { 0 }, right: if side { 6 } else { 0 }, top: 0, bottom: 2 }).show(ui, |ui| {
                look::row(ui, 28.0, |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let mut drag = dock && drag_grip(ui);
                    drag |= ui.add(egui::Label::new(RichText::new("Projects").font(look::semibold(12.0)).color(crate::ui::DIM)).selectable(false).sense(if dock { egui::Sense::drag() } else { egui::Sense::hover() })).is_pointer_button_down_on() && dock;
                    let (l, acts) = (self.l, &mut *self.acts);
                    let clear = if l.done.is_empty() { "Clear done".into() } else { format!("Clear done · {}", l.done.len()) };
                    let room = ui.available_width() - look::button_width(ui, &clear, true) - 68.0; // (its ‹ › and the gaps)
                    acts.extend(crate::ui::builds_view::head_button(ui, self.snap, room));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ctl = pane_ctl(ui, moves, false, None);
                        // Clear done: delete every finished chat the filters show (folded ones too); greyed when there is none
                        let n = l.done.len();
                        let r = ui.add_enabled_ui(n > 0, |ui| look::button(ui, &clear, Btn::Ghost, true)).inner;
                        if r.on_hover_text("Delete every finished chat from the dashboard (their transcripts stay on disk). Chats that need you, are working or failed stay").clicked() && n > 0 { acts.push(HomeAction::DeleteChats(l.done.clone())); }
                    });
                    ctl.grab = drag;
                });
            });
            tree_body(ui, self.l, self.st, self.scale, self.acts, side);
        });
        ctl
    }
}

/// What a pane header's controls asked for: `mv` -1 / +1 = move the pane one place, `close` = ✕, `pop` = pop out into its own
/// window (or dock again), `grab` = the header's grip or title is held down (the start of a possible drag, `ui::dock::Drag`).
#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub struct Ctl { pub mv: i32, pub close: bool, pub pop: bool, pub grab: bool }

/// The six dots at the start of a pane header: drag them (or the title) to move the pane. True while held down.
pub fn drag_grip(ui: &mut egui::Ui) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(12.0, 22.0), egui::Sense::drag());
    let resp = resp.on_hover_text("Drag to move this pane: drop it on a pane's edge to split it, on its middle to make tabs, outside the window to pop it out");
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    if hot { ui.ctx().set_cursor_icon(egui::CursorIcon::Grab); }
    let col = if hot { *TEXT } else { look::alpha(*crate::ui::DIM, 0.6) };
    for (ix, iy) in [(0, 0), (1, 0), (0, 1), (1, 1), (0, 2), (1, 2)] { ui.painter().circle_filled(rect.center() + egui::vec2(-2.5 + 5.0 * ix as f32, -5.0 + 5.0 * iy as f32), 1.3, col); }
    resp.is_pointer_button_down_on()
}

/// A pane header's ‹ › (and ✕ for a view) at the right end of its row; call inside a right-to-left layout.
/// `moves`: can the pane move left / right (a button that can't is greyed, never hidden). `pop`: Some(false) = docked (button pops
/// it out), Some(true) = in its own window (button docks it), None = no such button (the sidebar).
pub fn pane_ctl(ui: &mut egui::Ui, moves: (bool, bool), close: bool, pop: Option<bool>) -> Ctl {
    let mut o = Ctl::default();
    ui.spacing_mut().item_spacing.x = 2.0;
    if close && look::button(ui, "✕", Btn::Ghost, true).on_hover_text("Close (Esc)").clicked() { o.close = true; }
    match pop {
        Some(true) => { if look::popout_button(ui, true).on_hover_text("Dock this window back into Catz Code").clicked() { o.pop = true; } }
        Some(false) => {
            if look::popout_button(ui, false).on_hover_text("Pop out into its own window").clicked() { o.pop = true; }
            if look::chevron_button(ui, 1, moves.1).on_hover_text("Move this pane one place right").clicked() { o.mv = 1; }
            if look::chevron_button(ui, -1, moves.0).on_hover_text("Move this pane one place left").clicked() { o.mv = -1; }
        }
        None => {
            if look::chevron_button(ui, 1, moves.1).on_hover_text("Move the sidebar one place right").clicked() { o.mv = 1; }
            if look::chevron_button(ui, -1, moves.0).on_hover_text("Move the sidebar one place left").clicked() { o.mv = -1; }
        }
    }
    o
}

/// Header rows narrower than this fold ‹ › and pop-out into a ••• menu (`pane_ctl_menu`).
pub const CTL_COMPACT_W: f32 = 520.0;

/// `pane_ctl` for a narrow docked or popped-out view: ✕ and a ••• menu with the same moves. Call inside a right-to-left layout.
/// `more`: the view's own rows (what they do, in words, and their painter), above the moves, so the pane has one ••• and not two.
pub fn pane_ctl_menu(ui: &mut egui::Ui, moves: (bool, bool), float: bool, more: Option<(&str, &mut dyn FnMut(&mut egui::Ui))>) -> Ctl {
    use crate::home_inspector::{head_icon, menu_row};
    let mut o = Ctl::default();
    ui.spacing_mut().item_spacing.x = 2.0;
    if head_icon(ui, true).on_hover_text("Close (Esc)").clicked() { o.close = true; }
    let tip = "Move or pop out this pane";
    let r = head_icon(ui, false).on_hover_text(more.as_ref().map_or(tip.to_string(), |m| format!("{}. {tip}", m.0)));
    egui::Popup::menu(&r).show(|ui| {
        ui.set_min_width(200.0);
        if let Some((_, rows)) = more { rows(ui); ui.separator(); }
        if menu_row(ui, if float { "Dock back into Catz Code" } else { "Pop out into its own window" }, true) { o.pop = true; }
        if !float {
            if menu_row(ui, "Move pane left", moves.0) { o.mv = -1; }
            if menu_row(ui, "Move pane right", moves.1) { o.mv = 1; }
        }
    });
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
    /// Sidebar size factor (`hl::SCALE_MIN..=SCALE_MAX`; the app sets it from ui-prefs `sideScale`; Ctrl + wheel over the sidebar, ••• › Text size and Settings change it) and the width the user dragged out (None = automatic).
    pub scale: f32,
    pub side_w: Option<f32>,
    /// From the app's prefs, for the Home page: the closed boards (their steps aren't listed), and how a step's new chat starts (as in `board_view`).
    pub closed_boards: HashSet<String>,
    pub mode: Option<String>,
    pub model: Option<String>,
    /// Views are docked but the Home page covers them (`Ui::home_page`; `docked` is 0 then): a chat picked in the sidebar still opens in its pane.
    pub panes_hidden: bool,
    /// Home page buttons clicked in the last `PRESS_MS` (when, ms): grey until what they did shows, or until they may be tried again.
    pressed: HashMap<PageAct, f64>,
}
const PRESS_MS: f64 = 10_000.0;
impl HomeView {
    pub fn state(&mut self) -> &mut HomeState { &mut self.st }
    pub fn selected(&self) -> Option<&str> { self.st.sel_chat.as_deref() }
}

/// Needs-you details: the chat's real pending request when it has one, else what the activity line says.
pub(crate) fn real_asks(b: &Backend, snap: &Snapshot) -> HashMap<String, Ask> {
    let mut out = HashMap::new();
    for s in snap.sessions.iter().filter(|s| hl::status_of(s) == Status::Need) {
        let mut ask = hl::derive_ask(s);
        if let Some(c) = b.chats.get(&s.session_id) {
            if let Some(p) = c.lock().unwrap().pending.first() {
                fill_ask(&mut ask, p);
            }
        }
        out.insert(s.session_id.clone(), ask);
    }
    out
}

/// Put a chat's real pending request in its ask. `code` names the target (path, host…): `util::ask_text`.
fn fill_ask(ask: &mut Ask, p: &crate::chat::Pending) {
    ask.request_id = Some(p.request_id.clone());
    if p.tool == "AskUserQuestion" {
        ask.kind = AskKind::Question;
        let qs: Vec<&str> = p.input["questions"].as_array().into_iter().flatten().filter_map(|q| q["question"].as_str()).filter(|q| !q.trim().is_empty()).collect();
        if !qs.is_empty() { ask.text = qs.join(" / "); }
        return;
    }
    ask.kind = AskKind::Permission;
    ask.text = match p.tool.as_str() {
        "Bash" | "PowerShell" => "Wants to run a command".into(),
        "Edit" | "MultiEdit" | "NotebookEdit" => "Wants to edit a file".into(),
        "Write" => "Wants to write a file".into(),
        t => format!("Wants to use {t}"),
    };
    ask.code = Some(crate::util::ask_text(&p.tool, &p.input, &p.summary)).filter(|t| !t.is_empty());
}

fn first_request(b: &Backend, chat: &str) -> Option<String> { b.chats.get(chat).and_then(|c| c.lock().unwrap().pending.first().map(|p| p.request_id.clone())) }

fn run(b: &Backend, snap: &Snapshot, a: HomeAction) {
    use HomeAction::*;
    match a {
        // Only the request that was shown: never "whatever is first by now".
        Allow { chat, request_id } => { if let Some(r) = request_id { b.chat_answer(&chat, &r, true, false, None); } }
        Deny { chat, request_id } => { if let Some(r) = request_id.or_else(|| first_request(b, &chat)) { b.chat_answer(&chat, &r, false, false, None); } }
        Answer { chat, request_id, text } => { if let Some(r) = request_id.or_else(|| first_request(b, &chat)) { b.chat_answer(&chat, &r, false, false, Some(&text)); } }
        SendReply { chat, text } => { let cwd = snap.sessions.iter().find(|s| s.session_id == chat).map(|s| s.cwd.clone()); b.chat_send(Some(&chat), &text, vec![], cwd.as_deref(), None, None, vec![], &chat); }
        DeleteChat(id) => b.chat_delete(&id),
        DeleteChats(ids) => b.chat_delete_many(&ids),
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
        SelectChat(_) | OpenChat(_) | OpenBeside(_) | CloseChat(_) | TearTab { .. } | SelectProject(_) | SelectArea { .. } | OpenPlan { .. } | SetTab(_) | SetMode(_) | SetCondensed(_) | ToggleArea(_) | ToggleProject(_) | FoldArea { .. } | ToggleFold(_) | ToggleQuiet | EditArea { .. } | NewChat { .. } | RenameProject { .. } | ProjectMcp(_) | SelectTerm(_) | OpenGit(_) | OpenBuilds => {}
        BuildMode(m) => b.set_build_mode(m),
        NewTerm { project } => b.term_open(&project),
        CloseTerm(id) => b.term_close(&id),
    }
}

/// The board step a stopped chat was working on: "Continue" carries on with the step (its prompt says how to end it), not just with the chat.
pub fn step_to_retry(tasks: &HashMap<String, HashMap<u32, crate::board::Task>>, chat: &str) -> Option<(String, u32)> {
    use crate::board::TaskState as T;
    tasks.iter().flat_map(|(p, t)| t.iter().map(move |(id, t)| (p, *id, t))).filter(|(_, _, t)| t.session.as_deref() == Some(chat) && matches!(t.state, T::Failed | T::Paused)).map(|(p, id, _)| (p.clone(), id)).min()
}

/// A Home page button that acts on the backend. Not for the demo or a read-only copy (`chat_send` doesn't check that itself).
fn run_page(b: &Backend, snap: &Snapshot, a: &PageAct, mode: &Option<String>, model: &Option<String>) {
    match a {
        PageAct::Start(project, id) => b.board_start(project, *id, mode.clone(), model.clone()),
        PageAct::Push(project) => b.git_run(project, crate::backend::GitOp::Push),
        PageAct::Continue(chat) => match step_to_retry(&snap.board_tasks, chat) {
            Some((project, id)) => b.board_retry(&project, id, None, None),
            None => run(b, snap, HomeAction::SendReply { chat: chat.clone(), text: "Continue from where you stopped.".into() }),
        },
        PageAct::Open(_) | PageAct::OpenGit(_) => {} // `draw` hands these to the app
    }
}

/// Draw the whole window. `demo` is `--demo`: names starting with "home" swap in `home_demo` data and never touch the backend.
/// `docked`: how many views sit in the dock (none = the inspector takes the right side); `solo`: one of them drawn alone beside the sidebar.
pub fn draw(ui: &mut egui::Ui, snap: &Arc<Snapshot>, v: &mut HomeView, b: &Backend, demo: Option<&str>, docked: usize, solo: Option<usize>, app: &mut dyn FnMut(&mut egui::Ui, Slot) -> Vec<HomeAction>) -> Option<Exit> {
    let now = crate::util::now_ms();
    let demo_home = demo.filter(|d| d.starts_with("home"));
    let passive = crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed);
    let (snap, asks): (Arc<Snapshot>, HashMap<String, Ask>) = match demo_home {
        Some(name) => {
            if v.demo.as_ref().is_none_or(|d| d.0 != name) { v.demo = crate::home_demo::demo_by_name(name).map(|(s, a)| (name.to_string(), Arc::new(s), a));
                if let Ok(t) = std::env::var("HOME_SHOT_TAB") { if let Some(t) = hl::Tab::ALL.into_iter().find(|x| x.label().eq_ignore_ascii_case(&t)) { v.st.tab = t; } } // shots of a non-default tab
                if let Some((_, s, _)) = &v.demo { v.st.unseen = s.sessions.iter().filter(|c| matches!(c.level, crate::backend::Level::Ready | crate::backend::Level::Done) && c.wait == crate::backend::Wait::None).take(2).map(|c| c.session_id.clone()).collect(); } // two finished chats not looked at yet
                if let (Ok(_), Err(_), Some((_, s, _))) = (std::env::var("HOME_SHOT_TAB"), std::env::var("HOME_SHOT_CHAT"), &v.demo) { v.st.fix_selection(s); } // a tab needs a chat
                if let (Ok(t), Some((_, s, _))) = (std::env::var("HOME_SHOT_CHAT"), &v.demo) { if let Some(c) = s.sessions.iter().find(|c| c.name == t) { v.st.sel_chat = Some(c.session_id.clone()); } }
            }
            match &v.demo { Some((_, s, a)) => (s.clone(), a.clone()), None => (snap.clone(), real_asks(b, snap)) }
        }
        None => (snap.clone(), real_asks(b, snap)),
    };
    if demo_home.is_none() {
        // A chat's session id is remapped on init: follow it, else it would count as gone.
        let mut cur = v.st.sel_chat.clone();
        for _ in 0..4 {
            let Some(id) = cur.clone() else { break };
            if snap.sessions.iter().any(|s| s.session_id == id) { break; }
            let Some(n) = b.phone_remap.lock().unwrap().get(&id).cloned() else { break };
            cur = Some(n);
        }
        if cur != v.st.sel_chat && cur.as_ref().is_some_and(|id| snap.sessions.iter().any(|s| &s.session_id == id)) { v.st.sel_chat = cur; }
    }
    // Nothing picks a chat by itself: with none selected the Home page shows.
    if v.st.sel_chat.as_ref().is_some_and(|id| !snap.sessions.iter().any(|s| &s.session_id == id)) { v.st.sel_chat = None; }
    if demo_home.is_none() { if let Some((id, t)) = b.chat_diff.lock().unwrap().clone() { if v.st.diff.as_ref().is_some_and(|(c, _)| *c == id) { v.st.diff_text = t; } } }
    let full = ui.ctx().content_rect();
    ui.painter().rect_filled(full, 0.0, BG);
    let mut acts: Vec<HomeAction> = vec![];
    let mut go_home = false;

    egui::Panel::top("home_bar").show_separator_line(false).frame(egui::Frame::new().fill(Color32::from_rgba_unmultiplied(14, 16, 22, 178)).inner_margin(Margin::symmetric(18, 8))).show(ui, |ui| {
        look::row(ui, 30.0, |ui| {
            let r = ui.add(egui::Label::new(RichText::new("Catz Code").size(16.0).strong().color(TEXT)).selectable(false));
            // The whole height of the bar's row is the target, not just the letters.
            let hit = egui::Rect::from_center_size(r.rect.center(), egui::vec2(r.rect.width() + 12.0, 30.0));
            go_home = ui.interact(hit, egui::Id::new("home_logo"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Home page. Your open panes stay as they are").clicked();
            ui.add_space(14.0);
            // The app's search box and All / Needs me / Working (Group by, text size, chat density, hide closed and the project filter are in its ••• menu).
            app(ui, Slot::Filters);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if look::button(ui, "+ New chat", Btn::Primary, true).on_hover_text("Ctrl+N").clicked() { acts.push(HomeAction::NewChat { project: v.st.sel_project.clone() }); }
                // The app's part of the bar (menu, Usage, Dev board, slim meters), right of the filters.
                app(ui, Slot::Bar);
            });
        });
    });

    // Right side: the inspector when no pane is open; one pane alone (`solo`); else the dock: sidebar and panes as tiles the user arranges.
    // Tree mode: the sidebar is `dims.width` wide (automatic = `SIDE_W` times the size factor, or what the user dragged) and the panes share the rest of the window.
    // Status mode (three columns of chats): the panes' width is dragged by the user, else automatic: the columns keep what they need, the panes get the rest.
    let side = v.st.mode == Mode::Tree;
    let n = docked;
    let max_w = (full.width() - 320.0).max(300.0);
    let dims = hl::Dims::new(v.scale, v.side_w, full.width() * 0.5);
    let w = if side { (full.width() - dims.width).max(300.0) } else { v.user_w.unwrap_or_else(|| (full.width() - hl::tree_min_width(v.st.mode) - 30.0).max(0.0)).clamp(if n > 0 { 420.0_f32 } else { 340.0_f32 }.min(max_w), max_w) };
    let mut l = hl::Layout::default();
    // The edge between the tree and the rest that the user drags (not in the dock: its tiles have their own edges).
    let mut drag_edge: Option<(f32, f32, bool)> = None; // (x, top, tree is left of it)
    let mut tree_rect = egui::Rect::NOTHING;
    let tree_frame = egui::Frame::new().inner_margin(if side { Margin::symmetric(0, 6) } else { Margin::symmetric(14, 10) });
    if n == 0 {
        let mut clicked: Vec<PageAct> = vec![];
        let panel = egui::Panel::right("home_inspector").resizable(false).exact_size(w).show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(Margin::same(0))).show(ui, |ui| {
            // The same ground as every pane (`Ui::pane`): black.
            ui.painter().rect_filled(ui.max_rect(), 0.0, crate::ui::PANE_FILL);
            // The layout is built here (not in the centre) because the inspector needs it too and the centre's width is known: window minus this panel.
            let avail = (full.width() - w - 2.0).max(300.0);
            l = hl::build_dims(&snap, &asks, &v.st, avail, now, &dims);
            // Nothing selected: the Home page. A selected chat that the search or a filter hides keeps the inspector, or the page would jump in while typing.
            if v.st.sel_chat.is_none() && hi::subject(&v.st, &l) == hi::Subject::None {
                v.pressed.retain(|_, t| (now - *t).abs() < PRESS_MS);
                if let Some(t) = v.pressed.values().copied().reduce(f64::min) { ui.ctx().request_repaint_after(std::time::Duration::from_millis((t + PRESS_MS - now).max(0.0) as u64 + 20)); }
                let pressed: HashSet<PageAct> = v.pressed.keys().cloned().collect();
                clicked = hi::page(ui, &snap, &asks, &mut v.st, &v.closed_boards, &pressed, demo_home.is_some() || passive, now);
            } else { acts.extend(hi::show(ui, &snap, &asks, &mut v.st, &l, now)); }
        });
        for a in clicked {
            match a {
                PageAct::Open(id) => acts.push(HomeAction::OpenChat(id)),
                // Already open in its own window: `Exit::OpenGit` would close it.
                PageAct::OpenGit(p) => if v.st.git_open.as_ref() != Some(&p) { acts.push(HomeAction::OpenGit(p)); },
                a => if demo_home.is_none() && !passive { run_page(b, &snap, &a, &v.mode, &v.model); v.pressed.insert(a, now); ui.ctx().request_repaint(); },
            }
        }
        drag_edge = Some((panel.response.rect.left(), panel.response.rect.top(), true));
        v.order = l.chat_order();
        tree_rect = egui::CentralPanel::default().frame(tree_frame).show(ui, |ui| { tree_body(ui, &l, &mut v.st, &mut v.scale, &mut acts, side); }).response.rect;
    } else {
        l = hl::build_dims(&snap, &asks, &v.st, (full.width() - w - 2.0).max(300.0), now, &dims);
        v.order = l.chat_order();
        let mut side_w_out = None;
        {
            let mut cx = DockCx { snap: &snap, asks: &asks, l: &l, st: &mut v.st, scale: &mut v.scale, acts: &mut acts, now, side, side_w: if side { dims.width } else { (full.width() - w).max(0.0) }, side_w_out: None };
            if let Some(i) = solo {
                tree_rect = egui::Panel::left("home_col_tree").resizable(false).exact_size(cx.side_w).show_separator_line(false).frame(egui::Frame::new()).show(ui, |ui| { ui.push_id("home_col_tree", |ui| { cx.side_pane(ui, (false, false), false); }); }).response.rect;
                egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| { app(ui, Slot::Pane(i, &mut cx)); });
                drag_edge = Some((tree_rect.right(), tree_rect.top(), true));
            } else {
                egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| { app(ui, Slot::Dock(&mut cx)); });
                side_w_out = cx.side_w_out;
            }
        }
        // The sidebar's edge was dragged inside the dock.
        if let Some(nw) = side_w_out { if side { v.side_w = Some(hl::Dims::new(v.scale, Some(nw), full.width() * 0.5).width); } else { v.user_w = Some((full.width() - nw).clamp(340.0_f32.min(max_w), max_w)); } }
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
    let exit = finish(v, b, &snap, acts, n > 0 || v.panes_hidden, demo_home.is_none());
    if go_home { Some(Exit::Home) } else { exit }
}

/// Apply what was done this frame: state-only actions on `HomeState`, the rest on the backend (`live`), some handed to the app.
fn finish(v: &mut HomeView, b: &Backend, snap: &Snapshot, acts: Vec<HomeAction>, panes_open: bool, live: bool) -> Option<Exit> {
    let mut exit = None;
    for a in acts {
        if let HomeAction::NewChat { project } = &a { exit = exit.or(Some(Exit::NewChat(project.clone()))); continue; }
        // With a pane open the inspector (and its Chat tab) is hidden: picking another chat opens it in the chat pane.
        if let (HomeAction::SelectChat(id), true) = (&a, panes_open) { exit = exit.or(Some(Exit::OpenChat(id.clone()))); }
        if let HomeAction::OpenBeside(id) = &a { exit = exit.or(Some(Exit::OpenBeside(id.clone()))); continue; }
        if let HomeAction::CloseChat(id) = &a { if live { exit = Some(Exit::CloseChat(id.clone())); } continue; } // before a click that also picked the row
        if let HomeAction::TearTab { chat, tab } = &a { exit = exit.or(Some(Exit::TearTab(chat.clone(), *tab))); continue; }
        if let HomeAction::OpenGit(p) = &a { exit = exit.or(Some(Exit::OpenGit(p.clone()))); continue; }
        if a == HomeAction::OpenBuilds { exit = exit.or(Some(Exit::OpenBuilds)); continue; }
        if let HomeAction::RenameProject { path, name } = &a { exit = exit.or(Some(Exit::RenameProject(path.clone(), name.clone()))); continue; }
        if let HomeAction::ProjectMcp(p) = &a { exit = exit.or(Some(Exit::ProjectMcp(p.clone()))); continue; }
        if let HomeAction::OpenChat(id) = &a { exit = exit.or(Some(Exit::OpenChat(id.clone()))); }
        if v.st.apply(&a) { continue; }
        if live { run(b, snap, a); }
    }
    exit
}

/// The views popped out into their own windows: `app` draws them (one native window each) with the same context a docked pane gets.
/// Called every frame from `App::logic`, so the windows live on while the main window is hidden in the tray.
pub fn floats(ctx: &egui::Context, snap: &Arc<Snapshot>, v: &mut HomeView, b: &Backend, app: &mut dyn FnMut(&egui::Context, &mut DockCx)) -> Option<Exit> {
    let now = crate::util::now_ms();
    let asks = real_asks(b, snap);
    let dims = hl::Dims::new(v.scale, v.side_w, 600.0);
    let l = hl::build_dims(snap, &asks, &v.st, 600.0, now, &dims);
    let mut acts: Vec<HomeAction> = vec![];
    let side = v.st.mode == Mode::Tree;
    { let mut cx = DockCx { snap, asks: &asks, l: &l, st: &mut v.st, scale: &mut v.scale, acts: &mut acts, now, side, side_w: dims.width, side_w_out: None }; app(ctx, &mut cx); }
    finish(v, b, snap, acts, true, true)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Task, TaskState as T};
    use serde_json::{json, Value};

    #[test]
    fn asks_name_the_target_and_long_ones_only_open() {
        let ask = |tool: &str, input: Value| {
            let p = crate::chat::Pending { request_id: "r".into(), tool: tool.into(), summary: crate::util::describe_tool(tool, &input), input, description: None, suggestions: None };
            let mut a = Ask { kind: AskKind::Question, text: "old words".into(), code: None, request_id: None };
            fill_ask(&mut a, &p);
            a
        };
        let write = ask("mcp__fs__write_file", json!({ "content": "hi", "path": "C:/secret/key.txt" }));
        assert_eq!((write.text.as_str(), write.code.as_deref()), ("Wants to use mcp__fs__write_file", Some("write_file\ncontent: hi\npath: C:/secret/key.txt")));
        assert!(write.can_allow());
        let run = ask("mcp__ssh__run", json!({ "command": "reboot", "host": "nas" }));
        assert_eq!(run.code.as_deref(), Some("reboot\nhost: nas"));
        assert!(run.can_allow());
        // too long to show in full: the target still comes first, but no Allow
        let big = ask("mcp__fs__write_file", json!({ "content": "x".repeat(4000), "path": "C:/secret/key.txt" }));
        assert!(big.code.as_deref().unwrap().starts_with("write_file\npath: C:/secret/key.txt\n") && !big.can_allow());
        assert!(!ask("Bash", json!({ "command": format!("echo {} && rm x", "a".repeat(200)) })).can_allow());
        assert!(!ask("Bash", json!({ "command": "a\nb\nc\nrm x" })).can_allow());
        let q = ask("AskUserQuestion", json!({}));
        assert!(q.kind == AskKind::Question && !q.can_allow());
        let q = ask("AskUserQuestion", json!({ "questions": [{ "question": "SQLite or Postgres?" }, { "question": "Keep the old file?" }] }));
        assert_eq!(q.words(), "SQLite or Postgres? / Keep the old file?");
    }

    #[test]
    fn continue_retries_the_step_only_when_its_chat_stopped() {
        let t = |state, chat: &str| Task { state, session: Some(chat.into()) };
        let tasks: HashMap<String, HashMap<u32, Task>> = [
            ("p".to_string(), [(1, t(T::Failed, "a")), (2, t(T::Paused, "b")), (3, t(T::Check, "c")), (4, t(T::Running, "d")), (5, Task { state: T::Failed, session: None })].into()),
            ("q".to_string(), [(1, t(T::Done, "a")), (7002, t(T::Paused, "e")), (7001, t(T::Failed, "e"))].into()),
        ].into();
        assert_eq!(step_to_retry(&tasks, "a"), Some(("p".into(), 1)));
        assert_eq!(step_to_retry(&tasks, "b"), Some(("p".into(), 2)));
        assert_eq!(step_to_retry(&tasks, "e"), Some(("q".into(), 7001))); // two steps of one chat: always the same one
        for c in ["c", "d", "", "elsewhere"] { assert_eq!(step_to_retry(&tasks, c), None, "{c}"); }
        assert_eq!(step_to_retry(&HashMap::new(), "a"), None);
    }
}
