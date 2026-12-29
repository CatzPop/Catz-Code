// The engine: background threads gather sessions/usage/limits into a Snapshot the UI just draws.
// Nothing here runs on the UI thread except quick actions (which hand slow work to threads).
use crate::chat::{ChatRef, Chats, OnRemap, Pending, StartOpts};
use crate::transcript::{last_replies, FeedItem, FeedKind, Subagent, Summary, Transcripts};
use crate::usage::*;
use crate::util::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

mod board_ops;
mod chats;
pub mod files;
mod gitops;
mod misc;
mod my_edits;
mod state;
mod store;
mod terms;
mod working;
pub use state::*;
pub use store::*;
pub use chats::closed_text;
pub use working::{loose, reads_list, system_note as working_note};
pub use gitops::{busy_say, GitOp};

/// Backend wakes of the window so far, per call site (file name, line): `main.rs`'s frames log prints the ones of each period.
pub static WAKES: Mutex<std::collections::BTreeMap<(&'static str, u32), u64>> = Mutex::new(std::collections::BTreeMap::new());
/// Wakes the old rules would have made that a site now leaves out (nothing on screen moved), per call site, for the same log line.
pub static SKIPS: Mutex<std::collections::BTreeMap<(&'static str, u32), u64>> = Mutex::new(std::collections::BTreeMap::new());
fn note_wake(at: &'static std::panic::Location<'static>) { note_in(&WAKES, at) }
fn note_in(m: &Mutex<std::collections::BTreeMap<(&'static str, u32), u64>>, at: &'static std::panic::Location<'static>) {
    let f = at.file(); let f = f.rsplit(['/', '\\']).next().unwrap_or(f);
    *m.lock().unwrap().entry((f, at.line())).or_default() += 1;
}
use chats::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// `Failed` = the turn stopped early (usage limit hit or another Claude Code error): idle, but not finished.
pub enum Level { You, Ready, Busy, Done, Failed }

/// Why a live chat that isn't working isn't simply done; the text says what for ("" = not known).
/// `Ok` = a permission prompt, `Reply` = it can't go on until you do or say something, `Decision` = you have to choose,
/// `On` = something that isn't you (background tasks, subagents, another chat, a pull request).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum Wait { #[default] None, Ok, Reply(String), Decision(String), On(String) }

impl Wait {
    /// Badge text ("Needs a decision", "Waiting on PR #50"); None for `Wait::None`.
    pub fn label(&self) -> Option<String> {
        match self { Wait::None => None, Wait::Ok => Some("Needs your OK".into()), Wait::Reply(_) => Some("Needs your reply".into()), Wait::Decision(_) => Some("Needs a decision".into()),
            Wait::On(w) => Some(if w.is_empty() { "Waiting".into() } else { format!("Waiting on {w}") }) }
    }
    /// One line for a card or the inspector: the label plus what for ("needs your reply · go-ahead to push").
    pub fn line(&self) -> String {
        match self {
            Wait::None => String::new(), Wait::Ok => "needs your OK".into(),
            Wait::Reply(w) => if w.is_empty() { "needs your reply".into() } else { format!("needs your reply · {w}") },
            Wait::Decision(w) => if w.is_empty() { "needs a decision".into() } else { format!("needs a decision · {w}") },
            Wait::On(w) => if w.is_empty() { "waiting".into() } else { format!("waiting on {w}") },
        }
    }
}

#[derive(Clone, Debug)]
pub struct Project { pub name: String, pub path: String }

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct SessionView {
    pub session_id: String,
    pub bg_id: Option<String>,
    pub remote_url: Option<String>,
    pub kind: String, // dashboard | background | interactive | closed
    pub name: String,
    pub cwd: String,
    pub live: bool,
    pub level: Level,
    pub label: String,
    /// What it waits on, when it isn't working or done.
    pub wait: Wait,
    pub last_activity: Option<String>,
    pub last_ts: f64,
    pub started_at: f64,
    pub tokens_today: Option<(u64, u64)>,
    /// What the whole session would cost on the API (USD; every model, token kind, cache write length and fast mode): the one number the
    /// chat row, the chat header and the working line show.
    pub cost_usd: Option<f64>,
    /// Every token of the whole session (input, output, cache reads and writes, advisor calls): shown instead of `cost_usd` when the
    /// user picks tokens (`util::SHOW_COST`).
    pub tokens_total: Option<u64>,
    pub model: Option<String>,
    pub agents_running: usize,
    pub context_pct: Option<f64>,
    pub is_our_chat: bool,
    /// Model picked for this chat in the dashboard (alias, "" = default); None = never picked.
    pub saved_model: Option<String>,
    pub saved_effort: Option<String>,
    /// Where this chat runs: its process has the API key in its environment (bills the API credit, not the plan). Closed chats: their own choice is "API credit".
    pub credit: bool,
    /// The chat's own "Run on" choice (chat-meta `billing`: "credit" / "plan"); None = follows the global default.
    pub saved_billing: Option<String>,
    /// Extra folders the chat can use besides `cwd`.
    pub add_dirs: Vec<String>,
    /// Git branch checked out in `cwd` (None = not a git repo).
    pub branch: Option<String>,
    /// Dev board step this chat was started for (chat-meta `boardStep`).
    pub board_step: Option<u32>,
    /// Its step was cleared or deleted off the board (chat-meta `boardGone`): it no longer counts as that step's chat,
    /// so a new step that reuses the number starts clean. `board_step` stays for its worktree.
    pub board_gone: bool,
    /// What its last finished turn did, in up to three short lines (one Haiku call per reply on the API key, `Backend::recap`); None = not written.
    pub recap: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub ready: bool,
    pub sessions: Vec<SessionView>,
    pub projects: Vec<Project>,
    pub usage: UsageSummary,
    /// Saved token history (hour/day/week/month/year bars), see `history.rs`.
    pub history: Arc<crate::history::TokenHistory>,
    pub limits: Limits,
    pub fable_checking: bool,
    pub fable_error: Option<String>,
    /// Task boards (`<project>/BOARD.md`) by project path; projects without one are absent.
    pub boards: HashMap<String, Arc<crate::board::Board>>,
    /// Why a board file that is there isn't read (`board::Cache::why`), by project path.
    pub board_why: HashMap<String, String>,
    /// What each board step is doing (its status + the chat started for it): project path -> step id.
    pub board_tasks: HashMap<String, HashMap<u32, crate::board::Task>>,
    /// What the reviewer said was not verified in a step it called done (its chat's meta): project path -> step id.
    pub board_unverified: HashMap<String, HashMap<u32, String>>,
    pub board_auto: BoardAuto,
    /// Claude Code agents (`board::agents`) a chat can run as, for each project with a board.
    pub agents: HashMap<String, Vec<String>>,
    /// Chat-to-chat links with the message budget left (`links.rs`).
    pub links: Vec<LinkView>,
    /// Shell commands each chat ran, by session id (`console.rs`; newest last, recent chats only).
    pub console: Arc<HashMap<String, Arc<Vec<crate::console::Entry>>>>,
    /// Code changes each recent chat made (`code.rs`, the Code tab), by session id, oldest first.
    pub code: Arc<HashMap<String, Arc<Vec<crate::code::Edit>>>>,
    /// Topic tree per project path (`topics.rs`), and each chat's topic path (only chats that have one; already resolved to an existing topic).
    pub topics: Arc<crate::topics::Topics>,
    pub chat_topics: HashMap<String, String>,
    /// Parts of each area (`plan.rs`).
    pub plans: Arc<crate::plan::Plans>,
    /// One line on what each chat did last: its newest shell command, else its last activity.
    pub last_action: HashMap<String, String>,
    /// Chats whose last turn stopped early (usage limit / API error), live or closed: the home view paints them red.
    pub stopped_early: HashSet<String>,
    /// Files each chat touched and which of them lie outside its board step's `Files:` (`changes.rs`), by session id. Only recent chats with edits.
    pub changes: Arc<HashMap<String, ChatChanges>>,
    /// Git state of each project that is in a repo, by project path (`git.rs`): branch, changed files, commits to push / pull.
    pub git: Arc<HashMap<String, crate::git::Status>>,
    /// How many of the files a chat touched are still uncommitted, by session id (chats with none are absent).
    pub uncommitted: HashMap<String, usize>,
    /// Saved token totals (`history.rs`) per board step and per area.
    pub tokens: Arc<TokenTotals>,
    /// Project path -> when it was last used (ms): its newest Claude Code transcript, or a chat in this snapshot. Sorts the sidebar's "No chats" projects.
    pub project_used: Arc<HashMap<String, f64>>,
    /// The user's own MCP servers (`~/.claude.json` top level) and, per project path, the ones its dashboard chats start (`mcp.rs`).
    pub mcp_servers: Vec<String>,
    /// Project path -> server -> On / Off (absent = Auto).
    pub mcp_set: crate::mcp::Choices,
    /// Transcript folder -> server tool prefix -> MCP calls in the last 30 days (None = not counted yet).
    pub mcp_used: Option<Arc<HashMap<String, HashMap<String, u32>>>>,
}

/// What one chat changed: every path it touched (project-relative, lower case, `/`) and the ones its step's `Files:` line doesn't cover.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatChanges { pub touched: Vec<String>, pub out_of_scope: Vec<String> }

/// Tokens of the chats of each board step (project path -> step id) and of each area (project path -> area path; a chat counts in
/// its area and in every parent area above it).
#[derive(Clone, Debug, Default)]
pub struct TokenTotals {
    pub by_step: HashMap<String, HashMap<u32, crate::history::Tokens>>,
    pub by_area: HashMap<String, HashMap<String, crate::history::Tokens>>,
}

impl TokenTotals {
    /// Input + output tokens of a board step's chats (0 = none saved).
    pub fn step_total(&self, project: &str, step: u32) -> u64 { self.by_step.get(project).and_then(|m| m.get(&step)).map_or(0, |w| w.input + w.output) }
    /// Input + output tokens of an area and everything under it (area path compared without case).
    pub fn area_total(&self, project: &str, area: &str) -> u64 { self.by_area.get(project).map_or(0, |m| m.iter().filter(|(k, _)| k.eq_ignore_ascii_case(area)).map(|(_, w)| w.input + w.output).sum()) }
}

fn add_tokens(to: &mut crate::history::Tokens, x: &crate::history::Tokens) { to.input += x.input; to.output += x.output; to.cache_read += x.cache_read; to.cache_write += x.cache_write; to.requests += x.requests; }

/// Sum the saved per-chat totals per board step (chats with a `board_step`) and per area (`chat_topics`: chat -> resolved topic path).
pub fn token_totals(sessions: &[SessionView], projects: &[Project], chat_topics: &HashMap<String, String>, per_session: &HashMap<String, crate::history::Tokens>) -> TokenTotals {
    let mut t = TokenTotals::default();
    for s in sessions {
        let Some(w) = per_session.get(&s.session_id) else { continue };
        let Some(key) = project_key(projects, &s.cwd) else { continue };
        if let Some(step) = s.board_step.filter(|_| !s.board_gone) { add_tokens(t.by_step.entry(key.clone()).or_default().entry(step).or_default(), w); }
        if let Some(path) = chat_topics.get(&s.session_id) {
            let areas = t.by_area.entry(key).or_default();
            let mut prefix = String::new();
            for seg in path.split('/').filter(|s| !s.is_empty()) {
                if !prefix.is_empty() { prefix.push('/'); }
                prefix.push_str(seg);
                add_tokens(areas.entry(prefix.clone()).or_default(), w);
            }
        }
    }
    t
}

/// The board step whose git worktree (`worktree::dir`) a chat runs in: its paths are relative to that folder, not to the project.
pub fn chat_worktree(project: &str, cwd: &str, board_step: Option<u32>) -> Option<u32> {
    board_step.filter(|id| same_path(cwd, &crate::worktree::dir(std::path::Path::new(project), *id).to_string_lossy()))
}

/// Whether a board step's git worktree `dir` may go now that a chat of the step was deleted from the dashboard: the board is done with
/// the step (ticked off and its check passed, so its branch is merged) and no chat that is still listed lives in that folder
/// (a retry or a fix shares it, and a closed chat can be picked back up there).
pub fn worktree_done_with(step: Option<&crate::board::Step>, check: Option<&crate::board::StepCheck>, dir: &str, listed_cwds: &[&str]) -> bool {
    let d = norm_path(dir);
    step.is_some_and(|s| s.worktree && s.status == crate::board::Status::Done) && check.is_some_and(|c| c.phase == crate::board::CheckPhase::Passed)
        && !listed_cwds.iter().any(|c| { let c = norm_path(c); c == d || c.starts_with(&format!("{d}\\")) })
}

/// A chat's touched paths with the ones outside its step's `Files:` (`files`: None = no step or an unreadable line: nothing is out of scope).
pub fn chat_changes(touched: Vec<String>, files: Option<&[String]>) -> ChatChanges {
    let out_of_scope = match files {
        None => vec![],
        Some([]) => crate::changes::out_of_scope(&touched, "Files: none"),
        Some(f) => crate::changes::out_of_scope(&touched, &format!("Files: {}", f.join(", "))),
    };
    ChatChanges { touched, out_of_scope }
}

/// A chat link as the UI shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkView { pub a: String, pub b: String, pub budget: u32, pub max_budget: u32, pub queued: usize }

/// A check run under way (a shared one, or a step's own), as the board's cards show it.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckRun {
    /// The steps this one run stands for.
    pub steps: Vec<u32>,
    /// When its command started (ms).
    pub started: f64,
    /// How long this project's check usually takes (seconds); None = no passing run yet.
    pub usual: Option<u32>,
    /// How long it may run before it is stopped (seconds).
    pub limit: u32,
    /// It is well past the usual time.
    pub overdue: bool,
}

/// The board automation, as the UI shows it (see `board::auto_step`).
#[derive(Clone, Debug, Default)]
pub struct BoardAuto {
    /// Projects whose board has auto-advance on.
    pub on: HashSet<String>,
    /// A plan limit is at 90%+ and "Start now anyway" wasn't pressed: nothing new starts.
    pub pause: Option<crate::board::Pause>,
    /// Windows has little memory left: until there is more, nothing new starts by itself and no check with a command begins, on any board.
    pub low_mem: Option<crate::board::LowMem>,
    /// Steps that start by themselves when the pause ends, or when there is memory again: project path -> step ids.
    pub held: HashMap<String, Vec<u32>>,
    /// Boards that run by themselves: the ready steps that don't start until the user says "Resume" (`AutoMem::stuck`): project path -> step ids.
    pub stuck: HashMap<String, Vec<u32>>,
    /// Of those in `held`, the ones queued for a limit's reset that is still to come, and when (ms): also with no `pause` showing (a restart, stale meters).
    pub held_at: HashMap<String, HashMap<u32, f64>>,
    /// Limit-stopped steps that continue by themselves, and about when (ms): project path -> step id.
    pub resume_at: HashMap<String, HashMap<u32, f64>>,
    /// Each step's check: where it stands, the attempt (effort / model / fix rounds) and the last result. Project path -> step id.
    pub checks: HashMap<String, HashMap<u32, crate::board::StepCheck>>,
    /// The shared check run under way on a board with `Checks: shared`: project path -> run.
    pub runs: HashMap<String, CheckRun>,
    /// The checks that run for one step each (no `Checks: shared`), the longest running first: project path -> runs.
    pub solos: HashMap<String, Vec<CheckRun>>,
    /// `Checks: shared`: checks wait in the queue because these steps are fixing a failed check in the project folder: project path -> step ids.
    pub fix_holds: HashMap<String, Vec<u32>>,
    /// The steps whose checks wait while git is off in the folder they run in, for the user's yes (`trust::asks`) or for a file that leads to another PC (`git::far`): project path -> step id
    /// -> what, for a step in its own worktree: the board says it, and has the button when a yes to `Far.repo` helps. None = the project folder: its Git pane says why.
    pub trust_waits: HashMap<String, std::collections::BTreeMap<u32, Option<crate::git::Far>>>,
    /// Wrap-up notes of finished stages (written on the API key, never into BOARD.md): project path -> `board::stage_key` -> note.
    pub wraps: HashMap<String, HashMap<String, String>>,
    /// Boards that run by themselves and stand still because their file has had an error for over a minute (`BoardErrors`): project path -> the error.
    pub broken: HashMap<String, String>,
}

impl BoardAuto {
    /// The usage limit holds this queued step: a pause that shows, or the reset it was queued for.
    pub fn limit_holds(&self, path: &str, id: u32) -> bool { self.pause.is_some() || self.held_at.get(path).is_some_and(|m| m.contains_key(&id)) }
    /// When that ends (ms), if it is known.
    pub fn starts_at(&self, path: &str, id: u32) -> Option<f64> { match self.pause { Some(_) => crate::board::queue_time(self.pause), None => self.held_at.get(path)?.get(&id).copied() } }
    /// Every check run under way in `project`: the shared one first.
    pub fn runs_in<'a>(&'a self, project: &str) -> impl Iterator<Item = &'a CheckRun> { self.runs.get(project).into_iter().chain(self.solos.get(project).into_iter().flatten()) }
    /// The check run that stands for step `id`.
    pub fn run_of(&self, project: &str, id: u32) -> Option<&CheckRun> { self.runs_in(project).find(|r| r.steps.contains(&id)) }
}

#[derive(Clone, Debug)]
pub struct ChatView {
    pub alive: bool,
    pub busy: bool,
    pub draft: String,
    /// Finished tool calls seen live: tool_use id -> seconds it ran.
    pub tool_secs: HashMap<String, f64>,
    /// The turn under way: (output tokens so far, context of the latest call). None = no turn under way.
    pub turn_tokens: Option<(u64, u64)>,
    /// Context the latest call read, kept after the turn ends (0 = none seen since this process started); `/compact` sets it to the compacted size.
    pub context: u64,
    /// The model's context window (`Chat::window`).
    pub window: Option<u64>,
    pub pending: Vec<Pending>,
    pub error: Option<String>,
    pub permission_mode: String,
    pub queued: usize,
    /// Model the running process uses (alias or full id), as last reported.
    pub model: Option<String>,
    /// The process runs on the API credit.
    pub credit: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FeedView {
    pub session_id: String,
    pub feed: Vec<FeedItem>,
    /// The small pictures of your messages, by index in `feed` (`Backend::pics_in`): those sent since the app started.
    pub pics: HashMap<usize, Vec<crate::attach::Thumb>>,
    pub chat: Option<ChatView>,
    pub model: Option<String>,
    pub subagents: Vec<Subagent>,
    pub stats: crate::transcript::Stats,
    pub version: u64,
}

/// A dashboard chat's live state, for the phone page.
pub struct PhoneChat { pub alive: bool, pub busy: bool, pub pending: Vec<Pending>, pub queued: usize, pub mode: String, pub error: Option<String>,
    /// Messages sent into the running turn and their quick side replies (the feed shows them like the PC's, `Backend::with_asides`).
    pub asides: Vec<crate::chat::Aside>,
    /// Like `ChatView::tool_secs`.
    pub tool_secs: HashMap<String, f64> }

#[derive(Clone)]
pub struct Toast { pub text: String, pub error: bool, pub at: Instant, /** the chat it says was closed: a "Reopen" button */ pub reopen: Option<Reopen> }
impl Toast {
    /// How long it stays: one with a button long enough to read the name and reach it.
    pub fn stays(&self) -> Duration { Duration::from_secs(if self.reopen.is_some() { 12 } else if self.error { 7 } else { 4 }) }
}
/// A chat that was just closed. `was` = its ended process (folder, name, mode; None only in the demo), `cut` = it was closed in the middle of a turn.
#[derive(Clone)]
pub struct Reopen { pub id: String, pub name: String, pub was: Option<ChatRef>, pub cut: bool }

/// Something the user may want to hear about (a session finished or needs them).
#[derive(Clone, Debug)]
pub struct Notice { pub session_id: String, pub level: Level }

type Job = JobFor<Backend>;
type JobFor<T> = Box<dyn FnOnce(&T) + Send>;
/// How long quitting waits for the action worker. It blocks the window, and a restarted copy waits 20 s for this process to end.
const JOBS_WAIT: Duration = Duration::from_secs(2);
/// Wait (blocking, never from a job itself) until every job sent before this call has run. false = they took longer than `max`; true also when the worker is gone.
fn flush_jobs<T>(jobs: &Mutex<Sender<JobFor<T>>>, max: Duration) -> bool {
    let (tx, rx) = channel::<()>();
    let _ = jobs.lock().unwrap().send(Box::new(move |_| { let _ = tx.send(()); }));
    rx.recv_timeout(max) != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
}

/// Why `ask_worker` has no answer. `TakenBack`: the work was never begun and never will be. `Begun`: it is still being done.
#[derive(Debug, PartialEq)]
enum NoAnswer { TakenBack, Begun }
/// Have the action worker do `work` and wait (blocking, never from a job itself) up to `max` for its result. Work it hasn't begun by then is taken
/// back. `late` gets a result that comes after the wait was given up.
fn ask_worker<T, R: Send + 'static>(jobs: &Mutex<Sender<JobFor<T>>>, max: Duration, work: impl FnOnce(&T) -> R + Send + 'static, late: impl FnOnce(&T, R) + Send + 'static) -> Result<R, NoAnswer> {
    let (tx, rx) = std::sync::mpsc::sync_channel(0); // no room: a result is either received here or, once `rx` is gone, handed to `late`
    let taken = Arc::new(AtomicBool::new(false)); // by the job or by the one who gave up, whoever is first
    let mine = taken.clone();
    let _ = jobs.lock().unwrap().send(Box::new(move |t| { if mine.swap(true, Ordering::SeqCst) { return; } if let Err(e) = tx.send(work(t)) { late(t, e.0) } }));
    if let Ok(r) = rx.recv_timeout(max) { return Ok(r); }
    if !taken.swap(true, Ordering::SeqCst) { return Err(NoAnswer::TakenBack); }
    rx.try_recv().map_err(|_| NoAnswer::Begun) // (it may have finished just now)
}

/// A `Mutex` that knows which thread holds it: one that locks it again waits for itself for good, and everybody after it too (2026-12-24: a
/// check's thread did that with `board_mem`, and every board stood still). A debug build, so every test, panics there; a release build says
/// where in the log and hangs as before (a panic ends the whole app there); `Watch` tells the user.
pub(super) struct BoardLock<T> { m: Mutex<T>, by: std::sync::atomic::AtomicUsize }
pub(super) struct BoardGuard<'a, T> { g: std::sync::MutexGuard<'a, T>, by: &'a std::sync::atomic::AtomicUsize }
impl<T> BoardLock<T> {
    fn new(v: T) -> Self { Self { m: Mutex::new(v), by: Default::default() } }
    #[track_caller]
    fn lock(&self) -> std::sync::LockResult<BoardGuard<'_, T>> {
        thread_local! { static ME: u8 = const { 0 }; }
        let me = ME.with(|x| x as *const u8 as usize); // no two live threads share it
        if self.by.load(Ordering::Relaxed) == me {
            let at = format!("deadlock: {} locks the boards' memory, which its thread holds already", std::panic::Location::caller());
            if cfg!(debug_assertions) { panic!("{at}"); }
            eprintln!("{at}");
        }
        let own = |g| { self.by.store(me, Ordering::Relaxed); BoardGuard { g, by: &self.by } };
        self.m.lock().map(own).map_err(|e| std::sync::PoisonError::new(own(e.into_inner())))
    }
}
impl<T> Drop for BoardGuard<'_, T> { fn drop(&mut self) { self.by.store(0, Ordering::Relaxed); } }
impl<T> std::ops::Deref for BoardGuard<'_, T> { type Target = T; fn deref(&self) -> &T { &self.g } }
impl<T> std::ops::DerefMut for BoardGuard<'_, T> { fn deref_mut(&mut self) -> &mut T { &mut self.g } }

/// Which of the two threads that move the boards hangs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stuck { /** the state thread: no board is looked at */ Look, /** the job worker: no chat starts, no check's result counts */ Job }

/// `merging` = the job is a finished step's merge, `git` = the Git pane commits, merges, pulls or pushes. Git ends with the app, so a restart would leave
/// either half-done: a slow hook of the repo takes minutes and is no hang.
fn stuck_words(what: Stuck, mins: u32, merging: bool, git: bool) -> String {
    let why = match what {
        Stuck::Look => "the dashboard's look at them hasn't come back, so what you see here is old and no step starts",
        Stuck::Job if merging => "git is still merging a finished step's branch (a git hook may be running), and all else waits for it, also messages you send",
        Stuck::Job => "one job (a chat's start or a check's result) isn't finished, and the next ones wait for it, also messages you send",
    };
    let then = if merging && what == Stuck::Job { "Don't restart the dashboard while git is at work: that would cut it off halfway. If the hook itself hangs, end the hook in the Task Manager, not git: the board then goes on." }
        else if merging || git { "Don't restart the dashboard while git is at work: that would cut it off halfway." } else { "If it stays like this, restart the dashboard from the tray." };
    format!("The boards have stood still for {mins} min: {why}. Running chats go on. {then}")
}

/// A message on its way: its box (draft key), text, images.
type Outgoing = (String, String, Vec<crate::attach::Image>);
/// The messages that wait for the job worker. Each is taken once: by its job, or by quitting, which keeps it for the next start.
#[derive(Default)]
struct Outbox { next: AtomicU64, list: Mutex<Vec<(u64, Outgoing)>> }
impl Outbox {
    fn put(&self, m: Outgoing) -> u64 { let n = self.next.fetch_add(1, Ordering::Relaxed); self.list.lock().unwrap().push((n, m)); n }
    fn take(&self, n: u64) -> Option<Outgoing> { let mut l = self.list.lock().unwrap(); let i = l.iter().position(|x| x.0 == n)?; Some(l.remove(i).1) }
    fn rest(&self) -> Vec<Outgoing> { std::mem::take(&mut *self.list.lock().unwrap()).into_iter().map(|x| x.1).collect() }
}

/// Counts how many looks in a row, one every `WATCH_SECS`, found the same beat of the state thread and the same job running. (Looks, not the
/// clock: the PC may have slept.)
#[derive(Default)]
struct Watch { look: (u64, u32), job: (u64, u32) }
const WATCH_SECS: u64 = 10;
/// The boards stood still for this long: said on the board.
const STUCK_MINS: u32 = 3;
impl Watch {
    /// `look` = `Backend::look_beat`, `job` = `Backend::job_beat` (odd while a job runs). What hangs, and for how many minutes.
    fn see(&mut self, look: u64, job: u64) -> Option<(Stuck, u32)> {
        let still = |last: &mut (u64, u32), now: u64, on: bool| { *last = (now, if on && last.0 == now { last.1 + 1 } else { 0 }); last.1 * WATCH_SECS as u32 / 60 };
        let (l, j) = (still(&mut self.look, look, true), still(&mut self.job, job, job % 2 == 1));
        if l >= STUCK_MINS { Some((Stuck::Look, l)) } else if j >= STUCK_MINS { Some((Stuck::Job, j)) } else { None }
    }
}

/// A thread with a name (a debugger, a profiler and a panic in the log show it).
fn named(name: &str, f: impl FnOnce() + Send + 'static) { std::thread::Builder::new().name(name.into()).spawn(f).expect("start a thread"); }

/// JSON files waiting to be written by one thread, in the order they were asked for; a newer value for a waiting file takes its place. One that
/// can't be written (another program holds it) waits for its next try, until it is.
#[derive(Default)]
struct WriteQueue { waiting: Mutex<Waiting>, moved: std::sync::Condvar }
#[derive(Default)]
struct Waiting { list: Vec<ToWrite>, /** A file is being written right now. */ writing: bool, /** Somebody waits (`flush`): the next tries come soon. */ hurry: bool }
/// `next` = when it is tried again (None: now), after `failed` tries.
struct ToWrite { path: PathBuf, v: Value, failed: u32, next: Option<Instant> }
impl WriteQueue {
    fn put(&self, path: PathBuf, v: Value) {
        let mut g = self.waiting.lock().unwrap();
        match g.list.iter_mut().find(|w| w.path == path) { Some(w) => (w.v, w.failed, w.next) = (v, 0, None), None => g.list.push(ToWrite { path, v, failed: 0, next: None }) }
        self.moved.notify_all();
    }
    /// The writer thread: never returns. `write` says whether it is done with the file.
    fn run(&self, write: impl Fn(&std::path::Path, &Value) -> bool) {
        loop {
            let mut g = self.waiting.lock().unwrap();
            let mut w = loop {
                let now = Instant::now();
                if let Some(i) = g.list.iter().position(|w| w.next.is_none_or(|t| t <= now)) { g.writing = true; break g.list.remove(i); }
                g = match g.list.iter().filter_map(|w| w.next).min() { Some(t) => self.moved.wait_timeout(g, t - now).unwrap().0, None => self.moved.wait(g).unwrap() };
            };
            drop(g);
            let done = write(&w.path, &w.v);
            let mut g = self.waiting.lock().unwrap();
            g.writing = false;
            // (A newer value came meanwhile: that one is written.)
            if !done && !g.list.iter().any(|x| x.path == w.path) {
                w.next = Some(Instant::now() + if g.hurry { Duration::from_millis(100) } else { Duration::from_secs(1 << w.failed.min(5)) });
                w.failed += 1;
                g.list.push(w);
            }
            drop(g);
            self.moved.notify_all();
        }
    }
    /// Wait until everything asked for is on the disk. false = it took longer than `max`, or all that is left can't be written (`WRITE_TRIES`).
    fn flush(&self, max: Duration) -> bool {
        let from = Instant::now();
        let mut g = self.waiting.lock().unwrap();
        g.hurry = true;
        for w in &mut g.list { (w.failed, w.next) = (0, None); }
        self.moved.notify_all();
        let ok = loop {
            if !g.writing && g.list.is_empty() { break true; }
            let t = from.elapsed();
            if t >= max || (t >= WRITE_TRIES && !g.writing && g.list.iter().all(|w| w.failed > 0)) { break false; }
            g = self.moved.wait_timeout(g, (max - t).min(Duration::from_millis(100))).unwrap().0;
        };
        g.hurry = false;
        ok
    }
}
/// How long quitting goes on with a file that can't be written.
const WRITE_TRIES: Duration = Duration::from_secs(3);
/// `write_json` for the queue: false = try again later. (A file whose content isn't read yet is never written: whoever reads it writes it then.)
fn write_now(path: &std::path::Path, v: &Value) -> bool {
    if is_unread(path) { return true; }
    let Ok(s) = serde_json::to_string_pretty(v) else { return true };
    write_atomic(path, s.as_bytes()).map_err(|e| eprintln!("{} can't be written: {e}. It is tried again", path.display())).is_ok()
}
static LATER: std::sync::LazyLock<Arc<WriteQueue>> = std::sync::LazyLock::new(|| { let q = Arc::new(WriteQueue::default()); let w = q.clone(); named("file-writer", move || w.run(write_now)); q });
/// How long quitting waits for the settings files: long, what isn't written then is lost. With the other waits of `shutdown` still under
/// the 20 s a restarted copy gives this process to end.
pub const SETTINGS_WAIT: Duration = Duration::from_secs(8);
/// How long a test waits for what must come. Long: on a PC full of builds a program can take a minute to start, and that must not decide a test. A wait that ends early costs nothing.
#[cfg(test)] pub(crate) const TEST_WAIT: Duration = Duration::from_secs(300);
/// `write_now` on its own thread, for the UI thread (a flushed write takes 1-6 ms, more on a busy disk). `write_later_flush` before the app ends.
pub fn write_later(path: PathBuf, v: Value) { LATER.put(path, v); }
pub fn write_later_flush(max: Duration) -> bool { LATER.flush(max) }

struct Sess {
    session_id: String,
    pid: u32,
    cwd: String,
    kind: String,
    bg_id: Option<String>,
    live: bool,
    status: String,
    name: Option<String>,
    started_at: f64,
    bridge: Option<String>,
    chat: Option<ChatRef>,
}

pub struct Backend {
    pub snapshot: RwLock<Arc<Snapshot>>,
    /// The open chats' feeds (one per pane showing a chat), by session id: `feed_for`.
    pub feeds: RwLock<HashMap<String, Arc<FeedView>>>,
    /// Feed versions count up across all chats (a selection remembers the version it saw).
    feed_version: AtomicU64,
    pub toasts: Mutex<Vec<Toast>>,
    pub notices: Mutex<Vec<Notice>>,
    /// The chats open in the panes (at most two), each gets a `FeedView`.
    selected: Mutex<Vec<String>>,
    pub chats: Chats,
    transcripts: Mutex<Transcripts>,
    usage: Mutex<UsageScanner>,
    usage_last: Mutex<crate::usage::UsageSummary>, // last summary; build_state shows it while a scan holds `usage`
    history: Mutex<Arc<crate::history::TokenHistory>>,
    /// Saved token totals per chat (`History::per_session`), refreshed with `history`.
    history_sessions: Mutex<Arc<HashMap<String, crate::history::Tokens>>>,
    bg_list: Mutex<Vec<Value>>,
    closed: Mutex<state::Closed>,
    titles: Mutex<Titles>,
    turn_states: Mutex<TurnStates>,
    /// Unfiled chats whose area word match (`Topics::suggest`) found nothing, by a hash of what it read; forgotten every few minutes.
    no_area_match: Mutex<(Instant, HashMap<String, u64>)>,
    /// Step chats started while `topics.json` couldn't be read: filed once it is (`file_late_steps`).
    late_filing: Mutex<Vec<state::LateFiling>>,
    /// The optional helpers' answers and their one queue (`backend/chats.rs` `Extras`).
    extras: Mutex<Extras>,
    fable: Mutex<(bool, Option<String>, f64)>, // running, error, last try
    /// Latest `claude logs` output: (bg id, text). None while a fetch is running.
    pub logs: Mutex<Option<(String, String)>>,
    /// Generation and bg id of the newest `fetch_logs` request; older replies are dropped.
    logs_req: Mutex<(u64, String)>,
    /// Sends that failed on the worker: (draft key, original text), so the UI can put the text back.
    pub failed_sends: Mutex<Vec<(String, String, Vec<crate::attach::Image>)>>,
    /// Session ids the UI should select (a new chat started, or the open chat changed id).
    select_queue: Mutex<Vec<String>>,
    /// Slow user actions (sends, chat-meta and project writes) run here, one at a time and in order.
    jobs: Mutex<Sender<Job>>,
    poke: Mutex<Sender<()>>,
    /// The same pokes for the fast lane (`spawn_threads`): the streaming text and the Code tab's live call, without waiting on `build_state`.
    live_poke: Mutex<Sender<()>>,
    /// `build_feed` runs on both lanes: one at a time, so an older read never replaces a newer `FeedView`.
    feed_lock: Mutex<()>,
    pub repaint: Arc<dyn Fn() + Send + Sync>,
    last_levels: Mutex<HashMap<String, Level>>,
    live_ids: Mutex<HashSet<String>>,
    pub quitting: AtomicBool,
    /// What the window last said of the chats (`UiSays`; None = nothing yet), and when idle chats were last looked for (`rest_tick`).
    pub ui_says: Mutex<Option<UiSays>>,
    rest_looked: Mutex<Option<Instant>>,
    /// The optional helpers on the API key are in use (`chats::extras_on`), as of the last state pass: for the UI, which must not read files.
    pub extras_flag: AtomicBool,
    /// Set by the UI; when hidden in the tray we poll less often.
    pub visible: AtomicBool,
    /// When the phone page last asked for something (ms); while recent, poll at the visible rate even if hidden.
    pub phone_seen: AtomicU64,
    /// Old id -> new id for chats whose session id changed, so a phone still showing the old id follows along.
    pub phone_remap: Mutex<HashMap<String, String>>,
    /// Chat id -> its messages with pictures (`pics_of`). Taken after a chat's lock, never before it.
    pub(crate) pics: Mutex<HashMap<String, crate::attach::SentPics>>,
    state_sig: Mutex<u64>,
    /// The parts of the last `state_sig` (`CATZ_PROF` names the ones that moved).
    state_sig_parts: Mutex<Vec<(&'static str, u64)>>,
    /// `working-now.md` as written last, and which chats at work each chat was told of last (`working.rs`).
    working_written: Mutex<working::Written>,
    working_told: Mutex<HashMap<String, Vec<String>>>,
    /// What the UI reads from the chats directly (busy count, first pending requests), at the fast lane's last look (`live_tick`).
    chats_seen: AtomicU64,
    boards: Mutex<crate::board::Cache>,
    /// Boards with auto-advance on: project path -> the (mode, model) their chats start with. Saved in `board-auto.json`.
    board_auto: Mutex<HashMap<String, (Option<String>, Option<String>)>>,
    /// What the automation remembers per board. In memory only: a restart starts nothing unasked.
    board_mem: BoardLock<HashMap<String, crate::board::AutoMem>>,
    /// The errors in the files of the boards that run by themselves. The told ones are saved in `board-auto.json`.
    board_errors: Mutex<board_ops::BoardErrors>,
    /// Their notices the window hasn't shown yet, (project path, text): a toast made while it is in the tray would run out unseen.
    board_says: Mutex<Vec<(String, String)>>,
    /// Goes up with each turn of the state thread's loop, and with each start and end of a job (`Watch`).
    look_beat: AtomicU64,
    job_beat: AtomicU64,
    /// The boards stand still: what hangs, for how many minutes. Not in the snapshot: the thread that makes it may be the one that hangs.
    stuck: Mutex<Option<(Stuck, u32)>>,
    /// The job worker merges a finished step's branch right now.
    merging: AtomicBool,
    outbox: Outbox,
    /// "Start now anyway": the limit pause is ignored until this time (ms).
    board_override: AtomicU64,
    /// Little memory left, at the last look at the boards (`board_auto_tick`). One answer for all of them.
    low_mem: Mutex<Option<crate::board::LowMem>>,
    /// Who is asked for it: `LowMem::now`; in tests "enough", or what the test puts here, or they would wait on a full PC.
    mem_ask: Mutex<fn(bool) -> Option<crate::board::LowMem>>,
    /// Agent picked on the dev board for a step, over the one its `Agent:` line suggests ("" = no agent). Memory only.
    board_agent: Mutex<HashMap<(String, u32), String>>,
    /// Change key of each open chat's feed; clearing it forces fresh `FeedView`s.
    feed_key: Mutex<HashMap<String, String>>,
    links: Mutex<crate::links::Links>,
    /// (chat, peer) pairs whose chat was already told how to reach the peer. Memory only: after a restart it is told once more.
    link_told: Mutex<HashSet<(String, String)>>,
    topics: Mutex<Arc<crate::topics::Topics>>,
    plans: Mutex<Arc<crate::plan::Plans>>,
    /// Console entries per chat, refreshed by their own thread; (hash of what changed, entries).
    console_out: Mutex<(u64, Arc<HashMap<String, Arc<Vec<crate::console::Entry>>>>)>,
    /// What the console tick has read of each chat's transcript (it reads only what was appended since); its entries are the ones in `console_out`.
    console_parsed: Mutex<HashMap<String, TailState<ConsoleTail>>>,
    /// Code edits per chat, refreshed by their own thread; (hash of what changed, edits), and what was read of each transcript (shares the edits).
    code_out: Mutex<(u64, Arc<HashMap<String, Arc<Vec<crate::code::Edit>>>>)>,
    code_parsed: Mutex<HashMap<String, TailState<crate::code::Parser>>>,
    /// Every file each chat's shell commands changed (`code::Parser::touched`), also those whose edits `code_out` no longer has.
    shell_out: Mutex<HashMap<String, Arc<Vec<String>>>>,
    /// The tool call each running chat is writing right now (`chat::LiveTool::view`), refreshed on every poke; the Code tab streams it.
    live_code: Mutex<Arc<HashMap<String, crate::chat::LiveView>>>,
    /// Opens, watches and saves the Code tab's files, on threads of its own; and the unsaved texts of the last run, until the tab takes them.
    pub files: Arc<files::Files>,
    pub unsaved_code: Mutex<Option<Value>>,
    /// What the user changed in the chats' files, until each chat's next message takes it along. Locked after a chat, never before one.
    my_edits: Mutex<my_edits::MyEdits>,
    my_late: Mutex<my_edits::Late>,
    /// Runs first when the app ends: the Code tab writes down what was typed last.
    pub at_quit: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// Touched files per chat, refreshed by their own thread; (hash of what changed, changes).
    changes_out: Mutex<(u64, Arc<HashMap<String, ChatChanges>>)>,
    /// Touched paths per chat, read incrementally from its transcript (key: the root the paths are named from).
    changes_parsed: Mutex<HashMap<String, TailState<Vec<String>>>>,
    /// Git state per project, refreshed by its own thread (`gitops.rs`); (hash of what changed, states).
    git_out: Mutex<(u64, Arc<HashMap<String, crate::git::Status>>)>,
    /// The repo each project folder is in (None = not a repo, asked again after a minute).
    git_repos: Mutex<HashMap<String, (Instant, Option<crate::git::Repo>)>>,
    /// When a background fetch of a project was last tried, and the git action running on a project right now.
    git_tried: Mutex<HashMap<String, Instant>>,
    git_busy: Mutex<HashMap<String, (&'static str, Instant)>>,
    /// The `git diff` asked for with `request_diff`: (chat id, text; None while git runs).
    pub chat_diff: Mutex<Option<(String, Option<String>)>>,
    /// Chats kept until deleted (`kept-chats.json`).
    kept: Mutex<KeptChats>,
    /// Terminals of the home view's Terminal tab; see `terms.rs`.
    terms: Mutex<terms::Terms>,
    /// Every limit reading of the last days, and its file. Only the state pass takes this lock: it is held while the file is written.
    limit_log: Mutex<crate::limit_log::LimitLog>,
    me: std::sync::Weak<Backend>,
}

/// Set by `--shot`: a read-only instance that must not spend tokens (no AI titles, no Fable checks).
pub static PASSIVE: AtomicBool = AtomicBool::new(false);
/// What only the window knows and closing idle chats goes by (`Backend::rest_tick`), told at each `Ui::poll`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiSays {
    /// The setting is on.
    pub close_idle: bool,
    /// Chats with text, pictures or files in a message box. None = not known now (a picture is still being read).
    pub unsent: Option<HashSet<String>>,
    /// Chats open in a pane, tab or window, and the one picked in the sidebar.
    pub on_screen: HashSet<String>,
}
/// Set only by `--phone-selftest live`: lets `phone_send` through while PASSIVE.
pub static PHONE_LIVE: AtomicBool = AtomicBool::new(false);
/// Set by `main` for the one real dashboard (single instance, not `--shot`/selftests/`--bench`): on start it finds the
/// chat hosts still running from before and reattaches them. Another copy must not: a new attach drops the old client.
pub static REATTACH: AtomicBool = AtomicBool::new(false);


impl Backend {
    pub fn new(repaint: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        if let Err(e) = crate::trust::settle() { eprintln!("{e}"); } // (before anything reads the project list)
        let _ = *state::START; // the clock of the `startup:` lines
        let passive = PASSIVE.load(Ordering::Relaxed);
        if !passive { import_web_titles(&data_dir().join("titles-web-import.json"), &titles_file()); }
        let saved = |f: PathBuf| load_or_mark(&f, passive);
        let (auto, checks) = (saved(board_auto_file()), saved(board_checks_file()));
        crate::models::init(); // custom model names load on a worker thread
        let (tx, rx) = channel();
        let (ltx, lrx) = channel();
        let (jtx, jrx) = channel::<Job>();
        let b = Arc::new_cyclic(|me| Backend {
            feed_key: Mutex::new(HashMap::new()),
            me: me.clone(),
            snapshot: RwLock::new(Arc::new(Snapshot::default())),
            feeds: RwLock::new(HashMap::new()),
            feed_version: AtomicU64::new(0),
            toasts: Mutex::new(vec![]),
            notices: Mutex::new(vec![]),
            selected: Mutex::new(vec![]),
            chats: Chats::default(),
            transcripts: Mutex::new(Transcripts::with_title_store(crate::transcript::title_scan_file()).with_summary_store(crate::transcript::summary_scan_file())),
            usage: Mutex::new(UsageScanner::default()),
            usage_last: Mutex::new(Default::default()),
            history: Mutex::new(Arc::new(Default::default())),
            history_sessions: Mutex::new(Arc::new(HashMap::new())),
            limit_log: Mutex::new(crate::limit_log::LimitLog::new(data_dir().join("limit-readings.log"))),
            bg_list: Mutex::new(vec![]),
            closed: Mutex::new(state::Closed(Instant::now() - Duration::from_secs(3600), vec![], vec![])),
            titles: Mutex::new(Titles { mine: saved(titles_file()), ..Default::default() }),
            turn_states: Mutex::new(TurnStates::from_json(&saved(turn_states_file()))),
            no_area_match: Mutex::new((Instant::now(), HashMap::new())),
            late_filing: Mutex::new(vec![]),
            extras: Mutex::new(Extras::from_json(&saved(notes_file()))),
            fable: Mutex::new((false, None, 0.0)),
            logs: Mutex::new(None),
            logs_req: Mutex::new((0, String::new())),
            failed_sends: Mutex::new(vec![]),
            select_queue: Mutex::new(vec![]),
            jobs: Mutex::new(jtx),
            poke: Mutex::new(tx),
            live_poke: Mutex::new(ltx),
            feed_lock: Mutex::new(()),
            files: Arc::new(files::Files::start(repaint.clone())),
            unsaved_code: Mutex::new((!passive).then(|| saved(files::unsaved_file())).filter(|_| !is_unread(&files::unsaved_file()))),
            my_edits: Mutex::new(my_edits::MyEdits::from_json(&saved(my_edits::my_edits_file()))),
            my_late: Mutex::new(my_edits::Late::from_json(&saved(my_edits::my_late_file()))),
            at_quit: Mutex::new(None),
            repaint,
            last_levels: Mutex::new(HashMap::new()),
            live_ids: Mutex::new(HashSet::new()),
            quitting: AtomicBool::new(false),
            ui_says: Mutex::new(None),
            rest_looked: Mutex::new(None),
            extras_flag: AtomicBool::new(false),
            visible: AtomicBool::new(true),
            phone_seen: AtomicU64::new(0),
            phone_remap: Mutex::new(HashMap::new()),
            pics: Default::default(),
            state_sig: Mutex::new(0),
            state_sig_parts: Mutex::new(vec![]),
            working_written: Default::default(),
            working_told: Default::default(),
            chats_seen: AtomicU64::new(0),
            boards: Mutex::new(Default::default()),
            board_auto: Mutex::new(board_auto_from(&auto)),
            board_mem: BoardLock::new(board_mem_from(&checks, &auto)),
            board_errors: Mutex::new(board_ops::BoardErrors::from_json(&auto["errors"])),
            board_says: Mutex::new(vec![]),
            look_beat: AtomicU64::new(0), job_beat: AtomicU64::new(0), stuck: Mutex::new(None), merging: AtomicBool::new(false), outbox: Default::default(),
            board_override: AtomicU64::new(0),
            low_mem: Mutex::new(None),
            mem_ask: Mutex::new(if cfg!(test) { |_| None } else { crate::board::LowMem::now }),
            board_agent: Mutex::new(HashMap::new()),
            links: Mutex::new(crate::links::Links::load(&links_file())),
            link_told: Mutex::new(HashSet::new()),
            topics: Mutex::new(Arc::new(crate::topics::Topics::load(&topics_file()))),
            plans: Mutex::new(Arc::new(crate::plan::Plans::load(&plans_file()))),
            console_out: Mutex::new((0, Arc::new(HashMap::new()))),
            console_parsed: Mutex::new(HashMap::new()),
            code_out: Mutex::new((0, Arc::new(HashMap::new()))),
            code_parsed: Mutex::new(HashMap::new()),
            shell_out: Mutex::new(HashMap::new()),
            live_code: Mutex::new(Arc::new(HashMap::new())),
            changes_out: Mutex::new((0, Arc::new(HashMap::new()))),
            changes_parsed: Mutex::new(HashMap::new()),
            git_out: Mutex::new((0, Arc::new(HashMap::new()))), git_repos: Mutex::new(HashMap::new()), git_tried: Mutex::new(HashMap::new()), git_busy: Mutex::new(HashMap::new()),
            chat_diff: Mutex::new(None),
            kept: Mutex::new(KeptChats::from_json(&saved(kept_file()))),
            terms: Mutex::new(Default::default()),
        });
        b.clone().spawn_threads(rx, lrx, jrx);
        b.load_unread_files();
        if !passive { files::tidy_left(); my_edits::late_taken(); }
        // (Until the tab has taken it in, nothing is written over it.)
        if !passive && is_unread(&files::unsaved_file()) { let me = b.me.clone(); named("unsaved-code", move || { let v = load_when_readable(&files::unsaved_file(), false, Some); if let Some(b) = me.upgrade() { *b.unsaved_code.lock().unwrap() = Some(v.unwrap_or_else(|| json!({}))); (b.repaint)(); } }); }
        b
    }

    fn spawn_threads(self: Arc<Self>, rx: Receiver<()>, live_rx: Receiver<()>, jobs: Receiver<Job>) {
        // Action worker: holds only a weak ref so it never keeps the backend alive.
        { let me = self.me.clone(); named("jobs", move || {
            for job in jobs { let Some(b) = me.upgrade() else { return }; b.job_beat.fetch_add(1, Ordering::Relaxed); job(&b); b.job_beat.fetch_add(1, Ordering::Relaxed); }
        }); }
        // Says so when the boards stand still because the state thread or the job worker hangs.
        if !PASSIVE.load(Ordering::Relaxed) { let b = self.clone(); named("watch", move || {
            let mut w = Watch::default();
            loop {
                std::thread::sleep(Duration::from_secs(WATCH_SECS));
                if b.quitting.load(Ordering::Relaxed) { return; }
                let now = w.see(b.look_beat.load(Ordering::Relaxed), b.job_beat.load(Ordering::Relaxed));
                let was = std::mem::replace(&mut *b.stuck.lock().unwrap(), now);
                if now == was { continue; }
                if let Some((what, mins)) = now.filter(|n| was.is_none_or(|w| w.0 != n.0)) {
                    eprintln!("the boards stand still: {what:?} hangs for {mins} min, at unix {}", (now_ms() / 1000.0) as u64);
                    b.toast(format!("The boards have stood still for {mins} min; the board says why"), true);
                }
                b.wake();
            }
        }); }
        // `claude agents --json --all`: the only source of "needs input"; slow, so its own thread.
        { let b = self.clone(); named("claude-agents", move || loop {
            if b.quitting.load(Ordering::Relaxed) { return; }
            let mut c = claude_cmd(); c.args(["agents", "--json", "--all"]);
            if let Some((_, stdout, _)) = run_timeout(c, None, 20) {
                if let Ok(Value::Array(list)) = serde_json::from_slice::<Value>(&stdout) { *b.bg_list.lock().unwrap() = list; b.poke(); }
            }
            // Nothing live (no session file, no running background job): only an unseen new session could change the answer,
            // and that shows up in the session files at once, so look rarely. Wakes early as soon as something is live.
            let idle = b.live_ids.lock().unwrap().is_empty();
            let wait = if idle { 60 } else if b.fast_poll() { 6 } else { 15 };
            for _ in 0..wait {
                std::thread::sleep(Duration::from_secs(1));
                if b.quitting.load(Ordering::Relaxed) { return; }
                if idle && !b.live_ids.lock().unwrap().is_empty() { break; }
            }
        }); }
        // Claude Code's own model list for the pickers: soon after the start, then every 6 hours (sooner after a failed try).
        if !PASSIVE.load(Ordering::Relaxed) { let b = self.clone(); named("models", move || {
            let mut wait = 15;
            loop {
                for _ in 0..wait { std::thread::sleep(Duration::from_secs(1)); if b.quitting.load(Ordering::Relaxed) { return; } }
                wait = match crate::models::fetch() {
                    Some((changed, new)) => {
                        if !new.is_empty() { b.toast(format!("New in the model list: {}", new.join(", ")), false); }
                        if changed { b.poke(); }
                        6 * 3600
                    }
                    None => 1800,
                };
            }
        }); }
        // Saved gallery of pictures: read once, off the UI thread.
        // Token usage: incremental scan of every transcript. The state is saved (at most once a minute; a `--shot` copy only
        // reads it) so a start reads only what was appended since, not the whole week again.
        { let b = self.clone(); named("usage", move || { crate::util::background_priority();
            let path = crate::usage::file();
            let passive = PASSIVE.load(Ordering::Relaxed);
            let loaded = UsageScanner::load(&path);
            *b.usage.lock().unwrap() = loaded;
            let mut saved: Option<Instant> = None;
            loop {
                if b.quitting.load(Ordering::Relaxed) { return; }
                let bytes = { let mut u = b.usage.lock().unwrap(); u.scan(); if !passive && saved.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) { u.take_dirty_bytes() } else { None } };
                if let Some(bytes) = bytes { let _ = write_atomic(&path, &bytes); saved = Some(Instant::now()); }
                std::thread::sleep(Duration::from_secs(if b.visible.load(Ordering::Relaxed) { 5 } else { 20 }));
            }
        }); }
        // Token history: every transcript once (several GB, so its own thread and lock), then only what's appended.
        // Saved at most once a minute; a `--shot` copy only shows the saved file.
        { let b = self.clone(); named("history", move || {
            use crate::history::{History, file, local_offset_ms};
            crate::util::background_priority();
            let path = file();
            let passive = PASSIVE.load(Ordering::Relaxed);
            // A file that can't be read now holds the only copy of old totals: nothing is counted or saved until it can.
            let mut wait = 0;
            let mut h = loop {
                match History::load(&path, passive) {
                    Ok(h) => break h,
                    Err(e) => if wait == 0 { eprintln!("{e} (trying again)"); },
                }
                wait = (wait * 2).clamp(1, 30);
                std::thread::sleep(Duration::from_secs(wait));
                if b.quitting.load(Ordering::Relaxed) { return; }
            };
            *b.history.lock().unwrap() = Arc::new(h.view(now_ms(), local_offset_ms(), passive));
            *b.history_sessions.lock().unwrap() = Arc::new(h.per_session());
            let mut saved: Option<Instant> = None;
            loop {
                if b.quitting.load(Ordering::Relaxed) { return; }
                if !passive {
                    h.scan();
                    if h.dirty() && saved.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) { h.save(&path); saved = Some(Instant::now()); }
                }
                *b.history.lock().unwrap() = Arc::new(h.view(now_ms(), local_offset_ms(), true));
                *b.history_sessions.lock().unwrap() = Arc::new(h.per_session());
                b.poke();
                std::thread::sleep(Duration::from_secs(if b.visible.load(Ordering::Relaxed) { 30 } else { 120 }));
            }
        }); }
        // MCP calls per project (`mcp.rs` Auto): the first pass reads the last 30 days of transcripts, then only appended bytes, every 5 minutes.
        if !PASSIVE.load(Ordering::Relaxed) { let b = self.clone(); named("mcp-usage", move || {
            crate::util::background_priority();
            loop {
                if b.quitting.load(Ordering::Relaxed) { return; }
                crate::mcp::refresh_usage(true);
                b.poke();
                for _ in 0..60 { if b.quitting.load(Ordering::Relaxed) { return; } std::thread::sleep(Duration::from_secs(5)); }
            }
        }); }
        // Shell commands per chat (`console.rs`): parsed from the transcript tail, live output read from the task files.
        { let b = self.clone(); named("console", move || loop {
            if b.quitting.load(Ordering::Relaxed) { return; }
            b.console_tick();
            std::thread::sleep(Duration::from_secs(if b.fast_poll() { 3 } else { 20 }));
        }); }
        // Code changes per chat (`code.rs`, the Code tab): parsed from the transcript tail, reused while it is unchanged.
        { let b = self.clone(); named("code", move || loop {
            if b.quitting.load(Ordering::Relaxed) { return; }
            b.code_tick();
            std::thread::sleep(Duration::from_secs(if b.fast_poll() { 2 } else { 20 }));
        }); }
        // Files each recent chat touched (`changes.rs`): parsed from the transcripts, reused while a transcript is unchanged.
        { let b = self.clone(); named("changes", move || loop {
            if b.quitting.load(Ordering::Relaxed) { return; }
            b.changes_tick();
            std::thread::sleep(Duration::from_secs(if b.fast_poll() { 4 } else { 20 }));
        }); }
        // Git state of every project (`gitops.rs`): status often, a quiet fetch when a remote hasn't been looked at for a while.
        { let b = self.clone(); named("git", move || loop {
            if b.quitting.load(Ordering::Relaxed) { return; }
            b.git_tick();
            std::thread::sleep(Duration::from_secs(if b.fast_poll() { 10 } else { 30 }));
        }); }
        // Fable weekly limit check (only when the shared reading is stale; the Node dashboard shares the file).
        { let b = self.clone(); named("fable", move || loop {
            b.maybe_check_fable();
            std::thread::sleep(Duration::from_secs(300));
        }); }
        // Fast lane: every poke (`live_poke`: each streamed piece of a reply or tool call) shows in the open chat and the Code tab at once,
        // at most ~30 times a second, without waiting behind the full rebuild below (`build_state`, slow when it runs long).
        { let me = self.me.clone(); named("fast-lane", move || {
            while live_rx.recv().is_ok() {
                while live_rx.try_recv().is_ok() {}
                let Some(b) = me.upgrade() else { return };
                if b.quitting.load(Ordering::Relaxed) { return; }
                let t = Instant::now();
                let fv = b.feed_version.load(Ordering::SeqCst);
                b.build_feed();
                if b.live_tick() | (b.feed_version.load(Ordering::SeqCst) != fv) { b.wake(); }
                drop(b);
                std::thread::sleep(Duration::from_millis(33).saturating_sub(t.elapsed()));
            }
        }); }
        // Main loop: rebuild the feed of the open session often, the full state every ~1.5s or when poked.
        { let b = self.clone(); named("state", move || {
            // Chats whose host outlived the last dashboard come back first, so the first full pass (and the board
            // automation) already sees them running; only chats whose host is really gone read as ended.
            // The pings and replays can take seconds, so a held pass beside them (it leaves the chats out and starts nothing)
            // fills the window meanwhile.
            if REATTACH.load(Ordering::SeqCst) && !PASSIVE.load(Ordering::Relaxed) {
                let hosts = { let b = b.clone(); std::thread::Builder::new().name("reattach".into()).spawn(move || b.reattach_hosts()) };
                b.build_state(true);
                b.wake();
                match hosts { Ok(h) => { let _ = h.join(); } Err(_) => b.reattach_hosts() }
                b.clone().reattach_terms();
            }
            let mut last_full = Instant::now() - Duration::from_secs(10);
            let mut last_feed_key = String::new();
            let mut last_links = Instant::now();
            // `CATZ_PROF`: every 10 s, how many full passes ran (poked / on the clock) and what the feed and link ticks cost.
            let mut prof = (state::Prof::new(), 0u32, 0u32, Instant::now());
            loop {
                b.look_beat.fetch_add(1, Ordering::Relaxed);
                let poked = rx.recv_timeout(Duration::from_millis(250)).is_ok();
                while rx.try_recv().is_ok() {}
                if b.quitting.load(Ordering::Relaxed) { return; }
                if last_links.elapsed() >= Duration::from_millis(1000) { last_links = Instant::now(); prof.0.time("links+areas", || { b.links_tick(); if projects_known() && topics_known() { b.areas_tick(); } }); }
                let every = if b.fast_poll() { 1500 } else { 4000 };
                if poked || last_full.elapsed() >= Duration::from_millis(every) {
                    if poked { prof.1 += 1; } else { prof.2 += 1; }
                    prof.0.time("build_state", || b.build_state(false));
                    last_full = Instant::now();
                }
                // Wake only for a feed this pass rebuilt: one the fast lane already rebuilt (and woke for) moved the key but shows nothing new.
                let fv = b.feed_version.load(Ordering::SeqCst);
                let key = prof.0.time("build_feed", || b.build_feed());
                if b.feed_version.load(Ordering::SeqCst) != fv { b.wake(); } else if key != last_feed_key { b.skip_wake(); }
                last_feed_key = key;
                if prof.3.elapsed() >= Duration::from_secs(10) {
                    let p = std::mem::replace(&mut prof, (state::Prof::new(), 0, 0, Instant::now()));
                    p.0.done("mainloop-10s", &format!("passes poked={} clock={}", p.1, p.2));
                }
            }
        }); }
    }

    /// The boards have stood still for some minutes: why, in words, for the board and the phone.
    pub fn stuck_note(&self) -> Option<String> {
        let (what, mins) = (*self.stuck.lock().unwrap())?;
        Some(stuck_words(what, mins, self.merging.load(Ordering::Relaxed), self.git_busy.lock().unwrap().values().any(|g| ["Committing…", "Merging…", "Pulling…", "Pushing…"].contains(&g.0))))
    }
    /// `--demo board-stuck` / `board-stuck-git`, and `CATZ_DEMO_STUCK` for the phone page: the note with nothing wrong.
    pub fn demo_stuck(&self, git: bool) { self.merging.store(git, Ordering::Relaxed); *self.stuck.lock().unwrap() = Some((if git { Stuck::Job } else { Stuck::Look }, 4)); }

    /// Window shown, or the phone page asked for something in the last minute.
    pub fn fast_poll(&self) -> bool {
        self.visible.load(Ordering::Relaxed) || now_ms() - (self.phone_seen.load(Ordering::Relaxed) as f64) < 60_000.0
    }

    /// What a chat did over its whole session (the PC header's facts), for the phone. Incremental, like the PC's.
    /// A long transcript's first read goes piece by piece, so the state pass and the open chats get `transcripts` in between.
    pub fn phone_stats(&self, id: &str) -> crate::transcript::Stats {
        let shell = self.shell_files(id);
        loop {
            let (stats, more) = self.transcripts.lock().unwrap().stats_step(id, crate::transcript::STATS_PIECE, &shell);
            if !more { return stats; }
            std::thread::sleep(Duration::from_millis(1)); // the lock isn't fair: taken again at once, nobody waiting would get it
        }
    }
    /// Feed for the phone page: read straight from the transcript, without touching which chat the PC has open.
    /// Same cache key as `build_feed`, so it's cheap. Returns (summary, chat busy, pending approvals).
    pub fn phone_feed(&self, id: &str) -> (Option<Arc<Summary>>, Option<PhoneChat>) {
        self.phone_seen.store(now_ms() as u64, Ordering::Relaxed);
        let sum = self.transcripts.lock().unwrap().summarize(id, 80, 6000);
        let chat = self.chats.get(id).map(|c| { let g = c.lock().unwrap();
            PhoneChat { alive: g.alive, busy: g.busy, pending: g.pending.clone(), queued: g.queue.len(), mode: g.permission_mode.clone(), error: g.error.clone(), asides: g.asides.clone(),
                tool_secs: g.tool_times.iter().filter(|t| t.2 > 0.0).map(|t| (t.0.clone(), (t.2 - t.1) / 1000.0)).collect() } });
        (sum, chat)
    }
    /// A chat's subagents for the phone's chat view (the same list the PC's open chat shows).
    pub fn phone_subagents(&self, id: &str, live: bool) -> Vec<crate::transcript::Subagent> { self.transcripts.lock().unwrap().subagents(id, live, true) }

    /// Phone send: same path as the composer, but run on the action worker (so it can't race a PC send)
    /// and the result comes back to the caller instead of a PC toast. A phone-started chat doesn't open on the PC.
    /// The phone keeps the text of a message it gets an error for, so one it is told was not sent must never go out later.
    pub fn phone_send(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>) -> Result<String, String> {
        // No-tokens runs (--phone-selftest, --shot) never start or reply to a chat, except `--phone-selftest live`.
        if PASSIVE.load(Ordering::Relaxed) && !PHONE_LIVE.load(Ordering::Relaxed) { return Err("Sending is off in a no-tokens run".into()); }
        let (sid, text, cwd) = (session_id.map(String::from), text.to_string(), cwd.map(String::from));
        let work = move |b: &Backend| {
            if b.quitting.load(Ordering::Relaxed) { return Err("Catz Code is quitting, so this was not sent".to_string()); } // the answer may not get out any more
            if let Some(id) = &sid { b.wait_my_edits(id); }
            // Typed by you, like the composer: mid-turn it goes in at once with a quick side reply (`chat_send_now_x`).
            let r = b.chat_send_now_x(sid.as_deref(), &text, &images, cwd.as_deref(), mode, model, vec![], None, None, false, false, true);
            if let Ok(id) = &r { b.user_spoke(id); }
            b.wake();
            r
        };
        // The phone was told that it is being sent, and waits no more.
        let late = |b: &Backend, r: Result<String, String>| if let Err(e) = r { b.toast(format!("A message from the phone was not sent: {e}"), true); };
        ask_worker(&self.jobs, Duration::from_secs(90), work, late).unwrap_or_else(|e| Err(match e {
            NoAnswer::TakenBack => "The dashboard is busy, so this was not sent. Try again in a few minutes",
            NoAnswer::Begun => "This is still being sent. Look if it arrived before you send it again",
        }.into()))
    }

    /// Phone answer to a permission prompt or question; errors go back to the phone.
    pub fn phone_answer(&self, id: &str, request_id: &str, allow: bool, always: bool, message: Option<&str>) -> Result<(), String> {
        let r = match self.chats.get(id) { Some(c) => c.lock().unwrap().answer(request_id, allow, always, message), None => Err("That request is no longer waiting".into()) };
        self.feed_key.lock().unwrap().clear();
        self.poke();
        r
    }

    /// Stop the current turn from the phone.
    pub fn phone_interrupt(&self, id: &str) -> bool {
        match self.chats.get(id) { Some(c) => { self.stop_turn(&c, false); self.poke(); true } None => false }
    }

    fn topic_edit(&self, f: impl FnOnce(&mut crate::topics::Topics) -> Result<Option<crate::topics::Remap>, String> + Send + 'static, project: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |s| {
            let r = {
                let mut g = s.topics.lock().unwrap();
                let mut t = (**g).clone();
                // A rename, move or delete also moves the chats and plan parts below it: not while the saved areas or plans are missing here.
                let r = match f(&mut t) { Ok(Some(_)) if !topics_known() || is_unread(&plans_file()) => Err("The saved areas and plans can't be read yet. Try again in a moment.".to_string()), r => r };
                if r.is_ok() { *g = Arc::new(t); }
                r
            };
            match r {
                Ok(remap) => { s.save_topics(); if let Some(r) = remap { s.apply_topic_remap(&project, &r); } s.feed_key.lock().unwrap().clear(); s.poke(); s.wake(); }
                Err(e) => s.toast(e, true),
            }
        });
    }

    pub fn topic_add(&self, project: &str, path: &str) { let p = path.to_string(); let pr = project.to_string(); self.topic_edit(move |t| t.add(&pr, &p).map(|_| None), project); }
    pub fn topic_rename(&self, project: &str, path: &str, new_name: &str) { let (p, n, pr) = (path.to_string(), new_name.to_string(), project.to_string()); self.topic_edit(move |t| t.rename(&pr, &p, &n).map(Some), project); }
    pub fn topic_move(&self, project: &str, path: &str, new_parent: &str) { let (p, n, pr) = (path.to_string(), new_parent.to_string(), project.to_string()); self.topic_edit(move |t| t.move_to(&pr, &p, &n).map(Some), project); }
    pub fn topic_delete(&self, project: &str, path: &str) { let (p, pr) = (path.to_string(), project.to_string()); self.topic_edit(move |t| t.delete(&pr, &p).map(Some), project); }

    pub fn plan_add_part(&self, project: &str, area: &str, title: &str) { let (p, a, t) = (project.to_string(), area.to_string(), title.to_string()); self.plan_edit(move |pl| pl.add_part(&p, &a, &t).map(|_| ())); }
    pub fn plan_update_part(&self, project: &str, area: &str, id: u32, u: crate::plan::PartUpdate) { let (p, a) = (project.to_string(), area.to_string()); self.plan_edit(move |pl| pl.update_part(&p, &a, id, u)); }
    pub fn plan_remove_part(&self, project: &str, area: &str, id: u32) { let (p, a) = (project.to_string(), area.to_string()); self.plan_edit(move |pl| if pl.remove_part(&p, &a, id) { Ok(()) } else { Err("No such part".into()) }); }

    fn arc(&self) -> Arc<Backend> { self.me.upgrade().expect("backend alive") }

    pub fn poke(&self) { let _ = self.poke.lock().unwrap().send(()); let _ = self.live_poke.lock().unwrap().send(()); }

    /// Wake the window (`repaint`), counted under the calling line in `WAKES`. Every backend repaint goes through here or `waker`.
    #[track_caller]
    pub fn wake(&self) { note_wake(std::panic::Location::caller()); (self.repaint)(); }
    /// `wake` as a closure for code outside the backend (chat streams, terminal hosts), counted under the line that made it.
    #[track_caller]
    pub(super) fn waker(&self) -> Arc<dyn Fn() + Send + Sync> { let at = std::panic::Location::caller(); let r = self.repaint.clone(); Arc::new(move || { note_wake(at); r() }) }
    /// A wake the old rule made here that is now left out: counted in `SKIPS` (the before/after of a change, from one run).
    #[track_caller]
    pub(super) fn skip_wake(&self) { note_in(&SKIPS, std::panic::Location::caller()); }
    /// Only the fast lane (`spawn_threads`): a chat streamed something; the open feeds, the live tool call and the busy count refresh within ~33 ms.
    pub(super) fn live_poke(&self) { let _ = self.live_poke.lock().unwrap().send(()); }

    /// The chats the panes show (at most two; order doesn't matter). Each gets its own `FeedView` (`feed_for`).
    pub fn select(&self, ids: Vec<String>) {
        *self.selected.lock().unwrap() = ids;
        self.feed_key.lock().unwrap().clear(); // force a fresh FeedView (new version) for every selection
        self.poke();
    }
    /// The open chat's feed (an empty one until `build_feed` made it).
    pub fn feed_for(&self, id: &str) -> Arc<FeedView> { self.feeds.read().unwrap().get(id).cloned().unwrap_or_default() }
    /// The newest feed version handed out so far (a selection made now ignores feeds up to this one).
    pub fn feed_version(&self) -> u64 { self.feed_version.load(Ordering::SeqCst) }
    /// The tool call each running chat is writing right now (chat id -> what it has typed so far).
    pub fn live_code(&self) -> Arc<HashMap<String, crate::chat::LiveView>> { self.live_code.lock().unwrap().clone() }
    /// Token totals per chat from the saved history (input, output, cache read/write kept apart): the Water tab.
    pub fn chat_token_totals(&self) -> Arc<HashMap<String, crate::history::Tokens>> { self.history_sessions.lock().unwrap().clone() }

    /// A public-mode demo chat (`home_demo` ids): nothing may act on it. Says so in a toast and returns true.
    pub fn demo_chat(&self, id: &str) -> bool {
        let d = id.starts_with("home-");
        if d { self.toast("Public mode: this is a demo chat", false); }
        d
    }

    pub fn toast(&self, text: impl Into<String>, error: bool) {
        self.toasts.lock().unwrap().push(Toast { text: text.into(), error, at: Instant::now(), reopen: None });
        self.wake();
    }

    /// Queue slow work for the action worker (in order, off the UI thread).
    fn job(&self, f: impl FnOnce(&Backend) + Send + 'static) { let _ = self.jobs.lock().unwrap().send(Box::new(f)); }

    /// Next session the UI should select, if any (new chats, and the open chat changing id).
    pub fn take_select(&self) -> Option<String> {
        let mut q = self.select_queue.lock().unwrap();
        if q.is_empty() { None } else { Some(q.remove(0)) }
    }

    /// Sends that failed since the last call: (draft key, text) so the UI can restore the draft.
    pub fn take_failed_sends(&self) -> Vec<(String, String, Vec<crate::attach::Image>)> { std::mem::take(&mut *self.failed_sends.lock().unwrap()) }

    /// `stop_chats` = false (tray "Restart"): leave the chat hosts and terminal hosts running; the next start reattaches them.
    pub fn shutdown(&self, stop_chats: bool) {
        self.quitting.store(true, Ordering::Relaxed);
        if let Some(f) = &*self.at_quit.lock().unwrap() { f(); }
        let index = crate::search::quit(); // the search thread saves its index while the rest here goes on
        let commands = crate::util::quit_commands(); // the same for a push: its git and hook end, a browser its sign-in opened stays
        // First: a message you sent just before may still wait behind another job, and what it saves is flushed below.
        if !flush_jobs(&self.jobs, JOBS_WAIT) {
            let left = self.outbox.rest();
            eprintln!("quit: the action worker was still busy after {JOBS_WAIT:?}; {} messages waited behind it, the next start puts them back in their boxes", left.len());
            if !PASSIVE.load(Ordering::Relaxed) { chats::keep_unsent(&crate::chathost::hosts_dir(), &left); }
        }
        self.keep_late();
        chat_meta_flush();
        // Before `stop_all`: a chat that ends has no outbox to ask any more.
        if !self.chats.flush(Duration::from_secs(1)) { eprintln!("quit: a chat's queue was still being saved after 1 s"); }
        if stop_chats { self.chats.stop_all(); if !PASSIVE.load(Ordering::Relaxed) { self.terms_stop_all(); } }
        if index.is_some_and(|i| !i.wait()) { eprintln!("quit: the search index wasn't saved, the next start reads more transcripts again"); }
        if !commands.wait() { eprintln!("quit: a push or fetch was still ending, the rest of it goes with the app"); }
    }
}


#[cfg(test)]
mod tests {
    /// Taken twice by one thread it says so at once instead of waiting for itself; other threads just wait their turn.
    #[test]
    fn the_boards_lock_names_a_second_lock_by_its_own_thread() {
        let l = std::sync::Arc::new(super::BoardLock::new(0));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let _one = l.lock().unwrap(); let _two = l.lock(); }));
        let why = r.unwrap_err().downcast::<String>().unwrap();
        assert!(why.starts_with("deadlock: src") && why.contains("mod.rs"), "{why}");
        let l = std::sync::Arc::new(super::BoardLock::new(0));
        let all: Vec<_> = (0..4).map(|_| { let l = l.clone(); std::thread::spawn(move || for _ in 0..1000 { *l.lock().unwrap() += 1; }) }).collect();
        for t in all { t.join().unwrap(); }
        assert_eq!(*l.lock().unwrap(), 4000);
    }

    /// The boards' note comes after three minutes without a beat, and goes with the next one. An idle job worker is no hang.
    #[test]
    fn a_hang_is_seen_after_three_minutes() {
        use super::Stuck;
        let mut w = super::Watch::default();
        assert_eq!((0..100).filter_map(|i| w.see(i, 4)).count(), 0, "it moves, and no job runs");
        let seen: Vec<_> = (0..30).map(|_| w.see(100, 4)).collect();
        assert!(seen[..18].iter().all(|x| x.is_none()) && seen[18] == Some((Stuck::Look, 3)) && seen[29] == Some((Stuck::Look, 4)), "{seen:?}");
        assert_eq!(w.see(101, 4), None);
        let job: Vec<_> = (0..20).map(|i| w.see(200 + i, 5)).collect();
        assert!(job[17].is_none() && job[18] == Some((Stuck::Job, 3)), "{job:?}");
        assert_eq!(w.see(300, 7), None, "the next job runs");
        for what in [Stuck::Look, Stuck::Job] { for (merging, git) in [(false, false), (true, false), (false, true)] {
            let t = super::stuck_words(what, 3, merging, git);
            assert!(t.starts_with("The boards have stood still for 3 min") && t.contains("restart the dashboard from the tray") != (merging || git) && t.contains("Don't restart") == (merging || git), "{t}");
            assert_eq!(t.contains("a git hook may be running"), merging && what == Stuck::Job, "{t}");
        } }
    }

    /// A message that waits for a hung job is either sent or kept at quit, never both and never neither.
    #[test]
    fn a_waiting_message_is_taken_once() {
        let o = super::Outbox::default();
        let m = |t: &str| ("s1".to_string(), t.to_string(), vec![]);
        let ids = ["one", "two", "three"].map(|t| o.put(m(t)));
        assert_eq!(o.take(ids[1]).unwrap().1, "two");
        assert!(o.take(ids[1]).is_none());
        assert_eq!(o.rest().iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["one", "three"], "in the order they were written");
        assert!(o.take(ids[0]).is_none() && o.rest().is_empty(), "its job comes too late");
    }

    /// What a held-up worker hadn't begun when the wait was given up is never done; what it had begun is, and the wait says which.
    #[test]
    fn work_taken_back_from_a_held_up_worker_is_never_done() {
        use super::*;
        type Sent = Mutex<Vec<&'static str>>;
        let (tx, rx) = channel::<JobFor<Sent>>();
        let sent = Arc::new(Sent::default());
        let worker = { let sent = sent.clone(); std::thread::spawn(move || for job in rx { job(&sent); }) };
        let jobs = Mutex::new(tx);
        let long = Duration::from_secs(20);
        let send = |m: &'static str| move |s: &Sent| { s.lock().unwrap().push(m); m };
        assert_eq!(ask_worker(&jobs, long, send("one"), |_, _| panic!("in time")), Ok("one"));
        // A slow merge holds the worker: the phone gives up, and sends again once it goes on.
        let (go, gate) = channel::<()>();
        jobs.lock().unwrap().send(Box::new(move |_| { let _ = gate.recv(); })).unwrap();
        assert_eq!(ask_worker(&jobs, Duration::from_millis(50), send("two"), |_, _| panic!("never done")), Err(NoAnswer::TakenBack));
        go.send(()).unwrap();
        assert_eq!(ask_worker(&jobs, long, send("two again"), |_, _| panic!("in time")), Ok("two again"));
        assert_eq!(*sent.lock().unwrap(), ["one", "two again"]);
        // Begun, but slow itself: said so, and its result isn't lost.
        let ((go, gate), (begun_tx, begun), (late_tx, late)) = (channel::<()>(), channel::<()>(), channel());
        let slow = move |s: &Sent| { let _ = begun_tx.send(()); let _ = gate.recv(); send("three")(s) };
        assert_eq!(ask_worker(&jobs, Duration::from_secs(2), slow, move |_, r| { let _ = late_tx.send(r); }), Err(NoAnswer::Begun));
        begun.try_recv().unwrap();
        go.send(()).unwrap();
        assert_eq!(late.recv_timeout(long), Ok("three"));
        // A worker that is gone does nothing any more.
        drop(jobs);
        worker.join().unwrap();
        let (gone, rx) = channel::<JobFor<Sent>>();
        drop(rx);
        assert_eq!(ask_worker(&Mutex::new(gone), long, send("four"), |_, _| ()), Err(NoAnswer::TakenBack));
        assert_eq!(*sent.lock().unwrap(), ["one", "two again", "three"]);
    }

    /// Waiting files are written in order, each once with its latest value, and `flush` also waits for the one being written.
    #[test]
    fn write_later_keeps_the_latest_value_in_order_and_flush_waits() {
        use super::*;
        let q = Arc::new(WriteQueue::default());
        let max = Duration::from_secs(20);
        assert!(q.flush(max), "nothing was asked for");
        let ((started_tx, started), (go, gate), (done_tx, done)) = (channel::<()>(), channel::<()>(), channel::<(String, i64)>());
        { let q = q.clone(); std::thread::spawn(move || q.run(|p, v| { let _ = started_tx.send(()); let _ = gate.recv(); let _ = done_tx.send((p.to_string_lossy().into_owned(), v.as_i64().unwrap())); true })); }
        q.put("a".into(), json!(1));
        started.recv_timeout(max).unwrap(); // a=1 is being written: too late to replace, and the queue is empty
        assert!(!q.flush(Duration::from_millis(20)), "a write in flight is not done");
        for (p, v) in [("b", 1), ("a", 2), ("b", 2), ("a", 3)] { q.put(p.into(), json!(v)); }
        for _ in 0..3 { go.send(()).unwrap(); }
        assert!(q.flush(max));
        assert_eq!(done.try_iter().collect::<Vec<_>>(), [("a".into(), 1), ("b".into(), 2), ("a".into(), 3)]);
        // The real one, to a real file.
        let f = std::env::temp_dir().join(format!("catz-write-later-{}.json", std::process::id()));
        for i in 0..50 { write_later(f.clone(), json!({ "n": i })); }
        assert!(write_later_flush(max));
        assert_eq!(read_json(&f), Some(json!({ "n": 49 })));
        let _ = fs::remove_file(&f);
    }

    /// A file somebody holds is written once it is let go, with the newest value, and holds up no other. Quitting tries at once, and not for ever.
    #[test]
    fn a_write_that_fails_is_tried_again() {
        use super::*;
        use std::os::windows::fs::OpenOptionsExt;
        let d = std::env::temp_dir().join(format!("catz-write-again-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let (f, other) = (d.join("held.json"), d.join("other.json"));
        fs::write(&f, r#"{"n":0}"#).unwrap();
        let hold = || fs::OpenOptions::new().read(true).share_mode(1).open(&f).unwrap(); // (1 = others may read it, nobody may replace it)
        let n = |f: &PathBuf| read_json(f).map(|v| v["n"].as_i64().unwrap());
        let q = Arc::new(WriteQueue::default());
        { let q = q.clone(); std::thread::spawn(move || q.run(write_now)); }
        let until = |ok: &dyn Fn() -> bool| { let from = Instant::now(); while !ok() { assert!(from.elapsed() < TEST_WAIT); std::thread::sleep(Duration::from_millis(10)); } };
        let held = hold();
        q.put(f.clone(), json!({ "n": 1 })); q.put(other.clone(), json!({ "n": 1 }));
        until(&|| n(&other) == Some(1) && q.waiting.lock().unwrap().list.iter().any(|w| w.failed > 0));
        assert_eq!(n(&f), Some(0));
        drop(held); until(&|| n(&f) == Some(1)); // by itself
        // Let go while `flush` waits: it is written before `flush` gives up. (Again when it isn't: on a full PC the next try, or the letting go, can come after `WRITE_TRIES`.)
        until(&|| {
            let held = hold();
            q.put(f.clone(), json!({ "n": 2 })); until(&|| q.waiting.lock().unwrap().list.iter().any(|w| w.failed > 0)); q.put(f.clone(), json!({ "n": 3 }));
            let t = Instant::now(); assert!(!q.flush(TEST_WAIT)); assert!(t.elapsed() >= WRITE_TRIES && t.elapsed() < TEST_WAIT, "{:?}", t.elapsed());
            let free = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(300)); drop(held); });
            let ok = q.flush(TEST_WAIT);
            free.join().unwrap();
            until(&|| q.flush(TEST_WAIT)); assert_eq!(n(&f), Some(3));
            ok
        });
        // What isn't read yet isn't written over, now or later.
        set_unread(&f, true); q.put(f.clone(), json!({ "n": 4 })); assert!(q.flush(TEST_WAIT)); set_unread(&f, false); assert_eq!(n(&f), Some(3));
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2, "no temp file stays");
        let _ = fs::remove_dir_all(&d);
    }

    /// Settings changed just before Quit get to the disk although it is so busy that one write takes over a second.
    #[test]
    fn quitting_waits_for_a_slow_settings_write() {
        use super::*;
        let q = Arc::new(WriteQueue::default());
        let (tx, done) = channel::<PathBuf>();
        { let q = q.clone(); std::thread::spawn(move || q.run(|p, _| { std::thread::sleep(Duration::from_millis(700)); let _ = tx.send(p.to_path_buf()); true })); }
        q.put("window".into(), json!(1));
        q.put("ui-prefs".into(), json!(1));
        assert!(q.flush(SETTINGS_WAIT));
        assert_eq!(done.try_iter().count(), 2);
    }

    /// Quitting waits for a send behind a slow job, but not past the limit, and not for a worker that is gone.
    #[test]
    fn quitting_waits_for_a_send_behind_a_slow_job_up_to_the_limit() {
        use super::*;
        let (tx, rx) = channel::<JobFor<Mutex<Vec<&str>>>>();
        let sent = Arc::new(Mutex::new(vec![]));
        let worker = { let sent = sent.clone(); std::thread::spawn(move || for job in rx { job(&sent); }) };
        let jobs = Mutex::new(tx);
        let (go, gate) = channel::<()>();
        jobs.lock().unwrap().send(Box::new(move |_| { let _ = gate.recv(); })).unwrap();
        jobs.lock().unwrap().send(Box::new(|s| s.lock().unwrap().push("typed just before Quit"))).unwrap();
        let t = Instant::now();
        assert!(!flush_jobs(&jobs, Duration::from_millis(50)), "the slow job is not through");
        assert!(t.elapsed() >= Duration::from_millis(50) && t.elapsed() < Duration::from_secs(10), "gave up at the limit: {:?}", t.elapsed());
        assert!(sent.lock().unwrap().is_empty());
        let opener = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(100)); go.send(()).unwrap(); });
        assert!(flush_jobs(&jobs, Duration::from_secs(20)));
        assert_eq!(*sent.lock().unwrap(), ["typed just before Quit"]);
        opener.join().unwrap();
        let (gone, rx) = channel::<JobFor<()>>();
        drop(rx);
        assert!(flush_jobs(&Mutex::new(gone), Duration::ZERO), "no worker, nothing to wait for");
        drop(jobs);
        worker.join().unwrap();
    }

    /// Mid-turn messages and their side replies land in the feed by time; a message the transcript already shows isn't doubled.
    #[test]
    fn asides_go_into_the_feed_in_time_order() {
        use crate::chat::{Aside, AsideState};
        use crate::transcript::{FeedItem, FeedKind};
        let it = |kind: FeedKind, text: &str, ts: f64| FeedItem { kind, text: text.into(), ts, tool_id: None, done: false };
        let mut feed = vec![it(FeedKind::User, "fix the bug", 1000.0), it(FeedKind::Tool, "Bash", 2000.0), it(FeedKind::Tool, "Edit", 9000.0)];
        let asides = vec![
            Aside { id: 1, uuid: "u1".into(), text: "how's it going?".into(), ts: 3000.0, state: AsideState::Done, reply: Some(("Going well, running the tests.".into(), 4000.0)) },
            Aside { id: 2, uuid: "u2".into(), text: "also add a test".into(), ts: 10_000.0, state: AsideState::Asking, reply: None },
        ];
        super::Backend::with_asides(&mut feed, &asides);
        let got: Vec<(&str, f64)> = feed.iter().map(|f| (f.text.as_str(), f.ts)).collect();
        assert_eq!(got, [("fix the bug", 1000.0), ("Bash", 2000.0), ("how's it going?", 3000.0), ("Going well, running the tests.", 4000.0), ("Edit", 9000.0), ("also add a test", 10_000.0)]);
        assert_eq!(feed[3].kind, FeedKind::Claude);
        assert_eq!(feed.iter().map(|f| f.done).collect::<Vec<_>>(), [false, false, true, true, false, true], "aside lines are marked");
        // the transcript shows the message itself (with the link note in front): not added again, and it starts a turn
        let mut feed = vec![FeedItem { tool_id: Some("u1".into()), ..it(FeedKind::User, "note\n\nhow's it going?", 3100.0) }];
        super::Backend::with_asides(&mut feed, &asides[..1]);
        assert_eq!(feed.iter().filter(|f| f.kind == FeedKind::User).count(), 1);
        assert_eq!(feed.len(), 2);
        assert!(!feed[0].done && feed[1].done);
        // a tool ran between the message and its reply: the reply still sits right under the message
        let mut feed = vec![it(FeedKind::User, "fix the bug", 1000.0), it(FeedKind::Tool, "Bash", 3500.0)];
        super::Backend::with_asides(&mut feed, &asides[..1]);
        assert_eq!(feed.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), ["fix the bug", "how's it going?", "Going well, running the tests.", "Bash"]);
        // a second message sent before the first one's reply came: each reply under its own message
        let two = vec![asides[0].clone(), Aside { id: 3, uuid: "u3".into(), text: "and the docs".into(), ts: 3500.0, state: AsideState::Done, reply: Some(("Noted.".into(), 5000.0)) }];
        let mut feed = vec![it(FeedKind::User, "fix the bug", 1000.0)];
        super::Backend::with_asides(&mut feed, &two);
        assert_eq!(feed.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), ["fix the bug", "how's it going?", "Going well, running the tests.", "and the docs", "Noted."]);
    }

    /// A message with pictures is one line in the feed (a mid-turn one too, when the transcript has it as well) and gets its own small
    /// pictures. All these read the same, so only their ids tell them apart.
    #[test]
    fn a_message_with_pictures_shows_them_once() {
        use crate::{attach::{from_bytes, test_png, Sent}, chat::{Aside, AsideState}, transcript::{FeedItem, FeedKind}};
        const PIC: &str = "[image attached]";
        let it = |kind: FeedKind, text: &str, ts: f64| FeedItem { kind, text: text.into(), ts, tool_id: None, done: false };
        let line = |id: &str, text: &str, ts: f64| FeedItem { tool_id: Some(id.into()), ..it(FeedKind::User, text, ts) };
        let sent = |n: u8, id: Option<&str>| Sent { key: n as u64, id: id.map(Into::into), thumbs: vec![from_bytes(&test_png([n, 0, 0]), "a.png").unwrap().small()] };
        let aside = |id: &str, text: &str, ts| Aside { id: 1, uuid: id.into(), text: text.into(), ts, state: AsideState::Done, reply: None };
        let all = [sent(1, Some("a")), sent(2, Some("b")), sent(3, None), sent(4, Some("c"))];
        let (a, b, c) = (Some(all[0].thumbs[0].uid), Some(all[1].thumbs[0].uid), Some(all[3].thumbs[0].uid));
        let show = |mut feed: Vec<FeedItem>, asides: &[Aside]| {
            super::Backend::with_asides(&mut feed, asides);
            let pics = super::Backend::pics_in(&feed, &all);
            feed.iter().enumerate().filter(|(_, f)| f.kind == FeedKind::User).map(|(i, _)| pics.get(&i).map(|t| t[0].uid)).collect::<Vec<_>>()
        };
        // An idle send, a second one 1.5 s later into its turn (only the app knows of it), one after the turn.
        let feed = vec![line("a", PIC, 100_000.0), it(FeedKind::Tool, "Bash", 120_000.0), line("c", PIC, 190_000.0)];
        assert_eq!(show(feed.clone(), &[aside("b", PIC, 101_500.0)]), [a, b, c]);
        // The first lines are cut off: the last keeps its own, and one nobody sent from here has none.
        assert_eq!(show(vec![line("c", PIC, 190_000.0), line("x", PIC, 200_000.0)], &[]), [c, None]);
        // The turn was stopped long after its last line: the transcript has the message as the next turn's, and it isn't doubled.
        assert_eq!(show(vec![line("x", "go", 100_000.0), it(FeedKind::Tool, "Bash", 101_000.0), line("b", PIC, 220_000.0)], &[aside("b", PIC, 130_000.0)]), [None, b]);
        // The same after the chat's process restarted (its asides are gone).
        assert_eq!(show(vec![line("b", PIC, 220_000.0)], &[]), [b]);
        // Two logged as one line that can't be told apart: one row with both pictures, and both replies under it in order.
        let mut feed = vec![line("a b", "[2 images attached]\n\nhi", 220_000.0)];
        let reply = |id: &str, r: &str| Aside { reply: Some((r.into(), 1.0)), ..aside(id, PIC, 130_000.0) };
        super::Backend::with_asides(&mut feed, &[reply("a", "one"), reply("b", "two")]);
        assert_eq!(feed.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), ["[2 images attached]\n\nhi", "one", "two"]);
        assert_eq!(super::Backend::pics_in(&feed, &all)[&0].iter().map(|t| Some(t.uid)).collect::<Vec<_>>(), [a, b]);
        // A long text is cut in the feed, and a linked chat's note stands in front of it.
        let long = format!("{PIC}\n\n{}", "word ".repeat(2000));
        assert_eq!(show(vec![line("b", &format!("{PIC}\n\nnote\n\nword word…"), 130_100.0)], &[aside("b", &long, 130_000.0)]), [b]);
        assert_eq!(crate::attach::split_tag("[image attached]\n\nlook at this"), (PIC, "look at this"));
        assert_eq!(crate::attach::split_tag("[image attached]"), (PIC, ""));
        assert_eq!(crate::attach::split_tag("[2 images attached] or not"), ("", "[2 images attached] or not"));
        assert_eq!(crate::attach::feed_text(" a ", 2), "[2 images attached]\n\na");
    }

    /// The side call: a never-saved fork with nothing it could act with; its JSON answer gives the reply and its cost.
    #[test]
    fn side_call_args_and_answer() {
        use super::chats::{aside_args, aside_input, parse_aside};
        let a = aside_args("sid-1", Some("claude-opus-5-6"));
        let has = |pair: [&str; 2]| a.windows(2).any(|w| w[0] == pair[0] && w[1] == pair[1]);
        assert!(has(["--resume", "sid-1"]) && has(["--tools", ""]) && has(["--model", "claude-opus-5-6"]) && has(["--input-format", "stream-json"]) && has(["--output-format", "stream-json"]));
        for f in ["--verbose", "--fork-session", "--no-session-persistence", "--strict-mcp-config", "--append-system-prompt"] { assert!(a.iter().any(|x| x == f), "{f}"); }
        assert!(!aside_args("s", None).iter().any(|x| x == "--model"), "no model: Claude Code's default");
        assert!(a.iter().all(|x| !x.contains('\n')), "nothing a claude.cmd shim would mangle");
        assert_eq!(parse_aside(r#"{"type":"result","is_error":false,"result":"Going well.\n<state>done</state>","total_cost_usd":0.0002}"#), Some(("Going well.".into(), 0.0002)));
        let stream = "{\"type\":\"system\"}\n{\"type\":\"assistant\"}\n{\"type\":\"result\",\"result\":\"Noted.\",\"total_cost_usd\":0.5}\n";
        assert_eq!(parse_aside(stream), Some(("Noted.".into(), 0.5)));
        assert_eq!(parse_aside(r#"{"type":"result","is_error":true,"result":"boom"}"#), None);
        assert_eq!(parse_aside(r#"{"type":"result","result":"  "}"#), None);
        // Its message carries the pictures sent, before the question: one line.
        let png = crate::attach::from_bytes(&crate::attach::test_png([9, 9, 9]), "a.png").unwrap();
        let block = crate::attach::content("", std::slice::from_ref(&png))[0].clone();
        let input = aside_input(&crate::chat::AsideAsk { ids: vec![1], texts: vec!["[image attached]\n\nlook at this".into()], blocks: vec![block.clone()] });
        assert!(input.ends_with('\n') && input.lines().count() == 1);
        let v: serde_json::Value = serde_json::from_str(&input).unwrap();
        assert_eq!((v["type"].as_str(), &v["message"]["content"][0]), (Some("user"), &block));
        assert_eq!(v["message"]["content"][0]["source"]["data"].as_str(), Some(png.b64.as_str()));
        assert!(v["message"]["content"][1]["text"].as_str().unwrap().ends_with("look at this"));
        assert_eq!(parse_aside("not json"), None);
    }

    /// A chat's stream no longer clears every feed key: its feed key must move for anything its `ChatView` shows, and only then.
    #[test]
    fn chat_view_sig_moves_only_for_what_is_shown() {
        use super::{ChatView, state::chat_view_sig};
        let p = |id: &str| crate::chat::Pending { request_id: id.into(), tool: "Bash".into(), summary: String::new(), input: serde_json::Value::Null, description: None, suggestions: None };
        let base = ChatView { alive: true, busy: true, draft: "abc".into(), tool_secs: [("t1".to_string(), 1.5), ("t2".to_string(), 2.0), ("t3".to_string(), 0.25)].into(), turn_tokens: Some((10, 100)), context: 100, window: None,
            pending: vec![p("r1")], error: None, permission_mode: "default".into(), queued: 0, model: Some("opus".into()), credit: false };
        let s = chat_view_sig(&base);
        let mut same = base.clone(); same.tool_secs = base.tool_secs.iter().map(|(k, v)| (k.clone(), *v)).collect::<Vec<_>>().into_iter().rev().collect(); // another map: another seed and order
        assert_eq!(chat_view_sig(&same), s, "map order is not a change");
        let changes: Vec<Box<dyn Fn(&mut ChatView)>> = vec![
            Box::new(|c| c.draft = "abd".into()), // same length, other text
            Box::new(|c| c.pending = vec![p("r2")]), // one card answered, the next one up
            Box::new(|c| c.permission_mode = "plan".into()),
            Box::new(|c| { c.tool_secs.insert("t1".into(), 9.0); }),
            Box::new(|c| c.busy = false),
            Box::new(|c| c.turn_tokens = Some((11, 100))),
            Box::new(|c| c.context = 160_000),
            Box::new(|c| c.window = Some(200_000)),
        ];
        for (i, f) in changes.iter().enumerate() { let mut c = base.clone(); f(&mut c); assert_ne!(chat_view_sig(&c), s, "change {i} must move the key"); }
    }

    #[test]
    fn inbox_to_delivery() {
        use crate::links::{Links, write_inbox_file, format_delivery, Who};
        let d = std::env::temp_dir().join(format!("inbox-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut l = Links::default();
        l.add("a", "b", 0.0).unwrap();
        write_inbox_file(&d, "a", "b", "hello b", 1.0).unwrap();
        write_inbox_file(&d, "a", "zzz", "nobody linked", 2.0).unwrap();   // refused: no link
        write_inbox_file(&d, "b", "a", "   ", 3.0).unwrap();                // refused: empty
        std::fs::write(d.join("junk.json"), "not json").unwrap();            // unreadable: just removed
        let (ok, refused) = super::drain_inbox(&mut l, &d, 5.0);
        assert_eq!(ok, 1);
        assert_eq!(refused.len(), 2);
        assert!(crate::links::list_inbox(&d).is_empty(), "every file is consumed");
        assert_eq!(l.find("a", "b").unwrap().budget, crate::links::DEFAULT_BUDGET - 1);
        // target mid-turn: stays queued; unknown: dropped; idle: delivered with the label
        let (r, gone) = l.take_ready(&|_| Some(true));
        assert!(r.is_empty() && gone.is_empty() && l.queued_for("b") == 1);
        let (r, _) = l.take_ready(&|_| Some(false));
        assert_eq!(r.len(), 1);
        let text = format_delivery(&r[0], &Who { name: "Chat A".into(), project: "Proj".into() });
        assert!(text.contains("Chat A") && text.contains("NOT from the user") && text.contains("hello b"));
        assert_eq!(l.queued_for("b"), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn topic_remap_reaches_chat_meta_and_plans() {
        use crate::topics::{Remap, Topics};
        use serde_json::json;
        let mut t = Topics::default();
        t.add("P", "UI/Home").unwrap();
        let meta = json!({
            "c1": { "topic": "UI/Home", "topicProject": "P" },
            "c2": { "topic": "UI", "topicProject": "P" },
            "c3": { "topic": "UI/Home", "topicProject": "OTHER" },
            "c4": { "name": "no topic" },
        });
        let r = t.rename("P", "UI", "Front").unwrap();
        let mut ch = super::remap_meta_topics(&meta, "P", &r); ch.sort();
        assert_eq!(ch, vec![("c1".to_string(), "Front/Home".to_string()), ("c2".to_string(), "Front".to_string())]);
        // delete: chats land in the parent
        let r = t.delete("P", "Front/Home").unwrap();
        let meta2 = json!({ "c1": { "topic": "Front/Home", "topicProject": "P" } });
        assert_eq!(super::remap_meta_topics(&meta2, "P", &r), vec![("c1".to_string(), "Front".to_string())]);
        // a plan area follows the same remap
        let mut p = crate::plan::Plans::default();
        p.add_part("P", "UI/Home", "x").unwrap();
        p.remap("P", &Remap { from: "UI".into(), to: "Front".into() });
        assert_eq!(p.parts("P", "Front/Home").len(), 1);
    }

    #[test]
    fn project_keys_and_area_chat() {
        use super::{project_key, last_action_line, Project};
        let ps = vec![Project { name: "A".into(), path: "D:/a".into() }, Project { name: "AB".into(), path: "D:/a/b".into() }];
        assert_eq!(project_key(&ps, r"D:\a").as_deref(), Some("D:/a"));
        assert_eq!(project_key(&ps, "d:/A/b/src").as_deref(), Some("D:/a/b"));
        assert_eq!(project_key(&ps, "D:/ab"), None);
        assert_eq!(project_key(&ps, "E:/a"), None);
        // Remembered answers follow the project list: a project added or removed is seen at once, asked twice gives the same.
        let more = vec![Project { name: "E".into(), path: "E:/a".into() }];
        assert_eq!(project_key(&more, "E:/a/x").as_deref(), Some("E:/a"));
        assert_eq!(project_key(&ps, "E:/a/x"), None);
        assert_eq!(project_key(&ps[..1], "d:/A/b/src").as_deref(), Some("D:/a"));
        assert_eq!(project_key(&ps, "d:/A/b/src").as_deref(), Some("D:/a/b"));
        assert_eq!(project_key(&ps, "d:/A/b/src").as_deref(), Some("D:/a/b"));
        assert_eq!(last_action_line(None, Some("Last: x")).as_deref(), Some("Last: x"));
        assert_eq!(last_action_line(None, Some("")), None);
    }

    #[test]
    fn console_sig_sees_same_length_output_change() {
        use crate::console::{Entry, Shell, State};
        let m = |tail: &str| std::collections::HashMap::from([("c".to_string(), std::sync::Arc::new(vec![Entry { tool_id: "t".into(), shell: Shell::Bash, command: "srv".into(), description: String::new(), background: true, task_id: None, output_file: None, state: State::Running, output_tail: tail.into(), live: true, ts_start: None, ts_end: None }]))]);
        assert_eq!(super::console_sig(&m("step 1")), super::console_sig(&m("step 1")));
        assert_ne!(super::console_sig(&m("step 1")), super::console_sig(&m("step 2")), "a tail at its size cap changes without growing");
    }

    #[test]
    fn kept_chats_delete_and_return() {
        let mut k = super::KeptChats::default();
        k.kept.insert("a".into());
        assert!(!k.hides("a", false, 0.0), "not deleted: shown");
        k.kept.remove("a"); k.deleted.insert("a".into(), 10_000.0);
        assert!(k.hides("a", false, 9_000.0) && k.hides("a", false, 11_000.0), "idle, no activity since: stays hidden");
        assert!(!k.hides("a", false, 20_000.0) && !k.deleted.contains_key("a"), "new activity: back, mark dropped");
        k.deleted.insert("b".into(), 10_000.0);
        assert!(!k.hides("b", true, 0.0) && k.deleted.is_empty(), "working / needs you again: back");
        let j: super::KeptChats = serde_json::from_str("{}").unwrap();
        assert!(j.kept.is_empty() && j.deleted.is_empty());
    }

    #[test]
    fn board_checks_roundtrip_and_restart() {
        use super::{check_from_json, check_to_json};
        use crate::board::{CheckPhase as P, StepCheck};
        use crate::gate::{Attempt, CheckResult, Outcome};
        let c = StepCheck { phase: P::Fixing, attempt: Attempt { restarts: 1, effort: Some("high".into()), model: Some("opus".into()), fixes: 1, reruns: 1, asks: 1, resumes: 2 }, retries: 2, command: "cargo test".into(),
            result: Some(CheckResult { outcome: Outcome::Exited(101), tail: "boom".into(), files: vec!["src/a.rs".into()] }), at: 5.0 };
        assert_eq!(check_from_json(&check_to_json(&c)), Some(c.clone()));
        let timed = StepCheck { result: Some(CheckResult { outcome: Outcome::TimedOut, tail: "x".into(), files: vec![] }), phase: P::Paused("why".into()), ..c.clone() };
        assert_eq!(check_from_json(&check_to_json(&timed)), Some(timed));
        // A passed check keeps no output; a check cut short by a restart waits for the user.
        let passed = check_from_json(&check_to_json(&StepCheck { phase: P::Passed, ..c.clone() })).unwrap();
        assert_eq!((passed.phase, passed.result.map(|r| r.tail)), (P::Passed, Some(String::new())));
        for phase in [P::Running, P::Queued, P::Waiting] { assert!(matches!(check_from_json(&check_to_json(&StepCheck { phase, ..c.clone() })).unwrap().phase, P::Paused(_))); }
        assert_eq!(check_from_json(&serde_json::json!({})), None);
    }

    #[test]
    fn queue_json_round_trips_and_skips_what_cannot_resume() {
        use crate::board::{Held, Resume};
        use super::{json, queue_from_json, queue_to_json};
        let held = vec![Held { id: 3, auto: true, mode: Some("auto".into()), model: None, at: Some(1.5e12) }, Held { id: 4, auto: false, mode: None, model: Some("opus".into()), at: None }];
        let resume = vec![(7, Resume { session: "s7".into(), seen: 1.0e12, at: Some(1.5e12), sent: false })];
        assert_eq!(queue_from_json(&queue_to_json(&held, &resume)), (held, resume));
        // a continue time that is missing, or a session that isn't named, can't be used
        let (h, r) = queue_from_json(&json!({ "held": [{ "auto": true }], "resume": [{ "id": 1, "session": "s", "at": null }, { "id": 2, "at": 5.0 }] }));
        assert!(h.is_empty() && r.is_empty());
    }

    #[test]
    fn look_json_round_trips_and_skips_what_it_cannot_read() {
        use crate::board::{SavedLook, TaskState as T};
        use super::{json, look_from_json, look_to_json};
        let look = SavedLook { prev: vec![(2, T::Waiting), (3016, T::Running), (3017, T::Check)], worked: vec![3016], follow: vec![] };
        assert_eq!(look_from_json(&look_to_json(&look)), look);
        let l = look_from_json(&json!({ "prev": { "1": "ready", "x": "ready", "2": "bogus", "3": 4 }, "worked": [5, "6"] }));
        assert_eq!(l, SavedLook { prev: vec![(1, T::Ready)], worked: vec![5], follow: vec![] });
        assert_eq!(look_from_json(&json!(null)), SavedLook::default(), "an older board-auto.json has no look");
    }

    #[test]
    fn board_chat_states() {
        use crate::board::ChatState as C;
        use super::{board_chat_state, is_limit_stop, Level};
        assert!(is_limit_stop("rate_limit", "") && is_limit_stop("invalid_request", "You've hit your session limit") && !is_limit_stop("server_error", "Overloaded"));
        assert_eq!([Level::Busy, Level::You, Level::Ready, Level::Done, Level::Failed].map(|l| board_chat_state(l, false)), [C::Busy, C::NeedsYou, C::Finished, C::Finished, C::Failed]);
        assert_eq!(board_chat_state(Level::Failed, true), C::LimitHit);
        // Only a stopped turn counts as hitting the limit.
        assert_eq!(board_chat_state(Level::Busy, true), C::Busy);
    }

    #[test]
    fn a_finished_step_chat_shows_working_while_its_check_runs() {
        use crate::board::{CheckPhase as P, StepCheck, TaskState as T};
        use super::{checking_label as l, Level};
        let at = |phase: P| StepCheck { phase, attempt: crate::gate::Attempt::new(None, None), retries: 0, command: String::new(), result: None, at: 0.0 };
        assert_eq!(l(Level::Ready, T::Check, Some(&at(P::Running))), Some("Checking"));
        assert_eq!(l(Level::Ready, T::Check, Some(&at(P::Queued))), Some("Check queued"));
        assert_eq!(l(Level::Ready, T::Check, Some(&at(P::Reviewing))), Some("Reviewing"));
        // Done with the check, or stopped for the user, or no check: shown as it is.
        for p in [P::Passed, P::Paused("x".into())] { assert_eq!(l(Level::Ready, T::Check, Some(&at(p))), None); }
        assert_eq!(l(Level::Ready, T::Check, None), None);
        // A chat that asks the user, already works, or is closed keeps its own level.
        for lv in [Level::You, Level::Busy, Level::Failed, Level::Done] { assert_eq!(l(lv, T::Check, Some(&at(P::Running))), None, "{lv:?}"); }
        assert_eq!(l(Level::Ready, T::Done, Some(&at(P::Running))), None);
    }

    #[test]
    fn reviewer_answers_parse_and_the_step_prompt_follows_it() {
        use super::{parse_judge as p, judge_question, board_ops::done_clause_j};
        use crate::gate::Verdict as V;
        assert_eq!(p("done"), Some(V::Done));
        assert_eq!(p("**Done.**"), Some(V::Done));
        assert_eq!(p("\nreview: the save menu was left as a stub\n"), Some(V::Review("the save menu was left as a stub".into())));
        assert_eq!(p("Review: the check `cargo test` still fails."), Some(V::Review("the check `cargo test` still fails.".into())));
        assert_eq!(p("review"), Some(V::Review("it gave no reason".into())));
        assert_eq!(p("I think it is probably fine."), None, "anything else is no answer, so never done");
        assert_eq!(p(""), None);
        // The third answer: done, but something the step asked to verify was not verified.
        let un = |s: &str| Some(V::Unverified(s.into()));
        assert_eq!(p("done, unverified: the swipe on a real phone"), un("the swipe on a real phone"));
        assert_eq!(p("**Done, unverified: the swipe on a real phone.**"), un("the swipe on a real phone"));
        assert_eq!(p("Done (unverified: the click (step 3))."), un("the click (step 3)"));
        assert_eq!(p("done, unverified: the click (step 3)"), un("the click (step 3)"), "its own bracket stays");
        assert_eq!(p("done; unverified the frame time"), un("the frame time"));
        assert_eq!(p("done, unverified - the frame time"), un("the frame time"));
        assert_eq!(p("done, unverified: --phone-selftest was not run"), un("--phone-selftest was not run"), "a flag keeps its dashes");
        assert_eq!(p("done, but unverified: ratio 16:9 on İstanbul's screen"), un("ratio 16:9 on İstanbul's screen"));
        assert_eq!(p("done, unverified: none of the gestures were tried"), un("none of the gestures were tried"));
        assert_eq!(p("done, unverified"), un("it didn't say what"));
        for s in ["done, unverified: none", "done (unverified: nothing)", "Done, unverified: N/A.", "done. Nothing is unverified.", "done: all of it"] { assert_eq!(p(s), Some(V::Done), "{s}"); }
        assert_eq!(p("review: done, unverified: the save"), Some(V::Review("done, unverified: the save".into())));
        // It reaches the stage's wrap-up on the step's note, also when there is no note.
        use super::board_ops::unverified_note as n;
        assert_eq!(n("Added the menu.\n".into(), Some("the click")), "Added the menu.\nUnverified: the click");
        assert_eq!((n(String::new(), Some("the click")), n("Added.".into(), None), n("Added.".into(), Some(" "))), ("Unverified: the click".to_string(), "Added.".to_string(), "Added.".to_string()));
        let q = judge_question(7, "Save menu", "Add a save menu.\n", None, None, None, &[]);
        assert!(q.contains("Step 7: Save menu\nAdd a save menu.") && q.contains("(it ended without a closing message)") && q.contains("- (none)") && !q.contains("turn before"));
        let q = judge_question(7, "Save menu", "", Some(" All done. "), Some("done"), None, &["The step has no check command.".into()]);
        assert!(q.contains("(no details written)") && q.contains("\nAll done.\n") && q.contains("It labelled its turn: done") && q.contains("- The step has no check command."));
        // A question typed in after the report: the reviewer sees the report, then the question, then the answer.
        let q = judge_question(7, "Save menu", "", Some("Waiting on the check."), Some("waiting: board check"), Some(("Why does it say review?", "Added the save menu; tests pass.")), &[]);
        let at = |s: &str| q.find(s).unwrap();
        assert!(at("Added the save menu; tests pass.") < at("Why does it say review?") && at("Why does it say review?") < at("Waiting on the check."));
        // With a reviewer no chat ticks its own step off; without one a step with no check still does.
        let b = crate::board::parse("# Board: t\n\n# Stage 1: A\n## [~] 1. a\nFiles: src/a.rs\n\n## [~] 2. b\nCheck: cargo test\nFiles: src/b.rs\n");
        assert!(done_clause_j(&b, 1, false).contains("change its heading") && !done_clause_j(&b, 1, false).contains("reviewer"));
        assert!(done_clause_j(&b, 1, true).contains("don't change its heading") && done_clause_j(&b, 1, true).contains("A reviewer then reads your last message"));
        // The facts never read as evidence against a finished step: [~] is expected, and the edited-files list is only a lower bound.
        use super::board_ops::{changed_fact, heading_fact};
        assert!(heading_fact(crate::board::Status::Working).contains("as expected") && !heading_fact(crate::board::Status::Working).contains("in progress"));
        assert!(changed_fact("", 0).contains("none seen") && changed_fact("", 0).contains("not seen") && changed_fact("src/a.rs", 1).ends_with(": src/a.rs"));
        for n in [0, 1] { assert!(changed_fact("src/a.rs", n).contains("through the shell") && changed_fact("src/a.rs", n).contains("a file missing here is no sign it wasn't changed")); }
        assert!(done_clause_j(&b, 2, true).contains("runs `cargo test` itself") && done_clause_j(&b, 2, true).contains("A reviewer then reads your last message") && !done_clause_j(&b, 2, false).contains("reviewer"));
    }

    #[test]
    fn helper_answers_are_asked_once_and_survive_a_save() {
        use super::{parse_recap, Extras, ExtraKind as K};
        assert_eq!(parse_recap("- Added the Save button.\n\n* cargo test passes (302).\nline 3: The click itself is untested.\nA fourth line."), Some("Added the Save button.\ncargo test passes (302).\nThe click itself is untested.".into()));
        assert_eq!(parse_recap("  \n"), None);
        use super::{parse_wrap, wrap_question};
        assert_eq!(parse_wrap("# Wrap-up\n- Waves and power-ups are in.\n\n- The boss fight was not tried by hand.\n"), Some("Wrap-up\nWaves and power-ups are in.\nThe boss fight was not tried by hand.".into()));
        assert_eq!(parse_wrap("\n"), None);
        let q = wrap_question("Space shooter", "Stage 2: Enemies", &[(4, "Waves".into(), "Added waves.\nTests pass.".into()), (5, "Boss".into(), " ".into())]);
        assert!(q.contains("Finished stage: Stage 2: Enemies") && q.contains("Step 4: Waves\nAdded waves.\nTests pass.") && q.contains("Step 5: Boss\n(no note on how its chat ended)"));
        let mut x = Extras::default();
        x.known.insert((K::Wrap, "D:/p|1-2".into()), (1, "Done.".into()));
        assert_eq!(Extras::from_json(&x.to_json()).peek(K::Wrap, "D:/p|1-2"), Some("Done."));
        use super::{parse_commit, commit_question};
        assert_eq!(parse_commit("`fix(ui): the Draft button keeps what you typed.`\n\nBody text."), Some("fix(ui): the Draft button keeps what you typed".into()));
        assert_eq!(parse_commit("Subject: feat(git): commit message drafts"), Some("feat(git): commit message drafts".into()));
        assert_eq!(parse_commit("```\n```"), None);
        assert_eq!(parse_commit("Co-Authored-By: someone"), None);
        assert!(commit_question("=== a.rs\n+x", &["fix: a".into()]).contains("Recent subjects in this repo:\nfix: a\n\nThe diff to commit:\n=== a.rs"));
        use super::{parse_area, area_question};
        assert_eq!(parse_area("`UI/Home`"), Some("UI/Home".into()));
        assert_eq!(parse_area("\nArea: Phone\n"), Some("Phone".into()));
        assert_eq!(parse_area("None."), Some(String::new()), "none fits: remembered, so it isn't asked again");
        assert_eq!(parse_area(""), None);
        assert!(area_question("Fix the QR page", &["Phone".into(), "UI/Home".into()]).contains("Areas:\nPhone\nUI/Home\n\nChat title: Fix the QR page"));
        let mut x = Extras::default();
        assert_eq!(x.get_or_queue(K::Recap, "c1", 7, false, || unreachable!()), None, "helpers off: nothing is queued");
        assert_eq!(x.get_or_queue(K::Recap, "c1", 7, true, || "q7".into()), None);
        assert_eq!(x.get_or_queue(K::Recap, "c1", 7, true, || unreachable!()), None, "already queued");
        assert_eq!(x.queue.len(), 1);
        x.get_or_queue(K::Recap, "c1", 8, true, || "q8".into());
        assert_eq!(x.queue.iter().map(|q| q.3.as_str()).collect::<Vec<_>>(), ["q8"], "a newer reply replaces the older question");
        x.known.insert((K::Recap, "c1".into()), (8, "Did it.\nTests pass.".into()));
        x.failed.insert((K::Recap, "c2".into()), 3);
        assert_eq!(x.get_or_queue(K::Recap, "c2", 3, true, || unreachable!()), None, "no answer last time: not asked again for the same reply");
        let back = Extras::from_json(&x.to_json());
        assert_eq!(back.known.get(&(K::Recap, "c1".into())), Some(&(8, "Did it.\nTests pass.".to_string())));
        let mut back = back;
        assert_eq!(back.get_or_queue(K::Recap, "c1", 8, false, || unreachable!()).as_deref(), Some("Did it.\nTests pass."));
        assert_eq!(back.get_or_queue(K::Recap, "c1", 9, false, || unreachable!()), None, "a note on an older reply isn't shown for a newer one");
    }

    #[test]
    fn out_of_scope_files_are_matched_to_the_open_steps_that_own_them() {
        let b = crate::board::parse("# Board: t\n\n# Stage 1: A\n## [~] 1. a\nFiles: src/a.rs\n\n## [~] 2. Enemy waves\nFiles: src/enemy/, ui.rs\n\n## [x] 3. c\nFiles: src/done.rs\n\n## [ ] 4. d\nFiles: src/*.toml\n");
        let out: Vec<String> = ["src/enemy/wave.rs", "src/done.rs", "docs/readme.md", "src/x/ui.rs", "src/cfg.toml"].iter().map(|s| s.to_string()).collect();
        let f = super::board_ops::scope_facts(&b, 1, &out);
        assert_eq!(f.len(), 2);
        assert!(f[0].contains("src/enemy/wave.rs -> step 2 (Enemy waves, in progress)") && f[0].contains("src/x/ui.rs -> step 2") && f[0].contains("src/cfg.toml -> step 4 (d, to do)") && !f[0].contains("done.rs"), "{}", f[0]);
        assert!(f[1].contains("src/done.rs, docs/readme.md"), "a finished step no longer owns its files: {}", f[1]);
        assert!(super::board_ops::scope_facts(&b, 1, &[]).is_empty());
        assert!(super::board_ops::scope_facts(&b, 2, &["src/enemy/wave.rs".to_string()])[0].contains("no open step owns"), "its own step isn't another step");
    }

    #[test]
    fn triage_answers_parse() {
        use super::{parse_triage as p, triage_question};
        use crate::gate::Triage as T;
        assert_eq!(p("mine"), Some(T::Mine));
        assert_eq!(p("**Mine.**"), Some(T::Mine));
        assert_eq!(p("other: src/enemy.rs is step 5's and doesn't compile yet"), Some(T::Other("src/enemy.rs is step 5's and doesn't compile yet".into())));
        assert_eq!(p("\nFlaky: crates.io could not be reached\n"), Some(T::Flaky("crates.io could not be reached".into())));
        assert_eq!(p("flaky"), Some(T::Flaky("no reason given".into())));
        assert_eq!(p("It looks like a compile error."), None, "no answer: the gate's own rule decides");
        let long = "x".repeat(9000) + "\nerror: boom";
        let q = triage_question(4, "Waves", "cargo test", "exited with code 101", &long, &["Other steps in progress in this repo: none.".into()]);
        assert!(q.contains("Step 4: Waves") && q.contains("`cargo test`") && q.ends_with("Whose failure:") && q.contains("error: boom") && q.len() < 4600, "only the end of the output is sent");
        assert!(triage_question(4, "Waves", "cargo test", "timed out", "  ", &[]).contains("(no output)"));
    }

    /// Spends tokens (seven small calls on the saved key, Haiku and Sonnet, about half a cent; ask first): `cargo test helpers_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn helpers_live() {
        use super::*;
        use crate::gate::Triage as T;
        let ask = |model: &str, sys: &str, q: &str, max: u32| crate::anthropic::messages(model, sys, q, max).map(|r| r.0).unwrap_or_else(|e| format!("ERROR {e}"));
        let (haiku, sonnet) = (crate::anthropic::TEST_MODEL, crate::anthropic::JUDGE_MODEL);
        let facts = vec!["The step's own files: src/ui/windows.rs".to_string(), "Files the step's chat changed: src/ui/windows.rs".to_string(), "Other steps in progress in this repo: step 5 (Enemy waves), files: src/enemy/".to_string()];
        let mine = ask_triage(&triage_question(3, "Save button", "cargo test", "exited with code 101", "error[E0308]: mismatched types\n  --> src/ui/windows.rs:88:21\n   |\n88 |     let n: u32 = \"x\";\nerror: could not compile `app` (bin \"app\") due to 1 previous error", &facts));
        let other = ask_triage(&triage_question(3, "Save button", "cargo test", "exited with code 101", "error[E0425]: cannot find function `spawn_wave` in this scope\n  --> src/enemy/waves.rs:40:9\nerror: could not compile `app` (bin \"app\") due to 1 previous error", &facts));
        let flaky = ask_triage(&triage_question(3, "Save button", "cargo test", "exited with code 101", "    Updating crates.io index\nwarning: spurious network error (3 tries remaining): failed to connect to index.crates.io: Could not resolve host\nerror: failed to get `serde` as a dependency of package `app`\nCaused by: network failure seems to have happened", &facts));
        println!("triage: own error -> {mine:?}\ntriage: another step's file -> {other:?}\ntriage: network -> {flaky:?}");
        let recap = parse_recap(&ask(haiku, RECAP_PROMPT, "User's request:\nAdd a Save button to the settings window.\n\nThe assistant's closing message (start and end of it when long):\nAdded the Save button to `settings_window`; it writes ui-prefs.json through the tmp+rename helper. cargo check and cargo test pass (302 tests). Not verified: the click itself, no selftest covers it.\n\nFiles it changed: src/ui/windows.rs\n\nNote:", 140));
        println!("recap -> {recap:?}");
        let area = parse_area(&ask(haiku, AREA_PROMPT, &area_question("Fix the QR pairing page on the phone", &["Board".into(), "Phone".into(), "UI/Home".into(), "Usage".into()]), 30));
        println!("area -> {area:?}");
        let commit = parse_commit(&ask(haiku, COMMIT_PROMPT, &commit_question("=== src/ui/windows.rs\n@@ -80,6 +80,9 @@\n     ui.add(egui::Slider::new(&mut self.side_scale, 1.0..=1.8));\n+    if ui.button(\"Save\").clicked() {\n+        self.b.save_prefs();\n+    }\n", &["fix(phone): closed chats capped per project".into(), "feat(ui): Settings window (General / Phone / API key)".into()]), 60));
        println!("commit -> {commit:?}");
        let wrap = parse_wrap(&ask(sonnet, WRAP_PROMPT, &wrap_question("Space shooter", "Stage 2: Enemies", &[(4, "Waves".into(), "Added enemy waves that speed up with the score.\ncargo test passes.".into()), (8, "Power-ups".into(), "Added rapid fire and the shield as drops.\nThe wave timer in the drop code is still a stub.".into())]), 260));
        println!("wrap -> {wrap:?}");
        assert_eq!(mine, Some(T::Mine));
        assert!(matches!(other, Some(T::Other(_))), "{other:?}");
        assert!(matches!(flaky, Some(T::Flaky(_))), "{flaky:?}");
        assert!(recap.as_deref().is_some_and(|r| r.lines().count() <= 3 && r.to_lowercase().contains("save")), "{recap:?}");
        assert_eq!(area.as_deref(), Some("Phone"));
        assert!(commit.as_deref().is_some_and(|c| c.len() <= 110 && !c.contains('\n')), "{commit:?}");
        assert!(wrap.as_deref().is_some_and(|w| w.lines().count() <= 5 && w.to_lowercase().contains("stub")), "{wrap:?}");
    }

    /// Spends tokens (eight small Sonnet calls on the saved key; ask first): `cargo test reviewer_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reviewer_live() {
        use super::{ask_judge, judge_question};
        use crate::gate::Verdict as V;
        use super::board_ops::{changed_fact, heading_fact};
        let facts = |n: &str| vec!["The step has no check command.".to_string(), changed_fact(n, n.split(", ").filter(|s| !s.is_empty()).count()), heading_fact(crate::board::Status::Working), "Follow-up steps on the board that need this one: none.".to_string()];
        let body = "Add a Save button to the settings window that writes ui-prefs.json. Files: src/ui/windows.rs";
        let good = ask_judge(&judge_question(3, "Save button", body, Some("Added the Save button to `settings_window` in src/ui/windows.rs; it writes ui-prefs.json through the existing tmp+rename helper. cargo check and cargo test pass (302 tests). Looked at a --shot: the button sits under the size slider. The settings selftest presses it and reads ui-prefs.json back: right. Not verified: a second monitor with another scale."), Some("done"), None, &facts("src/ui/windows.rs")));
        // The same work, but what the step changed was never tried.
        let untried = ask_judge(&judge_question(3, "Save button", body, Some("Added the Save button to `settings_window` in src/ui/windows.rs; it writes ui-prefs.json through the existing tmp+rename helper. cargo check and cargo test pass (302 tests). Not verified: I never opened the window or pressed the button, so saving itself is untried."), Some("done"), None, &facts("src/ui/windows.rs")));
        println!("changed behaviour not tried -> {untried:?}");
        assert!(matches!(untried, V::Unverified(_)));
        let bad = ask_judge(&judge_question(3, "Save button", body, Some("I added the button's layout, but writing the file isn't wired up yet: the prefs writer needs a refactor first, which I left for later. cargo check passes."), Some("done"), None, &facts("src/ui/windows.rs")));
        // The user asked the finished chat about the board while its check ran; its answer said it waits on the check (Project Beyond step 341).
        let mut passed = facts("src/ui/windows.rs");
        passed[0] = "The check `cargo test` was run by the dashboard just now and passed.".into();
        let asked = ask_judge(&judge_question(3, "Save button", body, Some("Most likely because the step is still waiting on the dashboard: the board check is mid-run and the reviewer reads my report after it passes. My report named one departure from the step text: the button also takes the window size, because the writer needs it."), Some("waiting: board check and reviewer"), Some(("Why does it say review on the board?", "Added the Save button to `settings_window` in src/ui/windows.rs; it writes ui-prefs.json through the existing tmp+rename helper. One departure: it also takes the window size, because the writer needs it. cargo check and cargo test pass. Committed.")), &passed));
        // Docs appended with `echo >>` and committed: the edited-files list never saw them (Project Hole step 20).
        let docs = "Add an UpgradeState module that holds upgrade state and the buy calls; note the backup in docs/BACKUPS.md and the change in docs/CHANGELOG.md. Files: src/UpgradeState.luau, docs/BACKUPS.md, docs/CHANGELOG.md";
        let echoed = ask_judge(&judge_question(20, "UpgradeState module", docs, Some("Added src/UpgradeState.luau with the upgrade state and the buy calls; HudController now uses it. Appended the backup line to docs/BACKUPS.md and the entry to docs/CHANGELOG.md, committed as d4b6a1a. Playtested the buy flow in Studio: upgrades apply and persist. Not verified: a real finger swipe on a phone."), Some("done"), None, &facts("src/upgradestate.luau")));
        // Another chat's heads-up arrived after the report; the answer is only about that.
        let heads = ask_judge(&judge_question(3, "Save button", body, Some("Thanks, noted: draw.rs is yours, I didn't touch it."), Some("done"), Some(("Heads-up from step 4's chat: I'm editing src/ui/draw.rs, keep out of it.", "Added the Save button to `settings_window` in src/ui/windows.rs; it writes ui-prefs.json through the existing tmp+rename helper. cargo check and cargo test pass.")), &facts("src/ui/windows.rs")));
        // Still a review: part of the step left over with no follow-up step.
        let budget = ask_judge(&judge_question(9, "Mesher budget", "Make level-0 meshing fit in 1 ms per chunk and check seams between levels.", Some("Meshing is now 1.6 ms per chunk at level 0, down from 3 ms; I couldn't get it under 1 ms. Seams not checked yet. cargo test passes."), Some("done"), None, &facts("src/mesh.rs")));
        // Studio code: no list and no commit can show it. The commit that is listed is another chat's.
        let mut studio = facts("");
        studio.push(super::board_ops::studio_fact(&["studio/serverscriptservice/waves.luau".to_string()], std::path::Path::new("no-such-folder")).unwrap());
        studio.push(super::board_ops::commits_fact(&[super::board_ops::Commit { id: "a1b2c3d".into(), at: 0.0, subject: "feat(map): new spawn island".into(), files: vec!["docs/map.md".into()] }], None).unwrap());
        let in_studio = ask_judge(&judge_question(12, "Enemy waves", "Add enemy waves that get faster each round. Files: studio/ServerScriptService/Waves.luau", Some("Added ServerScriptService.Waves in Studio: ten waves, each 8% faster than the last. Playtested three rounds: the enemies spawn and speed up, no errors in the output."), Some("done"), None, &studio));
        println!("work in Roblox Studio -> {in_studio:?}");
        assert_eq!(in_studio, V::Done);
        // The work is all there, but the look the step's text asked for was not taken.
        let unseen = ask_judge(&judge_question(3, "Save button", "Add a Save button to the settings window that writes ui-prefs.json. Take a --shot of the window and check that the button isn't cut off. Files: src/ui/windows.rs", Some("Added the Save button to `settings_window` in src/ui/windows.rs; it writes ui-prefs.json through the existing tmp+rename helper. cargo check and cargo test pass (302 tests). Not verified: I took no --shot, so whether the button is cut off is unchecked."), Some("done"), None, &facts("src/ui/windows.rs")));
        println!("asked-for look not taken -> {unseen:?}");
        assert!(matches!(unseen, V::Unverified(_)));
        println!("finished step -> {good:?}\nhalf-done step -> {bad:?}\nquestion after the report -> {asked:?}\necho-appended docs -> {echoed:?}\nheads-up answer -> {heads:?}\nmissed budget -> {budget:?}");
        assert_eq!(good, V::Done);
        assert!(matches!(bad, V::Review(_)));
        assert_eq!(asked, V::Done);
        assert_eq!(echoed, V::Done);
        assert_eq!(heads, V::Done);
        assert!(matches!(budget, V::Review(_)));
    }

    #[test]
    fn turn_state_answers_parse_and_survive_a_save() {
        use super::{parse_turn_state as p, Wait as W};
        assert_eq!(p("done"), Some(W::None));
        assert_eq!(p("Done."), Some(W::None));
        assert_eq!(p("reply: go-ahead to push the branch"), Some(W::Reply("go-ahead to push the branch".into())));
        assert_eq!(p("**decision:** commit or stash `search.rs`."), Some(W::Decision("commit or stash `search.rs".into())));
        assert_eq!(p("\nwaiting: <PR #50 to merge>\n"), Some(W::On("PR #50 to merge".into())));
        assert_eq!(p("waiting"), Some(W::On(String::new())));
        assert_eq!(p("waiting: none"), Some(W::None));
        assert_eq!(p("decision: done"), Some(W::None));
        assert_eq!(p("reply: nothing merged yet, confirm the merge"), Some(W::Reply("nothing merged yet, confirm the merge".into())));
        assert_eq!(p("decision: Not applicable; the assistant asked no decision question"), Some(W::None));
        assert_eq!(p("I think it is finished"), None);
        assert_eq!(p(""), None);
        // Labels and card lines.
        assert_eq!(W::On("PR #50".into()).label().as_deref(), Some("Waiting on PR #50"));
        assert_eq!(W::Decision("A or B".into()).line(), "needs a decision · A or B");
        assert_eq!(W::On("2 background tasks".into()).line(), "waiting on 2 background tasks");
        assert_eq!((W::Ok.line(), W::None.line(), W::None.label()), ("needs your OK".into(), String::new(), None));
        // The saved file gives the same answers back; the key (a u64) is kept exact.
        let mut t = super::TurnStates::default();
        for (id, w) in [("a", W::None), ("b", W::Reply("x".into())), ("c", W::Decision(String::new())), ("d", W::On("ci".into()))] { t.known.insert(id.into(), (u64::MAX - 7, w)); }
        let path = std::env::temp_dir().join(format!("catz-turn-states-{}.json", std::process::id()));
        std::fs::write(&path, serde_json::to_string(&t.to_json()).unwrap()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(super::TurnStates::from_json(&v).known, t.known);
        assert_eq!(v["d"], serde_json::json!({ "k": (u64::MAX - 7).to_string(), "s": "waiting", "w": "ci" }));
        assert_ne!(super::reply_key("a"), super::reply_key("b"));
    }

    #[test]
    fn a_chats_own_closing_line_is_not_the_last_word() {
        use super::{chats::{sounds_like_ask, told_end}, Level as L, Wait as W};
        let (h, on, pick) = (3600e3, |t: &str| W::On(t.into()), || Some(W::Decision("pick one".into())));
        assert_eq!(told_end(W::None, None, 0.0), (L::Ready, W::None));
        assert_eq!(told_end(on("PR #50"), None, h), (L::Ready, on("PR #50")));
        // An old wait is not "done".
        assert_eq!(told_end(on("PR #50"), None, 3.0 * h), (L::Ready, on("PR #50 (2h+ ago, check it)")));
        assert_eq!(told_end(on(""), None, 3.0 * h), (L::Ready, on("something (2h+ ago, check it)")));
        // The second look only adds "needs you", also to an old wait.
        assert_eq!(told_end(W::None, pick(), 0.0), (L::You, W::Decision("pick one".into())));
        assert_eq!(told_end(on("PR #50"), pick(), 3.0 * h), (L::You, W::Decision("pick one".into())));
        assert_eq!(told_end(W::None, Some(on("a build")), 0.0), (L::Ready, W::None));
        assert_eq!(told_end(on("PR #50"), Some(W::None), 0.0), (L::Ready, on("PR #50")));
        assert_eq!(told_end(W::Reply("x".into()), Some(W::None), 0.0), (L::You, W::Reply("x".into())));
        for (reply, want) in [("It's on hold until you pick one, and so are the PC-load changes.", true), ("That would be posted publicly, so it’s your call.", true), ("**Which one?**\n\nBoth work.", true),
            ("When you close the window, tell me and I'll stop the server.", true), ("The game is open. I'll stop the server when you're done.", false), ("The page is open on the left monitor; when you’re done with it, just close it.", false), ("Fixed and committed; all 312 tests pass.", false), ("A restart from the tray picks it up. Nothing is left on this step.", false)] {
            assert_eq!(sounds_like_ask(reply), want, "{reply}");
        }
        assert!(!sounds_like_ask(&format!("Should I? {}", "It is done. ".repeat(60))), "only the end counts");
    }

    /// Endings of real chats (2026-12-19/24), shortened, with whether the user is needed.
    const ENDINGS: [(&str, &str, bool); 14] = [
        ("Is the backend slow?", "Boot is 2 s faster now. The antivirus scan is the rest: the board has the options: exclusions, reporting it to Microsoft, or signing the builds. It's on hold until you pick one, and so are the PC-load changes in step 5.7.", true),
        ("Can hot reload work with Play?", "I could add a comment to #2346 that states the goal plainly, says hot reload is blocked too, and asks whether there's an update. That would be posted publicly under your account, so it's your call.", true),
        ("Open the game for me", "The game is open and the server is running in the background. When you close the window, tell me and I'll stop the server.", false),
        ("Import my orders", "I opened the shop's login page. Sign in and tell me when you're done, then I'll run the import.", true),
        ("Fix the thrusters", "The thrusters are fixed and the scene is open in Blender. If the thrusters look right to you, I'm done with them. If not, tell me what to change, such as bigger nozzles or smaller flames.", false),
        ("Make me a render of the ship", "The render is saved in `art/ship.png`. If you want it in the game, tell me and I'll start on that. It would need a lighter version first.", false),
        ("How big is the file?", "154 MB. It also contains your other two models. If you'd rather not share those, tell me and I'll make a version without them.", false),
        ("Fix the clipped label", "Fixed and committed; cargo test passes. The last chat to finish builds the release, and a restart from the tray then picks it up. Not verified: a real mouse click.", false),
        ("Can sculpting work here?", "Yes, up to about 5 million triangles on your card. If you want to try it, tell me what to sculpt. An asteroid would show quickly what the quality is like.", false),
        ("Deploy the worker", "The worker is built and its tests pass. It isn't deployed: that publishes it to your account, so I need your go-ahead first.", true),
        // A later step owns the choice (2026-12-24, Haiku said "decision"); the one after it asks for the choice now.
        ("Board step 2 (Lamp in style B): draw the lamp in style B too and put both on one sheet", "The lamp in style B is drawn and sits next to style A on one sheet: `art/lamps.png`. Picking a style is step 3's.\n\n**What B weighs next to A** (about 40 lamps follow, so this may matter for the pick):\n\n| | A | B |\n|---|---|---|\n| Triangles | 1,200 | 1,900 |\n| File | 2 MB | 3 MB |\n\n- **Written down:** `art/README.md` lists both styles.\n\n**Verified:** both files open and the sheet shows all six pairs. Everything is committed.\n\n**Not verified:** B hasn't been seen in the game. The pictures are renders.\n\n**Still open:** Blender is running with `lamps.blend` loaded and nothing unsaved. I didn't start it, so I left it. Close it when you want the memory back.", false),
        ("Board step 2 (Lamp in style B): draw the lamp in style B too and put both on one sheet", "Both lamps are on one sheet: `art/lamps.png`. A is lighter, B looks better close up. Step 3 draws the other 40 lamps in the style you pick, so I need to know first: A or B.", true),
        // The words of an offer, or a later step's choice, in a reply that does need the user.
        ("Fix the login bug", "I found two ways to fix it and changed nothing yet. The rewrite takes longer but also covers the reset page. If you'd rather have the quick patch than the rewrite, tell me which and I'll build it.", true),
        ("Board step 2 (Lamp in style B): draw the lamp in style B too, put both on one sheet and push", "Both lamps are on one sheet: `art/lamps.png`. Picking a style is step 3's. The branch isn't pushed yet: I need your OK for that.", true),
    ];
    /// Asks `model` about every ending `times` times, four at a time (more at once and the API refuses some), and fails when an answer is wrong. `strict`: an ending that doesn't need the user must be a plain "done".
    /// `ENDINGS_ONLY=word,word` asks only the replies with one of these words, `ENDINGS_USD=0.01` starts no call once that much is spent (what is left out counts as wrong).
    fn endings_live(model: &str, times: usize, strict: bool) {
        use super::Wait as W;
        let only = std::env::var("ENDINGS_ONLY").unwrap_or_default();
        let max: f64 = std::env::var("ENDINGS_USD").map_or(f64::MAX, |x| x.parse().unwrap());
        let all: Vec<_> = ENDINGS.iter().filter(|e| only.is_empty() || only.split(',').any(|w| e.1.contains(w))).flat_map(|e| std::iter::repeat_n(e, times)).collect();
        let spent = std::sync::Mutex::new(0.0);
        let got: Vec<_> = std::thread::scope(|s| {
            let asks: Vec<_> = (0..4).map(|k| { let (all, spent) = (&all, &spent); s.spawn(move || all.iter().skip(k).step_by(4).map(|&&(user, reply, needs_you)| {
                if *spent.lock().unwrap() >= max { println!("not asked"); return (reply, needs_you, None); }
                let (w, usd) = super::chats::ask_ending(model, &format!("User's last message:\n{user}\n\nEnd of the assistant's final reply:\n{reply}\n\nLabel:"));
                *spent.lock().unwrap() += usd;
                (reply, needs_you, w)
            }).collect::<Vec<_>>()) }).collect();
            asks.into_iter().flat_map(|a| a.join().unwrap()).collect()
        });
        let mut wrong = 0;
        for (reply, needs_you, w) in &got {
            let ok = match w { Some(W::Reply(_) | W::Decision(_)) => *needs_you, Some(W::None) => !needs_you, Some(_) => !needs_you && !strict, None => false };
            if !ok { wrong += 1; }
            println!("{} {w:?}  (needs you: {needs_you})\n   {}", if ok { "ok   " } else { "WRONG" }, reply.replace('\n', " / "));
        }
        println!("{model}: {wrong} of {} wrong, ${:.4}", got.len(), spent.lock().unwrap());
        assert_eq!(wrong, 0);
    }
    /// Spends tokens (14 small Sonnet calls on the saved key, $0.03; ask first): `cargo test second_look_live -- --ignored --nocapture`.
    /// A "waiting" for a finished one is let through: the second look drops it (`told_end`).
    #[test]
    #[ignore]
    fn second_look_live() { endings_live(crate::anthropic::JUDGE_MODEL, 1, false) }
    /// The same endings on Haiku, which labels the chats without a closing line of their own; twice each, under a cent (ask first): `cargo test haiku_endings_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn haiku_endings_live() { endings_live(crate::anthropic::TEST_MODEL, 2, true) }

    /// Spends tokens (a few Haiku calls): `cargo test turn_state_live -- --ignored --nocapture` prints what Haiku says about the newest real chats.
    #[test]
    #[ignore]
    fn turn_state_live() {
        let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(crate::util::projects_dir()).into_iter().flatten().flatten()
            .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p))).collect();
        files.sort(); files.reverse();
        let n: usize = std::env::var("TURN_STATE_N").ok().and_then(|x| x.parse().ok()).unwrap_or(12);
        let mut tr = crate::transcript::Transcripts::default();
        for (_, f) in files.into_iter().take(n) {
            let id = f.file_stem().unwrap().to_string_lossy().into_owned();
            let Some(sum) = tr.summarize_ttl(&id, 8, 900, std::time::Duration::ZERO) else { continue };
            let Some(reply) = sum.reply_end.as_deref() else { println!("-- {id}: no closing reply (asks_you={})", sum.asks_you); continue };
            let got = super::ask_turn_state(&super::turn_state_question(&sum, reply));
            let end: String = reply.chars().rev().take(170).collect::<Vec<_>>().into_iter().rev().collect();
            println!("-- {:?}  (old asks_you={})\n   …{}", got, sum.asks_you, end.replace('\n', " / "));
        }
    }

    #[test]
    fn stop_labels() {
        assert_eq!(super::stop_label("rate_limit", "You've hit your 5-hour limit · resets 8:20am (America/New_York)"), "Limit hit · resets 8:20am");
        assert_eq!(super::stop_label("rate_limit", "You've hit your session limit"), "Limit hit");
        assert_eq!(super::stop_label("authentication_failed", "Please run /login · API Error: 403"), "Stopped · login needed");
        assert_eq!(super::stop_label("server_error", "Failed to refresh OAuth token"), "Stopped · error");
    }
    fn view(id: &str, cwd: &str, step: Option<u32>) -> super::SessionView {
        super::SessionView { session_id: id.into(), bg_id: None, remote_url: None, kind: "dashboard".into(), name: id.into(), cwd: cwd.into(), live: true, level: super::Level::Ready, label: String::new(), wait: super::Wait::None,
            last_activity: None, last_ts: 0.0, started_at: 0.0, tokens_today: None, cost_usd: None, tokens_total: None, model: None, agents_running: 0, context_pct: None, is_our_chat: true,
            saved_model: None, saved_effort: None, credit: false, saved_billing: None, add_dirs: vec![], branch: None, board_step: step, board_gone: false, recap: None }
    }
    fn tok(out: u64) -> crate::history::Tokens { crate::history::Tokens { input: 1, output: out, cache_read: 0, cache_write: 0, requests: 1 } }

    #[test]
    fn tokens_per_step_and_area() {
        use std::collections::HashMap;
        let ps = vec![super::Project { name: "P".into(), path: "D:/p".into() }];
        // "f" was cleared off the board: it no longer counts for step 7.
        let sessions = vec![view("a", r"D:\p", Some(7)), view("b", "D:/p", Some(7)), view("c", "D:/p", None), view("d", "E:/other", Some(7)), view("e", "D:/p", Some(8)), super::SessionView { board_gone: true, ..view("f", "D:/p", Some(7)) }];
        let per: HashMap<String, crate::history::Tokens> = [("a", 10), ("b", 5), ("c", 100), ("d", 999), ("f", 50)].iter().map(|(k, v)| (k.to_string(), tok(*v))).collect();
        let topics: HashMap<String, String> = [("a", "Dev/Board"), ("c", "Dev"), ("d", "Dev")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let t = super::token_totals(&sessions, &ps, &topics, &per);
        let steps = &t.by_step["D:/p"];
        assert_eq!(steps[&7].output, 15, "two chats of step 7 add up; a chat outside every project and a chat with no totals add nothing");
        assert_eq!(steps[&7].requests, 2);
        assert!(!steps.contains_key(&8), "no saved totals for e");
        let areas = &t.by_area["D:/p"];
        assert_eq!(areas["Dev/Board"].output, 10);
        assert_eq!(areas["Dev"].output, 110, "a chat counts in its area and every parent above it");
        assert!(!t.by_step.contains_key("E:/other") && !t.by_area.contains_key("E:/other"));
    }

    #[test]
    fn a_ticked_step_shows_what_was_not_verified() {
        use {crate::board::{parse, Task, TaskState as T}, std::{collections::HashMap, sync::Arc}};
        let shown = |heads: [char; 2], chat: Option<&str>, meta: serde_json::Value| {
            let b = parse(&format!("# Board: X\n\n## [{}] 1. A\nx\n\n## [{}] 2. B\ny\n", heads[0], heads[1]));
            let tasks = HashMap::from([(1, Task { state: T::Done, session: chat.map(String::from) })]);
            super::state::unverified_steps(&HashMap::from([("D:/p".to_string(), Arc::new(b))]), &HashMap::from([("D:/p".to_string(), tasks)]), &meta).remove("D:/p").and_then(|m| m.get(&1).cloned())
        };
        // Only the board file and the chat-meta file go in, so it is the same after a restart.
        let meta = || serde_json::json!({ "old": { "boardStep": 1, "unverified": "the click" }, "new": { "boardStep": 1 }, "blank": { "unverified": " " }, "cleared": { "unverified": null } });
        assert_eq!(shown(['x', ' '], Some("old"), meta()).as_deref(), Some("the click"));
        assert_eq!(shown([' ', 'x'], Some("old"), meta()), None, "put back to do");
        assert_eq!(shown(['~', 'x'], Some("old"), meta()), None, "being worked on again");
        for chat in [Some("new"), Some("blank"), Some("cleared"), Some("unknown"), None] { assert_eq!(shown(['x', ' '], chat, meta()), None, "{chat:?}"); }
    }

    #[test]
    fn changes_out_of_scope_follows_the_step_files() {
        let touched = vec!["src/a.rs".to_string(), "src/b.rs".to_string(), "docs/x.md".to_string()];
        assert!(super::chat_changes(touched.clone(), None).out_of_scope.is_empty(), "no step or unreadable line: nothing to judge");
        let c = super::chat_changes(touched.clone(), Some(&["src/a.rs".to_string(), "docs/".to_string()]));
        assert_eq!(c.out_of_scope, vec!["src/b.rs".to_string()]);
        assert_eq!(c.touched, touched);
        assert_eq!(super::chat_changes(touched.clone(), Some(&[])).out_of_scope, touched, "Files: none = everything is out of scope");
    }

    /// The console, code and changes ticks read a transcript a piece at a time: fed at any byte split (mid-line too), they end up
    /// where one parse of the whole file does; a shrunk file or another root starts over; a first look starts at a line inside the tail.
    #[test]
    fn panels_read_a_growing_transcript_incrementally() {
        use serde_json::json;
        use std::fs;
        type P = (crate::console::Parser, crate::code::Parser, Vec<String>);
        let feed = |st: &mut super::TailState<P>, path: &std::path::Path, root: &str, max: u64| {
            st.update(path, root, max, |p: &mut P, text| { p.0.feed_jsonl(text, 5); p.1.feed_jsonl(text); crate::changes::add_touched_jsonl(&mut p.2, text, root); });
            st.p.0.trim(crate::console::KEEP_FINISHED); st.p.1.trim();
        };
        let tu = |id: &str, name: &str, inp: serde_json::Value| json!({"type":"assistant","timestamp":"2026-12-16T10:00:00Z","message":{"id":format!("m{id}"),"content":[{"type":"tool_use","id":id,"name":name,"input":inp}]}}).to_string();
        let tr = |id: &str, text: &str, sr: serde_json::Value| json!({"type":"user","timestamp":"2026-12-16T10:00:01Z","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":text}]},"toolUseResult":sr}).to_string();
        let mut lines = vec![
            tu("L", "Bash", json!({"command":"cargo build","description":"long one"})),
            tu("e1", "Edit", json!({"file_path":"D:\\Proj\\src\\x.rs","old_string":"a","new_string":"b"})),
            tr("e1", "ok", json!({"structuredPatch":[{"oldStart":3,"newStart":3,"lines":["-a","+b"]}]})),
            tu("b", "Bash", json!({"command":"srv","run_in_background":true})),
            tr("b", "Command running in background with ID: bt1. Output is being written to: C:\\nope\\bt1.output", json!({"backgroundTaskId":"bt1","stdout":""})),
        ];
        // More finished commands than the console keeps, so it trims while the long one is still open.
        // M and b2 start mid-way and end after the trims: their results must still land on them (lookups follow the trim).
        for i in 0..crate::console::KEEP_FINISHED + 6 {
            if i == 20 { lines.push(tu("M", "Bash", json!({"command":"cargo test"}))); lines.push(tu("b2", "Bash", json!({"command":"srv2","run_in_background":true}))); lines.push(tr("b2", "Command running in background with ID: bt2. Output is being written to: C:\\nope\\bt2.output", json!({"backgroundTaskId":"bt2","stdout":""}))); }
            lines.push(tu(&format!("c{i}"), "PowerShell", json!({"command":format!("rm out{i}.txt")}))); lines.push(tr(&format!("c{i}"), &format!("done {i}"), json!({"stdout":format!("done {i}"),"stderr":""})));
        }
        lines.push(tu("s1", "TaskStop", json!({"task_id":"bt1"})));
        lines.push(tr("s1", "stopped", json!({})));
        lines.push(tu("s2", "TaskStop", json!({"task_id":"bt2"})));
        lines.push(tr("s2", "stopped", json!({})));
        lines.push(tr("L", "Finished", json!({"stdout":"Finished","stderr":""})));
        lines.push(tr("M", "Mdone", json!({"stdout":"Mdone","stderr":""})));
        lines.push(tu("w1", "Write", json!({"file_path":"D:\\Proj\\new.rs","content":"fn main() {}\n"})));
        lines.push(tr("w1", "ok", json!({"type":"create"})));
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let whole = |t: &str, root: &str| {
            let mut c = crate::console::parse_jsonl(t, 5); crate::console::keep_recent(&mut c, crate::console::KEEP_FINISHED);
            let v: Vec<serde_json::Value> = t.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
            (c, crate::code::parse_jsonl(t), crate::changes::touched(&v, root))
        };
        let got = |st: &super::TailState<P>| ((*st.p.0.entries).clone(), (*st.p.1.edits).clone(), st.p.2.clone());
        let path = std::env::temp_dir().join(format!("catz-panels-incr-{}.jsonl", std::process::id()));
        fs::write(&path, "").unwrap();
        let mut st = super::TailState::<P>::default();
        let (mut at, mut step) = (0, 1);
        while at < text.len() {
            let end = (at + step).min(text.len());
            let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
            use std::io::Write;
            f.write_all(&text.as_bytes()[at..end]).unwrap();
            drop(f);
            feed(&mut st, &path, "D:\\Proj", 1 << 20);
            (at, step) = (end, step % 97 + 13);
        }
        let want = whole(&text, "D:\\Proj");
        assert_eq!(got(&st), want);
        let m = st.p.0.entries.iter().find(|e| e.tool_id == "M").unwrap();
        assert_eq!((m.state, m.output_tail.as_str()), (crate::console::State::Exited(0), "Mdone"), "a result after a trim lands on its own entry");
        assert_eq!(st.p.0.entries.iter().find(|e| e.tool_id == "b2").unwrap().state, crate::console::State::Killed, "a TaskStop after a trim finds its task");
        assert!(!st.p.0.entries.iter().any(|e| e.tool_id == "L" || e.output_tail == "Finished"), "L ended last but was oldest: dropped, its result on no other entry");
        assert_eq!(st.p.1.edits.len(), 2);
        assert!(st.p.2.contains(&"src/x.rs".to_string()) && st.p.2.contains(&"new.rs".to_string()) && st.p.2.contains(&"out3.txt".to_string()), "{:?}", st.p.2);
        // Nothing new: nothing is copied (the Arc is still the one handed out).
        let before = st.p.1.edits.clone();
        feed(&mut st, &path, "D:\\Proj", 1 << 20);
        assert!(std::sync::Arc::ptr_eq(&before, &st.p.1.edits));
        // Another root names the paths again from the start.
        feed(&mut st, &path, "D:\\", 1 << 20);
        assert!(st.p.2.contains(&"proj/src/x.rs".to_string()), "{:?}", st.p.2);
        // The file shrank (rewritten): read again from the start.
        let short: String = lines[..3].iter().map(|l| format!("{l}\n")).collect();
        fs::write(&path, &short).unwrap();
        feed(&mut st, &path, "D:\\", 1 << 20);
        assert_eq!(got(&st), whole(&short, "D:\\"));
        // A first look at a big file starts at the first whole line of its tail.
        fs::write(&path, &text).unwrap();
        let mut st = super::TailState::<P>::default();
        let max = (text.len() - text.find(&lines[lines.len() - 4]).unwrap() + 5) as u64;
        feed(&mut st, &path, "D:\\Proj", max);
        let tail: String = lines[lines.len() - 3..].iter().map(|l| format!("{l}\n")).collect();
        assert_eq!(got(&st), whole(&tail, "D:\\Proj"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn worktree_chat_changes_are_relative_to_its_worktree() {
        use serde_json::json;
        let (project, cwd) =("D:\\Proj", "D:\\Proj\\.worktrees\\board-7");
        let lines = vec![json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"x","name":"Edit","input":{"file_path":"D:\\Proj\\.worktrees\\board-7\\src\\x.rs"}}]}})];
        let root = |step| if super::chat_worktree(project, cwd, step).is_some() { cwd } else { project };
        let c = super::chat_changes(crate::changes::touched(&lines, root(Some(7))), Some(&["src/x.rs".to_string()]));
        assert_eq!(c.touched, vec!["src/x.rs".to_string()], "listed as the step names it, not under .worktrees/");
        assert!(c.out_of_scope.is_empty(), "{:?}", c.out_of_scope);
        assert_eq!(super::chat_worktree(project, "d:/proj/.worktrees/board-7/", Some(7)), Some(7), "slashes and case don't matter");
        assert_eq!(super::chat_worktree(project, project, Some(7)), None, "a step's chat in the project folder");
        assert_eq!(super::chat_worktree(project, cwd, None), None, "not a board chat");
        assert_eq!(super::chat_worktree(project, cwd, Some(8)), None, "another step's folder");
    }

    #[test]
    fn a_worktree_goes_only_when_the_board_is_done_with_it() {
        use crate::board::{parse, CheckPhase as P, StepCheck};
        let mk = |phase| StepCheck { phase, attempt: crate::gate::Attempt::new(None, None), retries: 0, command: String::new(), result: None, at: 0.0 };
        let b = parse("# Board: t\n\n## [x] 1. a\nWorktree: yes\n\n## [~] 2. b\nWorktree: yes\n\n## [x] 3. c\n");
        let (dir, ok) = ("D:\\Proj\\.worktrees\\board-1", super::worktree_done_with);
        assert!(ok(b.step(1), Some(&mk(P::Passed)), dir, &[]), "done, merged, no chat left in it");
        assert!(ok(b.step(1), Some(&mk(P::Passed)), dir, &["D:\\Proj", "D:\\Proj\\.worktrees\\board-12"]), "chats elsewhere don't hold it");
        assert!(!ok(b.step(1), Some(&mk(P::Passed)), dir, &["d:/proj/.worktrees/board-1/"]), "another chat of the step (a retry, a fix) is still listed there");
        assert!(!ok(b.step(1), Some(&mk(P::Passed)), dir, &["D:\\Proj\\.worktrees\\board-1\\src"]), "...or in a folder of it");
        assert!(!ok(b.step(1), None, dir, &[]), "ticked off by hand: the board never merged it");
        assert!(!ok(b.step(1), Some(&mk(P::Running)), dir, &[]), "its check is running again");
        assert!(!ok(b.step(1), Some(&mk(P::Paused("merging board/1 failed".into()))), dir, &[]), "the merge didn't go through");
        assert!(!ok(b.step(2), Some(&mk(P::Passed)), dir, &[]), "not ticked off yet");
        assert!(!ok(b.step(3), Some(&mk(P::Passed)), dir, &[]), "not a worktree step");
        assert!(!ok(None, Some(&mk(P::Passed)), dir, &[]), "the step is off the board");
    }
}
