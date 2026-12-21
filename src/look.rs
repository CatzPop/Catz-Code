// Drawing primitives: gradients, glows, the cat logo, Claude's chat-bubble avatar,
// status orbs, pills and buttons. egui has no CSS, so these paint meshes and shapes directly.
use crate::backend::Level;
use crate::transcript::ToolCat;
use crate::ui::*;
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Vec2};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::time::Duration;

pub fn semibold(size: f32) -> FontId { FontId::new(size, FontFamily::Name("semibold".into())) }
pub fn bold(size: f32) -> FontId { FontId::new(size, FontFamily::Name("bold".into())) }

/// An opaque colour at alpha `a` (0..1), like CSS rgba().
pub fn alpha(c: Color32, a: f32) -> Color32 { Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8) }
pub fn white(a: f32) -> Color32 { alpha(Color32::WHITE, a) }

/// Gentle repaint for things that move (spinners, sweeps); ~20 fps, and only while `rect` is on screen
/// (a busy card scrolled out of view doesn't keep the window redrawing). `track_caller`: the `frames:` line's causes name the widget, not this file.
#[track_caller]
pub fn animate(ui: &egui::Ui, rect: Rect) -> f32 {
    if ui.is_rect_visible(rect) { anim_repaint(ui.ctx()); }
    ui.input(|i| i.time) as f32
}

/// The ~20 fps repaint of things that move. `SHOT_CALM` (a `--shot` copy's CPU soak, `CATZ_SHOT_CALM`) leaves it out, so what is left is the idle frames.
#[track_caller]
/// `CATZ_ANIM_MS=<ms>` (read once) draws them at another rate, to measure what a slower rate saves.
pub fn anim_repaint(ctx: &egui::Context) {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let ms = *MS.get_or_init(|| std::env::var("CATZ_ANIM_MS").ok().and_then(|v| v.parse().ok()).filter(|&m| m >= 10).unwrap_or(50));
    if !SHOT_CALM.load(std::sync::atomic::Ordering::Relaxed) { ctx.request_repaint_after(Duration::from_millis(ms)); }
}
pub static SHOT_CALM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A dot that blinks twice a second (on, then off, 0.5 s each): true while it shows. Asks for a frame only at the next flip, not ~20 a second.
pub fn blink(ui: &egui::Ui, rect: Rect) -> bool {
    let t = ui.input(|i| i.time);
    if ui.is_rect_visible(rect) && !SHOT_CALM.load(std::sync::atomic::Ordering::Relaxed) { ui.ctx().request_repaint_after(Duration::from_secs_f64(0.5 - t.rem_euclid(0.5) + 0.005)); }
    (t * 2.0) as i64 % 2 == 0
}

fn rrect_points(rect: Rect, r: f32) -> Vec<Pos2> {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let corners = [(rect.right() - r, rect.bottom() - r, 0.0), (rect.left() + r, rect.bottom() - r, FRAC_PI_2),
        (rect.left() + r, rect.top() + r, FRAC_PI_2 * 2.0), (rect.right() - r, rect.top() + r, FRAC_PI_2 * 3.0)];
    let mut pts = Vec::with_capacity(4 * 9);
    for (cx, cy, a0) in corners {
        for i in 0..=8 { let a = a0 + FRAC_PI_2 * i as f32 / 8.0; pts.push(Pos2::new(cx + r * a.cos(), cy + r * a.sin())); }
    }
    pts
}

/// Rounded rectangle filled with a 135° gradient (top-left `a` → bottom-right `b`), with a 1px soft edge.
pub fn gradient_rrect(p: &Painter, rect: Rect, r: f32, a: Color32, b: Color32) {
    let pts = rrect_points(rect, r);
    let span = (rect.width() + rect.height()).max(1.0);
    let col = |q: Pos2| a.lerp_to_gamma(b, (((q.x - rect.left()) + (q.y - rect.top())) / span).clamp(0.0, 1.0));
    let mut m = Mesh::default();
    m.colored_vertex(rect.center(), col(rect.center()));
    let n = pts.len() as u32;
    let c = rect.center();
    for &q in &pts { m.colored_vertex(q, col(q)); }
    for &q in &pts { let d = (q - c).normalized() * 0.8; m.colored_vertex(q + d, Color32::TRANSPARENT); }
    for i in 0..n {
        let j = (i + 1) % n;
        m.add_triangle(0, 1 + i, 1 + j);
        m.add_triangle(1 + i, 1 + n + i, 1 + j);
        m.add_triangle(1 + j, 1 + n + i, 1 + n + j);
    }
    p.add(Shape::mesh(m));
}

/// Soft elliptical glow (CSS radial-gradient from `color` at alpha `a` to transparent at the edge).
pub fn radial_glow(p: &Painter, center: Pos2, radii: Vec2, color: Color32, a: f32) {
    const SEG: u32 = 72;
    let stops = [(0.0, 1.0), (0.2, 0.86), (0.4, 0.6), (0.6, 0.33), (0.8, 0.12), (1.0, 0.0)];
    let mut m = Mesh::default();
    for (f, k) in stops {
        for i in 0..SEG {
            let ang = TAU * i as f32 / SEG as f32;
            m.colored_vertex(center + Vec2::new(ang.cos() * radii.x, ang.sin() * radii.y) * f, alpha(color, a * k));
        }
    }
    for ring in 0..stops.len() as u32 - 1 {
        for i in 0..SEG {
            let j = (i + 1) % SEG;
            let (a0, a1, b0, b1) = (ring * SEG + i, ring * SEG + j, (ring + 1) * SEG + i, (ring + 1) * SEG + j);
            m.add_triangle(a0, b0, a1);
            m.add_triangle(a1, b0, b1);
        }
    }
    p.add(Shape::mesh(m));
}

/// The app's cat icon (assets/cat.png) as a texture, decoded once per context.
fn cat_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::unique("catz_logo_tex");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) { return t; }
    let img = image::load_from_memory(include_bytes!("../assets/cat.png")).expect("embedded icon").to_rgba8();
    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
    let t = ctx.load_texture("catz_logo", ci, egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR }); // mipmaps: smooth at 30px from a 512px image
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

/// App logo (the cat), as in the header and hero. `spin`: a gentle bob while starting.
pub fn logo_widget(ui: &mut egui::Ui, size: f32, spin: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let bob = if spin { (animate(ui, rect) * 5.0).sin() * size * 0.05 } else { 0.0 };
    let tex = cat_texture(ui.ctx());
    ui.painter().image(tex.id(), rect.translate(Vec2::new(0.0, bob)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    resp
}

/// Claude's avatar: gradient disc with a white chat bubble; its three dots bob in turn while `spin` (working).
pub fn avatar(ui: &mut egui::Ui, size: f32, spin: bool) -> Rect {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let t = if spin { animate(ui, rect) } else { 0.0 };
    let p = ui.painter();
    p.circle_filled(rect.center() + Vec2::new(0.0, 3.0), size / 2.0 + 1.0, alpha(*ACCENT, 0.18));
    gradient_rrect(p, rect, size / 2.0, *ACCENT, *ACCENT2);
    let c = rect.center() - Vec2::new(0.0, size * 0.03);
    let body = Rect::from_center_size(c, Vec2::new(size * 0.58, size * 0.40));
    p.rect_filled(body, CornerRadius::same((size * 0.14) as u8), Color32::WHITE);
    let tail = [body.left_bottom() + Vec2::new(size * 0.10, -1.0), body.left_bottom() + Vec2::new(size * 0.24, -1.0), body.left_bottom() + Vec2::new(size * 0.06, size * 0.13)];
    p.add(Shape::convex_polygon(tail.to_vec(), Color32::WHITE, Stroke::NONE));
    for i in 0..3 {
        let bob = if spin { ((t * 6.0 - i as f32 * 0.9).sin().max(0.0)) * size * 0.05 } else { 0.0 };
        p.circle_filled(c + Vec2::new((i as f32 - 1.0) * size * 0.14, -bob), size * 0.045, ACCENT);
    }
    rect
}

/// Arc helper with round ends.
pub fn arc(p: &Painter, c: Pos2, r: f32, from: f32, sweep: f32, stroke: Stroke) {
    let n = ((sweep.abs() / TAU) * 64.0).max(3.0) as usize;
    let pts: Vec<Pos2> = (0..=n).map(|i| { let a = from + sweep * i as f32 / n as f32; c + Vec2::new(a.cos(), a.sin()) * r }).collect();
    p.circle_filled(pts[0], stroke.width / 2.0, stroke.color);
    p.circle_filled(pts[n], stroke.width / 2.0, stroke.color);
    p.add(Shape::line(pts, stroke));
}

/// Status orb at any size (26 = the card size; the compact rows use ~18).
pub fn orb_sized(ui: &mut egui::Ui, level: Level, live: bool, size: f32) {
    let k = size / 26.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let c = rect.center();
    let p = ui.painter().clone();
    match (level, live) {
        (Level::Busy, true) => {
            let t = animate(ui, rect);
            p.circle_stroke(c, 11.5 * k, Stroke::new(2.5 * k.max(0.8), alpha(BUSY, 0.2)));
            arc(&p, c, 11.5 * k, t * TAU / 0.9, FRAC_PI_2 * 1.6, Stroke::new(2.5 * k.max(0.8), BUSY));
        }
        (Level::You, _) => {
            p.circle_filled(c, 15.0 * k, alpha(YOU, 0.18));
            gradient_rrect(&p, Rect::from_center_size(c, Vec2::splat(size)), 13.0 * k, Color32::from_rgb(0xff, 0xd7, 0x7a), YOU);
            p.text(c, egui::Align2::CENTER_CENTER, "!", bold(13.0 * k), Color32::from_rgb(0x2a, 0x1d, 0x00));
        }
        (Level::Failed, _) => { // red ✕: stopped early (limit hit / error), drawn as two strokes
            p.circle_filled(c, 12.5 * k, alpha(BAD, 0.16));
            p.circle_stroke(c, 12.5 * k, Stroke::new(1.5, alpha(BAD, 0.55)));
            let (d, st) = (4.6 * k, Stroke::new(2.4 * k.max(0.8), BAD));
            p.line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], st);
            p.line_segment([c + Vec2::new(-d, d), c + Vec2::new(d, -d)], st);
        }
        (Level::Ready, _) => {
            p.circle_filled(c, 12.5 * k, alpha(OK, 0.15));
            p.circle_stroke(c, 12.5 * k, Stroke::new(1.5, alpha(OK, 0.45)));
            p.text(c, egui::Align2::CENTER_CENTER, "✓", bold(12.5 * k), OK);
        }
        _ => {
            p.circle_stroke(c, 12.0 * k, Stroke::new(2.0 * k.max(0.8), white(0.12)));
            p.circle_filled(c, 3.0 * k, DONE);
        }
    }
}

/// Small rounded label with a tinted background (CSS .badge).
pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32, tint: bool) {
    let (bg, fg) = if tint { (alpha(color, 0.15), color) } else { (white(0.06), *DIM) };
    egui::Frame::new().fill(bg).corner_radius(CornerRadius::same(99)).inner_margin(Margin::symmetric(9, 1))
        .show(ui, |ui| { ui.label(egui::RichText::new(text).font(semibold(11.0)).color(fg)); });
}

/// Model pill in the chat header (CSS .model-pill).
pub fn model_pill(ui: &mut egui::Ui, text: &str) -> Response {
    egui::Frame::new().fill(alpha(*ACCENT, 0.12)).stroke(Stroke::new(1.0, alpha(*ACCENT, 0.35))).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(9, 1))
        .show(ui, |ui| { ui.label(egui::RichText::new(text).font(semibold(11.5)).color(ACCENT2)); }).response
}

#[derive(Clone, Copy, PartialEq)]
pub enum Btn { Normal, Primary, Ghost, Danger, /** amber: an action the user is being waited on for ("your turn": Allow, Answer, Retry) */ You, /** neutral and lit: the view this button opens is open now */ On }

/// A row `h` px high whose items share one centre line. (`ui.horizontal` starts at the text's height, so a title before 30 px tabs sits too high.)
pub fn row<R>(ui: &mut egui::Ui, h: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let w = ui.available_width();
    ui.allocate_ui_with_layout(Vec2::new(w, h), egui::Layout::left_to_right(egui::Align::Center), |ui| { ui.set_min_size(Vec2::new(w, h)); add(ui) }).inner
}

/// Button (gradient primary, soft bordered normal, borderless ghost).
pub fn button(ui: &mut egui::Ui, text: &str, kind: Btn, small: bool) -> Response {
    button_pad(ui, text, kind, small, if small { Vec2::new(10.0, 5.0) } else { Vec2::new(14.0, 8.0) })
}

/// On/off switch with its label to the right (the board's "Auto-advance").
pub fn switch(ui: &mut egui::Ui, on: bool, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(12.5), *TEXT);
    let (tw, th) = (26.0, 14.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(10.0 + tw + 7.0 + galley.size().x + 10.0, galley.size().y + 10.0), Sense::click());
    if !ui.is_rect_visible(rect) { return resp; }
    let hovered = resp.hovered();
    let p = ui.painter();
    if hovered { p.rect(rect, 8.0, white(0.05), Stroke::new(1.0, LINE2), egui::StrokeKind::Inside); ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let track = egui::Rect::from_min_size(egui::pos2(rect.left() + 10.0, rect.center().y - th / 2.0), Vec2::new(tw, th));
    p.rect(track, th / 2.0, if on { alpha(*ACCENT, 0.85) } else { white(0.08) }, Stroke::new(1.0, if on { *ACCENT } else { LINE2 }), egui::StrokeKind::Inside);
    p.circle_filled(egui::pos2(if on { track.right() - th / 2.0 } else { track.left() + th / 2.0 }, track.center().y), th / 2.0 - 2.5, if on { Color32::WHITE } else { *DIM });
    p.galley_with_override_text_color(egui::pos2(track.right() + 7.0, rect.center().y - galley.size().y / 2.0), galley, if on || hovered { *TEXT } else { *DIM });
    resp
}

/// The painted icon at the start of a `menu_row`.
#[derive(Clone, Copy, PartialEq)]
pub enum MenuIcon { Eye, Rows, Folder, Gear, Plus, Restart, /** ••• › Group by: a small tree */ Tree, /** ••• › Text size: a small and a big A */ Text }

/// What a `menu_row` shows at its right end: nothing, an on/off switch, or a value with a chevron (a sub-menu).
#[derive(Clone, Copy, PartialEq)]
pub enum MenuEnd<'a> { None, Switch(bool), Value(&'a str) }

/// A small caps caption over a group of `menu_row`s.
pub fn menu_caption(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| { ui.add_space(10.0); ui.label(egui::RichText::new(text).font(semibold(10.5)).color(DIM2)); });
    ui.add_space(1.0);
}

/// A full-width 30 px menu row: painted icon, label, and a switch / value + chevron at the right. Hover lights the whole row.
pub fn menu_row(ui: &mut egui::Ui, icon: MenuIcon, text: &str, end: MenuEnd) -> Response {
    let w = ui.available_width().max(200.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    if !ui.is_rect_visible(rect) { return resp; }
    let hot = resp.hovered() || resp.has_focus();
    let p = ui.painter();
    if hot { p.rect_filled(rect, 7.0, white(0.07)); ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let ink = if hot { TEXT } else { DIM };
    let c = egui::pos2(rect.left() + 19.0, rect.center().y);
    let st = Stroke::new(1.4, ink);
    match icon {
        MenuIcon::Eye => {
            let pts = |s: f32| (0..=16).map(|i| { let t = i as f32 / 16.0; c + Vec2::new(-6.5 + 13.0 * t, s * 4.2 * (t * std::f32::consts::PI).sin()) }).collect::<Vec<_>>();
            p.add(Shape::line(pts(-1.0), st)); p.add(Shape::line(pts(1.0), st)); p.circle_stroke(c, 2.0, st);
        }
        MenuIcon::Rows => { for dy in [-4.0, 0.0, 4.0] { p.line_segment([c + Vec2::new(-6.0, dy), c + Vec2::new(6.0, dy)], st); } }
        MenuIcon::Folder => {
            p.add(Shape::closed_line(vec![c + Vec2::new(-6.5, -5.0), c + Vec2::new(-2.0, -5.0), c + Vec2::new(-0.5, -3.0), c + Vec2::new(6.5, -3.0), c + Vec2::new(6.5, 5.0), c + Vec2::new(-6.5, 5.0)], st));
        }
        MenuIcon::Gear => {
            p.circle_stroke(c, 4.0, st); p.circle_stroke(c, 1.6, st);
            for i in 0..8 { let a = i as f32 * TAU / 8.0; let d = Vec2::angled(a); p.line_segment([c + d * 4.0, c + d * 6.5], Stroke::new(2.0, ink)); }
        }
        MenuIcon::Plus => { p.line_segment([c + Vec2::new(-6.0, 0.0), c + Vec2::new(6.0, 0.0)], st); p.line_segment([c + Vec2::new(0.0, -6.0), c + Vec2::new(0.0, 6.0)], st); }
        MenuIcon::Restart => {
            arc(p, c, 5.5, -FRAC_PI_2 + 0.5, TAU - 1.0, st);
            let tip = c + Vec2::angled(-FRAC_PI_2 + 0.5) * 5.5;
            p.add(Shape::line(vec![tip + Vec2::new(-3.5, -1.5), tip, tip + Vec2::new(-0.5, 3.5)], st));
        }
        MenuIcon::Tree => {
            p.circle_filled(c + Vec2::new(-4.5, -4.5), 1.8, ink);
            p.add(Shape::line(vec![c + Vec2::new(-4.5, -2.5), c + Vec2::new(-4.5, 4.5), c + Vec2::new(1.0, 4.5)], st));
            p.line_segment([c + Vec2::new(-4.5, 0.0), c + Vec2::new(1.0, 0.0)], st);
            p.circle_filled(c + Vec2::new(4.0, 0.0), 1.8, ink); p.circle_filled(c + Vec2::new(4.0, 4.5), 1.8, ink);
        }
        MenuIcon::Text => {
            p.text(c + Vec2::new(-3.5, 1.5), egui::Align2::CENTER_CENTER, "A", FontId::proportional(9.0), *ink);
            p.text(c + Vec2::new(3.0, 0.5), egui::Align2::CENTER_CENTER, "A", FontId::proportional(14.0), *ink);
        }
    }
    let galley = p.layout_no_wrap(text.to_string(), FontId::proportional(13.0), *TEXT);
    p.galley_with_override_text_color(egui::pos2(rect.left() + 36.0, rect.center().y - galley.size().y / 2.0), galley, if hot { *TEXT } else { alpha(*TEXT, 0.9) });
    match end {
        MenuEnd::None => {}
        MenuEnd::Switch(on) => {
            let (tw, th) = (26.0, 14.0);
            let track = Rect::from_min_size(egui::pos2(rect.right() - 10.0 - tw, rect.center().y - th / 2.0), Vec2::new(tw, th));
            p.rect(track, th / 2.0, if on { alpha(*ACCENT, 0.85) } else { white(0.08) }, Stroke::new(1.0, if on { *ACCENT } else { LINE2 }), egui::StrokeKind::Inside);
            p.circle_filled(egui::pos2(if on { track.right() - th / 2.0 } else { track.left() + th / 2.0 }, track.center().y), th / 2.0 - 2.5, if on { Color32::WHITE } else { *DIM });
        }
        MenuEnd::Value(v) => {
            let a = egui::pos2(rect.right() - 13.0, rect.center().y);
            p.add(Shape::line(vec![a + Vec2::new(-2.5, -4.5), a + Vec2::new(2.0, 0.0), a + Vec2::new(-2.5, 4.5)], Stroke::new(1.5, ink)));
            let g = p.layout_no_wrap(v.to_string(), FontId::proportional(12.0), *DIM);
            let max = (rect.width() - 36.0 - 30.0 - 120.0).max(40.0);
            let x = a.x - 10.0 - g.size().x.min(max);
            p.with_clip_rect(Rect::from_x_y_ranges(x..=a.x - 8.0, rect.y_range())).galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, *DIM);
        }
    }
    resp
}

/// A 26 px ghost button with a painted chevron, pointing left (`dir` < 0) or right: a column header's move button. Greyed when not `enabled`.
pub fn chevron_button(ui: &mut egui::Ui, dir: i32, enabled: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), if enabled { Sense::click() } else { Sense::hover() });
    if !ui.is_rect_visible(rect) { return resp; }
    let hot = enabled && resp.hovered();
    if hot { ui.painter().rect_filled(rect, 7.0, white(0.08)); ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let (c, s) = (rect.center(), if dir < 0 { -1.0 } else { 1.0 });
    let col = if !enabled { alpha(*DIM, 0.3) } else if hot { *TEXT } else { *DIM };
    ui.painter().add(egui::Shape::line(vec![c + Vec2::new(-2.5 * s, -5.0), c + Vec2::new(2.5 * s, 0.0), c + Vec2::new(-2.5 * s, 5.0)], Stroke::new(1.8, col)));
    resp
}

/// A pane header's pop-out button (a window with an arrow leaving it); `docked_out`: the pane is in its own window, the arrow points back in.
pub fn popout_button(ui: &mut egui::Ui, docked_out: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::click());
    if !ui.is_rect_visible(rect) { return resp; }
    let hot = resp.hovered();
    if hot { ui.painter().rect_filled(rect, 7.0, white(0.08)); ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let (c, st) = (rect.center(), Stroke::new(1.5, if hot { TEXT } else { DIM }));
    let p = ui.painter();
    // the window: an open square (its top right corner left out for the arrow)
    p.add(egui::Shape::line(vec![c + Vec2::new(0.0, -5.0), c + Vec2::new(-5.5, -5.0), c + Vec2::new(-5.5, 5.5), c + Vec2::new(5.0, 5.5), c + Vec2::new(5.0, 0.0)], st));
    let (from, to) = if docked_out { (c + Vec2::new(6.0, -6.0), c + Vec2::new(0.5, -0.5)) } else { (c + Vec2::new(0.5, -0.5), c + Vec2::new(6.0, -6.0)) };
    p.line_segment([from, to], st);
    let d = if docked_out { 1.0 } else { -1.0 };
    p.add(egui::Shape::line(vec![to + Vec2::new(4.0 * d, 0.0), to, to + Vec2::new(0.0, -4.0 * d)], st));
    resp
}

/// Tiny inline button (e.g. ↻ inside a header meter), the old compact size.
pub fn tiny_button(ui: &mut egui::Ui, text: &str) -> Response { button_pad(ui, text, Btn::Normal, true, Vec2::new(7.0, 1.0)) }

fn button_pad(ui: &mut egui::Ui, text: &str, kind: Btn, small: bool, pad: Vec2) -> Response {
    let font = if matches!(kind, Btn::Primary | Btn::You) { semibold(if small { 12.5 } else { 14.0 }) } else { FontId::proportional(if small { 12.5 } else { 14.0 }) };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, *TEXT);
    let size = galley.size() + pad * 2.0;
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) { return resp; }
    let hovered = resp.hovered();
    let pressed = resp.is_pointer_button_down_on();
    let rect = if hovered && !pressed { rect.translate(Vec2::new(0.0, -1.0)) } else { rect };
    let r = if small { 8.0 } else { 10.0 };
    let p = ui.painter();
    let fg = match kind {
        Btn::Primary => {
            p.rect_filled(rect.translate(Vec2::new(0.0, 4.0)).shrink(3.0), r, alpha(*ACCENT, if hovered { 0.35 } else { 0.22 }));
            gradient_rrect(p, rect, r, *ACCENT, *ACCENT2);
            p.line_segment([rect.left_top() + Vec2::new(r, 1.0), rect.right_top() + Vec2::new(-r, 1.0)], Stroke::new(1.0, white(0.25)));
            *ON_ACCENT
        }
        Btn::Ghost => {
            if hovered { p.rect(rect, r, white(0.05), Stroke::new(1.0, LINE2), egui::StrokeKind::Inside); }
            *if hovered { TEXT } else { DIM }
        }
        Btn::You => {
            p.rect_filled(rect, r, if hovered { YOU } else { Color32::from_rgb(0xdc, 0xa9, 0x3b) });
            Color32::from_rgb(0x1d, 0x15, 0x03)
        }
        Btn::On => {
            p.rect(rect, r, white(if hovered { 0.16 } else { 0.12 }), Stroke::new(1.0, white(0.28)), egui::StrokeKind::Inside);
            *TEXT
        }
        Btn::Normal | Btn::Danger => {
            let border = if hovered { alpha(if kind == Btn::Danger { BAD } else { *ACCENT }, 0.65) } else { LINE2 };
            p.rect(rect, r, white(if hovered { 0.06 } else { 0.04 }), Stroke::new(1.0, border), egui::StrokeKind::Inside);
            *TEXT
        }
    };
    if hovered { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    p.galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, fg);
    resp
}

/// Settings > Theme: one theme as a card in its own colours (ground, accent dot, name); `on` = the theme in use.
pub fn theme_swatch(ui: &mut egui::Ui, t: &crate::theme::Theme, on: bool) -> Response {
    use crate::theme as th;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(136.0, 34.0), Sense::click());
    if !ui.is_rect_visible(rect) { return resp; }
    let hovered = resp.hovered();
    let p = ui.painter();
    let border = if on { t.c[th::ACCENT] } else if hovered { white(0.3) } else { LINE2 };
    p.rect(rect, 9.0, t.c[th::PANEL2], Stroke::new(if on { 2.0 } else { 1.0 }, border), egui::StrokeKind::Inside);
    let dot = Rect::from_center_size(Pos2::new(rect.left() + 18.0, rect.center().y), Vec2::splat(16.0));
    gradient_rrect(p, dot, 8.0, t.c[th::ACCENT], t.c[th::ACCENT2]);
    p.text(Pos2::new(rect.left() + 32.0, rect.center().y), egui::Align2::LEFT_CENTER, t.name, if on { semibold(12.5) } else { FontId::proportional(12.5) }, t.c[th::TEXT]);
    if hovered { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    resp
}

/// Pill-shaped toggle chip (CSS .chip). `count` shows in a small inner pill.
pub fn chip(ui: &mut egui::Ui, text: &str, on: bool, count: Option<usize>) -> Response {
    let font = if on { semibold(13.0) } else { FontId::proportional(13.0) };
    let fg = if on { *TEXT } else { *DIM };
    let g = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let cg = count.filter(|n| *n > 0).map(|n| ui.painter().layout_no_wrap(n.to_string(), FontId::proportional(11.5), if on { fg } else { *TEXT }));
    let cw = cg.as_ref().map_or(0.0, |c| c.size().x + 12.0 + 6.0);
    let size = Vec2::new(g.size().x + 26.0 + cw, 30.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    if on { p.rect(rect, 15.0, white(0.12), Stroke::new(1.0, white(0.28)), egui::StrokeKind::Inside); } // lit but neutral: orange is for the main action
    else { p.rect(rect, 15.0, white(if resp.hovered() { 0.07 } else { 0.03 }), Stroke::new(1.0, if resp.hovered() { white(0.2) } else { LINE2 }), egui::StrokeKind::Inside); }
    let fg = if !on && resp.hovered() { *TEXT } else { fg };
    let gy = rect.center().y - g.size().y / 2.0;
    p.galley_with_override_text_color(Pos2::new(rect.left() + 13.0, gy), g.clone(), fg);
    if let Some(c) = cg {
        let x = rect.left() + 13.0 + g.size().x + 6.0;
        let pr = Rect::from_min_size(Pos2::new(x, rect.center().y - 9.0), Vec2::new(c.size().x + 12.0, 18.0));
        p.rect_filled(pr, 9.0, if on { Color32::from_rgba_unmultiplied(0, 0, 0, 46) } else { white(0.08) });
        p.galley(pr.center() - c.size() / 2.0, c, *TEXT);
    }
    if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    resp
}

/// One item of a segmented control (CSS .seg button). `count` = (n, color, dark text?).
pub fn seg_item(ui: &mut egui::Ui, text: &str, on: bool, count: Option<(usize, Color32, bool)>) -> Response { seg_item_sense(ui, text, on, count, Sense::click()) }
/// `seg_item` with its sense given: `Sense::click_and_drag()` for a tab that can also be dragged out of its row.
pub fn seg_item_sense(ui: &mut egui::Ui, text: &str, on: bool, count: Option<(usize, Color32, bool)>, sense: Sense) -> Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(13.5), *TEXT);
    let cg = count.filter(|c| c.0 > 0).map(|(n, col, dark)| (ui.painter().layout_no_wrap(n.to_string(), bold(11.0), if dark { Color32::from_rgb(0x2a, 0x1d, 0x00) } else { col }), col, dark));
    let cw = cg.as_ref().map_or(0.0, |c| c.0.size().x.max(7.0) + 10.0 + 5.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 24.0 + cw, 30.0), sense);
    let p = ui.painter();
    if on {
        p.rect_filled(rect.translate(Vec2::new(0.0, 2.0)), 8.0, Color32::from_rgba_unmultiplied(0, 0, 0, 70));
        p.rect(rect, 8.0, PANEL3, Stroke::NONE, egui::StrokeKind::Inside);
        p.line_segment([rect.left_top() + Vec2::new(8.0, 0.5), rect.right_top() + Vec2::new(-8.0, 0.5)], Stroke::new(1.0, white(0.07)));
    }
    let fg = if on || resp.hovered() { TEXT } else { DIM };
    if !on && resp.hovered() { p.rect_filled(rect, 8.0, white(0.04)); }
    p.galley_with_override_text_color(Pos2::new(rect.left() + 12.0, rect.center().y - g.size().y / 2.0), g.clone(), *fg);
    if let Some((c, col, dark)) = cg {
        let pr = Rect::from_min_size(Pos2::new(rect.left() + 12.0 + g.size().x + 5.0, rect.center().y - 8.0), Vec2::new(c.size().x.max(7.0) + 10.0, 16.0));
        p.rect_filled(pr, 8.0, if dark { col } else { alpha(col, 0.22) });
        p.galley(pr.center() - c.size() / 2.0, c, *TEXT);
    }
    if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    resp
}

/// Slim plan meters for the top bar: "5h ▬ 7%" per limit, then a ▾. One click target (it drops the full meters down).
/// Default and limits of a meter's bar length (the user drags the left edge of the meters to change it).
pub const METER_BAR_DEFAULT: f32 = 80.0;
pub const METER_BAR_RANGE: std::ops::RangeInclusive<f32> = 30.0..=400.0;
/// Returns the click response and whether the user just finished resizing (save the width then).
/// Each item: label, percent used, and the even-pace share of the window gone by (a white tick on the bar).
pub fn slim_meters(ui: &mut egui::Ui, items: &[(&str, f64, Option<f64>)], open: bool, bar: &mut f32) -> (Response, bool) {
    let bw = (*bar).clamp(*METER_BAR_RANGE.start(), *METER_BAR_RANGE.end());
    let gs: Vec<_> = items.iter().map(|(l, pct, _)| (ui.painter().layout_no_wrap(l.to_string(), FontId::proportional(11.5), *DIM), ui.painter().layout_no_wrap(format!("{}%", (pct.round() as i64).clamp(0, 100)), semibold(11.5), *TEXT))).collect();
    let none = items.is_empty().then(|| ui.painter().layout_no_wrap("Plan limits".to_string(), FontId::proportional(11.5), *DIM));
    let arrow = ui.painter().layout_no_wrap("▾".to_string(), FontId::proportional(13.0), *DIM);
    let w = 8.0 + gs.iter().map(|(a, b)| a.size().x + 6.0 + bw + 6.0 + b.size().x + 14.0).sum::<f32>() + none.as_ref().map_or(0.0, |g| g.size().x + 8.0) + arrow.size().x + 8.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    if !ui.is_rect_visible(rect) { return (resp, false); }
    // Grip on the left edge (added after the click area so it gets the drag): dragging left lengthens every bar, double-click = default.
    let grip = ui.interact(Rect::from_min_size(rect.min, Vec2::new(8.0, rect.height())), ui.id().with("meter_grip"), Sense::click_and_drag());
    let mut saved = false;
    if grip.dragged() && !items.is_empty() { *bar = (bw - grip.drag_delta().x / items.len() as f32).clamp(*METER_BAR_RANGE.start(), *METER_BAR_RANGE.end()); }
    if grip.double_clicked() { *bar = METER_BAR_DEFAULT; saved = true; }
    if grip.drag_stopped() { saved = true; }
    if grip.hovered() || grip.dragged() { ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal); }
    let hot = resp.hovered() || grip.hovered() || grip.dragged() || open;
    let p = ui.painter();
    if hot { p.rect(rect, 8.0, white(0.05), Stroke::new(1.0, LINE2), egui::StrokeKind::Inside); }
    let cy = rect.center().y;
    let mut x = rect.left() + 8.0;
    for ((label, pct_g), (_, pct, pace)) in gs.into_iter().zip(items) {
        let (lw, pw) = (label.size().x, pct_g.size().x);
        p.galley(Pos2::new(x, cy - label.size().y / 2.0), label, *DIM);
        x += lw + 6.0;
        p.rect_filled(Rect::from_min_size(Pos2::new(x, cy - 2.0), Vec2::new(bw, 4.0)), 2.0, white(0.08));
        let frac = (pct / 100.0).clamp(0.0, 1.0) as f32;
        p.rect_filled(Rect::from_min_size(Pos2::new(x, cy - 2.0), Vec2::new((bw * frac).max(3.0), 4.0)), 2.0, bar_color(*pct));
        if let Some(f) = pace { let tx = x + bw * f.clamp(0.0, 1.0) as f32; p.line_segment([Pos2::new(tx, cy - 5.0), Pos2::new(tx, cy + 5.0)], Stroke::new(1.5, Color32::WHITE)); }
        x += bw + 6.0;
        p.galley(Pos2::new(x, cy - pct_g.size().y / 2.0), pct_g, *TEXT);
        x += pw + 14.0;
    }
    if let Some(g) = none { p.galley(Pos2::new(x, cy - g.size().y / 2.0), g, *DIM); }
    p.galley_with_override_text_color(Pos2::new(rect.right() - 8.0 - arrow.size().x, cy - arrow.size().y / 2.0), arrow, if hot { *TEXT } else { *DIM });
    if resp.hovered() && !grip.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    (resp, saved)
}

/// Usage ring (CSS .ring): track + rounded arc in the bar colour, with a faint glow.
/// `pace` (0..1, share of the window gone by) adds a white tick: where even use would be by now.
pub fn ring(ui: &mut egui::Ui, pct: f64, size: f32, pace: Option<f64>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let c = rect.center();
    let r = size * 0.38;
    let p = ui.painter();
    p.circle_stroke(c, r, Stroke::new(4.5, white(0.08)));
    let frac = (pct / 100.0).clamp(0.0, 1.0) as f32;
    if frac > 0.0 {
        let col = bar_color(pct);
        arc(p, c, r, -FRAC_PI_2, TAU * frac, Stroke::new(7.0, alpha(col, 0.12)));
        arc(p, c, r, -FRAC_PI_2, TAU * frac, Stroke::new(4.5, col));
    }
    if let Some(f) = pace {
        let a = -FRAC_PI_2 + TAU * f.clamp(0.0, 1.0) as f32;
        let d = Vec2::new(a.cos(), a.sin());
        p.line_segment([c + d * (r - 5.0), c + d * (r + 5.0)], Stroke::new(1.8, Color32::WHITE));
    }
}

/// Section label in small caps with letter spacing (CSS .sect / project headings).
pub fn caps(ui: &mut egui::Ui, text: &str, color: Color32) -> Response {
    let mut job = egui::text::LayoutJob::default();
    job.append(&text.to_uppercase(), 0.0, egui::TextFormat { font_id: semibold(11.5), color, extra_letter_spacing: 1.1, ..Default::default() });
    ui.add(egui::Label::new(job).selectable(false))
}

/// A section that folds up: a full-width header row (painted chevron + small-caps title, and while folded a dim
/// one-line `hint` of what's inside) that toggles its body. The open state lives in egui memory under `id`.
pub fn fold<R>(ui: &mut egui::Ui, id: egui::Id, title: &str, hint: &str, default_open: bool, body: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
    let mut st = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    let open = st.is_open();
    let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    let hov = r.hovered();
    if hov { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); ui.painter().rect_filled(rect, 6.0, white(0.04)); }
    let col = if hov { TEXT } else { DIM2 };
    let p = ui.painter();
    let c = Pos2::new(rect.left() + 9.0, rect.center().y);
    let pts = if open { vec![c + Vec2::new(-4.5, -2.5), c + Vec2::new(4.5, -2.5), c + Vec2::new(0.0, 3.0)] } else { vec![c + Vec2::new(-2.5, -4.5), c + Vec2::new(-2.5, 4.5), c + Vec2::new(3.0, 0.0)] };
    p.add(Shape::convex_polygon(pts, col, Stroke::NONE));
    let mut job = egui::text::LayoutJob::default();
    job.append(&title.to_uppercase(), 0.0, egui::TextFormat { font_id: semibold(10.5), color: *col, extra_letter_spacing: 1.0, ..Default::default() });
    let tg = p.layout_job(job);
    let tx = rect.left() + 20.0;
    let tw = tg.size().x;
    p.galley(Pos2::new(tx, rect.center().y - tg.size().y / 2.0), tg, *col);
    let room = rect.right() - (tx + tw + 12.0) - 4.0;
    if !open && room > 30.0 {
        if let Some(h) = hint.lines().map(str::trim).find(|l| !l.is_empty()) {
            let mut job = egui::text::LayoutJob::single_section(h.to_string(), egui::TextFormat { font_id: FontId::proportional(12.0), color: *DIM2, ..Default::default() });
            job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let hg = p.layout_job(job);
            p.galley(Pos2::new(tx + tw + 12.0, rect.center().y - hg.size().y / 2.0), hg, *DIM2);
        }
    }
    if r.on_hover_text(if open { "Fold this up" } else { "Show this" }).clicked() { st.toggle(ui); }
    st.store(ui.ctx());
    if st.is_open() { Some(body(ui)) } else { None }
}

/// Moving highlight along the top edge of a busy card (CSS .card.busy::before).
pub fn sweep(ui: &egui::Ui, rect: Rect) {
    let t = animate(ui, rect);
    let w = rect.width();
    let ph = (t / 1.8).fract();
    let ph = if ph < 0.5 { 2.0 * ph * ph } else { 1.0 - (-2.0 * ph + 2.0).powi(2) / 2.0 }; // ease-in-out
    let x0 = rect.left() + (ph * 2.0 - 0.5) * w * 0.75;
    let seg = Rect::from_min_size(Pos2::new(x0, rect.top()), Vec2::new(w * 0.5, 2.0));
    let p = ui.painter().with_clip_rect(rect.shrink2(Vec2::new(10.0, 0.0)));
    let mut m = Mesh::default();
    let cols = [Color32::TRANSPARENT, BUSY, Color32::from_rgb(0xa5, 0xd3, 0xff), BUSY, Color32::TRANSPARENT];
    for (i, c) in cols.iter().enumerate() {
        let x = seg.left() + seg.width() * i as f32 / 4.0;
        m.colored_vertex(Pos2::new(x, seg.top()), *c); m.colored_vertex(Pos2::new(x, seg.bottom()), *c);
    }
    for i in 0..4u32 { let a = i * 2; m.add_triangle(a, a + 1, a + 2); m.add_triangle(a + 1, a + 3, a + 2); }
    p.add(Shape::mesh(m));
}

/// Three bouncing dots (CSS .dots).
pub fn dots(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(22.0, 12.0), Sense::hover());
    let t = animate(ui, rect);
    for i in 0..3 {
        let ph = ((t - i as f32 * 0.15) / 1.2).rem_euclid(1.0);
        let up = if ph < 0.3 { (ph / 0.3 * std::f32::consts::PI).sin() * 4.0 } else { 0.0 };
        ui.painter().circle_filled(Pos2::new(rect.left() + 4.0 + i as f32 * 7.0, rect.center().y + 2.0 - up), 2.0, DIM);
    }
}


/// Fixed-height tinted pill drawn directly (a Frame-based badge stretches to the row height inside tall rows).
pub fn pill(ui: &mut egui::Ui, text: &str, color: Color32, tint: bool) -> Response {
    let (bg, fg) = if tint { (alpha(color, 0.16), color) } else { (white(0.07), *DIM) };
    let g = ui.painter().layout_no_wrap(text.to_string(), semibold(11.5), fg);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 18.0, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, 10.0, bg);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, fg);
    resp
}

// ---------- dev board pipeline ----------

pub fn task_color(s: crate::board::TaskState) -> Color32 {
    use crate::board::TaskState as T;
    match s { T::Done => OK, T::Running => BUSY, T::NeedsYou | T::Paused => YOU, T::Failed => BAD, T::Check => PEACH, T::Ready => *TEXT, T::Waiting => *DIM2 }
}

pub fn task_word(s: crate::board::TaskState) -> &'static str {
    use crate::board::TaskState as T;
    match s { T::Done => "done", T::Running => "running", T::NeedsYou => "needs you", T::Failed => "failed", T::Check => "to check", T::Paused => "paused", T::Ready => "ready", T::Waiting => "waiting" }
}

/// 18px state glyph of a board task: green tick box = done, blue ring + dot = running, yellow "?" = needs you,
/// red "!" = failed, dashed box = to check, yellow pause = stopped on the limit, empty box = ready (dimmer = waiting).
pub fn task_glyph(ui: &mut egui::Ui, state: crate::board::TaskState) {
    use crate::board::TaskState as T;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    let col = task_color(state);
    match state {
        T::Done => {
            p.rect_filled(rect, 5.0, OK);
            p.line(vec![c + Vec2::new(-4.5, 0.5), c + Vec2::new(-1.2, 3.8), c + Vec2::new(4.8, -3.6)], Stroke::new(2.2, Color32::from_rgb(0x06, 0x24, 0x14)));
        }
        T::Running => { p.circle_stroke(c, 8.2, Stroke::new(1.6, col)); p.circle_filled(c, 4.0, col); }
        T::NeedsYou => { p.circle_stroke(c, 8.2, Stroke::new(1.6, col)); p.text(c, egui::Align2::CENTER_CENTER, "?", bold(11.5), col); }
        T::Paused => {
            p.circle_stroke(c, 8.2, Stroke::new(1.6, col));
            for dx in [-2.5, 2.5] { p.line_segment([c + Vec2::new(dx, -3.5), c + Vec2::new(dx, 3.5)], Stroke::new(2.0, col)); }
        }
        T::Failed => { p.rect_stroke(rect, 5.0, Stroke::new(1.6, col), egui::StrokeKind::Inside); p.text(c, egui::Align2::CENTER_CENTER, "!", bold(11.5), col); }
        T::Check => {
            let r = rect.shrink(0.8);
            for (a, b) in [(r.left_top(), r.right_top()), (r.right_top(), r.right_bottom()), (r.right_bottom(), r.left_bottom()), (r.left_bottom(), r.left_top())] {
                p.extend(Shape::dashed_line(&[a, b], Stroke::new(1.6, col), 3.0, 2.4));
            }
        }
        T::Ready => { p.rect_stroke(rect, 5.0, Stroke::new(1.5, DIM2), egui::StrokeKind::Inside); }
        T::Waiting => { p.rect_stroke(rect, 5.0, Stroke::new(1.5, PANEL3), egui::StrokeKind::Inside); }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Stop { Done, Current, Locked }

/// Small square-cornered state label on a board card or list ("Needs you", "Current").
pub fn label_chip(ui: &mut egui::Ui, text: &str, color: Color32) -> Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), semibold(10.5), color);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 12.0, 17.0), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, alpha(color, 0.18));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, color);
    resp
}

/// 3px progress bar across the available width (a board list's done share).
pub fn thin_bar(ui: &mut egui::Ui, frac: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 3.0), Sense::hover());
    ui.painter().rect_filled(rect, 1.5, white(0.07));
    if frac > 0.0 { ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(rect.width() * frac.min(1.0), 3.0)), 1.5, color); }
}

/// Small padlock in front of a locked board list's name.
pub fn lock_icon(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(13.0, 18.0), Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    p.rect_filled(egui::Rect::from_center_size(c + Vec2::new(0.0, 3.0), Vec2::new(10.0, 7.5)), 2.0, color);
    p.line(vec![c + Vec2::new(-3.0, -0.5), c + Vec2::new(-3.0, -2.6), c + Vec2::new(-1.8, -4.4), c + Vec2::new(0.0, -5.0), c + Vec2::new(1.8, -4.4), c + Vec2::new(3.0, -2.6), c + Vec2::new(3.0, -0.5)], Stroke::new(1.5, color));
}

/// The Dev board header's condensed board chip: dot, name, done/total, badge. `name` "" = an icon-only "+" chip (the boards menu).
pub fn board_chip(ui: &mut egui::Ui, name: &str, color: Color32, done: usize, total: usize, on: bool, badge: Option<(usize, Color32)>) -> Response {
    let plus = name.is_empty();
    let g = ui.painter().layout_no_wrap(name.to_string(), if on { semibold(12.5) } else { FontId::proportional(12.5) }, *TEXT);
    let cg = ui.painter().layout_no_wrap(if plus { String::new() } else { format!("{done}/{total}") }, FontId::proportional(11.0), *DIM2);
    let w = if plus { 30.0 } else { 9.0 + 7.0 + 6.0 + g.size().x + 6.0 + cg.size().x + if badge.is_some() { 21.0 } else { 0.0 } + 10.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let p = ui.painter();
    let hov = resp.hovered();
    p.rect(rect, 15.0, if on { alpha(color, 0.2) } else if hov { white(0.04) } else { Color32::TRANSPARENT }, Stroke::new(if on { 1.5 } else { 1.0 }, if on { color } else if hov { LINE2 } else { LINE }), egui::StrokeKind::Inside);
    let y = rect.center().y;
    if plus {
        let c = rect.center(); let s = Stroke::new(1.6, if hov { TEXT } else { DIM });
        p.line_segment([Pos2::new(c.x - 5.0, c.y), Pos2::new(c.x + 5.0, c.y)], s);
        p.line_segment([Pos2::new(c.x, c.y - 5.0), Pos2::new(c.x, c.y + 5.0)], s);
    } else {
        p.circle_filled(Pos2::new(rect.left() + 12.5, y), 3.5, color);
        let x = rect.left() + 22.0;
        p.galley_with_override_text_color(Pos2::new(x, y - g.size().y / 2.0), g.clone(), if on || hov { *TEXT } else { *DIM });
        p.galley(Pos2::new(x + g.size().x + 6.0, y - cg.size().y / 2.0), cg.clone(), *DIM2);
        if let Some((n, col)) = badge {
            let r = egui::Rect::from_min_size(Pos2::new(x + g.size().x + 6.0 + cg.size().x + 6.0, y - 7.5), Vec2::new(15.0, 15.0));
            p.rect_filled(r, 7.5, col);
            p.text(r.center(), egui::Align2::CENTER_CENTER, n.min(99).to_string(), bold(9.5), Color32::from_rgb(0x14, 0x10, 0x06));
        }
    }
    if hov { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    resp
}

// ---------- the fun layer: living background, activity timeline, stat HUD ----------

pub const CYAN: Color32 = Color32::from_rgb(0x3d, 0xd6, 0xd0);
pub const PINK: Color32 = Color32::from_rgb(0xff, 0x7a, 0xb8);

/// A session's mood colours: (main, second). Blue/purple working, amber needs you, green done, grey closed.
pub fn mood(level: Level) -> (Color32, Color32) {
    match level { Level::Busy => (BUSY, MAYBE), Level::You => (YOU, *ACCENT), Level::Ready => (OK, CYAN), Level::Failed => (BAD, *ACCENT), Level::Done => (Color32::from_rgb(0x6b, 0x76, 0x9a), *ACCENT) }
}

fn hash01(i: u32, salt: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15; x = x.wrapping_mul(0x2C1B_3C6D); x ^= x >> 12; x = x.wrapping_mul(0x297A_2D39); x ^= x >> 15;
    (x & 0xFFFF) as f32 / 65535.0
}

/// Drifting colour glows, a star field and (while working) rising sparks behind a chat, tinted by its state.
/// Moves only when `live` (working / needs you) and the window has focus; otherwise it's a still picture.
pub fn living_bg(ui: &egui::Ui, rect: Rect, level: Level, live: bool) {
    let (a, b) = mood(level);
    let moving = live && ui.input(|i| i.focused);
    let t = if moving { animate(ui, rect) } else if live { ui.input(|i| i.time) as f32 } else { 0.0 };
    let k = match level { Level::Done => 0.55, Level::Ready => 0.85, _ => 1.0 };
    let p = ui.painter().with_clip_rect(rect);
    // Orb layout follows a smoothed size, so dragging a panel edge glides them instead of speeding them up (one per pane: several are drawn at once).
    let (w, h) = (ui.ctx().animate_value_with_time(ui.id().with("living_bg_w"), rect.width(), 0.6), ui.ctx().animate_value_with_time(ui.id().with("living_bg_h"), rect.height(), 0.6));
    // Wash of colour from the top.
    let mut m = Mesh::default();
    let band = Rect::from_min_size(rect.min, Vec2::new(w, h * 0.55));
    m.colored_vertex(band.left_top(), alpha(a, 0.10 * k)); m.colored_vertex(band.right_top(), alpha(b, 0.08 * k));
    m.colored_vertex(band.right_bottom(), Color32::TRANSPARENT); m.colored_vertex(band.left_bottom(), Color32::TRANSPARENT);
    m.add_triangle(0, 1, 2); m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
    // Three big slow orbs.
    let at = |fx: f32, fy: f32| Pos2::new(rect.left() + w * fx, rect.top() + h * fy);
    radial_glow(&p, at(0.22 + 0.10 * (t * 0.11).sin(), 0.18 + 0.07 * (t * 0.09).cos()), Vec2::new(w * 0.42, h * 0.38), a, 0.16 * k);
    radial_glow(&p, at(0.82 + 0.08 * (t * 0.08).cos(), 0.62 + 0.09 * (t * 0.10).sin()), Vec2::new(w * 0.38, h * 0.42), b, 0.12 * k);
    radial_glow(&p, at(0.45 + 0.12 * (t * 0.06).sin(), 1.02), Vec2::new(w * 0.5, h * 0.3), a.lerp_to_gamma(b, 0.5), 0.09 * k);
    // Star field (twinkles while live).
    let n = ((w * h) / 9000.0).clamp(30.0, 160.0) as u32;
    for i in 0..n {
        let (x, y) = (hash01(i, 1), hash01(i, 2));
        let tw = if live { 0.5 + 0.5 * (t * (0.6 + hash01(i, 3) * 1.6) + hash01(i, 4) * TAU).sin() } else { 0.6 };
        let r = 0.6 + hash01(i, 5) * 1.0;
        let c = if i % 5 == 0 { a } else if i % 7 == 0 { b } else { Color32::WHITE };
        p.circle_filled(at(x, y), r, alpha(c, (0.05 + 0.20 * tw) * k));
    }
    // Rising sparks while working / waiting.
    if live {
        for i in 0..28u32 {
            let speed = 0.025 + hash01(i, 6) * 0.05;
            let ph = (t * speed + hash01(i, 7)).fract();
            let x = hash01(i, 8) + 0.03 * (t * 0.7 + i as f32).sin();
            let c = if i % 2 == 0 { a } else { b };
            let fade = (ph * 6.0).min(1.0) * ((1.0 - ph) * 3.0).min(1.0);
            let pos = at(x, 1.0 - ph);
            let r = 1.2 + hash01(i, 9) * 1.6;
            p.circle_filled(pos, r * 3.2, alpha(c, 0.07 * fade));
            p.circle_filled(pos, r, alpha(c, 0.55 * fade));
        }
    }
}

/// Colour and verb for a tool on the timeline.
pub fn tool_style(text: &str) -> (Color32, String) {
    let name = text.split(':').next().unwrap_or("").trim();
    let short = name.rsplit("__").next().unwrap_or(name);
    match crate::transcript::tool_cat(text) {
        ToolCat::Command => (OK, "Ran".into()),
        ToolCat::Read => (BUSY, "Read".into()),
        ToolCat::Edit => (PEACH, if name == "Write" { "Wrote" } else { "Edited" }.into()),
        ToolCat::Search => (CYAN, if name == "Glob" { "Listed" } else { "Searched" }.into()),
        ToolCat::Web => (MAYBE, if name == "WebSearch" { "Searched web" } else { "Fetched" }.into()),
        ToolCat::Agent => (PINK, "Sent agent".into()),
        ToolCat::Other => (YOU, short.replace('_', " ")),
    }
}

/// Small line-art folder (attached folders in the message box).
pub fn folder_icon(p: &Painter, c: Pos2, col: Color32) {
    let v = |x: f32, y: f32| c + Vec2::new(x, y);
    p.add(Shape::closed_line(vec![v(-5.0, -3.8), v(-1.6, -3.8), v(0.0, -2.2), v(5.0, -2.2), v(5.0, 4.0), v(-5.0, 4.0)], Stroke::new(1.5, col)));
}

/// Small line-art icon for a tool family (emoji render flat grey here, so these are painted).
pub fn tool_icon(p: &Painter, c: Pos2, text: &str, col: Color32) {
    let v = |x: f32, y: f32| c + Vec2::new(x, y);
    let s = Stroke::new(1.5, col);
    match crate::transcript::tool_cat(text) {
        ToolCat::Command => {
            p.line_segment([v(-4.0, -3.0), v(-0.8, 0.0)], s); p.line_segment([v(-0.8, 0.0), v(-4.0, 3.0)], s);
            p.line_segment([v(1.0, 3.2), v(4.6, 3.2)], s);
        }
        ToolCat::Read => {
            p.rect_stroke(Rect::from_center_size(c, Vec2::new(7.5, 9.5)), 1.5, s, egui::StrokeKind::Middle);
            for y in [-1.8, 0.4, 2.6] { p.line_segment([v(-1.9, y), v(1.9, y)], Stroke::new(1.0, col)); }
        }
        ToolCat::Edit => {
            p.line_segment([v(-2.6, 2.6), v(3.4, -3.4)], Stroke::new(2.6, col));
            p.add(Shape::convex_polygon(vec![v(-2.0, 4.6), v(-4.6, 4.6), v(-4.6, 2.0)], col, Stroke::NONE));
        }
        ToolCat::Search => {
            p.circle_stroke(v(-1.0, -1.0), 3.3, s);
            p.line_segment([v(1.5, 1.5), v(4.4, 4.4)], Stroke::new(2.0, col));
        }
        ToolCat::Web => {
            p.circle_stroke(c, 4.6, s);
            p.add(Shape::ellipse_stroke(c, Vec2::new(1.9, 4.6), Stroke::new(1.1, col)));
            p.line_segment([v(-4.6, 0.0), v(4.6, 0.0)], Stroke::new(1.1, col));
        }
        ToolCat::Agent => {
            p.rect_stroke(Rect::from_center_size(v(0.0, 1.2), Vec2::new(9.0, 6.5)), 2.0, s, egui::StrokeKind::Middle);
            p.circle_filled(v(-1.9, 1.2), 1.0, col); p.circle_filled(v(1.9, 1.2), 1.0, col);
            p.line_segment([v(0.0, -2.0), v(0.0, -4.0)], Stroke::new(1.2, col)); p.circle_filled(v(0.0, -4.4), 1.0, col);
        }
        ToolCat::Other => {
            for (dx, dy, l) in [(1.0, 0.0, 4.6), (0.0, 1.0, 4.6), (0.7, 0.7, 2.4), (0.7, -0.7, 2.4)] {
                p.line_segment([v(-dx * l, -dy * l), v(dx * l, dy * l)], Stroke::new(1.4, col));
            }
        }
    }
}

/// One step on the activity timeline: a coloured node on the rail, a coloured verb, the detail, and a status mark.
/// Returns the node centre so the caller can connect the rail.
pub fn timeline_step(ui: &mut egui::Ui, text: &str, done: bool, working: bool, maxw: f32) -> Pos2 {
    let (col, verb) = tool_style(text);
    let running = !done && working;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(maxw, 26.0), Sense::hover());
    let p = ui.painter().clone();
    if resp.hovered() { p.rect_filled(Rect::from_min_max(Pos2::new(rect.left() + 30.0, rect.top()), rect.max), 7.0, white(0.03)); }
    let c = Pos2::new(rect.left() + 14.0, rect.center().y);
    let dim = !done && !working; // interrupted / never finished
    let nc = if dim { alpha(col, 0.45) } else { col };
    if running {
        let t = animate(ui, rect);
        let pulse = (t * 3.0).sin() * 0.5 + 0.5;
        p.circle_filled(c, 13.0 + 3.0 * pulse, alpha(col, 0.10 * (1.0 - pulse) + 0.05));
        arc(&p, c, 12.0, t * TAU / 0.9, FRAC_PI_2 * 1.4, Stroke::new(2.0, col));
    }
    p.circle_filled(c, 10.0, BG);
    p.circle_filled(c, 10.0, alpha(nc, if running { 0.32 } else { 0.20 }));
    p.circle_stroke(c, 10.0, Stroke::new(1.2, alpha(nc, 0.8)));
    tool_icon(&p, c, text, if dim { alpha(*TEXT, 0.5) } else { col.lerp_to_gamma(Color32::WHITE, 0.45) });
    // Verb, then the detail in monospace, cut to fit.
    let x0 = rect.left() + 37.0;
    let vg = p.layout_no_wrap(verb, semibold(12.0), nc);
    let vw = vg.size().x;
    p.galley(Pos2::new(x0, rect.center().y - vg.size().y / 2.0), vg, nc);
    let detail = text.split_once(": ").map_or("", |x| x.1).replace('\n', " ");
    let room = (rect.right() - 24.0 - (x0 + vw + 8.0)).max(20.0);
    let mut job = egui::text::LayoutJob::single_section(detail, egui::TextFormat { font_id: FontId::monospace(11.5), color: if running { *TEXT } else { *DIM }, ..Default::default() });
    job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let dg = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(Pos2::new(x0 + vw + 8.0, rect.center().y - dg.size().y / 2.0), dg, *DIM);
    let r = Pos2::new(rect.right() - 12.0, rect.center().y);
    if done { p.text(r, egui::Align2::CENTER_CENTER, "✓", FontId::proportional(12.0), OK); }
    else if running { p.circle_filled(r, 3.0, col); }
    else { p.text(r, egui::Align2::CENTER_CENTER, "·", FontId::proportional(12.0), *DIM2); }
    resp.on_hover_text(text);
    c
}

/// The rail joining timeline nodes, as a gradient line from one node's colour to the next.
pub fn rail_segment(a: Pos2, ca: Color32, b: Pos2, cb: Color32, gap: f32) -> Shape {
    let (y0, y1) = (a.y + gap, b.y - gap);
    if y1 <= y0 { return Shape::Noop; }
    let x = a.x;
    let mut m = Mesh::default();
    let (c0, c1) = (alpha(ca, 0.55), alpha(cb, 0.55));
    m.colored_vertex(Pos2::new(x - 1.0, y0), c0); m.colored_vertex(Pos2::new(x + 1.0, y0), c0);
    m.colored_vertex(Pos2::new(x + 1.0, y1), c1); m.colored_vertex(Pos2::new(x - 1.0, y1), c1);
    m.add_triangle(0, 1, 2); m.add_triangle(0, 2, 3);
    Shape::mesh(m)
}

/// A HUD stat tile: coloured label, big value, small note, tinted glassy background with an accent edge.
pub fn stat_tile(ui: &mut egui::Ui, w: f32, label: &str, value: &str, note: &str, col: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 56.0), Sense::hover());
    let p = ui.painter().clone();
    gradient_rrect(&p, rect, 11.0, alpha(col, 0.17), alpha(col, 0.03));
    p.rect_stroke(rect, 11.0, Stroke::new(1.0, alpha(col, 0.28)), egui::StrokeKind::Inside);
    let pc = p.with_clip_rect(rect.shrink(1.0));
    radial_glow(&pc, rect.right_top(), Vec2::new(w * 0.5, 40.0), col, 0.18);
    pc.rect_filled(Rect::from_min_size(rect.left_top() + Vec2::new(0.0, 12.0), Vec2::new(3.0, rect.height() - 24.0)), 2.0, col);
    let mut job = egui::text::LayoutJob::default();
    job.append(&label.to_uppercase(), 0.0, egui::TextFormat { font_id: semibold(10.0), color: col, extra_letter_spacing: 0.9, ..Default::default() });
    let lg = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(rect.left_top() + Vec2::new(11.0, 7.0), lg, col);
    let vg = p.layout_no_wrap(value.to_string(), bold(20.0), *TEXT);
    let vw = vg.size().x;
    p.galley(rect.left_top() + Vec2::new(11.0, 21.0), vg, *TEXT);
    if !note.is_empty() {
        let mut job = egui::text::LayoutJob::single_section(note.to_string(), egui::TextFormat { font_id: FontId::proportional(10.5), color: *DIM, ..Default::default() });
        job.wrap = egui::text::TextWrapping { max_width: (rect.right() - 8.0 - (rect.left() + 17.0 + vw)).max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let ng = ui.fonts_mut(|f| f.layout_job(job));
        p.galley(Pos2::new(rect.left() + 17.0 + vw, rect.top() + 36.0 - ng.size().y / 2.0), ng, *DIM);
    }
    resp
}

/// Stacked bar showing the mix of what Claude did (commands / reads / edits / ...), in the timeline colours.
pub fn mix_bar(ui: &mut egui::Ui, parts: &[(f32, Color32, &str)]) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 6.0), Sense::hover());
    let total: f32 = parts.iter().map(|p| p.0).sum();
    let p = ui.painter();
    p.rect_filled(rect, 3.0, white(0.05));
    if total <= 0.0 { return; }
    let mut x = rect.left();
    for (v, c, _) in parts {
        if *v <= 0.0 { continue; }
        let seg = Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(x + rect.width() * v / total, rect.bottom()));
        p.rect_filled(seg.shrink2(Vec2::new(0.75, 0.0)), 3.0, *c);
        x = seg.right();
    }
    let tip: Vec<String> = parts.iter().filter(|p| p.0 > 0.0).map(|p| format!("{} {}", p.0 as usize, p.2)).collect();
    resp.on_hover_text(format!("What Claude did: {}", tip.join(" · ")));
}

/// Little satellites orbiting a working avatar.
pub fn orbiters(ui: &egui::Ui, c: Pos2, r: f32, cols: [Color32; 3]) {
    let t = animate(ui, Rect::from_center_size(c, Vec2::splat(r * 2.0)));
    for (i, col) in cols.iter().enumerate() {
        let a = t * (1.6 + i as f32 * 0.5) + i as f32 * TAU / 3.0;
        let q = c + Vec2::new(a.cos() * r, a.sin() * r * 0.85);
        ui.painter().circle_filled(q, 5.0, alpha(*col, 0.18));
        ui.painter().circle_filled(q, 2.4, *col);
    }
}

/// A clickable range tile (usage view): caps label, big value with a small unit, a note; `on` = the range the chart shows.
pub fn range_tile(ui: &mut egui::Ui, w: f32, label: &str, value: &str, unit: &str, note: &str, on: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 72.0), Sense::click());
    if !ui.is_rect_visible(rect) { return resp; }
    let hovered = resp.hovered();
    let p = ui.painter().clone();
    if on {
        gradient_rrect(&p, rect, 12.0, alpha(*ACCENT, 0.22), alpha(*ACCENT, 0.05));
        p.rect_stroke(rect, 12.0, Stroke::new(1.0, alpha(*ACCENT2, 0.6)), egui::StrokeKind::Inside);
    } else {
        p.rect(rect, 12.0, white(if hovered { 0.06 } else { 0.035 }), Stroke::new(1.0, if hovered { LINE2 } else { LINE }), egui::StrokeKind::Inside);
    }
    if hovered { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let mut job = egui::text::LayoutJob::default();
    job.append(&label.to_uppercase(), 0.0, egui::TextFormat { font_id: semibold(10.0), color: if on { *ACCENT2 } else { *DIM }, extra_letter_spacing: 0.9, ..Default::default() });
    let lg = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(rect.left_top() + Vec2::new(12.0, 9.0), lg, *DIM);
    let vg = p.layout_no_wrap(value.to_string(), bold(21.0), *TEXT);
    let vw = vg.size().x;
    p.galley(rect.left_top() + Vec2::new(12.0, 23.0), vg, *TEXT);
    p.text(rect.left_top() + Vec2::new(12.0 + vw + 3.0, 45.0), egui::Align2::LEFT_BOTTOM, unit, FontId::proportional(12.0), *DIM);
    let mut job = egui::text::LayoutJob::single_section(note.to_string(), egui::TextFormat { font_id: FontId::proportional(11.0), color: *DIM2, ..Default::default() });
    job.wrap = egui::text::TextWrapping { max_width: w - 20.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let ng = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(rect.left_top() + Vec2::new(12.0, 51.0), ng, *DIM2);
    resp
}

/// Bar chart (usage view): one series, bars from a baseline with rounded tops, recessive gridlines,
/// thinned x labels, a tooltip per bar (`(label, tooltip, value)`; `fmt` formats the axis). The last bar is the current period.
pub fn bar_chart(ui: &mut egui::Ui, id: egui::Id, bars: &[(String, String, u64)], height: f32, fmt: fn(u64) -> String) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, height), Sense::hover());
    if bars.is_empty() || !ui.is_rect_visible(rect) { return; }
    let p = ui.painter().clone();
    let gutter = 48.0;
    let plot = Rect::from_min_max(Pos2::new(rect.left() + gutter, rect.top() + 8.0), Pos2::new(rect.right(), rect.bottom() - 22.0));
    // A "nice" top: 1, 2 or 5 times a power of ten, at or above the biggest bar.
    let max = bars.iter().map(|b| b.2).max().unwrap_or(0).max(10) as f64;
    let mag = 10f64.powf(max.log10().floor());
    let top = [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * mag).find(|v| *v >= max).unwrap_or(10.0 * mag);
    for i in 0..=2 {
        let v = top * i as f64 / 2.0;
        let y = plot.bottom() - plot.height() * i as f32 / 2.0;
        p.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], Stroke::new(1.0, if i == 0 { LINE2 } else { LINE }));
        p.text(Pos2::new(plot.left() - 8.0, y), egui::Align2::RIGHT_CENTER, if i == 0 { "0".to_string() } else { fmt(v as u64) }, FontId::proportional(10.5), *DIM2);
    }
    let n = bars.len();
    let slot = plot.width() / n as f32;
    let gap = (slot * 0.22).clamp(2.0, 10.0);
    let bw = slot - gap;
    let label_w = bars.iter().map(|b| p.layout_no_wrap(b.0.clone(), FontId::proportional(10.5), *DIM2).size().x).fold(0.0, f32::max) + 8.0;
    let every = ((label_w / slot).ceil() as usize).max(1);
    let hover_pos = ui.input(|i| i.pointer.hover_pos());
    for (i, (label, tip, v)) in bars.iter().enumerate() {
        let x = plot.left() + i as f32 * slot + gap / 2.0;
        let col = Rect::from_min_max(Pos2::new(x - gap / 2.0, plot.top()), Pos2::new(x + bw + gap / 2.0, plot.bottom()));
        let hov = hover_pos.is_some_and(|q| col.contains(q));
        if hov { p.rect_filled(col, 4.0, white(0.04)); }
        let h = (*v as f64 / top) as f32 * plot.height();
        if *v > 0 {
            let bar = Rect::from_min_max(Pos2::new(x, plot.bottom() - h.max(2.0)), Pos2::new(x + bw, plot.bottom()));
            let r = (bw / 2.0).min(4.0) as u8;
            let a = if hov || i == n - 1 { 1.0 } else { 0.72 };
            p.rect_filled(bar, CornerRadius { nw: r, ne: r, sw: 0, se: 0 }, alpha(if i == n - 1 { *ACCENT2 } else { *ACCENT }, a));
        }
        // Thin from the right so the current period always keeps its label.
        if (n - 1 - i) % every == 0 { p.text(Pos2::new(x + bw / 2.0, plot.bottom() + 5.0), egui::Align2::CENTER_TOP, label, FontId::proportional(10.5), if hov { *TEXT } else { *DIM2 }); }
        ui.interact(col, id.with(i), Sense::hover()).on_hover_text(tip);
    }
}

/// Text box heights the user dragged out with `size_grip`, by box kind ("chat", "new", "board", "reply", "ask").
/// Live in egui memory; `ui.rs` loads them from ui-prefs on the first frame and saves them when a drag ends.
pub type BoxHeights = std::collections::BTreeMap<String, f32>;
fn heights_id() -> egui::Id { egui::Id::new("look_box_heights") }
pub fn box_heights(ctx: &egui::Context) -> BoxHeights { ctx.data(|d| d.get_temp::<BoxHeights>(heights_id()).unwrap_or_default()) }
/// Seed from ui-prefs once (before the first draw), so a save never writes an empty map over the saved one.
pub fn init_box_heights(ctx: &egui::Context, h: &BoxHeights) { if ctx.data(|d| d.get_temp::<BoxHeights>(heights_id()).is_none()) { set_box_heights(ctx, h.clone()); } }
pub fn set_box_heights(ctx: &egui::Context, h: BoxHeights) { ctx.data_mut(|d| d.insert_temp(heights_id(), h)); }
/// The height the user gave box `key` (None = its default rows).
pub fn box_height(ctx: &egui::Context, key: &str) -> Option<f32> { box_heights(ctx).get(key).copied() }

/// Drag strip on the top (`top`) or bottom edge of `edge`: dragging resizes text box `key`, which is `cur` tall now (min..max).
/// A strip on top grows the box when dragged up (boxes docked at the bottom). Double-click = back to the default height.
pub fn size_grip(ui: &mut egui::Ui, key: &str, edge: Rect, cur: f32, top: bool, min: f32, max: f32) {
    let y = if top { edge.top() } else { edge.bottom() };
    let strip = Rect::from_min_max(Pos2::new(edge.left() + 12.0, y - 4.0), Pos2::new(edge.right() - 12.0, y + 4.0));
    let r = ui.interact(strip, egui::Id::new(("size_grip", key)), Sense::click_and_drag()).on_hover_ui_at_pointer(|ui| { ui.label("Drag to resize · double-click to reset"); });
    if r.hovered() || r.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        ui.painter().line_segment([Pos2::new(strip.left(), y), Pos2::new(strip.right(), y)], Stroke::new(2.0, Color32::from_rgba_unmultiplied(120, 170, 255, 140)));
    }
    let mut all = box_heights(ui.ctx());
    if r.double_clicked() { all.remove(key); set_box_heights(ui.ctx(), all); return; }
    if r.dragged() {
        let dy = r.drag_delta().y;
        if dy != 0.0 {
            let h = all.get(key).copied().unwrap_or(cur).max(cur);
            all.insert(key.to_string(), (h + if top { -dy } else { dy }).clamp(min, max.max(min)));
            set_box_heights(ui.ctx(), all);
        }
    }
}
