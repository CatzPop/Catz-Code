//! Splits one frame's Matter gain between the systems whose events caused it (for the per-system "earned here" line).
//! Approximate on purpose: combo, burn and Wonder bonuses are shared out by the same weights as the base income.

/// Weight of `n` events worth `matter_each` Matter (tokens count by their raw number).
pub fn weight_events(n: u64, matter_each: u64) -> u64 { n.saturating_mul(matter_each).saturating_mul(crate::economy::TOKENS_PER_MATTER) }

/// Shares `gain` out by `weights` (path, weight). Shares add up to `gain` exactly (the rounding rest goes to the heaviest path);
/// empty or all-zero weights give nothing.
pub fn split(gain: u64, weights: &[(String, u64)]) -> Vec<(String, u64)> {
    let total: u128 = weights.iter().map(|w| w.1 as u128).sum();
    if gain == 0 || total == 0 { return vec![]; }
    let mut out: Vec<(String, u64)> = weights.iter().filter(|w| w.1 > 0).map(|w| (w.0.clone(), ((gain as u128 * w.1 as u128) / total) as u64)).collect();
    let given: u64 = out.iter().map(|o| o.1).sum();
    let heavy = weights.iter().filter(|w| w.1 > 0).enumerate().max_by_key(|(_, w)| w.1).map(|(i, _)| i).unwrap_or(0);
    if let Some(o) = out.get_mut(heavy) { o.1 += gain - given; }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_add_up_to_the_gain() {
        let w = vec![("a".to_string(), 1), ("b".to_string(), 1), ("c".to_string(), 1)];
        let s = split(10, &w);
        assert_eq!(s.iter().map(|x| x.1).sum::<u64>(), 10);
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn nothing_without_weight_or_gain() {
        assert!(split(5, &[]).is_empty());
        assert!(split(5, &[("a".to_string(), 0)]).is_empty());
        assert!(split(0, &[("a".to_string(), 3)]).is_empty());
    }

    #[test]
    fn heavier_path_gets_more() {
        let s = split(9, &[("a".to_string(), 1), ("b".to_string(), 2)]);
        assert_eq!(s, vec![("a".to_string(), 3), ("b".to_string(), 6)]);
    }
}
