//! `--term-selftest` (no tokens, temp folder only): real ConPTY runs of `cmd.exe`, checked through the emulator.
//! `--term-selftest spike [--cmd "<command line>"] [--cols N] [--rows N] [--secs N] [--cwd DIR] [--keys down,enter]` runs a program (default: interactive
//! `claude`, sending it NO prompt) for a few seconds and dumps what the emulator made of it, to judge rendering.
use super::*;
use std::time::{Duration, Instant};

fn noop() -> Arc<dyn Fn() + Send + Sync> { Arc::new(|| {}) }

fn wait_until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        if f() { return true; }
        std::thread::sleep(Duration::from_millis(25));
    }
    f()
}

fn arg_val(args: &[String], name: &str) -> Option<String> { args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned() }

/// The number after `label` on its last occurrence in `text` ("Columns:        90").
fn last_num(text: &str, label: &str) -> Option<u32> {
    let i = text.rfind(label)?;
    text[i + label.len()..].split_whitespace().next()?.parse().ok()
}

// ---- visible top-level windows: a ConPTY child must never open a console window (or a Windows Terminal tab) ----
struct Win { hwnd: isize, pid: u32, class: String }

fn visible_windows() -> Vec<Win> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible};
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &mut pid);
                let mut buf = [0u16; 128];
                let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
                (*(lp as *mut Vec<Win>)).push(Win { hwnd: hwnd as isize, pid, class: String::from_utf16_lossy(&buf[..n]) });
            }
        }
        1
    }
    let mut v: Vec<Win> = Vec::new();
    unsafe { EnumWindows(Some(each), &mut v as *mut Vec<Win> as LPARAM); }
    v
}

/// Windows that appeared since `before` and belong to one of `pids` or look like a console / terminal window.
fn new_console_windows(before: &[Win], pids: &[u32]) -> Vec<String> {
    visible_windows().into_iter()
        .filter(|w| !before.iter().any(|b| b.hwnd == w.hwnd))
        .filter(|w| pids.contains(&w.pid) || matches!(w.class.as_str(), "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS"))
        .map(|w| format!("{} (pid {})", w.class, w.pid))
        .collect()
}

fn cmd_opts(cmdline: &str, cwd: Option<&std::path::Path>, cols: u16, rows: u16) -> PtyOpts {
    PtyOpts { cmdline: cmdline.to_string(), cwd: cwd.map(|p| p.to_path_buf()), cols, rows, env: vec![] }
}

pub fn run(args: &[String]) -> bool {
    if args.iter().any(|a| a == "spike") { return spike(args); }
    let tmp = std::env::temp_dir().join(format!("catz-term-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    if let Err(e) = std::fs::create_dir_all(&tmp) { println!("FAIL cannot create {}: {e}", tmp.display()); return false; }
    let mut ok = true;
    let mut check = |name: &str, cond: bool, detail: String| {
        println!("{} {name}{}", if cond { "ok  " } else { "FAIL" }, if cond || detail.is_empty() { String::new() } else { format!(": {detail}") });
        ok &= cond;
    };
    let before = visible_windows();
    let mut pids: Vec<u32> = vec![];

    // 1. cmd /c echo: grid text, exit code, the session ends by itself with the output drained.
    match Session::spawn(cmd_opts("cmd.exe /c echo hello-term", Some(&tmp), 100, 30), noop()) {
        Err(e) => check("spawn cmd /c echo", false, e.to_string()),
        Ok(s) => {
            pids.push(s.pid());
            let ended = wait_until(10, || !s.alive());
            let text = s.text();
            check("echo: session ends", ended, "still alive after 10 s".into());
            check("echo: grid has the text on its own row", text.lines().any(|l| l.trim() == "hello-term"), format!("screen was {text:?}"));
            check("echo: exit code 0", s.exit_code() == Some(0), format!("{:?}", s.exit_code()));
            check("echo: size is cols x rows (non-square)", s.size() == (100, 30), format!("{:?}", s.size()));
        }
    }

    // 2. interactive cmd: cwd, input, the child sees the real size, resize reaches it, exit code.
    match Session::spawn(cmd_opts("cmd.exe /k", Some(&tmp), 90, 25), noop()) {
        Err(e) => check("spawn cmd /k", false, e.to_string()),
        Ok(s) => {
            pids.push(s.pid());
            check("cmd /k: prompt appears", wait_until(10, || s.text().contains('>')), format!("screen was {:?}", s.text()));
            s.send(b"mode con\r");
            check("cmd /k: child reports 90 columns", wait_until(10, || last_num(&s.text(), "Columns:") == Some(90)), format!("screen was {:?}", s.text()));
            check("cmd /k: child reports 25 lines", last_num(&s.text(), "Lines:") == Some(25), format!("screen was {:?}", s.text()));
            s.send(b"cd\r");
            let leaf = tmp.file_name().unwrap().to_string_lossy().into_owned();
            check("cmd /k: started in the given folder", wait_until(10, || s.text().contains(&leaf)), format!("screen was {:?}", s.text()));
            let stray = new_console_windows(&before, &pids);
            check("no console window while a shell runs", stray.is_empty(), format!("{stray:?}"));
            s.resize(120, 40);
            check("resize: emulator size", s.size() == (120, 40), format!("{:?}", s.size()));
            s.send(b"mode con\r");
            check("resize: child reports 120 columns", wait_until(10, || last_num(&s.text(), "Columns:") == Some(120)), format!("screen was {:?}", s.text()));
            check("resize: child reports 40 lines", last_num(&s.text(), "Lines:") == Some(40), format!("screen was {:?}", s.text()));
            s.send(b"exit 7\r");
            check("exit 7: session ends", wait_until(10, || !s.alive()), "still alive".into());
            check("exit 7: exit code", s.exit_code() == Some(7), format!("{:?}", s.exit_code()));
        }
    }

    // 3. kill, and drop = kill.
    match Session::spawn(cmd_opts("cmd.exe /k", Some(&tmp), 80, 24), noop()) {
        Err(e) => check("spawn for kill", false, e.to_string()),
        Ok(s) => {
            let pid = s.pid();
            pids.push(pid);
            check("kill: shell is running", wait_until(5, || s.text().contains('>')) && crate::util::pid_alive(pid), String::new());
            s.kill();
            check("kill: session ends", wait_until(10, || !s.alive()), "still alive".into());
            check("kill: process gone", wait_until(5, || !crate::util::pid_alive(pid)), format!("pid {pid} still alive"));
        }
    }
    match Session::spawn(cmd_opts("cmd.exe /k", Some(&tmp), 80, 24), noop()) {
        Err(e) => check("spawn for drop", false, e.to_string()),
        Ok(s) => {
            let pid = s.pid();
            pids.push(pid);
            let started = wait_until(5, || s.text().contains('>'));
            drop(s);
            check("drop: shell started first", started, String::new());
            check("drop: dropping the last handle kills the shell", wait_until(10, || !crate::util::pid_alive(pid)), format!("pid {pid} still alive"));
        }
    }

    // 4. a program that does not exist is an error, not a hang or a dead session.
    check("bad command line is an error", Session::spawn(cmd_opts("definitely-not-a-program-xyz.exe", Some(&tmp), 80, 24), noop()).is_err(), "spawned".into());

    // 5. demo session: no process.
    let fake = Session::fake(b"\x1b[31mred\x1b[0m", 40, 5);
    check("fake: shows its bytes with no process", fake.text().contains("red") && fake.pid() == 0, format!("{:?}", fake.text()));

    let stray = new_console_windows(&before, &pids);
    check("no console window at the end", stray.is_empty(), format!("{stray:?}"));

    let _ = std::fs::remove_dir_all(&tmp);
    let host_ok = host::selftest();
    ok &= host_ok;
    println!("{}", if ok { "term selftest: all ok" } else { "term selftest: FAILED" });
    ok
}

/// Run a program in a ConPTY for a few seconds and print the emulator's screen + the sequences vt100 did not implement.
fn spike(args: &[String]) -> bool {
    let cols: u16 = arg_val(args, "--cols").and_then(|v| v.parse().ok()).unwrap_or(120);
    let rows: u16 = arg_val(args, "--rows").and_then(|v| v.parse().ok()).unwrap_or(30);
    let secs: u64 = arg_val(args, "--secs").and_then(|v| v.parse().ok()).unwrap_or(8);
    let cwd = arg_val(args, "--cwd").map(std::path::PathBuf::from).or_else(|| std::env::current_dir().ok());
    let cmdline = arg_val(args, "--cmd").unwrap_or_else(|| {
        let bin = crate::util::claude_bin().to_string_lossy().into_owned();
        if bin.to_ascii_lowercase().ends_with(".cmd") || bin.to_ascii_lowercase().ends_with(".bat") { format!("cmd.exe /c \"{bin}\"") } else { format!("\"{bin}\"") }
    });
    println!("spike: {cmdline}  {cols}x{rows}  {secs}s  cwd {:?}", cwd);
    let raw_path = std::env::temp_dir().join(format!("catz-term-spike-{cols}x{rows}.raw"));
    let raw = Arc::new(Mutex::new(std::fs::File::create(&raw_path).ok()));
    let s = Session::with_link_later(cols, rows, noop());
    let pty = match Pty::new(&cmd_opts(&cmdline, cwd.as_deref(), cols, rows)) { Ok(p) => Arc::new(p), Err(e) => { println!("FAIL spawn: {e}"); return false; } };
    s.set_link(pty.clone());
    let (s1, s2, raw1) = (s.clone(), s.clone(), raw.clone());
    pty.run(
        move |b| { use std::io::Write; if let Some(f) = raw1.lock().unwrap().as_mut() { let _ = f.write_all(b); } s1.feed(b); },
        move |c| s2.finish(Some(c)),
    );
    let t = Instant::now();
    // `--keys down,enter` after 3 s, through the key encoder (names: up down left right enter tab esc home end pgup pgdn; a single character is itself).
    let keys: Vec<Key> = arg_val(args, "--keys").map(|v| v.split(',').filter_map(|n| Some(match n.trim() {
        "up" => Key::Up, "down" => Key::Down, "left" => Key::Left, "right" => Key::Right, "enter" => Key::Enter, "tab" => Key::Tab, "esc" => Key::Escape,
        "home" => Key::Home, "end" => Key::End, "pgup" => Key::PageUp, "pgdn" => Key::PageDown,
        c if c.chars().count() == 1 => Key::Char(c.chars().next()?),
        _ => return None,
    })).collect()).unwrap_or_default();
    let mut sent = keys.is_empty();
    // `--resize 90x24` at 3 s after the keys: the console and the emulator resize together, then the screen is dumped.
    let resize: Option<(u16, u16)> = arg_val(args, "--resize").and_then(|v| { let (c, r) = v.split_once('x')?; Some((c.parse().ok()?, r.parse().ok()?)) });
    let mut resized = resize.is_none();
    while t.elapsed() < Duration::from_secs(secs) && s.alive() {
        if sent && !resized && t.elapsed() >= Duration::from_secs(3 + 1 + keys.len() as u64) { resized = true; if let Some((c, r)) = resize { s.resize(c, r); } }
        if !sent && t.elapsed() >= Duration::from_secs(3) { sent = true; for k in &keys { s.send_key(*k, Mods::NONE); std::thread::sleep(Duration::from_millis(300)); } }
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("--- after {:.1}s: alive={} exit={:?} title={:?} modes={:?}", t.elapsed().as_secs_f32(), s.alive(), s.exit_code(), s.title(), s.modes());
    let (crow, ccol) = s.with_screen(|sc| sc.cursor_position());
    println!("--- cursor row {crow} col {ccol}");
    s.with_screen(|sc| {
        let (r, c) = sc.size();
        for row in 0..r.get() {
            let mut line = String::new();
            for col in 0..c.get() { if let Some(cell) = sc.cell(row, col) { if !cell.is_wide_continuation() { line.push_str(if cell.has_contents() { cell.contents() } else { " " }); } } }
            println!("{row:02}|{}", line.trim_end());
        }
    });
    let colours: std::collections::BTreeSet<String> = s.with_screen(|sc| {
        let (r, c) = sc.size();
        (0..r.get()).flat_map(|row| (0..c.get()).map(move |col| (row, col))).filter_map(|(row, col)| sc.cell(row, col)).filter(|cell| cell.has_contents()).map(|cell| format!("{:?}", cell.fgcolor())).collect()
    });
    println!("--- text colours seen: {} {:?}", colours.len(), colours.iter().take(8).collect::<Vec<_>>());
    println!("--- sequences vt100 did not implement:");
    for (k, n) in s.unhandled() { println!("  {n:>4}  {k}"); }
    let pid = s.pid();
    s.kill();
    let gone = wait_until(10, || !crate::util::pid_alive(pid));
    println!("--- killed pid {pid}: gone={gone}; raw bytes in {}", raw_path.display());
    gone
}
