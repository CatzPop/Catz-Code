//! Tooltips and hover clicks drawn last, over the whole scene (split out of `GameView::draw`).
use super::*;

type CommsRow = (Rect, String, String, Color32, Option<String>);

impl GameView {
    /// Tooltip for whatever is under the pointer (planet, star, "more chats" card, comms row); also the clicks on the last two.
    pub(crate) fn hover_tips(&self, ui: &egui::Ui, rect: Rect, lay: &Layout, scene: &egui::Response, hit: Option<&Hit>, on_panel: bool,
        systems: &[System], chats: &[Chat], comms_rows: &[CommsRow], act: &mut Option<GameAction>) {
        if let (Some(h), Some(q)) = (hit, scene.hover_pos()) {
            let lines: Vec<(String, FontId, Color32)> = match h {
                Hit::Chat(i) => {
                    let ch = &chats[*i];
                    let s = ch.s;
                    let proj = ch.sys.map_or("Other".to_string(), |k| systems[k].name.clone());
                    let tool = s.last_activity.clone().filter(|a| !a.is_empty()).unwrap_or_else(|| s.label.clone());
                    let ctx = pressure::context_line(s.context_pct);
                    let mut when = vec![];
                    if s.last_ts > 0.0 { when.push(format!("active {}", look::ago(s.last_ts))); }
                    if let Some(tk) = s.tokens_today.filter(|&n| n > 0) { when.push(format!("{} tokens today", look::fmt_tokens(tk))); }
                    let mut v = vec![(s.name.clone(), bold(12.5), Color32::WHITE), (proj, semibold(10.5), ch.sys.map_or(DIM, |k| systems[k].color)),
                        (tool, FontId::monospace(10.5), tool_col(s.last_activity.as_deref()).lerp_to_gamma(Color32::WHITE, 0.3)), (ctx, FontId::monospace(10.5), SUB)];
                    if !when.is_empty() { v.push((when.join(" · "), FontId::monospace(10.5), SUB)); }
                    if s.level == Level::You && s.last_ts > 0.0 { v.push((format!("needs you · {}", comms_tip::waited(look::now_ms() - s.last_ts)), FontId::monospace(10.5), ASK)); }
                    if s.level == Level::Busy && s.started_at > 0.0 { let w = comms_tip::working(look::now_ms() - s.started_at); if !w.is_empty() { v.push((w, FontId::monospace(10.5), SUB)); } }
                    if s.level == Level::Ready && s.last_ts > 0.0 { let w = comms_tip::idle(look::now_ms() - s.last_ts); if !w.is_empty() { v.push((w, FontId::monospace(10.5), SUB)); } }
                    v.push(("click: open the chat".into(), FontId::proportional(10.0), DIMV));
                    v
                }
                Hit::Star(i) => {
                    let s = &systems[*i];
                    let n = s.chats.len();
                    let board = s.board.map_or("no board yet".to_string(), |b| format!("board {}/{} done", b.done(), b.steps.len()));
                    let mut v = vec![(s.name.clone(), bold(12.5), Color32::WHITE), (format!("{n} chat{} · {board}", if n == 1 { "" } else { "s" }), FontId::monospace(10.5), alpha(s.color, 0.95))];
                    let counts = comms_tip::level_counts(s.chats.iter().map(|&c| chats[c].s.level));
                    if !counts.is_empty() { v.push((counts, FontId::monospace(10.5), SUB)); }
                    let top = hole_tip::top_chat_line(s.chats.iter().map(|&c| (chats[c].s.name.as_str(), chats[c].s.tokens_today.unwrap_or(0))));
                    if !top.is_empty() { v.push((top.trim_start().to_string(), FontId::monospace(10.5), SUB)); }
                    let wl = stats::steps_to_wonder(s.board, self.save.wonders.contains(&s.path));
                    if !wl.is_empty() { v.push((wl, FontId::monospace(10.5), SUB)); }
                    let nx = upgrades::next_line(&self.save, &s.path, self.save.matter);
                    v.push((upgrades::levels_line(&self.save, &s.path), FontId::monospace(10.5), SUB));
                    if !nx.is_empty() { v.push((nx, FontId::monospace(10.5), SUB)); }
                    v.extend([
                        (format!("{} Matter invested here", fmt_tokens(upgrades::invested(&self.save, &s.path))), FontId::monospace(10.5), SUB),
                        ("click: upgrades and its Dev board".into(), FontId::proportional(10.0), DIMV)]);
                    v
                }
            };
            tooltip(&ui.painter_at(rect), q, rect, &lines);
        } else if let Some((q, first)) = scene.hover_pos().and_then(|q| paint::more_card(lay, chats.len()).filter(|(r, _)| r.contains(q)).map(|(_, f)| (q, f))).filter(|_| !on_panel) {
            let hidden = &chats[first..];
            let mut lines: Vec<(String, FontId, Color32)> = vec![(format!("{} more chats", hidden.len()), bold(12.5), Color32::WHITE)];
            if let Some(sum) = hidden_summary(hidden.iter().map(|c| c.s)) { lines.push((sum, FontId::proportional(10.5), SUB)); }
            for ch in hidden.iter().take(8) { lines.push((ch.s.name.clone(), FontId::monospace(10.5), ch.sys.map_or(DIM, |k| systems[k].color))); }
            if hidden.len() > 8 { lines.push((format!("and {} more", hidden.len() - 8), FontId::proportional(10.0), DIMV)); }
            tooltip(&ui.painter_at(rect), q, rect, &lines);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            // Click opens the first hidden chat that needs you, else the first hidden chat.
            if scene.clicked() { if let Some(c) = hidden.iter().find(|c| c.s.level == Level::You).or(hidden.first()) { *act = Some(GameAction::Chat(c.s.id.clone())); } }
        } else if let Some(q) = scene.hover_pos().filter(|q| !on_panel && lay.comms.contains(*q)) {
            let mut tip = comms_rows.iter().find(|r| r.0.contains(q)).and_then(|(_, full, shown, col, _)| comms_tip::lines(full, shown, *col)).unwrap_or_default();
            if let Some(id) = comms_rows.iter().find(|r| r.0.contains(q)).and_then(|r| r.4.as_ref()) {
                if let Some(c) = chats.iter().find(|c| c.s.id == *id) {
                    let proj = c.sys.map(|k| systems[k].name.as_str());
                    let col = c.sys.map_or(DIM, |k| systems[k].color);
                    tip.extend(comms_tip::chat_lines(&c.s.name, proj, col));
                    if c.s.level == Level::You && c.s.last_ts > 0.0 { tip.push((comms_tip::waited(look::now_ms() - c.s.last_ts), FontId::monospace(11.0), ASK)); }
                }
            }
            if tip.is_empty() && q.y < lay.comms.top() + 36.0 {
                let counts = comms_tip::level_counts(chats.iter().map(|c| c.s.level));
                if !counts.is_empty() { tip.push((counts, FontId::monospace(11.0), Color32::WHITE)); }
                if let Some(o) = comms_tip::oldest_waiter(chats.iter().map(|c| (c.s.name.as_str(), c.s.level, c.s.last_ts)), look::now_ms()) { tip.push((o, FontId::monospace(11.0), ASK)); }
            }
            if !tip.is_empty() { tooltip(&ui.painter_at(rect), q, rect, &tip); }
            if let Some(id) = comms_rows.iter().find(|r| r.0.contains(q)).and_then(|r| r.4.as_ref()) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if scene.clicked() { *act = Some(GameAction::Chat(id.clone())); }
            }
        }
    }
}

/// What a pointer at `q` would click, pure: a roster card, else the nearest planet (within 16 px), else a star (caption box, else the nearest star centre).
/// `planets`: (chat index, centre) of planets drawn this frame; `stars`: (system index, centre, caption box) of systems that have a path (clickable).
pub(crate) fn pick_hit(q: Pos2, cards: &[(Rect, usize)], roster: Rect, roster_rows: usize, planets: &[(usize, Pos2)], stars: &[(usize, Pos2, Option<Rect>)], sc: f32) -> Option<Hit> {
    if let Some(&(_, i)) = cards.iter().find(|(r, _)| r.contains(q)) { return Some(Hit::Chat(i)); }
    if roster_rows > 0 && roster.contains(q) { return None; }
    let near = planets.iter().map(|&(i, c)| (i, c.distance(q))).filter(|&(_, d)| d <= 16.0).min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((i, _)) = near { return Some(Hit::Chat(i)); }
    if let Some(&(i, _, _)) = stars.iter().find(|(_, _, r)| r.is_some_and(|r| r.expand(2.0).contains(q))) { return Some(Hit::Star(i)); }
    stars.iter().map(|&(i, c, _)| (i, c.distance(q))).filter(|&(_, d)| d <= (24.0 * sc).max(18.0)).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| Hit::Star(i))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(x: f32, y: f32) -> Pos2 { Pos2::new(x, y) }
    fn is_chat(h: Option<Hit>, n: usize) -> bool { matches!(h, Some(Hit::Chat(i)) if i == n) }
    fn is_star(h: Option<Hit>, n: usize) -> bool { matches!(h, Some(Hit::Star(i)) if i == n) }

    #[test]
    fn card_beats_planet_and_star() {
        let card = Rect::from_min_size(at(0.0, 0.0), egui::vec2(50.0, 20.0));
        let h = pick_hit(at(10.0, 10.0), &[(card, 3)], Rect::NOTHING, 0, &[(1, at(10.0, 10.0))], &[(0, at(10.0, 10.0), None)], 1.0);
        assert!(is_chat(h, 3));
    }
    #[test]
    fn roster_gap_swallows_clicks_when_rows_exist() {
        let roster = Rect::from_min_size(at(0.0, 0.0), egui::vec2(100.0, 100.0));
        assert!(pick_hit(at(50.0, 50.0), &[], roster, 2, &[(1, at(50.0, 50.0))], &[], 1.0).is_none());
        assert!(is_chat(pick_hit(at(50.0, 50.0), &[], roster, 0, &[(1, at(50.0, 50.0))], &[], 1.0), 1));
    }
    #[test]
    fn nearest_planet_within_16px() {
        let p = [(0, at(100.0, 100.0)), (1, at(110.0, 100.0))];
        assert!(is_chat(pick_hit(at(108.0, 100.0), &[], Rect::NOTHING, 0, &p, &[], 1.0), 1));
        assert!(pick_hit(at(140.0, 100.0), &[], Rect::NOTHING, 0, &p, &[], 1.0).is_none());
    }
    #[test]
    fn star_by_caption_then_by_distance() {
        let cap = Rect::from_min_size(at(300.0, 300.0), egui::vec2(60.0, 12.0));
        let stars = [(0, at(100.0, 100.0), None), (1, at(330.0, 250.0), Some(cap))];
        assert!(is_star(pick_hit(at(330.0, 306.0), &[], Rect::NOTHING, 0, &[], &stars, 1.0), 1));
        assert!(is_star(pick_hit(at(110.0, 100.0), &[], Rect::NOTHING, 0, &[], &stars, 1.0), 0));
        assert!(pick_hit(at(200.0, 200.0), &[], Rect::NOTHING, 0, &[], &stars, 1.0).is_none());
        // Radius shrinks with the scene scale but never below 18 px.
        assert!(is_star(pick_hit(at(117.0, 100.0), &[], Rect::NOTHING, 0, &[], &stars, 0.2), 0));
        assert!(pick_hit(at(120.0, 100.0), &[], Rect::NOTHING, 0, &[], &stars, 0.2).is_none());
    }
}
