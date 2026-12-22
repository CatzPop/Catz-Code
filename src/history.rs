// Token history the dashboard keeps itself: hourly totals from every transcript, saved to
// `<data_dir>/usage-history.bin`, so they outlive Claude Code deleting transcripts (~30 days).
use crate::usage::Window;
use crate::util::*;
use serde_json::Value;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

const HOUR: f64 = 3600e3;
const DAY: f64 = 24.0 * HOUR;
/// Message ids are kept this long (by event time) so a file read again from the start isn't counted twice.
const KEEP_IDS_H: i64 = 60 * 24;
/// v3 = v2 (hours, files, ids, per-chat totals) plus `names` and `parts`. v1 had no per-chat totals. Both old ones are still read.
const MAGIC: &[u8; 4] = b"CTH3";
const MAGIC_V2: &[u8; 4] = b"CTH2";
const MAGIC_V1: &[u8; 4] = b"CTH1";
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

#[derive(Default)]
pub struct History {
    /// First event ever counted (ms), 0 = none.
    pub since: f64,
    /// UTC hour index (ms / 1h) -> totals.
    pub hours: BTreeMap<i64, Window>,
    files: HashMap<String, u64>,
    ids: HashMap<u64, i64>,
    /// Chat (session) id -> totals, same dedup as `hours`. Kept forever.
    sessions: HashMap<String, Tokens>,
    /// Folders (`line_dir`) and model ids; `parts` holds indexes into it.
    names: Vec<String>,
    name_ix: HashMap<String, u32>,
    /// (UTC hour, folder, model) -> its share of `hours`. What an hour holds beyond its parts was counted by a version
    /// that didn't note them, from a transcript that is gone now.
    parts: BTreeMap<(i64, u32, u32), Window>,
    /// The version (1 or 2) of the file this was loaded from while its `parts` (v1: also `sessions`) are still missing: the next
    /// scan reads the counted part of every transcript again for them. 0 = nothing to do.
    backfill: u8,
    /// The version of the file on disk when it is an old one: `save` keeps a copy before it writes over it.
    old_file: u8,
    dirty: bool,
}

/// Token totals of one chat.
pub type Tokens = Window;

/// One bar of a chart: its label, a longer label for the tooltip, the totals.
#[derive(Clone, Default, Debug)]
pub struct Bar { pub label: String, pub tip: String, pub w: Window }

/// What the usage view shows. Each range's total is the sum of its bars, and so is the sum of its `Split`.
/// The last hour is not in here: `UsageSummary::last_hour` and its split `UsageSummary::last_hour_by`.
#[derive(Clone, Default, Debug)]
pub struct TokenHistory {
    /// False until the first full read of the transcripts finished.
    pub loaded: bool,
    pub since: Option<f64>,
    pub hours24: Vec<Bar>,
    pub days7: Vec<Bar>,
    pub days30: Vec<Bar>,
    pub months12: Vec<Bar>,
    pub hours24_by: Split,
    pub days7_by: Split,
    pub days30_by: Split,
    pub months12_by: Split,
}

/// Where the tokens of one range went: `by_project` and `by_model` make the rows.
#[derive(Clone, Default, Debug)]
pub struct Split {
    /// Folder the message was written in (`line_dir`) -> totals; "" = not known.
    dirs: BTreeMap<String, Window>,
    /// Model id -> totals; "" = not known.
    models: BTreeMap<String, Window>,
    /// Hours before December 2026 whose folder and model were never noted (the transcripts are gone).
    before: Window,
}

/// One row of a split: a project, a model, or what fits neither ("Everything else", "Unknown", "Before Dec 2026").
#[derive(Clone, Default, Debug)]
pub struct Part { pub name: String, /** its path in `Snapshot::projects`; None for models and the rows without a project */ pub project: Option<String>, pub w: Window }

/// What a chart or list shows of some totals: every kind of token, or only what Claude wrote.
pub fn amount(w: &Window, all: bool) -> u64 { if all { w.input + w.output + w.cache_read + w.cache_write } else { w.output } }

impl Split {
    /// Count tokens written in `dir` (a `line_dir`) by `model`; "" = not known.
    pub fn add(&mut self, dir: &str, model: &str, w: &Window) {
        for (m, k) in [(&mut self.dirs, dir), (&mut self.models, model)] {
            match m.get_mut(k) { Some(x) => add_to(x, w), None => { m.insert(k.to_string(), w.clone()); } }
        }
    }

    /// A row per project, the biggest first (`all` = by all tokens, else by output), then what belongs to none. A folder counts
    /// for the project the tree files it under (`project_of`), so the rows follow the project list as it is now.
    pub fn by_project(&self, projects: &[crate::backend::Project], all: bool) -> Vec<Part> {
        let mut m: BTreeMap<String, Window> = BTreeMap::new();
        let mut other = Window::default();
        for (dir, w) in self.dirs.iter().filter(|(d, _)| !d.is_empty()) {
            match project_of(projects, dir) { Some(k) => add_to(m.entry(k).or_default(), w), None => add_to(&mut other, w) }
        }
        let name = |path: &str| projects.iter().find(|p| p.path == path).map(|p| p.name.clone()).unwrap_or_else(|| basename(path));
        let rows = m.into_iter().map(|(k, w)| Part { name: name(&k), project: Some(k), w }).collect();
        self.finish(rows, other, self.dirs.get(""), all)
    }

    /// A row per model ("Opus 5.6"), the biggest first, then what has none.
    pub fn by_model(&self, all: bool) -> Vec<Part> {
        let mut m: BTreeMap<String, Window> = BTreeMap::new();
        for (id, w) in self.models.iter().filter(|(id, _)| !id.is_empty()) { add_to(m.entry(pretty_model(id)).or_default(), w); }
        let rows = m.into_iter().map(|(name, w)| Part { name, project: None, w }).collect();
        self.finish(rows, Window::default(), self.models.get(""), all)
    }

    fn finish(&self, mut rows: Vec<Part>, other: Window, unknown: Option<&Window>, all: bool) -> Vec<Part> {
        rows.sort_by(|a, b| amount(&b.w, all).cmp(&amount(&a.w, all)).then_with(|| a.name.cmp(&b.name)));
        for (name, w) in [("Everything else", other), ("Unknown", unknown.cloned().unwrap_or_default()), ("Before Dec 2026", self.before.clone())] { rows.push(Part { name: name.into(), project: None, w }); }
        rows.retain(|p| amount(&p.w, all) > 0);
        rows
    }
}

/// The sum of some bars.
pub fn total(bars: &[Bar]) -> Window { let mut w = Window::default(); for b in bars { add_to(&mut w, &b.w); } w }

/// "Nov 1, 2026" for a time in ms, in local time (`off` = local minus UTC, ms).
pub fn fmt_day(ms: f64, off: f64) -> String { let (y, m, d) = civil_from_days(((ms + off) / DAY).floor() as i64); format!("{} {d}, {y}", MONTHS[m as usize - 1]) }

pub fn file() -> PathBuf { data_dir().join("usage-history.bin") }

fn fnv(s: &str) -> u64 { s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) }

fn add_to(w: &mut Window, x: &Window) { w.input += x.input; w.output += x.output; w.cache_read += x.cache_read; w.cache_write += x.cache_write; w.requests += x.requests; }
fn take_from(w: &mut Window, x: &Window) {
    for (a, b) in [(&mut w.input, x.input), (&mut w.output, x.output), (&mut w.cache_read, x.cache_read), (&mut w.cache_write, x.cache_write), (&mut w.requests, x.requests)] { *a = a.saturating_sub(b); }
}

/// A folder as Claude Code names it under `~/.claude/projects` (lower case here): every character but a letter or digit is '-'.
fn folder_name(p: &str) -> String { p.trim_end_matches(['/', '\\']).chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect() }

/// `name` is the folder `base` or one below it (both `folder_name`s).
fn within(name: &str, base: &str) -> bool { !base.is_empty() && name.strip_prefix(base).is_some_and(|rest| rest.is_empty() || rest.starts_with('-')) }

/// The folder of `~/.claude/projects` (`root`) a transcript is in, as `folder_name`.
pub fn transcript_folder(root: &Path, file: &Path) -> String {
    file.strip_prefix(root).ok().filter(|r| r.components().count() > 1).and_then(|r| r.components().next()).map(|c| folder_name(&c.as_os_str().to_string_lossy())).unwrap_or_default()
}

/// Where a line written in `cwd` belongs: the folder (`norm_path`), plus `|<transcript folder>` when it lies outside the folder its
/// transcript is filed under ('|' can't be in a path). That second name still finds the project after it was moved on disk, or
/// when the chat went off into a folder that is no project.
pub fn line_dir(cwd: &str, folder: &str) -> String {
    let dir = norm_path(cwd);
    if folder.is_empty() || within(&folder_name(&dir), folder) { dir } else { format!("{dir}|{folder}") }
}

/// The project (path) a `line_dir` counts for: the one the tree files its folder under, else the one its transcript belongs to.
fn project_of(projects: &[crate::backend::Project], dir: &str) -> Option<String> {
    let (dir, folder) = dir.split_once('|').unwrap_or((dir, ""));
    crate::backend::project_key(projects, dir).or_else(|| {
        projects.iter().map(|p| (folder_name(&p.path), p)).find(|(n, _)| n == folder).map(|(_, p)| p.path.clone())
    })
}

/// What one assistant line says: `dir` = the folder it was written in (`line_dir`).
struct Line { id: Option<String>, sid: Option<String>, ts: f64, dir: String, model: String, w: Window }

/// One assistant line with its usage, or None. `folder` = its `transcript_folder`.
fn parse_line(line: &str, folder: &str) -> Option<Line> {
    if !line.contains("\"usage\"") || !line.contains("\"assistant\"") { return None; }
    let e: Value = serde_json::from_str(line).ok()?;
    if vstr(&e, "type") != Some("assistant") { return None; }
    let m = &e["message"];
    let u = &m["usage"];
    if u.is_null() { return None; }
    let ts = vstr(&e, "timestamp").and_then(parse_iso)?;
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let id = vstr(m, "id").or(vstr(&e, "requestId")).map(String::from);
    let sid = vstr(&e, "sessionId").map(String::from);
    Some(Line { id, sid, ts, dir: line_dir(vstr(&e, "cwd").unwrap_or(""), folder), model: vstr(m, "model").unwrap_or("").to_string(),
        w: Window { input: n("input_tokens"), output: n("output_tokens"), cache_read: n("cache_read_input_tokens"), cache_write: n("cache_creation_input_tokens"), requests: 1 } })
}

impl History {
    /// Count one message; false if its id was already counted. `stem` = its chat when the line names none.
    fn add(&mut self, l: &Line, stem: Option<&str>) -> bool {
        let h = (l.ts / HOUR).floor() as i64;
        // A message's later lines never move it: one written across an hour's end stays in the hour it was counted in.
        if let Some(id) = &l.id { match self.ids.entry(fnv(id)) { Entry::Occupied(_) => return false, Entry::Vacant(v) => { v.insert(h); } } }
        add_to(self.hours.entry(h).or_default(), &l.w);
        self.add_part(h, &l.dir, &l.model, &l.w);
        if let Some(sid) = l.sid.as_deref().or(stem) { add_to(self.sessions.entry(sid.to_string()).or_default(), &l.w); }
        if self.since == 0.0 || l.ts < self.since { self.since = l.ts; }
        self.dirty = true;
        true
    }

    fn add_part(&mut self, h: i64, dir: &str, model: &str, w: &Window) {
        let k = (h, self.name(dir), self.name(model));
        add_to(self.parts.entry(k).or_default(), w);
    }

    fn name(&mut self, s: &str) -> u32 {
        if let Some(&i) = self.name_ix.get(s) { return i; }
        let i = self.names.len() as u32;
        self.names.push(s.to_string());
        self.name_ix.insert(s.to_string(), i);
        i
    }

    /// Total tokens per chat (session id), from every transcript ever read, also ones Claude Code deleted since.
    pub fn per_session(&self) -> HashMap<String, Tokens> { self.sessions.clone() }

    /// After loading an old file: read the lines `hours` already holds once more, for their `parts` (v1: also `sessions`). Only up to
    /// each transcript's saved offset, which stays: `scan` counts the rest everywhere. `hours` stays as it is, and an hour's parts
    /// never add up to more than it holds. Returns (messages the old file hadn't counted, tokens over an hour's total), both left out.
    fn fill_missing(&mut self, root: &Path, found: &[(PathBuf, u64, f64)]) -> (u64, u64) {
        if found.is_empty() { return (0, 0); } // no transcript to be seen (folder unreadable for a moment): try again on the next scan
        let v1 = self.backfill == 1;
        let (mut seen, mut left, mut skipped) = (HashSet::new(), self.hours.clone(), (0, 0));
        let ids_from = (now_ms() / HOUR).floor() as i64 - KEEP_IDS_H + 24; // every message counted since then still has its id here
        // (transcript, where to go on reading, tried before). One that can't be read up to its saved offset (locked for a moment) is
        // tried again after the others, for about a minute in all: this runs once, what it misses stays "Unknown".
        let (mut todo, mut retries) = (found.iter().map(|f| (f, 0, false)).collect::<VecDeque<_>>(), 30);
        while let Some((f @ (path, size, _), from, again)) = todo.pop_front() {
            if again { std::thread::sleep(std::time::Duration::from_millis(if cfg!(test) { 100 } else { 2000 })); }
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
            let folder = transcript_folder(root, path);
            let off = self.files.get(&*path.to_string_lossy()).copied().filter(|o| o <= size);
            let got = read_lines_from(path, from, off.unwrap_or(*size), |text| {
                for line in text.split('\n') {
                    let Some(l) = parse_line(line, &folder) else { continue };
                    let id = l.id.as_deref().map(fnv);
                    let counted = id.is_some_and(|i| self.ids.contains_key(&i));
                    // `scan` will read a file without a (valid) offset from the start: it adds every line whose id it doesn't know.
                    if off.is_none() && !counted { continue; }
                    if id.is_some_and(|i| !seen.insert(i)) { continue; }
                    // Its own hour, not the one saved with its id: old versions moved that to the message's last line.
                    let h = (l.ts / HOUR).floor() as i64;
                    if id.is_some() && !counted && h >= ids_from { skipped.0 += 1; continue; }
                    if let Some(left) = left.get_mut(&h) {
                        let w = Window { input: l.w.input.min(left.input), output: l.w.output.min(left.output), cache_read: l.w.cache_read.min(left.cache_read), cache_write: l.w.cache_write.min(left.cache_write), requests: l.w.requests.min(left.requests) };
                        take_from(left, &w);
                        skipped.1 += amount(&l.w, true) - amount(&w, true);
                        self.add_part(h, &l.dir, &l.model, &w);
                    }
                    if v1 { if let Some(sid) = l.sid.as_deref().or(stem.as_deref()) { add_to(self.sessions.entry(sid.to_string()).or_default(), &l.w); } }
                }
                true
            }).unwrap_or(from);
            if off.is_some_and(|o| got < o) && retries > 0 && path.exists() { retries -= 1; todo.push_back((f, got, true)); }
        }
        self.backfill = 0;
        self.dirty = true;
        skipped
    }

    /// Read what was appended to every transcript since the last scan. The first one (also the first after an update that
    /// changed the file's version) reads everything (several GB).
    pub fn scan(&mut self) { self.scan_in(&projects_dir()) }

    fn scan_in(&mut self, root: &Path) {
        let mut found = vec![];
        crate::usage::walk(root, &mut found);
        if self.backfill != 0 { self.fill_missing(root, &found); }
        let mut present = HashSet::new();
        for (path, size, _) in found {
            let key = path.to_string_lossy().into_owned();
            let off = self.files.get(&key).copied().filter(|&o| o <= size).unwrap_or(0);
            present.insert(key.clone());
            if size == off { continue; }
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
            let folder = transcript_folder(root, &path);
            let Some(new_off) = read_lines_from(&path, off, size, |text| {
                for line in text.split('\n') { if let Some(l) = parse_line(line, &folder) { self.add(&l, stem.as_deref()); } }
                true
            }) else { continue };
            self.files.insert(key, new_off);
            self.dirty = true;
        }
        let n = self.files.len();
        self.files.retain(|k, _| present.contains(k));
        let cut = (now_ms() / HOUR).floor() as i64 - KEEP_IDS_H;
        let m = self.ids.len();
        self.ids.retain(|_, h| *h >= cut);
        if n != self.files.len() || m != self.ids.len() { self.dirty = true; }
    }

    pub fn dirty(&self) -> bool { self.dirty }

    /// The saved totals; empty when there are none yet (a damaged file is moved aside, see `load_saved`). `Err` = the file is there but
    /// can't be read now: try again later. An empty `History` must not be saved then, it would wipe the only copy of old totals.
    pub fn load(path: &Path, passive: bool) -> Result<History, String> { Ok(load_saved_as(path, LOAD_TRIES, passive, decode)?.unwrap_or_default()) }

    /// Write to a temp file and rename it over, so a crash never leaves half a file. A file of an older version stays beside it as
    /// `usage-history.v2.bin` (an older app can't read the new one), and stays the only one until its missing parts were read.
    pub fn save(&mut self, path: &Path) -> bool {
        if self.backfill != 0 { return false; }
        if self.old_file != 0 {
            let keep = path.with_extension(format!("v{}.bin", self.old_file));
            if !keep.exists() && path.exists() && fs::read(path).and_then(|b| write_atomic(&keep, &b)).is_err() { return false; }
            self.old_file = 0;
        }
        if write_atomic(path, &self.encode()).is_err() { return false; }
        self.dirty = false;
        true
    }

    fn encode(&self) -> Vec<u8> {
        let mut o = Vec::with_capacity(64 + self.hours.len() * 48 + self.files.len() * 120 + self.ids.len() * 16);
        o.extend_from_slice(MAGIC);
        o.extend_from_slice(&self.since.to_le_bytes());
        o.extend_from_slice(&(self.hours.len() as u32).to_le_bytes());
        for (h, w) in &self.hours {
            o.extend_from_slice(&h.to_le_bytes());
            for v in [w.input, w.output, w.cache_read, w.cache_write, w.requests] { o.extend_from_slice(&v.to_le_bytes()); }
        }
        o.extend_from_slice(&(self.files.len() as u32).to_le_bytes());
        for (k, off) in &self.files {
            o.extend_from_slice(&(k.len() as u32).to_le_bytes());
            o.extend_from_slice(k.as_bytes());
            o.extend_from_slice(&off.to_le_bytes());
        }
        o.extend_from_slice(&(self.ids.len() as u32).to_le_bytes());
        for (id, h) in &self.ids { o.extend_from_slice(&id.to_le_bytes()); o.extend_from_slice(&h.to_le_bytes()); }
        o.extend_from_slice(&(self.sessions.len() as u32).to_le_bytes());
        for (k, w) in &self.sessions {
            o.extend_from_slice(&(k.len() as u32).to_le_bytes());
            o.extend_from_slice(k.as_bytes());
            for v in [w.input, w.output, w.cache_read, w.cache_write, w.requests] { o.extend_from_slice(&v.to_le_bytes()); }
        }
        o.extend_from_slice(&(self.names.len() as u32).to_le_bytes());
        for s in &self.names { o.extend_from_slice(&(s.len() as u32).to_le_bytes()); o.extend_from_slice(s.as_bytes()); }
        o.extend_from_slice(&(self.parts.len() as u32).to_le_bytes());
        for ((h, d, m), w) in &self.parts {
            o.extend_from_slice(&h.to_le_bytes()); o.extend_from_slice(&d.to_le_bytes()); o.extend_from_slice(&m.to_le_bytes());
            for v in [w.input, w.output, w.cache_read, w.cache_write, w.requests] { o.extend_from_slice(&v.to_le_bytes()); }
        }
        o
    }

    /// Where the tokens of the hours `from..to` went. Hours before `dec` (the start of December 2026, local) may hold more than
    /// their parts: "Before Dec 2026". The same in a later hour is "Unknown".
    fn split(&self, from: i64, to: i64, dec: i64) -> Split {
        let mut s = Split::default();
        for (&h, w) in self.hours.range(from..to) {
            let mut left = w.clone();
            for ((_, d, m), p) in self.parts.range((h, 0, 0)..(h + 1, 0, 0)) { s.add(&self.names[*d as usize], &self.names[*m as usize], p); take_from(&mut left, p); }
            if h < dec { add_to(&mut s.before, &left); } else if amount(&left, true) + left.requests > 0 { s.add("", "", &left); }
        }
        s
    }

    /// The bars for the usage view, in local time (`off` = local minus UTC, ms).
    pub fn view(&self, now: f64, off: f64, loaded: bool) -> TokenHistory {
        let now_h = (now / HOUR).floor() as i64;
        let sum = |from: i64, to: i64| -> Window { let mut w = Window::default(); for (_, x) in self.hours.range(from..to) { add_to(&mut w, x); } w };
        let local_h = |h: i64| -> f64 { h as f64 * HOUR + off };
        // An hour belongs to the local day / month its start falls in.
        let first_hour_of_day = |d: i64| -> i64 { ((d as f64 * DAY - off) / HOUR).ceil() as i64 };
        let hours24 = (0..24).map(|i| {
            let h = now_h - 23 + i;
            let lh = (local_h(h) / HOUR).floor() as i64;
            let hh = lh.rem_euclid(24);
            Bar { label: format!("{hh:02}"), tip: format!("{hh:02}:00–{:02}:00", (hh + 1) % 24), w: sum(h, h + 1) }
        }).collect();
        let today = (local_h(now_h) / DAY).floor() as i64;
        let day_bar = |d: i64, short: bool| -> Bar {
            let (_, m, dd) = civil_from_days(d);
            let wd = WEEKDAYS[(d + 4).rem_euclid(7) as usize];
            let date = format!("{} {dd}", MONTHS[m as usize - 1]);
            Bar { label: if short { wd.to_string() } else { dd.to_string() }, tip: format!("{wd} {date}"), w: sum(first_hour_of_day(d), first_hour_of_day(d + 1)) }
        };
        let days7 = (0..7).map(|i| day_bar(today - 6 + i, true)).collect();
        let days30 = (0..30).map(|i| day_bar(today - 29 + i, false)).collect();
        let (y, m, _) = civil_from_days(today);
        let cur = y * 12 + (m - 1);
        let months12 = (0..12).map(|i| {
            let k = cur - 11 + i;
            let (yy, mm) = (k.div_euclid(12), k.rem_euclid(12) + 1);
            let (ny, nm) = ((k + 1).div_euclid(12), (k + 1).rem_euclid(12) + 1);
            Bar { label: MONTHS[mm as usize - 1].to_string(), tip: format!("{} {yy}", MONTHS[mm as usize - 1]),
                w: sum(first_hour_of_day(days_from_civil(yy, mm, 1)), first_hour_of_day(days_from_civil(ny, nm, 1))) }
        }).collect();
        // The same hours as the bars above.
        let (dec, end) = (first_hour_of_day(days_from_civil(2026, 12, 1)), first_hour_of_day(today + 1));
        let year = first_hour_of_day(days_from_civil((cur - 11).div_euclid(12), (cur - 11).rem_euclid(12) + 1, 1));
        TokenHistory { loaded, since: Some(self.since).filter(|s| *s > 0.0), hours24, days7, days30, months12,
            hours24_by: self.split(now_h - 23, now_h + 1, dec), days7_by: self.split(first_hour_of_day(today - 6), end, dec),
            days30_by: self.split(first_hour_of_day(today - 29), end, dec), months12_by: self.split(year, end, dec) }
    }
}

fn decode(b: &[u8]) -> Option<History> {
    struct R<'a> { b: &'a [u8], i: usize }
    impl R<'_> {
        fn take(&mut self, n: usize) -> Option<&[u8]> { let s = self.b.get(self.i..self.i + n)?; self.i += n; Some(s) }
        fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
        fn u64(&mut self) -> Option<u64> { Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
    }
    let mut r = R { b, i: 0 };
    let old: u8 = match r.take(4)? { m if m == MAGIC => 0, m if m == MAGIC_V2 => 2, m if m == MAGIC_V1 => 1, _ => return None };
    let mut h = History { since: f64::from_bits(r.u64()?), backfill: old, old_file: old, dirty: old != 0, ..Default::default() };
    for _ in 0..r.u32()? {
        let k = r.u64()? as i64;
        h.hours.insert(k, Window { input: r.u64()?, output: r.u64()?, cache_read: r.u64()?, cache_write: r.u64()?, requests: r.u64()? });
    }
    for _ in 0..r.u32()? {
        let n = r.u32()? as usize;
        let k = String::from_utf8(r.take(n)?.to_vec()).ok()?;
        h.files.insert(k, r.u64()?);
    }
    for _ in 0..r.u32()? { let id = r.u64()?; h.ids.insert(id, r.u64()? as i64); }
    if old == 1 { return Some(h); }
    for _ in 0..r.u32()? {
        let n = r.u32()? as usize;
        let k = String::from_utf8(r.take(n)?.to_vec()).ok()?;
        h.sessions.insert(k, Window { input: r.u64()?, output: r.u64()?, cache_read: r.u64()?, cache_write: r.u64()?, requests: r.u64()? });
    }
    if old == 2 { return Some(h); }
    for i in 0..r.u32()? {
        let n = r.u32()? as usize;
        let s = String::from_utf8(r.take(n)?.to_vec()).ok()?;
        h.name_ix.insert(s.clone(), i);
        h.names.push(s);
    }
    for _ in 0..r.u32()? {
        let k = (r.u64()? as i64, r.u32()?, r.u32()?);
        if k.1.max(k.2) as usize >= h.names.len() { return None; }
        h.parts.insert(k, Window { input: r.u64()?, output: r.u64()?, cache_read: r.u64()?, cache_write: r.u64()?, requests: r.u64()? });
    }
    Some(h)
}

/// Days since 1970-01-01 -> (year, month 1-12, day) (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Local time minus UTC, in ms (whole minutes).
#[cfg(windows)]
pub fn local_offset_ms() -> f64 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    let ms = |st: &SYSTEMTIME| -> f64 {
        let d = days_from_civil(st.wYear as i64, st.wMonth as i64, st.wDay as i64);
        (d * 86400 + st.wHour as i64 * 3600 + st.wMinute as i64 * 60) as f64 * 1000.0
    };
    let (mut l, mut u): (SYSTEMTIME, SYSTEMTIME) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    unsafe { GetSystemTime(&mut u); GetLocalTime(&mut l); }
    ms(&l) - ms(&u)
}

/// `w` shared out over the demo's projects (`home_demo`), one folder outside them, and four models: (folder, model, totals).
pub fn demo_parts(w: &Window) -> Vec<(&'static str, &'static str, Window)> {
    const SHARES: [(&str, &str, u64); 7] = [(r"c:\demo\beyond", "claude-opus-5-6", 35), (r"c:\demo\control-panel", "claude-opus-5-6", 22), (r"c:\demo\beyond", "claude-sonnet-5-6", 12),
        (r"c:\demo\clipper", "claude-fable-5-2", 13), (r"c:\demo\homelab", "claude-sonnet-5-6", 7), (r"c:\demo\homelab", "claude-haiku-5-5", 3), (r"c:\elsewhere\notes", "claude-opus-5-6", 8)];
    let mut left = w.clone();
    let mut out: Vec<_> = SHARES.iter().map(|&(d, m, pct)| {
        let p = Window { input: w.input * pct / 100, output: w.output * pct / 100, cache_read: w.cache_read * pct / 100, cache_write: w.cache_write * pct / 100, requests: w.requests * pct / 100 };
        take_from(&mut left, &p);
        (d, m, p)
    }).collect();
    add_to(&mut out[0].2, &left); // what rounding left over
    out
}

/// Fake history for `--shot --demo usage`: the hours before December 2026 that are over 30 days old have no project or model.
pub fn demo() -> TokenHistory {
    let mut h = History::default();
    let (now, off) = (now_ms(), local_offset_ms());
    let now_h = (now / HOUR).floor() as i64;
    let dec = ((days_from_civil(2026, 12, 1) as f64 * DAY - off) / HOUR).ceil() as i64;
    for i in 0..(24 * 200) {
        let hh = now_h - i;
        let day_phase = (hh.rem_euclid(24)) as f64;
        let busy = if (9.0..23.0).contains(&day_phase) { 1.0 } else { 0.15 };
        let wave = 1.0 + 0.6 * ((hh as f64) / 37.0).sin() + 0.3 * ((hh as f64) / 5.0).cos();
        let out = (60_000.0 * busy * wave).max(0.0) as u64;
        if out == 0 { continue; }
        let w = Window { input: out / 9, output: out, cache_read: out * 60, cache_write: out * 3, requests: out / 900 + 1 };
        if hh >= dec || i < 24 * 30 { for (d, m, p) in demo_parts(&w) { h.add_part(hh, d, m, &p); } }
        h.hours.insert(hh, w);
    }
    h.since = (now_h - 24 * 200) as f64 * HOUR;
    h.view(now, off, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(out: u64) -> Window { Window { input: 1, output: out, cache_read: 2, cache_write: 3, requests: 1 } }
    fn l(id: Option<&str>, sid: Option<&str>, ts: f64, w: &Window) -> Line { Line { id: id.map(Into::into), sid: sid.map(Into::into), ts, dir: r"d:\a".into(), model: "claude-opus-5-6".into(), w: w.clone() } }
    fn proj(name: &str, path: &str) -> crate::backend::Project { crate::backend::Project { name: name.into(), path: path.into() } }
    fn sums(parts: &[Part]) -> [u64; 5] { let mut t = Window::default(); for p in parts { add_to(&mut t, &p.w); } five(&t) }
    fn five(w: &Window) -> [u64; 5] { [w.input, w.output, w.cache_read, w.cache_write, w.requests] }
    /// Every range's split adds up to its bars, by project and by model.
    fn check_sums(v: &TokenHistory, ps: &[crate::backend::Project]) {
        for (bars, by) in [(&v.hours24, &v.hours24_by), (&v.days7, &v.days7_by), (&v.days30, &v.days30_by), (&v.months12, &v.months12_by)] {
            assert_eq!(sums(&by.by_project(ps, true)), five(&total(bars)));
            assert_eq!(sums(&by.by_model(true)), five(&total(bars)));
        }
    }

    /// The bytes versions 1 and 2 wrote, spelled out here so the current `encode` can change.
    fn old_file(h: &History, version: u8) -> Vec<u8> {
        let mut o = if version == 1 { b"CTH1".to_vec() } else { b"CTH2".to_vec() };
        let win = |o: &mut Vec<u8>, w: &Window| for v in five(w) { o.extend(v.to_le_bytes()); };
        o.extend(h.since.to_le_bytes());
        o.extend((h.hours.len() as u32).to_le_bytes());
        for (k, w) in &h.hours { o.extend(k.to_le_bytes()); win(&mut o, w); }
        o.extend((h.files.len() as u32).to_le_bytes());
        for (k, off) in &h.files { o.extend((k.len() as u32).to_le_bytes()); o.extend(k.as_bytes()); o.extend(off.to_le_bytes()); }
        o.extend((h.ids.len() as u32).to_le_bytes());
        for (k, x) in &h.ids { o.extend(k.to_le_bytes()); o.extend(x.to_le_bytes()); }
        if version == 1 { return o; }
        o.extend((h.sessions.len() as u32).to_le_bytes());
        for (k, w) in &h.sessions { o.extend((k.len() as u32).to_le_bytes()); o.extend(k.as_bytes()); win(&mut o, w); }
        o
    }

    /// An old file keeps every total; transcripts that are still there give their hours a project and a model, the rest is "Before Dec 2026".
    #[test]
    fn upgrade_keeps_totals_and_splits_what_is_left() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("catz-history-up-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("projects").join("D--New-Game");
        fs::create_dir_all(&dir).unwrap();
        let line = |id: &str, ts: &str, cwd: &str, model: &str, out: u64| format!("{{\"type\":\"assistant\",\"sessionId\":\"s1\",\"cwd\":{},\"timestamp\":\"{ts}\",\"message\":{{\"id\":\"{id}\",\"model\":\"{model}\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":{out},\"cache_read_input_tokens\":2,\"cache_creation_input_tokens\":3}}}}}}\n", serde_json::to_string(cwd).unwrap());
        let f = dir.join("s1.jsonl");
        // Written before the project moved from D:\Old Game: only the transcript's folder still names it.
        let now = parse_iso("2026-12-21T12:00:00.000Z").unwrap();
        for version in [1u8, 2] {
            fs::write(&f, line("m1", "2026-12-20T10:00:00.000Z", r"D:\Old Game", "claude-opus-5-6", 10) + &line("m2", "2026-12-20T11:00:00.000Z", r"D:\New Game\src", "claude-sonnet-5-6", 20)).unwrap();
            let mut h = History::default();
            h.scan_in(&root.join("projects"));
            let gone = Line { dir: String::new(), model: String::new(), ..l(Some("m0"), Some("s0"), parse_iso("2026-11-25T10:00:00.000Z").unwrap(), &w(100)) };
            h.add(&gone, None); // its transcript was deleted
            let bin = root.join("usage-history.bin");
            let old = old_file(&h, version);
            fs::write(&bin, &old).unwrap();
            let mut up = History::load(&bin, false).unwrap();
            assert_eq!((up.hours.len(), up.ids.len(), up.files.len(), up.since), (h.hours.len(), h.ids.len(), h.files.len(), h.since));
            for (k, x) in &h.hours { assert_eq!(five(&up.hours[k]), five(x)); }
            if version == 2 { assert_eq!((up.sessions["s0"].output, up.sessions["s1"].output), (100, 30)); }
            assert!(!up.save(&bin) && fs::read(&bin).unwrap() == old, "the old file stays until its parts were read");
            // Appended while the app was closed: counted once, everywhere.
            fs::OpenOptions::new().append(true).open(&f).unwrap().write_all(line("m3", "2026-12-21T09:00:00.000Z", r"D:\Else", "claude-opus-5-6", 5).as_bytes()).unwrap();
            up.scan_in(&root.join("projects"));
            assert!(up.save(&bin));
            assert_eq!(fs::read(root.join(format!("usage-history.v{version}.bin"))).unwrap(), old, "a copy of the old file is kept");
            let back = History::load(&bin, false).unwrap();
            assert!(back.backfill == 0 && !back.dirty);
            assert_eq!(back.sessions["s1"].output, 35);
            let ps = [proj("Game", r"D:\New Game")];
            let v = back.view(now, 0.0, true);
            check_sums(&v, &ps);
            let rows = |p: Vec<Part>| p.into_iter().map(|p| (p.name, p.w.output)).collect::<Vec<_>>();
            assert_eq!(rows(v.days30_by.by_project(&ps, false)), [("Game".to_string(), 35), ("Before Dec 2026".to_string(), 100)]);
            assert_eq!(rows(v.days30_by.by_model(false)), [("Sonnet 5.6".to_string(), 20), ("Opus 5.6".to_string(), 15), ("Before Dec 2026".to_string(), 100)]);
            assert_eq!(rows(v.hours24_by.by_project(&[], false)), [("Everything else".to_string(), 5)]);
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// A message written across an hour's end stays in the hour it was counted in, also when an old file saved its last line's hour with
    /// its id; a transcript that is locked when the upgrade starts is read once it is free.
    #[cfg(windows)]
    #[test]
    fn upgrade_message_over_two_hours_and_locked_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::env::temp_dir().join(format!("catz-history-hr-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("D--Game");
        fs::create_dir_all(&dir).unwrap();
        let line = |id: &str, ts: &str, out: u64| format!("{{\"type\":\"assistant\",\"sessionId\":\"s1\",\"cwd\":\"D:\\\\Game\",\"timestamp\":\"2026-12-20T{ts}Z\",\"message\":{{\"id\":\"{id}\",\"model\":\"claude-opus-5-6\",\"usage\":{{\"output_tokens\":{out}}}}}}}\n");
        let f = dir.join("s1.jsonl");
        fs::write(&f, line("m1", "10:59:59.000", 10) + &line("m1", "11:00:01.000", 10) + &line("m2", "11:30:00.000", 20)).unwrap();
        let mut h = History::default();
        h.scan_in(&root);
        let first = (parse_iso("2026-12-20T10:00:00.000Z").unwrap() / HOUR) as i64;
        assert_eq!((h.ids[&fnv("m1")], h.hours[&first].output, h.hours[&(first + 1)].output), (first, 10, 20));
        h.ids.insert(fnv("m1"), first + 1); // what the old versions saved
        let mut up = decode(&old_file(&h, 2)).unwrap();
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&f).unwrap();
        assert!(fs::File::open(&f).is_err());
        let free = std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(350)); drop(lock); });
        up.scan_in(&root);
        free.join().unwrap();
        let parts = |h: &History| h.parts.iter().map(|((hr, _, _), w)| (*hr, w.output)).collect::<Vec<_>>();
        assert_eq!(parts(&up), [(first, 10), (first + 1, 20)]);
        assert_eq!(parts(&up), parts(&h));
        let _ = fs::remove_dir_all(&root);
    }

    /// '-' in a transcript folder may be a hyphen: D:\Game-2 is not in D:\Game.
    #[test]
    fn transcript_folder_names_only_its_own_project() {
        let ps = [proj("Game", r"D:\Game")];
        assert_eq!(project_of(&ps, &line_dir(r"C:\tmp", "d--game")), Some(r"D:\Game".into()));
        assert_eq!(project_of(&ps, &line_dir(r"C:\tmp", "d--game-2")), None);
        assert_eq!(project_of(&ps, &line_dir(r"D:\Game\src", "d--game-src")), Some(r"D:\Game".into()));
    }

    #[test]
    fn demo_splits_add_up() {
        let ps = crate::home_demo::demo_by_name("home").unwrap().0.projects;
        let v = demo();
        check_sums(&v, &ps);
        assert_eq!(v.days7_by.by_project(&ps, false)[0].name, "Beyond");
        assert!(v.days7_by.by_project(&ps, false).iter().any(|p| p.name == "Homelab"));
    }

    /// A locked file is an error, not an empty history (the next save wrote that over the old totals); a damaged one is moved aside,
    /// but not by a passive copy.
    #[cfg(windows)]
    #[test]
    fn locked_file_is_not_an_empty_history() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = std::env::temp_dir().join(format!("catz-history-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let p = d.join("usage-history.bin");
        assert!(History::load(&p, false).unwrap().hours.is_empty(), "no file yet: a new history");
        let mut h = History::default();
        assert!(h.add(&l(Some("m"), Some("s"), 1_780_000_000_000.0, &w(10)), None) && h.save(&p));
        // 4 = FILE_SHARE_DELETE: it can't be read, but a save would get through.
        let held = fs::OpenOptions::new().read(true).share_mode(4).open(&p).unwrap();
        for passive in [false, true] { assert!(History::load(&p, passive).is_err()); }
        drop(held);
        assert_eq!(History::load(&p, false).unwrap().per_session()["s"].output, 10, "all there once it is free");
        let files = || fs::read_dir(&d).unwrap().count();
        fs::write(&p, [0u8; 64]).unwrap();
        assert!(History::load(&p, true).is_err() && p.exists() && files() == 1, "a passive copy leaves a damaged file where it is");
        assert!(History::load(&p, false).unwrap().hours.is_empty() && !p.exists() && files() == 1, "moved aside, not deleted");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn dedup_and_roundtrip() {
        let mut h = History::default();
        let t = 1_780_000_000_000.0;
        assert!(h.add(&l(Some("msg_a"), Some("s1"), t, &w(10)), None));
        assert!(!h.add(&l(Some("msg_a"), Some("s1"), t + 5.0, &w(10)), None), "same id twice counts once");
        assert!(h.add(&l(Some("msg_b"), Some("s2"), t + HOUR, &w(5)), None));
        assert!(h.add(&l(None, Some("s1"), t, &w(1)), None));
        h.files.insert("C:\\x\\a.jsonl".into(), 1234);
        let back = decode(&h.encode()).unwrap();
        assert_eq!(back.hours.len(), 2);
        assert_eq!(back.hours.values().map(|x| x.output).sum::<u64>(), 16);
        assert_eq!(back.files.get("C:\\x\\a.jsonl"), Some(&1234));
        assert_eq!(back.ids.len(), 2);
        assert_eq!(back.since, t);
        assert!(decode(b"nope").is_none());
        let ps = back.per_session();
        assert_eq!((ps["s1"].output, ps["s1"].requests, ps["s2"].output), (11, 2, 5), "per chat, deduped, survives save/load");
    }

    #[test]
    fn rollup_by_local_day_and_month() {
        // 2026-11-30 12:00 UTC, local = UTC-5.
        let noon = days_from_civil(2026, 11, 30) as f64 * DAY + 12.0 * HOUR;
        let off = -5.0 * HOUR;
        let mut h = History::default();
        h.add(&l(Some("a"), None, noon - HOUR, &w(100)), None); // today
        h.add(&l(Some("b"), None, days_from_civil(2026, 11, 30) as f64 * DAY + 3.0 * HOUR, &w(7)), None); // 03:00 UTC = 22:00 local the day before
        h.add(&l(Some("c"), None, days_from_civil(2026, 10, 15) as f64 * DAY, &w(50)), None); // October
        h.add(&l(Some("d"), None, noon - 400.0 * DAY, &w(9999)), None); // older than the year view
        let v = h.view(noon, off, true);
        assert_eq!(v.days7.last().unwrap().w.output, 100);
        assert_eq!(v.days7[5].w.output, 7);
        assert_eq!(v.days7[6].tip, "Mon Nov 30");
        assert_eq!(v.months12.last().unwrap().w.output, 107);
        assert_eq!(v.months12[10].w.output, 50);
        assert_eq!(v.months12.iter().map(|b| b.w.output).sum::<u64>(), 157);
        assert_eq!(v.hours24.iter().map(|b| b.w.output).sum::<u64>(), 107);
        assert_eq!(v.hours24.last().unwrap().label, "07"); // 12 UTC = 07 local
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
    }
}

/// Reads the real transcripts (nothing is written): `cargo test real_scan -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn real_scan() {
    let t = std::time::Instant::now();
    let mut h = History::default();
    h.scan();
    let v = h.view(now_ms(), local_offset_ms(), true);
    let all: u64 = h.hours.values().map(|w| w.output).sum();
    let req: u64 = h.hours.values().map(|w| w.requests).sum();
    println!("scan {:.1}s, {} files, {} hours, all-time out {all}, requests {req}, 30d out {}, encoded {} bytes", t.elapsed().as_secs_f64(), h.files.len(), h.hours.len(), total(&v.days30).output, h.encode().len());
    let t = std::time::Instant::now();
    h.scan();
    println!("rescan {:.2}s", t.elapsed().as_secs_f64());
    // Restart: save, load, scan again; nothing may be counted twice.
    let dir = std::env::temp_dir().join(format!("catz-history-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join("usage-history.bin");
    assert!(h.save(&p));
    let mut back = History::load(&p, false).unwrap();
    let before: Vec<(i64, u64, u64)> = back.hours.iter().map(|(k, w)| (*k, w.output, w.requests)).collect();
    assert_eq!(before, h.hours.iter().map(|(k, w)| (*k, w.output, w.requests)).collect::<Vec<_>>());
    back.scan();
    let after: u64 = back.hours.values().map(|w| w.output).sum();
    println!("after restart + rescan: out {after} (was {all})");
    assert!(after >= all && after - all < 200_000, "only new lines written meanwhile may add");
    fs::write(&p, b"junk").unwrap();
    assert!(History::load(&p, false).unwrap().hours.is_empty());
    assert!(!p.exists() && fs::read_dir(&dir).unwrap().count() == 1, "a bad file is moved aside");
    let _ = fs::remove_dir_all(&dir);
    if std::env::var_os("CATZ_HISTORY_WRITE").is_some() { assert!(h.save(&file())); } // seed the real file (the app would write the same)
}

/// Upgrades a copy of a real v2 file in memory (nothing is written), reading every transcript (over 10 GB, about a minute):
/// `CATZ_HISTORY_COPY=<file> cargo test real_upgrade -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn real_upgrade() {
    let old = decode(&fs::read(std::env::var("CATZ_HISTORY_COPY").unwrap()).unwrap()).unwrap();
    let mut h = decode(&fs::read(std::env::var("CATZ_HISTORY_COPY").unwrap()).unwrap()).unwrap();
    let mut found = vec![];
    crate::usage::walk(&projects_dir(), &mut found);
    found.sort_by(|a, b| b.2.total_cmp(&a.2));
    let t = std::time::Instant::now();
    let (uncounted, over) = h.fill_missing(&projects_dir(), &found);
    let split: u64 = h.parts.values().map(|w| amount(w, true)).sum();
    println!("{uncounted} messages not in the old file, {over} tokens over an hour's total, {split} split; {} MB read in {:.1}s", found.iter().map(|f| f.1).sum::<u64>() >> 20, t.elapsed().as_secs_f64());
    let h = decode(&h.encode()).unwrap();
    let all = |m: &BTreeMap<i64, Window>| m.iter().map(|(k, w)| (*k, w.input, w.output, w.cache_read, w.cache_write, w.requests)).collect::<Vec<_>>();
    assert_eq!(all(&h.hours), all(&old.hours));
    assert_eq!((h.ids.len(), &h.files, h.since, h.sessions.len()), (old.ids.len(), &old.files, old.since, old.sessions.len()));
    for (k, w) in &old.sessions { assert_eq!((h.sessions[k].output, h.sessions[k].requests), (w.output, w.requests)); }
    for (&hr, w) in &h.hours {
        let mut p = Window::default();
        for (_, x) in h.parts.range((hr, 0, 0)..(hr + 1, 0, 0)) { add_to(&mut p, x); }
        assert!(p.input <= w.input && p.output <= w.output && p.cache_read <= w.cache_read && p.cache_write <= w.cache_write && p.requests <= w.requests, "hour {hr}: the parts are more than the hour");
    }
    let ps: Vec<_> = read_json(&data_dir().join("projects.json")).unwrap()["projects"].as_array().unwrap().iter().map(|p| crate::backend::Project { name: vstr(p, "name").unwrap().into(), path: vstr(p, "path").unwrap().into() }).collect();
    let v = h.view(now_ms(), local_offset_ms(), true);
    let t = std::time::Instant::now();
    let rows = v.months12_by.by_project(&ps, false);
    println!("{} hours, {} names, {} parts, by_project {:?}", h.hours.len(), h.names.len(), h.parts.len(), t.elapsed());
    let (dec, mut late, mut unknown) = (days_from_civil(2026, 12, 1) * 24, 0, 0);
    for (&hr, w) in h.hours.range(dec..) { late += amount(w, true); unknown += amount(w, true) - h.parts.range((hr, 0, 0)..(hr + 1, 0, 0)).map(|(_, x)| amount(x, true)).sum::<u64>(); }
    println!("since December: {unknown} of {late} tokens unknown ({:.3}%)", unknown as f64 * 100.0 / late.max(1) as f64);
    for p in rows.iter().chain(&v.days7_by.by_model(false)) { println!("  {:<18} {}", p.name, p.w.output); }
    for (bars, by) in [(&v.hours24, &v.hours24_by), (&v.days7, &v.days7_by), (&v.days30, &v.days30_by), (&v.months12, &v.months12_by)] {
        for rows in [by.by_project(&ps, true), by.by_model(true)] { assert_eq!(rows.iter().map(|p| amount(&p.w, true)).sum::<u64>(), amount(&total(bars), true)); }
    }
}
