//! Integrated terminal core (board step 78): ConPTY (`pty.rs`) + the `vt100` emulator behind one shared `Session`, a pure key
//! encoder (`keys.rs`), and the process-level entry points (`--term-selftest`, `--term-host`). No egui in here.
//! Meant for steps 79-81: `host.rs` (detached host), the terminal view, the backend. Their API is `Session`, `Link`, `Key`/`Mods`.
//!
//! Names to build on:
//! - `Session::spawn(PtyOpts, repaint)` runs a shell in a local ConPTY. `Session::attach(link, cols, rows, repaint)` + `feed` / `replay` /
//!   `finish` is the same session fed from somewhere else (a host over loopback). `Session::fake(bytes, cols, rows)` is a demo, no process.
//! - Reading: `with_screen(|&vt100::Screen| ..)`, `generation()` (bumps on every change, repaint when it moves), `size()`, `title()`,
//!   `text()`, `modes()`, `set_scrollback(rows)` / `scrollback()` / `scrollback_len()`, `alive()`, `exit_code()`.
//! - Writing: `send(bytes)`, `send_key(Key, Mods)`, `paste(text)`, `resize(cols, rows)`, `kill()`. None of them blocks.
//! - `replay(bytes)` (a saved log) never answers terminal queries and never repaints; `feed(bytes)` (live output) does both.
//! - `tap(f)` hands the raw live bytes to `f` (and the screen state to start from); `exec.rs` uses it to run one command and know when it ended.
#![allow(dead_code)] // consumed by steps 79-81
pub mod exec;
pub mod host;
mod keys;
mod pty;
mod selftest;

pub use keys::{encode_key, encode_mouse, encode_paste, Key, Mods, MouseButton, MouseKind};
pub use pty::{Pty, PtyOpts};

use std::collections::BTreeMap;
use std::num::NonZeroU16;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// Lines of scrollback kept per session (the host's byte log is capped separately).
pub const SCROLLBACK: usize = 5000;

/// `--term-selftest` and `--term-host` (no window, tray or mutex). None = not a terminal flag.
pub fn run_from_args(args: &[String]) -> Option<i32> {
    if args.iter().any(|a| a == "--term-host") { return Some(host::run(args)); }
    if args.iter().any(|a| a == "--term-selftest") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        return Some(if selftest::run(args) { 0 } else { 1 });
    }
    None
}

/// Where a session's keystrokes go: a local `Pty`, or a host reached over a socket. Every method returns at once.
pub trait Link: Send + Sync {
    fn write(&self, bytes: &[u8]);
    fn resize(&self, cols: u16, rows: u16);
    fn kill(&self);
    /// Process id of the shell when known (0 = unknown).
    fn pid(&self) -> u32 { 0 }
}

impl Link for Pty {
    fn write(&self, bytes: &[u8]) { Pty::write(self, bytes) }
    fn resize(&self, cols: u16, rows: u16) { Pty::resize(self, cols, rows) }
    fn kill(&self) { Pty::kill(self) }
    fn pid(&self) -> u32 { Pty::pid(self) }
}

/// Emulator modes the input side needs (and the view for the cursor).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes { pub app_cursor: bool, pub bracketed_paste: bool, pub alt_screen: bool, pub hide_cursor: bool, pub mouse: bool }

/// vt100 callbacks: answers the few terminal queries programs wait on, keeps the title, counts what vt100 doesn't implement.
#[derive(Default)]
struct Cb {
    replies: Vec<u8>,
    title: String,
    unhandled: BTreeMap<String, u32>,
}

impl vt100::Callbacks for Cb {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) { self.title = String::from_utf8_lossy(title).into_owned(); }
    fn unhandled_csi(&mut self, screen: &mut vt100::Screen, i1: Option<u8>, i2: Option<u8>, params: &[&[u16]], c: char) {
        let p0 = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (i1, i2, c) {
            (None, None, 'n') if p0 == 6 => { let (r, col) = screen.cursor_position(); self.replies.extend_from_slice(format!("\x1b[{};{}R", r + 1, col + 1).as_bytes()); }
            (None, None, 'n') if p0 == 5 => self.replies.extend_from_slice(b"\x1b[0n"),
            (None, None, 'c') if p0 == 0 => self.replies.extend_from_slice(b"\x1b[?1;2c"),
            (Some(b'>'), None, 'c') if p0 == 0 => self.replies.extend_from_slice(b"\x1b[>0;0;0c"),
            _ => self.note(format!("CSI {}{}{}{}", i1.map(|b| (b as char).to_string()).unwrap_or_default(), params.iter().map(|p| p.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(":")).collect::<Vec<_>>().join(";"), i2.map(|b| (b as char).to_string()).unwrap_or_default(), c)),
        }
    }
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) { self.note(format!("OSC {}", params.first().map(|p| String::from_utf8_lossy(p).into_owned()).unwrap_or_default())); }
    fn unhandled_escape(&mut self, _: &mut vt100::Screen, i1: Option<u8>, i2: Option<u8>, b: u8) {
        self.note(format!("ESC {}{}{}", i1.map(|b| (b as char).to_string()).unwrap_or_default(), i2.map(|b| (b as char).to_string()).unwrap_or_default(), b as char));
    }
}

impl Cb {
    /// Diagnostics only (the spike prints them): a bounded count per distinct sequence.
    fn note(&mut self, what: String) {
        if self.unhandled.len() < 64 || self.unhandled.contains_key(&what) { *self.unhandled.entry(what).or_insert(0) += 1; }
    }
}

struct Inner {
    parser: Mutex<vt100::Parser<Cb>>,
    link: OnceLock<Arc<dyn Link>>,
    generation: AtomicU64,
    alive: AtomicBool,
    /// u64::MAX = none yet.
    exit: AtomicU64,
    repaint: Arc<dyn Fn() + Send + Sync>,
    /// Raw-output listeners (see `Session::tap`).
    taps: Mutex<Vec<(u64, TapFn)>>,
    next_tap: AtomicU64,
    /// When live output last arrived (`idle_for`).
    last_feed: Mutex<std::time::Instant>,
}

pub type TapFn = Arc<dyn Fn(&[u8]) + Send + Sync>;

/// Keeps a `Session::tap` listener registered; dropping it removes the listener.
pub struct Tap { inner: std::sync::Weak<Inner>, id: u64 }

impl Drop for Tap {
    fn drop(&mut self) {
        if let Some(i) = self.inner.upgrade() { i.taps.lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, _)| *id != self.id); }
    }
}

/// One terminal: the emulator state plus the link that feeds it. Cheap to clone (shared handle); all methods take `&self`.
/// The parser lock is never held across a write to the link.
#[derive(Clone)]
pub struct Session { inner: Arc<Inner> }

fn nz(v: u16) -> NonZeroU16 { NonZeroU16::new(v.max(1)).unwrap_or(NonZeroU16::MIN) }

impl Session {
    /// A live session with no link yet (see `set_link`). Starts alive.
    pub fn with_link_later(cols: u16, rows: u16, repaint: Arc<dyn Fn() + Send + Sync>) -> Session {
        let parser = vt100::Parser::new_with_callbacks(nz(rows), nz(cols), SCROLLBACK, Cb::default());
        Session { inner: Arc::new(Inner { parser: Mutex::new(parser), link: OnceLock::new(), generation: AtomicU64::new(1), alive: AtomicBool::new(true), exit: AtomicU64::new(u64::MAX), repaint, taps: Mutex::new(Vec::new()), next_tap: AtomicU64::new(1), last_feed: Mutex::new(std::time::Instant::now()) }) }
    }

    /// Set the link once (a second call is ignored).
    pub fn set_link(&self, link: Arc<dyn Link>) { let _ = self.inner.link.set(link); }

    /// A session fed from `link`'s other end: the caller passes its output to `feed` (or `replay` for a saved log) and calls `finish` at the end.
    pub fn attach(link: Arc<dyn Link>, cols: u16, rows: u16, repaint: Arc<dyn Fn() + Send + Sync>) -> Session {
        let s = Session::with_link_later(cols, rows, repaint);
        s.set_link(link);
        s
    }

    /// Run `opts` in a local ConPTY. Output arrives on a reader thread; the shell dies with the last handle to the session.
    pub fn spawn(opts: PtyOpts, repaint: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Session> {
        let s = Session::with_link_later(opts.cols, opts.rows, repaint);
        let pty = Arc::new(Pty::new(&opts)?);
        s.set_link(pty.clone()); // before `run`, so a query in the very first output can be answered
        let (w1, w2) = (Arc::downgrade(&s.inner), Arc::downgrade(&s.inner)); // weak: the threads must not keep a dropped session (and its shell) alive
        pty.run(
            move |b| { if let Some(i) = w1.upgrade() { Session { inner: i }.feed(b); } },
            move |code| { if let Some(i) = w2.upgrade() { Session { inner: i }.finish(Some(code)); } },
        );
        Ok(s)
    }

    /// A demo terminal showing `bytes` (VT output) on a `cols` x `rows` grid. No process, no link: input is ignored.
    pub fn fake(bytes: &[u8], cols: u16, rows: u16) -> Session {
        let s = Session::with_link_later(cols, rows, Arc::new(|| {}));
        s.replay(bytes);
        s
    }

    /// Live output: parse it, answer terminal queries (cursor position, device attributes), repaint.
    pub fn feed(&self, bytes: &[u8]) {
        *self.inner.last_feed.lock().unwrap_or_else(|e| e.into_inner()) = std::time::Instant::now();
        let replies = self.parse(bytes, true);
        if !replies.is_empty() { if let Some(l) = self.inner.link.get() { l.write(&replies); } }
        (self.inner.repaint)();
    }

    /// Saved output (a host's log on reattach): parse it only. Queries in it were answered long ago, so replying now would type them into the shell.
    pub fn replay(&self, bytes: &[u8]) { let _ = self.parse(bytes, false); }

    /// `live` = real output (taps hear it), not a saved log. The tap list is read under the parser lock, so a `tap` registered
    /// under that lock sees every later chunk exactly once; the listeners run after the lock is released.
    fn parse(&self, bytes: &[u8], live: bool) -> Vec<u8> {
        let (replies, taps) = {
            let mut p = self.inner.parser.lock().unwrap_or_else(|e| e.into_inner());
            p.process(bytes);
            let taps: Vec<TapFn> = if live { self.inner.taps.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(_, f)| f.clone()).collect() } else { Vec::new() };
            (std::mem::take(&mut p.callbacks_mut().replies), taps)
        };
        self.inner.generation.fetch_add(1, Ordering::Relaxed);
        for t in taps { t(bytes); }
        replies
    }

    /// Listen to the raw live output (`feed`, never `replay`). `init(state, cols, rows)` runs first, under the parser lock: `state` is VT bytes that
    /// rebuild the screen as it is right now (live view, cursor, modes), `cols`/`rows` its size; it returns the listener and a value for the caller.
    /// A parser that replays `state` and then gets every chunk the listener gets stays identical to this screen, nothing missed or doubled.
    /// The listener runs on the output thread: keep it short and never call back into this session from it. Dropping the `Tap` removes it.
    pub fn tap<R>(&self, init: impl FnOnce(&[u8], u16, u16) -> (TapFn, R)) -> (Tap, R) {
        let mut p = self.inner.parser.lock().unwrap_or_else(|e| e.into_inner());
        let back = p.screen().scrollback();
        if back != 0 { p.screen_mut().set_scrollback(0); } // a scrolled-back view must not leak into the snapshot
        let state = p.screen().state_formatted().into_bytes();
        if back != 0 { p.screen_mut().set_scrollback(back); }
        let (rows, cols) = { let (r, c) = p.screen().size(); (r.get(), c.get()) };
        let (f, out) = init(&state, cols, rows);
        let id = self.inner.next_tap.fetch_add(1, Ordering::Relaxed);
        self.inner.taps.lock().unwrap_or_else(|e| e.into_inner()).push((id, f));
        (Tap { inner: Arc::downgrade(&self.inner), id }, out)
    }

    /// The shell ended (or the host connection did). `code` None = unknown.
    pub fn finish(&self, code: Option<u32>) {
        if let Some(c) = code { self.inner.exit.store(c as u64, Ordering::SeqCst); }
        self.inner.alive.store(false, Ordering::SeqCst);
        self.inner.generation.fetch_add(1, Ordering::Relaxed);
        (self.inner.repaint)();
    }

    pub fn alive(&self) -> bool { self.inner.alive.load(Ordering::SeqCst) }
    /// How long since live output last arrived (since creation if none has).
    pub fn idle_for(&self) -> std::time::Duration { self.inner.last_feed.lock().unwrap_or_else(|e| e.into_inner()).elapsed() }
    pub fn exit_code(&self) -> Option<u32> { let c = self.inner.exit.load(Ordering::SeqCst); (c != u64::MAX).then_some(c as u32) }
    pub fn pid(&self) -> u32 { self.inner.link.get().map_or(0, |l| l.pid()) }
    /// Bumps whenever the screen, title or alive state may have changed.
    pub fn generation(&self) -> u64 { self.inner.generation.load(Ordering::Relaxed) }

    /// Read the emulator screen under the lock. Keep `f` short; don't call other `Session` methods inside it.
    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        let p = self.inner.parser.lock().unwrap_or_else(|e| e.into_inner());
        f(p.screen())
    }
    /// (cols, rows)
    pub fn size(&self) -> (u16, u16) { self.with_screen(|s| { let (r, c) = s.size(); (c.get(), r.get()) }) }
    pub fn title(&self) -> String { self.inner.parser.lock().unwrap_or_else(|e| e.into_inner()).callbacks().title.clone() }
    /// The visible screen as plain text (what the scrollback offset currently shows).
    pub fn text(&self) -> String { self.with_screen(|s| s.contents()) }
    pub fn modes(&self) -> Modes {
        self.with_screen(|s| Modes { app_cursor: s.application_cursor(), bracketed_paste: s.bracketed_paste(), alt_screen: s.alternate_screen(), hide_cursor: s.hide_cursor(), mouse: s.mouse_protocol_mode() != vt100::MouseProtocolMode::None })
    }
    /// Rows scrolled back from the live screen (0 = live), clamped to what exists.
    pub fn set_scrollback(&self, rows: usize) {
        self.inner.parser.lock().unwrap_or_else(|e| e.into_inner()).screen_mut().set_scrollback(rows);
        self.inner.generation.fetch_add(1, Ordering::Relaxed);
    }
    pub fn scrollback(&self) -> usize { self.with_screen(|s| s.scrollback()) }
    pub fn scrollback_len(&self) -> usize { self.with_screen(|s| s.scrollback_len()) }
    /// Sequences vt100 didn't implement, with counts (diagnostics: the spike prints them).
    pub fn unhandled(&self) -> Vec<(String, u32)> { self.inner.parser.lock().unwrap_or_else(|e| e.into_inner()).callbacks().unhandled.iter().map(|(k, v)| (k.clone(), *v)).collect() }

    /// Raw bytes to the shell. Snaps the view back to the live screen, like typing in any terminal.
    pub fn send(&self, bytes: &[u8]) {
        if bytes.is_empty() || !self.alive() { return; }
        if self.scrollback() != 0 { self.set_scrollback(0); }
        if let Some(l) = self.inner.link.get() { l.write(bytes); }
    }
    pub fn send_key(&self, key: Key, mods: Mods) { let b = encode_key(key, mods, self.modes().app_cursor); self.send(&b); }
    pub fn paste(&self, text: &str) { let b = encode_paste(text, self.modes().bracketed_paste); self.send(&b); }

    /// Report a mouse event (0-based cell) to the application if it turned mouse tracking on (Claude's fullscreen screen does:
    /// the wheel scrolls its own view). false = the application doesn't want it: handle it yourself (scrollback, selection).
    pub fn send_mouse(&self, button: Option<MouseButton>, kind: MouseKind, col: u16, row: u16, mods: Mods) -> bool {
        let (mode, sgr) = self.with_screen(|s| (s.mouse_protocol_mode(), s.mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr));
        use vt100::MouseProtocolMode as M;
        let wanted = match mode {
            M::None => false,
            M::Press => kind == MouseKind::Press,
            M::PressRelease => kind != MouseKind::Move,
            M::ButtonMotion => kind != MouseKind::Move || button.is_some(),
            M::AnyMotion => true,
        };
        if !wanted || !self.alive() { return false; } // a dead session reports nothing: the view scrolls itself
        let b = encode_mouse(button, kind, col, row, mods, sgr);
        if b.is_empty() { return false; }
        self.send_raw_unsnapped(&b);
        true
    }
    fn send_raw_unsnapped(&self, bytes: &[u8]) { if self.alive() { if let Some(l) = self.inner.link.get() { l.write(bytes); } } }

    /// Resize the emulator and the console behind it.
    pub fn resize(&self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        if self.size() == (cols, rows) { return; }
        self.inner.parser.lock().unwrap_or_else(|e| e.into_inner()).set_size(nz(rows), nz(cols));
        self.inner.generation.fetch_add(1, Ordering::Relaxed);
        if let Some(l) = self.inner.link.get() { l.resize(cols, rows); }
    }

    /// Kill the shell (and its children). `alive` turns false when the link reports the exit.
    pub fn kill(&self) { if let Some(l) = self.inner.link.get() { l.kill(); } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Rec { written: Mutex<Vec<u8>>, sizes: Mutex<Vec<(u16, u16)>>, killed: AtomicBool }
    impl Link for Rec {
        fn write(&self, b: &[u8]) { self.written.lock().unwrap().extend_from_slice(b); }
        fn resize(&self, c: u16, r: u16) { self.sizes.lock().unwrap().push((c, r)); }
        fn kill(&self) { self.killed.store(true, Ordering::SeqCst); }
    }
    fn session(cols: u16, rows: u16) -> (Session, Arc<Rec>) {
        let rec = Arc::new(Rec::default());
        (Session::attach(rec.clone(), cols, rows, Arc::new(|| {})), rec)
    }
    fn written(r: &Rec) -> Vec<u8> { std::mem::take(&mut *r.written.lock().unwrap()) }

    #[test]
    fn answers_cursor_position_and_device_attribute_queries() {
        let (s, rec) = session(20, 5);
        s.feed(b"abc\x1b[6n");
        assert_eq!(written(&rec), b"\x1b[1;4R");
        s.feed(b"\r\nxy\x1b[6n\x1b[c\x1b[5n");
        assert_eq!(written(&rec), b"\x1b[2;3R\x1b[?1;2c\x1b[0n");
    }

    #[test]
    fn replay_never_answers_queries() {
        let (s, rec) = session(20, 5);
        s.replay(b"\x1b[6n\x1b[c");
        assert!(written(&rec).is_empty());
        s.feed(b"\x1b[6n"); // queries in later live output are answered again
        assert!(!written(&rec).is_empty());
    }

    #[test]
    fn fake_session_shows_colours_and_wide_chars_and_ignores_input() {
        let s = Session::fake("\x1b[31mred\x1b[0m plain\r\n\x1b[1;32mgreen\x1b[0m 你好".as_bytes(), 40, 6);
        assert_eq!(s.size(), (40, 6));
        assert!(s.alive() && s.pid() == 0);
        s.with_screen(|sc| {
            let c = sc.cell(0, 0).unwrap();
            assert_eq!(c.contents(), "r");
            assert_eq!(c.fgcolor(), vt100::Color::Idx(1));
            let g = sc.cell(1, 0).unwrap();
            assert!(g.bold());
            assert_eq!(g.fgcolor(), vt100::Color::Idx(2));
            assert!(sc.cell(1, 6).unwrap().is_wide());
            assert!(sc.cell(1, 7).unwrap().is_wide_continuation());
        });
        assert!(s.text().contains("red plain"));
        s.send(b"x"); // no link: nothing happens, no panic
        s.send_key(Key::Enter, Mods::NONE);
        s.kill();
    }

    #[test]
    fn keys_follow_the_emulator_modes() {
        let (s, rec) = session(20, 5);
        s.send_key(Key::Up, Mods::NONE);
        assert_eq!(written(&rec), b"\x1b[A");
        s.feed(b"\x1b[?1h"); // app cursor keys on
        assert!(s.modes().app_cursor);
        s.send_key(Key::Up, Mods::NONE);
        assert_eq!(written(&rec), b"\x1bOA");
        s.paste("a\nb");
        assert_eq!(written(&rec), b"a\rb");
        s.feed(b"\x1b[?2004h"); // bracketed paste on
        s.paste("hi");
        assert_eq!(written(&rec), b"\x1b[200~hi\x1b[201~");
    }

    #[test]
    fn scrollback_collects_and_typing_returns_to_live() {
        let (s, rec) = session(10, 3);
        for i in 0..20 { s.feed(format!("line{i}\r\n").as_bytes()); }
        assert!(s.scrollback_len() >= 15);
        let live = s.text();
        s.set_scrollback(5);
        assert_eq!(s.scrollback(), 5);
        assert_ne!(s.text(), live);
        s.send(b"q");
        assert_eq!(s.scrollback(), 0);
        assert_eq!(s.text(), live);
        assert_eq!(written(&rec), b"q");
    }

    #[test]
    fn resize_reaches_emulator_and_link_once() {
        let (s, rec) = session(20, 5);
        s.resize(30, 8);
        s.resize(30, 8); // same size: nothing more
        assert_eq!(s.size(), (30, 8));
        assert_eq!(*rec.sizes.lock().unwrap(), vec![(30, 8)]);
    }

    #[test]
    fn mouse_goes_to_the_application_only_when_it_asked() {
        let (s, rec) = session(20, 5);
        assert!(!s.send_mouse(Some(MouseButton::WheelUp), MouseKind::Press, 1, 1, Mods::NONE)); // tracking off: the view scrolls itself
        assert!(written(&rec).is_empty());
        s.feed(b"\x1b[?1000h\x1b[?1006h"); // press+release tracking, SGR encoding
        assert!(s.modes().mouse);
        assert!(s.send_mouse(Some(MouseButton::WheelUp), MouseKind::Press, 1, 1, Mods::NONE));
        assert_eq!(written(&rec), b"\x1b[<64;2;2M");
        assert!(s.send_mouse(Some(MouseButton::Left), MouseKind::Release, 0, 0, Mods::NONE));
        assert_eq!(written(&rec), b"\x1b[<0;1;1m");
        assert!(!s.send_mouse(None, MouseKind::Move, 3, 3, Mods::NONE)); // plain motion isn't tracked in this mode
        assert!(written(&rec).is_empty());
        s.finish(Some(0));
        assert!(!s.send_mouse(Some(MouseButton::WheelUp), MouseKind::Press, 1, 1, Mods::NONE)); // dead: not swallowed
    }

    #[test]
    fn finish_records_exit_and_blocks_input() {
        let (s, rec) = session(20, 5);
        let g = s.generation();
        s.finish(Some(7));
        assert!(!s.alive());
        assert_eq!(s.exit_code(), Some(7));
        assert!(s.generation() > g);
        s.send(b"x");
        assert!(written(&rec).is_empty());
    }

    #[test]
    fn title_and_unhandled_sequences_are_kept() {
        let (s, _) = session(20, 5);
        s.feed(b"\x1b]0;my title\x07\x1b[?9001h");
        assert_eq!(s.title(), "my title");
        assert!(s.unhandled().iter().any(|(k, _)| k == "CSI ?9001h"), "{:?}", s.unhandled());
    }
}
