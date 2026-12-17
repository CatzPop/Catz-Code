//! Water Mode (Settings > General): a joke reskin. The home view becomes a tank that fills with "water" as tokens are used.
//! Satire of the "AI drinks all the water" talk: every number here is made up. Tokens come from `Snapshot.history` (`history.rs`).
use super::*;
use crate::usage::Window;
use eframe::egui::{pos2, Mesh, Pos2, Rect, Shape, StrokeKind};

/// MADE-UP MEME NUMBER: liters of "water" per 1,000 tokens. Not science, not an estimate, not anything. The default for the
/// "Absurdity level" slider in Settings (saved as `waterLitersPer1k`).
pub const LITERS_PER_1K_TOKENS: f64 = 50.0;
/// What the Absurdity slider allows (logarithmic): from a sip to "the Pacific by Friday".
pub const ABSURDITY: std::ops::RangeInclusive<f64> = 0.01..=1e9;

/// Containers, smallest first: (one, many, liters). The running total is told in the biggest one it reaches, and the tank is
/// the first one it hasn't filled yet. Add more anywhere; keep them sorted by liters.
pub const TIERS: &[(&str, &str, f64)] = &[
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

/// Tokens that count as "water": input + output + cache writes (cache reads left out, like `UsageSummary::per_session_total`).
pub fn tokens(w: &Window) -> u64 { w.input + w.output + w.cache_write }
pub fn liters(tokens: u64, per_1k: f64) -> f64 { tokens as f64 / 1000.0 * per_1k }

/// "1.5", "42", "3.2 million".
fn fmt_num(n: f64) -> String {
    for (v, s) in [(1e18, "quintillion"), (1e15, "quadrillion"), (1e12, "trillion"), (1e9, "billion"), (1e6, "million")] { if n >= v { return format!("{:.1} {s}", n / v); } }
    if n >= 1000.0 { format!("{:.0}", n).as_bytes().rchunks(3).rev().map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(",") }
    else if n >= 10.0 { format!("{n:.0}") } else { format!("{n:.1}").trim_end_matches(".0").to_string() }
}
pub fn fmt_liters(l: f64) -> String { if l < 1.0 { format!("{:.0} mL", l * 1000.0) } else { format!("{} L", fmt_num(l)) } }

/// The joke comparison: "3 water bottles", "1 hot tub", "a polite sip".
pub fn comparison(l: f64) -> String {
    match TIERS.iter().rposition(|t| l >= t.2) {
        None => "a polite sip".into(),
        Some(i) => { let (one, many, cap) = TIERS[i]; let n = l / cap; if n < 1.05 { format!("1 {one}") } else { format!("{} {many}", fmt_num(n)) } }
    }
}

/// The tank the session total sits in: the first container it hasn't filled (the biggest one past the end).
pub fn tank(l: f64) -> usize { TIERS.iter().position(|t| l < t.2).unwrap_or(TIERS.len() - 1) }
/// How full tank `i` looks: log scale from the tank before it (1 mL for the first), so a fresh session visibly rises
/// instead of sitting at 0.01% of a 100x bigger tank. 0..=1.
pub fn level(l: f64, i: usize) -> f64 {
    let (lo, hi) = (if i == 0 { 0.001 } else { TIERS[i - 1].2 }, TIERS[i].2);
    if l <= lo { 0.0 } else { ((l / lo).ln() / (hi / lo).ln()).clamp(0.0, 1.0) }
}

/// Memory only (a "session" = this run of the app, or since "Reset tank").
#[derive(Default)]
pub struct Water {
    /// All-time tokens when the session began.
    base: Option<u64>,
    /// All-time tokens last frame (a rise = a glug).
    last: Option<u64>,
    glug_t: Option<f64>,
    /// The tank last frame; a bigger one = it overflowed (the spill plays from `spill_t`).
    tier: Option<usize>,
    spill_t: Option<f64>,
}

const WATER_TOP: Color32 = Color32::from_rgba_premultiplied(64, 150, 230, 220);
const WATER_DEEP: Color32 = Color32::from_rgba_premultiplied(14, 52, 128, 235);
const SPILL_S: f64 = 1.3;

impl Ui {
    /// The whole window while Water Mode is on (`Ui::draw` skips the home view; the dock and panes are left as they were).
    pub(super) fn water_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let t = ui.input(|i| i.time);
        // Frames only while someone can see it: unfocused or minimized = no animation (the 30 s repaint in `draw` keeps the numbers fresh).
        let live = ui.input(|i| i.viewport().focused != Some(false) && i.viewport().minimized != Some(true));
        if live { crate::look::anim_repaint(ui.ctx()); }
        let demo = self.demo.as_deref().is_some_and(|d| d.starts_with("water"));
        let demo_spill = self.demo.as_deref() == Some("water-spill");
        let h = &snap.history;
        let all = h.loaded.then(|| tokens(&crate::history::total(&h.months12)));
        let per_1k = self.prefs.water_l1k;
        let w = &mut self.water;
        if let Some(all) = all {
            // `--demo water`: the session = this hour so far (as a real session would hold), and the first frames glug, so a shot shows something.
            if w.base.is_none() { w.base = Some(if demo { all.saturating_sub(h.hours24.last().map_or(0, |b| tokens(&b.w))) } else { all }); if demo { w.glug_t = Some(t); } }
            if w.last.is_some_and(|p| all > p) { w.glug_t = Some(t); }
            w.last = Some(all);
        }
        let session = all.map(|a| a.saturating_sub(w.base.unwrap_or(a)));
        let (sl, al) = (session.map(|s| liters(s, per_1k)), all.map(|a| liters(a, per_1k)));
        let tier = tank(sl.unwrap_or(0.0));
        if w.tier.is_some_and(|p| tier > p) { w.spill_t = Some(t); }
        if all.is_some() { w.tier = Some(tier); }
        if demo_spill && w.spill_t.is_none_or(|s| t - s >= SPILL_S) { w.spill_t = Some(t - 0.5); } // a shot's warm-up frames would miss a one-off spill
        let (glug, spill) = (w.glug_t.map(|g| t - g).filter(|a| *a < 2.5), w.spill_t.map(|s| t - s).filter(|a| *a < SPILL_S));

        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, BG);
        let mut reset = false;
        // Top row: what this is, and the ways out (the ••• menu lives in the home view, which isn't drawn now).
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            ui.label(RichText::new("Catz Code").font(semibold(16.0)).color(TEXT));
            ui.label(RichText::new("·  WATER MODE").font(semibold(13.0)).color(Color32::from_rgb(110, 185, 255)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(18.0);
                if button(ui, "Back to normal", Btn::Primary, true).on_hover_text("Turn Water Mode off").clicked() && !demo { self.prefs.water = false; self.prefs.save(); }
                if button(ui, "Settings", Btn::Normal, true).on_hover_text("Absurdity level and the rest of the settings").clicked() { self.open_settings(0); }
            });
        });
        let body = Rect::from_min_max(pos2(full.left() + 24.0, ui.cursor().top() + 14.0), pos2(full.right() - 24.0, full.bottom() - 34.0));
        // Tank on the left, the numbers on the right (under it on a narrow window).
        let wide = body.width() > 640.0;
        let (tank_area, text_area) = if wide { let x = body.left() + body.width() * 0.55; (Rect::from_min_max(body.min, pos2(x - 20.0, body.bottom())), Rect::from_min_max(pos2(x + 10.0, body.top()), body.max)) }
            else { let y = body.top() + body.height() * 0.58; (Rect::from_min_max(body.min, pos2(body.right(), y - 10.0)), Rect::from_min_max(pos2(body.left(), y + 6.0), body.max)) };
        let (one, _, _) = TIERS[tier];
        let fill = sl.map_or(0.0, |l| level(l, tier)) as f32;
        let tank_rect = Rect::from_center_size(tank_area.center() + Vec2::new(0.0, 12.0), Vec2::new(tank_area.width().min(420.0), (tank_area.height() - 36.0).max(60.0)));
        let p = ui.painter();
        p.text(pos2(tank_rect.center().x, tank_rect.top() - 14.0), egui::Align2::CENTER_BOTTOM, format!("Current vessel: {one} · {:.0}% full (log scale, obviously)", fill * 100.0), semibold(13.0), *DIM);
        paint_tank(p, tank_rect, fill, t as f32, glug.map(|a| a as f32));
        if let Some(a) = spill { paint_spill(p, full, tank_rect, a as f32, one); }

        ui.scope_builder(egui::UiBuilder::new().max_rect(text_area), |ui| {
            let blue = Color32::from_rgb(110, 185, 255);
            let block = |ui: &mut egui::Ui, cap: &str, l: Option<f64>, tok: Option<u64>| {
                ui.label(RichText::new(cap).font(semibold(11.5)).color(DIM));
                match l {
                    None => { ui.label(RichText::new("Measuring the water…").size(18.0).color(DIM)); }
                    Some(l) => {
                        ui.label(RichText::new(fmt_liters(l)).font(bold(30.0)).color(TEXT));
                        ui.label(RichText::new(format!("≈ {}", comparison(l))).font(semibold(16.0)).color(blue));
                        ui.label(RichText::new(format!("{} tokens", fmt_num(tok.unwrap_or(0) as f64))).size(12.0).color(DIM2));
                    }
                }
            };
            block(ui, "THIS SESSION", sl, session);
            ui.horizontal(|ui| { if button(ui, "Reset tank", Btn::Ghost, true).on_hover_text("Start the session total from zero").clicked() { reset = true; } });
            ui.add_space(14.0);
            let since = h.since.map(|s| format!(" (SINCE {})", crate::history::fmt_day(s, crate::history::local_offset_ms()).to_uppercase())).unwrap_or_default();
            block(ui, &format!("ALL TIME{since}"), al, all);
            ui.add_space(14.0);
            ui.label(RichText::new(format!("Absurdity level: {} per 1k tokens (made up)", fmt_liters(per_1k))).size(12.0).color(DIM));
            if glug.is_some_and(|a| a < 1.2) { ui.label(RichText::new("*glug glug*").font(semibold(14.0)).color(blue)); }
        });
        ui.painter().text(pos2(full.center().x, full.bottom() - 14.0), egui::Align2::CENTER_CENTER, "Satire. Numbers are made up. Please hydrate.", egui::FontId::proportional(11.0), *DIM2);
        if reset { let w = &mut self.water; w.base = w.last; w.tier = Some(0); w.spill_t = None; }
    }
}

/// The glass, the water (waves + slosh + a ripple `glug` seconds after new tokens), bubbles. All closed-form on the clock: no state.
fn paint_tank(p: &egui::Painter, r: Rect, fill: f32, t: f32, glug: Option<f32>) {
    let glass = Stroke::new(2.0, white(0.28));
    p.rect_filled(r, CornerRadius { nw: 4, ne: 4, sw: 22, se: 22 }, white(0.025));
    let inner = r.shrink(3.0);
    let level = inner.bottom() - inner.height() * fill.max(0.012);
    let surf = |x: f32| -> f32 {
        let u = (x - inner.left()) / inner.width();
        let mut y = level + 3.0 * (u * 9.0 + t * 2.2).sin() + 1.8 * (u * 17.0 - t * 3.1).sin() + 7.0 * (t * 0.9).sin() * (u - 0.5) * 2.0;
        if let Some(a) = glug { let d = (u - 0.5).abs(); y += 12.0 * (-a * 1.8).exp() * (d * 28.0 - a * 11.0).cos() * (-d * 2.5).exp(); }
        y.clamp(inner.top(), inner.bottom())
    };
    let clip = p.with_clip_rect(inner);
    let n = 72;
    // The glass's rounded bottom corners: the water's floor rises there, so it never pokes out past the glass.
    let rr = 19.0_f32;
    let floor = |x: f32| -> f32 { let d = (rr - (x - inner.left()).min(inner.right() - x)).max(0.0); inner.bottom() - (rr - (rr * rr - d * d).max(0.0).sqrt()) };
    let mut m = Mesh::default();
    let mut top: Vec<Pos2> = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let x = inner.left() + inner.width() * i as f32 / n as f32;
        let (fl, y) = (floor(x), surf(x));
        let y = y.min(fl);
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
    p.rect_stroke(r, CornerRadius { nw: 4, ne: 4, sw: 22, se: 22 }, glass, StrokeKind::Inside);
    p.rect_filled(Rect::from_min_size(r.left_top() + Vec2::new(12.0, 16.0), Vec2::new(6.0, r.height() * 0.6)), 3.0, white(0.07));
    for q in [0.25, 0.5, 0.75] { let y = inner.bottom() - inner.height() * q; p.line_segment([pos2(r.right() - 18.0, y), pos2(r.right() - 4.0, y)], Stroke::new(1.0, white(0.25))); }
}

/// The tank just overflowed: water pours over its lip and down both sides of the window for `SPILL_S`, then fades; it now sits in `next`.
fn paint_spill(p: &egui::Painter, full: Rect, tank: Rect, a: f32, next: &str) {
    let fade = (1.0 - ((a - 0.8) / 0.5).max(0.0)).clamp(0.0, 1.0);
    let fall = (a / 0.6).min(1.0);
    let col = |x: f32| alpha(WATER_TOP, 0.75 * fade * x);
    // over the lip
    p.rect_filled(Rect::from_min_max(pos2(tank.left() - 6.0, tank.top() - 8.0), pos2(tank.right() + 6.0, tank.top() + 6.0)), 6.0, col(1.0));
    for x in [tank.left() - 6.0, tank.right() - 4.0] { p.rect_filled(Rect::from_min_max(pos2(x, tank.top()), pos2(x + 10.0, tank.top() + (full.bottom() - tank.top()) * fall)), 4.0, col(0.9)); }
    // down the window's edges
    for x in [full.left(), full.right() - 22.0] { p.rect_filled(Rect::from_min_max(pos2(x, full.top()), pos2(x + 22.0, full.top() + full.height() * fall)), 0.0, col(0.8)); }
    p.text(tank.center(), egui::Align2::CENTER_BOTTOM, "OVERFLOW!", bold(26.0), alpha(Color32::WHITE, fade));
    p.text(tank.center() + Vec2::new(0.0, 6.0), egui::Align2::CENTER_TOP, format!("Upgraded to: {next}"), semibold(15.0), alpha(Color32::WHITE, fade));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tiers_sorted_and_comparisons_escalate() {
        assert!(TIERS.windows(2).all(|w| w[0].2 < w[1].2));
        assert_eq!(comparison(0.2), "a polite sip");
        assert_eq!(comparison(1.5), "3 water bottles");
        assert_eq!(comparison(150.0), "1 bathtub");
        assert_eq!(comparison(1550.0), "1 hot tub");
        assert_eq!(comparison(1600.0), "1.1 hot tubs");
        assert_eq!(comparison(5e6), "2 Olympic pools");
        assert_eq!(comparison(5e15), "1 Lake Michigan (concerning)");
        assert_eq!(tank(0.0), 0);
        assert_eq!(tank(0.5), 1);
        assert_eq!(level(0.0, 0), 0.0);
        assert!((level(1.0, 1) - (2.0f64.ln() / 20.0f64.ln())).abs() < 1e-9); // 1 L in a bucket (0.5..10 L)
        assert_eq!(level(10.0, 1), 1.0);
        assert_eq!(tank(1e30), TIERS.len() - 1);
        assert_eq!(liters(2000, LITERS_PER_1K_TOKENS), 100.0);
        assert_eq!(fmt_num(12345.0), "12,345");
        assert_eq!(fmt_liters(0.25), "250 mL");
    }
}
