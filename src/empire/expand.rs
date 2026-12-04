// Empire expansion: unclaimed stars between the project systems (which ones, their names and yields come from the empire's
// seed, so they stay the same across restarts), outposts on them bought with Influence, and planets around each project star
// (from the project path) with building slots: Generator, Mine, Lab, Foundry. All of it adds passive income (see `Empire::rate`).
use super::*;

/// Unclaimed stars in the scene (the layout may show fewer when the window is small; their ids stay put).
pub const WILDS: usize = 8;
const WILD_NAMES: [&str; 16] = ["Vesta Drift", "Kor's Reach", "Ember Gate", "Thule", "Mira Shoal", "Cinder Row", "Halcyon", "Nadir",
    "Aster Vale", "Orrin", "Pale Lantern", "Sable Knot", "Juno Rise", "Tesseract", "Lumen Fall", "Quiet Harbor"];
/// What an outpost yields per hour, by the star's resource (Energy, Minerals, Research, Alloys, Unity).
const WILD_YIELD: [(usize, f64); 5] = [(ENERGY, 2.0), (MINERALS, 1.5), (RESEARCH, 1.5), (ALLOYS, 0.5), (UNITY, 1.0)];

/// One unclaimed star: name and what an outpost there yields per hour.
#[derive(Clone, Debug, PartialEq)]
pub struct Wild { pub name: &'static str, pub res: usize, pub per_h: f64 }

/// Star `k` of the empire with this seed.
pub fn wild(seed: u64, k: usize) -> Wild {
    // Names: a seeded shuffle of the list (no repeats); yields: seeded per star.
    let mut idx: Vec<usize> = (0..WILD_NAMES.len()).collect();
    let mut x = seed | 1;
    let mut next = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x };
    for i in (1..idx.len()).rev() { let j = (next() % (i as u64 + 1)) as usize; idx.swap(i, j); }
    let mut y = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add((k as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)) | 1;
    y ^= y >> 31; y = y.wrapping_mul(0x94D0_49BB_1331_11EB); y ^= y >> 29;
    let (res, per_h) = WILD_YIELD[(y % WILD_YIELD.len() as u64) as usize];
    Wild { name: WILD_NAMES[idx[k % WILD_NAMES.len()]], res, per_h }
}

/// Influence for the next outpost (each one costs more).
pub fn outpost_cost(owned: usize) -> f64 { 25.0 + 15.0 * owned as f64 }

/// A building: what it costs once, and what it adds (or uses, negative) per hour.
pub struct Building { pub name: &'static str, pub cost: &'static [(usize, f64)], pub rate: &'static [(usize, f64)], pub text: &'static str }
pub const BUILDINGS: [Building; 4] = [
    Building { name: "Generator", cost: &[(MINERALS, 40.0)], rate: &[(ENERGY, 3.0)], text: "Steady Energy." },
    Building { name: "Mine", cost: &[(ENERGY, 40.0)], rate: &[(MINERALS, 2.0)], text: "Steady Minerals." },
    Building { name: "Lab", cost: &[(MINERALS, 50.0), (ENERGY, 20.0)], rate: &[(RESEARCH, 2.0)], text: "Steady Research." },
    Building { name: "Foundry", cost: &[(MINERALS, 80.0)], rate: &[(MINERALS, -2.0), (ALLOYS, 1.0)], text: "Turns Minerals into Alloys (stops when Minerals run out)." },
];
pub const FOUNDRY: usize = 3;
/// "40 Minerals + 20 Energy".
pub fn cost_text(b: &Building) -> String { b.cost.iter().map(|(r, a)| format!("{a:.0} {}", NAMES[*r])).collect::<Vec<_>>().join(" + ") }
/// "+3 Energy/h", "-2 Minerals/h, +1 Alloys/h".
pub fn rate_text(b: &Building) -> String { b.rate.iter().map(|(r, a)| format!("{}{} {}/h", if *a < 0.0 { "" } else { "+" }, a, NAMES[*r])).collect::<Vec<_>>().join(", ") }

/// One planet of a project star.
#[derive(Clone, Debug, PartialEq)]
pub struct Planet { pub kind: &'static str, pub slots: usize }
const KINDS: [&str; 6] = ["Rocky", "Ocean", "Desert", "Ice", "Gas giant", "Jungle"];

/// The planets around a project's star: 1-3, with 2-4 building slots each (from the path, so they never change).
pub fn planets_of(path: &str) -> Vec<Planet> {
    let h = path.to_lowercase().replace('\\', "/").bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    let n = 1 + (h % 3) as usize;
    (0..n).map(|i| { let v = h >> (8 + i * 8); Planet { kind: KINDS[(v % KINDS.len() as u64) as usize], slots: 2 + ((v >> 4) % 3) as usize } }).collect()
}
/// "I", "II", "III".
pub fn roman(i: usize) -> &'static str { ["I", "II", "III", "IV"].get(i).copied().unwrap_or("?") }

impl Empire {
    /// The seed of this empire's map (set once, from the clock).
    pub fn seed_at(&mut self, now: f64) -> u64 { if self.seed == 0 { self.seed = (now as u64).max(1); } self.seed }

    /// Can star `k` take an outpost: it exists, isn't taken and no live Leviathan guards it.
    pub fn claim_ok(&self, k: usize) -> bool { k < WILDS && !self.outposts.contains(&k) && self.leviathan(k).is_none() && self.rival_holds(k).is_none() }

    /// Buys an outpost on unclaimed star `k` for Influence. False when it is taken, guarded, out of range or too dear.
    pub fn claim(&mut self, k: usize, now: f64) -> bool {
        self.seed_at(now);
        if !self.claim_ok(k) { return false; }
        let cost = outpost_cost(self.outposts.len());
        if self.stock[INFLUENCE] + 1e-9 < cost { return false; }
        self.stock[INFLUENCE] = (self.stock[INFLUENCE] - cost).max(0.0);
        self.outposts.push(k);
        let w = wild(self.seed_at(now), k);
        self.note(now, INFLUENCE, -cost, format!("outpost on {}", w.name));
        true
    }

    /// Buildings on planet `planet` of the project at `path`.
    pub fn built(&self, path: &str, planet: usize) -> Vec<usize> { self.builds.iter().filter(|(p, i, _)| p == path && *i == planet).map(|b| b.2).collect() }

    /// Builds building `b` on a free slot of a planet. False when the planet or building doesn't exist, it is full, or too dear.
    pub fn build(&mut self, path: &str, planet: usize, b: usize, now: f64) -> bool {
        let (Some(pl), Some(bd)) = (planets_of(path).get(planet).cloned(), BUILDINGS.get(b)) else { return false };
        if self.built(path, planet).len() >= pl.slots || bd.cost.iter().any(|&(r, a)| self.stock[r] + 1e-9 < a) { return false; }
        for &(r, a) in bd.cost { self.stock[r] = (self.stock[r] - a).max(0.0); }
        self.builds.push((path.to_string(), planet, b));
        let (r, a) = bd.cost[0];
        self.note(now, r, -a, format!("{} built", bd.name));
        true
    }

    /// Income per hour from passive sources: the base trickle, outposts and buildings (techs applied; Foundry use not).
    pub fn rate(&self) -> [f64; 6] {
        let mut gain = BASE_RATE;
        let mut used = [0.0; 6];
        for &k in &self.outposts { if k < WILDS { let w = wild(self.seed, k); gain[w.res] += w.per_h; } }
        for r in &self.rivals { if r.pact_until > self.last_tick { for &(res, a) in &endgame::PACT_RATE { gain[res] += a; } } } // trade pacts (expiry is noticed at the next tick)
        for (_, _, b) in &self.builds {
            for &(r, a) in BUILDINGS.get(*b).map_or(&[][..], |x| x.rate) { if a >= 0.0 { gain[r] += a; } else { used[r] -= a; } }
        }
        let mut out = [0.0; 6];
        for r in 0..6 { out[r] = gain[r] * self.mult(r) - used[r]; }
        out
    }

    /// Pays `dt` ms of passive income; Foundries only turn Minerals into Alloys while there are Minerals.
    pub(super) fn pay_passive(&mut self, dt: f64) {
        let foundries = self.builds.iter().filter(|b| b.2 == FOUNDRY).count() as f64;
        let rate = self.rate();
        for r in 0..6 {
            let gain = rate[r] + if r == MINERALS { foundries * 2.0 } else { 0.0 } - if r == ALLOYS { foundries * self.mult(ALLOYS) } else { 0.0 };
            self.stock[r] += gain * dt / HOUR;
        }
        if foundries > 0.0 {
            let used = (foundries * 2.0 * dt / HOUR).min(self.stock[MINERALS]).max(0.0);
            self.stock[MINERALS] -= used;
            self.stock[ALLOYS] += used / 2.0 * self.mult(ALLOYS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T0: f64 = 1.8e12;
    fn started() -> Empire { let mut e = Empire::default(); e.tick(T0); e.seed = 42; e }

    #[test]
    fn wild_stars_come_from_the_seed() {
        let names = |s| (0..WILDS).map(|k| wild(s, k)).collect::<Vec<_>>();
        assert_eq!(names(7), names(7), "same seed, same stars");
        assert_ne!(names(7).iter().map(|w| w.name).collect::<Vec<_>>(), names(8).iter().map(|w| w.name).collect::<Vec<_>>());
        let mut n: Vec<_> = names(7).iter().map(|w| w.name).collect(); n.sort(); n.dedup();
        assert_eq!(n.len(), WILDS, "no name twice");
        assert!(names(7).iter().all(|w| w.per_h > 0.0 && w.res < 6));
    }

    #[test]
    fn outposts_cost_influence_and_pay() {
        let mut e = started();
        assert!(!e.claim(WILDS - 1, T0), "no Influence yet");
        e.stock[INFLUENCE] = 100.0;
        let free: Vec<usize> = (0..WILDS).filter(|&k| super::fleet::guard(42, k).is_none()).collect();
        let (s3, s0) = (free[0], free[1]);
        assert!(e.claim(s3, T0));
        assert!(!e.claim(s3, T0), "taken");
        assert!(!e.claim(WILDS, T0), "no such star");
        assert_eq!(e.stock[INFLUENCE], 75.0);
        assert!(e.claim(s0, T0));
        assert_eq!(e.stock[INFLUENCE], 75.0 - outpost_cost(1));
        assert!(e.log.iter().any(|l| l.line().starts_with("-25 Influence · outpost on ")));
        let (a, b) = (wild(42, s3), wild(42, s0));
        let mut want = BASE_RATE;
        want[a.res] += a.per_h; want[b.res] += b.per_h;
        assert_eq!(e.rate(), want);
        let before = e.stock;
        e.tick(T0 + HOUR);
        for r in 0..6 { assert!((e.stock[r] - before[r] - want[r]).abs() < 1e-9, "{}", NAMES[r]); }
        assert_eq!(e.per_hour(T0 + HOUR), want);
    }

    #[test]
    fn buildings_fill_slots_and_cost() {
        let mut e = started();
        let path = "D:/Projects/x";
        let pl = planets_of(path);
        assert!((1..=3).contains(&pl.len()) && pl.iter().all(|p| (2..=4).contains(&p.slots)));
        assert_eq!(planets_of(path), planets_of("d:\\projects\\X"), "same project, same planets");
        assert!(!e.build(path, 0, 0, T0), "too dear");
        e.stock = [1000.0; 6];
        for _ in 0..pl[0].slots { assert!(e.build(path, 0, 0, T0)); }
        assert!(!e.build(path, 0, 0, T0), "planet full");
        assert!(!e.build(path, 9, 0, T0) && !e.build(path, 0, 9, T0), "no such planet / building");
        assert_eq!(e.stock[MINERALS], 1000.0 - 40.0 * pl[0].slots as f64);
        assert_eq!(e.built(path, 0), vec![0; pl[0].slots]);
        assert!((e.rate()[ENERGY] - (BASE_RATE[ENERGY] + 3.0 * pl[0].slots as f64)).abs() < 1e-9);
        // Techs boost buildings too.
        e.done = vec!["fusion".into()];
        assert!((e.rate()[ENERGY] - (BASE_RATE[ENERGY] + 3.0 * pl[0].slots as f64) * 1.2).abs() < 1e-9);
    }

    #[test]
    fn foundry_turns_minerals_into_alloys_and_stops_when_empty() {
        let mut e = started();
        e.stock[MINERALS] = 80.0;
        assert!(e.build("p", 0, FOUNDRY, T0));
        assert_eq!(e.stock[MINERALS], 0.0);
        assert!((e.rate()[MINERALS] - (BASE_RATE[MINERALS] - 2.0)).abs() < 1e-9 && (e.rate()[ALLOYS] - 1.0).abs() < 1e-9);
        // Base +1 Minerals/h only feeds half an hour of Foundry: 10 h give ~5 Alloys... never negative Minerals.
        for k in 1..=600 { e.tick(T0 + k as f64 * 60_000.0); assert!(e.stock[MINERALS] >= 0.0); }
        assert!(e.stock[ALLOYS] > 4.0 && e.stock[ALLOYS] <= 5.0 + 1e-6, "{}", e.stock[ALLOYS]);
        // With enough Minerals it runs at full rate.
        let mut e = started();
        e.stock[MINERALS] = 180.0;
        e.build("p", 0, FOUNDRY, T0);
        e.tick(T0 + HOUR);
        assert!((e.stock[ALLOYS] - 1.0).abs() < 1e-9 && (e.stock[MINERALS] - (100.0 + 1.0 - 2.0)).abs() < 1e-9);
    }
}
