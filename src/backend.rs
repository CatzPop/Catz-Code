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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// `Failed` = the turn stopped early (usage limit hit or another Claude Code error): idle, but not finished.
pub enum Level { You, Ready, Busy, Done, Failed }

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
    pub last_activity: Option<String>,
    pub last_ts: f64,
    pub started_at: f64,
    pub tokens_today: Option<(u64, u64)>,
    /// Output + input + cache writes over the whole session.
    pub tokens_total: Option<u64>,
    pub model: Option<String>,
    pub agents_running: usize,
    pub context_pct: Option<f64>,
    pub is_our_chat: bool,
    /// Model picked for this chat in the dashboard (alias, "" = default); None = never picked.
    pub saved_model: Option<String>,
    pub saved_effort: Option<String>,
    /// Extra folders the chat can use besides `cwd`.
    pub add_dirs: Vec<String>,
    /// Git branch checked out in `cwd` (None = not a git repo).
    pub branch: Option<String>,
    /// Dev board step this chat was started for (chat-meta `boardStep`).
    pub board_step: Option<u32>,
    /// Its step was cleared or deleted off the board (chat-meta `boardGone`): it no longer counts as that step's chat,
    /// so a new step that reuses the number starts clean. `board_step` stays for its worktree.
    pub board_gone: bool,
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
    /// What each board step is doing (its status + the chat started for it): project path -> step id.
    pub board_tasks: HashMap<String, HashMap<u32, crate::board::Task>>,
    pub board_auto: BoardAuto,
    /// Claude Code agents (`board::agents`) a chat can run as, for each project with a board.
    pub agents: HashMap<String, Vec<String>>,
    /// Chat-to-chat links with the message budget left (`links.rs`).
    pub links: Vec<LinkView>,
    /// Shell commands each chat ran, by session id (`console.rs`; newest last, recent chats only).
    pub console: Arc<HashMap<String, Vec<crate::console::Entry>>>,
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
    /// Saved token totals (`history.rs`) per board step and per area.
    pub tokens: Arc<TokenTotals>,
    /// Picture jobs and the gallery of results (`images_view.rs`, jobs run by `Backend::image_run`).
    pub images: Arc<crate::images_view::Data>,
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

/// The board automation, as the UI shows it (see `board::auto_step`).
#[derive(Clone, Debug, Default)]
pub struct BoardAuto {
    /// Projects whose board has auto-advance on.
    pub on: HashSet<String>,
    /// A plan limit is at 90%+ and "Start now anyway" wasn't pressed: nothing new starts.
    pub pause: Option<crate::board::Pause>,
    /// Steps that start by themselves when the pause ends: project path -> step ids.
    pub held: HashMap<String, Vec<u32>>,
    /// Limit-stopped steps that continue by themselves, and about when (ms): project path -> step id.
    pub resume_at: HashMap<String, HashMap<u32, f64>>,
    /// Each step's check: where it stands, the attempt (effort / model / fix rounds) and the last result. Project path -> step id.
    pub checks: HashMap<String, HashMap<u32, crate::board::StepCheck>>,
}

/// What the gate hands to the job worker after a look at a board.
enum GateWork {
    /// Run this step's check, then decide.
    Check { project: String, id: u32, command: String },
    /// Carry out what `gate::decide` said.
    Act { project: String, id: u32, action: crate::gate::Action },
}

#[derive(Clone, Debug)]
pub struct ChatView {
    pub alive: bool,
    pub busy: bool,
    pub draft: String,
    pub pending: Vec<Pending>,
    pub error: Option<String>,
    pub permission_mode: String,
    pub queued: usize,
    /// Model the running process uses (alias or full id), as last reported.
    pub model: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct FeedView {
    pub session_id: String,
    pub feed: Vec<FeedItem>,
    pub chat: Option<ChatView>,
    pub model: Option<String>,
    pub subagents: Vec<Subagent>,
    pub stats: crate::transcript::Stats,
    pub version: u64,
}

/// A dashboard chat's live state, for the phone page.
pub struct PhoneChat { pub alive: bool, pub busy: bool, pub pending: Vec<Pending>, pub queued: usize, pub mode: String, pub error: Option<String> }

#[derive(Clone, Debug)]
pub struct Toast { pub text: String, pub error: bool, pub at: Instant }

/// Something the user may want to hear about (a session finished or needs them).
#[derive(Clone, Debug)]
pub struct Notice { pub session_id: String, pub level: Level }

type Job = Box<dyn FnOnce(&Backend) + Send>;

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
    pub feed: RwLock<Arc<FeedView>>,
    pub toasts: Mutex<Vec<Toast>>,
    pub notices: Mutex<Vec<Notice>>,
    selected: Mutex<Option<String>>,
    pub chats: Chats,
    transcripts: Mutex<Transcripts>,
    usage: Mutex<UsageScanner>,
    usage_last: Mutex<crate::usage::UsageSummary>, // last summary; build_state shows it while a scan holds `usage`
    history: Mutex<Arc<crate::history::TokenHistory>>,
    /// Saved token totals per chat (`History::per_session`), refreshed with `history`.
    history_sessions: Mutex<Arc<HashMap<String, crate::history::Tokens>>>,
    bg_list: Mutex<Vec<Value>>,
    closed: Mutex<(Instant, Vec<Value>)>,
    titles: Mutex<Titles>,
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
    pub repaint: Arc<dyn Fn() + Send + Sync>,
    last_levels: Mutex<HashMap<String, Level>>,
    live_ids: Mutex<HashSet<String>>,
    pub quitting: AtomicBool,
    /// Set by the UI; when hidden in the tray we poll less often.
    pub visible: AtomicBool,
    /// When the phone page last asked for something (ms); while recent, poll at the visible rate even if hidden.
    pub phone_seen: AtomicU64,
    /// Old id -> new id for chats whose session id changed, so a phone still showing the old id follows along.
    pub phone_remap: Mutex<HashMap<String, String>>,
    state_sig: Mutex<u64>,
    boards: Mutex<crate::board::Cache>,
    /// Boards with auto-advance on: project path -> the (mode, model) their chats start with. Saved in `board-auto.json`.
    board_auto: Mutex<HashMap<String, (Option<String>, Option<String>)>>,
    /// What the automation remembers per board. In memory only: a restart starts nothing unasked.
    board_mem: Mutex<HashMap<String, crate::board::AutoMem>>,
    /// "Start now anyway": the limit pause is ignored until this time (ms).
    board_override: AtomicU64,
    /// Agent picked on the dev board for a step, over the one its `Agent:` line suggests ("" = no agent). Memory only.
    board_agent: Mutex<HashMap<(String, u32), String>>,
    feed_key: Mutex<String>,
    links: Mutex<crate::links::Links>,
    /// (chat, peer) pairs whose chat was already told how to reach the peer. Memory only: after a restart it is told once more.
    link_told: Mutex<HashSet<(String, String)>>,
    topics: Mutex<Arc<crate::topics::Topics>>,
    plans: Mutex<Arc<crate::plan::Plans>>,
    /// Console entries per chat, refreshed by their own thread; (hash of what changed, entries).
    console_out: Mutex<(u64, Arc<HashMap<String, Vec<crate::console::Entry>>>)>,
    /// Parsed transcript tail per chat, reused while the file is unchanged: (len, mtime) -> entries.
    console_parsed: Mutex<HashMap<String, ((u64, u64), Vec<crate::console::Entry>)>>,
    /// Touched files per chat, refreshed by their own thread; (hash of what changed, changes).
    changes_out: Mutex<(u64, Arc<HashMap<String, ChatChanges>>)>,
    /// Touched paths per chat, reused while its transcript is unchanged: (len, mtime, project) -> paths.
    changes_parsed: Mutex<HashMap<String, ((u64, u64, String), Vec<String>)>>,
    /// The `git diff` asked for with `request_diff`: (chat id, text; None while git runs).
    pub chat_diff: Mutex<Option<(String, Option<String>)>>,
    /// Chats kept until deleted (`kept-chats.json`).
    kept: Mutex<KeptChats>,
    /// Picture jobs (ComfyUI) and the gallery; see the "Images" section.
    images: Mutex<ImgState>,
    me: std::sync::Weak<Backend>,
}

// ---------- persisted small files ----------
fn projects_file() -> PathBuf { data_dir().join("projects.json") }
fn chat_meta_file() -> PathBuf { data_dir().join("chat-meta.json") }
fn board_auto_file() -> PathBuf { data_dir().join("board-auto.json") }
fn board_checks_file() -> PathBuf { data_dir().join("board-checks.json") }
fn links_file() -> PathBuf { data_dir().join("links.json") }
fn topics_file() -> PathBuf { data_dir().join("topics.json") }
fn plans_file() -> PathBuf { data_dir().join("plans.json") }
// ---------- Images: ComfyUI jobs and the gallery (`comfy.rs` talks to the server, `images_view.rs` draws) ----------
fn images_file() -> PathBuf { data_dir().join("images.json") }
fn image_thumb_file(id: u64) -> PathBuf { data_dir().join("image-thumbs").join(format!("{id}.jpg")) }
/// Results kept in the gallery (the files on the share are never deleted).
const IMG_KEEP: usize = 60;
const IMG_THUMB: u32 = 480;
/// One job may take this long (cold model load + queue) before it is reported as failed.
const IMG_LIMIT: Duration = Duration::from_secs(900);

/// One gallery entry in `images.json`; the thumbnail lives in `image-thumbs/<id>.jpg`.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct ImgSaved { id: u64, prompt: String, seed: u64, #[serde(default)] denoise: Option<f32>, #[serde(default)] reference: Option<String>, w: u32, h: u32, secs: f32, path: String }

struct ImgReq { id: u64, prompt: String, size: crate::images_view::Size, denoise: Option<f32>, reference: Option<crate::images_view::RefPick> }

#[derive(Default)]
struct ImgState {
    jobs: Vec<crate::images_view::Job>,
    gallery: Vec<crate::images_view::Item>,
    queue: std::collections::VecDeque<ImgReq>,
    /// A worker thread is going through `queue` (one job at a time: the GPU has 8 GB).
    running: bool,
    next_id: u64,
    ver: u64,
    /// What `Snapshot.images` shows; rebuilt by `images_update`.
    out: Arc<crate::images_view::Data>,
}

fn image_to_color(img: &image::DynamicImage) -> eframe::egui::ColorImage {
    let t = img.thumbnail(IMG_THUMB, IMG_THUMB).to_rgba8();
    eframe::egui::ColorImage::from_rgba_unmultiplied([t.width() as usize, t.height() as usize], t.as_raw())
}

/// A thumbnail as JPEG (small, loads fast); the gallery list does not depend on the server or the share being up.
fn image_save_thumb(id: u64, img: &image::DynamicImage) {
    let t = img.thumbnail(IMG_THUMB, IMG_THUMB).to_rgb8();
    let mut out = Vec::new();
    if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut std::io::Cursor::new(&mut out), 85).encode_image(&t).is_err() { return; }
    let f = image_thumb_file(id);
    if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); }
    let _ = write_atomic(&f, &out);
}

/// ComfyUI's error text is a JSON dump: say it in words when it is a known cause, else keep the start of it.
fn image_error_text(e: &str) -> String {
    let l = e.to_ascii_lowercase();
    if l.contains("out of memory") || l.contains("outofmemory") { return "The graphics card ran out of memory. Try a smaller size or a smaller reference picture, then run it again.".into(); }
    if l.contains("can't reach") || l.contains("can't find") { return format!("{e}. Is ComfyUI running?"); }
    if e.chars().count() > 400 { format!("{}…", e.chars().take(400).collect::<String>()) } else { e.to_string() }
}

impl Backend {
    /// Change the picture state, publish it to `Snapshot.images` and wake the UI.
    fn images_update<R>(&self, f: impl FnOnce(&mut ImgState) -> R) -> R {
        let r = {
            let mut s = self.images.lock().unwrap();
            let r = f(&mut s);
            s.ver += 1;
            s.out = Arc::new(crate::images_view::Data { jobs: s.jobs.clone(), gallery: s.gallery.clone(), ver: s.ver });
            r
        };
        self.poke();
        (self.repaint)();
        r
    }

    /// Read `images.json` and the saved thumbnails once at start (a `--shot` copy only reads).
    fn images_load(&self) {
        let saved: Vec<ImgSaved> = read_json(&images_file()).and_then(|v| serde_json::from_value(v["gallery"].clone()).ok()).unwrap_or_default();
        let passive = PASSIVE.load(Ordering::Relaxed);
        let items: Vec<crate::images_view::Item> = saved.into_iter().map(|e| {
            let from_file = fs::read(image_thumb_file(e.id)).ok().and_then(|b| image::load_from_memory(&b).ok());
            let img = from_file.or_else(|| {
                // No thumbnail yet: make it from the result file on the share (not in a `--shot` copy).
                if passive { return None; }
                let img = image::open(&e.path).ok()?;
                image_save_thumb(e.id, &img);
                Some(img)
            });
            let preview = img.map(|i| image_to_color(&i)).unwrap_or_else(|| eframe::egui::ColorImage::filled([2, 2], eframe::egui::Color32::from_gray(40)));
            crate::images_view::Item { id: e.id, prompt: e.prompt, seed: e.seed, denoise: e.denoise, reference: e.reference, size: (e.w, e.h), secs: e.secs, path: e.path, preview: Arc::new(preview) }
        }).collect();
        self.images_update(|s| {
            s.next_id = s.next_id.max(items.iter().map(|i| i.id + 1).max().unwrap_or(0));
            s.gallery.extend(items);
            s.gallery.truncate(IMG_KEEP);
        });
    }

    fn images_save(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let list: Vec<ImgSaved> = self.images.lock().unwrap().gallery.iter().map(|i| ImgSaved { id: i.id, prompt: i.prompt.clone(), seed: i.seed, denoise: i.denoise, reference: i.reference.clone(), w: i.size.0, h: i.size.1, secs: i.secs, path: i.path.clone() }).collect();
        if let Ok(s) = serde_json::to_string_pretty(&json!({ "gallery": list })) { let _ = write_atomic(&images_file(), s.as_bytes()); }
    }

    /// Queue a picture job (the Images panel's Run). With a reference picture it is an edit at `denoise`, else text to image.
    /// Jobs run one at a time on a worker thread; an error shows in the job's row and nothing is retried.
    pub fn image_run(&self, prompt: String, size: crate::images_view::Size, denoise: Option<f32>, reference: Option<crate::images_view::RefPick>) {
        if PASSIVE.load(Ordering::Relaxed) { return self.toast("Making pictures is off in a no-tokens run", true); }
        let start = self.images_update(|s| {
            s.jobs.retain(|j| !matches!(j.state, crate::images_view::JobState::Failed(_))); // last time's errors were read by now
            let id = s.next_id; s.next_id += 1;
            s.jobs.push(crate::images_view::Job { id, prompt: prompt.clone(), state: crate::images_view::JobState::Queued, started_ms: now_ms(), progress: None, note: String::new() });
            s.queue.push_back(ImgReq { id, prompt, size, denoise, reference });
            !std::mem::replace(&mut s.running, true)
        });
        if !start { return; }
        let me = self.me.clone();
        std::thread::spawn(move || loop {
            let Some(b) = me.upgrade() else { return };
            if !b.image_next() { return; }
        });
    }

    /// Run the next queued job; false when there is none (the worker then ends) or the app is quitting.
    fn image_next(&self) -> bool {
        use crate::images_view::JobState;
        let req = self.images_update(|s| {
            let r = s.queue.pop_front();
            if r.is_none() { s.running = false; }
            r
        });
        let Some(req) = req else { return false };
        if self.quitting.load(Ordering::Relaxed) { self.images_update(|s| { s.queue.clear(); s.running = false; }); return false; }
        let id = req.id;
        self.images_update(|s| if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) { j.state = JobState::Running; j.started_ms = now_ms(); });
        match self.image_work(&req) {
            Ok(item) => {
                self.images_update(|s| {
                    s.jobs.retain(|j| j.id != id);
                    s.gallery.insert(0, item);
                    for old in s.gallery.drain(IMG_KEEP.min(s.gallery.len())..) { let _ = fs::remove_file(image_thumb_file(old.id)); }
                });
                self.images_save();
            }
            Err(e) => {
                let e = image_error_text(&e);
                self.images_update(|s| if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) { j.state = JobState::Failed(e); });
            }
        }
        true
    }

    fn image_work(&self, req: &ImgReq) -> Result<crate::images_view::Item, String> {
        let id = req.id;
        image_job(req, |note| self.images_update(|s| if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) { j.note = note; }), || !self.quitting.load(Ordering::Relaxed))
    }
}

/// One job start to finish on the server (blocks; worker thread only). The picture comes back over HTTP so the share doesn't have to be mounted.
/// `note` shows a line in the job row; `keep_going` false cancels.
fn image_job(req: &ImgReq, note: impl Fn(String), keep_going: impl Fn() -> bool) -> Result<crate::images_view::Item, String> {
    use crate::images_view::Size as VSize;
    let base = crate::comfy::base_url();
    let t0 = Instant::now();
    // Also the quick "is it there" check: a dead server fails here in a few seconds instead of after the queue call.
    let ahead = crate::comfy::queue_len(&base)?;
    if ahead > 0 { note(format!("{ahead} ahead on the server")); }
    let keep = |_: Duration| keep_going();
    let (seed, refs) = match &req.reference {
        Some(r) => {
            let p = r.path.as_deref().ok_or("The reference picture has no file to send")?;
            crate::comfy::edit(&base, &req.prompt, std::path::Path::new(p), req.denoise.map_or(crate::comfy::DEFAULT_DENOISE, f64::from), None, "app/edit", IMG_LIMIT, keep)?
        }
        None => {
            let size = match req.size { VSize::Square => crate::comfy::Size::Square, VSize::Wide => crate::comfy::Size::Wide, VSize::Tall => crate::comfy::Size::Tall };
            crate::comfy::generate(&base, &req.prompt, size, None, "app/gen", IMG_LIMIT, keep)?
        }
    };
    let im = refs.first().ok_or("ComfyUI finished without a picture")?;
    let bytes = crate::comfy::fetch_image(&base, im)?;
    let img = image::load_from_memory(&bytes).map_err(|e| format!("The result isn't a picture I can read ({e})"))?;
    image_save_thumb(req.id, &img);
    let reference = req.reference.as_ref().map(|r| r.path.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map_or_else(|| r.name.clone(), |n| n.to_string_lossy().into_owned()));
    Ok(crate::images_view::Item {
        id: req.id, prompt: req.prompt.clone(), seed, denoise: req.reference.is_some().then_some(req.denoise).flatten(), reference,
        size: (img.width(), img.height()), secs: t0.elapsed().as_secs_f32(), path: im.share_path(), preview: Arc::new(image_to_color(&img)),
    })
}

fn kept_file() -> PathBuf { data_dir().join("kept-chats.json") }

/// Chats stay listed until the user deletes them: every chat once shown is `kept` (it skips the 2-day / 30-day "too old" cuts);
/// a deleted one is hidden until it gets new activity after the delete (`deleted` = id -> delete time, ms). Transcripts are never touched.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct KeptChats { #[serde(default)] pub kept: HashSet<String>, #[serde(default)] pub deleted: HashMap<String, f64> }
impl KeptChats {
    fn load(file: &std::path::Path) -> Self {
        let Ok(s) = fs::read_to_string(file) else { return Self::default() };
        match serde_json::from_str(s.trim_start_matches('\u{feff}')) {
            Ok(k) => k,
            Err(_) => { let _ = fs::rename(file, file.with_extension(format!("bad-{}.json", now_ms() as u64))); Self::default() } // never overwrite what we couldn't read
        }
    }
    /// Hide a deleted chat? It comes back (and the mark is dropped) once it works / needs you again or has activity after the delete.
    pub fn hides(&mut self, id: &str, active: bool, last_ts: f64) -> bool {
        let Some(&at) = self.deleted.get(id) else { return false };
        if active || last_ts > at + 2000.0 { self.deleted.remove(id); return false; }
        true
    }
}

fn load_board_auto() -> HashMap<String, (Option<String>, Option<String>)> {
    let v = read_json(&board_auto_file()).unwrap_or(json!({}));
    v["boards"].as_object().into_iter().flatten().map(|(k, x)| (k.clone(), (vstr(x, "mode").map(String::from), vstr(x, "model").map(String::from)))).collect()
}
// ---------- board-auto.json "queue": starts held for the limit and the continue times of limit-stopped chats, so a restart keeps them ----------
fn queue_to_json(held: &[crate::board::Held], resume: &[(u32, crate::board::Resume)]) -> Value {
    json!({
        "held": held.iter().map(|h| json!({ "id": h.id, "auto": h.auto, "mode": h.mode, "model": h.model, "at": h.at })).collect::<Vec<_>>(),
        "resume": resume.iter().map(|(id, r)| json!({ "id": id, "session": r.session, "seen": r.seen, "at": r.at })).collect::<Vec<_>>(),
    })
}

fn queue_from_json(v: &Value) -> (Vec<crate::board::Held>, Vec<(u32, crate::board::Resume)>) {
    let held = v["held"].as_array().into_iter().flatten().filter_map(|h| Some(crate::board::Held {
        id: h["id"].as_u64()? as u32, auto: h["auto"].as_bool().unwrap_or(false), mode: vstr(h, "mode").map(String::from), model: vstr(h, "model").map(String::from), at: h["at"].as_f64(),
    })).collect();
    let resume = v["resume"].as_array().into_iter().flatten().filter_map(|r| {
        let at = r["at"].as_f64()?;
        Some((r["id"].as_u64()? as u32, crate::board::Resume { session: vstr(r, "session")?.to_string(), seen: r["seen"].as_f64().unwrap_or(at), at: Some(at), sent: false }))
    }).collect();
    (held, resume)
}

// ---------- board-checks.json: each step's check state, so a restart keeps the attempts and the last output ----------
fn check_to_json(c: &crate::board::StepCheck) -> Value {
    use crate::board::CheckPhase as P;
    use crate::gate::Outcome as O;
    let (phase, reason) = match &c.phase { P::Running => ("running", ""), P::Fixing => ("fixing", ""), P::Retrying => ("retrying", ""), P::Waiting => ("waiting", ""), P::Passed => ("passed", ""), P::Paused(r) => ("paused", r.as_str()) };
    let mut v = json!({ "phase": phase, "reason": reason, "effort": c.attempt.effort, "model": c.attempt.model, "fixes": c.attempt.fixes, "retries": c.retries, "command": c.command, "at": c.at });
    if let Some(r) = &c.result {
        let (o, code, msg) = match &r.outcome { O::Exited(n) => ("exited", *n, String::new()), O::TimedOut => ("timeout", 0, String::new()), O::NotStarted(m) => ("notstarted", 0, m.clone()) };
        // A passed check's output is of no use any more.
        v["result"] = json!({ "outcome": o, "code": code, "message": msg, "tail": if c.phase == crate::board::CheckPhase::Passed { "" } else { r.tail.as_str() }, "files": r.files });
    }
    v
}

fn check_from_json(v: &Value) -> Option<crate::board::StepCheck> {
    use crate::board::CheckPhase as P;
    use crate::gate::Outcome as O;
    let phase = match vstr(v, "phase")? {
        "fixing" => P::Fixing, "retrying" => P::Retrying, "passed" => P::Passed,
        "paused" => P::Paused(vstr(v, "reason").unwrap_or("").to_string()),
        // The check or the wait for the other chats was cut short by the restart.
        _ => P::Paused("the dashboard restarted while this was waiting".into()),
    };
    let result = v.get("result").filter(|r| r.is_object()).map(|r| crate::gate::CheckResult {
        outcome: match vstr(r, "outcome") { Some("timeout") => O::TimedOut, Some("notstarted") => O::NotStarted(vstr(r, "message").unwrap_or("").to_string()), _ => O::Exited(r["code"].as_i64().unwrap_or(-1) as i32) },
        tail: vstr(r, "tail").unwrap_or("").to_string(),
        files: r["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect(),
    });
    let s = |k: &str| vstr(v, k).filter(|x| !x.is_empty());
    Some(crate::board::StepCheck {
        phase, retries: v["retries"].as_u64().unwrap_or(0) as u32, command: vstr(v, "command").unwrap_or("").to_string(), result, at: v["at"].as_f64().unwrap_or(0.0),
        attempt: crate::gate::Attempt { effort: s("effort").map(Into::into), model: s("model").map(Into::into), fixes: v["fixes"].as_u64().unwrap_or(0) as u32 },
    })
}

/// The saved checks, one `AutoMem` per project that has any (the rest of an `AutoMem` is memory only).
fn load_board_mem() -> HashMap<String, crate::board::AutoMem> {
    let file = board_checks_file();
    let v = read_json(&file).unwrap_or_else(|| {
        // Never overwrite what couldn't be read: the next save would.
        if file.exists() && !PASSIVE.load(Ordering::Relaxed) { let _ = fs::rename(&file, file.with_extension(format!("bad-{}.json", now_ms() as u64))); }
        json!({})
    });
    let mut mem: HashMap<String, crate::board::AutoMem> = v["projects"].as_object().into_iter().flatten().filter_map(|(path, steps)| {
        let gates: HashMap<u32, crate::board::StepCheck> = steps.as_object()?.iter().filter_map(|(id, c)| Some((id.parse().ok()?, check_from_json(c)?))).collect();
        (!gates.is_empty()).then(|| (path.clone(), crate::board::AutoMem::with_gates(gates)))
    }).collect();
    // The queue (starts held for the limit, continue times) lives in board-auto.json next to the toggles.
    let auto = read_json(&board_auto_file()).unwrap_or(json!({}));
    for (path, q) in auto["queue"].as_object().into_iter().flatten() {
        let (held, resume) = queue_from_json(q);
        if !held.is_empty() || !resume.is_empty() { mem.entry(path.clone()).or_default().restore_queue(held, resume); }
    }
    mem
}

/// Where step `step`'s chat runs: its git worktree for a `Worktree: yes` step (made if it isn't there yet), else the project folder.
fn step_dir(project: &str, step: &crate::board::Step) -> Result<String, String> {
    if !step.worktree { return Ok(project.to_string()); }
    crate::worktree::create(std::path::Path::new(project), step.id).map(|p| p.to_string_lossy().into_owned())
}

/// Where step `id`'s check runs and its fixes go: the worktree of a `Worktree: yes` step that has one, else the project folder.
fn step_run_dir(project: &str, id: u32) -> String {
    let board = crate::board::parse(&fs::read_to_string(crate::board::path_for(project)).unwrap_or_default());
    let wt = crate::worktree::dir(std::path::Path::new(project), id);
    if board.step(id).is_some_and(|s| s.worktree) && wt.is_dir() { wt.to_string_lossy().into_owned() } else { project.to_string() }
}

/// What a step's chat is told about finishing: with a check the dashboard marks the step done once it passes, else the chat marks it.
fn done_clause(board: &crate::board::Board, id: u32) -> String {
    let rel = crate::board::REL_PATH;
    if board.step(id).is_some_and(|s| s.worktree) {
        let b = crate::worktree::branch_name(id);
        let check = board.check_for(id).map(|c| format!("runs `{c}` here, then ")).unwrap_or_default();
        return format!("This folder is a git worktree on branch {b}. When it's finished and verified, commit all of it on this branch (nothing may stay uncommitted) and stop: the dashboard {check}merges {b} into the main tree and marks the step done itself, so don't change its heading in {rel} (the last paragraph is for a step you can't finish).");
    }
    match board.check_for(id) {
        Some(cmd) => format!("When it's finished and verified, stop: the dashboard runs `{cmd}` itself and marks the step done when it passes, so don't change its heading in {rel} (the last paragraph is for a step you can't finish)."),
        None => format!("When it's finished and verified, change its heading in {rel} from `## [~] {id}.` to `## [x] {id}.`."),
    }
}

/// What the plan limits mean for the boards. A limit that just reset (stale) holds nothing.
fn limits_pause(l: &crate::usage::Limits) -> Option<crate::board::Pause> {
    let w = |x: &Option<crate::usage::Limit>| x.as_ref().filter(|l| !l.stale).map(|l| (l.pct, l.resets_at));
    crate::board::pause(w(&l.five_hour), w(&l.seven_day))
}
/// Set by `--shot`: a read-only instance that must not spend tokens (no AI titles, no Fable checks).
pub static PASSIVE: AtomicBool = AtomicBool::new(false);
/// Set only by `--phone-selftest live`: lets `phone_send` through while PASSIVE.
pub static PHONE_LIVE: AtomicBool = AtomicBool::new(false);
/// Set by `main` for the one real dashboard (single instance, not `--shot`/selftests/`--bench`): on start it finds the
/// chat hosts still running from before and reattaches them. Another copy must not: a new attach drops the old client.
pub static REATTACH: AtomicBool = AtomicBool::new(false);

fn titles_file() -> PathBuf { data_dir().join("titles.json") }

/// One-time import of titles left behind by the retired web dashboard (newer entry wins), then drop the file.
fn import_web_titles() {
    let src = data_dir().join("titles-web-import.json");
    let Some(web) = read_json(&src).filter(|v| v.is_object()) else { return };
    let mut mine = read_json(&titles_file()).filter(|v| v.is_object()).unwrap_or(json!({}));
    if let (Some(m), Some(w)) = (mine.as_object_mut(), web.as_object()) {
        for (k, v) in w {
            if v["at"].as_f64().unwrap_or(0.0) > m.get(k).map_or(0.0, |e| e["at"].as_f64().unwrap_or(0.0)) { m.insert(k.clone(), v.clone()); }
        }
    }
    write_json(&titles_file(), &mine);
    let _ = fs::remove_file(&src);
}

pub fn load_projects() -> Vec<Project> {
    let v = read_json(&projects_file()).unwrap_or(json!({}));
    let mut list: Vec<Project> = v["projects"].as_array().into_iter().flatten().filter_map(|p| Some(Project { name: vstr(p, "name")?.into(), path: vstr(p, "path")?.into() })).collect();
    if list.is_empty() && !projects_file().exists() {
        // Seed from folders Claude Code already knows.
        if let Some(cj) = read_json(&home().join(".claude.json")) {
            let mut seen = HashSet::new();
            for k in cj["projects"].as_object().into_iter().flat_map(|o| o.keys()) {
                let p = k.replace('/', "\\");
                let low = p.to_lowercase();
                if low.contains("appdata") || low.contains("scratch") || low.contains("temp") || p.len() <= 3 || !is_dir(&p) { continue; }
                if seen.insert(norm_path(&p)) { list.push(Project { name: basename(&p), path: p }); }
            }
            list.sort_by(|a, b| a.path.cmp(&b.path));
            save_projects(&list);
        }
    }
    list
}
fn save_projects(list: &[Project]) {
    write_json(&projects_file(), &json!({ "projects": list.iter().map(|p| json!({ "name": p.name, "path": p.path })).collect::<Vec<_>>() }));
}

fn is_mid_turn(c: &ChatRef) -> bool { let g = c.lock().unwrap(); g.busy || !g.pending.is_empty() || !g.queue.is_empty() }
fn meta_dirs(m: &Value) -> Vec<String> { m["addDirs"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() }
fn same_path(a: &str, b: &str) -> bool { let n = |s: &str| s.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase(); n(a) == n(b) }

pub fn chat_meta(id: &str) -> Value { chat_meta_all().get(id).cloned().unwrap_or(json!({})) }
/// The whole chat-meta file (400 KB+), parsed again only when its size or mtime changed (every state pass reads it).
fn chat_meta_all() -> Arc<Value> {
    static CACHE: Mutex<Option<((u64, std::time::SystemTime), Arc<Value>)>> = Mutex::new(None);
    let file = chat_meta_file();
    let stamp = fs::metadata(&file).ok().and_then(|m| m.modified().ok().map(|t| (m.len(), t)));
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some(st), Some((cs, v))) = (stamp, c.as_ref()) { if *cs == st { return v.clone(); } }
    // The stamp was taken before reading, so a write meanwhile shows as a newer stamp next time. An unreadable file is never cached.
    match read_json(&file) {
        Some(v) => { let v = Arc::new(v); *c = stamp.map(|st| (st, v.clone())); v }
        None => { *c = None; Arc::new(json!({})) }
    }
}
fn chat_meta_set(id: &str, update: Value) { chat_meta_set_many(&[id.to_string()], update) }

/// The same update on several chats, one write.
fn chat_meta_set_many(ids: &[String], update: Value) {
    if ids.is_empty() { return; }
    // Read-modify-write from several threads: serialize so no update is lost.
    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = (*chat_meta_all()).clone();
    if !all.is_object() { all = json!({}); }
    for id in ids {
        let entry = all.as_object_mut().unwrap().entry(id.clone()).or_insert(json!({}));
        if let (Some(e), Some(u)) = (entry.as_object_mut(), update.as_object()) { for (k, v) in u { e.insert(k.clone(), v.clone()); } }
    }
    write_json(&chat_meta_file(), &all);
}

/// Chats of `project` (in the project or their step's worktree) started for a step that's no longer on its board stop counting
/// as that step's chats, so a later step with the same number starts clean. Also catches boards cleared before this existed.
fn board_detach(b: &Backend, project: &str) {
    let Ok(raw) = std::fs::read_to_string(crate::board::path_for(project)) else { return };
    let board = crate::board::parse(&raw);
    if !board.errors.is_empty() { return; }
    let ids: Vec<String> = b.snapshot.read().unwrap().sessions.iter()
        .filter(|s| !s.board_gone && s.board_step.is_some_and(|id| board.step(id).is_none() && (same_path(&s.cwd, project) || same_path(&s.cwd, &crate::worktree::dir(std::path::Path::new(project), id).to_string_lossy()))))
        .map(|s| s.session_id.clone()).collect();
    chat_meta_set_many(&ids, json!({ "boardGone": true }));
}

// ---------- AI titles ----------
const TITLE_STEPS: [usize; 4] = [1, 3, 8, 20];
fn title_step(n: usize) -> usize { TITLE_STEPS.iter().rev().find(|&&x| n >= x).copied().unwrap_or(0) }

#[derive(Default)]
struct Titles { mine: Value, queue: Vec<(String, usize, String)>, busy: bool }

impl Titles {
    fn entry(&mut self, id: &str) -> Value { self.mine.get(id).cloned().unwrap_or(Value::Null) }
}

/// A turn that stopped because the plan's usage limit was hit (it can simply be continued after the reset).
fn is_limit_stop(kind: &str, text: &str) -> bool { kind == "rate_limit" || text.to_lowercase().contains("limit") }

/// A session as a board step's chat. `limit` = its last turn stopped on the usage limit.
fn board_chat_state(level: Level, limit: bool) -> crate::board::ChatState {
    use crate::board::ChatState as C;
    match level { Level::Busy => C::Busy, Level::You => C::NeedsYou, Level::Failed => if limit { C::LimitHit } else { C::Failed }, Level::Ready | Level::Done => C::Finished }
}

/// Badge text for a turn that stopped early: "Limit hit · resets 6:50am", or a short name for other errors.
fn stop_label(kind: &str, text: &str) -> String {
    if is_limit_stop(kind, text) {
        let resets = text.split("resets ").nth(1).map(|r| r.split('(').next().unwrap_or(r).trim()).filter(|r| !r.is_empty());
        return match resets { Some(r) => format!("Limit hit · resets {r}"), None => "Limit hit".into() };
    }
    match kind { "authentication_failed" => "Stopped · login needed".into(), _ => "Stopped · error".into() }
}

fn level_of(s: &Sess, sum: Option<&Summary>) -> (Level, String) {
    let status = s.status.as_str();
    if !s.live {
        let l = match status { "done" => "Finished", "closed" => "Closed", "stopped" => "Stopped", x => x };
        return (Level::Done, l.to_string());
    }
    let low = status.to_lowercase();
    if ["wait", "input", "permission", "block", "ask", "approv"].iter().any(|k| low.contains(k)) { return (Level::You, "Needs you".into()); }
    if status == "idle" { return (Level::Ready, "Done".into()); }
    if status == "busy" {
        if let Some(sum) = sum {
            let quiet = now_ms() - sum.mtime;
            if sum.pending_tool.is_some() && quiet > 120_000.0 { return (Level::Busy, format!("Working · tool running {}m", (quiet / 60000.0).round())); }
        }
        return (Level::Busy, "Working".into());
    }
    (Level::Busy, if status.is_empty() { "Working".into() } else { status.into() })
}

/// The project (its path as listed in `projects`) a folder belongs to: exact match, else the deepest project that contains it.
pub fn project_key(projects: &[Project], cwd: &str) -> Option<String> {
    let c = norm_path(cwd);
    projects.iter().filter(|p| { let n = norm_path(&p.path); !n.is_empty() && (c == n || c.starts_with(&format!("{n}\\"))) })
        .max_by_key(|p| norm_path(&p.path).len()).map(|p| p.path.clone())
}

/// What a chat did last, for one line: its newest shell command (running or not), else its last activity text.
pub fn last_action_line(console: Option<&[crate::console::Entry]>, activity: Option<&str>) -> Option<String> {
    if let Some(e) = console.and_then(|c| c.last()) {
        let first = e.command.lines().next().unwrap_or("").trim();
        let verb = match e.state { crate::console::State::Running => "Running", crate::console::State::Exited(_) => "Ran", crate::console::State::Failed(_) => "Failed", crate::console::State::Killed => "Stopped" };
        if !first.is_empty() { return Some(format!("{verb}: {}", clip(first, 90))); }
    }
    activity.filter(|a| !a.is_empty()).map(|a| clip(a, 120))
}

/// Cheap fingerprint of the console map, to see whether anything a viewer could notice changed.
pub fn console_sig(m: &HashMap<String, Vec<crate::console::Entry>>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut ids: Vec<&String> = m.keys().collect(); ids.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for id in ids { id.hash(&mut h); for e in &m[id] { (&e.tool_id, format!("{:?}", e.state), e.output_tail.len(), e.live).hash(&mut h); } }
    h.finish()
}

/// Topic changes a structure edit causes in chat-meta: (chat id, new path) for every chat of `project` whose stored topic moves.
pub fn remap_meta_topics(all_meta: &Value, project: &str, r: &crate::topics::Remap) -> Vec<(String, String)> {
    all_meta.as_object().into_iter().flatten().filter(|(_, m)| vstr(m, "topicProject") == Some(project))
        .filter_map(|(id, m)| { let old = vstr(m, "topic")?; let new = r.apply(old); (new != crate::topics::normalize(old)).then(|| (id.clone(), new)) }).collect()
}

/// Read the `links-inbox/` folder into the link queue (each file is deleted whether it was accepted or not).
/// Returns how many messages were queued and the refusals (sender, why).
#[cfg(test)]
pub fn drain_inbox(links: &mut crate::links::Links, dir: &std::path::Path, now: f64) -> (usize, Vec<(String, &'static str)>) {
    let files = read_inbox(dir);
    let r = enqueue_inbox(links, &files, now);
    for (f, _) in &files { let _ = fs::remove_file(f); }
    r
}

/// `--send` files waiting in the inbox, read without holding any lock.
fn read_inbox(dir: &std::path::Path) -> Vec<(PathBuf, Option<crate::links::Message>)> {
    crate::links::list_inbox(dir).into_iter().map(|f| { let m = crate::links::read_inbox_file(&f); (f, m) }).collect()
}

/// Queue what `read_inbox` found: (queued, refused (from, why)).
fn enqueue_inbox(links: &mut crate::links::Links, files: &[(PathBuf, Option<crate::links::Message>)], now: f64) -> (usize, Vec<(String, &'static str)>) {
    let (mut ok, mut refused) = (0, vec![]);
    for m in files.iter().filter_map(|(_, m)| m.as_ref()) {
        match links.enqueue(&m.from, &m.to, &m.text, now) { Ok(()) => ok += 1, Err(e) => refused.push((m.from.clone(), e.why())) }
    }
    (ok, refused)
}

/// The chat that "plan next part" talks to: the newest chat of the project filed under `area` that the dashboard may send to.
pub fn area_chat(snap: &Snapshot, project: &str, area: &str) -> Option<String> {
    snap.sessions.iter()
        .filter(|s| (s.is_our_chat || !s.live) && project_key(&snap.projects, &s.cwd).as_deref() == Some(project) && snap.chat_topics.get(&s.session_id).map(String::as_str).unwrap_or("") == area)
        .max_by(|a, b| a.last_ts.max(a.started_at).total_cmp(&b.last_ts.max(b.started_at))).map(|s| s.session_id.clone())
}

impl Backend {
    pub fn new(repaint: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        if !PASSIVE.load(Ordering::Relaxed) { import_web_titles(); }
        let (tx, rx) = channel();
        let (jtx, jrx) = channel::<Job>();
        let b = Arc::new_cyclic(|me| Backend {
            feed_key: Mutex::new(String::new()),
            me: me.clone(),
            snapshot: RwLock::new(Arc::new(Snapshot::default())),
            feed: RwLock::new(Arc::new(FeedView::default())),
            toasts: Mutex::new(vec![]),
            notices: Mutex::new(vec![]),
            selected: Mutex::new(None),
            chats: Chats::default(),
            transcripts: Mutex::new(Transcripts::default()),
            usage: Mutex::new(UsageScanner::default()),
            usage_last: Mutex::new(Default::default()),
            history: Mutex::new(Arc::new(Default::default())),
            history_sessions: Mutex::new(Arc::new(HashMap::new())),
            bg_list: Mutex::new(vec![]),
            closed: Mutex::new((Instant::now() - Duration::from_secs(3600), vec![])),
            titles: Mutex::new(Titles { mine: read_json(&titles_file()).unwrap_or(json!({})), ..Default::default() }),
            fable: Mutex::new((false, None, 0.0)),
            logs: Mutex::new(None),
            logs_req: Mutex::new((0, String::new())),
            failed_sends: Mutex::new(vec![]),
            select_queue: Mutex::new(vec![]),
            jobs: Mutex::new(jtx),
            poke: Mutex::new(tx),
            repaint,
            last_levels: Mutex::new(HashMap::new()),
            live_ids: Mutex::new(HashSet::new()),
            quitting: AtomicBool::new(false),
            visible: AtomicBool::new(true),
            phone_seen: AtomicU64::new(0),
            phone_remap: Mutex::new(HashMap::new()),
            state_sig: Mutex::new(0),
            boards: Mutex::new(Default::default()),
            board_auto: Mutex::new(load_board_auto()),
            board_mem: Mutex::new(load_board_mem()),
            board_override: AtomicU64::new(0),
            board_agent: Mutex::new(HashMap::new()),
            links: Mutex::new(crate::links::Links::load(&links_file())),
            link_told: Mutex::new(HashSet::new()),
            topics: Mutex::new(Arc::new(crate::topics::Topics::load(&topics_file()))),
            plans: Mutex::new(Arc::new(crate::plan::Plans::load(&plans_file()))),
            console_out: Mutex::new((0, Arc::new(HashMap::new()))),
            console_parsed: Mutex::new(HashMap::new()),
            changes_out: Mutex::new((0, Arc::new(HashMap::new()))),
            changes_parsed: Mutex::new(HashMap::new()),
            chat_diff: Mutex::new(None),
            kept: Mutex::new(KeptChats::load(&kept_file())),
            images: Mutex::new(ImgState { next_id: now_ms() as u64, ..Default::default() }),
        });
        b.clone().spawn_threads(rx, jrx);
        b
    }

    fn spawn_threads(self: Arc<Self>, rx: Receiver<()>, jobs: Receiver<Job>) {
        // Action worker: holds only a weak ref so it never keeps the backend alive.
        { let me = self.me.clone(); std::thread::spawn(move || {
            for job in jobs { let Some(b) = me.upgrade() else { return }; job(&b); }
        }); }
        // `claude agents --json --all`: the only source of "needs input"; slow, so its own thread.
        { let b = self.clone(); std::thread::spawn(move || loop {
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
        // Saved gallery of pictures: read once, off the UI thread.
        { let me = self.me.clone(); std::thread::spawn(move || { if let Some(b) = me.upgrade() { b.images_load(); } }); }
        // Token usage: incremental scan of every transcript. The state is saved (at most once a minute; a `--shot` copy only
        // reads it) so a start reads only what was appended since, not the whole week again.
        { let b = self.clone(); std::thread::spawn(move || { crate::util::background_priority();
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
        { let b = self.clone(); std::thread::spawn(move || {
            use crate::history::{History, file, local_offset_ms};
            crate::util::background_priority();
            let path = file();
            let mut h = History::load(&path);
            let passive = PASSIVE.load(Ordering::Relaxed);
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
        // Shell commands per chat (`console.rs`): parsed from the transcript tail, live output read from the task files.
        { let b = self.clone(); std::thread::spawn(move || loop {
            if b.quitting.load(Ordering::Relaxed) { return; }
            b.console_tick();
            std::thread::sleep(Duration::from_secs(if b.fast_poll() { 3 } else { 20 }));
        }); }
        // Files each recent chat touched (`changes.rs`): parsed from the transcripts, reused while a transcript is unchanged.
        { let b = self.clone(); std::thread::spawn(move || loop {
            if b.quitting.load(Ordering::Relaxed) { return; }
            b.changes_tick();
            std::thread::sleep(Duration::from_secs(if b.fast_poll() { 4 } else { 20 }));
        }); }
        // Fable weekly limit check (only when the shared reading is stale; the Node dashboard shares the file).
        { let b = self.clone(); std::thread::spawn(move || loop {
            b.maybe_check_fable();
            std::thread::sleep(Duration::from_secs(300));
        }); }
        // Main loop: rebuild the feed of the open session often, the full state every ~1.5s or when poked.
        { let b = self.clone(); std::thread::spawn(move || {
            // Chats whose host outlived the last dashboard come back first, so the first snapshot (and the board
            // automation) already sees them running; only chats whose host is really gone read as ended.
            // The pings and replays can take seconds, so a first snapshot (without the board automation, which must not
            // act before it knows which chats are running) fills the window first.
            if REATTACH.load(Ordering::SeqCst) && !PASSIVE.load(Ordering::Relaxed) { b.build_state(true); (b.repaint)(); b.reattach_hosts(); }
            let mut last_full = Instant::now() - Duration::from_secs(10);
            let mut last_feed_key = String::new();
            let mut last_links = Instant::now();
            loop {
                let poked = rx.recv_timeout(Duration::from_millis(250)).is_ok();
                while rx.try_recv().is_ok() {}
                if b.quitting.load(Ordering::Relaxed) { return; }
                if last_links.elapsed() >= Duration::from_millis(1000) { last_links = Instant::now(); b.links_tick(); b.areas_tick(); }
                // A poke usually means you did something in the open chat: show it before the slower full rebuild.
                if poked { let key = b.build_feed(); if key != last_feed_key { last_feed_key = key; (b.repaint)(); } }
                let every = if b.fast_poll() { 1500 } else { 4000 };
                if poked || last_full.elapsed() >= Duration::from_millis(every) {
                    b.build_state(false);
                    last_full = Instant::now();
                }
                let key = b.build_feed();
                if key != last_feed_key { last_feed_key = key; (b.repaint)(); }
            }
        }); }
    }

    /// Window shown, or the phone page asked for something in the last minute.
    pub fn fast_poll(&self) -> bool {
        self.visible.load(Ordering::Relaxed) || now_ms() - (self.phone_seen.load(Ordering::Relaxed) as f64) < 60_000.0
    }

    /// Feed for the phone page: read straight from the transcript, without touching which chat the PC has open.
    /// Same cache key as `build_feed`, so it's cheap. Returns (summary, chat busy, pending approvals).
    pub fn phone_feed(&self, id: &str) -> (Option<Arc<Summary>>, Option<PhoneChat>) {
        self.phone_seen.store(now_ms() as u64, Ordering::Relaxed);
        let sum = self.transcripts.lock().unwrap().summarize(id, 80, 6000);
        let chat = self.chats.get(id).map(|c| { let g = c.lock().unwrap();
            PhoneChat { alive: g.alive, busy: g.busy, pending: g.pending.clone(), queued: g.queue.len(), mode: g.permission_mode.clone(), error: g.error.clone() } });
        (sum, chat)
    }

    /// Phone send: same path as the composer, but run on the action worker (so it can't race a PC send)
    /// and the result comes back to the caller instead of a PC toast. A phone-started chat doesn't open on the PC.
    pub fn phone_send(&self, session_id: Option<&str>, text: &str, cwd: Option<&str>, mode: Option<String>, model: Option<String>) -> Result<String, String> {
        // No-tokens runs (--phone-selftest, --shot) never start or reply to a chat, except `--phone-selftest live`.
        if PASSIVE.load(Ordering::Relaxed) && !PHONE_LIVE.load(Ordering::Relaxed) { return Err("Sending is off in a no-tokens run".into()); }
        let (tx, rx) = channel();
        let (sid, text, cwd) = (session_id.map(String::from), text.to_string(), cwd.map(String::from));
        self.job(move |b| { let r = b.chat_send_now(sid.as_deref(), &text, &[], cwd.as_deref(), mode, model, vec![], None, false); if let Ok(id) = &r { b.user_spoke(id); } let _ = tx.send(r); (b.repaint)(); });
        rx.recv_timeout(Duration::from_secs(90)).unwrap_or_else(|_| Err("The dashboard took too long to start the chat".into()))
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
        match self.chats.get(id) { Some(c) => { c.lock().unwrap().interrupt(); self.poke(); true } None => false }
    }

    // ---------- chat-to-chat links, console, topics, plan (steps 45-47 wired up) ----------
    // Each save holds its own save lock while it copies the state and writes, so two threads saving at once can't
    // land an older copy last; the data lock itself is only held for the copy, never across the file write.
    fn save_links(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        static SAVE: Mutex<()> = Mutex::new(());
        let _g = SAVE.lock().unwrap();
        let v = self.links.lock().unwrap().to_json();
        if let Ok(s) = serde_json::to_string_pretty(&v) { let _ = write_atomic(&links_file(), s.as_bytes()); }
    }
    fn save_plans(&self) {
        static SAVE: Mutex<()> = Mutex::new(());
        let _g = SAVE.lock().unwrap();
        let p = self.plans.lock().unwrap().clone(); p.save(&plans_file(), PASSIVE.load(Ordering::Relaxed));
    }
    fn save_kept(&self) {
        static SAVE: Mutex<()> = Mutex::new(());
        let _g = SAVE.lock().unwrap();
        let s = serde_json::to_string(&*self.kept.lock().unwrap());
        if let Ok(s) = s { if !PASSIVE.load(Ordering::Relaxed) { let _ = write_atomic(&kept_file(), s.as_bytes()); } }
    }
    fn save_topics(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        static SAVE: Mutex<()> = Mutex::new(());
        let _g = SAVE.lock().unwrap();
        let t = self.topics.lock().unwrap().clone();
        if let Err(e) = t.save(&topics_file()) { self.toast(format!("Couldn't save topics: {e}"), true); }
    }

    /// Name and project of a chat, for the "from chat X (project Y)" label.
    fn who(&self, id: &str) -> crate::links::Who {
        let snap = self.snapshot.read().unwrap().clone();
        let Some(s) = snap.sessions.iter().find(|s| s.session_id == id) else { return crate::links::Who::default() };
        let project = project_key(&snap.projects, &s.cwd).and_then(|k| snap.projects.iter().find(|p| p.path == k).map(|p| p.name.clone())).unwrap_or_else(|| basename(&s.cwd));
        crate::links::Who { name: s.name.clone(), project }
    }

    /// Text to put before the next prompt of `id`: how to reach each linked peer it hasn't been told about yet.
    /// Also returns the (chat, peer) pairs to mark as told once the prompt really went out.
    fn link_note(&self, id: &str) -> (String, Vec<(String, String)>) {
        let peers = self.links.lock().unwrap().peers(id);
        let new: Vec<String> = { let t = self.link_told.lock().unwrap(); peers.into_iter().filter(|p| !t.contains(&(id.to_string(), p.clone()))).collect() };
        if new.is_empty() { return (String::new(), vec![]); }
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "catz-code.exe".into());
        let mut note = String::new();
        for p in &new { note.push_str(&format!("[{}]\n", crate::links::instructions(id, p, &self.who(p), &exe))); }
        note.push('\n');
        (note, new.into_iter().map(|p| (id.to_string(), p)).collect())
    }

    /// The user wrote in this chat: its links get their message budget back.
    fn user_spoke(&self, id: &str) {
        let changed = { let mut l = self.links.lock().unwrap(); let before: Vec<u32> = l.links.iter().map(|k| k.budget).collect(); l.user_spoke(id); before != l.links.iter().map(|k| k.budget).collect::<Vec<_>>() };
        if changed { self.save_links(); self.poke(); }
    }

    /// Once a second from the state thread: `--send` files -> queue, then deliver to chats whose turn has ended.
    fn links_tick(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; } // a `--shot` copy must never eat the running dashboard's messages
        let dir = crate::links::inbox_dir(&data_dir());
        let now = now_ms();
        // File reads/deletes and the chat locks (busy check) happen outside the links lock.
        let files = if dir.exists() { read_inbox(&dir) } else { vec![] };
        let ((queued, refused), targets) = { let mut l = self.links.lock().unwrap(); (enqueue_inbox(&mut l, &files, now), l.queued_to()) };
        for (f, _) in &files { let _ = fs::remove_file(f); }
        let busy: HashMap<String, Option<bool>> = targets.into_iter().map(|t| { let b = self.chat_busy(&t); (t, b) }).collect();
        // A recipient queued after the check above counts as busy: it waits for the next tick.
        let (ready, _gone) = self.links.lock().unwrap().take_ready(&|id| busy.get(id).copied().unwrap_or(Some(true)));
        for (from, why) in &refused { let w = self.who(from); self.toast(format!("Message from \"{}\" refused: {why}", w.name), true); }
        if queued > 0 || !refused.is_empty() { self.save_links(); }
        if ready.is_empty() { return; }
        for d in ready {
            let text = crate::links::format_delivery(&d, &self.who(&d.from));
            self.job(move |b| match b.chat_send_now(Some(&d.to), &text, &[], None, None, None, vec![], None, false) {
                Ok(_) => (b.repaint)(),
                Err(e) => { let w = b.who(&d.to); b.toast(format!("Couldn't deliver a chat message to \"{}\": {e}", w.name), true); }
            });
        }
        self.poke();
    }

    /// Once a second: apply `--areas-import` files from `areas-inbox/` (add missing areas only) and say what happened.
    fn areas_tick(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; } // a `--shot` copy must never eat the running dashboard's import
        let dir = crate::topics::inbox_dir(&data_dir());
        if !dir.exists() { return; }
        let texts = crate::topics::drain_inbox(&dir);
        if texts.is_empty() { return; }
        let known: Vec<String> = load_projects().into_iter().map(|p| p.path).collect();
        for text in texts {
            let msg = match crate::topics::parse_seed(&text) {
                Ok(seed) => {
                    let r = { let mut g = self.topics.lock().unwrap(); let mut t = (**g).clone(); let r = t.import(&seed, &known); if r.added > 0 { *g = Arc::new(t); } r };
                    if r.added > 0 { self.save_topics(); self.feed_key.lock().unwrap().clear(); self.poke(); (self.repaint)(); }
                    r.text()
                }
                Err(e) => e,
            };
            let _ = fs::write(data_dir().join("areas-last-import.txt"), &msg);
            self.toast(msg, false);
        }
    }

    /// File chat `id` (project `project`) under `area`, creating the area when it is missing. Writes the chat's meta: the user's later moves overwrite it.
    fn file_chat(&self, id: &str, project: &str, area: &str) {
        let area = crate::topics::normalize(area);
        if area.is_empty() { return; }
        let canon = {
            let mut g = self.topics.lock().unwrap();
            if let Some(c) = g.canonical(project, &area) { c } else {
                let mut t = (**g).clone();
                match t.add(project, &area) { Ok(c) => { *g = Arc::new(t); drop(g); self.save_topics(); c } Err(e) => { drop(g); self.toast(format!("Couldn't create area \"{area}\": {e}"), true); return; } }
            }
        };
        chat_meta_set(id, json!({ "topic": canon, "topicProject": project }));
        self.feed_key.lock().unwrap().clear();
    }

    /// File a chat started for a board step (under its new id `sid` and, once init remapped it, `remapped`).
    fn file_step_chat(&self, project: &str, step: &crate::board::Step, stage: &str, sid: &str, remapped: Option<&str>) {
        let (area, from_line) = self.topics.lock().unwrap().step_area(project, step.area.as_deref(), stage);
        self.file_chat(sid, project, &area);
        if let Some(n) = remapped { self.file_chat(n, project, &area); }
        if !from_line { self.toast(format!("Step {} has no Area: line; its chat is filed under \"{area}\"", step.id), true); }
    }

    /// Some(true) while the chat is mid-turn (or has a prompt open / input queued), Some(false) when a message may be handed over
    /// (a stopped chat that is still known counts: sending resumes it), None for a chat the dashboard doesn't know.
    fn chat_busy(&self, id: &str) -> Option<bool> {
        if let Some(c) = self.chats.get(id) { if c.lock().unwrap().alive { return Some(is_mid_turn(&c)); } }
        self.snapshot.read().unwrap().sessions.iter().any(|s| s.session_id == id).then_some(false)
    }

    /// Refresh `console_out` from the transcripts of live and recent chats. Own thread: reads files.
    fn console_tick(&self) {
        let snap = self.snapshot.read().unwrap().clone();
        let now = now_ms();
        let mut ids: Vec<(&String, f64, bool)> = snap.sessions.iter().filter(|s| s.live || s.last_ts > now - 6.0 * 3600e3).map(|s| (&s.session_id, s.last_ts.max(s.started_at), s.live)).collect();
        ids.sort_by(|a, b| b.1.total_cmp(&a.1));
        ids.truncate(30);
        let mut out: HashMap<String, Vec<crate::console::Entry>> = HashMap::new();
        for (id, _, live) in ids {
            if self.quitting.load(Ordering::Relaxed) { return; }
            let Some(path) = self.transcripts.lock().unwrap().find(id) else { continue };
            let Ok(md) = fs::metadata(&path) else { continue };
            let sig = (md.len(), mtime_ms(&md) as u64);
            let cached = self.console_parsed.lock().unwrap().get(id).filter(|(s, _)| *s == sig).map(|(_, e)| e.clone());
            let mut entries = match cached {
                Some(e) => e,
                None => {
                    let Some(text) = crate::console::read_file_tail(&path, 3 * 1024 * 1024) else { continue };
                    let mut e = crate::console::parse_jsonl(&text, 12);
                    crate::console::keep_recent(&mut e, 20);
                    self.console_parsed.lock().unwrap().insert(id.clone(), (sig, e.clone()));
                    e
                }
            };
            if entries.is_empty() { continue; }
            if !live { crate::console::settle_dead(&mut entries); }
            crate::console::refresh_live(&mut entries, 12);
            out.insert(id.clone(), entries);
        }
        { let mut c = self.console_parsed.lock().unwrap(); c.retain(|k, _| out.contains_key(k)); }
        let sig = console_sig(&out);
        let changed = { let mut g = self.console_out.lock().unwrap(); let ch = g.0 != sig; if ch { *g = (sig, Arc::new(out)); } ch };
        if changed { self.poke(); }
    }

    /// Refresh `changes_out`: the files each live or recent (24 h) chat touched, from its transcript. Own thread: reads files.
    fn changes_tick(&self) {
        let snap = self.snapshot.read().unwrap().clone();
        let now = now_ms();
        let mut chats: Vec<&SessionView> = snap.sessions.iter().filter(|s| s.live || s.last_ts.max(s.started_at) > now - 24.0 * 3600e3).collect();
        chats.sort_by(|a, b| b.last_ts.max(b.started_at).total_cmp(&a.last_ts.max(a.started_at)));
        chats.truncate(40);
        let mut out: HashMap<String, ChatChanges> = HashMap::new();
        for s in chats {
            if self.quitting.load(Ordering::Relaxed) { return; }
            let Some(path) = self.transcripts.lock().unwrap().find(&s.session_id) else { continue };
            let Ok(md) = fs::metadata(&path) else { continue };
            let project = project_key(&snap.projects, &s.cwd).unwrap_or_else(|| s.cwd.clone());
            // A step's chat in its own git worktree names its files from there (as its `Files:` line does), not from the project folder.
            let root = if chat_worktree(&project, &s.cwd, s.board_step).is_some() { s.cwd.clone() } else { project.clone() };
            let sig = (md.len(), mtime_ms(&md) as u64, root.clone());
            let cached = self.changes_parsed.lock().unwrap().get(&s.session_id).filter(|(g, _)| *g == sig).map(|(_, t)| t.clone());
            let touched = match cached {
                Some(t) => t,
                None => {
                    let Some(text) = crate::console::read_file_tail(&path, 8 * 1024 * 1024) else { continue };
                    let lines: Vec<Value> = text.lines().filter(|l| l.contains("\"tool_use\"")).filter_map(|l| serde_json::from_str(l).ok()).collect();
                    let t = crate::changes::touched(&lines, &root);
                    self.changes_parsed.lock().unwrap().insert(s.session_id.clone(), (sig, t.clone()));
                    t
                }
            };
            if touched.is_empty() { continue; }
            let files = s.board_step.filter(|_| !s.board_gone).and_then(|id| snap.boards.iter().find(|(p, _)| same_path(p, &project)).and_then(|(_, b)| b.steps.iter().find(|st| st.id == id)).and_then(|st| st.files.clone()));
            out.insert(s.session_id.clone(), chat_changes(touched, files.as_deref()));
        }
        { let mut c = self.changes_parsed.lock().unwrap(); c.retain(|k, _| out.contains_key(k)); }
        let sig = {
            use std::hash::{Hash, Hasher};
            let mut ids: Vec<&String> = out.keys().collect(); ids.sort();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for id in ids { (id, &out[id].touched, &out[id].out_of_scope).hash(&mut h); }
            h.finish()
        };
        let changed = { let mut g = self.changes_out.lock().unwrap(); let ch = g.0 != sig; if ch { *g = (sig, Arc::new(out)); } ch };
        if changed { self.poke(); }
    }

    /// Ask for the `git diff` of what a chat touched (`out_of_scope`: only the files outside its step's `Files:`).
    /// The text lands in `chat_diff` (None while git runs); a newer request for another chat drops this reply.
    pub fn request_diff(&self, chat: &str, out_of_scope: bool) {
        let chat = chat.to_string();
        *self.chat_diff.lock().unwrap() = Some((chat.clone(), None));
        self.job(move |b| {
            let snap = b.snapshot.read().unwrap().clone();
            let paths_of = || {
                let s = snap.sessions.iter().find(|s| s.session_id == chat)?;
                let c = snap.changes.get(&chat)?;
                let project = project_key(&snap.projects, &s.cwd).unwrap_or_else(|| s.cwd.clone());
                // A path outside the project (absolute) is not in this repo's diff.
                let paths: Vec<String> = (if out_of_scope { &c.out_of_scope } else { &c.touched }).iter().filter(|p| !p.contains(':') && !p.starts_with('/')).cloned().collect();
                let worktree = chat_worktree(&project, &s.cwd, s.board_step).map(|step| (step, s.cwd.clone()));
                Some((project, worktree, paths))
            };
            let text = match paths_of() {
                // A step in its own worktree commits its work there, so against HEAD it always looks unchanged: it is compared with the commit its branch started from.
                Some((project, Some((step, dir)), paths)) if !paths.is_empty() => {
                    let branch = crate::worktree::branch_name(step);
                    if !std::path::Path::new(&dir).is_dir() { format!("The worktree of {branch} is gone, so its changes can't be shown here. What was merged is in the main tree's history.") }
                    else {
                        let text = crate::changes::diff(&dir, crate::worktree::base(std::path::Path::new(&project), step).as_deref().unwrap_or("HEAD"), &paths);
                        if text.trim().is_empty() { format!("No changes on {branch} since it started.") } else { text }
                    }
                }
                Some((project, None, paths)) if !paths.is_empty() => crate::changes::diff(&project, "HEAD", &paths),
                _ => String::new(),
            };
            let text = if text.trim().is_empty() { "No changes against HEAD.".to_string() } else { text };
            { let mut g = b.chat_diff.lock().unwrap(); if g.as_ref().is_some_and(|(id, _)| *id == chat) { *g = Some((chat.clone(), Some(text))); } }
            (b.repaint)();
        });
    }

    pub fn link_add(&self, a: &str, b: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (a, b) = (a.to_string(), b.to_string());
        self.job(move |s| {
            let r = s.links.lock().unwrap().add(&a, &b, now_ms());
            match r { Ok(()) => { s.save_links(); s.poke(); (s.repaint)(); } Err(e) => s.toast(e.why(), true) }
        });
    }

    pub fn link_remove(&self, a: &str, b: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (a, b) = (a.to_string(), b.to_string());
        self.job(move |s| {
            s.links.lock().unwrap().remove(&a, &b);
            s.link_told.lock().unwrap().retain(|(x, y)| !((x == &a && y == &b) || (x == &b && y == &a)));
            s.save_links(); s.poke(); (s.repaint)();
        });
    }

    /// Apply a topic structure edit to everything that stores topic paths: chat-meta (every chat of the project) and the plan areas.
    fn apply_topic_remap(&self, project: &str, r: &crate::topics::Remap) {
        for (id, new) in remap_meta_topics(&chat_meta_all(), project, r) { chat_meta_set(&id, json!({ "topic": new })); }
        { let mut p = self.plans.lock().unwrap(); Arc::make_mut(&mut p).remap(project, r); }
        self.save_plans();
    }

    fn topic_edit(&self, f: impl FnOnce(&mut crate::topics::Topics) -> Result<Option<crate::topics::Remap>, String> + Send + 'static, project: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |s| {
            let r = { let mut g = s.topics.lock().unwrap(); let mut t = (**g).clone(); let r = f(&mut t); if r.is_ok() { *g = Arc::new(t); } r };
            match r {
                Ok(remap) => { s.save_topics(); if let Some(r) = remap { s.apply_topic_remap(&project, &r); } s.feed_key.lock().unwrap().clear(); s.poke(); (s.repaint)(); }
                Err(e) => s.toast(e, true),
            }
        });
    }

    pub fn topic_add(&self, project: &str, path: &str) { let p = path.to_string(); let pr = project.to_string(); self.topic_edit(move |t| t.add(&pr, &p).map(|_| None), project); }
    pub fn topic_rename(&self, project: &str, path: &str, new_name: &str) { let (p, n, pr) = (path.to_string(), new_name.to_string(), project.to_string()); self.topic_edit(move |t| t.rename(&pr, &p, &n).map(Some), project); }
    pub fn topic_move(&self, project: &str, path: &str, new_parent: &str) { let (p, n, pr) = (path.to_string(), new_parent.to_string(), project.to_string()); self.topic_edit(move |t| t.move_to(&pr, &p, &n).map(Some), project); }
    pub fn topic_delete(&self, project: &str, path: &str) { let (p, pr) = (path.to_string(), project.to_string()); self.topic_edit(move |t| t.delete(&pr, &p).map(Some), project); }

    /// Put a chat under a topic of `project` ("" = project root). The topic must exist.
    pub fn chat_set_topic(&self, id: &str, project: &str, path: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (id, project, path) = (id.to_string(), project.to_string(), crate::topics::normalize(path));
        self.job(move |s| {
            if !path.is_empty() && !s.topics.lock().unwrap().exists(&project, &path) { s.toast("That topic doesn't exist", true); return; }
            chat_meta_set(&id, json!({ "topic": path, "topicProject": project }));
            s.feed_key.lock().unwrap().clear(); s.poke(); (s.repaint)();
        });
    }

    fn plan_edit(&self, f: impl FnOnce(&mut crate::plan::Plans) -> Result<(), String> + Send + 'static) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        self.job(move |s| {
            let r = { let mut g = s.plans.lock().unwrap(); let mut p = (**g).clone(); let r = f(&mut p); if r.is_ok() { *g = Arc::new(p); } r };
            match r { Ok(()) => { s.save_plans(); s.poke(); (s.repaint)(); } Err(e) => s.toast(e, true) }
        });
    }
    pub fn plan_add_part(&self, project: &str, area: &str, title: &str) { let (p, a, t) = (project.to_string(), area.to_string(), title.to_string()); self.plan_edit(move |pl| pl.add_part(&p, &a, &t).map(|_| ())); }
    pub fn plan_update_part(&self, project: &str, area: &str, id: u32, u: crate::plan::PartUpdate) { let (p, a) = (project.to_string(), area.to_string()); self.plan_edit(move |pl| pl.update_part(&p, &a, id, u)); }
    pub fn plan_remove_part(&self, project: &str, area: &str, id: u32) { let (p, a) = (project.to_string(), area.to_string()); self.plan_edit(move |pl| if pl.remove_part(&p, &a, id) { Ok(()) } else { Err("No such part".into()) }); }

    /// "Plan next part": ask the area's chat to plan the first part still to do. Sent once, now, because the user clicked
    /// (queued behind the chat's current turn if it is busy); nothing starts the work and nothing repeats. The part becomes "doing".
    pub fn plan_next_part(&self, project: &str, area: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (project, area) = (project.to_string(), crate::topics::normalize(area));
        self.job(move |s| {
            let (part, prompt) = {
                let g = s.plans.lock().unwrap();
                let Some(p) = g.next_todo(&project, &area).cloned() else { drop(g); s.toast("No part left to plan in this area", true); return };
                let prompt = crate::plan::next_part_prompt(&area, g.parts(&project, &area), &p);
                (p, prompt)
            };
            let snap = s.snapshot.read().unwrap().clone();
            let Some(chat) = area_chat(&snap, &project, &area) else { s.toast("This area has no chat yet: start one in it first", true); return };
            match s.chat_send_now(Some(&chat), &prompt, &[], None, None, None, vec![], None, false) {
                Ok(id) => {
                    { let mut g = s.plans.lock().unwrap(); let _ = Arc::make_mut(&mut g).update_part(&project, &area, part.id, crate::plan::PartUpdate { state: Some(crate::plan::PartState::Doing), chat: Some(Some(id)), ..Default::default() }); }
                    s.save_plans(); s.poke(); (s.repaint)();
                }
                Err(e) => s.toast(e, true),
            }
        });
    }

    fn arc(&self) -> Arc<Backend> { self.me.upgrade().expect("backend alive") }

    pub fn poke(&self) { let _ = self.poke.lock().unwrap().send(()); }

    pub fn select(&self, id: Option<String>) {
        *self.selected.lock().unwrap() = id;
        self.feed_key.lock().unwrap().clear(); // force a fresh FeedView (new version) for every selection
        self.poke();
    }

    pub fn toast(&self, text: impl Into<String>, error: bool) {
        self.toasts.lock().unwrap().push(Toast { text: text.into(), error, at: Instant::now() });
        (self.repaint)();
    }

    fn collect_sessions(&self) -> Vec<Sess> {
        let mut by_id: HashMap<String, Sess> = HashMap::new();
        let mut order: Vec<String> = vec![];
        let mut put = |m: &mut HashMap<String, Sess>, s: Sess| { if !m.contains_key(&s.session_id) { order.push(s.session_id.clone()); } m.insert(s.session_id.clone(), s); };
        for e in fs::read_dir(sessions_dir()).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") { continue; }
            let Some(s) = read_json(&p) else { continue };
            let Some(sid) = vstr(&s, "sessionId") else { continue };
            let pid = s["pid"].as_u64().unwrap_or(0) as u32;
            if !pid_alive(pid) { continue; }
            let kind = vstr(&s, "kind").unwrap_or("interactive");
            let is_bg = kind == "bg" || kind == "background" || s.get("jobId").is_some_and(|j| !j.is_null());
            put(&mut by_id, Sess {
                session_id: sid.into(), pid, cwd: vstr(&s, "cwd").unwrap_or("").into(),
                kind: if is_bg { "background".into() } else { kind.into() },
                bg_id: if is_bg { vstr(&s, "jobId").map(Into::into) } else { None },
                live: true, status: vstr(&s, "status").unwrap_or("").into(), name: vstr(&s, "name").map(Into::into),
                started_at: s["startedAt"].as_f64().unwrap_or(0.0), bridge: vstr(&s, "bridgeSessionId").map(Into::into), chat: None,
            });
        }
        for b in self.bg_list.lock().unwrap().iter() {
            let Some(sid) = vstr(b, "sessionId") else { continue };
            let bkind = vstr(b, "kind").unwrap_or("");
            if let Some(prev) = by_id.get_mut(sid) {
                // The session file is fresher for busy/idle, but only `claude agents` reports blocked states.
                if let Some(st) = vstr(b, "status") { if st != "busy" && st != "idle" { prev.status = st.into(); } }
                if prev.bg_id.is_none() && bkind == "background" { prev.bg_id = vstr(b, "id").map(Into::into); }
                continue;
            }
            let pid = b["pid"].as_u64().unwrap_or(0) as u32;
            if bkind == "interactive" && !pid_alive(pid) { continue; }
            let state = vstr(b, "state").unwrap_or("");
            put(&mut by_id, Sess {
                session_id: sid.into(), pid, cwd: vstr(b, "cwd").unwrap_or("").into(), kind: bkind.into(),
                bg_id: if bkind == "background" { vstr(b, "id").map(Into::into) } else { None },
                live: if bkind == "background" { !matches!(state, "done" | "stopped" | "failed") } else { true },
                status: vstr(b, "status").or(vstr(b, "state")).unwrap_or("").into(), name: vstr(b, "name").map(Into::into),
                started_at: b["startedAt"].as_f64().unwrap_or(0.0), bridge: None, chat: None,
            });
        }
        for c in self.chats.all() {
            let g = c.lock().unwrap();
            let status = if !g.pending.is_empty() { "needs permission" } else if g.busy { "busy" } else if g.alive { "idle" } else { "closed" };
            let prev = by_id.remove(&g.session_id);
            let s = Sess {
                session_id: g.session_id.clone(), pid: prev.as_ref().map_or(0, |p| p.pid), cwd: g.cwd.clone(), kind: "dashboard".into(), bg_id: None,
                live: g.alive, status: status.into(), name: g.name.clone().or(prev.as_ref().and_then(|p| p.name.clone())),
                started_at: g.started_at, bridge: None, chat: Some(c.clone()),
            };
            drop(g);
            put(&mut by_id, s);
        }
        for s in self.recent_closed() {
            let Some(sid) = vstr(&s, "sessionId") else { continue };
            if by_id.contains_key(sid) { continue; }
            put(&mut by_id, Sess {
                session_id: sid.into(), pid: 0, cwd: vstr(&s, "cwd").unwrap_or("").into(), kind: "closed".into(), bg_id: None, live: false,
                status: "closed".into(), name: vstr(&s, "name").map(Into::into), started_at: s["startedAt"].as_f64().unwrap_or(0.0), bridge: None, chat: None,
            });
        }
        // Past dashboard chats that aren't running show as chats you can type to.
        let meta = chat_meta_all();
        for s in by_id.values_mut() {
            if !s.live && s.chat.is_none() {
                if let Some(m) = meta.get(&s.session_id) {
                    s.kind = "dashboard".into(); s.bg_id = None; s.status = "closed".into();
                    if let Some(n) = vstr(m, "name") { s.name = Some(n.into()); }
                }
            }
        }
        order.into_iter().filter_map(|id| by_id.remove(&id)).collect()
    }

    /// Sessions whose terminal was closed, from transcripts touched in the last 30 days.
    fn recent_closed(&self) -> Vec<Value> {
        let mut c = self.closed.lock().unwrap();
        if c.0.elapsed() < Duration::from_secs(15) { return c.1.clone(); }
        // 30 days (Claude Code's own transcript cleanup); per-file results are cached by mtime so the 15 s rescan stays cheap.
        let cutoff = now_ms() - 30.0 * 24.0 * 3600e3;
        static CACHE: std::sync::OnceLock<Mutex<HashMap<std::path::PathBuf, (f64, Option<Value>)>>> = std::sync::OnceLock::new();
        let mut cache = CACHE.get_or_init(Default::default).lock().unwrap();
        let kept: HashSet<String> = self.kept.lock().unwrap().kept.clone(); // kept chats skip the 30-day cut
        let mut list = vec![];
        for d in fs::read_dir(projects_dir()).into_iter().flatten().flatten() {
            for f in fs::read_dir(d.path()).into_iter().flatten().flatten() {
                let p = f.path();
                if p.extension().is_none_or(|x| x != "jsonl") { continue; }
                let Ok(md) = f.metadata() else { continue };
                let mt = mtime_ms(&md);
                if mt < cutoff && !p.file_stem().is_some_and(|s| kept.contains(&*s.to_string_lossy())) { continue; }
                if let Some((m, v)) = cache.get(&p) { if *m == mt { if let Some(v) = v { list.push(v.clone()); } continue; } }
                let tail = read_tail(&p, 64 * 1024);
                let Some(cwd) = tail.iter().rev().find_map(|e| vstr(e, "cwd")) else { cache.insert(p, (mt, None)); continue };
                let low = cwd.to_lowercase();
                if low.contains("appdata") || low.contains("\\temp") { cache.insert(p, (mt, None)); continue; }
                let title = tail.iter().rev().find(|e| matches!(vstr(e, "type"), Some("custom-title" | "ai-title" | "summary")));
                let name = title.and_then(|t| vstr(t, "customTitle").or(vstr(t, "aiTitle")).or(vstr(t, "title")).or(vstr(t, "summary")));
                let born = md.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
                let v = json!({ "sessionId": p.file_stem().unwrap().to_string_lossy(), "cwd": cwd, "name": name, "startedAt": born });
                cache.insert(p, (mt, Some(v.clone())));
                list.push(v);
            }
        }
        *c = (Instant::now(), list.clone());
        list
    }

    /// `meta` = this session's chat-meta entry (the caller already has the whole file loaded).
    /// `quick` (the first snapshot): skip reading whole transcripts for titles; the next rebuild fills them in.
    fn best_title(&self, id: &str, sum: Option<&Summary>, fallback: String, meta: &Value, quick: bool, ttl: Duration) -> String {
        let up = sum.filter(|_| !quick).map(|s| self.transcripts.lock().unwrap().titles(&s.file, ttl)).unwrap_or_default();
        let custom = sum.and_then(|s| s.custom_title.clone()).or(up.0);
        let ai = sum.and_then(|s| s.ai_title.clone()).or(up.1);
        let t = self.titles.lock().unwrap().entry(id);
        let hist: Vec<&str> = t["history"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        let custom = custom.filter(|c| !hist.contains(&c.as_str()) && Some(c.as_str()) != vstr(&meta, "firstName") && Some(c.as_str()) != vstr(&meta, "name"));
        custom.or(vstr(&t, "title").map(Into::into)).or(ai).unwrap_or(fallback)
    }

    /// `hold`: a first look taken before the chat hosts are reattached; shows it but starts nothing on the boards.
    fn build_state(&self, hold: bool) {
        let sessions = self.collect_sessions();
        *self.live_ids.lock().unwrap() = sessions.iter().filter(|s| s.live).map(|s| s.session_id.clone()).collect();
        // Don't wait for a running scan (the first one reads a week of transcripts): show the last summary instead.
        let usage = match self.usage.try_lock() {
            Ok(u) => { let s = u.summary(); *self.usage_last.lock().unwrap() = s.clone(); s }
            Err(_) => self.usage_last.lock().unwrap().clone(),
        };
        let now = now_ms();
        let mut out = vec![];
        let mut want_titles = vec![];
        let mut limit_stopped: HashSet<String> = HashSet::new();
        let all_meta = chat_meta_all();
        let quick = !self.snapshot.read().unwrap().ready; // first snapshot: get the window filled fast
        // Work on a copy; a delete clicked meanwhile (`chat_delete`) is merged back at the end.
        let (mut kept, kept_at_start) = { let k = self.kept.lock().unwrap(); (KeptChats { kept: k.kept.clone(), deleted: k.deleted.clone() }, k.deleted.clone()) };
        let mut stopped_early: HashSet<String> = HashSet::new();
        let mut looked: HashSet<String> = HashSet::new(); // summarized this pass, shown or not: their cached summaries stay
        for s in &sessions {
            let is_kept = kept.kept.contains(&s.session_id);
            // Old closed sessions are never shown unless kept: skip reading their transcripts (the first pass used to read all 30 days).
            if !is_kept && !s.live && s.chat.is_none() && s.started_at <= now - 2.0 * 86400e3 {
                let mt = self.transcripts.lock().unwrap().mtime_ttl(&s.session_id, Duration::from_secs(60));
                if mt.is_some_and(|mt| mt <= now - 2.0 * 86400e3) { continue; }
            }
            let m = &all_meta[&s.session_id];
            // A chat that isn't running doesn't change: its files are looked at again only every 20 s.
            let ttl = if s.live || s.chat.is_some() { Duration::ZERO } else { Duration::from_secs(20) };
            let sum = self.transcripts.lock().unwrap().summarize_ttl(&s.session_id, 8, 900, ttl);
            looked.insert(s.session_id.clone());
            let sl = crate::usage::session_status_line_ttl(&s.session_id, ttl);
            let agents_running = if s.live { self.transcripts.lock().unwrap().subagents(&s.session_id, true, false).iter().filter(|a| a.state == "running").count() } else { 0 };
            let (mut level, mut label) = level_of(s, sum.as_deref());
            if level == Level::Ready { if let Some((kind, text)) = sum.as_ref().and_then(|x| x.api_error.as_ref()) { level = Level::Failed; label = stop_label(kind, text); if is_limit_stop(kind, text) { limit_stopped.insert(s.session_id.clone()); } } }
            if level == Level::Ready && agents_running > 0 { level = Level::Busy; label = format!("{agents_running} subagent{} working", if agents_running > 1 { "s" } else { "" }); }
            if level == Level::Ready {
                if let Some(x) = sum.as_ref() {
                    if x.asks_you { level = Level::You; label = "Needs you".into(); }
                    else if x.bg_running > 0 && now - x.mtime < 2.0 * 3600e3 { level = Level::Busy; label = format!("Waiting on {} background task{}", x.bg_running, if x.bg_running > 1 { "s" } else { "" }); }
                }
            }
            let fallback = s.name.clone().or(sum.as_ref().and_then(|x| x.last_user_prompt.as_ref().map(|p| clip(p, 48)))).unwrap_or_else(|| s.session_id.chars().take(8).collect());
            let chat_model = s.chat.as_ref().and_then(|c| { let g = c.lock().unwrap(); if g.busy { g.model.clone() } else { None } });
            let last_ts = sum.as_ref().map(|x| x.last_ts).unwrap_or(0.0);
            let v = SessionView {
                session_id: s.session_id.clone(), bg_id: s.bg_id.clone(),
                remote_url: s.bridge.as_ref().filter(|b| s.kind != "dashboard" && s.live && b.starts_with("session_") && b[8..].chars().all(|c| c.is_ascii_alphanumeric())).map(|b| format!("https://claude.ai/code/{b}")),
                kind: s.kind.clone(), name: self.best_title(&s.session_id, sum.as_deref(), fallback, m, quick, ttl), cwd: s.cwd.clone(), live: s.live, level, label,
                last_activity: sum.as_ref().and_then(|x| x.last_activity.clone()), last_ts, started_at: s.started_at,
                tokens_today: usage.per_session_today.get(&s.session_id).copied(), tokens_total: usage.per_session_total.get(&s.session_id).copied(),
                model: chat_model.or(sum.as_ref().and_then(|x| x.model.clone())).or(sl.as_ref().and_then(|x| x.model.clone())),
                agents_running, context_pct: sl.and_then(|x| x.context_pct), is_our_chat: s.chat.is_some(),
                saved_model: vstr(m, "model").map(Into::into),
                saved_effort: vstr(m, "effort").filter(|e| !e.is_empty()).map(Into::into),
                add_dirs: meta_dirs(m),
                branch: crate::util::git_branch_ttl(&s.cwd, Duration::from_secs(5)),
                board_step: m["boardStep"].as_u64().map(|x| x as u32),
                board_gone: m["boardGone"].as_bool().unwrap_or(false),
            };
            let active = s.live && matches!(level, Level::You | Level::Busy | Level::Failed);
            if level == Level::Failed || (!s.live && sum.as_ref().is_some_and(|x| x.api_error.is_some())) { stopped_early.insert(s.session_id.clone()); }
            if kept.hides(&s.session_id, active, last_ts) { continue; }
            if is_kept || s.live || (last_ts.max(s.started_at)) > now - 2.0 * 86400e3 {
                if s.live || last_ts > now - 6.0 * 3600e3 { if let Some(sum) = &sum { want_titles.push((s.session_id.clone(), sum.clone())); } }
                out.push(v);
            }
        }
        for (id, sum) in want_titles { self.want_title(&id, &sum); }
        // Every chat shown once stays until the user deletes it. A delete made while this pass ran wins (merge, don't overwrite).
        let new_ids: Vec<String> = out.iter().map(|s| s.session_id.clone()).filter(|id| !kept.kept.contains(id)).collect();
        let undeleted: Vec<String> = kept_at_start.keys().filter(|id| !kept.deleted.contains_key(*id)).cloned().collect();
        {
            let mut k = self.kept.lock().unwrap();
            let mut dirty = !new_ids.is_empty();
            for id in new_ids { if !k.deleted.contains_key(&id) { k.kept.insert(id); } }
            // Came back (new activity) during this pass: drop the mark, unless it was deleted again meanwhile.
            for id in undeleted { if k.deleted.get(&id) == kept_at_start.get(&id) { k.deleted.remove(&id); dirty = true; } }
            // Deleted while this pass ran: keep it out of this snapshot too.
            out.retain(|s| !k.deleted.get(&s.session_id).is_some_and(|at| s.last_ts <= *at + 2000.0));
            drop(k);
            if dirty { self.save_kept(); }
        }
        // Notices: a live session that just finished or started needing you.
        {
            let mut last = self.last_levels.lock().unwrap();
            let first = last.is_empty();
            let mut notices = vec![];
            for s in &out {
                let prev = last.insert(s.session_id.clone(), s.level);
                if !first && s.live && prev == Some(Level::Busy) && matches!(s.level, Level::Ready | Level::You | Level::Failed) {
                    notices.push(Notice { session_id: s.session_id.clone(), level: s.level });
                }
            }
            if !notices.is_empty() { self.notices.lock().unwrap().extend(notices); }
        }
        { // The open chat stays cached even when it isn't in the list.
            let mut listed: HashSet<String> = sessions.iter().map(|s| s.session_id.clone()).collect();
            if let Some(id) = self.selected.lock().unwrap().clone() { listed.insert(id); }
            self.transcripts.lock().unwrap().trim(&looked, &listed);
        }
        let f = self.fable.lock().unwrap().clone();
        let projects = load_projects();
        let boards = self.boards.lock().unwrap().load(&projects.iter().map(|p| p.path.clone()).collect::<Vec<_>>());
        // A step's chat = the newest session the board started for it in that project.
        let board_chats: HashMap<String, HashMap<u32, (String, crate::board::ChatState)>> = boards.iter().map(|(path, b)| (path.clone(), b.steps.iter().filter_map(|st| out.iter().filter(|s| s.board_step == Some(st.id) && !s.board_gone && (same_path(&s.cwd, path) || (st.worktree && same_path(&s.cwd, &crate::worktree::dir(std::path::Path::new(path), st.id).to_string_lossy()))))
            .max_by(|a, b| a.last_ts.max(a.started_at).total_cmp(&b.last_ts.max(b.started_at)))
            .map(|s| (st.id, (s.session_id.clone(), board_chat_state(s.level, limit_stopped.contains(&s.session_id)))))).collect())).collect();
        let board_tasks: HashMap<String, HashMap<u32, crate::board::Task>> = boards.iter().map(|(path, b)| (path.clone(), b.tasks(|id| board_chats.get(path).and_then(|c| c.get(&id)).cloned()))).collect();
        let limits = plan_limits();
        let (board_auto, starts, continues, gate_work) = self.board_auto_tick(&boards, &board_tasks, &board_chats, &out, &limits, now);
        let history = self.history.lock().unwrap().clone();
        let agents = boards.keys().map(|p| (p.clone(), crate::board::agents(p))).collect();
        let topics = self.topics.lock().unwrap().clone();
        let plans = self.plans.lock().unwrap().clone();
        let console = self.console_out.lock().unwrap().1.clone();
        let links: Vec<LinkView> = { let l = self.links.lock().unwrap(); l.links.iter().map(|k| LinkView { a: k.a.clone(), b: k.b.clone(), budget: k.budget, max_budget: k.max_budget, queued: l.queued_for(&k.a) + l.queued_for(&k.b) }).collect() };
        // Chats nobody has filed (ours, or finished ones; no `topic` in their meta, not even ""): once named, file by the best area match. A chat the user filed is never touched.
        let mut auto_filed: HashMap<String, String> = HashMap::new();
        if !PASSIVE.load(Ordering::Relaxed) {
            for s in out.iter().filter(|s| (s.is_our_chat || !s.live) && all_meta[&s.session_id].get("topic").is_none() && s.name.as_str() != s.session_id.chars().take(8).collect::<String>()) {
                let Some(key) = project_key(&projects, &s.cwd) else { continue };
                let learned: Vec<(&str, &str)> = out.iter().filter(|o| o.session_id != s.session_id && project_key(&projects, &o.cwd).as_deref() == Some(key.as_str()))
                    .filter_map(|o| vstr(&all_meta[&o.session_id], "topic").filter(|t| !t.is_empty()).map(|t| (t, o.name.as_str()))).collect();
                let title = match vstr(&all_meta[&s.session_id], "firstName").filter(|f| *f != s.name.as_str()) { Some(f) => format!("{} {f}", s.name), None => s.name.clone() }; // the first message names the chat too
                if let Some(area) = topics.suggest(&key, &title, &learned) { self.file_chat(&s.session_id, &key, &area); auto_filed.insert(s.session_id.clone(), area); }
            }
        }
        let chat_topics: HashMap<String, String> = out.iter().filter_map(|s| {
            let key = project_key(&projects, &s.cwd)?;
            let t = topics.resolve(&key, auto_filed.get(&s.session_id).map(String::as_str).or(vstr(&all_meta[&s.session_id], "topic")).unwrap_or(""));
            if t.is_empty() { None } else { Some((s.session_id.clone(), t)) }
        }).collect();
        let last_action: HashMap<String, String> = out.iter().filter_map(|s| last_action_line(console.get(&s.session_id).map(|v| v.as_slice()), s.last_activity.as_deref()).map(|l| (s.session_id.clone(), l))).collect();
        let (changes_sig, changes) = { let c = self.changes_out.lock().unwrap(); (c.0, c.1.clone()) };
        let tokens = Arc::new(token_totals(&out, &projects, &chat_topics, &self.history_sessions.lock().unwrap()));
        let images = self.images.lock().unwrap().out.clone();
        let snap = Snapshot { ready: true, sessions: out, projects, usage, history, limits, fable_checking: f.0, fable_error: f.1, boards, board_tasks, board_auto, agents, links, console, topics, chat_topics, plans, last_action, stopped_early, changes, tokens, images };
        // Repaint only if something you could see changed.
        let sig = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for s in &snap.sessions { (&s.session_id, &s.name, s.level as u8, &s.label, &s.last_activity, s.last_ts as u64, &s.model, s.live, &s.kind, s.context_pct.map(|x| x as u64), &s.saved_model, &s.add_dirs).hash(&mut h); s.branch.hash(&mut h); s.saved_effort.hash(&mut h); }
            for l in [&snap.limits.five_hour, &snap.limits.seven_day, &snap.limits.fable] { l.as_ref().map(|l| ((l.pct * 10.0) as i64, l.resets_at.map(|r| r as i64), l.stale)).hash(&mut h); }
            (snap.usage.today.output, snap.usage.today.requests, snap.fable_checking, &snap.fable_error, snap.projects.len()).hash(&mut h);
            let mut bs: Vec<_> = snap.boards.iter().map(|(k, b)| (k, &b.raw)).collect(); bs.sort(); bs.hash(&mut h);
            let a = &snap.board_auto;
            let mut on: Vec<_> = a.on.iter().collect(); on.sort(); on.hash(&mut h);
            a.pause.map(|p| ((p.pct * 10.0) as i64, p.weekly, p.until.map(|u| u as i64))).hash(&mut h);
            let mut held: Vec<_> = a.held.iter().collect(); held.sort(); held.hash(&mut h);
            let mut res: Vec<(&String, u32, i64)> = a.resume_at.iter().flat_map(|(k, m)| m.iter().map(move |(id, t)| (k, *id, *t as i64))).collect(); res.sort(); res.hash(&mut h);
            let mut chk: Vec<String> = a.checks.iter().flat_map(|(k, m)| m.iter().map(move |(id, c)| format!("{k}|{id}|{:?}|{:?}|{}|{:?}", c.phase, c.attempt, c.retries, c.result.as_ref().map(|r| (&r.outcome, r.tail.len()))))).collect(); chk.sort(); chk.hash(&mut h);
            snap.links.iter().map(|l| (&l.a, &l.b, l.budget, l.queued)).collect::<Vec<_>>().hash(&mut h);
            format!("{:?}{:?}", snap.topics, snap.plans).hash(&mut h);
            let mut ct: Vec<_> = snap.chat_topics.iter().collect(); ct.sort(); ct.hash(&mut h);
            console_sig(&snap.console).hash(&mut h);
            changes_sig.hash(&mut h);
            snap.images.ver.hash(&mut h);
            let mut st: Vec<(&String, u32, u64, u64)> = snap.tokens.by_step.iter().flat_map(|(k, m)| m.iter().map(move |(id, w)| (k, *id, w.output, w.input))).collect(); st.sort(); st.hash(&mut h);
            let mut ar: Vec<(&String, &String, u64, u64)> = snap.tokens.by_area.iter().flat_map(|(k, m)| m.iter().map(move |(a, w)| (k, a, w.output, w.input))).collect(); ar.sort(); ar.hash(&mut h);
            h.finish()
        };
        // For the phone alerts (`notify.rs`): the chats that are live with their level, and the boards with auto-advance on that stopped for the user.
        let project_name = |cwd: &str| project_key(&snap.projects, cwd).and_then(|k| snap.projects.iter().find(|p| p.path == k)).map(|p| p.name.clone()).unwrap_or_default();
        let alert_chats: Vec<(String, String, String, Level)> = snap.sessions.iter().filter(|s| s.live).map(|s| (s.session_id.clone(), project_name(&s.cwd), s.name.clone(), s.level)).collect();
        let alert_boards: Vec<(String, bool)> = snap.board_auto.on.iter().map(|p| (project_name(p), snap.board_auto.checks.get(p).is_some_and(|m| m.values().any(|c| matches!(c.phase, crate::board::CheckPhase::Paused(_)))))).collect();
        *self.snapshot.write().unwrap() = Arc::new(snap);
        let mut last = self.state_sig.lock().unwrap();
        let notices = !self.notices.lock().unwrap().is_empty();
        if *last != sig || notices { *last = sig; drop(last); (self.repaint)(); } else { drop(last); }
        // The automation's decisions, now that the snapshot they were made from is the current one.
        if hold { return; }
        if !PASSIVE.load(Ordering::Relaxed) { crate::notify::tick(&alert_chats); crate::notify::tick_boards(&alert_boards); }
        for (project, list) in starts { self.board_start_job(&project, list, false); }
        for (project, id) in continues { self.board_retry(&project, id, None, None); }
        for w in gate_work { self.board_gate_run(w); }
    }

    /// One look at every board (`board::auto_step`): what to show, which steps to start (with mode and model) and which to continue.
    /// Called from the state thread; decides only, the caller hands the work to the job worker.
    #[allow(clippy::type_complexity)]
    fn board_auto_tick(&self, boards: &HashMap<String, Arc<crate::board::Board>>, tasks: &HashMap<String, HashMap<u32, crate::board::Task>>, chats: &HashMap<String, HashMap<u32, (String, crate::board::ChatState)>>, sessions: &[SessionView], limits: &crate::usage::Limits, now: f64)
        -> (BoardAuto, Vec<(String, Vec<(u32, Option<String>, Option<String>)>)>, Vec<(String, u32)>, Vec<GateWork>) {
        let (mut starts, mut continues, mut gate_work) = (vec![], vec![], vec![]);
        let pause = limits_pause(limits);
        let over = now < self.board_override.load(Ordering::Relaxed) as f64;
        let on = self.board_auto.lock().unwrap().clone();
        let mut view = BoardAuto { on: on.keys().cloned().collect(), pause: pause.filter(|_| !over), ..Default::default() };
        // A read-only copy (`--shot`) shows the toggle and the pause, and decides nothing.
        if PASSIVE.load(Ordering::Relaxed) || self.quitting.load(Ordering::Relaxed) {
            view.checks = self.board_mem.lock().unwrap().iter().filter(|(_, m)| !m.gates.is_empty()).map(|(k, m)| (k.clone(), m.gates.clone())).collect();
            return (view, starts, continues, gate_work);
        }
        let mut mem = self.board_mem.lock().unwrap();
        mem.retain(|k, _| boards.contains_key(k));
        let (mut gates_changed, mut queue_changed) = (false, false);
        for (path, b) in boards {
            let Some(t) = tasks.get(path) else { continue };
            let m = mem.entry(path.clone()).or_default();
            m.siblings_busy = sessions.iter().any(|s| s.live && s.level == Level::Busy && same_path(&s.cwd, path));
            let queue_before = m.saved_queue();
            let acts = crate::board::auto_step(m, b, t, on.contains_key(path), pause, over, now);
            queue_changed |= m.saved_queue() != queue_before;
            for act in acts {
                match act {
                    crate::board::AutoAct::Start(held) => {
                        let saved = on.get(path).cloned().unwrap_or_default();
                        starts.push((path.clone(), held.into_iter().map(|h| if h.auto { (h.id, saved.0.clone(), saved.1.clone()) } else { (h.id, h.mode, h.model) }).collect()));
                    }
                    crate::board::AutoAct::Continue(id) => continues.push((path.clone(), id)),
                }
            }
            // Chats that just finished: their check runs, or (stopped early) the step is retried one level up.
            let states: HashMap<u32, crate::board::ChatState> = chats.get(path).map(|c| c.iter().map(|(id, x)| (*id, x.1)).collect()).unwrap_or_default();
            let before = m.gates.clone();
            for g in crate::board::gate_look(m, b, &states, on.contains_key(path), now) {
                let id = match &g { crate::board::GateAct::Check { id, .. } => *id, crate::board::GateAct::Stopped(id) => *id };
                let Some(step) = b.step(id) else { continue };
                // The step's chat says what the first attempt ran with.
                let sess = chats.get(path).and_then(|c| c.get(&id)).and_then(|c| sessions.iter().find(|s| s.session_id == c.0));
                let (effort, model) = (sess.and_then(|s| s.saved_effort.clone()).or(step.effort.clone()), sess.and_then(|s| s.saved_model.clone()).filter(|x| !x.is_empty()));
                let command = b.check_for(id).unwrap_or("").to_string();
                let ctx = crate::board::GateCtx { effort: effort.as_deref(), model: model.as_deref(), files: step.files.as_deref(), command: &command };
                match g {
                    crate::board::GateAct::Check { .. } => { m.gate_begin(id, &ctx, now); gate_work.push(GateWork::Check { project: path.clone(), id, command: command.clone() }); }
                    crate::board::GateAct::Stopped(_) => { let action = m.gate_decide(id, crate::gate::End::StoppedEarly, None, &ctx, now); gate_work.push(GateWork::Act { project: path.clone(), id, action }); }
                }
            }
            gates_changed |= m.gates != before;
            if !m.gates.is_empty() { view.checks.insert(path.clone(), m.gates.clone()); }
            if !m.held.is_empty() { view.held.insert(path.clone(), m.held.iter().map(|h| h.id).collect()); }
            let r = m.resume_at();
            if !r.is_empty() { view.resume_at.insert(path.clone(), r); }
        }
        drop(mem);
        if gates_changed { self.board_checks_save(); }
        if queue_changed { self.board_auto_save(); }
        (view, starts, continues, gate_work)
    }

    /// The limit pause in effect right now, for a start the user just clicked.
    fn board_pause_now(&self) -> Option<crate::board::Pause> {
        let snap = self.snapshot.read().unwrap().clone();
        limits_pause(&snap.limits).filter(|_| now_ms() >= self.board_override.load(Ordering::Relaxed) as f64)
    }

    /// Paused on the limit: keep these starts for when it ends instead of starting them. False = not paused, go ahead.
    fn board_hold(&self, project: &str, ids: &[u32], mode: &Option<String>, model: &Option<String>) -> bool {
        if self.board_pause_now().is_none() { return false; }
        { let mut mem = self.board_mem.lock().unwrap();
          let m = mem.entry(project.to_string()).or_default();
          let at = crate::board::queue_time(self.board_pause_now());
          for id in ids { m.hold(crate::board::Held { id: *id, auto: false, mode: mode.clone(), model: model.clone(), at }); } }
        self.board_auto_save();
        self.poke();
        true
    }

    /// The board's auto-advance toggle. `mode` / `model` = what the stages it starts by itself run with.
    pub fn board_auto_set(&self, project: &str, on: bool, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        { let mut g = self.board_auto.lock().unwrap(); if on { g.insert(project.to_string(), (mode, model)); } else { g.remove(project); } }
        self.board_auto_save();
        self.poke();
    }

    /// Save `board-auto.json`: the toggles (`boards`) and the queue (`queue`: held starts and continue times per project) on the job worker.
    /// Never call it with the `board_mem` lock held.
    fn board_auto_save(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let all = self.board_auto.lock().unwrap().clone();
        let queue: serde_json::Map<String, Value> = self.board_mem.lock().unwrap().iter().filter_map(|(k, m)| {
            let (held, resume) = m.saved_queue();
            (!held.is_empty() || !resume.is_empty()).then(|| (k.clone(), queue_to_json(&held, &resume)))
        }).collect();
        self.job(move |_| write_json(&board_auto_file(), &json!({
            "boards": all.iter().map(|(k, v)| (k.clone(), json!({ "mode": v.0, "model": v.1 }))).collect::<serde_json::Map<String, Value>>(),
            "queue": queue,
        })));
    }

    /// "Start now anyway": ignore the limit pause until that limit resets (5 hours if the time isn't known).
    /// With no pause showing, the starts still queued for a reset go now (`board::override_until`).
    pub fn board_start_anyway(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let pause = self.board_pause_now();
        let until = { let mem = self.board_mem.lock().unwrap(); crate::board::override_until(pause, mem.values().flat_map(|m| m.held.iter()), now_ms()) };
        let Some(until) = until else { return };
        // Never shortens a pause that is already being ignored (a second click before the queue went).
        self.board_override.fetch_max(until as u64, Ordering::Relaxed);
        self.poke();
    }

    /// Forget the starts that were waiting for the pause to end.
    pub fn board_unhold(&self, project: &str) {
        if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.held.clear(); }
        self.board_auto_save();
        self.poke();
    }

    /// Save every step's check state (`board-checks.json`) on the job worker.
    fn board_checks_save(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let all: serde_json::Map<String, Value> = self.board_mem.lock().unwrap().iter().filter(|(_, m)| !m.gates.is_empty())
            .map(|(k, m)| (k.clone(), Value::Object(m.gates.iter().map(|(id, c)| (id.to_string(), check_to_json(c))).collect()))).collect();
        self.job(move |_| write_json(&board_checks_file(), &json!({ "projects": all })));
    }

    /// Start what the gate decided: a check runs on its own thread (the result comes back as a job), the rest is a job.
    fn board_gate_run(&self, w: GateWork) {
        match w {
            GateWork::Check { project, id, command } => {
                let me = self.me.clone();
                std::thread::spawn(move || {
                    // No check on a worktree step: nothing to run, it passes (the merge is what follows).
                    let r = if command.trim().is_empty() { crate::gate::CheckResult { outcome: crate::gate::Outcome::Exited(0), tail: String::new(), files: vec![] } }
                        else { crate::gate::run(&step_run_dir(&project, id), &command, crate::gate::CHECK_TIMEOUT) };
                    if let Some(b) = me.upgrade() { if !b.quitting.load(Ordering::Relaxed) { b.job(move |b| b.board_gate_result(&project, id, &command, r)); } }
                });
            }
            GateWork::Act { project, id, action } => self.job(move |b| b.board_gate_apply(&project, id, action)),
        }
    }

    /// A step's check finished: decide, record it, carry it out. Runs on the job worker.
    fn board_gate_result(&self, project: &str, id: u32, command: &str, result: crate::gate::CheckResult) {
        let files = self.snapshot.read().unwrap().boards.get(project).and_then(|b| b.step(id)).and_then(|s| s.files.clone());
        let action = {
            let mut mem = self.board_mem.lock().unwrap();
            let Some(m) = mem.get_mut(project).filter(|m| m.gates.contains_key(&id)) else { return };
            m.gate_decide(id, crate::gate::End::Finished, Some(result), &crate::board::GateCtx { effort: None, model: None, files: files.as_deref(), command }, now_ms())
        };
        self.board_checks_save();
        self.board_gate_apply(project, id, action);
    }

    /// Stop the automation on a step for the user, and say so.
    fn board_gate_pause(&self, project: &str, id: u32, why: &str) {
        if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.gate_pause(id, why, now_ms()); }
        self.board_checks_save();
        self.toast(format!("Board step {id} needs you: {why}"), true);
    }

    /// Carry out what `gate::decide` said about step `id` (job worker).
    fn board_gate_apply(&self, project: &str, id: u32, action: crate::gate::Action) {
        use crate::{board::Status, gate::Action as A};
        let board = crate::board::parse(&std::fs::read_to_string(crate::board::path_for(project)).unwrap_or_default());
        let Some(step) = board.step(id) else { return };
        // The plan limit holds every new start and every message the gate would send: the step waits for the user instead.
        if matches!(action, A::Fix { .. } | A::Retry { .. }) && self.board_pause_now().is_some() {
            self.board_gate_pause(project, id, "the plan limit is nearly used up; use \"Fix it\" or \"Re-run check\" when it has reset");
            return;
        }
        match action {
            A::Done => {
                // A worktree step is done once its branch is in the main tree. A conflict (or a tree that can't take the merge) stops here:
                // the step reopens if its chat had marked it [x], so nothing after it starts from a tree without its work.
                let blocked = if step.worktree {
                    // (A finished step whose worktree and branch were removed after its merge has nothing left to merge: "Re-run check" must not reopen it.)
                    match crate::worktree::merge_finished(std::path::Path::new(project), id, step.status == Status::Done) {
                        Ok(crate::worktree::Merged::Conflict(files)) => Some(format!("merging {} into the main tree conflicts in {}; resolve it (in {} or in the main tree), then use \"Re-run check\"",
                            crate::worktree::branch_name(id), files.join(", "), crate::worktree::dir(std::path::Path::new(project), id).display())),
                        Err(e) => Some(format!("merging {} failed: {e}; fix that, then use \"Re-run check\"", crate::worktree::branch_name(id))),
                        Ok(_) => None,
                    }
                } else { None };
                match blocked {
                    Some(why) => {
                        if step.status == Status::Done { if let Err(e) = crate::board::set_status(project, id, Status::Working) { self.toast(e, true); } }
                        self.board_gate_pause(project, id, &why);
                    }
                    None => {
                        if step.status != Status::Done { if let Err(e) = crate::board::set_status(project, id, Status::Done) { self.toast(e, true); } }
                        if step.worktree { self.toast(format!("Step {id}: {} merged into the main tree", crate::worktree::branch_name(id)), false); }
                    }
                }
            }
            A::Fix { prompt } => {
                let session = self.snapshot.read().unwrap().board_tasks.get(project).and_then(|t| t.get(&id)).and_then(|t| t.session.clone());
                match session.map(|sid| self.chat_send_now(Some(&sid), &prompt, &[], Some(&step_run_dir(project, id)), None, None, vec![], None, false)) {
                    None => self.board_gate_pause(project, id, "its chat isn't listed any more, so there is nobody to send the fix to"),
                    Some(Err(e)) => self.board_gate_pause(project, id, &format!("the fix could not be sent: {e}")),
                    // A step its chat had already marked [x] is open again until the check passes.
                    Some(Ok(_)) => if step.status != Status::Working { if let Err(e) = crate::board::set_status(project, id, Status::Working) { self.toast(e, true); } },
                }
            }
            A::Retry { effort, model } => {
                let (mode, auto_model) = self.board_auto.lock().unwrap().get(project).cloned().unwrap_or_default();
                let last = self.board_mem.lock().unwrap().get(project).and_then(|m| m.gates.get(&id)).map(|g| (g.command.clone(), g.result.clone()));
                let extra = match last {
                    Some((cmd, Some(r))) if !r.passed() => format!("An earlier attempt at this step did not pass its check `{cmd}`. Start from what is in the repo (git status, git diff) and don't redo finished work. Last check output:\n```\n{}\n```", r.tail),
                    _ => "An earlier attempt at this step stopped early. Start from what is in the repo (git status, git diff) and don't redo finished work.".to_string(),
                };
                if !self.board_start_now_e(project, &board, step, mode, model.or(auto_model), false, Some(effort), Some(&extra)) { self.board_gate_pause(project, id, "the retry could not be started"); }
            }
            A::Pause { reason } => self.board_gate_pause(project, id, &reason),
            A::WaitForSiblings => {}
        }
        self.poke();
        (self.repaint)();
    }

    /// "Re-run check": run step `id`'s check again now, with its fix rounds back (the dev board's and the phone's button).
    #[allow(dead_code)]
    pub fn board_check_rerun(&self, project: &str, id: u32) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let board = crate::board::parse(&std::fs::read_to_string(crate::board::path_for(&project)).unwrap_or_default());
            let Some(step) = board.step(id) else { return };
            // A worktree step with no check "re-runs" its merge.
            let Some(command) = board.check_for(id).map(String::from).or_else(|| step.worktree.then(String::new)) else { b.toast(format!("Step {id} has no check"), false); return };
            {
                let mut mem = b.board_mem.lock().unwrap();
                let m = mem.entry(project.clone()).or_default();
                m.gate_begin(id, &crate::board::GateCtx { effort: step.effort.as_deref(), model: None, files: step.files.as_deref(), command: &command }, now_ms());
                if let Some(g) = m.gates.get_mut(&id) { g.attempt.fixes = 0; }
            }
            b.board_checks_save();
            b.poke();
            b.board_gate_run(GateWork::Check { project, id, command });
        });
    }

    /// "Fix it": send the last failed check's output to the step's chat now.
    #[allow(dead_code)]
    pub fn board_check_fix(&self, project: &str, id: u32) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let prompt = {
                let mut mem = b.board_mem.lock().unwrap();
                let Some(g) = mem.get_mut(&project).and_then(|m| m.gates.get_mut(&id)) else { return };
                let Some(r) = g.result.as_ref().filter(|r| !r.passed()) else { return };
                let p = crate::gate::fix_prompt(&g.command, r, (g.attempt.fixes + 1).min(crate::gate::MAX_FIX_ROUNDS));
                g.attempt.fixes += 1;
                g.phase = crate::board::CheckPhase::Fixing;
                p
            };
            b.board_checks_save();
            b.board_gate_apply(&project, id, crate::gate::Action::Fix { prompt });
        });
    }

    /// Feed for the open session. Returns a change key so the UI only repaints when something moved.
    fn build_feed(&self) -> String {
        let Some(id) = self.selected.lock().unwrap().clone() else { return String::new() };
        let sum = self.transcripts.lock().unwrap().summarize(&id, 400, 6000);
        let chat = self.chats.get(&id);
        let live = match &chat { Some(c) => c.lock().unwrap().alive, None => self.live_ids.lock().unwrap().contains(&id) };
        let subagents = self.transcripts.lock().unwrap().subagents(&id, live, true);
        let cv = chat.as_ref().map(|c| { let g = c.lock().unwrap(); ChatView {
            alive: g.alive, busy: g.busy, draft: g.draft.clone(), pending: g.pending.clone(), error: g.error.clone(), permission_mode: g.permission_mode.clone(), queued: g.queue.len(), model: g.model.clone() } });
        let chat_model = chat.as_ref().and_then(|c| c.lock().unwrap().model.clone());
        let model = cv.as_ref().filter(|c| c.alive).and(chat_model.clone())
            .or(sum.as_ref().and_then(|s| s.model.clone())).or(chat_model).or(session_status_line(&id).and_then(|s| s.model));
        let key = format!("{id}|{}|{}|{:?}|{}|{}",
            sum.as_ref().map_or(0.0, |s| s.mtime), sum.as_ref().map_or(0, |s| s.feed.len()),
            cv.as_ref().map(|c| (c.alive, c.busy, c.draft.len(), c.pending.len(), c.error.clone(), c.queued)),
            subagents.iter().map(|a| format!("{}{}{:?}", a.state, a.mtime, a.last_activity)).collect::<String>(), model.clone().unwrap_or_default());
        let mut fk = self.feed_key.lock().unwrap();
        if *fk == key { return key; }
        let version = self.feed.read().unwrap().version + 1;
        let stats = self.transcripts.lock().unwrap().stats(&id);
        let fv = FeedView { session_id: id, feed: sum.map(|s| s.feed.clone()).unwrap_or_default(), chat: cv, model, subagents, stats, version };
        *self.feed.write().unwrap() = Arc::new(fv);
        *fk = key.clone();
        key
    }

    // ---------- titles ----------
    fn want_title(&self, id: &str, sum: &Summary) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let up = self.transcripts.lock().unwrap().prompts(&sum.file);
        let ai = sum.ai_title.clone().or(up.ai_title.clone());
        let custom = sum.custom_title.clone().or(up.custom_title.clone());
        let mut t = self.titles.lock().unwrap();
        if t.queue.iter().any(|q| q.0 == id) { return; }
        let entry = t.entry(id);
        if ai.is_some() && entry.is_null() { return; } // Claude Code already named it
        if let Some(c) = &custom {
            let hist: Vec<&str> = entry["history"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
            let meta = chat_meta(id);
            if !hist.contains(&c.as_str()) && Some(c.as_str()) != vstr(&meta, "firstName") && Some(c.as_str()) != vstr(&meta, "name") { return; } // you named it
        }
        if up.count == 0 || !sum.feed.iter().any(|f| f.kind == FeedKind::Claude) { return; }
        let step = title_step(up.count);
        if step as u64 <= entry["step"].as_u64().unwrap_or(0) || entry["failedAt"].as_f64().unwrap_or(0.0) > now_ms() - 600e3 { return; }
        let mut asked: Vec<String> = vec![];
        for p in up.first.iter().chain(up.last.iter()) { if !asked.contains(p) { asked.push(p.clone()); } }
        let mut lines: Vec<String> = asked.into_iter().map(|p| format!("User: {p}")).collect();
        lines.extend(last_replies(sum, 3).into_iter().map(|r| format!("Claude: {r}")));
        t.queue.push((id.to_string(), step, lines.join("\n")));
        drop(t);
        self.pump_titles();
    }

    fn pump_titles(&self) {
        let mut t = self.titles.lock().unwrap();
        if t.busy || t.queue.is_empty() { return; }
        let (id, step, convo) = t.queue[0].clone();
        t.busy = true;
        drop(t);
        let me = self.arc();
        std::thread::spawn(move || {
            let res = (|| -> Option<String> {
                let mut c = claude_cmd();
                c.args(["-p", "--model", "haiku", "--tools", "", "--strict-mcp-config", "--setting-sources", "",
                    "--disable-slash-commands", "--no-session-persistence", "--effort", "low", "--system-prompt",
                    "You name chat conversations. Given a conversation, reply with ONLY a short title (2-6 words, no quotes, no trailing period) describing what it is currently about. Prefer the most recent topic if it changed."])
                    .current_dir(std::env::temp_dir());
                let (ok, stdout, _) = run_timeout(c, Some(format!("Conversation:
{convo}

Title:")), 60)?;
                if !ok { return None; }
                let text = String::from_utf8_lossy(&stdout).into_owned();
                let line = text.lines().map(str::trim).filter(|l| !l.is_empty()).last()?.to_string();
                let t = clip(&line, 60);
                let t = t.trim_matches(|c: char| "\"'#*. ".contains(c)).to_string();
                if t.is_empty() || t.to_lowercase().starts_with("error") || t.to_lowercase().starts_with("api error") { None } else { Some(t) }
            })();
            let mut tl = me.titles.lock().unwrap();
            let prev = tl.mine.get(&id).cloned().unwrap_or(json!({}));
            if !tl.mine.is_object() { tl.mine = json!({}); }
            match res {
                Some(title) => {
                    let mut hist: Vec<Value> = prev["history"].as_array().cloned().unwrap_or_default();
                    if let Some(n) = vstr(&chat_meta(&id), "name") { hist.push(json!(n)); }
                    hist.push(json!(title));
                    let n = hist.len(); let hist: Vec<Value> = hist.into_iter().skip(n.saturating_sub(12)).collect();
                    tl.mine[&id] = json!({ "title": title, "step": step, "at": now_ms(), "history": hist });
                    if let Some(c) = me.chats.get(&id) { c.lock().unwrap().name = Some(title.clone()); }
                    if chat_meta(&id).get("name").is_some() { chat_meta_set(&id, json!({ "name": title })); }
                }
                None => { let mut p = prev; if !p.is_object() { p = json!({}); } p["failedAt"] = json!(now_ms()); tl.mine[&id] = p; }
            }
            write_json(&titles_file(), &tl.mine);
            tl.queue.retain(|q| q.0 != id);
            tl.busy = false;
            drop(tl);
            me.pump_titles();
            me.poke();
        });
    }

    // ---------- Fable weekly limit ----------
    fn maybe_check_fable(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let seen = plan_limits().fable_seen_at.unwrap_or(0.0);
        let last_try = self.fable.lock().unwrap().2;
        if now_ms() - seen > 30.0 * 60e3 && now_ms() - last_try > 30.0 * 60e3 { self.check_fable(); }
    }

    /// Smallest possible Fable request (~800 tokens): its stream reports Fable's weekly window.
    pub fn check_fable(&self) -> Option<String> {
        {
            let mut f = self.fable.lock().unwrap();
            if f.0 { return None; }
            *f = (true, None, now_ms());
        }
        self.poke();
        let mut c = claude_cmd();
        c.args(["-p", "--output-format", "stream-json", "--verbose", "--model", "fable", "--tools", "",
            "--system-prompt", "Reply with: ok", "--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands",
            "--no-session-persistence", "--effort", "low", "ok"]).current_dir(std::env::temp_dir());
        let out = run_timeout(c, None, 90);
        let mut err = None;
        let mut got = false;
        match out {
            None => err = Some("Couldn't start claude".into()),
            Some((_, stdout, stderr)) => { if stderr == b"timed out" { err = Some("Timed out".into()); } for line in String::from_utf8_lossy(&stdout).lines() {
                let Ok(m) = serde_json::from_str::<Value>(line) else { continue };
                if vstr(&m, "type") == Some("rate_limit_event") { let w = &m["rate_limit_info"]["unifiedWindows"]; if !w.is_null() { save_stream_limits(w); got = true; } }
                if vstr(&m, "type") == Some("result") && m["is_error"].as_bool() == Some(true) { err = Some(clip(vstr(&m, "result").unwrap_or("error"), 200)); }
            } }
        }
        if !got && err.is_none() { err = Some("No limit info came back".into()); }
        { let mut f = self.fable.lock().unwrap(); f.0 = false; f.1 = err.clone(); }
        self.poke();
        err
    }

    // ---------- actions (called from the UI thread; slow work goes to threads) ----------
    fn is_live_elsewhere(&self, id: &str) -> bool {
        if self.chats.get(id).is_some_and(|c| c.lock().unwrap().alive) { return false; }
        fs::read_dir(sessions_dir()).into_iter().flatten().flatten().any(|e| {
            read_json(&e.path()).is_some_and(|s| vstr(&s, "sessionId") == Some(id) && pid_alive(s["pid"].as_u64().unwrap_or(0) as u32))
        })
    }

    /// `model` / `add_dirs` None = what this chat used last time (chat-meta), else Claude Code's default / none.
    fn start_chat(&self, id: &str, resume: bool, cwd: &str, name: Option<String>, mode: Option<String>, model: Option<String>, add_dirs: Option<Vec<String>>) -> Result<ChatRef, String> {
        let meta = chat_meta(id);
        let mode = mode.or(vstr(&meta, "permissionMode").map(Into::into)).unwrap_or_else(|| "auto".into());
        let name = name.or(vstr(&meta, "name").map(Into::into));
        let model = model.or(vstr(&meta, "model").map(Into::into)).filter(|m| !m.is_empty());
        let effort = vstr(&meta, "effort").filter(|e| !e.is_empty()).map(String::from);
        let add_dirs: Vec<String> = add_dirs.unwrap_or_else(|| meta_dirs(&meta)).into_iter().filter(|d| is_dir(d) && !same_path(d, cwd)).collect();
        chat_meta_set(id, json!({ "permissionMode": mode, "name": name, "cwd": cwd, "model": model.clone().unwrap_or_default(), "addDirs": add_dirs }));
        // Set once when a board step starts the chat (`chat_send_now`); every resume runs as the same agent.
        let agent = vstr(&meta, "agent").filter(|a| !a.is_empty()).map(String::from);
        let (on_change, on_remap) = self.chat_hooks();
        self.chats.start(StartOpts { session_id: id.into(), resume, cwd: cwd.into(), name, permission_mode: mode, model, effort, add_dirs, agent, on_remap: Some(on_remap) }, on_change)
    }

    /// What a chat calls when it changes / when its session id is remapped.
    fn chat_hooks(&self) -> (Arc<dyn Fn() + Send + Sync>, OnRemap) {
        let repaint = self.repaint.clone();
        let me = self.me.clone();
        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { if let Some(b) = me.upgrade() { b.feed_key.lock().unwrap().clear(); } repaint(); });
        let me = self.me.clone();
        let on_remap: OnRemap = Arc::new(move |old: &str, new: &str| { if let Some(b) = me.upgrade() { b.on_remap(old, new); } });
        (on_change, on_remap)
    }

    /// Dashboard start: find the chat hosts still running (`hosts/*.json`), drop the files of dead ones, and reattach
    /// the rest as dashboard chats with their saved chat-meta (name, mode, model, folders; the board step is read from
    /// chat-meta by `build_state` as for any chat). Runs on the state thread before its first rebuild.
    fn reattach_hosts(&self) {
        let dir = crate::chathost::hosts_dir();
        for h in crate::chat::scan_hosts(&dir, &pid_alive, &crate::chat::ping_host) {
            let Some(hc) = h.chat.clone() else { eprintln!("chat host {} runs a chat that can't be identified; left alone", h.host_id); continue };
            if self.chats.get(&hc.session_id).is_some() { continue; }
            let meta = chat_meta(&hc.session_id);
            let cwd = vstr(&meta, "cwd").filter(|c| !c.is_empty()).map(String::from).unwrap_or_else(|| hc.cwd.clone());
            let mode = vstr(&meta, "permissionMode").map(String::from).or(hc.permission_mode.clone()).unwrap_or_else(|| "auto".into());
            let model = vstr(&meta, "model").map(String::from).or(hc.model.clone()).filter(|m| !m.is_empty());
            let add_dirs: Vec<String> = meta_dirs(&meta).into_iter().filter(|d| !same_path(d, &cwd)).collect();
            let (on_change, on_remap) = self.chat_hooks();
            let opts = StartOpts { session_id: hc.session_id.clone(), resume: true, cwd, name: vstr(&meta, "name").map(Into::into), permission_mode: mode, model, effort: vstr(&meta, "effort").filter(|e| !e.is_empty()).map(String::from), add_dirs, agent: vstr(&meta, "agent").filter(|a| !a.is_empty()).map(String::from), on_remap: Some(on_remap) };
            self.chats.reattach(&dir, &h, hc, opts, on_change);
        }
    }

    /// Claude reported a different session id than the one we started the chat with: follow it.
    fn on_remap(&self, old: &str, new: &str) {
        { let mut m = self.phone_remap.lock().unwrap(); if m.len() > 500 { m.clear(); } m.insert(old.to_string(), new.to_string()); }
        { let mut q = self.select_queue.lock().unwrap(); for x in q.iter_mut() { if x == old { *x = new.to_string(); } } }
        let was_selected = { let mut sel = self.selected.lock().unwrap(); if sel.as_deref() == Some(old) { *sel = Some(new.to_string()); true } else { false } };
        if was_selected { self.select_queue.lock().unwrap().push(new.to_string()); }
        self.links.lock().unwrap().rename_chat(old, new);
        { let mut t = self.link_told.lock().unwrap(); *t = t.drain().map(|(a, b)| (if a == old { new.to_string() } else { a }, if b == old { new.to_string() } else { b })).collect(); }
        { let mut p = self.plans.lock().unwrap(); if p.projects.values().flat_map(|m| m.values()).flatten().any(|x| x.chat.as_deref() == Some(old)) { Arc::make_mut(&mut p).rename_chat(old, new); } }
        self.save_links(); self.save_plans();
        // Carry the chat's name/mode over to the new id (no locks held here).
        let meta = chat_meta(old);
        if meta.as_object().is_some_and(|m| !m.is_empty()) && chat_meta(new).as_object().is_none_or(|m| m.is_empty()) { chat_meta_set(new, meta); }
        self.feed_key.lock().unwrap().clear();
        self.poke();
        (self.repaint)();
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

    /// Send a message: to a running chat, by resuming a session here, or as a brand-new chat (session_id None).
    /// Returns at once; the work runs on the action worker. A new chat's id arrives via `take_select`,
    /// and a failure via `take_failed_sends` plus an error toast.
    /// `add_dirs`: extra folders for a brand-new chat (ignored for existing ones).
    pub fn chat_send(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, draft_key: &str) {
        self.chat_send_e(session_id, text, images, cwd, mode, model, add_dirs, None, draft_key)
    }

    /// Like `chat_send`, with the effort level picked for a new chat.
    pub fn chat_send_e(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, effort: Option<String>, draft_key: &str) {
        self.chat_send_area(session_id, text, images, cwd, mode, model, add_dirs, effort, String::new(), draft_key)
    }

    /// `chat_send_e` that also files a brand-new chat under `area` (of project `cwd`) once it has started: the area goes with
    /// this very send, so no other chat started at the same moment can take it.
    pub fn chat_send_area(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, effort: Option<String>, area: String, draft_key: &str) {
        let (sid, orig, cwd, key) = (session_id.map(String::from), text.to_string(), cwd.map(String::from), draft_key.to_string());
        self.job(move |b| match b.chat_send_now_e(sid.as_deref(), &orig, &images, cwd.as_deref(), mode, model, add_dirs, None, effort, true) {
            Ok(id) => {
                if sid.is_none() && !area.is_empty() { if let Some(p) = cwd.as_deref() { b.chat_set_topic(&id, p, &area); } }
                b.user_spoke(&id); (b.repaint)() // a new chat's id is already in select_queue
            }
            Err(e) => {
                b.failed_sends.lock().unwrap().push((key, orig, images));
                b.toast(e, true);
                (b.repaint)();
            }
        });
    }

    /// Set a board step's status (the checkbox). One-line edit of the file on the job worker.
    pub fn board_set(&self, project: &str, id: u32, status: crate::board::Status) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| { if let Err(e) = crate::board::set_status(&project, id, status) { b.toast(e, true); } b.poke(); });
    }

    /// Take step `id` off the board (its heading and body are removed from BOARD.md).
    pub fn board_delete(&self, project: &str, id: u32) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| { match crate::board::delete_step(&project, id) { Ok(()) => board_detach(b, &project), Err(e) => b.toast(e, true) } b.poke(); });
    }

    /// Take every step (or only the finished ones) off the board.
    pub fn board_clear(&self, project: &str, only_done: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| { match crate::board::clear_steps(&project, only_done) { Ok(()) => board_detach(b, &project), Err(e) => b.toast(e, true) } b.poke(); });
    }

    /// Resolve a step that's stuck or half done: open a new chat that checks what's really finished, completes the rest,
    /// and ticks the step off. Works even while another chat is still on the step (the new chat takes over the step's link).
    pub fn board_resolve(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>) { self.board_resolve_sel(project, id, mode, model, true) }
    /// `select` = open the new chat on the PC (false for the phone: it must not move the PC window's selection).
    pub fn board_resolve_sel(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>, select: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let raw = std::fs::read_to_string(crate::board::path_for(&project)).unwrap_or_default();
            let board = crate::board::parse(&raw);
            let Some(step) = board.step(id) else { b.toast(format!("Step {id} isn't on the board any more"), true); return };
            let rel = crate::board::REL_PATH;
            let text = format!("Resolve board step {id}: {}\n\n{}\n\n---\nThis step of the project board ({rel}) is stuck or half done, and another chat may still be working on it. \
                Your job is to get it resolved: look at the repo (git status, git log, the files this step names) and check what is really finished. \
                If another chat is editing the same files right now, don't undo its work: finish only what is missing. Complete what is left and verify it. \
                When the step is truly done, change its heading in {rel} to `## [x] {id}.`. {}",
                step.title, if step.body.is_empty() { "(No details were written for this step.)" } else { &step.body }, crate::board::UNFINISHED);
            match b.chat_send_now(None, &text, &[], Some(&project), mode, model, vec![], b.step_agent(&project, step), select) {
                Ok(sid) => {
                    chat_meta_set(&sid, json!({ "boardStep": id, "boardGone": false }));
                    let remapped = b.phone_remap.lock().unwrap().get(&sid).cloned();
                    if let Some(n) = remapped.as_ref() { chat_meta_set(n, json!({ "boardStep": id, "boardGone": false })); }
                    let stage = board.stage_of(id).and_then(|i| board.stages.get(i)).map(|s| s.title.as_str()).unwrap_or("");
                    b.file_step_chat(&project, step, stage, &sid, remapped.as_deref());
                    if step.status == crate::board::Status::Todo { if let Err(e) = crate::board::set_status(&project, id, crate::board::Status::Working) { b.toast(e, true); } }
                }
                Err(e) => b.toast(e, true),
            }
            (b.repaint)();
        });
    }

    /// Start a new chat in `project` that works on board step `id`; marks the step in progress once the chat is running.
    pub fn board_start(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) || self.board_hold(project, &[id], &mode, &model) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let raw = std::fs::read_to_string(crate::board::path_for(&project)).unwrap_or_default();
            let board = crate::board::parse(&raw);
            let Some(step) = board.step(id) else { b.toast(format!("Step {id} isn't on the board any more"), true); return };
            // A second tap (PC, phone) while the first start was still on its way: the file already says [~] by now (jobs run in order).
            let busy = b.snapshot.read().unwrap().board_tasks.get(&project).and_then(|t| t.get(&id)).is_some_and(|t| matches!(t.state, crate::board::TaskState::Running | crate::board::TaskState::NeedsYou));
            if step.status != crate::board::Status::Todo || busy { b.toast(format!("Step {id} is already started"), false); return; }
            b.board_start_now(&project, &board, step, mode, model, true);
            (b.repaint)();
        });
    }

    /// Start a chat for each of these steps at once (a whole stage: "Start stage"). Steps that aren't "to do" any more are skipped.
    /// While the limit pause is on they wait for it to end instead (`board_hold`).
    pub fn board_start_many(&self, project: &str, ids: Vec<u32>, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) || self.board_hold(project, &ids, &mode, &model) { return; }
        self.board_start_job(project, ids.into_iter().map(|id| (id, mode.clone(), model.clone())).collect(), true);
    }

    /// Start a chat for each `(step, mode, model)`, pause or not. `loud` = say so when the board file can't be used.
    fn board_start_job(&self, project: &str, list: Vec<(u32, Option<String>, Option<String>)>, loud: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let raw = std::fs::read_to_string(crate::board::path_for(&project)).unwrap_or_default();
            let board = crate::board::parse(&raw);
            if let Some(e) = board.errors.first() { if loud { b.toast(format!("Board file needs fixing first: {e}"), true); } return; }
            // Not the ones a chat is already on: the heading turns [~] a moment after its chat starts.
            let busy = |id: u32| b.snapshot.read().unwrap().board_tasks.get(&project).and_then(|t| t.get(&id)).is_some_and(|t| matches!(t.state, crate::board::TaskState::Running | crate::board::TaskState::NeedsYou));
            // Two steps that share files never start in the same batch: the one earlier in the list goes, the other waits its turn on the board.
            // A clicked batch ("Start stage", the phone's stage/run, which pick by stage) also skips steps whose files a started step holds;
            // auto starts were already judged on the board, and a "Start anyway" held through a pause must still go.
            let mut started: Vec<u32> = vec![];
            for (id, mode, model) in list {
                let Some(step) = board.step(id).filter(|s| s.status == crate::board::Status::Todo && !busy(s.id)) else { continue };
                let active = |y: u32| started.contains(&y) || (loud && (busy(y) || board.step(y).is_some_and(|s| s.status == crate::board::Status::Working)));
                if let Some((y, f)) = board.holders_with(id, &active, &|_| false).into_iter().next() {
                    if loud { b.toast(format!("Step {id} waits on {y}: {f}"), false); }
                    continue;
                }
                b.board_start_now(&project, &board, step, mode, model, false);
                started.push(id);
            }
            (b.repaint)();
        });
    }

    /// Carry on with a step whose chat stopped (failed, hit the limit, or finished without marking it done): same chat, so it keeps what it did.
    /// A step whose chat the dashboard no longer lists gets a new one.
    pub fn board_retry(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let raw = std::fs::read_to_string(crate::board::path_for(&project)).unwrap_or_default();
            let board = crate::board::parse(&raw);
            let Some(step) = board.step(id) else { b.toast(format!("Step {id} isn't on the board any more"), true); return };
            let session = b.snapshot.read().unwrap().board_tasks.get(&project).and_then(|t| t.get(&id)).and_then(|t| t.session.clone());
            match session {
                Some(sid) => {
                    let text = format!("Carry on with board step {id} ({}) from where you stopped. {} {}", step.title, done_clause(&board, id), crate::board::UNFINISHED);
                    match b.chat_send_now(Some(&sid), &text, &[], Some(&step_run_dir(&project, id)), None, None, vec![], None, false) {
                        Ok(_) => if step.status != crate::board::Status::Working { if let Err(e) = crate::board::set_status(&project, id, crate::board::Status::Working) { b.toast(e, true); } },
                        Err(e) => b.toast(e, true),
                    }
                }
                None => b.board_start_now(&project, &board, step, mode, model, false),
            }
            (b.repaint)();
        });
    }

    /// Start a new chat on one step and mark it in progress. Runs on the job worker; `select` opens the chat.
    fn board_start_now(&self, project: &str, board: &crate::board::Board, step: &crate::board::Step, mode: Option<String>, model: Option<String>, select: bool) {
        self.board_start_now_e(project, board, step, mode, model, select, None, None);
    }

    /// `board_start_now` with an effort that replaces the step's own (the gate's retry one level up) and a note for the chat. False = it didn't start.
    #[allow(clippy::too_many_arguments)]
    fn board_start_now_e(&self, project: &str, board: &crate::board::Board, step: &crate::board::Step, mode: Option<String>, model: Option<String>, select: bool, effort: Option<String>, extra: Option<&str>) -> bool {
        let stage = board.stage_of(step.id).and_then(|i| board.stages.get(i)).map(|s| s.title.as_str()).unwrap_or("");
        let (id, rel) = (step.id, crate::board::REL_PATH);
        let text = format!("Board step {id}: {}\n\n{}\n\n---\nThis is step {id} of the project board ({rel}). Do this step only. {} {}{}",
            step.title, if step.body.is_empty() { "(No details were written for this step: work it out from the title and the rest of the board.)" } else { &step.body }, done_clause(board, id), crate::board::UNFINISHED,
            extra.map(|e| format!("\n\n{e}")).unwrap_or_default());
        let gate_retry = effort.is_some();
        // A `Worktree: yes` step runs in its own worktree (made now, or reused); where that can't be done the step doesn't start.
        let dir = match step_dir(project, step) { Ok(d) => d, Err(e) => { self.toast(format!("Step {id} can't start in a worktree: {e}"), true); return false; } };
        let text = if step.worktree { format!("{text}\n\nThe main project folder is {project}; its board file ({rel}) is there, not here.") } else { text };
        match self.chat_send_now_e(None, &text, &[], Some(&dir), mode, model, vec![], self.step_agent(project, step), effort.or(step.effort.clone()), select) {
            // Only after the chat started: a failed start mustn't leave the step "in progress" with nothing running.
            Ok(sid) => {
                // Only the gate's own retry (it passes an effort) continues the gate; any other start begins the step afresh.
                if !gate_retry { if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.gate_reset(id); } self.board_checks_save(); }
                // Link the chat to its step (the board's "Open chat"). If init already remapped the id, tag the new one too.
                chat_meta_set(&sid, json!({ "boardStep": id, "boardGone": false }));
                let remapped = self.phone_remap.lock().unwrap().get(&sid).cloned();
                if let Some(n) = remapped.as_ref() { chat_meta_set(n, json!({ "boardStep": id, "boardGone": false })); }
                if let Err(e) = crate::board::set_status(project, id, crate::board::Status::Working) { self.toast(e, true); }
                // File it: the step's `Area:` line, else the stage title's best match, else General. A step without a line is flagged.
                self.file_step_chat(project, step, stage, &sid, remapped.as_deref());
                true
            }
            Err(e) => { self.toast(e, true); false }
        }
    }

    /// The agent a step's new chat runs as: the one picked on the dev board, else the step's `Agent:` line.
    /// A name that isn't one of the project's agents is dropped (the chat starts as plain Claude) rather than failing the start.
    fn step_agent(&self, project: &str, step: &crate::board::Step) -> Option<String> {
        let picked = self.board_agent.lock().unwrap().get(&(project.to_string(), step.id)).cloned();
        picked.or(step.agent.clone()).filter(|a| !a.is_empty() && crate::board::agents(project).contains(a))
    }

    /// The agent picked on the dev board for step `id` (None = the step's suggestion, "" = no agent).
    pub fn board_agent(&self, project: &str, id: u32) -> Option<String> { self.board_agent.lock().unwrap().get(&(project.to_string(), id)).cloned() }

    /// Pick the agent step `id` starts with; None goes back to the step's suggestion.
    pub fn board_set_agent(&self, project: &str, id: u32, agent: Option<String>) {
        let mut g = self.board_agent.lock().unwrap();
        match agent { Some(a) => { g.insert((project.to_string(), id), a); } None => { g.remove(&(project.to_string(), id)); } }
    }

    /// Start a new chat that turns `goal` into board steps (it writes the file; it doesn't do the work).
    pub fn board_plan(&self, project: &str, goal: &str, mode: Option<String>, model: Option<String>) { self.board_plan_sel(project, goal, mode, model, true) }
    pub fn board_plan_sel(&self, project: &str, goal: &str, mode: Option<String>, model: Option<String>, select: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let exists = crate::board::path_for(project).exists();
        let text = format!("Plan this as steps on the project board, for work that will take several sessions. Don't start the work itself.\n\n{goal}\n\n---\n{}\n{}",
            crate::board::FORMAT,
            if exists { "The board already exists: keep its steps, numbers, statuses and any stage headings exactly as they are, and add the new steps after them, numbered on from its highest step number. Every new step gets its `Files:` line. A new step that can run alongside a stage in which nothing has started yet (every step [ ]) goes into that stage; the rest go in new stages, as few as possible." } else { "Create BOARD.md." });
        let project = project.to_string();
        self.job(move |b| {
            let agents = crate::board::agents(&project);
            let text = if agents.is_empty() { format!("{text}\nThis project has no Claude Code agents: write no `Agent:` lines.") }
                else { format!("{text}\nAgents a step can suggest with an `Agent:` line (only these): {}.", agents.join(", ")) };
            if let Err(e) = b.chat_send_now(None, &text, &[], Some(&project), mode, model, vec![], None, select) { b.toast(e, true); }
            (b.repaint)();
        });
    }

    /// "Regroup": a chat that moves the board's not-started steps into as few stages as possible, so they run at the same time.
    pub fn board_regroup(&self, project: &str, mode: Option<String>, model: Option<String>) { self.board_regroup_sel(project, mode, model, true) }
    pub fn board_regroup_sel(&self, project: &str, mode: Option<String>, model: Option<String>, select: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let text = format!("Regroup the open steps of this project's BOARD.md so that steps which can run at the same time share a stage. Don't start the work itself.

Rules: only steps marked [ ] move. An open step never moves into a stage that holds a [x] or [~] step (the board would never start it there): it goes into the stages after the last started one. Steps marked [x] or [~], their stages and their order stay exactly as they are, and so do every step's number, title, text and status, except that each open step gets a correct `Files:` line and `Needs:` line. Read each open step (and enough of the code it points at) to know which files it will edit and which earlier step's result it needs. Write the files as its `Files:` line (only comma-separated paths; replace a `Files:` line that has words or notes in it, and keep those notes on another line) and the steps whose result it uses as its `Needs:` line (only those: sharing files is not a need). Then put every open step in the earliest stage it can run in: later only when it needs the finished result of another open step, or edits a file a step of that stage also edits. Rewrite the `# Stage <n>: <title>` headings of the open part to match (as few stages as possible, numbered on from the last started stage; a board without stage headings gets them for the open part only). Write BOARD.md in one edit after re-reading it. When two steps only collide on one shared file and are otherwise independent, say so in your report instead of splitting them. End with the new stages, and for each one-step stage what it waits on.

---
{}", crate::board::FORMAT);
        let project = project.to_string();
        self.job(move |b| {
            if let Err(e) = b.chat_send_now(None, &text, &[], Some(&project), mode, model, vec![], None, select) { b.toast(e, true); }
            (b.repaint)();
        });
    }

    fn chat_send_now(&self, session_id: Option<&str>, text: &str, images: &[crate::attach::Image], cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, agent: Option<String>, select: bool) -> Result<String, String> {
        self.chat_send_now_e(session_id, text, images, cwd, mode, model, add_dirs, agent, None, select)
    }

    /// `effort`: `--effort` level for a brand-new chat (None / empty = Claude Code's default); existing chats keep their saved one.
    fn chat_send_now_e(&self, session_id: Option<&str>, text: &str, images: &[crate::attach::Image], cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, agent: Option<String>, effort: Option<String>, select: bool) -> Result<String, String> {
        let text = text.trim();
        if text.is_empty() && images.is_empty() { return Err("Type a message first".into()); }
        let existing = session_id.and_then(|id| self.chats.get(id));
        let chat = match (session_id, existing) {
            (Some(id), Some(c)) if c.lock().unwrap().alive => {
                // Folders changed while Claude was mid-turn: they only apply at launch, so restart before this message.
                let stale = { let g = c.lock().unwrap(); g.add_dirs != meta_dirs(&chat_meta(id)).into_iter().filter(|d| is_dir(d) && !same_path(d, &g.cwd)).collect::<Vec<_>>() };
                if stale && !is_mid_turn(&c) { self.restart_chat(id, &c)? } else { c }
            }
            (Some(id), prev) => {
                if self.is_live_elsewhere(id) { return Err("That session is still open in another window. Reply there or use the claude.ai link.".into()); }
                let snap = self.snapshot.read().unwrap().clone();
                let known = snap.sessions.iter().find(|s| s.session_id == id);
                let cwd = cwd.map(String::from).or(known.map(|k| k.cwd.clone())).unwrap_or_default();
                if !is_dir(&cwd) { return Err("Folder not found for this session".into()); }
                let (prev_name, prev_mode) = match &prev { Some(p) => { let g = p.lock().unwrap(); (g.name.clone(), Some(g.permission_mode.clone())) } None => (None, None) };
                let name = prev_name.or(vstr(&chat_meta(id), "name").map(Into::into)).or(known.map(|k| k.name.clone()));
                self.start_chat(id, true, &cwd, name, mode.or(prev_mode), None, None)?
            }
            (None, _) => {
                let cwd = cwd.unwrap_or("");
                if !is_dir(cwd) { return Err("Pick a project folder".into()); }
                let id = new_uuid();
                // `start_chat` reads the agent from chat-meta, so resumes keep it too.
                if let Some(a) = agent.filter(|a| !a.is_empty()) { chat_meta_set(&id, json!({ "agent": a })); }
                if let Some(e) = effort.filter(|e| !e.is_empty()) { chat_meta_set(&id, json!({ "effort": e })); }
                self.start_chat(&id, false, cwd, None, mode, model, Some(add_dirs))?
            }
        };
        // Linked chats learn once how to reach their peer: the note rides on the next prompt.
        let (note, told) = session_id.map(|id| self.link_note(id)).unwrap_or_default();
        let (id, first_name) = {
            let mut g = chat.lock().unwrap();
            // Like the Claude app: an unnamed chat takes its title from your first message.
            let first_name = if g.name.is_none() {
                let n = if text.is_empty() { if images.len() > 1 { format!("{} images", images.len()) } else { "Image".into() } } else { clip(text, 48) };
                g.name = Some(n.clone()); Some(n)
            } else { None };
            g.send(crate::attach::content(&format!("{note}{text}"), images))?;
            // Queue a new chat for selection under its lock: a remap swaps the id under this lock too,
            // so either we read the new id or on_remap rewrites our queued old one.
            if session_id.is_none() && select { self.select_queue.lock().unwrap().push(g.session_id.clone()); }
            (g.session_id.clone(), first_name)
        };
        if !told.is_empty() { self.link_told.lock().unwrap().extend(told); }
        // File write only after the chat lock is released.
        if let Some(n) = first_name { chat_meta_set(&id, json!({ "name": n, "firstName": n })); }
        self.feed_key.lock().unwrap().clear();
        self.poke();
        Ok(id)
    }

    pub fn chat_answer(&self, id: &str, request_id: &str, allow: bool, always: bool, message: Option<&str>) {
        let r = match self.chats.get(id) { Some(c) => c.lock().unwrap().answer(request_id, allow, always, message), None => Err("That request is no longer waiting".into()) };
        if let Err(e) = r { self.toast(e, true); }
        // The main loop rebuilds the feed first when poked, so the card clears without waiting on build_state.
        self.feed_key.lock().unwrap().clear();
        self.poke();
    }

    pub fn chat_interrupt(&self, id: &str) {
        if let Some(c) = self.chats.get(id) { c.lock().unwrap().interrupt(); self.toast("Stopping…", false); }
    }

    /// `/now`: stop the current turn and send this message next (the interrupted turn's result releases it).
    /// Not busy: same as a normal send.
    pub fn chat_send_now_interrupting(&self, id: &str, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, draft_key: &str) {
        if let Some(c) = self.chats.get(id) {
            let mut g = c.lock().unwrap();
            if g.alive && g.busy { g.interrupt(); }
        }
        self.chat_send(Some(id), text, images, cwd, None, None, vec![], draft_key);
    }

    pub fn busy_chat_count(&self) -> usize { self.chats.all().iter().filter(|c| c.lock().unwrap().busy).count() }

    /// Interrupt every chat that is mid-turn (queued messages are dropped, like a single Stop).
    pub fn chat_interrupt_all(&self) {
        let mut n = 0;
        for c in self.chats.all() {
            let mut g = c.lock().unwrap();
            if g.busy { g.interrupt(); n += 1; }
        }
        self.toast(if n == 0 { "No chat is working".to_string() } else { format!("Pausing {n} chat{}…", if n == 1 { "" } else { "s" }) }, false);
        self.poke();
    }

    /// Remove a chat from the dashboard (home view ✕): stops it if it is ours, then hides it until it has new activity.
    /// The transcript stays on disk.
    pub fn chat_delete(&self, id: &str) {
        let name = self.snapshot.read().unwrap().sessions.iter().find(|s| s.session_id == id).map(|s| s.name.clone()).unwrap_or_default();
        // The board step's git worktree this chat ran in, if it did: read before the chat is dropped from the list.
        let worktree = { let snap = self.snapshot.read().unwrap().clone(); snap.sessions.iter().find(|s| s.session_id == id).and_then(|s| { let p = project_key(&snap.projects, &s.cwd)?; chat_worktree(&p, &s.cwd, s.board_step).map(|n| (p, n)) }) };
        if self.chats.get(id).is_some() { self.chat_close_quiet(id); }
        { let mut k = self.kept.lock().unwrap(); k.kept.remove(id); k.deleted.insert(id.to_string(), now_ms()); }
        let peers: Vec<(String, String)> = self.links.lock().unwrap().links.iter().filter(|l| l.a == id || l.b == id).map(|l| (l.a.clone(), l.b.clone())).collect();
        // File IO (kept list, links) off the UI thread.
        self.job(move |b| { b.save_kept(); for (x, y) in peers { b.link_remove(&x, &y); } });
        { let mut w = self.snapshot.write().unwrap(); let mut snap = (**w).clone(); snap.sessions.retain(|s| s.session_id != id); *w = Arc::new(snap); }
        (self.repaint)();
        self.toast(format!("Deleted \"{}\" from the dashboard (its transcript stays on disk)", clip(&name, 40)), false);
        self.poke();
        if let Some((project, step)) = worktree { self.worktree_cleanup(project, step); }
    }

    /// A chat of board step `step` was deleted from the dashboard: remove the step's git worktree and its merged branch when the board is
    /// done with them (`worktree_done_with`, then `worktree::remove_merged`: never forced, all or nothing, only a branch that is merged).
    /// A closed chat keeps its worktree: it can still be picked back up there.
    /// Own thread: git runs, and the deleted chat's process needs a moment to leave the folder, so it tries a few times.
    fn worktree_cleanup(&self, project: String, step: u32) {
        if PASSIVE.load(Ordering::Relaxed) || self.quitting.load(Ordering::Relaxed) { return; }
        let me = self.me.clone();
        std::thread::spawn(move || {
            for attempt in 0..6 {
                std::thread::sleep(Duration::from_secs(if attempt == 0 { 1 } else { 3 }));
                let Some(b) = me.upgrade() else { return };
                if PASSIVE.load(Ordering::Relaxed) || b.quitting.load(Ordering::Relaxed) { return; }
                let snap = b.snapshot.read().unwrap().clone();
                let Some(key) = snap.boards.keys().find(|k| same_path(k, &project)).cloned() else { return };
                let dir = crate::worktree::dir(std::path::Path::new(&key), step).to_string_lossy().into_owned();
                let cwds: Vec<&str> = snap.sessions.iter().map(|s| s.cwd.as_str()).collect();
                if !worktree_done_with(snap.boards.get(&key).and_then(|bd| bd.step(step)), snap.board_auto.checks.get(&key).and_then(|c| c.get(&step)), &dir, &cwds) { return; }
                match crate::worktree::remove_merged(std::path::Path::new(&key), step) {
                    crate::worktree::Cleanup::Removed => { b.toast(format!("Step {step}: its worktree and branch {} were removed (the work is in the main tree)", crate::worktree::branch_name(step)), false); b.poke(); return; }
                    crate::worktree::Cleanup::Nothing => return,
                    crate::worktree::Cleanup::InUse if attempt < 5 => {}
                    crate::worktree::Cleanup::InUse => { b.toast(format!("Step {step}'s worktree was kept: something is still open in {dir}"), false); return; }
                    crate::worktree::Cleanup::Kept(why) => { b.toast(format!("Step {step}'s worktree was kept: {why}"), false); return; }
                }
            }
        });
    }

    pub fn chat_close(&self, id: &str) {
        self.chat_close_quiet(id);
        self.toast("Closed. Type to it again any time to pick it back up.", false);
        self.poke();
    }

    fn chat_close_quiet(&self, id: &str) {
        let removed = self.chats.map.lock().unwrap().remove(id); // map guard dropped here, before we lock the chat
        let mut entry = None;
        if let Some(c) = removed { let mut g = c.lock().unwrap(); entry = Some(json!({ "sessionId": id, "cwd": g.cwd, "name": g.name, "startedAt": g.started_at })); g.kill(); }
        // Put it straight into the cached closed list instead of forcing a full transcript rescan per close:
        // closing many chats in a row used to rescan every project folder each time and the rows flickered.
        if let Some(e) = entry { let mut c = self.closed.lock().unwrap(); c.1.retain(|s| vstr(s, "sessionId") != Some(id)); c.1.push(e); }
        // Show it closed right away; the full state rebuild (slow) confirms it a moment later.
        { let mut w = self.snapshot.write().unwrap(); let mut snap = (**w).clone();
          if let Some(s) = snap.sessions.iter_mut().find(|s| s.session_id == id) { s.live = false; s.is_our_chat = false; s.level = Level::Done; s.label = "Closed".into(); s.agents_running = 0; }
          *w = Arc::new(snap); }
        (self.repaint)();
    }

    pub fn set_chat_mode(&self, id: &str, mode: &str) {
        let (jid, jmode) = (id.to_string(), mode.to_string());
        self.job(move |_| chat_meta_set(&jid, json!({ "permissionMode": jmode })));
        if let Some(c) = self.chats.get(id) {
            let alive = { let mut g = c.lock().unwrap(); g.permission_mode = mode.into(); g.alive };
            let msg = if alive { "Permission mode saved; it applies the next time this chat starts" } else { "Permission mode saved" };
            self.toast(msg, false);
        }
    }

    /// Switch a chat's model ("" = default). A running chat switches from its next turn, without restarting.
    pub fn set_chat_model(&self, id: &str, model: &str) {
        let (id, model) = (id.to_string(), model.to_string());
        // On the job worker: the settings files are read for "Default", never on the UI thread or under the chat lock.
        self.job(move |b| {
            chat_meta_set(&id, json!({ "model": model }));
            let label = crate::ui::MODELS.iter().find(|m| m.0 == model).map_or(model.as_str(), |m| m.1);
            // "Default" on a live process: asking for no model may not reset it, so switch to what the settings name (if any).
            let alive = b.chats.get(&id).is_some_and(|c| {
                let cwd = c.lock().unwrap().cwd.clone();
                let want = if model.is_empty() { crate::util::default_model_setting(&cwd) } else { Some(model.clone()) };
                let mut g = c.lock().unwrap(); g.alive && g.set_model(want.as_deref()).is_ok()
            });
            b.toast(if alive { format!("Switched to {label}: it answers from your next message") } else { format!("{label} saved: used when this chat starts again") }, false);
            b.feed_key.lock().unwrap().clear();
            b.poke();
        });
    }

    /// Set a chat's effort level ("" = default). `--effort` is a launch flag, so an idle running chat is restarted
    /// (same session, the conversation carries on); a busy one gets it the next time it starts.
    pub fn set_chat_effort(&self, id: &str, effort: &str) {
        let (id, effort) = (id.to_string(), effort.to_string());
        self.job(move |b| {
            chat_meta_set(&id, json!({ "effort": effort }));
            let label = if effort.is_empty() { "default".to_string() } else { effort.clone() };
            let c = b.chats.get(&id).filter(|c| c.lock().unwrap().alive);
            match c {
                None => b.toast(format!("Effort {label} saved: used when this chat starts again"), false),
                Some(c) if is_mid_turn(&c) => b.toast(format!("Effort {label} saved: Claude is mid-turn, so it applies the next time this chat starts"), false),
                Some(c) => match b.restart_chat(&id, &c) {
                    Ok(_) => b.toast(format!("Effort {label}: Claude restarted for this chat; the conversation carries on."), false),
                    Err(e) => b.toast(e, true),
                },
            }
            b.feed_key.lock().unwrap().clear();
            b.poke();
            (b.repaint)();
        });
    }

    /// Set a chat's extra folders. Claude only takes these at launch, so an idle running chat is restarted
    /// (same session, the conversation carries on); a busy one gets them the next time it starts.
    pub fn set_chat_dirs(&self, id: &str, dirs: Vec<String>) {
        let id = id.to_string();
        self.job(move |b| {
            chat_meta_set(&id, json!({ "addDirs": dirs }));
            let c = b.chats.get(&id).filter(|c| c.lock().unwrap().alive);
            match c {
                None => b.toast("Folders saved: used when this chat starts again", false),
                Some(c) if is_mid_turn(&c) => b.toast("Folders saved: Claude is mid-turn, so they apply with your next message after this turn", false),
                Some(c) => match b.restart_chat(&id, &c) {
                    Ok(_) => b.toast(format!("Folders updated ({} extra). Claude restarted for this chat; the conversation carries on.", dirs.len()), false),
                    Err(e) => b.toast(e, true),
                },
            }
            b.feed_key.lock().unwrap().clear();
            b.poke();
            (b.repaint)();
        });
    }

    /// Restart a running, idle chat in place (same session, `--resume`) so it picks up its saved folders.
    fn restart_chat(&self, id: &str, c: &ChatRef) -> Result<ChatRef, String> {
        let (cwd, name, mode) = { let g = c.lock().unwrap(); (g.cwd.clone(), g.name.clone(), g.permission_mode.clone()) };
        let removed = self.chats.map.lock().unwrap().remove(id); // map guard dropped before we lock the chat
        let old = removed.unwrap_or_else(|| c.clone());
        old.lock().unwrap().kill();
        // Never two claudes on one session: the new one starts only once the old one has really exited (lock not held while waiting).
        if !crate::chat::Chats::wait_ended(&old, Duration::from_secs(10)) { return Err("Claude for this chat didn't stop in time, so it wasn't restarted. Try again in a moment.".into()); }
        self.start_chat(id, true, &cwd, name, Some(mode), None, None)
    }

    /// Run a slow claude subcommand off the UI thread and report the result as a toast.
    fn run_bg(&self, args: Vec<String>, ok_msg: &'static str, after: Option<Box<dyn FnOnce(&Backend) + Send>>) {
        let me = self.arc();
        std::thread::spawn(move || {
            let mut c = claude_cmd(); c.args(&args);
            match run_timeout(c, None, 60) {
                Some((true, _, _)) => { me.toast(ok_msg, false); if let Some(f) = after { f(&me); } }
                Some((false, _, err)) => me.toast(clip(&String::from_utf8_lossy(&err), 300), true),
                None => me.toast("Couldn't start claude", true),
            }
            me.poke();
        });
    }

    /// Fetch a background session's terminal output; the UI shows a spinner until `logs` holds this id.
    pub fn fetch_logs(&self, bg_id: &str) {
        let generation = {
            let mut req = self.logs_req.lock().unwrap();
            req.0 += 1; req.1 = bg_id.to_string();
            *self.logs.lock().unwrap() = None;
            req.0
        };
        let (me, id) = (self.arc(), bg_id.to_string());
        std::thread::spawn(move || {
            let mut c = claude_cmd(); c.args(["logs", &id]);
            let text = match run_timeout(c, None, 20) {
                Some((ok, out, err)) => {
                    let (out, err) = (String::from_utf8_lossy(&out).into_owned(), String::from_utf8_lossy(&err).into_owned());
                    if ok && !out.trim().is_empty() { out } else if out.trim().is_empty() && err.trim().is_empty() { "(no output)".into() } else { format!("{out}{err}") }
                }
                None => "Couldn't start claude".into(),
            };
            let req = me.logs_req.lock().unwrap();
            if req.0 != generation { return; } // a newer request is running; its reply owns the slot
            *me.logs.lock().unwrap() = Some((id, strip_ansi(&text)));
            drop(req);
            (me.repaint)();
        });
    }

    pub fn stop_bg(&self, bg_id: &str) { self.run_bg(vec!["stop".into(), bg_id.into()], "Stopped", None); }

    /// Stop a background session and continue it here as a dashboard chat.
    pub fn take_over(&self, bg_id: &str, id: &str, cwd: &str, name: &str) {
        let (id, cwd, name) = (id.to_string(), cwd.to_string(), name.to_string());
        self.run_bg(vec!["stop".into(), bg_id.into()], "Moved here. Type below to continue.", Some(Box::new(move |b: &Backend| {
            for _ in 0..20 { if !b.is_live_elsewhere(&id) { break; } std::thread::sleep(Duration::from_millis(250)); }
            if let Err(e) = b.start_chat(&id, true, &cwd, Some(name), None, None, None) { b.toast(e, true); }
        })));
    }

    pub fn open_terminal(&self, cwd: &str, args: &[String], title: &str) {
        let title: String = title.replace([';', '"'], " ");
        let args: Vec<String> = args.iter().map(|a| a.replace(';', ",")).collect();
        let bin = claude_bin().to_string_lossy().into_owned();
        let mut wt = std::process::Command::new("wt.exe");
        wt.args(["-w", "claude-dash", "nt", "--title", if title.trim().is_empty() { "Claude" } else { &title }, "-d", cwd, &bin]).args(&args);
        if wt.spawn().is_err() {
            let mut c = std::process::Command::new("cmd.exe");
            c.args(["/c", "start", "\"Claude\"", "/D", cwd, &bin]).args(&args);
            if let Err(e) = c.spawn() { self.toast(format!("Couldn't open a terminal: {e}"), true); }
        }
    }

    pub fn resume_in_terminal(&self, id: &str, cwd: &str, name: &str) {
        if self.is_live_elsewhere(id) || self.chats.get(id).is_some_and(|c| c.lock().unwrap().alive) { return self.toast("That session is still running in another window", true); }
        if !is_dir(cwd) { return self.toast("Folder not found", true); }
        self.open_terminal(cwd, &["--resume".into(), id.into()], name);
        self.toast("Resuming in a terminal", false);
    }

    pub fn attach(&self, bg_id: &str, cwd: &str, name: &str) {
        let cwd = if is_dir(cwd) { cwd.to_string() } else { home().to_string_lossy().into_owned() };
        self.open_terminal(&cwd, &["attach".into(), bg_id.into()], name);
        self.toast("Opening session in a terminal", false);
    }

    pub fn open_folder(&self, cwd: &str) {
        if !is_dir(cwd) { return self.toast("Folder not found", true); }
        let _ = std::process::Command::new("explorer.exe").arg(cwd).spawn();
    }

    /// Open a file in its default app (the board in your editor).
    pub fn open_file(&self, path: &str) {
        if !std::path::Path::new(path).is_file() { return self.toast("File not found", true); }
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }

    pub fn open_url(&self, url: &str) {
        if !url.starts_with("https://") { return; }
        let mut c = std::process::Command::new("cmd.exe");
        #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(CREATE_NO_WINDOW); }
        let _ = c.args(["/c", "start", "", url]).spawn();
    }

    /// Checks the folder now (so the UI can close its dialog), saves on the action worker.
    pub fn add_project(&self, path: &str, name: &str, setup: Option<(usize, String, String)>) -> bool {
        let path = path.trim().trim_matches('"').to_string();
        if path.is_empty() { self.toast("Enter a folder path", true); return false; }
        if setup.is_none() && !is_dir(&path) { self.toast("That folder does not exist", true); return false; }
        if self.snapshot.read().unwrap().projects.iter().any(|p| norm_path(&p.path) == norm_path(&path)) { self.toast("Already added", true); return false; }
        let name = if name.trim().is_empty() { basename(&path) } else { name.trim().into() };
        self.job(move |b| {
            let mut list = load_projects();
            if list.iter().any(|p| norm_path(&p.path) == norm_path(&path)) { return b.toast("Already added", true); }
            let mut msg = "Project added".to_string();
            if let Some((kind, desc, model)) = setup {
                let made = crate::scaffold::generate(&path, &name, kind, &desc, &model);
                if !is_dir(&path) { return b.toast("Could not create that folder", true); }
                msg = format!("Project added, {} file(s) created", made.len());
            }
            list.push(Project { name, path });
            save_projects(&list);
            b.toast(&msg, false);
            b.poke();
        });
        true
    }

    /// Changes only the display name; an empty name goes back to the folder name.
    pub fn rename_project(&self, path: &str, name: &str) {
        let path = path.to_string();
        let name = if name.trim().is_empty() { basename(&path) } else { name.trim().into() };
        self.job(move |b| {
            let mut list = load_projects();
            let Some(p) = list.iter_mut().find(|p| norm_path(&p.path) == norm_path(&path)) else { return b.toast("Project not found", true) };
            p.name = name;
            save_projects(&list);
            b.poke();
        });
    }

    /// Moves a project up (-1) or down (+1) in the saved order, or to the very top/bottom (-2 / +2).
    pub fn move_project(&self, path: &str, dir: i32) {
        let path = path.to_string();
        self.job(move |b| {
            let mut list = load_projects();
            let Some(i) = list.iter().position(|p| norm_path(&p.path) == norm_path(&path)) else { return };
            let j = match dir { -2 => 0, 2 => list.len() - 1, d => (i as i32 + d).clamp(0, list.len() as i32 - 1) as usize };
            if j == i { return; }
            let p = list.remove(i);
            list.insert(j, p);
            save_projects(&list);
            b.poke();
        });
    }

    /// Puts a project right before `before` in the saved order (None = last).
    pub fn move_project_before(&self, path: &str, before: Option<&str>) {
        let (path, before) = (path.to_string(), before.map(|s| s.to_string()));
        self.job(move |b| {
            let mut list = load_projects();
            let Some(i) = list.iter().position(|p| norm_path(&p.path) == norm_path(&path)) else { return };
            let p = list.remove(i);
            let j = before.and_then(|bf| list.iter().position(|q| norm_path(&q.path) == norm_path(&bf))).unwrap_or(list.len());
            list.insert(j, p);
            save_projects(&list);
            b.poke();
        });
    }

    pub fn remove_project(&self, path: &str) {
        let path = path.to_string();
        self.job(move |b| {
            let list: Vec<Project> = load_projects().into_iter().filter(|p| norm_path(&p.path) != norm_path(&path)).collect();
            save_projects(&list);
            b.poke();
        });
    }

    /// Time each periodic job (run with --bench).
    pub fn bench(&self) {
        let t = |name: &str, f: &dyn Fn()| { let s = Instant::now(); for _ in 0..5 { f(); } println!("{name}: {:?} avg", s.elapsed() / 5); };
        t("usage.scan", &|| self.usage.lock().unwrap().scan());
        { let s = Instant::now(); let f = crate::usage::file(); let mut u = UsageScanner::load(&f); let l = s.elapsed(); u.scan(); println!("usage.load (saved {}) {:?} + scan {:?}", f.exists(), l, s.elapsed() - l); }
        t("usage.summary", &|| { self.usage.lock().unwrap().summary(); });
        t("collect_sessions", &|| { self.collect_sessions(); });
        t("recent_closed (uncached)", &|| { self.closed.lock().unwrap().0 = Instant::now() - Duration::from_secs(3600); self.recent_closed(); });
        t("build_state", &|| self.build_state(false));
        t("plan_limits", &|| { plan_limits(); });
        t("load_projects", &|| { load_projects(); });
        t("build_feed", &|| { self.build_feed(); });
        t("links_tick", &|| self.links_tick());
        t("areas_tick", &|| self.areas_tick());
        t("console_tick", &|| self.console_tick());
        t("changes_tick", &|| self.changes_tick());
    }

    /// `stop_chats` = false (tray "Restart"): leave the chat hosts running; the next start reattaches them.
    pub fn shutdown(&self, stop_chats: bool) {
        self.quitting.store(true, Ordering::Relaxed);
        if stop_chats { self.chats.stop_all(); }
    }
}


#[cfg(test)]
mod tests {
    #[test]
    fn image_errors_in_words() {
        assert!(super::image_error_text("ComfyUI error: [[\"execution_error\", {\"exception_message\": \"CUDA Out of memory\"}]]").contains("ran out of memory"));
        assert!(super::image_error_text("can't reach ComfyUI at truenas:8188: timed out").ends_with("Is ComfyUI running?"));
        assert!(super::image_error_text(&"x".repeat(900)).chars().count() < 450);
    }

    /// By hand against the real server (`cargo test images_live -- --ignored --nocapture`): a text-to-image job, then an edit of its result
    /// read from the share, both through the code the Images panel's Run uses. Thumbnails written under ids 1 and 2 are removed again.
    #[test]
    #[ignore]
    fn images_live() {
        use crate::images_view::{RefPick, Size};
        let req = super::ImgReq { id: 1, prompt: "a small orange cat sitting on a windowsill, soft light".into(), size: Size::Square, denoise: None, reference: None };
        let made = super::image_job(&req, |n| println!("note: {n}"), || true).unwrap();
        println!("gen: {}x{} seed {} {:.0}s {}", made.size.0, made.size.1, made.seed, made.secs, made.path);
        assert_eq!(made.size, (1024, 1024));
        let req = super::ImgReq { id: 2, prompt: "the same cat at night, moonlight".into(), size: Size::Square, denoise: Some(0.55),
            reference: Some(RefPick { name: "made.png".into(), path: Some(made.path.clone()), image: None }) };
        let edit = super::image_job(&req, |n| println!("note: {n}"), || true).unwrap();
        println!("edit: {}x{} seed {} {:.0}s {} from {:?}", edit.size.0, edit.size.1, edit.seed, edit.secs, edit.path, edit.reference);
        assert_eq!(edit.denoise, Some(0.55));
        assert!(super::image_thumb_file(1).is_file() && super::image_thumb_file(2).is_file());
        for id in [1, 2] { let _ = std::fs::remove_file(super::image_thumb_file(id)); }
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
        assert_eq!(last_action_line(None, Some("Last: x")).as_deref(), Some("Last: x"));
        assert_eq!(last_action_line(None, Some("")), None);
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
        let c = StepCheck { phase: P::Fixing, attempt: Attempt { effort: Some("high".into()), model: Some("opus".into()), fixes: 1 }, retries: 2, command: "cargo test".into(),
            result: Some(CheckResult { outcome: Outcome::Exited(101), tail: "boom".into(), files: vec!["src/a.rs".into()] }), at: 5.0 };
        assert_eq!(check_from_json(&check_to_json(&c)), Some(c.clone()));
        let timed = StepCheck { result: Some(CheckResult { outcome: Outcome::TimedOut, tail: "x".into(), files: vec![] }), phase: P::Paused("why".into()), ..c.clone() };
        assert_eq!(check_from_json(&check_to_json(&timed)), Some(timed));
        // A passed check keeps no output; a check cut short by a restart waits for the user.
        let passed = check_from_json(&check_to_json(&StepCheck { phase: P::Passed, ..c.clone() })).unwrap();
        assert_eq!((passed.phase, passed.result.map(|r| r.tail)), (P::Passed, Some(String::new())));
        for phase in [P::Running, P::Waiting] { assert!(matches!(check_from_json(&check_to_json(&StepCheck { phase, ..c.clone() })).unwrap().phase, P::Paused(_))); }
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
    fn stop_labels() {
        assert_eq!(super::stop_label("rate_limit", "You've hit your 5-hour limit · resets 8:20am (America/New_York)"), "Limit hit · resets 8:20am");
        assert_eq!(super::stop_label("rate_limit", "You've hit your session limit"), "Limit hit");
        assert_eq!(super::stop_label("authentication_failed", "Please run /login · API Error: 403"), "Stopped · login needed");
        assert_eq!(super::stop_label("server_error", "Failed to refresh OAuth token"), "Stopped · error");
    }
    fn view(id: &str, cwd: &str, step: Option<u32>) -> super::SessionView {
        super::SessionView { session_id: id.into(), bg_id: None, remote_url: None, kind: "dashboard".into(), name: id.into(), cwd: cwd.into(), live: true, level: super::Level::Ready, label: String::new(),
            last_activity: None, last_ts: 0.0, started_at: 0.0, tokens_today: None, tokens_total: None, model: None, agents_running: 0, context_pct: None, is_our_chat: true,
            saved_model: None, saved_effort: None, add_dirs: vec![], branch: None, board_step: step, board_gone: false }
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
    fn changes_out_of_scope_follows_the_step_files() {
        let touched = vec!["src/a.rs".to_string(), "src/b.rs".to_string(), "docs/x.md".to_string()];
        assert!(super::chat_changes(touched.clone(), None).out_of_scope.is_empty(), "no step or unreadable line: nothing to judge");
        let c = super::chat_changes(touched.clone(), Some(&["src/a.rs".to_string(), "docs/".to_string()]));
        assert_eq!(c.out_of_scope, vec!["src/b.rs".to_string()]);
        assert_eq!(c.touched, touched);
        assert_eq!(super::chat_changes(touched.clone(), Some(&[])).out_of_scope, touched, "Files: none = everything is out of scope");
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
