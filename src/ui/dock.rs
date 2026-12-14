// The dock drawn: the tile tree of `panes.rs` (sidebar + docked panes; drag a header to split, tab or reorder, drag an edge to
// resize) and the popped-out panes, each in a native window of its own. The model and its rules are in `panes.rs`.
use super::panes::Pane;
use super::*;
use crate::home::DockCx;
use egui_tiles::{Container, Tile, TileId, Tiles, UiResponse};

/// Gap between tiles (the edge the user drags to resize).
const GAP: f32 = 3.0;
/// Narrowest a tile gets.
const MIN_TILE: f32 = 220.0;

struct Behavior<'a, 'b> { app: &'a mut Ui, snap: &'a Snapshot, cx: &'a mut DockCx<'b>, moves: HashMap<TileId, (bool, bool)>, edited: bool }

impl egui_tiles::Behavior<Pane> for Behavior<'_, '_> {
    fn pane_ui(&mut self, ui: &mut egui::Ui, tile: TileId, pane: &mut Pane) -> UiResponse {
        let moves = self.moves.get(&tile).copied().unwrap_or((false, false));
        let drag = match *pane {
            Pane::Side => {
                let c = ui.push_id("home_col_tree", |ui| self.cx.side_pane(ui, moves, true)).inner;
                if c.mv != 0 { self.app.pane_act = Some((Pane::Side, c)); }
                c.drag
            }
            Pane::Slot(i) => {
                self.app.pane_float = false;
                // An id per slot keeps two panes' widgets apart, and a pane's scroll position and focus stay with it when it moves.
                ui.push_id(("dock_slot", i), |ui| self.app.pane(ui, self.snap, i, moves, self.cx));
                std::mem::take(&mut self.app.pane_drag)
            }
        };
        if drag { UiResponse::DragStarted } else { UiResponse::None }
    }
    fn tab_title_for_pane(&mut self, pane: &Pane) -> egui::WidgetText {
        match *pane { Pane::Side => "Projects".into(), Pane::Slot(i) => self.app.view_title(self.snap, i).into() }
    }
    fn is_tab_closable(&self, tiles: &Tiles<Pane>, tile: TileId) -> bool { matches!(tiles.get_pane(&tile), Some(Pane::Slot(_))) }
    /// A tab's ✕ closes the view through the app (feeds, focus), not by dropping the tile.
    fn on_tab_close(&mut self, tiles: &mut Tiles<Pane>, tile: TileId) -> bool {
        if let Some(Pane::Slot(i)) = tiles.get_pane(&tile) { self.app.pane_act = Some((Pane::Slot(*i), crate::home::Ctl { close: true, ..Default::default() })); }
        false
    }
    fn simplification_options(&self) -> egui_tiles::SimplificationOptions { panes::simplify() }
    fn gap_width(&self, _: &egui::Style) -> f32 { GAP }
    fn min_size(&self) -> f32 { MIN_TILE }
    fn tab_bar_height(&self, _: &egui::Style) -> f32 { 28.0 }
    fn tab_bar_color(&self, _: &egui::Visuals) -> Color32 { Color32::from_rgb(0x08, 0x09, 0x0d) }
    fn tab_bg_color(&self, _: &egui::Visuals, _: &Tiles<Pane>, _: TileId, st: &egui_tiles::TabState) -> Color32 { if st.active { PANEL2 } else { Color32::TRANSPARENT } }
    fn tab_text_color(&self, _: &egui::Visuals, _: &Tiles<Pane>, _: TileId, st: &egui_tiles::TabState) -> Color32 { if st.active { TEXT } else { DIM } }
    fn drag_preview_color(&self, _: &egui::Visuals) -> Color32 { alpha(ACCENT, 0.22) }
    fn drag_preview_stroke(&self, _: &egui::Visuals) -> Stroke { Stroke::new(1.5, ACCENT) }
    fn resize_stroke(&self, _: &egui::Style, st: egui_tiles::ResizeState) -> Stroke {
        match st { egui_tiles::ResizeState::Idle => Stroke::NONE, _ => Stroke::new(2.0, Color32::from_rgba_unmultiplied(120, 170, 255, 150)) }
    }
    fn on_edit(&mut self, _: egui_tiles::EditAction) { self.edited = true; }
}

/// Is the pointer outside the window (or gone)? `content_rect` is read first: calling it inside `ctx.input` locks the context
/// twice, which froze the app on every pane drag.
fn pointer_outside(ctx: &egui::Context) -> bool {
    let win = ctx.content_rect();
    ctx.input(|inp| inp.pointer.latest_pos().is_none_or(|p| !win.contains(p)))
}

impl Ui {
    /// What a tab strip (and a popped-out window's title bar) calls slot `i`.
    pub(super) fn view_title(&self, snap: &Snapshot, i: usize) -> String {
        let chat = |id: &str| snap.sessions.iter().find(|s| s.session_id == id).map(|s| s.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Chat".into());
        match self.panes.views.get(i) {
            Some(Sel::Session(id)) => chat(id),
            Some(Sel::Tab(id, t)) => format!("{} · {}", t.label(), chat(id)),
            Some(Sel::New(_)) => "New chat".into(),
            Some(Sel::Board(_)) => "Dev board".into(),
            Some(Sel::Usage) => "Usage".into(),
            Some(Sel::Term(_)) => "Terminal".into(),
            Some(Sel::Git(_)) => "Git".into(),
            Some(Sel::None) | None => String::new(),
        }
    }

    /// The dock: the sidebar and every docked pane as tiles.
    pub(super) fn dock(&mut self, ui: &mut egui::Ui, snap: &Snapshot, cx: &mut DockCx) {
        let mut tree = std::mem::replace(&mut self.panes.tree, egui_tiles::Tree::empty(egui::Id::new("catz_dock_taken")));
        // Each tile's ‹ ›: its place among its siblings.
        let mut moves = HashMap::new();
        for (_, t) in tree.tiles.iter() {
            let kids = match t { Tile::Container(Container::Linear(l)) => &l.children, Tile::Container(Container::Tabs(tb)) => &tb.children, _ => continue };
            for (k, id) in kids.iter().enumerate() { moves.insert(*id, (k > 0, k + 1 < kids.len())); }
        }
        // Tree mode: the sidebar keeps its width in pixels (the tiles share a row by proportion): its share is set from the row's
        // width of the last frame. Only when it sits in a row; in a column or a tab group it takes what it gets.
        let side_tile = tree.tiles.find_pane(&Pane::Side);
        let row = side_tile.and_then(|s| tree.tiles.parent_of(s)).and_then(|p| Some((p, tree.tiles.rect(p)?)));
        let mut pinned = None;
        if let (true, Some(sid), Some((pid, prect))) = (cx.side, side_tile, row) {
            if let Some(Tile::Container(Container::Linear(l))) = tree.tiles.get_mut(pid) {
                let n = l.children.len();
                if l.dir == egui_tiles::LinearDir::Horizontal && n > 1 {
                    let avail = prect.width() - GAP * (n - 1) as f32;
                    let want = cx.side_w.clamp(MIN_TILE.min(avail * 0.5), (avail - MIN_TILE * (n - 1) as f32).max(avail * 0.3));
                    let others: f32 = l.children.iter().filter(|c| **c != sid).map(|c| l.shares[*c]).sum();
                    if avail - want > 1.0 && others > 0.0 { l.shares.set_share(sid, want / (avail - want) * others); pinned = Some(want); }
                }
            }
        }
        let mut bh = Behavior { app: self, snap, cx, moves, edited: false };
        tree.ui(&mut bh, ui);
        // The user dragged the sidebar's edge: its new width is what it keeps from now on.
        if let (Some(want), Some(r)) = (pinned, side_tile.and_then(|s| tree.tiles.rect(s))) {
            if (r.width() - want).abs() > 1.5 && ui.input(|i| i.pointer.any_down()) && tree.dragged_id(ui.ctx()).is_none() { bh.cx.side_w_out = Some(r.width()); }
        }
        // A pane dropped outside the window pops out into a window of its own.
        let ctx = ui.ctx().clone();
        match tree.dragged_id(&ctx).and_then(|t| tree.tiles.get_pane(&t).copied()) {
            Some(Pane::Slot(i)) => {
                let outside = pointer_outside(&ctx);
                if ctx.input(|inp| inp.pointer.any_released()) { if outside || self.drag_outside { self.pane_act = Some((Pane::Slot(i), crate::home::Ctl { pop: true, ..Default::default() })); } self.drag_outside = false; } else { self.drag_outside = outside; }
            }
            _ => self.drag_outside = false,
        }
        self.panes.tree = tree;
        // Dragging can only move tiles; still, never trust the tree to match the slots.
        self.panes.sanitize();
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
                    egui::CentralPanel::default().frame(egui::Frame::new().fill(BG)).show(ctx, |ui| {
                        self.pane_float = true;
                        ui.push_id(("dock_slot", i), |ui| self.pane(ui, &snap, i, (false, false), cx));
                        self.pane_float = false;
                        self.pane_drag = false;
                    });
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
    // The tab gestures, run through a headless egui context (no window, no real pointer): a click on a tab's label is a click,
    // a drag pulls the tab out, the dock takes over that drag and drops the pane where the pointer is released.
    use super::panes::{Pane, Panes};
    use super::Sel;
    use crate::home_layout::Tab;
    use eframe::egui::{self, pos2, Event, PointerButton, Pos2, RawInput, Rect, Sense};
    use egui_tiles::{TileId, UiResponse};

    struct Probe { clicked: u32, drag_started: u32, label: Rect }
    impl egui_tiles::Behavior<Pane> for Probe {
        fn pane_ui(&mut self, ui: &mut egui::Ui, _: TileId, pane: &mut Pane) -> UiResponse {
            if *pane == Pane::Slot(0) {
                let r = crate::look::seg_item_sense(ui, "Activity", false, None, Sense::click_and_drag());
                self.label = r.rect;
                if r.clicked() { self.clicked += 1; }
                if r.drag_started() { self.drag_started += 1; }
            }
            ui.allocate_space(ui.available_size());
            UiResponse::None
        }
        fn tab_title_for_pane(&mut self, _: &Pane) -> egui::WidgetText { "t".into() }
        fn simplification_options(&self) -> egui_tiles::SimplificationOptions { super::panes::simplify() }
    }

    const SCREEN: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1200.0, 700.0));
    fn frame(ctx: &egui::Context, p: &mut Panes, probe: &mut Probe, events: Vec<Event>) {
        let input = RawInput { screen_rect: Some(SCREEN), events, ..Default::default() };
        ctx.run_ui(input, |ui| { egui::CentralPanel::default().show(ui, |ui| p.tree.ui(probe, ui)); }).drop_without_applying_deltas();
    }
    fn button(pos: Pos2, pressed: bool) -> Event { Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() } }
    fn setup() -> (egui::Context, Panes, Probe) {
        let (ctx, mut p, mut probe) = (egui::Context::default(), Panes::default(), Probe { clicked: 0, drag_started: 0, label: Rect::NOTHING });
        p.open_view(Sel::Session("a".into())); p.open_view(Sel::Usage);
        for _ in 0..3 { frame(&ctx, &mut p, &mut probe, vec![]); } // lay out, so the label has its rect
        assert!(probe.label.width() > 10.0 && SCREEN.contains_rect(probe.label));
        (ctx, p, probe)
    }
    fn tile(p: &Panes, i: usize) -> TileId { p.tree.tiles.find_pane(&Pane::Slot(i)).unwrap() }

    #[test]
    fn a_click_on_a_tab_is_a_click_not_a_drag() {
        let (ctx, mut p, mut probe) = setup();
        let at = probe.label.center();
        frame(&ctx, &mut p, &mut probe, vec![Event::PointerMoved(at)]);
        frame(&ctx, &mut p, &mut probe, vec![button(at, true)]);
        frame(&ctx, &mut p, &mut probe, vec![button(at, false)]);
        frame(&ctx, &mut p, &mut probe, vec![]);
        assert_eq!((probe.clicked, probe.drag_started), (1, 0));
    }

    /// Press on the label and pull: one drag start; the app then opens the tab as a pane and hands the drag to the dock.
    fn tear(ctx: &egui::Context, p: &mut Panes, probe: &mut Probe) -> usize {
        let at = probe.label.center();
        frame(ctx, p, probe, vec![Event::PointerMoved(at)]);
        frame(ctx, p, probe, vec![button(at, true)]);
        for k in 1..=4 { frame(ctx, p, probe, vec![Event::PointerMoved(at + egui::vec2(12.0 * k as f32, 6.0 * k as f32))]); if probe.drag_started > 0 { break; } }
        assert_eq!((probe.clicked, probe.drag_started), (0, 1));
        let i = p.open_new(Sel::Tab("a".into(), Tab::Activity));
        ctx.set_dragged_id(p.drag_id(i).unwrap());
        i
    }

    #[test]
    fn a_dragged_tab_becomes_a_pane_the_dock_drags_and_drops() {
        let (ctx, mut p, mut probe) = setup();
        let i = tear(&ctx, &mut p, &mut probe);
        let before = p.tree.tiles.parent_of(tile(&p, i));
        // the dock sees the new pane as the thing being dragged; the label doesn't start a second drag
        frame(&ctx, &mut p, &mut probe, vec![Event::PointerMoved(pos2(600.0, 300.0))]);
        assert_eq!(p.tree.dragged_id(&ctx), Some(tile(&p, i)));
        // drop it on the bottom edge of the sidebar: a split there, so its parent is no longer the top row
        let side = p.tree.tiles.rect(p.tree.tiles.find_pane(&Pane::Side).unwrap()).unwrap();
        let drop = pos2(side.center().x, side.bottom() - 12.0);
        for _ in 0..3 { frame(&ctx, &mut p, &mut probe, vec![Event::PointerMoved(drop)]); }
        frame(&ctx, &mut p, &mut probe, vec![button(drop, false)]);
        for _ in 0..2 { frame(&ctx, &mut p, &mut probe, vec![]); }
        p.sanitize();
        assert_eq!(probe.drag_started, 1);
        assert_eq!(p.tree.dragged_id(&ctx), None);
        assert!(p.docked().contains(&i));
        assert_ne!(p.tree.tiles.parent_of(tile(&p, i)), before, "the pane moved to where it was dropped");
    }

    #[test]
    fn a_pane_released_outside_the_window_is_still_the_dragged_one() {
        let (ctx, mut p, mut probe) = setup();
        let i = tear(&ctx, &mut p, &mut probe);
        frame(&ctx, &mut p, &mut probe, vec![Event::PointerMoved(pos2(900.0, 300.0))]);
        // the pointer leaves the window with the button down, then the button is released out there
        let out = pos2(1500.0, 300.0);
        frame(&ctx, &mut p, &mut probe, vec![Event::PointerGone]);
        assert_eq!(p.tree.dragged_id(&ctx), Some(tile(&p, i)), "leaving the window doesn't end the drag");
        frame(&ctx, &mut p, &mut probe, vec![Event::PointerMoved(out)]);
        assert!(ctx.input(|inp| inp.pointer.latest_pos().is_none_or(|q| !SCREEN.contains(q))));
        frame(&ctx, &mut p, &mut probe, vec![button(out, false)]);
        // what `Ui::dock` reads on the release frame to pop the pane out
        assert!(ctx.input(|inp| inp.pointer.any_released()));
        assert_eq!(p.tree.dragged_id(&ctx).and_then(|t| p.tree.tiles.get_pane(&t).copied()), Some(Pane::Slot(i)));
    }

    /// `Ui::dock` asks this every frame of a pane drag; it once locked the context twice and hung the app.
    #[test]
    fn pointer_outside_doesnt_deadlock() {
        let ctx = egui::Context::default();
        let mut seen = vec![];
        for ev in [Event::PointerMoved(pos2(600.0, 300.0)), Event::PointerMoved(pos2(1500.0, 300.0))] {
            let input = RawInput { screen_rect: Some(SCREEN), events: vec![ev], ..Default::default() };
            ctx.run_ui(input, |ui| seen.push(super::pointer_outside(ui.ctx()))).drop_without_applying_deltas();
        }
        assert_eq!(seen, [false, true]);
    }
}
