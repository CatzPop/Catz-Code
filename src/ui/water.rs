//! Water Mode (Settings > General): a "Water" tab beside Code and Console that shows how much water a chat's tokens took,
//! as a tank that fills. The water is an ESTIMATE from public figures (below); Anthropic publishes none for Claude.
//! The math is in liters (the sources' unit); it is shown in US gallons / fluid ounces (`fmt_volume`).
//! Tokens come from the dashboard's own history (`history.rs`: per chat and per hour), handed in by the app each frame.
use super::*;
use crate::usage::Window;
use eframe::egui::{pos2, Mesh, Pos2, Rect, Shape, StrokeKind};

// ---------- The estimate: tokens -> watt-hours -> liters. Every number lives here. ----------
// Energy per token, by kind (Wh). Anchors:
// - Output: Epoch AI (2025): a typical GPT-4o query is ~0.3 Wh for ~500 output tokens = 0.0006 Wh per output token; Google
//   measured 0.24 Wh per median Gemini prompt (arXiv 2508.15734). Claude Opus/Sonnet are assumed bigger than GPT-4o, so 0.001.
// - Input: Epoch AI: 10k input tokens raise a query from 0.3 to ~2.5 Wh = ~0.0002 Wh per input token (at 100k it is ~40 Wh,
//   ~0.0004 per token: long contexts cost more per token). Cache writes are input tokens that are also stored, so the same.
// - Cache reads skip most of that work. No public energy figure exists: a tenth of input, the ratio Anthropic bills them at.
//   The least certain number here, and in Claude Code usually the biggest share; the low end of the range leaves them out.
pub const WH_OUTPUT: f64 = 0.001;
pub const WH_INPUT: f64 = 0.0002;
pub const WH_CACHE_WRITE: f64 = 0.0002;
pub const WH_CACHE_READ: f64 = 0.00002;
/// How far off the energy could be, both ways (model size, hardware, batching): x0.5 .. x3.
pub const WH_SPREAD: (f64, f64) = (0.5, 3.0);
// Water per kWh (L/kWh), from Li et al., "Making AI Less Thirsty" (arXiv 2304.03271v5), U.S. averages:
// - on-site: data-center cooling water consumed, 0.55 L/kWh (Google's own fleet: 1.15, the figure behind its 0.26 mL/prompt);
// - off-site: water consumed by power plants to make the electricity, 3.14 L/kWh.
pub const L_PER_KWH_ONSITE: f64 = 0.55;
pub const L_PER_KWH_OFFSITE: f64 = 3.14;
/// Low = on-site cooling only (what Google counts); high = Google's on-site WUE plus power plants.
pub const L_PER_KWH_LOW: f64 = L_PER_KWH_ONSITE;
pub const L_PER_KWH_HIGH: f64 = 1.15 + L_PER_KWH_OFFSITE;
/// The Settings slider multiplies the estimate for fun; 1 = the estimate itself.
pub const EXAGGERATION: std::ops::RangeInclusive<f64> = 1.0..=1e9;

/// Energy (Wh, and the part of it from cache reads) and water (liters: low, best, high) for some tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Est { pub wh: f64, pub wh_cache_read: f64, pub low: f64, pub best: f64, pub high: f64 }
pub fn estimate(w: &Window) -> Est {
    let wh_cache_read = w.cache_read as f64 * WH_CACHE_READ;
    let wh = w.output as f64 * WH_OUTPUT + w.input as f64 * WH_INPUT + w.cache_write as f64 * WH_CACHE_WRITE + wh_cache_read;
    let kwh = wh / 1000.0;
    // low: cache reads left out (their weight has no public source), half the rest, cooling water only
    Est { wh, wh_cache_read, low: (wh - wh_cache_read) / 1000.0 * WH_SPREAD.0 * L_PER_KWH_LOW, best: kwh * (L_PER_KWH_ONSITE + L_PER_KWH_OFFSITE), high: kwh * WH_SPREAD.1 * L_PER_KWH_HIGH }
}
impl Est { fn scaled(self, k: f64) -> Est { Est { low: self.low * k, best: self.best * k, high: self.high * k, ..self } } }

/// Containers, smallest first: (one, many, liters). A total is told in the biggest one it reaches; the tank is the first one
/// it hasn't filled. Add more anywhere; keep them sorted by liters.
pub const TIERS: &[(&str, &str, f64)] = &[
    ("teaspoon", "teaspoons", 0.005),
    ("shot glass", "shot glasses", 0.044),
    ("water bottle", "water bottles", 0.5),
    ("bucket", "buckets", 10.0),
    ("bathtub", "bathtubs", 150.0),
    ("hot tub", "hot tubs", 1_500.0),
    ("fire truck", "fire trucks", 11_000.0),
    ("backyard pool", "backyard pools", 60_000.0),
    ("Olympic pool", "Olympic pools", 2.5e6),
    ("minute of Niagara Falls", "minutes of Niagara Falls", 1.7e8),
    ("city reservoir", "city reservoirs", 1e10),
    ("Loch Ness", "Loch Nesses", 7.4e12),
    ("Lake Michigan (concerning)", "Lake Michigans (concerning)", 4.9e15),
    ("Pacific Ocean (please stop)", "Pacific Oceans (please stop)", 7.1e20),
];

/// "1.5", "42", "12,345", "3.2 million".
fn fmt_num(n: f64) -> String {
    for (v, s) in [(1e18, "quintillion"), (1e15, "quadrillion"), (1e12, "trillion"), (1e9, "billion"), (1e6, "million")] { if n >= v { return format!("{:.1} {s}", n / v); } }
    if n >= 1000.0 { format!("{:.0}", n).as_bytes().rchunks(3).rev().map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(",") }
    else if n >= 10.0 { format!("{n:.0}") } else { format!("{n:.1}").trim_end_matches(".0").to_string() }
}
pub const LITERS_PER_GALLON: f64 = 3.785411784; // US gallon
pub const ML_PER_FL_OZ: f64 = 29.5735295625; // US fluid ounce
/// Shown in US units (the math stays in liters): "0.3 fl oz", "8.5 fl oz", "0.13 gal", "540 gal", "1.5 million gal".
pub fn fmt_volume(l: f64) -> String {
    let gal = l / LITERS_PER_GALLON;
    if gal >= 1.0 { format!("{} gal", fmt_num(gal)) }
    else if gal >= 0.1 { format!("{gal:.2} gal") }
    else { let oz = l * 1000.0 / ML_PER_FL_OZ; if oz < 10.0 { format!("{} fl oz", fmt_num(oz)) } else { format!("{oz:.0} fl oz") } }
}

/// "3 water bottles", "1 hot tub", "a few drops".
pub fn comparison(l: f64) -> String {
    match TIERS.iter().rposition(|t| l >= t.2) {
        None => "a few drops".into(),
        Some(i) => { let (one, many, cap) = TIERS[i]; let n = l / cap; if n < 1.05 { format!("1 {one}") } else { format!("{} {many}", fmt_num(n)) } }
    }
}
/// The tank for `l` liters: the first container it hasn't filled (the biggest one past the end).
pub fn tank(l: f64) -> usize { TIERS.iter().position(|t| l < t.2).unwrap_or(TIERS.len() - 1) }

// ---------- The tab ----------
/// What the Water tab draws from: set by the app each frame (`Ui::draw`), plus each chat's tank (memory only).
#[derive(Clone, Debug, Default)]
pub struct WaterUi {
    /// Token totals per chat (`Backend::history_sessions`) and of every chat in the history (`TokenHistory::months12`).
    pub chats: Arc<HashMap<String, Window>>,
    pub all: Option<Window>,
    pub since: Option<f64>,
    /// The Settings slider (1 = the estimate).
    pub scale: f64,
    /// "All projects": the tank holds every chat's water (`all`) and pours while any chat works (memory only).
    pub total: bool,
    tanks: HashMap<String, Tank>,
}
/// The all-projects tank's key in `tanks` (no session id is empty).
const ALL_KEY: &str = "";
#[derive(Clone, Debug, Default)]
struct Tank {
    /// "Reset tank": the chat's totals at that moment (the tank counts from there).
    base: Option<Window>,
    /// Liters last frame (a rise = a glug), and when the last glug / overflow started.
    last: Option<f64>,
    /// Liters the tank shows: rises to `last` over a few seconds (the pipe pours it in) instead of jumping.
    shown: Option<f64>,
    glug_t: Option<f64>,
    tier: Option<usize>,
    spill_t: Option<f64>,
}

fn minus(a: &Window, b: &Window) -> Window { Window { input: a.input.saturating_sub(b.input), output: a.output.saturating_sub(b.output), cache_read: a.cache_read.saturating_sub(b.cache_read), cache_write: a.cache_write.saturating_sub(b.cache_write), requests: a.requests.saturating_sub(b.requests) } }

const WATER_TOP: Color32 = Color32::from_rgba_premultiplied(64, 150, 230, 220);
const WATER_DEEP: Color32 = Color32::from_rgba_premultiplied(14, 52, 128, 235);
const BLUE: Color32 = Color32::from_rgb(110, 185, 255);
const SPILL_S: f64 = 1.3;

/// The Water tab (`home_inspector` body, `Tab::Water`): one chat's tank, or every project's ("All projects", or no chat picked).
/// `chat` = the chat and whether it is running a turn; `any_working` = some chat in any project is: the pipe pours.
pub fn show(ui: &mut egui::Ui, w: &mut WaterUi, chat: Option<(&str, bool)>, any_working: bool) {
    // This chat / All projects (a project or area has no chat: always all).
    if std::env::var_os("CATZ_WATER_TOTAL").is_some() { w.total = true; } // shots: the all-projects tank
    if chat.is_some() {
        ui.horizontal(|ui| {
            if chip(ui, "This chat", !w.total, None).on_hover_text("The tank holds this chat's water").clicked() { w.total = false; }
            if chip(ui, "All projects", w.total, None).on_hover_text("The tank holds every chat's water and pours while any chat works").clicked() { w.total = true; }
        });
        ui.add_space(8.0);
    }
    let total_view = w.total || chat.is_none();
    let (id, working) = if total_view { (ALL_KEY, any_working) } else { chat.unwrap() };
    let working = working || std::env::var_os("CATZ_WATER_POUR").is_some(); // shots: the pipe pouring
    let t = ui.input(|i| i.time);
    let area = ui.available_rect_before_wrap();
    // Frames only while someone can see it: an unfocused or minimized window, or a tab scrolled away, gets none.
    let live = ui.input(|i| i.viewport().focused != Some(false) && i.viewport().minimized != Some(true)) && ui.is_rect_visible(area);
    if live { crate::look::anim_repaint(ui.ctx()); }
    let scale = if w.scale.is_finite() && w.scale >= 1.0 { w.scale } else { 1.0 };
    let demo_spill = std::env::var_os("CATZ_WATER_SPILL").is_some(); // shots: the overflow, replaying
    let total = if total_view { w.all.clone() } else { w.chats.get(id).cloned() };
    let tk = w.tanks.entry(id.to_string()).or_default();
    let tokens = total.as_ref().map(|c| tk.base.as_ref().map_or_else(|| c.clone(), |b| minus(c, b)));
    let est = tokens.as_ref().map(|x| estimate(x).scaled(scale));
    let liters = est.map_or(0.0, |e| e.best);
    if tk.last.is_some_and(|p| liters > p) { tk.glug_t = Some(t); }
    tk.last = Some(liters);
    // The level the tank shows eases up to the real total (~3 s), so new water visibly pours in; a drop (reset) is immediate.
    let dt = ui.input(|i| i.stable_dt).min(0.5) as f64;
    let shown = match tk.shown { Some(s) if s < liters => s + (liters - s) * (1.0 - (-dt * 1.2).exp()), _ => liters };
    tk.shown = Some(shown);
    let catching_up = liters > 0.0 && (liters - shown) / liters > 0.002;
    let tier = tank(shown);
    if tk.tier.is_some_and(|p| tier > p) { tk.spill_t = Some(t); }
    tk.tier = Some(tier);
    if demo_spill && tk.spill_t.is_none_or(|s| t - s >= SPILL_S) { tk.spill_t = Some(t - 0.5); tk.glug_t = Some(t - 0.3); }
    let (glug, spill) = (tk.glug_t.map(|g| t - g).filter(|a| *a < 2.5), tk.spill_t.map(|s| t - s).filter(|a| *a < SPILL_S));
    // How hard the pipe pours (0 = off): a steady stream while the chat works, a gush when new tokens were just counted.
    let flow = [if working { 0.55 } else { 0.0 }, glug.map_or(0.0, |a| 1.0 - a / 2.5), if catching_up { 0.8 } else { 0.0 }].into_iter().fold(0.0_f64, f64::max) as f32;
    let mut reset = false;

    // Tank beside the numbers in a wide pane, above them in a narrow one.
    let wide = area.width() > 560.0;
    let tank_h = if wide { (area.height() - 80.0).clamp(260.0, 560.0) } else { 270.0 }; // caption + pipe + tank; room below for "How is this estimated?" and the footer
    let (one, _, cap) = TIERS[tier];
    let fill = (shown / cap).clamp(0.0, 1.0) as f32;
    let draw_tank = |ui: &mut egui::Ui, width: f32| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(width, tank_h), Sense::hover());
        let p = ui.painter();
        p.text(pos2(r.center().x, r.top()), egui::Align2::CENTER_TOP, format!("Current tank: {one} · {:.0}% full", fill * 100.0), semibold(12.5), *DIM);
        // Under the caption: the pipe (PIPE_ROOM), then the tank.
        let top = r.top() + 22.0 + PIPE_ROOM;
        let tr = Rect::from_min_max(pos2(r.center().x - width.min(340.0) / 2.0, top), pos2(r.center().x + width.min(340.0) / 2.0, r.bottom() - 4.0));
        paint_pipe(p, r, tr, fill, flow, t as f32); // first: the water in the tank covers the stream's end
        paint_tank(p, tr, fill, t as f32, glug.map(|a| a as f32), flow);
        if let Some(a) = spill { paint_spill(p, ui.clip_rect(), tr, a as f32, one); }
    };
    let text = |ui: &mut egui::Ui, reset: &mut bool| {
        ui.vertical(|ui| {
            let since = w.since.map(|s| format!(" SINCE {}", crate::history::fmt_day(s, crate::history::local_offset_ms()).to_uppercase())).unwrap_or_default();
            ui.label(RichText::new(if total_view { format!("ALL PROJECTS{since}") } else { "THIS CHAT".into() }).font(semibold(11.5)).color(DIM));
            match (est, tokens.as_ref()) {
                (Some(e), Some(x)) => {
                    ui.label(RichText::new(fmt_volume(e.best)).font(bold(30.0)).color(TEXT));
                    ui.label(RichText::new(format!("≈ {}", comparison(e.best))).font(semibold(16.0)).color(BLUE));
                    ui.label(RichText::new(format!("likely {} to {} · {} of electricity", fmt_volume(e.low), fmt_volume(e.high), fmt_wh(e.wh))).size(12.0).color(DIM));
                    ui.label(RichText::new(format!("{} out · {} in · {} cache written · {} cache read", fmt_num(x.output as f64), fmt_num(x.input as f64), fmt_num(x.cache_write as f64), fmt_num(x.cache_read as f64))).size(11.5).color(DIM2));
                    if e.wh > 0.0 { ui.label(RichText::new(format!("{:.0}% of the energy is cache reads, the least certain part", e.wh_cache_read / e.wh * 100.0)).size(11.5).color(DIM2)); }
                }
                _ if total_view => { ui.label(RichText::new(if w.all.is_none() { "Reading the token history…" } else { "No tokens counted yet (they are counted within 30 s of a reply)." }).size(12.5).color(DIM)); }
                _ => { ui.label(RichText::new("No tokens counted for this chat yet (they are counted within 30 s of a reply).").size(12.5).color(DIM)); }
            }
            if total_view && any_working { ui.label(RichText::new("A chat is working: its water pours in.").size(11.5).color(BLUE)); }
            let what = if total_view { "every chat's" } else { "this chat's" };
            if button(ui, "Reset tank", Btn::Ghost, true).on_hover_text(format!("Count {what} water from now on")).clicked() { *reset = true; }
            // The other figure, small: every project's under a chat's tank, this chat's under every project's.
            let other = if total_view { chat.map(|(c, _)| ("THIS CHAT".to_string(), w.chats.get(c))) } else { Some((format!("ALL PROJECTS{since}"), w.all.as_ref())) };
            if let Some((label, x)) = other {
                ui.add_space(12.0);
                ui.label(RichText::new(label).font(semibold(11.5)).color(DIM));
                match x.map(|a| estimate(a).scaled(scale)) {
                    Some(e) => {
                        let (lo, b, hi) = (e.low, e.best, e.high);
                        ui.label(RichText::new(format!("{} ≈ {}", fmt_volume(b), comparison(b))).font(semibold(16.0)).color(TEXT));
                        ui.label(RichText::new(format!("likely {} to {} · {} of electricity", fmt_volume(lo), fmt_volume(hi), fmt_wh(e.wh))).size(12.0).color(DIM));
                    }
                    None if total_view => { ui.label(RichText::new("No tokens counted for this chat yet.").size(12.5).color(DIM)); }
                    None => { ui.label(RichText::new("Reading the token history…").size(12.5).color(DIM)); }
                }
            }
            if scale != 1.0 { ui.add_space(6.0); ui.label(RichText::new(format!("Exaggerated ×{} (Settings): not the estimate.", fmt_num(scale))).size(12.0).color(YOU)); }
            if glug.is_some_and(|a| a < 1.2) { ui.label(RichText::new("*glug*").font(semibold(14.0)).color(BLUE)); }
        });
    };
    egui::ScrollArea::vertical().id_salt(("water_tab", id)).auto_shrink([false, false]).show(ui, |ui| {
        if wide { ui.horizontal_top(|ui| { draw_tank(ui, (area.width() * 0.45).min(380.0)); ui.add_space(18.0); text(ui, &mut reset); }); }
        else { draw_tank(ui, area.width()); ui.add_space(10.0); text(ui, &mut reset); }
        ui.add_space(10.0);
        egui::CollapsingHeader::new(RichText::new("How is this estimated?").size(12.5).color(DIM)).id_salt("water_how").show(ui, |ui| {
            for l in HOW { ui.label(RichText::new(*l).size(11.5).color(DIM)); }
        });
        ui.label(RichText::new("An estimate, not a measurement: Anthropic publishes no water figures for Claude. Please hydrate.").size(11.0).color(DIM2));
    });
    if reset { let tk = w.tanks.entry(id.to_string()).or_default(); tk.base = total; tk.tier = Some(0); tk.spill_t = None; tk.last = Some(0.0); }
}

const HOW: &[&str] = &[
    "Tokens → energy: an output token ≈ 0.001 Wh, an input or cache-write token ≈ 0.0002 Wh, a cache read ≈ 0.00002 Wh. From Epoch AI (2025): a GPT-4o reply ≈ 0.3 Wh for 500 output tokens, and 10k input tokens raise it to ≈ 2.5 Wh (at 100k ≈ 40 Wh, so long contexts cost more per token than this assumes); Claude's big models are assumed larger than GPT-4o.",
    "Cache reads have no public energy figure: they are counted at a tenth of an input token, the ratio Anthropic bills them at. In Claude Code they are usually the biggest share, so the low end leaves them out.",
    "Energy → water: 0.15 gal per kWh of cooling water at the data center plus 0.83 gal per kWh consumed by power plants to make the electricity (U.S. averages, Li et al., \"Making AI Less Thirsty\": 0.55 and 3.14 L/kWh).",
    "Range: low = cache reads left out, half the rest, cooling water only (what Google's \"five drops\" per Gemini prompt counts); high = 3× the energy at Google's 0.30 gal/kWh cooling plus power plants.",
    "Not counted: training the model and making the hardware. Only water consumed counts, not water drawn and returned to rivers. Real data centers vary by place and season.",
];

fn fmt_wh(wh: f64) -> String { if wh >= 1000.0 { format!("{} kWh", fmt_num(wh / 1000.0)) } else { format!("{} Wh", fmt_num(wh)) } }

/// Height above the tank for the pipe.
const PIPE_ROOM: f32 = 58.0;
const METAL: Color32 = Color32::from_rgb(104, 114, 130);
const METAL_DARK: Color32 = Color32::from_rgb(58, 64, 76);

/// The supply pipe over the tank: it comes in from the left, turns down over the middle and ends in a spout; a valve wheel on it
/// turns while it pours. `flow` > 0: a stream falls from the spout into the water (wobbling, with drops running down it).
/// `area` = the tank's whole box (caption, pipe, tank), `tank` = the glass.
fn paint_pipe(p: &egui::Painter, area: Rect, tank: Rect, fill: f32, flow: f32, t: f32) {
    let (cx, th) = (tank.center().x, 12.0_f32);
    let py = tank.top() - 26.0; // the horizontal run's centre line (the valve wheel above it stays clear of the caption)
    let spout = tank.top() - 6.0;
    let pipe = |r: Rect| { p.rect_filled(r, 3.0, METAL); p.rect_stroke(r, 3.0, Stroke::new(1.0, METAL_DARK), StrokeKind::Inside); };
    pipe(Rect::from_min_max(pos2(area.left(), py - th / 2.0), pos2(cx + th / 2.0, py + th / 2.0)));
    pipe(Rect::from_min_max(pos2(cx - th / 2.0, py - th / 2.0), pos2(cx + th / 2.0, spout)));
    p.line_segment([pos2(area.left() + 2.0, py - th / 2.0 + 3.0), pos2(cx - 2.0, py - th / 2.0 + 3.0)], Stroke::new(1.5, white(0.22))); // shine
    pipe(Rect::from_center_size(pos2(cx, spout - 2.0), Vec2::new(th + 10.0, 7.0))); // spout lip
    pipe(Rect::from_center_size(pos2(area.left() + 14.0, py), Vec2::new(8.0, th + 8.0))); // a joint where it comes in
    // Valve wheel on the run: spins with the flow.
    let vc = pos2((area.left() + cx) / 2.0, py - th / 2.0 - 7.0);
    p.line_segment([vc, pos2(vc.x, py)], Stroke::new(3.0, METAL));
    p.circle_stroke(vc, 7.0, Stroke::new(2.5, Color32::from_rgb(200, 70, 70)));
    let a = t * 4.0 * flow;
    for k in 0..3 { let ang = a + k as f32 * std::f32::consts::PI / 3.0; let d = Vec2::new(ang.cos(), ang.sin()) * 7.0; p.line_segment([vc - d, vc + d], Stroke::new(1.5, Color32::from_rgb(200, 70, 70))); }
    if flow <= 0.01 { return; }
    // The stream: from the spout to just under the water's surface (the water, painted next, hides its end).
    let inner = tank.shrink(3.0);
    let level = inner.bottom() - inner.height() * fill.max(0.012) + 8.0;
    let (y0, len) = (spout + 2.0, (level - spout - 2.0).max(4.0));
    let sw = 2.5 + 4.5 * flow;
    let col = alpha(WATER_TOP, 0.55 + 0.4 * flow);
    let pts: Vec<Pos2> = (0..=24).map(|i| { let y = y0 + len * i as f32 / 24.0; pos2(cx + (y * 0.12 - t * 18.0).sin() * 0.9 * flow * (i as f32 / 24.0), y) }).collect();
    p.add(Shape::line(pts, Stroke::new(sw, col)));
    p.line_segment([pos2(cx - sw * 0.2, y0), pos2(cx - sw * 0.2, y0 + len)], Stroke::new(1.0, white(0.25 * flow))); // highlight
    for k in 0..5 { let f = (t * 1.7 + k as f32 / 5.0).fract(); p.circle_filled(pos2(cx, y0 + len * f), sw * 0.42, white(0.35 * flow)); }
    // Splash: drops hopping out where it lands.
    let land = level - 8.0;
    for k in 0..6 {
        let ph = (t * 2.3 + k as f32 / 6.0).fract();
        let side = if k % 2 == 0 { 1.0 } else { -1.0 };
        let x = cx + side * (4.0 + 10.0 * ph) * (0.6 + 0.4 * flow);
        let y = land - (ph * std::f32::consts::PI).sin() * (6.0 + 8.0 * flow);
        p.circle_filled(pos2(x, y), 1.6, alpha(WATER_TOP, (1.0 - ph) * flow));
    }
}

/// The glass, the water (waves + slosh + a ripple `glug` seconds after new tokens + rings where the pipe's stream lands), bubbles.
/// All closed-form on the clock: no state.
fn paint_tank(p: &egui::Painter, r: Rect, fill: f32, t: f32, glug: Option<f32>, flow: f32) {
    let glass = Stroke::new(2.0, white(0.28));
    let round = CornerRadius { nw: 4, ne: 4, sw: 22, se: 22 };
    p.rect_filled(r, round, white(0.025));
    let inner = r.shrink(3.0);
    let level = inner.bottom() - inner.height() * fill.max(0.012);
    let surf = |x: f32| -> f32 {
        let u = (x - inner.left()) / inner.width();
        let mut y = level + 3.0 * (u * 9.0 + t * 2.2).sin() + 1.8 * (u * 17.0 - t * 3.1).sin() + 6.0 * (t * 0.9).sin() * (u - 0.5) * 2.0;
        if let Some(a) = glug { let d = (u - 0.5).abs(); y += 12.0 * (-a * 1.8).exp() * (d * 28.0 - a * 11.0).cos() * (-d * 2.5).exp(); }
        if flow > 0.01 { let d = (u - 0.5).abs(); y += flow * 2.8 * (d * 60.0 - t * 14.0).sin() * (-d * 9.0).exp(); }
        y.clamp(inner.top(), inner.bottom())
    };
    let clip = p.with_clip_rect(inner.intersect(p.clip_rect()));
    // The glass's rounded bottom corners: the water's floor rises there, so it never pokes out past the glass.
    let rr = 19.0_f32;
    let floor = |x: f32| -> f32 { let d = (rr - (x - inner.left()).min(inner.right() - x)).max(0.0); inner.bottom() - (rr - (rr * rr - d * d).max(0.0).sqrt()) };
    let n = 72;
    let mut m = Mesh::default();
    let mut top: Vec<Pos2> = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let x = inner.left() + inner.width() * i as f32 / n as f32;
        let fl = floor(x);
        let y = surf(x).min(fl);
        top.push(pos2(x, y));
        m.colored_vertex(pos2(x, y), WATER_TOP);
        m.colored_vertex(pos2(x, fl), WATER_DEEP);
        if i > 0 { let k = (i as u32) * 2; m.add_triangle(k - 2, k - 1, k); m.add_triangle(k - 1, k + 1, k); }
    }
    clip.add(Shape::mesh(m));
    clip.add(Shape::line(top, Stroke::new(1.5, white(0.55))));
    // Bubbles rise from the bottom to the surface, each on its own speed and wobble.
    let depth = inner.bottom() - level;
    if depth > 14.0 {
        for k in 0..22u32 {
            let hsh = |s: u32| ((k.wrapping_mul(2654435761).wrapping_add(s.wrapping_mul(40503))) % 1000) as f32 / 1000.0;
            let (xf, speed, rad) = (0.06 + 0.88 * hsh(1), 18.0 + 46.0 * hsh(2), 1.5 + 3.5 * hsh(3));
            let y = inner.bottom() - ((t * speed + hsh(4) * 997.0) % depth);
            let x = inner.left() + inner.width() * xf + 3.0 * (t * 2.0 + k as f32).sin();
            if y > surf(x) + rad { clip.circle_stroke(pos2(x, y), rad, Stroke::new(1.0, white(0.4))); }
        }
    }
    // Glass on top: outline, a highlight down the left, level marks on the right.
    p.rect_stroke(r, round, glass, StrokeKind::Inside);
    p.rect_filled(Rect::from_min_size(r.left_top() + Vec2::new(12.0, 16.0), Vec2::new(6.0, r.height() * 0.6)), 3.0, white(0.07));
    for q in [0.25, 0.5, 0.75] { let y = inner.bottom() - inner.height() * q; p.line_segment([pos2(r.right() - 18.0, y), pos2(r.right() - 4.0, y)], Stroke::new(1.0, white(0.25))); }
}

/// The tank just overflowed: water pours over its lip and down both sides of the pane for `SPILL_S`, then fades; it now sits in `next`.
fn paint_spill(p: &egui::Painter, pane: Rect, tank: Rect, a: f32, next: &str) {
    let fade = (1.0 - ((a - 0.8) / 0.5).max(0.0)).clamp(0.0, 1.0);
    let fall = (a / 0.6).min(1.0);
    let col = |x: f32| alpha(WATER_TOP, 0.75 * fade * x);
    p.rect_filled(Rect::from_min_max(pos2(tank.left() - 6.0, tank.top() - 8.0), pos2(tank.right() + 6.0, tank.top() + 6.0)), 6.0, col(1.0));
    for x in [tank.left() - 6.0, tank.right() - 4.0] { p.rect_filled(Rect::from_min_max(pos2(x, tank.top()), pos2(x + 10.0, tank.top() + (pane.bottom() - tank.top()) * fall)), 4.0, col(0.9)); }
    for x in [pane.left(), pane.right() - 18.0] { p.rect_filled(Rect::from_min_max(pos2(x, pane.top()), pos2(x + 18.0, pane.top() + pane.height() * fall)), 0.0, col(0.8)); }
    p.text(tank.center(), egui::Align2::CENTER_BOTTOM, "OVERFLOW!", bold(24.0), alpha(Color32::WHITE, fade));
    p.text(tank.center() + Vec2::new(0.0, 6.0), egui::Align2::CENTER_TOP, format!("Upgraded to: {next}"), semibold(14.0), alpha(Color32::WHITE, fade));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn estimate_and_comparisons() {
        assert!(TIERS.windows(2).all(|w| w[0].2 < w[1].2));
        // A typical chatbot reply (1k in, 500 out) = 0.7 Wh; its cooling water alone (low end, x0.5 energy) is the order of Google's 0.26 mL.
        let e = estimate(&Window { input: 1000, output: 500, ..Default::default() });
        assert!((e.wh - 0.7).abs() < 1e-9);
        assert!((e.best - 0.7 / 1000.0 * 3.69).abs() < 1e-12);
        assert!(e.low < e.best && e.best < e.high);
        assert!((0.0001..0.001).contains(&e.low), "{}", e.low);
        // cache reads count in best/high but not in low
        let c = estimate(&Window { cache_read: 1_000_000, ..Default::default() });
        assert_eq!((c.wh, c.wh_cache_read, c.low), (20.0, 20.0, 0.0));
        assert!(c.best > 0.0);
        assert_eq!(comparison(0.001), "a few drops");
        assert_eq!(comparison(1.5), "3 water bottles");
        assert_eq!(comparison(150.0), "1 bathtub");
        assert_eq!(comparison(1550.0), "1 hot tub");
        assert_eq!(comparison(1600.0), "1.1 hot tubs");
        assert_eq!(comparison(5e6), "2 Olympic pools");
        assert_eq!(tank(0.0), 0);
        assert_eq!(tank(0.5), 3);
        assert_eq!(tank(1e30), TIERS.len() - 1);
        assert_eq!(fmt_num(12345.0), "12,345");
        assert_eq!(fmt_volume(0.25), "8.5 fl oz");
        assert_eq!(fmt_volume(0.0026), "0.1 fl oz");
        assert_eq!(fmt_volume(0.5), "0.13 gal");
        assert_eq!(fmt_volume(3.2), "0.85 gal");
        assert_eq!(fmt_volume(37.85411784), "10 gal");
        assert_eq!(fmt_volume(3785.411784), "1,000 gal");
    }
}
