//! The Code tab's editor: a text widget of its own, not egui's `TextEdit`. `Text` is the file being typed in (lines with their own line ends, cursor,
//! undo, find; pure, no egui), `lex` its colours, `Editor` + `show` the widget. Only the rows on screen, and of a long line only the part on screen,
//! are laid out. Letters sit on a grid of cells like a terminal's, so where a column is on screen is arithmetic, not layout.
//! `Text::new` walks the whole file and touches nothing of the UI: for a big one it can run on a thread of its own.
#![allow(dead_code)] // until the Code tab is built on it (board step 7.6)
use crate::backend::files::Disk;
use eframe::egui::Color32;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::{Arc, LazyLock};

// ---------- the text
/// A place in the text: `byte` is into the line's text and always on a character's edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos { pub line: usize, pub byte: usize }
/// The selection: from `anchor` (where it began) to `head` (the cursor); both the same = nothing selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sel { pub anchor: Pos, pub head: Pos }
impl Sel {
    fn at(p: Pos) -> Sel { Sel { anchor: p, head: p } }
    pub fn span(&self) -> (Pos, Pos) { (self.anchor.min(self.head), self.anchor.max(self.head)) }
    pub fn empty(&self) -> bool { self.anchor == self.head }
}

/// How a line ends in the file. Only the last line has `None`. A lone `\r` is no line end here: it stays in the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Eol { None, Lf, CrLf }
impl Eol { fn s(self) -> &'static str { match self { Eol::None => "", Eol::Lf => "\n", Eol::CrLf => "\r\n" } } }

#[derive(Clone, Debug)]
struct Line {
    text: String, eol: Eol,
    /// Printable ASCII only: a byte is a cell.
    plain: bool,
    /// How many cells it takes.
    cols: u32,
    /// (byte, cell) every `MARK` bytes of a long line that isn't plain, so nothing walks it from its start.
    marks: Box<[(u32, u32)]>,
    /// The lexer's state at its start (valid up to `Text::lexed`).
    st: St,
}
const MARK: usize = 1024;
/// A tab goes to the next multiple of this many cells.
const TAB: usize = 4;

/// Characters that belong to the one before them (accents, joiners, variation selectors, skin tones).
fn joins(c: char) -> bool { matches!(c, '\u{300}'..='\u{36f}' | '\u{483}'..='\u{489}' | '\u{591}'..='\u{5bd}' | '\u{64b}'..='\u{65f}' | '\u{e31}' | '\u{e34}'..='\u{e3a}' | '\u{e47}'..='\u{e4e}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{200c}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e01ef}') }
/// Characters nobody would see, or that turn the text around: drawn as a red dot.
fn hidden(c: char) -> bool { (c.is_control() && c != '\t') || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}') }
/// Cells `c` takes at cell `col`.
fn cells(c: char, col: usize) -> usize {
    match c {
        '\t' => TAB - col % TAB,
        '\u{1100}'..='\u{115f}' | '\u{2e80}'..='\u{303e}' | '\u{3041}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe6f}' | '\u{ff00}'..='\u{ff60}' | '\u{ffe0}'..='\u{ffe6}' | '\u{1f300}'..='\u{1f64f}' | '\u{1f680}'..='\u{1f6ff}' | '\u{1f900}'..='\u{1f9ff}' | '\u{20000}'..='\u{3fffd}' => 2,
        _ => 1,
    }
}
/// Where the character at `i` ends, with everything that belongs to it.
fn next_edge(s: &str, i: usize) -> usize {
    let mut it = s[i..].char_indices().peekable();
    let Some((_, mut last)) = it.next() else { return s.len() };
    while let Some(&(o, c)) = it.peek() {
        if last == '\t' || !(joins(c) || (last == '\u{200d}' && !c.is_ascii())) { return i + o; }
        last = c; it.next();
    }
    s.len()
}
fn floor(s: &str, mut i: usize) -> usize { i = i.min(s.len()); while !s.is_char_boundary(i) { i -= 1; } i }

impl Line {
    fn new(text: String, eol: Eol) -> Line { let mut l = Line { text, eol, plain: true, cols: 0, marks: Box::default(), st: St::default() }; l.measure(); l }
    fn measure(&mut self) {
        self.plain = self.text.bytes().all(|b| (0x20..0x7f).contains(&b));
        let mut marks = vec![];
        self.cols = if self.plain { self.text.len() } else {
            let (mut i, mut col) = (0, 0);
            while i < self.text.len() {
                if i >= (marks.len() + 1) * MARK { marks.push((i as u32, col as u32)); }
                (i, col) = self.step(i, col);
            }
            col
        } as u32;
        self.marks = marks.into();
    }
    /// The character at (byte, cell) → where the next one is.
    fn step(&self, i: usize, col: usize) -> (usize, usize) { (next_edge(&self.text, i), col + cells(self.text[i..].chars().next().unwrap_or(' '), col)) }
    /// The last known (byte, cell) for which `before` holds.
    fn mark(&self, before: impl Fn(&(u32, u32)) -> bool) -> (usize, usize) { let n = self.marks.partition_point(before); if n == 0 { (0, 0) } else { let m = self.marks[n - 1]; (m.0 as usize, m.1 as usize) } }
    fn col(&self, byte: usize) -> usize {
        if self.plain { return byte.min(self.text.len()); }
        let (mut i, mut col) = self.mark(|m| m.0 as usize <= byte);
        while i < self.text.len() { let n = self.step(i, col); if n.0 > byte { break; } (i, col) = n; }
        col
    }
    /// (byte, cell) of the character that covers cell `col`; the line's end past it.
    fn cover(&self, col: usize) -> (usize, usize) {
        if self.plain { let i = col.min(self.text.len()); return (i, i); }
        let (mut i, mut at) = self.mark(|m| m.1 as usize <= col);
        while i < self.text.len() { let n = self.step(i, at); if n.1 > col { break; } (i, at) = n; }
        (i, at)
    }
    /// The edge between two characters nearest to `x` cells.
    fn byte_near(&self, x: f32) -> usize {
        let (i, at) = self.cover(x.max(0.0) as usize);
        if i >= self.text.len() { return i; }
        let n = self.step(i, at);
        if x - at as f32 > (n.1 - at) as f32 / 2.0 { n.0 } else { i }
    }
    /// The start of the run of letters of class `c` that ends at `end`: whole letters, each by its first character.
    fn run_back(&self, end: usize, c: Option<u8>) -> usize {
        let (mut edge, mut c, mut it) = (end, c, self.text[..end].char_indices().rev().peekable());
        while let Some((o, x)) = it.next() {
            if it.peek().is_some_and(|&(_, p)| p != '\t' && (joins(x) || (p == '\u{200d}' && !x.is_ascii()))) { continue; }
            if *c.get_or_insert(word_class(x)) != word_class(x) { break; }
            edge = o;
        }
        edge
    }
    /// The end of the run of letters like the one at `from`.
    fn run_on(&self, from: usize) -> usize {
        let (class, mut i) = (|i: usize| self.text[i..].chars().next().map(word_class), from);
        while i < self.text.len() && class(i) == class(from) { i = next_edge(&self.text, i); }
        i
    }
    /// The start of the letter `byte` lies in.
    fn whole(&self, byte: usize) -> usize { if byte >= self.text.len() { byte } else { self.before(byte + 1) } }
    /// Where the character before `byte` begins.
    fn before(&self, byte: usize) -> usize {
        if self.plain { return byte.saturating_sub(1); }
        let (mut i, _) = self.mark(|m| (m.0 as usize) < byte);
        loop { let n = next_edge(&self.text, i); if n >= byte || n == i { return i; } i = n; }
    }
    /// Bytes of white space it begins with.
    fn indent(&self) -> usize { self.text.len() - self.text.trim_start_matches([' ', '\t']).len() }
}

/// A piece of a file as lines, the last without an end. (Not one string: a lone `\r` that an edit leaves before a `\n` would come back as one line end,
/// and the places in older undo steps would be off.)
type Piece = Vec<(String, Eol)>;
fn pieces(raw: &str) -> Piece {
    let mut out: Piece = raw.split('\n').map(|l| match l.strip_suffix('\r') { Some(t) => (t.to_string(), Eol::CrLf), None => (l.to_string(), Eol::Lf) }).collect();
    // The last one has no line end: a `\r` there is text.
    if let Some(l) = out.last_mut() { if l.1 == Eol::CrLf { l.0.push('\r'); } l.1 = Eol::None; }
    out
}
fn parse(raw: &str) -> Vec<Line> { pieces(raw).into_iter().map(|(t, e)| Line::new(t, e)).collect() }
fn bytes(p: &Piece) -> usize { p.iter().map(|(t, e)| t.len() + e.s().len()).sum() }

/// One replaced stretch.
#[derive(Clone, Debug)]
struct Change { at: Pos, old: Piece, new: Piece }
/// Where a piece put in at `at` ends.
fn end_of(at: Pos, p: &Piece) -> Pos { let n = p.last().map_or(0, |l| l.0.len()); if p.len() > 1 { Pos { line: at.line + p.len() - 1, byte: n } } else { Pos { line: at.line, byte: at.byte + n } } }
/// Where `p` is after the stretch `at..old` became `at..new`.
fn moved(p: Pos, at: Pos, old: Pos, new: Pos) -> Pos {
    if p < at || (p == at && old > at) { return p; }
    if p >= old { return if p.line == old.line { Pos { line: new.line, byte: new.byte + p.byte - old.byte } } else { Pos { line: p.line - old.line + new.line, byte: p.byte } }; }
    // Inside what was replaced: the same line of the new text, if it has that many.
    if new.line == at.line { return Pos { line: at.line, byte: if p.line == at.line { p.byte.min(new.byte) } else { new.byte } }; }
    let last = if new.byte == 0 { new.line - 1 } else { new.line };
    Pos { line: p.line.min(last), byte: p.byte }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind { Type, Back, Del, Other }
/// What one Ctrl+Z takes back.
#[derive(Clone, Debug)]
struct Group { kind: Kind, changes: Vec<Change>, before: Sel, after: Sel }
impl Group { fn weight(&self) -> usize { self.changes.iter().map(|c| bytes(&c.old) + bytes(&c.new) + 64).sum() } }
/// Undo keeps this many bytes; the oldest go first.
const UNDO_MAX: usize = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go { Left, Right, WordLeft, WordRight, Up(usize), Down(usize), Home, End, Top, Bottom }

/// Lines `at..at + old` became `new` lines: what a disk's new text did to the lines (the scroll follows it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shift { pub at: usize, pub old: usize, pub new: usize }

pub struct Text {
    lines: Vec<Line>,
    /// What Enter puts in: the line end most lines have.
    usual: Eol,
    /// One step of indent, as the file does it.
    unit: String,
    pub sel: Sel,
    /// The cell Up and Down aim for.
    goal: Option<usize>,
    /// The file as it was last read or saved.
    base: Arc<Disk>,
    /// Bytes of `raw()`.
    len: usize,
    dirty: bool,
    undo: VecDeque<Group>, redo: Vec<Group>, heavy: usize,
    /// The next edit starts an undo step of its own.
    sealed: bool,
    /// Counts every change of the text.
    pub version: u64,
    lang: Option<&'static Lang>,
    /// Lines up to and with this one know their lexer state.
    lexed: usize,
    /// Lines from..=to have states from before an edit above them: right again as soon as one of them comes out the same.
    hold: Option<(usize, usize)>,
}

fn word_class(c: char) -> u8 { if c.is_whitespace() { 0 } else if c.is_alphanumeric() || c == '_' || joins(c) { 1 } else { 2 } }

impl Text {
    pub fn new(path: &str, disk: Arc<Disk>) -> Text {
        let mut t = Text { lines: parse(&disk.raw), usual: Eol::Lf, unit: String::new(), sel: Sel::default(), goal: None, len: disk.raw.len(), base: disk, dirty: false, undo: VecDeque::new(), redo: vec![], heavy: 0, sealed: false, version: 0, lang: lang_of(path), lexed: 0, hold: None };
        t.habits(path);
        t
    }
    /// The file's usual line end and indent.
    fn habits(&mut self, path: &str) {
        let n = |e| self.lines.iter().filter(|l| l.eol == e).count();
        self.usual = if n(Eol::CrLf) > n(Eol::Lf) { Eol::CrLf } else { Eol::Lf };
        let (mut tabs, mut steps, mut was) = (0, [0usize; 9], 0);
        for l in self.lines.iter().filter(|l| !l.text.trim().is_empty()).take(5000) {
            if l.text.starts_with('\t') { tabs += 1; continue; }
            let n = l.indent();
            if n > was && n - was <= 8 { steps[n - was] += 1; }
            was = n;
        }
        let spaces = [2, 4, 8, 3].into_iter().max_by_key(|&n| (steps[n], n == 4)).filter(|&n| steps[n] > 0);
        let name = path.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
        let tab = tabs > steps.iter().sum::<usize>() || (tabs == 0 && spaces.is_none() && (name.ends_with(".go") || name == "makefile"));
        self.unit = if tab { "\t".into() } else { " ".repeat(spaces.unwrap_or(4)) };
    }

    pub fn raw(&self) -> String { let mut s = String::with_capacity(self.len); for l in &self.lines { s.push_str(&l.text); s.push_str(l.eol.s()); } s }
    pub fn base(&self) -> &Arc<Disk> { &self.base }
    /// The text isn't what was last read or saved.
    pub fn dirty(&self) -> bool { self.dirty }
    pub fn rows(&self) -> usize { self.lines.len() }
    pub fn line(&self, i: usize) -> &str { self.lines.get(i).map_or("", |l| &l.text) }
    fn last(&self) -> Pos { let l = self.lines.len() - 1; Pos { line: l, byte: self.lines[l].text.len() } }
    /// The start of a line, or the text's end past the last one.
    fn start(&self, line: usize) -> Pos { if line < self.lines.len() { Pos { line, byte: 0 } } else { self.last() } }
    fn clamp(&self, p: Pos) -> Pos { if p.line >= self.lines.len() { self.last() } else { Pos { line: p.line, byte: floor(&self.lines[p.line].text, p.byte) } } }
    fn equals(&self, raw: &str) -> bool {
        if raw.len() != self.len { return false; }
        let (b, mut i) = (raw.as_bytes(), 0);
        self.lines.iter().all(|l| [l.text.as_str(), l.eol.s()].iter().all(|s| { let ok = b.get(i..i + s.len()) == Some(s.as_bytes()); i += s.len(); ok }))
    }
    fn between(&self, a: Pos, b: Pos) -> Piece {
        if a.line == b.line { return vec![(self.lines[a.line].text[a.byte..b.byte].to_string(), Eol::None)]; }
        let mut p = vec![(self.lines[a.line].text[a.byte..].to_string(), self.lines[a.line].eol)];
        p.extend(self.lines[a.line + 1..b.line].iter().map(|l| (l.text.clone(), l.eol)));
        p.push((self.lines[b.line].text[..b.byte].to_string(), Eol::None));
        p
    }
    /// What is selected, its lines ended by `\n`.
    pub fn selected(&self) -> String { let (a, b) = self.sel.span(); self.between(a, b).into_iter().map(|l| l.0).collect::<Vec<_>>().join("\n") }

    /// The one place where the text changes: `a..b` becomes `new`.
    fn splice(&mut self, a: Pos, b: Pos, new: Piece) -> Change {
        let old = self.between(a, b);
        self.len = self.len - bytes(&old) + bytes(&new);
        self.version += 1;
        let added = new.len() - 1;
        if a.line == b.line && added == 0 { let l = &mut self.lines[a.line]; l.text.replace_range(a.byte..b.byte, &new[0].0); l.measure(); } else {
            let (st, tail, eol) = (self.lines[a.line].st, self.lines[b.line].text[b.byte..].to_string(), self.lines[b.line].eol);
            let mut mid: Vec<Line> = new.iter().map(|(t, e)| Line::new(t.clone(), *e)).collect();
            mid[0].text.insert_str(0, &self.lines[a.line].text[..a.byte]);
            mid[0].measure(); mid[0].st = st;
            let l = mid.last_mut().unwrap();
            l.text.push_str(&tail); l.eol = eol; l.measure();
            self.lines.splice(a.line..=b.line, mid);
        }
        // The lexer: what follows keeps the states it had, until they prove wrong or right.
        let shift = |i: usize| i - b.line + a.line + added;
        self.hold = match self.hold { Some((f, t)) if t > b.line => Some((shift(f.max(b.line + 1)), shift(t))), _ if self.lexed > b.line => Some((a.line + added + 1, shift(self.lexed))), _ => None };
        self.lexed = self.lexed.min(a.line);
        Change { at: a, old, new }
    }
    /// After every change: is it still the saved text, and are the cursor's ends in it?
    fn settle(&mut self) {
        self.sel = Sel { anchor: self.clamp(self.sel.anchor), head: self.clamp(self.sel.head) };
        self.goal = None;
        self.dirty = !self.equals(&self.base.raw);
    }
    /// Book `changes` (done already, `sel` is where the cursor went) as an undo step, or into the last one while the same kind of typing goes on.
    fn book(&mut self, kind: Kind, before: Sel, changes: Vec<Change>) {
        if changes.is_empty() { return; }
        self.settle();
        self.redo.clear();
        let mut g = Group { kind, changes, before, after: self.sel };
        self.heavy += g.weight();
        // A word is a step: the blank after it starts the next one.
        let goes_on = |l: &&mut Group| {
            let (was, now) = (l.changes.last().map_or("", |c| &c.new[0].0), &g.changes[0].new[0].0);
            kind != Kind::Other && l.kind == kind && l.after == before && before.empty() && (kind != Kind::Type || !now.starts_with(char::is_whitespace) || was.ends_with(char::is_whitespace))
        };
        match self.undo.back_mut().filter(|_| !self.sealed).filter(goes_on) {
            Some(l) => {
                l.after = g.after;
                let c = g.changes.remove(0);
                match l.changes.last_mut() { Some(p) if kind == Kind::Type => { p.new[0].0.push_str(&c.new[0].0); self.heavy -= 64; } _ => l.changes.push(c) }
            }
            None => self.undo.push_back(g),
        }
        while self.heavy > UNDO_MAX && self.undo.len() > 1 { self.heavy = self.heavy.saturating_sub(self.undo.pop_front().map_or(0, |g| g.weight())); }
        self.sealed = false;
    }
    fn replace(&mut self, kind: Kind, a: Pos, b: Pos, new: &str) {
        if a == b && new.is_empty() { return; }
        let before = self.sel;
        let c = self.splice(a, b, pieces(new));
        self.sel = Sel::at(end_of(a, &c.new));
        self.book(kind, before, vec![c]);
    }
    /// Typed or pasted text, with the file's usual line ends.
    fn ours(&self, s: &str) -> String { s.replace("\r\n", "\n").replace('\r', "\n").replace('\n', self.usual.s()) }
    pub fn type_text(&mut self, s: &str) { let ((a, b), new) = (self.sel.span(), self.ours(s)); self.replace(if new.contains('\n') { Kind::Other } else { Kind::Type }, a, b, &new); }
    /// `lines`: whole lines, copied with nothing selected: they go in above the cursor's line.
    pub fn paste(&mut self, s: &str, lines: bool) {
        let new = self.ours(s);
        if !lines || !self.sel.empty() { let (a, b) = self.sel.span(); return self.replace(Kind::Other, a, b, &new); }
        let (before, a) = (self.sel, Pos { line: self.sel.head.line, byte: 0 });
        let c = self.splice(a, a, pieces(&new));
        self.sel = Sel::at(moved(before.head, a, a, end_of(a, &c.new)));
        self.book(Kind::Other, before, vec![c]);
    }
    /// Enter: a new line with the indent of this one.
    pub fn newline(&mut self) {
        let (a, b) = self.sel.span();
        let l = &self.lines[a.line];
        let new = format!("{}{}", self.usual.s(), &l.text[..l.indent().min(a.byte)]);
        self.replace(Kind::Other, a, b, &new);
    }
    /// The lines Tab moves: not the last one when the selection ends at its start.
    fn touched(&self) -> Range<usize> { let (a, b) = self.sel.span(); a.line..if b.byte == 0 && b.line > a.line { b.line } else { b.line + 1 } }
    pub fn tab(&mut self) {
        let (a, b) = self.sel.span();
        if a.line == b.line {
            let new = if self.unit == "\t" { self.unit.clone() } else { " ".repeat(self.unit.len() - self.lines[a.line].col(a.byte) % self.unit.len()) };
            return self.replace(Kind::Other, a, b, &new);
        }
        let (before, unit) = (self.sel, self.unit.clone());
        let (mut sel, mut ch) = (before, vec![]);
        for l in self.touched() {
            if self.lines[l].text.is_empty() { continue; }
            ch.push(self.splice(Pos { line: l, byte: 0 }, Pos { line: l, byte: 0 }, pieces(&unit)));
            for p in [&mut sel.anchor, &mut sel.head] { if p.line == l && p.byte > 0 { p.byte += unit.len(); } }
        }
        self.sel = sel;
        self.book(Kind::Other, before, ch);
    }
    pub fn untab(&mut self) {
        let before = self.sel;
        let (mut sel, mut ch) = (before, vec![]);
        for l in self.touched() {
            let t = &self.lines[l].text;
            let n = if t.starts_with('\t') { 1 } else { t.bytes().take(if self.unit == "\t" { TAB } else { self.unit.len() }).take_while(|b| *b == b' ').count() };
            if n == 0 { continue; }
            ch.push(self.splice(Pos { line: l, byte: 0 }, Pos { line: l, byte: n }, pieces("")));
            for p in [&mut sel.anchor, &mut sel.head] { if p.line == l { p.byte = p.byte.saturating_sub(n); } }
        }
        self.sel = sel;
        self.book(Kind::Other, before, ch);
    }
    pub fn backspace(&mut self, word: bool) {
        let (a, b) = self.sel.span();
        if a != b { return self.replace(Kind::Other, a, b, ""); }
        let (l, step) = (&self.lines[a.line], self.unit.len());
        // In an indent of spaces it goes back a whole step.
        let from = if word { self.to(a, Go::WordLeft) } else if step > 1 && a.byte > 0 && l.text[..a.byte].bytes().all(|c| c == b' ') { Pos { line: a.line, byte: (a.byte - 1) / step * step } } else { self.to(a, Go::Left) };
        self.replace(if from.line == a.line { Kind::Back } else { Kind::Other }, from, a, "");
    }
    pub fn delete(&mut self, word: bool) {
        let (a, b) = self.sel.span();
        if a != b { return self.replace(Kind::Other, a, b, ""); }
        let to = self.to(a, if word { Go::WordRight } else { Go::Right });
        self.replace(if to.line == a.line { Kind::Del } else { Kind::Other }, a, to, "");
    }
    /// What Ctrl+C takes: the selection, or with none the whole line (true).
    pub fn copy(&self) -> (String, bool) { if self.sel.empty() { (format!("{}\n", self.line(self.sel.head.line)), true) } else { (self.selected(), false) } }
    pub fn cut(&mut self) {
        let (a, b) = self.sel.span();
        if a != b { return self.replace(Kind::Other, a, b, ""); }
        // The last line has no end of its own: the one before it goes.
        let (from, to) = if a.line + 1 < self.lines.len() { (self.start(a.line), self.start(a.line + 1)) } else if a.line > 0 { (Pos { line: a.line - 1, byte: self.lines[a.line - 1].text.len() }, self.last()) } else { (Pos::default(), self.last()) };
        self.replace(Kind::Other, from, to, "");
    }
    pub fn undo(&mut self) -> bool {
        let Some(g) = self.undo.pop_back() else { return false };
        self.heavy = self.heavy.saturating_sub(g.weight());
        for c in g.changes.iter().rev() { self.splice(c.at, end_of(c.at, &c.new), c.old.clone()); }
        self.sel = g.before; self.sealed = true; self.settle();
        self.redo.push(g);
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some(g) = self.redo.pop() else { return false };
        for c in &g.changes { self.splice(c.at, end_of(c.at, &c.old), c.new.clone()); }
        self.sel = g.after; self.sealed = true; self.settle();
        self.heavy += g.weight();
        self.undo.push_back(g);
        true
    }

    /// Ctrl+S: what is typed from here on is an undo step of its own.
    pub fn seal(&mut self) { self.sealed = true; }
    /// The file was written: `disk` is the text that went out (more may have been typed since).
    pub fn saved(&mut self, disk: Arc<Disk>) { self.base = disk; self.sealed = true; self.dirty = !self.equals(&self.base.raw); }
    /// The file holds something new: take it over where it differs, so the cursor stays with its line. One undo step, unsaved text included.
    pub fn reload(&mut self, path: &str, disk: Arc<Disk>) -> Vec<Shift> {
        let new = parse(&disk.raw);
        let (before, mut ch) = (self.sel, vec![]);
        // Lines as numbers, equal ones the same.
        let (mut ids, mut n) = (HashMap::new(), [vec![], vec![]]);
        for (n, lines) in n.iter_mut().zip([&self.lines, &new]) { for l in lines { let next = ids.len() as u32; n.push(*ids.entry((l.text.as_str(), l.eol)).or_insert(next)); } }
        // Lines were added below a last line without an end: it counts as the same line, so the cursor stays on it, and gets its end first.
        let end = self.last();
        let grown = new.iter().rev().find(|l| end.byte > 0 && l.eol != Eol::None && l.text == self.lines[end.line].text).filter(|l| new.last().is_some_and(|n| n.text != l.text)).map(|l| l.eol);
        if let Some(e) = grown { n[0][end.line] = ids[&(self.lines[end.line].text.as_str(), e)]; }
        let diff = hunks(&n[0], &n[1]);
        if let Some(e) = grown.filter(|_| !diff.iter().any(|h| h.0.contains(&end.line))) { ch.push(self.splice(end, end, vec![(String::new(), e), (String::new(), Eol::None)])); }
        let (mut sel, mut shifts) = (before, vec![]);
        // From the bottom up: the places above stay right.
        for (o, n) in diff.into_iter().rev() {
            let even = o.len() == n.len();
            let parts: Vec<(Range<usize>, Range<usize>)> = if even { o.clone().zip(n.clone()).map(|(i, k)| (i..i + 1, k..k + 1)).rev().collect() } else { vec![(o.clone(), n.clone())] };
            for (o, n) in parts {
                let (from, to, text) = if even && self.lines[o.start].eol == new[n.start].eol {
                    let (x, y) = (self.lines[o.start].text.as_str(), new[n.start].text.as_str());
                    let p = floor(x, x.bytes().zip(y.bytes()).take_while(|(a, b)| a == b).count());
                    let mut s = x[p..].bytes().rev().zip(y[p..].bytes().rev()).take_while(|(a, b)| a == b).count();
                    while !x.is_char_boundary(x.len() - s) { s -= 1; }
                    (Pos { line: o.start, byte: p }, Pos { line: o.start, byte: x.len() - s }, y[p..y.len() - s].to_string())
                } else { (self.start(o.start), self.start(o.end), new[n].iter().map(|l| format!("{}{}", l.text, l.eol.s())).collect()) };
                if from == to && text.is_empty() { continue; }
                let c = self.splice(from, to, pieces(&text));
                let end = end_of(from, &c.new);
                sel = Sel { anchor: moved(sel.anchor, from, to, end), head: moved(sel.head, from, to, end) };
                ch.push(c);
            }
            if !even { shifts.push(Shift { at: o.start, old: o.len(), new: n.len() }); }
        }
        self.base = disk;
        self.sel = sel;
        self.sealed = true;
        if ch.is_empty() { self.settle(); } else { self.book(Kind::Other, before, ch); self.sealed = true; self.habits(path); }
        shifts
    }

    /// Where `p` goes.
    fn to(&self, p: Pos, go: Go) -> Pos {
        let l = &self.lines[p.line];
        match go {
            Go::Left if p.byte > 0 => Pos { line: p.line, byte: l.before(p.byte) },
            Go::Left | Go::WordLeft if p.byte == 0 => if p.line > 0 { Pos { line: p.line - 1, byte: self.lines[p.line - 1].text.len() } } else { p },
            Go::Right | Go::WordRight if p.byte >= l.text.len() => if p.line + 1 < self.lines.len() { Pos { line: p.line + 1, byte: 0 } } else { p },
            Go::Right => Pos { line: p.line, byte: next_edge(&l.text, p.byte) },
            Go::WordLeft => Pos { line: p.line, byte: l.run_back(l.text[..p.byte].trim_end().len(), None) },
            Go::WordRight => Pos { line: p.line, byte: l.run_on(l.text.len() - l.text[p.byte..].trim_start().len()) },
            Go::Home => { let n = l.indent(); Pos { line: p.line, byte: if p.byte == n { 0 } else { n } } }
            Go::End => Pos { line: p.line, byte: l.text.len() },
            Go::Top => Pos::default(),
            Go::Bottom => self.last(),
            Go::Up(n) => if p.line == 0 { Pos::default() } else { self.on_row(p.line.saturating_sub(n), self.goal.unwrap_or_else(|| l.col(p.byte))) },
            Go::Down(n) => if p.line + 1 == self.lines.len() { self.last() } else { self.on_row(p.line + n, self.goal.unwrap_or_else(|| l.col(p.byte))) },
            Go::Left => p,
        }
    }
    fn on_row(&self, line: usize, col: usize) -> Pos { let line = line.min(self.lines.len() - 1); Pos { line, byte: self.lines[line].byte_near(col as f32) } }
    /// Move the cursor; `extend` = Shift is held.
    pub fn go(&mut self, go: Go, extend: bool) {
        let h = self.sel.head;
        let goal = matches!(go, Go::Up(_) | Go::Down(_)).then(|| self.goal.unwrap_or_else(|| self.lines[h.line].col(h.byte)));
        let (a, b) = self.sel.span();
        let p = if !extend && a != b && go == Go::Left { a } else if !extend && a != b && go == Go::Right { b } else { self.to(h, go) };
        self.sel = Sel { anchor: if extend { self.sel.anchor } else { p }, head: p };
        self.goal = goal;
        self.sealed = true;
    }
    pub fn select(&mut self, anchor: Pos, head: Pos) { self.sel = Sel { anchor: self.clamp(anchor), head: self.clamp(head) }; self.goal = None; self.sealed = true; }
    pub fn select_all(&mut self) { self.select(Pos::default(), self.last()); }
    /// The word (or run of signs, or of blanks) at `p`.
    pub fn word_at(&self, p: Pos) -> (Pos, Pos) {
        let (line, l) = (p.line, &self.lines[p.line]);
        let at = l.whole(p.byte);
        let Some(c) = l.text[at..].chars().next().map(word_class) else { return (Pos { line, byte: l.run_back(at, None) }, p) };
        (Pos { line, byte: l.run_back(at, Some(c)) }, Pos { line, byte: l.run_on(at) })
    }

    /// The next hit after `from` (before it with `back`), round the end of the text if need be.
    pub fn find(&self, q: &Query, from: Pos, back: bool) -> Option<(Pos, Pos)> {
        let n = self.lines.len();
        let hit = |l: usize, r: (usize, usize)| (Pos { line: l, byte: r.0 }, Pos { line: l, byte: r.1 });
        let last = |l: usize, to: usize| { let (t, mut at, mut got) = (&self.lines[l].text, 0, None); while let Some(r) = q.find(t, at).filter(|r| r.0 < to) { at = r.1; got = Some(r); } got.map(|r| hit(l, r)) };
        if back { return last(from.line, from.byte).or_else(|| (1..=n).find_map(|i| last((from.line + n - i) % n, usize::MAX))); }
        q.find(&self.lines[from.line].text, from.byte).map(|r| hit(from.line, r)).or_else(|| (1..=n).find_map(|i| { let l = (from.line + i) % n; q.find(&self.lines[l].text, 0).map(|r| hit(l, r)) }))
    }

    /// Work out the lexer's states down to `line`, but no more than `budget` bytes now. False = not there yet.
    fn lex_to(&mut self, line: usize, budget: usize) -> bool {
        let Some(lang) = self.lang else { return true };
        let (line, mut used, mut buf) = (line.min(self.lines.len() - 1), 0, vec![]);
        while self.lexed < line {
            if used > budget { return false; }
            let (l, k) = (&self.lines[self.lexed], self.lexed + 1);
            used += l.text.len() + 8;
            let st = lex(lang, &l.text, l.st, &mut buf);
            let same = self.lines[k].st == st;
            self.lines[k].st = st;
            self.lexed = k;
            if let Some((f, t)) = self.hold.filter(|h| k >= h.0) { if same { self.lexed = t.max(k); self.hold = None; } else { self.hold = (k < t).then_some((f.max(k + 1), t)); } }
        }
        true
    }
}

/// Which lines of `a` became which of `b`: lines that occur once in both hold the rest in place (as `git diff --patience` does it).
fn hunks(a: &[u32], b: &[u32]) -> Vec<(Range<usize>, Range<usize>)> {
    let (mut out, mut todo) = (vec![], vec![(0..a.len(), 0..b.len())]);
    while let Some((mut x, mut y)) = todo.pop() {
        while !x.is_empty() && !y.is_empty() && a[x.start] == b[y.start] { x.start += 1; y.start += 1; }
        while !x.is_empty() && !y.is_empty() && a[x.end - 1] == b[y.end - 1] { x.end -= 1; y.end -= 1; }
        if x.is_empty() && y.is_empty() { continue; }
        // id -> (times in a, times in b, where in a, where in b)
        let mut seen: HashMap<u32, (u32, u32, usize, usize)> = HashMap::new();
        for i in x.clone() { let e = seen.entry(a[i]).or_default(); e.0 += 1; e.2 = i; }
        for i in y.clone() { if let Some(e) = seen.get_mut(&b[i]) { e.1 += 1; e.3 = i; } }
        let mut once: Vec<(usize, usize)> = seen.values().filter(|e| e.0 == 1 && e.1 == 1).map(|e| (e.2, e.3)).collect();
        once.sort_unstable();
        // The longest run of them that is in order in both.
        let (mut tails, mut prev): (Vec<usize>, Vec<usize>) = (vec![], vec![usize::MAX; once.len()]);
        for (i, p) in once.iter().enumerate() {
            let k = tails.partition_point(|&t| once[t].1 < p.1);
            if k > 0 { prev[i] = tails[k - 1]; }
            if k == tails.len() { tails.push(i); } else { tails[k] = i; }
        }
        let (mut keep, mut at) = (vec![], tails.last().copied());
        while let Some(i) = at { keep.push(once[i]); at = Some(prev[i]).filter(|&p| p != usize::MAX); }
        if keep.is_empty() {
            // Only lines that occur several times: the longest common run of them, if the table for it isn't too big.
            let (n, m) = (x.len(), y.len());
            if n * m == 0 || n * m > 1 << 20 { out.push((x, y)); continue; }
            let mut len = vec![0u32; (n + 1) * (m + 1)];
            let at = |i: usize, k: usize| i * (m + 1) + k;
            for i in (0..n).rev() { for k in (0..m).rev() { len[at(i, k)] = if a[x.start + i] == b[y.start + k] { len[at(i + 1, k + 1)] + 1 } else { len[at(i + 1, k)].max(len[at(i, k + 1)]) }; } }
            let (mut i, mut k, mut from) = (0, 0, (0, 0));
            loop {
                let same = i < n && k < m && a[x.start + i] == b[y.start + k];
                if (same || (i == n && k == m)) && from != (i, k) { out.push((x.start + from.0..x.start + i, y.start + from.1..y.start + k)); }
                if i == n && k == m { break; }
                if same { (i, k) = (i + 1, k + 1); from = (i, k); } else if k == m || (i < n && len[at(i + 1, k)] >= len[at(i, k + 1)]) { i += 1; } else { k += 1; }
            }
            continue;
        }
        let (mut i, mut k) = (x.start, y.start);
        for &(p, q) in keep.iter().rev() { todo.push((i..p, k..q)); (i, k) = (p + 1, q + 1); }
        todo.push((i..x.end, k..y.end));
    }
    out.sort_by_key(|h| (h.0.start, h.1.start));
    out
}

/// What Ctrl+F looks for, within a line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query { exact: String, lower: Vec<char>, case: bool }
impl Query {
    pub fn new(s: &str, case: bool) -> Query { Query { exact: s.to_string(), lower: s.chars().flat_map(char::to_lowercase).collect(), case } }
    /// The first hit in `s` that starts at `from` or later.
    fn find(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        if self.exact.is_empty() || from >= s.len() { return None; }
        if self.case { return s[from..].find(&self.exact).map(|i| (from + i, from + i + self.exact.len())); }
        let at = |i: usize| -> Option<usize> {
            let mut want = self.lower.iter();
            for (o, c) in s[i..].char_indices() {
                if want.as_slice().is_empty() { return Some(i + o); }
                if !c.to_lowercase().all(|l| want.next() == Some(&l)) { return None; }
            }
            want.as_slice().is_empty().then_some(s.len())
        };
        let first = self.lower[0];
        if first.is_ascii() {
            let (b, lo, up, mut i) = (s.as_bytes(), first as u8, first.to_ascii_uppercase() as u8, from);
            while let Some(o) = b[i..].iter().position(|&x| x == lo || x == up) { i += o; if let Some(e) = at(i) { return Some((i, e)); } i += 1; }
            return None;
        }
        s[from..].char_indices().find_map(|(o, _)| at(from + o).map(|e| (from + o, e)))
    }
}

// ---------- the colours
/// What a piece of code is, in VS Code's Dark+ colours (those the design has: `in-app-2.html`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tok { Text, Word, Flow, Type, Call, Name, Num, Note, Str, Esc, Regex }
impl Tok {
    fn color(self) -> Color32 {
        let c = |x: u32| Color32::from_rgb((x >> 16) as u8, (x >> 8) as u8, x as u8);
        c(match self { Tok::Text => 0xd5d8e0, Tok::Word => 0x569cd6, Tok::Flow => 0xc586c0, Tok::Type => 0x4ec9b0, Tok::Call => 0xdcdcaa, Tok::Name => 0x9cdcfe, Tok::Num => 0xb5cea8, Tok::Note => 0x6a9955, Tok::Str => 0xce9178, Tok::Esc => 0xd7ba7d, Tok::Regex => 0xd16969 })
    }
}

/// What a line begins inside of: `host` only in HTML and Markdown, `kind` 0 = code, 1 = block comment (`n` deep), 2 = the `n`-th of `multi`, 3 = a Rust raw string with `n` #, 4 / 5 = a Lua string / comment in brackets with `n` =.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct St { host: u8, kind: u8, n: u8, /** What PHP interrupted: host, kind, n. */ back: (u8, u8, u8) }

#[derive(Clone, Copy, PartialEq)]
enum How { C, Lua, Php, Rust, Js, Py, Sh, Css, Json, Yaml, Toml, Html, Md }
struct Rules {
    /// File endings, or whole names.
    of: &'static str, how: How,
    line: &'static [&'static str], block: Option<(&'static str, &'static str)>, nest: bool,
    /// Strings that end with their line, and those that don't (open, close, `\` escapes).
    quotes: &'static str, multi: &'static [(&'static str, &'static str, bool)],
    word: &'static str, flow: &'static str, ty: &'static str,
}
struct Lang { r: &'static Rules, words: HashMap<&'static str, Tok> }

const CC: Option<(&str, &str)> = Some(("/*", "*/"));
static RULES: [Rules; 20] = [
    Rules { of: "rs", how: How::Rust, line: &["//"], block: CC, nest: true, quotes: "", multi: &[("\"", "\"", true)], word: "as async const crate dyn enum extern false fn impl let mod move mut pub ref self Self static struct super trait true type union unsafe where macro_rules", flow: "await break continue else for if in loop match return use while yield", ty: "bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize" },
    Rules { of: "js jsx mjs cjs ts tsx mts cts", how: How::Js, line: &["//"], block: CC, nest: false, quotes: "'\"", multi: &[("`", "`", true)], word: "abstract as async class const constructor debugger declare delete enum extends false function get implements in infer instanceof interface is keyof let namespace new null of override private protected public readonly satisfies set static super this true type typeof undefined var void", flow: "await break case catch continue default do else export finally for from if import return switch throw try while with yield", ty: "any bigint boolean never number object string symbol unknown" },
    Rules { of: "py pyw pyi", how: How::Py, line: &["#"], block: None, nest: false, quotes: "'\"", multi: &[("\"\"\"", "\"\"\"", true), ("'''", "'''", true)], word: "and class def False global in is lambda None nonlocal not or self True cls", flow: "as assert async await break case continue del elif else except finally for from if import match pass raise return try while with yield", ty: "bool bytes dict float frozenset int list object set str tuple type" },
    Rules { of: "c h cc cpp cxx hh hpp hxx ino glsl hlsl wgsl vert frag comp metal shader m mm", how: How::C, line: &["//"], block: CC, nest: false, quotes: "'\"", multi: &[], word: "alignas alignof class const constexpr const_cast delete dynamic_cast enum explicit export extern false final fn friend inline let mutable namespace new noexcept nullptr NULL operator override private protected public register reinterpret_cast sizeof static static_assert static_cast struct template this thread_local true typedef typename union uniform using varying virtual volatile in out inout layout", flow: "break case catch continue default discard do else for goto if return switch throw try while co_await co_return co_yield", ty: "auto bool char double float int long short signed unsigned void size_t int8_t int16_t int32_t int64_t uint8_t uint16_t uint32_t uint64_t vec2 vec3 vec4 mat3 mat4 half fixed float2 float3 float4 float4x4 f32 i32 u32" },
    Rules { of: "cs", how: How::C, line: &["//"], block: CC, nest: false, quotes: "'\"", multi: &[("\"\"\"", "\"\"\"", false)], word: "abstract as async base class const delegate enum event explicit extern false fixed get implicit init interface internal is lock namespace new null operator out override params partial private protected public readonly record ref required sealed set sizeof stackalloc static struct this true typeof unchecked unsafe using virtual volatile where", flow: "await break case catch continue default do else finally for foreach goto if in return switch throw try when while yield", ty: "bool byte char decimal double dynamic float int long nint object sbyte short string uint ulong ushort var void" },
    Rules { of: "java kt kts swift dart scala groovy gradle", how: How::C, line: &["//"], block: CC, nest: false, quotes: "'\"", multi: &[("\"\"\"", "\"\"\"", true)], word: "abstract actor as class companion const data enum extends extension false final fun func get guard implements in init inner instanceof interface internal is lateinit let native new nil null object open operator override package private protected protocol public record sealed self set static struct super suspend synchronized this trait transient true typealias val var volatile where", flow: "await async break case catch continue default defer do else finally for if import repeat return switch throw throws try when while yield", ty: "boolean byte char double float int long short void" },
    Rules { of: "go", how: How::C, line: &["//"], block: CC, nest: false, quotes: "'\"", multi: &[("`", "`", false)], word: "chan const false func interface iota map nil package struct true type var", flow: "break case continue default defer else fallthrough for go goto if import range return select switch", ty: "any bool byte complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr" },
    Rules { of: "php", how: How::Php, line: &["//", "#"], block: CC, nest: false, quotes: "", multi: &[("'", "'", true), ("\"", "\"", true)], word: "abstract array as class clone const echo enum extends false final fn function global implements instanceof interface namespace new null private protected public readonly self static this trait true use var", flow: "break case catch continue default do else elseif endforeach endif finally for foreach if include include_once match require require_once return switch throw try while yield", ty: "bool float int iterable mixed object string void" },
    Rules { of: "lua luau", how: How::Lua, line: &["--"], block: None, nest: false, quotes: "'\"", multi: &[("`", "`", true)], word: "and export false function local nil not or self true type typeof", flow: "break continue do else elseif end for goto if in repeat return then until while", ty: "any boolean never number string thread unknown" },
    Rules { of: "sh bash zsh fish dockerfile makefile mk .bashrc .gitignore .gitattributes .dockerignore", how: How::Sh, line: &["#"], block: None, nest: false, quotes: "'\"", multi: &[], word: "alias cd declare echo eval exec export false function local printf read readonly set shift source test trap true unset ADD ARG CMD COPY ENTRYPOINT ENV EXPOSE FROM RUN USER VOLUME WORKDIR", flow: "break case continue do done elif else esac exit fi for if in return select then until while", ty: "" },
    Rules { of: "ps1 psm1 psd1", how: How::Sh, line: &["#"], block: Some(("<#", "#>")), nest: false, quotes: "'\"", multi: &[("@'", "'@", false), ("@\"", "\"@", false)], word: "function param filter class enum using", flow: "begin break catch continue do else elseif end exit finally for foreach if in process return switch throw trap try until while", ty: "" },
    Rules { of: "sql", how: How::C, line: &["--"], block: CC, nest: false, quotes: "", multi: &[("'", "'", false)], word: "add all alter and as asc begin between by case check column commit constraint create cross default delete desc distinct drop else end exists foreign from full group having if in index inner insert into is join key left like limit not null offset on or order outer primary references replace returning right rollback select set table then transaction trigger union unique update using values view when where with ADD ALL ALTER AND AS ASC BEGIN BETWEEN BY CASE CHECK COLUMN COMMIT CONSTRAINT CREATE CROSS DEFAULT DELETE DESC DISTINCT DROP ELSE END EXISTS FOREIGN FROM FULL GROUP HAVING IF IN INDEX INNER INSERT INTO IS JOIN KEY LEFT LIKE LIMIT NOT NULL OFFSET ON OR ORDER OUTER PRIMARY REFERENCES REPLACE RETURNING RIGHT ROLLBACK SELECT SET TABLE THEN TRANSACTION TRIGGER UNION UNIQUE UPDATE USING VALUES VIEW WHEN WHERE WITH", flow: "", ty: "bigint blob boolean date integer int numeric real text timestamp varchar BIGINT BLOB BOOLEAN DATE INTEGER INT NUMERIC REAL TEXT TIMESTAMP VARCHAR" },
    Rules { of: "css", how: How::Css, line: &[], block: CC, nest: false, quotes: "'\"", multi: &[], word: "", flow: "", ty: "" },
    Rules { of: "scss less", how: How::Css, line: &["//"], block: CC, nest: false, quotes: "'\"", multi: &[], word: "", flow: "", ty: "" },
    Rules { of: "json jsonc json5 jsonl webmanifest", how: How::Json, line: &["//"], block: CC, nest: false, quotes: "\"", multi: &[], word: "true false null", flow: "", ty: "" },
    Rules { of: "yaml yml", how: How::Yaml, line: &["#"], block: None, nest: false, quotes: "'\"", multi: &[], word: "true false null yes no on off", flow: "", ty: "" },
    Rules { of: "toml lock", how: How::Toml, line: &["#"], block: None, nest: false, quotes: "'\"", multi: &[("\"\"\"", "\"\"\"", true), ("'''", "'''", false)], word: "true false", flow: "", ty: "" },
    Rules { of: "ini cfg conf properties env .env .editorconfig", how: How::Toml, line: &["#", ";"], block: None, nest: false, quotes: "\"", multi: &[], word: "true false", flow: "", ty: "" },
    Rules { of: "html htm xhtml xml svg vue svelte xaml csproj props plist", how: How::Html, line: &[], block: None, nest: false, quotes: "", multi: &[], word: "", flow: "", ty: "" },
    Rules { of: "md markdown mdx", how: How::Md, line: &[], block: None, nest: false, quotes: "", multi: &[], word: "", flow: "", ty: "" },
];
static LANGS: LazyLock<Vec<Lang>> = LazyLock::new(|| RULES.iter().map(|r| Lang { r, words: [(r.ty, Tok::Type), (r.word, Tok::Word), (r.flow, Tok::Flow)].iter().flat_map(|(l, t)| l.split_whitespace().map(|w| (w, *t))).collect() }).collect());

/// The colours for a file, by its name; None = plain text.
fn lang_of(path: &str) -> Option<&'static Lang> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    let end = name.rsplit_once('.').map_or("", |(_, e)| e);
    let has = |k: &str| (!k.is_empty()).then(|| LANGS.iter().find(|l| l.r.of.split(' ').any(|o| o == k))).flatten();
    has(&name).or_else(|| has(end))
}
/// Longer lines stay one colour, as in VS Code.
const LEX_MAX: usize = 20_000;

/// The pieces of a line: where each ends, and what it is.
type Toks = Vec<(usize, Tok)>;
fn push(out: &mut Toks, end: usize, t: Tok) {
    match out.last_mut() { Some(l) if l.0 >= end => {} Some(l) if l.1 == t => l.0 = end, _ => out.push((end, t)) }
}

/// One line's colours into `out`; gives back the state the next line begins with.
fn lex(lang: &Lang, t: &str, st: St, out: &mut Toks) -> St {
    out.clear();
    if t.len() > LEX_MAX { return st; }
    match lang.r.how {
        How::Html | How::Php => html(t, st, out),
        How::Md => markdown(t, st, out),
        _ => { let (kind, n) = code(lang, t, 0, (st.kind, st.n), out); St { kind, n, ..St::default() } }
    }
}
fn at(b: &[u8], i: usize, s: &str) -> bool { !s.is_empty() && b[i.min(b.len())..].starts_with(s.as_bytes()) }
fn ident(c: u8) -> bool { c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80 }

/// The state `code` gives back when it stopped at a `?>` (a string or a comment in `/* */` holds none): what it pushed ends there.
const PHP_END: u8 = 255;
/// Where the next `<?php` or `<?=` in `from..to` is, and behind it.
fn php_at(t: &str, from: usize, to: usize) -> Option<(usize, usize)> {
    let b = t.as_bytes();
    t[from..to].match_indices("<?").map(|(i, _)| from + i).find_map(|i| if at(b, i + 2, "=") { Some((i, i + 3)) } else { b.get(i + 2..i + 5).filter(|x| x.eq_ignore_ascii_case(b"php")).map(|_| (i, i + 5)) })
}
/// Code from the start of `t`; what it pushes is moved by `base`.
fn code(lang: &Lang, t: &str, base: usize, st: (u8, u8), out: &mut Toks) -> (u8, u8) {
    let (r, b, n) = (lang.r, t.as_bytes(), t.len());
    let mut put = |end: usize, tok: Tok| push(out, base + end, tok);
    // From inside a string to behind its end: (where, closed).
    let string = |mut i: usize, close: &str, esc: bool, put: &mut dyn FnMut(usize, Tok)| -> (usize, bool) {
        while i < n {
            if at(b, i, close) { i += close.len(); put(i, Tok::Str); return (i, true); }
            if esc && b[i] == b'\\' && i + 1 < n { put(i, Tok::Str); i += 1 + t[i + 1..].chars().next().map_or(1, char::len_utf8); put(i, Tok::Esc); } else { i += 1; }
        }
        put(n, Tok::Str);
        (n, false)
    };
    let block = |mut i: usize, mut deep: u8, put: &mut dyn FnMut(usize, Tok)| -> (usize, u8) {
        let (open, close) = r.block.unwrap_or(("", ""));
        while i < n && deep > 0 { if at(b, i, close) { deep -= 1; i += close.len(); } else if r.nest && at(b, i, open) { deep = deep.saturating_add(1); i += open.len(); } else { i += 1; } }
        put(i, Tok::Note);
        (i, deep)
    };
    // Lua's [==[ ... ]==].
    let long = |i: usize, k: u8, put: &mut dyn FnMut(usize, Tok), tok: Tok| -> Option<usize> { let c = format!("]{}]", "=".repeat(k as usize)); let e = t[i..].find(&c).map(|e| i + e + c.len()); put(e.unwrap_or(n), tok); e };
    let raw_end = |k: u8| format!("\"{}", "#".repeat(k as usize));
    let mut i = 0;
    match st.0 {
        1 => { let (e, deep) = block(0, st.1, &mut put); if deep > 0 { return (1, deep); } i = e; }
        2 => if let Some(m) = r.multi.get(st.1 as usize) { let (e, done) = string(0, m.1, m.2, &mut put); if !done { return st; } i = e; },
        3 => { let (e, done) = string(0, &raw_end(st.1), false, &mut put); if !done { return st; } i = e; }
        4 | 5 => match long(0, st.1, &mut put, if st.0 == 4 { Tok::Str } else { Tok::Note }) { Some(e) => i = e, None => return st },
        _ => {}
    }
    // A key at the line's start: YAML up to its `:`, TOML and INI up to the `=`, a TOML table whole.
    if i == 0 && matches!(r.how, How::Yaml | How::Toml) {
        let ws = n - t.trim_start_matches([' ', '-', '\t']).len();
        let rest = &t[ws..];
        let end = if r.how == How::Toml { if rest.starts_with('[') && !rest.contains('=') && !rest.contains(',') { rest.rfind(']').map(|e| (e + 1, Tok::Type)) } else { rest.find('=').map(|e| (e, Tok::Name)) } } else { rest.find(": ").or_else(|| rest.ends_with(':').then(|| rest.len() - 1)).map(|e| (e, Tok::Word)) };
        if let Some((e, tok)) = end.filter(|&(e, _)| !rest[..e].contains(['#', '"', '\''])) { put(ws, Tok::Text); put(ws + e, tok); i = ws + e; }
    }
    // CSS: names before a `:` are properties, but only between { and }.
    let css = r.how == How::Css;
    let selector = css && (t.trim_end().ends_with('{') || t.trim_end().ends_with(','));
    let (mut inside, mut value) = (!selector, false);
    let (mut last, mut last_word) = (0u8, "");
    while i < n {
        let c = b[i];
        if c == b' ' || c == b'\t' { i += 1; put(i, Tok::Text); continue; }
        let spaced = i == 0 || b[i - 1] == b' ' || b[i - 1] == b'\t';
        if let Some((open, _)) = r.block.filter(|o| at(b, i, o.0)) { let (e, deep) = block(i + open.len(), 1, &mut put); if deep > 0 { return (1, deep); } i = e; continue; }
        if r.how == How::Lua && (c == b'[' || at(b, i, "--[")) {
            let (note, from) = (c == b'-', i + if c == b'-' { 3 } else { 1 });
            let k = b[from..].iter().take_while(|c| **c == b'=').count();
            if k < 200 && b.get(from + k) == Some(&b'[') { match long(from + k + 1, k as u8, &mut put, if note { Tok::Note } else { Tok::Str }) { Some(e) => { i = e; last = b'"'; continue; } None => return (if note { 5 } else { 4 }, k as u8) } }
        }
        if r.how == How::Php && at(b, i, "?>") { return (PHP_END, 0); }
        if r.line.iter().any(|l| at(b, i, l)) && (spaced || !matches!(r.how, How::Sh | How::Yaml)) { i = t[i..].find("?>").filter(|_| r.how == How::Php).map_or(n, |e| i + e); put(i, Tok::Note); continue; }
        if r.how == How::Rust && (c == b'r' || at(b, i, "br")) && (i == 0 || !ident(b[i - 1])) {
            let from = i + if c == b'r' { 1 } else { 2 };
            let k = b[from..].iter().take_while(|c| **c == b'#').count();
            if k < 200 && b.get(from + k) == Some(&b'"') { let (e, done) = string(from + k + 1, &raw_end(k as u8), false, &mut put); if !done { return (3, k as u8); } i = e; last = b'"'; continue; }
        }
        if let Some((k, m)) = r.multi.iter().enumerate().find(|(_, m)| at(b, i, m.0)) { let (e, done) = string(i + m.0.len(), m.1, m.2, &mut put); if !done { return (2, k as u8); } i = e; last = b'"'; continue; }
        if r.quotes.as_bytes().contains(&c) && !(matches!(r.how, How::Yaml | How::Sh) && i > 0 && ident(b[i - 1])) {
            let q = if c == b'"' { "\"" } else { "'" };
            // A key in JSON: the string before a `:`.
            if r.how == How::Json { let mut e = i + 1; while e < n && b[e] != b'"' { e += if b[e] == b'\\' { 2 } else { 1 }; } if t.get(e + 1..).is_some_and(|x| x.trim_start().starts_with(':')) { put(e + 1, Tok::Name); i = e + 1; last = c; continue; } }
            i = string(i + 1, q, !matches!(r.how, How::Yaml | How::Toml) || c == b'"', &mut put).0; last = c; continue;
        }
        if r.how == How::Rust && c == b'\'' {
            // 'a' is a letter, 'a a lifetime.
            let mut it = t[i + 1..].chars();
            let (x, y) = (it.next(), it.next());
            if x == Some('\\') || y == Some('\'') { i = string(i + 1, "'", true, &mut put).0; } else { i += 1; while i < n && ident(b[i]) { i += 1; } put(i, Tok::Word); }
            last = c; continue;
        }
        if r.how == How::Js && c == b'/' && (last == 0 || b"(,=:[!&|?{};+".contains(&last) || matches!(last_word, "return" | "case" | "typeof")) {
            let (mut e, mut set) = (i + 1, false);
            while e < n && (b[e] != b'/' || set) { match b[e] { b'\\' => e += 1, b'[' => set = true, b']' => set = false, _ => {} } e += 1; }
            if e < n { e += 1; while e < n && b[e].is_ascii_alphabetic() { e += 1; } put(e, Tok::Regex); i = e; last = b'/'; last_word = ""; continue; }
        }
        if css && (c == b'#' || c == b'.') && i + 1 < n && (ident(b[i + 1]) || b[i + 1] == b'-') && !(value && c == b'.') {
            i += 1; while i < n && (ident(b[i]) || b[i] == b'-') { i += 1; }
            put(i, if value { Tok::Str } else { Tok::Esc }); last = b'a'; continue;
        }
        if c.is_ascii_digit() {
            while i < n && (ident(b[i]) || (b[i] == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) || (css && b[i] == b'%')) { i += 1; }
            put(i, Tok::Num); last = b'0'; last_word = ""; continue;
        }
        if ident(c) || ((c == b'@' || (c == b'#' && last == 0 && r.how == How::C)) && b.get(i + 1).is_some_and(|&x| ident(x))) || (css && c == b'-') {
            let s = i;
            i += 1; while i < n && (ident(b[i]) || (css && b[i] == b'-')) { i += 1; }
            let (w, next) = (&t[s..i], b.get(i).copied().unwrap_or(0));
            let after = || t[i..].trim_start().bytes().next().unwrap_or(0);
            let tok = if css {
                if c == b'@' { Tok::Flow } else if next == b'(' { Tok::Call } else if value { Tok::Str } else if inside && after() == b':' { Tok::Name } else { Tok::Esc }
            } else if c == b'#' { Tok::Flow } else if c == b'@' { Tok::Call }
            else if last == b'.' && next == b'(' { Tok::Call }
            else if let Some(k) = lang.words.get(w).filter(|_| last != b'.') { *k }
            else if matches!(last_word, "fn" | "def" | "func" | "function" | "fun") { Tok::Call }
            else if r.how == How::Py && (next == b'"' || next == b'\'') { Tok::Word }
            else if next == b'(' || (r.how == How::Rust && next == b'!' && b.get(i + 1).is_some_and(|x| b"([{ ".contains(x))) { Tok::Call }
            else if c.is_ascii_uppercase() && w.bytes().any(|x| x.is_ascii_lowercase()) && r.how != How::Sh { Tok::Type }
            else if r.how == How::Yaml { Tok::Str }
            else if r.how == How::Sh && c != b'$' { Tok::Text }
            else { Tok::Name };
            put(i, tok);
            (last, last_word) = (b'a', w);
            continue;
        }
        if css { match c { b'{' => (inside, value) = (true, false), b'}' | b';' => value = false, b':' if inside => value = true, _ => {} } }
        i += 1; put(i, Tok::Text);
        last = c; if c != b'<' { last_word = ""; }
    }
    (0, 0)
}

/// `host`: 0 text, 1 in a tag, 2 / 3 in the tag that opens a script / style, 4 / 5 in its body, 6 in a comment, 7 in PHP, 8 in CDATA. In a tag `n` is the quote a value is still open with (1 ", 2 ').
fn html(t: &str, st: St, out: &mut Toks) -> St {
    let (b, n, mut st, mut i) = (t.as_bytes(), t.len(), st, 0);
    let find = |s: &str, from: usize| t[from..].find(s).map(|x| x + from);
    while i < n {
        // PHP goes anywhere but into a comment, and what it interrupted goes on behind it.
        let php = if st.host < 6 { php_at(t, i, n) } else { None };
        let to = php.map_or(n, |p| p.0);
        if let Some((_, behind)) = php.filter(|p| p.0 == i) { push(out, behind, Tok::Word); i = behind; st = St { host: 7, back: (st.host, st.kind, st.n), ..St::default() }; continue; }
        match st.host {
            6 | 8 => { let e = find(if st.host == 6 { "-->" } else { "]]>" }, i); i = e.map_or(n, |e| e + 3); push(out, i, if st.host == 6 { Tok::Note } else { Tok::Text }); if e.is_some() { st = St::default(); } }
            4 | 5 => {
                let close = if st.host == 4 { "</script" } else { "</style" };
                let end = (i..to).find(|&k| b[k] == b'<' && b.len() >= k + close.len() && b[k..k + close.len()].eq_ignore_ascii_case(close.as_bytes()));
                if let Some(l) = lang_of(if st.host == 4 { "a.js" } else { "a.css" }) { (st.kind, st.n) = code(l, &t[i..end.unwrap_or(to)], i, (st.kind, st.n), out); }
                i = end.unwrap_or(to);
                if end.is_some() { st = St { host: 1, ..St::default() }; i += close.len(); push(out, i - close.len() + 2, Tok::Text); push(out, i, Tok::Word); }
            }
            7 => {
                if let Some(l) = lang_of("a.php") { (st.kind, st.n) = code(l, &t[i..], i, (st.kind, st.n), out); }
                if st.kind != PHP_END { break; }
                i = out.last().map_or(i, |l| l.0.max(i)) + 2;
                push(out, i, Tok::Word);
                st = St { host: st.back.0, kind: st.back.1, n: st.back.2, ..St::default() };
            }
            1..=3 if st.n > 0 => { let e = find(if st.n == 1 { "\"" } else { "'" }, i).filter(|&e| e < to); i = e.map_or(to, |e| e + 1); push(out, i, Tok::Str); if e.is_some() { st.n = 0; } }
            0 => {
                let e = find("<", i).unwrap_or(n).min(to);
                push(out, e, Tok::Text); i = e;
                if e == to { continue; }
                if at(b, e, "<!--") { st.host = 6; continue; }
                if at(b, e, "<![CDATA[") { i += 9; push(out, i, Tok::Text); st.host = 8; continue; }
                let from = e + 1 + usize::from(at(b, e + 1, "/"));
                let name = b[from.min(n)..].iter().take_while(|c| c.is_ascii_alphanumeric() || b"-:!_.".contains(c)).count();
                push(out, from, Tok::Text); i = from;
                if name == 0 { continue; }
                i += name; push(out, i, Tok::Word);
                st.host = match t[e + 1..i].to_ascii_lowercase().as_str() { "script" => 2, "style" => 3, _ => 1 };
            }
            _ => match b[i] {
                b'>' => { let own = i > 0 && b[i - 1] == b'/'; i += 1; push(out, i, Tok::Text); st = St { host: if own || st.host == 1 { 0 } else { st.host + 2 }, ..St::default() }; }
                q @ (b'"' | b'\'') => { i += 1; push(out, i, Tok::Str); st.n = if q == b'"' { 1 } else { 2 }; }
                c if ident(c) || c == b'-' || c == b'@' || c == b':' => { while i < n && (ident(b[i]) || b"-:@.".contains(&b[i])) { i += 1; } push(out, i, Tok::Name); }
                _ => { i += 1; push(out, i, Tok::Text); }
            }
        }
    }
    st
}

/// `kind` 2 = inside a block between fences; `n` is how long the fence is, + 128 for one of `~`.
fn markdown(t: &str, st: St, out: &mut Toks) -> St {
    let (n, s) = (t.len(), t.trim_start());
    let c = if s.starts_with('~') { '~' } else { '`' };
    let rest = s.trim_start_matches(c);
    let (long, tilde) = ((s.len() - rest.len()).min(127) as u8, if c == '~' { 128 } else { 0 });
    if st.kind == 2 { push(out, n, Tok::Str); return if rest.trim().is_empty() && st.n & 128 == tilde && long >= st.n & 127 { St::default() } else { st }; }
    if long >= 3 && (c == '~' || !rest.contains('`')) { push(out, n, Tok::Str); return St { kind: 2, n: long | tilde, ..St::default() }; }
    if s.starts_with('#') { push(out, n, Tok::Word); return st; }
    if s.starts_with('>') { push(out, n, Tok::Note); return st; }
    let mut i = 0;
    if s.starts_with("- ") || s.starts_with("* ") || s.starts_with("+ ") { i = n - s.len() + 1; push(out, i, Tok::Word); }
    while i < n {
        let Some(a) = t[i..].find('`').map(|x| x + i) else { break };
        let Some(e) = t[a + 1..].find('`').map(|x| x + a + 2) else { break };
        push(out, a, Tok::Text); push(out, e, Tok::Str); i = e;
    }
    push(out, n, Tok::Text);
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::files::Enc;

    fn disk(raw: &str) -> Arc<Disk> { Arc::new(Disk { hash: raw.len() as u64, raw: raw.into(), enc: Enc::Utf8 }) }
    fn text(raw: &str) -> Text { Text::new("a.rs", disk(raw)) }
    fn p(line: usize, byte: usize) -> Pos { Pos { line, byte } }
    fn put(t: &mut Text, line: usize, byte: usize) { t.select(p(line, byte), p(line, byte)); }

    #[test]
    fn untouched_lines_keep_their_ends() {
        for raw in ["", "\n", "\r\n", "a", "a\r\nb\nc\r\n", "a\rb\r", "\r\r\n\n\r", "é\r\n\u{1f600}\n"] { let t = text(raw); assert_eq!(t.raw(), raw); assert!(!t.dirty()); }
        let mut t = text("one\r\ntwo\nthree\r\nfour");
        put(&mut t, 1, 3); t.type_text("!"); t.newline(); t.type_text("x");
        assert_eq!(t.raw(), "one\r\ntwo!\r\nx\nthree\r\nfour", "the new line takes the usual end, the others keep theirs");
        t.select(p(0, 1), p(3, 2));
        assert_eq!(t.selected(), "ne\ntwo!\nx\nth", "copied with \\n");
        t.paste("1\n2\r\n3", false);
        assert_eq!(t.raw(), "o1\r\n2\r\n3ree\r\nfour");
        while t.undo() {}
        assert_eq!(t.raw(), "one\r\ntwo\nthree\r\nfour"); assert!(!t.dirty());
        while t.redo() {}
        assert_eq!(t.raw(), "o1\r\n2\r\n3ree\r\nfour");
    }

    #[test]
    fn typing_is_undone_word_by_word() {
        let mut t = text("");
        for c in "let it be".chars() { t.type_text(&c.to_string()); }
        t.backspace(false); t.backspace(false);
        assert_eq!(t.raw(), "let it ");
        let mut seen = vec![]; while t.undo() { seen.push(t.raw()); }
        assert_eq!(seen, ["let it be", "let it", "let", ""]);
        t.redo(); t.type_text("x"); assert!(!t.redo(), "typing ends the redo"); assert_eq!(t.raw(), "letx");
        // Moving away and back starts a new step.
        t.go(Go::Left, false); t.go(Go::Right, false); t.type_text("y"); t.undo(); assert_eq!(t.raw(), "letx");
    }

    #[test]
    fn dirty_means_different_from_the_saved_text() {
        let mut t = text("ab");
        t.type_text("x"); assert!(t.dirty());
        t.backspace(false); assert!(!t.dirty(), "typed back is clean");
        t.type_text("x"); let sent = disk(&t.raw()); t.seal(); t.type_text("y"); t.saved(sent);
        assert!(t.dirty(), "typed on while it was saved"); t.undo(); assert!(!t.dirty());
        t.undo(); assert!(t.dirty(), "back before the save");
    }

    #[test]
    fn indent_and_delete() {
        let mut t = text("fn a() {\n    b\n\n    c\n}\n");
        put(&mut t, 1, 5); t.newline(); assert_eq!(t.line(2), "    "); t.backspace(false); assert_eq!(t.line(2), "", "a whole step back"); t.undo(); t.undo();
        t.type_text("x"); t.tab(); assert_eq!(t.line(1), "    bx  ", "to the next stop"); t.undo(); t.undo();
        t.select(p(1, 2), p(4, 0)); t.tab();
        assert_eq!(t.raw(), "fn a() {\n        b\n\n        c\n}\n"); assert_eq!(t.sel, Sel { anchor: p(1, 6), head: p(4, 0) });
        t.untab(); t.untab(); t.untab(); assert_eq!(t.raw(), "fn a() {\nb\n\nc\n}\n");
        put(&mut t, 0, 0); t.delete(true); assert_eq!(t.line(0), " a() {"); t.go(Go::End, false); t.delete(false); assert_eq!(t.line(0), " a() {b");
        t.cut(); assert_eq!(t.line(0), "", "nothing selected: the line goes"); t.select_all(); t.type_text("é\u{301}🙂"); t.backspace(false); t.backspace(false); assert_eq!(t.raw(), "", "an accent goes with its letter");
        assert_eq!(text("if a {\n  b\n    c\n}\n").unit, "  "); assert_eq!(text("a\n\tb\n\tc\n").unit, "\t");
    }

    #[test]
    fn the_cursor_goes_by_letters_words_and_cells() {
        let mut t = text("ab cd_e(x)\n\t日本\nlong line here\n");
        for (go, at) in [(Go::WordRight, 2), (Go::WordRight, 7), (Go::WordRight, 8), (Go::WordLeft, 7), (Go::WordLeft, 3), (Go::End, 10), (Go::Home, 0)] { t.go(go, false); assert_eq!(t.sel.head, p(0, at), "{go:?}"); }
        put(&mut t, 0, 6); t.go(Go::Down(1), false); assert_eq!(t.sel.head, p(1, 4), "past the first wide letter"); t.go(Go::Down(1), true); assert_eq!(t.sel, Sel { anchor: p(1, 4), head: p(2, 6) });
        t.go(Go::Left, false); assert_eq!(t.sel, Sel::at(p(1, 4)), "Left goes to the selection's start");
        assert_eq!(t.word_at(p(0, 4)), (p(0, 3), p(0, 7))); assert_eq!(t.word_at(p(2, 14)), (p(2, 10), p(2, 14)));
        let l = Line::new(format!("{}\tx", "é".repeat(3000)), Eol::None);
        assert!(!l.marks.is_empty()); assert_eq!((l.cols, l.col(5000), l.cover(2500), l.before(6001)), (3005, 2500, (5000, 2500), 6000)); assert_eq!(l.byte_near(3003.0), 6001);
    }

    #[test]
    fn a_new_disk_text_is_the_smallest_change() {
        let mut t = text("a\nb\nc\nd\ne\nf\n");
        put(&mut t, 3, 1);
        let s = t.reload("a.rs", disk("new\na\nb\nc\nd\nE\nf\ng\n"));
        assert_eq!((t.sel.head, t.dirty(), t.raw().as_str()), (p(4, 1), false, "new\na\nb\nc\nd\nE\nf\ng\n"), "the cursor stays with its line");
        assert_eq!(s, [Shift { at: 6, old: 0, new: 1 }, Shift { at: 0, old: 0, new: 1 }]);
        t.undo(); assert_eq!(t.raw(), "a\nb\nc\nd\ne\nf\n"); assert!(t.dirty()); assert_eq!(t.sel.head, p(3, 1));
        let mut t = text("x = 1; // é\r\n"); put(&mut t, 0, 9);
        t.reload("a.rs", disk("xy = 1; // è\r\n")); assert_eq!((t.sel.head, t.raw().as_str()), (p(0, 9), "xy = 1; // è\r\n"));
        t.reload("a.rs", disk("xy = 1; // è\n")); assert_eq!(t.raw(), "xy = 1; // è\n", "only the line end");
        t.type_text("mine"); t.reload("a.rs", disk("theirs")); assert_eq!((t.raw().as_str(), t.dirty()), ("theirs", false)); t.undo(); assert!(t.raw().contains("mine"), "what was typed can be had back");
    }

    /// Random edits, reloads, undo and redo: the bytes, the length, the clean flag and the lexer's states must be what a fresh look says.
    #[test]
    fn random_edits_hold_together() {
        let mut seed = 7u64;
        let mut rnd = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n.max(1) as u64) as usize };
        const BITS: [&str; 14] = ["a", "\n", "\r\n", "\r", "/*", "*/", "\"", "é", "  ", "\t", "日", "r#\"", "x\ny", "\n\n"];
        for _ in 0..150 {
            let first: String = (0..rnd(30)).map(|_| BITS[rnd(14)]).collect();
            let mut t = text(&first);
            for _ in 0..40 {
                let pos = |t: &Text, a: usize, b: usize| { let l = a % t.rows(); t.clamp(p(l, b % (t.line(l).len() + 1))) };
                let was = t.raw();
                let (a, b) = (pos(&t, rnd(99), rnd(99)), pos(&t, rnd(99), rnd(99)));
                let many = t.undo.len();
                t.select(a, if rnd(2) == 0 { a } else { b });
                match rnd(9) { 0 => t.type_text(BITS[rnd(14)]), 1 => t.newline(), 2 => t.backspace(rnd(2) == 0), 3 => t.delete(rnd(2) == 0), 4 => t.tab(), 5 => t.untab(), 6 => t.cut(), 7 => t.paste("q\nw", rnd(2) == 0), _ => { let new: String = (0..rnd(20)).map(|_| BITS[rnd(14)]).collect::<String>() + &was[floor(&was, rnd(was.len() + 1))..]; t.reload("a.rs", disk(&new)); assert_eq!(t.raw(), new); assert!(!t.dirty()); } }
                let now = t.raw();
                assert_eq!((t.len, t.dirty()), (now.len(), now != t.base.raw));
                if t.undo.len() == many + 1 { t.undo(); assert_eq!(t.raw(), was); t.redo(); assert_eq!(t.raw(), now); }
                let upto = rnd(t.rows()); t.lex_to(upto, usize::MAX);
                let mut st = St::default();
                for l in &t.lines[..=t.lexed] { assert_eq!(l.st, st, "{now:?}"); st = lex(t.lang.unwrap(), &l.text, st, &mut vec![]); }
            }
            while t.undo() {} assert_eq!(t.raw(), first);
        }
    }

    #[test]
    fn find_goes_round_and_ignores_case() {
        let t = text("Abc abc\nÉcole ABC\n");
        let q = Query::new("aBC", false);
        assert_eq!(t.find(&q, p(0, 1), false), Some((p(0, 4), p(0, 7)))); assert_eq!(t.find(&q, p(1, 8), false), Some((p(0, 0), p(0, 3))));
        assert_eq!(t.find(&q, p(0, 0), true), Some((p(1, 7), p(1, 10)))); assert_eq!(t.find(&q, p(0, 4), true), Some((p(0, 0), p(0, 3))));
        assert_eq!(t.find(&Query::new("abc", true), p(0, 5), false), Some((p(0, 4), p(0, 7)))); assert_eq!(t.find(&Query::new("école", false), p(0, 0), false), Some((p(1, 0), p(1, 6))));
        assert_eq!(t.find(&Query::new("zz", false), p(0, 0), false), None); assert_eq!(t.find(&Query::new("", false), p(0, 0), false), None);
    }

    /// Each piece of `line` with its kind, blanks left out.
    fn toks(path: &str, lines: &str) -> Vec<(String, Tok)> {
        let (mut st, mut out, mut v) = (St::default(), vec![], vec![]);
        for l in lines.split('\n') { st = lex(lang_of(path).unwrap(), l, st, &mut out); assert_eq!(out.last().map_or(0, |t| t.0), l.len(), "{l}"); let mut i = 0; for &(e, t) in &out { v.push((l[i..e].trim().to_string(), t)); i = e; } }
        v.retain(|x| !x.0.is_empty());
        v
    }
    #[test]
    fn colours() {
        use Tok::*;
        let has = |path: &str, lines: &str, want: &[(&str, Tok)]| { let v = toks(path, lines); for w in want { assert!(v.iter().any(|x| x.0 == w.0 && x.1 == w.1), "{w:?} not in {v:?}"); } };
        has("a.rs", "pub fn go<'a>(x: &'a str) -> Vec<u8> { if x == 'y' { \"q\\n\" } } // é", &[("pub", Word), ("fn", Word), ("go", Call), ("'a", Word), ("str", Type), ("Vec", Type), ("if", Flow), ("x", Name), ("'y'", Str), ("\\n", Esc), ("// é", Note)]);
        has("a.rs", "/* a /* b\n*/ c */ let x = r#\"a\"\n\"# ; 0..1_0", &[("*/ c */", Note), ("let", Word), ("r#\"a\"", Str), ("\"#", Str), ("0", Num), ("1_0", Num)]);
        has("a.ts", "const a = `x\ny` + /[/\"]/g; a / b", &[("const", Word), ("`x", Str), ("y`", Str), ("/[/\"]/g", Regex), ("b", Name)]);
        has("a.py", "def f(): return '''\nx''' # c", &[("def", Word), ("f", Call), ("return", Flow), ("x'''", Str), ("# c", Note)]);
        has("a.json", "{ \"k\\\"\": \"v\", \"n\": true }", &[("\"k\\\"\"", Name), ("\"v\"", Str), ("true", Word)]);
        has("a.html", "<a href=\"x\">t</a><script>let x\n</script><!-- c\n-->", &[("a", Word), ("href", Name), ("\"x\"", Str), ("let", Word), ("script", Word), ("<!-- c", Note), ("-->", Note)]);
        has("a.css", ".a:hover { color: red; width: 3px }", &[(".a", Esc), ("color", Name), ("red", Str), ("3px", Num)]);
        has("a.toml", "[dep]\nname = \"x\" # c", &[("[dep]", Type), ("name", Name), ("\"x\"", Str), ("# c", Note)]);
        has("a.md", "# T\n```\nx\n```\na `b`", &[("# T", Word), ("x", Str), ("`b`", Str)]);
        assert!(lang_of("notes.txt").is_none());
    }
    /// What the review of 4f14ad2 found.
    #[test]
    fn colours_over_lines() {
        use Tok::*;
        let last = |path: &str, lines: &str, want: (&str, Tok)| { let v = toks(path, lines); assert!(v.iter().any(|x| x.0 == want.0 && x.1 == want.1), "{want:?} not in {v:?}"); };
        last("a.html", "<div class=\"a\n  b\">\n<script>\nlet x = 1", ("let", Word));
        last("a.php", "<p>Don't panic</p>\n<?php echo $x; ?>\n<b>it's</b><?= $y", ("echo", Word)); last("a.php", "<p>Don't</p>\n<?php\n$x = 'a';", ("'a'", Str));
        last("a.md", "````\n```\n````\n# T", ("# T", Word)); last("a.md", "```cargo test```\n# T", ("# T", Word)); last("a.md", "~~~\n```\n~~~\n# T", ("# T", Word));
        last("a.luau", "--[=[\nthe player's data\n]=] local x", ("the player's data", Note)); last("a.luau", "--[=[\nx\n]=] local x", ("local", Word)); last("a.lua", "x = [==[\n]] a\n]==] y", ("]] a", Str)); last("a.lua", "--[[ a\nb ]] end", ("end", Flow));
    }
    #[test]
    fn the_cursor_stays_when_the_disk_changes_round_it() {
        let mut t = text("a\nb"); put(&mut t, 1, 1);
        t.reload("a.rs", disk("a\nb\nc")); assert_eq!((t.sel, t.raw().as_str()), (Sel::at(p(1, 1)), "a\nb\nc")); t.undo(); assert_eq!(t.raw(), "a\nb");
        let mut t = text("A\n}\n}\n\n\nB\n"); put(&mut t, 2, 1);
        let s = t.reload("a.rs", disk("A1\nA2\n}\n}\n\n\nB1\n")); assert_eq!(t.sel.head, p(3, 1)); assert_eq!(s, [Shift { at: 0, old: 1, new: 2 }]);
    }
    #[test]
    fn word_steps_never_cut_an_emoji() {
        for e in ["👍🏽", "❤\u{fe0f}", "👨\u{200d}👩"] {
            let mut t = text(&format!("ok {e}")); t.go(Go::End, false);
            assert_eq!(t.word_at(p(0, 3)), (p(0, 3), t.last()), "{e}"); t.backspace(true); assert_eq!(t.raw(), "ok ", "{e}");
            let mut t = text(&format!("{e} ok")); t.delete(true); assert_eq!(t.raw(), " ok", "{e}");
        }
    }
    /// What the review of 173d60b found.
    #[test]
    fn php_in_tags_and_strings_and_cdata() {
        use Tok::*;
        let last = |path: &str, lines: &str, want: (&str, Tok)| { let v = toks(path, lines); assert!(v.iter().any(|x| x.0 == want.0 && x.1 == want.1), "{want:?} not in {v:?}"); };
        last("a.php", "<?php\necho '<?xml version=\"1.0\"?>';\nfunction f() { return 1; }", ("function", Word)); last("a.php", "<?php /* ?> */ return 1;", ("return", Flow)); last("a.php", "<?php // x ?><b>", ("b", Word));
        last("a.php", "<a href=\"<?= $u[\"x\"] ?>\">it's</a>\n<b>", ("b", Word)); last("a.php", "<a href=\"<?= $u[\"x\"] ?>\">it's</a>", (">it's</", Text)); last("a.php", "<div <?php if ($a > 3) echo 'x'; ?>>\n<b>", ("echo", Word));
        last("a.php", "<script>let a = <?= $x ?>; let b</script>", ("let", Word)); last("a.php", "<?PHP\nfunction f() {}", ("function", Word));
        last("a.xml", "<d><![CDATA[Don't\n]]></d>\n<e>", ("e", Word));
    }
    #[test]
    fn a_word_after_an_emoji_goes_alone() {
        for e in ["👍🏽", "❤\u{fe0f}"] { let mut t = text(&format!("{e}word")); t.go(Go::End, false); assert_eq!(t.word_at(p(0, e.len() + 1)), (p(0, e.len()), t.last())); t.backspace(true); assert_eq!(t.raw(), e); }
    }
    #[test]
    fn shifts_count_the_lines_there_were() {
        let mut t = text("if a {\n}\nif b {\n}"); assert_eq!(t.reload("a.rs", disk("if a {\n}\nif b {\n} // end")), []); t.undo(); assert_eq!(t.raw(), "if a {\n}\nif b {\n}");
        let mut t = text("a\nb"); assert_eq!(t.reload("a.rs", disk("a\nb\nc")), [Shift { at: 2, old: 0, new: 1 }]);
        let mut t = text("a\nb"); assert_eq!(t.reload("a.rs", disk("a\nb\n")), [Shift { at: 2, old: 0, new: 1 }]); assert_eq!(t.raw(), "a\nb\n");
    }
}
