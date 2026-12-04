// Catz Code's game mode, as its own crate: the app calls `GameView::draw` with a `World` (see world.rs) and acts on the
// `GameAction` it returns. Nothing in here can reach the app's code.
//
// The "Singularity" scene (design: tab 6 of mockups/orbit-variants.html). Draws the same Snapshot the classic UI
// does as a space scene: a black hole in the middle (accretion disk = 5h usage, halo = weekly), one star system per project,
// chats as planets, BOARD.md steps as a constellation over each star, warp lanes star -> disk, a comms log and a chat roster.
// Moving: disk particles, orbiting planets, flowing lane dashes, star rays. Events come from diffing snapshots (see `GameView::events`):
// token packets, ping rings, board-step bursts, new planets fading in. Repaints (~60 fps) only while the scene is on screen.
pub mod demo;
pub mod balance;
pub mod combo;
pub mod economy;
pub mod flare;
pub mod milestones;
pub mod perks;
pub mod look;
mod paint;
pub mod panel;
pub mod save;
pub mod upgrades;
pub mod wonders;
pub mod world;

use look::*;
use paint::*;
pub use world::{Board, Chat as ChatInfo, Level, Project, Step, StepStatus, World};
use world::StepStatus as Status;
use egui::{Align2, Color32, CornerRadius, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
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
    /// HUD buttons under the title: Classic view, + New chat (wrapping to a second row before the comms box).
    pub buttons: Vec<Rect>,
}

/// HUD button widths, in order.
const BTN_W: [f32; 2] = [120.0, 120.0];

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
    Layout { hole, rh, sc, systems, comms, roster, roster_rows: rows, roster_cols: cols, card_w, buttons }
}


/// A chat drawn in the scene.
struct Chat<'a> { s: &'a ChatInfo, sys: Option<usize> }

/// A star system: a project (or "Other" for chats in no known project).
struct System<'a> { name: String, path: String, color: Color32, board: Option<&'a Board>, chats: Vec<usize> }

/// Order chats by how much they need you: needs you, stopped, working, finished, then the rest; newest first within each.
fn rank(s: &ChatInfo) -> u8 { match (s.live, s.level) { (_, Level::You) => 0, (_, Level::Failed) => 1, (true, Level::Busy) => 2, (_, Level::Ready) => 3, _ => 4 } }

/// What the last snapshot looked like, to see what changed.
struct Seen { level: HashMap<String, (Level, bool)>, tokens: HashMap<String, u64>, done: HashMap<String, HashSet<u32>> }

enum FxKind {
    /// Token packet: rides the project's lane into the hole.
    Packet { path: String, col: Color32 },
    /// Ping rings around a planet.
    Ring { sid: String, col: Color32 },
    /// A board step turned done: burst on its star plus its title.
    Burst { path: String, step: u32, title: String },
    /// "+N" Matter text floating up from the hole.
    Gain { n: u64 },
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
}

/// What the pointer is over in the scene.
enum Hit { Chat(usize), Star(usize) }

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
    /// What is kept between runs (Matter, lifetime Matter, upgrades); loaded on the first draw.
    save: save::Save,
    save_path: Option<std::path::PathBuf>,
    loaded: bool,
    dirty: bool,
    last_save: f32,
    /// Tokens fed to the hole that are not yet a whole Matter.
    carry: u64,
    /// Project path of the star whose upgrade panel is open.
    panel: Option<String>,
    /// Attention combo, and when each chat started needing you (scene seconds).
    combo: combo::Combo,
    waiting: HashMap<String, f32>,
    /// Hundredths of Matter left over from the Wonder bonus.
    wonder_rem: u64,
    deco_rem: u64,
    /// Fractions left over from the per-system Beacon / Observatory / Shipyard bonuses.
    perk_rem: [u64; 3],
    /// "Burn bright" toggle and the smoothed flare of the hole.
    burn: flare::Burn,
    flare_now: f32,
    /// Milestone toast: the mark crossed and the scene second it appeared.
    toast: Option<(u64, f32)>,
    /// Matter gained but not yet shown as floating "+N" text, and when the last one was shown.
    pop: u64,
    pop_t: f32,
}

impl Default for GameView { fn default() -> Self { Self::new() } }

impl GameView {
    pub fn new() -> Self { GameView { phase: HashMap::new(), seen: None, fx: vec![], born: HashMap::new(), planet_at: HashMap::new(), star_at: HashMap::new(), step_at: HashMap::new(), last_t: f32::NEG_INFINITY, save: save::Save::default(), save_path: save::default_path(), loaded: false, dirty: false, last_save: 0.0, carry: 0, panel: None, combo: combo::Combo::default(), waiting: HashMap::new(), wonder_rem: 0, deco_rem: 0, perk_rem: [0; 3], burn: flare::Burn::default(), flare_now: 0.0, toast: None, pop: 0, pop_t: f32::NEG_INFINITY } }

    /// Demo only (`--burn`): burning bright from the start.
    pub fn demo_burn(&mut self) { self.burn.on = true; }
    /// Demo/test: mark a project as a Wonder.
    pub fn demo_wonder(&mut self, path: &str) { self.save.wonders.insert(path.to_string()); }

    /// Demo only (`--combo`): a live streak of `n` fast answers.
    pub fn demo_combo(&mut self, n: u32, t: f32) { for _ in 0..n { self.combo.answered(1.0, t); } }

    /// Never reads or writes the save file (tests, the demo window).
    pub fn without_save(mut self) -> Self { self.save_path = None; self }

    /// Opens a star's upgrade panel with some Matter in hand (the demo's `--panel`).
    pub fn demo_panel(&mut self, path: &str, matter: u64) { self.panel = Some(path.to_string()); self.save.matter = matter; }

    /// Demo only (`--perks`): give a system upgrade levels so their look can be checked.
    pub fn demo_levels(&mut self, path: &str, beacon: u32, observatory: u32, shipyard: u32) {
        self.save.set_level(path, "beacon", beacon); self.save.set_level(path, "observatory", observatory); self.save.set_level(path, "shipyard", shipyard);
    }

    /// Matter earned over all runs: the score.
    pub fn lifetime(&self) -> u64 { self.save.lifetime }

    /// Loads the save once; writes it at most every 10 s while changed. A failed write is ignored (tried again next time).
    fn persist(&mut self, t: f32) {
        let Some(path) = self.save_path.clone() else { return };
        if !self.loaded { self.save = save::load(&path); self.loaded = true; self.last_save = t; return; }
        if self.dirty && t - self.last_save >= 10.0 {
            self.last_save = t;
            if save::store(&path, &self.save).is_ok() { self.dirty = false; }
        }
    }


    /// Diffs this snapshot against the last one and queues effects. The first snapshot (and the first after the scene was hidden) only records.
    fn events(&mut self, snap: &World, systems: &[System], chats: &[Chat], t: f32) {
        let mut now = Seen { level: HashMap::new(), tokens: HashMap::new(), done: HashMap::new() };
        for s in &snap.chats {
            now.level.insert(s.id.clone(), (s.level, s.live));
            if let Some(n) = s.tokens_today { now.tokens.insert(s.id.clone(), n); }
        }
        for p in &snap.projects { if let Some(b) = &p.board { now.done.insert(p.path.clone(), b.steps.iter().filter(|s| s.status == Status::Done).map(|s| s.id).collect()); } }
        let stale = t - self.last_t > 1.0;
        if stale { self.fx.clear(); self.born.clear(); }
        let mut earned = economy::Events::default();
        let mut wonder_reward = 0u64;
        let mut extra = 0u64;
        if let (Some(old), false, true) = (&self.seen, stale, snap.ready) {
            for ch in chats {
                let s = ch.s;
                let sid = &s.id;
                let path = ch.sys.map(|i| systems[i].path.clone()).unwrap_or_default();
                match old.level.get(sid) {
                    None => { self.born.insert(sid.clone(), t); }
                    Some(&(was, _)) => {
                        if was != Level::You && s.level == Level::You { self.waiting.insert(sid.clone(), t); }
                        if was == Level::You && s.level != Level::You { if let Some(t0) = self.waiting.remove(sid) { self.combo.answered_wide(t - t0, t, upgrades::find("relay").map_or(0, |u| u.effect_pct(self.save.level(&path, "relay")))); } }
                        if was != Level::You && s.level == Level::You { self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: sid.clone(), col: Color32::from_rgb(0xff, 0x4d, 0x6d) } }); }
                        if was == Level::You && s.level == Level::Busy { self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: sid.clone(), col: OK } }); }
                        if was == Level::Busy && s.level == Level::Ready {
                            earned.chats_done += 1;
                            extra += balance::system_extra(economy::CHAT_DONE, "shipyard", self.save.level(&path, "shipyard"), &mut self.perk_rem[2]);
                        }
                    }
                }
                if let (Some(&was), Some(&is)) = (old.tokens.get(sid), now.tokens.get(sid)) {
                    if is > was {
                        earned.tokens = earned.tokens.saturating_add(is - was).saturating_add(balance::system_extra(is - was, "beacon", self.save.level(&path, "beacon"), &mut self.perk_rem[0]));
                        let n = (1 + (is - was) / 20_000).min(4) as usize;
                        for k in 0..n { self.fx.push(Fx { t0: t + k as f32 * 0.18, kind: FxKind::Packet { path: path.clone(), col: tool_col(s.last_activity.as_deref()) } }); }
                    }
                }
            }
            for (path, ids) in &now.done {
                let Some(was) = old.done.get(path) else { continue };
                let Some(b) = snap.projects.iter().find(|p| &p.path == path).and_then(|p| p.board.as_ref()) else { continue };
                for st in b.steps.iter().filter(|st| ids.contains(&st.id) && !was.contains(&st.id)) {
                    self.fx.push(Fx { t0: t, kind: FxKind::Burst { path: path.clone(), step: st.id, title: format!("{}. {}", st.id, st.title) } });
                    earned.steps_done += 1;
                    extra += balance::system_extra(economy::STEP_DONE, "observatory", self.save.level(path, "observatory"), &mut self.perk_rem[1]);
                }
                if wonders::complete(b) && ids.len() > was.len() && self.save.wonders.insert(path.clone()) {
                    wonder_reward += wonders::REWARD;
                    self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: String::new(), col: Color32::from_rgb(0xff, 0xd7, 0x7a) } });
                }
            }
        }
        self.waiting.retain(|id, _| now.level.get(id).is_some_and(|&(l, _)| l == Level::You));
        let gain = economy::income(earned, &mut self.carry).saturating_add(extra);
        let gain = balance::decompressor_gain(gain, self.save.level(panel::GLOBAL_KEY, "decompressor"), &mut self.deco_rem);
        let gain = self.combo.apply(gain, t);
        let gain = wonders::apply(gain, self.save.wonders.len(), &mut self.wonder_rem).saturating_add(wonder_reward);
        let gain = self.burn.apply(gain, snap.five_hour_pct.map(|p| (p as f32 / 100.0).clamp(0.0, 1.0)));
        if gain > 0 {
            let before = self.save.lifetime;
            self.save.matter = self.save.matter.saturating_add(gain); self.save.lifetime = self.save.lifetime.saturating_add(gain); self.dirty = true; self.pop = self.pop.saturating_add(gain);
            if self.loaded { if let Some(m) = milestones::crossed(before, self.save.lifetime) { self.toast = Some((m, t)); } }
        }
        if self.pop > 0 && t - self.pop_t >= 0.8 { self.fx.push(Fx { t0: t, kind: FxKind::Gain { n: self.pop } }); self.pop = 0; self.pop_t = t; }
        if self.fx.len() > 80 { let n = self.fx.len() - 80; self.fx.drain(..n); }
        self.seen = if snap.ready { Some(now) } else { None };
        self.last_t = t;
    }

    /// Draws the scene into `rect`; `selected` = the chat open in the side panel (ringed). Returns what was clicked.
    pub fn draw(&mut self, ui: &mut egui::Ui, snap: &World, rect: Rect, selected: Option<&str>) -> Option<GameAction> {
        let t = ui.input(|i| i.time) as f32;
        let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.1);
        // ~60 fps, only while the scene is on screen (a minimised or hidden window draws nothing, so nothing keeps it awake).
        if ui.is_rect_visible(rect) && !ui.input(|i| i.viewport().minimized == Some(true)) { ui.ctx().request_repaint_after(Duration::from_millis(16)); }
        // Chats worth showing: open ones and finished ones still listed (closed sessions stay out), most urgent first.
        let mut shown: Vec<&ChatInfo> = snap.chats.iter().filter(|s| s.live || s.level != Level::Done).collect();
        shown.sort_by(|a, b| rank(a).cmp(&rank(b)).then(b.last_ts.max(b.started_at).partial_cmp(&a.last_ts.max(a.started_at)).unwrap_or(std::cmp::Ordering::Equal)));
        shown.truncate(MAX_CHATS);
        let chats: Vec<Chat> = shown.iter().map(|s| Chat { s, sys: None }).collect();
        let (systems, chats) = systems(snap, chats);
        let lay = layout(systems.len(), chats.len(), rect);
        self.persist(t);
        self.events(snap, &systems, &chats, t);
        self.planet_at.clear(); self.star_at.clear(); self.step_at.clear();
        let p = ui.painter_at(rect);

        backdrop(&p, rect, &lay);
        let five = snap.five_hour_pct.map(|p| (p as f32 / 100.0).clamp(0.0, 1.0));
        let week = snap.week_pct.map(|p| (p as f32 / 100.0).clamp(0.0, 1.0));
        // Warp lanes first (under everything), then the hole, then the systems.
        for (i, sys) in systems.iter().enumerate() {
            let busy = sys.chats.iter().any(|&c| chats[c].s.live && chats[c].s.level == Level::Busy);
            lane(&p, &lay, lay.systems[i], sys.color, busy, t);
        }
        let target = (flare::flare(five) + if self.burn.on { 0.35 } else { 0.0 }).min(1.0);
        self.flare_now += (target - self.flare_now) * (dt * 2.5).min(1.0);
        hole(&p, &lay, five, week, t, self.flare_now);
        for (i, sys) in systems.iter().enumerate() { self.system(&p, &lay, lay.systems[i], sys, &chats, t, dt); }
        self.effects(&p, &lay, t);
        // The chat open in the side panel: a steady ring around its planet.
        if let Some(&c) = selected.and_then(|id| self.planet_at.get(id)) {
            let r = 6.5 * lay.sc.max(0.7) + 6.0 + 1.5 * (t * 2.0).sin();
            p.circle_stroke(c, r, Stroke::new(1.5, white(0.9)));
            p.circle_stroke(c, r + 4.0, Stroke::new(1.0, white(0.25)));
        }

        // HUD: title, back button, comms log, roster.
        let tl = rect.left_top() + Vec2::new(20.0, 16.0);
        text(&p, tl + Vec2::new(1.5, 1.5), Align2::LEFT_TOP, "SINGULARITY", bold(22.0), alpha(Color32::from_rgb(255, 120, 40), 0.45));
        text(&p, tl, Align2::LEFT_TOP, "SINGULARITY", bold(22.0), Color32::WHITE);
        let mt = format!("{} MATTER", self.save.matter);
        text(&p, Pos2::new(lay.comms.left() - 16.0, tl.y), Align2::RIGHT_TOP, &mt, bold(22.0), Color32::from_rgb(255, 170, 70));
        let streak = self.combo.streak(t);
        if streak > 0 {
            let left = self.combo.time_left(t);
            let at = Pos2::new(lay.comms.left() - 16.0, tl.y + 26.0);
            let r = text(&p, at, Align2::RIGHT_TOP, &format!("ATTENTION x{}.{}", self.combo.percent(t) / 100, self.combo.percent(t) % 100 / 10), semibold(12.0), alpha(ASK, 0.7 + 0.3 * left));
            let bar = Rect::from_min_size(Pos2::new(r.left(), r.bottom() + 2.0), Vec2::new(r.width(), 2.0));
            p.rect_filled(bar, 1.0, alpha(ASK, 0.2));
            p.rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * left, 2.0)), 1.0, ASK);
        }
        // Burn bright pill under the combo badge: opt in to more Matter near the limit. Only the game's Matter; real usage is untouched.
        let burn_w = if rect.width() < 900.0 { 128.0 } else { 150.0 };
        let burn_rect = Rect::from_min_size(Pos2::new(lay.comms.left() - 16.0 - burn_w, tl.y + 46.0), Vec2::new(burn_w, 20.0));
        let bresp = ui.interact(burn_rect, ui.scope_id().with("game_burn"), egui::Sense::click());
        if bresp.clicked() { self.burn.toggle(); }
        if bresp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
        {
            let on = self.burn.on;
            let col = if on { Color32::from_rgb(0xff, 0xc8, 0x70) } else { DIM };
            p.rect_filled(burn_rect, 10.0, alpha(col, if on { 0.2 } else { 0.08 }));
            p.rect_stroke(burn_rect, 10.0, Stroke::new(1.0, alpha(col, if bresp.hovered() { 0.9 } else { 0.5 })), egui::StrokeKind::Inside);
            let label = if on { format!("BURN BRIGHT x{}.{:02}", self.burn.percent(five) / 100, self.burn.percent(five) % 100) } else { "BURN BRIGHT off".to_string() };
            text(&p, burn_rect.center(), Align2::CENTER_CENTER, &label, semibold(10.5), col);
        }
        let bresp = bresp.on_hover_text("Burn bright: more Matter the closer the 5h limit. Only the game's Matter; your real usage is not changed.");
        let _ = bresp;
        let wn = self.save.wonders.len();
        let wtxt = if wn > 0 { format!(" · {wn} wonder{} +{}%", if wn == 1 { "" } else { "s" }, wonders::bonus_pct(wn)) } else { String::new() };
        let sub = format!("{} systems · {} worlds · {} tokens fed to the hole today · lifetime {}{wtxt}", systems.len(), chats.len(), fmt_tokens(snap.tokens_today), self.save.lifetime);
        text(&p, tl + Vec2::new(2.0, 30.0), Align2::LEFT_TOP, &sub, FontId::monospace(11.0), SUB);
        if let Some((m, t0)) = self.toast {
            let a = milestones::alpha(t - t0);
            if a <= 0.0 { self.toast = None; } else {
                let r = Rect::from_min_size(tl + Vec2::new(2.0, 48.0), Vec2::new(250.0, 24.0));
                p.rect_filled(r, 12.0, alpha(Color32::from_rgb(40, 24, 8), 0.85 * a));
                p.rect_stroke(r, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(255, 190, 90), 0.8 * a)), egui::StrokeKind::Inside);
                text(&p, r.center(), Align2::CENTER_CENTER, &format!("Milestone: {} Matter earned", milestones::label(m)), semibold(11.5), alpha(Color32::from_rgb(255, 200, 120), a));
            }
        }
        comms(&p, lay.comms, &chats, &systems);
        let cards = roster(&p, &lay, &chats, &systems, t, selected);
        if snap.ready && chats.is_empty() && systems.is_empty() {
            text(&p, lay.hole + Vec2::new(0.0, lay.rh * 2.2), Align2::CENTER_TOP, "No projects or chats yet", semibold(13.0), DIM);
        }

        // Clicks: one sense over the whole scene, the target picked from the pointer (roster card, else the nearest planet, else a star).
        // Registered before the buttons, so those still get their own clicks.
        let scene = ui.interact(rect, egui::Id::unique("game_scene"), egui::Sense::click());
        // The open upgrade panel sits on top: it takes the pointer before anything under it.
        let open = self.panel.as_ref().and_then(|path| systems.iter().position(|s| &s.path == path));
        if open.is_none() { self.panel = None; }
        let play = open.map(|i| panel::panel_layout(lay.systems[i], rect, upgrades::CATALOGUE.len()));
        let on_panel = match (&play, scene.hover_pos()) { (Some(l), Some(q)) => l.hit(q), _ => None };
        let hit = scene.hover_pos().filter(|_| on_panel.is_none()).and_then(|q| {
            if let Some(&(_, i)) = cards.iter().find(|(r, _)| r.contains(q)) { return Some(Hit::Chat(i)); }
            if lay.roster_rows > 0 && lay.roster.contains(q) { return None; }
            let near = chats.iter().enumerate().filter_map(|(i, ch)| self.planet_at.get(&ch.s.id).map(|c| (i, c.distance(q))))
                .filter(|&(_, d)| d <= 16.0).min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, _)) = near { return Some(Hit::Chat(i)); }
            systems.iter().enumerate().filter(|(_, s)| !s.path.is_empty())
                .map(|(i, _)| (i, lay.systems[i].distance(q))).filter(|&(_, d)| d <= (24.0 * lay.sc).max(18.0))
                .min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| Hit::Star(i))
        });
        let mut act = None;
        if let Some(h) = hit.as_ref() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if scene.clicked() {
                match h {
                    Hit::Chat(i) => act = Some(GameAction::Chat(chats[*i].s.id.clone())),
                    Hit::Star(i) => { let path = systems[*i].path.clone(); self.panel = if self.panel.as_deref() == Some(path.as_str()) { None } else { Some(path) }; }
                }
            }
        } else if scene.clicked() && on_panel.is_none() { self.panel = None; }
        if let (Some(i), Some(l)) = (open, &play) {
            if on_panel.is_some_and(|h| h != panel::PanelHit::Inside) { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
            if scene.clicked() {
                match on_panel {
                    Some(panel::PanelHit::Close) => self.panel = None,
                    Some(panel::PanelHit::Board) if systems[i].board.is_some() => act = Some(GameAction::Board(systems[i].path.clone())),
                    Some(panel::PanelHit::Buy(k)) => { if panel::buy(&mut self.save, &systems[i].path, k) { self.dirty = true; } }
                    _ => {}
                }
            }
            panel::draw(&p, l, &systems[i].name, systems[i].color, &self.save, &systems[i].path, on_panel, systems[i].board.is_some());
        }

        // Buttons under the title (beside it they run into the comms box once the side panel narrows the scene).
        ui.scope_builder(egui::UiBuilder::new().max_rect(lay.buttons[0]), |ui| {
            if button(ui, "Classic view", Btn::Normal, false).on_hover_text("Back to the cards and lists").clicked() { act = Some(GameAction::Classic); }
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(lay.buttons[1]), |ui| {
            if button(ui, "+ New chat", Btn::Primary, false).on_hover_text("Start a chat (Ctrl+N); it opens on the right").clicked() { act = Some(GameAction::New); }
        });
        // Tooltip last, over everything.
        if let (Some(h), Some(q)) = (&hit, scene.hover_pos()) {
            let lines: Vec<(String, FontId, Color32)> = match h {
                Hit::Chat(i) => {
                    let ch = &chats[*i];
                    let s = ch.s;
                    let proj = ch.sys.map_or("Other".to_string(), |k| systems[k].name.clone());
                    let tool = s.last_activity.clone().filter(|a| !a.is_empty()).unwrap_or_else(|| s.label.clone());
                    let ctx = s.context_pct.map_or("context —".to_string(), |c| format!("context {}%", c.round() as i64));
                    vec![(s.name.clone(), bold(12.5), Color32::WHITE), (proj, semibold(10.5), ch.sys.map_or(DIM, |k| systems[k].color)),
                        (tool, FontId::monospace(10.5), tool_col(s.last_activity.as_deref()).lerp_to_gamma(Color32::WHITE, 0.3)), (ctx, FontId::monospace(10.5), SUB),
                        ("click: open the chat".into(), FontId::proportional(10.0), DIMV)]
                }
                Hit::Star(i) => {
                    let s = &systems[*i];
                    let n = s.chats.len();
                    let board = s.board.map_or("no board yet".to_string(), |b| format!("board {}/{} done", b.done(), b.steps.len()));
                    vec![(s.name.clone(), bold(12.5), Color32::WHITE), (format!("{n} chat{} · {board}", if n == 1 { "" } else { "s" }), FontId::monospace(10.5), alpha(s.color, 0.95)),
                        ("click: upgrades and its Dev board".into(), FontId::proportional(10.0), DIMV)]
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
        self.fx.retain(|f| t - f.t0 < match f.kind { FxKind::Packet { .. } => 3.0, FxKind::Ring { .. } => 1.9, FxKind::Burst { .. } => 4.0, FxKind::Gain { .. } => 2.2 });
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
                FxKind::Gain { n } => {
                    let ta = (age / 0.25).min(1.0) * (1.0 - ((age - 1.4) / 0.8).clamp(0.0, 1.0));
                    let at = lay.hole + Vec2::new(0.0, -lay.rh * 1.6 - age * 22.0 * sc);
                    let s = format!("+{n}");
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
                    let og = perks::step_glow(self.save.level(&sys.path, "observatory"));
                    radial_glow(p, q, Vec2::splat(14.0 * sc.max(0.7) * og), col, (0.8 * og).min(1.0));
                    p.circle_filled(q, 2.4 * og.sqrt(), Color32::WHITE);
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
            let stage = b.stage.map(|i| format!("stage {} · ", i + 1)).unwrap_or_default();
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
        planets.sort_by(|a, b| a.0.y.partial_cmp(&b.0.y).unwrap());
        let labels = mine.len() == 1;
        for (q, s, h) in planets.iter().filter(|(q, _, _)| q.y < c.y) { planet(p, *q, s, sc, t, self.appear(&s.id, t), *h); }
        if self.save.wonders.contains(&sys.path) { wonders::halo(p, c, sc, t); }
        perks::beacon_rings(p, c, col, self.save.level(&sys.path, "beacon"), sc, t);
        star(p, c, col, sc, t);
        perks::escorts(p, c, col, self.save.level(&sys.path, "shipyard"), rings, sc, t, hash01(&sys.path) * TAU);
        for (q, s, h) in planets.iter().filter(|(q, _, _)| q.y >= c.y) { planet(p, *q, s, sc, t, self.appear(&s.id, t), *h); }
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
fn systems<'a>(snap: &'a World, mut chats: Vec<Chat<'a>>) -> (Vec<System<'a>>, Vec<Chat<'a>>) {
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
    /// Frame cost of the animated scene with events firing (prints ms/frame; run `cargo test --release game_frame -- --nocapture`).
    #[test]
    fn game_frame_cost() {
        let ctx = egui::Context::default();
        look::fonts(&ctx);
        let mut snap = demo::world(5, 14);
        let mut gv = GameView::new().without_save();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 900.0));
        let mut total = std::time::Duration::ZERO;
        let frames = 240;
        let mut kinds = [false; 4];
        for f in 0..frames {
            if f % 20 == 10 {
                for c in &mut snap.chats { c.tokens_today = Some(f as u64 * 30_000); }
                if f == 130 { snap.projects[0].board = Some(demo::board(10, 4)); snap.chats[4].level = Level::Busy; snap.chats[0].level = Level::You; }
            }
            let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
            let t0 = std::time::Instant::now();
            let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, Some("sid-1")); });
            let _ = ctx.tessellate(std::mem::take(&mut out.shapes), 1.0);
            out.textures_delta.clear();
            if f >= 20 { total += t0.elapsed(); }
            for x in &gv.fx { kinds[match x.kind { FxKind::Packet { .. } => 0, FxKind::Ring { .. } => 1, FxKind::Burst { .. } => 2, FxKind::Gain { .. } => 3 }] = true; }
        }
        let per = total.as_secs_f64() * 1000.0 / (frames - 20) as f64;
        println!("game frame: {per:.2} ms (x60 fps = {:.0}% of one core)", per * 6.0);
        assert!(gv.fx.len() <= 80);
        assert_eq!(kinds, [true; 4], "packets, rings, bursts and gains should all have fired");
        assert!(gv.lifetime() >= 3, "a done board step scores");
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
