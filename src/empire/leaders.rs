// Leaders: every chat is one. Its trait comes from the tool mix it shows (edits = Engineer, shell = Operator, subagents = Admiral),
// its level from finishes, its rank from the model; all three nudge what that chat's work pays.
use super::*;

pub const MAX_LEVEL: u32 = 10;
/// Finishes per level.
pub const PER_LEVEL: u32 = 3;
/// Tool runs of one kind before it becomes the chat's trait.
pub const MIN_ACTS: u32 = 5;
/// Leaders kept (the least recently seen drop out).
const KEEP: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trait { Engineer, Operator, Admiral }
impl Trait {
    pub fn name(self) -> &'static str { match self { Trait::Engineer => "Engineer", Trait::Operator => "Operator", Trait::Admiral => "Admiral" } }
    pub fn short(self) -> &'static str { match self { Trait::Engineer => "ENG", Trait::Operator => "OPR", Trait::Admiral => "ADM" } }
    /// The resource its bonus applies to.
    pub fn res(self) -> usize { match self { Trait::Engineer => MINERALS, Trait::Operator => ENERGY, Trait::Admiral => ALLOYS } }
    pub const BONUS: f64 = 0.25;
}

/// What a leader just did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act { Tool(Tool), Finish }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Leader { pub sid: String, pub name: String, /// "Opus", "Sonnet", ... ("" = unknown).
    pub model: String, pub edits: u32, pub shells: u32, pub subs: u32, pub finishes: u32, pub seen: f64 }

/// "claude-opus-5-5" -> "Opus"; an unknown name is kept as it is (first word, capitalised).
pub fn family(model: &str) -> String {
    let m = model.to_lowercase();
    for f in ["opus", "sonnet", "haiku", "fable"] { if m.contains(f) { return f[..1].to_uppercase() + &f[1..]; } }
    String::new()
}

impl Leader {
    pub fn level(&self) -> u32 { (1 + self.finishes / PER_LEVEL).min(MAX_LEVEL) }
    /// The most-used of the three tool kinds once it has `MIN_ACTS` runs (a tie goes to edits, then shell).
    pub fn trait_(&self) -> Option<Trait> {
        let top = self.edits.max(self.shells).max(self.subs);
        if top < MIN_ACTS { return None; }
        Some(if self.edits == top { Trait::Engineer } else if self.shells == top { Trait::Operator } else { Trait::Admiral })
    }
    /// Extra income on every resource from the model: the bigger the model, the more.
    pub fn rank_bonus(&self) -> f64 { match self.model.as_str() { "Opus" | "Fable" => 0.04, "Sonnet" => 0.02, _ => 0.0 } }
    /// Extra income on every resource from the level (3% per level above 1).
    pub fn level_bonus(&self) -> f64 { 0.03 * (self.level() - 1) as f64 }
    /// Income multiplier on one resource of this chat's work.
    pub fn mult(&self, res: usize) -> f64 {
        1.0 + self.rank_bonus() + self.level_bonus() + self.trait_().filter(|t| t.res() == res).map_or(0.0, |_| Trait::BONUS)
    }
    /// "Engineer · level 3 · Opus".
    pub fn title(&self) -> String {
        let mut v = vec![self.trait_().map_or("Recruit", Trait::name).to_string(), format!("level {}", self.level())];
        if !self.model.is_empty() { v.push(self.model.clone()); }
        v.join(" · ")
    }
    /// "+25% Minerals · +10% all" (what the leader adds), or a hint while no trait has formed.
    pub fn perks(&self) -> String {
        let all = ((self.rank_bonus() + self.level_bonus()) * 100.0).round();
        let mut v = vec![];
        if let Some(t) = self.trait_() { v.push(format!("+{:.0}% {}", Trait::BONUS * 100.0, NAMES[t.res()])); } else { v.push(format!("trait after {MIN_ACTS} edits, shell or subagent runs")); }
        if all > 0.0 { v.push(format!("+{all:.0}% all")); }
        v.join(" · ")
    }
}

impl Empire {
    /// Records what a chat did; returns the comms line when it just reached a new level.
    pub fn leader_note(&mut self, sid: &str, name: &str, model: Option<&str>, act: Act, now: f64) -> Option<Payout> {
        let i = match self.leaders.iter().position(|l| l.sid == sid) {
            Some(i) => i,
            None => {
                if self.leaders.len() >= KEEP {
                    let oldest = self.leaders.iter().enumerate().min_by(|a, b| a.1.seen.total_cmp(&b.1.seen)).map_or(0, |x| x.0);
                    self.leaders.remove(oldest);
                }
                self.leaders.push(Leader { sid: sid.to_string(), ..Default::default() });
                self.leaders.len() - 1
            }
        };
        let l = &mut self.leaders[i];
        l.name = name.to_string();
        l.seen = now;
        if let Some(f) = model.map(family).filter(|f| !f.is_empty()) { l.model = f; }
        let before = l.level();
        match act {
            Act::Tool(Tool::Edit) => l.edits += 1,
            Act::Tool(Tool::Shell) => l.shells += 1,
            Act::Tool(Tool::Subagent) => l.subs += 1,
            Act::Tool(_) => {}
            Act::Finish => l.finishes += 1,
        }
        let (lv, nm) = (l.level(), l.name.clone());
        (lv > before).then(|| self.note(now, 6, 0.0, format!("{nm} promoted to level {lv}")))
    }

    /// Income multiplier of the leader with this chat name (the most recently seen one); 1.0 when there is none.
    pub fn leader_mult(&self, chat: &str, res: usize) -> f64 {
        self.leaders.iter().filter(|l| l.name == chat).max_by(|a, b| a.seen.total_cmp(&b.seen)).map_or(1.0, |l| l.mult(res))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T0: f64 = 1.8e12;

    #[test]
    fn traits_come_from_the_tool_mix() {
        let mut e = Empire::default();
        for _ in 0..4 { e.leader_note("a", "A", None, Act::Tool(Tool::Edit), T0); }
        assert_eq!(e.leaders[0].trait_(), None, "too few runs");
        e.leader_note("a", "A", None, Act::Tool(Tool::Edit), T0);
        assert_eq!(e.leaders[0].trait_(), Some(Trait::Engineer));
        for _ in 0..6 { e.leader_note("a", "A", None, Act::Tool(Tool::Shell), T0); }
        assert_eq!(e.leaders[0].trait_(), Some(Trait::Operator));
        for _ in 0..7 { e.leader_note("a", "A", None, Act::Tool(Tool::Subagent), T0); }
        assert_eq!(e.leaders[0].trait_(), Some(Trait::Admiral));
        e.leader_note("a", "A", None, Act::Tool(Tool::Read), T0);
        assert_eq!(e.leaders.len(), 1);
    }

    #[test]
    fn finishes_level_up_with_a_comms_line() {
        let mut e = Empire::default();
        assert!(e.leader_note("a", "A", Some("claude-opus-5-5"), Act::Finish, T0).is_none());
        assert!(e.leader_note("a", "A", None, Act::Finish, T0).is_none());
        let p = e.leader_note("a", "A", None, Act::Finish, T0).expect("third finish is a level");
        assert_eq!(p.line(), "A promoted to level 2");
        assert_eq!((e.leaders[0].level(), e.leaders[0].model.as_str()), (2, "Opus"));
        for _ in 0..100 { e.leader_note("a", "A", None, Act::Finish, T0); }
        assert_eq!(e.leaders[0].level(), MAX_LEVEL);
    }

    #[test]
    fn leaders_change_what_their_work_pays() {
        let mut e = Empire::default();
        e.tick(T0); e.last_day = 20_000; e.streak = 1;
        e.apply(&Event::ToolRun { chat: "A".into(), tool: Tool::Edit }, T0, 20_000, false);
        assert_eq!(e.stock[MINERALS], 2.0, "an unknown chat pays the plain amount");
        for _ in 0..5 { e.leader_note("a", "A", Some("sonnet"), Act::Tool(Tool::Edit), T0); }
        let before = e.stock[MINERALS];
        e.apply(&Event::ToolRun { chat: "A".into(), tool: Tool::Edit }, T0, 20_000, false);
        assert!((e.stock[MINERALS] - before - 2.0 * 1.27).abs() < 1e-9, "Engineer +25% Minerals, Sonnet +2%");
        let before = e.stock[ENERGY];
        e.apply(&Event::ChatFinished { chat: "A".into() }, T0, 20_000, false);
        assert!((e.stock[ENERGY] - before - 10.0 * 1.02).abs() < 1e-9, "the trait bonus is for Minerals only");
        assert_eq!(e.leader_mult("nobody", MINERALS), 1.0);
    }

    #[test]
    fn leaders_are_capped_and_saved() {
        let mut e = Empire::default();
        for k in 0..KEEP + 5 { e.leader_note(&format!("s{k}"), "x", None, Act::Finish, T0 + k as f64); }
        assert_eq!(e.leaders.len(), KEEP);
        assert!(!e.leaders.iter().any(|l| l.sid == "s0"), "the oldest is dropped");
        let back: Empire = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
        assert_eq!(back, e);
    }
}
