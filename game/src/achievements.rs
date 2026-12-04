//! Achievements: derived from `Save` numbers (so they are saved for free), shown under the stats rows.
use super::*;

/// Name and whether it's earned, in display order.
pub fn list(s: &save::Save) -> Vec<(&'static str, bool)> {
    vec![
        ("First Wonder", !s.wonders.is_empty()),
        ("7-day streak", s.best_streak >= 7),
        ("10 steps in a day", s.best_steps_day >= 10),
        ("Combo of 5", s.best_combo >= 5),
        ("10k Matter", s.lifetime >= 10_000),
    ]
}

/// Counts `n` finished steps on day `today`; a new day restarts the daily count. Updates the best day.
pub fn note_steps(s: &mut save::Save, n: u32, today: u64) {
    if n == 0 { return; }
    if s.steps_day != today { s.steps_day = today; s.steps_day_n = 0; }
    s.steps_day_n = s.steps_day_n.saturating_add(n);
    s.best_steps_day = s.best_steps_day.max(s.steps_day_n);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_count_per_day() {
        let mut s = save::Save::default();
        note_steps(&mut s, 6, 100);
        note_steps(&mut s, 5, 100);
        assert_eq!(s.best_steps_day, 11);
        note_steps(&mut s, 2, 101);
        assert_eq!((s.steps_day_n, s.best_steps_day), (2, 11));
        assert!(list(&s)[2].1);
    }

    #[test]
    fn list_follows_save() {
        let mut s = save::Save::default();
        assert!(list(&s).iter().all(|a| !a.1));
        s.best_streak = 7;
        s.wonders.insert("p".into());
        let l = list(&s);
        assert!(l[0].1 && l[1].1 && !l[4].1);
    }
}
