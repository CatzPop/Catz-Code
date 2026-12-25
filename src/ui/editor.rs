//! The Code tab's editor: a text widget of its own, not egui's `TextEdit`. `Text` is the file being typed in (lines with their own line ends, cursor,
//! undo, find; pure, no egui), `lex` its colours, `Editor` + `show` the widget. Only the rows on screen, and of a long line only the part on screen,
//! are laid out. Letters sit on a grid of cells like a terminal's, so where a column is on screen is arithmetic, not layout.
//! `Text::new` and `Fresh::new` walk the whole file and touch nothing of the UI: for a big one they run on a thread (`code_view::Desk`).
use crate::backend::files::Disk;
use crate::look;
use crate::ui::{PANEL2, TEXT};
use eframe::egui::{self, pos2, vec2, Color32, Event, FontId, Id, ImeEvent, Key, Pos2, Rect, Sense};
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
    fn moved(self, (at, old, new): (Pos, Pos, Pos)) -> Sel { Sel { anchor: moved(self.anchor, at, old, new), head: moved(self.head, at, old, new) } }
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
/// The two have other line ends: that isn't seen by `merge`, which goes by the lines' text.
pub fn other_ends(a: &str, b: &str) -> bool {
    let ends = |s: &str| { let (all, cr) = (s.matches('\n').count(), s.matches("\r\n").count()); (all > cr, cr > 0) };
    a.contains('\n') && b.contains('\n') && ends(a) != ends(b)
}
fn parse(raw: &str) -> Vec<Line> { pieces(raw).into_iter().map(|(t, e)| Line::new(t, e)).collect() }
/// A text as one string, for a thread to work on. `odd` = the lines whose own text ends in a `\r` before a lone `\n`: read back they would end in `\r\n`
/// (see `Piece`). With both, `lines` gives the very same lines.
#[derive(Clone, Debug)]
pub struct Snap { disk: Arc<Disk>, odd: Vec<usize> }
impl Snap {
    pub fn of(disk: Arc<Disk>) -> Snap { Snap { disk, odd: vec![] } }
    pub fn disk(&self) -> &Arc<Disk> { &self.disk }
    fn lines(&self) -> Vec<Line> { let mut v = parse(&self.disk.raw); for &i in &self.odd { v[i].text.push('\r'); v[i].eol = Eol::Lf; v[i].measure(); } v }
    fn is(&self, o: &Snap) -> bool { one(&self.disk, &o.disk) && self.odd == o.odd }
}
/// The same text, told without looking at it.
fn one(a: &Arc<Disk>, b: &Arc<Disk>) -> bool { Arc::ptr_eq(a, b) || (a.raw.is_empty() && b.raw.is_empty()) }
/// Let go of something that takes long to free, on a thread of its own.
fn toss(t: impl Send + 'static) { let _ = std::thread::Builder::new().name("code-free".into()).spawn(move || drop(t)); }
/// More lines, or bytes of undo, than this are freed by `toss`.
const MANY: usize = 20_000;
/// More lines than this that all became others, one for one, are one change: undone line by line they would hold the UI.
const LONG: usize = 1000;
fn bytes(p: &Piece) -> usize { p.iter().map(|(t, e)| t.len() + e.s().len()).sum() }

/// Very many lines become as many others, each in its place and on a few threads: the UI waits for it.
fn write_over(lines: &mut [Line], new: &Piece) {
    fn go(lines: &mut [Line], new: &[(String, Eol)]) { for (l, (t, e)) in lines.iter_mut().zip(new) { l.text.clear(); l.text.push_str(t); l.eol = *e; l.measure(); } }
    let per = lines.len().div_ceil(std::thread::available_parallelism().map_or(1, |n| n.get()).min(8));
    let all = std::thread::scope(|s| lines.chunks_mut(per).zip(new.chunks(per)).map(|(l, n)| std::thread::Builder::new().name("code-lines".into()).spawn_scoped(s, move || go(l, n)).is_ok()).fold(true, |a, b| a && b));
    if !all { go(lines, new); }
}

/// One replaced stretch.
#[derive(Clone, Debug)]
struct Change { at: Pos, old: Piece, new: Piece }
impl Change { fn weight(&self) -> usize { bytes(&self.old) + bytes(&self.new) + 64 } }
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
enum Kind { Type, Back, Del, Other, /** What the call with this key wrote (`Mark`). It isn't the user's to take back: undo stops here. */ Claude(u32) }
/// What one Ctrl+Z takes back.
#[derive(Clone, Debug)]
struct Group { kind: Kind, changes: Vec<Change>, before: Sel, after: Sel }
impl Group {
    fn weight(&self) -> usize { self.changes.iter().map(Change::weight).sum() }
    /// The stretch `from..to` of the text after this step reaches into what the step put there.
    fn meets(&self, mut from: Pos, mut to: Pos) -> bool {
        for c in self.changes.iter().rev() {
            let (now, was) = (end_of(c.at, &c.new), end_of(c.at, &c.old));
            if now <= from { (from, to) = (moved(from, c.at, now, was), moved(to, c.at, now, was)); } else if to > c.at { return true; }
        }
        false
    }
}
/// A call of Claude's in the text: its letters so far are `from..at`, the next ones go in at `at`. `lost` = the user replaced a stretch that reaches over
/// one of its ends: nothing is written there, until that is undone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark { key: u32, from: Pos, at: Pos, lost: bool }
/// Whose change goes past the undo steps: anybody's, the first of the call `key`, more of it, or its end as if it never was.
#[derive(Clone, Copy)]
enum Way { Any, Begin(u32), On(u32), Back(u32) }
/// Undo keeps this many bytes; the oldest go first.
const UNDO_MAX: usize = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go { Left, Right, WordLeft, WordRight, Up(usize), Down(usize), Home, End, Top, Bottom }

/// Lines `at..at + old` became `new` lines: what a disk's new text did to the lines (the scroll follows it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shift { pub at: usize, pub old: usize, pub new: usize }

/// `Text::reload` worked out on a thread: the lines, and what goes into the text it is for (`Text::adopt`), if that is still the one it was made `from`.
pub struct Fresh { from: Snap, to: Arc<Disk>, text: Text, news: News }
impl Fresh {
    /// `lexed` = how far the text's colours are known: the new one's are, too.
    pub fn new(path: &str, from: Snap, to: Arc<Disk>, lexed: usize) -> Fresh {
        let mut text = Text::of(path, from.lines(), from.disk.clone());
        let was = text.rows();
        let news = text.renew(&to);
        if !news.changes.is_empty() { text.habits(path); }
        if lexed > 0 { text.lex_to((lexed + text.rows()).saturating_sub(was), usize::MAX); }
        Fresh { from, to, text, news }
    }
    pub fn fits(&self, from: &Snap, to: &Arc<Disk>) -> bool { self.from.is(from) && one(&self.to, to) }
}
/// What a new text of the disk did: the changes in their order, how they move the cursor (where, the old end, the new one), and the lines.
#[derive(Default)]
struct News { changes: Vec<Change>, moves: Vec<(Pos, Pos, Pos)>, shifts: Vec<Shift> }

#[cfg_attr(test, derive(Clone))]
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
    /// The whole text as it is now, if somebody has it: until the next change.
    same: Option<Snap>,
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
    /// Where Claude is writing, the calls in their order: each stays at its place while the user types. `keys` = how many there were.
    marks: Vec<Mark>, keys: u32,
    /// The change under way is Claude's.
    claude: bool,
}

fn word_class(c: char) -> u8 { if c.is_whitespace() { 0 } else if c.is_alphanumeric() || c == '_' || joins(c) { 1 } else { 2 } }

impl Text {
    pub fn new(path: &str, disk: Arc<Disk>) -> Text {
        let mut t = Text::of(path, parse(&disk.raw), disk.clone());
        t.same = Some(Snap::of(disk));
        t.habits(path);
        t
    }
    fn of(path: &str, lines: Vec<Line>, disk: Arc<Disk>) -> Text { Text { lines, usual: Eol::Lf, unit: String::new(), sel: Sel::default(), goal: None, len: disk.raw.len(), base: disk, same: None, dirty: false, undo: VecDeque::new(), redo: vec![], heavy: 0, sealed: false, version: 0, lang: lang_of(path), lexed: 0, hold: None, marks: vec![], keys: 0, claude: false } }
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
    /// The text as it is now, for a thread. The same one again as long as nothing changes.
    pub fn snap(&mut self) -> Snap {
        if self.same.is_none() {
            let odd = self.lines.iter().enumerate().filter(|(_, l)| l.eol == Eol::Lf && l.text.ends_with('\r')).map(|(i, _)| i).collect();
            self.same = Some(Snap { disk: Arc::new(Disk { hash: 0, raw: self.raw(), enc: self.base.enc }), odd });
        }
        self.same.clone().unwrap()
    }
    pub fn lexed(&self) -> usize { self.lexed }
    /// The text isn't what was last read or saved.
    pub fn dirty(&self) -> bool { self.dirty }
    pub fn rows(&self) -> usize { self.lines.len() }
    pub fn line(&self, i: usize) -> &str { self.lines.get(i).map_or("", |l| &l.text) }
    fn last(&self) -> Pos { let l = self.lines.len() - 1; Pos { line: l, byte: self.lines[l].text.len() } }
    /// The start of a line, or the text's end past the last one.
    fn start(&self, line: usize) -> Pos { if line < self.lines.len() { Pos { line, byte: 0 } } else { self.last() } }
    fn clamp(&self, p: Pos) -> Pos { if p.line >= self.lines.len() { self.last() } else { Pos { line: p.line, byte: floor(&self.lines[p.line].text, p.byte) } } }
    pub fn equals(&self, raw: &str) -> bool {
        if raw.len() != self.len { return false; }
        let (b, mut i) = (raw.as_bytes(), 0);
        self.lines.iter().all(|l| [l.text.as_str(), l.eol.s()].iter().all(|s| { let ok = b.get(i..i + s.len()) == Some(s.as_bytes()); i += s.len(); ok }))
    }
    fn holds(&self, d: &Arc<Disk>) -> bool { self.same.as_ref().is_some_and(|s| Arc::ptr_eq(&s.disk, d)) || self.equals(&d.raw) }
    /// Bytes from `a` to `b`.
    fn size(&self, a: Pos, b: Pos) -> usize {
        if a.line == b.line { return b.byte - a.byte; }
        self.lines[a.line..b.line].iter().map(|l| l.text.len() + l.eol.s().len()).sum::<usize>() - a.byte + b.byte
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

    /// `a..b` becomes `new`.
    fn splice(&mut self, a: Pos, b: Pos, new: Piece) -> Change {
        let old = self.between(a, b);
        self.put(a, b, &new);
        Change { at: a, old, new }
    }
    fn put(&mut self, a: Pos, b: Pos, new: &Piece) {
        self.note(a, b, new);
        if a.line == b.line && new.len() == 1 { let l = &mut self.lines[a.line]; l.text.replace_range(a.byte..b.byte, &new[0].0); l.measure(); return; }
        let (st, tail, eol) = (self.lines[a.line].st, self.lines[b.line].text[b.byte..].to_string(), self.lines[b.line].eol);
        if new.len() > MANY {
            // As many lines as there will be, and then each written over in its place.
            let (head, end) = (self.lines[a.line].text[..a.byte].to_string(), a.line + new.len() - 1);
            if end < b.line { toss(self.lines.drain(end + 1..=b.line).collect::<Vec<_>>()); }
            if end > b.line { self.lines.splice(b.line + 1..b.line + 1, std::iter::repeat_with(|| Line::new(String::new(), Eol::Lf)).take(end - b.line)); }
            write_over(&mut self.lines[a.line..=end], new);
            let l = &mut self.lines[a.line]; l.text.insert_str(0, &head); l.measure();
            let l = &mut self.lines[end]; l.text.push_str(&tail); l.eol = eol; l.measure();
            return;
        }
        let mut mid: Vec<Line> = new.iter().map(|(t, e)| Line::new(t.clone(), *e)).collect();
        mid[0].text.insert_str(0, &self.lines[a.line].text[..a.byte]);
        mid[0].measure(); mid[0].st = st;
        let l = mid.last_mut().unwrap();
        l.text.push_str(&tail); l.eol = eol; l.measure();
        let old: Vec<Line> = self.lines.splice(a.line..=b.line, mid).collect();
        if old.len() > MANY { toss(old); }
    }
    /// Before `a..b` becomes `new`: all that is kept about the text but its lines.
    fn note(&mut self, a: Pos, b: Pos, new: &Piece) {
        self.len = self.len - self.size(a, b) + bytes(new);
        self.version += 1;
        self.same = None;
        let (end, user) = (end_of(a, new), !self.claude);
        for m in &mut self.marks {
            m.lost |= user && a < m.at && b > m.from && !(a >= m.from && b <= m.at);
            (m.from, m.at) = (moved(m.from, a, b, end), moved(m.at, a, b, end));
        }
        // The lexer: what follows keeps the states it had, until they prove wrong or right.
        let shift = |i: usize| i - b.line + a.line + new.len() - 1;
        self.hold = match self.hold { Some((f, t)) if t > b.line => Some((shift(f.max(b.line + 1)), shift(t))), _ if self.lexed > b.line => Some((a.line + new.len(), shift(self.lexed))), _ => None };
        self.lexed = self.lexed.min(a.line);
    }
    /// Many changes at once: (from, to, what goes there), all in places of the text as it is now, downwards, none reaching into the next. The lines are gone
    /// through once: one by one, each change would move all lines below it.
    fn put_all(&mut self, list: &[(Pos, Pos, &Piece)]) {
        if list.iter().filter(|(a, b, new)| a.line != b.line || new.len() > 1).count() < 3 { for &(a, b, new) in list.iter().rev() { self.put(a, b, new); } return; }
        for &(a, b, new) in list.iter().rev() { self.note(a, b, new); }
        let more: usize = list.iter().map(|c| c.2.len() - 1).sum();
        let mut out = Vec::with_capacity(self.lines.len() + more);
        // `at` = the line `src` gives next.
        let (mut src, mut at, mut i) = (std::mem::take(&mut self.lines).into_iter(), 0, 0);
        while let Some(&(a, ..)) = list.get(i) {
            out.extend(src.by_ref().take(a.line - at));
            let mut l = src.next().unwrap(); at = a.line + 1;
            let (st, first, mut text) = (l.st, out.len(), l.text[..a.byte].to_string());
            // All changes that begin on the line the one before ended on.
            loop {
                let (_, b, new) = list[i]; i += 1;
                for (k, (t, e)) in new.iter().enumerate() { text.push_str(t); if k + 1 < new.len() { out.push(Line::new(std::mem::take(&mut text), *e)); } }
                if b.line >= at { l = src.nth(b.line - at).unwrap(); at = b.line + 1; }
                match list.get(i) { Some((n, ..)) if n.line == b.line => text.push_str(&l.text[b.byte..n.byte]), _ => { text.push_str(&l.text[b.byte..]); break; } }
            }
            out.push(Line::new(text, l.eol));
            out[first].st = st;
        }
        out.extend(src);
        self.lines = out;
    }
    /// Changes in the order they are made, each in places of the text the ones before it left. (An undo step's go all up or all down, but for one maybe.)
    fn replay(&mut self, steps: &[(Pos, Pos, &Piece)]) {
        let mut i = 0;
        while i < steps.len() {
            let mut run = vec![steps[i]];
            // Downwards: `now` in the text as the last one left it was `was` in the text before the first.
            let (mut now, mut was) = (end_of(steps[i].0, steps[i].2), steps[i].1);
            for &(a, b, new) in &steps[i + 1..] {
                if a < now { break; }
                let back = |p: Pos| if p.line == now.line { Pos { line: was.line, byte: p.byte - now.byte + was.byte } } else { Pos { line: p.line - now.line + was.line, byte: p.byte } };
                let (from, to) = (back(a), back(b));
                run.push((from, to, new));
                (now, was) = (end_of(a, new), to);
            }
            // Or upwards: the places above stay as they are.
            if run.len() == 1 { let mut top = steps[i].0; for &s in &steps[i + 1..] { if s.1 > top { break; } top = s.0; run.push(s); } run.reverse(); }
            i += run.len();
            self.put_all(&run);
        }
    }
    /// After every change: is it still the saved text, and are the cursor's ends in it?
    fn settle(&mut self) {
        self.sel = Sel { anchor: self.clamp(self.sel.anchor), head: self.clamp(self.sel.head) };
        self.goal = None;
        self.dirty = self.differs();
    }
    /// The user's text (without what Claude is writing in it) isn't the file's.
    fn differs(&self) -> bool { if self.marks.is_empty() { !self.holds(&self.base) } else { self.without().is_none_or(|t| t != self.base.raw) } }
    /// Book `changes` (done already, `sel` is where the cursor went) as an undo step, or into the last one while the same kind of typing goes on.
    fn book(&mut self, kind: Kind, before: Sel, changes: Vec<Change>) {
        if changes.is_empty() { return; }
        self.settle();
        if self.redo.iter().map(Group::weight).sum::<usize>() > MANY { toss(std::mem::take(&mut self.redo)); } else { self.redo.clear(); }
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
        while self.heavy > UNDO_MAX && self.undo.len() > 1 { let Some(g) = self.undo.pop_front() else { break }; let w = g.weight(); self.heavy = self.heavy.saturating_sub(w); if w > MANY { toss(g); } }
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
        if self.undo.back().is_some_and(|g| matches!(g.kind, Kind::Claude(_))) { return false; }
        let Some(g) = self.undo.pop_back() else { return false };
        self.heavy = self.heavy.saturating_sub(g.weight());
        self.replay(&g.changes.iter().rev().map(|c| (c.at, end_of(c.at, &c.new), &c.old)).collect::<Vec<_>>());
        self.sel = g.before; self.sealed = true; self.settle();
        self.redo.push(g);
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some(g) = self.redo.pop() else { return false };
        self.replay(&g.changes.iter().map(|c| (c.at, end_of(c.at, &c.old), &c.new)).collect::<Vec<_>>());
        self.sel = g.after; self.sealed = true; self.settle();
        self.heavy += g.weight();
        self.undo.push_back(g);
        true
    }

    /// Ctrl+S: what is typed from here on is an undo step of its own.
    pub fn seal(&mut self) { self.sealed = true; }
    /// The file was written: `disk` is the text that went out (more may have been typed since).
    pub fn saved(&mut self, disk: Arc<Disk>) { self.base = disk; self.sealed = true; self.dirty = self.differs(); }
    /// The file holds something new: take it over where it differs, so the cursor stays with its line. One undo step, unsaved text included.
    pub fn reload(&mut self, path: &str, disk: Arc<Disk>) -> Vec<Shift> {
        let news = if self.same.as_ref().is_some_and(|s| Arc::ptr_eq(&s.disk, &disk)) { News::default() } else { self.renew(&disk) };
        if !news.changes.is_empty() { self.habits(path); }
        self.land(news, disk)
    }
    /// `reload`, worked out on a thread. Only for a text it `fits`.
    pub fn adopt(&mut self, mut f: Fresh, disk: Arc<Disk>) -> Vec<Shift> {
        if !f.news.changes.is_empty() {
            std::mem::swap(&mut self.lines, &mut f.text.lines);
            (self.len, self.usual, self.unit, self.lexed, self.hold) = (f.text.len, f.text.usual, std::mem::take(&mut f.text.unit), f.text.lexed, f.text.hold);
            self.version += 1;
        }
        self.land(f.news, disk)
    }
    /// The lines are the disk's now: the cursor, the undo step and the rest.
    fn land(&mut self, news: News, disk: Arc<Disk>) -> Vec<Shift> {
        let before = self.sel;
        self.sel = news.moves.into_iter().fold(before, Sel::moved);
        self.same = Some(Snap::of(disk.clone()));
        self.base = disk;
        self.sealed = true;
        if news.changes.is_empty() { self.settle(); } else { self.book(Kind::Other, before, news.changes); self.sealed = true; }
        news.shifts
    }
    /// `a..b` becomes `new` by somebody else: no undo step, and `dirty` stays as it was. The user's steps move with it; one it reaches into can't be taken
    /// back any more, nor those before it (nor made again, nor those after it).
    pub fn foreign(&mut self, a: Pos, b: Pos, new: &str) { self.apply(a, b, pieces(new), Way::Any); }
    fn apply(&mut self, a: Pos, b: Pos, new: Piece, way: Way) {
        let old = self.between(a, b);
        self.make_way(self.undo.len(), (a, b), &old, &new, way);
        self.move_redo(a, b, &new);
        // (A cursor right where Claude writes stays: it isn't pushed along. So does the start of its piece.)
        let stay = |p: Pos| if p == a && a == b { p } else { moved(p, a, b, end_of(a, &new)) };
        let sel = Sel { anchor: stay(self.sel.anchor), head: stay(self.sel.head) };
        let from = if let Way::On(k) = way { self.marks.iter().position(|m| m.key == k).map(|i| (i, self.marks[i].from)) } else { None };
        self.claude = true; self.put(a, b, &new); self.claude = false;
        if let Some((i, p)) = from { self.marks[i].from = p; }
        self.sel = Sel { anchor: self.clamp(sel.anchor), head: self.clamp(sel.head) };
        self.goal = None; self.sealed = true;
    }
    fn weigh(&mut self) { self.heavy = self.undo.iter().map(Group::weight).sum(); }
    /// Back through the undo steps before the `i`th: where the stretch was before each of them, and they move as it changes.
    fn make_way(&mut self, mut i: usize, (mut from, mut to): (Pos, Pos), old: &Piece, new: &Piece, way: Way) {
        let step = |k, at| Group { kind: Kind::Claude(k), changes: vec![Change { at, old: old.clone(), new: new.clone() }], before: Sel::default(), after: Sel::default() };
        // The piece's own place is known before each change since: what was taken out right there may have stood before it or behind it.
        let mut path = match way { Way::On(k) | Way::Back(k) if from == to => self.path(k, i, from), _ => None };
        while i > 0 {
            i -= 1;
            let g = &mut self.undo[i];
            match way {
                Way::Back(k) if g.kind == Kind::Claude(k) => { self.undo.remove(i); return self.weigh(); }
                // More of the same piece. (The user's steps after it may have changed it: then these letters are behind theirs.)
                Way::On(k) if g.kind == Kind::Claude(k) && from == to && from == end_of(g.changes[0].at, &g.changes[0].new) => {
                    let p = &mut g.changes[0].new;
                    if let Some(l) = p.last_mut() { l.0.push_str(&new[0].0); l.1 = new[0].1; }
                    p.extend(new[1..].iter().cloned()); self.heavy += bytes(new);
                    return;
                }
                _ => {}
            }
            if path.is_none() && g.meets(from, to) {
                // (What a call replaces may come back: the steps under it wait for that.)
                if let Way::Begin(k) = way { self.undo.insert(i + 1, step(k, from)); } else { self.undo.drain(..=i); }
                return self.weigh();
            }
            g.after = g.after.moved((from, to, end_of(from, new)));
            for c in g.changes.iter_mut().rev() {
                let (now, was) = (end_of(c.at, &c.new), end_of(c.at, &c.old));
                let known = path.as_mut().and_then(Vec::pop);
                if known.map_or(now <= from, |p| was <= p) { (from, to) = known.map_or_else(|| (moved(from, c.at, now, was), moved(to, c.at, now, was)), |p| (p, p)); } else { c.at = moved(c.at, from, to, end_of(from, new)); }
            }
            g.before = g.before.moved((from, to, end_of(from, new)));
        }
        if let Way::Begin(k) = way { self.undo.push_front(step(k, from)); self.weigh(); }
    }
    /// Where the end of the call's piece was before each change made since, if it is `at` now.
    fn path(&self, key: u32, upto: usize, at: Pos) -> Option<Vec<Pos>> {
        let i = self.undo.iter().position(|g| g.kind == Kind::Claude(key))?;
        let mut p = end_of(self.undo[i].changes[0].at, &self.undo[i].changes[0].new);
        let mut all = vec![];
        for c in self.undo.iter().take(upto).skip(i + 1).flat_map(|g| &g.changes) {
            let was = end_of(c.at, &c.old);
            if p > c.at && p < was { return None; }
            all.push(p); p = moved(p, c.at, was, end_of(c.at, &c.new));
        }
        (p == at).then_some(all)
    }
    /// The same for the steps Ctrl+Y makes again, from the next one on. (One that reaches into the stretch goes for good, also when the call then fails:
    /// anything typed empties the list anyway, so it is rarely there while Claude writes.)
    fn move_redo(&mut self, mut from: Pos, mut to: Pos, new: &Piece) {
        for i in (0..self.redo.len()).rev() {
            let g = &mut self.redo[i];
            g.before = g.before.moved((from, to, end_of(from, new)));
            for c in &mut g.changes {
                let (was, now) = (end_of(c.at, &c.old), end_of(c.at, &c.new));
                if was <= from { (from, to) = (moved(from, c.at, was, now), moved(to, c.at, was, now)); }
                else if to <= c.at { c.at = moved(c.at, from, to, end_of(from, new)); }
                else { self.redo.drain(..=i); return; }
            }
            g.after = g.after.moved((from, to, end_of(from, new)));
        }
    }
    /// A call of Claude's takes `a..b` out, to write there. The key it goes by from now on.
    fn begin(&mut self, a: Pos, b: Pos) -> u32 {
        self.keys += 1;
        self.apply(a, b, pieces(""), Way::Begin(self.keys));
        self.marks.push(Mark { key: self.keys, from: a, at: a, lost: false });
        self.keys
    }
    /// Where the call's piece is now, and what was there before it. None = somebody changed something in it, or its step is gone.
    fn piece(&self, key: u32) -> Option<(Pos, Pos, &Piece)> {
        let i = self.undo.iter().position(|g| g.kind == Kind::Claude(key))?;
        let own = &self.undo[i].changes[0];
        let (mut from, mut to) = (own.at, end_of(own.at, &own.new));
        for c in self.undo.iter().skip(i + 1).flat_map(|g| &g.changes) {
            let (was, now) = (end_of(c.at, &c.old), end_of(c.at, &c.new));
            if was <= from { (from, to) = (moved(from, c.at, was, now), moved(to, c.at, was, now)); } else if to > c.at { return None; }
        }
        (self.clamp(from) == from && self.clamp(to) == to && self.between(from, to) == own.new).then_some((from, to, &own.old))
    }
    /// The user wrote over the call's place (and didn't undo it): its piece isn't in the text any more.
    pub fn lost(&self, key: u32) -> bool { self.marks.iter().any(|m| m.key == key && m.lost) && self.piece(key).is_none() }
    /// Where the call's next letters go.
    pub fn mark(&self, key: u32) -> Option<Pos> { self.marks.iter().find(|m| m.key == key && !m.lost).map(|m| self.clamp(m.at)) }
    /// `mark`, also after the user undid what they wrote over it.
    fn place(&mut self, key: u32) -> Option<Pos> {
        if let Some(i) = self.marks.iter().position(|m| m.key == key && m.lost) { let (from, at, _) = self.piece(key)?; self.marks[i] = Mark { key, from, at, lost: false }; }
        self.mark(key)
    }
    /// The call is over and what it wrote stays: the undo steps under it that reach into it go.
    pub fn let_go(&mut self, key: u32) {
        self.marks.retain(|m| m.key != key);
        let Some(i) = self.undo.iter().position(|g| g.kind == Kind::Claude(key)) else { return };
        if let Some(c) = self.undo.remove(i).and_then(|mut g| g.changes.pop()) { self.make_way(i, (c.at, end_of(c.at, &c.old)), &c.old, &c.new, Way::Any); }
        self.weigh();
    }
    /// The call never was: its piece goes, what it replaced comes back, and the undo steps with it. None = it can't be told from the user's text.
    fn take_back(&mut self, key: u32) -> Option<Shift> {
        let (from, to, old) = self.piece(key).map(|(a, b, o)| (a, b, o.clone()))?;
        let s = Shift { at: from.line, old: to.line - from.line + 1, new: old.len() };
        self.apply(from, to, old, Way::Back(key));
        self.marks.retain(|m| m.key != key);
        Some(s)
    }
    /// The text without what Claude is writing in it, if the two can be told apart. (One call may lie on another: they are taken back as undo steps are.)
    pub fn without(&self) -> Option<String> {
        let first = self.undo.iter().position(|g| matches!(g.kind, Kind::Claude(_)))?;
        let mut t = Text::of("", self.lines.clone(), self.base.clone());
        (t.len, t.undo, t.marks) = (self.len, self.undo.iter().skip(first).cloned().collect(), self.marks.clone());
        while let Some(k) = t.undo.iter().rev().find_map(|g| if let Kind::Claude(k) = g.kind { Some(k) } else { None }) { t.take_back(k)?; }
        t.marks.is_empty().then(|| t.raw())
    }
    /// The same lines, whatever they end in.
    pub fn like(&self, s: &str) -> bool { self.lines.iter().map(|l| l.text.as_str()).eq(pieces(s).iter().map(|l| l.0.as_str())) }
    /// Line `row` of the text is line `was` of `base`, which the user made it from (or stands among the lines they made of it).
    pub fn same_line(&self, base: &str, was: usize, row: usize) -> bool {
        let (b, mut ids) = (pieces(base), HashMap::new());
        let mut n = |l| { let next = ids.len() as u32; *ids.entry(l).or_insert(next) };
        let (x, y): (Vec<u32>, Vec<u32>) = (b.iter().map(|l| n(l.0.as_str())).collect(), self.lines.iter().map(|l| n(l.text.as_str())).collect());
        let mut by = 0i64;
        let mut all = hunks(&x, &y); all.sort_by_key(|h| h.0.start);
        if swapped(&x, &y, &all, &(was..was + 1)) { return false; }
        for (o, n) in all { if o.contains(&was) { return n.contains(&row); } if o.start <= was { by += n.len() as i64 - o.len() as i64; } }
        was as i64 + by == row as i64
    }
    /// Where `s` (its lines ended by `\n`) first is in the text.
    pub fn place_of(&self, s: &str) -> Option<(Pos, Pos)> {
        let t = self.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
        let i = t.find(s)?;
        let pos = |i: usize| Pos { line: t[..i].matches('\n').count(), byte: i - t[..i].rfind('\n').map_or(0, |n| n + 1) };
        Some((pos(i), pos(i + s.len())))
    }
    /// What `base` became elsewhere (`theirs`) goes into this text, which the user made from `base`, too. None = both changed the same lines: nothing is done.
    fn merge(&mut self, base: &str, theirs: &str) -> Option<Vec<Shift>> {
        let (b, t) = (pieces(base), pieces(theirs));
        let (news, mine) = {
            let (mut ids, mut n) = (HashMap::new(), [vec![], vec![], vec![]]);
            let all: [Vec<&str>; 3] = [b.iter().map(|l| l.0.as_str()).collect(), t.iter().map(|l| l.0.as_str()).collect(), self.lines.iter().map(|l| l.text.as_str()).collect()];
            for (n, lines) in n.iter_mut().zip(all) { for l in lines { let next = ids.len() as u32; n.push(*ids.entry(l).or_insert(next)); } }
            let (news, mine) = (hunks(&n[0], &n[1]), hunks(&n[0], &n[2]));
            if news.iter().any(|x| swapped(&n[0], &n[2], &mine, &x.0)) { return None; }
            (news, mine)
        };
        let same = |x: &(Range<usize>, Range<usize>), y: &(Range<usize>, Range<usize>)| x.0 == y.0 && t[x.1.clone()].iter().map(|l| &l.0).eq(self.lines[y.1.clone()].iter().map(|l| &l.text));
        let meet = |x: &Range<usize>, y: &Range<usize>| if x.is_empty() || y.is_empty() { x.start <= y.end && y.start <= x.end } else { x.start < y.end && y.start < x.end };
        let news: Vec<_> = news.into_iter().filter(|x| !mine.iter().any(|y| same(x, y))).collect();
        // (Lines put behind the last one, or its end gone: which line end goes with them isn't said, so it counts as the same lines.)
        if news.iter().any(|x| (x.0.end == b.len() && (x.0.is_empty() || x.1.is_empty())) || mine.iter().any(|y| meet(&x.0, &y.0))) { return None; }
        let mut shifts = vec![];
        for (o, n) in news.into_iter().rev() {
            let above = |f: &dyn Fn(&(Range<usize>, Range<usize>)) -> usize| mine.iter().filter(|m| m.0.end <= o.start).map(f).sum::<usize>();
            let at = o.start + above(&|m| m.1.len()) - above(&|m| m.0.len());
            let (from, to) = (self.start(at), self.start(at + o.len()));
            // Line for line: only what is new in each, so Claude's place in one of them stays.
            if o.len() == n.len() && o.clone().zip(n.clone()).all(|(i, k)| b[i].1 == t[k].1) {
                for (l, k) in (at..at + o.len()).zip(n).rev() {
                    let (x, y) = (self.lines[l].text.as_str(), t[k].0.as_str());
                    let (p, s) = ends_alike(x, y);
                    let (from, to, new) = (Pos { line: l, byte: p }, Pos { line: l, byte: x.len() - s }, y[p..y.len() - s].to_string());
                    if from != to || !new.is_empty() { self.foreign(from, to, &new); }
                }
                continue;
            }
            shifts.push(Shift { at, old: o.len(), new: n.len() });
            self.foreign(from, to, &t[n].iter().map(|l| format!("{}{}", l.0, l.1.s())).collect::<String>());
        }
        Some(shifts)
    }
    /// Make the lines the disk's.
    fn renew(&mut self, disk: &Disk) -> News {
        let new = parse(&disk.raw);
        let mut ch = vec![];
        // Lines as numbers, equal ones the same.
        let (mut ids, mut n) = (HashMap::new(), [vec![], vec![]]);
        for (n, lines) in n.iter_mut().zip([&self.lines, &new]) { for l in lines { let next = ids.len() as u32; n.push(*ids.entry((l.text.as_str(), l.eol)).or_insert(next)); } }
        // Lines were added below a last line without an end: it counts as the same line, so the cursor stays on it, and gets its end first.
        let end = self.last();
        let grown = new.iter().rev().find(|l| end.byte > 0 && l.eol != Eol::None && l.text == self.lines[end.line].text).filter(|l| new.last().is_some_and(|n| n.text != l.text)).map(|l| l.eol);
        if let Some(e) = grown { n[0][end.line] = ids[&(self.lines[end.line].text.as_str(), e)]; }
        let diff = hunks(&n[0], &n[1]);
        if let Some(e) = grown.filter(|_| !diff.iter().any(|h| h.0.contains(&end.line))) { ch.push(self.splice(end, end, vec![(String::new(), e), (String::new(), Eol::None)])); }
        let (mut list, mut moves, mut shifts) = (vec![], vec![], vec![]);
        // From the bottom up: the places above stay right.
        for (o, n) in diff.into_iter().rev() {
            let even = o.len() == n.len();
            let above = list.len();
            let parts: Vec<(Range<usize>, Range<usize>)> = if even { o.clone().zip(n.clone()).map(|(i, k)| (i..i + 1, k..k + 1)).rev().collect() } else { vec![(o.clone(), n.clone())] };
            for (o, n) in parts {
                let (from, to, text) = if even && self.lines[o.start].eol == new[n.start].eol {
                    let (x, y) = (self.lines[o.start].text.as_str(), new[n.start].text.as_str());
                    let (p, s) = ends_alike(x, y);
                    (Pos { line: o.start, byte: p }, Pos { line: o.start, byte: x.len() - s }, y[p..y.len() - s].to_string())
                } else { (self.start(o.start), self.start(o.end), new[n].iter().map(|l| format!("{}{}", l.text, l.eol.s())).collect()) };
                if from == to && text.is_empty() { continue; }
                let c = Change { at: from, old: self.between(from, to), new: pieces(&text) };
                moves.push((from, to, end_of(from, &c.new)));
                list.push((to, c));
            }
            // One change instead, unless undo would have to keep much more for it (long lines that differ in a letter). The cursor still goes line by line.
            let (from, to) = (self.start(o.start), self.start(o.end));
            let light = || { let whole = self.size(from, to) + new[n.clone()].iter().map(|l| l.text.len() + l.eol.s().len()).sum::<usize>(); whole <= 3 * list[above..].iter().map(|(_, c): &(Pos, Change)| c.weight()).sum::<usize>() };
            if even && o.len() > LONG && light() {
                list.truncate(above);
                let mut p: Piece = new[n.clone()].iter().map(|l| (l.text.clone(), l.eol)).collect();
                if p.last().is_some_and(|l| l.1 != Eol::None) { p.push((String::new(), Eol::None)); }
                list.push((to, Change { at: from, old: self.between(from, to), new: p }));
            }
            if !even { shifts.push(Shift { at: o.start, old: o.len(), new: n.len() }); }
        }
        self.put_all(&list.iter().rev().map(|(to, c)| (c.at, *to, &c.new)).collect::<Vec<_>>());
        ch.extend(list.into_iter().map(|l| l.1));
        News { changes: ch, moves, shifts }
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

impl Drop for Text { fn drop(&mut self) { if self.lines.len() > MANY || self.heavy > MANY { toss((std::mem::take(&mut self.lines), std::mem::take(&mut self.undo), std::mem::take(&mut self.redo))); } } }

/// How many bytes the two begin with alike, and how many of the rest they end with: whole characters.
fn ends_alike(x: &str, y: &str) -> (usize, usize) {
    let p = floor(x, x.bytes().zip(y.bytes()).take_while(|(a, b)| a == b).count());
    let mut s = x[p..].bytes().rev().zip(y[p..].bytes().rev()).take_while(|(a, b)| a == b).count();
    while !x.is_char_boundary(x.len() - s) { s -= 1; }
    (p, s)
}
/// The lines of `a` that `old` (from its byte `i` on) lies in are in `b` as they were, with nothing put right beside them, and the lines `new` brings
/// aren't all in `b` more often than in `a`: a formatter may have moved them, joined them with the next one and given them other quotes. (Blanks don't
/// count, nor lines without a letter. All of them: one more `return;` somewhere else is somebody else's. But a long one that `a` hasn't got tells by itself:
/// a formatter may have rewritten the others.)
pub fn as_it_was(a: &str, b: &str, i: usize, old: &str, new: &str) -> bool {
    let lines = |s: &str| s.matches('\n').count();
    let from = lines(&a[..i]);
    let at = from..from + lines(old) + usize::from(!old.ends_with('\n'));
    let mut ids = HashMap::new();
    let mut n = |s| pieces(s).into_iter().map(|l| { let next = ids.len() as u32; *ids.entry(l.0).or_insert(next) }).collect::<Vec<u32>>();
    let (x, y) = (n(a), n(b));
    if hunks(&x, &y).iter().any(|h| h.0.start <= at.end && h.0.end >= at.start && (h.1.len() > h.0.len() || (h.0.start < at.end && h.0.end > at.start))) { return false; }
    let bare = |s: &str| s.chars().filter(|c| !c.is_whitespace()).map(|c| if matches!(c, '\'' | '`') { '"' } else { c }).collect::<String>();
    let letters = |l: &str| l.chars().filter(|c| c.is_alphanumeric()).count();
    let mut more: HashMap<String, i64> = HashMap::new();
    for l in [&a[..i], new, &a[i + old.len()..]].concat().split('\n') { *more.entry(bare(l)).or_default() += 1; }
    for l in a.split('\n') { *more.entry(bare(l)).or_default() -= 1; }
    let (x, y) = (bare(a), bare(b));
    // (The longest tell the most: in a long piece it isn't worth looking for each.)
    let mut more: Vec<String> = more.into_iter().filter(|(l, n)| *n > 0 && letters(l) > 0).map(|m| m.0).collect();
    more.sort_unstable_by(|l, m| m.len().cmp(&l.len()).then_with(|| l.cmp(m)));
    more.truncate(20);
    if more.iter().any(|l| letters(l) >= 12 && y.contains(l.as_str()) && !x.contains(l.as_str())) { return false; }
    more.is_empty() || !more.iter().all(|l| y.matches(l.as_str()).count() > x.matches(l.as_str()).count())
}
/// By `mine` (`hunks` of `a` and `b`) a line went from right above the lines `at` to right below them, or up. It may as well be a copy of `at` that stands
/// there now, and the real ones were changed: nobody can tell.
fn swapped(a: &[u32], b: &[u32], mine: &[(Range<usize>, Range<usize>)], at: &Range<usize>) -> bool {
    let to = |x: &(Range<usize>, Range<usize>), y: &(Range<usize>, Range<usize>)| a[x.0.clone()].iter().any(|l| b[y.1.clone()].contains(l));
    mine.iter().filter(|m| m.0.end == at.start).any(|up| mine.iter().filter(|m| m.0.start == at.end).any(|down| to(up, down) || to(down, up)))
}
/// `hunks` of two texts whose lines end with `\n` (what is behind the last one counts as a line).
pub fn line_hunks(a: &str, b: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let mut ids = HashMap::new();
    let mut n = |s| { let mut v = vec![]; for l in str::split(s, '\n') { let next = ids.len() as u32; v.push(*ids.entry(l).or_insert(next)); } v };
    let (x, y) = (n(a), n(b));
    hunks(&x, &y)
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

/// What a line begins inside of: `host` only in HTML and Markdown, `kind` 0 = code, 1 = block comment (`n` deep), 2 = the `n`-th of `multi`, 3 = a Rust raw string with `n` #, 4 / 5 = a Lua string / comment in brackets with `n` =, 6 = a string in the quote `n` that PHP interrupts (it ends with its line).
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
        _ => { let (kind, n) = match code(lang, t, 0, (st.kind, st.n), out) { (6, _) => (0, 0), s => s }; St { kind, n, ..St::default() } }
    }
}
fn at(b: &[u8], i: usize, s: &str) -> bool { !s.is_empty() && b[i.min(b.len())..].starts_with(s.as_bytes()) }
fn ident(c: u8) -> bool { c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80 }

/// The state `code` gives back when it stopped at a `?>` (a string or a comment in `/* */` holds none): what it pushed ends there.
const PHP_END: u8 = 255;
/// Where the next `<?php` or `<?=` in `from..to` is, and behind it.
fn php_at(t: &str, from: usize, to: usize) -> Option<(usize, usize)> {
    let b = t.as_bytes();
    let hit = t[from..to].match_indices("<?").map(|(i, _)| from + i).find_map(|i| if at(b, i + 2, "=") { Some((i, i + 3)) } else { b.get(i + 2..i + 5).filter(|x| x.eq_ignore_ascii_case(b"php")).map(|_| (i, i + 5)) });
    #[cfg(test)] SCANNED.with(|n| n.set(n.get() + hit.map_or(to, |h| h.0) - from));
    hit
}
/// Bytes `php_at` went over: a test counts them, a clock would fail on a busy PC.
#[cfg(test)] thread_local! { static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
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
        6 => { let (e, done) = string(0, if st.1 == b'"' { "\"" } else { "'" }, true, &mut put); if !done { return st; } i = e; }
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
            let (e, done) = string(i + 1, q, !matches!(r.how, How::Yaml | How::Toml) || c == b'"', &mut put); if !done { return (6, c); } i = e; last = c; continue;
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
    let mut next = php_at(t, 0, n);
    while i < n {
        // PHP goes anywhere but into a comment, and what it interrupted goes on behind it.
        if next.is_some_and(|p| p.0 < i) { next = php_at(t, i, n); }
        let php = next.filter(|_| st.host < 6);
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
    if st.kind == 6 { (st.kind, st.n) = (0, 0); }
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

// ---------- the widget
/// A row's height, the letters' size, and the numbers' column (it grows when they have more than four digits), with the gap behind them.
const ROW: f32 = 21.0;
const SIZE: f32 = 14.0;
const GUTTER: f32 = 58.0;
const GAP: f32 = 22.0;
const BAR: f32 = 10.0;
/// Bytes of the lexer's work, and of the hits' count, in one frame; the next frame goes on.
const LEX_BUDGET: usize = 256 << 10;
const COUNT_BUDGET: usize = 512 << 10;
const MAX_HITS: usize = 10_000;
const NUMBER: Color32 = Color32::from_rgb(0x4d, 0x54, 0x68);
const SELECTED: Color32 = Color32::from_rgb(0x26, 0x4f, 0x78);
/// The same while the keyboard is somewhere else.
const SELECTED_OFF: Color32 = Color32::from_rgb(0x32, 0x3a, 0x4c);

/// What the user did in this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Out {
    /// Ctrl+S.
    pub save: bool,
    /// The text is another one than before.
    pub edited: bool,
    /// Scrolled, clicked or used a key: the user looks around on their own.
    pub touched: bool,
}

/// The find bar. `hits` are where the matches start, of the last text that was counted to its end; `fresh` those counted so far.
#[derive(Default)]
struct Find { open: bool, q: String, case: bool, from: Pos, /** Give the box the keyboard. */ grab: bool, hits: Vec<Pos>, fresh: Vec<Pos>, line: usize, of: Option<(u64, String, bool)> }

/// How one pane looks at an editor, while another one that shows the same file is drawn.
#[derive(Default)]
struct View { scroll: [f64; 2], preedit: String, taps: (u8, f64, Pos2), took: (Pos, Pos), drag: Option<Pos2>, reveal: Option<bool> }

/// How the user looked at the text before the call `key` took all of it out: the selection (as it was, and as it was put back last; None = the user chose
/// another one since) and each pane's scroll (true = it goes with Claude; no entry = the user looks somewhere else by now).
struct Back { key: u32, sel: Option<(Sel, Sel)>, views: HashMap<Option<Id>, ([f64; 2], bool)>, /** All letters are there, and the lines found again among them. */ landed: bool }

/// A file open in the Code tab: its text and how it is looked at.
pub struct Editor {
    pub text: Text,
    /// Pixels scrolled: right, down (f64: an f32 jumps in big files).
    pub scroll: [f64; 2],
    find: Find,
    /// What an IME is writing, not in the text yet.
    preedit: String,
    /// The press: how many in a row (1 = by letters, 2 = words, 3 = lines), when and where, what it took; `drag` while the button is down.
    taps: (u8, f64, Pos2), took: (Pos, Pos), drag: Option<Pos2>,
    /// Bring the cursor on screen (true: to the middle if it isn't there).
    reveal: Option<bool>,
    /// Bring this place on screen: where Claude writes, while the editor follows it.
    pub chase: Option<Pos>,
    back: Option<Back>,
    /// When the cursor last moved: it doesn't blink then.
    moved: f64,
    widest: Option<(u64, u32)>,
    toks: (u64, HashMap<usize, (St, Toks)>),
    /// The widget drawn last, whose scroll, press and preedit are the ones above, and the other panes'.
    pane: Option<Id>, others: HashMap<Id, View>,
    /// What the last frame laid out: rows, bytes of text, and the right end of the longest run.
    drawn: (usize, usize, f32),
}
impl std::fmt::Debug for Editor { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("Editor").field("rows", &self.text.rows()).finish() } }

fn focus_key() -> Id { Id::unique("editor-focused-id") }
fn line_key() -> Id { Id::unique("editor-copied-line") }
/// True while an editor has the keyboard: Esc and the app's single-key shortcuts belong to it.
pub fn focused(ctx: &egui::Context) -> bool { let f = ctx.memory(|m| m.focused()); f.is_some() && f == ctx.data(|d| d.get_temp::<Id>(focus_key())) }

impl Editor {
    pub fn new(path: &str, disk: Arc<Disk>) -> Editor { Editor::of(Text::new(path, disk)) }
    pub fn of(text: Text) -> Editor {
        Editor { text, scroll: [0.0; 2], find: Find::default(), preedit: String::new(), taps: (0, -9.0, Pos2::ZERO), took: Default::default(), drag: None, reveal: None, chase: None, back: None, moved: -9.0, widest: None, toks: (0, HashMap::new()), pane: None, others: HashMap::new(), drawn: (0, 0, 0.0) }
    }
    /// The pane `id` is drawn now. One seen for the first time begins where the last one is.
    fn turn_to(&mut self, id: Id) {
        if self.pane == Some(id) { return; }
        let Some(was) = self.pane.replace(id) else { return };
        let v = self.others.remove(&id).unwrap_or_else(|| View { scroll: self.scroll, taps: (0, -9.0, Pos2::ZERO), ..Default::default() });
        if self.others.len() > 16 { self.others.clear(); }
        let old = View { scroll: std::mem::replace(&mut self.scroll, v.scroll), preedit: std::mem::replace(&mut self.preedit, v.preedit), taps: std::mem::replace(&mut self.taps, v.taps), took: std::mem::replace(&mut self.took, v.took), drag: std::mem::replace(&mut self.drag, v.drag), reveal: std::mem::replace(&mut self.reveal, v.reveal) };
        self.others.insert(was, old);
    }
    /// The file holds something new (`Text::reload`): what is on screen stays where it is.
    pub fn reload(&mut self, path: &str, disk: Arc<Disk>) { let s = self.text.reload(path, disk); self.follow(&s); }
    /// `reload`, worked out on a thread (`Text::adopt`).
    pub fn adopt(&mut self, f: Fresh, disk: Arc<Disk>) { let s = self.text.adopt(f, disk); self.follow(&s); }
    /// `Text::begin`; what is on screen stays where it is.
    pub fn begin(&mut self, a: Pos, b: Pos) -> u32 { let k = self.text.begin(a, b); self.follow(&[Shift { at: a.line, old: b.line - a.line + 1, new: 1 }]); k }
    /// `begin` for a call that writes the whole text again: the scroll comes back to its line as soon as there are so many again, the cursor when all
    /// of it is there (`Back`): until then it stays in front of the piece, so what is typed doesn't end up in the middle of it.
    pub fn begin_all(&mut self, a: Pos, b: Pos) -> u32 {
        let (sel, views) = (self.text.sel, std::iter::once((self.pane, self.scroll)).chain(self.others.iter().map(|(id, v)| (Some(*id), v.scroll))).map(|(id, s)| (id, (s, false))).collect());
        let key = self.begin(a, b);
        self.back = Some(Back { key, sel: Some((sel, self.text.sel)), views, landed: false });
        key
    }
    /// The user's selection and scroll, with `shifts` in the lines; `all` = also where the view went with Claude.
    fn put_back(&mut self, sel: Option<Sel>, shifts: &[Shift], all: bool) {
        let Some(b) = &mut self.back else { return };
        if let (Some(s), Some(sel)) = (&mut b.sel, sel) { self.text.sel = Sel { anchor: self.text.clamp(sel.anchor), head: self.text.clamp(sel.head) }; s.1 = self.text.sel; }
        for (id, (at, _)) in b.views.iter().filter(|(_, v)| all || !v.1) {
            let to = if self.pane == *id { &mut self.scroll } else { match id.and_then(|id| self.others.get_mut(&id)) { Some(v) => &mut v.scroll, None => continue } };
            *to = [at[0], shifted(at[1], shifts)];
        }
    }
    /// The selection isn't the one that was put back: it is the user's own.
    fn own_sel(&mut self, key: u32) { if let Some(b) = self.back.as_mut().filter(|b| b.key == key) { b.sel = b.sel.filter(|s| s.1 == self.text.sel); } }
    /// The call `key` is written to its end: the cursor and the scroll go where a new text of the disk would have moved them.
    pub fn landed(&mut self, key: u32) {
        if self.back.as_ref().is_none_or(|b| b.key != key || b.landed) { return; }
        self.own_sel(key);
        let Some(b) = &mut self.back else { return };
        b.landed = true;
        let Some(old) = self.text.undo.iter().find(|g| g.kind == Kind::Claude(key)).map(|g| &g.changes[0].old) else { return };
        let mut t = Text::of("", old.iter().map(|(t, e)| Line::new(t.clone(), *e)).collect(), self.text.base.clone());
        t.len = bytes(old);
        if let Some(s) = b.sel { t.sel = s.0; }
        let shifts = t.reload("", Arc::new(Disk { hash: 0, raw: self.text.raw(), enc: self.text.base.enc }));
        self.put_back(Some(t.sel), &shifts, false);
    }
    /// `Text::take_back`; what is on screen stays where it is, or goes back to where it was before `begin_all`; `all` = also where it went with
    /// Claude (the call was denied). False = it can't be done.
    pub fn take_back(&mut self, key: u32, all: bool) -> bool {
        self.own_sel(key);
        let Some(s) = self.text.take_back(key) else { return false };
        self.follow(&[s]);
        if self.back.as_ref().is_some_and(|b| b.key == key) { let sel = self.back.as_ref().and_then(|b| b.sel).map(|s| s.0); self.put_back(sel, &[], all); self.back = None; }
        true
    }
    /// `Text::merge`; what is on screen stays where it is. False = it can't be done.
    pub fn merge(&mut self, base: &str, theirs: &str) -> bool { let s = self.text.merge(base, theirs); if let Some(s) = &s { self.follow(s); } s.is_some() }
    /// More of what the call `key` writes, with the file's usual line ends. False = its place isn't there now (`Text::lost`).
    pub fn write_on(&mut self, key: u32, s: &str) -> bool {
        let Some(p) = self.text.place(key) else { return false };
        let new = pieces(&self.text.ours(s));
        let shift = Shift { at: p.line, old: 1, new: new.len() };
        self.own_sel(key);
        self.text.apply(p, p, new, Way::On(key)); self.follow(&[shift]);
        // (By the number of the line: which line is which shows when all of them are there.)
        if self.back.as_ref().is_some_and(|b| b.key == key && !b.landed) { self.put_back(None, &[], false); }
        true
    }
    fn follow(&mut self, shifts: &[Shift]) {
        for y in std::iter::once(&mut self.scroll[1]).chain(self.others.values_mut().map(|v| &mut v.scroll[1])) { *y = shifted(*y, shifts); }
    }

    fn widest(&mut self) -> u32 {
        let v = self.text.version;
        match self.widest { Some((of, w)) if of == v => w, _ => { let w = self.text.lines.iter().map(|l| l.cols).max().unwrap_or(0); self.widest = Some((v, w)); w } }
    }
    fn query(&self) -> Query { Query::new(&self.find.q, self.find.case) }
    fn open_find(&mut self) {
        let (a, b) = self.text.sel.span();
        if a != b && a.line == b.line { self.find.q = self.text.selected(); }
        self.find.open = true; self.find.grab = true; self.find.from = a;
    }
    /// The find bar, open on `q` and at its first hit.
    pub fn find_now(&mut self, q: &str) { self.open_find(); self.find.q = q.into(); self.next(false, Some(self.find.from)); }
    /// To the next hit (`back`: the one before); `from` = where to look from, else the selection.
    fn next(&mut self, back: bool, from: Option<Pos>) {
        let (a, b) = self.text.sel.span();
        if let Some((a, b)) = self.text.find(&self.query(), self.text.clamp(from.unwrap_or(if back { a } else { b })), back) { self.text.select(a, b); self.reveal = Some(true); }
    }
    /// Count the hits, a part each frame. True = there is more to do.
    fn count(&mut self) -> bool {
        let (q, f, t) = (self.query(), &mut self.find, &self.text);
        if !f.of.as_ref().is_some_and(|o| o.0 == t.version && o.1 == f.q && o.2 == f.case) { f.of = Some((t.version, f.q.clone(), f.case)); f.line = 0; f.fresh.clear(); }
        if f.line == usize::MAX { return false; }
        let mut used = 0;
        while f.line < t.rows() && f.fresh.len() < MAX_HITS {
            if used > COUNT_BUDGET { return true; }
            let (l, mut at) = (&t.lines[f.line].text, 0);
            while let Some(r) = q.find(l, at).filter(|_| f.fresh.len() < MAX_HITS) { f.fresh.push(Pos { line: f.line, byte: r.0 }); at = r.1; }
            used += l.len() + 16; f.line += 1;
        }
        f.hits = std::mem::take(&mut f.fresh); f.line = usize::MAX;
        false
    }

    /// One key, or what was typed. False = not the editor's.
    fn event(&mut self, ctx: &egui::Context, ev: &Event, held: egui::Modifiers, ro: bool, page: usize, out: &mut Out) -> bool {
        let t = &mut self.text;
        match ev {
            Event::Copy | Event::Cut => { let (s, line) = t.copy(); ctx.data_mut(|d| d.insert_temp(line_key(), if line { s.clone() } else { String::new() })); ctx.copy_text(s); if *ev == Event::Copy || ro { out.touched = true; return true; } t.cut(); }
            Event::Paste(s) if !ro => { let s = s.replace("\r\n", "\n"); let line = ctx.data(|d| d.get_temp::<String>(line_key())).is_some_and(|l| !l.is_empty() && l == s); t.paste(&s, line); }
            // Alt+letter comes as text too; Ctrl+Alt is AltGr.
            Event::Text(s) if !ro => { if s.is_empty() || (held.alt && !held.ctrl) || s.chars().any(char::is_control) { return true; } t.type_text(s); }
            Event::Ime(i) if !ro => match i {
                ImeEvent::Preedit { text, .. } if text != "\n" && text != "\r" => self.preedit = text.clone(),
                ImeEvent::Commit(s) => { self.preedit.clear(); if s.is_empty() || s == "\n" || s == "\r" { return true; } t.type_text(s); }
                _ => return true,
            },
            // (With Alt it is nobody's, or AltGr, whose letter comes as text.)
            Event::Key { key, pressed: true, modifiers: m, .. } if !m.alt => {
                let go = match (key, m.ctrl) {
                    (Key::ArrowLeft, w) => Some(if w { Go::WordLeft } else { Go::Left }), (Key::ArrowRight, w) => Some(if w { Go::WordRight } else { Go::Right }),
                    (Key::ArrowUp, false) => Some(Go::Up(1)), (Key::ArrowDown, false) => Some(Go::Down(1)), (Key::PageUp, _) => Some(Go::Up(page)), (Key::PageDown, _) => Some(Go::Down(page)),
                    (Key::Home, all) => Some(if all { Go::Top } else { Go::Home }), (Key::End, all) => Some(if all { Go::Bottom } else { Go::End }),
                    _ => None,
                };
                match (key, m.ctrl) {
                    _ if go.is_some() => t.go(go.unwrap(), m.shift),
                    (Key::ArrowUp, true) => { self.scroll[1] -= ROW as f64; out.touched = true; return true; }
                    (Key::ArrowDown, true) => { self.scroll[1] += ROW as f64; out.touched = true; return true; }
                    (Key::A, true) => { t.select_all(); out.touched = true; return true; }
                    (Key::F, true) => { self.open_find(); out.touched = true; return true; }
                    (Key::F3, false) => self.next(m.shift, None),
                    (Key::Escape, false) => { self.find.open = false; return true; }
                    _ if ro => return false,
                    (Key::S, true) => { t.seal(); out.save = true; out.touched = true; return true; }
                    (Key::Z, true) => { if m.shift { t.redo() } else { t.undo() }; }
                    (Key::Y, true) => { t.redo(); }
                    (Key::Enter, false) => t.newline(),
                    (Key::Tab, false) => if m.shift { t.untab() } else { t.tab() },
                    (Key::Backspace, w) => t.backspace(w),
                    (Key::Delete, w) => t.delete(w),
                    _ => return false,
                }
            }
            _ => return false,
        }
        self.reveal = self.reveal.or(Some(false));
        out.touched = true;
        true
    }
}

/// How far a view scrolled to `y` is scrolled when it still shows the same lines.
fn shifted(y: f64, shifts: &[Shift]) -> f64 {
    let top = (y / ROW as f64) as usize;
    let mut by = 0i64;
    for s in shifts { if s.at + s.old <= top { by += s.new as i64 - s.old as i64; } else if s.at < top { by -= (top - s.at).saturating_sub(s.new) as i64; } }
    (y + by as f64 * ROW as f64).max(0.0)
}

/// A scroll bar in `track`: moves `at` (0..=`max`; `page` of it is on screen). Gives back its thumb and how strongly to draw it.
fn bar(ui: &egui::Ui, id: Id, track: Rect, axis: usize, at: &mut f64, max: f64, page: f64, touched: &mut bool, clicked: &mut bool) -> Option<(Rect, f32)> {
    let len = track.size()[axis];
    if max <= 0.0 || len < 40.0 { return None; }
    let r = ui.interact(track, id, Sense::click_and_drag());
    *clicked |= r.clicked();
    let long = (len as f64 * page / (page + max)).max(30.0) as f32;
    let place = |at: f64| track.min[axis] + (at / max) as f32 * (len - long);
    let held = r.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
    if let Some(p) = r.interact_pointer_pos().filter(|_| held) {
        let off = p[axis] - place(at.clamp(0.0, max));
        // Where the thumb is held; beside it: its middle comes there.
        if ui.input(|i| i.pointer.primary_pressed()) { ui.data_mut(|d| d.insert_temp(id, if (0.0..long).contains(&off) { off } else { long / 2.0 })); }
        let grip = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(long / 2.0);
        *at = ((p[axis] - grip - track.min[axis]) / (len - long)).clamp(0.0, 1.0) as f64 * max;
        *touched = true;
    }
    let (mut a, mut b) = (track.min, track.max);
    a[axis] = place(at.clamp(0.0, max)); b[axis] = a[axis] + long;
    Some((Rect::from_min_max(a, b).shrink(2.0), if held { 0.26 } else if r.hovered() { 0.18 } else { 0.10 }))
}

/// The editor fills what is left of `ui`. `ro`: to read, select, copy and search only.
pub fn show(ui: &mut egui::Ui, e: &mut Editor, id: Id, ro: bool) -> Out {
    let (mut out, area, font) = (Out::default(), ui.available_rect_before_wrap(), FontId::monospace(SIZE));
    let ctx = ui.ctx().clone();
    let (cw, rh) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font)));
    let gutter = GUTTER.max((e.text.rows().ilog10() + 1) as f32 * cw + GAP + 8.0);
    if area.width() < gutter + 40.0 || area.height() < 2.0 * ROW { return out; }
    e.turn_to(id);
    ui.allocate_rect(area, Sense::hover());
    // (Read first: a click beside a widget takes its keyboard away.)
    let had = ctx.memory(|m| m.focused());
    let resp = ui.interact(area, id, Sense::click_and_drag());
    let view = Rect::from_min_max(pos2(area.left() + gutter, area.top()), area.max);
    let (was, version) = (e.text.sel, e.text.version);
    let page = [view.width() as f64, view.height() as f64];
    let limit = |e: &mut Editor| [(e.widest() as f64 * cw as f64 + 60.0 - page[0]).max(0.0), (e.text.rows() as f64 * ROW as f64 + 40.0 - page[1]).max(0.0)];
    let max = limit(e);
    // (What was put back may be further down than the text goes yet: a click counts from what is on screen.)
    for a in 0..2 { e.scroll[a] = e.scroll[a].min(max[a]); }
    let seen = e.scroll;
    let tracks = [Rect::from_min_max(pos2(view.left(), area.bottom() - BAR), pos2(area.right() - BAR, area.bottom())), Rect::from_min_max(pos2(area.right() - BAR, area.top()), area.max)];
    let (mut bars, mut on_bar) = ([None; 2], false);
    for a in 0..2 { bars[a] = bar(ui, id.with(("bar", a)), tracks[a], a, &mut e.scroll[a], max[a], page[a], &mut out.touched, &mut on_bar); }
    // A click on a bar leaves the keyboard where it was: here in the text, in `find_bar` in its box. (It ends what an IME was writing. A field outside the editor loses it, as by any click beside it.)
    if on_bar && had == Some(id) { resp.request_focus(); e.preedit.clear(); }
    let find_id = id.with("find-text");
    let find_rect = { let w = (area.width() - 2.0 * BAR).min(400.0); Rect::from_min_size(pos2(area.right() - BAR - 6.0 - w, area.top() + 6.0), vec2(w, 42.0)) };
    if e.find.open { ui.interact(find_rect, id.with("find"), Sense::click_and_drag()); }

    // The mouse.
    let (pressed, down, from, pos, shift, now, dt) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.press_origin(), i.pointer.interact_pos(), i.modifiers.shift, i.time, i.stable_dt.min(0.1)));
    if ui.rect_contains_pointer(area) {
        let d = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta));
        if d != egui::Vec2::ZERO { e.scroll[0] -= d.x as f64; e.scroll[1] -= d.y as f64; out.touched = true; }
    }
    let place = |e: &Editor, p: Pos2| {
        let row = (((p.y - area.top()) as f64 + e.scroll[1]) / ROW as f64).floor().max(0.0) as usize;
        if row >= e.text.rows() { return e.text.last(); }
        Pos { line: row, byte: e.text.lines[row].byte_near((((p.x - view.left()) as f64 + e.scroll[0]) / cw as f64) as f32) }
    };
    let around = |e: &Editor, p: Pos, n: u8| match n { 1 => (p, p), 2 => e.text.word_at(p), _ => (Pos { line: p.line, byte: 0 }, e.text.start(p.line + 1)) };
    if let Some(p) = from.or(pos).filter(|_| pressed && resp.hovered()) {
        if !resp.has_focus() { resp.request_focus(); ctx.request_repaint(); }
        if !e.preedit.is_empty() { e.preedit.clear(); ui.memory_mut(|m| m.interrupt_ime()); }
        let n = if p.x < view.left() - GAP / 2.0 { 3 } else if now - e.taps.1 < 0.4 && (p - e.taps.2).length() < 4.0 { e.taps.0 % 3 + 1 } else { 1 };
        e.taps = (n, now, p); e.drag = Some(p); out.touched = true;
        let at = place(e, p);
        e.took = if shift { (e.text.sel.anchor, e.text.sel.anchor) } else { around(e, at, n) };
        if shift { e.text.select(e.took.0, at); } else { e.text.select(e.took.0, e.took.1); }
    }
    if let (Some(was), Some(p)) = (e.drag, pos) {
        // Held outside: the text comes along, faster the farther away.
        let off = [p.x - p.x.clamp(view.left(), view.right() - BAR), p.y - p.y.clamp(view.top(), view.bottom() - BAR)];
        let pull = down && p != e.taps.2 && off != [0.0; 2];
        if pull { for a in 0..2 { e.scroll[a] = (e.scroll[a] + (off[a] * 12.0 * dt) as f64).clamp(0.0, max[a]); } ctx.request_repaint(); }
        if pull || p != was {
            e.drag = Some(p); out.touched = true;
            let at = place(e, p);
            let (r, took) = (around(e, at, e.taps.0), e.took);
            if at < took.0 { e.text.select(took.1, r.0); } else { e.text.select(took.0, r.1.max(took.1)); }
        }
    }
    if !down { e.drag = None; }

    // The keys: taken out of the input, so nobody else acts on them.
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
        ctx.data_mut(|d| d.insert_temp(focus_key(), id));
        let (keys, held) = ui.input_mut(|i| {
            let (keys, rest): (Vec<Event>, Vec<Event>) = std::mem::take(&mut i.events).into_iter().partition(|e| matches!(e, Event::Copy | Event::Cut | Event::Paste(_) | Event::Text(_) | Event::Ime(_) | Event::Key { pressed: true, .. }));
            i.events = rest; (keys, i.modifiers)
        });
        let (mut left, mut keys) = (vec![], keys.into_iter());
        while let Some(k) = keys.next() {
            if !e.event(&ctx, &k, held, ro, (page[1] / ROW as f64) as usize - 1, &mut out) { left.push(k); }
            // Ctrl+F: what was typed after it is the find box's.
            if e.find.grab { left.extend(keys); break; }
        }
        ui.input_mut(|i| i.events.extend(left));
    } else { e.preedit.clear(); }
    if e.find.open && ctx.memory(|m| m.has_focus(find_id)) {
        let ctrl = egui::Modifiers::CTRL;
        let (save, back, next, again) = ui.input_mut(|i| if i.modifiers.alt { (false, false, false, false) } else { (i.consume_key(ctrl, Key::S), i.consume_key(egui::Modifiers::SHIFT, Key::F3), i.consume_key(egui::Modifiers::NONE, Key::F3), i.consume_key(ctrl, Key::F)) });
        if save && !ro { e.text.seal(); out.save = true; }
        if back || next { e.next(back, None); }
        e.find.grab |= again;
        out.touched |= save || back || next || again;
    }

    let counting = e.find.open && e.count();

    // Where the text is.
    let max = limit(e);
    let head = e.text.sel.head;
    let col = e.text.lines[head.line].col(head.byte);
    if let Some(middle) = e.reveal.take() {
        let (y, x, above) = (head.line as f64 * ROW as f64, col as f64 * cw as f64, if e.find.open { 2.5 * ROW as f64 } else { 0.0 });
        let below = 2.0 * ROW as f64;
        let hidden = y < e.scroll[1] + above || y + below > e.scroll[1] + page[1];
        if hidden && middle { e.scroll[1] = y - page[1] / 2.0; } else if hidden { e.scroll[1] = if y < e.scroll[1] + above { y - above } else { y + below - page[1] }; }
        let room = (4.0 * cw as f64).min(page[0] / 4.0);
        if x < e.scroll[0] { e.scroll[0] = x - room; } else if x + room > e.scroll[0] + page[0] { e.scroll[0] = x + room - page[0]; }
    }
    // Whoever looks around while Claude writes the text again stays there.
    if let Some(b) = &mut e.back {
        if e.text.sel != was || e.text.version != version { b.sel = None; }
        if e.scroll != seen || e.text.sel != was || e.text.version != version { b.views.remove(&e.pane); } else if e.chase.is_some() { if let Some(v) = b.views.get_mut(&e.pane) { v.1 = true; } }
    }
    // (Only up and down, with some lines below; not against what the user does in this very frame.)
    if let Some(p) = e.chase.take().filter(|_| !out.touched) {
        let (y, row) = (p.line as f64 * ROW as f64, ROW as f64);
        if y < e.scroll[1] || y + 3.0 * row > e.scroll[1] + page[1] { e.scroll[1] = if y < e.scroll[1] || y > e.scroll[1] + 2.0 * page[1] { y - page[1] / 2.0 } else { y + 3.0 * row - page[1] }; }
    }
    for a in 0..2 { e.scroll[a] = e.scroll[a].clamp(0.0, max[a]); }
    if e.text.sel != was || e.text.version != version { e.moved = now; }
    out.edited = e.text.version != version;

    let ppp = ctx.pixels_per_point() as f64;
    let first = (e.scroll[1] / ROW as f64) as usize;
    let last = (((e.scroll[1] + page[1]) / ROW as f64) as usize).min(e.text.rows() - 1);
    let top = area.top() - (((e.scroll[1] - first as f64 * ROW as f64) * ppp).round() / ppp) as f32;
    let y_of = |row: usize| top + (row as i64 - first as i64) as f32 * ROW;
    let x_of = |col: usize| (view.left() as f64 + col as f64 * cw as f64 - e.scroll[0]) as f32;
    let cols = ((e.scroll[0] / cw as f64) as usize, ((e.scroll[0] + page[0]) / cw as f64) as usize + 1);
    if !e.text.lex_to(last, LEX_BUDGET) || counting { ctx.request_repaint(); }
    if e.toks.0 != e.text.version || e.toks.1.len() > 2000 { e.toks.1.clear(); e.toks.0 = e.text.version; }

    let active = resp.has_focus();
    let p = ui.painter_at(area);
    let text = ui.painter_at(Rect::from_min_max(pos2(view.left() - 2.0, view.top()), view.max));
    let q = (e.find.open && !e.find.q.is_empty()).then(|| e.query());
    let (a, b) = e.text.sel.span();
    e.drawn = (0, 0, 0.0);
    for row in first..=last {
        let (l, y) = (&e.text.lines[row], y_of(row));
        let mid = y + ((ROW - rh) / 2.0).round();
        p.text(pos2(area.left() + gutter - GAP, mid), egui::Align2::RIGHT_TOP, (row + 1).to_string(), font.clone(), NUMBER);
        e.drawn.0 += 1;
        let (from, col) = l.cover(cols.0);
        let to = l.cover(cols.1).0;
        let to = if to < l.text.len() { next_edge(&l.text, to) } else { to };
        // Only as far as the screen: a rectangle of a million pixels isn't drawn right.
        let mark = |x0: usize, x1: usize, more: f32, c: Color32| { let (x0, x1) = (x_of(x0.clamp(cols.0, cols.1)), x_of(x1.clamp(cols.0, cols.1)) + more); if x1 > x0 { text.rect_filled(Rect::from_min_max(pos2(x0, y), pos2(x1, y + ROW)), 0.0, c); } };
        if let Some(q) = &q {
            let mut at = floor(&l.text, from.saturating_sub(4 * q.exact.len()));
            while let Some(r) = q.find(&l.text, at).filter(|r| r.0 < to) { mark(l.col(r.0), l.col(r.1), 0.0, look::white(0.13)); at = r.1; }
        }
        if a != b && (a.line..=b.line).contains(&row) { mark(if row == a.line { l.col(a.byte) } else { 0 }, if row == b.line { l.col(b.byte) } else { l.cols as usize }, if row < b.line && l.cols as usize >= cols.0 { cw / 2.0 } else { 0.0 }, if active { SELECTED } else { SELECTED_OFF }); }
        if from >= l.text.len() { continue; }
        let known = e.toks.1.entry(row).or_insert_with(|| (l.st, vec![]));
        if known.1.is_empty() || known.0 != l.st { known.0 = l.st; if let Some(lang) = e.text.lang { lex(lang, &l.text, l.st, &mut known.1); } }
        line(ui, &text, l, &known.1, (from, col, to), &font, cw, &|c| pos2(x_of(c), mid), &mut e.drawn);
    }

    // Where Claude writes.
    for c in e.text.marks.iter().filter(|m| !m.lost && (first..=last).contains(&m.at.line)).map(|m| m.at) { let c = pos2(x_of(e.text.lines[c.line].col(c.byte)), y_of(c.line)); if view.expand(2.0).contains(c) { text.rect_filled(Rect::from_min_size(pos2(c.x - 1.0, c.y + 1.5), vec2(2.0, ROW - 3.0)), 0.0, *crate::ui::ACCENT); } }
    // The cursor, and what an IME writes there.
    let at = pos2(x_of(col), y_of(head.line));
    let caret = |x: f32| Rect::from_min_size(pos2(x - 1.0, at.y + 1.5), vec2(2.0, ROW - 3.0));
    if active && view.expand(2.0).contains(at) && (first..=last).contains(&head.line) {
        let mut x = at.x;
        if !e.preedit.is_empty() {
            let g = text.layout_no_wrap(e.preedit.clone(), font.clone(), *TEXT);
            let r = Rect::from_min_size(at, vec2(g.size().x, ROW));
            text.rect_filled(r, 0.0, PANEL2);
            text.galley(pos2(at.x, at.y + ((ROW - rh) / 2.0).round()), g, *TEXT);
            text.hline(r.x_range(), r.bottom() - 2.0, egui::Stroke::new(1.0, *TEXT));
            x = r.right();
        }
        if ui.input(|i| i.focused) && (look::blink(ui, area) || now - e.moved < 0.5) { text.rect_filled(caret(x), 0.0, Color32::WHITE); }
    }
    if !ro && ui.memory(|m| m.owns_ime_events(id)) {
        let to = ctx.layer_transform_to_global(ui.layer_id()).unwrap_or_default();
        ui.output_mut(|o| o.ime = Some(egui::output::IMEOutput { purpose: egui::IMEPurpose::Normal, rect: to * area, cursor_rect: to * caret(at.x), should_interrupt_composition: false }));
    }
    for (r, a) in bars.into_iter().flatten() { p.rect_filled(r, 3.0, look::white(a)); }
    if resp.hovered() { ctx.set_cursor_icon(egui::CursorIcon::Text); }
    if e.find.open { find_bar(ui, e, id, find_id, find_rect, on_bar && had == Some(find_id), &mut out); }
    out
}

/// The part `from..to` (bytes; `from` is at cell `col`) of a line. What fills its cells exactly goes out in runs; the rest letter by letter, each at its cell.
fn line(ui: &egui::Ui, p: &egui::Painter, l: &Line, toks: &Toks, (from, mut col, to): (usize, usize, usize), font: &FontId, cw: f32, at: &dyn Fn(usize) -> Pos2, drawn: &mut (usize, usize, f32)) {
    let t = l.text.as_str();
    let color = |i: usize| toks.get(toks.partition_point(|k| k.0 <= i)).map_or(Tok::Text, |k| k.1).color();
    let mut i = from;
    while i < to {
        let (start, begin) = (i, col);
        if l.plain { (i, col) = (to, col + to - i); } else {
            // One lookup of the font for the letters a run may hold: ASCII always fits.
            while i < to {
                let c = t[i..].chars().next().unwrap_or(' ');
                let fits = (' '..='~').contains(&c) || (!hidden(c) && !joins(c) && (('\u{a1}'..'\u{590}').contains(&c) || ('\u{2010}'..'\u{2c00}').contains(&c)) && cells(c, 0) == 1 && ui.fonts_mut(|f| f.has_glyph(font, c) && (f.glyph_width(font, c) - cw).abs() < 0.01));
                if !fits || next_edge(t, i) != i + c.len_utf8() { break; }
                (i, col) = (i + c.len_utf8(), col + 1);
            }
        }
        if i > start {
            let run = &t[start..i];
            if run.trim_matches(' ').is_empty() { continue; }
            let mut job = egui::text::LayoutJob::default();
            job.wrap = egui::text::TextWrapping::no_max_width();
            let mut k = start;
            while k < i {
                let end = toks.get(toks.partition_point(|x| x.0 <= k)).map_or(i, |x| x.0.min(i));
                job.append(&t[k..end], 0.0, egui::TextFormat::simple(font.clone(), color(k)));
                k = end;
            }
            let g = ui.fonts_mut(|f| f.layout_job(job));
            drawn.1 += run.len(); drawn.2 = drawn.2.max(at(begin).x + g.size().x);
            p.galley(at(begin), g, *TEXT);
            continue;
        }
        let c = t[i..].chars().next().unwrap_or(' ');
        (i, col) = l.step(i, col);
        if hidden(c) { p.circle_filled(at(begin) + vec2(cw / 2.0, ROW / 2.0 - 2.0), 3.0, crate::ui::BAD); } else if c != '\t' { p.text(at(begin), egui::Align2::LEFT_TOP, &t[start..i], font.clone(), color(start)); drawn.1 += i - start; }
    }
}

/// `keep`: its box had the keyboard and must not lose it to this frame's click.
fn find_bar(ui: &mut egui::Ui, e: &mut Editor, id: Id, box_id: Id, rect: Rect, keep: bool, out: &mut Out) {
    let ctx = ui.ctx().clone();
    ui.painter().rect(rect, 8.0, PANEL2, egui::Stroke::new(1.0, crate::ui::LINE2), egui::StrokeKind::Inside);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 5.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    ui.spacing_mut().item_spacing.x = 4.0;
    if std::mem::take(&mut e.find.grab) {
        ctx.memory_mut(|m| m.request_focus(box_id));
        let mut st = egui::text_edit::TextEditState::load(&ctx, box_id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(e.find.q.chars().count()))));
        st.store(&ctx, box_id);
        ctx.request_repaint();
    }
    let (enter, esc, shift) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape), i.modifiers.shift));
    let r = ui.add(egui::TextEdit::singleline(&mut e.find.q).id(box_id).font(FontId::monospace(13.0)).hint_text("Find").desired_width((rect.width() - 240.0).max(40.0)));
    if r.changed() { e.next(false, Some(e.find.from)); }
    if keep || (r.clicked_elsewhere() && ui.rect_contains_pointer(rect)) { r.request_focus(); }
    let mut step = (r.lost_focus() && enter).then_some(shift);
    if step.is_some() { r.request_focus(); }
    let mut close = r.lost_focus() && esc;
    let (n, more) = (e.find.hits.len(), if e.find.hits.len() >= MAX_HITS { "+" } else { "" });
    let nth = e.find.hits.binary_search(&e.text.sel.span().0).ok().filter(|_| !e.text.sel.empty());
    let say = match nth { _ if e.find.q.is_empty() => String::new(), _ if n == 0 && e.find.line != usize::MAX => "…".into(), _ if n == 0 => "No results".into(), Some(i) => format!("{} of {n}{more}", i + 1), None => format!("{n}{more} found") };
    ui.add_sized(vec2(92.0, 30.0), egui::Label::new(egui::RichText::new(say).size(12.0).color(crate::ui::DIM)).selectable(false));
    if look::seg_item(&mut ui, "Aa", e.find.case, None).on_hover_text("Match case").clicked() { e.find.case = !e.find.case; e.next(false, Some(e.find.from)); r.request_focus(); }
    if look::chevron_button(&mut ui, -1, n > 0).on_hover_text("Previous (Shift+Enter)").clicked() { step = Some(true); }
    if look::chevron_button(&mut ui, 1, n > 0).on_hover_text("Next (Enter)").clicked() { step = Some(false); }
    if look::button(&mut ui, "✕", look::Btn::Ghost, true).on_hover_text("Close (Esc)").clicked() { close = true; }
    if let Some(back) = step { e.next(back, None); }
    if close { e.find.open = false; ctx.memory_mut(|m| m.request_focus(id)); }
    // (What it did shows in the next frame.)
    if r.changed() || step.is_some() || close || e.reveal.is_some() { out.touched = true; ctx.request_repaint(); }
}

/// An editor in a context of its own, without a window: the tests and the bench.
struct Rig { ctx: egui::Context, e: Editor, size: egui::Vec2, ro: bool, mods: egui::Modifiers, out: Out, copied: Option<String>, ime: Option<egui::output::IMEOutput>, tess: bool, /** What else is in each frame: called before the editor and (true) after it. */ around: Option<Box<dyn FnMut(&mut egui::Ui, bool)>> }
impl Rig {
    fn new(path: &str, raw: &str) -> Rig {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); }
        ctx.set_fonts(fonts);
        let e = Editor::new(path, Arc::new(Disk { hash: 0, raw: raw.into(), enc: crate::backend::files::Enc::Utf8 }));
        let mut r = Rig { ctx, e, size: vec2(800.0, 600.0), ro: false, mods: egui::Modifiers::NONE, out: Out::default(), copied: None, ime: None, tess: false, around: None };
        r.frame(vec![]); r
    }
    fn id() -> Id { Id::unique("editor-rig") }
    fn frame(&mut self, mut events: Vec<Event>) -> std::time::Duration {
        events.insert(0, Event::ModifiersChanged(self.mods));
        let s = std::time::Instant::now();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)), events, ..Default::default() };
        let (e, ro, around, mut out) = (&mut self.e, self.ro, &mut self.around, Out::default());
        let mut fo = self.ctx.clone().run_ui(input, |ui| { if let Some(f) = around { f(ui, false); } let o = show(ui, e, Rig::id(), ro); out = Out { save: out.save | o.save, edited: out.edited | o.edited, touched: out.touched | o.touched }; if let Some(f) = around { f(ui, true); } });
        fo.textures_delta.clear();
        self.out = out; self.ime = fo.platform_output.ime;
        for c in &fo.platform_output.commands { if let egui::OutputCommand::CopyText(t) = c { self.copied = Some(t.clone()); } }
        if self.tess { std::hint::black_box(self.ctx.tessellate(fo.shapes, fo.pixels_per_point)); }
        s.elapsed()
    }
    fn button(at: Pos2, pressed: bool) -> Event { Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() } }
    fn click(&mut self, at: Pos2) { self.frame(vec![Event::PointerMoved(at)]); self.frame(vec![Rig::button(at, true)]); self.frame(vec![Rig::button(at, false)]); }
    fn key(&mut self, key: Key, m: egui::Modifiers) -> std::time::Duration { self.mods = m; let t = self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: m }]); self.mods = egui::Modifiers::NONE; t }
    fn wheel(&mut self, d: egui::Vec2) -> std::time::Duration { self.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: d, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]) }
}
/// `--bench`: the slowest frame, with tessellation, of a file of 20,000 lines.
pub fn bench() {
    let raw: String = (0..20_000).map(|i| match i % 5 { 0 => format!("fn step_{i}(items: &[Item], at: usize) -> Option<Row> {{\n"), 1 => format!("    let key = (items[at].kind, \"name {i}\"); // the {i}th\n"), 2 => "    if at >= items.len() { return None; }\n".into(), 3 => "    Some(Row { id: 1, label: key.1.into(), when: 0.5 })\n".into(), _ => "}\n".into() }).collect();
    let mut r = Rig::new("a.rs", &raw);
    (r.size, r.tess) = (vec2(1400.0, 1000.0), true);
    let (mid, ctrl) = (pos2(700.0, 500.0), egui::Modifiers { ctrl: true, command: true, ..Default::default() });
    r.click(mid);
    let say = |what: &str, n: usize, f: &mut dyn FnMut(usize) -> std::time::Duration| { let mut t: Vec<_> = (0..n).map(f).collect(); t.sort(); println!("editor, 20,000 lines, {what}: worst frame {:?}, middle {:?}", t[n - 1], t[n / 2]); };
    say("scroll", 120, &mut |_| r.wheel(vec2(0.0, -300.0)));
    say("jump to the end", 6, &mut |i| r.key(if i == 0 { Key::End } else { Key::F12 }, ctrl));
    r.key(Key::Home, ctrl);
    say("type", 60, &mut |_| r.frame(vec![Event::Text("x".into())]));
    r.key(Key::F, ctrl); r.frame(vec![Event::Text("items".into())]); r.click(mid);
    say("type with find open", 60, &mut |_| r.frame(vec![Event::Text("x".into())]));
    super::code_view::bench();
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

    /// All that can be told apart about a text, but for its version and what its colours still have to look at.
    fn all(t: &Text) -> String { format!("{:?}", (t.lines.iter().map(|l| (&l.text, l.eol, l.plain, l.cols, &l.marks)).collect::<Vec<_>>(), t.sel, t.goal, t.len, t.dirty, &t.undo, &t.redo, t.heavy, t.sealed, t.usual, &t.unit, &t.base)) }
    fn states(t: &mut Text) { t.lex_to(usize::MAX, usize::MAX); let mut st = St::default(); for l in &t.lines { assert_eq!(l.st, st); st = lex(t.lang.unwrap(), &l.text, st, &mut vec![]); } }
    /// Many changes at once (`put_all`) are what they are one by one, and a reload worked out elsewhere (`Fresh`) is the reload, whatever the cursor does meanwhile.
    #[test]
    fn at_once_or_elsewhere_it_is_the_same() {
        let mut seed = 5u64;
        let mut rnd = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n.max(1) as u64) as usize };
        const BITS: [&str; 12] = ["a\n", "b\r\n", "\r", "/*\n", "*/ c\n", "é\n", "}\n", "\n", "fn x\n", "    y\n", "\"", "日 z\r\n"];
        let (mut many, mut odd) = (0, 0);
        for _ in 0..400 {
            let first: String = (0..rnd(60)).map(|_| BITS[rnd(12)]).collect();
            let mut t = text(&first);
            for _ in 0..6 {
                for _ in 0..rnd(4) { let l = rnd(t.rows()); let at = t.clamp(p(l, rnd(4))); t.select(at, at); match rnd(4) { 0 => t.type_text("\r"), 1 => t.newline(), 2 => t.delete(false), _ => t.type_text("q") } }
                t.lex_to(rnd(t.rows()), usize::MAX);
                let new: String = t.lines.iter().map(|l| match rnd(6) { 0 => String::new(), 1 => BITS[rnd(12)].to_string(), 2 => format!("{}{}{}", l.text, l.eol.s(), BITS[rnd(12)]), _ => format!("{}{}", l.text, l.eol.s()) }).collect();
                let (to, snap, was) = (disk(&new), t.snap(), t.clone());
                assert_eq!(snap.disk().raw, t.raw()); odd += snap.odd.len();
                let f = Fresh::new("a.rs", snap, to.clone(), t.lexed()); assert!(f.fits(&t.snap(), &to));
                let (a, b) = (t.clamp(p(rnd(99), rnd(9))), t.clamp(p(rnd(99), rnd(9)))); t.select(a, b);
                let mut u = t.clone();
                assert_eq!(t.reload("a.rs", to.clone()), u.adopt(f, to)); assert_eq!(all(&t), all(&u)); assert_eq!(t.raw(), new); states(&mut u);
                // One by one.
                if t.raw() != was.raw() {
                    let (g, mut o) = (t.undo.back().unwrap().clone(), was.clone());
                    many += (g.changes.iter().filter(|c| c.old.len() != 1 || c.new.len() != 1).count() > 3) as usize;
                    let lines = |t: &Text| format!("{:?}", (t.lines.iter().map(|l| (&l.text, l.eol, l.plain, l.cols)).collect::<Vec<_>>(), t.len));
                    for c in &g.changes { assert_eq!(o.splice(c.at, end_of(c.at, &c.old), c.new.clone()).old, c.old); } assert_eq!(lines(&o), lines(&t));
                    t.undo(); assert_eq!(lines(&t), lines(&was)); assert_eq!(t.sel, g.before); states(&mut t.clone()); t.redo(); assert_eq!(lines(&t), lines(&o)); assert_eq!(t.sel, g.after); states(&mut t.clone());
                }
            }
            while t.undo() {} assert_eq!(t.raw(), first); while t.redo() {} states(&mut t);
        }
        assert!(many > 300 && odd > 30, "{many} {odd}");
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
    const CTRL: egui::Modifiers = egui::Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };
    const SHIFT: egui::Modifiers = egui::Modifiers { shift: true, ..egui::Modifiers::NONE };
    const NONE: egui::Modifiers = egui::Modifiers::NONE;
    /// Where the letter at (line, cell) is, in a view that isn't scrolled.
    fn spot(r: &Rig, line: usize, cell: f32) -> Pos2 { let cw = r.ctx.fonts_mut(|f| f.glyph_width(&FontId::monospace(SIZE), '0')); pos2(GUTTER + cell * cw, (line as f32 + 0.5) * ROW) }
    fn typed(r: &mut Rig, s: &str) { r.frame(vec![Event::Text(s.into())]); }

    #[test]
    fn keys_type_copy_and_save() {
        let mut r = Rig::new("a.rs", "one\ntwo\n");
        typed(&mut r, "x"); assert_eq!((r.e.text.raw().as_str(), r.out), ("one\ntwo\n", Out::default()), "no keyboard before the click");
        let at = spot(&r, 1, 3.0); r.click(at); assert!(focused(&r.ctx)); assert_eq!(r.e.text.sel, Sel::at(p(1, 3)));
        typed(&mut r, "j/k"); assert_eq!((r.e.text.line(1), r.out), ("twoj/k", Out { save: false, edited: true, touched: true }));
        r.mods = egui::Modifiers::ALT; typed(&mut r, "q"); r.mods = NONE; assert_eq!(r.e.text.line(1), "twoj/k", "Alt+q is no q");
        r.key(Key::S, egui::Modifiers { alt: true, ..CTRL }); assert!(!r.out.save, "AltGr+S is a letter"); r.key(Key::S, CTRL); assert!(r.out.save && !r.out.edited);
        r.key(Key::Enter, NONE); r.key(Key::Tab, NONE); assert_eq!(r.e.text.line(2), "    "); r.key(Key::Escape, NONE); assert!(focused(&r.ctx), "Tab and Esc keep the keyboard"); r.key(Key::Tab, SHIFT); r.key(Key::Backspace, NONE); assert_eq!(r.e.text.sel.head, p(1, 6));
        r.key(Key::Z, CTRL); r.key(Key::Y, CTRL); assert_eq!(r.e.text.raw(), "one\ntwoj/k\n");
        r.key(Key::ArrowUp, NONE); assert_eq!(r.e.text.sel.head, p(0, 3)); r.frame(vec![Event::Copy]); assert_eq!(r.copied.as_deref(), Some("one\n"), "nothing selected: the line");
        r.frame(vec![Event::Paste("one\r\n".into())]); assert_eq!((r.e.text.raw().as_str(), r.e.text.sel.head), ("one\none\ntwoj/k\n", p(1, 3)), "back above");
        r.key(Key::Home, SHIFT); r.frame(vec![Event::Cut]); assert_eq!((r.copied.as_deref(), r.e.text.line(1)), (Some("one"), "")); r.frame(vec![Event::Paste("one\n".into())]); assert_eq!(r.e.text.line(1), "one");
        let was = r.e.text.raw(); r.ro = true;
        typed(&mut r, "x"); r.key(Key::Delete, NONE); r.key(Key::Z, CTRL); r.key(Key::S, CTRL); assert!(!r.out.save); r.key(Key::A, CTRL); r.frame(vec![Event::Cut]); assert_eq!((r.e.text.raw(), r.copied.clone()), (was.clone(), Some(was)), "to read only");
    }
    #[test]
    fn the_mouse_selects_letters_words_and_lines() {
        let mut r = Rig::new("a.rs", &"one two three\n".repeat(100));
        let (a, b) = (spot(&r, 1, 4.0), spot(&r, 2, 7.0));
        r.click(a); r.frame(vec![Rig::button(a, true)]); r.frame(vec![Rig::button(a, false)]); assert_eq!(r.e.text.selected(), "two");
        r.frame(vec![Rig::button(a, true)]); assert_eq!(r.e.text.selected(), "one two three\n"); r.frame(vec![Rig::button(a, false)]);
        r.click(pos2(20.0, a.y)); assert_eq!(r.e.text.selected(), "one two three\n", "a click on the number");
        r.click(pos2(400.0, 300.0)); r.frame(vec![Event::PointerMoved(a)]); r.frame(vec![Rig::button(a, true)]); r.frame(vec![Event::PointerMoved(b)]); assert_eq!(r.e.text.sel, Sel { anchor: p(1, 4), head: p(2, 7) }); assert!(r.out.touched);
        for _ in 0..20 { r.frame(vec![Event::PointerMoved(pos2(200.0, 900.0))]); }
        assert!(r.e.scroll[1] > 100.0 && r.e.text.sel.head.line > 30, "held below the text it scrolls: {:?}", r.e.scroll);
        r.frame(vec![Rig::button(pos2(200.0, 900.0), false)]); let y = r.e.scroll[1]; r.frame(vec![Event::PointerMoved(pos2(200.0, 950.0))]); assert_eq!(r.e.scroll[1], y);
    }
    #[test]
    fn only_what_is_on_screen_is_laid_out() {
        let mut r = Rig::new("a.rs", &format!("{}\n", "let a = 1; ".repeat(4)).repeat(20_000));
        let rows = (r.size.y / ROW) as usize + 2;
        r.click(pos2(300.0, 300.0)); assert!((20..=rows).contains(&r.e.drawn.0) && r.e.drawn.1 < rows * 44, "{:?}", r.e.drawn);
        r.wheel(vec2(0.0, -500.0)); assert!(r.out.touched); for _ in 0..30 { r.frame(vec![]); } assert!((r.e.scroll[1] - 500.0).abs() < 1.0, "{:?}", r.e.scroll); assert!(!r.out.touched, "nothing moves any more");
        r.key(Key::End, CTRL); assert!(r.e.scroll[1] > 419_000.0 && r.e.drawn.0 <= rows, "{:?}", r.e.scroll);
        // One line of 1 MB, plain and not.
        for raw in ["abc de ".repeat(150_000), "é日 a\t".repeat(130_000)] {
            let mut r = Rig::new("a.rs", &raw); let cells = 800.0 / 8.0;
            r.click(pos2(300.0, 10.0)); assert!(r.e.drawn.1 as f32 <= cells * 3.0, "{:?}", r.e.drawn);
            r.key(Key::End, NONE); typed(&mut r, "x"); assert!(r.e.scroll[0] > 1e6 && r.e.drawn.1 > 10 && r.e.drawn.1 as f32 <= cells * 3.0, "{:?} {:?}", r.e.scroll, r.e.drawn); assert!(r.e.text.line(0).ends_with('x'));
        }
    }
    #[test]
    fn letters_sit_on_the_grid() {
        let mut r = Rig::new("a.rs", &"let x = 12; ".repeat(17)[..200]);
        r.size.x = 2400.0; r.frame(vec![]);
        let end = spot(&r, 0, 200.0).x; assert!((r.e.drawn.2 - end).abs() < 1.0, "{} is not {end}", r.e.drawn.2);
        let mut r = Rig::new("a.rs", "日本\tx\u{200b}y"); let at = spot(&r, 0, 8.0); r.click(at); assert_eq!(r.e.text.sel.head, p(0, 7), "after two wide letters and a tab"); assert_eq!(r.e.drawn.1, 8, "a hidden letter is a dot");
    }
    #[test]
    fn an_ime_writes_at_the_cursor() {
        let mut r = Rig::new("a.rs", "ab"); let at = spot(&r, 0, 1.0); r.click(at); r.frame(vec![]);
        let x = r.ime.expect("the IME is on").cursor_rect.center().x; assert!((x - at.x).abs() < 1.0, "{x}");
        let pre = |s: &str| Event::Ime(ImeEvent::Preedit { text: s.into(), active_range_chars: None });
        r.frame(vec![pre("に")]); assert_eq!((r.e.preedit.as_str(), r.e.text.raw().as_str(), r.out.edited), ("に", "ab", false));
        r.frame(vec![pre(""), Event::Ime(ImeEvent::Commit("日".into()))]); assert_eq!((r.e.preedit.as_str(), r.e.text.raw().as_str()), ("", "a日b"));
        r.ro = true; r.frame(vec![]); assert!(r.ime.is_none(), "nothing to type in");
    }
    #[test]
    fn find_by_keys() {
        let mut r = Rig::new("a.rs", &"one two\n".repeat(300)); r.click(pos2(300.0, 5.0)); r.key(Key::Home, NONE);
        r.key(Key::F, CTRL); assert!(!focused(&r.ctx) && r.ctx.text_edit_focused()); typed(&mut r, "TWO"); r.frame(vec![]);
        assert_eq!((r.e.text.sel, r.e.find.hits.len(), r.e.text.dirty()), (Sel { anchor: p(0, 4), head: p(0, 7) }, 300, false));
        r.key(Key::Enter, NONE); r.key(Key::Enter, NONE); assert_eq!(r.e.text.sel.head, p(2, 7)); r.key(Key::Enter, SHIFT); assert_eq!(r.e.text.sel.head, p(1, 7)); assert!(r.ctx.text_edit_focused(), "Enter stays in the box");
        for _ in 0..3 { r.key(Key::F3, SHIFT); } r.frame(vec![]); assert_eq!(r.e.text.sel.head, p(298, 7), "round the start"); assert!(r.e.scroll[1] > 5000.0);
        r.key(Key::S, CTRL); assert!(r.out.save); r.key(Key::Escape, NONE); r.frame(vec![]); assert!(!r.e.find.open && focused(&r.ctx), "Esc: back in the text");
        // Ctrl+F and the first letters in one frame.
        r.mods = CTRL; r.frame(vec![Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: CTRL }, Event::Text("one".into())]); r.mods = NONE; r.frame(vec![]); assert_eq!((r.e.find.q.as_str(), r.e.text.dirty()), ("one", false));
    }
    /// Every line another: one change, and still the cursor stays with its line and undo and redo give the very same text, line ends too.
    #[test]
    fn a_long_stretch_of_changed_lines_is_one_change() {
        let eol = |i: usize| if i % 7 == 0 { "\r\n" } else { "\n" };
        for (end, same, n) in [("last", 0, LONG), ("", 0, LONG), ("last", 5, LONG), ("", 5, LONG), ("last", 0, MANY), ("", 0, MANY), ("last", 5, MANY), ("", 5, MANY)] {
            let n = n + 500;
            let old: String = (0..n).map(|i| format!("line é {i}{}", eol(i))).collect::<String>() + end;
            // (The first and the last lines stay as they were; line 700 gets another line end, too.)
            let new: String = (0..n).map(|i| if i < same || i >= n - same { format!("line é {i}{}", eol(i)) } else { format!("// line é {i}{}", if i == 700 { "\r\n" } else { eol(i) }) }).collect::<String>() + if end.is_empty() || same > 0 { end } else { "// last" };
            let mut t = Text::new("a.rs", disk(&old)); t.lex_to(n, usize::MAX);
            t.select(Pos { line: 600, byte: 4 }, Pos { line: 650, byte: 5 }); let was = t.sel;
            let shifts = t.reload("a.rs", disk(&new));
            assert_eq!((t.raw(), shifts.len(), t.undo.back().unwrap().changes.len()), (new.clone(), 0, 1), "{end:?} {same}");
            assert_eq!(t.sel, Sel { anchor: Pos { line: 600, byte: 7 }, head: Pos { line: 650, byte: 8 } });
            for _ in 0..2 {
                assert!(t.undo()); assert_eq!((t.raw(), t.sel, t.len), (old.clone(), was, old.len())); assert!(t.dirty());
                assert!(t.redo()); assert_eq!((t.raw(), t.dirty(), t.len), (new.clone(), false, new.len()));
            }
        }
    }
    /// Long lines that differ in a letter stay as light in undo as they are: else a few reloads would push out what was typed before.
    #[test]
    fn long_lines_that_differ_a_little_keep_undo_light() {
        let raw = |c: char| format!("{}{c}\n", "x".repeat(5000)).repeat(LONG + 200);
        let mut t = Text::new("a.rs", disk(&raw('a'))); t.type_text("mine ");
        let mine = t.raw(); for c in "bcdefghi".chars() { t.reload("a.rs", disk(&raw(c))); }
        assert!(t.heavy < 2 << 20, "{}", t.heavy); for _ in 0..8 { assert!(t.undo()); } assert_eq!(t.raw(), mine); assert!(t.undo()); assert_eq!(t.raw(), raw('a'));
    }
    /// So many lines that they are written over in place: more, fewer or as many as there were, from the middle of a line to the middle of another.
    #[test]
    fn a_piece_of_very_many_lines() {
        let lines = |what: &str, n: usize| (0..n).map(|i| format!("{what} é {i}{}", if i % 5 == 0 { "\r\n" } else { "\n" })).collect::<String>();
        for (old, new) in [(3, MANY + 50), (MANY + 50, MANY + 9), (MANY + 9, MANY + 50), (MANY + 50, 2), (MANY + 50, MANY + 50)] {
            for (from, to) in [("", ""), ("head ", " tail"), ("above\nhead ", " tail\nbelow"), ("", "\nbelow\r\n")] {
                let (was, piece) = (format!("{from}{}{to}", lines("old", old)), format!("{}x", lines("new", new)));
                let mut t = Text::new("a.rs", disk(&was));
                let at = pieces(from); let a = Pos { line: at.len() - 1, byte: at.last().unwrap().0.len() };
                let b = Pos { line: a.line + old, byte: 0 };
                t.select(a, b); let sel = t.sel; t.replace(Kind::Other, a, b, &piece);
                let now = format!("{from}{piece}{to}");
                let same = |t: &Text, raw: &str| { let n = Text::new("a.rs", disk(raw)); assert!(t.raw() == raw && t.len == raw.len(), "{old} {new} {from:?}"); assert!(t.lines.len() == n.lines.len() && t.lines.iter().zip(&n.lines).all(|(a, b)| (&a.text, a.eol, a.plain, a.cols) == (&b.text, b.eol, b.plain, b.cols))); };
                same(&t, &now); assert!(t.undo()); same(&t, &was); assert_eq!((t.sel, t.dirty()), (sel, false)); assert!(t.redo()); same(&t, &now);
            }
        }
    }
    #[test]
    fn a_reload_keeps_what_is_on_screen() {
        let raw: String = (0..200).map(|i| format!("line {i}\n")).collect();
        let mut r = Rig::new("a.rs", &raw); r.e.scroll[1] = 100.0 * ROW as f64 + 5.0; r.frame(vec![]);
        r.e.reload("a.rs", disk(&raw.replace("line 3\n", "line 3\nnew\nnew\n").replace("line 150\n", ""))); assert_eq!(r.e.scroll[1], 102.0 * ROW as f64 + 5.0);
    }
    /// What the review of the widget found.
    #[test]
    fn find_after_the_text_got_shorter() {
        let mut r = Rig::new("a.rs", &"one\n".repeat(300)); let at = spot(&r, 20, 1.0); r.click(at); r.key(Key::F, CTRL); r.frame(vec![]); r.click(at); r.key(Key::A, CTRL); typed(&mut r, "é one");
        let b = pos2(800.0 - 16.0 - 400.0 + 40.0, 27.0); r.click(b); typed(&mut r, "o"); assert_eq!(r.e.text.selected(), "o");
    }
    /// Open the find bar on `one` in a file of 300 lines of it.
    fn finding() -> Rig { let mut r = Rig::new("a.rs", &"one\n".repeat(300)); let at = spot(&r, 2, 1.0); r.click(at); r.key(Key::F, CTRL); typed(&mut r, "one"); r.frame(vec![]); r }
    const BAR_AT: Pos2 = pos2(795.0, 400.0);
    #[test]
    fn bars_leave_the_keyboard_where_it_was() {
        let mut r = Rig::new("a.rs", &"one\n".repeat(300)); r.click(BAR_AT); r.frame(vec![]); assert!(r.e.scroll[1] > 1000.0 && !focused(&r.ctx), "nobody had it");
        r.e.scroll[1] = 0.0; let at = spot(&r, 2, 1.0); r.click(at); r.click(BAR_AT); r.frame(vec![]); assert!(r.e.scroll[1] > 1000.0 && focused(&r.ctx), "the text had it");
        let mut r = finding(); r.click(BAR_AT); r.frame(vec![]); assert!(r.e.scroll[1] > 1000.0 && r.ctx.text_edit_focused(), "the find box had it");
        typed(&mut r, "x"); assert_eq!((r.e.find.q.as_str(), r.e.text.dirty()), ("onex", false));
    }
    /// One file in two panes: each has its own scroll and mouse, and only the one with the keyboard ends what an IME writes.
    #[test]
    fn two_panes_show_one_text() {
        let mut r = Rig::new("a.rs", &"some words here\n".repeat(300)); let other = Id::unique("editor-rig-2");
        let mut frame = |r: &mut Rig, events: Vec<Event>| { let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))), events, ..Default::default() }; let e = &mut r.e;
            let mut o = r.ctx.clone().run_ui(input, |ui| for (id, x, h) in [(Rig::id(), 0.0, 600.0), (other, 500.0, 200.0)] { ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_size(pos2(x, 0.0), vec2(500.0, h))), |ui| show(ui, e, id, false)); }); o.textures_delta.clear(); };
        let (from, to) = (pos2(100.0, 50.0), pos2(150.0, 50.0));
        frame(&mut r, vec![Event::PointerMoved(from)]); frame(&mut r, vec![Rig::button(from, true)]); for _ in 0..20 { frame(&mut r, vec![Event::PointerMoved(to)]); }
        let (a, b) = r.e.text.sel.span(); assert!(a.line == b.line && a.line <= 2 && b.byte - a.byte >= 4 && b.byte < 15, "{a:?} {b:?}"); frame(&mut r, vec![Rig::button(to, false)]);
        frame(&mut r, vec![Event::Ime(ImeEvent::Preedit { text: "に".into(), active_range_chars: None })]); frame(&mut r, vec![]); assert_eq!(r.e.others[&Rig::id()].preedit, "に");
        frame(&mut r, vec![Event::PointerMoved(pos2(700.0, 100.0))]); for _ in 0..40 { frame(&mut r, vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -400.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]); } for _ in 0..30 { frame(&mut r, vec![]); }
        assert!((r.e.scroll[1] - (301.0 * ROW as f64 + 40.0 - 200.0)).abs() < 1.0, "the low pane gets to its end: {:?}", r.e.scroll); assert_eq!(r.e.others[&Rig::id()].scroll[1], 0.0);
        r.e.reload("a.rs", disk(&"some words here\n".repeat(299))); assert_eq!(r.e.others[&Rig::id()].scroll[1], 0.0);
    }
    #[test]
    fn a_bar_ends_what_an_ime_writes() {
        let mut r = Rig::new("a.rs", &"one\n".repeat(300)); let at = spot(&r, 2, 1.0); r.click(at); r.frame(vec![Event::Ime(ImeEvent::Preedit { text: "に".into(), active_range_chars: None })]); assert_eq!(r.e.preedit, "に");
        r.click(BAR_AT); r.frame(vec![]); assert_eq!((r.e.preedit.as_str(), r.e.text.dirty(), focused(&r.ctx)), ("", false, true));
    }
    #[test]
    fn the_find_bar_keeps_the_keyboard() {
        let mut r = finding(); let mut heads = std::collections::BTreeSet::new();
        // Every 4 px from the hits' count to its right edge: only the ✕ closes it.
        let mut shut = vec![];
        for x in (640..784).step_by(4) {
            r.click(pos2(x as f32, 27.0)); r.frame(vec![]);
            if r.e.find.open { assert!(r.ctx.text_edit_focused(), "{x}"); heads.insert(r.e.text.sel.head); } else { assert!(focused(&r.ctx), "{x}: back in the text"); shut.push(x); r = finding(); }
        }
        println!("closes at {shut:?}"); assert!(heads.len() > 2, "the arrows were among them");
        assert!(shut.len() >= 5 && shut[0] > 740 && shut.windows(2).all(|w| w[1] - w[0] == 4), "{shut:?}");
    }
    #[test]
    fn altgr_s_in_the_find_box_saves_nothing() {
        let mut r = finding(); r.key(Key::S, egui::Modifiers { alt: true, ..CTRL }); assert!(!r.out.save); r.key(Key::S, CTRL); assert!(r.out.save);
    }
    #[test]
    fn a_click_above_the_find_bar_is_not_its() {
        let mut r = finding();
        r.around = Some(Box::new(|ui, after| if after { egui::Area::new(Id::unique("a-dialog")).order(egui::Order::Foreground).fixed_pos(pos2(500.0, 0.0)).show(ui.ctx(), |ui| { ui.allocate_exact_size(vec2(300.0, 200.0), Sense::click()); }); }));
        r.frame(vec![]); r.frame(vec![]); r.click(pos2(660.0, 27.0)); r.frame(vec![]); assert!(r.e.find.open && !r.ctx.text_edit_focused());
    }
    #[test]
    fn php_in_a_quoted_string_and_open_quotes() {
        let v = toks("a.php", "<script>var a = '<?= $x ?>'; let b = 1;</script>"); assert!(v.iter().any(|x| x.0 == "let" && x.1 == Tok::Word), "{v:?}");
        // An open quote ends with its line, in every language that has such strings.
        for l in LANGS.iter().filter(|l| !l.r.quotes.is_empty() && !matches!(l.r.how, How::Html | How::Php | How::Md)) { for q in l.r.quotes.chars() {
            let st = lex(l, &format!("a = {q}x"), St::default(), &mut vec![]); assert_eq!(st, St::default(), "{} {q}", l.r.of);
        } }
        for path in ["a.php", "a.html"] { let v = toks(path, "<script>a = 'x\nlet b"); assert!(v.iter().any(|x| x.0 == "let" && x.1 == Tok::Word), "{path} {v:?}"); }
    }
    #[test]
    fn a_long_html_line_is_searched_once() {
        for l in ["<b> ".repeat(4900), "<b <?= $x ?>> ".repeat(1400), "<!-- <?= --> ".repeat(1500)] {
            SCANNED.with(|n| n.set(0)); lex(lang_of("a.php").unwrap(), &l, St::default(), &mut vec![]);
            let n = SCANNED.with(|n| n.get()); assert!(n <= l.len(), "{n} bytes for a line of {}: {}", l.len(), &l[..14]);
        }
    }

    /// The app's shortcuts (`Ui::shortcuts`, run before the editor as `Ui::draw` does) while the editor has the keyboard: in a process of its own whose
    /// home is a temporary folder, as `Backend` and `Ui` read the user's files.
    #[cfg(windows)]
    #[test]
    fn the_apps_shortcuts_leave_the_editor_alone() { crate::ui::in_a_home_of_its_own("ui::editor::tests::shortcuts_in_a_home_of_their_own"); }
    #[cfg(windows)]
    #[test]
    #[ignore = "started by the_apps_shortcuts_leave_the_editor_alone, with a home of its own"]
    fn shortcuts_in_a_home_of_their_own() {
        use crate::ui::{Sel, Ui};
        if crate::ui::own_home().is_none() { return; }
        crate::backend::PASSIVE.store(true, std::sync::atomic::Ordering::Relaxed);
        let app = std::rc::Rc::new(std::cell::RefCell::new(Ui::new(crate::backend::Backend::new(Arc::new(|| {})))));
        let mut r = Rig::new("a.rs", &"one\n".repeat(300)); let hook = app.clone();
        r.around = Some(Box::new(move |ui, after| { let mut a = hook.borrow_mut(); if after { a.text_focus_prev = ui.ctx().text_edit_focused(); } else { a.shortcuts(ui, &crate::backend::Snapshot::default()); } }));
        let open = |s: Sel| { let mut a = app.borrow_mut(); a.home.order = vec!["a".into(), "b".into()]; a.home.state().sel_chat = None; a.focus_search = false; a.select(s); };
        let shows = |s: &Sel| { let a = app.borrow(); a.panes.docked().iter().any(|&i| a.panes.views[i] == *s) };
        let went = || { let mut a = app.borrow_mut(); (a.focus_search, a.home.state().sel_chat.clone()) };
        let git = Sel::Git("D:\\Made up".into());
        let press = |r: &mut Rig, k: Key, t: &str| r.frame(vec![Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: NONE }, Event::Text(t.into())]);
        // Nobody has the keyboard: they are the app's.
        open(git.clone()); press(&mut r, Key::J, "j"); press(&mut r, Key::Slash, "/"); assert_eq!(went(), (true, Some("a".into())));
        r.key(Key::Escape, NONE); assert!(!shows(&git), "Esc closes the pane"); assert!(!r.e.text.dirty());
        // The editor has it.
        open(git.clone()); let at = spot(&r, 1, 0.0); r.click(at); assert!(focused(&r.ctx));
        press(&mut r, Key::J, "j"); press(&mut r, Key::K, "k"); press(&mut r, Key::Slash, "/"); assert_eq!((r.e.text.line(1), went()), ("jk/one", (false, None)));
        for _ in 0..3 { r.key(Key::Escape, NONE); } r.frame(vec![]); assert!(shows(&git) && focused(&r.ctx), "Esc goes nowhere");
        // The find box has it: Esc closes the bar, and only that.
        r.key(Key::F, CTRL); r.frame(vec![]); press(&mut r, Key::J, "j"); assert_eq!((r.e.find.q.as_str(), went()), ("j", (false, None)));
        r.key(Key::Escape, NONE); r.frame(vec![]); assert!(!r.e.find.open && shows(&git) && focused(&r.ctx));
        let was = r.e.text.raw(); r.key(Key::N, CTRL); assert!(app.borrow().panes.views.iter().any(|v| matches!(v, Sel::New(_))), "Ctrl+N stays the app's"); assert_eq!(r.e.text.raw(), was);
        println!("whole way: ok");
    }
}
