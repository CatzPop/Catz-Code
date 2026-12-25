// The dock drawn: the layout of `panes.rs` (sidebar, panes, tab groups; the edges between them resize) and the popped-out panes,
// each in a native window of its own. Also the ONE gesture that rearranges it (`Drag`): a handle (a pane's grip or title, a tab of
// a tab group, a tab label of a chat) is pressed and pulled; nothing changes while it is held, a ghost follows the pointer and the
// place it would take is outlined; the layout changes once, on release. A press released without moving is a plain click.
use super::panes::{self, Pane};
use super::*;
use crate::home::DockCx;
use crate::home_layout::Tab;
use std::sync::atomic::{AtomicBool, Ordering};

/// The pointer has to move this far from where it was pressed before a held handle counts as dragged.
const START: f32 = 8.0;
/// `--shot --drag`: the gesture's steps are written to stderr.
pub static TRACE: AtomicBool = AtomicBool::new(false);
fn trace(msg: impl FnOnce() -> String) { if TRACE.load(Ordering::Relaxed) { eprintln!("dock: {}", msg()); } }

/// What a drag carries: a pane of the dock, or a tab of a chat that becomes a pane when dropped.
#[derive(Clone, Debug, PartialEq)]
pub enum Held { Pane(Pane), Tab(String, Tab) }
/// The handle held down right now. `moving`: pulled far enough to be a drag. `outside`: the pointer left the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag { pub what: Held, pub moving: bool, pub outside: bool }

/// The next state of a held handle, from this frame's pointer: None = let go of (or the button is no longer down).
pub fn step(d: &Drag, down: bool, released: bool, origin: Option<egui::Pos2>, pos: Option<egui::Pos2>, win: egui::Rect) -> Option<Drag> {
    if !down && !released { return None; }
    let mut d = d.clone();
    if !d.moving && origin.zip(pos).is_some_and(|(o, p)| o.distance(p) > START) { d.moving = true; }
    // on the release frame the last known side counts too (the pointer may be reported gone)
    let out = pos.is_none_or(|p| !win.contains(p));
    d.outside = d.moving && (out || (released && d.outside));
    Some(d)
}

impl Ui {
    /// What a tab (and a popped-out window's title bar) calls slot `i`.
    pub(super) fn view_title(&self, snap: &Snapshot, i: usize) -> String {
        match self.panes.views.get(i) { Some(v) => self.sel_title(snap, v), None => String::new() }
    }
    fn sel_title(&self, snap: &Snapshot, v: &Sel) -> String {
        let chat = |id: &str| snap.sessions.iter().find(|s| s.session_id == id).map(|s| s.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Chat".into());
        match v {
            Sel::Session(id) => chat(id),
            Sel::Tab(id, t) => format!("{} · {}", t.label(), chat(id)),
            Sel::New(_) => "New chat".into(),
            Sel::Board(_) => "Dev board".into(),
            Sel::Usage => "Usage".into(),
            Sel::Builds => "Builds".into(),
            Sel::Term(_) => "Terminal".into(),
            Sel::Git(_) => "Git".into(),
            Sel::None => String::new(),
        }
    }

    /// A handle is held down (called every frame it is): the start of a possible drag. Nothing else happens until it moves.
    pub(super) fn grab(&mut self, what: Held) {
        if self.drag.is_none() { trace(|| format!("held {what:?}")); self.drag = Some(Drag { what, moving: false, outside: false }); }
    }

    /// Once a frame, before drawing (and before the shortcuts: Esc during a drag calls it off and does nothing else): follow the held handle.
    pub(super) fn drag_step(&mut self, ctx: &egui::Context) {
        let Some(d) = &self.drag else { return };
        if d.moving && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) { trace(|| "called off".into()); self.drag = None; return; }
        let win = ctx.content_rect();
        let (down, released, origin, pos) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.press_origin(), i.pointer.latest_pos()));
        let next = step(d, down, released, origin, pos, win);
        if next.as_ref().is_some_and(|n| n.moving) && !d.moving { trace(|| "drag started".into()); }
        if next.is_none() { trace(|| "let go".into()); }
        self.drag = next;
        if self.drag.as_ref().is_some_and(|d| d.moving) { ctx.set_cursor_icon(egui::CursorIcon::Grabbing); ctx.request_repaint(); }
    }

    /// Once a frame, after drawing: the ghost beside the pointer; a release the dock didn't take (it wasn't drawn) ends the drag here.
    pub(super) fn drag_end(&mut self, ctx: &egui::Context, snap: &Snapshot) {
        let Some(d) = self.drag.clone() else { return };
        if ctx.input(|i| i.pointer.primary_released()) { self.finish_drag(None, false); return; }
        let Some(pos) = ctx.input(|i| i.pointer.latest_pos()).filter(|_| d.moving) else { return };
        let title = match &d.what { Held::Pane(Pane::Side) => "Projects".to_string(), Held::Pane(Pane::Slot(i)) => self.view_title(snap, *i), Held::Tab(c, t) => self.sel_title(snap, &Sel::Tab(c.clone(), *t)) };
        let text = if d.outside && d.what != Held::Pane(Pane::Side) { format!("{title}  ·  release to pop out") } else { title };
        let win = ctx.content_rect();
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("dock_drag_ghost")));
        let g = p.layout_no_wrap(text, semibold(12.5), *TEXT);
        let r = egui::Rect::from_min_size(pos + Vec2::new(14.0, 16.0), g.size() + Vec2::new(20.0, 12.0));
        // kept inside the window, so it is readable at the right and bottom edges too
        let r = r.translate(Vec2::new((win.right() - 4.0 - r.right()).min(0.0), (win.bottom() - 4.0 - r.bottom()).min(0.0)));
        p.rect(r, 7.0, PANEL3, Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
        p.galley(r.min + Vec2::new(10.0, 6.0), g, *TEXT);
    }

    /// The button came up: the one moment the layout changes. `drop`: the place under the pointer (None = none). `docked`: the dock
    /// was on screen (a tab pulled out with no dock to aim at just opens as a pane). Outside the window = pop out.
    fn finish_drag(&mut self, drop: Option<panes::Drop>, docked: bool) {
        let Some(d) = self.drag.take() else { return };
        if !d.moving { return; }
        trace(|| format!("dropped {:?} outside={} on {:?}", d.what, d.outside, drop.map(|x| (x.target, x.zone))));
        match d.what {
            Held::Pane(p) => match (drop, p) {
                (Some(dr), _) if !d.outside => self.edit_panes(|ps| ps.place(p, dr.target, dr.zone)),
                (_, Pane::Slot(i)) if d.outside => self.edit_panes(|ps| ps.set_float(i, true)),
                _ => {}
            },
            Held::Tab(chat, t) => {
                if !d.outside && drop.is_none() && docked { return; }
                // the chat pane that showed this tab in place goes back to its feed
                let views = &self.panes.views;
                self.chat_tab.retain(|i, shown| !(*shown == t && matches!(views.get(*i), Some(Sel::Session(id)) if *id == chat)));
                if !d.outside { self.home_page = false; } // it lands in the dock: show it
                self.edit_panes(|ps| {
                    let i = ps.open_new(Sel::Tab(chat, t));
                    ps.set_float(i, d.outside);
                    if let Some(dr) = drop.filter(|_| !d.outside) { ps.place(Pane::Slot(i), dr.target, dr.zone); }
                });
            }
        }
        trace(|| format!("layout {:?} float {:?}", self.panes.root, self.panes.floats()));
    }

    /// The dock: the sidebar and every docked pane where the layout puts them.
    pub(super) fn dock(&mut self, ui: &mut egui::Ui, snap: &Snapshot, cx: &mut DockCx) {
        let rect = ui.max_rect();
        let placed = self.panes.layout(rect, cx.side.then_some(cx.side_w));
        // The edges: drag one and its two neighbours trade room (the sidebar's own edge sets the sidebar's width).
        for g in &placed.gaps {
            let hit = if g.row { g.rect.expand2(Vec2::new(2.0, 0.0)) } else { g.rect.expand2(Vec2::new(0.0, 2.0)) };
            let r = ui.interact(hit, ui.id().with(("dock_gap", &g.path, g.at)), Sense::drag());
            if (r.hovered() || r.dragged()) && self.drag.is_none() {
                ui.ctx().set_cursor_icon(if g.row { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
                ui.painter().rect_filled(g.rect, 0.0, Color32::from_rgba_unmultiplied(120, 170, 255, if r.dragged() { 190 } else { 120 }));
            }
            if r.dragged() { if let Some(p) = r.interact_pointer_pos() { let to = if g.row { p.x } else { p.y }; trace(|| format!("edge {:?}/{} row={} to {to:.0}", g.path, g.at, g.row)); if let Some(w) = self.panes.resize(g, to) { cx.side_w_out = Some(w); } } }
        }
        for s in &placed.strips { self.strip(ui, snap, s); }
        for (pane, own, _) in &placed.panes {
            let moves = (self.panes.can_move(*pane, -1), self.panes.can_move(*pane, 1));
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("dock_pane", *pane)).max_rect(*own).layout(Layout::top_down(Align::Min)));
            child.set_clip_rect(own.intersect(ui.clip_rect()));
            match *pane {
                Pane::Side => {
                    let c = child.push_id("home_col_tree", |ui| cx.side_pane(ui, moves, true)).inner;
                    if c.mv != 0 { self.pane_act = Some((Pane::Side, c)); }
                    if c.grab { self.grab(Held::Pane(Pane::Side)); }
                }
                // An id per slot keeps two panes' widgets apart, and a pane's scroll position and focus stay with it when it moves.
                Pane::Slot(i) => { self.pane_float = false; child.push_id(("dock_slot", i), |ui| self.pane(ui, snap, i, moves, cx)); }
            }
        }
        // A handle pulled far enough: outline where it would land; on release, put it there.
        let Some(d) = self.drag.clone().filter(|d| d.moving) else { return };
        let (pos, released) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_released()));
        let what = match &d.what { Held::Pane(p) => Some(*p), Held::Tab(c, t) => self.panes.find(&Sel::Tab(c.clone(), *t)).filter(|i| !self.panes.is_float(*i)).map(Pane::Slot) };
        let drop = pos.filter(|_| !d.outside).and_then(|p| self.panes.drop_at(&placed, rect, p, what));
        if released { self.finish_drag(drop, true); return; }
        if let Some(dr) = drop {
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("dock_drop")));
            p.rect(dr.rect.shrink(2.0), 6.0, alpha(*ACCENT, 0.20), Stroke::new(1.5, ACCENT), egui::StrokeKind::Inside);
        }
    }

    /// A tab group's strip: a click on a tab shows it, its ✕ closes it, pulling it drags that pane.
    fn strip(&mut self, ui: &mut egui::Ui, snap: &Snapshot, s: &panes::Strip) {
        ui.painter().rect_filled(s.rect, 0.0, Color32::from_rgb(0x08, 0x09, 0x0d));
        let room = ((s.rect.width() - 6.0) / s.tabs.len().max(1) as f32 - 2.0).max(40.0);
        let mut x = s.rect.left() + 3.0;
        for (k, t) in s.tabs.iter().enumerate() {
            let Pane::Slot(i) = *t else { continue };
            let (on, title) = (k == s.active, self.view_title(snap, i));
            let g = ui.painter().layout_no_wrap(title.clone(), egui::FontId::proportional(12.5), *TEXT);
            let r = egui::Rect::from_min_size(egui::pos2(x, s.rect.top() + 3.0), Vec2::new((g.size().x + 40.0).min(room).min(260.0), s.rect.height() - 3.0));
            x = r.right() + 2.0;
            let id = ui.id().with(("dock_tab", i));
            let tab = ui.interact(r, id, Sense::click_and_drag()).on_hover_text(format!("{title}\nClick to show it. Drag it to move it: onto an edge to split, out of the window to pop it out."));
            // (registered after the tab, so it gets its own click)
            let xr = ui.interact(egui::Rect::from_center_size(egui::pos2(r.right() - 13.0, r.center().y), Vec2::splat(18.0)), id.with("x"), Sense::click()).on_hover_text("Close");
            let p = ui.painter();
            let round = egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 };
            if on { p.rect_filled(r, round, PANEL2); } else if tab.hovered() { p.rect_filled(r, round, crate::look::white(0.04)); }
            let fg = if on || tab.hovered() { TEXT } else { DIM };
            p.with_clip_rect(egui::Rect::from_min_max(r.min, egui::pos2(xr.rect.left() - 2.0, r.bottom()))).galley_with_override_text_color(egui::pos2(r.left() + 10.0, r.center().y - g.size().y * 0.5), g, *fg);
            if xr.hovered() { p.rect_filled(xr.rect, 4.0, crate::look::white(0.08)); }
            let (c, xc) = (xr.rect.center(), Stroke::new(1.2, if xr.hovered() { TEXT } else { DIM }));
            p.line_segment([c + Vec2::new(-3.5, -3.5), c + Vec2::new(3.5, 3.5)], xc);
            p.line_segment([c + Vec2::new(-3.5, 3.5), c + Vec2::new(3.5, -3.5)], xc);
            if xr.clicked() { self.pane_act = Some((*t, crate::home::Ctl { close: true, ..Default::default() })); }
            else if tab.clicked() { self.panes.activate(*t); }
            else if tab.is_pointer_button_down_on() && !xr.is_pointer_button_down_on() { self.grab(Held::Pane(*t)); }
        }
    }

    /// Every popped-out pane in a native window of its own. Runs from `App::logic` (also while the main window is hidden).
    /// Closing such a window docks the pane again; its ✕ closes the view.
    pub fn floats(&mut self, ctx: &egui::Context) {
        let ids = self.panes.floats();
        if ids.is_empty() || self.demo.is_some() || self.prefs.public || crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { return; }
        let snap = self.b.snapshot.read().unwrap().clone();
        let b = self.b.clone();
        let mut home = std::mem::take(&mut self.home);
        home.state().terms.items = b.term_items();
        let exit = crate::home::floats(ctx, &snap, &mut home, &b, &mut |ctx, cx| {
            for i in ids.iter().copied() {
                let title = format!("{} · Catz Code", self.view_title(&snap, i));
                let builder = egui::ViewportBuilder::default().with_title(title).with_inner_size([920.0, 760.0]).with_min_inner_size([360.0, 260.0]);
                let mut redock = false;
                ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(("catz_float", i)), builder, |ctx, _| {
                    crate::look::init_box_heights(ctx, &self.prefs.box_h);
                    egui::CentralPanel::default().frame(egui::Frame::new().fill(*BG)).show(ctx, |ui| {
                        self.pane_float = true;
                        ui.push_id(("dock_slot", i), |ui| self.pane(ui, &snap, i, (false, false), cx));
                        self.pane_float = false;
                    });
                    self.confirm_close_window(ctx);
                    if ctx.input(|inp| inp.viewport().close_requested()) { redock = true; }
                });
                if redock { self.pane_act = Some((Pane::Slot(i), crate::home::Ctl { pop: true, ..Default::default() })); }
            }
        });
        self.home = home;
        self.cur_pane = self.panes.last;
        self.apply_pane_act(ctx);
        self.on_exit(&snap, exit, ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, Rect};
    const WIN: Rect = Rect::from_min_max(egui::Pos2::ZERO, pos2(1200.0, 700.0));
    fn held() -> Drag { Drag { what: Held::Tab("a".into(), Tab::Activity), moving: false, outside: false } }

    #[test]
    fn a_press_is_not_a_drag_until_it_moves() {
        let at = pos2(400.0, 100.0);
        // pressed and held still, or wiggled a little: still just held (a release now is a click, handled by the widget)
        let d = step(&held(), true, false, Some(at), Some(at), WIN).unwrap();
        assert!(!d.moving);
        let d = step(&d, true, false, Some(at), Some(at + Vec2::new(5.0, 3.0)), WIN).unwrap();
        assert!(!d.moving);
        let d = step(&d, false, true, Some(at), Some(at + Vec2::new(5.0, 3.0)), WIN).unwrap();
        assert!(!d.moving && !d.outside);
        // the frame after the release it is gone
        assert_eq!(step(&d, false, false, None, Some(at), WIN), None);
    }

    #[test]
    fn pulled_far_enough_it_drags_and_knows_when_it_left_the_window() {
        let at = pos2(400.0, 100.0);
        let d = step(&held(), true, false, Some(at), Some(at + Vec2::new(9.0, 0.0)), WIN).unwrap();
        assert!(d.moving && !d.outside);
        // it stays a drag when it comes back near where it started
        let d = step(&d, true, false, Some(at), Some(at), WIN).unwrap();
        assert!(d.moving);
        let out = step(&d, true, false, Some(at), Some(pos2(1500.0, 100.0)), WIN).unwrap();
        assert!(out.outside);
        // released out there with the pointer reported gone: still outside
        let gone = step(&out, false, true, Some(at), None, WIN).unwrap();
        assert!(gone.moving && gone.outside);
        // back inside before the release: not outside
        let back = step(&out, true, false, Some(at), Some(pos2(600.0, 300.0)), WIN).unwrap();
        assert!(!step(&back, false, true, Some(at), Some(pos2(600.0, 300.0)), WIN).unwrap().outside);
        // a handle that was never pulled can't be "outside"
        assert!(!step(&held(), true, false, Some(at), None, WIN).unwrap().outside);
    }
}
