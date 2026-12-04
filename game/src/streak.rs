//! Daily streak: consecutive days (UTC) on which Matter was earned. Pure maths; the day number comes from the caller.

/// Today as days since 1970-01-01 (UTC); 0 if the clock is before that.
pub fn today() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or(0) }

/// New `(last_day, streak)` after Matter was earned on `today`. Same day keeps it, next day adds one, a gap (or a clock set back) restarts at 1.
pub fn earned(last_day: u64, streak: u32, today: u64) -> (u64, u32) {
    if streak > 0 && today == last_day { (last_day, streak) }
    else if streak > 0 && today == last_day.saturating_add(1) { (today, streak.saturating_add(1)) }
    else { (today, 1) }
}

/// The streak to show: still alive today or yesterday, otherwise 0 (it ended).
pub fn shown(last_day: u64, streak: u32, today: u64) -> u32 { if streak > 0 && today <= last_day.saturating_add(1) { streak } else { 0 } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_by_day_and_resets_on_gap() {
        assert_eq!(earned(0, 0, 100), (100, 1));
        assert_eq!(earned(100, 1, 100), (100, 1));
        assert_eq!(earned(100, 1, 101), (101, 2));
        assert_eq!(earned(101, 2, 103), (103, 1));
        assert_eq!(earned(105, 4, 100), (100, 1));
        assert_eq!(earned(u64::MAX, 3, 5), (5, 1));
    }

    #[test]
    fn shown_expires() {
        assert_eq!(shown(100, 3, 100), 3);
        assert_eq!(shown(100, 3, 101), 3);
        assert_eq!(shown(100, 3, 102), 0);
        assert_eq!(shown(0, 0, 5), 0);
    }

    #[test]
    fn saturates_and_today_is_sane() {
        assert_eq!(earned(7, u32::MAX, 8), (8, u32::MAX));
        assert_eq!(shown(u64::MAX, 2, u64::MAX), 2);
        assert!(today() > 19_000);
    }
}
