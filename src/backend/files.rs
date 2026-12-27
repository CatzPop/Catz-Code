//! Files for the Code tab's editor: open, watch, save, and a project's tree. All disk work happens on this module's own threads; the UI
//! sends `Ask`s and takes `Got`s (`Files`). A save never writes over what somebody else wrote since the file was read (`save`), and a file goes
//! back in the encoding and with the line ends it came in: the text carries its own `\r\n`s.
use std::collections::HashMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Bigger files aren't opened, and a tree lists no more files than this.
const MAX_BYTES: u64 = 16 << 20;
const MAX_FILES: usize = 50_000;

/// The Code tab's unsaved texts, kept over a restart.
pub fn unsaved_file() -> PathBuf { crate::util::data_dir().join("unsaved-code.json") }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enc { Utf8, Utf8Bom, Utf16Le, Utf16Be, /** Windows-1252; the five bytes it leaves open stand for themselves, so every byte comes back */ Western }

impl Enc { /** In `unsaved_file` an encoding is its place here. */ pub const ALL: [Enc; 5] = [Enc::Utf8, Enc::Utf8Bom, Enc::Utf16Le, Enc::Utf16Be, Enc::Western]; }

/// A file as it was read: `raw` has its line ends as they are. `hash` is of the bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Disk { pub hash: u64, pub raw: String, pub enc: Enc }

#[derive(Clone, Debug, PartialEq)]
pub enum Read { Text(Arc<Disk>), Gone, /** why it can't be shown */ No(String), /** somebody holds it right now: the watch tries again */ Busy(String) }

#[derive(Clone, Debug, PartialEq)]
pub enum Saved { /** the new hash */ Done(u64), /** written, but what it replaced can't be looked at yet: it stays under this name until it can */ Left(u64, String), /** not written: the file isn't the one that was opened any more, this is what it holds */ Clash(Read), Failed(String) }

/// Windows-1252's characters for 0x80..=0x9F.
const WEST: [char; 32] = ['€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ'];

fn hash(b: &[u8]) -> u64 { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); b.hash(&mut h); h.finish() }

/// The text in `b`, or why it is none.
fn decode(b: &[u8]) -> Result<(String, Enc), String> {
    let wide = |b: &[u8], of: fn([u8; 2]) -> u16| -> Option<String> { b.len().is_multiple_of(2).then(|| String::from_utf16(&b.chunks_exact(2).map(|c| of([c[0], c[1]])).collect::<Vec<_>>()).ok()).flatten() };
    let odd = || "This file's text is damaged (UTF-16)".to_string();
    match b {
        [0xEF, 0xBB, 0xBF, rest @ ..] if std::str::from_utf8(rest).is_ok() => return Ok((String::from_utf8_lossy(rest).into_owned(), Enc::Utf8Bom)),
        [0xFF, 0xFE, rest @ ..] => return wide(rest, u16::from_le_bytes).map(|t| (t, Enc::Utf16Le)).ok_or_else(odd),
        [0xFE, 0xFF, rest @ ..] => return wide(rest, u16::from_be_bytes).map(|t| (t, Enc::Utf16Be)).ok_or_else(odd),
        _ => {}
    }
    if b.contains(&0) { return Err("Not a text file".into()); }
    match std::str::from_utf8(b) {
        Ok(t) => Ok((t.to_string(), Enc::Utf8)),
        Err(_) => Ok((b.iter().map(|&c| if (0x80..0xA0).contains(&c) { WEST[c as usize - 0x80] } else { c as char }).collect(), Enc::Western)),
    }
}

/// `decode` the other way. Fails for a character the file's encoding doesn't have.
fn encode(raw: &str, enc: Enc) -> Result<Vec<u8>, String> {
    Ok(match enc {
        Enc::Utf8 => raw.as_bytes().to_vec(),
        Enc::Utf8Bom => [b"\xEF\xBB\xBF", raw.as_bytes()].concat(),
        Enc::Utf16Le => std::iter::once(0xFEFF).chain(raw.encode_utf16()).flat_map(u16::to_le_bytes).collect(),
        Enc::Utf16Be => std::iter::once(0xFEFF).chain(raw.encode_utf16()).flat_map(u16::to_be_bytes).collect(),
        Enc::Western => raw.chars().map(|c| match (c as u32, WEST.iter().position(|w| *w == c)) {
            (_, Some(i)) => Ok(0x80 + i as u8),
            (n @ (0..0x80 | 0xA0..0x100), _) => Ok(n as u8),
            _ => Err(format!("this file is in Windows-1252, which has no “{c}”")),
        }).collect::<Result<_, _>>()?,
    })
}

fn read_of(b: &[u8]) -> Read { match decode(b) { Ok((raw, enc)) => Read::Text(Arc::new(Disk { hash: hash(b), raw, enc })), Err(e) => Read::No(e) } }
/// Where a link on the way to a file leads, when that is another PC (not the share of a trusted folder, or of the listed project the file is in): such a file is neither looked at nor read nor saved,
/// also not after a click, which only sees the name in the project. (Files of a running call open without one.) A link that stays on this PC is
/// followed, by a save too: what is on screen, and what is replaced, is the text of the file it leads to.
fn far_link(p: &Path) -> Option<String> {
    let to = crate::trust::link_out(p, p.ancestors().last().unwrap_or(p))?;
    // (The user's own link can lead to the project.)
    if super::load_projects().iter().any(|x| opens_as_project(p, &x.path)) { return None; }
    Some(format!("A link leads to {to}, {ELSEWHERE}"))
}
/// How `far_link`'s words end: the Code tab says then what helps (`Ask::Ours`).
pub const ELSEWHERE: &str = "on another PC, so it isn't opened here";
/// Is `p` in the folder `home`, with no link in there that leads to yet another PC? Then `p` opens once `home` is a listed project.
fn opens_as_project(p: &Path, home: &str) -> bool {
    crate::util::norm_path(&p.to_string_lossy()).strip_prefix(&crate::util::norm_path(home)).is_some_and(|r| r.starts_with('\\')) && crate::git::link_away(p, Path::new(home)).is_none()
}
/// The bytes, or what the file is instead.
fn bytes(path: &Path) -> Result<Vec<u8>, Read> {
    if let Some(why) = far_link(path) { return Err(Read::No(why)); }
    let no = |e: std::io::Error| if e.kind() == ErrorKind::NotFound { Read::Gone } else { Read::Busy(format!("Can't be opened: {e}")) };
    let md = std::fs::metadata(path).map_err(no)?;
    if md.is_dir() { return Err(Read::No("This is a folder".into())); }
    if md.len() > MAX_BYTES { return Err(Read::No(format!("Too big to show here ({} MB)", md.len() >> 20))); }
    std::fs::read(path).map_err(no)
}
pub fn read(path: &Path) -> Read { match bytes(path) { Ok(b) => read_of(&b), Err(r) => r } }

/// Tells two versions of a file apart, also ones too big to be shown. None = it can't be read.
fn mark(path: &Path) -> Option<u64> {
    struct To(std::collections::hash_map::DefaultHasher);
    impl Write for To { fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { std::hash::Hasher::write(&mut self.0, b); Ok(b.len()) } fn flush(&mut self) -> std::io::Result<()> { Ok(()) } }
    if far_link(path).is_some() { return None; }
    match bytes(path) {
        Ok(b) => Some(hash(&b)),
        Err(Read::No(_)) => { let mut h = To(Default::default()); std::io::copy(&mut std::fs::File::open(path).ok()?, &mut h).ok()?; Some(std::hash::Hasher::finish(&h.0)) }
        Err(_) => None,
    }
}

fn wide(p: &Path) -> Vec<u16> { use std::os::windows::ffi::OsStrExt; p.as_os_str().encode_wide().chain(Some(0)).collect() }
/// `new` takes the place of `old`, which keeps its rights and dates, and what `old` was goes to `aside`.
fn swap_in(old: &Path, new: &Path, aside: &Path) -> std::io::Result<()> {
    let (o, n, a) = (wide(old), wide(new), wide(aside));
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::ReplaceFileW(o.as_ptr(), n.as_ptr(), a.as_ptr(), 0, std::ptr::null(), std::ptr::null()) };
    if ok != 0 { return Ok(()); }
    let e = std::io::Error::last_os_error();
    // (It can fail half way, with the old file moved aside already.)
    if !old.exists() && aside.exists() && !again(|| std::fs::rename(aside, old).is_ok()) { return Err(std::io::Error::other(format!("{e}. What the file held is in {}", aside.display()))); }
    Err(e)
}
/// Try for half a second: a virus scanner or an indexer holds a new file for a moment.
fn again(mut f: impl FnMut() -> bool) -> bool { (0..10).any(|i| { if i > 0 { std::thread::sleep(Duration::from_millis(50)); } f() }) }
/// Give `new` the name `to`, which must be free.
fn move_new(new: &Path, to: &Path) -> std::io::Result<()> {
    let (n, t) = (wide(new), wide(to));
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(n.as_ptr(), t.as_ptr(), 0) } != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// The old versions that saves had to leave beside their files (`Saved::Left`), each with the hash of what was opened: looked at again after a restart.
fn left_file() -> PathBuf { crate::util::data_dir().join("code-left.json") }
type Left = Vec<(PathBuf, u64)>;
/// Change the list in `rec`, if it can be read; what it holds then. An empty one is no file.
fn change_left(rec: &Path, f: impl FnOnce(&mut Left)) -> std::io::Result<Left> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let v = crate::util::load_saved(rec, crate::util::LOAD_TRIES, false).map_err(std::io::Error::other)?.unwrap_or_default();
    let was: Left = v["files"].as_array().into_iter().flatten().filter_map(|f| Some((f["path"].as_str()?.into(), f["base"].as_u64()?))).collect();
    let mut now = was.clone();
    f(&mut now);
    if now == was { return Ok(now); }
    if now.is_empty() { std::fs::remove_file(rec)?; } else {
        let list: Vec<_> = now.iter().map(|(p, b)| serde_json::json!({ "path": p.to_string_lossy(), "base": b })).collect();
        crate::util::write_atomic(rec, serde_json::json!({ "files": list }).to_string().as_bytes())?;
    }
    Ok(now)
}
/// Delete an old version if it is what was opened; one that somebody changed stays for good. None = it is still held, false = its folder isn't there.
fn tidy_one(aside: &Path, base: u64) -> Option<bool> {
    if far_link(aside).is_some() { return Some(true); } // (somebody put a link there: not what was opened)
    match mark(aside) {
        Some(m) if m == base => std::fs::remove_file(aside).ok().map(|_| true),
        Some(_) => Some(true),
        None if !matches!(aside.try_exists(), Ok(false)) => None,
        None => Some(aside.parent().is_some_and(Path::exists)),
    }
}
/// Look at them until each is let go: often for a minute, then now and then.
fn tidy(mut list: Left, rec: &Path) {
    for n in 0u32.. {
        let mut done = vec![];
        list.retain(|l| match tidy_one(&l.0, l.1) { Some(d) => { if d { done.push(l.clone()); } false } None => true });
        if !done.is_empty() { if let Err(e) = change_left(rec, |l| l.retain(|x| !done.contains(x))) { eprintln!("{}: {e}", rec.display()); } }
        if list.is_empty() { return; }
        std::thread::sleep(if n < 120 { Duration::from_millis(500) } else { Duration::from_secs(30) });
    }
}
/// At the start: what the last runs had to leave.
pub(super) fn tidy_left() {
    super::named("file-tidy", || { let rec = left_file(); match change_left(&rec, |_| ()) { Ok(l) => tidy(l, &rec), Err(e) => eprintln!("{}: {e}", rec.display()) } });
}

/// Write the text if the file still holds what was opened (`base`: its hash; None = there was no file).
pub fn save(path: &Path, base: Option<u64>, raw: &str, enc: Enc) -> Saved { save_in(&left_file(), path, base, raw, enc, |_, _| ()) }
/// `rec` = `left_file`. `before(n, aside)` runs right before the n-th write to the file's name, and with 0 right after the first (tests).
fn save_in(rec: &Path, path: &Path, base: Option<u64>, raw: &str, enc: Enc, mut before: impl FnMut(u32, &Path)) -> Saved {
    let data = match encode(raw, enc) { Ok(d) => d, Err(e) => return Saved::Failed(e) };
    if let Some(why) = far_link(path) { return Saved::Failed(why); }
    // Through a link: the file it leads to is replaced, not the link. A file that isn't there: its folder's real path (Windows takes a long path only so).
    let real = std::fs::canonicalize(path).ok().or_else(|| Some(std::fs::canonicalize(path.parent()?).ok()?.join(path.file_name()?)));
    let path = &real.unwrap_or_else(|| path.to_path_buf());
    let now = match bytes(path) { Ok(b) => Some(b), Err(Read::Gone) => None, Err(Read::Busy(e)) => return Saved::Failed(e), Err(r) => return Saved::Clash(r) };
    if now.as_deref().map(hash) != base { return Saved::Clash(now.map_or(Read::Gone, |b| read_of(&b))); }
    let (mut new, mut aside) = (crate::util::tmp_for(path), crate::util::tmp_for(path));
    let written = std::fs::File::create(&new).and_then(|mut f| { f.write_all(&data)?; f.sync_all() });
    if written.is_ok() { before(1, &aside); }
    if let Err(e) = written.and_then(|_| if base.is_some() { swap_in(path, &new, &aside) } else { move_new(&new, path) }) {
        let _ = std::fs::remove_file(&new);
        // Deleted, or made, since the look. (With the old file still aside `e` says where.)
        return if path.exists() != base.is_some() && !aside.exists() { Saved::Clash(read(path)) } else { Saved::Failed(e.to_string()) };
    }
    let Some(base) = base else { return Saved::Done(hash(&data)) };
    before(0, &aside);
    // Look at what was really replaced. Somebody wrote between the look and the swap: theirs goes back, and what that replaces is looked at in turn, until
    // it is what was put there last. Nothing is deleted unseen.
    let (mut expect, mut put) = (base, hash(&data));
    for n in 2..12 {
        let mut held = None;
        again(|| { held = mark(&aside); held.is_some() });
        let Some(held) = held else {
            if n > 2 { break; }
            // Our text is in. Somebody holds the old one: looked at again until it is let go, also after a restart, and deleted only if it is what was opened.
            let name = aside.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let one = (aside, base);
            if let Err(e) = change_left(rec, |l| l.push(one.clone())) { eprintln!("{}: {e}", rec.display()); }
            let rec = rec.to_path_buf();
            super::named("file-tidy", move || tidy(vec![one], &rec));
            return Saved::Left(hash(&data), name);
        };
        if held == expect { let _ = again(|| std::fs::remove_file(&aside).is_ok()); return if n == 2 { Saved::Done(hash(&data)) } else { Saved::Clash(read(path)) }; }
        before(n, &aside);
        // (`new`'s name is free since the last swap.)
        if let Err(e) = swap_in(path, &aside, &new) { return if path.exists() { Saved::Failed(format!("the file changed while it was saved, and what it held is in {}: {e}", aside.display())) } else { let _ = move_new(&aside, path); Saved::Clash(read(path)) }; }
        std::mem::swap(&mut new, &mut aside);
        (expect, put) = (put, held);
    }
    Saved::Failed(format!("others keep writing or holding the file. What it held before is in {}", aside.display()))
}

// ---------- the project's tree
/// One row of the tree; the rows of a folder follow it, up to `end`.
#[derive(Clone, Debug, PartialEq)]
pub struct Node { pub name: String, /** from the folder, with `/` */ pub path: String, pub depth: usize, pub dir: bool, pub end: usize }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree { pub nodes: Vec<Node>, pub note: Option<String> }

/// Rows from file paths (a path that ends in `/` is a folder nobody looks into): folders first, each level by name.
pub fn tree_of(files: &[String]) -> Vec<Node> {
    #[derive(Default)] struct Dir<'a> { dirs: std::collections::BTreeMap<(String, &'a str), Dir<'a>>, files: std::collections::BTreeSet<(String, &'a str)> }
    let mut root = Dir::default();
    for f in files {
        let (dir, name) = f.rsplit_once('/').unwrap_or(("", f));
        let mut at = &mut root;
        for d in dir.split('/').filter(|d| !d.is_empty()) { at = at.dirs.entry((d.to_lowercase(), d)).or_default(); }
        if !name.is_empty() { at.files.insert((name.to_lowercase(), name)); }
    }
    fn walk(d: &Dir, at: &str, depth: usize, out: &mut Vec<Node>) {
        for ((_, n), sub) in &d.dirs {
            let (i, path) = (out.len(), format!("{at}{n}"));
            out.push(Node { name: n.to_string(), path: path.clone(), depth, dir: true, end: 0 });
            walk(sub, &format!("{path}/"), depth + 1, out);
            out[i].end = out.len();
        }
        for (_, n) in &d.files { let end = out.len() + 1; out.push(Node { name: n.to_string(), path: format!("{at}{n}"), depth, dir: false, end }); }
    }
    let mut out = vec![];
    walk(&root, "", 0, &mut out);
    out
}

/// Every file under `dir`, without asking git. Links aren't followed.
fn walk_files(dir: &Path) -> Vec<String> {
    let (mut out, mut todo) = (vec![], std::collections::VecDeque::from([(dir.to_path_buf(), String::new())]));
    while let Some((d, at)) = todo.pop_front() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let (Ok(t), name) = (e.file_type(), e.file_name().to_string_lossy().into_owned()) else { continue };
            if name == ".git" { continue; }
            if t.is_dir() { todo.push_back((e.path(), format!("{at}{name}/"))); } else if t.is_file() { out.push(format!("{at}{name}")); }
            if out.len() > MAX_FILES { return out; }
        }
    }
    out
}

/// The files of a folder without what git ignores; where git can't say (no repo, not trusted), all of them, and the note says so.
fn tree(dir: &str) -> Tree {
    let p = Path::new(dir);
    let (mut files, mut note) = match crate::git::listing(dir) {
        Ok(f) => (f, None),
        Err(_) => (walk_files(p), crate::trust::repo_of(p).map(|_| "Git is off for this folder, so ignored files are listed too".to_string())),
    };
    if files.len() > MAX_FILES { files.truncate(MAX_FILES); note = Some(format!("Only the first {MAX_FILES} files are listed")); }
    Tree { nodes: tree_of(&files), note }
}

// ---------- the threads
pub enum Ask {
    /// The files on screen: read now, and again whenever they change on disk. Sent again every second or so while they show; after `LEASE` the watch ends.
    Watch(Vec<String>),
    /// Read this file once more, also if it didn't change, as soon as nobody holds it or writes it. `Got::Anew` comes back first, with the same words:
    /// what is read of the file after that is newer than this ask.
    Anew(String, Vec<String>),
    Save { path: String, base: Option<u64>, raw: String, enc: Enc },
    Tree(String),
    /// A chat's folder: its real path, None = it can't be looked at now. (One on a network drive with a letter names its share only there.)
    Real(String),
    /// Would this file, behind a link to another PC, open if this folder (its chat's) were a project?
    Ours(String, String),
}
#[derive(Debug)]
pub enum Got { Read(String, Read), Anew(String, Vec<String>), Saved(String, Saved), Tree(String, Arc<Tree>), Real(String, Option<PathBuf>), Ours(String, String, bool) }

const LEASE: Duration = Duration::from_secs(4);
const LOOK: Duration = Duration::from_millis(400);

/// The UI's end: `ask` and `take` never wait for the disk.
pub struct Files { ask: Mutex<Sender<Ask>>, got: Arc<Mutex<Vec<Got>>> }
type Wake = Arc<dyn Fn() + Send + Sync>;
impl std::fmt::Debug for Files { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Files") } }

impl Files {
    pub fn start(wake: Wake) -> Files {
        let ((tx, rx), got) = (channel(), Arc::new(Mutex::new(vec![])));
        let g = got.clone();
        super::named("files", move || run(rx, g, wake));
        Files { ask: Mutex::new(tx), got }
    }
    pub fn ask(&self, a: Ask) { let _ = self.ask.lock().unwrap().send(a); }
    pub fn take(&self) -> Vec<Got> { std::mem::take(&mut *self.got.lock().unwrap()) }
}

/// When a file was written and how long it is; None = it isn't there, or on another PC (`far_link`).
fn stamp(p: &str) -> Option<(std::time::SystemTime, u64)> { if far_link(Path::new(p)).is_some() { return None; } let m = std::fs::metadata(p).ok()?; Some((m.modified().ok()?, m.len())) }

fn run(rx: Receiver<Ask>, got: Arc<Mutex<Vec<Got>>>, wake: Wake) {
    let put = |g: Got| { got.lock().unwrap().push(g); wake(); };
    // What each file was when it was read; None = it couldn't be yet.
    let mut seen: HashMap<String, Option<Option<(std::time::SystemTime, u64)>>> = HashMap::new();
    let (mut until, mut looked) = (Instant::now(), Instant::now());
    let listing: Arc<Mutex<std::collections::HashSet<String>>> = Default::default();
    loop {
        // With nothing to watch it sleeps until asked.
        match if seen.is_empty() { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) } else { rx.recv_timeout(LOOK.saturating_sub(looked.elapsed())) } {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => if Instant::now() > until { seen.clear(); continue; },
            Ok(Ask::Watch(v)) => {
                until = Instant::now() + LEASE;
                seen.retain(|p, _| v.contains(p));
                for p in v { if !seen.contains_key(&p) { let (s, r) = (stamp(&p), read(Path::new(&p))); seen.insert(p.clone(), (!matches!(r, Read::Busy(_))).then_some(s)); put(Got::Read(p, r)); } }
            }
            Ok(Ask::Anew(p, of)) => { until = Instant::now() + LEASE; seen.insert(p.clone(), None); put(Got::Anew(p, of)); }
            Ok(Ask::Save { path, base, raw, enc }) => {
                let r = if super::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { Saved::Failed("this copy of the app only reads".into()) } else { save(Path::new(&path), base, &raw, enc) };
                put(Got::Saved(path, r));
            }
            // (Git can take seconds: a save never waits for it.)
            Ok(Ask::Tree(dir)) => {
                if !listing.lock().unwrap().insert(dir.clone()) { continue; }
                let (l, g, w) = (listing.clone(), got.clone(), wake.clone());
                super::named("file-tree", move || { let t = tree(&dir); l.lock().unwrap().remove(&dir); g.lock().unwrap().push(Got::Tree(dir, Arc::new(t))); w(); });
            }
            // (A drive that is away can take long to say so.)
            Ok(Ask::Ours(p, dir)) => { let (g, w) = (got.clone(), wake.clone()); super::named("file-ours", move || { let yes = opens_as_project(Path::new(&p), &dir); g.lock().unwrap().push(Got::Ours(p, dir, yes)); w(); }); }
            Ok(Ask::Real(dir)) => { let (g, w) = (got.clone(), wake.clone()); super::named("file-real", move || { let p = std::fs::canonicalize(&dir).ok(); g.lock().unwrap().push(Got::Real(dir, p)); w(); }); }
        }
        // By the clock, not by the quiet between two asks: a UI that asks all the time would hold it off for good.
        if looked.elapsed() < LOOK { continue; }
        looked = Instant::now();
        for (p, was) in &mut seen {
            let s = stamp(p);
            if *was == Some(s) { continue; }
            // Somebody may be in the middle of writing it: only what holds still for a moment is read.
            std::thread::sleep(Duration::from_millis(40));
            if stamp(p) != s { continue; }
            let r = read(Path::new(p));
            if stamp(p) != s { continue; }
            if matches!(r, Read::Busy(_)) { continue; } // (the text on screen stays, and the next look tries again)
            *was = Some(s);
            put(Got::Read(p.clone(), r));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Tmp(PathBuf);
    impl Tmp { fn new(tag: &str) -> Tmp { let d = std::env::temp_dir().join(format!("catz-files-{tag}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); Tmp(d) } }
    impl Drop for Tmp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    fn names(d: &Path) -> Vec<String> { let mut v: Vec<String> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect(); v.sort(); v }
    /// The list of what is left, beside the test's folder.
    fn rec(d: &Path) -> PathBuf { d.with_extension("left.json") }
    fn save_with(path: &Path, base: Option<u64>, raw: &str, enc: Enc, before: impl FnMut(u32, &Path)) -> Saved { save_in(&rec(path.parent().unwrap()), path, base, raw, enc, before) }
    fn open(p: &Path) -> Arc<Disk> { match read(p) { Read::Text(d) => d, r => panic!("{r:?}") } }

    #[test]
    fn line_ends_and_encoding_come_back() {
        let t = Tmp::new("enc");
        let f = t.0.join("a.txt");
        let wide: Vec<u8> = [0xFF, 0xFE].into_iter().chain("é\r\nx".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let big: Vec<u8> = [0xFE, 0xFF].into_iter().chain("é\nx".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        let all: Vec<u8> = (1..=255).collect();
        for (bytes, enc) in [(b"a\r\nb\nc\r\n".to_vec(), Enc::Utf8), (b"no end".to_vec(), Enc::Utf8), (vec![], Enc::Utf8), (b"\xEF\xBB\xBFa\r\n".to_vec(), Enc::Utf8Bom), (wide, Enc::Utf16Le), (big, Enc::Utf16Be), (b"caf\xE9 \x80\r\n".to_vec(), Enc::Western), (all, Enc::Western)] {
            std::fs::write(&f, &bytes).unwrap();
            let d = open(&f);
            assert_eq!(d.enc, enc);
            let r = save(&f, Some(d.hash), &d.raw, enc);
            assert_eq!((r, std::fs::read(&f).unwrap()), (Saved::Done(d.hash), bytes), "{enc:?}");
        }
        std::fs::write(&f, b"caf\xE9").unwrap();
        let d = open(&f);
        assert_eq!(d.raw, "café");
        assert!(matches!(save(&f, Some(d.hash), "café →", d.enc), Saved::Failed(e) if e.contains('→')), "a character the encoding lacks is no question mark");
        assert_eq!(std::fs::read(&f).unwrap(), b"caf\xE9");
        std::fs::write(&f, b"PK\0\x01").unwrap();
        assert!(matches!(read(&f), Read::No(_)));
        assert_eq!(names(&t.0), ["a.txt"], "no temp file stays");
    }

    #[test]
    fn a_save_never_overwrites_what_a_chat_wrote() {
        let t = Tmp::new("clash");
        let f = t.0.join("a.rs");
        let has = |s: &str| assert_eq!(std::fs::read_to_string(&f).unwrap(), s);
        std::fs::write(&f, "one").unwrap();
        let base = Some(open(&f).hash);
        std::fs::write(&f, "claude").unwrap();
        assert!(matches!(save(&f, base, "mine", Enc::Utf8), Saved::Clash(Read::Text(d)) if d.raw == "claude")); has("claude");
        // Written between the look and the swap.
        let base = Some(open(&f).hash);
        assert!(matches!(save_with(&f, base, "mine", Enc::Utf8, |n, _| if n > 0 { std::fs::write(&f, "later").unwrap() }), Saved::Clash(Read::Text(d)) if d.raw == "later")); has("later");
        let base = Some(open(&f).hash);
        assert!(matches!(save(&f, base, "mine", Enc::Utf8), Saved::Done(h) if h == hash(b"mine"))); has("mine");
        // And once more while that is put back: the newest stays.
        let base = Some(open(&f).hash);
        assert!(matches!(save_with(&f, base, "x", Enc::Utf8, |n, _| if (1..4).contains(&n) { std::fs::write(&f, format!("v{n}")).unwrap() }), Saved::Clash(Read::Text(d)) if d.raw == "v3")); has("v3");
        // Grown past what is shown.
        let base = Some(open(&f).hash);
        std::fs::File::create(&f).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert!(matches!(save(&f, base, "x", Enc::Utf8), Saved::Clash(Read::No(_)))); assert_eq!(std::fs::metadata(&f).unwrap().len(), MAX_BYTES + 1);
        std::fs::write(&f, "v3").unwrap();
        // Two of them, with a small one between: the newest stays.
        let base = Some(open(&f).hash);
        let grow = |by: u64| std::fs::File::create(&f).unwrap().set_len(MAX_BYTES + by).unwrap();
        assert!(matches!(save_with(&f, base, "x", Enc::Utf8, |n, _| match n { 1 => grow(1), 2 => std::fs::write(&f, "small").unwrap(), 3 => grow(2), _ => {} }), Saved::Clash(Read::No(_)))); assert_eq!(std::fs::metadata(&f).unwrap().len(), MAX_BYTES + 2);
        std::fs::write(&f, "v3").unwrap();
        // Written, but the old one is held: said so, and tidied up once it is let go.
        let (base, mut held) = (Some(open(&f).hash), None);
        assert!(matches!(save_with(&f, base, "v4", Enc::Utf8, |n, aside| if n == 0 { held = Some(crate::util::hold_locked(aside)) }), Saved::Left(h, name) if h == hash(b"v4") && t.0.join(&name).exists())); has("v4");
        drop(held);
        let from = Instant::now(); while names(&t.0).len() > 1 { assert!(from.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(50)); }
        // Deleted, before the save and in the middle of it.
        let base = Some(open(&f).hash);
        assert_eq!(save_with(&f, base, "x", Enc::Utf8, |_, _| std::fs::remove_file(&f).unwrap()), Saved::Clash(Read::Gone));
        assert_eq!(save(&f, base, "x", Enc::Utf8), Saved::Clash(Read::Gone)); assert!(!f.exists());
        // A new file, and one somebody made meanwhile.
        assert!(matches!(save_with(&f, None, "x", Enc::Utf8, |_, _| std::fs::write(&f, "theirs").unwrap()), Saved::Clash(Read::Text(_)))); has("theirs");
        std::fs::remove_file(&f).unwrap();
        assert!(matches!(save(&f, None, "new", Enc::Utf8), Saved::Done(_))); has("new");
        assert_eq!(names(&t.0), ["a.rs"], "no temp file stays");
    }

    /// An old version that stays held is written down, and goes after a restart, but only if it is still what was opened.
    #[test]
    fn what_a_save_left_goes_later() {
        let t = Tmp::new("left");
        let (f, rec) = (t.0.join("a.rs"), rec(&t.0));
        let _ = std::fs::remove_file(&rec);
        let list = || change_left(&rec, |_| ()).unwrap();
        std::fs::write(&f, "one").unwrap();
        let (base, mut held) = (open(&f).hash, None);
        assert!(matches!(save_with(&f, Some(base), "two", Enc::Utf8, |n, aside| if n == 0 { held = Some(crate::util::hold_locked(aside)) }), Saved::Left(..)));
        let l = list(); assert!(l.len() == 1 && l[0].1 == base && l[0].0.exists(), "{l:?}");
        assert_eq!(tidy_one(&l[0].0, base), None, "held");
        drop(held);
        let from = Instant::now(); while rec.exists() { assert!(from.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(20)); }
        assert_eq!(names(&t.0), ["a.rs"]);
        // The next start: one as it was, one that somebody changed, one that is gone, and one whose drive isn't there.
        let at = |n: &str| t.0.join(n);
        std::fs::write(at("a.rs.tmp1-1"), "one").unwrap(); std::fs::write(at("a.rs.tmp1-2"), "one, and more").unwrap();
        change_left(&rec, |l| l.extend([at("a.rs.tmp1-1"), at("a.rs.tmp1-2"), at("a.rs.tmp1-3"), at("no folder").join("b.tmp1-4")].map(|p| (p, base)))).unwrap();
        tidy(list(), &rec);
        assert_eq!(names(&t.0), ["a.rs", "a.rs.tmp1-2"]); assert_eq!(list(), [(at("no folder").join("b.tmp1-4"), base)]);
        std::fs::remove_file(&rec).unwrap();
    }

    #[test]
    fn adding_a_folder_opens_only_what_no_link_in_it_leads_away() {
        let t = Tmp::new("ours"); let (far, real) = crate::git::tests::behind_far_link(&t.0);
        let yes = |p: &Path, home: &Path| opens_as_project(&p.join("a.rs"), &home.to_string_lossy());
        assert!(yes(&real, &t.0) && yes(&real, &real) && !yes(&real, &t.0.join("lin")), "in the folder, not beside it");
        assert!(!yes(&far, &t.0), "a link in the folder leads away");
        std::fs::write(real.join("a.rs"), "x").unwrap();
        assert!(matches!(read(&far.join("a.rs")), Read::No(e) if e.ends_with(ELSEWHERE)));
    }

    #[test]
    fn a_new_file_with_a_long_path_is_saved() {
        let t = Tmp::new("long");
        let d = std::fs::canonicalize(&t.0).unwrap().join("d".repeat(120)).join("e".repeat(120));
        std::fs::create_dir_all(&d).unwrap();
        let f = PathBuf::from(d.join("a.rs").to_string_lossy().trim_start_matches(r"\\?\"));
        assert!(matches!(save(&f, None, "new", Enc::Utf8), Saved::Done(_)));
        assert_eq!(names(&d), ["a.rs"]);
    }

    #[test]
    fn a_change_on_disk_is_seen() {
        let t = Tmp::new("watch");
        let f = t.0.join("a.rs").to_string_lossy().into_owned();
        std::fs::write(&f, "one").unwrap();
        let files = Files::start(Arc::new(|| {}));
        let next = || { let from = Instant::now(); loop { files.ask(Ask::Watch(vec![f.clone()])); if let Some(Got::Read(_, r)) = files.take().pop() { return r; } assert!(from.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(500)); } };
        assert!(matches!(next(), Read::Text(d) if d.raw == "one"));
        std::fs::write(&f, "two!").unwrap();
        assert!(matches!(next(), Read::Text(d) if d.raw == "two!"));
        // Held by somebody at the first look: read as soon as it is let go.
        std::fs::write(&f, "three").unwrap();
        let (held, other) = (crate::util::hold_locked(Path::new(&f)), Files::start(Arc::new(|| {})));
        let got = || { let from = Instant::now(); loop { other.ask(Ask::Watch(vec![f.clone()])); if let Some(Got::Read(_, r)) = other.take().pop() { return r; } assert!(from.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(100)); } };
        assert!(matches!(got(), Read::Busy(_)));
        drop(held);
        assert!(matches!(got(), Read::Text(d) if d.raw == "three"));
        assert!(matches!(next(), Read::Text(d) if d.raw == "three"));
        // Asked for once more: said first, and then the text, also if it is the same. While somebody holds it there is only the first.
        let all = |n: usize| { let (from, mut v) = (Instant::now(), vec![]); while v.len() < n { assert!(from.elapsed() < Duration::from_secs(20), "{v:?}"); files.ask(Ask::Watch(vec![f.clone()])); v.extend(files.take()); std::thread::sleep(Duration::from_millis(100)); } v };
        let anew = || { files.take(); files.ask(Ask::Anew(f.clone(), vec!["x".into()])); };
        anew(); let v = all(2); assert!(matches!(&v[..], [Got::Anew(p, of), Got::Read(_, Read::Text(d))] if *p == f && of == &["x"] && d.raw == "three"), "{v:?}");
        let held = crate::util::hold_locked(Path::new(&f));
        anew(); let v = all(1); assert!(matches!(&v[..], [Got::Anew(..)]), "{v:?}"); std::thread::sleep(Duration::from_millis(900)); assert!(files.take().is_empty());
        drop(held); let v = all(1); assert!(matches!(&v[..], [Got::Read(_, Read::Text(d))] if d.raw == "three"), "{v:?}");
        std::fs::remove_file(&f).unwrap();
        assert_eq!(next(), Read::Gone);
    }

    #[test]
    fn the_tree_leaves_out_what_git_ignores() {
        let t = Tmp::new("tree");
        for f in ["src/ui/b.rs", "src/a.rs", "Zed.md", ".gitignore", "out/x.bin", "gone.rs"] { let p = t.0.join(f); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, if f == ".gitignore" { "out/\n" } else { "x" }).unwrap(); }
        let dir = t.0.to_string_lossy().into_owned();
        let rows = |t: &Tree| t.nodes.iter().map(|n| format!("{}{}{}", " ".repeat(n.depth), n.name, if n.dir { "/" } else { "" })).collect::<Vec<_>>();
        assert!(rows(&tree(&dir)).contains(&"out/".to_string()), "no repo: everything");
        crate::git::by_hand(&t.0, &["init", "-q"]);
        crate::git::by_hand(&t.0, &["add", "gone.rs"]);
        std::fs::remove_file(t.0.join("gone.rs")).unwrap();
        let got = tree(&dir);
        assert_eq!(rows(&got), ["src/", " ui/", "  b.rs", " a.rs", ".gitignore", "Zed.md"]);
        assert_eq!((got.nodes[0].end, got.nodes[1].end, got.nodes[2].path.as_str(), got.note), (4, 3, "src/ui/b.rs", None));
        // A submodule is a folder, and what a sparse checkout left out isn't there.
        let id = "1".repeat(40);
        std::fs::create_dir_all(t.0.join("lib")).unwrap();
        crate::git::by_hand(&t.0, &["update-index", "--add", "--cacheinfo", &format!("160000,{id},lib")]);
        crate::git::by_hand(&t.0, &["add", "src"]);
        crate::git::by_hand(&t.0, &["update-index", "--skip-worktree", "src/a.rs", "src/ui/b.rs"]);
        std::fs::remove_file(t.0.join("src/a.rs")).unwrap();
        assert_eq!(rows(&tree(&dir)), ["lib/", "src/", " ui/", "  b.rs", ".gitignore", "Zed.md"]);
    }
}
