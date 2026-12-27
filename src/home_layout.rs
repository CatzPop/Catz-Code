// Home view, pure part: from a Snapshot build the boxes, fibres and links the painter draws, and answer
// "what is under this point" / "what does this click do". No painting, no IO, no locks (spec: mockups/redesign-7.html).
//
// Coordinates are content-space: (0,0) is the top-left of the map; the painter adds its scroll offset.
// Tree mode = one 270 px sidebar outline: project rows, area captions (only for a project with more than one area), 19 px chat rows,
// joined by vine fibres; projects with no chats are chips at the bottom (design 3 of mockups/ui-compact.html). Status mode = Needs you / Working / Done & planned columns.
// An "area" is the first segment of a chat's topic path ("" = General); the rest of the path is the chat's "part".
// A "planned" item is a `plan.rs` part in state Todo; status mode draws it as a card, the sidebar only counts it on the project row.
#![allow(dead_code)]
use crate::backend::{Level, SessionView, Snapshot, Wait};
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use std::collections::{BTreeSet, HashMap, HashSet};

// ---------- geometry (the mockup's numbers)
pub const X_P: f32 = 22.0;
pub const BTN_W: f32 = 62.0;
pub const BTN_H: f32 = 24.0;
/// Radius of the link dot's hit circle.
pub const DOT_R: f32 = 7.0;
pub const STATUS_CARD_H: f32 = 52.0;
pub const STATUS_STEP: f32 = 62.0;
pub const STATUS_CARD_H_C: f32 = 28.0;
pub const STATUS_STEP_C: f32 = 33.0;
pub const STATUS_GAP: f32 = 34.0;
/// The Done column of status mode shows at most this many planned cards after its chats (chats are never hidden); `Layout::more_done` counts the rest.
pub const DONE_CAP: usize = 40;
// Tree mode: the sidebar outline.
/// Width of the whole sidebar column.
pub const SIDE_W: f32 = 270.0;
/// Left and right margin of a project row.
pub const SIDE_X: f32 = 6.0;
pub const P_H: f32 = 22.0;
const P_STEP: f32 = 23.0;
const P_GAP: f32 = 5.0;
pub const CAPT_H: f32 = 15.0;
pub const C_H: f32 = 19.0;
const C_STEP: f32 = 20.0;
/// x of the trunk under a project's dot; area captions start at `CAPT_X`, their chats at `CHAT_X_AREA`, chats of a project without captions at `CHAT_X`.
pub const TRUNK_X: f32 = 16.0;
pub const CAPT_X: f32 = 34.0;
pub const CHAT_X: f32 = 30.0;
pub const CHAT_X_AREA: f32 = 50.0;
/// Chat row's ✕ (delete / close) is a square this big at the row's right end.
pub const SIDE_DEL: f32 = 16.0;
pub const CHIP_H: f32 = 20.0;
const PILL_H: f32 = 16.0;
const PILL_NEW_W: f32 = 40.0;
/// The sidebar's size slider: every row height, font, dot, badge and hit area is the base number times this (ui-prefs `sideScale`).
pub const SCALE_MIN: f32 = 1.0;
pub const SCALE_MAX: f32 = 1.8;
pub const SCALE_DEFAULT: f32 = 1.2;
/// Narrowest the user can drag the sidebar.
pub const SIDE_W_MIN: f32 = 200.0;

/// What the sidebar's size is: the text scale and the column width (in screen pixels). `build_dims` takes it; status mode ignores it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dims { pub scale: f32, pub width: f32 }
impl Dims {
    /// The old fixed look: 100 % and `SIDE_W` wide.
    pub fn base() -> Self { Dims { scale: 1.0, width: SIDE_W } }
    pub fn clamp_scale(s: f32) -> f32 { if s.is_finite() { s.clamp(SCALE_MIN, SCALE_MAX) } else { SCALE_DEFAULT } }
    /// `width` None = automatic (the base width grows with the scale). The width never goes below `SIDE_W_MIN` nor above `max_w` (half the window).
    pub fn new(scale: f32, width: Option<f32>, max_w: f32) -> Self {
        let scale = Self::clamp_scale(scale);
        let w = width.filter(|w| w.is_finite()).unwrap_or(SIDE_W * scale);
        Dims { scale, width: w.min(max_w.max(SIDE_W_MIN)).max(SIDE_W_MIN) }
    }
}

// ---------- small enums
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status { Need, Work, /** not working and not done: it waits on something that isn't you (a background task, another chat, a pull request) */ Wait, Done, Planned }
impl Status {
    pub fn active(self) -> bool { matches!(self, Status::Need | Status::Work | Status::Wait) }
    fn rank(self) -> u8 { match self { Status::Need => 0, Status::Work => 1, Status::Wait => 2, Status::Done => 3, Status::Planned => 4 } }
}

/// Colour class of a fibre. `Thread` = the faint line tying one project's cards together in status mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FibreKind { Need, Work, Done, Plan, Thread, /** a chat that stopped early */ Fail }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode { #[default] Tree, Status }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tab { Activity, #[default] Code, Commands, Console, Plan, Terminal, /** Water Mode (`ui/water.rs`): shown only while it is on in Settings. */ Water }
impl Tab { pub const ALL: [Tab; 7] = [Tab::Activity, Tab::Code, Tab::Commands, Tab::Console, Tab::Plan, Tab::Terminal, Tab::Water];
    /// The tabs the tab rows show (the others are still opened by actions: a plan link, a terminal pick, a saved pane).
    pub const SHOWN: [Tab; 2] = [Tab::Code, Tab::Commands]; pub fn label(self) -> &'static str { match self { Tab::Activity => "Activity", Tab::Code => "Code", Tab::Commands => "Console", Tab::Console => "Console", Tab::Plan => "Plan", Tab::Terminal => "Terminal", Tab::Water => "Water" } }
    /// `SHOWN`, plus "Water" while Water Mode is on (`WATER_TAB`).
    pub fn shown() -> Vec<Tab> { let mut v = Tab::SHOWN.to_vec(); if WATER_TAB.load(std::sync::atomic::Ordering::Relaxed) { v.push(Tab::Water); } v } }
/// Water Mode is on in Settings (ui-prefs `waterMode`; the app sets it each frame): the tab rows show "Water".
pub static WATER_TAB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskKind { Permission, Question }

/// What a needs-you chat waits for. `request_id` is None when only the Snapshot text is known (step 53 fills it from the feed).
#[derive(Clone, Debug, PartialEq)]
pub struct Ask { pub kind: AskKind, pub text: String, pub code: Option<String>, pub request_id: Option<String> }
impl Ask {
    /// Allow may be offered here: a permission request we can answer, whose words (`code`) a row shows in full. Else the chat is opened to read it.
    pub fn can_allow(&self) -> bool { self.kind == AskKind::Permission && self.request_id.is_some() && self.code.as_deref().is_some_and(|c| crate::util::ask_row(c).1) }
    /// The ask for a hover: its words, then the request as far as a row shows it.
    pub fn tip(&self) -> String { [self.text.clone(), self.code.as_deref().map(|c| crate::util::ask_row(c).0).unwrap_or_default()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n") }
    /// What it needs on one line: the request itself (the command, the file), else the question; "" = not known.
    pub fn words(&self) -> String {
        let t = match &self.code { Some(c) => crate::util::ask_row(c).0, None if self.text == NO_WORDS => String::new(), None => self.text.clone() };
        t.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}
/// What `derive_ask` says when nothing is known.
const NO_WORDS: &str = "Waiting for you";
/// The hover of an Open button.
pub fn open_tip(request_id: &Option<String>) -> &'static str { if request_id.is_some() { "Open the chat: read the whole request there, then answer" } else { "Open the chat: it waits for your OK in its terminal" } }

/// Fallback ask from a session's activity line ("Needs permission: Bash cargo test", "Asked you a question: ...").
pub fn derive_ask(s: &SessionView) -> Ask {
    if let Wait::Reply(t) | Wait::Decision(t) = &s.wait { if !t.is_empty() { return Ask { kind: AskKind::Question, text: t.clone(), code: None, request_id: None }; } }
    let act = s.last_activity.clone().unwrap_or_default();
    let perm = |code: Option<&str>| { let code = code.map(|c| c.trim_start_matches([':', ' ']).to_string()).filter(|c| !c.is_empty()); Ask { kind: AskKind::Permission, text: if code.is_some() { "Wants to run a command" } else { "Wants to run a tool" }.into(), code, request_id: None } };
    if let Some(rest) = act.strip_prefix("Needs permission") { return perm(Some(rest)); }
    // A terminal session's prompt: the call that has no result yet is the one it asks about; any other line only says what it did last.
    if s.wait == Wait::Ok { return perm(act.strip_prefix("Running ")); }
    // Else the line is the start of the reply: only a question when it is one whole question, never a piece of a report.
    let text = match act.strip_prefix("Asked you a question:") { Some(q) => q.trim().to_string(), None if act.trim_end().ends_with('?') => act, None => String::new() };
    let text = if text.is_empty() { NO_WORDS.into() } else { text };
    Ask { kind: AskKind::Question, text, code: None, request_id: None }
}

/// No process runs it: what "Hide closed chats" hides.
pub fn is_closed(s: &SessionView) -> bool { !s.live && !s.is_our_chat }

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
pub struct GitLine { pub branch: String, pub changed: usize, pub ahead: u32, pub behind: u32, /** false = the branch tracks no remote */ pub upstream: bool, /** its remote branch isn't there (`git::Status::gone`): everything on it is still to push, uncounted */ pub gone: bool, /** git is off here until the user trusts the folder (`git::Status::ask`) */ pub ask: bool, /** with `ask`: not for that, but for a file in there (`git::Status::far`) */ pub far: bool }
impl GitLine {
    /// Width the git words of this line ("6 files ↑1 ↓3", a check when in sync, a dash with no remote, an arrow alone when `gone`) need at the right end of a project row (an estimate, a little generous: the painter measures the real text).
    pub fn zone_w(&self) -> f32 {
        let files = if self.changed > 0 { vec![5.6 * files_word(self.changed, false).chars().count() as f32] } else { vec![] };
        let parts: Vec<f32> = files.into_iter().chain([self.ahead, self.behind].into_iter().filter(|n| *n > 0).map(|n| 10.0 + 6.5 * n.to_string().len() as f32)).chain((self.gone && self.ahead == 0).then_some(10.0)).collect();
        if parts.is_empty() { return 8.0 + 8.0; } // the check or dash alone
        parts.iter().sum::<f32>() + GIT_GAP * (parts.len() as f32 - 1.0) + 8.0
    }
}
/// Gap between the git words of a project row (times the sidebar's size factor).
pub const GIT_GAP: f32 = 5.0;
/// "3 files" / "1 file"; `short` = the number alone (a tight row).
pub fn files_word(n: usize, short: bool) -> String { if short { n.to_string() } else if n == 1 { "1 file".into() } else { format!("{n} files") } }

/// How a project row's words fit in `room` (name + pills + git words): `(pills, git)`, each `Some(short)` or, for the pills, None = left out.
/// `pills` / `git` = their widths as [words, numbers only]. The words shrink (files first, then the pills) before the name (`name` wide) is cut;
/// with numbers only the pills stay while the name keeps `name_min`.
pub fn project_fit(room: f32, name: f32, name_min: f32, pills: [f32; 2], git: [f32; 2]) -> (Option<bool>, bool) {
    for (ps, gs) in [(false, false), (false, true), (true, true)] { if room - pills[ps as usize] - git[gs as usize] >= name { return (Some(ps), gs); } }
    (if room - pills[1] - git[1] >= name_min { Some(true) } else { None }, true)
}

/// How a chat row's words fit in `room` (name + everything right of it but the agents): `(files as a number only, which of `nums`)`.
/// `rest` = what always shows (credit diamond, "new"), `files` = [words, number only], `nums` = [model · spend, spend, nothing], `wait` = [whole, least].
/// "3 files" goes to "3" before the name is cut; the model, then the spend, go only when the name would keep less than `name_min`.
pub fn chat_fit(room: f32, name: f32, name_min: f32, rest: f32, files: [f32; 2], nums: [f32; 3], wait: [f32; 2]) -> (bool, usize) {
    let n = (0..2).find(|i| room - rest - files[1] - nums[*i] - wait[1] >= name_min.min(name)).unwrap_or(2);
    (room - rest - files[0] - nums[n] - wait[0] < name, n)
}

#[derive(Clone, Debug)]
pub struct ProjectBox { pub path: String, pub name: String, /** the project's row (`P_H` high) */ pub rect: Rect, /** y where its last chat row ends (the project's whole group is `rect.min.y..bottom`) */ pub bottom: f32, pub needs: usize, pub working: usize, /** chats waiting on something that isn't you */ pub waiting: usize, pub finished: usize, pub planned: usize, /** finished chats not looked at yet (`ChatBox.unseen`) */ pub unseen: usize, /** no chats: sits under the "No chats" caption, sorted by last use (not draggable) */ pub quiet: bool, pub selected: bool, /** its areas and chats are folded away (a click on the row) */ pub folded: bool, /** None = not in a git repo (no badges on the row) */ pub git: Option<GitLine>, /** the error in its board's file that stops a board that runs by itself (`BoardAuto::broken`) */ pub broken: Option<String>, /** the sidebar's size factor the row was built with (1.0 in status mode) */ pub scale: f32 }
impl ProjectBox {
    fn k(&self) -> f32 { if self.scale > 0.0 { self.scale } else { 1.0 } }
    fn git_w(&self) -> f32 { self.git.as_ref().map_or(0.0, |g| g.zone_w() * self.k()) }
    /// Room the git words take at the row's right end (the painter right-aligns them 4 px inside it; the hit area in tests). They never move, so a click on them can't land on "+ chat".
    pub fn git_rect(&self) -> Option<Rect> { let k = self.k(); self.git.as_ref().map(|_| { let r = self.rect.max.x - k; Rect::from_min_max(pos2(r - self.git_w(), self.rect.min.y), pos2(r, self.rect.max.y)) }) }
    /// The "+ chat" pill (new chat in this project), left of the git words. It shows, and takes room from the "needs you" / "working" pills, only while the pointer is on the row.
    pub fn new_chat_rect(&self) -> Rect { self.new_chat_rect_at(self.git_rect().map_or(self.rect.max.x - 6.0 * self.k(), |g| g.min.x - 2.0 * self.k())) }
    /// The "+ chat" pill with its right end at `right` (the painter knows the real width of the git words).
    pub fn new_chat_rect_at(&self, right: f32) -> Rect { let k = self.k(); Rect::from_min_size(pos2(right - PILL_NEW_W * k, self.rect.center().y - PILL_H * k / 2.0), vec2(PILL_NEW_W * k, PILL_H * k)) }
}

#[derive(Clone, Debug)]
pub struct AreaBox { pub project: String, pub path: String, pub label: String, pub rect: Rect, pub count: usize, pub status: Status, /** its chats are folded away (a click on the caption) */ pub folded: bool, /** input + output tokens of the area (0 = none saved) */ pub tokens: u64 }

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
    /// Its usage as the user picked to see it: "$5.38" or "12.4M tokens" (`util::chat_spend`).
    pub spend: Option<String>,
    pub model: Option<String>,
    pub selected: bool,
    pub linked: bool,
    /// Files this chat touched that are still uncommitted (0 = none: no badge).
    pub changed: usize,
    /// The chat runs on the API credit (its process has the key): a small grey diamond on the card.
    pub credit: bool,
    /// Finished since the user last looked at it: a green "new" and a bright title.
    pub unseen: bool,
    /// Subagents it has running right now (`SessionView.agents_running`): "8 agents" on the sidebar row.
    pub agents: usize,
    /// The sidebar row's short status words ("decision", "your OK", "your reply", "waits on PR #12"); "" = nothing. `wait` keeps the long line.
    pub wait_short: String,
    /// A closed chat the search found: its row says "closed".
    pub closed: bool,
    /// Tree mode: the model, pretty, shown before the spend on the row (None = unknown).
    pub row_model: Option<String>,
}

/// The sidebar row's short words for what a chat waits on (`ChatBox::wait_short`).
pub fn short_wait(w: &Wait) -> String {
    match w {
        Wait::None => String::new(), Wait::Ok => "your OK".into(), Wait::Reply(_) => "your reply".into(), Wait::Decision(_) => "decision".into(),
        Wait::On(x) => if x.is_empty() { "waiting".into() } else { format!("waits on {x}") },
    }
}

/// The status words on the right of a sidebar chat row: `wait_short`; a closed one the search found = "closed"; a chat that needs you with nothing more = "needs you"; one that stopped early says so ("" = nothing).
pub fn row_wait_text(c: &ChatBox) -> String {
    if c.closed { return "closed".into(); }
    if c.failed { return "stopped early".into(); }
    if c.status == Status::Need && c.wait_short.is_empty() { return "needs you".into(); }
    c.wait_short.clone()
}

/// The dim number at a sidebar chat row's right end: the model (`row_model`), then the spend without " tokens" ("Sonnet 5.6 · 1.2M", "$0.84"; "" = none).
pub fn row_spend(c: &ChatBox) -> String {
    let spend = c.spend.as_deref().map(|s| s.strip_suffix(" tokens").unwrap_or(s));
    c.row_model.as_deref().into_iter().chain(spend).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// "8 agents" for a chat row running subagents ("" = none).
pub fn row_agents(c: &ChatBox) -> String { match c.agents { 0 => String::new(), 1 => "1 agent".into(), n => format!("{n} agents") } }

/// Project row pills (times the sidebar's size factor): font size, padding left and right of the text, gap between pills.
pub const PPILL_FONT: f32 = 10.0;
pub const PPILL_PAD: f32 = 6.0;
pub const PPILL_GAP: f32 = 4.0;

/// The labelled pills of a sidebar project row: a board that an error stopped (`true` = red), needs you, working (the rest is in the row's hover). `short` = numbers only (a narrow row).
pub fn project_pills(p: &ProjectBox, short: bool) -> Vec<(String, Status, bool)> {
    let mut v = vec![];
    if p.broken.is_some() { v.push((if short { "!".into() } else { "board error".into() }, Status::Need, true)); }
    if p.needs > 0 { v.push((if short { p.needs.to_string() } else if p.needs == 1 { "1 needs you".into() } else { format!("{} need you", p.needs) }, Status::Need, false)); }
    if p.working > 0 { v.push((if short { p.working.to_string() } else { format!("{} working", p.working) }, Status::Work, false)); }
    v
}

/// Height of a "no chats" chip and the gap between chips (times the sidebar's size factor).
pub const QCHIP_H: f32 = 18.0;
pub const QCHIP_GAP: f32 = 4.0;
/// Width of a "no chats" chip for `name` at size factor `k`: an estimate from the letter count (a little generous; the painter cuts a longer name with …).
pub fn chip_w(name: &str, k: f32) -> f32 { (19.0 + 6.0 * name.chars().count() as f32) * k }

/// The "Happening now" card next to an active chat.
#[derive(Clone, Debug)]
pub struct NowBox { pub chat: String, pub rect: Rect, pub status: Status, pub icon: NowIcon, pub text: String, pub ask: Option<Ask> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind { Allow, Answer, Open }
/// Inline button on a needs-you card: Allow (permission), Open (a permission `Ask::can_allow` says no to) or Answer (question). `tip`: the ask, for the hover.
#[derive(Clone, Debug)]
pub struct ActionButton { pub chat: String, pub rect: Rect, pub kind: ButtonKind, pub request_id: Option<String>, pub tip: String }

/// The one button of a "Your turn" line: Allow answers a permission prompt in place; Answer / Reply / Open open the chat (its reply box gets the focus).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnKind { Allow, Answer, Reply, /** a permission prompt we can't answer from here (a terminal session's, or too long to show in full): open the chat */ Open }
impl TurnKind { pub fn label(self) -> &'static str { match self { TurnKind::Allow => "Allow", TurnKind::Answer => "Answer", TurnKind::Reply => "Reply", TurnKind::Open => "Open" } } }

/// Tree mode: one "Your turn" line on top of the sidebar per chat that waits on you (your OK, reply or decision; not one that stopped early).
/// `reason`: the short words after the name ("decision", "OK a command"); `words`: what it needs in its own words, on one line (the question, the command;
/// "" = not known), drawn under the name; `tip`: the ask itself (the command or the question) for the hover.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnLine { pub chat: String, pub title: String, pub project_name: String, pub reason: String, pub words: String, pub kind: TurnKind, pub request_id: Option<String>, pub tip: String }
impl TurnLine {
    /// What the line's button does.
    pub fn action(&self) -> HomeAction {
        match self.kind { TurnKind::Allow => HomeAction::Allow { chat: self.chat.clone(), request_id: self.request_id.clone() }, _ => HomeAction::OpenChat(self.chat.clone()) }
    }
}

/// The "Your turn" lines: every live chat that waits on you, wherever it sits in the tree (folded projects and areas too; the bar filters don't hide them),
/// in the projects' order, then the tree's order inside a project. Chats that stopped early are left out (their red row says so).
pub fn turn_lines(snap: &Snapshot, asks: &HashMap<String, Ask>) -> Vec<TurnLine> {
    let mut v: Vec<(usize, (i64, String), TurnLine)> = vec![];
    for s in snap.sessions.iter().filter(|s| status_of(s) == Status::Need && s.level != Level::Failed && !snap.stopped_early.contains(&s.session_id)) {
        let key = crate::backend::project_key(&snap.projects, &s.cwd);
        let pi = key.as_ref().and_then(|k| snap.projects.iter().position(|p| &p.path == k)).unwrap_or(usize::MAX);
        let pname = snap.projects.get(pi).map(|p| p.name.clone()).unwrap_or_else(|| "Other".into());
        let ask = asks.get(&s.session_id).cloned().unwrap_or_else(|| derive_ask(s));
        let kind = match (&ask.kind, &s.wait) {
            (AskKind::Permission, _) => if ask.can_allow() { TurnKind::Allow } else { TurnKind::Open },
            (_, Wait::Reply(_)) => TurnKind::Reply,
            _ => TurnKind::Answer,
        };
        let reason = match (&ask.kind, &s.wait) {
            (AskKind::Permission, _) => if ask.code.is_some() { "OK a command".into() } else { "your OK".into() },
            (_, Wait::Decision(_)) => "decision".into(),
            (_, Wait::Reply(_)) => "your reply".into(),
            _ => "a question".into(),
        };
        let (tip, words) = (ask.tip(), ask.words());
        v.push((pi, (-(s.started_at as i64), s.session_id.clone()), TurnLine { chat: s.session_id.clone(), title: s.name.clone(), project_name: pname, reason, words, kind, request_id: ask.request_id.clone(), tip }));
    }
    v.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    v.into_iter().map(|x| x.2).collect()
}

#[derive(Clone, Debug)]
pub struct PlannedBox { pub project: String, pub project_name: String, pub area: String, pub part_id: u32, pub title: String, pub rect: Rect }

/// "2 planned · show" (collapsed) or "Hide planned" (open). Chats are never folded.
#[derive(Clone, Debug)]
pub struct FoldBox { pub project: String, pub rect: Rect, pub finished: usize, pub planned: usize, pub expanded: bool, pub label: String }

/// Thin line above a project's chat rows; click retracts / drops down all that project's chats. (Not built any more: the sidebar never folds.)
#[derive(Clone, Debug)]
pub struct AreaBar { pub key: String, pub rect: Rect, pub count: usize, pub collapsed: bool }

/// A project row's "+ chat" pill (tree mode): starts a new chat in that project.
#[derive(Clone, Debug)]
pub struct NewBox { pub project: String, pub rect: Rect }

/// The caption above the projects with no chats: `count` of them, `folded` = their rows are hidden.
#[derive(Clone, Debug)]
pub struct QuietBar { pub rect: Rect, pub count: usize, pub folded: bool }

#[derive(Clone, Debug)]
pub struct QuietChip { pub project: String, pub name: String, /** as `ProjectBox::broken` */ pub broken: Option<String>, pub rect: Rect }

/// A cubic bezier from `from` to `to` (control points already set), for glowing fibres and chat links.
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

/// Link route in the sidebar: between the two status dots, bulging left of them but never out of the column.
pub fn side_route(a: Pos2, b: Pos2, lane: usize) -> Fibre { side_route_k(a, b, lane, 1.0) }
/// `side_route` at the sidebar's size factor `k`.
pub fn side_route_k(a: Pos2, b: Pos2, lane: usize, k: f32) -> Fibre {
    let bx = (a.x.min(b.x) - (12.0 + lane as f32 * 5.0) * k).max(2.0 * k);
    Fibre { from: a, c1: pos2(bx, a.y), c2: pos2(bx, b.y), to: b, kind: FibreKind::Plan }
}

#[derive(Clone, Debug)]
/// `pip`: the budget badge (click = remove). In the sidebar it sits on the incoming vine just left of the upper chat's dot (stacked leftwards when that chat
/// has several), never on the route's middle, which lands on other rows' labels; `always`: draw the route at rest (status mode, or sidebar rows next to each other);
/// other sidebar routes show only while an end's row or the pip is hovered or an end is the selected chat.
pub struct LinkRoute { pub a: String, pub b: String, pub route: Fibre, pub budget: u32, pub max_budget: u32, pub pip: Rect, pub always: bool }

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
    /// Tree mode: the "Your turn" lines on top of the sidebar (`turn_lines`; empty = nobody waits on you, no lines).
    pub turns: Vec<TurnLine>,
    pub folds: Vec<FoldBox>,
    pub news: Vec<NewBox>,
    /// Project key -> its topic (area) names, for the "Move to area" menu and the area edit entries. Filled in every mode.
    pub area_names: HashMap<String, Vec<String>>,
    pub bars: Vec<AreaBar>,
    pub quiet_head: Option<Pos2>,
    /// Tree mode: the "No chats · N" caption above the projects that have no chats (a click folds them away).
    pub quiet_bar: Option<QuietBar>,
    pub quiet: Vec<QuietChip>,
    pub fibres: Vec<Fibre>,
    pub links: Vec<LinkRoute>,
    /// Links whose chats aren't both on screen (folded away).
    pub links_hidden: usize,
    /// Finished chats the bar filters keep (folded ones too): what the sidebar's "Clear done" button deletes.
    pub done: Vec<String>,
    /// Status mode: planned cards beyond `DONE_CAP`.
    pub more_done: usize,
    /// Tree mode: the size factor and the column width this layout was built for (0 = not built: `k()` says 1).
    pub scale: f32,
    pub side_w: f32,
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
    /// Areas whose chats are retracted (key: project|area, `area_key`).
    pub collapsed: BTreeSet<String>,
    /// Projects whose areas and chats are folded away (a click on the project row).
    pub folded: BTreeSet<String>,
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
    /// The project whose Git pane is open (set by the app each frame; the tree lights its git line).
    pub git_open: Option<String>,
    /// Finished chats the user hasn't looked at since they finished (`seen::Seen`, filled by the app each frame): a dot on their row.
    pub unseen: HashSet<String>,
    /// Projects with no chats are folded under their caption (ui-prefs `quietFolded`).
    pub quiet_folded: bool,
    /// Code tab: the file picked per chat, and the tool call each running chat is typing (set by the app each frame).
    pub code: crate::ui::code_view::CodeUi,
    pub code_live: std::sync::Arc<HashMap<String, crate::chat::LiveView>>,
    /// Water tab: token totals per chat and in all, the exaggeration factor (set by the app each frame), and each chat's tank.
    pub water: crate::ui::water::WaterUi,
}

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
        if self.hide_done && q.is_empty() && is_closed(s) { return false; } // a search finds closed chats too (its rows say "closed")
        match self.filter { ChatFilter::All => true, ChatFilter::Need => status_of(s) == Status::Need, ChatFilter::Work => status_of(s) == Status::Work }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ChatFilter { #[default] All, Need, Work }

/// Everything the home view asks the app to do. State-only ones (`HomeState::apply`) never reach the backend.
#[derive(Clone, Debug, PartialEq)]
pub enum HomeAction {
    /// Fold / unfold the projects that have no chats.
    ToggleQuiet,
    SelectChat(String),
    /// The inspector's "Chat" tab: select the chat and open its chat panel.
    OpenChat(String),
    /// A chat row's "open beside" button: open the chat in the second pane. The app does it (`home::Exit::OpenBeside`).
    OpenBeside(String),
    /// A tab's label in the inspector's tab row is held down (sent every frame it is): the start of a possible drag; dropped, that
    /// tab of that chat becomes a pane (`home::Exit::TearTab`).
    TearTab { chat: String, tab: Tab },
    SelectProject(String),
    SelectArea { project: String, area: String },
    /// A planned row was clicked: select its area and show the Plan tab.
    OpenPlan { project: String, area: String },
    SetTab(Tab),
    SetMode(Mode),
    SetCondensed(bool),
    /// Retract / drop down one project's chats (key from `AreaBar`).
    ToggleArea(String),
    /// A click on a project row: fold its areas and chats away, or drop them down again (and select the project). View-only.
    ToggleProject(String),
    /// A click on an area caption: fold its chats away, or drop them down again (and select the area). View-only.
    FoldArea { project: String, area: String },
    /// The sidebar's "Clear done": delete these finished chats from the dashboard (one toast).
    DeleteChats(Vec<String>),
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
    /// Ask the app to open the window that ticks which user MCP servers this project's chats start.
    ProjectMcp(String),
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
    /// Open (or close, when it is open) the Git pane of a project. The app does it (`home::Exit::OpenGit`).
    OpenGit(String),
    /// Open (or close, when it is open) the Builds view. The app does it (`home::Exit::OpenBuilds`).
    OpenBuilds,
    /// Switch the PC's build queue to this mode (`buildq::MODES`). Backend.
    BuildMode(&'static str),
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
            HomeAction::ShowDiff { chat, out_of_scope } => { self.diff = Some((chat.clone(), *out_of_scope)); self.diff_text = None; false }
            HomeAction::SetMode(m) => { self.mode = *m; true }
            HomeAction::SetCondensed(v) => { self.condensed = *v; true }
            HomeAction::ToggleArea(k) => { if !self.collapsed.remove(k) { self.collapsed.insert(k.clone()); } true }
            HomeAction::EditArea { project, path } => { self.area_edit = Some(AreaEdit { project: project.clone(), path: path.clone(), text: path.clone().unwrap_or_default() }); true }
            HomeAction::ToggleProject(p) => { if !self.folded.remove(p) { self.folded.insert(p.clone()); } self.sel_project = Some(p.clone()); self.sel_area = None; true }
            HomeAction::FoldArea { project, area } => { let k = area_key(project, area); if !self.collapsed.remove(&k) { self.collapsed.insert(k); } self.sel_project = Some(project.clone()); self.sel_area = Some(area.clone()); true }
            HomeAction::ToggleQuiet => { self.quiet_folded = !self.quiet_folded; true }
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
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    None,
    Dot(String),
    Button(String, ButtonKind, Option<String>),
    Fold(String),
    New(String),
    /// A project row's git badges.
    Git(String),
    Delete(String),
    Close(String),
    Chat(String),
    Now(String),
    Planned { project: String, area: String, part_id: u32 },
    Area { project: String, area: String },
    Project(String),
    Quiet(String),
    /// The "No chats" caption (only a caption now: `hit` never returns it).
    QuietBar,
}

impl Layout {
    /// The sidebar's size factor (1.0 in status mode and in a layout that was not built).
    pub fn k(&self) -> f32 { if self.scale > 0.0 { self.scale } else { 1.0 } }
    /// Drag-reorder of a project box released (or hovering) at layout y: Some((project to go before or None = end, y of the drop line)); None = no move.
    pub fn project_drop(&self, from: &str, y: f32) -> Option<(Option<String>, f32)> {
        let ps: Vec<&ProjectBox> = self.projects.iter().filter(|p| !p.path.is_empty() && !p.quiet).collect();
        let i = ps.iter().position(|p| p.path == from)?;
        let j = ps.iter().position(|p| y < p.rect.center().y).unwrap_or(ps.len());
        if j == i || j == i + 1 { return None; }
        let line = if j < ps.len() { ps[j].rect.min.y - 3.0 } else { ps[j - 1].bottom + 1.0 };
        Some((ps.get(j).map(|p| p.path.clone()), line))
    }
    pub fn hit(&self, p: Pos2) -> Hit {
        let dot_r = DOT_R * self.k();
        let dot = |c: &ChatBox| (c.dot - p).length() <= dot_r;
        if let Some(c) = self.chats.iter().find(|c| dot(c)) { return Hit::Dot(c.id.clone()); }
        if let Some(b) = self.buttons.iter().find(|b| b.rect.contains(p)) { return Hit::Button(b.chat.clone(), b.kind, b.request_id.clone()); }
        if let Some(f) = self.folds.iter().find(|f| f.rect.contains(p)) { return Hit::Fold(f.project.clone()); }
        if let Some(n) = self.news.iter().find(|n| n.rect.contains(p)) { return Hit::New(n.project.clone()); }
        if let Some(c) = self.chats.iter().find(|c| c.del.is_some_and(|d| d.contains(p))) { return Hit::Delete(c.id.clone()); }
        if let Some(c) = self.chats.iter().find(|c| c.close.is_some_and(|d| d.contains(p))) { return Hit::Close(c.id.clone()); }
        if let Some(c) = self.chats.iter().find(|c| c.rect.contains(p)) { return Hit::Chat(c.id.clone()); }
        if let Some(n) = self.nows.iter().find(|n| n.rect.contains(p)) { return Hit::Now(n.chat.clone()); }
        if let Some(x) = self.planned.iter().find(|x| x.rect.contains(p)) { return Hit::Planned { project: x.project.clone(), area: x.area.clone(), part_id: x.part_id }; }
        if let Some(x) = self.projects.iter().find(|x| x.git_rect().is_some_and(|g| g.contains(p))) { return Hit::Git(x.path.clone()); }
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
            Hit::Button(chat, ButtonKind::Open, _) => HomeAction::OpenChat(chat.clone()),
            Hit::Button(chat, ButtonKind::Answer, _) => HomeAction::SelectChat(chat.clone()),
            Hit::Fold(p) => HomeAction::ToggleFold(p.clone()),
            Hit::New(p) => HomeAction::NewChat { project: Some(p.clone()) },
            Hit::Git(p) => HomeAction::OpenGit(p.clone()),
            Hit::Delete(id) => HomeAction::DeleteChat(id.clone()),
            Hit::Close(id) => HomeAction::CloseChat(id.clone()),
            Hit::Chat(id) | Hit::Now(id) => HomeAction::SelectChat(id.clone()),
            Hit::Planned { project, area, .. } => HomeAction::OpenPlan { project: project.clone(), area: area.clone() },
            Hit::Area { project, area } => HomeAction::FoldArea { project: project.clone(), area: area.clone() },
            Hit::Project(p) => HomeAction::ToggleProject(p.clone()),
            // A project with no chats has nothing to select: its chip starts a new chat there.
            Hit::Quiet(p) => HomeAction::NewChat { project: Some(p.clone()) },
            Hit::QuietBar => HomeAction::ToggleQuiet,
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

/// `HomeState::collapsed`'s key for an area (case-blind, like the tree's area match).
pub fn area_key(project: &str, area: &str) -> String { format!("{project}|{}", area.to_lowercase()) }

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
/// `avail_w` (the tree's width) sets the column width in status mode; the sidebar of tree mode is always `SIDE_W` wide.
pub fn build(snap: &Snapshot, asks: &HashMap<String, Ask>, st: &HomeState, avail_w: f32, now_ms: f64) -> Layout { build_dims(snap, asks, st, avail_w, now_ms, &Dims::base()) }

/// `build` at a sidebar size: `d.scale` multiplies every row height, indent, dot, badge and hit area, `d.width` is the column's width. Status mode ignores `d`.
pub fn build_dims(snap: &Snapshot, asks: &HashMap<String, Ask>, st: &HomeState, avail_w: f32, now_ms: f64, d: &Dims) -> Layout {
    let d = if st.mode == Mode::Tree { *d } else { Dims::base() };
    let mut l = Layout { mode: st.mode, scale: d.scale, side_w: d.width, ..Default::default() };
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
    l.done = order.iter().flat_map(|(k, _)| by_proj.get(k).into_iter().flatten()).filter(|i| i.status == Status::Done && !(st.hide_done && is_closed(i.s)) /* hidden ones a search brought in stay */ && i.s.level != Level::Failed && !snap.stopped_early.contains(&i.s.session_id)).map(|i| i.s.session_id.clone()).collect();
    let none = order.iter().all(|(k, _)| by_proj.get(k).is_none_or(|v| v.is_empty()));
    l.no_match = none && (narrowed || st.project.is_some()) && !snap.sessions.is_empty();
    l.empty = none && !l.no_match && snap.plans.projects.is_empty();

    for p in &snap.projects { l.area_names.insert(p.path.clone(), snap.topics.roots(&p.path).iter().map(|n| n.name.clone()).collect()); }
    let ctx = Ctx { snap, asks, st, now_ms, linked: &linked_ids, k: d.scale };
    match st.mode { Mode::Tree => { tree(&mut l, &ctx, &order, &by_proj, &d); l.turns = turn_lines(snap, asks); } Mode::Status => status(&mut l, &ctx, &order, &by_proj, avail_w) }
    for a in &mut l.areas { if !a.path.is_empty() { a.tokens = snap.tokens.area_total(&a.project, &a.path); } }

    // links between visible chats
    let mut lanes: Vec<(f32, f32, usize)> = vec![]; // (y_min, y_max, lane) of links placed so far
    let mut pips_at: HashMap<String, usize> = HashMap::new(); // sidebar: pips already beside a chat's dot
    for lk in &snap.links {
        match (l.chat(&lk.a), l.chat(&lk.b)) {
            (Some(a), Some(b)) => {
                let (pa, pb) = if st.mode == Mode::Tree { (a.dot, b.dot) } else { (pos2(a.rect.min.x, a.rect.center().y), pos2(b.rect.min.x, b.rect.center().y)) };
                let (y0, y1) = (pa.y.min(pb.y) - 4.0 * d.scale, pa.y.max(pb.y) + 4.0 * d.scale);
                let lane = (0..).find(|n| !lanes.iter().any(|(a0, a1, ln)| ln == n && y0 <= *a1 && *a0 <= y1)).unwrap_or(0);
                lanes.push((y0, y1, lane));
                let k = d.scale;
                let (route, pip, always) = if st.mode == Mode::Tree {
                    let route = side_route_k(pa, pb, lane, k);
                    // upper end first, else the lower one; no room left of either dot: no pip (the inspector's Unlink still removes it)
                    let ends = if pa.y <= pb.y { [(&lk.a, pa), (&lk.b, pb)] } else { [(&lk.b, pb), (&lk.a, pa)] };
                    let pip = ends.iter().find_map(|(id, dot)| {
                        let n = pips_at.get(*id).copied().unwrap_or(0);
                        let cx = dot.x - (14.5 + n as f32 * 17.0) * k;
                        (cx - 8.0 * k >= 0.5 * k).then(|| { pips_at.insert((*id).clone(), n + 1); Rect::from_center_size(pos2(cx, dot.y), vec2(16.0, 13.0) * k) })
                    }).unwrap_or(Rect::NOTHING);
                    let adjacent = (pa.x - pb.x).abs() < 0.5 && (pa.y - pb.y).abs() <= C_STEP * k + 0.5;
                    (route, pip, adjacent)
                } else { let route = link_route(pa, pb, lane); let pip = Rect::from_center_size(route.at(0.5), vec2(26.0, 18.0)); (route, pip, true) };
                l.links.push(LinkRoute { a: lk.a.clone(), b: lk.b.clone(), route, budget: lk.budget, max_budget: lk.max_budget, pip, always }); }
            _ => l.links_hidden += 1,
        }
    }
    l
}
struct Ctx<'a> { snap: &'a Snapshot, asks: &'a HashMap<String, Ask>, st: &'a HomeState, now_ms: f64, linked: &'a HashSet<&'a str>, /** sidebar size factor */ k: f32 }

fn chat_box(c: &Ctx, it: &Item, project: &str, pname: &str, rect: Rect) -> ChatBox {
    let s = it.s;
    let failed = s.level == Level::Failed || c.snap.stopped_early.contains(&s.session_id);
    let waiting = matches!(s.wait, Wait::On(_));
    let closed = is_closed(s) && !c.st.search.trim().is_empty();
    ChatBox {
        closed, wait: if closed { "closed".into() } else if s.live && !failed { s.wait.line() } else { String::new() }, waiting,
        id: s.session_id.clone(), project: project.into(), project_name: pname.into(), area: it.area.clone(), title: s.name.clone(), part: it.part.clone(),
        status: it.status, failed, rect, dot: pos2(rect.min.x, rect.center().y), del: del_rect(s, it.status, failed, rect, c.st, c.k), close: close_rect(s, it.status, failed, rect, c.st, c.k), cwd: s.cwd.clone(), remote: s.remote_url.clone(),
        age: age_label(c.now_ms, s.last_ts, it.status == Status::Work && !waiting), spend: crate::util::chat_spend(s.cost_usd, s.tokens_total), model: s.model.clone(),
        selected: c.st.sel_chat.as_deref() == Some(&s.session_id), linked: c.linked.contains(s.session_id.as_str()), changed: c.snap.uncommitted.get(&s.session_id).copied().unwrap_or(0), credit: s.credit, unseen: c.st.unseen.contains(&s.session_id),
        agents: if s.live { s.agents_running } else { 0 }, wait_short: if s.live && !failed { short_wait(&s.wait) } else { String::new() }, row_model: None,
    }
}

pub const DEL_W: f32 = 18.0;
/// Where a chat's ✕ sits: the sidebar row's right end, or (status cards) the bottom-right corner / centred when condensed.
fn cross_rect(rect: Rect, st: &HomeState, k: f32) -> Rect {
    if st.mode == Mode::Tree { return Rect::from_min_size(pos2(rect.max.x - (SIDE_DEL + 3.0) * k, rect.center().y - SIDE_DEL * k / 2.0), vec2(SIDE_DEL * k, SIDE_DEL * k)); }
    let dy = if st.condensed { (rect.height() - DEL_W) / 2.0 } else { 4.0 };
    Rect::from_min_size(pos2(rect.max.x - DEL_W - 6.0, rect.max.y - DEL_W - dy), vec2(DEL_W, DEL_W))
}
/// Where a chat's delete ✕ sits, when it can be deleted: any finished chat, or one stopped early unless it is
/// still open in a terminal (that one counts as needing you, so a delete wouldn't stick).
fn del_rect(s: &SessionView, st: Status, failed: bool, rect: Rect, hs: &HomeState, k: f32) -> Option<Rect> {
    let can = st == Status::Done || (s.live && s.level == Level::Ready) || (failed && (s.is_our_chat || !s.live)); // Ready = its turn is over, also when it waits on something
    can.then(|| cross_rect(rect, hs, k))
}

/// Where the close ✕ sits: a live chat run by this dashboard that has no delete ✕.
fn close_rect(s: &SessionView, st: Status, failed: bool, rect: Rect, hs: &HomeState, k: f32) -> Option<Rect> {
    if !(s.is_our_chat && s.live) || del_rect(s, st, failed, rect, hs, k).is_some() { return None; }
    Some(cross_rect(rect, hs, k))
}

fn ask_of(c: &Ctx, s: &SessionView) -> Ask { c.asks.get(&s.session_id).cloned().unwrap_or_else(|| derive_ask(s)) }

fn now_text(c: &Ctx, s: &SessionView) -> String {
    c.snap.last_action.get(&s.session_id).cloned().or_else(|| s.last_activity.clone()).unwrap_or_default()
}

fn button_for(chat: &str, rect: Rect, ask: &Ask) -> ActionButton {
    let r = Rect::from_min_size(pos2(rect.max.x - BTN_W - 8.0, rect.center().y - BTN_H / 2.0), vec2(BTN_W, BTN_H));
    ActionButton { chat: chat.into(), rect: r, kind: if ask.can_allow() { ButtonKind::Allow } else if ask.kind == AskKind::Permission { ButtonKind::Open } else { ButtonKind::Answer }, request_id: ask.request_id.clone(), tip: ask.tip() }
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

/// Narrowest the tree area gets without scrolling: the sidebar, or the three status columns.
pub fn tree_min_width(mode: Mode) -> f32 { match mode { Mode::Tree => SIDE_W, Mode::Status => 2.0 * X_P + 3.0 * 220.0 + 2.0 * STATUS_GAP } }

/// The sidebar width at which the widest row of tree layout `l` shows whole at its size (double-click on the sidebar's edge).
/// `measure(text, font size, bold)` = the text's width in pixels (the painter's fonts; tests pass a fixed width per character). Not clamped: `Dims::new` does that.
pub fn fit_width(l: &Layout, measure: &dyn Fn(&str, f32, bool) -> f32) -> f32 {
    let k = l.k();
    let mut w = 0.0f32;
    // the same pieces the painter (home_tree::show) puts on each row
    let small = |t: &str, gap: f32| if t.is_empty() { 0.0 } else { gap * k + measure(t, 10.0 * k, false) };
    for c in &l.chats {
        let badge = if c.changed > 0 { small(&files_word(c.changed, false), 7.0) } else { 0.0 } + if c.credit { 14.0 * k } else { 0.0 } + if c.unseen { 7.0 * k + measure("new", 10.0 * k, true) } else { 0.0 };
        let extra = small(&row_agents(c), 7.0) + small(&row_spend(c), 7.0) + small(&row_wait_text(c), 7.0);
        w = w.max(c.rect.min.x + 19.0 * k + measure(&c.title, 12.0 * k, false) + extra + badge + (5.0 + SIDE_X) * k + 1.0);
    }
    for a in &l.areas { w = w.max(a.rect.min.x + 2.0 * k + measure(&a.label, 10.0 * k, false) + 20.0 * k + SIDE_X * k); }
    for p in &l.projects {
        let pills: f32 = project_pills(p, false).iter().map(|(t, ..)| measure(t, PPILL_FONT * k, true) + (2.0 * PPILL_PAD + PPILL_GAP) * k).sum();
        let name = if p.name.is_empty() { "Other" } else { &p.name };
        let git = p.git.as_ref().map_or(0.0, |g| (g.zone_w() + 4.0) * k);
        w = w.max(p.rect.min.x + 22.0 * k + measure(name, 12.5 * k, true) + 20.0 * k + pills + git + (6.0 + SIDE_X) * k + 1.0);
    }
    for q in &l.quiet { w = w.max(q.rect.min.x + 13.0 * k + measure(if q.name.is_empty() { "Other" } else { &q.name }, 10.5 * k, false) + (6.0 + SIDE_X) * k); }
    w
}

fn vine(x1: f32, y1: f32, x2: f32, y2: f32, kind: FibreKind) -> Fibre { let c = pos2(x1, y2); Fibre { from: pos2(x1, y1), c1: c, c2: c, to: pos2(x2, y2), kind } }
fn chat_vine(cb: &ChatBox) -> FibreKind { if cb.failed { FibreKind::Fail } else { fibre_kind(cb.status) } }

/// The sidebar outline (design 3 of mockups/ui-compact.html): per project a row, then (only when the project has more than one area) an
/// area caption above that area's chat rows; vines run from the project's dot to every caption and chat. A folded project (`HomeState::folded`) is its row
/// alone; a folded area (`HomeState::collapsed`) is its caption alone.
/// Projects with no chats (and no area to show) are chips at the bottom.
fn tree(l: &mut Layout, c: &Ctx, order: &[(String, String)], by_proj: &HashMap<String, Vec<Item>>, d: &Dims) {
    let k = d.scale;
    let side_w = d.width;
    // the "No chats yet" / "No chats match" line is painted at the top: rows and chips start under it
    let mut y = if l.empty || l.no_match { 30.0 * k } else { 8.0 * k };
    let mut quiet: Vec<(String, String)> = vec![];
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    for (key, name) in order {
        let empty: Vec<Item> = vec![];
        let items = by_proj.get(key).unwrap_or(&empty);
        let n_planned = planned_parts(c.snap, key).len();
        // areas in topic order, then anything unknown, then General; an area with no chats shows only when it is a real one (so it can be renamed / deleted)
        let mut areas: Vec<String> = c.snap.topics.roots(key).iter().map(|n| n.name.clone()).collect();
        for a in items.iter().map(|i| i.area.clone()) { if !a.is_empty() && !areas.iter().any(|x| same(x, &a)) { areas.push(a); } }
        areas.push(String::new());
        let shown: Vec<(&String, Vec<&Item>)> = areas.iter().map(|a| (a, items.iter().filter(|i| same(&i.area, a)).collect::<Vec<_>>())).filter(|(a, rows)| !rows.is_empty() || (!a.is_empty() && !c.st.narrowed())).collect();
        if shown.is_empty() { quiet.push((key.clone(), name.clone())); continue; }
        // captions only when they group something: more than one area and some area with 2+ chats (or a real area with none, so it can be renamed);
        // a project with one chat per area lists its chats flat (the area is in the row's hover)
        let multi = shown.len() > 1 && shown.iter().any(|(a, rows)| rows.len() > 1 || (rows.is_empty() && !a.is_empty()));
        let first_chat = l.chats.len();
        let selected = c.st.sel_project.as_deref() == Some(key.as_str()) || items.iter().any(|i| c.st.sel_chat.as_deref() == Some(&i.s.session_id) && i.status.active());
        let (mut needs, mut working, mut waiting, mut finished) = (0usize, 0usize, 0usize, 0usize);
        for it in items { match it.status { Status::Need => needs += 1, Status::Work => working += 1, Status::Wait => waiting += 1, _ => finished += 1 } }

        let py = y;
        let trunk_y = py + (P_H - 2.0) * k;
        let prect = Rect::from_min_size(pos2(SIDE_X * k, py), vec2(side_w - 2.0 * SIDE_X * k, P_H * k));
        y += P_STEP * k;
        let folded = c.st.folded.contains(key);
        for (area, rows) in shown.iter().filter(|_| !folded) {
            let (mut ax, mut ay, mut cx) = (TRUNK_X * k, trunk_y, CHAT_X * k);
            let mut fold_rows = false;
            if multi || rows.is_empty() {
                let astatus = rows.iter().map(|i| i.status).reduce(worst).unwrap_or(Status::Done);
                let kind = if astatus == Status::Done && rows.iter().any(|i| i.s.level == Level::Failed || c.snap.stopped_early.contains(&i.s.session_id)) { FibreKind::Fail } else { fibre_kind(astatus) };
                let crect = Rect::from_min_size(pos2(CAPT_X * k, y), vec2(side_w - (CAPT_X + SIDE_X) * k, CAPT_H * k));
                l.fibres.push(vine(TRUNK_X * k, trunk_y, CHAT_X * k, y + CAPT_H * k / 2.0, kind));
                let label = if area.is_empty() { "Unfiled".to_string() } else { (*area).clone() };
                fold_rows = c.st.collapsed.contains(&area_key(key, area));
                l.areas.push(AreaBox { project: key.clone(), path: (*area).clone(), label, rect: crect, count: rows.len(), status: astatus, folded: fold_rows, tokens: 0 });
                ax = (CAPT_X + 4.0) * k; ay = y + (CAPT_H - 2.0) * k; cx = CHAT_X_AREA * k; y += CAPT_H * k;
            }
            for it in rows.iter().filter(|_| !fold_rows) {
                let rect = Rect::from_min_size(pos2(cx, y), vec2(side_w - cx - SIDE_X * k, C_H * k));
                let mut cb = chat_box(c, it, key, name, rect);
                cb.dot = pos2(cx + 10.0 * k, rect.center().y);
                l.fibres.push(vine(ax, ay, cx, rect.center().y, chat_vine(&cb)));
                l.chats.push(cb);
                y += C_STEP * k;
            }
        }
        set_row_models(&mut l.chats[first_chat..]);
        let git = c.snap.git.get(key).map(|g| GitLine { branch: g.branch.clone(), changed: g.changed(), ahead: g.ahead, behind: g.behind, upstream: g.upstream, gone: g.gone, ask: g.ask, far: g.far.is_some() });
        let pb = ProjectBox { path: key.clone(), name: name.clone(), rect: prect, bottom: (y - (C_STEP - C_H) * k).max(prect.max.y), needs, working, waiting, finished, planned: n_planned, quiet: false, unseen: items.iter().filter(|it| c.st.unseen.contains(&it.s.session_id)).count(), selected, folded, git, broken: c.snap.board_auto.broken.get(key).cloned(), scale: k };
        if !key.is_empty() { l.news.push(NewBox { project: key.clone(), rect: pb.new_chat_rect() }); }
        l.projects.push(pb);
        y += P_GAP * k;
    }
    // projects with no chats: a "No chats · N" caption, then all of them as a wrap of small chips (a click starts a chat there; nothing folds)
    // last used first (newest Claude Code transcript in the project, `Snapshot.project_used`); projects with chats keep the user's own order
    quiet.sort_by(|a, b| c.snap.project_used.get(&b.0).copied().unwrap_or(0.0).total_cmp(&c.snap.project_used.get(&a.0).copied().unwrap_or(0.0)));
    if !quiet.is_empty() {
        y += 4.0 * k;
        l.quiet_bar = Some(QuietBar { rect: Rect::from_min_size(pos2(SIDE_X * k, y), vec2(side_w - 2.0 * SIDE_X * k, CAPT_H * k)), count: quiet.len(), folded: false });
        y += (CAPT_H + 5.0) * k;
        let (x0, x1) = (SIDE_X * k, side_w - SIDE_X * k);
        let mut x = x0;
        for (qk, n) in &quiet {
            let w = chip_w(if n.is_empty() { "Other" } else { n }, k).min(x1 - x0);
            if x > x0 && x + w > x1 { x = x0; y += (QCHIP_H + QCHIP_GAP) * k; }
            l.quiet.push(QuietChip { project: qk.clone(), name: n.clone(), broken: c.snap.board_auto.broken.get(qk).cloned(), rect: Rect::from_min_size(pos2(x, y), vec2(w, QCHIP_H * k)) });
            x += w + QCHIP_GAP * k;
        }
        y += (QCHIP_H + QCHIP_GAP) * k;
    }
    l.size = vec2(side_w, y + 30.0 * k);
}

/// Every sidebar chat row shows its model next to the spend (user 2026-12-18: hiding the project's usual model lost it).
fn set_row_models(chats: &mut [ChatBox]) {
    for c in chats.iter_mut() { c.row_model = c.model.as_deref().map(crate::util::pretty_model).filter(|m| !m.is_empty()); }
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
            l.projects.push(ProjectBox { path: n.to_string(), name: n.to_string(), rect: Rect::from_min_size(pos2(0.0, i as f32 * 100.0), vec2(200.0, 80.0)), bottom: i as f32 * 100.0 + 80.0, needs: 0, waiting: 0, working: 0, finished: 0, planned: 0, unseen: 0, quiet: false, selected: false, folded: false, git: None, broken: None, scale: 1.0 });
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
        let rects: Vec<Rect> = l.areas.iter().map(|x| x.rect).chain(l.chats.iter().map(|c| c.rect)).collect();
        no_overlap(&rects);
        let act = HomeAction::EditArea { project: proj.clone(), path: None };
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

    fn project_of(s: &Snapshot, x: &SessionView) -> Option<String> { crate::backend::project_key(&s.projects, &x.cwd) }

    #[test]
    fn tree_is_one_sidebar_column() {
        let (s, l) = tree_layout(&HomeState::default());
        assert!(!l.empty && l.headers.is_empty(), "no PROJECTS / AREAS / CHATS header row");
        // every chat stays (finished ones too, until deleted); nothing folds, planned parts are only counted
        assert_eq!(l.chats.len(), s.sessions.len());
        assert!(l.chats.iter().any(|c| c.status == Status::Done));
        assert!(l.nows.is_empty() && l.buttons.is_empty() && l.planned.is_empty() && l.folds.is_empty() && l.bars.is_empty() && l.quiet_head.is_none());
        // projects with chats are rows; the ones without are chips under the rows, all shown
        let with_chats: HashSet<String> = s.sessions.iter().filter_map(|x| project_of(&s, x)).collect();
        assert!(l.projects.len() == with_chats.len() && l.projects.iter().all(|p| with_chats.contains(&p.path)));
        assert!(l.quiet.len() == 14 - with_chats.len() && l.quiet.iter().all(|q| !with_chats.contains(&q.project) && q.rect.min.y > l.projects.last().unwrap().bottom));
        // one column: everything inside SIDE_W, rows of the specified heights, chats right of their project's trunk
        assert_eq!(l.size.x, SIDE_W);
        assert!(l.chats.iter().all(|c| c.rect.height() == C_H && c.rect.min.x >= CHAT_X && c.rect.max.x <= SIDE_W - SIDE_X && (c.dot.x - c.rect.min.x - 10.0).abs() < 0.01));
        assert!(l.projects.iter().all(|p| p.rect.height() == P_H && p.rect.min.x == SIDE_X && p.rect.max.x == SIDE_W - SIDE_X && p.bottom >= p.rect.max.y));
        assert!(l.areas.iter().all(|a| a.rect.height() == CAPT_H));
        let mut rects: Vec<Rect> = l.chats.iter().map(|c| c.rect).chain(l.projects.iter().map(|p| p.rect)).chain(l.areas.iter().map(|a| a.rect)).chain(l.quiet.iter().map(|q| q.rect)).collect();
        no_overlap(&rects);
        rects.extend(l.chats.iter().filter_map(|c| c.del.or(c.close)));
        assert!(rects.iter().all(|r| r.min.x >= 0.0 && r.max.x <= SIDE_W && r.max.y <= l.size.y));
        // rows come top to bottom in project order
        assert!(l.projects.windows(2).all(|w| w[0].bottom < w[1].rect.min.y));
        // the width asked for makes no difference
        let narrow = build(&s, &HashMap::new(), &HomeState::default(), 300.0, home_demo::NOW);
        assert_eq!(narrow.size.x, SIDE_W);
        assert_eq!(tree_min_width(Mode::Tree), SIDE_W);
    }

    #[test]
    fn sidebar_scales_rows_hit_rects_and_width() {
        let (s, a) = demo();
        let base = build(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW);
        for (scale, width) in [(1.0f32, SIDE_W), (1.6, 432.0), (1.8, 486.0)] {
            let d = Dims { scale, width };
            let l = build_dims(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW, &d);
            assert_eq!((l.size.x, l.k(), l.side_w), (width, scale, width));
            assert_eq!(l.chats.len(), base.chats.len());
            let mut rects: Vec<Rect> = l.chats.iter().map(|c| c.rect).chain(l.projects.iter().map(|p| p.rect)).chain(l.areas.iter().map(|x| x.rect)).chain(l.quiet.iter().map(|q| q.rect)).collect();
            no_overlap(&rects);
            // row heights, indents, dots and crosses are the base numbers times the scale
            assert!(l.chats.iter().all(|c| (c.rect.height() - C_H * scale).abs() < 0.01 && (c.dot.x - c.rect.min.x - 10.0 * scale).abs() < 0.01 && c.rect.max.x <= width - SIDE_X * scale + 0.01));
            assert!(l.projects.iter().all(|p| (p.rect.height() - P_H * scale).abs() < 0.01 && p.bottom >= p.rect.max.y));
            assert!(l.areas.iter().all(|x| (x.rect.height() - CAPT_H * scale).abs() < 0.01));
            for c in &l.chats { if let Some(x) = c.del.or(c.close) { assert!((x.width() - SIDE_DEL * scale).abs() < 0.01 && c.rect.contains_rect(x)); } }
            rects.extend(l.chats.iter().filter_map(|c| c.del.or(c.close)));
            assert!(rects.iter().all(|r| r.min.x >= 0.0 && r.max.x <= width + 0.01 && r.max.y <= l.size.y));
            assert!(l.projects.windows(2).all(|w| w[0].bottom < w[1].rect.min.y));
            // hit rects match what is drawn: a click in the middle of every row, dot, pill and badge lands on it
            for c in &l.chats { assert_eq!(l.hit(c.dot), Hit::Dot(c.id.clone())); let p = pos2(c.rect.min.x + 12.0 * scale + DOT_R * scale, c.rect.center().y); if c.del.or(c.close).is_none_or(|x| !x.contains(p)) { assert_eq!(l.hit(p), Hit::Chat(c.id.clone()), "{scale}"); } }
            for c in l.chats.iter().filter(|c| c.del.is_some()) { assert_eq!(l.hit(c.del.unwrap().center()), Hit::Delete(c.id.clone())); }
            for p in &l.projects {
                assert_eq!(l.hit(pos2(p.rect.min.x + 3.0, p.rect.center().y)), Hit::Project(p.path.clone()));
                if p.path.is_empty() { continue; }
                assert!((p.new_chat_rect().height() - PILL_H * scale).abs() < 0.01 && p.rect.contains_rect(p.new_chat_rect()));
                assert_eq!(l.hit(p.new_chat_rect().center()), Hit::New(p.path.clone()));
                if let Some(g) = p.git_rect() { assert!((g.width() - p.git.as_ref().unwrap().zone_w() * scale).abs() < 0.01); assert_eq!(l.hit(g.center()), Hit::Git(p.path.clone())); assert!(p.new_chat_rect().max.x <= g.min.x + 0.01); }
            }
            for q in &l.quiet { assert_eq!(l.hit(q.rect.center()), Hit::Quiet(q.project.clone())); }
        }
        // a bigger scale makes the tree taller; scale 1.0 at SIDE_W is the old layout
        let big = build_dims(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW, &Dims { scale: 1.6, width: 432.0 });
        assert!(big.size.y > base.size.y * 1.5);
        let one = build_dims(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW, &Dims::base());
        assert_eq!((one.size, one.chats[3].rect), (base.size, base.chats[3].rect));
        // status mode ignores the size
        let st = build_dims(&s, &a, &HomeState { mode: Mode::Status, ..Default::default() }, 1600.0, home_demo::NOW, &Dims { scale: 1.8, width: 500.0 });
        assert_eq!(st.k(), 1.0);
        assert!(st.chats.iter().all(|c| c.rect.height() == STATUS_CARD_H));
    }

    #[test]
    fn links_scale_with_the_sidebar() {
        let (s, a) = demo();
        let l1 = build_dims(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW, &Dims { scale: 1.0, width: SIDE_W });
        let l2 = build_dims(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW, &Dims { scale: 1.6, width: 432.0 });
        assert!(!l1.links.is_empty() && l1.links.len() == l2.links.len());
        for (a, b) in l1.links.iter().zip(&l2.links) {
            assert_eq!(a.a, b.a);
            // the arc leaves the dot and bulges left of it by more at the bigger size, never out of the column
            let (ba, bb) = (a.route.from.x - a.route.c1.x, b.route.from.x - b.route.c1.x);
            assert!(bb > ba * 1.3 && b.route.c1.x >= 0.0, "{ba} {bb}");
        }
    }

    #[test]
    fn dims_clamp_and_fit_width() {
        assert_eq!(Dims::new(0.5, None, 600.0).scale, SCALE_MIN);
        assert_eq!(Dims::new(9.0, None, 600.0).scale, SCALE_MAX);
        assert_eq!(Dims::new(f32::NAN, None, 600.0).scale, SCALE_DEFAULT);
        assert_eq!(Dims::new(1.2, None, 900.0).width, SIDE_W * 1.2);
        assert_eq!(Dims::new(1.0, Some(50.0), 900.0).width, SIDE_W_MIN);
        assert_eq!(Dims::new(1.0, Some(5000.0), 640.0).width, 640.0);
        assert_eq!(Dims::new(1.0, Some(5000.0), 100.0).width, SIDE_W_MIN, "a tiny window never makes it narrower than the minimum");
        // fit_width: grows with the text and with the scale, and is the widest row's right end
        let (s, a) = demo();
        let per_char = |t: &str, size: f32, _b: bool| t.chars().count() as f32 * size * 0.5;
        let w = |sc: f32| { let l = build_dims(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW, &Dims::new(sc, None, 2000.0)); (fit_width(&l, &per_char), l) };
        let (w1, l1) = w(1.0);
        let (w2, _) = w(1.6);
        assert!(w1 > 100.0 && w2 > w1 * 1.4, "{w1} {w2}");
        let longest = l1.chats.iter().max_by_key(|c| c.title.chars().count()).unwrap();
        assert!(w1 >= longest.rect.min.x + 19.0 + longest.title.chars().count() as f32 * 6.0);
        assert!(fit_width(&Layout::default(), &per_char) == 0.0);
    }

    #[test]
    fn captions_only_for_projects_with_more_than_one_area() {
        let (s, l) = tree_layout(&HomeState::default());
        for p in &l.projects {
            let areas: HashSet<String> = l.chats.iter().filter(|c| c.project == p.path).map(|c| c.area.to_lowercase()).collect();
            let captions = l.areas.iter().filter(|a| a.project == p.path).count();
            let grouped = l.chats.iter().filter(|c| c.project == p.path).any(|c| l.chats.iter().filter(|d| d.project == p.path && d.area.eq_ignore_ascii_case(&c.area)).count() > 1);
            if areas.len() > 1 && grouped { assert_eq!(captions, areas.len(), "{}", p.name); } else { assert_eq!(captions, 0, "{}: one area or one chat per area, no caption", p.name); }
        }
        let beyond = s.projects.iter().find(|p| p.name == "Beyond").unwrap().path.clone();
        assert!(l.areas.iter().filter(|a| a.project == beyond).count() >= 5);
        assert!(l.projects.iter().any(|p| !l.areas.iter().any(|a| a.project == p.path)), "the demo has single-area projects");
        // chats under a caption sit deeper than chats of a project without
        let deep = l.chats.iter().find(|c| c.project == beyond).unwrap();
        assert_eq!(deep.rect.min.x, CHAT_X_AREA);
        let flat = l.chats.iter().find(|c| !l.areas.iter().any(|a| a.project == c.project)).unwrap();
        assert_eq!(flat.rect.min.x, CHAT_X);
        // each caption sits above its own chats
        for a in &l.areas {
            let rows: Vec<&ChatBox> = l.chats.iter().filter(|c| c.project == a.project && c.area.eq_ignore_ascii_case(&a.path)).collect();
            if rows.is_empty() { continue; }
            assert!(a.rect.max.y <= rows[0].rect.min.y && rows.windows(2).all(|w| w[0].rect.max.y <= w[1].rect.min.y));
            assert_eq!(a.count, rows.len());
        }
    }

    #[test]
    fn words_shrink_before_names_are_cut() {
        assert_eq!((files_word(1, false), files_word(3, false), files_word(3, true)), ("1 file".into(), "3 files".into(), "3".into()));
        // project row: name 60 wide, pills 150 / 40, git 50 / 20
        let p = |room| project_fit(room, 60.0, 30.0, [150.0, 40.0], [50.0, 20.0]);
        assert_eq!(p(260.0), (Some(false), false));
        assert_eq!(p(259.0), (Some(false), true), "the files go to a number first");
        assert_eq!(p(229.0), (Some(true), true));
        assert_eq!(p(119.0), (Some(true), true), "numbers stay while the name keeps its least");
        assert_eq!(p(89.0), (None, true));
        // chat row: name 100 (least 60), files 40 / 15, model + spend 80 / 30, waits 50 / 30
        let c = |room| chat_fit(room, 100.0, 60.0, 0.0, [40.0, 15.0], [80.0, 30.0, 0.0], [50.0, 30.0]);
        assert_eq!(c(270.0), (false, 0));
        assert_eq!(c(269.0), (true, 0), "3 files goes to 3 while the name is still whole");
        assert_eq!(c(185.0), (true, 0), "the model stays while the name keeps its least");
        assert_eq!(c(184.0), (true, 1));
        assert_eq!(c(100.0), (true, 2));
    }

    #[test]
    fn project_row_controls_do_not_overlap() {
        let (_, l) = tree_layout(&HomeState::default());
        assert!(l.projects.iter().any(|p| p.git.is_some()));
        // the widest git line there can be, and none at all, next to the demo's
        let mut wide = l.projects[0].clone();
        wide.git = Some(GitLine { branch: "main".into(), changed: 123, ahead: 12, behind: 34, upstream: true, gone: false, ask: false, far: false });
        let mut bare = l.projects[0].clone();
        bare.git = None;
        for p in l.projects.iter().chain([&wide, &bare]) {
            let mut r = vec![p.new_chat_rect()];
            if let Some(g) = p.git_rect() { r.push(g); }
            no_overlap(&r);
            assert!(r.iter().all(|x| p.rect.contains(x.min) && p.rect.contains(x.max)), "{}: controls inside the row", p.name);
            if !std::ptr::eq(p, &wide) { assert!(p.new_chat_rect().min.x > p.rect.min.x + 60.0, "{}: room left of the pills", p.name); }
        }
        // every project (not "Other") has its "+ chat" pill, which starts a chat there; the git badges and the row itself have their own hits
        for p in l.projects.iter().filter(|p| !p.path.is_empty()) {
            let nb = l.news.iter().find(|n| n.project == p.path).expect("+ chat pill");
            assert_eq!(l.click(nb.rect.center()), Some(HomeAction::NewChat { project: Some(p.path.clone()) }));
            if let Some(g) = p.git_rect() { assert_eq!(l.click(g.center()), Some(HomeAction::OpenGit(p.path.clone()))); }
            assert_eq!(l.click(pos2(p.rect.min.x + 30.0, p.rect.center().y)), Some(HomeAction::ToggleProject(p.path.clone())));
        }
        // the ✕ of a chat row is inside the row and clear of its status dot
        for c in &l.chats { if let Some(d) = c.del.or(c.close) { assert!(c.rect.contains(d.min) && c.rect.contains(d.max) && d.min.x > c.dot.x + DOT_R); } }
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
        // a search finds the closed ones too, marked
        let gone = s2.sessions.iter().find(|x| !x.live).unwrap();
        let find = |hide_done, search: &str| build(&s2, &HashMap::new(), &HomeState { hide_done, search: search.into(), ..Default::default() }, 1400.0, 0.0);
        let row = find(true, &gone.name).chats.into_iter().find(|c| c.id == gone.session_id).expect("the search lists a closed chat");
        assert_eq!((row_wait_text(&row).as_str(), row.wait.as_str()), ("closed", "closed"));
        assert!(!find(true, &gone.name).done.contains(&gone.session_id) && find(false, &gone.name).done.contains(&gone.session_id), "Clear done leaves the hidden ones");
        assert!(find(true, " ").chats.iter().all(|c| c.id != gone.session_id) && find(false, "").chats.iter().all(|c| !c.closed));
        let open = s2.sessions.iter().find(|x| x.live).unwrap();
        assert!(!find(true, &open.name).chats.iter().find(|c| c.id == open.session_id).unwrap().closed);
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
    fn planned_parts_are_counted_not_listed_in_the_sidebar() {
        let (s, l) = tree_layout(&HomeState::default());
        let beyond = s.projects.iter().find(|p| p.name == "Beyond").unwrap().path.clone();
        let n = planned_parts(&s, &beyond).len();
        assert!(n > 0);
        assert_eq!(l.projects.iter().find(|p| p.path == beyond).unwrap().planned, n);
        // an old "expanded" project changes nothing: there is no fold
        let mut st = HomeState::default();
        assert!(st.apply(&HomeAction::ToggleFold(beyond.clone())));
        let (_, l2) = tree_layout(&st);
        assert!(l2.planned.is_empty() && l2.folds.is_empty() && l2.chats.len() == l.chats.len() && l2.size == l.size);
    }

    #[test]
    fn project_and_area_clicks_fold_and_unfold() {
        let (_, l) = tree_layout(&HomeState::default());
        // a project row click folds its areas and chats away, a second one drops them down again
        let pb = l.projects.iter().find(|p| l.chats.iter().filter(|c| c.project == p.path).count() > 0).unwrap().clone();
        let act = l.click(pos2(pb.rect.min.x + 30.0, pb.rect.center().y)).unwrap();
        assert_eq!(act, HomeAction::ToggleProject(pb.path.clone()));
        let mut st = HomeState::default();
        assert!(st.apply(&act));
        assert_eq!(st.sel_project.as_deref(), Some(pb.path.as_str()));
        let (_, f) = tree_layout(&st);
        assert!(f.chats.iter().all(|c| c.project != pb.path) && f.areas.iter().all(|a| a.project != pb.path));
        let fp = f.projects.iter().find(|p| p.path == pb.path).unwrap();
        assert!(fp.folded && fp.bottom >= fp.rect.max.y && fp.needs + fp.working + fp.waiting + fp.finished == pb.needs + pb.working + pb.waiting + pb.finished, "the row keeps its counts");
        assert!(f.chats.len() < l.chats.len() && f.size.y < l.size.y);
        assert!(st.apply(&HomeAction::ToggleProject(pb.path.clone())));
        let (_, u) = tree_layout(&st);
        assert_eq!(u.chats.len(), l.chats.len());
        // an area caption click folds that area's rows; the caption stays (with its count)
        let ab = l.areas.iter().find(|a| a.count > 0).unwrap().clone();
        let act = l.click(ab.rect.center()).unwrap();
        assert_eq!(act, HomeAction::FoldArea { project: ab.project.clone(), area: ab.path.clone() });
        let mut st = HomeState::default();
        assert!(st.apply(&act));
        let (_, f) = tree_layout(&st);
        let fa = f.areas.iter().find(|a| a.project == ab.project && a.path == ab.path).unwrap();
        assert!(fa.folded && fa.count == ab.count);
        assert_eq!(f.chats.len(), l.chats.len() - ab.count);
        assert!(f.chats.iter().all(|c| !(c.project == ab.project && c.area.eq_ignore_ascii_case(&ab.path))));
        assert!(st.apply(&act));
        assert_eq!(tree_layout(&st).1.chats.len(), l.chats.len());
    }

    #[test]
    fn clear_done_lists_finished_chats_only_folded_ones_too() {
        let (s, l) = tree_layout(&HomeState::default());
        assert!(!l.done.is_empty());
        for id in &l.done { let sv = s.sessions.iter().find(|x| &x.session_id == id).unwrap(); assert!(status_of(sv) == Status::Done && sv.level != Level::Failed && !s.stopped_early.contains(id)); }
        let all = s.sessions.iter().filter(|x| status_of(x) == Status::Done && x.level != Level::Failed && !s.stopped_early.contains(&x.session_id)).count();
        assert_eq!(l.done.len(), all);
        let st = HomeState { folded: l.projects.iter().map(|p| p.path.clone()).collect(), ..Default::default() };
        let (_, f) = tree_layout(&st);
        assert!(f.chats.is_empty());
        assert_eq!(f.done.len(), l.done.len(), "folded projects' finished chats are still cleared");
    }

    #[test]
    fn project_without_chats_is_a_chip() {
        let (mut s, _) = demo();
        let empty = s.projects.iter().find(|p| !s.sessions.iter().any(|x| crate::backend::project_key(&s.projects, &x.cwd).as_deref() == Some(&p.path))).unwrap().clone();
        let l = build(&s, &HashMap::new(), &HomeState::default(), 1600.0, home_demo::NOW);
        let q = l.quiet.iter().find(|q| q.project == empty.path).expect("a chip");
        assert!(!l.projects.iter().any(|p| p.path == empty.path) && (q.rect.height() - QCHIP_H).abs() < 0.01);
        assert_eq!(l.click(q.rect.center()), Some(HomeAction::NewChat { project: Some(empty.path.clone()) }), "a click starts a chat there");
        assert!(!l.chats.iter().any(|c| c.project == empty.path) && !l.areas.iter().any(|a| a.project == empty.path));
        // chips wrap inside the column and never overlap
        no_overlap(&l.quiet.iter().map(|q| q.rect).collect::<Vec<_>>());
        assert!(l.quiet.iter().all(|q| q.rect.min.x >= SIDE_X - 0.01 && q.rect.max.x <= SIDE_W - SIDE_X + 0.01) && l.quiet.windows(2).any(|w| w[1].rect.min.y > w[0].rect.min.y));
        // a real area on a project with no chats keeps the project a row (so the area can be renamed or deleted)
        std::sync::Arc::make_mut(&mut s.topics).add(&empty.path, "Fresh area").unwrap();
        let l = build(&s, &HashMap::new(), &HomeState::default(), 1600.0, home_demo::NOW);
        assert!(l.projects.iter().any(|p| p.path == empty.path) && l.areas.iter().any(|a| a.project == empty.path && a.path == "Fresh area" && a.count == 0));
        // no chats at all: the chips start under the "No chats yet" line, not on it
        let (mut s, _) = demo();
        s.sessions = Default::default(); s.plans = Default::default();
        let l = build(&s, &HashMap::new(), &HomeState::default(), 1600.0, home_demo::NOW);
        assert!(l.empty && !l.quiet.is_empty() && l.quiet.iter().all(|q| q.rect.min.y >= 28.0), "chips sit below the message");
    }

    #[test]
    fn vines_join_rows() {
        let (_, l) = tree_layout(&HomeState::default());
        for a in &l.areas {
            let p = l.projects.iter().find(|p| p.path == a.project).unwrap();
            assert!(l.fibres.iter().any(|f| f.from == pos2(TRUNK_X, p.rect.max.y - 2.0) && f.to == pos2(CHAT_X, a.rect.center().y)), "project->caption {}", a.label);
        }
        for c in &l.chats {
            let cap = l.areas.iter().find(|a| a.project == c.project && a.path.eq_ignore_ascii_case(&c.area));
            let f = l.fibres.iter().find(|f| f.to == pos2(c.rect.min.x, c.rect.center().y)).expect("vine to the row");
            let want = if c.failed { FibreKind::Fail } else { match c.status { Status::Need => FibreKind::Need, Status::Work => FibreKind::Work, _ => FibreKind::Done } };
            assert_eq!(f.kind, want, "{}", c.title);
            match cap { Some(a) => assert_eq!(f.from, pos2(CAPT_X + 4.0, a.rect.max.y - 2.0)), None => assert_eq!(f.from.x, TRUNK_X) }
            assert!(f.from.y < f.to.y && f.c1 == f.c2 && f.c1 == pos2(f.from.x, f.to.y), "an elbow: down, then across");
        }
        assert!(l.fibres.iter().all(|f| f.from.x >= 0.0 && f.to.x <= SIDE_W));
        let f = &l.fibres[0];
        assert_eq!(f.at(0.0), f.from);
        assert_eq!(f.at(1.0), f.to);
    }

    #[test]
    fn quiet_projects_fold_under_their_caption_and_recent_sort_puts_the_newest_chat_first() {
        let snap = home_demo::demo_snapshot();
        let mut st = HomeState { mode: Mode::Tree, ..Default::default() };
        let l = build(&snap, &HashMap::new(), &st, 900.0, home_demo::NOW);
        let quiet: Vec<String> = l.quiet.iter().map(|q| q.project.clone()).collect();
        let qb = l.quiet_bar.clone().expect("the demo has projects without chats");
        assert_eq!(qb.count, quiet.len());
        assert!(!qb.folded && l.quiet.iter().all(|q| q.rect.min.y > qb.rect.max.y), "the caption sits above them");
        // nothing folds any more: a saved "folded" still shows every chip
        st.quiet_folded = true;
        let f = build(&snap, &HashMap::new(), &st, 900.0, home_demo::NOW);
        assert_eq!(f.quiet.len(), quiet.len());
        // the projects with chats keep the saved order; the quiet ones go by last use, newest first
        st.quiet_folded = false;
        let mut sn = snap.clone();
        let used: HashMap<String, f64> = quiet.iter().enumerate().map(|(i, p)| (p.clone(), i as f64)).collect(); // the last one was used most recently
        sn.project_used = std::sync::Arc::new(used);
        let r = build(&sn, &HashMap::new(), &st, 900.0, home_demo::NOW);
        let busy = |l: &Layout| l.projects.iter().map(|p| p.path.clone()).collect::<Vec<_>>();
        assert_eq!(busy(&r), busy(&l), "projects with chats: the user's own order");
        let q: Vec<String> = r.quiet.iter().map(|q| q.project.clone()).collect();
        assert_eq!(q, quiet.iter().rev().cloned().collect::<Vec<_>>());
    }

    #[test]
    fn unseen_chats_get_their_dot_and_their_project_counts_them() {
        let snap = home_demo::demo_snapshot();
        let s = snap.sessions.iter().find(|x| x.live && x.level == Level::Ready).unwrap();
        let mut st = HomeState { mode: Mode::Tree, ..Default::default() };
        st.unseen.insert(s.session_id.clone());
        let l = build(&snap, &HashMap::new(), &st, 900.0, home_demo::NOW);
        assert!(l.chats.iter().all(|c| c.unseen == (c.id == s.session_id)));
        let c = l.chats.iter().find(|c| c.unseen).unwrap();
        assert!(l.projects.iter().all(|p| p.unseen == (p.path == c.project) as usize), "only its project counts one");
        st.folded.insert(c.project.clone());
        let f = build(&snap, &HashMap::new(), &st, 900.0, home_demo::NOW);
        assert_eq!(f.projects.iter().find(|p| p.path == c.project).unwrap().unseen, 1, "a folded project still says it has a new one");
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
        // the start of a report is not the question at its end, whatever words are in it; a reply that is one question is
        for (wait, act, words) in [(Wait::Reply(String::new()), "Fixed two things: the parser and the cache.", ""), (Wait::Reply(String::new()), "The folder permissions are wrong, so the upload fails.", ""), (Wait::Decision(String::new()), "Tests pass: shall I push?", "Tests pass: shall I push?")] {
            (sv.wait, sv.last_activity) = (wait, Some(act.into()));
            let a = derive_ask(&sv);
            assert_eq!((a.kind, a.words().as_str()), (AskKind::Question, words), "{act}");
        }
        // a terminal session's permission prompt names the call it asks about
        for (act, code) in [("Running Bash: git push origin main", Some("Bash: git push origin main")), ("Last: Read src/a.rs", None)] {
            (sv.wait, sv.last_activity) = (Wait::Ok, Some(act.into()));
            let a = derive_ask(&sv);
            assert_eq!((a.kind, a.code.as_deref()), (AskKind::Permission, code));
        }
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
    fn planned_card_click_opens_plan_tab() {
        // status mode lists the planned parts as cards
        let (s, a) = demo();
        let l = build(&s, &a, &HomeState { mode: Mode::Status, ..Default::default() }, 1600.0, home_demo::NOW);
        let p = l.planned.first().unwrap();
        match l.click(p.rect.center()) { Some(HomeAction::OpenPlan { project, area }) => { assert_eq!((project, area), (p.project.clone(), p.area.clone())); } o => panic!("{o:?}") }
    }

    #[test]
    fn links_stay_inside_the_sidebar() {
        let (mut s, a) = demo();
        let ids: Vec<String> = s.sessions.iter().map(|x| x.session_id.clone()).collect();
        s.links.clear();
        for i in 0..ids.len() { for k in [1usize, 7, 11] { if i + k < ids.len() { s.links.push(crate::backend::LinkView { a: ids[i].clone(), b: ids[i + k].clone(), budget: 8, max_budget: 8, queued: 0 }); } } }
        let l = build(&s, &a, &HomeState::default(), 1600.0, home_demo::NOW);
        assert_eq!(l.links.len(), s.links.len());
        for lk in &l.links {
            let (ca, cb) = (l.chat(&lk.a).unwrap(), l.chat(&lk.b).unwrap());
            assert_eq!((lk.route.from, lk.route.to), (ca.dot, cb.dot), "links join the status dots");
            for q in [lk.route.from, lk.route.c1, lk.route.c2, lk.route.to] { assert!(q.x >= 0.0 && q.x <= SIDE_W, "{q:?}"); }
            assert!(lk.route.c1.x < lk.route.from.x.min(lk.route.to.x), "bulges left of both dots");
            // the pip sits beside one end's dot (or is left out when both are full), never on another row's label
            if lk.pip == Rect::NOTHING { continue; }
            assert!([ca, cb].iter().any(|c| (lk.pip.center().y - c.dot.y).abs() < 0.5 && lk.pip.max.x < c.dot.x) && lk.pip.min.x >= 0.0, "{:?}", lk.pip);
            assert!(!l.areas.iter().any(|a| a.rect.intersects(lk.pip)) && !l.projects.iter().any(|p| p.rect.intersects(lk.pip)), "pip on a caption or project row");
        }
        for lk in &l.links { let (ca, cb) = (l.chat(&lk.a).unwrap(), l.chat(&lk.b).unwrap()); assert!(lk.always == ((ca.dot.y - cb.dot.y).abs() <= C_STEP + 0.5 && ca.dot.x == cb.dot.x), "only next-door rows draw the route at rest"); }
        assert!(l.links.iter().filter(|lk| lk.pip != Rect::NOTHING).count() * 2 > l.links.len(), "most links keep a pip");
        for (i, a) in l.links.iter().enumerate() { for b in &l.links[i + 1..] { assert!(!a.pip.intersects(b.pip), "pips overlap: {:?} {:?}", a.pip, b.pip); } }
    }

    #[test]
    fn empty_and_single_project() {
        let st = HomeState::default();
        let empty = build(&Snapshot::default(), &HashMap::new(), &st, 1600.0, 0.0);
        assert!(empty.empty && empty.chats.is_empty() && empty.projects.is_empty() && empty.quiet.is_empty());
        assert!(empty.headers.is_empty(), "the sidebar has no header row");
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
        assert!(l.projects.len() == 1 && l.quiet.is_empty() && l.news.len() == 1 && l.chats.is_empty(), "its topics keep the project a row");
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
    fn your_turn_lines() {
        let (mut s, mut a) = demo();
        let st = HomeState::default();
        let l = build(&s, &a, &st, 1600.0, home_demo::NOW);
        // the demo's two chats that wait on you, in project order; "Alert rules" (stopped early) is not one of them
        let got: Vec<(&str, &str, TurnKind)> = l.turns.iter().map(|t| (t.title.as_str(), t.reason.as_str(), t.kind)).collect();
        assert_eq!(got, [("Cave noise", "decision", TurnKind::Answer), ("ffmpeg queue", "OK a command", TurnKind::Allow)]);
        assert_eq!(l.turns[1].action(), HomeAction::Allow { chat: l.turns[1].chat.clone(), request_id: Some("req-ffmpeg".into()) });
        assert_eq!(l.turns[0].action(), HomeAction::OpenChat(l.turns[0].chat.clone()));
        assert!(l.turns[1].tip.contains("ffmpeg -hwaccel"), "the command is in the hover");
        // a folded project still lists its waiting chat; status mode has no lines
        let proj = s.projects[0].path.clone();
        let folded = HomeState { folded: [proj].into_iter().collect(), ..Default::default() };
        let lf = build(&s, &a, &folded, 1600.0, home_demo::NOW);
        assert!(lf.chat(&l.turns[0].chat).is_none() && lf.turns.len() == 2);
        assert!(build(&s, &a, &HomeState { mode: Mode::Status, ..Default::default() }, 1600.0, home_demo::NOW).turns.is_empty());
        // a request too long to show in full: Open, on the line and on the status card
        let ff = l.turns[1].chat.clone();
        let short = a[&ff].code.clone();
        a.get_mut(&ff).unwrap().code = Some(format!("echo {}; rm x", "a".repeat(200)));
        let t = turn_lines(&s, &a).into_iter().find(|t| t.chat == ff).unwrap();
        assert_eq!((t.kind, t.action()), (TurnKind::Open, HomeAction::OpenChat(ff.clone())));
        assert!(t.tip.ends_with(" …"), "{}", t.tip);
        let lb = build(&s, &a, &HomeState { mode: Mode::Status, ..Default::default() }, 1600.0, home_demo::NOW);
        let b = lb.buttons.iter().find(|b| b.chat == ff).unwrap();
        assert_eq!((b.kind, lb.click(b.rect.center())), (ButtonKind::Open, Some(HomeAction::OpenChat(ff.clone()))));
        a.get_mut(&ff).unwrap().code = short;
        // a permission prompt with no request to answer (a terminal session's) opens the chat instead of a blind Allow
        a.remove(&ff);
        let t = turn_lines(&s, &a).into_iter().find(|t| t.chat == ff).unwrap();
        assert_eq!((t.kind, t.action()), (TurnKind::Open, HomeAction::OpenChat(ff.clone())));
        // a chat waiting on your reply: Reply
        let cave = l.turns[0].chat.clone();
        a.remove(&cave);
        s.sessions.iter_mut().find(|x| x.session_id == cave).unwrap().wait = Wait::Reply(String::new());
        let t = turn_lines(&s, &a).into_iter().find(|t| t.chat == cave).unwrap();
        assert_eq!((t.kind, t.reason.as_str()), (TurnKind::Reply, "your reply"));
        // the second row: its own words, on one line; none when nothing is known; a chat that is done has no line at all
        assert_eq!(l.turns.iter().map(|t| t.words.as_str()).collect::<Vec<_>>(), ["Cellular automata or 3D noise for the caves?", "ffmpeg -hwaccel cuda -i in.mkv -c:v hevc_nvenc out.mkv"]);
        for (wait, act, words) in [(Wait::Reply("restart it\n from the tray".into()), None, "restart it from the tray"), (Wait::Decision("A or B".into()), None, "A or B"), (Wait::Reply(String::new()), None, "")] {
            { let x = s.sessions.iter_mut().find(|x| x.session_id == cave).unwrap(); x.wait = wait; x.last_activity = act; }
            assert_eq!(turn_lines(&s, &a).into_iter().find(|t| t.chat == cave).unwrap().words, words);
        }
        { let x = s.sessions.iter_mut().find(|x| x.session_id == cave).unwrap(); x.level = Level::Ready; x.wait = Wait::None; }
        assert!(turn_lines(&s, &a).iter().all(|t| t.chat != cave));
        // nobody waits: no lines
        for x in s.sessions.iter_mut() { if x.level == Level::You { x.level = Level::Busy; } }
        assert!(build(&s, &a, &st, 1600.0, home_demo::NOW).turns.is_empty());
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
