// Policy: civics (picked once at empire creation, changeable via the reset button), edicts (Influence -> timed buffs),
// traditions and ascension perks (Unity -> permanent income bonuses). The Solar Storm debuff itself lives in `Empire::apply`.
use super::*;

pub struct Civic { pub id: &'static str, pub name: &'static str, pub text: &'static str }
pub const CIVICS: [Civic; 3] = [
    Civic { id: "hive", name: "Workaholic Hive", text: "+25% event income while 3 or more chats are working" },
    Civic { id: "bureau", name: "Efficient Bureaucracy", text: "+30% Influence from everything" },
    Civic { id: "owls", name: "Night Owls", text: "+25% event income between 22:00 and 06:00" },
];
pub fn civic(id: &str) -> Option<&'static Civic> { CIVICS.iter().find(|c| c.id == id) }

pub struct EdictDef { pub id: &'static str, pub name: &'static str, pub cost: f64, pub hours: f64, pub mods: &'static [(usize, f64)], pub text: &'static str }
pub const EDICTS: [EdictDef; 3] = [
    EdictDef { id: "focus", name: "Focus", cost: 20.0, hours: 2.0, mods: &[], text: "2x event income from the chats of one project" },
    EdictDef { id: "burn", name: "Full Burn", cost: 15.0, hours: 2.0, mods: &[(ENERGY, 50.0), (MINERALS, 50.0)], text: "+50% Energy and Minerals" },
    EdictDef { id: "grant", name: "Study Grant", cost: 15.0, hours: 2.0, mods: &[(RESEARCH, 50.0)], text: "+50% Research" },
];
pub fn edict(id: &str) -> Option<&'static EdictDef> { EDICTS.iter().find(|e| e.id == id) }
pub const MAX_EDICTS: usize = 3;

pub struct Trad { pub id: &'static str, pub name: &'static str, pub cost: f64, pub ascension: bool, pub mods: &'static [(usize, f64)], pub text: &'static str }
/// An ascension perk needs this many traditions first.
pub const ASC_NEEDS: usize = 3;
pub const TRADS: [Trad; 7] = [
    Trad { id: "industry", name: "Industry", cost: 30.0, ascension: false, mods: &[(MINERALS, 10.0)], text: "Steady hands" },
    Trad { id: "curiosity", name: "Curiosity", cost: 30.0, ascension: false, mods: &[(RESEARCH, 10.0)], text: "Read everything" },
    Trad { id: "diplomacy", name: "Diplomacy", cost: 45.0, ascension: false, mods: &[(INFLUENCE, 15.0)], text: "Friends in the right channels" },
    Trad { id: "power", name: "Grid Discipline", cost: 45.0, ascension: false, mods: &[(ENERGY, 10.0)], text: "No idle reactors" },
    Trad { id: "arms", name: "Arms Race", cost: 60.0, ascension: false, mods: &[(ALLOYS, 15.0)], text: "Every hull counts" },
    Trad { id: "synthesis", name: "Synthesis Ascension", cost: 150.0, ascension: true, mods: &[(RESEARCH, 20.0), (UNITY, 15.0)], text: "Mind and machine, one process" },
    Trad { id: "lattice", name: "Lattice Ascension", cost: 250.0, ascension: true, mods: &[(ENERGY, 15.0), (MINERALS, 15.0), (ALLOYS, 15.0)], text: "A shared industrial lattice" },
];
pub fn trad(id: &str) -> Option<&'static Trad> { TRADS.iter().find(|t| t.id == id) }
pub fn mods_line(m: &[(usize, f64)]) -> String { m.iter().map(|(r, p)| format!("+{p:.0}% {}", NAMES[*r])).collect::<Vec<_>>().join(", ") }

/// An enacted edict. `target` = project path for Focus, empty otherwise.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Active { pub id: String, pub target: String, pub until: f64 }

/// What the game knows right now and the empire can't: working chats, local hour, which project each chat belongs to.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Ctx { pub busy: usize, pub hour: u32, pub proj: Vec<(String, String)> }

impl Empire {
    /// Permanent + timed income multiplier part (percent points) of one resource from traditions, edicts and the civic.
    pub(super) fn policy_pct(&self, res: usize) -> f64 {
        let t: f64 = self.traditions.iter().filter_map(|id| trad(id)).flat_map(|t| t.mods.iter()).filter(|m| m.0 == res).map(|m| m.1).sum();
        let e: f64 = self.edicts.iter().filter_map(|a| edict(&a.id)).flat_map(|d| d.mods.iter()).filter(|m| m.0 == res).map(|m| m.1).sum();
        let c = if self.civic == "bureau" && res == INFLUENCE { 30.0 } else { 0.0 };
        t + e + c
    }

    /// Extra factor on one work event's payout: conditional civics and a Focus edict on the chat's project.
    pub(super) fn event_mult(&self, chat: Option<&str>) -> f64 {
        let mut m = 1.0;
        match self.civic.as_str() {
            "hive" if self.ctx.busy >= 3 => m *= 1.25,
            "owls" if self.ctx.hour >= 22 || self.ctx.hour < 6 => m *= 1.25,
            _ => {}
        }
        if let Some(c) = chat {
            let path = self.ctx.proj.iter().find(|(n, _)| n == c).map(|p| p.1.as_str());
            if path.is_some_and(|p| self.edicts.iter().any(|a| a.id == "focus" && a.target == p)) { m *= 2.0; }
        }
        m
    }

    pub fn set_civic(&mut self, id: &str) -> bool {
        if !self.civic.is_empty() || civic(id).is_none() { return false; }
        self.civic = id.to_string();
        true
    }
    /// The reset button: forget the civic so the picker shows again.
    pub fn reset_civic(&mut self) -> bool { !std::mem::take(&mut self.civic).is_empty() }

    /// Enacts an edict for its Influence cost. False when unknown, too poor, already running (same target) or all slots are used.
    pub fn enact(&mut self, id: &str, target: &str, now: f64) -> bool {
        let Some(d) = edict(id) else { return false };
        if self.edicts.len() >= MAX_EDICTS || self.stock[INFLUENCE] + 1e-9 < d.cost { return false; }
        if id == "focus" && target.is_empty() { return false; }
        if self.edicts.iter().any(|a| a.id == id && a.target == target) { return false; }
        self.stock[INFLUENCE] = (self.stock[INFLUENCE] - d.cost).max(0.0);
        self.edicts.push(Active { id: id.to_string(), target: target.to_string(), until: now + d.hours * HOUR });
        true
    }
    /// Drops finished edicts. True when one ended.
    pub(super) fn edict_step(&mut self, now: f64) -> bool {
        let n = self.edicts.len();
        self.edicts.retain(|a| a.until > now && edict(&a.id).is_some());
        self.edicts.len() != n
    }

    pub fn can_adopt(&self, id: &str) -> bool {
        let Some(t) = trad(id) else { return false };
        if self.traditions.iter().any(|d| d == id) || self.stock[UNITY] + 1e-9 < t.cost { return false; }
        !t.ascension || self.traditions.iter().filter_map(|d| trad(d)).filter(|d| !d.ascension).count() >= ASC_NEEDS
    }
    pub fn adopt(&mut self, id: &str) -> bool {
        if !self.can_adopt(id) { return false; }
        let Some(t) = trad(id) else { return false };
        self.stock[UNITY] = (self.stock[UNITY] - t.cost).max(0.0);
        self.traditions.push(id.to_string());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T0: f64 = 1.8e12;

    fn ev() -> Event { Event::ChatFinished { chat: "a".into() } }

    #[test]
    fn civic_is_picked_once_until_reset() {
        let mut e = Empire::default();
        assert!(!e.set_civic("nope"));
        assert!(e.set_civic("bureau"));
        assert!(!e.set_civic("owls"), "already picked");
        assert!(e.reset_civic() && !e.reset_civic());
        assert!(e.set_civic("owls"));
    }

    #[test]
    fn civics_boost_only_their_case() {
        let mut e = Empire::default();
        e.set_civic("hive");
        e.ctx.busy = 2;
        e.apply(&ev(), T0, 1, false);
        assert_eq!(e.stock[ENERGY], 10.0);
        e.ctx.busy = 3;
        e.apply(&ev(), T0 + 1.0, 1, false);
        assert_eq!(e.stock[ENERGY], 10.0 + 12.5);
        let mut b = Empire::default();
        b.set_civic("bureau");
        assert!((b.mult(INFLUENCE) - 1.3).abs() < 1e-9 && b.mult(ENERGY) == 1.0);
        let mut o = Empire::default();
        o.set_civic("owls");
        o.ctx.hour = 23;
        o.apply(&ev(), T0, 1, false);
        assert_eq!(o.stock[ENERGY], 12.5);
        o.ctx.hour = 12;
        o.apply(&ev(), T0 + 1.0, 1, false);
        assert_eq!(o.stock[ENERGY], 22.5);
    }

    #[test]
    fn edicts_cost_influence_expire_and_focus_targets_a_project() {
        let mut e = Empire::default();
        assert!(!e.enact("burn", "", T0), "no Influence");
        e.stock[INFLUENCE] = 40.0;
        assert!(!e.enact("focus", "", T0), "focus needs a project");
        assert!(e.enact("focus", "/p/a", T0));
        assert_eq!(e.stock[INFLUENCE], 20.0);
        assert!(!e.enact("focus", "/p/a", T0), "same target twice");
        e.ctx.proj = vec![("a".into(), "/p/a".into()), ("b".into(), "/p/b".into())];
        e.apply(&ev(), T0, 1, false);
        assert_eq!(e.stock[ENERGY], 20.0, "focused project pays double");
        e.apply(&Event::ChatFinished { chat: "b".into() }, T0 + 1.0, 1, false);
        assert_eq!(e.stock[ENERGY], 30.0, "other project unchanged");
        assert!(e.enact("grant", "", T0));
        assert!((e.mult(RESEARCH) - 1.5).abs() < 1e-9);
        assert!(!e.edict_step(T0 + HOUR));
        assert!(e.edict_step(T0 + 2.0 * HOUR + 1.0));
        assert!(e.edicts.is_empty() && e.mult(RESEARCH) == 1.0);
    }

    #[test]
    fn traditions_cost_unity_and_ascension_needs_three() {
        let mut e = Empire::default();
        e.stock[UNITY] = 1000.0;
        assert!(!e.adopt("synthesis"), "needs 3 traditions");
        for id in ["industry", "curiosity", "diplomacy"] { assert!(e.adopt(id)); }
        assert!(!e.adopt("industry"), "twice");
        assert!(e.adopt("synthesis"));
        assert_eq!(e.stock[UNITY], 1000.0 - 30.0 - 30.0 - 45.0 - 150.0);
        assert!((e.mult(RESEARCH) - 1.3).abs() < 1e-9);
        assert!(!e.adopt("lattice") || e.stock[UNITY] >= 0.0);
    }

    #[test]
    fn storm_cuts_event_pay_but_not_the_streak() {
        let mut e = Empire::default();
        e.apply(&ev(), T0, 1, true);
        assert_eq!(e.stock[ENERGY], 10.0 * STORM);
        assert_eq!(e.streak, 1);
    }
}
