// Endgame: multi-day megastructures (a Matter Decompressor on the black hole, a Dyson Sphere on the top project's star) and
// 1-2 AI rival empires at the map edge. Rivals grow on their own wall-clock timers (a turn every 3 h, also while the app is
// closed, at most 4 days of catching up): they claim free unclaimed stars (compete) and, unless a trade pact holds, declare an
// auto-war that is settled 6 h later by a seeded fight against the ships parked at home. Nothing breaks if ignored:
// a war with no ships at home costs nothing, and a lost fight only loses the home fleet.
use super::*;
use super::fleet::{mix, HOME};

const DAY: f64 = 24.0 * HOUR;
/// One rival turn.
pub const TURN: f64 = 3.0 * HOUR;
/// From a war declaration to the fight.
pub const WAR_MS: f64 = 6.0 * HOUR;
/// No new war this long after one.
const TRUCE_MS: f64 = DAY;
/// A trade pact: price, length and what it pays per hour (before multipliers).
pub const PACT_COST: f64 = 20.0;
pub const PACT_MS: f64 = 2.0 * DAY;
pub const PACT_RATE: [(usize, f64); 2] = [(ENERGY, 1.5), (MINERALS, 1.0)];
/// The second rival shows up this long after the first.
const SECOND_AFTER: f64 = 3.0 * DAY;
const POWER_CAP: f64 = 80.0;
const MAX_STARS: usize = 3;
/// Unity for beating a rival's attack, and for finishing a megastructure.
pub const WAR_UNITY: f64 = 20.0;
pub const MEGA_UNITY: f64 = 30.0;
const RIVAL_NAMES: [&str; 4] = ["Zhar Concord", "Veil Syndicate", "Kesh Remnant", "Orrery Combine"];

/// A megastructure kind: cost, build time, what it needs and what it gives once built (percent income, like techs).
pub struct MegaDef { pub id: &'static str, pub name: &'static str, pub cost: &'static [(usize, f64)], pub days: f64, pub techs: usize, pub top: bool, pub mods: &'static [(usize, f64)], pub text: &'static str }
pub const MEGAS: [MegaDef; 2] = [
    MegaDef { id: "decompressor", name: "Matter Decompressor", cost: &[(MINERALS, 350.0), (ALLOYS, 60.0)], days: 3.0, techs: 3, top: false, mods: &[(MINERALS, 40.0), (ALLOYS, 25.0)], text: "A ring around the black hole turns its mass into ore." },
    MegaDef { id: "dyson", name: "Dyson Sphere", cost: &[(ENERGY, 500.0), (ALLOYS, 80.0)], days: 4.0, techs: 6, top: true, mods: &[(ENERGY, 50.0), (RESEARCH, 15.0)], text: "Wraps the star of your busiest project." },
];
pub fn mega(id: &str) -> Option<&'static MegaDef> { MEGAS.iter().find(|m| m.id == id) }

/// A megastructure under construction (`done` = finished); `at` is the project path of a Dyson Sphere ("" for the hole).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mega { pub id: String, pub at: String, pub start: f64, pub end: f64, pub done: bool }

impl Mega {
    /// 0..1 of the build time that has passed.
    pub fn frac(&self, now: f64) -> f64 { if self.done { 1.0 } else if self.end <= self.start { 1.0 } else { ((now - self.start) / (self.end - self.start)).clamp(0.0, 1.0) } }
}

/// One rival empire. `war_end` > 0 = a war is declared and settles then; `pact_until` > now = a trade pact; `truce` = no new war before it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rival { pub id: usize, pub born: f64, pub power: f64, pub turn: u32, pub next: f64, pub war_end: f64, pub truce: f64, pub pact_until: f64, pub stars: Vec<usize> }

/// (name, colour slot 0-3) of rival `i` of this seed: the two rivals always differ.
pub fn rival_info(seed: u64, i: usize) -> (&'static str, usize) { let k = (seed % 4) as usize + i * 2; (RIVAL_NAMES[k % 4], k % 4) }

/// Ships a rival sends when it attacks.
pub fn strength(power: f64) -> u32 { ((power * 0.5).ceil() as u32).max(1) }

impl Empire {
    pub fn mega_state(&self, id: &str) -> Option<&Mega> { self.megas.iter().find(|m| m.id == id) }

    /// Why a megastructure can't be started now (None = it can). `project` = a project star exists for the Dyson Sphere.
    pub fn mega_block(&self, id: &str, project: bool) -> Option<String> {
        let d = mega(id)?;
        if let Some(m) = self.mega_state(id) { return Some(if m.done { "built".into() } else { "under construction".into() }); }
        if self.done.len() < d.techs { return Some(format!("needs {} techs ({} done)", d.techs, self.done.len())); }
        if d.top && !project { return Some("needs a project star".into()); }
        if let Some(&(r, a)) = d.cost.iter().find(|&&(r, a)| self.stock[r] + 1e-9 < a) { return Some(format!("not enough {} ({:.0} of {a:.0})", NAMES[r], self.stock[r])); }
        None
    }

    /// Starts a megastructure (`at` = the top project's path for a Dyson Sphere). False when `mega_block` says no.
    pub fn start_mega(&mut self, id: &str, at: &str, now: f64) -> bool {
        let Some(d) = mega(id) else { return false };
        if self.mega_block(id, !at.is_empty()).is_some() { return false; }
        for &(r, a) in d.cost { self.stock[r] = (self.stock[r] - a).max(0.0); }
        self.megas.push(Mega { id: id.to_string(), at: if d.top { at.to_string() } else { String::new() }, start: now, end: now + d.days * DAY, done: false });
        self.note(now, 6, 0.0, format!("{} started: {:.0} days", d.name, d.days));
        true
    }

    /// Income percent points of one resource from finished megastructures.
    pub(super) fn mega_pct(&self, res: usize) -> f64 {
        self.megas.iter().filter(|m| m.done).filter_map(|m| mega(&m.id)).flat_map(|d| d.mods.iter()).filter(|m| m.0 == res).map(|m| m.1).sum()
    }

    /// The rival that holds unclaimed star `k` with an outpost.
    pub fn rival_holds(&self, k: usize) -> Option<usize> { self.rivals.iter().position(|r| r.stars.contains(&k)) }
    pub fn rival_name(&self, i: usize) -> &'static str { rival_info(self.seed, i).0 }
    pub fn pact_on(&self, i: usize, now: f64) -> bool { self.rivals.get(i).is_some_and(|r| r.pact_until > now) }

    /// Signs a trade pact with rival `i` for Influence (only at peace, one at a time). Pays and protects against its wars.
    pub fn trade(&mut self, i: usize, now: f64) -> bool {
        let Some(r) = self.rivals.get(i) else { return false };
        if r.war_end > 0.0 || r.pact_until > now || self.stock[INFLUENCE] + 1e-9 < PACT_COST { return false; }
        self.stock[INFLUENCE] = (self.stock[INFLUENCE] - PACT_COST).max(0.0);
        self.rivals[i].pact_until = now + PACT_MS;
        let n = self.rival_name(i);
        self.note(now, INFLUENCE, -PACT_COST, format!("trade pact with {n}"));
        true
    }

    /// Finishes megastructures, spawns and advances rivals. True when something changed (worth saving).
    pub(super) fn endgame_step(&mut self, now: f64) -> bool {
        let mut changed = false;
        for i in 0..self.megas.len() {
            if self.megas[i].done || self.megas[i].end > now { continue; }
            self.megas[i].done = true;
            let end = self.megas[i].end;
            let name = mega(&self.megas[i].id).map_or("Megastructure", |d| d.name);
            self.stock[UNITY] += MEGA_UNITY;
            self.note(end.min(now), UNITY, MEGA_UNITY, format!("{name} complete"));
            changed = true;
        }
        if self.seed == 0 { return changed; }
        if self.rivals.is_empty() || (self.rivals.len() == 1 && now - self.rivals[0].born >= SECOND_AFTER) {
            let i = self.rivals.len();
            self.rivals.push(Rival { id: i, born: now, power: 1.0, next: now + TURN, ..Default::default() });
            let n = self.rival_name(i);
            self.note(now, 6, 0.0, format!("{n} stirs at the edge of the map"));
            changed = true;
        }
        for i in 0..self.rivals.len() {
            let floor = now - 32.0 * TURN;
            if self.rivals[i].next < floor { self.rivals[i].next = floor; }
            while self.rivals[i].next <= now {
                let t = self.rivals[i].next;
                self.rival_turn(i, t);
                self.rivals[i].next += TURN;
                changed = true;
            }
            if self.rivals[i].pact_until > 0.0 && self.rivals[i].pact_until <= now {
                self.rivals[i].pact_until = 0.0;
                let n = self.rival_name(i);
                self.note(now, 6, 0.0, format!("trade pact with {n} ended"));
                changed = true;
            }
        }
        changed
    }

    /// One rival turn at time `t`: grow, then settle a war that is due, or roll for a new outpost or a new war.
    fn rival_turn(&mut self, i: usize, t: f64) {
        let seed = self.seed;
        self.rivals[i].turn += 1;
        let turn = self.rivals[i].turn;
        let h = mix(seed ^ 0x71fa_1000, i as u64 * 100_000 + turn as u64);
        let grow = 0.4 + 0.6 * ((h >> 40) as f64 / (1u64 << 24) as f64);
        { let r = &mut self.rivals[i]; r.power = (r.power + grow).min(POWER_CAP); }
        let name = self.rival_name(i);
        if self.rivals[i].war_end > 0.0 {
            if t >= self.rivals[i].war_end { self.settle_war(i, t, name); }
            return;
        }
        let x = (h >> 20) % 100;
        if x < 22 && turn >= 4 && self.rivals[i].stars.len() < MAX_STARS {
            let free: Vec<usize> = (0..expand::WILDS).filter(|&k| !self.outposts.contains(&k) && self.rival_holds(k).is_none() && self.leviathan(k).is_none() && self.battle_at(k).is_none() && self.ships_at(k) == 0).collect();
            if !free.is_empty() {
                let k = free[((h >> 8) % free.len() as u64) as usize];
                self.rivals[i].stars.push(k);
                self.note(t, 6, 0.0, format!("{name} claims {}", expand::wild(seed, k).name));
            }
        } else if (22..32).contains(&x) && turn >= 8 && self.rivals[i].power >= 6.0 && t >= self.rivals[i].truce && self.rivals[i].pact_until <= t {
            self.rivals[i].war_end = t + WAR_MS;
            let n = strength(self.rivals[i].power);
            self.note(t, 6, 0.0, format!("{name} declares war: {n} ships attack in {:.0} h, ships at home defend", WAR_MS / HOUR));
        }
    }

    /// The war of rival `i` is due: the ships at home fight what it sent.
    fn settle_war(&mut self, i: usize, t: f64, name: &str) {
        let (war_end, power) = (self.rivals[i].war_end, self.rivals[i].power);
        self.rivals[i].war_end = 0.0;
        self.rivals[i].truce = t + TRUCE_MS;
        let home = self.ships_at(HOME);
        let sent = strength(power);
        if home == 0 { self.note(t, 6, 0.0, format!("{name}'s {sent} ships found no fleet at home; nothing lost")); return; }
        let o = fleet::resolve(self.seed, 50 + i, home, war_end, sent);
        self.fleets.retain(|f| f.at != HOME);
        if o.won {
            self.park(HOME, o.left);
            self.stock[UNITY] += WAR_UNITY;
            self.rivals[i].power *= 0.7;
            let freed = self.rivals[i].stars.pop().map(|k| expand::wild(self.seed, k).name);
            self.note(t, UNITY, WAR_UNITY, format!("{name} repelled, {} of {home} ships survive{}", o.left, freed.map_or(String::new(), |s| format!(", {s} freed"))));
        } else {
            self.note(t, 6, 0.0, format!("home fleet of {home} lost against {name}'s {sent} ships"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T0: f64 = 1.8e12;
    fn started() -> Empire { let mut e = Empire::default(); e.tick(T0); e.seed = 42; e }

    #[test]
    fn megastructures_take_days_and_pay_when_done() {
        let mut e = started();
        assert!(e.mega_block("decompressor", false).unwrap().contains("techs"));
        e.done = vec!["fusion".into(), "sensors".into(), "cells".into()];
        assert!(e.mega_block("decompressor", false).unwrap().contains("not enough"));
        e.stock = [0.0, 400.0, 0.0, 100.0, 0.0, 0.0];
        assert!(e.mega_block("decompressor", false).is_none());
        assert!(!e.start_mega("nope", "", T0));
        assert!(e.start_mega("decompressor", "", T0));
        assert_eq!((e.stock[MINERALS], e.stock[ALLOYS]), (50.0, 40.0));
        assert!(!e.start_mega("decompressor", "", T0), "only one");
        assert_eq!(e.mega_block("decompressor", false).as_deref(), Some("under construction"));
        let before = e.mult(MINERALS);
        e.tick(T0 + 2.0 * DAY);
        assert!(!e.mega_state("decompressor").unwrap().done);
        assert!((e.mega_state("decompressor").unwrap().frac(T0 + 1.5 * DAY) - 0.5).abs() < 1e-9);
        assert_eq!(e.mult(MINERALS), before);
        let u = e.stock[UNITY];
        e.tick(T0 + 3.0 * DAY + 1.0);
        assert!(e.mega_state("decompressor").unwrap().done);
        assert!((e.mult(MINERALS) - before - 0.4).abs() < 1e-9);
        assert!(e.stock[UNITY] >= u + MEGA_UNITY);
        assert!(e.log.iter().any(|l| l.line().contains("Matter Decompressor complete")));
    }

    #[test]
    fn dyson_needs_a_project_and_more_tech() {
        let mut e = started();
        e.stock = [900.0, 0.0, 0.0, 200.0, 0.0, 0.0];
        e.done = (0..6).map(|i| format!("t{i}")).collect();
        assert_eq!(e.mega_block("dyson", false).as_deref(), Some("needs a project star"));
        assert!(!e.start_mega("dyson", "", T0));
        assert!(e.start_mega("dyson", "D:/p/game", T0));
        assert_eq!(e.mega_state("dyson").unwrap().at, "D:/p/game");
        assert_eq!(e.mega_state("dyson").unwrap().end - T0, 4.0 * DAY);
    }

    #[test]
    fn rivals_grow_on_their_own_timers_and_the_second_comes_later() {
        let mut e = started();
        e.tick(T0 + 1.0);
        assert_eq!(e.rivals.len(), 1);
        let p0 = e.rivals[0].power;
        e.tick(T0 + 1.0 + TURN * 5.0);
        assert!(e.rivals[0].power > p0 + 2.0 && e.rivals[0].turn == 5);
        assert_eq!(e.rivals.len(), 1);
        e.tick(T0 + 4.0 * DAY);
        assert_eq!(e.rivals.len(), 2);
        assert_ne!(e.rival_name(0), e.rival_name(1));
        // Same seed and times = same history.
        let mut f = started();
        f.tick(T0 + 1.0); f.tick(T0 + 1.0 + TURN * 5.0); f.tick(T0 + 4.0 * DAY);
        assert_eq!(f.rivals, e.rivals);
        // Offline for a month: at most 32 turns of catching up.
        e.tick(T0 + 40.0 * DAY);
        assert!(e.rivals.iter().all(|r| r.turn <= 5 + 32 + 32 + 40 && r.power <= POWER_CAP));
        assert!(e.rivals[0].next > T0 + 40.0 * DAY);
    }

    #[test]
    fn rivals_claim_stars_that_then_cannot_be_claimed() {
        let mut found = false;
        for seed in 1..40u64 {
            let mut e = Empire::default();
            e.tick(T0);
            e.seed = seed;
            let mut t = T0;
            for _ in 0..30 { t += DAY; e.tick(t); }
            if let Some(&k) = e.rivals.iter().flat_map(|r| r.stars.iter()).next() {
                found = true;
                assert!(!e.claim_ok(k) && e.rival_holds(k).is_some());
                e.stock[INFLUENCE] = 1000.0;
                assert!(!e.claim(k, t));
                assert!(e.rivals.iter().all(|r| r.stars.len() <= MAX_STARS));
                assert!(e.leviathan(k).is_none() && !e.outposts.contains(&k));
                break;
            }
        }
        assert!(found, "some rival claims a star within 30 days");
    }

    /// Runs a rival turn by turn until it declares war (None if it never does within `days`).
    fn until_war(e: &mut Empire, days: f64) -> Option<f64> {
        let mut t = T0;
        while t < T0 + days * DAY { t += TURN; e.tick(t); if e.rivals.first().is_some_and(|r| r.war_end > 0.0) { return Some(t); } }
        None
    }

    #[test]
    fn war_is_declared_then_settled_by_the_home_fleet() {
        let seed = (1..200u64).find(|&s| { let mut e = Empire::default(); e.tick(T0); e.seed = s; until_war(&mut e, 12.0).is_some() }).expect("some seed sees a war");
        // No ships: nothing lost.
        let mut e = Empire::default(); e.tick(T0); e.seed = seed;
        let t = until_war(&mut e, 12.0).unwrap();
        assert!(e.log.iter().any(|l| l.line().contains("declares war")));
        e.tick(t + WAR_MS + TURN);
        assert_eq!(e.rivals[0].war_end, 0.0);
        assert!(e.log.iter().any(|l| l.line().contains("found no fleet")));
        assert!(e.rivals[0].truce > t);
        // A big fleet wins, a tiny one is lost.
        for (ships, wins) in [(60u32, true), (1, false)] {
            let mut e = Empire::default(); e.tick(T0); e.seed = seed;
            let t = until_war(&mut e, 12.0).unwrap();
            e.fleets.push(fleet::Fleet { at: HOME, ships });
            let (u, power) = (e.stock[UNITY], e.rivals[0].power);
            e.tick(t + WAR_MS + TURN);
            if wins { assert!(e.ships_at(HOME) > 0 && e.stock[UNITY] >= u + WAR_UNITY && e.rivals[0].power < power && e.log.iter().any(|l| l.line().contains("repelled"))); }
            else { assert_eq!(e.ships_at(HOME), 0); assert!(e.log.iter().any(|l| l.line().contains("lost against"))); }
        }
    }

    #[test]
    fn a_trade_pact_pays_and_keeps_the_peace() {
        let seed = (1..200u64).find(|&s| { let mut e = Empire::default(); e.tick(T0); e.seed = s; until_war(&mut e, 12.0).is_some() }).unwrap();
        let mut e = Empire::default(); e.tick(T0 + 1.0); e.seed = seed; e.tick(T0 + 2.0);
        assert!(!e.trade(0, T0), "no Influence");
        let (en0, mi0) = (e.rate()[ENERGY], e.rate()[MINERALS]);
        e.stock[INFLUENCE] = 100.0;
        assert!(e.trade(0, T0 + 2.0));
        assert_eq!(e.stock[INFLUENCE], 100.0 - PACT_COST);
        assert!(!e.trade(0, T0 + 3.0), "one at a time");
        assert!(e.rate()[ENERGY] > en0 && e.rate()[MINERALS] > mi0);
        let mut t = T0;
        while t < T0 + 2.0 * DAY - TURN { t += TURN; e.tick(t); assert_eq!(e.rivals[0].war_end, 0.0, "no war during a pact"); }
        e.tick(T0 + 2.0 * DAY + 3.0 * HOUR);
        assert!(!e.pact_on(0, e.last_tick) && e.log.iter().any(|l| l.line().contains("pact with") && l.line().contains("ended")));
        assert_eq!(e.rate()[ENERGY], en0);
    }

    #[test]
    fn endgame_state_survives_save_and_load() {
        let mut e = started();
        e.stock[INFLUENCE] = 50.0;
        e.tick(T0 + 1.0);
        e.trade(0, T0 + 1.0);
        e.megas.push(Mega { id: "dyson".into(), at: "x".into(), start: T0, end: T0 + DAY, done: false });
        let p = std::env::temp_dir().join(format!("empire-endgame-{}.json", std::process::id()));
        assert!(e.save(&p));
        let back = Empire::load(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!((back.rivals.clone(), back.megas.clone()), (e.rivals.clone(), e.megas.clone()));
        // An old save without the fields still loads.
        assert!(serde_json::from_str::<Empire>("{\"version\":1}").is_ok());
    }
}
