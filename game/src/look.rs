// Painting helpers and colours the game uses. Copied from the app (src/look.rs, src/ui.rs, src/util.rs at the repo root)
// so the game owns them: change them freely, the app's copies are not affected.
use egui::{Color32, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Vec2};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::time::{SystemTime, UNIX_EPOCH};

pub const TEXT: Color32 = Color32::from_rgb(0xec, 0xee, 0xf3);
pub const DIM: Color32 = Color32::from_rgb(0x8b, 0x93, 0xa7);
pub const LINE2: Color32 = Color32::from_rgba_premultiplied(33, 33, 33, 33); // rgba(255,255,255,.13)
pub const ACCENT: Color32 = Color32::from_rgb(0xe0, 0x7a, 0x55);
pub const ACCENT2: Color32 = Color32::from_rgb(0xf3, 0xa3, 0x5c);
pub const YOU: Color32 = Color32::from_rgb(0xf5, 0xb9, 0x42);
pub const BUSY: Color32 = Color32::from_rgb(0x5a, 0xa9, 0xff);
pub const OK: Color32 = Color32::from_rgb(0x43, 0xd1, 0x8e);
pub const BAD: Color32 = Color32::from_rgb(0xff, 0x5d, 0x5d);

/// Named font weights the app registers ("semibold", "bold"). egui panics on an unregistered family: outside the app
/// (demo, tests) call `fonts` first.
pub fn semibold(size: f32) -> FontId { FontId::new(size, FontFamily::Name("semibold".into())) }
pub fn bold(size: f32) -> FontId { FontId::new(size, FontFamily::Name("bold".into())) }

/// The app's fonts (Segoe UI, its semibold/bold weights, Cascadia Mono), for running the game outside the app.
pub fn fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let load = |f: &str| std::fs::read(format!("C:\\Windows\\Fonts\\{f}")).ok();
    if let Some(d) = load("segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), std::sync::Arc::new(egui::FontData::from_owned(d)));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    for (fam, file) in [("semibold", "seguisb.ttf"), ("bold", "segoeuib.ttf")] {
        let mut list: Vec<String> = vec![];
        if let Some(d) = load(file) { fonts.font_data.insert(fam.into(), std::sync::Arc::new(egui::FontData::from_owned(d))); list.push(fam.into()); }
        list.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(FontFamily::Name(fam.into()), list);
    }
    if let Some(d) = load("CascadiaMono.ttf").or_else(|| load("consola.ttf")) {
        fonts.font_data.insert("mono".into(), std::sync::Arc::new(egui::FontData::from_owned(d)));
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "mono".into());
    }
    ctx.set_fonts(fonts);
}

/// An opaque colour at alpha `a` (0..1), like CSS rgba().
pub fn alpha(c: Color32, a: f32) -> Color32 { Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8) }
pub fn white(a: f32) -> Color32 { alpha(Color32::WHITE, a) }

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

/// Arc helper with round ends.
pub fn arc(p: &Painter, c: Pos2, r: f32, from: f32, sweep: f32, stroke: Stroke) {
    let n = ((sweep.abs() / TAU) * 64.0).max(3.0) as usize;
    let pts: Vec<Pos2> = (0..=n).map(|i| { let a = from + sweep * i as f32 / n as f32; c + Vec2::new(a.cos(), a.sin()) * r }).collect();
    p.circle_filled(pts[0], stroke.width / 2.0, stroke.color);
    p.circle_filled(pts[n], stroke.width / 2.0, stroke.color);
    p.add(Shape::line(pts, stroke));
}

#[derive(Clone, Copy, PartialEq)]
pub enum Btn { Normal, Primary, Ghost, Danger }

/// Button (gradient primary, soft bordered normal, borderless ghost).
pub fn button(ui: &mut egui::Ui, text: &str, kind: Btn, small: bool) -> Response {
    button_pad(ui, text, kind, small, if small { Vec2::new(10.0, 5.0) } else { Vec2::new(14.0, 8.0) })
}

fn button_pad(ui: &mut egui::Ui, text: &str, kind: Btn, small: bool, pad: Vec2) -> Response {
    let font = if kind == Btn::Primary { semibold(if small { 12.5 } else { 14.0 }) } else { FontId::proportional(if small { 12.5 } else { 14.0 }) };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, TEXT);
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
            p.rect_filled(rect.translate(Vec2::new(0.0, 4.0)).shrink(3.0), r, alpha(ACCENT, if hovered { 0.35 } else { 0.22 }));
            gradient_rrect(p, rect, r, ACCENT, ACCENT2);
            p.line_segment([rect.left_top() + Vec2::new(r, 1.0), rect.right_top() + Vec2::new(-r, 1.0)], Stroke::new(1.0, white(0.25)));
            Color32::from_rgb(0x1d, 0x0f, 0x08)
        }
        Btn::Ghost => {
            if hovered { p.rect(rect, r, white(0.05), Stroke::new(1.0, LINE2), egui::StrokeKind::Inside); }
            if hovered { TEXT } else { DIM }
        }
        Btn::Normal | Btn::Danger => {
            let border = if hovered { alpha(if kind == Btn::Danger { BAD } else { ACCENT }, 0.65) } else { LINE2 };
            p.rect(rect, r, white(if hovered { 0.06 } else { 0.04 }), Stroke::new(1.0, border), egui::StrokeKind::Inside);
            TEXT
        }
    };
    if hovered { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    p.galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, fg);
    resp
}

pub fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

pub fn ago(ts: f64) -> String {
    if ts <= 0.0 { return String::new(); }
    let s = ((now_ms() - ts) / 1000.0).max(0.0);
    if s < 45.0 { "just now".into() }
    else if s < 3600.0 { format!("{}m ago", (s / 60.0).round() as i64) }
    else if s < 86400.0 { format!("{}h ago", (s / 3600.0).round() as i64) }
    else { format!("{}d ago", (s / 86400.0).round() as i64) }
}

pub fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000_000 { format!("{:.2}B", n as f64 / 1e9) }
    else if n >= 1_000_000 { format!("{:.1}M", n as f64 / 1e6) }
    else if n >= 1000 { format!("{:.0}k", n as f64 / 1e3) }
    else { n.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_tokens_picks_units() {
        assert_eq!(fmt_tokens(0), "0");
        assert_eq!(fmt_tokens(999), "999");
        assert_eq!(fmt_tokens(1_000), "1k");
        assert_eq!(fmt_tokens(2_500_000), "2.5M");
        assert_eq!(fmt_tokens(3_000_000_000), "3.00B");
        assert!(!fmt_tokens(u64::MAX).is_empty());
    }

    #[test]
    fn ago_buckets() {
        assert_eq!(ago(0.0), "");
        assert_eq!(ago(-5.0), "");
        assert_eq!(ago(now_ms() + 60_000.0), "just now");
        assert_eq!(ago(now_ms() - 10.0 * 60_000.0), "10m ago");
        assert_eq!(ago(now_ms() - 3.0 * 3_600_000.0), "3h ago");
        assert_eq!(ago(now_ms() - 2.0 * 86_400_000.0), "2d ago");
    }

    #[test]
    fn alpha_clamps() {
        assert_eq!(alpha(Color32::WHITE, 2.0).a(), 255);
        assert_eq!(alpha(Color32::WHITE, -1.0).a(), 0);
        assert_eq!(white(0.0).a(), 0);
    }
}
