//! Full-text search across all chats: a background thread indexes user + assistant text of every
//! transcript (incrementally by file offset), `query` hands it a search, `results` returns the latest hits.
//! Nothing here blocks the UI thread. Text is stored lowercase per chat, capped at `CAP` bytes.
//! The index (file offsets + per-chat text/time/project) is saved to `search-index.bin` in the data folder, so a restart
//! loads it and reads only what was appended since instead of all transcripts again.
#![allow(dead_code)]
use crate::util::*;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Most text kept per chat (bytes).
const CAP: usize = 400_000;
/// Most hits returned.
const MAX_HITS: usize = 200;
/// Characters of context on each side of a match.
const CTX: usize = 60;
/// Saved index file name (in the data folder) and its format tag; bump the tag when `parse_line` or the layout changes.
const INDEX_FILE: &str = "search-index.bin";
const MAGIC: &[u8; 8] = b"CZSRCH02";
/// The tag before messages sent mid-turn were indexed, same layout: its texts are kept (some transcripts are gone by now), its offsets aren't,
/// so every transcript is read anew once.
const MAGIC_NO_MID_TURN: &[u8; 8] = b"CZSRCH01";
/// Least time between saves of the index (about 40 MB) while it keeps changing. A start reads again what was appended since the last one.
const SAVE_EVERY: Duration = Duration::from_secs(12 * 60);
/// Longest the app's end waits for the last save (see `quit`), and how much earlier the thread gives up, so its temp file is gone by then.
const QUIT_WAIT: Duration = Duration::from_secs(3);
const QUIT_SPARE: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub chat_id: String,
    pub project: String,
    pub snippet: String,
    /// Time of the chat's last indexed message (ms), 0 = unknown.
    pub time: f64,
}

/// The latest answer: which query it is for, and the hits.
#[derive(Clone, Debug, Default)]
pub struct Results {
    pub query: String,
    pub hits: Vec<Hit>,
    /// False until the first full pass over the transcripts finished.
    pub ready: bool,
}

#[derive(Default)]
struct Chat { project: String, text: String, time: f64 }

#[derive(Default)]
struct Index { chats: HashMap<String, Chat>, files: HashMap<PathBuf, u64>, dirty: std::cell::Cell<bool> }

/// The text of one transcript line if it is a user/assistant message, or one you sent into a running turn: (text, time, cwd).
fn parse_line(line: &str) -> Option<(String, f64, Option<String>)> {
    if !["\"user\"", "\"assistant\"", "\"queued_command\""].iter().any(|k| line.contains(k)) { return None; }
    let e: Value = serde_json::from_str(line).ok()?;
    let t = vstr(&e, "type")?;
    let c = if t == "user" || t == "assistant" { &e["message"]["content"] } else { crate::transcript::mid_turn(&e)?.0 };
    let mut text = String::new();
    if let Some(s) = c.as_str() { text.push_str(s); }
    else if let Some(a) = c.as_array() {
        for b in a { if vstr(b, "type") == Some("text") { if let Some(s) = vstr(b, "text").filter(|s| !s.starts_with("<system-reminder>")) { if !text.is_empty() { text.push(' '); } text.push_str(s); } } }
    }
    if text.trim().is_empty() { return None; }
    let ts = vstr(&e, "timestamp").and_then(parse_iso).unwrap_or(0.0);
    Some((text, ts, vstr(&e, "cwd").map(String::from)))
}

fn project_name(cwd: &str) -> String { cwd.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(cwd).to_string() }

impl Index {
    /// Read what was appended to the transcripts under `root` since last time. Calls `tick` between files
    /// (it returns true to stop early, e.g. a new query arrived). Returns true when something was added.
    fn scan(&mut self, root: &Path, tick: impl FnMut(&Index) -> bool) -> bool {
        let mut found = vec![];
        crate::usage::walk(root, &mut found);
        self.apply(&found, true, &OnceLock::new(), tick, |_, _| {})
    }

    /// Read what was appended to the files in `found` (path, size, mtime). `full`: `found` lists every transcript, so
    /// offsets of files missing from it are dropped. `grew` hears of each file new bytes were read from (path, mtime).
    /// Once `quit_by` is set it stops after the piece being read, also inside a file (the next run goes on from there).
    fn apply(&mut self, found: &[(PathBuf, u64, f64)], full: bool, quit_by: &OnceLock<Instant>, mut tick: impl FnMut(&Index) -> bool, mut grew: impl FnMut(&Path, f64)) -> bool {
        let mut changed = false;
        // Oldest first: of a chat with a transcript in two folders (a moved project) the one read last from its start stays.
        let mut order: Vec<_> = found.iter().collect();
        order.sort_by(|a, b| a.2.total_cmp(&b.2));
        for (path, size, mtime) in order {
            let off = self.files.get(path).copied().filter(|o| o <= size).unwrap_or(0);
            if *size == off { continue; }
            let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            // A chat already holding `CAP` bytes takes no more text: skip what was appended (its time comes from the file).
            if off > 0 { if let Some(c) = self.chats.get_mut(&id).filter(|c| c.text.len() >= CAP) { c.time = c.time.max(*mtime); self.files.insert(path.clone(), *size); self.dirty.set(true); continue; } }
            let dir = path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let old = if off == 0 { self.chats.remove(&id) } else { None };
            let chat = self.chats.entry(id.clone()).or_default();
            if chat.project.is_empty() { chat.project = dir; }
            let read = read_lines_from(path, off, *size, |text| {
                for line in text.split('\n') {
                    let Some((t, ts, cwd)) = parse_line(line) else { continue };
                    if let Some(c) = cwd { chat.project = project_name(&c); }
                    if ts > chat.time { chat.time = ts; }
                    if chat.text.len() < CAP {
                        let lower = t.to_lowercase();
                        let room = CAP - chat.text.len();
                        let mut end = lower.len().min(room);
                        while !lower.is_char_boundary(end) { end -= 1; }
                        chat.text.push_str(&lower[..end]);
                        chat.text.push('\n');
                    }
                }
                chat.text.len() < CAP && quit_by.get().is_none()
            });
            // Not readable now (or deleted since it was listed): the chat keeps the text it had.
            let Some(new_off) = read else { if let Some(c) = old { self.chats.insert(id, c); } continue };
            // The app ends before a chat read anew was read whole: it keeps the text it had too, and the next run reads it.
            if new_off < *size && chat.text.len() < CAP && quit_by.get().is_some() { if let Some(c) = old { self.chats.insert(id, c); return changed; } }
            grew(path, *mtime);
            // Full: the rest of the file is never read (see above).
            let new_off = if chat.text.len() >= CAP { chat.time = chat.time.max(*mtime); *size } else { new_off };
            self.files.insert(path.clone(), new_off);
            self.dirty.set(true);
            changed = true;
            if tick(self) { return changed; }
        }
        // Only a full listing can tell which files are gone; an empty one (folder unreadable for a moment) drops nothing.
        if !full || found.is_empty() { return changed; }
        let live: std::collections::HashSet<&PathBuf> = found.iter().map(|f| &f.0).collect();
        // Chats whose transcript Claude Code deleted stay searchable (like history.rs keeps its totals).
        let n = self.files.len();
        self.files.retain(|k, _| live.contains(k));
        if n != self.files.len() { self.dirty.set(true); }
        changed
    }

    /// `scan` for the worker: `feed` says which transcripts to look at (a full walk only about once a minute).
    fn scan_feed(&mut self, root: &Path, feed: &mut crate::usage::ChangeFeed, quit_by: &OnceLock<Instant>, tick: impl FnMut(&Index) -> bool) -> bool {
        let p = feed.pass(root);
        for g in &p.gone { if self.files.remove(g).is_some() { self.dirty.set(true); } }
        self.apply(&p.files, p.full, quit_by, tick, |f, m| feed.grew(f, m))
    }

    /// Write the index to `path` (streamed to a per-process temp file, then renamed over). False when it failed.
    fn save(&self, path: &Path) -> bool { self.save_by(path, None) }
    /// `save` that gives up (and removes its temp file) when it isn't done writing at `by`.
    fn save_by(&self, path: &Path, by: Option<Instant>) -> bool {
        let in_time = || if by.is_some_and(|t| Instant::now() >= t) { Err(std::io::Error::from(std::io::ErrorKind::TimedOut)) } else { Ok(()) };
        let tmp = tmp_for(path);
        let done = (|| -> std::io::Result<()> {
            let mut w = BufWriter::with_capacity(1 << 20, fs::File::create(&tmp)?);
            w.write_all(MAGIC)?;
            w.write_all(&(self.files.len() as u32).to_le_bytes())?;
            for (p, off) in &self.files { put(&mut w, p.to_string_lossy().as_bytes())?; w.write_all(&off.to_le_bytes())?; }
            w.write_all(&(self.chats.len() as u32).to_le_bytes())?;
            for (id, c) in &self.chats {
                in_time()?;
                put(&mut w, id.as_bytes())?;
                put(&mut w, c.project.as_bytes())?;
                w.write_all(&c.time.to_le_bytes())?;
                put(&mut w, c.text.as_bytes())?;
            }
            w.flush()?;
            in_time()?;
            w.get_ref().sync_all() // on the disk before the rename: a power cut must not leave NUL bytes under the real name
        })();
        if done.is_err() || fs::rename(&tmp, path).is_err() { let _ = fs::remove_file(&tmp); return false; }
        self.dirty.set(false);
        true
    }

    /// Read a saved index. Empty when there is none; a file that won't parse is moved aside (not overwritten, not under PASSIVE).
    /// `Err` = it is there but can't be read now: it still holds chats whose transcripts are gone, so nothing may be saved over it.
    fn load(path: &Path, tries: u32) -> Result<Index, String> { Ok(load_saved_as(path, tries, passive(), |b| read_index(&mut &b[..]))?.unwrap_or_default()) }

    /// Chats containing every word of `q`, newest first; the snippet is around the last match of the first word.
    fn search(&self, q: &str) -> Vec<Hit> {
        let q = q.trim().to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let Some(first) = words.first() else { return vec![] };
        let mut hits = vec![];
        for (id, c) in &self.chats {
            if !words.iter().all(|w| c.text.contains(w)) { continue; }
            let Some(pos) = c.text.rfind(first) else { continue };
            hits.push(Hit { chat_id: id.clone(), project: c.project.clone(), snippet: snippet(&c.text, pos, first.len()), time: c.time });
        }
        hits.sort_by(|a, b| b.time.total_cmp(&a.time).then_with(|| a.chat_id.cmp(&b.chat_id)));
        hits.truncate(MAX_HITS);
        hits
    }
}

fn passive() -> bool { crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) }

fn put(w: &mut impl Write, b: &[u8]) -> std::io::Result<()> { w.write_all(&(b.len() as u32).to_le_bytes())?; w.write_all(b) }
fn get_u32(r: &mut impl Read) -> Option<u32> { let mut b = [0u8; 4]; r.read_exact(&mut b).ok()?; Some(u32::from_le_bytes(b)) }
fn get_u64(r: &mut impl Read) -> Option<u64> { let mut b = [0u8; 8]; r.read_exact(&mut b).ok()?; Some(u64::from_le_bytes(b)) }
/// A length-prefixed string; reads at most the stated bytes, so a corrupt length can't allocate gigabytes.
fn get_str(r: &mut impl Read) -> Option<String> {
    let n = get_u32(r)? as u64;
    let mut v = vec![];
    if r.take(n).read_to_end(&mut v).ok()? as u64 != n { return None; }
    String::from_utf8(v).ok()
}
fn read_index(r: &mut impl Read) -> Option<Index> {
    let mut m = [0u8; 8];
    r.read_exact(&mut m).ok()?;
    if &m != MAGIC && &m != MAGIC_NO_MID_TURN { return None; }
    let mut idx = Index::default();
    for _ in 0..get_u32(r)? { let p = get_str(r)?; let off = get_u64(r)?; idx.files.insert(PathBuf::from(p), off); }
    for _ in 0..get_u32(r)? {
        let id = get_str(r)?;
        let project = get_str(r)?;
        let time = f64::from_bits(get_u64(r)?);
        let text = get_str(r)?;
        idx.chats.insert(id, Chat { project, text, time });
    }
    let mut extra = [0u8; 1];
    if r.read(&mut extra).ok()? != 0 { return None; } // trailing bytes: not our file
    if &m == MAGIC_NO_MID_TURN { idx.files.clear(); }
    Some(idx)
}

/// About `CTX` characters either side of the match at byte `pos`, whitespace collapsed.
fn snippet(text: &str, pos: usize, len: usize) -> String {
    let mut s = pos;
    for _ in 0..CTX { if s == 0 { break; } s -= 1; while !text.is_char_boundary(s) { s -= 1; } }
    let mut e = (pos + len).min(text.len());
    for _ in 0..CTX { if e >= text.len() { break; } e += 1; while !text.is_char_boundary(e) { e += 1; } }
    let body = text[s..e].split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}{}{}", if s > 0 { "…" } else { "" }, body, if e < text.len() { "…" } else { "" })
}

/// Handle to a search thread. Every handle has its own query and results; handles from `start` share one thread and one
/// index (the PC and the phone used to load the index twice).
pub struct Search { link: Link, res: Arc<Mutex<Results>> }

enum Ask {
    /// A query from one handle: where that handle's answer goes and its text.
    Query(Arc<Mutex<Results>>, String),
    /// The app ends: save the index, say whether it is saved, stop.
    Quit(Sender<bool>),
}

/// The way to one search thread.
#[derive(Clone)]
struct Link { tx: Sender<Ask>, /** when the app stops waiting for the last save; set = a scan under way stops early */ quit_by: Arc<OnceLock<Instant>> }

/// The thread every handle from `Search::start` shares.
static SHARED: OnceLock<Link> = OnceLock::new();

/// The app ends: have the shared thread save its index now. None = there is nothing to wait for (no search ran, a `PASSIVE` copy, or
/// it already stopped). Asked twice (`Backend::shutdown` runs twice on some ways out), both wait until the same moment.
pub fn quit() -> Option<Quitting> { if passive() { return None; } SHARED.get()?.quit(QUIT_WAIT) }

/// A last save under way.
#[must_use]
pub struct Quitting { done: Receiver<bool>, by: Instant }
impl Quitting {
    /// Wait for it, a few seconds at most. false = not saved.
    pub fn wait(self) -> bool { self.done.recv_timeout(self.by.saturating_duration_since(Instant::now())).unwrap_or(false) }
}

impl Link {
    fn quit(&self, max: Duration) -> Option<Quitting> {
        let by = *self.quit_by.get_or_init(|| Instant::now() + max);
        let (tx, done) = channel();
        self.tx.send(Ask::Quit(tx)).ok()?;
        Some(Quitting { done, by })
    }
}

impl Search {
    /// Index `~/.claude/projects`, keeping the index in the data folder between runs. The thread starts with the first handle.
    pub fn start() -> Search {
        let link = SHARED.get_or_init(|| spawn(projects_dir(), Some(data_dir().join(INDEX_FILE)))).clone();
        Search { link, res: Arc::new(Mutex::new(Results::default())) }
    }

    /// Index `root` without saving anything (tests).
    pub fn start_at(root: PathBuf) -> Search { Search::start_with(root, None) }

    /// Index `root` in a thread of its own; with `store`, load the saved index from there first and save it back while it changes.
    pub fn start_with(root: PathBuf, store: Option<PathBuf>) -> Search { Search { link: spawn(root, store), res: Arc::new(Mutex::new(Results::default())) } }

    /// Ask for a search; the answer shows up in `results()` shortly. An empty text clears the hits.
    pub fn query(&self, text: &str) { let _ = self.link.tx.send(Ask::Query(self.res.clone(), text.to_string())); }

    /// The latest hits (a copy; the lock is only held for the clone).
    pub fn results(&self) -> Results { self.res.lock().map(|r| r.clone()).unwrap_or_default() }
}

fn spawn(root: PathBuf, store: Option<PathBuf>) -> Link {
    let (tx, rx) = channel::<Ask>();
    let link = Link { tx, quit_by: Arc::default() };
    let quit_by = link.quit_by.clone();
    std::thread::Builder::new().name("search".into()).spawn(move || worker(root, store, &quit_by, rx)).ok();
    link
}

fn publish(res: &Arc<Mutex<Results>>, idx: &Index, q: &str, ready: bool) {
    let hits = idx.search(q);
    if let Ok(mut r) = res.lock() { *r = Results { query: q.to_string(), hits, ready }; }
}

/// The handles that asked, each with its latest query (one entry per handle), and who waits for the last save.
#[derive(Default)]
struct Clients(Vec<(Arc<Mutex<Results>>, String)>, Vec<Sender<bool>>);

impl Clients {
    /// Take `first` and every waiting query and answer each handle that asked (its newest query only).
    fn answer(&mut self, first: Option<Ask>, rx: &Receiver<Ask>, idx: &Index, ready: bool) {
        let mut asked: Vec<Arc<Mutex<Results>>> = vec![];
        for ask in first.into_iter().chain(rx.try_iter()) {
            let (res, q) = match ask { Ask::Query(res, q) => (res, q), Ask::Quit(done) => { self.1.push(done); continue; } };
            if !asked.iter().any(|a| Arc::ptr_eq(a, &res)) { asked.push(res.clone()); }
            // A handle that was dropped (only the worker still holds its results) needs no answers.
            self.0.retain(|(r, _)| Arc::strong_count(r) > 1 && !Arc::ptr_eq(r, &res));
            self.0.push((res, q));
        }
        for (res, q) in &self.0 { if asked.iter().any(|a| Arc::ptr_eq(a, res)) { publish(res, idx, q, ready); } }
    }
    fn publish_all(&self, idx: &Index, ready: bool) { for (res, q) in &self.0 { publish(res, idx, q, ready); } }
}

/// A saved index that couldn't be read at the start: tried again now and then. Until then the thread works from the transcripts alone
/// and saves nothing.
struct Late { path: PathBuf, next: Instant, wait: Duration, got: Option<Index> }
impl Late {
    fn new(path: PathBuf) -> Late { let wait = Duration::from_secs(1); Late { path, next: Instant::now() + wait, wait, got: None } }
    /// It could be read (now or before).
    fn ready(&mut self) -> bool {
        if self.got.is_none() && Instant::now() >= self.next {
            self.got = Index::load(&self.path, 1).ok();
            self.wait = (self.wait * 2).min(Duration::from_secs(30));
            self.next = Instant::now() + self.wait;
        }
        self.got.is_some()
    }
}

fn worker(root: PathBuf, store: Option<PathBuf>, quit_by: &OnceLock<Instant>, rx: Receiver<Ask>) {
    background_priority();
    let (mut idx, mut late) = (Index::default(), None);
    if let Some(p) = &store {
        match Index::load(p, LOAD_TRIES) { Ok(i) => idx = i, Err(e) => { eprintln!("{e} (trying again)"); late = Some(Late::new(p.clone())); } }
    }
    let mut clients = Clients::default();
    let mut ready = false;
    let mut last_save = Instant::now();
    let mut feed = crate::usage::ChangeFeed::new("search-watch");
    // Saves are skipped in a no-tokens copy (it shares the data folder with the running dashboard).
    let save = |i: &Index, last: &mut Instant| {
        if let Some(p) = &store { if i.dirty.get() && last.elapsed() >= SAVE_EVERY && !passive() { i.save(p); *last = Instant::now(); } }
    };
    // A loaded index can answer a query at once, before the scan of what was appended.
    clients.answer(None, &rx, &idx, false);
    loop {
        if late.as_mut().is_some_and(Late::ready) {
            // It takes the place of what was gathered meanwhile: the next scan reads that again from its offsets.
            idx = late.take().and_then(|l| l.got).unwrap_or_default();
            feed = crate::usage::ChangeFeed::new("search-watch");
            ready = false;
            clients.publish_all(&idx, false);
        }
        // Scan; between files, answer newer queries so they aren't stuck behind the first full read.
        if quit_by.get().is_none() {
            let changed = idx.scan_feed(&root, &mut feed, quit_by, |i| {
                clients.answer(None, &rx, i, false);
                match &mut late { Some(l) => if l.ready() { return true; }, None => save(i, &mut last_save) }
                quit_by.get().is_some()
            });
            if late.as_ref().is_some_and(|l| l.got.is_some()) { continue; }
            if quit_by.get().is_none() {
                if late.is_none() { save(&idx, &mut last_save); }
                let first = !ready;
                ready = true;
                if changed || first { clients.publish_all(&idx, true); }
            }
        }
        if clients.1.is_empty() {
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(ask) => clients.answer(Some(ask), &rx, &idx, ready),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        if !clients.1.is_empty() {
            normal_priority();
            let saved = match &store {
                Some(p) if idx.dirty.get() => late.is_none() && !passive() && idx.save_by(p, quit_by.get().map(|t| *t - QUIT_SPARE)),
                _ => true,
            };
            for done in &clients.1 { let _ = done.send(saved); }
            return;
        }
    }
}

/// Undo `background_priority` (its slow disk access would hold up the app's end).
fn normal_priority() {
    #[cfg(windows)] unsafe { use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_END}; SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A fresh folder per call: tests run in parallel, and two sharing one (both used "e") wiped each other's files.
    fn tmp(tag: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("search-test-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn user(t: &str, ts: &str) -> String { format!("{{\"type\":\"user\",\"timestamp\":\"{ts}\",\"cwd\":\"C:\\\\x\\\\proj\",\"message\":{{\"content\":{}}}}}\n", serde_json::to_string(t).unwrap()) }
    fn asst(t: &str, ts: &str) -> String { format!("{{\"type\":\"assistant\",\"timestamp\":\"{ts}\",\"message\":{{\"content\":[{{\"type\":\"thinking\",\"thinking\":\"secretthought\"}},{{\"type\":\"text\",\"text\":{}}}]}}}}\n", serde_json::to_string(t).unwrap()) }

    #[test]
    fn indexes_user_and_assistant_text_only() {
        let d = tmp("a");
        fs::create_dir_all(d.join("p1")).unwrap();
        fs::write(d.join("p1/c1.jsonl"), user("Fix the Widget bug", "2026-01-01T00:00:00Z") + &asst("Found the Gadget", "2026-01-01T00:01:00Z") + "{\"type\":\"summary\"}\n").unwrap();
        let mut i = Index::default();
        assert!(i.scan(&d, |_| false));
        let h = i.search("widget");
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].chat_id, "c1");
        assert_eq!(h[0].project, "proj");
        assert!(h[0].snippet.contains("widget"));
        assert_eq!(i.search("gadget").len(), 1);
        assert!(i.search("secretthought").is_empty());
        assert!(i.search("widget nomatch").is_empty());
        assert_eq!(i.search("gadget widget").len(), 1);
        assert!(i.search("  ").is_empty());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn incremental_by_offset_and_newest_first() {
        let d = tmp("b");
        fs::create_dir_all(d.join("p")).unwrap();
        let f = d.join("p/old.jsonl");
        fs::write(&f, user("needle one", "2026-01-01T00:00:00Z")).unwrap();
        fs::write(d.join("p/new.jsonl"), user("needle two", "2026-02-01T00:00:00Z")).unwrap();
        let mut i = Index::default();
        i.scan(&d, |_| false);
        assert!(!i.scan(&d, |_| false), "unchanged files are skipped");
        assert_eq!(i.search("needle").iter().map(|h| h.chat_id.as_str()).collect::<Vec<_>>(), ["new", "old"]);
        // append (plus a half-written last line that must wait for its newline)
        let mut s = fs::read_to_string(&f).unwrap();
        s.push_str(&user("later haystack", "2026-03-01T00:00:00Z"));
        s.push_str("{\"type\":\"user\",\"mess");
        fs::write(&f, s).unwrap();
        assert!(i.scan(&d, |_| false));
        assert_eq!(i.search("haystack").len(), 1);
        assert_eq!(i.search("needle").len(), 2);
        assert_eq!(i.search("needle")[0].chat_id, "old", "time moved to the newest message");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn caps_text_per_chat_on_char_boundary() {
        let d = tmp("c");
        fs::create_dir_all(d.join("p")).unwrap();
        let big = "é".repeat(CAP);
        fs::write(d.join("p/big.jsonl"), user(&big, "2026-01-01T00:00:00Z") + &user("tailword", "2026-01-02T00:00:00Z")).unwrap();
        let mut i = Index::default();
        i.scan(&d, |_| false);
        assert!(i.chats["big"].text.len() <= CAP + 1);
        assert!(i.search("tailword").is_empty());
        assert_eq!(i.search("é").len(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn saved_index_reloads_and_reads_only_appended_bytes() {
        let d = tmp("e");
        fs::create_dir_all(d.join("p")).unwrap();
        let f = d.join("p/s.jsonl");
        fs::write(&f, user("persisted Wombat", "2026-01-01T00:00:00Z")).unwrap();
        let store = d.join("search-index.bin");
        let mut i = Index::default();
        i.scan(&d.join("p"), |_| false);
        assert!(i.dirty.get() && i.save(&store) && !i.dirty.get());
        let mut j = Index::load(&store, 1).unwrap();
        assert_eq!(j.search("wombat").len(), 1);
        assert_eq!(j.search("wombat")[0].project, "proj");
        assert!(!j.scan(&d.join("p"), |_| false), "nothing appended, nothing read");
        let mut s = fs::read_to_string(&f).unwrap();
        s.push_str(&user("appended Quokka", "2026-03-01T00:00:00Z"));
        fs::write(&f, s).unwrap();
        assert!(j.scan(&d.join("p"), |_| false));
        assert_eq!((j.search("wombat").len(), j.search("quokka").len()), (1, 1));
        assert_eq!(j.chats["s"].text.matches("wombat").count(), 1, "old text is not read twice");
        let _ = fs::remove_dir_all(&d);
    }

    /// A line Claude Code logs for something put into a running turn.
    fn queued(prompt: Value, mode: &str) -> String { format!("{}\n", serde_json::json!({ "type": "attachment", "timestamp": "2026-01-03T00:00:00Z", "cwd": "C:\\x\\proj", "attachment": { "type": "queued_command", "prompt": prompt, "commandMode": mode } })) }

    /// What you sent into a running turn is found, a text and a list of blocks; notes and notices that come the same way are not.
    #[test]
    fn finds_what_was_sent_mid_turn() {
        let d = tmp("m");
        let block = |t: &str| serde_json::json!({ "type": "text", "text": t });
        fs::write(d.join("a.jsonl"), user("start", "2026-01-01T00:00:00Z") + &queued("also the Walrus".into(), "prompt")
            + &queued(serde_json::json!([block("<system-reminder>\nchanged marmot.rs\n</system-reminder>"), { "type": "image" }, block("and the Puffin")]), "prompt")
            + &queued("<task-notification>marmot</task-notification>".into(), "task-notification")
            + &queued(format!("{}marmot", crate::transcript::DASH_NOTE).into(), "prompt")).unwrap();
        let mut i = Index::default();
        i.scan(&d, |_| false);
        assert_eq!((i.search("walrus").len(), i.search("puffin").len(), i.search("marmot").len()), (1, 1, 0));
        assert_eq!(i.search("walrus")[0].time, parse_iso("2026-01-03T00:00:00Z").unwrap());
        let _ = fs::remove_dir_all(&d);
    }

    /// An index saved before mid-turn messages counted: every transcript is read anew once, chats whose transcript is gone keep their text.
    #[test]
    fn an_older_saved_index_is_read_anew_once() {
        let d = tmp("o");
        fs::create_dir_all(d.join("p")).unwrap();
        let (f, store) = (d.join("p/a.jsonl"), d.join("search-index.bin"));
        let text = user("first Ibex", "2026-01-01T00:00:00Z") + &queued("then the Walrus".into(), "prompt");
        fs::write(&f, &text).unwrap();
        let mut old = Index::default();
        for (id, t) in [("a", "first ibex\n"), ("gone", "deleted ibex\n"), ("locked", "locked ibex\n")] { old.chats.insert(id.into(), Chat { text: t.into(), ..Default::default() }); }
        old.files.insert(f.clone(), text.len() as u64);
        assert!(old.save(&store));
        let mut bytes = fs::read(&store).unwrap();
        bytes[..8].copy_from_slice(b"CZSRCH01");
        fs::write(&store, bytes).unwrap();
        let mut i = Index::load(&store, 1).unwrap();
        assert_eq!(i.search("ibex").len(), 3, "searchable while the transcripts are read");
        // A transcript that is listed but can't be read (deleted meanwhile) doesn't take its chat's text along.
        i.apply(&[(d.join("p/locked.jsonl"), 9, 0.0)], false, &OnceLock::new(), |_| false, |_, _| {});
        assert!(i.scan(&d.join("p"), |_| false));
        assert_eq!((i.search("walrus").len(), i.search("ibex").len(), i.chats["a"].text.matches("ibex").count()), (1, 3, 1));
        assert!(i.save(&store));
        let mut j = Index::load(&store, 1).unwrap();
        assert!(!j.scan(&d.join("p"), |_| false), "only once");
        assert_eq!((j.search("walrus").len(), j.search("ibex").len()), (1, 3));
        let _ = fs::remove_dir_all(&d);
    }

    /// A chat with a transcript in two folders (a moved project), both read from the start: the newer file's text stays.
    #[test]
    fn of_two_transcripts_the_newer_one_counts() {
        let d = tmp("two");
        let mut found = vec![];
        for (dir, word, mtime) in [("a", "newer Tapir", 2.0), ("z", "older Vole", 1.0)] {
            let f = d.join(dir).join("x.jsonl");
            fs::create_dir_all(d.join(dir)).unwrap();
            fs::write(&f, user(word, "2026-01-01T00:00:00Z")).unwrap();
            let size = fs::metadata(&f).unwrap().len();
            found.push((f, size, mtime));
        }
        let mut i = Index::default();
        i.apply(&found, true, &OnceLock::new(), |_| false, |_, _| {});
        assert_eq!(i.search("tapir").len(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn unreadable_saved_index_is_moved_aside() {
        let d = tmp("f");
        let store = d.join("search-index.bin");
        fs::write(&store, b"CZSRCH01   junk").unwrap();
        let i = Index::load(&store, 1).unwrap();
        assert!(i.chats.is_empty() && i.files.is_empty());
        assert!(!store.exists(), "the bad file is not left to be overwritten");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        // a missing file is simply empty
        assert!(Index::load(&d.join("none.bin"), 1).unwrap().chats.is_empty());
        let _ = fs::remove_dir_all(&d);
    }

    /// Manual measurement on the real transcripts: `cargo test --release real_index_size -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_index_size() {
        let store = std::env::temp_dir().join(format!("search-real-{}.bin", std::process::id()));
        let t = Instant::now();
        let mut i = Index::default();
        i.scan(&projects_dir(), |_| false);
        let text: usize = i.chats.values().map(|c| c.text.len()).sum();
        println!("scan {:?}: {} chats, {} MB text", t.elapsed(), i.chats.len(), text >> 20);
        let t = Instant::now();
        assert!(i.save(&store));
        println!("save {:?}: {} MB file", t.elapsed(), fs::metadata(&store).unwrap().len() >> 20);
        drop(i);
        let t = Instant::now();
        let mut j = Index::load(&store, 1).unwrap();
        println!("load {:?}: {} chats", t.elapsed(), j.chats.len());
        let t = Instant::now();
        j.scan(&projects_dir(), |_| false);
        println!("rescan {:?}", t.elapsed());
        let t = Instant::now();
        println!("search 'the': {} hits in {:?}", j.search("the").len(), t.elapsed());
        let _ = fs::remove_file(&store);
    }

    /// Warm scan cost on the real `~/.claude/projects` (read-only, no tokens): a full walk every pass (how the worker ran
    /// before) against passes fed by the watcher. `cargo test --release search_warm_bench -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn search_warm_bench() {
        use crate::usage::tests::thread_cpu;
        let root = projects_dir();
        let mut i = Index::default();
        let mut feed = crate::usage::ChangeFeed::new("search-watch");
        let t = Instant::now();
        i.scan_feed(&root, &mut feed, &OnceLock::new(), |_| false);
        println!("cold scan {:?}: {} chats", t.elapsed(), i.chats.len());
        let n = 20;
        let (t, c) = (Instant::now(), thread_cpu());
        for _ in 0..n { i.scan(&root, |_| false); }
        println!("before (full walk) pass {:?} avg, thread CPU {:.2} ms avg", t.elapsed() / n, (thread_cpu() - c) * 1e3 / n as f64);
        let (mut took, mut k, c) = (Duration::ZERO, 0u32, thread_cpu());
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(500));
            let t = Instant::now(); i.scan_feed(&root, &mut feed, &OnceLock::new(), |_| false); took += t.elapsed(); k += 1;
        }
        println!("after (watched) pass {:?} avg over {k} passes, thread CPU {:.3} ms avg", took / k, (thread_cpu() - c) * 1e3 / k as f64);
    }

    /// A pass over only some files (what the watcher named) reads them and keeps the offsets of the rest.
    #[test]
    fn partial_pass_keeps_other_offsets() {
        let d = tmp("g");
        fs::create_dir_all(d.join("p")).unwrap();
        let (a, b) = (d.join("p/a.jsonl"), d.join("p/b.jsonl"));
        fs::write(&a, user("first koala", "2026-01-01T00:00:00Z")).unwrap();
        fs::write(&b, user("second panda", "2026-01-01T00:00:00Z")).unwrap();
        let mut i = Index::default();
        i.scan(&d, |_| false);
        fs::write(&a, user("first koala", "2026-01-01T00:00:00Z") + &user("later otter", "2026-01-02T00:00:00Z")).unwrap();
        let md = fs::metadata(&a).unwrap();
        let mut grown = vec![];
        assert!(i.apply(&[(a.clone(), md.len(), mtime_ms(&md))], false, &OnceLock::new(), |_| false, |p, _| grown.push(p.to_path_buf())));
        assert_eq!(grown, [a.clone()]);
        assert_eq!(i.search("otter").len(), 1);
        assert!(i.files.contains_key(&b), "an unlisted file keeps its offset");
        assert!(!i.scan(&d, |_| false), "nothing is read again");
        assert_eq!(i.chats["b"].text.matches("panda").count(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    /// The worker's way: after the first full walk, a pass reads what the watcher named (a new file and an append).
    #[test]
    fn watched_pass_finds_new_text() { assert!((0..5).any(|_| watched_pass_round()), "the watcher lost track each time"); }
    /// false = found, but by another full walk, which the watcher may ask for on a busy PC (its thread came up late).
    fn watched_pass_round() -> bool {
        let d = tmp("h");
        fs::create_dir_all(d.join("p")).unwrap();
        let a = d.join("p/a.jsonl");
        fs::write(&a, user("first koala", "2026-01-01T00:00:00Z")).unwrap();
        let mut i = Index::default();
        let mut feed = crate::usage::ChangeFeed::new("search-watch");
        assert!(i.scan_feed(&d, &mut feed, &OnceLock::new(), |_| false));
        fs::create_dir_all(d.join("q")).unwrap();
        fs::write(d.join("q/new.jsonl"), user("fresh lemur", "2026-01-03T00:00:00Z")).unwrap();
        { use std::io::Write; fs::OpenOptions::new().append(true).open(&a).unwrap().write_all(user("added gecko", "2026-01-02T00:00:00Z").as_bytes()).unwrap(); }
        let end = Instant::now() + Duration::from_secs(30);
        while (i.search("lemur").is_empty() || i.search("gecko").is_empty()) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
            i.scan_feed(&d, &mut feed, &OnceLock::new(), |_| false);
        }
        assert_eq!((i.search("lemur").len(), i.search("gecko").len()), (1, 1));
        let walks = feed.full_walks();
        drop(feed);
        let _ = fs::remove_dir_all(&d);
        walks == 1
    }

    fn wait_for(s: &Search, q: &str, ok: impl Fn(&Results) -> bool) -> Results {
        s.query(q);
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let r = s.results();
            if (r.query == q && ok(&r)) || Instant::now() > end { return r; }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The app ends: the index is saved at once, not at the next `SAVE_EVERY`, and the thread stops.
    #[test]
    fn quit_saves_the_index() {
        let d = tmp("q");
        fs::create_dir_all(d.join("p")).unwrap();
        fs::write(d.join("p/a.jsonl"), user("quitting Ocelot", "2026-01-01T00:00:00Z")).unwrap();
        let store = d.join("search-index.bin");
        let s = Search::start_with(d.join("p"), Some(store.clone()));
        assert_eq!(wait_for(&s, "ocelot", |r| r.ready && r.hits.len() == 1).hits.len(), 1);
        assert!(!store.exists(), "not saved on its own yet");
        let t = Instant::now();
        assert!(s.link.quit(Duration::from_secs(60)).unwrap().wait());
        assert!(t.elapsed() < Duration::from_secs(30), "answered, not timed out");
        let i = Index::load(&store, 1).unwrap();
        assert_eq!((i.search("ocelot").len(), i.files.len()), (1, 1));
        // The second `Backend::shutdown` has nothing to wait for any more (or hears that the thread ended).
        let t = Instant::now();
        if let Some(q) = s.link.quit(Duration::from_secs(60)) { q.wait(); }
        assert!(t.elapsed() < Duration::from_secs(30));
        let _ = fs::remove_dir_all(&d);
    }

    /// A save that can't be done in time leaves the old file and no temp file.
    #[test]
    fn save_out_of_time_leaves_the_old_file() {
        let d = tmp("r");
        let store = d.join("search-index.bin");
        let mut i = Index::default();
        i.chats.insert("old".into(), Chat { text: "first lynx".into(), ..Default::default() });
        assert!(i.save(&store));
        i.chats.insert("new".into(), Chat { text: "second lynx".into(), ..Default::default() });
        assert!(!i.save_by(&store, Some(Instant::now())));
        assert_eq!((Index::load(&store, 1).unwrap().search("lynx").len(), fs::read_dir(&d).unwrap().count()), (1, 1));
        let _ = fs::remove_dir_all(&d);
    }

    /// Once the app ends, a scan stops inside a long file; what it read counts, and the next scan goes on from there.
    #[test]
    fn scan_stops_early_when_the_app_ends() {
        let d = tmp("s");
        let f = d.join("long.jsonl");
        let mut text = user("early Heron", "2026-01-01T00:00:00Z");
        text.push_str(&format!("{}\n", "x".repeat(1023)).repeat(17 << 10)); // more than one piece (16 MB)
        text.push_str(&user("later Stork", "2026-01-02T00:00:00Z"));
        fs::write(&f, &text).unwrap();
        fs::write(d.join("other.jsonl"), user("other Crane", "2026-01-01T00:00:00Z")).unwrap();
        let found = [(f.clone(), text.len() as u64, 0.0), (d.join("other.jsonl"), fs::metadata(d.join("other.jsonl")).unwrap().len(), 0.0)];
        let quit_by = OnceLock::from(Instant::now());
        // A chat being read anew keeps the whole text it had, and is read again next time.
        let mut i = Index::default();
        i.chats.insert("long".into(), Chat { text: "early heron\nlater stork\n".into(), ..Default::default() });
        i.apply(&found, true, &quit_by, |_| quit_by.get().is_some(), |_, _| {});
        assert_eq!((i.search("stork").len(), i.files.contains_key(&f)), (1, false));
        let mut i = Index::default();
        assert!(i.apply(&found, true, &quit_by, |_| quit_by.get().is_some(), |_, _| {}));
        assert_eq!((i.search("heron").len(), i.search("stork").len(), i.search("crane").len()), (1, 0, 0));
        assert!(i.files[&f] < text.len() as u64);
        assert!(i.apply(&found, true, &OnceLock::new(), |_| false, |_, _| {}));
        assert_eq!((i.search("stork").len(), i.search("crane").len(), i.chats["long"].text.matches("heron").count()), (1, 1, 1));
        let _ = fs::remove_dir_all(&d);
    }

    /// A saved index another program holds open is not an empty one: nothing is saved over it, and it counts once it can be read.
    #[cfg(windows)]
    #[test]
    fn locked_index_is_kept_and_read_later() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tmp("l");
        fs::create_dir_all(d.join("p")).unwrap();
        fs::write(d.join("p/new.jsonl"), user("fresh Badger", "2026-01-02T00:00:00Z")).unwrap();
        let store = d.join("search-index.bin");
        let mut old = Index::default();
        old.chats.insert("gone".into(), Chat { text: "deleted transcript badger".into(), time: 1.0, ..Default::default() });
        assert!(old.save(&store));
        let bytes = fs::read(&store).unwrap();
        // 4 = FILE_SHARE_DELETE: it can't be read, but a save would get through.
        let lock = || fs::OpenOptions::new().read(true).share_mode(4).open(&store).unwrap();
        let held = lock();
        assert!(Index::load(&store, 1).is_err());
        let s = Search::start_with(d.join("p"), Some(store.clone()));
        assert_eq!(wait_for(&s, "badger", |r| r.ready && r.hits.len() == 1).hits.len(), 1, "the transcripts are searched meanwhile");
        assert!(!s.link.quit(Duration::from_secs(60)).unwrap().wait(), "not saved");
        drop(held);
        assert_eq!(fs::read(&store).unwrap(), bytes);
        // Free again while the thread runs: the old chat is back, and the save has both.
        let held = lock();
        let s = Search::start_with(d.join("p"), Some(store.clone()));
        assert_eq!(wait_for(&s, "badger", |r| r.ready && r.hits.len() == 1).hits.len(), 1);
        drop(held);
        assert_eq!(wait_for(&s, "badger", |r| r.ready && r.hits.len() == 2).hits.len(), 2);
        assert!(s.link.quit(Duration::from_secs(60)).unwrap().wait());
        assert_eq!(Index::load(&store, 1).unwrap().search("badger").len(), 2);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn snippet_handles_unicode_edges() {
        let t = "ééé needle ééé";
        let s = snippet(t, t.find("needle").unwrap(), 6);
        assert_eq!(s, "ééé needle ééé");
    }

    #[test]
    fn thread_answers_queries() {
        let d = tmp("d");
        fs::create_dir_all(d.join("p")).unwrap();
        fs::write(d.join("p/t.jsonl"), user("threaded zebra", "2026-01-01T00:00:00Z")).unwrap();
        let s = Search::start_at(d.clone());
        s.query("zebra");
        let mut ok = false;
        for _ in 0..400 {
            let r = s.results();
            if r.query == "zebra" && r.ready && r.hits.len() == 1 { ok = true; break; }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(ok, "thread should deliver hits");
        let _ = fs::remove_dir_all(&d);
    }

    /// Two handles on one thread (the PC and the phone): each keeps its own query and hits.
    #[test]
    fn handles_share_one_thread_with_their_own_results() {
        let d = tmp("e");
        fs::create_dir_all(d.join("p")).unwrap();
        fs::write(d.join("p/a.jsonl"), user("alpha lion", "2026-01-01T00:00:00Z")).unwrap();
        fs::write(d.join("p/b.jsonl"), user("beta tiger", "2026-01-02T00:00:00Z")).unwrap();
        let pc = Search::start_at(d.clone());
        let phone = Search { link: pc.link.clone(), res: Arc::new(Mutex::new(Results::default())) };
        pc.query("lion");
        phone.query("tiger");
        let done = |s: &Search, q: &str, id: &str| { let r = s.results(); r.query == q && r.ready && r.hits.len() == 1 && r.hits[0].chat_id == id };
        let mut ok = false;
        for _ in 0..400 { if done(&pc, "lion", "a") && done(&phone, "tiger", "b") { ok = true; break; } std::thread::sleep(Duration::from_millis(50)); }
        assert!(ok, "pc {:?} / phone {:?}", pc.results(), phone.results());
        // A new query on one handle leaves the other's answer alone.
        phone.query("beta");
        let mut ok = false;
        for _ in 0..400 { if done(&phone, "beta", "b") { ok = true; break; } std::thread::sleep(Duration::from_millis(50)); }
        assert!(ok && done(&pc, "lion", "a"));
        let _ = fs::remove_dir_all(&d);
    }
}
