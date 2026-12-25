//! `--term-selftest` (no tokens, temp folder only): real ConPTY runs of `cmd.exe`, checked through the emulator.
//! `--term-selftest spike [--cmd "<command line>"] [--cols N] [--rows N] [--secs N] [--cwd DIR] [--keys down,enter]` runs a program (default: interactive
//! `claude`, sending it NO prompt) for a few seconds and dumps what the emulator made of it, to judge rendering.
//! `--term-selftest exec`: only the command runner. `--term-selftest interrupt [--shells N] [--rounds N]`: only its Ctrl+C, many shells at once.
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
    if args.iter().any(|a| a == "interrupt") { return interrupt_only(args); } // `--term-selftest interrupt [--shells N] [--rounds N]`: only Ctrl+C, in many shells at once (a race shows under load)
    if args.iter().any(|a| a == "exec") { return exec_only(); } // `--term-selftest exec`: just the command-runner cases (real shells, no tokens)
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

    exec_cases(&mut check, &tmp);
    exec_through_host(&mut check);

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

// ---- exec.rs: run one command in a real shell and know when it ended ----

fn exec_only() -> bool {
    let tmp = std::env::temp_dir().join(format!("catz-term-exec-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    if let Err(e) = std::fs::create_dir_all(&tmp) { println!("FAIL cannot create {}: {e}", tmp.display()); return false; }
    let mut ok = true;
    let mut check = |name: &str, cond: bool, detail: String| {
        println!("{} {name}{}", if cond { "ok  " } else { "FAIL" }, if cond || detail.is_empty() { String::new() } else { format!(": {detail}") });
        ok &= cond;
    };
    exec_cases(&mut check, &tmp);
    exec_through_host(&mut check);
    let _ = std::fs::remove_dir_all(&tmp);
    println!("exec selftest: {}", if ok { "all ok" } else { "FAILED" });
    ok
}

/// The chats' shell and cmd, `--shells` of each side by side: Ctrl+C on a running command and on an idle prompt, each time followed at once by a command.
fn interrupt_only(args: &[String]) -> bool {
    let num = |name: &str, d: usize| arg_val(args, name).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (shells, rounds) = (num("--shells", 6), num("--rounds", 8));
    let one = move |tag: String, spec: exec::ShellSpec| -> usize {
        let opts = PtyOpts { cmdline: spec.cmdline, cwd: Some(std::env::temp_dir()), cols: 100, rows: 30, env: spec.env };
        let session = match Session::spawn(opts, noop()) { Ok(s) => s, Err(e) => { println!("FAIL {tag}: spawn: {e}"); return 1; } };
        let x = exec::Exec::new(session.clone(), spec.shell);
        let sleep = if spec.shell == exec::Shell::Bash { "sleep 30" } else { "ping -n 30 127.0.0.1 >nul" };
        let usable = |r: &Result<exec::Outcome, exec::ExecError>, want: &str| matches!(r, Ok(exec::Outcome::Finished { output, exit: Some(0), .. }) if output == want);
        let (mut bad, mut slowest) = (0, Duration::ZERO);
        for n in 1..=rounds {
            let mut fail = |what: &str, r: String| { bad += 1; println!("FAIL {tag} round {n}: {what}: {r}\nscreen: {:?}", session.text()); };
            let r = x.run(sleep, Duration::from_millis(250 * ((n as u64 - 1) % 5)));
            if !matches!(r, Ok(exec::Outcome::Running { .. })) { fail("the command runs", format!("{r:?}")); }
            let r = x.interrupt(Duration::from_secs(8));
            if !matches!(r, Some(exec::Outcome::Finished { .. })) { fail("Ctrl+C ends it", format!("{r:?}")); break; }
            let t = Instant::now();
            let r = x.run("echo after", Duration::from_secs(10));
            slowest = slowest.max(t.elapsed());
            if !usable(&r, "after") { fail("a command after it", format!("{r:?}")); break; }
            if x.interrupt(Duration::from_secs(1)).is_some() { fail("nothing was running", String::new()); }
            let r = x.run("echo again", Duration::from_secs(10));
            if !usable(&r, "again") { fail("a command right after Ctrl+C at the prompt", format!("{r:?}")); break; }
        }
        session.kill();
        println!("{} {tag}: {rounds} rounds, {bad} failures, slowest echo {slowest:.1?}", if bad == 0 { "ok  " } else { "FAIL" });
        bad
    };
    let picked = exec::pick_shell();
    let cmd = exec::ShellSpec { shell: exec::Shell::Cmd, cmdline: format!("\"{}\"", std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into())), env: vec![] };
    let threads: Vec<_> = (0..shells).flat_map(|i| [(i, picked.clone()), (i, cmd.clone())]).map(|(i, spec)| std::thread::spawn(move || one(format!("interrupt {:?} {i}", spec.shell), spec))).collect();
    let bad: usize = threads.into_iter().map(|t| t.join().unwrap_or(1)).sum();
    println!("interrupt selftest: {}", if bad == 0 { "all ok" } else { "FAILED" });
    bad == 0
}

/// Every shell that is installed gets the same cases, so each wrapper is proven, not only the one chats use.
fn exec_cases(check: &mut dyn FnMut(&str, bool, String), tmp: &std::path::Path) {
    use exec::Shell;
    let mut shells: Vec<(Shell, String, Vec<(String, String)>)> = Vec::new();
    if let Some(b) = exec::git_bash() { shells.push((Shell::Bash, format!("\"{}\" --login -i", b.display()), vec![("CHERE_INVOKING".into(), "1".into())])); }
    for exe in ["pwsh.exe", "powershell.exe"] {
        let on_path = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|f| f.is_file()));
        if let Some(f) = on_path { shells.push((Shell::PowerShell, format!("\"{}\" -NoLogo", f.display()), vec![])); break; }
    }
    shells.push((Shell::Cmd, format!("\"{}\"", std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into())), vec![]));
    let picked = exec::pick_shell();
    check("exec: pick_shell names a shell the runner knows", exec::Shell::from_cmdline(&picked.cmdline) == Some(picked.shell), format!("{picked:?}"));

    for (shell, cmdline, env) in shells {
        let tag = format!("exec {shell:?}");
        let opts = PtyOpts { cmdline: cmdline.clone(), cwd: Some(tmp.to_path_buf()), cols: 100, rows: 30, env };
        let session = match Session::spawn(opts, noop()) { Ok(s) => s, Err(e) => { check(&format!("{tag}: spawn"), false, format!("{cmdline}: {e}")); continue; } };
        let x = exec::Exec::new(session.clone(), shell).with_fixed_nonce("czfix");
        let secs = Duration::from_secs(25);
        let t0 = Instant::now();
        let mut run = |c: &str| x.run(c, secs);
        let fin = |r: &Result<exec::Outcome, exec::ExecError>| match r { Ok(exec::Outcome::Finished { output, exit, cut }) => Some((output.clone(), *exit, *cut)), _ => None };
        let show = |r: &Result<exec::Outcome, exec::ExecError>| format!("{r:?}");
        let cmd_long = format!("echo {}", "x".repeat(250));
        let (p_echo, p_fail, p_multi, p_marker, p_nonl, p_long, p_sleep, p_err): (&str, &str, &str, &str, &str, &str, &str, Option<&str>) = match shell {
            Shell::Bash => ("echo hello", "echo before; (exit 3)", "for i in 1 2 3; do\n\techo line$i  # a comment\ndone", "echo '@@czdead00:9@@'; echo '@@czfix:x@@'; echo '@@czfix:'", "printf abc", "printf 'x%.0s' $(seq 1 250)", "sleep 30", Some("echo (")),
            Shell::PowerShell => ("Write-Output hello", "Write-Output before; cmd /c \"exit 3\"", "foreach ($i in 1..3) {\n    \"line$i\"  # a comment\n}", "Write-Output '@@czdead00:9@@'; Write-Output '@@czfix:x@@'; Write-Output '@@czfix:'", "Write-Host -NoNewline abc", "Write-Host ('x' * 250)", "Start-Sleep 30", None),
            Shell::Cmd => ("echo hello", "echo before& cmd /c exit 3", "", "echo @@czdead00:9@@& echo @@czfix:x@@& echo @@czfix:", "<nul set /p =abc& ver >nul", &cmd_long, "ping -n 30 127.0.0.1 >nul", None),
        };

        let r = run(p_echo);
        check(&format!("{tag}: first command (shell ready, exit 0)"), fin(&r) == Some(("hello".into(), Some(0), false)), show(&r));
        check(&format!("{tag}: the first command did not take long"), t0.elapsed() < Duration::from_secs(20), format!("{:?}", t0.elapsed()));

        let r = run(p_fail);
        check(&format!("{tag}: output then exit 3"), fin(&r) == Some(("before".into(), Some(3), false)), show(&r));
        let r = run(p_echo);
        check(&format!("{tag}: exit 0 again after a failure"), fin(&r) == Some(("hello".into(), Some(0), false)), show(&r));

        if shell == Shell::Bash { let r = run("(exit 3)"); check(&format!("{tag}: exit 3, no output"), fin(&r) == Some((String::new(), Some(3), false)), show(&r)); }
        if shell == Shell::PowerShell {
            let r = run("Get-Item C:\\nonexistent-cz-xyz");
            check(&format!("{tag}: a failing cmdlet is exit 1"), matches!(fin(&r), Some((ref o, Some(1), _)) if o.contains("nonexistent-cz-xyz")), show(&r));
            let r = run("Write-Output ok");
            check(&format!("{tag}: ... and the next one is 0 again (stale LASTEXITCODE)"), fin(&r) == Some(("ok".into(), Some(0), false)), show(&r));
        }

        if shell == Shell::Cmd {
            let r = run("for %i in (1 2 3) do @echo %i");
            check(&format!("{tag}: a for loop ends once, after its last iteration"), fin(&r) == Some(("1\n2\n3".into(), Some(0), false)), show(&r));
            let r = run("echo a\necho b");
            check(&format!("{tag}: multi-line is refused"), matches!(r, Err(exec::ExecError::Unsupported(_))), show(&r));
        } else {
            let r = run(p_multi);
            check(&format!("{tag}: multi-line with a tab and a comment"), fin(&r) == Some(("line1\nline2\nline3".into(), Some(0), false)), show(&r));
        }

        let r = run(p_marker);
        check(&format!("{tag}: output that looks like the marker (other nonce, no digits)"), fin(&r) == Some(("@@czdead00:9@@\n@@czfix:x@@\n@@czfix:".into(), Some(0), false)), show(&r));
        let r = run(p_nonl);
        check(&format!("{tag}: no trailing newline"), fin(&r) == Some(("abc".into(), Some(0), false)), show(&r));
        let r = run(p_long);
        check(&format!("{tag}: a 250 char line wraps at 100 columns and comes back as one line"), fin(&r) == Some(("x".repeat(250), Some(0), false)), show(&r));

        if shell == Shell::Bash {
            let r = run("seq 1 3000");
            check(&format!("{tag}: 3000 lines"), matches!(fin(&r), Some((ref o, Some(0), false)) if o.lines().count() == 3000 && o.starts_with("1\n") && o.ends_with("\n3000")), format!("{} bytes", match &r { Ok(exec::Outcome::Finished { output, .. }) => output.len(), _ => 0 }));
            let r = run("seq 1 20000");
            check(&format!("{tag}: 20000 lines are cut from the front, the end is kept"), matches!(fin(&r), Some((ref o, Some(0), true)) if o.starts_with("[... earlier output not shown") && o.ends_with("\n20000") && o.len() < exec::MAX_OUTPUT_CHARS + 200), format!("{:?}", fin(&r).map(|(o, e, c)| (o.len(), e, c, o.chars().take(60).collect::<String>(), o.chars().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect::<String>()))));
            let r = run("echo \"Hi there!\"");
            check(&format!("{tag}: ! is not history expansion"), fin(&r) == Some(("Hi there!".into(), Some(0), false)), show(&r));
            let r = run("cd /tmp");
            let r2 = run("pwd");
            check(&format!("{tag}: cd sticks to the next command"), fin(&r).is_some() && fin(&r2) == Some(("/tmp".into(), Some(0), false)), show(&r2));
            let r = run("mkdir -p fx && echo x > fx/a.tmp && find fx -name '*.tmp' -exec echo found {} \\;");
            check(&format!("{tag}: find ... -exec ... \\; (a trailing ;) keeps its terminator"), matches!(fin(&r), Some((ref o, Some(0), _)) if o.contains("found fx/a.tmp")), show(&r));
            let _ = run("rm -rf fx");
            let r = run("echo a & ");
            check(&format!("{tag}: a trailing & is fine"), matches!(fin(&r), Some((ref o, Some(0), _)) if o.contains('a')), show(&r));
        }
        if let Some(bad) = p_err {
            let t = Instant::now();
            let r = run(bad);
            check(&format!("{tag}: a syntax error ends by prompt-back, exit unknown"), matches!(fin(&r), Some((ref o, None, _)) if o.contains("syntax error")) && t.elapsed() < Duration::from_secs(10), format!("{} after {:?}\nscreen: {:?}", show(&r), t.elapsed(), session.text()));
        }

        // timeout leaves it running; run is Busy; interrupt stops it; the terminal is usable again
        let r = x.run(p_sleep, Duration::from_millis(1500));
        check(&format!("{tag}: timeout reports it is still running"), matches!(r, Ok(exec::Outcome::Running { .. })), show(&r));
        check(&format!("{tag}: busy() is true while it runs"), x.busy(), String::new());
        let r = x.run(p_echo, secs);
        check(&format!("{tag}: run while busy is an error naming interrupt"), matches!(&r, Err(e @ exec::ExecError::Busy) if e.to_string().contains("interrupt")), show(&r));
        let r = x.interrupt(Duration::from_secs(8));
        check(&format!("{tag}: interrupt ends it"), matches!(r, Some(exec::Outcome::Finished { .. })), format!("{r:?}\nscreen: {:?}", session.text()));
        check(&format!("{tag}: not busy after interrupt"), !x.busy(), String::new());
        let r = run("echo after");
        check(&format!("{tag}: the next command works after an interrupt"), fin(&r) == Some(("after".into(), Some(0), false)), show(&r));
        check(&format!("{tag}: interrupt with nothing running reports nothing"), x.interrupt(Duration::from_secs(1)).is_none(), String::new());
        let r = run("echo again");
        check(&format!("{tag}: ... and leaves the terminal usable"), fin(&r) == Some(("again".into(), Some(0), false)), show(&r));

        // two in a row, with the random nonce
        let y = exec::Exec::new(session.clone(), shell);
        let (a, b) = (y.run("echo one", secs), y.run("echo two", secs));
        check(&format!("{tag}: two commands in a row (random nonces)"), fin(&a) == Some(("one".into(), Some(0), false)) && fin(&b) == Some(("two".into(), Some(0), false)), format!("{a:?} / {b:?}"));

        // the shell exits
        let r = y.run("exit 5", secs);
        check(&format!("{tag}: a shell that exits ends the run"), matches!(r, Ok(exec::Outcome::SessionEnded { .. })), show(&r));
        check(&format!("{tag}: ... and later runs say it is dead"), y.run("echo x", secs) == Err(exec::ExecError::Dead), String::new());
        session.kill();
    }
}

/// The production topology: the shell lives in a detached host (started with its own process group, which switches Ctrl+C off for everything
/// below it unless `Pty::new` switches it back on), the session is a client of that host. Runs commands, a timeout and a Ctrl+C through it,
/// for the shell chats use and for cmd (a native console program, unlike msys bash, only gets Ctrl+C when the console delivers it).
fn exec_through_host(check: &mut dyn FnMut(&str, bool, String)) {
    let root = std::env::temp_dir().join(format!("catz-term-exec-host-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (bin, dir) = (root.join("bin"), root.join("terms"));
    let _ = std::fs::create_dir_all(&root);
    let exe = match std::env::current_exe() { Ok(e) => e, Err(e) => { check("exec via host: current exe", false, e.to_string()); return; } };
    let picked = exec::pick_shell();
    let mut specs = vec![picked.clone()];
    if picked.shell != exec::Shell::Cmd { specs.push(exec::ShellSpec { shell: exec::Shell::Cmd, cmdline: format!("\"{}\"", std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into())), env: vec![] }); }
    for (n, spec) in specs.into_iter().enumerate() {
        let id = format!("exec{n}");
        let tag = format!("exec via host ({:?})", spec.shell);
        let mut a = host::HostArgs::new(&id, &dir, PtyOpts { cmdline: spec.cmdline.clone(), cwd: Some(root.clone()), cols: 100, rows: 30, env: spec.env.clone() });
        a.grace = Duration::from_millis(300);
        let info = match host::start(&exe, &bin, &a, Duration::from_secs(20)) { Ok(i) => i, Err(e) => { check(&format!("{tag}: start"), false, e); continue } };
        match host::attach(&dir, &id, noop()) {
            Err(e) => check(&format!("{tag}: attach"), false, e.to_string()),
            Ok(session) => {
                let x = exec::Exec::new(session.clone(), spec.shell);
                let (hello, fail, sleep) = match spec.shell {
                    exec::Shell::Bash => ("echo hello", "(exit 3)", "sleep 30"),
                    exec::Shell::PowerShell => ("Write-Output hello", "cmd /c \"exit 3\"", "Start-Sleep 30"),
                    exec::Shell::Cmd => ("echo hello", "cmd /c exit 3", "ping -n 30 127.0.0.1 >nul"),
                };
                let secs = Duration::from_secs(25);
                let r = x.run(hello, secs);
                check(&format!("{tag}: a command through the host's output stream"), matches!(&r, Ok(exec::Outcome::Finished { output, exit: Some(0), .. }) if output == "hello"), format!("{r:?}"));
                let r = x.run(fail, secs);
                check(&format!("{tag}: exit code 3"), matches!(&r, Ok(exec::Outcome::Finished { exit: Some(3), .. })), format!("{r:?}"));
                let r = x.run(sleep, Duration::from_millis(1500));
                check(&format!("{tag}: timeout leaves it running"), matches!(r, Ok(exec::Outcome::Running { .. })), format!("{r:?}"));
                let r = x.interrupt(Duration::from_secs(8));
                check(&format!("{tag}: Ctrl+C reaches what the shell runs"), matches!(r, Some(exec::Outcome::Finished { .. })), format!("{r:?}\nscreen: {:?}", session.text()));
                let r = x.run("echo after", secs);
                check(&format!("{tag}: usable after the interrupt"), matches!(&r, Ok(exec::Outcome::Finished { output, exit: Some(0), .. }) if output == "after"), format!("{r:?}"));
            }
        }
        host::stop_host(&dir, &id, info.pid);
        wait_until(10, || !crate::util::pid_alive(info.pid));
    }
    for _ in 0..20 { if std::fs::remove_dir_all(&root).is_ok() { break; } std::thread::sleep(Duration::from_millis(250)); } // a host's exe copy stays locked a moment
}
