//! Git line of the home tree (`git.rs`, mockups/git-designs.html #2): every project's branch / changed files / commits to push and pull,
//! refreshed by its own thread into `Snapshot.git`, plus the popover's actions (fetch, commit, push, pull, merge), each on its own thread
//! with a toast for the result. "Behind" is only known after a fetch: a repo with a remote is fetched quietly when its last fetch
//! (by anyone: FETCH_HEAD's time) is older than `FETCH_EVERY_MS`; never under PASSIVE. No lock here is held while git runs.
use super::*;
use crate::git;

/// What the popover's buttons ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitOp { Fetch, Push, Pull, Merge, /** commit every change with this message */ Commit(String) }

const FETCH_EVERY_MS: u64 = 5 * 60_000;

impl Backend {
    /// The repo a project folder is in (looked up once; "not a repo" is asked again after a minute).
    fn git_repo(&self, project: &str) -> Option<git::Repo> {
        if let Some((at, r)) = self.git_repos.lock().unwrap().get(project) { if r.is_some() || at.elapsed() < Duration::from_secs(60) { return r.clone(); } }
        let r = git::locate(project);
        self.git_repos.lock().unwrap().insert(project.to_string(), (Instant::now(), r.clone()));
        r
    }

    fn git_publish(&self, edit: impl FnOnce(&mut HashMap<String, git::Status>)) {
        use std::hash::{Hash, Hasher};
        let mut map: HashMap<String, git::Status> = (*self.git_out.lock().unwrap().1).clone();
        edit(&mut map);
        let mut keys: Vec<&String> = map.keys().collect(); keys.sort();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for k in keys { (k, &map[k]).hash(&mut h); }
        let sig = h.finish();
        let changed = { let mut g = self.git_out.lock().unwrap(); let ch = g.0 != sig; if ch { *g = (sig, Arc::new(map)); } ch };
        if changed { self.poke(); }
    }

    fn git_status_of(&self, project: &str) -> Option<git::Status> {
        let repo = self.git_repo(project)?;
        let s = git::status(project, &repo);
        if s.is_none() { self.git_repos.lock().unwrap().remove(project); }
        s
    }

    /// Refresh every project's git state, then fetch the repos whose remote hasn't been looked at for a while. Own thread: runs git.
    pub(super) fn git_tick(&self) {
        let projects: Vec<String> = self.snapshot.read().unwrap().projects.iter().map(|p| p.path.clone()).collect();
        let mut out: HashMap<String, git::Status> = HashMap::new();
        for p in &projects {
            if self.quitting.load(Ordering::Relaxed) { return; }
            if let Some(s) = self.git_status_of(p) { out.insert(p.clone(), s); }
        }
        let due: Vec<String> = out.iter().filter(|(_, s)| s.upstream && (now_ms() as u64).saturating_sub(s.fetched) > FETCH_EVERY_MS).map(|(p, _)| p.clone()).collect();
        self.git_publish(|m| *m = out);
        if PASSIVE.load(Ordering::Relaxed) { return; }
        for p in due {
            if self.quitting.load(Ordering::Relaxed) { return; }
            if self.git_busy.lock().unwrap().contains_key(&p) { continue; }
            // A fetch that failed (offline, needs a sign-in) is not tried again for the same while.
            { let mut t = self.git_tried.lock().unwrap(); if t.get(&p).is_some_and(|at| at.elapsed() < Duration::from_millis(FETCH_EVERY_MS)) { continue; } t.insert(p.clone(), Instant::now()); }
            if git::fetch(&p, true).is_ok() { self.git_refresh(&p); }
        }
    }

    fn git_refresh(&self, project: &str) {
        let s = self.git_status_of(project);
        let p = project.to_string();
        self.git_publish(move |m| { match s { Some(s) => { m.insert(p, s); } None => { m.remove(&p); } } });
    }

    /// What is running on this project's repo right now ("Pushing…"), for the popover.
    pub fn git_busy(&self, project: &str) -> Option<&'static str> { self.git_busy.lock().unwrap().get(project).copied() }

    /// Run one of the popover's actions on a project's repo, off the UI thread; the result comes back as a toast. One at a time per project.
    pub fn git_run(&self, project: &str, op: GitOp) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let label = match &op { GitOp::Fetch => "Fetching…", GitOp::Push => "Pushing…", GitOp::Pull => "Pulling…", GitOp::Merge => "Merging…", GitOp::Commit(_) => "Committing…" };
        { let mut b = self.git_busy.lock().unwrap(); if b.contains_key(project) { return; } b.insert(project.to_string(), label); }
        (self.repaint)();
        let (me, p) = (self.arc(), project.to_string());
        std::thread::spawn(move || {
            let r: Result<String, String> = match &op {
                GitOp::Fetch => git::fetch(&p, false).map(|_| "Fetched".into()),
                GitOp::Push => git::push(&p).map(|_| "Pushed".into()),
                GitOp::Pull => git::pull(&p).map(|_| "Pulled".into()),
                GitOp::Merge => git::merge(&p).map(|_| "Merged".into()),
                GitOp::Commit(msg) => git::commit_all(&p, msg).map(|l| format!("Committed {l}")),
            };
            me.git_busy.lock().unwrap().remove(&p);
            me.git_refresh(&p);
            match r { Ok(t) => me.toast(clip(&t, 120), false), Err(e) => me.toast(clip(&format!("git: {e}"), 300), true) }
        });
    }
}

/// How many of the files each chat touched are still uncommitted in its project's repo (chats with none are left out).
pub(super) fn uncommitted(sessions: &[SessionView], projects: &[Project], changes: &HashMap<String, ChatChanges>, git: &HashMap<String, git::Status>) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    if git.is_empty() { return out; }
    for s in sessions {
        let Some(ch) = changes.get(&s.session_id) else { continue };
        let Some(project) = project_key(projects, &s.cwd) else { continue };
        // A step's chat in its own worktree changed files in another checkout: the project's repo state says nothing about them.
        if chat_worktree(&project, &s.cwd, s.board_step).is_some() { continue; }
        let Some(g) = git.get(&project) else { continue };
        let n = ch.touched.iter().filter(|t| g.dirty(t)).count();
        if n > 0 { out.insert(s.session_id.clone(), n); }
    }
    out
}
