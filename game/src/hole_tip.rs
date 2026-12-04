//! Hover text for the black hole: the real 5h and week usage plus a plain-words hint (World has no reset times).

fn pct(v: Option<f32>) -> String {
    match v { Some(v) if v.is_finite() => format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round() as i32), _ => "no data".to_string() }
}

/// Tooltip for the hole. `five` and `week` are 0..1 fractions.
/// `per_min` is the current Matter rate; when positive the tooltip adds what that pace earns in an hour.
pub fn text(five: Option<f32>, week: Option<f32>, per_min: Option<u64>) -> String {
    let hint = match five {
        Some(v) if v.is_finite() && v >= 0.9 => "Almost at the 5h limit: it resets on its own, wait or slow down.",
        Some(v) if v.is_finite() && v >= 0.7 => "Getting close to the 5h limit.",
        Some(v) if v.is_finite() => "Plenty of 5h room left.",
        _ => "Usage numbers arrive once a chat has run.",
    };
    let earn = match per_min { Some(r) if r > 0 => format!("\nAt this pace: ~{} Matter per hour", r.saturating_mul(60)), _ => String::new() };
    format!("5h limit: {}\nWeek limit: {}\n{hint}{earn}", pct(five), pct(week))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_both_percents_and_a_hint() {
        let s = text(Some(0.5), Some(0.25), Some(10));
        assert!(s.contains("5h limit: 50%") && s.contains("Week limit: 25%") && s.contains("Plenty") && s.contains("~600 Matter per hour"));
        assert!(text(Some(0.95), None, None).contains("Almost") && text(Some(0.95), None, None).contains("no data"));
        assert!(!text(Some(0.5), None, Some(0)).contains("per hour") && !text(Some(0.5), None, None).contains("per hour"));
    }

    #[test]
    fn bad_values_are_harmless() {
        assert!(text(Some(f32::NAN), Some(f32::INFINITY), None).contains("no data"));
        assert!(text(None, None, Some(u64::MAX)).contains("arrive"));
    }
}
