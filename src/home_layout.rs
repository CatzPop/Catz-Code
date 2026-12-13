// Home view, pure part: from a Snapshot build the boxes, fibres and links the painter draws, and answer
// "what is under this point" / "what does this click do". No painting, no IO, no locks (spec: mockups/redesign-7.html).
//
// Coordinates are content-space: (0,0) is the top-left of the map; the painter adds its scroll offset.
// Tree mode = columns Projects > Areas > Chats. Status mode = Needs you / Working / Done & planned.
// An "area" is the first segment of a chat's topic path ("" = General); the rest of the path is the chat's "part".
// A "planned" item is a `plan.rs` part in state Todo; it is drawn as a row in the area but folded away by default.
#![allow(dead_code)]
use crate::backend::{Level, SessionView, Snapshot, Wait};
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use std::collections::{BTreeSet, HashMap, HashSet};

// ---------- geometry (the mockup's numbers)
pub const X_P: f32 = 22.0;
pub const W_P: f32 = 200.0;
pub const X_A: f32 = 252.0;
pub const W_A: f32 = 140.0;
pub const X_C: f32 = 540.0;
pub const W_C: f32 = 340.0;
pub const X_N: f32 = 732.0;
pub const W_N: f32 = 250.0;
pub const ROW_H: f32 = 45.0;
pub const CHAT_H: f32 = 39.0;
pub const PROJ_H: f32 = 58.0;
/// Extra height of a project box whose folder is in a git repo: its git line (branch, changed files, commits to push / pull).
pub const GIT_H: f32 = 22.0;
pub const AREA_H: f32 = 30.0;
pub const FOLD_H: f32 = 28.0;
/// Width of the "+ New chat" box under a project's chats (shares the row with the planned fold).
pub const NEW_W: f32 = 104.0;
pub const GAP: f32 = 14.0;
pub const TOP: f32 = 38.0;
pub const BTN_W: f32 = 62.0;
pub const BTN_H: f32 = 24.0;
pub const DOT_R: f32 = 9.0;
pub const CHIP_H: f32 = 24.0;
pub const STATUS_CARD_H: f32 = 52.0;
pub const STATUS_STEP: f32 = 62.0;
/// Condensed chat rows (one line, no sub-line).
pub const CHAT_H_C: f32 = 24.0;
pub const ROW_H_C: f32 = 29.0;
pub const STATUS_CARD_H_C: f32 = 28.0;
pub const STATUS_STEP_C: f32 = 33.0;
pub const STATUS_GAP: f32 = 34.0;
/// The Done column of status mode shows at most this many planned cards after its chats (chats are never hidden); `Layout::more_done` counts the rest.
pub const DONE_CAP: usize = 40;

// ---------- small enums
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status { Need, Work, /** not working and not done: it waits on something that isn't you (a background task, another chat, a pull request) */ Wait, Done, Planned }
impl Status {
    pub fn active(self) -> bool { matches!(self, Status::Need | Status::Work | Status::Wait) }
    fn rank(self) -> u8 { match self { Status::Need => 0, Status::Work => 1, Status::Wait => 2, Status::Done => 3, Status::Planned => 4 } }
}

/// Colour class of a fibre. `Thread` = the faint line tying one project's cards together in status mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FibreKind { Need, Work, Done, Plan, Thread }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode { #[default] Tree, Status }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tab { #[default] Activity, Commands, Console, Plan, Terminal }
impl Tab { pub const ALL: [Tab; 5] = [Tab::Activity, Tab::Commands, Tab::Console, Tab::Plan, Tab::Terminal]; pub fn label(self) -> &'static str { match self { Tab::Activity => "Activity", Tab::Commands => "Commands", Tab::Console => "Console", Tab::Plan => "Plan", Tab::Terminal => "Terminal" } } }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskKind { Permission, Question }

/// What a needs-you chat waits for. `request_id` is None when only the Snapshot text is known (step 53 fills it from the feed).
#[derive(Clone, Debug, PartialEq)]
pub struct Ask { pub kind: AskKind, pub text: String, pub code: Option<String>, pub request_id: Option<String> }

/// Fallback ask from a session's activity line ("Needs permission: Bash cargo test", "Asked you a question: ...").
pub fn derive_ask(s: &SessionView) -> Ask {
    if let Wait::Reply(t) | Wait::Decision(t) = &s.wait { if !t.is_empty() { return Ask { kind: AskKind::Question, text: t.clone(), code: None, request_id: None }; } }
    let act = s.last_activity.clone().unwrap_or_default();
    let low = act.to_lowercase();
    if let Some(i) = low.find("permission") {
        let rest = act.get(i + "permission".len()..).unwrap_or("").trim_start_matches([':', ' ']).to_string();
        let (text, code) = if rest.is_empty() { ("Wants to run a tool".to_string(), None) } else { ("Wants to run a command".to_string(), Some(rest)) };
        return Ask { kind: AskKind::Permission, text, code, request_id: None };
    }
    let text = act.split_once(':').map(|(_, r)| r.trim().to_string()).filter(|r| !r.is_empty()).unwrap_or(if act.is_empty() { "Waiting for you".into() } else { act });
    Ask { kind: AskKind::Question, text, code: None, request_id: None }
}

pub fn status_of(s: &SessionView) -> Status {
    // A chat that waits on something else (a background task, a pull request, another chat) is neither working nor done.
    match (s.live, s.level) { (true, Level::You) | (true, Level::Failed) => Status::Need, (true, Level::Busy | Level::Ready) if matches!(s.wait, Wait::On(_)) => Status::Wait, (true, Level::Busy) => Status::Work, _ => Status::Done }
}

/// "now" while working, else "5m" / "3h" / "2d".
pub fn age_label(now_ms: f64, ts_ms: f64, active: bool) -> String {
    if active { return "now".into(); }
    let m = ((now_ms - ts_ms) / 60_000.0).max(0.0);
    if m < 1.0 { "now".into() } else if m < 60.0 { format!("{}m", m as u32) } else if m < 1440.0 { format!("{}h", (m / 60.0) as u32) } else { format!("{}d", (m / 1440.0) as u32) }
}

pub fn tokens_label(t: u64) -> String { if t >= 1_000_000 { format!("{:.1}M", t as f64 / 1e6) } else if t >= 1000 { format!("{}k", t / 1000) } else { t.to_string() } }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NowIcon { Shell, Edit, Read, Search, Ask, Other }
fn icon_for(text: &str, need: bool) -> NowIcon {
    if need { return NowIcon::Ask; }
    let t = text.trim_start().to_lowercase();
    let starts = |ks: &[&str]| ks.iter().any(|k| t.starts_with(k));
    if starts(&["running", "bash", "$", "powershell", "monitor"]) { NowIcon::Shell }
    else if starts(&["editing", "writing", "edit", "write"]) { NowIcon::Edit }
    else if starts(&["reading", "read"]) { NowIcon::Read }
    else if starts(&["grep", "search", "glob", "toolsearch"]) { NowIcon::Search }
    else { NowIcon::Other }
}

// ---------- boxes
#[derive(Clone, Debug)]
pub struct Header { pub label: String, pub pos: Pos2, pub count: Option<usize>, pub status: Option<Status> }

/// The git line of a project box (`git.rs`): what the repo needs.
#[derive(Clone, Debug, PartialEq)]
pub struct GitLine { pub branch: String, pub changed: usize, pub ahead: u32, pub behind: u32, /** false = the branch tracks no remote */ pub upstream: bool }

#[derive(Clone, Debug)]
pub struct ProjectBox { pub path: String, pub name: String, pub rect: Rect, pub needs: usize, pub working: usize, /** chats waiting on something that isn't you */ pub waiting: usize, pub finished: usize, pub planned: usize, pub selected: bool, /** None = not in a git repo (the box is `PROJ_H` high, else `GIT_H` more) */ pub git: Option<GitLine> }

#[derive(Clone, Debug)]
pub struct AreaBox { pub project: String, pub path: String, pub label: String, pub rect: Rect, pub count: usize, pub status: Status, /** input + output tokens of the area (0 = none saved) */ pub tokens: u64 }

#[derive(Clone, Debug)]
pub struct ChatBox {
    pub id: String,
    pub project: String,
    pub project_name: String,
    pub area: String,
    pub title: String,
    /// Topic path below the area ("" when the chat sits directly in it).
    pub part: String,
    pub status: Status,
    /// What it waits on, for the card's second line ("waiting on PR #50", "needs a decision · A or B"); "" = nothing.
    pub wait: String,
    /// It waits on something that isn't you: no "working" pulse, and its age is shown.
    pub waiting: bool,
    /// The last turn stopped early (out of tokens / limit hit or another API error), live or not: painted red.
    pub failed: bool,
    /// The ✕ that deletes the chat from the dashboard (finished or failed chats that aren't still running in a terminal).
    pub del: Option<Rect>,
    /// The ✕ that closes a live dashboard chat (stops its Claude process; the chat stays listed). Same corner as `del`, never both.
    pub close: Option<Rect>,
    pub cwd: String,
    /// claude.ai link of a live terminal session (context menu).
    pub remote: Option<String>,
    pub rect: Rect,
    /// Centre of the link dot on the card's left edge.
    pub dot: Pos2,
    pub age: String,
    pub tokens: Option<u64>,
    pub model: Option<String>,
    pub selected: bool,
    pub linked: bool,
    /// Files this chat touched that are still uncommitted (0 = none: no badge).
    pub changed: usize,
}

/// The "Happening now" card next to an active chat.
#[derive(Clone, Debug)]
pub struct NowBox { pub chat: String, pub rect: Rect, pub status: Status, pub icon: NowIcon, pub text: String, pub ask: Option<Ask> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind { Allow, Answer }
/// Inline button on a needs-you card: Allow (permission) or Answer (question).
#[derive(Clone, Debug)]
pub struct ActionButton { pub chat: String, pub rect: Rect, pub kind: ButtonKind, pub request_id: Option<String> }

#[derive(Clone, Debug)]
pub struct PlannedBox { pub project: String, pub project_name: String, pub area: String, pub part_id: u32, pub title: String, pub rect: Rect }

/// "2 planned · show" (collapsed) or "Hide planned" (open). Chats are never folded.
#[derive(Clone, Debug)]
pub struct FoldBox { pub project: String, pub rect: Rect, pub finished: usize, pub planned: usize, pub expanded: bool, pub label: String }

/// Thin line above a project's chat rows; click retracts / drops down all that project's chats.
#[derive(Clone, Debug)]
pub struct AreaBar { pub key: String, pub rect: Rect, pub count: usize, pub collapsed: bool }
pub const BAR_H: f32 = 10.0;
pub const BAR_COLLAPSED_H: f32 = 22.0;

/// "+ New chat" box at the bottom of a project's chat column (tree mode).
#[derive(Clone, Debug)]
pub struct NewBox { pub project: String, pub rect: Rect }

#[derive(Clone, Debug)]
pub struct QuietChip { pub project: String, pub name: String, pub rect: Rect }

/// A cubic bezier from `from` to `to` (control points already set), for glowing fibres and gold links.
#[derive(Clone, Debug)]
pub struct Fibre { pub from: Pos2, pub c1: Pos2, pub c2: Pos2, pub to: Pos2, pub kind: FibreKind }
impl Fibre {
    /// Point at t in 0..=1 (the painter moves the light along this).
    pub fn at(&self, t: f32) -> Pos2 {
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        pos2(a * self.from.x + b * self.c1.x + c * self.c2.x + d * self.to.x, a * self.from.y + b * self.c1.y + c * self.c2.y + d * self.to.y)
    }
}
fn s_fibre(a: Pos2, b: Pos2, kind: FibreKind) -> Fibre { let m = (a.x + b.x) / 2.0; Fibre { from: a, c1: pos2(m, a.y), c2: pos2(m, b.y), to: b, kind } }

#[derive(Clone, Debug)]
pub struct LinkRoute { pub a: String, pub b: String, pub route: Fibre, pub budget: u32, pub max_budget: u32 }

/// Gold dashed route between two chat cards' left edges, bulging left of both; `lane` shifts the bulge so links don't overlap.
pub fn link_route(a_left: Pos2, b_left: Pos2, lane: usize) -> Fibre {
    let bx = a_left.x.min(b_left.x) - 26.0 - ((a_left.y - b_left.y).abs() / 8.0).min(40.0) - lane as f32 * 9.0;
    Fibre { from: a_left, c1: pos2(bx, a_left.y), c2: pos2(bx, b_left.y), to: b_left, kind: FibreKind::Plan }
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub mode: Mode,
    pub size: Vec2,
    pub empty: bool,
    /// Chats exist but the bar filters hide all of them.
    pub no_match: bool,
    pub headers: Vec<Header>,
    pub projects: Vec<ProjectBox>,
    pub areas: Vec<AreaBox>,
    pub chats: Vec<ChatBox>,
    pub nows: Vec<NowBox>,
    pub planned: Vec<PlannedBox>,
    pub buttons: Vec<ActionButton>,
    pub folds: Vec<FoldBox>,
    pub news: Vec<NewBox>,
    /// Project key -> its topic (area) names, for the "Move to area" menu and the area edit entries. Filled in every mode.
    pub area_names: HashMap<String, Vec<String>>,
    pub bars: Vec<AreaBar>,
    pub quiet_head: Option<Pos2>,
    pub quiet: Vec<QuietChip>,
    pub fibres: Vec<Fibre>,
    pub links: Vec<LinkRoute>,
    /// Links whose chats aren't both on screen (folded away).
    pub links_hidden: usize,
    /// Status mode: planned cards beyond `DONE_CAP`.
    pub more_done: usize,
    link_pairs: HashSet<(String, String)>,
}

// ---------- state the UI keeps between frames
#[derive(Clone, Debug)]
pub struct Drag { pub from: String, pub start: Pos2, pub pos: Pos2 }

#[derive(Clone, Debug, Default)]
pub struct HomeState {
    pub mode: Mode,
    pub tab: Tab,
    /// Projects whose planned rows are shown.
    pub expanded: BTreeSet<String>,
    /// All chat rows shrunk to one line (header "Chats" menu).
    pub condensed: bool,
    /// Areas whose chats are retracted (key: project|area).
    pub collapsed: BTreeSet<String>,
    pub sel_chat: Option<String>,
    pub sel_project: Option<String>,
    pub sel_area: Option<String>,
    pub drag: Option<Drag>,
    /// Reply box text per chat, kept while the user looks at another chat.
    pub drafts: HashMap<String, String>,
    /// Bar filters (applied in `build`): search text, All / Needs me / Working, hide closed chats, one project only.
    pub search: String,
    pub filter: ChatFilter,
    pub hide_done: bool,
    pub project: Option<String>,
    /// Keyboard moved the selection: the tree scrolls this chat into view once, then clears it.
    pub scroll_to: Option<String>,
    /// The add / rename area dialog (drawn by home.rs).
    pub area_edit: Option<AreaEdit>,
    /// Activity tab: the changed-files diff being shown (chat, only the out-of-scope files) and its text once git has answered.
    pub diff: Option<(String, bool)>,
    pub diff_text: Option<String>,
    /// Terminal tab: the project's terminals (step 81 fills `items` from the backend; the demo fills them with canned sessions) and the view state of each.
    pub terms: crate::ui::terminal_view::TermsUi,
    /// The git popover of a project (opened from its git line; drawn by home.rs).
    pub git_pop: Option<GitPop>,
}

/// `anchor` = the git line on screen (set by the tree each frame it draws it); `msg` = the commit message being typed.
#[derive(Clone, Debug, PartialEq)]
pub struct GitPop { pub project: String, pub msg: String, pub anchor: Rect }

/// `path` None = a new area in `project`; Some = renaming that area. `text` is what the box holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AreaEdit { pub project: String, pub path: Option<String>, pub text: String }
impl HomeState {
    /// Search / status filter / hide-closed narrow the chats (the project filter alone does not).
    /// Search / status filter drop projects with no matching chat; hide-closed alone keeps every project listed.
    pub fn prunes(&self) -> bool { !self.search.trim().is_empty() || self.filter != ChatFilter::All }
    pub fn narrowed(&self) -> bool { !self.search.trim().is_empty() || self.filter != ChatFilter::All || self.hide_done }
    /// Does this chat pass the bar filters? (The project filter is applied on projects.)
    pub fn keeps(&self, s: &SessionView) -> bool {
        let q = self.search.trim().to_lowercase();
        if !q.is_empty() && !format!("{} {} {}", s.name, s.cwd, s.last_activity.as_deref().unwrap_or("")).to_lowercase().contains(&q) { return false; }
        if self.hide_done && !s.live && !s.is_our_chat { return false; }
        match self.filter { ChatFilter::All => true, ChatFilter::Need => status_of(s) == Status::Need, ChatFilter::Work => status_of(s) == Status::Work }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ChatFilter { #[default] All, Need, Work }

/// Everything the home view asks the app to do. State-only ones (`HomeState::apply`) never reach the backend.
#[derive(Clone, Debug, PartialEq)]
pub enum HomeAction {
    SelectChat(String),
    /// The inspector's "Chat" tab: select the chat and open its chat panel.
    OpenChat(String),
    SelectProject(String),
    SelectArea { project: String, area: String },
    /// A planned row was clicked: select its area and show the Plan tab.
    OpenPlan { project: String, area: String },
    SetTab(Tab),
    SetMode(Mode),
    SetCondensed(bool),
    /// Retract / drop down one project's chats (key from `AreaBar`).
    ToggleArea(String),
    ToggleFold(String),
    NewChat { project: Option<String> },
    Allow { chat: String, request_id: Option<String> },
    Deny { chat: String, request_id: Option<String> },
    /// Answer a question (from the inspector; the inline "Answer" button only selects the chat).
    Answer { chat: String, request_id: Option<String>, text: String },
    SendReply { chat: String, text: String },
    /// Remove a finished chat from the dashboard (stops it if it is ours; the transcript stays).
    DeleteChat(String),
    /// Stop a live dashboard chat's process (✕ on the row).
    CloseChat(String),
    OpenFolder(String),
    OpenUrl(String),
    /// Ask the app to open its rename-project window.
    RenameProject { path: String, name: String },
    RemoveProject(String),
    /// Reorder a project in the saved list: -1 up, +1 down, -2 top, +2 bottom.
    MoveProject { path: String, dir: i32 },
    /// Drag-reorder: put the project right before `before` (None = at the end).
    MoveProjectBefore { path: String, before: Option<String> },
    AddLink { a: String, b: String },
    RemoveLink { a: String, b: String },
    /// Open the add (`path` None) / rename area dialog. View-only.
    EditArea { project: String, path: Option<String> },
    TopicAdd { project: String, path: String },
    TopicRename { project: String, path: String, name: String },
    TopicMove { project: String, path: String, parent: String },
    TopicDelete { project: String, path: String },
    SetChatTopic { chat: String, project: String, path: String },
    /// Activity tab: show the `git diff` of what a chat changed (`out_of_scope`: only the files outside its step). Sets the view state and asks the backend.
    ShowDiff { chat: String, out_of_scope: bool },
    PlanAddPart { project: String, area: String, title: String },
    PlanRemovePart { project: String, area: String, id: u32 },
    PlanNextPart { project: String, area: String },
    /// Terminal tab: open a new terminal in a project's folder. Backend (step 81).
    NewTerm { project: String },
    /// Terminal tab: close (kill) a terminal. Backend (step 81).
    CloseTerm(String),
    /// Terminal tab: show this terminal. View-only.
    SelectTerm(String),
    /// Open / close a project's git popover. View-only.
    GitPop(String),
    /// A button of the git popover (fetch, commit, push, pull, merge). Backend.
    Git { project: String, op: crate::backend::GitOp },
}

impl HomeState {
    /// Apply an action that only changes the view. Returns true when it did (nothing more to do), false for backend actions.
    pub fn apply(&mut self, a: &HomeAction) -> bool {
        match a {
            HomeAction::SelectChat(id) | HomeAction::OpenChat(id) => { self.sel_chat = Some(id.clone()); self.sel_project = None; self.sel_area = None; true }
            HomeAction::SelectProject(p) => { self.sel_project = Some(p.clone()); self.sel_area = None; true }
            HomeAction::SelectArea { project, area } => { self.sel_project = Some(project.clone()); self.sel_area = Some(area.clone()); true }
            HomeAction::OpenPlan { project, area } => { self.sel_project = Some(project.clone()); self.sel_area = Some(area.clone()); self.tab = Tab::Plan; true }
            HomeAction::SetTab(t) => { self.tab = *t; true }
            HomeAction::SelectTerm(id) => { self.terms.sel = Some(id.clone()); true }
            HomeAction::GitPop(p) => { self.git_pop = if self.git_pop.as_ref().is_some_and(|g| g.project == *p) { None } else { Some(GitPop { project: p.clone(), msg: String::new(), anchor: Rect::NOTHING }) }; true }
            HomeAction::ShowDiff { chat, out_of_scope } => { self.diff = Some((chat.clone(), *out_of_scope)); self.diff_text = None; false }
            HomeAction::SetMode(m) => { self.mode = *m; true }
            HomeAction::SetCondensed(v) => { self.condensed = *v; true }
            HomeAction::ToggleArea(k) => { if !self.collapsed.remove(k) { self.collapsed.insert(k.clone()); } true }
            HomeAction::EditArea { project, path } => { self.area_edit = Some(AreaEdit { project: project.clone(), path: path.clone(), text: path.clone().unwrap_or_default() }); true }
            HomeAction::ToggleFold(p) => { if !self.expanded.remove(p) { self.expanded.insert(p.clone()); } true }
            _ => false,
        }
    }

    /// Keep a valid chat selected: when none, or it left the snapshot, pick the first needs-you, else working, else first chat.
    pub fn fix_selection(&mut self, snap: &Snapshot) {
        if self.sel_chat.as_ref().is_some_and(|id| snap.sessions.iter().any(|s| &s.session_id == id)) { return; }
        let pick = snap.sessions.iter().find(|s| status_of(s) == Status::Need).or_else(|| snap.sessions.iter().find(|s| status_of(s) == Status::Work)).or_else(|| snap.sessions.first());
        self.sel_chat = pick.map(|s| s.session_id.clone());
    }

    // ----- link drag: press on a chat's left dot, move, release on another chat (cancel = release elsewhere / Esc / lost focus)
    pub fn drag_begin(&mut self, l: &Layout, p: Pos2) -> bool {
        if let Hit::Dot(id) = l.hit(p) { let start = l.chats.iter().find(|c| c.id == id).map(|c| c.dot).unwrap_or(p); self.drag = Some(Drag { from: id, start, pos: p }); true } else { false }
    }
    pub fn drag_move(&mut self, p: Pos2) { if let Some(d) = &mut self.drag { d.pos = p; } }
    pub fn drag_cancel(&mut self) { self.drag = None; }
    /// Release: Some(AddLink) when over another, not yet linked chat. Always ends the drag.
    pub fn drag_end(&mut self, l: &Layout, p: Pos2) -> Option<HomeAction> {
        let d = self.drag.take()?;
        let to = l.drop_target(p, &d.from)?;
        Some(HomeAction::AddLink { a: d.from, b: to })
    }
    /// What to draw while dragging: (from, to, the chat that would be linked). `to` snaps to that chat's dot.
    pub fn drag_preview(&self, l: &Layout) -> Option<(Pos2, Pos2, Option<String>)> {
        let d = self.drag.as_ref()?;
        match l.drop_target(d.pos, &d.from) {
            Some(t) => { let dot = l.chats.iter().find(|c| c.id == t).map(|c| c.dot).unwrap_or(d.pos); Some((d.start, dot, Some(t))) }
            None => Some((d.start, d.pos, None)),
        }
    }
}

// ---------- hit-testing
/// The small "+ Area" button in a project box's bottom-right corner.
pub fn add_area_rect(r: Rect) -> Rect { Rect::from_min_size(pos2(r.max.x - 60.0, r.min.y + PROJ_H - 24.0), vec2(52.0, 18.0)) }
/// The git line: the strip below the `PROJ_H` part of a project box that has one.
pub fn git_rect(r: Rect) -> Rect { Rect::from_min_max(pos2(r.min.x, r.min.y + PROJ_H - 2.0), r.max) }

#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    None,
    Dot(String),
    Button(String, ButtonKind, Option<String>),
    Fold(String),
    New(String),
    AddArea(String),
    /// A project box's git line.
    Git(String),
    Delete(String),
    Close(String),
    Chat(String),
    Now(String),
    Planned { project: String, area: String, part_id: u32 },
    Area { project: String, area: String },
    Project(String),
    Quiet(String),
}

impl Layout {
    /// Drag-reorder of a project box released (or hovering) at layout y: Some((project to go before or None = end, y of the drop line)); None = no move.
    pub fn project_drop(&self, from: &str, y: f32) -> Option<(Option<String>, f32)> {
        let ps: Vec<&ProjectBox> = self.projects.iter().filter(|p| !p.path.is_empty()).collect();
        let i = ps.iter().position(|p| p.path == from)?;
        let j = ps.iter().position(|p| y < p.rect.center().y).unwrap_or(ps.len());
        if j == i || j == i + 1 { return None; }
        let line = if j < ps.len() { ps[j].rect.min.y - 4.0 } else { ps[j - 1].rect.max.y + 4.0 };
        Some((ps.get(j).map(|p| p.path.clone()), line))
    }
    pub fn hit(&self, p: Pos2) -> Hit {
        let dot = |c: &ChatBox| (c.dot - p).length() <= DOT_R;
        if let Some(c) = self.chats.iter().find(|c| dot(c)) { return Hit::Dot(c.id.clone()); }
        if let Some(b) = self.buttons.iter().find(|b| b.rect.contains(p)) { return Hit::Button(b.chat.clone(), b.kind, b.request_id.clone()); }
        if let Some(f) = self.folds.iter().find(|f| f.rect.contains(p)) { return Hit::Fold(f.project.clone()); }
        if let Some(n) = self.news.iter().find(|n| n.rect.contains(p)) { return Hit::New(n.project.clone()); }
        if let Some(c) = self.chats.iter().find(|c| c.del.is_some_and(|d| d.contains(p))) { return Hit::Delete(c.id.clone()); }
        if let Some(c) = self.chats.iter().find(|c| c.close.is_some_and(|d| d.contains(p))) { return Hit::Close(c.id.clone()); }
        if let Some(c) = self.chats.iter().find(|c| c.rect.contains(p)) { return Hit::Chat(c.id.clone()); }
        if let Some(n) = self.nows.iter().find(|n| n.rect.contains(p)) { return Hit::Now(n.chat.clone()); }
        if let Some(x) = self.planned.iter().find(|x| x.rect.contains(p)) { return Hit::Planned { project: x.project.clone(), area: x.area.clone(), part_id: x.part_id }; }
        if let Some(x) = self.projects.iter().find(|x| !x.path.is_empty() && add_area_rect(x.rect).contains(p)) { return Hit::AddArea(x.path.clone()); }
        if let Some(x) = self.projects.iter().find(|x| x.git.is_some() && git_rect(x.rect).contains(p)) { return Hit::Git(x.path.clone()); }
        if let Some(a) = self.areas.iter().find(|a| a.rect.contains(p)) { return Hit::Area { project: a.project.clone(), area: a.path.clone() }; }
        if let Some(x) = self.projects.iter().find(|x| x.rect.contains(p)) { return Hit::Project(x.path.clone()); }
        if let Some(q) = self.quiet.iter().find(|q| q.rect.contains(p)) { return Hit::Quiet(q.project.clone()); }
        Hit::None
    }

    pub fn linked(&self, a: &str, b: &str) -> bool { self.link_pairs.contains(&pair(a, b)) }

    /// The chat a drag released at `p` would link to `from`: another chat (its card or its Now card), not already linked.
    pub fn drop_target(&self, p: Pos2, from: &str) -> Option<String> {
        match self.hit(p) {
            Hit::Chat(id) | Hit::Now(id) | Hit::Button(id, _, _) if id != from && !self.linked(from, &id) => Some(id),
            Hit::Dot(id) if id != from && !self.linked(from, &id) => Some(id),
            _ => None,
        }
    }

    /// What a plain click on `p` does (None = nothing).
    pub fn click(&self, p: Pos2) -> Option<HomeAction> { self.action_for(&self.hit(p)) }

    pub fn action_for(&self, h: &Hit) -> Option<HomeAction> {
        Some(match h {
            Hit::None | Hit::Dot(_) => return None,
            Hit::Button(chat, ButtonKind::Allow, rid) => HomeAction::Allow { chat: chat.clone(), request_id: rid.clone() },
            Hit::Button(chat, ButtonKind::Answer, _) => HomeAction::SelectChat(chat.clone()),
            Hit::Fold(p) => HomeAction::ToggleFold(p.clone()),
            Hit::New(p) => HomeAction::NewChat { project: Some(p.clone()) },
            Hit::AddArea(p) => HomeAction::EditArea { project: p.clone(), path: None },
            Hit::Git(p) => HomeAction::GitPop(p.clone()),
            Hit::Delete(id) => HomeAction::DeleteChat(id.clone()),
            Hit::Close(id) => HomeAction::CloseChat(id.clone()),
            Hit::Chat(id) | Hit::Now(id) => HomeAction::SelectChat(id.clone()),
            Hit::Planned { project, area, .. } => HomeAction::OpenPlan { project: project.clone(), area: area.clone() },
            Hit::Area { project, area } => HomeAction::SelectArea { project: project.clone(), area: area.clone() },
            Hit::Project(p) | Hit::Quiet(p) => HomeAction::SelectProject(p.clone()),
        })
    }

    pub fn chat(&self, id: &str) -> Option<&ChatBox> { self.chats.iter().find(|c| c.id == id) }
    /// Visible chats in the order J/K walk them: tree = top to bottom as drawn (folded areas have no rows); status = column by column.
    pub fn chat_order(&self) -> Vec<String> {
        let mut v: Vec<&ChatBox> = self.chats.iter().collect();
        if self.mode == Mode::Status { v.sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x).then(a.rect.min.y.total_cmp(&b.rect.min.y))); }
        v.into_iter().map(|c| c.id.clone()).collect()
    }
}

fn pair(a: &str, b: &str) -> (String, String) { if a <= b { (a.into(), b.into()) } else { (b.into(), a.into()) } }

// ---------- building
struct Item<'a> { s: &'a SessionView, status: Status, area: String, part: String }

fn split_topic(topic: &str) -> (String, String) {
    let t = crate::topics::normalize(topic);
    match t.split_once('/') { Some((a, r)) => (a.to_string(), r.to_string()), None => (t, String::new()) }
}

/// Stable order (newest start first, id breaks ties): never depends on status or activity, so chats stay put while they work.
fn rank_key(i: &Item) -> (i64, String) { (-(i.s.started_at as i64), i.s.session_id.clone()) }

/// Build the layout. `asks` = real pending requests by chat id (may be empty: the activity line is parsed instead).
/// `avail_w` (the tree's width) sets the column gaps in tree mode and the column width in status mode.
pub fn build(snap: &Snapshot, asks: &HashMap<String, Ask>, st: &HomeState, avail_w: f32, now_ms: f64) -> Layout {
    let mut l = Layout { mode: st.mode, ..Default::default() };
    // project key -> (name, items); "" = chats outside every project
    let mut order: Vec<(String, String)> = snap.projects.iter().map(|p| (p.path.clone(), p.name.clone())).collect();
    let mut by_proj: HashMap<String, Vec<Item>> = HashMap::new();
    for s in snap.sessions.iter().filter(|s| st.keeps(s)) {
        let key = crate::backend::project_key(&snap.projects, &s.cwd).unwrap_or_default();
        let (area, part) = split_topic(snap.chat_topics.get(&s.session_id).map(|s| s.as_str()).unwrap_or(""));
        by_proj.entry(key).or_default().push(Item { s, status: status_of(s), area, part });
    }
    if by_proj.contains_key("") { order.push((String::new(), "Other".into())); }
    if let Some(pf) = &st.project { order.retain(|(k, _)| k == pf); }
    let narrowed = st.prunes();
    if narrowed { order.retain(|(k, _)| by_proj.get(k).is_some_and(|v| !v.is_empty())); }
    for lk in &snap.links { l.link_pairs.insert(pair(&lk.a, &lk.b)); }
    let linked_ids: HashSet<&str> = snap.links.iter().flat_map(|k| [k.a.as_str(), k.b.as_str()]).collect();
    for items in by_proj.values_mut() { items.sort_by_key(rank_key); }
    let none = order.iter().all(|(k, _)| by_proj.get(k).is_none_or(|v| v.is_empty()));
    l.no_match = none && (narrowed || st.project.is_some()) && !snap.sessions.is_empty();
    l.empty = none && !l.no_match && snap.plans.projects.is_empty();

    for p in &snap.projects { l.area_names.insert(p.path.clone(), snap.topics.roots(&p.path).iter().map(|n| n.name.clone()).collect()); }
    let ctx = Ctx { snap, asks, st, now_ms, linked: &linked_ids };
    match st.mode { Mode::Tree => tree(&mut l, &ctx, &order, &by_proj, avail_w), Mode::Status => status(&mut l, &ctx, &order, &by_proj, avail_w) }
    for a in &mut l.areas { if !a.path.is_empty() { a.tokens = snap.tokens.area_total(&a.project, &a.path); } }

    // gold links between visible chats
    let mut lanes: Vec<(f32, f32, usize)> = vec![]; // (y_min, y_max, lane) of links placed so far
    for lk in &snap.links {
        match (l.chat(&lk.a), l.chat(&lk.b)) {
            (Some(a), Some(b)) => {
                let (pa, pb) = (pos2(a.rect.min.x, a.rect.center().y), pos2(b.rect.min.x, b.rect.center().y));
                let (y0, y1) = (pa.y.min(pb.y) - 4.0, pa.y.max(pb.y) + 4.0);
                let lane = (0..).find(|n| !lanes.iter().any(|(a0, a1, ln)| ln == n && y0 <= *a1 && *a0 <= y1)).unwrap_or(0);
                lanes.push((y0, y1, lane));
                let route = link_route(pa, pb, lane); l.links.push(LinkRoute { a: lk.a.clone(), b: lk.b.clone(), route, budget: lk.budget, max_budget: lk.max_budget }); }
            _ => l.links_hidden += 1,
        }
    }
    l
}
struct Ctx<'a> { snap: &'a Snapshot, asks: &'a HashMap<String, Ask>, st: &'a HomeState, now_ms: f64, linked: &'a HashSet<&'a str> }

fn chat_box(c: &Ctx, it: &Item, project: &str, pname: &str, rect: Rect) -> ChatBox {
    let s = it.s;
    let failed = s.level == Level::Failed || c.snap.stopped_early.contains(&s.session_id);
    let waiting = matches!(s.wait, Wait::On(_));
    ChatBox {
        wait: if s.live && !failed { s.wait.line() } else { String::new() }, waiting,
        id: s.session_id.clone(), project: project.into(), project_name: pname.into(), area: it.area.clone(), title: s.name.clone(), part: it.part.clone(),
        status: it.status, failed, rect, dot: pos2(rect.min.x, rect.center().y), del: del_rect(s, it.status, failed, rect, c.st.condensed), close: close_rect(s, it.status, failed, rect, c.st.condensed), cwd: s.cwd.clone(), remote: s.remote_url.clone(),
        age: age_label(c.now_ms, s.last_ts, it.status == Status::Work && !waiting), tokens: s.tokens_total.or(s.tokens_today.map(|(a, b)| a + b)), model: s.model.clone(),
        selected: c.st.sel_chat.as_deref() == Some(&s.session_id), linked: c.linked.contains(s.session_id.as_str()), changed: c.snap.uncommitted.get(&s.session_id).copied().unwrap_or(0),
    }
}

pub const DEL_W: f32 = 18.0;
/// Where a chat's delete ✕ sits (bottom-right corner), when it can be deleted: any finished chat, or one stopped early unless it is
/// still open in a terminal (that one counts as needing you, so a delete wouldn't stick).
fn del_rect(s: &SessionView, st: Status, failed: bool, rect: Rect, condensed: bool) -> Option<Rect> {
    let can = st == Status::Done || (s.live && s.level == Level::Ready) || (failed && (s.is_our_chat || !s.live)); // Ready = its turn is over, also when it waits on something
    let dy = if condensed { (rect.height() - DEL_W) / 2.0 } else { 4.0 };
    can.then(|| Rect::from_min_size(pos2(rect.max.x - DEL_W - 6.0, rect.max.y - DEL_W - dy), vec2(DEL_W, DEL_W)))
}

/// Where the close ✕ sits: a live chat run by this dashboard that has no delete ✕.
fn close_rect(s: &SessionView, st: Status, failed: bool, rect: Rect, condensed: bool) -> Option<Rect> {
    if !(s.is_our_chat && s.live) || del_rect(s, st, failed, rect, condensed).is_some() { return None; }
    let dy = if condensed { (rect.height() - DEL_W) / 2.0 } else { 4.0 };
    Some(Rect::from_min_size(pos2(rect.max.x - DEL_W - 6.0, rect.max.y - DEL_W - dy), vec2(DEL_W, DEL_W)))
}

fn ask_of(c: &Ctx, s: &SessionView) -> Ask { c.asks.get(&s.session_id).cloned().unwrap_or_else(|| derive_ask(s)) }

fn now_text(c: &Ctx, s: &SessionView) -> String {
    c.snap.last_action.get(&s.session_id).cloned().or_else(|| s.last_activity.clone()).unwrap_or_default()
}

fn button_for(chat: &str, rect: Rect, ask: &Ask) -> ActionButton {
    let r = Rect::from_min_size(pos2(rect.max.x - BTN_W - 8.0, rect.center().y - BTN_H / 2.0), vec2(BTN_W, BTN_H));
    ActionButton { chat: chat.into(), rect: r, kind: if ask.kind == AskKind::Permission { ButtonKind::Allow } else { ButtonKind::Answer }, request_id: ask.request_id.clone() }
}

fn worst(a: Status, b: Status) -> Status { if a.rank() <= b.rank() { a } else { b } }
fn fibre_kind(s: Status) -> FibreKind { match s { Status::Need => FibreKind::Need, Status::Work => FibreKind::Work, Status::Wait | Status::Done => FibreKind::Done, Status::Planned => FibreKind::Plan } }

/// Todo plan parts of a project as (area first segment, part id, title), in plan order.
fn planned_parts(snap: &Snapshot, project: &str) -> Vec<(String, u32, String)> {
    let mut v = vec![];
    if let Some(m) = snap.plans.projects.get(project) {
        for (area, parts) in m {
            let a = area.split('/').next().unwrap_or("").to_string();
            for p in parts { if p.state == crate::plan::PartState::Todo { v.push((a.clone(), p.id, p.title.clone())); } }
        }
    }
    v.sort_by_key(|x| x.1);
    v
}

/// Gap between the three columns: equal gaps that stretch with the free width and squeeze down to GAP_MIN (the tree then scrolls).
pub fn col_gap(avail_w: f32) -> f32 { ((avail_w - 28.0 - 2.0 * X_P - W_P - W_A - W_C) / 2.0).clamp(GAP_MIN, GAP_MAX) }
/// Narrowest the tree gets without scrolling: what the chat/inspector panel must leave it.
pub fn tree_min_width(mode: Mode) -> f32 { match mode { Mode::Tree => 2.0 * X_P + W_P + W_A + W_C + 2.0 * GAP_MIN, Mode::Status => 2.0 * X_P + 3.0 * 220.0 + 2.0 * STATUS_GAP } }
const GAP_MIN: f32 = 40.0;
const GAP_MAX: f32 = 260.0;

fn tree(l: &mut Layout, c: &Ctx, order: &[(String, String)], by_proj: &HashMap<String, Vec<Item>>, avail_w: f32) {
    let gap = col_gap(avail_w);
    let xa = X_P + W_P + gap;
    let xc = xa + W_A + gap;
    for (label, x) in [("Projects", X_P), ("Areas", xa), ("Chats", xc)] { l.headers.push(Header { label: label.into(), pos: pos2(x, 12.0), count: None, status: None }); }
    let (chat_h, row_h) = if c.st.condensed { (CHAT_H_C, ROW_H_C) } else { (CHAT_H, ROW_H) };
    let mut y = TOP;
    let quiet: Vec<(&str, &str)> = vec![];
    for (key, name) in order {
        let empty: Vec<Item> = vec![];
        let items = by_proj.get(key).unwrap_or(&empty);
        let parts = planned_parts(c.snap, key);
        let expanded = c.st.expanded.contains(key);
        let selected = c.st.sel_project.as_deref() == Some(key.as_str()) || items.iter().any(|i| c.st.sel_chat.as_deref() == Some(&i.s.session_id) && i.status.active());
        // Every project is on the tree, also one without chats, so "+ New chat" is always next to it.

        // areas in topic order, then anything unknown, then General
        let mut areas: Vec<String> = c.snap.topics.roots(key).iter().map(|n| n.name.clone()).collect();
        for a in items.iter().map(|i| i.area.clone()).chain(parts.iter().map(|p| p.0.clone())) { if !a.is_empty() && !areas.iter().any(|x| x.eq_ignore_ascii_case(&a)) { areas.push(a); } }
        areas.push(String::new());
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);

        let y0 = y;
        let (mut first_cy, mut last_cy) = (None::<f32>, 0.0f32);
        let mut finished = 0usize;
        let (mut needs, mut working, mut waiting) = (0usize, 0usize, 0usize);
        for it in items { match it.status { Status::Need => needs += 1, Status::Work => working += 1, Status::Wait => waiting += 1, _ => finished += 1 } }
        let n_planned = parts.len();
        // one retract / drop-down bar per project, above all its chats
        let collapsed = !items.is_empty() && c.st.collapsed.contains(&format!("{key}|*"));
        if !items.is_empty() {
            let bh = if collapsed { BAR_COLLAPSED_H } else { BAR_H };
            let rect = Rect::from_min_size(pos2(xc, y), vec2(W_C, bh));
            if collapsed {
                first_cy = Some(rect.center().y);
                last_cy = rect.center().y;
            }
            l.bars.push(AreaBar { key: format!("{key}|*"), rect, count: items.len(), collapsed });
            y += bh + 3.0;
        }
        for area in &areas {
            let mut st_area: Option<Status> = None;
            let mut rows: Vec<f32> = vec![]; // centre y of each row in this area
            for it in items.iter().filter(|i| !collapsed && same(&i.area, area)) {
                let rect = Rect::from_min_size(pos2(xc, y), vec2(W_C, chat_h));
                let cb = chat_box(c, it, key, name, rect);
                st_area = Some(st_area.map_or(it.status, |s| worst(s, it.status)));
                rows.push(rect.center().y);
                l.chats.push(cb);
                y += row_h;
            }
            if expanded && !collapsed {
                for (pa, id, title) in parts.iter().filter(|p| same(&p.0, area)) {
                    let rect = Rect::from_min_size(pos2(xc, y), vec2(W_C, chat_h));
                    l.planned.push(PlannedBox { project: key.clone(), project_name: name.clone(), area: pa.clone(), part_id: *id, title: title.clone(), rect });
                    st_area = Some(st_area.map_or(Status::Planned, |s| worst(s, Status::Planned)));
                    rows.push(rect.center().y);
                    y += row_h;
                }
            }
            if rows.is_empty() {
                // A real area with no chats yet (just added): a bare box so it can be renamed, deleted and picked.
                if area.is_empty() || collapsed || c.st.narrowed() || items.iter().any(|i| same(&i.area, area)) { continue; }
                let arect = Rect::from_min_size(pos2(xa, y), vec2(W_A, AREA_H));
                l.areas.push(AreaBox { project: key.clone(), path: area.clone(), label: area.clone(), rect: arect, count: 0, status: Status::Done, tokens: 0 });
                first_cy.get_or_insert(arect.center().y);
                last_cy = arect.center().y;
                y += AREA_H + 6.0;
                continue;
            }
            let cy = (rows[0] + rows[rows.len() - 1]) / 2.0;
            let arect = Rect::from_center_size(pos2(xa + W_A / 2.0, cy), vec2(W_A, AREA_H));
            let count = items.iter().filter(|i| same(&i.area, area)).count();
            let astatus = st_area.unwrap_or(Status::Done);
            let label = if area.is_empty() { "Unfiled".to_string() } else { area.clone() };
            let apath = area.clone();
            for rcy in &rows { l.fibres.push(s_fibre(pos2(arect.max.x, cy), pos2(xc, *rcy), FibreKind::Done)); }
            l.areas.push(AreaBox { project: key.clone(), path: apath, label, rect: arect, count, status: astatus, tokens: 0 });
            first_cy.get_or_insert(rows[0]);
            last_cy = rows[rows.len() - 1];
        }
        // bottom row: the planned fold (left) and "+ New chat" (right; not for chats outside every project)
        let show_fold = n_planned > 0;
        let show_new = !key.is_empty();
        let fold_cy;
        if show_fold || show_new {
            let row = Rect::from_min_size(pos2(xc, y + 2.0), vec2(W_C, FOLD_H));
            fold_cy = row.center().y;
            if show_new { l.news.push(NewBox { project: key.clone(), rect: Rect::from_min_size(pos2(row.max.x - NEW_W, row.min.y), vec2(NEW_W, FOLD_H)) }); }
            if show_fold {
                let fw = if show_new { W_C - NEW_W - 8.0 } else { W_C };
                let label = if expanded { "Hide planned".to_string() } else { format!("{n_planned} planned · show") };
                l.folds.push(FoldBox { project: key.clone(), rect: Rect::from_min_size(row.min, vec2(fw, FOLD_H)), finished, planned: n_planned, expanded, label });
            }
            y += FOLD_H + 6.0;
        } else { fold_cy = y; }
        let pcy = match first_cy { Some(f) => (f + last_cy) / 2.0, None => fold_cy };
        let git = c.snap.git.get(key).map(|g| GitLine { branch: g.branch.clone(), changed: g.changed(), ahead: g.ahead, behind: g.behind, upstream: g.upstream });
        let mut prect = Rect::from_center_size(pos2(X_P + W_P / 2.0, pcy), vec2(W_P, PROJ_H + if git.is_some() { GIT_H } else { 0.0 }));
        if prect.min.y < y0 { prect = prect.translate(vec2(0.0, y0 - prect.min.y)); }
        y = y.max(prect.max.y);
        l.projects.push(ProjectBox { path: key.clone(), name: name.clone(), rect: prect, needs, working, waiting, finished, planned: n_planned, selected, git });
        y += GAP;
    }
    // area -> chat fibres coloured by their chat; project -> area fibres by the area's status
    recolor_tree_fibres(l, xc);
    for a in &l.areas { if let Some(p) = l.projects.iter().find(|p| p.path == a.project) { l.fibres.push(s_fibre(pos2(p.rect.max.x, p.rect.center().y), pos2(a.rect.min.x, a.rect.center().y), fibre_kind(a.status))); } }

    // quiet projects as chips along the bottom
    let width = xc + W_C - X_P;
    if !quiet.is_empty() {
        l.quiet_head = Some(pos2(X_P, y + 4.0));
        let (mut x, mut cy) = (X_P, y + 28.0);
        for (k, n) in &quiet {
            let w = (n.chars().count() as f32 * 7.0 + 24.0).min(220.0);
            if x + w > X_P + width && x > X_P { x = X_P; cy += CHIP_H + 8.0; }
            l.quiet.push(QuietChip { project: (*k).into(), name: (*n).into(), rect: Rect::from_min_size(pos2(x, cy), vec2(w, CHIP_H)) });
            x += w + 8.0;
        }
        y = cy + CHIP_H;
    }
    l.size = vec2(xc + W_C + X_P, y + 40.0);
}

/// The area->row fibres were pushed with a placeholder kind: set each from the card at its right end.
fn recolor_tree_fibres(l: &mut Layout, xc: f32) {
    let rows: Vec<(f32, FibreKind)> = l.chats.iter().map(|c| (c.rect.center().y, fibre_kind(c.status))).chain(l.planned.iter().map(|p| (p.rect.center().y, FibreKind::Plan))).collect();
    for f in &mut l.fibres {
        if f.to.x == xc { if let Some((_, k)) = rows.iter().find(|(y, _)| (*y - f.to.y).abs() < 0.01) { f.kind = *k; } }
    }
}

fn status(l: &mut Layout, c: &Ctx, order: &[(String, String)], by_proj: &HashMap<String, Vec<Item>>, avail_w: f32) {
    let cw = ((avail_w - 2.0 * X_P - 2.0 * STATUS_GAP) / 3.0).clamp(220.0, 320.0);
    let col_x = |i: usize| X_P + i as f32 * (cw + STATUS_GAP);
    let cols = [(Status::Need, "Needs you"), (Status::Work, "Working & waiting"), (Status::Done, "Done & planned")];
    let (card_h, step) = if c.st.condensed { (STATUS_CARD_H_C, STATUS_STEP_C) } else { (STATUS_CARD_H, STATUS_STEP) };
    let mut ys = [46.0f32; 3];
    let mut counts = [0usize; 3];
    // per project, in order: its cards as (project index order, column, rect) for the threads
    let mut seq: HashMap<String, Vec<(usize, Rect)>> = HashMap::new();
    let col_of = |s: Status| match s { Status::Need => 0, Status::Work | Status::Wait => 1, _ => 2 };
    let mut done_n = 0usize;
    for (key, name) in order {
        let empty: Vec<Item> = vec![];
        let items = by_proj.get(key).unwrap_or(&empty);
        for it in items {
            let ci = col_of(it.status);
            counts[ci] += 1;
            let rect = Rect::from_min_size(pos2(col_x(ci), ys[ci]), vec2(cw, card_h));
            ys[ci] += step;
            let cb = chat_box(c, it, key, name, rect);
            if it.status == Status::Need && it.s.level != Level::Failed { let a = ask_of(c, it.s); l.buttons.push(button_for(&it.s.session_id, rect, &a)); }
            seq.entry(key.clone()).or_default().push((ci, rect));
            l.chats.push(cb);
        }
        for (_, id, title) in planned_parts(c.snap, key) {
            counts[2] += 1;
            if done_n >= DONE_CAP { l.more_done += 1; continue; }
            done_n += 1;
            let rect = Rect::from_min_size(pos2(col_x(2), ys[2]), vec2(cw, card_h));
            ys[2] += step;
            l.planned.push(PlannedBox { project: key.clone(), project_name: name.clone(), area: String::new(), part_id: id, title, rect });
            seq.entry(key.clone()).or_default().push((2, rect));
        }
    }
    for (i, (s, label)) in cols.iter().enumerate() { l.headers.push(Header { label: (*label).into(), pos: pos2(col_x(i), 12.0), count: Some(counts[i]), status: Some(*s) }); }
    // thin threads between one project's consecutive cards that sit in different columns
    for (_, v) in seq.iter() {
        for w in v.windows(2) {
            let ((ca, a), (cb, b)) = (w[0], w[1]);
            if ca == cb { continue; }
            let (from, to) = if b.min.x > a.min.x { (pos2(a.max.x, a.center().y), pos2(b.min.x, b.center().y)) } else { (pos2(a.min.x, a.center().y), pos2(b.max.x, b.center().y)) };
            l.fibres.push(s_fibre(from, to, FibreKind::Thread));
        }
    }
    let h = ys.iter().cloned().fold(0.0, f32::max);
    l.size = vec2(col_x(2) + cw + X_P, h + 40.0);
}

#[cfg(test)]
mod tests {
    #[test]
    fn project_drop_positions() {
        let mut l = Layout::default();
        for (i, n) in ["a", "b", "c"].iter().enumerate() {
            l.projects.push(ProjectBox { path: n.to_string(), name: n.to_string(), rect: Rect::from_min_size(pos2(0.0, i as f32 * 100.0), vec2(200.0, 80.0)), needs: 0, waiting: 0, working: 0, finished: 0, planned: 0, selected: false, git: None });
        }
        assert_eq!(l.project_drop("a", 140.0).map(|x| x.0), Some(Some("c".into())));
        assert_eq!(l.project_drop("a", 500.0).map(|x| x.0), Some(None));
        assert_eq!(l.project_drop("c", -10.0).map(|x| x.0), Some(Some("a".into())));
        assert_eq!(l.project_drop("b", 60.0), None, "stays put above itself");
        assert_eq!(l.project_drop("b", 160.0), None, "stays put just below itself");
        assert_eq!(l.project_drop("zz", 0.0), None);
    }
    use super::*;
    use crate::home_demo;

    fn demo() -> (Snapshot, HashMap<String, Ask>) { (home_demo::demo_snapshot(), home_demo::demo_asks()) }
    fn tree_layout(st: &HomeState) -> (Snapshot, Layout) { let (s, a) = demo(); let l = build(&s, &a, st, 1600.0, home_demo::NOW); (s, l) }
    fn no_overlap(rects: &[Rect]) {
        for (i, a) in rects.iter().enumerate() { for b in &rects[i + 1..] { assert!(!a.shrink(0.5).intersects(b.shrink(0.5)), "overlap {a:?} {b:?}"); } }
    }

    #[test]
    fn area_editing_hits_and_empty_areas() {
        let (mut s, a) = demo();
        let proj = s.projects[0].path.clone();
        std::sync::Arc::make_mut(&mut s.topics).add(&proj, "Brand New Area").unwrap();
        let st = HomeState::default();
        let l = build(&s, &a, &st, 1600.0, home_demo::NOW);
        let ab = l.areas.iter().find(|x| x.project == proj && x.path == "Brand New Area").expect("empty area is on the tree");
        assert_eq!(ab.count, 0);
        assert!(l.area_names[&proj].iter().any(|n| n == "Brand New Area"));
        let rects: Vec<Rect> = l.areas.iter().map(|x| x.rect).collect();
        no_overlap(&rects);
        let pb = l.projects.iter().find(|p| p.path == proj).unwrap();
        let c = add_area_rect(pb.rect).center();
        assert_eq!(l.hit(c), Hit::AddArea(proj.clone()));
        let act = l.click(c).unwrap();
        assert_eq!(act, HomeAction::EditArea { project: proj.clone(), path: None });
        let mut st2 = HomeState::default();
        assert!(st2.apply(&act));
        assert_eq!(st2.area_edit.as_ref().map(|e| (e.project.as_str(), e.path.clone(), e.text.as_str())), Some((proj.as_str(), None, "")));
        assert!(st2.apply(&HomeAction::EditArea { project: proj.clone(), path: Some("X".into()) }));
        assert_eq!(st2.area_edit.unwrap().text, "X");
        // narrowing the chats hides empty areas
        let st3 = HomeState { search: "zzzz".into(), ..Default::default() };
        assert!(build(&s, &a, &st3, 1600.0, home_demo::NOW).areas.iter().all(|x| x.count > 0));
    }

    #[test]
    fn demo_scale_is_real() {
        let (s, _) = demo();
        assert_eq!(s.projects.len(), 14);
        assert_eq!(s.sessions.len(), 21, "~19+ chats");
        let beyond = s.projects.iter().find(|p| p.name == "Beyond").unwrap();
        assert_eq!(s.sessions.iter().filter(|x| crate::backend::project_key(&s.projects, &x.cwd).as_deref() == Some(&beyond.path)).count(), 11);
    }

    #[test]
    fn tree_columns_and_fold() {
        let (s, l) = tree_layout(&HomeState::default());
        assert!(!l.empty);
        // every chat stays (finished ones too, until deleted); only planned parts are folded
        let active = s.sessions.iter().filter(|x| status_of(x).active()).count();
        assert_eq!(l.chats.len(), s.sessions.len());
        assert!(l.chats.iter().any(|c| c.status == Status::Done));
        assert!(active > 0 && l.nows.is_empty() && l.buttons.is_empty(), "no Happening now column");
        assert!(l.planned.is_empty());
        // every project is on the tree (also those without chats), none are chips
        let with_chats = s.projects.iter().filter(|p| s.sessions.iter().any(|x| crate::backend::project_key(&s.projects, &x.cwd).as_deref() == Some(&p.path))).count();
        assert!(l.quiet.is_empty() && with_chats <= 14);
        assert_eq!(l.projects.len(), 14);
        let beyond = l.projects.iter().find(|p| p.name == "Beyond").unwrap();
        let fold = l.folds.iter().find(|f| f.project == beyond.path).unwrap();
        assert!(fold.label.ends_with("planned · show") && !fold.label.contains("finished"), "{}", fold.label);
        // every shown project (not "Other") gets a "+ New chat" box that opens a new chat there
        assert_eq!(l.news.len(), l.projects.iter().filter(|p| !p.path.is_empty()).count());
        let nb = l.news.iter().find(|n| n.project == beyond.path).unwrap();
        assert_eq!(l.click(nb.rect.center()), Some(HomeAction::NewChat { project: Some(beyond.path.clone()) }));
        assert!(nb.rect.min.x >= fold.rect.max.x);
        // columns stay in their x ranges and rows do not overlap
        assert!(col_gap(1600.0) > col_gap(1000.0) && col_gap(300.0) == GAP_MIN, "gaps stretch with width and squeeze to the minimum");
        assert!(l.chats.iter().all(|c| c.rect.min.x == X_P + W_P + 2.0 * col_gap(1600.0) + W_A && c.rect.width() == W_C));
        let mut rects: Vec<Rect> = l.chats.iter().map(|c| c.rect).collect();
        rects.extend(l.folds.iter().map(|f| f.rect));
        rects.extend(l.news.iter().map(|n| n.rect));
        rects.extend(l.projects.iter().map(|p| p.rect));
        rects.extend(l.areas.iter().map(|a| a.rect));
        rects.extend(l.quiet.iter().map(|q| q.rect));
        no_overlap(&rects);
        rects.extend(l.chats.iter().filter_map(|c| c.del.or(c.close)));
        // everything inside the content size
        assert!(rects.iter().all(|r| r.max.y <= l.size.y && r.max.x <= l.size.x));
        // an area is centred on its rows
        for a in &l.areas {
            let rows: Vec<&ChatBox> = l.chats.iter().filter(|c| c.project == a.project && c.area.eq_ignore_ascii_case(&a.path)).collect();
            if rows.is_empty() { continue; }
            let mid = (rows[0].rect.center().y + rows[rows.len() - 1].rect.center().y) / 2.0;
            assert!((a.rect.center().y - mid).abs() < 0.01);
        }
    }

    #[test]
    fn filters_narrow_the_tree() {
        let (s, all) = tree_layout(&HomeState::default());
        let b = |st: &HomeState| build(&s, &HashMap::new(), st, 1400.0, 0.0);
        // Needs me: only needing chats, only projects that have one
        let l = b(&HomeState { filter: ChatFilter::Need, ..Default::default() });
        assert!(!l.chats.is_empty() && l.chats.iter().all(|c| c.status == Status::Need));
        assert!(l.projects.iter().filter(|p| !p.path.is_empty()).all(|p| l.chats.iter().any(|c| c.project == p.path)));
        // Working
        let l = b(&HomeState { filter: ChatFilter::Work, ..Default::default() });
        assert!(l.chats.iter().all(|c| c.status == Status::Work));
        // hide closed
        let mut s2 = s.clone(); for x in &mut s2.sessions { x.is_our_chat = false; } // dashboard chats stay (as in the classic list)
        let l = build(&s2, &HashMap::new(), &HomeState { hide_done: true, ..Default::default() }, 1400.0, 0.0);
        assert!(!l.chats.is_empty() && l.chats.len() < all.chats.len() && l.chats.iter().all(|c| s2.sessions.iter().any(|x| x.session_id == c.id && x.live)));
        // project filter: one project, its chats all there
        let beyond = s.projects.iter().find(|p| p.name == "Beyond").unwrap().path.clone();
        let l = b(&HomeState { project: Some(beyond.clone()), ..Default::default() });
        assert!(l.projects.iter().all(|p| p.path == beyond) && !l.chats.is_empty() && l.chats.iter().all(|c| c.project == beyond));
        // search: matches a name, case-insensitive; nonsense -> no_match
        let name = all.chats[0].title.clone();
        let l = b(&HomeState { search: name.to_uppercase(), ..Default::default() });
        assert!(l.chats.iter().any(|c| c.title == name) && l.chats.len() < all.chats.len());
        let l = b(&HomeState { search: "zzqxj-no-such-chat".into(), ..Default::default() });
        assert!(l.chats.is_empty() && l.no_match && !l.empty);
    }

    #[test]
    fn chat_order_follows_the_tree() {
        let (_, l) = tree_layout(&HomeState::default());
        let ys: Vec<f32> = l.chat_order().iter().map(|id| l.chat(id).unwrap().rect.min.y).collect();
        assert_eq!(ys.len(), l.chats.len());
        assert!(ys.windows(2).all(|w| w[0] <= w[1]), "top to bottom");
    }

    #[test]
    fn expanding_shows_finished_and_planned() {
        let (s0, _) = tree_layout(&HomeState::default());
        let beyond = s0.projects.iter().find(|p| p.name == "Beyond").unwrap().path.clone();
        let mut st = HomeState::default();
        assert!(st.apply(&HomeAction::ToggleFold(beyond.clone())));
        let (s, l) = tree_layout(&st);
        let n = s.sessions.iter().filter(|x| crate::backend::project_key(&s.projects, &x.cwd).as_deref() == Some(&beyond)).count();
        assert_eq!(l.chats.iter().filter(|c| c.project == beyond).count(), n, "all 11 Beyond chats");
        assert!(!l.planned.is_empty());
        assert_eq!(l.folds.iter().find(|f| f.project == beyond).unwrap().label, "Hide planned");
        let mut rects: Vec<Rect> = l.chats.iter().map(|c| c.rect).chain(l.planned.iter().map(|p| p.rect)).chain(l.folds.iter().map(|f| f.rect)).chain(l.projects.iter().map(|p| p.rect)).chain(l.areas.iter().map(|a| a.rect)).collect();
        rects.extend(l.quiet.iter().map(|q| q.rect));
        no_overlap(&rects);
        // toggling back folds again
        st.apply(&HomeAction::ToggleFold(beyond.clone()));
        assert!(st.expanded.is_empty());
    }

    #[test]
    fn project_without_chats_is_on_the_tree_with_new_chat() {
        let (s, l) = tree_layout(&HomeState::default());
        let empty = s.projects.iter().find(|p| !s.sessions.iter().any(|x| crate::backend::project_key(&s.projects, &x.cwd).as_deref() == Some(&p.path))).unwrap();
        assert!(l.projects.iter().any(|p| p.path == empty.path));
        let nb = l.news.iter().find(|n| n.project == empty.path).unwrap();
        assert_eq!(l.click(nb.rect.center()), Some(HomeAction::NewChat { project: Some(empty.path.clone()) }));
    }

    #[test]
    fn fibres_connect_rows() {
        let (_, l) = tree_layout(&HomeState::default());
        for a in &l.areas {
            let p = l.projects.iter().find(|p| p.path == a.project).unwrap();
            assert!(l.fibres.iter().any(|f| f.from == pos2(p.rect.max.x, p.rect.center().y) && f.to == pos2(a.rect.min.x, a.rect.center().y)), "project->area {}", a.label);
        }
        for c in &l.chats {
            let f = l.fibres.iter().find(|f| f.to == pos2(X_P + W_P + 2.0 * col_gap(1600.0) + W_A, c.rect.center().y)).expect("area->chat fibre");
            let want = match c.status { Status::Need => FibreKind::Need, Status::Work => FibreKind::Work, _ => FibreKind::Done };
            assert_eq!(f.kind, want);
            assert!(f.from.x == X_P + W_P + col_gap(1600.0) + W_A);
        }
        let f = &l.fibres[0];
        assert_eq!(f.at(0.0), f.from);
        assert_eq!(f.at(1.0), f.to);
    }

    #[test]
    fn waits_pick_the_column_and_the_card_line() {
        let snap = home_demo::demo_snapshot();
        let mut s = snap.sessions.iter().find(|x| x.live && x.level == Level::Ready).unwrap().clone();
        for (level, wait, want, line) in [
            (Level::Ready, Wait::None, Status::Done, ""),
            (Level::Ready, Wait::On("PR #50".into()), Status::Wait, "waiting on PR #50"),
            (Level::Busy, Wait::On("1 background task".into()), Status::Wait, "waiting on 1 background task"),
            (Level::You, Wait::Reply("go-ahead to push".into()), Status::Need, "needs your reply · go-ahead to push"),
            (Level::You, Wait::Decision(String::new()), Status::Need, "needs a decision"),
            (Level::You, Wait::Ok, Status::Need, "needs your OK"),
        ] {
            s.level = level; s.wait = wait.clone();
            assert_eq!(status_of(&s), want, "{wait:?}");
            let mut sn = snap.clone(); sn.sessions = vec![s.clone()];
            let l = build(&sn, &HashMap::new(), &HomeState::default(), 900.0, home_demo::NOW);
            let c = &l.chats[0];
            assert_eq!((c.wait.as_str(), c.waiting, c.status), (line, matches!(wait, Wait::On(_)), want), "{wait:?}");
            if c.waiting { assert_ne!(c.age, "now", "a waiting chat shows how long"); }
            assert_eq!(c.del.is_some(), level == Level::Ready, "{wait:?}: deletable once its turn is over, also while it waits");
        }
        s.level = Level::You; s.wait = Wait::Decision("A or B".into());
        assert_eq!(derive_ask(&s).text, "A or B");
        s.live = false; s.level = Level::Done; s.wait = Wait::On("x".into());
        assert_eq!(status_of(&s), Status::Done, "a closed chat waits on nothing");
    }

    #[test]
    fn needs_you_rows_get_inline_buttons() {
        let (s, a) = demo();
        let l = build(&s, &a, &HomeState { mode: Mode::Status, ..Default::default() }, 1600.0, home_demo::NOW);
        let needs: Vec<&ChatBox> = l.chats.iter().filter(|c| c.status == Status::Need).collect();
        assert!(needs.len() >= 2);
        assert_eq!(l.buttons.len(), needs.iter().filter(|c| !c.failed).count());
        assert!(needs.iter().any(|c| c.failed), "demo has a limit-hit chat");
        let perm = l.buttons.iter().find(|b| b.kind == ButtonKind::Allow).expect("a permission ask");
        let ans = l.buttons.iter().find(|b| b.kind == ButtonKind::Answer).expect("a question ask");
        match l.click(perm.rect.center()) { Some(HomeAction::Allow { chat, request_id }) => { assert_eq!(chat, perm.chat); assert!(request_id.is_some()); } o => panic!("{o:?}") }
        assert_eq!(l.click(ans.rect.center()), Some(HomeAction::SelectChat(ans.chat.clone())));
        // the button sits inside its chat card and clicking the rest of the card only selects the chat
        let card = l.chat(&perm.chat).unwrap();
        assert!(card.rect.contains(perm.rect.min) && card.rect.contains(perm.rect.max));
        assert_eq!(l.click(card.rect.min + vec2(4.0, 4.0)), Some(HomeAction::SelectChat(perm.chat.clone())));
        let _ = s;
    }

    #[test]
    fn ask_falls_back_to_the_activity_line() {
        let (s, _) = demo();
        let mut sv = s.sessions[0].clone();
        sv.wait = Wait::None; // nothing known about what it waits on: the activity line is all there is
        sv.last_activity = Some("Needs permission: Bash cargo test --release".into());
        let a = derive_ask(&sv);
        assert_eq!((a.kind, a.code.as_deref()), (AskKind::Permission, Some("Bash cargo test --release")));
        sv.last_activity = Some("Asked you a question: JSON or binary saves?".into());
        let a = derive_ask(&sv);
        assert_eq!((a.kind, a.text.as_str()), (AskKind::Question, "JSON or binary saves?"));
        sv.last_activity = None;
        assert_eq!(derive_ask(&sv).text, "Waiting for you");
        // with no asks given, the layout still builds and has the same buttons
        let (s, a) = demo();
        let with = build(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW);
        let without = build(&s, &HashMap::new(), &HomeState::default(), 1600.0, home_demo::NOW);
        assert_eq!(with.buttons.len(), without.buttons.len());
    }

    #[test]
    fn status_mode_columns() {
        let (s, a) = demo();
        let st = HomeState { mode: Mode::Status, ..Default::default() };
        let l = build(&s, &a, &st, 1400.0, home_demo::NOW);
        assert_eq!(l.headers.len(), 3);
        let n = |k: Status| s.sessions.iter().filter(|x| status_of(x) == k).count();
        assert_eq!(l.headers[0].count, Some(n(Status::Need)));
        assert_eq!(l.headers[1].count, Some(n(Status::Work) + n(Status::Wait)));
        assert!(l.headers[2].count.unwrap() >= n(Status::Done));
        assert!(l.nows.is_empty() && l.areas.is_empty() && l.projects.is_empty());
        // each chat sits in the column of its status; no overlap inside a column
        for c in &l.chats {
            let col = l.headers.iter().position(|h| (h.pos.x - c.rect.min.x).abs() < 0.01).expect("column");
            assert_eq!(col, match c.status { Status::Need => 0, Status::Work | Status::Wait => 1, _ => 2 });
        }
        let rects: Vec<Rect> = l.chats.iter().map(|c| c.rect).chain(l.planned.iter().map(|p| p.rect)).collect();
        no_overlap(&rects);
        assert!(!l.buttons.is_empty());
        assert!(l.fibres.iter().all(|f| f.kind == FibreKind::Thread));
        assert!(!l.fibres.is_empty());
        assert!(rects.iter().all(|r| r.max.x <= l.size.x && r.max.y <= l.size.y));
        // narrow width clamps the columns
        let narrow = build(&s, &a, &st, 300.0, home_demo::NOW);
        assert!(narrow.chats.iter().all(|c| c.rect.width() == 220.0));
    }

    #[test]
    fn link_drag_hit_drop_cancel() {
        let (s, a) = demo();
        let mut st = HomeState::default();
        let l = build(&s, &a, &st, 1600.0, home_demo::NOW);
        let ids: Vec<&ChatBox> = l.chats.iter().collect();
        let (from, to) = (ids[0], *ids.iter().rev().find(|c| c.status.active()).unwrap());
        // pressing off a dot does not start a drag; the dot lies on the card edge and a bit outside
        assert!(!st.drag_begin(&l, from.rect.center()));
        assert!(st.drag.is_none());
        assert!(st.drag_begin(&l, from.dot - vec2(5.0, 0.0)));
        // moving over nothing: no target; the preview follows the pointer
        st.drag_move(pos2(5.0, 5.0));
        assert_eq!(st.drag_preview(&l), Some((from.dot, pos2(5.0, 5.0), None)));
        // over a valid chat: snaps to its dot
        st.drag_move(to.rect.center());
        assert_eq!(st.drag_preview(&l), Some((from.dot, to.dot, Some(to.id.clone()))));
        assert_eq!(st.drag_end(&l, to.rect.center()), Some(HomeAction::AddLink { a: from.id.clone(), b: to.id.clone() }));
        assert!(st.drag.is_none());
        // release on itself, on nothing, or cancel: no action, drag cleared
        assert!(st.drag_begin(&l, from.dot));
        assert_eq!(st.drag_end(&l, from.rect.center()), None);
        assert!(st.drag_begin(&l, from.dot));
        assert_eq!(st.drag_end(&l, pos2(2.0, 2.0)), None);
        assert!(st.drag_begin(&l, from.dot));
        st.drag_cancel();
        assert!(st.drag.is_none() && st.drag_preview(&l).is_none() && st.drag_end(&l, to.rect.center()).is_none());
    }

    #[test]
    fn already_linked_chats_are_not_a_drop_target() {
        let (s, a) = demo();
        let st = HomeState::default();
        let l = build(&s, &a, &st, 1600.0, home_demo::NOW);
        let lk = &s.links[0];
        let (ca, cb) = (l.chat(&lk.a), l.chat(&lk.b));
        let (Some(ca), Some(cb)) = (ca, cb) else { panic!("demo link must be between visible chats") };
        assert!(l.linked(&lk.a, &lk.b) && l.linked(&lk.b, &lk.a));
        assert_eq!(l.drop_target(cb.rect.center(), &ca.id), None);
        assert!(ca.linked && cb.linked);
        assert!(l.links.iter().any(|r| r.a == lk.a && r.b == lk.b));
        let r = &l.links[0].route;
        assert!(r.c1.x < r.from.x.min(r.to.x), "link bulges left of both cards");
    }

    #[test]
    fn hidden_link_is_counted_not_drawn() {
        let (mut s, a) = demo();
        let work = s.sessions.iter().find(|x| status_of(x) == Status::Work).unwrap().session_id.clone();
        s.links.push(crate::backend::LinkView { a: "deleted-chat".into(), b: work, budget: 8, max_budget: 8, queued: 0 });
        let l = build(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW);
        assert_eq!(l.links_hidden, 1);
        assert_eq!(l.links.len(), s.links.len() - 1);
    }

    #[test]
    fn state_actions_and_selection() {
        let (s, _) = demo();
        let mut st = HomeState::default();
        st.fix_selection(&s);
        let sel = st.sel_chat.clone().unwrap();
        assert_eq!(status_of(s.sessions.iter().find(|x| x.session_id == sel).unwrap()), Status::Need, "starts on something that needs you");
        st.sel_chat = Some("gone".into());
        st.fix_selection(&s);
        assert_ne!(st.sel_chat.as_deref(), Some("gone"));
        assert!(st.apply(&HomeAction::SetTab(Tab::Console)) && st.tab == Tab::Console);
        assert!(st.apply(&HomeAction::SetMode(Mode::Status)) && st.mode == Mode::Status);
        assert!(st.apply(&HomeAction::OpenPlan { project: "p".into(), area: "A".into() }));
        assert_eq!((st.tab, st.sel_area.as_deref()), (Tab::Plan, Some("A")));
        assert!(st.apply(&HomeAction::SelectChat("x".into())) && st.sel_project.is_none() && st.sel_area.is_none());
        for a in [HomeAction::AddLink { a: "a".into(), b: "b".into() }, HomeAction::RemoveLink { a: "a".into(), b: "b".into() }, HomeAction::PlanNextPart { project: "p".into(), area: "".into() },
                  HomeAction::TopicAdd { project: "p".into(), path: "x".into() }, HomeAction::SendReply { chat: "c".into(), text: "t".into() }, HomeAction::Allow { chat: "c".into(), request_id: None }] {
            assert!(!st.apply(&a), "{a:?} is for the backend");
        }
        let _ = Tab::ALL.map(|t| t.label());
    }

    #[test]
    fn planned_click_opens_plan_tab() {
        let (s, a) = demo();
        let beyond = s.projects.iter().find(|p| p.name == "Beyond").unwrap().path.clone();
        let mut st = HomeState::default();
        st.expanded.insert(beyond.clone());
        let l = build(&s, &a, &st, 1600.0, home_demo::NOW);
        let p = l.planned.first().unwrap();
        match l.click(p.rect.center()) { Some(HomeAction::OpenPlan { project, area }) => { assert_eq!((project, area), (p.project.clone(), p.area.clone())); } o => panic!("{o:?}") }
        let f = l.folds.iter().find(|f| f.project == beyond).unwrap();
        assert_eq!(l.click(f.rect.center()), Some(HomeAction::ToggleFold(beyond)));
    }

    #[test]
    fn empty_and_single_project() {
        let st = HomeState::default();
        let empty = build(&Snapshot::default(), &HashMap::new(), &st, 1600.0, 0.0);
        assert!(empty.empty && empty.chats.is_empty() && empty.projects.is_empty() && empty.quiet.is_empty());
        assert_eq!(empty.headers.len(), 3);
        assert_eq!(empty.hit(pos2(100.0, 100.0)), Hit::None);
        assert_eq!(empty.click(pos2(100.0, 100.0)), None);
        let status_empty = build(&Snapshot::default(), &HashMap::new(), &HomeState { mode: Mode::Status, ..Default::default() }, 1600.0, 0.0);
        assert!(status_empty.empty && status_empty.size.y > 0.0);
        let mut hs = HomeState::default();
        hs.fix_selection(&Snapshot::default());
        assert_eq!(hs.sel_chat, None);

        // one project: the first project of the demo with only its own chats
        let (mut s, a) = demo();
        let keep = s.projects.iter().find(|p| p.name == "Beyond").unwrap().clone();
        s.projects = vec![keep.clone()];
        s.sessions.retain(|x| crate::backend::project_key(&s.projects, &x.cwd).is_some());
        s.links.clear();
        let l = build(&s, &a, &st, 1600.0, home_demo::NOW);
        assert_eq!(l.projects.len(), 1);
        assert!(l.quiet.is_empty() && l.quiet_head.is_none());
        assert_eq!(l.projects[0].path, keep.path);
        let l = build(&s, &a, &HomeState { mode: Mode::Status, ..Default::default() }, 1600.0, home_demo::NOW);
        assert_eq!(l.chats.len(), 11);

        // nothing running: the finished chats stay, each with its delete ✕
        s.sessions.iter_mut().for_each(|x| { x.live = false; x.level = Level::Done; });
        let l = build(&s, &a, &st, 1600.0, home_demo::NOW);
        assert!(l.projects.len() == 1 && l.quiet.is_empty() && l.chats.len() == 11);
        assert!(l.chats.iter().all(|c| c.del.is_some() && c.status == Status::Done));
        // a project without chats still sits on the tree with its + New chat
        s.sessions.clear();
        let l = build(&s, &a, &st, 1600.0, home_demo::NOW);
        assert!(l.projects.len() == 1 && l.quiet.is_empty() && l.news.len() == 1 && l.chats.is_empty());
    }

    #[test]
    fn sessions_outside_projects_go_to_other() {
        let (mut s, a) = demo();
        s.sessions[0].cwd = r"Z:\nowhere".into();
        s.sessions[0].live = true;
        s.sessions[0].level = Level::Busy;
        let l = build(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW);
        assert!(l.projects.iter().any(|p| p.name == "Other" && p.path.is_empty()));
    }

    #[test]
    fn status_done_column_never_hides_chats() {
        let (mut s, a) = demo();
        let base = s.sessions.iter().find(|x| status_of(x) == Status::Done).unwrap().clone();
        for i in 0..60 { let mut c = base.clone(); c.session_id = format!("old-{i}"); s.sessions.push(c); }
        let l = build(&s, &a, &HomeState { mode: Mode::Status, ..Default::default() }, 1600.0, home_demo::NOW);
        let done = s.sessions.iter().filter(|x| status_of(x) == Status::Done).count();
        assert_eq!(l.chats.iter().filter(|c| c.status == Status::Done).count(), done);
        assert!(l.planned.len() <= DONE_CAP);
    }

    #[test]
    fn close_cross_on_live_dashboard_chats_only() {
        let (mut s, a) = demo();
        let mut w = s.sessions.iter().find(|x| status_of(x) == Status::Work).unwrap().clone();
        w.session_id = "ours-live".into(); w.is_our_chat = true; w.live = true; s.sessions.push(w);
        let mut t = s.sessions.iter().find(|x| status_of(x) == Status::Work).unwrap().clone();
        t.session_id = "terminal-live".into(); t.is_our_chat = false; t.live = true; s.sessions.push(t);
        let l = build(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW);
        let c = l.chat("ours-live").unwrap();
        let d = c.close.expect("close ✕ on a live dashboard chat");
        assert!(c.del.is_none() && c.rect.contains(d.min) && c.rect.contains(d.max));
        assert_eq!(l.click(d.center()), Some(HomeAction::CloseChat("ours-live".into())));
        assert!(l.chat("terminal-live").unwrap().close.is_none());
        assert!(l.chats.iter().all(|c| c.close.is_none() || c.del.is_none()));
    }

    #[test]
    fn delete_cross_on_finished_and_failed_chats_only() {
        let (mut s, a) = demo();
        // a closed chat whose last turn hit the limit: kept, red, deletable
        let mut f = s.sessions.iter().find(|x| status_of(x) == Status::Done).unwrap().clone();
        f.session_id = "limit-closed".into(); f.live = false; f.level = Level::Done; s.sessions.push(f);
        s.stopped_early.insert("limit-closed".into());
        for mode in [Mode::Tree, Mode::Status] {
            let l = build(&s, &a, &HomeState { mode, ..Default::default() }, 1600.0, home_demo::NOW);
            for c in &l.chats {
                let sv = s.sessions.iter().find(|x| x.session_id == c.id).unwrap();
                assert_eq!(c.failed, sv.level == Level::Failed || s.stopped_early.contains(&c.id), "{}", c.id);
                if c.status == Status::Work && !c.waiting { assert!(c.del.is_none()); }
                if let Some(d) = c.del {
                    assert!(c.rect.contains(d.min) && c.rect.contains(d.max), "✕ inside its card");
                    assert_eq!(l.click(d.center()), Some(HomeAction::DeleteChat(c.id.clone())));
                    assert_eq!(l.drop_target(d.center(), "someone-else"), None);
                    assert!(!l.buttons.iter().any(|b| b.rect.intersects(d)), "✕ clear of Allow/Answer");
                }
            }
            let lc = l.chat("limit-closed").unwrap();
            assert!(lc.failed && lc.del.is_some() && lc.status == Status::Done);
            assert!(l.chats.iter().any(|c| c.status == Status::Done && c.del.is_some()));
        }
        assert!(!HomeState::default().apply(&HomeAction::DeleteChat("x".into())), "delete goes to the backend");
    }

    #[test]
    fn labels() {
        assert_eq!(age_label(10.0 * 60e3, 0.0, true), "now");
        assert_eq!(age_label(5.0 * 60e3, 0.0, false), "5m");
        assert_eq!(age_label(3.0 * 3600e3, 0.0, false), "3h");
        assert_eq!(age_label(2.0 * 86400e3, 0.0, false), "2d");
        assert_eq!(age_label(1000.0, 0.0, false), "now");
        assert_eq!(tokens_label(212_000), "212k");
        assert_eq!(tokens_label(950), "950");
        assert_eq!(tokens_label(1_500_000), "1.5M");
        assert_eq!(icon_for("Running cargo test", false), NowIcon::Shell);
        assert_eq!(icon_for("Editing ui/hud.rs", false), NowIcon::Edit);
        assert_eq!(icon_for("anything", true), NowIcon::Ask);
        assert_eq!(split_topic("World gen/Terrain"), ("World gen".into(), "Terrain".into()));
        assert_eq!(split_topic(""), (String::new(), String::new()));
    }
}
