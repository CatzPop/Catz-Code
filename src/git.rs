//! Git state of a project folder for the home tree's git line (mockups/git-designs.html #2): branch, changed files, commits to push / pull.
//! `parse` is pure; everything else runs git and waits: backend threads only, never the UI thread. Every call hides its console window and
//! has a timeout. Reading never takes `index.lock` (`--no-optional-locks`), so it can't make a chat's own git command fail.
//! The background calls (`silent`) can't ask for a password in any way; the ones the user clicked may show git's own sign-in window.
use std::path::{Path, PathBuf};
use std::process::Command;

/// What `git status` says about one repo. `files` are repo-root-relative, lower case, `/`; an untracked folder is one entry ending in `/`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Status {
    /// Branch name, or "detached".
    pub branch: String,
    /// The branch tracks a remote branch (false = nothing to push to or pull from).
    pub upstream: bool,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<String>,
    /// Files with merge conflicts (also in `files`).
    pub conflicts: u32,
    /// When the remote was last fetched (ms since the epoch, from FETCH_HEAD; 0 = never / unknown).
    pub fetched: u64,
    /// The project folder inside the repo ("" = the repo root; else lower case, ending in `/`).
    pub prefix: String,
}
impl Status {
    pub fn changed(&self) -> usize { self.files.len() }
    pub fn diverged(&self) -> bool { self.ahead > 0 && self.behind > 0 }
    #[cfg(test)] pub fn clean(&self) -> bool { self.files.is_empty() && self.ahead == 0 && self.behind == 0 }
    /// Is this project-relative path (lower case, `/`) among the changed files?
    pub fn dirty(&self, rel: &str) -> bool {
        let full = format!("{}{}", self.prefix, rel);
        self.files.iter().any(|f| *f == full || (f.ends_with('/') && full.starts_with(f.as_str())))
    }
}

/// Where a folder's repo keeps its data: the shared git dir (FETCH_HEAD lives there, also for worktrees) and the folder's path inside the repo.
#[derive(Clone, Debug, PartialEq)]
pub struct Repo { pub common: PathBuf, pub prefix: String }

/// Parse `git status --porcelain=v2 --branch -z`.
pub fn parse(out: &str) -> Status {
    let mut s = Status::default();
    let mut it = out.split('\0');
    let norm = |p: &str| p.replace('\\', "/").to_lowercase();
    while let Some(rec) = it.next() {
        if let Some(h) = rec.strip_prefix("# branch.head ") { s.branch = if h == "(detached)" { "detached".into() } else { h.into() }; }
        else if rec.starts_with("# branch.upstream ") { s.upstream = true; }
        else if let Some(ab) = rec.strip_prefix("# branch.ab ") {
            for p in ab.split(' ') { if let Some(n) = p.strip_prefix('+') { s.ahead = n.parse().unwrap_or(0); } else if let Some(n) = p.strip_prefix('-') { s.behind = n.parse().unwrap_or(0); } }
        }
        else if let Some(p) = rec.strip_prefix("? ") { s.files.push(norm(p)); }
        else if rec.starts_with("1 ") { if let Some(p) = rec.splitn(9, ' ').nth(8) { s.files.push(norm(p)); } }
        else if rec.starts_with("2 ") { if let Some(p) = rec.splitn(10, ' ').nth(9) { s.files.push(norm(p)); } it.next(); } // a rename: the old path is the next record
        else if rec.starts_with("u ") { s.conflicts += 1; if let Some(p) = rec.splitn(11, ' ').nth(10) { s.files.push(norm(p)); } }
    }
    s
}

fn git(dir: &str, silent: bool) -> Command {
    let mut c = Command::new("git");
    #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
    c.arg("-C").arg(dir).env("GIT_TERMINAL_PROMPT", "0");
    if silent { c.args(["-c", "credential.interactive=false"]).env("GCM_INTERACTIVE", "never").env("GIT_ASKPASS", "echo").env("SSH_ASKPASS", "echo").env("SSH_ASKPASS_REQUIRE", "never"); }
    c
}

/// Run git; Ok(stdout) or Err(what git said, one short text).
fn run(mut c: Command, secs: u64) -> Result<String, String> {
    match crate::util::run_timeout(c_take(&mut c), None, secs) {
        Some((true, out, _)) => Ok(String::from_utf8_lossy(&out).into_owned()),
        Some((false, out, err)) => { let e = String::from_utf8_lossy(&err); let e = if e.trim().is_empty() { String::from_utf8_lossy(&out).into_owned() } else { e.into_owned() }; Err(e.trim().to_string()) }
        None => Err("git didn't answer (not installed, or it timed out)".into()),
    }
}
fn c_take(c: &mut Command) -> Command { std::mem::replace(c, Command::new("git")) }

/// The repo `dir` is in. None = not a git repo (or no git).
pub fn locate(dir: &str) -> Option<Repo> {
    let mut c = git(dir, true);
    c.args(["rev-parse", "--path-format=absolute", "--git-common-dir", "--show-prefix"]);
    let out = run(c, 10).ok()?;
    let mut l = out.lines();
    let common = PathBuf::from(l.next()?.trim());
    Some(Repo { common, prefix: l.next().unwrap_or("").trim().replace('\\', "/").to_lowercase() })
}

fn fetched_ms(common: &Path) -> u64 {
    std::fs::metadata(common.join("FETCH_HEAD")).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The repo's state right now. None = git failed (the folder is gone, or it stopped being a repo).
pub fn status(dir: &str, repo: &Repo) -> Option<Status> {
    let mut c = git(dir, true);
    c.args(["--no-optional-locks", "status", "--porcelain=v2", "--branch", "-z"]);
    let mut s = parse(&run(c, 20).ok()?);
    s.fetched = fetched_ms(&repo.common);
    s.prefix = repo.prefix.clone();
    Some(s)
}

/// Update what is known about the remote (never touches the working tree or the local branch). `silent`: it may not ask for anything.
pub fn fetch(dir: &str, silent: bool) -> Result<(), String> {
    let mut c = git(dir, silent);
    c.args(["-c", "gc.auto=0", "-c", "maintenance.auto=false", "fetch", "--quiet"]);
    run(c, 90).map(|_| ())
}

/// Commit every change in the repo (new files too) with this message. Ok = the new commit's short line.
pub fn commit_all(dir: &str, msg: &str) -> Result<String, String> {
    let mut a = git(dir, false); a.args(["add", "-A"]);
    run(a, 60)?;
    let mut c = git(dir, false); c.args(["commit", "-m", msg]);
    run(c, 120)?;
    let mut l = git(dir, false); l.args(["log", "-1", "--format=%h %s"]);
    Ok(run(l, 10).unwrap_or_default().trim().to_string())
}

/// Push the current branch to the branch it tracks. Never forces.
pub fn push(dir: &str) -> Result<(), String> { let mut c = git(dir, false); c.arg("push"); run(c, 180).map(|_| ()) }

/// Fetch, then move the branch forward to the remote's. Fails (changing nothing) when the two have diverged.
pub fn pull(dir: &str) -> Result<(), String> {
    fetch(dir, false)?;
    let mut c = git(dir, false); c.args(["merge", "--ff-only", "@{u}"]);
    run(c, 120).map(|_| ())
}

/// Fetch, then merge the remote branch into the local one (a merge commit). On a conflict the merge is undone and the error says so.
pub fn merge(dir: &str) -> Result<(), String> {
    fetch(dir, false)?;
    let mut c = git(dir, false); c.args(["merge", "--no-edit", "@{u}"]);
    match run(c, 120) {
        Ok(_) => Ok(()),
        Err(e) => { let mut a = git(dir, false); a.args(["merge", "--abort"]); let _ = run(a, 30); Err(format!("Merge has conflicts and was undone; merge it by hand or ask a chat. {}", e.lines().next().unwrap_or(""))) }
    }
}

/// "4m ago" for the popover's "Fetched" row.
pub fn ago(now_ms: f64, at_ms: u64) -> String {
    if at_ms == 0 { return "never".into(); }
    let m = ((now_ms - at_ms as f64) / 60_000.0).max(0.0);
    if m < 1.0 { "just now".into() } else if m < 60.0 { format!("{} min ago", m as u32) } else if m < 1440.0 { format!("{} h ago", (m / 60.0) as u32) } else { format!("{} d ago", (m / 1440.0) as u32) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_branch_counts_and_paths() {
        let out = "# branch.oid abc\0# branch.head feat/x\0# branch.upstream origin/feat/x\0# branch.ab +2 -3\01 .M N... 100644 100644 100644 a b src/Main.rs\02 R. N... 100644 100644 100644 a b R100 new name.rs\0old name.rs\0u UU N... 100644 100644 100644 100644 a b c both.rs\0? notes/\0";
        let s = parse(out);
        assert_eq!((s.branch.as_str(), s.upstream, s.ahead, s.behind, s.conflicts), ("feat/x", true, 2, 3, 1));
        assert_eq!(s.files, ["src/main.rs", "new name.rs", "both.rs", "notes/"]);
        assert!(s.diverged() && !s.clean());
    }

    #[test]
    fn no_upstream_and_detached() {
        let s = parse("# branch.oid abc\0# branch.head (detached)\0");
        assert_eq!((s.branch.as_str(), s.upstream, s.changed()), ("detached", false, 0));
        assert!(s.clean());
    }

    #[test]
    fn dirty_matches_files_folders_and_the_project_prefix() {
        let s = Status { files: vec!["app/src/a.rs".into(), "app/new/".into(), "other/b.rs".into()], prefix: "app/".into(), ..Default::default() };
        assert!(s.dirty("src/a.rs") && s.dirty("new/x/y.rs"));
        assert!(!s.dirty("src/b.rs") && !s.dirty("b.rs"));
    }

    /// Real git in a temp folder with a local bare remote: ahead, behind, diverged, commit, push, pull, merge and its undo.
    #[test]
    fn real_repo_round_trip() {
        let base = std::env::temp_dir().join(format!("catz-git-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let p = |n: &str| base.join(n).to_string_lossy().into_owned();
        let g = |dir: &str, args: &[&str]| { let mut c = git(dir, true); c.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args); run(c, 60).unwrap_or_else(|e| panic!("git {args:?}: {e}")) };
        let b = p("");
        if run({ let mut c = git(&b, true); c.arg("--version"); c }, 10).is_err() { return; } // no git on this machine
        g(&b, &["init", "--bare", "-b", "main", "remote.git"]);
        g(&b, &["clone", "remote.git", "one"]);
        let (one, two) = (p("one"), p("two"));
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] { g(&one, &["config", k, v]); }
        std::fs::write(base.join("one/a.txt"), "1\n").unwrap();
        assert!(locate(&p("nowhere")).is_none());
        let repo = locate(&one).expect("a repo");
        assert_eq!(repo.prefix, "");
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.branch.as_str(), s.changed(), s.ahead), ("main", 1, 0), "{s:?}");
        assert!(s.dirty("a.txt"));
        commit_all(&one, "first").unwrap();
        g(&one, &["push", "-u", "origin", "main"]);
        assert!(status(&one, &repo).unwrap().clean());
        // ahead: a local commit, then push
        std::fs::write(base.join("one/a.txt"), "2\n").unwrap();
        assert!(commit_all(&one, "second").unwrap().ends_with("second"));
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.ahead, s.behind, s.changed()), (1, 0, 0));
        push(&one).unwrap();
        assert!(status(&one, &repo).unwrap().clean());
        // behind: someone else pushes; known only after a fetch
        g(&b, &["clone", "remote.git", "two"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] { g(&two, &["config", k, v]); }
        std::fs::write(base.join("two/b.txt"), "b\n").unwrap();
        commit_all(&two, "theirs").unwrap();
        push(&two).unwrap();
        assert_eq!(status(&one, &repo).unwrap().behind, 0);
        fetch(&one, true).unwrap();
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.ahead, s.behind), (0, 1));
        assert!(s.fetched > 0);
        pull(&one).unwrap();
        assert!(status(&one, &repo).unwrap().clean());
        // diverged without a conflict: pull refuses, merge works
        std::fs::write(base.join("one/c.txt"), "c\n").unwrap(); commit_all(&one, "mine").unwrap();
        std::fs::write(base.join("two/d.txt"), "d\n").unwrap(); commit_all(&two, "theirs 2").unwrap(); push(&two).unwrap();
        assert!(pull(&one).is_err());
        assert!(status(&one, &repo).unwrap().diverged());
        merge(&one).unwrap();
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.behind, s.changed()), (0, 0));
        push(&one).unwrap();
        // diverged with a conflict: merge is undone, nothing is left half-merged
        std::fs::write(base.join("one/a.txt"), "mine\n").unwrap(); commit_all(&one, "mine 2").unwrap();
        pull(&two).unwrap();
        std::fs::write(base.join("two/a.txt"), "theirs\n").unwrap(); commit_all(&two, "theirs 3").unwrap(); push(&two).unwrap();
        let e = merge(&one).unwrap_err();
        assert!(e.contains("undone"), "{e}");
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.conflicts, s.changed(), s.diverged()), (0, 0, true));
        // a project that is a sub-folder of its repo
        std::fs::create_dir_all(base.join("one/Sub")).unwrap();
        assert_eq!(locate(&p("one/Sub")).unwrap().prefix, "sub/");
        let _ = std::fs::remove_dir_all(&base);
    }
}
