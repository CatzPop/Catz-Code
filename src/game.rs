// Game mode: the "Singularity" scene (design: tab 6 of mockups/orbit-variants.html). Draws the same Snapshot the classic UI
// does as a space scene: a black hole in the middle (accretion disk = 5h usage, halo = weekly), one star system per project,
// chats as planets, BOARD.md steps as a constellation over each star, warp lanes star -> disk, a comms log and a chat roster.
// Moving: disk particles, orbiting planets, flowing lane dashes, star rays. Events come from diffing snapshots (see `GameView::events`):
// token packets, ping rings, board-step bursts, new planets fading in. Repaints (~60 fps) only while the scene is on screen.
use crate::backend::{Level, SessionView, Snapshot};
use crate::empire::{self, Empire, Event, Payout};
use crate::empire::leaders::{Act, Leader};
use crate::empire::expand::{self as ex, WILDS};
use crate::empire::fleet;
use crate::empire::{endgame, policy};
use crate::board::{Board, Status};
use crate::look::*;
use crate::ui::{project_index, PROJECT_COLORS, BAD, BUSY, DIM, OK, TEXT, YOU};
use crate::util::*;
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// Most star systems drawn (projects beyond this are left out, the busiest kept).
pub const MAX_SYSTEMS: usize = 10;
/// Most chats drawn as planets / roster cards.
pub const MAX_CHATS: usize = 30;
/// Most board steps in one constellation (a window around the next step).
const MAX_STARS: usize = 12;

const TITLE_H: f32 = 76.0;
/// Resource bar strip across the top (everything else sits under it).
const BAR_H: f32 = 42.0;
/// Resource chip colours: Energy, Minerals, Research, Alloys, Influence, Unity.
const RES_COLS: [Color32; 6] = [Color32::from_rgb(0xff, 0xd1, 0x66), Color32::from_rgb(0xe7, 0x8a, 0x51), Color32::from_rgb(0x3d, 0xd6, 0xd0),
    Color32::from_rgb(0xb8, 0xa9, 0xc9), Color32::from_rgb(0xc7, 0x7d, 0xff), Color32::from_rgb(0x7b, 0xd3, 0x89)];
/// Where each resource comes from (chip tooltip).
const RES_HELP: [&str; 6] = ["chats that finish (+10)", "edit tool runs (+2)", "reads (+1), web (+2), board steps done (+15)",
    "subagent runs (+5)", "answering a chat that needs you fast (+5, gone after 60 s)", "days worked in a row, stages cleared with no failed chat (+20)"];
/// Save the empire only from the real app (tests and demos never touch empire.json).
const PERSIST: bool = !cfg!(test);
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
    /// Resource bar along the top.
    pub bar: Rect,
    pub roster: Rect,
    pub roster_rows: usize,
    pub roster_cols: usize,
    pub card_w: f32,
    /// HUD buttons under the title: Classic view, + New chat, Tech, Events, Planets, Policy (wrapping to a second row before the comms box).
    pub buttons: Vec<Rect>,
}

/// HUD button widths, in order.
const BTN_W: [f32; 6] = [120.0, 120.0, 86.0, 96.0, 96.0, 86.0];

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
    let bar = Rect::from_min_max(Pos2::new(rect.left() + 14.0, rect.top() + 8.0), Pos2::new(rect.right() - 14.0, rect.top() + BAR_H - 4.0));
    let comms = Rect::from_min_size(Pos2::new(rect.right() - 14.0 - (w * 0.24).clamp(240.0, 340.0), rect.top() + BAR_H + 14.0), Vec2::new((w * 0.24).clamp(240.0, 340.0), (h * 0.26).clamp(120.0, 230.0)));
    // Buttons wrap to more rows when narrow; the scene starts below the last row.
    let tl = rect.left_top() + Vec2::new(20.0, 16.0 + BAR_H);
    let (mut x, mut y) = (tl.x, tl.y + 48.0);
    let buttons: Vec<Rect> = BTN_W.iter().map(|&bw| {
        if x > tl.x && x + bw > comms.left() - 8.0 { x = tl.x; y += 38.0; }
        let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(bw, 32.0));
        x += bw + 8.0;
        r
    }).collect();
    let extra = buttons.last().map_or(0.0, |r| r.bottom() - (tl.y + 48.0 + 32.0));
    let scene = Rect::from_min_max(Pos2::new(rect.left(), rect.top() + BAR_H + TITLE_H + extra), Pos2::new(rect.right(), rect.bottom() - roster_h - 8.0));
    let base = (w / 1600.0).min(h / 900.0).clamp(0.65, 1.3);
    let crowd = if n <= 5 { 1.0 } else { (5.0 / n as f32).sqrt() };
    let sc = (base * crowd).max(0.5);
    let rh = (w.min(h) / 15.0).clamp(26.0, 70.0).min(scene.height() / 9.0);
    let hole = Pos2::new(rect.left() + w * 0.45, scene.center().y);
    let (rx, ry) = ((w * 0.36).min(w * 0.45 - 140.0 * sc), scene.height() * 0.38);
    // A system needs ~130*sc above the star (constellation) and ~75*sc below (name), ~120*sc to each side.
    let (top, left, right) = (scene.top() + 118.0 * sc, rect.left() + 120.0 * sc, rect.right() - 120.0 * sc);
    let bottom = (scene.bottom() - 76.0 * sc).max(top);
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
    Layout { hole, rh, sc, systems, comms, bar, roster, roster_rows: rows, roster_cols: cols, card_w, buttons }
}

/// Room a project system takes (constellation and step title above, orbits, name and label below).
fn system_box(c: Pos2, sc: f32) -> Rect {
    let half = (125.0 * sc).max(100.0);
    Rect::from_min_max(Pos2::new(c.x - half, c.y - 100.0 * sc - 30.0), Pos2::new(c.x + half, c.y + 40.0 * sc + 46.0))
}

/// Room an unclaimed star takes (the dot and its name under it).
fn wild_box(q: Pos2) -> Rect { Rect::from_min_max(Pos2::new(q.x - 52.0, q.y - 12.0), Pos2::new(q.x + 52.0, q.y + 26.0)) }

/// Where the unclaimed stars go (by star id; None = no room at this size). Seeded, so they stay put for a window size and
/// project count; they keep clear of the systems, the hole and its labels, the HUD, the comms box, the roster and each other.
pub fn wild_spots(lay: &Layout, rect: Rect, seed: u64) -> Vec<Option<Pos2>> {
    let hud = lay.buttons.iter().fold(Rect::from_min_size(rect.left_top() + Vec2::new(0.0, BAR_H), Vec2::new(380.0, TITLE_H)), |a, b| a.union(*b)).expand(10.0);
    let bottom = if lay.roster_rows > 0 { lay.roster.top() - 34.0 } else { rect.bottom() - 40.0 };
    let area = Rect::from_min_max(Pos2::new(rect.left() + 60.0, rect.top() + BAR_H + 24.0), Pos2::new(rect.right() - 60.0, bottom));
    let boxes: Vec<Rect> = lay.systems.iter().map(|&c| system_box(c, lay.sc)).collect();
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut r = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 40) as f32 / (1u64 << 24) as f32 };
    let mut out: Vec<Option<Pos2>> = vec![];
    for _ in 0..WILDS {
        let mut got = None;
        if area.width() > 0.0 && area.height() > 0.0 {
            for _ in 0..300 {
                let q = Pos2::new(area.left() + r() * area.width(), area.top() + r() * area.height());
                let b = wild_box(q);
                let (dx, dy) = ((q.x - lay.hole.x) / (lay.rh * 4.9 + 70.0), (q.y - lay.hole.y) / (lay.rh * 1.9 + 14.0));
                if dx * dx + dy * dy <= 1.0 || b.intersects(hud) || b.intersects(lay.comms.expand(12.0)) || boxes.iter().any(|s| s.intersects(b)) { continue; }
                if out.iter().flatten().any(|o| o.distance(q) < 110.0) { continue; }
                got = Some(q);
                break;
            }
        }
        out.push(got);
    }
    out
}

/// Where the rival empires sit: at the left and right edges of the scene (rival 0 left, 1 right), clear of the systems, unclaimed
/// stars, hole, HUD, comms and roster. Seeded; None = no room at this size.
pub fn rival_spots(lay: &Layout, rect: Rect, seed: u64, wilds: &[Option<Pos2>], n: usize) -> Vec<Option<Pos2>> {
    let hud = lay.buttons.iter().fold(Rect::from_min_size(rect.left_top() + Vec2::new(0.0, BAR_H), Vec2::new(380.0, TITLE_H)), |a, b| a.union(*b)).expand(10.0);
    let bottom = if lay.roster_rows > 0 { lay.roster.top() - 40.0 } else { rect.bottom() - 46.0 };
    let (top, boxes) = (rect.top() + BAR_H + 30.0, lay.systems.iter().map(|&c| system_box(c, lay.sc)).collect::<Vec<Rect>>());
    let mut out: Vec<Option<Pos2>> = vec![];
    for i in 0..n.min(2) {
        let x = if i == 0 { rect.left() + 54.0 } else { rect.right() - 54.0 };
        let off = ((seed >> (8 * i)) % 11) as f32 / 11.0;
        let mut got = None;
        for s in 0..40 {
            let f = (off + s as f32 / 40.0).fract();
            let q = Pos2::new(x, top + f * (bottom - top).max(0.0));
            let b = rival_box(q);
            let (dx, dy) = ((q.x - lay.hole.x) / (lay.rh * 4.9 + 70.0), (q.y - lay.hole.y) / (lay.rh * 1.9 + 14.0));
            if q.y > bottom || dx * dx + dy * dy <= 1.0 || b.intersects(hud) || b.intersects(lay.comms.expand(12.0)) || boxes.iter().any(|s| s.intersects(b))
                || wilds.iter().flatten().any(|w| wild_box(*w).intersects(b)) || out.iter().flatten().any(|o| rival_box(*o).intersects(b)) { continue; }
            got = Some(q);
            break;
        }
        out.push(got);
    }
    out
}

/// Room a rival's mark takes (hexagon, name and status under it).
fn rival_box(q: Pos2) -> Rect { Rect::from_min_max(Pos2::new(q.x - 50.0, q.y - 18.0), Pos2::new(q.x + 50.0, q.y + 38.0)) }

/// A chat drawn in the scene.
struct Chat<'a> { s: &'a SessionView, sys: Option<usize> }

/// A star system: a project (or "Other" for chats in no known project).
struct System<'a> { name: String, path: String, color: Color32, board: Option<&'a Board>, chats: Vec<usize> }

/// Order chats by how much they need you: needs you, stopped, working, finished, then the rest; newest first within each.
fn rank(s: &SessionView) -> u8 { match (s.live, s.level) { (_, Level::You) => 0, (_, Level::Failed) => 1, (true, Level::Busy) => 2, (_, Level::Ready) => 3, _ => 4 } }

/// What the last snapshot looked like, to see what changed.
struct Seen { level: HashMap<String, (Level, bool)>, tokens: HashMap<String, u64>, done: HashMap<String, HashSet<u32>>, act: HashMap<String, String> }

enum FxKind {
    /// Token packet: rides the project's lane into the hole.
    Packet { path: String, col: Color32 },
    /// Ping rings around a planet.
    Ring { sid: String, col: Color32 },
    /// A board step turned done: burst on its star plus its title.
    Burst { path: String, step: u32, title: String },
}
struct Fx { t0: f32, kind: FxKind }

/// What a click in the scene asks for (the caller opens it in the side panel).
#[derive(Clone, Debug, PartialEq)]
pub enum GameAction {
    /// "Classic view": leave game mode.
    Classic,
    /// A planet or roster card: that chat (session id).
    Chat(String),
    /// A star: that project's Dev board (project path).
    Board(String),
    /// "+ New chat".
    New,
    /// "Tech": the tech cards in the side panel.
    Tech,
    /// "Events": open events in the side panel.
    Events,
    /// "Policy": civic, edicts and traditions in the side panel.
    Policy,
    /// "Planets" or an unclaimed star: outposts, planets and buildings in the side panel.
    Planets,
}

/// What the pointer is over in the scene.
enum Hit { Chat(usize), Star(usize), Res(usize), Wild(usize), Rival(usize) }

pub struct GameView {
    /// Each planet's place on its orbit (radians), by session id: advances while it works, stays put when other chats come and go.
    phase: HashMap<String, f32>,
    seen: Option<Seen>,
    fx: Vec<Fx>,
    /// When each new chat appeared (its planet fades in).
    born: HashMap<String, f32>,
    /// Where things were drawn this frame (effects find their target here): planets by session id, stars by project path, constellation stars by (path, step).
    planet_at: HashMap<String, Pos2>,
    star_at: HashMap<String, Pos2>,
    step_at: HashMap<(String, u32), Pos2>,
    last_t: f32,
    /// The empire (loaded on the first frame); `persist` = save it (false for `--demo empire`).
    empire: Option<Empire>,
    persist: bool,
    /// When an event changed the empire (wall ms; saved ~3 s later). Passive income needs no save: it is paid from `last_tick` on load.
    dirty_at: Option<f64>,
    /// Last save started (wall ms): passive income is also saved every 5 min, so a restart doesn't lose it.
    saved_at: f64,
    /// When each chat started needing you (wall ms), for Influence.
    you_since: HashMap<String, f64>,
    /// Last frame's project stars (name, path, colour) and unclaimed star spots, for the Planets tab.
    shown: Vec<(String, String, Color32)>,
    wild_at: Vec<Option<Pos2>>,
    /// Rival empires' spots at the map edge, and the busiest project's path (where a Dyson Sphere goes; "" = none).
    rival_at: Vec<Option<Pos2>>,
    top_path: String,
    /// `--demo empire`: put a few buildings on the first stars once they are known.
    demo_fill: bool,
    /// The civic picker was opened automatically this run.
    civic_asked: bool,
}

impl Default for GameView { fn default() -> Self { Self::new() } }

impl GameView {
    pub fn new() -> Self { GameView { phase: HashMap::new(), seen: None, fx: vec![], born: HashMap::new(), planet_at: HashMap::new(), star_at: HashMap::new(), step_at: HashMap::new(), last_t: f32::NEG_INFINITY, empire: None, persist: PERSIST, dirty_at: None, saved_at: 0.0, you_since: HashMap::new(), shown: vec![], wild_at: vec![], rival_at: vec![], top_path: String::new(), demo_fill: false, civic_asked: false } }

    /// `--demo empire`: a sample empire that is never saved.
    pub fn demo_empire(&mut self) {
        if self.persist || self.empire.is_none() { self.empire = Some(Empire::demo(now_ms())); self.persist = false; self.demo_fill = true; }
    }

    /// Loads the empire on first use, pays passive income, and saves (off the UI thread) a few seconds after an event changed it.
    fn economy(&mut self, now: f64) {
        let persist = self.persist;
        let e = self.empire.get_or_insert_with(|| if persist { Empire::load(&Empire::path()) } else { Empire::default() });
        if (e.tick(now) && e.log.last().is_some_and(|l| l.ts == now)) || now - self.saved_at > 300_000.0 { self.dirty_at.get_or_insert(now); }
        if e.seed == 0 { e.seed_at(now); self.dirty_at.get_or_insert(now); }
        if e.tech_step(now) | e.event_step(now) { self.dirty_at.get_or_insert(now); }
        let Some(at) = self.dirty_at else { return };
        if now - at < 3000.0 || !persist || crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { if !persist { self.dirty_at = None; } return; }
        static SAVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if SAVING.swap(true, std::sync::atomic::Ordering::SeqCst) { return; } // one save at a time; this one goes next frame
        self.dirty_at = None;
        self.saved_at = now;
        let copy = e.clone();
        std::thread::spawn(move || { copy.save(&Empire::path()); SAVING.store(false, std::sync::atomic::Ordering::SeqCst); });
    }

    /// The Tech tab (game side panel): per field, 3 cards to pick from, or the chosen tech filling with Research.
    pub fn tech_panel(&mut self, ui: &mut egui::Ui) {
        let now = now_ms();
        let Some(e) = self.empire.as_mut() else { return };
        let mut picked = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(8.0);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 4)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Research").font(bold(12.5)).color(RES_COLS[empire::RESEARCH]));
                    ui.label(egui::RichText::new(format!("{} in stock · {}/h", amount(e.stock[empire::RESEARCH]), per_h(e.per_hour(now)[empire::RESEARCH]))).font(FontId::monospace(10.5)).color(SUB));
                });
                ui.label(egui::RichText::new("Pick one card per field; Research fills it. A field left alone picks by itself after 6 h.").size(10.5).color(DIM));
                for f in 0..3 {
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new(empire::FIELDS[f].to_uppercase()).font(FontId::monospace(10.0)).color(DIMV));
                    ui.add_space(4.0);
                    if let Some(t) = e.fields[f].chosen.as_deref().and_then(empire::tech) {
                        let frac = (e.fields[f].progress / t.cost).clamp(0.0, 1.0) as f32;
                        tech_card(ui, t, Some(frac), false);
                    } else if e.fields[f].offers.is_empty() {
                        ui.label(egui::RichText::new("Everything in this field is researched.").size(11.5).color(DIM));
                    } else {
                        let offers = e.fields[f].offers.clone();
                        for id in offers {
                            let Some(t) = empire::tech(&id) else { continue };
                            if tech_card(ui, t, None, true) && e.pick(f, &id) { picked = true; }
                            ui.add_space(6.0);
                        }
                    }
                }
                if !e.done.is_empty() {
                    ui.add_space(14.0);
                    ui.label(egui::RichText::new("RESEARCHED").font(FontId::monospace(10.0)).color(DIMV));
                    for t in e.done.iter().filter_map(|id| empire::tech(id)) {
                        ui.label(egui::RichText::new(format!("{} · {}", t.name, empire::mods_text(t))).size(11.0).color(SUB));
                    }
                }
                ui.add_space(12.0);
            });
        });
        if picked { self.dirty_at.get_or_insert(now); }
    }

    /// The Events tab (game side panel): open events with their choices; answering applies the effects.
    pub fn events_panel(&mut self, ui: &mut egui::Ui) {
        let now = now_ms();
        let Some(e) = self.empire.as_mut() else { return };
        let mut answer: Option<(String, usize)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(8.0);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 4)).show(ui, |ui| {
                ui.label(egui::RichText::new("Nothing here is urgent: an event nobody answers takes its default choice after 24 h.").size(10.5).color(DIM));
                if e.open.is_empty() {
                    ui.add_space(14.0);
                    ui.label(egui::RichText::new("No open events. Survey sweeps and milestones bring new ones.").size(12.0).color(SUB));
                }
                for o in e.open.clone() {
                    let Some(ev) = empire::events::event(&o.id) else { continue };
                    ui.add_space(14.0);
                    egui::Frame::new().fill(PANEL_BG).stroke(Stroke::new(1.0, PANEL_BD)).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(ev.title).font(bold(13.0)).color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let h = Empire::left_ms(&o, now) / 3_600_000.0;
                                ui.label(egui::RichText::new(format!("{h:.0} h left")).font(FontId::monospace(10.0)).color(DIMV));
                            });
                        });
                        ui.label(egui::RichText::new(ev.text).size(11.5).color(SUB));
                        for (i, ch) in ev.choices.iter().enumerate() {
                            ui.add_space(6.0);
                            let fx = empire::events::effects_text(ch);
                            let mut label = ch.text.to_string();
                            if i == ev.default { label.push_str("  (default)"); }
                            if button(ui, &label, Btn::Normal, false).clicked() { answer = Some((o.id.clone(), i)); }
                            let more = if ch.next.is_some() { if fx.is_empty() { "something follows".to_string() } else { format!("{fx} · something follows") } } else { fx };
                            if !more.is_empty() { ui.label(egui::RichText::new(more).font(FontId::monospace(10.0)).color(OK)); }
                        }
                    });
                }
                ui.add_space(12.0);
            });
        });
        if let Some((id, i)) = answer { if e.resolve(&id, i, now) { self.dirty_at.get_or_insert(now); } }
    }

    /// The Policy tab (game side panel): civic (picked once, resettable), edicts (Influence, timed), traditions and ascension perks (Unity).
    pub fn policy_panel(&mut self, ui: &mut egui::Ui) {
        let now = now_ms();
        let shown = self.shown.clone();
        let Some(e) = self.empire.as_mut() else { return };
        let mut changed = false;
        let mono = |s: String, c: Color32| egui::RichText::new(s).font(FontId::monospace(10.5)).color(c);
        let head = |ui: &mut egui::Ui, s: String| { ui.add_space(14.0); ui.label(egui::RichText::new(s).font(FontId::monospace(10.0)).color(DIMV)); ui.add_space(4.0); };
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(8.0);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 4)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for r in [empire::INFLUENCE, empire::UNITY] {
                        ui.label(egui::RichText::new(empire::NAMES[r]).font(bold(12.0)).color(RES_COLS[r]));
                        ui.label(mono(amount(e.stock[r]), SUB));
                        ui.add_space(6.0);
                    }
                });
                // Galactic Community and the crisis.
                head(ui, format!("GALACTIC COMMUNITY · one rule per week, voted when the weekly limit resets · run {}", e.legacy + 1));
                if let Some(l) = empire::crisis::law(&e.law) {
                    ui.label(egui::RichText::new(format!("Law of the week: {}", l.name)).font(semibold(12.0)).color(WARM));
                    ui.label(mono(format!("{} · {}", empire::mods_text_of(l.mods), l.text), SUB));
                } else if e.vote.is_empty() {
                    ui.label(egui::RichText::new("No law this week. The next vote opens when the weekly limit resets.").size(11.0).color(DIM));
                }
                for id in e.vote.clone() {
                    let Some(l) = empire::crisis::law(&id) else { continue };
                    egui::Frame::new().fill(PANEL_BG).stroke(Stroke::new(1.0, PANEL_BD)).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new(l.name).font(bold(13.0)).color(Color32::WHITE));
                        ui.label(egui::RichText::new(format!("{} · {}", empire::mods_text_of(l.mods), l.text)).size(11.0).color(SUB));
                        ui.add_space(4.0);
                        if button(ui, "Enact for the week", Btn::Primary, false).clicked() && e.cast(&id, now) { changed = true; }
                    });
                    ui.add_space(6.0);
                }
                if e.legacy > 0 { ui.label(mono(format!("Legacy of {} finished run{}: +{:.0}% income", e.legacy, if e.legacy == 1 { "" } else { "s" }, e.legacy_pct()), OK)); }
                if let Some(c) = &e.crisis {
                    head(ui, "THE CRISIS".into());
                    ui.label(egui::RichText::new(format!("{} ships out of the black hole · {} hit{} so far · next in {:.1} h", c.power, c.waves, if c.waves == 1 { "" } else { "s" }, ((c.next - now) / 3_600_000.0).max(0.0))).font(semibold(12.0)).color(Color32::from_rgb(0xff, 0x7a, 0x6a)));
                    ui.label(egui::RichText::new(format!("Ships parked at home ({} now) fight it; build more in the Planets tab. A lost fight wears it down. Beating it ends the run and starts a new empire with a legacy bonus.", e.ships_at(fleet::HOME))).size(10.5).color(SUB));
                } else if e.crisis_warned() {
                    head(ui, "WARNING".into());
                    ui.label(egui::RichText::new(format!("Something is stirring in the black hole: it arrives in {:.1} days with {} ships. Build a fleet at home ({} ships now).", e.crisis_in(now) / 86_400_000.0, empire::crisis::crisis_power(e.legacy), e.ships_at(fleet::HOME))).size(11.0).color(WARM));
                } else if e.run_start > 0.0 {
                    ui.label(egui::RichText::new(format!("A crisis is due about {:.0} days into the run; you get a week's warning.", empire::crisis::CRISIS_AFTER / 86_400_000.0)).size(10.5).color(DIM));
                }
                // Civic.
                if e.civic.is_empty() {
                    head(ui, "CHOOSE A CIVIC · how your empire works".into());
                    for c in policy::CIVICS.iter() {
                        egui::Frame::new().fill(PANEL_BG).stroke(Stroke::new(1.0, PANEL_BD)).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(egui::RichText::new(c.name).font(bold(13.0)).color(Color32::WHITE));
                            ui.label(egui::RichText::new(c.text).size(11.0).color(SUB));
                            ui.add_space(4.0);
                            if button(ui, "Adopt", Btn::Primary, false).clicked() && e.set_civic(c.id) { changed = true; }
                        });
                        ui.add_space(6.0);
                    }
                } else {
                    let c = policy::civic(&e.civic);
                    head(ui, "CIVIC".into());
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(c.map_or("?", |c| c.name)).font(bold(13.0)).color(Color32::WHITE));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if button(ui, "Reset", Btn::Ghost, true).on_hover_text("Forget the civic and pick another one").clicked() && e.reset_civic() { changed = true; }
                        });
                    });
                    ui.label(egui::RichText::new(c.map_or("", |c| c.text)).size(11.0).color(SUB));
                }
                // Edicts.
                head(ui, format!("EDICTS · {}/{} running · paid in Influence", e.edicts.len(), policy::MAX_EDICTS));
                for a in e.edicts.clone() {
                    let Some(d) = policy::edict(&a.id) else { continue };
                    let name = if a.target.is_empty() { d.name.to_string() } else { format!("{} {}", d.name, shown.iter().find(|s| s.1 == a.target).map_or(a.target.as_str(), |s| s.0.as_str())) };
                    ui.label(mono(format!("{name} · {:.0} min left", ((a.until - now) / 60_000.0).max(0.0)), OK));
                }
                if e.edicts.len() >= policy::MAX_EDICTS { ui.label(egui::RichText::new("All edict slots are busy.").size(10.5).color(DIM)); }
                for d in policy::EDICTS.iter() {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(d.name).font(semibold(12.0)).color(TEXT));
                    ui.label(egui::RichText::new(format!("{} · {:.0} h · {:.0} Influence", d.text, d.hours, d.cost)).size(10.5).color(SUB));
                    let can = e.stock[empire::INFLUENCE] + 1e-9 >= d.cost && e.edicts.len() < policy::MAX_EDICTS;
                    ui.horizontal_wrapped(|ui| {
                        if d.id == "focus" {
                            if shown.is_empty() { ui.label(egui::RichText::new("No project stars yet.").size(10.5).color(DIM)); }
                            for (name, path, col) in &shown {
                                let r = button(ui, name, if can { Btn::Normal } else { Btn::Ghost }, true);
                                if r.on_hover_text(format!("2x event income from {name}'s chats for {:.0} h", d.hours)).clicked() && can && e.enact(d.id, path, now) { changed = true; }
                                let _ = col;
                            }
                        } else if button(ui, "Enact", if can { Btn::Normal } else { Btn::Ghost }, true).clicked() && can && e.enact(d.id, "", now) { changed = true; }
                    });
                }
                // Traditions.
                let n = e.traditions.iter().filter_map(|t| policy::trad(t)).filter(|t| !t.ascension).count();
                head(ui, format!("TRADITIONS · paid in Unity · ascension perks need {} traditions", policy::ASC_NEEDS));
                for t in policy::TRADS.iter() {
                    let own = e.traditions.iter().any(|d| d == t.id);
                    ui.horizontal(|ui| {
                        ui.set_min_height(26.0);
                        ui.label(egui::RichText::new(t.name).font(semibold(12.0)).color(if own { WARM } else { TEXT }));
                        ui.label(mono(policy::mods_line(t.mods), SUB));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if own { ui.label(mono("ADOPTED".into(), WARM)); return; }
                            let can = e.can_adopt(t.id);
                            let tip = if t.ascension && n < policy::ASC_NEEDS { format!("Adopt {} traditions first", policy::ASC_NEEDS) } else if can { t.text.to_string() } else { "Not enough Unity yet".to_string() };
                            if button(ui, &format!("{:.0} Unity", t.cost), if can { Btn::Normal } else { Btn::Ghost }, true).on_hover_text(tip).clicked() && can && e.adopt(t.id) { changed = true; }
                        });
                    });
                }
                ui.add_space(12.0);
            });
        });
        if changed { self.dirty_at.get_or_insert(now); }
    }

    /// The Planets tab (game side panel): outposts on unclaimed stars (Influence), then each project star's planets with building slots.
    pub fn planets_panel(&mut self, ui: &mut egui::Ui) {
        let now = now_ms();
        let shown = self.shown.clone();
        let top = self.top_path.clone();
        let top_name = shown.iter().find(|s| s.1 == top).map_or(String::new(), |s| s.0.clone());
        let on_map: Vec<bool> = (0..WILDS).map(|k| self.wild_at.get(k).is_some_and(|w| w.is_some())).collect();
        let Some(e) = self.empire.as_mut() else { return };
        let seed = e.seed_at(now);
        let mut changed = false;
        let mono = |s: String, c: Color32| egui::RichText::new(s).font(FontId::monospace(10.5)).color(c);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(8.0);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 4)).show(ui, |ui| {
                let rate = e.per_hour(now);
                ui.horizontal_wrapped(|ui| {
                    for r in [empire::INFLUENCE, empire::ENERGY, empire::MINERALS] {
                        ui.label(egui::RichText::new(empire::NAMES[r]).font(bold(12.0)).color(RES_COLS[r]));
                        ui.label(mono(format!("{} · {}/h", amount(e.stock[r]), per_h(rate[r])), SUB));
                        ui.add_space(6.0);
                    }
                });
                ui.label(egui::RichText::new("Outposts and buildings pay every hour, also while the app is closed (up to 8 h).").size(10.5).color(DIM));
                ui.add_space(12.0);
                let cost = ex::outpost_cost(e.outposts.len());
                ui.label(egui::RichText::new(format!("OUTPOSTS · {}/{WILDS} · next {cost:.0} Influence", e.outposts.len())).font(FontId::monospace(10.0)).color(DIMV));
                ui.add_space(4.0);
                for (k, &shown_here) in on_map.iter().enumerate() {
                    let w = ex::wild(seed, k);
                    let own = e.outposts.contains(&k);
                    let guard = e.leviathan(k);
                    ui.horizontal(|ui| {
                        ui.set_min_height(28.0);
                        ui.label(egui::RichText::new(w.name).font(semibold(12.0)).color(if own { WARM } else { TEXT }));
                        ui.label(mono(format!("+{} {}/h", w.per_h, empire::NAMES[w.res]), RES_COLS[w.res]));
                        if !shown_here { ui.label(mono("off map".into(), DIMV)).on_hover_text("No room for this star in the scene at this window size"); }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if own { ui.label(mono("OUTPOST".into(), WARM)); return; }
                            if let Some(g) = &guard { ui.label(mono(format!("guarded · power {}", g.power), Color32::from_rgb(0xff, 0x7a, 0x6a))).on_hover_text(format!("{} guards this star: slay it with a fleet first (Fleet section below)", g.name)); return; }
                            let can = e.stock[empire::INFLUENCE] + 1e-9 >= cost;
                            let r = button(ui, &format!("Claim · {cost:.0}"), if can { Btn::Normal } else { Btn::Ghost }, true);
                            if r.on_hover_text(format!("Build an outpost for {cost:.0} Influence{}", if can { "" } else { " (not enough yet)" })).clicked() && can && e.claim(k, now) { changed = true; }
                        });
                    });
                }
                ui.add_space(14.0);
                let red = Color32::from_rgb(0xff, 0x7a, 0x6a);
                let home = e.ships_at(fleet::HOME);
                ui.label(egui::RichText::new(format!("FLEET · {home} at home · {} Alloys each", fleet::SHIP_COST)).font(FontId::monospace(10.0)).color(DIMV));
                ui.label(egui::RichText::new("Ships fight Leviathans that guard stars. A fight takes 8-15 min and finishes by itself, also while the app is closed.").size(10.5).color(DIM));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for n in [1u32, 5] {
                        let can = e.stock[empire::ALLOYS] + 1e-9 >= fleet::SHIP_COST * n as f64;
                        let r = button(ui, &format!("Build {n} · {:.0} Alloys", fleet::SHIP_COST * n as f64), if can { Btn::Normal } else { Btn::Ghost }, true);
                        if r.on_hover_text(if can { "Ships park at the core" } else { "Not enough Alloys yet (Foundries and subagent runs make them)" }).clicked() && can && e.build_ships(n, now) { changed = true; }
                    }
                });
                for k in 0..WILDS {
                    let w = ex::wild(seed, k);
                    if let Some(b) = e.battle_at(k) {
                        let g = e.leviathan(k).map_or("", |g| g.name);
                        ui.label(mono(format!("{} ships vs {g} at {} · {:.0} min left", b.ships, w.name, ((b.end - now) / 60_000.0).max(0.0)), red));
                    }
                    let parked = e.ships_at(k);
                    if parked > 0 { ui.label(mono(format!("{parked} ship{} parked at {}", if parked == 1 { "" } else { "s" }, w.name), WARM)); }
                }
                for k in 0..WILDS {
                    let (Some(g), None) = (e.leviathan(k), e.battle_at(k)) else { continue };
                    let w = ex::wild(seed, k);
                    ui.horizontal(|ui| {
                        ui.set_min_height(26.0);
                        ui.label(mono(format!("{} · {} · power {}", g.name, w.name, g.power), red));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let can = home > 0;
                            let r = button(ui, &format!("Attack with {home}"), if can { Btn::Normal } else { Btn::Ghost }, true);
                            let tip = if home == 0 { "No ships at home".to_string() } else if home <= g.power { format!("Risky: it counts as {} ships, you have {home}", g.power) } else { format!("{home} ships against power {}", g.power) };
                            if r.on_hover_text(tip).clicked() && can && e.attack(k, home, now) { changed = true; }
                        });
                    });
                }
                ui.add_space(14.0);
                ui.label(egui::RichText::new("MEGASTRUCTURES · take days, finish by themselves").font(FontId::monospace(10.0)).color(DIMV));
                for d in endgame::MEGAS.iter() {
                    ui.add_space(4.0);
                    egui::Frame::new().fill(PANEL_BG).stroke(Stroke::new(1.0, PANEL_BD)).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let cost = d.cost.iter().map(|&(r, a)| format!("{a:.0} {}", empire::NAMES[r])).collect::<Vec<_>>().join(" + ");
                        ui.label(egui::RichText::new(d.name).font(bold(12.5)).color(Color32::WHITE));
                        ui.label(mono(format!("{} · {}", d.text, empire::mods_text_of(d.mods)), SUB));
                        match e.mega_state(d.id).cloned() {
                            Some(m) => {
                                let f = m.frac(now) as f32;
                                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), egui::Sense::hover());
                                ui.painter().rect_filled(r, CornerRadius::same(4), white(0.08));
                                ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(r.width() * f, r.height())), CornerRadius::same(4), if m.done { OK } else { RES_COLS[empire::ENERGY] });
                                let left = (m.end - now).max(0.0) / 3_600_000.0;
                                let at = if d.top && !top_name.is_empty() && m.at == top { format!(" on {top_name}") } else { String::new() };
                                ui.label(mono(if m.done { format!("BUILT{at}") } else { format!("{:.0}% · {}{at}", f * 100.0, if left >= 24.0 { format!("{:.1} days left", left / 24.0) } else { format!("{left:.0} h left") }) }, if m.done { OK } else { WARM }));
                            }
                            None => {
                                let why = e.mega_block(d.id, !top.is_empty());
                                ui.horizontal(|ui| {
                                    let r = button(ui, &format!("Build · {cost}"), if why.is_none() { Btn::Normal } else { Btn::Ghost }, true);
                                    let tip = why.clone().unwrap_or_else(|| format!("{:.0} days{}", d.days, if d.top { format!(", on {top_name}") } else { String::new() }));
                                    if r.on_hover_text(tip).clicked() && why.is_none() && e.start_mega(d.id, &top, now) { changed = true; }
                                });
                                ui.label(mono(why.unwrap_or_else(|| format!("{:.0} days", d.days)), DIMV));
                            }
                        }
                    });
                }
                ui.add_space(14.0);
                ui.label(egui::RichText::new(format!("RIVALS · {} at the map edge", e.rivals.len())).font(FontId::monospace(10.0)).color(DIMV));
                ui.label(egui::RichText::new("They grow on their own timers (also while the app is closed), claim free stars and may declare war. A war is settled 6 h later by your ships at home; with none, nothing is lost. A trade pact keeps the peace.").size(10.5).color(DIM));
                if e.rivals.is_empty() { ui.add_space(4.0); ui.label(egui::RichText::new("Nobody has shown up yet.").size(11.5).color(DIM)); }
                for i in 0..e.rivals.len() {
                    ui.add_space(6.0);
                    let (name, c) = endgame::rival_info(seed, i);
                    let r = e.rivals[i].clone();
                    let (pact, war) = (e.pact_on(i, now), r.war_end > 0.0);
                    egui::Frame::new().fill(PANEL_BG).stroke(Stroke::new(1.0, if war { red } else { PANEL_BD })).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(name).font(bold(12.5)).color(RIVAL_COLS[c]));
                            ui.label(mono(format!("power {:.0} · {} star{}", r.power, r.stars.len(), if r.stars.len() == 1 { "" } else { "s" }), SUB));
                        });
                        for &k in &r.stars { ui.label(mono(format!("holds {}", ex::wild(seed, k).name), DIM)); }
                        let home = e.ships_at(fleet::HOME);
                        if war {
                            let n = endgame::strength(r.power);
                            ui.label(mono(format!("WAR: {n} ships attack in {:.1} h · {home} at home", ((r.war_end - now) / 3_600_000.0).max(0.0)), red)).on_hover_text("Ships at home defend, win and the rival loses a star and power; lose and the home fleet is gone. Build more ships in the Fleet section.");
                        } else if pact {
                            ui.label(mono(format!("trade pact · {:.0} h left · no war while it holds", ((r.pact_until - now) / 3_600_000.0).max(0.0)), OK));
                        } else {
                            ui.horizontal(|ui| {
                                let can = e.stock[empire::INFLUENCE] + 1e-9 >= endgame::PACT_COST;
                                let b = button(ui, &format!("Trade pact · {:.0} Influence", endgame::PACT_COST), if can { Btn::Normal } else { Btn::Ghost }, true);
                                let tip = format!("{:.0} h: +{} per hour and no war from {name}{}", endgame::PACT_MS / 3_600_000.0, endgame::PACT_RATE.iter().map(|&(r, a)| format!("{a} {}", empire::NAMES[r])).collect::<Vec<_>>().join(", "), if can { "" } else { " (not enough Influence yet)" });
                                if b.on_hover_text(tip).clicked() && can && e.trade(i, now) { changed = true; }
                                if r.truce > now { ui.label(mono(format!("truce {:.0} h", (r.truce - now) / 3_600_000.0), DIMV)); }
                            });
                        }
                    });
                }
                ui.add_space(14.0);
                ui.label(egui::RichText::new("PLANETS").font(FontId::monospace(10.0)).color(DIMV));
                if shown.is_empty() { ui.add_space(4.0); ui.label(egui::RichText::new("No project stars yet.").size(11.5).color(DIM)); }
                for (name, path, col) in &shown {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(name).font(bold(13.0)).color(*col));
                    for (i, pl) in ex::planets_of(path).iter().enumerate() {
                        ui.add_space(6.0);
                        let built = e.built(path, i);
                        egui::Frame::new().fill(PANEL_BG).stroke(Stroke::new(1.0, PANEL_BD)).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(format!("{name} {}", ex::roman(i))).font(bold(12.0)).color(Color32::WHITE));
                                ui.label(mono(format!("{} · {}/{} slots", pl.kind, built.len(), pl.slots), DIMV));
                            });
                            for &b in &built { ui.label(mono(format!("{} · {}", ex::BUILDINGS[b].name, ex::rate_text(&ex::BUILDINGS[b])), OK)); }
                            if built.len() < pl.slots {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    for (bi, bd) in ex::BUILDINGS.iter().enumerate() {
                                        let can = bd.cost.iter().all(|&(r, a)| e.stock[r] + 1e-9 >= a);
                                        // Not affordable: a dim borderless button that does nothing (a disabled child ui would break the wrapping).
                                        let r = button(ui, &format!("{} · {}", bd.name, ex::cost_text(bd)), if can { Btn::Normal } else { Btn::Ghost }, true);
                                        let tip = format!("{} · {}{}", ex::rate_text(bd), bd.text, if can { "" } else { " (not enough yet)" });
                                        if r.on_hover_text(tip).clicked() && can && e.build(path, i, bi, now) { changed = true; }
                                    }
                                });
                            }
                        });
                    }
                }
                ui.add_space(12.0);
            });
        });
        if changed { self.dirty_at.get_or_insert(now); }
    }

    /// Diffs this snapshot against the last one and queues effects. The first snapshot (and the first after the scene was hidden) only records.
    fn events(&mut self, snap: &Snapshot, systems: &[System], chats: &[Chat], t: f32) {
        let mut now = Seen { level: HashMap::new(), tokens: HashMap::new(), done: HashMap::new(), act: HashMap::new() };
        for s in &snap.sessions {
            now.level.insert(s.session_id.clone(), (s.level, s.live));
            if let Some(a) = &s.last_activity { now.act.insert(s.session_id.clone(), a.clone()); }
        }
        let mut work: Vec<Event> = vec![];
        // (session id, chat name, model, what it did) for the leaders.
        let mut lead: Vec<(String, String, Option<String>, Act)> = vec![];
        let wall = now_ms();
        for (sid, (o, i)) in &snap.usage.per_session_today { now.tokens.insert(sid.clone(), o + i); }
        for (path, b) in &snap.boards { now.done.insert(path.clone(), b.steps.iter().filter(|s| s.status == Status::Done).map(|s| s.id).collect()); }
        let stale = t - self.last_t > 1.0;
        if stale { self.fx.clear(); self.born.clear(); }
        if let (Some(old), false, true) = (&self.seen, stale, snap.ready) {
            for ch in chats {
                let s = ch.s;
                let sid = &s.session_id;
                let path = ch.sys.map(|i| systems[i].path.clone()).unwrap_or_default();
                match old.level.get(sid) {
                    None => { self.born.insert(sid.clone(), t); }
                    Some(&(was, _)) => {
                        if was != Level::You && s.level == Level::You {
                            self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: sid.clone(), col: Color32::from_rgb(0xff, 0x4d, 0x6d) } });
                            self.you_since.insert(sid.clone(), wall);
                        }
                        if was == Level::You && s.level == Level::Busy { self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: sid.clone(), col: OK } }); }
                        if was == Level::You && s.level != Level::You {
                            if let Some(since) = self.you_since.remove(sid) { if s.level == Level::Busy { work.push(Event::Answered { chat: s.name.clone(), secs: (wall - since) / 1000.0 }); } }
                        }
                        if was == Level::Busy && s.level == Level::Ready { work.push(Event::ChatFinished { chat: s.name.clone() }); lead.push((sid.clone(), s.name.clone(), s.model.clone(), Act::Finish)); }
                    }
                }
                // A new tool run (sampled: a tool that starts and ends between two snapshots isn't seen).
                if let Some(a) = s.last_activity.as_deref().filter(|a| old.act.get(sid).map(String::as_str) != Some(*a)) {
                    if let Some(tool) = empire::tool_kind(a) { work.push(Event::ToolRun { chat: s.name.clone(), tool }); lead.push((sid.clone(), s.name.clone(), s.model.clone(), Act::Tool(tool))); }
                }
                if let (Some(&was), Some(&is)) = (old.tokens.get(sid), now.tokens.get(sid)) {
                    if is > was {
                        let n = (1 + (is - was) / 20_000).min(4) as usize;
                        for k in 0..n { self.fx.push(Fx { t0: t + k as f32 * 0.18, kind: FxKind::Packet { path: path.clone(), col: tool_col(s.last_activity.as_deref()) } }); }
                    }
                }
            }
            for (path, ids) in &now.done {
                let Some(was) = old.done.get(path) else { continue };
                let Some(b) = snap.boards.get(path) else { continue };
                let mut cleared: HashSet<usize> = HashSet::new();
                for st in b.steps.iter().filter(|st| ids.contains(&st.id) && !was.contains(&st.id)) {
                    self.fx.push(Fx { t0: t, kind: FxKind::Burst { path: path.clone(), step: st.id, title: format!("{}. {}", st.id, st.title) } });
                    work.push(Event::StepDone { title: format!("{}. {}", st.id, st.title) });
                    if let Some(i) = b.stage_of(st.id).filter(|&i| b.staged && b.stage_done(i)) { cleared.insert(i); }
                }
                let mut cleared: Vec<usize> = cleared.into_iter().collect();
                cleared.sort();
                for i in cleared {
                    let clean = !chats.iter().any(|c| c.s.level == Level::Failed && c.sys.is_some_and(|k| systems[k].path == *path));
                    let stage = if b.stages[i].title.is_empty() { format!("stage {}", i + 1) } else { b.stages[i].title.clone() };
                    work.push(Event::StageCleared { stage, clean });
                }
            }
        }
        if self.fx.len() > 80 { let n = self.fx.len() - 80; self.fx.drain(..n); }
        if !work.is_empty() {
            if let Some(e) = self.empire.as_mut() {
                let day = ((wall + crate::history::local_offset_ms()) / 86_400_000.0).floor() as i64;
                let storm = snap.limits.five_hour.as_ref().is_some_and(|l| l.pct > 90.0);
                e.ctx.busy = chats.iter().filter(|c| c.s.level == Level::Busy).count();
                e.ctx.hour = (((wall + crate::history::local_offset_ms()) / 3_600_000.0).floor() as i64).rem_euclid(24) as u32;
                e.ctx.proj = chats.iter().filter_map(|c| c.sys.map(|k| (c.s.name.clone(), systems[k].path.clone()))).collect();
                for (sid, name, model, act) in &lead { e.leader_note(sid, name, model.as_deref(), *act, wall); }
                for ev in &work { e.apply(ev, wall, day, storm); }
                self.dirty_at.get_or_insert(wall);
            }
        }
        self.you_since.retain(|sid, _| now.level.get(sid).is_some_and(|&(l, _)| l == Level::You));
        self.seen = if snap.ready { Some(now) } else { None };
        self.last_t = t;
    }

    /// Draws the scene into `rect`; `selected` = the chat open in the side panel (ringed). Returns what was clicked.
    pub fn draw(&mut self, ui: &mut egui::Ui, snap: &Snapshot, rect: Rect, selected: Option<&str>) -> Option<GameAction> {
        let t = ui.input(|i| i.time) as f32;
        let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.1);
        // ~60 fps, only while the scene is on screen (a minimised or hidden window draws nothing, so nothing keeps it awake).
        if ui.is_rect_visible(rect) && !ui.input(|i| i.viewport().minimized == Some(true)) { ui.ctx().request_repaint_after(Duration::from_millis(16)); }
        // Chats worth showing: open ones and finished ones still listed (closed sessions stay out), most urgent first.
        let mut shown: Vec<&SessionView> = snap.sessions.iter().filter(|s| s.live || s.level != Level::Done).collect();
        shown.sort_by(|a, b| rank(a).cmp(&rank(b)).then(b.last_ts.max(b.started_at).partial_cmp(&a.last_ts.max(a.started_at)).unwrap_or(std::cmp::Ordering::Equal)));
        shown.truncate(MAX_CHATS);
        let chats: Vec<Chat> = shown.iter().map(|s| Chat { s, sys: None }).collect();
        let (systems, chats) = systems(snap, chats);
        let lay = layout(systems.len(), chats.len(), rect);
        self.economy(now_ms());
        if let Some(e) = self.empire.as_mut() {
            if self.persist && e.week_step(snap.limits.seven_day.as_ref().and_then(|l| l.resets_at), now_ms()) { self.dirty_at.get_or_insert(now_ms()); }
        }
        let seed = self.empire.as_ref().map_or(1, |e| e.seed);
        let wilds = wild_spots(&lay, rect, seed);
        self.top_path = systems.iter().filter(|s| !s.path.is_empty()).max_by_key(|s| (s.chats.len(), std::cmp::Reverse(s.name.clone()))).map(|s| s.path.clone()).unwrap_or_default();
        self.shown = systems.iter().filter(|s| !s.path.is_empty()).map(|s| (s.name.clone(), s.path.clone(), s.color)).collect();
        if self.demo_fill {
            if let Some(e) = self.empire.as_mut() {
                for (k, (_, path, _)) in self.shown.iter().take(2).enumerate() {
                    if k == 0 { e.builds.push((path.clone(), 0, 0)); e.builds.push((path.clone(), 0, 2)); } else { e.builds.push((path.clone(), 0, ex::FOUNDRY)); }
                }
            }
            if let (Some(e), Some((_, path, _))) = (self.empire.as_mut(), self.shown.first()) {
                if !e.megas.iter().any(|m| m.id == "dyson") { let now = now_ms(); e.megas.push(endgame::Mega { id: "dyson".into(), at: path.clone(), start: now - 2.6 * 86_400_000.0, end: now + 1.4 * 86_400_000.0, done: false }); }
            }
            self.demo_fill = self.shown.is_empty();
        }
        self.events(snap, &systems, &chats, t);
        self.planet_at.clear(); self.star_at.clear(); self.step_at.clear();
        let p = ui.painter_at(rect);

        backdrop(&p, rect, &lay);
        let five = snap.limits.five_hour.as_ref().map(|l| (l.pct as f32 / 100.0).clamp(0.0, 1.0));
        let week = snap.limits.seven_day.as_ref().map(|l| (l.pct as f32 / 100.0).clamp(0.0, 1.0));
        // Warp lanes first (under everything), then the hole, then the systems.
        for (i, sys) in systems.iter().enumerate() {
            let busy = sys.chats.iter().any(|&c| chats[c].s.live && chats[c].s.level == Level::Busy);
            lane(&p, &lay, lay.systems[i], sys.color, busy, t);
        }
        hole(&p, &lay, five, week, t);
        let now_w = now_ms();
        if let Some(e) = self.empire.as_ref() { crisis_mark(&p, &lay, e, now_w, t); }
        if let Some(m) = self.empire.as_ref().and_then(|e| e.mega_state("decompressor")) { decompressor(&p, &lay, m.frac(now_w) as f32, m.done, t); }
        if let Some(m) = self.empire.as_ref().and_then(|e| e.mega_state("dyson")) {
            if let Some(i) = systems.iter().position(|s| !s.path.is_empty() && s.path == m.at) { dyson(&p, lay.systems[i], lay.sc, m.frac(now_w) as f32, m.done, t); }
        }
        let owned: Vec<usize> = self.empire.as_ref().map_or(vec![], |e| e.outposts.clone());
        for (k, q) in wilds.iter().enumerate() {
            if let Some(q) = q {
                let w = ex::wild(seed, k);
                wild_star(&p, *q, w.name, owned.contains(&k), RES_COLS[w.res]);
                if let Some(e) = self.empire.as_ref() {
                    if let Some(r) = e.rival_holds(k) { rival_claim(&p, *q, RIVAL_COLS[endgame::rival_info(seed, r).1]); }
                    if e.leviathan(k).is_some() { leviathan_mark(&p, *q, e.battle_at(k).is_some(), t); }
                    let n = e.ships_at(k) + e.battle_at(k).map_or(0, |b| b.ships);
                    if n > 0 { chevrons(&p, *q + Vec2::new(0.0, -17.0), n, if e.battle_at(k).is_some() { Color32::from_rgb(0xff, 0x7a, 0x6a) } else { WARM }, e.battle_at(k).is_some(), t); }
                }
            }
        }
        if let Some(e) = self.empire.as_ref() {
            let n = e.ships_at(fleet::HOME);
            if n > 0 { chevrons(&p, lay.hole + Vec2::new(0.0, -lay.rh * 1.9 - 20.0), n, WARM, false, t); }
        }
        self.wild_at = wilds.clone();
        let rivals = self.empire.as_ref().map_or(0, |e| e.rivals.len());
        let rival_at = rival_spots(&lay, rect, seed, &wilds, rivals);
        if let Some(e) = self.empire.as_ref() {
            for (i, q) in rival_at.iter().enumerate() {
                let (Some(q), Some(r)) = (q, e.rivals.get(i)) else { continue };
                let (name, c) = endgame::rival_info(seed, i);
                for &k in &r.stars { if let Some(Some(w)) = wilds.get(k) { p.extend(Shape::dashed_line(&[*q, *w], Stroke::new(1.0, alpha(RIVAL_COLS[c], 0.28)), 3.0, 5.0)); } }
                rival_mark(&p, *q, name, r, e.pact_on(i, now_w), RIVAL_COLS[c], t);
            }
        }
        self.rival_at = rival_at.clone();
        for (i, sys) in systems.iter().enumerate() { self.system(&p, &lay, lay.systems[i], sys, &chats, t, dt); }
        self.effects(&p, &lay, t);
        // The chat open in the side panel: a steady ring around its planet.
        if let Some(&c) = selected.and_then(|id| self.planet_at.get(id)) {
            let r = 6.5 * lay.sc.max(0.7) + 6.0 + 1.5 * (t * 2.0).sin();
            p.circle_stroke(c, r, Stroke::new(1.5, white(0.9)));
            p.circle_stroke(c, r + 4.0, Stroke::new(1.0, white(0.25)));
        }

        // HUD: title, back button, comms log, roster.
        let counted = |w: &crate::usage::Window| w.input + w.output + w.cache_write;
        let tl = rect.left_top() + Vec2::new(20.0, 16.0 + BAR_H);
        text(&p, tl + Vec2::new(1.5, 1.5), Align2::LEFT_TOP, "SINGULARITY", bold(22.0), alpha(Color32::from_rgb(255, 120, 40), 0.45));
        text(&p, tl, Align2::LEFT_TOP, "SINGULARITY", bold(22.0), Color32::WHITE);
        let storm = snap.limits.five_hour.as_ref().is_some_and(|l| l.pct > 90.0);
        let sub = format!("{} systems · {} worlds · {} tokens fed to the hole today{}", systems.len(), chats.len(), fmt_tokens(counted(&snap.usage.today)),
            if storm { " · SOLAR STORM: work pays 25% less" } else { "" })
            + &self.empire.as_ref().map_or(String::new(), |e| match (&e.crisis, e.vote.is_empty()) { (Some(_), _) => " · CRISIS: defend home".to_string(), (None, false) => " · Community vote open (Policy tab)".to_string(), _ => String::new() });
        text(&p, tl + Vec2::new(2.0, 30.0), Align2::LEFT_TOP, &sub, FontId::monospace(11.0), SUB);
        let chips = self.empire.as_ref().map(|e| resource_bar(&p, lay.bar, e, now_ms())).unwrap_or_default();
        comms(&p, lay.comms, &chats, &systems, self.empire.as_ref().map_or(&[][..], |e| &e.log[..]), self.empire.as_ref().map_or(0, |e| e.open.len()));
        let cards = roster(&p, &lay, &chats, &systems, t, selected, self.empire.as_ref().map_or(&[][..], |e| &e.leaders[..]));
        if snap.ready && chats.is_empty() && systems.is_empty() {
            text(&p, lay.hole + Vec2::new(0.0, lay.rh * 2.2), Align2::CENTER_TOP, "No projects or chats yet", semibold(13.0), DIM);
        }

        // Clicks: one sense over the whole scene, the target picked from the pointer (roster card, else the nearest planet, else a star).
        // Registered before the buttons, so those still get their own clicks.
        let scene = ui.interact(rect, egui::Id::unique("game_scene"), egui::Sense::click());
        let hit = scene.hover_pos().and_then(|q| {
            if let Some(i) = chips.iter().position(|r| r.contains(q)) { return Some(Hit::Res(i)); }
            if let Some(&(_, i)) = cards.iter().find(|(r, _)| r.contains(q)) { return Some(Hit::Chat(i)); }
            if lay.roster_rows > 0 && lay.roster.contains(q) { return None; }
            let near = chats.iter().enumerate().filter_map(|(i, ch)| self.planet_at.get(&ch.s.session_id).map(|c| (i, c.distance(q))))
                .filter(|&(_, d)| d <= 16.0).min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, _)) = near { return Some(Hit::Chat(i)); }
            let star = systems.iter().enumerate().filter(|(_, s)| !s.path.is_empty())
                .map(|(i, _)| (i, lay.systems[i].distance(q))).filter(|&(_, d)| d <= (24.0 * lay.sc).max(18.0))
                .min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| Hit::Star(i));
            if star.is_some() { return star; }
            if let Some(i) = rival_at.iter().position(|r| r.is_some_and(|r| r.distance(q) <= 16.0)) { return Some(Hit::Rival(i)); }
            wilds.iter().enumerate().filter_map(|(k, w)| w.map(|w| (k, w.distance(q)))).filter(|&(_, d)| d <= 14.0)
                .min_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| Hit::Wild(k))
        });
        let mut act = None;
        if let Some(h) = hit.as_ref().filter(|h| !matches!(h, Hit::Res(_))) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if scene.clicked() {
                act = match h { Hit::Chat(i) => Some(GameAction::Chat(chats[*i].s.session_id.clone())), Hit::Star(i) => Some(GameAction::Board(systems[*i].path.clone())), Hit::Wild(_) | Hit::Rival(_) => Some(GameAction::Planets), Hit::Res(_) => None };
            }
        }

        // Buttons under the title (beside it they run into the comms box once the side panel narrows the scene).
        ui.scope_builder(egui::UiBuilder::new().max_rect(lay.buttons[0]), |ui| {
            if button(ui, "Classic view", Btn::Normal, false).on_hover_text("Back to the cards and lists").clicked() { act = Some(GameAction::Classic); }
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(lay.buttons[1]), |ui| {
            if button(ui, "+ New chat", Btn::Primary, false).on_hover_text("Start a chat (Ctrl+N); it opens on the right").clicked() { act = Some(GameAction::New); }
        });
        let pending = self.empire.as_ref().is_some_and(|e| e.fields.iter().any(|f| !f.offers.is_empty()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(lay.buttons[2]), |ui| {
            if button(ui, if pending { "Tech •" } else { "Tech" }, Btn::Normal, false).on_hover_text("Pick what to research (opens on the right)").clicked() { act = Some(GameAction::Tech); }
        });
        let open = self.empire.as_ref().map_or(0, |e| e.open.len());
        ui.scope_builder(egui::UiBuilder::new().max_rect(lay.buttons[3]), |ui| {
            if button(ui, &if open > 0 { format!("Events • {open}") } else { "Events".to_string() }, Btn::Normal, false).on_hover_text("Anomalies and choices; unanswered ones pick by themselves after 24 h (opens on the right)").clicked() { act = Some(GameAction::Events); }
        });
        // A dot when an outpost is affordable and a star is still free.
        let claimable = self.empire.as_ref().is_some_and(|e| (0..WILDS).any(|k| e.claim_ok(k)) && e.stock[empire::INFLUENCE] >= ex::outpost_cost(e.outposts.len()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(lay.buttons[4]), |ui| {
            if button(ui, if claimable { "Planets •" } else { "Planets" }, Btn::Normal, false).on_hover_text("Outposts on unclaimed stars, buildings on your planets (opens on the right)").clicked() { act = Some(GameAction::Planets); }
        });
        // A dot while no civic is picked, or Influence is free for an edict.
        let policy_dot = self.empire.as_ref().is_some_and(|e| e.civic.is_empty() || (e.edicts.len() < policy::MAX_EDICTS && e.stock[empire::INFLUENCE] >= 15.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(lay.buttons[5]), |ui| {
            if button(ui, if policy_dot { "Policy •" } else { "Policy" }, Btn::Normal, false).on_hover_text("Civic, edicts (Influence) and traditions (Unity) (opens on the right)").clicked() { act = Some(GameAction::Policy); }
        });
        // First open with no civic: show the picker once per run.
        if self.persist && !self.civic_asked && self.empire.as_ref().is_some_and(|e| e.civic.is_empty()) && act.is_none() { self.civic_asked = true; act = Some(GameAction::Policy); }
        // Tooltip last, over everything.
        if let (Some(h), Some(q)) = (&hit, scene.hover_pos()) {
            let lines: Vec<(String, FontId, Color32)> = match h {
                Hit::Chat(i) => {
                    let ch = &chats[*i];
                    let s = ch.s;
                    let proj = ch.sys.map_or("Other".to_string(), |k| systems[k].name.clone());
                    let tool = s.last_activity.clone().filter(|a| !a.is_empty()).unwrap_or_else(|| s.label.clone());
                    let ctx = s.context_pct.map_or("context —".to_string(), |c| format!("context {}%", c.round() as i64));
                    let mut v = vec![(s.name.clone(), bold(12.5), Color32::WHITE), (proj, semibold(10.5), ch.sys.map_or(DIM, |k| systems[k].color)),
                        (tool, FontId::monospace(10.5), tool_col(s.last_activity.as_deref()).lerp_to_gamma(Color32::WHITE, 0.3)), (ctx, FontId::monospace(10.5), SUB)];
                    if let Some(l) = self.empire.as_ref().and_then(|e| e.leaders.iter().find(|l| l.sid == s.session_id)) {
                        v.push((format!("Leader: {}", l.title()), FontId::monospace(10.5), l.trait_().map_or(SUB, |t| RES_COLS[t.res()])));
                        v.push((l.perks(), FontId::monospace(10.0), DIMV));
                    }
                    v.push(("click: open the chat".into(), FontId::proportional(10.0), DIMV));
                    v
                }
                Hit::Star(i) => {
                    let s = &systems[*i];
                    let n = s.chats.len();
                    let board = s.board.map_or("no board yet".to_string(), |b| format!("board {}/{} done", b.done(), b.steps.len()));
                    let pl = ex::planets_of(&s.path);
                    let built = self.empire.as_ref().map_or(0, |e| e.builds.iter().filter(|b| b.0 == s.path).count());
                    vec![(s.name.clone(), bold(12.5), Color32::WHITE), (format!("{n} chat{} · {board}", if n == 1 { "" } else { "s" }), FontId::monospace(10.5), alpha(s.color, 0.95)),
                        (format!("{} planet{} · {built}/{} slots built", pl.len(), if pl.len() == 1 { "" } else { "s" }, pl.iter().map(|p| p.slots).sum::<usize>()), FontId::monospace(10.5), SUB),
                        ("click: open its Dev board".into(), FontId::proportional(10.0), DIMV)]
                }
                Hit::Rival(i) => {
                    let (name, c) = endgame::rival_info(seed, *i);
                    let mut v = vec![(name.to_string(), bold(12.5), Color32::WHITE)];
                    if let Some(r) = self.empire.as_ref().and_then(|e| e.rivals.get(*i)) {
                        let st = if r.war_end > 0.0 { format!("WAR: {} ships attack in {:.1} h", endgame::strength(r.power), ((r.war_end - now_ms()) / 3_600_000.0).max(0.0)) } else if self.empire.as_ref().is_some_and(|e| e.pact_on(*i, now_ms())) { "trade pact".to_string() } else { "at peace".to_string() };
                        v.push((format!("power {:.0} · {} star{} held", r.power, r.stars.len(), if r.stars.len() == 1 { "" } else { "s" }), FontId::monospace(10.5), RIVAL_COLS[c]));
                        v.push((st, FontId::monospace(10.5), SUB));
                    }
                    v.push(("click: open Planets (trade, defence)".into(), FontId::proportional(10.0), DIMV));
                    v
                }
                Hit::Wild(k) => {
                    let w = ex::wild(seed, *k);
                    let (own, cost) = self.empire.as_ref().map_or((false, ex::outpost_cost(0)), |e| (e.outposts.contains(k), ex::outpost_cost(e.outposts.len())));
                    let emp = self.empire.as_ref();
                    let guard = emp.and_then(|e| e.leviathan(*k));
                    let fl = emp.map_or(0, |e| e.ships_at(*k));
                    let mut v = vec![(w.name.to_string(), bold(12.5), Color32::WHITE)];
                    if let Some(g) = &guard {
                        let fight = emp.and_then(|e| e.battle_at(*k)).map_or(String::new(), |b| format!(" · {} ships fighting, {:.0} min left", b.ships, ((b.end - now_ms()) / 60_000.0).max(0.0)));
                        v.push((format!("{} guards it · power {}{fight}", g.name, g.power), FontId::monospace(10.5), Color32::from_rgb(0xff, 0x7a, 0x6a)));
                    }
                    if fl > 0 { v.push((format!("{fl} ship{} parked here", if fl == 1 { "" } else { "s" }), FontId::monospace(10.5), WARM)); }
                    v.extend([
                        (if own { "your outpost".to_string() } else { format!("unclaimed · outpost {cost:.0} Influence") }, FontId::monospace(10.5), if own { WARM } else { SUB }),
                        (format!("{}+{} {}/h", if own { "" } else { "would yield " }, w.per_h, empire::NAMES[w.res]), FontId::monospace(10.5), RES_COLS[w.res]),
                        ("click: open Planets".into(), FontId::proportional(10.0), DIMV)]);
                    v
                }
                Hit::Res(i) => {
                    let (have, rate) = self.empire.as_ref().map_or((0.0, 0.0), |e| (e.stock[*i], e.per_hour(now_ms())[*i]));
                    vec![(empire::NAMES[*i].to_string(), bold(12.5), RES_COLS[*i]), (format!("{} · {}/h this hour", amount(have), per_h(rate)), FontId::monospace(10.5), SUB),
                        (format!("from {}", RES_HELP[*i]), FontId::proportional(10.5), TEXT),
                        (format!("+{}/h while idle, up to 8 h away", per_h(empire::BASE_RATE[*i])), FontId::proportional(10.0), DIMV)]
                }
            };
            tooltip(&ui.painter_at(rect), q, rect, &lines);
        }
        act
    }

    /// 0 -> 1 over ~1.2 s after a chat first showed up (its planet fades in); 1 for chats that were already there.
    fn appear(&self, sid: &str, t: f32) -> f32 {
        self.born.get(sid).map_or(1.0, |b| { let u = ((t - b) / 1.2).clamp(0.0, 1.0); u * u * (3.0 - 2.0 * u) })
    }

    /// Token packets, ping rings and step bursts, drawn over the finished scene.
    fn effects(&mut self, p: &Painter, lay: &Layout, t: f32) {
        self.fx.retain(|f| t - f.t0 < match f.kind { FxKind::Packet { .. } => 3.0, FxKind::Ring { .. } => 1.9, FxKind::Burst { .. } => 4.0 });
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

    fn system(&mut self, p: &Painter, lay: &Layout, c: Pos2, sys: &System, chats: &[Chat], t: f32, dt: f32) {
        let sc = lay.sc;
        self.star_at.insert(sys.path.clone(), c);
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
                self.step_at.insert((sys.path.clone(), s.id), q);
                if s.status == Status::Done {
                    radial_glow(p, q, Vec2::splat(14.0 * sc.max(0.7)), col, 0.8);
                    p.circle_filled(q, 2.4, Color32::WHITE);
                } else if Some(from + k) == next {
                    let pu = 0.5 + 0.5 * (t * 4.0).sin();
                    p.circle_stroke(q, 4.0 + pu * 3.0, Stroke::new(1.5, white(0.4 + pu * 0.6)));
                    let title = fit(p, &format!("{}. {}", s.id, s.title), semibold(10.5), 170.0 * sc.max(0.8));
                    // Keep the title out from under the comms box and inside the window.
                    let tw = text_w(p, &title, semibold(10.5));
                    let mut x = q.x.max(lay.roster.left() - 16.0 + tw / 2.0);
                    let band = Rect::from_min_max(Pos2::new(x - tw / 2.0, q.y - 26.0), Pos2::new(x + tw / 2.0, q.y - 11.0));
                    if band.intersects(lay.comms.expand(4.0)) { x = x.min(lay.comms.left() - 6.0 - tw / 2.0); }
                    text(p, Pos2::new(x, q.y - 11.0), Align2::CENTER_BOTTOM, &title, semibold(10.5), white(0.88));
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
        // Orbiting: fast while working, still while it needs you, a slow drift when finished.
        let mut planets: Vec<(Pos2, &SessionView, f32)> = mine.iter().zip(&slots).map(|(ch, &(ring, j, k))| {
            let s = ch.s;
            let ph = self.phase.entry(s.session_id.clone()).or_insert_with(|| hash01(&s.session_id) * TAU * 0.25);
            let speed = match s.level { Level::Busy if s.live => 0.55, Level::You => 0.0, _ if s.live => 0.12, _ => 0.04 } / (1.0 + ring as f32 * 0.35);
            *ph = (*ph + speed * dt) % TAU;
            let a = *ph + TAU * j as f32 / k as f32 + ring as f32 * 0.7;
            let r = (34.0 + ring as f32 * 20.0) * sc;
            (Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r * 0.42), s, (0.42 * a.cos()).atan2(-a.sin()))
        }).collect();
        for (q, s, _) in &planets { self.planet_at.insert(s.session_id.clone(), *q); }
        planets.sort_by(|a, b| a.0.y.partial_cmp(&b.0.y).unwrap());
        let labels = mine.len() == 1;
        for (q, s, h) in planets.iter().filter(|(q, _, _)| q.y < c.y) { planet(p, *q, s, sc, t, self.appear(&s.session_id, t), *h); }
        star(p, c, col, sc, t);
        for (q, s, h) in planets.iter().filter(|(q, _, _)| q.y >= c.y) { planet(p, *q, s, sc, t, self.appear(&s.session_id, t), *h); }
        // Names on top of everything: a lone chat's, and any that needs you. Beside the planet, on the side away from the star.
        for (q, s, _) in planets.iter().filter(|(_, s, _)| labels || s.level == Level::You) {
            let name = fit(p, &s.name, semibold(10.0), 120.0);
            let (dx, align) = if q.x >= c.x { (6.5 * sc.max(0.7) + 5.0, Align2::LEFT_CENTER) } else { (-6.5 * sc.max(0.7) - 5.0, Align2::RIGHT_CENTER) };
            let at = *q + Vec2::new(dx, 0.0);
            text(p, at + Vec2::new(1.0, 1.0), align, &name, semibold(10.0), Color32::from_black_alpha(200));
            text(p, at, align, &name, semibold(10.0), if s.level == Level::You { ASK } else { white(if s.live { 0.85 } else { 0.4 }) });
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
        name: snap.projects[k].name.clone(), path: snap.projects[k].path.clone(), color: PROJECT_COLORS[k % PROJECT_COLORS.len()],
        board: snap.boards.get(&snap.projects[k].path).map(|b| &**b), chats: by_proj.remove(&k).unwrap_or_default(),
    }).collect();
    // Chats of projects left out go to "Other" too.
    let mut rest: Vec<usize> = by_proj.into_values().flatten().chain(other).collect();
    rest.sort();
    if !rest.is_empty() { out.push(System { name: "Other".into(), path: String::new(), color: DIM, board: None, chats: rest }); }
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
fn star(p: &Painter, c: Pos2, col: Color32, sc: f32, t: f32) {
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

/// A chat: a little cursor ship pointing along its orbit; glows blue while working, pink ring while it needs you, faded when finished.
fn planet(p: &Painter, c: Pos2, s: &SessionView, sc: f32, t: f32, appear: f32, heading: f32) {
    let pr = 6.5 * sc.max(0.7) * (0.4 + 0.6 * appear);
    let body = PLANET_COLS[(hash01(&s.session_id) * PLANET_COLS.len() as f32) as usize % PLANET_COLS.len()];
    let fade = if !s.live || s.level == Level::Done { 0.4 } else { 1.0 } * appear;
    match s.level {
        Level::Busy if s.live => radial_glow(p, c, Vec2::splat(pr * (3.8 + 0.4 * (t * 3.0 + hash01(&s.session_id) * TAU).sin())), tool_col(s.last_activity.as_deref()), 0.55 * appear),
        Level::You => {
            let u = (t * 1.2).fract();
            p.circle_stroke(c, pr + 3.0 + u * 14.0, Stroke::new(2.0, alpha(Color32::from_rgb(0xff, 0x4d, 0x6d), 0.9 * (1.0 - u))));
            radial_glow(p, c, Vec2::splat(pr * 3.5), YOU, 0.5 * appear);
        }
        Level::Ready => radial_glow(p, c, Vec2::splat(pr * 3.0), OK, 0.35),
        Level::Failed => radial_glow(p, c, Vec2::splat(pr * 3.0), BAD, 0.45),
        _ => {}
    }
    let (hi, lo) = (body.lerp_to_gamma(Color32::WHITE, 0.6), body.lerp_to_gamma(Color32::BLACK, 0.6));
    let (sn, cs) = heading.sin_cos();
    let k = pr * 1.7;
    let pt = |x: f32, y: f32| Pos2::new(c.x + (x * cs - y * sn) * k, c.y + (x * sn + y * cs) * k);
    let mut m = Mesh::default();
    for (x, y, col) in [(1.0, 0.0, hi), (-0.9, -0.75, body), (-0.45, 0.0, lo), (-0.9, 0.75, body)] { m.colored_vertex(pt(x, y), alpha(col, fade)); }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

/// Point where a lane from `from` meets the outer disk (on the disk's ellipse, toward the system).
fn disk_edge(lay: &Layout, from: Pos2) -> (Pos2, f32) {
    let a = ((from.y - lay.hole.y) / 0.28).atan2(from.x - lay.hole.x);
    let r = lay.rh * 3.4;
    (Pos2::new(lay.hole.x + a.cos() * r, lay.hole.y + a.sin() * r * 0.28), a)
}

/// Control point, end on the disk and its angle for the lane from a star at `s`.
fn lane_geom(lay: &Layout, s: Pos2) -> (Pos2, Pos2, f32) {
    let (e, a) = disk_edge(lay, s);
    (Pos2::new((s.x + e.x) / 2.0 + (s.y - e.y) * 0.3, (s.y + e.y) / 2.0 - (s.x - e.x) * 0.3), e, a)
}

fn bez(s: Pos2, ctrl: Pos2, e: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    Pos2::new(u * u * s.x + 2.0 * u * t * ctrl.x + t * t * e.x, u * u * s.y + 2.0 * u * t * ctrl.y + t * t * e.y)
}

/// Dashes of `dash` px with `gap` between, sliding along `pts` by `off` px (so the lane seems to flow toward its end).
fn flow_dashes(p: &Painter, pts: &[Pos2], stroke: Stroke, dash: f32, gap: f32, off: f32) {
    let mut cum = vec![0.0f32];
    for w in pts.windows(2) { cum.push(cum.last().unwrap() + w[0].distance(w[1])); }
    let len = *cum.last().unwrap();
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
fn lane(p: &Painter, lay: &Layout, s: Pos2, col: Color32, busy: bool, t: f32) {
    let (ctrl, e, _) = lane_geom(lay, s);
    let pts: Vec<Pos2> = (0..=32).map(|i| bez(s, ctrl, e, i as f32 / 32.0)).collect();
    p.add(Shape::line(pts.clone(), Stroke::new(if busy { 9.0 } else { 6.0 }, alpha(col, if busy { 0.26 + 0.06 * (t * 3.0).sin() } else { 0.14 }))));
    flow_dashes(p, &pts, Stroke::new(1.5, alpha(col, if busy { 0.8 } else { 0.5 })), 3.0, 9.0, t * if busy { 70.0 } else { 14.0 });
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
fn hole(p: &Painter, lay: &Layout, five: Option<f32>, week: Option<f32>, t: f32) {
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
    let pct = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{}%", (v * 100.0).round() as i32));
    text(p, c + Vec2::new(-rh * 4.9, 0.0), Align2::RIGHT_CENTER, &format!("5H {}", pct(five)), FontId::monospace(11.0), if u >= 0.8 { BAD } else { WARM });
    text(p, c + Vec2::new(rh * 4.9, 0.0), Align2::LEFT_CENTER, &format!("WEEK {}", pct(week)), FontId::monospace(11.0), ASK);
}

/// Cheap hash of (k, salt) -> 0..1.
fn hu(k: u32, salt: u32) -> f32 {
    let mut x = k.wrapping_mul(0x9E37_79B1) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15; x = x.wrapping_mul(0x2C1B_3C6D); x ^= x >> 12; x = x.wrapping_mul(0x297A_2D39); x ^= x >> 15;
    (x & 0xFFFF) as f32 / 65535.0
}

/// Specks orbiting in the accretion disk (inner ones faster, more of them with more 5h usage): two meshes, the far half (drawn
/// under the shadow) and the near half (over it).
fn disk_particles(lay: &Layout, u: f32, t: f32, shade: &dyn Fn(f32) -> (u8, u8, u8)) -> (Mesh, Mesh) {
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
fn tool_col(act: Option<&str>) -> Color32 {
    let Some(rest) = act.and_then(|a| a.strip_prefix("Running ")) else { return BUSY };
    match rest.split(|c: char| c == ':' || c.is_whitespace()).next().unwrap_or("").to_lowercase().as_str() {
        "edit" | "write" | "multiedit" | "notebookedit" => WARM,
        "bash" | "powershell" => PURPLE,
        "webfetch" | "websearch" => Color32::from_rgb(0x3d, 0xd6, 0xd0),
        "task" | "agent" => ASK,
        _ => BUSY,
    }
}

/// An unclaimed star: a small white point with its name; an outpost adds a ring and a marker in the empire's colour.
fn wild_star(p: &Painter, q: Pos2, name: &str, owned: bool, res_col: Color32) {
    radial_glow(p, q, Vec2::splat(if owned { 16.0 } else { 11.0 }), if owned { res_col } else { Color32::from_rgb(0xc8, 0xd0, 0xe8) }, if owned { 0.45 } else { 0.3 });
    p.circle_filled(q, if owned { 3.0 } else { 2.2 }, white(if owned { 1.0 } else { 0.7 }));
    if owned {
        p.circle_stroke(q, 7.5, Stroke::new(1.3, alpha(WARM, 0.85)));
        p.rect_filled(Rect::from_center_size(q + Vec2::new(7.0, -7.0), Vec2::splat(4.5)), 1.0, WARM);
    } else {
        p.extend(Shape::dashed_line(&(0..=24).map(|i| q + Vec2::angled(TAU * i as f32 / 24.0) * 7.5).collect::<Vec<_>>(), Stroke::new(1.0, white(0.18)), 2.0, 2.5));
    }
    text(p, q + Vec2::new(1.0, 11.0), Align2::CENTER_TOP, name, FontId::monospace(9.5), Color32::from_black_alpha(190));
    text(p, q + Vec2::new(0.0, 10.0), Align2::CENTER_TOP, name, FontId::monospace(9.5), if owned { alpha(WARM, 0.95) } else { white(0.42) });
}

/// A Leviathan guarding a star: a red diamond with a slow pulse (fast while a fight is on).
fn leviathan_mark(p: &Painter, q: Pos2, fighting: bool, t: f32) {
    let red = Color32::from_rgb(0xff, 0x5a, 0x4a);
    let pulse = 0.5 + 0.5 * (t * if fighting { 6.0 } else { 1.6 }).sin();
    radial_glow(p, q, Vec2::splat(22.0 + 4.0 * pulse), red, 0.18 + 0.12 * pulse);
    let c = q + Vec2::new(0.0, 0.0);
    p.add(Shape::closed_line(vec![c + Vec2::new(0.0, -10.0), c + Vec2::new(8.0, 0.0), c + Vec2::new(0.0, 10.0), c + Vec2::new(-8.0, 0.0)], Stroke::new(1.4, alpha(red, 0.9))));
}

const RIVAL_COLS: [Color32; 4] = [Color32::from_rgb(0xe0, 0x5c, 0xc4), Color32::from_rgb(0x5c, 0xc8, 0xe0), Color32::from_rgb(0xa8, 0xe0, 0x5c), Color32::from_rgb(0xe0, 0x9a, 0x5c)];

/// The crisis around the black hole: an amber dashed ring while it is only a warning, a pulsing red ring and its strength once it has come.
fn crisis_mark(p: &Painter, lay: &Layout, e: &Empire, now: f64, t: f32) {
    let r = lay.rh * 2.5;
    let pt = |a: f32| lay.hole + Vec2::new(a.cos() * r, a.sin() * r);
    if let Some(c) = &e.crisis {
        let pulse = 0.5 + 0.5 * (t * 3.0).sin();
        let col = alpha(Color32::from_rgb(0xff, 0x4d, 0x4d), 0.45 + 0.4 * pulse);
        p.circle_stroke(lay.hole, r + 3.0 * pulse, Stroke::new(2.0, col));
        for k in 0..8 { let a = TAU * k as f32 / 8.0 + t * 0.35; p.circle_filled(pt(a), 2.2, col); }
        text(p, lay.hole + Vec2::new(0.0, r + 14.0), Align2::CENTER_TOP, &format!("CRISIS · {} ships · hits in {:.1} h", c.power, ((c.next - now) / 3_600_000.0).max(0.0)), FontId::monospace(10.5), alpha(Color32::from_rgb(0xff, 0x7a, 0x6a), 0.95));
    } else if e.crisis_warned() {
        let n = 72;
        p.extend(Shape::dashed_line(&(0..=n).map(|i| pt(TAU * i as f32 / n as f32 + t * 0.1)).collect::<Vec<_>>(), Stroke::new(1.4, alpha(WARM, 0.7)), 5.0, 6.0));
        text(p, lay.hole + Vec2::new(0.0, r + 14.0), Align2::CENTER_TOP, &format!("SOMETHING STIRS · {:.1} days", e.crisis_in(now) / 86_400_000.0), FontId::monospace(10.5), alpha(WARM, 0.95));
    }
}

/// Matter Decompressor: a thin ring around the black hole, filling clockwise while it is built, closed and pulsing once done.
fn decompressor(p: &Painter, lay: &Layout, frac: f32, done: bool, t: f32) {
    let (rx, ry) = (lay.rh * 4.9, lay.rh * 1.9);
    let pt = |a: f32| lay.hole + Vec2::new(a.cos() * rx, a.sin() * ry);
    let n = 96;
    let upto = (n as f32 * frac).round() as usize;
    p.extend(Shape::dashed_line(&(0..=n).map(|i| pt(TAU * i as f32 / n as f32)).collect::<Vec<_>>(), Stroke::new(1.0, white(0.14)), 3.0, 4.0));
    if upto > 0 {
        let col = if done { alpha(RES_COLS[empire::MINERALS], 0.55 + 0.25 * (t * 1.5).sin()) } else { alpha(RES_COLS[empire::MINERALS], 0.85) };
        p.add(Shape::line((0..=upto).map(|i| pt(-FRAC_PI_2 + TAU * i as f32 / n as f32)).collect::<Vec<_>>(), Stroke::new(if done { 2.4 } else { 1.8 }, col)));
    }
    for k in 0..12 { let a = TAU * k as f32 / 12.0 + if done { t * 0.2 } else { 0.0 }; p.circle_filled(pt(a), 1.6, alpha(RES_COLS[empire::MINERALS], if done { 0.9 } else { 0.35 })); }
    if !done { text(p, pt(-FRAC_PI_2) + Vec2::new(0.0, -6.0), Align2::CENTER_BOTTOM, &format!("Matter Decompressor {:.0}%", frac * 100.0), FontId::monospace(9.5), alpha(RES_COLS[empire::MINERALS], 0.9)); }
}

/// Dyson Sphere around a project's star: 24 panels fill in as it is built, a pulsing shell once done.
fn dyson(p: &Painter, c: Pos2, sc: f32, frac: f32, done: bool, t: f32) {
    let r = (38.0 * sc).max(28.0);
    let n = 24;
    let upto = (n as f32 * frac).floor() as usize;
    let col = RES_COLS[empire::ENERGY];
    for i in 0..n {
        let a0 = TAU * i as f32 / n as f32 - FRAC_PI_2;
        let on = i < upto || done;
        let seg: Vec<Pos2> = (0..=3).map(|j| c + Vec2::angled(a0 + TAU / n as f32 * (0.12 + 0.76 * j as f32 / 3.0)) * r).collect();
        let a = if done { 0.6 + 0.25 * (t * 1.4 + i as f32 * 0.3).sin() } else if on { 0.85 } else { 0.18 };
        p.add(Shape::line(seg, Stroke::new(if on { 2.2 } else { 1.0 }, alpha(col, a))));
    }
    if done { radial_glow(p, c, Vec2::splat(r * 1.5), col, 0.12); }
    else { text(p, c + Vec2::new(0.0, -r - 4.0), Align2::CENTER_BOTTOM, &format!("Dyson Sphere {:.0}%", frac * 100.0), FontId::monospace(9.5), alpha(col, 0.9)); }
}

/// A star held by a rival: a ring and a small flag in its colour.
fn rival_claim(p: &Painter, q: Pos2, col: Color32) {
    p.circle_stroke(q, 9.5, Stroke::new(1.4, alpha(col, 0.9)));
    p.add(Shape::convex_polygon(vec![q + Vec2::new(7.0, -9.0), q + Vec2::new(13.0, -6.0), q + Vec2::new(7.0, -3.0)], col, Stroke::NONE));
}

/// A rival empire at the map edge: a hexagon in its colour, name, power and what it is doing (a red pulse while a war is on).
fn rival_mark(p: &Painter, q: Pos2, name: &str, r: &endgame::Rival, pact: bool, col: Color32, t: f32) {
    let war = r.war_end > 0.0;
    let red = Color32::from_rgb(0xff, 0x5a, 0x4a);
    radial_glow(p, q, Vec2::splat(30.0), if war { red } else { col }, if war { 0.2 + 0.12 * (t * 5.0).sin().abs() } else { 0.22 });
    let hex = |rad: f32| (0..6).map(|i| q + Vec2::angled(TAU * i as f32 / 6.0 + FRAC_PI_2 / 3.0) * rad).collect::<Vec<_>>();
    p.add(Shape::closed_line(hex(11.0), Stroke::new(1.6, alpha(col, 0.95))));
    p.add(Shape::convex_polygon(hex(5.0), alpha(col, 0.7), Stroke::NONE));
    if war { p.circle_stroke(q, 16.0 + 2.0 * (t * 5.0).sin().abs(), Stroke::new(1.2, alpha(red, 0.8))); }
    if pact { p.add(Shape::line(vec![q + Vec2::new(-5.0, 20.0), q + Vec2::new(5.0, 20.0)], Stroke::new(1.6, OK))); }
    let status = if war { "WAR".to_string() } else if pact { "trade pact".to_string() } else { format!("power {:.0}", r.power) };
    text(p, q + Vec2::new(1.0, 17.0), Align2::CENTER_TOP, name, FontId::monospace(9.5), Color32::from_black_alpha(190));
    text(p, q + Vec2::new(0.0, 16.0), Align2::CENTER_TOP, name, FontId::monospace(9.5), alpha(col, 0.95));
    text(p, q + Vec2::new(0.0, 28.0), Align2::CENTER_TOP, &status, FontId::monospace(9.0), if war { red } else { white(0.45) });
}

/// Parked ships: up to five small chevrons side by side, "+N" past that; they flicker while fighting.
fn chevrons(p: &Painter, c: Pos2, n: u32, col: Color32, fighting: bool, t: f32) {
    let shown = n.min(5) as usize;
    let col = if fighting { alpha(col, 0.6 + 0.4 * (t * 9.0).sin().abs()) } else { col };
    let w = 9.0;
    let x0 = c.x - w * (shown as f32 - 1.0) / 2.0;
    for i in 0..shown {
        let m = Pos2::new(x0 + w * i as f32, c.y);
        p.add(Shape::line(vec![m + Vec2::new(-3.5, 2.5), m + Vec2::new(0.0, -2.5), m + Vec2::new(3.5, 2.5)], Stroke::new(1.6, col)));
    }
    if n > 5 { text(p, Pos2::new(x0 + w * shown as f32 + 2.0, c.y), Align2::LEFT_CENTER, &format!("+{}", n - 5), FontId::monospace(9.0), col); }
}

/// Small painted "radio" mark (emoji draw flat grey here).
fn beacon(p: &Painter, c: Pos2, col: Color32) {
    p.circle_filled(c, 2.5, col);
    p.circle_stroke(c, 5.0, Stroke::new(1.2, alpha(col, 0.6)));
}

/// Resource amount: whole numbers, "12.3k" from 10 000.
fn amount(v: f64) -> String { if v >= 10_000.0 { format!("{:.1}k", v / 1000.0) } else { format!("{:.0}", v.floor()) } }
/// Per-hour income: "+12", "+0.5".
fn per_h(v: f64) -> String { if v >= 10.0 || v.fract().abs() < 0.05 { format!("+{v:.0}") } else { format!("+{v:.1}") } }

/// Resource bar: one chip per resource (amount + per hour). Returns the chip rects (for tooltips).
/// One tech card: name, effect, cost; a progress bar when it is being researched. Returns true when clicked (only if `clickable`).
fn tech_card(ui: &mut egui::Ui, t: &empire::Tech, progress: Option<f32>, clickable: bool) -> bool {
    let w = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 64.0), if clickable { egui::Sense::click() } else { egui::Sense::hover() });
    let p = ui.painter_at(r);
    let hot = clickable && resp.hovered();
    p.rect(r, CornerRadius::same(8), if hot { Color32::from_rgba_unmultiplied(40, 26, 20, 230) } else { PANEL_BG }, Stroke::new(1.0, if hot { alpha(RES_COLS[empire::RESEARCH], 0.7) } else { PANEL_BD }), egui::StrokeKind::Inside);
    text(&p, Pos2::new(r.left() + 12.0, r.top() + 15.0), Align2::LEFT_CENTER, t.name, bold(12.5), Color32::WHITE);
    text(&p, Pos2::new(r.right() - 12.0, r.top() + 15.0), Align2::RIGHT_CENTER, &format!("{:.0} Research", t.cost), FontId::monospace(10.5), RES_COLS[empire::RESEARCH]);
    text(&p, Pos2::new(r.left() + 12.0, r.top() + 33.0), Align2::LEFT_CENTER, &empire::mods_text(t), FontId::monospace(10.5), OK);
    text(&p, Pos2::new(r.left() + 12.0, r.top() + 49.0), Align2::LEFT_CENTER, t.text, FontId::proportional(10.5), DIM);
    if let Some(f) = progress {
        let bar = Rect::from_min_size(Pos2::new(r.left() + 8.0, r.bottom() - 5.0), Vec2::new(r.width() - 16.0, 3.0));
        p.rect_filled(bar, CornerRadius::same(2), Color32::from_white_alpha(25));
        p.rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * f, 3.0)), CornerRadius::same(2), RES_COLS[empire::RESEARCH]);
    }
    if clickable { resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() } else { false }
}

fn resource_bar(p: &Painter, r: Rect, e: &Empire, now: f64) -> Vec<Rect> {
    let rate = e.per_hour(now);
    let gap = 6.0;
    let w = ((r.width() + gap) / 6.0 - gap).min(190.0);
    let x0 = r.left() + (r.width() - (6.0 * (w + gap) - gap)) / 2.0;
    let wide = w >= 150.0;
    (0..6).map(|i| {
        let c = Rect::from_min_size(Pos2::new(x0 + i as f32 * (w + gap), r.top()), Vec2::new(w, r.height()));
        p.rect(c, CornerRadius::same(8), PANEL_BG, Stroke::new(1.0, alpha(RES_COLS[i], 0.35)), egui::StrokeKind::Inside);
        let dot = Pos2::new(c.left() + 13.0, c.center().y);
        p.circle_filled(dot, 4.5, RES_COLS[i]);
        p.circle_stroke(dot, 7.5, Stroke::new(1.0, alpha(RES_COLS[i], 0.4)));
        let mut x = c.left() + 26.0;
        if wide { x = text(p, Pos2::new(x, c.center().y), Align2::LEFT_CENTER, &empire::NAMES[i].to_uppercase(), FontId::monospace(9.0), DIMV).right() + 6.0; }
        let rt = per_h(rate[i]) + "/h";
        let rw = if w >= 96.0 { text(p, Pos2::new(c.right() - 8.0, c.center().y), Align2::RIGHT_CENTER, &rt, FontId::monospace(9.5), alpha(RES_COLS[i], 0.8)).width() + 6.0 } else { 0.0 };
        text(p, Pos2::new(x, c.center().y), Align2::LEFT_CENTER, &fit(p, &amount(e.stock[i]), bold(13.0), (c.right() - 8.0 - rw - x).max(8.0)), bold(13.0), Color32::WHITE);
        c
    }).collect()
}

/// Comms log, newest first: what each chat did last, mixed with empire payouts ("+10 Energy · Fix X finished").
fn comms(p: &Painter, r: Rect, chats: &[Chat], systems: &[System], pays: &[Payout], open_events: usize) {
    p.rect(r, CornerRadius::same(10), PANEL_BG, Stroke::new(1.0, PANEL_BD), egui::StrokeKind::Inside);
    beacon(p, r.left_top() + Vec2::new(18.0, 18.0), WARM);
    text(p, r.left_top() + Vec2::new(30.0, 18.0), Align2::LEFT_CENTER, "COMMS", FontId::monospace(11.0), WARM);
    if open_events > 0 { text(p, r.right_top() + Vec2::new(-12.0, 18.0), Align2::RIGHT_CENTER, &format!("● {open_events} event{}", if open_events == 1 { "" } else { "s" }), FontId::monospace(10.5), ASK); }
    // (time, line, text colour, side mark colour)
    let mut order: Vec<(f64, String, Color32, Color32)> = chats.iter().filter(|c| c.s.last_ts > 0.0).map(|ch| {
        let s = ch.s;
        let col = match s.level { Level::You => ASK, Level::Failed => BAD, Level::Ready => OK, _ if !s.live => DIMV, _ => Color32::from_rgb(0xd8, 0xc8, 0xdc) };
        let what = s.last_activity.as_deref().filter(|a| !a.is_empty()).unwrap_or(&s.label);
        (s.last_ts, format!("{}: {}", s.name, what), col, ch.sys.map_or(DIM, |i| systems[i].color))
    }).collect();
    // Busy chats are always "just now": keep up to half the lines for payouts of the last 15 min so they aren't pushed out.
    let fits = (((r.height() - 44.0) / 16.0).floor().max(1.0)) as usize;
    let cut = now_ms() - 15.0 * 60_000.0;
    let fresh: Vec<&Payout> = pays.iter().rev().filter(|py| py.ts >= cut).take(fits / 2).collect();
    order.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    order.truncate(fits - fresh.len());
    order.extend(fresh.iter().map(|py| (py.ts, py.line(), RES_COLS.get(py.res).copied().unwrap_or(TEXT).lerp_to_gamma(Color32::WHITE, 0.2), RES_COLS.get(py.res).copied().unwrap_or(DIM))));
    order.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut y = r.top() + 38.0;
    if order.is_empty() { text(p, Pos2::new(r.left() + 12.0, y), Align2::LEFT_TOP, "quiet out there", FontId::monospace(11.0), DIMV); }
    for (ts, what, col, sys_col) in order {
        if y + 14.0 > r.bottom() - 6.0 { break; }
        let when = ago(ts).replace(" ago", "");
        let line = format!("{when:>8} {what}");
        p.rect_filled(Rect::from_min_size(Pos2::new(r.left() + 8.0, y + 2.0), Vec2::new(2.0, 10.0)), 1.0, sys_col);
        text(p, Pos2::new(r.left() + 14.0, y), Align2::LEFT_TOP, &fit(p, &line, FontId::monospace(11.0), r.width() - 24.0), FontId::monospace(11.0), col);
        y += 16.0;
    }
}

/// Painted tooltip box near `at` (kept inside `bounds`): one line per entry.
fn tooltip(p: &Painter, at: Pos2, bounds: Rect, lines: &[(String, FontId, Color32)]) {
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

/// Chat cards along the bottom (most urgent first); a "+N more" card when they don't all fit. Returns each card's rect and chat index.
fn roster(p: &Painter, lay: &Layout, chats: &[Chat], systems: &[System], t: f32, selected: Option<&str>, leaders: &[Leader]) -> Vec<(Rect, usize)> {
    let mut out = vec![];
    if lay.roster_rows == 0 { return out; }
    let cap = lay.roster_rows * lay.roster_cols;
    let more = chats.len().saturating_sub(cap);
    let n = if more > 0 { cap - 1 } else { chats.len() };
    let per_row = lay.roster_cols.min(chats.len().max(1));
    let row_w = per_row as f32 * (lay.card_w + CARD_GAP) - CARD_GAP;
    let x0 = lay.roster.center().x - row_w / 2.0;
    let cell = |i: usize| Rect::from_min_size(Pos2::new(x0 + (i % lay.roster_cols) as f32 * (lay.card_w + CARD_GAP), lay.roster.top() + (i / lay.roster_cols) as f32 * (CARD_H + CARD_GAP)), Vec2::new(lay.card_w, CARD_H));
    for (i, ch) in chats.iter().take(n).enumerate() {
        let r = cell(i);
        out.push((r, i));
        let s = ch.s;
        let pc = ch.sys.map_or(DIM, |k| systems[k].color);
        let wait = s.level == Level::You;
        let warn = wait && (t * 4.0).sin() > 0.0;
        let open = selected == Some(s.session_id.as_str());
        p.rect(r, CornerRadius::same(8), if warn { Color32::from_rgba_unmultiplied(80, 10, 25, 217) } else { PANEL_BG },
            if open { Stroke::new(2.0, white(0.9)) } else { Stroke::new(1.0, if wait { ASK } else { alpha(pc, 0.5) }) }, egui::StrokeKind::Inside);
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
        // Leader badge on the activity row: trait (or L for a recruit) and level.
        let badge = leaders.iter().find(|l| l.sid == s.session_id).map(|l| match l.trait_() {
            Some(tr) => (format!("{}·{}", tr.short(), l.level()), RES_COLS[tr.res()]),
            None => (format!("L{}", l.level()), DIMV),
        });
        let bw = badge.as_ref().map_or(0.0, |(b, _)| text_w(p, b, FontId::monospace(9.5)) + 8.0);
        if let Some((b, bc)) = &badge { text(p, Pos2::new(r.right() - 8.0, r.top() + 28.0), Align2::RIGHT_CENTER, b, FontId::monospace(9.5), *bc); }
        text(p, Pos2::new(r.left() + 12.0, r.top() + 28.0), Align2::LEFT_CENTER, &fit(p, &line, FontId::monospace(10.0), r.width() - 20.0 - bw), FontId::monospace(10.0), col);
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

fn text_w(p: &Painter, s: &str, font: FontId) -> f32 { p.layout_no_wrap(s.to_string(), font, Color32::WHITE).size().x }

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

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

    /// Unclaimed stars at 1-10 systems: seeded (same input, same spots), clear of systems, hole, HUD, comms, roster and each other;
    /// most of them fit at the usual sizes. HUD buttons stay left of the comms box.
    #[test]
    fn wild_stars_fit() {
        for (w, h) in [(1280.0, 720.0), (1600.0, 900.0), (2560.0, 1440.0), (1100.0, 700.0), (680.0, 720.0)] {
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            for n in 1..=MAX_SYSTEMS {
                for chats in [0, 7, MAX_CHATS] {
                    let l = layout(n, chats, rect);
                    for b in &l.buttons { assert!(!b.intersects(l.comms) || b.left() <= l.buttons[0].left() + 0.01, "{w}x{h}: button {b:?} under the comms box"); }
                    for seed in [1u64, 42, 0x5eed_0001] {
                        let ws = wild_spots(&l, rect, seed);
                        assert_eq!(ws, wild_spots(&l, rect, seed), "seeded");
                        assert_eq!(ws.len(), WILDS);
                        let placed: Vec<Pos2> = ws.iter().flatten().copied().collect();
                        if w >= 1280.0 && n <= 6 { assert!(placed.len() >= 3, "{w}x{h} n={n} seed={seed}: only {} unclaimed stars fit", placed.len()); }
                        for (i, q) in placed.iter().enumerate() {
                            assert!(rect.contains(*q), "{w}x{h} n={n}: off screen");
                            assert!(!wild_box(*q).intersects(l.comms), "{w}x{h} n={n}: under the comms box");
                            assert!(chats == 0 || q.y + 26.0 < l.roster.top(), "{w}x{h} n={n}: runs into the roster");
                            assert!(l.buttons.iter().all(|b| !wild_box(*q).intersects(*b)), "{w}x{h} n={n}: under a HUD button");
                            for (j, s) in l.systems.iter().enumerate() { assert!(!system_box(*s, l.sc).intersects(wild_box(*q)), "{w}x{h} n={n}: star {i} on system {j}"); }
                            let (dx, dy) = ((q.x - l.hole.x) / (l.rh * 4.6), (q.y - l.hole.y) / (l.rh * 1.6));
                            assert!(dx * dx + dy * dy > 1.0, "{w}x{h} n={n}: on the disk");
                            for o in placed.iter().skip(i + 1) { assert!(q.distance(*o) >= 110.0); }
                        }
                    }
                }
            }
        }
    }

    /// Rival empires sit at the edges, never on anything else, and most fit at the usual sizes.
    #[test]
    fn rival_marks_fit() {
        for (w, h) in [(1280.0, 720.0), (1600.0, 900.0), (2560.0, 1440.0), (1100.0, 700.0), (680.0, 720.0)] {
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            for n in 1..=MAX_SYSTEMS {
                for chats in [0, 7, MAX_CHATS] {
                    let l = layout(n, chats, rect);
                    for seed in [1u64, 42, 0x5eed_0001] {
                        let ws = wild_spots(&l, rect, seed);
                        let rs = rival_spots(&l, rect, seed, &ws, 2);
                        assert_eq!(rs, rival_spots(&l, rect, seed, &ws, 2), "seeded");
                        assert_eq!(rs.len(), 2);
                        if w >= 1280.0 && n <= 6 { assert!(rs.iter().all(|r| r.is_some()), "{w}x{h} n={n} seed={seed}: a rival has no room"); }
                        for q in rs.iter().flatten() {
                            let b = rival_box(*q);
                            assert!(rect.contains(*q) && b.min.x >= rect.left() - 0.01 && b.max.x <= rect.right() + 0.01, "{w}x{h} n={n}: off screen");
                            assert!(!b.intersects(l.comms) && l.buttons.iter().all(|x| !b.intersects(*x)), "{w}x{h} n={n}: under the HUD");
                            assert!(chats == 0 || b.max.y < l.roster.top(), "{w}x{h} n={n}: runs into the roster");
                            assert!(l.systems.iter().all(|s| !system_box(*s, l.sc).intersects(b)), "{w}x{h} n={n}: on a system");
                            assert!(ws.iter().flatten().all(|x| !wild_box(*x).intersects(b)), "{w}x{h} n={n}: on a star");
                        }
                    }
                }
            }
        }
    }

    fn session(i: usize, cwd: &str, level: Level, act: &str) -> SessionView {
        SessionView { session_id: format!("sid-{i}"), bg_id: None, remote_url: None, kind: "dashboard".into(), name: format!("Chat number {i}"), cwd: cwd.into(), live: true, level,
            label: "working".into(), last_activity: Some(act.into()), last_ts: 1e12 - i as f64, started_at: 1e12 - i as f64, tokens_today: None, model: None, agents_running: 0,
            context_pct: Some(30.0), is_our_chat: true, saved_model: None, add_dirs: vec![], branch: None, board_step: None }
    }

    /// Frame cost of the animated scene with events firing (prints ms/frame; run `cargo test --release game_frame -- --nocapture`).
    #[test]
    fn game_frame_cost() {
        let ctx = egui::Context::default();
        crate::setup_style(&ctx);
        let mut snap = Snapshot { ready: true, ..Default::default() };
        let board = |done: usize| Arc::new(crate::board::parse(&(1..=10).map(|n| format!("## [{}] {n}. Step {n}
body
", if n <= done { "x" } else { " " })).collect::<String>()));
        for k in 0..5 {
            let path = format!("D:/p{k}");
            snap.projects.push(crate::backend::Project { name: format!("Project {k}"), path: path.clone() });
            snap.boards.insert(path, board(3));
        }
        let acts = ["Running Edit: a.rs", "Running Bash: ls", "Running Read: x", "Running WebFetch", "Last: done"];
        for i in 0..14 { snap.sessions.push(session(i, &format!("D:/p{}", i % 5), if i % 5 == 4 { Level::You } else { Level::Busy }, acts[i % 5])); }
        let mut gv = GameView::new();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 900.0));
        let mut total = std::time::Duration::ZERO;
        let frames = 240;
        let mut kinds = [false; 3];
        for f in 0..frames {
            if f % 20 == 10 {
                for i in 0..14 { *snap.usage.per_session_today.entry(format!("sid-{i}")).or_default() = (f as u64 * 30_000, 0); }
                if f == 130 { snap.boards.insert("D:/p0".into(), board(4)); snap.sessions[4].level = Level::Busy; snap.sessions[0].level = Level::You; }
            }
            let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
            let t0 = std::time::Instant::now();
            let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, Some("sid-1")); });
            let _ = ctx.tessellate(std::mem::take(&mut out.shapes), 1.0);
            out.textures_delta.clear();
            if f >= 20 { total += t0.elapsed(); }
            for x in &gv.fx { kinds[match x.kind { FxKind::Packet { .. } => 0, FxKind::Ring { .. } => 1, FxKind::Burst { .. } => 2 }] = true; }
        }
        let per = total.as_secs_f64() * 1000.0 / (frames - 20) as f64;
        println!("game frame: {per:.2} ms (x60 fps = {:.0}% of one core)", per * 6.0);
        assert!(gv.fx.len() <= 80);
        assert_eq!(kinds, [true; 3], "packets, rings and bursts should all have fired");
        let e = gv.empire.as_ref().expect("empire loaded on the first frame");
        assert!(e.stock[empire::RESEARCH] >= 15.0 && e.log.iter().any(|l| l.what.contains("step 4.")), "the done board step paid Research");
    }

    /// With the side panel open the scene can be much narrower than the window: layout must not panic.
    #[test]
    fn layout_narrow_no_panic() {
        for w in (300..=1100).step_by(40) {
            for h in [440.0, 480.0, 600.0, 900.0] {
                for n in 0..=MAX_SYSTEMS { for chats in [0, 5, MAX_CHATS] { assert_eq!(layout(n, chats, Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h))).systems.len(), n); } }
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
