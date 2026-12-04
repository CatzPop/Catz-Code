// The HUD toast pill under the title: one at a time, in priority order (milestone, achievement, wonder, streak, best rate).
use crate::look::*;
use crate::paint::text;
use crate::{milestones, rate, streak, GameView};
use egui::{Align2, Color32, Painter, Pos2, Rect, Stroke, Vec2};

impl GameView {
    /// Draws the highest-priority live toast at `tl + (2, 48)` and drops toasts that have faded out.
    pub(crate) fn draw_toasts(&mut self, p: &Painter, tl: Pos2, t: f32) {
        if let Some((m, t0)) = self.toast {
            let a = milestones::alpha(t - t0);
            if a <= 0.0 { self.toast = None; } else {
                let r = Rect::from_min_size(tl + Vec2::new(2.0, 48.0), Vec2::new(250.0, 24.0));
                p.rect_filled(r, 12.0, alpha(Color32::from_rgb(40, 24, 8), 0.85 * a));
                p.rect_stroke(r, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(255, 190, 90), 0.8 * a)), egui::StrokeKind::Inside);
                text(p, r.center(), Align2::CENTER_CENTER, &format!("Milestone: {} Matter earned", milestones::label(m)), semibold(11.5), alpha(Color32::from_rgb(255, 200, 120), a));
            }
        }
        if let (Some((name, t0)), None) = (self.ach_toast, self.toast) {
            let a = milestones::alpha(t - t0);
            if a <= 0.0 { self.ach_toast = None; } else {
                let r = Rect::from_min_size(tl + Vec2::new(2.0, 48.0), Vec2::new(250.0, 24.0));
                p.rect_filled(r, 12.0, alpha(Color32::from_rgb(8, 30, 40), 0.85 * a));
                p.rect_stroke(r, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(120, 200, 255), 0.8 * a)), egui::StrokeKind::Inside);
                text(p, r.center(), Align2::CENTER_CENTER, &format!("Achievement: {name}"), semibold(11.5), alpha(Color32::from_rgb(160, 220, 255), a));
            }
        }
        if let (Some((name, t0)), None, None) = (&self.wonder_toast, self.toast, self.ach_toast) {
            let a = milestones::alpha(t - t0);
            if a <= 0.0 && t - t0 > 0.3 { self.wonder_toast = None; } else {
                let r = Rect::from_min_size(tl + Vec2::new(2.0, 48.0), Vec2::new(250.0, 24.0));
                p.rect_filled(r, 12.0, alpha(Color32::from_rgb(40, 32, 8), 0.85 * a));
                p.rect_stroke(r, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(255, 215, 90), 0.8 * a)), egui::StrokeKind::Inside);
                text(p, r.center(), Align2::CENTER_CENTER, &format!("Wonder lit: {name}"), semibold(11.5), alpha(Color32::from_rgb(255, 225, 130), a));
            }
        }
        if let (Some((n, t0)), None, None, None) = (self.streak_toast, self.toast, self.ach_toast, &self.wonder_toast) {
            let a = milestones::alpha(t - t0);
            if a <= 0.0 && t - t0 > 0.3 { self.streak_toast = None; } else { streak::draw_toast(p, tl + Vec2::new(2.0, 48.0), a, n); }
        }
        if let (Some(t0), None, None, None, None) = (self.rate.toast, self.toast, self.ach_toast, &self.wonder_toast, self.streak_toast) { let a = milestones::alpha(t - t0); if a <= 0.0 && t - t0 > 0.3 { self.rate.toast = None; } else { rate::draw_toast(p, tl + Vec2::new(2.0, 48.0), a, self.save.best_rate); } }
    }
}
