//! Hole "mass" rings: thin faint rings around the hole, one more per lifetime Matter tier (prestige feel).
use egui::{Color32, Painter, Pos2, Stroke, Vec2};

/// Most rings drawn.
pub const MAX_RINGS: usize = 6;

/// Rings for a tier: one per tier, capped.
pub fn rings(tier: usize) -> usize { tier.min(MAX_RINGS) }

/// Radius of ring `k` in hole radii: stays between the disk and the 5H/WEEK labels (4.9).
pub fn radius(k: usize) -> f32 { 3.7 + k as f32 * 0.17 }

/// Draws the rings plus one slow orbiting bead per ring.
pub fn draw(p: &Painter, c: Pos2, rh: f32, lifetime: u64, t: f32) {
    let t = if t.is_finite() { t } else { 0.0 };
    for k in 0..rings(crate::ambient::tier(lifetime)) {
        let r = rh * radius(k);
        let a = 26 - k as u8 * 2;
        p.circle_stroke(c, r, Stroke::new(0.8, Color32::from_rgba_unmultiplied(255, 200, 150, a)));
        let ang = t * (0.12 + 0.03 * k as f32) * if k % 2 == 0 { 1.0 } else { -1.0 } + k as f32 * 1.9;
        p.circle_filled(c + Vec2::new(ang.cos(), ang.sin()) * r, 1.8, Color32::from_rgba_unmultiplied(255, 220, 180, 90));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings_grow_and_cap() {
        assert_eq!(rings(0), 0);
        assert_eq!(rings(3), 3);
        assert_eq!(rings(99), MAX_RINGS);
    }

    #[test]
    fn rings_are_spaced_outward() {
        for k in 1..MAX_RINGS { assert!(radius(k) > radius(k - 1)); }
        // faintest ring alpha must not underflow
        assert!(26 >= (MAX_RINGS as u8 - 1) * 2);
    }

    #[test]
    fn rings_stay_inside_labels() {
        for k in 0..MAX_RINGS { assert!(radius(k) < 4.8 && radius(k) > 3.0); }
    }
}
