//! Claude's replies as Markdown, drawn so a click-and-drag selects like plain text: every paragraph, heading, list item,
//! code block and table is ONE selectable label (egui_commonmark draws a label per inline piece, so a drag jumped between pieces).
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
    Rule,
}

/// Markdown -> blocks (pure; tested below).
pub fn parse(text: &str) -> Vec<Block> {
    let mut out = vec![];
    let (mut spans, mut links): (Vec<(String, Style)>, Vec<(std::ops::Range<usize>, String)>) = (vec![], vec![]);
    let (mut st, mut head, mut quote) = (Style::default(), 0u8, 0usize);
    let mut lists: Vec<Option<u64>> = vec![];
    let mut mark = String::new(); // the next text block's list marker
    let mut link: Option<(usize, String)> = None;
    let mut code: Option<String> = None;
    let mut table: Option<Vec<Vec<String>>> = None;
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
        if let Some(rows) = table.as_mut() {
            match ev {
                Event::Start(Tag::TableHead) | Event::Start(Tag::TableRow) => rows.push(vec![]),
                Event::Start(Tag::TableCell) => { if let Some(r) = rows.last_mut() { r.push(String::new()); } }
                Event::Text(t) | Event::Code(t) => { if let Some(c) = rows.last_mut().and_then(|r| r.last_mut()) { c.push_str(&t); } }
                Event::SoftBreak | Event::HardBreak => { if let Some(c) = rows.last_mut().and_then(|r| r.last_mut()) { c.push(' '); } }
                Event::End(TagEnd::Table) => { let rows = table.take().unwrap_or_default(); out.push(Block::Code(grid(&rows))); }
                _ => {}
            }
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

/// A table as aligned monospace columns (copies as readable text).
fn grid(rows: &[Vec<String>]) -> String {
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let w: Vec<usize> = (0..cols).map(|c| rows.iter().filter_map(|r| r.get(c)).map(|s| s.trim().chars().count()).max().unwrap_or(0)).collect();
    let line = |r: &Vec<String>| (0..cols).map(|c| { let s = r.get(c).map_or("", |s| s.trim()); format!("{s}{}", " ".repeat(w[c] - s.chars().count())) }).collect::<Vec<_>>().join("  ").trim_end().to_string();
    let mut out = vec![];
    for (i, r) in rows.iter().enumerate() {
        out.push(line(r));
        if i == 0 && rows.len() > 1 { out.push(w.iter().map(|n| "─".repeat(*n)).collect::<Vec<_>>().join("  ")); }
    }
    out.join("\n")
}

/// Draws the blocks into `ui` (width already set by the caller). Links open on a click that didn't select anything.
pub fn show(ui: &mut egui::Ui, text: &str, size: f32) {
    let blocks = parse(text);
    let mono = |s: f32| egui::FontId::monospace(s);
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 { ui.add_space(match b { Block::Text { head, .. } if *head > 0 => size * 0.7, Block::Text { mark, .. } if !mark.is_empty() => 2.0, _ => size * 0.5 }); }
        match b {
            Block::Rule => { ui.separator(); }
            Block::Code(c) => {
                egui::Frame::new().fill(white(0.04)).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(c).font(mono(size - 2.0)).color(TEXT)).wrap().selectable(true));
                });
            }
            Block::Text { spans, links, head, mark, depth, quote } => {
                let fsize = match head { 1 => size + 5.0, 2 => size + 3.0, 3 => size + 1.5, _ => size };
                let mut job = LayoutJob::default();
                for (t, s) in spans {
                    let font = if s.code { mono(fsize - 1.5) } else if s.bold || *head > 0 { semibold(fsize) } else { egui::FontId::proportional(fsize) };
                    let color = if s.link { BUSY } else if s.code { Color32::from_rgb(0xf0, 0xb8, 0x9a) } else if *quote { *DIM } else { *TEXT };
                    let mut f = TextFormat { font_id: font, color, italics: s.italic, ..Default::default() };
                    if s.code { f.background = white(0.07); }
                    if s.link { f.underline = Stroke::new(1.0, alpha(BUSY, 0.6)); }
                    if s.strike { f.strikethrough = Stroke::new(1.0, color); }
                    job.append(t, 0.0, f);
                }
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if *depth > 0 { ui.add_space(*depth as f32 * 18.0); }
                    if *quote { let (r, _) = ui.allocate_exact_size(Vec2::new(3.0, fsize * 1.3), Sense::hover()); ui.painter().rect_filled(r, 1.0, alpha(*DIM, 0.5)); }
                    if !mark.is_empty() { ui.add(egui::Label::new(RichText::new(mark).font(egui::FontId::proportional(fsize)).color(DIM)).selectable(true)); }
                    job.wrap.max_width = ui.available_width();
                    let galley = if links.is_empty() { None } else { Some(ui.painter().layout_job(job.clone())) };
                    let r = ui.add(egui::Label::new(job).wrap().selectable(true));
                    let Some(g) = galley else { return };
                    let Some(p) = r.hover_pos() else { return };
                    let at = g.cursor_from_pos(p - r.rect.min).index.0;
                    let Some((_, url)) = links.iter().find(|(span, _)| span.contains(&at)) else { return };
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if r.clicked() { ui.ctx().open_url(egui::OpenUrl::new_tab(url)); }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn texts(b: &[Block]) -> Vec<String> { b.iter().map(|b| match b { Block::Text { spans, mark, .. } => format!("{mark}|{}", spans.iter().map(|(t, _)| t.as_str()).collect::<String>()), Block::Code(c) => format!("code|{c}"), Block::Rule => "rule".into() }).collect() }

    #[test]
    fn one_block_per_paragraph_item_and_code() {
        let b = parse("# Title\n\nSome **bold** and `code`\nnext line.\n\n- one\n- two\n  1. inner\n\n```rust\nfn x() {}\n```\n\n---\n\n| a | bb |\n|---|---|\n| ccc | d |\n");
        assert_eq!(texts(&b), vec!["|Title", "|Some bold and code next line.", "•|one", "•|two", "1.|inner", "code|fn x() {}", "rule", "code|a    bb\n───  ──\nccc  d"]);
        assert!(matches!(&b[0], Block::Text { head: 1, .. }));
        assert!(matches!(&b[4], Block::Text { depth: 1, .. }));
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
