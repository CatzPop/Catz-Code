//! Which finished chats the user hasn't looked at yet (`seen-chats.json` in the data folder).
//! A chat counts as looked at while it is drawn in a pane (or the inspector) of a focused window; we keep the chat's
//! `last_ts` from that moment. A finished chat whose `last_ts` is newer than that (and newer than `since`, the day this
//! file was first made, so old chats don't all light up) is "new": a green dot on its sidebar row and a count on its project.

use crate::backend::{Level, SessionView};
use crate::util::{data_dir, load_saved, load_when_readable, now_ms, read_json, set_unread, LOAD_TRIES};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// Entries older than this are dropped when the file is written.
const KEEP_MS: f64 = 60.0 * 86400e3;

#[derive(Default)]
pub struct Seen {
    /// Chat id -> its `last_ts` when the user last had it on screen.
    at: HashMap<String, f64>,
    /// Chats that finished before this time count as seen.
    since: f64,
    dirty: Option<Instant>,
    /// The file couldn't be read at the start (nothing is saved then): what it holds comes here once it can be.
    late: Option<Receiver<Option<Value>>>,
}

impl Seen {
    fn file() -> std::path::PathBuf { data_dir().join("seen-chats.json") }
    fn passive() -> bool { crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) }
    pub fn load() -> Self {
        let f = Self::file();
        match Self::load_from(&f, Self::passive()) {
            Ok(Some(s)) => s,
            Ok(None) => { let s = Seen { since: now_ms(), ..Default::default() }; s.save(); s }
            Err(e) => {
                eprintln!("{e}");
                let (tx, rx) = channel();
                std::thread::spawn(move || { let _ = tx.send(load_when_readable(&f, Self::passive(), Some)); });
                Seen { since: now_ms(), late: Some(rx), ..Default::default() }
            }
        }
    }
    /// None = there is no file (a damaged one is moved aside). Err = it can't be read now, and is marked: no save writes over it.
    fn load_from(f: &Path, passive: bool) -> Result<Option<Self>, String> {
        Ok(load_saved(f, LOAD_TRIES, passive).inspect_err(|_| set_unread(f, true))?.map(|v| Self::from_json(&v)))
    }
    fn from_json(v: &Value) -> Self {
        Seen { at: v["at"].as_object().into_iter().flatten().filter_map(|(k, t)| t.as_f64().map(|t| (k.clone(), t))).collect(), since: v["since"].as_f64().unwrap_or_else(now_ms), ..Default::default() }
    }
    /// The file, read late, goes under what was looked at meanwhile; saving is on again.
    fn merge_under(&mut self, f: &Path, saved: Option<Value>) {
        if let Some(s) = saved.map(|v| Self::from_json(&v)) {
            self.since = s.since;
            for (id, t) in s.at { let x = self.at.entry(id).or_insert(t); *x = x.max(t); }
        }
        set_unread(f, false);
        self.dirty.get_or_insert_with(Instant::now);
    }
    /// Read only (the phone): never creates, moves or writes the file; None when there is none or it can't be read.
    pub fn peek() -> Option<Self> {
        Some(Self::from_json(&read_json(&Self::file())?))
    }
    /// Only for `--shot` / demo: everything finished counts, nothing is ever written.
    pub fn demo() -> Self { Seen::default() }
    fn save(&self) {
        if Self::passive() { return; }
        crate::backend::write_later(Self::file(), self.to_json());
    }
    fn to_json(&self) -> Value {
        let cut = now_ms() - KEEP_MS;
        let at: serde_json::Map<String, Value> = self.at.iter().filter(|(_, t)| **t > cut).map(|(k, t)| (k.clone(), json!(t))).collect();
        json!({ "since": self.since, "at": at })
    }
    /// The user has this chat on screen now.
    pub fn mark(&mut self, s: &SessionView) {
        let t = s.last_ts.max(s.started_at);
        if self.at.get(&s.session_id).is_some_and(|x| *x >= t) { return; }
        self.at.insert(s.session_id.clone(), t);
        self.dirty.get_or_insert_with(Instant::now);
    }
    /// Write the file a moment after the last change (called every frame).
    pub fn tick(&mut self) {
        if let Some(v) = self.late.as_ref().and_then(|l| l.try_recv().ok()) { self.late = None; self.merge_under(&Self::file(), v); }
        if self.dirty.is_some_and(|d| d.elapsed() > Duration::from_secs(2)) { self.save(); self.dirty = None; }
    }
    /// The chat's turn is over and it finished after the user last looked at it.
    pub fn is_new(&self, s: &SessionView) -> bool {
        matches!(s.level, Level::Ready | Level::Failed | Level::Done) && s.last_ts > self.since && s.last_ts > self.at.get(&s.session_id).copied().unwrap_or(0.0)
    }
    pub fn unseen(&self, sessions: &[SessionView]) -> HashSet<String> {
        sessions.iter().filter(|s| self.is_new(s)).map(|s| s.session_id.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chat(id: &str, level: Level, last_ts: f64) -> SessionView {
        SessionView { session_id: id.into(), bg_id: None, remote_url: None, kind: "dashboard".into(), name: id.into(), cwd: String::new(), live: true, level, label: String::new(), wait: crate::backend::Wait::None,
            last_activity: None, last_ts, started_at: 0.0, tokens_today: None, cost_usd: None, tokens_total: None, model: None, agents_running: 0, context_pct: None, is_our_chat: true,
            saved_model: None, saved_effort: None, credit: false, saved_billing: None, add_dirs: vec![], branch: None, board_step: None, board_gone: false, recap: None }
    }
    #[test]
    fn locked_file_stays_and_comes_back_under_the_new_looks() {
        let d = std::env::temp_dir().join(format!("seen-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("seen-chats.json");
        let now = now_ms().floor(); // whole ms: serde_json can change the last digit of a fraction on its way through the file
        let old = json!({ "since": 100.0, "at": { "a": now - 5.0, "b": now - 5.0 } });
        std::fs::write(&f, old.to_string()).unwrap();
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&f).unwrap()).unwrap();
        let held = crate::util::hold_locked(&f);
        assert!(Seen::load_from(&f, false).is_err());
        let mut seen = Seen { since: now, ..Default::default() };
        seen.mark(&chat("a", Level::Ready, now));
        crate::util::write_json(&f, &seen.to_json());
        drop(held);
        crate::util::write_json(&f, &seen.to_json());
        assert_eq!((read(), std::fs::read_dir(&d).unwrap().count()), (old, 1), "not written over, not moved aside");
        seen.merge_under(&f, Some(read()));
        crate::util::write_json(&f, &seen.to_json());
        assert_eq!(read(), json!({ "since": 100.0, "at": { "a": now, "b": now - 5.0 } }));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn finished_after_last_look_is_new() {
        let mut seen = Seen { since: 100.0, ..Default::default() };
        assert!(!seen.is_new(&chat("old", Level::Ready, 50.0)), "finished before the file existed");
        assert!(!seen.is_new(&chat("busy", Level::Busy, 500.0)), "still working");
        assert!(!seen.is_new(&chat("you", Level::You, 500.0)), "asks for permission: shown as needs you instead");
        let mut a = chat("a", Level::Ready, 500.0);
        assert!(seen.is_new(&a) && seen.is_new(&chat("f", Level::Failed, 500.0)) && seen.is_new(&chat("d", Level::Done, 500.0)));
        seen.mark(&a);
        assert!(!seen.is_new(&a), "looked at");
        a.level = Level::Busy; a.last_ts = 600.0; seen.mark(&a); // watched while it worked: stamped at 600
        a.last_ts = 700.0; a.level = Level::Ready; // its turn ended while the user looked elsewhere
        assert!(seen.is_new(&a), "a newer finished turn is new again");
        assert_eq!(seen.unseen(&[a.clone(), chat("b", Level::Busy, 900.0)]), HashSet::from(["a".to_string()]));
    }
}
