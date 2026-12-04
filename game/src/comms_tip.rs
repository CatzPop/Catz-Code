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

/// Tooltip lines naming the chat a comms row belongs to: its full title (wrapped) and the project; empty parts are left out.
pub(crate) fn chat_lines(name: &str, project: Option<&str>, col: Color32) -> Vec<(String, FontId, Color32)> {
    let mut v: Vec<(String, FontId, Color32)> = wrap(name, 42, 2).into_iter().map(|l| (l, FontId::monospace(11.0), Color32::WHITE)).collect();
    if let Some(p) = project.filter(|p| !p.is_empty()) { v.push((p.to_string(), FontId::monospace(11.0), col)); }
    v
}

/// "waiting 4m 12s" / "waiting 1h 05m" for a chat that has needed you since `ms` ms ago.
pub(crate) fn waited(ms: f64) -> String {
    let s = (ms / 1000.0).max(0.0) as u64;
    if s < 60 { format!("waiting {s}s") }
    else if s < 3600 { format!("waiting {}m {:02}s", s / 60, s % 60) }
    else if s < 86400 { format!("waiting {}h {:02}m", s / 3600, (s % 3600) / 60) }
    else { format!("waiting {}d {}h", s / 86400, (s % 86400) / 3600) }
}

/// "working 4m 12s" for a busy chat that started `ms` ms ago; empty when the start is unknown (ms <= 0).
pub(crate) fn working(ms: f64) -> String {
    if !(ms > 0.0) || !ms.is_finite() { return String::new(); }
    waited(ms).replacen("waiting", "working", 1)
}

/// "idle 4m 12s" for a ready chat that finished `ms` ms ago; empty when unknown (ms <= 0).
pub(crate) fn idle(ms: f64) -> String {
    if !(ms > 0.0) || !ms.is_finite() { return String::new(); }
    waited(ms).replacen("waiting", "idle", 1)
}

/// Roster card line for a needs-you chat: "HOLDING ORBIT · waiting 4m"; just the status when `last_ts` is unknown (<= 0).
pub(crate) fn orbit_line(last_ts: f64, now: f64) -> String {
    if !(last_ts > 0.0) || !now.is_finite() { return "HOLDING ORBIT · needs you".to_string(); }
    let s = ((now - last_ts) / 1000.0).max(0.0) as u64;
    let short = if s < 60 { format!("{s}s") } else if s < 3600 { format!("{}m", s / 60) } else if s < 86400 { format!("{}h {:02}m", s / 3600, (s % 3600) / 60) } else { format!("{}d {}h", s / 86400, (s % 86400) / 3600) };
    format!("HOLDING · waiting {short}")
}

/// "2 busy · 1 needs you · 3 idle" for a system's chat levels; empty when there are none.
pub(crate) fn level_counts(levels: impl Iterator<Item = crate::world::Level>) -> String {
    use crate::world::Level;
    let (mut busy, mut you, mut idle) = (0, 0, 0);
    for l in levels { match l { Level::Busy => busy += 1, Level::You => you += 1, _ => idle += 1 } }
    let mut parts = vec![];
    if busy > 0 { parts.push(format!("{busy} busy")); }
    if you > 0 { parts.push(format!("{you} {}", if you == 1 { "needs you" } else { "need you" })); }
    if idle > 0 { parts.push(format!("{idle} idle")); }
    parts.join(" · ")
}

/// "oldest: name, waiting 4m 12s" for the chat that has needed you longest (smallest positive `last_ts` among `You` chats); None when none wait.
pub(crate) fn oldest_waiter<'a>(chats: impl Iterator<Item = (&'a str, crate::world::Level, f64)>, now: f64) -> Option<String> {
    chats.filter(|c| c.1 == crate::world::Level::You && c.2 > 0.0)
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|c| format!("oldest: {}, {}", c.0, waited(now - c.2)))
}

/// "running 4m" /"running 2h 05m" for a chat started `ms` ms ago; empty when the start is unknown (`ms` not positive).
pub(crate) fn running(ms: f64) -> String {
    if ms <= 0.0 { return String::new(); }
    let s = (ms / 1000.0) as u64;
    if s < 60 { format!("running {s}s") }
    else if s < 3600 { format!("running {}m", s / 60) }
    else if s < 86400 { format!("running {}h {:02}m", s / 3600, (s % 3600) / 60) }
    else { format!("running {}d {}h", s / 86400, (s % 86400) / 3600) }
}

/// Roster card tooltip: "name\nproject: <project>\nstatus: <level in words>[\nrunning <time>]". `age_ms` = ms since the chat started.
pub(crate) fn card_tip(name: &str, project: Option<&str>, level: crate::world::Level, live: bool, age_ms: f64) -> String {
    use crate::world::Level;
    let word = match level {
        Level::You => "needs you",
        Level::Busy if live => "working",
        Level::Busy => "busy (not live)",
        Level::Ready => "done, ready for you",
        Level::Failed => "failed",
        Level::Done => "dormant",
    };
    let mut s = format!("{name}\nproject: {}\nstatus: {word}", project.filter(|p| !p.is_empty()).unwrap_or("none"));
    let r = running(age_ms);
    if !r.is_empty() { s.push('\n'); s.push_str(&r); }
    s
}

/// "\nwaiting 4m 12s" for a needs-you chat whose last activity was `last_ts` (ms); "" for other levels or an unknown time.
pub(crate) fn you_wait_line(level: crate::world::Level, last_ts: f64, now: f64) -> String {
    if level != crate::world::Level::You || !(last_ts > 0.0) || !now.is_finite() || now <= last_ts { return String::new(); }
    format!("\n{}", waited(now - last_ts))
}

/// "2 chats need you, 1 busy, 3 ready" for the comms header tooltip; zero counts are left out, "all quiet" when nothing is counted.
pub(crate) fn header_words(need: usize, busy: usize, ready: usize) -> String {
    let mut parts = vec![];
    if need > 0 { parts.push(format!("{need} {} you", if need == 1 { "chat needs" } else { "chats need" })); }
    if busy > 0 { parts.push(format!("{busy} busy")); }
    if ready > 0 { parts.push(format!("{ready} ready")); }
    if parts.is_empty() { "all quiet".into() } else { parts.join(", ") }
}

/// "\ntoday: 12% of all tokens" for a chat's share of the day; "" when either number is unknown or zero.
pub(crate) fn share_line(chat: Option<u64>, total: u64) -> String {
    match chat {
        Some(c) if c > 0 && total > 0 => {
            let pct = (c as f64 / total as f64 * 100.0).round().min(100.0) as u64;
            if pct == 0 { "\ntoday: under 1% of all tokens".to_string() } else { format!("\ntoday: {pct}% of all tokens") }
        }
        _ => String::new(),
    }
}

/// "\n2nd of 14 chats today" rank by tokens among chats that used any today; "" when this chat used none or is the only one.
pub(crate) fn rank_line(chat: Option<u64>, all: impl Iterator<Item = Option<u64>>) -> String {
    let c = match chat { Some(c) if c > 0 => c, _ => return String::new() };
    let (mut n, mut above) = (0usize, 0usize);
    for t in all.flatten().filter(|t| *t > 0) { n += 1; if t > c { above += 1; } }
    if n < 2 { return String::new(); }
    let r = above + 1;
    let suffix = match (r % 100, r % 10) { (11..=13, _) => "th", (_, 1) => "st", (_, 2) => "nd", (_, 3) => "rd", _ => "th" };
    format!("\n{r}{suffix} of {n} chats today")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_line_orders_and_suffixes() {
        let all = [Some(50u64), Some(30), None, Some(0), Some(10)];
        assert_eq!(rank_line(Some(50), all.iter().copied()), "\n1st of 3 chats today");
        assert_eq!(rank_line(Some(30), all.iter().copied()), "\n2nd of 3 chats today");
        assert_eq!(rank_line(Some(10), all.iter().copied()), "\n3rd of 3 chats today");
        assert_eq!(rank_line(None, all.iter().copied()), "");
        assert_eq!(rank_line(Some(5), [Some(5u64)].into_iter()), "");
        let many: Vec<Option<u64>> = (1..=14).map(Some).collect();
        assert_eq!(rank_line(Some(3), many.iter().copied()), "\n12th of 14 chats today");
    }

    #[test]
    fn chat_lines_name_then_project() {
        let v = chat_lines("Fix the build", Some("Website"), Color32::RED);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].0, "Fix the build");
        assert_eq!(v[1].0, "Website");
        assert_eq!(chat_lines("x", None, Color32::RED).len(), 1);
        assert_eq!(chat_lines("x", Some(""), Color32::RED).len(), 1);
        assert!(chat_lines(&"word ".repeat(40), None, Color32::RED).len() <= 2);
    }

    #[test]
    fn share_line_percent() {
        assert_eq!(share_line(None, 100), "");
        assert_eq!(share_line(Some(0), 100), "");
        assert_eq!(share_line(Some(5), 0), "");
        assert_eq!(share_line(Some(25), 100), "\ntoday: 25% of all tokens");
        assert_eq!(share_line(Some(1), 1000), "\ntoday: under 1% of all tokens");
        assert_eq!(share_line(Some(300), 100), "\ntoday: 100% of all tokens");
    }

    #[test]
    fn oldest_waiter_picks_longest() {
        use crate::world::Level::*;
        let v = [("a", You, 9_000.0), ("b", You, 4_000.0), ("c", Busy, 1_000.0), ("d", You, 0.0)];
        assert_eq!(oldest_waiter(v.iter().copied(), 64_000.0), Some("oldest: b, waiting 1m 00s".to_string()));
        assert_eq!(oldest_waiter([("c", Busy, 1.0)].into_iter(), 5.0), None);
    }

    #[test]
    fn level_counts_words() {
        use crate::world::Level::*;
        assert_eq!(level_counts([Busy, Busy, You, Done].into_iter()), "2 busy · 1 needs you · 1 idle");
        assert_eq!(level_counts([You, You].into_iter()), "2 need you");
        assert_eq!(level_counts(std::iter::empty()), "");
    }

    #[test]
    fn you_wait_line_only_for_needs_you() {
        use crate::world::Level;
        assert_eq!(you_wait_line(Level::You, 1000.0, 1000.0 + 252_000.0), "\nwaiting 4m 12s");
        assert_eq!(you_wait_line(Level::Ready, 1000.0, 9e6), "");
        assert_eq!(you_wait_line(Level::You, 0.0, 9e6), "");
        assert_eq!(you_wait_line(Level::You, 5000.0, 1000.0), "");
    }

    #[test]
    fn card_tip_words_each_level() {
        use crate::world::Level;
        assert_eq!(card_tip("fix", Some("app"), Level::You, true, 0.0), "fix\nproject: app\nstatus: needs you");
        assert!(card_tip("fix", None, Level::Busy, true, 0.0).ends_with("working"));
        assert!(card_tip("fix", Some(""), Level::Busy, false, 0.0).contains("project: none"));
        assert!(card_tip("fix", None, Level::Failed, false, 0.0).ends_with("failed"));
        assert!(card_tip("fix", None, Level::Busy, true, 5.0 * 60_000.0).ends_with("\nrunning 5m"));
    }

    #[test]
    fn running_buckets() {
        assert_eq!(running(0.0), "");
        assert_eq!(running(-1.0), "");
        assert_eq!(running(30_000.0), "running 30s");
        assert_eq!(running(125.0 * 60_000.0), "running 2h 05m");
        assert_eq!(running(50.0 * 3_600_000.0), "running 2d 2h");
    }

    #[test]
    fn orbit_line_shows_short_wait() {
        assert_eq!(orbit_line(0.0, 1e6), "HOLDING ORBIT · needs you");
        assert_eq!(orbit_line(1000.0, 1000.0 + 252_000.0), "HOLDING · waiting 4m");
        assert_eq!(orbit_line(1000.0, 1000.0 + 9_000.0), "HOLDING · waiting 9s");
        assert_eq!(orbit_line(1000.0, 1000.0 + 3_900_000.0), "HOLDING · waiting 1h 05m");
        assert_eq!(orbit_line(5000.0, 1000.0), "HOLDING · waiting 0s");
    }

    #[test]
    fn waited_formats_each_range() {
        assert_eq!(waited(5_000.0), "waiting 5s");
        assert_eq!(waited(252_000.0), "waiting 4m 12s");
        assert_eq!(waited(3_900_000.0), "waiting 1h 05m");
        assert_eq!(waited(-1.0), "waiting 0s");
    }

    #[test]
    fn idle_formats_and_skips_unknown() {
        assert_eq!(idle(252_000.0), "idle 4m 12s");
        assert_eq!(idle(0.0), "");
        assert_eq!(idle(f64::INFINITY), "");
    }

    #[test]
    fn working_formats_and_skips_unknown() {
        assert_eq!(working(252_000.0), "working 4m 12s");
        assert_eq!(working(3_900_000.0), "working 1h 05m");
        assert_eq!(working(0.0), "");
        assert_eq!(working(f64::NAN), "");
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
    fn header_words_skip_zeros() {
        assert_eq!(header_words(0, 0, 0), "all quiet");
        assert_eq!(header_words(1, 0, 2), "1 chat needs you, 2 ready");
        assert_eq!(header_words(2, 3, 0), "2 chats need you, 3 busy");
    }

    #[test]
    fn uncut_rows_get_no_tip() {
        assert!(lines("a b", "a b", Color32::WHITE).is_none());
        assert!(lines("a b c", "a b…", Color32::WHITE).is_some());
    }
}
