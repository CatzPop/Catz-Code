// Token usage from every transcript (incremental) and plan limits (status line + stream readings).
use crate::util::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const WEEK: f64 = 7.0 * 24.0 * 3600e3;

struct Ev { ts: f64, model: String, sid: String, inp: u64, out: u64, cr: u64, cc: u64 }
#[derive(Default)]
struct FileRec { offset: u64, events: Vec<Ev>, /** sid -> output + input + cache writes over the whole file (not cut to a week) */ totals: HashMap<String, u64>, /** message ids counted from this file, freed if it is rewritten */ ids: Vec<String> }

#[derive(Default)]
pub struct UsageScanner { files: HashMap<PathBuf, FileRec>, seen: HashSet<String> }

#[derive(Clone, Default, Debug)]
pub struct Window { pub input: u64, pub output: u64, pub cache_read: u64, pub cache_write: u64, pub requests: u64 }

#[derive(Clone, Default, Debug)]
pub struct UsageSummary {
    pub last5h: Window,
    pub today: Window,
    pub last7d: Window,
    pub by_model_5h: Vec<(String, u64)>,
    pub per_session_today: HashMap<String, (u64, u64)>, // sid -> (output, input incl. cache)
    /// sid -> output + input + cache writes since the session began (cache reads left out); only for transcripts this scanner read.
    pub per_session_total: HashMap<String, u64>,
    pub hourly: [u64; 24],
    /// The last hour in 5-minute slices, oldest first.
    pub last_hour: [Window; 12],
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
    pub fn scan(&mut self) {
        let cutoff = now_ms() - WEEK;
        let mut files = vec![];
        walk(&projects_dir(), &mut files);
        for (file, size, mtime) in files {
            if mtime < cutoff && !self.files.contains_key(&file) { continue; }
            let rec = self.files.entry(file.clone()).or_default();
            if size < rec.offset { for id in &rec.ids { self.seen.remove(id); } *rec = FileRec::default(); } // rewritten: count it again from the start
            if size == rec.offset { continue; }
            let seen = &mut self.seen;
            let start = rec.offset;
            let Some(new_off) = read_lines_from(&file, start, size, |text| { for line in text.split('\n') {
                if !line.contains("\"usage\"") || !line.contains("\"assistant\"") { continue; }
                let Ok(e) = serde_json::from_str::<Value>(line) else { continue };
                if vstr(&e, "type") != Some("assistant") { continue; }
                let m = &e["message"];
                let u = &m["usage"];
                if u.is_null() { continue; }
                if let Some(id) = vstr(m, "id").or(vstr(&e, "requestId")) { if !seen.insert(id.to_string()) { continue; } rec.ids.push(id.to_string()); }
                let Some(ts) = vstr(&e, "timestamp").and_then(parse_iso) else { continue };
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                *rec.totals.entry(vstr(&e, "sessionId").unwrap_or("").to_string()).or_default() += n("input_tokens") + n("output_tokens") + n("cache_creation_input_tokens");
                if ts < cutoff { continue; }
                rec.events.push(Ev { ts, model: vstr(m, "model").unwrap_or("?").to_string(), sid: vstr(&e, "sessionId").unwrap_or("").to_string(),
                    inp: n("input_tokens"), out: n("output_tokens"), cr: n("cache_read_input_tokens"), cc: n("cache_creation_input_tokens") });
            } true }) else { continue };
            rec.offset = new_off;
        }
        for rec in self.files.values_mut() {
            if rec.events.first().is_some_and(|e| e.ts < cutoff) { rec.events.retain(|e| e.ts >= cutoff); }
        }
    }

    pub fn summary(&self) -> UsageSummary {
        let now = now_ms();
        let start_of_day = local_midnight_ms();
        let mut s = UsageSummary::default();
        let mut by_model: HashMap<String, u64> = HashMap::new();
        for rec in self.files.values() {
            for (sid, t) in &rec.totals { *s.per_session_total.entry(sid.clone()).or_default() += t; }
            for ev in &rec.events {
                let add = |w: &mut Window| { w.input += ev.inp; w.output += ev.out; w.cache_read += ev.cr; w.cache_write += ev.cc; w.requests += 1; };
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
                if (0..12).contains(&slice) { add(&mut s.last_hour[11 - slice as usize]); }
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
}

pub const FIVE_HOUR_MS: f64 = 5.0 * 3600e3;
pub const WEEK_MS: f64 = 7.0 * 86400e3;

/// Where a limit is heading at the average pace since its window opened (window start = reset - length).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pace { Full(f64), AtReset(f64) }

/// `Full(ts)` = hits 100% at `ts`, before the reset; `AtReset(pct)` = about `pct` when it resets.
/// None when it's already full, just reset, or too early in the window to tell (< 3%, min 10 min).
pub fn projection(l: &Limit, window_ms: f64, now: f64) -> Option<Pace> {
    let reset = l.resets_at?;
    if l.stale || l.pct >= 100.0 || l.pct < 1.0 || reset <= now { return None; }
    let elapsed = now - (reset - window_ms);
    if elapsed < (window_ms * 0.03).max(600e3) { return None; }
    let rate = l.pct / elapsed; // % per ms
    let hit = now + (100.0 - l.pct) / rate;
    Some(if hit < reset { Pace::Full(hit) } else { Pace::AtReset(l.pct + rate * (reset - now)) })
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

pub fn plan_limits() -> Limits {
    let now = now_ms();
    let mut out = Limits::default();
    let sl = read_json(&stream_limits_file());
    let f = read_json(&status_dir().join("_latest_limits.json"));
    let norm = |pct: Option<f64>, reset: Option<f64>| -> Option<Limit> {
        let pct = pct?;
        match reset { Some(r) if r < now => Some(Limit { pct: 0.0, resets_at: None, stale: true }), r => Some(Limit { pct, resets_at: r, stale: false }) }
    };
    let reset_of = |v: &Value| -> Option<f64> {
        if let Some(n) = v.as_f64() { return Some(if n < 1e12 { n * 1000.0 } else { n }); }
        v.as_str().and_then(parse_iso)
    };
    let f_saved = f.as_ref().and_then(|f| f["savedAt"].as_f64());
    let sl_at = sl.as_ref().and_then(|s| s["at"].as_f64());
    let use_stream = sl.as_ref().is_some_and(|s| !s["windows"]["five_hour"].is_null()) && (f.is_none() || sl_at > f_saved);
    if use_stream {
        let w = &sl.as_ref().unwrap()["windows"];
        let conv = |x: &Value| norm(x["utilization"].as_f64().map(|u| (u * 1000.0).round() / 10.0), reset_of(&x["resetsAt"]));
        out.saved_at = sl_at;
        out.five_hour = conv(&w["five_hour"]);
        out.seven_day = conv(&w["seven_day"]);
    } else if let Some(f) = &f {
        let rl = &f["data"]["rate_limits"];
        out.saved_at = f_saved;
        out.five_hour = norm(rl["five_hour"]["used_percentage"].as_f64(), reset_of(&rl["five_hour"]["resets_at"]));
        out.seven_day = norm(rl["seven_day"]["used_percentage"].as_f64(), reset_of(&rl["seven_day"]["resets_at"]));
    }
    if let Some(fw) = sl.as_ref().map(|s| &s["windows"][FABLE_WINDOW]).filter(|v| !v.is_null()) {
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
mod tests {
    use super::*;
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
}
