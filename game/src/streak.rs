//! Daily streak: consecutive days (UTC) on which Matter was earned. Pure maths; the day number comes from the caller.

/// Today as days since 1970-01-01 (UTC); 0 if the clock is before that.
pub fn today() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or(0) }

/// New `(last_day, streak)` after Matter was earned on `today`. Same day keeps it, next day adds one, a gap (or a clock set back) restarts at 1.
pub fn earned(last_day: u64, streak: u32, today: u64) -> (u64, u32) {
    if streak > 0 && today == last_day { (last_day, streak) }
    else if streak > 0 && today == last_day.saturating_add(1) { (today, streak.saturating_add(1)) }
    else { (today, 1) }
}

/// The streak to show: still alive today or yesterday, otherwise 0 (it ended).
pub fn shown(last_day: u64, streak: u32, today: u64) -> u32 { if streak > 0 && today <= last_day.saturating_add(1) { streak } else { 0 } }

/// The streak length to announce when it went from `before` to `after` (a real growth to 2 or more), else None.
pub fn grew(before: u32, after: u32) -> Option<u32> { if before > 0 && after > before { Some(after) } else { None } }

/// Toast text for a streak of `n` days.
pub fn label(n: u32) -> String { format!("Day streak: {n} days") }

/// Hover text for the subtitle streak: current and best streak, and days to the next streak milestone (7, 30, 100).
pub fn tip(cur: u32, best: u32) -> String {
    let mut s = format!("Day streak: {cur} day{}", if cur == 1 { "" } else { "s" });
    s += &format!("\nLongest streak: {} days", best.max(cur));
    if let Some(m) = [7u32, 30, 100].into_iter().find(|&m| m > cur) { let d = m - cur; s += &format!("\n{d} more day{} to the {m}-day streak", if d == 1 { "" } else { "s" }); }
    s
}

/// Draws the streak toast pill at `at` (top-left) with fade `a` (0..1).
pub fn draw_toast(p: &egui::Painter, at: egui::Pos2, a: f32, n: u32) {
    use crate::look::{alpha, semibold};
    use crate::paint::text;
    use egui::{Align2, Color32, Rect, Stroke, Vec2};
    let r = Rect::from_min_size(at, Vec2::new(250.0, 24.0));
    p.rect_filled(r, 12.0, alpha(Color32::from_rgb(40, 16, 12), 0.85 * a));
    p.rect_stroke(r, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(255, 130, 90), 0.8 * a)), egui::StrokeKind::Inside);
    text(p, r.center(), Align2::CENTER_CENTER, &label(n), semibold(11.5), alpha(Color32::from_rgb(255, 170, 130), a));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tip_shows_best_and_next_milestone() {
        let t = tip(3, 9);
        assert!(t.contains("Day streak: 3 days") && t.contains("Longest streak: 9 days") && t.contains("4 more days to the 7-day"), "{t}");
        assert!(tip(6, 2).contains("Longest streak: 6 days") && tip(6, 2).contains("1 more day to"));
        assert!(tip(100, 100).contains("Day streak: 100") && !tip(100, 100).contains("more day"));
        let _ = tip(u32::MAX, 0);
    }

    #[test]
    fn grew_only_on_real_growth() {
        assert_eq!(grew(1, 2), Some(2));
        assert_eq!(grew(0, 1), None);
        assert_eq!(grew(3, 3), None);
        assert_eq!(grew(5, 1), None);
        assert!(label(4).contains('4'));
    }

    #[test]
    fn grows_by_day_and_resets_on_gap() {
        assert_eq!(earned(0, 0, 100), (100, 1));
        assert_eq!(earned(100, 1, 100), (100, 1));
        assert_eq!(earned(100, 1, 101), (101, 2));
        assert_eq!(earned(101, 2, 103), (103, 1));
        assert_eq!(earned(105, 4, 100), (100, 1));
        assert_eq!(earned(u64::MAX, 3, 5), (5, 1));
    }

    #[test]
    fn shown_expires() {
        assert_eq!(shown(100, 3, 100), 3);
        assert_eq!(shown(100, 3, 101), 3);
        assert_eq!(shown(100, 3, 102), 0);
        assert_eq!(shown(0, 0, 5), 0);
    }

    #[test]
    fn clock_set_back_restarts_and_still_shows() {
        assert_eq!(earned(100, 5, 90), (90, 1));
        assert_eq!(shown(100, 5, 90), 5);
    }

    #[test]
    fn saturates_and_today_is_sane() {
        assert_eq!(earned(7, u32::MAX, 8), (8, u32::MAX));
        assert_eq!(shown(u64::MAX, 2, u64::MAX), 2);
        assert!(today() > 19_000);
    }
}
