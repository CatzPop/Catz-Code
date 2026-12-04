//! Free painting helpers of the scene (backdrop, star, planet ship, lanes, black hole, comms, tooltip, roster).
//! Pure drawing: no state of their own; `lib.rs` owns the animation state and calls these.
use super::*;

pub(crate) fn hash01(s: &str) -> f32 {
    let h = s.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    (h % 10007) as f32 / 10007.0
}

pub(crate) fn text(p: &Painter, at: Pos2, align: Align2, s: &str, font: FontId, col: Color32) -> Rect { p.text(at, align, s, font, col) }

/// `s` cut with "…" to fit `maxw` pixels.
pub(crate) fn fit(p: &Painter, s: &str, font: FontId, maxw: f32) -> String {
    let wid = |x: &str| p.layout_no_wrap(x.to_string(), font.clone(), Color32::WHITE).size().x;
    if wid(s) <= maxw { return s.to_string(); }
    let chars: Vec<char> = s.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi { let mid = (lo + hi + 1) / 2; if wid(&format!("{}…", chars[..mid].iter().collect::<String>().trim_end())) <= maxw { lo = mid; } else { hi = mid - 1; } }
    format!("{}…", chars[..lo].iter().collect::<String>().trim_end())
}

/// Deep-space backdrop: near-black with coloured nebulae and a fixed star field.
pub(crate) fn backdrop(p: &Painter, rect: Rect, lay: &Layout) {
    p.rect_filled(rect, 0.0, Color32::from_rgb(4, 3, 8));
    let (w, h) = (rect.width(), rect.height());
    let at = |x: f32, y: f32| rect.left_top() + Vec2::new(x * w, y * h);
    radial_glow(p, lay.hole, Vec2::splat(0.3 * w), Color32::from_rgb(0x5a, 0x1a, 0x08), 0.38);
    for (x, y, r, c) in [(0.14, 0.34, 0.25, 0x5b2a86), (0.7, 0.7, 0.28, 0x0f4c75), (0.63, 0.32, 0.25, 0x7a1f3d), (0.19, 0.72, 0.25, 0x114b5f)] {
        radial_glow(p, at(x, y), Vec2::splat(r * w), Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8), 0.3);
    }
    let mut seed = 12345u32;
    let mut r = || { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 8) as f32 / 16777216.0 };
    for _ in 0..((w * h / 3500.0) as usize).min(700) {
        let (x, y, z) = (r(), r(), 0.15 + r() * 0.85);
        let a = (0.35 + 0.65 * r()) * z;
        p.rect_filled(Rect::from_min_size(at(x, y), Vec2::splat(z * 1.8)), 0.0, Color32::from_rgba_unmultiplied(220, 230, 255, (a * 255.0) as u8));
    }
}

/// Faint ellipse an orbit sits on (flattened like the mockup: y * 0.42).
pub(crate) fn orbit(p: &Painter, c: Pos2, r: f32, col: Color32) {
    let pts: Vec<Pos2> = (0..=64).map(|i| { let a = TAU * i as f32 / 64.0; Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r * 0.42) }).collect();
    p.add(Shape::line(pts, Stroke::new(1.0, col)));
}

/// The project's star: glow, rays and a white-hot core.
pub(crate) fn star(p: &Painter, c: Pos2, col: Color32, sc: f32, t: f32) {
    let sr = 16.0 * sc;
    radial_glow(p, c, Vec2::splat(sr * 6.0), col, 0.45 + 0.05 * (t * 1.3 + c.x).sin());
    let mut m = Mesh::default();
    for k in 0..12 {
        let a = k as f32 * TAU / 12.0 + 0.3 + t * 0.1;
        let len = sr * (2.2 + ((k * 37) % 5) as f32 / 4.0) * (1.0 + 0.2 * (t * 1.7 + k as f32 * 2.1 + c.y).sin());
        let i = m.vertices.len() as u32;
        m.colored_vertex(c + Vec2::angled(a - 0.08) * sr, alpha(col, 0.25));
        m.colored_vertex(c + Vec2::angled(a) * len, alpha(col, 0.0));
        m.colored_vertex(c + Vec2::angled(a + 0.08) * sr, alpha(col, 0.25));
        m.add_triangle(i, i + 1, i + 2);
    }
    p.add(Shape::mesh(m));
    // Radial gradient core: white centre -> lighter tint -> project colour at the rim.
    let light = col.lerp_to_gamma(Color32::WHITE, 0.6);
    disc(p, c, sr, |f| if f < 0.45 { Color32::WHITE.lerp_to_gamma(light, f / 0.45) } else { light.lerp_to_gamma(col, (f - 0.45) / 0.55) });
}

/// Filled circle whose colour follows `col(f)` from the centre (f = 0) to the rim (f = 1).
pub(crate) fn disc(p: &Painter, c: Pos2, r: f32, col: impl Fn(f32) -> Color32) {
    const SEG: u32 = 40;
    const RINGS: u32 = 5;
    let mut m = Mesh::default();
    m.colored_vertex(c, col(0.0));
    for ring in 1..=RINGS {
        let f = ring as f32 / RINGS as f32;
        for i in 0..SEG { m.colored_vertex(c + Vec2::angled(TAU * i as f32 / SEG as f32) * r * f, col(f)); }
    }
    for i in 0..SEG { m.add_triangle(0, 1 + i, 1 + (i + 1) % SEG); }
    for ring in 0..RINGS - 1 {
        for i in 0..SEG {
            let j = (i + 1) % SEG;
            let (a0, a1, b0, b1) = (1 + ring * SEG + i, 1 + ring * SEG + j, 1 + (ring + 1) * SEG + i, 1 + (ring + 1) * SEG + j);
            m.add_triangle(a0, b0, a1);
            m.add_triangle(a1, b0, b1);
        }
    }
    p.add(Shape::mesh(m));
}

/// Offsets (dx, dy, fade 0..1) of the trail dots behind a ship of size `k` heading `heading`.
pub(crate) fn trail(k: f32, heading: f32) -> Vec<(f32, f32, f32)> {
    let (sn, cs) = heading.sin_cos();
    (1..=5).map(|i| { let a = i as f32 / 5.0; let d = -k * (1.0 + 2.2 * a); (d * cs, d * sn, a) }).collect()
}

/// A chat: a little cursor ship pointing along its orbit; glows blue while working, pink ring while it needs you, faded when finished.
pub(crate) fn planet(p: &Painter, c: Pos2, s: &ChatInfo, sc: f32, t: f32, appear: f32, heading: f32) {
    let pr = 6.5 * sc.max(0.7) * (0.4 + 0.6 * appear);
    let body = PLANET_COLS[(hash01(&s.id) * PLANET_COLS.len() as f32) as usize % PLANET_COLS.len()];
    let fade = if !s.live || s.level == Level::Done { 0.4 } else { 1.0 } * appear;
    match s.level {
        Level::Busy if s.live => radial_glow(p, c, Vec2::splat(pr * (3.8 + 0.4 * (t * 3.0 + hash01(&s.id) * TAU).sin())), tool_col(s.last_activity.as_deref()), 0.55 * appear),
        Level::You => {
            let u = (t * 1.2).fract();
            p.circle_stroke(c, pr + 3.0 + u * 14.0, Stroke::new(2.0, alpha(Color32::from_rgb(0xff, 0x4d, 0x6d), 0.9 * (1.0 - u))));
            radial_glow(p, c, Vec2::splat(pr * 3.5), YOU, 0.5 * appear);
            // Slow wide halo (about a 3 s breath) so a waiting chat reads from across the scene.
            let breath = 0.5 + 0.5 * (t * 2.1 + hash01(&s.id) * TAU).sin();
            radial_glow(p, c, Vec2::splat(pr * (6.0 + 3.0 * breath)), YOU, (0.12 + 0.2 * breath) * appear);
        }
        Level::Ready => radial_glow(p, c, Vec2::splat(pr * 3.0), OK, 0.35),
        Level::Failed => radial_glow(p, c, Vec2::splat(pr * 3.0), BAD, 0.45),
        _ => {}
    }
    let press = if s.live { crate::pressure::pressure(s.context_pct) } else { 0.0 };
    if press > 0.0 {
        // Dashed amber ring that turns and tightens a little as the context fills.
        let (r, n) = (pr + 4.5, 10);
        let pulse = 0.7 + 0.3 * (t * (2.0 + 4.0 * press)).sin();
        for i in 0..n {
            let a0 = t * 0.6 + TAU * i as f32 / n as f32;
            let pts: Vec<Pos2> = (0..=4).map(|k| { let a = a0 + 0.35 * k as f32 / 4.0; Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r) }).collect();
            p.add(Shape::line(pts, Stroke::new(1.0 + 1.2 * press, alpha(Color32::from_rgb(0xff, 0xb3, 0x47), (0.25 + 0.65 * press) * pulse * appear))));
        }
    }
    let (hi, lo) = (body.lerp_to_gamma(Color32::WHITE, 0.6), body.lerp_to_gamma(Color32::BLACK, 0.6));
    let (sn, cs) = heading.sin_cos();
    if s.live && matches!(s.level, Level::Busy | Level::You) {
        // Faint fading trail of dots behind the ship, along its heading.
        for (x, y, a) in trail(pr * 1.7, heading) { p.circle_filled(Pos2::new(c.x + x, c.y + y), pr * 0.28 * (1.0 - a * 0.6), alpha(body, 0.35 * (1.0 - a) * appear)); }
    }
    let k = pr * 1.7;
    let pt = |x: f32, y: f32| Pos2::new(c.x + (x * cs - y * sn) * k, c.y + (x * sn + y * cs) * k);
    let mut m = Mesh::default();
    for (x, y, col) in [(1.0, 0.0, hi), (-0.9, -0.75, body), (-0.45, 0.0, lo), (-0.9, 0.75, body)] { m.colored_vertex(pt(x, y), alpha(col, fade)); }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

/// Point where a lane from `from` meets the outer disk (on the disk's ellipse, toward the system).
pub(crate) fn disk_edge(lay: &Layout, from: Pos2) -> (Pos2, f32) {
    let a = ((from.y - lay.hole.y) / 0.28).atan2(from.x - lay.hole.x);
    let r = lay.rh * 3.4;
    (Pos2::new(lay.hole.x + a.cos() * r, lay.hole.y + a.sin() * r * 0.28), a)
}

/// Control point, end on the disk and its angle for the lane from a star at `s`.
pub(crate) fn lane_geom(lay: &Layout, s: Pos2) -> (Pos2, Pos2, f32) {
    let (e, a) = disk_edge(lay, s);
    (Pos2::new((s.x + e.x) / 2.0 + (s.y - e.y) * 0.3, (s.y + e.y) / 2.0 - (s.x - e.x) * 0.3), e, a)
}

pub(crate) fn bez(s: Pos2, ctrl: Pos2, e: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    Pos2::new(u * u * s.x + 2.0 * u * t * ctrl.x + t * t * e.x, u * u * s.y + 2.0 * u * t * ctrl.y + t * t * e.y)
}

/// Dashes of `dash` px with `gap` between, sliding along `pts` by `off` px (so the lane seems to flow toward its end).
pub(crate) fn flow_dashes(p: &Painter, pts: &[Pos2], stroke: Stroke, dash: f32, gap: f32, off: f32) {
    if pts.len() < 2 { return; }
    let mut cum = vec![0.0f32];
    for w in pts.windows(2) { cum.push(cum.last().copied().unwrap_or(0.0) + w[0].distance(w[1])); }
    let len = cum.last().copied().unwrap_or(0.0);
    let at = |d: f32| -> Pos2 {
        let i = cum.partition_point(|&c| c < d).clamp(1, pts.len() - 1);
        let f = ((d - cum[i - 1]) / (cum[i] - cum[i - 1]).max(1e-3)).clamp(0.0, 1.0);
        pts[i - 1].lerp(pts[i], f)
    };
    let period = dash + gap;
    let mut s0 = off.rem_euclid(period) - period;
    while s0 < len {
        let (a, b) = (s0.max(0.0), (s0 + dash).min(len));
        if b > a + 0.5 { p.add(Shape::line(vec![at(a), at((a + b) / 2.0), at(b)], stroke)); }
        s0 += period;
    }
}

/// Warp lane: a curved dashed route from a star to the disk, dashes flowing toward it; brighter and faster while a chat there is working.
pub(crate) fn lane(p: &Painter, lay: &Layout, s: Pos2, col: Color32, busy: bool, t: f32) {
    let (ctrl, e, _) = lane_geom(lay, s);
    let pts: Vec<Pos2> = (0..=32).map(|i| bez(s, ctrl, e, i as f32 / 32.0)).collect();
    p.add(Shape::line(pts.clone(), Stroke::new(if busy { 9.0 } else { 6.0 }, alpha(col, if busy { 0.26 + 0.06 * (t * 3.0).sin() } else { 0.14 }))));
    flow_dashes(p, &pts, Stroke::new(1.5, alpha(col, if busy { 0.8 } else { 0.5 })), 3.0, 9.0, t * if busy { 70.0 } else { 14.0 });
}

/// Band of an elliptical ring between angles `a0..a1` (radius `r`, width `w`, y squashed by `flat`); colour per angle.
pub(crate) fn band(p: &Painter, c: Pos2, r: f32, w: f32, flat: f32, a0: f32, a1: f32, col: impl Fn(f32) -> Color32) {
    const N: u32 = 48;
    let mut m = Mesh::default();
    for i in 0..=N {
        let a = a0 + (a1 - a0) * i as f32 / N as f32;
        let (cs, sn) = (a.cos(), a.sin());
        let k = col(a);
        m.colored_vertex(Pos2::new(c.x + cs * (r - w / 2.0), c.y + sn * (r - w / 2.0) * flat), k);
        m.colored_vertex(Pos2::new(c.x + cs * (r + w / 2.0), c.y + sn * (r + w / 2.0) * flat), k);
    }
    for i in 0..N { let v = i * 2; m.add_triangle(v, v + 1, v + 2); m.add_triangle(v + 1, v + 3, v + 2); }
    p.add(Shape::mesh(m));
}

/// The black hole: halo (weekly), accretion disk (5h usage), lensed light over the top, the shadow and its photon ring.
pub(crate) fn hole(p: &Painter, lay: &Layout, five: Option<f32>, week: Option<f32>, t: f32, fl: f32) {
    let (c, rh) = (lay.hole, lay.rh);
    let u = (five.unwrap_or(0.0) + fl * 0.25).min(1.0);
    // Flare: a pulsing white-hot halo and a ring that breathes outward.
    if fl > 0.01 {
        let pulse = 0.5 + 0.5 * (t * 3.0).sin();
        radial_glow(p, c, Vec2::splat(rh * (5.5 + 1.5 * pulse)), Color32::from_rgb(0xff, 0xc8, 0x80), 0.12 + 0.2 * fl * (0.6 + 0.4 * pulse));
        p.circle_stroke(c, rh * (1.9 + 0.9 * ((t * 0.7) % 1.0)), Stroke::new(1.5, alpha(Color32::from_rgb(0xff, 0xd8, 0xa0), 0.5 * fl * (1.0 - (t * 0.7) % 1.0))));
    }
    radial_glow(p, c, Vec2::splat(rh * 7.5), Color32::from_rgb(0x7a, 0x2a, 0x10), 0.3 + week.unwrap_or(0.0) * 0.35);
    radial_glow(p, c, Vec2::splat(rh * 4.6), Color32::from_rgb(0xff, 0x8c, 0x42), 0.16 + u * 0.25);
    const FLAT: f32 = 0.28;
    let shade = |r: f32| -> (u8, u8, u8) { if r < 1.8 { (255, 240, 200) } else if r < 2.6 { (255, 170, 80) } else if r < 3.4 { (240, 90, 40) } else { (170, 40, 90) } };
    // Disk bands from the inner edge out; brighter on the side turning toward you (left) and with more 5h usage.
    let disk = |back: bool| {
        for k in 0..14 {
            let rr = 1.3 + k as f32 * 0.24;
            let (r8, g8, b8) = shade(rr);
            let (a0, a1) = if back { (PI, TAU) } else { (0.0, PI) };
            band(p, c, rr * rh, rh * 0.3, FLAT, a0, a1, |a| {
                let dop = 1.0 + 0.7 * (a + 0.4).cos();
                let al = ((0.22 + 0.3 * (4.5 - rr) / 3.0) * dop * (0.55 + u * 0.6) * 0.7).min(1.0);
                Color32::from_rgba_unmultiplied(r8, g8, b8, (al * 255.0) as u8)
            });
        }
    };
    disk(true);
    let (back, front) = disk_particles(lay, u, t, &shade);
    p.add(Shape::mesh(back));
    // Light from the far side of the disk bent over and under the shadow.
    for k in 0..6 {
        let r2 = rh * (1.16 + k as f32 * 0.09);
        let a = ((0.3 - k as f32 * 0.042) * (0.6 + u * 0.6) * 2.2).min(1.0);
        let col = Color32::from_rgba_unmultiplied(255, 170 - k * 15, 90 - k * 10, (a * 255.0) as u8);
        arc(p, c, r2, PI * 1.02, PI * 0.96, Stroke::new(rh * 0.1, col));
        arc(p, c, r2 * 0.95, PI * 0.08, PI * 0.84, Stroke::new(rh * 0.05, col));
    }
    // The shadow: solid black, softening over the outer 10%.
    disc(p, c, rh * 1.1, |f| if f < 0.9 { Color32::BLACK } else { Color32::from_black_alpha(((1.0 - f) / 0.1 * 255.0).clamp(0.0, 255.0) as u8) });
    p.circle_stroke(c, rh * 1.02, Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 230, 190, 190)));
    disk(false);
    p.add(Shape::mesh(front));
}

/// The 5H / WEEK readouts beside the hole; drawn after the systems so lanes and ships never cover them.
pub(crate) fn hole_labels(p: &Painter, lay: &Layout, five: Option<f32>, week: Option<f32>, avoid: &[Rect]) {
    let (c, rh) = (lay.hole, lay.rh);
    let u = five.unwrap_or(0.0);
    let pct =|v: Option<f32>| v.map_or("—".to_string(), |v| format!("{}%", (v * 100.0).round() as i32));
    let (t5, tw) = (format!("5H {}", pct(five)), format!("WEEK {}", pct(week)));
    let back = Color32::from_rgba_unmultiplied(6, 6, 14, 190);
    let (w5, ww) = (t5.chars().count() as f32 * 6.8 + 8.0, tw.chars().count() as f32 * 6.8 + 8.0);
    let dy5 = dodge_y(Rect::from_center_size(c + Vec2::new(-rh * 4.9 - w5 / 2.0 + 3.0, 0.0), Vec2::new(w5, 16.0)), avoid);
    let dyw = dodge_y(Rect::from_center_size(c + Vec2::new(rh * 4.9 + ww / 2.0 - 3.0, 0.0), Vec2::new(ww, 16.0)), avoid);
    p.rect_filled(Rect::from_center_size(c + Vec2::new(-rh * 4.9 - w5 / 2.0 + 3.0, dy5), Vec2::new(w5, 16.0)), 4.0, back);
    p.rect_filled(Rect::from_center_size(c + Vec2::new(rh * 4.9 + ww / 2.0 - 3.0, dyw), Vec2::new(ww, 16.0)), 4.0, back);
    text(p, c + Vec2::new(-rh * 4.9, dy5), Align2::RIGHT_CENTER, &t5, FontId::monospace(11.0), if u >= 0.8 { BAD } else { WARM });
    text(p, c + Vec2::new(rh * 4.9, dyw), Align2::LEFT_CENTER, &tw, FontId::monospace(11.0), ASK);
}

/// Vertical shift (0 when free) that moves `r` off every rect in `avoid`: tries up/down in 6 px steps, smallest move first.
pub(crate) fn dodge_y(r: Rect, avoid: &[Rect]) -> f32 {
    let hit = |dy: f32| avoid.iter().any(|a| r.translate(Vec2::new(0.0, dy)).intersects(a.expand(2.0)));
    if !hit(0.0) { return 0.0; }
    for k in 1..=12 {
        let d = k as f32 * 6.0;
        if !hit(-d) { return -d; }
        if !hit(d) { return d; }
    }
    0.0
}

/// Upward-only shift (0 or negative) that moves `r` off every rect in `avoid`: 6 px steps, up to 12 steps; 0 when none is free.
pub(crate) fn lift_above(r: Rect, avoid: &[Rect]) -> f32 {
    (0..=12).map(|k| -(k as f32) * 6.0).find(|&dy| !avoid.iter().any(|a| r.translate(Vec2::new(0.0, dy)).intersects(a.expand(2.0)))).unwrap_or(0.0)
}

/// Cheap hash of (k, salt) -> 0..1.
pub(crate) fn hu(k: u32, salt: u32) -> f32 {
    let mut x = k.wrapping_mul(0x9E37_79B1) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15; x = x.wrapping_mul(0x2C1B_3C6D); x ^= x >> 12; x = x.wrapping_mul(0x297A_2D39); x ^= x >> 15;
    (x & 0xFFFF) as f32 / 65535.0
}

/// Specks orbiting in the accretion disk (inner ones faster, more of them with more 5h usage): two meshes, the far half (drawn
/// under the shadow) and the near half (over it).
pub(crate) fn disk_particles(lay: &Layout, u: f32, t: f32, shade: &dyn Fn(f32) -> (u8, u8, u8)) -> (Mesh, Mesh) {
    let (c, rh) = (lay.hole, lay.rh);
    let (mut back, mut front) = (Mesh::default(), Mesh::default());
    let n = 140 + (u * 200.0) as u32;
    let scale = (rh / 40.0).clamp(0.6, 1.6);
    for k in 0..n {
        let rr = 1.25 + hu(k, 1).powf(1.3) * 3.0;
        let w = 1.5 * rr.powf(-1.5) * (0.7 + u * 0.8);
        let a = hu(k, 2) * TAU + t * w;
        let (cs, sn) = (a.cos(), a.sin());
        let q = Pos2::new(c.x + cs * rr * rh, c.y + sn * rr * rh * 0.28);
        let (r8, g8, b8) = shade(rr);
        let dop = 1.0 + 0.7 * (a + 0.4).cos();
        let al = ((0.3 + 0.5 * hu(k, 4)) * dop * (0.5 + u * 0.6) * (1.0 - ((rr - 3.6) / 0.7).clamp(0.0, 1.0))).clamp(0.0, 1.0);
        let h = (0.7 + hu(k, 3) * 1.4) * scale;
        let m = if sn < 0.0 { &mut back } else { &mut front };
        let i = m.vertices.len() as u32;
        let col = Color32::from_rgba_unmultiplied(r8, g8, b8, (al * 255.0) as u8);
        for d in [Vec2::new(-h * 1.4, -h), Vec2::new(h * 1.4, -h), Vec2::new(h * 1.4, h), Vec2::new(-h * 1.4, h)] { m.colored_vertex(q + d, col); }
        m.add_triangle(i, i + 1, i + 2);
        m.add_triangle(i, i + 2, i + 3);
    }
    (back, front)
}

/// Colour of the tool a chat is running ("Running Edit: ..."): edits warm, shell purple, web teal, subagents pink, the rest blue.
pub(crate) fn tool_col(act: Option<&str>) -> Color32 {
    let Some(rest) = act.and_then(|a| a.strip_prefix("Running ")) else { return BUSY };
    match rest.split(|c: char| c == ':' || c.is_whitespace()).next().unwrap_or("").to_lowercase().as_str() {
        "edit" | "write" | "multiedit" | "notebookedit" => WARM,
        "bash" | "powershell" => PURPLE,
        "webfetch" | "websearch" => Color32::from_rgb(0x3d, 0xd6, 0xd0),
        "task" | "agent" => ASK,
        _ => BUSY,
    }
}

/// Small painted "radio" mark (emoji draw flat grey here).
pub(crate) fn beacon(p: &Painter, c: Pos2, col: Color32) {
    p.circle_filled(c, 2.5, col);
    p.circle_stroke(c, 5.0, Stroke::new(1.2, alpha(col, 0.6)));
}

/// Chats with activity for the comms log: failed and needs-you first, each group newest first.
pub(crate) fn comms_order<'a>(chats: &'a [Chat<'a>]) -> Vec<&'a Chat<'a>> {
    let mut v: Vec<&Chat> = chats.iter().filter(|c| c.s.last_ts > 0.0).collect();
    let rank = |l: Level| match l { Level::Failed => 0, Level::You => 1, _ => 2 };
    v.sort_by(|a, b| rank(a.s.level).cmp(&rank(b.s.level)).then(b.s.last_ts.partial_cmp(&a.s.last_ts).unwrap_or(std::cmp::Ordering::Equal)));
    v
}

/// Comms header: "COMMS", plus how many chats need you, or how many are busy when none need you.
pub(crate) fn comms_title(need: usize, busy: usize) -> String {
    if need > 0 { format!("COMMS · {need} need you") } else if busy > 0 { format!("COMMS · {busy} busy") } else { "COMMS".into() }
}

/// Merge identical lines (same text and colour) into one with an " x<n>" suffix; the newest time (first seen) stays.
pub(crate) fn collapse_repeats(order: Vec<(f64, String, Color32, Color32)>) -> Vec<(f64, String, Color32, Color32)> {
    let mut out: Vec<(f64, String, Color32, Color32, usize)> = vec![];
    for (ts, line, col, sys) in order {
        if let Some(e) = out.iter_mut().find(|e| e.1 == line && e.2 == col) { e.4 += 1; } else { out.push((ts, line, col, sys, 1)); }
    }
    out.into_iter().map(|(ts, line, col, sys, n)| (ts, if n > 1 { format!("{line} x{n}") } else { line }, col, sys)).collect()
}

/// Comms log: failed / needs-you chats on top, then newest first: what each chat did last.
/// Returns each drawn row as (rect, full line, shown line, colour) so the caller can tooltip the cut ones.
pub(crate) fn comms(p: &Painter, r: Rect, chats: &[Chat], systems: &[System], notes: &[(f64, String)]) -> Vec<(Rect, String, String, Color32, Option<String>)> {
    let mut rows = vec![];
    // Session id per chat line, to find the chat a (possibly collapsed "xN") row belongs to.
    let ids: Vec<(String, String)> = comms_order(chats).into_iter().map(|ch| {
        let what = ch.s.last_activity.as_deref().filter(|a| !a.is_empty()).unwrap_or(&ch.s.label);
        (format!("{}: {}", ch.s.name, what), ch.s.id.clone())
    }).collect();
    p.rect(r, CornerRadius::same(10), PANEL_BG, Stroke::new(1.0, PANEL_BD), egui::StrokeKind::Inside);
    beacon(p, r.left_top() + Vec2::new(18.0, 18.0), WARM);
    text(p, r.left_top() + Vec2::new(30.0, 18.0), Align2::LEFT_CENTER, &comms_title(chats.iter().filter(|c| c.s.level == Level::You).count(), chats.iter().filter(|c| c.s.level == Level::Busy).count()), FontId::monospace(11.0), WARM);
    // (time, line, text colour, side mark colour)
    let order: Vec<(f64, String, Color32, Color32)> = comms_order(chats).into_iter().map(|ch| {
        let s = ch.s;
        let col = match s.level { Level::You => ASK, Level::Failed => BAD, Level::Ready => OK, _ if !s.live => DIMV, _ => Color32::from_rgb(0xd8, 0xc8, 0xdc) };
        let what = s.last_activity.as_deref().filter(|a| !a.is_empty()).unwrap_or(&s.label);
        (s.last_ts, format!("{}: {}", s.name, what), col, ch.sys.map_or(DIM, |i| systems[i].color))
    }).collect();
    let gold = Color32::from_rgb(255, 210, 90);
    let now = now_ms();
    let mut order = collapse_repeats(order);
    for (ts, line) in notes.iter().filter(|(ts, _)| now - ts < 600_000.0) { order.insert(0, (*ts, line.clone(), gold, gold)); }
    let fits = (((r.height() - 44.0) / 16.0).floor().max(1.0)) as usize;
    order.truncate(fits);
    let mut y = r.top() + 38.0;
    if order.is_empty() { text(p, Pos2::new(r.left() + 12.0, y), Align2::LEFT_TOP, "quiet out there", FontId::monospace(11.0), DIMV); }
    for (ts, what, col, sys_col) in order {
        if y + 14.0 > r.bottom() - 6.0 { break; }
        let when = ago(ts).replace(" ago", "");
        let line = format!("{when:>8} {what}");
        if col == ASK {
            let k = 0.5 + 0.5 * (p.ctx().input(|i| i.time) as f32 * 3.0).sin();
            p.rect_filled(Rect::from_min_size(Pos2::new(r.left() + 6.0, y), Vec2::new(r.width() - 12.0, 15.0)), 3.0, Color32::from_rgba_unmultiplied(ASK.r(), ASK.g(), ASK.b(), (14.0 + 34.0 * k) as u8));
        }
        p.rect_filled(Rect::from_min_size(Pos2::new(r.left() + 8.0, y + 2.0), Vec2::new(2.0, 10.0)), 1.0, sys_col);
        let shown = fit(p, &line, FontId::monospace(11.0), r.width() - 24.0);
        text(p, Pos2::new(r.left() + 14.0, y), Align2::LEFT_TOP, &shown, FontId::monospace(11.0), col);
        let id = ids.iter().find(|(l, _)| what == *l || what.strip_prefix(l.as_str()).is_some_and(|t| t.starts_with(" x"))).map(|(_, id)| id.clone());
        rows.push((Rect::from_min_size(Pos2::new(r.left() + 8.0, y), Vec2::new(r.width() - 16.0, 16.0)), line, shown, col, id));
        y += 16.0;
    }
    rows
}

/// Painted tooltip box near `at` (kept inside `bounds`): one line per entry.
pub(crate) fn tooltip(p: &Painter, at: Pos2, bounds: Rect, lines: &[(String, FontId, Color32)]) {
    let lines: Vec<(String, FontId, Color32)> = lines.iter().map(|(s, f, c)| (fit(p, s, f.clone(), 300.0), f.clone(), *c)).collect();
    let w = lines.iter().map(|(s, f, _)| text_w(p, s, f.clone())).fold(0.0, f32::max) + 20.0;
    let h = lines.iter().map(|(_, f, _)| f.size + 5.0).sum::<f32>() + 14.0;
    let mut r = Rect::from_min_size(at + Vec2::new(16.0, 14.0), Vec2::new(w, h));
    if r.right() > bounds.right() - 6.0 { r = r.translate(Vec2::new(-(w + 28.0), 0.0)); }
    if r.bottom() > bounds.bottom() - 6.0 { r = r.translate(Vec2::new(0.0, -(h + 24.0))); }
    p.rect(r, CornerRadius::same(8), Color32::from_rgba_unmultiplied(12, 8, 16, 240), Stroke::new(1.0, PANEL_BD), egui::StrokeKind::Inside);
    let mut y = r.top() + 7.0;
    for (s, f, c) in &lines { let sz = f.size; text(p, Pos2::new(r.left() + 10.0, y), Align2::LEFT_TOP, s, f.clone(), *c); y += sz + 5.0; }
}

/// Rect of roster cell `i` when there are `n_chats` chats.
fn card_cell(lay: &Layout, n_chats: usize, i: usize) -> Rect {
    let per_row = lay.roster_cols.min(n_chats.max(1));
    let row_w = per_row as f32 * (lay.card_w + CARD_GAP) - CARD_GAP;
    let x0 = lay.roster.center().x - row_w / 2.0;
    Rect::from_min_size(Pos2::new(x0 + (i % lay.roster_cols) as f32 * (lay.card_w + CARD_GAP), lay.roster.top() + (i / lay.roster_cols) as f32 * (CARD_H + CARD_GAP)), Vec2::new(lay.card_w, CARD_H))
}

/// The "+N more" card: its rect and the index of the first chat it hides (None when every chat has a card).
pub(crate) fn more_card(lay: &Layout, n_chats: usize) -> Option<(Rect, usize)> {
    let cap = lay.roster_rows * lay.roster_cols;
    if cap == 0 || n_chats <= cap { return None; }
    Some((card_cell(lay, n_chats, cap - 1), cap - 1))
}

/// Chat cards along the bottom (most urgent first); a "+N more" card when they don't all fit. Returns each card's rect and chat index.
pub(crate) fn roster(p: &Painter, lay: &Layout, chats: &[Chat], systems: &[System], t: f32, selected: Option<&str>, finished: &std::collections::HashMap<String, f32>) -> Vec<(Rect, usize)> {
    let mut out = vec![];
    if lay.roster_rows == 0 { return out; }
    let cap = lay.roster_rows * lay.roster_cols;
    let more = chats.len().saturating_sub(cap);
    let n = if more > 0 { cap - 1 } else { chats.len() };
    let cell = |i: usize| card_cell(lay, chats.len(), i);
    for (i, ch) in chats.iter().take(n).enumerate() {
        let r = cell(i);
        out.push((r, i));
        let s = ch.s;
        let pc = ch.sys.map_or(DIM, |k| systems[k].color);
        let wait = s.level == Level::You;
        let warn = wait && (t * 4.0).sin() > 0.0;
        let open = selected == Some(s.id.as_str());
        p.rect(r, CornerRadius::same(8), if warn { Color32::from_rgba_unmultiplied(80, 10, 25, 217) } else { PANEL_BG },
            if open { Stroke::new(2.0, white(0.9)) } else { Stroke::new(1.0, if wait { ASK } else { alpha(pc, 0.5) }) }, egui::StrokeKind::Inside);
        p.rect_filled(Rect::from_min_size(r.left_top(), Vec2::new(4.0, CARD_H)), CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, pc);
        let proj = ch.sys.map_or("", |k| systems[k].name.as_str());
        let name_w = text_w(p, &s.name, bold(12.0));
        let pw = tag_width(r.width(), name_w, text_w(p, proj, semibold(9.5)));
        let proj = fit(p, proj, semibold(9.5), pw);
        text(p, Pos2::new(r.right() - 8.0, r.top() + 11.0), Align2::RIGHT_CENTER, &proj, semibold(9.5), pc);
        text(p, Pos2::new(r.left() + 12.0, r.top() + 11.0), Align2::LEFT_CENTER, &fit(p, &s.name, bold(12.0), r.width() - 26.0 - pw), bold(12.0), Color32::WHITE);
        if finished.get(&s.id).is_some_and(|&t0| t >= t0 && t - t0 < 60.0) { p.circle_filled(Pos2::new(r.right() - 9.0, r.bottom() - 9.0), 3.5, Color32::from_rgb(0xff, 0xd2, 0x4a)); }
        let (line, col) = match s.level {
            Level::You => ("HOLDING ORBIT · needs you".to_string(), ASK),
            Level::Busy if s.live => (s.last_activity.clone().unwrap_or_else(|| s.label.clone()), BUSY.lerp_to_gamma(Color32::WHITE, 0.25)),
            Level::Failed => (s.label.clone(), BAD),
            Level::Ready => ("DORMANT · done".to_string(), STEP),
            _ => ("DORMANT".to_string(), DIMV),
        };
        text(p, Pos2::new(r.left() + 12.0, r.top() + 28.0), Align2::LEFT_CENTER, &fit(p, &line, FontId::monospace(10.0), r.width() - 20.0), FontId::monospace(10.0), col);
        text(p, Pos2::new(r.left() + 12.0, r.top() + 45.0), Align2::LEFT_CENTER, "ENERGY", FontId::monospace(8.5), DIMV);
        let m = Rect::from_min_size(Pos2::new(r.left() + 54.0, r.top() + 42.0), Vec2::new(r.width() - 66.0, 6.0));
        p.rect_filled(m, 3.0, white(0.08));
        if let Some(ctx) = s.context_pct {
            let left = (1.0 - ctx as f32 / 100.0).clamp(0.0, 1.0);
            if left > 0.0 { gradient_rrect(p, Rect::from_min_size(m.min, Vec2::new((m.width() * left).max(6.0), 6.0)), 3.0, PURPLE, WARM); }
        }
    }
    if more > 0 {
        let r = cell(n);
        p.rect(r, CornerRadius::same(8), PANEL_BG, Stroke::new(1.0, PANEL_BD), egui::StrokeKind::Inside);
        text(p, r.center(), Align2::CENTER_CENTER, &format!("+{} more", more + 1), bold(13.0), TEXT);
    }
    out
}

/// Width the project tag may take on a roster card: the chat name keeps its room first, the tag never drops below a quarter card.
pub(crate) fn tag_width(card_w: f32, name_w: f32, tag_w: f32) -> f32 { tag_w.min((card_w - 26.0 - name_w).max(card_w * 0.25)) }

pub(crate) fn text_w(p: &Painter, s: &str, font: FontId) -> f32 { p.layout_no_wrap(s.to_string(), font, Color32::WHITE).size().x }

#[cfg(test)]
mod tests;
