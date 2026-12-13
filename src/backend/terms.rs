//! Terminal sessions of the home view's Terminal tab (board step 81): open a shell in a project's folder through a detached terminal
//! host (`term::host`), close one, reattach to the hosts still running from before at start, clean up dead `terms/` files, and hand the
//! UI its `TermItem`s. Spawning and attaching run on their own threads (never the UI thread, never under PASSIVE / `--shot`).
//! Per terminal there is `terms/<id>.meta` (`host::TermMeta`: project, folder, title, the owning chat: written before the host starts,
//! removed when the terminal is closed) next to the host's own `<id>.json` / `.out` / `.exit` files. Plain quit and restart leave the hosts
//! running; only "Quit and stop all chats" (`Backend::shutdown(true)`) ends them. No lock here is held across IO.
//! A chat that runs its commands in a visible terminal (`termmcp.rs`, board step 86) starts that terminal's host itself, also with the
//! dashboard closed, and holds the host's exclusive attach; the dashboard finds such a terminal by its meta (`chat` set), at start and by
//! scanning the folder every couple of seconds, lists it under the chat's project with the chat's name, and attaches as a shared client
//! (`host::attach_shared`) so both see the output and the user can type too. `term_owner` / `term_of_chat` say which chat owns which terminal.
use super::*;
use crate::term::host::{self, meta_path, read_meta, write_meta, TermMeta};
use crate::term::{PtyOpts, Session};
use std::path::{Path, PathBuf};

/// A finished terminal's last screen is kept this long (restart after `exit`), then its files are cleaned up.
const KEEP_DEAD: Duration = Duration::from_secs(24 * 3600);
/// How often the folder is scanned for terminals that appeared while the dashboard runs (a chat's terminal).
const SCAN_EVERY: Duration = Duration::from_secs(2);
/// A terminal that couldn't be attached is tried again after this long.
const RETRY_FAILED: Duration = Duration::from_secs(30);
/// A meta this young with no host files yet belongs to a host that is starting (the chat's MCP server writes the meta first): leave it be.
const STARTING: Duration = Duration::from_secs(20);

pub(super) struct TermEntry { id: String, project: String, title: String, host_pid: u32, session: Session,
    /// The chat that runs its commands here (`TermMeta::chat`).
    chat: Option<String> }

#[derive(Default)]
pub(super) struct Terms {
    items: Vec<TermEntry>,
    /// Ids the UI should show next (a terminal just opened).
    select: Vec<String>,
    /// Ids being opened or reattached right now (so a second reattach / click never doubles one).
    busy: HashSet<String>,
    seq: u64,
    /// Ids being closed (host stopping, files not removed yet): the scan must not list them again.
    closing: HashSet<String>,
    /// When attaching to an id last failed (the scan waits `RETRY_FAILED` before trying again).
    failed: HashMap<String, Instant>,
}

fn remove_all(dir: &Path, id: &str) { host::remove_files(dir, id); let _ = std::fs::remove_file(meta_path(dir, id)); }

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The shell to open: pwsh, else Windows PowerShell, else cmd (a full command line for the pty).
pub(super) fn shell_cmdline() -> String {
    let fixed = PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe");
    if let Some(p) = find_on_path("pwsh.exe").or_else(|| fixed.is_file().then_some(fixed)) { return format!("\"{}\" -NoLogo", p.display()); }
    if let Some(p) = find_on_path("powershell.exe") { return format!("\"{}\" -NoLogo", p.display()); }
    format!("\"{}\"", std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into()))
}

/// A full pty command line: the claude executable, quoted, then `args` (ids and flags only, no spaces).
pub(super) fn claude_cmdline(bin: &str, args: &[&str]) -> String {
    let mut c = format!("\"{bin}\"");
    for a in args { c.push(' '); c.push_str(a); }
    c
}

/// "Terminal N" with N one past the highest number among `titles`.
fn next_title<'a>(titles: impl Iterator<Item = &'a str>) -> String {
    let n = titles.filter_map(|t| t.strip_prefix("Terminal ")?.trim().parse::<u32>().ok()).max().unwrap_or(0);
    format!("Terminal {}", n + 1)
}

/// How long ago `p` was last written (a missing file counts as very old).
fn age(p: &Path) -> Duration { std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or(Duration::from_secs(u32::MAX as u64)) }

/// Ids that have any file in `dir`.
fn ids_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().into_owned())).collect();
    v.sort();
    v.dedup();
    v
}

impl Backend {
    /// Open a new terminal in `project`'s folder. Returns at once; the terminal appears (and is selected) when its host is up,
    /// a failure comes as an error toast.
    pub fn term_open(&self, project: &str) { self.term_open_cmd(project, project, None, None); }

    /// Like `term_open`, but in `cwd`, running `cmdline` (instead of a shell) and titled `title` when given. Returns false when nothing was started
    /// (PASSIVE copy, no backend handle, thread failure) so the caller can fall back to an outside terminal.
    pub fn term_open_cmd(&self, project: &str, cwd: &str, cmdline: Option<String>, title: Option<String>) -> bool {
        if PASSIVE.load(Ordering::Relaxed) { return false; }
        let Some(me) = self.me.upgrade() else { return false };
        let (project, cwd) = (project.to_string(), if is_dir(cwd) { cwd.to_string() } else { home().to_string_lossy().into_owned() });
        let spawned = std::thread::Builder::new().name("term-open".into()).spawn(move || {
            if let Err(e) = me.term_open_now(&project, &cwd, cmdline, title.as_deref()) { me.toast(e, true); }
        });
        if let Err(e) = &spawned { self.toast(format!("Couldn't open a terminal: {e}"), true); }
        spawned.is_ok()
    }

    /// The project (from the project list) whose folder holds `cwd`, else `cwd` itself: where the Terminal tab files a terminal opened for a chat.
    pub fn project_of(&self, cwd: &str) -> String {
        let c = norm_path(cwd);
        let snap = self.snapshot.read().unwrap();
        snap.projects.iter().filter(|p| { let q = norm_path(&p.path); c == q || c.starts_with(&format!("{q}\\")) }).max_by_key(|p| p.path.len()).map_or_else(|| cwd.to_string(), |p| p.path.clone())
    }

    fn term_open_now(&self, project: &str, cwd: &str, cmdline: Option<String>, title: Option<&str>) -> Result<(), String> {
        let dir = host::terms_dir();
        let (id, title) = {
            let mut t = self.terms.lock().unwrap();
            t.seq += 1;
            let id = format!("t{}{}", now_ms() as u64, t.seq);
            let title = match title { Some(t) if !t.trim().is_empty() => t.trim().to_string(), _ => next_title(t.items.iter().filter(|e| e.project == project).map(|e| e.title.as_str())) };
            t.busy.insert(id.clone());
            (id, title)
        };
        let r = self.term_start(&dir, &id, project, cwd, &title, cmdline.unwrap_or_else(shell_cmdline));
        self.terms.lock().unwrap().busy.remove(&id);
        if r.is_err() { remove_all(&dir, &id); }
        r
    }

    fn term_start(&self, dir: &Path, id: &str, project: &str, cwd: &str, title: &str, cmdline: String) -> Result<(), String> {
        write_meta(dir, id, &TermMeta { project: project.into(), cwd: cwd.into(), title: title.into(), chat: None, shell: cmdline.clone() });
        let exe = std::env::current_exe().map_err(|e| format!("Couldn't open a terminal: {e}"))?;
        let opts = PtyOpts { cmdline, cwd: Some(PathBuf::from(cwd)), cols: 120, rows: 30, env: vec![] };
        let info = host::start(&exe, &crate::chathost::hosts_dir().join("bin"), &host::HostArgs::new(id, dir, opts), Duration::from_secs(10))?;
        match host::attach(dir, id, self.repaint.clone()) {
            Ok(session) => {
                let mut t = self.terms.lock().unwrap();
                t.items.push(TermEntry { id: id.into(), project: project.into(), title: title.into(), host_pid: info.pid, session, chat: None });
                t.select.push(id.into());
            }
            Err(e) => { host::stop_host(dir, id, info.pid); return Err(format!("Couldn't open the terminal: {e}")); }
        }
        (self.repaint)();
        Ok(())
    }

    /// Close a terminal: its shell and host end, then its files are removed. A terminal whose shell already ended just goes away.
    pub fn term_close(&self, id: &str) {
        let e = { let mut t = self.terms.lock().unwrap(); t.select.retain(|s| s != id); let e = t.items.iter().position(|e| e.id == id).map(|n| t.items.remove(n)); if e.is_some() { t.closing.insert(id.to_string()); } e };
        let Some(e) = e else { return };
        (self.repaint)();
        let me = self.me.upgrade();
        let _ = std::thread::Builder::new().name("term-close".into()).spawn(move || {
            let dir = host::terms_dir();
            let started = Instant::now();
            host::stop_host(&dir, &e.id, e.host_pid);
            drop(e.session); // only disconnects
            while crate::util::pid_alive(e.host_pid) && host::read_info(&dir, &e.id).is_some_and(|i| host::host_alive(&i)) && started.elapsed() < Duration::from_secs(10) { std::thread::sleep(Duration::from_millis(100)); }
            // A chat's terminal is started anew by the chat's next command, maybe right now: its files are not the ones we came to remove.
            let reborn = host::read_info(&dir, &e.id).is_some_and(|i| i.pid != e.host_pid && host::host_alive(&i)) || age(&meta_path(&dir, &e.id)) < started.elapsed();
            if !reborn { remove_all(&dir, &e.id); }
            if let Some(b) = me { b.terms.lock().unwrap().closing.remove(&e.id); } // only now may the scan look at the id again
        });
    }

    /// The chat that owns terminal `id` (it runs its commands there), if any.
    #[allow(dead_code)] // for the Commands tab (board step 88)
    pub fn term_owner(&self, id: &str) -> Option<String> { self.terms.lock().unwrap().items.iter().find(|e| e.id == id).and_then(|e| e.chat.clone()) }

    /// The terminal id of chat `chat`'s own terminal, if the dashboard has found it. (`chat` is the id the chat was started with: a chat whose
    /// session id was remapped on init keeps the old one in its terminal.)
    #[allow(dead_code)] // for the Commands tab (board step 88)
    pub fn term_of_chat(&self, chat: &str) -> Option<String> { self.terms.lock().unwrap().items.iter().find(|e| e.chat.as_deref() == Some(chat)).map(|e| e.id.clone()) }

    /// The terminals for the UI (all projects; the Terminal tab filters by project). A chat's own terminal carries the chat's current name
    /// (the shell's window title would hide it), else the name the chat had when the terminal was made.
    pub fn term_items(&self) -> Vec<crate::ui::terminal_view::TermItem> {
        let v: Vec<(String, String, String, Option<String>, Session)> = self.terms.lock().unwrap().items.iter().map(|e| (e.id.clone(), e.project.clone(), e.title.clone(), e.chat.clone(), e.session.clone())).collect();
        let names: HashMap<String, String> = if v.iter().any(|x| x.3.is_some()) {
            self.snapshot.read().unwrap().sessions.iter().filter(|s| !s.name.trim().is_empty()).map(|s| (s.session_id.clone(), s.name.clone())).collect()
        } else { HashMap::new() };
        v.into_iter().map(|(id, project, title, chat, session)| {
            let title = match &chat {
                Some(c) => names.get(c).cloned().unwrap_or(title),
                None => { let live = session.title(); if live.trim().is_empty() { title } else { live } }
            };
            crate::ui::terminal_view::TermItem { id, project, title, session, chat }
        }).collect()
    }

    /// A terminal that was just opened and should be shown (once).
    pub fn take_term_select(&self) -> Option<String> {
        let mut t = self.terms.lock().unwrap();
        if t.select.is_empty() { None } else { Some(t.select.remove(0)) }
    }

    /// The one real dashboard only: a thread that attaches to every terminal whose host still runs, shows recently ended ones with their last
    /// screen, removes the files of old dead ones (`adopt_terms(true)`), then keeps looking every `SCAN_EVERY` for terminals that appeared
    /// since (a chat's own terminal, started by its MCP server). The replays can take a while, hence the thread.
    pub(super) fn reattach_terms(self: Arc<Self>) {
        let _ = std::thread::Builder::new().name("term-reattach".into()).spawn(move || {
            self.adopt_terms(true);
            loop {
                let t = Instant::now();
                while t.elapsed() < SCAN_EVERY { if self.quitting.load(Ordering::Relaxed) { return; } std::thread::sleep(Duration::from_millis(250)); }
                if self.quitting.load(Ordering::Relaxed) { return; }
                self.adopt_terms(false);
            }
        });
    }

    /// One look at the terms folder. `first` = the pass at start: also lists ended terminals and cleans up old dead ones; later passes only
    /// pick up hosts that run now and are not listed (or are listed as finished while a host runs again under the id).
    fn adopt_terms(&self, first: bool) {
        let dir = host::terms_dir();
        let mut changed = false;
        for id in ids_in(&dir) {
            if self.quitting.load(Ordering::Relaxed) { return; }
            if !first { // cheap exits before touching any file: listed and alive, being closed, or failed lately
                let t = self.terms.lock().unwrap();
                if t.closing.contains(&id) || t.items.iter().any(|e| e.id == id && e.session.alive()) || t.failed.get(&id).is_some_and(|at| at.elapsed() < RETRY_FAILED) { continue; }
            }
            let info = host::read_info(&dir, &id);
            let alive = info.as_ref().is_some_and(host::host_alive);
            let Some(meta) = read_meta(&dir, &id) else {
                // Not one of ours (no meta): a live host is left alone; leftovers of a dead one go once they are old.
                if first && !alive && [host::info_path(&dir, &id), host::log_path(&dir, &id), host::exit_path(&dir, &id), host::err_path(&dir, &id)].iter().all(|p| age(p) > KEEP_DEAD) { host::remove_files(&dir, &id); }
                continue;
            };
            if !first && !alive { continue; }
            if alive && info.as_ref().is_some_and(|i| !host::protocol_compatible(i) || (meta.chat.is_some() && !host::supports_shared(i))) { if first { eprintln!("terminal {id} runs on a host of another version; left alone"); } continue; }
            if !alive && age(&meta_path(&dir, &id)) < STARTING && !host::log_path(&dir, &id).exists() && !host::exit_path(&dir, &id).exists() { continue; } // its host is starting: the next look finds it
            if first && !alive && age(&host::log_path(&dir, &id)).min(age(&host::exit_path(&dir, &id))).min(age(&meta_path(&dir, &id))) > KEEP_DEAD { remove_all(&dir, &id); continue; }
            {
                let mut t = self.terms.lock().unwrap();
                if t.closing.contains(&id) { continue; }
                if let Some(n) = t.items.iter().position(|e| e.id == id) {
                    let e = &t.items[n];
                    // Listed already. A finished one is replaced when a host runs again under its id (the chat's terminal was started anew, or
                    // the connection was lost while the host lived).
                    // Only a chat's terminal: a user's terminal that lost its connection (taken over) stays as it is.
                    let again = meta.chat.is_some() && alive && !e.session.alive() && (e.session.exit_code().is_none() || info.as_ref().is_some_and(|i| i.pid != e.host_pid));
                    if !again { continue; }
                }
                if !t.busy.insert(id.clone()) { continue; }
            }
            let chat = meta.chat.clone();
            let r = if chat.is_some() { host::attach_shared(&dir, &id, self.repaint.clone()) } else { host::attach(&dir, &id, self.repaint.clone()) };
            let project = if chat.is_some() { self.project_of(&meta.cwd) } else { meta.project.clone() };
            let title = if meta.title.trim().is_empty() && chat.is_some() { "Chat terminal".to_string() } else { meta.title.clone() };
            let mut t = self.terms.lock().unwrap();
            t.busy.remove(&id);
            match r {
                Ok(session) => {
                    t.failed.remove(&id);
                    if t.closing.contains(&id) { continue; }
                    let old = t.items.iter().position(|e| e.id == id).map(|n| t.items.remove(n)); // a finished listing of a chat's terminal, now running again
                    t.items.push(TermEntry { id: id.clone(), project, title, host_pid: info.map_or(0, |i| i.pid), session, chat });
                    changed = true;
                    drop(t);
                    drop(old); // only disconnects, outside the lock
                }
                Err(e) => {
                    let again = t.failed.insert(id.clone(), Instant::now()).is_some();
                    drop(t);
                    if !again { eprintln!("terminal {id}: couldn't attach: {e}"); }
                    if first && !alive { remove_all(&dir, &id); }
                }
            }
        }
        if first || changed { (self.repaint)(); }
    }

    /// "Quit and stop all chats": end every terminal host (ours, with a meta file) and remove its files. Waits a moment for them to go.
    pub(super) fn terms_stop_all(&self) {
        let dir = host::terms_dir();
        let mut ended: Vec<(String, u32)> = vec![];
        for id in ids_in(&dir) {
            if read_meta(&dir, &id).is_none() { continue; }
            if let Some(info) = host::read_info(&dir, &id).filter(host::host_alive) { host::stop_host(&dir, &id, info.pid); ended.push((id, info.pid)); }
        }
        let t = Instant::now();
        while ended.iter().any(|(_, pid)| crate::util::pid_alive(*pid)) && t.elapsed() < Duration::from_secs(4) { std::thread::sleep(Duration::from_millis(50)); }
        for (id, pid) in ended { if !crate::util::pid_alive(pid) { remove_all(&dir, &id); } }
        self.terms.lock().unwrap().items.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_count_up() {
        assert_eq!(next_title([].into_iter()), "Terminal 1");
        assert_eq!(next_title(["Terminal 1", "Terminal 3", "pwsh"].into_iter()), "Terminal 4");
    }

    #[test]
    fn claude_command_lines() {
        assert_eq!(claude_cmdline(r"C:\u\claude.exe", &["--resume", "abc-123"]), r#""C:\u\claude.exe" --resume abc-123"#);
        assert_eq!(claude_cmdline("claude", &["attach", "bg1"]), "\"claude\" attach bg1");
    }

    #[test]
    fn shell_is_a_quoted_command_line() {
        let c = shell_cmdline();
        assert!(c.starts_with('"') && c.to_lowercase().contains(".exe\""), "{c}");
    }

    #[test]
    fn meta_roundtrips_and_ids_come_from_file_stems() {
        let d = std::env::temp_dir().join(format!("catz-terms-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let m = TermMeta { project: "D:\\p".into(), cwd: "D:\\p".into(), title: "Terminal 2".into(), chat: Some("c-1".into()), shell: "\"C:\\bash.exe\" --login -i".into() };
        write_meta(&d, "t1", &m);
        std::fs::write(d.join("t1.out"), b"x").unwrap();
        std::fs::write(d.join("t2.json"), b"{}").unwrap();
        assert_eq!(read_meta(&d, "t1"), Some(m));
        assert_eq!(read_meta(&d, "t2"), None);
        assert_eq!(ids_in(&d), vec!["t1".to_string(), "t2".to_string()]);
        remove_all(&d, "t1");
        assert_eq!(ids_in(&d), vec!["t2".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
