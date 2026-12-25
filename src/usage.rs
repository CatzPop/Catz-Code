// Token usage from every transcript (incremental) and plan limits (status line + stream readings).
use crate::limit_log::{LimitLog, Reading, Which};
use crate::util::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WEEK: f64 = 7.0 * 24.0 * 3600e3;

struct Ev { ts: f64, model: String, sid: String, /** folder it was written in (`history::line_dir`), "" = not known (read by an older version) */ dir: String, inp: u64, out: u64, cr: u64, cc: u64 }
#[derive(Default)]
struct FileRec { offset: u64, events: Vec<Ev>, /** sid -> (what its lines would cost on the API in USD, `pricing::price_line`; the new tokens they stand for, `pricing::line_tokens`) over the whole file (not cut to a week) */ totals: HashMap<String, (f64, u64)>, /** message ids (hashed) counted from this file, freed if it is rewritten */ ids: Vec<u64>,
    /** hash of the file's first `fp_len` bytes: a saved state is only trusted for a file that still starts the same */ fp_len: u32, fp: u64 }

#[derive(Default)]
pub struct UsageScanner { files: HashMap<PathBuf, FileRec>, seen: HashSet<u64>, dirty: bool, feed: ChangeFeed,
    /** the saved state was an older format: the next pass reads every transcript, also ones idle for over a week (their totals) */ read_all: bool }

/// A full walk at least this often, whatever the watcher says.
const FULL_EVERY: Duration = Duration::from_secs(60);
/// A file that grew within this long is stat'ed every pass.
const RECENT: Duration = Duration::from_secs(600);

/// Which transcripts under a folder a pass should look at: all of them (a full walk) once a minute or when the watcher
/// lost track, else only the ones the watcher named plus the ones that grew lately. Each user (usage, search) owns one.
pub(crate) struct ChangeFeed { /** thread name of the watcher */ name: &'static str,
    /** names the transcripts that changed, so a pass reads only those; None until the first pass or while it can't run */ watch: Option<Watcher>,
    /** when the last full walk ran (the safety net, once a minute) */ last_full: Option<Instant>,
    /** files that grew lately: stat'ed every pass too, in case a change notice comes late */ recent: HashMap<PathBuf, Instant>,
    full_walks: u32 }

impl Default for ChangeFeed { fn default() -> Self { ChangeFeed::new("usage-watch") } }

/// What one pass should look at: `(path, size, mtime)` of each file; `full` = every transcript under the root is listed
/// (a file missing from it is gone); `gone` = files named by the watcher that no longer exist (only when not `full`).
pub(crate) struct Pass { pub files: Vec<(PathBuf, u64, f64)>, pub full: bool, pub gone: Vec<PathBuf> }

impl ChangeFeed {
    pub(crate) fn new(name: &'static str) -> ChangeFeed { ChangeFeed { name, watch: None, last_full: None, recent: HashMap::new(), full_walks: 0 } }

    pub(crate) fn pass(&mut self, root: &Path) -> Pass {
        let now = Instant::now();
        if self.watch.as_ref().is_some_and(|w| w.root != root) { self.watch = None; }
        if self.watch.is_none() { self.watch = Watcher::start(root, self.name); } // before the walk, so nothing written during it is missed
        let named = match self.watch.as_ref().map(|w| w.take()) { Some(None) => { self.watch = Watcher::start(root, self.name); None } Some(x) => x, None => None };
        let full = named.as_ref().is_none_or(|(_, all)| *all) || self.last_full.is_none_or(|t| now.duration_since(t) >= FULL_EVERY);
        let (mut files, mut gone) = (vec![], vec![]);
        if full {
            walk(root, &mut files);
            self.last_full = Some(now);
            self.full_walks += 1;
        } else {
            let mut names = named.map(|(n, _)| n).unwrap_or_default();
            self.recent.retain(|_, t| now.duration_since(*t) < RECENT);
            names.extend(self.recent.keys().cloned());
            for p in names {
                match fs::metadata(&p) {
                    Ok(md) if md.is_file() => files.push((p, md.len(), mtime_ms(&md))),
                    Ok(_) => {}
                    Err(_) => if !p.exists() { self.recent.remove(&p); gone.push(p); },
                }
            }
        }
        Pass { files, full, gone }
    }

    /// The caller read new bytes of `p` (last written at `mtime`, ms): if that was lately (or it ends in a half-written
    /// line), stat it every pass for a while.
    pub(crate) fn grew(&mut self, p: &Path, mtime: f64) { if now_ms() - mtime < RECENT.as_millis() as f64 { self.recent.insert(p.to_path_buf(), Instant::now()); } }

    #[cfg(test)]
    pub(crate) fn full_walks(&self) -> u32 { self.full_walks }
}

#[cfg(test)]
impl UsageScanner {
    /// A scanner that has read one transcript with these requests: `(time, output tokens)`.
    pub(crate) fn with_events(evs: &[(f64, u64)]) -> UsageScanner {
        let events = evs.iter().map(|&(ts, out)| Ev { ts, model: "claude-x".into(), sid: "s1".into(), dir: String::new(), inp: 0, out, cr: 0, cc: 0 }).collect();
        UsageScanner { files: [(PathBuf::from("a.jsonl"), FileRec { events, ..Default::default() })].into(), ..Default::default() }
    }
}

/// What the watcher thread saw since the last pass.
#[derive(Default)]
struct Changes { files: HashSet<PathBuf>, /** lost track (buffer overflow, a folder renamed or removed): walk everything */ full: bool, /** the thread stopped */ dead: bool }

/// A directory handle closed by whoever lets go of it last (the thread or the `Watcher`), so `CancelIoEx` never hits a reused handle.
struct DirHandle(usize);
impl Drop for DirHandle { fn drop(&mut self) { unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0 as _); } } }

/// An event handle, closed on drop.
struct Event(windows_sys::Win32::Foundation::HANDLE);
impl Drop for Event { fn drop(&mut self) { unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0); } } }

/// ReadDirectoryChangesW over the whole projects tree on its own thread; it only collects names, the scan does the reading.
struct Watcher { root: PathBuf, changes: Arc<Mutex<Changes>>, stop: Arc<AtomicBool>, dir: Arc<DirHandle> }

impl Watcher {
    fn start(root: &Path, name: &str) -> Option<Watcher> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE, Storage::FileSystem::*};
        let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
        let h = unsafe { CreateFileW(wide.as_ptr(), FILE_LIST_DIRECTORY, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED, std::ptr::null_mut()) };
        if h == INVALID_HANDLE_VALUE || h.is_null() { return None; }
        let dir = Arc::new(DirHandle(h as usize));
        let (changes, stop) = (Arc::new(Mutex::new(Changes::default())), Arc::new(AtomicBool::new(false)));
        let (d, c, s, r) = (dir.clone(), changes.clone(), stop.clone(), root.to_path_buf());
        let (ready, armed) = std::sync::mpsc::channel();
        let ok = std::thread::Builder::new().name(name.into()).spawn(move || { watch_loop(&d, &c, &s, &r, Some(ready)); c.lock().unwrap().dead = true; }).is_ok();
        // Changes count only from the thread's first ReadDirectoryChangesW: wait until it is pending, or a file written right after the
        // caller's walk goes unseen until the next full walk. If that takes too long, the thread asks for another walk once it listens.
        if ok { let _ = armed.recv_timeout(Duration::from_secs(2)); }
        ok.then(|| Watcher { root: root.to_path_buf(), changes, stop, dir })
    }

    /// The files named since the last call and whether a full walk is needed; None if the thread stopped.
    fn take(&self) -> Option<(HashSet<PathBuf>, bool)> {
        let mut c = self.changes.lock().unwrap();
        if c.dead { return None; }
        Some((std::mem::take(&mut c.files), std::mem::take(&mut c.full)))
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        unsafe { windows_sys::Win32::System::IO::CancelIoEx(self.dir.0 as _, std::ptr::null()); }
    }
}

fn watch_loop(dir: &DirHandle, changes: &Mutex<Changes>, stop: &AtomicBool, root: &Path, mut ready: Option<std::sync::mpsc::Sender<()>>) {
    use windows_sys::Win32::{Foundation::{GetLastError, ERROR_NOTIFY_ENUM_DIR}, Storage::FileSystem::*, System::{Threading::CreateEventW, IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED}}};
    let event = Event(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) });
    if event.0.is_null() { return; }
    let mut buf = vec![0u32; 16 << 10]; // 64 KB, DWORD-aligned
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
    loop {
        // Overlapped, so the call returns once Windows is collecting changes. `buf` and `ov` must outlive the read: once it is
        // pending, only leave after GetOverlappedResult.
        let mut ov = OVERLAPPED { hEvent: event.0, ..Default::default() };
        let mut got = 0u32;
        let mut ok = unsafe { ReadDirectoryChangesW(dir.0 as _, buf.as_mut_ptr().cast(), (buf.len() * 4) as u32, 1, filter, std::ptr::null_mut(), &mut ov, None) };
        if ok != 0 {
            // `Watcher::start` stopped waiting: its caller may have walked before this read, so what was written since then is not named.
            if let Some(r) = ready.take() { if r.send(()).is_err() { changes.lock().unwrap().full = true; } }
            // Dropped just before this read, so its cancel hit nothing.
            if stop.load(Ordering::SeqCst) { unsafe { CancelIoEx(dir.0 as _, &ov); } }
            ok = unsafe { GetOverlappedResult(dir.0 as _, &ov, &mut got, 1) };
        }
        if stop.load(Ordering::SeqCst) { return; }
        if ok == 0 {
            if unsafe { GetLastError() } == ERROR_NOTIFY_ENUM_DIR { changes.lock().unwrap().full = true; continue; }
            return;
        }
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), buf.len() * 4) };
        let mut c = changes.lock().unwrap();
        if got == 0 { c.full = true; continue; } // overflow: the names are lost
        let rd = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        let mut i = 0usize;
        loop {
            let (Some(next), Some(action), Some(len)) = (rd(i), rd(i + 4), rd(i + 8)) else { c.full = true; break };
            let Some(name) = bytes.get(i + 12..i + 12 + len as usize) else { c.full = true; break };
            let name: Vec<u16> = name.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            let rel = PathBuf::from(String::from_utf16_lossy(&name));
            if rel.extension().is_some_and(|x| x == "jsonl") { c.files.insert(root.join(rel)); }
            // A folder renamed or removed takes its transcripts along without a notice for each: walk everything.
            // (Folder names here have no dot; a new folder needs nothing, its files are named as they are written.)
            else if action != FILE_ACTION_MODIFIED && action != FILE_ACTION_ADDED && rel.extension().is_none() { c.full = true; }
            if next == 0 { break; }
            i += next as usize;
        }
    }
}

const MAGIC: &[u8; 4] = b"CTU5";
/// CTU5 without the events' folders: still read, only the last hour's split misses them (for an hour).
const MAGIC_V4: &[u8; 4] = b"CTU4";
/// Formats before per-chat totals were (USD, new tokens without cache reads; CTU3 counted cache reads): dropped, and every transcript is read again once.
const MAGIC_OLD: [&[u8; 4]; 3] = [b"CTU1", b"CTU2", b"CTU3"];
/// How many leading bytes of a transcript identify it across restarts.
const FP_BYTES: u64 = 512;

fn fnv(s: &str) -> u64 { fnv_bytes(s.as_bytes()) }
fn fnv_bytes(b: &[u8]) -> u64 { b.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3)) }

/// Hash of the first `n` bytes of a file (None if it has fewer or can't be read).
fn fingerprint(p: &Path, n: u32) -> Option<u64> {
    use std::io::Read;
    let mut buf = vec![0u8; n as usize];
    fs::File::open(p).ok()?.read_exact(&mut buf).ok()?;
    Some(fnv_bytes(&buf))
}

/// `<data_dir>/usage-scan.bin`: what `UsageScanner` has read, so a start only reads what was appended since.
pub fn file() -> PathBuf { data_dir().join("usage-scan.bin") }

#[derive(Clone, Default, Debug)]
pub struct Window { pub input: u64, pub output: u64, pub cache_read: u64, pub cache_write: u64, pub requests: u64 }

#[derive(Clone, Default, Debug)]
pub struct UsageSummary {
    pub last5h: Window,
    pub today: Window,
    pub last7d: Window,
    /// Used since the plan's own 5-hour / weekly window opened (reset time - length), what its percentage covers; None = no reset time known.
    pub five_hour_used: Option<Window>,
    pub seven_day_used: Option<Window>,
    pub by_model_5h: Vec<(String, u64)>,
    pub per_session_today: HashMap<String, (u64, u64)>, // sid -> (output, input incl. cache)
    /// sid -> what the session would have cost on the API since it began (USD, every model and token kind); only for transcripts this scanner read.
    pub per_session_cost: HashMap<String, f64>,
    /// sid -> every token of the session (input, output, cache reads and writes, advisor calls); same transcripts as `per_session_cost`.
    pub per_session_tokens: HashMap<String, u64>,
    pub hourly: [u64; 24],
    /// The last hour in 5-minute slices, oldest first.
    pub last_hour: [Window; 12],
    /// `last_hour` by project and by model (the longer ranges: `TokenHistory`).
    pub last_hour_by: crate::history::Split,
}

// DirEntry::metadata is free on Windows (it comes with the directory listing), so no extra stat per file.
pub(crate) fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64, f64)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(md) = e.metadata() else { continue };
        let p = e.path();
        if md.is_dir() { walk(&p, out); } else if p.extension().is_some_and(|x| x == "jsonl") { out.push((p, md.len(), mtime_ms(&md))); }
    }
}

impl UsageScanner {
    pub fn scan(&mut self) { self.scan_in(&projects_dir()) }

    /// One pass: a full walk of `root` once a minute (or when the watcher can't tell what changed), else only the files
    /// the watcher named plus the ones that grew lately.
    fn scan_in(&mut self, root: &Path) {
        let wall = now_ms();
        let cutoff = wall - WEEK;
        let Pass { files, full, gone } = self.feed.pass(root);
        if full { self.drop_gone(&files); }
        for p in gone { if let Some(rec) = self.files.remove(&p) { for id in &rec.ids { self.seen.remove(id); } self.dirty = true; } }
        for (file, size, mtime) in files {
            if mtime < cutoff && !self.read_all && !self.files.contains_key(&file) { continue; }
            let rec = self.files.entry(file.clone()).or_default();
            if size < rec.offset { for id in &rec.ids { self.seen.remove(id); } *rec = FileRec::default(); self.dirty = true; } // rewritten: count it again from the start
            if size == rec.offset { continue; }
            self.feed.grew(&file, mtime);
            let seen = &mut self.seen;
            let folder = crate::history::transcript_folder(root, &file);
            let start = rec.offset;
            let Some(new_off) = read_lines_from(&file, start, size, |text| { for line in text.split('\n') {
                if !line.contains("\"usage\"") || !line.contains("\"assistant\"") { continue; }
                let Ok(e) = serde_json::from_str::<Value>(line) else { continue };
                if vstr(&e, "type") != Some("assistant") { continue; }
                let m = &e["message"];
                let u = &m["usage"];
                if u.is_null() { continue; }
                if let Some(id) = vstr(m, "id").or(vstr(&e, "requestId")) { let h = fnv(id); if !seen.insert(h) { continue; } rec.ids.push(h); }
                let Some(ts) = vstr(&e, "timestamp").and_then(parse_iso) else { continue };
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                let t = rec.totals.entry(vstr(&e, "sessionId").unwrap_or("").to_string()).or_default();
                t.0 += crate::pricing::price_line(vstr(m, "model").unwrap_or(""), u); t.1 += crate::pricing::line_tokens(u);
                if ts < cutoff { continue; }
                rec.events.push(Ev { ts, model: vstr(m, "model").unwrap_or("?").to_string(), sid: vstr(&e, "sessionId").unwrap_or("").to_string(), dir: crate::history::line_dir(vstr(&e, "cwd").unwrap_or(""), &folder),
                    inp: n("input_tokens"), out: n("output_tokens"), cr: n("cache_read_input_tokens"), cc: n("cache_creation_input_tokens") });
            } true }) else { continue };
            rec.offset = new_off;
            let want = new_off.min(FP_BYTES) as u32;
            if rec.fp_len < want { if let Some(h) = fingerprint(&file, want) { rec.fp_len = want; rec.fp = h; } }
            self.dirty = true;
        }
        if full { self.read_all = false; }
        for rec in self.files.values_mut() {
            if rec.events.first().is_some_and(|e| e.ts < cutoff) { rec.events.retain(|e| e.ts >= cutoff); }
        }
    }

    /// Records (and their message ids) of transcripts that were deleted go now, not at the next start. An empty listing
    /// (folder unreadable for a moment) drops nothing; a file the listing missed but that is still there stays.
    fn drop_gone(&mut self, listed: &[(PathBuf, u64, f64)]) {
        if listed.is_empty() { return; }
        let listed: HashSet<&Path> = listed.iter().map(|(p, _, _)| p.as_path()).collect();
        let gone: Vec<PathBuf> = self.files.keys().filter(|p| !listed.contains(p.as_path()) && !p.exists()).cloned().collect();
        for p in gone { if let Some(rec) = self.files.remove(&p) { for id in &rec.ids { self.seen.remove(id); } self.dirty = true; } }
    }

    /// The saved state, if anything was read since the last call. Save it with `write_atomic` (not under the scanner's lock).
    pub fn take_dirty_bytes(&mut self) -> Option<Vec<u8>> {
        if !self.dirty { return None; }
        self.dirty = false;
        Some(self.encode())
    }

    /// Read the saved state; a file that can't be decoded is moved aside (never overwritten). Records of files that
    /// are gone, shorter than the saved offset or no longer start the same are dropped (they get read again).
    pub fn load(path: &Path) -> UsageScanner {
        let Ok(b) = fs::read(path) else { return UsageScanner::default() };
        let Some(mut s) = decode(&b) else {
            let _ = fs::rename(path, path.with_extension(format!("bad-{}.bin", now_ms() as u64)));
            return UsageScanner::default();
        };
        s.verify();
        s
    }

    fn verify(&mut self) {
        self.files.retain(|p, rec| {
            let Ok(md) = fs::metadata(p) else { return false };
            md.len() >= rec.offset && (rec.fp_len == 0 || fingerprint(p, rec.fp_len) == Some(rec.fp))
        });
        self.seen = self.files.values().flat_map(|r| r.ids.iter().copied()).collect();
    }

    fn encode(&self) -> Vec<u8> {
        let mut strs: Vec<&str> = vec![];
        let mut idx: HashMap<&str, u32> = HashMap::new();
        for rec in self.files.values() {
            for ev in &rec.events { for s in [ev.model.as_str(), ev.sid.as_str(), ev.dir.as_str()] { if !idx.contains_key(s) { idx.insert(s, strs.len() as u32); strs.push(s); } } }
            for sid in rec.totals.keys() { if !idx.contains_key(sid.as_str()) { idx.insert(sid.as_str(), strs.len() as u32); strs.push(sid.as_str()); } }
        }
        let mut o = Vec::with_capacity(1 << 20);
        let put32 = |o: &mut Vec<u8>, v: u32| o.extend_from_slice(&v.to_le_bytes());
        let put64 = |o: &mut Vec<u8>, v: u64| o.extend_from_slice(&v.to_le_bytes());
        o.extend_from_slice(MAGIC);
        put32(&mut o, strs.len() as u32);
        for s in &strs { put32(&mut o, s.len() as u32); o.extend_from_slice(s.as_bytes()); }
        put32(&mut o, self.files.len() as u32);
        for (p, rec) in &self.files {
            let k = p.to_string_lossy();
            put32(&mut o, k.len() as u32); o.extend_from_slice(k.as_bytes());
            put64(&mut o, rec.offset); put32(&mut o, rec.fp_len); put64(&mut o, rec.fp);
            put32(&mut o, rec.totals.len() as u32);
            for (sid, t) in &rec.totals { put32(&mut o, idx[sid.as_str()]); put64(&mut o, t.0.to_bits()); put64(&mut o, t.1); }
            put32(&mut o, rec.ids.len() as u32);
            for id in &rec.ids { put64(&mut o, *id); }
            put32(&mut o, rec.events.len() as u32);
            for ev in &rec.events {
                put64(&mut o, ev.ts.to_bits()); put32(&mut o, idx[ev.model.as_str()]); put32(&mut o, idx[ev.sid.as_str()]); put32(&mut o, idx[ev.dir.as_str()]);
                for v in [ev.inp, ev.out, ev.cr, ev.cc] { put64(&mut o, v); }
            }
        }
        o
    }

    pub fn summary(&self) -> UsageSummary { self.summary_for(&Limits::default()) }

    /// `summary`, with what was used since each of `limits`' windows opened (`five_hour_used`, `seven_day_used`).
    pub fn summary_for(&self, limits: &Limits) -> UsageSummary {
        let now = now_ms();
        let start_of_day = local_midnight_ms();
        let mut s = UsageSummary::default();
        let opened = |l: &Option<Limit>, len: f64| l.as_ref().and_then(|l| l.resets_at).map(|r| r - len);
        let (five_from, week_from) = (opened(&limits.five_hour, FIVE_HOUR_MS), opened(&limits.seven_day, WEEK_MS));
        (s.five_hour_used, s.seven_day_used) = (five_from.map(|_| Window::default()), week_from.map(|_| Window::default()));
        let mut by_model: HashMap<String, u64> = HashMap::new();
        for rec in self.files.values() {
            for (sid, t) in &rec.totals { *s.per_session_cost.entry(sid.clone()).or_default() += t.0; *s.per_session_tokens.entry(sid.clone()).or_default() += t.1; }
            for ev in &rec.events {
                let add = |w: &mut Window| { w.input += ev.inp; w.output += ev.out; w.cache_read += ev.cr; w.cache_write += ev.cc; w.requests += 1; };
                for (from, used) in [(five_from, &mut s.five_hour_used), (week_from, &mut s.seven_day_used)] {
                    if let (Some(from), Some(w)) = (from, used) && ev.ts >= from { add(w); }
                }
                if ev.ts >= now - WEEK { add(&mut s.last7d); }
                if ev.ts >= now - 5.0 * 3600e3 {
                    add(&mut s.last5h);
                    *by_model.entry(ev.model.trim_start_matches("claude-").to_string()).or_default() += ev.out;
                }
                if ev.ts >= start_of_day {
                    add(&mut s.today);
                    let p = s.per_session_today.entry(ev.sid.clone()).or_default();
                    p.0 += ev.out; p.1 += ev.inp + ev.cc + ev.cr;
                }
                let slice = ((now - ev.ts) / 300e3).floor() as i64;
                if (0..12).contains(&slice) {
                    add(&mut s.last_hour[11 - slice as usize]);
                    s.last_hour_by.add(&ev.dir, &ev.model, &Window { input: ev.inp, output: ev.out, cache_read: ev.cr, cache_write: ev.cc, requests: 1 });
                }
                let h_ago = ((now - ev.ts) / 3600e3).floor() as i64;
                if (0..24).contains(&h_ago) { s.hourly[23 - h_ago as usize] += ev.out; }
            }
        }
        let mut bm: Vec<_> = by_model.into_iter().collect();
        bm.sort_by(|a, b| b.1.cmp(&a.1));
        s.by_model_5h = bm;
        s
    }
}

fn decode(b: &[u8]) -> Option<UsageScanner> {
    struct R<'a> { b: &'a [u8], i: usize }
    impl R<'_> {
        fn take(&mut self, n: usize) -> Option<&[u8]> { let s = self.b.get(self.i..self.i.checked_add(n)?)?; self.i += n; Some(s) }
        fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
        fn u64(&mut self) -> Option<u64> { Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
        fn str(&mut self) -> Option<String> { let n = self.u32()? as usize; String::from_utf8(self.take(n)?.to_vec()).ok() }
    }
    let mut r = R { b, i: 0 };
    let magic = r.take(4)?;
    if MAGIC_OLD.iter().any(|m| magic == *m) { return Some(UsageScanner { read_all: true, dirty: true, ..Default::default() }); }
    let v4 = magic == MAGIC_V4;
    if magic != MAGIC && !v4 { return None; }
    let mut strs = vec![];
    for _ in 0..r.u32()? { strs.push(r.str()?); }
    let s = |i: u32| strs.get(i as usize).cloned();
    let mut out = UsageScanner::default();
    for _ in 0..r.u32()? {
        let path = PathBuf::from(r.str()?);
        let mut rec = FileRec { offset: r.u64()?, fp_len: r.u32()?, fp: r.u64()?, ..Default::default() };
        for _ in 0..r.u32()? { let sid = s(r.u32()?)?; let usd = f64::from_bits(r.u64()?); rec.totals.insert(sid, (usd, r.u64()?)); }
        for _ in 0..r.u32()? { rec.ids.push(r.u64()?); }
        for _ in 0..r.u32()? {
            let ts = f64::from_bits(r.u64()?);
            let (model, sid) = (s(r.u32()?)?, s(r.u32()?)?);
            let dir = if v4 { String::new() } else { s(r.u32()?)? };
            rec.events.push(Ev { ts, model, sid, dir, inp: r.u64()?, out: r.u64()?, cr: r.u64()?, cc: r.u64()? });
        }
        out.files.insert(path, rec);
    }
    Some(out)
}

#[cfg(windows)]
fn local_midnight_ms() -> f64 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    let since_midnight = (st.wHour as f64 * 3600.0 + st.wMinute as f64 * 60.0 + st.wSecond as f64) * 1000.0 + st.wMilliseconds as f64;
    now_ms() - since_midnight
}

// ---------- plan limits ----------
pub const FABLE_WINDOW: &str = "seven_day_overage_included";

#[derive(Clone, Debug, Default)]
pub struct Limit { pub pct: f64, pub resets_at: Option<f64>, pub stale: bool }

#[derive(Clone, Debug, Default)]
pub struct Limits {
    pub saved_at: Option<f64>,
    pub five_hour: Option<Limit>,
    pub seven_day: Option<Limit>,
    pub fable: Option<Limit>,
    pub fable_seen_at: Option<f64>,
    /** where each is heading (order of `Which::ALL`), filled in by the state pass (`look_ahead`) */ pub outlook: [Option<Outlook>; 3],
}

impl Limits {
    pub fn look_ahead(&mut self, log: &LimitLog, now: f64) {
        let l = [&self.five_hour, &self.seven_day, &self.fable];
        self.outlook = Which::ALL.map(|w| l[w as usize].as_ref().and_then(|l| forecast(l, w, log.recent(w), now)));
    }
}

pub const FIVE_HOUR_MS: f64 = 5.0 * 3600e3;
pub const WEEK_MS: f64 = 7.0 * 86400e3;

/// Where a limit is heading at the average pace since its window opened (window start = reset - length).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pace { Full(f64), AtReset(f64) }

/// `Full(ts)` = hits 100% at `ts`, before the reset; `AtReset(pct)` = about `pct` when it resets.
/// None when it's already full, just reset, or too early in the window to tell (< 3%, min 10 min).
/// Not shown any more (`forecast` is): board step 5.43 compares the two on real readings.
#[allow(dead_code)]
pub fn projection(l: &Limit, window_ms: f64, now: f64) -> Option<Pace> {
    let reset = l.resets_at?;
    if l.stale || l.pct >= 100.0 || l.pct < 1.0 || reset <= now { return None; }
    let elapsed = now - (reset - window_ms);
    if elapsed < (window_ms * 0.03).max(600e3) { return None; }
    let rate = l.pct / elapsed; // % per ms
    let hit = now + (100.0 - l.pct) / rate;
    Some(if hit < reset { Pace::Full(hit) } else { Pace::AtReset(l.pct + rate * (reset - now)) })
}

/// Where a limit is likely heading (`forecast`). Times are absolute.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outlook {
    /// Full between these two times, both before the reset.
    Full(f64, f64),
    /// Likely full before the reset, at this time at the earliest; with slower use it lasts.
    MayFill(f64),
    /// Not likely to fill: between these percents when it resets.
    AtReset(f64, f64),
    /// It could fill before the reset, but the range is too wide to help.
    TooEarly,
}

impl Outlook {
    /// For the repaint check: moves only when the words on screen could.
    pub fn rounded(&self) -> (u8, i64, i64) {
        let t = |ms: f64| (ms / 300e3).round() as i64;
        match *self { Outlook::Full(a, b) => (0, t(a), t(b)), Outlook::MayFill(a) => (1, t(a), 0), Outlook::AtReset(a, b) => (2, a.round() as i64, b.round() as i64), Outlook::TooEarly => (3, 0, 0) }
    }
}

// The numbers behind `forecast`, first guesses until board step 5.43 checks them on real readings.
/// How much the recent speed counts against the average since the window opened.
const RECENT_SHARE: f64 = 0.5;
/// How uneven use is taken to be before there is anything to measure: standard deviation of a piece's speed, as a share of the speed.
const UNEVEN_GUESS: f64 = 0.7;
/// Half the range in standard deviations (1.28 = about 8 of 10 land inside).
const RANGE_WIDTH: f64 = 1.28;
/// Too early to tell: what the past leaves open is more than this share of the speed, or the percents at the reset are further apart than this.
const TOO_OPEN: f64 = 1.0;
const TOO_WIDE_PCT: f64 = 60.0;
/// The late end this many times further off than the early one, and more than this share of the window later: only the early one is said.
const TOO_WIDE_TIMES: f64 = 4.0;
const CLOSE_ENOUGH: f64 = 0.1;

/// Where `l` is heading, from the speed of the last 45 minutes (a day for the weekly limits) blended with the average since the window opened.
/// The range covers Claude's whole percents and how uneven the use was. `readings` = this limit's, oldest first; ones after `now` are not
/// looked at. With few readings the use between them counts as even, so with none this is the window average.
/// None = nothing to say: no reading of a running window, nothing used, or already full.
pub fn forecast(l: &Limit, which: Which, readings: &[Reading], now: f64) -> Option<Outlook> {
    let (window, recent_span, piece): (f64, f64, f64) = match which { Which::FiveHour => (FIVE_HOUR_MS, 45.0 * 60e3, 30.0 * 60e3), Which::Week | Which::Fable => (WEEK_MS, 86400e3, 86400e3) };
    let reset = l.resets_at?;
    if l.stale || !(1.0..100.0).contains(&l.pct) || reset <= now { return None; }
    let start = reset - window;
    let mut pts = window_points(readings, start, reset, now, l.pct);
    // Readings come with use: none since the last one = a pause. Fable's come from a check every half hour, so there silence says nothing.
    let end = match (which, &pts[1..]) { (Which::Fable, [.., last]) => last.0, _ => now };
    let elapsed = end - start;
    if elapsed < 60e3 { return Some(Outlook::TooEarly); }
    if l.pct < pts[pts.len() - 1].1 - 1.0 { pts.truncate(1); } // the number shown is from another source than the log's last: go by it alone
    let pct = l.pct.max(pts[pts.len() - 1].1);
    pts.retain(|p| p.0 < end);
    pts.push((end, pct));

    // Speeds in % per ms.
    let average = pct / elapsed;
    let span = recent_span.min(elapsed);
    let recent = (pct - pct_at(&pts, end - span)) / span;
    let speed = RECENT_SHARE * recent + (1.0 - RECENT_SHARE) * average;
    // A whole percent is up to half a point off at each end; the window's start is exactly 0.
    let rounding = RECENT_SHARE * 1.0 / span + (1.0 - RECENT_SHARE) * 0.5 / elapsed;
    // How uneven: the speed piece by piece against the average, with one made-up piece for what isn't known yet.
    let (mut n, mut sum) = (1.0, (UNEVEN_GUESS * speed.max(average)).powi(2));
    let mut b = end;
    while b - piece >= start {
        let a = b - piece;
        // A jump across the whole piece with no reading in it: when it was used isn't known.
        if !pts.windows(2).any(|w| w[0].0 <= a && w[1].0 >= b && w[1].1 - w[0].1 > 1.0) { n += 1.0; sum += ((pct_at(&pts, b) - pct_at(&pts, a)) / piece - average).powi(2); }
        b = a;
    }
    let uneven = RANGE_WIDTH * (sum / n).sqrt();
    let (left, room) = (reset - end, 100.0 - pct);
    let ahead = left.min(room / speed);
    let open = rounding + uneven * (piece / elapsed).sqrt();
    // Use from `end` until `t` later, at the slow (-1) or fast (+1) end: the past leaves the speed open, and what comes is as uneven as what was.
    let used = |t: f64, side: f64| speed * t + side * (rounding * t + uneven * (piece * t + piece * t * t / elapsed).sqrt());
    let at_reset = |side: f64| pct + used(left, side).clamp(0.0, room);
    // When that is all of the room (asked only when it is by the reset).
    let full = |side: f64| { let (mut a, mut b) = (0.0, left); for _ in 0..40 { let t = (a + b) / 2.0; if used(t, side) >= room { b = t } else { a = t } } (end + b).max(now) };
    let (slow_fills, fast_fills) = (used(left, -1.0) >= room, used(left, 1.0) >= room);
    // With less time left to 100% than was seen so far it is not early any more, whatever the range.
    if fast_fills && ahead > elapsed && (open > TOO_OPEN * speed.max(average) || at_reset(1.0) - at_reset(-1.0) > TOO_WIDE_PCT) { return Some(Outlook::TooEarly); }
    if speed * left < room { return Some(Outlook::AtReset(at_reset(-1.0), at_reset(1.0))); }
    let early = full(1.0);
    if slow_fills {
        let late = full(-1.0);
        if late - now <= TOO_WIDE_TIMES * (early - now) || late - early <= CLOSE_ENOUGH * window { return Some(Outlook::Full(early, late)); }
    }
    Some(Outlook::MayFill(early))
}

/// The readings of the window from `start` to `reset` as (time, percent), never going down, with the window's start at 0% first.
/// `shown` = the percent the meter has now.
fn window_points(readings: &[Reading], start: f64, reset: f64, now: f64, shown: f64) -> Vec<(f64, f64)> {
    let own: Vec<(f64, f64)> = readings.iter().filter(|r| r.at > start && r.at <= now && r.resets_at.is_some_and(|x| (x - reset).abs() < 600e3)).map(|r| (r.at, r.pct)).collect();
    let mut pts = vec![(start, 0.0)];
    for (i, &(at, pct)) in own.iter().enumerate() {
        let last = pts[pts.len() - 1].1;
        if pct < last - 1.0 { // a point down is the two sources rounding differently
            // Back up right after: an idle session repeated an old number. Else the limit was set back: what came before says nothing.
            if shown >= last - 1.0 && i + 3 >= own.len() || own[i + 1..].iter().take(3).any(|n| n.1 >= last - 1.0) { continue; }
            pts.truncate(1);
        }
        pts.push((at, pct.max(pts[pts.len() - 1].1)));
    }
    pts
}

/// The percent at `t`, in a straight line between the points around it.
fn pct_at(pts: &[(f64, f64)], t: f64) -> f64 {
    let i = pts.partition_point(|p| p.0 <= t);
    if i == 0 { return pts[0].1; }
    let (a, Some(b)) = (pts[i - 1], pts.get(i)) else { return pts[pts.len() - 1].1 };
    a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0)
}

/// Share of the window gone by (0..1): where the meter would be now at an even pace. None when stale or no reset time.
pub fn even_pace(l: &Limit, window_ms: f64, now: f64) -> Option<f64> {
    l.resets_at.filter(|_| !l.stale).map(|r| (1.0 - (r - now) / window_ms).clamp(0.0, 1.0))
}

pub fn stream_limits_file() -> PathBuf { status_dir().join("_stream_limits.json") }

/// Merge limit windows seen in a `claude -p` stream into the shared file (same format as the Node dashboard).
pub fn save_stream_limits(windows: &Value) {
    let Some(w) = windows.as_object() else { return };
    let f = stream_limits_file();
    let prev = read_json(&f).unwrap_or_else(|| json!({ "windows": {} }));
    let mut merged = prev["windows"].as_object().cloned().unwrap_or_default();
    let now = now_ms();
    for (k, v) in w {
        let mut v = v.clone();
        if let Some(o) = v.as_object_mut() { o.insert("seenAt".into(), json!(now)); }
        merged.insert(k.clone(), v);
    }
    let _ = fs::create_dir_all(status_dir());
    write_json(&f, &json!({ "at": now, "windows": merged }));
}

pub fn plan_limits() -> Limits { plan_limits_and_readings().0 }

/// The limits to show, and what the two files say as it was read, for `limit_log`.
pub fn plan_limits_and_readings() -> (Limits, Vec<Reading>) {
    let (sl, f) = (read_json(&stream_limits_file()), read_json(&status_dir().join("_latest_limits.json")));
    (limits_from(sl.as_ref(), f.as_ref(), now_ms()), readings_from(sl.as_ref(), f.as_ref()))
}

fn reset_of(v: &Value) -> Option<f64> {
    if let Some(n) = v.as_f64() { return Some(if n < 1e12 { n * 1000.0 } else { n }); }
    v.as_str().and_then(parse_iso)
}

/// Every window in both files with the time Claude gave it: `seenAt` per window in the stream file (`at` is only its newest one),
/// `savedAt` for the status line. Not `Limits`: those say 0% once the reset is over, which nobody read.
fn readings_from(sl: Option<&Value>, f: Option<&Value>) -> Vec<Reading> {
    let mut out = vec![];
    for (k, which) in [("five_hour", Which::FiveHour), ("seven_day", Which::Week), (FABLE_WINDOW, Which::Fable)] {
        if let Some(w) = sl.map(|s| &s["windows"][k]) && let (Some(at), Some(u)) = (w["seenAt"].as_f64(), w["utilization"].as_f64()) {
            out.extend(Reading::new(at, which, u * 100.0, reset_of(&w["resetsAt"])));
        }
        if which == Which::Fable { continue; } // the status line doesn't have it
        if let Some(f) = f && let w = &f["data"]["rate_limits"][k] && let (Some(at), Some(pct)) = (f["savedAt"].as_f64(), w["used_percentage"].as_f64()) {
            out.extend(Reading::new(at, which, pct, reset_of(&w["resets_at"])));
        }
    }
    out
}

/// Each window comes from the newer of the two files that has it: the status line's `rate_limits` can leave a window
/// out (recent Claude Code sends only `seven_day` there), and then the stream file's copy is used.
fn limits_from(sl: Option<&Value>, f: Option<&Value>, now: f64) -> Limits {
    let mut out = Limits::default();
    let norm = |pct: Option<f64>, reset: Option<f64>| -> Option<Limit> {
        let pct = pct?;
        match reset { Some(r) if r < now => Some(Limit { pct: 0.0, resets_at: None, stale: true }), r => Some(Limit { pct, resets_at: r, stale: false }) }
    };
    let f_saved = f.and_then(|f| f["savedAt"].as_f64());
    let sl_at = sl.and_then(|s| s["at"].as_f64());
    let stream_first = sl.is_some() && (f.is_none() || sl_at > f_saved);
    let from_stream = |k: &str| sl.map(|s| &s["windows"][k]).filter(|x| !x.is_null()).and_then(|x| norm(x["utilization"].as_f64().map(|u| (u * 1000.0).round() / 10.0), reset_of(&x["resetsAt"])));
    let from_line = |k: &str| f.map(|f| &f["data"]["rate_limits"][k]).filter(|x| !x.is_null()).and_then(|x| norm(x["used_percentage"].as_f64(), reset_of(&x["resets_at"])));
    let pick = |k: &str| if stream_first { from_stream(k).or_else(|| from_line(k)) } else { from_line(k).or_else(|| from_stream(k)) };
    out.saved_at = if stream_first { sl_at.or(f_saved) } else { f_saved.or(sl_at) };
    out.five_hour = pick("five_hour");
    out.seven_day = pick("seven_day");
    if let Some(fw) = sl.map(|s| &s["windows"][FABLE_WINDOW]).filter(|v| !v.is_null()) {
        out.fable = norm(fw["utilization"].as_f64().map(|u| (u * 1000.0).round() / 10.0), reset_of(&fw["resetsAt"]));
        out.fable_seen_at = fw["seenAt"].as_f64();
    }
    out
}

/// Per-session numbers written by the status line hook.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct StatusLine { pub model: Option<String>, pub context_pct: Option<f64>, pub cost_usd: Option<f64> }

/// `session_status_line`, read again only when the last read is older than `ttl` (zero = always).
pub fn session_status_line_ttl(session_id: &str, ttl: std::time::Duration) -> Option<StatusLine> {
    use std::{sync::Mutex, time::Instant};
    static CACHE: Mutex<Option<HashMap<String, (Instant, Option<StatusLine>)>>> = Mutex::new(None);
    if !ttl.is_zero() { if let Some((at, v)) = CACHE.lock().unwrap().get_or_insert_default().get(session_id) { if at.elapsed() < ttl { return v.clone(); } } }
    let v = session_status_line(session_id);
    CACHE.lock().unwrap().get_or_insert_default().insert(session_id.to_string(), (Instant::now(), v.clone()));
    v
}

pub fn session_status_line(session_id: &str) -> Option<StatusLine> {
    let f = read_json(&status_dir().join(format!("{session_id}.json")))?;
    let d = &f["data"];
    Some(StatusLine {
        model: vstr(&d["model"], "display_name").or(vstr(&d["model"], "id")).map(Into::into),
        context_pct: d["context_window"]["used_percentage"].as_f64(),
        cost_usd: d["cost"]["total_cost_usd"].as_f64(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[test]
    fn five_hour_kept_when_status_line_omits_it() {
        let now = 1_797_350_000_000.0;
        let sl = json!({ "at": now - 60e3, "windows": { "five_hour": { "utilization": 0.03, "resetsAt": 1_797_363_000 }, "seven_day": { "utilization": 0.78, "resetsAt": 1_797_440_400 } } });
        let line = json!({ "savedAt": now - 1e3, "data": { "rate_limits": { "seven_day": { "used_percentage": 77, "resets_at": 1_797_440_400 } } } });
        let l = limits_from(Some(&sl), Some(&line), now);
        assert_eq!(l.five_hour.map(|l| l.pct), Some(3.0));
        assert_eq!(l.seven_day.map(|l| l.pct), Some(77.0)); // the newer file wins where both have the window
        let l = limits_from(None, Some(&line), now);
        assert!(l.five_hour.is_none() && l.seven_day.is_some());
        let l = limits_from(Some(&sl), None, now);
        assert_eq!(l.seven_day.map(|l| l.pct), Some(78.0));
    }
    #[test]
    fn readings_carry_their_own_time() {
        let now = 1_797_350_000_000.0;
        let sl = json!({ "at": now, "windows": { "five_hour": { "utilization": 0.03, "resetsAt": 1_797_363_000, "seenAt": now }, FABLE_WINDOW: { "utilization": 0.26, "resetsAt": 1_797_440_400, "seenAt": now - 9e5 },
            "seven_day": { "utilization": 0.78, "resetsAt": 1_797_440_400 } } }); // no seenAt: its age isn't known
        let line = json!({ "savedAt": now - 1e3, "data": { "rate_limits": { "seven_day": { "used_percentage": 77, "resets_at": 1_797_440_400 }, "five_hour": { "used_percentage": 90, "resets_at": 1_797_340_000 } } } });
        let r = |at, which, pct, reset: f64| Reading { at, which, pct, resets_at: Some(reset * 1e3) };
        // The status line's 5-hour window was over when it was saved: not a reading, and no 0% either.
        assert_eq!(readings_from(Some(&sl), Some(&line)), [r(now, Which::FiveHour, 3.0, 1_797_363_000.0), r(now - 1e3, Which::Week, 77.0, 1_797_440_400.0), r(now - 9e5, Which::Fable, 26.0, 1_797_440_400.0)]);
        assert!(readings_from(None, None).is_empty() && readings_from(Some(&json!([])), Some(&json!({ "savedAt": now }))).is_empty());
    }
    #[test]
    fn saved_state_roundtrip() {
        let dir = std::env::temp_dir().join(format!("catz-usage-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let (a, b, gone) = (dir.join("a.jsonl"), dir.join("b.jsonl"), dir.join("gone.jsonl"));
        fs::write(&a, "{\"x\":1}\n{\"x\":2}\n").unwrap();
        fs::write(&b, "other file\n").unwrap();
        let mut s = UsageScanner::default();
        let ev = |ts: f64, sid: &str| Ev { ts, model: "claude-x".into(), sid: sid.into(), dir: r"d:\a".into(), inp: 1, out: 2, cr: 3, cc: 4 };
        let mut ra = FileRec { offset: 16, events: vec![ev(now_ms(), "s1"), ev(now_ms(), "s2")], ids: vec![fnv("m1"), fnv("m2")], fp_len: 16, fp: fingerprint(&a, 16).unwrap(), ..Default::default() };
        ra.totals.insert("s1".into(), (0.07, 7)); ra.totals.insert("s2".into(), (0.09, 9));
        s.files.insert(a.clone(), ra);
        s.files.insert(b.clone(), FileRec { offset: 11, ids: vec![fnv("m3")], fp_len: 11, fp: 12345, ..Default::default() }); // wrong fingerprint: dropped
        s.files.insert(gone, FileRec { offset: 5, ..Default::default() }); // missing file: dropped
        s.dirty = true;
        let bytes = s.take_dirty_bytes().unwrap();
        assert!(s.take_dirty_bytes().is_none());
        let mut l = decode(&bytes).unwrap();
        l.verify();
        assert_eq!(l.files.len(), 1);
        assert!(l.seen.contains(&fnv("m1")) && l.seen.contains(&fnv("m2")) && !l.seen.contains(&fnv("m3")));
        let (x, y) = (s.summary(), l.summary());
        assert_eq!((x.last7d.output, x.last7d.requests), (y.last7d.output, y.last7d.requests));
        assert_eq!(y.last7d.requests, 2);
        assert_eq!((y.per_session_cost.get("s2"), y.per_session_tokens.get("s2")), (Some(&0.09), Some(&9)));
        // Shorter than the saved offset (rewritten): dropped.
        fs::write(&a, "{}\n").unwrap();
        let mut l2 = decode(&bytes).unwrap();
        l2.verify();
        assert!(l2.files.is_empty());
        // Garbage / truncated files don't decode.
        assert!(decode(&bytes[..bytes.len() - 3]).is_none() && decode(b"nope").is_none());
        // The last hour's split adds up to its slices.
        let out = |p: Vec<crate::history::Part>| p.iter().map(|p| p.w.output).sum::<u64>();
        assert_eq!(y.last_hour.iter().map(|w| w.output).sum::<u64>(), 4);
        assert_eq!((out(y.last_hour_by.by_project(&[], false)), out(y.last_hour_by.by_model(false))), (4, 4));
        // CTU4 (no folder on the events) keeps its events and offsets.
        let mut v4 = b"CTU4".to_vec();
        let p32 = |o: &mut Vec<u8>, v: u32| o.extend(v.to_le_bytes());
        let p64 = |o: &mut Vec<u8>, v: u64| o.extend(v.to_le_bytes());
        p32(&mut v4, 2); for s in ["claude-x", "s1"] { p32(&mut v4, s.len() as u32); v4.extend(s.as_bytes()); }
        p32(&mut v4, 1); p32(&mut v4, 3); v4.extend(b"a.j"); p64(&mut v4, 16); p32(&mut v4, 0); p64(&mut v4, 0);
        p32(&mut v4, 0); p32(&mut v4, 0); p32(&mut v4, 1);
        p64(&mut v4, now_ms().to_bits()); p32(&mut v4, 0); p32(&mut v4, 1); for v in [1, 2, 3, 4] { p64(&mut v4, v); }
        let o = decode(&v4).unwrap();
        assert!(!o.read_all && o.files[Path::new("a.j")].offset == 16);
        assert_eq!(o.summary().last_hour_by.by_project(&[], false)[0].name, "Unknown");
        // The format before USD totals: nothing kept, every transcript read again once.
        for m in MAGIC_OLD { let mut old = bytes.clone(); old[..4].copy_from_slice(m);
            let o = decode(&old).unwrap();
            assert!(o.read_all && o.files.is_empty() && o.dirty); }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleted_transcripts_drop_while_running() {
        let dir = std::env::temp_dir().join(format!("catz-usage-gone-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let (a, b, c) = (dir.join("a.jsonl"), dir.join("b.jsonl"), dir.join("c.jsonl"));
        fs::write(&a, "x\n").unwrap();
        fs::write(&c, "x\n").unwrap();
        let mut s = UsageScanner::default();
        for (p, id) in [(&a, "m1"), (&b, "m2"), (&c, "m3")] { s.files.insert(p.clone(), FileRec { ids: vec![fnv(id)], ..Default::default() }); s.seen.insert(fnv(id)); }
        s.drop_gone(&[]);
        assert_eq!(s.files.len(), 3, "an empty listing drops nothing");
        s.drop_gone(&[(a.clone(), 2, 0.0)]);
        assert!(s.files.contains_key(&a) && s.files.contains_key(&c) && !s.files.contains_key(&b), "only the file that is really gone");
        assert!(s.seen.contains(&fnv("m1")) && !s.seen.contains(&fnv("m2")) && s.dirty);
        let _ = fs::remove_dir_all(&dir);
    }

    /// CPU seconds (kernel + user) of the calling thread.
    pub(crate) fn thread_cpu() -> f64 {
        unsafe {
            use windows_sys::Win32::{Foundation::FILETIME, System::Threading::{GetCurrentThread, GetThreadTimes}};
            let z = || FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut c, mut e, mut k, mut u) = (z(), z(), z(), z());
            if GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) == 0 { return 0.0; }
            let s = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
            s(k) + s(u)
        }
    }

    /// CPU seconds (kernel + user) of the whole process.
    fn process_cpu() -> f64 {
        unsafe {
            use windows_sys::Win32::{Foundation::FILETIME, System::Threading::{GetCurrentProcess, GetProcessTimes}};
            let z = || FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut c, mut e, mut k, mut u) = (z(), z(), z(), z());
            if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) == 0 { return 0.0; }
            let s = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
            s(k) + s(u)
        }
    }

    /// Warm scan time and CPU on the real `~/.claude/projects` (read-only, no tokens):
    /// `cargo test --release usage_warm_bench -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn usage_warm_bench() {
        let mut s = UsageScanner::default();
        let t = Instant::now();
        s.scan();
        println!("cold scan {:?}", t.elapsed());
        let n = 20;
        let (t, c) = (Instant::now(), thread_cpu());
        for _ in 0..n { s.feed.last_full = None; s.scan(); }
        println!("full-walk pass {:?} avg, thread CPU {:.2} ms avg", t.elapsed() / n, (thread_cpu() - c) * 1e3 / n as f64);
        // Incremental passes the way the app runs them, but every 0.5 s for 15 s; the rest of the process's CPU is the watcher thread.
        let (walks, mut took, mut named) = (s.feed.full_walks, Duration::ZERO, HashSet::new());
        let (c0, p0, mut k) = (thread_cpu(), process_cpu(), 0u32);
        let end = Instant::now() + Duration::from_secs(40);
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(500));
            if let Some(w) = &s.feed.watch { named.extend(w.changes.lock().unwrap().files.iter().cloned()); }
            let t = Instant::now(); s.scan(); took += t.elapsed(); k += 1;
        }
        let (tc, pc) = (thread_cpu() - c0, process_cpu() - p0);
        println!("incremental pass {:?} avg ({k} passes, {} full walks among them), scan thread CPU {:.3} ms avg, rest of the process {:.1} ms over 40 s",
            took / k, s.feed.full_walks - walks, tc * 1e3 / k as f64, (pc - tc) * 1e3);
        println!("watcher named {} transcripts; growing lately: {}", named.len(), s.feed.recent.len());
        for p in named.iter().take(5) { println!("  {}", p.display()); }
    }

    /// Passes that read only what the watcher named end with the same totals as a full walk of the same folder.
    #[test]
    fn watched_pass_equals_full_walk() { assert!((0..5).any(watched_pass_round), "the watcher lost track each time"); }
    /// false = the watcher lost track and asks for a full walk, as it may on a busy PC (its thread came up late): nothing to compare then.
    fn watched_pass_round(n: u32) -> bool {
        let root = std::env::temp_dir().join(format!("catz-usage-watch-{}-{n}-{}", std::process::id(), now_ms() as u64));
        let p1 = root.join("proj-one");
        fs::create_dir_all(&p1).unwrap();
        let line = |id: &str, sid: &str, out: u64| format!("{{\"type\":\"assistant\",\"sessionId\":\"{sid}\",\"timestamp\":\"2099-01-01T00:00:00.000Z\",\"message\":{{\"id\":\"{id}\",\"model\":\"claude-x\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":{out},\"cache_read_input_tokens\":3,\"cache_creation_input_tokens\":4}}}}}}\n");
        let (a, b, gone) = (p1.join("a.jsonl"), p1.join("b.jsonl"), p1.join("gone.jsonl"));
        fs::write(&a, line("m1", "s1", 10) + &line("m2", "s1", 20)).unwrap();
        fs::write(&b, line("m3", "s2", 30) + &line("m4", "s2", 40)).unwrap();
        fs::write(&gone, line("m5", "s3", 50)).unwrap();
        let mut s = UsageScanner::default();
        s.scan_in(&root);
        assert!(s.feed.watch.is_some(), "the watcher starts");
        assert_eq!((s.feed.full_walks, s.files.len()), (1, 3));
        // "claude-x" is priced like the dearest model: $8 in, $40 out, $0.20 cache read, $10 cache write (5 min) per million
        let usd = |outs: &[u64]| -> f64 { outs.iter().map(|o| (8.0 + 40.0 * *o as f64 + 3.0 * 0.20 + 4.0 * 10.0) / 1e6).sum() };
        assert!((s.summary().per_session_cost["s3"] - usd(&[50])).abs() < 1e-12);
        assert_eq!(s.summary().per_session_tokens["s3"], 1 + 50 + 4, "cache reads (3) left out");
        // Append, a new file in a new folder, a rewrite (shorter) and a delete.
        let c = root.join("proj-two").join("sub").join("c.jsonl");
        fs::create_dir_all(c.parent().unwrap()).unwrap();
        { use std::io::Write; fs::OpenOptions::new().append(true).open(&a).unwrap().write_all(line("m6", "s1", 60).as_bytes()).unwrap(); }
        fs::write(&c, line("m7", "s4", 70)).unwrap();
        fs::write(&b, line("m8", "s2", 1)).unwrap();
        fs::remove_file(&gone).unwrap();
        let want: HashSet<PathBuf> = [a.clone(), b.clone(), c.clone(), gone.clone()].into();
        let mut got = HashSet::new();
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let (full, dead) = { let w = s.feed.watch.as_ref().unwrap(); let c = w.changes.lock().unwrap(); got.extend(c.files.iter().cloned()); (c.full, c.dead) };
            if full { drop(s); let _ = fs::remove_dir_all(&root); return false; }
            if want.is_subset(&got) { break; }
            assert!(!dead && Instant::now() < end, "watcher named {got:?}, stopped: {dead}");
            std::thread::sleep(Duration::from_millis(20));
        }
        s.scan_in(&root);
        assert_eq!(s.feed.full_walks, 1, "read only the named files, no walk");
        let mut f = UsageScanner::default();
        f.feed.watch = Watcher::start(&root, "usage-watch");
        f.scan_in(&root);
        let keys = |s: &UsageScanner| { let mut k: Vec<_> = s.files.keys().cloned().collect(); k.sort(); k };
        assert_eq!(keys(&s), keys(&f));
        assert_eq!(keys(&s), { let mut k = vec![a.clone(), b.clone(), c.clone()]; k.sort(); k });
        let (x, y) = (s.summary(), f.summary());
        let mut tx: Vec<_> = x.per_session_cost.into_iter().collect(); tx.sort_by(|a, b| a.0.cmp(&b.0));
        let mut ty: Vec<_> = y.per_session_cost.into_iter().collect(); ty.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(tx.len(), ty.len());
        for ((ka, va), (kb, vb)) in tx.iter().zip(&ty) { assert!(ka == kb && (va - vb).abs() < 1e-12); }
        let want = [("s1", usd(&[10, 20, 60])), ("s2", usd(&[1])), ("s4", usd(&[70]))];
        assert_eq!(tx.len(), want.len());
        for ((k, v), (wk, wv)) in tx.iter().zip(want) { assert!(k == wk && (v - wv).abs() < 1e-12, "{k} {v} vs {wv}"); }
        assert_eq!((x.last7d.output, x.last7d.requests), (y.last7d.output, y.last7d.requests));
        assert_eq!(x.per_session_tokens, y.per_session_tokens);
        assert_eq!(x.per_session_tokens["s1"], 3 * 5 + 10 + 20 + 60);
        assert_eq!(s.seen, f.seen);
        drop(s); drop(f);
        let _ = fs::remove_dir_all(&root);
        true
    }

    /// A watcher that listens only after `Watcher::start` gave up waiting asks for a full walk, and one dropped before its first
    /// read (the cancel hit nothing) still ends.
    #[test]
    fn late_watcher_asks_for_a_walk_and_stops() {
        let root = std::env::temp_dir().join(format!("catz-usage-late-{}-{}", std::process::id(), now_ms() as u64));
        fs::create_dir_all(&root).unwrap();
        // Only the handle of a real watcher: its own thread ends first, so the loop below is the only reader.
        let w = Watcher::start(&root, "usage-watch").unwrap();
        w.stop.store(true, Ordering::SeqCst);
        unsafe { windows_sys::Win32::System::IO::CancelIoEx(w.dir.0 as _, std::ptr::null()); }
        let wait = |ok: &dyn Fn() -> bool| { let end = Instant::now() + Duration::from_secs(30); while !ok() && Instant::now() < end { std::thread::sleep(Duration::from_millis(5)); } ok() };
        assert!(wait(&|| w.take().is_none()), "the first thread ends");
        let (ready, armed) = std::sync::mpsc::channel();
        drop(armed);
        let (dir, changes, stop, r) = (w.dir.clone(), Arc::new(Mutex::new(Changes::default())), Arc::new(AtomicBool::new(true)), root.clone());
        let c = changes.clone();
        let t = std::thread::spawn(move || watch_loop(&dir, &c, &stop, &r, Some(ready)));
        assert!(wait(&|| t.is_finished()), "nobody cancels it, it stops by itself");
        assert!(changes.lock().unwrap().full, "a late start asks for a walk");
        drop(w);
        let _ = fs::remove_dir_all(&root);
    }

    /// How often a file made right after the first walk is not named by the watcher, on a busy PC (32 busy loops, a new feed per round).
    /// `cargo test watcher_start_stress -- --ignored --nocapture`, about a minute; below normal priority, so the PC stays usable.
    #[test]
    #[ignore]
    fn watcher_start_stress() {
        use std::sync::atomic::AtomicU32;
        const ROUNDS: u32 = 8000;
        unsafe { use windows_sys::Win32::System::Threading::*; SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS); }
        let root = std::env::temp_dir().join(format!("catz-usage-stress-{}-{}", std::process::id(), now_ms() as u64));
        let (stop, next, done, missed, rewalked) = (AtomicBool::new(false), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0));
        let t = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..32 { s.spawn(|| while !stop.load(Ordering::Relaxed) { std::hint::spin_loop(); }); }
            let rounds: Vec<_> = (0..64).map(|_| s.spawn(|| loop {
                if t.elapsed() > Duration::from_secs(45) { return; } // too few rounds by then fails below
                let n = next.fetch_add(1, Ordering::Relaxed);
                if n >= ROUNDS { return; }
                done.fetch_add(1, Ordering::Relaxed);
                let dir = root.join(n.to_string());
                fs::create_dir_all(dir.join("p")).unwrap();
                let mut feed = ChangeFeed::new("stress-watch");
                assert!(feed.pass(&dir).full);
                let new = dir.join("p").join("new.jsonl");
                fs::write(&new, "x\n").unwrap();
                let end = Instant::now() + Duration::from_secs(10);
                loop {
                    if feed.pass(&dir).files.iter().any(|(p, ..)| *p == new) { break; }
                    if Instant::now() > end { missed.fetch_add(1, Ordering::Relaxed); break; }
                    std::thread::sleep(Duration::from_millis(5));
                }
                if feed.full_walks > 1 { rewalked.fetch_add(1, Ordering::Relaxed); }
                drop(feed);
                let _ = fs::remove_dir_all(&dir);
            })).collect();
            let ok = rounds.into_iter().map(|r| r.join().is_ok()).fold(true, |a, b| a && b);
            stop.store(true, Ordering::Relaxed);
            assert!(ok, "a round panicked");
        });
        let _ = fs::remove_dir_all(&root);
        let (done, missed, rewalked) = (done.into_inner(), missed.into_inner(), rewalked.into_inner());
        println!("{missed} of {done} rounds missed the new file, {rewalked} walked a second time, {:?}", t.elapsed());
        assert_eq!(missed, 0, "of {done} rounds");
        assert!(done >= 2000, "only {done} rounds in the time");
    }

    #[test]
    fn projection_pace() {
        let h = 3600e3;
        let now = 10.0 * h;
        // 2h into a 5h window at 50% -> 25%/h -> full in 2h, before the reset in 3h.
        let l = Limit { pct: 50.0, resets_at: Some(now + 3.0 * h), stale: false };
        assert_eq!(projection(&l, FIVE_HOUR_MS, now), Some(Pace::Full(now + 2.0 * h)));
        // 4h in at 40% -> 10%/h -> 50% at the reset in 1h.
        let l = Limit { pct: 40.0, resets_at: Some(now + h), stale: false };
        match projection(&l, FIVE_HOUR_MS, now) { Some(Pace::AtReset(p)) => assert!((p - 50.0).abs() < 1e-9), x => panic!("{x:?}") }
        // Too early (5 min in), already full, stale: no projection.
        assert_eq!(projection(&Limit { pct: 20.0, resets_at: Some(now + FIVE_HOUR_MS - 300e3), stale: false }, FIVE_HOUR_MS, now), None);
        assert_eq!(projection(&Limit { pct: 101.0, resets_at: Some(now + h), stale: false }, FIVE_HOUR_MS, now), None);
        assert_eq!(projection(&Limit { pct: 0.0, resets_at: None, stale: true }, WEEK_MS, now), None);
    }

    const H: f64 = 3600e3;
    const NOW: f64 = 1_798_018_000_000.0;
    /// Where a limit is heading whose window opened `gone` hours ago, from (hours into the window, percent); the last one is what the meter shows.
    fn ahead(which: Which, gone: f64, at: &[(f64, f64)]) -> Outlook {
        let reset = NOW - gone * H + if which == Which::FiveHour { FIVE_HOUR_MS } else { WEEK_MS };
        let r: Vec<Reading> = at.iter().map(|&(t, pct)| Reading::new(NOW - (gone - t) * H, which, pct, Some(reset)).unwrap()).collect();
        forecast(&Limit { pct: at[at.len() - 1].1, resets_at: Some(reset), stale: false }, which, &r, NOW).unwrap()
    }
    /// (time in hours, percent) at `rate` % an hour every 5 minutes, whole percents like Claude's.
    fn run(from: f64, to: f64, pct: f64, rate: f64) -> Vec<(f64, f64)> { (0..=((to - from) * 12.0).round() as i32).map(|i| { let t = i as f64 / 12.0; (from + t, (pct + rate * t).round()) }).collect() }
    fn hours(o: Outlook) -> (f64, f64) { match o { Outlook::Full(a, b) => ((a - NOW) / H, (b - NOW) / H), x => panic!("{x:?}") } }

    #[test]
    fn forecast_steady_use() {
        // 30% an hour, at 60% after 2 h: full in 1 h 20 m, inside the range.
        let (a, b) = hours(ahead(Which::FiveHour, 2.0, &run(0.1, 2.0, 3.0, 30.0)));
        assert!(a > 0.8 && a < 1.2 && b > 1.4 && b < 2.5, "{a} {b}");
        // 10% an hour: about half full at the reset.
        match ahead(Which::FiveHour, 3.0, &run(0.1, 3.0, 1.0, 10.0)) { Outlook::AtReset(a, b) => assert!(a > 35.0 && a < 50.0 && b > 50.0 && b < 65.0, "{a} {b}"), x => panic!("{x:?}") }
        // Near the end the range is short: 97% and still 30% an hour.
        let (a, b) = hours(ahead(Which::FiveHour, 3.2, &run(0.1, 3.2, 3.0, 30.3)));
        assert!(a > 0.0 && b < 0.5, "{a} {b}");
        // The week: 20% a day, 80% after 4 days.
        let (a, b) = hours(ahead(Which::Week, 96.0, &run(1.0, 96.0, 1.0, 20.0 / 24.0)));
        assert!(a > 14.0 && a < 24.0 && b > 24.0 && b < 48.0, "{a} {b}");
    }

    #[test]
    fn forecast_burst() {
        // Slow for 3 hours, then 50% in 45 minutes: the average alone says it lasts, the recent speed says it won't.
        let mut at = run(0.1, 3.0, 0.0, 3.0);
        at.extend(run(3.05, 3.8, 9.0, 66.0));
        let l = Limit { pct: at[at.len() - 1].1, resets_at: Some(NOW + 1.2 * H), stale: false };
        assert!(matches!(projection(&l, FIVE_HOUR_MS, NOW), Some(Pace::AtReset(_))), "{:?}", projection(&l, FIVE_HOUR_MS, NOW));
        match ahead(Which::FiveHour, 3.8, &at) { Outlook::MayFill(t) => assert!((t - NOW) / H > 0.5, "{}", (t - NOW) / H), x => panic!("{x:?}") }
        // An hour of hard use doesn't swing the week: 6% in an hour after 3 days at 10% a day.
        let mut at = run(1.0, 71.0, 0.0, 10.0 / 24.0);
        at.extend(run(71.1, 72.0, 30.0, 6.5));
        assert!(matches!(ahead(Which::Week, 72.0, &at), Outlook::AtReset(..)), "{:?}", ahead(Which::Week, 72.0, &at));
    }

    #[test]
    fn forecast_pause() {
        // 60% in 90 minutes, then nothing. The average keeps saying it fills up; a pause takes that back. No readings come during a pause,
        // or the same one again and again: both count the same.
        let busy = run(0.1, 1.5, 4.0, 40.0);
        let mut same = busy.clone();
        same.extend(run(1.6, 2.7, 60.0, 0.0));
        let l = Limit { pct: 60.0, resets_at: Some(NOW + 2.3 * H), stale: false };
        assert!(matches!(projection(&l, FIVE_HOUR_MS, NOW), Some(Pace::Full(_))));
        let (a, b) = (ahead(Which::FiveHour, 2.7, &busy), ahead(Which::FiveHour, 2.7, &same));
        for o in [a, b] { match o { Outlook::AtReset(lo, hi) => assert!((60.0..70.0).contains(&lo) && hi > 85.0, "{o:?}"), _ => panic!("{o:?}") } }
        // Fable is read by a check now and then: silence since the last one is not a pause.
        let at = run(1.0, 90.0, 1.0, 1.0);
        let (late, now) = (ahead(Which::Fable, 94.0, &at), ahead(Which::Fable, 90.0, &at));
        let (Outlook::MayFill(a), Outlook::MayFill(b)) = (now, late) else { panic!("{now:?} {late:?}") };
        assert!((a - b - 4.0 * H).abs() < 60e3, "{now:?} {late:?}");
    }

    #[test]
    fn forecast_fresh_window() {
        assert_eq!(ahead(Which::FiveHour, 0.25, &[(0.1, 3.0), (0.25, 8.0)]), Outlook::TooEarly);
        assert_eq!(ahead(Which::Week, 5.0, &[(1.0, 2.0), (5.0, 6.0)]), Outlook::TooEarly);
        // Nearly full is a warning, however fresh the window is.
        for (which, gone) in [(Which::FiveHour, 0.33), (Which::Week, 18.0)] { let o = ahead(which, gone, &[(gone, 95.0)]); assert!(matches!(o, Outlook::Full(..) | Outlook::MayFill(_)), "{o:?}"); }
        // Old readings are of the window before: they don't count.
        let reset = NOW + FIVE_HOUR_MS - 0.25 * H;
        let old: Vec<Reading> = (1..40).map(|i| Reading::new(NOW - 0.3 * H - (40 - i) as f64 * 300e3, Which::FiveHour, 50.0 + i as f64, Some(NOW - 0.25 * H)).unwrap()).collect();
        let l = Limit { pct: 8.0, resets_at: Some(reset), stale: false };
        assert_eq!(forecast(&l, Which::FiveHour, &old, NOW), forecast(&l, Which::FiveHour, &[], NOW));
        assert_eq!(forecast(&l, Which::FiveHour, &[], NOW), Some(Outlook::TooEarly));
        // Nothing to say: just reset, nothing used, full, no reset time, the window is over.
        for l in [Limit { pct: 0.0, resets_at: None, stale: true }, Limit { pct: 0.0, ..l.clone() }, Limit { pct: 100.0, ..l.clone() }, Limit { pct: 8.0, resets_at: None, stale: false }, Limit { pct: 8.0, resets_at: Some(NOW - 1.0), stale: false }] {
            assert_eq!(forecast(&l, Which::FiveHour, &[], NOW), None);
        }
    }

    #[test]
    fn forecast_few_readings() {
        // None in the log (the first start with it): the window average is in the middle of the range.
        let l = Limit { pct: 60.0, resets_at: Some(NOW + 2.2 * H), stale: false };
        let Some(Pace::Full(avg)) = projection(&l, FIVE_HOUR_MS, NOW) else { panic!() };
        let r = |t: f64, pct: f64| Reading::new(NOW - t * H, Which::FiveHour, pct, l.resets_at).unwrap();
        let none = forecast(&l, Which::FiveHour, &[], NOW).unwrap();
        // One from just now says no more than that.
        let one = forecast(&l, Which::FiveHour, &[r(0.0, 60.0)], NOW).unwrap();
        assert_eq!(none, one);
        let Outlook::MayFill(a) = none else { panic!("{none:?}") };
        assert!(a < avg && a > NOW + 0.5 * H, "{} {}", (a - NOW) / H, (avg - NOW) / H);
        // Never a look at readings later than the moment it predicts from (step 5.43 replays the log).
        assert_eq!(forecast(&l, Which::FiveHour, &[r(-0.5, 90.0)], NOW), Some(none));
    }

    #[test]
    fn forecast_skips_old_numbers_and_starts_over_after_a_drop() {
        // An idle session repeats an old 30% now and then: same as without it.
        let clean = run(0.1, 2.0, 3.0, 30.0);
        let mut mixed = clean.clone();
        mixed.insert(20, (clean[19].0 + 0.01, 30.0));
        assert_eq!(ahead(Which::FiveHour, 2.0, &mixed), ahead(Which::FiveHour, 2.0, &clean));
        // The same when it is the log's last reading and the meter already goes by the newer number.
        let l = Limit { pct: 60.0, resets_at: Some(NOW + 3.0 * H), stale: false };
        let log = |at: &[(f64, f64)]| at.iter().map(|&(t, pct)| Reading::new(NOW - (2.0 - t) * H, Which::FiveHour, pct, l.resets_at).unwrap()).collect::<Vec<_>>();
        let mut last = clean[..clean.len() - 1].to_vec();
        let want = forecast(&l, Which::FiveHour, &log(&last), NOW);
        last.push((1.99, 30.0));
        assert_eq!(forecast(&l, Which::FiveHour, &log(&last), NOW), want);
        // The limit was set back to 0 half way: the 80% before it isn't counted as use, nor the drop as negative use.
        let mut set_back = run(1.0, 60.0, 1.0, 1.3);
        set_back.extend(run(60.1, 90.0, 0.0, 0.2));
        match ahead(Which::Week, 90.0, &set_back) { Outlook::AtReset(a, b) => assert!(a >= 6.0 && b < 40.0, "{a} {b}"), x => panic!("{x:?}") }
    }
}
