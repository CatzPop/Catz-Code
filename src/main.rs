// Catz Code: a native control panel for all your Claude Code sessions.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod anthropic;
mod attach;
mod changes;
mod gate;
mod git;
mod notify;
mod prompts;
mod search;
mod seen;
mod worktree;
mod autostart;
mod backend;
mod board;
mod buildq;
#[allow(dead_code)]
mod board_metro;
#[allow(dead_code)]
mod chat;
mod chathost;
#[allow(dead_code)]
mod code;
mod console;
#[allow(dead_code)]
mod home;
mod home_demo;
#[allow(dead_code)]
mod home_inspector;
#[allow(dead_code)]
mod home_layout;
#[allow(dead_code)]
mod home_tree;
mod limit_log;
#[allow(dead_code)]
mod links;
mod look;
mod mcp;
mod models;
mod phone;
mod plan;
mod popup;
mod pricing;
mod scaffold;
mod term;
mod termmcp;
mod topics;
mod transcript;
mod trust;
mod theme;
mod ui;
mod update;
mod history;
mod usage;
mod util;

use backend::{Backend, Level};
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// Pre-rename names on purpose: a Catz Code exe and an older Claude Dashboard exe must still see each other as one app.
const INSTANCE_MUTEX: &str = "Local\\ClaudeDashboardNative.Instance";
const SHOW_EVENT: &str = "Local\\ClaudeDashboardNative.Show";
const QUIT_EVENT: &str = "Local\\ClaudeDashboardNative.Quit";

/// Restart leaves the chat hosts running; the new copy reattaches them.
const RESTART_LABEL: &str = "Restart";
/// Tray "Restart" was clicked: relaunch once this process has shut down.
static RESTART: AtomicBool = AtomicBool::new(false);
/// Set by the tray's "Quit and stop all chats": the shutdown then sends `{kill}` to every chat host. Plain Quit leaves them running.
static STOP_CHATS: AtomicBool = AtomicBool::new(false);
/// A release build newer than this exe is waiting (checked off the UI thread every few seconds).
static UPDATE_READY: AtomicBool = AtomicBool::new(false);
/// Set by the header's Restart button (ui.rs); `App::logic` then restarts like the tray item.
static RESTART_CLICKED: AtomicBool = AtomicBool::new(false);
/// "Start with Windows" as the Run key last said (read at start, after the tray item and after the Settings switch); the tray tick and the Settings window both show it.
static AUTOSTART_ON: AtomicBool = AtomicBool::new(false);
/// The single-instance mutex, so a launch-time update can hand it to the new copy.
static INSTANCE: AtomicUsize = AtomicUsize::new(0);

fn release_instance() {
    let h = INSTANCE.swap(0, Ordering::SeqCst);
    if h != 0 { unsafe { windows_sys::Win32::Foundation::CloseHandle(h as _); } }
}

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }
/// One of the names above; a test copy (`util::test_copy`) has its own, so it never talks to the running app.
fn shared_name(s: &str) -> Vec<u16> { if util::test_copy().is_some() { wide(&format!("{s}.Test")) } else { wide(s) } }

/// Lets a UI-thread-only value into the menu event handler, which must be Send + Sync.
/// Sound because muda on Windows calls that handler synchronously from the tray menu's
/// window procedure, i.e. on the same thread that created the menu items.
struct UiThread<T>(T);
unsafe impl<T> Send for UiThread<T> {}
unsafe impl<T> Sync for UiThread<T> {}
impl<T> UiThread<T> { fn get(&self) -> &T { &self.0 } } // a method call captures the wrapper, not the field

/// Only one copy runs. A second launch just asks the first to show its window, then exits.
fn single_instance() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::{CreateMutexW, OpenEventW, SetEvent, EVENT_MODIFY_STATE};
    unsafe {
        let m = CreateMutexW(std::ptr::null(), 0, shared_name(INSTANCE_MUTEX).as_ptr());
        if !m.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            // Started by the crash watcher, but the app is back already: don't bring its window up.
            if std::env::args().any(|a| a == autostart::AFTER_CRASH) { return false; }
            // `--quit` asks the running copy to quit (same as the tray's Quit); anything else shows it.
            let which = if std::env::args().any(|a| a == "--quit") { QUIT_EVENT } else { SHOW_EVENT };
            let e = OpenEventW(EVENT_MODIFY_STATE, 0, shared_name(which).as_ptr());
            if !e.is_null() { SetEvent(e); }
            return false;
        }
        // Kept for the life of the process (only a launch-time update releases it early).
        INSTANCE.store(m as usize, Ordering::SeqCst);
    }
    true
}

fn show_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

/// After a restart the window can be the foreground one while no control inside it holds keyboard focus; Windows then dings on every
/// key until the user clicks away and back. Give the window the keyboard focus when it is foreground and nothing in this thread has it.
fn fix_keyboard_focus(hwnd: isize, shown: bool) {
    #[cfg(windows)] unsafe {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        if hwnd == 0 || !shown { return; }
        if GetForegroundWindow() as isize == hwnd && GetFocus().is_null() { SetFocus(hwnd as _); }
    }
}

/// The app icon (assets/cat.png, drawn by scripts/make_icon.py) at `size` px; optional status badge bottom-right.
fn cat_icon(size: u32, badge: Option<[u8; 3]>) -> (Vec<u8>, u32, u32) {
    let src = image::load_from_memory(include_bytes!("../assets/cat.png")).expect("embedded icon").to_rgba8();
    let mut rgba = image::imageops::resize(&src, size, size, image::imageops::FilterType::Lanczos3).into_raw();
    if let Some(b) = badge {
        for y in 0..size {
            for x in 0..size {
                let (bx, by) = (x as f32 - size as f32 * 0.78, y as f32 - size as f32 * 0.78);
                let bd = (bx * bx + by * by).sqrt();
                if bd <= size as f32 * 0.22 {
                    let i = ((y * size + x) * 4) as usize;
                    let col = if bd > size as f32 * 0.17 { [0x0b, 0x0d, 0x12] } else { b };
                    rgba[i..i + 4].copy_from_slice(&[col[0], col[1], col[2], 255]);
                }
            }
        }
    }
    (rgba, size, size)
}

fn tray_icon_img(badge: Option<[u8; 3]>) -> tray_icon::Icon {
    let (rgba, w, h) = cat_icon(32, badge);
    tray_icon::Icon::from_rgba(rgba, w, h).expect("icon")
}

/// winit only sets ICON_SMALL (title bar); the taskbar button uses ICON_BIG, so set it too.
fn set_taskbar_icon(hwnd: isize) {
    #[cfg(windows)] unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIcon, SendMessageW, ICON_BIG, WM_SETICON};
        if hwnd == 0 { return; }
        let (mut px, w, h) = cat_icon(64, None);
        for p in px.chunks_exact_mut(4) { p.swap(0, 2); } // RGBA -> BGRA
        let and_mask = vec![0u8; (w * h / 8) as usize];
        let icon = CreateIcon(std::ptr::null_mut(), w as i32, h as i32, 1, 32, and_mask.as_ptr(), px.as_ptr());
        if !icon.is_null() { SendMessageW(hwnd as _, WM_SETICON, ICON_BIG as usize, icon as isize); }
    }
}

/// NVIDIA's OpenGL driver (seen on 621.01, RTX 4060 Ti) keeps a copy of every vertex/index upload in its own 1 GB arenas
/// (header points into nvoglv64.dll): egui_glow re-uploads each mesh with glBufferData every frame, so the app grew
/// ~25 MB/min, 15 GB after 9 h. Synchronous debug output stops it (off-screen copy at 10 fps: +14.8 MB/min -> flat; debug output
/// alone: no change). Presumably because it turns off the driver's threaded optimization, which forum reports blame for this
/// leak in drivers since ~572.83; not verified. Only on NVIDIA with KHR_debug / GL 4.3. `CATZ_GL=off` skips it.
fn gl_driver_workaround(gl: &eframe::glow::Context) {
    use eframe::glow::{self, HasContext};
    if std::env::var("CATZ_GL").is_ok_and(|v| v == "off") { return; }
    unsafe {
        let vendor = gl.get_parameter_string(glow::VENDOR);
        if !vendor.to_ascii_uppercase().contains("NVIDIA") || !gl.supports_debug() { return; }
        gl.enable(glow::DEBUG_OUTPUT);
        gl.enable(glow::DEBUG_OUTPUT_SYNCHRONOUS);
        for _ in 0..8 { if gl.get_error() == glow::NO_ERROR { break; } } // leave no stale error for egui_glow's checks
    }
}

fn setup_style(ctx: &egui::Context) {
    // Segoe UI for text, Cascadia for code; egui's bundled fonts stay as fallbacks (emoji, symbols).
    let mut fonts = egui::FontDefinitions::default();
    let load = |f: &str| std::fs::read(format!("C:\\Windows\\Fonts\\{f}")).ok();
    if let Some(d) = load("segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), Arc::new(egui::FontData::from_owned(d)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    if let Some(d) = load("seguisym.ttf") {
        fonts.font_data.insert("segoe-sym".into(), Arc::new(egui::FontData::from_owned(d)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().push("segoe-sym".into());
    }
    // Named weights (egui's .strong() only changes colour): "semibold" for names/titles, "bold" for big numbers.
    for (fam, file) in [("semibold", "seguisb.ttf"), ("bold", "segoeuib.ttf")] {
        let mut list: Vec<String> = vec![];
        if let Some(d) = load(file) { fonts.font_data.insert(fam.into(), Arc::new(egui::FontData::from_owned(d))); list.push(fam.into()); }
        list.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(egui::FontFamily::Name(fam.into()), list);
    }
    if let Some(d) = load("CascadiaMono.ttf").or_else(|| load("consola.ttf")) {
        fonts.font_data.insert("mono".into(), Arc::new(egui::FontData::from_owned(d)));
        fonts.families.entry(egui::FontFamily::Monospace).or_default().insert(0, "mono".into());
    }
    ctx.set_fonts(fonts);

    theme::apply_visuals(ctx); // the theme from ui-prefs is set (and the visuals redone) when the UI loads its prefs
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.5));
        s.text_styles.insert(egui::TextStyle::Monospace, egui::FontId::monospace(13.0));
    });
}

struct App {
    ui: ui::Ui,
    b: Arc<Backend>,
    quit: Arc<AtomicBool>,
    tray: Option<TrayIcon>, // None in --shot mode
    tray_state: (usize, usize),
    hwnd: isize,
    shown: bool,
    start_hidden: bool,
    just_hid: bool,
    /// The pane slots and chats whose Console a click on a building row opened (`Ui::output_tab`).
    output_tab: Vec<(usize, String)>,
    shot: Option<Shot>,
    popups: popup::Popups,
    /// Tray "Phone server" checkbox, kept in step when the sidebar's Phone menu flips it. None in --shot mode.
    phone_check: Option<Arc<UiThread<CheckMenuItem>>>,
    /// The tray's "Start with Windows" tick: follows `AUTOSTART_ON` (the Settings window can change it too).
    startup_check: Option<Arc<UiThread<CheckMenuItem>>>,
    /// Tray "Restart" item; its label says when a new build is waiting.
    restart_item: Option<Arc<UiThread<MenuItem>>>,
    update_shown: bool,
    /// A `frames:` line in the log every 5 min the window is shown (10 s with `CATZ_PROF=1`). None in a `--shot` copy (its hold has its own).
    frame_log: Option<FrameLog>,
    /// When this frame's `logic` began (`FrameLog` measures from there to the end of `Ui::draw`).
    frame_t0: std::time::Instant,
}

/// `--shot <file.png> [--view home|new|first|board|usage|<id>] [--demo [perm|ask]]`: a read-only second copy (no tray, no single-instance check,
/// no token spending) that renders the real UI, saves one screenshot and exits. For checking the look without
/// touching the running app or sending any input.
/// `resize`: `--resize WxH` resizes the window ~1 s after launch (like maximizing), to check the layout follows.
/// `opened`: the views were opened. Once only: public mode closes some of them again, and reopening would put the picture off forever.
/// `early`: they were opened before the first snapshot (public mode), so the picture still has to wait for it.
struct Shot { path: String, view: String, started: std::time::Instant, opened: bool, early: bool, asked: bool, done: Arc<AtomicBool>, resize: Option<[f32; 2]>, frames: Option<FrameLog> }

/// Backend `repaint` calls so far (`FrameLog` prints how many came in each 10 s).
static POKES: AtomicUsize = AtomicUsize::new(0);

/// A frame that kept the window waiting longer than this gets its own line in the log, at most `SLOW_LINES` a period.
const SLOW_MS: f64 = 200.0;
const SLOW_LINES: u32 = 10;
/// The open views, for the log ("" = only the home view).
fn open_views(p: &ui::panes::Panes) -> String {
    p.open().into_iter().map(|i| match &p.views[i] { ui::Sel::New(_) => "new chat".to_string(), v => ui::panes::code(v) }).collect::<Vec<_>>().join(", ")
}

/// What the window paints: frames, what asked for them (egui's repaint causes, file:line), backend pokes and the UI thread's CPU,
/// to stderr (the log) every `period` s of the window being shown. A `--shot` copy's hold (`CATZ_SHOT_HOLD`) and `CATZ_PROF`: 10 s; the real app: 5 min.
struct FrameLog { period: f64, since: std::time::Instant, last: std::time::Instant, quick: u32, pokes0: usize, wakes0: Sites, skips0: Sites, frames: u32, causes: std::collections::BTreeMap<(&'static str, u32), u32>, cpu0: f64,
    /// The longest frame of the period (ms from `App::logic` to the end of `Ui::draw`; the painting after it isn't counted) and the views open in it; frames over `SLOW_MS`.
    longest: (f64, String), slow: u32, all_frames: u32, all_since: std::time::Instant, all_cpu0: f64 }

/// Backend wakes per call site (`backend::WAKES` / `SKIPS`).
type Sites = std::collections::BTreeMap<(&'static str, u32), u64>;
/// The sites that counted since `before`, most first: "state.rs:960 x8, ...".
fn site_counts(now: &Sites, before: &Sites) -> String {
    let mut by: Vec<_> = now.iter().map(|(k, n)| (k, n - before.get(k).copied().unwrap_or(0))).filter(|w| w.1 > 0).collect();
    by.sort_by(|a, b| b.1.cmp(&a.1));
    by.iter().take(8).map(|((f, l), n)| format!("{f}:{l} x{n}")).collect::<Vec<_>>().join(", ")
}

/// CPU the calling thread has used, in TSC cycles (`QueryThreadCycleTime`: exact; `GetThreadTimes` counts whole 15.6 ms clock ticks,
/// so a UI thread that runs ~1-3 ms a frame read anywhere from 0 to 2x its real share). Turn a difference into seconds with `tsc_hz`.
fn thread_cpu() -> f64 {
    #[cfg(all(windows, target_arch = "x86_64"))] unsafe {
        #[link(name = "kernel32")]
        unsafe extern "system" { fn QueryThreadCycleTime(thread: windows_sys::Win32::Foundation::HANDLE, cycles: *mut u64) -> i32; }
        tsc_hz();
        let mut c = 0u64;
        if QueryThreadCycleTime(windows_sys::Win32::System::Threading::GetCurrentThread(), &mut c) == 0 { return 0.0; }
        c as f64
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))] { 0.0 }
}

/// The TSC's rate (cycles a second), measured against the clock since the first call (good to well under 1% after a second).
fn tsc_hz() -> f64 {
    #[cfg(target_arch = "x86_64")] {
        static T0: std::sync::OnceLock<(std::time::Instant, u64)> = std::sync::OnceLock::new();
        let (t0, c0) = *T0.get_or_init(|| (std::time::Instant::now(), unsafe { std::arch::x86_64::_rdtsc() }));
        let secs = t0.elapsed().as_secs_f64();
        if secs < 0.2 { return f64::INFINITY; } // too early to tell: reads as 0% rather than a wild number
        (unsafe { std::arch::x86_64::_rdtsc() } - c0) as f64 / secs
    }
    #[cfg(not(target_arch = "x86_64"))] { f64::INFINITY }
}

impl FrameLog {
    fn new(period: f64) -> Self { let (now, cpu) = (std::time::Instant::now(), thread_cpu()); look::SHOT_CALM.store(std::env::var_os("CATZ_SHOT_CALM").is_some(), Ordering::Relaxed); Self { period, since: now, last: now, quick: 0, pokes0: POKES.load(Ordering::Relaxed), wakes0: backend::WAKES.lock().unwrap().clone(), skips0: backend::SKIPS.lock().unwrap().clone(), frames: 0, causes: Default::default(), cpu0: cpu, longest: (0.0, String::new()), slow: 0, all_frames: 0, all_since: now, all_cpu0: cpu } }
    /// `ms`: how long this frame took.
    fn frame(&mut self, ctx: &egui::Context, ms: f64, panes: &ui::panes::Panes) {
        self.frames += 1;
        if ms > self.longest.0 { self.longest = (ms, open_views(panes)); }
        if ms > SLOW_MS {
            self.slow += 1;
            if self.slow <= SLOW_LINES { eprintln!("slow frame: {ms:.0} ms at unix {:.0}; open: {}{}", util::now_ms() / 1e3, open_views(panes), if self.slow == SLOW_LINES { " (no more lines until the next `frames:` line)" } else { "" }); }
        }
        self.all_frames += 1;
        if std::mem::replace(&mut self.last, std::time::Instant::now()).elapsed() < std::time::Duration::from_millis(40) { self.quick += 1; }
        for c in ctx.repaint_causes() { *self.causes.entry((c.file.rsplit(['/', '\\']).next().unwrap_or(c.file), c.line)).or_default() += 1; }
        let secs = self.since.elapsed().as_secs_f64();
        if secs >= self.period {
            let cpu = thread_cpu();
            let mut top: Vec<_> = std::mem::take(&mut self.causes).into_iter().collect();
            top.sort_by(|a, b| b.1.cmp(&a.1));
            let top: Vec<String> = top.iter().take(10).map(|((f, l), n)| format!("{f}:{l} x{n}")).collect();
            let pokes = POKES.load(Ordering::Relaxed);
            // Backend pokes per call site (`Backend::wake`), and the ones the old rules made that are now left out (`skip_wake`).
            let (wakes, skips) = (backend::WAKES.lock().unwrap().clone(), backend::SKIPS.lock().unwrap().clone());
            let skipped: u64 = skips.iter().map(|(k, n)| n - self.skips0.get(k).copied().unwrap_or(0)).sum();
            eprintln!("frames: {:.2} fps ({} within 40 ms of the last), backend pokes {} ({}), left out {} ({}), ui thread {:.2}% of a core ({:.2} ms a frame), longest frame {:.1} ms (open: {}), {} over {SLOW_MS:.0} ms; causes: {}", self.frames as f64 / secs, self.quick, pokes - self.pokes0, site_counts(&wakes, &self.wakes0), skipped, site_counts(&skips, &self.skips0), (cpu - self.cpu0) / tsc_hz() / secs * 100.0, (cpu - self.cpu0) / tsc_hz() * 1e3 / self.frames.max(1) as f64, self.longest.0, self.longest.1, self.slow, top.join(", "));
            (self.longest, self.slow) = ((0.0, String::new()), 0);
            (self.since, self.frames, self.quick, self.pokes0, self.wakes0, self.skips0, self.cpu0) = (std::time::Instant::now(), 0, 0, pokes, wakes, skips, cpu);
        }
    }
    /// The window is hidden: start the count again when it shows (hidden time has no frames and would only dilute the rate).
    fn restart(&mut self) { if self.frames > 0 || self.since.elapsed().as_secs() > 1 { *self = Self { all_frames: self.all_frames, all_since: self.all_since, all_cpu0: self.all_cpu0, ..Self::new(self.period) }; } }
    fn total(&self) { look::SHOT_CALM.store(false, Ordering::Relaxed); let secs = self.all_since.elapsed().as_secs_f64(); eprintln!("frames total: {} frames in {:.0}s = {:.2} fps, ui thread {:.2}% of a core ({:.2} ms a frame)", self.all_frames, secs, self.all_frames as f64 / secs, (thread_cpu() - self.all_cpu0) / tsc_hz() / secs * 100.0, (thread_cpu() - self.all_cpu0) / tsc_hz() * 1e3 / self.all_frames.max(1) as f64); }
}

/// What a `--shot` copy waits for right now, in the order it gets there. `ShotWatch` names it when the copy is stuck.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum ShotStep { Window, Start, Frame, Popup, Snapshot, Views, Drag, Picture, Close }

/// Ends a `--shot` copy that gets nowhere, from its own thread: `Shot::tick` can't, it runs in `App::ui`, which a blocked window thread
/// or a minimized window never reaches. Only atomics, so it can't get stuck on the lock the window thread hangs on.
struct ShotWatch { t0: std::sync::OnceLock<std::time::Instant>, step: AtomicUsize, far: AtomicUsize, moved: AtomicU64, logic: AtomicU64, ui: AtomicU64, inside: AtomicUsize }
static SHOT_WATCH: ShotWatch = ShotWatch { t0: std::sync::OnceLock::new(), step: AtomicUsize::new(ShotStep::Window as usize), far: AtomicUsize::new(0), moved: AtomicU64::new(0), logic: AtomicU64::new(0), ui: AtomicU64::new(0), inside: AtomicUsize::new(0) };
/// Seconds without getting a step further. The longest honest wait is the ~20 s `Shot::tick` gives the first snapshot.
const SHOT_WAIT: u64 = 30;

impl ShotWatch {
    fn now(&self) -> u64 { self.t0.get().map_or(0, |t| t.elapsed().as_millis() as u64) }
    /// It waits for `s` now. Only a step it had not reached before counts as getting further: one that goes back and forth must still end.
    fn at(&self, s: ShotStep) { self.step.store(s as usize, Ordering::Relaxed); if self.far.fetch_max(s as usize, Ordering::Relaxed) < s as usize { self.alive(); } }
    /// A wait that is meant to be long moved on (a `--frames` picture, a `--drag` frame).
    fn alive(&self) { self.moved.store(self.now(), Ordering::Relaxed); }
    /// The next `secs` are quiet on purpose: the hold paints only what the UI asks for, maybe nothing until its end.
    fn alive_for(&self, secs: f32) { self.moved.store(self.now() + (secs.max(0.0) * 1000.0) as u64, Ordering::Relaxed); }
    /// The window thread is in `App::logic` (1), `App::ui` (2) or eframe (0). The times tell a blocked thread from a window that isn't drawn.
    fn inside(&self, w: usize) { self.inside.store(w, Ordering::Relaxed); if w > 0 { (if w == 1 { &self.logic } else { &self.ui }).store(self.now(), Ordering::Relaxed); } }
    /// `CATZ_SHOT_WAIT=<secs>`: another limit than `SHOT_WAIT`.
    fn start(&'static self) {
        let _ = self.t0.set(std::time::Instant::now());
        let max = std::env::var("CATZ_SHOT_WAIT").ok().and_then(|v| v.parse().ok()).filter(|s| *s > 0).unwrap_or(SHOT_WAIT) * 1000;
        let cpu0 = pc_times();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let (now, get) = (self.now(), |a: &AtomicU64| a.load(Ordering::Relaxed));
            let still = now.saturating_sub(get(&self.moved));
            if still < max { continue; }
            let cpu = pc_times();
            let busy = 100 - (cpu.0 - cpu0.0) * 100 / (cpu.1 - cpu0.1).max(1);
            eprintln!("{} (PC {busy}% busy)", shot_stuck(self.step.load(Ordering::Relaxed), now, still, now.saturating_sub(get(&self.logic)), now.saturating_sub(get(&self.ui)), self.inside.load(Ordering::Relaxed)));
            // Not `exit`: its clean-up can wait for the very thread that hangs.
            #[cfg(windows)] unsafe { use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess}; TerminateProcess(GetCurrentProcess(), 3); }
            std::process::exit(3);
        });
    }
}

/// (idle, all) CPU time of the whole PC so far. A copy on a PC full of builds can wait 30 s for its window alone.
fn pc_times() -> (u64, u64) {
    #[cfg(windows)] unsafe {
        use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
        let mut t: [FILETIME; 3] = std::mem::zeroed(); // idle, kernel (idle included), user
        let [i, k, u] = &mut t;
        GetSystemTimes(i, k, u);
        let n = |f: &FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        return (n(&t[0]), n(&t[1]) + n(&t[2]));
    }
    #[cfg(not(windows))] { (0, 0) }
}

/// The one line a stuck `--shot` copy ends with (times in ms: since the start, without a step, since the last `logic` and `ui`).
fn shot_stuck(step: usize, now: u64, still: u64, logic: u64, ui: u64, inside: usize) -> String {
    let what = ["the window and its graphics to open", "the app behind the window to start", "the first drawn frame", "the popup's picture", "the first list of chats", "the opened views to settle", "the --drag gestures", "the window to hand over the picture"];
    let s = |ms: u64| ms / 1000;
    let Some(what) = what.get(step) else { return format!("shot: the copy did not close by itself in {} s, ended it", s(still)) };
    let why = if step < ShotStep::Frame as usize { String::new() }
        else if logic > 5000 { format!("; the window thread is stuck for {} s in {}", s(logic.min(ui)), ["eframe or the graphics driver", "App::logic", "App::ui"][inside.min(2)]) }
        else if ui > 5000 { format!("; the window was not drawn for {} s (minimized or hidden)", s(ui)) }
        else { String::new() };
    format!("shot: no picture after {} s: waited {} s for {what}{why}", s(now), s(still))
}

#[cfg(test)]
mod shot_tests {
    use super::*;
    #[test]
    fn a_stuck_shot_says_what_it_waited_for_and_why() {
        let (views, picture) = (ShotStep::Views as usize, ShotStep::Picture as usize);
        assert_eq!(shot_stuck(0, 30_100, 30_100, 30_100, 30_100, 0), "shot: no picture after 30 s: waited 30 s for the window and its graphics to open");
        assert_eq!(shot_stuck(views, 32_000, 30_200, 90, 31_000, 0), "shot: no picture after 32 s: waited 30 s for the opened views to settle; the window was not drawn for 31 s (minimized or hidden)");
        assert_eq!(shot_stuck(views, 32_000, 30_200, 31_050, 31_000, 2), "shot: no picture after 32 s: waited 30 s for the opened views to settle; the window thread is stuck for 31 s in App::ui");
        assert_eq!(shot_stuck(picture, 40_000, 30_000, 90, 90, 0), "shot: no picture after 40 s: waited 30 s for the window to hand over the picture");
        assert_eq!(shot_stuck(ShotStep::Close as usize, 40_000, 30_000, 90, 90, 0), "shot: the copy did not close by itself in 30 s, ended it");
    }
}

/// The window of a `--shot` copy never becomes the foreground one: without this Windows can pick it when the user closes the window in front,
/// and their keys go to a window nobody sees. A subclass, because winit writes the ex-style anew on every flag change (the first show too).
fn never_foreground(hwnd: isize) {
    #[cfg(windows)] unsafe {
        use windows_sys::Win32::{Foundation::{HWND, LPARAM, LRESULT, WPARAM}, UI::Shell::{DefSubclassProc, SetWindowSubclass}};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, STYLESTRUCT, WM_STYLECHANGING, WS_EX_NOACTIVATE};
        unsafe extern "system" fn keep(h: HWND, msg: u32, w: WPARAM, l: LPARAM, _id: usize, _data: usize) -> LRESULT {
            unsafe {
                let r = DefSubclassProc(h, msg, w, l);
                if msg == WM_STYLECHANGING && w as i32 == GWL_EXSTYLE { (*(l as *mut STYLESTRUCT)).styleNew |= WS_EX_NOACTIVATE; }
                r
            }
        }
        if hwnd == 0 { return; }
        if SetWindowSubclass(hwnd as _, Some(keep), 1, 0) == 0 { eprintln!("shot: could not keep the window from being activated"); }
        SetWindowLongW(hwnd as _, GWL_EXSTYLE, GetWindowLongW(hwnd as _, GWL_EXSTYLE) | WS_EX_NOACTIVATE as i32);
    }
    #[cfg(not(windows))] { let _ = hwnd; }
}

/// Is there anything to draw on: a minimized window's inside is 0 wide or high.
fn has_size(hwnd: isize) -> bool {
    #[cfg(windows)] unsafe {
        let mut r = std::mem::zeroed::<windows_sys::Win32::Foundation::RECT>();
        if hwnd != 0 && windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd as _, &mut r) != 0 { return r.right > 0 && r.bottom > 0; }
    }
    let _ = hwnd;
    true
}

impl Shot {
    fn tick(&mut self, ctx: &egui::Context, b: &Arc<Backend>, ui: &mut ui::Ui, ms: f64, hwnd: isize) {
        // CATZ_SHOT_HOLD=<secs>: keep the copy open that much longer before the picture (memory and CPU soak tests). While it holds,
        // the copy stops forcing 10 fps, so it paints only what the UI itself asks for, and logs those frames (`FrameLog`).
        let hold = std::env::var("CATZ_SHOT_HOLD").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let t = self.started.elapsed().as_secs_f32();
        if hold > 0.0 && t <= 4.5 + hold { SHOT_WATCH.alive_for(4.5 + hold - t); }
        if hold > 0.0 && t > 4.5 && t <= 4.5 + hold && (self.view == "overview" || !ui.panes.open().is_empty()) {
            self.frames.get_or_insert_with(|| FrameLog::new(10.0)).frame(ctx, ms, &ui.panes);
            ctx.request_repaint_after(std::time::Duration::from_secs_f32(4.5 + hold - t + 0.05));
        } else {
            if let Some(f) = self.frames.take() { f.total(); }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if self.done.load(Ordering::SeqCst) { SHOT_WATCH.at(ShotStep::Close); ctx.send_viewport_cmd(egui::ViewportCommand::Close); return; }
        let snap = b.snapshot.read().unwrap().clone();
        if t > 1.0 { if let Some([w, h]) = self.resize.take() { ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h))); } }
        // Public mode shows demo chats, so its views open without waiting for the scan of the real ones (10-20 s on a busy PC).
        let public = ui.prefs.public && ui.demo.is_none();
        if !snap.ready && t < 20.0 && !(public && self.view != "overview" && (!self.opened || ui.panes.open().is_empty())) { SHOT_WATCH.at(ShotStep::Snapshot); self.early = self.opened; return; }
        if !self.asked { SHOT_WATCH.at(ShotStep::Views); }
        if snap.ready && std::mem::take(&mut self.early) { self.started = std::time::Instant::now() - std::time::Duration::from_secs(2); return; } // the real meters just came in
        if self.opened && public && ui.panes.open().is_empty() {
            eprintln!("shot: no picture: public mode keeps `--view {}` closed (it would show real projects). Use --demo, or --view home-home-<n>", self.view);
            self.done.store(true, Ordering::SeqCst);
            return;
        }
        if !self.opened && ui.panes.open().is_empty() && self.view != "overview" && t > 0.5 {
            self.opened = true;
            // Two panes: `a+b` opens a, then b (a chat as b opens beside, in the second pane).
            // "first" = the busiest/most recent live session, "second" = the most recent other one; anything else is a session id.
            let first = snap.sessions.iter().filter(|s| s.live).max_by(|a, b| a.last_ts.partial_cmp(&b.last_ts).unwrap()).or(snap.sessions.first()).map(|s| s.session_id.clone());
            let second = snap.sessions.iter().filter(|s| Some(&s.session_id) != first.as_ref()).max_by(|a, b| (a.live, a.last_ts).partial_cmp(&(b.live, b.last_ts)).unwrap()).map(|s| s.session_id.clone());
            let project = snap.projects.first().map(|p| p.path.clone()).unwrap_or_default();
            for (k, v) in self.view.split('+').enumerate() {
                let s = match v {
                    "new" => ui::Sel::New(project.clone()),
                    "board" => ui::Sel::Board(String::new()), // the dev board: the first board with work left
                    "usage" => ui::Sel::Usage,
                    "builds" => ui::Sel::Builds,
                    "git" => ui::Sel::Git(String::new()), // the Git pane: the first repo that needs something
                    "term" => ui::Sel::Term(project.clone()), // the first project's terminals
                    "first" => match &first { Some(id) => ui::Sel::Session(id.clone()), None => continue },
                    "activity" | "commands" | "console" | "plan" => match (&first, ui::panes::tab_parse(v)) { (Some(id), Some(t)) => ui::Sel::Tab(id.clone(), t), _ => continue }, // that tab of the first chat, as a pane
                    "second" => match &second { Some(id) => ui::Sel::Session(id.clone()), None => continue },
                    id => ui::Sel::Session(id.to_string()),
                };
                match s { ui::Sel::Session(id) if k > 0 => ui.open_beside(&id), s => ui.select(s) }
            }
            // `--tab activity|commands|console|plan|terminal`: the first chat pane with that tab clicked.
            if let Some(t) = std::env::args().skip_while(|a| a != "--tab").nth(1).and_then(|t| ui::panes::tab_parse(&t)) { ui.show_chat_tab(t); }
            // `--dock tabs|rows|grid`: the opened views as one tab group / stacked / in a grid (layouts a drag would build).
            let args: Vec<String> = std::env::args().collect();
            match args.iter().position(|a| a == "--dock").and_then(|i| args.get(i + 1)).map(String::as_str) { Some("tabs") => ui.panes.arrange(ui::panes::Arrange::Tabs), Some("rows") => ui.panes.arrange(ui::panes::Arrange::Rows), Some("grid") => ui.panes.arrange(ui::panes::Arrange::Grid), _ => {} }
            self.started = std::time::Instant::now() - std::time::Duration::from_secs(2); // give the feed a moment
            if ui.demo.is_some() && std::env::var_os("SHOT_NO_TOASTS").is_none() { // toasts only live in memory and expire after 4-7 s; the shot is taken ~2.5 s from now. SHOT_NO_TOASTS: none (README pictures)
                b.toast("Session id copied", false);
                b.toast("That session is still open in another window. Reply there or use the claude.ai link.", true);
            }
            return; // `t` above predates the reset: don't take the shot in this same frame
        }
        if drag_script_state().is_some_and(|(_, done)| !done) { SHOT_WATCH.at(ShotStep::Drag); }
        // `--drag`: the gestures start once the views have settled, and the picture waits for them.
        match drag_script_state() {
            Some((false, _)) if t > 3.2 => { if let Some(s) = DRAG_SCRIPT.lock().unwrap().as_mut() { s.armed = true; } ctx.request_repaint(); return; }
            Some((true, false)) => { SHOT_WATCH.alive(); self.started = std::time::Instant::now() - std::time::Duration::from_millis(3900); ctx.request_repaint(); return; }
            Some((false, _)) => return,
            _ => {}
        }
        // Minimized since this frame began (`App::keep_shot_drawn` undoes it): egui panics on a picture 0 wide, and one 0 high is an empty file.
        if t > 4.5 + hold && !has_size(hwnd) { return; }
        if t > 4.5 + hold && let Some(s) = SEQ.lock().unwrap().as_mut() {
            // `--frames`: the clock stops at t0 and steps only after each picture is written; a frame is taken only once it was drawn at its step's time.
            SHOT_WATCH.at(ShotStep::Picture);
            let now = ctx.input(|i| i.time);
            let Some(t0) = s.t0 else { s.t0 = Some(now); ctx.request_repaint(); return };
            if !s.busy && s.i < s.n && now == t0 + s.i as f64 * s.ms / 1000.0 {
                s.busy = true;
                SHOT_WATCH.alive();
                let (path, done, ctx2, last) = (format!("{}-{:03}.png", self.path.trim_end_matches(".png"), s.i), self.done.clone(), ctx.clone(), s.i + 1 == s.n);
                ctx.request_screenshot(move |img| {
                    if let Err(e) = util::write_png(&path, img.width() as u32, img.height() as u32, &img.pixels) { eprintln!("shot: {e}"); }
                    if let Some(s) = SEQ.lock().unwrap().as_mut() { s.i += 1; s.busy = false; }
                    if last { done.store(true, Ordering::SeqCst); }
                    ctx2.request_repaint();
                });
            }
            ctx.request_repaint();
            return;
        }
        if t > 4.5 + hold && !self.asked {
            self.asked = true;
            SHOT_WATCH.at(ShotStep::Picture);
            let (path, done, ctx2) = (self.path.clone(), self.done.clone(), ctx.clone());
            ctx.request_screenshot(move |img| {
                if let Err(e) = util::write_png(&path, img.width() as u32, img.height() as u32, &img.pixels) { eprintln!("shot: {e}"); }
                done.store(true, Ordering::SeqCst);
                ctx2.request_repaint();
            });
        }
    }
}

impl App {
    /// A `--shot` copy whose window got minimized (Win+D, Win+M: every copy open at that moment) comes back without being activated:
    /// eframe doesn't draw a minimized window, so `App::ui` and `Shot::tick` never ran again and the copy hung with no picture and no word.
    /// Its size and place go back with it: after a few minimizes Windows keeps the minimized 160 x 28 as the normal size of a window parked
    /// at -32000 (its own spot for minimized ones). Not `SetWindowPlacement`: that moves an off-screen window onto the user's screen.
    /// Async: this can run inside the minimize's own message, where a restore ends at 0 x 0.
    fn keep_shot_drawn(&self, ctx: &egui::Context) {
        #[cfg(windows)] unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, SetWindowPos, ShowWindowAsync, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWNOACTIVATE};
            static SIZE: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);
            if self.hwnd == 0 { return; }
            let (h, mut size) = (self.hwnd as _, SIZE.lock().unwrap());
            if IsIconic(h) == 0 && has_size(self.hwnd) {
                let mut r = std::mem::zeroed();
                if GetWindowRect(h, &mut r) != 0 { *size = Some((r.right - r.left, r.bottom - r.top)); }
                return;
            }
            ShowWindowAsync(h, SW_SHOWNOACTIVATE);
            if let Some((w, t)) = *size { SetWindowPos(h, std::ptr::null_mut(), -32000, -32000, w, t, SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS); }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        #[cfg(not(windows))] { let _ = ctx; }
    }

    fn notify(&mut self, ctx: &egui::Context) {
        let notices: Vec<_> = self.b.notices.lock().unwrap().drain(..).collect();
        if notices.is_empty() { return; }
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false)) && self.shown;
        // A chat the Home page covers is open but not on screen: it still chimes.
        let viewing = |id: &str| self.ui.panes.views.iter().enumerate().any(|(i, v)| matches!(v, ui::Sel::Session(s) if s == id) && !self.ui.covered(i));
        let relevant: Vec<_> = notices.iter().filter(|n| !(focused && viewing(&n.session_id))).collect();
        if relevant.is_empty() { return; }
        // Sound only (the user asked for no popup cards or toasts for these, 2026-11-19).
        if self.ui.prefs.sound { popup::chime(if relevant.iter().any(|n| n.level == Level::You) { Level::You } else { Level::Ready }); }
    }

    fn show_popups(&mut self, ctx: &egui::Context) {
        if self.popups.is_empty() { return; }
        if let Some(popup::Action::Open(id)) = self.popups.show(ctx) {
            self.ui.select(ui::Sel::Session(id));
            show_window(ctx);
        }
    }

    fn update_tray(&mut self) {
        let ready = UPDATE_READY.load(Ordering::SeqCst);
        if ready != self.update_shown {
            self.update_shown = ready;
            if let Some(r) = &self.restart_item { r.get().set_text(if ready { "Restart to update (new build ready)" } else { RESTART_LABEL }); }
        }
        if let Some(c) = &self.phone_check { let on = phone::running(); if c.get().is_checked() != on { c.get().set_checked(on); } }
        if let Some(c) = &self.startup_check { let on = AUTOSTART_ON.load(Ordering::SeqCst); if c.get().is_checked() != on { c.get().set_checked(on); } }
        let st = self.ui.attention;
        if st == self.tray_state { return; }
        self.tray_state = st;
        let (you, busy) = st;
        let tip = if you + busy == 0 { "Catz Code".to_string() } else { format!("Catz Code: {you} need you, {busy} working") };
        let Some(tray) = &self.tray else { return };
        let _ = tray.set_tooltip(Some(tip));
        let badge = if you > 0 { Some([0xf5, 0xb9, 0x42]) } else if busy > 0 { Some([0x5a, 0xa9, 0xff]) } else { None };
        let _ = tray.set_icon(Some(tray_icon_img(badge)));
    }
}

fn window_file() -> std::path::PathBuf { util::data_dir().join("window.json") }

/// Remember the window's size, position and maximized state (restored at the next start). Not for --shot copies.
fn save_window_state(ctx: &egui::Context) {
    use std::sync::Mutex;
    static LAST: Mutex<Option<(String, std::time::Instant)>> = Mutex::new(None);
    if backend::PASSIVE.load(Ordering::Relaxed) { return; }
    let (inner, outer, max, min) = ctx.input(|i| { let v = i.viewport(); (v.inner_rect, v.outer_rect, v.maximized.unwrap_or(false), v.minimized.unwrap_or(false)) });
    if min { return; }
    let (Some(inner), Some(outer)) = (inner, outer) else { return };
    let mut last = LAST.lock().unwrap();
    // While maximized keep the previous normal size/position, only flip the flag.
    let prev = last.as_ref().map(|l| l.0.clone()).or_else(|| std::fs::read_to_string(window_file()).ok());
    let prev: Option<serde_json::Value> = prev.and_then(|s| serde_json::from_str(&s).ok());
    let (w, h, x, y) = if max {
        match &prev { Some(p) => (p["w"].as_f64().unwrap_or(1280.0), p["h"].as_f64().unwrap_or(820.0), p["x"].as_f64(), p["y"].as_f64()), None => (1280.0, 820.0, None, None) }
    } else { // egui points shrink with the UI zoom; the window is created in native points, so scale back
        let z = ctx.zoom_factor() as f64;
        (inner.width() as f64 * z, inner.height() as f64 * z, Some(outer.min.x as f64 * z), Some(outer.min.y as f64 * z))
    };
    let s = serde_json::json!({ "w": w, "h": h, "x": x, "y": y, "max": max }).to_string();
    if last.as_ref().is_some_and(|l| l.0 == s) { return; }
    if last.as_ref().is_some_and(|l| l.1.elapsed() < std::time::Duration::from_millis(500)) { ctx.request_repaint_after(std::time::Duration::from_millis(600)); return; } // else the final resize could go unsaved
    backend::write_later(window_file(), serde_json::from_str(&s).unwrap());
    *last = Some((s, std::time::Instant::now()));
}

/// Remember the UI scale (Ctrl +/- / Ctrl wheel zoom): applied on the first frame, saved whenever it changes. Not for --shot copies.
fn sync_zoom(ctx: &egui::Context) {
    use std::sync::Mutex;
    static LAST: Mutex<Option<f32>> = Mutex::new(None);
    if backend::PASSIVE.load(Ordering::Relaxed) { return; }
    let file = util::data_dir().join("zoom.json");
    let mut last = LAST.lock().unwrap();
    let Some(prev) = *last else {
        let saved = util::read_json(&file).and_then(|v| v["zoom"].as_f64()).map(|z| z as f32).filter(|z| (0.5..=3.0).contains(z));
        if let Some(z) = saved { ctx.set_zoom_factor(z); }
        *last = Some(saved.unwrap_or_else(|| ctx.zoom_factor()));
        return;
    };
    let now = ctx.zoom_factor();
    if (now - prev).abs() > 1e-4 { backend::write_later(file, serde_json::json!({ "zoom": now })); *last = Some(now); }
}

/// Saved (size, position, maximized), if sane.
fn load_window_state() -> Option<([f32; 2], Option<[f32; 2]>, bool)> {
    let v = util::read_json(&window_file())?;
    let (w, h) = (v["w"].as_f64()? as f32, v["h"].as_f64()? as f32);
    if !(760.0..=10000.0).contains(&w) || !(480.0..=10000.0).contains(&h) { return None; }
    let pos = match (v["x"].as_f64(), v["y"].as_f64()) { (Some(x), Some(y)) if x > -5000.0 && y > -5000.0 && x < 10000.0 && y < 10000.0 => Some([x as f32, y as f32]), _ => None };
    Some(([w, h], pos, v["max"].as_bool().unwrap_or(false)))
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        self.frame_t0 = std::time::Instant::now();
        if self.shot.is_some() { SHOT_WATCH.inside(1); if SHOT_WATCH.step.load(Ordering::Relaxed) < ShotStep::Frame as usize { SHOT_WATCH.at(ShotStep::Frame); } self.keep_shot_drawn(ctx); }
        // Close button hides to the tray; chats keep running. Quit from the tray menu.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.shown = false;
            self.just_hid = true;
        }
        if self.start_hidden { // eframe shows the window on its first frame regardless; hide it right away
            self.start_hidden = false;
            self.shown = false;
            self.just_hid = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        fix_keyboard_focus(self.hwnd, self.shown);
        save_window_state(ctx);
        sync_zoom(ctx);
        let visible = ctx.input(|i| i.viewport().minimized != Some(true) && !i.viewport().close_requested()) && self.shown;
        if !visible { if let Some(f) = &mut self.frame_log { f.restart(); } }
        self.b.visible.store(visible || !self.ui.panes.floats().is_empty(), Ordering::Relaxed); // a popped-out pane keeps the backend at its visible pace
        self.notify(ctx);
        self.show_popups(ctx);
        // ui() doesn't run while hidden, so anything the tray or backend hand-offs need happens here.
        self.ui.poll();
        self.ui.floats(ctx); // popped-out panes: their own windows, also while the main window is hidden
        self.update_tray();
        // Header "Restart" button: the same path as the tray's Restart (hosts keep running). Not in a --shot copy.
        if RESTART_CLICKED.swap(false, Ordering::SeqCst) && self.tray.is_some() {
            RESTART.store(true, Ordering::SeqCst);
            self.quit.store(true, Ordering::SeqCst);
            self.b.shutdown(false);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.shot.is_some() { SHOT_WATCH.inside(0); }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _f: &mut eframe::Frame) {
        // ui() only runs while the window is shown (except the frame in which we just hid it).
        if std::mem::take(&mut self.just_hid) { } else { self.shown = true; }
        if self.shot.is_some() { SHOT_WATCH.inside(2); }
        self.ui.draw(ui);
        self.ui.output_tab(&mut self.output_tab, buildq::take_output());
        let ms = self.frame_t0.elapsed().as_secs_f64() * 1e3;
        if let Some(f) = &mut self.frame_log { f.frame(ui.ctx(), ms, &self.ui.panes); }
        if let Some((_, _, done)) = &self.popups.shot { // --view popup: the popup window takes the picture
            let done = done.load(Ordering::SeqCst);
            SHOT_WATCH.at(if done { ShotStep::Close } else { ShotStep::Popup });
            if done { ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close); }
        } else if let Some(shot) = &mut self.shot { shot.tick(ui.ctx(), &self.b, &mut self.ui, ms, self.hwnd); }
        if self.shot.is_some() { SHOT_WATCH.inside(0); }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // (Also called when the event loop ends on an error, as a lost graphics driver: that is a crash, nobody quit.)
        if self.quit.load(Ordering::SeqCst) && !RESTART.load(Ordering::SeqCst) { autostart::watch_quit(); }
        self.b.shutdown(STOP_CHATS.load(Ordering::SeqCst));
        if !backend::write_later_flush(backend::SETTINGS_WAIT) { eprintln!("quit: a settings file was still being written after {:?}", backend::SETTINGS_WAIT); }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) { autoscroll(ctx, raw); drag_script(raw); seq_clock(raw); }
}

/// Browser-style autoscroll: click the middle button once, move the mouse away from where you clicked and whatever is under the
/// pointer keeps scrolling (farther = faster, both directions); click again, any other button or Esc stops it.
/// Done by feeding wheel events into the input, so every scroll area gets it.
/// `--shot <png> --drag "x1,y1,x2,y2[;x1,y1,x2,y2…]" [--drag-hold]`: pointer gestures fed into the off-screen copy's input (egui
/// events, never OS input), to check the dock's drags in the real UI: each one presses at 1, glides to 2 and releases (1 = 2: a
/// click); the dock writes what it did to stderr (`ui::DOCK_TRACE`), and the picture is taken after the last one. `--drag-hold`:
/// the last one is not released, so the picture shows the drag in flight (ghost + drop outline).
/// `--shot <png> --frames <n>[x<ms>]`: n pictures `<png stem>-000.png`… instead of one, the clock stepped <ms> (default 25) between them.
/// The time is fed in (`seq_clock`), so the steps are exact however long a capture takes: how an animation looks at a given frame rate.
struct Seq { n: usize, ms: f64, i: usize, t0: Option<f64>, busy: bool }
static SEQ: std::sync::Mutex<Option<Seq>> = std::sync::Mutex::new(None);
fn seq_clock(raw: &mut egui::RawInput) {
    if let Some(Seq { t0: Some(t0), i, ms, .. }) = SEQ.lock().unwrap().as_ref() { raw.time = Some(t0 + *i as f64 * ms / 1000.0); }
}

struct DragScript { moves: Vec<[f32; 4]>, hold: bool, armed: bool, frame: usize, done: bool }
static DRAG_SCRIPT: std::sync::Mutex<Option<DragScript>> = std::sync::Mutex::new(None);
/// (armed, done) of the `--drag` script; None = no script.
fn drag_script_state() -> Option<(bool, bool)> { DRAG_SCRIPT.lock().unwrap().as_ref().map(|s| (s.armed, s.done)) }
fn drag_script(raw: &mut egui::RawInput) {
    const GLIDE: usize = 12;
    let mut g = DRAG_SCRIPT.lock().unwrap();
    let Some(s) = g.as_mut().filter(|s| s.armed && !s.done) else { return };
    raw.focused = true; // the copy's window is never active
    let (k, f) = (s.frame / (GLIDE + 6), s.frame % (GLIDE + 6));
    s.frame += 1;
    let Some(m) = s.moves.get(k) else { s.done = true; return };
    let (a, b) = (egui::pos2(m[0], m[1]), egui::pos2(m[2], m[3]));
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    match f {
        0 => raw.events.push(egui::Event::PointerMoved(a)),
        1 => raw.events.push(button(a, true)),
        f if f < GLIDE + 2 => raw.events.push(egui::Event::PointerMoved(a + (b - a) * ((f - 1) as f32 / GLIDE as f32))),
        f if f == GLIDE + 2 => raw.events.push(egui::Event::PointerMoved(b)),
        f if f == GLIDE + 3 => if s.hold && k + 1 == s.moves.len() { s.done = true; } else { raw.events.push(button(b, false)); },
        _ => {}
    }
}

fn autoscroll(ctx: &egui::Context, raw: &mut egui::RawInput) {
    use std::sync::Mutex;
    use std::time::Instant;
    struct St { anchor: Option<egui::Pos2>, pos: egui::Pos2, last: Instant }
    static ST: Mutex<Option<St>> = Mutex::new(None);
    let mut g = ST.lock().unwrap();
    let st = g.get_or_insert(St { anchor: None, pos: egui::Pos2::ZERO, last: Instant::now() });
    let mut stop = false;
    for e in &raw.events {
        match e {
            egui::Event::PointerMoved(p) => st.pos = *p,
            egui::Event::PointerButton { pos, button, pressed: true, .. } => {
                st.pos = *pos;
                if *button == egui::PointerButton::Middle && st.anchor.is_none() { st.anchor = Some(*pos); st.last = Instant::now(); }
                else { stop = true; }
            }
            egui::Event::PointerButton { pos, button: egui::PointerButton::Middle, pressed: false, .. } => {
                // Held and dragged away, then let go: stop (browser behaviour). A plain click-release keeps the toggle mode.
                if let Some(a) = st.anchor { if (*pos - a).length() > 14.0 { stop = true; } }
            }
            egui::Event::Key { key: egui::Key::Escape, pressed: true, .. } => stop = true,
            _ => {}
        }
    }
    if stop { st.anchor = None; }
    let Some(a) = st.anchor else { return };
    let now = Instant::now();
    let dt = now.duration_since(st.last).as_secs_f32().min(0.1);
    st.last = now;
    let axis = |d: f32| { let m = (d.abs() - 14.0).max(0.0); d.signum() * (m * 9.0).min(5000.0) };
    let v = egui::vec2(axis(st.pos.x - a.x), axis(st.pos.y - a.y));
    if v != egui::Vec2::ZERO {
        raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: -v * dt, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: egui::Modifiers::NONE });
    }
    ctx.set_cursor_icon(egui::CursorIcon::AllScroll);
    ctx.request_repaint();
}

/// Headless end-to-end check of the engine: state snapshot, then a real chat with a permission prompt.
fn selftest() {
    use std::time::{Duration, Instant};
    let b = Backend::new(Arc::new(|| {}));
    let t0 = Instant::now();
    while !b.snapshot.read().unwrap().ready && t0.elapsed() < Duration::from_secs(30) { std::thread::sleep(Duration::from_millis(100)); }
    let s = b.snapshot.read().unwrap().clone();
    println!("state ready in {:?}: {} sessions, {} live, {} projects", t0.elapsed(), s.sessions.len(), s.sessions.iter().filter(|x| x.live).count(), s.projects.len());
    println!("limits: 5h={:?} 7d={:?} fable={:?}", s.limits.five_hour.as_ref().map(|l| l.pct), s.limits.seven_day.as_ref().map(|l| l.pct), s.limits.fable.as_ref().map(|l| l.pct));
    for x in s.sessions.iter().take(6) { println!("  [{:?}] {} · {} · {}", x.level, x.name, x.kind, x.label); }

    let dir = std::env::temp_dir().join("claude-dash-selftest");
    let _ = std::fs::create_dir_all(&dir);
    // --selftest image: send a solid red picture instead and check Claude can see it.
    let image_test = std::env::args().any(|a| a == "image");
    if image_test {
        let img = attach::from_bytes(&attach::test_png([220, 20, 20]), "red.png").expect("encode test image");
        println!("test image: {} {} bytes of base64", img.media_type, img.b64.len());
        b.chat_send(None, "What colour is this image? Reply with just the colour name.", vec![img], Some(&dir.to_string_lossy()), Some("default".into()), Some("haiku".into()), vec![], "selftest");
    } else {
        b.chat_send(None, "Use the Write tool to create a file named perm-test.txt in the current folder containing the word hi. Then reply with just the word done.", vec![], Some(&dir.to_string_lossy()), Some("default".into()), Some("haiku".into()), vec![], "selftest");
    }
    // chat_send is non-blocking: the new id arrives through take_select, a failure through take_failed_sends.
    let t_send = Instant::now();
    let id = loop {
        if let Some(id) = b.take_select() { break id; }
        if !b.take_failed_sends().is_empty() {
            let errs: Vec<String> = b.toasts.lock().unwrap().drain(..).map(|t| t.text).collect();
            println!("chat_send failed: {}", errs.join("; ")); return;
        }
        if t_send.elapsed() > Duration::from_secs(60) { println!("chat_send: no session id after 60s"); return; }
        std::thread::sleep(Duration::from_millis(100));
    };
    println!("chat started: {id}");
    b.select(vec![id.clone()]);
    let t1 = Instant::now();
    let mut answered = false;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let Some(c) = b.chats.get(&id) else { println!("chat vanished"); break };
        let (busy, alive, pending, err, draft) = { let g = c.lock().unwrap(); (g.busy, g.alive, g.pending.clone(), g.error.clone(), g.draft.len()) };
        if let Some(p) = pending.first() { if !answered { println!("permission prompt after {:?}: {} ({})", t1.elapsed(), p.summary, p.tool); b.chat_answer(&id, &p.request_id, true, false, None); answered = true; } }
        if !busy && t1.elapsed() > Duration::from_secs(2) { println!("turn finished after {:?} (alive={alive}, err={err:?}, draft={draft})", t1.elapsed()); break; }
        if t1.elapsed() > Duration::from_secs(120) { println!("timed out (busy={busy}, err={err:?})"); break; }
    }
    std::thread::sleep(Duration::from_millis(800));
    let f = b.feed_for(&id);
    println!("feed for open chat ({} items, model {:?}):", f.feed.len(), f.model);
    for m in &f.feed { println!("  {:?}: {}{}", m.kind, util::clip(&m.text, 100), if m.done { " ✓" } else { "" }); }
    b.chat_close(&id);
    b.shutdown(true);
}

/// `--send --from <chat id> --to <chat id> <text>`: drop a message for a linked chat into `links-inbox/` (the running dashboard
/// validates and delivers it once the target's turn has ended). Run by a chat via Bash; never opens a window. None = not this flag.
fn send_from_args(args: &[String]) -> Option<i32> {
    if !args.iter().any(|a| a == "--send") { return None; }
    #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
    let val = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
    let (from, to) = (val("--from"), val("--to"));
    // The text is the last argument that isn't a flag or a flag's value.
    let text = args.iter().enumerate().skip(1).filter(|(i, a)| !a.starts_with("--") && !matches!(args[i - 1].as_str(), "--from" | "--to")).map(|(_, a)| a.clone()).last().unwrap_or_default();
    if from.is_empty() || to.is_empty() || text.trim().is_empty() { eprintln!("usage: catz-code --send --from <your chat id> --to <peer chat id> \"<text>\""); return Some(2); }
    let data = util::data_dir();
    // Early answer for the common refusals; the dashboard checks again when it picks the message up.
    let links = links::Links::load(&data.join("links.json"));
    match links.find(&from, &to) {
        None => { eprintln!("not sent: {}", links::Reject::NoLink.why()); return Some(3); }
        Some(l) if l.budget == 0 => { eprintln!("not sent: {}", links::Reject::OutOfBudget.why()); return Some(3); }
        _ => {}
    }
    if text.chars().count() > links::MAX_TEXT { eprintln!("not sent: {}", links::Reject::TooLong.why()); return Some(3); }
    match links::write_inbox_file(&links::inbox_dir(&data), &from, &to, &text, util::now_ms()) {
        Ok(_) => { println!("queued: the dashboard delivers it when the other chat's turn has ended"); Some(0) }
        Err(e) => { eprintln!("not sent: {e}"); Some(1) }
    }
}

/// `--areas-import <file>`: hand an areas seed file (`projects: { path: [area names] }`) to the running dashboard through `areas-inbox/`;
/// it adds the missing areas only. Never opens a window and never writes `topics.json`. None = not this flag.
fn areas_import_from_args(args: &[String]) -> Option<i32> {
    let i = args.iter().position(|a| a == "--areas-import")?;
    #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
    let Some(file) = args.get(i + 1) else { eprintln!("usage: catz-code --areas-import <seed file>"); return Some(2); };
    let text = match std::fs::read_to_string(file) { Ok(t) => t, Err(e) => { eprintln!("not imported: can't read {file}: {e}"); return Some(1); } };
    let seed = match topics::parse_seed(&text) { Ok(s) => s, Err(e) => { eprintln!("not imported: {e}"); return Some(2); } };
    match topics::write_inbox(&topics::inbox_dir(&util::data_dir()), &text, util::now_ms()) {
        Ok(_) => { println!("queued {} project(s): the running dashboard adds the missing areas within a second (result in areas-last-import.txt in its data folder)", seed.projects.len()); Some(0) }
        Err(e) => { eprintln!("not imported: {e}"); Some(1) }
    }
}

/// The window build has no console, so a panic or "memory allocation of N bytes failed" (both abort) said nothing.
/// Point stderr at `crash.log` in the data folder (rolled to `crash.log.old` past 1 MB) so the next crash says where.
fn log_stderr_to_file() {
    use std::os::windows::io::IntoRawHandle;
    let p = util::data_dir().join("crash.log");
    if std::fs::metadata(&p).map(|m| m.len() > 1 << 20).unwrap_or(false) { let _ = std::fs::rename(&p, p.with_extension("log.old")); }
    let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) else { return };
    unsafe { windows_sys::Win32::System::Console::SetStdHandle(windows_sys::Win32::System::Console::STD_ERROR_HANDLE, f.into_raw_handle() as _); }
    let secs = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    eprintln!("--- started pid {} at unix {}", std::process::id(), secs());
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| { eprintln!("--- panic at unix {}", secs()); default(info); }));
}

/// Whether this process runs in a job that ends it when the job's owner goes away (a chat host's or a terminal's shell job).
fn in_kill_job() -> bool {
    use windows_sys::Win32::System::JobObjects::*;
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    // A null job handle = the job this process is in (fails when it is in none).
    let ok = unsafe { QueryInformationJobObject(std::ptr::null_mut(), JobObjectExtendedLimitInformation, &mut info as *mut _ as *mut _, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32, std::ptr::null_mut()) };
    ok != 0 && info.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0
}

/// A dashboard started from a chat's shell (a chat restarting it) sits in that chat host's kill-on-close job, and so does every tray
/// restart after it (the new copy inherits the job): deleting or closing that chat then killed the app. Start again outside the job.
/// The same for the job all chats share (`chathost::SHARED_JOB`): inside it the app would be memory-capped and below normal priority.
/// None = not in such a job; Some(true) = a copy outside it was started, exit now; Some(false) = the job doesn't allow leaving it.
fn leave_kill_job(args: &[String]) -> Option<bool> {
    const LEFT: &str = "CATZ_LEFT_JOB";
    if std::env::var_os(LEFT).is_some() { unsafe { std::env::remove_var(LEFT); } return None; } // the copy started below: chats it starts must not see it
    if !in_kill_job() && !chathost::in_shared_job() { return None; }
    let exe = std::env::current_exe().ok()?;
    use std::os::windows::process::CommandExt;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    // NORMAL_PRIORITY_CLASS: a child of a below-normal process (a chat) would inherit below normal, even outside the job.
    const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;
    Some(std::process::Command::new(exe).args(&args[1..]).env(LEFT, "1").creation_flags(CREATE_BREAKAWAY_FROM_JOB | NORMAL_PRIORITY_CLASS).spawn().is_ok())
}

fn main() -> eframe::Result {
    // First of all, so everything started from here on has it. Not in a terminal: what the user starts there may say that a DLL is missing.
    #[cfg(windows)] util::error_boxes(std::env::args().any(|a| a == "--term-host"));
    update::probe(&std::env::args().collect::<Vec<_>>()); // only with --update-probe (the update selftest's fake builds)
    if let Some(code) = autostart::watch_from_args(&std::env::args().collect::<Vec<_>>()) { std::process::exit(code); } // --watch: waits for the app to end, starts it again after a crash; no window, tray or mutex
    if let Some(code) = areas_import_from_args(&std::env::args().collect::<Vec<_>>()) { std::process::exit(code); } // --areas-import: no window, tray or mutex
    if let Some(code) = send_from_args(&std::env::args().collect::<Vec<_>>()) { std::process::exit(code); } // --send: a chat messages its linked peer; no window, tray or mutex
    if let Some(code) = chathost::run_from_args(&std::env::args().collect::<Vec<_>>()) { std::process::exit(code); } // --chat-host: no window, tray or mutex
    if let Some(code) = chathost::selftest_host_from_args(&std::env::args().collect::<Vec<_>>()) { std::process::exit(code); } // the host process of --host-selftest
    if let Some(code) = chathost::limits_from_args(&std::env::args().collect::<Vec<_>>()) { std::process::exit(code); } // --limits-probe, --limits-selftest-host, --limits-run
    if std::env::args().any(|a| a == "--limits-selftest") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        std::process::exit(if chathost::limits_selftest() { 0 } else { 1 });
    }
    if let Some(code) = term::run_from_args(&std::env::args().collect::<Vec<_>>()) { std::process::exit(code); } // --term-selftest, --term-host: no window, tray or mutex
    if let Some(code) = termmcp::run_from_args(&std::env::args().collect::<Vec<_>>()) { std::process::exit(code); } // --term-mcp (stdio MCP server), --termmcp-selftest: no window, tray or mutex
    if std::env::args().any(|a| a == "--host-selftest") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        std::process::exit(if chathost::selftest() { 0 } else { 1 });
    }
    if std::env::args().any(|a| a == "--update-selftest") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        std::process::exit(if update::selftest() { 0 } else { 1 });
    }
    if std::env::args().any(|a| a == "--board-selftest") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        std::process::exit(if board::selftest() { 0 } else { 1 });
    }
    if std::env::args().any(|a| a == "--selftest") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        selftest();
        return Ok(());
    }
    if std::env::args().any(|a| a == "--autostart-selftest") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        autostart::selftest();
        return Ok(());
    }
    if std::env::args().any(|a| a == "--phone-selftest") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        backend::PASSIVE.store(true, Ordering::SeqCst); // no title calls, no token spending
        let ok = phone::selftest(Backend::new(Arc::new(|| {})));
        std::process::exit(if ok { 0 } else { 1 });
    }
    if std::env::args().any(|a| a == "--bench") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        backend::PASSIVE.store(true, Ordering::SeqCst); // a second copy: no writes, no title calls
        let b = Backend::new(Arc::new(|| {}));
        std::thread::sleep(std::time::Duration::from_secs(4));
        b.bench();
        return Ok(());
    }
    let args: Vec<String> = std::env::args().collect();
    // --job-probe <file>: no window; runs the start's job check (`leave_kill_job`) and appends "<pid> in_kill_job=… left=… in_job=… prio=…" to <file>.
    if let Some(f) = args.iter().position(|a| a == "--job-probe").and_then(|i| args.get(i + 1)) {
        let left = leave_kill_job(&args);
        if let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(f) { use std::io::Write; let _ = writeln!(out, "{} in_kill_job={} left={left:?} in_job={} prio={}", std::process::id(), in_kill_job(), chathost::in_any_job(), chathost::priority_name()); }
        std::process::exit(0);
    }
    let shot_path = args.iter().position(|a| a == "--shot").and_then(|i| args.get(i + 1).cloned());
    let mut stuck_in_job = false;
    if let Some(d) = args.iter().position(|a| a == "--drag").and_then(|i| args.get(i + 1)).filter(|_| shot_path.is_some()) {
        let moves: Vec<[f32; 4]> = d.split(';').filter_map(|m| { let n: Vec<f32> = m.split(',').filter_map(|x| x.trim().parse().ok()).collect(); (n.len() == 4).then(|| [n[0], n[1], n[2], n[3]]) }).collect();
        *DRAG_SCRIPT.lock().unwrap() = Some(DragScript { moves, hold: args.iter().any(|a| a == "--drag-hold"), armed: false, frame: 0, done: false });
        ui::DOCK_TRACE.store(true, Ordering::Relaxed);
    }
    if shot_path.is_some() {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        backend::PASSIVE.store(true, Ordering::SeqCst);
        SHOT_WATCH.start();
    } else {
        let job = if args.iter().any(|a| a == "--quit") { None } else { leave_kill_job(&args) };
        if job == Some(true) { return Ok(()); }
        stuck_in_job = job == Some(false);
        update::wait_for_parent(&args); // a tray restart: let the old copy finish quitting first
        if !single_instance() { return Ok(()); }
    }
    // `--quit` with nothing running: there is nothing to quit, so don't start one.
    if std::env::args().any(|a| a == "--quit") { return Ok(()); }
    // Installed exe + a newer release build: swap it in and hand over to it (see update.rs).
    let test_copy = util::test_copy().is_some(); // (never swaps the installed exe or touches the Run key)
    if shot_path.is_none() && !test_copy && update::swap_on_launch(release_instance) { return Ok(()); }
    if shot_path.is_none() && !test_copy { if let Some(exe) = update::installed() { autostart::repair_legacy(&exe); } }
    // The one real dashboard: take back the chats whose hosts kept running while it was gone.
    if shot_path.is_none() { backend::REATTACH.store(true, Ordering::SeqCst); }
    if shot_path.is_none() { log_stderr_to_file(); }
    if test_copy { backend::PASSIVE.store(true, Ordering::SeqCst); } // before the backend starts: it must not touch the real chats and boards
    if shot_path.is_none() { autostart::watch_start(&args); }
    if stuck_in_job { eprintln!("--- started inside a chat's or terminal's job that can't be left: ending that chat or terminal ends this app"); }
    let (rgba, w, h) = cat_icon(64, None);
    // --shot only: --size WxH renders at another window size (e.g. 1920x1080) to check the layout there.
    let dims = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).and_then(|v| v.split_once('x'))
        .and_then(|(a, b)| Some([a.parse::<f32>().ok()?, b.parse::<f32>().ok()?])).filter(|_| shot_path.is_some());
    let size = dims("--size").unwrap_or([1280.0, 820.0]);
    let resize = dims("--resize");
    if let Some(v) = args.iter().position(|a| a == "--frames").and_then(|i| args.get(i + 1)).filter(|_| shot_path.is_some()) {
        let (n, ms) = v.split_once('x').map_or((v.as_str(), "25"), |(n, ms)| (n, ms));
        if let (Ok(n), Some(ms)) = (n.parse::<usize>(), ms.parse::<f64>().ok().filter(|m| m.is_finite() && *m > 0.0)) { *SEQ.lock().unwrap() = Some(Seq { n: n.clamp(1, 400), ms, i: 0, t0: None, busy: false }); }
    }
    let saved = if shot_path.is_some() { None } else { load_window_state() };
    let size = saved.map(|s| s.0).unwrap_or(size);
    let mut vb = if shot_path.is_some() || test_copy { egui::ViewportBuilder::default().with_active(false).with_taskbar(false).with_position([-32000.0, -32000.0]) } else { egui::ViewportBuilder::default() };
    if let Some((_, pos, max)) = saved { if let Some(p) = pos { vb = vb.with_position(p); } if max { vb = vb.with_maximized(true); } }
    let opts = eframe::NativeOptions {
        viewport: vb.with_inner_size(size).with_min_inner_size([760.0, 480.0])
            .with_title("Catz Code").with_app_id("ClaudeDashboard").with_icon(egui::IconData { rgba, width: w, height: h })
            .with_visible(!std::env::args().any(|a| a == "--background")), // --background: start in the tray (e.g. at login)
        ..Default::default()
    };
    let result = eframe::run_native("Catz Code", opts, Box::new(|cc| {
        if shot_path.is_some() { SHOT_WATCH.at(ShotStep::Start); }
        let ctx = cc.egui_ctx.clone();
        setup_style(&ctx);
        if let Some(gl) = &cc.gl { gl_driver_workaround(gl); }
        let hwnd = match cc.window_handle().map(|h| h.as_raw()) { Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(), _ => 0 };
        set_taskbar_icon(hwnd);
        if shot_path.is_some() || test_copy { never_foreground(hwnd); }
        let repaint = { let ctx = ctx.clone(); Arc::new(move || { POKES.fetch_add(1, Ordering::Relaxed); ctx.request_repaint() }) as Arc<dyn Fn() + Send + Sync> };
        let b = Backend::new(repaint);
        let quit = Arc::new(AtomicBool::new(false));

        if let Some(path) = shot_path.clone() {
            let mut ui_state = ui::Ui::new(b.clone());
            // --demo [perm|ask] (only with --shot): fake pending cards, subagents and toasts, drawn by the UI only.
            ui_state.demo = args.iter().position(|a| a == "--demo").map(|i| args.get(i + 1).filter(|v| !v.starts_with("--")).cloned().unwrap_or_else(|| "all".into()));
            if ui_state.demo.as_deref() == Some("home-closed") { ui_state.demo_closed(); }
            if let Some(d @ ("board-stuck" | "board-stuck-git")) = ui_state.demo.as_deref() { b.demo_stuck(d == "board-stuck-git"); }
            // --side-scale <percent> / --side-w <px> (only with --shot): the sidebar's size for the picture (100..180 / 200 and up), whatever ui-prefs say.
            let num = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<f32>().ok());
            ui_state.set_side(num("--side-scale").map(|p| p / 100.0), num("--side-w"));
            // --theme <key> (only with --shot): draw in that colour theme, whatever ui-prefs say.
            if let Some(t) = args.iter().position(|a| a == "--theme").and_then(|i| args.get(i + 1)) { theme::select(theme::index_of(t)); }
            let mut view = args.iter().position(|a| a == "--view").and_then(|i| args.get(i + 1).cloned()).unwrap_or_else(|| "overview".into());
            // --view home|home-<view> still work: every view is the home view now, "home-" is just dropped.
            if view == "home" { view = "overview".into(); } else if let Some(v) = view.strip_prefix("home-") { view = v.to_string(); }
            // --view popup: show sample notification cards and screenshot that window instead.
            let mut popups = popup::Popups::default();
            if view == "popup" {
                popups.push("demo-you".into(), "Fix the leaderboard save bug".into(), "Roblox Project".into(), Level::You);
                popups.push("demo-done".into(), "Restyle the dashboard notifications".into(), "dashboard-native".into(), Level::Ready);
                popups.shot = Some((path.clone(), false, Arc::new(AtomicBool::new(false))));
            }
            let shot = Shot { path, view, started: std::time::Instant::now(), opened: false, early: false, asked: false, done: Arc::new(AtomicBool::new(false)), resize, frames: None };
            return Ok(Box::new(App { ui: ui_state, b, quit: Arc::new(AtomicBool::new(true)), tray: None, tray_state: (usize::MAX, 0), hwnd, shown: false, start_hidden: false, just_hid: false, output_tab: vec![], shot: Some(shot), popups, phone_check: None, startup_check: None, restart_item: None, update_shown: false, frame_log: None, frame_t0: std::time::Instant::now() }));
        }
        let do_quit = { let (ctx, quit, b) = (ctx.clone(), quit.clone(), b.clone());
            Arc::new(move || { if !RESTART.load(Ordering::SeqCst) { autostart::watch_quit(); } quit.store(true, Ordering::SeqCst); b.shutdown(STOP_CHATS.load(Ordering::SeqCst)); ctx.send_viewport_cmd(egui::ViewportCommand::Close); ctx.request_repaint(); }) };
        // A second launch signals one of these events: bring the window back, or quit.
        { let (ctx, do_quit) = (ctx.clone(), do_quit.clone());
          std::thread::spawn(move || unsafe {
            use windows_sys::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects, INFINITE};
            let show = CreateEventW(std::ptr::null(), 0, 0, shared_name(SHOW_EVENT).as_ptr());
            let quit = CreateEventW(std::ptr::null(), 0, 0, shared_name(QUIT_EVENT).as_ptr());
            if show.is_null() || quit.is_null() { return; }
            let hs = [show, quit];
            loop {
                match WaitForMultipleObjects(2, hs.as_ptr(), 0, INFINITE) { 0 => show_window(&ctx), 1 => { do_quit(); return; } _ => return }
            }
          }); }

        // Phone view: lives as long as this process, so it stops when you Quit (not when the window hides to the tray).
        // It can be switched off (tray checkbox or the sidebar's Phone menu); that choice is remembered.
        if !test_copy && phone::enabled_pref() { if let Err(e) = phone::start(b.clone(), std::net::Ipv4Addr::UNSPECIFIED, phone::PORT) { b.toast(e, true); } }
        let menu = Menu::new();
        let show = MenuItem::new("Open Catz Code", true, None);
        let phone_item = MenuItem::new("Phone view (QR code)...", true, None);
        let phone_on = CheckMenuItem::new(format!("Phone server (port {})", phone::PORT), true, phone::running(), None);
        AUTOSTART_ON.store(autostart::is_enabled(), Ordering::SeqCst);
        let startup = CheckMenuItem::new("Start with Windows", true, AUTOSTART_ON.load(Ordering::SeqCst), None);
        let restart = MenuItem::new(RESTART_LABEL, true, None);
        let exit = MenuItem::new("Quit (chats keep running)", true, None);
        let exit_stop = MenuItem::new("Quit and stop all chats", true, None);
        menu.append_items(&[&show, &phone_item, &phone_on, &PredefinedMenuItem::separator(), &startup, &restart, &exit, &exit_stop])?;
        let exit_stop_id = exit_stop.id().clone();
        let (show_id, exit_id, startup_id, phone_id, phone_on_id, restart_id) = (show.id().clone(), exit.id().clone(), startup.id().clone(), phone_item.id().clone(), phone_on.id().clone(), restart.id().clone());
        let restart_item = Arc::new(UiThread(restart));
        // Watch for a newer release build (file metadata: off the UI thread). The tray item's label follows it.
        if update::installed().is_some() {
            let ctx = ctx.clone();
            std::thread::spawn(move || loop {
                let ready = update::newer_build().is_some();
                if UPDATE_READY.swap(ready, Ordering::SeqCst) != ready { ctx.request_repaint(); }
                std::thread::sleep(std::time::Duration::from_secs(5));
            });
        }
        let startup = Arc::new(UiThread(startup));
        let startup_check = startup.clone();
        let phone_on = Arc::new(UiThread(phone_on));
        let tray = TrayIconBuilder::new().with_icon(tray_icon_img(None)).with_tooltip("Catz Code").with_menu(Box::new(menu)).with_menu_on_left_click(false).build()?;
        { let ctx = ctx.clone();
          TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e { show_window(&ctx); }
          })); }
        { let (ctx, do_quit, b, phone_on) = (ctx.clone(), do_quit.clone(), b.clone(), phone_on.clone());
          MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            if e.id == exit_id { do_quit(); }
            else if e.id == exit_stop_id {
                // The dialog blocks, so it runs off the menu thread.
                let do_quit = do_quit.clone();
                std::thread::spawn(move || {
                    let yes = rfd::MessageDialog::new().set_title("Catz Code").set_description("Stop every running chat and quit?").set_buttons(rfd::MessageButtons::YesNo).show() == rfd::MessageDialogResult::Yes;
                    if yes { STOP_CHATS.store(true, Ordering::SeqCst); do_quit(); }
                });
            }
            else if e.id == restart_id { RESTART.store(true, Ordering::SeqCst); do_quit(); }
            else if e.id == show_id { show_window(&ctx); }
            else if e.id == phone_id {
                // The QR page is served by the phone server, so turn it on first if it's off.
                if !phone::running() { if let Err(err) = phone::set_enabled(&b, true) { b.toast(err, true); } }
                phone_on.get().set_checked(phone::running());
                if phone::running() { phone::open_pair_page(phone::PORT); }
            }
            else if e.id == phone_on_id {
                let item = phone_on.get();
                if let Err(err) = phone::set_enabled(&b, item.is_checked()) { b.toast(err, true); }
                item.set_checked(phone::running());
            }
            else if e.id == startup_id {
                // muda has already flipped the check mark; apply that, then show what the registry really says.
                let item = startup.get();
                if let Err(err) = autostart::set_enabled(item.is_checked()) { eprintln!("Start with Windows: {err}"); }
                AUTOSTART_ON.store(autostart::is_enabled(), Ordering::SeqCst);
                item.set_checked(AUTOSTART_ON.load(Ordering::SeqCst));
            }
          })); }

        let mut ui_state = ui::Ui::new(b.clone());
        // --open <session-id>: start with that session open.
        if let Some(i) = args.iter().position(|a| a == "--open") { if let Some(id) = args.get(i + 1) { ui_state.select(ui::Sel::Session(id.clone())); } }
        if args.iter().any(|a| a == "--update-failed") { b.toast("The new build crashed when it started, so the dashboard went back to the previous one.", true); }
        Ok(Box::new(App { ui: ui_state, b, quit, tray: Some(tray), tray_state: (usize::MAX, 0), hwnd, shown: false, start_hidden: std::env::args().any(|a| a == "--background"), just_hid: false, output_tab: vec![], shot: None, popups: popup::Popups::default(), phone_check: Some(phone_on), startup_check: Some(startup_check), restart_item: Some(restart_item), update_shown: false, frame_log: Some(FrameLog::new(if std::env::var_os("CATZ_PROF").is_some() { 10.0 } else { 300.0 })), frame_t0: std::time::Instant::now() }))
    }));
    if RESTART.load(Ordering::SeqCst) { update::relaunch_after_exit(); }
    result
}
