// Empire game state for game mode (design: Stellaris-style idle empire fed by real work). Six resources, earned from what
// chats get done (finishes, edits, reads, subagents, board steps, fast answers, streaks), never from raw token spend, plus a
// small passive trickle that also accrues while the app is closed (capped at 8 h). Pure rules here; `game.rs` turns snapshot
// diffs into `Event`s and draws. Saved as `empire.json` in the data folder (tmp + rename; a file that won't parse is moved aside).
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub mod crisis;
pub mod endgame;
pub mod events;
pub mod expand;
pub mod fleet;
pub mod leaders;
pub mod policy;
#[cfg(test)]
mod sim;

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

/// Tech fields, in tab order.
pub const FIELDS: [&str; 3] = ["Physics", "Society", "Engineering"];
/// An unpicked field picks one of its cards by itself after this long (no fail state, nothing waits on you).
pub const AUTO_PICK_MS: f64 = 6.0 * HOUR;

/// One tech: `cost` Research, and `+pct`% income of each listed resource once done.
pub struct Tech { pub id: &'static str, pub name: &'static str, pub field: usize, pub cost: f64, pub mods: &'static [(usize, f64)], pub text: &'static str }
pub const TECHS: [Tech; 15] = [
    Tech { id: "fusion", name: "Fusion Reactors", field: 0, cost: 30.0, mods: &[(ENERGY, 20.0)], text: "Chats that finish pay more." },
    Tech { id: "sensors", name: "Sensor Arrays", field: 0, cost: 40.0, mods: &[(RESEARCH, 15.0)], text: "Reads and searches pay more." },
    Tech { id: "cells", name: "Quantum Cells", field: 0, cost: 70.0, mods: &[(ENERGY, 25.0)], text: "More Energy from every source." },
    Tech { id: "scans", name: "Deep Scans", field: 0, cost: 90.0, mods: &[(RESEARCH, 20.0)], text: "Research comes in faster." },
    Tech { id: "zeropoint", name: "Zero-Point Power", field: 0, cost: 150.0, mods: &[(ENERGY, 40.0), (RESEARCH, 10.0)], text: "The big Energy upgrade." },
    Tech { id: "channels", name: "Open Channels", field: 1, cost: 30.0, mods: &[(INFLUENCE, 25.0)], text: "Fast answers earn more Influence." },
    Tech { id: "rituals", name: "Shared Rituals", field: 1, cost: 45.0, mods: &[(UNITY, 25.0)], text: "Streaks and cleared stages pay more Unity." },
    Tech { id: "guilds", name: "Scholar Guilds", field: 1, cost: 70.0, mods: &[(RESEARCH, 15.0), (UNITY, 10.0)], text: "Research and a little Unity." },
    Tech { id: "replies", name: "Quick Replies", field: 1, cost: 90.0, mods: &[(INFLUENCE, 30.0)], text: "More Influence per answer." },
    Tech { id: "charter", name: "Grand Charter", field: 1, cost: 150.0, mods: &[(UNITY, 40.0), (INFLUENCE, 15.0)], text: "The big Unity upgrade." },
    Tech { id: "drills", name: "Better Drills", field: 2, cost: 30.0, mods: &[(MINERALS, 20.0)], text: "Edits pay more Minerals." },
    Tech { id: "foundry", name: "Foundry Lines", field: 2, cost: 45.0, mods: &[(ALLOYS, 25.0)], text: "Subagent runs pay more Alloys." },
    Tech { id: "miners", name: "Auto Miners", field: 2, cost: 70.0, mods: &[(MINERALS, 30.0)], text: "Minerals from every source." },
    Tech { id: "casting", name: "Alloy Casting", field: 2, cost: 90.0, mods: &[(ALLOYS, 25.0), (MINERALS, 10.0)], text: "Alloys and a little Minerals." },
    Tech { id: "nanofab", name: "Nanofab", field: 2, cost: 150.0, mods: &[(ENERGY, 10.0), (MINERALS, 10.0), (ALLOYS, 10.0)], text: "A bit of everything physical." },
];
pub fn tech(id: &str) -> Option<&'static Tech> { TECHS.iter().find(|t| t.id == id) }
/// "+20% Energy, +10% Research".
pub fn mods_text(t: &Tech) -> String { t.mods.iter().map(|(r, p)| format!("+{p:.0}% {}", NAMES[*r])).collect::<Vec<_>>().join(", ") }

/// "+40% Minerals, +25% Alloys" for a list of (resource, percent).
pub fn mods_text_of(mods: &[(usize, f64)]) -> String { mods.iter().map(|(r, p)| format!("+{p:.0}% {}", NAMES[*r])).collect::<Vec<_>>().join(", ") }

/// One tech field: up to 3 cards on offer, or the chosen tech filling with Research.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Field { pub offers: Vec<String>, pub offered_at: f64, pub chosen: Option<String>, pub progress: f64 }

/// One comms line: `+amount Resource · what`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Payout { pub ts: f64, pub res: usize, pub amount: f64, pub what: String }

impl Payout {
    pub fn line(&self) -> String {
        let n = if self.amount >= 10.0 || self.amount.fract().abs() < 0.05 { format!("{:.0}", self.amount) } else { format!("{:.1}", self.amount) };
        if self.res >= 6 { return self.what.clone(); } // a plain message (events)
        let n = if self.amount < 0.0 { format!("-{}", n.trim_start_matches('-')) } else { format!("+{n}") };
        format!("{n} {} · {}", NAMES[self.res], self.what)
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
    /// Tech: the three fields, finished tech ids, and the card-draw random state.
    pub fields: [Field; 3],
    pub done: Vec<String>,
    pub rng: u64,
    /// Events: open ones, chained follow-ups waiting (id, due ms), ids already seen, choice flags, cleared stages, last survey sweep.
    pub open: Vec<events::Open>,
    pub queued: Vec<(String, f64)>,
    pub seen: Vec<String>,
    pub flags: Vec<String>,
    pub stages: u32,
    pub last_survey: f64,
    /// Expansion: map seed (unclaimed stars), outposts (star ids), buildings (project path, planet, building).
    pub seed: u64,
    pub outposts: Vec<usize>,
    pub builds: Vec<(String, usize, usize)>,
    /// Leaders: one per chat seen (trait from its tool mix, level from finishes).
    pub leaders: Vec<leaders::Leader>,
    /// Fleets: ships parked at home / won stars, attacks under way, stars whose Leviathan is dead.
    pub fleets: Vec<fleet::Fleet>,
    pub battles: Vec<fleet::Battle>,
    pub slain: Vec<usize>,
    /// Policy: civic id (empty = not picked yet), adopted tradition ids, running edicts; `ctx` is set by the game before events are applied (never saved).
    pub civic: String,
    pub traditions: Vec<String>,
    pub edicts: Vec<policy::Active>,
    /// Endgame: megastructures (building or built) and rival empires.
    pub megas: Vec<endgame::Mega>,
    pub rivals: Vec<endgame::Rival>,
    /// Galactic Community + crisis: weeks seen, next weekly reset (ms), this week's law, the open ballot, run start, warning shown, the crisis once it came, finished runs.
    pub weeks: u32,
    pub week_at: f64,
    pub law: String,
    pub vote: Vec<String>,
    pub run_start: f64,
    pub warned: bool,
    pub crisis: Option<crisis::Crisis>,
    pub legacy: u32,
    #[serde(skip)]
    pub ctx: policy::Ctx,
}

impl Default for Empire {
    fn default() -> Self { Empire { version: 1, stock: [0.0; 6], last_tick: 0.0, recent: vec![], log: vec![], last_day: 0, streak: 0, fields: Default::default(), done: vec![], rng: 0, open: vec![], queued: vec![], seen: vec![], flags: vec![], stages: 0, last_survey: 0.0, seed: 0, outposts: vec![], builds: vec![], leaders: vec![], fleets: vec![], battles: vec![], slain: vec![], civic: String::new(), traditions: vec![], edicts: vec![], megas: vec![], rivals: vec![], weeks: 0, week_at: 0.0, law: String::new(), vote: vec![], run_start: 0.0, warned: false, crisis: None, legacy: 0, ctx: Default::default() } }
}

impl Empire {
    /// Pays passive income up to `now` (at most `OFFLINE_CAP` worth). Returns true when something changed worth saving.
    pub fn tick(&mut self, now: f64) -> bool {
        if self.last_tick <= 0.0 || now < self.last_tick { self.last_tick = now; return true; } // first run, or the clock went back
        let gap = now - self.last_tick;
        let dt = gap.min(OFFLINE_CAP);
        self.pay_passive(dt);
        self.last_tick = now;
        self.recent.retain(|&(ts, _, _)| now - ts < HOUR);
        let fought = self.battle_step(now) | self.edict_step(now) | self.endgame_step(now) | self.crisis_step(now);
        if gap >= AWAY_MS {
            let h = dt / HOUR;
            let what = if gap > OFFLINE_CAP { format!("{h:.0} h away (capped)") } else if h >= 1.0 { format!("{h:.1} h away") } else { format!("{:.0} min away", dt / 60_000.0) };
            self.note(now, ENERGY, self.rate()[ENERGY] * h, what);
            return true;
        }
        fought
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
                self.stages += 1;
                (UNITY, 20.0, format!("stage cleared: {stage}"))
            }
        };
        let who = match ev { Event::ChatFinished { chat } | Event::ToolRun { chat, .. } | Event::Answered { chat, .. } => Some(chat.as_str()), _ => None };
        let amount = amount * who.map_or(1.0, |c| self.leader_mult(c, res)) * self.event_mult(who);
        out.push(self.gain(now, res, if storm { amount * STORM } else { amount }, what));
        out
    }

    fn gain(&mut self, now: f64, res: usize, amount: f64, what: String) -> Payout {
        let amount = amount * self.mult(res);
        self.stock[res] += amount;
        self.recent.push((now, res, amount));
        self.note(now, res, amount, what)
    }

    /// Income multiplier of one resource from the finished techs.
    pub fn mult(&self, res: usize) -> f64 {
        1.0 + self.done.iter().filter_map(|id| tech(id)).flat_map(|t| t.mods.iter()).filter(|m| m.0 == res).map(|m| m.1).sum::<f64>() / 100.0 + self.policy_pct(res) / 100.0 + self.mega_pct(res) / 100.0 + self.crisis_pct(res) / 100.0
    }

    fn rand(&mut self, now: f64) -> u64 {
        if self.rng == 0 { self.rng = (now as u64) | 1; }
        self.rng ^= self.rng << 13; self.rng ^= self.rng >> 7; self.rng ^= self.rng << 17;
        self.rng
    }

    /// Deals 3 random unfinished techs of the field (fewer when fewer are left). False when the field is finished.
    fn draw(&mut self, f: usize, now: f64) -> bool {
        let mut pool: Vec<&'static str> = TECHS.iter().filter(|t| t.field == f && !self.done.iter().any(|d| d == t.id)).map(|t| t.id).collect();
        if pool.is_empty() { return false; }
        let mut offers = vec![];
        while offers.len() < 3 && !pool.is_empty() { let i = (self.rand(now) % pool.len() as u64) as usize; offers.push(pool.remove(i).to_string()); }
        self.fields[f].offers = offers;
        self.fields[f].offered_at = now;
        true
    }

    /// Picks one of the field's offered cards. False when it isn't on offer.
    pub fn pick(&mut self, f: usize, id: &str) -> bool {
        let Some(fl) = self.fields.get_mut(f) else { return false };
        if fl.chosen.is_some() || !fl.offers.iter().any(|o| o == id) { return false; }
        fl.chosen = Some(id.to_string());
        fl.offers.clear();
        fl.progress = 0.0;
        true
    }

    /// Deals cards, auto-picks a field left alone for `AUTO_PICK_MS`, moves Research stock into the chosen techs and finishes them.
    /// Returns true when something changed (worth saving).
    pub fn tech_step(&mut self, now: f64) -> bool {
        let mut changed = false;
        for f in 0..3 {
            if let Some(id) = self.fields[f].chosen.clone() { if tech(&id).is_none_or(|t| t.field != f) { self.fields[f].chosen = None; changed = true; } } // a tech that no longer exists
            self.fields[f].offers.retain(|o| tech(o).is_some_and(|t| t.field == f));
            if self.fields[f].chosen.is_some() { continue; }
            if self.fields[f].offers.is_empty() { changed |= self.draw(f, now); continue; }
            if now < self.fields[f].offered_at { self.fields[f].offered_at = now; changed = true; }
            if now - self.fields[f].offered_at >= AUTO_PICK_MS {
                let i = (self.rand(now) % self.fields[f].offers.len() as u64) as usize;
                let id = self.fields[f].offers[i].clone();
                changed |= self.pick(f, &id);
            }
        }
        for f in 0..3 {
            let Some(t) = self.fields[f].chosen.as_deref().and_then(tech) else { continue };
            let put = self.stock[RESEARCH].min(t.cost - self.fields[f].progress).max(0.0);
            if put > 0.0 { self.stock[RESEARCH] -= put; self.fields[f].progress += put; changed = true; }
            if self.fields[f].progress >= t.cost - 1e-9 {
                self.done.push(t.id.to_string());
                self.fields[f] = Field::default();
                self.draw(f, now);
                changed = true;
            }
        }
        changed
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
        let mut r = self.rate();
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
        e.civic = "hive".into();
        e.traditions = vec!["industry".into(), "curiosity".into()];
        e.edicts = vec![policy::Active { id: "burn".into(), target: String::new(), until: now + 1.4 * HOUR }];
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
        e.done = vec!["fusion".into(), "channels".into()];
        e.fields[0].offers.clear();
        e.fields[0].chosen = Some("sensors".into());
        e.fields[0].progress = 18.0;
        e.stock[RESEARCH] = 0.0;
        e.rng = 0x9e37_79b9;
        for f in 1..3 { e.draw(f, now - 2.0 * HOUR); }
        e.last_survey = now - HOUR;
        e.open_event("beacon", now - 5.0 * HOUR);
        e.open_event("anomaly", now - 30.0 * 60_000.0);
        e.seed = 0x5eed_0001;
        e.outposts = vec![1];
        e.slain = vec![1];
        e.fleets = vec![fleet::Fleet { at: fleet::HOME, ships: 7 }];
        e.fleets.push(fleet::Fleet { at: 1, ships: 3 });
        if let Some(k) = (0..expand::WILDS).find(|&k| k != 1 && e.leviathan(k).is_some()) { e.battles.push(fleet::Battle { k, ships: 6, start: now - 4.0 * 60_000.0, end: now + 7.0 * 60_000.0 }); }
        e.run_start = now - 22.0 * 24.0 * HOUR;
        e.warned = true;
        e.weeks = 3;
        e.week_at = now + 2.0 * 24.0 * HOUR;
        e.vote = vec!["science".into(), "trade".into(), "unity".into()];
        e.legacy = 1;
        e.done.extend(["scans".to_string(), "cells".to_string()]);
        e.megas.push(endgame::Mega { id: "decompressor".into(), at: String::new(), start: now - 1.3 * 24.0 * HOUR, end: now + 1.7 * 24.0 * HOUR, done: false });
        e.rivals.push(endgame::Rival { id: 0, born: now - 5.0 * 24.0 * HOUR, power: 14.0, turn: 40, next: now + HOUR, pact_until: now + 30.0 * HOUR, stars: vec![(0..expand::WILDS).find(|&k| k != 1 && e.leviathan(k).is_none()).unwrap_or(2)], ..Default::default() });
        e.rivals.push(endgame::Rival { id: 1, born: now - 1.0 * 24.0 * HOUR, power: 7.5, turn: 8, next: now + HOUR, war_end: now + 3.0 * HOUR, ..Default::default() });
        // (session id, chat name, model, edits, shells, subagents, finishes): ids match `--demo empire` sessions.
        for (sid, name, model, ed, sh, su, fi) in [("demo-1", "Owner-only view toggle", "Opus", 14, 3, 0, 7), ("demo-2", "Shop UI polish", "Sonnet", 2, 9, 1, 4), ("demo-6", "Refactor the bot commands", "Sonnet", 6, 1, 0, 2),
            ("demo-3", "Weekly VOD highlights", "Haiku", 1, 0, 8, 10), ("demo-8", "Drone upgrade tree design", "Opus", 3, 2, 1, 1), ("demo-0", "Fix the drone pathing bug", "Opus", 8, 6, 2, 3)] {
            e.leaders.push(leaders::Leader { sid: sid.into(), name: name.into(), model: model.into(), edits: ed, shells: sh, subs: su, finishes: fi, seen: now });
        }
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::events::*;
    const T0: f64 = 1.8e12;

    /// No survey can open anything (keeps timer tests about one event).
    fn no_surveys(e: &mut Empire) { e.seen = EVENTS.iter().filter(|x| matches!(x.trig, Trig::Survey)).map(|x| x.id.to_string()).collect(); }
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
    fn draw_deals_three_distinct_unfinished_cards_of_the_field() {
        let mut e = started();
        e.done = vec!["fusion".into(), "sensors".into(), "cells".into()];
        assert!(e.tech_step(T0));
        for f in 0..3 {
            let o = &e.fields[f].offers;
            assert_eq!(o.len(), if f == 0 { 2 } else { 3 }, "{}", FIELDS[f]);
            assert!(o.iter().all(|id| tech(id).unwrap().field == f && !e.done.contains(id)));
            let mut u = o.clone(); u.sort(); u.dedup();
            assert_eq!(u.len(), o.len(), "no duplicates");
        }
        e.done.extend(["scans".into(), "zeropoint".into()]);
        e.fields[0] = Field::default();
        assert!(!e.tech_step(T0), "a finished field deals nothing");
        assert!(e.fields[0].offers.is_empty());
    }

    #[test]
    fn pick_fills_with_research_and_finishes() {
        let mut e = started();
        e.tech_step(T0);
        let id = e.fields[1].offers[0].clone();
        let cost = tech(&id).unwrap().cost;
        assert!(!e.pick(1, "fusion"), "not on offer in Society");
        assert!(e.pick(1, &id));
        assert!(!e.pick(1, &id), "one pick at a time");
        e.stock[RESEARCH] = cost / 2.0;
        e.tech_step(T0 + 1.0);
        assert_eq!((e.fields[1].progress, e.stock[RESEARCH]), (cost / 2.0, 0.0));
        e.stock[RESEARCH] = cost; // more than is needed: the rest stays in stock
        e.tech_step(T0 + 2.0);
        assert_eq!(e.done, vec![id.clone()]);
        assert!((e.stock[RESEARCH] - cost / 2.0).abs() < 1e-9);
        assert!(e.fields[1].chosen.is_none() && e.fields[1].offers.len() == 3 && !e.fields[1].offers.contains(&id), "new cards after finishing");
    }

    #[test]
    fn unpicked_field_picks_itself_and_techs_change_income() {
        let mut e = started();
        e.tech_step(T0);
        e.tech_step(T0 + AUTO_PICK_MS - 1000.0);
        assert!(e.fields.iter().all(|f| f.chosen.is_none() && f.offers.len() == 3));
        e.tech_step(T0 + AUTO_PICK_MS);
        assert!(e.fields.iter().all(|f| f.chosen.is_some() && f.offers.is_empty()));
        let mut e = started();
        e.done = vec!["fusion".into(), "zeropoint".into()];
        assert!((e.mult(ENERGY) - 1.6).abs() < 1e-9 && (e.mult(RESEARCH) - 1.1).abs() < 1e-9 && e.mult(UNITY) == 1.0);
        e.apply(&Event::ChatFinished { chat: "A".into() }, T0, 20_000, false);
        assert!((e.stock[ENERGY] - 16.0).abs() < 1e-9);
        assert!((e.per_hour(T0)[ENERGY] - (BASE_RATE[ENERGY] * 1.6 + 16.0)).abs() < 1e-9);
    }

    #[test]
    fn tech_table_is_sound() {
        for f in 0..3 { assert_eq!(TECHS.iter().filter(|t| t.field == f).count(), 5); }
        let mut ids: Vec<_> = TECHS.iter().map(|t| t.id).collect(); ids.sort(); ids.dedup();
        assert_eq!(ids.len(), TECHS.len());
    }

    #[test]
    fn events_chain_and_follow_up_opens_after_its_delay() {
        let mut e = started();
        no_surveys(&mut e);
        e.event_step(T0); // starts the survey clock
        e.open_event("beacon", T0);
        assert!(!e.resolve("nope", 0, T0) && !e.resolve("beacon", 9, T0), "unknown event / choice");
        assert!(e.resolve("beacon", 1, T0));
        assert!(e.open.is_empty() && e.stock[RESEARCH] == 10.0);
        assert!(!e.resolve("beacon", 1, T0), "answered once");
        e.event_step(T0 + 6.0 * HOUR - 1.0);
        assert!(e.open.is_empty(), "too early");
        e.event_step(T0 + 6.0 * HOUR);
        assert_eq!(e.open.len(), 1);
        assert_eq!(e.open[0].id, "beacon_signal");
        assert!(e.resolve("beacon_signal", 0, T0 + 6.0 * HOUR));
        assert!(e.flags.contains(&"contacted".to_string()) && e.stock[INFLUENCE] == 8.0);
        assert!(e.log.iter().any(|l| l.line().contains("Event: The Signal Resolves")));
    }

    #[test]
    fn unanswered_event_takes_its_default_after_24_h() {
        let mut e = started();
        e.stock[ENERGY] = 3.0;
        no_surveys(&mut e);
        e.event_step(T0);
        e.open_event("anomaly", T0); // default: keep clear (+2 Unity)
        e.event_step(T0 + AUTO_MS - 1.0);
        assert_eq!(e.open.len(), 1);
        e.event_step(T0 + AUTO_MS);
        assert!(e.open.is_empty());
        assert_eq!(e.stock[UNITY], 2.0);
        // A loss never takes more than there is.
        e.open_event("anomaly", T0 + AUTO_MS);
        assert!(e.resolve("anomaly", 0, T0 + AUTO_MS));
        assert_eq!(e.stock[ENERGY], 0.0);
        assert!(e.log.iter().any(|l| l.line() == "-3 Energy · Spatial Anomaly"));
    }

    #[test]
    fn surveys_and_milestones_open_each_event_once() {
        let mut e = started();
        e.event_step(T0);
        e.event_step(T0 + SURVEY_MS - 1.0);
        assert!(e.open.is_empty());
        e.event_step(T0 + SURVEY_MS);
        assert_eq!(e.open.len(), 1, "a survey opens one event");
        // Surveys wait while three are open.
        for k in 2..=6 { e.event_step(T0 + k as f64 * SURVEY_MS); }
        assert_eq!(e.open.len(), MAX_OPEN);
        let mut ids: Vec<_> = e.open.iter().map(|o| o.id.clone()).collect(); ids.sort(); ids.dedup();
        assert_eq!(ids.len(), MAX_OPEN, "no repeats");
        // Milestones open on their own, even when full.
        let mut e = started();
        e.event_step(T0);
        e.streak = 3;
        e.event_step(T0 + 1.0);
        assert_eq!(e.open.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["morale"]);
        e.event_step(T0 + 2.0);
        assert_eq!(e.open.len(), 1, "once only");
        e.apply(&Event::StageCleared { stage: "S".into(), clean: true }, T0, 20_000, false);
        e.event_step(T0 + 3.0);
        assert!(e.open.iter().any(|o| o.id == "dockyard"));
    }

    #[test]
    fn event_table_is_sound() {
        let mut ids: Vec<_> = EVENTS.iter().map(|e| e.id).collect(); ids.sort(); ids.dedup();
        assert_eq!(ids.len(), EVENTS.len());
        for ev in &EVENTS {
            assert!((2..=3).contains(&ev.choices.len()) && ev.default < ev.choices.len(), "{}", ev.id);
            for ch in ev.choices {
                for f in ch.effects { if let events::Eff::Gain(r, _) = f { assert!(*r < 6, "{}", ev.id); } }
                if let Some((n, h)) = ch.next { assert!(event(n).is_some_and(|x| matches!(x.trig, events::Trig::Chain)) && h > 0.0, "{}", ev.id); }
            }
            if matches!(ev.trig, events::Trig::Chain) { assert!(EVENTS.iter().any(|o| o.choices.iter().any(|c| c.next.is_some_and(|(n, _)| n == ev.id))), "{} is never reached", ev.id); }
        }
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
