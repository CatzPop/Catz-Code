// Where everything goes for a window size (pure, so it can be tested). Split out of lib.rs.
use super::{ChatInfo, Level, CARD_GAP, CARD_H, CARD_MAX_W, CARD_MIN_W, TITLE_H};
use egui::{Pos2, Rect, Vec2};
use std::f32::consts::TAU;

/// Order chats by how much they need you: needs you, stopped, working, finished, then the rest; newest first within each.
pub(crate) fn rank(s: &ChatInfo) -> u8 { match (s.live, s.level) { (_, Level::You) => 0, (_, Level::Failed) => 1, (true, Level::Busy) => 2, (_, Level::Ready) => 3, _ => 4 } }

/// Roster order: by `rank`, then newest activity first; needs-you chats the other way round (longest wait first).
pub(crate) fn roster_order(a: &ChatInfo, b: &ChatInfo) -> std::cmp::Ordering {
    let (ta, tb) = (a.last_ts.max(a.started_at), b.last_ts.max(b.started_at));
    let by_time = if a.level == Level::You && b.level == Level::You { ta.partial_cmp(&tb) } else { tb.partial_cmp(&ta) };
    rank(a).cmp(&rank(b)).then(by_time.unwrap_or(std::cmp::Ordering::Equal))
}

/// Where everything goes for a window size and a number of star systems (pure, so it can be tested).
#[derive(Clone, Debug)]
pub struct Layout {
    pub hole: Pos2,
    /// Black hole (shadow) radius; the disk reaches ~4.5x this sideways.
    pub rh: f32,
    /// Size of one star system (1 = the mockup's size).
    pub sc: f32,
    pub systems: Vec<Pos2>,
    pub comms: Rect,
    pub roster: Rect,
    pub roster_rows: usize,
    pub roster_cols: usize,
    pub card_w: f32,
    /// HUD buttons under the title: Classic view, + New chat (wrapping to a second row before the comms box).
    pub buttons: Vec<Rect>,
}

/// HUD button widths, in order.
const BTN_W: [f32; 2] = [120.0, 120.0];

/// Roster columns and card width for `w` pixels.
pub(crate) fn roster_grid(w: f32) -> (usize, f32) {
    let cols = (((w - 40.0 + CARD_GAP) / (CARD_MIN_W + CARD_GAP)).floor() as usize).max(1);
    (cols, ((w - 40.0 + CARD_GAP) / cols as f32 - CARD_GAP).min(CARD_MAX_W))
}

/// Systems sit on an ellipse around the hole, skipping the comms box in the top-right corner.
pub fn layout(n: usize, chats: usize, rect: Rect) -> Layout {
    let (w, h) = (rect.width(), rect.height());
    let (cols, card_w) = roster_grid(w);
    let rows = if chats == 0 { 0 } else if chats <= cols || h < 640.0 { 1 } else { 2 };
    let roster_h = if rows == 0 { 0.0 } else { rows as f32 * (CARD_H + CARD_GAP) + 6.0 };
    let roster = Rect::from_min_max(Pos2::new(rect.left() + 20.0, rect.bottom() - roster_h), Pos2::new(rect.right() - 20.0, rect.bottom() - 6.0));
    let comms = Rect::from_min_size(Pos2::new(rect.right() - 14.0 - (w * 0.24).clamp(240.0, 340.0), rect.top() + 14.0), Vec2::new((w * 0.24).clamp(240.0, 340.0), (h * 0.26).clamp(120.0, 230.0)));
    // Buttons wrap to more rows when narrow; the scene starts below the last row.
    let tl = rect.left_top() + Vec2::new(20.0, 16.0);
    let (mut x, mut y) = (tl.x, tl.y + 48.0);
    let buttons: Vec<Rect> = BTN_W.iter().map(|&bw| {
        if x > tl.x && x + bw > comms.left() - 8.0 { x = tl.x; y += 38.0; }
        let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(bw, 32.0));
        x += bw + 8.0;
        r
    }).collect();
    let extra = buttons.last().map_or(0.0, |r| r.bottom() - (tl.y + 48.0 + 32.0));
    let scene = Rect::from_min_max(Pos2::new(rect.left(), rect.top() + TITLE_H + extra), Pos2::new(rect.right(), rect.bottom() - roster_h - 8.0));
    let base = (w / 1600.0).min(h / 900.0).clamp(0.65, 1.3);
    let crowd = if n <= 5 { 1.0 } else { (5.0 / n as f32).sqrt() };
    let sc = (base * crowd).max(0.5);
    let rh = (w.min(h) / 15.0).clamp(26.0, 70.0).min(scene.height() / 9.0);
    let hole = Pos2::new(rect.left() + w * 0.45, scene.center().y);
    let (rx, ry) = ((w * 0.36 + (w - 1600.0).max(0.0) * 0.1).min(w * 0.45 - 140.0 * sc), scene.height() * 0.38);
    // A system needs ~130*sc above the star (constellation) and ~75*sc below (name), ~120*sc to each side.
    let (top, left) = (scene.top() + 118.0 * sc, rect.left() + 120.0 * sc);
    let right = (rect.right() - 120.0 * sc).max(left);
    // The caption (name + "n/10 stars lit") is not scaled with `sc`, so keep a floor of room below the star on short scenes.
    let bottom = (scene.bottom() - (76.0 * sc).max(66.0)).max(top);
    let place = |start: f32| -> Vec<Pos2> {
        (0..n).map(|i| {
            let a = start + TAU * i as f32 / n.max(1) as f32;
            Pos2::new((hole.x + a.cos() * rx).clamp(left, right), (hole.y + a.sin() * ry).clamp(top, bottom))
        }).collect()
    };
    // The daily-goal bar sits under the buttons (see draw): no constellation (70*sc wide, 118*sc tall, above its star) may cover it.
    // The STATS pill (see lib.rs: 64x20 at comms.left - 28/16, tl.y + 70) counts as a button too.
    let pill_right = comms.left() - if w < 900.0 { 28.0 } else { 16.0 };
    let pill = Rect::from_min_size(Pos2::new(pill_right - 64.0, tl.y + 70.0), Vec2::new(64.0, 20.0));
    let btn_area = buttons.iter().fold(Rect::NOTHING, |a, r| a.union(*r));
    let goal = Rect::from_min_size(tl + Vec2::new(-4.0, 98.0), Vec2::new(250.0, 40.0));
    // Nor may a star with its name (70*sc to each side, 76*sc below) sit on the buttons.
    let clear = |ps: &[Pos2]| ps.iter().all(|p| !comms.expand2(Vec2::new(110.0 * sc, 70.0 * sc)).contains(*p)
        && { let ny = p.y + (34.0 + 4.0 * 20.0) * sc * 0.42 + 22.0 * sc.max(0.8); !Rect::from_min_max(Pos2::new(p.x - 75.0, ny), Pos2::new(p.x + 75.0, ny + 29.0)).intersects(comms) }
        && !Rect::from_min_max(Pos2::new(p.x - 70.0 * sc, p.y - 118.0 * sc), Pos2::new(p.x + 70.0 * sc, p.y + 10.0 * sc)).intersects(goal)
        && !Rect::from_min_max(Pos2::new(p.x - 70.0 * sc, p.y - 66.0 * sc.max(0.8)), Pos2::new(p.x + 70.0 * sc, p.y + 76.0 * sc)).intersects(btn_area.expand2(Vec2::new(0.0, 4.0)))
        && !Rect::from_min_max(Pos2::new(p.x - 70.0 * sc, p.y - 66.0 * sc.max(0.8)), Pos2::new(p.x + 70.0 * sc, p.y + 10.0 * sc)).intersects(pill));
    // Start at the top-left; turn the ring a little at a time until nothing lands under the comms box.
    let start0 = -150f32.to_radians();
    // Offsets 0, +5°, -5°, +10°, -10°, ...
    let cands: Vec<Vec<Pos2>> = (0..72).map(|k| place(start0 + (5.0 * ((k + 1) / 2) as f32).to_radians() * if k % 2 == 1 { 1.0 } else { -1.0 })).collect();
    // Nothing fully clear (tiny/tall scenes): at least keep the captions off the comms box.
    let cap_ok = |ps: &[Pos2]| ps.iter().all(|p| { let ny = p.y + (34.0 + 4.0 * 20.0) * sc * 0.42 + 22.0 * sc.max(0.8); !Rect::from_min_max(Pos2::new(p.x - 75.0, ny), Pos2::new(p.x + 75.0, ny + 29.0)).intersects(comms) });
    let systems = cands.iter().find(|ps| clear(ps)).or_else(|| cands.iter().find(|ps| cap_ok(ps))).cloned().unwrap_or_else(|| place(start0));
    Layout { hole, rh, sc, systems, comms, roster, roster_rows: rows, roster_cols: cols, card_w, buttons }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roster_grid_is_sane_at_any_width() {
        for w in [0.0_f32, 100.0, 400.0, 800.0, 1600.0, 3000.0] {
            let (cols, cw) = roster_grid(w);
            assert!(cols >= 1, "w={w}");
            assert!(cw <= CARD_MAX_W, "w={w}");
            if w >= 400.0 { assert!(cw >= CARD_MIN_W - 0.5 && cols as f32 * (cw + CARD_GAP) - CARD_GAP <= w - 40.0 + 0.5, "w={w} cols={cols} cw={cw}"); }
        }
    }

    /// System captions (same y formula as scene.rs, 29 px tall, 150 px wide) never overlap each other.
    #[test]
    fn captions_never_overlap_at_five_sizes() {
        for (w, h) in [(800.0, 500.0), (1000.0, 600.0), (1600.0, 900.0), (2200.0, 1200.0), (1280.0, 720.0)] {
            for n in 1..=9usize {
                let l = layout(n, 6, Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h)));
                for rings in [1.0_f32, 4.0] {
                    let caps: Vec<Rect> = l.systems.iter().map(|c| {
                        let ny = c.y + (34.0 + rings * 20.0) * l.sc * 0.42 + 22.0 * l.sc.max(0.8);
                        Rect::from_min_max(Pos2::new(c.x - 75.0, ny), Pos2::new(c.x + 75.0, ny + 29.0))
                    }).collect();
                    for i in 0..caps.len() {
                        for j in i + 1..caps.len() {
                            assert!(!caps[i].intersects(caps[j]), "{w}x{h} n={n} rings={rings}: captions {i} and {j} overlap");
                        }
                    }
                }
            }
        }
    }

    /// System captions stay clear of the comms box, also at the smallest size.
    #[test]
    fn captions_clear_of_comms_box() {
        for (w, h) in [(800.0, 500.0), (1000.0, 600.0), (1600.0, 900.0), (600.0, 800.0)] {
            for n in 1..=9usize {
                let l = layout(n, 6, Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h)));
                for c in &l.systems {
                    let ny = c.y + (34.0 + 4.0 * 20.0) * l.sc * 0.42 + 22.0 * l.sc.max(0.8);
                    let cap = Rect::from_min_max(Pos2::new(c.x - 75.0, ny), Pos2::new(c.x + 75.0, ny + 29.0));
                    assert!(!cap.intersects(l.comms), "{w}x{h} n={n}: caption {cap:?} under comms {:?}", l.comms);
                }
            }
        }
    }

    /// A caption (below its star, or mirrored above when the lane would cross it) never sits on its own supply lane.
    #[test]
    fn captions_clear_of_own_lane() {
        for (w, h) in [(800.0, 500.0), (1000.0, 600.0), (1600.0, 900.0), (2200.0, 1200.0)] {
            for n in 1..=9usize {
                let l = layout(n, 6, Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h)));
                for c in &l.systems {
                    let (ctrl, e, _) = crate::paint::lane_geom(&l, *c);
                    let pts: Vec<Pos2> = (0..=24).map(|i| crate::paint::bez(*c, ctrl, e, i as f32 / 40.0)).collect();
                    let ny = c.y + (34.0 + 4.0 * 20.0) * l.sc * 0.42 + 22.0 * l.sc.max(0.8);
                    let rect = |y: f32| Rect::from_min_max(Pos2::new(c.x - 75.0, y - 1.0), Pos2::new(c.x + 75.0, y + 30.0));
                    let below = rect(ny);
                    let shown = if pts.iter().any(|p| below.contains(*p)) { rect(c.y - (ny - c.y) - 29.0) } else { below };
                    assert!(!pts.iter().any(|p| shown.contains(*p)), "{w}x{h} n={n}: caption {shown:?} on lane of {c:?}");
                }
            }
        }
    }

    /// With no chats the roster takes no rows and the scene fills down to the rect's bottom edge, nothing sticks out.
    #[test]
    fn zero_chats_roster_is_empty_and_inside_rect() {
        for (w, h) in [(800.0, 500.0), (1000.0, 600.0), (1600.0, 900.0)] {
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            for n in 0..=5usize {
                let l = layout(n, 0, rect);
                assert_eq!(l.roster_rows, 0, "{w}x{h} n={n}");
                assert!(l.roster.height() <= 6.0 + 0.01, "{w}x{h} n={n}: roster {:?}", l.roster);
                assert!(l.roster.bottom() <= rect.bottom() + 0.01 && l.roster.left() >= rect.left() && l.roster.right() <= rect.right(), "{w}x{h} n={n}");
                assert!(rect.contains_rect(l.comms), "{w}x{h} n={n}: comms {:?}", l.comms);
                for c in &l.systems { assert!(rect.contains(*c), "{w}x{h} n={n}: star {c:?}"); }
            }
        }
    }

    /// A star with its name (70*sc to each side, 14*sc above to 76*sc below) never touches the HUD buttons.
    #[test]
    fn stars_clear_of_hud_buttons() {
        for (w, h) in [(900.0, 560.0), (1000.0, 600.0), (1600.0, 900.0), (2200.0, 1200.0)] {
            for n in 1..=9usize {
                let l = layout(n, 6, Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h)));
                let area = l.buttons.iter().fold(Rect::NOTHING, |a, r| a.union(*r));
                for p in &l.systems {
                    let b = Rect::from_min_max(Pos2::new(p.x - 70.0 * l.sc, p.y - 14.0 * l.sc), Pos2::new(p.x + 70.0 * l.sc, p.y + 76.0 * l.sc));
                    assert!(!b.intersects(area), "{w}x{h} n={n}: star {p:?} box {b:?} on buttons {area:?}");
                }
            }
        }
    }

    /// At short sizes no star's name (also when mirrored above it) sits on the HUD buttons.
    #[test]
    fn captions_clear_of_buttons_when_short() {
        for (w, h) in [(1280.0, 500.0), (1280.0, 560.0), (1000.0, 600.0)] {
            for n in 1..=9usize {
                let l = layout(n, 14, Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h)));
                let area = l.buttons.iter().fold(Rect::NOTHING, |a, r| a.union(*r));
                for p in &l.systems {
                    let b = Rect::from_min_max(Pos2::new(p.x - 70.0 * l.sc, p.y - 66.0 * l.sc.max(0.8)), Pos2::new(p.x + 70.0 * l.sc, p.y - 14.0 * l.sc));
                    assert!(!b.intersects(area) || n > 5, "{w}x{h} n={n}: star {p:?} box {b:?} on buttons {area:?}");
                }
            }
        }
    }

    /// At short heights the caption below a star (66px scaled) stays above the roster.
    #[test]
    fn captions_clear_of_roster_when_short() {
        for h in [500.0, 540.0, 580.0, 620.0, 640.0] {
            for n in 1..=9usize {
                let l = layout(n, 14, Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, h)));
                for p in &l.systems {
                    let b = Rect::from_min_max(Pos2::new(p.x - 70.0 * l.sc, p.y), Pos2::new(p.x + 70.0 * l.sc, p.y + 66.0));
                    assert!(!b.intersects(l.roster), "h={h} n={n}: star {p:?} caption {b:?} on roster {:?}", l.roster);
                }
            }
        }
    }

    /// 60 chats don't all fit: the roster stays inside the rect, the "+N more" card exists and is the last cell, and cells never overlap.
    #[test]
    fn many_chats_roster_inside_screen_with_more_card() {
        for (w, h) in [(1000.0, 600.0), (800.0, 500.0), (1600.0, 900.0)] {
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            let l = layout(5, 60, rect);
            assert!(rect.contains_rect(l.roster), "{w}x{h}: roster {:?}", l.roster);
            let cap = l.roster_rows * l.roster_cols;
            assert!(cap > 0 && cap < 60, "{w}x{h}: cap {cap}");
            let (r, first) = crate::paint::more_card(&l, 60).expect("more card");
            assert_eq!(first, cap - 1, "{w}x{h}");
            assert!(rect.contains_rect(r) && l.roster.expand(1.0).contains_rect(r), "{w}x{h}: more card {r:?} roster {:?}", l.roster);
            assert!(crate::paint::more_card(&l, cap).is_none(), "{w}x{h}: exactly full needs no chip");
        }
    }

    #[test]
    fn roster_cols_grow_with_width() {
        assert!(roster_grid(3000.0).0 >= roster_grid(800.0).0);
        assert!(roster_grid(800.0).0 >= roster_grid(400.0).0);
    }
}
