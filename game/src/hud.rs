// The roster HUD above the cards: "N need you" note with the context note, and the count pill at the roster's right end.
use crate::look::*;
use crate::paint::text;
use crate::{paint, pressure, Chat, GameView, Layout, ASK};
use crate::world::Level;
use egui::{Align2, Color32, Painter, Pos2, Rect, Vec2};

impl GameView {
    /// Draws the needs note and badge; returns the rect of the "N need you" text (a click target) and of the dim note after it, if shown.
    pub(crate) fn draw_roster_note(&self, p: &Painter, lay: &Layout, chats: &[Chat], t: f32) -> (Option<Rect>, Option<Rect>) {
        let needs = chats.iter().filter(|c| c.s.level == Level::You).count();
        let mut needs_rect = None;
        let mut ctx_rect = None;
        let now = now_ms();
        let oldest = chats.iter().filter(|c| c.s.level == Level::You && c.s.last_ts > 0.0).map(|c| now - c.s.last_ts).fold(0.0_f64, f64::max);
        let needs_note = pressure::needs_text_aged(needs, oldest);
        {
            // "N need you" in the attention colour, the context note dim after it.
            let busy = chats.iter().filter(|c| c.s.level == Level::Busy).count();
            let ctx_note = pressure::dim_note(busy, pressure::hud_note(chats.iter().map(|c| (c.s.live, c.s.context_pct))));
            let ctx_note = ctx_note.or_else(|| pressure::quiet_note(needs, busy, chats.len()));
            let mut at = Pos2::new(lay.roster.left() + 2.0, lay.roster.top() - 6.0);
            // Lift the note when a system caption sits where it would be drawn (never down onto the roster).
            {
                let full = format!("{}{}{}", needs_note.clone().unwrap_or_default(), if needs > 0 && ctx_note.is_some() { " · " } else { "" }, ctx_note.clone().unwrap_or_default());
                if !full.is_empty() {
                    let w = p.layout_no_wrap(full, semibold(11.0), DIM).size().x;
                    let nr = Rect::from_min_size(Pos2::new(at.x, at.y - 14.0), Vec2::new(w, 14.0));
                    let dy = paint::lift_above(nr, &self.captions);
                    at.y += dy;
                    // No free spot within reach: hide the line rather than print over a caption (the comms log and badge still say it).
                    if self.captions.iter().any(|a| nr.translate(Vec2::new(0.0, dy)).intersects(*a)) { return (None, None); }
                }
            }
            if let Some(n) = needs_note {
                let r = text(p, at, Align2::LEFT_BOTTOM, &n, semibold(11.0), alpha(ASK, 0.85));
                at.x = r.right();
                needs_rect = Some(r);
                if ctx_note.is_some() { let r = text(p, at, Align2::LEFT_BOTTOM, " · ", semibold(11.0), alpha(DIM, 0.8)); at.x = r.right(); }
            }
            if let Some(c) = ctx_note { let r = text(p, at, Align2::LEFT_BOTTOM, &c, semibold(11.0), alpha(DIM, 0.9)); ctx_rect = Some(r); }
        }
        if let (Some(b), true) = (pressure::badge_text(needs), lay.roster_rows > 0) {
            // Count pill at the roster's right end, pulsing slowly like the waiting halos.
            let c = Pos2::new(lay.roster.right() - 10.0, lay.roster.top() - 12.0);
            let pulse = 0.75 + 0.25 * (t * 2.0).sin();
            p.circle_filled(c, 9.0, alpha(ASK, 0.9 * pulse));
            text(p, c, Align2::CENTER_CENTER, &b, bold(11.0), Color32::from_rgb(20, 14, 10));
        }
        (needs_rect, ctx_rect)
    }
}

/// Font size for the MATTER readout (22 at most): shrinks so it clears the title. `avail` is the room from the title's
/// right edge to the readout's right edge; chars are estimated at 0.62 em wide for the bold font.
pub(crate) fn matter_size(avail: f32, chars: usize) -> f32 {
    let need = chars as f32 * 0.62;
    if need <= 0.0 { return 22.0; }
    (avail / need).clamp(11.0, 22.0)
}

/// Title subtitle: the longest wording that fits `room` px (6.8 px per char), falling back to the short form.
pub(crate) fn subtitle(systems: usize, worlds: usize, today: u64, lifetime: u64, wtxt: &str, room: f32) -> String {
    let fits = |s: &str| s.chars().count() as f32 * 6.8 <= room;
    let counts = format!("{systems} {} · {worlds} {}", if systems == 1 { "system" } else { "systems" }, if worlds == 1 { "world" } else { "worlds" });
    let long = format!("{counts} · {} tokens fed to the hole today · lifetime {} Matter{wtxt}", fmt_tokens(today), fmt_tokens(lifetime));
    if fits(&long) { return long; }
    let mid = format!("{counts} · {} today · lifetime {} Matter{wtxt}", fmt_tokens(today), fmt_tokens(lifetime));
    if fits(&mid) { return mid; }
    format!("{counts} · {} today", fmt_tokens(today))
}

/// Tooltip for the "N systems" part of the subtitle: the system names, at most `max` then "+N more"; empty list says so.
pub(crate) fn systems_tip(names: &[&str], max: usize) -> String {
    if names.is_empty() { return "No systems yet: open a project in Claude Code".to_string(); }
    let shown: Vec<&str> = names.iter().take(max.max(1)).copied().collect();
    let more = names.len() - shown.len();
    let mut s = format!("Systems: {}", shown.join(", "));
    if more > 0 { s.push_str(&format!(" +{more} more")); }
    s
}

/// Tooltip for the "N worlds" part: the `max` busiest systems by chat count (ties keep scene order), empty ones skipped.
pub(crate) fn worlds_tip(counts: &[(&str, usize)], max: usize) -> String {
    let mut v: Vec<(&str, usize)> = counts.iter().copied().filter(|c| c.1 > 0).collect();
    if v.is_empty() { return "No worlds yet: start a chat in Claude Code".to_string(); }
    v.sort_by_key(|c| std::cmp::Reverse(c.1));
    let parts: Vec<String> = v.iter().take(max.max(1)).map(|(n, c)| format!("{n} {c}")).collect();
    format!("Busiest systems: {}", parts.join(", "))
}

/// Tooltip for the "N tokens ... today" part: the `max` projects with the most tokens today (zeros skipped).
pub(crate) fn tokens_tip(per: &[(&str, u64)], max: usize) -> String {
    let mut v: Vec<(&str, u64)> = per.iter().copied().filter(|c| c.1 > 0).collect();
    if v.is_empty() { return "No tokens fed today yet".to_string(); }
    v.sort_by_key(|c| std::cmp::Reverse(c.1));
    let parts: Vec<String> = v.iter().take(max.max(1)).map(|(n, c)| format!("{n} {}", fmt_tokens(*c))).collect();
    format!("Most tokens today: {}", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::{matter_size, subtitle, systems_tip, tokens_tip, worlds_tip};

    #[test]
    fn tokens_tip_ranks_projects() {
        assert!(tokens_tip(&[], 3).starts_with("No tokens"));
        assert!(tokens_tip(&[("a", 0)], 3).starts_with("No tokens"));
        assert_eq!(tokens_tip(&[("a", 1_000), ("b", 5_000), ("c", 0)], 3), "Most tokens today: b 5k, a 1k");
    }

    #[test]
    fn worlds_tip_ranks_busiest() {
        assert!(worlds_tip(&[], 3).starts_with("No worlds"));
        assert!(worlds_tip(&[("a", 0)], 3).starts_with("No worlds"));
        assert_eq!(worlds_tip(&[("a", 1), ("b", 4), ("c", 2), ("d", 3)], 3), "Busiest systems: b 4, d 3, c 2");
        assert_eq!(worlds_tip(&[("a", 2), ("b", 2)], 3), "Busiest systems: a 2, b 2");
    }

    #[test]
    fn systems_tip_lists_and_truncates() {
        assert!(systems_tip(&[], 8).starts_with("No systems"));
        assert_eq!(systems_tip(&["a", "b"], 8), "Systems: a, b");
        assert_eq!(systems_tip(&["a", "b", "c", "d"], 2), "Systems: a, b +2 more");
        assert_eq!(systems_tip(&["a", "b"], 0), "Systems: a +1 more");
    }

    #[test]
    fn matter_size_shrinks_to_clear_title() {
        assert_eq!(matter_size(1000.0, 12), 22.0);
        let s = matter_size(120.0, 14);
        assert!(s < 22.0 && s >= 11.0);
        assert!(14.0 * 0.62 * s <= 120.0 || s == 11.0);
        assert_eq!(matter_size(-50.0, 14), 11.0);
        assert_eq!(matter_size(100.0, 0), 22.0);
    }

    #[test]
    fn subtitle_fits_at_1000x600_with_huge_matter() {
        let room = 560.0;
        let s = subtitle(12, 40, u64::MAX, u64::MAX, " · 3 wonders +30% · 12-day streak · +999/min", room);
        assert!(s.chars().count() as f32 * 6.8 <= room, "{s}");
        assert!(s.contains("systems"));
        let roomy = subtitle(2, 3, 5_000, 2_500_000, "", 2000.0);
        assert!(roomy.contains("lifetime 2.5M Matter"));
    }

    #[test]
    fn subtitle_singular_counts() {
        let s = subtitle(1, 1, 5, 5, "", 2000.0);
        assert!(s.starts_with("1 system · 1 world · "), "{s}");
        let p = subtitle(2, 0, 5, 5, "", 2000.0);
        assert!(p.starts_with("2 systems · 0 worlds · "), "{p}");
    }

    #[test]
    fn subtitle_never_overflows_across_widths() {
        let wtxt = " · 3 wonders +30% · 12-day streak · +999/min";
        let mut room = 300.0;
        while room <= 2400.0 {
            let s = subtitle(12, 40, 1_234_567_890, 987_654_321_000, wtxt, room);
            assert!(s.chars().count() as f32 * 6.8 <= room, "room {room}: {s}");
            room += 25.0;
        }
    }
}
