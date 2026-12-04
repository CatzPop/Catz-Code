// Hole flare and "burn bright": near the plan limit the hole flares; the player can opt in to burning bright for more Matter.
// Pure state, nothing saved (a toggle for the current run). It never changes real usage: it only scales the game's own Matter.

/// Usage (0..1) where the flare starts.
pub const FLARE_FROM: f32 = 0.70;
/// Extra Matter in percent while burning, at 0% usage and at 100% usage.
pub const BURN_MIN_PCT: u64 = 20;
pub const BURN_MAX_PCT: u64 = 80;

/// 0 below `FLARE_FROM`, rising to 1 at full usage (smooth).
pub fn flare(usage: Option<f32>) -> f32 {
    let u = usage.filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0);
    let x = ((u - FLARE_FROM) / (1.0 - FLARE_FROM)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Weekly usage (0..1) where the eclipse corona appears.
pub const CORONA_FROM: f32 = 0.90;

/// Strength of the thin white eclipse corona: 0 below 90% weekly usage, 1 at 100%.
pub fn corona(week: Option<f32>) -> f32 {
    let w = week.unwrap_or(0.0);
    if !w.is_finite() || w < CORONA_FROM { return 0.0; }
    ((w - CORONA_FROM) / (1.0 - CORONA_FROM)).clamp(0.0, 1.0) * 0.5 + 0.5
}

/// Draws the corona: a thin white ring hugging the hole, gently pulsing.
pub fn draw_corona(p: &egui::Painter, c: egui::Pos2, rh: f32, week: Option<f32>, t: f32) {
    let k = corona(week);
    if k <= 0.0 { return; }
    let t = if t.is_finite() { t } else { 0.0 };
    let pulse = 0.85 + 0.15 * (t * 1.6).sin();
    for (i, (r, w, a)) in [(1.32f32, 1.2f32, 150.0f32), (1.4, 2.4, 60.0), (1.52, 4.0, 22.0)].into_iter().enumerate() {
        let _ = i;
        let al = (a * k * pulse) as u8;
        p.circle_stroke(c, rh * r, egui::Stroke::new(w, egui::Color32::from_rgba_unmultiplied(255, 255, 255, al)));
    }
}

#[derive(Clone, Debug, Default)]
pub struct Burn { pub on: bool, /// Hundredths of a Matter not yet paid out.
    frac: u64 }

impl Burn {
    pub fn toggle(&mut self) { self.on = !self.on; }

    /// Income multiplier in percent (100 = none): the closer to the limit, the more it pays.
    pub fn percent(&self, usage: Option<f32>) -> u64 {
        if !self.on { return 100; }
        let u = usage.unwrap_or(0.0).clamp(0.0, 1.0);
        100 + BURN_MIN_PCT + ((BURN_MAX_PCT - BURN_MIN_PCT) as f32 * u).round() as u64
    }

    /// Hover text for the pill: the current multiplier and the 5h usage driving it.
    pub fn tip(&self, usage: Option<f32>) -> String {
        let pct = match usage { Some(u) if u.is_finite() => format!("{}%", (u.clamp(0.0, 1.0) * 100.0).round() as u32), _ => "unknown".to_string() };
        if self.on {
            let m = self.percent(usage);
            format!("Burning bright: x{}.{:02} Matter at 5h usage {pct}. Click to turn off. Only the game's Matter; your real usage is not changed.", m / 100, m % 100)
        } else {
            let m = BURN_MIN_PCT.max(0) + 100;
            let now = Burn { on: true, frac: 0 }.percent(usage);
            format!("Burn bright is off (5h usage {pct}). On, it would pay x{}.{:02} right now, from x{}.{:02} up to x{}.{:02} as you near the limit. Click to turn on.", now / 100, now % 100, m / 100, m % 100, (100 + BURN_MAX_PCT) / 100, (100 + BURN_MAX_PCT) % 100)
        }
    }

    /// `gain` with the bonus applied; the part of a Matter that doesn't fit is kept for the next call.
    pub fn apply(&mut self, gain: u64, usage: Option<f32>) -> u64 {
        let total = gain.saturating_mul(self.percent(usage)).saturating_add(self.frac);
        self.frac = total % 100;
        total / 100
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flare_ramps() {
        assert_eq!(flare(None), 0.0);
        assert_eq!(flare(Some(0.5)), 0.0);
        assert!(flare(Some(0.85)) > 0.0 && flare(Some(0.85)) < 1.0);
        assert_eq!(flare(Some(1.0)), 1.0);
        assert_eq!(flare(Some(9.0)), 1.0);
    }

    #[test]
    fn corona_only_near_weekly_limit() {
        assert_eq!(corona(None), 0.0);
        assert_eq!(corona(Some(0.89)), 0.0);
        assert!(corona(Some(0.9)) > 0.0);
        assert_eq!(corona(Some(1.0)), 1.0);
        assert_eq!(corona(Some(f32::NAN)), 0.0);
    }

    #[test]
    fn tip_shows_multiplier_and_usage() {
        let mut b = Burn::default();
        assert!(b.tip(Some(0.5)).contains("50%") && b.tip(Some(0.5)).contains("off"));
        assert!(b.tip(Some(0.5)).contains("would pay x1.50 right now") && b.tip(Some(1.0)).contains("would pay x1.80 right now"));
        b.toggle();
        assert!(b.tip(Some(1.0)).contains("x1.80") && b.tip(Some(1.0)).contains("100%"));
        assert!(b.tip(None).contains("unknown") && b.tip(Some(f32::NAN)).contains("x1.20"));
    }

    #[test]
    fn off_changes_nothing() { let mut b = Burn::default(); assert_eq!(b.percent(Some(1.0)), 100); assert_eq!(b.apply(7, Some(1.0)), 7); }

    #[test]
    fn burning_pays_more_near_the_limit() {
        let mut b = Burn::default(); b.toggle();
        assert_eq!(b.percent(Some(0.0)), 120);
        assert_eq!(b.percent(Some(1.0)), 180);
        assert!(b.percent(Some(0.9)) > b.percent(Some(0.2)));
    }

    #[test]
    fn bad_usage_values_are_harmless() {
        assert_eq!(flare(Some(f32::NAN)), 0.0);
        assert_eq!(flare(Some(f32::INFINITY)), 0.0);
        assert_eq!(corona(Some(f32::NAN)), 0.0);
    }

    #[test]
    fn fractions_carry() {
        let mut b = Burn::default(); b.toggle();
        let total: u64 = (0..10).map(|_| b.apply(1, Some(0.0))).sum();
        assert_eq!(total, 12);
    }
}
