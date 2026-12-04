//! Lifetime Matter milestones: a toast in the HUD when one is crossed.

/// Lifetime Matter thresholds, ascending.
pub const MARKS: [u64; 10] = [100, 1_000, 10_000, 100_000, 1_000_000, 10_000_000, 100_000_000, 1_000_000_000, 10_000_000_000, 100_000_000_000];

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

/// The next milestone above `life`, if any.
pub fn next(life: u64) -> Option<u64> { MARKS.iter().copied().find(|&m| m > life) }

/// Hover text for the Matter counter: the rate and how far the next milestone is.
pub fn hover(life: u64, per_min: Option<u64>) -> String {
    let mut s = match per_min { Some(r) if r > 0 => format!("Income: +{r} Matter/min (last 5 min)"), _ => "Income: no recent Matter".to_string() };
    match next(life) {
        Some(m) => {
            s += &format!("\nNext milestone: {} Matter ({} to go)", label(m), m - life);
            if let Some(r) = per_min.filter(|&r| r > 0) { let mins = (m - life).div_ceil(r); s += &format!(", about {}", if mins >= 120 { format!("{} h", mins / 60) } else { format!("{mins} min") }); }
        }
        None => s += "\nEvery milestone reached",
    }
    s
}

/// Extra hover line: Matter spent on upgrades vs earned in total. Empty when nothing was spent or earned yet.
pub fn spent_line(spent: u64, earned: u64) -> String {
    if spent == 0 || earned == 0 { return String::new(); }
    format!("\nSpent on upgrades: {} of {} earned ({}%)", label(spent), label(earned), (spent.min(earned) as u128 * 100 / earned as u128) as u64)
}

/// Extra hover line: best single day of Matter next to today's total. Empty when no best day is saved yet.
pub fn best_day_line(today: u64, best: u64) -> String {
    if best == 0 { return String::new(); }
    format!("\nBest day: {} Matter (today {})", label(best.max(today)), label(today))
}

/// Extra hover line: best Matter/min rate and the day it was set. Empty when no best rate is saved yet.
pub fn best_rate_line(best: u64, day: u64, today: u64) -> String {
    if best == 0 { return String::new(); }
    let when = match today.checked_sub(day) { _ if day == 0 => String::new(), Some(0) => " · today".to_string(), Some(1) => " · 1 day ago".to_string(), Some(n) => format!(" · {n} days ago"), None => String::new() };
    format!("\nBest rate: +{best}/min{when}")
}

/// Toast opacity after `age` seconds: quick fade in, slow fade out, 0 when over.
pub fn alpha(age: f32) -> f32 { ((age / 0.3).min(1.0) * (1.0 - ((age - (SHOW - 1.0)) / 1.0).clamp(0.0, 1.0))).clamp(0.0, 1.0) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_rate_line_shows_rate_and_age() {
        assert_eq!(best_rate_line(0, 5, 5), "");
        assert_eq!(best_rate_line(55, 100, 100), "\nBest rate: +55/min · today");
        assert_eq!(best_rate_line(55, 99, 100), "\nBest rate: +55/min · 1 day ago");
        assert_eq!(best_rate_line(55, 90, 100), "\nBest rate: +55/min · 10 days ago");
        assert_eq!(best_rate_line(55, 0, 100), "\nBest rate: +55/min");
        assert_eq!(best_rate_line(55, 101, 100), "\nBest rate: +55/min");
    }

    #[test]
    fn best_day_line_shows_best_and_today() {
        assert_eq!(best_day_line(5, 0), "");
        assert!(best_day_line(1_000, 5_000).contains("Best day: "));
        assert!(best_day_line(1_000, 5_000).contains("today "));
        // today above the saved best still reports it as the best
        assert_eq!(best_day_line(9, 3), best_day_line(9, 9));
        let _ = best_day_line(u64::MAX, u64::MAX);
    }

    #[test]
    fn crossing_finds_the_highest_mark() {
        assert_eq!(crossed(0, 99), None);
        assert_eq!(crossed(99, 100), Some(100));
        assert_eq!(crossed(100, 999), None);
        assert_eq!(crossed(0, 20_000), Some(10_000));
        assert_eq!(crossed(10_000, 10_005), None);
    }

    #[test]
    fn two_marks_in_one_frame_toast_only_the_highest_once() {
        assert_eq!(crossed(50, 1_500), Some(1_000));
        assert_eq!(crossed(1_500, 1_600), None);
        assert_eq!(crossed(0, u64::MAX), Some(100_000_000_000));
    }

    #[test]
    fn hover_text() {
        assert_eq!(next(0), Some(100));
        assert_eq!(next(100), Some(1_000));
        assert_eq!(next(10_000_000_000), Some(100_000_000_000));
        assert_eq!(next(100_000_000_000), None);
        let h = hover(40, Some(30));
        assert!(h.contains("+30 Matter/min") && h.contains("100 Matter (60 to go), about 2 min"), "{h}");
        assert!(hover(40, None).contains("no recent"));
        assert!(hover(u64::MAX, None).contains("Every milestone"));
    }

    #[test]
    fn spent_line_compares_spent_and_earned() {
        assert_eq!(spent_line(0, 500), "");
        assert_eq!(spent_line(5, 0), "");
        assert_eq!(spent_line(2_500, 10_000), "\nSpent on upgrades: 2k of 10k earned (25%)");
        assert!(spent_line(900, 100).contains("(100%)"));
    }

    #[test]
    fn labels_and_fade() {
        assert_eq!(label(100), "100");
        assert_eq!(label(1_000), "1k");
        assert_eq!(label(100_000), "100k");
        assert_eq!(label(10_000_000), "10M");
        assert_eq!(label(1_000_000_000), "1B");
        assert_eq!(label(100_000_000_000), "100B");
        assert_eq!(crossed(10_000_000_000, 100_000_000_000), Some(100_000_000_000));
        assert!(alpha(0.0) < 0.01 && alpha(2.0) > 0.99 && alpha(SHOW) < 0.01);
    }
}
