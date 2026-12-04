// The roster HUD above the cards: "N need you" note with the context note, and the count pill at the roster's right end.
use crate::look::*;
use crate::paint::text;
use crate::{paint, pressure, Chat, GameView, Layout, ASK};
use crate::world::Level;
use egui::{Align2, Color32, Painter, Pos2, Rect, Vec2};

impl GameView {
    /// Draws the needs note and badge; returns the rect of the "N need you" text (a click target) if shown.
    pub(crate) fn draw_roster_note(&self, p: &Painter, lay: &Layout, chats: &[Chat], t: f32) -> Option<Rect> {
        let needs = chats.iter().filter(|c| c.s.level == Level::You).count();
        let mut needs_rect = None;
        {
            // "N need you" in the attention colour, the context note dim after it.
            let busy = chats.iter().filter(|c| c.s.level == Level::Busy).count();
            let ctx_note = pressure::dim_note(busy, pressure::hud_note(chats.iter().map(|c| (c.s.live, c.s.context_pct))));
            let mut at = Pos2::new(lay.roster.left() + 2.0, lay.roster.top() - 6.0);
            // Lift the note when a system caption sits where it would be drawn (never down onto the roster).
            {
                let full = format!("{}{}{}", pressure::needs_text(needs).unwrap_or_default(), if needs > 0 && ctx_note.is_some() { " · " } else { "" }, ctx_note.clone().unwrap_or_default());
                if !full.is_empty() {
                    let w = p.layout_no_wrap(full, semibold(11.0), DIM).size().x;
                    let nr = Rect::from_min_size(Pos2::new(at.x, at.y - 14.0), Vec2::new(w, 14.0));
                    at.y += paint::lift_above(nr, &self.captions);
                }
            }
            if let Some(n) = pressure::needs_text(needs) {
                let r = text(p, at, Align2::LEFT_BOTTOM, &n, semibold(11.0), alpha(ASK, 0.85));
                at.x = r.right();
                needs_rect = Some(r);
                if ctx_note.is_some() { let r = text(p, at, Align2::LEFT_BOTTOM, " · ", semibold(11.0), alpha(DIM, 0.8)); at.x = r.right(); }
            }
            if let Some(c) = ctx_note { text(p, at, Align2::LEFT_BOTTOM, &c, semibold(11.0), alpha(DIM, 0.9)); }
        }
        if let (Some(b), true) = (pressure::badge_text(needs), lay.roster_rows > 0) {
            // Count pill at the roster's right end, pulsing slowly like the waiting halos.
            let c = Pos2::new(lay.roster.right() - 10.0, lay.roster.top() - 12.0);
            let pulse = 0.75 + 0.25 * (t * 2.0).sin();
            p.circle_filled(c, 9.0, alpha(ASK, 0.9 * pulse));
            text(p, c, Align2::CENTER_CENTER, &b, bold(11.0), Color32::from_rgb(20, 14, 10));
        }
        needs_rect
    }
}
