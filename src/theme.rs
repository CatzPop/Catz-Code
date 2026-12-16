// Colour themes (Settings > General > Theme). Every palette name in `ui` (TEXT, ACCENT, PANEL...) is a `Tone`: a slot looked up
// in the theme picked now, so a switch recolours the whole app on the next frame. Dark themes only: the white-alpha overlays,
// `LINE`/`LINE2` and the black pane ground (`PANE_FILL`, a dated user choice) assume a dark ground and stay the same in every theme.
use eframe::egui::{self, Color32};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// A palette colour: the same name in every theme, its value from the current theme. Converts to `Color32` (`Into`, or `*TONE`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Tone(pub usize);

impl std::ops::Deref for Tone { type Target = Color32; fn deref(&self) -> &Color32 { &THEMES[current()].c[self.0] } }
impl From<Tone> for Color32 { fn from(t: Tone) -> Color32 { *t } }

pub const BG: usize = 0; pub const PANEL: usize = 1; pub const PANEL2: usize = 2; pub const PANEL3: usize = 3; pub const HOVER: usize = 4;
pub const TEXT: usize = 5; pub const DIM: usize = 6; pub const DIM2: usize = 7; pub const ACCENT: usize = 8; pub const ACCENT2: usize = 9;
/// Dark text drawn on the accent (primary buttons, chips that are on).
pub const ON_ACCENT: usize = 10;
const N: usize = 11;

pub struct Theme { pub key: &'static str, pub name: &'static str, pub c: [Color32; N] }

const fn rgb(x: u32) -> Color32 { Color32::from_rgb((x >> 16) as u8, (x >> 8) as u8, x as u8) }

/// One theme: ground and panels, hover fill, text (bright, dim, dimmer), accent pair, text on the accent. Status colours
/// (needs you / working / done / ok / failed) are plain constants in `ui`: the same hue in every theme.
const fn theme(key: &'static str, name: &'static str, ground: [u32; 5], text: [u32; 3], accent: [u32; 3]) -> Theme {
    Theme { key, name, c: [rgb(ground[0]), rgb(ground[1]), rgb(ground[2]), rgb(ground[3]), rgb(ground[4]), rgb(text[0]), rgb(text[1]), rgb(text[2]),
        rgb(accent[0]), rgb(accent[1]), rgb(accent[2])] }
}

pub static THEMES: [Theme; 7] = [
    theme("catz", "Catz", [0x0b0d12, 0x14171f, 0x1b1f2a, 0x222735, 0x2b3142], [0xeceef3, 0x8b93a7, 0x646c80], [0xe07a55, 0xf3a35c, 0x1d0f08]),
    theme("midnight", "Midnight", [0x080b16, 0x101627, 0x162033, 0x1d2a42, 0x263655], [0xe8edf8, 0x8a97b4, 0x5f6b88], [0x6f8dff, 0x9fb6ff, 0x0a1030]),
    theme("forest", "Forest", [0x090f0c, 0x111a15, 0x17231c, 0x1e2d25, 0x273a30], [0xe7f0ea, 0x8aa094, 0x617468], [0x4fbf87, 0x93dbb0, 0x05200f]),
    theme("grape", "Grape", [0x0d0a14, 0x17121f, 0x1f182a, 0x282036, 0x332944], [0xefeaf6, 0x9a8fb0, 0x6e6484], [0xa77bff, 0xd2aaff, 0x1b0b33]),
    theme("rose", "Rose", [0x120a0e, 0x1d1218, 0x26171f, 0x301d28, 0x3c2432], [0xf6eaef, 0xb08f9c, 0x846470], [0xe8698f, 0xf7a1b9, 0x2e0815]),
    theme("tealgold", "Teal & gold", [0x071114, 0x0e1b1f, 0x13252a, 0x1a2f35, 0x223c44], [0xe6f1f1, 0x86a2a5, 0x5e7a7d], [0xc9a45c, 0xe3c98e, 0x231904]),
    theme("graphite", "Graphite", [0x0c0c0d, 0x161617, 0x1e1e20, 0x27272a, 0x323236], [0xededee, 0x96969c, 0x6a6a70], [0x7d8799, 0xa4adbd, 0x0e1014]),
];

static CUR: AtomicUsize = AtomicUsize::new(0);
/// The theme egui's visuals were last made from (`sync`).
static APPLIED: AtomicUsize = AtomicUsize::new(0);

pub fn current() -> usize { CUR.load(Relaxed).min(THEMES.len() - 1) }
/// The theme saved under `key` in ui-prefs (unknown or empty = the default).
pub fn index_of(key: &str) -> usize { THEMES.iter().position(|t| t.key == key).unwrap_or(0) }
/// Pick a theme; the palette changes at once, egui's own widgets on the next `sync`.
pub fn select(i: usize) { CUR.store(i.min(THEMES.len() - 1), Relaxed); }
/// Once a frame: restyle egui's widgets if the theme changed since they were last styled. True = it changed (drop cached colours).
pub fn sync(ctx: &egui::Context) -> bool {
    let c = current();
    let changed = APPLIED.swap(c, Relaxed) != c;
    if changed { apply_visuals(ctx); ctx.request_repaint(); }
    changed
}

/// egui's own widget colours (windows, inputs, selection, combo boxes) from the current theme.
pub fn apply_visuals(ctx: &egui::Context) {
    use crate::ui;
    let mut v = egui::Visuals::dark();
    v.panel_fill = *ui::PANEL;
    v.window_fill = *ui::PANEL2;
    v.extreme_bg_color = Color32::from_rgba_unmultiplied(0, 0, 0, 64); // inputs: rgba(0,0,0,.25) like the web
    v.faint_bg_color = *ui::PANEL2;
    v.code_bg_color = *ui::PANEL3;
    v.hyperlink_color = ui::BUSY;
    v.selection.bg_fill = ui::ACCENT.gamma_multiply(0.45);
    v.selection.stroke = egui::Stroke::new(1.0, ui::ACCENT);
    v.override_text_color = Some(*ui::TEXT);
    v.window_corner_radius = egui::CornerRadius::same(12);
    v.window_stroke = egui::Stroke::new(1.0, ui::LINE);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = egui::CornerRadius::same(7);
    }
    v.widgets.inactive.weak_bg_fill = *ui::PANEL3;
    v.widgets.inactive.bg_fill = *ui::PANEL3;
    v.widgets.hovered.weak_bg_fill = *ui::HOVER;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, ui::LINE);
    ctx.set_visuals(v);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_theme_keeps_the_old_palette() {
        let c = &THEMES[0].c;
        assert_eq!(THEMES[0].key, "catz");
        assert_eq!((c[BG], c[TEXT], c[ACCENT], c[ACCENT2], c[ON_ACCENT], c[HOVER]), (rgb(0x0b0d12), rgb(0xeceef3), rgb(0xe07a55), rgb(0xf3a35c), rgb(0x1d0f08), rgb(0x2b3142)));
    }
    #[test]
    fn keys_are_unique() {
        for (i, a) in THEMES.iter().enumerate() { for b in &THEMES[i + 1..] { assert_ne!(a.key, b.key); } }
    }
}
