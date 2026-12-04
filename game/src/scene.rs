//! Per-frame drawing of the scene: token/ping/burst effects, one star system with its orbits, and the project -> system grouping.
use super::*;

impl GameView {
    /// Token packets, ping rings and step bursts, drawn over the finished scene.
    pub(crate) fn effects(&mut self, p: &Painter, lay: &Layout, t: f32) {
        self.fx.retain(|f| t - f.t0 < match f.kind { FxKind::Packet { .. } => 3.0, FxKind::Ring { .. } => 1.9, FxKind::Burst { .. } => 4.0, FxKind::Gain { .. } => 2.2, FxKind::Done { .. } => 1.4, FxKind::Pulse { .. } => 2.6, FxKind::Meteors { .. } => meteor::SHOW });
        self.born.retain(|_, b| t - *b < 2.0);
        let sc = lay.sc.max(0.7);
        for f in &self.fx {
            let age = t - f.t0;
            if age < 0.0 { continue; }
            match &f.kind {
                FxKind::Packet { path, col } => {
                    let Some(&s) = self.star_at.get(path) else { continue };
                    let (ctrl, e, a) = lane_geom(lay, s);
                    // 62% of the trip along the lane, then a spiral (1.5 turns) down onto the shadow.
                    let at = |u: f32| -> Pos2 {
                        let u = u.clamp(0.0, 1.0);
                        if u < 0.62 { bez(s, ctrl, e, (u / 0.62).powf(1.2)) } else {
                            let v = (u - 0.62) / 0.38;
                            let (th, r) = (a + v * TAU * 1.5, lay.rh * (3.4 + (0.7 - 3.4) * v.powf(0.8)));
                            Pos2::new(lay.hole.x + th.cos() * r, lay.hole.y + th.sin() * r * 0.28)
                        }
                    };
                    let u = age / 3.0;
                    let fade = (1.0 - ((u - 0.9) / 0.1).clamp(0.0, 1.0)) * (u / 0.05).min(1.0);
                    let size = if u > 0.62 { 1.0 - (u - 0.62) / 0.38 * 0.7 } else { 1.0 };
                    for k in (0..6).rev() {
                        let q = at(u - k as f32 * 0.013);
                        let f2 = 1.0 - k as f32 / 6.0;
                        p.circle_filled(q, (2.6 * sc * f2 + 0.6) * size, alpha(*col, 0.85 * f2 * fade));
                    }
                    radial_glow(p, at(u), Vec2::splat(12.0 * sc * size), *col, 0.5 * fade);
                    p.circle_filled(at(u), 1.6 * size, alpha(Color32::WHITE, fade));
                }
                FxKind::Ring { sid, col } => {
                    let Some(&c) = self.planet_at.get(sid) else { continue };
                    for i in 0..3 {
                        let a = age - i as f32 * 0.25;
                        if !(0.0..1.2).contains(&a) { continue; }
                        let u = a / 1.2;
                        p.circle_stroke(c, (6.0 + 30.0 * (1.0 - (1.0 - u) * (1.0 - u))) * sc, Stroke::new(2.0 - u, alpha(*col, 0.9 * (1.0 - u))));
                    }
                }
                FxKind::Done { sid } => {
                    let Some(&c) = self.planet_at.get(sid) else { continue };
                    let u = (age / 1.4).clamp(0.0, 1.0);
                    let gold = Color32::from_rgb(0xff, 0xd7, 0x7a);
                    for k in 0..10u32 {
                        let ang = TAU * k as f32 / 10.0 + hu(k, 3) * 0.4;
                        let r = (5.0 + (14.0 + 22.0 * hu(k, 4)) * (1.0 - (1.0 - u) * (1.0 - u))) * sc;
                        let q = c + Vec2::new(ang.cos(), ang.sin()) * r;
                        p.circle_filled(q, (2.2 * (1.0 - u) + 0.5) * sc, alpha(gold, 0.95 * (1.0 - u)));
                    }
                }
                FxKind::Pulse { path } => {
                    let Some(&c) = self.star_at.get(path) else { continue };
                    let gold = Color32::from_rgb(0xff, 0xd7, 0x7a);
                    for i in 0..2 {
                        let a = age - i as f32 * 0.5;
                        if !(0.0..2.0).contains(&a) { continue; }
                        let u = a / 2.0;
                        p.circle_stroke(c, (20.0 + 110.0 * (1.0 - (1.0 - u) * (1.0 - u))) * sc, Stroke::new(3.0 * (1.0 - u) + 0.5, alpha(gold, 0.9 * (1.0 - u))));
                    }
                }
                FxKind::Meteors { path } => {
                    let Some(&c) = self.star_at.get(path) else { continue };
                    for k in 0..7u32 {
                        let a = age - hu(k, 7) * 1.2;
                        if !(0.0..1.0).contains(&a) { continue; }
                        let head = c + Vec2::new(-90.0 + 230.0 * a + 30.0 * hu(k, 8), -80.0 + 190.0 * a + 70.0 * (hu(k, 9) - 0.5)) * sc;
                        let fade = 1.0 - a;
                        for j in 0..6 {
                            let q = head - Vec2::new(230.0, 190.0).normalized() * (j as f32 * 5.0 * sc);
                            p.circle_filled(q, (2.0 - j as f32 * 0.28).max(0.5) * sc, alpha(Color32::from_rgb(210, 230, 255), 0.9 * fade * (1.0 - j as f32 / 6.0)));
                        }
                    }
                }
                FxKind::Gain { n } => {
                    let ta = (age / 0.25).min(1.0) * (1.0 - ((age - 1.4) / 0.8).clamp(0.0, 1.0));
                    let mut at = lay.hole + Vec2::new(0.0, -lay.rh * 1.6 - age * 22.0 * sc);
                    let s = format!("+{n}");
                    // Slide sideways off any system caption it would cover.
                    let hw = text_w(p, &s, bold(15.0)) / 2.0 + 2.0;
                    for _ in 0..3 {
                        let r = Rect::from_min_max(Pos2::new(at.x - hw, at.y - 18.0), Pos2::new(at.x + hw, at.y));
                        let Some(cap) = self.captions.iter().find(|c| c.intersects(r)) else { break };
                        at.x = if at.x < cap.center().x { cap.left() - hw - 4.0 } else { cap.right() + hw + 4.0 };
                    }
                    // Still on a caption after sliding (crowded row): move it up or down instead.
                    at.y += dodge_y(Rect::from_min_max(Pos2::new(at.x - hw, at.y - 18.0), Pos2::new(at.x + hw, at.y)), &self.captions);
                    text(p, at + Vec2::new(1.0, 1.0), Align2::CENTER_BOTTOM, &s, bold(15.0), alpha(Color32::BLACK, 0.8 * ta));
                    text(p, at, Align2::CENTER_BOTTOM, &s, bold(15.0), alpha(Color32::from_rgb(255, 190, 90), ta));
                }
                FxKind::Burst { path, step, title } => {
                    let Some(&c) = self.step_at.get(&(path.clone(), *step)).or_else(|| self.star_at.get(path)) else { continue };
                    let u = (age / 1.6).min(1.0);
                    if u < 1.0 {
                        radial_glow(p, c, Vec2::splat(46.0 * sc * (0.4 + u)), STEP, 0.6 * (1.0 - u));
                        p.circle_stroke(c, 4.0 + 34.0 * sc * u, Stroke::new(1.5, alpha(STEP, 0.8 * (1.0 - u))));
                        for k in 0..18u32 {
                            let (ang, spd) = (TAU * k as f32 / 18.0 + hu(k, 5) * 0.3, 0.55 + hu(k, 6) * 0.45);
                            let d = (1.0 - (1.0 - u) * (1.0 - u)) * 58.0 * sc * spd;
                            p.circle_filled(c + Vec2::angled(ang) * d, 1.8 * (1.0 - u * 0.6), alpha(if k % 3 == 0 { Color32::WHITE } else { STEP }, 1.0 - u));
                        }
                    }
                    let ta = (age / 0.3).min(1.0) * (1.0 - ((age - 3.0) / 1.0).clamp(0.0, 1.0));
                    let at = c + Vec2::new(0.0, -16.0 * sc - (age * 6.0).min(14.0));
                    let name = fit(p, title, bold(12.0), 260.0);
                    text(p, at + Vec2::new(1.0, 1.0), Align2::CENTER_BOTTOM, &name, bold(12.0), alpha(Color32::BLACK, 0.8 * ta));
                    text(p, at, Align2::CENTER_BOTTOM, &name, bold(12.0), alpha(STEP, ta));
                }
            }
        }
    }

    pub(crate) fn system(&mut self, p: &Painter, lay: &Layout, c: Pos2, sys: &System, chats: &[Chat], t: f32, dt: f32) {
        let sc = lay.sc;
        self.star_at.insert(sys.path.clone(), c);
        let col = sys.color;
        // Constellation over the star.
        let mut pending_title: Option<(Pos2, f32, f32, String)> = None;
        let mut dots: Vec<Pos2> = Vec::new();
        let mut lit_label = format!("{} chat{}", sys.chats.len(), if sys.chats.len() == 1 { "" } else { "s" });
        if let Some(b) = sys.board.filter(|b| !b.steps.is_empty()) {
            let n = b.steps.len();
            let next = b.steps.iter().position(|s| s.status != Status::Done);
            let from = match next { Some(i) if n > MAX_STARS => i.saturating_sub(MAX_STARS / 2 - 1).min(n - MAX_STARS), _ => n.saturating_sub(MAX_STARS) };
            let steps = &b.steps[from..(from + MAX_STARS).min(n)];
            let m = steps.len();
            let mut seed = (sys.name.len() as u32).wrapping_mul(7) + 3;
            let mut r2 = || { seed = (seed.wrapping_mul(9301) + 49297) % 233280; seed as f32 / 233280.0 };
            let pts: Vec<Pos2> = (0..m).map(|k| {
                let a = if m == 1 { -PI / 2.0 } else { -PI * 0.92 + k as f32 * (PI * 0.84 / (m - 1) as f32) } + (r2() - 0.5) * 0.16;
                let r = (112.0 + (r2() - 0.5) * 26.0) * sc;
                let q = Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r * 0.78 - 8.0 * sc);
                // A node under the comms box would hide behind it: push it just below the box.
                let cr = lay.comms.expand(12.0);
                if cr.contains(q) { Pos2::new(q.x, cr.bottom() + 6.0) } else { q }
            }).collect();
            dots = pts.clone();
            for k in 0..m.saturating_sub(1) {
                let lit = steps[k].status == Status::Done && steps[k + 1].status == Status::Done;
                if lit { p.line_segment([pts[k], pts[k + 1]], Stroke::new(1.2, alpha(col, 0.8))); }
                else { p.extend(Shape::dashed_line(&[pts[k], pts[k + 1]], Stroke::new(1.0, white(0.12)), 2.0, 4.0)); }
            }
            for (k, s) in steps.iter().enumerate() {
                let q = pts[k];
                self.step_at.insert((sys.path.clone(), s.id), q);
                if s.status == Status::Done {
                    let og = perks::step_glow(self.save.level(&sys.path, "observatory"));
                    radial_glow(p, q, Vec2::splat(14.0 * sc.max(0.7) * og), col, (0.8 * og).min(1.0));
                    p.circle_filled(q, 2.4 * og.sqrt(), Color32::WHITE);
                } else if Some(from + k) == next {
                    // Ring (radius up to 7) must keep 8px from the HUD buttons: otherwise ring and tag are both left out.
                    if lay.buttons.iter().any(|r| r.expand(15.0).contains(q)) { continue; }
                    let pu = 0.5 + 0.5 * (t * 4.0).sin();
                    p.circle_stroke(q, 4.0 + pu * 3.0, Stroke::new(1.5, white(0.4 + pu * 0.6)));
                    let title = fit(p, &format!("{}. {}", s.id, s.title), semibold(10.5), 170.0 * sc.max(0.8));
                    // Keep the title out from under the comms box and inside the window.
                    let tw = text_w(p, &title, semibold(10.5));
                    let mut x = q.x.max(lay.roster.left() - 16.0 + tw / 2.0);
                    let band = Rect::from_min_max(Pos2::new(x - tw / 2.0, q.y - 26.0), Pos2::new(x + tw / 2.0, q.y - 11.0));
                    if band.intersects(lay.comms.expand(4.0)) { x = x.min(lay.comms.left() - 6.0 - tw / 2.0); }
                    // Sits on this system's supply lane: slide sideways until it clears it.
                    { let (ctrl, e, _) = paint::lane_geom(lay, c);
                      let lane: Vec<Pos2> = (0..=32).map(|i| paint::bez(c, ctrl, e, i as f32 / 32.0)).collect();
                      let hits = |x: f32| { let r = Rect::from_min_max(Pos2::new(x - tw / 2.0 - 4.0, q.y - 27.0), Pos2::new(x + tw / 2.0 + 4.0, q.y - 9.0)); lane.iter().any(|&a| r.contains(a)) };
                      if hits(x) { let step = tw / 2.0 + 14.0; if let Some(nx) = [x - step, x + step].into_iter().find(|&nx| !hits(nx) && nx - tw / 2.0 > lay.roster.left() - 16.0 && nx + tw / 2.0 < lay.comms.right()) { x = nx; } } }
                    // Painted after this system's own caption is known (below), so it can dodge it too.
                    pending_title = Some((q, x, tw, title));
                    // The next-step node itself also counts, so the 5H/WEEK pills dodge it.
                    self.captions.push(Rect::from_center_size(q, Vec2::splat(14.0)));
                } else if s.status == Status::Working {
                    radial_glow(p, q, Vec2::splat(9.0), STEP, 0.45);
                    p.circle_filled(q, 2.0, alpha(STEP, 0.9));
                } else {
                    p.circle_filled(q, 1.6, white(0.28));
                }
            }
            let stage = b.stage.map(|i| format!("stage {} · ", i.saturating_add(1))).unwrap_or_default();
            lit_label = format!("{stage}{}/{n} stars lit", b.done());
        }
        // Orbits: up to 3 rings holding 3, 5, 7+ planets.
        let mine: Vec<&Chat> = sys.chats.iter().map(|&i| &chats[i]).collect();
        let mut slots: Vec<(usize, usize, usize)> = vec![]; // (ring, index on ring, planets on ring)
        { let (mut left, mut ring) = (mine.len(), 0);
          while left > 0 { let cap = if ring == 2 { left } else { 3 + ring * 2 }; let k = cap.min(left); for j in 0..k { slots.push((ring, j, k)); } left -= k; ring += 1; } }
        let rings = slots.last().map_or(0, |s| s.0 + 1);
        for r in 0..rings { orbit(p, c, (34.0 + r as f32 * 20.0) * sc, alpha(col, 0.16)); }
        // Orbiting: fast while working, still while it needs you, a slow drift when finished.
        let mut planets: Vec<(Pos2, &ChatInfo, f32)> = mine.iter().zip(&slots).map(|(ch, &(ring, j, k))| {
            let s = ch.s;
            let ph = self.phase.entry(s.id.clone()).or_insert_with(|| hash01(&s.id) * TAU * 0.25);
            let speed = match s.level { Level::Busy if s.live => 0.55, Level::You => 0.0, _ if s.live => 0.12, _ => 0.04 } / (1.0 + ring as f32 * 0.35);
            *ph = (*ph + speed * dt) % TAU;
            let a = *ph + TAU * j as f32 / k as f32 + ring as f32 * 0.7;
            let r = (34.0 + ring as f32 * 20.0) * sc;
            (Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r * 0.42), s, (0.42 * a.cos()).atan2(-a.sin()))
        }).collect();
        for (q, s, _) in &planets { self.planet_at.insert(s.id.clone(), *q); }
        planets.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
        let labels = mine.len() == 1;
        for (q, s, h) in planets.iter().filter(|(q, _, _)| q.y < c.y) { planet(p, *q, s, sc, t, self.appear(&s.id, t), *h); }
        if self.save.wonders.contains(&sys.path) { wonders::halo(p, c, sc, t); }
        perks::beacon_rings(p, c, col, self.save.level(&sys.path, "beacon"), sc, t);
        perks::telescope(p, c, col, self.save.level(panel::GLOBAL_KEY, "telescope"), sc, t, hash01(&sys.path) * TAU + 2.0);
        star(p, c, col, sc, t);
        perks::escorts(p, c, col, self.save.level(&sys.path, "shipyard"), rings, sc, t, hash01(&sys.path) * TAU);
        perks::relay(p, c, col, self.save.level(&sys.path, "relay"), rings, sc, t, hash01(&sys.path) * TAU + 1.0);
        for (q, s, h) in planets.iter().filter(|(q, _, _)| q.y >= c.y) { planet(p, *q, s, sc, t, self.appear(&s.id, t), *h); }
        if perks::maxed(&self.save, &sys.path) { perks::crown(p, c, sc, t); }
        // Names on top of everything: a lone chat's, and any that needs you. Beside the planet, on the side away from the star.
        for (q, s, _) in planets.iter().filter(|(_, s, _)| labels || s.level == Level::You) {
            let name = fit(p, &s.name, semibold(10.0), 120.0);
            let (dx, align) = if q.x >= c.x { (6.5 * sc.max(0.7) + 12.0, Align2::LEFT_CENTER) } else { (-6.5 * sc.max(0.7) - 12.0, Align2::RIGHT_CENTER) };
            // Also lift it off the orbit line (up on the far side, down on the near side) so the ship's body never sits under the text.
            let dy = if q.y < c.y { -7.0 } else { 7.0 };
            let mut at = *q + Vec2::new(dx + dx.signum() * 4.0, dy);
            // Keep the whole name inside the scene (left/right edges of the layout).
            { let w = text_w(p, &name, semibold(10.0)); let (lo, hi) = (lay.roster.left().min(lay.comms.left()) + 4.0, lay.comms.right().max(lay.roster.right()) - 4.0);
              if align == Align2::LEFT_CENTER { at.x = at.x.min(hi - w).max(lo); } else { at.x = at.x.max(lo + w).min(hi); } }
            // Two names that land on each other (same or neighbouring system): nudge up/down until clear of every caption so far.
            { let w = text_w(p, &name, semibold(10.0)); let x0 = if align == Align2::LEFT_CENTER { at.x } else { at.x - w };
              let free = |y: f32| { let r = Rect::from_min_size(Pos2::new(x0, y - 6.0), Vec2::new(w, 12.0)); !self.captions.iter().any(|c| c.intersects(r)) };
              if !free(at.y) { if let Some(y) = [13.0, -13.0, 26.0, -26.0].into_iter().map(|d| at.y + d).find(|&y| free(y)) { at.y = y; } } }
            text(p, at +Vec2::new(1.0, 1.0), align, &name, semibold(10.0), Color32::from_black_alpha(200));
            text(p, at, align, &name, semibold(10.0), if s.level == Level::You { ASK } else { white(if s.live { 0.85 } else { 0.4 }) });
            // Counts as a caption so the roster status line lifts off it.
            { let w = text_w(p, &name, semibold(10.0)); let x0 = if align == Align2::LEFT_CENTER { at.x } else { at.x - w }; self.captions.push(Rect::from_min_size(Pos2::new(x0, at.y - 6.0), Vec2::new(w, 12.0))); }
        }
        let name = fit(p, &sys.name, bold(13.0), 200.0);
        let mut ny = c.y + (34.0 + rings.max(1) as f32 * 20.0) * sc * 0.42 + 22.0 * sc.max(0.8);
        // The supply lane leaves through the caption (hole straight below the star): mirror the caption above the star.
        { let hw = text_w(p, &name, bold(13.0)).max(text_w(p, &lit_label, semibold(10.0))) / 2.0 + 6.0;
          let (ctrl, e, _) = paint::lane_geom(lay, c);
          let below = Rect::from_min_max(Pos2::new(c.x - hw, ny - 1.0), Pos2::new(c.x + hw, ny + 30.0));
          if (0..=24).any(|i| below.contains(paint::bez(c, ctrl, e, i as f32 / 40.0))) { ny = c.y - (ny - c.y) - 29.0; } }
        { let pw = text_w(p, &name, bold(13.0)).max(text_w(p, &lit_label, semibold(10.0))); p.rect_filled(Rect::from_min_max(Pos2::new(c.x - pw / 2.0 - 5.0, ny - 1.0), Pos2::new(c.x + pw / 2.0 + 5.0, ny + 30.0)), 5.0, Color32::from_rgba_unmultiplied(6, 6, 14, 150)); }
        text(p, Pos2::new(c.x + 1.0, ny + 1.0), Align2::CENTER_TOP, &name, bold(13.0), Color32::from_black_alpha(180));
        text(p, Pos2::new(c.x, ny), Align2::CENTER_TOP, &name, bold(13.0), Color32::WHITE);
        text(p, Pos2::new(c.x, ny + 16.0), Align2::CENTER_TOP, &lit_label, semibold(10.0), alpha(col, 0.95));
        let cw = text_w(p, &name, bold(13.0)).max(text_w(p, &lit_label, semibold(10.0)));
        let cap = Rect::from_min_max(Pos2::new(c.x - cw / 2.0, ny), Pos2::new(c.x + cw / 2.0, ny + 29.0));
        // Behind a HUD button the tag is hidden (it would be unreadable, and a flipped one lands on the star's caption).
        let pending_title = pending_title.filter(|(q, x, tw, _)| !lay.buttons.iter().any(|r| r.intersects(Rect::from_min_max(Pos2::new(x - tw / 2.0, q.y - 25.0), Pos2::new(x + tw / 2.0, q.y - 11.0)).expand(4.0))));
        // Painted after every system's caption is known, so it also dodges the captions of systems drawn later.
        if let Some((q, x, tw, title)) = pending_title { self.pending_tags.push(PendingTag { c, q, x, tw, title, dots }); }
        self.captions.push(cap);
        if !sys.path.is_empty() { self.name_at.insert(sys.path.clone(), cap); }
    }

    /// Paints the next-step tags collected by `system` (see `PendingTag`).
    pub(crate) fn flush_tags(&mut self, p: &Painter, lay: &Layout) {
        for PendingTag { c, q, x, tw, title, dots } in std::mem::take(&mut self.pending_tags) {
            // Collides with another caption (this system's own included): flip below the star.
            let above = Rect::from_min_max(Pos2::new(x - tw / 2.0, q.y - 25.0), Pos2::new(x + tw / 2.0, q.y - 11.0));
            // Also off its own constellation's other stars: the other side of the ring marker when that is free.
            let bad = |r: Rect| self.captions.iter().any(|c| c.intersects(r.expand(2.0)));
            let on_dot = |r: Rect| dots.iter().any(|d| (d.x - q.x).abs() + (d.y - q.y).abs() > 1.0 && r.expand(3.0).contains(*d));
            let below = above.translate(Vec2::new(0.0, 36.0));
            // Also off this system's supply lane (the flipped spot can land on it).
            let lane: Vec<Pos2> = { let (ctrl, e, _) = paint::lane_geom(lay, c); (0..=32).map(|i| paint::bez(c, ctrl, e, i as f32 / 32.0)).collect() };
            let on_lane = |r: Rect| lane.iter().any(|&a| r.contains(a));
            let dy = if !bad(above) && !on_dot(above) && !on_lane(above) { 0.0 }
                else if !bad(below) && !on_dot(below) && !on_lane(below) { 36.0 }
                else if !bad(above) && !on_dot(above) { 0.0 }
                else if (!bad(below) && !on_dot(below)) || bad(above) { 36.0 } else { 0.0 };
            let tr = above.translate(Vec2::new(0.0, dy));
            // No free spot that clears the constellation: leave the tag out rather than cover a star.
            if !on_dot(tr) && !on_lane(tr) {
            p.rect_filled(tr.expand2(Vec2::new(3.0, 1.0)), 4.0, Color32::from_rgba_unmultiplied(6, 6, 14, 150));
            text(p, Pos2::new(x, q.y - 11.0 + dy), Align2::CENTER_BOTTOM, &title, semibold(10.5), white(0.88));
            self.captions.push(tr);
            self.tags_shown.push(tr);
            self.tag_lanes.push(lane.clone());
            self.tag_dots.extend(dots.iter().filter(|d| (d.x - q.x).abs() + (d.y - q.y).abs() > 1.0).copied());
            }
        }
    }
}

/// A next-step tag whose spot is decided once all system captions exist: star `c`, ring marker `q`, tag centre x, width, text, own constellation.
pub(crate) struct PendingTag { c: Pos2, q: Pos2, x: f32, tw: f32, title: String, dots: Vec<Pos2> }

/// Projects -> systems (busiest kept when there are more than MAX_SYSTEMS), and each chat's system.
pub(crate) fn systems<'a>(snap: &'a World, mut chats: Vec<Chat<'a>>) -> (Vec<System<'a>>, Vec<Chat<'a>>) {
    let mut by_proj: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut other = vec![];
    for (i, ch) in chats.iter().enumerate() {
        match ch.s.project.filter(|&k| k < snap.projects.len()) { Some(k) => by_proj.entry(k).or_default().push(i), None => other.push(i) }
    }
    // A project shows when it has chats or a board with work left; with nothing at all, the first few still show.
    let work = |k: usize| snap.projects[k].board.as_ref().is_some_and(|b| b.done() < b.steps.len());
    let mut keep: Vec<usize> = (0..snap.projects.len()).filter(|&k| by_proj.contains_key(&k) || work(k)).collect();
    if keep.is_empty() { keep = (0..snap.projects.len().min(3)).collect(); }
    let room = MAX_SYSTEMS - usize::from(!other.is_empty());
    if keep.len() > room {
        let mut by_need = keep.clone();
        by_need.sort_by_key(|k| (std::cmp::Reverse(by_proj.get(k).map_or(0, |v| v.len())), !work(*k), *k));
        by_need.truncate(room);
        keep.retain(|k| by_need.contains(k));
    }
    let mut out: Vec<System> = keep.iter().map(|&k| System {
        name: snap.projects[k].name.clone(), path: snap.projects[k].path.clone(), color: snap.projects[k].color,
        board: snap.projects[k].board.as_ref(), chats: by_proj.remove(&k).unwrap_or_default(),
    }).collect();
    // Chats of projects left out go to "Other" too.
    let mut rest: Vec<usize> = by_proj.into_values().flatten().chain(other).collect();
    rest.sort();
    if !rest.is_empty() { out.push(System { name: "Other".into(), path: String::new(), color: DIM, board: None, chats: rest }); }
    for (si, s) in out.iter().enumerate() { for &c in &s.chats { chats[c].sys = Some(si); } }
    (out, chats)
}
