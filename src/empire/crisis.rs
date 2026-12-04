// Galactic Community + crisis + run end.
// Community: when the weekly limit resets (seen as the stored reset time passing, so it also works after the app was closed),
// three rules are put to the vote; the one you pick is the law until the next reset (a rule nobody picks just lapses).
// Crisis: `CRISIS_AFTER` after the run began a force comes out of the black hole, with a week's warning first. Every `WAVE_MS`
// it hits home; the ships parked at home fight it (seeded, `fleet::resolve`). A lost fight loses the home fleet but wears the
// crisis down, so it can always be beaten. Beating it ends the run: a new empire (new map, empty stock) with a legacy bonus.
use super::*;
use super::fleet::HOME;

const DAY: f64 = 24.0 * HOUR;
const WEEK: f64 = 7.0 * DAY;
/// Run start to the crisis, and how long before it the warning shows.
pub const CRISIS_AFTER: f64 = 4.0 * WEEK;
pub const WARN_BEFORE: f64 = WEEK;
/// From arrival (and then between waves) to the crisis hitting home.
pub const WAVE_MS: f64 = 12.0 * HOUR;
/// Ships in the crisis at the start, per completed run more, and what a lost fight takes off (never below `MIN_POWER`).
const POWER: u32 = 12;
const POWER_PER_LEGACY: u32 = 4;
const WORN: u32 = 2;
const MIN_POWER: u32 = 3;
/// Income bonus per finished run (percent, all resources), at most `LEGACY_CAP` runs count.
pub const LEGACY_PCT: f64 = 10.0;
const LEGACY_CAP: u32 = 5;
/// Stock a new run starts with, per finished run (capped like the bonus).
const START: [(usize, f64); 3] = [(ENERGY, 60.0), (MINERALS, 40.0), (UNITY, 20.0)];
/// Unity for beating the crisis (kept as the first Unity of the new run).
pub const CRISIS_UNITY: f64 = 50.0;

/// A rule of the Galactic Community: percent income of the listed resources while it is the law.
pub struct Law { pub id: &'static str, pub name: &'static str, pub mods: &'static [(usize, f64)], pub text: &'static str }
pub const LAWS: [Law; 6] = [
    Law { id: "industry", name: "Industrial Charter", mods: &[(MINERALS, 20.0), (ALLOYS, 20.0)], text: "Mines and foundries get priority." },
    Law { id: "science", name: "Open Science Act", mods: &[(RESEARCH, 25.0)], text: "Every lab shares its findings." },
    Law { id: "trade", name: "Free Trade Pact", mods: &[(ENERGY, 20.0), (INFLUENCE, 15.0)], text: "Open lanes, busy markets." },
    Law { id: "unity", name: "Unity Decree", mods: &[(UNITY, 30.0)], text: "One voice across the stars." },
    Law { id: "overtime", name: "Standing Overtime", mods: &[(ENERGY, 12.0), (MINERALS, 12.0), (RESEARCH, 12.0)], text: "A little more of everything." },
    Law { id: "diplomacy", name: "Diplomatic Corps", mods: &[(INFLUENCE, 30.0), (UNITY, 10.0)], text: "Envoys in every capital." },
];
pub fn law(id: &str) -> Option<&'static Law> { LAWS.iter().find(|l| l.id == id) }

/// The crisis once it has come out of the black hole: `power` ships strong, hits home at `next`, `waves` hits so far.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Crisis { pub start: f64, pub power: u32, pub waves: u32, pub next: f64 }

/// Ships the crisis starts with in a run that follows `legacy` finished runs.
pub fn crisis_power(legacy: u32) -> u32 { POWER + POWER_PER_LEGACY * legacy.min(LEGACY_CAP) }

impl Empire {
    /// Income percent points of one resource from the law and from legacy.
    pub(super) fn crisis_pct(&self, res: usize) -> f64 {
        let l: f64 = law(&self.law).map_or(0.0, |l| l.mods.iter().filter(|m| m.0 == res).map(|m| m.1).sum());
        l + self.legacy_pct()
    }
    pub fn legacy_pct(&self) -> f64 { LEGACY_PCT * self.legacy.min(LEGACY_CAP) as f64 }

    /// Puts three rules to the vote (replaces an open vote).
    fn offer(&mut self, now: f64) {
        let mut pool: Vec<&'static str> = LAWS.iter().map(|l| l.id).collect();
        self.vote.clear();
        while self.vote.len() < 3 && !pool.is_empty() { let i = (self.rand(now) % pool.len() as u64) as usize; self.vote.push(pool.remove(i).to_string()); }
    }

    /// Watches the weekly limit: `resets_at` = when the snapshot says it resets (None = unknown). When the stored reset time has
    /// passed, the old law lapses and a new vote opens. True when something changed (worth saving).
    pub fn week_step(&mut self, resets_at: Option<f64>, now: f64) -> bool {
        let mut changed = false;
        if self.week_at > 0.0 && now >= self.week_at {
            self.weeks += 1;
            self.week_at = 0.0;
            self.law.clear();
            self.offer(now);
            self.note(now, 6, 0.0, "The weekly limit reset: the Galactic Community votes (Policy tab)".to_string());
            changed = true;
        }
        if let Some(r) = resets_at.filter(|&r| r > now) {
            // First sight, or the window moved (it only starts with the first use of the week): follow it; ignore small jitter.
            if self.week_at <= 0.0 || (r - self.week_at).abs() > HOUR {
                if self.week_at <= 0.0 && self.weeks == 0 && self.law.is_empty() && self.vote.is_empty() { self.offer(now); } // the very first week gets a vote too
                self.week_at = r;
                changed = true;
            }
        }
        changed
    }

    /// Enacts one of the offered rules as this week's law. False when it isn't on the ballot.
    pub fn cast(&mut self, id: &str, now: f64) -> bool {
        if !self.vote.iter().any(|v| v == id) { return false; }
        let Some(l) = law(id) else { return false };
        self.law = id.to_string();
        self.vote.clear();
        self.note(now, 6, 0.0, format!("Law of the week: {}", l.name));
        true
    }

    /// 0..1 progress to the crisis (1 once it has come), and the time left (ms, 0 once it has come).
    pub fn crisis_in(&self, now: f64) -> f64 { if self.crisis.is_some() || self.run_start <= 0.0 { 0.0 } else { (self.run_start + CRISIS_AFTER - now).max(0.0) } }
    /// The warning week has begun and the crisis hasn't come yet.
    pub fn crisis_warned(&self) -> bool { self.warned && self.crisis.is_none() }

    /// Warns, spawns the crisis, runs its waves against the home fleet. True when something changed (worth saving).
    pub(super) fn crisis_step(&mut self, now: f64) -> bool {
        let mut changed = false;
        if self.run_start <= 0.0 || now < self.run_start { self.run_start = now; changed = true; }
        if self.seed == 0 { return changed; }
        if self.crisis.is_none() {
            let arrive = self.run_start + CRISIS_AFTER;
            if !self.warned && now >= arrive - WARN_BEFORE && now < arrive {
                self.warned = true;
                self.note(now, 6, 0.0, format!("Warning: the black hole is stirring. Something comes in {:.0} days; build a fleet", (arrive - now) / DAY));
                changed = true;
            }
            if now >= arrive {
                self.warned = true;
                self.crisis = Some(Crisis { start: arrive, power: crisis_power(self.legacy), waves: 0, next: arrive + WAVE_MS });
                self.note(arrive, 6, 0.0, format!("THE CRISIS: a swarm of {} ships comes out of the black hole", crisis_power(self.legacy)));
                changed = true;
            }
        }
        for _ in 0..32 {
            let Some(c) = self.crisis.clone().filter(|c| c.next <= now) else { break };
            changed = true;
            if self.crisis_wave(c) { return true; } // the run ended
        }
        changed
    }

    /// One hit of the crisis on home at `c.next`. True when the fleet beat it (the run has ended).
    fn crisis_wave(&mut self, c: Crisis) -> bool {
        let t = c.next;
        let home = self.ships_at(HOME);
        if let Some(cr) = self.crisis.as_mut() { cr.waves += 1; cr.next += WAVE_MS; }
        if home == 0 { self.note(t, 6, 0.0, format!("The crisis ({} ships) probes home: no fleet there, nothing lost", c.power)); return false; }
        let o = fleet::resolve(self.seed, 90 + c.waves as usize, home, t, c.power);
        if o.won { self.end_run(t, o.left, home); return true; }
        self.fleets.retain(|f| f.at != HOME);
        let power = c.power.saturating_sub(WORN).max(MIN_POWER).min(c.power);
        if let Some(cr) = self.crisis.as_mut() { cr.power = power; }
        self.note(t, 6, 0.0, format!("Home fleet of {home} lost to the crisis; it is worn down to {power} ships"));
        false
    }

    /// The crisis is beaten: a new empire (new map, empty stock, no tech) that keeps the log, leaders and streak and gains legacy.
    fn end_run(&mut self, t: f64, left: u32, home: u32) {
        let legacy = self.legacy + 1;
        let mut fresh = Empire { legacy, run_start: t, last_tick: self.last_tick, rng: self.rng, last_day: self.last_day, streak: self.streak, week_at: self.week_at, log: std::mem::take(&mut self.log), leaders: std::mem::take(&mut self.leaders), ..Default::default() };
        let n = legacy.min(LEGACY_CAP) as f64;
        for &(r, a) in &START { fresh.stock[r] += a * n; }
        fresh.stock[UNITY] += CRISIS_UNITY;
        fresh.note(t, UNITY, CRISIS_UNITY, format!("Crisis beaten, {left} of {home} ships survive"));
        fresh.note(t, 6, 0.0, format!("Run {legacy} begins: +{:.0}% income from legacy, a new map, a fresh start", fresh.legacy_pct()));
        fresh.offer(t);
        *self = fresh;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T0: f64 = 1.8e12;
    fn started() -> Empire { let mut e = Empire::default(); e.tick(T0); e.seed = 42; e.tick(T0 + 1.0); e }

    #[test]
    fn first_week_gets_a_vote_and_a_reset_brings_the_next() {
        let mut e = started();
        assert!(!e.week_step(None, T0), "no limit data, nothing to do");
        assert!(e.week_step(Some(T0 + 3.0 * DAY), T0));
        assert_eq!((e.vote.len(), e.week_at), (3, T0 + 3.0 * DAY));
        let mut v = e.vote.clone(); v.sort(); v.dedup();
        assert_eq!(v.len(), 3, "distinct rules");
        assert!(!e.cast("nope", T0) && !e.cast(&LAWS.iter().map(|l| l.id).find(|id| !e.vote.iter().any(|x| x == id)).unwrap().to_string(), T0), "only what is on the ballot");
        let pick = e.vote[0].clone();
        assert!(e.cast(&pick, T0 + 1.0));
        assert!(e.vote.is_empty() && e.law == pick && !e.cast(&pick, T0 + 2.0), "one rule per week");
        // Jitter in the reported reset time changes nothing; a real move is followed.
        assert!(!e.week_step(Some(T0 + 3.0 * DAY + 5000.0), T0 + 10.0));
        assert!(e.week_step(Some(T0 + 4.0 * DAY), T0 + 10.0) && e.week_at == T0 + 4.0 * DAY);
        // The reset passes (the snapshot may already say "stale" = None): law lapses, a new vote opens, once.
        assert!(e.week_step(None, T0 + 4.0 * DAY));
        assert_eq!((e.weeks, e.law.as_str(), e.vote.len(), e.week_at), (1, "", 3, 0.0));
        assert!(!e.week_step(None, T0 + 4.0 * DAY + 1.0), "not again");
        assert!(e.week_step(Some(T0 + 11.0 * DAY), T0 + 4.0 * DAY + 2.0));
        assert_eq!((e.weeks, e.week_at), (1, T0 + 11.0 * DAY));
    }

    #[test]
    fn the_law_changes_income_for_its_week_only() {
        let mut e = started();
        e.law = "science".into();
        assert!((e.mult(RESEARCH) - 1.25).abs() < 1e-9 && e.mult(ENERGY) == 1.0);
        e.apply(&Event::StepDone { title: "x".into() }, T0, 20_000, false);
        assert!((e.stock[RESEARCH] - 15.0 * 1.25).abs() < 1e-3);
        e.week_step(Some(T0 + DAY), T0);
        e.week_step(None, T0 + DAY);
        assert_eq!(e.mult(RESEARCH), 1.0);
    }

    #[test]
    fn warning_comes_a_week_before_and_the_crisis_after_four() {
        let mut e = started();
        e.tick(T0 + 1.0);
        assert!(!e.crisis_warned());
        e.tick(T0 + CRISIS_AFTER - WARN_BEFORE - 1000.0);
        assert!(!e.crisis_warned() && e.crisis.is_none());
        e.tick(T0 + CRISIS_AFTER - WARN_BEFORE + 1000.0);
        assert!(e.crisis_warned() && e.log.iter().any(|l| l.line().contains("Warning: the black hole")));
        let n = e.log.len();
        e.tick(T0 + CRISIS_AFTER - 2.0 * DAY);
        assert!(e.log.len() == n || e.log.last().is_some_and(|l| !l.line().contains("Warning")), "warned once");
        assert!(e.crisis_in(T0 + CRISIS_AFTER - DAY) > 0.9 * DAY);
        e.tick(T0 + CRISIS_AFTER + 1.0);
        let c = e.crisis.clone().expect("the crisis has come");
        assert_eq!((c.power, c.waves), (POWER, 0));
        assert!(!e.crisis_warned() && e.crisis_in(T0 + CRISIS_AFTER + 5.0) == 0.0);
        assert!(e.log.iter().any(|l| l.line().contains("THE CRISIS")));
    }

    #[test]
    fn no_fleet_loses_nothing_and_a_lost_fight_wears_it_down() {
        let mut e = started();
        e.tick(T0 + CRISIS_AFTER + 1.0);
        e.tick(T0 + CRISIS_AFTER + WAVE_MS + 1.0);
        let c = e.crisis.clone().unwrap();
        assert_eq!((c.waves, c.power), (1, POWER), "an empty home loses nothing and doesn't weaken it either");
        assert!(e.log.iter().any(|l| l.line().contains("no fleet there")));
        e.fleets.push(fleet::Fleet { at: HOME, ships: 2 });
        e.tick(T0 + CRISIS_AFTER + 2.0 * WAVE_MS + 1.0);
        assert_eq!(e.ships_at(HOME), 0);
        let c = e.crisis.clone().unwrap();
        assert_eq!((c.waves, c.power), (2, POWER - WORN));
        // Worn down at most to the floor.
        for _ in 0..20 { e.fleets.push(fleet::Fleet { at: HOME, ships: 1 }); let t = e.crisis.as_ref().unwrap().next; e.tick(t + 1.0); }
        assert!(e.crisis.as_ref().is_none_or(|c| c.power >= MIN_POWER));
    }

    #[test]
    fn beating_it_starts_a_new_run_with_legacy() {
        let mut e = started();
        e.stock[ENERGY] = 500.0;
        e.done = vec!["fusion".into()];
        e.civic = "hive".into();
        e.outposts = vec![1];
        e.streak = 4; e.last_day = 20_000;
        e.leaders.push(leaders::Leader { sid: "s".into(), name: "A".into(), model: "Opus".into(), edits: 1, shells: 0, subs: 0, finishes: 2, seen: T0 });
        e.law = "science".into();
        e.tick(T0 + CRISIS_AFTER + 1.0);
        e.fleets.push(fleet::Fleet { at: HOME, ships: 60 });
        let old_seed = e.seed;
        e.tick(T0 + CRISIS_AFTER + WAVE_MS + 1.0);
        assert!(e.crisis.is_none() && e.legacy == 1, "beaten");
        assert_eq!((e.done.len(), e.outposts.len(), e.civic.as_str(), e.law.as_str(), e.seed, e.fleets.len(), e.megas.len(), e.rivals.len()), (0, 0, "", "", 0, 0, 0, 0), "fresh empire");
        assert_ne!(e.seed, old_seed);
        assert_eq!((e.streak, e.leaders.len(), e.vote.len()), (4, 1, 3), "streak and leaders carry over, a vote is open");
        assert!(e.log.iter().any(|l| l.line().contains("Crisis beaten")) && e.log.iter().any(|l| l.line().contains("Run 1 begins")));
        assert_eq!(e.stock[ENERGY], START[0].1 + 0.0);
        assert!((e.mult(ENERGY) - 1.1).abs() < 1e-9, "legacy +10%");
        assert_eq!(crisis_power(1), POWER + POWER_PER_LEGACY);
        // The clock restarts: no instant second crisis; the next one is 4 weeks on and stronger.
        e.tick(T0 + CRISIS_AFTER + WAVE_MS + 2.0);
        e.seed = 7;
        e.tick(T0 + CRISIS_AFTER + WAVE_MS + 2.0 * DAY);
        assert!(e.crisis.is_none());
        e.tick(T0 + 2.0 * CRISIS_AFTER + WAVE_MS + 10.0);
        assert_eq!(e.crisis.as_ref().map(|c| c.power), Some(POWER + POWER_PER_LEGACY));
    }

    #[test]
    fn crisis_state_survives_save_and_load() {
        let mut e = started();
        e.tick(T0 + CRISIS_AFTER + 1.0);
        e.week_step(Some(T0 + CRISIS_AFTER + DAY), T0 + CRISIS_AFTER + 1.0);
        e.legacy = 2;
        let p = std::env::temp_dir().join(format!("empire-crisis-{}.json", std::process::id()));
        assert!(e.save(&p));
        let back = Empire::load(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!((back.crisis.clone(), back.vote.clone(), back.week_at, back.legacy, back.run_start), (e.crisis.clone(), e.vote.clone(), e.week_at, 2, e.run_start));
        assert!(serde_json::from_str::<Empire>("{\"version\":1}").is_ok());
    }

    #[test]
    fn law_table_is_sound() {
        let mut ids: Vec<_> = LAWS.iter().map(|l| l.id).collect(); ids.sort(); ids.dedup();
        assert_eq!(ids.len(), LAWS.len());
        assert!(LAWS.iter().all(|l| l.mods.iter().all(|m| m.0 < 6)));
    }
}
