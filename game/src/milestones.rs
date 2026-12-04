//! Lifetime Matter milestones: a toast in the HUD when one is crossed.

/// Lifetime Matter thresholds, ascending.
pub const MARKS: [u64; 9] = [100, 1_000, 10_000, 100_000, 1_000_000, 10_000_000, 100_000_000, 1_000_000_000, 10_000_000_000];

/// Seconds a toast stays up.
pub const SHOW: f32 = 5.0;

/// The highest milestone crossed when lifetime Matter goes from `before` to `after`, if any.
pub fn crossed(before: u64, after: u64) -> Option<u64> { MARKS.iter().rev().copied().find(|&m| before < m && after >= m) }

/// Short name of a milestone: 1000 -> "1k", 1_000_000 -> "1M".
pub fn label(m: u64) -> String {
    match m {
        0..=999 => m.to_string(),
        1_000..=999_999 => format!("{}k", m / 1_000),
        1_000_000..=999_999_999 => format!("{}M", m / 1_000_000),
        _ => format!("{}B", m / 1_000_000_000),
    }
}

/// Toast opacity after `age` seconds: quick fade in, slow fade out, 0 when over.
pub fn alpha(age: f32) -> f32 { ((age / 0.3).min(1.0) * (1.0 - ((age - (SHOW - 1.0)) / 1.0).clamp(0.0, 1.0))).clamp(0.0, 1.0) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_finds_the_highest_mark() {
        assert_eq!(crossed(0, 99), None);
        assert_eq!(crossed(99, 100), Some(100));
        assert_eq!(crossed(100, 999), None);
        assert_eq!(crossed(0, 20_000), Some(10_000));
        assert_eq!(crossed(10_000, 10_005), None);
    }

    #[test]
    fn labels_and_fade() {
        assert_eq!(label(100), "100");
        assert_eq!(label(1_000), "1k");
        assert_eq!(label(100_000), "100k");
        assert_eq!(label(10_000_000), "10M");
        assert_eq!(label(1_000_000_000), "1B");
        assert!(alpha(0.0) < 0.01 && alpha(2.0) > 0.99 && alpha(SHOW) < 0.01);
    }
}
