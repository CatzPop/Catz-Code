//! Terminal sessions of the home view's Terminal tab (board step 81): open a shell in a project's folder through a detached terminal
//! host (`term::host`), close one, reattach to the hosts still running from before at start, clean up dead `terms/` files, and hand the
//! UI its `TermItem`s. Spawning and attaching run on their own threads (never the UI thread, never under PASSIVE / `--shot`).
//! Per terminal there is `terms/<id>.meta` (project, folder, title: written before the host starts, removed when the terminal is closed)
//! next to the host's own `<id>.json` / `.out` / `.exit` files. Plain quit and restart leave the hosts running; only "Quit and stop all
//! chats" (`Backend::shutdown(true)`) ends them. No lock here is held across IO.
use super::*;
use crate::term::{host, PtyOpts, Session};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A finished terminal's last screen is kept this long (restart after `exit`), then its files are cleaned up.
const KEEP_DEAD: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct TermMeta { pub project: String, pub cwd: String, pub title: String }

pub(super) struct TermEntry { id: String, project: String, title: String, host_pid: u32, session: Session }

#[derive(Default)]
pub(super) struct Terms {
    items: Vec<TermEntry>,
    /// Ids the UI should show next (a terminal just opened).
    select: Vec<String>,
    /// Ids being opened or reattached right now (so a second reattach / click never doubles one).
    busy: HashSet<String>,
    seq: u64,
}

fn meta_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.meta")) }
fn read_meta(dir: &Path, id: &str) -> Option<TermMeta> { serde_json::from_slice(&std::fs::read(meta_path(dir, id)).ok()?).ok() }
fn write_meta(dir: &Path, id: &str, m: &TermMeta) { let _ = crate::util::write_atomic(&meta_path(dir, id), &serde_json::to_vec(m).unwrap_or_default()); }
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
    pub fn term_open(&self, project: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let Some(me) = self.me.upgrade() else { return };
        let (project, cwd) = (project.to_string(), if is_dir(project) { project.to_string() } else { home().to_string_lossy().into_owned() });
        let spawned = std::thread::Builder::new().name("term-open".into()).spawn(move || { if let Err(e) = me.term_open_now(&project, &cwd) { me.toast(e, true); } });
        if let Err(e) = spawned { self.toast(format!("Couldn't open a terminal: {e}"), true); }
    }

    fn term_open_now(&self, project: &str, cwd: &str) -> Result<(), String> {
        let dir = host::terms_dir();
        let (id, title) = {
            let mut t = self.terms.lock().unwrap();
            t.seq += 1;
            let id = format!("t{}{}", now_ms() as u64, t.seq);
            let title = next_title(t.items.iter().filter(|e| e.project == project).map(|e| e.title.as_str()));
            t.busy.insert(id.clone());
            (id, title)
        };
        let r = self.term_start(&dir, &id, project, cwd, &title);
        self.terms.lock().unwrap().busy.remove(&id);
        if r.is_err() { remove_all(&dir, &id); }
        r
    }

    fn term_start(&self, dir: &Path, id: &str, project: &str, cwd: &str, title: &str) -> Result<(), String> {
        write_meta(dir, id, &TermMeta { project: project.into(), cwd: cwd.into(), title: title.into() });
        let exe = std::env::current_exe().map_err(|e| format!("Couldn't open a terminal: {e}"))?;
        let opts = PtyOpts { cmdline: shell_cmdline(), cwd: Some(PathBuf::from(cwd)), cols: 120, rows: 30, env: vec![] };
        let info = host::start(&exe, &crate::chathost::hosts_dir().join("bin"), &host::HostArgs::new(id, dir, opts), Duration::from_secs(10))?;
        match host::attach(dir, id, self.repaint.clone()) {
            Ok(session) => {
                let mut t = self.terms.lock().unwrap();
                t.items.push(TermEntry { id: id.into(), project: project.into(), title: title.into(), host_pid: info.pid, session });
                t.select.push(id.into());
            }
            Err(e) => { host::stop_host(dir, id, info.pid); return Err(format!("Couldn't open the terminal: {e}")); }
        }
        (self.repaint)();
        Ok(())
    }

    /// Close a terminal: its shell and host end, then its files are removed. A terminal whose shell already ended just goes away.
    pub fn term_close(&self, id: &str) {
        let e = { let mut t = self.terms.lock().unwrap(); t.select.retain(|s| s != id); t.items.iter().position(|e| e.id == id).map(|n| t.items.remove(n)) };
        let Some(e) = e else { return };
        (self.repaint)();
        let _ = std::thread::Builder::new().name("term-close".into()).spawn(move || {
            let dir = host::terms_dir();
            host::stop_host(&dir, &e.id, e.host_pid);
            drop(e.session); // only disconnects
            let t = Instant::now();
            while crate::util::pid_alive(e.host_pid) && host::read_info(&dir, &e.id).is_some_and(|i| host::host_alive(&i)) && t.elapsed() < Duration::from_secs(10) { std::thread::sleep(Duration::from_millis(100)); }
            remove_all(&dir, &e.id);
        });
    }

    /// The terminals for the UI (all projects; the Terminal tab filters by project).
    pub fn term_items(&self) -> Vec<crate::ui::terminal_view::TermItem> {
        let v: Vec<(String, String, String, Session)> = self.terms.lock().unwrap().items.iter().map(|e| (e.id.clone(), e.project.clone(), e.title.clone(), e.session.clone())).collect();
        v.into_iter().map(|(id, project, title, session)| {
            let live = session.title();
            let title = if live.trim().is_empty() { title } else { live };
            crate::ui::terminal_view::TermItem { id, project, title, session }
        }).collect()
    }

    /// A terminal that was just opened and should be shown (once).
    pub fn take_term_select(&self) -> Option<String> {
        let mut t = self.terms.lock().unwrap();
        if t.select.is_empty() { None } else { Some(t.select.remove(0)) }
    }

    /// At start (the one real dashboard only): attach to every terminal whose host still runs, show recently ended ones with their last
    /// screen, remove the files of old dead ones. The replays can take a while, so this runs on its own thread.
    pub(super) fn reattach_terms(self: Arc<Self>) {
        let _ = std::thread::Builder::new().name("term-reattach".into()).spawn(move || {
            let dir = host::terms_dir();
            for id in ids_in(&dir) {
                if self.quitting.load(Ordering::Relaxed) { return; }
                let info = host::read_info(&dir, &id);
                let alive = info.as_ref().is_some_and(host::host_alive);
                let meta = read_meta(&dir, &id);
                let Some(meta) = meta else {
                    // Not one of ours (no meta): a live host is left alone; leftovers of a dead one go once they are old.
                    if !alive && [host::info_path(&dir, &id), host::log_path(&dir, &id), host::exit_path(&dir, &id), host::err_path(&dir, &id)].iter().all(|p| age(p) > KEEP_DEAD) { host::remove_files(&dir, &id); }
                    continue;
                };
                if alive && info.as_ref().is_some_and(|i| !host::protocol_compatible(i)) { eprintln!("terminal {id} runs on a host of another version; left alone"); continue; }
                if !alive && age(&host::log_path(&dir, &id)).min(age(&host::exit_path(&dir, &id))) > KEEP_DEAD { remove_all(&dir, &id); continue; }
                {
                    let mut t = self.terms.lock().unwrap();
                    if t.items.iter().any(|e| e.id == id) || !t.busy.insert(id.clone()) { continue; }
                }
                let r = host::attach(&dir, &id, self.repaint.clone());
                let mut t = self.terms.lock().unwrap();
                t.busy.remove(&id);
                match r {
                    Ok(session) => t.items.push(TermEntry { id: id.clone(), project: meta.project, title: meta.title, host_pid: info.map_or(0, |i| i.pid), session }),
                    Err(e) => { drop(t); eprintln!("terminal {id}: couldn't attach: {e}"); if !alive { remove_all(&dir, &id); } }
                }
            }
            (self.repaint)();
        });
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
    fn shell_is_a_quoted_command_line() {
        let c = shell_cmdline();
        assert!(c.starts_with('"') && c.to_lowercase().contains(".exe\""), "{c}");
    }

    #[test]
    fn meta_roundtrips_and_ids_come_from_file_stems() {
        let d = std::env::temp_dir().join(format!("catz-terms-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let m = TermMeta { project: "D:\\p".into(), cwd: "D:\\p".into(), title: "Terminal 2".into() };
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
