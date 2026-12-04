//! Hover text for the black hole: the real 5h and week usage plus a plain-words hint (World has no reset times).

fn pct(v: Option<f32>) -> String {
    match v { Some(v) if v.is_finite() => format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round() as i32), _ => "no data".to_string() }
}

/// Tooltip for the hole. `five` and `week` are 0..1 fractions.
pub fn text(five: Option<f32>, week: Option<f32>) -> String {
    let hint = match five {
        Some(v) if v.is_finite() && v >= 0.9 => "Almost at the 5h limit: it resets on its own, wait or slow down.",
        Some(v) if v.is_finite() && v >= 0.7 => "Getting close to the 5h limit.",
        Some(v) if v.is_finite() => "Plenty of 5h room left.",
        _ => "Usage numbers arrive once a chat has run.",
    };
    format!("5h limit: {}\nWeek limit: {}\n{hint}", pct(five), pct(week))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_both_percents_and_a_hint() {
        let s = text(Some(0.5), Some(0.25));
        assert!(s.contains("5h limit: 50%") && s.contains("Week limit: 25%") && s.contains("Plenty"));
        assert!(text(Some(0.95), None).contains("Almost") && text(Some(0.95), None).contains("no data"));
    }

    #[test]
    fn bad_values_are_harmless() {
        assert!(text(Some(f32::NAN), Some(f32::INFINITY)).contains("no data"));
        assert!(text(None, None).contains("arrive"));
    }
}
