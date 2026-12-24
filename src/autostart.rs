// "Start with Windows": a value under HKCU\Software\Microsoft\Windows\CurrentVersion\Run. And the watcher that starts the app again after a crash.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetExitCodeProcess, OpenEventW, OpenProcess, SetEvent, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SAM_FLAGS, REG_SZ,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "ClaudeDashboard"; // pre-rename name kept, so an existing "Start with Windows" stays one entry

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }

/// An open registry key, closed on drop.
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) { unsafe { RegCloseKey(self.0); } }
}

fn open_run(access: REG_SAM_FLAGS) -> Result<Key, String> {
    let mut h: HKEY = std::ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, access, &mut h) };
    if rc == ERROR_SUCCESS { Ok(Key(h)) } else { Err(format!("RegOpenKeyExW failed ({rc})")) }
}

/// The command line Windows runs at login: the quoted exe path plus `--background`.
pub fn command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    Ok(format!("\"{}\" --background", exe.display()))
}

/// The value's current string data, or None if it's absent (or the key can't be read).
pub fn read_value() -> Option<String> {
    let key = open_run(KEY_QUERY_VALUE).ok()?;
    let name = wide(VALUE_NAME);
    let mut ty = 0u32;
    let mut len = 0u32;
    if unsafe { RegQueryValueExW(key.0, name.as_ptr(), std::ptr::null(), &mut ty, std::ptr::null_mut(), &mut len) } != ERROR_SUCCESS {
        return None;
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
    let mut cb = (buf.len() * 2) as u32;
    if unsafe { RegQueryValueExW(key.0, name.as_ptr(), std::ptr::null(), &mut ty, buf.as_mut_ptr().cast(), &mut cb) } != ERROR_SUCCESS {
        return None;
    }
    buf.truncate(cb as usize / 2);
    while buf.last() == Some(&0) { buf.pop(); }
    Some(String::from_utf16_lossy(&buf))
}

/// Whether the Run key has a "ClaudeDashboard" value.
pub fn is_enabled() -> bool {
    let Ok(key) = open_run(KEY_QUERY_VALUE) else { return false };
    let rc = unsafe { RegQueryValueExW(key.0, wide(VALUE_NAME).as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
    rc == ERROR_SUCCESS
}

/// Write `data` as the value (REG_SZ), or delete the value when None. Deleting an absent value is fine.
fn write_raw(data: Option<&str>) -> Result<(), String> {
    let key = open_run(KEY_SET_VALUE)?;
    let name = wide(VALUE_NAME);
    match data {
        Some(s) => {
            let w = wide(s);
            let rc = unsafe { RegSetValueExW(key.0, name.as_ptr(), 0, REG_SZ, w.as_ptr().cast(), (w.len() * 2) as u32) };
            if rc == ERROR_SUCCESS { Ok(()) } else { Err(format!("RegSetValueExW failed ({rc})")) }
        }
        None => {
            let rc = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
            if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(format!("RegDeleteValueW failed ({rc})")) }
        }
    }
}

/// Turn "Start with Windows" on (write the Run value) or off (delete it).
pub fn set_enabled(on: bool) -> Result<(), String> {
    if crate::util::test_copy().is_some() { return Err("a test copy leaves this setting alone".into()); }
    if on { write_raw(Some(&command()?)) } else { write_raw(None) }
}

/// Exe name before the rename to Catz Code.
const LEGACY_EXE: &str = "Claude Dashboard.exe";

/// The Run value to write instead of `value` when it still starts the pre-rename exe from the same folder as `exe`
/// (an installed `bin/Catz Code.exe`); None when nothing should change.
fn legacy_fix(value: &str, exe: &std::path::Path) -> Option<String> {
    let dir = exe.parent()?;
    if exe.file_name()?.to_string_lossy().eq_ignore_ascii_case(LEGACY_EXE) { return None; }
    let old = format!("\"{}\"", dir.join(LEGACY_EXE).display());
    let rest = value.get(old.len()..).filter(|_| value.get(..old.len()).is_some_and(|p| p.eq_ignore_ascii_case(&old)))?;
    Some(format!("\"{}\"{}", exe.display(), rest))
}

/// On launch of the installed exe: if "Start with Windows" still points at the pre-rename exe next to it, point it here.
pub fn repair_legacy(installed: &std::path::Path) {
    if let Some(v) = read_value().and_then(|v| legacy_fix(&v, installed)) { let _ = write_raw(Some(&v)); }
}

// ---------- back after a crash ----------
// The app starts a second, windowless process of the same exe (`--watch <pid>`) that waits for it to end. Ended by itself (any exit code but 0,
// and no Quit before it; also one ended by Task Manager, on purpose: a killed app must come back): the app is started again into the tray.
// The new copy starts its own watcher, and the old one ends once that is up.

/// The app was started by the watcher; the value is how many crashes in a row that makes.
pub const AFTER_CRASH: &str = "--after-crash";
/// The app is started again this often after crashes in a row, then no more.
const CRASH_TRIES: u32 = 3;
/// A run this long was a good one: a crash after it is the first in a row again.
const GOOD_RUN: Duration = Duration::from_secs(600);
/// From the crash to the new start: an update that takes back a build that crashed on start (`update::swap`) goes first.
const CRASH_WAIT: Duration = Duration::from_secs(10);
/// How much longer the start waits while Windows has little memory left (the likely cause; into a full PC it would only crash again).
const CRASH_MEMORY_WAIT: Duration = Duration::from_secs(30);

/// How many crashes in a row a new start stands for; None = don't start the app again. `before` = the crashes in a row before this run.
fn crash_next(code: u32, quit: bool, ran: Duration, before: u32) -> Option<u32> {
    if quit || code == 0 { return None; }
    let n = if ran >= GOOD_RUN { 1 } else { before.saturating_add(1) };
    (n <= CRASH_TRIES).then_some(n)
}

/// This run of the app was started by the watcher, after a crash.
pub fn after_crash() -> bool { static A: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *A.get_or_init(|| std::env::args().any(|a| a == AFTER_CRASH)) }

fn arg_num(args: &[String], flag: &str) -> Option<u32> { args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()) }
/// Set by the app when the user quits it: a crash on the way out is no reason to start it again.
fn quit_event(pid: u32) -> Vec<u16> { wide(&format!("Local\\CatzCodeQuit.{pid}")) }
static QUIT: AtomicUsize = AtomicUsize::new(0);

/// Held by a watcher for as long as it lives: the app with this pid is looked after.
fn watched_event(pid: u32) -> Vec<u16> { wide(&format!("Local\\CatzCodeWatched.{pid}")) }

/// Have this process watched. `args` = its own command line.
pub fn watch_start(args: &[String]) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::Foundation::{CloseHandle, DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let pid = std::process::id();
    // (Kept open for the life of the process; the watcher has its own handle by the time this one is gone.)
    QUIT.store(unsafe { CreateEventW(std::ptr::null(), 1, 0, quit_event(pid).as_ptr()) } as usize, Ordering::SeqCst);
    let Ok(exe) = std::env::current_exe() else { return };
    // The watcher inherits a handle to this process: opening it by its pid would come too late for a crash in the first moments.
    let mut me: HANDLE = std::ptr::null_mut();
    unsafe { let own = GetCurrentProcess(); DuplicateHandle(own, own, own, &mut me, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 1, 0); }
    let r = Command::new(exe).args(["--watch", &pid.to_string(), &(me as usize).to_string(), AFTER_CRASH, &arg_num(args, AFTER_CRASH).unwrap_or(0).to_string()])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(DETACHED_PROCESS).spawn();
    if !me.is_null() { unsafe { CloseHandle(me); } }
    if let Err(e) = r { eprintln!("crash watcher: could not start it: {e}"); }
}

/// The user quits the app: the watcher lets it go, however it ends.
pub fn watch_quit() { let e = QUIT.load(Ordering::SeqCst); if e != 0 { unsafe { SetEvent(e as _); } } }

/// `--watch <pid> <inherited handle>`: see above. None = not this flag.
pub fn watch_from_args(args: &[String]) -> Option<i32> {
    use std::os::windows::{io::AsRawHandle, process::CommandExt};
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_TIMEOUT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    let mut pid = arg_num(args, "--watch")?;
    let mut before = arg_num(args, AFTER_CRASH).unwrap_or(0);
    let log = |pid: u32, what: &str| {
        use std::io::Write;
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(crate::util::data_dir().join("crash.log")) { let _ = f.write_all(format!("--- pid {pid} {what} (unix {secs})\n").as_bytes()); } // (in one go: two watchers may write at once)
    };
    let taken = |pid: u32| unsafe { let e = OpenEventW(PROCESS_SYNCHRONIZE, 0, watched_event(pid).as_ptr()); if !e.is_null() { windows_sys::Win32::Foundation::CloseHandle(e); } !e.is_null() };
    let given = args.iter().position(|a| a == "--watch").and_then(|i| args.get(i + 2)).and_then(|v| v.parse::<usize>().ok()).map(|h| h as HANDLE);
    let mut app = unsafe {
        CreateEventW(std::ptr::null(), 1, 0, watched_event(pid).as_ptr()); // (kept open: gone with this process)
        let mut code = 0u32;
        let h = given.filter(|h| !h.is_null() && GetExitCodeProcess(*h, &mut code) != 0).unwrap_or_else(|| OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid));
        if h.is_null() { log(pid, "can't be watched: a crash of it won't start it again"); return Some(1); }
        SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0); // not for the copy started below
        h
    };
    // The copy this watcher started itself: watched here until it has a watcher of its own (one that dies before that is a crash like any other).
    let mut child: Option<std::process::Child> = None;
    loop {
        let t0 = Instant::now();
        let mut quit: HANDLE = std::ptr::null_mut();
        let mut code = 0u32;
        loop {
            if quit.is_null() { quit = unsafe { OpenEventW(PROCESS_SYNCHRONIZE, 0, quit_event(pid).as_ptr()) }; }
            if child.is_some() && taken(pid) { return Some(0); }
            match unsafe { WaitForSingleObject(app, if child.is_some() { 500 } else { INFINITE }) } { 0 => break, WAIT_TIMEOUT => {} _ => return Some(1) }
        }
        if unsafe { GetExitCodeProcess(app, &mut code) } == 0 { return Some(1); }
        if child.is_some() && taken(pid) { return Some(0); } // its own watcher was only just up when it died: that one sees to it
        let quit = !quit.is_null() && unsafe { WaitForSingleObject(quit, 0) } == 0;
        let Some(n) = crash_next(code, quit, t0.elapsed(), before) else {
            if code != 0 { log(pid, &format!("ended with code {code:#x}: {}", if quit { "it was quitting, so it stays closed" } else { "it keeps crashing, so it is not started again" })); }
            return Some(0);
        };
        log(pid, &format!("ended with code {code:#x}: starting it again ({n} of {CRASH_TRIES})"));
        std::thread::sleep(CRASH_WAIT);
        if child.is_some() && taken(pid) { return Some(0); } // (the same, up a moment later)
        let t1 = Instant::now();
        while crate::board::LowMem::now(false).is_some() && t1.elapsed() < CRASH_MEMORY_WAIT { std::thread::sleep(Duration::from_secs(1)); }
        let Ok(exe) = std::env::current_exe() else { return Some(1) };
        // (With no memory left even the start can fail.)
        let mut started = None;
        for _ in 0..150 {
            if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 { return Some(0); }
            match std::process::Command::new(&exe).args(["--background", AFTER_CRASH, &n.to_string()]).creation_flags(crate::util::CREATE_NO_WINDOW).spawn() { Ok(c) => { started = Some(c); break } Err(_) => std::thread::sleep(Duration::from_secs(2)) }
        }
        let Some(c) = started else { log(pid, "could not be started again"); return Some(1) };
        (pid, before, app) = (c.id(), n, c.as_raw_handle() as HANDLE);
        child = Some(c);
    }
}

/// `--autostart-selftest`: enable, verify, disable, verify, then put back whatever was there before.
pub fn selftest() -> bool {
    let original = read_value();
    println!("original: {}", match &original { Some(v) => format!("present = {v}"), None => "not present".into() });
    let mut ok = true;
    let mut check = |what: &str, pass: bool| { println!("  [{}] {what}", if pass { "ok" } else { "FAIL" }); ok &= pass; };

    let expected = command().unwrap_or_default();
    let r = set_enabled(true);
    check(&format!("set_enabled(true) -> {r:?}"), r.is_ok());
    check("is_enabled() == true after enable", is_enabled());
    let back = read_value();
    check(&format!("read back {back:?} == {expected:?}"), back.as_deref() == Some(expected.as_str()));

    let r = set_enabled(false);
    check(&format!("set_enabled(false) -> {r:?}"), r.is_ok());
    check("is_enabled() == false after disable", !is_enabled());
    check("read back None after disable", read_value().is_none());

    let r = write_raw(original.as_deref());
    check(&format!("restore original -> {r:?}"), r.is_ok());
    let now = read_value();
    check(&format!("final state {now:?} matches original"), now == original);
    println!("{}", if ok { "autostart selftest PASSED" } else { "autostart selftest FAILED" });
    ok
}

#[cfg(test)]
mod tests {
    use super::{crash_next, legacy_fix, CRASH_TRIES, GOOD_RUN};
    use std::time::Duration;
    use std::path::Path;

    #[test]
    fn a_crash_starts_the_app_again_but_a_quit_or_a_loop_does_not() {
        let short = Duration::from_secs(5);
        assert_eq!(crash_next(0, false, short, 0), None, "it ended as it should (Quit, a restart, an update)");
        assert_eq!(crash_next(0xc000_0409, true, short, 0), None, "it crashed while quitting");
        assert_eq!(crash_next(0xc000_0409, false, GOOD_RUN, 0), Some(1));
        // Crashes in a row: a few starts, then it stays closed.
        let (mut n, mut starts) = (0, 0);
        while let Some(next) = crash_next(1, false, short, n) { n = next; starts += 1; assert!(starts < 99); }
        assert_eq!(starts, CRASH_TRIES);
        assert_eq!(crash_next(1, false, GOOD_RUN, CRASH_TRIES), Some(1), "it ran well for a while in between");
    }

    #[test]
    fn repoints_the_pre_rename_exe() {
        let exe = Path::new(r"D:\app\bin\Catz Code.exe");
        assert_eq!(legacy_fix(r#""D:\app\bin\Claude Dashboard.exe" --background"#, exe).as_deref(), Some(r#""D:\app\bin\Catz Code.exe" --background"#));
        assert_eq!(legacy_fix(r#""d:\APP\bin\claude dashboard.exe" --background"#, exe).as_deref(), Some(r#""D:\app\bin\Catz Code.exe" --background"#));
    }

    #[test]
    fn leaves_everything_else_alone() {
        let exe = Path::new(r"D:\app\bin\Catz Code.exe");
        assert_eq!(legacy_fix(r#""D:\app\bin\Catz Code.exe" --background"#, exe), None);
        assert_eq!(legacy_fix(r#""D:\other\bin\Claude Dashboard.exe" --background"#, exe), None);
        assert_eq!(legacy_fix(r#""D:\app\bin\Claude Dashboard.exe" --background"#, Path::new(r"D:\app\bin\Claude Dashboard.exe")), None);
        assert_eq!(legacy_fix("", exe), None);
    }
}
