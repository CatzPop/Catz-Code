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
                    v.extend([(upgrades::levels_line(&self.save, &s.path), FontId::monospace(10.5), SUB),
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
                if let Some(c) = chats.iter().find(|c| c.s.id == *id && c.s.level == Level::You && c.s.last_ts > 0.0) {
                    tip.push((comms_tip::waited(look::now_ms() - c.s.last_ts), FontId::monospace(11.0), ASK));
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
