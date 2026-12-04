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
        ("20000 steps done", s.steps_done >= 20000),
        ("100 steps in a day", s.best_steps_day >= 100),
        ("200 days played", s.days_played >= 200),
        ("10B Matter", s.lifetime >= 10_000_000_000),
        ("Big spender III (1M spent)", s.spent >= 1_000_000),
        ("Combo of 20", s.best_combo >= 20),
        ("300 days played", s.days_played >= 300),
        ("Combo of 30", s.best_combo >= 30),
        ("5000 chats finished", s.chats_done >= 5000),
        ("100B Matter", s.lifetime >= 100_000_000_000),
        ("Big spender IV (100M spent)", s.spent >= 100_000_000),
    ]
}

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

/// Daily goal bar under the HUD: thin bar plus "n/5 steps today"; gold once reached.
pub fn draw_goal(p: &egui::Painter, at: egui::Pos2, s: &save::Save, today: u64) {
    bar(p, at, goal_progress(s, today), "today");
    bar(p, at + egui::Vec2::new(0.0, 13.0), week_progress(s, today), "this week");
}

fn bar(p: &egui::Painter, at: egui::Pos2, (n, goal): (u32, u32), label: &str) {
    let col = if n >= goal { egui::Color32::from_rgb(0xff, 0xd7, 0x7a) } else { egui::Color32::from_rgb(0x7a, 0xc0, 0xff) };
    let bar = egui::Rect::from_min_size(at + egui::Vec2::new(0.0, 5.0), egui::Vec2::new(90.0, 4.0));
    p.rect_filled(bar, 2.0, look::alpha(col, 0.2));
    p.rect_filled(egui::Rect::from_min_size(bar.min, egui::Vec2::new(bar.width() * n as f32 / goal.max(1) as f32, 4.0)), 2.0, col);
    crate::text(p, at + egui::Vec2::new(98.0, 7.0), egui::Align2::LEFT_CENTER, &format!("{n}/{goal} steps {label}"), look::semibold(10.5), look::alpha(col, 0.9));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_reports_new_earned() {
        let mut s = save::Save::default();
        let n = list(&s).iter().filter(|a| a.1).count();
        assert_eq!(fresh(n, &list(&s)), None);
        s.best_combo = 5;
        assert_eq!(fresh(n, &list(&s)), Some("Combo of 5"));
        assert_eq!(fresh(n + 1, &list(&s)), None);
    }

    #[test]
    fn list_names_unique_and_fresh_save_earns_none() {
        let l = list(&save::Save::default());
        let mut names: Vec<&str> = l.iter().map(|a| a.0).collect();
        assert!(names.iter().all(|n| !n.is_empty()));
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), l.len(), "duplicate achievement name");
        assert!(l.iter().all(|a| !a.1), "a fresh save must earn nothing");
    }

    #[test]
    fn night_window_and_note_steps_zero() {
        assert!(is_night(0) && is_night(5 * 3_600 - 1) && !is_night(5 * 3_600) && is_night(86_400 + 60));
        let mut s = save::Save::default();
        note_steps(&mut s, 0, 100);
        assert_eq!((s.steps_day, s.steps_day_n, s.best_steps_day), (0, 0, 0));
    }

    #[test]
    fn goal_progress_caps_and_resets() {
        let mut s = save::Save::default();
        note_steps(&mut s, 7, 100);
        assert_eq!(goal_progress(&s, 100), (5, 5));
        assert_eq!(goal_progress(&s, 101), (0, 5));
    }

    #[test]
    fn week_goal_accumulates_and_resets() {
        let mut s = save::Save::default();
        note_steps(&mut s, 12, 700);
        note_steps(&mut s, 12, 704);
        assert_eq!(week_progress(&s, 705), (20, 20));
        assert!(list(&s)[9].1);
        assert_eq!(week_progress(&s, 707), (0, 20));
        note_steps(&mut s, 3, 707);
        assert_eq!((s.steps_week_n, s.best_steps_week), (3, 24));
    }

    #[test]
    fn steps_count_per_day() {
        let mut s = save::Save::default();
        note_steps(&mut s, 6, 100);
        note_steps(&mut s, 5, 100);
        assert_eq!(s.best_steps_day, 11);
        note_steps(&mut s, 2, 101);
        assert_eq!((s.steps_day_n, s.best_steps_day), (2, 11));
        assert!(list(&s)[2].1);
    }

    #[test]
    fn new_achievements_follow_save() {
        let mut s = save::Save { chats_done: 1, ..Default::default() };
        let l = list(&s);
        assert!(l[5].1 && !l[6].1 && !l[7].1 && !l[8].1);
        s.chats_done = 100; s.lifetime = 1_000_000; s.days_played = 30;
        assert!(list(&s)[5..9].iter().all(|a| a.1));
    }

    #[test]
    fn streak_achievements_split_at_7_and_30() {
        let mut s = save::Save { best_streak: 29, ..Default::default() };
        let l = list(&s);
        assert!(l[1].1 && !l[10].1);
        s.best_streak = 30;
        assert!(list(&s)[10].1);
    }

    #[test]
    fn big_spender_at_1000_spent() {
        let mut s = save::Save { spent: 999, ..Default::default() };
        assert!(!list(&s)[11].1);
        s.spent = 1_000;
        assert!(list(&s)[11].1);
    }

    #[test]
    fn maxed_system_needs_all_four_at_max() {
        let mut s = save::Save::default();
        assert!(!list(&s)[12].1);
        for k in ["beacon", "observatory", "shipyard"] { s.set_level("p", k, upgrades::MAX_LEVEL); }
        s.set_level("p", "relay", upgrades::MAX_LEVEL - 1);
        assert!(!maxed_system(&s));
        s.set_level("p", "relay", upgrades::MAX_LEVEL);
        assert!(list(&s)[12].1);
    }

    #[test]
    fn night_hours_are_midnight_to_five_utc() {
        assert!(is_night(0) && is_night(4 * 3_600 + 3_599) && is_night(86_400 * 7 + 60));
        assert!(!is_night(5 * 3_600) && !is_night(86_399));
        assert!(!list(&save::Save::default())[13].1);
        assert!(list(&save::Save { night_owl: true, ..Default::default() })[13].1);
    }

    #[test]
    fn full_house_needs_a_live_chat_per_project() {
        let mut w = world::World::default();
        assert!(!is_full_house(&w));
        w.projects = vec![Default::default(), Default::default()];
        w.chats = vec![world::Chat { project: Some(0), live: true, ..Default::default() }];
        assert!(!is_full_house(&w));
        w.chats.push(world::Chat { project: Some(1), live: false, ..Default::default() });
        assert!(!is_full_house(&w));
        w.chats[1].live = true;
        assert!(is_full_house(&w));
        assert!(list(&save::Save { full_house: true, ..Default::default() })[14].1);
    }

    #[test]
    fn five_systems_flag_lists() {
        assert!(!list(&save::Save::default())[16].1);
        assert!(list(&save::Save { five_systems: true, ..Default::default() })[16].1);
    }

    #[test]
    fn rich_flag_lists() {
        assert!(!list(&save::Save::default())[17].1);
        assert!(list(&save::Save { rich: true, ..Default::default() })[17].1);
    }

    #[test]
    fn hundred_million_matter() {
        assert!(!list(&save::Save { lifetime: 99_999_999, ..Default::default() })[18].1);
        assert!(list(&save::Save { lifetime: 100_000_000, ..Default::default() })[18].1);
    }

    #[test]
    fn combo_of_ten() {
        assert!(!list(&save::Save { best_combo: 9, ..Default::default() })[19].1);
        assert!(list(&save::Save { best_combo: 10, ..Default::default() })[19].1);
    }

    #[test]
    fn thousand_chats() {
        assert!(!list(&save::Save { chats_done: 999, ..Default::default() })[20].1);
        assert!(list(&save::Save { chats_done: 1000, ..Default::default() })[20].1);
    }

    #[test]
    fn five_hundred_steps() {
        assert!(!list(&save::Save { steps_done: 499, ..Default::default() })[21].1);
        assert!(list(&save::Save { steps_done: 500, ..Default::default() })[21].1);
    }

    #[test]
    fn one_billion_matter() {
        assert!(!list(&save::Save { lifetime: 999_999_999, ..Default::default() })[22].1);
        assert!(list(&save::Save { lifetime: 1_000_000_000, ..Default::default() })[22].1);
    }

    #[test]
    fn hundred_day_streak() {
        assert!(!list(&save::Save { best_streak: 99, ..Default::default() })[23].1);
        assert!(list(&save::Save { best_streak: 100, ..Default::default() })[23].1);
    }

    #[test]
    fn hundred_days_played() {
        assert!(!list(&save::Save { days_played: 99, ..Default::default() })[24].1);
        assert!(list(&save::Save { days_played: 100, ..Default::default() })[24].1);
    }

    #[test]
    fn big_spender_two_at_100k() {
        assert!(!list(&save::Save { spent: 99_999, ..Default::default() })[25].1);
        assert!(list(&save::Save { spent: 100_000, ..Default::default() })[25].1);
    }

    #[test]
    fn fifty_steps_in_a_day() {
        assert!(!list(&save::Save { best_steps_day: 49, ..Default::default() })[26].1);
        assert!(list(&save::Save { best_steps_day: 50, ..Default::default() })[26].1);
    }

    #[test]
    fn thousand_steps() {
        assert!(!list(&save::Save { steps_done: 999, ..Default::default() })[27].1);
        assert!(list(&save::Save { steps_done: 1000, ..Default::default() })[27].1);
    }

    #[test]
    fn chats_250() {
        assert!(!list(&save::Save { chats_done: 249, ..Default::default() })[28].1);
        assert!(list(&save::Save { chats_done: 250, ..Default::default() })[28].1);
    }

    #[test]
    fn wonders_10() {
        let mut s = save::Save::default();
        for i in 0..9 { s.wonders.insert(format!("p{i}")); }
        assert!(!list(&s)[29].1);
        s.wonders.insert("p9".into());
        assert!(list(&s)[29].1);
    }

    #[test]
    fn steps_10000() {
        let has = |n: u64| list(&save::Save { steps_done: n, ..Default::default() }).iter().any(|a| a.0 == "10000 steps done" && a.1);
        assert!(!has(9999));
        assert!(has(10000));
    }

    #[test]
    fn steps_day_100() {
        let has = |n: u32| list(&save::Save { best_steps_day: n, ..Default::default() }).iter().any(|a| a.0 == "100 steps in a day" && a.1);
        assert!(!has(99));
        assert!(has(100));
    }

    #[test]
    fn steps_20000() {
        let has = |n: u64| list(&save::Save { steps_done: n, ..Default::default() }).iter().any(|a| a.0 == "20000 steps done" && a.1);
        assert!(!has(19999));
        assert!(has(20000));
    }

    #[test]
    fn combo_of_20() {
        let has = |n: u32| list(&save::Save { best_combo: n, ..Default::default() }).iter().any(|a| a.0 == "Combo of 20" && a.1);
        assert!(!has(19));
        assert!(has(20));
    }

    #[test]
    fn combo_of_30() {
        let has = |n: u32| list(&save::Save { best_combo: n, ..Default::default() }).iter().any(|a| a.0 == "Combo of 30" && a.1);
        assert!(!has(29));
        assert!(has(30));
    }

    #[test]
    fn big_spender_iii_1m() {
        let has = |n: u64| list(&save::Save { spent: n, ..Default::default() }).iter().any(|a| a.0 == "Big spender III (1M spent)" && a.1);
        assert!(!has(999_999));
        assert!(has(1_000_000));
    }

    #[test]
    fn lifetime_10b() {
        let has = |n: u64| list(&save::Save { lifetime: n, ..Default::default() }).iter().any(|a| a.0 == "10B Matter" && a.1);
        assert!(!has(9_999_999_999));
        assert!(has(10_000_000_000));
    }

    #[test]
    fn days_played_200() {
        let has = |n: u32| list(&save::Save { days_played: n, ..Default::default() }).iter().any(|a| a.0 == "200 days played" && a.1);
        assert!(!has(199));
        assert!(has(200));
    }

    #[test]
    fn chats_5000() {
        let has = |n: u64| list(&save::Save { chats_done: n, ..Default::default() }).iter().any(|a| a.0 == "5000 chats finished" && a.1);
        assert!(!has(4999));
        assert!(has(5000));
    }

    #[test]
    fn days_played_300() {
        let has = |n: u32| list(&save::Save { days_played: n, ..Default::default() }).iter().any(|a| a.0 == "300 days played" && a.1);
        assert!(!has(299));
        assert!(has(300));
    }

    #[test]
    fn wonders_50() {
        let has = |s: &save::Save| list(s).iter().any(|a| a.0 == "50 wonders" && a.1);
        let mut s = save::Save::default();
        for i in 0..49 { s.wonders.insert(format!("p{i}")); }
        assert!(!has(&s));
        s.wonders.insert("p49".into());
        assert!(has(&s));
    }

    #[test]
    fn wonders_25() {
        let has = |s: &save::Save| list(s).iter().any(|a| a.0 == "25 wonders" && a.1);
        let mut s = save::Save::default();
        for i in 0..24 { s.wonders.insert(format!("p{i}")); }
        assert!(!has(&s));
        s.wonders.insert("p24".into());
        assert!(has(&s));
    }

    #[test]
    fn steps_2000() {
        assert!(!list(&save::Save { steps_done: 1999, ..Default::default() })[30].1);
        assert!(list(&save::Save { steps_done: 2000, ..Default::default() })[30].1);
    }

    #[test]
    fn hundred_billion_matter() {
        let has = |n: u64| list(&save::Save { lifetime: n, ..Default::default() }).iter().any(|a| a.0 == "100B Matter" && a.1);
        assert!(!has(99_999_999_999));
        assert!(has(100_000_000_000));
    }

    #[test]
    fn big_spender_iv() {
        let has = |n: u64| list(&save::Save { spent: n, ..Default::default() }).iter().any(|a| a.0 == "Big spender IV (100M spent)" && a.1);
        assert!(!has(99_999_999));
        assert!(has(100_000_000));
    }

    #[test]
    fn chats_500() {
        assert!(!list(&save::Save { chats_done: 499, ..Default::default() })[31].1);
        assert!(list(&save::Save { chats_done: 500, ..Default::default() })[31].1);
    }

    #[test]
    fn steps_5000() {
        assert!(!list(&save::Save { steps_done: 4999, ..Default::default() })[32].1);
        assert!(list(&save::Save { steps_done: 5000, ..Default::default() })[32].1);
    }

    #[test]
    fn fresh_ignores_stale_counts_and_empty_lists() {
        assert_eq!(fresh(0, &[]), None);
        assert_eq!(fresh(99, &list(&save::Save::default())), None);
        let s = save::Save { best_combo: 5, ..Default::default() };
        assert_eq!(fresh(99, &list(&s)), None, "a count above the earned total reports nothing");
    }

    #[test]
    fn list_length_is_stable_across_saves() {
        let a = list(&save::Save::default()).len();
        let b = list(&save::Save { steps_done: 5000, best_combo: 50, ..Default::default() }).len();
        assert_eq!(a, b);
    }

    #[test]
    fn list_follows_save() {
        let mut s = save::Save::default();
        assert!(list(&s).iter().all(|a| !a.1));
        s.best_streak = 7;
        s.wonders.insert("p".into());
        let l = list(&s);
        assert!(l[0].1 && l[1].1 && !l[4].1);
    }
}
