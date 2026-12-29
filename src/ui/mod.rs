// Everything you see. Draws the latest Snapshot/FeedView from the backend; never blocks on IO.
// Painting primitives live in look.rs.

mod board_kanban;
mod board_nav;
mod board_view;
pub(crate) mod builds_view;
pub(crate) mod chat_view;
pub mod code_view;
mod composer;
mod demo;
pub mod editor;
mod git_view;
mod md;
mod panels;
pub mod phone_view;
pub mod panes;
mod dock;
pub use dock::TRACE as DOCK_TRACE;
pub mod terminal_view;
mod windows;
pub mod water;
pub use board_view::{wait_says, worktree_merge, MERGE_SAYS};
use chat_view::*;
use composer::*;
use demo::*;
pub use demo::demo_phone_board;

use crate::backend::*;
use crate::chat::Pending;
use crate::look::*;
use crate::transcript::FeedKind;
use crate::usage::{Limit, Outlook, FIVE_HOUR_MS, WEEK_MS};
use crate::util::*;
use eframe::egui::{self, Align, Color32, CornerRadius, Key, Layout, Margin, RichText, Sense, Shadow, Stroke, Vec2};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};

// ---------- palette ----------
// Themed colours are `Tone`s (their value comes from the theme picked in Settings, `crate::theme`); the black ground and the
// white-alpha lines are the same in every theme.
use crate::theme::{self, Tone};
pub const BG: Tone = Tone(theme::BG);
/// How many chats' feeds the window keeps to show at once when they are opened again, and how long a pane waits for a feed without saying so.
const FEEDS_KEPT: usize = 12;
const FEED_WAIT: Duration = Duration::from_millis(400);
/// The ground of every pane and tab: plain black (user, 2026-12-13: no star field or colour wash behind any tab).
pub const PANE_FILL: Color32 = Color32::BLACK;
pub const HEAD_FILL: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 90);
/// The darker well a terminal or a command log sits in: see-through, so the pane's ground shows in it too.
pub const WELL_FILL: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 120);
pub const PANEL: Tone = Tone(theme::PANEL);
pub const PANEL2: Tone = Tone(theme::PANEL2);
pub const PANEL3: Tone = Tone(theme::PANEL3);
/// egui's hovered widget fill.
pub const HOVER: Tone = Tone(theme::HOVER);
pub const LINE: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18); // rgba(255,255,255,.07)
pub const LINE2: Color32 = Color32::from_rgba_premultiplied(33, 33, 33, 33); // rgba(255,255,255,.13)
pub const TEXT: Tone = Tone(theme::TEXT);
pub const DIM: Tone = Tone(theme::DIM);
pub const DIM2: Tone = Tone(theme::DIM2);
pub const ACCENT: Tone = Tone(theme::ACCENT);
pub const ACCENT2: Tone = Tone(theme::ACCENT2);
/// Dark text on the accent (primary buttons, chips that are on).
pub const ON_ACCENT: Tone = Tone(theme::ON_ACCENT);
// Status colours keep their hue in every theme, so they read the same everywhere.
pub const YOU: Color32 = Color32::from_rgb(0xf5, 0xb9, 0x42);
pub const BUSY: Color32 = Color32::from_rgb(0x5a, 0xa9, 0xff);
pub const DONE: Color32 = Color32::from_rgb(0x5c, 0x64, 0x76);
pub const OK: Color32 = Color32::from_rgb(0x43, 0xd1, 0x8e);
pub const BAD: Color32 = Color32::from_rgb(0xff, 0x5d, 0x5d);
pub const MAYBE: Color32 = Color32::from_rgb(0xc7, 0x8b, 0xff);
/// Peach for data and states that once used the accent (output tokens, a step under check, file edits): fixed, so it never matches a theme's accent.
pub const PEACH: Color32 = Color32::from_rgb(0xf3, 0xa3, 0x5c);

/// Commands typed at the start of a chat message; handled by the dashboard, not sent to Claude.
const CHAT_COMMANDS: [(&str, &str); 2] = [("/now", "stop the current turn and send this message right away"), ("/stop", "stop the current turn and drop queued messages")];

pub const EFFORTS: [(&str, &str); 6] = [("", "Default effort"), ("low", "Low effort"), ("medium", "Medium effort"), ("high", "High effort"), ("xhigh", "Extra-high effort"), ("max", "Max effort")];
pub const MODES: [(&str, &str); 4] = [("auto", "Auto permissions"), ("manual", "Ask before every action"), ("acceptEdits", "Allow edits, ask for commands"), ("plan", "Plan only")];
const VERBS: [&str; 8] = ["Thinking", "Working", "Tinkering", "Cooking", "Pondering", "Crafting", "Untangling", "Brewing"];
const SUGGEST: [&str; 4] = ["Give me a tour of this project", "Find bugs and fix them", "What should I work on next?", "Make the UI more polished"];

fn level_color(l: Level) -> Color32 { match l { Level::You => YOU, Level::Ready => OK, Level::Busy => BUSY, Level::Done => DONE, Level::Failed => BAD } }
fn kind_label(k: &str) -> &str { match k { "dashboard" => "💬 chat", "background" => "⚙ background", "interactive" => "⌨ terminal", "closed" => "◌ closed", x => x } }
pub fn bar_color(p: f64) -> Color32 { if p >= 90.0 { BAD } else if p >= 70.0 { YOU } else { OK } }

/// What a pane shows (`panes.rs`: where each opens, which slot has it).
#[derive(Clone, PartialEq, Debug)]
pub enum Sel { None, New(String), Session(String), /** One inspector tab (Activity, Commands, Console, Plan) of a chat, as a pane of its own. */ Tab(String, crate::home_layout::Tab), /** Dev board: one project's path, or "" for the first board with work left. */ Board(String), /** Token usage history. */ Usage, /** The PC's build queue and its threads. */ Builds, /** Terminals of a project (its path). */ Term(String), /** Git pane: a project's path, or "" = the first repo that needs something. */ Git(String) }

#[derive(Clone, Copy, PartialEq)]
enum Filter { All, You, Busy }

#[derive(Default)]
struct AddProject { path: String, name: String, kind: usize, desc: String, model: Option<String> }

pub struct Prefs { pub sound: bool, pub hide_done: bool, pub project: Option<String>, pub model: String, pub mode: String, pub new_project: String,
    /// Dev board: projects whose board the user closed (hidden from the tabs and the count; BOARD.md stays).
    pub closed_boards: HashSet<String>,
    /// Home view: right panel (chat / inspector) width the user dragged out (None = automatic).
    pub home_w: Option<f32>,
    /// Home view sidebar: text size factor (`home_layout::SCALE_MIN..=SCALE_MAX`, saved as `sideScale`) and the width the user dragged out (`sideW`, None = automatic).
    pub side_scale: f32,
    pub side_w: Option<f32>,
    /// Text box heights the user dragged out (`look::size_grip`), by box kind.
    pub box_h: crate::look::BoxHeights,
    /// Top bar plan meters: bar length the user dragged out (drag the meters' left edge).
    pub meter_bar: f32,
    /// The dock as the app last left it (views, their layout, which are popped out, last opened); reopened on start. Saved as `dock`,
    /// plus the last opened view as `lastSel` (what older builds read; their `panes` key is still read here).
    pub panes: panes::Panes,
    /// Public mode: the home view shows demo data instead of the real projects and chats.
    pub public: bool,
    /// Sidebar: the projects with no chats folded away (`quietFolded`).
    pub quiet_folded: bool,
    /// Dev board: steps as the metro map instead of the list (`boardMap`; a narrow pane is always the list).
    pub board_map: bool,
    /// Dev board: the plan (`# Feature` number) picked on each board, by project path (`boardPlans`; none = all plans).
    pub board_plans: std::collections::BTreeMap<String, u32>,
    /// Colour theme (`crate::theme::THEMES` key; "" = the default).
    pub theme: String,
    /// Water Mode (`waterMode`): chats get a "Water" tab (`water.rs`); and the estimate's exaggeration factor (`waterScale`, 1 = the estimate).
    pub water: bool,
    pub water_scale: f64,
    /// A chat's row, header and working line show its cost at API prices (`showCost`, default) or its tokens: `util::SHOW_COST`.
    pub show_cost: bool,
    /// End the Claude of chats that have been idle for an hour (`closeIdle`, default on): `Backend::rest_tick`.
    pub close_idle: bool,
    /// Home sidebar grouping, ••• › Group by (`homeMode`: "tree" or "status").
    pub home_mode: crate::home_layout::Mode,
    /// Set when `ui-prefs.json` couldn't be read at the start: this run shows the defaults.
    late: Option<Arc<LatePrefs>> }

/// Saving while (and after) `ui-prefs.json` couldn't be read: only what was changed in this run goes into it, the rest keeps what the file holds.
struct LatePrefs { start: Value, state: std::sync::Mutex<LateState> }
#[derive(Default)]
struct LateState { /** what the file held, once it could be read */ file: Option<Value>, /** the last save asked for */ now: Option<Value>, changed: HashSet<String> }
impl LatePrefs {
    fn new(start: Value) -> Self { LatePrefs { start, state: Default::default() } }
    /// `write` runs under the lock, so an older value never lands last.
    fn save(&self, v: Value, write: impl FnOnce(Value)) {
        let mut s = self.state.lock().unwrap();
        for (k, x) in v.as_object().into_iter().flatten() { if self.start[k] != *x { s.changed.insert(k.clone()); } }
        s.now = Some(v);
        s.write(write);
    }
    /// The file could be read (None = it is gone).
    fn arrived(&self, path: &std::path::Path, file: Option<Value>, write: impl FnOnce(Value)) {
        let mut s = self.state.lock().unwrap();
        s.file = Some(file.unwrap_or_else(|| json!({})));
        set_unread(path, false);
        s.write(write);
    }
}
impl LateState {
    fn write(&self, write: impl FnOnce(Value)) {
        let (Some(mut all), Some(now)) = (self.file.clone(), &self.now) else { return };
        for k in &self.changed { all[k] = now[k].clone(); }
        write(all);
    }
}

impl Prefs {
    fn file() -> std::path::PathBuf { data_dir().join("ui-prefs.json") }
    pub fn load() -> Self {
        let (f, passive) = (Self::file(), crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed));
        let mut p = Self::from_json(&load_or_mark(&f, passive));
        if is_unread(&f) && !passive {
            let late = Arc::new(LatePrefs::new(p.to_json()));
            p.late = Some(late.clone());
            std::thread::spawn(move || { let v = load_when_readable(&f, false, Some); late.arrived(&f, v, |v| write_later(f.clone(), v)); });
        }
        p
    }
    fn from_json(v: &Value) -> Self {
        Prefs {
            late: None,
            sound: v["sound"].as_bool().unwrap_or(true), hide_done: v["hideDone"].as_bool().unwrap_or(false),
            project: vstr(&v, "project").map(Into::into),
            model: vstr(&v, "model").unwrap_or("").into(), mode: vstr(&v, "mode").unwrap_or("auto").into(), new_project: vstr(&v, "newProject").unwrap_or("").into(),
            closed_boards: v["closedBoards"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(Into::into)).collect(),
            home_w: v["homePanelW"].as_f64().map(|w| w as f32).filter(|w| w.is_finite() && *w > 0.0),
            side_scale: v["sideScale"].as_f64().map_or(crate::home_layout::SCALE_DEFAULT, |x| crate::home_layout::Dims::clamp_scale(x as f32)),
            side_w: v["sideW"].as_f64().map(|w| w as f32).filter(|w| w.is_finite() && *w >= crate::home_layout::SIDE_W_MIN),
            box_h: v["boxHeights"].as_object().into_iter().flatten().filter_map(|(k, h)| h.as_f64().map(|h| (k.clone(), h as f32))).filter(|(_, h)| h.is_finite() && *h > 0.0).collect(),
            meter_bar: v["meterBar"].as_f64().map(|w| w as f32).filter(|w| w.is_finite()).unwrap_or(crate::look::METER_BAR_DEFAULT).clamp(*crate::look::METER_BAR_RANGE.start(), *crate::look::METER_BAR_RANGE.end()),
            panes: panes::Panes::from_prefs(&v),
            public: v["publicMode"].as_bool().unwrap_or(false) || std::env::var_os("CATZ_PUBLIC").is_some(), // env var: public mode for one run (shots)
            quiet_folded: v["quietFolded"].as_bool().unwrap_or(false),
            board_map: match std::env::var("CATZ_BOARD").ok().as_deref() { Some("map") => true, Some(_) => false, None => v["boardMap"].as_bool().unwrap_or(false) }, // env var: "map" or "list" for one run (shots)
            board_plans: v["boardPlans"].as_object().into_iter().flatten().filter_map(|(k, n)| Some((k.clone(), u32::try_from(n.as_u64()?).ok()?))).collect(),
            theme: vstr(&v, "theme").unwrap_or("").into(),
            water: match std::env::var("CATZ_WATER").ok().as_deref() { Some("0") => false, Some(_) => true, None => v["waterMode"].as_bool().unwrap_or(false) }, // env var: Water Mode on (or "0" off) for one run (shots)
            water_scale: v["waterScale"].as_f64().filter(|x| x.is_finite()).unwrap_or(1.0).clamp(*water::EXAGGERATION.start(), *water::EXAGGERATION.end()),
            show_cost: match std::env::var("CATZ_SHOW").ok().as_deref() { Some("tokens") => false, Some(_) => true, None => v["showCost"].as_bool().unwrap_or(true) }, // env var: "tokens" or "cost" for one run (shots)
            close_idle: v["closeIdle"].as_bool().unwrap_or(true),
            home_mode: if vstr(&v, "homeMode") == Some("status") { crate::home_layout::Mode::Status } else { crate::home_layout::Mode::Tree },
        }
    }
    fn save(&self) {
        if crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { return; } // --shot never writes prefs
        match &self.late { None => write_later(Self::file(), self.to_json()), Some(l) => l.save(self.to_json(), |v| write_later(Self::file(), v)) }
    }
    fn to_json(&self) -> Value {
        json!({ "sound": self.sound, "closeIdle": self.close_idle, "hideDone": self.hide_done, "project": self.project,
            "model": self.model, "mode": self.mode, "newProject": self.new_project,
            "closedBoards": self.closed_boards.iter().collect::<Vec<_>>(), "homePanelW": self.home_w, "sideScale": self.side_scale, "sideW": self.side_w, "boxHeights": self.box_h, "meterBar": self.meter_bar, "lastSel": self.panes.views.get(self.panes.last).map(panes::code).unwrap_or_default(), "dock": self.panes.to_json(), "publicMode": self.public, "quietFolded": self.quiet_folded, "boardMap": self.board_map, "boardPlans": self.board_plans,"theme": self.theme, "waterMode": self.water, "waterScale": self.water_scale, "showCost": self.show_cost, "homeMode": if self.home_mode == crate::home_layout::Mode::Status { "status" } else { "tree" } })
    }
}

pub struct Ui {
    pub b: Arc<Backend>,
    md: CommonMarkCache,
    /// Feed item layout (height, timeline node offset + colour) by content hash: items outside the viewport become spacers.
    row_cache: HashMap<u64, (f32, Option<(Vec2, Color32)>)>,
    /// The dock: every open view's slot, the tile layout (sidebar + docked panes), which are popped out, the one opened last.
    pub panes: panes::Panes,
    /// The pane being drawn (outside drawing: the one opened last): `select(Sel::None)` closes it, its composer takes the focus.
    cur_pane: usize,
    /// The drawn pane: can it move left / right; its rect (files dropped on it go to its composer); is it in its own window.
    pane_moves: (bool, bool),
    pane_rect: egui::Rect,
    pane_float: bool,
    /// The drawn pane is the only one beside the sidebar (narrow window): nothing to drag it onto.
    pane_solo: bool,
    /// A pane header's ‹ › ✕ / pop-out clicked this frame: (pane, what).
    pane_act: Option<(panes::Pane, crate::home::Ctl)>,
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
    att_tx: std::sync::mpsc::Sender<(BoxKey, Result<crate::attach::Image, String>)>,
    att_rx: std::sync::mpsc::Receiver<(BoxKey, Result<crate::attach::Image, String>)>,
    att_busy: Arc<std::sync::atomic::AtomicUsize>, // decodes in flight
    /// Files and folders (not images) waiting to go with the next message, per composer key: (path, is folder).
    /// Sent as a list of paths under the text; Claude reads them from disk.
    att_paths: HashMap<String, Vec<(std::path::PathBuf, bool)>>,
    /// What the 📎 Files… / Folder… dialogs picked (they run off the UI thread): (composer key, paths).
    pick_tx: std::sync::mpsc::Sender<(BoxKey, Vec<std::path::PathBuf>)>,
    pick_rx: std::sync::mpsc::Receiver<(BoxKey, Vec<std::path::PathBuf>)>,
    /// Extra folders for the chat on the new-chat screen (besides the project folder).
    new_dirs: Vec<String>,
    /// Folders picked in the (threaded) folder dialog: (None = new chat | Some(session id), folders).
    dir_tx: std::sync::mpsc::Sender<(Option<BoxKey>, Vec<String>)>,
    dir_rx: std::sync::mpsc::Receiver<(Option<BoxKey>, Vec<String>)>,
    /// Those for a chat that the snapshot doesn't have (yet: Claude gave it a new id while the dialog was open), and since when.
    late_dirs: Vec<(BoxKey, Vec<String>, Instant)>,
    answers: HashMap<String, String>,
    qsel: HashMap<String, Vec<HashSet<usize>>>,
    add_project: Option<AddProject>,
    /// Rename dialog: (project path, name being edited).
    rename_project: Option<(String, String)>,
    /// The project MCP servers window: project path, its On / Off choices being edited (None until first drawn: filled from the snapshot).
    project_mcp: Option<(String, Option<HashMap<String, bool>>)>,
    /// "Pause all" clicked: waiting on the confirm window.
    confirm_pause_all: bool,
    /// A working chat's close was clicked: its id and the window that asks (a popped-out pane asks in its own).
    confirm_close: Option<(String, egui::ViewportId)>,
    /// The Settings window: the tab it shows (0 General, 1 Phone, 2 API key); None = closed.
    settings: Option<usize>,
    shown_toasts: Vec<Toast>,
    focus_composer: bool,
    focus_search: bool,
    logs: Option<String>, // bg id whose log window is open
    agents_open: bool,
    /// Tool ids of the folded steps the user opened in a chat's feed (all of a run's; `chat_view::folds`).
    steps_open: HashSet<String>,
    /// Per pane: the files each turn of its feed changed (`chat_view::turn_files`), with what they were counted from.
    turn_files: HashMap<usize, TurnFilesOf>,
    pub attention: (usize, usize), // (needs you, working) for the tray tooltip
    answered: HashSet<String>, // request_ids already answered: hide their cards until the feed catches up
    req_owner: HashMap<String, String>, // request_id -> session id, so answers/qsel/answered can be cleaned per session
    new_effort: String, // new-chat screen: --effort for the chat about to start ("" = default); resets after each send
    new_area: String, // new-chat screen: area (topic path) the chat is filed under once it starts ("" = let the dashboard suggest one)
    new_pending: Option<String>, // area of the new-chat send in flight (the backend files the chat; this only restores the choice if the send fails)
    starting: bool, // new-chat screen: a send is in flight, waiting for take_select to switch to the new chat
    sel_mark: HashMap<usize, (u64, Instant)>, // per slot: feed version and time when its chat was opened; older feeds are stale
    /// The feeds shown last, newest at the end (`FEEDS_KEPT`): a chat opened again shows its text at once, while the backend builds its feed anew.
    feeds_seen: Vec<(String, Arc<FeedView>)>,
    /// Per slot: the chat whose feed was drawn there last, and in which frame (`Ui::held_chat`).
    feed_drawn: HashMap<usize, (String, u64)>,
    /// The last panes (`Prefs::panes`) have been reopened (or there was nothing to reopen).
    sel_restored: bool,
    /// Finished chats the user hasn't looked at yet (`seen-chats.json`): stamped while a chat is drawn in a focused window.
    seen: crate::seen::Seen,
    /// Sidebar size factor as the home view has it (for the Settings window's slider) and a change made there, applied after the home view is drawn.
    side_scale_now: f32, set_side_scale: Option<f32>,
    /// Sidebar grouping (Tree / Status) as the home view has it, and a choice made in ••• › Group by, applied after the home view is drawn.
    home_mode: crate::home_layout::Mode, set_home_mode: Option<crate::home_layout::Mode>,
    condensed: bool, set_condensed: Option<bool>, // chat density as the ••• menu shows it; a choice made there is applied after the home view is drawn
    text_focus_prev: bool, // a text field had focus at the end of the last frame (egui drops focus on Esc before we see it)
    popup_prev: bool, // a popup/menu was open at the end of the last frame
    /// `--shot --demo [perm|ask]` only: draw fake pending cards and subagents over the selected session (see demo_feed).
    pub demo: Option<String>,
    /// Usage view: the range the chart shows (0 = last hour .. 4 = last 12 months), and whether it counts all tokens or output only.
    usage_range: usize,
    usage_all: bool,
    /// The rows under the chart, kept until the counts, the range or the projects change.
    usage_rows: Option<panels::UsageRows>,
    /// Dev board: the task whose prompt shows under the pipeline, per project path.
    board_pick: HashMap<String, u32>,
    /// Dev board: a step waiting on "Delete" confirmation (project path, step id).
    board_del: Option<(String, u32)>,
    board_clear: Option<(String, bool)>,
    /// Phone alerts (ntfy) settings shown in the Settings window.
    notify: crate::notify::Settings,
    /// API key settings: only the last 4 characters of the saved key and the text being typed; the key itself is never held here after saving.
    api_key_tail: Option<String>,
    api_key_input: String,
    api_spend: Option<(std::time::Instant, (f64, u64, f64, Option<f64>))>,
    api_cap_input: String,
    /// The global "New chats run on" choice (API credit = true); read when the settings open and after a click.
    api_chat_credit: bool,
    api_credit_input: String,
    /// Dev board: projects whose finished stages are listed instead of folded into one line.
    board_unfold: HashSet<String>,
    /// Dev board with no boards yet: which project "Plan it" writes to.
    board_plan_proj: String,
    /// Dev board: the board tab last shown, reopened by the sidebar button ("" = first with work left).
    board_plan_proj_last: String,
    /// Dev board: the open chat whose project it went to last (`board_follow`).
    board_chat: String,
    home: crate::home::HomeView,
    /// How many views sat in the dock last frame: when the last one closes, the Home page shows.
    docked_prev: usize,
    /// "Catz Code" was clicked: the Home page covers the docked panes. Their layout stays; opening any view (or Esc) brings them back.
    home_page: bool,
    /// Git pane: ticks, the picked file, the commit message.
    git: git_view::GitUi,
    /// A view a pane asked to open while it was drawn (applied after the panes are drawn).
    pane_open: Option<Sel>,
    /// The handle held down right now (a pane's grip or title, a tab of a tab group, a chat's tab label): `dock::Drag`.
    drag: Option<dock::Drag>,
    /// The tab each chat pane shows in place of its feed (slot -> tab; no entry = the chat itself). Memory only.
    chat_tab: HashMap<usize, crate::home_layout::Tab>,
    /// The new chat ids (`Backend::phone_remap`) the panes have taken over: old -> new (`follow_ids`).
    followed: HashMap<String, String>,
    /// New ids of which one of the two has happened, and the other is still to come: the pane took it over, the backend asked to show it (`is_follow`).
    follow_due: HashSet<String>,
    /// Every new id `follow_ids` has moved a message box to, oldest first: (old, new). What comes back later finds its box by it (`box_now`).
    renames: Vec<(String, String)>,
    /// How many `renames` there were when a chat was last on screen under this id: a failed send comes back with only the id.
    shown_at: HashMap<String, usize>,
    /// Message boxes whose cursor, undo and keyboard focus are still under an old id: new id -> the old ones (`composer` takes them, in its own window).
    box_from: HashMap<String, Vec<String>>,
    /// Tests: drawn in place of the backend's snapshot, which its threads replace at any time.
    #[cfg(test)]
    test_snap: Option<Arc<Snapshot>>,
    /// Since when the dock differs from the saved one (ui-prefs is written once it has been still for a moment).
    panes_dirty: Option<Instant>,
}

/// A message box's key as noted when something was started for it, and how many `Ui::renames` there were then: an old chat opened again
/// keeps what is started from it after the rename.
type BoxKey = (String, usize);

/// The folders `picked` that aren't in `list` yet, nor the chat's own.
fn add_dirs(list: &mut Vec<String>, picked: &[String], cwd: &str) { for d in picked { if !same_dir(d, cwd) && !list.iter().any(|x| same_dir(x, d)) { list.push(d.clone()); } } }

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
        if ui.is_rect_visible(r) { ui.ctx().request_repaint_after(Duration::from_millis(120)); } // scrolled out of the list: no frames for it
    }
    ui.painter().circle_filled(c, 4.0, color);
}

/// One tile of the meters drop-down. Every tile has the same height and four lines at the same places: label, big value, two small lines.
struct MeterTile { ui: egui::Ui, r: egui::Response }
const METER_H: f32 = 86.0;
impl MeterTile {
    /// `ring` = percent and even pace for a ring on the left; `text_w` = room for the lines.
    fn new(ui: &mut egui::Ui, ring_at: Option<(f64, Option<f64>)>, text_w: f32) -> MeterTile {
        let left = if ring_at.is_some() { 58.0 } else { 12.0 };
        let (rect, r) = ui.allocate_exact_size(Vec2::new(left + text_w + 12.0, METER_H), Sense::hover());
        ui.painter().rect(rect, 14.0, white(0.035), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        let at = |x: f32, y: f32, w: f32, h: f32| egui::Rect::from_min_size(rect.min + Vec2::new(x, y), Vec2::new(w, h));
        if let Some((pct, even)) = ring_at { ring(&mut ui.new_child(egui::UiBuilder::new().max_rect(at(8.0, (METER_H - 42.0) / 2.0, 42.0, 42.0))), pct, 42.0, even); }
        let ui = ui.new_child(egui::UiBuilder::new().max_rect(at(left, 7.0, text_w, METER_H - 14.0)));
        MeterTile { ui, r }
    }
    /// Line `i` (0 = label, 1 = value, 2 and 3 = small lines; 2 may use the room of both).
    fn line(&mut self, i: usize, add: impl FnOnce(&mut egui::Ui)) {
        let (y, h) = [(0.0, 18.0), (18.0, 24.0), (42.0, 15.0), (57.0, 15.0)][i];
        let m = self.ui.max_rect();
        let rect = egui::Rect::from_min_size(m.min + Vec2::new(0.0, y), Vec2::new(m.width(), h));
        let mut ui = self.ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
        ui.spacing_mut().item_spacing.x = 6.0;
        add(&mut ui);
    }
    fn small(&mut self, i: usize, text: &str, col: Color32) { self.line(i, |ui| { ui.add(egui::Label::new(RichText::new(text).size(11.0).color(col)).selectable(false).truncate()); }); }
    fn label(&mut self, text: &str) { self.line(0, |ui| { ui.add(egui::Label::new(RichText::new(text).size(11.5).color(DIM)).selectable(false)); }); }
}

/// What a plan limit says, worded once for the meters drop-down and the usage view.
struct LimitInfo { /** percent shown, 0..100 */ pct: i64, /** share of the window gone by: the white tick */ even: Option<f64>,
    /** tokens left, or how the use compares with the clock */ left: String, left_col: Color32,
    /** when it fills up, if it likely does before the reset ("full in 1–2.5 h"), or that it's too early to tell */ ahead: Option<String>, ahead_col: Color32, reset: String, tip: String }

impl LimitInfo {
    /// What is left and when it fills up, on one line: the usage view and the phone.
    fn line(&self) -> (String, Color32) {
        match &self.ahead { Some(a) if self.left.is_empty() => (a.clone(), self.ahead_col), Some(a) => (format!("{}, {a}", self.left), self.ahead_col), None => (self.left.clone(), self.left_col) }
    }
}

/// A stretch of time from now in words, no finer than a prediction is: "20–45 min", "1–2.5 h", "2–3.5 d"; "~2 h" when both ends round to the same.
/// No `to`: only the early end, rounded down.
fn span_words(from: f64, to: Option<f64>) -> String {
    let far = to.unwrap_or(from);
    let (unit, step, name) = if far < 90.0 * 60e3 { (60e3, 5.0, "min") } else if far < 10.0 * 3600e3 { (3600e3, 0.5, "h") } else if far < 36.0 * 3600e3 { (3600e3, 1.0, "h") } else { (86400e3, 0.5, "d") };
    let at = |ms: f64, down: bool| { let x = ms / unit / step; ((if down { x.floor() } else { x.round() }) * step).max(step) };
    match to {
        None => format!("{} {name}", at(from, true)),
        Some(to) if at(from, false) == at(to, false) => format!("~{} {name}", at(to, false)),
        Some(to) => format!("{}–{} {name}", at(from, false), at(to, false)),
    }
}

/// `counted` = tokens counted in this window (None = not known, so no estimate of what is left).
fn limit_info(l: &Limit, outlook: Option<Outlook>, window: f64, now: f64, what: &str, counted: Option<u64>) -> LimitInfo {
    // The server reports a little over 100% once the limit is hit (the last request overshoots); show that as "limit reached".
    let full = !l.stale && l.pct >= 100.0;
    // Claude doesn't report the cap in tokens: estimate it from tokens counted so far (input + output + cache writes) and the reported percentage.
    let tokens = counted.filter(|u| !l.stale && l.pct >= 3.0 && *u > 0).map(|u| { let total = u as f64 * 100.0 / l.pct; (total - u as f64).max(0.0) as u64 });
    let even = crate::usage::even_pace(l, window, now);
    let mut tip = what.to_string();
    if let Some(t) = tokens { tip += &format!("\nRoughly {} tokens left (estimated from this window's usage and the percentage).", fmt_tokens(t)); }
    if let Some(e) = even { tip += &format!("\nWhite tick: even pace, ~{}% by now (you're at {}%).", (e * 100.0).round() as i64, l.pct.round() as i64); }
    const BY: &str = "Going by your recent use and this window's average";
    let mut ahead_col = *DIM;
    let ahead = match outlook.filter(|_| !full && !l.stale) {
        Some(Outlook::Full(a, b)) => { let s = span_words(a - now, Some(b - now)); tip += &format!("\n{BY}: full in {s}, before it resets."); ahead_col = YOU; Some(format!("full in {s}")) }
        Some(Outlook::MayFill(a)) => { let s = span_words(a - now, None); tip += &format!("\n{BY}: may be full in {s} or later. With slower use it lasts until the reset.");
            if a - now <= window * 0.1 { ahead_col = YOU; } // half an hour of the 5 hours, 17 hours of the week: soon enough to warn
            Some(format!("may fill in {s}+")) }
        Some(Outlook::AtReset(a, b)) => { let (a, b) = (a.round() as i64, b.round() as i64); tip += &format!("\n{BY}: {} when it resets.", if a == b { format!("~{a}%") } else { format!("{a}–{b}%") }); None }
        Some(Outlook::TooEarly) => { tip += "\nToo early to tell if it fills up before it resets."; Some("too early to tell".to_string()) }
        None => None,
    };
    let (left, left_col) = match (tokens, even) {
        _ if full => ("Limit reached".to_string(), BAD),
        _ if l.stale => (String::new(), *DIM),
        (Some(t), _) => (format!("About {} tokens left", fmt_tokens(t)), *DIM),
        (_, Some(e)) => (if l.pct <= e * 100.0 - 10.0 { "Well under the clock" } else if l.pct <= e * 100.0 { "Under the clock" } else { "Ahead of the clock" }.to_string(), *DIM),
        _ => (String::new(), *DIM),
    };
    let reset = if l.stale { "just reset".to_string() } else { l.resets_at.map(|r| format!("resets in {}", until(r))).unwrap_or_default() };
    LimitInfo { pct: (l.pct.round() as i64).clamp(0, 100), even, left, left_col, ahead, ahead_col, reset, tip }
}

/// The three plan limits: name, the limit (None = not reported yet), its text. The last one is Fable's.
fn plan_limits(snap: &Snapshot) -> [(&'static str, Option<(&Limit, LimitInfo)>); 3] {
    let (lim, now) = (&snap.limits, now_ms());
    let counted = |w: &Option<crate::usage::Window>| w.as_ref().map(|w| w.input + w.output + w.cache_write);
    let info = |i: usize, l: &'_ Option<Limit>, win: f64, what: &str, n: Option<u64>| l.as_ref().map(|l| limit_info(l, lim.outlook[i], win, now, what, n));
    [("5-hour", lim.five_hour.as_ref().zip(info(0, &lim.five_hour, FIVE_HOUR_MS, "Your plan's 5-hour usage window", counted(&snap.usage.five_hour_used)))),
        ("Week", lim.seven_day.as_ref().zip(info(1, &lim.seven_day, WEEK_MS, "Your plan's weekly usage window", counted(&snap.usage.seven_day_used)))),
        ("Fable week", lim.fable.as_ref().zip(info(2, &lim.fable, WEEK_MS, &fable_tip(snap), None)))]
}

fn fable_tip(snap: &Snapshot) -> String {
    match (&snap.fable_error, snap.limits.fable_seen_at) {
        (Some(e), _) => format!("Fable weekly limit. Last check failed: {e}"),
        (_, Some(t)) => format!("Fable weekly limit, checked {}", ago(t)),
        _ => "Fable weekly limit".into(),
    }
}

/// Why there is no Fable number yet.
fn fable_missing(snap: &Snapshot) -> (String, Color32) {
    match &snap.fable_error { Some(e) => (cut(e, 60), BAD), None if snap.fable_checking => ("Checking…".to_string(), *DIM), None => ("Not read yet".to_string(), *DIM) }
}

const NO_LIMITS_TIP: &str = "Plan limits come from Claude Code's status line. They appear after any session refreshes its status line.";

/// Big number with a small unit after it (CSS .meter .mv).
fn big_value(ui: &mut egui::Ui, value: &str, unit: &str, size: f32) {
    let mut job = egui::text::LayoutJob::default();
    job.append(value, 0.0, egui::TextFormat { font_id: bold(size), color: *TEXT, valign: Align::BOTTOM, ..Default::default() });
    job.append(unit, 1.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: *DIM, valign: Align::BOTTOM, ..Default::default() });
    ui.add(egui::Label::new(job).selectable(false));
}

/// Rounded input box with the web's focus ring (CSS input:focus / .inputbox:focus-within).
const USAGE_TIP: &str = "Tokens used in the last hour, day, week, month and year";
const BOARD_TIP: &str = "Every project's plan as stages of tasks";
const PAUSE_TIP: &str = "Stop every chat that is working right now";
/// How wide a small `button` is.
fn button_w(ui: &egui::Ui, text: &str) -> f32 { let w = |f| ui.painter().layout_no_wrap(text.to_string(), f, *TEXT).size().x; w(egui::FontId::proportional(12.5)).max(w(semibold(12.5))) + 20.0 }
/// How a button of the home bar shows: with its whole name, a short one, or only in the ••• menu.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fit { Whole, Short, Menu }
/// Buttons in `room`, the most important first: [whole, short] width with the gap beside it, 0 = it isn't there. All whole, or else as many short ones as fit.
fn bar_fit<const N: usize>(room: f32, w: [[f32; 2]; N]) -> [Fit; N] {
    if w.iter().map(|w| w[0]).sum::<f32>() <= room { return [Fit::Whole; N]; }
    let mut left = room;
    w.map(|[_, short]| if short <= left { left -= short; Fit::Short } else { Fit::Menu })
}

pub(crate) fn input_frame(focused: bool, radius: u8, margin: Margin) -> egui::Frame {
    let f = egui::Frame::new().fill(Color32::from_rgb(0x0b, 0x0c, 0x11)).corner_radius(CornerRadius::same(radius)).inner_margin(margin)
        .stroke(Stroke::new(1.0, if focused { alpha(*ACCENT, 0.7) } else { LINE2 }));
    if focused { f.shadow(Shadow { offset: [0, 0], blur: 0, spread: 3, color: alpha(*ACCENT, 0.14) }) } else { f }
}

/// The sidebar text size one 5 % step down (`dir` < 0) or up from `scale`, kept in `SCALE_MIN..=SCALE_MAX`.
fn text_size_step(scale: f32, dir: i32) -> f32 {
    let pct = (crate::home_layout::Dims::clamp_scale(scale) * 20.0).round() / 20.0;
    crate::home_layout::Dims::clamp_scale(pct + 0.05 * dir.signum() as f32)
}

const TEXT_SIZE_OFF: &str = "Only the tree has a text size (••• › Group by › Tree)";
/// Can Text size's − (`dir` -1) or + (1) do anything? Not at the end of the range, and not grouped by status (`Dims`: fixed size there).
fn text_size_can(scale: f32, dir: i32, mode: crate::home_layout::Mode) -> bool {
    use crate::home_layout::{SCALE_MAX, SCALE_MIN};
    if mode != crate::home_layout::Mode::Tree { return false; }
    if dir < 0 { scale > SCALE_MIN + 1e-3 } else { scale < SCALE_MAX - 1e-3 }
}

/// ••• › "Text size − 135% +": a menu row whose − and + buttons step the sidebar's size factor by 5 %. The new factor when one was clicked.
fn text_size_row(ui: &mut egui::Ui, scale: f32, mode: crate::home_layout::Mode) -> Option<f32> {
    let on = mode == crate::home_layout::Mode::Tree;
    let row = menu_row(ui, MenuIcon::Text, "Text size", MenuEnd::None).on_hover_text(if on { "Size of the sidebar's text and rows. Also: Ctrl + mouse wheel over the sidebar" } else { TEXT_SIZE_OFF });
    let pct = format!("{}%", (crate::home_layout::Dims::clamp_scale(scale) * 100.0).round() as i32);
    let (plus, minus) = (egui::Rect::from_center_size(egui::pos2(row.rect.right() - 19.0, row.rect.center().y), Vec2::splat(28.0)), egui::Rect::from_center_size(egui::pos2(row.rect.right() - 95.0, row.rect.center().y), Vec2::splat(28.0)));
    ui.painter().text(egui::pos2((plus.left() + minus.right()) / 2.0, row.rect.center().y), egui::Align2::CENTER_CENTER, pct, egui::FontId::proportional(12.5), if on { *TEXT } else { alpha(*DIM, 0.35) });
    let mut out = None;
    // Registered after the row, so they get the click (`ui.md`).
    for (r, dir, ch, ok) in [(minus, -1, "−", text_size_can(scale, -1, mode)), (plus, 1, "+", text_size_can(scale, 1, mode))] {
        let resp = ui.interact(r, ui.scope_id().with(("text_size", dir)), if ok { Sense::click() } else { Sense::hover() });
        let hot = ok && resp.hovered();
        if hot { ui.painter().rect_filled(r, 7.0, white(0.1)); ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
        ui.painter().rect_stroke(r, 7.0, Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, ch, egui::FontId::proportional(16.0), if !ok { alpha(*DIM, 0.35) } else if hot { *TEXT } else { *DIM });
        if ok && resp.on_hover_text(if dir < 0 { "Smaller" } else { "Bigger" }).clicked() { out = Some(text_size_step(scale, dir)); }
    }
    out
}

impl Ui {
    /// `--shot --side-scale / --side-w`: the sidebar's size for this run (a shot never saves prefs).
    pub fn set_side(&mut self, scale: Option<f32>, width: Option<f32>) {
        if let Some(sc) = scale { self.home.scale = crate::home_layout::Dims::clamp_scale(sc); self.side_scale_now = self.home.scale; }
        if let Some(w) = width { self.home.side_w = Some(w); }
    }
    pub fn new(b: Arc<Backend>) -> Self {
        let prefs = Prefs::load();
        theme::select(theme::index_of(&prefs.theme));
        let (prefs_scale, prefs_mode) = (prefs.side_scale, prefs.home_mode);
        let mut home = crate::home::HomeView::default(); home.user_w = prefs.home_w; home.scale = prefs.side_scale; home.side_w = prefs.side_w; home.state().quiet_folded = prefs.quiet_folded; home.state().mode = prefs.home_mode;
        let (att_tx, att_rx) = std::sync::mpsc::channel();
        let (dir_tx, dir_rx) = std::sync::mpsc::channel();
        let (pick_tx, pick_rx) = std::sync::mpsc::channel();
        Ui { b, docked_prev: 0, followed: HashMap::new(), follow_due: HashSet::new(), renames: vec![], shown_at: HashMap::new(), box_from: HashMap::new(), #[cfg(test)] test_snap: None, home_page: false, md: CommonMarkCache::default(), panes: panes::Panes::default(), cur_pane: 0, pane_moves: (false, false), pane_rect: egui::Rect::NOTHING, pane_float: false, pane_solo: false, pane_act: None, search: String::new(), filter: Filter::All, prefs, drafts: HashMap::new(), push_branch: HashMap::new(),
            attach: HashMap::new(), thumbs: HashMap::new(), att_tx, att_rx, att_busy: Default::default(), att_paths: HashMap::new(), pick_tx, pick_rx, new_dirs: vec![], dir_tx, dir_rx, late_dirs: vec![],
            answers: HashMap::new(), qsel: HashMap::new(), add_project: None, rename_project: None, project_mcp: None, confirm_pause_all: false, confirm_close: None, settings: None, shown_toasts: vec![], focus_composer: false, focus_search: false,
            logs: None, agents_open: false, steps_open: HashSet::new(), turn_files: HashMap::new(), attention: (0, 0), answered: HashSet::new(), req_owner: HashMap::new(),
            new_effort: String::new(), new_area: String::new(), new_pending: None, starting: false, sel_mark: HashMap::new(), feeds_seen: vec![], feed_drawn: HashMap::new(), sel_restored: false, side_scale_now: prefs_scale, set_side_scale: None, home_mode: prefs_mode, set_home_mode: None, condensed: false, set_condensed: None, text_focus_prev: false, popup_prev: false, demo: None,
            board_pick: HashMap::new(), board_chat: String::new(), board_del: None, board_clear: None, notify: crate::notify::load(), api_key_tail: crate::anthropic::key_tail(), api_key_input: String::new(), api_spend: None, api_cap_input: String::new(), api_chat_credit: crate::anthropic::chats_default_credit(), api_credit_input: String::new(), board_unfold: HashSet::new(), board_plan_proj: String::new(), board_plan_proj_last: String::new(), usage_range: 1, usage_all: false, usage_rows: None, row_cache: HashMap::new(), home, git: Default::default(), pane_open: None, drag: None, chat_tab: HashMap::new(), panes_dirty: None, seen: if crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { crate::seen::Seen::demo() } else { crate::seen::Seen::load() } }
    }

    /// Open a view where it already is; a chat in the chat pane; anything else in a new pane (`Panes::target`). `Sel::None` closes
    /// the pane being drawn (outside drawing: the one opened last).
    pub fn select(&mut self, s: Sel) {
        let i = if s != Sel::None { self.panes.target(&s) }
            // Esc in the main window never closes a popped-out window: the docked pane opened last goes (a pop-out closes its own view).
            else if self.panes.is_float(self.cur_pane) && !self.pane_float { match self.panes.docked().last() { Some(d) => *d, None => return } }
            else { self.cur_pane };
        self.set_pane(i, s);
    }

    /// Put a view in slot `i` (a copy of it in another slot closes); `Sel::None` closes the slot. Opening one leaves the Home page.
    pub fn set_pane(&mut self, i: usize, s: Sel) {
        if s != Sel::None { self.home_page = false; }
        if matches!(s, Sel::New(_)) || matches!(self.panes.views.get(i), Some(Sel::New(_))) { self.starting = false; }
        self.edit_panes(|p| p.set(i, s));
    }

    /// A change to the panes made by `f`, with the bookkeeping for each slot whose view changed.
    fn edit_panes(&mut self, f: impl FnOnce(&mut panes::Panes)) {
        let before = self.panes.views.clone();
        f(&mut self.panes);
        // Whatever feed is there now predates this selection (A → None → A would show A's old cards).
        for i in 0..self.panes.views.len() { if before.get(i) != Some(&self.panes.views[i]) { self.sel_mark.insert(i, (self.b.feed_version(), Instant::now())); if !matches!(self.panes.views[i], Sel::Session(_)) { self.chat_tab.remove(&i); } } }
        self.focus_composer = true;
        self.sync_feeds();
    }

    fn seen_feed(&self, id: &str) -> Option<Arc<FeedView>> { self.feeds_seen.iter().find(|f| f.0 == id).map(|f| f.1.clone()) }
    /// Notes the feed the backend has for a chat on screen.
    fn keep_feed(&mut self, id: &str, feed: &Arc<FeedView>) {
        if self.feeds_seen.last().is_some_and(|f| f.0 == id && Arc::ptr_eq(&f.1, feed)) { return; }
        self.feeds_seen.retain(|f| f.0 != id);
        self.feeds_seen.push((id.into(), feed.clone()));
        if self.feeds_seen.len() > FEEDS_KEPT { self.feeds_seen.remove(0); }
    }
    /// The chat just opened in the pane being drawn has no feed yet: the chat whose feed was there in the frame before this one. It is drawn for
    /// these few frames in place of nothing. None = there was no feed, or the new one takes too long.
    fn held_chat(&self, frame: u64) -> Option<(String, Arc<FeedView>)> {
        if self.sel_mark.get(&self.cur_pane)?.1.elapsed() > FEED_WAIT { return None; }
        let (old, _) = self.feed_drawn.get(&self.cur_pane).filter(|d| d.1 + 1 >= frame)?;
        Some((old.clone(), self.seen_feed(old)?))
    }

    /// `--shot --tab <name>`: the first open chat pane shows that tab in place of its feed (what a click on the tab does).
    pub fn show_chat_tab(&mut self, t: crate::home_layout::Tab) { if let Some(i) = self.panes.open().into_iter().find(|&i| matches!(self.panes.views[i], Sel::Session(_))) { self.chat_tab.insert(i, t); } }

    /// A chat row's "open beside": the chat in a pane of its own.
    pub fn open_beside(&mut self, id: &str) { self.home_page = false; self.edit_panes(|p| p.open_beside(id)); }

    /// Slot `i` is docked but the Home page covers it. A view in a window of its own is always on screen.
    pub fn covered(&self, i: usize) -> bool { self.home_page && !self.panes.is_float(i) }
    /// A button that opens a view and closes it again, with the view open in slot `i`: close it, or show it when the Home page covers it.
    fn close_or_show(&mut self, i: usize) { let v = if self.covered(i) { self.panes.views[i].clone() } else { Sel::None }; self.set_pane(i, v); }

    /// The backend builds a feed for each chat a pane shows.
    fn sync_feeds(&self) { self.b.select(self.panes.views.iter().filter_map(|v| if let Sel::Session(id) = v { Some(id.clone()) } else { None }).collect()); }

    /// What the backend found last.
    fn latest(&self) -> Arc<Snapshot> {
        #[cfg(test)]
        if let Some(s) = &self.test_snap { return s.clone(); }
        self.b.snapshot.read().unwrap().clone()
    }
    /// The chats Claude gave a new id that the panes don't follow yet: old id -> the newest one.
    fn new_ids(&self) -> HashMap<String, String> {
        let all = self.b.phone_remap.lock().unwrap();
        let new: HashMap<&String, &String> = all.iter().filter(|(old, id)| self.followed.get(*old) != Some(*id)).collect();
        new.iter().map(|(old, id)| { let mut id = *id; for _ in 0..new.len() { match new.get(id) { Some(n) => id = n, None => break } } ((*old).clone(), id.clone()) }).collect()
    }
    /// The backend asks to show the chat `id`: is that only its word of a new id (`on_remap`) for a chat on screen? Once per new id; a later one is the user's.
    fn is_follow(&mut self, id: &str) -> bool {
        if self.follow_due.remove(id) { return self.panes.find(&Sel::Session(id.into())).is_some(); }
        let new = self.new_ids();
        let waits = self.panes.views.iter().any(|v| matches!(v, Sel::Session(old) if new.get(old).is_some_and(|n| n == id)));
        if waits { self.follow_due.insert(id.into()); }
        waits
    }
    fn box_key(&self, key: &str) -> BoxKey { (key.to_string(), self.renames.len()) }
    /// The key of that message box today.
    fn box_now(&self, (mut key, from): BoxKey) -> String {
        for (old, new) in self.renames.iter().skip(from) { if *old == key { key.clone_from(new); } }
        key
    }
    /// What waits in the message box of `old` goes to the box of `id`, in front of what is there already.
    fn move_box(&mut self, old: &str, id: &str) {
        // (called every frame until the snapshot has the new id; it is one rename)
        if self.renames.iter().rev().find(|r| r.0 == old).is_none_or(|r| r.1 != id) {
            self.renames.push((old.into(), id.into()));
            let mut from = self.box_from.remove(old).unwrap_or_default(); from.push(old.into());
            self.box_from.entry(id.into()).or_default().append(&mut from);
        }
        move_draft(&mut self.drafts, old, id);
        if let Some(b) = self.push_branch.remove(old) { self.push_branch.entry(id.into()).or_insert(b); }
        if let Some(mut a) = self.attach.remove(old) { let now = self.attach.entry(id.into()).or_default(); a.append(now); *now = a; }
        if let Some(mut a) = self.att_paths.remove(old) {
            let now = self.att_paths.entry(id.into()).or_default();
            for p in now.drain(..) { if !a.iter().any(|x| x.0 == p.0) { a.push(p); } }
            *now = a;
        }
    }
    /// The chats on screen under their own id, not about to go along to a new one (`shown_at`).
    fn note_shown(&mut self) {
        let (waits, n) = (self.new_ids(), self.renames.len());
        let mut ids: Vec<String> = self.panes.views.iter().filter_map(|v| if let Sel::Session(id) | Sel::Tab(id, _) = v { Some(id.clone()) } else { None }).collect();
        ids.extend(self.home.state().sel_chat.clone());
        for id in ids { if !waits.contains_key(&id) { self.shown_at.insert(id, n); } }
    }
    /// A chat's new id, taken over by all that shows the chat, once: whoever opens the old chat again gets the old one. A pane with the chat itself
    /// goes at once (what is sent there must reach the running chat). One with a tab waits until the snapshot has the new id: until then it would say
    /// the chat is gone, and an editor that isn't drawn loses the keyboard.
    fn follow_ids(&mut self, snap: &Snapshot) {
        let new = self.new_ids();
        if new.is_empty() { return; }
        let all = self.b.phone_remap.lock().unwrap().clone();
        let mut order: Vec<_> = new.iter().filter(|(old, id)| old != id).collect();
        order.sort_by_key(|(old, _)| all.values().any(|id| id == *old)); // (of two renames in a row the first one's chat is the one on screen)
        for (old, id) in order {
            let known = snap.sessions.iter().any(|s| s.session_id == *id);
            self.move_box(old, id);
            if self.seen_feed(id).is_none() { if let Some(f) = self.seen_feed(old) { self.keep_feed(id, &f); } } // the same chat: its text stays
            if known {
                self.home.state().code.renamed(old, id);
                for k in ["reply", "ask"] { move_draft(&mut self.home.state().drafts, &format!("{k}:{old}"), &format!("{k}:{id}")); } // the inspector's own boxes
            }
            if known && self.home.state().sel_chat.as_ref() == Some(old) { self.home.state().sel_chat = Some(id.clone()); }
            for i in self.panes.open() {
                if !known && (self.chat_tab.contains_key(&i) || !matches!(self.panes.views[i], Sel::Session(_))) { continue; }
                let v = match &self.panes.views[i] { Sel::Session(x) if x == old => Sel::Session(id.clone()), Sel::Tab(x, t) if x == old => Sel::Tab(id.clone(), *t), _ => continue };
                // Not `set_pane`: nobody clicked, so the Home page, the tab in front and the keyboard stay as they are.
                let composer = self.focus_composer || (self.text_focus_prev && self.panes.last == i && matches!(v, Sel::Session(_)) && !self.chat_tab.contains_key(&i)); // (`box_from` hands the keyboard on in the same frame, if the box is drawn in it)
                if matches!(v, Sel::Session(_)) && !self.follow_due.remove(id) { self.follow_due.insert(id.clone()); }
                self.edit_panes(|p| { if let Some(o) = p.find(&v) { p.set(o, Sel::None); } p.views[i] = v; });
                self.focus_composer = composer;
            }
        }
        self.followed.retain(|old, _| all.contains_key(old));
        for (old, id) in &new { if let Some(n) = all.get(old).filter(|_| snap.sessions.iter().any(|s| s.session_id == *id)) { self.followed.insert(old.clone(), n.clone()); } }
    }

    /// What closing idle chats needs to know from here (`Backend::rest_tick`). The settings couldn't be read = off.
    fn says(&mut self) -> crate::backend::UiSays {
        let st = self.home.state();
        let mut unsent: HashSet<String> = self.drafts.iter().filter(|d| !d.1.is_empty()).map(|d| d.0.clone()).collect();
        unsent.extend(st.drafts.iter().filter(|d| !d.1.is_empty()).map(|(k, _)| k.split_once(':').map_or(k.as_str(), |x| x.1).to_string()));
        unsent.extend(self.attach.iter().filter(|a| !a.1.is_empty()).map(|a| a.0.clone()));
        unsent.extend(self.att_paths.iter().filter(|a| !a.1.is_empty()).map(|a| a.0.clone()));
        let mut on_screen: HashSet<String> = self.panes.views.iter().filter_map(|v| if let Sel::Session(id) | Sel::Tab(id, _) = v { Some(id.clone()) } else { None }).collect();
        on_screen.extend(st.sel_chat.clone());
        // Started in the tray and never shown yet: the panes that will open again.
        if !self.sel_restored { on_screen.extend(self.prefs.panes.views.iter().filter_map(|v| if let Sel::Session(id) | Sel::Tab(id, _) = v { Some(id.clone()) } else { None })); }
        crate::backend::UiSays { close_idle: self.prefs.close_idle && self.prefs.late.is_none(), unsent: (self.att_busy.load(SeqCst) == 0).then_some(unsent), on_screen }
    }

    /// Runs every repaint, even while the window is hidden (from App::logic): picks up what the backend handed back.
    pub fn poll(&mut self) {
        let snap = self.latest(); self.follow_ids(&snap);
        self.attention = attention(&self.b.snapshot.read().unwrap());
        for (key, text, mut images) in self.b.take_failed_sends() {
            let from = self.shown_at.get(&key).copied().unwrap_or(0);
            let key = self.box_now((key, from));
            // Never lose typed text or attached images: put them back, before anything added since.
            let d = self.drafts.entry(key.clone()).or_default();
            if d.trim().is_empty() { *d = text; } else if !text.is_empty() { d.push('\n'); d.push_str(&text); }
            if !images.is_empty() { let a = self.attach.entry(key.clone()).or_default(); images.append(a); *a = images; }
            // The new chat never started: put the area choice back for the retry.
            if key == "new" { self.starting = false; if let Some(a) = self.new_pending.take() { if self.new_area.is_empty() { self.new_area = a; } } }
        }
        if let Some(id) = self.b.take_select() {
            if self.starting { self.new_dirs.clear(); }
            // A chat whose id was remapped stays in its pane (`follow_ids`, now or once the snapshot has it); anything else opens by the usual rules.
            if !self.is_follow(&id) { self.select(Sel::Session(id)); }
        }
        while let Ok((target, picked)) = self.dir_rx.try_recv() {
            match target {
                None => { let cwd = self.panes.views.iter().find_map(|v| if let Sel::New(p) = v { Some(p.clone()) } else { None }).unwrap_or_default(); add_dirs(&mut self.new_dirs, &picked, &cwd); }
                // (All that was picked for one chat goes in at once: the snapshot doesn't have the first pick when the second one is added.)
                Some(key) => { let id = self.box_now(key.clone()); match self.late_dirs.iter().position(|l| self.box_now(l.0.clone()) == id) { Some(i) => self.late_dirs[i].1.extend(picked), None => self.late_dirs.push((key, picked, Instant::now())) } }
            }
        }
        for (key, picked, since) in std::mem::take(&mut self.late_dirs) {
            let id = self.box_now(key.clone());
            let Some(sv) = snap.sessions.iter().find(|x| x.session_id == id) else {
                if since.elapsed() < Duration::from_secs(60) { self.late_dirs.push((key, picked, since)); } else { self.b.toast("Folders not added: their chat isn't in the list any more", true); }
                continue;
            };
            self.b.add_chat_dirs(&id, picked, &sv.cwd);
        }
        let says = self.says(); *self.b.ui_says.lock().unwrap() = Some(says);
        // Free thumbnails of images that were sent or removed.
        if !self.thumbs.is_empty() {
            let live: HashSet<u64> = self.attach.values().flatten().map(|i| i.uid).collect();
            self.thumbs.retain(|u, _| live.contains(u));
        }
    }

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let mut snap = self.latest();
        self.follow_ids(&snap); // (it may be newer than the one `poll` saw, and the home view goes by it)
        self.note_shown();
        if self.demo.as_deref() == Some("many") { let mut s = (*snap).clone(); demo_sessions(&mut s); snap = Arc::new(s); }
        if self.demo.as_deref() == Some("max") { let mut s = (*snap).clone(); demo_max(&mut s); snap = Arc::new(s); }
        if self.demo.as_deref() == Some("empty") { let mut s = (*snap).clone(); s.projects.clear(); s.sessions.clear(); s.boards.clear(); s.board_tasks.clear(); snap = Arc::new(s); }
        if let Some(d) = self.demo.as_deref().filter(|d| d.starts_with("board")) { let mut s = (*snap).clone(); demo_board(&mut s, d); snap = Arc::new(s); }
        if matches!(self.demo.as_deref(), Some("git" | "git-history" | "git-merge" | "git-gone" | "git-busy" | "git-ask" | "git-far")) { let mut s = (*snap).clone(); demo_git(&mut s, self.demo.as_deref() == Some("git-gone")); if let Some(d @ ("git-ask" | "git-far")) = self.demo.as_deref() { demo_git_ask(&mut s, d == "git-far"); } snap = Arc::new(s); }
        if self.demo.as_deref() == Some("usage") { let mut s = (*snap).clone(); demo_usage(&mut s); snap = Arc::new(s); }
        if self.demo.as_deref() == Some("meters") { let mut s = (*snap).clone(); demo_limits(&mut s); snap = Arc::new(s); }
        if self.demo.as_deref().is_some_and(|d| d.starts_with("code")) { let mut s = (*snap).clone(); s.code = Arc::new(s.sessions.iter().map(|x| (x.session_id.clone(), demo_code(&x.cwd))).collect()); snap = Arc::new(s); }
        if self.demo.as_deref() == Some("limit") { let mut s = (*snap).clone(); s.limits.five_hour = Some(Limit { pct: 102.0, resets_at: Some(now_ms() + 47.0 * 60e3), stale: false }); snap = Arc::new(s); }
        // Public mode: show the invented demo projects and chats instead of the real ones (only the plan meters and token history stay real).
        let public = self.prefs.public && self.demo.is_none();
        if public {
            if let Some((mut d, _)) = crate::home_demo::demo_by_name("home") { d.limits = snap.limits.clone(); d.history = snap.history.clone(); d.usage = snap.usage.clone(); public_code(&mut d); snap = Arc::new(d); }
            for i in self.panes.open() { let v = &self.panes.views[i]; if self.panes.is_float(i) || matches!(v, Sel::New(_) | Sel::Board(_) | Sel::Git(_) | Sel::Term(_)) || matches!(v, Sel::Session(s) | Sel::Tab(s, _) if !s.starts_with("home-")) { self.set_pane(i, Sel::None); } }
        }
        ui.ctx().request_repaint_after(Duration::from_secs(30)); // keep "5m ago" labels fresh
        // Water Mode: chats get a "Water" tab. Off: wherever it shows (a chat pane's tab, a torn-out pane, the inspector) goes back.
        crate::home_layout::WATER_TAB.store(self.prefs.water, SeqCst);
        crate::util::SHOW_COST.store(self.prefs.show_cost, SeqCst);
        if !self.prefs.water {
            use crate::home_layout::Tab;
            self.chat_tab.retain(|_, t| *t != Tab::Water);
            for i in self.panes.open() { if matches!(self.panes.views[i], Sel::Tab(_, Tab::Water)) { self.set_pane(i, Sel::None); } }
            if self.home.state().tab == Tab::Water { self.home.state().tab = Tab::Code; }
        }
        // Reopen the dock as it was last time (a chat only once the snapshot knows it); then keep the pref in step with the dock.
        if !self.sel_restored {
            let passive = crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed);
            let saved = self.prefs.panes.clone();
            let chat_unknown = |v: &Sel| matches!(v, Sel::Session(id) | Sel::Tab(id, _) if !snap.sessions.iter().any(|s| &s.session_id == id));
            if passive || self.demo.is_some() || !self.panes.open().is_empty() { self.sel_restored = true; }
            else if !saved.views.iter().any(chat_unknown) || !snap.sessions.is_empty() {
                // A chat that is gone stays closed; the rest opens where it was (same places, same windows).
                self.edit_panes(|p| { *p = saved; for i in p.open() { if chat_unknown(&p.views[i]) { p.set(i, Sel::None); } } });
                self.sel_restored = true;
            }
        } else if !self.panes.views.iter().any(|v| matches!(v, Sel::New(_))) && self.panes != self.prefs.panes && !ui.input(|i| i.pointer.any_down()) {
            // Saved once the dock has been still for a moment (resizing the window moves tile shares every frame).
            let since = *self.panes_dirty.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_millis(700) { self.prefs.panes = self.panes.clone(); self.prefs.save(); self.panes_dirty = None; } else { ui.ctx().request_repaint_after(Duration::from_millis(250)); }
        } else { self.panes_dirty = None; }
        {
            self.drag_step(ui.ctx());
            if self.panes.docked().is_empty() { self.home_page = false; } // nothing left under the Home page
            self.board_follow(&snap);
            self.shortcuts(ui, &snap);
            self.attention = attention(&snap);
            // A chat, new chat, Dev board, Usage, terminal or Git opens in a pane (the inspector gives way); Esc / ✕ closes it.
            // The Home page over the panes: drawn as if none were docked.
            let (solo, docked) = if self.home_page { (None, 0) } else { (self.panes.solo(ui.ctx().content_rect().width()), self.panes.docked().len()) };
            self.cur_pane = self.panes.last;
            crate::look::init_box_heights(ui.ctx(), &self.prefs.box_h);
            if theme::sync(ui.ctx()) { self.row_cache.clear(); } // feed rows cache their timeline node colour
            let mut home = std::mem::take(&mut self.home);
            if self.demo.as_deref() == Some("term") && home.state().terms.items.is_empty() { let st = home.state(); st.sel_chat = Some("home-0".into()); st.tab = crate::home_layout::Tab::Terminal; st.terms.items = demo_terms(crate::home_demo::DEMO_PROJECT); }
            if self.demo.as_deref() == Some("chat-term") && home.state().terms.items.is_empty() { home.state().terms.items = demo_chat_terms(crate::home_demo::DEMO_PROJECT); } // the tab comes from HOME_SHOT_TAB, the chat from HOME_SHOT_CHAT
            let (b, demo) = (self.b.clone(), if public { Some("home".to_string()) } else { self.demo.clone().map(|d| if d == "term" || d == "chat-term" || d == "git" || d.starts_with("settings") { "home".to_string() } else if d.starts_with("code") { "code".to_string() } else { d }) }); // `--demo term` = the home demo with the Terminal tab open on canned sessions; the home view's demo mode never acts on the backend
            // The Terminal tab's sessions come from the backend (the demo's canned ones stay); a terminal just opened is shown.
            // The Code tab streams the tool call a running chat is typing.
            home.state().code.tick(ui.ctx(), &b, self.demo.as_deref().or(public.then_some("public")));
            home.state().code_live = if self.demo.as_deref().is_some_and(|d| d.starts_with("code")) { Arc::new(snap.sessions.iter().map(|x| (x.session_id.clone(), demo_live(&x.cwd))).collect()) } else { b.live_code() };
            // The Water tab's token totals (per chat and in all) and the Settings slider.
            if self.prefs.water { let chats = b.chat_token_totals(); let w = &mut home.state().water; w.chats = chats; w.all = snap.history.loaded.then(|| crate::history::total(&snap.history.months12)); w.since = snap.history.since; w.scale = self.prefs.water_scale; }
            if demo.is_none() { let st = home.state(); st.terms.items = b.term_items(); if let Some(id) = b.take_term_select() { st.terms.sel = Some(id); st.tab = crate::home_layout::Tab::Terminal; } }
            // Filter choices (search, All / Needs me / Working, hide finished, project); `home_layout::build` applies them.
            // The chat shown in the panel is the one highlighted on the left, however it was opened (new chat, phone, remap, link).
            // With two chats open, the one opened last. Nothing docked (a chat in its own window doesn't count): what is selected stays, or the Home page shows.
            if docked == 0 && self.docked_prev > 0 { let st = home.state(); (st.sel_chat, st.sel_project, st.sel_area) = (None, None, None); }
            self.docked_prev = docked;
            home.panes_hidden = self.home_page;
            home.closed_boards.clone_from(&self.prefs.closed_boards);
            (home.mode, home.model) = (Some(self.prefs.mode.clone()), Some(self.prefs.model.clone()).filter(|m| !m.is_empty())); // as in `board_view`
            let open_chat = if docked == 0 { None } else { std::iter::once(self.panes.last).chain(self.panes.open()).find_map(|i| if let Some(Sel::Session(id)) = self.panes.views.get(i) { Some(id.clone()) } else { None }) };
            if let Some(id) = open_chat { if home.selected() != Some(id.as_str()) && snap.sessions.iter().any(|s| s.session_id == id) { home.state().sel_chat = Some(id); } }
            { let st = home.state(); st.search = self.search.clone(); st.hide_done = self.prefs.hide_done; st.project = self.prefs.project.clone();
              st.filter = match self.filter { Filter::All => crate::home_layout::ChatFilter::All, Filter::You => crate::home_layout::ChatFilter::Need, Filter::Busy => crate::home_layout::ChatFilter::Work }; }
            self.condensed = home.state().condensed;
            self.home_mode = home.state().mode;
            home.state().git_open = self.panes.views.iter().enumerate().find_map(|(i, v)| if let Sel::Git(p) = v { if self.covered(i) { None } else { Some(self.git_project(&snap, p)) } } else { None });
            // finished chats not looked at yet: a dot on their row (no pane open = the inspector shows the picked chat, that counts as looking)
            if docked == 0 && ui.ctx().input(|i| i.viewport().focused == Some(true)) { if let Some(s) = home.selected().and_then(|id| snap.sessions.iter().find(|s| s.session_id == id)) { self.seen.mark(s); } }
            self.seen.tick();
            if demo.is_none() { home.state().unseen = self.seen.unseen(&snap.sessions); } // the home demo marks its own
            let home_snap = snap.clone();
            let exit = crate::home::draw(ui, &home_snap, &mut home, &b, demo.as_deref(), docked, solo, &mut |ui, slot| match slot {
                crate::home::Slot::Bar => { self.home_bar(ui, &snap); vec![] }
                crate::home::Slot::Filters => { self.home_filters(ui, &snap); vec![] }
                crate::home::Slot::Dock(cx) => { self.dock(ui, &snap, cx); vec![] }
                crate::home::Slot::Pane(i, cx) => { (self.pane_float, self.pane_solo) = (false, true); ui.push_id(("dock_slot", i), |ui| self.pane(ui, &snap, i, (false, false), cx)); self.pane_solo = false; vec![] }
            });
            self.cur_pane = self.panes.last;
            self.apply_pane_act(ui.ctx());
            // Remember the dragged panel width (double-click = automatic again); written once the drag ends.
            if home.user_w != self.prefs.home_w && !ui.input(|i| i.pointer.any_down()) { self.prefs.home_w = home.user_w; self.prefs.save(); }
            if demo.is_none() && home.state().quiet_folded != self.prefs.quiet_folded { self.prefs.quiet_folded = home.state().quiet_folded; self.prefs.save(); } // "No chats" caption clicked
            // The sidebar's size (••• menu, Settings window, Ctrl + wheel) and dragged width: saved once nothing is being dragged. A wheel turn saves
            // on every frame it moves: cheap, the writer thread keeps only the latest (`write_later`).
            if let Some(sc) = self.set_side_scale.take() { home.scale = crate::home_layout::Dims::clamp_scale(sc); }
            self.side_scale_now = home.scale;
            if (home.scale != self.prefs.side_scale || home.side_w != self.prefs.side_w) && !ui.input(|i| i.pointer.any_down()) { self.prefs.side_scale = home.scale; self.prefs.side_w = home.side_w; self.prefs.save(); }
            // Same for text box heights (`look::size_grip`).
            let bh = crate::look::box_heights(ui.ctx());
            if bh != self.prefs.box_h && !ui.input(|i| i.pointer.any_down()) { self.prefs.box_h = bh; self.prefs.save(); }
            self.home = home;
            if let Some(c) = self.set_condensed.take() { self.home.state().condensed = c; }
            if let Some(m) = self.set_home_mode.take() { self.home.state().apply(&crate::home_layout::HomeAction::SetMode(m)); self.prefs.home_mode = m; self.prefs.save(); }
            self.focus_search = false;
            self.on_exit(&snap, exit, ui.ctx());
            self.drag_end(ui.ctx(), &snap);
            self.toasts(ui);
            self.add_project_window(ui);
            self.rename_project_window(ui);
            self.project_mcp_window(ui, &snap);
            self.confirm_pause_all_window(ui);
            self.confirm_close_window(ui.ctx());
            self.settings_window(ui, &snap);
            self.logs_window(ui);
            let ctx = ui.ctx();
            self.text_focus_prev = ctx.text_edit_focused();
            self.popup_prev = ctx.any_popup_open() || egui::Popup::is_any_open(ctx);
        }
    }

    /// What a pane header's ‹ › ✕ / pop-out asked for this frame (applied after the panes are drawn).
    fn apply_pane_act(&mut self, _ctx: &egui::Context) {
        if let Some(v) = self.pane_open.take() { self.select(v); }
        let Some((p, c)) = self.pane_act.take() else { return };
        if c.mv != 0 { self.panes.move_pane(p, c.mv); }
        let panes::Pane::Slot(i) = p else { return };
        if c.close { self.set_pane(i, Sel::None); }
        else if c.pop { let f = !self.panes.is_float(i); if !f { self.home_page = false; } self.edit_panes(|p| p.set_float(i, f)); }
    }

    /// Nothing picked in the sidebar any more (with no pane on screen that is the Home page). True when something was.
    fn clear_picked(&mut self) -> bool { let st = self.home.state(); let had = st.sel_chat.is_some() || st.sel_project.is_some() || st.sel_area.is_some(); (st.sel_chat, st.sel_project, st.sel_area) = (None, None, None); had }

    /// What the home view (or a popped-out pane) asked the app to do.
    fn on_exit(&mut self, snap: &Snapshot, exit: Option<crate::home::Exit>, ctx: &egui::Context) {
        match exit {
            Some(crate::home::Exit::Home) => { self.clear_picked(); self.home_page = !self.panes.docked().is_empty(); }
            Some(crate::home::Exit::TearTab(chat, tab)) => self.grab(dock::Held::Tab(chat, tab)),
            Some(crate::home::Exit::NewChat(p)) => {
                let p = p.unwrap_or_else(|| self.default_project(snap));
                // Preset the new chat's area to the one selected in the tree (same project only).
                let st = self.home.state();
                self.new_area = if st.sel_project.as_deref() == Some(p.as_str()) { st.sel_area.clone().unwrap_or_default() } else { String::new() };
                self.select(Sel::New(p));
            }
            Some(crate::home::Exit::OpenChat(id)) => self.select(Sel::Session(id)),
            Some(crate::home::Exit::CloseChat(id)) => self.close_chat(ctx, &id),
            Some(crate::home::Exit::OpenBeside(id)) => self.open_beside(&id),
            Some(crate::home::Exit::RenameProject(p, n)) => self.rename_project = Some((p, n)),
            Some(crate::home::Exit::ProjectMcp(p)) => self.project_mcp = Some((p, None)),
            Some(crate::home::Exit::OpenBuilds) => self.toggle_builds(),
            Some(crate::home::Exit::OpenGit(p)) => { match self.panes.open().into_iter().find(|&i| matches!(&self.panes.views[i], Sel::Git(cur) if self.git_project(snap, cur) == p)) { Some(i) => self.close_or_show(i), None => self.select(Sel::Git(p)) } }
            None => {}
        }
    }

    /// One pane (docked, alone beside the sidebar, or in its own window): the shared background, then its view. Each view's own first
    /// row carries the pane's title, grip, ‹ ›, pop-out and ✕ (`pane_head`, or the chat header's `home::pane_ctl`), so no pane spends
    /// two header rows. `moves`: can it move left / right.
    fn pane(&mut self, ui: &mut egui::Ui, snap: &Snapshot, i: usize, moves: (bool, bool), cx: &mut crate::home::DockCx) {
        (self.cur_pane, self.pane_moves, self.pane_rect) = (i, moves, ui.max_rect());
        let view = self.panes.views.get(i).cloned().unwrap_or(Sel::None);
        // Every pane has the same ground: black, with a hairline around it.
        ui.painter().rect(ui.max_rect(), 0.0, PANE_FILL, Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 18)), egui::StrokeKind::Inside);
        // a chat on screen in a window that has focus counts as looked at (the dot for "finished, not seen yet" goes)
        if let Sel::Session(id) | Sel::Tab(id, _) = &view { if ui.ctx().input(|i| i.viewport().focused == Some(true)) { if let Some(s) = snap.sessions.iter().find(|s| &s.session_id == id) { self.seen.mark(s); } } }
        match view {
            Sel::Session(id) => self.detail(ui, snap, &id, cx),
            Sel::New(p) => self.new_chat(ui, snap, &p),
            Sel::Board(p) => self.board_view(ui, snap, &p),
            Sel::Usage => self.usage_view(ui, snap),
            Sel::Builds => self.builds_view(ui, cx.snap),
            Sel::Term(p) => {
                let name = snap.projects.iter().find(|x| x.path == p).map_or_else(|| basename(&p), |x| x.name.clone());
                self.pane_head(ui, "Terminal", |_, ui| { ui.label(RichText::new(&name).size(12.0).color(DIM)); });
                egui::Frame::new().inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| { let out = terminal_view::show(ui, &mut cx.st.terms, &p, &name); cx.acts.extend(out); });
            }
            Sel::Git(p) => self.git_view(ui, snap, &p),
            Sel::Tab(id, t) => {
                let name = cx.snap.sessions.iter().find(|s| s.session_id == id).map(|s| s.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "(untitled chat)".into());
                self.pane_head(ui, t.label(), |me, ui| { if ui.add(egui::Label::new(RichText::new(&name).size(12.0).color(DIM)).truncate().selectable(false).sense(Sense::click())).on_hover_text("Open this chat").clicked() { me.pane_open = Some(Sel::Session(id.clone())); } });
                let out = crate::home_inspector::show_tab(ui, cx.snap, cx.asks, cx.st, cx.l, &id, t, cx.now);
                cx.acts.extend(out);
            }
            Sel::None => {}
        }
    }

    /// A pane's one header row: the grip, `title`, then what `extra` adds (it wraps when the pane is narrow), and ‹ › pop-out ✕ on the right.
    fn pane_head(&mut self, ui: &mut egui::Ui, title: &str, extra: impl FnOnce(&mut Self, &mut egui::Ui)) { self.pane_head_menu(ui, title, extra, None); }

    /// `pane_head` for a view with menu rows of its own (`more`: what they do, and their painter): a narrow pane's ••• menu takes them in.
    /// True = it did; else the view draws its own •••.
    fn pane_head_menu(&mut self, ui: &mut egui::Ui, title: &str, extra: impl FnOnce(&mut Self, &mut egui::Ui), more: Option<(&str, &mut dyn FnMut(&mut Self, &mut egui::Ui))>) -> bool {
        let mut folded = false;
        let (moves, float) = (self.pane_moves, self.pane_float);
        let mut ctl = crate::home::Ctl::default();
        egui::Panel::top("pane_head").show_separator_line(false).frame(egui::Frame::new().fill(HEAD_FILL).inner_margin(Margin { left: if float { 16 } else { 8 }, right: 10, top: 5, bottom: 5 })).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                let compact = ui.available_width() < crate::home::CTL_COMPACT_W;
                let w = (ui.available_width() - if compact { 68.0 } else { 124.0 }).max(60.0);
                let mut drag = false;
                ui.allocate_ui_with_layout(Vec2::new(w, 30.0), Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    if !float { drag = crate::home::drag_grip(ui); }
                    drag |= ui.add(egui::Label::new(RichText::new(title).font(semibold(14.0)).color(TEXT)).selectable(false).sense(if float { Sense::hover() } else { Sense::drag() })).is_pointer_button_down_on() && !float;
                    extra(self, ui);
                });
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| { 
                    ctl = if !compact { crate::home::pane_ctl(ui, moves, true, Some(float)) }
                        else if let Some((tip, rows)) = more { folded = true; crate::home::pane_ctl_menu(ui, moves, float, Some((tip, &mut |ui| rows(self, ui)))) }
                        else { crate::home::pane_ctl_menu(ui, moves, float, None) };
                });
                ctl.grab = drag;
            });
        });
        self.take_ctl(ctl);
        folded
    }

    /// Hands a pane header's ‹ › ✕ / pop-out click to `draw` (applied after the panes are drawn); its grip or title held down is the
    /// start of a possible drag of this pane (`dock::Drag`; not in a window of its own, nor alone beside the sidebar).
    pub(super) fn take_ctl(&mut self, c: crate::home::Ctl) {
        if c.grab && !self.pane_float && !self.pane_solo { self.grab(dock::Held::Pane(panes::Pane::Slot(self.cur_pane))); }
        if c.close || c.mv != 0 || c.pop { self.pane_act = Some((panes::Pane::Slot(self.cur_pane), c)); }
    }

    fn toggle_usage(&mut self) { match self.panes.find(&Sel::Usage) { Some(i) => self.close_or_show(i), None => self.select(Sel::Usage) } }
    fn toggle_builds(&mut self) { match self.panes.find(&Sel::Builds) { Some(i) => self.close_or_show(i), None => self.select(Sel::Builds) } }
    fn toggle_board(&mut self) { match self.panes.find(&Sel::Board(String::new())) { Some(i) => self.close_or_show(i), None => { let last = self.board_plan_proj_last.clone(); self.select(Sel::Board(last)); } } }

    /// The home bar's left part: search box, All / Needs me / Working, and the project filter while one is set.
    fn home_filters(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        ui.spacing_mut().item_spacing.x = 8.0;
        let sid = egui::Id::new("home_search_box");
        let focused = ui.memory(|m| m.has_focus(sid));
        input_frame(focused, 9, Margin::symmetric(9, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("⌕").size(15.0).color(DIM));
                let r = ui.add(egui::TextEdit::singleline(&mut self.search).id(sid).frame(egui::Frame::NONE).font(egui::FontId::proportional(13.5)).hint_text("Search chats…  ( / )").desired_width((ui.ctx().content_rect().width() - 1060.0).clamp(80.0, 262.0))); // ~300 px with its frame (the Tree / By status toggle's room)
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
        if let Some(n) = cur {
            // (As long as the bar's right part leaves it room: "+ New chat", ••• and "Update" are always there.)
            let room = ui.available_width() - if crate::UPDATE_READY.load(SeqCst) { 225.0 } else { 150.0 };
            let (mut label, mut short) = (format!("{n}  ✕"), n.clone());
            while button_w(ui, &label) > room && short.pop().is_some() { label = if short.is_empty() { "✕".into() } else { format!("{}…  ✕", short.trim_end()) }; }
            if button(ui, &label, Btn::Normal, true).on_hover_text(format!("Only {n} is shown. Click to show all projects")).clicked() { self.prefs.project = None; self.prefs.save(); } }
    }

    /// The home view's bar, right side (drawn right to left, so the first item ends up rightmost): a "•••" menu with the
    /// rarely used items, then Restart to update, Pause all, Usage, Dev board, and the slim plan meters (a click drops the full ones down).
    /// In a narrow window the names get shorter, and what still has no room is in the menu.
    fn home_bar(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let (update, working) = (crate::UPDATE_READY.load(SeqCst), self.b.busy_chat_count());
        let todo: usize = snap.boards.iter().filter(|(k, _)| !self.prefs.closed_boards.contains(*k)).map(|(_, b)| b.steps.len() - b.done()).sum();
        let (pause, board) = (format!("Pause all · {working}"), if todo > 0 { format!("Dev board · {todo}") } else { "Dev board".into() });
        // The most important first.
        let names = [if update { ["Restart to update", "Update"] } else { [""; 2] }, if working > 0 { [&pause, "Pause all"] } else { [""; 2] }, [&board, "Dev board"], ["Usage"; 2]];
        let room = ui.available_width() - button_w(ui, "•••");
        let gap = ui.spacing().item_spacing.x;
        let [update_as, pause_as, board_as, usage_as] = bar_fit(room, names.map(|n| n.map(|s| if s.is_empty() { 0.0 } else { button_w(ui, s) + gap })));
        let label = |i: usize, f: Fit| match f { Fit::Whole => names[i][0], _ => names[i][1] };
        let r = button(ui, "•••", Btn::Ghost, true).on_hover_text("More: view options, settings, add a project, restart");
        // Rows with painted icons; the view switches flip in place and keep the menu open, the actions close it.
        let mid = egui::Id::new("home_more_menu");
        if self.demo.as_deref() == Some("more") { egui::Popup::open_id(ui.ctx(), mid); }
        egui::Popup::menu(&r).id(mid).align(egui::RectAlign::BOTTOM_END).gap(4.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(260.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            if [pause_as, board_as, usage_as].contains(&Fit::Menu) {
                menu_caption(ui, "OPEN");
                if board_as == Fit::Menu && menu_row(ui, MenuIcon::Rows, &board, MenuEnd::None).on_hover_text(BOARD_TIP).clicked() { self.toggle_board(); ui.close(); }
                if usage_as == Fit::Menu && menu_row(ui, MenuIcon::Eye, "Usage", MenuEnd::None).on_hover_text(USAGE_TIP).clicked() { self.toggle_usage(); ui.close(); }
                if pause_as == Fit::Menu && menu_row(ui, MenuIcon::Rows, &pause, MenuEnd::None).on_hover_text(PAUSE_TIP).clicked() { self.confirm_pause_all = true; ui.close(); }
                ui.add_space(3.0); ui.separator(); ui.add_space(1.0);
            }
            menu_caption(ui, "VIEW");
            // Group by: the sidebar as a tree of projects, or the chats in columns by status (was the bar's Tree / By status toggle).
            use crate::home_layout::Mode;
            let gr = menu_row(ui, MenuIcon::Tree, "Group by", MenuEnd::Value(if self.home_mode == Mode::Status { "Status" } else { "Tree" }));
            egui::containers::menu::SubMenu::new().show(ui, &gr, |ui| {
                ui.set_min_width(160.0);
                for (m, label) in [(Mode::Tree, "Tree"), (Mode::Status, "Status")] { if ui.selectable_label(self.home_mode == m, label).clicked() { self.set_home_mode = Some(m); ui.close(); } }
            });
            if menu_row(ui, MenuIcon::Eye, "Hide closed chats", MenuEnd::Switch(self.prefs.hide_done)).on_hover_text("Only show chats that are still open").clicked() { self.prefs.hide_done = !self.prefs.hide_done; self.prefs.save(); }
            if menu_row(ui, MenuIcon::Rows, "Condense chats", MenuEnd::Switch(self.condensed)).on_hover_text("Fold every area's chats into one line").clicked() { self.set_condensed = Some(!self.condensed); }
            let cur = self.prefs.project.as_ref().and_then(|p| snap.projects.iter().find(|x| &x.path == p)).map(|p| p.name.clone());
            let sr = menu_row(ui, MenuIcon::Folder, "Show", MenuEnd::Value(cur.as_deref().unwrap_or("All projects")));
            egui::containers::menu::SubMenu::new().show(ui, &sr, |ui| {
                ui.set_min_width(200.0);
                if ui.selectable_label(self.prefs.project.is_none(), "All projects").clicked() { self.prefs.project = None; self.prefs.save(); ui.close(); }
                for p in &snap.projects { if ui.selectable_label(self.prefs.project.as_deref() == Some(p.path.as_str()), &p.name).clicked() { self.prefs.project = Some(p.path.clone()); self.prefs.save(); ui.close(); } }
            });
            if let Some(sc) = text_size_row(ui, self.side_scale_now, self.home_mode) { self.set_side_scale = Some(sc); }
            ui.add_space(3.0); ui.separator(); ui.add_space(1.0);
            menu_caption(ui, "APP");
            if menu_row(ui, MenuIcon::Gear, "Settings…", MenuEnd::None).on_hover_text("Sound, text size, start with Windows, phone, API key").clicked() { self.open_settings(0); ui.close(); }
            if menu_row(ui, MenuIcon::Plus, "Add a project…", MenuEnd::None).clicked() { self.add_project = Some(AddProject::default()); ui.close(); }
            if menu_row(ui, MenuIcon::Restart, "Restart Catz Code", MenuEnd::None).on_hover_text("Running chats keep going and reconnect").clicked() { crate::RESTART_CLICKED.store(true, std::sync::atomic::Ordering::SeqCst); ui.close(); }
        });
        if update && update_as != Fit::Menu && button(ui, label(0, update_as), Btn::Primary, true).on_hover_text("A newer build is ready. Running chats keep going and reconnect.").clicked() {
            crate::RESTART_CLICKED.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        if working > 0 && pause_as != Fit::Menu && button(ui, label(1, pause_as), Btn::Normal, true).on_hover_text(PAUSE_TIP).clicked() { self.confirm_pause_all = true; }
        let lit = |on: Option<usize>| if on.is_some_and(|i| !self.covered(i)) { Btn::On } else { Btn::Normal };
        let (on_usage, on_board) = (lit(self.panes.find(&Sel::Usage)), lit(self.panes.find(&Sel::Board(String::new()))));
        if usage_as != Fit::Menu && button(ui, "Usage", on_usage, true).on_hover_text(USAGE_TIP).clicked() { self.toggle_usage(); }
        if board_as != Fit::Menu && button(ui, label(2, board_as), on_board, true).on_hover_text(BOARD_TIP).clicked() { self.toggle_board(); }
        ui.add_space(6.0);
        // Slim plan meters (one thin bar and a percentage each); a click drops the full meters down: rings, tokens left, reset times.
        let lim = &snap.limits;
        let now = now_ms();
        let items: Vec<(&str, f64, Option<f64>)> = [("5h", &lim.five_hour, FIVE_HOUR_MS), ("Week", &lim.seven_day, WEEK_MS), ("Fable", &lim.fable, WEEK_MS)].into_iter()
            .filter_map(|(n, l, win)| l.as_ref().map(|l| (n, l.pct, crate::usage::even_pace(l, win, now)))).collect();
        let w = ui.available_width();
        if w < 110.0 { return; } // no room on a small window: Usage has the numbers
        // Bar length left at the default = auto: the bars grow to fill the free width. A dragged width is kept as is.
        let auto = self.prefs.meter_bar == crate::look::METER_BAR_DEFAULT;
        let mut bar = self.prefs.meter_bar;
        let fit = (((w - 30.0) / (bar + 95.0)) as usize).min(items.len()); // each meter is the bar plus about 95 for label and percentage
        if auto && fit == items.len() && fit > 0 { bar = ((w - 40.0) / fit as f32 - 95.0).clamp(crate::look::METER_BAR_DEFAULT, 260.0); }
        // A longer bar never drops a meter: the bars stop growing once every meter just fits.
        let room = if items.is_empty() { f32::MAX } else { (w - 40.0) / items.len() as f32 - 95.0 };
        if room >= *crate::look::METER_BAR_RANGE.start() { bar = bar.min(room); }
        let fit = (((w - 30.0) / (bar + 95.0)) as usize).min(items.len());
        let pid = egui::Id::new("home_meters_popup");
        if self.demo.as_deref() == Some("meters") { egui::Popup::open_id(ui.ctx(), pid); }
        // `--demo apikey`: the API key menu's content drawn open (a nested menu can't be opened by hand in a shot); a made-up key tail, never the real one.
        if self.demo.as_deref() == Some("apikey") {
            self.api_key_tail = Some("demo".into());
            egui::Area::new(egui::Id::new("demo_apikey")).fixed_pos(egui::pos2(60.0, 70.0)).order(egui::Order::Foreground).show(ui.ctx(), |ui| { egui::Frame::popup(ui.style()).show(ui, |ui| self.api_key_menu(ui)); });
        }
        let open = egui::Popup::is_id_open(ui.ctx(), pid);
        let shown = bar;
        let (r, resized) = slim_meters(ui, &items[..fit], open, &mut bar);
        if bar != shown { self.prefs.meter_bar = bar; } // dragged
        if resized { self.prefs.save(); }
        let r = if open { r } else { r.on_hover_text("Plan usage. Click for tokens left and reset times. Drag the left edge to resize the bars (double-click resets)") };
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
        let term = terminal_view::focused(&ctx); // typing in a terminal: Esc, Ctrl+N and the single keys belong to the shell
        let code = editor::focused(&ctx); // typing in the Code tab's editor: Esc and the single keys are its own, Ctrl+N stays the app's
        let esc = esc_pressed && !typing && !popup && !term && !code && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        let ctrl_n = !term && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::N));
        if esc { if self.confirm_close.is_some() { self.confirm_close = None; } else if self.confirm_pause_all { self.confirm_pause_all = false; } else if self.logs.is_some() { self.logs = None; } else if self.add_project.is_some() { self.add_project = None; } else if self.rename_project.is_some() { self.rename_project = None; } else if self.project_mcp.is_some() { self.project_mcp = None; } else if self.settings.is_some() { self.settings = None; } else if self.home_page || self.panes.docked().is_empty() { if !self.clear_picked() { self.home_page = false; } } /* no pane on screen: back to the Home page, from there to the panes it covers */ else { self.select(Sel::None); } }
        if ctrl_n { let p = self.default_project(snap); self.select(Sel::New(p)); }
        // Single-key shortcuts only when you're not typing, so "/" and "j" still type in the composer.
        if ui.ctx().text_edit_focused() || term || code { return; }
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
            let cur_chat = std::iter::once(self.panes.last).chain(self.panes.docked()).find_map(|i| if let Some(Sel::Session(id)) = self.panes.views.get(i) { Some(id.clone()) } else { None });
            let panel = cur_chat.is_some();
            let now = cur_chat.or_else(|| self.home.selected().map(str::to_string));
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

    /// Open the Settings window on a tab, with what the files say now (the phone page can change the alerts too).
    fn open_settings(&mut self, tab: usize) {
        self.notify = crate::notify::load();
        self.api_key_tail = crate::anthropic::key_tail();
        self.api_chat_credit = crate::anthropic::chats_default_credit();
        self.settings = Some(tab);
    }

    /// The Settings window's "API key" tab (also `--demo apikey`): key, what jobs and new chats run on, spend and cap.
    pub(super) fn api_key_menu(&mut self, ui: &mut egui::Ui) {
        use windows::{set_row, set_section, set_seg};
        ui.set_max_width(ui.available_width().min(windows::SET_W));
        let has_key = self.api_key_tail.is_some();
        set_section(ui, "Runs on");
        let tip = "The small API calls of this app (chat titles, turn-state check). With the key, a reviewer also decides when a board step is done or needs review, and small helpers write turn notes, stage wrap-ups and commit drafts, sort out failed checks and file chats (they stop at 80% of the cap).";
        if let Some(i) = set_row(ui, "Background jobs", tip, |ui| set_seg(ui, ["Plan (claude -p)", "API key"], [tip; 2], usize::from(crate::anthropic::use_api()), has_key)) {
            if let Err(e) = crate::anthropic::set_use_api(i == 1) { self.b.toast(e, true); }
        }
        let tip = "On API credit, chats use the saved key and bill your Anthropic API credit instead of your plan, until this month's cap below. They show a ◆ marker, cost real credit (a long chat can be several dollars) and don't load claude.ai connectors. A chat's own \"Run on\" menu overrides this.";
        if let Some(i) = set_row(ui, "New chats", tip, |ui| set_seg(ui, ["Plan", "API credit"], [tip; 2], usize::from(self.api_chat_credit), has_key)) {
            match crate::anthropic::set_chats_default_credit(i == 1) { Ok(()) => self.api_chat_credit = i == 1, Err(e) => self.b.toast(e, true) }
        }

        set_section(ui, "Key");
        let saved = match &self.api_key_tail { Some(t) => RichText::new(format!("Saved key ends in …{t}")).color(OK), None => RichText::new("No key saved").color(DIM) };
        set_row(ui, saved, "", |ui| {
            if ui.add_enabled_ui(has_key, |ui| button(ui, "Remove", Btn::Normal, true)).inner.clicked() { crate::anthropic::remove_key(); self.api_key_tail = None; self.b.toast("API key removed", false); }
            if ui.add_enabled_ui(has_key, |ui| button(ui, "Test", Btn::Normal, true)).inner.on_hover_text("One tiny Haiku call (about $0.0001)").clicked() { self.b.api_key_test(); }
        });
        set_row(ui, if has_key { "Replace key" } else { "Add key" }, "Paste an Anthropic API key", |ui| {
            let save = ui.add_enabled_ui(!self.api_key_input.trim().is_empty(), |ui| button(ui, "Save", Btn::Normal, true)).inner.clicked();
            let r = ui.add(egui::TextEdit::singleline(&mut self.api_key_input).id_salt("set_api_key").password(true).desired_width((ui.available_width() - 110.0).clamp(80.0, 280.0)).hint_text("sk-ant-… (paste a key)"));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (save || enter) && !self.api_key_input.trim().is_empty() {
                match crate::anthropic::save_key(&self.api_key_input) { Ok(()) => { self.api_key_tail = crate::anthropic::key_tail(); self.b.toast("API key saved", false); } Err(e) => self.b.toast(e, true) }
                self.api_key_input.clear();
            }
        });

        if self.api_spend.as_ref().is_none_or(|(t, _)| t.elapsed().as_secs() >= 2) {
            let first = self.api_spend.is_none();
            let v = crate::anthropic::spend_summary();
            if first { self.api_cap_input = format!("{:.2}", v.2); self.api_credit_input = crate::anthropic::credit_start().map(|c| format!("{c:.2}")).unwrap_or_default(); }
            self.api_spend = Some((std::time::Instant::now(), v));
        }
        let (spent, calls, cap, credit) = self.api_spend.as_ref().map(|s| s.1).unwrap_or_default();
        set_section(ui, "Spend");
        set_row(ui, "Spent this month", "A local tally from token counts and list prices, UTC months. Calls are refused at the cap.", |ui| {
            ui.label(RichText::new(format!("${spent:.2} of ${cap:.2} · {calls} call{}", if calls == 1 { "" } else { "s" })).size(13.5).color(if spent >= cap { ACCENT } else { DIM }));
        });
        set_row(ui, "Monthly cap", "Calls on the key are refused once this month's spend reaches it", |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.api_cap_input).id_salt("set_api_cap").desired_width(80.0));
            ui.label(RichText::new("$").color(DIM));
            if r.lost_focus() { match self.api_cap_input.trim().trim_start_matches('$').parse::<f64>().map_err(|_| "The cap must be a dollar amount".to_string()).and_then(crate::anthropic::set_cap) { Ok(()) => self.api_spend = None, Err(e) => self.b.toast(e, true) } }
        });
        set_row(ui, "Credit at start", "What your API credit was when you started; used to estimate what is left. Optional.", |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.api_credit_input).id_salt("set_api_credit").desired_width(80.0).hint_text("optional"));
            ui.label(RichText::new("$").color(DIM));
            if r.lost_focus() {
                let t = self.api_credit_input.trim().trim_start_matches('$');
                let v = if t.is_empty() { Ok(None) } else { t.parse::<f64>().map(Some).map_err(|_| "The credit must be a dollar amount".to_string()) };
                match v.and_then(crate::anthropic::set_credit_start) { Ok(()) => self.api_spend = Some((std::time::Instant::now() - std::time::Duration::from_secs(5), self.api_spend.as_ref().map(|s| s.1).unwrap_or_default())), Err(e) => self.b.toast(e, true) }
            }
        });
        if let Some(c) = credit { set_row(ui, "Credit left", "Estimate: the start figure minus this tally", |ui| { ui.label(RichText::new(format!("≈ ${c:.2}")).size(13.5).color(DIM)); }); }
    }

    /// Fable has its own weekly limit; ↻ makes a tiny Fable request to read it.
    fn fable_refresh(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        if snap.fable_checking { ui.add(egui::Spinner::new().size(11.0)); }
        else if tiny_button(ui, "↻").on_hover_text("Check Fable usage now (a tiny Fable request, ~800 tokens)").clicked() {
            let b = self.b.clone();
            std::thread::spawn(move || { if let Some(e) = b.check_fable() { b.toast(format!("Fable check failed: {e}"), true); } else { b.toast("Fable usage updated", false); } });
        }
    }

    fn meters(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let none = snap.limits.five_hour.is_none() && snap.limits.seven_day.is_none();
        if none {
            let mut t = MeterTile::new(ui, None, 190.0);
            t.label("Plan limits");
            t.small(2, "Waiting for a session to report…", *DIM2);
            t.r.on_hover_text(NO_LIMITS_TIP);
        }
        for (i, (name, l)) in plan_limits(snap).into_iter().enumerate() {
            let fable = i == 2;
            let Some((l, x)) = l else {
                if !fable { continue; }
                let mut t = MeterTile::new(ui, None, 150.0);
                t.line(0, |ui| { ui.label(RichText::new(name).size(11.5).color(DIM)); self.fable_refresh(ui, snap); });
                let (msg, col) = fable_missing(snap);
                t.small(2, &msg, col);
                t.r.on_hover_text(fable_tip(snap));
                continue;
            };
            let mut t = MeterTile::new(ui, Some((l.pct, x.even)), 176.0);
            t.line(0, |ui| { ui.label(RichText::new(name).size(11.5).color(DIM)); if fable { self.fable_refresh(ui, snap); } });
            t.line(1, |ui| big_value(ui, &x.pct.to_string(), "%", 19.0));
            t.small(2, &x.left, if x.left_col == *DIM { *TEXT } else { x.left_col });
            match (&x.ahead, l.resets_at) {
                (Some(a), Some(r)) => t.small(3, &format!("{a} · resets {}", until(r)), if x.ahead_col == YOU { YOU } else { *DIM2 }),
                _ => t.small(3, &x.reset, *DIM2),
            }
            t.r.on_hover_text(x.tip);
        }
        let u = &snap.usage;
        let mut t = MeterTile::new(ui, None, 132.0);
        t.label("Tokens · last 5h");
        t.line(1, |ui| big_value(ui, &fmt_tokens(u.last5h.output), " out", 19.0));
        t.small(2, &format!("{} requests", u.last5h.requests), *TEXT);
        t.small(3, &format!("{} cached", fmt_tokens(u.last5h.cache_read)), *DIM2);
        t.r.on_hover_text(format!("Last 5h by model:\n{}\n\nToday: {} out · {} requests", u.by_model_5h.iter().map(|(m, n)| format!("{}: {}", pretty_model(m), fmt_tokens(*n))).collect::<Vec<_>>().join("\n"),
            fmt_tokens(u.today.output), u.today.requests));
        let mut t = MeterTile::new(ui, None, 132.0);
        t.label("Tokens · last 24h");
        t.line(1, |ui| big_value(ui, &fmt_tokens(u.hourly.iter().sum()), " out", 19.0));
        let at = t.ui.max_rect().min + Vec2::new(0.0, 42.0);
        sparkline(&mut t.ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(at, Vec2::new(132.0, 30.0)))), &u.hourly);
        t.r.on_hover_text(format!("Output tokens per hour, last 24h · {} out since midnight", fmt_tokens(u.today.output)));
    }
}

/// Model drop-down (`model_list`). Returns the value picked this frame.
fn model_combo(ui: &mut egui::Ui, salt: &str, text: String, cur: &str, dflt: &str, width: Option<f32>) -> (egui::Response, Option<String>) {
    let mut cb = egui::ComboBox::from_id_salt(salt).selected_text(text).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    if let Some(w) = width { cb = cb.width(w); }
    let r = cb.show_ui(ui, |ui| model_list(ui, cur, dflt));
    (r.response, r.inner.flatten())
}

/// The list in a model picker: every choice (built-ins, then the user's own names with a remove button) and a field to add another name.
/// `cur` = the value shown as picked, `dflt` = label for the "" entry. Returns the value picked this frame (and closes the popup).
fn model_list(ui: &mut egui::Ui, cur: &str, dflt: &str) -> Option<String> {
    let mut pick = None;
    let mut drop = None;
    for (v, l) in crate::models::list() {
        let custom = crate::models::is_custom(&v);
        // Full-width row (the combo's justified layout), so the space right of a short name is clickable too; ✕ sits on top at the right.
        let r = ui.add(egui::Button::selectable(cur == v, if v.is_empty() { dflt } else { l.as_str() }).min_size(Vec2::new(0.0, 26.0)));
        if r.clicked() { pick = Some(v.clone()); }
        if custom {
            let x = egui::Rect::from_center_size(r.rect.right_center() - Vec2::new(14.0, 0.0), Vec2::splat(20.0));
            if ui.put(x, egui::Button::new("✕").small()).on_hover_text("Remove this name from the list").clicked() { drop = Some(v.clone()); }
        }
    }
    if let Some(d) = drop { crate::models::remove(&d); }
    ui.separator();
    let (tid, eid) = (ui.scope_id().with("other_model"), ui.scope_id().with("other_model_err"));
    let mut t: String = ui.data(|d| d.get_temp(tid).unwrap_or_default());
    let mut go = false;
    ui.horizontal(|ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut t).hint_text("Other model, e.g. claude-opus-4-7").desired_width(210.0));
        go = (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) | ui.button("Add").on_hover_text("Any name `claude --model` takes: a full model id, a [1m] variant, or a name your proxy knows").clicked();
    });
    if go {
        match crate::models::add(&t) { Ok(m) => { pick = Some(m); t.clear(); ui.data_mut(|d| d.remove::<String>(eid)); } Err(e) => { ui.data_mut(|d| { d.insert_temp(eid, e); }); } }
    }
    if let Some(e) = ui.data(|d| d.get_temp::<String>(eid)) { ui.label(RichText::new(e).size(11.5).color(BAD)); }
    ui.data_mut(|d| d.insert_temp(tid, t));
    if pick.is_some() { ui.close(); }
    pick
}

/// The text `old` of `drafts` becomes the start of the text `new`.
fn move_draft(drafts: &mut HashMap<String, String>, old: &str, new: &str) {
    let Some(mut t) = drafts.remove(old).filter(|t| !t.is_empty()) else { return };
    let now = drafts.entry(new.into()).or_default();
    if !now.trim().is_empty() { t.push('\n'); t.push_str(now); }
    *now = t;
}

fn same_dir(a: &str, b: &str) -> bool { let n = |s: &str| s.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase(); n(a) == n(b) }

/// Tests: run the ignored test `name` in a process of its own whose home is a temporary folder, as `Backend` and `Ui` read and write the user's files.
/// It must print "whole way: ok" at its end.
#[cfg(all(test, windows))]
pub(crate) fn in_a_home_of_its_own(name: &str) {
    use std::os::windows::process::CommandExt;
    let home = std::env::temp_dir().join(format!("catz-home-{}-{}", name.rsplit("::").next().unwrap(), std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--ignored", "--nocapture"])
        .env("CATZ_TEST_HOME", &home).env("USERPROFILE", &home).env_remove("CATZ_TEST_COPY").env("CLAUDE_BIN", home.join("no-claude.exe")).creation_flags(crate::util::CREATE_NO_WINDOW).output().unwrap();
    let _ = std::fs::remove_dir_all(&home);
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && text.contains("1 passed") && text.contains("whole way: ok"), "{text}");
}
/// The folder of `in_a_home_of_its_own`; None = the test was started by hand, and would run on the user's own files.
#[cfg(all(test, windows))]
pub(crate) fn own_home() -> Option<std::path::PathBuf> { let h = std::path::PathBuf::from(std::env::var_os("CATZ_TEST_HOME")?); assert_eq!(home(), h); Some(h) }

#[cfg(test)]
mod tests {
    use crate::home_layout::{SCALE_MAX, SCALE_MIN};
    /// The whole window, headless, while Claude gives the chats in it new ids.
    #[cfg(windows)]
    #[test]
    fn a_new_chat_id_keeps_the_picked_file() { super::in_a_home_of_its_own("ui::tests::new_ids_in_a_home_of_their_own"); }
    #[cfg(windows)]
    #[test]
    #[ignore = "started by a_new_chat_id_keeps_the_picked_file, with a home of its own"]
    fn new_ids_in_a_home_of_their_own() {
        use super::*;
        use crate::home_layout::Tab;
        let Some(home) = own_home() else { return };
        crate::backend::PASSIVE.store(true, SeqCst);
        let dir = home.join("demo"); std::fs::create_dir_all(&dir).unwrap();
        for f in ["mine-false.rs", "claude-false.rs", "mine-true.rs", "claude-true.rs"] { std::fs::write(dir.join(f), "one\n").unwrap(); }
        let cwd = dir.to_string_lossy().into_owned();
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        let b = Backend::new(Arc::new(|| {}));
        let mut app = Ui::new(b.clone());
        // What the backend found: these chats, in which Claude edited `claude`.
        let demo = crate::home_demo::demo_by_name("home").unwrap().0;
        let found = |ids: &[&str], claude: &str| { let mut s = Snapshot { projects: demo.projects[..1].to_vec(), ..Default::default() }; s.projects[0].path = cwd.clone();
            s.sessions = ids.iter().map(|id| SessionView { session_id: id.to_string(), cwd: cwd.clone(), live: true, is_our_chat: true, level: Level::Busy, ..demo.sessions[0].clone() }).collect();
            s.code = Arc::new(ids.iter().map(|id| (id.to_string(), Arc::new(vec![crate::code::Edit { tool: "Edit".into(), path: dir.join(claude).to_string_lossy().into_owned(), ..Default::default() }]))).collect()); Arc::new(s) };
        let frame = |app: &mut Ui, s: &Arc<Snapshot>, events: Vec<egui::Event>| {
            app.test_snap = Some(s.clone()); app.poll();
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1400.0, 800.0))), events, ..Default::default() };
            let mut o = ctx.clone().run_ui(input, |ui| app.draw(ui)); o.textures_delta.clear();
        };
        let key = |f: &str| norm_path(&dir.join(f).to_string_lossy());
        let text = |app: &mut Ui, f: &str| app.home.state().code.text_of(&key(f));
        let kind = |s: &str| vec![egui::Event::Text(s.into())];
        for tab in [false, true] {
            let (a, c, d) = (format!("a{tab}"), format!("c{tab}"), format!("d{tab}"));
            let view = |id: &str| if tab { Sel::Tab(id.into(), Tab::Code) } else { Sel::Session(id.into()) };
            let (mine, claude) = (format!("mine-{tab}.rs"), format!("claude-{tab}.rs"));
            let s = found(&[&a], &claude);
            app.select(view(&a)); if !tab { app.show_chat_tab(Tab::Code); }
            app.home.state().code.pick_file(&a, &dir.join(&mine).to_string_lossy());
            let from = Instant::now(); while text(&mut app, &mine).is_none() { assert!(from.elapsed() < Duration::from_secs(5)); frame(&mut app, &s, vec![]); std::thread::sleep(Duration::from_millis(10)); }
            let was = text(&mut app, &mine).unwrap();
            // A click into the text: the first spot from the right that takes the keyboard.
            for x in (400..1300).rev().step_by(50) {
                let (pos, on) = (egui::pos2(x as f32, 400.0), |pressed| egui::Event::PointerButton { pos: egui::pos2(x as f32, 400.0), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
                frame(&mut app, &s, vec![egui::Event::PointerMoved(pos)]); frame(&mut app, &s, vec![on(true)]); frame(&mut app, &s, vec![on(false)]);
                if editor::focused(&ctx) { break; }
            }
            assert!(editor::focused(&ctx)); frame(&mut app, &s, kind("x")); assert_ne!(text(&mut app, &mine).unwrap(), was);
            app.focus_composer = false;
            // The new id is known before the snapshot has it, and its "show it" is there first; then it comes; then a second one, two at once.
            let wants = |app: &Ui, id: &str| assert!(app.panes.open().iter().any(|&i| app.panes.views[i] == view(id)) && app.panes.open().len() == 1, "{id}: {:?}", app.panes.views);
            b.phone_remap.lock().unwrap().insert(a.clone(), format!("b{tab}")); frame(&mut app, &s, kind("y")); wants(&app, &a);
            b.phone_remap.lock().unwrap().insert(format!("b{tab}"), c.clone());
            let s = found(&[&c, &a], &claude); for t in ["z", "!"] { frame(&mut app, &s, kind(t)); wants(&app, &c); assert!(editor::focused(&ctx), "{t}"); }
            b.phone_remap.lock().unwrap().insert(c.clone(), d.clone());
            let s = found(&[&d, &a], &claude); for t in ["1", "2"] { frame(&mut app, &s, kind(t)); wants(&app, &d); }
            let now = text(&mut app, &mine).unwrap(); assert!(now.contains("xyz!12"), "{now:?}");
            assert_eq!(text(&mut app, &claude), None, "the tab never went to Claude's file"); assert!(!app.focus_composer);
            // The backend's "show it" for a new id opens nothing and leaves the Home page, before or after the pane went along; the next one is the user's.
            if !tab {
                app.follow_due.clear(); let e = "e".to_string();
                b.phone_remap.lock().unwrap().insert(d.clone(), e.clone()); frame(&mut app, &s, vec![]); wants(&app, &d); assert!(app.is_follow(&e));
                let s = found(&[&e, &a], &claude); frame(&mut app, &s, vec![]); wants(&app, &e); assert!(!app.is_follow(&e), "Reopen shows it");
                b.phone_remap.lock().unwrap().insert(e.clone(), "f".into()); let s = found(&["f", &a], &claude); frame(&mut app, &s, vec![]); wants(&app, "f"); assert!(app.is_follow("f") && !app.is_follow("f"));
                // The chat itself, without a tab: at once, so what is sent there goes to the running chat.
                app.chat_tab.clear(); app.focus_composer = true; frame(&mut app, &s, vec![]);
                // A half-typed message goes along, with its cursor and the keyboard: a letter typed in that very frame lands where it was going.
                let left = egui::Event::Key { key: Key::ArrowLeft, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
                frame(&mut app, &s, kind("hlf")); frame(&mut app, &s, vec![left.clone(), left]); assert_eq!(app.drafts["f"], "hlf");
                b.phone_remap.lock().unwrap().insert("f".into(), "g".into()); frame(&mut app, &s, kind("a")); wants(&app, "g"); assert!(app.is_follow("g") && !app.is_follow("g"));
                assert_eq!((app.drafts.get("g").map(String::as_str), app.drafts.get("f")), (Some("half"), None)); assert!(!app.focus_composer);
                frame(&mut app, &s, kind("-")); assert_eq!(app.drafts["g"], "ha-lf", "the box still has the keyboard, and the cursor its place");
                // A second new id before the snapshot has the first one: the box is on its way for the second time.
                b.phone_remap.lock().unwrap().insert("g".into(), "g2".into()); frame(&mut app, &s, kind("+")); wants(&app, "g2"); assert_eq!(app.drafts["g2"], "ha-+lf");
                b.phone_remap.lock().unwrap().insert("g2".into(), "g3".into()); frame(&mut app, &s, kind("*")); wants(&app, "g3"); assert_eq!(app.drafts["g3"], "ha-+*lf");
                // So do the pictures and files, the branch typed and the inspector's reply; what the new id has already stays, behind it.
                let pic = |n: u8| crate::attach::from_bytes(&crate::attach::test_png([n, 2, 3]), "a.png").unwrap();
                let uids = |app: &Ui, id: &str| app.attach.get(id).map(|a| a.iter().map(|i| i.uid).collect::<Vec<_>>()).unwrap_or_default();
                let (one, two, late, sent) = (pic(1), pic(2), pic(3), pic(4)); let ids = [&sent, &one, &two, &late].map(|i| i.uid).to_vec();
                app.attach.insert("g3".into(), vec![one]); app.attach.insert("h".into(), vec![two]); app.drafts.insert("h".into(), "new".into());
                app.att_paths.insert("g3".into(), vec![("x".into(), false)]); app.att_paths.insert("h".into(), vec![("x".into(), false), ("y".into(), true)]);
                app.push_branch.insert("g3".into(), "side".into()); app.home.state().drafts.insert("reply:g3".into(), "hi".into());
                let started = app.box_key("g3");
                b.phone_remap.lock().unwrap().insert("g3".into(), "h".into());
                let s = found(&["h", "g3", &a], &claude); frame(&mut app, &s, vec![]); wants(&app, "h");
                assert_eq!((app.drafts["h"].as_str(), app.push_branch["h"].as_str(), app.home.state().drafts["reply:h"].as_str(), app.att_paths["h"].len()), ("ha-+*lf\nnew", "side", "hi", 2));
                // What comes back with the old id, a picture read meanwhile and a send that failed, lands in the renamed chat.
                app.att_tx.send((started, Ok(late))).unwrap(); b.failed_sends.lock().unwrap().push(("g3".into(), "again".into(), vec![sent])); frame(&mut app, &s, vec![]);
                assert_eq!((app.drafts["h"].as_str(), uids(&app, "h")), ("ha-+*lf\nnew\nagain", ids)); assert!(!app.drafts.contains_key("g3") && !app.attach.contains_key("g3"));
                // Folders picked while the dialog's chat got a new id: they wait until the snapshot has it, a second pick with them.
                let (at, dirs) = (app.box_key("h"), |id: &str| crate::backend::chat_meta(id)["addDirs"].as_array().map(|a| a.iter().filter_map(|d| d.as_str().map(String::from)).collect::<Vec<_>>()));
                b.phone_remap.lock().unwrap().insert("h".into(), "i".into()); app.dir_tx.send((Some(at.clone()), vec!["C:\\one".into()])).unwrap(); frame(&mut app, &s, vec![]); app.dir_tx.send((Some(at), vec!["C:\\two".into(), "C:\\one".into()])).unwrap(); frame(&mut app, &s, vec![]);
                std::thread::sleep(Duration::from_millis(100)); assert_eq!((dirs("h"), dirs("i")), (None, None)); b.set_chat_dirs("i", vec!["C:\\had".into()]); let s = found(&["i", "g3", &a], &claude); frame(&mut app, &s, vec![]); // (what the chat has by then counts, not what an older snapshot says)
                let from = Instant::now(); while dirs("i").is_none_or(|d| d.len() < 2) { assert!(from.elapsed() < Duration::from_secs(5), "the folders are gone"); std::thread::sleep(Duration::from_millis(10)); }
                assert_eq!(dirs("i").unwrap(), ["C:\\had", "C:\\one", "C:\\two"]);
                b.phone_remap.lock().unwrap().remove("h"); app.move_box("i", "h"); app.select(view("h")); let s = found(&["h", "g3", &a], &claude); frame(&mut app, &s, vec![]);
                // The old chat opened again keeps what is started from it now.
                app.select(view("g3")); frame(&mut app, &s, vec![]); let (own, back) = (pic(5), pic(6)); let ids = [&back, &own].map(|i| i.uid).to_vec();
                app.att_tx.send((app.box_key("g3"), Ok(own))).unwrap(); frame(&mut app, &s, vec![]);
                b.failed_sends.lock().unwrap().push(("g3".into(), "old".into(), vec![back])); frame(&mut app, &s, vec![]);
                assert_eq!((app.drafts["g3"].as_str(), uids(&app, "g3"), app.drafts["h"].as_str()), ("old", ids, "ha-+*lf\nnew\nagain"));
            }
            // The old chat is still in the list: opened again it is itself, with nothing picked.
            app.select(view(&a)); frame(&mut app, &s, vec![]); frame(&mut app, &s, vec![]); assert!(app.panes.find(&view(&a)).is_some());
            for i in app.panes.open() { app.set_pane(i, Sel::None); }
        }
        println!("whole way: ok");
    }
    /// Opening a chat never shows an empty pane in between, and its first picture is its end, not its top.
    #[cfg(windows)]
    #[test]
    fn opening_a_chat_never_blanks_the_pane() { super::in_a_home_of_its_own("ui::tests::opening_in_a_home_of_its_own"); }
    #[cfg(windows)]
    #[test]
    #[ignore = "started by opening_a_chat_never_blanks_the_pane, with a home of its own"]
    fn opening_in_a_home_of_its_own() {
        use super::*;
        let Some(home) = own_home() else { return };
        crate::backend::PASSIVE.store(true, SeqCst);
        let dir = home.join(".claude/projects/C--demo"); std::fs::create_dir_all(&dir).unwrap();
        for id in ["one", "two", "three"] {
            let lines: String = (0..80).map(|i| format!("{}\n", serde_json::json!({ "type": "assistant", "uuid": format!("{id}-{i}"), "sessionId": id, "timestamp": format!("2026-01-01T00:{:02}:{:02}.000Z", i / 60, i % 60), "cwd": "C:\\demo",
                "message": { "id": format!("m{i}"), "role": "assistant", "content": [{ "type": "text", "text": format!("{id} says {i}.") }] } }))).collect();
            std::fs::write(dir.join(format!("{id}.jsonl")), lines).unwrap();
        }
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        ctx.options_mut(|o| o.max_passes = 2.try_into().unwrap()); // as eframe sets it
        let b = Backend::new(Arc::new(|| {}));
        let mut app = Ui::new(b.clone());
        let demo = crate::home_demo::demo_by_name("home").unwrap().0;
        let snap = Arc::new(Snapshot { sessions: ["one", "two", "three"].iter().map(|id| SessionView { session_id: id.to_string(), name: id.to_string(), cwd: "C:\\demo".into(), live: false, level: Level::Done, ..demo.sessions[0].clone() }).collect(), ..Default::default() });
        // The texts one frame puts on screen.
        fn texts(s: &egui::Shape, clip: egui::Rect, out: &mut Vec<String>) { match s { egui::Shape::Vec(v) => for s in v { texts(s, clip, out); }, egui::Shape::Text(t) if clip.intersects(t.visual_bounding_rect()) => out.push(t.galley.text().to_string()), _ => {} } }
        let mut frame = |app: &mut Ui| -> Vec<String> {
            app.test_snap = Some(snap.clone()); app.poll();
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1400.0, 800.0))), ..Default::default() };
            let mut o = ctx.clone().run_ui(input, |ui| app.draw(ui)); o.textures_delta.clear();
            let mut out = vec![]; for c in &o.shapes { texts(&c.shape, c.clip_rect, &mut out); } out
        };
        let says = |t: &[String], id: &str, i: usize| t.iter().any(|t| t.contains(&format!("{id} says {i}.")));
        app.select(Sel::Session("one".into()));
        let from = Instant::now(); while !says(&frame(&mut app), "one", 79) { assert!(from.elapsed() < Duration::from_secs(5)); std::thread::sleep(Duration::from_millis(5)); }
        for (old, id) in [("one", "two"), ("two", "one"), ("one", "three"), ("three", "two")] {
            app.select(Sel::Session(id.into()));
            let from = Instant::now();
            for n in 0.. {
                let t = frame(&mut app);
                assert!(says(&t, id, 79) || says(&t, old, 79), "{old} -> {id}, frame {n}: the pane is empty or not at the chat's end: {t:?}");
                assert!(!says(&t, id, 0), "{old} -> {id}, frame {n}: the chat's top");
                if says(&t, id, 79) && b.feed_for(id).session_id == id && n > 5 { break; }
                assert!(from.elapsed() < Duration::from_secs(5)); std::thread::sleep(Duration::from_millis(3));
            }
        }
        // Seen before: there in the very first frame.
        app.select(Sel::Session("three".into())); assert!(says(&frame(&mut app), "three", 79));
        // The message box is the new chat's from the first frame, also while the text of the old one is still there.
        app.feeds_seen.retain(|f| f.0 != "one"); app.select(Sel::Session("one".into()));
        if !says(&frame(&mut app), "one", 79) { assert!(ctx.text_edit_focused(), "nothing takes what is typed"); }
        // The pane's own tabs, and two chats in one tab group: a click shows the text in the very next frame.
        let i = app.panes.find(&Sel::Session("one".into())).unwrap();
        app.chat_tab.insert(i, crate::home_layout::Tab::Code); for _ in 0..3 { frame(&mut app); } app.chat_tab.remove(&i);
        let from = Instant::now(); while !says(&frame(&mut app), "one", 79) { assert!(from.elapsed() < Duration::from_secs(5)); std::thread::sleep(Duration::from_millis(5)); }
        app.chat_tab.insert(i, crate::home_layout::Tab::Code); for _ in 0..3 { frame(&mut app); } app.chat_tab.remove(&i); assert!(says(&frame(&mut app), "one", 79));
        app.open_beside("two"); let j = app.panes.find(&Sel::Session("two".into())).unwrap();
        app.edit_panes(|p| p.place(panes::Pane::Slot(j), panes::Target::Pane(panes::Pane::Slot(i)), panes::Zone::Center));
        let from = Instant::now(); while !says(&frame(&mut app), "two", 79) { assert!(from.elapsed() < Duration::from_secs(5)); std::thread::sleep(Duration::from_millis(5)); }
        for (k, id) in [(i, "one"), (j, "two"), (i, "one")] { app.panes.activate(panes::Pane::Slot(k)); let t = frame(&mut app); assert!(says(&t, id, 79) && !says(&t, if k == i { "two" } else { "one" }, 79), "{id}: {t:?}"); }
        app.set_pane(j, Sel::None); frame(&mut app);
        // A chat under the Home page isn't what was on screen: it doesn't come up in between.
        let from = Instant::now(); while !says(&frame(&mut app), "one", 79) { assert!(from.elapsed() < Duration::from_secs(5)); std::thread::sleep(Duration::from_millis(5)); }
        app.home_page = true; for _ in 0..3 { frame(&mut app); }
        app.feeds_seen.retain(|f| f.0 != "two"); app.select(Sel::Session("two".into())); assert!(!says(&frame(&mut app), "one", 79));
        println!("whole way: ok");
    }
    /// What the window tells the backend for closing idle chats (`Ui::says`).
    #[cfg(windows)]
    #[test]
    fn the_window_says_what_keeps_a_chat_open() { super::in_a_home_of_its_own("ui::tests::says_in_a_home_of_its_own"); }
    #[cfg(windows)]
    #[test]
    #[ignore = "started by the_window_says_what_keeps_a_chat_open, with a home of its own"]
    fn says_in_a_home_of_its_own() {
        use super::*;
        if own_home().is_none() { return; }
        crate::backend::PASSIVE.store(true, SeqCst);
        let b = Backend::new(Arc::new(|| {}));
        let mut app = Ui::new(b.clone());
        app.sel_restored = true;
        let set = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<HashSet<_>>();
        let s = app.says(); assert_eq!((s.close_idle, s.unsent, s.on_screen), (true, Some(set(&[])), set(&[])));
        // Text, the inspector's boxes, a picture, a file; an emptied box counts for nothing.
        app.drafts.insert("text".into(), "half".into()); app.drafts.insert("emptied".into(), String::new());
        for (k, t) in [("reply:reply", "hi"), ("ask:ask", "why"), ("reply:gone", "")] { app.home.state().drafts.insert(k.into(), t.into()); }
        app.attach.insert("pic".into(), vec![crate::attach::from_bytes(&crate::attach::test_png([1, 2, 3]), "a.png").unwrap()]); app.attach.insert("sent".into(), vec![]);
        app.att_paths.insert("file".into(), vec![("x".into(), false)]);
        assert_eq!(app.says().unsent, Some(set(&["text", "reply", "ask", "pic", "file"])));
        app.att_busy.store(1, SeqCst); assert_eq!(app.says().unsent, None, "a picture is still being read"); app.att_busy.store(0, SeqCst);
        // A chat in a pane, one of its tabs, one popped out into its own window, the one picked in the sidebar.
        app.panes.open_new(Sel::Session("pane".into())); app.panes.open_new(Sel::Tab("tab".into(), crate::home_layout::Tab::Code));
        let out = app.panes.open_new(Sel::Session("out".into())); app.panes.set_float(out, true);
        app.home.state().sel_chat = Some("picked".into());
        assert!(app.panes.is_float(out));
        assert_eq!(app.says().on_screen, set(&["pane", "tab", "out", "picked"]));
        // Started in the tray: the panes that will open again count until they have.
        app.prefs.panes.open_new(Sel::Session("later".into()));
        assert!(!app.says().on_screen.contains("later")); app.sel_restored = false; assert!(app.says().on_screen.contains("later"));
        // Off, or not known because the settings couldn't be read. Each poll tells the backend.
        app.poll(); assert!(b.ui_says.lock().unwrap().as_ref().is_some_and(|u| u.close_idle && u.on_screen.contains("pane")));
        app.prefs.close_idle = false; assert!(!app.says().close_idle); app.prefs.close_idle = true;
        app.prefs.late = Some(Arc::new(LatePrefs::new(json!({})))); assert!(!app.says().close_idle);
        println!("whole way: ok");
    }
    #[test]
    fn the_bars_buttons_never_need_more_than_the_room() {
        use super::{bar_fit, Fit::{self, *}};
        // Update, Pause all, Dev board, Usage.
        let (all, idle) = ([[140.0, 73.0], [103.0, 80.0], [115.0, 85.0], [62.0; 2]], [[0.0; 2], [0.0; 2], [115.0, 85.0], [62.0; 2]]);
        assert_eq!(bar_fit(420.0, all), [Whole; 4]);
        assert_eq!(bar_fit(419.0, all), [Short; 4]);
        assert_eq!(bar_fit(250.0, all), [Short, Short, Short, Menu]);
        assert_eq!(bar_fit(117.0, all), [Short, Menu, Menu, Menu]);
        assert_eq!(bar_fit(177.0, idle)[2..], [Whole; 2]);
        assert_eq!(bar_fit(117.0, idle)[2..], [Short, Menu]);
        assert_eq!(bar_fit(-5.0, all), [Menu; 4]);
        for room in 0..500 { for w in [all, idle] {
            let used: f32 = bar_fit(room as f32, w).iter().zip(w).map(|(f, w)| match f { Fit::Whole => w[0], Fit::Short => w[1], Fit::Menu => 0.0 }).sum();
            assert!(used <= room as f32, "{room}");
        } }
    }
    /// `ui-prefs.json` locked at the start: saves leave it alone, and once it is free only what this run changed goes in.
    #[test]
    fn locked_prefs_are_not_written_over() {
        use crate::util::{hold_locked, is_unread, load_or_mark, load_saved, write_json};
        use serde_json::{json, Value};
        let d = std::env::temp_dir().join(format!("prefs-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("ui-prefs.json");
        let old = json!({ "sound": false, "theme": "x", "sideScale": 1.5, "model": "opus" });
        write_json(&f, &old);
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&f).unwrap()).unwrap();
        let held = hold_locked(&f);
        let mut p = super::Prefs::from_json(&load_or_mark(&f, false));
        assert!(is_unread(&f) && p.sound);
        let late = super::LatePrefs::new(p.to_json());
        p.model = "haiku".into(); p.hide_done = true;
        write_json(&f, &p.to_json());
        late.save(p.to_json(), |_| panic!("nothing to write yet"));
        drop(held);
        write_json(&f, &p.to_json());
        assert_eq!(read(), old);
        late.arrived(&f, load_saved(&f, 1, false).unwrap(), |v| write_json(&f, &v));
        assert_eq!(read(), json!({ "sound": false, "theme": "x", "sideScale": 1.5, "model": "haiku", "hideDone": true }));
        // A later change, also one back to the default, is saved too.
        p.model = String::new();
        late.save(p.to_json(), |v| write_json(&f, &v));
        assert_eq!(read(), json!({ "sound": false, "theme": "x", "sideScale": 1.5, "model": "", "hideDone": true }));
        let _ = std::fs::remove_dir_all(&d);
    }
    // ••• › Text size: 5 % steps from the nearest 5 %, kept in range; Ctrl + wheel over the sidebar: damped, kept in range, no-op without zoom.
    #[test]
    fn text_size_steps_and_wheel() {
        assert!((super::text_size_step(1.35, 1) - 1.40).abs() < 1e-4);
        assert!((super::text_size_step(1.33, -1) - 1.30).abs() < 1e-4);
        assert_eq!(super::text_size_step(SCALE_MAX, 1), SCALE_MAX);
        assert_eq!(super::text_size_step(SCALE_MIN, -1), SCALE_MIN);
        // Grouped by status the chats have one fixed size: nothing to step.
        let can = |sc: f32| { use crate::home_layout::Mode::*; [(-1, Tree), (1, Tree), (-1, Status), (1, Status)].map(|(d, m)| super::text_size_can(sc, d, m)) };
        assert_eq!(can(1.35), [true, true, false, false]);
        assert_eq!((can(SCALE_MIN), can(SCALE_MAX)), ([false, true, false, false], [true, false, false, false]));
        let w = crate::home::wheel_scale;
        assert_eq!(w(1.2, 1.0), 1.2);
        assert_eq!(w(1.2, f32::NAN), 1.2);
        let up = w(1.2, 1.28); assert!(up > 1.25 && up < 1.4, "{up}");
        assert!(w(1.2, 0.7) < 1.2);
        assert_eq!(w(1.75, 3.0), SCALE_MAX);
        assert_eq!(w(1.05, 0.2), SCALE_MIN);
    }
    // "Tokens left" counts from when the limit's own window opened, not the rolling last 5 hours / 7 days.
    #[test]
    fn tokens_left_counts_the_limits_own_window() {
        use crate::usage::{Limit, Limits, UsageScanner, FIVE_HOUR_MS, WEEK_MS};
        let (now, h) = (super::now_ms(), 3600e3);
        // The 5-hour window opened an hour ago, the week a day ago; both at 10%.
        let lim = |reset: f64| Some(Limit { pct: 10.0, resets_at: Some(reset), stale: false });
        let limits = Limits { five_hour: lim(now - h + FIVE_HOUR_MS), seven_day: lim(now - 24.0 * h + WEEK_MS), ..Default::default() };
        let scanner = UsageScanner::with_events(&[(now - 72.0 * h, 50_000_000), (now - 4.0 * h, 9_000_000), (now - 0.5 * h, 1_000_000)]);
        let left = |limits: &Limits| {
            let snap = super::Snapshot { usage: scanner.summary_for(limits), limits: limits.clone(), ..Default::default() };
            assert_eq!((snap.usage.last5h.output, snap.usage.last7d.output), (10_000_000, 60_000_000), "these stay rolling");
            let [five, week, _] = super::plan_limits(&snap).map(|(_, l)| l.map(|(_, x)| x.left).unwrap_or_default());
            (five, week)
        };
        assert_eq!(left(&limits), ("About 9.0M tokens left".into(), "About 90.0M tokens left".into()));
        // No reset time: the window's start is not known, so no estimate.
        let unknown = Limits { five_hour: Some(Limit { pct: 10.0, resets_at: None, stale: false }), ..limits };
        assert_eq!(left(&unknown).0, "");
    }
}
