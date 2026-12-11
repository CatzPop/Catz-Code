// Everything you see. Draws the latest Snapshot/FeedView from the backend; never blocks on IO.
// Painting primitives live in look.rs.
use crate::backend::*;
use crate::chat::Pending;
use crate::look::*;
use crate::transcript::FeedKind;
use crate::usage::{projection, Limit, Pace, FIVE_HOUR_MS, WEEK_MS};
use crate::util::*;
use eframe::egui::{self, Align, Color32, CornerRadius, Key, Layout, Margin, RichText, Sense, Shadow, Stroke, Vec2};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};

// ---------- palette ----------
pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x12);
pub const PANEL: Color32 = Color32::from_rgb(0x14, 0x17, 0x1f);
pub const PANEL2: Color32 = Color32::from_rgb(0x1b, 0x1f, 0x2a);
pub const PANEL3: Color32 = Color32::from_rgb(0x22, 0x27, 0x35);
pub const LINE: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18); // rgba(255,255,255,.07)
pub const LINE2: Color32 = Color32::from_rgba_premultiplied(33, 33, 33, 33); // rgba(255,255,255,.13)
pub const TEXT: Color32 = Color32::from_rgb(0xec, 0xee, 0xf3);
pub const DIM: Color32 = Color32::from_rgb(0x8b, 0x93, 0xa7);
pub const DIM2: Color32 = Color32::from_rgb(0x64, 0x6c, 0x80);
pub const ACCENT: Color32 = Color32::from_rgb(0xe0, 0x7a, 0x55);
pub const ACCENT2: Color32 = Color32::from_rgb(0xf3, 0xa3, 0x5c);
pub const YOU: Color32 = Color32::from_rgb(0xf5, 0xb9, 0x42);
pub const BUSY: Color32 = Color32::from_rgb(0x5a, 0xa9, 0xff);
pub const DONE: Color32 = Color32::from_rgb(0x5c, 0x64, 0x76);
pub const OK: Color32 = Color32::from_rgb(0x43, 0xd1, 0x8e);
pub const BAD: Color32 = Color32::from_rgb(0xff, 0x5d, 0x5d);
pub const MAYBE: Color32 = Color32::from_rgb(0xc7, 0x8b, 0xff);
/// Dev board: each project's colour (stripe and progress bar), by its place in the project list.
pub const PROJECT_COLORS: [Color32; 7] = [Color32::from_rgb(0xf5, 0x9e, 0x6c), BUSY, Color32::from_rgb(0x3d, 0xd6, 0xd0), MAYBE, YOU, OK, Color32::from_rgb(0xff, 0x7a, 0xb8)];

pub const MODELS: [(&str, &str); 5] = [("", "Default model"), ("opus", "Opus"), ("fable", "Fable"), ("sonnet", "Sonnet"), ("haiku", "Haiku")];
/// Commands typed at the start of a chat message; handled by the dashboard, not sent to Claude.
const CHAT_COMMANDS: [(&str, &str); 2] = [("/now", "stop the current turn and send this message right away"), ("/stop", "stop the current turn and drop queued messages")];

pub const EFFORTS: [(&str, &str); 6] = [("", "Default effort"), ("low", "Low effort"), ("medium", "Medium effort"), ("high", "High effort"), ("xhigh", "Extra-high effort"), ("max", "Max effort")];
pub const MODES: [(&str, &str); 4] = [("auto", "Auto permissions"), ("manual", "Ask before every action"), ("acceptEdits", "Allow edits, ask for commands"), ("plan", "Plan only")];
const VERBS: [&str; 8] = ["Thinking", "Working", "Tinkering", "Cooking", "Pondering", "Crafting", "Untangling", "Brewing"];
const SUGGEST: [&str; 4] = ["Give me a tour of this project", "Find bugs and fix them", "What should I work on next?", "Make the UI more polished"];

fn level_color(l: Level) -> Color32 { match l { Level::You => YOU, Level::Ready => OK, Level::Busy => BUSY, Level::Done => DONE, Level::Failed => BAD } }
fn kind_label(k: &str) -> &str { match k { "dashboard" => "💬 chat", "background" => "⚙ background", "interactive" => "⌨ terminal", "closed" => "◌ closed", x => x } }
pub fn bar_color(p: f64) -> Color32 { if p >= 90.0 { BAD } else if p >= 70.0 { YOU } else { OK } }

#[derive(Clone, PartialEq)]
pub enum Sel { None, New(String), Session(String), /** Dev board: one project's path, or "" for the first board with work left. */ Board(String), /** Token usage history. */ Usage, /** Images: prompt, reference picture, results (`images_view.rs`). */ Images }

#[derive(Clone, Copy, PartialEq)]
enum Filter { All, You, Busy }

#[derive(Default)]
struct AddProject { path: String, name: String, kind: usize, desc: String, model: Option<String> }

pub struct Prefs { pub sound: bool, pub hide_done: bool, pub project: Option<String>, pub model: String, pub mode: String, pub new_project: String,
    /// Dev board: projects whose board the user closed (hidden from the tabs and the count; BOARD.md stays).
    pub closed_boards: HashSet<String>,
    /// Home view: right panel (chat / inspector) width the user dragged out (None = automatic).
    pub home_w: Option<f32>,
    /// Text box heights the user dragged out (`look::size_grip`), by box kind.
    pub box_h: crate::look::BoxHeights }

impl Prefs {
    fn file() -> std::path::PathBuf { data_dir().join("ui-prefs.json") }
    pub fn load() -> Self {
        let v = read_json(&Self::file()).unwrap_or(json!({}));
        Prefs {
            sound: v["sound"].as_bool().unwrap_or(true), hide_done: v["hideDone"].as_bool().unwrap_or(false),
            project: vstr(&v, "project").map(Into::into),
            model: vstr(&v, "model").unwrap_or("").into(), mode: vstr(&v, "mode").unwrap_or("auto").into(), new_project: vstr(&v, "newProject").unwrap_or("").into(),
            closed_boards: v["closedBoards"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(Into::into)).collect(),
            home_w: v["homePanelW"].as_f64().map(|w| w as f32).filter(|w| w.is_finite() && *w > 0.0),
            box_h: v["boxHeights"].as_object().into_iter().flatten().filter_map(|(k, h)| h.as_f64().map(|h| (k.clone(), h as f32))).filter(|(_, h)| h.is_finite() && *h > 0.0).collect(),
        }
    }
    fn save(&self) {
        if crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { return; } // --shot never writes prefs
        write_json(&Self::file(), &json!({ "sound": self.sound, "hideDone": self.hide_done, "project": self.project,
            "model": self.model, "mode": self.mode, "newProject": self.new_project,
            "closedBoards": self.closed_boards.iter().collect::<Vec<_>>(), "homePanelW": self.home_w, "boxHeights": self.box_h }));
    }
}

pub struct Ui {
    pub b: Arc<Backend>,
    md: CommonMarkCache,
    /// Feed item layout (height, timeline node offset + colour) by content hash: items outside the viewport become spacers.
    row_cache: HashMap<u64, (f32, Option<(Vec2, Color32)>)>,
    pub sel: Sel,
    search: String,
    filter: Filter,
    pub prefs: Prefs,
    drafts: HashMap<String, String>,
    /// Branch name typed into the "Push to branch" menu, per session.
    push_branch: HashMap<String, String>,
    /// Images waiting to go with the next message, per composer key.
    attach: HashMap<String, Vec<crate::attach::Image>>,
    thumbs: HashMap<u64, egui::TextureHandle>,
    /// Images being decoded off the UI thread (paste, drop, the 📎 picker) come back here.
    att_tx: std::sync::mpsc::Sender<(String, Result<crate::attach::Image, String>)>,
    att_rx: std::sync::mpsc::Receiver<(String, Result<crate::attach::Image, String>)>,
    att_busy: Arc<std::sync::atomic::AtomicUsize>, // decodes in flight
    /// Extra folders for the chat on the new-chat screen (besides the project folder).
    new_dirs: Vec<String>,
    /// Folders picked in the (threaded) folder dialog: (None = new chat | Some(session id), folders).
    dir_tx: std::sync::mpsc::Sender<(Option<String>, Vec<String>)>,
    dir_rx: std::sync::mpsc::Receiver<(Option<String>, Vec<String>)>,
    answers: HashMap<String, String>,
    qsel: HashMap<String, Vec<HashSet<usize>>>,
    add_project: Option<AddProject>,
    /// Rename dialog: (project path, name being edited).
    rename_project: Option<(String, String)>,
    shown_toasts: Vec<Toast>,
    focus_composer: bool,
    focus_search: bool,
    logs: Option<String>, // bg id whose log window is open
    agents_open: bool,
    pub attention: (usize, usize), // (needs you, working) for the tray tooltip
    answered: HashSet<String>, // request_ids already answered: hide their cards until the feed catches up
    req_owner: HashMap<String, String>, // request_id -> session id, so answers/qsel/answered can be cleaned per session
    new_effort: String, // new-chat screen: --effort for the chat about to start ("" = default); resets after each send
    new_area: String, // new-chat screen: area (topic path) the chat is filed under once it starts ("" = let the dashboard suggest one)
    new_pending: Option<String>, // area of the new-chat send in flight (the backend files the chat; this only restores the choice if the send fails)
    starting: bool, // new-chat screen: a send is in flight, waiting for take_select to switch to the new chat
    sel_feed_version: u64, // feed version when the session was selected; older feeds are stale
    sel_at: Instant,
    condensed: bool, set_condensed: Option<bool>, // chat density as the ••• menu shows it; a choice made there is applied after the home view is drawn
    text_focus_prev: bool, // a text field had focus at the end of the last frame (egui drops focus on Esc before we see it)
    popup_prev: bool, // a popup/menu was open at the end of the last frame
    /// `--shot --demo [perm|ask]` only: draw fake pending cards and subagents over the selected session (see demo_feed).
    pub demo: Option<String>,
    /// Usage view: the range the chart shows (0 = last hour .. 4 = last 12 months), and whether it counts all tokens or output only.
    usage_range: usize,
    usage_all: bool,
    /// Dev board: the task whose prompt shows under the pipeline, per project path.
    board_pick: HashMap<String, u32>,
    /// Dev board: a step waiting on "Delete" confirmation (project path, step id).
    board_del: Option<(String, u32)>,
    board_clear: Option<(String, bool)>,
    /// Phone alerts (ntfy) settings shown in the ••• menu.
    notify: crate::notify::Settings,
    /// Dev board: projects whose finished stages are listed instead of folded into one line.
    board_unfold: HashSet<String>,
    /// Dev board with no boards yet: which project "Plan it" writes to.
    board_plan_proj: String,
    /// Dev board: the board tab last shown, reopened by the sidebar button ("" = first with work left).
    board_plan_proj_last: String,
    home: crate::home::HomeView,
    /// Activity / Console / Plan picked in an open chat's bar: closes the chat and shows that inspector tab for it (applied after home draws, `home` is taken then).
    home_tab: Option<(String, crate::home_layout::Tab)>,
    images: crate::images_view::ImgView,
}

/// (needs you, working): drives the tray badge/tooltip.
pub fn attention(snap: &Snapshot) -> (usize, usize) {
    (snap.sessions.iter().filter(|s| s.level == Level::You).count(), snap.sessions.iter().filter(|s| s.live && s.level == Level::Busy).count())
}

fn dot(ui: &mut egui::Ui, color: Color32, pulse: bool) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    let c = r.center();
    if pulse {
        let t = ui.input(|i| i.time) as f32;
        let a = (t * 2.0).sin() * 0.5 + 0.5;
        ui.painter().circle_filled(c, 4.0 + 2.5 * a, color.gamma_multiply(0.25 * (1.0 - a)));
        ui.ctx().request_repaint_after(Duration::from_millis(120));
    }
    ui.painter().circle_filled(c, 4.0, color);
}

/// Header tile around a meter (CSS .meter).
fn meter_tile(ui: &mut egui::Ui, plain: bool, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    egui::Frame::new().fill(white(0.035)).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(14))
        .inner_margin(Margin { left: if plain { 12 } else { 8 }, right: 12, top: 6, bottom: 6 })
        .show(ui, |ui| { ui.set_min_width(if plain { 140.0 } else { 150.0 }); ui.set_min_height(44.0); ui.horizontal_centered(add); }).response
}

/// Big number with a small unit after it (CSS .meter .mv).
fn big_value(ui: &mut egui::Ui, value: &str, unit: &str, size: f32) {
    let mut job = egui::text::LayoutJob::default();
    job.append(value, 0.0, egui::TextFormat { font_id: bold(size), color: TEXT, valign: Align::BOTTOM, ..Default::default() });
    job.append(unit, 1.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: DIM, valign: Align::BOTTOM, ..Default::default() });
    ui.add(egui::Label::new(job).selectable(false));
}

/// Rounded input box with the web's focus ring (CSS input:focus / .inputbox:focus-within).
pub(crate) fn input_frame(focused: bool, radius: u8, margin: Margin) -> egui::Frame {
    let f = egui::Frame::new().fill(Color32::from_rgb(0x0b, 0x0c, 0x11)).corner_radius(CornerRadius::same(radius)).inner_margin(margin)
        .stroke(Stroke::new(1.0, if focused { alpha(ACCENT, 0.7) } else { LINE2 }));
    if focused { f.shadow(Shadow { offset: [0, 0], blur: 0, spread: 3, color: alpha(ACCENT, 0.14) }) } else { f }
}

impl Ui {
    pub fn new(b: Arc<Backend>) -> Self {
        let prefs = Prefs::load();
        let mut home = crate::home::HomeView::default(); home.user_w = prefs.home_w;
        let (att_tx, att_rx) = std::sync::mpsc::channel();
        let (dir_tx, dir_rx) = std::sync::mpsc::channel();
        Ui { b, md: CommonMarkCache::default(), sel: Sel::None, search: String::new(), filter: Filter::All, prefs, drafts: HashMap::new(), push_branch: HashMap::new(),
            attach: HashMap::new(), thumbs: HashMap::new(), att_tx, att_rx, att_busy: Default::default(), new_dirs: vec![], dir_tx, dir_rx,
            answers: HashMap::new(), qsel: HashMap::new(), add_project: None, rename_project: None, shown_toasts: vec![], focus_composer: false, focus_search: false,
            logs: None, agents_open: true, attention: (0, 0), answered: HashSet::new(), req_owner: HashMap::new(),
            new_effort: String::new(), new_area: String::new(), new_pending: None, starting: false, sel_feed_version: 0, sel_at: Instant::now(), condensed: false, set_condensed: None, text_focus_prev: false, popup_prev: false, demo: None,
            board_pick: HashMap::new(), board_del: None, board_clear: None, notify: crate::notify::load(), board_unfold: HashSet::new(), board_plan_proj: String::new(), board_plan_proj_last: String::new(), usage_range: 1, usage_all: false, row_cache: HashMap::new(), home, home_tab: None, images: Default::default() }
    }

    pub fn select(&mut self, s: Sel) {
        let id = if let Sel::Session(id) = &s { Some(id.clone()) } else { None };
        if s != self.sel {
            // Whatever feed is there now predates this selection (A → None → A would show A's old cards).
            self.sel_feed_version = self.b.feed.read().unwrap().version;
            self.sel_at = Instant::now();
        }
        self.starting = false;
        self.sel = s;
        self.focus_composer = true;
        self.b.select(id);
    }

    /// Runs every repaint, even while the window is hidden (from App::logic): picks up what the backend handed back.
    pub fn poll(&mut self) {
        self.attention = attention(&self.b.snapshot.read().unwrap());
        for (key, text, mut images) in self.b.take_failed_sends() {
            // Never lose typed text or attached images: put them back, before anything added since.
            let d = self.drafts.entry(key.clone()).or_default();
            if d.trim().is_empty() { *d = text; } else if !text.is_empty() { d.push('\n'); d.push_str(&text); }
            if !images.is_empty() { let a = self.attach.entry(key.clone()).or_default(); images.append(a); *a = images; }
            // The new chat never started: put the area choice back for the retry.
            if key == "new" { self.starting = false; if let Some(a) = self.new_pending.take() { if self.new_area.is_empty() { self.new_area = a; } } }
        }
        if let Some(id) = self.b.take_select() {
            if self.starting { self.new_dirs.clear(); }
            self.select(Sel::Session(id));
        }
        while let Ok((target, picked)) = self.dir_rx.try_recv() {
            let add = |list: &mut Vec<String>, cwd: &str| for d in &picked { if !same_dir(d, cwd) && !list.iter().any(|x| same_dir(x, d)) { list.push(d.clone()); } };
            match target {
                None => { let cwd = match &self.sel { Sel::New(p) => p.clone(), _ => String::new() }; add(&mut self.new_dirs, &cwd); }
                Some(id) => {
                    let snap = self.b.snapshot.read().unwrap().clone();
                    let Some(sv) = snap.sessions.iter().find(|x| x.session_id == id) else { continue };
                    let mut list = sv.add_dirs.clone();
                    let before = list.len();
                    add(&mut list, &sv.cwd);
                    if list.len() != before { self.b.set_chat_dirs(&id, list); }
                }
            }
        }
        // Free thumbnails of images that were sent or removed.
        if !self.thumbs.is_empty() {
            let live: HashSet<u64> = self.attach.values().flatten().map(|i| i.uid).collect();
            self.thumbs.retain(|u, _| live.contains(u));
        }
    }

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let mut snap = self.b.snapshot.read().unwrap().clone();
        if self.demo.as_deref() == Some("many") { let mut s = (*snap).clone(); demo_sessions(&mut s); snap = Arc::new(s); }
        if self.demo.as_deref() == Some("max") { let mut s = (*snap).clone(); demo_max(&mut s); snap = Arc::new(s); }
        if self.demo.as_deref() == Some("empty") { let mut s = (*snap).clone(); s.projects.clear(); s.sessions.clear(); s.boards.clear(); s.board_tasks.clear(); snap = Arc::new(s); }
        if let Some(d) = self.demo.as_deref().filter(|d| d.starts_with("board")) { let mut s = (*snap).clone(); demo_board(&mut s, d); snap = Arc::new(s); }
        if self.demo.as_deref() == Some("usage") { let mut s = (*snap).clone(); s.history = Arc::new(crate::history::demo()); snap = Arc::new(s); }
        if self.demo.as_deref() == Some("limit") { let mut s = (*snap).clone(); s.limits.five_hour = Some(Limit { pct: 102.0, resets_at: Some(now_ms() + 47.0 * 60e3), stale: false }); snap = Arc::new(s); }
        ui.ctx().request_repaint_after(Duration::from_secs(30)); // keep "5m ago" labels fresh
        {
            self.shortcuts(ui, &snap);
            self.attention = attention(&snap);
            // A chat, new chat, Dev board or Usage opens in the home view's right panel (the inspector gives way); Esc / ✕ closes it.
            let chat_w = matches!(self.sel, Sel::Session(_) | Sel::New(_) | Sel::Board(_) | Sel::Usage | Sel::Images).then(|| {
                let full = ui.ctx().content_rect();
                let wide = matches!(self.sel, Sel::Board(_) | Sel::Usage | Sel::Images);
                (full.width() * if wide { 0.55 } else { 0.5 }).clamp(420.0, if wide { 900.0 } else { 820.0 }).min((full.width() - 320.0).max(300.0))
            });
            crate::look::init_box_heights(ui.ctx(), &self.prefs.box_h);
            let mut home = std::mem::take(&mut self.home);
            let (b, demo) = (self.b.clone(), self.demo.clone());
            // Filter choices (search, All / Needs me / Working, hide finished, project); `home_layout::build` applies them.
            // The chat shown in the panel is the one highlighted on the left, however it was opened (new chat, phone, remap, link).
            if let Sel::Session(id) = &self.sel { if home.selected() != Some(id.as_str()) && snap.sessions.iter().any(|s| &s.session_id == id) { home.state().sel_chat = Some(id.clone()); } }
            { let st = home.state(); st.search = self.search.clone(); st.hide_done = self.prefs.hide_done; st.project = self.prefs.project.clone();
              st.filter = match self.filter { Filter::All => crate::home_layout::ChatFilter::All, Filter::You => crate::home_layout::ChatFilter::Need, Filter::Busy => crate::home_layout::ChatFilter::Work }; }
            self.condensed = home.state().condensed;
            let home_snap = snap.clone();
            let exit = crate::home::draw(ui, &home_snap, &mut home, &b, demo.as_deref(), chat_w, &mut |ui, slot| match slot {
                crate::home::Slot::Bar => self.home_bar(ui, &snap),
                crate::home::Slot::Filters => self.home_filters(ui, &snap),
                crate::home::Slot::Panel => self.game_panel(ui, &snap),
            });
            // Remember the dragged panel width (double-click = automatic again); written once the drag ends.
            if home.user_w != self.prefs.home_w && !ui.input(|i| i.pointer.any_down()) { self.prefs.home_w = home.user_w; self.prefs.save(); }
            // Same for text box heights (`look::size_grip`).
            let bh = crate::look::box_heights(ui.ctx());
            if bh != self.prefs.box_h && !ui.input(|i| i.pointer.any_down()) { self.prefs.box_h = bh; self.prefs.save(); }
            self.home = home;
            if let Some((id, t)) = self.home_tab.take() { let st = self.home.state(); st.sel_chat = Some(id); st.sel_project = None; st.sel_area = None; st.tab = t; }
            if let Some(c) = self.set_condensed.take() { self.home.state().condensed = c; }
            self.focus_search = false;
            match exit {
                Some(crate::home::Exit::NewChat(p)) => {
                    let p = p.unwrap_or_else(|| self.default_project(&snap));
                    // Preset the new chat's area to the one selected in the tree (same project only).
                    let st = self.home.state();
                    self.new_area = if st.sel_project.as_deref() == Some(p.as_str()) { st.sel_area.clone().unwrap_or_default() } else { String::new() };
                    self.select(Sel::New(p));
                }
                Some(crate::home::Exit::OpenChat(id)) => self.select(Sel::Session(id)),
                Some(crate::home::Exit::RenameProject(p, n)) => self.rename_project = Some((p, n)),
                None => {}
            }
            self.toasts(ui);
            self.add_project_window(ui);
            self.rename_project_window(ui);
            self.logs_window(ui);
            let ctx = ui.ctx();
            self.text_focus_prev = ctx.text_edit_focused();
            self.popup_prev = ctx.any_popup_open() || egui::Popup::is_any_open(ctx);
        }
    }

    /// The home view's right-hand panel: a bar with a title and ✕, then the chat / new chat / Dev board / Usage view.
    fn game_panel(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let sel = self.sel.clone();
        let title = match &sel {
            Sel::Session(_) => String::new(), // its tabs (Chat / Activity / Console / Plan) say it
            Sel::New(_) => "New chat".to_string(),
            Sel::Board(p) => snap.projects.iter().find(|x| &x.path == p).map_or("Dev board".to_string(), |x| format!("Dev board · {}", x.name)),
            Sel::Usage => "Usage".to_string(),
            Sel::Images => "Images".to_string(),
            _ => String::new(),
        };
        egui::Panel::top("game_bar").show_separator_line(false).frame(egui::Frame::new().fill(Color32::from_rgba_unmultiplied(0, 0, 0, 90)).inner_margin(Margin { left: 16, right: 10, top: 6, bottom: 6 })).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).font(semibold(13.0)).color(DIM));
                // A chat's bar also has the inspector's tabs: Activity / Console / Plan swap the panel to that tab for this chat ("Chat" there swaps back).
                if let Sel::Session(id) = &sel {
                    seg_item(ui, "Chat", true, None);
                    for t in crate::home_layout::Tab::ALL { if seg_item(ui, t.label(), false, None).clicked() { self.home_tab = Some((id.clone(), t)); self.select(Sel::None); } }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "✕", Btn::Ghost, false).on_hover_text("Close (Esc)").clicked() { self.select(Sel::None); }
                });
            });
        });
        match sel {
            Sel::Session(id) => self.detail(ui, snap, &id),
            Sel::New(p) => self.new_chat(ui, snap, &p),
            Sel::Board(p) => self.board_view(ui, snap, &p),
            Sel::Usage => self.usage_view(ui, snap),
            Sel::Images => {
                if let Some(d) = self.demo.clone().filter(|d| d.starts_with("images")) { self.images.use_demo(ui.ctx(), d == "images-ref"); }
                for a in self.images.show(ui) {
                    match a {
                        crate::images_view::Action::Open(p) => self.b.open_file(&p),
                        // Jobs are wired to the backend in the next board step.
                        crate::images_view::Action::Run { .. } => self.b.toast("Picture jobs aren't connected yet", true),
                    }
                }
            }
            _ => {}
        }
    }

    /// The home bar's left part: search box, All / Needs me / Working, and the project filter while one is set.
    fn home_filters(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        ui.spacing_mut().item_spacing.x = 8.0;
        let sid = egui::Id::new("home_search_box");
        let focused = ui.memory(|m| m.has_focus(sid));
        input_frame(focused, 9, Margin::symmetric(9, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("⌕").size(15.0).color(DIM));
                let r = ui.add(egui::TextEdit::singleline(&mut self.search).id(sid).frame(egui::Frame::NONE).font(egui::FontId::proportional(13.5)).hint_text("Search chats…  ( / )").desired_width((ui.ctx().content_rect().width() - 1180.0).clamp(80.0, 190.0)));
                if self.focus_search { r.request_focus(); }
                if !self.search.is_empty() && ui.add(egui::Button::new(RichText::new("✕").size(12.0).color(DIM)).frame(false)).on_hover_text("Clear search").clicked() { self.search.clear(); }
            });
        });
        let you = snap.sessions.iter().filter(|s| s.level == Level::You && s.live).count();
        let busy = snap.sessions.iter().filter(|s| s.live && s.level == Level::Busy).count();
        if seg_item(ui, "All", self.filter == Filter::All, None).clicked() { self.filter = Filter::All; }
        if seg_item(ui, "Needs me", self.filter == Filter::You, Some((you, YOU, true))).clicked() { self.filter = Filter::You; }
        if seg_item(ui, "Working", self.filter == Filter::Busy, Some((busy, BUSY, false))).clicked() { self.filter = Filter::Busy; }
        // Only one project shown (picked in the ••• menu): say so here, a click shows all again.
        let cur = self.prefs.project.as_ref().and_then(|p| snap.projects.iter().find(|x| &x.path == p)).map(|p| p.name.clone());
        if let Some(n) = cur { if button(ui, &format!("{n}  ✕"), Btn::Normal, true).on_hover_text("Only this project is shown. Click to show all projects").clicked() { self.prefs.project = None; self.prefs.save(); } }
    }

    /// The home view's bar, right side (drawn right to left, so the first item ends up rightmost): a "•••" menu with the
    /// rarely used items, then Restart to update, Pause all, Usage, Dev board, and the slim plan meters (a click drops the full ones down).
    fn home_bar(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let r = button(ui, "•••", Btn::Ghost, true).on_hover_text("More: view options, sound, phone, add a project, restart");
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(230.0);
            if ui.button(if self.prefs.hide_done { "◉ Hide closed chats" } else { "○ Hide closed chats" }).on_hover_text("Only show chats that are still open").clicked() { self.prefs.hide_done = !self.prefs.hide_done; self.prefs.save(); ui.close(); }
            if ui.button(if self.condensed { "◉ Condense chats" } else { "○ Condense chats" }).on_hover_text("Fold every area's chats into one line").clicked() { self.set_condensed = Some(!self.condensed); ui.close(); }
            let cur = self.prefs.project.as_ref().and_then(|p| snap.projects.iter().find(|x| &x.path == p)).map(|p| p.name.clone());
            ui.menu_button(format!("Show: {}", cur.unwrap_or_else(|| "all projects".into())), |ui| {
                if ui.selectable_label(self.prefs.project.is_none(), "All projects").clicked() { self.prefs.project = None; self.prefs.save(); ui.close(); }
                for p in &snap.projects { if ui.selectable_label(self.prefs.project.as_deref() == Some(p.path.as_str()), &p.name).clicked() { self.prefs.project = Some(p.path.clone()); self.prefs.save(); ui.close(); } }
            });
            ui.separator();
            if ui.button(if self.sel == Sel::Images { "Images (close)" } else { "Images…" }).on_hover_text("Make or change pictures on your ComfyUI").clicked() { self.select(if self.sel == Sel::Images { Sel::None } else { Sel::Images }); ui.close(); }
            if ui.button("+ Add a project…").clicked() { self.add_project = Some(AddProject::default()); ui.close(); }
            if ui.button(if self.prefs.sound { "Sound: on (turn off)" } else { "Sound: off (turn on)" }).on_hover_text("Sound when a session finishes or needs you").clicked() { self.prefs.sound = !self.prefs.sound; self.prefs.save(); ui.close(); }
            ui.separator();
            use crate::phone;
            if phone::running() {
                let url = phone::lan_ip().map(|ip| format!("{ip}:{}", phone::PORT)).unwrap_or_else(|| format!("port {}", phone::PORT));
                ui.label(RichText::new(format!("● Phone server on · {url}")).size(12.5).color(OK));
                if ui.button("Phone: show QR code").clicked() { phone::open_pair_page(phone::PORT); ui.close(); }
                if ui.button("Phone: turn off").clicked() { let _ = phone::set_enabled(&self.b, false); ui.close(); }
            } else {
                if let Some(e) = phone::last_error() { ui.label(RichText::new(e).size(12.5).color(BAD)); }
                if ui.button("Phone: turn on").on_hover_text("Lets your phone on the same Wi-Fi see and answer chats").clicked() { if let Err(e) = phone::set_enabled(&self.b, true) { self.b.toast(e, true); } ui.close(); }
            }
            ui.menu_button(if self.notify.enabled { "Phone alerts: on" } else { "Phone alerts: off" }, |ui| {
                ui.set_min_width(280.0);
                let before = self.notify.clone();
                ui.checkbox(&mut self.notify.enabled, "Send alerts to my phone (ntfy)").on_hover_text("A push when a chat needs you");
                ui.label(RichText::new("ntfy topic URL, e.g. https://ntfy.sh/my-secret-topic").size(12.0).color(DIM));
                ui.add(egui::TextEdit::singleline(&mut self.notify.url).desired_width(260.0).hint_text("https://ntfy.sh/…"));
                ui.checkbox(&mut self.notify.show_names, "Show project and chat names").on_hover_text("Off: the push only says \"A chat needs you\". Names leave this PC when on.");
                ui.checkbox(&mut self.notify.boards, "Also alert on dev board problems");
                if self.notify != before { crate::notify::save(&self.notify); }
            });
            ui.separator();
            if ui.button("Restart Catz Code").on_hover_text("Running chats keep going and reconnect").clicked() { crate::RESTART_CLICKED.store(true, std::sync::atomic::Ordering::SeqCst); ui.close(); }
        });
        if crate::UPDATE_READY.load(std::sync::atomic::Ordering::Relaxed) && button(ui, "Restart to update", Btn::Primary, true).on_hover_text("A newer build is ready. Running chats keep going and reconnect.").clicked() {
            crate::RESTART_CLICKED.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let working = self.b.busy_chat_count();
        if working > 0 && button(ui, &format!("Pause all · {working}"), Btn::Normal, true).on_hover_text("Stop every chat that is working right now").clicked() { self.b.chat_interrupt_all(); }
        let on = self.sel == Sel::Usage;
        if button(ui, "Usage", if on { Btn::Primary } else { Btn::Normal }, true).on_hover_text("Tokens used in the last hour, day, week, month and year").clicked() { self.select(if on { Sel::None } else { Sel::Usage }); }
        let on = matches!(self.sel, Sel::Board(_));
        let todo: usize = snap.boards.iter().filter(|(k, _)| !self.prefs.closed_boards.contains(*k)).map(|(_, b)| b.steps.len() - b.done()).sum();
        let label = if todo > 0 { format!("Dev board · {todo}") } else { "Dev board".into() };
        if button(ui, &label, if on { Btn::Primary } else { Btn::Normal }, true).on_hover_text("Every project's plan as stages of tasks").clicked() {
            if on { self.select(Sel::None); } else { let last = self.board_plan_proj_last.clone(); self.select(Sel::Board(last)); }
        }
        ui.add_space(6.0);
        // Slim plan meters (one thin bar and a percentage each); a click drops the full meters down: rings, tokens left, reset times.
        let lim = &snap.limits;
        let items: Vec<(&str, f64)> = [("5h", &lim.five_hour), ("Week", &lim.seven_day), ("Fable", &lim.fable)].into_iter().filter_map(|(n, l)| l.as_ref().map(|l| (n, l.pct))).collect();
        let w = ui.available_width();
        if w < 110.0 { return; } // no room on a small window: Usage has the numbers
        let fit = (((w - 30.0) / 115.0) as usize).min(items.len()); // each meter is about 110 wide
        let pid = egui::Id::new("home_meters_popup");
        if self.demo.as_deref() == Some("meters") { egui::Popup::open_id(ui.ctx(), pid); }
        let open = egui::Popup::is_id_open(ui.ctx(), pid);
        let r = slim_meters(ui, &items[..fit], open);
        let r = if open { r } else { r.on_hover_text("Plan usage. Click for tokens left and reset times") };
        let max_w = (ui.ctx().content_rect().width() - 40.0).max(200.0);
        egui::Popup::menu(&r).id(pid).align(egui::RectAlign::BOTTOM_END).gap(6.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_max_width(max_w);
            ui.horizontal_wrapped(|ui| { ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0); self.meters(ui, snap); });
        });
    }

    fn shortcuts(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        // Esc navigates back only when you're not typing and no popup/menu is open. egui itself drops a text
        // field's focus on Esc (before this runs), so also look at last frame's focus.
        let ctx = ui.ctx().clone();
        let typing = self.text_focus_prev || ctx.text_edit_focused();
        let popup = self.popup_prev || ctx.any_popup_open() || egui::Popup::is_any_open(&ctx);
        let esc_pressed = ui.input(|i| i.key_pressed(Key::Escape) && !i.modifiers.any());
        if esc_pressed && typing {
            if let Some(f) = ctx.memory(|m| m.focused()) { ctx.memory_mut(|m| m.surrender_focus(f)); }
        }
        let esc = esc_pressed && !typing && !popup && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        let ctrl_n = ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::N));
        if esc { if self.logs.is_some() { self.logs = None; } else if self.add_project.is_some() { self.add_project = None; } else if self.rename_project.is_some() { self.rename_project = None; } else { self.select(Sel::None); } }
        if ctrl_n { let p = self.default_project(snap); self.select(Sel::New(p)); }
        // Single-key shortcuts only when you're not typing, so "/" and "j" still type in the composer.
        if ui.ctx().text_edit_focused() { return; }
        let (slash, j, k) = ui.input_mut(|i| {
            // Match the typed "/" rather than Key::Slash: on many layouts it's Shift+7.
            let slash = i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t == "/"));
            // Eat it, or the search box (focused this frame) would type the slash too.
            if slash { i.events.retain(|e| !matches!(e, egui::Event::Text(t) if t == "/") && !matches!(e, egui::Event::Key { key: Key::Slash, .. })); }
            (slash, i.consume_key(egui::Modifiers::NONE, Key::J), i.consume_key(egui::Modifiers::NONE, Key::K))
        });
        if slash { self.focus_search = true; }
        if j != k {
            // Home view: walk the chats in the order the tree draws them (what is visible after search, filters and folds).
            let order = self.home.order.clone();
            let panel = matches!(self.sel, Sel::Session(_));
            let now = match &self.sel { Sel::Session(id) => Some(id.clone()), _ => self.home.selected().map(str::to_string) };
            let cur = now.and_then(|id| order.iter().position(|x| *x == id));
            let next = match cur { Some(i) if j => (i + 1).min(order.len().saturating_sub(1)), Some(i) => i.saturating_sub(1), None if j => 0, None => order.len().saturating_sub(1) };
            if let Some(id) = order.get(next).cloned() {
                let st = self.home.state(); st.sel_chat = Some(id.clone()); st.scroll_to = Some(id.clone());
                if panel { self.select(Sel::Session(id)); self.focus_composer = false; }
            }
        }
    }

    fn default_project(&self, snap: &Snapshot) -> String {
        if let Some(p) = &self.prefs.project { return p.clone(); }
        if snap.projects.iter().any(|p| p.path == self.prefs.new_project) { return self.prefs.new_project.clone(); }
        snap.projects.first().map(|p| p.path.clone()).unwrap_or_default()
    }

    fn meters(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let lim = &snap.limits;
        let now = now_ms();
        let counted = |w: &crate::usage::Window| w.input + w.output + w.cache_write;
        let limit_tile = |ui: &mut egui::Ui, label: &str, l: &Limit, window: f64, extra: &mut dyn FnMut(&mut egui::Ui), tip: String, used_tokens: Option<u64>| {
            let pace = projection(l, window, now);
            // Claude doesn't report the cap in tokens: estimate it from tokens counted so far (input + output + cache writes) and the reported percentage.
            let left = used_tokens.filter(|u| !l.stale && l.pct >= 3.0 && *u > 0).map(|u| { let total = u as f64 * 100.0 / l.pct; (total - u as f64).max(0.0) as u64 });
            let tip = match left { Some(t) => format!("{tip}\nRoughly {} tokens left (estimated from this window's usage and the percentage).", fmt_tokens(t)), None => tip };
            meter_tile(ui, false, |ui| {
                ring(ui, l.pct, 42.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.horizontal(|ui| { ui.spacing_mut().item_spacing.x = 6.0; ui.label(RichText::new(label).size(11.5).color(DIM)); extra(ui); });
                    // The server reports a little over 100% once the limit is hit (the last request overshoots); show that as "limit reached".
                    let full = !l.stale && l.pct >= 100.0;
                    big_value(ui, &format!("{}", (l.pct.round() as i64).clamp(0, 100)), "%", 19.0);
                    if let (Some(t), false) = (left, full) { ui.label(RichText::new(format!("~{} tokens left", fmt_tokens(t))).size(11.0).color(TEXT)); }
                    let sub = match (l.stale, l.resets_at) { (true, _) => "just reset".to_string(), (_, Some(r)) if full => format!("limit reached · resets in {}", until(r)), (_, None) if full => "limit reached".to_string(), (_, Some(r)) => format!("resets in {}", until(r)), _ => String::new() };
                    match (pace, l.resets_at) {
                        (Some(Pace::Full(t)), Some(r)) => { ui.label(RichText::new(format!("full in ~{} · resets {}", until(t), until(r))).size(11.0).color(YOU)); }
                        _ => { ui.label(RichText::new(sub).size(11.0).color(DIM2)); }
                    }
                });
            }).on_hover_text(match pace {
                Some(Pace::Full(t)) => format!("{tip}
At your pace so far this window you'll hit the limit in ~{}, before it resets.", until(t)),
                Some(Pace::AtReset(p)) => format!("{tip}
At your pace so far this window: ~{}% when it resets.", p.round() as i64),
                None => tip,
            });
        };
        match (&lim.five_hour, &lim.seven_day) {
            (None, None) => {
                meter_tile(ui, true, |ui| { ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new("Plan limits").size(11.5).color(DIM));
                    ui.label(RichText::new("Waiting for a session to report…").size(12.5).color(DIM2));
                }); }).on_hover_text("Plan limits come from Claude Code's status line. They appear after any session refreshes its status line.");
            }
            (a, b) => {
                if let Some(l) = a { limit_tile(ui, "Plan · 5-hour", l, FIVE_HOUR_MS, &mut |_| {}, "Your plan's 5-hour usage window".into(), Some(counted(&snap.usage.last5h))); }
                if let Some(l) = b { limit_tile(ui, "Plan · weekly", l, WEEK_MS, &mut |_| {}, "Your plan's weekly usage window".into(), Some(counted(&snap.usage.last7d))); }
            }
        }
        // Fable has its own weekly limit; ↻ makes a tiny Fable request to read it.
        let fable_tip = match (&snap.fable_error, lim.fable_seen_at) {
            (Some(e), _) => format!("Fable weekly limit. Last check failed: {e}"),
            (_, Some(t)) => format!("Fable weekly limit, checked {}", ago(t)),
            _ => "Fable weekly limit".into(),
        };
        let checking = snap.fable_checking;
        let b = self.b.clone();
        let mut refresh = |ui: &mut egui::Ui| {
            if checking { ui.add(egui::Spinner::new().size(11.0)); }
            else if tiny_button(ui, "↻").on_hover_text("Check Fable usage now (a tiny Fable request, ~800 tokens)").clicked() {
                let b = b.clone();
                std::thread::spawn(move || { if let Some(e) = b.check_fable() { b.toast(format!("Fable check failed: {e}"), true); } else { b.toast("Fable usage updated", false); } });
            }
        };
        match &lim.fable {
            Some(l) => limit_tile(ui, "Fable · weekly", l, WEEK_MS, &mut refresh, fable_tip, None),
            None => {
                let (msg, col) = match &snap.fable_error { Some(e) => (cut(e, 60), BAD), None if checking => ("Checking…".to_string(), DIM), None => ("Not read yet".to_string(), DIM) };
                meter_tile(ui, true, |ui| { ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.horizontal(|ui| { ui.spacing_mut().item_spacing.x = 6.0; ui.label(RichText::new("Fable · weekly").size(11.5).color(DIM)); refresh(ui); });
                    ui.label(RichText::new(msg).size(12.5).color(col));
                }); }).on_hover_text(fable_tip);
            }
        }
        let u = &snap.usage;
        meter_tile(ui, true, |ui| { ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(RichText::new("Tokens · last 5h").size(11.5).color(DIM));
            big_value(ui, &fmt_tokens(u.last5h.output), " out", 19.0);
            ui.label(RichText::new(format!("{} requests · {} cached", u.last5h.requests, fmt_tokens(u.last5h.cache_read))).size(11.0).color(DIM2));
        }); }).on_hover_text(format!("Last 5h by model:\n{}\n\nToday: {} out · {} requests", u.by_model_5h.iter().map(|(m, n)| format!("{}: {}", pretty_model(m), fmt_tokens(*n))).collect::<Vec<_>>().join("\n"),
            fmt_tokens(u.today.output), u.today.requests));
        meter_tile(ui, true, |ui| { ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(RichText::new("Last 24h").size(11.5).color(DIM));
                ui.label(RichText::new(fmt_tokens(u.hourly.iter().sum())).size(11.5).color(TEXT));
            });
            sparkline(ui, &u.hourly);
        }); }).on_hover_text(format!("Output tokens per hour, last 24h · {} out since midnight", fmt_tokens(u.today.output)));
    }

    // ---------- new chat ----------
    fn new_chat(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str) {
        let key = "new".to_string();
        let mut project = project.to_string();
        let mut model = self.prefs.model.clone();
        let mut mode = self.prefs.mode.clone();
        let mut effort = self.new_effort.clone();
        let mut area = self.new_area.clone();
        let pname = snap.projects.iter().find(|p| p.path == project).map(|p| p.name.clone()).unwrap_or_else(|| if project.is_empty() { "a project".into() } else { basename(&project) });
        let mut sent = false;
        let mut dir_act = DirAct::None;
        egui::Panel::bottom("nc_composer").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 22, right: 22, top: 8, bottom: 16 })).show(ui, |ui| {
            let w = ui.available_width().min(860.0);
            let pad = ((ui.available_width() - w) / 2.0).max(0.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    if self.starting {
                        // The send is in flight; take_select switches to the new chat, a failure puts the text back.
                        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::same(12)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| { avatar(ui, 22.0, true); ui.label(RichText::new("Claude is starting").font(semibold(13.0)).color(DIM)); dots(ui); });
                        });
                        ui.add_space(8.0);
                    }
                    let projects = &snap.projects;
                    let (pr, mo, md, da, ef, area) = (&mut project, &mut model, &mut mode, &mut dir_act, &mut effort, &mut area);
                    let nd = self.new_dirs.clone();
                    sent = !self.starting && self.composer(ui, &key, false, false, |ui| {
                        *da = folders_combo(ui, "nc_proj", pr, &nd, projects, true);
                        let names: Vec<&str> = snap.topics.roots(pr).iter().map(|n| n.name.as_str()).collect();
                        if !names.is_empty() {
                            let al = if area.is_empty() { "Area: auto".to_string() } else { format!("Area: {area}") };
                            egui::ComboBox::from_id_salt("nc_area").selected_text(al).show_ui(ui, |ui| {
                                if ui.selectable_label(area.is_empty(), "Auto (suggested from the title)").clicked() { area.clear(); }
                                for n in names { if ui.selectable_label(area.eq_ignore_ascii_case(n), n).clicked() { *area = n.to_string(); } }
                            });
                        }
                        let dflt = default_model_label(pr);
                        let ml = if mo.is_empty() { dflt.as_str() } else { MODELS.iter().find(|m| m.0 == mo.as_str()).map_or("Default model", |m| m.1) };
                        egui::ComboBox::from_id_salt("nc_model").selected_text(ml).show_ui(ui, |ui| {
                            for (v, l) in MODELS { if ui.selectable_label(mo.as_str() == v, if v.is_empty() { dflt.as_str() } else { l }).clicked() { *mo = v.into(); } }
                        });
                        let dl = MODES.iter().find(|m| m.0 == md.as_str()).map_or("Auto permissions", |m| m.1);
                        egui::ComboBox::from_id_salt("nc_mode").selected_text(dl).show_ui(ui, |ui| {
                            for (v, l) in MODES { if ui.selectable_label(md.as_str() == v, l).clicked() { *md = v.into(); } }
                        });
                        let el = EFFORTS.iter().find(|e| e.0 == ef.as_str() && !e.0.is_empty()).map_or("Effort", |e| e.1.trim_end_matches(" effort"));
                        egui::ComboBox::from_id_salt("nc_effort").selected_text(el).show_ui(ui, |ui| {
                            for (v, l) in EFFORTS { if ui.selectable_label(ef.as_str() == v, l).clicked() { *ef = v.into(); } }
                        });
                    });
                });
            });
        });
        self.new_effort = effort;
        self.new_area = area;
        if model != self.prefs.model || mode != self.prefs.mode { self.prefs.model = model; self.prefs.mode = mode; self.prefs.save(); }
        match dir_act {
            DirAct::Add => self.pick_folders(ui.ctx(), None),
            DirAct::Set(main, extras) => { if main != project { self.new_area.clear(); } if main != project && !self.prefs.model.is_empty() { self.prefs.model.clear(); self.prefs.save(); } project = main; self.new_dirs = extras; }
            DirAct::None => {}
        }
        if sent {
            let text = self.drafts.get(&key).cloned().unwrap_or_default();
            let model = Some(self.prefs.model.clone()).filter(|m| !m.is_empty());
            // A model picked for one chat must not carry over to the next new chat (e.g. another project).
            if !self.prefs.model.is_empty() { self.prefs.model.clear(); self.prefs.save(); }
            self.drafts.remove(&key);
            let images = self.attach.remove(&key).unwrap_or_default();
            self.starting = true;
            let area = std::mem::take(&mut self.new_area);
            self.new_pending = Some(area.clone());
            let effort = Some(std::mem::take(&mut self.new_effort)).filter(|e| !e.is_empty());
            self.b.chat_send_area(None, &text, images, Some(&project), Some(self.prefs.mode.clone()), model, self.new_dirs.clone(), effort, area, &key);
        }
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin::symmetric(22, 0))).show(ui, |ui| {
            ui.add_space(((ui.available_height() - 250.0) / 2.0).max(24.0));
            ui.vertical_centered(|ui| {
                logo_widget(ui, 64.0, self.starting);
                ui.add_space(12.0);
                ui.label(RichText::new(format!("What are we working on in {pname}?")).font(semibold(24.0)).color(TEXT));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let text_w = ui.painter().layout_no_wrap(format!("Claude works in {project}"), egui::FontId::proportional(12.5), DIM).size().x + 12.0;
                    ui.add_space(((ui.available_width() - text_w) / 2.0).max(0.0));
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new("Claude works in").size(12.5).color(DIM));
                    ui.label(RichText::new(if project.is_empty() { "(no folder)" } else { project.as_str() }).family(egui::FontFamily::Monospace).size(12.0).color(TEXT).background_color(white(0.05)));
                });
                if !self.new_dirs.is_empty() {
                    let more = format!("and {}", self.new_dirs.join(", "));
                    ui.add(egui::Label::new(RichText::new(more).family(egui::FontFamily::Monospace).size(11.5).color(DIM)).truncate());
                }
                ui.add_space(18.0);
                // Suggestion pills, two centred rows.
                for row in SUGGEST.chunks(2) {
                    let widths: f32 = row.iter().map(|s| ui.painter().layout_no_wrap(s.to_string(), egui::FontId::proportional(12.5), DIM).size().x + 26.0).sum::<f32>() + 8.0;
                    ui.horizontal(|ui| {
                        ui.add_space(((ui.available_width() - widths) / 2.0).max(0.0));
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for s in row {
                            if suggestion(ui, s).clicked() && !self.starting {
                                let d = self.drafts.entry(key.clone()).or_default();
                                if d.trim().is_empty() { *d = s.to_string(); }
                                self.focus_composer = true;
                            }
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        });
        if let Sel::New(p) = &self.sel { if *p != project { self.prefs.new_project = project.clone(); self.prefs.save(); self.sel = Sel::New(project); } }
    }

    // ---------- token usage ----------
    /// Token history: a tile per range (last hour / 24 hours / 7 days / 30 days / 12 months), a bar chart of the picked one, its breakdown.
    fn usage_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        use crate::history::{Bar, total};
        use crate::usage::Window;
        let h = &snap.history;
        let all = self.usage_all;
        let val = |w: &Window| if all { w.input + w.output + w.cache_read + w.cache_write } else { w.output };
        let unit = if all { " tokens" } else { " out" };
        let hour: Vec<Bar> = snap.usage.last_hour.iter().enumerate().map(|(i, w)| {
            let m = (11 - i) * 5;
            Bar { label: if m == 0 { "now".into() } else { format!("-{m}m") }, tip: if m == 0 { "Last 5 minutes".into() } else { format!("{m}–{} min ago", m + 5) }, w: w.clone() }
        }).collect();
        let ranges: [(&str, &str, &[Bar]); 5] = [("Last hour", "per 5 minutes", &hour), ("Last 24 hours", "per hour", &h.hours24), ("Last 7 days", "per day", &h.days7), ("Last 30 days", "per day", &h.days30), ("Last 12 months", "per month", &h.months12)];
        egui::ScrollArea::vertical().id_salt("usage").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(22, 18)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Token usage").font(bold(21.0)).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if chip(ui, "All tokens", all, None).on_hover_text("Input + output + cache write + cache read").clicked() { self.usage_all = true; }
                        if chip(ui, "Output", !all, None).on_hover_text("Tokens Claude wrote").clicked() { self.usage_all = false; }
                    });
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    if !h.loaded { ui.add(egui::Spinner::new().size(12.0)); }
                    let off = crate::history::local_offset_ms();
                    let note = match h.since {
                        _ if !h.loaded => "Reading your transcripts for the first time…".to_string(),
                        Some(t) => format!("Counted since {}. Claude Code deletes transcripts after about 30 days; Catz Code keeps these totals.", crate::history::fmt_day(t, off)),
                        None => "No usage counted yet.".to_string(),
                    };
                    ui.add(egui::Label::new(RichText::new(note).size(12.0).color(DIM)).wrap()); // wraps in the home view's narrower side panel
                });
                ui.add_space(14.0);
                let gap = 10.0;
                let tw = ((ui.available_width() - gap * 4.0) / 5.0).max(112.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                    for (i, (label, _, bars)) in ranges.iter().enumerate() {
                        let w = total(bars);
                        let note = if all { format!("{} requests", w.requests) } else { format!("{} in · {} requests", fmt_tokens(w.input + w.cache_write + w.cache_read), w.requests) };
                        if range_tile(ui, tw, label, &fmt_tokens(val(&w)), unit, &note, self.usage_range == i).clicked() { self.usage_range = i; }
                    }
                });
                ui.add_space(18.0);
                let (label, per, bars) = ranges[self.usage_range.min(4)];
                caps(ui, &format!("{label} · {} {per}", if all { "all tokens" } else { "output tokens" }), DIM);
                ui.add_space(6.0);
                let data: Vec<(String, String, u64)> = bars.iter().map(|b| (b.label.clone(), format!("{}\n{}{unit} · {} requests", b.tip, fmt_tokens(val(&b.w)), b.w.requests), val(&b.w))).collect();
                bar_chart(ui, egui::Id::unique(("usage-chart", self.usage_range)), &data, 230.0, fmt_tokens);
                ui.add_space(16.0);
                let w = total(bars);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                    let sw = 150.0;
                    stat_tile(ui, sw, "Output", &fmt_tokens(w.output), "written", ACCENT2).on_hover_text("Tokens Claude wrote");
                    stat_tile(ui, sw, "Input", &fmt_tokens(w.input), "new", BUSY).on_hover_text("New, uncached input tokens");
                    stat_tile(ui, sw, "Cache write", &fmt_tokens(w.cache_write), "", PINK).on_hover_text("Input written to the prompt cache");
                    stat_tile(ui, sw, "Cache read", &fmt_tokens(w.cache_read), "", CYAN).on_hover_text("Earlier context read back from the prompt cache each turn");
                    stat_tile(ui, sw, "Requests", &w.requests.to_string(), "", DIM).on_hover_text("Model responses");
                });
            });
        });
    }

    // ---------- dev board ----------
    /// One project's board (`<project>/BOARD.md`) as a pipeline, with a tab per board on top.
    /// `project` "" = the first board with work left; a path without a board = the "plan a new board" screen for it.
    fn board_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str) {
        let model = Some(self.prefs.model.clone()).filter(|m| !m.is_empty());
        let mode = Some(self.prefs.mode.clone());
        // Tabs go in project order (the maps have none).
        let with: Vec<(usize, &Project, &Arc<crate::board::Board>)> = snap.projects.iter().enumerate().filter(|(_, p)| !self.prefs.closed_boards.contains(&p.path)).filter_map(|(i, p)| snap.boards.get(&p.path).map(|b| (i, p, b))).collect();
        let cur: String = if !project.is_empty() { project.to_string() } else { with.iter().find(|x| x.2.done() < x.2.steps.len()).or(with.first()).map(|x| x.1.path.clone()).unwrap_or_default() };
        let pname = snap.projects.iter().find(|p| p.path == cur).map(|p| p.name.clone()).unwrap_or_else(|| basename(&cur));
        if with.iter().any(|x| x.1.path == cur) { self.board_plan_proj_last = cur.clone(); }
        let mut go: Option<String> = None;
        egui::ScrollArea::vertical().id_salt(("board", &cur)).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(22, 18)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for (i, p, b) in &with {
                        // Badge: tasks waiting on the user (yellow), else the ones running (blue).
                        let badge = snap.board_tasks.get(&p.path).and_then(|t| {
                            use crate::board::TaskState as T;
                            let you = t.values().filter(|x| matches!(x.state, T::NeedsYou | T::Failed | T::Check)).count();
                            let run = t.values().filter(|x| x.state == T::Running).count();
                            if you > 0 { Some((you, YOU)) } else if run > 0 { Some((run, BUSY)) } else { None }
                        });
                        if board_tab(ui, &p.name, PROJECT_COLORS[*i % PROJECT_COLORS.len()], b.done(), b.steps.len(), p.path == cur, badge).on_hover_text(&p.path).clicked() { go = Some(p.path.clone()); }
                    }
                    let without: Vec<&Project> = snap.projects.iter().filter(|p| !snap.boards.contains_key(&p.path)).collect();
                    let closed: Vec<&Project> = snap.projects.iter().filter(|p| snap.boards.contains_key(&p.path) && self.prefs.closed_boards.contains(&p.path)).collect();
                    if !without.is_empty() || !closed.is_empty() {
                        let mut reopen: Option<String> = None;
                        egui::ComboBox::from_id_salt("board_new").selected_text("+ New board").show_ui(ui, |ui| {
                            for p in without { if ui.selectable_label(p.path == cur, &p.name).clicked() { go = Some(p.path.clone()); } }
                            if !closed.is_empty() {
                                ui.label(RichText::new("Closed boards").size(11.5).color(DIM2));
                                for p in closed { if ui.selectable_label(false, format!("Reopen {}", p.name)).on_hover_text(&p.path).clicked() { reopen = Some(p.path.clone()); } }
                            }
                        });
                        if let Some(p) = reopen { self.prefs.closed_boards.remove(&p); self.prefs.save(); go = Some(p); }
                    }
                });
                ui.add_space(18.0);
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
                    caps(ui, if has { "Plan more steps" } else { "Plan with Claude" }, DIM);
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
    fn pipeline(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, b: &crate::board::Board, mode: &Option<String>, model: &Option<String>) {
        use crate::board::{Status, TaskState as T};
        use BoardAct as Act;
        let writable = b.errors.is_empty();
        let tasks = snap.board_tasks.get(&p.path);
        let state = |id: u32| tasks.and_then(|t| t.get(&id)).map(|t| t.state).unwrap_or_else(|| crate::board::task_state(b.step(id).map_or(Status::Todo, |s| s.status), b.stage_of(id).is_some_and(|i| b.stage_locked(i)), None));
        let n = b.stages.len();
        let auto = &snap.board_auto;
        let auto_on = auto.on.contains(&p.path);
        // Starts that wait for the limit pause to end.
        let held: &[u32] = auto.held.get(&p.path).map_or(&[], |v| v.as_slice());
        let at_or_in = |ts: f64| { let w = crate::util::clock_or_in(ts); if w.starts_with("in ") { w } else { format!("at {w}") } };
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
                T::Check => ("Its chat ended without marking the step done".into(), YOU),
                T::Paused => (match auto.resume_at.get(&p.path).and_then(|m| m.get(&id)) { Some(t) => format!("Hit the usage limit · continues by itself {}", at_or_in(*t)), None => sess.map(|s| s.label.clone()).unwrap_or_else(|| "Its chat hit the usage limit".into()) }, YOU),
                T::Ready | T::Waiting if held.contains(&id) => (match crate::board::queue_time(auto.pause) { Some(t) => format!("Queued · starts {} (limit reset)", at_or_in(t)), None => "Queued · starts by itself when the pause ends".into() }, YOU),
                T::Running if sid.is_none() => ("Marked in progress by hand: no board chat to open".into(), DIM),
                T::Waiting => (format!("Waits on {}", b.waits_on(id, |y| b.is_working(y))), DIM2),
                _ => (String::new(), DIM),
            };
            let mut acts: Vec<(&'static str, Btn, Act, &'static str)> = match ts {
                T::Done => vec![("Open chat", Btn::Normal, Act::Open, "The chat that worked on this step")],
                T::Running => vec![("Open chat", Btn::Normal, Act::Open, "The chat working on this step")],
                T::NeedsYou => vec![("Answer", Btn::Primary, Act::Open, "Open its chat: it's waiting for you")],
                T::Failed => vec![("Retry", Btn::Primary, Act::Retry, "Tell the same chat to carry on from where it stopped"), ("Open chat", Btn::Normal, Act::Open, "See what went wrong")],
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
            if matches!(ts, T::Running | T::NeedsYou | T::Failed | T::Check | T::Paused) { acts.push(("Resolve", Btn::Normal, Act::Resolve, "Open a new chat that checks what's really finished, completes the rest and ticks the step off. Works even while another chat is on it")); }
            acts.push(if ts == T::Done { ("Mark not done", Btn::Ghost, Act::Set(Status::Todo), "Put this step back to do") } else { ("Mark done", Btn::Ghost, Act::Set(Status::Done), "Tick this step off yourself") });
            acts.push(("Delete", Btn::Ghost, Act::Delete, "Take this step off the board (removes it from BOARD.md)"));
            (note, note_col, acts)
        };
        let mut hit: Option<(u32, Act)> = None;

        // Title
        let mut intro = b.intro.lines();
        let plan = intro.next().unwrap_or("").trim_start_matches("Board:").trim();
        let notes = intro.collect::<Vec<_>>().join("\n");
        let pcol = PROJECT_COLORS[snap.projects.iter().position(|x| x.path == p.path).unwrap_or(0) % PROJECT_COLORS.len()];
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 5.0, pcol);
            ui.label(RichText::new(p.name.to_uppercase()).font(bold(14.0)).color(pcol));
            ui.label(RichText::new(&p.path).size(11.5).color(DIM2));
        });
        ui.add_space(2.0);
        let t = ui.add(egui::Label::new(RichText::new(if plan.is_empty() { p.name.as_str() } else { plan }).font(bold(21.0)).color(TEXT)).wrap());
        if !notes.trim().is_empty() { t.on_hover_text(notes.trim()); }
        ui.horizontal(|ui| {
            let (done, total) = (b.done(), b.steps.len());
            let count = |f: &dyn Fn(T) -> bool| b.steps.iter().filter(|s| f(state(s.id))).count();
            let (run_n, you_n) = (count(&|t| t == T::Running), count(&|t| matches!(t, T::NeedsYou | T::Failed | T::Check)));
            ui.label(RichText::new(format!("{done} of {total} done")).font(semibold(12.5)).color(if total > 0 && done == total { OK } else { DIM }));
            if run_n > 0 { ui.label(RichText::new(format!("· {run_n} running")).size(12.5).color(BUSY)); }
            if you_n > 0 { ui.label(RichText::new(format!("· {you_n} need{} you", if you_n == 1 { "s" } else { "" })).size(12.5).color(YOU)); }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let file = crate::board::path_for(&p.path).to_string_lossy().to_string();
                if button(ui, "Close board", Btn::Ghost, true).on_hover_text("Take this board off the Dev board. BOARD.md stays in the project; reopen it from \"+ New board\".").clicked() {
                    if auto_on { self.b.board_auto_set(&p.path, false, mode.clone(), model.clone()); }
                    self.prefs.closed_boards.insert(p.path.clone()); self.prefs.save(); self.board_plan_proj_last.clear();
                    self.select(Sel::Board(String::new()));
                }
                if button(ui, "Open file", Btn::Ghost, true).on_hover_text(&file).clicked() { self.b.open_file(&file); }
                if writable && (total > 0 || b.staged) {
                    if button(ui, "Clear all", Btn::Ghost, true).on_hover_text("Remove every step and stage from BOARD.md; the title and notes at the top stay").clicked() { self.board_clear = Some((p.path.clone(), false)); }
                    if done > 0 && button(ui, "Clear done", Btn::Ghost, true).on_hover_text("Remove the finished steps from BOARD.md, and stages left with no step; the rest stay").clicked() { self.board_clear = Some((p.path.clone(), true)); }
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
            });
        });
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
            ui.add_space(8.0);
            egui::Frame::new().fill(alpha(YOU, 0.08)).stroke(Stroke::new(1.0, alpha(YOU, 0.35))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 7)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                    let head = match pz.until.map(crate::util::clock_or_in) { Some(w) if w.starts_with("in ") => format!("Paused: resets {w}"), Some(w) => format!("Paused until {w}"), None => "Paused until the limit resets".into() };
                    ui.label(RichText::new(head).font(semibold(12.5)).color(YOU));
                    ui.label(RichText::new(format!("The {} limit is at {}%. Nothing new starts; running chats keep going.", if pz.weekly { "weekly" } else { "5-hour" }, pz.pct.round() as i64)).size(12.5).color(TEXT));
                    if !held.is_empty() { ui.label(RichText::new(format!("{} task{} on this board start{} then.", held.len(), if held.len() == 1 { "" } else { "s" }, if held.len() == 1 { "s" } else { "" })).size(12.5).color(DIM)); }
                    if button(ui, "Start now anyway", Btn::Normal, true).on_hover_text("Stop waiting for this limit: waiting starts go now, and new ones start right away until it resets").clicked() { self.b.board_start_anyway(); }
                    if !held.is_empty() && button(ui, "Don't start them", Btn::Ghost, true).on_hover_text("Forget the starts that are waiting on this board").clicked() { self.b.board_unhold(&p.path); }
                });
            });
        }
        ui.add_space(18.0);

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
            ui.add_space(12.0);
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
                Act::Anyway => self.b.board_start_anyway(),
                Act::Set(s) => self.b.board_set(&p.path, id, s),
            }
        }
    }

    /// The board as a metro map: `board_metro::build` lays the steps out (column = how deep its needs go, a chain stays on one row).
    /// Station ring in the state colour (filled = done, dashed = waiting), name above, action or "waits on" chips below; the line
    /// out of a station takes that station's state (green solid = done, blue moving dashes = running, dashed = not finished).
    /// A clicked station lights up what it needs and what it unlocks and dims the rest; its prompt opens below the map.
    #[allow(clippy::too_many_arguments)]
    fn metro_view(&mut self, ui: &mut egui::Ui, p: &Project, b: &crate::board::Board, state: &dyn Fn(u32) -> crate::board::TaskState, info: &dyn Fn(u32, crate::board::TaskState) -> (String, Color32, Vec<(&'static str, Btn, BoardAct, &'static str)>), pick: Option<u32>, lit_pick: Option<u32>, writable: bool, hit: &mut Option<(u32, BoardAct)>, snap: &Snapshot) {
        use crate::board::TaskState as T;
        use egui::{pos2, vec2, Pos2, Shape};
        let held: &[u32] = snap.board_auto.held.get(&p.path).map_or(&[], |v| v.as_slice());
        let g = crate::board_metro::Geom { row_h: 78.0, hit_w: 172.0, hit_h: 72.0, ..Default::default() };
        let raw: Vec<(u32, Vec<u32>)> = b.steps.iter().map(|s| (s.id, b.needs(s.id))).collect();
        let m = crate::board_metro::build(&crate::board_metro::reduce(&raw), &g);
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
            let (rect, bg) = ui.allocate_exact_size(vec2(m.size.x.max(ui.available_width()), m.size.y.max(110.0)), Sense::click());
            bg_clicked = bg.clicked();
            let o = rect.min.to_vec2();
            let painter = ui.painter_at(rect);
            let mut moving = false;
            // Lines first, stations over them.
            for e in &m.edges {
                let fs = state(e.from);
                let lit_line = on(e.from) && on(e.to);
                let strong = lit_pick.is_some() && lit_line;
                let base = match fs { T::Done => OK, T::Running => BUSY, T::Ready => alpha(TEXT, 0.7), s => task_color(s) };
                let stroke = Stroke::new(if strong { 4.5 } else { 3.0 }, if lit_line { alpha(base, 0.85) } else { alpha(base, 0.12) });
                let pts: Vec<Pos2> = e.path.iter().map(|q| *q + o).collect();
                match fs {
                    T::Done => { painter.add(Shape::line(pts, stroke)); }
                    T::Running => { moving = true; painter.extend(Shape::dashed_line_with_offset(&pts, stroke, &[9.0], &[6.0], -t * 22.0)); }
                    _ => { painter.extend(Shape::dashed_line(&pts, stroke, 3.0, 7.0)); }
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
                let col = task_color(ts);
                let d = |c: Color32| if on(n.id) { c } else { alpha(c, 0.22) };
                let c = n.center + o;
                let r = ui.interact(n.hit.translate(o), ui.id().with(("metro", n.id)), Sense::click());
                if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                if r.clone().on_hover_text(format!("{}. {}", st.id, st.title)).clicked() { clicked = Some(n.id); }
                // Ring
                if pick == Some(n.id) { painter.circle_stroke(c, 14.0, Stroke::new(2.0, white(0.35))); }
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
                job.append(&format!("{}  ", st.id), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: d(DIM2), ..Default::default() });
                job.append(&st.title, 0.0, egui::TextFormat { font_id: if quiet { egui::FontId::proportional(12.5) } else { semibold(12.5) }, color: d(if quiet { DIM } else { TEXT }), ..Default::default() });
                let spent = snap.tokens.step_total(&p.path, n.id);
                if spent > 0 { job.append(&format!("  {}", crate::util::fmt_tokens(spent)), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(11.0), color: d(DIM2), ..Default::default() }); }
                job.wrap = egui::text::TextWrapping { max_width: g.hit_w, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let gal = painter.layout_job(job);
                let tr = egui::Rect::from_min_size(pos2(c.x - gal.size().x / 2.0, c.y - 17.0 - gal.size().y), gal.size());
                painter.rect_filled(tr.expand2(vec2(4.0, 1.0)), 4.0, BG);
                painter.galley(tr.min, gal, TEXT);
                // Below: what it waits on, or what to do
                let by = c.y + 17.0;
                let small = egui::FontId::proportional(11.5);
                if ts == T::Waiting {
                    let open = b.waits_list(n.id, |y| b.is_working(y));
                    let shown: Vec<(String, Color32)> = open.iter().take(4).map(|(x, f)| (match f { Some(f) => format!("{x}: {}", cut(f, 18)), None => x.to_string() }, task_color(state(*x)))).chain((open.len() > 4).then(|| (format!("+{}", open.len() - 4), DIM2))).collect();
                    let lead = painter.layout_no_wrap("waits on".into(), small.clone(), d(DIM2));
                    let chips: Vec<_> = shown.iter().map(|(s, cc)| (painter.layout_no_wrap(s.clone(), semibold(11.0), d(*cc)), *cc)).collect();
                    let total = lead.size().x + chips.iter().map(|(g, _)| g.size().x + 14.0).sum::<f32>();
                    let mut x = c.x - total / 2.0;
                    painter.rect_filled(egui::Rect::from_min_size(pos2(x - 4.0, by - 1.0), vec2(total + 8.0, 18.0)), 4.0, BG);
                    painter.galley(pos2(x, by + 9.0 - lead.size().y / 2.0), lead.clone(), DIM2);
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
                    let pr = egui::Rect::from_center_size(pos2(c.x, by + 9.0), vec2(gl.size().x + 18.0, 18.0));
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
    fn board_detail(&mut self, ui: &mut egui::Ui, snap: &Snapshot, p: &Project, st: &crate::board::Step, ts: crate::board::TaskState, note: &str, note_col: Color32, acts: &[(&'static str, Btn, BoardAct, &'static str)], writable: bool, hit: &mut Option<(u32, BoardAct)>) {
        use {crate::board::TaskState as T, BoardAct as Act};
        ui.add_space(6.0);
        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0, alpha(ACCENT, 0.45))).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(12, 10)).outer_margin(Margin { left: 14, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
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
                            ui.add(egui::Label::new(RichText::new(format!("{}. {}", st.id, st.title)).font(semibold(15.0)).color(TEXT)).wrap());
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                pill(ui, task_word(ts), task_color(ts), !matches!(ts, T::Ready | T::Waiting));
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
            if let Some(g) = snap.board_auto.checks.get(&p.path).and_then(|m| m.get(&st.id)) {
                use crate::board::CheckPhase as P;
                ui.add_space(8.0);
                let failed = g.result.as_ref().is_some_and(|r| !r.passed());
                let (word, col) = match &g.phase { P::Running => ("Check running", BUSY), P::Passed => ("Check passed", OK), P::Fixing => ("Check failed, fix sent to the chat", YOU), P::Retrying => ("Check failed, started again one level up", YOU), P::Waiting => ("Check failed outside this step's files, waiting for other chats", YOU), P::Paused(_) => ("Check needs you", BAD) };
                egui::Frame::new().fill(alpha(col, 0.07)).stroke(Stroke::new(1.0, alpha(col, 0.35))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new(word).font(semibold(12.5)).color(col));
                        let att = format!("effort {} · fix {}/{}{}", g.attempt.effort.as_deref().unwrap_or("default"), g.attempt.fixes.min(crate::gate::MAX_FIX_ROUNDS), crate::gate::MAX_FIX_ROUNDS, if g.retries > 0 { format!(" · retried {}×", g.retries) } else { String::new() });
                        ui.label(RichText::new(att).size(12.0).color(DIM));
                        if !g.command.is_empty() { ui.label(RichText::new(format!("`{}`", g.command)).size(12.0).color(DIM2).monospace()); }
                    });
                    if let P::Paused(why) = &g.phase { ui.label(RichText::new(why).size(12.0).color(BAD)); }
                    if let Some(r) = &g.result {
                        let what = match &r.outcome { crate::gate::Outcome::Exited(0) => "exit 0".to_string(), crate::gate::Outcome::Exited(c) => format!("exit {c}"), crate::gate::Outcome::TimedOut => "timed out".to_string(), crate::gate::Outcome::NotStarted(e) => format!("could not start: {e}") };
                        ui.label(RichText::new(format!("Last run: {what}")).size(12.0).color(DIM));
                        if !r.tail.trim().is_empty() {
                            egui::ScrollArea::vertical().id_salt(("board_chk", &p.path, st.id)).max_height(130.0).show(ui, |ui| { ui.add(egui::Label::new(RichText::new(r.tail.trim_end()).size(11.5).monospace().color(DIM)).wrap()); });
                        }
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(writable && failed && !matches!(g.phase, P::Running), |ui| { if button(ui, "Fix it", Btn::Primary, true).on_hover_text("Send this check's output to the step's chat and ask it to fix it").clicked() { *hit = Some((st.id, Act::Fix)); } });
                        ui.add_enabled_ui(writable && !matches!(g.phase, P::Running), |ui| { if button(ui, "Re-run check", Btn::Normal, true).on_hover_text("Run the check again now, with the fix rounds back").clicked() { *hit = Some((st.id, Act::Rerun)); } });
                    });
                });
            }
            if self.board_del.as_ref().is_some_and(|d| d.0 == p.path && d.1 == st.id) {
                ui.add_space(8.0);
                egui::Frame::new().fill(alpha(BAD, 0.08)).stroke(Stroke::new(1.0, alpha(BAD, 0.35))).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Delete step {}? It's removed from BOARD.md.", st.id)).font(semibold(12.5)).color(BAD));
                        if button(ui, "Delete", Btn::Normal, true).clicked() { self.b.board_delete(&p.path, st.id); self.board_pick.remove(&p.path); self.board_del = None; }
                        if button(ui, "Cancel", Btn::Ghost, true).clicked() { self.board_del = None; }
                    });
                });
            }
            ui.add_space(8.0);
            if st.body.is_empty() { ui.label(RichText::new("No prompt written for this step.").size(12.5).color(DIM2)); }
            else { CommonMarkViewer::new().show(ui, &mut self.md, &st.body); }
        });
        });
    }

    /// Message box. `extra` draws into the bottom row (pickers on the new-chat screen).
    /// Returns true when the user pressed Send / Enter with text.
    fn composer(&mut self, ui: &mut egui::Ui, key: &str, busy: bool, show_stop: bool, extra: impl FnOnce(&mut egui::Ui)) -> bool {
        let mut send = false;
        let mut stop = false;
        let te_id = egui::Id::unique(("composer", key)); // stable: focus survives cards appearing above; undo stays per session
        let focused = ui.memory(|m| m.has_focus(te_id));
        // Images: pasted while typing here, or dropped anywhere on the window while this composer is showing.
        let (pasted, dropped, hovering) = ui.input(|i| (
            if focused { i.events.iter().filter_map(|e| if let egui::Event::PasteImage(img) = e { Some(img.clone()) } else { None }).collect::<Vec<_>>() } else { vec![] },
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>(),
            !i.raw.hovered_files.is_empty(),
        ));
        for img in pasted {
            let (tx, k, busy) = (self.att_tx.clone(), key.to_string(), self.att_busy.clone());
            busy.fetch_add(1, SeqCst);
            std::thread::spawn(move || { let _ = tx.send((k, crate::attach::from_color_image(&img, "Pasted image"))); busy.fetch_sub(1, SeqCst); });
        }
        if !dropped.is_empty() { self.load_files(key, dropped); }
        while let Ok((k, r)) = self.att_rx.try_recv() {
            match r { Ok(img) => self.attach.entry(k).or_default().push(img), Err(e) => self.b.toast(e, true) }
        }
        if self.att_busy.load(SeqCst) > 0 { ui.ctx().request_repaint_after(Duration::from_millis(100)); }
        if self.demo.as_deref() == Some("attach") && !self.attach.contains_key(key) {
            // `--shot --demo attach`: two fake attachments, to check the look.
            let fake: Vec<_> = [[220, 60, 60], [60, 140, 230]].iter().filter_map(|c| crate::attach::from_bytes(&crate::attach::test_png(*c), "demo.png").ok()).collect();
            self.attach.insert(key.to_string(), fake);
        }
        self.attachment_row(ui, key, hovering);
        let mut pick = false;
        // Typing "/" in a chat lists the dashboard's commands; clicking one fills it in.
        if matches!(self.sel, Sel::Session(_)) {
            let typed = self.drafts.get(key).cloned().unwrap_or_default();
            if typed.starts_with('/') && !typed.contains(char::is_whitespace) {
                let hits: Vec<_> = CHAT_COMMANDS.iter().filter(|(c, _)| c.starts_with(typed.as_str())).collect();
                if !hits.is_empty() {
                    let mut chosen = None;
                    egui::Frame::new().fill(white(0.04)).stroke(Stroke::new(1.0, LINE2)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (c, d) in hits {
                            let r = ui.horizontal(|ui| { ui.label(RichText::new(*c).font(semibold(13.0)).color(TEXT)); ui.label(RichText::new(*d).size(12.0).color(DIM)); }).response;
                            if ui.interact(r.rect, egui::Id::new(("slash", *c)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { chosen = Some(*c); }
                        }
                    });
                    if let Some(c) = chosen { self.drafts.insert(key.to_string(), format!("{c} ")); self.focus_composer = true; }
                    ui.add_space(6.0);
                }
            }
        }
        let text = self.drafts.entry(key.to_string()).or_default();
        // The box's top edge drags to make it taller (one height for every chat, another for the new-chat screen).
        let gk = if key == "new" { "new" } else { "chat" };
        let user_h = crate::look::box_height(ui.ctx(), gk);
        let mut te_h = 0.0;
        let frame = input_frame(focused || hovering, 16, Margin { left: 12, right: 8, top: 8, bottom: 6 }).show(ui, |ui| {
            let te = egui::TextEdit::multiline(text).id(te_id).hint_text(if busy { "Message Claude… (queued until this turn ends)" } else { "Message Claude…" })
                .desired_rows(2).desired_width(f32::INFINITY).frame(egui::Frame::NONE).min_size(egui::vec2(0.0, user_h.unwrap_or(0.0)))
                .return_key(Some(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, Key::Enter)));
            let r = ui.add(te);
            te_h = r.rect.height();
            if self.focus_composer { r.request_focus(); self.focus_composer = false; }
            if r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift) { send = true; }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if button(ui, "📎 Image", Btn::Ghost, false).on_hover_text("Attach images. You can also paste one with Ctrl+V or drop files on the window.").clicked() { pick = true; }
                extra(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Send ➤", Btn::Primary, false).clicked() { send = true; }
                    if show_stop && button(ui, "■ Stop", Btn::Normal, false).clicked() { stop = true; }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new("Enter to send · Shift+Enter for a new line").size(11.5).color(DIM2)).truncate());
                    });
                });
            });
        });
        crate::look::size_grip(ui, gk, frame.response.rect, te_h, true, 36.0, (ui.ctx().content_rect().height() * 0.6).max(80.0));
        if stop { if let Sel::Session(id) = &self.sel { self.b.chat_interrupt(id); } }
        if pick {
            // Off the UI thread: the dialog is modal and decoding a big photo takes a moment.
            let (tx, k, busy) = (self.att_tx.clone(), key.to_string(), self.att_busy.clone());
            std::thread::spawn(move || {
                let files = rfd::FileDialog::new().set_title("Attach images").add_filter("Images", crate::attach::EXTS).pick_files().unwrap_or_default();
                busy.fetch_add(files.len(), SeqCst);
                for f in files { let _ = tx.send((k.clone(), crate::attach::from_file(&f))); busy.fetch_sub(1, SeqCst); }
            });
        }
        let text = self.drafts.get(key).map(|t| t.trim().to_string()).unwrap_or_default();
        let has_images = self.attach.get(key).is_some_and(|a| !a.is_empty());
        if send && self.att_busy.load(SeqCst) > 0 { self.b.toast("Still loading an image, one moment", false); return false; }
        if send && text.is_empty() && !has_images { return false; }
        if send { if let Some(t) = self.drafts.get_mut(key) { *t = t.trim_end_matches('\n').to_string(); } }
        send
    }

    /// Folder dialog off the UI thread (it's modal); the picks come back through `dir_rx` in `poll`.
    fn pick_folders(&self, ctx: &egui::Context, target: Option<String>) {
        let (tx, ctx) = (self.dir_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new().set_title("Folders Claude can also use in this chat").pick_folders().unwrap_or_default();
            let picked: Vec<String> = picked.iter().map(|p| p.to_string_lossy().to_string()).collect();
            if !picked.is_empty() { let _ = tx.send((target, picked)); ctx.request_repaint(); }
        });
    }

    fn load_files(&mut self, key: &str, files: Vec<std::path::PathBuf>) {
        for f in files {
            if !crate::attach::is_image_path(&f) {
                self.b.toast(format!("{} isn't an image (png, jpg, gif, webp or bmp)", f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()), true);
                continue;
            }
            let (tx, k, busy) = (self.att_tx.clone(), key.to_string(), self.att_busy.clone());
            busy.fetch_add(1, SeqCst);
            std::thread::spawn(move || { let _ = tx.send((k, crate::attach::from_file(&f))); busy.fetch_sub(1, SeqCst); });
        }
    }

    /// Thumbnails of the images waiting to be sent, each with a round ✕ to remove it.
    fn attachment_row(&mut self, ui: &mut egui::Ui, key: &str, hovering: bool) {
        let list = self.attach.get(key).cloned().unwrap_or_default();
        let loading = self.att_busy.load(SeqCst) > 0;
        if list.is_empty() && !loading && !hovering { return; }
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            for img in &list {
                let tex = self.thumbs.entry(img.uid).or_insert_with(|| ui.ctx().load_texture(format!("att{}", img.uid), img.thumb.clone(), egui::TextureOptions::LINEAR)).clone();
                let size = Vec2::splat(64.0);
                let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
                let sz = tex.size_vec2();
                let fit = (size.x / sz.x).min(size.y / sz.y);
                let img_rect = egui::Rect::from_center_size(rect.center(), sz * fit);
                ui.painter().rect_filled(rect, CornerRadius::same(8), white(0.04));
                ui.painter().image(tex.id(), img_rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
                resp.on_hover_text(&img.name);
                let c = rect.right_top() + Vec2::new(-9.0, 9.0);
                let xr = ui.interact(egui::Rect::from_center_size(c, Vec2::splat(18.0)), egui::Id::unique(("att_x", img.uid)), Sense::click());
                ui.painter().circle_filled(c, 8.0, if xr.hovered() { BAD } else { Color32::from_black_alpha(200) });
                let d = 3.0;
                ui.painter().line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], Stroke::new(1.5, Color32::WHITE));
                ui.painter().line_segment([c + Vec2::new(d, -d), c + Vec2::new(-d, d)], Stroke::new(1.5, Color32::WHITE));
                if xr.on_hover_text("Remove").clicked() { remove = Some(img.uid); }
            }
            if loading { ui.label(RichText::new("Loading image…").size(11.5).color(DIM)); }
            if hovering { ui.label(RichText::new("Drop images to attach them").size(12.0).color(TEXT)); }
        });
        ui.add_space(6.0);
        if let Some(uid) = remove {
            if let Some(a) = self.attach.get_mut(key) { a.retain(|i| i.uid != uid); }
            self.thumbs.remove(&uid);
        }
    }

    /// "Push to branch…" and "Push & merge to main": each sends Claude a message asking it to do that git work.
    fn git_buttons(&mut self, ui: &mut egui::Ui, id: &str, cwd: &str, cur: &str) {
        let r = button(ui, "⬆ Push to branch…", Btn::Normal, false).on_hover_text(format!("Tell Claude to commit and push this chat's work to a branch (now on {cur})"));
        let mut send: Option<String> = None;
        egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_min_width(280.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(RichText::new(format!("Working on branch: {cur}")).font(semibold(12.5)).color(TEXT));
            ui.label(RichText::new("Push to branch:").size(12.0).color(DIM));
            let name = self.push_branch.entry(id.to_string()).or_insert_with(|| if cur.starts_with("detached") { String::new() } else { cur.to_string() });
            let te = ui.add(egui::TextEdit::singleline(name).hint_text("branch name").desired_width(260.0));
            let target = name.trim().to_string();
            let ok = !target.is_empty() && !target.chars().any(|c| c.is_whitespace() || "~^:?*[\\`'\"".contains(c));
            let go = ui.add_enabled(ok, egui::Button::new(format!("Tell Claude to push to {}", if target.is_empty() { "…" } else { &target }))).clicked()
                || (ok && te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if go {
                send = Some(format!("Push our work to the git branch `{target}`. Commit any uncommitted changes from this session first (one-line conventional commit message). If `{target}` doesn't exist yet, create it from where we are now (currently on `{cur}`). You have my go-ahead to push to `{target}`. Don't merge into the repo's default branch (the one `origin/HEAD` points to), don't touch other branches, and never force-push. No Co-Authored-By trailer and no AI attribution in commit messages. When done, tell me the branch and the commit you pushed."));
                ui.close();
            }
        });
        let on_main = cur == "main" || cur == "master" || cur.starts_with("detached");
        // Not inside add_enabled_ui: a scope breaks the wrapped toolbar row and the button runs off the edge.
        if on_main {
            button(ui, "⇪ Push & merge to main", Btn::Ghost, false)
                .on_hover_text(if cur.starts_with("detached") { "No branch is checked out (detached HEAD)".to_string() } else { format!("Already on {cur}. Use Push to branch… to push it.") });
        }
        let r = if on_main { None } else { Some(button(ui, "⇪ Push & merge to main", Btn::Normal, false).on_hover_text(format!("Tell Claude to push {cur} and merge it into main"))) };
        if let Some(r) = r { egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(260.0);
            ui.label(RichText::new(format!("Push {cur} and merge it into main?")).font(semibold(12.5)).color(TEXT));
            ui.label(RichText::new("Claude will commit, push the branch, merge into main and push main. It stops on conflicts.").size(12.0).color(DIM));
            if ui.button("Yes, push and merge").clicked() {
                send = Some(format!("Push the branch `{cur}` and merge it into the repo's default branch (find it with `git symbolic-ref refs/remotes/origin/HEAD`; don't assume `main`): commit any uncommitted changes from this session first (one-line conventional commit message, no Co-Authored-By trailer and no AI attribution), push `{cur}`, then merge `{cur}` into the default branch and push it. You have my go-ahead for these pushes and the merge. If there's a merge conflict, failing check, or the default branch is protected, stop and tell me instead of forcing anything. Never force-push. When done, tell me the merge commit and that the default branch is pushed."));
                ui.close();
            }
        }); }
        if let Some(text) = send { self.b.chat_send(Some(id), &text, vec![], Some(cwd), None, None, vec![], id); }
    }

    // ---------- session detail ----------
    fn detail(&mut self, ui: &mut egui::Ui, snap: &Snapshot, id: &str) {
        let mut feed = self.b.feed.read().unwrap().clone();
        if let Some(which) = self.demo.as_deref().filter(|d| *d != "many") { feed = Arc::new(demo_feed(&feed, id, which)); }
        let s = snap.sessions.iter().find(|s| s.session_id == id).cloned();
        // A feed built before this selection is stale (old pending cards). Wait for a newer version; fall back
        // after one backend cycle (poke → build_state → build_feed) in case it had nothing new to rebuild (its change key didn't move).
        let fresh = feed.version > self.sel_feed_version || self.sel_at.elapsed() > Duration::from_millis(400);
        let ready_feed = feed.session_id == id && fresh;
        if feed.session_id == id && !fresh { ui.ctx().request_repaint_after(Duration::from_millis(200)); }
        if ready_feed {
            // Forget answers/selections/answered marks for this session's requests that are no longer pending.
            let pending: HashSet<&str> = feed.chat.iter().flat_map(|c| c.pending.iter().map(|p| p.request_id.as_str())).collect();
            let gone: Vec<String> = self.req_owner.iter().filter(|(r, o)| o.as_str() == id && !pending.contains(r.as_str())).map(|(r, _)| r.clone()).collect();
            for r in gone { self.req_owner.remove(&r); self.answers.remove(&r); self.qsel.remove(&r); self.answered.remove(&r); }
        }
        let chat = if ready_feed { feed.chat.clone() } else { None };
        let busy = chat.as_ref().is_some_and(|c| c.busy);
        let name = s.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| "Session".into());
        let working = busy || s.as_ref().is_some_and(|s| s.live && s.level == Level::Busy);
        // Waiting on you (a permission card or question) wins over working: the chat is still mid-turn then.
        let asking_you = chat.as_ref().is_some_and(|c| c.pending.iter().any(|p| !self.answered.contains(&p.request_id))) || s.as_ref().is_some_and(|s| s.level == Level::You);
        let level = if asking_you { Level::You } else if working { Level::Busy } else { s.as_ref().map_or(Level::Done, |s| s.level) };
        living_bg(ui, ui.max_rect(), level, working || asking_you);

        // Header
        egui::Panel::top("dhead").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 14, bottom: 10 })).show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(s) = &s { orb_sized(ui, level, s.live || working, 24.0); }
                ui.scope(|ui| {
                    let room = if chat.as_ref().is_some_and(|c| c.alive) { 330.0 } else { 200.0 };
                    ui.set_max_width((ui.available_width() - room).max(120.0));
                    ui.add(egui::Label::new(RichText::new(&name).font(bold(19.0)).color(TEXT)).truncate());
                });
                if let Some(m) = feed.model.as_ref().filter(|_| ready_feed) { model_pill(ui, &pretty_model(m)).on_hover_text(format!("Model Claude is using right now: {m}")); }
                if let Some(b) = s.as_ref().and_then(|s| s.branch.as_ref()) { model_pill(ui, &format!("branch: {b}")).on_hover_text(format!("Git branch checked out in this chat's folder: {b}")); }
                if let Some(s) = &s { badge(ui, &s.label, level_color(s.level), s.level != Level::Done); }
                if chat.as_ref().is_some_and(|c| c.alive) {
                    ui.add_space(4.0);
                    if button(ui, "✕ Close chat", Btn::Normal, false).on_hover_text("Stop this chat's Claude process. Type to it again to pick it back up.").clicked() { self.b.chat_close(id); }
                }
            });
            if let Some(s) = &s {
                let mut place = format!("📁 {}", s.cwd);
                if !s.add_dirs.is_empty() { place.push_str(&format!(" + {}", s.add_dirs.join(", "))); }
                place.push_str(&format!("   ·   {}", kind_label(&s.kind)));
                if let Some(c) = &chat { place.push_str(&format!("   ·   permissions: {}", c.permission_mode)); }
                if s.started_at > 0.0 { place.push_str(&format!("   ·   started {}", ago(s.started_at))); }
                ui.add(egui::Label::new(RichText::new(place).size(11.5).color(DIM)).truncate());
                ui.add_space(9.0);
                hud(ui, s, &feed, ready_feed, working);
                ui.add_space(9.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    if let Some(bg) = &s.bg_id {
                        if s.live && button(ui, "⤵ Continue here", Btn::Primary, false).on_hover_text("Stop the background run and continue it as a chat here").clicked() { self.b.take_over(bg, &s.session_id, &s.cwd, &s.name); }
                        if s.live && button(ui, "⌨ Open in terminal", Btn::Normal, false).clicked() { self.b.attach(bg, &s.cwd, &s.name); }
                        if button(ui, "📜 Terminal output", Btn::Normal, false).on_hover_text("Terminal output of this background run").clicked() { self.logs = Some(bg.clone()); self.b.fetch_logs(bg); }
                        if s.live && button(ui, "■ Stop", Btn::Danger, false).clicked() { self.b.stop_bg(bg); }
                    }
                    if let Some(u) = &s.remote_url { if button(ui, "Open / reply on claude.ai ↗", Btn::Primary, false).on_hover_text("Reply to this terminal session from the browser").clicked() { self.b.open_url(u); } }
                    if !s.live && !s.is_our_chat && button(ui, "⌨ Resume in terminal", Btn::Normal, false).clicked() { self.b.resume_in_terminal(&s.session_id, &s.cwd, &s.name); }
                    if let Some(c) = &chat {
                        let ml = MODES.iter().find(|m| m.0 == c.permission_mode).map_or(c.permission_mode.as_str(), |m| m.1).to_string();
                        egui::ComboBox::from_id_salt("chat_mode").selected_text(ml).show_ui(ui, |ui| {
                            for (v, l) in MODES { if ui.selectable_label(c.permission_mode == v, l).clicked() { self.b.set_chat_mode(id, v); } }
                        });
                    }
                    if s.is_our_chat || !s.live {
                        // Model: a running chat switches live from its next turn; otherwise it's used when the chat starts again.
                        let cur = chat.as_ref().and_then(|c| c.model.clone()).or(s.saved_model.clone()).unwrap_or_default();
                        let cur_alias = model_alias(&cur);
                        let ml = if cur_alias.is_empty() && !cur.is_empty() { pretty_model(&cur) } else { if cur_alias.is_empty() { default_model_label(&s.cwd) } else { MODELS.iter().find(|m| m.0 == cur_alias).map_or("Default model", |m| m.1).to_string() } };
                        let dflt = default_model_label(&s.cwd);
                        let r = egui::ComboBox::from_id_salt("chat_model").selected_text(ml).show_ui(ui, |ui| {
                            for (v, l) in MODELS { if ui.selectable_label(cur_alias == v, if v.is_empty() { dflt.as_str() } else { l }).clicked() && cur_alias != v { self.b.set_chat_model(id, v); } }
                        });
                        r.response.on_hover_text("Switch this chat's model. A running chat keeps its conversation and uses the new model from your next message.");
                        let cur_eff = s.saved_effort.clone().unwrap_or_default();
                        let el = EFFORTS.iter().find(|e| e.0 == cur_eff).map_or("Default effort", |e| e.1);
                        egui::ComboBox::from_id_salt("chat_effort").selected_text(el).show_ui(ui, |ui| {
                            for (v, l) in EFFORTS { if ui.selectable_label(cur_eff == v, l).clicked() && cur_eff != v { self.b.set_chat_effort(id, v); } }
                        }).response.on_hover_text("How hard Claude thinks. An idle chat restarts to apply it (the conversation carries on); a busy one uses it from its next start.");
                        let mut main = s.cwd.clone();
                        match folders_combo(ui, "chat_dirs", &mut main, &s.add_dirs, &snap.projects, false) {
                            DirAct::Add => self.pick_folders(ui.ctx(), Some(id.to_string())),
                            DirAct::Set(_, l) => self.b.set_chat_dirs(id, l),
                            DirAct::None => {}
                        }
                    }
                    if let Some(cur) = s.branch.clone().filter(|_| s.is_our_chat || !s.live) { self.git_buttons(ui, id, &s.cwd, &cur); }
                    if button(ui, "📁 Folder", Btn::Ghost, false).clicked() { self.b.open_folder(&s.cwd); }
                    if button(ui, "⧉ Copy id", Btn::Ghost, false).clicked() { ui.ctx().copy_text(s.session_id.clone()); self.b.toast("Session id copied", false); }
                });
            }
        });

        // Can you type here? Our chats, closed sessions, and finished background runs, yes. Live terminals, no.
        let can_type = match &s {
            Some(s) => s.is_our_chat || !s.live,
            None => true,
        };

        // Composer + pending prompts at the bottom.
        let under_head = ui.available_height();
        egui::Panel::bottom("composer").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 8, bottom: 14 })).show(ui, |ui| {
            if let Some(c) = &chat {
                let pending: Vec<_> = c.pending.iter().filter(|p| !self.answered.contains(&p.request_id)).cloned().collect();
                if !pending.is_empty() {
                    // Tall prompts (long commands, several questions) scroll here instead of pushing the composer off-screen.
                    // In a low window they stop where the composer needs its room, so nothing is drawn over the header.
                    let max_h = (ui.ctx().content_rect().height() * 0.5).max(160.0).min(under_head - 130.0).max(100.0);
                    egui::ScrollArea::vertical().id_salt(("pending", id)).max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                        for p in &pending {
                            self.req_owner.insert(p.request_id.clone(), id.to_string());
                            self.pending_card(ui, id, p); ui.add_space(9.0);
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
            }
            if can_type {
                if self.composer(ui, id, busy, busy, |_| {}) {
                    let text = self.drafts.remove(id).unwrap_or_default();
                    let images = self.attach.remove(id).unwrap_or_default();
                    let cwd = s.as_ref().map(|s| s.cwd.as_str());
                    let t = text.trim();
                    let cmd = |c: &str| t.strip_prefix(c).filter(|r| r.is_empty() || r.starts_with(char::is_whitespace));
                    if cmd("/stop").is_some() { self.b.chat_interrupt(id); }
                    else if let Some(rest) = cmd("/now") {
                        if rest.trim().is_empty() && images.is_empty() { self.b.toast("Type the message after /now", false); self.drafts.insert(id.to_string(), text); }
                        else { self.b.chat_send_now_interrupting(id, rest.trim(), images, cwd, id); }
                    }
                    else { self.b.chat_send(Some(id), &text, images, cwd, None, None, vec![], id); }
                }
            } else if let Some(s) = &s {
                let msg = if s.bg_id.is_some() { "⚙ This is running in the background. Click Continue here to move it into the dashboard so you can type to it. Its conversation carries over." }
                    else { "⌨ This session is open in a terminal window, and two Claudes can't share one conversation at once. Reply in that window, or use Open / reply on claude.ai to type from the browser. Once you close that window you can type to it here." };
                egui::Frame::new().fill(white(0.025)).stroke(Stroke::new(1.0, LINE2)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(13, 11)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(msg).size(12.5).color(DIM));
                });
            }
        });

        // Subagents
        // A prompt waiting for an answer comes first: with too little room left above it the list is left out instead of drawn over it.
        let over_composer = ui.available_height();
        if ready_feed && !feed.subagents.is_empty() && over_composer >= 90.0 {
            egui::Panel::top("agents").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 0, bottom: 6 })).show(ui, |ui| {
                egui::Frame::new().fill(white(0.025)).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let running = feed.subagents.iter().filter(|a| a.state == "running").count();
                    let title = if running > 0 { format!("🤖 Subagents · {running} running · {} total", feed.subagents.len()) } else { format!("🤖 Subagents · {}", feed.subagents.len()) };
                    let r = egui::CollapsingHeader::new(RichText::new(title).size(12.5).color(if running > 0 { BUSY } else { DIM })).id_salt("agents_hdr").open(Some(self.agents_open)).show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height((over_composer - 66.0).clamp(24.0, 160.0)).id_salt("agents_scroll").show(ui, |ui| {
                            for a in &feed.subagents {
                                ui.horizontal(|ui| {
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
                    if r.header_response.clicked() { self.agents_open = !self.agents_open; }
                });
            });
        }

        // Feed
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin { left: 18, right: 10, top: 4, bottom: 0 })).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(("feed", id)).stick_to_bottom(true).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                ui.set_width(ui.available_width() - 8.0);
                let origin = ui.cursor().top();
                if self.row_cache.len() > 4000 { self.row_cache.clear(); }
                if !ready_feed { ui.horizontal(|ui| { avatar(ui, 28.0, true); ui.label(RichText::new("Loading…").color(DIM)); }); return; }
                if feed.feed.is_empty() && chat.as_ref().is_none_or(|c| !c.busy) { ui.label(RichText::new("No messages yet.").italics().color(DIM2)); }
                let maxw = ui.available_width();
                // The timeline rail goes under everything: reserve its slot now, fill it once the node positions are known.
                let rail = ui.painter().add(egui::Shape::Noop);
                let mut nodes: Vec<Option<(egui::Pos2, Color32)>> = Vec::with_capacity(feed.feed.len() + 1); // None breaks the rail
                let (mut prev_tool, mut prev_user) = (false, false);
                for (i, m) in feed.feed.iter().enumerate() {
                    let (is_tool, is_user) = (matches!(m.kind, FeedKind::Tool), matches!(m.kind, FeedKind::User));
                    // Tool steps stay tight; text gets air around it, most of it around what the user said.
                    if i > 0 { ui.add_space(if is_tool && prev_tool { 2.0 } else if is_user || prev_user { MSG_GAP } else { TEXT_GAP }); }
                    (prev_tool, prev_user) = (is_tool, is_user);
                    let key = { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); (id, i, &m.text, m.done, is_tool && working, maxw as i32 / 4, is_tool, is_user).hash(&mut h); h.finish() };
                    // Known height and well outside the viewport: reserve the space instead of laying it out (and parsing its Markdown) every frame.
                    let y = ui.cursor().top() - origin;
                    if let Some(&(hgt, node)) = self.row_cache.get(&key).filter(|(hgt, _)| y + hgt < viewport.min.y - 600.0 || y > viewport.max.y + 600.0) {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(1.0, hgt), Sense::hover());
                        nodes.push(node.map(|(d, c)| (r.min + d, c)));
                        continue;
                    }
                    let out = ui.push_id(i, |ui| match m.kind {
                        FeedKind::User => { user_bubble(ui, &m.text, &ago(m.ts), maxw); None }
                        FeedKind::Claude => { self.claude_text(ui, &m.text, maxw); None }
                        FeedKind::Tool => Some((timeline_step(ui, &m.text, m.done, working, maxw), tool_style(&m.text).0)),
                    });
                    let (node, top) = (out.inner, out.response.rect.min);
                    self.row_cache.insert(key, (out.response.rect.height(), node.map(|(p, c)| (p - top, c))));
                    nodes.push(node);
                }
                let draft = chat.as_ref().map(|c| c.draft.clone()).filter(|d| !d.is_empty());
                let asking = chat.as_ref().is_some_and(|c| !c.pending.is_empty());
                if let Some(d) = draft {
                    ui.add_space(TEXT_GAP);
                    self.claude_text(ui, &d, maxw);
                    nodes.push(None);
                } else if working && !asking {
                    ui.add_space(12.0);
                    let turn = feed.feed.iter().rposition(|f| f.kind == FeedKind::User);
                    let since = turn.map(|i| feed.feed[i].ts).filter(|t| *t > 0.0);
                    // Steps this turn; unknown (0, hidden) when the turn started before the loaded part of the feed.
                    let steps = turn.map_or(0, |i| feed.feed[i + 1..].iter().filter(|f| f.kind == FeedKind::Tool).count());
                    let current = feed.feed.iter().rev().take_while(|f| f.kind == FeedKind::Tool).find(|f| !f.done).map(|f| f.text.clone());
                    nodes.push(Some((now_card(ui, current.as_deref(), since, steps, maxw), BUSY)));
                }
                let mut shapes = vec![];
                for w in nodes.windows(2) { if let [Some((a, ca)), Some((b, cb))] = w { shapes.push(rail_segment(*a, *ca, *b, *cb, 0.0)); } }
                ui.painter().set(rail, egui::Shape::Vec(shapes));
                ui.add_space(14.0);
            });
        });
    }

    /// What Claude said: plain text on the page (no bubble, no avatar), in a reading column.
    fn claude_text(&mut self, ui: &mut egui::Ui, text: &str, maxw: f32) {
        ui.scope(|ui| {
            ui.set_max_width(maxw.min(MSG_COL));
            ui.style_mut().text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(MSG_FONT));
            CommonMarkViewer::new().show(ui, &mut self.md, text);
        });
    }

    fn pending_card(&mut self, ui: &mut egui::Ui, id: &str, p: &Pending) {
        egui::Frame::new().fill(Color32::from_rgb(0x24, 0x22, 0x1e)).stroke(Stroke::new(1.0, alpha(YOU, 0.55))).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(13, 11))
            .shadow(Shadow { offset: [0, 0], blur: 24, spread: 0, color: alpha(YOU, 0.15) }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if p.tool == "AskUserQuestion" {
                let qs: Vec<Value> = p.input["questions"].as_array().cloned().unwrap_or_default();
                ui.label(RichText::new(if qs.len() > 1 { format!("💬 Claude has {} questions", qs.len()) } else { "💬 Claude has a question".into() }).font(semibold(14.0)).color(TEXT));
                let sel = self.qsel.entry(p.request_id.clone()).or_insert_with(|| vec![HashSet::new(); qs.len()]);
                let single = qs.len() == 1 && qs[0]["multiSelect"].as_bool() != Some(true);
                let mut quick: Option<String> = None;
                for (qi, q) in qs.iter().enumerate() {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if let Some(h) = vstr(q, "header") { caps(ui, h, YOU); }
                        ui.label(RichText::new(vstr(q, "question").unwrap_or("")).color(TEXT));
                        if q["multiSelect"].as_bool() == Some(true) { ui.label(RichText::new("(pick any)").size(11.5).color(DIM)); }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        for (oi, o) in q["options"].as_array().into_iter().flatten().enumerate() {
                            let on = sel[qi].contains(&oi);
                            let label = vstr(o, "label").unwrap_or("");
                            let oid = egui::Id::unique(("opt", &p.request_id, qi, oi));
                            let hov = ui.ctx().read_response(oid).is_some_and(|r| r.hovered());
                            let mut fr = egui::Frame::new().fill(if on { alpha(YOU, 0.18) } else { white(if hov { 0.06 } else { 0.04 }) })
                                .stroke(Stroke::new(1.0, if on { YOU } else if hov { alpha(ACCENT, 0.65) } else { LINE2 }))
                                .corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(11, 5));
                            if on { fr = fr.shadow(Shadow { offset: [0, 0], blur: 0, spread: 1, color: YOU }); }
                            // Measure first so the option wraps to the next row as a whole (CSS .opt, max-width 260px).
                            let desc = vstr(o, "description");
                            let lw = ui.painter().layout_no_wrap(label.to_string(), semibold(13.0), TEXT).size().x;
                            let dw = desc.map_or(0.0, |d| ui.painter().layout_no_wrap(d.to_string(), egui::FontId::proportional(11.5), DIM).size().x);
                            let inner_w = lw.max(dw).min(238.0).ceil() + 1.0;
                            if oi > 0 && ui.available_width() < inner_w + 24.0 { ui.end_row(); }
                            let rect = fr.show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(inner_w);
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    ui.add(egui::Label::new(RichText::new(label).font(semibold(13.0)).color(TEXT)).wrap().selectable(false));
                                    if let Some(d) = desc { ui.add(egui::Label::new(RichText::new(d).size(11.5).color(DIM)).wrap().selectable(false)); }
                                });
                            }).response.rect;
                            let r = ui.interact(rect, oid, Sense::click());
                            if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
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
                    });
                }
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
                        if button(ui, label, Btn::Primary, false).clicked() { go = true; }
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
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                icon_box(ui, &p.tool);
                ui.label(RichText::new(format!("Claude wants to use {}", p.tool)).font(semibold(14.0)).color(TEXT));
                if let Some(d) = &p.description { ui.label(RichText::new(format!("· {d}")).color(DIM)); }
            });
            let detail = vstr(&p.input, "command").map(String::from)
                .or(vstr(&p.input, "content").map(|c| cut(c, 1500)))
                .or(vstr(&p.input, "new_string").map(|c| cut(c, 1500)))
                .unwrap_or_else(|| cut(&serde_json::to_string_pretty(&p.input).unwrap_or_default(), 1500));
            ui.add_space(4.0);
            egui::Frame::new().fill(Color32::from_rgba_unmultiplied(0, 0, 0, 77)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(9, 7)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(170.0).id_salt(("perm", &p.request_id)).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&p.summary).family(egui::FontFamily::Monospace).size(12.0).color(TEXT)).wrap().selectable(true));
                    if !p.summary.contains(&detail.chars().take(60).collect::<String>()) {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(&detail).family(egui::FontFamily::Monospace).size(12.0).color(DIM)).wrap().selectable(true));
                    }
                });
            });
            ui.add_space(6.0);
            let ans = self.answers.entry(p.request_id.clone()).or_default();
            let mut act: Option<(bool, bool, Option<String>)> = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if button(ui, "✓ Allow", Btn::Primary, false).clicked() { act = Some((true, false, None)); }
                if button(ui, "Always allow", Btn::Normal, false).on_hover_text("Don't ask again for this kind of action in this chat").clicked() { act = Some((true, true, None)); }
                if button(ui, "Deny", Btn::Normal, false).clicked() { act = Some((false, false, None)); }
                let aid = egui::Id::unique(("ans", &p.request_id));
                let focused = ui.memory(|m| m.has_focus(aid));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Reply", Btn::Normal, false).clicked() && !ans.trim().is_empty() { act = Some((false, false, Some(ans.clone()))); }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        input_frame(focused, 9, Margin::symmetric(9, 4)).show(ui, |ui| {
                            let r = ui.add(egui::TextEdit::singleline(ans).id(aid).frame(egui::Frame::NONE).hint_text("…or tell Claude what to do instead").desired_width(f32::INFINITY));
                            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !ans.trim().is_empty() { act = Some((false, false, Some(ans.clone()))); }
                        });
                    });
                });
            });
            if let Some((allow, always, msg)) = act { self.answers.remove(&p.request_id); self.answered.insert(p.request_id.clone()); self.b.chat_answer(id, &p.request_id, allow, always, msg.as_deref()); }
        });
    }

    // ---------- toasts & modals ----------
    fn toasts(&mut self, ui: &mut egui::Ui) {
        self.shown_toasts.extend(self.b.toasts.lock().unwrap().drain(..));
        self.shown_toasts.retain(|t| t.at.elapsed() < Duration::from_secs(if t.error { 7 } else { 4 }));
        if self.shown_toasts.len() > 3 { let n = self.shown_toasts.len() - 3; self.shown_toasts.drain(..n); } // at most 3 at a time, newest kept
        if self.shown_toasts.is_empty() { return; }
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        egui::Area::new(egui::Id::unique("toasts")).anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -18.0)).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                for t in &self.shown_toasts {
                    egui::Frame::new().fill(Color32::from_rgba_unmultiplied(30, 34, 45, 245)).stroke(Stroke::new(1.0, if t.error { alpha(BAD, 0.5) } else { LINE2 }))
                        .corner_radius(CornerRadius::same(12)).inner_margin(Margin { left: 10, right: 15, top: 8, bottom: 8 })
                        .shadow(Shadow { offset: [0, 14], blur: 40, spread: 0, color: Color32::from_rgba_unmultiplied(0, 0, 0, 200) }).show(ui, |ui| {
                        ui.set_max_width(540.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 9.0;
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                            let (bg, fg, ch) = if t.error { (BAD, Color32::from_rgb(0x2a, 0, 0), "!") } else { (white(0.1), TEXT, "i") };
                            ui.painter().circle_filled(r.center(), 10.0, bg);
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, ch, bold(11.0), fg);
                            ui.label(RichText::new(&t.text).color(TEXT));
                        });
                    });
                    ui.add_space(8.0);
                }
            });
        });
    }

    fn add_project_window(&mut self, ui: &mut egui::Ui) {
        let Some(ap) = self.add_project.as_mut() else { return };
        let mut open = true;
        let mut done = false;
        egui::Window::new(RichText::new("Add a project").font(semibold(15.0))).collapsible(false).resizable(false).open(&mut open).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
            ui.label(RichText::new("Folder path (created if it does not exist)").size(12.0).color(DIM));
            let rp = ui.add(egui::TextEdit::singleline(&mut ap.path).id_salt("ap_path").hint_text(r"D:\My Game").desired_width(400.0));
            ui.add_space(4.0);
            ui.label(RichText::new("Display name (optional)").size(12.0).color(DIM));
            let rn = ui.add(egui::TextEdit::singleline(&mut ap.name).id_salt("ap_name").desired_width(400.0));
            ui.add_space(8.0);
            ui.label(RichText::new("What is it for? (only used if you create the project files)").size(12.0).color(DIM));
            egui::ComboBox::from_id_salt("ap_kind").width(400.0).selected_text(crate::scaffold::KINDS[ap.kind].0).show_ui(ui, |ui| {
                for (i, k) in crate::scaffold::KINDS.iter().enumerate() { if ui.selectable_label(ap.kind == i, k.0).clicked() { ap.kind = i; ap.model = None; } }
            });
            ui.add_space(4.0);
            ui.label(RichText::new("One line about it (optional)").size(12.0).color(DIM));
            let rd = ui.add(egui::TextEdit::singleline(&mut ap.desc).id_salt("ap_desc").desired_width(400.0));
            ui.add_space(4.0);
            ui.label(RichText::new("Default model").size(12.0).color(DIM));
            let rec = crate::scaffold::KINDS[ap.kind].1;
            let cur = ap.model.clone().unwrap_or_else(|| rec.to_string());
            let cl = MODELS.iter().find(|m| m.0 == cur).map_or("Default model", |m| m.1);
            egui::ComboBox::from_id_salt("ap_model").width(400.0).selected_text(format!("{cl}{}", if cur == rec { " (suggested)" } else { "" })).show_ui(ui, |ui| {
                for (v, l) in MODELS { if ui.selectable_label(cur == v, l).clicked() { ap.model = Some(v.into()); } }
            });
            ui.add_space(8.0);
            // Enter only counts from this window's fields (a single-line field drops focus on Enter), not from the composer.
            let ours = [&rp, &rn, &rd].iter().any(|r| r.has_focus() || r.lost_focus());
            let enter = ours && ui.input(|i| i.key_pressed(Key::Enter));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Create project files", Btn::Primary, false).on_hover_text("CLAUDE.md, BOARD.md, rules, codebase-map skill and the default model. Existing files are kept.").clicked() || enter {
                    let model = ap.model.clone().unwrap_or_else(|| rec.to_string());
                    done = self.b.add_project(&ap.path, &ap.name, Some((ap.kind, ap.desc.clone(), model)));
                }
                if button(ui, "Add without files", Btn::Normal, false).on_hover_text("Only add the folder to the dashboard").clicked() {
                    done = self.b.add_project(&ap.path, &ap.name, None);
                }
            });
        });
        if !open || done { self.add_project = None; }
    }

    fn rename_project_window(&mut self, ui: &mut egui::Ui) {
        let Some((path, name)) = self.rename_project.as_mut() else { return };
        let mut open = true;
        let mut done = false;
        egui::Window::new(RichText::new("Rename project").font(semibold(15.0))).collapsible(false).resizable(false).open(&mut open).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
            ui.label(RichText::new(path.as_str()).size(12.0).color(DIM));
            ui.add_space(4.0);
            let rn = ui.add(egui::TextEdit::singleline(name).id_salt("rp_name").hint_text(basename(path)).desired_width(400.0));
            ui.label(RichText::new("Leave empty to use the folder name.").size(11.5).color(DIM));
            ui.add_space(8.0);
            let ours = rn.has_focus() || rn.lost_focus();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Save", Btn::Primary, false).clicked() || (ours && ui.input(|i| i.key_pressed(Key::Enter))) {
                    self.b.rename_project(path, name);
                    done = true;
                }
            });
        });
        if !open || done { self.rename_project = None; }
    }

    fn logs_window(&mut self, ui: &mut egui::Ui) {
        let Some(bg) = self.logs.clone() else { return };
        let got = self.b.logs.lock().unwrap().clone().filter(|(id, _)| *id == bg).map(|(_, t)| t); // ignore a late reply for another run
        let mut open = true;
        let mut refresh = false;
        let size = ui.ctx().content_rect().size() * 0.7;
        egui::Window::new(format!("Terminal output · {bg}")).id(egui::Id::unique("logs_win")).collapsible(false).open(&mut open)
            .default_size(size).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    if ui.add_enabled(got.is_some(), egui::Button::new("↻ Refresh")).clicked() { refresh = true; }
                    if let Some(t) = &got { if ui.button("Copy").clicked() { ui.ctx().copy_text(t.clone()); } }
                });
                ui.separator();
                match &got {
                    None => { ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("Running claude logs…").color(DIM)); }); }
                    Some(t) => {
                        // Logs are line-oriented: don't wrap, scroll sideways instead; start at the newest lines.
                        egui::Frame::new().fill(Color32::from_rgb(0x07, 0x08, 0x0b)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(ui, |ui| {
                            egui::ScrollArea::both().id_salt(("logs", &bg)).stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(t).family(egui::FontFamily::Monospace).size(12.0).color(TEXT)).extend().selectable(true));
                            });
                        });
                    }
                }
            });
        if refresh { self.b.fetch_logs(&bg); }
        if !open { self.logs = None; }
    }
}

/// `--shot --demo` only (never set in a normal run): the real feed for `id` plus a fake chat with pending
/// requests and fake subagents, so the restyled cards can be screenshotted. Answering is impossible in shot mode
/// (no input), and the passive shot backend owns no chats, so `chat_answer` on these ids would only toast an error.
fn demo_feed(real: &FeedView, id: &str, which: &str) -> FeedView {
    let mut f = if real.session_id == id { real.clone() } else { FeedView { session_id: id.to_string(), ..Default::default() } };
    let perm = Pending { request_id: "demo-perm".into(), tool: "Bash".into(), summary: "Bash: cargo build --release".into(),
        input: json!({ "command": "cd C:/code/space-shooter && cargo build --release 2>&1 | tail -n 40", "description": "Build the release binary" }),
        description: Some("Build the release binary".into()), suggestions: None };
    let ask = Pending { request_id: "demo-ask".into(), tool: "AskUserQuestion".into(), summary: String::new(), description: None, suggestions: None,
        input: json!({ "questions": [
            { "header": "Layout", "question": "Where should the subagents panel go?", "multiSelect": false, "options": [
                { "label": "Above the feed", "description": "Always visible, pushes the conversation down a little" },
                { "label": "In a side drawer", "description": "Hidden until you open it" },
                { "label": "Inline in the feed", "description": "Shown where each agent was started" } ] },
            { "header": "Extras", "question": "Which extras do you want?", "multiSelect": true, "options": [
                { "label": "Sound on finish", "description": "Short beep when a session is done" },
                { "label": "Tray badge" },
                { "label": "Desktop toast", "description": "A Windows notification with the session name and what it needs from you" } ] } ] }) };
    f.chat = Some(ChatView { alive: true, busy: false, draft: String::new(), error: None, permission_mode: "manual".into(), queued: 0, model: None,
        pending: match which { "perm" => vec![perm], "ask" => vec![ask], _ => vec![perm, ask] } });
    let now = now_ms();
    let ag = |id: &str, d: &str, t: Option<&str>, st: &'static str, ago_s: f64, m: Option<&str>, act: Option<&str>| crate::transcript::Subagent {
        id: id.into(), description: d.into(), agent_type: t.map(Into::into), background: false, state: st, mtime: now - ago_s * 1000.0,
        model: m.map(Into::into), last_activity: act.map(Into::into) };
    f.subagents = vec![
        ag("a1", "Review ui.rs for layout bugs", Some("Explore"), "running", 5.0, Some("claude-opus-4-5"), Some("Reading src/ui.rs lines 900-1060")),
        ag("a2", "Screenshot the restyled states", Some("general-purpose"), "running", 12.0, Some("claude-sonnet-4-5"), Some("Bash: cargo build --release")),
        ag("a3", "Find every caller of chat_answer", Some("Explore"), "done", 420.0, Some("claude-haiku-4-5"), Some("Found 3 callers in ui.rs")),
        ag("a4", "Check the tray icon refresh", None, "quiet", 900.0, None, None),
    ];
    f.version = u64::MAX;
    f
}

/// `--shot --demo many` only: replaces the session list with ~20 fake sessions across the projects, in mixed
/// states, to check how the list and overview hold up with lots of tasks running. Drawn only, never acted on.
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

/// `--demo board`: sample boards for `--shot --view board` (never touches real files). The first project gets a staged
/// board with every problem state; `board-plain` = one without stages (folds), `board-bad` = a file that doesn't parse,
/// `board-none` = no boards at all.
/// What a button on a board step does.
#[derive(Clone, Copy)]
enum BoardAct { Open, Start, Retry, Resolve, Delete, Fix, Rerun, Anyway, Set(crate::board::Status) }

fn demo_board(snap: &mut Snapshot, which: &str) {
    use crate::board::{parse, Task, TaskState as T};
    snap.boards.clear();
    snap.board_tasks.clear();
    if which == "board-none" { return; }
    let Some(p) = snap.projects.first().map(|p| p.path.clone()) else { return };
    let raw = match which {
        "board-plain" => "# Board: Website relaunch\nMove the site to the new design.\n\n## [x] 1. Audit the old pages\nList every page and what links to it.\n\n## [x] 2. New layout and navigation\nHeader, footer, mobile menu.\n\n## [x] 3. Port the blog\nMarkdown posts with the old URLs kept.\n\n## [~] 4. Contact form that sends mail and survives a spam wave\nServer-side checks and a rate limit.\n\n## [ ] 5. Image pipeline\nResize on build, lazy-load.\n\n## [ ] 6. Redirects from the old URLs\nEvery old link keeps working.\n\n## [ ] 7. Launch checklist\nDNS, analytics, a rollback plan.\n",
        "board-bad" => "# Board: Space shooter\n\n## [x] 1. Project setup\nCreate the crate, a window and a game loop.\n\n## [ ] 2. Player ship\nWASD movement, screen bounds.\n\n## [ ] 2. Shooting\nSpace fires bullets.\n\n## [?] 3. Enemies\nWaves.\n",
        _ => "# Board: Space shooter\nA small top-down shooter in Rust + macroquad.\n\n# Stage 1: Setup\n## [x] 1. Project setup\nCreate the crate, a window and a game loop.\n\n## [x] 2. Player ship with WASD movement inside the screen bounds\nWASD movement, screen bounds.\n\n# Stage 2: Gameplay\n## [x] 3. Shooting\nNeeds: 1\nSpace fires bullets; bullets despawn off screen.\n\n## [~] 4. Enemies in waves that speed up as the score climbs\nNeeds: 3\nSpawn enemies in waves that speed up. Done when wave 5 is clearly faster than wave 1.\n\n## [~] 5. Collisions between bullets, enemies and the player, with hit boxes that match the sprites\nNeeds: 3\nCircle hit boxes sized from the sprites.\n\n## [~] 6. Sound effects\nNeeds: 3\nShoot, hit and explode sounds.\n\n## [~] 7. Particle explosions\nNeeds: 3\nA burst of fading squares when an enemy dies.\n\n## [~] 8. Power-ups\nNeeds: 1\nRapid fire and a shield, dropped by every tenth enemy.\n\n## [ ] 9. Boss fight\nAgent: game-designer\nNeeds: 4, 5, 7\nA boss every five waves.\n\n# Stage 3: Finish\n## [ ] 10. Score and game over\nAgent: investigator\nNeeds: 2\nScore top-left, game-over screen with restart.\n\n## [ ] 11. Title screen\nNeeds: 9\nStart screen with the controls.\n",
    };
    // `board-long`: the real-life case of a long board planned one step per stage.
    let long: String = std::iter::once("# Board: Space trader\nA long board, planned one step per stage.\n".to_string()).chain((1..=30).map(|i| format!("\n# Stage {i}: Part {i}\n## [{}] {i}. Step number {i} of the plan\nWhat a fresh chat needs for step {i}.\n", if i <= 22 { 'x' } else if i == 23 { '~' } else { ' ' }))).collect();
    let raw = if which == "board-long" { long.as_str() } else { raw };
    let b = parse(raw);
    let mut tasks = b.tasks(|_| None);
    if which == "board-long" { tasks.insert(23, Task { state: T::Running, session: Some("demo-23".into()) }); }
    if which == "board" { for (id, state) in [(4, T::Running), (5, T::Paused), (6, T::NeedsYou), (7, T::Failed), (8, T::Check)] { tasks.insert(id, Task { state, session: Some(format!("demo-{id}")) }); } }
    snap.board_tasks.insert(p.clone(), tasks);
    snap.board_auto = Default::default();
    if which == "board" {
        let until = now_ms() + 47.0 * 60e3;
        snap.board_auto.on.insert(p.clone());
        snap.board_auto.pause = Some(crate::board::Pause { pct: 92.0, weekly: false, until: Some(until) });
        snap.board_auto.held.insert(p.clone(), vec![9]);
        snap.board_auto.resume_at.insert(p.clone(), [(5, until)].into());
    }
    snap.board_auto.checks.clear();
    if which == "board" {
        use crate::{board::{CheckPhase as P, StepCheck}, gate::{Attempt, CheckResult, Outcome}};
        let mk = |phase, effort: &str, fixes, retries, result: Option<CheckResult>| StepCheck { phase, attempt: Attempt { effort: Some(effort.into()), model: None, fixes }, retries, command: "cargo test".into(), result, at: now_ms() };
        let fail = CheckResult { outcome: Outcome::Exited(101), tail: "running 12 tests\ntest enemy::wave_speed ... FAILED\n\nfailures:\n    enemy::wave_speed\n\nthread 'enemy::wave_speed' panicked at src/enemy.rs:48:9:\nassertion `left == right` failed\n  left: 1.0\n right: 1.6".into(), files: vec!["src/enemy.rs".into()] };
        let ok = CheckResult { outcome: Outcome::Exited(0), tail: "test result: ok. 12 passed".into(), files: vec![] };
        snap.board_auto.checks.insert(p.clone(), HashMap::from([(4, mk(P::Running, "high", 0, 0, None)), (7, mk(P::Fixing, "medium", 1, 0, Some(fail.clone()))), (8, mk(P::Paused("the fix rounds are used up at the highest effort".into()), "xhigh", 2, 1, Some(fail))), (3, mk(P::Passed, "medium", 0, 0, Some(ok)))]));
    }
    snap.agents.insert(p.clone(), vec!["code-reviewer".into(), "game-designer".into()]);
    snap.boards.insert(p, Arc::new(b));
    if let Some(p2) = snap.projects.get(1).map(|p| p.path.clone()) {
        let b = parse("# Board: Bot v2\n\n## [x] 1. Slash commands\nRegister /ping and /help.\n\n## [ ] 2. Moderation tools\nWarn, mute and a log channel.\n");
        snap.board_tasks.insert(p2.clone(), b.tasks(|_| None));
        snap.boards.insert(p2, Arc::new(b));
    }
}

fn demo_sessions(snap: &mut Snapshot) {
    let now = now_ms();
    // Fake projects and boards too, so a screenshot shows none of the user's real project names.
    snap.projects = [("Space Shooter", r"C:\code\space-shooter"), ("Discord Bot", r"C:\code\discord-bot"), ("Website", r"C:\code\website"), ("Video Tools", r"C:\code\video-tools"), ("Smart Home", r"C:\code\smart-home")]
        .iter().map(|(n, p)| crate::backend::Project { name: (*n).into(), path: (*p).into() }).collect();
    demo_board(snap, "board");
    let paths: Vec<String> = snap.projects.iter().map(|p| p.path.clone()).collect();
    let items: [(&str, Level, bool, &str, f64); 21] = [
        ("Fix the drone pathing bug", Level::You, true, "Needs permission: Bash cargo test --release", 30.0),
        ("Owner-only view toggle", Level::Busy, true, "Editing src/ServerScriptService/Admin.lua", 4.0),
        ("Shop UI polish", Level::Busy, true, "Running Bash: npm run build", 12.0),
        ("Weekly VOD highlights", Level::Busy, true, "Reading clips/2026-11-17/index.json", 20.0),
        ("Pick a save format", Level::You, true, "Asked you a question: JSON or binary saves?", 95.0),
        ("Leaderboard datastore", Level::Busy, true, "ToolSearch: select:mcp__game_studio__run_script", 7.0),
        ("Refactor the bot commands", Level::Busy, true, "Writing src/commands/music.ts", 3.0),
        ("Boss fight balancing", Level::Failed, true, "You've hit your session limit · resets 6:50am (America/New_York)", 240.0),
        ("Drone upgrade tree design", Level::Ready, true, "Done: the upgrade tree has 4 tiers and a prestige reset", 300.0),
        ("Bot slash commands", Level::Ready, true, "Done: registered 6 commands and tested them", 900.0),
        ("Map lighting pass", Level::Busy, true, "Generating material: wet asphalt", 15.0),
        ("Audit the remote events", Level::Busy, true, "Grep: FireServer across 41 scripts", 9.0),
        ("Thumbnail generator", Level::Ready, true, "Done: 12 thumbnails written to out/", 1800.0),
        ("Nightly stats digest", Level::Busy, true, "Bash: node digest.js --since yesterday", 25.0),
        ("Pet follow AI", Level::Done, false, "Finished 3h ago", 10800.0),
        ("Old matchmaking spike", Level::Done, false, "Finished yesterday", 90000.0),
        ("Trading system review", Level::Busy, true, "Reading TradeService.lua lines 200-420", 6.0),
        ("Discord welcome card", Level::Ready, true, "Done: welcome card renders at 2x", 600.0),
        ("Animation retargeting", Level::Busy, true, "generate_animation: idle → walk blend", 18.0),
        ("Lobby music loop", Level::Done, false, "Finished 5h ago", 18000.0),
        ("Clip auto-tagger", Level::Busy, true, "Running Bash: python tag.py --batch 40", 11.0),
    ];
    let models = ["claude-opus-5-5", "claude-fable-5-2", "claude-sonnet-5-5", "claude-haiku-5-5"];
    snap.sessions = items.iter().enumerate().map(|(i, (name, level, live, act, ago_s))| SessionView {
        session_id: format!("demo-{i}"), bg_id: None, remote_url: None,
        kind: (if i % 5 == 3 { "interactive" } else if i % 7 == 2 { "background" } else { "dashboard" }).into(),
        name: (*name).into(), cwd: paths[i % paths.len()].clone(), live: *live, level: *level,
        label: match level { Level::You => "Needs you", Level::Busy => "Working", Level::Ready => "Done", Level::Done => "Closed", Level::Failed => "Limit hit · resets 6:50am" }.into(),
        last_activity: Some((*act).into()), last_ts: now - ago_s * 1000.0, started_at: now - (ago_s + 600.0) * 1000.0,
        tokens_today: Some(((i as u64 * 7919) % 90 * 1000 + 600, 50_000)), tokens_total: Some((i as u64 * 7919) % 90 * 3000 + 5_000), model: Some(models[i % models.len()].into()),
        agents_running: if i % 6 == 1 { 2 } else { 0 }, context_pct: Some(((i * 13) % 80 + 5) as f64), is_our_chat: true,
        saved_model: None, saved_effort: None, add_dirs: if i == 0 { vec![r"C:\code\shared-lib".into()] } else { vec![] },
        branch: Some(if i == 0 { "feature/dash".into() } else { "main".into() }),
        board_step: None,
        board_gone: false,
    }).collect();
}

/// `--demo max`: 10 projects (some with very long names) and 30 chats with long titles, for layout checks.
fn demo_max(snap: &mut Snapshot) {
    demo_sessions(snap);
    let extra = [("An Extremely Long Project Name That Keeps On Going Forever", r"C:\code\long-one"), ("Inventory", r"C:\code\inventory"), ("Weather Station Firmware And Dashboard", r"C:\code\weather"), ("Docs", r"C:\code\docs"), ("Mobile App (React Native, iOS + Android)", r"C:\code\mobile")];
    snap.projects.extend(extra.iter().map(|(n, p)| crate::backend::Project { name: (*n).into(), path: (*p).into() }));
    let paths: Vec<String> = snap.projects.iter().map(|p| p.path.clone()).collect();
    let base = snap.sessions.clone();
    for i in 0..30 - base.len().min(30) {
        let mut s = base[i % base.len()].clone();
        s.session_id = format!("demo-x{i}");
        s.name = format!("A really long chat title number {i} that would never fit on any card or label");
        snap.sessions.push(s);
    }
    for (i, s) in snap.sessions.iter_mut().enumerate() { s.cwd = paths[i % paths.len()].clone(); }
}

/// Reading column of the chat feed, its text size, and the gaps around messages (user message / Claude text next to tool steps).
const MSG_COL: f32 = 740.0;
const MSG_FONT: f32 = 15.0;
const MSG_GAP: f32 = 32.0;
const TEXT_GAP: f32 = 20.0;

/// What the user said: a quiet bubble on the right of the reading column, as wide as its text, the time under it.
fn user_bubble(ui: &mut egui::Ui, text: &str, when: &str, maxw: f32) {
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
    let w = if text.len() > 600 { wrap } else { (ui.painter().layout(text.to_string(), font.clone(), TEXT, wrap).size().x.ceil() + 1.0).min(wrap) };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space((col - w - px * 2.0).max(0.0));
        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(14)).inner_margin(Margin::symmetric(px as i8, py as i8)).show(ui, |ui| {
            ui.set_width(w);
            ui.add(egui::Label::new(RichText::new(text).font(font).color(TEXT)).wrap().selectable(true));
        });
    });
    ui.add_space(-1.0);
    ui.allocate_ui_with_layout(Vec2::new(col, 14.0), Layout::right_to_left(Align::Center), |ui| { ui.add_space(4.0); ui.label(RichText::new(when).size(11.0).color(DIM2)); });
}

/// "45s", "12m", "3h 05m", "2d 4h".
fn fmt_dur(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s < 60 { format!("{s}s") } else if s < 3600 { format!("{}m", s / 60) } else if s < 86400 { format!("{}h {:02}m", s / 3600, s % 3600 / 60) } else { format!("{}d {}h", s / 86400, s % 86400 / 3600) }
}

/// The chat's mission HUD: big coloured stat tiles for what Claude has done, and a bar with the mix of it.
fn hud(ui: &mut egui::Ui, s: &SessionView, feed: &FeedView, ready: bool, working: bool) {
    let st = if ready { feed.stats.clone() } else { Default::default() };
    let plus = if st.partial { "+" } else { "" };
    let n = |v: usize| format!("{v}{plus}");
    let start = if s.started_at > 0.0 { s.started_at } else { st.first_ts };
    let end = if working { now_ms() } else { s.last_ts.max(start) }; // stops ticking once Claude is done
    let time = if start > 0.0 { fmt_dur((end - start) / 1000.0) } else { "—".into() };
    let mut tiles: Vec<(&str, String, String, Color32, String)> = vec![
        ("Time", time, if working { "so far" } else { "total" }.into(), YOU, "How long this session has been going".into()),
        ("Commands", n(st.commands), String::new(), OK, "Shell commands Claude ran".into()),
        ("Files changed", n(st.files_changed), format!("{} edits", st.edits), ACCENT2, "Different files Claude edited or wrote".into()),
        ("Files read", n(st.files_read), format!("{} reads", st.reads), BUSY, "Different files Claude opened".into()),
    ];
    if let Some((o, i)) = s.tokens_today { tiles.push(("Tokens today", fmt_tokens(o), "out".into(), MAYBE, format!("{} out / {} in today", fmt_tokens(o), fmt_tokens(i)))); }
    if let Some(c) = s.context_pct { tiles.push(("Context", format!("{}%", c.round()), "used".into(), bar_color(c), "How full Claude's memory of this chat is".into())); }
    if !feed.subagents.is_empty() {
        let run = feed.subagents.iter().filter(|a| a.state == "running").count();
        tiles.push(("Agents", feed.subagents.len().to_string(), if run > 0 { format!("{run} running") } else { String::new() }, PINK, "Helper agents this session started".into()));
    }
    tiles.push(("Searches", n(st.searches + st.web), if st.web > 0 { format!("{} web", st.web) } else { String::new() }, CYAN, "Code and file searches, plus web lookups".into()));
    let gap = 8.0;
    let avail = ui.available_width();
    // One row only (a second row would eat the feed in small windows): drop tiles from the end, least important last in the list.
    let fit = (((avail + gap) / (100.0 + gap)).floor() as usize).max(1);
    tiles.truncate(fit);
    let per_row = tiles.len() as f32;
    let w = ((avail - gap * (per_row - 1.0)) / per_row).floor();
    let note = if st.partial { "\n(Long chat: counts cover its most recent part, hence the +.)" } else { "" };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
        for (label, value, sub, col, tip) in &tiles {
            stat_tile(ui, w, label, value, sub, *col).on_hover_text(format!("{tip}{note}"));
        }
    });
    let parts = [(st.commands as f32, OK, "commands"), (st.reads as f32, BUSY, "reads"), (st.edits as f32, ACCENT2, "edits"),
        (st.searches as f32, CYAN, "searches"), (st.web as f32, MAYBE, "web"), (st.agents as f32, PINK, "agents"), (st.other as f32, YOU, "other")];
    if parts.iter().any(|p| p.0 > 0.0) { ui.add_space(6.0); mix_bar(ui, &parts); }
}

/// The live "what Claude is doing now" card at the end of the timeline, with orbiting sparks around the avatar.
fn now_card(ui: &mut egui::Ui, current: Option<&str>, since: Option<f64>, steps: usize, maxw: f32) -> egui::Pos2 {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 9.0;
        let av = avatar(ui, 28.0, true);
        orbiters(ui, av.center(), 21.0, [BUSY, MAYBE, ACCENT2]);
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

/// Tool glyph in a tinted box, coloured like its timeline node.
fn icon_box(ui: &mut egui::Ui, tool: &str) {
    let (col, _) = tool_style(tool);
    let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
    ui.painter().rect(r, 6.0, alpha(col, 0.2), Stroke::new(1.0, alpha(col, 0.6)), egui::StrokeKind::Inside);
    tool_icon(ui.painter(), r.center(), tool, col.lerp_to_gamma(Color32::WHITE, 0.45));
}

/// Rounded suggestion pill on the new-chat screen (CSS .suggest button).
fn suggestion(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(12.5), DIM);
    let (rect, resp) = ui.allocate_exact_size(g.size() + Vec2::new(26.0, 10.0), Sense::click());
    let h = resp.hovered();
    let rect = if h { rect.translate(Vec2::new(0.0, -1.0)) } else { rect };
    ui.painter().rect(rect, rect.height() / 2.0, white(if h { 0.06 } else { 0.04 }), Stroke::new(1.0, if h { alpha(ACCENT, 0.65) } else { LINE2 }), egui::StrokeKind::Inside);
    ui.painter().galley_with_override_text_color(rect.center() - g.size() / 2.0, g, if h { TEXT } else { DIM });
    if h { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    resp
}


/// 24 hourly bars with the web's orange gradient (CSS .spark).
fn sparkline(ui: &mut egui::Ui, hourly: &[u64; 24]) {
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
        if i == 23 { p.rect_filled(bar.expand(2.0), 3.0, alpha(ACCENT2, 0.25)); }
        let mut m = egui::Mesh::default();
        m.colored_vertex(bar.left_top(), alpha(ACCENT2, a)); m.colored_vertex(bar.right_top(), alpha(ACCENT2, a));
        m.colored_vertex(bar.right_bottom(), alpha(ACCENT, a)); m.colored_vertex(bar.left_bottom(), alpha(ACCENT, a));
        m.add_triangle(0, 1, 2); m.add_triangle(0, 2, 3);
        p.add(egui::Shape::mesh(m));
    }
}

/// Add = open the folder dialog; Set(main, extras) = the new checked set.
enum DirAct { None, Add, Set(String, Vec<String>) }

/// The 📁 folder dropdown: a checkbox per project (plus any other checked folder). `main` is the folder
/// the chat runs in; the other checked ones go to --add-dir. `main_movable` (new chat only): unchecking
/// main hands it to the next checked folder; in a running chat main is fixed.
fn folders_combo(ui: &mut egui::Ui, salt: &str, main: &mut String, extras: &[String], projects: &[Project], main_movable: bool) -> DirAct {
    let mut act = DirAct::None;
    let name_of = |p: &str| projects.iter().find(|x| same_dir(&x.path, p)).map(|x| x.name.clone()).unwrap_or_else(|| basename(p));
    let mut text = if main.is_empty() { "📁 Pick a project".to_string() } else { format!("📁 {}", name_of(main)) };
    if !extras.is_empty() { text.push_str(&format!("  +{}", extras.len())); }
    // Rows: every project, then checked folders that aren't projects.
    let mut rows: Vec<(String, String)> = projects.iter().map(|p| (p.path.clone(), p.name.clone())).collect();
    for d in std::iter::once(&*main).chain(extras) { if !d.is_empty() && !rows.iter().any(|r| same_dir(&r.0, d)) { rows.push((d.clone(), basename(d))); } }
    let r = egui::ComboBox::from_id_salt(salt).selected_text(text).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        ui.set_min_width(280.0);
        ui.label(RichText::new("Check every folder Claude should work in").size(11.5).color(DIM));
        for (path, name) in &rows {
            let is_main = !main.is_empty() && same_dir(path, main);
            let mut on = is_main || extras.iter().any(|d| same_dir(d, path));
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                let r = ui.add_enabled(!is_main || main_movable, egui::Checkbox::new(&mut on, RichText::new(name).color(TEXT)));
                if is_main { ui.label(RichText::new("main").size(10.5).color(DIM)); }
                let r = r.on_hover_text(path);
                if r.changed() {
                    let mut list: Vec<String> = extras.to_vec();
                    let mut m = main.clone();
                    if on {
                        if m.is_empty() { m = path.clone(); } else { list.push(path.clone()); }
                    } else if is_main {
                        if list.is_empty() { return; } // keep at least one folder
                        m = list.remove(0);
                    } else {
                        list.retain(|d| !same_dir(d, path));
                    }
                    *main = m.clone();
                    act = DirAct::Set(m, list);
                }
            });
        }
        ui.separator();
        if ui.add(egui::Button::new("Other folder…").min_size(Vec2::new(ui.available_width(), 30.0))).clicked() { act = DirAct::Add; ui.close(); }
    });
    r.response.on_hover_text("Folders Claude works in. The main one is where the chat runs; the others are added with --add-dir. Changing them restarts an idle chat; the conversation carries on.");
    act
}

/// MODELS alias ("opus", ...) for a model id like "claude-opus-5-5"; "" if unknown or default.
fn model_alias(m: &str) -> &'static str {
    let low = m.to_lowercase();
    MODELS.iter().map(|x| x.0).find(|a| !a.is_empty() && low.contains(a)).unwrap_or("")
}

fn same_dir(a: &str, b: &str) -> bool { let n = |s: &str| s.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase(); n(a) == n(b) }

#[cfg(test)]
mod tests {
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
