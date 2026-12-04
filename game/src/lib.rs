// Catz Code's game mode, as its own crate: the app calls `GameView::draw` with a `World` (see world.rs) and acts on the
// `GameAction` it returns. Nothing in here can reach the app's code.
//
// The "Singularity" scene (design: tab 6 of mockups/orbit-variants.html). Draws the same Snapshot the classic UI
// does as a space scene: a black hole in the middle (accretion disk = 5h usage, halo = weekly), one star system per project,
// chats as planets, BOARD.md steps as a constellation over each star, warp lanes star -> disk, a comms log and a chat roster.
// Moving: disk particles, orbiting planets, flowing lane dashes, star rays. Events come from diffing snapshots (see `GameView::events`):
// token packets, ping rings, board-step bursts, new planets fading in. Repaints (~60 fps) only while the scene is on screen.
pub mod demo;
mod demo_hooks;
mod events;
mod hud;
mod layout;
mod scene;
mod toasts;
pub mod ambient;
pub mod nebula;
pub mod mass;
pub mod balance;
pub mod combo;
pub mod economy;
pub mod flare;
pub mod hole_tip;
mod comms_tip;
pub mod meteor;
pub mod milestones;
pub mod rate;
pub mod perks;
pub mod pressure;
pub mod look;
mod paint;
mod comms;
pub mod panel;
pub mod save;
pub mod stats;
pub mod achievements;
pub mod streak;
pub mod upgrades;
pub mod wonders;
pub mod world;

use look::*;
use paint::*;
use comms::*;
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

pub use layout::{layout, Layout};
#[cfg(test)]
use layout::roster_grid;


/// A chat drawn in the scene.
struct Chat<'a> { s: &'a ChatInfo, sys: Option<usize> }

/// A star system: a project (or "Other" for chats in no known project).
struct System<'a> { name: String, path: String, color: Color32, board: Option<&'a Board>, chats: Vec<usize> }

/// Order chats by how much they need you: needs you, stopped, working, finished, then the rest; newest first within each.
fn rank(s: &ChatInfo) -> u8 { match (s.live, s.level) { (_, Level::You) => 0, (_, Level::Failed) => 1, (true, Level::Busy) => 2, (_, Level::Ready) => 3, _ => 4 } }

/// Roster order: by `rank`, then newest activity first; needs-you chats the other way round (longest wait first).
fn roster_order(a: &ChatInfo, b: &ChatInfo) -> std::cmp::Ordering {
    let (ta, tb) = (a.last_ts.max(a.started_at), b.last_ts.max(b.started_at));
    let by_time = if a.level == Level::You && b.level == Level::You { ta.partial_cmp(&tb) } else { tb.partial_cmp(&ta) };
    rank(a).cmp(&rank(b)).then(by_time.unwrap_or(std::cmp::Ordering::Equal))
}

/// "2 need you, 1 working" for the chats the roster hides; None when none of them is either.
fn hidden_summary<'a>(chats: impl Iterator<Item = &'a ChatInfo>) -> Option<String> {
    let (mut you, mut busy) = (0, 0);
    for c in chats { match rank(c) { 0 => you += 1, 2 => busy += 1, _ => {} } }
    let mut parts = Vec::new();
    if you > 0 { parts.push(format!("{you} need you")); }
    if busy > 0 { parts.push(format!("{busy} working")); }
    if parts.is_empty() { None } else { Some(parts.join(", ")) }
}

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
    /// A chat finished its turn: a ring of sparks flies off its planet.
    Done { sid: String },
    /// A new Wonder was earned: gold rings expand over its star.
    Pulse { path: String },
    /// A meteor shower streaks across a system.
    Meteors { path: String },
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
    /// System caption boxes of this frame; the 5H/WEEK labels slide off them.
    captions: Vec<Rect>,
    /// Name caption box per system path this frame (hover/click target like the star).
    name_at: HashMap<String, Rect>,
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
    /// Needs-you chats answered since this run started ("Patient" at `achievements::PATIENT_AT`).
    answered_run: u32,
    /// Most needs-you chats waiting at once since the list was last empty ("Clean sweep" at `achievements::SWEEP_AT`).
    peak_waiting: u32,
    /// When each chat last finished (Busy -> Ready), scene seconds; the roster shows a gold dot for a minute.
    finished: HashMap<String, f32>,
    /// Hundredths of Matter left over from the Wonder bonus.
    wonder_rem: u64,
    /// Event lines for the comms log (time in ms, text): newest last, at most 3, shown for 10 minutes.
    notes: Vec<(f64, String)>,
    deco_rem: u64,
    /// Fractions left over from the per-system Beacon / Observatory / Shipyard bonuses.
    perk_rem: [u64; 4],
    /// "Burn bright" toggle and the smoothed flare of the hole.
    burn: flare::Burn,
    flare_now: f32,
    /// Milestone toast: the mark crossed and the scene second it appeared.
    toast: Option<(u64, f32)>,
    /// Lifetime Matter samples for the "+N/min" HUD note.
    rate: rate::Rate,
    /// Achievements earned when last checked (None until the save is loaded) and the achievement toast.
    ach_n: Option<usize>,
    ach_toast: Option<(&'static str, f32)>,
    /// Wonder toast: the project's short name and the scene second it appeared.
    wonder_toast: Option<(String, f32)>,
    /// Day-streak toast: the new streak and the scene second it appeared.
    streak_toast: Option<(u32, f32)>,
    /// First-upgrade toast: the system's short name and the scene second it appeared.
    first_toast: Option<(String, f32)>,
    /// One-step-from-Wonder toast: the system's short name and the scene second it appeared.
    one_step_toast: Option<(String, f32)>,
    /// "Back from the void" toast: the scene second a stale needs-you chat was answered.
    void_toast: Option<f32>,
    /// Daily-goal bar: whether the goal was already met on the last frame (None = not seen yet) and the scene second it was reached.
    goal_met: Option<bool>,
    goal_flash: f32,
    /// Matter gained but not yet shown as floating "+N" text, and when the last one was shown.
    pop: u64,
    pop_t: f32,
    stats_open: bool,
    /// Scene second the next meteor shower is due (non-finite = not scheduled yet) and how many have fired.
    meteor_next: f32,
    meteor_seq: u32,
}

impl Default for GameView { fn default() -> Self { Self::new() } }

impl GameView {
    pub fn new() -> Self { GameView { phase: HashMap::new(), seen: None, fx: vec![], born: HashMap::new(), planet_at: HashMap::new(), star_at: HashMap::new(), step_at: HashMap::new(), captions: Vec::new(), name_at: HashMap::new(), last_t: f32::NEG_INFINITY, save: save::Save::default(), save_path: save::default_path(), loaded: false, dirty: false, last_save: 0.0, carry: 0, panel: None, combo: combo::Combo::default(), waiting: HashMap::new(), answered_run: 0, peak_waiting: 0, finished: HashMap::new(), wonder_rem: 0, notes: Vec::new(), deco_rem: 0, perk_rem: [0; 4], burn: flare::Burn::default(), flare_now: 0.0, toast: None, rate: rate::Rate::default(), ach_n: None, ach_toast: None, wonder_toast: None, streak_toast: None, first_toast: None, one_step_toast: None, void_toast: None, goal_met: None, goal_flash: f32::NEG_INFINITY, pop: 0, pop_t: f32::NEG_INFINITY, stats_open: false, meteor_next: f32::NEG_INFINITY, meteor_seq: 0 } }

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


    /// Draws the scene into `rect`; `selected` = the chat open in the side panel (ringed). Returns what was clicked.
    pub fn draw(&mut self, ui: &mut egui::Ui, snap: &World, rect: Rect, selected: Option<&str>) -> Option<GameAction> {
        let t = ui.input(|i| i.time) as f32;
        let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.1);
        // ~60 fps, only while the scene is on screen (a minimised or hidden window draws nothing, so nothing keeps it awake).
        if ui.is_rect_visible(rect) && !ui.input(|i| i.viewport().minimized == Some(true)) { ui.ctx().request_repaint_after(Duration::from_millis(16)); }
        // Chats worth showing: open ones and finished ones still listed (closed sessions stay out), most urgent first.
        let mut shown: Vec<&ChatInfo> = snap.chats.iter().filter(|s| s.live || s.level != Level::Done).collect();
        shown.sort_by(|a, b| roster_order(a, b));
        shown.truncate(MAX_CHATS);
        let chats: Vec<Chat> = shown.iter().map(|s| Chat { s, sys: None }).collect();
        let (systems, chats) = scene::systems(snap, chats);
        let lay = layout(systems.len(), chats.len(), rect);
        self.persist(t);
        self.events(snap, &systems, &chats, t);
        self.planet_at.clear(); self.star_at.clear(); self.step_at.clear(); self.captions.clear(); self.name_at.clear();
        // Burn bright and Stats pills count as captions, so step titles dodge them.
        { let bw = if rect.width() < 900.0 { 128.0 } else { 150.0 }; let y = rect.top() + 16.0 + 46.0; let gx = lay.comms.left() - if rect.width() < 900.0 { 28.0 } else { 16.0 }; self.captions.push(Rect::from_min_max(Pos2::new(gx - bw, y), Pos2::new(gx, y + 56.0)));
          // The today / this-week goal bars (under the buttons) count too.
          let g0 = rect.left_top() + Vec2::new(20.0, 16.0 + 101.0); self.captions.push(Rect::from_min_size(g0, Vec2::new(215.0, 28.0))); }
        let p = ui.painter_at(rect);

        backdrop(&p, rect, &lay); nebula::draw(&p, rect, self.save.lifetime, t); ambient::draw(&p, rect, self.save.lifetime, t);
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
        flare::draw_corona(&p, lay.hole, lay.rh, week, t);
        mass::draw(&p, lay.hole, lay.rh, self.save.lifetime, t);
        for (i, sys) in systems.iter().enumerate() { self.system(&p, &lay, lay.systems[i], sys, &chats, t, dt); }
        self.effects(&p, &lay, t);
        paint::hole_labels(&p, &lay, five, week, &self.captions);
        let peak_tip = hole_tip::peak_line(self.rate.peak_today(streak::today()), self.rate.per_min());
        ui.interact(Rect::from_center_size(lay.hole, Vec2::splat(lay.rh * 2.4)), ui.scope_id().with("game_hole_hover"), egui::Sense::hover()).on_hover_text(hole_tip::text_today(five, week, self.rate.per_min(), chats.iter().filter(|c| c.s.level == Level::You).count(), self.save.lifetime, snap.tokens_today, chats.iter().filter(|c| c.s.level == Level::Busy).count()) + &hole_tip::levels_line(chats.iter().map(|c| c.s.level)) + &hole_tip::done_line(achievements::chats_today(&self.save, streak::today())) + &hole_tip::done_pace(achievements::chats_today(&self.save, streak::today()), hole_tip::secs_into_day()) + &hole_tip::steps_line(achievements::steps_today(&self.save, streak::today())) + &hole_tip::wonders_line(systems.iter().filter(|s| self.save.wonders.contains(&s.path)).count(), systems.len()) + &hole_tip::top_chat_line(chats.iter().map(|c| (c.s.name.as_str(), c.s.tokens_today.unwrap_or(0)))) + &hole_tip::closest_wonder_line(stats::closest_wonder(snap, &self.save.wonders)) + &hole_tip::oldest_wait_line(chats.iter().filter(|c| c.s.level == Level::You).map(|c| c.s.last_ts), look::now_ms()) + &peak_tip + &hole_tip::idle_line(self.rate.idle(t)));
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
        let needs_rect = self.draw_roster_note(&p, &lay, &chats, t);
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
        let burn_rect = Rect::from_min_size(Pos2::new(lay.comms.left() - if rect.width() < 900.0 { 28.0 } else { 16.0 } - burn_w, tl.y + 46.0), Vec2::new(burn_w, 20.0));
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
        // Esc closes the stats card first, else the upgrade panel.
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) { if self.stats_open { self.stats_open = false; } else { self.panel = None; } }
        let wn = self.save.wonders.len();
        let wtxt = if wn > 0 { format!(" · {wn} wonder{} +{}%", if wn == 1 { "" } else { "s" }, wonders::bonus_pct(wn)) } else { String::new() };
        let sd = streak::shown(self.save.last_day, self.save.streak, streak::today());
        let wtxt = if sd > 0 { format!("{wtxt} · {sd}-day streak") } else { wtxt };
        self.rate.sample(t, self.save.lifetime);
        let wtxt = match self.rate.per_min() {
            Some(r) if r > 0 => { if rate::beaten(self.save.best_rate, r, self.rate.toasted) && self.loaded { self.rate.toast = Some(t); self.rate.toasted = true; } if r > self.save.best_rate { self.save.best_rate = r; self.save.best_rate_day = streak::today(); self.dirty = true; } format!("{wtxt} · +{r}/min") }
            _ => wtxt,
        };
        let mut sub = format!("{} systems · {} worlds · {} tokens fed to the hole today · lifetime {} Matter{wtxt}", systems.len(), chats.len(), fmt_tokens(snap.tokens_today), self.save.lifetime);
        let room = lay.comms.left() - 16.0 - (tl.x + 2.0);
        if sub.chars().count() as f32 * 6.8 > room {
            sub = format!("{} systems · {} worlds · {} today · lifetime {} Matter{wtxt}", systems.len(), chats.len(), fmt_tokens(snap.tokens_today), self.save.lifetime);
        }
        if sub.chars().count() as f32 * 6.8 > room {
            sub = format!("{} systems · {} worlds · {} today", systems.len(), chats.len(), fmt_tokens(snap.tokens_today));
        }
        text(&p, tl + Vec2::new(2.0, 30.0), Align2::LEFT_TOP, &sub, FontId::monospace(11.0), SUB);
        let sub_rect = Rect::from_min_size(tl + Vec2::new(2.0, 28.0), Vec2::new((sub.chars().count() as f32 * 6.8).min(room), 16.0));
        ui.interact(sub_rect, ui.scope_id().with("game_matter_hover"), egui::Sense::hover()).on_hover_text(milestones::hover(self.save.lifetime, self.rate.per_min()));
        self.draw_toasts(&p, tl, t);
        let wn_all = self.save.wonders.len();
        for (i, (r, path)) in wonders::gallery(&p, tl + Vec2::new(2.0, 82.0), lay.comms.left() - 300.0, &self.save.wonders).into_iter().enumerate() {
            ui.interact(r, ui.scope_id().with(("game_wonder_hover", i)), egui::Sense::hover()).on_hover_text(wonders::hover(path, wn_all));
        }
        { let at = tl + Vec2::new(2.0, if rect.width() < 900.0 { 101.0 } else { 106.0 }); let td = streak::today();
          let (gn, gg) = achievements::goal_progress(&self.save, td);
          let met = gn >= gg;
          if self.goal_met == Some(false) && met { self.goal_flash = t; }
          self.goal_met = Some(met);
          let age = t - self.goal_flash;
          if age < achievements::FLASH_SECS { ui.ctx().request_repaint(); }
          achievements::draw_goal(&p, at, &self.save, td, age);
          self.draw_goal_toast(&p, tl, t);
          self.draw_first_toast(&p, tl, t);
          self.draw_one_step_toast(&p, tl, t);
          self.draw_void_toast(&p, tl, t);
          let (rd, rw) = achievements::goal_rects(at);
          ui.interact(rd, ui.scope_id().with("game_goal_day"), egui::Sense::hover()).on_hover_text(achievements::goal_tip(&self.save, td, false));
          ui.interact(rw, ui.scope_id().with("game_goal_week"), egui::Sense::hover()).on_hover_text(achievements::goal_tip(&self.save, td, true)); }
        stats::draw(ui, &p, lay.comms.left() - if rect.width() < 900.0 { 28.0 } else { 16.0 },tl.y + 70.0, &mut self.stats_open, &self.save, stats::busiest(snap), stats::running_now(snap), stats::top_chat(snap), stats::closest_wonder(snap, &self.save.wonders), stats::waiting_now(snap)); // after the goal bars so the card covers them
        let comms_rows = comms(&p, lay.comms, &chats, &systems, &self.notes);
        let cards = roster(&p, &lay, &chats, &systems, t, selected, &self.finished);
        for (r, i) in &cards {
            let ch = &chats[*i];
            let proj = ch.sys.map(|k| systems[k].name.as_str());
            ui.interact(*r, ui.scope_id().with(("game_card_hover", *i)), egui::Sense::hover()).on_hover_text(comms_tip::card_tip(&ch.s.name, proj, ch.s.level, ch.s.live, if ch.s.started_at > 0.0 { look::now_ms() - ch.s.started_at } else { 0.0 }) + &comms_tip::share_line(ch.s.tokens_today, snap.tokens_today));
        }
        if snap.ready && chats.is_empty() {
            let msg = if systems.is_empty() { "No projects or chats yet" } else { "Start a chat to feed the hole" };
            text(&p, lay.hole + Vec2::new(0.0, lay.rh * 2.2), Align2::CENTER_TOP, msg, semibold(13.0), DIM);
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
            if let Some(i) = systems.iter().position(|s| !s.path.is_empty() && self.name_at.get(&s.path).is_some_and(|r| r.expand(2.0).contains(q))) { return Some(Hit::Star(i)); }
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
        // The "N need you" note jumps to the first chat waiting on you.
        if let Some(r) = needs_rect {
            let nresp = ui.interact(r.expand(3.0), ui.scope_id().with("game_needs_note"), egui::Sense::click());
            if nresp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
            let waiting: Vec<&str> = chats.iter().filter(|c| c.s.level == Level::You).map(|c| c.s.name.as_str()).collect();
            let now = look::now_ms();
            let stale = chats.iter().filter(|c| c.s.level == Level::You && comms::is_stale(c.s.last_ts, now)).count();
            let nresp = nresp.on_hover_text(pressure::waiting_list_stale(&waiting, 8, stale));
            if nresp.clicked() { if let Some(c) = chats.iter().find(|c| c.s.level == Level::You) { act = Some(GameAction::Chat(c.s.id.clone())); } }
        }
        if let (Some(i), Some(l)) = (open, &play) {
            if on_panel.is_some_and(|h| h != panel::PanelHit::Inside) { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
            if scene.clicked() {
                match on_panel {
                    Some(panel::PanelHit::Close) => self.panel = None,
                    Some(panel::PanelHit::Board) if systems[i].board.is_some() => act = Some(GameAction::Board(systems[i].path.clone())),
                    Some(panel::PanelHit::Buy(k)) => {
                        let first = upgrades::is_first_buy(&self.save, &systems[i].path, k);
                        if panel::buy(&mut self.save, &systems[i].path, k) { self.dirty = true; if first { self.first_toast = Some((wonders::short_name(&systems[i].path, 22), t)); } }
                    }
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
                    let ctx = pressure::context_line(s.context_pct);
                    let mut when = vec![];
                    if s.last_ts > 0.0 { when.push(format!("active {}", look::ago(s.last_ts))); }
                    if let Some(tk) = s.tokens_today.filter(|&n| n > 0) { when.push(format!("{} tokens today", look::fmt_tokens(tk))); }
                    let mut v = vec![(s.name.clone(), bold(12.5), Color32::WHITE), (proj, semibold(10.5), ch.sys.map_or(DIM, |k| systems[k].color)),
                        (tool, FontId::monospace(10.5), tool_col(s.last_activity.as_deref()).lerp_to_gamma(Color32::WHITE, 0.3)), (ctx, FontId::monospace(10.5), SUB)];
                    if !when.is_empty() { v.push((when.join(" · "), FontId::monospace(10.5), SUB)); }
                    v.push(("click: open the chat".into(), FontId::proportional(10.0), DIMV));
                    v
                }
                Hit::Star(i) => {
                    let s = &systems[*i];
                    let n = s.chats.len();
                    let board = s.board.map_or("no board yet".to_string(), |b| format!("board {}/{} done", b.done(), b.steps.len()));
                    let mut v = vec![(s.name.clone(), bold(12.5), Color32::WHITE), (format!("{n} chat{} · {board}", if n == 1 { "" } else { "s" }), FontId::monospace(10.5), alpha(s.color, 0.95))];
                    let counts = comms_tip::level_counts(s.chats.iter().map(|&c| chats[c].s.level));
                    if !counts.is_empty() { v.push((counts, FontId::monospace(10.5), SUB)); }
                    let top = hole_tip::top_chat_line(s.chats.iter().map(|&c| (chats[c].s.name.as_str(), chats[c].s.tokens_today.unwrap_or(0))));
                    if !top.is_empty() { v.push((top.trim_start().to_string(), FontId::monospace(10.5), SUB)); }
                    let wl = stats::steps_to_wonder(s.board, self.save.wonders.contains(&s.path));
                    if !wl.is_empty() { v.push((wl, FontId::monospace(10.5), SUB)); }
                    v.extend([(upgrades::levels_line(&self.save, &s.path), FontId::monospace(10.5), SUB),
                        (format!("{} Matter invested here", fmt_tokens(upgrades::invested(&self.save, &s.path))), FontId::monospace(10.5), SUB),
                        ("click: upgrades and its Dev board".into(), FontId::proportional(10.0), DIMV)]);
                    v
                }
            };
            tooltip(&ui.painter_at(rect), q, rect, &lines);
        } else if let Some((q, first)) = scene.hover_pos().and_then(|q| paint::more_card(&lay, chats.len()).filter(|(r, _)| r.contains(q)).map(|(_, f)| (q, f))).filter(|_| on_panel.is_none()) {
            let hidden = &chats[first..];
            let mut lines: Vec<(String, FontId, Color32)> = vec![(format!("{} more chats", hidden.len()), bold(12.5), Color32::WHITE)];
            if let Some(sum) = hidden_summary(hidden.iter().map(|c| c.s)) { lines.push((sum, FontId::proportional(10.5), SUB)); }
            for ch in hidden.iter().take(8) { lines.push((ch.s.name.clone(), FontId::monospace(10.5), ch.sys.map_or(DIM, |k| systems[k].color))); }
            if hidden.len() > 8 { lines.push((format!("and {} more", hidden.len() - 8), FontId::proportional(10.0), DIMV)); }
            tooltip(&ui.painter_at(rect), q, rect, &lines);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            // Click opens the first hidden chat that needs you, else the first hidden chat.
            if scene.clicked() { if let Some(c) = hidden.iter().find(|c| c.s.level == Level::You).or(hidden.first()) { act = Some(GameAction::Chat(c.s.id.clone())); } }
        } else if let Some(q) = scene.hover_pos().filter(|q| on_panel.is_none() && lay.comms.contains(*q)) {
            let mut tip = comms_rows.iter().find(|r| r.0.contains(q)).and_then(|(_, full, shown, col, _)| comms_tip::lines(full, shown, *col)).unwrap_or_default();
            if let Some(id) = comms_rows.iter().find(|r| r.0.contains(q)).and_then(|r| r.4.as_ref()) {
                if let Some(c) = chats.iter().find(|c| c.s.id == *id && c.s.level == Level::You && c.s.last_ts > 0.0) {
                    tip.push((comms_tip::waited(look::now_ms() - c.s.last_ts), FontId::monospace(11.0), ASK));
                }
            }
            if tip.is_empty() && q.y < lay.comms.top() + 36.0 {
                let counts = comms_tip::level_counts(chats.iter().map(|c| c.s.level));
                if !counts.is_empty() { tip.push((counts, FontId::monospace(11.0), Color32::WHITE)); }
                if let Some(o) = comms_tip::oldest_waiter(chats.iter().map(|c| (c.s.name.as_str(), c.s.level, c.s.last_ts)), look::now_ms()) { tip.push((o, FontId::monospace(11.0), ASK)); }
            }
            if !tip.is_empty() { tooltip(&ui.painter_at(rect), q, rect, &tip); }
            if let Some(id) = comms_rows.iter().find(|r| r.0.contains(q)).and_then(|r| r.4.as_ref()) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if scene.clicked() { act = Some(GameAction::Chat(id.clone())); }
            }
        }
        act
    }

    /// 0 -> 1 over ~1.2 s after a chat first showed up (its planet fades in); 1 for chats that were already there.
    fn appear(&self, sid: &str, t: f32) -> f32 {
        self.born.get(sid).map_or(1.0, |b| { let u = ((t - b) / 1.2).clamp(0.0, 1.0); u * u * (3.0 - 2.0 * u) })
    }

}

#[cfg(test)]
mod tests;
