//! Sector events: now and then a meteor shower crosses a random star system and drops a small one-off Matter bonus.

/// Seconds until the next shower after one fired (or after the scene came back on screen): 150..=330.
pub fn gap(seq: u32) -> f32 { 150.0 + (mix(seq) % 181) as f32 }

/// Seconds a shower is drawn.
pub const SHOW: f32 = 3.2;

/// Which of `n` systems the shower with this sequence number crosses (None when there are none).
pub fn pick(n: usize, seq: u32) -> Option<usize> { if n == 0 { None } else { Some((mix(seq ^ 0x9e37) as usize) % n) } }

/// Matter a shower drops: a small base that grows slowly with lifetime Matter, capped.
pub fn reward(lifetime: u64) -> u64 { 20 + (lifetime / 500).min(2_000) }

/// True when a shower is due: a schedule exists and `t` has reached it.
pub fn due(next_at: f32, t: f32) -> bool { next_at.is_finite() && t >= next_at }

fn mix(x: u32) -> u32 {
    let mut h = x.wrapping_mul(0x85eb_ca6b) ^ 0xc2b2_ae35;
    h ^= h >> 15; h = h.wrapping_mul(0x2c1b_3c6d); h ^= h >> 12;
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_stay_in_range_and_vary() {
        let g: Vec<f32> = (0..50).map(gap).collect();
        assert!(g.iter().all(|&x| (150.0..=330.0).contains(&x)));
        assert!(g.iter().any(|&x| x != g[0]));
    }

    #[test]
    fn pick_is_in_range_and_none_when_empty() {
        assert_eq!(pick(0, 3), None);
        for s in 0..40 { assert!(pick(5, s).is_some_and(|i| i < 5)); }
    }

    #[test]
    fn reward_is_small_and_capped() {
        assert_eq!(reward(0), 20);
        assert_eq!(reward(u64::MAX), 2_020);
    }

    #[test]
    fn due_needs_a_schedule() {
        assert!(!due(f32::NEG_INFINITY, 10.0));
        assert!(!due(100.0, 99.0));
        assert!(due(100.0, 100.0));
    }
}
