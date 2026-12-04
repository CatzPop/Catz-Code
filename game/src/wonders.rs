// Wonders: a board whose every step is Done turns its star into a Wonder. Each Wonder gives a permanent Matter bonus and a halo.
use crate::look::*;
use crate::world::{Board, StepStatus};
use egui::{Color32, Painter, Pos2, Stroke};
use std::f32::consts::TAU;

/// A board needs at least this many steps to count (a one-step board is too easy).
pub const MIN_STEPS: usize = 3;
/// Permanent income bonus per Wonder, in percent.
pub const BONUS_PCT: u64 = 10;
/// Matter granted once when a Wonder is completed.
pub const REWARD: u64 = 10;

/// Every step done and the board big enough.
pub fn complete(b: &Board) -> bool { b.steps.len() >= MIN_STEPS && b.steps.iter().all(|s| s.status == StepStatus::Done) }

/// Total bonus in percent for `n` Wonders (capped so a huge save can't run away).
pub fn bonus_pct(n: usize) -> u64 { (n as u64).min(20) * BONUS_PCT }

/// `gain` with the Wonder bonus applied. `rem` keeps the hundredths that don't make a whole Matter yet.
pub fn apply(gain: u64, n: usize, rem: &mut u64) -> u64 {
    let total = gain.saturating_mul(100 + bonus_pct(n)).saturating_add(*rem);
    *rem = total % 100;
    total / 100
}

/// Golden halo around a Wonder star: a slow double ring with tiny orbiting sparks.
pub fn halo(p: &Painter, c: Pos2, sc: f32, t: f32) {
    let gold = Color32::from_rgb(0xff, 0xd7, 0x7a);
    let r = 60.0 * sc.max(0.6);
    radial_glow(p, c, egui::Vec2::splat(r * 1.5), gold, 0.18);
    p.circle_stroke(c, r, Stroke::new(1.0, alpha(gold, 0.55)));
    p.circle_stroke(c, r + 4.0 * sc.max(0.6), Stroke::new(0.8, alpha(gold, 0.25 + 0.15 * (t * 1.3).sin())));
    for k in 0..4 {
        let a = t * 0.25 + k as f32 * TAU / 4.0;
        p.circle_filled(c + egui::Vec2::new(a.cos(), a.sin()) * r, 1.8, alpha(gold, 0.9));
    }
}

/// Display name of a Wonder from its project path: the last folder, shortened to `max` chars.
pub fn short_name(path: &str, max: usize) -> String {
    let n = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
    let n = if n.is_empty() { path } else { n };
    if n.chars().count() > max { let mut s: String = n.chars().take(max.saturating_sub(1)).collect(); s.push('~'); s } else { n.to_string() }
}

/// Hover text of a gallery pill: full project name, path and the permanent bonus all Wonders give together.
pub fn hover(path: &str, n: usize, lit_day: u64, today: u64) -> String {
    format!("{}\n{path}\nWonder: all {n} give +{}% Matter{}", short_name(path, 60), bonus_pct(n), lit_text(lit_day, today))
}

/// Extra hover line with the step count of the project's board; empty when the board is gone or has no steps.
pub fn steps_line(steps: Option<usize>) -> String {
    match steps { Some(1) => "\nBoard: 1 step".to_string(), Some(n) if n > 1 => format!("\nBoard: {n} steps"), _ => String::new() }
}

/// Extra hover line with when the Wonder was lit; empty when the day is unknown (0) or in the future.
pub fn lit_text(day: u64, today: u64) -> String {
    if day == 0 || day > today { return String::new(); }
    match today - day { 0 => "\nLit today".to_string(), 1 => "\nLit 1 day ago".to_string(), n => format!("\nLit {n} days ago") }
}

/// Row of small gold pills, one per earned Wonder, starting at `at` and stopping before `limit_x`. Returns the pills that fit (rect, project path).
pub fn gallery<'a>(p: &Painter, at: Pos2, limit_x: f32, wonders: &'a std::collections::BTreeSet<String>) -> Vec<(egui::Rect, &'a str)> {
    let gold = Color32::from_rgb(0xff, 0xd7, 0x7a);
    let mut x = at.x;
    let mut shown = Vec::new();
    for path in wonders {
        let name = short_name(path, 14);
        let w = name.chars().count() as f32 * 6.4 + 26.0;
        if x + w > limit_x { break; }
        let r = egui::Rect::from_min_size(Pos2::new(x, at.y), egui::Vec2::new(w, 18.0));
        p.rect_filled(r, 9.0, alpha(gold, 0.1));
        p.rect_stroke(r, 9.0, Stroke::new(1.0, alpha(gold, 0.45)), egui::StrokeKind::Inside);
        p.circle_filled(Pos2::new(r.left() + 10.0, r.center().y), 2.5, gold);
        crate::text(p, Pos2::new(r.left() + 18.0, r.center().y), egui::Align2::LEFT_CENTER, &name, semibold(10.5), alpha(gold, 0.9));
        x += w + 6.0;
        shown.push((r, path.as_str()));
    }
    shown
}

/// Footer label of the upgrade panel: opens the board and says what finishing it gives.
pub fn board_label(is_wonder: bool) -> String {
    if is_wonder { "Open Dev board · Wonder earned".to_string() } else { format!("Open Dev board · Wonder +{BONUS_PCT}% +{REWARD} M") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::Step;

    #[test]
    fn board_label_previews_reward() {
        assert!(board_label(false).contains("+10%") && board_label(false).contains("+10 M"));
        assert!(board_label(true).contains("earned") && !board_label(true).contains('%'));
    }

    #[test]
    fn hover_names_project_and_bonus() {
        let h = hover("D:/Projects/My App", 3, 0, 100);
        assert!(h.contains("My App") && h.contains("D:/Projects/My App") && h.contains("+30%") && !h.contains("Lit"));
        assert!(hover("D:/p", 1, 98, 100).ends_with("Lit 2 days ago"));
    }

    #[test]
    fn steps_line_counts() {
        assert_eq!(steps_line(None), "");
        assert_eq!(steps_line(Some(0)), "");
        assert_eq!(steps_line(Some(1)), "\nBoard: 1 step");
        assert_eq!(steps_line(Some(12)), "\nBoard: 12 steps");
    }

    #[test]
    fn lit_text_ages() {
        assert_eq!(lit_text(0, 100), "");
        assert_eq!(lit_text(101, 100), "");
        assert_eq!(lit_text(100, 100), "\nLit today");
        assert_eq!(lit_text(99, 100), "\nLit 1 day ago");
    }

    #[test]
    fn short_name_takes_last_folder() {
        assert_eq!(short_name("D:/Projects/My App", 14), "My App");
        assert_eq!(short_name("D:\\x\\y\\", 14), "y");
        assert_eq!(short_name("D:/a/averyveryverylongprojectname", 8), "averyve~");
    }

    fn board(st: &[StepStatus]) -> Board { Board { steps: st.iter().enumerate().map(|(i, &s)| Step { id: i as u32 + 1, title: String::new(), status: s }).collect(), stage: None } }

    #[test]
    fn zero_steps_never_complete() {
        assert!(!complete(&board(&[])));
        assert!(!complete(&Board { steps: Vec::new(), stage: Some(0) }));
    }

    #[test]
    fn complete_needs_all_done_and_size() {
        use StepStatus::*;
        assert!(complete(&board(&[Done, Done, Done])));
        assert!(!complete(&board(&[Done, Done, Working])));
        assert!(!complete(&board(&[Done, Done])));
        assert!(!complete(&Board::default()));
    }

    #[test]
    fn bonus_keeps_fractions() {
        let mut rem = 0;
        assert_eq!(apply(5, 0, &mut rem), 5);
        let total: u64 = (0..10).map(|_| apply(1, 1, &mut rem)).sum();
        assert_eq!(total, 11);
        assert!(apply(u64::MAX, 20, &mut rem) > 0);
    }
}
