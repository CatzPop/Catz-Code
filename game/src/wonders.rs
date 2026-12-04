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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::Step;

    fn board(st: &[StepStatus]) -> Board { Board { steps: st.iter().enumerate().map(|(i, &s)| Step { id: i as u32 + 1, title: String::new(), status: s }).collect(), stage: None } }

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
        assert_eq!(apply(u64::MAX, 20, &mut rem) > 0, true);
    }
}
