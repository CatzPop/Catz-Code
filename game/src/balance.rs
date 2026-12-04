// Pacing check: a made-up work day fed through the real economy and upgrade tables with a greedy buyer.
// Pure, test-only numbers; the game itself only uses `decompressor_gain`.

use crate::upgrades;

/// Decompressor (global) bonus on a gain, rounded down but never below the plain gain. `rem` keeps the fraction.
pub fn decompressor_gain(gain: u64, level: u32, rem: &mut u64) -> u64 {
    let pct = upgrades::find("decompressor").map(|u| u.effect_pct(level) as u64).unwrap_or(0);
    let scaled = gain.saturating_mul(pct).saturating_add(*rem);
    *rem = scaled % 100;
    gain.saturating_add(scaled / 100)
}

/// Extra Matter on `base` for a system upgrade `key` at `level` (Beacon: token Matter, Observatory: steps, Shipyard: chats).
/// Returns only the extra; `rem` keeps the fraction (in hundredths).
pub fn system_extra(base: u64, key: &str, level: u32, rem: &mut u64) -> u64 {
    let pct = upgrades::find(key).map(|u| u.effect_pct(level) as u64).unwrap_or(0);
    let scaled = base.saturating_mul(pct).saturating_add(*rem);
    *rem = scaled % 100;
    scaled / 100
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::economy::{income, Events};
    use crate::upgrades::Scope;

    /// One typical work day: ~12M tokens, 25 chats finished, 4 board steps.
    const DAY: Events = Events { tokens: 12_000_000, chats_done: 25, steps_done: 4 };

    /// Plays `days` days with `systems` systems; buys the cheapest next upgrade each time. Returns (matter spent, upgrades bought, day of first buy).
    fn play(days: u32, systems: usize) -> (u64, u32, Option<u32>) {
        let (mut matter, mut carry, mut rem, mut deco, mut tele, mut tele_rem) = (0u64, 0u64, 0u64, 0u32, 0u32, 0u64);
        let mut levels = vec![[0u32; 3]; systems];
        let mut perk_rem = vec![[0u64; 3]; systems];
        let (mut spent, mut bought, mut first) = (0u64, 0u32, None);
        for day in 1..=days {
            let g = income(DAY, &mut carry);
            // the day's work is spread evenly over the systems; each system's perks add extra on its share
            let n = systems.max(1) as u64;
            let shares = [DAY.tokens / crate::economy::TOKENS_PER_MATTER / n, crate::economy::STEP_DONE * DAY.steps_done as u64 / n, crate::economy::CHAT_DONE * DAY.chats_done as u64 / n];
            let mut extra = 0u64;
            for (si, lv) in levels.iter().enumerate() {
                for k in 0..3 { extra += system_extra(shares[k], upgrades::CATALOGUE[k].key, lv[k], &mut perk_rem[si][k]); }
            }
            // Telescope: global, extra on every finished step
            extra += system_extra(crate::economy::STEP_DONE * DAY.steps_done as u64, "telescope", tele, &mut tele_rem);
            matter += decompressor_gain(g.saturating_add(extra), deco, &mut rem);
            loop {
                // cheapest affordable next level across everything
                let mut best: Option<(u64, Option<(usize, usize)>)> = None;
                for (si, lv) in levels.iter().enumerate() {
                    // Relay has no Matter effect, so the sim never buys it
                    for (ui, u) in upgrades::of_scope(Scope::System).enumerate().filter(|(_, u)| u.key != "relay") {
                        if let Some(c) = u.cost(lv[ui]) { if c <= matter && best.is_none_or(|b| c < b.0) { best = Some((c, Some((si, ui)))); } }
                    }
                }
                if let Some(u) = upgrades::find("decompressor") { if let Some(c) = u.cost(deco) { if c <= matter && best.is_none_or(|b| c < b.0) { best = Some((c, None)); } } }
                if let Some(u) = upgrades::find("telescope") { if let Some(c) = u.cost(tele) { if c <= matter && best.is_none_or(|b| c < b.0) { best = Some((c, Some((usize::MAX, 0)))); } } }
                let Some((c, which)) = best else { break };
                matter -= c; spent += c; bought += 1; first.get_or_insert(day);
                match which { Some((usize::MAX, _)) => tele += 1, Some((si, ui)) => levels[si][ui] += 1, None => deco += 1 }
            }
        }
        (spent, bought, first)
    }

    #[test]
    fn decompressor_gain_keeps_fractions() {
        let mut rem = 0;
        assert_eq!(decompressor_gain(10, 0, &mut rem), 10);
        let total: u64 = (0..20).map(|_| decompressor_gain(1, 1, &mut rem)).sum();
        assert_eq!(total, 21); // 20 base + 20 * 5% = 1
        assert_eq!(decompressor_gain(u64::MAX, 10, &mut rem), u64::MAX);
    }

    #[test]
    fn system_extra_scales_and_keeps_fraction() {
        let mut rem = 0;
        assert_eq!(system_extra(10, "beacon", 0, &mut rem), 0);
        assert_eq!(system_extra(10, "nope", 5, &mut rem), 0);
        assert_eq!(system_extra(10, "beacon", 5, &mut rem), 5); // +50%
        let total: u64 = (0..10).map(|_| system_extra(1, "beacon", 1, &mut rem)).sum();
        assert_eq!(total, 1); // 10 x 10%
        assert_eq!(system_extra(u64::MAX, "shipyard", 10, &mut rem), u64::MAX / 100);
    }

    #[test]
    fn first_upgrade_comes_on_day_one() { assert_eq!(play(1, 3).2, Some(1)); }

    #[test]
    fn a_week_feels_like_progress_but_not_everything() {
        let (_, bought, _) = play(7, 3);
        assert!(bought >= 10, "a week should buy a good few levels, got {bought}");
        assert!(bought < 3 * 3 * 10 + 20,"a week must not max everything");
    }

    #[test]
    fn maxing_a_small_empire_takes_weeks_not_years() {
        let full = 3 * 3 * 10 + 10 + 10; // + Decompressor + Telescope
        assert!(play(20, 3).1 < full, "3 systems maxed in 20 days is too fast");
        assert_eq!(play(365, 3).1, full, "3 systems should be maxed within a year");
    }
}
