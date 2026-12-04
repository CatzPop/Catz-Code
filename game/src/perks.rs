// What bought upgrades look like on a star: Beacon rings, Observatory-bright lit steps, Shipyard escort ships.
use crate::look::*;
use egui::{Color32, Painter, Pos2, Stroke, Vec2};
use std::f32::consts::TAU;

/// Beacon: one pulsing ring per two levels (at least one from level 1), widening outwards from the star.
pub fn beacon_rings(p: &Painter, c: Pos2, col: Color32, level: u32, sc: f32, t: f32) {
    if level == 0 { return; }
    let n = level.div_ceil(2).min(5);
    for k in 0..n {
        let ph = ((t * 0.35 + k as f32 / n as f32) % 1.0).abs();
        let r = (24.0 + ph * 22.0 + k as f32 * 2.0) * sc.max(0.6);
        p.circle_stroke(c, r, Stroke::new(1.2, alpha(col, 0.5 * (1.0 - ph))));
    }
}

/// Observatory: how much bigger and brighter a lit step glows (1.0 at level 0).
pub fn step_glow(level: u32) -> f32 { 1.0 + level.min(crate::upgrades::MAX_LEVEL) as f32 * 0.12 }

/// Shipyard: one tiny escort ship per two levels circling the star outside the planet orbits.
pub fn escorts(p: &Painter, c: Pos2, col: Color32, level: u32, rings: usize, sc: f32, t: f32, salt: f32) {
    let n = (level / 2).min(5);
    let r = (34.0 + rings as f32 * 20.0 + 14.0) * sc;
    for k in 0..n {
        let a = t * 0.6 + salt + k as f32 * TAU / n as f32;
        let q = c + Vec2::new(a.cos() * r, a.sin() * r * 0.42);
        let dir = Vec2::new(-a.sin(), a.cos() * 0.42).normalized();
        let side = Vec2::new(-dir.y, dir.x);
        let s = 3.4 * sc.max(0.7);
        p.add(egui::Shape::convex_polygon(vec![q + dir * s * 1.6, q - dir * s + side * s * 0.8, q - dir * s * 0.4, q - dir * s - side * s * 0.8], alpha(col.lerp_to_gamma(Color32::WHITE, 0.5), 0.9), Stroke::NONE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glow_grows_with_level() { assert_eq!(step_glow(0), 1.0); assert!(step_glow(5) > step_glow(1)); assert_eq!(step_glow(99), step_glow(10)); }
}
