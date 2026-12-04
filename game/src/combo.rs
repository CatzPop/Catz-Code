// Attention combo: answering a "needs you" chat fast builds a streak that multiplies Matter income for a while.
// Pure state driven by the scene clock `t` (seconds); nothing here is saved (a combo is a live thing).

/// Answered within this many seconds: the streak grows.
pub const FAST: f32 = 45.0;
/// Answered within this many seconds (but not fast): the streak is kept, not grown.
pub const OK_WAIT: f32 = 180.0;
/// Seconds after the last streak step before the streak is gone.
pub const HOLD: f32 = 90.0;
/// Highest streak.
pub const MAX_STREAK: u32 = 10;
/// Extra income per streak step, in percent.
pub const PCT_PER_STEP: u64 = 10;

#[derive(Clone, Debug, Default)]
pub struct Combo { streak: u32, last: f32, /// Hundredths of a Matter not yet paid out.
    frac: u64 }

impl Combo {
    /// A chat that needed you was answered after `waited` seconds, at time `t`.
    pub fn answered(&mut self, waited: f32, t: f32) { self.answered_wide(waited, t, 0); }

    /// Same, with the "fast" and "ok" windows widened by `window_pct` percent (the Relay upgrade of that chat's system).
    pub fn answered_wide(&mut self, waited: f32, t: f32, window_pct: u32) {
        self.expire(t);
        let k = 1.0 + window_pct as f32 / 100.0;
        if waited <= FAST * k { self.streak = (self.streak + 1).min(MAX_STREAK); self.last = t; }
        else if waited <= OK_WAIT * k && self.streak > 0 { self.last = t; }
    }

    fn expire(&mut self, t: f32) { if self.streak > 0 && t - self.last > HOLD { self.streak = 0; } }

    /// Current streak (0 when it ran out).
    pub fn streak(&self, t: f32) -> u32 { if self.streak > 0 && t - self.last > HOLD { 0 } else { self.streak } }

    /// Income multiplier in percent (100 = none).
    pub fn percent(&self, t: f32) -> u64 { 100 + self.streak(t) as u64 * PCT_PER_STEP }

    /// 1.0 just after a streak step, falling to 0.0 when it runs out.
    pub fn time_left(&self, t: f32) -> f32 { if self.streak(t) == 0 { 0.0 } else { (1.0 - (t - self.last) / HOLD).clamp(0.0, 1.0) } }

    /// Hover text for the ATTENTION badge: what it is and how long it holds.
    pub fn tip(&self, t: f32) -> String {
        let n = self.streak(t);
        if n == 0 { return "Attention: answer a chat that needs you within a few minutes to start a Matter bonus.".to_string(); }
        let secs = (self.time_left(t) * HOLD).ceil() as u32;
        let cap = if n >= MAX_STREAK { " (max)" } else { "" };
        format!("Attention x{}.{}{cap}: {n} quick answers in a row. Holds {secs}s; answer another chat to keep and raise it.", self.percent(t) / 100, self.percent(t) % 100 / 10)
    }

    /// `gain` Matter with the bonus applied; the part of a Matter that doesn't fit is kept for the next call.
    pub fn apply(&mut self, gain: u64, t: f32) -> u64 {
        let total = gain.saturating_mul(self.percent(t)).saturating_add(self.frac);
        self.frac = total % 100;
        total / 100
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_answers_build_streak() {
        let mut c = Combo::default();
        for i in 0..3 { c.answered(10.0, i as f32); }
        assert_eq!(c.streak(3.0), 3);
        assert_eq!(c.percent(3.0), 130);
    }

    #[test]
    fn wider_window_counts_slower_answers() {
        let mut c = Combo::default();
        c.answered(60.0, 0.0);
        assert_eq!(c.streak(0.0), 0);
        c.answered_wide(60.0, 1.0, 50); // fast window 45 -> 67.5
        assert_eq!(c.streak(1.0), 1);
    }

    #[test]
    fn medium_answer_keeps_slow_does_nothing() {
        let mut c = Combo::default();
        c.answered(5.0, 0.0);
        c.answered(100.0, 50.0);
        assert_eq!(c.streak(50.0), 1, "a medium answer doesn't grow the streak");
        assert_eq!(c.streak(HOLD + 40.0), 1, "but it refreshes the timer");
        c.answered(500.0, 140.0);
        assert_eq!(c.streak(HOLD + 51.0), 0, "a very slow answer neither grows nor refreshes");
    }

    #[test]
    fn streak_runs_out_and_caps() {
        let mut c = Combo::default();
        for i in 0..30 { c.answered(1.0, i as f32); }
        assert_eq!(c.streak(30.0), MAX_STREAK);
        assert_eq!(c.percent(30.0), 100 + MAX_STREAK as u64 * PCT_PER_STEP);
        assert_eq!(c.streak(30.0 + HOLD + 1.0), 0);
        assert_eq!(c.percent(500.0), 100);
        c.answered(1.0, 500.0);
        assert_eq!(c.streak(500.0), 1);
    }

    #[test]
    fn apply_keeps_fractions() {
        let mut c = Combo::default();
        c.answered(1.0, 0.0); // +10%
        let total: u64 = (0..10).map(|_| c.apply(1, 0.0)).sum();
        assert_eq!(total, 11);
        assert_eq!(Combo::default().apply(7, 0.0), 7);
    }

    #[test]
    fn exact_edges_and_saturation() {
        let mut c = Combo::default();
        c.answered(FAST, 0.0);
        assert_eq!(c.streak(0.0), 1, "waiting exactly FAST still counts as fast");
        assert_eq!(c.streak(HOLD), 1, "streak lives through exactly HOLD seconds");
        assert_eq!(c.streak(HOLD + 0.01), 0);
        assert!(c.apply(u64::MAX, 0.0) / 100 > 0, "huge gain does not overflow-panic");
    }

    #[test]
    fn rapid_answers_never_pass_the_cap() {
        let mut c = Combo::default();
        for _ in 0..1000 { c.answered(0.0, 5.0); assert!(c.streak(5.0) <= MAX_STREAK); }
        assert_eq!(c.streak(5.0), MAX_STREAK);
        for _ in 0..1000 { c.answered_wide(100.0, 5.0, 400); }
        assert_eq!(c.streak(5.0), MAX_STREAK, "wide windows don't lift the cap");
        assert_eq!(c.percent(5.0), 100 + MAX_STREAK as u64 * PCT_PER_STEP);
    }

    #[test]
    fn tip_describes_state() {
        let mut c = Combo::default();
        assert!(c.tip(0.0).contains("start"));
        c.answered(1.0, 0.0);
        let s = c.tip(HOLD / 2.0);
        assert!(s.contains("x1.1") && s.contains("45s"), "{s}");
        assert!(c.tip(HOLD + 5.0).contains("start"));
    }

    #[test]
    fn time_left_falls() {
        let mut c = Combo::default();
        assert_eq!(c.time_left(0.0), 0.0);
        c.answered(1.0, 0.0);
        assert!((c.time_left(HOLD / 2.0) - 0.5).abs() < 1e-3);
        assert_eq!(c.time_left(HOLD + 5.0), 0.0);
    }
}
