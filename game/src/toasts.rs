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

    /// The daily-goal toast: shown for a few seconds after the goal bar flashes (it fires only on the unmet -> met change, so once per day), below every other toast.
    pub(crate) fn draw_goal_toast(&self, p: &Painter, tl: Pos2, t: f32) {
        if self.toast.is_some() || self.ach_toast.is_some() || self.wonder_toast.is_some() || self.streak_toast.is_some() || self.rate.toast.is_some() { return; }
        let a = milestones::alpha(t - self.goal_flash);
        if a <= 0.0 { return; }
        let r = Rect::from_min_size(tl + Vec2::new(2.0, 48.0), Vec2::new(250.0, 24.0));
        p.rect_filled(r, 12.0, alpha(Color32::from_rgb(40, 32, 8), 0.85 * a));
        p.rect_stroke(r, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(255, 215, 90), 0.8 * a)), egui::StrokeKind::Inside);
        text(p, r.center(), Align2::CENTER_CENTER, &goal_label(crate::achievements::DAILY_GOAL), semibold(11.5), alpha(Color32::from_rgb(255, 225, 130), a));
    }
}

impl GameView {
    /// The first-upgrade toast for a system, shown only when no other toast is up and the goal toast is not fading.
    pub(crate) fn draw_first_toast(&mut self, p: &Painter, tl: Pos2, t: f32) {
        let Some((name, t0)) = &self.first_toast else { return };
        let a = milestones::alpha(t - t0);
        if a <= 0.0 && t - t0 > 0.3 { self.first_toast = None; return; }
        if self.toast.is_some() || self.ach_toast.is_some() || self.wonder_toast.is_some() || self.streak_toast.is_some() || self.rate.toast.is_some() || milestones::alpha(t - self.goal_flash) > 0.0 { return; }
        let r = Rect::from_min_size(tl + Vec2::new(2.0, 48.0), Vec2::new(250.0, 24.0));
        p.rect_filled(r, 12.0, alpha(Color32::from_rgb(10, 36, 28), 0.85 * a));
        p.rect_stroke(r, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(110, 230, 180), 0.8 * a)), egui::StrokeKind::Inside);
        text(p, r.center(), Align2::CENTER_CENTER, &first_label(name), semibold(11.5), alpha(Color32::from_rgb(150, 240, 200), a));
    }
}

impl GameView {
    /// The "one step from a Wonder" toast, shown only when no other toast is up.
    pub(crate) fn draw_one_step_toast(&mut self, p: &Painter, tl: Pos2, t: f32) {
        let Some((name, t0)) = &self.one_step_toast else { return };
        let a = milestones::alpha(t - t0);
        if a <= 0.0 && t - t0 > 0.3 { self.one_step_toast = None; return; }
        if self.toast.is_some() || self.ach_toast.is_some() || self.wonder_toast.is_some() || self.streak_toast.is_some() || self.rate.toast.is_some() || self.first_toast.is_some() || milestones::alpha(t - self.goal_flash) > 0.0 { return; }
        let r = Rect::from_min_size(tl + Vec2::new(2.0, 48.0), Vec2::new(250.0, 24.0));
        p.rect_filled(r, 12.0, alpha(Color32::from_rgb(40, 32, 8), 0.85 * a));
        p.rect_stroke(r, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(255, 215, 90), 0.8 * a)), egui::StrokeKind::Inside);
        text(p, r.center(), Align2::CENTER_CENTER, &one_step_label(name), semibold(11.5), alpha(Color32::from_rgb(255, 225, 130), a));
    }
}

impl GameView {
    /// The "Back from the void" toast for a stale (10m+) needs-you chat answered, shown only when no other toast is up.
    pub(crate) fn draw_void_toast(&mut self, p: &Painter, tl: Pos2, t: f32) {
        let Some(t0) = self.void_toast else { return };
        let a = milestones::alpha(t - t0);
        if a <= 0.0 && t - t0 > 0.3 { self.void_toast = None; return; }
        if self.toast.is_some() || self.ach_toast.is_some() || self.wonder_toast.is_some() || self.streak_toast.is_some() || self.rate.toast.is_some() || self.first_toast.is_some() || self.one_step_toast.is_some() || milestones::alpha(t - self.goal_flash) > 0.0 { return; }
        let r = Rect::from_min_size(tl + Vec2::new(2.0, 48.0), Vec2::new(250.0, 24.0));
        p.rect_filled(r, 12.0, alpha(Color32::from_rgb(24, 16, 40), 0.85 * a));
        p.rect_stroke(r, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(190, 150, 255), 0.8 * a)), egui::StrokeKind::Inside);
        text(p, r.center(), Align2::CENTER_CENTER, VOID_LABEL, semibold(11.5), alpha(Color32::from_rgb(210, 185, 255), a));
    }
}

/// Text of the stale-answer toast.
pub(crate) const VOID_LABEL: &str = "Back from the void: stale chat answered";

/// A needs-you chat that waited `secs` scene seconds counts as stale (10+ minutes, same as `comms::is_stale`).
pub(crate) fn is_stale_wait(secs: f32) -> bool { secs > 600.0 }

/// True when a step just took a board from 2+ left to exactly 1 left (`was` and `now` are done counts of `total` steps).
pub(crate) fn one_step_left(was: usize, now: usize, total: usize) -> bool { now > was && total >= 2 && now + 1 == total }

/// Text of the one-step toast for system `name`.
pub(crate) fn one_step_label(name: &str) -> String { format!("One step from a Wonder: {name}") }

/// Text of the first-upgrade toast for system `name`.
pub(crate) fn first_label(name: &str) -> String { format!("First upgrade: {name}") }

/// Text of the daily-goal toast for a goal of `goal` steps.
pub(crate) fn goal_label(goal: u32) -> String { format!("Daily goal reached: {goal} steps") }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_step_left_only_when_reaching_last_step() {
        assert!(one_step_left(2, 3, 4));
        assert!(!one_step_left(3, 4, 4));
        assert!(!one_step_left(3, 3, 4));
        assert!(!one_step_left(0, 1, 1));
        assert!(!one_step_left(1, 2, 4));
        assert!(one_step_label("a").contains('a'));
    }

    #[test]
    fn stale_wait_needs_over_ten_minutes() {
        assert!(!is_stale_wait(600.0));
        assert!(is_stale_wait(601.0));
        assert!(!is_stale_wait(5.0));
        assert!(VOID_LABEL.starts_with("Back"));
    }

    #[test]
    fn first_label_names_the_system() { assert_eq!(first_label("alpha"), "First upgrade: alpha"); }

    #[test]
    fn first_buy_only_before_any_system_upgrade() {
        let mut s = crate::save::Save::default();
        assert!(crate::upgrades::is_first_buy(&s, "p", 0));
        s.set_level("p", crate::upgrades::CATALOGUE[0].key, 1);
        assert!(!crate::upgrades::is_first_buy(&s, "p", 0));
        assert!(crate::upgrades::is_first_buy(&s, "q", 0));
    }

    #[test]
    fn all_toasts_at_once_draw_in_priority_order() {
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        let mut v = GameView::new().without_save();
        v.toast = Some((100, 0.0));
        v.ach_toast = Some(("a", 0.0));
        v.wonder_toast = Some(("w".to_string(), 0.0));
        v.streak_toast = Some((3, 0.0));
        v.rate.toast = Some(0.0);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut run = |t: f32| {
            let mut raw = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
            let mut out = ctx.run_ui(raw, |ui| { let p = ui.painter().clone(); v.draw_toasts(&p, Pos2::ZERO, t); });
            let _ = ctx.tessellate(std::mem::take(&mut out.shapes), 1.0);
            out.textures_delta.clear();
        };
        run(0.5);
        run(60.0);
        assert!(v.toast.is_none() && v.ach_toast.is_none() && v.wonder_toast.is_none() && v.streak_toast.is_none() && v.rate.toast.is_none());
    }

    #[test]
    fn empty_text_toasts_draw_without_panic() {
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        let mut v = GameView::new().without_save();
        v.ach_toast = Some(("", 0.0));
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut run = |v: &mut GameView, t: f32| {
            let mut raw = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
            let mut out = ctx.run_ui(raw, |ui| { let p = ui.painter().clone(); v.draw_toasts(&p, Pos2::ZERO, t); });
            let _ = ctx.tessellate(std::mem::take(&mut out.shapes), 1.0);
            out.textures_delta.clear();
        };
        run(&mut v, 0.5);
        v.ach_toast = None;
        v.wonder_toast = Some((String::new(), 0.0));
        run(&mut v, 0.5);
        v.wonder_toast = None;
        run(&mut v, 0.5);
    }

    #[test]
    fn goal_label_names_the_goal() { assert_eq!(goal_label(5), "Daily goal reached: 5 steps"); }
}
