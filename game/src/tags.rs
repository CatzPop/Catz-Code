//! Next-step tags: where the pending step's title sits beside its ring marker, and the late pass that paints them once all captions exist.
use super::*;

/// A next-step tag whose spot is decided once all system captions exist: star `c`, ring marker `q`, tag centre x, width, text, own constellation.
pub(crate) struct PendingTag { pub(crate) c: Pos2, pub(crate) q: Pos2, pub(crate) x: f32, pub(crate) tw: f32, pub(crate) title: String, pub(crate) dots: Vec<Pos2> }

/// Horizontal placement of the title for ring marker `q` of the star at `c`: (centre x, text width).
/// Keeps it out from under the comms box and inside the window, and off this system's supply lane.
pub(crate) fn place_title(p: &Painter, lay: &Layout, c: Pos2, q: Pos2, title: &str) -> (f32, f32) {
    let tw = text_w(p, title, semibold(10.5));
    let mut x = q.x.max(lay.roster.left() - 16.0 + tw / 2.0);
    let band = Rect::from_min_max(Pos2::new(x - tw / 2.0, q.y - 26.0), Pos2::new(x + tw / 2.0, q.y - 11.0));
    if band.intersects(lay.comms.expand(4.0)) { x = x.min(lay.comms.left() - 6.0 - tw / 2.0); }
    // Sits on this system's supply lane: slide sideways until it clears it.
    let (ctrl, e, _) = paint::lane_geom(lay, c);
    let lane: Vec<Pos2> = (0..=32).map(|i| paint::bez(c, ctrl, e, i as f32 / 32.0)).collect();
    let hits = |x: f32| { let r = Rect::from_min_max(Pos2::new(x - tw / 2.0 - 4.0, q.y - 27.0), Pos2::new(x + tw / 2.0 + 4.0, q.y - 9.0)); lane.iter().any(|&a| r.contains(a)) };
    if hits(x) { let step = tw / 2.0 + 14.0; if let Some(nx) = [x - step, x + step].into_iter().find(|&nx| !hits(nx) && nx - tw / 2.0 > lay.roster.left() - 16.0 && nx + tw / 2.0 < lay.comms.right()) { x = nx; } }
    (x, tw)
}

impl GameView {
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
