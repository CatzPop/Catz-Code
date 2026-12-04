// No-token balance check: a fake work day of events played into an `Empire` with a bot that answers whatever becomes possible.
// "Check-in reason" = the moment something new can be done (event opened, tech finished, something affordable); the bot then spends.
use super::*;
use super::{endgame::MEGAS, expand::*, policy::*};

const MIN: f64 = 60_000.0;
const START: f64 = 1.8e12;
const DAY_NUM: i64 = 20_000;

/// What could be done right now, as a count of distinct options (outposts, buildings, ships, edicts, traditions, open events).
fn options(e: &Empire, proj: &[&str]) -> usize {
    let mut n = e.open.len() + e.fields.iter().filter(|f| f.chosen.is_none() && !f.offers.is_empty()).count();
    if (0..WILDS).any(|k| e.claim_ok(k)) && e.stock[INFLUENCE] >= outpost_cost(e.outposts.len()) { n += 1; }
    for p in proj { for (i, pl) in planets_of(p).iter().enumerate() {
        if e.built(p, i).len() < pl.slots && BUILDINGS.iter().any(|b| b.cost.iter().all(|&(r, a)| e.stock[r] >= a)) { n += 1; }
    } }
    if MEGAS.iter().any(|m| e.mega_block(m.id, true).is_none()) { n += 1; }
    if e.megas.len() == 2 && e.stock[ALLOYS] >= fleet::SHIP_COST { n += 1; }
    if e.edicts.len() < MAX_EDICTS && EDICTS.iter().any(|d| d.id != "focus" && e.stock[INFLUENCE] >= d.cost.max(if (0..WILDS).any(|k| e.claim_ok(k)) { 60.0 } else { 0.0 }) && !e.edicts.iter().any(|a| a.id == d.id)) { n += 1; }
    if TRADS.iter().any(|t| e.can_adopt(t.id)) { n += 1; }
    n
}

/// Spends like a player who checks in: answers events, then buys what it can (cheap first).
fn spend(e: &mut Empire, proj: &[&str], now: f64) {
    for o in e.open.clone() { e.resolve(&o.id, 0, now); }
    for f in 0..3 { if let Some(id) = e.fields[f].offers.first().cloned() { e.pick(f, &id); } }
    for _ in 0..40 {
        if let Some(t) = TRADS.iter().filter(|t| e.can_adopt(t.id)).min_by(|a, b| a.cost.total_cmp(&b.cost)) { e.adopt(t.id); continue; }
        if let Some(k) = (0..WILDS).find(|&k| e.claim_ok(k)) { if e.claim(k, now) { continue; } }
        let mut bought = false;
        'b: for p in proj { for (i, pl) in planets_of(p).iter().enumerate() {
            if e.built(p, i).len() >= pl.slots { continue; }
            for b in [0usize, 1, 2] { if e.build(p, i, b, now) { bought = true; break 'b; } }
        } }
        if bought { continue; }
        if let Some(d) = EDICTS.iter().find(|d| d.id != "focus" && (e.stock[INFLUENCE] >= 60.0 || (0..WILDS).all(|k| !e.claim_ok(k))) && !e.edicts.iter().any(|a| a.id == d.id)) { if e.enact(d.id, "", now) { continue; } }
        if MEGAS.iter().any(|m| e.start_mega(m.id, proj[0], now)) { continue; }
        if e.megas.len() == 2 && e.build_ships(1, now) { continue; } // Alloys are saved for the megastructures first
        break;
    }
}

/// One work day (8 h, 3 chats) -> minutes of each check-in reason. `days` days with 16 h away between them.
fn run_day(e: &mut Empire, day: i64, start: f64, proj: &[&str]) -> Vec<f64> {
    let chats = ["Alpha", "Beta", "Gamma"];
    let mut reasons = vec![];
    let mut ready = options(e, proj) > 0;
    let done0 = e.done.len();
    let mut seen_done = done0;
    for m in 0..480u32 {
        let now = start + m as f64 * MIN;
        let c = chats[(m as usize / 7) % 3].to_string();
        let mut evs = vec![];
        if m % 3 == 0 { evs.push(Event::ToolRun { chat: c.clone(), tool: Tool::Edit }); }
        if m % 2 == 0 { evs.push(Event::ToolRun { chat: c.clone(), tool: Tool::Read }); }
        if m % 23 == 0 { evs.push(Event::ToolRun { chat: c.clone(), tool: Tool::Web }); }
        if m % 17 == 0 { evs.push(Event::ToolRun { chat: c.clone(), tool: Tool::Subagent }); }
        if m % 4 == 0 { evs.push(Event::ToolRun { chat: c.clone(), tool: Tool::Shell }); }
        if m % 12 == 5 { evs.push(Event::ChatFinished { chat: c.clone() }); }
        if m % 25 == 10 { evs.push(Event::Answered { chat: c.clone(), secs: 20.0 }); }
        if m % 90 == 60 { evs.push(Event::StepDone { title: format!("{m}") }); }
        if m == 300 { evs.push(Event::StageCleared { stage: "S".into(), clean: true }); }
        for ev in &evs { e.apply(ev, now, day, false); }
        e.tick(now);
        e.tech_step(now);
        e.event_step(now);
        let tech_done = e.done.len() > seen_done;
        seen_done = e.done.len();
        let has = options(e, proj) > 0;
        if (has && !ready) || tech_done { reasons.push(m as f64); spend(e, proj, now); }
        ready = options(e, proj) > 0;
    }
    reasons
}

fn gaps(r: &[f64]) -> Vec<f64> { r.windows(2).map(|w| w[1] - w[0]).collect() }

#[test]
fn a_work_day_gives_a_check_in_reason_every_10_to_30_minutes() {
    let proj = ["D:/p/one", "D:/p/two", "D:/p/three", "D:/p/four", "D:/p/five"];
    let mut e = Empire::default();
    e.tick(START);
    e.seed_at(START);
    e.set_civic("hive");
    let mut all = vec![];
    for d in 0..3i64 {
        let t0 = START + d as f64 * 24.0 * 60.0 * MIN + 9.0 * 60.0 * MIN;
        e.tick(t0 - 1.0); // the night away
        let r = run_day(&mut e, DAY_NUM + d, t0, &proj);
        let g = gaps(&r);
        let avg = 480.0 / r.len().max(1) as f64;
        eprintln!("builds {} outposts {} ships {} trads {} done {} slots {}", e.builds.len(), e.outposts.len(), e.ships_at(fleet::HOME), e.traditions.len(), e.done.len(), proj.iter().map(|p| planets_of(p).iter().map(|x| x.slots).sum::<usize>()).sum::<usize>());
        eprintln!("day {d}: {} reasons, avg every {avg:.0} min, longest gap {:.0} min, first at {:?}, stock {:?}", r.len(), g.iter().cloned().fold(0.0, f64::max), r.first(), e.stock.map(|s| s.round()));
        all.push((r, avg, g));
    }
    // Five projects (30 building slots): every day averages a reason every 10-30 min and never goes dry for long.
    for (r, avg, g) in &all {
        assert!(*avg >= 10.0 && *avg <= 30.0, "avg gap {avg} ({} reasons)", r.len());
        assert!(g.iter().cloned().fold(0.0, f64::max) <= 90.0, "longest gap {g:?}");
    }
}
