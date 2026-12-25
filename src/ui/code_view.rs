//! The Code tab of a chat: every file it wrote or edited (tabs on top), and the picked file's changes as an editor-style diff (below),
//! oldest edit at the top, the newest at the bottom; while Claude writes, the code streams in at the end. Data: `Snapshot.code`
//! (`code.rs`, from the transcript) + the live tool call (`Backend::live_code`, passed in as `live`). Draws only, no IO.
use super::*;
use crate::code::{Edit, FileSum, State};

/// View state kept between frames: the file the user picked per chat (None = follow the file Claude works on),
/// and how far the live call has been typed out per chat.
#[derive(Clone, Debug, Default)]
pub struct CodeUi { pub pick: HashMap<String, String>, typed: HashMap<String, Typed>,
    /// `--demo code`: the editor on a made-up file (the real tab comes with board step 7.6).
    pub demo: Option<Arc<std::sync::Mutex<editor::Editor>>> }

/// The live call typed out character by character: (tool_use id, characters shown, last frame's time in s).
#[derive(Clone, Debug, Default)]
struct Typed { id: String, shown: f64, t: f64 }

/// Typing speed floor (characters a second) and how far behind Claude the typing may fall (s): it speeds up to stay within that.
const TYPE_CPS: f64 = 90.0;
const TYPE_LAG: f64 = 0.35;

/// Characters shown after `dt` seconds, typing toward `total` (pure).
fn type_step(shown: f64, total: usize, dt: f64) -> f64 {
    let left = (total as f64 - shown).max(0.0);
    (shown + (left / TYPE_LAG).max(TYPE_CPS) * dt.max(0.0)).min(total as f64)
}

/// `code` without its last `hide` characters.
fn cut_tail(code: &str, hide: usize) -> &str {
    if hide == 0 { return code; }
    match code.char_indices().rev().nth(hide - 1) { Some((i, _)) => &code[..i], None => "" }
}

impl CodeUi {
    /// Drop a chat's typing state once its live call is gone (the next call types from the start).
    pub fn forget_typed(&mut self, chat: &str) { self.typed.remove(chat); }

    /// The live call as far as it has been typed out (a copy with the untyped tail cut off). Asks for frames until it has caught up.
    fn typed(&mut self, ui: &egui::Ui, chat: &str, l: &crate::chat::LiveView) -> crate::chat::LiveView {
        let now = ui.input(|i| i.time);
        let t = self.typed.entry(chat.to_string()).or_default();
        // A new call (or MultiEdit's next edit, shorter than what was shown): type from the start, unless the tab opened on a call
        // already well under way, which shows as it is.
        if t.id != l.id || t.shown > l.total as f64 { *t = Typed { id: l.id.clone(), shown: if t.id != l.id && l.total > 400 { l.total as f64 } else { 0.0 }, t: now }; }
        t.shown = type_step(t.shown, l.total, now - t.t);
        t.t = now;
        let hide = l.total - (t.shown as usize).min(l.total);
        let mut v = l.clone();
        if hide > 0 {
            v.code = cut_tail(&l.code, hide).to_string();
            v.lines = l.lines - l.code.matches('\n').count() + v.code.matches('\n').count();
            v.written = None; // still typing: the cursor stays
            ui.ctx().request_repaint();
        }
        v
    }
}

const ROW: f32 = 18.0;

fn key(p: &str) -> String { p.replace('\\', "/").to_lowercase() }

/// One row of the diff (all rows are `ROW` high so only the visible ones are drawn).
enum Row<'a> {
    Head(&'a Edit),
    Line { text: &'a str, old: Option<usize>, new: Option<usize> },
    Gap,
    LiveHead(&'a crate::chat::LiveView),
    LiveLine { text: &'a str, sign: char, new: Option<usize>, last: bool },
    Cut(usize),
}

pub fn show(ui: &mut egui::Ui, snap: &Snapshot, st: &mut CodeUi, chat: &str, cwd: &str, live: Option<&crate::chat::LiveView>) {
    if let Some(d) = &st.demo { return demo_show(ui, &mut d.lock().unwrap()); }
    let none: Vec<Edit> = vec![];
    let edits: &[Edit] = snap.code.get(chat).map_or(&none[..], |e| &e[..]);
    let mut files = crate::code::files(edits);
    // The file being written right now, before the transcript has the call: at the top of the list.
    let live = live.filter(|l| writes_file(l));
    if live.is_none() { st.typed.remove(chat); }
    let typed = live.map(|l| st.typed(ui, chat, l));
    let live = typed.as_ref();
    if let Some(l) = live { let p = l.path.clone().unwrap_or_default(); if let Some(i) = files.iter().position(|f| key(&f.path) == key(&p)) { let f = files.remove(i); files.insert(0, FileSum { running: true, ..f }); } else { files.insert(0, FileSum { path: p, running: true, ..Default::default() }); } }
    if files.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("No code changes in this chat yet. Files Claude writes or edits show up here, and the code streams in while it types.").color(DIM));
        return;
    }
    let picked = st.pick.get(chat).filter(|p| files.iter().any(|f| key(&f.path) == **p)).cloned();
    let follow = picked.is_none();
    let cur = picked.clone().unwrap_or_else(|| key(&files[0].path));
    ui.vertical(|ui| {
        // ---- the files as tabs above the diff (newest first, scrolls sideways when they don't fit)
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (t, c) = if follow { ("● Following Claude", OK) } else { ("Follow Claude", *DIM) };
            if ui.add(egui::Button::new(RichText::new(t).size(12.0).color(c)).fill(if follow { alpha(OK, 0.12) } else { *PANEL2 }).corner_radius(10).min_size(Vec2::new(0.0, 26.0)))
                .on_hover_text("Show the file Claude is working on, and switch along when it moves to another").clicked() { st.pick.remove(chat); }
            ui.add_space(4.0);
            egui::ScrollArea::horizontal().id_salt(("code-files", chat)).auto_shrink([false, true]).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for f in &files {
                        let on = key(&f.path) == cur;
                        let short = crate::code::short_path(&f.path, cwd);
                        let name = short.rsplit_once('/').map_or(short.as_str(), |(_, n)| n);
                        let ng = ui.painter().layout_no_wrap(name.chars().take(40).collect(), egui::FontId::monospace(12.5), if on { *TEXT } else { *DIM });
                        let stats: Vec<(String, Color32)> = [(f.added > 0).then(|| (format!("+{}", f.added), OK)), (f.removed > 0).then(|| (format!("−{}", f.removed), BAD)), (f.failed > 0).then(|| (format!("✕{}", f.failed), BAD))].into_iter().flatten().collect();
                        let sg: Vec<_> = stats.iter().map(|(s, c)| ui.painter().layout_no_wrap(s.clone(), egui::FontId::monospace(10.5), alpha(*c, if on { 1.0 } else { 0.7 }))).collect();
                        let dot = if f.running { 12.0 } else { 0.0 };
                        let w = 10.0 + dot + ng.size().x + sg.iter().map(|g| 5.0 + g.size().x).sum::<f32>() + 10.0;
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
                        let p = ui.painter();
                        if on { p.rect_filled(r, 6.0, PANEL3); p.hline(r.x_range().shrink(6.0), r.bottom() - 1.0, Stroke::new(2.0, ACCENT)); } else if resp.hovered() { p.rect_filled(r, 6.0, PANEL2); }
                        let y = r.center().y;
                        let mut x = r.left() + 10.0;
                        if f.running { if blink(ui, r) { p.circle_filled(egui::pos2(x + 3.0, y), 3.5, BUSY); } x += dot; }
                        p.galley(egui::pos2(x, y - ng.size().y / 2.0), ng.clone(), *TEXT);
                        x += ng.size().x;
                        for g in sg { x += 5.0; p.galley(egui::pos2(x, y - g.size().y / 2.0 + 1.0), g.clone(), *TEXT); x += g.size().x; }
                        let mut tip = f.path.clone();
                        if f.edits.len() > 1 { tip.push_str(&format!("\n{} edits", f.edits.len())); }
                        if f.failed > 0 { tip.push_str(&format!("\n{} failed", f.failed)); }
                        if resp.on_hover_text(tip).clicked() { st.pick.insert(chat.to_string(), key(&f.path)); }
                    }
                });
            });
        });
        ui.add_space(6.0);
        let h = ui.available_height();
        // ---- the picked file's changes
        let Some(file) = files.iter().find(|f| key(&f.path) == cur) else { return };
        let mut rows: Vec<Row> = vec![];
        for (n, &i) in file.edits.iter().enumerate() {
            let e = &edits[i];
            if n > 0 { rows.push(Row::Gap); }
            rows.push(Row::Head(e));
            for (k, hk) in e.hunks.iter().enumerate() {
                if k > 0 { rows.push(Row::Gap); }
                let (mut o, mut w) = (hk.old_start, hk.new_start);
                for l in &hk.lines {
                    let sign = l.chars().next().unwrap_or(' ');
                    let (old, new) = match sign { '-' => (Some(o), None), '+' => (None, Some(w)), _ => (Some(o), Some(w)) };
                    // (a hunk from the tool's input has no line numbers: start 0)
                    rows.push(Row::Line { text: l.as_str(), old: old.filter(|_| hk.old_start > 0), new: new.filter(|_| hk.new_start > 0) });
                    match sign { '-' => o += 1, '+' => w += 1, _ => { o += 1; w += 1; } }
                }
            }
            if e.cut > 0 { rows.push(Row::Cut(e.cut)); }
        }
        // The call being typed right now (until the transcript has it).
        let live_here = live.filter(|l| l.path.as_deref().is_some_and(|p| key(p) == cur) && !file.edits.iter().any(|&i| edits[i].tool_id == l.id));
        if let Some(l) = live_here {
            if !rows.is_empty() { rows.push(Row::Gap); }
            rows.push(Row::LiveHead(l));
            if let Some(old) = &l.old { for t in old.split('\n') { rows.push(Row::LiveLine { text: t, sign: '-', new: None, last: false }); } }
            let numbered = matches!(l.name.as_str(), "Write" | "NotebookEdit");
            let n = l.code.split('\n').count();
            for (j, t) in l.code.split('\n').enumerate() { rows.push(Row::LiveLine { text: t, sign: '+', new: numbered.then_some(l.first + j), last: j + 1 == n && l.written.is_none() }); }
        }
        let wide = rows.iter().map(|r| match r { Row::Line { text, .. } | Row::LiveLine { text, .. } => text.chars().count(), _ => 0 }).max().unwrap_or(0);
        let rw = ui.available_width();
        ui.allocate_ui_with_layout(Vec2::new(rw, h), Layout::top_down(Align::Min), |ui| {
            ui.set_width(rw);
            egui::Frame::new().fill(*PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(CornerRadius::same(8)).show(ui, |ui| {
                ui.set_width(rw - 2.0);
                ui.set_height(h - 4.0);
                // File header.
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.add(egui::Label::new(RichText::new(crate::code::short_path(&file.path, cwd)).family(egui::FontFamily::Monospace).size(12.5).color(TEXT)).truncate());
                    ui.label(RichText::new(format!("+{}", file.added)).family(egui::FontFamily::Monospace).size(12.0).color(OK));
                    ui.label(RichText::new(format!("−{}", file.removed)).family(egui::FontFamily::Monospace).size(12.0).color(BAD));
                });
                let (sep, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                ui.painter().hline(sep.x_range(), sep.center().y, Stroke::new(1.0, LINE2));
                let font = egui::FontId::monospace(12.0);
                let cw = ui.fonts_mut(|f| f.glyph_width(&font, 'm'));
                let gutter = 92.0;
                let inner = (gutter + 16.0 + wide as f32 * cw + 24.0).max(ui.available_width());
                // The live call's cursor and dot blink twice a second: frames at the flips, and none at all with nothing live.
                let on = live_here.is_some() && blink(ui, ui.max_rect());
                ui.spacing_mut().item_spacing.y = 0.0; // rows touch, like an editor's lines
                egui::ScrollArea::both().id_salt(("code-diff", chat, &cur)).auto_shrink([false, false]).stick_to_bottom(true).show_rows(ui, ROW, rows.len(), |ui, range| {
                    ui.set_min_width(inner);
                    for row in &rows[range] {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(inner, ROW), Sense::hover());
                        let p = ui.painter();
                        let y = r.center().y;
                        let num = |v: Option<usize>, x: f32| if let Some(n) = v { p.text(egui::pos2(r.left() + x, y), egui::Align2::RIGHT_CENTER, n.to_string(), font.clone(), *DIM2); };
                        let code = |sign: char, text: &str, tint: Option<Color32>, cursor: bool| code_line(p, r, &font, gutter, sign, text, tint, cursor && on);
                        match row {
                            Row::Head(e) => {
                                p.rect_filled(r, 0.0, PANEL2);
                                let (a, d) = e.counts();
                                let (mark, mc) = match e.state { State::Done => ("✓", OK), State::Failed => ("✕", BAD), State::Running => ("●", BUSY) };
                                let mut s = format!("{}{}", e.tool, if e.created { " (new file)" } else { "" });
                                if let Some(ts) = e.ts_start { s.push_str(&format!("  ·  {}", crate::util::ago(ts))); }
                                if let Some(sec) = e.secs() { s.push_str(&format!("  ·  took {}", if sec < 10.0 { format!("{sec:.1}s") } else { fmt_dur(sec) })); }
                                if e.state == State::Failed { s.push_str(&format!("  ·  failed: {}", e.error)); } else { s.push_str(&format!("  ·  +{a} −{d}")); }
                                p.text(egui::pos2(r.left() + 10.0, y), egui::Align2::LEFT_CENTER, mark, egui::FontId::proportional(11.5), mc);
                                p.text(egui::pos2(r.left() + 26.0, y), egui::Align2::LEFT_CENTER, s, egui::FontId::proportional(11.5), if e.state == State::Failed { BAD } else { *DIM });
                            }
                            Row::Line { text, old, new } => {
                                let sign = text.chars().next().unwrap_or(' ');
                                let body = &text[sign.len_utf8().min(text.len())..];
                                num(*old, 40.0); num(*new, 80.0);
                                let tint = match sign { '-' => Some(alpha(BAD, 0.12)), '+' => Some(alpha(OK, 0.10)), _ => None };
                                code(sign, body, tint, false);
                            }
                            Row::Gap => { p.text(egui::pos2(r.left() + 60.0, y), egui::Align2::CENTER_CENTER, "⋯", font.clone(), *DIM2); }
                            Row::Cut(n) => { p.text(egui::pos2(r.left() + gutter, y), egui::Align2::LEFT_CENTER, format!("… {n} more lines not shown"), font.clone(), *DIM2); }
                            Row::LiveHead(l) => {
                                p.rect_filled(r, 0.0, alpha(BUSY, 0.14));
                                let secs = ((now_ms() - l.written.unwrap_or(l.started)) / 1000.0).max(0.0);
                                let verb = match (l.name.as_str(), l.written.is_none()) { ("Write", true) => "Writing", (_, true) => "Editing", _ => "Saving" };
                                if on { p.circle_filled(egui::pos2(r.left() + 13.0, y), 3.5, BUSY); }
                                p.text(egui::pos2(r.left() + 26.0, y), egui::Align2::LEFT_CENTER, format!("{verb} now  ·  {} lines  ·  {}", l.lines, fmt_dur(secs)), egui::FontId::proportional(11.5), *TEXT);
                            }
                            Row::LiveLine { text, sign, new, last } => {
                                num(*new, 80.0);
                                let tint = if *sign == '-' { alpha(BAD, 0.12) } else { alpha(OK, 0.10) };
                                code(*sign, text, Some(tint), *last);
                            }
                        }
                    }
                });
            });
        });
    });
}

const DEMO_FILE: &str = "//! Recently used items, newest first.\nuse std::collections::HashSet;\n\npub const LIMIT: usize = 12;\n\npub struct Row { pub id: u64, pub label: String, pub when: f64 }\n\npub fn recent(items: Vec<Item>) -> Vec<Row> {\n    let mut seen = HashSet::new();\n    let mut out = Vec::with_capacity(items.len());\n    for it in items {\n        if it.hidden { continue; }\n        let key = (it.kind, it.name.to_lowercase());\n        if !seen.insert(key) { continue; }\n        out.push(Row { id: it.id, label: it.name.clone(), when: it.ts });\n    }\n    out.sort_by(|a, b| b.when.total_cmp(&a.when));\n    out.truncate(LIMIT);\n    out\n}\n\n// Größe – naïve │ 日本 │ a tab:\t│ a hidden letter:\u{200b}│\n";
/// The made-up file of `--demo code`. `CATZ_DEMO_FIND=<words>` opens the find bar on them.
pub fn demo_editor() -> Arc<std::sync::Mutex<editor::Editor>> {
    let mut e = editor::Editor::new("src/recent.rs", Arc::new(crate::backend::files::Disk { hash: 0, raw: DEMO_FILE.into(), enc: crate::backend::files::Enc::Utf8 }));
    if let Ok(q) = std::env::var("CATZ_DEMO_FIND") { e.find_now(&q); }
    Arc::new(std::sync::Mutex::new(e))
}
fn demo_show(ui: &mut egui::Ui, e: &mut editor::Editor) {
    let area = ui.available_rect_before_wrap();
    ui.painter().rect(area, 10.0, PANEL, Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    let name = format!("src/recent.rs{}", if e.text.dirty() { " ●" } else { "" });
    ui.painter().text(egui::pos2(area.left() + 22.0, area.top() + 24.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), *DIM);
    let r = egui::Rect::from_min_max(egui::pos2(area.left() + 1.0, area.top() + 48.0), area.max - Vec2::splat(1.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| editor::show(ui, e, egui::Id::unique("code-demo"), false));
}

/// One editor line of a diff in row `r`: tint, sign at `gutter`, the code after it, and the typing cursor when `cursor`.
#[allow(clippy::too_many_arguments)]
fn code_line(p: &egui::Painter, r: egui::Rect, font: &egui::FontId, gutter: f32, sign: char, text: &str, tint: Option<Color32>, cursor: bool) {
    let y = r.center().y;
    let (fg, sc) = match sign { '-' => (Color32::from_rgb(0xf0, 0xc0, 0xc0), BAD), '+' => (*TEXT, OK), _ => (*DIM, *DIM2) };
    if let Some(c) = tint { p.rect_filled(r, 0.0, c); }
    p.text(egui::pos2(r.left() + gutter, y), egui::Align2::LEFT_CENTER, sign.to_string(), font.clone(), sc);
    let g = p.layout_no_wrap(text.replace('\t', "    "), font.clone(), fg);
    let x = r.left() + gutter + 16.0;
    p.galley(egui::pos2(x, y - g.size().y / 2.0), g.clone(), fg);
    if cursor { p.rect_filled(egui::Rect::from_min_size(egui::pos2(x + g.size().x + 1.0, y - 7.0), Vec2::new(7.0, 14.0)), 0.0, ACCENT); }
}

/// Lines of the live call the chat feed shows (the newest; the Code tab has all of it).
const FEED_LINES: usize = 14;

/// Whether a live call writes a file (what the Code tab and the chat feed stream).
pub fn writes_file(l: &crate::chat::LiveView) -> bool { l.path.is_some() && matches!(l.name.as_str(), "Write" | "Edit" | "MultiEdit" | "NotebookEdit") }

/// The file Claude is writing right now, typed out in a small editor box at the end of the chat feed (the same typing as the
/// Code tab, sharing its state): a header line, then the newest `FEED_LINES` lines with the cursor at the end.
pub fn live_box(ui: &mut egui::Ui, st: &mut CodeUi, chat: &str, cwd: &str, l: &crate::chat::LiveView, w: f32) {
    let v = st.typed(ui, chat, l);
    let numbered = matches!(v.name.as_str(), "Write" | "NotebookEdit");
    let mut rows: Vec<(char, &str, Option<usize>, bool)> = vec![];
    if let Some(old) = &v.old { for t in old.split('\n') { rows.push(('-', t, None, false)); } }
    let n = v.code.split('\n').count();
    for (j, t) in v.code.split('\n').enumerate() { rows.push(('+', t, numbered.then_some(v.first + j), j + 1 == n && v.written.is_none())); }
    let rows = &rows[rows.len().saturating_sub(FEED_LINES)..];
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, ROW * (rows.len() + 1) as f32 + 8.0), Sense::hover());
    let p = ui.painter_at(rect);
    let on = blink(ui, rect); // dot and cursor blink twice a second: frames only at the flips
    p.rect(rect, 8.0, PANEL, Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
    let head = egui::Rect::from_min_size(rect.min + Vec2::new(1.0, 1.0), Vec2::new(w - 2.0, ROW + 3.0));
    p.rect_filled(head, CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, alpha(BUSY, 0.14));
    let y = head.center().y;
    if on { p.circle_filled(egui::pos2(head.left() + 12.0, y), 3.5, BUSY); }
    let secs = ((now_ms() - v.written.unwrap_or(v.started)) / 1000.0).max(0.0);
    let verb = match (v.name.as_str(), v.written.is_none()) { ("Write", true) => "Writing", (_, true) => "Editing", _ => "Saving" };
    let path = crate::code::short_path(v.path.as_deref().unwrap_or(""), cwd);
    p.text(egui::pos2(head.left() + 24.0, y), egui::Align2::LEFT_CENTER, format!("{verb} {path}  ·  {} lines  ·  {}", v.lines, fmt_dur(secs)), egui::FontId::proportional(11.5), *TEXT);
    let font = egui::FontId::monospace(12.0);
    let gutter = 44.0;
    for (i, (sign, text, num, last)) in rows.iter().enumerate() {
        let r = egui::Rect::from_min_size(egui::pos2(rect.left() + 1.0, head.bottom() + 2.0 + i as f32 * ROW), Vec2::new(w - 2.0, ROW));
        if let Some(n) = num { p.text(egui::pos2(r.left() + 36.0, r.center().y), egui::Align2::RIGHT_CENTER, n.to_string(), font.clone(), *DIM2); }
        code_line(&p, r, &font, gutter, *sign, text, Some(if *sign == '-' { alpha(BAD, 0.12) } else { alpha(OK, 0.10) }), *last && on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_keeps_up_and_cuts_on_char_boundaries() {
        // A small backlog types at the floor speed; a big one catches up within the lag.
        assert!((type_step(0.0, 10, 0.05) - TYPE_CPS * 0.05).abs() < 1e-9);
        assert!(type_step(0.0, 1000, TYPE_LAG) >= 1000.0 * 0.99);
        assert_eq!(type_step(5.0, 10, 10.0), 10.0, "never past what was written");
        assert_eq!(type_step(5.0, 10, -1.0), 5.0);
        assert_eq!(cut_tail("ab\néz", 0), "ab\néz");
        assert_eq!(cut_tail("ab\néz", 2), "ab\n");
        assert_eq!(cut_tail("ab\néz", 9), "");
    }
}
