// Hole flare and "burn bright": near the plan limit the hole flares; the player can opt in to burning bright for more Matter.
// Pure state, nothing saved (a toggle for the current run). It never changes real usage: it only scales the game's own Matter.

/// Usage (0..1) where the flare starts.
pub const FLARE_FROM: f32 = 0.70;
/// Extra Matter in percent while burning, at 0% usage and at 100% usage.
pub const BURN_MIN_PCT: u64 = 20;
pub const BURN_MAX_PCT: u64 = 80;

/// 0 below `FLARE_FROM`, rising to 1 at full usage (smooth).
pub fn flare(usage: Option<f32>) -> f32 {
    let u = usage.unwrap_or(0.0).clamp(0.0, 1.0);
    let x = ((u - FLARE_FROM) / (1.0 - FLARE_FROM)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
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
    fn off_changes_nothing() { let mut b = Burn::default(); assert_eq!(b.percent(Some(1.0)), 100); assert_eq!(b.apply(7, Some(1.0)), 7); }

    #[test]
    fn burning_pays_more_near_the_limit() {
        let mut b = Burn::default(); b.toggle();
        assert_eq!(b.percent(Some(0.0)), 120);
        assert_eq!(b.percent(Some(1.0)), 180);
        assert!(b.percent(Some(0.9)) > b.percent(Some(0.2)));
    }

    #[test]
    fn fractions_carry() {
        let mut b = Burn::default(); b.toggle();
        let total: u64 = (0..10).map(|_| b.apply(1, Some(0.0))).sum();
        assert_eq!(total, 12);
    }
}
