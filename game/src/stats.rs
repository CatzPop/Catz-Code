//! Stats panel: a small pill in the HUD toggles a card with lifetime numbers (kept in `Save`).
use super::*;

/// Label/value rows of the card.
pub fn rows(s: &save::Save) -> Vec<(&'static str, String)> {
    vec![
        ("Lifetime Matter", look::fmt_tokens(s.lifetime)),
        ("Matter spent", look::fmt_tokens(s.spent)),
        ("Tokens fed", look::fmt_tokens(s.tokens_fed)),
        ("Chats finished", s.chats_done.to_string()),
        ("Steps done", s.steps_done.to_string()),
        ("Best attention combo", format!("{} in a row", s.best_combo)),
        ("Wonders", s.wonders.len().to_string()),
        ("Best day streak", format!("{} days", s.best_streak)),
        ("Current day streak", format!("{} days", streak::shown(s.last_day, s.streak, streak::today()))),
        ("Days played", s.days_played.to_string()),
        ("Best Matter rate", rate_text(s.best_rate, s.best_rate_day, streak::today())),
        ("Longest wait for you", wait_text(s.longest_wait)),
        ("Quick draws", s.quick_draws.to_string()),
        ("Stale waits cleared", s.stale_cleared.to_string()),
        ("Best answers in a run", s.best_answered_run.to_string()),
        ("Best Matter day", look::fmt_tokens(s.best_matter_day)),
        ("Best steps in a day", s.best_steps_day.to_string()),
        ("Best steps in a week", s.best_steps_week.to_string()),
        ("Chats finished today", achievements::chats_today(s, streak::today()).to_string()),
        ("Steps done today", achievements::steps_today(s, streak::today()).to_string()),
        ("Next Matter milestone", milestones::next(s.lifetime).map(milestones::label).unwrap_or_else(|| "all reached".to_string())),
        ("Matter per day", look::fmt_tokens(per_day(s.lifetime, s.days_played as u64))),
        ("Upgrades bought", upgrades_bought(s).to_string()),
        ("Matter invested", look::fmt_tokens(upgrades::invested_total(s))),
        ("Matter per upgrade", look::fmt_tokens(per_day(upgrades::invested_total(s), upgrades_bought(s)))),
        ("Matter per wonder", look::fmt_tokens(per_day(s.lifetime, s.wonders.len() as u64))),
        ("Matter per chat", look::fmt_tokens(per_day(s.lifetime, s.chats_done))),
        ("Matter per step", look::fmt_tokens(per_day(s.lifetime, s.steps_done))),
        ("Chats per day", per_day(s.chats_done, s.days_played as u64).to_string()),
        ("Steps per day", per_day(s.steps_done, s.days_played as u64).to_string()),
        ("Upgrades per day", per_day(upgrades_bought(s), s.days_played as u64).to_string()),
        ("Wonders per day", per_day(s.wonders.len() as u64, s.days_played as u64).to_string()),
        ("Tokens per chat", look::fmt_tokens(per_day(s.tokens_fed, s.chats_done))),
    ]
}

/// Total upgrade levels bought across all systems.
pub fn upgrades_bought(s: &save::Save) -> u64 { s.upgrades.values().flat_map(|m| m.values()).map(|&l| l as u64).sum() }

/// The project with the most chats right now: (name, chat count); None without chats. Ties go to the first project.
pub fn busiest(w: &World) -> Option<(String, usize)> {
    let mut best: Option<(usize, usize)> = None;
    for (i, _) in w.projects.iter().enumerate() {
        let n = w.chats.iter().filter(|c| c.project == Some(i)).count();
        if n > 0 && best.is_none_or(|b| n > b.1) { best = Some((i, n)); }
    }
    best.and_then(|(i, n)| w.projects.get(i).map(|p| (p.name.clone(), n)))
}

/// The chat with the most tokens today as "name · 1.2M" (name cut to 16 chars); None when no chat used any.
pub fn top_chat(w: &World) -> Option<String> {
    let c = w.chats.iter().filter(|c| c.tokens_today.unwrap_or(0) > 0).max_by_key(|c| c.tokens_today.unwrap_or(0))?;
    Some(format!("{} · {}", c.name.chars().take(16).collect::<String>(), look::fmt_tokens(c.tokens_today.unwrap_or(0))))
}

/// The unfinished board closest to a Wonder as "name · N left" (name cut to 14 chars); None when no open board has steps.
/// Projects whose Wonder is already earned (`wonders` holds project paths) are skipped.
pub fn closest_wonder(w: &World, wonders: &std::collections::BTreeSet<String>) -> Option<String> {
    let (p, left) = w.projects.iter()
        .filter(|p| !wonders.contains(&p.path))
        .filter_map(|p| p.board.as_ref().map(|b| (p, b.steps.len() - b.done())))
        .filter(|(_, left)| *left > 0)
        .min_by_key(|(_, left)| *left)?;
    Some(format!("{} · {left} left", p.name.chars().take(14).collect::<String>()))
}

/// Chats busy right now and the "N busy · N need you · N idle" breakdown of all chats (tooltip text).
pub fn running_now(w: &World) -> (usize, String) {
    let busy = w.chats.iter().filter(|c| c.level == crate::world::Level::Busy).count();
    (busy, crate::comms_tip::level_counts(w.chats.iter().map(|c| c.level)))
}

/// Chats waiting for the user right now (level You).
pub fn waiting_now(w: &World) -> usize { w.chats.iter().filter(|c| c.level == crate::world::Level::You).count() }

/// Star tooltip line "N steps to Wonder" (empty when the Wonder is earned, there is no board, or nothing is left).
pub fn steps_to_wonder(board: Option<&crate::world::Board>, earned: bool) -> String {
    let left = match board { Some(b) if !earned && !b.steps.is_empty() => b.steps.len() - b.done(), _ => 0 };
    match left { 0 => String::new(), 1 => "1 step to Wonder".into(), n => format!("{n} steps to Wonder") }
}

/// Records an answered chat's wait (seconds); keeps the longest and marks the save dirty when it grew.
pub fn note_wait(s: &mut save::Save, secs: f32, dirty: &mut bool) {
    if !secs.is_finite() || secs < 1.0 { return; }
    let w = secs as u64;
    if w > s.longest_wait { s.longest_wait = w; *dirty = true; }
}

/// "none yet" / "45s" / "4m 12s" / "1h 05m" for the longest-wait row.
pub fn wait_text(secs: u64) -> String {
    match secs { 0 => "none yet".into(), 1..=59 => format!("{secs}s"), 60..=3599 => format!("{}m {:02}s", secs / 60, secs % 60), _ => format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60) }
}

/// Average Matter earned per played day (0 when no day was played yet).
pub fn per_day(lifetime: u64, days: u64) -> u64 { if days == 0 { 0 } else { lifetime / days } }

/// One-line explanation of a stats row (hover text); empty for an unknown label.
pub fn row_tip(label: &str) -> &'static str {
    match label {
        "Lifetime Matter" => "All Matter ever earned; never goes down when you spend.",
        "Matter spent" => "Total Matter put into upgrades.",
        "Tokens fed" => "Real tokens seen flowing into the hole while the game was on screen.",
        "Chats finished" => "Times a chat went from working to ready.",
        "Steps done" => "Board steps you finished while the game was on screen.",
        "Best attention combo" => "Most \"needs you\" chats answered fast, one after another.",
        "Wonders" => "Constellations fully lit by finishing every step of a board.",
        "Best day streak" => "Longest run of days in a row with real work.",
        "Current day streak" => "Days in a row with real work, up to today.",
        "Days played" => "Distinct days the game saw work.",
        "Best Matter rate" => "Highest Matter per minute seen so far.",
        "Longest wait for you" => "The longest a chat sat on \"needs you\" before you answered it.",
        "Stale waits cleared" => "Chats that waited 10+ minutes on \"needs you\" and were finally answered.",
        "Quick draws" => "Needs-you chats you answered within 10 seconds.",
        "Best answers in a run" => "Most needs-you chats you answered in a single run of the game.",
        "Best Matter day" => "Most Matter earned in a single day.",
        "Best steps in a day" =>"Most board steps finished in one day.",
        "Best steps in a week" => "Most board steps finished in one week.",
        "Chats finished today" => "Chats finished since midnight.",
        "Steps done today" => "Board steps finished since midnight.",
        "Next Matter milestone" => "The next lifetime Matter total that earns a toast.",
        "Matter per day" => "Lifetime Matter divided by days played.",
        "Upgrades bought" => "Upgrade levels bought across all systems.",
        "Matter invested" => "Matter currently sunk into upgrades across all systems (each star's tooltip shows its share).",
        "Busiest system" => "The project with the most chats right now.",
        "Top chat today" => "The chat that used the most tokens today.",
        "Chats running now" => "Chats working at this moment.",
        "Needs you now" => "Chats waiting for your answer right now.",
        "Closest Wonder" => "The unfinished board with the fewest steps left; finish them all to light its Wonder.",
        "Matter per upgrade" => "Matter invested divided by upgrade levels bought.",
        "Matter per wonder" => "Lifetime Matter divided by Wonders lit (0 without any).",
        "Matter per chat" => "Lifetime Matter divided by chats finished.",
        "Matter per step" => "Lifetime Matter divided by board steps done.",
        "Chats per day" => "Chats finished divided by days played.",
        "Steps per day" => "Board steps finished divided by days played.",
        "Upgrades per day" => "Upgrade levels bought divided by days played.",
        "Wonders per day" => "Wonders lit divided by days played (whole numbers, so usually 0).",
        "Tokens per chat" => "Tokens fed to the hole divided by chats finished.",
        _ => "",
    }
}

/// Wonders row tooltip: the explanation plus the earned wonders by project folder name (first 8, then "+N more").
pub fn wonders_tip(w: &std::collections::BTreeSet<String>) -> String {
    let mut s = row_tip("Wonders").to_string();
    for p in w.iter().take(8) {
        let name = p.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(p);
        s.push_str(&format!("\n• {}", if name.is_empty() { p } else { name }));
    }
    if w.len() > 8 { s.push_str(&format!("\n+{} more", w.len() - 8)); }
    s
}

/// "55/min" plus how long ago it was set ("today", "3 days ago"); no suffix when the day is unknown.
fn rate_text(rate: u64, day: u64, today: u64) -> String {
    if rate == 0 || day == 0 || day > today { return format!("{rate}/min"); }
    match today - day { 0 => format!("{rate}/min · today"), 1 => format!("{rate}/min · 1 day ago"), n => format!("{rate}/min · {n} days ago") }
}

/// The pill (top-right of `anchor`, `right` edge) and, when `open`, the card under it. Clicking the pill flips `open`.
pub fn draw(ui: &egui::Ui, p: &Painter, right: f32, top: f32, open: &mut bool, s: &save::Save, busiest: Option<(String, usize)>, now: (usize, String), chat_top: Option<String>, closest: Option<String>, waiting: usize) {
    let pill = Rect::from_min_size(Pos2::new(right - 64.0, top), Vec2::new(64.0, 20.0));
    let resp = ui.interact(pill, ui.scope_id().with("game_stats"), egui::Sense::click());
    if resp.clicked() { *open = !*open; }
    if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let resp = resp.on_hover_text(pill_tip(*open, s.lifetime));
    let col = if *open { Color32::from_rgb(0xff, 0xc8, 0x70) } else { DIM };
    p.rect_filled(pill, 10.0, alpha(col, if *open { 0.2 } else { 0.08 }));
    p.rect_stroke(pill, 10.0, Stroke::new(1.0, alpha(col, if resp.hovered() { 0.9 } else { 0.5 })), egui::StrokeKind::Inside);
    text(p, pill.center(), Align2::CENTER_CENTER, "STATS", semibold(10.5), col);
    if !*open { return; }
    let mut rows = rows(s);
    if let Some((name, n)) = busiest { rows.push(("Busiest system", format!("{} · {n}", name.chars().take(14).collect::<String>()))); }
    if let Some(t) = chat_top { rows.push(("Top chat today", t)); }
    if let Some(c) = closest { rows.push(("Closest Wonder", c)); }
    rows.push(("Chats running now", now.0.to_string()));
    if waiting > 0 { rows.push(("Needs you now", waiting.to_string())); }
    let all = achievements::list(s);
    let (got_n, total_n) = (all.iter().filter(|a| a.1).count(), all.len());
    let ach = visible_achievements(&all);
    let top = pill.bottom() + 6.0;
    let wide = wide_layout(rows.len(), ach.len(), ui.clip_rect().bottom() - top - 90.0);
    let cols = ach_cols(wide, ach.len(), ui.clip_rect().width());
    let per = ach.len().div_ceil(cols);
    let w = if wide { 210.0 + 210.0 * cols as f32 } else { 210.0 };
    let n = if wide { rows.len().max(per + 1) } else { rows.len() + ach.len() + 1 };
    let card = Rect::from_min_size(Pos2::new((right - w).max(ui.clip_rect().left() + 4.0), top), Vec2::new(w, 12.0 + n as f32 * 18.0));
    p.rect_filled(card, 8.0, alpha(Color32::from_rgb(12, 10, 20), 0.92));
    p.rect_stroke(card, 8.0, Stroke::new(1.0, alpha(col, 0.5)), egui::StrokeKind::Inside);
    for (i, (k, v)) in rows.iter().enumerate() {
        let y = card.top() + 8.0 + i as f32 * 18.0;
        text(p, Pos2::new(card.left() + 10.0, y), Align2::LEFT_TOP, k, semibold(10.5), SUB);
        text(p, Pos2::new(card.left() + 200.0, y), Align2::RIGHT_TOP, v, semibold(10.5), Color32::WHITE);
        let row = Rect::from_min_size(Pos2::new(card.left(), y - 1.0), Vec2::new(210.0, 18.0));
        let tip = if *k == "Wonders" { wonders_tip(&s.wonders) } else if *k == "Chats running now" && !now.1.is_empty() { format!("{}\n{}", row_tip(k), now.1) } else { row_tip(k).to_string() };
        ui.interact(row, ui.scope_id().with(("game_stats_row", i)), egui::Sense::hover()).on_hover_text(tip);
    }
    // header y: stacked = under the rows (+4); two columns = top of the right column
    let (ax, hy) = if wide { (card.left() + 210.0, card.top() + 8.0) } else { (card.left(), card.top() + 8.0 + rows.len() as f32 * 18.0 + 4.0) };
    text(p, Pos2::new(ax + 10.0, hy), Align2::LEFT_TOP, &format!("ACHIEVEMENTS {got_n}/{total_n}"), semibold(9.5), col);
    let head = Rect::from_min_size(Pos2::new(ax, hy - 1.0), Vec2::new(210.0, 16.0));
    ui.interact(head, ui.scope_id().with("game_stats_ach_head"), egui::Sense::hover()).on_hover_text(achievements_left_tip(got_n, total_n));
    let next_goal = ach.iter().position(|(n, got)| !*got && to_go(n, s).is_some());
    for (i, (name, got)) in ach.iter().enumerate() {
        let i_all = i;
        let (ax, i) =(ax + 210.0 * (i / per) as f32, i % per);
        let y = hy - 4.0 + 18.0 + i as f32 * 18.0;
        let c = if *got { Color32::from_rgb(0xff, 0xd7, 0x7a) } else { DIM };
        p.circle_filled(Pos2::new(ax + 15.0, y + 6.0), 3.5, alpha(c, if *got { 1.0 } else { 0.35 }));
        text(p, Pos2::new(ax + 26.0, y), Align2::LEFT_TOP, name, semibold(10.5), if *got { Color32::WHITE } else { DIM });
        if let (false, true, Some(n)) = (*got, next_goal == Some(i_all), to_go(name, s)) { text(p, Pos2::new(ax + 200.0, y), Align2::RIGHT_TOP, &format!("{n} to go"), semibold(9.5), DIM); }
    }
}

/// Tooltip for the STATS pill: what a click does, plus the current lifetime Matter tier name.
pub fn pill_tip(open: bool, lifetime: u64) -> String {
    let base = if open { "Click to close the lifetime numbers" } else { "Click for lifetime numbers" };
    format!("{base}\nMatter tier: {}", crate::hole_tip::tier_name(crate::ambient::tier(lifetime)))
}

/// Tooltip for the ACHIEVEMENTS header: how many are still left to earn.
pub fn achievements_left_tip(got: usize, total: usize) -> String {
    match total.saturating_sub(got) { 0 => "Every achievement earned".to_string(), 1 => "1 achievement left to earn".to_string(), n => format!("{n} achievements left to earn") }
}

/// The achievements the card lists: the last 3 earned, then the next 8 not yet earned (the full list is too long to show).
pub fn visible_achievements(all: &[(&'static str, bool)]) -> Vec<(&'static str, bool)> {
    let earned: Vec<_> = all.iter().filter(|a| a.1).copied().collect();
    let mut v: Vec<_> = earned[earned.len().saturating_sub(3)..].to_vec();
    v.extend(all.iter().filter(|a| !a.1).take(8).copied());
    v
}

/// How many are still missing for a count-style achievement ("500 steps done", "30-day streak", "10 wonders", ...); None for the rest
/// (Matter and spending names use units like "1M"/"T", which don't parse as a plain number).
pub fn to_go(name: &str, s: &save::Save) -> Option<u64> {
    if let Some(n) = name.strip_prefix("Combo of ") { return Some(n.parse::<u64>().ok()?.saturating_sub(s.best_combo as u64)); }
    let digits = name.len() - name.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let n = name[..digits].parse::<u64>().ok()?;
    let have = match &name[digits..] {
        " chats finished" => s.chats_done,
        " steps done" => s.steps_done,
        " days played" => s.days_played as u64,
        "-day streak" => s.best_streak as u64,
        " steps in a day" => s.best_steps_day as u64,
        " wonders" => s.wonders.len() as u64,
        _ => return None,
    };
    Some(n.saturating_sub(have))
}

/// True when the single-column card (rows + achievements stacked) would not fit in `avail` px, so two columns are used.
pub fn wide_layout(rows: usize, ach: usize, avail: f32) -> bool { 12.0 + (rows + ach + 1) as f32 * 18.0 > avail }

/// Achievement columns: 2 only in the wide card, with more than 20 entries and room for 630 px (else 1).
pub fn ach_cols(wide: bool, ach: usize, width: f32) -> usize { if wide && ach > 20 && width >= 650.0 { 2 } else { 1 } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pill_tip_names_tier() {
        assert_eq!(pill_tip(false, 0), "Click for lifetime numbers\nMatter tier: Void");
        assert!(pill_tip(true, u64::MAX).starts_with("Click to close"));
        assert!(pill_tip(true, u64::MAX).ends_with("Singularity"));
    }

    #[test]
    fn achievements_left_tip_counts() {
        assert_eq!(achievements_left_tip(3, 10), "7 achievements left to earn");
        assert_eq!(achievements_left_tip(9, 10), "1 achievement left to earn");
        assert_eq!(achievements_left_tip(10, 10), "Every achievement earned");
        assert_eq!(achievements_left_tip(12, 10), "Every achievement earned");
    }

    #[test]
    fn every_row_has_a_tip() {
        for (k, _) in rows(&save::Save::default()) { assert!(!row_tip(k).is_empty(), "no tip for {k}"); }
    }

    #[test]
    fn matter_rows_stay_compact_with_huge_totals() {
        let s = save::Save { lifetime: u64::MAX, spent: u64::MAX, tokens_fed: u64::MAX, best_matter_day: u64::MAX, days_played: 1, chats_done: 1, ..Default::default() };
        for (k, v) in rows(&s) { if k.contains("Matter") || k.starts_with("Tokens") { assert!(v.len() <= 16, "{k} not compact: {v}"); } }
    }

    #[test]
    fn achievements_wrap_only_when_long_wide_and_room() {
        assert_eq!(ach_cols(true, 21, 1600.0), 2);
        assert_eq!(ach_cols(true, 20, 1600.0), 1);
        assert_eq!(ach_cols(false, 30, 1600.0), 1);
        assert_eq!(ach_cols(true, 30, 500.0), 1);
    }

    #[test]
    fn visible_list_is_short_and_ordered() {
        let all: Vec<(&'static str, bool)> = vec![("a", true), ("b", true), ("c", true), ("d", true), ("e", false), ("f", false)];
        assert_eq!(visible_achievements(&all), vec![("b", true), ("c", true), ("d", true), ("e", false), ("f", false)]);
        let none: Vec<(&'static str, bool)> = (0..20).map(|_| ("x", false)).collect();
        assert_eq!(visible_achievements(&none).len(), 8);
        assert!(visible_achievements(&[]).is_empty());
    }

    #[test]
    fn wide_only_when_stacked_card_does_not_fit() {
        assert!(!wide_layout(12, 11, 600.0));
        assert!(wide_layout(12, 11, 300.0));
    }

    #[test]
    fn to_go_counts_down() {
        let mut s = save::Save::default();
        assert_eq!(to_go("10 wonders", &s), Some(10));
        assert_eq!(to_go("Combo of 5", &s), Some(5));
        assert_eq!(to_go("30-day streak", &s), Some(30));
        assert_eq!(to_go("1M Matter", &s), None);
        assert_eq!(to_go("Maxed system", &s), None);
        s.steps_done = 480;
        assert_eq!(to_go("500 steps done", &s), Some(20));
        s.chats_done = 120;
        assert_eq!(to_go("100 chats finished", &s), Some(0));
        for i in 0..12 { s.wonders.insert(format!("p{i}")); }
        assert_eq!(to_go("10 wonders", &s), Some(0));
    }

    #[test]
    fn rate_text_shows_age() {
        assert_eq!(rate_text(0, 0, 100), "0/min");
        assert_eq!(rate_text(55, 0, 100), "55/min");
        assert_eq!(rate_text(55, 100, 100), "55/min · today");
        assert_eq!(rate_text(55, 99, 100), "55/min · 1 day ago");
        assert_eq!(rate_text(55, 90, 100), "55/min · 10 days ago");
        assert_eq!(rate_text(55, 101, 100), "55/min");
    }

    #[test]
    fn rows_show_saved_numbers() {
        let s = save::Save { lifetime: 12, tokens_fed: 99, chats_done: 3, steps_done: 4, best_combo: 2, ..Default::default() };
        let r = rows(&s);
        assert_eq!(r.len(), 33);
        assert_eq!(r.iter().find(|(l, _)| *l == "Matter invested").map(|(_, v)| v.as_str()), Some("0"));
        let get = |r: &[(&'static str, String)], k: &str| r.iter().find(|(l, _)| *l == k).map(|(_, v)| v.clone()).unwrap_or_default();
        assert_eq!(get(&r, "Lifetime Matter"), "12");
        assert_eq!(get(&r, "Tokens fed"), "99");
        assert_eq!(get(&r, "Upgrades bought"), "0");
        assert_eq!(get(&r, "Best attention combo"), "2 in a row");
        let mut labels: Vec<_> = r.iter().map(|(l, _)| *l).collect();
        labels.sort();
        labels.dedup();
        assert_eq!(labels.len(), r.len(), "row labels are unique");
        let mut u = save::Save::default();
        u.upgrades.entry("a".into()).or_default().insert("beacon".into(), 2);
        u.upgrades.entry("b".into()).or_default().insert("relay".into(), 3);
        assert_eq!((upgrades_bought(&u), upgrades_bought(&s)), (5, 0));
        assert_eq!((per_day(900, 3), per_day(5, 0)), (300, 0));
        assert_eq!(per_day(u64::MAX, u32::MAX as u64 + 1), u64::MAX / (u32::MAX as u64 + 1));
        let mc = rows(&save::Save { lifetime: 900, chats_done: 3, steps_done: 9, ..Default::default() });
        assert_eq!(get(&mc, "Matter per step"), look::fmt_tokens(100));
        let cd = rows(&save::Save { chats_done: 9, days_played: 3, ..Default::default() });
        assert_eq!(get(&cd, "Chats per day"), "3");
        let sd = rows(&save::Save { steps_done: 10, days_played: 2, ..Default::default() });
        assert_eq!(get(&sd, "Steps per day"), "5");
        assert_eq!(get(&sd, "Upgrades per day"), "0");
        let mut wd = save::Save { days_played: 2, ..Default::default() };
        for p in ["a", "b", "c", "d"] { wd.wonders.insert(p.to_string()); }
        assert_eq!(sd.last().map(|r| (r.0, r.1.clone())), Some(("Tokens per chat", "0".to_string())));
        let tc = rows(&save::Save { tokens_fed: 9000, chats_done: 3, ..Default::default() });
        assert_eq!(get(&tc, "Tokens per chat"), look::fmt_tokens(3000));
        assert_eq!(get(&rows(&wd), "Wonders per day"), "2");
        assert_eq!(get(&mc, "Matter per chat"), look::fmt_tokens(300));
        assert_eq!(r[20].1, milestones::label(100));
        assert_eq!(r[10].1, "0/min");
        let b = rows(&save::Save { best_steps_day: 7, best_steps_week: 15, ..Default::default() });
        assert_eq!((b[16].1.as_str(), b[17].1.as_str()), ("7", "15"));
        let c = rows(&save::Save { last_day: streak::today(), streak: 4, chats_day: streak::today(), chats_day_n: 2, ..Default::default() });
        assert_eq!(c[8].1, "4 days");
        assert_eq!((c[18].1.as_str(), c[19].1.as_str()), ("2", "0"), "chats/steps today");
        assert_eq!(r[8].1, "0 days", "no streak yet");
        assert_eq!(r[1].1, "0", "nothing spent yet");
        assert_eq!(r[2].1, "99");
        assert_eq!(r[3].1, "3");
        assert_eq!(r[5].1, "2 in a row");
        assert_eq!(r[0].1, "12");
        assert_eq!(r[4].1, "4");
        assert_eq!(r[6].1, "0", "no wonders yet");
        let s = save::Save { best_streak: 5, days_played: 9, spent: 40, ..Default::default() };
        let r = rows(&s);
        assert_eq!((r[7].1.as_str(), r[9].1.as_str(), r[1].1.as_str()), ("5 days", "9", "40"));
    }

    #[test]
    fn busiest_picks_most_chats() {
        let mut w = World::default();
        assert_eq!(busiest(&w), None);
        w.projects = vec![Project { name: "a".into(), ..Default::default() }, Project { name: "b".into(), ..Default::default() }];
        w.chats = vec![ChatInfo { project: Some(1), ..Default::default() }, ChatInfo { project: Some(1), ..Default::default() }, ChatInfo { project: Some(0), ..Default::default() }, ChatInfo::default()];
        assert_eq!(busiest(&w), Some(("b".to_string(), 2)));
        assert!(!row_tip("Busiest system").is_empty());
        assert!(!row_tip("Chats running now").is_empty());
        assert!(!row_tip("Top chat today").is_empty());
        assert!(!row_tip("Closest Wonder").is_empty());
        let none = std::collections::BTreeSet::new();
        assert_eq!(closest_wonder(&w, &none), None);
        let step = |d| crate::world::Step { status: if d { crate::world::StepStatus::Done } else { crate::world::StepStatus::Todo }, ..Default::default() };
        w.projects[0].path = "a".into();
        w.projects[0].board = Some(crate::world::Board { steps: vec![step(true), step(false), step(false)], stage: None });
        w.projects[1].board = Some(crate::world::Board { steps: vec![step(false)], stage: None });
        assert_eq!(closest_wonder(&w, &none), Some("b · 1 left".to_string()));
        w.projects[1].path = "b".into();
        let earned: std::collections::BTreeSet<String> = ["b".to_string()].into();
        assert_eq!(closest_wonder(&w, &earned), Some("a · 2 left".to_string()));
        assert_eq!(top_chat(&w), None);
        w.chats[1].name = "big".into();
        w.chats[1].tokens_today = Some(2_000_000);
        assert!(top_chat(&w).is_some_and(|s| s.starts_with("big · ")));
        w.chats[0].level = crate::world::Level::Busy;
        assert_eq!(running_now(&w), (1, "1 busy · 3 idle".to_string()));
        assert_eq!(waiting_now(&w), 0);
        w.chats[1].level = crate::world::Level::You;
        assert_eq!(waiting_now(&w), 1);
        assert!(!row_tip("Needs you now").is_empty());
    }

    #[test]
    fn steps_to_wonder_line() {
        use crate::world::{Board, Step, StepStatus};
        let step = |d| Step { status: if d { StepStatus::Done } else { StepStatus::Todo }, ..Default::default() };
        let b = Board { steps: vec![step(true), step(false), step(false)], stage: None };
        assert_eq!(steps_to_wonder(Some(&b), false), "2 steps to Wonder");
        assert_eq!(steps_to_wonder(Some(&b), true), "");
        assert_eq!(steps_to_wonder(None, false), "");
        let one = Board { steps: vec![step(true), step(false)], stage: None };
        assert_eq!(steps_to_wonder(Some(&one), false), "1 step to Wonder");
        assert_eq!(steps_to_wonder(Some(&Board::default()), false), "");
    }

    #[test]
    fn wonders_tip_names_projects() {
        let mut w = std::collections::BTreeSet::new();
        assert!(!wonders_tip(&w).contains('•'));
        w.insert("D:\\Projects\\Alpha".to_string());
        w.insert("/home/me/beta/".to_string());
        let t = wonders_tip(&w);
        assert!(t.contains("• Alpha") && t.contains("• beta"), "{t}");
        for i in 0..10 { w.insert(format!("/p/x{i}")); }
        assert!(wonders_tip(&w).contains("+4 more"));
    }

    #[test]
    fn wonders_tip_edges() {
        let mut w = std::collections::BTreeSet::new();
        w.insert("/".to_string());
        assert!(wonders_tip(&w).contains("• /"), "root path falls back to the full path");
        let mut w = std::collections::BTreeSet::new();
        for i in 0..8 { w.insert(format!("/p/x{i}")); }
        let t = wonders_tip(&w);
        assert_eq!(t.matches('•').count(), 8);
        assert!(!t.contains("more"), "exactly 8 shows no overflow line");
    }

    #[test]
    fn longest_wait_keeps_max_and_formats() {
        let mut s = save::Save::default();
        let mut dirty = false;
        note_wait(&mut s, 0.5, &mut dirty);
        assert!(!dirty && s.longest_wait == 0);
        note_wait(&mut s, 252.0, &mut dirty);
        assert!(dirty && s.longest_wait == 252);
        dirty = false;
        note_wait(&mut s, 30.0, &mut dirty);
        note_wait(&mut s, f32::NAN, &mut dirty);
        assert!(!dirty && s.longest_wait == 252);
        assert_eq!(wait_text(0), "none yet");
        assert_eq!(wait_text(45), "45s");
        assert_eq!(wait_text(252), "4m 12s");
        assert_eq!(wait_text(3900), "1h 05m");
    }
}
