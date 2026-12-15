// The dashboard's own desktop notifications: a small dark card in the bottom-right corner, drawn by egui in its
// own borderless always-on-top window (it shows even while the main window sits in the tray), plus a soft
// synthesized chime. Replaces the Windows system "ding" and taskbar flashing.
use crate::backend::Level;
use crate::look::*;
use crate::ui::{DIM, LINE2, PANEL, PANEL2, TEXT};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const W: f32 = 372.0; // card width (points)
const CARD_H: f32 = 78.0;
const GAP: f32 = 10.0;
const PAD: f32 = 14.0; // window margin around the stack, so cards don't touch the screen edge
const MAX: usize = 4;
const TITLE: &str = "Catz Code notification";

pub struct Pop { pub session_id: String, pub name: String, pub project: String, pub level: Level, at: Instant, life: Duration, hover_spent: Duration }

#[derive(Default)]
pub struct Popups { items: Vec<Pop>, styled: bool, last_frame: Option<Instant>, geom: Option<(Vec2, Pos2)>, pub shot: Option<(String, bool, std::sync::Arc<std::sync::atomic::AtomicBool>)> }

pub enum Action { Open(String) }

impl Popups {
    pub fn push(&mut self, session_id: String, name: String, project: String, level: Level) {
        self.items.retain(|p| p.session_id != session_id); // one card per session: the newest news wins
        let life = Duration::from_secs(if level == Level::You { 14 } else { 7 });
        self.items.insert(0, Pop { session_id, name, project, level, at: Instant::now(), life, hover_spent: Duration::ZERO });
        self.items.truncate(MAX);
    }

    pub fn is_empty(&self) -> bool { self.items.is_empty() }

    /// Call every frame (from App::logic, so it also runs while the main window is hidden).
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        let now = Instant::now();
        let dt = self.last_frame.map(|t| now - t).unwrap_or_default();
        self.last_frame = Some(now);
        self.items.retain(|p| now - p.at < p.life + p.hover_spent + Duration::from_millis(250));
        if self.items.is_empty() { self.styled = false; self.last_frame = None; self.geom = None; return None; }

        let n = self.items.len() as f32;
        let size = Vec2::new(W + 2.0 * PAD, n * CARD_H + (n - 1.0) * GAP + 2.0 * PAD);
        let pos = if self.shot.is_some() && std::env::var_os("POPUP_SHOT_ONSCREEN").is_none() { Pos2::new(-32000.0, -32000.0) } else { corner(ctx, size) }; // --shot: off-screen, never over the user's windows
        let vid = egui::ViewportId::from_hash_of("claude-dashboard-popups");
        let builder = egui::ViewportBuilder::default().with_title(TITLE).with_decorations(false).with_resizable(false)
            .with_taskbar(false).with_active(false).with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_inner_size(size).with_position(pos);
        let mut action = None;
        ctx.show_viewport_immediate(vid, builder, |ctx, _class| {
            // Follow the stack's size and the corner (taskbar or monitor changes), only when they change:
            // resizing every frame makes the window ask for another frame, forever.
            if self.geom.is_some_and(|g| g != (size, pos)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
            self.geom = Some((size, pos));
            if !self.styled { self.styled = round_corners(); }
            // Smooth while something moves (fade, pulse), otherwise just enough for the countdown bar.
            let moving = self.items.iter().any(|p| p.level == Level::You || p.at.elapsed() < Duration::from_millis(400)
                || p.at.elapsed().saturating_sub(p.hover_spent) + Duration::from_millis(400) > p.life);
            ctx.request_repaint_after(Duration::from_millis(if moving { 33 } else { 120 }));
            egui::CentralPanel::default().frame(egui::Frame::new().fill(*crate::ui::BG)).show(ctx, |ui| {
                let full = ui.max_rect();
                radial_glow(ui.painter(), full.right_bottom(), Vec2::new(260.0, 200.0), *crate::ui::ACCENT, 0.10);
                let mut y = full.top() + PAD;
                let mut close = None;
                for (i, p) in self.items.iter_mut().enumerate() {
                    let rect = Rect::from_min_size(Pos2::new(full.left() + PAD, y), Vec2::new(W, CARD_H));
                    y += CARD_H + GAP;
                    match card(ui, rect, p, dt) { Some(true) => action = Some(Action::Open(p.session_id.clone())), Some(false) => close = Some(i), None => {} }
                }
                if let Some(i) = close { self.items.remove(i); }
                if let Some(Action::Open(id)) = &action { self.items.retain(|p| &p.session_id != id); }
            });
            // --shot --view popup: save a picture of this window once the cards have faded in.
            if let Some((path, asked @ false, done)) = &mut self.shot {
                if self.items.first().is_some_and(|p| p.at.elapsed() > Duration::from_millis(1200)) {
                    // egui's own screenshot command isn't served for immediate viewports, so copy the screen
                    // pixels under the window instead (that also shows the real rounded corners and shadow).
                    *asked = true;
                    if let Err(e) = grab_window(path) { eprintln!("popup shot: {e}"); }
                    done.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
        });
        action
    }
}

/// One card. Some(true) = clicked (open the session), Some(false) = dismissed.
fn card(ui: &mut egui::Ui, rect: Rect, p: &mut Pop, dt: Duration) -> Option<bool> {
    let resp = ui.interact(rect, ui.scope_id().with(("pop", &p.session_id)), Sense::click());
    let close_rect = Rect::from_center_size(Pos2::new(rect.right() - 18.0, rect.top() + 18.0), Vec2::splat(20.0));
    let close = ui.interact(close_rect, ui.scope_id().with(("pop-x", &p.session_id)), Sense::click());
    let hovered = resp.hovered() || close.hovered();
    if hovered { p.hover_spent += dt; } // the countdown pauses while you're reading it
    let age = p.at.elapsed().saturating_sub(p.hover_spent);
    let fade_in = (p.at.elapsed().as_secs_f32() / 0.22).min(1.0);
    let fade_out = ((p.life + Duration::from_millis(250)).saturating_sub(age).as_secs_f32() / 0.25).min(1.0);
    let a = (fade_in * fade_out).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - fade_in).powi(3);
    let rect = rect.translate(Vec2::new((1.0 - ease) * 24.0, 0.0));
    let (c1, c2) = mood(p.level);
    let pt = ui.painter();
    let r = 14.0;

    gradient_rrect(pt, rect, r, alpha(*PANEL2, a), alpha(*PANEL, a));
    radial_glow(pt, rect.left_center() + Vec2::new(30.0, 0.0), Vec2::new(120.0, 70.0), c1, 0.16 * a);
    pt.rect_stroke(rect, r, Stroke::new(1.0, if hovered { alpha(c1, 0.55 * a) } else { alpha(LINE2, a * 2.0) }), egui::StrokeKind::Inside);

    // State badge: a glowing disc with a painted symbol (! for needs you, a check for finished).
    let c = Pos2::new(rect.left() + 34.0, rect.center().y - 3.0);
    let t = ui.input(|i| i.time) as f32;
    let pulse = if p.level == Level::You { 0.5 + 0.5 * (t * 3.2).sin() } else { 0.0 };
    radial_glow(pt, c, Vec2::splat(30.0 + 4.0 * pulse), c1, (0.35 + 0.2 * pulse) * a);
    pt.circle_filled(c, 15.0, alpha(c1, a));
    pt.circle_stroke(c, 15.0, Stroke::new(1.5, alpha(c2, 0.6 * a)));
    let ink = alpha(Color32::from_rgb(0x14, 0x10, 0x08), a);
    if p.level == Level::You {
        pt.line_segment([c + Vec2::new(0.0, -7.0), c + Vec2::new(0.0, 2.5)], Stroke::new(3.0, ink));
        pt.circle_filled(c + Vec2::new(0.0, 7.0), 1.9, ink);
    } else {
        pt.line(vec![c + Vec2::new(-6.5, 0.5), c + Vec2::new(-2.0, 5.0), c + Vec2::new(7.0, -5.0)], Stroke::new(2.8, ink));
    }

    // Text: caps label, session name, project + hint.
    let x = rect.left() + 62.0;
    let maxw = rect.right() - 40.0 - x;
    let label = match p.level { Level::You => "NEEDS YOU", Level::Failed => "STOPPED EARLY", _ => "FINISHED" };
    pt.text(Pos2::new(x, rect.top() + 13.0), egui::Align2::LEFT_TOP, label, bold(10.5), alpha(c1, a));
    let name = ui.fonts_mut(|f| fit(f, &p.name, semibold(15.0), maxw));
    pt.text(Pos2::new(x, rect.top() + 28.0), egui::Align2::LEFT_TOP, name, semibold(15.0), alpha(*TEXT, a));
    let sub = if p.project.is_empty() { "Click to open".to_string() } else { format!("{}  ·  click to open", p.project) };
    let sub = ui.fonts_mut(|f| fit(f, &sub, egui::FontId::proportional(12.0), maxw));
    pt.text(Pos2::new(x, rect.top() + 50.0), egui::Align2::LEFT_TOP, sub, egui::FontId::proportional(12.0), alpha(*DIM, a));

    // Close button.
    let xc = close_rect.center();
    if close.hovered() { pt.circle_filled(xc, 10.0, white(0.08 * a)); }
    let xs = Stroke::new(1.6, alpha(if close.hovered() { *TEXT } else { *DIM }, a));
    pt.line_segment([xc + Vec2::new(-4.0, -4.0), xc + Vec2::new(4.0, 4.0)], xs);
    pt.line_segment([xc + Vec2::new(-4.0, 4.0), xc + Vec2::new(4.0, -4.0)], xs);

    // Time left: a thin bar along the bottom edge, in the state colour.
    let left = 1.0 - (age.as_secs_f32() / p.life.as_secs_f32()).clamp(0.0, 1.0);
    let bar = Rect::from_min_size(Pos2::new(rect.left() + r, rect.bottom() - 3.0), Vec2::new((rect.width() - 2.0 * r) * left, 2.0));
    pt.rect_filled(bar, 1.0, alpha(c1, 0.7 * a));

    if hovered { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    if close.clicked() { Some(false) } else if resp.clicked() { Some(true) } else { None }
}

/// Clip `s` with an ellipsis so it fits `maxw` points.
fn fit(f: &mut egui::epaint::FontsView<'_>, s: &str, font: egui::FontId, maxw: f32) -> String {
    let w = |t: &str, f: &mut egui::epaint::FontsView<'_>| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x;
    if w(s, f) <= maxw { return s.to_string(); }
    let mut chars: Vec<char> = s.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let t: String = chars.iter().collect::<String>().trim_end().to_string() + "…";
        if w(&t, f) <= maxw { return t; }
    }
    "…".into()
}

/// Bottom-right of the primary monitor's work area (above the taskbar), in points.
fn corner(ctx: &egui::Context, size: Vec2) -> Pos2 {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};
    let mut wa = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut _, 0); }
    let ppp = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() } as f32 / 96.0;
    let ppp = if ppp > 0.0 { ppp } else { ctx.input(|i| i.viewport().native_pixels_per_point).unwrap_or(1.0) };
    Pos2::new(wa.right as f32 / ppp - size.x - 6.0, wa.bottom as f32 / ppp - size.y - 6.0)
}

/// Windows 11: round the popup's corners and give it the system drop shadow (it's a borderless window).
fn round_corners() -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let title: Vec<u16> = TITLE.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() { return false; }
        let pref: i32 = DWMWCP_ROUND;
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const _ as *const _, 4);
    }
    true
}

/// --shot only: save what's on screen under the popup window (plus a margin for the shadow) as a PNG.
fn grab_window(path: &str) -> Result<(), String> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect};
    // The window sits off-screen in --shot (never over the user's windows), so a screen grab would be empty.
    if std::env::var_os("POPUP_SHOT_ONSCREEN").is_none() { return Err("popup view is not captured: it would have to pop up over your windows".into()); }
    let title: Vec<u16> = TITLE.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() { return Err("popup window not found".into()); }
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(hwnd, &mut r);
        let m = 16;
        let (x, y, w, h) = (r.left - m, r.top - m, r.right - r.left + 2 * m, r.bottom - r.top + 2 * m);
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp as _);
        BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w; bi.bmiHeader.biHeight = -h; bi.bmiHeader.biPlanes = 1; bi.bmiHeader.biBitCount = 32;
        let mut px = vec![0u8; (w * h * 4) as usize];
        GetDIBits(mem, bmp, 0, h as u32, px.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS);
        SelectObject(mem, old); DeleteObject(bmp as _); DeleteDC(mem); ReleaseDC(std::ptr::null_mut(), screen);
        let img: Vec<Color32> = px.chunks_exact(4).map(|c| Color32::from_rgb(c[2], c[1], c[0])).collect();
        crate::util::write_png(path, w as u32, h as u32, &img).map_err(|e| e.to_string())
    }
}

// ---------- sound ----------

/// A soft two-note marimba-ish chime, rising for "needs you", a single gentle note for "finished".
pub fn chime(level: Level) {
    static YOU: OnceLock<Vec<u8>> = OnceLock::new();
    static DONE: OnceLock<Vec<u8>> = OnceLock::new();
    // Low, quiet notes (the user found the old higher, louder chime harsh, 2026-11-19).
    let wav = if level == Level::You { YOU.get_or_init(|| synth(&[(392.0, 0.0), (523.25, 0.14)], 0.20)) }
              else { DONE.get_or_init(|| synth(&[(440.0, 0.0)], 0.14)) };
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    // The buffer is 'static, so async playback can keep reading it.
    unsafe { PlaySoundW(wav.as_ptr() as *const u16, std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT); }
}

/// 16-bit mono WAV of decaying sine notes (with a quiet octave partial) starting at the given offsets.
fn synth(notes: &[(f32, f32)], gain: f32) -> Vec<u8> {
    let rate = 44_100u32;
    let len = 1.1f32;
    let n = (rate as f32 * len) as usize;
    let mut s = vec![0f32; n];
    for &(f, off) in notes {
        let start = (off * rate as f32) as usize;
        for i in start..n {
            let t = (i - start) as f32 / rate as f32;
            // Slow, smooth attack (no click) and a gentle fade; pure sine, no bright overtone.
            let attack = (t / 0.025).min(1.0);
            let attack = attack * attack * (3.0 - 2.0 * attack);
            let env = attack * (-t * 4.5).exp();
            let w = std::f32::consts::TAU * f * t;
            s[i] += env * w.sin();
        }
    }
    let tail = (0.15 * rate as f32) as usize;
    for i in 0..tail { s[n - tail + i] *= 1.0 - i as f32 / tail as f32; }
    let peak = s.iter().fold(0f32, |m, v| m.max(v.abs())).max(1e-6);
    let data: Vec<u8> = s.iter().flat_map(|v| (((v / peak) * gain * 32767.0) as i16).to_le_bytes()).collect();
    let mut w = Vec::with_capacity(44 + data.len());
    w.extend_from_slice(b"RIFF"); w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes()); w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes()); w.extend_from_slice(&1u16.to_le_bytes()); w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes()); w.extend_from_slice(&(rate * 2).to_le_bytes()); w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes()); w.extend_from_slice(b"data"); w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}
