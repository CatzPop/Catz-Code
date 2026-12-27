//! Claude's replies as Markdown, drawn so a click-and-drag selects like plain text: every paragraph, heading, list item,
//! code block and table cell is ONE selectable label (egui_commonmark draws a label per inline piece, so a drag jumped between pieces).
//! A table's columns share the pane's width and wrap inside their cells; a pane too narrow for that shows each row as "header: text" lines.
use super::*;
use eframe::egui::text::{LayoutJob, TextFormat};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Style { pub bold: bool, pub italic: bool, pub code: bool, pub strike: bool, pub link: bool }

#[derive(Debug, PartialEq)]
pub enum Block {
    /// A paragraph, heading (`head` 1..=6, 0 = none) or list item (`mark` = "•" / "3."), `depth` = list/quote nesting.
    Text { spans: Vec<(String, Style)>, links: Vec<(std::ops::Range<usize>, String)>, head: u8, mark: String, depth: usize, quote: bool },
    Code(String),
    /// Rows of cells, the header first.
    Table(Vec<Vec<Cell>>),
    Rule,
}

#[derive(Debug, PartialEq, Default)]
pub struct Cell { pub spans: Vec<(String, Style)>, pub links: Vec<(std::ops::Range<usize>, String)> }

/// Markdown -> blocks (pure; tested below).
pub fn parse(text: &str) -> Vec<Block> {
    let mut out = vec![];
    let (mut spans, mut links): (Vec<(String, Style)>, Vec<(std::ops::Range<usize>, String)>) = (vec![], vec![]);
    let (mut st, mut head, mut quote) = (Style::default(), 0u8, 0usize);
    let mut lists: Vec<Option<u64>> = vec![];
    let mut mark = String::new(); // the next text block's list marker
    let mut link: Option<(usize, String)> = None;
    let mut code: Option<String> = None;
    let mut table: Option<Vec<Vec<Cell>>> = None;
    let chars = |s: &Vec<(String, Style)>| s.iter().map(|(t, _)| t.chars().count()).sum::<usize>();
    let flush = |out: &mut Vec<Block>, spans: &mut Vec<(String, Style)>, links: &mut Vec<(std::ops::Range<usize>, String)>, mark: &mut String, head: u8, depth: usize, quote: usize| {
        while spans.last().is_some_and(|(t, _)| t.trim().is_empty()) { spans.pop(); }
        if spans.is_empty() && mark.is_empty() { return; }
        out.push(Block::Text { spans: std::mem::take(spans), links: std::mem::take(links), head, mark: std::mem::take(mark), depth, quote: quote > 0 });
    };
    for ev in Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS) {
        // A paragraph inside an item that isn't its first (no marker) sits under the item's text, one level in.
        let depth = if mark.is_empty() { lists.len() } else { lists.len().saturating_sub(1) } + quote;
        if let Some(c) = code.as_mut() {
            match ev { Event::Text(t) => c.push_str(&t), Event::End(TagEnd::CodeBlock) => { out.push(Block::Code(code.take().unwrap_or_default().trim_end_matches('\n').to_string())); } _ => {} }
            continue;
        }
        match ev {
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote),
            Event::Start(Tag::Heading { level, .. }) => { flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote); head = level as u8; }
            Event::End(TagEnd::Heading(_)) => { flush(&mut out, &mut spans, &mut links, &mut mark, head, depth, quote); head = 0; }
            Event::Start(Tag::BlockQuote(_)) => { flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote); quote += 1; }
            Event::End(TagEnd::BlockQuote(_)) => { flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote); quote = quote.saturating_sub(1); }
            Event::Start(Tag::List(start)) => { flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote); lists.push(start); }
            Event::End(TagEnd::List(_)) => { flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote); lists.pop(); }
            Event::Start(Tag::Item) => {
                flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote);
                mark = match lists.last_mut() { Some(Some(n)) => { let m = format!("{n}."); *n += 1; m } _ => "•".into() };
            }
            Event::End(TagEnd::Item) => flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote),
            Event::Start(Tag::CodeBlock(_)) => { flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote); code = Some(String::new()); }
            Event::Start(Tag::Table(_)) => { flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote); table = Some(vec![]); }
            Event::Start(Tag::TableHead) | Event::Start(Tag::TableRow) => { if let Some(t) = table.as_mut() { t.push(vec![]); } }
            Event::End(TagEnd::TableCell) => {
                let cell = Cell { spans: std::mem::take(&mut spans), links: std::mem::take(&mut links) };
                if let Some(r) = table.as_mut().and_then(|t| t.last_mut()) { r.push(cell); }
            }
            Event::End(TagEnd::Table) => out.push(Block::Table(table.take().unwrap_or_default())),
            // The only way to break a line inside a cell.
            Event::InlineHtml(t) if table.is_some() && matches!(&*t.to_ascii_lowercase(), "<br>" | "<br/>" | "<br />") => spans.push(("\n".into(), st)),
            Event::Start(Tag::Emphasis) => st.italic = true,
            Event::End(TagEnd::Emphasis) => st.italic = false,
            Event::Start(Tag::Strong) => st.bold = true,
            Event::End(TagEnd::Strong) => st.bold = false,
            Event::Start(Tag::Strikethrough) => st.strike = true,
            Event::End(TagEnd::Strikethrough) => st.strike = false,
            Event::Start(Tag::Link { dest_url, .. }) => { link = Some((chars(&spans), dest_url.to_string())); st.link = true; }
            Event::End(TagEnd::Link) => { st.link = false; if let Some((a, url)) = link.take() { links.push((a..chars(&spans), url)); } }
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => spans.push((t.to_string(), st)),
            Event::Code(t) => spans.push((t.to_string(), Style { code: true, ..st })),
            Event::SoftBreak => spans.push((" ".into(), st)),
            Event::HardBreak => spans.push(("\n".into(), st)),
            Event::TaskListMarker(done) => spans.push((if done { "[x] " } else { "[ ] " }.into(), st)),
            Event::Rule => { flush(&mut out, &mut spans, &mut links, &mut mark, 0, depth, quote); out.push(Block::Rule); }
            _ => {}
        }
    }
    flush(&mut out, &mut spans, &mut links, &mut mark, 0, 0, quote);
    out
}

/// Spans as one text job. `strong`: all of it semibold (headings, a table's header).
fn job(spans: &[(String, Style)], fsize: f32, strong: bool, base: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (t, s) in spans {
        let font = if s.code { egui::FontId::monospace(fsize - 1.5) } else if s.bold || strong { semibold(fsize) } else { egui::FontId::proportional(fsize) };
        let color = if s.link { BUSY } else if s.code { Color32::from_rgb(0xf0, 0xb8, 0x9a) } else { base };
        let mut f = TextFormat { font_id: font, color, italics: s.italic, ..Default::default() };
        if s.code { f.background = white(0.07); }
        if s.link { f.underline = Stroke::new(1.0, alpha(BUSY, 0.6)); }
        if s.strike { f.strikethrough = Stroke::new(1.0, color); }
        job.append(t, 0.0, f);
    }
    job
}

/// Is this link one to open? Web pages only: `file://host/x` would sign in at another PC, and a program can have a scheme of its own.
fn opens(url: &str) -> bool { ["https://", "http://"].iter().any(|s| url.get(..s.len()).is_some_and(|u| u.eq_ignore_ascii_case(s))) }

/// The hand over a link in the label `r` (drawn from `g`), and its click.
fn link_click(ui: &egui::Ui, r: &egui::Response, g: &egui::Galley, links: &[(std::ops::Range<usize>, String)]) {
    let Some(p) = r.hover_pos() else { return };
    let p = p - r.rect.min;
    if !g.rows.iter().any(|row| row.rect().contains(p.to_pos2())) { return; } // the blank around the text
    let at = g.cursor_from_pos(p).index.0;
    let Some((_, url)) = links.iter().find(|(span, url)| span.contains(&at) && opens(url)) else { return };
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    if r.clicked() { ui.ctx().open_url(egui::OpenUrl::new_tab(url)); }
}

/// Column widths for `avail` (gaps taken off): `cols` = (least, whole text on one line). Short columns keep their whole text, the long
/// ones share the rest evenly. None = not even the least widths fit.
fn widths(cols: &[(f32, f32)], avail: f32) -> Option<Vec<f32>> {
    if cols.iter().map(|c| c.1).sum::<f32>() <= avail { return Some(cols.iter().map(|c| c.1).collect()); }
    if cols.iter().map(|c| c.0).sum::<f32>() > avail { return None; }
    let at = |level: f32| cols.iter().map(|c| level.clamp(c.0, c.1)).collect::<Vec<_>>();
    let (mut lo, mut hi) = (0.0, avail);
    for _ in 0..24 { let mid = (lo + hi) / 2.0; if at(mid).iter().sum::<f32>() <= avail { lo = mid; } else { hi = mid; } }
    Some(at(lo))
}

/// A table as text for the clipboard: a tab between cells, a line per row (pastes into a sheet as cells). A drag over several cells
/// copies the same way: `seam`.
fn as_text(rows: &[Vec<Cell>]) -> String {
    rows.iter().map(|r| r.iter().map(|c| c.spans.iter().map(|(t, _)| t.replace(['\n', '\t'], " ")).collect::<String>()).collect::<Vec<_>>().join("\t")).collect::<Vec<_>>().join("\n")
}

/// In the text egui gathers for a copy: what stands for a line break and a tab inside a cell, and the middle of a seam between two cells.
/// (Code points that are never text.) `CopyMarks` takes them out again.
const CELL_BREAK: char = '\u{FDD0}';
const CELL_TAB: char = '\u{FDD1}';
const SEAM: char = '\u{FDD2}';

/// The copied text without marks. A drag over several cells keeps each row on one line, as `as_text`; inside one cell it copies what is there.
fn unmark(t: &str) -> String {
    let (br, tab) = if t.contains(SEAM) { (" ", " ") } else { ("\n", "\t") };
    t.replace(&format!("\t{SEAM}\t"), "\t").replace(&format!("\n{SEAM}\n"), "\n").replace(CELL_BREAK, br).replace(CELL_TAB, tab)
}

struct CopyMarks;
impl egui::Plugin for CopyMarks {
    fn debug_name(&self) -> &'static str { "CopyMarks" }
    fn output_hook(&mut self, _: &egui::Context, out: &mut egui::FullOutput) {
        for c in &mut out.platform_output.commands {
            if let egui::OutputCommand::CopyText(t) | egui::OutputCommand::TextSelectionSettled(t) = c { if t.contains([CELL_BREAK, CELL_TAB, SEAM]) { *t = unmark(t); } }
        }
    }
}

/// A cell's text as egui should copy it: the same number of characters, so the selection still fits.
fn marked(g: &Arc<egui::Galley>) -> Arc<egui::Galley> {
    if !g.text().contains(['\n', '\t']) { return g.clone(); }
    let mut g = egui::Galley::clone(g);
    Arc::make_mut(&mut g.job).text = g.job.text.replace('\n', &CELL_BREAK.to_string()).replace('\t', &CELL_TAB.to_string());
    Arc::new(g)
}

/// What is copied between two cells: an unseen label of `by` (a tab, or a line break after a row), there only in the frame of the copy, so it
/// never takes part in the drag itself. egui adds a space or line breaks of its own where the next label starts below the last one or
/// without white space between: `ys` must overlap the cells on both sides.
fn seam(ui: &mut egui::Ui, id: egui::Id, by: char, x: f32, ys: std::ops::Range<f32>) {
    let mut g = egui::Galley::clone(&ui.painter().layout_job(LayoutJob::simple(format!("{by}{SEAM}{by}"), egui::FontId::proportional(1.0), Color32::TRANSPARENT, f32::INFINITY)));
    g.rect = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(0.0, ys.end - ys.start));
    let r = ui.interact(egui::Rect::NOTHING, id, Sense::hover());
    egui::text_selection::LabelSelectionState::label_text_selection(ui, &r, egui::pos2(x, ys.start), Arc::new(g), Color32::TRANSPARENT, Stroke::NONE);
}

/// One line of a stacked row: the column's header in bold, then the cell, with the links of both.
fn stacked(head: Option<&Cell>, x: &Cell) -> Cell {
    let mut out = Cell::default();
    if let Some(h) = head.filter(|h| !h.spans.is_empty()) {
        out.spans.extend(h.spans.iter().map(|(t, s)| (t.clone(), Style { bold: true, ..*s })));
        out.spans.push((": ".into(), Style { bold: true, ..Default::default() }));
        out.links.extend(h.links.iter().cloned());
    }
    let by = out.spans.iter().map(|(t, _)| t.chars().count()).sum::<usize>();
    out.spans.extend(x.spans.iter().cloned());
    out.links.extend(x.links.iter().map(|(s, u)| (s.start + by..s.end + by, u.clone())));
    out
}

const CELL_GAP: f32 = 18.0;
const PAD_X: i8 = 12;
/// A column that wraps is never narrower than this, and a longer word than `WORD_MAX` may be broken.
const COL_MIN: f32 = 90.0;
const WORD_MAX: f32 = 170.0;

fn table(ui: &mut egui::Ui, rows: &[Vec<Cell>], size: f32) {
    let n = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if n == 0 { return; }
    let lay = |ui: &egui::Ui, mut j: LayoutJob, w: f32| { j.wrap.max_width = w; ui.painter().layout_job(j) };
    let menu = |r: &egui::Response| { r.context_menu(|ui| if ui.button("Copy table").clicked() { ui.ctx().copy_text(as_text(rows)); ui.close(); }); };
    let cell = |r: usize, c: &Cell| job(&c.spans, size, r == 0, *TEXT);
    egui::Frame::new().fill(white(0.04)).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(PAD_X, 4)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let avail = ui.available_width();
        let mut cols = vec![(0.0f32, 0.0f32); n];
        for (r, row) in rows.iter().enumerate() {
            for (c, x) in row.iter().enumerate() {
                let g = lay(ui, cell(r, x), f32::INFINITY);
                let mut word = 0.0f32;
                for line in &g.rows {
                    let mut w = 0.0;
                    for gl in &line.glyphs { if gl.chr.is_whitespace() { w = 0.0; } else { w += gl.advance_width; word = word.max(w); } }
                }
                let whole = g.size().x.ceil() + 1.0;
                cols[c] = (cols[c].0.max(word.ceil() + 1.0), cols[c].1.max(whole));
            }
        }
        for c in &mut cols { c.0 = c.0.clamp(COL_MIN, WORD_MAX).min(c.1); }
        let line = |ui: &egui::Ui, w: f32, a: f32| { let l = ui.max_rect().left(); ui.painter().hline(l..=l + w, ui.cursor().top(), Stroke::new(1.0, white(a))); };
        let Some(w) = widths(&cols, avail - CELL_GAP * (n - 1) as f32) else {
            // Too narrow for columns: each row as a small stack (only the header so far, while a reply streams: its cells).
            ui.set_width(avail);
            let (head, body) = if rows.len() > 1 { (Some(&rows[0]), &rows[1..]) } else { (None, rows) };
            for (i, row) in body.iter().enumerate() {
                if i > 0 { line(ui, avail, 0.12); }
                ui.add_space(6.0);
                for (c, x) in row.iter().enumerate().filter(|(_, x)| !x.spans.is_empty()) {
                    let x = stacked(head.and_then(|h| h.get(c)), x);
                    let g = lay(ui, job(&x.spans, size, head.is_none(), *TEXT), avail);
                    let r = ui.add(egui::Label::new(g.clone()).selectable(true));
                    link_click(ui, &r, &g, &x.links);
                    menu(&r);
                    ui.add_space(2.0);
                }
                ui.add_space(4.0);
            }
            return;
        };
        let total = w.iter().sum::<f32>() + CELL_GAP * (n - 1) as f32;
        let copying = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy | egui::Event::Cut)));
        // (Made in every frame: it uses up an automatic id.)
        let mut seams = ui.new_child(egui::UiBuilder::new().id_salt("seams"));
        if copying {
            ui.ctx().add_plugin(CopyMarks);
            seams.set_opacity(0.0);
            seams.style_mut().interaction.multi_widget_text_select = false; // a drag still going on must not end in a seam
        }
        for (r, row) in rows.iter().enumerate() {
            if r > 0 { line(ui, total, if r == 1 { 0.22 } else { 0.07 }); }
            let gs: Vec<_> = row.iter().enumerate().map(|(c, x)| lay(ui, cell(r, x), w[c])).collect();
            let h = gs.iter().map(|g| g.size().y).fold(size, f32::max);
            let (rect, back) = ui.allocate_exact_size(Vec2::new(total, h + 10.0), Sense::click());
            menu(&back);
            let mut left = rect.left();
            for (c, mut g) in gs.into_iter().enumerate() {
                // The label fills its cell (to just before the next column): a drag may end in the blank around a short text, and egui
                // takes along every label that is above the pointer, so also a short cell beside the wrapped one the pointer is in.
                Arc::make_mut(&mut g).rect.max = egui::pos2(w[c] + if c + 1 < n { CELL_GAP - 1.0 } else { PAD_X as f32 }, h);
                let at = egui::Rect::from_min_size(egui::pos2(left, rect.top() + 5.0), Vec2::new(w[c], h));
                left += w[c] + CELL_GAP;
                let mut child = ui.new_child(egui::UiBuilder::new().id_salt((r, c)).max_rect(at).layout(egui::Layout::top_down(egui::Align::Min)));
                if copying && c > 0 { seam(&mut seams, child.scope_id().with("tab"), '\t', at.left(), at.top()..at.bottom()); }
                let resp = child.add(egui::Label::new(if copying { marked(&g) } else { g.clone() }).selectable(true));
                link_click(&child, &resp, &g, &row[c].links);
                menu(&resp);
            }
            // Down to just inside the next row's cells.
            if copying && r + 1 < rows.len() { seam(&mut seams, back.id.with("row"), '\n', rect.left(), rect.top() + 5.0..rect.bottom() + 6.0); }
        }
    });
}

/// Draws the blocks into `ui` (width already set by the caller). Links open on a click that didn't select anything.
pub fn show(ui: &mut egui::Ui, text: &str, size: f32) {
    let blocks = parse(text);
    let mono = |s: f32| egui::FontId::monospace(s);
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 { ui.add_space(match b { Block::Text { head, .. } if *head > 0 => size * 0.7, Block::Text { mark, .. } if !mark.is_empty() => 2.0, _ => size * 0.5 }); }
        match b {
            Block::Table(rows) => { ui.push_id(("table", i), |ui| table(ui, rows, size)); }
            Block::Rule => { ui.separator(); }
            Block::Code(c) => {
                egui::Frame::new().fill(white(0.04)).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(c).font(mono(size - 2.0)).color(TEXT)).wrap().selectable(true));
                });
            }
            Block::Text { spans, links, head, mark, depth, quote } => {
                let fsize = match head { 1 => size + 5.0, 2 => size + 3.0, 3 => size + 1.5, _ => size };
                let mut job = job(spans, fsize, *head > 0, if *quote { *DIM } else { *TEXT });
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if *depth > 0 { ui.add_space(*depth as f32 * 18.0); }
                    if *quote { let (r, _) = ui.allocate_exact_size(Vec2::new(3.0, fsize * 1.3), Sense::hover()); ui.painter().rect_filled(r, 1.0, alpha(*DIM, 0.5)); }
                    if !mark.is_empty() { ui.add(egui::Label::new(RichText::new(mark).font(egui::FontId::proportional(fsize)).color(DIM)).selectable(true)); }
                    job.wrap.max_width = ui.available_width();
                    let galley = if links.is_empty() { None } else { Some(ui.painter().layout_job(job.clone())) };
                    let r = ui.add(egui::Label::new(job).wrap().selectable(true));
                    let Some(g) = galley else { return };
                    link_click(ui, &r, &g, links);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn texts(b: &[Block]) -> Vec<String> { b.iter().map(|b| match b { Block::Text { spans, mark, .. } => format!("{mark}|{}", spans.iter().map(|(t, _)| t.as_str()).collect::<String>()), Block::Code(c) => format!("code|{c}"), Block::Table(rows) => format!("table|{}", rows.iter().map(|r| r.iter().map(|c| c.spans.iter().map(|(t, _)| t.as_str()).collect::<String>()).collect::<Vec<_>>().join(";")).collect::<Vec<_>>().join("/")), Block::Rule => "rule".into() }).collect() }

    #[test]
    fn one_block_per_paragraph_item_and_code() {
        let b = parse("# Title\n\nSome **bold** and `code`\nnext line.\n\n- one\n- two\n  1. inner\n\n```rust\nfn x() {}\n```\n\n---\n\n| a | bb |\n|---|---|\n| ccc | d |\n");
        assert_eq!(texts(&b), vec!["|Title", "|Some bold and code next line.", "•|one", "•|two", "1.|inner", "code|fn x() {}", "rule", "table|a;bb/ccc;d"]);
        assert!(matches!(&b[0], Block::Text { head: 1, .. }));
        assert!(matches!(&b[4], Block::Text { depth: 1, .. }));
    }

    #[test]
    fn table_cells_keep_their_style_and_links() {
        let b = parse("before\n\n| Part | Where |\n|---|---|\n| **bold** x | `a.rs`, [docs](https://x.y) |\n| one<br>two | |\n\nafter **b**\n");
        assert_eq!(texts(&b), vec!["|before", "table|Part;Where/bold x;a.rs, docs/one\ntwo;", "|after b"]);
        let Block::Table(rows) = &b[1] else { panic!() };
        assert!(rows[1][0].spans[0].1.bold && !rows[1][0].spans[1].1.bold && rows[1][1].spans[0].1.code);
        assert_eq!(rows[1][1].links, vec![(6..10, "https://x.y".to_string())]);
    }

    #[test]
    fn table_copies_with_tabs_and_stacks_with_both_links() {
        let b = parse("| [Issue](https://x.y/i) | Cost |\n|---|---|\n| see [one](https://x.y/1) | -5 |\n");
        let Block::Table(rows) = &b[0] else { panic!() };
        assert_eq!(as_text(rows), "Issue\tCost\nsee one\t-5");
        let x = stacked(rows[0].first(), &rows[1][0]);
        assert_eq!(x.spans.iter().map(|(t, _)| t.as_str()).collect::<String>(), "Issue: see one");
        assert_eq!(x.links, vec![(0..5, "https://x.y/i".to_string()), (11..14, "https://x.y/1".to_string())]);
        assert!(x.spans[0].1.link && x.spans[0].1.bold);
    }

    /// Draws a frame of `md` in a pane `w` wide, with these events.
    fn pane(md: &str, w: f32) -> impl Fn(Vec<egui::Event>) -> egui::FullOutput + use<> {
        let (ctx, md) = (egui::Context::default(), md.to_string());
        let mut fonts = egui::FontDefinitions::default();
        let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); }
        ctx.set_fonts(fonts);
        let frame = move |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w, 600.0))), events, ..Default::default() };
            let mut fo = ctx.run_ui(input, |ui| show(ui, &md, 14.0));
            fo.textures_delta.clear();
            fo
        };
        frame(vec![]);
        frame
    }
    /// Where the label with this text is, and its first line's text in it.
    fn label(fo: &egui::FullOutput, t: &str) -> (egui::Rect, egui::Rect) {
        fo.shapes.iter().find_map(|s| match &s.shape { egui::Shape::Text(x) if x.galley.text() == t => Some((egui::Rect::from_min_size(x.pos, x.galley.size()), x.galley.rows[0].rect().translate(x.pos.to_vec2()))), _ => None }).unwrap_or_else(|| panic!("no label {t:?}"))
    }
    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event { egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() } }

    /// What Ctrl+C gives after a drag from the label `from` to the label `to`, in a pane `w` wide.
    /// `ends`: where in their widths it starts and stops (0 = left, 1 = right).
    fn dragged(md: &str, w: f32, from: &str, to: &str, ends: (f32, f32)) -> String {
        let frame = pane(md, w);
        let fo = frame(vec![]);
        let (a, b) = (label(&fo, from).0, label(&fo, to).0);
        let (a, b) = (egui::pos2(a.left() + 0.5 + (a.width() - 1.0) * ends.0, a.top() + 5.0), egui::pos2(b.left() + 0.5 + (b.width() - 1.0) * ends.1, b.bottom() - 5.0));
        frame(vec![egui::Event::PointerMoved(a)]);
        frame(vec![button(a, true)]);
        frame(vec![egui::Event::PointerMoved(a + (b - a) / 2.0)]);
        frame(vec![egui::Event::PointerMoved(b)]);
        let copy = || frame(vec![egui::Event::Copy]).platform_output.commands.into_iter().find_map(|c| match c { egui::OutputCommand::CopyText(t) => Some(t), _ => None }).unwrap_or_default();
        let held = copy();
        frame(vec![button(b, false)]);
        let got = copy();
        assert_eq!(held, got, "the same with the button still down");
        assert_eq!(copy(), got, "and copying keeps the selection");
        got
    }

    const COSTS: &str = "Above it.\n\n| What | Change | Cost |\n|---|---|---|\n| Refund | -5 | $20 |\n| Late fee | | (none) |\n| one<br>two | x | y |\n\nBelow it.\n";

    #[test]
    fn a_drag_over_cells_copies_tabs_and_lines() {
        let d = |from, to| dragged(COSTS, 600.0, from, to, (0.0, 1.0));
        assert_eq!(d("Refund", "$20"), "Refund\t-5\t$20");
        assert_eq!(d("What", "y"), "What\tChange\tCost\nRefund\t-5\t$20\nLate fee\t\t(none)\none two\tx\ty");
        assert_eq!(d("-5", "Late fee"), "-5\t$20\nLate fee");
        assert_eq!(dragged(COSTS, 600.0, "(none)", "Change", (1.0, 0.0)), "Change\tCost\nRefund\t-5\t$20\nLate fee\t\t(none)", "upwards");
        assert_eq!(d("Above it.", "Change"), "Above it.\n\nWhat\tChange", "from the text above");
        assert_eq!(d("(none)", "Below it."), "(none)\none two\tx\ty\n\nBelow it.", "to the text below");
        // A row whose cells wrap to different heights.
        let long = "word ".repeat(60); let long = long.trim_end();
        assert_eq!(dragged(&format!("| a | b | c |\n|---|---|---|\n| k | {long} | v |\n| k2 | m | v2 |\n"), 400.0, "a", "v2", (0.0, 1.0)), format!("a\tb\tc\nk\t{long}\tv\nk2\tm\tv2"));
        assert_eq!(dragged(&format!("| a | b | c |\n|---|---|---|\n| k | {long} | v |\n"), 400.0, "c", long, (0.0, 1.0)), format!("c\nk\t{long}"), "not the short cell beside the one it ends in");
        // Let go in the blank beside and below a short cell's text: `past` = right of the text, at the height of the row's last line.
        let md = format!("| a | b | c |\n|---|---|---|\n| k | {long} | v |\n");
        let frame = pane(&md, 400.0);
        let fo = frame(vec![]);
        let (from, mid, v) = (label(&fo, "a").1, label(&fo, long).0, label(&fo, "v").1);
        let past = egui::pos2(v.right() + 5.0, mid.bottom() - 5.0);
        for e in [egui::Event::PointerMoved(from.left_center()), button(from.left_center() + Vec2::new(0.5, 0.0), true), egui::Event::PointerMoved(mid.center()), egui::Event::PointerMoved(past), button(past, false)] { frame(vec![e]); }
        let got = frame(vec![egui::Event::Copy]).platform_output.commands.into_iter().find_map(|c| match c { egui::OutputCommand::CopyText(t) => Some(t), _ => None });
        assert_eq!(got, Some(format!("a\tb\tc\nk\t{long}\tv")), "the whole row");
    }

    #[test]
    fn a_link_in_a_cell_opens_on_its_text_only() {
        let words = "a link of many words that wraps in its cell";
        let frame = pane(&format!("| a | b |\n|---|---|\n| [{words}](https://x.y) | {} |\n", "word ".repeat(60)), 300.0);
        let (cell, text) = label(&frame(vec![]), words);
        assert!(cell.right() > text.right() + 6.0);
        let opened = |at: egui::Pos2| [vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)]].into_iter().any(|e| frame(e).platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::OpenUrl(_))));
        assert!(!opened(egui::pos2(text.right() + 4.0, text.center().y)), "the blank after its first line");
        assert!(opened(text.center()));
    }

    #[test]
    fn links_in_plain_text_open_on_every_line() {
        let long = "a link of many words that goes on to a second line";
        for md in ["[docs](https://x.y)".to_string(), "- [docs](https://x.y)".into(), "> [docs](https://x.y)".into(), "## [docs](https://x.y)".into(), format!("[{long}](https://x.y)"), format!("1. one\n   - [{long}](https://x.y)")] {
            let frame = pane(&md, 220.0);
            let lines: Vec<egui::Rect> = frame(vec![]).shapes.iter().find_map(|s| match &s.shape { egui::Shape::Text(x) if ["docs", long].contains(&x.galley.text()) => Some(x.galley.rows.iter().map(|r| r.rect().translate(x.pos.to_vec2())).collect()), _ => None }).unwrap();
            assert_eq!(lines.len() > 1, md.contains(long), "{md}");
            for at in lines.iter().map(|l| l.center()) {
                let opened = [vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)]].into_iter().any(|e| frame(e).platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::OpenUrl(_))));
                assert!(opened, "{md} at {at:?}");
            }
        }
    }

    #[test]
    fn a_drag_inside_one_label_copies_as_before() {
        assert_eq!(dragged(COSTS, 600.0, "one\ntwo", "one\ntwo", (0.0, 1.0)), "one\ntwo", "a line break inside one cell stays");
        let part = dragged(COSTS, 600.0, "Late fee", "Late fee", (0.0, 0.4));
        assert!(part.len() > 2 && part.len() < 8 && "Late fee".starts_with(&part), "{part:?}");
        assert_eq!(dragged("First one.\n\nSecond one.\n\n- item\n", 600.0, "First one.", "Second one.", (0.0, 1.0)), "First one.\n\nSecond one.");
        assert_eq!(dragged("```\na\tb\nc\n```\n\nafter\n", 600.0, "a\tb\nc", "after", (0.0, 1.0)), "a\tb\nc\n\nafter");
        // Too narrow for columns: the "header: text" lines copy as they are shown.
        assert_eq!(dragged("| Name | Text |\n|---|---|\n| aaaaaaaaaaaaaaaaaaaaaaaaaaaa | bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb |\n", 260.0, "Name: aaaaaaaaaaaaaaaaaaaaaaaaaaaa", "Text: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", (0.0, 1.0)), "Name: aaaaaaaaaaaaaaaaaaaaaaaaaaaa\nText: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    }

    #[test]
    fn table_columns_share_the_width() {
        assert_eq!(widths(&[(20.0, 20.0), (30.0, 50.0)], 400.0), Some(vec![20.0, 50.0]), "a small table stays compact");
        let w = widths(&[(90.0, 120.0), (90.0, 700.0), (90.0, 500.0)], 520.0).unwrap();
        assert!(w[0] == 120.0 && (w[1] - 200.0).abs() < 0.1 && (w[2] - 200.0).abs() < 0.1, "{w:?}");
        assert!(widths(&[(90.0, 100.0), (170.0, 900.0), (90.0, 90.0)], 349.0).is_none(), "too narrow: stacked rows");
    }

    #[test]
    fn only_web_links_open() {
        for u in ["https://x.y", "http://x.y/a", "HTTPS://X.Y"] { assert!(opens(u), "{u}"); }
        for u in ["file://host/x", "file:///C:/x", r"\\host\x", "//host/x", "ms-settings:x", "search-ms:query=x", "javascript:1", "https:x", "src/a.rs", "", "é"] { assert!(!opens(u), "{u}"); }
    }

    #[test]
    fn loose_list_and_links() {
        let b = parse("1. first\n\n   more\n2. see [docs](https://x.y) now\n");
        assert_eq!(texts(&b), vec!["1.|first", "|more", "2.|see docs now"]);
        assert!(matches!(&b[1], Block::Text { depth: 1, .. }));
        let Block::Text { links, .. } = &b[2] else { panic!() };
        assert_eq!(links, &vec![(4..8, "https://x.y".to_string())]);
    }
}
