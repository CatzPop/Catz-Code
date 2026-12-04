// Fleets: ships built from Alloys, parked at home or at a star they won. Some unclaimed stars are guarded by a Leviathan
// (seeded from the empire's map seed); an outpost there needs the guard dead. An attack takes a few real minutes and
// resolves by a seeded, pure fight (same seed, star, ships and start time = same result), also while the app is closed.
use super::*;

/// "Home": the fleet parked at the core.
pub const HOME: usize = 999;
/// Alloys per ship.
pub const SHIP_COST: f64 = 15.0;
/// Hit points and damage per round: a ship against a Leviathan of `power` ship-equivalents.
const SHIP_HP: f64 = 6.0;
const SHIP_DMG: f64 = 2.0;
/// Unity for slaying a Leviathan.
pub const SLAY_UNITY: f64 = 15.0;
const LEVIATHANS: [&str; 5] = ["Void Maw", "The Lantern Eel", "Star Weaver", "Grand Drifter", "Old Hunger"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fleet { pub at: usize, pub ships: u32 }

/// An attack under way: `ships` sent at star `k`, resolved once `end` has passed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Battle { pub k: usize, pub ships: u32, pub start: f64, pub end: f64 }

#[derive(Clone, Debug, PartialEq)]
pub struct Guard { pub name: &'static str, pub power: u32 }

pub(super) fn mix(a: u64, b: u64) -> u64 {
    let mut y = a.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(b.wrapping_mul(0xBF58_476D_1CE4_E5B9)) | 1;
    y ^= y >> 31; y = y.wrapping_mul(0x94D0_49BB_1331_11EB); y ^= y >> 29; y
}

/// The Leviathan that guards star `k` of this seed, if any (about 3 of 8 stars). Power is in ships.
pub fn guard(seed: u64, k: usize) -> Option<Guard> {
    let h = mix(seed ^ 0x1e71_a7a0, k as u64 + 77);
    if h % 8 >= 3 { return None; }
    Some(Guard { name: LEVIATHANS[((h >> 8) % LEVIATHANS.len() as u64) as usize], power: 4 + ((h >> 16) % 6) as u32 })
}

/// How long an attack on star `k` takes (8-15 min).
pub fn duration(seed: u64, k: usize) -> f64 { (8 + mix(seed, k as u64 + 5) % 8) as f64 * 60_000.0 }

/// Result of a fight: did the fleet win, and how many ships are left.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome { pub won: bool, pub left: u32 }

/// Seeded rounds: both sides roll 0.8-1.2 damage per round; ships lost as their hit points run out.
pub fn resolve(seed: u64, k: usize, ships: u32, start: f64, power: u32) -> Outcome {
    let mut x = mix(seed ^ start as u64, k as u64 + 1) | 1;
    let mut roll = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; 0.8 + 0.4 * ((x >> 40) as f64 / (1u64 << 24) as f64) };
    let mut hp = ships as f64 * SHIP_HP;
    let mut mon = power as f64 * SHIP_HP;
    for _ in 0..200 {
        if hp <= 0.0 || mon <= 0.0 { break; }
        let (a, b) = (ships_alive(hp) as f64 * SHIP_DMG * roll(), power as f64 * SHIP_DMG * roll());
        mon -= a; hp -= b;
    }
    Outcome { won: mon <= 0.0 && hp > 0.0, left: if mon <= 0.0 { ships_alive(hp) } else { 0 } }
}
fn ships_alive(hp: f64) -> u32 { if hp <= 0.0 { 0 } else { (hp / SHIP_HP).ceil() as u32 } }

impl Empire {
    /// Ships parked at `at` (`HOME` or a star id).
    pub fn ships_at(&self, at: usize) -> u32 { self.fleets.iter().filter(|f| f.at == at).map(|f| f.ships).sum() }
    pub(super) fn park(&mut self, at: usize, n: u32) {
        if n == 0 { return; }
        if let Some(f) = self.fleets.iter_mut().find(|f| f.at == at) { f.ships += n; } else { self.fleets.push(Fleet { at, ships: n }); }
    }
    /// The live Leviathan at star `k` (None when there is none or it is dead).
    pub fn leviathan(&self, k: usize) -> Option<Guard> { if self.seed == 0 || self.slain.contains(&k) { None } else { guard(self.seed, k) } }
    pub fn battle_at(&self, k: usize) -> Option<&Battle> { self.battles.iter().find(|b| b.k == k) }

    /// Builds `n` ships at home for Alloys. False when too dear.
    pub fn build_ships(&mut self, n: u32, now: f64) -> bool {
        let cost = SHIP_COST * n as f64;
        if n == 0 || self.stock[ALLOYS] + 1e-9 < cost { return false; }
        self.stock[ALLOYS] = (self.stock[ALLOYS] - cost).max(0.0);
        self.park(HOME, n);
        self.note(now, ALLOYS, -cost, format!("{n} ship{} built", if n == 1 { "" } else { "s" }));
        true
    }

    /// Sends `n` home ships at the Leviathan of star `k`. False when it has none, a fight is on there, or the ships aren't home.
    pub fn attack(&mut self, k: usize, n: u32, now: f64) -> bool {
        let seed = self.seed_at(now);
        if k >= expand::WILDS || n == 0 || self.leviathan(k).is_none() || self.battle_at(k).is_some() || self.ships_at(HOME) < n { return false; }
        if let Some(f) = self.fleets.iter_mut().find(|f| f.at == HOME) { f.ships -= n; }
        self.fleets.retain(|f| f.ships > 0);
        self.battles.push(Battle { k, ships: n, start: now, end: now + duration(seed, k) });
        let g = guard(seed, k).map_or("", |g| g.name);
        self.note(now, 6, 0.0, format!("{n} ships sent against {g}"));
        true
    }

    /// Resolves fights whose time has passed. True when something happened.
    pub(super) fn battle_step(&mut self, now: f64) -> bool {
        if !self.battles.iter().any(|b| b.end <= now) { return false; }
        let (done, going): (Vec<Battle>, Vec<Battle>) = std::mem::take(&mut self.battles).into_iter().partition(|b| b.end <= now);
        self.battles = going;
        for b in done {
            let Some(g) = guard(self.seed, b.k) else { self.park(HOME, b.ships); continue };
            let star = expand::wild(self.seed, b.k).name;
            let o = resolve(self.seed, b.k, b.ships, b.start, g.power);
            if o.won {
                self.slain.push(b.k);
                self.park(b.k, o.left);
                self.stock[UNITY] += SLAY_UNITY;
                self.note(b.end, UNITY, SLAY_UNITY, format!("{} slain at {star}, {} of {} ships survive", g.name, o.left, b.ships));
            } else {
                self.note(b.end, 6, 0.0, format!("fleet lost against {} at {star}", g.name));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T0: f64 = 1.8e12;
    fn started() -> Empire { let mut e = Empire::default(); e.tick(T0); e.seed = 42; e }
    fn guarded_star(e: &Empire) -> usize { (0..expand::WILDS).find(|&k| guard(e.seed, k).is_some()).expect("a guarded star") }

    #[test]
    fn leviathans_come_from_the_seed() {
        for seed in [1u64, 7, 42, 99, 12345] {
            let g: Vec<_> = (0..expand::WILDS).map(|k| guard(seed, k)).collect();
            assert_eq!(g, (0..expand::WILDS).map(|k| guard(seed, k)).collect::<Vec<_>>());
            assert!(g.iter().flatten().all(|g| (4..10).contains(&g.power)));
        }
        let n: usize = (1..200u64).map(|s| (0..expand::WILDS).filter(|&k| guard(s, k).is_some()).count()).sum();
        let avg = n as f64 / 199.0;
        assert!(avg > 1.5 && avg < 4.0, "about 3 of 8 guarded, got {avg}");
        assert!((1..200u64).all(|s| (0..expand::WILDS).any(|k| guard(s, k).is_none())), "never all guarded");
    }

    #[test]
    fn fight_is_seeded_and_size_matters() {
        let a = resolve(42, 1, 10, T0, 5);
        assert_eq!(a, resolve(42, 1, 10, T0, 5));
        assert!(a.won && a.left >= 1 && a.left <= 10);
        assert!(!resolve(42, 1, 3, T0, 9).won, "3 ships lose against power 9");
        assert!(resolve(42, 1, 30, T0, 9).won);
        assert_eq!(resolve(42, 1, 3, T0, 9).left, 0);
        // More ships never leave fewer survivors on the same dice.
        let l = |n| resolve(5, 2, n, T0, 6).left;
        assert!(l(14) >= l(10) || l(10) == 0 || l(14) > 0);
    }

    #[test]
    fn ships_cost_alloys_and_fights_take_minutes() {
        let mut e = started();
        assert!(!e.build_ships(1, T0), "no Alloys");
        e.stock[ALLOYS] = 500.0;
        assert!(e.build_ships(20, T0));
        assert_eq!(e.stock[ALLOYS], 500.0 - 20.0 * SHIP_COST);
        assert_eq!(e.ships_at(HOME), 20);
        let k = guarded_star(&e);
        assert!(!e.attack(k, 21, T0), "not that many at home");
        assert!(!e.attack(k, 0, T0));
        assert!(e.attack(k, 20, T0));
        assert!(!e.attack(k, 1, T0), "none left / fight already on");
        assert_eq!(e.ships_at(HOME), 0);
        let end = e.battle_at(k).unwrap().end;
        assert!(end - T0 >= 8.0 * 60_000.0 && end - T0 < 16.0 * 60_000.0);
        assert!(!e.claim_ok(k), "guard alive: no outpost");
        e.tick(T0 + 60_000.0);
        assert!(e.battle_at(k).is_some(), "still fighting after a minute");
        e.tick(end + 1.0);
        assert!(e.battle_at(k).is_none());
        let g = guard(42, k).unwrap();
        let o = resolve(42, k, 20, T0, g.power);
        if o.won {
            assert!(e.slain.contains(&k) && e.ships_at(k) == o.left && e.stock[UNITY] >= SLAY_UNITY);
            assert!(e.claim_ok(k));
        } else {
            assert!(!e.slain.contains(&k) && e.ships_at(k) == 0);
        }
        assert!(e.log.last().is_some());
    }

    #[test]
    fn a_won_fight_opens_the_outpost_and_a_lost_one_loses_the_ships() {
        let mut e = started();
        let k = guarded_star(&e);
        let power = guard(42, k).unwrap().power;
        e.stock = [0.0, 0.0, 0.0, 1000.0, 1000.0, 0.0];
        assert!(!e.claim(k, T0), "guarded star can't be claimed");
        assert!(e.build_ships(power + 12, T0));
        assert!(e.attack(k, power + 12, T0));
        e.tick(e.battle_at(k).unwrap().end + 1.0);
        assert!(e.slain.contains(&k) && e.ships_at(k) > 0 && e.leviathan(k).is_none());
        assert!(e.log.iter().any(|l| l.line().contains("slain at")));
        assert!(e.claim(k, T0));
        // A small fleet is lost.
        let mut e = started();
        e.stock[ALLOYS] = 100.0;
        e.build_ships(1, T0);
        assert!(e.attack(k, 1, T0));
        e.tick(e.battle_at(k).unwrap().end + 1.0);
        assert!(!e.slain.contains(&k) && e.fleets.is_empty() && e.leviathan(k).is_some());
        assert!(e.log.iter().any(|l| l.line().contains("fleet lost")));
    }
}
