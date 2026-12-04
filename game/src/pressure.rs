//! Context pressure: a chat whose context window is nearly full wears a warning ring (it is about to need a fresh chat).

/// Context % where the warning starts.
pub const WARN_FROM: f64 = 80.0;

/// 0 below `WARN_FROM`, rising to 1 at 100% (smooth). Missing or non-finite values give 0.
pub fn pressure(context_pct: Option<f64>) -> f32 {
    let c = match context_pct { Some(c) if c.is_finite() => c, _ => return 0.0 };
    let x = ((c - WARN_FROM) / (100.0 - WARN_FROM)).clamp(0.0, 1.0) as f32;
    x * x * (3.0 - 2.0 * x)
}

/// Ten-cell bar like "[####------]" for a context percent (clamped to 0..100).
pub fn context_bar(pct: f64) -> String {
    let n = ((pct.clamp(0.0, 100.0) / 10.0).round() as usize).min(10);
    format!("[{}{}]", "#".repeat(n), "-".repeat(10 - n))
}

/// Tooltip line for a chat's context: plain percent, plus a hint once it is near full.
pub fn context_line(context_pct: Option<f64>) -> String {
    match context_pct {
        Some(c) if c.is_finite() => {
            let n = c.round() as i64;
            let bar = context_bar(c);
            if c >= WARN_FROM { format!("context {bar} {n}% - nearly full, start a fresh chat soon") } else { format!("context {bar} {n}%") }
        }
        _ => "context —".to_string(),
    }
}

/// HUD note like "2 chats near full context"; None when no live chat is past the threshold.
pub fn hud_note(chats: impl Iterator<Item = (bool, Option<f64>)>) -> Option<String> {
    let n = chats.filter(|(live, c)| *live && pressure(*c) > 0.0).count();
    match n { 0 => None, 1 => Some("1 chat near full context".into()), n => Some(format!("{n} chats near full context")) }
}

/// Tooltip for the "near full context" note: one "name  NN%" line per live chat past the threshold (fullest first, at most
/// `max`, then "+N more"); None when no chat is that full.
pub fn near_full_list(chats: &[(&str, bool, Option<f64>)], max: usize) -> Option<String> {
    let mut v: Vec<(&str, f64)> = chats.iter().filter(|(_, live, c)| *live && pressure(*c) > 0.0).map(|(n, _, c)| (*n, c.unwrap_or(0.0))).collect();
    if v.is_empty() { return None; }
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut lines: Vec<String> = v.iter().take(max).map(|(n, c)| format!("{n}  {}%", c.round() as i64)).collect();
    if v.len() > max { lines.push(format!("+{} more", v.len() - max)); }
    Some(lines.join("\n"))
}

/// Tooltip lines for the dim roster note: the busy chats' names (at most `max`, then "+N more"), then the near-full list under
/// its own heading; None when there is nothing to list.
pub fn note_tip(busy: &[&str], max: usize, near_full: Option<String>) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if !busy.is_empty() {
        let mut lines: Vec<String> = vec!["Working:".to_string()];
        lines.extend(busy.iter().take(max).map(|n| n.to_string()));
        if busy.len() > max { lines.push(format!("+{} more", busy.len() - max)); }
        parts.push(lines.join("\n"));
    }
    if let Some(n) = near_full { parts.push(format!("Context nearly full:\n{n}")); }
    if parts.is_empty() { None } else { Some(parts.join("\n\n")) }
}

/// Tooltip for the "all quiet" note: when the most recent chat activity was ("Last activity 12m ago"); None without a timestamp.
pub fn quiet_tip(latest_ts: f64, now: f64) -> Option<String> {
    if !latest_ts.is_finite() || latest_ts <= 0.0 { return None; }
    let s = ((now - latest_ts) / 1000.0).max(0.0);
    let when = if s < 45.0 { "just now".to_string() }
        else if s < 3600.0 { format!("{}m ago", (s / 60.0).round() as i64) }
        else if s < 86400.0 { format!("{}h ago", (s / 3600.0).round() as i64) }
        else { format!("{}d ago", (s / 86400.0).round() as i64) };
    Some(format!("Last activity {when}"))
}

/// "1 needs you" / "3 need you"; None when nobody waits.
pub fn needs_text(needs_you: usize) -> Option<String> {
    match needs_you { 0 => None, 1 => Some("1 needs you".to_string()), n => Some(format!("{n} need you")) }
}

/// `needs_text` plus ", oldest 12m" when the longest wait is 5+ min (ms in; whole minutes, hours from 60 min).
pub fn needs_text_aged(needs_you: usize, oldest_wait_ms: f64) -> Option<String> {
    let base = needs_text(needs_you)?;
    if !oldest_wait_ms.is_finite() || oldest_wait_ms < 300_000.0 { return Some(base); }
    let mins = (oldest_wait_ms / 60_000.0) as u64;
    let age = if mins >= 60 { format!("{}h", mins / 60) } else { format!("{mins}m") };
    Some(format!("{base}, oldest {age}"))
}

/// "3 busy" next to the needs count; None when nothing is working.
pub fn busy_text(busy: usize) -> Option<String> { if busy == 0 { None } else { Some(format!("{busy} busy")) } }

/// Joins the busy count and the context note into the dim part of the HUD note.
pub fn dim_note(busy: usize, context: Option<String>) -> Option<String> {
    match (busy_text(busy), context) { (Some(a), Some(b)) => Some(format!("{a} · {b}")), (a, b) => a.or(b) }
}

/// "all quiet" when chats exist but none is busy and none needs you; None otherwise.
pub fn quiet_note(needs_you: usize, busy: usize, total: usize) -> Option<String> {
    if total > 0 && needs_you == 0 && busy == 0 { Some("all quiet".to_string()) } else { None }
}

/// Roster badge label: only when more than one chat waits; capped at "9+".
pub fn badge_text(needs_you: usize) -> Option<String> {
    match needs_you { 0 | 1 => None, n if n > 9 => Some("9+".to_string()), n => Some(n.to_string()) }
}

/// Tooltip for the roster badge: how many chats need you (the badge itself caps at "9+").
pub fn badge_tip(needs_you: usize) -> String {
    if needs_you == 1 { "1 chat needs you".to_string() } else { format!("{needs_you} chats need you") }
}

/// Tooltip for the "need you" note: one chat name per line, at most `max`, then "+N more".
pub fn waiting_list(names: &[&str], max: usize) -> String {
    let mut s = String::from("Waiting on you:");
    for n in names.iter().take(max) { s.push_str("\n- "); s.push_str(n); }
    if names.len() > max { s.push_str(&format!("\n+{} more", names.len() - max)); }
    s.push_str("\nClick to open the first");
    s
}

/// `waiting_list` plus a "N waiting 10+ min" line when some of the waits are stale.
pub fn waiting_list_stale(names: &[&str], max: usize, stale: usize) -> String {
    let mut s = waiting_list(names, max);
    if stale > 0 { s.push_str(&format!("\n{stale} waiting 10+ min")); }
    s
}

/// How far a wait has run toward the 10 minute "stale" mark: 0 (just now / unknown time) .. 1 (10+ min). ms in, no panics on junk.
pub fn wait_fraction(last_ts: f64, now: f64) -> f32 {
    if !(last_ts > 0.0) || !now.is_finite() { return 0.0; }
    (((now - last_ts) / 600_000.0).clamp(0.0, 1.0)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_fraction_runs_to_ten_minutes() {
        assert_eq!(wait_fraction(0.0, 1e12), 0.0);
        assert_eq!(wait_fraction(f64::NAN, 1e12), 0.0);
        assert_eq!(wait_fraction(1e12, f64::NAN), 0.0);
        assert_eq!(wait_fraction(1e12, 1e12 - 5.0), 0.0);
        assert!((wait_fraction(1e12, 1e12 + 300_000.0) - 0.5).abs() < 1e-6);
        assert_eq!(wait_fraction(1e12, 1e12 + 9e6), 1.0);
        assert_eq!(wait_fraction(1e12, 1e12 + 600_000.0), 1.0);
        assert!(wait_fraction(1e12, 1e12 + 599_000.0) < 1.0);
    }

    #[test]
    fn needs_text_shows_oldest_after_five_minutes() {
        assert_eq!(needs_text_aged(0, 9e6), None);
        assert_eq!(needs_text_aged(2, 299_000.0).as_deref(), Some("2 need you"));
        assert_eq!(needs_text_aged(2, 300_000.0).as_deref(), Some("2 need you, oldest 5m"));
        assert_eq!(needs_text_aged(1, 720_000.0).as_deref(), Some("1 needs you, oldest 12m"));
        assert_eq!(needs_text_aged(1, 7_300_000.0).as_deref(), Some("1 needs you, oldest 2h"));
        assert_eq!(needs_text_aged(1, f64::NAN).as_deref(), Some("1 needs you"));
    }

    #[test]
    fn badge_tip_counts() {
        assert_eq!(badge_tip(1), "1 chat needs you");
        assert_eq!(badge_tip(12), "12 chats need you");
    }

    #[test]
    fn badge_only_when_several_wait() {
        assert_eq!(badge_text(0), None);
        assert_eq!(badge_text(1), None);
        assert_eq!(badge_text(2).as_deref(), Some("2"));
        assert_eq!(badge_text(9).as_deref(), Some("9"));
        assert_eq!(badge_text(10).as_deref(), Some("9+"));
    }

    #[test]
    fn busy_note_joins() {
        assert_eq!(quiet_note(0, 0, 3).as_deref(), Some("all quiet"));
        assert_eq!(quiet_note(0, 0, 0), None);
        assert_eq!(quiet_note(1, 0, 3), None);
        assert_eq!(quiet_note(0, 2, 3), None);
        assert_eq!(dim_note(0, None), None);
        assert_eq!(dim_note(2, None).as_deref(), Some("2 busy"));
        assert_eq!(dim_note(0, Some("x".into())).as_deref(), Some("x"));
        assert_eq!(dim_note(2, Some("x".into())).as_deref(), Some("2 busy · x"));
    }

    #[test]
    fn waiting_list_caps() {
        assert_eq!(waiting_list(&["a", "b"], 5), "Waiting on you:\n- a\n- b\nClick to open the first");
        assert!(waiting_list(&["a", "b", "c"], 2).contains("+1 more"));
        assert!(!waiting_list_stale(&["a"], 5, 0).contains("10+"));
        assert!(waiting_list_stale(&["a", "b"], 5, 2).ends_with("\n2 waiting 10+ min"));
    }

    #[test]
    fn needs_text_plural() {
        assert_eq!(needs_text(0), None);
        assert_eq!(needs_text(1).as_deref(), Some("1 needs you"));
        assert_eq!(needs_text(3).as_deref(), Some("3 need you"));
    }

    #[test]
    fn lines_and_note() {
        assert_eq!(context_line(None), "context —");
        assert_eq!(context_line(Some(40.0)), "context [####------] 40%");
        assert_eq!(context_bar(250.0), "[##########]");
        assert_eq!(context_bar(-5.0), "[----------]");
        assert!(context_line(Some(92.0)).contains("nearly full"));
        assert_eq!(hud_note([(true, Some(10.0)), (false, Some(99.0))].into_iter()), None);
        assert_eq!(hud_note([(true, Some(90.0)), (true, Some(95.0))].into_iter()).as_deref(), Some("2 chats near full context"));
        assert_eq!(hud_note([(true, Some(90.0))].into_iter()).as_deref(), Some("1 chat near full context"));
    }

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

    #[test]
    fn ring_starts_at_eighty() {
        // The ramp is smooth, so exactly 80% is the zero point: the ring appears the moment it is passed, never below.
        assert_eq!(pressure(Some(80.0)), 0.0);
        assert!(pressure(Some(80.5)) > 0.0);
        // Never decreases as the context fills.
        let mut prev = 0.0;
        for i in 0..=120 { let p = pressure(Some(i as f64)); assert!(p >= prev && (0.0..=1.0).contains(&p)); prev = p; }
        // The wording flips at exactly 80, the HUD count just after.
        assert!(!context_line(Some(79.0)).contains("nearly full"));
        assert!(context_line(Some(80.0)).contains("nearly full"));
        assert_eq!(hud_note([(true, Some(79.0))].into_iter()), None);
        assert_eq!(hud_note([(true, Some(80.5))].into_iter()).as_deref(), Some("1 chat near full context"));
        let cs = [("a", true, Some(85.0)), ("b", true, Some(97.0)), ("c", false, Some(99.0)), ("d", true, Some(10.0)), ("e", true, Some(90.0))];
        assert_eq!(near_full_list(&cs, 8).as_deref(), Some("b  97%\ne  90%\na  85%"));
        assert_eq!(near_full_list(&cs, 2).as_deref(), Some("b  97%\ne  90%\n+1 more"));
        assert_eq!(near_full_list(&cs[2..4], 8), None);
    }

    #[test]
    fn quiet_tip_says_when() {
        assert_eq!(quiet_tip(0.0, 1e6), None);
        assert_eq!(quiet_tip(f64::NAN, 1e6), None);
        assert_eq!(quiet_tip(1e6, 1e6 + 10_000.0).as_deref(), Some("Last activity just now"));
        assert_eq!(quiet_tip(1e6, 1e6 + 12.0 * 60_000.0).as_deref(), Some("Last activity 12m ago"));
        assert_eq!(quiet_tip(1e6, 1e6 + 3.0 * 3_600_000.0).as_deref(), Some("Last activity 3h ago"));
        assert_eq!(quiet_tip(1e6, 1e6 + 2.0 * 86_400_000.0).as_deref(), Some("Last activity 2d ago"));
    }

    #[test]
    fn note_tip_lists_busy_then_context() {
        assert_eq!(note_tip(&[], 8, None), None);
        assert_eq!(note_tip(&["a", "b"], 8, None).as_deref(), Some("Working:\na\nb"));
        assert_eq!(note_tip(&["a", "b", "c"], 2, None).as_deref(), Some("Working:\na\nb\n+1 more"));
        assert_eq!(note_tip(&["a"], 8, Some("x  90%".into())).as_deref(), Some("Working:\na\n\nContext nearly full:\nx  90%"));
        assert_eq!(note_tip(&[], 8, Some("x  90%".into())).as_deref(), Some("Context nearly full:\nx  90%"));
    }
}
