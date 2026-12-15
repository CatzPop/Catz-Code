//! The Code tab of a chat: every file it wrote or edited (left), and the picked file's changes as an editor-style diff (right),
//! oldest edit at the top, the newest at the bottom; while Claude writes, the code streams in at the end. Data: `Snapshot.code`
//! (`code.rs`, from the transcript) + the live tool call (`Backend::live_code`, passed in as `live`). Draws only, no IO.
use super::*;
use crate::code::{Edit, FileSum, State};

/// View state kept between frames: the file the user picked per chat (None = follow the file Claude works on),
/// and how far the live call has been typed out per chat.
#[derive(Clone, Debug, Default)]
pub struct CodeUi { pub pick: HashMap<String, String>, typed: HashMap<String, Typed> }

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
const LIST_W: f32 = 250.0;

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
    let none: Vec<Edit> = vec![];
    let edits: &[Edit] = snap.code.get(chat).map_or(&none[..], |e| &e[..]);
    let mut files = crate::code::files(edits);
    // The file being written right now, before the transcript has the call: at the top of the list.
    let live = live.filter(|l| l.path.is_some() && matches!(l.name.as_str(), "Write" | "Edit" | "MultiEdit" | "NotebookEdit"));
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
    let h = ui.available_height();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        // ---- the file list
        let lw = LIST_W.min(ui.available_width() * 0.38).max(150.0);
        ui.allocate_ui_with_layout(Vec2::new(lw, h), Layout::top_down(Align::Min), |ui| {
            ui.set_width(lw);
            ui.horizontal(|ui| {
                let (t, c) = if follow { ("● Following Claude", OK) } else { ("Follow Claude", DIM) };
                if ui.add(egui::Button::new(RichText::new(t).size(12.0).color(c)).fill(if follow { alpha(OK, 0.12) } else { PANEL2 }).corner_radius(10))
                    .on_hover_text("Show the file Claude is working on, and switch along when it moves to another").clicked() { st.pick.remove(chat); }
            });
            ui.add_space(6.0);
            egui::ScrollArea::vertical().id_salt(("code-files", chat)).auto_shrink([false, false]).show(ui, |ui| {
                for f in &files {
                    let on = key(&f.path) == cur;
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(lw - 6.0, 34.0), Sense::click());
                    let p = ui.painter();
                    if on { p.rect_filled(r, 6.0, PANEL3); } else if resp.hovered() { p.rect_filled(r, 6.0, PANEL2); }
                    let short = crate::code::short_path(&f.path, cwd);
                    let (dir, name) = short.rsplit_once('/').map_or((String::new(), short.clone()), |(d, n)| (d.to_string(), n.to_string()));
                    let mut x = r.left() + 8.0;
                    if f.running { if (animate(ui, r) * 2.0) as i64 % 2 == 0 { p.circle_filled(egui::pos2(x + 3.0, r.top() + 11.0), 3.5, BUSY); } x += 12.0; }
                    let tw = r.right() - 6.0 - x;
                    let fit = |t: &str, f: egui::FontId, c: Color32| { let mut j = egui::text::LayoutJob::single_section(t.to_string(), egui::TextFormat { font_id: f, color: c, ..Default::default() }); j.wrap = egui::text::TextWrapping { max_width: tw.max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') }; ui.fonts_mut(|fo| fo.layout_job(j)) };
                    p.galley(egui::pos2(x, r.top() + 3.0), fit(&name, egui::FontId::monospace(12.5), if on { TEXT } else { DIM }), TEXT);
                    let mut meta = vec![];
                    if f.added > 0 || f.removed > 0 { meta.push(format!("+{} −{}", f.added, f.removed)); }
                    if f.edits.len() > 1 { meta.push(format!("{} edits", f.edits.len())); }
                    if f.failed > 0 { meta.push(format!("{} failed", f.failed)); }
                    if !dir.is_empty() { meta.push(dir); }
                    p.galley(egui::pos2(x, r.top() + 19.0), fit(&meta.join("  ·  "), egui::FontId::proportional(10.5), DIM2), DIM2);
                    if resp.on_hover_text(&f.path).clicked() { st.pick.insert(chat.to_string(), key(&f.path)); }
                }
            });
        });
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
            egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(CornerRadius::same(8)).show(ui, |ui| {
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
                let t = animate(ui, ui.max_rect());
                ui.spacing_mut().item_spacing.y = 0.0; // rows touch, like an editor's lines
                egui::ScrollArea::both().id_salt(("code-diff", chat, &cur)).auto_shrink([false, false]).stick_to_bottom(true).show_rows(ui, ROW, rows.len(), |ui, range| {
                    ui.set_min_width(inner);
                    for row in &rows[range] {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(inner, ROW), Sense::hover());
                        let p = ui.painter();
                        let y = r.center().y;
                        let num = |v: Option<usize>, x: f32| if let Some(n) = v { p.text(egui::pos2(r.left() + x, y), egui::Align2::RIGHT_CENTER, n.to_string(), font.clone(), DIM2); };
                        let code = |sign: char, text: &str, tint: Option<Color32>, cursor: bool| {
                            let (fg, sc) = match sign { '-' => (Color32::from_rgb(0xf0, 0xc0, 0xc0), BAD), '+' => (TEXT, OK), _ => (DIM, DIM2) };
                            if let Some(c) = tint { p.rect_filled(r, 0.0, c); }
                            p.text(egui::pos2(r.left() + gutter, y), egui::Align2::LEFT_CENTER, sign.to_string(), font.clone(), sc);
                            let g = p.layout_no_wrap(text.replace('\t', "    "), font.clone(), fg);
                            let x = r.left() + gutter + 16.0;
                            p.galley(egui::pos2(x, y - g.size().y / 2.0), g.clone(), fg);
                            if cursor && (t * 2.0) as i64 % 2 == 0 { p.rect_filled(egui::Rect::from_min_size(egui::pos2(x + g.size().x + 1.0, y - 7.0), Vec2::new(7.0, 14.0)), 0.0, ACCENT); }
                        };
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
                                p.text(egui::pos2(r.left() + 26.0, y), egui::Align2::LEFT_CENTER, s, egui::FontId::proportional(11.5), if e.state == State::Failed { BAD } else { DIM });
                            }
                            Row::Line { text, old, new } => {
                                let sign = text.chars().next().unwrap_or(' ');
                                let body = &text[sign.len_utf8().min(text.len())..];
                                num(*old, 40.0); num(*new, 80.0);
                                let tint = match sign { '-' => Some(alpha(BAD, 0.12)), '+' => Some(alpha(OK, 0.10)), _ => None };
                                code(sign, body, tint, false);
                            }
                            Row::Gap => { p.text(egui::pos2(r.left() + 60.0, y), egui::Align2::CENTER_CENTER, "⋯", font.clone(), DIM2); }
                            Row::Cut(n) => { p.text(egui::pos2(r.left() + gutter, y), egui::Align2::LEFT_CENTER, format!("… {n} more lines not shown"), font.clone(), DIM2); }
                            Row::LiveHead(l) => {
                                p.rect_filled(r, 0.0, alpha(BUSY, 0.14));
                                let secs = ((now_ms() - l.written.unwrap_or(l.started)) / 1000.0).max(0.0);
                                let verb = match (l.name.as_str(), l.written.is_none()) { ("Write", true) => "Writing", (_, true) => "Editing", _ => "Saving" };
                                if (t * 2.0) as i64 % 2 == 0 { p.circle_filled(egui::pos2(r.left() + 13.0, y), 3.5, BUSY); }
                                p.text(egui::pos2(r.left() + 26.0, y), egui::Align2::LEFT_CENTER, format!("{verb} now  ·  {} lines  ·  {}", l.lines, fmt_dur(secs)), egui::FontId::proportional(11.5), TEXT);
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
