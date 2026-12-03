// Game mode: the "Singularity" scene (design: tab 6 of mockups/orbit-variants.html). Draws the same Snapshot the classic UI
// does as a space scene: a black hole in the middle (accretion disk = 5h usage, halo = weekly), one star system per project,
// chats as planets, BOARD.md steps as a constellation over each star, warp lanes star -> disk, a comms log and a chat roster.
// Static for now: nothing moves except the pulse on the next board step and on chats that need you.
use crate::backend::{Level, SessionView, Snapshot};
use crate::board::{Board, Status};
use crate::look::*;
use crate::ui::{project_index, PROJECT_COLORS, BAD, BUSY, DIM, OK, TEXT, YOU};
use crate::util::*;
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

/// Most star systems drawn (projects beyond this are left out, the busiest kept).
pub const MAX_SYSTEMS: usize = 10;
/// Most chats drawn as planets / roster cards.
pub const MAX_CHATS: usize = 30;
/// Most board steps in one constellation (a window around the next step).
const MAX_STARS: usize = 12;

const TITLE_H: f32 = 76.0;
const CARD_H: f32 = 56.0;
const CARD_GAP: f32 = 8.0;
const CARD_MIN_W: f32 = 150.0;
const CARD_MAX_W: f32 = 190.0;
const PANEL_BG: Color32 = Color32::from_rgba_premultiplied(8, 5, 11, 199); // rgba(10,6,14,.78)
const PANEL_BD: Color32 = Color32::from_rgba_premultiplied(89, 52, 31, 89); // rgba(255,150,90,.35)
const WARM: Color32 = Color32::from_rgb(0xff, 0xb0, 0x66);
const ASK: Color32 = Color32::from_rgb(0xff, 0x8f, 0xa3);
const STEP: Color32 = Color32::from_rgb(0xff, 0xd1, 0x66);
const SUB: Color32 = Color32::from_rgb(0xd8, 0xa8, 0xa8);
const DIMV: Color32 = Color32::from_rgb(0x8a, 0x6a, 0x7a);
const PURPLE: Color32 = Color32::from_rgb(0xc7, 0x7d, 0xff);
/// Planet body colours (picked per chat from its id, so a chat keeps its colour).
const PLANET_COLS: [Color32; 7] = [Color32::from_rgb(0xf4, 0xa2, 0x61), Color32::from_rgb(0xee, 0xf0, 0xf2), Color32::from_rgb(0x8d, 0x99, 0xae),
    Color32::from_rgb(0xc6, 0x8b, 0x59), Color32::from_rgb(0xf7, 0xd4, 0x88), Color32::from_rgb(0x9a, 0xa5, 0xb1), Color32::from_rgb(0xe7, 0x6f, 0x51)];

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
}

/// Roster columns and card width for `w` pixels.
fn roster_grid(w: f32) -> (usize, f32) {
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
    let scene = Rect::from_min_max(Pos2::new(rect.left(), rect.top() + TITLE_H), Pos2::new(rect.right(), rect.bottom() - roster_h - 8.0));
    let base = (w / 1600.0).min(h / 900.0).clamp(0.65, 1.3);
    let crowd = if n <= 5 { 1.0 } else { (5.0 / n as f32).sqrt() };
    let sc = (base * crowd).max(0.5);
    let rh = (w.min(h) / 15.0).clamp(26.0, 70.0).min(scene.height() / 9.0);
    let hole = Pos2::new(rect.left() + w * 0.45, scene.center().y);
    let (rx, ry) = ((w * 0.36).min(w * 0.45 - 140.0 * sc), scene.height() * 0.38);
    // A system needs ~130*sc above the star (constellation) and ~75*sc below (name), ~120*sc to each side.
    let (top, bottom, left, right) = (scene.top() + 118.0 * sc, scene.bottom() - 76.0 * sc, rect.left() + 120.0 * sc, rect.right() - 120.0 * sc);
    let place = |start: f32| -> Vec<Pos2> {
        (0..n).map(|i| {
            let a = start + TAU * i as f32 / n.max(1) as f32;
            Pos2::new((hole.x + a.cos() * rx).clamp(left, right), (hole.y + a.sin() * ry).clamp(top, bottom))
        }).collect()
    };
    let clear = |ps: &[Pos2]| ps.iter().all(|p| !comms.expand2(Vec2::new(110.0 * sc, 70.0 * sc)).contains(*p));
    // Start at the top-left; turn the ring a little at a time until nothing lands under the comms box.
    let start0 = -150f32.to_radians();
    // Offsets 0, +5°, -5°, +10°, -10°, ...
    let systems = (0..72).map(|k| place(start0 + (5.0 * ((k + 1) / 2) as f32).to_radians() * if k % 2 == 1 { 1.0 } else { -1.0 }))
        .find(|ps| clear(ps)).unwrap_or_else(|| place(start0));
    Layout { hole, rh, sc, systems, comms, roster, roster_rows: rows, roster_cols: cols, card_w }
}

/// A chat drawn in the scene.
struct Chat<'a> { s: &'a SessionView, sys: Option<usize> }

/// A star system: a project (or "Other" for chats in no known project).
struct System<'a> { name: String, color: Color32, board: Option<&'a Board>, chats: Vec<usize> }

/// Order chats by how much they need you: needs you, stopped, working, finished, then the rest; newest first within each.
fn rank(s: &SessionView) -> u8 { match (s.live, s.level) { (_, Level::You) => 0, (_, Level::Failed) => 1, (true, Level::Busy) => 2, (_, Level::Ready) => 3, _ => 4 } }

pub struct GameView {
    /// Each planet's place on its orbit (radians), by session id: stays put when other chats come and go.
    angles: HashMap<String, f32>,
}

impl Default for GameView { fn default() -> Self { Self::new() } }

impl GameView {
    pub fn new() -> Self { GameView { angles: HashMap::new() } }

    /// Draws the scene into `rect`. Returns true when the "Classic view" button was clicked.
    pub fn draw(&mut self, ui: &mut egui::Ui, snap: &Snapshot, rect: Rect) -> bool {
        let t = animate(ui, rect);
        // Chats worth showing: open ones and finished ones still listed (closed sessions stay out), most urgent first.
        let mut shown: Vec<&SessionView> = snap.sessions.iter().filter(|s| s.live || s.level != Level::Done).collect();
        shown.sort_by(|a, b| rank(a).cmp(&rank(b)).then(b.last_ts.max(b.started_at).partial_cmp(&a.last_ts.max(a.started_at)).unwrap_or(std::cmp::Ordering::Equal)));
        shown.truncate(MAX_CHATS);
        let chats: Vec<Chat> = shown.iter().map(|s| Chat { s, sys: None }).collect();
        let (systems, chats) = systems(snap, chats);
        let lay = layout(systems.len(), chats.len(), rect);
        let p = ui.painter_at(rect);

        backdrop(&p, rect, &lay);
        let five = snap.limits.five_hour.as_ref().map(|l| (l.pct as f32 / 100.0).clamp(0.0, 1.0));
        let week = snap.limits.seven_day.as_ref().map(|l| (l.pct as f32 / 100.0).clamp(0.0, 1.0));
        // Warp lanes first (under everything), then the hole, then the systems.
        for (i, sys) in systems.iter().enumerate() {
            let busy = sys.chats.iter().any(|&c| chats[c].s.live && chats[c].s.level == Level::Busy);
            lane(&p, &lay, lay.systems[i], sys.color, busy);
        }
        hole(&p, &lay, five, week);
        for (i, sys) in systems.iter().enumerate() { self.system(&p, &lay, lay.systems[i], sys, &chats, t); }

        // HUD: title, back button, comms log, roster.
        let counted = |w: &crate::usage::Window| w.input + w.output + w.cache_write;
        let tl = rect.left_top() + Vec2::new(20.0, 16.0);
        text(&p, tl + Vec2::new(1.5, 1.5), Align2::LEFT_TOP, "SINGULARITY", bold(22.0), alpha(Color32::from_rgb(255, 120, 40), 0.45));
        text(&p, tl, Align2::LEFT_TOP, "SINGULARITY", bold(22.0), Color32::WHITE);
        let sub = format!("{} systems · {} worlds · {} tokens fed to the hole today", systems.len(), chats.len(), fmt_tokens(counted(&snap.usage.today)));
        text(&p, tl + Vec2::new(2.0, 30.0), Align2::LEFT_TOP, &sub, FontId::monospace(11.0), SUB);
        comms(&p, lay.comms, &chats, &systems);
        roster(&p, &lay, &chats, &systems, t);
        if snap.ready && chats.is_empty() && systems.is_empty() {
            text(&p, lay.hole + Vec2::new(0.0, lay.rh * 2.2), Align2::CENTER_TOP, "No projects or chats yet", semibold(13.0), DIM);
        }
        let w = 200f32.min(rect.width() * 0.3);
        let btn = Rect::from_min_size(Pos2::new(tl.x + 196.0, tl.y - 2.0), Vec2::new(w, 32.0));
        let mut back = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(btn), |ui| {
            back = button(ui, "Classic view", Btn::Normal, false).on_hover_text("Back to the cards and lists").clicked();
        });
        back
    }

    fn system(&mut self, p: &Painter, lay: &Layout, c: Pos2, sys: &System, chats: &[Chat], t: f32) {
        let sc = lay.sc;
        let col = sys.color;
        // Constellation over the star.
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
                Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r * 0.78 - 8.0 * sc)
            }).collect();
            for k in 0..m.saturating_sub(1) {
                let lit = steps[k].status == Status::Done && steps[k + 1].status == Status::Done;
                if lit { p.line_segment([pts[k], pts[k + 1]], Stroke::new(1.2, alpha(col, 0.8))); }
                else { p.extend(Shape::dashed_line(&[pts[k], pts[k + 1]], Stroke::new(1.0, white(0.12)), 2.0, 4.0)); }
            }
            for (k, s) in steps.iter().enumerate() {
                let q = pts[k];
                if s.status == Status::Done {
                    radial_glow(p, q, Vec2::splat(14.0 * sc.max(0.7)), col, 0.8);
                    p.circle_filled(q, 2.4, Color32::WHITE);
                } else if Some(from + k) == next {
                    let pu = 0.5 + 0.5 * (t * 4.0).sin();
                    p.circle_stroke(q, 4.0 + pu * 3.0, Stroke::new(1.5, white(0.4 + pu * 0.6)));
                    let title = fit(p, &format!("{}. {}", s.id, s.title), semibold(10.5), 170.0 * sc.max(0.8));
                    text(p, q + Vec2::new(0.0, -11.0), Align2::CENTER_BOTTOM, &title, semibold(10.5), white(0.88));
                } else if s.status == Status::Working {
                    radial_glow(p, q, Vec2::splat(9.0), STEP, 0.45);
                    p.circle_filled(q, 2.0, alpha(STEP, 0.9));
                } else {
                    p.circle_filled(q, 1.6, white(0.28));
                }
            }
            let stage = b.current_stage().filter(|_| b.staged).map(|i| format!("stage {} · ", i + 1)).unwrap_or_default();
            lit_label = format!("{stage}{}/{n} stars lit", b.done());
        }
        // Orbits: up to 3 rings holding 3, 5, 7+ planets.
        let mine: Vec<&Chat> = sys.chats.iter().map(|&i| &chats[i]).collect();
        let mut slots: Vec<(usize, usize, usize)> = vec![]; // (ring, index on ring, planets on ring)
        { let (mut left, mut ring) = (mine.len(), 0);
          while left > 0 { let cap = if ring == 2 { left } else { 3 + ring * 2 }; let k = cap.min(left); for j in 0..k { slots.push((ring, j, k)); } left -= k; ring += 1; } }
        let rings = slots.last().map_or(0, |s| s.0 + 1);
        for r in 0..rings { orbit(p, c, (34.0 + r as f32 * 20.0) * sc, alpha(col, 0.16)); }
        let mut planets: Vec<(Pos2, &SessionView)> = mine.iter().zip(&slots).map(|(ch, &(ring, j, k))| {
            let base = *self.angles.entry(ch.s.session_id.clone()).or_insert_with(|| hash01(&ch.s.session_id) * TAU);
            let a = base * 0.25 + TAU * j as f32 / k as f32 + ring as f32 * 0.7;
            let r = (34.0 + ring as f32 * 20.0) * sc;
            (Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r * 0.42), ch.s)
        }).collect();
        planets.sort_by(|a, b| a.0.y.partial_cmp(&b.0.y).unwrap());
        let labels = mine.len() == 1;
        for (q, s) in planets.iter().filter(|(q, _)| q.y < c.y) { planet(p, *q, s, sc, t); }
        star(p, c, col, sc);
        for (q, s) in planets.iter().filter(|(q, _)| q.y >= c.y) { planet(p, *q, s, sc, t); }
        // Names on top of everything: a lone chat's, and any that needs you.
        for (q, s) in planets.iter().filter(|(_, s)| labels || s.level == Level::You) {
            let name = fit(p, &s.name, semibold(10.0), 120.0);
            let at = *q + Vec2::new(0.0, -6.5 * sc.max(0.7) - 4.0);
            text(p, at + Vec2::new(1.0, 1.0), Align2::CENTER_BOTTOM, &name, semibold(10.0), Color32::from_black_alpha(200));
            text(p, at, Align2::CENTER_BOTTOM, &name, semibold(10.0), if s.level == Level::You { ASK } else { white(if s.live { 0.85 } else { 0.4 }) });
        }
        let name = fit(p, &sys.name, bold(13.0), 200.0);
        let ny = c.y + (34.0 + rings.max(1) as f32 * 20.0) * sc * 0.42 + 14.0 * sc.max(0.8);
        text(p, Pos2::new(c.x + 1.0, ny + 1.0), Align2::CENTER_TOP, &name, bold(13.0), Color32::from_black_alpha(180));
        text(p, Pos2::new(c.x, ny), Align2::CENTER_TOP, &name, bold(13.0), Color32::WHITE);
        text(p, Pos2::new(c.x, ny + 16.0), Align2::CENTER_TOP, &lit_label, semibold(10.0), alpha(col, 0.95));
    }
}

/// Projects -> systems (busiest kept when there are more than MAX_SYSTEMS), and each chat's system.
fn systems<'a>(snap: &'a Snapshot, mut chats: Vec<Chat<'a>>) -> (Vec<System<'a>>, Vec<Chat<'a>>) {
    let mut by_proj: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut other = vec![];
    for (i, ch) in chats.iter().enumerate() {
        match project_index(&snap.projects, &ch.s.cwd) { Some(k) => by_proj.entry(k).or_default().push(i), None => other.push(i) }
    }
    // A project shows when it has chats or a board with work left; with nothing at all, the first few still show.
    let work = |k: usize| snap.boards.get(&snap.projects[k].path).is_some_and(|b| b.done() < b.steps.len());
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
        name: snap.projects[k].name.clone(), color: PROJECT_COLORS[k % PROJECT_COLORS.len()],
        board: snap.boards.get(&snap.projects[k].path).map(|b| &**b), chats: by_proj.remove(&k).unwrap_or_default(),
    }).collect();
    // Chats of projects left out go to "Other" too.
    let mut rest: Vec<usize> = by_proj.into_values().flatten().chain(other).collect();
    rest.sort();
    if !rest.is_empty() { out.push(System { name: "Other".into(), color: DIM, board: None, chats: rest }); }
    for (si, s) in out.iter().enumerate() { for &c in &s.chats { chats[c].sys = Some(si); } }
    (out, chats)
}

fn hash01(s: &str) -> f32 {
    let h = s.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    (h % 10007) as f32 / 10007.0
}

fn text(p: &Painter, at: Pos2, align: Align2, s: &str, font: FontId, col: Color32) -> Rect { p.text(at, align, s, font, col) }

/// `s` cut with "…" to fit `maxw` pixels.
fn fit(p: &Painter, s: &str, font: FontId, maxw: f32) -> String {
    let wid = |x: &str| p.layout_no_wrap(x.to_string(), font.clone(), Color32::WHITE).size().x;
    if wid(s) <= maxw { return s.to_string(); }
    let chars: Vec<char> = s.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi { let mid = (lo + hi + 1) / 2; if wid(&format!("{}…", chars[..mid].iter().collect::<String>().trim_end())) <= maxw { lo = mid; } else { hi = mid - 1; } }
    format!("{}…", chars[..lo].iter().collect::<String>().trim_end())
}

/// Deep-space backdrop: near-black with coloured nebulae and a fixed star field.
fn backdrop(p: &Painter, rect: Rect, lay: &Layout) {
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
fn orbit(p: &Painter, c: Pos2, r: f32, col: Color32) {
    let pts: Vec<Pos2> = (0..=64).map(|i| { let a = TAU * i as f32 / 64.0; Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r * 0.42) }).collect();
    p.add(Shape::line(pts, Stroke::new(1.0, col)));
}

/// The project's star: glow, rays and a white-hot core.
fn star(p: &Painter, c: Pos2, col: Color32, sc: f32) {
    let sr = 16.0 * sc;
    radial_glow(p, c, Vec2::splat(sr * 6.0), col, 0.45);
    let mut m = Mesh::default();
    for k in 0..12 {
        let a = k as f32 * TAU / 12.0 + 0.3;
        let len = sr * (2.2 + ((k * 37) % 5) as f32 / 4.0);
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
fn disc(p: &Painter, c: Pos2, r: f32, col: impl Fn(f32) -> Color32) {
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

/// A chat: a small shaded world; glows blue while working, pink ring while it needs you, faded when finished.
fn planet(p: &Painter, c: Pos2, s: &SessionView, sc: f32, t: f32) {
    let pr = 6.5 * sc.max(0.7);
    let body = PLANET_COLS[(hash01(&s.session_id) * PLANET_COLS.len() as f32) as usize % PLANET_COLS.len()];
    let fade = if !s.live || s.level == Level::Done { 0.4 } else { 1.0 };
    match s.level {
        Level::Busy if s.live => radial_glow(p, c, Vec2::splat(pr * 4.0), BUSY, 0.55),
        Level::You => {
            let u = (t * 1.2).fract();
            p.circle_stroke(c, pr + 3.0 + u * 14.0, Stroke::new(2.0, alpha(Color32::from_rgb(0xff, 0x4d, 0x6d), 0.9 * (1.0 - u))));
            radial_glow(p, c, Vec2::splat(pr * 3.5), YOU, 0.5);
        }
        Level::Ready => radial_glow(p, c, Vec2::splat(pr * 3.0), OK, 0.35),
        Level::Failed => radial_glow(p, c, Vec2::splat(pr * 3.0), BAD, 0.45),
        _ => {}
    }
    let (hi, lo) = (body.lerp_to_gamma(Color32::WHITE, 0.6), body.lerp_to_gamma(Color32::BLACK, 0.6));
    disc(p, c, pr, |f| alpha(if f < 0.6 { hi.lerp_to_gamma(body, f / 0.6) } else { body.lerp_to_gamma(lo, (f - 0.6) / 0.4) }, fade));
}

/// Point where a lane from `from` meets the outer disk (on the disk's ellipse, toward the system).
fn disk_edge(lay: &Layout, from: Pos2) -> (Pos2, f32) {
    let a = ((from.y - lay.hole.y) / 0.28).atan2(from.x - lay.hole.x);
    let r = lay.rh * 3.4;
    (Pos2::new(lay.hole.x + a.cos() * r, lay.hole.y + a.sin() * r * 0.28), a)
}

/// Warp lane: a curved dashed route from a star to the disk; brighter while a chat there is working.
fn lane(p: &Painter, lay: &Layout, s: Pos2, col: Color32, busy: bool) {
    let (e, _) = disk_edge(lay, s);
    let ctrl = Pos2::new((s.x + e.x) / 2.0 + (s.y - e.y) * 0.3, (s.y + e.y) / 2.0 - (s.x - e.x) * 0.3);
    let pts: Vec<Pos2> = (0..=32).map(|i| { let t = i as f32 / 32.0; let u = 1.0 - t; Pos2::new(u * u * s.x + 2.0 * u * t * ctrl.x + t * t * e.x, u * u * s.y + 2.0 * u * t * ctrl.y + t * t * e.y) }).collect();
    p.add(Shape::line(pts.clone(), Stroke::new(if busy { 9.0 } else { 6.0 }, alpha(col, if busy { 0.3 } else { 0.14 }))));
    p.extend(Shape::dashed_line(&pts, Stroke::new(1.5, alpha(col, 0.55)), 3.0, 9.0));
}

/// Band of an elliptical ring between angles `a0..a1` (radius `r`, width `w`, y squashed by `flat`); colour per angle.
fn band(p: &Painter, c: Pos2, r: f32, w: f32, flat: f32, a0: f32, a1: f32, col: impl Fn(f32) -> Color32) {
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
fn hole(p: &Painter, lay: &Layout, five: Option<f32>, week: Option<f32>) {
    let (c, rh) = (lay.hole, lay.rh);
    let u = five.unwrap_or(0.0);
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
    let pct = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{}%", (v * 100.0).round() as i32));
    text(p, c + Vec2::new(-rh * 4.9, 0.0), Align2::RIGHT_CENTER, &format!("5H {}", pct(five)), FontId::monospace(11.0), if u >= 0.8 { BAD } else { WARM });
    text(p, c + Vec2::new(rh * 4.9, 0.0), Align2::LEFT_CENTER, &format!("WEEK {}", pct(week)), FontId::monospace(11.0), ASK);
}

/// Small painted "radio" mark (emoji draw flat grey here).
fn beacon(p: &Painter, c: Pos2, col: Color32) {
    p.circle_filled(c, 2.5, col);
    p.circle_stroke(c, 5.0, Stroke::new(1.2, alpha(col, 0.6)));
}

/// Comms log: the latest thing each chat did, newest first (real events arrive with the motion step).
fn comms(p: &Painter, r: Rect, chats: &[Chat], systems: &[System]) {
    p.rect(r, CornerRadius::same(10), PANEL_BG, Stroke::new(1.0, PANEL_BD), egui::StrokeKind::Inside);
    beacon(p, r.left_top() + Vec2::new(18.0, 18.0), WARM);
    text(p, r.left_top() + Vec2::new(30.0, 18.0), Align2::LEFT_CENTER, "COMMS", FontId::monospace(11.0), WARM);
    let mut order: Vec<&Chat> = chats.iter().filter(|c| c.s.last_ts > 0.0).collect();
    order.sort_by(|a, b| b.s.last_ts.partial_cmp(&a.s.last_ts).unwrap_or(std::cmp::Ordering::Equal));
    let mut y = r.top() + 38.0;
    if order.is_empty() { text(p, Pos2::new(r.left() + 12.0, y), Align2::LEFT_TOP, "quiet out there", FontId::monospace(11.0), DIMV); }
    for ch in order {
        if y + 14.0 > r.bottom() - 6.0 { break; }
        let s = ch.s;
        let col = match s.level { Level::You => ASK, Level::Failed => BAD, Level::Ready => OK, _ if !s.live => DIMV, _ => Color32::from_rgb(0xd8, 0xc8, 0xdc) };
        let what = s.last_activity.as_deref().filter(|a| !a.is_empty()).unwrap_or(&s.label);
        let when = ago(s.last_ts).replace(" ago", "");
        let line = format!("{when:>8} {}: {}", s.name, what);
        let sys_col = ch.sys.map_or(DIM, |i| systems[i].color);
        p.rect_filled(Rect::from_min_size(Pos2::new(r.left() + 8.0, y + 2.0), Vec2::new(2.0, 10.0)), 1.0, sys_col);
        text(p, Pos2::new(r.left() + 14.0, y), Align2::LEFT_TOP, &fit(p, &line, FontId::monospace(11.0), r.width() - 24.0), FontId::monospace(11.0), col);
        y += 16.0;
    }
}

/// Chat cards along the bottom (most urgent first); a "+N more" card when they don't all fit.
fn roster(p: &Painter, lay: &Layout, chats: &[Chat], systems: &[System], t: f32) {
    if lay.roster_rows == 0 { return; }
    let cap = lay.roster_rows * lay.roster_cols;
    let more = chats.len().saturating_sub(cap);
    let n = if more > 0 { cap - 1 } else { chats.len() };
    let per_row = lay.roster_cols.min(chats.len().max(1));
    let row_w = per_row as f32 * (lay.card_w + CARD_GAP) - CARD_GAP;
    let x0 = lay.roster.center().x - row_w / 2.0;
    let cell = |i: usize| Rect::from_min_size(Pos2::new(x0 + (i % lay.roster_cols) as f32 * (lay.card_w + CARD_GAP), lay.roster.top() + (i / lay.roster_cols) as f32 * (CARD_H + CARD_GAP)), Vec2::new(lay.card_w, CARD_H));
    for (i, ch) in chats.iter().take(n).enumerate() {
        let r = cell(i);
        let s = ch.s;
        let pc = ch.sys.map_or(DIM, |k| systems[k].color);
        let wait = s.level == Level::You;
        let warn = wait && (t * 4.0).sin() > 0.0;
        p.rect(r, CornerRadius::same(8), if warn { Color32::from_rgba_unmultiplied(80, 10, 25, 217) } else { PANEL_BG }, Stroke::new(1.0, if wait { ASK } else { alpha(pc, 0.5) }), egui::StrokeKind::Inside);
        p.rect_filled(Rect::from_min_size(r.left_top(), Vec2::new(4.0, CARD_H)), CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, pc);
        let proj = ch.sys.map_or("", |k| systems[k].name.as_str());
        let pw = text_w(p, proj, semibold(9.5)).min(r.width() * 0.42);
        let proj = fit(p, proj, semibold(9.5), pw);
        text(p, Pos2::new(r.right() - 8.0, r.top() + 11.0), Align2::RIGHT_CENTER, &proj, semibold(9.5), pc);
        text(p, Pos2::new(r.left() + 12.0, r.top() + 11.0), Align2::LEFT_CENTER, &fit(p, &s.name, bold(12.0), r.width() - 26.0 - pw), bold(12.0), Color32::WHITE);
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
}

fn text_w(p: &Painter, s: &str, font: FontId) -> f32 { p.layout_no_wrap(s.to_string(), font, Color32::WHITE).size().x }

#[cfg(test)]
mod tests {
    use super::*;

    /// 1-10 systems at small, normal and large windows: every star inside the scene, clear of the hole's disk,
    /// the comms box and the roster, and not on top of another system.
    #[test]
    fn layout_fits() {
        for (w, h) in [(1280.0, 720.0), (1600.0, 900.0), (2560.0, 1440.0), (1100.0, 700.0)] {
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            for n in 1..=MAX_SYSTEMS {
                for chats in [0, 7, MAX_CHATS] {
                    let l = layout(n, chats, rect);
                    assert_eq!(l.systems.len(), n);
                    for (i, s) in l.systems.iter().enumerate() {
                        assert!(rect.shrink(40.0).contains(*s), "{w}x{h} n={n}: system {i} at {s:?} is off screen");
                        assert!(s.y + 60.0 * l.sc < l.roster.top() || chats == 0, "{w}x{h} n={n}: system {i} runs into the roster");
                        assert!(!l.comms.expand(20.0).contains(*s), "{w}x{h} n={n}: system {i} under the comms box");
                        let (dx, dy) = ((s.x - l.hole.x) / (l.rh * 4.6), (s.y - l.hole.y) / (l.rh * 1.6));
                        assert!(dx * dx + dy * dy > 1.0, "{w}x{h} n={n}: system {i} sits on the disk");
                        for (j, o) in l.systems.iter().enumerate().skip(i + 1) {
                            assert!(s.distance(*o) > 110.0 * l.sc, "{w}x{h} n={n}: systems {i} and {j} overlap ({:.0}px)", s.distance(*o));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn roster_cards_fit() {
        for w in [1100.0, 1280.0, 1600.0, 2560.0] {
            let (cols, cw) = roster_grid(w);
            assert!(cw >= CARD_MIN_W - 0.01 && cw <= CARD_MAX_W);
            assert!(cols as f32 * (cw + CARD_GAP) - CARD_GAP <= w - 40.0 + 0.01);
        }
    }
}
