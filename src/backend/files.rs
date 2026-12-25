//! Files for the Code tab's editor: open, watch, save, and a project's tree. All disk work happens on this module's own threads; the UI
//! sends `Ask`s and takes `Got`s (`Files`). A save never writes over what somebody else wrote since the file was read (`save`), and a file goes
//! back in the encoding and with the line ends it came in: the text carries its own `\r\n`s.
#![allow(dead_code)] // until the Code tab is built on it (board feature 7)
use std::collections::HashMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Bigger files aren't opened, and a tree lists no more files than this.
const MAX_BYTES: u64 = 16 << 20;
const MAX_FILES: usize = 50_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enc { Utf8, Utf8Bom, Utf16Le, Utf16Be, /** Windows-1252; the five bytes it leaves open stand for themselves, so every byte comes back */ Western }

/// A file as it was read: `raw` has its line ends as they are. `hash` is of the bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Disk { pub hash: u64, pub raw: String, pub enc: Enc }

#[derive(Clone, Debug, PartialEq)]
pub enum Read { Text(Arc<Disk>), Gone, /** why it can't be shown */ No(String) }

#[derive(Clone, Debug, PartialEq)]
pub enum Saved { /** the new hash */ Done(u64), /** not written: the file isn't the one that was opened any more, this is what it holds */ Clash(Read), Failed(String) }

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

fn read_of(b: Vec<u8>) -> Read { match decode(&b) { Ok((raw, enc)) => Read::Text(Arc::new(Disk { hash: hash(&b), raw, enc })), Err(e) => Read::No(e) } }

pub fn read(path: &Path) -> Read {
    let md = match std::fs::metadata(path) { Ok(m) => m, Err(e) if e.kind() == ErrorKind::NotFound => return Read::Gone, Err(e) => return Read::No(format!("Can't be opened: {e}")) };
    if md.is_dir() { return Read::No("This is a folder".into()); }
    if md.len() > MAX_BYTES { return Read::No(format!("Too big to show here ({} MB)", md.len() >> 20)); }
    match std::fs::read(path) { Ok(b) => read_of(b), Err(e) if e.kind() == ErrorKind::NotFound => Read::Gone, Err(e) => Read::No(format!("Can't be opened: {e}")) }
}

fn wide(p: &Path) -> Vec<u16> { use std::os::windows::ffi::OsStrExt; p.as_os_str().encode_wide().chain(Some(0)).collect() }
/// `new` takes the place of `old`, which keeps its rights and dates, and what `old` was goes to `aside`.
fn swap_in(old: &Path, new: &Path, aside: &Path) -> std::io::Result<()> {
    let (o, n, a) = (wide(old), wide(new), wide(aside));
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::ReplaceFileW(o.as_ptr(), n.as_ptr(), a.as_ptr(), 0, std::ptr::null(), std::ptr::null()) };
    if ok != 0 { return Ok(()); }
    let e = std::io::Error::last_os_error();
    // (It can fail half way, with the old file moved aside already.)
    if !old.exists() && aside.exists() { let _ = std::fs::rename(aside, old); }
    Err(e)
}
/// Give `new` the name `to`, which must be free.
fn move_new(new: &Path, to: &Path) -> std::io::Result<()> {
    let (n, t) = (wide(new), wide(to));
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(n.as_ptr(), t.as_ptr(), 0) } != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Write the text if the file still holds what was opened (`base`: its hash; None = there was no file).
pub fn save(path: &Path, base: Option<u64>, raw: &str, enc: Enc) -> Saved { save_with(path, base, raw, enc, || ()) }
/// `between` runs after the look at the file and before the write (tests).
fn save_with(path: &Path, base: Option<u64>, raw: &str, enc: Enc, between: impl FnOnce()) -> Saved {
    let data = match encode(raw, enc) { Ok(d) => d, Err(e) => return Saved::Failed(e) };
    // Through a link: the file it leads to is replaced, not the link.
    let path = &std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let now = match std::fs::read(path) { Ok(b) => Some(b), Err(e) if e.kind() == ErrorKind::NotFound => None, Err(e) => return Saved::Failed(e.to_string()) };
    if now.as_deref().map(hash) != base { return Saved::Clash(now.map_or(Read::Gone, read_of)); }
    let (tmp, aside) = (crate::util::tmp_for(path), crate::util::tmp_for(path));
    let written = std::fs::File::create(&tmp).and_then(|mut f| { f.write_all(&data)?; f.sync_all() });
    between();
    let done = written.and_then(|_| if base.is_some() { swap_in(path, &tmp, &aside) } else { move_new(&tmp, path) });
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        // Deleted, or made, since the look.
        let here = path.exists();
        return if here != base.is_some() { Saved::Clash(read(path)) } else { Saved::Failed(e.to_string()) };
    }
    if base.is_some() {
        // What was really replaced: somebody wrote between the look and the swap, so theirs goes back.
        if let Ok(old) = std::fs::read(&aside) { if Some(hash(&old)) != base {
            return match swap_in(path, &aside, &tmp) { Ok(()) => { let _ = std::fs::remove_file(&tmp); Saved::Clash(read_of(old)) } Err(e) => Saved::Failed(format!("the file changed while it was saved, and what it held is in {}: {e}", aside.display())) };
        } }
        let _ = std::fs::remove_file(&aside);
    }
    Saved::Done(hash(&data))
}

// ---------- the project's tree
/// One row of the tree; the rows of a folder follow it, up to `end`.
#[derive(Clone, Debug, PartialEq)]
pub struct Node { pub name: String, /** from the folder, with `/` */ pub path: String, pub depth: usize, pub dir: bool, pub end: usize }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree { pub nodes: Vec<Node>, pub note: Option<String> }

/// Rows from file paths (a path that ends in `/` is a folder nobody looks into): folders first, each level by name.
fn tree_of(files: &[String]) -> Vec<Node> {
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
    Save { path: String, base: Option<u64>, raw: String, enc: Enc },
    Tree(String),
}
#[derive(Debug)]
pub enum Got { Read(String, Read), Saved(String, Saved), Tree(String, Arc<Tree>) }

const LEASE: Duration = Duration::from_secs(4);
const LOOK: Duration = Duration::from_millis(400);

/// The UI's end: `ask` and `take` never wait for the disk.
pub struct Files { ask: Mutex<Sender<Ask>>, got: Arc<Mutex<Vec<Got>>> }
type Wake = Arc<dyn Fn() + Send + Sync>;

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

/// When a file was written and how long it is; None = it isn't there.
fn stamp(p: &str) -> Option<(std::time::SystemTime, u64)> { let m = std::fs::metadata(p).ok()?; Some((m.modified().ok()?, m.len())) }

fn run(rx: Receiver<Ask>, got: Arc<Mutex<Vec<Got>>>, wake: Wake) {
    let put = |g: Got| { got.lock().unwrap().push(g); wake(); };
    let mut seen: HashMap<String, Option<(std::time::SystemTime, u64)>> = HashMap::new();
    let mut until = Instant::now();
    let listing: Arc<Mutex<std::collections::HashSet<String>>> = Default::default();
    loop {
        // With nothing to watch it sleeps until asked.
        match if seen.is_empty() { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) } else { rx.recv_timeout(LOOK) } {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => if Instant::now() > until { seen.clear(); continue; },
            Ok(Ask::Watch(v)) => {
                until = Instant::now() + LEASE;
                seen.retain(|p, _| v.contains(p));
                for p in v { if !seen.contains_key(&p) { let s = stamp(&p); put(Got::Read(p.clone(), read(Path::new(&p)))); seen.insert(p, s); } }
                continue;
            }
            Ok(Ask::Save { path, base, raw, enc }) => {
                let r = if super::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { Saved::Failed("this copy of the app only reads".into()) } else { save(Path::new(&path), base, &raw, enc) };
                put(Got::Saved(path, r));
                continue;
            }
            // (Git can take seconds: a save never waits for it.)
            Ok(Ask::Tree(dir)) => {
                if !listing.lock().unwrap().insert(dir.clone()) { continue; }
                let (l, g, w) = (listing.clone(), got.clone(), wake.clone());
                super::named("file-tree", move || { let t = tree(&dir); l.lock().unwrap().remove(&dir); g.lock().unwrap().push(Got::Tree(dir, Arc::new(t))); w(); });
                continue;
            }
        }
        for (p, was) in &mut seen {
            let s = stamp(p);
            if s == *was { continue; }
            // Somebody may be in the middle of writing it: only what holds still for a moment is read.
            std::thread::sleep(Duration::from_millis(40));
            if stamp(p) != s { continue; }
            let r = read(Path::new(p));
            if stamp(p) != s { continue; }
            *was = s;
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
        assert!(matches!(save_with(&f, base, "mine", Enc::Utf8, || std::fs::write(&f, "later").unwrap()), Saved::Clash(Read::Text(d)) if d.raw == "later")); has("later");
        let base = Some(open(&f).hash);
        assert!(matches!(save(&f, base, "mine", Enc::Utf8), Saved::Done(h) if h == hash(b"mine"))); has("mine");
        // Deleted, before the save and in the middle of it.
        let base = Some(open(&f).hash);
        assert_eq!(save_with(&f, base, "x", Enc::Utf8, || std::fs::remove_file(&f).unwrap()), Saved::Clash(Read::Gone));
        assert_eq!(save(&f, base, "x", Enc::Utf8), Saved::Clash(Read::Gone)); assert!(!f.exists());
        // A new file, and one somebody made meanwhile.
        assert!(matches!(save_with(&f, None, "x", Enc::Utf8, || std::fs::write(&f, "theirs").unwrap()), Saved::Clash(Read::Text(_)))); has("theirs");
        std::fs::remove_file(&f).unwrap();
        assert!(matches!(save(&f, None, "new", Enc::Utf8), Saved::Done(_))); has("new");
        assert_eq!(names(&t.0), ["a.rs"], "no temp file stays");
    }

    #[test]
    fn a_change_on_disk_is_seen() {
        let t = Tmp::new("watch");
        let f = t.0.join("a.rs").to_string_lossy().into_owned();
        std::fs::write(&f, "one").unwrap();
        let files = Files::start(Arc::new(|| {}));
        let next = || { let from = Instant::now(); loop { files.ask(Ask::Watch(vec![f.clone()])); if let Some(Got::Read(_, r)) = files.take().pop() { return r; } assert!(from.elapsed() < Duration::from_secs(60)); std::thread::sleep(Duration::from_millis(500)); } };
        assert!(matches!(next(), Read::Text(d) if d.raw == "one"));
        std::fs::write(&f, "two!").unwrap();
        assert!(matches!(next(), Read::Text(d) if d.raw == "two!"));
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
    }
}
