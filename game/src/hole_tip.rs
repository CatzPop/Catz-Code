//! Hover text for the black hole: the real 5h and week usage plus a plain-words hint (World has no reset times).

fn pct(v: Option<f32>) -> String {
    match v { Some(v) if v.is_finite() => format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round() as i32), _ => "no data".to_string() }
}

/// Name of a lifetime Matter tier (0..=10, as `ambient::tier`); out-of-range clamps to the last.
pub fn tier_name(tier: usize) -> &'static str {
    const NAMES: [&str; 11] = ["Void", "Speck", "Dust", "Pebble", "Rock", "Moon", "Planet", "Star", "Giant", "Quasar", "Singularity"];
    NAMES[tier.min(NAMES.len() - 1)]
}

/// Extra tooltip line: time since Matter last grew ("idle 12m"); empty when unknown or under 10 s.
pub fn idle_line(secs: Option<f32>) -> String {
    match secs {
        Some(s) if s.is_finite() && s >= 10.0 => {
            let s = s as u64;
            if s < 60 { format!("\nLast Matter: idle {s}s") } else if s < 3600 { format!("\nLast Matter: idle {}m", s / 60) } else { format!("\nLast Matter: idle {}h", s / 3600) }
        }
        _ => String::new(),
    }
}

/// Extra tooltip line: today's peak Matter/hour next to the current pace; empty until a rate was seen.
pub fn peak_line(peak_per_min: u64, now_per_min: Option<u64>) -> String {
    if peak_per_min == 0 { return String::new(); }
    format!("\nPeak today: ~{}/h (now ~{}/h)", peak_per_min.saturating_mul(60), now_per_min.unwrap_or(0).saturating_mul(60))
}

/// Extra tooltip line: chats finished today; empty at 0.
pub fn done_line(n: u32) -> String {
    match n { 0 => String::new(), 1 => "\n1 chat finished today".to_string(), n => format!("\n{n} chats finished today") }
}

/// Extra tooltip line: board steps done today; empty at 0.
pub fn steps_line(n: u32) -> String {
    match n { 0 => String::new(), 1 => "\n1 step done today".to_string(), n => format!("\n{n} steps done today") }
}

/// Extra tooltip line: lifetime Matter earned per 1k tokens fed (the upgrade multiplier in practice); empty below 1k tokens.
pub fn yield_line(lifetime: u64, tokens_fed: u64) -> String {
    if tokens_fed < 1000 { return String::new(); }
    let per_k = (lifetime as u128 * 1000 / tokens_fed as u128) as u64;
    format!("\nYield: {} Matter per 1k tokens", crate::look::fmt_tokens(per_k))
}

/// Pace suffix for the done line: " (2.5/h)" with 2+ finished and at least an hour into the (UTC) day; else empty.
pub fn done_pace(n: u32, secs_into_day: u64) -> String {
    if n < 2 || secs_into_day < 3600 { return String::new(); }
    format!("\n  pace {:.1} per hour", n as f64 * 3600.0 / secs_into_day as f64)
}

/// Seconds since the start of the current (UTC) day.
pub fn secs_into_day() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() % 86_400).unwrap_or(0) }

/// Extra tooltip line: "N busy · N need you · N idle" over all chats; empty with no chats.
pub fn levels_line(levels: impl Iterator<Item = crate::world::Level>) -> String {
    let s = crate::comms_tip::level_counts(levels);
    if s.is_empty() { s } else { format!("\n{s}") }
}

/// Extra tooltip line: the chat that used the most tokens today ("Top chat: name (1.2M)"); empty when none used any.
pub fn top_chat_line<'a>(chats: impl Iterator<Item = (&'a str, u64)>) -> String {
    match chats.filter(|c| c.1 > 0).max_by_key(|c| c.1) {
        Some((name, n)) => {
            let name: String = if name.chars().count() > 28 { name.chars().take(27).chain(std::iter::once('…')).collect() } else { name.to_string() };
            format!("\nTop chat today: {name} ({})", crate::look::fmt_tokens(n))
        }
        None => String::new(),
    }
}

/// Extra tooltip line: systems with a lit Wonder out of all systems; empty at 0 Wonders.
pub fn wonders_line(lit: usize, systems: usize) -> String {
    if lit == 0 { return String::new(); }
    format!("\nWonders lit: {} of {} system{}", lit, systems.max(lit), if systems.max(lit) == 1 { "" } else { "s" })
}

/// Extra tooltip line from `stats::closest_wonder` ("Closest Wonder: name · N left"); empty when None.
pub fn closest_wonder_line(c: Option<String>) -> String {
    match c { Some(c) => format!("\nClosest Wonder: {c}"), None => String::new() }
}

/// Extra tooltip line: how long the longest-waiting needs-you chat has waited ("Oldest wait: 12m"). `last_ts` are ms stamps (0 = unknown); empty when none known.
pub fn oldest_wait_line(last_ts: impl Iterator<Item = f64>, now: f64) -> String {
    let oldest = last_ts.filter(|&t| t > 0.0 && t.is_finite() && t <= now).fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.min(t))));
    match oldest {
        Some(t) => {
            let s = ((now - t) / 1000.0) as u64;
            if s < 60 { format!("\nOldest wait: {s}s") } else if s < 3600 { format!("\nOldest wait: {}m", s / 60) } else { format!("\nOldest wait: {}h {}m", s / 3600, s % 3600 / 60) }
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod oldest_wait_tests {
    use super::*;
    #[test]
    fn oldest_wait_picks_the_earliest_and_skips_unknown() {
        assert_eq!(oldest_wait_line(std::iter::empty(), 1e6), "");
        assert_eq!(oldest_wait_line([0.0].into_iter(), 1e6), "");
        assert_eq!(oldest_wait_line([990_000.0, 400_000.0, 0.0].into_iter(), 1_000_000.0), "\nOldest wait: 10m");
        assert_eq!(oldest_wait_line([970_000.0].into_iter(), 1_000_000.0), "\nOldest wait: 30s");
        assert_eq!(oldest_wait_line([0.5].into_iter(), 3_960_000.0), "\nOldest wait: 1h 5m");
    }
}

#[cfg(test)]
pub fn text(five: Option<f32>, week: Option<f32>, per_min: Option<u64>, needs_you: usize, lifetime: u64) -> String {
    text_today(five, week, per_min, needs_you, lifetime, 0, 0)
}

/// Tooltip for the hole. `five` and `week` are 0..1 fractions.
/// `per_min` is the current Matter rate; when positive the tooltip adds what that pace earns in an hour.
/// `needs_you` is how many chats wait on the user; when positive a line says so.
/// `lifetime` is the saved lifetime Matter; its tier name heads the tooltip.
/// `today` is tokens fed to the hole today and `busy` the chats working; each adds a line when above 0.
pub fn text_today(five: Option<f32>, week: Option<f32>, per_min: Option<u64>, needs_you: usize, lifetime: u64, today: u64, busy: usize) -> String {
    let work = match busy { 0 => String::new(), 1 => "\n1 chat working".to_string(), n => format!("\n{n} chats working") };
    let fed = if today > 0 { format!("\nFed today: {} tokens", crate::look::fmt_tokens(today)) } else { String::new() };
    let hint = match five {
        Some(v) if v.is_finite() && v >= 0.9 => "Almost at the 5h limit: it resets on its own, wait or slow down.",
        Some(v) if v.is_finite() && v >= 0.7 => "Getting close to the 5h limit.",
        Some(v) if v.is_finite() => "Plenty of 5h room left.",
        _ => "Usage numbers arrive once a chat has run.",
    };
    let earn = match per_min { Some(r) if r > 0 => format!("\nAt this pace: ~{} Matter per hour", r.saturating_mul(60)), _ => String::new() };
    let wait = match needs_you { 0 => String::new(), 1 => "\n1 chat waiting on you".to_string(), n => format!("\n{n} chats waiting on you") };
    let tier = crate::ambient::tier(lifetime);
    let next = match crate::milestones::next(lifetime) { Some(m) => format!("\nNext tier at {m} Matter ({} to go)", m.saturating_sub(lifetime)), None => String::new() };
    format!("{} hole (tier {tier})\n5h limit: {}\nWeek limit: {}{fed}\n{hint}{earn}{work}{wait}{next}", tier_name(tier), pct(five), pct(week))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_tier_line_shows_gap() {
        let m = crate::milestones::next(0).unwrap_or(1000);
        let s = text_today(Some(0.5), None, None, 0, m - 10, 0, 0);
        assert!(s.contains(&format!("Next tier at {m} Matter (10 to go)")));
        assert!(!text_today(Some(0.5), None, None, 0, u64::MAX, 0, 0).contains("Next tier"));
    }

    #[test]
    fn shows_both_percents_and_a_hint() {
        let s = text(Some(0.5), Some(0.25), Some(10), 0, 0);
        assert!(s.contains("5h limit: 50%") && s.contains("Week limit: 25%") && s.contains("Plenty") && s.contains("~600 Matter per hour"));
        assert!(text(Some(0.95), None, None, 0, 0).contains("Almost") && text(Some(0.95), None, None, 0, 0).contains("no data"));
        assert!(!text(Some(0.5), None, Some(0), 0, 0).contains("per hour") && !text(Some(0.5), None, None, 0, 0).contains("per hour"));
    }

    #[test]
    fn says_how_many_chats_wait() {
        assert!(!text(None, None, None, 0, 0).contains("waiting"));
        assert!(text(None, None, None, 1, 0).contains("1 chat waiting on you"));
        assert!(text(None, None, None, 3, 0).contains("3 chats waiting on you"));
    }

    #[test]
    fn names_the_next_tier_threshold() {
        assert!(text(None, None, None, 0, 0).ends_with("Next tier at 100 Matter (100 to go)"));
        assert!(text(None, None, None, 0, 100).ends_with("Next tier at 1000 Matter (900 to go)"));
        assert!(!text(None, None, None, 0, u64::MAX).contains("Next tier"));
    }

    #[test]
    fn wonders_line_counts_systems() {
        assert_eq!(wonders_line(0, 5), "");
        assert_eq!(wonders_line(2, 5), "\nWonders lit: 2 of 5 systems");
        assert_eq!(wonders_line(1, 1), "\nWonders lit: 1 of 1 system");
        assert_eq!(wonders_line(3, 2), "\nWonders lit: 3 of 3 systems");
    }

    #[test]
    fn closest_wonder_line_formats() {
        assert_eq!(closest_wonder_line(None), "");
        assert_eq!(closest_wonder_line(Some("a · 2 left".into())), "\nClosest Wonder: a · 2 left");
    }

    #[test]
    fn levels_line_counts_all_chats() {
        use crate::world::Level::*;
        assert_eq!(levels_line([Busy, You, Done].into_iter()), "\n1 busy · 1 needs you · 1 idle");
        assert_eq!(levels_line(std::iter::empty()), "");
    }

    #[test]
    fn top_chat_line_picks_the_biggest() {
        assert_eq!(top_chat_line(std::iter::empty()), "");
        assert_eq!(top_chat_line([("a", 0u64)].into_iter()), "");
        let s = top_chat_line([("small", 5u64), ("big", 2_000_000), ("mid", 90)].into_iter());
        assert!(s.starts_with("\nTop chat today: big (") && !s.contains("small"));
        assert!(top_chat_line([(&*"x".repeat(60), 1u64)].into_iter()).contains('…'));
    }

    #[test]
    fn done_pace_needs_two_and_an_hour() {
        assert_eq!(done_pace(1, 7200), "");
        assert_eq!(done_pace(5, 3599), "");
        assert_eq!(done_pace(4, 7200), "\n  pace 2.0 per hour");
    }

    #[test]
    fn yield_line_needs_tokens_and_survives_huge_values() {
        assert_eq!(yield_line(50, 999), "");
        assert_eq!(yield_line(500, 1000), "\nYield: 500 Matter per 1k tokens");
        assert!(yield_line(u64::MAX, 1000).starts_with("\nYield: "));
    }

    #[test]
    fn steps_line_counts_steps() {
        assert_eq!((steps_line(0), steps_line(1), steps_line(3)), (String::new(), "\n1 step done today".to_string(), "\n3 steps done today".to_string()));
    }

    #[test]
    fn done_line_counts_chats() {
        assert_eq!(done_line(0), "");
        assert_eq!(done_line(1), "\n1 chat finished today");
        assert_eq!(done_line(4), "\n4 chats finished today");
    }

    #[test]
    fn shows_tokens_fed_today() {
        assert!(!text(None, None, None, 0, 0).contains("Fed today"));
        assert!(text_today(None, None, None, 0, 0, 1_234_567, 0).contains("Fed today: "));
        assert!(!text_today(None, None, None, 0, 0, 0, 0).contains("Fed today"));
    }

    #[test]
    fn says_how_many_chats_work() {
        assert!(!text_today(None, None, None, 0, 0, 0, 0).contains("working"));
        assert!(text_today(None, None, None, 0, 0, 0, 1).contains("\n1 chat working"));
        assert!(text_today(None, None, None, 0, 0, 0, 4).contains("\n4 chats working"));
    }

    #[test]
    fn peak_line_compares_with_now() {
        assert_eq!(peak_line(0, Some(5)), "");
        assert_eq!(peak_line(10, Some(2)), "\nPeak today: ~600/h (now ~120/h)");
        assert_eq!(peak_line(10, None), "\nPeak today: ~600/h (now ~0/h)");
        assert!(peak_line(u64::MAX, Some(u64::MAX)).contains("Peak today"));
    }

    #[test]
    fn idle_line_formats() {
        assert_eq!(idle_line(None), "");
        assert_eq!(idle_line(Some(5.0)), "");
        assert_eq!(idle_line(Some(30.0)), "\nLast Matter: idle 30s");
        assert_eq!(idle_line(Some(720.0)), "\nLast Matter: idle 12m");
        assert_eq!(idle_line(Some(7300.0)), "\nLast Matter: idle 2h");
        assert_eq!(idle_line(Some(f32::NAN)), "");
    }

    #[test]
    fn bad_values_are_harmless() {
        assert!(text(Some(f32::NAN), Some(f32::INFINITY), None, 0, 0).contains("no data"));
        assert!(text(None, None, Some(u64::MAX), 0, u64::MAX).contains("arrive"));
    }

    #[test]
    fn tier_name_clamps_and_never_panics() {
        assert_eq!((tier_name(0), tier_name(10), tier_name(11), tier_name(usize::MAX)), ("Void", "Singularity", "Singularity", "Singularity"));
    }

    #[test]
    fn heads_with_the_tier_name() {
        assert!(text(None, None, None, 0, 0).starts_with("Void hole (tier 0)"));
        assert!(text(None, None, None, 0, 1_000).starts_with("Dust hole (tier 2)"));
        assert_eq!(tier_name(10), "Singularity");
        assert_eq!(tier_name(99), "Singularity");
    }
}

impl crate::GameView {
    /// The whole black-hole tooltip: usage hint plus every extra line (one place instead of a chain in `draw`).
    pub(crate) fn hole_tip_string(&mut self, snap: &crate::world::World, five: Option<f32>, week: Option<f32>, systems: &[crate::System], chats: &[crate::Chat], t: f32) -> String {
        use crate::world::Level;
        let today = crate::streak::today();
        let count = |l: Level| chats.iter().filter(|c| c.s.level == l).count();
        let mut s = text_today(five, week, self.rate.per_min(), count(Level::You), self.save.lifetime, snap.tokens_today, count(Level::Busy));
        s += &levels_line(chats.iter().map(|c| c.s.level));
        s += &done_line(crate::achievements::chats_today(&self.save, today));
        s += &done_pace(crate::achievements::chats_today(&self.save, today), secs_into_day());
        s += &steps_line(crate::achievements::steps_today(&self.save, today));
        s += &wonders_line(systems.iter().filter(|s| self.save.wonders.contains(&s.path)).count(), systems.len());
        s += &top_chat_line(chats.iter().map(|c| (c.s.name.as_str(), c.s.tokens_today.unwrap_or(0))));
        s += &closest_wonder_line(crate::stats::closest_wonder(snap, &self.save.wonders));
        s += &oldest_wait_line(chats.iter().filter(|c| c.s.level == Level::You).map(|c| c.s.last_ts), crate::look::now_ms());
        s += &peak_line(self.rate.peak_today(today), self.rate.per_min());
        s += &idle_line(self.rate.idle(t));
        s += &yield_line(self.save.lifetime, self.save.tokens_fed);
        s += &crate::upgrades::global_line(&self.save, self.save.matter);
        s
    }
}
