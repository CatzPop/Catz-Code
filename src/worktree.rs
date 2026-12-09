//! Git worktrees for chats: one per board step (`<project>/.worktrees/board-<n>` on branch `board/<n>`).
//! Never forces anything and never touches uncommitted work in the main tree: it refuses and says why.
#![allow(dead_code)] // wired up by the board automation in a later step

use std::path::{Path, PathBuf};
use std::process::Command;

/// What `merge` did.
#[derive(Debug, PartialEq, Eq)]
pub enum Merged {
    /// The step's branch had nothing the current branch lacks.
    UpToDate,
    FastForward,
    /// A merge commit was made.
    Merge,
    /// The merge conflicts; it was aborted and the main tree is as it was. The conflicting files.
    Conflict(Vec<String>),
}

pub fn branch_name(step: u32) -> String { format!("board/{step}") }
pub fn dir(project: &Path, step: u32) -> PathBuf { project.join(".worktrees").join(format!("board-{step}")) }

fn git(dir: &Path, args: &[&str]) -> Result<(bool, String, String), String> {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(["-c", "core.quotepath=off"]).args(args)
        .env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true").stdin(std::process::Stdio::null());
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
    let o = c.output().map_err(|e| format!("can't run git: {e}"))?;
    Ok((o.status.success(), String::from_utf8_lossy(&o.stdout).trim_end().to_string(), String::from_utf8_lossy(&o.stderr).trim().to_string()))
}

/// Runs git and returns stdout, or an error naming the command and git's message.
fn git_ok(dir: &Path, args: &[&str]) -> Result<String, String> {
    let (ok, out, err) = git(dir, args)?;
    if ok { Ok(out) } else { Err(format!("git {} failed: {}", args.join(" "), if err.is_empty() { out } else { err })) }
}

fn is_repo(project: &Path) -> Result<(), String> {
    if !project.join(".git").exists() { return Err(format!("{} is not the root of a git repository", project.display())); }
    git_ok(project, &["rev-parse", "--verify", "HEAD"]).map(|_| ()).map_err(|_| "the repository has no commits yet, so there is nothing to branch from".to_string())
}

/// Tracked files with uncommitted changes (staged or not). Untracked files don't count: they can't be lost by a merge,
/// and git itself refuses a merge that would overwrite one.
fn dirty(dir: &Path) -> Result<Vec<String>, String> {
    let out = git_ok(dir, &["status", "--porcelain", "--untracked-files=no"])?;
    Ok(out.lines().map(|l| l.get(3..).unwrap_or(l).trim().to_string()).filter(|l| !l.is_empty()).collect())
}

fn dirty_msg(what: &str, files: &[String]) -> String {
    let shown: Vec<&str> = files.iter().take(5).map(|s| s.as_str()).collect();
    format!("{what} has uncommitted changes ({}{}); commit or stash them first", shown.join(", "), if files.len() > 5 { ", ..." } else { "" })
}

fn branch_exists(project: &Path, branch: &str) -> bool {
    git(project, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).map(|r| r.0).unwrap_or(false)
}

fn is_ancestor(project: &Path, a: &str, b: &str) -> bool {
    git(project, &["merge-base", "--is-ancestor", a, b]).map(|r| r.0).unwrap_or(false)
}

/// Keep `.worktrees/` out of `git status` through the repo's local exclude file (never a committed .gitignore).
fn exclude_worktrees(project: &Path) -> Result<(), String> {
    let p = git_ok(project, &["rev-parse", "--git-path", "info/exclude"])?;
    let p = PathBuf::from(&p);
    let p = if p.is_absolute() { p } else { project.join(p) };
    let cur = std::fs::read_to_string(&p).unwrap_or_default();
    if cur.lines().any(|l| matches!(l.trim(), ".worktrees/" | ".worktrees" | "/.worktrees/" | "/.worktrees")) { return Ok(()); }
    if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
    let sep = if cur.is_empty() || cur.ends_with('\n') { "" } else { "\n" };
    std::fs::write(&p, format!("{cur}{sep}.worktrees/\n")).map_err(|e| format!("can't update {}: {e}", p.display()))
}

/// Make `<project>/.worktrees/board-<step>` on a new branch `board/<step>` cut from HEAD. If that worktree already
/// exists on that branch it is reused. Uncommitted work in the main tree is left alone (and is not in the worktree).
pub fn create(project: &Path, step: u32) -> Result<PathBuf, String> {
    is_repo(project)?;
    let branch = branch_name(step);
    let wt = dir(project, step);
    if wt.exists() {
        let on = git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]).ok().filter(|r| r.0).map(|r| r.1).unwrap_or_default();
        return if on == branch { Ok(wt) } else { Err(format!("{} already exists and is not the worktree of branch {branch}", wt.display())) };
    }
    if branch_exists(project, &branch) { return Err(format!("branch {branch} already exists without a worktree; remove or rename it first")); }
    exclude_worktrees(project)?;
    let _ = git(project, &["worktree", "prune"]);
    git_ok(project, &["worktree", "add", "-b", &branch, &wt.to_string_lossy(), "HEAD"])?;
    Ok(wt)
}

/// Merge branch `board/<step>` into the branch checked out in the main tree: fast-forward when possible, else a merge
/// commit. A conflict is aborted (nothing changes) and the conflicting files come back. Refuses when the main tree or
/// the step's worktree has uncommitted changes, a merge is already under way, or HEAD is detached.
pub fn merge(project: &Path, step: u32) -> Result<Merged, String> {
    is_repo(project)?;
    let branch = branch_name(step);
    if !branch_exists(project, &branch) { return Err(format!("branch {branch} doesn't exist")); }
    let cur = git_ok(project, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if cur == "HEAD" { return Err("the main tree is on a detached HEAD; check out a branch first".into()); }
    if cur == branch { return Err(format!("the main tree is on {branch} itself; check out the branch to merge into first")); }
    if git(project, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])?.0 { return Err("a merge is already under way in the main tree; finish or abort it first".into()); }
    let d = dirty(project)?;
    if !d.is_empty() { return Err(dirty_msg("the main tree", &d)); }
    let wt = dir(project, step);
    if wt.exists() {
        let d = dirty(&wt)?;
        if !d.is_empty() { return Err(dirty_msg(&format!("the worktree of {branch}"), &d)); }
    }
    if is_ancestor(project, &branch, "HEAD") { return Ok(Merged::UpToDate); }
    let ff = is_ancestor(project, "HEAD", &branch);
    let msg = format!("Merge board step {step}");
    let args: Vec<&str> = if ff { vec!["merge", "--ff-only", &branch] } else { vec!["merge", "--no-ff", "--no-edit", "-m", &msg, &branch] };
    let (ok, out, err) = git(project, &args)?;
    if ok { return Ok(if ff { Merged::FastForward } else { Merged::Merge }); }
    let files = git_ok(project, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
    let files: Vec<String> = files.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    if files.is_empty() {
        // Not a content conflict (e.g. an untracked file in the way, no git identity). Make sure nothing is left half-done.
        if git(project, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).map(|r| r.0).unwrap_or(false) { let _ = git(project, &["merge", "--abort"]); }
        return Err(format!("git merge failed: {}", if err.is_empty() { out } else { err }));
    }
    git_ok(project, &["merge", "--abort"]).map_err(|e| format!("conflict in {}, and aborting it failed: {e}", files.join(", ")))?;
    Ok(Merged::Conflict(files))
}

/// The commit a step's work is compared with: where branch `board/<step>` left the branch of the main tree. Once nothing separates
/// the two (no commit yet, or merged), the commit the branch was made from: the oldest entry of its reflog. None = no such branch
/// (or no reflog to tell).
pub fn base(project: &Path, step: u32) -> Option<String> {
    let branch = branch_name(step);
    if !branch_exists(project, &branch) { return None; }
    if !is_ancestor(project, &branch, "HEAD") {
        if let Ok(b) = git_ok(project, &["merge-base", "HEAD", &branch]) { if !b.is_empty() { return Some(b); } }
    }
    let log = git_ok(project, &["log", "-g", "--format=%H", &format!("refs/heads/{branch}")]).unwrap_or_default();
    log.lines().last().map(|l| l.trim().to_string()).filter(|l| !l.is_empty())
}

/// Remove the step's worktree (never forced: refuses when it has uncommitted changes) and delete its branch when it is
/// merged into HEAD. An unmerged branch is kept so no work is lost. Returns whether the branch was deleted.
pub fn remove(project: &Path, step: u32) -> Result<bool, String> {
    is_repo(project)?;
    let branch = branch_name(step);
    let wt = dir(project, step);
    if wt.exists() {
        let d = dirty(&wt)?;
        if !d.is_empty() { return Err(dirty_msg(&format!("the worktree of {branch}"), &d)); }
        git_ok(project, &["worktree", "remove", &wt.to_string_lossy()])?;
    }
    let _ = git(project, &["worktree", "prune"]);
    if !branch_exists(project, &branch) { return Ok(false); }
    if !is_ancestor(project, &branch, "HEAD") { return Ok(false); }
    git_ok(project, &["branch", "-d", &branch])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("catz-wt-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        git_ok(&d, &["init", "-q", "-b", "main"]).unwrap();
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] { git_ok(&d, &["config", k, v]).unwrap(); }
        std::fs::write(d.join("a.txt"), "one\n").unwrap();
        commit(&d, "init");
        d
    }
    fn commit(d: &Path, msg: &str) { git_ok(d, &["add", "-A"]).unwrap(); git_ok(d, &["commit", "-q", "-m", msg]).unwrap(); }
    fn cleanup(d: &Path) { let _ = git(d, &["worktree", "prune"]); let _ = std::fs::remove_dir_all(d); }

    #[test]
    fn create_excludes_and_reuses() {
        let p = repo("create");
        std::fs::write(p.join("dirty.txt"), "x").unwrap(); // untracked: fine
        let wt = create(&p, 7).unwrap();
        assert!(wt.join("a.txt").exists());
        assert_eq!(git_ok(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap(), "board/7");
        assert!(git_ok(&p, &["status", "--porcelain"]).unwrap().lines().all(|l| !l.contains(".worktrees")), "worktrees must be ignored");
        assert_eq!(std::fs::read_to_string(p.join(".git/info/exclude")).unwrap().matches(".worktrees/").count(), 1);
        assert_eq!(create(&p, 7).unwrap(), wt, "second call reuses it");
        create(&p, 8).unwrap();
        assert_eq!(std::fs::read_to_string(p.join(".git/info/exclude")).unwrap().matches(".worktrees/").count(), 1);
        assert!(git_ok(&p, &["ls-files"]).unwrap().lines().all(|l| !l.contains(".worktrees")));
        cleanup(&p);
    }

    #[test]
    fn create_refuses_stray_branch_and_no_commits() {
        let p = repo("stray");
        git_ok(&p, &["branch", "board/3"]).unwrap();
        assert!(create(&p, 3).unwrap_err().contains("already exists"));
        let e = std::env::temp_dir().join(format!("catz-wt-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&e);
        std::fs::create_dir_all(&e).unwrap();
        git_ok(&e, &["init", "-q"]).unwrap();
        assert!(create(&e, 1).unwrap_err().contains("no commits"));
        let _ = std::fs::remove_dir_all(&e);
        cleanup(&p);
    }

    #[test]
    fn merge_fast_forward_then_remove() {
        let p = repo("ff");
        let wt = create(&p, 1).unwrap();
        assert_eq!(merge(&p, 1).unwrap(), Merged::UpToDate);
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        assert!(merge(&p, 1).is_ok(), "uncommitted untracked file in the worktree is not tracked work");
        git_ok(&wt, &["add", "b.txt"]).unwrap();
        assert!(merge(&p, 1).unwrap_err().contains("worktree"), "staged change in the worktree refuses");
        commit(&wt, "add b");
        assert_eq!(merge(&p, 1).unwrap(), Merged::FastForward);
        assert!(p.join("b.txt").exists());
        assert_eq!(remove(&p, 1).unwrap(), true);
        assert!(!wt.exists());
        assert!(!branch_exists(&p, "board/1"));
        assert_eq!(remove(&p, 1).unwrap(), false, "removing again is harmless");
        cleanup(&p);
    }

    #[test]
    fn merge_commit_when_both_moved() {
        let p = repo("mc");
        let wt = create(&p, 2).unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        commit(&wt, "add b");
        std::fs::write(p.join("c.txt"), "c\n").unwrap();
        commit(&p, "add c");
        assert_eq!(merge(&p, 2).unwrap(), Merged::Merge);
        assert!(p.join("b.txt").exists() && p.join("c.txt").exists());
        assert_eq!(git_ok(&p, &["log", "-1", "--format=%s"]).unwrap(), "Merge board step 2");
        remove(&p, 2).unwrap();
        cleanup(&p);
    }

    #[test]
    fn conflict_aborts_and_lists_files() {
        let p = repo("conf");
        let wt = create(&p, 4).unwrap();
        std::fs::write(wt.join("a.txt"), "theirs\n").unwrap();
        commit(&wt, "theirs");
        std::fs::write(p.join("a.txt"), "ours\n").unwrap();
        commit(&p, "ours");
        let head = git_ok(&p, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(merge(&p, 4).unwrap(), Merged::Conflict(vec!["a.txt".into()]));
        assert_eq!(git_ok(&p, &["rev-parse", "HEAD"]).unwrap(), head);
        assert_eq!(std::fs::read_to_string(p.join("a.txt")).unwrap().trim(), "ours");
        assert_eq!(git_ok(&p, &["status", "--porcelain", "--untracked-files=no"]).unwrap(), "");
        assert!(git(&p, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).unwrap().0 == false);
        // unmerged branch: remove drops the worktree but keeps the branch
        assert_eq!(remove(&p, 4).unwrap(), false);
        assert!(branch_exists(&p, "board/4") && !wt.exists());
        cleanup(&p);
    }

    #[test]
    fn dirty_main_tree_is_refused_and_untouched() {
        let p = repo("dirty");
        let wt = create(&p, 5).unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        commit(&wt, "add b");
        std::fs::write(p.join("a.txt"), "my unsaved work\n").unwrap();
        let e = merge(&p, 5).unwrap_err();
        assert!(e.contains("main tree") && e.contains("a.txt"), "{e}");
        assert_eq!(std::fs::read_to_string(p.join("a.txt")).unwrap(), "my unsaved work\n");
        assert!(!p.join("b.txt").exists());
        cleanup(&p);
    }

    #[test]
    fn remove_refuses_dirty_worktree() {
        let p = repo("rmdirty");
        let wt = create(&p, 6).unwrap();
        std::fs::write(wt.join("a.txt"), "edited\n").unwrap();
        assert!(remove(&p, 6).unwrap_err().contains("uncommitted"));
        assert!(wt.exists());
        cleanup(&p);
    }

    #[test]
    fn base_is_where_the_branch_started_also_after_the_merge() {
        // Paths as `changes::touched` gives them: lower case, whatever the file is really called.
        let diff = |wt: &Path, base: &str| crate::changes::diff(&wt.to_string_lossy(), base, &["a.txt".to_string(), "sub/b.txt".to_string()]);
        // Fast-forward: the main tree doesn't move while the step works.
        let p = repo("base-ff");
        let start = git_ok(&p, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(base(&p, 1), None, "no branch yet");
        let wt = create(&p, 1).unwrap();
        assert_eq!(base(&p, 1), Some(start.clone()), "nothing committed yet");
        std::fs::write(wt.join("a.txt"), "two\n").unwrap();
        std::fs::create_dir_all(wt.join("Sub")).unwrap();
        std::fs::write(wt.join("Sub/B.txt"), "b\n").unwrap();
        let d = diff(&wt, &base(&p, 1).unwrap());
        assert!(d.contains("+two") && d.contains("new file (untracked): Sub/B.txt"), "work that isn't committed yet shows: {d}");
        commit(&wt, "work");
        assert_eq!(diff(&wt, "HEAD"), "", "against HEAD a committed step shows nothing");
        let d = diff(&wt, &base(&p, 1).unwrap());
        assert!(d.contains("+two") && d.contains("+b"), "committed work shows, whatever the case of its path: {d}");
        assert_eq!(merge(&p, 1).unwrap(), Merged::FastForward);
        assert_eq!(base(&p, 1), Some(start.clone()), "after a fast-forward merge");
        assert!(diff(&wt, &base(&p, 1).unwrap()).contains("+two"));
        cleanup(&p);
        // Merge commit: the main tree moved on meanwhile.
        let p = repo("base-mc");
        let start = git_ok(&p, &["rev-parse", "HEAD"]).unwrap();
        let wt = create(&p, 2).unwrap();
        std::fs::write(wt.join("a.txt"), "two\n").unwrap();
        commit(&wt, "work");
        std::fs::write(p.join("c.txt"), "c\n").unwrap();
        commit(&p, "main moves on");
        assert_eq!(base(&p, 2), Some(start.clone()), "before the merge");
        assert_eq!(merge(&p, 2).unwrap(), Merged::Merge);
        assert_eq!(base(&p, 2), Some(start.clone()), "after a merge commit");
        let d = diff(&wt, &base(&p, 2).unwrap());
        assert!(d.contains("+two") && !d.contains("c.txt"), "{d}");
        cleanup(&p);
        // The branch took the main tree in (a conflict resolved in the worktree): only what the branch adds is compared.
        let p = repo("base-in");
        let wt = create(&p, 3).unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        commit(&wt, "work");
        std::fs::write(p.join("a.txt"), "main\n").unwrap();
        commit(&p, "main moves on");
        let main = git_ok(&p, &["rev-parse", "HEAD"]).unwrap();
        git_ok(&wt, &["merge", "-q", "--no-edit", "main"]).unwrap();
        assert_eq!(base(&p, 3), Some(main), "what the main tree already has is not the step's work");
        cleanup(&p);
    }

    #[test]
    fn merge_without_branch_or_on_detached_head() {
        let p = repo("misc");
        assert!(merge(&p, 9).unwrap_err().contains("doesn't exist"));
        create(&p, 9).unwrap();
        git_ok(&p, &["checkout", "-q", "--detach"]).unwrap();
        assert!(merge(&p, 9).unwrap_err().contains("detached"));
        cleanup(&p);
    }
}
