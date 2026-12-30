//! What a working chat does, in one word for its sidebar row ("writing", "reading", "testing", "building 41%", "2nd in line").
//! The builds come from this PC's Rust build queue (`~/.cargo/buildq`, or `BUILDQ_DIR`; a stand-in `cargo` that lets builds run one after the
//! other): one ticket per build, `jobs/<pid>.txt`, lines `key=value`, `chat` = the session id. A ticket counts only with its last line `end=1`
//! and its process alive. No queue on this PC = no tickets, and the words come from the chat's running command alone.
//! IO only in `tick` (the console thread); the state thread hands in the rest (`set_acts`), the sidebar reads both with `now`.
//! The Builds button and view (`ui/builds_view.rs`) read the whole queue through `queue` (a thread of its own). The app writes three things: the
//! mode (`write_mode`), the order the user dragged the waiting builds into (`write_order`, the queue's `order.txt`), and the projects whose builds
//! go before all others (`write_first`, its `priority.txt`).
use crate::home_layout::Status;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// One chat's build in the queue. Times in ms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Build {
    /// Its place among the builds that wait (1 = next); 0 = it runs.
    pub place: usize,
    /// A test run whose tests are running by now (before that it compiles).
    pub testing: bool,
    /// `cargo run` past its build: the program itself runs.
    pub app: bool,
    /// When it was asked for, when it started, and how long the same command took last time (0 = not known).
    pub at: f64, pub run: f64, pub last: f64,
    /// The cargo arguments, and why it waits, in the queue's words.
    pub args: String, pub why: String,
}

impl Build {
    pub fn word(&self, now: f64) -> String {
        if self.place > 0 { return if self.why.contains("paused") { "builds paused".into() } else { format!("{} in line", nth(self.place)) }; }
        if self.app { return "running".into(); }
        if self.testing { return "testing".into(); }
        // longer than last time: nobody knows how much is left (a build after a small change says nothing about a full one)
        let done = (now - self.run).max(0.0) / self.last * 100.0;
        let does = if self.args.starts_with("blender ") { "rendering" } else { "building" };
        if self.last > 0.0 && done < 100.0 { format!("{does} {}%", done as u32) } else { does.into() }
    }
    /// The row's hover: the command and how long it has to go, or why it waits.
    pub fn tip(&self, now: f64) -> String {
        let dur = |ms: f64| crate::ui::chat_view::fmt_dur((ms / 1000.0).max(0.0));
        if self.place > 0 { return format!("{}: waits for its turn to build since {}{}", command(&self.args), dur(now - self.at), if self.why.is_empty() { String::new() } else { format!(" ({})", self.why) }); }
        let left = self.last - (now - self.run);
        format!("{}: {} so far{}", command(&self.args), dur(now - self.run), if self.last <= 0.0 || self.app { String::new() } else if left > 0.0 { format!(", about {} left", dur(left)) } else { ", longer than last time".into() })
    }
    /// It builds or tests right now: neither waits nor is a program that `cargo run` started.
    pub fn builds(&self) -> bool { self.place == 0 && !self.app }
}

/// The whole command of a ticket: the queue leaves `cargo` out; a background render says `blender` itself.
pub fn command(args: &str) -> String { if args.starts_with("blender ") { args.into() } else { format!("cargo {args}") } }

fn nth(n: usize) -> String {
    let end = match (n % 10, n % 100) { (_, 11..=13) => "th", (1, _) => "st", (2, _) => "nd", (3, _) => "rd", _ => "th" };
    format!("{n}{end}")
}

fn dir() -> PathBuf { std::env::var_os("BUILDQ_DIR").map(PathBuf::from).unwrap_or_else(|| crate::util::home().join(".cargo").join("buildq")) }

/// A ticket's fields; None = half written (no `end=1`).
fn ticket(text: &str) -> Option<HashMap<&str, &str>> {
    let m: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once('=')).collect();
    (m.get("end") == Some(&"1")).then_some(m)
}

/// The tickets in the queue's folder `dir` that are whole and whose process lives. A missing or unreadable folder: none.
fn tickets(dir: &Path, alive: &dyn Fn(u32, u64) -> bool) -> Vec<HashMap<String, String>> {
    std::fs::read_dir(dir.join("jobs")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "txt")).filter_map(|f| {
        // the queue swaps a ticket for a newer one twice a second: one that can't be read just then is there again at once
        let text = (0..3).find_map(|i| { if i > 0 { std::thread::sleep(std::time::Duration::from_millis(5)); } std::fs::read_to_string(&f).ok() })?;
        let t = ticket(&text)?;
        let n = |k: &str| t.get(k).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        alive(n("pid") as u32, n("start")).then(|| t.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }).collect()
}
/// What `order.txt` calls a waiting build: its process and when that started (numbers get used again).
pub fn key(pid: u32, start: u64) -> String { format!("{pid}:{start}") }
/// The order the user put the waiting builds in, a key a line. No file: none. Can't be read just now (being replaced): what it said last, or the
/// list would jump to the arrival order for a moment.
fn order(dir: &Path) -> Vec<String> {
    static LAST: LazyLock<Mutex<HashMap<PathBuf, Vec<String>>>> = LazyLock::new(Default::default);
    for i in 0..3 {
        if i > 0 { std::thread::sleep(std::time::Duration::from_millis(5)); }
        let now: Vec<String> = match std::fs::read_to_string(dir.join("order.txt")) { Ok(t) => t.lines().map(|l| l.trim().to_string()).collect(), Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![], Err(_) => continue };
        LAST.lock().unwrap().insert(dir.into(), now.clone());
        return now;
    }
    LAST.lock().unwrap().get(dir).cloned().unwrap_or_default()
}
/// The queue's own order (`shim.cs`): the builds of projects with priority (`first` in their ticket), then the others; in each group the builds in
/// `order` as listed there, then the rest as they were asked for.
fn turn(order: &[String], first: bool, pid: u32, start: u64, at: f64) -> Turn { let k = key(pid, start); (!first, order.iter().position(|x| *x == k).unwrap_or(usize::MAX), at.max(0.0) as u64, pid) }
/// The whole order to save after a drag: `plain` (the order without priorities) with the builds of `group` in the group's new order, on the places
/// they had. So the other builds keep theirs, and one that is on top only for its project's priority doesn't stay there when that ends.
pub fn regrouped(plain: &[String], group: &[String]) -> Vec<String> {
    let mut next = group.iter();
    plain.iter().map(|k| if group.contains(k) { next.next().unwrap_or(k).clone() } else { k.clone() }).collect()
}
type Turn = (bool, usize, u64, u32);
/// A folder as `priority.txt` is compared, like the queue does it.
pub fn norm(p: &str) -> String { p.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase() }
/// `list` with `from` put into the gap before index `to` (`list.len()` = at the end). None = it stays where it is, or it isn't waiting any more.
pub fn moved(mut list: Vec<String>, from: &str, to: usize) -> Option<Vec<String>> {
    let i = list.iter().position(|x| x == from)?;
    let to = to.min(list.len());
    if to == i || to == i + 1 { return None; }
    let x = list.remove(i);
    list.insert(if to > i { to - 1 } else { to }, x);
    Some(list)
}

/// The builds in the queue's folder `dir`, by the chat that started them. `alive(pid, its start time)`. A missing or unreadable folder: none.
fn read(dir: &Path, alive: &dyn Fn(u32, u64) -> bool) -> HashMap<String, Build> {
    let mut run = HashMap::new();
    let mut wait: Vec<(Turn, String, Build)> = vec![];
    let order = order(dir);
    for t in tickets(dir, alive) {
        let s = |k: &str| t.get(k).map_or("", String::as_str);
        let n = |k: &str| s(k).parse::<f64>().unwrap_or(0.0);
        let pid = s("pid").parse().unwrap_or(0);
        let waits = s("state") == "wait";
        let b = Build { place: 0, testing: matches!(s("cmd"), "test" | "t" | "bench" | "nextest") && s("phase") == "running", app: s("state") == "app", at: n("at"), run: n("run"), last: n("last"), args: s("args").into(), why: s("why").into() };
        let chat = s("chat").to_string();
        if waits { wait.push((turn(&order, s("first") == "1", pid, s("start").parse().unwrap_or(0), b.at), chat, b)); }
        // two at once: the one that started last, a build before a program that only runs
        else if !chat.is_empty() { let old = run.get(&chat); if old.is_none_or(|o: &Build| (!b.app, b.run) > (!o.app, o.run)) { run.insert(chat, b); } }
    }
    wait.sort_by_key(|x| x.0);
    for (i, (_, chat, mut b)) in wait.into_iter().enumerate() {
        b.place = i + 1;
        if !chat.is_empty() && run.get(&chat).is_none_or(|o: &Build| o.app) { run.insert(chat, b); }
    }
    run
}

/// Is the process of a ticket still there (and not another one that got its number)?
fn alive(pid: u32, start: u64) -> bool { crate::util::pid_alive(pid) && (start == 0 || crate::chathost::process_started(pid).is_none_or(|s| s == start)) }

/// A build as the Builds view shows it (`Queue`). Times in ms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub pid: u32, /** when its process started, for `key` */ pub start: u64, pub chat: String, /** who asked: "chat", "check" (a board check) or "you" (a terminal) */ pub from: String, pub root: String, pub args: String, pub why: String,
    pub at: f64, pub run: f64, pub last: f64, /** its project has priority */ pub first: bool,
    /// The parts it compiles right now (the queue names 12 at most), how many threads it may use, and how many it uses.
    pub now: Vec<String>, pub limit: usize, pub used: usize,
    /// Processor time so far.
    pub cpu: f64,
}
/// A finished build. `code` -1 = stopped, or its caller gave up waiting.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Past { pub end: f64, pub root: String, pub from: String, pub chat: String, pub ran: f64, pub code: i64, pub args: String }
/// The whole queue: for the sidebar's Builds button (`there`, `off`, `mode`) and the Builds view (the rest, read only while the view is on screen).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    /// This PC has a build queue; its `off` file switches it off.
    pub there: bool, pub off: bool,
    /// auto, here, away, ham or paused; `ham_builds`, `away_builds`, `away_min`, `long_min` (a build this old lets one more in): what its settings say.
    pub mode: String, pub ham_builds: usize, pub away_builds: usize, pub away_min: usize, pub long_min: usize,
    pub run: Vec<Job>, pub wait: Vec<Job>, /** newest first, since midnight */ pub past: Vec<Past>,
    /// The waiting builds' keys in the order they would have without any priority.
    pub plain: Vec<String>,
    /// The folders of the projects whose builds go before all others.
    pub first: Vec<String>,
    pub threads: usize, /** threads the builds leave to the user */ pub kept: usize, /** processor load in percent */ pub cpu: u32, /** free memory in GB */ pub mem: u32,
    /// The view's part has been read.
    pub full: bool,
}
pub const MODES: [&str; 5] = ["auto", "here", "away", "ham", "paused"];

/// The queue's settings text with another mode: its other lines stay as they are.
fn with_mode(text: &str, mode: &str) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let is = |l: &str| l.split_once('=').is_some_and(|x| x.0.trim() == "mode");
    let mut v: Vec<String> = text.lines().filter(|l| !is(l)).map(String::from).collect();
    v.insert(text.lines().position(is).unwrap_or(0), format!("mode={mode}"));
    v.join(nl) + nl
}
/// The mode the user picked last and that isn't written yet.
static PICKED: Mutex<Option<&'static str>> = Mutex::new(None);
/// The user picked `mode`: written by `write_mode`, which a worker thread runs after this.
pub fn pick_mode(mode: &'static str) { *PICKED.lock().unwrap() = Some(mode); }
/// Write the mode picked last. One at a time, so of two quick picks the later one stays. IO: worker thread only (`Backend::set_build_mode`).
pub fn write_mode() -> std::io::Result<()> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mode) = PICKED.lock().unwrap().take() else { return Ok(()) };
    set_mode_in(&dir(), mode, crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed))?;
    wake();
    Ok(())
}
/// `passive`: a read-only copy of the app, which writes nothing.
fn set_mode_in(dir: &Path, mode: &str, passive: bool) -> std::io::Result<()> {
    if passive { return Ok(()); }
    if !MODES.contains(&mode) { return Err(std::io::Error::other("no such mode")); }
    let f = dir.join("settings.txt");
    // a waiting build may have the file open just then
    let mut tries = 0;
    loop {
        let done = match std::fs::read_to_string(&f) { Ok(t) => Ok(t), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()), Err(e) => Err(e) }
            .and_then(|t| crate::util::write_atomic(&f, with_mode(&t, mode).as_bytes()));
        tries += 1;
        if done.is_ok() || tries > 40 { return done; }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The order the user dragged last and that isn't written yet.
static ARRANGED: Mutex<Option<Vec<String>>> = Mutex::new(None);
/// The user put the waiting builds in this order: written by `write_order`, which a worker thread runs after this.
pub fn pick_order(keys: Vec<String>) { *ARRANGED.lock().unwrap() = Some(keys); }
/// Write the order dragged last, one at a time like `write_mode`. IO: worker thread only (`Backend::set_build_order`).
pub fn write_order() -> std::io::Result<()> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(keys) = ARRANGED.lock().unwrap().take() else { return Ok(()) };
    set_order_in(&dir(), &keys, crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed))?;
    wake();
    Ok(())
}
/// `passive`: a read-only copy of the app, which writes nothing.
fn set_order_in(dir: &Path, keys: &[String], passive: bool) -> std::io::Result<()> {
    if passive { return Ok(()); }
    let text: String = keys.iter().map(|k| format!("{k}\n")).collect();
    // a waiting build may have the file open just then
    let mut tries = 0;
    loop {
        let done = crate::util::write_atomic(&dir.join("order.txt"), text.as_bytes());
        tries += 1;
        if done.is_ok() || tries > 40 { return done; }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The projects given priority or not that aren't written yet, in the order they were clicked.
static FIRSTS: Mutex<Vec<(String, bool)>> = Mutex::new(vec![]);
/// The user switched "Goes first" for the project in this folder: written by `write_first`, which a worker thread runs after this.
pub fn pick_first(folder: String, on: bool) { FIRSTS.lock().unwrap().push((folder, on)); }
/// Write the switches clicked since the last time, one at a time like `write_mode`. IO: worker thread only (`Backend::set_build_first`).
pub fn write_first() -> std::io::Result<()> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let picks = std::mem::take(&mut *FIRSTS.lock().unwrap());
    if picks.is_empty() { return Ok(()); }
    set_first_in(&dir(), &picks, crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed))?;
    wake();
    Ok(())
}
/// The folders in `priority.txt`. No file: none.
fn read_first(dir: &Path) -> std::io::Result<Vec<String>> {
    match std::fs::read_to_string(dir.join("priority.txt")) { Ok(t) => Ok(t.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]), Err(e) => Err(e) }
}
/// `passive`: a read-only copy of the app, which writes nothing.
fn set_first_in(dir: &Path, picks: &[(String, bool)], passive: bool) -> std::io::Result<()> {
    if passive { return Ok(()); }
    // a waiting build may have the file open just then
    let mut tries = 0;
    loop {
        let done = read_first(dir).and_then(|mut v| {
            for (f, on) in picks { v.retain(|x| norm(x) != norm(f)); if *on { v.push(f.clone()); } }
            crate::util::write_atomic(&dir.join("priority.txt"), v.iter().map(|f| format!("{f}\n")).collect::<String>().as_bytes())
        });
        tries += 1;
        if done.is_ok() || tries > 40 { return done; }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

impl Queue {
    /// This look at the mode alone, with the lists of the last whole look `was`: the Builds view opened again shows them until the next look, a moment
    /// later, instead of an empty pane.
    fn with_list(self, was: &Queue) -> Queue {
        if !self.there || !was.there || !was.full { return self; }
        Queue { there: self.there, off: self.off, mode: self.mode, ham_builds: self.ham_builds, away_builds: self.away_builds, away_min: self.away_min, long_min: self.long_min, ..was.clone() }
    }
}

/// What a thread that reads the queue keeps between two looks.
#[derive(Default)]
struct Look { settings: String, first: Vec<String>, /** each build's processor time over the last seconds */ cpu: HashMap<u32, Vec<(f64, f64)>>, past: Vec<Past>, past_at: Option<(u64, std::time::SystemTime)>, idle: Option<(u64, u64)> }
impl Look {
    fn head(&mut self, dir: &Path) -> Queue {
        if !dir.join("jobs").is_dir() { return Queue::default(); }
        // can't be read just now (it is being replaced): what it said last, so a pause never seems gone
        match std::fs::read_to_string(dir.join("settings.txt")) { Ok(t) => self.settings = t, Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.settings.clear(), Err(_) => {} }
        let mode = self.set("mode").filter(|m| MODES.contains(m)).unwrap_or("auto").to_string();
        Queue { there: true, off: dir.join("off").exists(), mode, ham_builds: self.num("ham_builds", 6), away_builds: self.num("away_builds", 3), away_min: self.num("away_after_min", 10), long_min: self.num("long_after_s", 180).div_ceil(60), ..Default::default() }
    }
    fn set(&self, k: &str) -> Option<&str> { self.settings.lines().rev().find_map(|l| l.split_once('=').filter(|x| x.0.trim() == k).map(|x| x.1.trim())) } // (the queue, too, goes by the last such line)
    fn num(&self, k: &str, or: usize) -> usize { self.set(k).and_then(|v| v.parse().ok()).unwrap_or(or) }

    fn all(&mut self, dir: &Path, now: f64, alive: &dyn Fn(u32, u64) -> bool) -> Queue {
        let mut q = self.head(dir);
        q.full = true;
        if !q.there { return q; }
        q.threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let mut wait: Vec<Job> = vec![];
        for t in tickets(dir, alive) {
            let s = |k: &str| t.get(k).cloned().unwrap_or_default();
            let n = |k: &str| t.get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            let mut j = Job { pid: n("pid") as u32, start: s("start").parse().unwrap_or(0), chat: s("chat"), from: s("from"), root: s("root"), args: s("args"), why: s("why"), at: n("at"), run: n("run"), last: n("last"), first: s("first") == "1", now: s("now").split(',').filter(|x| !x.is_empty()).map(String::from).collect(), limit: n("threads") as usize, used: 0, cpu: n("cpu") };
            match s("state").as_str() {
                "wait" => wait.push(j),
                "run" => {
                    if j.limit == 0 { j.limit = q.threads; }
                    j.used = self.used(&j, s("phase") == "compile", now);
                    q.run.push(j);
                }
                _ => {} // a program that `cargo run` started: it gave its place back
            }
        }
        self.cpu.retain(|p, _| q.run.iter().any(|j| j.pid == *p));
        q.run.sort_by(|a, b| a.run.total_cmp(&b.run));
        let order = order(dir);
        wait.sort_by_key(|j| turn(&order, false, j.pid, j.start, j.at));
        q.plain = wait.iter().map(|j| key(j.pid, j.start)).collect();
        wait.sort_by_key(|j| turn(&order, j.first, j.pid, j.start, j.at));
        q.wait = wait;
        match read_first(dir) { Ok(v) => self.first = v, Err(_) => {} } // (being replaced: what it said last)
        q.first = self.first.clone();
        let free = if q.mode == "ham" { 0 } else if q.mode == "away" { self.num("away_free_threads", 0) } else { self.num("here_free_threads", 4) };
        let may = q.run.iter().map(|j| j.limit).max().unwrap_or(q.threads.saturating_sub(free)).clamp(1, q.threads);
        q.kept = q.threads - may;
        // together they never have more than that: the busiest ones give up theirs, so every build keeps some
        while q.run.iter().map(|j| j.used).sum::<usize>() > may { if let Some(j) = q.run.iter_mut().max_by_key(|j| j.used) { j.used -= 1; } }
        self.read_past(dir);
        let off = crate::history::local_offset_ms();
        let midnight = ((now + off) / 864e5).floor() * 864e5 - off;
        q.past = self.past.iter().rev().filter(|p| p.end >= midnight).take(40).cloned().collect();
        (q.cpu, q.mem) = (self.load(), free_gb());
        q
    }
    /// How many threads a build uses: its processor time over the last seconds, but at least one for each part it compiles.
    fn used(&mut self, j: &Job, compiles: bool, now: f64) -> usize {
        let v = self.cpu.entry(j.pid).or_default();
        if v.last().is_some_and(|l| j.cpu < l.1) { v.clear(); } // another build with its number
        v.push((now, j.cpu));
        v.retain(|x| now - x.0 <= 4_000.0);
        let (a, b) = (v[0], v[v.len() - 1]);
        let busy = if b.0 - a.0 >= 900.0 { ((b.1 - a.1) / (b.0 - a.0)).round() as usize } else { 0 };
        busy.max(if compiles { j.now.len() } else { 0 }).clamp(1, j.limit.max(1))
    }
    /// The last builds, read again only when the file grew. Its last 300 KB are some thousand builds.
    fn read_past(&mut self, dir: &Path) {
        use std::io::{Read, Seek, SeekFrom};
        let f = dir.join("history.tsv");
        let Ok(m) = std::fs::metadata(&f) else { self.past.clear(); self.past_at = None; return };
        let at = m.modified().ok().map(|t| (m.len(), t));
        if at.is_some() && at == self.past_at { return; }
        let mut b = vec![];
        let ok = std::fs::File::open(&f).and_then(|mut h| { h.seek(SeekFrom::Start(m.len().saturating_sub(300_000)))?; h.read_to_end(&mut b) });
        if ok.is_ok() { (self.past, self.past_at) = (String::from_utf8_lossy(&b).lines().filter_map(past_line).collect(), at); }
    }
    /// The processor's load since the last look, in percent.
    fn load(&mut self) -> u32 {
        use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
        let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        if unsafe { GetSystemTimes(&mut i, &mut k, &mut u) } == 0 { return 0; }
        let n = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        let (idle, all) = (n(i), n(k) + n(u)); // (kernel time has the idle time in it)
        let was = self.idle.replace((idle, all)).unwrap_or((0, 0));
        let d = all.saturating_sub(was.1);
        if d == 0 { 0 } else { (100 - (100 * idle.saturating_sub(was.0) / d).min(100)) as u32 }
    }
}
fn past_line(l: &str) -> Option<Past> {
    let c: Vec<&str> = l.split('\t').collect();
    if c.len() < 10 { return None; }
    Some(Past { end: c[0].parse().ok()?, root: c[1].into(), from: c[3].into(), chat: c[4].into(), ran: c[6].parse().ok()?, code: c[7].parse().ok()?, args: c[9].trim_end().into() })
}
fn free_gb() -> u32 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 { 0 } else { (m.ullAvailPhys >> 30) as u32 }
}

static QUEUE: LazyLock<Mutex<Arc<Queue>>> = LazyLock::new(Default::default);
/// When the Builds view was last on screen (ms).
static VIEWED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static READER: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();
fn wake() { if let Some(t) = READER.get() { t.unpark(); } }

/// The queue as last read; the first call starts the thread that reads it: every second while the view is on screen (`view`), else only its
/// mode, every 3 s. UI thread, no IO. `demo` = the made-up one.
pub fn queue(ctx: &eframe::egui::Context, view: bool, demo: bool) -> Arc<Queue> {
    use std::sync::atomic::Ordering::Relaxed;
    if demo { return Arc::new(demo_queue()); }
    let now = crate::util::now_ms() as u64;
    if view && now.saturating_sub(VIEWED.swap(now, Relaxed)) > VIEW_MS { wake(); }
    READER.get_or_init(|| {
        let ctx = ctx.clone();
        std::thread::Builder::new().name("buildq".into()).spawn(move || {
            let mut look = Look::default();
            loop {
                let now = crate::util::now_ms();
                let view = (now as u64).saturating_sub(VIEWED.load(Relaxed)) <= VIEW_MS;
                let q = if view { look.all(&dir(), now, &alive) } else { let was = QUEUE.lock().unwrap().clone(); look.head(&dir()).with_list(&was) };
                let old = std::mem::replace(&mut *QUEUE.lock().unwrap(), Arc::new(q.clone()));
                // (the view's times go on by themselves)
                if view || *old != q { ctx.request_repaint(); }
                std::thread::park_timeout(std::time::Duration::from_millis(if view { 1000 } else { 3000 }));
            }
        }).expect("a thread for the build queue").thread().clone()
    });
    QUEUE.lock().unwrap().clone()
}
/// The view counts as on screen this long after it was drawn (it draws itself again each second).
const VIEW_MS: u64 = 2_500;

/// The home demo's queue: the builds its rows speak of (`DEMO`), and some that ended.
fn demo_queue() -> Queue {
    let (s, t) = (crate::home_demo::demo_snapshot(), crate::util::now_ms());
    let id = |name: &str| s.sessions.iter().find(|x| x.name == name).map(|x| x.session_id.clone()).unwrap_or_default();
    let (beyond, clipper) = (r"C:\demo\beyond".to_string(), r"C:\demo\clipper".to_string());
    let j = |pid, name: &str, root: &String, args: &str, at: f64, run: f64, last: f64, now: &[&str]| Job { pid, chat: id(name), from: if name.is_empty() { "check" } else { "chat" }.into(), root: root.clone(), args: args.into(), at: t - at, run: if run > 0.0 { t - run } else { 0.0 }, last, now: now.iter().map(|x| x.to_string()).collect(), limit: 12, used: now.len(), ..Default::default() };
    let p = |ago: f64, from: &str, name: &str, root: &String, args: &str, ran: f64, code| Past { end: t - ago, root: root.clone(), from: from.into(), chat: id(name), ran, code, args: args.into() };
    Queue { there: true, mode: "auto".into(), ham_builds: 6, away_builds: 3, away_min: 10, long_min: 3, threads: 16, kept: 4, cpu: 71, mem: 13, full: true,
        run: vec![j(1, "Erosion pass", &beyond, "build --release", 560_000.0, 541_500.0, 1_320_000.0, &["world_gen", "noise_fields", "wgpu_core", "naga", "heightmap", "render_graph", "mesh_tools"]), j(2, "Wall jump", &beyond, "test movement", 50_000.0, 40_000.0, 66_000.0, &["movement", "physics"])],
        wait: vec![Job { first: true, ..j(3, "", &clipper, "test --locked", 80_000.0, 0.0, 60_000.0, &[]) }, j(4, "Patrol + chase", &beyond, "test ai::", 90_000.0, 0.0, 60_000.0, &[])],
        first: vec![clipper.clone()],
        past: vec![p(60e3, "chat", "Biome map", &beyond, "test biomes", 48e3, 0), p(200e3, "check", "", &clipper, "check", 35e3, 0), p(420e3, "chat", "Patrol + chase", &beyond, "test ai::", 60e3, 101), p(600e3, "chat", "Pause menu", &beyond, "build", 180e3, 0), p(900e3, "you", "", &clipper, "run", 22e3, 0)],
        ..Default::default() }
}

/// The word for what a chat does, from its last activity line (`Summary::last_activity`): the tool call that runs ("Running Bash: cargo test"),
/// the one before ("Last: Read: x.rs"), or its own words. Between two calls it keeps "reading" and "writing", or the word would jump all the time.
/// The line has its command on one line and cut short: the whole one is among the chat's commands (`ran`), once the console has read it.
pub fn act_word(line: &str, ran: &[crate::console::Entry]) -> &'static str {
    let (runs, what) = match (line.strip_prefix("Running "), line.strip_prefix("Last: ")) { (Some(x), _) => (true, x), (_, Some(x)) => (false, x), _ => return match line.split(' ').next() { Some("Editing" | "Writing") => "writing", Some("Reading") => "reading", _ => "thinking" } };
    let (tool, arg) = what.split_once(": ").unwrap_or((what, ""));
    let w = match tool {
        "Read" | "Grep" | "Glob" | "LS" | "WebFetch" | "WebSearch" | "ToolSearch" => "reading",
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => "writing",
        "Bash" | "PowerShell" | "run" | "Monitor" => command_word(ran.iter().rev().find(|e| e.is_running() && crate::util::clip(&e.command, 140) == arg).map_or(arg, |e| &e.command)),
        _ if what.contains(' ') && arg.is_empty() => command_word(what),
        _ => "working",
    };
    if runs || matches!(w, "reading" | "writing") { w } else { "thinking" }
}

/// A script without the text it feeds to a command (`<<EOF` up to its `EOF`), its lines that go on after a `\` made one.
fn no_heredocs(cmd: &str) -> String {
    let cmd = cmd.replace("\r\n", "\n").replace("\\\n", " ");
    let lines: Vec<&str> = cmd.lines().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < lines.len() {
        let l = lines[i];
        i += 1;
        if let Some((_, r)) = l.split_once("<<").filter(|(_, r)| !r.starts_with('<')) {
            let r = r.trim_start_matches('-').trim_start().trim_start_matches(['"', '\'']);
            let end: String = r.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            // (no such line: it was a `<<` in quotes, a comment or a sum)
            if let Some(n) = lines[i..].iter().position(|x| !end.is_empty() && x.trim() == end) { i += n + 1; }
        }
        out.push_str(l); out.push('\n');
    }
    out
}

/// The commands of a shell script: cut at `&&`, `||`, `;`, `|` and line ends that are not inside quotes, without its comments.
fn pieces(cmd: &str) -> Vec<String> {
    let (mut v, mut quote, mut note) = (vec![String::new()], None, false);
    for c in no_heredocs(cmd).chars() {
        if note && c != '\n' { continue; }
        note = quote.is_none() && c == '#' && v.last().unwrap().trim().is_empty();
        if note { continue; }
        match quote { Some(q) if q == c => quote = None, None if matches!(c, '"' | '\'') => quote = Some(c), None if matches!(c, ';' | '|' | '&' | '\n') => { v.push(String::new()); continue; } _ => {} }
        v.last_mut().unwrap().push(c);
    }
    v
}

/// "testing", "building", "reading" or "running" for a shell command; of several commands in one line the first of these wins, "reading" only when all read.
fn command_word(cmd: &str) -> &'static str {
    let (mut build, mut run, mut read) = (false, false, false);
    for p in pieces(cmd) {
        let mut words = p.split_whitespace().skip_while(|w| matches!(*w, "nice" | "timeout" | "-n" | "time" | "env") || w.contains('=') || w.starts_with(|c: char| c.is_ascii_digit()));
        let Some(first) = words.next() else { continue };
        let name = first.trim_matches(['"', '\'']).rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
        let args: Vec<&str> = words.filter(|w| !w.starts_with(['-', '+'])).collect();
        let sub = args.first().copied().unwrap_or("");
        let any = |x: &str| args.iter().any(|a| a.rsplit(['/', '\\', ':']).next().is_some_and(|a| a.starts_with(x)));
        match name.trim_end_matches(".exe") {
            "cd" | "echo" | "sleep" | "export" | "set" | "true" | "mkdir" => {}
            "pytest" | "jest" | "vitest" | "ctest" => return "testing",
            "cargo" | "go" | "dotnet" => match sub { "test" | "t" | "nextest" | "bench" => return "testing", "build" | "b" | "check" | "c" | "clippy" | "doc" | "install" | "publish" => build = true, _ => run = true },
            "npm" | "npx" | "pnpm" | "yarn" | "bun" | "node" | "python" | "python3" | "py" | "make" | "gradle" | "gradlew" => { if any("test") || any("pytest") || any("vitest") || any("jest") { return "testing"; } if any("build") || any("tsc") || matches!(name.as_str(), "make" | "gradle" | "gradlew") { build = true; } else { run = true; } }
            "tsc" | "ninja" | "msbuild" | "cmake" | "rustc" => build = true,
            "cat" | "ls" | "head" | "tail" | "sed" | "awk" | "grep" | "rg" | "find" | "wc" | "sort" | "uniq" | "cut" | "less" | "diff" | "tree" | "get-content" | "get-childitem" | "select-string" | "select-object" => read = true,
            "git" if matches!(sub, "status" | "log" | "show" | "diff" | "blame" | "grep") => read = true,
            _ => run = true,
        }
    }
    if build { "building" } else if read && !run { "reading" } else { "running" }
}

/// What the chats do, as one frame of the sidebar sees it.
#[derive(Clone, Default)]
pub struct Said { builds: Arc<HashMap<String, Build>>, acts: Arc<HashMap<String, &'static str>> }
static SAID: LazyLock<Mutex<Said>> = LazyLock::new(Default::default);
/// The chat whose build output a click on its row asked for (`ask_output`, taken by the app after the frame).
static OUTPUT: Mutex<Option<String>> = Mutex::new(None);

pub fn now() -> Said { SAID.lock().unwrap().clone() }
pub fn ask_output(chat: &str) { *OUTPUT.lock().unwrap() = Some(chat.into()); }
pub fn take_output() -> Option<String> { OUTPUT.lock().unwrap().take() }
/// The words for each working chat's activity line (state thread, no IO).
pub fn set_acts(acts: HashMap<String, &'static str>) { SAID.lock().unwrap().acts = Arc::new(acts); }
/// Read the queue again while a chat works (`working`), else forget it. IO: backend thread only. True when a row's word changed.
pub fn tick(working: bool) -> bool {
    let t = crate::util::now_ms();
    let new = if working { read(&dir(), &alive) } else { HashMap::new() };
    static SHOWN: Mutex<Vec<(String, String)>> = Mutex::new(vec![]);
    let mut words: Vec<(String, String)> = new.iter().map(|(k, b)| (k.clone(), b.word(t))).collect();
    words.sort();
    SAID.lock().unwrap().builds = Arc::new(new);
    let mut shown = SHOWN.lock().unwrap();
    let moved = *shown != words;
    *shown = words;
    moved
}

impl Said {
    /// The chat's build (the made-up chats of the home demo have made-up ones).
    pub fn build(&self, chat: &str) -> Option<&Build> { self.builds.get(chat).or_else(|| if chat.starts_with("home-") { DEMO.builds.get(chat) } else { None }) }
    /// The word for a chat's row, None = the row shows what it always does. A chat that waits for its own build says so too: its turn ended, the build runs.
    /// `writes` = it is typing a file right now (known before its log has it).
    pub fn word(&self, chat: &str, status: Status, writes: bool) -> Option<String> {
        if !matches!(status, Status::Work | Status::Wait) { return None; }
        // (a program that `cargo run` started can run for hours: what the chat does meanwhile says more)
        if let Some(b) = self.build(chat).filter(|b| !b.app || status == Status::Wait) { return Some(b.word(crate::util::now_ms())); }
        if status != Status::Work { return None; }
        if writes { return Some("writing".into()); }
        self.acts.get(chat).or_else(|| if chat.starts_with("home-") { DEMO.acts.get(chat) } else { None }).map(|w| w.to_string())
    }
}

/// The home demo's chats: one that builds, one that waits for its turn, the rest by their activity line.
static DEMO: LazyLock<Said> = LazyLock::new(|| {
    let (s, t) = (crate::home_demo::demo_snapshot(), crate::util::now_ms());
    let id = |name: &str| s.sessions.iter().find(|x| x.name == name).map(|x| x.session_id.clone()).unwrap_or_default();
    let b = |place, ago: f64, last: f64, args: &str| Build { place, at: t - ago, run: t - ago, last, args: args.into(), ..Default::default() };
    let builds = [(id("Erosion pass"), b(0, 541_500.0, 1_320_000.0, "build --release")), (id("Patrol + chase"), b(2, 90_000.0, 60_000.0, "test ai::"))].into_iter().collect();
    Said { builds: Arc::new(builds), acts: Arc::new(s.sessions.iter().filter_map(|x| Some((x.session_id.clone(), act_word(x.last_activity.as_deref()?, &[])))).collect()) }
});

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_800_000_000_000.0;
    /// A queue folder with these tickets (file name, text).
    fn queue(name: &str, tickets: &[(&str, String)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("catz-buildq-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("jobs")).unwrap();
        for (f, t) in tickets { std::fs::write(d.join("jobs").join(f), t).unwrap(); }
        d
    }
    fn t(pid: u32, chat: &str, state: &str, at: f64, more: &str) -> String { format!("pid={pid}\nstart=7\nat={at}\nstate={state}\ncmd=build\nargs=build --release\nchat={chat}\nprio=2\n{more}") }
    fn words(d: &Path, alive: &dyn Fn(u32, u64) -> bool) -> Vec<(String, String)> {
        let mut v: Vec<_> = read(d, alive).into_iter().map(|(k, b)| (k, b.word(NOW))).collect();
        v.sort(); v
    }
    fn is(v: &[(&str, &str)]) -> Vec<(String, String)> { v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }

    #[test]
    fn tickets_become_words() {
        let run = |s: f64, last: f64| format!("run={}\nlast={last}\nend=1", NOW - s * 1000.0);
        let d = queue("words", &[
            ("1.txt", t(1, "a", "run", NOW, &run(41.0, 100_000.0))),
            ("2.txt", t(2, "b", "run", NOW, &run(41.0, 0.0))),
            ("3.txt", t(3, "c", "run", NOW, &run(500.0, 100_000.0))),
            ("4.txt", t(4, "d", "wait", NOW - 5000.0, "end=1")),
            ("5.txt", t(5, "e", "wait", NOW - 9000.0, "end=1")),
            ("6.txt", t(6, "", "wait", NOW - 1000.0, "from=check\nend=1")), // a board check, asked for last: no chat, no jumping
            ("7.txt", t(7, "f", "run", NOW, &format!("cmd=test\nphase=running\n{}", run(1.0, 100_000.0)))),
            ("8.txt", t(8, "g", "app", NOW, &run(1.0, 100_000.0))),
            ("9.txt.tmp", t(9, "h", "run", NOW, &run(1.0, 0.0))),
        ]);
        assert_eq!(words(&d, &|_, start| start == 7), is(&[("a", "building 41%"), ("b", "building"), ("c", "building"), ("d", "2nd in line"), ("e", "1st in line"), ("f", "testing"), ("g", "running")]));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn half_dead_tickets_dont_count() {
        let d = queue("dead", &[
            ("1.txt", t(1, "gone", "run", NOW, "run=1\nend=1")), // its process ended without taking the ticket along
            ("2.txt", t(2, "half", "run", NOW, "run=1\nen")),    // cut off while written
            ("3.txt", String::new()),
            ("4.txt", t(4, "gone too", "wait", NOW - 9000.0, "end=1")),
            ("5.txt", t(5, "here", "wait", NOW, "end=1")),
            ("6.txt", "no ticket at all\nend=1".into()),
        ]);
        assert_eq!(words(&d, &|pid, _| pid == 5 || pid == 2), is(&[("here", "1st in line")]), "a dead one ahead holds no place");
        // the real check: this process under its own start time, not under another one's
        let me = std::process::id();
        let start = crate::chathost::process_started(me).unwrap();
        assert!(alive(me, start) && !alive(me, start - 1) && !alive(0, 0));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn no_queue_on_this_pc() {
        let d = std::env::temp_dir().join("catz-buildq-not-there");
        assert!(read(&d, &|_, _| true).is_empty());
        std::fs::create_dir_all(&d).unwrap(); // the folder without its `jobs`
        assert!(read(&d, &|_, _| true).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn activity_lines_become_words() {
        for (line, w) in [
            ("Running Read: src/main.rs", "reading"), ("Last: Grep: fn main", "reading"), ("Running Edit: src/a.rs", "writing"), ("Running TodoWrite", "working"),
            ("Running Bash: cd \"/d/x y\" && ~/.cargo/bin/cargo test --quiet 2>&1 | tail -5", "testing"), ("Running Bash: nice -n 19 cargo +nightly build --release", "building"),
            ("Running Bash: rg \"cargo test|a;b\" src | head -3", "reading"), ("Running Bash: cat a.txt; ./deploy.sh", "running"), ("Running PowerShell: Get-Content x", "reading"),
            ("Running Bash: npm run build", "building"), ("Running run: python -m pytest -q", "testing"), ("Running Bash: node tests/test.js", "testing"), ("Running Bash: RUST_LOG=1 cargo run", "running"),
            ("Last: Bash: cargo test", "thinking"), ("I found the cause.", "thinking"), ("You: go on", "thinking"), ("", "thinking"),
        ] { assert_eq!(act_word(line, &[]), w, "{line}"); }
    }

    #[test]
    fn a_script_of_several_lines_is_read_whole() {
        let word = |cmd: &str| {
            let l = serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":cmd}}]}});
            act_word(&format!("Running {}", crate::util::describe_tool("Bash", &serde_json::json!({"command":cmd}))), &crate::console::parse_entries(&[l], 5))
        };
        for (cmd, w) in [
            ("cd /d/app\nnpm test", "testing"), ("# don't skip any\npytest -q", "testing"), ("cd /d/app\r\ncargo build", "building"), ("cargo \\\n  test", "testing"),
            ("cat <<'EOF'\nnpm test\nEOF\nls", "reading"), ("cat <<EOF\nit's\nEOF\ncargo check", "building"), ("echo \"a # b\"; cargo test", "testing"), ("grep x <<< \"$a\"\ncargo test", "testing"),
            ("rg \"<<EOF\" src\ncargo test", "testing"), ("echo $((1<<N))\ncargo build", "building"),
        ] { assert_eq!(word(cmd), w, "{cmd}"); }
        assert_eq!(word(&format!("cd {}\ncargo test", "x/".repeat(100))), "testing", "past where the line is cut");
        assert_eq!(act_word("Running Bash: ls", &crate::console::parse_entries(&[serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":"cargo test"}}]}})], 5)), "reading", "another command's text doesn't count");
    }

    #[test]
    fn only_a_chat_that_works_gets_a_word() {
        let mut s = Said::default();
        s.acts = Arc::new([("a".to_string(), "reading")].into());
        assert_eq!(s.word("a", Status::Work, false).as_deref(), Some("reading"));
        assert_eq!(s.word("a", Status::Work, true).as_deref(), Some("writing"));
        for st in [Status::Need, Status::Wait, Status::Done] { assert_eq!(s.word("a", st, false), None); }
        s.builds = Arc::new([("a".to_string(), Build { place: 12, ..Default::default() })].into());
        assert_eq!(s.word("a", Status::Wait, false).as_deref(), Some("12th in line"), "its turn is over, its build isn't");
        assert_eq!((s.word("a", Status::Need, false), s.word("b", Status::Work, false)), (None, None));
        s.builds = Arc::new([("a".to_string(), Build { place: 2, why: "builds are paused by the user".into(), ..Default::default() })].into());
        assert_eq!(s.word("a", Status::Work, false).as_deref(), Some("builds paused"));
        // a server that `cargo run` started hours ago
        s.builds = Arc::new([("a".to_string(), Build { app: true, ..Default::default() })].into());
        assert_eq!((s.word("a", Status::Work, false).as_deref(), s.word("a", Status::Work, true).as_deref(), s.word("a", Status::Wait, false).as_deref()), (Some("reading"), Some("writing"), Some("running")));
    }

    #[test]
    fn the_hover_says_how_long() {
        let mut b = Build { run: NOW - 60_000.0, last: 180_000.0, args: "build --release".into(), ..Default::default() };
        let r = Build { args: "blender -b ship.blend".into(), ..b.clone() };
        assert!(r.tip(NOW).starts_with("blender -b ship.blend: ") && r.word(NOW).starts_with("rendering"), "{} {}", r.tip(NOW), r.word(NOW));
        assert!(b.tip(NOW).starts_with("cargo build --release: ") && b.tip(NOW).ends_with(" left"), "{}", b.tip(NOW));
        assert!(b.tip(NOW + 300_000.0).ends_with("longer than last time"));
        (b.place, b.why) = (2, "1 ahead".into());
        assert!(b.tip(NOW).ends_with("(1 ahead)"));
    }

    #[test]
    fn the_view_reads_the_whole_queue() {
        let d = queue("view", &[
            ("1.txt", t(1, "a", "run", NOW - 90_000.0, &format!("run={}\nlast=180000\nfrom=chat\nnow=naga,wgpu\nphase=compile\nthreads=3\ncpu=5000\nend=1", NOW - 60_000.0))),
            ("2.txt", t(2, "b", "wait", NOW - 5_000.0, "from=chat\nend=1")),
            ("3.txt", t(3, "", "wait", NOW - 1_000.0, "from=check\nend=1")),
            ("4.txt", t(4, "c", "run", NOW, "from=chat")), // half written
            ("5.txt", t(5, "c", "run", NOW, "end=1")), // its process is gone
            ("6.txt", t(6, "c", "app", NOW, "end=1")),
        ]);
        std::fs::write(d.join("settings.txt"), "mode=here\naway_builds=2\n").unwrap();
        std::fs::write(d.join("history.tsv"), format!("cut\tshort\n{}\tD:\\x\tcheck\tchat\ta\t5\t700\t0\t3\tcheck\n{}\tD:\\x\ttest\tcheck\t\t5\t900\t101\t3\ttest\n{}\tD:\\x\tbuild\tyou\t\t0\t1\t0\t3\tbuild\n", NOW - 3.0 * 864e5, NOW - 2.0, NOW - 1.0)).unwrap();
        let (mut look, live) = (Look::default(), |p: u32, _: u64| p != 5);
        let q = look.all(&d, NOW, &live);
        assert_eq!((q.there, q.off, q.mode.as_str(), q.away_builds, q.away_min), (true, false, "here", 2, 10));
        assert_eq!(q.run.iter().map(|j| (j.pid, j.used)).collect::<Vec<_>>(), [(1, 2)]);
        assert_eq!(q.wait.iter().map(|j| j.pid).collect::<Vec<_>>(), [2, 3], "as they were asked for, a check too");
        assert_eq!(q.past.first().map(|p| (p.from.as_str(), p.code)), Some(("you", 0)));
        assert!(q.past.len() <= 2, "an older day's build stays out");
        // two seconds later it used six seconds of processor time: three threads, its limit
        let run = std::fs::read_to_string(d.join("jobs/1.txt")).unwrap();
        std::fs::write(d.join("jobs/1.txt"), run.replace("cpu=5000", "cpu=17000")).unwrap();
        assert_eq!(look.all(&d, NOW + 2_000.0, &live).run[0].used, 3);
        // two builds that could each fill the limit share it
        let full = |pid, run: f64| t(pid, "a", "run", NOW, &format!("run={run}\nnow=a,b,c\nphase=compile\nthreads=3\nend=1"));
        std::fs::write(d.join("jobs/1.txt"), full(1, NOW - 9.0)).unwrap();
        std::fs::write(d.join("jobs/7.txt"), full(7, NOW - 1.0)).unwrap();
        let q = Look::default().all(&d, NOW, &live);
        assert!(q.run.len() == 2 && q.run.iter().all(|j| j.used > 0) && q.run.iter().map(|j| j.used).sum::<usize>() == q.threads.min(3), "{:?}", q.run);
        std::fs::write(d.join("off"), "").unwrap();
        assert!(look.head(&d).off);
        assert_eq!(look.all(&d.join("none"), NOW, &live), Queue { full: true, ..Default::default() }, "no queue on this PC");
        // The view was closed for a while: its lists are still there when it opens again, with the mode as it is now.
        let was = look.all(&d, NOW, &live); assert!(!was.run.is_empty());
        let now = Queue { mode: "paused".into(), ..look.head(&d) }; assert!(!now.full);
        assert_eq!(now.with_list(&was), Queue { mode: "paused".into(), ..was.clone() });
        assert_eq!(Queue::default().with_list(&was), Queue::default(), "the queue is gone");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_waiting_builds_keep_the_order_the_user_gave_them() {
        let wait = |pid: u32, ago: f64| (format!("{pid}.txt"), t(pid, &format!("c{pid}"), "wait", NOW - ago, "from=chat\nend=1"));
        let files = [wait(1, 900_000.0), wait(2, 5_000.0), wait(3, 4_000.0)];
        let d = queue("order", &files.iter().map(|(f, t)| (f.as_str(), t.clone())).collect::<Vec<_>>());
        let pids = |d: &Path| Look::default().all(d, NOW, &|_, _| true).wait.iter().map(|j| j.pid).collect::<Vec<_>>();
        assert_eq!(pids(&d), [1, 2, 3]);
        set_order_in(&d, &[key(3, 7), key(1, 7)], false).unwrap();
        assert_eq!(pids(&d), [3, 1, 2], "one that isn't listed comes after the listed ones");
        assert_eq!(words(&d, &|_, _| true), is(&[("c1", "2nd in line"), ("c2", "3rd in line"), ("c3", "1st in line")]));
        set_order_in(&d, &[key(2, 8)], false).unwrap();
        assert_eq!(pids(&d), [1, 2, 3], "another process that got the number isn't the one listed");
        set_order_in(&d, &[key(2, 7)], true).unwrap();
        assert_eq!(pids(&d), [1, 2, 3], "a read-only copy writes nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_project_with_priority_goes_before_the_others() {
        let wait = |pid: u32, ago: f64, more: &str| (format!("{pid}.txt"), t(pid, &format!("c{pid}"), "wait", NOW - ago, &format!("{more}end=1")));
        let files = [wait(1, 9_000.0, ""), wait(2, 5_000.0, "first=0\n"), wait(3, 4_000.0, "first=1\n"), wait(4, 3_000.0, "first=1\n")];
        let d = queue("first", &files.iter().map(|(f, t)| (f.as_str(), t.clone())).collect::<Vec<_>>());
        let pids = |d: &Path| Look::default().all(d, NOW, &|_, _| true).wait.iter().map(|j| j.pid).collect::<Vec<_>>();
        assert_eq!(pids(&d), [3, 4, 1, 2]);
        set_order_in(&d, &[key(2, 7), key(4, 7)], false).unwrap();
        assert_eq!(pids(&d), [4, 3, 2, 1], "the dragged order counts within each group");
        assert_eq!(words(&d, &|_, _| true)[3], ("c4".to_string(), "1st in line".to_string()));
        assert_eq!(Look::default().all(&d, NOW, &|_, _| true).plain, [key(2, 7), key(4, 7), key(1, 7), key(3, 7)], "without priorities");
        // the switches: the same folder written another way is the same project
        let set = |v: &[(&str, bool)], passive| set_first_in(&d, &v.iter().map(|(f, on)| (f.to_string(), *on)).collect::<Vec<_>>(), passive).unwrap();
        let first = || Look::default().all(&d, NOW, &|_, _| true).first;
        assert!(first().is_empty());
        set(&[(r"C:\demo\a", true), (r"C:\demo\b", true)], false);
        set(&[("c:/demo/A/", false), (r"C:\demo\b", true)], false);
        assert_eq!(first(), [r"C:\demo\b"]);
        set(&[(r"C:\demo\c", true)], true);
        assert_eq!(first(), [r"C:\demo\b"], "a read-only copy writes nothing");
        // a file that isn't text is left alone
        std::fs::write(d.join("priority.txt"), [0xff, 0xfe, 0x00]).unwrap();
        assert!(set_first_in(&d, &[(r"C:\demo\c".into(), true)], false).is_err());
        assert_eq!(std::fs::read(d.join("priority.txt")).unwrap(), [0xff, 0xfe, 0x00]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_dragged_build_lands_in_the_gap_it_is_dropped_on() {
        let l = || vec!["a".to_string(), "b".into(), "c".into()];
        let is = |from: &str, to, want: Option<[&str; 3]>| assert_eq!(moved(l(), from, to), want.map(|w| w.map(String::from).to_vec()), "{from} to {to}");
        is("c", 0, Some(["c", "a", "b"]));
        is("a", 3, Some(["b", "c", "a"]));
        is("a", 2, Some(["b", "a", "c"]));
        is("b", 1, None);
        is("b", 2, None);
        is("gone", 0, None);
    }

    #[test]
    fn a_drag_saves_only_what_the_user_moved() {
        let l = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // on screen p a b, p for its priority: b goes above a, p stays last
        assert_eq!(regrouped(&l(&["a", "b", "p"]), &l(&["b", "a"])), l(&["b", "a", "p"]));
        assert_eq!(regrouped(&l(&["p", "a", "r", "b"]), &l(&["r", "p"])), l(&["r", "a", "p", "b"]));
    }

    #[test]
    fn the_mode_is_switched_and_the_other_settings_stay() {
        let d = queue("mode", &[]);
        set_mode_in(&d, "paused", false).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("settings.txt")).unwrap(), "mode=paused\n", "no settings yet");
        std::fs::write(d.join("settings.txt"), "here_builds=1\r\nmode=auto\r\nkeep_free_gb=5\r\n").unwrap();
        set_mode_in(&d, "away", false).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("settings.txt")).unwrap(), "here_builds=1\r\nmode=away\r\nkeep_free_gb=5\r\n");
        assert!(set_mode_in(&d, "fast", false).is_err());
        assert_eq!(Look::default().head(&d).mode, "away");
        set_mode_in(&d, "ham", false).unwrap();
        assert_eq!((Look::default().head(&d).mode.as_str(), Look::default().head(&d).ham_builds), ("ham", 6));
        set_mode_in(&d, "away", false).unwrap();
        set_mode_in(&d, "paused", true).unwrap();
        assert_eq!(Look::default().head(&d).mode, "away", "a read-only copy writes nothing");
        // written by hand, with spaces
        std::fs::write(d.join("settings.txt"), "here_builds = 1\nmode = paused\n").unwrap();
        assert_eq!(Look::default().head(&d).mode, "paused");
        set_mode_in(&d, "auto", false).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("settings.txt")).unwrap(), "here_builds = 1\nmode=auto\n");
        let _ = std::fs::remove_dir_all(&d);
    }
}
