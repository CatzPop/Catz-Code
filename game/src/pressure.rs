//! Context pressure: a chat whose context window is nearly full wears a warning ring (it is about to need a fresh chat).

/// Context % where the warning starts.
pub const WARN_FROM: f64 = 80.0;

/// 0 below `WARN_FROM`, rising to 1 at 100% (smooth). Missing or non-finite values give 0.
pub fn pressure(context_pct: Option<f64>) -> f32 {
    let c = match context_pct { Some(c) if c.is_finite() => c, _ => return 0.0 };
    let x = ((c - WARN_FROM) / (100.0 - WARN_FROM)).clamp(0.0, 1.0) as f32;
    x * x * (3.0 - 2.0 * x)
}

/// Tooltip line for a chat's context: plain percent, plus a hint once it is near full.
pub fn context_line(context_pct: Option<f64>) -> String {
    match context_pct {
        Some(c) if c.is_finite() => {
            let n = c.round() as i64;
            if c >= WARN_FROM { format!("context {n}% - nearly full, start a fresh chat soon") } else { format!("context {n}%") }
        }
        _ => "context —".to_string(),
    }
}

/// HUD note like "2 chats near full context"; None when no live chat is past the threshold.
pub fn hud_note(chats: impl Iterator<Item = (bool, Option<f64>)>) -> Option<String> {
    let n = chats.filter(|(live, c)| *live && pressure(*c) > 0.0).count();
    match n { 0 => None, 1 => Some("1 chat near full context".into()), n => Some(format!("{n} chats near full context")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_note() {
        assert_eq!(context_line(None), "context —");
        assert_eq!(context_line(Some(40.0)), "context 40%");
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
}
