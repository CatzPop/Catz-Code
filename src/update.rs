// Self-update: the installed exe (`<repo>/bin/Catz Code.exe`, or the older `Claude Dashboard.exe`) picks up newer
// release builds (`<repo>/target/release/catz-code.exe`) by itself, so there's one exe and no copy step.
//
// - On launch: a newer build is swapped in (rename self to `.old-auto-<stamp>.exe`, copy the build, start it) and
//   this process waits a few seconds; if the new one crashes right away, the old exe is put back and started.
// - Tray "Restart to update": Quit, then relaunch (the relaunched copy does the swap above).
// Windows lets you rename a running exe but not overwrite it, which is what makes this work.
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Release builds, current name first. The pre-rename `claude-dashboard.exe` still counts, so an exe installed before
/// the rename to Catz Code keeps updating; whichever is newer wins.
const BUILDS: [&str; 2] = ["target/release/catz-code.exe", "target/release/claude-dashboard.exe"];
/// A new build that dies within this long after starting counts as broken.
const PROBATION: Duration = Duration::from_secs(8);
/// Old exes this updater keeps in bin/ (for going back by hand). Hand-named backups there are never touched.
const KEEP_OLD: usize = 3;

/// The installed exe, if this is one: it lives in a `bin` folder next to the repo's `target`.
pub fn installed() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = dir.file_name()?.to_string_lossy().to_lowercase();
    (name == "bin" && dir.parent()?.join("Cargo.toml").is_file()).then_some(exe)
}

fn mtime(p: &Path) -> Option<SystemTime> { std::fs::metadata(p).ok()?.modified().ok() }
fn build_for(exe: &Path) -> Option<PathBuf> {
    let repo = exe.parent()?.parent()?;
    BUILDS.iter().map(|b| repo.join(b)).filter_map(|p| Some((mtime(&p)?, p))).max_by_key(|(t, _)| *t).map(|(_, p)| p)
}
fn secs(t: SystemTime) -> u64 { t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn state_file() -> PathBuf { crate::util::data_dir().join("update.json") }

/// A release build newer than the installed exe, finished (untouched for 5 s, so not mid-link) and not one that
/// already crashed on start. (A copy keeps the file's write time, so after a swap the two match again.)
pub fn newer_build() -> Option<PathBuf> { newer_build_at(&installed()?, &state_file()) }

fn newer_build_at(exe: &Path, state: &Path) -> Option<PathBuf> {
    let build = build_for(exe)?;
    let (bt, et) = (mtime(&build)?, mtime(exe)?);
    if bt <= et || SystemTime::now().duration_since(bt).unwrap_or_default() < Duration::from_secs(5) { return None; }
    let rejected = crate::util::read_json(state).and_then(|v| v["rejected"].as_u64());
    if rejected == Some(secs(bt)) { return None; }
    Some(build)
}

fn stamp() -> String {
    unsafe {
        let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
        format!("{:04}{:02}{:02}-{:02}{:02}{:02}", st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond)
    }
}

/// Delete all but the newest KEEP_OLD `<name>.<kind>*.exe` this updater made (`old-auto-`, `bad-`); one still running stays.
fn prune(exe: &Path, kind: &str) {
    let (Some(dir), Some(stem)) = (exe.parent(), exe.file_stem().map(|s| s.to_string_lossy().to_string())) else { return };
    let prefix = format!("{stem}.{kind}");
    let mut old: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    old.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, p) in old.into_iter().skip(KEEP_OLD) { let _ = std::fs::remove_file(p); }
}

/// `--wait-pid <pid>`: a restart from the tray waits for the old copy to exit (it holds the single-instance lock and the phone port).
pub fn wait_for_parent(args: &[String]) {
    let Some(pid) = args.iter().position(|a| a == "--wait-pid").and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<u32>().ok()) else { return };
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() { WaitForSingleObject(h, 20_000); CloseHandle(h); }
    }
}

/// Start the installed exe again after this process exits (tray "Restart to update").
pub fn relaunch_after_exit() {
    let Some(exe) = installed().or_else(|| std::env::current_exe().ok()) else { return };
    let _ = std::process::Command::new(exe).args(["--wait-pid", &std::process::id().to_string()]).spawn();
}

/// Launch-time swap. Returns true if this process should exit now (a newer build was started, or the old exe
/// was put back and restarted). `release_lock` drops the single-instance mutex so the new copy can take it.
pub fn swap_on_launch(release_lock: impl FnOnce()) -> bool {
    let (Some(exe), Some(build)) = (installed(), newer_build()) else { return false };
    // Pass on the launch's own flags (e.g. --background from the Run key), minus restart plumbing.
    let mut pass: Vec<String> = vec![];
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() { if a == "--wait-pid" { it.next(); } else { pass.push(a); } }
    swap(&exe, &build, &pass, &state_file(), release_lock)
}

fn swap(exe: &Path, build: &Path, pass: &[String], state: &Path, release_lock: impl FnOnce()) -> bool {
    let old = exe.with_file_name(format!("{}.old-auto-{}.exe", exe.file_stem().unwrap_or_default().to_string_lossy(), stamp()));
    if std::fs::rename(exe, &old).is_err() { return false; }
    if std::fs::copy(build, exe).is_err() { let _ = std::fs::rename(&old, exe); return false; }
    prune(exe, "old-auto-");
    prune(exe, "bad-");
    release_lock();
    let started = std::process::Command::new(exe).args(pass).spawn();
    let crashed = match started {
        Err(_) => true,
        Ok(mut child) => {
            let t0 = std::time::Instant::now();
            loop {
                match child.try_wait() {
                    // Exit code 0 this early is a normal hand-off (e.g. another copy was already running).
                    Ok(Some(status)) => break !status.success(),
                    Ok(None) if t0.elapsed() >= PROBATION => break false,
                    Ok(None) => std::thread::sleep(Duration::from_millis(200)),
                    Err(_) => break false,
                }
            }
        }
    };
    if crashed {
        // Remember the bad build so it isn't tried again, put the old exe back and run that.
        crate::util::write_json(state, &serde_json::json!({ "rejected": mtime(build).map(secs) }));
        let bad = exe.with_file_name(format!("{}.bad-{}.exe", exe.file_stem().unwrap_or_default().to_string_lossy(), stamp()));
        // Windows can hold a just-exited exe for a moment, so retry (up to ~6 s) rather than leave no working exe.
        if let Err(e) = rename_retry(exe, &bad) { eprintln!("update: setting the bad build aside failed: {e}"); }
        match rename_retry(&old, exe) {
            Ok(()) => { let _ = std::process::Command::new(exe).args(pass).arg("--update-failed").spawn(); }
            // Last resort: run the old exe from where it is, so the dashboard still comes back.
            Err(e) => { eprintln!("update: restoring the old exe failed: {e}"); let _ = std::process::Command::new(&old).args(pass).arg("--update-failed").spawn(); }
        }
    }
    true
}

fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = Ok(());
    for _ in 0..30 {
        last = std::fs::rename(from, to);
        if last.is_ok() { return last; }
        std::thread::sleep(Duration::from_millis(200));
    }
    last
}

/// `--update-probe ok|crash`: stand-in for a new build in `--update-selftest` (runs past the probation, or dies at once).
pub fn probe(args: &[String]) {
    let Some(i) = args.iter().position(|a| a == "--update-probe") else { return };
    if args.get(i + 1).map(String::as_str) == Some("crash") && !args.iter().any(|a| a == "--update-failed") { std::process::exit(3); }
    if args.iter().any(|a| a == "--update-failed") { std::process::exit(0); } // the restored old copy, relaunched after a rollback
    std::thread::sleep(PROBATION + Duration::from_secs(2));
    std::process::exit(0);
}

/// `--update-selftest`: the launch swap and the crash rollback in a temp copy of the folder layout (no real exe touched).
pub fn selftest() -> bool {
    use std::io::Write;
    let me = match std::env::current_exe() { Ok(p) => p, Err(e) => { println!("FAIL current_exe: {e}"); return false } };
    // Under target/ (not %TEMP%): an exe copying itself into Temp and swapping exes there looks like a dropper to Defender.
    let base = me.parent().and_then(|p| p.parent()).map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    let root = base.join(format!("update-selftest-{}", std::process::id()));
    let (bin, rel) = (root.join("bin"), root.join("target").join("release"));
    let state = root.join("update.json");
    let mut ok = true;
    let mut check = |name: &str, pass: bool| { println!("{} {name}", if pass { "ok  " } else { "FAIL" }); ok &= pass; };
    let setup = |exe_name: &str, build_name: &str| -> std::io::Result<(PathBuf, PathBuf, u64, u64)> {
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&bin)?;
        std::fs::create_dir_all(&rel)?;
        std::fs::write(root.join("Cargo.toml"), "")?;
        let (exe, build) = (bin.join(exe_name), rel.join(build_name));
        // A copy keeps this exe's write time; appending makes the build newer and tells the two apart by size.
        // Then wait out the 5 s settle rule (no backdating file times: Defender treats that as timestomping).
        std::fs::copy(&me, &exe)?;
        std::fs::copy(&me, &build)?;
        std::fs::OpenOptions::new().append(true).open(&build)?.write_all(b"new-build")?;
        std::thread::sleep(Duration::from_millis(5500));
        let (a, b) = (std::fs::metadata(&exe)?.len(), std::fs::metadata(&build)?.len());
        Ok((exe, build, a, b))
    };
    let count = |kind: &str| std::fs::read_dir(&bin).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().contains(kind)).count();
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();

    // 1. A good build: swapped in, old kept, nothing rejected.
    match setup("Catz Code.exe", "catz-code.exe") {
        Err(e) => check(&format!("setup: {e}"), false),
        Ok((exe, build, _, new_len)) => {
            check("newer build detected", newer_build_at(&exe, &state).is_some());
            let mut released = false;
            let exited = swap(&exe, &build, &["--update-probe".into(), "ok".into()], &state, || released = true);
            check("good build: hands over", exited && released);
            check("good build: installed exe is the new build", size(&exe) == Some(new_len));
            check("good build: old exe kept", count(".old-") == 1);
            check("good build: not marked bad", !state.exists());
            check("good build: not offered again after the swap", newer_build_at(&exe, &state).is_none());
        }
    }
    std::thread::sleep(Duration::from_secs(3)); // let the probe from case 1 exit before its folder is replaced
    // 2. A build that crashes on start: old exe back in place, build remembered as bad, old one relaunched.
    match setup("Catz Code.exe", "catz-code.exe") {
        Err(e) => check(&format!("setup: {e}"), false),
        Ok((exe, build, old_len, _)) => {
            let exited = swap(&exe, &build, &["--update-probe".into(), "crash".into()], &state, || {});
            check("crashing build: rolls back", exited);
            check("crashing build: installed exe is the old one again", size(&exe) == Some(old_len));
            check("crashing build: bad copy set aside", count(".bad-") == 1);
            check("crashing build: not offered again", newer_build_at(&exe, &state).is_none());
        }
    }
    // 3. An exe installed before the rename (Claude Dashboard.exe) adopts the renamed build (catz-code.exe).
    match setup("Claude Dashboard.exe", "catz-code.exe") {
        Err(e) => check(&format!("setup: {e}"), false),
        Ok((exe, build, _, _)) => check("pre-rename exe finds the renamed build", newer_build_at(&exe, &state).as_deref() == Some(build.as_path())),
    }
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::create_dir_all(&bin);
    // 4. Pruning keeps the newest few of its own old exes and never touches hand-named backups.
    let hand = bin.join("Catz Code.old-20261123-phone.exe");
    let _ = std::fs::write(&hand, b"x");
    for i in 0..6 { let _ = std::fs::write(bin.join(format!("Catz Code.old-auto-2026010{i}-000000.exe")), b"x"); std::thread::sleep(Duration::from_millis(30)); }
    prune(&bin.join("Catz Code.exe"), "old-auto-");
    check("prune keeps the newest 3 of its own old exes", count(".old-auto-") == KEEP_OLD);
    check("prune leaves hand-named backups alone", hand.exists());
    let _ = std::fs::remove_dir_all(&root);
    // 5. A running host copy doesn't lock the installed exe; its copy stays while it runs and goes once it's gone.
    {
        let (inst, hosts) = (bin.join("Catz Code.exe"), root.join("hosts-bin"));
        let _ = std::fs::create_dir_all(&bin);
        let copy_a = std::fs::copy(&me, &inst).ok().and_then(|_| crate::chathost::host_exe_copy(&hosts, &inst));
        check("host copy made, installed exe untouched", copy_a.as_ref().is_some_and(|c| c.is_file() && inst.is_file()));
        let again = crate::chathost::host_exe_copy(&hosts, &inst);
        check("host copy reused for the same build", again == copy_a);
        if let Some(a) = copy_a {
            let mut child = std::process::Command::new(&a).args(["--update-probe", "ok"]).spawn();
            std::thread::sleep(Duration::from_millis(500));
            check("host copy runs", child.as_mut().is_ok_and(|c| c.try_wait().ok().flatten().is_none()));
            let replaced = std::fs::OpenOptions::new().append(true).open(&inst).and_then(|mut f| f.write_all(b"new-build")).is_ok();
            check("installed exe replaceable while a host copy runs", replaced);
            let b = crate::chathost::host_exe_copy(&hosts, &inst);
            check("new build gets its own host copy", b.as_ref().is_some_and(|b| b != &a && b.is_file()));
            check("copy a live host runs is kept", a.is_file());
            if let Ok(c) = child.as_mut() { let _ = c.kill(); let _ = c.wait(); }
            let _ = crate::chathost::host_exe_copy(&hosts, &inst);
            check("old copy removed once no host runs it", !a.exists());
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    println!("{}", if ok { "update selftest passed" } else { "update selftest FAILED" });
    ok
}
