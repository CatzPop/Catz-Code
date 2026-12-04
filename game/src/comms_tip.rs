//! Hover text for the comms log: a row cut short by the box width shows its full line in a tooltip.

use egui::{Color32, FontId};

/// Split `s` into lines of at most `n` chars (at spaces where possible), at most `max` lines; the last one ends in "…" if cut.
pub(crate) fn wrap(s: &str, n: usize, max: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let mut word = word.to_string();
        while word.chars().count() > n { // a long tool name or path: hard split
            if !cur.is_empty() { out.push(std::mem::take(&mut cur)); }
            let head: String = word.chars().take(n).collect();
            word = word.chars().skip(n).collect();
            out.push(head);
        }
        let need = if cur.is_empty() { word.chars().count() } else { cur.chars().count() + 1 + word.chars().count() };
        if need > n && !cur.is_empty() { out.push(std::mem::take(&mut cur)); }
        if !cur.is_empty() { cur.push(' '); }
        cur.push_str(&word);
    }
    if !cur.is_empty() { out.push(cur); }
    if out.len() > max {
        out.truncate(max);
        if let Some(l) = out.last_mut() { let keep: String = l.chars().take(n.saturating_sub(1)).collect(); *l = format!("{keep}…"); }
    }
    out
}

/// Tooltip lines for a comms row, or None when the row isn't cut short (`shown` == `full`).
pub(crate) fn lines(full: &str, shown: &str, col: Color32) -> Option<Vec<(String, FontId, Color32)>> {
    if full == shown { return None; }
    Some(wrap(full, 42, 6).into_iter().map(|l| (l, FontId::monospace(11.0), col)).collect())
}

/// "waiting 4m 12s" / "waiting 1h 05m" for a chat that has needed you since `ms` ms ago.
pub(crate) fn waited(ms: f64) -> String {
    let s = (ms / 1000.0).max(0.0) as u64;
    if s < 60 { format!("waiting {s}s") }
    else if s < 3600 { format!("waiting {}m {:02}s", s / 60, s % 60) }
    else if s < 86400 { format!("waiting {}h {:02}m", s / 3600, (s % 3600) / 60) }
    else { format!("waiting {}d {}h", s / 86400, (s % 86400) / 3600) }
}

/// Roster card tooltip: "name\nproject: <project>\nstatus: <level in words>".
pub(crate) fn card_tip(name: &str, project: Option<&str>, level: crate::world::Level, live: bool) -> String {
    use crate::world::Level;
    let word = match level {
        Level::You => "needs you",
        Level::Busy if live => "working",
        Level::Busy => "busy (not live)",
        Level::Ready => "done, ready for you",
        Level::Failed => "failed",
        Level::Done => "dormant",
    };
    format!("{name}\nproject: {}\nstatus: {word}", project.filter(|p| !p.is_empty()).unwrap_or("none"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_tip_words_each_level() {
        use crate::world::Level;
        assert_eq!(card_tip("fix", Some("app"), Level::You, true), "fix\nproject: app\nstatus: needs you");
        assert!(card_tip("fix", None, Level::Busy, true).ends_with("working"));
        assert!(card_tip("fix", Some(""), Level::Busy, false).contains("project: none"));
        assert!(card_tip("fix", None, Level::Failed, false).ends_with("failed"));
    }

    #[test]
    fn waited_formats_each_range() {
        assert_eq!(waited(5_000.0), "waiting 5s");
        assert_eq!(waited(252_000.0), "waiting 4m 12s");
        assert_eq!(waited(3_900_000.0), "waiting 1h 05m");
        assert_eq!(waited(-1.0), "waiting 0s");
    }

    #[test]
    fn wraps_at_spaces_and_splits_long_words() {
        let w = wrap("chat: Bash cargo test --release -p catz-game", 20, 6);
        assert!(w.iter().all(|l| l.chars().count() <= 20), "{w:?}");
        assert_eq!(w.join(" "), "chat: Bash cargo test --release -p catz-game");
        let long = wrap(&"x".repeat(50), 20, 6);
        assert_eq!(long.len(), 3);
    }

    #[test]
    fn caps_the_line_count_with_an_ellipsis() {
        let w = wrap(&"word ".repeat(100), 20, 3);
        assert_eq!(w.len(), 3);
        assert!(w[2].ends_with('…'));
    }

    #[test]
    fn uncut_rows_get_no_tip() {
        assert!(lines("a b", "a b", Color32::WHITE).is_none());
        assert!(lines("a b c", "a b…", Color32::WHITE).is_some());
    }
}
