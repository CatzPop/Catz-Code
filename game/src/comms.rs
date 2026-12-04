//! Comms log painting and its pure helpers (ordering, title, repeat collapsing, tool colours).
use super::*;

/// Colour of the tool a chat is running ("Running Edit: ..."): edits warm, shell purple, web teal, subagents pink, the rest blue.
pub(crate) fn tool_col(act: Option<&str>) -> Color32 {
    let Some(rest) = act.and_then(|a| a.strip_prefix("Running ")) else { return BUSY };
    match rest.split(|c: char| c == ':' || c.is_whitespace()).next().unwrap_or("").to_lowercase().as_str() {
        "edit" | "write" | "multiedit" | "notebookedit" => WARM,
        "bash" | "powershell" => PURPLE,
        "webfetch" | "websearch" => Color32::from_rgb(0x3d, 0xd6, 0xd0),
        "task" | "agent" => ASK,
        _ => BUSY,
    }
}

/// A needs-you line last active more than 10 minutes before `now` (both ms) is stale; unknown (<= 0) times never are.
pub(crate) fn is_stale(ts: f64, now: f64) -> bool { ts > 0.0 && now - ts > 600_000.0 }
/// Slow (about 3 s period) border pulse for a stale needs-you card, 0.35..=1.0.
pub(crate) fn stale_pulse(t: f32) -> f32 { 0.675 + 0.325 * (t * std::f32::consts::TAU / 3.0).sin() }

/// Small painted "radio" mark (emoji draw flat grey here).
pub(crate) fn beacon(p: &Painter, c: Pos2, col: Color32) {
    p.circle_filled(c, 2.5, col);
    p.circle_stroke(c, 5.0, Stroke::new(1.2, alpha(col, 0.6)));
}

/// Chats with activity for the comms log: failed and needs-you first, each group newest first.
pub(crate) fn comms_order<'a>(chats: &'a [Chat<'a>]) -> Vec<&'a Chat<'a>> {
    let mut v: Vec<&Chat> = chats.iter().filter(|c| c.s.last_ts > 0.0).collect();
    let rank = |l: Level| match l { Level::Failed => 0, Level::You => 1, _ => 2 };
    v.sort_by(|a, b| rank(a.s.level).cmp(&rank(b.s.level)).then(b.s.last_ts.partial_cmp(&a.s.last_ts).unwrap_or(std::cmp::Ordering::Equal)));
    v
}

/// Comms header: "COMMS", plus how many chats need you, or how many are busy when none need you.
pub(crate) fn comms_title(need: usize, busy: usize, stale: usize) -> String {
    let b = if need > 0 && busy > 0 { format!(" · {busy} busy") } else { String::new() };
    if need > 0 && stale > 0 { format!("COMMS · {need} need you ({stale} stale){b}") }
    else if need > 0 { format!("COMMS · {need} need you{b}") } else if busy > 0 { format!("COMMS · {busy} busy") } else { "COMMS".into() }
}

/// Longest comms header that fits `max_chars`: drops the busy count, then the stale note, before it would be cut.
pub(crate) fn comms_title_fit(need: usize, busy: usize, stale: usize, max_chars: usize) -> String {
    [(busy, stale), (0, stale), (0, 0)].iter().map(|&(b, s)| comms_title(need, b, s)).find(|t| t.chars().count() <= max_chars).unwrap_or_else(|| "COMMS".into())
}

/// Merge identical lines (same text and colour) into one with an " x<n>" suffix; the newest time (first seen) stays.
pub(crate) fn collapse_repeats(order: Vec<(f64, String, Color32, Color32)>) -> Vec<(f64, String, Color32, Color32)> {
    let mut out: Vec<(f64, String, Color32, Color32, usize)> = vec![];
    for (ts, line, col, sys) in order {
        if let Some(e) = out.iter_mut().find(|e| e.1 == line && e.2 == col) { e.4 += 1; } else { out.push((ts, line, col, sys, 1)); }
    }
    out.into_iter().map(|(ts, line, col, sys, n)| (ts, if n > 1 { format!("{line} x{n}") } else { line }, col, sys)).collect()
}

const MIN_H: f32 = 70.0;

/// Height the comms panel needs for `rows` rows, at most the `max` the layout reserved.
pub(crate) fn panel_height(rows: usize, max: f32) -> f32 { (44.0 + 16.0 * rows as f32).max(MIN_H).min(max) }

/// Comms log: failed / needs-you chats on top, then newest first: what each chat did last.
/// Returns each drawn row as (rect, full line, shown line, colour) so the caller can tooltip the cut ones.
pub(crate) fn comms(p: &Painter, r: Rect, chats: &[Chat], systems: &[System], notes: &[(f64, String)]) -> Vec<(Rect, String, String, Color32, Option<String>)> {
    let mut rows = vec![];
    // Session id per chat line, to find the chat a (possibly collapsed "xN") row belongs to.
    let ids: Vec<(String, String)> = comms_order(chats).into_iter().map(|ch| {
        let what = ch.s.last_activity.as_deref().filter(|a| !a.is_empty()).unwrap_or(&ch.s.label);
        (format!("{}: {}", ch.s.name, what), ch.s.id.clone())
    }).collect();
    let now = now_ms();
    let stale_n = chats.iter().filter(|c| c.s.level == Level::You && is_stale(c.s.last_ts, now)).count();
    // (time, line, text colour, side mark colour)
    let order: Vec<(f64, String, Color32, Color32)> = comms_order(chats).into_iter().map(|ch| {
        let s = ch.s;
        let col = match s.level { Level::You => ASK, Level::Failed => BAD, Level::Ready => OK, _ if !s.live => DIMV, _ => Color32::from_rgb(0xd8, 0xc8, 0xdc) };
        let what = s.last_activity.as_deref().filter(|a| !a.is_empty()).unwrap_or(&s.label);
        (s.last_ts, format!("{}: {}", s.name, what), col, ch.sys.map_or(DIM, |i| systems[i].color))
    }).collect();
    let gold = Color32::from_rgb(255, 210, 90);
    let mut order = collapse_repeats(order);
    for (ts, line) in notes.iter().filter(|(ts, _)| now - ts < 600_000.0) { order.insert(0, (*ts, line.clone(), gold, gold)); }
    let fits = (((r.height() - 44.0) / 16.0).floor().max(1.0)) as usize;
    let (keep, hidden) = split_more(order.len(), fits);
    let more_tip = more_counts(&order[keep..].iter().map(|o| o.2).collect::<Vec<_>>());
    order.truncate(keep);
    // The panel shrinks to its rows (never below MIN_H), so a big window doesn't show an empty box.
    let r = Rect::from_min_size(r.min, Vec2::new(r.width(), panel_height(order.len() + (hidden > 0) as usize, r.height())));
    p.rect(r, CornerRadius::same(10), PANEL_BG, Stroke::new(1.0, PANEL_BD), egui::StrokeKind::Inside);
    beacon(p, r.left_top() + Vec2::new(18.0, 18.0), WARM);
    text(p, r.left_top() + Vec2::new(30.0, 18.0), Align2::LEFT_CENTER, &comms_title_fit(chats.iter().filter(|c| c.s.level == Level::You).count(), chats.iter().filter(|c| c.s.level == Level::Busy).count(), stale_n, ((r.width() - 40.0) / 6.8).max(5.0) as usize), FontId::monospace(11.0), WARM);
    let mut y = r.top() + 38.0;
    if order.is_empty() { text(p, Pos2::new(r.left() + 12.0, y), Align2::LEFT_TOP, "quiet out there", FontId::monospace(11.0), DIMV); }
    for (ts, what, col, sys_col) in order {
        if y + 14.0 > r.bottom() - 6.0 { break; }
        let when = ago(ts).replace(" ago", "");
        let line = format!("{when:>8} {what}");
        if col == ASK {
            let k = 0.5 + 0.5 * (p.ctx().input(|i| i.time) as f32 * 3.0).sin();
            p.rect_filled(Rect::from_min_size(Pos2::new(r.left() + 6.0, y), Vec2::new(r.width() - 12.0, 15.0)), 3.0, Color32::from_rgba_unmultiplied(ASK.r(), ASK.g(), ASK.b(), (14.0 + 34.0 * k) as u8));
        }
        p.rect_filled(Rect::from_min_size(Pos2::new(r.left() + 8.0, y + 2.0), Vec2::new(2.0, 10.0)), 1.0, sys_col);
        let shown = fit(p, &line, FontId::monospace(11.0), r.width() - 26.0);
        let tcol = if col == ASK && is_stale(ts, now) { alpha(ASK, 0.55) } else { col };
        text(p, Pos2::new(r.left() + 16.0, y), Align2::LEFT_TOP, &shown, FontId::monospace(11.0), tcol);
        let id = ids.iter().find(|(l, _)| what == *l || what.strip_prefix(l.as_str()).is_some_and(|t| t.starts_with(" x"))).map(|(_, id)| id.clone());
        rows.push((Rect::from_min_size(Pos2::new(r.left() + 8.0, y), Vec2::new(r.width() - 16.0, 16.0)), line, shown, col, id));
        y += 16.0;
    }
    if hidden > 0 && y + 14.0 <= r.bottom() - 6.0 {
        let foot = format!("+{hidden} more");
        text(p, Pos2::new(r.left() + 16.0, y), Align2::LEFT_TOP, &foot, FontId::monospace(11.0), DIMV);
        if !more_tip.is_empty() { rows.push((Rect::from_min_size(Pos2::new(r.left() + 8.0, y), Vec2::new(r.width() - 16.0, 16.0)), format!("{foot}: {more_tip}"), foot, DIMV, None)); }
    }
    rows
}

/// "2 busy · 1 ready" for the comms lines hidden behind "+N more", judged by line colour (need you, failed, ready, the rest busy); gold notes aren't counted.
pub(crate) fn more_counts(cols: &[Color32]) -> String {
    let gold = Color32::from_rgb(255, 210, 90);
    let (mut ask, mut bad, mut ok, mut busy) = (0, 0, 0, 0);
    for &c in cols { if c == ASK { ask += 1 } else if c == BAD { bad += 1 } else if c == OK { ok += 1 } else if c != gold { busy += 1 } }
    let mut parts = vec![];
    if ask > 0 { parts.push(format!("{ask} need you")); }
    if bad > 0 { parts.push(format!("{bad} failed")); }
    if busy > 0 { parts.push(format!("{busy} busy")); }
    if ok > 0 { parts.push(format!("{ok} ready")); }
    parts.join(" · ")
}

/// Rows to draw and rows hidden when `len` lines meet `fits` slots: the last slot becomes a "+N more" footer.
pub(crate) fn split_more(len: usize, fits: usize) -> (usize, usize) {
    if len <= fits || fits < 2 { (len.min(fits), len.saturating_sub(fits)) } else { (fits - 1, len - fits + 1) }
}

/// Session id of the chat whose comms row or roster card the pointer is over.
pub(crate) fn hovered_chat_id(q: Pos2, rows: &[(Rect, String, String, Color32, Option<String>)], cards: &[(Rect, usize)], chats: &[Chat]) -> Option<String> {
    rows.iter().find(|r| r.0.contains(q)).and_then(|r| r.4.clone())
        .or_else(|| cards.iter().find(|(r, _)| r.contains(q)).and_then(|(_, i)| chats.get(*i)).map(|c| c.s.id.clone()))
}

/// Rings the planet of the chat under a comms row / roster card the pointer is on.
pub(crate) fn hover_ring(p: &Painter, q: Pos2, rows: &[(Rect, String, String, Color32, Option<String>)], cards: &[(Rect, usize)], chats: &[Chat], planet_at: &std::collections::HashMap<String, Pos2>, sc: f32, t: f32) {
    if let Some(&c) = hovered_chat_id(q, rows, cards, chats).as_ref().and_then(|id| planet_at.get(id)) {
        let r = 6.5 * sc.max(0.7) + 5.0 + 1.5 * (t * 4.0).sin();
        p.circle_stroke(c, r, Stroke::new(1.5, WARM));
        p.circle_stroke(c, r + 4.0, Stroke::new(1.0, alpha(WARM, 0.3)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At 2200x1200 the layout box is far taller than 3 rows need: the panel is exactly 44 + 16*3 high.
    #[test]
    fn panel_height_fits_three_chats_at_2200x1200() {
        let l = crate::layout::layout(3, 3, Rect::from_min_size(Pos2::ZERO, Vec2::new(2200.0, 1200.0)));
        assert!(l.comms.height() > 92.0);
        assert_eq!(panel_height(3, l.comms.height()), 92.0);
        assert_eq!(panel_height(0, l.comms.height()), MIN_H);
        assert_eq!(panel_height(50, l.comms.height()), l.comms.height());
    }

    #[test]
    fn more_counts_splits_hidden_lines() {
        assert_eq!(more_counts(&[]), "");
        assert_eq!(more_counts(&[OK, DIMV, OK, ASK]), "1 need you · 1 busy · 2 ready");
    }

    #[test]
    fn split_more_reserves_last_slot_for_footer() {
        assert_eq!(split_more(3, 5), (3, 0));
        assert_eq!(split_more(5, 5), (5, 0));
        assert_eq!(split_more(9, 5), (4, 5));
        assert_eq!(split_more(3, 1), (1, 2));
        assert_eq!(split_more(0, 1), (0, 0));
    }

    #[test]
    fn hovered_chat_id_prefers_row_and_ignores_outside() {
        let row = Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(50.0, 16.0));
        let rows = vec![(row, String::new(), String::new(), WARM, Some("a".to_string()))];
        assert_eq!(hovered_chat_id(Pos2::new(20.0, 15.0), &rows, &[], &[]), Some("a".to_string()));
        assert_eq!(hovered_chat_id(Pos2::new(200.0, 15.0), &rows, &[], &[]), None);
        // A card index that no longer exists is ignored, not a panic.
        let cards = vec![(Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(20.0)), 9usize)];
        assert_eq!(hovered_chat_id(Pos2::new(105.0, 105.0), &rows, &cards, &[]), None);
    }

    #[test]
    fn hovered_row_without_id_falls_back_to_card() {
        let at = Pos2::new(20.0, 15.0);
        let rows = vec![(Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(50.0, 16.0)), String::new(), String::new(), WARM, None)];
        let cards = vec![(Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::splat(40.0)), 0usize)];
        let info = ChatInfo { id: "c0".to_string(), ..Default::default() };
        let chats = vec![Chat { s: &info, sys: None }];
        assert_eq!(hovered_chat_id(at, &rows, &[], &[]), None);
        assert_eq!(hovered_chat_id(at, &rows, &cards, &chats), Some("c0".to_string()));
    }

    #[test]
    fn hover_ring_draws_only_with_a_planet_position() {
        let info = ChatInfo { id: "c0".to_string(), ..Default::default() };
        let chats = vec![Chat { s: &info, sys: None }];
        let cards = vec![(Rect::from_min_size(Pos2::ZERO, Vec2::splat(40.0)), 0usize)];
        let shapes = |planets: &std::collections::HashMap<String, Pos2>| {
            let ctx = egui::Context::default();
            crate::look::fonts(&ctx);
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 200.0));
            let raw = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| { hover_ring(ui.painter(), Pos2::new(5.0, 5.0), &[], &cards, &chats, planets, 1.0, 0.0); });
            out.textures_delta.clear();
            out.shapes.len()
        };
        let none = shapes(&std::collections::HashMap::new());
        let mut with = std::collections::HashMap::new();
        with.insert("c0".to_string(), Pos2::new(100.0, 100.0));
        assert!(shapes(&with) > none, "ring should add shapes only when the planet has a position");
    }

    #[test]
    fn comms_rows_stay_inside_a_narrow_panel() {
        let long = "a very long chat activity line that cannot possibly fit in a tiny comms panel at all".to_string();
        let infos: Vec<ChatInfo> = (0..6).map(|i| ChatInfo { id: format!("c{i}"), name: format!("Chat number {i}"), last_ts: 1.0e12 + i as f64, last_activity: Some(long.clone()), ..Default::default() }).collect();
        let chats: Vec<Chat> = infos.iter().map(|s| Chat { s, sys: None }).collect();
        let panel = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(180.0, 140.0));
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 500.0))), ..Default::default() };
        let mut rows = vec![];
        let mut widest = 0.0f32;
        let mut out = ctx.run_ui(raw, |ui| {
            rows = comms(ui.painter(), panel, &chats, &[], &[]);
            for r in &rows { widest = widest.max(ui.painter().layout_no_wrap(r.2.clone(), FontId::monospace(11.0), Color32::WHITE).size().x); }
        });
        out.textures_delta.clear();
        assert!(!rows.is_empty());
        for r in &rows {
            assert!(r.0.left() >= panel.left() && r.0.right() <= panel.right() && r.0.bottom() <= panel.bottom(), "row {:?} outside {:?}", r.0, panel);
        }
        assert!(widest + 16.0 <= panel.width(), "text {widest} too wide for panel");
    }

    #[test]
    fn tool_colour_by_tool_name() {
        assert_eq!(tool_col(None), BUSY);
        assert_eq!(tool_col(Some("Thinking")), BUSY);
        assert_eq!(tool_col(Some("Running Edit: a.rs")), WARM);
        assert_eq!(tool_col(Some("Running write")), WARM);
        assert_eq!(tool_col(Some("Running Bash: ls")), PURPLE);
        assert_eq!(tool_col(Some("Running Agent")), ASK);
        assert_eq!(tool_col(Some("Running Unknown: x")), BUSY);
        assert_eq!(tool_col(Some("Running ")), BUSY);
    }
}
