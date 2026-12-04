// The HUD block at the top left/right: title, MATTER readout, attention badge, burn pill and the subtitle line.
use crate::look::*;
use crate::paint::text;
use crate::{hud, milestones, rate, streak, wonders, GameView, Layout, ASK, SUB};
use crate::world::World;
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2};

impl GameView {
    /// Draws the title, MATTER, combo badge, burn pill (a click toggles it) and subtitle; `tl` is the title's top-left.
    pub(crate) fn draw_title_hud(&mut self, ui: &mut egui::Ui, p: &Painter, lay: &Layout, rect: Rect, snap: &World, (systems, chats): (usize, usize), sys_counts: &[(&str, usize)], five: Option<f32>, t: f32) {
        let tl = rect.left_top() + Vec2::new(20.0, 16.0);
        text(p, tl + Vec2::new(1.5, 1.5), Align2::LEFT_TOP, "SINGULARITY", bold(22.0), alpha(Color32::from_rgb(255, 120, 40), 0.45));
        text(p, tl, Align2::LEFT_TOP, "SINGULARITY", bold(22.0), Color32::WHITE);
        let mt = format!("{} MATTER", self.save.matter);
        let msz = hud::matter_size(lay.comms.left() - 16.0 - (tl.x + 175.0), mt.chars().count());
        text(p, Pos2::new(lay.comms.left() - 16.0, tl.y + (22.0 - msz) * 0.5), Align2::RIGHT_TOP, &mt, bold(msz), Color32::from_rgb(255, 170, 70));
        let streak = self.combo.streak(t);
        if streak > 0 {
            let left = self.combo.time_left(t);
            let at = Pos2::new(lay.comms.left() - 16.0, tl.y + 26.0);
            let r = text(p, at, Align2::RIGHT_TOP, &format!("ATTENTION x{}.{}", self.combo.percent(t) / 100, self.combo.percent(t) % 100 / 10), semibold(12.0), alpha(ASK, 0.7 + 0.3 * left));
            let bar = Rect::from_min_size(Pos2::new(r.left(), r.bottom() + 2.0), Vec2::new(r.width(), 2.0));
            p.rect_filled(bar, 1.0, alpha(ASK, 0.2));
            p.rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * left, 2.0)), 1.0, ASK);
            let _ = ui.interact(r.expand2(Vec2::new(0.0, 4.0)), ui.scope_id().with("game_combo_hover"), egui::Sense::hover()).on_hover_text(self.combo.tip(t));
        }
        // Burn bright pill under the combo badge: opt in to more Matter near the limit. Only the game's Matter; real usage is untouched.
        let (tiny, burn_w) = (rect.width() < 700.0, if rect.width() < 700.0 { 70.0 } else if rect.width() < 900.0 { 128.0 } else { 150.0 });
        let burn_rect = Rect::from_min_size(Pos2::new(lay.comms.left() - if rect.width() < 900.0 { 28.0 } else { 16.0 } - burn_w, tl.y + 46.0), Vec2::new(burn_w, 20.0));
        let pills = crate::achievements::bars_fit(rect.width(), rect.height()); // small scenes: pills would sit on system labels
        let bresp = ui.interact(burn_rect, ui.scope_id().with("game_burn"), if pills { egui::Sense::click() } else { egui::Sense::hover() });
        if pills && bresp.clicked() { self.burn.toggle(); }
        if pills && bresp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
        if pills {
            let on = self.burn.on;
            let col = if on { Color32::from_rgb(0xff, 0xc8, 0x70) } else { DIM };
            p.rect_filled(burn_rect, 10.0, alpha(col, if on { 0.2 } else { 0.08 }));
            p.rect_stroke(burn_rect, 10.0, Stroke::new(1.0, alpha(col, if bresp.hovered() { 0.9 } else { 0.5 })), egui::StrokeKind::Inside);
            let word = if tiny { "BURN" } else { "BURN BRIGHT" };
            let label = if on { format!("{word} x{}.{:02}", self.burn.percent(five) / 100, self.burn.percent(five) % 100) } else { format!("{word} off") };
            text(p, burn_rect.center(), Align2::CENTER_CENTER, &label, semibold(10.5), col);
        }
        let _ = bresp.on_hover_text(self.burn.tip(five));
        let wn = self.save.wonders.len();
        let wtxt = if wn > 0 { format!(" · {wn} wonder{} +{}%", if wn == 1 { "" } else { "s" }, wonders::bonus_pct(wn)) } else { String::new() };
        let sd = streak::shown(self.save.last_day, self.save.streak, streak::today());
        let wtxt = if sd > 0 { format!("{wtxt} · {sd}-day streak") } else { wtxt };
        self.rate.sample(t, self.save.lifetime);
        let wtxt = match self.rate.per_min() {
            Some(r) if r > 0 => { if rate::beaten(self.save.best_rate, r, self.rate.toasted) && self.loaded { self.rate.toast = Some(t); self.rate.toasted = true; } if r > self.save.best_rate { self.save.best_rate = r; self.save.best_rate_day = streak::today(); self.dirty = true; } format!("{wtxt} · +{r}/min") }
            _ => wtxt,
        };
        let room = lay.comms.left() - 16.0 - (tl.x + 2.0);
        let sub = hud::subtitle(systems, chats, snap.tokens_today, self.save.lifetime, &wtxt, room);
        text(p, tl + Vec2::new(2.0, 30.0), Align2::LEFT_TOP, &sub, FontId::monospace(11.0), SUB);
        let sub_rect = Rect::from_min_size(tl + Vec2::new(2.0, 28.0), Vec2::new((sub.chars().count() as f32 * 6.8).min(room), 16.0));
        ui.interact(sub_rect, ui.scope_id().with("game_matter_hover"), egui::Sense::hover()).on_hover_text(milestones::hover(self.save.lifetime, self.rate.per_min()) + &milestones::spent_line(self.save.spent, self.save.lifetime) + &milestones::best_rate_line(self.save.best_rate, self.save.best_rate_day, streak::today()) + &milestones::best_day_line(if self.save.matter_day == streak::today() { self.save.matter_day_n } else { 0 }, self.save.best_matter_day));
        // The "N systems" words list the system names (registered after the whole-line hover, so it wins there).
        let sys_w = (systems.to_string().chars().count() + if systems == 1 { 7 } else { 8 }) as f32 * 6.8;
        if sub.chars().count() as f32 * 6.8 <= room && sys_w <= sub_rect.width() {
            let names: Vec<&str> = snap.projects.iter().map(|p| p.name.as_str()).collect();
            ui.interact(Rect::from_min_size(sub_rect.min, Vec2::new(sys_w, sub_rect.height())), ui.scope_id().with("game_systems_hover"), egui::Sense::hover()).on_hover_text(hud::systems_tip(&names, 8));
            // "N worlds" sits after "N systems · ".
            let wx = (sys_w / 6.8) + 3.0;
            let wl = (chats.to_string().chars().count() + if chats == 1 { 6 } else { 7 }) as f32;
            if (wx + wl) * 6.8 <= sub_rect.width() {
                ui.interact(Rect::from_min_size(sub_rect.min + Vec2::new(wx * 6.8, 0.0), Vec2::new(wl * 6.8, sub_rect.height())), ui.scope_id().with("game_worlds_hover"), egui::Sense::hover()).on_hover_text(hud::worlds_tip(sys_counts, 3));
                // The tokens part follows "N worlds · " and ends after the word "today".
                let tx = wx + wl + 3.0;
                let tend = sub.find("today").map(|b| sub[..b].chars().count() as f32 + 5.0).unwrap_or(0.0);
                if tend > tx && tend * 6.8 <= sub_rect.width() {
                    let per: Vec<(&str, u64)> = snap.projects.iter().enumerate().map(|(i, pr)| (pr.name.as_str(), snap.chats.iter().filter(|c| c.project == Some(i)).fold(0u64, |a, c| a.saturating_add(c.tokens_today.unwrap_or(0))))).collect();
                    ui.interact(Rect::from_min_size(sub_rect.min + Vec2::new(tx * 6.8, 0.0), Vec2::new((tend - tx) * 6.8, sub_rect.height())), ui.scope_id().with("game_tokens_hover"), egui::Sense::hover()).on_hover_text(hud::tokens_tip(&per, 3));
                }
            }
        }
        // The "N-day streak" words: current/best streak and the next milestone (registered last so it wins over the whole-line hover).
        if sd > 0 {
            if let Some(b) = sub.find("-day streak") {
                let sx = sub[..b].chars().count() as f32 - sd.to_string().chars().count() as f32;
                let sw = (sd.to_string().chars().count() + 11) as f32;
                if (sx + sw) * 6.8 <= sub_rect.width() {
                    ui.interact(Rect::from_min_size(sub_rect.min + Vec2::new(sx * 6.8, 0.0), Vec2::new(sw * 6.8, sub_rect.height())), ui.scope_id().with("game_streak_hover"), egui::Sense::hover()).on_hover_text(streak::tip(sd, self.save.best_streak));
                }
            }
        }
    }
}
