// Empire events: small text events with 2-3 choices (effects, chained follow-ups after a delay). They open from surveys (a sweep every
// few hours) and milestones (techs, streak, cleared stages). Nothing is urgent: an event nobody answers picks its default choice by itself
// after 24 h, and it never pops up, takes focus or makes a sound (a badge in comms + the Events tab).
use super::*;

/// An unanswered event takes its default choice after this long.
pub const AUTO_MS: f64 = 24.0 * HOUR;
/// Time between survey sweeps (each may open one event).
pub const SURVEY_MS: f64 = 3.0 * HOUR;
/// Open events at once (surveys wait while this many are open; chains and milestones still open).
pub const MAX_OPEN: usize = 3;
/// Comms lines that are plain messages (not a payout) carry this as `res`.
pub const MSG: usize = 99;

pub enum Eff { Gain(usize, f64), Flag(&'static str) }
pub struct Choice { pub text: &'static str, pub effects: &'static [Eff], /** follow-up event id and hours until it opens */ pub next: Option<(&'static str, f64)>, pub result: &'static str }
pub enum Trig { Survey, Techs(usize), Streak(u32), Stages(u32), Chain }
pub struct Ev { pub id: &'static str, pub title: &'static str, pub text: &'static str, pub trig: Trig, /** index of the choice taken after `AUTO_MS` */ pub default: usize, pub choices: &'static [Choice] }

use Eff::{Flag, Gain};
const fn c(text: &'static str, effects: &'static [Eff], result: &'static str) -> Choice { Choice { text, effects, next: None, result } }
const fn chain(text: &'static str, effects: &'static [Eff], next: &'static str, hours: f64, result: &'static str) -> Choice { Choice { text, effects, next: Some((next, hours)), result } }

pub const EVENTS: [Ev; 11] = [
    Ev { id: "beacon", title: "Derelict Beacon", text: "A survey sweep picked up a dead beacon drifting outside the lanes. Its core is still warm.", trig: Trig::Survey, default: 2, choices: &[
        c("Strip it for parts", &[Gain(ALLOYS, 8.0), Gain(MINERALS, 5.0)], "The hull gave up alloys and ore."),
        chain("Study the signal", &[Gain(RESEARCH, 10.0)], "beacon_signal", 6.0, "The analysts want more time with it."),
        c("Leave it", &[], "The beacon drifts on.")] },
    Ev { id: "beacon_signal", title: "The Signal Resolves", text: "The beacon's pattern has resolved into a greeting. Someone, long ago, was asking to be answered.", trig: Trig::Chain, default: 1, choices: &[
        c("Answer it", &[Gain(INFLUENCE, 8.0), Flag("contacted")], "A reply goes out. Silence, then a faint echo."),
        c("Jam it", &[Gain(UNITY, 5.0)], "The crews sleep easier.")] },
    Ev { id: "anomaly", title: "Spatial Anomaly", text: "Sensors show a fold in space near the black hole's halo, humming at a regular beat.", trig: Trig::Survey, default: 2, choices: &[
        c("Fly a probe in", &[Gain(RESEARCH, 15.0), Gain(ENERGY, -5.0)], "The probe came back warm and full of data."),
        c("Send a drone", &[Gain(RESEARCH, 6.0)], "A safe, thin reading."),
        c("Keep clear", &[Gain(UNITY, 2.0)], "Crews note the caution.")] },
    Ev { id: "asteroid", title: "Rich Asteroid", text: "A tumbling rock lights up the mineral scanners.", trig: Trig::Survey, default: 1, choices: &[
        c("Mine it deep", &[Gain(MINERALS, 14.0), Gain(ENERGY, -4.0)], "The rig ran hot and came back loaded."),
        c("Scrape the surface", &[Gain(MINERALS, 6.0)], "A quick, easy haul.")] },
    Ev { id: "pilgrims", title: "Wandering Pilgrims", text: "A convoy of pilgrims asks for passage and a place to rest.", trig: Trig::Survey, default: 1, choices: &[
        c("Welcome them", &[Gain(UNITY, 8.0), Gain(MINERALS, -3.0)], "They share their songs and eat well."),
        c("Trade with them", &[Gain(INFLUENCE, 5.0), Gain(ENERGY, 3.0)], "A good market day."),
        c("Send them on", &[], "They move on without complaint.")] },
    Ev { id: "storm", title: "Ion Storm", text: "A storm front is crossing the system. The collectors could run hot.", trig: Trig::Survey, default: 0, choices: &[
        c("Shield the collectors", &[], "Everything is fine, and a little dull."),
        c("Harvest the storm", &[Gain(ENERGY, 12.0), Gain(MINERALS, -4.0)], "A surge of power, a few burned-out relays.")] },
    Ev { id: "archive", title: "Archive Fragment", text: "Your new tech lets the scholars read a damaged archive they have carried for years.", trig: Trig::Techs(3), default: 1, choices: &[
        chain("Decode it", &[Gain(RESEARCH, 20.0)], "archive_echo", 8.0, "The first pages are in. There is more beneath."),
        c("Sell copies", &[Gain(INFLUENCE, 10.0)], "Collectors paid well.")] },
    Ev { id: "archive_echo", title: "Echoes in the Archive", text: "The decoded archive describes a method nobody understands yet, and a warning not to use it.", trig: Trig::Chain, default: 1, choices: &[
        c("Follow the method", &[Gain(RESEARCH, 25.0)], "It worked. Nobody can say why."),
        c("Seal the archive", &[Gain(UNITY, 10.0)], "The scholars grumble, the rest are relieved.")] },
    Ev { id: "morale", title: "Morale Surge", text: "Days of steady work in a row have the crews restless in a good way.", trig: Trig::Streak(3), default: 2, choices: &[
        c("Hold a festival", &[Gain(UNITY, 12.0), Gain(ENERGY, -8.0)], "Lanterns on every deck."),
        c("Run extra shifts", &[Gain(ALLOYS, 8.0)], "The foundries ran all night."),
        c("Let them rest", &[Gain(INFLUENCE, 4.0)], "A quiet day, well spent.")] },
    Ev { id: "dockyard", title: "Dockyard Commission", text: "A cleared stage leaves the yards idle and proud.", trig: Trig::Stages(1), default: 1, choices: &[
        c("Parade the fleet", &[Gain(UNITY, 10.0), Gain(INFLUENCE, 3.0)], "Crowds on every ring."),
        c("Refit the yards", &[Gain(ALLOYS, 10.0)], "New berths, leaner cranes.")] },
    Ev { id: "envoys", title: "Envoys from a Rival Cluster", text: "A sleek ship hails you and asks to speak.", trig: Trig::Techs(6), default: 0, choices: &[
        c("Receive them", &[Gain(INFLUENCE, 10.0)], "A courteous, wary evening."),
        c("Decline politely", &[Gain(UNITY, 5.0)], "They leave the way they came.")] },
];
pub fn event(id: &str) -> Option<&'static Ev> { EVENTS.iter().find(|e| e.id == id) }

/// "+8 Alloys, -5 Energy" (flags and empty effects show nothing).
pub fn effects_text(ch: &Choice) -> String {
    ch.effects.iter().filter_map(|f| match f { Gain(r, a) => Some(format!("{}{:.0} {}", if *a < 0.0 { "-" } else { "+" }, a.abs(), NAMES[*r])), Flag(_) => None }).collect::<Vec<_>>().join(", ")
}

/// An event waiting for an answer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Open { pub id: String, pub at: f64 }

impl Empire {
    /// Milliseconds before the event picks its default choice.
    pub fn left_ms(o: &Open, now: f64) -> f64 { (AUTO_MS - (now - o.at)).max(0.0) }

    pub(super) fn open_event(&mut self, id: &str, now: f64) {
        let Some(ev) = event(id) else { return };
        self.seen.push(id.to_string());
        self.open.push(Open { id: id.to_string(), at: now });
        self.note(now, MSG, 0.0, format!("Event: {}", ev.title));
    }

    /// Answers an open event with choice `choice`: applies its effects, queues a follow-up, writes comms lines. False when it isn't open.
    pub fn resolve(&mut self, id: &str, choice: usize, now: f64) -> bool {
        let Some(i) = self.open.iter().position(|o| o.id == id) else { return false };
        let Some(ev) = event(id) else { self.open.remove(i); return true };
        let Some(ch) = ev.choices.get(choice) else { return false };
        self.open.remove(i);
        for f in ch.effects {
            match f {
                Gain(res, a) => {
                    let a = if *a < 0.0 { -self.stock[*res].min(-*a) } else { *a };
                    if a != 0.0 { self.stock[*res] += a; self.note(now, *res, a, ev.title.to_string()); }
                }
                Flag(s) => if !self.flags.iter().any(|x| x == s) { self.flags.push(s.to_string()); },
            }
        }
        if let Some((next, hours)) = ch.next { self.queued.push((next.to_string(), now + hours * HOUR)); }
        self.note(now, MSG, 0.0, format!("{}: {}", ev.title, ch.result));
        true
    }

    /// Opens chained, milestone and survey events, and answers the ones left alone for `AUTO_MS`. True when something changed (worth saving).
    pub fn event_step(&mut self, now: f64) -> bool {
        let mut changed = false;
        let before = self.open.len();
        self.open.retain(|o| event(&o.id).is_some());
        changed |= self.open.len() != before;
        // Chains that are due.
        let mut due = vec![];
        self.queued.retain(|(id, at)| if *at <= now { due.push(id.clone()); false } else { true });
        for id in due { if !self.open.iter().any(|o| o.id == id) { self.open_event(&id, now); } changed = true; }
        // Unanswered events take their default.
        let late: Vec<(String, usize)> = self.open.iter().filter(|o| now - o.at >= AUTO_MS).filter_map(|o| event(&o.id).map(|e| (o.id.clone(), e.default))).collect();
        for (id, d) in late { changed |= self.resolve(&id, d, now); }
        // Milestones.
        let reached = |t: &Trig, e: &Empire| match t { Trig::Techs(n) => e.done.len() >= *n, Trig::Streak(n) => e.streak >= *n, Trig::Stages(n) => e.stages >= *n, _ => false };
        if let Some(ev) = EVENTS.iter().find(|ev| !self.seen.iter().any(|s| s == ev.id) && reached(&ev.trig, self)) { self.open_event(ev.id, now); changed = true; }
        // Surveys.
        if self.last_survey <= 0.0 || now < self.last_survey { self.last_survey = now; changed = true; }
        else if now - self.last_survey >= SURVEY_MS && self.open.len() < MAX_OPEN {
            self.last_survey = now;
            changed = true;
            let pool: Vec<&'static str> = EVENTS.iter().filter(|e| matches!(e.trig, Trig::Survey) && !self.seen.iter().any(|s| s == e.id)).map(|e| e.id).collect();
            if !pool.is_empty() { let i = (self.rand(now) % pool.len() as u64) as usize; self.open_event(pool[i], now); }
        }
        changed
    }
}
