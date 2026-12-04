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

/// Relay: how many relay nodes show on a star (one per three levels, at least one from level 1, at most 4).
pub fn relay_nodes(level: u32) -> u32 { if level == 0 { 0 } else { level.div_ceil(3).min(4) } }

/// Relay: small diamond nodes on a faint steep ring around the star, turning against the escorts.
pub fn relay(p: &Painter, c: Pos2, col: Color32, level: u32, rings: usize, sc: f32, t: f32, salt: f32) {
    let n = relay_nodes(level);
    if n == 0 { return; }
    let rx = (34.0 + rings as f32 * 20.0 + 24.0) * sc;
    let ry = rx * 0.75;
    let pts: Vec<Pos2> = (0..48).map(|i| { let a = i as f32 / 48.0 * TAU; c + Vec2::new(a.cos() * rx * 0.55, a.sin() * ry) }).collect();
    p.add(egui::Shape::closed_line(pts, Stroke::new(0.8, alpha(col, 0.16))));
    for k in 0..n {
        let a = -t * 0.45 + salt + k as f32 * TAU / n as f32;
        let q = c + Vec2::new(a.cos() * rx * 0.55, a.sin() * ry);
        let s = 3.0 * sc.max(0.7);
        let glow = 0.6 + 0.4 * (t * 2.0 + k as f32 * 1.7).sin();
        p.circle_filled(q, s * 2.2, alpha(col, 0.12 * glow));
        p.add(egui::Shape::convex_polygon(vec![q + Vec2::new(0.0, -s), q + Vec2::new(s, 0.0), q + Vec2::new(0.0, s), q + Vec2::new(-s, 0.0)], alpha(col.lerp_to_gamma(Color32::WHITE, 0.6), 0.9), Stroke::NONE));
    }
}

/// Prestige: true when every system-scoped upgrade is at max level on this system.
pub fn maxed(save: &crate::save::Save, path: &str) -> bool {
    let mut any = false;
    for u in crate::upgrades::of_scope(crate::upgrades::Scope::System) { any = true; if save.level(path, u.key) < crate::upgrades::MAX_LEVEL { return false; } }
    any
}

/// Prestige: small gold crown floating above a fully upgraded star.
pub fn crown(p: &Painter, c: Pos2, sc: f32, t: f32) {
    let s = 6.0 * sc.max(0.7);
    let base = c + Vec2::new(0.0, -22.0 * sc.max(0.7) + (t * 1.5).sin() * 1.0);
    let gold = Color32::from_rgb(255, 207, 90);
    p.circle_filled(base, s * 2.4, alpha(gold, 0.10));
    let pts = vec![base + Vec2::new(-s, s * 0.6), base + Vec2::new(-s, -s * 0.5), base + Vec2::new(-s * 0.5, 0.0), base + Vec2::new(0.0, -s * 0.8), base + Vec2::new(s * 0.5, 0.0), base + Vec2::new(s, -s * 0.5), base + Vec2::new(s, s * 0.6)];
    p.add(egui::Shape::convex_polygon(pts, alpha(gold, 0.95), Stroke::new(0.8, alpha(Color32::WHITE, 0.6))));
}

/// Telescope: how many dim far stars it reveals around each star (2 per level, up to 20).
pub fn telescope_stars(level: u32) -> u32 { (level.min(crate::upgrades::MAX_LEVEL) * 2).min(20) }

/// Telescope: faint twinkling dots in a wide halo far outside the planet orbits, joined by hairlines like a constellation.
pub fn telescope(p: &Painter, c: Pos2, col: Color32, level: u32, sc: f32, t: f32, salt: f32) {
    let n = telescope_stars(level);
    if n == 0 { return; }
    let mut prev: Option<Pos2> = None;
    for k in 0..n {
        let f = k as f32;
        let a = salt + f * 2.399; // golden angle spread
        let r = (120.0 + (f * 37.0) % 90.0) * sc.max(0.6);
        let q = c + Vec2::new(a.cos() * r, a.sin() * r * 0.6);
        let tw = 0.5 + 0.5 * (t * 1.3 + f * 2.1).sin();
        if let Some(pq) = prev { if k % 3 != 0 { p.line_segment([pq, q], Stroke::new(0.6, alpha(col, 0.07))); } }
        p.circle_filled(q, 1.1 * sc.max(0.7), alpha(col.lerp_to_gamma(Color32::WHITE, 0.5), 0.18 + 0.22 * tw));
        prev = Some(q);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relay_nodes_scale_and_cap() { assert_eq!(relay_nodes(0), 0); assert_eq!(relay_nodes(1), 1); assert_eq!(relay_nodes(4), 2); assert_eq!(relay_nodes(10), 4); }
    #[test]
    fn telescope_stars_scale_and_cap() { assert_eq!(telescope_stars(0), 0); assert_eq!(telescope_stars(3), 6); assert_eq!(telescope_stars(99), 20); }
    #[test]
    fn maxed_needs_every_system_upgrade() {
        let mut s = crate::save::Save::default();
        assert!(!maxed(&s, "p"));
        for u in crate::upgrades::of_scope(crate::upgrades::Scope::System) { s.set_level("p", u.key, crate::upgrades::MAX_LEVEL); }
        assert!(maxed(&s, "p"));
        s.set_level("p", "relay", 9);
        assert!(!maxed(&s, "p"));
    }
    #[test]
    fn glow_grows_with_level() { assert_eq!(step_glow(0), 1.0); assert!(step_glow(5) > step_glow(1)); assert_eq!(step_glow(99), step_glow(10)); }
}
