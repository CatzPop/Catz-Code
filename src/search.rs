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
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Most text kept per chat (bytes).
const CAP: usize = 400_000;
/// Most hits returned.
const MAX_HITS: usize = 200;
/// Characters of context on each side of a match.
const CTX: usize = 60;
/// Saved index file name (in the data folder) and its format tag; bump the tag when `parse_line` or the layout changes.
const INDEX_FILE: &str = "search-index.bin";
const MAGIC: &[u8; 8] = b"CZSRCH01";
/// Least time between saves of the index while it keeps changing.
const SAVE_EVERY: Duration = Duration::from_secs(90);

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

/// The text of one transcript line if it is a user/assistant message: (text, time, cwd).
fn parse_line(line: &str) -> Option<(String, f64, Option<String>)> {
    if !line.contains("\"user\"") && !line.contains("\"assistant\"") { return None; }
    let e: Value = serde_json::from_str(line).ok()?;
    let t = vstr(&e, "type")?;
    if t != "user" && t != "assistant" { return None; }
    let c = &e["message"]["content"];
    let mut text = String::new();
    if let Some(s) = c.as_str() { text.push_str(s); }
    else if let Some(a) = c.as_array() {
        for b in a { if vstr(b, "type") == Some("text") { if let Some(s) = vstr(b, "text") { if !text.is_empty() { text.push(' '); } text.push_str(s); } } }
    }
    if text.trim().is_empty() { return None; }
    let ts = vstr(&e, "timestamp").and_then(parse_iso).unwrap_or(0.0);
    Some((text, ts, vstr(&e, "cwd").map(String::from)))
}

fn project_name(cwd: &str) -> String { cwd.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(cwd).to_string() }

impl Index {
    /// Read what was appended to the transcripts under `root` since last time. Calls `tick` between files
    /// (it returns true to stop early, e.g. a new query arrived). Returns true when something was added.
    fn scan(&mut self, root: &Path, mut tick: impl FnMut(&Index) -> bool) -> bool {
        let mut found = vec![];
        crate::usage::walk(root, &mut found);
        let mut changed = false;
        for (path, size, mtime) in &found {
            let off = self.files.get(path).copied().filter(|o| o <= size).unwrap_or(0);
            if *size == off { continue; }
            let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            // A chat already holding `CAP` bytes takes no more text: skip what was appended (its time comes from the file).
            if off > 0 { if let Some(c) = self.chats.get_mut(&id).filter(|c| c.text.len() >= CAP) { c.time = c.time.max(*mtime); self.files.insert(path.clone(), *size); self.dirty.set(true); continue; } }
            let dir = path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if off == 0 { self.chats.remove(&id); }
            let chat = self.chats.entry(id).or_default();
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
                chat.text.len() < CAP
            });
            let Some(new_off) = read else { continue };
            // Full: the rest of the file is never read (see above).
            let new_off = if chat.text.len() >= CAP { chat.time = chat.time.max(*mtime); *size } else { new_off };
            self.files.insert(path.clone(), new_off);
            self.dirty.set(true);
            changed = true;
            if tick(self) { return changed; }
        }
        let live: std::collections::HashSet<&PathBuf> = found.iter().map(|f| &f.0).collect();
        // Chats whose transcript Claude Code deleted stay searchable (like history.rs keeps its totals).
        let n = self.files.len();
        self.files.retain(|k, _| live.contains(k));
        if n != self.files.len() { self.dirty.set(true); }
        changed
    }

    /// Write the index to `path` (streamed to a per-process temp file, then renamed over). False when it failed.
    fn save(&self, path: &Path) -> bool {
        let tmp = tmp_for(path);
        let done = (|| -> std::io::Result<()> {
            let mut w = BufWriter::with_capacity(1 << 20, fs::File::create(&tmp)?);
            w.write_all(MAGIC)?;
            w.write_all(&(self.files.len() as u32).to_le_bytes())?;
            for (p, off) in &self.files { put(&mut w, p.to_string_lossy().as_bytes())?; w.write_all(&off.to_le_bytes())?; }
            w.write_all(&(self.chats.len() as u32).to_le_bytes())?;
            for (id, c) in &self.chats {
                put(&mut w, id.as_bytes())?;
                put(&mut w, c.project.as_bytes())?;
                w.write_all(&c.time.to_le_bytes())?;
                put(&mut w, c.text.as_bytes())?;
            }
            w.flush()
        })();
        if done.is_err() || fs::rename(&tmp, path).is_err() { let _ = fs::remove_file(&tmp); return false; }
        self.dirty.set(false);
        true
    }

    /// Read a saved index. Empty when there is none; a file that won't parse is moved aside (not overwritten, not under PASSIVE).
    fn load(path: &Path) -> Index {
        let Ok(f) = fs::File::open(path) else { return Index::default() };
        read_index(&mut BufReader::with_capacity(1 << 20, f)).unwrap_or_else(|| {
            if !crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { let _ = fs::rename(path, path.with_extension(format!("bad-{}.bin", now_ms() as u64))); }
            Index::default()
        })
    }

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
    if &m != MAGIC { return None; }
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

/// Handle to the search thread.
pub struct Search { tx: Sender<String>, res: Arc<Mutex<Results>> }

impl Search {
    /// Start indexing `~/.claude/projects`, keeping the index in the data folder between runs.
    pub fn start() -> Search { Search::start_with(projects_dir(), Some(data_dir().join(INDEX_FILE))) }

    /// Index `root` without saving anything (tests).
    pub fn start_at(root: PathBuf) -> Search { Search::start_with(root, None) }

    /// Index `root`; with `store`, load the saved index from there first and save it back while it changes.
    pub fn start_with(root: PathBuf, store: Option<PathBuf>) -> Search {
        let (tx, rx) = channel::<String>();
        let res = Arc::new(Mutex::new(Results::default()));
        let r2 = res.clone();
        std::thread::Builder::new().name("search".into()).spawn(move || worker(root, store, rx, r2)).ok();
        Search { tx, res }
    }

    /// Ask for a search; the answer shows up in `results()` shortly. An empty text clears the hits.
    pub fn query(&self, text: &str) { let _ = self.tx.send(text.to_string()); }

    /// The latest hits (a copy; the lock is only held for the clone).
    pub fn results(&self) -> Results { self.res.lock().map(|r| r.clone()).unwrap_or_default() }
}

fn publish(res: &Arc<Mutex<Results>>, idx: &Index, q: &str, ready: bool) {
    let hits = idx.search(q);
    if let Ok(mut r) = res.lock() { *r = Results { query: q.to_string(), hits, ready }; }
}

fn worker(root: PathBuf, store: Option<PathBuf>, rx: Receiver<String>, res: Arc<Mutex<Results>>) {
    background_priority();
    let mut idx = store.as_deref().map(Index::load).unwrap_or_default();
    let mut query = String::new();
    let mut ready = false;
    let mut last_save = Instant::now();
    // Saves are skipped in a no-tokens copy (it shares the data folder with the running dashboard).
    let save = |i: &Index, last: &mut Instant| {
        if let Some(p) = &store { if i.dirty.get() && last.elapsed() >= SAVE_EVERY && !crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { i.save(p); *last = Instant::now(); } }
    };
    // A loaded index can answer a query at once, before the scan of what was appended.
    if let Some(q) = rx.try_iter().last() { publish(&res, &idx, &q, false); query = q; }
    loop {
        // Scan; between files, pick up a newer query so it isn't stuck behind the first full read.
        let mut pending: Option<String> = None;
        let changed = idx.scan(&root, |i| {
            if let Some(q) = rx.try_iter().last() { publish(&res, i, &q, false); pending = Some(q); }
            save(i, &mut last_save);
            false
        });
        save(&idx, &mut last_save);
        if let Some(q) = pending { query = q; }
        let first = !ready;
        ready = true;
        if changed || first { publish(&res, &idx, &query, true); }
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(q) => { let q = rx.try_iter().last().unwrap_or(q); query = q; publish(&res, &idx, &query, ready); }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("search-test-{tag}-{}", std::process::id()));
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
        let mut j = Index::load(&store);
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

    #[test]
    fn unreadable_saved_index_is_moved_aside() {
        let d = tmp("f");
        let store = d.join("search-index.bin");
        fs::write(&store, b"CZSRCH01   junk").unwrap();
        let i = Index::load(&store);
        assert!(i.chats.is_empty() && i.files.is_empty());
        assert!(!store.exists(), "the bad file is not left to be overwritten");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        // a missing file is simply empty
        assert!(Index::load(&d.join("none.bin")).chats.is_empty());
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
        let mut j = Index::load(&store);
        println!("load {:?}: {} chats", t.elapsed(), j.chats.len());
        let t = Instant::now();
        j.scan(&projects_dir(), |_| false);
        println!("rescan {:?}", t.elapsed());
        let t = Instant::now();
        println!("search 'the': {} hits in {:?}", j.search("the").len(), t.elapsed());
        let _ = fs::remove_file(&store);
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
        for _ in 0..100 {
            let r = s.results();
            if r.query == "zebra" && r.ready && r.hits.len() == 1 { ok = true; break; }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(ok, "thread should deliver hits");
        let _ = fs::remove_dir_all(&d);
    }
}
