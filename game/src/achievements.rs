//! Achievements: derived from `Save` numbers (so they are saved for free), shown under the stats rows.
use super::*;

/// Name and whether it's earned, in display order.
pub fn list(s: &save::Save) -> Vec<(&'static str, bool)> {
    vec![
        ("First Wonder", !s.wonders.is_empty()),
        ("7-day streak", s.best_streak >= 7),
        ("10 steps in a day", s.best_steps_day >= 10),
        ("Combo of 5", s.best_combo >= 5),
        ("10k Matter", s.lifetime >= 10_000),
        ("First chat finished", s.chats_done >= 1),
        ("100 chats finished", s.chats_done >= 100),
        ("1M Matter", s.lifetime >= 1_000_000),
        ("30 days played", s.days_played >= 30),
        ("Weekly goal", s.best_steps_week >= WEEKLY_GOAL),
        ("30-day streak", s.best_streak >= 30),
        ("Big spender (1k spent)", s.spent >= 1_000),
        ("Maxed system", maxed_system(s)),
        ("Night owl (chat done 0-5h)", s.night_owl),
        ("Full house (every system live)", s.full_house),
        ("100 steps done", s.steps_done >= 100),
        ("Five-system empire", s.five_systems),
        ("Rich (10k unspent)", s.rich),
        ("100M Matter", s.lifetime >= 100_000_000),
        ("Combo of 10", s.best_combo >= 10),
        ("1000 chats finished", s.chats_done >= 1000),
        ("500 steps done", s.steps_done >= 500),
        ("1B Matter", s.lifetime >= 1_000_000_000),
        ("100-day streak", s.best_streak >= 100),
        ("100 days played", s.days_played >= 100),
        ("Big spender II (100k spent)", s.spent >= 100_000),
        ("50 steps in a day", s.best_steps_day >= 50),
        ("1000 steps done", s.steps_done >= 1000),
        ("250 chats finished", s.chats_done >= 250),
        ("10 wonders", s.wonders.len() >= 10),
        ("2000 steps done", s.steps_done >= 2000),
        ("500 chats finished", s.chats_done >= 500),
        ("5000 steps done", s.steps_done >= 5000),
        ("25 wonders", s.wonders.len() >= 25),
        ("10000 steps done", s.steps_done >= 10000),
        ("50 wonders", s.wonders.len() >= 50),
        ("100 wonders", s.wonders.len() >= 100),
        ("20000 steps done", s.steps_done >= 20000),
        ("100 steps in a day", s.best_steps_day >= 100),
        ("200 days played", s.days_played >= 200),
        ("10B Matter", s.lifetime >= 10_000_000_000),
        ("Big spender III (1M spent)", s.spent >= 1_000_000),
        ("Combo of 20", s.best_combo >= 20),
        ("300 days played", s.days_played >= 300),
        ("Combo of 30", s.best_combo >= 30),
        ("500 days played", s.days_played >= 500),
        ("5000 chats finished", s.chats_done >= 5000),
        ("100B Matter", s.lifetime >= 100_000_000_000),
        ("1T Matter", s.lifetime >= 1_000_000_000_000),
        ("Big spender IV (100M spent)", s.spent >= 100_000_000),
        ("50000 steps done", s.steps_done >= 50000),
        ("Big spender V (1B spent)", s.spent >= 1_000_000_000),
        ("10000 chats finished", s.chats_done >= 10000),
        ("20000 chats finished", s.chats_done >= 20000),
        ("Combo of 40", s.best_combo >= 40),
        ("1000 days played", s.days_played >= 1000),
        ("10T Matter", s.lifetime >= 10_000_000_000_000),
        ("Big spender VI (10B spent)", s.spent >= 10_000_000_000),
        ("Combo of 50", s.best_combo >= 50),
        ("Big spender VII (100B spent)", s.spent >= 100_000_000_000),
        ("100000 steps done", s.steps_done >= 100000),
        ("2000 days played", s.days_played >= 2000),
        ("Combo of 60", s.best_combo >= 60),
        ("20T Matter", s.lifetime >= 20_000_000_000_000),
        ("Big spender VIII (1T spent)", s.spent >= 1_000_000_000_000),
        ("3000 days played", s.days_played >= 3000),
        ("200000 steps done", s.steps_done >= 200000),
        ("50T Matter", s.lifetime >= 50_000_000_000_000),
        ("Combo of 70", s.best_combo >= 70),
        ("Combo of 80", s.best_combo >= 80),
        ("Big spender IX (10T spent)", s.spent >= 10_000_000_000_000),
        ("4000 days played", s.days_played >= 4000),
        ("100T Matter", s.lifetime >= 100_000_000_000_000),
        ("Big spender X (100T spent)", s.spent >= 100_000_000_000_000),
        ("300000 steps done", s.steps_done >= 300000),
        ("5000 days played", s.days_played >= 5000),
        ("200T Matter", s.lifetime >= 200_000_000_000_000),
        ("Combo of 90", s.best_combo >= 90),
        ("Big spender XI (200T spent)", s.spent >= 200_000_000_000_000),
        ("25000 chats finished", s.chats_done >= 25000),
        ("6000 days played", s.days_played >= 6000),
        ("7000 days played", s.days_played >= 7000),
        ("Combo of 100", s.best_combo >= 100),
        ("400000 steps done", s.steps_done >= 400000),
        ("500T Matter", s.lifetime >= 500_000_000_000_000),
        ("Big spender XII (500T spent)", s.spent >= 500_000_000_000_000),
        ("50000 chats finished", s.chats_done >= 50000),
        ("Quick draw (answered in 10s)", s.quick_draw),
        ("Patient (5 answers in one run)", s.patient),
        ("Clean sweep (3 waiting, then none)", s.clean_sweep),
    ]
}

/// Chats waiting at once before an empty list counts as a "Clean sweep".
pub const SWEEP_AT: u32 = 3;

/// Seconds a needs-you chat may wait and still earn "Quick draw".
pub const QUICK_DRAW_SECS: f32 = 10.0;

/// True when a wait of `secs` is a quick draw (finite, under the limit).
pub fn is_quick_draw(secs: f32) -> bool { secs.is_finite() && (0.0..=QUICK_DRAW_SECS).contains(&secs) }

/// Needs-you chats answered in one run that earn "Patient".
pub const PATIENT_AT: u32 = 5;

/// Unspent Matter that earns "Rich".
pub const RICH_AT: u64 = 10_000;

/// True when there are 2+ projects and every one has a live chat.
pub fn is_full_house(w: &world::World) -> bool {
    w.projects.len() >= 2 && (0..w.projects.len()).all(|i| w.chats.iter().any(|c| c.live && c.project == Some(i)))
}

/// True when `secs` since 1970 falls between 00:00 and 05:00 UTC.
pub fn is_night(secs: u64) -> bool { secs % 86_400 < 5 * 3_600 }

/// Seconds since 1970 now; 0 if the clock is before that.
pub fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

/// True when some system has every system-scope upgrade at the top level.
pub fn maxed_system(s: &save::Save) -> bool {
    s.upgrades.keys().any(|path| upgrades::of_scope(upgrades::Scope::System).all(|u| s.level(path, u.key) >= upgrades::MAX_LEVEL))
}

/// Name of an achievement earned since `prev` earned ones were known (the last one if several), else None.
pub fn fresh(prev: usize, now: &[(&'static str, bool)]) -> Option<&'static str> {
    if now.iter().filter(|a| a.1).count() > prev { now.iter().rev().find(|a| a.1).map(|a| a.0) } else { None }
}

/// Counts `n` finished steps on day `today`; a new day restarts the daily count. Updates the best day.
pub fn note_steps(s: &mut save::Save, n: u32, today: u64) {
    if n == 0 { return; }
    if s.steps_day != today { s.steps_day = today; s.steps_day_n = 0; }
    s.steps_day_n = s.steps_day_n.saturating_add(n);
    s.best_steps_day = s.best_steps_day.max(s.steps_day_n);
    let week = today / 7;
    if s.steps_week != week { s.steps_week = week; s.steps_week_n = 0; }
    s.steps_week_n = s.steps_week_n.saturating_add(n);
    s.best_steps_week = s.best_steps_week.max(s.steps_week_n);
}

/// Counts `n` finished chats toward today's total (a count from an earlier day resets).
pub fn note_chats(s: &mut save::Save, n: u32, today: u64) {
    if n == 0 { return; }
    if s.chats_day != today { s.chats_day = today; s.chats_day_n = 0; }
    s.chats_day_n = s.chats_day_n.saturating_add(n);
}

/// Counts `n` earned Matter toward day `today`; a new day restarts the daily count. Updates the best day.
pub fn note_matter(s: &mut save::Save, n: u64, today: u64) {
    if n == 0 { return; }
    if s.matter_day != today { s.matter_day = today; s.matter_day_n = 0; }
    s.matter_day_n = s.matter_day_n.saturating_add(n);
    s.best_matter_day = s.best_matter_day.max(s.matter_day_n);
}

/// Chats finished today; 0 when the stored count is from another day.
pub fn chats_today(s: &save::Save, today: u64) -> u32 { if s.chats_day == today { s.chats_day_n } else { 0 } }

/// Steps finished today; 0 when the stored count is from another day.
pub fn steps_today(s: &save::Save, today: u64) -> u32 { if s.steps_day == today { s.steps_day_n } else { 0 } }

/// Steps to finish per week for the weekly goal bar.
pub const WEEKLY_GOAL: u32 = 20;

/// `(steps done this week, goal)`; a count from an earlier week doesn't carry over.
pub fn week_progress(s: &save::Save, today: u64) -> (u32, u32) {
    (if s.steps_week == today / 7 { s.steps_week_n.min(WEEKLY_GOAL) } else { 0 }, WEEKLY_GOAL)
}

/// Steps to finish per day for the daily goal bar.
pub const DAILY_GOAL: u32 = 5;

/// `(steps done today, goal)`; a count from an earlier day doesn't carry over.
pub fn goal_progress(s: &save::Save, today: u64) -> (u32, u32) {
    (if s.steps_day == today { s.steps_day_n.min(DAILY_GOAL) } else { 0 }, DAILY_GOAL)
}

/// Whether the goal bars have room: on a small scene they sit on top of the system labels, so they are hidden.
pub fn bars_fit(w: f32, h: f32) -> bool { w >= 800.0 && h >= 560.0 }

/// Daily goal bar under the HUD: thin bar plus "n/5 steps today"; gold once reached.
pub fn draw_goal(p: &egui::Painter, at: egui::Pos2, s: &save::Save, today: u64, flash_age: f32) {
    bar(p, at, goal_progress(s, today), "today");
    let k = flash_k(flash_age);
    if k > 0.0 {
        let r = egui::Rect::from_min_size(at + egui::Vec2::new(0.0, 5.0), egui::Vec2::new(90.0, 4.0)).expand(1.0 + 4.0 * (1.0 - k));
        p.rect_filled(r, 4.0, look::alpha(egui::Color32::from_rgb(0xff, 0xe8, 0xa8), 0.55 * k));
    }
    bar(p, at + egui::Vec2::new(0.0, 13.0), week_progress(s, today), "this week");
}

/// Seconds the gold flash lasts after the daily goal is reached.
pub const FLASH_SECS: f32 = 1.5;

/// Flash strength 0..1 for a flash that started `age` seconds ago (0 before it starts or after it ends).
pub fn flash_k(age: f32) -> f32 { if (0.0..FLASH_SECS).contains(&age) { 1.0 - age / FLASH_SECS } else { 0.0 } }

/// Hover text for a goal bar: steps left and the current day streak. `week` picks the weekly bar.
pub fn goal_tip(s: &save::Save, today: u64, week: bool) -> String {
    let (n, goal) = if week { week_progress(s, today) } else { goal_progress(s, today) };
    let span = if week { "this week" } else { "today" };
    let left = if n >= goal { format!("Goal reached {span}: {n}/{goal} steps done.") } else { format!("{} more step{} to finish {span} ({n}/{goal}).", goal - n, if goal - n == 1 { "" } else { "s" }) };
    let st = streak::shown(s.last_day, s.streak, today);
    let st = if st > 0 { format!("Day streak: {st} (any Matter earned keeps it going).") } else { "No day streak yet: earn Matter today to start one.".to_string() };
    let best = if s.best_streak > streak::shown(s.last_day, s.streak, today) && s.best_streak > 1 { format!("\nBest streak: {} days.", s.best_streak) } else { String::new() };
    let days = if week { format!("\n{}", week_days_left_text(today)) } else { String::new() };
    format!("{left}{days}\n{st}{best}")
}

/// Days left in the goal week counting today (1..=7); weeks are UTC day / 7, as in `week_progress`.
pub fn week_days_left(today: u64) -> u64 { 7 - today % 7 }

/// "N days left in the week." / "Last day of the week."
pub fn week_days_left_text(today: u64) -> String {
    match week_days_left(today) { 1 => "Last day of the week.".to_string(), n => format!("{n} days left in the week (today included).") }
}

/// Hover areas of the two goal bars drawn by `draw_goal` at `at`: (today, week).
pub fn goal_rects(at: egui::Pos2) -> (egui::Rect, egui::Rect) {
    let r = egui::Rect::from_min_size(at, egui::Vec2::new(215.0, 13.0));
    (r, r.translate(egui::Vec2::new(0.0, 13.0)))
}

/// Bar colour: gold once `n` reaches `goal`, blue before.
pub fn bar_color(n: u32, goal: u32) -> egui::Color32 {
    if n >= goal { egui::Color32::from_rgb(0xff, 0xd7, 0x7a) } else { egui::Color32::from_rgb(0x7a, 0xc0, 0xff) }
}

fn bar(p: &egui::Painter, at: egui::Pos2, (n, goal): (u32, u32), label: &str) {
    let col = bar_color(n, goal);
    let bar = egui::Rect::from_min_size(at + egui::Vec2::new(0.0, 5.0), egui::Vec2::new(90.0, 4.0));
    p.rect_filled(bar, 2.0, look::alpha(col, 0.2));
    p.rect_filled(egui::Rect::from_min_size(bar.min, egui::Vec2::new(bar.width() * n as f32 / goal.max(1) as f32, 4.0)), 2.0, col);
    if n >= goal {
        let c = at + egui::Vec2::new(-8.0, 7.0);
        let st = egui::Stroke::new(1.6, col);
        p.line_segment([c + egui::Vec2::new(-3.0, 0.0), c + egui::Vec2::new(-1.0, 2.5)], st);
        p.line_segment([c + egui::Vec2::new(-1.0, 2.5), c + egui::Vec2::new(3.0, -2.5)], st);
    }
    crate::text(p, at + egui::Vec2::new(98.0, 7.0), egui::Align2::LEFT_CENTER, &format!("{n}/{goal} steps {label}"), look::semibold(10.5), look::alpha(col, 0.9));
}

#[cfg(test)]
#[path = "achievements_tests.rs"]
mod tests;
