//! Context pressure: a chat whose context window is nearly full wears a warning ring (it is about to need a fresh chat).

/// Context % where the warning starts.
pub const WARN_FROM: f64 = 80.0;

/// 0 below `WARN_FROM`, rising to 1 at 100% (smooth). Missing or non-finite values give 0.
pub fn pressure(context_pct: Option<f64>) -> f32 {
    let c = match context_pct { Some(c) if c.is_finite() => c, _ => return 0.0 };
    let x = ((c - WARN_FROM) / (100.0 - WARN_FROM)).clamp(0.0, 1.0) as f32;
    x * x * (3.0 - 2.0 * x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramps_from_threshold() {
        assert_eq!(pressure(None), 0.0);
        assert_eq!(pressure(Some(f64::NAN)), 0.0);
        assert_eq!(pressure(Some(79.0)), 0.0);
        assert_eq!(pressure(Some(100.0)), 1.0);
        assert_eq!(pressure(Some(250.0)), 1.0);
        let (a, b) = (pressure(Some(85.0)), pressure(Some(95.0)));
        assert!(a > 0.0 && a < b && b < 1.0);
    }
}
