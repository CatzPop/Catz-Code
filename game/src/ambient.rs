//! Ambient shooting stars: the sky gets busier as lifetime Matter climbs through the milestone tiers.
use crate::paint::hu;
use egui::{Color32, Painter, Pos2, Rect, Stroke, Vec2};

/// Tier = how many milestones lifetime Matter has passed (0..=10).
pub fn tier(lifetime: u64) -> usize { crate::milestones::MARKS.iter().filter(|&&m| lifetime >= m).count() }

/// Independent streak "lanes" for a tier: none at tier 0, one more every three tiers.
pub fn lanes(tier: usize) -> usize { if tier == 0 { 0 } else { 1 + tier / 3 } }

/// Seconds between streaks in one lane (shorter at higher tiers).
pub fn period(tier: usize) -> f32 { (10.0 - tier as f32 * 0.8).max(3.0) }

/// Seconds one streak is visible.
const LIFE: f32 = 0.9;

/// One streak at time `t`: (head, tail, alpha 0..1), or None while the lane rests. Pure and deterministic.
pub fn streak(rect: Rect, tier: usize, lane: usize, t: f32) -> Option<(Pos2, Pos2, f32)> {
    if lane >= lanes(tier) || !t.is_finite() || t < 0.0 { return None; }
    let per = period(tier);
    let shifted = t + hu(lane as u32, 7) * per;
    let k = (shifted / per).floor();
    let age = shifted - k * per;
    if age > LIFE { return None; }
    let u = age / LIFE;
    let ki = k as u32;
    let start = rect.left_top() + Vec2::new(rect.width() * (0.1 + 0.8 * hu(ki, 11 + lane as u32)), rect.height() * (0.02 + 0.4 * hu(ki, 29 + lane as u32)));
    let ang = 0.35 + 0.5 * hu(ki, 43);
    let dir = Vec2::new(ang.cos() * if hu(ki, 5) < 0.5 { 1.0 } else { -1.0 }, ang.sin());
    let len = rect.width().min(rect.height() * 1.6) * 0.3;
    let head = start + dir * (len * u);
    let tail = head - dir * (len * 0.18);
    let a = (u * 6.0).min(1.0) * (1.0 - u).clamp(0.0, 1.0);
    Some((head, tail, a))
}

/// Draws every active streak. Cheap: at most a handful of lines.
pub fn draw(p: &Painter, rect: Rect, lifetime: u64, t: f32) {
    let tr = tier(lifetime);
    for lane in 0..lanes(tr) {
        if let Some((h, tl, a)) = streak(rect, tr, lane, t) {
            for (w, k) in [(2.2, 0.35), (1.0, 1.0)] {
                p.line_segment([tl, h], Stroke::new(w, Color32::from_rgba_unmultiplied(235, 240, 255, (a * k * 200.0) as u8)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_follow_milestones() {
        assert_eq!(tier(0), 0);
        assert_eq!(tier(99), 0);
        assert_eq!(tier(100), 1);
        assert_eq!(tier(10_000_000_000), 9);
        assert_eq!(tier(100_000_000_000), 10);
        assert_eq!(lanes(0), 0);
        assert!(lanes(9) > lanes(1));
        assert!(period(9) < period(1));
    }

    #[test]
    fn streaks_appear_and_stay_in_a_sane_area() {
        let r = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 900.0));
        assert!(streak(r, 0, 0, 3.0).is_none());
        let mut seen = 0;
        for i in 0..4000 {
            if let Some((h, _, a)) = streak(r, 5, 0, i as f32 * 0.05) {
                seen += 1;
                assert!((0.0..=1.0).contains(&a));
                assert!(h.x > -600.0 && h.x < 2200.0 && h.y > -100.0 && h.y < 1300.0);
            }
        }
        assert!(seen > 0);
        assert!(streak(r, 5, 0, f32::NAN).is_none());
    }
}
