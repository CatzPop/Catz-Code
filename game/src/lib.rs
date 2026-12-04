// Catz Code's game mode, as its own crate: the app calls `GameView::draw` with a `World` (see world.rs) and acts on the
// `GameAction` it returns. Nothing in here can reach the app's code.
//
// The "Singularity" scene (design: tab 6 of mockups/orbit-variants.html). Draws the same Snapshot the classic UI
// does as a space scene: a black hole in the middle (accretion disk = 5h usage, halo = weekly), one star system per project,
// chats as planets, BOARD.md steps as a constellation over each star, warp lanes star -> disk, a comms log and a chat roster.
// Moving: disk particles, orbiting planets, flowing lane dashes, star rays. Events come from diffing snapshots (see `GameView::events`):
// token packets, ping rings, board-step bursts, new planets fading in. Repaints (~60 fps) only while the scene is on screen.
pub mod demo;
pub mod combo;
pub mod economy;
pub mod flare;
pub mod perks;
pub mod look;
pub mod panel;
pub mod save;
pub mod upgrades;
pub mod wonders;
pub mod world;

use look::*;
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
    /// "Burn bright" toggle and the smoothed flare of the hole.
    burn: flare::Burn,
    flare_now: f32,
}

impl Default for GameView { fn default() -> Self { Self::new() } }

impl GameView {
    pub fn new() -> Self { GameView { phase: HashMap::new(), seen: None, fx: vec![], born: HashMap::new(), planet_at: HashMap::new(), star_at: HashMap::new(), step_at: HashMap::new(), last_t: f32::NEG_INFINITY, save: save::Save::default(), save_path: save::default_path(), loaded: false, dirty: false, last_save: 0.0, carry: 0, panel: None, combo: combo::Combo::default(), waiting: HashMap::new(), wonder_rem: 0, burn: flare::Burn::default(), flare_now: 0.0 } }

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
        if let (Some(old), false, true) = (&self.seen, stale, snap.ready) {
            for ch in chats {
                let s = ch.s;
                let sid = &s.id;
                let path = ch.sys.map(|i| systems[i].path.clone()).unwrap_or_default();
                match old.level.get(sid) {
                    None => { self.born.insert(sid.clone(), t); }
                    Some(&(was, _)) => {
                        if was != Level::You && s.level == Level::You { self.waiting.insert(sid.clone(), t); }
                        if was == Level::You && s.level != Level::You { if let Some(t0) = self.waiting.remove(sid) { self.combo.answered(t - t0, t); } }
                        if was != Level::You && s.level == Level::You { self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: sid.clone(), col: Color32::from_rgb(0xff, 0x4d, 0x6d) } }); }
                        if was == Level::You && s.level == Level::Busy { self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: sid.clone(), col: OK } }); }
                        if was == Level::Busy && s.level == Level::Ready { earned.chats_done += 1; }
                    }
                }
                if let (Some(&was), Some(&is)) = (old.tokens.get(sid), now.tokens.get(sid)) {
                    if is > was {
                        earned.tokens += is - was;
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
                }
                if wonders::complete(b) && ids.len() > was.len() && self.save.wonders.insert(path.clone()) {
                    wonder_reward += wonders::REWARD;
                    self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: String::new(), col: Color32::from_rgb(0xff, 0xd7, 0x7a) } });
                }
            }
        }
        self.waiting.retain(|id, _| now.level.get(id).is_some_and(|&(l, _)| l == Level::You));
        let gain = economy::income(earned, &mut self.carry);
        let gain = self.combo.apply(gain, t);
        let gain = wonders::apply(gain, self.save.wonders.len(), &mut self.wonder_rem).saturating_add(wonder_reward);
        let gain = self.burn.apply(gain, snap.five_hour_pct.map(|p| (p as f32 / 100.0).clamp(0.0, 1.0)));
        if gain > 0 { self.save.matter = self.save.matter.saturating_add(gain); self.save.lifetime = self.save.lifetime.saturating_add(gain); self.dirty = true; }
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
        let burn_rect = Rect::from_min_size(Pos2::new(lay.comms.left() - 16.0 - 150.0, tl.y + 46.0), Vec2::new(150.0, 20.0));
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
fn planet(p: &Painter, c: Pos2, s: &ChatInfo, sc: f32, t: f32, appear: f32, heading: f32) {
    let pr = 6.5 * sc.max(0.7) * (0.4 + 0.6 * appear);
    let body = PLANET_COLS[(hash01(&s.id) * PLANET_COLS.len() as f32) as usize % PLANET_COLS.len()];
    let fade = if !s.live || s.level == Level::Done { 0.4 } else { 1.0 } * appear;
    match s.level {
        Level::Busy if s.live => radial_glow(p, c, Vec2::splat(pr * (3.8 + 0.4 * (t * 3.0 + hash01(&s.id) * TAU).sin())), tool_col(s.last_activity.as_deref()), 0.55 * appear),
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
fn hole(p: &Painter, lay: &Layout, five: Option<f32>, week: Option<f32>, t: f32, fl: f32) {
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

/// Small painted "radio" mark (emoji draw flat grey here).
fn beacon(p: &Painter, c: Pos2, col: Color32) {
    p.circle_filled(c, 2.5, col);
    p.circle_stroke(c, 5.0, Stroke::new(1.2, alpha(col, 0.6)));
}
/// Comms log, newest first: what each chat did last.
fn comms(p: &Painter, r: Rect, chats: &[Chat], systems: &[System]) {
    p.rect(r, CornerRadius::same(10), PANEL_BG, Stroke::new(1.0, PANEL_BD), egui::StrokeKind::Inside);
    beacon(p, r.left_top() + Vec2::new(18.0, 18.0), WARM);
    text(p, r.left_top() + Vec2::new(30.0, 18.0), Align2::LEFT_CENTER, "COMMS", FontId::monospace(11.0), WARM);
    // (time, line, text colour, side mark colour)
    let mut order: Vec<(f64, String, Color32, Color32)> = chats.iter().filter(|c| c.s.last_ts > 0.0).map(|ch| {
        let s = ch.s;
        let col = match s.level { Level::You => ASK, Level::Failed => BAD, Level::Ready => OK, _ if !s.live => DIMV, _ => Color32::from_rgb(0xd8, 0xc8, 0xdc) };
        let what = s.last_activity.as_deref().filter(|a| !a.is_empty()).unwrap_or(&s.label);
        (s.last_ts, format!("{}: {}", s.name, what), col, ch.sys.map_or(DIM, |i| systems[i].color))
    }).collect();
    let fits = (((r.height() - 44.0) / 16.0).floor().max(1.0)) as usize;
    order.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    order.truncate(fits);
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
fn roster(p: &Painter, lay: &Layout, chats: &[Chat], systems: &[System], t: f32, selected: Option<&str>) -> Vec<(Rect, usize)> {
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
        let open = selected == Some(s.id.as_str());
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
        let mut kinds = [false; 3];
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
            for x in &gv.fx { kinds[match x.kind { FxKind::Packet { .. } => 0, FxKind::Ring { .. } => 1, FxKind::Burst { .. } => 2 }] = true; }
        }
        let per = total.as_secs_f64() * 1000.0 / (frames - 20) as f64;
        println!("game frame: {per:.2} ms (x60 fps = {:.0}% of one core)", per * 6.0);
        assert!(gv.fx.len() <= 80);
        assert_eq!(kinds, [true; 3], "packets, rings and bursts should all have fired");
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
