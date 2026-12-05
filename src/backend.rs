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
    pub model: Option<String>,
    pub agents_running: usize,
    pub context_pct: Option<f64>,
    pub is_our_chat: bool,
    /// Model picked for this chat in the dashboard (alias, "" = default); None = never picked.
    pub saved_model: Option<String>,
    /// Extra folders the chat can use besides `cwd`.
    pub add_dirs: Vec<String>,
    /// Git branch checked out in `cwd` (None = not a git repo).
    pub branch: Option<String>,
    /// Dev board step this chat was started for (chat-meta `boardStep`).
    pub board_step: Option<u32>,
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
}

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
    history: Mutex<Arc<crate::history::TokenHistory>>,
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
    feed_key: Mutex<String>,
    me: std::sync::Weak<Backend>,
}

// ---------- persisted small files ----------
fn projects_file() -> PathBuf { data_dir().join("projects.json") }
fn chat_meta_file() -> PathBuf { data_dir().join("chat-meta.json") }
fn board_auto_file() -> PathBuf { data_dir().join("board-auto.json") }
fn load_board_auto() -> HashMap<String, (Option<String>, Option<String>)> {
    let v = read_json(&board_auto_file()).unwrap_or(json!({}));
    v["boards"].as_object().into_iter().flatten().map(|(k, x)| (k.clone(), (vstr(x, "mode").map(String::from), vstr(x, "model").map(String::from)))).collect()
}
/// What the plan limits mean for the boards. A limit that just reset (stale) holds nothing.
fn limits_pause(l: &crate::usage::Limits) -> Option<crate::board::Pause> {
    let w = |x: &Option<crate::usage::Limit>| x.as_ref().filter(|l| !l.stale).map(|l| (l.pct, l.resets_at));
    crate::board::pause(w(&l.five_hour), w(&l.seven_day))
}
/// Set by `--shot`: a read-only instance that must not spend tokens (no AI titles, no Fable checks).
pub static PASSIVE: AtomicBool = AtomicBool::new(false);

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

pub fn chat_meta(id: &str) -> Value { read_json(&chat_meta_file()).and_then(|v| v.get(id).cloned()).unwrap_or(json!({})) }
fn chat_meta_all() -> Value { read_json(&chat_meta_file()).unwrap_or(json!({})) }
fn chat_meta_set(id: &str, update: Value) {
    // Read-modify-write from several threads: serialize so no update is lost.
    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = chat_meta_all();
    if !all.is_object() { all = json!({}); }
    let entry = all.as_object_mut().unwrap().entry(id.to_string()).or_insert(json!({}));
    if let (Some(e), Some(u)) = (entry.as_object_mut(), update.as_object()) { for (k, v) in u { e.insert(k.clone(), v.clone()); } }
    write_json(&chat_meta_file(), &all);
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
            history: Mutex::new(Arc::new(Default::default())),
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
            board_mem: Mutex::new(HashMap::new()),
            board_override: AtomicU64::new(0),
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
            std::thread::sleep(Duration::from_secs(if b.fast_poll() { 6 } else { 15 }));
        }); }
        // Token usage: incremental scan of every transcript.
        { let b = self.clone(); std::thread::spawn(move || loop {
            if b.quitting.load(Ordering::Relaxed) { return; }
            b.usage.lock().unwrap().scan();
            std::thread::sleep(Duration::from_secs(if b.visible.load(Ordering::Relaxed) { 5 } else { 20 }));
        }); }
        // Token history: every transcript once (several GB, so its own thread and lock), then only what's appended.
        // Saved at most once a minute; a `--shot` copy only shows the saved file.
        { let b = self.clone(); std::thread::spawn(move || {
            use crate::history::{History, file, local_offset_ms};
            let path = file();
            let mut h = History::load(&path);
            let passive = PASSIVE.load(Ordering::Relaxed);
            *b.history.lock().unwrap() = Arc::new(h.view(now_ms(), local_offset_ms(), passive));
            let mut saved: Option<Instant> = None;
            loop {
                if b.quitting.load(Ordering::Relaxed) { return; }
                if !passive {
                    h.scan();
                    if h.dirty() && saved.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) { h.save(&path); saved = Some(Instant::now()); }
                }
                *b.history.lock().unwrap() = Arc::new(h.view(now_ms(), local_offset_ms(), true));
                b.poke();
                std::thread::sleep(Duration::from_secs(if b.visible.load(Ordering::Relaxed) { 30 } else { 120 }));
            }
        }); }
        // Fable weekly limit check (only when the shared reading is stale; the Node dashboard shares the file).
        { let b = self.clone(); std::thread::spawn(move || loop {
            b.maybe_check_fable();
            std::thread::sleep(Duration::from_secs(300));
        }); }
        // Main loop: rebuild the feed of the open session often, the full state every ~1.5s or when poked.
        { let b = self.clone(); std::thread::spawn(move || {
            let mut last_full = Instant::now() - Duration::from_secs(10);
            let mut last_feed_key = String::new();
            loop {
                let poked = rx.recv_timeout(Duration::from_millis(250)).is_ok();
                while rx.try_recv().is_ok() {}
                if b.quitting.load(Ordering::Relaxed) { return; }
                // A poke usually means you did something in the open chat: show it before the slower full rebuild.
                if poked { let key = b.build_feed(); if key != last_feed_key { last_feed_key = key; (b.repaint)(); } }
                let every = if b.fast_poll() { 1500 } else { 4000 };
                if poked || last_full.elapsed() >= Duration::from_millis(every) {
                    b.build_state();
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
        let (tx, rx) = channel();
        let (sid, text, cwd) = (session_id.map(String::from), text.to_string(), cwd.map(String::from));
        self.job(move |b| { let _ = tx.send(b.chat_send_now(sid.as_deref(), &text, &[], cwd.as_deref(), mode, model, vec![], false)); (b.repaint)(); });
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

    /// Sessions whose terminal was closed, from transcripts touched in the last day.
    fn recent_closed(&self) -> Vec<Value> {
        let mut c = self.closed.lock().unwrap();
        if c.0.elapsed() < Duration::from_secs(15) { return c.1.clone(); }
        let cutoff = now_ms() - 24.0 * 3600e3;
        let mut list = vec![];
        for d in fs::read_dir(projects_dir()).into_iter().flatten().flatten() {
            for f in fs::read_dir(d.path()).into_iter().flatten().flatten() {
                let p = f.path();
                if p.extension().is_none_or(|x| x != "jsonl") { continue; }
                let Ok(md) = f.metadata() else { continue };
                if mtime_ms(&md) < cutoff { continue; }
                let tail = read_tail(&p, 64 * 1024);
                let Some(cwd) = tail.iter().rev().find_map(|e| vstr(e, "cwd")) else { continue };
                let low = cwd.to_lowercase();
                if low.contains("appdata") || low.contains("\\temp") { continue; }
                let title = tail.iter().rev().find(|e| matches!(vstr(e, "type"), Some("custom-title" | "ai-title" | "summary")));
                let name = title.and_then(|t| vstr(t, "customTitle").or(vstr(t, "aiTitle")).or(vstr(t, "title")).or(vstr(t, "summary")));
                let born = md.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
                list.push(json!({ "sessionId": p.file_stem().unwrap().to_string_lossy(), "cwd": cwd, "name": name, "startedAt": born }));
            }
        }
        *c = (Instant::now(), list.clone());
        list
    }

    /// `meta` = this session's chat-meta entry (the caller already has the whole file loaded).
    /// `quick` (the first snapshot): skip reading whole transcripts for titles; the next rebuild fills them in.
    fn best_title(&self, id: &str, sum: Option<&Summary>, fallback: String, meta: &Value, quick: bool) -> String {
        let mut tr = self.transcripts.lock().unwrap();
        let up = sum.filter(|_| !quick).map(|s| tr.prompts(&s.file)).unwrap_or_default();
        drop(tr);
        let custom = sum.and_then(|s| s.custom_title.clone()).or(up.custom_title);
        let ai = sum.and_then(|s| s.ai_title.clone()).or(up.ai_title);
        let t = self.titles.lock().unwrap().entry(id);
        let hist: Vec<&str> = t["history"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        let custom = custom.filter(|c| !hist.contains(&c.as_str()) && Some(c.as_str()) != vstr(&meta, "firstName") && Some(c.as_str()) != vstr(&meta, "name"));
        custom.or(vstr(&t, "title").map(Into::into)).or(ai).unwrap_or(fallback)
    }

    fn build_state(&self) {
        let sessions = self.collect_sessions();
        *self.live_ids.lock().unwrap() = sessions.iter().filter(|s| s.live).map(|s| s.session_id.clone()).collect();
        let usage = self.usage.lock().unwrap().summary();
        let now = now_ms();
        let mut out = vec![];
        let mut want_titles = vec![];
        let mut limit_stopped: HashSet<String> = HashSet::new();
        let all_meta = chat_meta_all();
        let quick = !self.snapshot.read().unwrap().ready; // first snapshot: get the window filled fast
        for s in &sessions {
            let m = &all_meta[&s.session_id];
            let sum = self.transcripts.lock().unwrap().summarize(&s.session_id, 8, 900);
            let sl = session_status_line(&s.session_id);
            let agents_running = if s.live { self.transcripts.lock().unwrap().subagents(&s.session_id, true, false).iter().filter(|a| a.state == "running").count() } else { 0 };
            let (mut level, mut label) = level_of(s, sum.as_deref());
            if level == Level::Ready { if let Some((kind, text)) = sum.as_ref().and_then(|x| x.api_error.as_ref()) { level = Level::Failed; label = stop_label(kind, text); if is_limit_stop(kind, text) { limit_stopped.insert(s.session_id.clone()); } } }
            if level == Level::Ready && agents_running > 0 { level = Level::Busy; label = format!("{agents_running} subagent{} working", if agents_running > 1 { "s" } else { "" }); }
            let fallback = s.name.clone().or(sum.as_ref().and_then(|x| x.last_user_prompt.as_ref().map(|p| clip(p, 48)))).unwrap_or_else(|| s.session_id.chars().take(8).collect());
            let chat_model = s.chat.as_ref().and_then(|c| { let g = c.lock().unwrap(); if g.busy { g.model.clone() } else { None } });
            let last_ts = sum.as_ref().map(|x| x.last_ts).unwrap_or(0.0);
            let v = SessionView {
                session_id: s.session_id.clone(), bg_id: s.bg_id.clone(),
                remote_url: s.bridge.as_ref().filter(|b| s.kind != "dashboard" && s.live && b.starts_with("session_") && b[8..].chars().all(|c| c.is_ascii_alphanumeric())).map(|b| format!("https://claude.ai/code/{b}")),
                kind: s.kind.clone(), name: self.best_title(&s.session_id, sum.as_deref(), fallback, m, quick), cwd: s.cwd.clone(), live: s.live, level, label,
                last_activity: sum.as_ref().and_then(|x| x.last_activity.clone()), last_ts, started_at: s.started_at,
                tokens_today: usage.per_session_today.get(&s.session_id).copied(),
                model: chat_model.or(sum.as_ref().and_then(|x| x.model.clone())).or(sl.as_ref().and_then(|x| x.model.clone())),
                agents_running, context_pct: sl.and_then(|x| x.context_pct), is_our_chat: s.chat.is_some(),
                saved_model: vstr(m, "model").map(Into::into),
                add_dirs: meta_dirs(m),
                branch: crate::util::git_branch(&s.cwd),
                board_step: m["boardStep"].as_u64().map(|x| x as u32),
            };
            if s.live || (last_ts.max(s.started_at)) > now - 2.0 * 86400e3 {
                if s.live || last_ts > now - 6.0 * 3600e3 { if let Some(sum) = &sum { want_titles.push((s.session_id.clone(), sum.clone())); } }
                out.push(v);
            }
        }
        for (id, sum) in want_titles { self.want_title(&id, &sum); }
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
        let keep: HashSet<String> = out.iter().map(|s| s.session_id.clone()).collect();
        self.transcripts.lock().unwrap().trim(&keep);
        let f = self.fable.lock().unwrap().clone();
        let projects = load_projects();
        let boards = self.boards.lock().unwrap().load(&projects.iter().map(|p| p.path.clone()).collect::<Vec<_>>());
        // A step's chat = the newest session the board started for it in that project.
        let board_tasks: HashMap<String, HashMap<u32, crate::board::Task>> = boards.iter().map(|(path, b)| (path.clone(), b.tasks(|id| out.iter().filter(|s| s.board_step == Some(id) && same_path(&s.cwd, path))
            .max_by(|a, b| a.last_ts.max(a.started_at).total_cmp(&b.last_ts.max(b.started_at)))
            .map(|s| (s.session_id.clone(), board_chat_state(s.level, limit_stopped.contains(&s.session_id))))))).collect();
        let limits = plan_limits();
        let (board_auto, starts, continues) = self.board_auto_tick(&boards, &board_tasks, &limits, now);
        let history = self.history.lock().unwrap().clone();
        let snap = Snapshot { ready: true, sessions: out, projects, usage, history, limits, fable_checking: f.0, fable_error: f.1, boards, board_tasks, board_auto };
        // Repaint only if something you could see changed.
        let sig = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for s in &snap.sessions { (&s.session_id, &s.name, s.level as u8, &s.label, &s.last_activity, s.last_ts as u64, &s.model, s.live, &s.kind, s.context_pct.map(|x| x as u64), &s.saved_model, &s.add_dirs).hash(&mut h); s.branch.hash(&mut h); }
            for l in [&snap.limits.five_hour, &snap.limits.seven_day, &snap.limits.fable] { l.as_ref().map(|l| ((l.pct * 10.0) as i64, l.resets_at.map(|r| r as i64), l.stale)).hash(&mut h); }
            (snap.usage.today.output, snap.usage.today.requests, snap.fable_checking, &snap.fable_error, snap.projects.len()).hash(&mut h);
            let mut bs: Vec<_> = snap.boards.iter().map(|(k, b)| (k, &b.raw)).collect(); bs.sort(); bs.hash(&mut h);
            let a = &snap.board_auto;
            let mut on: Vec<_> = a.on.iter().collect(); on.sort(); on.hash(&mut h);
            a.pause.map(|p| ((p.pct * 10.0) as i64, p.weekly, p.until.map(|u| u as i64))).hash(&mut h);
            let mut held: Vec<_> = a.held.iter().collect(); held.sort(); held.hash(&mut h);
            let mut res: Vec<(&String, u32, i64)> = a.resume_at.iter().flat_map(|(k, m)| m.iter().map(move |(id, t)| (k, *id, *t as i64))).collect(); res.sort(); res.hash(&mut h);
            h.finish()
        };
        *self.snapshot.write().unwrap() = Arc::new(snap);
        let mut last = self.state_sig.lock().unwrap();
        let notices = !self.notices.lock().unwrap().is_empty();
        if *last != sig || notices { *last = sig; drop(last); (self.repaint)(); } else { drop(last); }
        // The automation's decisions, now that the snapshot they were made from is the current one.
        for (project, list) in starts { self.board_start_job(&project, list, false); }
        for (project, id) in continues { self.board_retry(&project, id, None, None); }
    }

    /// One look at every board (`board::auto_step`): what to show, which steps to start (with mode and model) and which to continue.
    /// Called from the state thread; decides only, the caller hands the work to the job worker.
    #[allow(clippy::type_complexity)]
    fn board_auto_tick(&self, boards: &HashMap<String, Arc<crate::board::Board>>, tasks: &HashMap<String, HashMap<u32, crate::board::Task>>, limits: &crate::usage::Limits, now: f64)
        -> (BoardAuto, Vec<(String, Vec<(u32, Option<String>, Option<String>)>)>, Vec<(String, u32)>) {
        let (mut starts, mut continues) = (vec![], vec![]);
        let pause = limits_pause(limits);
        let over = now < self.board_override.load(Ordering::Relaxed) as f64;
        let on = self.board_auto.lock().unwrap().clone();
        let mut view = BoardAuto { on: on.keys().cloned().collect(), pause: pause.filter(|_| !over), ..Default::default() };
        // A read-only copy (`--shot`) shows the toggle and the pause, and decides nothing.
        if PASSIVE.load(Ordering::Relaxed) || self.quitting.load(Ordering::Relaxed) { return (view, starts, continues); }
        let mut mem = self.board_mem.lock().unwrap();
        mem.retain(|k, _| boards.contains_key(k));
        for (path, b) in boards {
            let Some(t) = tasks.get(path) else { continue };
            let m = mem.entry(path.clone()).or_default();
            for act in crate::board::auto_step(m, b, t, on.contains_key(path), pause, over, now) {
                match act {
                    crate::board::AutoAct::Start(held) => {
                        let saved = on.get(path).cloned().unwrap_or_default();
                        starts.push((path.clone(), held.into_iter().map(|h| if h.auto { (h.id, saved.0.clone(), saved.1.clone()) } else { (h.id, h.mode, h.model) }).collect()));
                    }
                    crate::board::AutoAct::Continue(id) => continues.push((path.clone(), id)),
                }
            }
            if !m.held.is_empty() { view.held.insert(path.clone(), m.held.iter().map(|h| h.id).collect()); }
            let r = m.resume_at();
            if !r.is_empty() { view.resume_at.insert(path.clone(), r); }
        }
        (view, starts, continues)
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
          for id in ids { m.hold(crate::board::Held { id: *id, auto: false, mode: mode.clone(), model: model.clone() }); } }
        self.poke();
        true
    }

    /// The board's auto-advance toggle. `mode` / `model` = what the stages it starts by itself run with.
    pub fn board_auto_set(&self, project: &str, on: bool, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let all = { let mut g = self.board_auto.lock().unwrap(); if on { g.insert(project.to_string(), (mode, model)); } else { g.remove(project); } g.clone() };
        self.job(move |_| write_json(&board_auto_file(), &json!({ "boards": all.iter().map(|(k, v)| (k.clone(), json!({ "mode": v.0, "model": v.1 }))).collect::<serde_json::Map<String, Value>>() })));
        self.poke();
    }

    /// "Start now anyway": ignore the limit pause until that limit resets (5 hours if the time isn't known).
    pub fn board_start_anyway(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let Some(p) = self.board_pause_now() else { return };
        self.board_override.store(p.until.unwrap_or(now_ms() + crate::usage::FIVE_HOUR_MS) as u64, Ordering::Relaxed);
        self.poke();
    }

    /// Forget the starts that were waiting for the pause to end.
    pub fn board_unhold(&self, project: &str) {
        if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.held.clear(); }
        self.poke();
    }

    /// Feed for the open session. Returns a change key so the UI only repaints when something moved.
    fn build_feed(&self) -> String {
        let Some(id) = self.selected.lock().unwrap().clone() else { return String::new() };
        let sum = self.transcripts.lock().unwrap().summarize(&id, 80, 6000);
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
        let add_dirs: Vec<String> = add_dirs.unwrap_or_else(|| meta_dirs(&meta)).into_iter().filter(|d| is_dir(d) && !same_path(d, cwd)).collect();
        chat_meta_set(id, json!({ "permissionMode": mode, "name": name, "cwd": cwd, "model": model.clone().unwrap_or_default(), "addDirs": add_dirs }));
        let repaint = self.repaint.clone();
        let me = self.me.clone();
        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { if let Some(b) = me.upgrade() { b.feed_key.lock().unwrap().clear(); } repaint(); });
        let me = self.me.clone();
        let on_remap: OnRemap = Arc::new(move |old: &str, new: &str| { if let Some(b) = me.upgrade() { b.on_remap(old, new); } });
        self.chats.start(StartOpts { session_id: id.into(), resume, cwd: cwd.into(), name, permission_mode: mode, model, add_dirs, on_remap: Some(on_remap) }, on_change)
    }

    /// Claude reported a different session id than the one we started the chat with: follow it.
    fn on_remap(&self, old: &str, new: &str) {
        { let mut m = self.phone_remap.lock().unwrap(); if m.len() > 500 { m.clear(); } m.insert(old.to_string(), new.to_string()); }
        { let mut q = self.select_queue.lock().unwrap(); for x in q.iter_mut() { if x == old { *x = new.to_string(); } } }
        let was_selected = { let mut sel = self.selected.lock().unwrap(); if sel.as_deref() == Some(old) { *sel = Some(new.to_string()); true } else { false } };
        if was_selected { self.select_queue.lock().unwrap().push(new.to_string()); }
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
        let (sid, orig, cwd, key) = (session_id.map(String::from), text.to_string(), cwd.map(String::from), draft_key.to_string());
        self.job(move |b| match b.chat_send_now(sid.as_deref(), &orig, &images, cwd.as_deref(), mode, model, add_dirs, true) {
            Ok(_) => (b.repaint)(), // a new chat's id is already in select_queue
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

    /// Start a new chat in `project` that works on board step `id`; marks the step in progress once the chat is running.
    pub fn board_start(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) || self.board_hold(project, &[id], &mode, &model) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let raw = std::fs::read_to_string(crate::board::path_for(&project)).unwrap_or_default();
            let board = crate::board::parse(&raw);
            let Some(step) = board.step(id) else { b.toast(format!("Step {id} isn't on the board any more"), true); return };
            b.board_start_now(&project, step, mode, model, true);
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
            for (id, mode, model) in list {
                let Some(step) = board.step(id).filter(|s| s.status == crate::board::Status::Todo && !busy(s.id)) else { continue };
                b.board_start_now(&project, step, mode, model, false);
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
                    let rel = crate::board::REL_PATH;
                    let text = format!("Carry on with board step {id} ({}) from where you stopped. When it's finished and verified, change its heading in {rel} to `## [x] {id}.`; if you can't finish, leave it [~] and say what's left.", step.title);
                    match b.chat_send_now(Some(&sid), &text, &[], Some(&project), None, None, vec![], false) {
                        Ok(_) => if step.status != crate::board::Status::Working { if let Err(e) = crate::board::set_status(&project, id, crate::board::Status::Working) { b.toast(e, true); } },
                        Err(e) => b.toast(e, true),
                    }
                }
                None => b.board_start_now(&project, step, mode, model, false),
            }
            (b.repaint)();
        });
    }

    /// Start a new chat on one step and mark it in progress. Runs on the job worker; `select` opens the chat.
    fn board_start_now(&self, project: &str, step: &crate::board::Step, mode: Option<String>, model: Option<String>, select: bool) {
        let (id, rel) = (step.id, crate::board::REL_PATH);
        let text = format!("Board step {id}: {}\n\n{}\n\n---\nThis is step {id} of the project board ({rel}). Do this step only. \
            When it's finished and verified, change its heading in {rel} from `## [~] {id}.` to `## [x] {id}.`; if you can't finish, leave it [~] and say what's left.",
            step.title, if step.body.is_empty() { "(No details were written for this step: work it out from the title and the rest of the board.)" } else { &step.body });
        match self.chat_send_now(None, &text, &[], Some(project), mode, model, vec![], select) {
            // Only after the chat started: a failed start mustn't leave the step "in progress" with nothing running.
            Ok(sid) => {
                // Link the chat to its step (the board's "Open chat"). If init already remapped the id, tag the new one too.
                chat_meta_set(&sid, json!({ "boardStep": id }));
                let remapped = self.phone_remap.lock().unwrap().get(&sid).cloned();
                if let Some(n) = remapped { chat_meta_set(&n, json!({ "boardStep": id })); }
                if let Err(e) = crate::board::set_status(project, id, crate::board::Status::Working) { self.toast(e, true); }
            }
            Err(e) => self.toast(e, true),
        }
    }

    /// Start a new chat that turns `goal` into board steps (it writes the file; it doesn't do the work).
    pub fn board_plan(&self, project: &str, goal: &str, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let exists = crate::board::path_for(project).exists();
        let text = format!("Plan this as steps on the project board, for work that will take several sessions. Don't start the work itself.\n\n{goal}\n\n---\n{}\n{}",
            crate::board::FORMAT,
            if exists { "The board already exists: keep its steps, numbers, statuses and any stage headings exactly as they are, and add the new steps after them, in new stages, numbered on from its highest step number." } else { "Create BOARD.md." });
        let project = project.to_string();
        self.job(move |b| { if let Err(e) = b.chat_send_now(None, &text, &[], Some(&project), mode, model, vec![], true) { b.toast(e, true); } (b.repaint)(); });
    }

    fn chat_send_now(&self, session_id: Option<&str>, text: &str, images: &[crate::attach::Image], cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, select: bool) -> Result<String, String> {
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
                self.start_chat(&new_uuid(), false, cwd, None, mode, model, Some(add_dirs))?
            }
        };
        let (id, first_name) = {
            let mut g = chat.lock().unwrap();
            // Like the Claude app: an unnamed chat takes its title from your first message.
            let first_name = if g.name.is_none() {
                let n = if text.is_empty() { if images.len() > 1 { format!("{} images", images.len()) } else { "Image".into() } } else { clip(text, 48) };
                g.name = Some(n.clone()); Some(n)
            } else { None };
            g.send(crate::attach::content(text, images))?;
            // Queue a new chat for selection under its lock: a remap swaps the id under this lock too,
            // so either we read the new id or on_remap rewrites our queued old one.
            if session_id.is_none() && select { self.select_queue.lock().unwrap().push(g.session_id.clone()); }
            (g.session_id.clone(), first_name)
        };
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

    pub fn chat_close(&self, id: &str) {
        let removed = self.chats.map.lock().unwrap().remove(id); // map guard dropped here, before we lock the chat
        if let Some(c) = removed { c.lock().unwrap().kill(); }
        self.closed.lock().unwrap().0 = Instant::now() - Duration::from_secs(3600);
        self.toast("Closed. Type to it again any time to pick it back up.", false);
        self.poke();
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
        let (jid, jmodel) = (id.to_string(), model.to_string());
        self.job(move |b| { chat_meta_set(&jid, json!({ "model": jmodel })); b.poke(); });
        let label = crate::ui::MODELS.iter().find(|m| m.0 == model).map_or(model, |m| m.1);
        let alive = self.chats.get(id).is_some_and(|c| { let mut g = c.lock().unwrap(); g.alive && g.set_model(Some(model).filter(|m| !m.is_empty())).is_ok() });
        self.toast(if alive { format!("Switched to {label}: it answers from your next message") } else { format!("{label} saved: used when this chat starts again") }, false);
        self.feed_key.lock().unwrap().clear();
        self.poke();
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
        if let Some(c) = removed { c.lock().unwrap().kill(); }
        std::thread::sleep(Duration::from_millis(400)); // let the old process let go of the session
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
    pub fn add_project(&self, path: &str, name: &str) -> bool {
        let path = path.trim().trim_matches('"').to_string();
        if !is_dir(&path) { self.toast("That folder does not exist", true); return false; }
        if self.snapshot.read().unwrap().projects.iter().any(|p| norm_path(&p.path) == norm_path(&path)) { self.toast("Already added", true); return false; }
        let name = if name.trim().is_empty() { basename(&path) } else { name.trim().into() };
        self.job(move |b| {
            let mut list = load_projects();
            if list.iter().any(|p| norm_path(&p.path) == norm_path(&path)) { return b.toast("Already added", true); }
            list.push(Project { name, path });
            save_projects(&list);
            b.toast("Project added", false);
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
        t("usage.summary", &|| { self.usage.lock().unwrap().summary(); });
        t("collect_sessions", &|| { self.collect_sessions(); });
        t("recent_closed (uncached)", &|| { self.closed.lock().unwrap().0 = Instant::now() - Duration::from_secs(3600); self.recent_closed(); });
        t("build_state", &|| self.build_state());
        t("plan_limits", &|| { plan_limits(); });
        t("load_projects", &|| { load_projects(); });
    }

    pub fn shutdown(&self) {
        self.quitting.store(true, Ordering::Relaxed);
        self.chats.stop_all();
    }
}


#[cfg(test)]
mod tests {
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
}
