// The upgrade panel that opens when a star is clicked: layout (pure, tested), hit-testing, buying and drawing.
use crate::look::*;
use crate::save::Save;
use crate::upgrades::{self, Upgrade, CATALOGUE};
use egui::{Align2, Color32, CornerRadius, Painter, Pos2, Rect, Stroke, Vec2};

pub const PANEL_W: f32 = 270.0;
const HEAD_H: f32 = 34.0;
const ROW_H: f32 = 46.0;
const FOOT_H: f32 = 34.0;
/// Save key the global upgrades are stored under (a project path never looks like this).
pub const GLOBAL_KEY: &str = "*global*";

#[derive(Clone, Debug, PartialEq)]
pub struct PanelLayout {
    pub panel: Rect,
    pub close: Rect,
    /// One row per catalogue entry, in catalogue order.
    pub rows: Vec<Rect>,
    /// The buy button inside each row.
    pub buys: Vec<Rect>,
    pub board: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PanelHit { Close, Buy(usize), Board, Inside }

/// Panel next to the star at `star`: right of it when it fits, else left, then pushed inside `bounds`.
pub fn panel_layout(star: Pos2, bounds: Rect, rows: usize) -> PanelLayout {
    let h = HEAD_H + ROW_H * rows as f32 + FOOT_H + 8.0;
    let mut x = star.x + 34.0;
    if x + PANEL_W > bounds.right() - 8.0 { x = star.x - 34.0 - PANEL_W; }
    x = x.clamp(bounds.left() + 8.0, (bounds.right() - 8.0 - PANEL_W).max(bounds.left() + 8.0));
    let y = (star.y - h * 0.4).clamp(bounds.top() + 8.0, (bounds.bottom() - 8.0 - h).max(bounds.top() + 8.0));
    let panel = Rect::from_min_size(Pos2::new(x, y), Vec2::new(PANEL_W, h));
    let close = Rect::from_min_size(Pos2::new(panel.right() - 30.0, panel.top() + 6.0), Vec2::splat(22.0));
    let mut rs = vec![];
    let mut bs = vec![];
    for i in 0..rows {
        let r = Rect::from_min_size(Pos2::new(panel.left() + 6.0, panel.top() + HEAD_H + ROW_H * i as f32), Vec2::new(PANEL_W - 12.0, ROW_H - 4.0));
        bs.push(Rect::from_min_size(Pos2::new(r.right() - 74.0, r.top() + 8.0), Vec2::new(68.0, r.height() - 16.0)));
        rs.push(r);
    }
    let board = Rect::from_min_size(Pos2::new(panel.left() + 6.0, panel.bottom() - FOOT_H - 2.0), Vec2::new(PANEL_W - 12.0, FOOT_H - 6.0));
    PanelLayout { panel, close, rows: rs, buys: bs, board }
}

impl PanelLayout {
    /// What a pointer at `q` is over; None outside the panel.
    pub fn hit(&self, q: Pos2) -> Option<PanelHit> {
        if !self.panel.contains(q) { return None; }
        if self.close.contains(q) { return Some(PanelHit::Close); }
        if let Some(i) = self.buys.iter().position(|b| b.contains(q)) { return Some(PanelHit::Buy(i)); }
        if self.board.contains(q) { return Some(PanelHit::Board); }
        Some(PanelHit::Inside)
    }
}

/// Which save entry an upgrade is stored under for the system `path`.
fn owner<'a>(u: &Upgrade, path: &'a str) -> &'a str { if u.scope == upgrades::Scope::Global { GLOBAL_KEY } else { path } }

pub fn level_of(save: &Save, u: &Upgrade, path: &str) -> u32 { save.level(owner(u, path), u.key) }

/// Buys the next level of catalogue entry `idx` for system `path`; true when it was bought.
pub fn buy(save: &mut Save, path: &str, idx: usize) -> bool {
    let Some(u) = CATALOGUE.get(idx) else { return false };
    let lv = level_of(save, u, path);
    let Some(left) = upgrades::buy(u, lv, save.matter) else { return false };
    save.spent = save.spent.saturating_add(save.matter - left);
    save.matter = left;
    save.set_level(owner(u, path), u.key, lv + 1);
    true
}

pub fn draw(p: &Painter, lay: &PanelLayout, name: &str, col: Color32, save: &Save, path: &str, hover: Option<PanelHit>, has_board: bool) {
    p.rect(lay.panel, CornerRadius::same(10), Color32::from_rgba_unmultiplied(12, 8, 16, 238), Stroke::new(1.0, alpha(col, 0.7)), egui::StrokeKind::Inside);
    p.text(lay.panel.left_top() + Vec2::new(12.0, 9.0), Align2::LEFT_TOP, crop(name, 22), bold(13.0), Color32::WHITE);
    if let Some(&n) = save.earned_by.get(path).filter(|&&n| n > 0) { p.text(lay.panel.left_top() + Vec2::new(12.0, 22.0), Align2::LEFT_TOP, format!("{n} Matter earned here"), egui::FontId::proportional(9.0), alpha(DIM, 0.9)); }
    let cx = lay.close.center();
    let cc = if hover == Some(PanelHit::Close) { Color32::WHITE } else { DIM };
    let s = Stroke::new(1.5, cc);
    p.line_segment([cx + Vec2::new(-4.0, -4.0), cx + Vec2::new(4.0, 4.0)], s);
    p.line_segment([cx + Vec2::new(-4.0, 4.0), cx + Vec2::new(4.0, -4.0)], s);
    for (i, u) in CATALOGUE.iter().enumerate() {
        let (Some(r), Some(b)) = (lay.rows.get(i), lay.buys.get(i)) else { continue };
        let lv = level_of(save, u, path);
        p.rect_filled(*r, CornerRadius::same(6), white(0.05));
        let tag = if u.scope == upgrades::Scope::Global { " (global)" } else { "" };
        p.text(r.left_top() + Vec2::new(8.0, 5.0), Align2::LEFT_TOP, format!("{}{}  Lv {}", u.name, tag, lv), semibold(11.5), TEXT);
        p.text(r.left_top() + Vec2::new(8.0, 22.0), Align2::LEFT_TOP, crop(&u.effect_text(lv), 40), egui::FontId::proportional(9.5), DIM);
        let (label, can) = match u.cost(lv) { Some(c) => (format!("{c} M"), c <= save.matter), None => ("MAX".to_string(), false) };
        let hot = can && hover == Some(PanelHit::Buy(i));
        let fill = if can { alpha(Color32::from_rgb(255, 150, 60), if hot { 0.9 } else { 0.6 }) } else { white(0.07) };
        p.rect_filled(*b, CornerRadius::same(5), fill);
        match short_by(u.cost(lv), save.matter) {
            Some(n) => {
                p.text(b.center() + Vec2::new(0.0, -5.0), Align2::CENTER_CENTER, label, bold(10.5), DIM);
                p.text(b.center() + Vec2::new(0.0, 6.0), Align2::CENTER_CENTER, format!("need {n}"), egui::FontId::proportional(8.5), alpha(DIM, 0.8));
            }
            None => { p.text(b.center(), Align2::CENTER_CENTER, label, bold(11.0), if can { Color32::BLACK } else { DIM }); }
        }
    }
    let bc = if has_board { alpha(col, if hover == Some(PanelHit::Board) { 0.55 } else { 0.3 }) } else { white(0.05) };
    p.rect_filled(lay.board, CornerRadius::same(6), bc);
    p.text(lay.board.center(), Align2::CENTER_CENTER, if has_board { crate::wonders::board_label(save.wonders.contains(path)) } else { "No board yet".to_string() }, semibold(11.0), if has_board { Color32::WHITE } else { DIM });
}

/// How much Matter is missing for an upgrade costing `cost`; None when it is affordable or maxed.
fn short_by(cost: Option<u64>, matter: u64) -> Option<u64> { cost.filter(|&c| c > matter).map(|c| c - matter) }

fn crop(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_by_only_when_unaffordable() {
        assert_eq!(short_by(Some(100), 40), Some(60));
        assert_eq!(short_by(Some(100), 100), None);
        assert_eq!(short_by(None, 0), None);
    }

    #[test]
    fn panel_stays_inside_bounds_and_hits_match() {
        for (w, h) in [(800.0, 500.0), (1600.0, 900.0), (1000.0, 600.0)] {
            let b = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            for star in [Pos2::new(60.0, 60.0), Pos2::new(w - 40.0, h - 40.0), Pos2::new(w * 0.5, h * 0.5), Pos2::new(w - 30.0, 80.0)] {
                let l = panel_layout(star, b, CATALOGUE.len());
                assert!(b.contains_rect(l.panel), "{w}x{h} {star:?}: panel {:?} outside", l.panel);
                for (i, (r, bu)) in l.rows.iter().zip(&l.buys).enumerate() {
                    assert!(l.panel.contains_rect(*r) && r.contains_rect(*bu), "row {i}");
                    assert_eq!(l.hit(bu.center()), Some(PanelHit::Buy(i)));
                }
                assert!(l.panel.contains_rect(l.board));
                assert_eq!(l.hit(l.close.center()), Some(PanelHit::Close));
                assert_eq!(l.hit(l.board.center()), Some(PanelHit::Board));
                assert_eq!(l.hit(Pos2::new(-5.0, -5.0)), None);
            }
        }
    }

    #[test]
    fn buying_spends_matter_and_levels_up() {
        let mut s = Save { matter: 12, ..Default::default() };
        assert!(buy(&mut s, "/p", 0)); // beacon 5
        assert_eq!((s.matter, s.level("/p", "beacon")), (7, 1));
        assert!(buy(&mut s, "/p", 0)); // 7
        assert_eq!((s.matter, s.level("/p", "beacon")), (0, 2));
        assert_eq!(s.spent, 12);
        assert!(!buy(&mut s, "/p", 0));
        assert!(!buy(&mut s, "/p", 99));
        assert_eq!(s.level("/q", "beacon"), 0);
    }

    #[test]
    fn global_upgrade_is_shared_between_systems() {
        let mut s = Save { matter: 1000, ..Default::default() };
        let i = CATALOGUE.iter().position(|u| u.scope == upgrades::Scope::Global).unwrap_or(0);
        assert!(buy(&mut s, "/a", i));
        assert_eq!(level_of(&s, &CATALOGUE[i], "/b"), 1);
    }
}
