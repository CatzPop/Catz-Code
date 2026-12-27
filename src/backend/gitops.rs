//! Git line of the home tree (`git.rs`, mockups/git-designs.html #2): every project's branch / changed files / commits to push and pull,
//! refreshed by its own thread into `Snapshot.git`, plus the Git pane's actions (fetch, commit, push, pull, merge), each on its own thread
//! with a toast for the result. "Behind" is only known after a fetch: a repo with a remote is fetched quietly when its last fetch
//! (by anyone: FETCH_HEAD's time) is older than `FETCH_EVERY_MS`; never under PASSIVE. No lock here is held while git runs.
use super::*;
use crate::git;
use crate::util::{Stop, StopAt};

/// What the Git pane's buttons ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitOp { Fetch, Push, Pull, Merge, /** commit every change to tracked files and the new paths `new`; `out` = the untracked ones left unticked */ Commit { msg: String, new: Vec<String>, out: Vec<String> }, /** commit only these paths (`git::Status.files` form); `out` = the ones left unticked */ CommitPaths { msg: String, paths: Vec<String>, out: Vec<String> }, /** undo the last commit, keep its changes (never a pushed one) */ Undo,
    /** switch to this branch (`git::Branch.name`; `remote` = only on the remote, becomes a local one) */ Switch(String, bool), /** start a new branch here and switch to it */ NewBranch(String),
    /** merge branch `from` into `into` (in a side copy unless `into` is the current branch), push `into` after when `push` */ MergeInto { from: String, into: String, push: bool },
    /** this commit (`Commit` / `CommitPaths`), then push when it worked */ CommitPush(Box<GitOp>) }

/// What the Git pane shows beyond `git::Status`: per changed file its mark and line counts. `sig` = the status it was made for.
#[derive(Clone, Debug)]
pub struct GitDetail { pub sig: u64, pub at: Instant, pub info: HashMap<String, git::FileInfo> }
/// The diff of one file; `text` is None until the first read finishes (an older text stays while a newer one is read).
#[derive(Clone, Debug)]
pub struct GitDiff { pub sig: u64, pub at: Instant, pub text: Option<Arc<String>> }
struct Slot<T> { value: Option<T>, busy: bool, /** last asked for: `git_cache_trim` drops what the pane stopped asking for */ seen: Instant }
impl<T> Slot<T> {
    fn new(busy: bool) -> Self { Slot { value: None, busy, seen: Instant::now() } }
    fn done(v: T) -> Self { Slot { value: Some(v), busy: false, seen: Instant::now() } }
}
static DETAILS: std::sync::LazyLock<Mutex<HashMap<String, Slot<Arc<GitDetail>>>>> = std::sync::LazyLock::new(Default::default);
static DIFFS: std::sync::LazyLock<Mutex<HashMap<(String, String), Slot<GitDiff>>>> = std::sync::LazyLock::new(Default::default);
/// Commit-message drafts per project: `busy` while one is written, `value` = a finished one the pane hasn't taken yet.
static DRAFTS: std::sync::LazyLock<Mutex<HashMap<String, Slot<String>>>> = std::sync::LazyLock::new(Default::default);
/// What stops the push of the action that runs on a project's repo (`Backend::git_busy`), also of one that commits or merges first.
static PUSHES: std::sync::LazyLock<Mutex<HashMap<String, Arc<Stop>>>> = std::sync::LazyLock::new(Default::default);
/// The files that were new in a commit undone just now, per project, until the pane takes them (`git_undone_take`).
static UNDONE: std::sync::LazyLock<Mutex<HashMap<String, Vec<String>>>> = std::sync::LazyLock::new(Default::default);
/// The History tab's commits per project (`sig` = the status they were read for) and each commit's patch ((project, sha), never stale).
static LOGS: std::sync::LazyLock<Mutex<HashMap<String, Slot<(u64, Instant, Arc<Vec<git::Commit>>)>>>> = std::sync::LazyLock::new(Default::default);
static SHOWS: std::sync::LazyLock<Mutex<HashMap<(String, String), Slot<Arc<String>>>>> = std::sync::LazyLock::new(Default::default);
/// When the open Git pane last asked for a fresh status of its project (so the counts are seconds old, not the tick's 10-30 s).
static WATCHED: std::sync::LazyLock<Mutex<HashMap<String, Instant>>> = std::sync::LazyLock::new(Default::default);
/** The branch menu's branches per project (status sig, read time) and the merge card's previews ((project, from, into) -> sig, preview or error). */
static BRANCHES: std::sync::LazyLock<Mutex<HashMap<String, Slot<(u64, Instant, Arc<Vec<git::Branch>>)>>>> = std::sync::LazyLock::new(Default::default);
static PREVIEWS: std::sync::LazyLock<Mutex<HashMap<(String, String, String), Slot<(u64, Instant, Arc<Result<git::MergePreview, String>>)>>>> = std::sync::LazyLock::new(Default::default);
/// Does something keep git off in a folder where a board's checks run (`git_far_now`)? The last look per folder, and the folders a thread is at (`git_far`).
static FAR: std::sync::LazyLock<Mutex<(HashSet<String>, HashMap<String, FarLook>)>> = std::sync::LazyLock::new(Default::default);
/// `said`: what keeps git off (Some(None) = nothing). None = git has given no answer there yet, since `first`.
struct FarLook { said: Option<Option<git::Far>>, at: Instant, first: Instant }
/// So long after a first look without an answer a folder counts as not looked at. When a look that ends later has none either, nothing holds it (so where each takes until its time limit, that is a minute or two): git may never answer there (it isn't installed, say), and its checks would wait forever.
const FAR_GIVE_UP: Duration = Duration::from_secs(30);
/// How old such an answer may be before the folder is looked at again.
const FAR_EVERY: Duration = Duration::from_secs(5);
const WATCH_EVERY: Duration = Duration::from_secs(3);
/// What the Git pane read and hasn't asked for in this long is dropped (`git_cache_trim`): it is read again on its next look.
const CACHE_IDLE: Duration = Duration::from_secs(120);

fn sweep<K, T>(m: &Mutex<HashMap<K, Slot<T>>>) { m.lock().unwrap().retain(|_, s| s.busy || s.seen.elapsed() < CACHE_IDLE); }

/// Drop the Git pane's reads (details, diffs, logs, commit patches, branches, merge previews) of projects, files and commits it
/// hasn't asked for in `CACHE_IDLE`; the caps in each reader only bound one project's worth.
fn git_cache_trim() {
    sweep(&DETAILS); sweep(&DIFFS); sweep(&LOGS); sweep(&SHOWS); sweep(&BRANCHES); sweep(&PREVIEWS);
    WATCHED.lock().unwrap().retain(|_, t| t.elapsed() < CACHE_IDLE);
}
const LOG_LEN: usize = 60;

/// A project's `git_busy` entry, held by a board's merge: no action of the Git pane begins until it is dropped.
pub(super) struct GitHold<'a> { b: &'a Backend, project: String }
impl Drop for GitHold<'_> { fn drop(&mut self) { self.b.git_busy.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.project); self.b.wake(); } }
/// How long what the pane shows may be before it is read again (a file edited again changes no status, only its diff).
const DETAIL_MAX_AGE: Duration = Duration::from_secs(4);

/// What changes in a `Status` that makes the pane's file details stale.
pub fn status_sig(s: &git::Status) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&s.files, s.ahead, s.behind, &s.branch).hash(&mut h);
    h.finish()
}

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

    pub(super) fn git_status_of(&self, project: &str) -> Option<git::Status> {
        // Not trusted yet: no git, only the question (where there is a repo at all).
        let dir = std::path::Path::new(project);
        if crate::trust::check(dir).is_err() { let real = std::fs::canonicalize(dir).ok()?; return crate::trust::repo_of(&real).map(|r| git::Status { ask: true, branch: crate::util::git_branch(&real.to_string_lossy()).unwrap_or_default(), prefix: real.strip_prefix(r).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default(), ..Default::default() }); }
        if let Err(far) = git::far(dir) {
            // (It couldn't be told just now: what was known a moment ago stays.)
            if far.file.is_empty() { if let Some(s) = self.git_out.lock().unwrap().1.get(project).filter(|s| !s.ask) { return Some(s.clone()); } }
            return Some(git::Status { ask: true, far: Some(far), branch: crate::util::git_branch(project).unwrap_or_default(), ..Default::default() });
        }
        let repo = self.git_repo(project)?;
        if !PASSIVE.load(Ordering::Relaxed) { git::free_index(&repo.own); }
        let mut s = git::status(project, &repo);
        if let Some(s) = &mut s { if s.files.iter().any(|f| f.ends_with('/')) { let touched = { let snap = self.snapshot.read().unwrap(); chat_files(&snap, project) }; git::split_folders(project, s, &touched); } }
        if s.is_none() { self.git_repos.lock().unwrap().remove(project); }
        s
    }

    /// What keeps git off in each of these folders, where boards' checks run (None = nothing); one that nobody has looked at yet, or where git gave no answer yet, isn't in it. By the last look: the look itself walks
    /// folders and runs git, so a thread does that, one for each folder (a slow disk holds up its own checks only), and wakes the state thread when it changes something.
    pub(super) fn git_far(&self, dirs: &HashSet<String>) -> HashMap<String, Option<git::Far>> {
        let mut g = FAR.lock().unwrap();
        let known = far_known(&mut g.1, dirs);
        let due: Vec<String> = dirs.iter().filter(|p| !g.0.contains(*p) && g.1.get(*p).is_none_or(|a| a.at.elapsed() >= FAR_EVERY)).cloned().collect();
        struct Over(String); impl Drop for Over { fn drop(&mut self) { FAR.lock().unwrap_or_else(|e| e.into_inner()).0.remove(&self.0); } }
        for p in due {
            g.0.insert(p.clone());
            let (me, was) = (self.arc(), g.1.get(&p).and_then(|a| a.said.clone()));
            std::thread::spawn(move || { let p = Over(p); if was != git_far_now(&p.0) { me.poke(); } });
        }
        known
    }

    /// Refresh every project's git state, then fetch the repos whose remote hasn't been looked at for a while. Own thread: runs git.
    pub(super) fn git_tick(&self) {
        git_cache_trim();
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

    pub(super) fn git_refresh(&self, project: &str) {
        let s = self.git_status_of(project);
        let p = project.to_string();
        self.git_publish(move |m| { match s { Some(s) => { m.insert(p, s); } None => { m.remove(&p); } } });
    }

    /// "I trust this folder", in the Git pane or on the board (a folder without git, a repo in a step's worktree): git and the board's checks run in `folder` from now on (only the checks where git can never run, `trust::NEVER`), which is the project's own or that of a repo inside it or inside a worktree of it. Only that
    /// click may call this (`trust`).
    pub fn trust_folder(&self, project: &str, folder: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (me, p, f) = (self.arc(), project.to_string(), folder.to_string());
        std::thread::spawn(move || match crate::trust::grant(&f) { Ok(()) => { git::look_again(); far_again(&p); me.git_repos.lock().unwrap().remove(&p); me.git_refresh(&p); me.wake(); } Err(e) => me.toast(e, true) });
    }

    /// Is `st`, from the snapshot a pane draws, the last status read? The snapshot is made a moment after it.
    pub fn git_drawn(&self, project: &str, st: &git::Status) -> bool { self.git_out.lock().unwrap().1.get(project) == Some(st) }

    /// What is running on this project's repo right now ("Pushing…"), for the Git pane; see `busy_say`.
    pub fn git_busy(&self, project: &str) -> Option<&'static str> {
        let (label, since) = *self.git_busy.lock().unwrap().get(project)?;
        Some(match push_at(project) {
            StopAt::Before => busy_say(label, since.elapsed()),
            StopAt::Runs(since) => busy_say("Pushing…", since.elapsed()),
            StopAt::Asked => "Stopping the push…",
            StopAt::Over => "Pushing…",
        })
    }
    /// A commit runs there, or the push that goes with it.
    pub fn git_commits(&self, project: &str) -> bool { self.git_busy.lock().unwrap().get(project).is_some_and(|b| b.0 == "Committing…") }
    /// A push runs there that the user may want to stop. Not in its first moments: the button would come where "Push" was, under a double click.
    pub fn git_can_stop(&self, project: &str) -> bool { matches!(push_at(project), StopAt::Runs(since) if since.elapsed() > Duration::from_secs(2)) }
    /// Stop that push (`git::push`); `git_run` says how it went.
    pub fn git_stop_push(&self, project: &str) { if PUSHES.lock().unwrap().get(project).is_some_and(|s| s.ask()) { self.wake(); } }

    /// The Git pane's per-file marks and line counts for a project (the last read; None until the first one is done). Starts a new read
    /// on a thread when the changed files differ from the last read or it is older than `DETAIL_MAX_AGE`. Call every frame the pane is open.
    pub fn git_detail(&self, project: &str, st: &git::Status) -> Option<Arc<GitDetail>> {
        let sig = status_sig(st);
        let (have, start) = {
            let mut m = DETAILS.lock().unwrap();
            let slot = m.entry(project.to_string()).or_insert(Slot::new(false));
            slot.seen = Instant::now();
            let stale = slot.value.as_ref().is_none_or(|d| d.sig != sig || d.at.elapsed() > DETAIL_MAX_AGE);
            let start = stale && !slot.busy && !PASSIVE.load(Ordering::Relaxed);
            if start { slot.busy = true; }
            (slot.value.clone(), start)
        };
        if start {
            let (me, p, files) = (self.arc(), project.to_string(), st.files.clone());
            std::thread::spawn(move || {
                let info = git::details(&p, &files);
                { let mut m = DETAILS.lock().unwrap(); m.insert(p, Slot::done(Arc::new(GitDetail { sig, at: Instant::now(), info }))); }
                me.wake();
            });
        }
        have
    }

    /// The diff text of one changed file (`path` from `Status.files`), read on a thread like `git_detail`. Shows the older text while a newer one is read.
    pub fn git_file_diff(&self, project: &str, path: &str, st: &git::Status) -> Option<Arc<String>> {
        let sig = status_sig(st);
        let key = (project.to_string(), path.to_string());
        let (have, start) = {
            let mut m = DIFFS.lock().unwrap();
            if m.len() > 12 && !m.contains_key(&key) { m.retain(|(p, _), _| p == project); if m.len() > 12 { m.clear(); } }
            let slot = m.entry(key.clone()).or_insert(Slot::new(false));
            slot.seen = Instant::now();
            let stale = slot.value.as_ref().is_none_or(|d| d.sig != sig || d.at.elapsed() > DETAIL_MAX_AGE);
            let start = stale && !slot.busy && !PASSIVE.load(Ordering::Relaxed);
            if start { slot.busy = true; }
            (slot.value.as_ref().and_then(|d| d.text.clone()), start)
        };
        if start {
            let (me, files) = (self.arc(), st.files.clone());
            std::thread::spawn(move || {
                let text = git::diff_in_list(&key.0, &key.1, &files);
                DIFFS.lock().unwrap().insert(key, Slot::done(GitDiff { sig, at: Instant::now(), text: Some(Arc::new(text)) }));
                me.wake();
            });
        }
        have
    }

    /// The open Git pane calls this every frame: re-reads its project's status on a thread at most every `WATCH_EVERY`.
    pub fn git_watch(&self, project: &str) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        { let mut w = WATCHED.lock().unwrap(); if w.get(project).is_some_and(|t| t.elapsed() < WATCH_EVERY) { return; } w.insert(project.to_string(), Instant::now()); }
        if self.git_busy.lock().unwrap().contains_key(project) { return; }
        let (me, p) = (self.arc(), project.to_string());
        std::thread::spawn(move || me.git_refresh(&p));
    }

    /// The History tab's last commits of a project (None until the first read). Re-read on a thread when the status changed or after 15 s.
    pub fn git_log(&self, project: &str, st: &git::Status) -> Option<Arc<Vec<git::Commit>>> {
        let sig = status_sig(st);
        let (have, start) = {
            let mut m = LOGS.lock().unwrap();
            let slot = m.entry(project.to_string()).or_insert(Slot::new(false));
            slot.seen = Instant::now();
            let stale = slot.value.as_ref().is_none_or(|(s, at, _)| *s != sig || at.elapsed() > Duration::from_secs(15));
            let start = stale && !slot.busy && !PASSIVE.load(Ordering::Relaxed);
            if start { slot.busy = true; }
            (slot.value.as_ref().map(|v| v.2.clone()), start)
        };
        if start {
            let (me, p, up) = (self.arc(), project.to_string(), st.upstream);
            std::thread::spawn(move || {
                let v = git::log(&p, LOG_LEN, up);
                LOGS.lock().unwrap().insert(p, Slot::done((sig, Instant::now(), Arc::new(v))));
                me.wake();
            });
        }
        have
    }

    /// The project's branches for the branch menu and merge card (None until the first read). Re-read when the status changed or after 15 s.
    pub fn git_branches(&self, project: &str, st: &git::Status) -> Option<Arc<Vec<git::Branch>>> {
        let sig = status_sig(st);
        let (have, start) = {
            let mut m = BRANCHES.lock().unwrap();
            let slot = m.entry(project.to_string()).or_insert(Slot::new(false));
            slot.seen = Instant::now();
            let stale = slot.value.as_ref().is_none_or(|(s, at, _)| *s != sig || at.elapsed() > Duration::from_secs(15));
            let start = stale && !slot.busy && !PASSIVE.load(Ordering::Relaxed);
            if start { slot.busy = true; }
            (slot.value.as_ref().map(|v| v.2.clone()), start)
        };
        if start {
            let (me, p) = (self.arc(), project.to_string());
            std::thread::spawn(move || {
                let v = git::branches(&p);
                BRANCHES.lock().unwrap().insert(p, Slot::done((sig, Instant::now(), Arc::new(v))));
                me.wake();
            });
        }
        have
    }

    /// What merging `from` into `into` would bring (the merge card), read on a thread; re-read when the status changed or after 15 s.
    pub fn git_merge_preview(&self, project: &str, from: &str, into: &str, st: &git::Status) -> Option<Arc<Result<git::MergePreview, String>>> {
        let sig = status_sig(st);
        let key = (project.to_string(), from.to_string(), into.to_string());
        let (have, start) = {
            let mut m = PREVIEWS.lock().unwrap();
            if m.len() > 12 && !m.contains_key(&key) { m.clear(); }
            let slot = m.entry(key.clone()).or_insert(Slot::new(false));
            slot.seen = Instant::now();
            let stale = slot.value.as_ref().is_none_or(|(s, at, _)| *s != sig || at.elapsed() > Duration::from_secs(15));
            let start = stale && !slot.busy && !PASSIVE.load(Ordering::Relaxed);
            if start { slot.busy = true; }
            (slot.value.as_ref().map(|v| v.2.clone()), start)
        };
        if start {
            let me = self.arc();
            std::thread::spawn(move || {
                let r = git::merge_preview(&key.0, &key.1, &key.2, 8);
                PREVIEWS.lock().unwrap().insert(key, Slot::done((sig, Instant::now(), Arc::new(r))));
                me.wake();
            });
        }
        have
    }

    /// The patch of one commit (read once on a thread; a commit never changes).
    pub fn git_show(&self, project: &str, sha: &str) -> Option<Arc<String>> {
        let key = (project.to_string(), sha.to_string());
        let start = {
            let mut m = SHOWS.lock().unwrap();
            if let Some(s) = m.get_mut(&key) { s.seen = Instant::now(); return s.value.clone(); }
            if m.len() > 24 { m.clear(); }
            let start = !PASSIVE.load(Ordering::Relaxed);
            m.insert(key.clone(), Slot::new(start));
            start
        };
        if start {
            let me = self.arc();
            std::thread::spawn(move || {
                let t = git::show(&key.0, &key.1);
                SHOWS.lock().unwrap().insert(key, Slot::done(Arc::new(t)));
                me.wake();
            });
        }
        None
    }

    /// "Draft": write a commit subject for `paths` (some of `files`, the pane's whole list) from their diff, on a thread, with one Haiku call on the API key.
    /// The pane picks it up with `git_draft_take`. Nothing is committed here.
    pub fn git_draft(&self, project: &str, paths: Vec<String>, files: Vec<String>) {
        if PASSIVE.load(Ordering::Relaxed) || paths.is_empty() { return; }
        { let mut m = DRAFTS.lock().unwrap(); let s = m.entry(project.to_string()).or_insert(Slot::new(false)); if s.busy { return; } s.busy = true; s.value = None; }
        self.wake();
        let (me, p) = (self.arc(), project.to_string());
        std::thread::spawn(move || {
            let res = if !extras_on() { Err("Drafts need a saved API key with background jobs set to \"API key\" (and room under the monthly cap)".to_string()) } else {
                let (diff, subjects) = git::draft_material(&p, &paths, &files, DRAFT_MAX_CHARS);
                ask_commit(&commit_question(&diff, &subjects))
            };
            let mut m = DRAFTS.lock().unwrap();
            match res { Ok(t) => { m.insert(p, Slot::done(t)); } Err(e) => { m.remove(&p); drop(m); me.toast(e, true); } }
            me.wake();
        });
    }
    /// A draft is being written for this project.
    pub fn git_draft_busy(&self, project: &str) -> bool { DRAFTS.lock().unwrap().get(project).is_some_and(|s| s.busy) }
    /// The finished draft, handed over once.
    pub fn git_draft_take(&self, project: &str) -> Option<String> { DRAFTS.lock().unwrap().get_mut(project).and_then(|s| s.value.take()) }

    /// The files that were new in the commit undone just now (as in `git::Status.files`), handed over once.
    pub fn git_undone_take(&self, project: &str) -> Option<Vec<String>> { UNDONE.lock().unwrap().remove(project) }

    /// Take the project's `git_busy` entry. `Err` = what has it now.
    fn git_take(&self, project: &str, label: &'static str) -> Result<(), &'static str> {
        { let mut b = self.git_busy.lock().unwrap(); if let Some(has) = b.get(project) { return Err(has.0); } b.insert(project.to_string(), (label, Instant::now())); }
        self.wake();
        Ok(())
    }
    /// The same for a board's merge, until the hold is dropped.
    pub(super) fn git_hold(&self, project: &str) -> Option<GitHold<'_>> { self.git_take(project, "Merging…").ok().map(|_| GitHold { b: self, project: project.to_string() }) }

    /// Run one of the Git pane's actions on a project's repo, off the UI thread; the result comes back as a toast. One at a time per project, a board's merge counted
    /// (`git_hold`): one that is refused says so ("Push" on Home doesn't show that git is at work). True = it was begun.
    pub fn git_run(&self, project: &str, op: GitOp) -> bool {
        if PASSIVE.load(Ordering::Relaxed) { return false; }
        let label = match &op { GitOp::Fetch => "Fetching…", GitOp::Push => "Pushing…", GitOp::Pull => "Pulling…", GitOp::Merge => "Merging…", GitOp::Commit { .. } | GitOp::CommitPaths { .. } | GitOp::CommitPush(_) => "Committing…", GitOp::Undo => "Undoing…", GitOp::Switch(..) => "Switching…", GitOp::NewBranch(_) => "Making the branch…", GitOp::MergeInto { .. } => "Merging…" };
        if let Err(has) = self.git_take(project, label) { self.toast(format!("Git is still at work in this project ({has}). Try again when it is done"), false); return false; }
        let (me, p) = (self.arc(), project.to_string());
        std::thread::spawn(move || me.git_work(&p, &op));
        true
    }
    /// `git_run`'s thread.
    fn git_work(&self, p: &str, op: &GitOp) {
        let stop = Arc::new(Stop::default());
        PUSHES.lock().unwrap().insert(p.to_string(), stop.clone());
        let since = std::time::SystemTime::now();
        let mut r = git_exec(self, p, op, &stop);
        if stop.at() == StopAt::Asked {
            // (Else "Push" is back where "Stop" was, under a double click.)
            std::thread::sleep(Duration::from_secs(1));
            // A git its hook ran can't clean up when it is ended. It can as well be another git's that runs now: only said.
            if let Err(e) = &mut r && e.contains(git::STOPPED) && let Some(l) = locks_left(std::path::Path::new(p), since) { e.push_str(&format!(". It may have left {l}: delete that if git complains about it")); }
        }
        self.git_refresh(p); // (first: the pane waits until it draws this list, `git_drawn`)
        PUSHES.lock().unwrap().remove(p); // (before the next action can put its own there)
        self.git_busy.lock().unwrap().remove(p);
        self.wake();
        match r { Ok(t) => self.toast(clip(&t, 200), false), Err(e) => self.toast(clip(&format!("git: {e}"), if e.contains(git::STOPPED) { 500 } else { 300 }), !e.contains(git::STOPPED)) } // (more: the locks come last)
    }
}
/// The locks in the git folder of the repo `p` is in that were written since then, as "a.lock, b.lock in <folder>". None = there are none.
/// On the index and the settings, and on a branch, which can be in a folder of its own (`refs/heads/x/y.lock`). A worktree has its own index and HEAD: the main checkout's are another git's.
fn locks_left(p: &std::path::Path, since: std::time::SystemTime) -> Option<String> {
    fn look(dir: &std::path::Path, deep: bool, since: std::time::SystemTime, out: &mut Vec<PathBuf>) {
        for f in fs::read_dir(dir).into_iter().flatten().flatten() {
            // (A link counts as neither: nothing outside is looked at.)
            let (at, Ok(kind)) = (f.path(), f.file_type()) else { continue };
            if kind.is_dir() { if deep { look(&at, true, since, out); } }
            else if kind.is_file() && at.extension().is_some_and(|x| x == "lock") && f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t >= since) { out.push(at); }
        }
    }
    let all = crate::trust::common(p)?;
    let own = git::own_dir(crate::trust::repo_of(p)?).and_then(|d| fs::canonicalize(d).ok()).filter(|d| *d != all);
    let mut v = vec![];
    look(&all, false, since, &mut v);
    if own.is_some() { v.retain(|l| ["config.lock", "packed-refs.lock", "shallow.lock"].iter().any(|n| l.ends_with(n))); }
    if let Some(d) = &own { look(d, false, since, &mut v); }
    for d in own.iter().chain([&all]) { for refs in ["refs", "reftable"] { look(&d.join(refs), true, since, &mut v); } }
    let names: Vec<String> = v.iter().map(|l| l.strip_prefix(&all).unwrap_or(l).to_string_lossy().replace('\\', "/")).collect();
    // (A toast is short.)
    let more = if names.len() > 2 { format!(" and {} more", names.len() - 2) } else { String::new() };
    (!names.is_empty()).then(|| format!("{}{more} in {}", names[..names.len().min(2)].join(", "), crate::trust::plain(&all).display()))
}
fn push_at(project: &str) -> StopAt { PUSHES.lock().unwrap().get(project).map_or(StopAt::Before, |s| s.at()) }

/// The answers there are for these folders, and only what is still of use stays in `looks`.
fn far_known(looks: &mut HashMap<String, FarLook>, dirs: &HashSet<String>) -> HashMap<String, Option<git::Far>> {
    // (An answer nobody kept up to date, on the worktree of a step that was through, says nothing when that step is checked again. Where git gave none, the time since the
    // first look stays for a while: the user asks again for the check of a step on "to do", whose worktree nobody else looks at, and that has to come to `FAR_GIVE_UP`.)
    looks.retain(|p, a| dirs.contains(p) || a.at.elapsed() < if a.said.is_none() { 10 * FAR_GIVE_UP } else { FAR_EVERY });
    dirs.iter().filter_map(|p| Some((p.clone(), looks.get(p)?.said.clone()?))).collect()
}
/// The next look at `project` and the worktrees in it comes at once. What was found stands until then: another step's check still waits for its own yes, and its notice stays where it is.
fn far_again(project: &str) {
    let Some(old) = Instant::now().checked_sub(FAR_EVERY) else { return };
    for (_, a) in FAR.lock().unwrap().1.iter_mut().filter(|(d, _)| std::path::Path::new(d).starts_with(project)) { a.at = old; }
}
/// Look now whether something keeps git off in `folder`, a trusted project or the worktree of a step in one, and keep the answer for `Backend::git_far`:
/// what, or Some(None) = nothing. None = git gave no answer, and there is none from before: as if nobody had looked yet (`FAR_GIVE_UP`). It waits for git: not on the state thread.
pub(super) fn git_far_now(folder: &str) -> Option<Option<git::Far>> {
    let dir = std::path::Path::new(folder);
    // (The `.git` file of a worktree can be another one by now, and that one nobody trusts.)
    let r = if crate::trust::check(dir).is_err() { Ok(crate::trust::asks(dir).then(|| git::Far::say(format!("Git is off in {folder}: its .git file doesn't lead to this project's repo any more")))) }
        else { match git::far(dir) { Ok(()) => Ok(None), Err(f) if f.file.is_empty() => Err(()), Err(f) => Ok(Some(f.alone())) } };
    // (A repo that a junction in here leads to lies somewhere else, in the project say: a yes would count for that place, not for this copy. So none is offered.)
    let real = |p: &std::path::Path| fs::canonicalize(p).ok();
    let r = r.map(|f| f.map(|mut f| { if !f.repo.is_empty() && !real(std::path::Path::new(&f.repo)).zip(real(dir)).is_some_and(|(r, d)| r.starts_with(d)) { f.repo.clear(); } f }));
    let mut g = FAR.lock().unwrap();
    let (now, was) = (Instant::now(), g.1.get(folder));
    let first = was.filter(|a| a.said.is_none()).map_or(now, |a| a.first);
    let said = r.ok().or_else(|| was.and_then(|a| a.said.clone())).or_else(|| (now - first >= FAR_GIVE_UP).then_some(None));
    g.1.insert(folder.to_string(), FarLook { said: said.clone(), at: now, first });
    said
}

/// A commit, a merge or a push waits for the user's hooks without a limit (`git::NO_LIMIT`): one that takes long says what it may be waiting for.
pub fn busy_say(label: &'static str, since: Duration) -> &'static str {
    if since < Duration::from_secs(20) { return label; }
    match label {
        "Committing…" => "Committing… (a git hook may still be running)",
        "Merging…" => "Merging… (a git hook may still be running)",
        "Pulling…" => "Pulling… (a git hook may still be running)",
        "Pushing…" => "Pushing… (a git hook may still be running)",
        l => l,
    }
}

/// Run one of the Git pane's actions (on a backend thread). Ok = the toast's text. `stop` is for its push.
fn git_exec(me: &Backend, p: &str, op: &GitOp, stop: &Stop) -> Result<String, String> {
    match op {
        GitOp::Fetch => git::fetch(p, false).map(|_| "Fetched".into()),
        GitOp::Push => git::push(p, stop).map(|_| "Pushed".into()),
        GitOp::Pull => git::pull(p).map(|_| "Pulled".into()),
        GitOp::Merge => git::merge(p).map(|_| "Merged".into()),
        GitOp::Commit { msg, new, out } => git::commit_tracked(p, msg, new, out).map(|l| format!("Committed {l}")),
        GitOp::CommitPaths { msg, paths, out } => git::commit_paths(p, msg, paths, out).map(|l| format!("Committed {l}")),
        GitOp::CommitPush(c) => { let done = git_exec(me, p, c, stop)?; git::push(p, stop).map(|_| format!("{done} and pushed it")).map_err(|e| format!("{done}, but {}", git::push_failed(&e))) }
        GitOp::Switch(name, remote) => git::switch(p, name, *remote).map(|_| format!("Switched to {}", if *remote { name.split_once('/').map_or(name.as_str(), |x| x.1) } else { name })),
        GitOp::NewBranch(name) => git::new_branch(p, name).map(|_| format!("Made branch {} and switched to it", name.trim())),
        GitOp::MergeInto { from, into, push } => { let cur = me.git_out.lock().unwrap().1.get(p).map(|s| s.branch.clone()).unwrap_or_default(); git::merge_branch(p, from, into, &cur, push.then_some(stop)) }
        GitOp::Undo => { let up = me.git_out.lock().unwrap().1.get(p).is_none_or(|s| s.upstream); git::undo_last(p, up).map(|(s, new)| { UNDONE.lock().unwrap().insert(p.to_string(), new); format!("Undid \"{s}\"; its changes are back in the list") }) }
    }
}

/// Every path the chats that work in `project`'s folder touched or edited (relative to it, any case; others are left out).
fn chat_files(snap: &Snapshot, project: &str) -> Vec<String> {
    let mut out = vec![];
    for s in &snap.sessions {
        if project_key(&snap.projects, &s.cwd).as_deref() != Some(project) || chat_worktree(project, &s.cwd, s.board_step).is_some() { continue; }
        if let Some(c) = snap.changes.get(&s.session_id) { out.extend(c.touched.iter().cloned()); }
        for e in snap.code.get(&s.session_id).into_iter().flat_map(|v| v.iter()) { out.push(crate::code::short_path(&e.path, project)); }
    }
    out.retain(|p| !p.starts_with('/') && !p.contains(':'));
    out.sort(); out.dedup();
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::{in_the_hook, never_went_out, slow_push_repo};

    /// What a stopped push names: only new locks, also those on a branch, and in a worktree its own and the repo's.
    #[test]
    fn locks_that_were_left_are_named() {
        let base = std::env::temp_dir().join(format!("catz-locks-{}", crate::util::new_uuid()));
        let (dir, wt) = (base.join("main"), base.join("side"));
        let g = dir.join(".git");
        for d in ["refs/heads/feat", "refs/remotes/origin", "worktrees/side", "objects/x"] { fs::create_dir_all(g.join(d)).unwrap(); }
        fs::create_dir_all(dir.join("sub")).unwrap(); fs::create_dir_all(&wt).unwrap();
        fs::write(wt.join(".git"), format!("gitdir: {}\n", g.join("worktrees/side").to_string_lossy().replace('\\', "/"))).unwrap();
        fs::write(g.join("worktrees/side/commondir"), "../..\n").unwrap();
        let put = |f: &str, age: u64| { let f = fs::File::create(g.join(f)).unwrap(); f.set_modified(std::time::SystemTime::now() - Duration::from_secs(age)).unwrap(); };
        let since = std::time::SystemTime::now() - Duration::from_secs(60);
        let at = crate::trust::plain(&fs::canonicalize(&g).unwrap()).display().to_string();
        let left = |p: &std::path::Path| locks_left(p, since).map(|l| l.strip_suffix(&format!(" in {at}")).unwrap_or_else(|| panic!("{l}")).to_string());
        for f in ["index.lock", "refs/heads/old.lock"] { put(f, 600); }
        for f in ["refs/heads/main", "objects/x/y.lock"] { put(f, 0); }
        assert_eq!(left(&dir), None);
        put("refs/heads/feat/one.lock", 0);
        assert_eq!((left(&dir), left(&dir.join("sub")), left(&wt)), (Some("refs/heads/feat/one.lock".into()), Some("refs/heads/feat/one.lock".into()), Some("refs/heads/feat/one.lock".into())));
        put("worktrees/side/index.lock", 0);
        assert_eq!((left(&dir).unwrap(), left(&wt).unwrap()), ("refs/heads/feat/one.lock".into(), "worktrees/side/index.lock, refs/heads/feat/one.lock".into()));
        for f in ["index.lock", "HEAD.lock"] { put(f, 0); }
        assert_eq!(left(&wt).unwrap(), "worktrees/side/index.lock, refs/heads/feat/one.lock", "the main checkout's are another git's");
        put("packed-refs.lock", 0);
        assert!(left(&wt).unwrap().starts_with("packed-refs.lock, worktrees/side/index.lock and 1 more"));
        assert!(left(&dir).unwrap().ends_with(" and 2 more"));
        let _ = fs::remove_dir_all(&base);
    }

    /// Git gives no answer at the first look at a folder: nobody has looked there yet, so its checks wait. Not forever, and an answer from before stands.
    #[test]
    fn a_folder_git_said_nothing_about_isnt_looked_at_yet() {
        let dir = std::env::temp_dir().join(format!("catz-unlooked-{}", crate::util::new_uuid()));
        fs::create_dir_all(&dir).unwrap(); git::by_hand(&dir, &["init", "-q"]);
        // (With a `commondir` only git can say which folder it takes.)
        fs::write(dir.join(".git/commondir"), ".\n").unwrap();
        let d = dir.to_string_lossy().into_owned();
        let no_answer = || git::without_git(|| git_far_now(&d));
        let ago = |secs: u64| { let mut g = FAR.lock().unwrap(); let a = g.1.get_mut(&d).unwrap(); a.first = Instant::now().checked_sub(Duration::from_secs(secs)).unwrap(); };
        assert!(no_answer().is_none() && no_answer().is_none());
        ago(20); assert!(no_answer().is_none(), "counted from the first look");
        ago(31); assert_eq!(no_answer(), Some(None), "it doesn't wait forever");
        FAR.lock().unwrap().1.remove(&d);
        assert!(no_answer().is_none()); assert_eq!(git_far_now(&d), Some(None));
        ago(0); assert_eq!(no_answer(), Some(None), "the answer from before stands");
        fs::create_dir(dir.join("got")).unwrap(); fs::write(dir.join("got/.git"), "gitdir: //./C:/nowhere\n").unwrap();
        for f in [git_far_now(&d), no_answer()] { assert!(f.flatten().is_some_and(|f| f.file.ends_with("got\\.git"))); }
        let _ = fs::remove_dir_all(&dir);
    }

    /// The board takes a folder without an answer for one nobody has looked at, and the time since its first look outlasts the user's next click.
    #[test]
    fn a_folder_without_an_answer_isnt_known_and_keeps_its_first_look() {
        let at = |secs: u64| Instant::now().checked_sub(Duration::from_secs(secs)).unwrap();
        let look = |said: Option<Option<git::Far>>, secs: u64| FarLook { said, at: at(secs), first: at(secs) };
        let mut m: HashMap<String, FarLook> = [("none", look(None, 8)), ("clear", look(Some(None), 8)), ("held", look(Some(Some(git::Far::say("x"))), 8)), ("todo", look(None, 40)), ("old", look(Some(None), 8)), ("long ago", look(None, 400))].map(|(p, l)| (p.to_string(), l)).into();
        let known = far_known(&mut m, &["none", "clear", "held", "new"].map(String::from).into());
        assert_eq!(known, HashMap::from([("clear".to_string(), None), ("held".to_string(), Some(git::Far::say("x")))]));
        let mut left: Vec<&str> = m.keys().map(|k| k.as_str()).collect(); left.sort();
        assert_eq!(left, ["clear", "held", "none", "todo"]);
    }

    /// The Git pane's Stop, while the push hangs in its hook: the pane is free again, and nothing went out. The same for a push after a commit,
    /// whose own part can't be stopped. In a process of its own, with an empty home: the backend reads and writes the user's folders.
    #[test]
    fn the_git_pane_is_free_after_a_stopped_push() {
        use std::os::windows::process::CommandExt;
        let home = std::env::temp_dir().join(format!("catz-push-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "backend::gitops::tests::pushes_in_a_home_of_their_own", "--ignored", "--nocapture"])
            .env("CATZ_PUSH_HOME", &home).env("USERPROFILE", &home).env("CLAUDE_BIN", home.join("no-claude.exe")).creation_flags(crate::util::CREATE_NO_WINDOW).output().unwrap();
        let _ = fs::remove_dir_all(&home);
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && text.contains("1 passed") && text.contains("both pushes: ok"), "{text}");
    }

    #[test]
    #[ignore = "started by the_git_pane_is_free_after_a_stopped_push, with a home of its own"]
    fn pushes_in_a_home_of_their_own() {
        let Some(home) = std::env::var_os("CATZ_PUSH_HOME").map(PathBuf::from) else { return };
        assert_eq!(crate::util::home(), home);
        let b = Backend::new(Arc::new(|| {}));
        let one = |commit: bool| {
            let (base, dir, d) = slow_push_repo(if commit { "pane-stop-commit" } else { "pane-stop" });
            let op = if commit {
                fs::write(dir.join("b.rs"), "b\n").unwrap();
                GitOp::CommitPush(Box::new(GitOp::Commit { msg: "two".into(), new: vec!["b.rs".into()], out: vec![] }))
            } else { GitOp::Push };
            b.git_stop_push(&d);
            let label = if commit { "Committing…" } else { "Pushing…" };
            b.git_busy.lock().unwrap().insert(d.clone(), (label, Instant::now()));
            assert!(b.git_busy(&d) == Some(label) && !b.git_can_stop(&d));
            std::thread::scope(|s| {
                let t = s.spawn(|| git::through_wrapper(|| b.git_work(&d, &op)));
                in_the_hook(&dir);
                assert!(b.git_busy(&d).is_some_and(|l| l.starts_with("Pushing…")) && b.git_commits(&d) == commit, "{:?}", b.git_busy(&d));
                while !b.git_can_stop(&d) { assert!(!t.is_finished()); std::thread::sleep(Duration::from_millis(50)); }
                if !commit { fs::write(dir.join(".git/index.lock"), "").unwrap(); }
                b.git_stop_push(&d);
                assert_eq!((b.git_can_stop(&d), b.git_busy(&d).is_none_or(|l| l == "Stopping the push…")), (false, true));
            });
            assert!(b.git_busy(&d).is_none() && !b.git_can_stop(&d) && !PUSHES.lock().unwrap().contains_key(&d));
            let said: Vec<(String, bool)> = b.toasts.lock().unwrap().iter().map(|t| (t.text.clone(), t.error)).collect();
            assert!(said.iter().any(|(t, bad)| t.contains(git::STOPPED) && t.contains("Committed ") == commit && t.contains("index.lock") != commit && !bad), "{said:?}");
            never_went_out(&base, &dir);
            let _ = fs::remove_dir_all(&base);
        };
        std::thread::scope(|s| { s.spawn(|| one(false)); s.spawn(|| one(true)); });
        println!("both pushes: ok");
    }
}
