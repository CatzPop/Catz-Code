// Token history the dashboard keeps itself: hourly totals from every transcript, saved to
// `<data_dir>/usage-history.bin`, so they outlive Claude Code deleting transcripts (~30 days).
use crate::usage::Window;
use crate::util::*;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const HOUR: f64 = 3600e3;
const DAY: f64 = 24.0 * HOUR;
/// Message ids are kept this long (by event time) so a file read again from the start isn't counted twice.
const KEEP_IDS_H: i64 = 60 * 24;
const MAGIC: &[u8; 4] = b"CTH2";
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
    /// A v1 file had no per-chat totals: the next scan re-reads every transcript for `sessions` only.
    backfill: bool,
    dirty: bool,
}

/// Token totals of one chat.
pub type Tokens = Window;

/// One bar of a chart: its label, a longer label for the tooltip, the totals.
#[derive(Clone, Default, Debug)]
pub struct Bar { pub label: String, pub tip: String, pub w: Window }

/// What the usage view shows. Each range's total is the sum of its bars.
#[derive(Clone, Default, Debug)]
pub struct TokenHistory {
    /// False until the first full read of the transcripts finished.
    pub loaded: bool,
    pub since: Option<f64>,
    pub hours24: Vec<Bar>,
    pub days7: Vec<Bar>,
    pub days30: Vec<Bar>,
    pub months12: Vec<Bar>,
}

/// The sum of some bars.
pub fn total(bars: &[Bar]) -> Window { let mut w = Window::default(); for b in bars { add_to(&mut w, &b.w); } w }

/// "Nov 1, 2026" for a time in ms, in local time (`off` = local minus UTC, ms).
pub fn fmt_day(ms: f64, off: f64) -> String { let (y, m, d) = civil_from_days(((ms + off) / DAY).floor() as i64); format!("{} {d}, {y}", MONTHS[m as usize - 1]) }

pub fn file() -> PathBuf { data_dir().join("usage-history.bin") }

fn fnv(s: &str) -> u64 { s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) }

fn add_to(w: &mut Window, x: &Window) { w.input += x.input; w.output += x.output; w.cache_read += x.cache_read; w.cache_write += x.cache_write; w.requests += x.requests; }

/// One assistant line's (message id, session id, time, usage), or None.
fn parse_line(line: &str) -> Option<(Option<String>, Option<String>, f64, Window)> {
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
    Some((id, sid, ts, Window { input: n("input_tokens"), output: n("output_tokens"), cache_read: n("cache_read_input_tokens"), cache_write: n("cache_creation_input_tokens"), requests: 1 }))
}

impl History {
    /// Count one message; false if its id was already counted.
    fn add(&mut self, id: Option<&str>, sid: Option<&str>, ts: f64, w: &Window) -> bool {
        let h = (ts / HOUR).floor() as i64;
        if let Some(id) = id { if self.ids.insert(fnv(id), h).is_some() { return false; } }
        add_to(self.hours.entry(h).or_default(), w);
        if let Some(sid) = sid { add_to(self.sessions.entry(sid.to_string()).or_default(), w); }
        if self.since == 0.0 || ts < self.since { self.since = ts; }
        self.dirty = true;
        true
    }

    /// Total tokens per chat (session id), from every transcript ever read, also ones Claude Code deleted since.
    pub fn per_session(&self) -> HashMap<String, Tokens> { self.sessions.clone() }

    /// Re-read every transcript once, adding to `sessions` only (hours already hold these lines).
    fn backfill_sessions(&mut self) {
        let mut found = vec![];
        crate::usage::walk(&projects_dir(), &mut found);
        let mut seen = HashSet::new();
        for (path, size, _) in found {
            let key = path.to_string_lossy().into_owned();
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
            let sessions = &mut self.sessions;
            let Some(new_off) = read_lines_from(&path, 0, size, |text| {
                for line in text.split('\n') {
                    let Some((id, sid, _, w)) = parse_line(line) else { continue };
                    if let Some(id) = &id { if !seen.insert(fnv(id)) { continue; } }
                    if let Some(sid) = sid.or_else(|| stem.clone()) { add_to(sessions.entry(sid).or_default(), &w); }
                }
                true
            }) else { continue };
            self.files.insert(key, new_off);
        }
        self.backfill = false;
        self.dirty = true;
    }

    /// Read what was appended to every transcript since the last scan. The first one reads everything (several GB).
    pub fn scan(&mut self) {
        if self.backfill { self.backfill_sessions(); }
        let mut found = vec![];
        crate::usage::walk(&projects_dir(), &mut found);
        let mut present = HashSet::new();
        for (path, size, _) in found {
            let key = path.to_string_lossy().into_owned();
            let off = self.files.get(&key).copied().filter(|&o| o <= size).unwrap_or(0);
            present.insert(key.clone());
            if size == off { continue; }
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
            let Some(new_off) = read_lines_from(&path, off, size, |text| {
                for line in text.split('\n') {
                    if let Some((id, sid, ts, w)) = parse_line(line) { self.add(id.as_deref(), sid.as_deref().or(stem.as_deref()), ts, &w); }
                }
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

    pub fn load(path: &Path) -> History {
        let Ok(b) = fs::read(path) else { return History::default() };
        decode(&b).unwrap_or_else(|| {
            // Keep a file we can't read instead of overwriting the only copy of old totals.
            let _ = fs::rename(path, path.with_extension(format!("bad-{}.bin", now_ms() as u64)));
            History::default()
        })
    }

    /// Write to a temp file and rename it over, so a crash never leaves half a file.
    pub fn save(&mut self, path: &Path) -> bool {
        let tmp = path.with_extension(format!("{}.tmp", std::process::id())); // per process: another copy may save too
        if fs::write(&tmp, self.encode()).is_err() || fs::rename(&tmp, path).is_err() { return false; }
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
        o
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
        TokenHistory { loaded, since: Some(self.since).filter(|s| *s > 0.0), hours24, days7, days30, months12 }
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
    let v1 = match r.take(4)? { m if m == MAGIC => false, m if m == MAGIC_V1 => true, _ => return None };
    let mut h = History { since: f64::from_bits(r.u64()?), ..Default::default() };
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
    if v1 { h.backfill = true; h.dirty = true; return Some(h); }
    for _ in 0..r.u32()? {
        let n = r.u32()? as usize;
        let k = String::from_utf8(r.take(n)?.to_vec()).ok()?;
        h.sessions.insert(k, Window { input: r.u64()?, output: r.u64()?, cache_read: r.u64()?, cache_write: r.u64()?, requests: r.u64()? });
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

/// Fake history for `--shot --demo usage`.
pub fn demo() -> TokenHistory {
    let mut h = History::default();
    let now = now_ms();
    let now_h = (now / HOUR).floor() as i64;
    for i in 0..(24 * 200) {
        let hh = now_h - i;
        let day_phase = (hh.rem_euclid(24)) as f64;
        let busy = if (9.0..23.0).contains(&day_phase) { 1.0 } else { 0.15 };
        let wave = 1.0 + 0.6 * ((hh as f64) / 37.0).sin() + 0.3 * ((hh as f64) / 5.0).cos();
        let out = (60_000.0 * busy * wave).max(0.0) as u64;
        if out == 0 { continue; }
        h.hours.insert(hh, Window { input: out / 9, output: out, cache_read: out * 60, cache_write: out * 3, requests: out / 900 + 1 });
    }
    h.since = (now_h - 24 * 200) as f64 * HOUR;
    h.view(now, local_offset_ms(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(out: u64) -> Window { Window { input: 1, output: out, cache_read: 2, cache_write: 3, requests: 1 } }

    #[test]
    fn dedup_and_roundtrip() {
        let mut h = History::default();
        let t = 1_780_000_000_000.0;
        assert!(h.add(Some("msg_a"), Some("s1"), t, &w(10)));
        assert!(!h.add(Some("msg_a"), Some("s1"), t + 5.0, &w(10)), "same id twice counts once");
        assert!(h.add(Some("msg_b"), Some("s2"), t + HOUR, &w(5)));
        assert!(h.add(None, Some("s1"), t, &w(1)));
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
    fn reads_v1_file() {
        let mut h = History::default();
        h.add(Some("a"), Some("s1"), 1_780_000_000_000.0, &w(10));
        let mut b = h.encode();
        b.truncate(b.len() - 4 - (4 + 2 + 40)); // drop the sessions section
        b[..4].copy_from_slice(MAGIC_V1);
        let old = decode(&b).unwrap();
        assert_eq!(old.hours.len(), 1);
        assert!(old.backfill && old.per_session().is_empty(), "old file: totals per chat come from a re-read");
    }

    #[test]
    fn rollup_by_local_day_and_month() {
        // 2026-11-30 12:00 UTC, local = UTC-5.
        let noon = days_from_civil(2026, 11, 30) as f64 * DAY + 12.0 * HOUR;
        let off = -5.0 * HOUR;
        let mut h = History::default();
        h.add(Some("a"), None, noon - HOUR, &w(100)); // today
        h.add(Some("b"), None, days_from_civil(2026, 11, 30) as f64 * DAY + 3.0 * HOUR, &w(7)); // 03:00 UTC = 22:00 local the day before
        h.add(Some("c"), None, days_from_civil(2026, 10, 15) as f64 * DAY, &w(50)); // October
        h.add(Some("d"), None, noon - 400.0 * DAY, &w(9999)); // older than the year view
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
    let mut back = History::load(&p);
    let before: Vec<(i64, u64, u64)> = back.hours.iter().map(|(k, w)| (*k, w.output, w.requests)).collect();
    assert_eq!(before, h.hours.iter().map(|(k, w)| (*k, w.output, w.requests)).collect::<Vec<_>>());
    back.scan();
    let after: u64 = back.hours.values().map(|w| w.output).sum();
    println!("after restart + rescan: out {after} (was {all})");
    assert!(after >= all && after - all < 200_000, "only new lines written meanwhile may add");
    fs::write(&p, b"junk").unwrap();
    assert!(History::load(&p).hours.is_empty());
    assert!(!p.exists() && fs::read_dir(&dir).unwrap().count() == 1, "a bad file is moved aside");
    let _ = fs::remove_dir_all(&dir);
    if std::env::var_os("CATZ_HISTORY_WRITE").is_some() { assert!(h.save(&file())); } // seed the real file (the app would write the same)
}
