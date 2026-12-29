use super::*;


impl Backend {
    // ---------- Anthropic API key (settings) ----------
    /// The settings' Test button: one tiny Haiku call on a worker thread; the toast says ok or the API's error type (never the key).
    pub fn api_key_test(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return self.toast("API calls are off in a no-tokens run", true); }
        self.toast("Testing the API key…", false);
        let me = self.me.clone();
        std::thread::spawn(move || {
            let r = crate::anthropic::test();
            if let Some(b) = me.upgrade() { match r { Ok(()) => b.toast("API key works (ok)", false), Err(kind) => b.toast(format!("API key test failed: {kind}"), true) } }
        });
    }

    // ---------- build queue ----------
    /// The sidebar's Builds list: switch the PC's build queue to another mode.
    pub fn set_build_mode(&self, mode: &'static str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let me = self.me.clone();
        crate::buildq::pick_mode(mode);
        std::thread::spawn(move || if let Err(e) = crate::buildq::write_mode() { if let Some(b) = me.upgrade() { b.toast(format!("The build queue's mode couldn't be changed: {e}"), true); } });
    }

    /// The Builds view: the user dragged the waiting builds into this order (`buildq::key` each).
    pub fn set_build_order(&self, keys: Vec<String>) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let me = self.me.clone();
        crate::buildq::pick_order(keys);
        std::thread::spawn(move || if let Err(e) = crate::buildq::write_order() { if let Some(b) = me.upgrade() { b.toast(format!("The build queue's order couldn't be changed: {e}"), true); } });
    }

    /// The Builds view: the builds of the project in this folder go before all others, or no longer.
    pub fn set_build_first(&self, folder: String, on: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let me = self.me.clone();
        crate::buildq::pick_first(folder, on);
        std::thread::spawn(move || if let Err(e) = crate::buildq::write_first() { if let Some(b) = me.upgrade() { b.toast(format!("The projects that build first couldn't be changed: {e}"), true); } });
    }

    // ---------- Fable weekly limit ----------
    pub(super) fn maybe_check_fable(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let seen = plan_limits().fable_seen_at.unwrap_or(0.0);
        let last_try = self.fable.lock().unwrap().2;
        if now_ms() - seen > 30.0 * 60e3 && now_ms() - last_try > 30.0 * 60e3 { self.check_fable(); }
    }

    /// Smallest possible Fable request (~800 tokens): its stream reports Fable's weekly window.
    pub fn check_fable(&self) -> Option<String> {
        {
            let mut f = self.fable.lock().unwrap();
            if f.0 { return None; }
            *f = (true, None, now_ms());
        }
        self.poke();
        let mut c = claude_cmd();
        c.args(["-p", "--output-format", "stream-json", "--verbose", "--model", "fable", "--tools", "",
            "--system-prompt", "Reply with: ok", "--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands",
            "--no-session-persistence", "--effort", "low", "ok"]).current_dir(std::env::temp_dir());
        let out = run_timeout(c, None, 90);
        let mut err = None;
        let mut got = false;
        match out {
            None => err = Some("Couldn't start claude".into()),
            Some((_, stdout, stderr)) => { if stderr == b"timed out" { err = Some("Timed out".into()); } for line in String::from_utf8_lossy(&stdout).lines() {
                let Ok(m) = serde_json::from_str::<Value>(line) else { continue };
                if vstr(&m, "type") == Some("rate_limit_event") { let w = &m["rate_limit_info"]["unifiedWindows"]; if !w.is_null() { save_stream_limits(w); got = true; } }
                if vstr(&m, "type") == Some("result") && m["is_error"].as_bool() == Some(true) { err = Some(clip(vstr(&m, "result").unwrap_or("error"), 200)); }
            } }
        }
        if !got && err.is_none() { err = Some("No limit info came back".into()); }
        { let mut f = self.fable.lock().unwrap(); f.0 = false; f.1 = err.clone(); }
        self.poke();
        err
    }

    /// Run a slow claude subcommand off the UI thread and report the result as a toast.
    pub(super) fn run_bg(&self, args: Vec<String>, ok_msg: &'static str, after: Option<Box<dyn FnOnce(&Backend) + Send>>) {
        let me = self.arc();
        std::thread::spawn(move || {
            let mut c = claude_cmd(); c.args(&args);
            match run_timeout(c, None, 60) {
                Some((true, _, _)) => { me.toast(ok_msg, false); if let Some(f) = after { f(&me); } }
                Some((false, _, err)) => me.toast(clip(&String::from_utf8_lossy(&err), 300), true),
                None => me.toast("Couldn't start claude", true),
            }
            me.poke();
        });
    }

    /// Fetch a background session's terminal output; the UI shows a spinner until `logs` holds this id.
    pub fn fetch_logs(&self, bg_id: &str) {
        let generation = {
            let mut req = self.logs_req.lock().unwrap();
            req.0 += 1; req.1 = bg_id.to_string();
            *self.logs.lock().unwrap() = None;
            req.0
        };
        let (me, id) = (self.arc(), bg_id.to_string());
        std::thread::spawn(move || {
            let mut c = claude_cmd(); c.args(["logs", &id]);
            let text = match run_timeout(c, None, 20) {
                Some((ok, out, err)) => {
                    let (out, err) = (String::from_utf8_lossy(&out).into_owned(), String::from_utf8_lossy(&err).into_owned());
                    if ok && !out.trim().is_empty() { out } else if out.trim().is_empty() && err.trim().is_empty() { "(no output)".into() } else { format!("{out}{err}") }
                }
                None => "Couldn't start claude".into(),
            };
            let req = me.logs_req.lock().unwrap();
            if req.0 != generation { return; } // a newer request is running; its reply owns the slot
            *me.logs.lock().unwrap() = Some((id, strip_ansi(&text)));
            drop(req);
            me.wake();
        });
    }

    pub fn stop_bg(&self, bg_id: &str) { self.run_bg(vec!["stop".into(), bg_id.into()], "Stopped", None); }

    /// Stop a background session and continue it here as a dashboard chat.
    pub fn take_over(&self, bg_id: &str, id: &str, cwd: &str, name: &str) {
        if self.demo_chat(id) { return; }
        let (id, cwd, name) = (id.to_string(), cwd.to_string(), name.to_string());
        self.run_bg(vec!["stop".into(), bg_id.into()], "Moved here. Type below to continue.", Some(Box::new(move |b: &Backend| {
            for _ in 0..20 { if !b.is_live_elsewhere(&id) { break; } std::thread::sleep(Duration::from_millis(250)); }
            if let Err(e) = b.start_chat(&id, true, &cwd, Some(name), None, None, None) { b.toast(e, true); }
        })));
    }

    /// A program that is the user's from here on: it shows Windows' error boxes ("a DLL is missing") again, which this app has off (`error_boxes`).
    fn users_program(exe: &str, flags: u32) -> std::process::Command {
        const CREATE_DEFAULT_ERROR_MODE: u32 = 0x0400_0000;
        let mut c = std::process::Command::new(exe);
        #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(flags | CREATE_DEFAULT_ERROR_MODE); }
        c
    }

    /// `claude` in a console window of its own, where there is no Windows Terminal. By `start`: a child of this app would get its output handles (crash.log).
    /// The folder and the program stand in variables, in quotes, which cmd reads as they are: written into the line, a folder named `a&x` ran `x`.
    /// `how` = more switches for `start`.
    fn console(cwd: &str, bin: &str, args: &[String], how: &str) -> std::process::Command {
        let args: String = args.iter().map(|a| format!(" \"{}\"", a.replace(['"', '%'], ""))).collect();
        let mut c = Self::users_program("cmd.exe", CREATE_NO_WINDOW);
        c.env("CATZ_TERM_DIR", cwd).env("CATZ_TERM_BIN", bin);
        #[cfg(windows)] { use std::os::windows::process::CommandExt; c.raw_arg(format!("/d /v:off /c start \"Claude\" {how} /D \"%CATZ_TERM_DIR%\" \"%CATZ_TERM_BIN%\"{args}")); }
        c
    }

    pub fn open_terminal(&self, cwd: &str, args: &[String], title: &str) {
        let title: String = title.replace([';', '"'], " ");
        let args: Vec<String> = args.iter().map(|a| a.replace(';', ",")).collect();
        let bin = claude_bin().to_string_lossy().into_owned();
        let mut wt = Self::users_program("wt.exe", 0);
        wt.args(["-w", "claude-dash", "nt", "--title", if title.trim().is_empty() { "Claude" } else { &title }, "-d", cwd, &bin]).args(&args);
        // (It splits its command line at each `;`, quoted or not: a folder's name could start a command.)
        if [cwd, bin.as_str()].iter().any(|p| p.contains(';')) || wt.spawn().is_err() {
            if let Err(e) = Self::console(cwd, &bin, &args, "").spawn() { self.toast(format!("Couldn't open a terminal: {e}"), true); }
        }
    }

    pub fn resume_in_terminal(&self, id: &str, cwd: &str, name: &str) {
        let (id, cwd, name) = (id.to_string(), cwd.to_string(), name.to_string());
        // (On the worker: it reads files, and can ask git.)
        self.job(move |b| {
            if let Err(e) = b.may_resume_in_terminal(&id, &cwd) { return b.toast(e, true); }
            if b.open_in_app(&cwd, &["--resume", &id], &name) { return; }
            b.open_terminal(&cwd, &["--resume".into(), id.clone()], &name);
            b.toast("Resuming in a terminal", false);
        });
    }
    pub(super) fn may_resume_in_terminal(&self, id: &str, cwd: &str) -> Result<(), String> {
        if self.is_live_elsewhere(id) || self.chats.get(id).is_some_and(|c| c.lock().unwrap().alive) { return Err("That session is still running in another window".into()); }
        self.may_resume_in(id, cwd)?; // (first: it knows the way back to a worktree that is gone)
        if is_dir(cwd) { Ok(()) } else { Err("Folder not found".into()) }
    }

    pub fn attach(&self, bg_id: &str, cwd: &str, name: &str) {
        let cwd = if is_dir(cwd) { cwd.to_string() } else { home().to_string_lossy().into_owned() };
        if self.open_in_app(&cwd, &["attach", bg_id], name) { return; }
        self.open_terminal(&cwd, &["attach".into(), bg_id.into()], name);
        self.toast("Opening session in a terminal", false);
    }

    /// Run `claude <args>` in a Terminal-tab session of the project holding `cwd`. False = couldn't start one (fall back to wt.exe).
    fn open_in_app(&self, cwd: &str, args: &[&str], name: &str) -> bool {
        let cmd = super::terms::claude_cmdline(&claude_bin().to_string_lossy(), args);
        self.term_open_cmd(&self.project_of(cwd), cwd, Some(cmd), Some(name.to_string()))
    }

    pub fn open_folder(&self, cwd: &str) {
        if !is_dir(cwd) { return self.toast("Folder not found", true); }
        let _ = Self::users_program("explorer.exe", 0).arg(cwd).spawn();
    }

    /// Open a file in its default app (the board in your editor).
    pub fn open_file(&self, path: &str) {
        if !std::path::Path::new(path).is_file() { return self.toast("File not found", true); }
        let _ = Self::users_program("explorer.exe", 0).arg(path).spawn();
    }

    pub fn open_url(&self, url: &str) {
        if !url.starts_with("https://") { return; }
        let _ = Self::users_program("cmd.exe", CREATE_NO_WINDOW).args(["/c", "start", "", url]).spawn();
    }

    /// The project list to change and save back; None (with a toast) when the file can't be read now: nothing is changed then.
    fn projects_to_edit(&self) -> Option<Vec<Project>> { projects_to_edit().map_err(|e| self.toast(format!("Couldn't read the project list, nothing was changed: {e}"), true)).ok() }
    fn projects_saved(&self, list: &[Project]) -> bool { save_projects(list).map_err(|e| self.toast(format!("Couldn't save the project list: {e}"), true)).is_ok() }

    /// Checks the folder now (so the UI can close its dialog), saves on the action worker.
    pub fn add_project(&self, path: &str, name: &str, setup: Option<(usize, String, String)>) -> bool {
        let path = path.trim().trim_matches('"').to_string();
        if path.is_empty() { self.toast("Enter a folder path", true); return false; }
        if setup.is_none() && !is_dir(&path) { self.toast("That folder does not exist", true); return false; }
        if self.snapshot.read().unwrap().projects.iter().any(|p| norm_path(&p.path) == norm_path(&path)) { self.toast("Already added", true); return false; }
        let name = if name.trim().is_empty() { basename(&path) } else { name.trim().into() };
        self.job(move |b| {
            let Some(mut list) = b.projects_to_edit() else { return };
            if list.iter().any(|p| norm_path(&p.path) == norm_path(&path)) { return b.toast("Already added", true); }
            let mut msg = "Project added".to_string();
            if let Some((kind, desc, model)) = setup {
                let made = crate::scaffold::generate(&path, &name, kind, &desc, &model);
                if !is_dir(&path) { return b.toast("Could not create that folder", true); }
                msg = format!("Project added, {} file(s) created", made.len());
            }
            list.push(Project { name, path });
            if !b.projects_saved(&list) { return; }
            b.toast(&msg, false);
            b.poke();
        });
        true
    }

    /// Changes only the display name; an empty name goes back to the folder name.
    pub fn rename_project(&self, path: &str, name: &str) {
        let path = path.to_string();
        let name = if name.trim().is_empty() { basename(&path) } else { name.trim().into() };
        self.job(move |b| {
            let Some(mut list) = b.projects_to_edit() else { return };
            let Some(p) = list.iter_mut().find(|p| norm_path(&p.path) == norm_path(&path)) else { return b.toast("Project not found", true) };
            p.name = name;
            if b.projects_saved(&list) { b.poke(); }
        });
    }

    /// Moves a project up (-1) or down (+1) in the saved order, or to the very top/bottom (-2 / +2).
    pub fn move_project(&self, path: &str, dir: i32) {
        let path = path.to_string();
        self.job(move |b| {
            let Some(mut list) = b.projects_to_edit() else { return };
            let Some(i) = list.iter().position(|p| norm_path(&p.path) == norm_path(&path)) else { return };
            let j = match dir { -2 => 0, 2 => list.len() - 1, d => (i as i32 + d).clamp(0, list.len() as i32 - 1) as usize };
            if j == i { return; }
            let p = list.remove(i);
            list.insert(j, p);
            if b.projects_saved(&list) { b.poke(); }
        });
    }

    /// Puts a project right before `before` in the saved order (None = last).
    pub fn move_project_before(&self, path: &str, before: Option<&str>) {
        let (path, before) = (path.to_string(), before.map(|s| s.to_string()));
        self.job(move |b| {
            let Some(mut list) = b.projects_to_edit() else { return };
            let Some(i) = list.iter().position(|p| norm_path(&p.path) == norm_path(&path)) else { return };
            let p = list.remove(i);
            let j = before.and_then(|bf| list.iter().position(|q| norm_path(&q.path) == norm_path(&bf))).unwrap_or(list.len());
            list.insert(j, p);
            if b.projects_saved(&list) { b.poke(); }
        });
    }

    pub fn remove_project(&self, path: &str) {
        let path = path.to_string();
        self.job(move |b| {
            let Some(list) = b.projects_to_edit() else { return };
            let list: Vec<Project> = list.into_iter().filter(|p| norm_path(&p.path) != norm_path(&path)).collect();
            if b.projects_saved(&list) { b.poke(); }
        });
    }

    /// Time each periodic job (run with --bench).
    pub fn bench(&self) {
        // CATZ_BENCH_N: runs per measure (default 5); a few hundred shows whether private bytes climb with the ticks.
        let n: u32 = std::env::var("CATZ_BENCH_N").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(5);
        let t = |name: &str, f: &dyn Fn()| { let s = Instant::now(); for _ in 0..n { f(); } println!("{name}: {:?} avg", s.elapsed() / n); };
        crate::ui::editor::bench();
        t("usage.scan", &|| self.usage.lock().unwrap().scan());
        { let s = Instant::now(); let f = crate::usage::file(); let mut u = UsageScanner::load(&f); let l = s.elapsed(); u.scan(); println!("usage.load (saved {}) {:?} + scan {:?}", f.exists(), l, s.elapsed() - l); }
        t("usage.summary", &|| { self.usage.lock().unwrap().summary(); });
        t("collect_sessions", &|| { self.collect_sessions(false); });
        t("recent_closed (uncached)", &|| { self.closed.lock().unwrap().0 = Instant::now() - Duration::from_secs(3600); self.recent_closed(); });
        t("build_state", &|| self.build_state(false));
        t("plan_limits", &|| { plan_limits(); });
        t("load_projects", &|| { load_projects(); });
        t("build_feed", &|| { self.build_feed(); });
        // Opening a chat: from the click to its feed being there, for chats not open before, then for the same ones again.
        let ids: Vec<String> = self.snapshot.read().unwrap().sessions.iter().take(12).map(|s| s.session_id.clone()).collect();
        for round in ["first time", "again"] {
            let mut ms: Vec<f64> = ids.iter().map(|id| { let s = Instant::now(); self.select(vec![id.clone()]); while self.feed_for(id).session_id != *id && s.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(1)); } s.elapsed().as_secs_f64() * 1000.0 }).collect();
            ms.sort_by(f64::total_cmp);
            println!("open a chat, {round}: {} chats, ms {:.0?}", ms.len(), ms);
        }
        t("links_tick", &|| self.links_tick());
        t("areas_tick", &|| self.areas_tick());
        t("console_tick", &|| self.console_tick());
        t("changes_tick", &|| self.changes_tick());
        t("code_tick", &|| self.code_tick());
        // Cold: every parsed transcript dropped first (a first look at each chat).
        t("console_tick cold", &|| { self.console_parsed.lock().unwrap().clear(); self.console_tick(); });
        t("changes_tick cold", &|| { self.changes_parsed.lock().unwrap().clear(); self.changes_tick(); });
        t("code_tick cold", &|| { self.code_parsed.lock().unwrap().clear(); self.code_tick(); });
        // A live chat's transcript grows by 64 KB: what one pass of the console, code and changes panels costs for it, re-reading
        // their 3 / 8 / 8 MB tails (as they did) or reading only what was appended (`TailState`). On a copy of the biggest transcript.
        let snap = self.snapshot.read().unwrap().clone();
        let big = snap.sessions.iter().filter_map(|s| self.transcripts.lock().unwrap().find(&s.session_id)).filter_map(|p| Some((fs::metadata(&p).ok()?.len(), p))).max();
        if let Some((len, src)) = big {
            // Its last 9 MB (enough for every tail), from a line start; the append is the whole lines of its last 64 KB.
            let bytes = { use std::io::{Read, Seek}; let mut b = vec![]; if let Ok(mut f) = fs::File::open(&src) { let _ = f.seek(std::io::SeekFrom::Start(len.saturating_sub(9 << 20))); let _ = f.read_to_end(&mut b); } b };
            let bytes = if len > 9 << 20 { bytes.iter().position(|&c| c == b'\n').map_or(&bytes[..0], |i| &bytes[i + 1..]) } else { &bytes[..] };
            let cut = bytes[..bytes.len().saturating_sub(64 << 10)].iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1);
            let tmp = std::env::temp_dir().join(format!("catz-bench-{}.jsonl", std::process::id()));
            let _ = fs::write(&tmp, bytes);
            t(&format!("panels, tails re-read ({:.1} MB transcript, last {:.1} MB)", len as f64 / 1048576.0, bytes.len() as f64 / 1048576.0), &|| {
                if let Some(x) = crate::console::read_file_tail(&tmp, 3 << 20) { crate::console::Parser::default().feed_jsonl(&x, crate::console::KEEP_LINES); }
                if let Some(x) = crate::console::read_file_tail(&tmp, 8 << 20) { crate::code::Parser::default().feed_jsonl(&x); }
                if let Some(x) = crate::console::read_file_tail(&tmp, 8 << 20) { crate::changes::add_touched_jsonl(&mut vec![], &x, "C:\\"); }
            });
            let mut spent = Duration::ZERO;
            for _ in 0..n {
                if let Ok(f) = fs::OpenOptions::new().write(true).open(&tmp) { let _ = f.set_len(cut as u64); }
                let (mut a, mut b, mut c) = (TailState::<ConsoleTail>::default(), TailState::<crate::code::Parser>::default(), TailState::<Vec<String>>::default());
                let pass = |a: &mut TailState<ConsoleTail>, b: &mut TailState<crate::code::Parser>, c: &mut TailState<Vec<String>>| {
                    a.update(&tmp, "", 3 << 20, |p: &mut ConsoleTail, x| { p.parser.feed_jsonl(x, crate::console::KEEP_LINES); });
                    b.update(&tmp, "", 8 << 20, |p: &mut crate::code::Parser, x| { p.feed_jsonl(x); });
                    c.update(&tmp, "C:\\", 8 << 20, |p: &mut Vec<String>, x| { crate::changes::add_touched_jsonl(p, x, "C:\\"); });
                };
                pass(&mut a, &mut b, &mut c);
                if let Ok(mut f) = fs::OpenOptions::new().append(true).open(&tmp) { use std::io::Write; let _ = f.write_all(&bytes[cut..]); }
                let s = Instant::now();
                pass(&mut a, &mut b, &mut c);
                spent += s.elapsed();
            }
            println!("panels, {} KB appended read: {:?} avg", (bytes.len() - cut) >> 10, spent / n);
            let _ = fs::remove_file(&tmp);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    /// A folder's name is no part of a command line.
    #[test]
    fn a_terminal_runs_nothing_from_a_folders_name() {
        let base = std::env::temp_dir().join(format!("catz-term-name-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for (i, name) in ["a&md,ran;md,ran", "%OS%&md,ran", "a b^&md ran"].iter().enumerate() {
            let d = base.join(i.to_string()).join(name); fs::create_dir_all(&d).unwrap();
            // (`git init` shows which folder it was started in.)
            let _ = Backend::console(&d.to_string_lossy(), "git.exe", &["init".into(), "-q".into()], "/B /WAIT").status().unwrap();
            let names = |p: &std::path::Path| fs::read_dir(p).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
            assert_eq!((names(&d), names(d.parent().unwrap())), (vec![".git".to_string()], vec![name.to_string()]));
        }
        assert!(!std::path::Path::new("ran").exists());
        let _ = fs::remove_dir_all(&base);
    }
}
