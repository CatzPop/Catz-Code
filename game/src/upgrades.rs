// Upgrade catalogue: a data table, the cost curve and the effect of each level. Pure, no drawing.

/// Highest level any upgrade reaches.
pub const MAX_LEVEL: u32 = 10;

/// Where an upgrade lives: on one star system, or global (on the black hole).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope { System, Global }

#[derive(Clone, Copy, Debug)]
pub struct Upgrade {
    /// Save key (stable, never rename).
    pub key: &'static str,
    pub name: &'static str,
    pub blurb: &'static str,
    pub scope: Scope,
    /// Cost of level 1 in Matter.
    pub base_cost: u64,
    /// Cost growth per level, in percent (150 = x1.5).
    pub growth_pct: u64,
    /// Effect per level, in percent (see `effect_pct`).
    pub per_level_pct: u32,
}

pub const CATALOGUE: [Upgrade; 6] = [
    Upgrade { key: "beacon", name: "Beacon", blurb: "More packets flow down this system's lanes", scope: Scope::System, base_cost: 5, growth_pct: 150, per_level_pct: 10 },
    Upgrade { key: "observatory", name: "Observatory", blurb: "Finished board steps burst brighter and pay more", scope: Scope::System, base_cost: 8, growth_pct: 160, per_level_pct: 25 },
    Upgrade { key: "shipyard", name: "Shipyard", blurb: "This system's planets launch more ships", scope: Scope::System, base_cost: 12, growth_pct: 160, per_level_pct: 20 },
    Upgrade { key: "relay", name: "Relay", blurb: "Answering this system's chats counts as fast for longer", scope: Scope::System, base_cost: 15, growth_pct: 160, per_level_pct: 15 },
    Upgrade { key: "decompressor", name: "Decompressor", blurb: "The hole turns every token into more Matter", scope: Scope::Global, base_cost: 40, growth_pct: 180, per_level_pct: 5 },
    Upgrade { key: "telescope", name: "Telescope", blurb: "Reveals dim far constellations and pays a little more per step", scope: Scope::Global, base_cost: 60, growth_pct: 170, per_level_pct: 3 },
];

pub fn find(key: &str) -> Option<&'static Upgrade> { CATALOGUE.iter().find(|u| u.key == key) }

/// Upgrades of one scope, in catalogue order.
pub fn of_scope(scope: Scope) -> impl Iterator<Item = &'static Upgrade> { CATALOGUE.iter().filter(move |u| u.scope == scope) }

impl Upgrade {
    /// Matter to go from `level` to `level + 1`; None at max level. Saturates instead of overflowing.
    pub fn cost(&self, level: u32) -> Option<u64> {
        if level >= MAX_LEVEL { return None; }
        let mut c = self.base_cost;
        for _ in 0..level { c = c.saturating_mul(self.growth_pct) / 100; }
        Some(c.max(1))
    }

    /// Bonus in percent at `level` (0 at level 0), e.g. 30 means +30%.
    pub fn effect_pct(&self, level: u32) -> u32 { self.per_level_pct.saturating_mul(level.min(MAX_LEVEL)) }

    /// What the bonus applies to, as a short phrase.
    pub fn what(&self) -> &'static str {
        match self.key {
            "beacon" => "Matter from tokens here",
            "observatory" => "Matter from steps here",
            "shipyard" => "Matter from chats here",
            "relay" => "fast-reply time here",
            "decompressor" => "all Matter",
            "telescope" => "Matter from steps (all systems)",
            _ => "Matter",
        }
    }

    /// Exact effect for the panel: "+30% Matter from tokens here" and, below max, " > +40%".
    pub fn effect_text(&self, level: u32) -> String {
        if self.key == "relay" {
            let secs = |l: u32| (crate::combo::FAST * self.multiplier(l)).round() as u32;
            return if level >= MAX_LEVEL { format!("Fast reply = under {}s (max)", secs(level)) } else { format!("Fast reply = under {}s > {}s", secs(level), secs(level + 1)) };
        }
        let now = self.effect_pct(level);
        if level >= MAX_LEVEL { format!("+{}% {} (max)", now, self.what()) }
        else { format!("+{}% {} > +{}%", now, self.what(), self.effect_pct(level + 1)) }
    }

    /// Multiplier at `level`, 1.0 at level 0.
    pub fn multiplier(&self, level: u32) -> f32 { 1.0 + self.effect_pct(level) as f32 / 100.0 }
}

/// Try to buy the next level: Some(new matter) when `matter` covers it, None when maxed or too poor.
pub fn buy(u: &Upgrade, level: u32, matter: u64) -> Option<u64> { u.cost(level).filter(|c| *c <= matter).map(|c| matter - c) }

/// One tooltip line with a system's upgrade levels, e.g. "Beacon 3 · Relay 1"; "no upgrades yet" when all are 0.
pub fn levels_line(save: &crate::save::Save, path: &str) -> String {
    let parts: Vec<String> = of_scope(Scope::System).filter_map(|u| { let l = save.level(path, u.key); (l > 0).then(|| format!("{} {}", u.name, l)) }).collect();
    if parts.is_empty() { "no upgrades yet".to_string() } else { parts.join(" · ") }
}

/// Tooltip line naming the cheapest next system upgrade and whether `matter` covers it; empty when every upgrade here is maxed.
pub fn next_line(save: &crate::save::Save, path: &str, matter: u64) -> String {
    let best = of_scope(Scope::System).filter_map(|u| u.cost(save.level(path, u.key)).map(|c| (c, u))).min_by_key(|(c, _)| *c);
    match best {
        None => String::new(),
        Some((c, u)) if c <= matter => format!("can buy: {} for {c} Matter", u.name),
        Some((c, u)) => format!("next: {} for {c} Matter ({} short)", u.name, c - matter),
    }
}

/// Tooltip line (leading newline) naming the cheapest global upgrade `matter` can buy right now; empty when none is affordable.
pub fn global_line(save: &crate::save::Save, matter: u64) -> String {
    let best = of_scope(Scope::Global).filter_map(|u| u.cost(save.level(crate::panel::GLOBAL_KEY, u.key)).map(|c| (c, u))).filter(|(c, _)| *c <= matter).min_by_key(|(c, _)| *c);
    match best { Some((c, u)) => format!("\nCan buy: {} for {c} Matter", u.name), None => String::new() }
}

/// Matter spent on a system's upgrades so far (sum of the costs of every level bought).
pub fn invested(save: &crate::save::Save, path: &str) -> u64 {
    of_scope(Scope::System).map(|u| (0..save.level(path, u.key)).filter_map(|l| u.cost(l)).fold(0u64, |a, c| a.saturating_add(c))).fold(0u64, |a, c| a.saturating_add(c))
}

/// True when buying catalogue entry `idx` would be the first system upgrade ever bought for `path`.
pub fn is_first_buy(save: &crate::save::Save, path: &str, idx: usize) -> bool {
    CATALOGUE.get(idx).is_some_and(|u| u.scope == Scope::System) && of_scope(Scope::System).all(|u| save.level(path, u.key) == 0)
}

/// Matter spent on upgrades across every system (sum of `invested` over all saved paths).
pub fn invested_total(save: &crate::save::Save) -> u64 { save.upgrades.keys().map(|p| invested(save, p)).fold(0u64, |a, c| a.saturating_add(c)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invested_total_sums_systems() {
        let mut s = crate::save::Save::default();
        assert_eq!(invested_total(&s), 0);
        s.set_level("p", "beacon", 1);
        s.set_level("q", "beacon", 1);
        assert_eq!(invested_total(&s), invested(&s, "p") + invested(&s, "q"));
        assert!(invested_total(&s) > 0);
    }

    #[test]
    fn invested_sums_costs_of_bought_levels() {
        let mut s = crate::save::Save::default();
        assert_eq!(invested(&s, "p"), 0);
        s.set_level("p", "beacon", 2);
        let b = find("beacon").expect("beacon");
        assert_eq!(invested(&s, "p"), b.cost(0).unwrap_or(0) + b.cost(1).unwrap_or(0));
        assert_eq!(invested(&s, "other"), 0);
    }

    #[test]
    fn invested_ignores_unknown_and_global_keys() {
        let mut s = crate::save::Save::default();
        s.set_level("p", "no-such-upgrade", 5);
        s.set_level("p", "decompressor", 2);
        assert_eq!(invested(&s, "p"), 0);
        assert_eq!(invested_total(&s), 0);
    }

    #[test]
    fn next_line_states_affordability() {
        let mut s = crate::save::Save::default();
        let c = of_scope(Scope::System).filter_map(|u| u.cost(0)).min().unwrap_or(0);
        assert!(next_line(&s, "p", c).starts_with("can buy:"));
        assert!(next_line(&s, "p", 0).contains("short"));
        for u in of_scope(Scope::System) { s.set_level("p", u.key, MAX_LEVEL); }
        assert_eq!(next_line(&s, "p", 999), "");
    }

    #[test]
    fn global_line_needs_matter() {
        let mut s = crate::save::Save::default();
        assert_eq!(global_line(&s, 0), "");
        assert_eq!(global_line(&s, 40), "\nCan buy: Decompressor for 40 Matter");
        for u in of_scope(Scope::Global) { s.set_level(crate::panel::GLOBAL_KEY, u.key, MAX_LEVEL); }
        assert_eq!(global_line(&s, 999_999), "");
    }

    #[test]
    fn levels_line_lists_owned() {
        let mut s = crate::save::Save::default();
        assert_eq!(levels_line(&s, "p"), "no upgrades yet");
        s.set_level("p", "beacon", 3); s.set_level("p", "relay", 1);
        assert_eq!(levels_line(&s, "p"), "Beacon 3 · Relay 1");
    }

    #[test]
    fn keys_are_unique_and_found() {
        for (i, u) in CATALOGUE.iter().enumerate() {
            assert_eq!(find(u.key).map(|f| f.key), Some(u.key));
            assert!(CATALOGUE.iter().skip(i + 1).all(|o| o.key != u.key), "duplicate key {}", u.key);
        }
        assert!(find("nope").is_none());
    }

    #[test]
    fn cost_grows_and_stops_at_max() {
        for u in CATALOGUE.iter() {
            let mut prev = 0;
            for lv in 0..MAX_LEVEL { let c = u.cost(lv).unwrap_or(0); assert!(c > prev, "{} lv{}", u.key, lv); prev = c; }
            assert_eq!(u.cost(MAX_LEVEL), None);
            assert_eq!(u.cost(u32::MAX), None);
        }
        assert_eq!(find("beacon").and_then(|u| u.cost(0)), Some(5));
        assert_eq!(find("beacon").and_then(|u| u.cost(1)), Some(7));
    }

    #[test]
    fn effects_scale_and_clamp() {
        let b = CATALOGUE[0];
        assert_eq!(b.effect_pct(0), 0);
        assert_eq!(b.multiplier(0), 1.0);
        assert_eq!(b.effect_pct(3), 30);
        assert_eq!(b.effect_pct(99), b.effect_pct(MAX_LEVEL));
    }

    #[test]
    fn effect_text_shows_now_and_next() {
        let b = CATALOGUE[0];
        assert_eq!(b.effect_text(0), "+0% Matter from tokens here > +10%");
        assert_eq!(b.effect_text(MAX_LEVEL), "+100% Matter from tokens here (max)");
        assert!(CATALOGUE.iter().all(|u| u.what() != "Matter"));
    }

    #[test]
    fn relay_text_shows_seconds() {
        let r = find("relay").expect("relay");
        assert_eq!(r.effect_text(0), "Fast reply = under 45s > 52s");
        assert_eq!(r.effect_text(4), "Fast reply = under 72s > 79s");
        assert!(r.effect_text(MAX_LEVEL).ends_with("(max)"));
    }

    #[test]
    fn buying_needs_enough_matter() {
        let b = CATALOGUE[0];
        assert_eq!(buy(&b, 0, 4), None);
        assert_eq!(buy(&b, 0, 5), Some(0));
        assert_eq!(buy(&b, 0, 12), Some(7));
        assert_eq!(buy(&b, MAX_LEVEL, u64::MAX), None);
    }

    #[test]
    fn scopes_split() {
        assert_eq!(of_scope(Scope::Global).count(), 2);
        assert_eq!(of_scope(Scope::System).count(), 4);
    }
}
