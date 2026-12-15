// Home view, right panel, "Terminal" tab (board step 80): paints a `term::Session` on a fixed cell grid, a strip of the project's
// terminals (new / close / pick), mouse selection + copy, wheel scrollback, and turns egui key / text / paste events into bytes
// through the step-78 encoder while the grid has focus. Nothing here touches a process or the backend: open / close / select go
// out as `HomeAction`s (step 81 connects them); until then the tab shows canned sessions (`--shot --demo term`).
// The session is only read (under its lock, copied out first) and repainted by its own `repaint` callback: no timers here.
use crate::home_layout::HomeAction;
use crate::look::{self, Btn};
use crate::term::{Key as TKey, Mods as TMods, MouseButton, MouseKind, Session};
use crate::ui::{DIM, DIM2, PANEL2, PANEL3, TEXT};
use eframe::egui::{self, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, Vec2};
use std::collections::HashMap;

pub const FONT_SIZE: f32 = 13.0;
pub const BG: Color32 = Color32::from_rgb(0x0c, 0x0e, 0x13);
pub const FG: Color32 = Color32::from_rgb(0xd7, 0xdb, 0xe3);
const SELECT: Color32 = Color32::from_rgb(0x78, 0xaa, 0xff);
pub const PAD: f32 = 8.0;
const ANSI: [(u8, u8, u8); 16] = [
    (0x3b, 0x41, 0x4d), (0xe0, 0x6c, 0x75), (0x98, 0xc3, 0x79), (0xe5, 0xc0, 0x7b), (0x61, 0xaf, 0xef), (0xc6, 0x78, 0xdd), (0x56, 0xb6, 0xc2), (0xab, 0xb2, 0xbf),
    (0x5c, 0x63, 0x70), (0xff, 0x7b, 0x86), (0xa9, 0xdd, 0x8a), (0xf0, 0xd0, 0x8c), (0x7c, 0xc0, 0xff), (0xd6, 0x8a, 0xee), (0x6c, 0xd0, 0xdc), (0xff, 0xff, 0xff),
];

// ---------- state the home view keeps
/// One terminal of a project. `session` is the shared handle (cheap to clone); step 81 builds these from the backend's sessions.
#[derive(Clone)]
pub struct TermItem { pub id: String, pub project: String, pub title: String, pub session: Session,
    /// The chat that runs its commands in this terminal (its Commands tab shows it live); None for a terminal the user opened.
    pub chat: Option<String> }

/// What the Terminal tab needs between frames. `items` is replaced by whoever owns the sessions; the view state is kept per id.
#[derive(Clone, Default)]
pub struct TermsUi {
    pub items: Vec<TermItem>,
    /// The terminal shown (when it isn't one of the project's, the first of the project is).
    pub sel: Option<String>,
    views: HashMap<String, ViewState>,
}
impl std::fmt::Debug for TermsUi { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("TermsUi").field("items", &self.items.len()).field("sel", &self.sel).finish() } }

/// A selection corner: (row in live-screen coordinates, so it follows the text when scrolled, column).
type Corner = (i64, u16);

#[derive(Clone, Default)]
struct ViewState {
    /// The size this view last gave the session, and when: the same terminal drawn in a second pane of another size keeps this
    /// one's size instead of resizing the shell back and forth every frame.
    sized: Option<(u16, u16, std::time::Instant)>,
    anchor: Option<Corner>,
    sel: Option<(Corner, Corner)>,
    /// A press started in the grid and the button is still down.
    down: bool,
    /// That press went to the application (mouse tracking on) instead of selecting.
    app: bool,
    last_cell: Option<(u16, u16)>,
    /// Wheel remainder in rows.
    wheel: f32,
}

// ---------- pure helpers (tested below)
pub fn idx_rgb(i: u8) -> Color32 {
    match i {
        0..=15 => { let (r, g, b) = ANSI[i as usize]; Color32::from_rgb(r, g, b) }
        16..=231 => { let n = i - 16; let lv = |v: u8| if v == 0 { 0 } else { 55 + v * 40 }; Color32::from_rgb(lv(n / 36), lv(n / 6 % 6), lv(n % 6)) }
        _ => { let g = 8 + (i - 232) * 10; Color32::from_rgb(g, g, g) }
    }
}

fn color_of(c: vt100::Color, default: Color32, bright: bool) -> Color32 {
    match c { vt100::Color::Default => default, vt100::Color::Idx(i) => idx_rgb(if bright && i < 8 { i + 8 } else { i }), vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b) }
}

/// (text colour, background when not the panel's) of one cell: bold brightens the 8 basic colours, dim fades, inverse swaps.
fn cell_colors(c: &vt100::Cell) -> (Color32, Option<Color32>) {
    let mut fg = color_of(c.fgcolor(), FG, c.bold());
    let mut bg = match c.bgcolor() { vt100::Color::Default => None, o => Some(color_of(o, BG, false)) };
    if c.inverse() { let f = fg; fg = bg.unwrap_or(BG); bg = Some(f); }
    if c.dim() { fg = look::alpha(fg, 0.6); }
    (fg, bg)
}

/// The selection as (start_row, start_col, end_row, end_col exclusive) on the screen as shown at scrollback `offset`, clipped to it.
fn visible_span(sel: (Corner, Corner), offset: usize, rows: u16, cols: u16) -> Option<(u16, u16, u16, u16)> {
    let (a, b) = if sel.0 <= sel.1 { (sel.0, sel.1) } else { (sel.1, sel.0) };
    let (ra, rb) = (a.0 + offset as i64, b.0 + offset as i64);
    if rb < 0 || ra >= rows as i64 { return None; }
    let (sr, sc) = if ra < 0 { (0, 0) } else { (ra as u16, a.1.min(cols)) };
    let (er, ec) = if rb >= rows as i64 { (rows - 1, cols) } else { (rb as u16, (b.1 + 1).min(cols)) };
    Some((sr, sc, er, ec))
}

/// Box-drawing characters as (left, right, up, down) line weights, 0 = none, 1 = light, 2 = heavy / double. The font's own glyphs leave gaps
/// between rows (the row is taller than the glyph), so these are drawn as lines from the cell's centre to its edges. Rounded corners come out square.
fn box_segments(ch: &str) -> Option<[u8; 4]> {
    let mut it = ch.chars();
    let c = it.next()?;
    if it.next().is_some() { return None; }
    Some(match c {
        '─' => [1, 1, 0, 0], '━' | '═' => [2, 2, 0, 0], '│' => [0, 0, 1, 1], '┃' | '║' => [0, 0, 2, 2],
        '┌' | '╭' => [0, 1, 0, 1], '┏' | '╔' => [0, 2, 0, 2], '┐' | '╮' => [1, 0, 0, 1], '┓' | '╗' => [2, 0, 0, 2],
        '└' | '╰' => [0, 1, 1, 0], '┗' | '╚' => [0, 2, 2, 0], '┘' | '╯' => [1, 0, 1, 0], '┛' | '╝' => [2, 0, 2, 0],
        '├' => [0, 1, 1, 1], '┣' | '╠' => [0, 2, 2, 2], '┤' => [1, 0, 1, 1], '┫' | '╣' => [2, 0, 2, 2],
        '┬' => [1, 1, 0, 1], '┳' | '╦' => [2, 2, 0, 2], '┴' => [1, 1, 1, 0], '┻' | '╩' => [2, 2, 2, 0],
        '┼' => [1, 1, 1, 1], '╋' | '╬' => [2, 2, 2, 2],
        _ => return None,
    })
}

// ---------- input
#[derive(Clone, Debug, PartialEq)]
pub enum TermInput { Key(TKey, TMods), Text(String), Paste(String), Copy }

fn map_key(key: egui::Key, m: egui::Modifiers) -> Option<TermInput> {
    use egui::Key as K;
    let mods = TMods { ctrl: m.ctrl, alt: m.alt, shift: m.shift };
    let k = |k: TKey| Some(TermInput::Key(k, mods));
    let f = match key { K::F1 => 1, K::F2 => 2, K::F3 => 3, K::F4 => 4, K::F5 => 5, K::F6 => 6, K::F7 => 7, K::F8 => 8, K::F9 => 9, K::F10 => 10, K::F11 => 11, K::F12 => 12, K::F13 => 13, K::F14 => 14, K::F15 => 15, K::F16 => 16, K::F17 => 17, K::F18 => 18, K::F19 => 19, K::F20 => 20, _ => 0 };
    if f > 0 { return k(TKey::F(f)); }
    match key {
        K::Enter => return k(TKey::Enter), K::Tab => return k(TKey::Tab), K::Backspace => return k(TKey::Backspace), K::Escape => return k(TKey::Escape),
        K::ArrowUp => return k(TKey::Up), K::ArrowDown => return k(TKey::Down), K::ArrowLeft => return k(TKey::Left), K::ArrowRight => return k(TKey::Right),
        K::Home => return k(TKey::Home), K::End => return k(TKey::End), K::PageUp => return k(TKey::PageUp), K::PageDown => return k(TKey::PageDown),
        K::Insert => return k(TKey::Insert), K::Delete => return k(TKey::Delete),
        _ => {}
    }
    // Plain characters arrive as Text events; only Ctrl / Alt combinations need the key itself. Ctrl+Alt is AltGr (Text covers it).
    if !(m.ctrl || m.alt) || (m.ctrl && m.alt) { return None; }
    if m.ctrl && m.shift && key == K::C { return Some(TermInput::Copy); }
    let name = if key == K::Space { " " } else { key.symbol_or_name() };
    let mut it = name.chars();
    let (c, rest) = (it.next()?, it.next());
    if rest.is_some() { return None; }
    if c.is_ascii_alphabetic() { return Some(TermInput::Key(TKey::Char(if m.shift { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }), mods)); }
    if m.shift { return None; }
    let ok = if m.ctrl { c.is_ascii_digit() || " []\\/".contains(c) } else { c.is_ascii_graphic() || c == ' ' };
    ok.then(|| TermInput::Key(TKey::Char(c), mods))
}

/// egui events -> what to send. `cur` = the modifiers held now (egui-winit sends Text for Alt+letter too: that one is the Key event's).
/// Ctrl+C / Ctrl+X arrive as Copy / Cut events: they go to the shell (Ctrl+Shift+C copies the selection).
pub fn translate(events: &[egui::Event], cur: egui::Modifiers) -> Vec<TermInput> {
    let mut out = Vec::new();
    for e in events {
        match e {
            egui::Event::Text(t) | egui::Event::Ime(egui::ImeEvent::Commit(t)) => { if !t.is_empty() && !(cur.alt && !cur.ctrl) && !t.chars().any(|c| c.is_control()) { out.push(TermInput::Text(t.clone())); } }
            egui::Event::Paste(t) => out.push(TermInput::Paste(t.clone())),
            egui::Event::Copy => out.push(TermInput::Key(TKey::Char('c'), TMods::CTRL)),
            egui::Event::Cut => out.push(TermInput::Key(TKey::Char('x'), TMods::CTRL)),
            egui::Event::Key { key, pressed: true, modifiers, .. } => { if let Some(i) = map_key(*key, *modifiers) { out.push(i); } }
            _ => {}
        }
    }
    out
}

// ---------- the focus flag the app's global shortcuts check (Esc, Ctrl+N, J / K, "/" must reach the shell instead)
fn focus_key() -> Id { Id::new("term-focused-id") }
/// True while a terminal grid has keyboard focus.
pub fn focused(ctx: &egui::Context) -> bool {
    let f = ctx.memory(|m| m.focused());
    f.is_some() && f == ctx.data(|d| d.get_temp::<Id>(focus_key()))
}

// ---------- painting
/// The tab: strip of terminals + the selected one's grid filling the rest of `ui`. Returns what the user did.
pub fn show(ui: &mut egui::Ui, t: &mut TermsUi, project: &str, project_name: &str) -> Vec<HomeAction> {
    let mut out = Vec::new();
    let mine: Vec<usize> = t.items.iter().enumerate().filter(|(_, i)| i.project == project).map(|(n, _)| n).collect();
    let sel = mine.iter().copied().find(|&n| Some(&t.items[n].id) == t.sel.as_ref()).or(mine.first().copied());
    ui.horizontal_wrapped(|ui| {
        for &n in &mine {
            let it = &t.items[n];
            let mut label = if it.title.is_empty() { "terminal".to_string() } else { it.title.clone() };
            if label.chars().count() > 22 { label = label.chars().take(21).collect::<String>() + "…"; }
            if it.chat.is_some() { label.push_str(" · chat"); }
            if !it.session.alive() { label.push_str(" (exited)"); }
            let tip = if it.chat.is_some() { format!("{}\nThis chat runs its commands here; it is also on the chat's Commands tab.", it.title) } else { it.title.clone() };
            if look::seg_item(ui, &label, Some(n) == sel, None).on_hover_text(tip).clicked() { out.push(HomeAction::SelectTerm(it.id.clone())); }
            if look::button(ui, "✕", Btn::Ghost, true).on_hover_text("Close this terminal").clicked() { out.push(HomeAction::CloseTerm(it.id.clone())); }
            ui.add_space(4.0);
        }
        if look::button(ui, "+ New terminal", Btn::Normal, true).on_hover_text(format!("A shell in {project_name}'s folder")).clicked() { out.push(HomeAction::NewTerm { project: project.to_string() }); }
    });
    ui.add_space(6.0);
    let Some(n) = sel else {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| { ui.label(egui::RichText::new(format!("No terminals open in {project_name}.")).size(13.0).color(DIM)); ui.label(egui::RichText::new("Open one with “+ New terminal”.").size(12.0).color(DIM2)); });
        return out;
    };
    let TermsUi { items, views, .. } = t;
    let item = &items[n];
    grid(ui, item, views.entry(item.id.clone()).or_default());
    out
}

/// The Commands tab of a chat that runs its commands in its own terminal: that terminal's grid (typing and Ctrl+C work like in the Terminal
/// tab) under a one-line caption, filling the rest of `ui`. False (nothing drawn) when the chat has no terminal.
pub fn show_chat(ui: &mut egui::Ui, t: &mut TermsUi, chat: &str, title: &str) -> bool {
    let Some(n) = t.items.iter().position(|i| i.chat.as_deref() == Some(chat)) else { return false };
    ui.label(egui::RichText::new(format!("{title}  ·  this chat's terminal, live (click it to type or press Ctrl+C)")).size(11.0).color(DIM2));
    ui.add_space(4.0);
    let TermsUi { items, views, .. } = t;
    let item = &items[n];
    grid(ui, item, views.entry(item.id.clone()).or_default());
    true
}

/// A small button laid over the grid (right edge at `right`, top at `top`). Returns its rect + response; paint it after the grid with `paint_chip`.
fn chip(ui: &egui::Ui, id: Id, right: f32, top: f32, text: &str) -> (Rect, egui::Response, std::sync::Arc<egui::Galley>) {
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(12.0), *TEXT);
    let rect = Rect::from_min_size(Pos2::new(right - g.size().x - 18.0, top), g.size() + Vec2::new(18.0, 10.0));
    let r = ui.interact(rect, id, Sense::click());
    (rect, r, g)
}
fn paint_chip(ui: &egui::Ui, c: &(Rect, egui::Response, std::sync::Arc<egui::Galley>)) {
    let p = ui.painter();
    p.rect(c.0, 7.0, if c.1.hovered() { PANEL3 } else { PANEL2 }, Stroke::new(1.0, look::white(0.12)), egui::StrokeKind::Inside);
    p.galley(c.0.center() - c.2.size() / 2.0, c.2.clone(), *TEXT);
    if c.1.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
}

/// What `grid` copies out of the session under its lock (so painting never holds it).
struct Snap { cells: Vec<Option<vt100::Cell>>, cursor: (u16, u16), hide_cursor: bool, offset: usize, scrollback_len: usize, selection: Option<String> }

fn grid(ui: &mut egui::Ui, item: &TermItem, vs: &mut ViewState) {
    let s = &item.session;
    let ctx = ui.ctx().clone();
    let font = FontId::monospace(FONT_SIZE);
    let probe = ui.painter().layout_no_wrap("M".repeat(16), font.clone(), FG);
    let (cw, rh) = (probe.size().x / 16.0, probe.size().y.ceil().max(8.0));
    let area = ui.available_rect_before_wrap();
    if area.width() < cw * 3.0 + 2.0 * PAD || area.height() < rh + 2.0 * PAD { return; }
    ui.allocate_rect(area, Sense::hover());
    let inner = area.shrink(PAD);
    let (cols, rows) = (((inner.width() / cw).floor() as u16).max(2), ((inner.height() / rh).floor() as u16).max(1));
    let (cols, rows) = match vs.sized { Some((c, r, at)) if (c, r) != (cols, rows) && at.elapsed() < std::time::Duration::from_millis(300) => { ctx.request_repaint_after(std::time::Duration::from_millis(320)); (c, r) } _ => { vs.sized = Some((cols, rows, std::time::Instant::now())); (cols, rows) } };
    s.resize(cols, rows); // no-op while the size is the same
    let origin = inner.min;
    let id = Id::new(("term-grid", &item.id));
    let resp = ui.interact(area, id, Sense::click_and_drag());
    let alive = s.alive();

    // Chips on top of the grid, created before the mouse code so a click on one never starts a selection.
    let have_sel = vs.sel.is_some();
    let copy_chip = have_sel.then(|| chip(ui, id.with("copy"), area.right() - 10.0, area.top() + 10.0, "Copy"));
    let live_chip = (s.scrollback() > 0).then(|| chip(ui, id.with("live"), area.right() - 10.0, area.bottom() - 10.0 - 26.0, "▼ Back to live"));
    let mut copy = copy_chip.as_ref().is_some_and(|c| c.1.clicked());
    if live_chip.as_ref().is_some_and(|c| c.1.clicked()) { s.set_scrollback(0); }

    // Focus + keyboard.
    if resp.clicked() || resp.drag_started() || (resp.hovered() && ui.input(|i| i.pointer.primary_pressed())) { resp.request_focus(); }
    let focused_now = resp.has_focus();
    if focused_now {
        ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
        ctx.data_mut(|d| d.insert_temp(focus_key(), id));
        let (events, mods) = ui.input(|i| (i.events.clone(), i.modifiers));
        for inp in translate(&events, mods) {
            match inp {
                TermInput::Key(k, m) => { s.send_key(k, m); vs.sel = None; vs.anchor = None; }
                TermInput::Text(t) => { s.send(t.as_bytes()); vs.sel = None; vs.anchor = None; }
                TermInput::Paste(t) => { s.paste(&t); vs.sel = None; vs.anchor = None; }
                TermInput::Copy => copy = true,
            }
        }
    }

    // Mouse: the application's own (Claude's screen tracks the wheel and clicks), else selection and scrollback. Shift forces ours.
    let cell_at = |p: Pos2| ((((p.x - origin.x) / cw).floor().max(0.0) as u16).min(cols - 1), (((p.y - origin.y) / rh).floor().max(0.0) as u16).min(rows - 1));
    let (pressed, released, down, pos, shift, wheel) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released(), i.pointer.primary_down(), i.pointer.interact_pos(), i.modifiers.shift, i.smooth_scroll_delta.y));
    let offset = s.scrollback();
    if let Some(p) = pos {
        if pressed && resp.hovered() {
            let (c, r) = cell_at(p);
            vs.down = true; vs.last_cell = Some((c, r)); vs.app = s.modes().mouse && !shift;
            if vs.app { s.send_mouse(Some(MouseButton::Left), MouseKind::Press, c, r, TMods::NONE); } else { vs.sel = None; vs.anchor = Some((r as i64 - offset as i64, c)); }
        } else if vs.down && down {
            let (c, r) = cell_at(p);
            if vs.last_cell != Some((c, r)) {
                vs.last_cell = Some((c, r));
                if vs.app { s.send_mouse(Some(MouseButton::Left), MouseKind::Move, c, r, TMods::NONE); }
                else if let Some(a) = vs.anchor { let head = (r as i64 - offset as i64, c); vs.sel = (head != a).then_some((a, head)); }
            }
        }
        if released && vs.down {
            vs.down = false;
            if vs.app { let (c, r) = cell_at(p); s.send_mouse(Some(MouseButton::Left), MouseKind::Release, c, r, TMods::NONE); }
        }
    } else if released { vs.down = false; }
    if resp.hovered() && wheel != 0.0 {
        vs.wheel += wheel / rh;
        let lines = vs.wheel.trunc() as i32;
        vs.wheel -= lines as f32;
        for _ in 0..lines.unsigned_abs() {
            let up = lines > 0;
            let (c, r) = pos.map_or((0, 0), cell_at);
            if s.send_mouse(Some(if up { MouseButton::WheelUp } else { MouseButton::WheelDown }), MouseKind::Press, c, r, TMods::NONE) { continue; }
            let now = s.scrollback();
            s.set_scrollback(if up { now + 1 } else { now.saturating_sub(1) });
        }
    }

    // Copy out what we paint (and the selected text) under one short lock.
    let sel_span = vs.sel.and_then(|sel| visible_span(sel, s.scrollback(), rows, cols));
    let snap = s.with_screen(|sc| Snap {
        cells: (0..rows).flat_map(|r| (0..cols).map(move |c| (r, c))).map(|(r, c)| sc.cell(r, c).cloned()).collect(),
        cursor: sc.cursor_position(), hide_cursor: sc.hide_cursor(), offset: sc.scrollback(), scrollback_len: sc.scrollback_len(),
        selection: copy.then(|| sel_span.map(|(sr, sc0, er, ec)| sc.contents_between(sr, sc0, er, ec))).flatten(),
    });
    if let Some(text) = snap.selection.filter(|t| !t.is_empty()) { ctx.copy_text(text); }

    let p = ui.painter().with_clip_rect(area);
    p.rect_filled(area, 8.0, crate::ui::WELL_FILL);
    let at = |c: u16, r: u16| Pos2::new(origin.x + c as f32 * cw, origin.y + r as f32 * rh);
    let cell = |r: u16, c: u16| snap.cells[r as usize * cols as usize + c as usize].as_ref();
    for r in 0..rows {
        // Backgrounds as runs of one colour.
        let (mut start, mut cur): (u16, Option<Color32>) = (0, None);
        for c in 0..=cols {
            let bg = if c < cols { cell(r, c).and_then(|x| cell_colors(x).1) } else { None };
            if bg != cur || c == cols {
                if let Some(col) = cur { p.rect_filled(Rect::from_min_max(at(start, r), at(c, r) + Vec2::new(0.0, rh)), 0.0, col); }
                start = c; cur = bg;
            }
        }
    }
    if let Some((sr, sc, er, ec)) = sel_span {
        for r in sr..=er {
            let (c0, c1) = (if r == sr { sc } else { 0 }, if r == er { ec } else { cols });
            if c1 > c0 { p.rect_filled(Rect::from_min_max(at(c0, r), at(c1, r) + Vec2::new(0.0, rh)), 0.0, look::alpha(SELECT, 0.32)); }
        }
    }
    for r in 0..rows {
        for c in 0..cols {
            let Some(x) = cell(r, c) else { continue };
            if x.is_wide_continuation() { continue; }
            let (fg, _) = cell_colors(x);
            let ch = x.contents();
            if let Some(w) = box_segments(ch) {
                let (o, ctr) = (at(c, r), at(c, r) + Vec2::new(cw / 2.0, rh / 2.0).floor());
                for (n, end) in [Pos2::new(o.x, ctr.y), Pos2::new(o.x + cw, ctr.y), Pos2::new(ctr.x, o.y), Pos2::new(ctr.x, o.y + rh)].into_iter().enumerate() {
                    if w[n] > 0 { p.line_segment([ctr, end], Stroke::new(if w[n] == 2 { 2.0 } else { 1.0 }, fg)); }
                }
                continue;
            }
            if !ch.is_empty() && ch != " " { p.text(at(c, r), egui::Align2::LEFT_TOP, ch, font.clone(), fg); }
            if x.underline() { let w = if x.is_wide() { 2.0 } else { 1.0 } * cw; let y = at(c, r).y + rh - 1.5; p.line_segment([Pos2::new(at(c, r).x, y), Pos2::new(at(c, r).x + w, y)], Stroke::new(1.0, fg)); }
        }
    }
    if alive && !snap.hide_cursor && snap.offset == 0 {
        let (cr, cc) = (snap.cursor.0.min(rows - 1), snap.cursor.1.min(cols - 1));
        let wide = cell(cr, cc).is_some_and(|x| x.is_wide());
        let rect = Rect::from_min_size(at(cc, cr), Vec2::new(cw * if wide { 2.0 } else { 1.0 }, rh));
        if focused_now {
            p.rect_filled(rect, 0.0, look::alpha(FG, 0.85));
            if let Some(x) = cell(cr, cc) { let ch = x.contents(); if !ch.is_empty() && ch != " " { p.text(rect.min, egui::Align2::LEFT_TOP, ch, font.clone(), BG); } }
        } else { p.rect_stroke(rect.shrink(0.5), 0.0, Stroke::new(1.0, look::alpha(FG, 0.7)), egui::StrokeKind::Inside); }
    }
    if !alive {
        let msg = match s.exit_code() { Some(c) => format!("The shell exited (code {c}). Close this tab with ✕."), None => "The shell ended. Close this tab with ✕.".to_string() };
        let g = ui.painter().layout_no_wrap(msg, FontId::proportional(12.0), *DIM);
        let r = Rect::from_min_size(Pos2::new(area.left() + 10.0, area.bottom() - g.size().y - 16.0), g.size() + Vec2::new(16.0, 8.0));
        p.rect_filled(r, 6.0, look::alpha(*PANEL2, 0.92));
        p.galley(r.min + Vec2::new(8.0, 4.0), g, *DIM);
    }
    if snap.offset > 0 { let g = ui.painter().layout_no_wrap(format!("{} / {} lines up", snap.offset, snap.scrollback_len), FontId::proportional(11.0), *DIM2); p.galley(Pos2::new(area.left() + 12.0, area.top() + 4.0), g, *DIM2); }
    p.rect_stroke(area, 8.0, Stroke::new(1.0, if focused_now { look::alpha(SELECT, 0.55) } else { look::white(0.07) }), egui::StrokeKind::Inside);
    if resp.hovered() { ctx.set_cursor_icon(egui::CursorIcon::Text); }
    for c in [&copy_chip, &live_chip].into_iter().flatten() { paint_chip(ui, c); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers};

    fn key(k: Key, m: Modifiers) -> Event { Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: m } }
    const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };
    const ALT: Modifiers = Modifiers { alt: true, ctrl: false, shift: false, mac_cmd: false, command: false };
    const CTRL_SHIFT: Modifiers = Modifiers { alt: false, ctrl: true, shift: true, mac_cmd: false, command: true };
    const ALTGR: Modifiers = Modifiers { alt: true, ctrl: true, shift: false, mac_cmd: false, command: true };

    #[test]
    fn special_keys_keep_their_modifiers() {
        let sh = Modifiers { shift: true, ..Modifiers::NONE };
        assert_eq!(translate(&[key(Key::Enter, Modifiers::NONE), key(Key::ArrowUp, sh), key(Key::Tab, Modifiers::NONE), key(Key::Escape, Modifiers::NONE), key(Key::F5, Modifiers::NONE)], Modifiers::NONE),
            vec![TermInput::Key(TKey::Enter, TMods::NONE), TermInput::Key(TKey::Up, TMods::SHIFT), TermInput::Key(TKey::Tab, TMods::NONE), TermInput::Key(TKey::Escape, TMods::NONE), TermInput::Key(TKey::F(5), TMods::NONE)]);
    }

    #[test]
    fn text_passes_but_not_alt_letters_twice() {
        assert_eq!(translate(&[Event::Text("é".into())], Modifiers::NONE), vec![TermInput::Text("é".into())]);
        // Alt+b: egui-winit sends the Key and a Text "b"; only the Key counts.
        assert_eq!(translate(&[key(Key::B, ALT), Event::Text("b".into())], ALT), vec![TermInput::Key(TKey::Char('b'), TMods::ALT)]);
        // AltGr (Ctrl+Alt) types through Text only.
        assert_eq!(translate(&[key(Key::Q, ALTGR), Event::Text("@".into())], ALTGR), vec![TermInput::Text("@".into())]);
        assert!(translate(&[Event::Text("\u{7f}".into())], Modifiers::NONE).is_empty());
    }

    #[test]
    fn ctrl_c_goes_to_the_shell_and_ctrl_shift_c_copies() {
        assert_eq!(translate(&[Event::Copy], CTRL), vec![TermInput::Key(TKey::Char('c'), TMods::CTRL)]);
        assert_eq!(translate(&[Event::Cut], CTRL), vec![TermInput::Key(TKey::Char('x'), TMods::CTRL)]);
        assert_eq!(translate(&[key(Key::C, CTRL_SHIFT)], CTRL_SHIFT), vec![TermInput::Copy]);
        assert_eq!(translate(&[key(Key::L, CTRL)], CTRL), vec![TermInput::Key(TKey::Char('l'), TMods::CTRL)]);
        assert_eq!(translate(&[key(Key::Space, CTRL)], CTRL), vec![TermInput::Key(TKey::Char(' '), TMods::CTRL)]);
        assert_eq!(translate(&[Event::Paste("a b".into())], Modifiers::NONE), vec![TermInput::Paste("a b".into())]);
        assert!(translate(&[key(Key::A, Modifiers::NONE), Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: CTRL }], Modifiers::NONE).is_empty());
    }

    #[test]
    fn box_characters_are_lines() {
        assert_eq!(box_segments("┼"), Some([1, 1, 1, 1]));
        assert_eq!(box_segments("╭"), Some([0, 1, 0, 1]));
        assert_eq!(box_segments("a"), None);
        assert_eq!(box_segments("│x"), None);
    }

    #[test]
    fn palette() {
        assert_eq!(idx_rgb(1), Color32::from_rgb(0xe0, 0x6c, 0x75));
        assert_eq!(idx_rgb(16), Color32::from_rgb(0, 0, 0));
        assert_eq!(idx_rgb(231), Color32::from_rgb(255, 255, 255));
        assert_eq!(idx_rgb(196), Color32::from_rgb(255, 0, 0));
        assert_eq!(idx_rgb(232), Color32::from_rgb(8, 8, 8));
        assert_eq!(idx_rgb(255), Color32::from_rgb(238, 238, 238));
        assert_eq!(color_of(vt100::Color::Idx(1), FG, true), idx_rgb(9)); // bold brightens the basic colours
        assert_eq!(color_of(vt100::Color::Idx(20), FG, true), idx_rgb(20));
        assert_eq!(color_of(vt100::Color::Default, FG, false), FG);
    }

    #[test]
    fn cell_colours_follow_attributes() {
        let s = Session::fake(b"\x1b[7mi\x1b[0m\x1b[1;31mb\x1b[0m\x1b[44mg\x1b[0m", 10, 2);
        s.with_screen(|sc| {
            let (fg, bg) = cell_colors(sc.cell(0, 0).unwrap());
            assert_eq!((fg, bg), (BG, Some(FG))); // inverse swaps the defaults
            assert_eq!(cell_colors(sc.cell(0, 1).unwrap()), (idx_rgb(9), None));
            assert_eq!(cell_colors(sc.cell(0, 2).unwrap()).1, Some(idx_rgb(4)));
        });
    }

    #[test]
    fn selection_is_clipped_to_the_screen_and_follows_scrollback() {
        // rows 2..=4 (inclusive columns 3 and 5) on a 10x20 screen
        assert_eq!(visible_span(((2, 3), (4, 5)), 0, 10, 20), Some((2, 3, 4, 6)));
        assert_eq!(visible_span(((4, 5), (2, 3)), 0, 10, 20), Some((2, 3, 4, 6))); // dragged backwards
        assert_eq!(visible_span(((2, 3), (4, 5)), 3, 10, 20), Some((5, 3, 7, 6))); // scrolled back 3: the text moved down
        assert_eq!(visible_span(((2, 3), (4, 5)), 7, 10, 20), Some((9, 3, 9, 20))); // runs off the bottom
        assert_eq!(visible_span(((-5, 3), (1, 5)), 0, 10, 20), Some((0, 0, 1, 6))); // starts above the screen
        assert_eq!(visible_span(((12, 0), (14, 0)), 0, 10, 20), None);
        assert_eq!(visible_span(((-9, 0), (-7, 0)), 2, 10, 20), None);
    }

    #[test]
    fn copy_text_comes_from_the_screen() {
        let s = Session::fake(b"hello world\r\nsecond line", 20, 4);
        let sel = ((0, 6), (1, 5));
        let (sr, sc, er, ec) = visible_span(sel, s.scrollback(), 4, 20).unwrap();
        assert_eq!(s.with_screen(|x| x.contents_between(sr, sc, er, ec)), "world\nsecond");
    }
}
