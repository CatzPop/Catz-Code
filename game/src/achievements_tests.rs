use super::*;

#[test]
fn chats_and_steps_today_reset_on_a_new_day() {
    let mut s = save::Save::default();
    note_chats(&mut s, 2, 100);
    note_chats(&mut s, 1, 100);
    note_chats(&mut s, 0, 100);
    assert_eq!(chats_today(&s, 100), 3);
    assert_eq!(chats_today(&s, 101), 0);
    note_chats(&mut s, 1, 101);
    assert_eq!(chats_today(&s, 101), 1);
    note_steps(&mut s, 4, 101);
    assert_eq!((steps_today(&s, 101), steps_today(&s, 102)), (4, 0));
}

#[test]
fn goal_tip_says_steps_left_and_streak() {
    let mut s = save::Save { steps_day: 100, steps_day_n: 4, last_day: 100, streak: 3, ..Default::default() };
    let t = goal_tip(&s, 100, false);
    assert!(t.contains("1 more step to finish today (4/5)") && t.contains("Day streak: 3"), "{t}");
    s.steps_day_n = 5;
    assert!(goal_tip(&s, 100, false).contains("Goal reached today"));
    let w = goal_tip(&s, 105, true);
    assert!(w.contains("more steps to finish this week") && w.contains("No day streak"), "{w}");
}

#[test]
fn week_days_left_counts_today_and_tip_names_it() {
    assert_eq!(week_days_left(700), 7);
    assert_eq!(week_days_left(706), 1);
    assert_eq!(week_days_left(707), 7);
    let s = save::Save::default();
    assert!(goal_tip(&s, 703, true).contains("4 days left in the week"));
    assert!(goal_tip(&s, 706, true).contains("Last day of the week."));
    assert!(!goal_tip(&s, 703, false).contains("in the week"));
}

#[test]
fn goal_tip_shows_best_streak_only_when_it_beats_current() {
    let mut s = save::Save { last_day: 100, streak: 3, best_streak: 3, ..Default::default() };
    assert!(!goal_tip(&s, 100, false).contains("Best streak"));
    s.best_streak = 9;
    assert!(goal_tip(&s, 100, false).contains("Best streak: 9 days."));
    assert!(goal_tip(&s, 200, false).contains("Best streak: 9 days."), "lapsed streak still shows best");
}

fn earned(s: &save::Save, name: &str) -> bool {
    let l = list(s);
    assert!(l.iter().any(|a| a.0 == name), "no achievement named {name}");
    l.iter().any(|a| a.0 == name && a.1)
}

/// Every number-threshold achievement: name, the Save field setter, and its threshold. One below must not earn, the threshold must.
#[test]
fn numeric_thresholds_split_exactly() {
    type Set = fn(&mut save::Save, u64);
    let cases: &[(&str, Set, u64)] = &[
        ("7-day streak", |s, n| s.best_streak = n as _, 7),
        ("30-day streak", |s, n| s.best_streak = n as _, 30),
        ("100-day streak", |s, n| s.best_streak = n as _, 100),
        ("10 steps in a day", |s, n| s.best_steps_day = n as _, 10),
        ("50 steps in a day", |s, n| s.best_steps_day = n as _, 50),
        ("100 steps in a day", |s, n| s.best_steps_day = n as _, 100),
        ("Combo of 5", |s, n| s.best_combo = n as _, 5),
        ("Combo of 10", |s, n| s.best_combo = n as _, 10),
        ("Combo of 20", |s, n| s.best_combo = n as _, 20),
        ("Combo of 30", |s, n| s.best_combo = n as _, 30),
        ("Combo of 40", |s, n| s.best_combo = n as _, 40),
        ("Combo of 50", |s, n| s.best_combo = n as _, 50),
        ("Combo of 60", |s, n| s.best_combo = n as _, 60),
        ("Combo of 70", |s, n| s.best_combo = n as _, 70),
        ("Combo of 80", |s, n| s.best_combo = n as _, 80),
        ("Combo of 90", |s, n| s.best_combo = n as _, 90),
        ("Combo of 100", |s, n| s.best_combo = n as _, 100),
        ("10k Matter", |s, n| s.lifetime = n, 10_000),
        ("1M Matter", |s, n| s.lifetime = n, 1_000_000),
        ("100M Matter", |s, n| s.lifetime = n, 100_000_000),
        ("1B Matter", |s, n| s.lifetime = n, 1_000_000_000),
        ("10B Matter", |s, n| s.lifetime = n, 10_000_000_000),
        ("100B Matter", |s, n| s.lifetime = n, 100_000_000_000),
        ("1T Matter", |s, n| s.lifetime = n, 1_000_000_000_000),
        ("10T Matter", |s, n| s.lifetime = n, 10_000_000_000_000),
        ("20T Matter", |s, n| s.lifetime = n, 20_000_000_000_000),
        ("50T Matter", |s, n| s.lifetime = n, 50_000_000_000_000),
        ("100T Matter", |s, n| s.lifetime = n, 100_000_000_000_000),
        ("200T Matter", |s, n| s.lifetime = n, 200_000_000_000_000),
        ("500T Matter", |s, n| s.lifetime = n, 500_000_000_000_000),
        ("First chat finished", |s, n| s.chats_done = n as _, 1),
        ("100 chats finished", |s, n| s.chats_done = n as _, 100),
        ("250 chats finished", |s, n| s.chats_done = n as _, 250),
        ("500 chats finished", |s, n| s.chats_done = n as _, 500),
        ("1000 chats finished", |s, n| s.chats_done = n as _, 1000),
        ("5000 chats finished", |s, n| s.chats_done = n as _, 5000),
        ("10000 chats finished", |s, n| s.chats_done = n as _, 10000),
        ("20000 chats finished", |s, n| s.chats_done = n as _, 20000),
        ("25000 chats finished", |s, n| s.chats_done = n as _, 25000),
        ("30 days played", |s, n| s.days_played = n as _, 30),
        ("100 days played", |s, n| s.days_played = n as _, 100),
        ("200 days played", |s, n| s.days_played = n as _, 200),
        ("300 days played", |s, n| s.days_played = n as _, 300),
        ("500 days played", |s, n| s.days_played = n as _, 500),
        ("1000 days played", |s, n| s.days_played = n as _, 1000),
        ("2000 days played", |s, n| s.days_played = n as _, 2000),
        ("3000 days played", |s, n| s.days_played = n as _, 3000),
        ("4000 days played", |s, n| s.days_played = n as _, 4000),
        ("5000 days played", |s, n| s.days_played = n as _, 5000),
        ("6000 days played", |s, n| s.days_played = n as _, 6000),
        ("7000 days played", |s, n| s.days_played = n as _, 7000),
        ("Big spender (1k spent)", |s, n| s.spent = n, 1_000),
        ("Big spender II (100k spent)", |s, n| s.spent = n, 100_000),
        ("Big spender III (1M spent)", |s, n| s.spent = n, 1_000_000),
        ("Big spender IV (100M spent)", |s, n| s.spent = n, 100_000_000),
        ("Big spender V (1B spent)", |s, n| s.spent = n, 1_000_000_000),
        ("Big spender VI (10B spent)", |s, n| s.spent = n, 10_000_000_000),
        ("Big spender VII (100B spent)", |s, n| s.spent = n, 100_000_000_000),
        ("Big spender VIII (1T spent)", |s, n| s.spent = n, 1_000_000_000_000),
        ("Big spender IX (10T spent)", |s, n| s.spent = n, 10_000_000_000_000),
        ("Big spender X (100T spent)", |s, n| s.spent = n, 100_000_000_000_000),
        ("Big spender XI (200T spent)", |s, n| s.spent = n, 200_000_000_000_000),
        ("Big spender XII (500T spent)", |s, n| s.spent = n, 500_000_000_000_000),
        ("50000 chats finished", |s, n| s.chats_done = n as _, 50000),
        ("100 steps done", |s, n| s.steps_done = n as _, 100),
        ("500 steps done", |s, n| s.steps_done = n as _, 500),
        ("1000 steps done", |s, n| s.steps_done = n as _, 1000),
        ("2000 steps done", |s, n| s.steps_done = n as _, 2000),
        ("5000 steps done", |s, n| s.steps_done = n as _, 5000),
        ("10000 steps done", |s, n| s.steps_done = n as _, 10000),
        ("20000 steps done", |s, n| s.steps_done = n as _, 20000),
        ("50000 steps done", |s, n| s.steps_done = n as _, 50000),
        ("100000 steps done", |s, n| s.steps_done = n as _, 100000),
        ("200000 steps done", |s, n| s.steps_done = n as _, 200000),
        ("300000 steps done", |s, n| s.steps_done = n as _, 300000),
        ("400000 steps done", |s, n| s.steps_done = n as _, 400000),
        ("Weekly goal", |s, n| s.best_steps_week = n as _, WEEKLY_GOAL as u64),
    ];
    for (name, set, at) in cases {
        let mut s = save::Save::default();
        set(&mut s, at - 1);
        assert!(!earned(&s, name), "{name} earned one below {at}");
        set(&mut s, *at);
        assert!(earned(&s, name), "{name} not earned at {at}");
    }
}

#[test]
fn wonder_count_thresholds() {
    for (name, at) in [("First Wonder", 1), ("10 wonders", 10), ("25 wonders", 25), ("50 wonders", 50), ("100 wonders", 100)] {
        let mut s = save::Save::default();
        for i in 0..at - 1 { s.wonders.insert(format!("p{i}")); }
        assert!(!earned(&s, name), "{name} one short");
        s.wonders.insert("last".into());
        assert!(earned(&s, name), "{name} at {at}");
    }
}

#[test]
fn flag_achievements_follow_their_flags() {
    type Case = (&'static str, fn(&mut save::Save));
    let cases: &[Case] = &[
        ("Night owl (chat done 0-5h)", |s| s.night_owl = true),
        ("Quick draw (answered in 10s)", |s| s.quick_draw = true),
        ("Patient (5 answers in one run)", |s| s.patient = true),
        ("Clean sweep (3 waiting, then none)", |s| s.clean_sweep = true),
        ("Full house (every system live)", |s| s.full_house = true),
        ("Five-system empire", |s| s.five_systems = true),
        ("Rich (10k unspent)", |s| s.rich = true),
    ];
    for (name, set) in cases {
        let mut s = save::Save::default();
        assert!(!earned(&s, name));
        set(&mut s);
        assert!(earned(&s, name), "{name}");
    }
}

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
fn fresh_ignores_stale_counts_and_empty_lists() {
    assert_eq!(fresh(0, &[]), None);
    assert_eq!(fresh(99, &list(&save::Save::default())), None);
    let s = save::Save { best_combo: 5, ..Default::default() };
    assert_eq!(fresh(99, &list(&s)), None, "a count above the earned total reports nothing");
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
fn list_names_stay_short_and_trimmed() {
    for (n, _) in list(&save::Save::default()) {
        assert_eq!(n, n.trim(), "untrimmed name {n:?}");
        assert!(n.chars().count() <= 40, "name too long for the panel: {n}");
    }
}

#[test]
fn list_length_is_stable_across_saves() {
    let a = list(&save::Save::default()).len();
    let b = list(&save::Save { steps_done: 5000, best_combo: 50, ..Default::default() }).len();
    assert_eq!(a, b);
}

#[test]
fn quick_draw_needs_a_wait_of_ten_seconds_or_less() {
    assert!(is_quick_draw(0.0) && is_quick_draw(3.5) && is_quick_draw(10.0));
    assert!(!is_quick_draw(10.1) && !is_quick_draw(-1.0) && !is_quick_draw(f32::NAN) && !is_quick_draw(f32::INFINITY));
}

#[test]
fn night_window_is_midnight_to_five_utc() {
    assert!(is_night(0) && is_night(4 * 3_600 + 3_599) && is_night(86_400 * 7 + 60) && is_night(86_400 + 60));
    assert!(!is_night(5 * 3_600) && !is_night(86_399));
}

#[test]
fn note_steps_zero_changes_nothing() {
    let mut s = save::Save::default();
    note_steps(&mut s, 0, 100);
    assert_eq!((s.steps_day, s.steps_day_n, s.best_steps_day), (0, 0, 0));
}

#[test]
fn note_matter_tracks_best_day() {
    let mut s = save::Save::default();
    note_matter(&mut s, 0, 100);
    assert_eq!((s.matter_day, s.best_matter_day), (0, 0));
    note_matter(&mut s, 40, 100);
    note_matter(&mut s, 60, 100);
    assert_eq!((s.matter_day_n, s.best_matter_day), (100, 100));
    note_matter(&mut s, 30, 101);
    assert_eq!((s.matter_day_n, s.best_matter_day), (30, 100));
}

#[test]
fn bar_color_turns_gold_at_goal() {
    assert_ne!(bar_color(4, 5), bar_color(5, 5));
    assert_eq!(bar_color(5, 5), bar_color(9, 5));
    // a zero goal counts as reached, never divides or panics
    assert_eq!(bar_color(0, 0), bar_color(5, 5));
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
    assert!(earned(&s, "Weekly goal"));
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
    assert!(earned(&s, "10 steps in a day"));
}

#[test]
fn zero_steps_change_nothing_and_daily_goal_resets() {
    let mut s = save::Save::default();
    note_steps(&mut s, 0, 100);
    assert_eq!(s, save::Save::default(), "zero steps must not touch the save");
    note_steps(&mut s, 9, 100);
    assert_eq!(goal_progress(&s, 100), (DAILY_GOAL, DAILY_GOAL), "progress is capped at the goal");
    assert_eq!(goal_progress(&s, 101), (0, DAILY_GOAL), "a count from an earlier day doesn't carry over");
}

#[test]
fn maxed_system_needs_all_four_at_max() {
    let mut s = save::Save::default();
    assert!(!earned(&s, "Maxed system"));
    for k in ["beacon", "observatory", "shipyard"] { s.set_level("p", k, upgrades::MAX_LEVEL); }
    s.set_level("p", "relay", upgrades::MAX_LEVEL - 1);
    assert!(!maxed_system(&s));
    s.set_level("p", "relay", upgrades::MAX_LEVEL);
    assert!(earned(&s, "Maxed system"));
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
}

#[test]
fn flash_fades_out_and_ignores_never_started() {
    assert_eq!(flash_k(f32::INFINITY), 0.0);
    assert_eq!(flash_k(-1.0), 0.0);
    assert!(flash_k(0.0) > 0.99 && flash_k(0.75) > 0.0 && flash_k(0.75) < 1.0);
    assert_eq!(flash_k(FLASH_SECS), 0.0);
}

#[test]
fn goal_bars_hidden_on_small_scenes() {
    assert!(bars_fit(1600.0, 900.0) && bars_fit(1000.0, 700.0));
    assert!(!bars_fit(700.0, 500.0) && !bars_fit(1000.0, 500.0) && !bars_fit(700.0, 900.0));
}
