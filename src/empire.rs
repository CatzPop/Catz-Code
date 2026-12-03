// Empire game state for game mode (design: Stellaris-style idle empire fed by real work). Six resources, earned from what
// chats get done (finishes, edits, reads, subagents, board steps, fast answers, streaks), never from raw token spend, plus a
// small passive trickle that also accrues while the app is closed (capped at 8 h). Pure rules here; `game.rs` turns snapshot
// diffs into `Event`s and draws. Saved as `empire.json` in the data folder (tmp + rename; a file that won't parse is moved aside).
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const ENERGY: usize = 0;
pub const MINERALS: usize = 1;
pub const RESEARCH: usize = 2;
pub const ALLOYS: usize = 3;
pub const INFLUENCE: usize = 4;
pub const UNITY: usize = 5;
pub const NAMES: [&str; 6] = ["Energy", "Minerals", "Research", "Alloys", "Influence", "Unity"];

const HOUR: f64 = 3_600_000.0;
/// Most time paid out for when the app was closed (or the clock jumped).
pub const OFFLINE_CAP: f64 = 8.0 * HOUR;
/// Passive income per hour (before any buildings): enough that the bar moves between check-ins.
pub const BASE_RATE: [f64; 6] = [2.0, 1.0, 1.0, 0.0, 0.5, 0.0];
/// Comms payout lines kept.
const LOG_MAX: usize = 40;
/// Payouts of the same kind from the same source this close together merge into one comms line.
const MERGE_MS: f64 = 60_000.0;
/// A gap this long between ticks is "you were away": it gets its own comms line.
const AWAY_MS: f64 = 10.0 * 60_000.0;
/// Event income while 5h usage is over 90% ("Solar Storm"): mild, never harsher.
pub const STORM: f64 = 0.75;

/// What a running tool counts as (from `last_activity`, "Running Edit: src/x.rs").
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool { Edit, Read, Web, Subagent, Shell, Other }

/// The tool in a `last_activity` line; None when it isn't "Running ...".
pub fn tool_kind(activity: &str) -> Option<Tool> {
    let rest = activity.strip_prefix("Running ")?;
    Some(match rest.split(|c: char| c == ':' || c.is_whitespace()).next().unwrap_or("").to_lowercase().as_str() {
        "edit" | "write" | "multiedit" | "notebookedit" => Tool::Edit,
        "read" | "grep" | "glob" | "ls" => Tool::Read,
        "webfetch" | "websearch" => Tool::Web,
        "task" | "agent" => Tool::Subagent,
        "bash" | "powershell" => Tool::Shell,
        _ => Tool::Other,
    })
}

/// Something that happened in real work (seen by diffing snapshots).
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A chat went Busy -> Ready.
    ChatFinished { chat: String },
    /// A chat started a new tool run.
    ToolRun { chat: String, tool: Tool },
    /// A board step turned [x].
    StepDone { title: String },
    /// A chat that needed you got going again `secs` after it started waiting.
    Answered { chat: String, secs: f64 },
    /// Every step of a board stage is done; `clean` = no chat of that project is stopped with an error.
    StageCleared { stage: String, clean: bool },
}

/// One comms line: `+amount Resource · what`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Payout { pub ts: f64, pub res: usize, pub amount: f64, pub what: String }

impl Payout {
    pub fn line(&self) -> String {
        let n = if self.amount >= 10.0 || self.amount.fract().abs() < 0.05 { format!("{:.0}", self.amount) } else { format!("{:.1}", self.amount) };
        format!("+{n} {} · {}", NAMES.get(self.res).unwrap_or(&"?"), self.what)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Empire {
    pub version: u32,
    pub stock: [f64; 6],
    /// Last time passive income was paid (ms); 0 = never (the first tick only starts the clock).
    pub last_tick: f64,
    /// Event income of the last hour (ts, resource, amount), for the per-hour figures.
    pub recent: Vec<(f64, usize, f64)>,
    /// Newest last.
    pub log: Vec<Payout>,
    /// Local day number (days since 1970) of the last worked day, and how many days in a row.
    pub last_day: i64,
    pub streak: u32,
}

impl Default for Empire {
    fn default() -> Self { Empire { version: 1, stock: [0.0; 6], last_tick: 0.0, recent: vec![], log: vec![], last_day: 0, streak: 0 } }
}

impl Empire {
    /// Pays passive income up to `now` (at most `OFFLINE_CAP` worth). Returns true when something changed worth saving.
    pub fn tick(&mut self, now: f64) -> bool {
        if self.last_tick <= 0.0 || now < self.last_tick { self.last_tick = now; return true; } // first run, or the clock went back
        let gap = now - self.last_tick;
        let dt = gap.min(OFFLINE_CAP);
        for (s, r) in self.stock.iter_mut().zip(BASE_RATE) { *s += r * dt / HOUR; }
        self.last_tick = now;
        self.recent.retain(|&(ts, _, _)| now - ts < HOUR);
        if gap >= AWAY_MS {
            let h = dt / HOUR;
            let what = if gap > OFFLINE_CAP { format!("{h:.0} h away (capped)") } else if h >= 1.0 { format!("{h:.1} h away") } else { format!("{:.0} min away", dt / 60_000.0) };
            self.note(now, ENERGY, BASE_RATE[ENERGY] * h, what);
            return true;
        }
        false
    }

    /// Applies one work event at `now` (`day` = local day number, `storm` = 5h usage over 90%). Returns what it paid.
    pub fn apply(&mut self, ev: &Event, now: f64, day: i64, storm: bool) -> Vec<Payout> {
        let mut out = vec![];
        // Any work on a new day: streak (Unity), not cut by a storm.
        if day != self.last_day {
            self.streak = if self.last_day > 0 && day == self.last_day + 1 { self.streak + 1 } else { 1 };
            self.last_day = day;
            out.push(self.gain(now, UNITY, 2.0 * self.streak.min(7) as f64, format!("day {} of work in a row", self.streak)));
        }
        let (res, amount, what) = match ev {
            Event::ChatFinished { chat } => (ENERGY, 10.0, format!("{chat} finished")),
            Event::ToolRun { chat, tool } => match tool {
                Tool::Edit => (MINERALS, 2.0, format!("{chat} edits")),
                Tool::Read => (RESEARCH, 1.0, format!("{chat} reads")),
                Tool::Web => (RESEARCH, 2.0, format!("{chat} searches the web")),
                Tool::Subagent => (ALLOYS, 5.0, format!("{chat} subagents")),
                Tool::Shell | Tool::Other => return out,
            },
            Event::StepDone { title } => (RESEARCH, 15.0, format!("step {title}")),
            Event::Answered { chat, secs } => {
                let v = (5.0 * (1.0 - secs / 60.0)).max(0.0);
                if v < 0.5 { return out; }
                (INFLUENCE, (v * 10.0).round() / 10.0, format!("answered {chat} in {secs:.0} s"))
            }
            Event::StageCleared { stage, clean } => {
                if !clean { return out; }
                (UNITY, 20.0, format!("stage cleared: {stage}"))
            }
        };
        out.push(self.gain(now, res, if storm { amount * STORM } else { amount }, what));
        out
    }

    fn gain(&mut self, now: f64, res: usize, amount: f64, what: String) -> Payout {
        self.stock[res] += amount;
        self.recent.push((now, res, amount));
        self.note(now, res, amount, what)
    }

    /// Adds a comms line, merging with the last one when it's the same kind from the same source within a minute.
    fn note(&mut self, now: f64, res: usize, amount: f64, what: String) -> Payout {
        if let Some(l) = self.log.last_mut().filter(|l| l.res == res && l.what == what && now - l.ts < MERGE_MS) {
            l.amount += amount;
            l.ts = now;
            return l.clone();
        }
        let p = Payout { ts: now, res, amount, what };
        self.log.push(p.clone());
        if self.log.len() > LOG_MAX { let n = self.log.len() - LOG_MAX; self.log.drain(..n); }
        p
    }

    /// Income per hour: passive rate plus event income of the last hour.
    pub fn per_hour(&self, now: f64) -> [f64; 6] {
        let mut r = BASE_RATE;
        for &(ts, res, a) in &self.recent { if now - ts < HOUR && res < 6 { r[res] += a; } }
        r
    }

    pub fn path() -> PathBuf { crate::util::data_dir().join("empire.json") }

    /// Missing file = a new empire. A file that won't parse is moved aside (never overwritten) and a new empire starts.
    pub fn load(path: &Path) -> Empire {
        let Ok(text) = fs::read_to_string(path) else { return Empire::default() };
        match serde_json::from_str::<Empire>(&text) {
            Ok(mut e) => { e.stock.iter_mut().for_each(|s| if !s.is_finite() || *s < 0.0 { *s = 0.0 }); e }
            Err(_) => {
                if crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { return Empire::default(); } // a --shot copy never touches files
                let _ = fs::rename(path, path.with_extension(format!("bad-{}.json", crate::util::now_ms() as u64)));
                Empire::default()
            }
        }
    }

    /// Writes a per-process temp file and renames it over, so a crash or another copy never leaves half a file.
    pub fn save(&self, path: &Path) -> bool {
        let Ok(text) = serde_json::to_string(self) else { return false };
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        if fs::write(&tmp, text).is_err() { return false; }
        if fs::rename(&tmp, path).is_err() { let _ = fs::remove_file(&tmp); return false; }
        true
    }

    /// `--demo empire`: a few days in, with stock, recent income and comms lines (never saved).
    pub fn demo(now: f64) -> Empire {
        let mut e = Empire { last_tick: now, last_day: 0, ..Default::default() };
        e.stock = [412.0, 286.0, 173.0, 45.0, 22.5, 64.0];
        let day = (now / (24.0 * HOUR)).floor() as i64;
        e.last_day = day - 1;
        e.streak = 3;
        let evs = [
            Event::ToolRun { chat: "Fix leaderboard save".into(), tool: Tool::Read },
            Event::ToolRun { chat: "Restyle notifications".into(), tool: Tool::Edit },
            Event::ToolRun { chat: "Restyle notifications".into(), tool: Tool::Edit },
            Event::ToolRun { chat: "Audit the phone page".into(), tool: Tool::Subagent },
            Event::StepDone { title: "12. Resource bar".into() },
            Event::Answered { chat: "Fix leaderboard save".into(), secs: 14.0 },
            Event::ChatFinished { chat: "Restyle notifications".into() },
            Event::StageCleared { stage: "Economy core".into(), clean: true },
        ];
        let n = evs.len() as f64;
        for (i, ev) in evs.iter().enumerate() { e.apply(ev, now - (n - i as f64) * 25_000.0, day, false); }
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T0: f64 = 1.8e12;

    fn started() -> Empire { let mut e = Empire::default(); e.tick(T0); e.last_day = 20_000; e.streak = 1; e }

    #[test]
    fn first_tick_only_starts_the_clock() {
        let mut e = Empire::default();
        assert!(e.tick(T0));
        assert_eq!(e.stock, [0.0; 6]);
        assert_eq!(e.last_tick, T0);
    }

    #[test]
    fn passive_income_and_offline_cap() {
        let mut e = started();
        e.tick(T0 + HOUR);
        assert!((e.stock[ENERGY] - BASE_RATE[ENERGY]).abs() < 1e-9);
        assert_eq!(e.log.len(), 1, "an hour away gets a comms line");
        // Two days away pays 8 hours, no more.
        let before = e.stock;
        e.tick(T0 + HOUR + 48.0 * HOUR);
        for r in 0..6 { assert!((e.stock[r] - before[r] - BASE_RATE[r] * 8.0).abs() < 1e-9, "{}", NAMES[r]); }
        assert!(e.log.last().unwrap().what.contains("capped"));
        // Clock going back pays nothing.
        let before = e.stock;
        e.tick(T0);
        assert_eq!(e.stock, before);
        // Small frame-to-frame ticks add up without comms lines.
        let mut e = started();
        for k in 1..=3600 { e.tick(T0 + k as f64 * 1000.0); }
        assert!((e.stock[ENERGY] - BASE_RATE[ENERGY]).abs() < 1e-6);
        assert!(e.log.is_empty());
    }

    #[test]
    fn income_rules() {
        let day = 20_000;
        let mut e = started();
        let chat = || "A".to_string();
        e.apply(&Event::ChatFinished { chat: chat() }, T0, day, false);
        e.apply(&Event::ToolRun { chat: chat(), tool: Tool::Edit }, T0, day, false);
        e.apply(&Event::ToolRun { chat: chat(), tool: Tool::Read }, T0, day, false);
        e.apply(&Event::ToolRun { chat: chat(), tool: Tool::Web }, T0, day, false);
        e.apply(&Event::ToolRun { chat: chat(), tool: Tool::Subagent }, T0, day, false);
        assert!(e.apply(&Event::ToolRun { chat: chat(), tool: Tool::Shell }, T0, day, false).is_empty(), "shell pays nothing");
        e.apply(&Event::StepDone { title: "3. x".into() }, T0, day, false);
        e.apply(&Event::Answered { chat: chat(), secs: 0.0 }, T0, day, false);
        assert!(e.apply(&Event::Answered { chat: chat(), secs: 90.0 }, T0, day, false).is_empty(), "slow answers pay nothing");
        e.apply(&Event::Answered { chat: chat(), secs: 30.0 }, T0, day, false);
        e.apply(&Event::StageCleared { stage: "S".into(), clean: true }, T0, day, false);
        assert!(e.apply(&Event::StageCleared { stage: "S".into(), clean: false }, T0, day, false).is_empty());
        assert_eq!(e.stock, [10.0, 2.0, 1.0 + 2.0 + 15.0, 5.0, 5.0 + 2.5, 20.0]);
        let ph = e.per_hour(T0 + 1000.0);
        assert!((ph[ENERGY] - (BASE_RATE[ENERGY] + 10.0)).abs() < 1e-9);
        // Event income drops out of the per-hour figure after an hour.
        e.tick(T0 + HOUR + 1.0);
        assert_eq!(e.per_hour(T0 + HOUR + 1.0), BASE_RATE);
    }

    #[test]
    fn storm_is_mild_and_streaks_count_days() {
        let mut e = started();
        e.apply(&Event::ChatFinished { chat: "A".into() }, T0, 20_000, true);
        assert_eq!(e.stock[ENERGY], 10.0 * STORM);
        // Next day: streak 2 (+4 Unity); a skipped day resets to 1 (+2).
        e.apply(&Event::ToolRun { chat: "A".into(), tool: Tool::Shell }, T0, 20_001, false);
        assert_eq!((e.streak, e.stock[UNITY]), (2, 4.0));
        e.apply(&Event::ToolRun { chat: "A".into(), tool: Tool::Shell }, T0, 20_001, false);
        assert_eq!(e.stock[UNITY], 4.0, "same day pays once");
        e.apply(&Event::ToolRun { chat: "A".into(), tool: Tool::Shell }, T0, 20_005, false);
        assert_eq!((e.streak, e.stock[UNITY]), (1, 6.0));
    }

    #[test]
    fn comms_lines_merge_and_cap() {
        let mut e = started();
        for k in 0..5 { e.apply(&Event::ToolRun { chat: "A".into(), tool: Tool::Edit }, T0 + k as f64 * 1000.0, 20_000, false); }
        assert_eq!(e.log.len(), 1);
        assert_eq!(e.log[0].line(), "+10 Minerals · A edits");
        for k in 0..100 { e.apply(&Event::ChatFinished { chat: format!("C{k}") }, T0, 20_000, false); }
        assert_eq!(e.log.len(), LOG_MAX);
    }

    #[test]
    fn tool_kinds() {
        assert_eq!(tool_kind("Running Edit: src/a.rs"), Some(Tool::Edit));
        assert_eq!(tool_kind("Running Grep"), Some(Tool::Read));
        assert_eq!(tool_kind("Running Agent: review"), Some(Tool::Subagent));
        assert_eq!(tool_kind("Running WebSearch: x"), Some(Tool::Web));
        assert_eq!(tool_kind("Last: done"), None);
    }

    #[test]
    fn save_load_and_bad_file() {
        let dir = std::env::temp_dir().join(format!("empire-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("empire.json");
        assert_eq!(Empire::load(&p), Empire::default(), "missing file = new empire");
        let e = Empire::demo(T0);
        assert!(e.save(&p));
        assert_eq!(Empire::load(&p), e);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temp file left behind");
        fs::write(&p, "{ not json").unwrap();
        assert_eq!(Empire::load(&p), Empire::default());
        assert!(!p.exists(), "a bad file is moved aside");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        // Older / partial saves fill in defaults.
        fs::write(&p, r#"{"stock":[1,2,3,4,5,6]}"#).unwrap();
        assert_eq!(Empire::load(&p).stock, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let _ = fs::remove_dir_all(&dir);
    }
}
