//! The Code tab of a chat: left the files it edited and the project's tree, right one of them whole, to type in (`editor.rs`). `Desk` holds the
//! open files (one text per file, whichever chat shows it) and what happens when a file changes on disk under unsaved text: both stay, side by
//! side, until the user picks one. No IO here: `backend/files.rs` reads, watches and saves. Also `live_box`, the chat feed's small live view.
use super::*;
use crate::backend::files::{tree_of, unsaved_file, Ask, Disk, Enc, Files, Got, Read, Saved, Tree, ELSEWHERE};
use crate::chat::{CallState, FileCall};
use crate::code::FileSum;
use editor::{Editor, Fresh, Snap, Text};
use std::collections::VecDeque;
use std::sync::Mutex;

/// View state kept between frames: per chat the file the user picked (none = Claude's) and which list shows, the open files, and how far the live
/// call has been typed out.
#[derive(Clone, Debug, Default)]
pub struct CodeUi { pick: HashMap<String, String>, project: HashSet<String>, typed: HashMap<String, Typed>, /** Folders of the tree that are open. */ unfolded: HashSet<String>,
    /// Chats whose low pane shows the lists although a clash needs their room.
    listed: HashSet<String>,
    /// A chat Claude gave a new id (`renamed`): the id its widgets were made with, and keep, so the keyboard and the scroll stay.
    ids: HashMap<String, String>,
    real: Arc<Mutex<Desk>>,
    /// Demo and public mode: made-up files, and nothing asks for the disk (`files` is None).
    fake: Option<(String, Arc<Mutex<Desk>>)>,
    files: Option<Arc<Files>> }

/// A text of the last run that was never saved, until its file has been read. `base` = the hash of what it was typed over (None: no file).
#[derive(Debug)]
struct Kept { text: Arc<Disk>, base: Option<u64> }
/// What the file holds now, while the user has unsaved text over something older. `disk` None = nothing that can be shown (`say`).
#[derive(Debug)]
struct Clash { disk: Option<Arc<Disk>>, there: bool, say: String, ed: Editor }
#[derive(Debug, Default)]
struct Doc { path: String, /** The disk may be asked for it: it isn't on another PC, or the user clicked "Open it" (`Desk::near`). */ yes: bool, ed: Option<Editor>, /** The text's base is a file, not "there is none". */ there: bool, /** Why there is no text to show. */ say: Option<String>, kept: Option<Kept>, clash: Option<Clash>,
    /// The editor of a file that is gone, for when it comes back: its undo steps and its scroll.
    was: Option<Editor>,
    /// What Claude is writing into the text right now, each call on top of those before it, and the calls that are over (they aren't put in again).
    live: Vec<Live>, over: VecDeque<String>,
    /// What the file holds now, while nobody can tell yet which of the calls are in it (`which`): it waits for their results, and the text stays as it
    /// was.
    aside: Option<Arc<Disk>>,
    /// One of the calls is `held` since just now, or no more: what was put aside is looked at again.
    look: bool,
    /// The text on its way to the disk, and whether Ctrl+S came again meanwhile.
    saving: Option<Arc<Disk>>, /** What the file held when that was sent off. */ wrote_over: Option<Arc<Disk>>, again: bool, err: Option<String>, /** Like `err`, but it stays until it is clicked away. */ told: Option<String>, seen: Option<Instant>,
    /// What is still to be done with the file, in order. The first one waits while a thread is `working` on what it needs; `ready` = what came back.
    todo: VecDeque<Todo>, working: bool, ready: Vec<Ready>, /** How often a thread was started for the first one. */ tries: u8,
    /// By the folder of a chat that shows it: when `Ask::Ours` was sent or answered, whether its answer is still to come, and the last one (`add_hint`).
    ours: HashMap<String, (Instant, bool, bool)> }
/// A call that isn't in the file yet, but in the text: `new` takes the place of `old` (a Write: of the whole file), as far as `put` bytes of it.
#[derive(Debug)]
struct Live { id: String, /** Its place in the text (`Text::mark`). */ key: u32, whole: bool, /** The line end `old` closes with stays below Claude's line, or the next line would hang on it. */ end: bool, old: String, new: String, put: usize,
    /// Claude wrote it to its end: only then the file may have it.
    done: bool, /** It can't have run yet, so the file hasn't got it (`FileCall::held`). */ held: bool, /** Its result came and was good. */ ok: bool, /** And the file was asked for once more (`Desk::anew`). */ asked: bool,
    /// And what is read from now on is newer than that: it has the call.
    sure: bool, /** The text that was looked at last was read then. */ read: bool, /** Since when it isn't open any more. */ shut: Option<Instant> }
impl Live {
    /// `text` (its lines ended by `\n`) with the first `to` bytes of the new one in it. None = what it replaces isn't there.
    fn put_in(&self, text: &str, to: usize) -> Option<String> { if self.whole { return Some(self.new[..to].into()); } let i = text.find(&self.old)?; Some([&text[..i], &self.new[..to], &text[i + self.old.len() - usize::from(self.end)..]].concat()) }
    /// `text` as the call leaves it.
    fn full(&self, text: &str) -> Option<String> { if self.whole { Some(self.new.clone()) } else { text.contains(&self.old).then(|| text.replacen(&self.old, &self.new, 1)) } }
    /// How far `new` may go in.
    fn all(&self) -> usize { self.new.len() - usize::from(self.end && self.new.ends_with('\n')) }
    fn put_to(&mut self, e: &mut Editor, to: usize) { if let Some(s) = self.new.get(self.put..to).filter(|s| !s.is_empty()) { if e.write_on(self.key, s) { self.put = to; } } if self.done && self.put == self.all() { e.landed(self.key); } }
}
/// What becomes of a call: it goes on, the file has it, it failed, or its place is gone from the file (it may come again).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End { Stay, In, Out, Drop }
fn lf(s: &str) -> String { s.replace("\r\n", "\n") }
/// The base with what the calls wrote so far, but for those the user wrote over.
fn with(live: &[Live], e: &Editor) -> String { live.iter().filter(|l| !e.text.lost(l.key)).fold(lf(&e.text.base().raw), |t, l| l.put_in(&t, l.put).unwrap_or(t)) }
/// So long after a call's good result its file may still be read (also when nobody knows how it ended); then what is known of the file counts.
const LAND: Duration = Duration::from_secs(15);
#[derive(Debug)]
enum Todo { /** With the calls the text has for sure: their results were heard before it was read. */ Read(Read, Vec<String>), /** "Take Claude's": the text that was on screen then, and whether it was clicked (else `tick` asked, as nothing was unsaved). */ Theirs(Option<Arc<Disk>>, bool), /** The last run's text, read when this one was typed in already. */ Late(Kept) }
/// What takes long in a big file: a text from what the disk holds, and `Editor::reload` (the text it is for, the new one, how far its colours go).
#[derive(Clone)]
enum Want { Open(Arc<Disk>), New(Snap, Arc<Disk>, usize) }
enum Ready { Open(Text), New(Fresh) }
impl std::fmt::Debug for Ready { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Ready") } }
/// Below this many bytes it is done at once. (And in a bigger file Claude's letters don't show before they land: each few of them go through the whole text.)
const BIG: usize = 256 << 10;
impl Want {
    fn size(&self) -> usize { match self { Want::Open(d) => d.raw.len(), Want::New(s, d, _) => if Arc::ptr_eq(s.disk(), d) { 0 } else { s.disk().raw.len() + d.raw.len() } } }
    fn work(self, path: &str) -> Ready { match self { Want::Open(d) => Ready::Open(Text::new(path, d)), Want::New(s, d, lexed) => Ready::New(Fresh::new(path, s, d, lexed)) } }
    fn is(&self, r: &Ready) -> bool { match (self, r) { (Want::Open(d), Ready::Open(t)) => Arc::ptr_eq(t.base(), d), (Want::New(s, d, _), Ready::New(f)) => f.fits(s, d), _ => false } }
}
/// `Editor::new` and `Editor::reload`, from `ready` if a thread has done the work. (If not they do it now: that is only slower.)
fn opened(ready: &mut Vec<Ready>, path: &str, disk: Arc<Disk>) -> Editor {
    let i = ready.iter().position(|r| Want::Open(disk.clone()).is(r));
    match i.map(|i| ready.swap_remove(i)) { Some(Ready::Open(t)) => Editor::of(t), _ => Editor::new(path, disk) }
}
fn renewed(ready: &mut Vec<Ready>, e: &mut Editor, path: &str, disk: Arc<Disk>) {
    let i = if ready.is_empty() { None } else { let w = Want::New(e.text.snap(), disk.clone(), 0); ready.iter().position(|r| w.is(r)) };
    match i.map(|i| ready.swap_remove(i)) { Some(Ready::New(f)) => e.adopt(f, disk), _ => e.reload(path, disk) }
}
impl Doc {
    /// What `t` will need (`Desk::read_now`, `theirs_now`, `late_now`).
    fn wants(&mut self, t: &Todo) -> Vec<Want> {
        let new = |e: &mut Editor, d: &Arc<Disk>| Want::New(e.text.snap(), d.clone(), e.text.lexed());
        let empty = || Arc::new(Disk { hash: 0, raw: String::new(), enc: Enc::Utf8 });
        let r = match t {
            Todo::Theirs(..) => return match (&self.clash, &mut self.ed) { (Some(Clash { disk: Some(d), .. }), Some(e)) => vec![new(e, d)], _ => vec![] },
            Todo::Late(k) => return match &mut self.ed { Some(e) => vec![new(e, &k.text), Want::New(Snap::of(k.text.clone()), e.text.snap().disk().clone(), e.text.lexed())], None => vec![] },
            Todo::Read(r, _) => r,
        };
        let (disk, there) = match r {
            Read::Text(t) => (t.clone(), true),
            Read::Gone => (empty(), false),
            Read::Busy(_) => return vec![],
            Read::No(_) => return match (&self.ed, &self.kept) { (None, Some(k)) => vec![Want::New(Snap::of(empty()), k.text.clone(), 0)], _ => vec![] },
        };
        match &mut self.ed {
            None if self.kept.is_none() && !there => vec![],
            None => {
                let mut v = vec![match &mut self.was { Some(w) => new(w, &disk), None => Want::Open(disk.clone()) }];
                if let Some(k) = &self.kept { v.push(Want::New(Snap::of(disk.clone()), k.text.clone(), 0)); if k.base != there.then_some(disk.hash) { v.push(Want::Open(disk)); } }
                v
            }
            Some(e) if there == self.there && (!there || disk.hash == e.text.base().hash) => vec![],
            Some(e) if !e.text.dirty() => if there { vec![new(e, &disk)] } else { vec![] },
            Some(e) if there && e.text.equals(&disk.raw) => vec![],
            Some(_) => match &mut self.clash { Some(c) if c.disk.is_some() => vec![new(&mut c.ed, &disk)], _ => vec![Want::Open(disk)] },
        }
    }
    /// Claude's call `id`, `shown` letters of its new text typed out: into the text, as the first and any further time. `done` = `full` is all of it.
    fn write(&mut self, id: &str, whole: bool, full: &(String, String), shown: usize, done: bool) {
        if !self.live.iter().any(|l| l.id == id) {
            if self.over.iter().any(|o| o == id) || self.clash.is_some() || self.kept.is_some() || !self.todo.is_empty() || self.saving.is_some() { return; }
            // A new file: there is nothing yet to put it into.
            if whole && self.ed.is_none() && self.say.as_deref() == Some(GONE) { (self.ed, self.there, self.say) = (Some(Editor::new(&self.path, Arc::new(Disk { hash: 0, raw: String::new(), enc: Enc::Utf8 }))), false, None); }
            let Some(e) = &mut self.ed else { return };
            if e.text.base().raw.len() > BIG { return; }
            // Those written to their end are in first: this one may change what they wrote. The others go on, so it can only stand beside them.
            for l in self.live.iter_mut().filter(|l| l.done) { let to = l.all(); l.put_to(e, to); }
            let going: Vec<u32> = self.live.iter().filter(|l| l.put < l.all() || !l.done).map(|l| l.key).filter(|k| !e.text.lost(*k)).collect();
            let now = with(&self.live, e);
            let at = if whole {
                // (The whole file goes: not over unsaved text. The two meet when it lands.)
                if e.text.dirty() || !going.is_empty() { return; }
                e.text.place_of(&now)
            } else {
                // (Twice in the file or in the user's text: which one Claude means isn't sure before it lands.)
                let once = |t: &str| t.matches(full.0.as_str()).take(2).count() == 1;
                if full.0.is_empty() || !once(&now) || !once(&lf(&e.text.raw())) || !(going.is_empty() || once(&lf(&e.text.base().raw))) { return; }
                e.text.place_of(&full.0).map(|(a, b)| (a, if full.0.ends_with('\n') { editor::Pos { line: b.line - 1, byte: e.text.line(b.line - 1).len() } } else { b }))
                    .filter(|(a, b)| !going.iter().any(|k| e.text.mark(*k).is_some_and(|p| *a <= p && p <= *b)))
                    // (The user's own copy of it is another line.)
                    .filter(|(a, _)| e.text.same_line(&now, now[..now.find(&full.0).unwrap_or(0)].matches('\n').count(), a.line))
            };
            let Some((a, b)) = at else { return };
            let key = if whole { e.begin_all(a, b) } else { e.begin(a, b) };
            self.live.push(Live { id: id.into(), key, whole, end: !whole && full.0.ends_with('\n'), old: full.0.clone(), new: String::new(), put: 0, done, held: false, ok: false, asked: false, sure: false, read: false, shut: None });
        }
        let (Some(l), Some(e)) = (self.live.iter_mut().find(|l| l.id == id), &mut self.ed) else { return };
        if !l.done || done { l.new.clone_from(&full.1); }
        l.done |= done;
        let to = l.new.char_indices().nth(shown).map_or(l.new.len(), |c| c.0).min(l.all());
        l.put_to(e, to);
    }
    /// How the calls stand now that the file holds `disk`: one with a good result is in it (it was read after that), one that isn't written to its end isn't.
    /// The text itself says it of those without a result only if it is, to the letter, the base with some of them, or if a call's place is as it was. One that
    /// hasn't run (`Live::held`) isn't in it, whatever it looks like. None = nobody can tell before the next result: a formatter had the call, its place is
    /// gone from the file while it is still to come, or the file has it to the letter though it is held. Don't guess then: a call that counts as landed too early is lost from the text, and a Ctrl+S that waits
    /// for it goes out.
    fn which(&self, disk: &Disk) -> Option<Vec<End>> {
        let (base, now) = (self.ed.as_ref().map(|e| lf(&e.text.base().raw)).unwrap_or_default(), lf(&disk.raw));
        let n = self.live.len().min(63);
        let mask = |f: &dyn Fn(&Live) -> bool| self.live.iter().take(n).enumerate().filter(|(_, l)| f(l)).fold(0u64, |m, (i, _)| m | 1 << i);
        let (may, held, must) = (mask(&|l| l.done), mask(&|l| l.held), mask(&|l| l.read));
        // Which of them make this very text of the base. (Many calls: only the first so many, as they land one after the other.)
        let sets = if n <= 6 { (0..1u64 << n).collect::<Vec<_>>() } else { (0..=n).map(|k| (1u64 << k) - 1).collect() };
        let some = |m: u64| self.live.iter().take(n).enumerate().filter(move |(i, _)| m >> i & 1 == 1).map(|(_, l)| l);
        let long = |m: u64| some(m).fold(base.len() as i64, |n, l| if l.whole { l.new.len() as i64 } else { n + l.new.len() as i64 - l.old.len() as i64 });
        let mut fit: Vec<u64> = sets.into_iter().filter(|&m| m & !may == 0 && m & must == must && long(m) == now.len() as i64 && some(m).try_fold(base.clone(), |t, l| l.full(&t)).as_ref() == Some(&now)).collect();
        // (With one that is held: somebody wrote the very same, or it ran and `calls` is older than the text. All of it shows already, so it can wait until more
        // is known.)
        let any = !fit.is_empty(); fit.retain(|m| m & held == 0); if any && fit.is_empty() { return None; }
        if let Some(&m) = fit.first() { return (fit.len() == 1).then(|| (0..self.live.len()).map(|i| if i < n && m >> i & 1 == 1 { End::In } else { End::Stay }).collect()); }
        let was = self.live.iter().filter(|l| l.read && l.done).fold(base, |t, l| l.full(&t).unwrap_or(t));
        // `then` = the file's text with those that go on. (Mixed line ends: nothing is put into it, see `settle`.)
        let (mixed, mut then) = (disk.raw.contains("\r\n") && now.matches('\n').count() > disk.raw.matches("\r\n").count(), now.clone());
        self.live.iter().map(|l| {
            if l.read { return Some(End::In); }
            // (Its result was good, so a text that has it for sure is on its way: no guess by this one.)
            if l.ok { return None; }
            if l.done && !l.held && !l.whole && was.find(&l.old).is_some_and(|i| !editor::as_it_was(&was, &now, i, &l.old, &l.new)) { return None; }
            if self.ed.as_ref().is_some_and(|e| e.text.lost(l.key)) { return Some(End::Stay); }
            match l.put_in(&then, l.put).filter(|_| !mixed) { Some(t) => then = t, None => if l.done { return None; } }
            Some(End::Stay)
        }).collect()
    }
    /// Which calls are written to their end by now, and which of them haven't run for sure: what is left are those the file can have.
    /// (`calls` may be a moment older than the text that is judged next. Then a call counts as held that was let through just now, or whose turn came just now:
    /// `which` waits if the text has it to the letter; if somebody else changed the file, too, it shows twice until its result.)
    fn written(&mut self, calls: &[FileCall], newest: &dyn Fn(&str) -> bool) {
        let Some(e) = &mut self.ed else { return };
        for l in &mut self.live {
            let c = calls.iter().find(|c| c.id == l.id);
            let held = c.is_some_and(|c| c.held); self.look |= held != l.held; l.held = held;
            let Some(f) = c.and_then(|c| c.view.as_ref()).and_then(|v| v.full.as_ref()) else { continue };
            if !l.done { l.new.clone_from(&f.1); l.done = true; }
            if !newest(&l.id) { let to = l.all(); l.put_to(e, to); }
        }
    }
    /// What the chats say of the calls in the text. `newest` = the one a chat is typing out now.
    fn heard(&mut self, calls: &[FileCall], newest: &dyn Fn(&str) -> bool) {
        self.written(calls, newest);
        // (A call that was written to its end before the file was opened here isn't put in any more: it shows when it lands, mostly a moment later.)
        if self.ed.is_none() || self.live.is_empty() { return; }
        let aside = self.aside.is_some();
        let ends: Vec<End> = self.live.iter_mut().map(|l| {
            let c = calls.iter().find(|c| c.id == l.id);
            match c.map(|c| c.state) {
                // (A good result stays one, also when its chat has forgotten the call.)
                None if l.ok => {}
                Some(CallState::Open) => { l.shut = None; return End::Stay; }
                Some(CallState::Failed) => return End::Out,
                c => l.ok = c.is_some(),
            }
            // (After a good one the file is read once more, and that text ends the call: `Desk::anew`. It may be here and wait for another call: `aside`.)
            if l.shut.get_or_insert_with(Instant::now).elapsed() > LAND && !(aside && l.read) { End::Out } else { End::Stay }
        }).collect();
        if ends.iter().any(|e| *e != End::Stay) { self.settle(None, ends); }
        if std::mem::take(&mut self.look) { self.look_again(); }
    }
    /// The text that was put aside is looked at once more (`Desk::step` does it), if nothing newer waits.
    fn look_again(&mut self) {
        let Some(disk) = self.aside.take() else { return };
        let has = self.live.iter().filter(|l| l.read).map(|l| l.id.clone()).collect();
        if !self.todo.iter().any(|t| matches!(t, Todo::Read(r, _) if !matches!(r, Read::Busy(_)))) { self.todo.push_back(Todo::Read(Read::Text(disk), has)); }
    }
    /// Some of the calls are over (`ends`, one for each), or somebody else changed the file: `disk` = what it holds now, None = as before. The pieces of
    /// those that aren't in the file go, the others stay, and what the user typed meanwhile, too. False = it can't be told apart: then their text stays,
    /// as unsaved text.
    fn settle(&mut self, disk: Option<Arc<Disk>>, mut ends: Vec<End>) -> bool {
        if self.live.is_empty() { return true; }
        let mut live = std::mem::take(&mut self.live);
        let Some(e) = &mut self.ed else { return false };
        let base = e.text.base().clone();
        let now = disk.clone().unwrap_or_else(|| base.clone());
        // All letters of what landed are in first: mostly that is the file's text already. What goes on is put into the file as it is now.
        let (lone, cr) = (lf(&now.raw).matches('\n').count() > now.raw.matches("\r\n").count(), now.raw.contains("\r\n"));
        let mut to = lf(&now.raw);
        for (l, end) in live.iter_mut().zip(&mut ends) {
            if *end == End::In { l.done = true; let to = l.all(); l.put_to(e, to); }
            if *end == End::Stay && !e.text.lost(l.key) { match l.put_in(&to, l.put).filter(|_| !(lone && cr)) { Some(t) => to = t, None => *end = End::Drop } }
            if matches!(end, End::In | End::Out) { self.over.push_back(l.id.clone()); if self.over.len() > 60 { self.over.pop_front(); } }
        }
        let gone = disk.is_none() && live.iter().zip(&ends).any(|(l, end)| *end == End::Out && !l.ok);
        // The last one first: it may lie on one before it.
        for i in (0..live.len()).rev() {
            let (key, end) = (live[i].key, ends[i]);
            if end == End::Stay { continue; }
            if e.text.lost(key) { e.text.let_go(key); } else if end == End::In || !e.take_back(key, true) { continue; }
            live.remove(i); ends.remove(i);
        }
        let more = live.iter().zip(&ends).any(|(l, end)| *end == End::Stay && !e.text.lost(l.key));
        let to = if !more { now.raw.clone() } else if cr { to.replace('\n', "\r\n") } else { to };
        let (was, typed) = (with(&live, e), e.text.dirty());
        let ok = !editor::other_ends(&base.raw, &now.raw) && e.merge(&was, &to) && (typed || if more { e.text.like(&to) } else { e.text.equals(&to) });
        let stay = |l: Vec<Live>| l.into_iter().zip(&ends).filter(|(_, end)| **end == End::Stay).map(|(l, _)| l).collect::<Vec<_>>();
        if ok || (typed && disk.is_none()) {
            for (l, end) in live.iter().zip(&ends) { if *end != End::Stay { e.text.let_go(l.key); } }
            // (Half of Claude's code: it isn't saved by a Ctrl+S from before.)
            if !ok { self.again = false; self.told = Some(if gone { "Claude's change didn't go through. You typed in it, so what was written of it is still in your text." } else { MIXED }.into()); }
            self.live = stay(live);
            e.text.saved(now);
        } else {
            // The user's text alone, against the file's; or the file's, and the calls that go on begin once more.
            let mut left = vec![];
            for l in live.iter().rev() { if !e.take_back(l.key, false) { left.insert(0, l); } }
            if typed && !left.is_empty() { let was = left.iter().filter(|l| !e.text.lost(l.key)).fold(lf(&base.raw), |t, l| l.put_in(&t, l.put).unwrap_or(t));
                // (Claude's code stays in it: as above.)
                if !e.merge(&was, &base.raw) { self.again = false; self.told = Some(MIXED.into()); } }
            for l in &live { e.text.let_go(l.key); }
            if typed { e.text.saved(base); } else {
                e.reload(&self.path, now);
                if disk.is_some() { self.there = true; }
                for l in stay(live) {
                    self.write(&l.id, l.whole, &(l.old, l.new.clone()), l.new[..l.put].chars().count(), l.done);
                    if let Some(n) = self.live.last_mut().filter(|n| n.id == l.id) { (n.held, n.ok, n.asked, n.sure, n.read, n.shut) = (l.held, l.ok, l.asked, l.sure, l.read, l.shut); }
                }
            }
        }
        if disk.is_some() && (ok || !typed) { (self.there, self.err) = (true, None); }
        // (More is known by now than when it was put aside.)
        if disk.is_none() { self.look_again(); }
        if !self.there && self.live.is_empty() && self.ed.as_ref().is_some_and(|e| !e.text.dirty()) { (self.ed, self.say) = (None, Some(GONE.into())); }
        ok || !typed
    }
    /// All calls leave the text: nothing says any more what becomes of the file. They may come again.
    fn stop(&mut self) { let n = self.live.len(); self.settle(None, vec![End::Drop; n]); }
    /// The user's text without what Claude is writing in it, if the two can be told apart: that is what is kept for the next start.
    fn own(&self) -> Option<String> {
        let e = self.ed.as_ref().filter(|_| !self.live.is_empty())?;
        e.text.without().or_else(|| {
            let mut o = Editor::new("", Arc::new(Disk { hash: 0, raw: e.text.raw(), enc: Enc::Utf8 }));
            o.merge(&with(&self.live, e), &e.text.base().raw).then(|| o.text.raw())
        })
    }
    /// Ctrl+S came, but Claude is writing in the file: what to say of it, the same in full, and whether it is the user's turn (the chat of one
    /// of the calls asks for an OK).
    /// `call` = what the chat `chat` is typing out: its log hasn't got that yet.
    fn waits(&self, snap: &Snapshot, chat: &str, call: Option<&str>) -> Option<(&'static str, &'static str, bool)> {
        if !self.again || self.live.is_empty() || !self.unsaved() { return None; }
        let ours = |id: &str| self.live.iter().any(|l| l.id == id);
        let ask = snap.sessions.iter().filter(|s| s.wait == Wait::Ok).any(|s| (s.session_id == chat && call.is_some_and(ours)) || snap.code.get(&s.session_id).is_some_and(|e| e.iter().any(|e| ours(&e.tool_id))));
        Some(if ask { ("Waits for your OK", "Not saved yet: Claude's change to this file waits for your OK in the chat. Your text is saved right after that.", true) } else { ("Saves after Claude", "Not saved yet: Claude is writing in this file. Your text is saved right after that.", false) })
    }
    /// Behind a link to another PC, and it would open if the chat's folder were a project: how to do that. An answer is asked for again now and then
    /// (the drive may have been away), and the old one counts until the new one is there. Never twice at a time: a share that is away holds its thread for long.
    fn add_hint(&mut self, cwd: &str, io: Option<&Files>) -> Option<String> {
        if cwd.is_empty() || !self.say.iter().chain(self.clash.as_ref().map(|c| &c.say)).any(|s| s.ends_with(ELSEWHERE)) { return None; }
        let (k, now) = (norm_path(cwd), Instant::now());
        let was = self.ours.get(&k).copied();
        if let Some(io) = io.filter(|_| was.is_none_or(|w| !w.1 && w.0.elapsed() > REAL_FOR)) { self.ours.insert(k, (now, true, was.is_some_and(|w| w.2))); io.ask(Ask::Ours(self.path.clone(), cwd.into())); }
        was.filter(|w| w.2).map(|_| format!("If you made that link yourself, add this chat's folder with “Add a project…”, and its files open here: {cwd}"))
    }
    fn unsaved(&self) -> bool { self.kept.is_some() || self.ed.as_ref().is_some_and(|e| e.text.dirty()) }
    fn base(&self) -> Option<u64> { self.ed.as_ref().filter(|_| self.there).map(|e| e.text.base().hash) }
}

/// The open files, by normalised path.
#[derive(Debug, Default)]
struct Desk { docs: HashMap<String, Doc>, trees: HashMap<String, Arc<Tree>>, tree_asked: HashMap<String, Instant>, sent: Vec<String>, asked: Option<Instant>, /** The real paths of chats' folders by what the chats call them, and when that was asked or said. None = asked for, Some(None) = it couldn't be looked at. */ real: HashMap<String, (Instant, Option<Option<std::path::PathBuf>>)>, /** What was written down last, and when it may be again. */ wrote: (Vec<(String, u64, Option<u64>)>, Option<Instant>),
    /// What the threads have done, by file, and whom they wake.
    out: Arc<Mutex<Vec<(String, Vec<Ready>)>>>, wake: Option<egui::Context>,
    /// Files the user saved: the text before, and the one after (`Backend::user_saved`).
    saves: Vec<(String, Arc<Disk>, Arc<Disk>)>,
    /// Tests: a thread for the smallest text, too.
    always: bool }

const MIXED: &str = "The file holds something else than what Claude wrote here. You typed in it, so it is still in your text.";
/// So long the real path of a chat's folder counts.
const REAL_FOR: Duration = Duration::from_secs(10);
const GONE: &str = "This file isn't there (any more).";
impl Desk {
    fn got(&mut self, g: Got) {
        match g {
            Got::Tree(dir, t) => { self.trees.insert(norm_path(&dir), t); }
            Got::Ours(p, dir, yes) => if let Some(o) = self.docs.get_mut(&norm_path(&p)).and_then(|d| d.ours.get_mut(&norm_path(&dir))) { *o = (Instant::now(), false, yes); },
            Got::Real(dir, p) => { self.real.insert(norm_path(&dir), (Instant::now(), Some(p))); }
            Got::Read(p, r) => self.read(&norm_path(&p), r),
            Got::Anew(p, of) => if let Some(d) = self.docs.get_mut(&norm_path(&p)) { for l in &mut d.live { l.sure |= of.contains(&l.id); } },
            Got::Saved(p, s) => {
                let k = norm_path(&p);
                let Some(d) = self.docs.get_mut(&k) else { return };
                let sent = d.saving.take();
                let left = if let Saved::Left(_, name) = &s { Some(format!("Saved, but another program holds the version before it, so nobody could check it. It is beside the file as {name}, and goes by itself once it is let go, if it is the one you opened. If it stays, look into it before you delete it: somebody may have changed the file.")) } else { None };
                // (Read before the save was done: it says nothing about the file as it is now.)
                if matches!(s, Saved::Done(_) | Saved::Left(..)) { d.todo.retain(|t| matches!(t, Todo::Late(_))); d.tries = 0; }
                match s {
                    Saved::Done(hash) | Saved::Left(hash, _) => if let (Some(s), Some(e)) = (sent, &mut d.ed) { let new = Arc::new(Disk { hash, ..(*s).clone() }); self.saves.push((d.path.clone(), std::mem::replace(&mut d.wrote_over, None).unwrap_or_else(|| e.text.base().clone()), new.clone())); e.text.saved(new); (d.there, d.clash, d.err) = (true, None, left); },
                    Saved::Clash(r) => { d.again = false; if let Read::Busy(e) = &r { d.err = Some(format!("Not saved: {e}")); }
                        let news = matches!(r, Read::Text(_));
                        self.read(&k, r);
                        // Put together with what is there now: then it is saved after all.
                        if let Some(d) = self.docs.get_mut(&k).filter(|d| news && d.clash.is_none() && d.todo.is_empty() && d.unsaved()) { d.again = true; } }
                    Saved::Failed(e) => { d.again = false; d.err = Some(format!("Not saved: {e}")); }
                }
            }
        }
    }
    /// May a file be opened for a chat in `cwd` without a click? Not one on a network share or a device path that the chat's folder isn't on itself: Windows
    /// signs in with the user's account at any PC whose path is opened, and Claude may have the path from anywhere (a call that waits for its OK shows here, too).
    fn near(&mut self, path: &str, cwd: &str, io: Option<&Files>) -> bool {
        use std::path::Path;
        if crate::util::on_share_of(Path::new(path), Path::new(cwd)) { return true; }
        let k = norm_path(cwd);
        // (An old answer doesn't count: the drive may have come back, or its letter may stand for another PC by now.)
        match self.real.get(&k) {
            Some((_, None)) => return false,
            Some((t, Some(r))) if t.elapsed() < REAL_FOR => return r.as_deref().is_some_and(|r| crate::util::on_share_of(Path::new(path), r)),
            _ => {}
        }
        if let Some(io) = io.filter(|_| Path::new(cwd).is_absolute()) { self.real.insert(k, (Instant::now(), None)); io.ask(Ask::Real(cwd.into())); }
        false
    }
    /// The files on screen, and those Claude writes in: the disk is asked for them.
    fn watched(&self) -> Vec<String> {
        let mut v: Vec<String> = self.docs.values().filter(|d| d.yes).filter(|d| !d.live.is_empty() || d.seen.is_some_and(|t| t.elapsed() < Duration::from_millis(2500))).map(|d| d.path.clone()).collect();
        v.sort(); v
    }
    /// The files with a call whose good result was heard just now are read once more: what was read before may be older than that, also if it is still on
    /// its way here. The answer names the calls, and each text that comes after it has them (`Live::sure`).
    fn anew(&mut self) -> Vec<Ask> {
        self.docs.values_mut().filter(|d| d.live.iter().any(|l| l.ok && !l.asked)).map(|d| Ask::Anew(d.path.clone(), d.live.iter_mut().filter(|l| l.ok).map(|l| { l.asked = true; l.id.clone() }).collect())).collect()
    }
    /// What the file holds now. In a big file it shows a little later: `step`.
    fn read(&mut self, k: &str, r: Read) {
        let Some(d) = self.docs.get_mut(k) else { return };
        let has = d.live.iter().filter(|l| l.sure).map(|l| l.id.clone()).collect();
        // What still waits for its turn is out of date now. (Not the one a thread works on: a file that changes all the time would never show.)
        let first = d.working && d.todo.len() == 1;
        match d.todo.back_mut() { Some(t @ Todo::Read(..)) if !first && !matches!(r, Read::Busy(_)) => *t = Todo::Read(r, has), _ => d.todo.push_back(Todo::Read(r, has)) }
        self.step(k);
    }
    /// Do what is to be done with a file, until something needs a thread. What a thread brings back counts only if it fits what is there by then: else
    /// it is asked for again.
    fn step(&mut self, k: &str) {
        loop {
            let always = self.always;
            let Some(d) = self.docs.get_mut(k).filter(|d| !d.working) else { return };
            let mut have = std::mem::take(&mut d.ready);
            let Some(t) = d.todo.pop_front() else { return };
            let mut want = d.wants(&t);
            // (Somebody who types on and on makes each result useless: after a few it is done at once.)
            want.retain(|w| w.size() > if always { 0 } else { BIG } && d.tries < 6);
            want.retain(|w| match have.iter().position(|r| w.is(r)) { Some(i) => { d.ready.push(have.swap_remove(i)); false } None => true });
            if !want.is_empty() {
                d.todo.push_front(t);
                d.tries += 1;
                let (out, wake, key, path, job) = (self.out.clone(), self.wake.clone(), k.to_string(), d.path.clone(), want.clone());
                d.working = std::thread::Builder::new().name("code-text".into()).spawn(move || {
                    let r = job.into_iter().map(|w| w.work(&path)).collect();
                    out.lock().unwrap().push((key, r));
                    if let Some(c) = wake { c.request_repaint(); }
                }).is_ok();
                if d.working { return; }
                let path = d.path.clone(); d.ready.extend(want.into_iter().map(|w| w.work(&path)));
                continue;
            }
            d.tries = 0;
            match t { Todo::Read(r, has) => self.read_now(k, r, &has), Todo::Theirs(seen, clicked) => self.theirs_now(k, seen, clicked), Todo::Late(old) => self.late_now(k, old) }
        }
    }
    /// Each frame: take over what the threads have done.
    fn pump(&mut self) {
        let done = std::mem::take(&mut *self.out.lock().unwrap());
        for (k, r) in done { if let Some(d) = self.docs.get_mut(&k) { d.working = false; d.ready.extend(r); self.step(&k); } }
    }
    /// What was read, and what the chats said right before it was taken. How far a call is written comes before the text that may have it, the results last.
    fn news(&mut self, got: Vec<Got>, calls: &[FileCall], newest: &dyn Fn(&str) -> bool) {
        for d in self.docs.values_mut() { d.written(calls, newest); }
        self.pump();
        for g in got { self.got(g); }
        self.heard(calls, newest);
    }
    /// `Doc::heard`, and what comes of it.
    fn heard(&mut self, calls: &[FileCall], newest: &dyn Fn(&str) -> bool) {
        for k in self.docs.iter().filter(|(_, d)| !d.live.is_empty()).map(|(k, _)| k.clone()).collect::<Vec<_>>() { self.docs.get_mut(&k).unwrap().heard(calls, newest); self.step(&k); }
    }
    /// Unsaved text is never touched here. `has` = the calls the text has for sure.
    fn read_now(&mut self, k: &str, r: Read, has: &[String]) {
        let Some(d) = self.docs.get_mut(k) else { return };
        let (disk, there) = match r {
            Read::Text(t) => (t, true),
            Read::Gone => (Arc::new(Disk { hash: 0, raw: String::new(), enc: d.ed.as_ref().map_or(Enc::Utf8, |e| e.text.base().enc) }), false),
            Read::Busy(e) => { if d.ed.is_none() { d.say = Some(format!("{e}. Trying again.")); } return; }
            Read::No(e) => {
                d.aside = None; d.stop();
                // The last run's text can't be typed over that, but it is still there to read and copy.
                if let (None, Some(k)) = (&d.ed, d.kept.take()) {
                    let over = |hash| Arc::new(Disk { hash, raw: String::new(), enc: k.text.enc });
                    let mut ed = Editor::new(&d.path, over(0));
                    renewed(&mut d.ready, &mut ed, &d.path, k.text.clone()); ed.text.saved(over(k.base.unwrap_or(0)));
                    (d.ed, d.there) = (Some(ed), k.base.is_some());
                }
                if d.ed.as_ref().is_some_and(|e| e.text.dirty()) { let ed = Editor::new("", Arc::new(Disk { hash: 0, raw: String::new(), enc: Enc::Utf8 })); d.clash = Some(Clash { disk: None, there: true, say: e, ed }); } else { d.was = d.ed.take().or(d.was.take()); (d.clash, d.say, d.err) = (None, Some(e), None); }
                return;
            }
        };
        // Claude's calls: which of them the file has now, and the others go on in it.
        if !d.live.is_empty() {
            d.aside = None;
            for l in &mut d.live { l.read = has.contains(&l.id); }
            if !there { if d.there { d.stop(); } }
            else if !d.there || d.base() != Some(disk.hash) || d.live.iter().any(|l| l.read) {
                let Some(ends) = d.which(&disk) else { d.aside = Some(disk); d.ready.clear(); return };
                if d.settle(Some(disk.clone()), ends) { d.ready.clear(); return; }
            }
        }
        let path = d.path.clone();
        let Some(e) = &mut d.ed else {
            let kept = d.kept.take();
            if kept.is_none() && !there { d.say = Some(GONE.into()); return; }
            let mut e = match d.was.take() { Some(mut w) => { renewed(&mut d.ready, &mut w, &path, disk.clone()); w } None => opened(&mut d.ready, &path, disk.clone()) };
            if let Some(k) = kept {
                renewed(&mut d.ready, &mut e, &path, k.text.clone());
                e.text.saved(disk.clone());
                if e.text.dirty() && k.base != there.then_some(disk.hash) {
                    // (It stays typed over what it was typed over: that is what is kept for the next restart, too.)
                    e.text.saved(Arc::new(Disk { hash: k.base.unwrap_or(0), raw: disk.raw.clone(), enc: k.text.enc }));
                    (d.ed, d.there, d.say) = (Some(e), k.base.is_some(), None);
                    d.clash = Some(Clash { ed: opened(&mut d.ready, &path, disk.clone()), disk: Some(disk), there, say: String::new() });
                    return;
                }
            }
            (d.ed, d.there, d.say) = (Some(e), there, None);
            return;
        };
        if there == d.there && (!there || disk.hash == e.text.base().hash) { if d.clash.take().is_some() && there { e.text.saved(disk); } return; }
        if !e.text.dirty() {
            (d.clash, d.err) = (None, None);
            if there { renewed(&mut d.ready, e, &path, disk); d.there = true; } else { (d.was, d.say) = (d.ed.take(), Some(GONE.into())); }
        } else if there && e.text.equals(&disk.raw) { e.text.saved(disk); (d.there, d.clash, d.err) = (true, None, None); }
        // Both changed it, but not the same lines: both changes stay, the user's still unsaved.
        else if there && d.there && d.clash.is_none() && disk.raw.len().max(e.text.base().raw.len()) <= BIG && { let base = e.text.base().clone(); !editor::other_ends(&base.raw, &disk.raw) && e.merge(&base.raw, &disk.raw) } { e.text.saved(disk); d.err = None; d.ready.clear(); } else {
            // (Its scroll stays when the file changes once more.)
            let ed = match d.clash.take() { Some(mut c) if c.disk.is_some() => { renewed(&mut d.ready, &mut c.ed, &path, disk.clone()); c.ed } _ => opened(&mut d.ready, &path, disk.clone()) };
            d.clash = Some(Clash { disk: Some(disk), there, say: String::new(), ed });
        }
    }
    /// "Keep mine": the text stays, now typed over what the file holds; Ctrl+S writes it.
    fn keep(&mut self, k: &str) {
        let Some(d) = self.docs.get_mut(k) else { return };
        d.todo.retain(|t| !matches!(t, Todo::Theirs(..))); d.tries = 0;
        if let (Some(Clash { disk: Some(disk), there, .. }), Some(e)) = (d.clash.take_if(|c| c.disk.is_some()), &mut d.ed) { e.text.saved(disk); (d.there, d.err) = (there, None); }
    }
    /// "Take Claude's": the file's text comes in as one undo step.
    fn theirs(&mut self, k: &str, clicked: bool) {
        let Some(d) = self.docs.get_mut(k) else { return };
        let Some(seen) = d.clash.as_ref().map(|c| c.disk.clone()) else { return };
        if let Some(Todo::Theirs(s, c)) = d.todo.iter_mut().find(|t| matches!(t, Todo::Theirs(..))) { if clicked { (*s, *c) = (seen, true); } return; }
        d.todo.push_back(Todo::Theirs(seen, clicked));
        self.step(k);
    }
    fn theirs_now(&mut self, k: &str, seen: Option<Arc<Disk>>, clicked: bool) {
        let Some(d) = self.docs.get_mut(k) else { return };
        // It waited: something was typed that nobody gave up, or the file holds another text by now than the one that was picked. Then the choice stays.
        if !clicked && d.unsaved() { return; }
        // (The same bytes read once more are the same text. A deleted file is none: its hash is 0.)
        if !d.clash.as_ref().is_some_and(|c| c.disk == seen && (seen.is_some() || !d.unsaved())) { return; }
        let Some(c) = d.clash.take() else { return };
        d.err = None;
        match (c.disk, &mut d.ed) { (Some(disk), Some(e)) => { renewed(&mut d.ready, e, &d.path, disk); d.there = c.there; } _ => (d.ed, d.say) = (None, Some(c.say)) }
    }
    /// Ctrl+S: what to write, if there is something and nothing to pick first.
    fn save(&mut self, k: &str) -> Option<Ask> {
        let d = self.docs.get_mut(k)?;
        if d.clash.is_some() { return None; }
        // (While Claude writes in it, it waits: that piece isn't in the file yet. `Doc::waits` says so.)
        if d.saving.is_some() || (!d.live.is_empty() && d.unsaved()) { (d.again, d.err) = (true, None); return None; }
        let (base, e) = (d.base(), d.ed.as_ref().filter(|e| e.text.dirty())?);
        let s = Arc::new(Disk { hash: 0, raw: e.text.raw(), enc: e.text.base().enc });
        (d.saving, d.wrote_over, d.again, d.err) = (Some(s.clone()), Some(e.text.base().clone()), false, None);
        Some(Ask::Save { path: d.path.clone(), base, raw: s.raw.clone(), enc: s.enc })
    }
    fn unsaved_sig(&self) -> Vec<(String, u64, Option<u64>)> { let mut v: Vec<_> = self.docs.iter().filter(|(_, d)| d.unsaved()).map(|(k, d)| (k.clone(), d.ed.as_ref().map_or(0, |e| e.text.version), d.kept.as_ref().map_or(d.base(), |k| k.base))).collect(); v.sort(); v }
    fn to_json(&self) -> Value {
        json!({ "files": self.docs.values().filter(|d| d.unsaved()).map(|d| { let (raw, base, enc) = match (&d.kept, &d.ed) { (None, Some(e)) => (d.own().unwrap_or_else(|| e.text.raw()), d.base(), e.text.base().enc), (k, _) => k.as_ref().map_or_else(|| (String::new(), None, Enc::Utf8), |k| (k.text.raw.clone(), k.base, k.text.enc)) };
            json!({ "path": d.path, "base": base, "enc": Enc::ALL.iter().position(|e| *e == enc), "raw": raw }) }).collect::<Vec<_>>() })
    }
    fn load(&mut self, v: &Value) {
        for f in v["files"].as_array().into_iter().flatten() {
            let (Some(path), Some(raw)) = (f["path"].as_str(), f["raw"].as_str()) else { continue };
            let enc = f["enc"].as_u64().and_then(|i| Enc::ALL.get(i as usize)).copied().unwrap_or(Enc::Utf8);
            let k = norm_path(path);
            let d = self.docs.entry(k.clone()).or_insert_with(|| Doc { path: path.into(), ..Default::default() });
            d.stop();
            let old = Kept { text: Arc::new(Disk { hash: 0, raw: raw.into(), enc }), base: f["base"].as_u64() };
            if d.unsaved() {
                if d.ed.is_some() { d.todo.push_back(Todo::Late(old)); self.step(&k); }
                continue;
            }
            d.kept = Some(old);
            // (Before anything newer that waits.)
            if let Some(e) = d.ed.take() { let now = if d.there { Read::Text(e.text.base().clone()) } else { Read::Gone }; d.was = Some(e); d.todo.push_front(Todo::Read(now, vec![])); self.step(&k); }
        }
    }
    /// Read late, and typed on already: the last run's text goes under it, one Ctrl+Z away.
    fn late_now(&mut self, k: &str, old: Kept) {
        let Some(d) = self.docs.get_mut(k) else { return };
        d.stop();
        // (The file went meanwhile: its next read brings the text up.)
        let Some(e) = &mut d.ed else { d.kept.get_or_insert(old); return };
        if e.text.equals(&old.text.raw) { return; }
        let (mine, base, sel, scroll) = (e.text.snap().disk().clone(), e.text.base().clone(), e.text.sel, e.scroll);
        for t in [old.text, mine] { renewed(&mut d.ready, e, &d.path, t); }
        e.text.saved(base); e.text.select(sel.anchor, sel.head); e.scroll = scroll;
        d.told = Some("Your unsaved text of the last run could only be read now: Ctrl+Z shows it. The file may have changed since.".into());
    }
    /// Write the unsaved texts down if they changed: once in a while, or (`now`) at once, and then also those that didn't, in case the last write failed.
    fn write_down(&mut self, now: bool, write: impl FnOnce(Value)) -> bool {
        let (sig, at) = (self.unsaved_sig(), Instant::now());
        if sig == self.wrote.0 && !(now && !sig.is_empty()) { return true; }
        if !now && self.wrote.1.is_some_and(|t| at < t) { return false; }
        write(self.to_json());
        // (Big texts take a moment to copy: then not so often.)
        self.wrote = (sig, Some(Instant::now() + (at.elapsed() * 40).max(Duration::from_millis(700))));
        true
    }
}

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
    /// Claude reported a new id for the chat `old`: what the user picked goes with it. (What was picked under `new` already stays.)
    pub fn renamed(&mut self, old: &str, new: &str) {
        if let Some(p) = self.pick.remove(old) { self.pick.entry(new.into()).or_insert(p); }
        if let Some(t) = self.typed.remove(old) { self.typed.entry(new.into()).or_insert(t); }
        for s in [&mut self.project, &mut self.listed] { if s.remove(old) { s.insert(new.into()); } }
        let id = self.ids.get(old).cloned().unwrap_or_else(|| old.into());
        self.ids.entry(new.into()).or_insert(id);
    }

    #[cfg(test)]
    pub fn pick_file(&mut self, chat: &str, path: &str) { self.pick.insert(chat.into(), path.into()); }
    /// The text of an open file, by its normalised path.
    #[cfg(test)]
    pub fn text_of(&self, k: &str) -> Option<String> { self.real.lock().unwrap().docs.get(k)?.ed.as_ref().map(|e| e.text.raw()) }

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

impl CodeUi {
    /// Each frame, before anything is drawn: take what the disk's threads found, keep the files on screen watched, and unsaved text on disk.
    /// `fake` = the demo's name, or "public".
    pub fn tick(&mut self, ctx: &egui::Context, b: &Backend, fake: Option<&str>) {
        let passive = crate::backend::PASSIVE.load(SeqCst);
        if !passive {
            let mut quit = b.at_quit.lock().unwrap();
            if quit.is_none() { let real = self.real.clone(); *quit = Some(Box::new(move || { real.lock().unwrap().write_down(true, |v| write_later(unsaved_file(), v)); })); }
        }
        if let Some(n) = fake {
            if !passive && !self.real.lock().unwrap().write_down(false, |v| write_later(unsaved_file(), v)) { ctx.request_repaint_after(Duration::from_millis(300)); }
            self.files = None; if self.fake.as_ref().is_none_or(|f| f.0 != n) { self.fake = Some((n.into(), Default::default())); } return; }
        self.fake = None;
        let files = self.files.get_or_insert_with(|| b.files.clone());
        let desk = &mut *self.real.lock().unwrap();
        // (When its file couldn't be read at the start, it comes later; from then on it may be written again.)
        if let Some(v) = b.unsaved_code.lock().unwrap().take() { desk.load(&v); desk.wrote = Default::default(); set_unread(&unsaved_file(), false); files.ask(Ask::Watch(vec![])); desk.sent.clear(); } // (and what is on screen is read again)
        desk.wake.get_or_insert_with(|| ctx.clone());
        let any = desk.docs.values().any(|d| !d.live.is_empty());
        let (calls, live) = if any { ctx.request_repaint_after(Duration::from_millis(500)); (b.file_calls(), b.live_code()) } else { Default::default() };
        desk.news(files.take(), &calls, &|id| live.values().any(|v| v.id == id));
        for k in desk.docs.iter().filter(|(_, d)| !d.todo.is_empty()).map(|(k, _)| k.clone()).collect::<Vec<_>>() { desk.step(&k); }
        for (k, clean) in desk.docs.iter().map(|(k, d)| (k.clone(), d.clash.is_some() && !d.unsaved())).collect::<Vec<_>>() {
            if clean { desk.theirs(&k, false); } // (typed back to what it was: nothing of the user's is left to pick)
            if desk.docs[&k].again && desk.docs[&k].saving.is_none() && desk.docs[&k].live.is_empty() && desk.docs[&k].todo.is_empty() { if let Some(a) = desk.save(&k) { files.ask(a); } else { desk.docs.get_mut(&k).unwrap().again = false; } }
        }
        for (path, old, new) in std::mem::take(&mut desk.saves) { b.user_saved(path, old, new); }
        for a in desk.anew() { files.ask(a); }
        let want = desk.watched();
        if want.is_empty() { desk.sent.clear(); } else if want != desk.sent || desk.asked.is_none_or(|t| t.elapsed() > Duration::from_millis(900)) { files.ask(Ask::Watch(want.clone())); (desk.sent, desk.asked) = (want, Some(Instant::now())); }
        // Files nobody looked at for long make room (never one with unsaved text).
        while desk.docs.len() > 60 { let Some(k) = desk.docs.iter().filter(|(_, d)| !d.unsaved() && d.saving.is_none() && d.todo.is_empty() && d.live.is_empty() && d.seen.is_none_or(|t| t.elapsed().as_secs() > 60)).min_by_key(|(_, d)| d.seen).map(|(k, _)| k.clone()) else { break }; desk.docs.remove(&k); }
        if !passive && !desk.write_down(false, |v| write_later(unsaved_file(), v)) { ctx.request_repaint_after(Duration::from_millis(300)); }
    }
}

const LIST_W: f32 = 250.0;
const FILE_H: f32 = 27.0;

/// Below this width the lists go above the file, and below `HALVES_W` the two texts of a clash above each other.
const NARROW_W: f32 = 480.0;
const HALVES_W: f32 = 520.0;

/// The file a tool named, from the chat's folder when it is no full path, and without `..` in it.
fn full_path(p: &str, cwd: &str) -> String {
    let odd = p.split(['/', '\\']).any(|c| c == ".." || c == ".");
    let whole = std::path::Path::new(p).is_absolute();
    if if whole { !odd } else { cwd.is_empty() } { return p.to_string(); }
    let q = std::path::Path::new(cwd).join(p.replace('/', "\\"));
    if odd { std::path::absolute(&q).unwrap_or(q) } else { q }.to_string_lossy().into_owned()
}
/// A path on one line; one that doesn't fit into `w` loses its first folders, never its name.
fn path_line(p: &egui::Painter, name: &str, font: &egui::FontId, c: Color32, w: f32) -> Arc<egui::Galley> {
    let (mut rest, mut g) = (name, p.layout_no_wrap(name.to_string(), font.clone(), c));
    while g.size().x > w { let Some((_, tail)) = rest.split_once('/') else { break }; rest = tail; g = p.layout_no_wrap(format!("…/{tail}"), font.clone(), c); }
    g
}
/// One row of the two lists: a name (with the dot of unsaved text), line counts, and the dot where Claude is.
#[allow(clippy::too_many_arguments)]
fn file_row(ui: &mut egui::Ui, name: &str, unsaved: bool, indent: f32, color: Color32, on: bool, stats: &[(String, Color32)], dot: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), FILE_H), Sense::click());
    let p = ui.painter();
    if on { p.rect_filled(r, 6.0, PANEL3); } else if resp.hovered() { p.rect_filled(r, 6.0, PANEL2); }
    let mut right = r.right() - 9.0;
    if dot { p.circle_filled(egui::pos2(right - 3.5, r.center().y), 3.5, ACCENT); right -= 15.0; }
    for (s, c) in stats.iter().rev() { right -= p.text(egui::pos2(right, r.center().y), egui::Align2::RIGHT_CENTER, s, egui::FontId::proportional(12.0), *c).width() + 7.0; }
    let (x, font, c) = (r.left() + 9.0 + indent, egui::FontId::proportional(13.5), if on { *TEXT } else { color });
    if unsaved { right -= 14.0; }
    let g = path_line(p, name, &font, c, right - x);
    if unsaved { p.text(egui::pos2((x + g.size().x).min(right) + 4.0, r.center().y), egui::Align2::LEFT_CENTER, "●", font, c); }
    p.with_clip_rect(egui::Rect::from_min_max(r.min, egui::pos2(right, r.bottom())).intersect(p.clip_rect())).galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, c);
    resp
}
fn words(ui: &egui::Ui, r: egui::Rect, s: &str) { let g = ui.painter().layout(s.to_string(), egui::FontId::proportional(14.0), *DIM, (r.width() - 44.0).max(60.0)); ui.painter_at(r).galley(r.min + Vec2::new(22.0, 8.0), g, *DIM); }

pub fn show(ui: &mut egui::Ui, snap: &Snapshot, st: &mut CodeUi, chat: &str, cwd: &str, live: Option<&crate::chat::LiveView>) {
    let edits = snap.code.get(chat).cloned().unwrap_or_default();
    let wid = st.ids.get(chat).cloned().unwrap_or_else(|| chat.to_string()); // (for the ids of the widgets only)
    let far_demo = st.fake.as_ref().is_some_and(|f| f.0 == "code-far"); // (every file on another PC)
    let full = |p: &str| if far_demo { format!("\\\\build-pc\\work\\{}", basename(p)) } else { full_path(p, cwd) };
    let call = live.filter(|l| writes_file(l));
    let live = call.and_then(|l| l.path.as_deref()).map(full);
    let mut files: Vec<FileSum> = crate::code::files(&edits).into_iter().map(|f| FileSum { path: full(&f.path), ..f }).collect();
    // The file being written right now, before the transcript has the call.
    if let Some(p) = &live { if !files.iter().any(|f| norm_path(&f.path) == norm_path(p)) { files.insert(0, FileSum { path: p.clone(), ..Default::default() }); } }
    let busy = st.fake.is_some() || live.is_some() || snap.sessions.iter().any(|s| s.session_id == chat && s.level == Level::Busy);
    let claude = live.clone().or_else(|| files.first().map(|f| f.path.clone()));
    let at = claude.as_deref().filter(|_| busy).map(norm_path);
    let (desk, io) = match &st.fake { Some((name, d)) => { if !far_demo { fake_fill(&mut d.lock().unwrap(), name, cwd, &files); } if name == "code-project" { for d in ["src", "tests"] { st.unfolded.insert(norm_path(&full(d))); } st.project.insert(chat.into()); } if name == "code-back" { st.pick.entry(chat.into()).or_insert(full("src/theme.rs")); } (d.clone(), None) } None => (st.real.clone(), st.files.clone()) };
    let desk = &mut *desk.lock().unwrap();
    if st.fake.is_some() && !far_demo { for d in desk.docs.values_mut() { d.yes = true; } } // (no disk behind them)
    ui.ctx().request_repaint_after(Duration::from_secs(1)); // the watch on the file ends without a frame now and then

    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    ui.painter().rect(area, 10.0, PANEL, Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    let narrow = area.width() < NARROW_W;
    // (A file picked before the chat's folder was known gets its full path here.)
    let cur = st.pick.get(chat).map(|p| full(p)).or(claude.clone());
    let cur_key = cur.as_deref().map(norm_path);
    // The two texts of a clash need the room of the lists in a low pane; "Files" in the head brings the lists back, until a file is picked or "Both texts" is clicked.
    let list_h = (area.height() * 0.35).clamp(80.0, 200.0);
    let tight = narrow && area.height() - list_h - 50.0 < 240.0 && cur_key.as_ref().and_then(|k| desk.docs.get(k)).and_then(|d| d.clash.as_ref()).is_some_and(|c| c.disk.is_some());
    if !tight { st.listed.remove(chat); }
    let over = tight && !st.listed.contains(chat);
    let lists = egui::Rect::from_min_max(area.min, if over { area.right_top() } else if narrow { egui::pos2(area.right(), area.top() + list_h) } else { egui::pos2(area.left() + LIST_W.min(area.width() * 0.4), area.bottom()) });
    if over {} else if narrow { ui.painter().hline(area.x_range(), lists.bottom(), Stroke::new(1.0, LINE)); } else { ui.painter().vline(lists.right(), area.y_range(), Stroke::new(1.0, LINE)); }

    // ---- the two lists
    let mut picked = None;
    if !over {
    let left = egui::Rect::from_min_max(area.min + Vec2::splat(10.0), egui::pos2(lists.right() - 10.0, area.top() + 38.0));
    for (i, label) in [format!("Edited {}", files.len()), "Project".to_string()].into_iter().enumerate() {
        let w = (left.width() - 4.0) / 2.0;
        let r = egui::Rect::from_min_size(left.min + Vec2::new(i as f32 * (w + 4.0), 0.0), Vec2::new(w, 28.0));
        let (on, resp) = (st.project.contains(chat) == (i == 1), ui.interact(r, ui.make_persistent_id(("code-list", &wid, i)), Sense::click()));
        if on { ui.painter().rect_filled(r, 7.0, PANEL3); } else if resp.hovered() { ui.painter().rect_filled(r, 7.0, PANEL2); }
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(13.5), if on { *TEXT } else { *DIM });
        if resp.clicked() { if i == 1 { st.project.insert(chat.into()); } else { st.project.remove(chat); } }
    }
    let project = st.project.contains(chat);
    let root = norm_path(cwd);
    if project && !cwd.is_empty() { if let Some(io) = &io { if desk.tree_asked.get(&root).is_none_or(|t| t.elapsed() > Duration::from_secs(10)) { desk.tree_asked.insert(root.clone(), Instant::now()); io.ask(Ask::Tree(cwd.into())); } } }
    let list = egui::Rect::from_min_max(egui::pos2(area.left() + 6.0, left.bottom() + 8.0), egui::pos2(lists.right() - 6.0, lists.bottom() - 6.0));
    let unsaved = |p: &str| desk.docs.get(&norm_path(p)).is_some_and(Doc::unsaved);
    ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let say = |ui: &mut egui::Ui, s: &str| { ui.add_space(4.0); ui.label(RichText::new(s).size(13.0).color(DIM2)); };
        let scroll = egui::ScrollArea::vertical().id_salt(("code-files", &wid, project)).auto_shrink([false, false]);
        if !project {
            if files.is_empty() { return say(ui, "Nothing yet"); }
            scroll.show_rows(ui, FILE_H, files.len(), |ui, range| for f in &files[range] {
                let k = norm_path(&f.path);
                let stats: Vec<_> = [(f.added > 0).then(|| (format!("+{}", f.added), OK)), (f.removed > 0).then(|| (format!("−{}", f.removed), BAD))].into_iter().flatten().collect();
                let r = file_row(ui, &crate::code::short_path(&f.path, cwd), unsaved(&f.path), 0.0, *DIM, cur_key.as_ref() == Some(&k), &stats, at.as_ref() == Some(&k));
                let failed = if f.failed > 0 { format!("\n{} failed", f.failed) } else { String::new() };
                if r.on_hover_text(format!("{}\n{} edits{failed}", f.path, f.edits.len())).clicked() { picked = Some(f.path.clone()); }
            });
            return;
        }
        let Some(t) = desk.trees.get(&root) else { return say(ui, if cwd.is_empty() { "This chat's folder isn't known" } else { "Looking…" }) };
        if let Some(n) = &t.note { say(ui, n); ui.add_space(4.0); }
        if t.nodes.is_empty() { return say(ui, "No files here"); }
        let (mut rows, mut i) = (vec![], 0);
        while let Some(n) = t.nodes.get(i) { let k = norm_path(&full(&n.path)); let open = !n.dir || st.unfolded.contains(&k); i = if open { i + 1 } else { n.end }; rows.push((n, k, open)); }
        scroll.show_rows(ui, FILE_H, rows.len(), |ui, range| for (n, k, open) in &rows[range] {
            // On a folder that is shut the dot says: Claude is somewhere in here.
            let here = at.as_ref().is_some_and(|a| if n.dir { !open && a.strip_prefix(k.as_str()).is_some_and(|r| r.starts_with('\\')) } else { a == k });
            let r = file_row(ui, &n.name, !n.dir && unsaved(&full(&n.path)), 14.0 + n.depth as f32 * 14.0, if n.dir { *DIM2 } else { *DIM }, !n.dir && cur_key.as_ref() == Some(k), &[], here);
            if n.dir { let c = egui::pos2(r.rect.left() + 13.0 + n.depth as f32 * 14.0, r.rect.center().y); let v = if *open { [Vec2::new(-3.5, -2.0), Vec2::new(0.0, 2.0), Vec2::new(3.5, -2.0)] } else { [Vec2::new(-2.0, -3.5), Vec2::new(2.0, 0.0), Vec2::new(-2.0, 3.5)] }; ui.painter().line(v.iter().map(|v| c + *v).collect(), Stroke::new(1.3, *DIM2)); }
            if r.clicked() { if !n.dir { picked = Some(full(&n.path)); } else if *open { st.unfolded.remove(k); } else { st.unfolded.insert(k.clone()); } }
        });
    });
    }

    // ---- the file
    let right = egui::Rect::from_min_max(if narrow { egui::pos2(area.left() + 1.0, lists.bottom() + 1.0) } else { egui::pos2(lists.right() + 1.0, area.top() + 1.0) }, area.max - Vec2::splat(1.0));
    let body = egui::Rect::from_min_max(egui::pos2(right.left(), right.top() + 48.0), right.max);
    if let Some(p) = picked { st.listed.remove(chat); st.pick.insert(chat.into(), p); ui.ctx().request_repaint(); }
    let (Some(path), Some(k)) = (cur, cur_key) else { return words(ui, body, "No code changes in this chat yet. Files Claude writes or edits show up here; the others are under Project.") };
    let mut lost = Doc { say: Some("This chat's folder isn't known, so this file can't be found.".into()), ..Default::default() };
    let is_lost = io.is_some() && !std::path::Path::new(&path).is_absolute();
    if !is_lost && !desk.docs.contains_key(&k) { desk.docs.insert(k.clone(), Doc { path: path.clone(), ..Default::default() }); ui.ctx().request_repaint(); }
    let near = is_lost || desk.docs[&k].yes || desk.near(&path, cwd, io.as_deref());
    let d = if is_lost { &mut lost } else { desk.docs.get_mut(&k).unwrap() };
    if !is_lost && d.seen.is_none_or(|t| t.elapsed() > Duration::from_millis(2500)) { ui.ctx().request_repaint(); } // (watched from the next frame on)
    d.seen = Some(Instant::now());
    d.yes |= near;
    // Claude's code goes into the text as it is typed out; a call that failed takes it out again.
    if let Some((l, f)) = call.filter(|_| live.as_deref().map(norm_path).as_ref() == Some(&k)).and_then(|l| Some((l, l.full.as_ref()?))) { st.typed(ui, chat, l); d.write(&l.id, l.name == "Write", f, st.typed.get(chat).map_or(l.total, |t| t.shown as usize), l.written.is_some()); }
    if !d.live.is_empty() && !d.again && st.fake.as_ref().is_some_and(|f| f.0 == "code-wait") { if let Some(e) = &mut d.ed { e.text.type_text("// my own note\n"); d.again = true; } }
    let ends: Vec<End> = d.live.iter().map(|l| if edits.iter().any(|x| x.tool_id == l.id && x.state == crate::code::State::Failed) { End::Out } else { End::Stay }).collect();
    if ends.contains(&End::Out) { d.settle(None, ends); }
    if !st.pick.contains_key(chat) { if let (Some(e), Some(l)) = (&mut d.ed, d.live.iter().find(|l| call.is_some_and(|c| c.id == l.id))) { e.chase = e.text.mark(l.key); } }
    let mut x = right.right() - 14.0;
    if busy && claude.is_some() {
        let follow = !st.pick.contains_key(chat);
        let other = claude.as_deref().filter(|c| norm_path(c) != k).filter(|_| !narrow).map(|c| format!(" in {}", basename(c))).unwrap_or_default();
        let text = if follow { if narrow { "● Following" } else { "● Following Claude" }.to_string() } else { format!("Back to Claude{other}") };
        let g = ui.painter().layout_no_wrap(text, if follow { egui::FontId::proportional(13.5) } else { semibold(13.5) }, if follow { OK } else { *ON_ACCENT });
        let r = egui::Rect::from_min_size(egui::pos2(x - g.size().x - 26.0, right.top() + 9.0), Vec2::new(g.size().x + 26.0, 30.0));
        if !follow {
            ui.painter().rect_filled(r, 8.0, ACCENT);
            if ui.interact(r, ui.make_persistent_id(("code-follow", &wid)), Sense::click()).on_hover_text("Go with Claude from file to file again").clicked() { st.pick.remove(chat); ui.ctx().request_repaint(); }
        }
        ui.painter().galley(egui::pos2(r.left() + 13.0, r.center().y - g.size().y / 2.0), g, OK);
        x = r.left() - 10.0;
    }
    if tight {
        let r = egui::Rect::from_min_max(egui::pos2(right.left(), right.top() + 9.0), egui::pos2(x, right.top() + 39.0));
        let b = ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)), |ui| button(ui, if over { "Files" } else { "Both texts" }, Btn::Normal, true)).inner;
        x = b.rect.left() - 10.0;
        if b.on_hover_text(if over { "Show the two lists of files again" } else { "Your text and the file's, to pick one" }).clicked() { if over { st.listed.insert(chat.into()); } else { st.listed.remove(chat); } ui.ctx().request_repaint(); }
    }
    let head = ui.painter_at(egui::Rect::from_min_max(right.min, egui::pos2(x, body.top())));
    let waits = d.waits(snap, chat, call.map(|l| l.id.as_str()));
    let (note, c) = if let Some((s, _, ask)) = waits { (s.to_string(), if ask { YOU } else { *DIM }) } else { match d.err.as_ref().or(d.told.as_ref()) { Some(e) => (e.clone(), BAD), None if d.ed.is_some() && !d.there && d.clash.is_none() => (GONE.to_string(), *DIM2), None => (String::new(), *DIM2) } };
    // The dot and the note have their room first, the path what is left: at least a bit of it.
    let (at, mut dot) = (egui::pos2(right.left() + 22.0, right.top() + 24.0), if d.unsaved() { 16.0 } else { 0.0 });
    let ng = head.layout_no_wrap(note.clone(), egui::FontId::proportional(12.5), c);
    let room = x - at.x - dot;
    let g = path_line(&head, &crate::code::short_path(&path, cwd), &egui::FontId::proportional(14.0), *DIM, (room - if note.is_empty() { 0.0 } else { ng.size().x + 14.0 }).max(room * 0.4));
    let end = at.x + g.size().x.min(if note.is_empty() { room } else { (room - ng.size().x - 14.0).max(room * 0.4) });
    head.with_clip_rect(egui::Rect::from_min_max(right.min, egui::pos2(end, body.top()))).galley(egui::pos2(at.x, at.y - g.size().y / 2.0), g, *DIM);
    if d.unsaved() { head.text(egui::pos2(end + 4.0, at.y), egui::Align2::LEFT_CENTER, "●", egui::FontId::proportional(14.0), *DIM); } else { dot = 0.0; }
    let np = egui::pos2(end + dot + 14.0, at.y - ng.size().y / 2.0);
    let nr = egui::Rect::from_min_size(np, ng.size()).intersect(head.clip_rect());
    head.galley(np, ng, c);
    if !note.is_empty() {
        let told = waits.is_none() && d.err.is_none() && d.told.is_some();
        let r = ui.interact(nr, ui.make_persistent_id(("code-note", &wid)), if told { Sense::click() } else { Sense::hover() });
        if r.on_hover_text(if told { format!("{note}\n\nClick: hide this note") } else { waits.map_or(note, |w| w.1.into()) }).clicked() { d.told = None; }
    }
    if !d.yes && d.ed.is_none() {
        if far_file(ui, body, &(&wid, &k), d.kept.is_some(), &far_rows(&edits, call.filter(|_| live.as_deref().map(norm_path).as_ref() == Some(&k)), &|p| norm_path(&full(p)) == k)) { d.yes = true; st.pick.entry(chat.into()).or_insert(path); ui.ctx().request_repaint(); }
        return;
    }
    let hint = d.add_hint(cwd, io.as_deref()).map(|h| format!("\n\n{h}")).unwrap_or_default();
    let Some(e) = &mut d.ed else {
        let say = if live.as_deref().map(norm_path).as_ref() == Some(&k) && d.say.as_deref() == Some(GONE) { "Claude is writing this new file. It shows here as soon as it is on disk." } else { d.say.as_deref().unwrap_or("Opening…") };
        return words(ui, body, &format!("{say}{}{hint}", if hint.is_empty() { "" } else { "." }));
    };
    // (Under the lists there is no room for them: nobody picks blind.)
    if tight && !over { return words(ui, body, "This file changed while you had unsaved text. “Both texts” shows them, to pick one."); }
    let (mut mine, mut settle, mut looked) = (body, None, false);
    if let Some(c) = &mut d.clash {
        // The user's text on the left, the file's on the right (in a narrow pane: above and below), each with its button above it.
        let what = if c.disk.is_none() { format!("{}. Your text is safe here but can't be saved over it.{hint}", c.say) } else if c.there { "Claude changed this file while you had unsaved text. Pick one; until then nothing is saved.".to_string() } else { "This file was deleted while you had unsaved text. Pick one; until then nothing is saved.".to_string() };
        let g = ui.painter().layout(what, egui::FontId::proportional(12.5), YOU, body.width() - 36.0);
        let both = egui::Rect::from_min_max(egui::pos2(body.left(), body.top() + g.size().y + 4.0), body.max);
        let tall = body.width() < HALVES_W && both.height() >= 170.0; // (lower: neither would show two lines)
        // Room for the buttons but not for two lines of each text: no buttons either.
        if c.disk.is_some() && (both.height() < 82.0 || (!tall && both.width() < 240.0)) { return words(ui, body, "This file changed while you had unsaved text. Make this pane bigger to see both and pick one."); }
        ui.painter_at(body).galley(egui::pos2(body.left() + 22.0, body.top() - 2.0), g, YOU);
        // (Nothing to pick: the user's text has all the room, and the lists stay.)
        if c.disk.is_none() { mine = both; } else {
        let halves = if tall { both.split_top_bottom_at_fraction(0.5) } else { both.split_left_right_at_x(both.center().x.round()) };
        for (i, h) in [halves.0, halves.1].into_iter().enumerate() {
            let r = egui::Rect::from_min_max(h.min + Vec2::new(22.0, 0.0), egui::pos2(h.right() - 14.0, h.top() + 34.0));
            let label = match (i, c.there) { (0, _) => "Yours", (_, true) => "On disk", _ => "Deleted" };
            ui.painter_at(r).text(r.left_center(), egui::Align2::LEFT_CENTER, label, semibold(13.0), *TEXT);
            ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)), |ui| {
                let (text, tip) = if i == 0 { ("Keep mine", "Your text stays; Ctrl+S then writes it over the file") } else { ("Take Claude's", "Your text goes; Ctrl+Z brings it back") };
                if button(ui, text, Btn::Normal, true).on_hover_text(tip).clicked() { settle = Some(i == 0); }
            });
        }
        if tall { ui.painter().hline(both.x_range(), halves.1.top(), Stroke::new(1.0, LINE)); } else { ui.painter().vline(halves.1.left(), both.y_range(), Stroke::new(1.0, LINE)); }
        let under = |h: egui::Rect| egui::Rect::from_min_max(h.min + Vec2::new(1.0, 38.0), h.max);
        mine = under(halves.0);
        let other = under(halves.1);
        let id = ui.make_persistent_id(("code-theirs", &wid, &k));
        if c.there { looked = ui.scope_builder(egui::UiBuilder::new().max_rect(other), |ui| editor::show(ui, &mut c.ed, id, true)).inner.touched; }
        }
    }
    let id = ui.make_persistent_id(("code-mine", &wid, &k));
    let out = ui.scope_builder(egui::UiBuilder::new().max_rect(mine), |ui| editor::show(ui, e, id, false)).inner;
    if out.edited { d.err = None; }
    // Whoever looks around in a file stays with it: Claude's next one doesn't take its place under the cursor.
    if out.edited || out.touched || looked { st.pick.entry(chat.into()).or_insert(path); }
    match settle { Some(true) => desk.keep(&k), Some(false) => desk.theirs(&k, true), None => {} }
    if out.save { if let Some(a) = desk.save(&k) { match (&io, a) { (Some(io), a) => io.ask(a), (None, Ask::Save { path, .. }) => desk.got(Got::Saved(path, Saved::Done(1))), _ => {} } } }
    if settle.is_some() || out.save { ui.ctx().request_repaint(); }
}

/// So many lines of a file that isn't opened show at most (the newest), and so much of each.
const FAR_ROWS: usize = 2000;
const FAR_LINE: usize = 1000;
const LEFT_OUT: &str = "… (lines left out here)";
/// What the log has of the chat's calls to the file `is` says yes to, and the call that runs, as rows of a diff; '@' = a heading.
fn far_rows<'a>(edits: &'a [crate::code::Edit], call: Option<&'a crate::chat::LiveView>, is: &dyn Fn(&str) -> bool) -> Vec<(char, &'a str)> {
    use crate::code::State;
    let mut out = vec![]; // (the last row first)
    if let Some(l) = call.filter(|l| !edits.iter().any(|e| e.tool_id == l.id)) {
        // (`code` and `old` are only a part of a long one.)
        let (old, new) = l.full.as_ref().map_or((l.old.as_deref().unwrap_or(""), l.code.as_str()), |f| (f.0.as_str(), f.1.as_str()));
        let part = l.full.is_none() && l.lines > new.split('\n').count();
        let mut rows = |t: &'a str, sign| { let t = t.strip_suffix('\n').unwrap_or(t); if !t.is_empty() { out.extend(t.rsplit('\n').take(FAR_ROWS + 1).map(|t| (sign, t))); } };
        rows(new, '+'); rows(if part { "" } else { old }, '-');
        if out.len() > FAR_ROWS || part { out.truncate(FAR_ROWS); out.push(('@', LEFT_OUT)); }
        out.push(('@', "Claude's change now"));
    }
    for e in edits.iter().rev().filter(|e| is(&e.path)) {
        if out.len() >= FAR_ROWS { out.push(('@', "Earlier changes aren't shown")); break; }
        if e.cut > 0 { out.push(('@', LEFT_OUT)); }
        for (i, h) in e.hunks.iter().enumerate().rev() { out.extend(h.lines.iter().rev().filter_map(|l| Some((l.chars().next()?, l.get(1..).unwrap_or(""))))); if i > 0 { out.push(('@', "…")); } }
        if out.len() > FAR_ROWS { out.truncate(FAR_ROWS); out.push(('@', LEFT_OUT)); }
        out.push(('@', match e.state { State::Done => "Changed", State::Running => "Not done yet", State::Failed => "Didn't go through" }));
    }
    out.reverse(); out
}
/// Instead of a file on another PC: why it isn't open, the button that opens it (true = clicked), and what Claude's calls say of it.
fn far_file(ui: &mut egui::Ui, body: egui::Rect, id: &dyn std::fmt::Debug, kept: bool, rows: &[(char, &str)]) -> bool {
    let mut say = "This file isn't on this PC's drives. Opening it can sign you in to the PC in its path, so it stays closed until you click. Below is what Claude's calls say.".to_string();
    if kept { say += " Your unsaved text of it is kept and shows then, too."; }
    let r = body.shrink2(Vec2::new(22.0, 6.0)).intersect(body);
    ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(body));
        let open = button(ui, "Open it", Btn::Normal, false).clicked(); // (first: a low pane has no room for more)
        ui.add_space(6.0);
        ui.label(RichText::new(say).size(13.5).color(*DIM));
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        let (font, w) = (egui::FontId::monospace(12.0), ui.available_width());
        egui::ScrollArea::vertical().id_salt(("code-far", format!("{id:?}"))).auto_shrink([false, false]).stick_to_bottom(true).show_rows(ui, ROW, rows.len(), |ui, range| for (sign, t) in &rows[range] {
            let (r, _) = ui.allocate_exact_size(Vec2::new(w, ROW), Sense::hover());
            let p = ui.painter_at(r);
            let t = t.char_indices().nth(FAR_LINE).map_or(*t, |(i, _)| &t[..i]);
            if *sign == '@' { p.text(r.left_center(), egui::Align2::LEFT_CENTER, t, egui::FontId::proportional(12.5), *DIM2); continue; }
            code_line(&p, r, &font, 4.0, *sign, t, match sign { '-' => Some(alpha(BAD, 0.12)), '+' => Some(alpha(OK, 0.10)), _ => None }, false);
        });
        open
    }).inner
}

fn short_in(path: &str, cwd: &str) -> bool { norm_path(path).strip_prefix(&norm_path(cwd)).is_some_and(|r| r.starts_with('\\')) }
const DEMO_FILE: &str = "//! Recently used items, newest first.\nuse std::collections::HashSet;\n\npub const LIMIT: usize = 12;\n\npub struct Row { pub id: u64, pub label: String, pub when: f64 }\n\npub fn recent(items: Vec<Item>) -> Vec<Row> {\n    let mut seen = HashSet::new();\n    let mut out = Vec::with_capacity(items.len());\n    for it in items {\n        if it.hidden { continue; }\n        let key = (it.kind, it.name.to_lowercase());\n        if !seen.insert(key) { continue; }\n        out.push(Row { id: it.id, label: it.name.clone(), when: it.ts });\n    }\n    out.sort_by(|a, b| b.when.total_cmp(&a.when));\n    out.truncate(LIMIT);\n    out\n}\n\n// Größe – naïve │ 日本 │ a tab:\t│ a hidden letter:\u{200b}│\n";
/// Demo and public mode: the made-up project of a chat in `cwd`, with a text for each of its files. `CATZ_DEMO_FIND=<words>` opens the find bar on them.
fn fake_fill(desk: &mut Desk, name: &str, cwd: &str, edited: &[FileSum]) {
    let root = norm_path(cwd);
    let new = |desk: &Desk, p: &str| !desk.docs.get(&norm_path(p)).is_some_and(|d| d.ed.is_some());
    if desk.trees.contains_key(&root) && !edited.iter().any(|f| new(desk, &f.path)) { return; }
    let mut all: Vec<String> = ["src/main.rs", "src/recent.rs", "src/ui/sidebar.rs", "src/theme.rs", "tests/recent.rs", "Cargo.toml", "README.md"].map(String::from).to_vec();
    // (Each chat of the project brings its own files; those of the others stay.)
    for d in desk.docs.values().filter(|d| short_in(&d.path, cwd)) { let p = crate::code::short_path(&d.path, cwd); if !all.contains(&p) { all.push(p); } }
    for f in edited { let p = crate::code::short_path(&f.path, cwd); if !all.contains(&p) { all.push(p); } }
    for p in &all {
        let raw = match p.rsplit('.').next() { Some("rs") => DEMO_FILE, Some("toml") => "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n", _ => "# Demo project\nShows the items you used last.\n" };
        let disk = |raw: &str, hash| Arc::new(Disk { hash, raw: raw.into(), enc: Enc::Utf8 });
        let path = full_path(p, cwd);
        let k = norm_path(&path);
        if !new(desk, &path) { continue; }
        let mut e = Editor::new(p, disk(raw, 1));
        if let Some(q) = std::env::var("CATZ_DEMO_FIND").ok().filter(|_| name.starts_with("code")) { e.find_now(&q); }
        desk.docs.insert(k.clone(), Doc { path, ed: Some(e), there: true, ..Default::default() });
        if name == "code-clash" && p == "src/recent.rs" {
            desk.docs.get_mut(&k).unwrap().ed.as_mut().unwrap().text.type_text("// my own note\n");
            { let t = &mut desk.docs.get_mut(&k).unwrap().ed.as_mut().unwrap().text; let (a, b) = t.place_of("12;").unwrap(); t.select(a, b); t.type_text("8;"); }
            desk.read(&k, Read::Text(disk(&raw.replace("LIMIT: usize = 12", "LIMIT: usize = 20").replace("        if it.hidden { continue; }\n", ""), 2)));
        }
    }
    desk.trees.insert(root, Arc::new(Tree { nodes: tree_of(&all), note: None }));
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

/// `--bench`: how long the UI thread is held by a file of 16 MB: the longest of the calls, with the frame that draws the editors after it, and how long
/// it took until the text was there (the threads' work).
pub fn bench() {
    let line = |i: usize| match i % 5 { 0 => format!("fn step_{i}(items: &[Item], at: usize) -> Option<Row> {{\n"), 1 => format!("    let key = (items[at].kind, \"name {i}\"); // the {i}th\n"), 2 => "    if at >= items.len() { return None; }\n".into(), 3 => "    Some(Row { id: 1, label: key.1.into(), when: 0.5 })\n".into(), _ => "}\n".into() };
    let mut raw = String::new(); let mut i = 0; while raw.len() < (16 << 20) - 200 { raw += &line(i); i += 1; }
    println!("Code tab, {} MB, {i} lines:", raw.len() >> 20);
    let disk = |raw: String, hash| Read::Text(Arc::new(Disk { hash, raw, enc: Enc::Utf8 }));
    // Every 400th line another one, and a new line now and then.
    let other = |n: usize| (0..i).map(|k| if k % 400 == n { format!("{}// changed {n}\n", line(k)) } else { line(k) }).collect::<String>();
    let mut d = Desk::default(); d.docs.insert("a.rs".into(), Doc { path: "a.rs".into(), ..Default::default() });
    let ctx = egui::Context::default();
    let frame = |d: &mut Desk| {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1400.0, 1000.0))), ..Default::default() };
        let mut o = ctx.clone().run_ui(input, |ui| for d in d.docs.values_mut() {
            let halves = ui.available_rect_before_wrap().split_left_right_at_fraction(0.5);
            if let Some(c) = &mut d.clash { ui.scope_builder(egui::UiBuilder::new().max_rect(halves.1), |ui| editor::show(ui, &mut c.ed, egui::Id::unique("bench-theirs"), true)); }
            if let Some(e) = &mut d.ed { ui.scope_builder(egui::UiBuilder::new().max_rect(halves.0), |ui| editor::show(ui, e, egui::Id::unique("bench-mine"), false)); }
        });
        o.textures_delta.clear();
        std::hint::black_box(ctx.tessellate(o.shapes, o.pixels_per_point));
    };
    let t = |what: &str, d: &mut Desk, f: &mut dyn FnMut(&mut Desk)| {
        frame(d);
        let (from, mut call, mut whole) = (Instant::now(), Duration::ZERO, Duration::ZERO);
        let mut one = |d: &mut Desk, f: &mut dyn FnMut(&mut Desk)| { let s = Instant::now(); f(d); call = call.max(s.elapsed()); frame(d); whole = whole.max(s.elapsed()); };
        one(d, f);
        while d.docs.values().any(|d| d.working) { std::thread::sleep(Duration::from_millis(3)); one(d, &mut |d| d.pump()); }
        println!("  {what}: {call:.1?}, with its frame {whole:.1?}, there after {:.0?}", from.elapsed());
    };
    let ed = |d: &mut Desk, f: &dyn Fn(&mut Editor)| f(d.docs.get_mut("a.rs").unwrap().ed.as_mut().unwrap());
    let news = |d: &mut Desk, what: &str, r: Read| { let mut r = Some(r); t(what, d, &mut |d| d.got(Got::Read("a.rs".into(), r.take().unwrap()))); };
    news(&mut d, "open", disk(raw.clone(), 1));
    news(&mut d, "changed on disk", disk(other(1), 2));
    t("type a letter", &mut d, &mut |d| ed(d, &|e| e.text.type_text("x")));
    t("a new line", &mut d, &mut |d| ed(d, &|e| e.text.newline()));
    t("written down", &mut d, &mut |d| { d.write_down(true, |v| { std::hint::black_box(&v); }); });
    news(&mut d, "changed under unsaved text", disk(other(2), 3));
    news(&mut d, "changed again", disk(other(3), 4));
    t("take Claude's", &mut d, &mut |d| d.theirs("a.rs", true));
    t("undo that", &mut d, &mut |d| ed(d, &|e| { e.text.undo(); }));
    t("save", &mut d, &mut |d| { std::hint::black_box(d.save("a.rs")); });
    t("saved", &mut d, &mut |d| d.got(Got::Saved("a.rs".into(), Saved::Done(9))));
    news(&mut d, "every line another", disk((0..i).map(|k| format!("// {}", line(k))).collect(), 10));
    t("undo that", &mut d, &mut |d| ed(d, &|e| { e.text.undo(); }));
    t("closed", &mut d, &mut |d| d.docs.clear());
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

    fn disk(raw: &str) -> Read { Read::Text(Arc::new(Disk { hash: raw.bytes().fold(7, |h, b| h * 31 % 1_000_003 + b as u64), raw: raw.into(), enc: Enc::Utf8 })) }
    fn open(raw: &str) -> Desk { let mut d = Desk::default(); d.docs.insert("a".into(), Doc { path: "a".into(), ..Default::default() }); d.read("a", disk(raw)); d }
    fn typed(d: &mut Desk, s: &str) { d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.type_text(s); }
    fn raw(d: &Desk) -> String { d.docs["a"].ed.as_ref().unwrap().text.raw() }

    #[test]
    fn a_file_changed_under_the_editor() {
        let mut d = open("one\n");
        d.read("a", disk("two\n")); assert_eq!((raw(&d).as_str(), d.docs["a"].unsaved()), ("two\n", false), "nothing typed: it follows the disk");
        typed(&mut d, "mine "); d.read("a", disk("claude\n"));
        assert_eq!(raw(&d), "mine two\n"); assert_eq!(d.docs["a"].clash.as_ref().unwrap().ed.text.raw(), "claude\n"); assert!(d.save("a").is_none(), "Ctrl+S waits for the choice");
        // What Claude's next message says the user changed: against what the file held right before, so none of Claude's lines.
        { let mut d = open("one\ntwo\nthree\n"); typed(&mut d, "my "); assert!(d.save("a").is_some()); d.read("a", disk("one\ntwo\n3\n")); d.got(Got::Saved("a".into(), Saved::Clash(disk("one\ntwo\n3\n")))); assert!(d.saves.is_empty()); assert!(d.save("a").is_some()); d.got(Got::Saved("a".into(), Saved::Done(5)));
          let s = d.saves.pop().unwrap(); assert_eq!((s.0.as_str(), s.1.raw.as_str(), s.2.raw.as_str(), s.2.hash, d.saves.len()), ("a", "one\ntwo\n3\n", "my one\ntwo\n3\n", 5, 0)); }
        // Keep mine: saved over what is there now.
        d.keep("a"); let Read::Text(t) = disk("claude\n") else { panic!() };
        assert!(matches!(d.save("a"), Some(Ask::Save { base, raw, .. }) if base == Some(t.hash) && raw == "mine two\n"));
        typed(&mut d, "x"); assert!(d.save("a").is_none()); assert!(d.docs["a"].again); d.got(Got::Saved("a".into(), Saved::Done(5))); assert!(d.docs["a"].unsaved(), "typed on meanwhile"); assert_eq!(d.docs["a"].base(), Some(5));
        // The save finds another text; Take Claude's can be undone.
        assert!(d.save("a").is_some()); d.got(Got::Saved("a".into(), Saved::Clash(disk("later\n")))); assert!(d.docs["a"].clash.is_some());
        let mine = raw(&d); d.theirs("a", true); assert_eq!((raw(&d).as_str(), d.docs["a"].unsaved()), ("later\n", false)); assert!(d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.undo()); assert_eq!(raw(&d), mine);
        // Deleted: kept, and written as a new file.
        d.read("a", Read::Gone); assert!(d.docs["a"].clash.is_some()); d.keep("a"); assert!(matches!(d.save("a"), Some(Ask::Save { base: None, .. })));
        d.got(Got::Saved("a".into(), Saved::Failed("held".into()))); assert_eq!(d.docs["a"].err.as_deref(), Some("Not saved: held")); assert!(d.docs["a"].unsaved());
        d.read("a", Read::No("Too big".into())); assert_eq!(raw(&d), mine); d.keep("a"); assert!(d.docs["a"].clash.is_some() && d.save("a").is_none(), "nothing to keep it over");
        let mut d = open("one\n"); d.read("a", Read::Gone); assert_eq!(d.docs["a"].say.as_deref(), Some(GONE));
    }
    /// Claude's call `id` as far as `shown` letters.
    fn writes(d: &mut Desk, id: &str, old: &str, new: &str, shown: usize) { d.docs.get_mut("a").unwrap().write(id, old.is_empty(), &(old.into(), new.into()), shown, true); }
    fn put(d: &mut Desk, at: &str, s: &str) { let t = &mut d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text; let p = t.place_of(at).unwrap().0; t.select(p, p); t.type_text(s); }
    fn undo(d: &mut Desk) -> bool { d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.undo() }
    #[test]
    fn typing_while_claude_writes() {
        for nl in ["\n", "\r\n"] {
            let f = |s: &str| s.replace('\n', nl);
            let start = || { let mut d = open(&f("one\ntwo\nthree\nfour\n")); writes(&mut d, "1", "two\n", "2a\n2b\n2c\n", 4); assert_eq!((raw(&d), d.docs["a"].unsaved()), (f("one\n2a\n2\nthree\nfour\n"), false)); d };
            let done = f("one\n2a\n2b\n2c\nthree\nfour\n");
            // Nobody typed: it is the file's text, and nothing to take back.
            let mut d = start(); d.read("a", disk(&done)); assert_eq!((raw(&d), d.docs["a"].unsaved()), (done.clone(), false)); assert!(!undo(&mut d)); writes(&mut d, "1", "two\n", "2a\n2b\n2c\n", 9); assert_eq!(raw(&d), done, "not put in twice");
            // Elsewhere, above and below; in the piece; on the line being written.
            for (at, s, end) in [("one", "my ", "my one\n2a\n2b\n2c\nthree\nfour\n"), ("four", "x\n", "one\n2a\n2b\n2c\nthree\nx\nfour\n"), ("2a", "my ", "one\nmy 2a\n2b\n2c\nthree\nfour\n"), ("2\n", "my ", "one\n2a\nmy 2b\n2c\nthree\nfour\n")] {
                let mut d = start(); put(&mut d, at, s); writes(&mut d, "1", "two\n", "2a\n2b\n2c\n", 7); assert!(d.save("a").is_none() && d.docs["a"].again, "Ctrl+S waits for Claude");
                d.read("a", disk(&done)); assert_eq!((raw(&d), d.docs["a"].unsaved(), d.docs["a"].clash.is_none()), (f(end), true, true), "{at}"); assert!(d.save("a").is_some());
                assert!(undo(&mut d)); assert_eq!((raw(&d), d.docs["a"].unsaved()), (done.clone(), false), "{at}: Ctrl+Z takes back the user's own");
            }
            // It fails: Claude's piece goes, the user's text stays. Typed into the piece itself: all of it stays, unsaved.
            let mut d = start(); fails(&mut d); assert_eq!((raw(&d), d.docs["a"].unsaved()), (f("one\ntwo\nthree\nfour\n"), false));
            let mut d = start(); put(&mut d, "four", "my "); fails(&mut d); assert_eq!((raw(&d), d.docs["a"].unsaved()), (f("one\ntwo\nthree\nmy four\n"), true));
            let mut d = start(); put(&mut d, "2a", "my "); assert!(fails(&mut d)); assert_eq!((raw(&d), d.docs["a"].unsaved()), (f("one\nmy two\nthree\nfour\n"), true), "right before it is not in it");
            let mut d = start(); put(&mut d, "a", "my "); assert!(!fails(&mut d)); assert_eq!((raw(&d), d.docs["a"].unsaved()), (f("one\n2my a\n2\nthree\nfour\n"), true));
        }
        let mut d = open("twofold\ntwo\n"); writes(&mut d, "1", "two\n", "2\n", 1); assert_eq!(raw(&d), "twofold\n2\n");
        // A new file, a whole file written again, and one that fails.
        let mut d = Desk::default(); d.docs.insert("a".into(), Doc { path: "a".into(), ..Default::default() }); d.read("a", Read::Gone); writes(&mut d, "1", "", "x\ny\n", 3); assert_eq!(raw(&d), "x\ny"); d.read("a", Read::Gone); assert_eq!(raw(&d), "x\ny"); d.read("a", disk("x\ny\n")); assert_eq!((raw(&d).as_str(), d.docs["a"].unsaved()), ("x\ny\n", false));
        writes(&mut d, "2", "", "z\n", 1); assert_eq!(raw(&d), "z"); d.read("a", disk("z\n")); assert_eq!((raw(&d).as_str(), d.docs["a"].unsaved()), ("z\n", false));
        let mut d = Desk::default(); d.docs.insert("a".into(), Doc { path: "a".into(), ..Default::default() }); d.read("a", Read::Gone); writes(&mut d, "1", "", "x\n", 1); fails(&mut d); assert!(d.docs["a"].ed.is_none());
        // Changed on both sides without a call on screen: put together, unless it is the same line.
        let mut d = open("one\ntwo\nthree\n"); typed(&mut d, "my "); d.read("a", disk("one\ntwo\n3\n")); assert_eq!((raw(&d).as_str(), d.docs["a"].unsaved(), d.docs["a"].clash.is_none()), ("my one\ntwo\n3\n", true, true)); assert!(undo(&mut d)); assert!(!d.docs["a"].unsaved());
    }
    /// What a review found: each of these crashed, lost text or saved the wrong one.
    #[test]
    fn what_must_not_happen_while_claude_writes() {
        let start = || { let mut d = open("one\ntwo\nthree\n"); writes(&mut d, "1", "two\n", "a long new line\nb\n", 11); d };
        // Claude's place lies in what the user replaces.
        let mut d = start(); { let t = &mut d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text; t.select_all(); t.type_text("é\né"); } writes(&mut d, "1", "two\n", "a long new line\nb\n", 17);
        // It fails after a Ctrl+S, and the user had typed in it: half a piece isn't saved.
        let mut d = start(); put(&mut d, "long", "my "); assert!(d.save("a").is_none() && d.docs["a"].again); assert!(!fails(&mut d)); assert!(!d.docs["a"].again && d.docs["a"].told.is_some());
        // What is kept for the next start is the user's alone.
        let mut d = start(); put(&mut d, "three", "my "); assert_eq!(d.to_json()["files"][0]["raw"], "one\ntwo\nmy three\n");
        // Ctrl+S finds another text, and the two go together: it is saved after all.
        let mut d = open("one\ntwo\nthree\n"); typed(&mut d, "my "); assert!(d.save("a").is_some()); d.got(Got::Saved("a".into(), Saved::Clash(disk("one\ntwo\n3\n")))); assert!(d.docs["a"].again && d.docs["a"].clash.is_none()); assert!(matches!(d.save("a"), Some(Ask::Save { raw, .. }) if raw == "my one\ntwo\n3\n"));
        // The user's own copy of what Claude replaces stays.
        let mut d = open("one\ntwo\n"); typed(&mut d, "two\n"); writes(&mut d, "1", "two\n", "2\n", 1); assert_eq!(raw(&d), "two\none\ntwo\n"); d.read("a", disk("one\n2\n")); assert_eq!(raw(&d), "two\none\n2\n");
        // Other line ends on the disk are for the user to pick.
        let mut d = open("one\r\ntwo\r\n"); typed(&mut d, "my "); d.read("a", disk("one\ntwo\n")); assert!(d.docs["a"].clash.is_some());
    }
    /// The call failed.
    fn fails(d: &mut Desk) -> bool { let d = d.docs.get_mut("a").unwrap(); let n = d.live.len(); d.settle(None, vec![End::Out; n]) }
    /// As `writes`, but Claude isn't done with the call: `new` is what has come so far.
    fn part(d: &mut Desk, id: &str, old: &str, new: &str) { d.docs.get_mut("a").unwrap().write(id, old.is_empty(), &(old.into(), new.into()), 999, false); }
    /// What the chats say of the calls, and the file is read once more after a good result: it holds what was read last.
    fn results(d: &mut Desk, all: &[(&str, CallState)]) {
        let c: Vec<_> = all.iter().map(|(id, state)| FileCall { id: id.to_string(), state: *state, view: None, held: false }).collect();
        d.heard(&c, &|_| false);
        let now = { let d = &d.docs["a"]; d.aside.clone().or_else(|| d.ed.as_ref().map(|e| e.text.base().clone())) }; if let Some(t) = now { answer(d, &t.raw); }
    }
    /// What was asked for once more after a good result comes: the file holds `now`.
    fn answer(d: &mut Desk, now: &str) { for a in d.anew() { let Ask::Anew(p, of) = a else { panic!() }; d.got(Got::Anew(p, of)); d.read("a", disk(now)); } }
    fn redo(d: &mut Desk) -> bool { d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.redo() }
    fn state(d: &Desk) -> (String, bool, bool) { (raw(d), d.docs["a"].unsaved(), d.docs["a"].clash.is_some()) }
    fn is(s: &str, unsaved: bool, clash: bool) -> (String, bool, bool) { (s.into(), unsaved, clash) }
    #[test]
    fn somebody_else_writes_the_file_while_claude_does() {
        for mine in [false, true] {
            let me = |s: &str| if mine { s.replace("four", "my four") } else { s.to_string() };
            let mut d = open("one\ntwo\nthree\nfour\n"); if mine { put(&mut d, "four", "my "); }
            part(&mut d, "1", "two\n", "2a\n2");
            d.read("a", disk("zero\none\ntwo\nthree\nfour\n")); assert_eq!(state(&d), is(&me("zero\none\n2a\n2\nthree\nfour\n"), mine, false), "merged, and Claude's piece stays");
            part(&mut d, "1", "two\n", "2a\n2b\n2"); assert_eq!(raw(&d), me("zero\none\n2a\n2b\n2\nthree\nfour\n"), "it is drawn on");
            writes(&mut d, "1", "two\n", "2a\n2b\n2c\n", 999); d.read("a", disk("zero\none\n2a\n2b\n2c\nthree\nfour\n")); assert_eq!(state(&d), is(&me("zero\none\n2a\n2b\n2c\nthree\nfour\n"), mine, false));
            assert_eq!(undo(&mut d), mine); assert_eq!(state(&d), is("zero\none\n2a\n2b\n2c\nthree\nfour\n", false, false));
        }
        // Written to its end, but it isn't in the file yet: told by the text. And it fails after that: the other's change stays.
        let mut d = open("one\ntwo\n"); writes(&mut d, "1", "two\n", "2\n", 9); d.read("a", disk("zero\none\ntwo\n")); assert_eq!(raw(&d), "zero\none\n2\n"); fails(&mut d); assert_eq!(state(&d), is("zero\none\ntwo\n", false, false));
        // What Claude replaces is gone: its piece goes, too.
        let mut d = open("one\ntwo\n"); part(&mut d, "1", "two\n", "2"); d.read("a", disk("one\n")); assert_eq!(state(&d), is("one\n", false, false));
    }
    #[test]
    fn two_calls_in_one_file() {
        let start = || { let mut d = open("one\ntwo\nthree\nfour\n"); writes(&mut d, "1", "two\n", "2a\n2b\n", 999); writes(&mut d, "2", "four\n", "4a\n4b\n", 4); assert_eq!(state(&d), is("one\n2a\n2b\nthree\n4a\n4\n", false, false)); d };
        // They land one after the other, at once, or the other way round.
        let mut d = start(); d.read("a", disk("one\n2a\n2b\nthree\nfour\n")); assert_eq!(state(&d), is("one\n2a\n2b\nthree\n4a\n4\n", false, false)); writes(&mut d, "2", "four\n", "4a\n4b\n", 999); d.read("a", disk("one\n2a\n2b\nthree\n4a\n4b\n")); assert_eq!(state(&d), is("one\n2a\n2b\nthree\n4a\n4b\n", false, false)); assert!(!undo(&mut d));
        let mut d = start(); d.read("a", disk("one\n2a\n2b\nthree\n4a\n4b\n")); assert_eq!(state(&d), is("one\n2a\n2b\nthree\n4a\n4b\n", false, false));
        let mut d = start(); d.read("a", disk("one\ntwo\nthree\n4a\n4b\n")); assert_eq!(state(&d), is("one\n2a\n2b\nthree\n4a\n4b\n", false, false)); d.read("a", disk("one\n2a\n2b\nthree\n4a\n4b\n")); assert_eq!(state(&d), is("one\n2a\n2b\nthree\n4a\n4b\n", false, false));
        // With the user's own text; Ctrl+S waits for both, and what is kept for the next start is theirs alone.
        let mut d = start(); put(&mut d, "three", "my "); assert_eq!(d.to_json()["files"][0]["raw"], "one\ntwo\nmy three\nfour\n"); d.read("a", disk("one\n2a\n2b\nthree\nfour\n")); assert_eq!(state(&d), is("one\n2a\n2b\nmy three\n4a\n4\n", true, false)); assert!(d.save("a").is_none());
        assert_eq!(d.to_json()["files"][0]["raw"], "one\n2a\n2b\nmy three\nfour\n");
        d.read("a", disk("one\n2a\n2b\nthree\n4a\n4b\n")); assert_eq!(state(&d), is("one\n2a\n2b\nmy three\n4a\n4b\n", true, false)); assert!(d.save("a").is_some()); assert!(undo(&mut d)); assert!(!d.docs["a"].unsaved());
        // The second one changes what the first one wrote.
        let mut d = open("one\ntwo\n"); writes(&mut d, "1", "two\n", "2a\n2b\n", 3); writes(&mut d, "2", "2b\n", "2c\n", 1); assert_eq!(raw(&d), "one\n2a\n2\n"); writes(&mut d, "2", "2b\n", "2c\n", 9); d.read("a", disk("one\n2a\n2b\n")); assert_eq!(state(&d), is("one\n2a\n2c\n", false, false)); d.read("a", disk("one\n2a\n2c\n")); assert_eq!(state(&d), is("one\n2a\n2c\n", false, false));
    }
    #[test]
    fn ctrl_y_stays_while_claude_writes() {
        for (at, all) in [("one", "my one\n2a\n2b\nthree\n"), ("three", "one\n2a\n2b\nmy three\n")] {
            let mut d = open("one\ntwo\nthree\n"); put(&mut d, at, "my "); assert!(undo(&mut d));
            writes(&mut d, "1", "two\n", "2a\n2b\n", 1); writes(&mut d, "1", "two\n", "2a\n2b\n", 4); assert!(redo(&mut d), "{at}"); writes(&mut d, "1", "two\n", "2a\n2b\n", 9); assert_eq!(raw(&d), all);
            assert!(undo(&mut d)); d.read("a", disk("one\n2a\n2b\nthree\n")); assert!(!d.docs["a"].unsaved()); assert!(redo(&mut d)); assert_eq!(state(&d), is(all, true, false));
        }
        // A step inside what Claude replaced can't come again.
        let mut d = open("one\ntwo\nthree\n"); put(&mut d, "wo", "x"); assert!(undo(&mut d)); writes(&mut d, "1", "two\n", "2a\n2b\n", 4); assert!(!redo(&mut d));
    }
    #[test]
    fn a_call_that_fails_gives_the_undo_back() {
        // Typed and saved, so Claude replaces the very words.
        let start = || { let mut d = open("one\nt\nthree\nfour\nfive\n"); put(&mut d, "one", "my "); put(&mut d, "\nthree", "wo"); assert!(d.save("a").is_some()); let Read::Text(t) = disk("my one\ntwo\nthree\nfour\nfive\n") else { panic!() }; d.got(Got::Saved("a".into(), Saved::Done(t.hash))); writes(&mut d, "1", "two\n", "2a\n2b\n", 4); assert_eq!(state(&d), is("my one\n2a\n2\nthree\nfour\nfive\n", false, false)); d };
        let mut d = start(); assert!(!undo(&mut d), "not while Claude's piece lies over it"); fails(&mut d); assert_eq!(state(&d), is("my one\ntwo\nthree\nfour\nfive\n", false, false));
        assert!(undo(&mut d)); assert_eq!(raw(&d), "my one\nt\nthree\nfour\nfive\n"); assert!(undo(&mut d)); assert_eq!(raw(&d), "one\nt\nthree\nfour\nfive\n"); assert!(!undo(&mut d)); while redo(&mut d) {} assert_eq!(state(&d), is("my one\ntwo\nthree\nfour\nfive\n", false, false));
        // Also with something typed meanwhile, above it and below, and the file changed by somebody else.
        let mut d = start(); put(&mut d, "my", "oh "); put(&mut d, "three", "x"); writes(&mut d, "1", "two\n", "2a\n2b\n", 5); d.read("a", disk("my one\ntwo\nthree\nfour\n5\n")); fails(&mut d); assert_eq!(state(&d), is("oh my one\ntwo\nxthree\nfour\n5\n", true, false));
        for s in ["oh my one\ntwo\nthree\nfour\n5\n", "my one\ntwo\nthree\nfour\n5\n", "my one\nt\nthree\nfour\n5\n", "one\nt\nthree\nfour\n5\n"] { assert!(undo(&mut d)); assert_eq!(raw(&d), s); } assert!(!undo(&mut d));
        // It lands: what lies under it is gone for good.
        let mut d = start(); d.read("a", disk("my one\n2a\n2b\nthree\nfour\nfive\n")); assert!(!undo(&mut d));
    }
    /// What the review of the calls beside each other found.
    #[test]
    fn a_formatter_does_not_double_what_claude_wrote() {
        for typed in [false, true] {
            let mut d = open("a {}\nz\ny\n"); writes(&mut d, "1", "a {}\n", "a {}\nb(){}\n", 99); if typed { put(&mut d, "y", "my "); }
            let was = state(&d); d.read("a", disk("a {}\nb() {}\nz\ny\n")); assert_eq!(state(&d), was); results(&mut d, &[("1", CallState::Done)]); assert!(d.docs["a"].live.is_empty()); assert_eq!(state(&d), is(if typed { "a {}\nb() {}\nz\nmy y\n" } else { "a {}\nb() {}\nz\ny\n" }, typed, false));
        }
    }
    /// What the review of those fixes found.
    #[test]
    fn a_save_from_before_never_writes_what_claude_was_not_allowed_yet() {
        let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", "foo\n", "foo\nbar\n", 99); put(&mut d, "bar", "x"); assert!(d.save("a").is_none()); assert!(d.docs["a"].again);
        d.docs.get_mut("a").unwrap().live[0].sure = true; d.read("a", disk("A\nfoo\nz\n")); assert_eq!(state(&d), is("A\nfoo\nxbar\nz\n", true, false)); assert!(d.docs["a"].live.is_empty() && !d.docs["a"].again && d.docs["a"].told.is_some());
    }
    #[test]
    fn a_change_beside_a_call_that_waits_is_not_its_landing() {
        for near in ["A\nfoo\nz\n", "a\nfoo\nZ\n"] {
            let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", "foo\n", "foo\nbar\n", 99); d.read("a", disk(near));
            assert_eq!(state(&d), is(&near.replace("foo\n", "foo\nbar\n"), false, false)); assert_eq!(d.docs["a"].live.len(), 1); fails(&mut d); assert_eq!(state(&d), is(near, false, false));
        }
        // Its result was good, and a formatter left nothing of its letters: any change there is it.
        let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", "foo\n", "foo\n'bar'\n", 99); d.docs.get_mut("a").unwrap().live[0].sure = true; d.read("a", disk("a\nfoo\n\"bar\"\nz\n")); assert_eq!(state(&d), is("a\nfoo\n\"bar\"\nz\n", false, false)); assert!(d.docs["a"].live.is_empty());
    }
    /// A call waits for the user's OK, and somebody writes right where it goes, or a second call lands before it: it is still to come, its code stays
    /// in the text, and a Ctrl+S from before doesn't go out ahead of it.
    #[test]
    fn a_change_at_the_place_of_a_call_that_waits_is_not_its_landing() {
        for (old, new, now) in [("foo\n", "foo\nbar\n", "a\nfoo\nother\nz\n"), ("foo\n", "bar\n", "a\nbar2\nz\n"), ("foo\n", "", "a\nfop\nz\n"), ("foo", "foo(x)", "a\nfoo(y)\nz\n")] {
            let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", old, new, 99); put(&mut d, "a", "my "); assert!(d.save("a").is_none()); let was = raw(&d);
            d.read("a", disk(now)); assert_eq!(state(&d), is(&was, true, false), "{new:?}"); assert!(d.docs["a"].live.len() == 1 && d.docs["a"].again && d.save("a").is_none(), "{new:?}");
            results(&mut d, &[("1", CallState::Open)]); assert_eq!(state(&d), is(&was, true, false)); assert_eq!(d.docs["a"].live.len(), 1);
            // The user says no: what the other one wrote comes in, and the save goes out.
            results(&mut d, &[("1", CallState::Failed)]); assert_eq!(state(&d), is(&format!("my {now}"), true, false)); assert!(d.docs["a"].live.is_empty() && d.docs["a"].again && d.save("a").is_some());
        }
        // Yes: the file has both.
        let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", "foo\n", "foo\nbar\n", 99); put(&mut d, "a", "my "); assert!(d.save("a").is_none()); d.read("a", disk("a\nfoo\nother\nz\n"));
        d.heard(&[FileCall { id: "1".into(), state: CallState::Done, view: None, held: false }], &|_| false); assert_eq!(raw(&d), "my a\nfoo\nbar\nz\n", "the file may not have been read since");
        answer(&mut d, "a\nfoo\nbar\nother\nz\n"); assert_eq!(state(&d), is("my a\nfoo\nbar\nother\nz\n", true, false)); assert!(d.docs["a"].live.is_empty() && d.save("a").is_some());
        // The file can't be shown any more, or the last run's text comes: what was put aside doesn't come back over it, and isn't lost.
        let start = || { let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", "foo\n", "foo\nbar\n", 99); d.read("a", disk("a\nfoo\nother\nz\n")); assert!(d.docs["a"].aside.is_some()); d };
        let mut d = start(); d.read("a", Read::Gone); assert!(d.docs["a"].ed.is_none() && d.docs["a"].aside.is_none() && d.docs["a"].todo.is_empty());
        let mut o = open("a\nfoo\nz\n"); typed(&mut o, "my "); let mut d = start(); d.load(&o.to_json()); assert_eq!(state(&d), is("my a\nfoo\nother\nz\n", true, false)); assert!(d.docs["a"].aside.is_none() && d.docs["a"].live.is_empty());
        let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", "foo\n", "foo\nbar\n", 99); writes(&mut d, "2", "z\n", "y\nz\n", 99);
        d.read("a", disk("a\nfoo\ny\nz\n")); assert_eq!(state(&d), is("a\nfoo\nbar\ny\nz\n", false, false)); assert_eq!(d.docs["a"].live.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["1"]);
    }
    /// What the review of that found.
    #[test]
    fn a_text_counts_for_a_result_only_if_it_was_read_after_it() {
        // Written to its end, landed and read between two frames.
        let call = |state, new: &str| FileCall { id: "1".into(), state, view: Some(Arc::new(crate::chat::LiveView { full: Some(Arc::new(("foo\n".into(), new.into()))), ..Default::default() })), held: false };
        for how in [CallState::Open, CallState::Done] {
            let mut d = open("a\nfoo\nz\n"); part(&mut d, "1", "foo\n", "foo\nba"); d.news(vec![Got::Read("a".into(), disk("a\nfoo\nbar\nz\n"))], &[call(how, "foo\nbar\n")], &|_| false);
            assert_eq!(state(&d), is("a\nfoo\nbar\nz\n", false, false)); assert!(d.docs["a"].live.is_empty());
        }
        // Somebody else's code far from the call that waits shows at once, though it has a `}` and an empty line, too.
        let mut d = open("a\nfoo\nz\ny\n"); writes(&mut d, "1", "foo\n", "foo\nfn a() {\n    x();\n}\n\n", 99); d.read("a", disk("a\nfoo\nz\ny\nfn far() {\n}\n\nend\n"));
        assert_eq!(raw(&d), "a\nfoo\nfn a() {\n    x();\n}\n\nz\ny\nfn far() {\n}\n\nend\n"); assert_eq!(d.docs["a"].live.len(), 1);
        // A thread still has the text from before the landing when the result comes.
        for now in ["a\nfoo\nz\nY\n", "a\nfoo\nother\nz\n"] {
            let mut d = slow("a\nfoo\nz\ny\n"); writes(&mut d, "1", "foo\n", "foo\nbar\n", 99); d.read("a", disk(now)); assert!(d.docs["a"].working);
            d.heard(&[call(CallState::Done, "foo\nbar\n")], &|_| false); settled(&mut d); assert!(raw(&d).contains("bar") && d.docs["a"].live.len() == 1, "{now:?}");
            let end = now.replace("foo\n", "foo\nbar\n"); answer(&mut d, &end); settled(&mut d); assert_eq!(state(&d), is(&end, false, false)); assert!(d.docs["a"].live.is_empty());
        }
    }
    /// Time goes by for the calls that are over, without news of the file.
    fn later(d: &mut Desk, s: u64) { for t in d.docs.get_mut("a").unwrap().live.iter_mut().filter_map(|l| l.shut.as_mut()) { *t = t.checked_sub(Duration::from_secs(s)).unwrap(); } }
    /// What the review of that found: from its good result on Claude's code stays in the text until a text read after it is there, and a Ctrl+S waits.
    #[test]
    fn an_older_text_is_not_judged_by_a_later_result() {
        let done = [FileCall { id: "1".into(), state: CallState::Done, view: None, held: false }];
        // A thread has the older text, and the newer one waits behind it.
        let mut d = slow("a\nfoo\nz\ny\n"); writes(&mut d, "1", "foo\n", "foo\nbar\n", 99); d.read("a", disk("a\nfoo\nz\nY\n")); assert!(d.docs["a"].working);
        d.heard(&done, &|_| false); answer(&mut d, "a\nfoo\nbar\nz\nY\n"); assert_eq!(d.docs["a"].todo.len(), 2);
        let mut gone = 0; while d.docs["a"].working { std::thread::sleep(Duration::from_millis(1)); d.pump(); gone += usize::from(!raw(&d).contains("bar")); } assert_eq!(gone, 0, "it left the text");
        assert_eq!(state(&d), is("a\nfoo\nbar\nz\nY\n", false, false)); assert!(d.docs["a"].live.is_empty());
        // The file is held, or still being written, for some seconds. The older text was put aside; it wasn't.
        let bad: Vec<_> = ["a\nfoo\nother\nz\n", "a\nfoo\nz\nY\n"].into_iter().filter(|now| {
            let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", "foo\n", "foo\nbar\n", 99); put(&mut d, "a", "my "); assert!(d.save("a").is_none()); d.read("a", disk(now));
            for _ in 0..3 { d.heard(&done, &|_| false); later(&mut d, 3); }
            if !raw(&d).contains("bar") || d.docs["a"].live.is_empty() || d.save("a").is_some() { return true; }
            let end = now.replace("foo\n", "foo\nbar\n"); answer(&mut d, &end); assert_eq!(state(&d), is(&format!("my {end}"), true, false)); assert!(d.docs["a"].live.is_empty() && d.docs["a"].again && d.save("a").is_some()); false
        }).collect(); assert!(bad.is_empty(), "{bad:?}");
    }
    /// Read after its result, but another call keeps that text waiting: the first one's code stays for as long as that takes.
    #[test]
    fn a_landed_call_waits_for_another_one() {
        let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", "foo\n", "foo\n'bar'\n", 99); writes(&mut d, "2", "z\n", "y\nz\n", 99);
        let c = |s| [("1", CallState::Done), ("2", s)].map(|(id, state)| FileCall { id: id.into(), state, view: None, held: false }); let now = "a\nfoo\n\"bar\"\nother\nz\n";
        d.heard(&c(CallState::Open), &|_| false); answer(&mut d, now); assert!(d.docs["a"].aside.is_some()); let was = raw(&d);
        for _ in 0..3 { later(&mut d, 20); d.heard(&c(CallState::Open), &|_| false); assert_eq!(raw(&d), was); }
        d.heard(&c(CallState::Failed), &|_| false); assert_eq!(state(&d), is(now, false, false)); assert!(d.docs["a"].live.is_empty() && d.docs["a"].aside.is_none());
    }
    /// A formatter moves the lines and rewrites one of them.
    #[test]
    fn moved_and_rewritten_lines_are_claudes() {
        for (new, now) in [("use 'x'\nuse y\n", "use \"x\"\nuse y\n"), ("use q::{d, c}\nuse y::long_name\n", "use q::{c, d}\nuse y::long_name\n")] {
            let mut d = open("a\nm\nfoo\nz\n"); writes(&mut d, "1", "foo\n", &format!("{new}foo\n"), 99); let (was, now) = (raw(&d), format!("{now}a\nm\nfoo\nz\n"));
            d.read("a", disk(&now)); assert_eq!(raw(&d), was, "twice"); results(&mut d, &[("1", CallState::Done)]); assert_eq!(state(&d), is(&now, false, false));
        }
        let mut d = open("foo\nm\nz\n"); writes(&mut d, "1", "foo\n", "foo\ni++;\n", 99); d.read("a", disk("foo\nm\nz\nfn width() {}\n")); assert_eq!(raw(&d), "foo\ni++;\nm\nz\nfn width() {}\n", "an `i` is no `i++;`");
        // Somebody else's code far away has some lines like Claude's: it shows at once.
        for far in ["fn b() {\n}\n\n", "} else {\n", "fn b() {\n    return;\n}\n"] {
            let mut d = open("a\n} else {\nfoo\nz\ny\n"); writes(&mut d, "1", "foo\n", "foo\nif bar {\n    return;\n} else {\n}\n\n", 99); d.read("a", disk(&format!("a\n}} else {{\nfoo\nz\ny\n{far}")));
            assert_eq!(raw(&d), format!("a\n}} else {{\nfoo\nif bar {{\n    return;\n}} else {{\n}}\n\nz\ny\n{far}")); assert_eq!(d.docs["a"].live.len(), 1);
        }
    }
    /// The chats say of these open calls whether they wait for the user's OK.
    fn asks(d: &mut Desk, all: &[(&str, bool)]) { let c: Vec<_> = all.iter().map(|(id, held)| FileCall { id: id.to_string(), state: CallState::Open, view: None, held: *held }).collect(); d.heard(&c, &|_| false); }
    /// A call that waits for the user's OK isn't in the file: nothing is guessed then, and what somebody else writes shows at once, however much it looks
    /// like Claude's.
    #[test]
    fn a_call_that_waits_for_the_ok_holds_nobody_elses_change_back() {
        let (new, far) = ("foo\nconsole.log(\"starting server\")\nrun();\n", "a\nfoo\nz\ny\nconsole.log(\"starting server\")\n");
        let start = || { let mut d = open("a\nfoo\nz\ny\n"); writes(&mut d, "1", "foo\n", new, 99); d };
        let both = |now: &str| now.replacen("foo\n", new, 1);
        let mut bad = vec![];
        // Far away one of Claude's lines, all of them, or at Claude's place something else.
        for now in [far, "a\nfoo\nz\ny\nconsole.log('starting server')\nrun();\n", "a\nfoo\nother\nz\ny\n"] {
            let mut d = start(); asks(&mut d, &[("1", true)]); d.read("a", disk(now)); if raw(&d) != both(now) { bad.push(format!("held {now:?}")); }
            // It was read, and put aside, before the question came.
            let mut d = start(); asks(&mut d, &[("1", false)]); d.read("a", disk(now)); assert!(d.docs["a"].aside.is_some() && raw(&d) == both("a\nfoo\nz\ny\n"), "a call that runs may have written it");
            asks(&mut d, &[("1", true)]); if raw(&d) != both(now) || d.docs["a"].aside.is_some() { bad.push(format!("asked later {now:?}")); }
        }
        // A second call that comes after the one that waits.
        let mut d = open("a\nfoo\nz\ny\n"); writes(&mut d, "1", "a\n", "b\n", 99); writes(&mut d, "2", "foo\n", new, 99); asks(&mut d, &[("1", true), ("2", true)]); d.read("a", disk(far)); if raw(&d) != both(far).replacen("a\n", "b\n", 1) { bad.push("behind".into()); }
        // Somebody wrote the very same: Claude's is still to come.
        let mut d = start(); asks(&mut d, &[("1", true)]); d.read("a", disk(&both("a\nfoo\nz\ny\n"))); if d.docs["a"].live.len() != 1 { bad.push("the same".into()); }
        assert!(bad.is_empty(), "{bad:#?}");
        // The user's own text with it: Ctrl+S waits. Then a no, or a yes.
        for yes in [false, true] {
            let mut d = start(); put(&mut d, "a", "my "); assert!(d.save("a").is_none()); asks(&mut d, &[("1", true)]); d.read("a", disk(far)); assert_eq!(state(&d), is(&format!("my {}", both(far)), true, false)); assert!(d.docs["a"].again && d.save("a").is_none());
            asks(&mut d, &[("1", false)]); let now = if yes { both(far) } else { far.to_string() }; if yes { d.read("a", disk(&now)); }
            results(&mut d, &[("1", if yes { CallState::Done } else { CallState::Failed })]); assert_eq!(state(&d), is(&format!("my {now}"), true, false)); assert!(d.docs["a"].live.is_empty() && d.save("a").is_some());
        }
        // Its place is gone: the two can't be shown together, and Claude's code is what the user is asked about. It stays until the answer.
        let mut d = start(); let was = raw(&d); asks(&mut d, &[("1", true)]); d.read("a", disk("a\nbar\nz\ny\n")); assert_eq!(raw(&d), was); assert!(d.docs["a"].aside.is_some()); results(&mut d, &[("1", CallState::Failed)]); assert_eq!(state(&d), is("a\nbar\nz\ny\n", false, false));
    }
    /// An edit behind a command that still runs, as the chat itself tells it: it isn't in the file, so somebody else's change shows at once. From the
    /// command's result on it may be.
    #[test]
    fn a_call_behind_a_running_command_holds_nobody_elses_change_back() {
        let ev = |e: serde_json::Value| serde_json::json!({ "type": "stream_event", "parent_tool_use_id": null, "event": e });
        let mut said = vec![ev(serde_json::json!({ "type": "message_start", "message": {} }))];
        for (id, name) in [("b", "Bash"), ("1", "Edit")] {
            said.push(ev(serde_json::json!({ "type": "content_block_start", "content_block": { "type": "tool_use", "id": id, "name": name } })));
            said.push(ev(serde_json::json!({ "type": "content_block_stop" })));
        }
        let hear = |d: &mut Desk, said: &[serde_json::Value]| d.heard(&crate::chat::Chat::calls_after(said), &|_| false);
        let over = |id: &str| serde_json::json!({ "type": "user", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": "ok" }] } });
        let new = "foo\nconsole.log(\"starting server\")\nrun();\n"; let both = |now: &str| now.replacen("foo\n", new, 1);
        // Far away one of Claude's lines, or at Claude's place something else.
        for now in ["a\nfoo\nz\ny\nconsole.log(\"starting server\")\n", "a\nfoo\nother\nz\ny\n"] {
            let start = || { let mut d = open("a\nfoo\nz\ny\n"); writes(&mut d, "1", "foo\n", new, 99); d };
            let mut d = start(); hear(&mut d, &said); d.read("a", disk(now)); assert_eq!(raw(&d), both(now), "held back"); assert!(d.docs["a"].aside.is_none() && d.docs["a"].live.len() == 1);
            // The command is through, and the edit lands.
            let mut then = said.clone(); then.push(over("b")); hear(&mut d, &then); assert_eq!(raw(&d), both(now));
            d.read("a", disk(&both(now))); then.push(over("1")); hear(&mut d, &then); answer(&mut d, &both(now)); assert_eq!(state(&d), is(&both(now), false, false)); assert!(d.docs["a"].live.is_empty());
            // While the edit itself runs nobody can tell.
            let mut d = start(); hear(&mut d, &then[..then.len() - 1]); d.read("a", disk(now)); assert!(d.docs["a"].aside.is_some());
        }
        // The file is quicker than the command's result: the edit doesn't show twice, and it has landed once that result is heard, however long its own takes.
        let (mut d, now) = (open("a\nfoo\nz\ny\n"), both("a\nfoo\nz\ny\n")); writes(&mut d, "1", "foo\n", new, 99); hear(&mut d, &said); d.read("a", disk(&now));
        assert_eq!(raw(&d), now, "twice"); assert_eq!(d.docs["a"].live.len(), 1, "it may be somebody else's"); said.push(over("b")); hear(&mut d, &said);
        assert_eq!(state(&d), is(&now, false, false)); assert!(d.docs["a"].live.is_empty() && d.docs["a"].aside.is_none());
    }
    /// Two calls, a formatter and somebody else, in any order, with the file read or not after each: a call that wasn't let through yet is never taken for
    /// landed, none of them shows twice, and at the end the text is the file's.
    #[test]
    fn calls_and_somebody_else_in_any_order_go_by_the_results() {
        let mut seed = 3u64; let mut rnd = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n as u64) as usize };
        let (mut kept, mut landed, mut shown_at_once) = (0, 0, 0);
        for round in 0..3000 {
            // In every other round Claude's calls wait for the user's OK until they are let through.
            let ask = round % 2 == 1;
            let mut file: String = (0..8).map(|i| format!("l{i}\n")).collect(); let mut d = open(&file);
            let at = rnd(7); let lines = [at, (at + 1 + rnd(6)) % 8];
            let calls: Vec<(String, String)> = (0..2).map(|i| { let (old, new) = (format!("l{}\n", lines[i]), format!("n{i}('x')\n")); let all = [format!("{old}{new}"), format!("{new}{old}"), new][rnd(3)].clone(); (old, all) }).collect();
            for (i, id) in ["1", "2"].into_iter().enumerate() { writes(&mut d, id, &calls[i].0, &calls[i].1, 99); }
            let mut said = [CallState::Open; 2]; let mut late = false; if ask { asks(&mut d, &[("1", true), ("2", true)]); }
            for _ in 0..10 {
                let i = rnd(2);
                match rnd(4) {
                    0 => { let l = rnd(8); file = file.replace(&format!("l{l}\n"), &[format!("l{l}\nother\n"), format!("other {l}\n"), format!("other\nl{l}\n"), String::new()][rnd(4)]); }
                    1 if said[i] == CallState::Open => {
                        let (before, mut seen) = (file.clone(), false); if ask { let c = |k: usize| FileCall { id: ["1", "2"][k].into(), state: said[k], view: None, held: said[k] == CallState::Open && k != i }; d.heard(&[c(0), c(1)], &|_| false); }
                        said[i] = if rnd(4) > 0 && file.contains(&calls[i].0) { CallState::Done } else { CallState::Failed };
                        if said[i] == CallState::Done { let new = if rnd(2) == 0 { calls[i].1.replace('\'', "\"") } else { calls[i].1.clone() }; file = file.replacen(&calls[i].0, &new, 1); seen = rnd(2) == 0; if seen { d.read("a", disk(&file)); } landed += 1; }
                        if said[i] == CallState::Done && rnd(2) == 0 {
                            d.heard(&[FileCall { id: ["1", "2"][i].into(), state: CallState::Done, view: None, held: false }, FileCall { id: ["2", "1"][i].into(), state: said[1 - i], view: None, held: false }], &|_| false);
                            // A text from before the landing was still on its way; and the one asked for may take its time.
                            if !seen && rnd(2) == 0 { d.read("a", disk(&before)); } if rnd(3) > 0 { answer(&mut d, &file); late = false; } else { late = true; }
                        } else { late = false; d.read("a", disk(&file)); results(&mut d, &[("1", said[0]), ("2", said[1])]); }
                    }
                    _ => {}
                }
                if rnd(2) == 0 {
                    d.read("a", disk(&file));
                    if ask && said == [CallState::Open; 2] && calls.iter().all(|c| file.contains(&c.0)) { shown_at_once += 1; assert_eq!(raw(&d), calls.iter().fold(file.clone(), |t, c| t.replacen(&c.0, &c.1, 1)), "held back:\n{file}"); }
                }
                for i in 0..2 {
                    let shown = raw(&d).matches(&format!("n{i}(")).count(); assert!(shown <= 1 || (late && said[i] == CallState::Done), "twice:\n{}\n{file}", raw(&d));
                    // (From its result on it stays, too: also while only older texts are there.)
                    if said[i] == CallState::Done { assert_eq!(shown, 1, "gone: {:?}\n{}\n{file}", calls[i], raw(&d)); }
                    if said[i] == CallState::Open { kept += 1; assert!(shown == 1 && d.docs["a"].live.iter().any(|l| l.id == ["1", "2"][i]), "taken for landed: {:?}\n{}\n{file}", calls[i], raw(&d)); }
                }
            }
            for s in &mut said { if *s == CallState::Open { *s = CallState::Failed; } }
            d.read("a", disk(&file)); results(&mut d, &[("1", said[0]), ("2", said[1])]);
            assert_eq!(state(&d), is(&file, false, false)); assert!(d.docs["a"].live.is_empty() && d.docs["a"].aside.is_none() && d.docs["a"].todo.is_empty());
        }
        assert!(kept > 10_000 && landed > 1000 && shown_at_once > 1000, "{kept} {landed} {shown_at_once}");
    }
    /// Read before anybody knows how the call ended, and not just as Claude wrote it: its code still doesn't show twice.
    #[test]
    fn a_landing_is_seen_before_its_result() {
        let bad: Vec<_> = [("foo\n", "foo\n\n", "a\nfoo\n\nZ\n"), ("foo", "    foo", "a\n    foo\nZ\n"), ("foo\n", "foo\n'bar'\n", "a\nfoo\n\"bar\"\nz\n")].into_iter().filter_map(|(old, new, now)| {
            let mut d = open("a\nfoo\nz\n"); writes(&mut d, "1", old, new, 99); let was = raw(&d); d.read("a", disk(now)); assert_eq!(raw(&d), was); results(&mut d, &[("1", CallState::Done)]); (state(&d) != is(now, false, false) || !d.docs["a"].live.is_empty()).then(|| raw(&d))
        }).collect(); assert!(bad.is_empty(), "{bad:?}");
    }
    #[test]
    fn a_later_call_changed_what_the_first_one_wrote() {
        let mut d = open("foo\nmid\nend\n"); writes(&mut d, "1", "foo\n", "foo\nbar\n", 99); writes(&mut d, "2", "bar\n", "baz\n", 99);
        d.read("a", disk("foo\nbaz\nmid\nEND\n")); assert_eq!(raw(&d), "foo\nbaz\nmid\nend\n"); results(&mut d, &[("1", CallState::Done), ("2", CallState::Done)]); assert_eq!(state(&d), is("foo\nbaz\nmid\nEND\n", false, false)); assert!(d.docs["a"].live.is_empty());
    }
    #[test]
    fn a_call_on_top_of_another_lands_with_somebody_elses_change() {
        let start = || { let mut d = open("one\nmid\nend\n"); writes(&mut d, "1", "one\n", "two\n", 99); writes(&mut d, "2", "two\n", "two\nthree\n", 99); d };
        let mut d = start(); d.read("a", disk("two\nthree\nmid\nEND\n")); assert_eq!(raw(&d), "two\nthree\nmid\nend\n"); results(&mut d, &[("1", CallState::Done), ("2", CallState::Done)]); assert_eq!(state(&d), is("two\nthree\nmid\nEND\n", false, false)); assert!(d.docs["a"].live.is_empty());
        // Only the first one did.
        let mut d = start(); d.read("a", disk("two\nmid\nEND\n")); results(&mut d, &[("1", CallState::Done), ("2", CallState::Open)]); assert_eq!(state(&d), is("two\nthree\nmid\nEND\n", false, false)); assert_eq!(d.docs["a"].live.len(), 1); fails(&mut d); assert_eq!(state(&d), is("two\nmid\nEND\n", false, false));
    }
    #[test]
    fn somebody_changes_the_line_claude_writes_in() {
        let mut d = open("let x = foo(a);\n"); part(&mut d, "1", "foo(a)", "bar("); d.read("a", disk("let total = foo(a);\n")); part(&mut d, "1", "foo(a)", "bar(b)"); assert_eq!(state(&d), is("let total = bar(b);\n", false, false));
        typed(&mut d, "x"); assert!(undo(&mut d)); assert!(!d.docs["a"].unsaved()); fails(&mut d); assert_eq!(state(&d), is("let total = foo(a);\n", false, false));
    }
    #[test]
    fn calls_on_top_of_each_other_are_not_the_users() {
        let mut d = open("one\ntwo\nthree\n"); writes(&mut d, "1", "one\n", "1\n", 9); writes(&mut d, "2", "two\n", "2a\n2b\n", 9); writes(&mut d, "3", "2b\n", "2c\n", 9);
        d.read("a", disk("1\ntwo\nthree\n")); assert_eq!(state(&d), is("1\n2a\n2c\nthree\n", false, false)); put(&mut d, "three", "my "); assert_eq!(d.to_json()["files"][0]["raw"], "1\ntwo\nmy three\n"); assert!(undo(&mut d)); assert!(!d.docs["a"].unsaved());
        // One right behind the other, and the first one only takes something out.
        let mut d = open("f(foo, bar)\nend\n"); writes(&mut d, "1", "foo, ", "", 9); writes(&mut d, "2", "bar", "baz", 9); assert_eq!(raw(&d), "f(baz)\nend\n"); put(&mut d, "end", "my "); assert_eq!(d.to_json()["files"][0]["raw"], "f(foo, bar)\nmy end\n");
        assert!(undo(&mut d)); assert!(!d.docs["a"].unsaved()); fails(&mut d); assert_eq!(state(&d), is("f(foo, bar)\nend\n", false, false));
    }
    #[test]
    fn text_of_the_last_run_that_comes_while_claude_writes() {
        let mut o = open("one\ntwo\n"); typed(&mut o, "old "); let v = o.to_json();
        let mut d = open("one\ntwo\n"); part(&mut d, "1", "two\n", "2"); d.load(&v); assert_eq!(state(&d), is("old one\ntwo\n", true, false)); assert!(d.docs["a"].live.is_empty());
        assert!(d.save("a").is_some()); d.got(Got::Saved("a".into(), Saved::Done(5))); assert!(!d.docs["a"].unsaved()); typed(&mut d, "x"); assert!(undo(&mut d)); assert!(!d.docs["a"].unsaved());
    }
    #[test]
    fn ctrl_z_never_brings_half_a_piece() {
        let mut d = open("one\ntwo\nthree"); part(&mut d, "1", "two\n", "2"); d.read("a", disk("one\ntwo\nthree\nfour")); assert_eq!(state(&d), is("one\n2\nthree\nfour", false, false));
        fails(&mut d); assert_eq!(state(&d), is("one\ntwo\nthree\nfour", false, false)); while undo(&mut d) { assert_eq!(raw(&d), "one\ntwo\nthree"); }
    }
    /// What was taken out right at Claude's place comes back on its own side of it.
    #[test]
    fn delete_and_backspace_where_claude_writes() {
        for (back, end) in [(false, "one\n2a2b end\n"), (true, "one\n2a2b end\n")] {
            let mut d = open("one\ntwo end\n"); writes(&mut d, "1", "two", "2a2b", 2);
            { let t = &mut d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text; let p = editor::Pos { line: 1, byte: 2 }; t.select(p, p); if back { t.backspace(false); } else { t.delete(false); } }
            writes(&mut d, "1", "two", "2a2b", 3); writes(&mut d, "1", "two", "2a2b", 4); assert_eq!(raw(&d), if back { "one\n22b end\n" } else { "one\n2a2bend\n" });
            assert!(undo(&mut d)); assert_eq!(state(&d), is(end, false, false), "{back}"); fails(&mut d); assert_eq!(state(&d), is("one\ntwo end\n", false, false));
        }
    }
    /// What the chats say ends a call, not the clock.
    #[test]
    fn a_call_goes_by_its_result() {
        let call = |id: &str, state, new: Option<&str>| FileCall { id: id.into(), state, view: new.map(|n| Arc::new(crate::chat::LiveView { full: Some(Arc::new(("two\n".into(), n.into()))), ..Default::default() })), held: false };
        let hear = |d: &mut Desk, c: &[FileCall], newest: bool| d.docs.get_mut("a").unwrap().heard(c, &|_| newest);
        let old = |d: &mut Desk, s: u64| for l in &mut d.docs.get_mut("a").unwrap().live { l.shut = Instant::now().checked_sub(Duration::from_secs(s)); };
        let start = || { let mut d = open("one\ntwo\n"); part(&mut d, "1", "two\n", "2"); d };
        // Open for as long as it takes (somebody has to say yes to it); a newer call of the message: all of its letters are in.
        let mut d = start(); old(&mut d, 999); hear(&mut d, &[call("1", CallState::Open, None)], true); assert_eq!(state(&d), is("one\n2\n", false, false)); assert!(d.docs["a"].live[0].shut.is_none());
        hear(&mut d, &[call("1", CallState::Open, Some("2a\n2b\n"))], false); assert_eq!(state(&d), is("one\n2a\n2b\n", false, false));
        // Failed, or the turn was stopped: gone at once, and not put in again.
        hear(&mut d, &[call("1", CallState::Failed, Some("2a\n2b\n"))], false); assert_eq!(state(&d), is("one\ntwo\n", false, false)); part(&mut d, "1", "two\n", "2"); assert_eq!(raw(&d), "one\ntwo\n");
        // Good: it waits for the file, but not for ever; a chat that is gone says nothing.
        for c in [vec![call("1", CallState::Done, Some("2a\n"))], vec![]] { let mut d = start(); hear(&mut d, &c, false); assert_eq!(d.docs["a"].live.len(), 1); old(&mut d, 5); hear(&mut d, &c, false); assert_eq!(d.docs["a"].live.len(), 1); old(&mut d, 16); hear(&mut d, &c, false); assert_eq!(state(&d), is("one\ntwo\n", false, false)); }
        // A formatter had the file before the result came, and nothing is left of the call: the same text once more, read after it.
        let mut d = start(); let c = [call("1", CallState::Done, Some("2a\n"))]; d.read("a", disk("one\ntwo\nformatted\n")); hear(&mut d, &c, false); assert_eq!(d.docs["a"].live.len(), 1); answer(&mut d, "one\ntwo\nformatted\n"); assert_eq!((state(&d), d.docs["a"].live.len()), (is("one\ntwo\nformatted\n", false, false), 0));
    }
    /// Two calls, the user typing, undoing and doing again, and somebody else, in any order: each lands or fails, and nothing else is left of it.
    #[test]
    fn two_calls_the_user_and_somebody_else_in_any_order() {
        let mut seed = 9u64; let mut rnd = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n as u64) as usize };
        let (mut whole, new) = (0, ["a1\na2\na3\n", "b1\nb2\n"]);
        for _ in 0..600 {
            let mut file: String = (0..14).map(|i| format!("line {i}.\n")).collect(); let old = ["line 3.\n", "line 8.\n"];
            let mut d = open(&file); let mut far = [0, 0]; let other = rnd(20);
            for n in 0..20 {
                let i = rnd(2); far[i] += rnd(4); let (id, all) = (["1", "2"][i], new[i]); d.docs.get_mut("a").unwrap().write(id, false, &(old[i].into(), all.into()), far[i], true);
                if n == other { file = file.replace("line 13.", "changed"); d.read("a", disk(&file)); }
                let t = &mut d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text;
                match rnd(6) { 0 | 1 => { let l = rnd(t.rows() - 3); let p = editor::Pos { line: l, byte: rnd(t.line(l).len() + 1) }; t.select(p, p); t.type_text("#"); } 2 => t.type_text("#"), 3 => { t.undo(); } 4 => { t.redo(); } _ => {} }
            }
            let first = rnd(2);
            let clean = [first, 1 - first].into_iter().all(|i| {
                let Some(at) = d.docs["a"].live.iter().position(|l| l.id == ["1", "2"][i]) else { return true };
                if rnd(2) == 0 { file = file.replace(old[i], new[i]); d.read("a", disk(&file)); return true; }
                let ends = (0..d.docs["a"].live.len()).map(|k| if k == at { End::Out } else { End::Stay }).collect(); d.docs.get_mut("a").unwrap().settle(None, ends)
            });
            if !clean { assert!(d.docs["a"].told.is_some()); continue; }
            whole += 1;
            assert!(d.docs["a"].clash.is_none() && d.docs["a"].live.is_empty()); assert_eq!(raw(&d).replace('#', ""), file); assert_eq!(d.docs["a"].unsaved(), raw(&d).contains('#'));
            while undo(&mut d) { assert_eq!(raw(&d).replace('#', ""), file); } while redo(&mut d) { assert_eq!(raw(&d).replace('#', ""), file); }
        }
        assert!(whole > 250, "{whole}");
    }
    /// What the review of 03b861a found.
    #[test]
    fn what_the_second_review_found() {
        // Everything replaced, Claude's place too: nothing more is typed into it, and both sides stay.
        let start = || { let mut d = open("one\ntwo\nthree\n"); writes(&mut d, "1", "two\n", "a long new line\nb\n", 11); { let t = &mut d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text; t.select_all(); t.type_text("X"); } assert!(d.save("a").is_none()); writes(&mut d, "1", "two\n", "a long new line\nb\n", 13); assert_eq!(raw(&d), "X"); d };
        let mut d = start(); d.read("a", disk("one\na long new line\nb\nthree\n")); assert_eq!(state(&d), is("X", true, true)); assert!(d.save("a").is_none());
        let mut d = start(); fails(&mut d); assert_eq!(state(&d), is("X", true, false)); assert!(d.docs["a"].again && d.save("a").is_some());
        // Taken back: Claude goes on where it was.
        let mut d = start(); assert!(undo(&mut d)); writes(&mut d, "1", "two\n", "a long new line\nb\n", 99); assert_eq!(state(&d), is("one\na long new line\nb\nthree\n", false, false));
        // The user's copy of a line isn't the line Claude means.
        let mut d = open("one\ntwo\n"); typed(&mut d, "two\n"); { let t = &mut d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text; let p = |byte| editor::Pos { line: 2, byte }; t.select(p(0), p(3)); t.type_text("my 2wo"); } writes(&mut d, "1", "two\n", "2\n", 9); assert_eq!(raw(&d), "two\none\nmy 2wo\n"); d.read("a", disk("one\n2\n")); assert_eq!(state(&d), is("two\none\nmy 2wo\n", true, true));
        // Lines at the end of a file without a last line end, and it fails: gone, also from what is kept.
        let mut d = open("one\ntwo"); writes(&mut d, "1", "two", "two\nthree", 6); put(&mut d, "one", "my "); assert!(d.save("a").is_none()); assert_eq!(d.to_json()["files"][0]["raw"], "my one\ntwo"); fails(&mut d); assert_eq!(state(&d), is("my one\ntwo", true, false)); assert!(d.docs["a"].again && d.docs["a"].told.is_none());
        // Typed and taken back is nothing typed.
        let mut d = open("one\r\ntwo\r\n"); writes(&mut d, "1", "", "1\n2\n", 1); typed(&mut d, "x"); assert!(d.docs["a"].unsaved()); assert!(undo(&mut d)); assert!(!d.docs["a"].unsaved()); d.read("a", disk("1\n2\n")); assert_eq!(state(&d), is("1\n2\n", false, false));
    }
    /// Any typing of the user while Claude types, in any order: at the end both are there, and Ctrl+Z leads back to the file.
    #[test]
    fn typing_and_claude_in_any_order() {
        let mut seed = 5u64; let mut rnd = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n as u64) as usize };
        for _ in 0..400 {
            let base: String = (0..12).map(|i| format!("line {i}\n")).collect(); let new = "aa\nbb\ncc\ndd\n";
            let mut d = open(&base); let mut mine = 0;
            for n in 0..=new.len() {
                writes(&mut d, "1", "line 5\n", new, n);
                let t = &mut d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text;
                match rnd(5) { 0 => { let l = rnd(t.rows()); let p = editor::Pos { line: l, byte: rnd(t.line(l).len() + 1) }; t.select(p, p); t.type_text("#"); mine += 1; } 1 => { t.type_text("#"); mine += 1; } 2 if mine > 0 && t.undo() => mine = t.raw().matches('#').count(), _ => {} }
            }
            let done = base.replace("line 5\n", new); d.read("a", disk(&done));
            assert!(d.docs["a"].clash.is_none()); assert_eq!(raw(&d).replace('#', ""), done); assert_eq!((raw(&d).matches('#').count(), d.docs["a"].unsaved()), (mine, mine > 0));
            while undo(&mut d) { assert_eq!(raw(&d).replace('#', ""), done); }
        }
    }
    #[test]
    fn unsaved_text_survives_a_restart() {
        let mut d = open("one\r\n"); typed(&mut d, "mine "); let v = d.to_json();
        let again = || { let mut n = Desk::default(); n.load(&serde_json::from_str(&v.to_string()).unwrap()); assert_eq!(n.to_json(), v, "also while its file isn't open"); n };
        let mut n = again(); n.read("a", disk("one\r\n")); assert_eq!((raw(&n).as_str(), n.docs["a"].unsaved(), n.docs["a"].clash.is_none()), ("mine one\r\n", true, true)); assert_eq!(n.to_json(), v);
        let mut n = again(); n.read("a", disk("claude")); assert!(n.docs["a"].clash.is_some()); assert_eq!(raw(&n), "mine one\r\n");
        // A clash that isn't settled is still one after the next restart.
        let mut m = Desk::default(); m.load(&n.to_json()); m.read("a", disk("claude")); assert!(m.docs["a"].clash.is_some());
        let mut n = again(); n.read("a", Read::Gone); assert!(n.docs["a"].clash.is_some()); n.theirs("a", true); assert!(!n.docs["a"].unsaved());
    }
    #[test]
    fn a_file_that_comes_back_keeps_its_undo_and_lost_text_is_shown() {
        let mut d = open("one\n"); typed(&mut d, "mine "); assert!(d.save("a").is_some()); let Read::Text(t) = disk("mine one\n") else { panic!() }; d.got(Got::Saved("a".into(), Saved::Done(t.hash)));
        d.read("a", Read::Gone); assert!(d.docs["a"].ed.is_none()); d.read("a", disk("mine one\n")); assert!(d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.undo()); assert_eq!(raw(&d), "one\n");
        // The last run's text, and its file can't be shown any more.
        let v = d.to_json(); let mut n = Desk::default(); n.load(&v); n.read("a", Read::No("Too big".into())); assert_eq!(raw(&n), "one\n"); assert!(n.docs["a"].clash.as_ref().is_some_and(|c| c.disk.is_none())); assert_eq!(n.to_json(), v);
        n.read("a", disk("mine one\n")); assert!(n.docs["a"].clash.is_none() && n.docs["a"].unsaved());
        // A failed save's note goes when there is nothing left to save; what couldn't be tidied up is told.
        n.got(Got::Saved("a".into(), Saved::Failed("held".into()))); n.read("a", disk("claude")); n.theirs("a", true); assert!(n.docs["a"].err.is_none());
        typed(&mut n, "x"); assert!(n.save("a").is_some()); n.got(Got::Saved("a".into(), Saved::Left(1, "a.tmp1".into()))); assert!(n.docs["a"].err.as_ref().unwrap().contains("a.tmp1"));
    }
    #[test]
    fn unsaved_text_that_is_read_late() {
        let mut d = open("one\n"); typed(&mut d, "old "); let v = d.to_json();
        let mut n = open("one\n"); n.load(&v); assert_eq!((raw(&n).as_str(), n.docs["a"].clash.is_none()), ("old one\n", true), "its file was open already");
        let mut n = open("one\n"); typed(&mut n, "new "); n.load(&v); assert_eq!(raw(&n), "new one\n"); assert!(n.docs["a"].unsaved() && n.docs["a"].told.is_some()); assert_eq!(n.docs["a"].ed.as_ref().unwrap().text.sel.head.byte, 4); n.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.undo(); assert_eq!(raw(&n), "old one\n");
        // Written down: at once the first time, then not again too soon, but always at the end.
        let mut n = open("one\n"); assert!(n.write_down(true, |_| panic!("nothing to keep"))); typed(&mut n, "a"); let mut got = vec![];
        assert!(n.write_down(false, |v| got.push(v))); typed(&mut n, "b"); assert!(!n.write_down(false, |_| panic!("too soon"))); assert!(n.write_down(true, |v| got.push(v)));
        assert_eq!(got.iter().map(|v| v["files"][0]["raw"].as_str().unwrap()).collect::<Vec<_>>(), ["aone\n", "abone\n"]);
    }
    /// Wait for the threads, as the frames do.
    fn settled(d: &mut Desk) { let from = Instant::now(); while d.docs.values().any(|d| d.working) { assert!(from.elapsed() < Duration::from_secs(20)); assert!(d.docs.values().all(|d| d.tries < 3)); std::thread::sleep(Duration::from_millis(1)); d.pump(); } assert!(d.docs.values().all(|d| d.todo.is_empty() && d.ready.is_empty())); }
    fn slow(raw: &str) -> Desk { let mut d = Desk { always: true, ..Default::default() }; d.docs.insert("a".into(), Doc { path: "a".into(), ..Default::default() }); d.read("a", disk(raw)); settled(&mut d); d }
    /// The same things happen to two desks, one with threads and one without: they look the same after each, down to the last undo.
    #[test]
    fn with_threads_it_is_the_same() {
        let mut seed = 11u64; let mut rnd = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n as u64) as usize };
        let look = |d: &Desk| { let d = &d.docs["a"]; (d.ed.as_ref().map(|e| (e.text.raw(), e.text.sel, e.text.dirty(), e.scroll)), d.there, d.say.clone(), d.clash.as_ref().map(|c| (c.there, c.say.clone(), c.ed.text.raw())), d.kept.is_some(), d.told.is_some()) };
        for _ in 0..60 {
            let (mut a, mut b) = (slow("one\ntwo\r\nthree\n"), open("one\ntwo\r\nthree\n"));
            for _ in 0..25 {
                let new: String = (0..rnd(9)).map(|_| ["one\n", "two\r\n", "three\n", "x\r", "\n", "é"][rnd(6)]).collect();
                let (what, mut old) = (rnd(12), open("last run\n")); typed(&mut old, "my "); let v = old.to_json();
                for d in [&mut a, &mut b] {
                    match what { 0..=3 => d.read("a", disk(&new)), 4 => d.read("a", Read::Gone), 5 => d.read("a", Read::No("Too big".into())), 6 => d.theirs("a", true), 7 => d.keep("a"), 8 => d.load(&v), 9 => if d.save("a").is_some() { d.got(Got::Saved("a".into(), Saved::Clash(disk(&new)))); }, _ => if d.docs["a"].ed.is_some() { typed(d, &new); } }
                    settled(d);
                }
                assert_eq!(look(&a), look(&b), "{what}");
            }
            while [&mut a, &mut b].map(|d| d.docs.get_mut("a").unwrap().ed.as_mut().is_some_and(|e| e.text.undo())) == [true; 2] { assert_eq!(look(&a), look(&b)); }
        }
    }
    #[test]
    fn what_happens_while_a_thread_works() {
        // Typed meanwhile: no reload over it, but a choice.
        let mut d = slow("one\n"); d.read("a", disk("two\n")); assert_eq!(raw(&d), "one\n"); typed(&mut d, "mine "); settled(&mut d); assert_eq!(raw(&d), "mine one\n"); assert_eq!(d.docs["a"].clash.as_ref().unwrap().ed.text.raw(), "two\n");
        // Take Claude's, and typed on: Ctrl+Z has that too. Clicked twice it is once.
        d.theirs("a", true); d.theirs("a", true); assert_eq!(d.docs["a"].todo.len(), 1); assert!(d.save("a").is_none()); typed(&mut d, "x"); settled(&mut d); assert_eq!((raw(&d).as_str(), d.docs["a"].unsaved()), ("two\n", false)); d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.undo(); assert_eq!(raw(&d), "mine xone\n");
        // Asked for because nothing was unsaved, and then typed on: the choice stays.
        d.read("a", disk("four\n")); settled(&mut d); while d.docs["a"].unsaved() { assert!(d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.redo()); }
        assert!(d.docs["a"].clash.is_some()); d.theirs("a", false); typed(&mut d, "new "); let now = raw(&d); settled(&mut d); assert_eq!(raw(&d), now); assert!(d.docs["a"].clash.is_some());
        // Picked while newer news waits: that one was never on screen, so nothing is taken, and nothing is lost.
        for (r, text) in [(disk("six\n"), Some("six\n")), (Read::No("Too big".into()), None)] { d.read("a", disk("five\n")); d.read("a", r); d.theirs("a", true); settled(&mut d); assert_eq!(raw(&d), now); assert_eq!(d.docs["a"].clash.as_ref().map(|c| c.disk.as_ref().map(|d| d.raw.as_str())), Some(text)); }
        // The same text read once more meanwhile: it is what was picked.
        d.read("a", disk("five\n")); settled(&mut d); d.read("a", disk("five\n")); assert!(d.docs["a"].working); d.theirs("a", true); settled(&mut d); assert_eq!((raw(&d).as_str(), d.docs["a"].clash.is_none()), ("five\n", true));
        while raw(&d) != "mine xone\n" { assert!(d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.undo()); }
        // Keep mine drops it.
        d.read("a", disk("three\n")); settled(&mut d); d.theirs("a", true); d.keep("a"); settled(&mut d); assert_eq!(raw(&d), "mine xone\n"); assert!(d.docs["a"].clash.is_none());
        // News in between: only the newest counts, and a save that is done is newer than what was read before it.
        assert!(d.save("a").is_some()); for t in ["a\n", "b\n", "c\n"] { d.read("a", disk(t)); } assert_eq!(d.docs["a"].todo.len(), 2); d.got(Got::Saved("a".into(), Saved::Done(5))); settled(&mut d); assert_eq!((raw(&d).as_str(), d.docs["a"].unsaved(), d.docs["a"].clash.is_none(), d.docs["a"].base()), ("mine xone\n", false, true, Some(5)));
        for t in ["a\n", "b\n", "c\n"] { d.read("a", disk(t)); } settled(&mut d); assert_eq!(raw(&d), "c\n");
        // The last run's text is written down again also while its file is being opened.
        d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.go(editor::Go::Top, false); typed(&mut d, "my "); let v = d.to_json(); let mut n = Desk { always: true, ..Default::default() }; n.load(&v); n.read("a", disk("c\n")); assert!(n.docs["a"].working && n.docs["a"].ed.is_none()); assert_eq!(n.to_json(), v); settled(&mut n); assert_eq!((raw(&n).as_str(), n.to_json()), ("my c\n", v));
        // Closed meanwhile.
        n.read("a", disk("d\n")); assert!(n.docs["a"].working); n.docs.clear(); std::thread::sleep(Duration::from_millis(50)); n.pump(); assert!(n.docs.is_empty());
        // A real size, by itself.
        let big = "0123456789\n".repeat(30_000); let mut d = open("one\n"); d.read("a", disk(&big)); assert!(d.docs["a"].working); settled(&mut d); assert_eq!(raw(&d), big);
    }
    #[test]
    fn paths_as_tools_name_them() {
        for (p, full) in [("src/a.rs", "C:\\demo\\src\\a.rs"), ("./src/../b.rs", "C:\\demo\\b.rs"), ("C:/demo/x.rs", "C:/demo/x.rs"), ("C:\\demo\\src\\..\\x.rs", "C:\\demo\\x.rs"), ("..\\up.rs", "C:\\up.rs")] { assert_eq!(full_path(p, "C:\\demo\\"), full); }
        assert_eq!(full_path("../a.rs", ""), "../a.rs", "never the app's own folder"); assert_eq!(full_path("C:\\demo\\src\\..\\x.rs", ""), "C:\\demo\\x.rs", "a full path needs no folder");
    }
    /// The desk with the real threads and a real file: opened, typed in, changed by somebody else, saved, and kept over a restart.
    #[test]
    fn a_real_file_from_the_disk_and_back() {
        let dir = std::env::temp_dir().join(format!("catz-desk-{}", std::process::id())); std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.rs"); let path = f.to_string_lossy().into_owned(); let k = norm_path(&path); std::fs::write(&f, "one\r\ntwo\r\n").unwrap();
        let new = || { let mut d = Desk::default(); d.docs.insert(k.clone(), Doc { path: path.clone(), ..Default::default() }); (d, Files::start(Arc::new(|| {}))) };
        let wait = |d: &mut Desk, io: &Files, ok: &dyn Fn(&Doc) -> bool| { let from = Instant::now(); while !ok(&d.docs[&k]) { assert!(from.elapsed() < Duration::from_secs(20), "{:?}", d.docs[&k]); io.ask(Ask::Watch(vec![path.clone()])); std::thread::sleep(Duration::from_millis(100)); for g in io.take() { d.got(g); } } };
        let text = |d: &mut Desk, s: &str| d.docs.get_mut(&k).unwrap().ed.as_mut().unwrap().text.type_text(s);
        let (mut d, io) = new(); wait(&mut d, &io, &|d| d.ed.is_some()); text(&mut d, "// mine\n");
        // Somebody writes it meanwhile: both stay until one is picked.
        std::fs::write(&f, "claude\r\ntwo\r\n").unwrap(); wait(&mut d, &io, &|d| d.clash.is_some()); assert!(d.save(&k).is_none()); d.keep(&k);
        io.ask(d.save(&k).unwrap()); wait(&mut d, &io, &|d| d.saving.is_none()); assert!(!d.docs[&k].unsaved()); assert_eq!(std::fs::read_to_string(&f).unwrap(), "// mine\r\none\r\ntwo\r\n");
        // Its own write is no change by somebody else.
        text(&mut d, "x"); for _ in 0..8 { io.ask(Ask::Watch(vec![path.clone()])); std::thread::sleep(Duration::from_millis(100)); for g in io.take() { d.got(g); } } assert!(d.docs[&k].clash.is_none());
        let v: Value = serde_json::from_str(&d.to_json().to_string()).unwrap(); drop((d, io));
        let (mut d, io) = (Desk::default(), Files::start(Arc::new(|| {}))); d.load(&v); wait(&mut d, &io, &|d| d.ed.is_some());
        assert!(d.docs[&k].unsaved() && d.docs[&k].clash.is_none()); io.ask(d.save(&k).unwrap()); wait(&mut d, &io, &|d| d.saving.is_none());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "// mine\r\nxone\r\ntwo\r\n");
        // A call of Claude's whose result comes while somebody holds the file, and a formatter left nothing of its letters: its code stays until the file is read.
        let old = |d: &mut Desk| d.docs.get_mut(&k).unwrap().write("1", false, &("two\n".into(), "'2'\n".into()), 9, true); old(&mut d); assert_eq!(d.docs[&k].live.len(), 1);
        let sees = |d: &Desk| d.docs[&k].ed.as_ref().unwrap().text.raw();
        std::fs::write(&f, "// mine\r\nxone\r\n\"2\"\r\n").unwrap(); let held = hold_locked(&f);
        d.heard(&[FileCall { id: "1".into(), state: CallState::Done, view: None, held: false }], &|_| false); for a in d.anew() { io.ask(a); } assert!(d.anew().is_empty(), "asked once");
        for _ in 0..8 { io.ask(Ask::Watch(vec![path.clone()])); std::thread::sleep(Duration::from_millis(100)); for g in io.take() { d.got(g); } assert!(sees(&d).contains("'2'")); }
        drop(held); wait(&mut d, &io, &|d| d.live.is_empty()); assert_eq!(sees(&d), "// mine\r\nxone\r\n\"2\"\r\n"); assert!(!d.docs[&k].unsaved()); let _ = std::fs::remove_dir_all(&dir);
    }
    /// The tab with the app's own `Backend`: its files, its threads and what it does on quitting.
    #[cfg(windows)]
    #[test]
    fn the_tab_with_the_real_backend() { in_a_home_of_its_own("ui::code_view::tests::the_tab_in_a_home_of_its_own"); }
    #[cfg(windows)]
    #[test]
    #[ignore = "started by the_tab_with_the_real_backend, with a home of its own"]
    fn the_tab_in_a_home_of_its_own() {
        use std::os::windows::fs::OpenOptionsExt;
        let Some(home) = own_home() else { return };
        let (kept, f, big) = (unsaved_file(), home.join("a.rs"), home.join("big.rs"));
        assert!(kept.starts_with(&home));
        let on_disk = || read_json(&kept).map(|v| v["files"].as_array().unwrap().iter().map(|f| f["raw"].as_str().unwrap().to_string()).collect::<Vec<_>>());
        std::fs::write(&f, "one\n").unwrap();
        // The last run left unsaved text, and another program holds that file while the app starts.
        let last = json!({ "files": [{ "path": f.to_string_lossy(), "base": null, "enc": 0, "raw": "last run\n" }] });
        write_json(&kept, &last);
        let held = hold_locked(&kept);
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        // A frame comes only when somebody asks for one, as in the app.
        let (tx, wakes) = std::sync::mpsc::channel(); let tx = Mutex::new(tx);
        let woke: Arc<Mutex<HashSet<String>>> = Default::default(); let by = woke.clone();
        ctx.set_request_repaint_callback(move |i| { by.lock().unwrap().insert(std::thread::current().name().unwrap_or("").into()); let _ = tx.lock().unwrap().send(Instant::now() + i.delay); });
        let b = Backend::new({ let c = ctx.clone(); Arc::new(move || c.request_repaint()) });
        assert!(is_unread(&kept));
        let mut st = CodeUi::default(); let snap = Snapshot::default();
        let cwd = home.to_string_lossy().into_owned();
        let mut frame = |st: &mut CodeUi| -> Duration {
            let s = Instant::now(); st.tick(&ctx, &b, None); let t = s.elapsed();
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000.0, 600.0))), ..Default::default() };
            let mut o = ctx.clone().run_ui(input, |ui| show(ui, &snap, st, "c", &cwd, None)); o.textures_delta.clear(); t
        };
        let mut run = |st: &mut CodeUi, what: &str, ok: &dyn Fn(&CodeUi) -> bool| {
            let from = Instant::now(); let mut next = from;
            while !ok(st) {
                assert!(from.elapsed() < Duration::from_secs(20), "{what}");
                while let Ok(t) = wakes.try_recv() { next = next.min(t); }
                if Instant::now() < next { if let Ok(t) = wakes.recv_timeout(next - Instant::now()) { next = next.min(t); } continue; }
                next = from + Duration::from_secs(60); frame(st);
            }
        };
        let (k, kb) = (norm_path(&f.to_string_lossy()), norm_path(&big.to_string_lossy()));
        let has = |st: &CodeUi, k: &str, p: &dyn Fn(&Doc) -> bool| st.real.lock().unwrap().docs.get(k).is_some_and(p);
        let text = |st: &CodeUi, k: &str| st.real.lock().unwrap().docs[k].ed.as_ref().map(|e| e.text.raw()).unwrap_or_default();
        let act = |st: &CodeUi, k: &str, f: &dyn Fn(&mut Text)| f(&mut st.real.lock().unwrap().docs.get_mut(k).unwrap().ed.as_mut().unwrap().text);
        // Typed in before it can be read: it isn't written over.
        st.pick.insert("c".into(), f.to_string_lossy().into_owned());
        run(&mut st, "opened", &|s| has(s, &k, &|d| d.ed.is_some()));
        act(&st, &k, &|t| t.type_text("new "));
        let from = Instant::now(); run(&mut st, "a second goes by", &|_| from.elapsed() > Duration::from_millis(1200));
        assert!(write_later_flush(Duration::from_secs(8)));
        drop(held); assert_eq!(read_json(&kept), Some(last));
        // Let go: the last run's text lies under the new one, and what is kept is what is on screen.
        run(&mut st, "read late", &|s| has(s, &k, &|d| d.told.is_some()));
        assert_eq!(text(&st, &k), "new one\n"); act(&st, &k, &|t| assert!(t.undo())); assert_eq!(text(&st, &k), "last run\n"); act(&st, &k, &|t| assert!(t.redo()));
        run(&mut st, "written down", &|_| on_disk().is_some_and(|v| v == ["new one\n"]));
        // Nothing is unsaved any more, but that can't be written: it is once the file is let go, without a change or a frame.
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&kept).unwrap();
        act(&st, &k, &|t| { while t.undo() {} }); while text(&st, &k) != "one\n" { act(&st, &k, &|t| assert!(t.redo())); }
        let from = Instant::now(); run(&mut st, "a second goes by", &|_| from.elapsed() > Duration::from_millis(1200));
        assert!(!has(&st, &k, &|d| d.unsaved())); assert_eq!(on_disk().unwrap(), ["new one\n"]);
        drop(held);
        let from = Instant::now(); while on_disk().is_none_or(|v| !v.is_empty()) { assert!(from.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(20)); }
        // A big file: opened, changed under unsaved text, and taken, all on threads that wake the app themselves.
        let raw = |s: &str| format!("{s} 0123456789\n").repeat(40_000);
        std::fs::write(&big, raw("a")).unwrap(); assert!(raw("a").len() > BIG);
        st.pick.insert("c".into(), big.to_string_lossy().into_owned());
        run(&mut st, "big: a thread opens it", &|s| has(s, &kb, &|d| d.working));
        run(&mut st, "big: opened", &|s| has(s, &kb, &|d| d.ed.is_some())); assert_eq!(text(&st, &kb), raw("a"));
        std::fs::write(&big, raw("b")).unwrap(); run(&mut st, "big: followed", &|s| has(s, &kb, &|d| d.ed.as_ref().is_some_and(|e| e.text.line(0).starts_with('b')))); assert_eq!(text(&st, &kb), raw("b"));
        act(&st, &kb, &|t| t.type_text("mine ")); std::fs::write(&big, raw("c")).unwrap();
        run(&mut st, "big: a clash", &|s| has(s, &kb, &|d| d.clash.is_some())); st.real.lock().unwrap().theirs(&kb, true); assert!(has(&st, &kb, &|d| d.working));
        run(&mut st, "big: taken", &|s| has(s, &kb, &|d| d.clash.is_none())); assert_eq!(text(&st, &kb), raw("c"));
        act(&st, &kb, &|t| assert!(t.undo())); assert_eq!(text(&st, &kb), format!("mine {}", raw("b")));
        act(&st, &kb, &|t| assert!(t.redo())); assert!(!has(&st, &kb, &|d| d.unsaved()));
        // Typed right before quitting: no frame comes any more.
        run(&mut st, "nothing kept any more", &|_| on_disk().is_some_and(|v| v.is_empty()));
        act(&st, &k, &|t| t.type_text("at the end "));
        let sees = text(&st, &k); assert!(on_disk().unwrap().is_empty());
        b.shutdown(false); assert!(write_later_flush(crate::backend::SETTINGS_WAIT)); assert_eq!(on_disk().unwrap(), [sees]);
        // (The tab asks for a frame each second anyway: that these threads ask, too, only their names show.)
        for t in ["unsaved-code", "files", "code-text"] { assert!(woke.lock().unwrap().contains(t), "{t} woke nobody"); }
        println!("whole way: ok");
    }
    /// The tab itself, headless, on made-up files: typing and picking end the following, and the two buttons settle a clash.
    #[test]
    fn the_tab_by_mouse_and_keys() {
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        let mut snap = Snapshot::default(); snap.code = Arc::new([("c".to_string(), demo_code("C:\\demo"))].into());
        let mut st = CodeUi { fake: Some(("code-clash".into(), Default::default())), ..Default::default() };
        let mut frame = |st: &mut CodeUi, events: Vec<egui::Event>| { let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000.0, 600.0))), events, ..Default::default() }; let mut o = ctx.clone().run_ui(input, |ui| show(ui, &snap, st, "c", "C:\\demo", None)); o.textures_delta.clear(); };
        let mut click = |st: &mut CodeUi, x: f32, y: f32| { let (pos, b) = (egui::pos2(x, y), |pressed| egui::Event::PointerButton { pos: egui::pos2(x, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }); frame(st, vec![egui::Event::PointerMoved(pos)]); frame(st, vec![b(true)]); frame(st, vec![b(false)]); frame(st, vec![egui::Event::Text("q".into())]); };
        let k = norm_path("C:\\demo\\src\\recent.rs"); let desk = |st: &CodeUi| st.fake.as_ref().unwrap().1.clone();
        click(&mut st, 990.0, 5.0); assert!(st.pick.is_empty() && desk(&st).lock().unwrap().docs[&k].clash.is_some());
        click(&mut st, 400.0, 300.0); assert_eq!(st.pick["c"], "C:\\demo\\src\\recent.rs", "typing stays with the file");
        let r = desk(&st).lock().unwrap().docs[&k].clash.as_ref().unwrap().ed.text.raw(); click(&mut st, 800.0, 300.0); assert_eq!(desk(&st).lock().unwrap().docs[&k].clash.as_ref().unwrap().ed.text.raw(), r, "Claude's side is to read");
        let hit = (0..40).any(|i| { click(&mut st, 990.0 - i as f32 * 6.0, 86.0); desk(&st).lock().unwrap().docs[&k].clash.is_none() }); assert!(hit); assert_eq!(desk(&st).lock().unwrap().docs[&k].ed.as_ref().unwrap().text.raw(), r);
        click(&mut st, 100.0, 87.0); assert_eq!(st.pick["c"], "C:\\demo\\src\\ui\\sidebar.rs"); click(&mut st, 180.0, 24.0); assert!(st.project.contains("c"));
    }
    /// Following Claude, headless: on at the start and scrolling along; each way of leaving; only the button brings it back.
    #[test]
    fn follow_ends_by_itself_and_starts_by_the_button() {
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        let mut snap = Snapshot::default(); snap.code = Arc::new([("c".to_string(), demo_code("C:\\demo"))].into());
        let k = norm_path("C:\\demo\\src\\recent.rs");
        let call = |id: &str, n: usize, file: &str| { let new: String = (0..n).map(|i| format!("new {i}\n")).collect(); crate::chat::LiveView { id: id.into(), name: "Edit".into(), path: Some(format!("C:\\demo\\src\\{file}")), total: new.chars().count(), lines: n + 1, code: new.clone(), full: Some(Arc::new(("    out\n".into(), new))), ..Default::default() } };
        let time = std::cell::Cell::new(0.0);
        let frame = |st: &mut CodeUi, l: &crate::chat::LiveView, events: Vec<egui::Event>| { time.set(time.get() + if events.is_empty() { 1.0 } else { 0.05 }); let input = egui::RawInput { time: Some(time.get()), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000.0, 400.0))), events, ..Default::default() }; let mut o = ctx.clone().run_ui(input, |ui| show(ui, &snap, st, "c", "C:\\demo", Some(l))); o.textures_delta.clear(); };
        let click = |st: &mut CodeUi, l: &crate::chat::LiveView, x: f32, y: f32| { let b = |pressed| egui::Event::PointerButton { pos: egui::pos2(x, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }; for e in [egui::Event::PointerMoved(egui::pos2(x, y)), b(true), b(false)] { frame(st, l, vec![e]); } };
        let see = |st: &CodeUi| { let d = st.fake.as_ref().unwrap().1.lock().unwrap(); let e = d.docs[&k].ed.as_ref().unwrap(); (e.scroll[1], e.text.mark(d.docs[&k].live[0].key).unwrap().line, e.text.dirty()) };
        let new = || CodeUi { fake: Some(("code".into(), Default::default())), ..Default::default() };
        let l = call("1", 80, "recent.rs");
        for way in ["wheel", "click", "type", "pick"] {
            let mut st = new(); for n in [1, 40, 60] { frame(&mut st, &call("1", n, "recent.rs"), vec![]); frame(&mut st, &call("1", n, "recent.rs"), vec![]); }
            let (y, line, dirty) = see(&st); assert!(line > 60 && line as f64 * 21.0 > y && (line as f64) * 21.0 < y + 350.0, "{way}: {y} {line}"); assert!(st.pick.is_empty() && !dirty);
            match way {
                "wheel" => for _ in 0..6 { frame(&mut st, &l, vec![egui::Event::PointerMoved(egui::pos2(600.0, 200.0)), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: Vec2::new(0.0, 5.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]); },
                "click" => click(&mut st, &l, 600.0, 200.0),
                "type" => { click(&mut st, &l, 600.0, 200.0); st.pick.clear(); frame(&mut st, &l, vec![egui::Event::Text("q".into())]); assert!(see(&st).2); }
                _ => { click(&mut st, &l, 100.0, 87.0); assert!(!st.pick["c"].ends_with("recent.rs")); }
            }
            assert!(st.pick.contains_key("c"), "{way} ends it");
            for _ in 0..12 { frame(&mut st, &l, vec![]); } // (the wheel rolls on for some frames)
            let y = see(&st).0; for _ in 0..3 { frame(&mut st, &call("1", 120, "recent.rs"), vec![]); } assert!(st.pick.contains_key("c")); if way != "pick" { assert_eq!(see(&st).0, y, "{way}: the text stays put"); assert!(see(&st).1 > 100, "Claude goes on"); }
            // Claude's next file doesn't bring it back either; the button does.
            frame(&mut st, &call("2", 1, "theme.rs"), vec![]); assert!(st.pick.contains_key("c"));
            click(&mut st, &l, 940.0, 24.0); assert!(st.pick.is_empty(), "{way}: the button"); for _ in 0..3 { frame(&mut st, &call("1", 121, "recent.rs"), vec![]); }
            let (y, line, _) = see(&st); assert!(line as f64 * 21.0 > y && (line as f64) * 21.0 < y + 350.0, "{way}: back at Claude's line");
        }
    }
    /// The wheel, both ways, one notch at a time, with Claude's piece in the text (still written, or waiting for its OK) and the user's own letters beside it; then
    /// a click and letters inside the piece.
    #[test]
    fn the_wheel_rolls_both_ways_beside_claude() {
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        let mut snap = Snapshot::default(); snap.code = Arc::new([("c".to_string(), demo_code("C:\\demo"))].into());
        let k = norm_path("C:\\demo\\src\\recent.rs");
        let call = |n: usize, done: bool| { let new: String = (0..n).map(|i| format!("new {i}\n")).collect(); crate::chat::LiveView { id: "1".into(), name: "Edit".into(), path: Some("C:\\demo\\src\\recent.rs".into()), total: new.chars().count(), lines: n + 1, code: new.clone(), full: Some(Arc::new(("    out\n".into(), new))), written: done.then_some(1.0), ..Default::default() } };
        let time = std::cell::Cell::new(0.0);
        for done in [false, true] {
            let l = call(80, done);
            let mut st = CodeUi { fake: Some(("code".into(), Default::default())), ..Default::default() };
            let frame = |st: &mut CodeUi, events: Vec<egui::Event>| { time.set(time.get() + 0.016); let input = egui::RawInput { time: Some(time.get()), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000.0, 400.0))), events, ..Default::default() }; let mut o = ctx.clone().run_ui(input, |ui| show(ui, &snap, st, "c", "C:\\demo", Some(&l))); o.textures_delta.clear(); };
            let click = |st: &mut CodeUi, y: f32| { let b = |pressed| egui::Event::PointerButton { pos: egui::pos2(600.0, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }; for e in [egui::Event::PointerMoved(egui::pos2(600.0, y)), b(true), b(false)] { frame(st, vec![e]); } };
            let notch = |st: &mut CodeUi, up: f32| { frame(st, vec![egui::Event::PointerMoved(egui::pos2(600.0, 200.0)), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: Vec2::new(0.0, up), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]); for _ in 0..40 { frame(st, vec![]); } };
            let see = |st: &CodeUi| { let d = st.fake.as_ref().unwrap().1.lock().unwrap(); let e = d.docs[&k].ed.as_ref().unwrap(); (e.scroll[1], e.text.sel.head.line, lf(&e.text.raw())) };
            for _ in 0..3 { frame(&mut st, vec![]); }
            for _ in 0..80 { notch(&mut st, 1.0); } assert_eq!(see(&st).0, 0.0, "{done}: up to the top");
            click(&mut st, 60.0); frame(&mut st, vec![egui::Event::Text("mine".into())]); assert!(see(&st).2.lines().next().unwrap().contains("mine"), "{done}");
            for i in 1..=10 { let y = see(&st).0; notch(&mut st, -1.0); assert!((see(&st).0 - y - 40.0).abs() < 0.5, "{done}, notch {i}: {y} -> {}", see(&st).0); }
            for i in 1..=4 { let y = see(&st).0; notch(&mut st, 1.0); assert!((y - see(&st).0 - 40.0).abs() < 0.5, "{done}, notch {i} up"); }
            for _ in 0..12 { notch(&mut st, -1.0); }
            click(&mut st, 200.0); frame(&mut st, vec![egui::Event::Text("inside".into())]);
            let (y, line, text) = see(&st); let l = text.lines().nth(line).unwrap(); assert!(l.contains("inside") && l.contains("new "), "{done}: {l}"); for _ in 0..5 { frame(&mut st, vec![]); } assert_eq!(see(&st), (y, line, text), "{done}: it stays");
        }
    }
    /// A Write takes the whole text out and types the new one in: the scroll comes back to its line, and with the last letter the cursor and the selection to
    /// theirs; also when it is denied. Who follows Claude, or looks around meanwhile, stays there.
    #[test]
    fn a_write_keeps_the_place_of_the_user() {
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        let mut snap = Snapshot::default(); snap.code = Arc::new([("c".to_string(), demo_code("C:\\demo"))].into());
        let k = norm_path("C:\\demo\\src\\recent.rs");
        let p = |line, byte| editor::Pos { line, byte };
        let line = |i: usize| format!("line {i}\n");
        let time = std::cell::Cell::new(0.0);
        for nl in ["\n", "\r\n"] {
        let was: String = (0..200).map(line).collect();
        // Two lines more at the top, one gone below the cursor.
        let new: String = format!("a\nb\n{}", was.replace("line 150\n", ""));
        let call = |n: usize, done: bool| crate::chat::LiveView { id: "w".into(), name: "Write".into(), path: Some("C:\\demo\\src\\recent.rs".into()), total: n, lines: new[..n].matches('\n').count() + 1, code: new[..n].into(), full: Some(Arc::new((String::new(), new[..n].into()))), written: done.then_some(1.0), ..Default::default() };
        let frame = |st: &mut CodeUi, l: Option<&crate::chat::LiveView>, events: Vec<egui::Event>| { time.set(time.get() + 1.0); let input = egui::RawInput { time: Some(time.get()), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000.0, 400.0))), events, ..Default::default() }; let mut o = ctx.clone().run_ui(input, |ui| show(ui, &snap, st, "c", "C:\\demo", l)); o.textures_delta.clear(); };
        let see = |st: &CodeUi| { let d = st.fake.as_ref().unwrap().1.lock().unwrap(); let e = d.docs[&k].ed.as_ref().unwrap(); (e.scroll[1], e.text.sel.anchor, e.text.sel.head) };
        let start = |pick: bool| {
            let mut st = CodeUi { fake: Some(("code".into(), Default::default())), ..Default::default() }; if pick { st.pick.insert("c".into(), "C:\\demo\\src\\recent.rs".into()); } frame(&mut st, None, vec![]);
            { let mut d = st.fake.as_ref().unwrap().1.lock().unwrap(); let d = d.docs.get_mut(&k).unwrap(); let mut e = Editor::new("a.rs", Arc::new(Disk { hash: 1, raw: was.replace('\n', nl), enc: Enc::Utf8 })); e.text.select(p(102, 2), p(104, 3)); d.ed = Some(e); }
            frame(&mut st, None, vec![]); st.fake.as_ref().unwrap().1.lock().unwrap().docs.get_mut(&k).unwrap().ed.as_mut().unwrap().scroll[1] = 1805.0; frame(&mut st, None, vec![]);
            assert_eq!(see(&st), (1805.0, p(102, 2), p(104, 3))); st
        };
        let write = |st: &mut CodeUi| for n in [10, 400, 900, 1300, new.len()] { frame(st, Some(&call(n, false)), vec![]); frame(st, Some(&call(n, false)), vec![]); };
        let desk = |st: &CodeUi, f: &dyn Fn(&mut Desk)| f(&mut st.fake.as_ref().unwrap().1.lock().unwrap());
        let lands = |d: &mut Desk| { let Read::Text(t) = disk(&new.replace('\n', nl)) else { panic!() }; d.read(&k, Read::Text(t)); assert!(!d.docs[&k].unsaved() && d.docs[&k].live.is_empty() && d.docs[&k].clash.is_none()); };
        let denied = |d: &mut Desk| { d.docs.get_mut(&k).unwrap().settle(None, vec![End::Out]); };
        let row = 21.0;
        // Written to its end, then it lands; or it lands while it is still typed out.
        for early in [false, true] {
            let mut st = start(true); if early { frame(&mut st, Some(&call(700, false)), vec![]); desk(&st, &|d| d.docs.get_mut(&k).unwrap().write("w", true, &(String::new(), new.clone()), 700, true)); } else { write(&mut st); frame(&mut st, Some(&call(new.len(), true)), vec![]); assert_eq!(see(&st), (1805.0 + 2.0 * row, p(104, 2), p(106, 3)), "it is all there, and waits for its OK"); }
            desk(&st, &lands); frame(&mut st, None, vec![]); assert_eq!(see(&st), (1805.0 + 2.0 * row, p(104, 2), p(106, 3)), "{early}");
        }
        // Denied: half of it was there, or all.
        for all in [false, true] {
            let mut st = start(true); frame(&mut st, Some(&call(300, false)), vec![]); if all { write(&mut st); frame(&mut st, Some(&call(new.len(), true)), vec![]); }
            desk(&st, &denied); frame(&mut st, None, vec![]); assert_eq!(see(&st), (1805.0, p(102, 2), p(104, 3)), "{all}");
        }
        // Following Claude: the view goes with it, the cursor comes back. Denied: all of it does.
        let mut st = start(false); write(&mut st); frame(&mut st, Some(&call(new.len(), true)), vec![]); let y = see(&st).0; assert!(y > 3000.0, "{y}"); desk(&st, &lands); frame(&mut st, None, vec![]); assert_eq!(see(&st), (y, p(104, 2), p(106, 3)));
        let mut st = start(false); write(&mut st); desk(&st, &denied); frame(&mut st, None, vec![]); assert_eq!(see(&st), (1805.0, p(102, 2), p(104, 3)));
        // The same with other line ends than the file had: nothing can be put together, and the view stays with Claude all the same. (Each line is another one then: the cursor goes by their number.)
        let mut st = start(false); write(&mut st); frame(&mut st, Some(&call(new.len(), true)), vec![]); let y = see(&st).0; let other = if nl == "\n" { "\r\n" } else { "\n" };
        desk(&st, &|d| { let Read::Text(t) = disk(&new.replace('\n', other)) else { panic!() }; for l in &mut d.docs.get_mut(&k).unwrap().live { (l.ok, l.asked, l.sure) = (true, true, true); } d.read(&k, Read::Text(t)); assert!(d.docs[&k].live.is_empty() && !d.docs[&k].unsaved()); }); frame(&mut st, None, vec![]); assert_eq!(see(&st), (y, p(102, 2), p(104, 3)));
        // Typed while it goes on: in front of Claude's text, not into it, so a denied Write still leaves the user's letters and the old text.
        let mut st = start(true); frame(&mut st, Some(&call(300, false)), vec![]); desk(&st, &|d| d.docs.get_mut(&k).unwrap().ed.as_mut().unwrap().text.type_text("x")); write(&mut st);
        desk(&st, &denied); desk(&st, &|d| { let d = &d.docs[&k]; assert!(d.told.is_none()); assert_eq!(d.ed.as_ref().unwrap().text.raw(), format!("x{}", was.replace('\n', nl))); });
        // Clicked into meanwhile: that is where the user is now.
        let mut st = start(true); frame(&mut st, Some(&call(700, false)), vec![]); let b = |pressed| egui::Event::PointerButton { pos: egui::pos2(600.0, 200.0), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for e in [egui::Event::PointerMoved(egui::pos2(600.0, 200.0)), b(true), b(false)] { frame(&mut st, Some(&call(700, false)), vec![e]); } let at = see(&st); assert!(at.0 < 1805.0 && at.1 == at.2 && at.1.line < 95 && at.1.line > 60, "{at:?}");
        frame(&mut st, Some(&call(new.len(), true)), vec![]); frame(&mut st, Some(&call(new.len(), true)), vec![]); assert_eq!(see(&st), at); desk(&st, &lands); frame(&mut st, None, vec![]); assert_eq!(see(&st), at);
        }
    }
    /// Ctrl+S while Claude writes in the file: it waits, and the file's name says so, and for what. With nothing of the user's to save it says nothing.
    #[test]
    fn a_save_that_waits_for_claude_says_so() {
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        let mut snap = crate::home_demo::demo_by_name("home").unwrap().0; let c = snap.sessions[0].session_id.clone(); snap.sessions[0].wait = Wait::None; snap.code = Arc::new([(c.clone(), demo_code("C:\\demo"))].into());
        let (k, l) = (norm_path("C:\\demo\\src\\recent.rs"), demo_live("C:\\demo"));
        let frame = |st: &mut CodeUi, snap: &Snapshot, live: bool, events: Vec<egui::Event>| -> String {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1400.0, 600.0))), events, ..Default::default() };
            let mut o = ctx.clone().run_ui(input, |ui| show(ui, snap, st, &c, "C:\\demo", live.then_some(&l))); o.textures_delta.clear();
            o.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).filter(|t| t.starts_with("Saves") || t.starts_with("Waits")).collect()
        };
        let click = |st: &mut CodeUi, snap: &Snapshot| { let at = egui::pos2(900.0, 65.0); let b = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }; for e in [egui::Event::PointerMoved(at), b(true), b(false)] { frame(st, snap, true, vec![e]); } };
        let ctrl_s = || egui::Event::Key { key: egui::Key::S, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers { ctrl: true, command: true, ..Default::default() } };
        let mut st = CodeUi { fake: Some(("code".into(), Default::default())), ..Default::default() };
        let desk = |st: &CodeUi| st.fake.as_ref().unwrap().1.clone();
        frame(&mut st, &snap, true, vec![]); click(&mut st, &snap); assert_eq!(desk(&st).lock().unwrap().docs[&k].live.len(), 1);
        frame(&mut st, &snap, true, vec![ctrl_s()]); assert_eq!(frame(&mut st, &snap, true, vec![]), "", "nothing to save");
        frame(&mut st, &snap, true, vec![egui::Event::Text("q".into())]); assert_eq!(frame(&mut st, &snap, true, vec![]), "", "and what is typed later isn't saved by it"); assert!(!desk(&st).lock().unwrap().docs[&k].again);
        frame(&mut st, &snap, true, vec![ctrl_s()]); let s = frame(&mut st, &snap, true, vec![]); assert_eq!(s, "Saves after Claude");
        // It waits for the user's OK, in the chat shown or (by its log) in another one.
        snap.sessions[0].wait = Wait::Ok; let s = frame(&mut st, &snap, true, vec![]); assert!(s.contains("your OK"), "{s:?}");
        let mut e = (*snap.code[&c]).clone(); e.push(crate::code::Edit { tool_id: l.id.clone(), path: "C:\\demo\\src\\recent.rs".into(), ..Default::default() });
        snap.sessions[1].wait = Wait::Ok; snap.sessions[0].wait = Wait::None; assert!(!frame(&mut st, &snap, true, vec![]).contains("your OK"), "that chat's prompt is about something else");
        snap.code = Arc::new([(snap.sessions[1].session_id.clone(), Arc::new(e))].into()); let s = frame(&mut st, &snap, false, vec![]); assert!(s.contains("your OK"), "{s:?}");
        // The call is over: it is saved, and nothing waits.
        desk(&st).lock().unwrap().docs.get_mut(&k).unwrap().stop(); assert_eq!(frame(&mut st, &snap, false, vec![]), ""); assert!(desk(&st).lock().unwrap().docs[&k].again);
    }
    /// A clash in a pane 400 px wide and 300 high: both texts, both buttons, and a way back to the lists. With nothing to pick the lists stay.
    #[test]
    fn a_clash_in_a_low_narrow_pane() {
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        let mut snap = Snapshot::default(); snap.code = Arc::new([("c".to_string(), demo_code("C:\\demo"))].into());
        let k = norm_path("C:\\demo\\src\\recent.rs"); let desk = |st: &CodeUi| st.fake.as_ref().unwrap().1.clone();
        let high = std::cell::Cell::new(300.0f32);
        let mut frame = |st: &mut CodeUi, events: Vec<egui::Event>| { let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(400.0, high.get()))), events, ..Default::default() }; let mut o = ctx.clone().run_ui(input, |ui| show(ui, &snap, st, "c", "C:\\demo", None)); o.textures_delta.clear(); };
        let mut click = |st: &mut CodeUi, x: f32, y: f32| { let (pos, b) = (egui::pos2(x, y), |pressed| egui::Event::PointerButton { pos: egui::pos2(x, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }); frame(st, vec![egui::Event::PointerMoved(pos)]); frame(st, vec![b(true)]); frame(st, vec![b(false)]); frame(st, vec![]); };
        let new = || CodeUi { fake: Some(("code-clash".into(), Default::default())), ..Default::default() };
        let settled = |st: &CodeUi| desk(st).lock().unwrap().docs[&k].clash.is_none();
        // Down the right edge: "Keep mine" above, "Take Claude's" below it.
        let mut kept = vec![];
        for y in (52..290).step_by(6) { let mut st = new(); click(&mut st, 5.0, 295.0); click(&mut st, 350.0, y as f32); if settled(&st) { kept.push(desk(&st).lock().unwrap().docs[&k].unsaved()); } }
        assert!(kept.first() == Some(&true) && kept.last() == Some(&false), "{kept:?}");
        let mut st = new(); click(&mut st, 5.0, 295.0); click(&mut st, 100.0, 24.0); assert!(!st.project.contains("c"), "the lists aren't there");
        assert!((0..60).any(|i| { click(&mut st, 395.0 - i as f32 * 6.0, 24.0); st.listed.contains("c") })); assert!(!settled(&st));
        for y in (118..300).step_by(6) { click(&mut st, 350.0, y as f32); } assert!(!settled(&st), "no buttons without the texts"); assert!((0..60).any(|i| { click(&mut st, 395.0 - i as f32 * 6.0, 135.0 - 6.0); !st.listed.contains("c") }), "and back"); st.listed.insert("c".into());
        click(&mut st, 100.0, 87.0 - 30.0); assert!(st.listed.is_empty() && st.pick.contains_key("c"), "a file is picked, and the texts have the room again next time");
        // Lower still: side by side, and both can be clicked into.
        high.set(220.0); for x in [120.0, 330.0] { let mut st = new(); click(&mut st, 200.0, 5.0); assert!(st.pick.is_empty()); click(&mut st, x, 160.0); assert!(st.pick.contains_key("c") && !settled(&st), "{x}: a text is there"); }
        high.set(150.0); let mut st = new(); for y in (50..150).step_by(6) { for x in [150.0, 350.0] { click(&mut st, x, y as f32); } } assert!(!settled(&st), "too low for the texts: no buttons"); high.set(300.0);
        let mut st = new(); click(&mut st, 5.0, 295.0); desk(&st).lock().unwrap().read(&k, Read::No("Too big".into())); click(&mut st, 300.0, 24.0); assert!(st.project.contains("c"), "nothing to pick: the lists stay");
    }
    #[test]
    fn what_was_picked_goes_with_a_new_chat_id() {
        let mut st = CodeUi::default(); st.pick.insert("a".into(), "C:\\demo\\a.rs".into()); st.project.insert("a".into()); st.listed.insert("a".into());
        st.renamed("a", "b"); st.renamed("b", "c");
        assert_eq!((st.pick.len(), st.pick["c"].as_str(), st.ids["c"].as_str()), (1, "C:\\demo\\a.rs", "a")); assert_eq!((&st.project, &st.listed), (&["c".to_string()].into(), &["c".to_string()].into()));
        st.pick.insert("d".into(), "C:\\demo\\d.rs".into()); st.renamed("c", "d"); assert_eq!((st.pick.len(), st.pick["d"].as_str()), (1, "C:\\demo\\d.rs"), "picked under the new id already");
    }
    /// Public mode: every chat's file has a text, also when another chat of the same project was open before it, and stays when that one is shown again.
    #[test]
    fn public_chats_of_one_project_all_have_their_text() {
        let (mut d, _) = crate::home_demo::demo_by_name("home").unwrap(); public_code(&mut d);
        let mut desk = Desk::default(); let mut later = 0;
        for _ in 0..2 { for s in &d.sessions {
            let files: Vec<_> = crate::code::files(&d.code[&s.session_id]).into_iter().map(|f| FileSum { path: full_path(&f.path, &s.cwd), ..f }).collect();
            if desk.trees.contains_key(&norm_path(&s.cwd)) && files.iter().any(|f| !desk.docs.contains_key(&norm_path(&f.path))) { later += 1; }
            fake_fill(&mut desk, "public", &s.cwd, &files);
            for f in &files { assert!(desk.docs[&norm_path(&f.path)].ed.is_some(), "{}", f.path); }
        } }
        assert!(later > 0, "no second chat with a file of its own: the demo shows nothing here");
    }
    /// A file on another PC isn't opened because Claude named it: its lines from the log show, and the button opens it. One on the chat's own share is.
    /// (No disk thread here: the test would call that PC itself.)
    #[test]
    fn a_far_file_waits_for_a_click() {
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        // What the log has of the chat (a refused call stays in it), and the call that runs or waits for its OK.
        let edit = |p: &str, state| crate::code::Edit { tool_id: "1".into(), tool: "Edit".into(), path: p.into(), state, hunks: vec![crate::code::Hunk { lines: vec!["-old words".into(), "+new words".into()], ..Default::default() }], ..Default::default() };
        let call = |p: &str| crate::chat::LiveView { id: "2".into(), name: "Write".into(), path: Some(p.into()), code: "live words".into(), total: 10, lines: 1, full: Some(Arc::new((String::new(), "live words".into()))), ..Default::default() };
        let size = std::cell::Cell::new(Vec2::new(1000.0, 600.0));
        let frame = |st: &mut CodeUi, cwd: &str, logged: Option<&str>, live: Option<&str>, events: Vec<egui::Event>| -> String {
            let mut snap = Snapshot::default(); if let Some(p) = logged { snap.code = Arc::new([("c".to_string(), Arc::new(vec![edit(p, crate::code::State::Failed)]))].into()); }
            let live = live.map(call);
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.get())), events, ..Default::default() };
            let mut o = ctx.clone().run_ui(input, |ui| show(ui, &snap, st, "c", cwd, live.as_ref())); o.textures_delta.clear();
            fn of(s: &egui::Shape, out: &mut String) { match s { egui::Shape::Text(t) => { *out += t.galley.text(); out.push('\n'); } egui::Shape::Vec(v) => for s in v { of(s, out); }, _ => {} } }
            let mut t = String::new(); for s in &o.shapes { of(&s.shape, &mut t); } t
        };
        let asked = |st: &CodeUi| st.real.lock().unwrap().watched();
        for far in [r"\\host\share\x.rs", "//host/share/x.rs", r"\\?\UNC\host\share\x.rs", "//?/UNC/host/share/x.rs", r"\\.\UNC\host\share\x.rs", r"\\?\GLOBALROOT\Device\Mup\host\share\x.rs", r"\\host\share\sub\..\x.rs"] {
            for cwd in [r"C:\demo", r"\\nas\work\p", r"\\host\other\p"] {
                let mut st = CodeUi::default();
                for _ in 0..3 { let t = frame(&mut st, cwd, None, Some(far), vec![]); assert!(t.contains("live words") && t.contains("Open it"), "{t}"); assert!(asked(&st).is_empty(), "a running call: {far} from {cwd}"); }
                let mut st = CodeUi::default();
                for _ in 0..3 { let t = frame(&mut st, cwd, Some(far), None, vec![]); assert!(t.contains("old words") && t.contains("new words") && t.contains("Didn't go through"), "{t}"); assert!(asked(&st).is_empty(), "a refused call: {far} from {cwd}"); }
            }
        }
        // Only the button opens it, and then it stays open, also after another file.
        let far = r"\\host\share\x.rs"; let mut st = CodeUi::default(); let b = |x: f32, y: f32, pressed| egui::Event::PointerButton { pos: egui::pos2(x, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut click = |st: &mut CodeUi, x: f32, y: f32| for e in [egui::Event::PointerMoved(egui::pos2(x, y)), b(x, y, true), b(x, y, false)] { frame(st, r"C:\demo", Some(far), None, vec![e]); };
        click(&mut st, 100.0, 60.0); assert_eq!(st.pick["c"], far, "picked in the list"); assert!(asked(&st).is_empty(), "that shows its lines");
        assert!((60..200).step_by(6).any(|y| { click(&mut st, 300.0, y as f32); !asked(&st).is_empty() }), "the button"); assert_eq!(asked(&st), [far]);
        st.pick.clear(); frame(&mut st, r"C:\demo", None, Some(r"C:\demo\a.rs"), vec![]); frame(&mut st, r"C:\demo", None, Some(far), vec![]); assert!(asked(&st).iter().any(|p| p == far));
        // Following Claude: the click stays with the file. Also in a low, narrow pane.
        size.set(Vec2::new(260.0, 220.0)); let mut st = CodeUi::default();
        assert!((128..220).step_by(6).any(|y| { click(&mut st, 50.0, y as f32); !asked(&st).is_empty() }), "the button in a small pane"); assert_eq!(st.pick["c"], far); size.set(Vec2::new(1000.0, 600.0));
        // A network drive with a letter, and the file by the share's own name (as git says it): the folder's real path tells.
        let mut st = CodeUi::default(); st.real.lock().unwrap().got(Got::Real(r"Z:\p".into(), Some(r"\\?\UNC\nas\work\p".into())));
        frame(&mut st, r"Z:\p", None, Some(r"\\nas\work\p\a.rs"), vec![]); assert_eq!(asked(&st).len(), 1);
        let mut st2 = CodeUi { real: Arc::new(Mutex::new(Desk { real: st.real.lock().unwrap().real.clone(), ..Default::default() })), ..Default::default() };
        frame(&mut st2, r"Z:\p", None, Some(far), vec![]); assert!(asked(&st2).is_empty(), "another PC than the drive's");
        // That drive was away, or its letter stood for another PC a while ago: asked again, and no old answer counts.
        let io = Files::start(Arc::new(|| {})); let (dir, near) = (std::env::temp_dir().to_string_lossy().into_owned(), r"\\nas\work\p\a.rs"); let k = norm_path(&dir);
        let old = Instant::now().checked_sub(REAL_FOR * 2).unwrap(); let share = Some(std::path::PathBuf::from(r"\\?\UNC\nas\work\p"));
        for was in [None, share.clone()] {
            let mut d = Desk::default(); d.real.insert(k.clone(), (old, Some(was)));
            assert!(!d.near(near, &dir, Some(&io))); assert!(d.real[&k].1.is_none(), "asked"); assert!(!d.near(near, &dir, Some(&io)));
            d.got(Got::Real(dir.clone(), share.clone())); assert!(d.near(near, &dir, Some(&io))); assert!(!d.near(far, &dir, Some(&io)));
        }
        let from = Instant::now(); let mut got = vec![]; while got.len() < 2 { assert!(from.elapsed() < Duration::from_secs(20)); got.extend(io.take()); std::thread::sleep(Duration::from_millis(10)); }
        assert!(got.iter().all(|g| matches!(g, Got::Real(d, Some(_)) if *d == dir)), "{got:?}");
        io.ask(Ask::Real(r"C:\no such folder of catz".into())); let g = loop { assert!(from.elapsed() < Duration::from_secs(20)); if let Some(g) = io.take().pop() { break g; } std::thread::sleep(Duration::from_millis(10)); }; assert!(matches!(g, Got::Real(_, None)), "{g:?}");
        // A long change says how it ended and that lines are missing; the one that runs shows all it has.
        let mut long = edit(far, crate::code::State::Failed); long.hunks[0].lines = vec!["+x".into(); FAR_ROWS + 500];
        let two = [edit(far, crate::code::State::Done), long]; let r = far_rows(&two, None, &|_| true);
        assert_eq!((r[0].1, r[1].1, r[2].1, r.len()), ("Earlier changes aren't shown", "Didn't go through", LEFT_OUT, FAR_ROWS + 3));
        let text = |n: usize| (0..n).map(|i| format!("l{i}\n")).collect::<String>();
        let mut l = call(far); (l.full, l.old, l.code, l.lines) = (Some(Arc::new((text(40), text(500)))), Some("l0".into()), "l499".into(), 500);
        let r = far_rows(&[], Some(&l), &|_| true); assert_eq!((r.len(), r[1], r[41], r[540]), (541, ('-', "l0"), ('+', "l0"), ('+', "l499")));
        l.full = None; let r = far_rows(&[], Some(&l), &|_| true); assert_eq!((r.len(), r[1].1), (3, LEFT_OUT));
        // The project is there itself, or on a drive with a letter.
        for (cwd, p) in [(r"\\nas\work\p", r"\\NAS\Work\p\a.rs"), (r"\\nas\work\p", "src/a.rs"), (r"\\?\UNC\nas\work\p", "//nas/work/p/a.rs"), (r"\\nas\work\p", r"C:\demo\a.rs"), (r"Z:\p", r"Z:\p\a.rs"), (r"Z:\p", "a.rs"), (r"C:\demo", r"\\?\C:\demo\a.rs")] {
            let mut st = CodeUi::default(); frame(&mut st, cwd, None, Some(p), vec![]); assert_eq!(asked(&st).len(), 1, "{p} from {cwd}");
        }
    }
    /// A file behind a link to another PC says how it opens, only where adding the chat's folder would open it.
    #[test]
    fn a_file_behind_a_link_says_what_opens_it() {
        let (dir, io) = (std::env::temp_dir().to_string_lossy().into_owned(), Files::start(Arc::new(|| {})));
        let p = format!("{}\\a.rs", dir.trim_end_matches('\\')); let k = norm_path(&p);
        let far = || Read::No(format!(r"A link leads to \\nas\work, {ELSEWHERE}"));
        let mut d = Desk::default(); d.docs.insert(k.clone(), Doc { path: p.clone(), ..Default::default() });
        d.read(&k, Read::No("Too big".into())); assert!(d.docs.get_mut(&k).unwrap().add_hint(&dir, Some(&io)).is_none() && d.docs[&k].ours.is_empty(), "nothing to ask");
        d.read(&k, far()); let hint = |d: &mut Desk, cwd: &str| d.docs.get_mut(&k).unwrap().add_hint(cwd, Some(&io));
        assert!(hint(&mut d, &dir).is_none() && hint(&mut d, "").is_none(), "not known yet");
        // (The thread looks at the real folder: no link in there.)
        let from = Instant::now(); let g = loop { assert!(from.elapsed() < Duration::from_secs(20)); if let Some(g) = io.take().pop() { break g; } std::thread::sleep(Duration::from_millis(10)); };
        assert!(matches!(&g, Got::Ours(f, c, true) if *f == p && *c == dir), "{g:?}"); d.got(g);
        assert!(hint(&mut d, &dir).unwrap().ends_with(&dir)); assert!(hint(&mut d, r"C:\other").is_none(), "another chat's folder: asked by itself");
        d.got(Got::Ours(p.clone(), dir.clone(), false)); assert!(hint(&mut d, &dir).is_none(), "a link inside the folder: adding it wouldn't help");
        // Asked again after a while, but not while the last answer is still to come.
        let long_ago = Instant::now().checked_sub(REAL_FOR * 2).unwrap(); let at = norm_path(&dir);
        for (waits, again) in [(true, false), (false, true)] { d.docs.get_mut(&k).unwrap().ours.insert(at.clone(), (long_ago, waits, true)); assert!(hint(&mut d, &dir).is_some()); assert_eq!(d.docs[&k].ours[&at].0 > long_ago, again); }
        // With unsaved text it is said, too.
        d.got(Got::Ours(p.clone(), dir.clone(), true)); d.read(&k, disk("one\n")); assert!(hint(&mut d, &dir).is_none());
        d.docs.get_mut(&k).unwrap().ed.as_mut().unwrap().text.type_text("mine "); d.read(&k, far()); assert!(d.docs[&k].clash.is_some() && hint(&mut d, &dir).is_some());
    }
    #[test]
    fn a_file_picked_before_the_folder_was_known() {
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        let snap = Snapshot::default(); let mut st = CodeUi { files: Some(Arc::new(Files::start(Arc::new(|| {})))), ..Default::default() }; st.pick.insert("c".into(), "src/a.rs".into());
        let mut frame = |st: &mut CodeUi, cwd: &str| { let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000.0, 600.0))), ..Default::default() }; let mut o = ctx.clone().run_ui(input, |ui| show(ui, &snap, st, "c", cwd, None)); o.textures_delta.clear(); };
        frame(&mut st, ""); assert!(st.real.lock().unwrap().docs.is_empty()); frame(&mut st, "C:\\demo"); assert!(st.real.lock().unwrap().docs.contains_key(&norm_path("C:\\demo\\src\\a.rs")));
    }
}
