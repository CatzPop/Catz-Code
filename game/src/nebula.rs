//! Nebula drift: slow coloured clouds behind the scene that multiply with the lifetime Matter tier.
use crate::paint::hu;
use egui::{Color32, Painter, Pos2, Rect, Vec2};

/// Clouds for a tier: none at tier 0, then one per two tiers (1..=5).
pub fn clouds(tier: usize) -> usize { if tier == 0 { 0 } else { (tier + 1).div_ceil(2) } }

/// Puffs per cloud.
const PUFFS: usize = 6;

/// One puff of cloud `c` at time `t`: (centre, radius, colour with low alpha). Pure and deterministic.
pub fn puff(rect: Rect, c: usize, i: usize, t: f32) -> (Pos2, f32, Color32) {
    let t = if t.is_finite() { t } else { 0.0 };
    let (cu, iu) = (c as u32, i as u32);
    let base = Vec2::new(0.1 + 0.8 * hu(cu, 101), 0.1 + 0.8 * hu(cu, 103));
    // the whole cloud slides slowly, puffs wobble around its centre
    let drift = Vec2::new((t * 0.02 + hu(cu, 107) * std::f32::consts::TAU).sin() * 0.05, (t * 0.015 + hu(cu, 109) * std::f32::consts::TAU).cos() * 0.04);
    let spread = rect.width().min(rect.height() * 1.6) * 0.09;
    let off = Vec2::new(hu(iu + 40 * cu, 113) - 0.5, hu(iu + 40 * cu, 127) - 0.5) * spread * 2.0;
    let wob = Vec2::new((t * 0.05 + iu as f32).sin(), (t * 0.04 + iu as f32 * 1.7).cos()) * spread * 0.15;
    let centre = rect.left_top() + Vec2::new(rect.width() * (base.x + drift.x), rect.height() * (base.y + drift.y)) + off + wob;
    let r = spread * (0.9 + 0.8 * hu(iu + 40 * cu, 131));
    let hue = hu(cu, 137);
    let col = if hue < 0.33 { (90, 60, 170) } else if hue < 0.66 { (50, 90, 170) } else { (150, 60, 120) };
    (centre, r, Color32::from_rgba_unmultiplied(col.0, col.1, col.2, 9))
}

/// Draws every cloud for the tier: a few big faint circles each.
pub fn draw(p: &Painter, rect: Rect, lifetime: u64, t: f32) {
    let tr = crate::ambient::tier(lifetime);
    for c in 0..clouds(tr) {
        for i in 0..PUFFS {
            let (pos, r, col) = puff(rect, c, i, t);
            p.circle_filled(pos, r, col);
            p.circle_filled(pos, r * 0.55, col);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clouds_grow_with_tier() {
        assert_eq!(clouds(0), 0);
        assert_eq!(clouds(1), 1);
        assert!(clouds(9) > clouds(2));
        assert!(clouds(9) <= 5);
    }

    #[test]
    fn puffs_stay_near_the_scene_and_never_nan() {
        let r = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 900.0));
        for c in 0..5 {
            for i in 0..PUFFS {
                for t in [0.0, 50.0, 5000.0, f32::NAN] {
                    let (p, rad, col) = puff(r, c, i, t);
                    assert!(p.x > -300.0 && p.x < 1900.0 && p.y > -300.0 && p.y < 1200.0, "{p:?}");
                    assert!(rad > 0.0 && rad.is_finite());
                    assert!(col.a() < 30);
                }
            }
        }
    }
}
