//! Git worktrees for chats: one per board step (`<project>/.worktrees/board-<n>` on branch `board/<n>`).
//! Never forces anything and never touches uncommitted work in the main tree: it refuses and says why.
//! The board makes one when a `Worktree: yes` step starts, merges it when the step's check passes, and removes it (with the merged
//! branch) once a chat of the finished step is deleted from the dashboard.
//! `clean_copy` is another kind: one folder per project (`.worktrees/check-clean`) that only the dashboard uses, reset to HEAD by force each time.

use crate::git::{CALM, NESTED, NO_LAZY_FETCH};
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

/// How long a git command may take before it is stopped (seconds): the board's one job worker waits for it. Those that write files get long,
/// because stopping one halfway leaves a mess. A merge has no limit (`crate::git::NO_LIMIT` says why): stopped in a slow hook it was called failed,
/// and its commit came when the hook ended. While the board waits it says so (`Backend::stuck_note`).
fn limit(args: &[&str]) -> u64 {
    let secs = match args.first() {
        Some(&"merge") if !args.contains(&"--abort") => crate::git::NO_LIMIT,
        Some(&("merge" | "worktree" | "branch")) => 300,
        _ => 30,
    };
    #[cfg(test)]
    if secs != crate::git::NO_LIMIT {
        if args.iter().any(|a| matches!(*a, "add" | "--no-ff")) { if let Some(s) = tests::WRITE_SECS.get() { return s; } }
        return 600; // on a busy PC git can take longer than the app would wait, and that must not decide a test
    }
    secs
}

/// Runs git: (it succeeded, stdout, stderr). `Err` = it couldn't be started, it was stopped at its time limit, or its answer couldn't be
/// read whole (a cut one must not pass for "nothing uncommitted" or "no such branch").
fn git(dir: &Path, args: &[&str]) -> Result<(bool, String, String), String> { git_within(dir, args, limit(args)) }
fn git_within(dir: &Path, args: &[&str], secs: u64) -> Result<(bool, String, String), String> {
    crate::git::may_run(dir)?;
    let mut c = Command::new(crate::git::program());
    c.arg("-C").arg(dir).args(crate::git::safe(dir)).args(["-c", "core.quotepath=off"])
        .env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true").env(NO_LAZY_FETCH.0, NO_LAZY_FETCH.1)
        .env("GIT_OPTIONAL_LOCKS", "0"); // a `status` that is stopped must not leave an index.lock behind
    if args.first() == Some(&"merge") { c.args(CALM); }
    c.args(args);
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
    let (ok, out, err) = crate::util::run_timeout(c, None, secs).ok_or("can't run git (is it installed?)")?;
    if !ok && err == b"timed out" { return Err(format!("git {} didn't finish within {secs} s and was stopped", args.first().unwrap_or(&""))); }
    if !ok && err == crate::util::CUT_SHORT { return Err(format!("git {} ran, but {}", args.first().unwrap_or(&""), String::from_utf8_lossy(&err))); }
    let err = String::from_utf8_lossy(&err).trim().to_string();
    // (Nothing is fetched on the way: a merge gets its files first, `get_files_for_merge`.)
    let err = if !ok && err.contains("lazy fetching disabled") { format!("this partial clone lacks files that git needs for it, and the dashboard doesn't fetch them. Run `git fetch --refetch --no-filter` in a terminal, then try again ({})", err.lines().next().unwrap_or("")) } else { err };
    Ok((ok, String::from_utf8_lossy(&out).trim_end().to_string(), err))
}

/// Runs git and returns stdout, or an error naming the command and git's message.
fn git_ok(dir: &Path, args: &[&str]) -> Result<String, String> {
    let (ok, out, err) = git(dir, args)?;
    if ok { Ok(out) } else { Err(format!("git {} failed: {}", args.join(" "), if err.is_empty() { out } else { err })) }
}

fn is_repo(project: &Path) -> Result<(), String> {
    if !project.join(".git").exists() { return Err(format!("{} is not the root of a git repository", project.display())); }
    if git(project, &["rev-parse", "--verify", "HEAD"])?.0 { Ok(()) } else { Err("the repository has no commits yet, so there is nothing to branch from".into()) }
}

/// Tracked files with uncommitted changes (staged or not). Untracked files don't count: they can't be lost by a merge,
/// and git itself refuses a merge that would overwrite one.
fn dirty(dir: &Path) -> Result<Vec<String>, String> {
    crate::git::look(dir, &["--untracked-files=no"], |a| git_ok(dir, a)).map(|o| crate::git::paths(&o))
}

fn dirty_msg(what: &str, files: &[String]) -> String {
    let shown: Vec<&str> = files.iter().take(5).map(|s| s.as_str()).collect();
    format!("{what} has uncommitted changes ({}{}); commit or stash them first", shown.join(", "), if files.len() > 5 { ", ..." } else { "" })
}

/// `Err` = git gave no answer, which must not pass for "no such branch".
fn branch_exists(project: &Path, branch: &str) -> Result<bool, String> {
    git(project, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).map(|r| r.0)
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

/// What is in the place of step `step`'s worktree, whatever it is; None = nothing, or an empty folder (what a removal that couldn't delete it leaves).
/// Cheap (every look at the boards asks); before anything runs in there: `own`.
pub fn there(project: &Path, step: u32) -> Option<PathBuf> {
    let wt = dir(project, step);
    (wt.exists() && !std::fs::read_dir(&wt).is_ok_and(|mut d| d.next().is_none())).then_some(wt)
}

/// The worktree of step `step`, for a check or a chat that is to run in it. None = it has none (`there`). `Err` = something else is in its place, a
/// repo out of an archive say, whose config names programs: nothing may run in there. Or its folder is gone or was emptied and its branch isn't merged
/// (`lost`): a check in the project folder instead would vouch for work that isn't there.
pub fn own(project: &Path, step: u32) -> Result<Option<PathBuf>, String> {
    let branch = branch_name(step);
    match there(project, step) {
        Some(wt) if !crate::trust::made_for(&wt, project) => Err(not_its(&wt, &branch)),
        None if lost(project, step)? =>
            Err(format!("{0} is {1}, and branch {branch} isn't merged. Get the worktree back in a terminal: `git worktree add -f \"{0}\" {branch}`", dir(project, step).display(), if dir(project, step).exists() { "empty" } else { "gone" })),
        wt => Ok(wt),
    }
}
/// The folder of step `step`'s worktree is gone or empty, and its branch has work that isn't in the main tree. (No folder and git is off in the project:
/// nobody can say, so no. The step's merge waits for git as well, and it is checked again before that, `AutoMem::merge_go`.)
fn lost(project: &Path, step: u32) -> Result<bool, String> {
    if there(project, step).is_some() || !project.join(".git").exists() { return Ok(false); }
    if !dir(project, step).exists() && crate::git::may_run(project).is_err() { return Ok(false); }
    let branch = branch_name(step);
    Ok(branch_exists(project, &branch)? && !is_ancestor(project, &branch, "HEAD"))
}
/// `own` for a chat that goes on with the step: a worktree that is `lost` is made again from its branch.
pub fn own_again(project: &Path, step: u32) -> Result<Option<PathBuf>, String> {
    if !lost(project, step)? { return own(project, step); }
    let (branch, wt) = (branch_name(step), dir(project, step));
    let _ = git(project, &["worktree", "prune"]);
    // (Not `-f`: git refuses a branch that is checked out somewhere else, a worktree that was moved say.)
    crate::trust::forget_in(&wt)?;
    let add = ["worktree", "add", &wt.to_string_lossy(), &branch];
    match git(project, &add) {
        Ok((true, ..)) => Ok(Some(wt)),
        Ok((_, out, err)) => Err(format!("git {} failed: {}", add.join(" "), if err.is_empty() { out } else { err })),
        Err(e) => { undo_folder(project, &wt); Err(e) }
    }
}
/// The project whose worktree of step `step` the folder `cwd` is, or is in.
pub fn project_of(cwd: &Path, step: u32) -> Option<&Path> {
    let is = |p: Option<&Path>, name: &str| p.and_then(Path::file_name).is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name));
    cwd.ancestors().find(|d| is(Some(d), &format!("board-{step}")) && is(d.parent(), ".worktrees"))?.parent()?.parent()
}
fn not_its(wt: &Path, branch: &str) -> String { format!("{} is not the worktree of branch {branch}; move it away by hand", wt.display()) }

/// Make `<project>/.worktrees/board-<step>` on a new branch `board/<step>` cut from HEAD. If that worktree already
/// exists on that branch it is reused (`on_record`: not just any repo in that place). Uncommitted work in the main tree is left alone (and is not in the worktree).
pub fn create(project: &Path, step: u32) -> Result<PathBuf, String> {
    is_repo(project).map_err(|e| if e == crate::trust::NEVER { format!("{e}. Take the `Worktree: yes` line out of the step, or move the project to another drive") } else { e })?;
    let branch = branch_name(step);
    let wt = dir(project, step);
    // An empty folder that a removal couldn't delete (something was still open in it) is not in the way.
    if wt.is_dir() && !wt.join(".git").exists() { let _ = std::fs::remove_dir(&wt); }
    if wt.exists() {
        return if on_record(project, &wt)?.is_some_and(|w| w.0 == branch) { Ok(wt) } else { Err(format!("{} already exists and is not the worktree of branch {branch}", wt.display())) };
    }
    if branch_exists(project, &branch)? { return Err(format!("branch {branch} already exists without a worktree; remove or rename it first")); }
    exclude_worktrees(project)?;
    let _ = git(project, &["worktree", "prune"]);
    crate::trust::forget_in(&wt)?;
    let add = ["worktree", "add", "-b", &branch, &wt.to_string_lossy(), "HEAD"];
    match git(project, &add) {
        Ok((true, ..)) => Ok(wt),
        Ok((_, out, err)) => {
            // Git takes its folder back itself, but not the branch it made first: left there, it would block every later try. (`-d`: only a
            // branch with nothing of its own. A folder that is a worktree by now, e.g. after a failing hook, keeps its branch.)
            if !wt.join(".git").exists() { let _ = git(project, &["branch", "-d", &branch]); }
            Err(format!("git {} failed: {}", add.join(" "), if err.is_empty() { out } else { err }))
        }
        Err(e) => { undo_add(project, &branch, &wt); Err(e) }
    }
}

/// Take back a `worktree add` that was stopped halfway: the next `create` would take the half-filled folder for a finished worktree.
/// Neither the folder nor the branch was there before that command, so nothing in them is anyone's work.
fn undo_add(project: &Path, branch: &str, wt: &Path) {
    undo_folder(project, wt);
    let _ = git(project, &["branch", "-d", branch]);
}
/// `undo_add` that leaves the branch.
fn undo_folder(project: &Path, wt: &Path) {
    let _ = std::fs::remove_file(wt.join(".git")); // first: what is left of it must never pass for a worktree
    let _ = std::fs::remove_dir_all(wt);
    let _ = git(project, &["worktree", "unlock", &wt.to_string_lossy()]); // git locks a worktree while it is being made, and `prune` skips a locked one
    let _ = git(project, &["worktree", "prune"]);
}

/// Merge branch `board/<step>` into the branch checked out in the main tree: fast-forward when possible, else a merge
/// commit. A conflict is aborted (nothing changes) and the conflicting files come back. A partial clone fetches what it lacks for it first: git stops
/// at a missing file only after it took others away, with no merge to abort. Refuses when the main tree or
/// the step's worktree has uncommitted changes, a merge is already under way, or HEAD is detached.
#[cfg(test)]
pub fn merge(project: &Path, step: u32) -> Result<Merged, String> { merge_as(project, step, &step.to_string()) }
/// `merge` whose merge commit names the step as the board writes it (`written`: "7.2"; the branch keeps the internal id, board/7002).
#[cfg(test)]
pub fn merge_as(project: &Path, step: u32, written: &str) -> Result<Merged, String> { merge_commit(project, step, written, None) }
/// `merge_as` of just this commit of the branch, whatever came on it since (None = where the branch is).
fn merge_commit(project: &Path, step: u32, written: &str, commit: Option<&str>) -> Result<Merged, String> {
    is_repo(project)?;
    let branch = branch_name(step);
    if !branch_exists(project, &branch)? { return Err(format!("branch {branch} doesn't exist")); }
    let cur = git_ok(project, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if cur == "HEAD" { return Err("the main tree is on a detached HEAD; check out a branch first".into()); }
    if cur == branch { return Err(format!("the main tree is on {branch} itself; check out the branch to merge into first")); }
    if git(project, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])?.0 { return Err("a merge is already under way in the main tree; finish or abort it first".into()); }
    // (A submodule git can't read counts as changed, and no commit takes that away: when nothing else is in the way, that is said.)
    let in_the_way = |what: &str, at: &Path, d: &[String]| match crate::git::links(at) {
        Ok(l) if d.iter().all(|p| l.unread.contains(p)) => format!("{what} can't be checked for uncommitted changes: git can't read {}. Look there, and do the merge by hand in a terminal", d.join(", ")),
        _ => dirty_msg(what, d),
    };
    let d = dirty(project)?;
    if !d.is_empty() { return Err(in_the_way("the main tree", project, &d)); }
    let wt = dir(project, step);
    if wt.exists() {
        if wt.join(".git").exists() && on_record(project, &wt)?.is_none() { return Err(not_its(&wt, &branch)); }
        let d = dirty(&wt)?;
        if !d.is_empty() { return Err(in_the_way(&format!("the worktree of {branch}"), &wt, &d)); }
    }
    let from = commit.unwrap_or(&branch);
    if is_ancestor(project, from, "HEAD") { return Ok(Merged::UpToDate); }
    crate::git::stay_out(project, "merge")?;
    crate::git::get_files_for_merge(&project.to_string_lossy(), from, true).map_err(|e| format!("{e}. `git fetch --refetch --no-filter` in a terminal gets all of them"))?;
    let ff = is_ancestor(project, "HEAD", from);
    let msg = format!("Merge board step {written}");
    let args: Vec<&str> = if ff { vec!["merge", "--ff-only", from] } else { vec!["merge", "--no-ff", "--no-edit", "-m", &msg, from] };
    // (A merge without an answer goes the way of a failed one: what it left is aborted.)
    let (ok, out, err) = git(project, &args).unwrap_or_else(|e| (false, String::new(), e));
    // Whatever git said: with the commit in, it did merge (it was ended after that, in a post-merge hook, say, or its answer couldn't be read).
    if ok || is_ancestor(project, from, "HEAD") { return Ok(if ff { Merged::FastForward } else { Merged::Merge }); }
    let files = git_ok(project, &["diff", "--name-only", "--diff-filter=U", NESTED]).unwrap_or_default();
    let files: Vec<String> = files.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    if files.is_empty() {
        // Not a content conflict (e.g. an untracked file in the way, no git identity). Make sure nothing is left half-done.
        if git(project, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).map(|r| r.0).unwrap_or(false) { let _ = git(project, &["merge", "--abort"]); }
        // Stopped while it was writing files (someone ended it, a file it couldn't get): there is no merge to abort, and undoing it by force is not ours to do.
        let left = if !dirty(project).is_ok_and(|d| d.is_empty()) { "; it may have left the main tree half-merged, look at `git status` there" } else { "" };
        return Err(format!("git merge failed: {}{left}", if err.is_empty() { out } else { err }));
    }
    git_ok(project, &["merge", "--abort"]).map_err(|e| format!("conflict in {}, and aborting it failed: {e}", files.join(", ")))?;
    Ok(Merged::Conflict(files))
}

/// The project's clean copy, for a check that failed among other chats' uncommitted files. Inside the project on purpose, although a tool
/// that walks the whole project (jest) finds its tests too, as it does those of a `Worktree: yes` step: there it still has what the folders
/// above it give (the project's `node_modules`, settings of parent folders), which git ignores and the copy lacks. `drop_old_clean` ends it.
fn clean_dir(project: &Path) -> PathBuf { project.join(".worktrees").join("check-clean") }
/// The links in the clean copy (`link_clean`), one path from its root a line: written before they are made.
fn clean_links(project: &Path) -> PathBuf { project.join(".worktrees").join("check-clean.links") }
/// Touched each time the clean copy is used (`drop_old_clean`).
fn clean_stamp(project: &Path) -> PathBuf { project.join(".worktrees").join("check-clean.used") }

/// Held while a project's clean copy is made, used or removed: there is one per project.
pub fn clean_lock(project: &Path) -> std::sync::Arc<std::sync::Mutex<()>> {
    use std::{collections::HashMap, sync::{Arc, Mutex}};
    static LOCKS: Mutex<Option<HashMap<String, Arc<Mutex<()>>>>> = Mutex::new(None);
    LOCKS.lock().unwrap().get_or_insert_default().entry(crate::util::norm_path(&project.to_string_lossy())).or_default().clone()
}

/// The project as its last commit has it, in a folder of its own: (the folder that stands for `project` there, the commit). What git ignores
/// (build output) stays from the time before, so a later run builds only what changed. `links` = ignored folders of the project that are in the
/// copy as links to the real ones (the board's `Clean-links:` line). Hold `clean_lock`.
pub fn clean_copy(project: &Path, links: &[String]) -> Result<(PathBuf, String), String> {
    let sha = git_ok(project, &["rev-parse", "--verify", "HEAD"])?;
    let prefix = git_ok(project, &["rev-parse", "--show-prefix"])?;
    exclude_worktrees(project)?;
    let wt = clean_dir(project);
    unlink_clean(project)?;
    if reset_clean(project, &wt, &sha).is_err() {
        // Not there yet, or broken (git was stopped halfway, its record is gone): made anew.
        remove_clean(project)?;
        let (ok, out, err) = git_within(project, &["-c", "core.hooksPath=/dev/null", "worktree", "add", "--detach", &wt.to_string_lossy(), &sha], 300)?;
        if !ok { return Err(format!("git worktree add failed: {}", if err.is_empty() { out } else { err })); }
    }
    let _ = std::fs::write(clean_stamp(project), "");
    link_clean(project, &wt, &prefix, links)?;
    Ok((if prefix.is_empty() { wt } else { wt.join(prefix) }, sha.chars().take(7).collect()))
}

/// Put the clean copy on `sha`, without a trace of what the last run changed. Its git dir is named outright: without it git would look for
/// one further up and do this to the project itself.
fn reset_clean(project: &Path, wt: &Path, sha: &str) -> Result<(), String> {
    if on_record(project, wt)?.is_none() { return Err("no clean copy".into()); }
    let (gd, tree) = (format!("--git-dir={}", wt.join(".git").display()), format!("--work-tree={}", wt.display()));
    for args in [&["checkout", "--quiet", "--force", "--detach", sha][..], &["clean", "-ffdq"]] {
        let all: Vec<&str> = [&gd, &tree, "-c", "core.hooksPath=/dev/null"].into_iter().chain(args.iter().copied()).collect();
        let (ok, _, err) = git_within(wt, &all, 300)?;
        if !ok { return Err(err); }
    }
    Ok(())
}

/// Put the project's ignored folders `links` in the clean copy, each as a link to the real one, but not those that `cant_link` names, nor one inside
/// another that is linked.
fn link_clean(project: &Path, wt: &Path, prefix: &str, links: &[String]) -> Result<(), String> {
    let mut fit: Vec<&String> = vec![];
    for l in links { if cant_link(project, &wt.join(prefix), l)?.is_none() { fit.push(l); } }
    let put: Vec<(String, PathBuf)> = fit.iter().filter(|l| !fit.iter().any(|o| *o != **l && within(l, o))).map(|l| (format!("{prefix}{l}"), project.join(l))).collect();
    if put.is_empty() { return Ok(()); }
    let list = clean_links(project);
    std::fs::write(&list, put.iter().map(|p| format!("{}\n", p.0)).collect::<String>()).map_err(|e| format!("can't write {}: {e}", list.display()))?;
    for (at, real) in put {
        let at = wt.join(at);
        // What an earlier run made there itself, before the folder was linked.
        if is_link(&at) { drop_link(&at)?; }
        else if at.exists() { std::fs::remove_dir_all(&at).map_err(|e| format!("can't remove {}: {e}", at.display()))?; }
        if let Some(d) = at.parent() { std::fs::create_dir_all(d).map_err(|e| format!("can't make {}: {e}", d.display()))?; }
        link_folder(&at, &real)?;
    }
    Ok(())
}
/// `a` is folder `b` or in it (both from the project folder, `/`).
pub fn within(a: &str, b: &str) -> bool { let (a, b) = (a.to_lowercase(), b.to_lowercase()); a.strip_prefix(&b).is_some_and(|r| r.is_empty() || r.starts_with('/')) }
/// Why folder `l` of the project can't be linked into its clean copy (`dir` = what stands for the project there). None = it can.
pub fn cant_link(project: &Path, dir: &Path, l: &str) -> Result<Option<&'static str>, String> {
    if !crate::board::plain_folder(l) || !project.join(l).is_dir() { return Ok(Some("the project has no such folder")); }
    if !git_ok(dir, &["ls-files", "--", &format!(":(icase,literal){l}")])?.is_empty() { return Ok(Some("git has files in it: name the folders in it that git ignores whole")); }
    // (Ignored itself, or all that is in it. Else it is somebody's work that isn't committed: the copy is there to be without it.)
    if !git(project, &["check-ignore", "-q", "--", l])?.0 && !git_ok(project, &["ls-files", "--others", "--exclude-standard", "--directory", "--no-empty-directory", "--", &format!(":(icase,literal){l}")])?.is_empty() { return Ok(Some("git doesn't ignore it")); }
    Ok(behind_link(dir, l).then_some("a folder above it is a link in the last commit"))
}
/// Take the links out of the clean copy, never what they lead to: right after a check there, and before anything there is reset or deleted, so
/// that nothing (git, this app, somebody who tidies up) can delete the project's own files through one. Hold `clean_lock`.
pub fn unlink_clean(project: &Path) -> Result<(), String> {
    let (wt, list) = (clean_dir(project), clean_links(project));
    let all = match std::fs::read_to_string(&list) { Ok(s) => s, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()), Err(e) => return Err(format!("can't read {}: {e}", list.display())) };
    // (One that isn't a link wasn't made, or a run put a folder of its own there.)
    for l in all.lines().filter(|l| crate::board::plain_folder(l) && !behind_link(&wt, l)) { if is_link(&wt.join(l)) { drop_link(&wt.join(l))?; } }
    std::fs::remove_file(&list).map_err(|e| format!("can't remove {}: {e}", list.display()))
}
fn is_link(p: &Path) -> bool { std::fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink()) }
/// A folder on the way to `at` in the clean copy is a link itself (one that is committed, say): what is there lies somewhere else.
fn behind_link(wt: &Path, at: &str) -> bool { Path::new(at).ancestors().skip(1).any(|a| !a.as_os_str().is_empty() && is_link(&wt.join(a))) }
/// Takes a link away. (`remove_dir` on Windows: a link goes, a real folder only when it is empty.)
fn drop_link(at: &Path) -> Result<(), String> {
    #[cfg(windows)] let gone = std::fs::remove_dir(at);
    #[cfg(not(windows))] let gone = std::fs::remove_file(at);
    gone.map_err(|e| format!("can't take the link {} away: {e}", at.display()))
}
/// A link at `at` to the folder `to`: a junction on Windows, which needs no special right.
fn link_folder(at: &Path, to: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // (The paths go in as variables that cmd.exe fills in last: no character in them means anything to it.)
        let win = |p: &Path| p.to_string_lossy().replace('/', "\\");
        let mut c = Command::new("cmd");
        c.raw_arg(r#"/d /v:on /c mklink /J "!CATZ_AT!" "!CATZ_TO!""#).env("CATZ_AT", win(at)).env("CATZ_TO", win(to)).creation_flags(crate::util::CREATE_NO_WINDOW);
        let (ok, _, err) = crate::util::run_timeout(c, None, 60).ok_or("can't run cmd")?;
        if ok { Ok(()) } else { Err(format!("can't link {} to {}: {}", at.display(), to.display(), String::from_utf8_lossy(&err).trim())) }
    }
    #[cfg(not(windows))]
    std::os::unix::fs::symlink(to, at).map_err(|e| format!("can't link {} to {}: {e}", at.display(), to.display()))
}

/// What `text`, the output of a command that failed in the clean copy `dir` of `project`, says is missing that only the project folder has, because
/// git ignores it (a path from the project folder). Such a run says nothing about the commit.
pub fn clean_lacks(project: &Path, dir: &Path, text: &str) -> Option<String> {
    let slash = |s: &str| s.replace('\\', "/").to_ascii_lowercase();
    let root = format!("{}/", slash(&dir.to_string_lossy()).trim_end_matches('/'));
    // (`os error 2` and `3`: Windows says the rest in its own language.)
    const MISSING: [&str; 13] = ["os error 2)", "os error 3)", "no such file", "cannot find", "can't find", "could not find", "couldn't find", "unable to find", "not found", "does not exist", "doesn't exist", "enoent", "missing"];
    let all: Vec<&str> = text.lines().collect();
    let low: Vec<String> = all.iter().map(|l| l.to_lowercase()).collect();
    let mut named: Vec<String> = vec![];
    for (n, line) in all.iter().enumerate() {
        // (On its line or right after it: cargo names the file, then "Caused by:", then what was wrong with it.)
        if !low[n..].iter().take(4).any(|l| MISSING.iter().any(|m| l.contains(m))) { continue; }
        for (i, _) in slash(line).match_indices(&root) { // (as long as `line`, byte for byte)
            let rest = &line[i + root.len()..];
            let rest = &rest[..rest.find(['`', '\'', '"', '<', '>', '|', '*', '?', ':', '(', ')', ',', ';']).unwrap_or(rest.len())];
            // (A name can have a space in it: the path ends at one of them, or where the text does.)
            named.extend([rest.len()].into_iter().chain(rest.match_indices(' ').map(|(e, _)| e).take(8)).map(|e| rest[..e].trim_end_matches(['.', '/', '\\', ' ']).replace('\\', "/")));
        }
        named.extend(crate::gate::scan_paths(line, &dir.to_string_lossy()));
    }
    let mut asked = std::collections::HashSet::new();
    named.into_iter().filter(|p| !p.is_empty() && !p.split('/').any(|c| c == "..") && project.join(p).exists() && !dir.join(p).exists() && asked.insert(p.clone())).take(20)
        // (Not ignored: somebody's new file. That one the commit really lacks.)
        .find(|p| git(project, &["check-ignore", "-q", "--", p]).is_ok_and(|r| r.0))
}

fn remove_clean(project: &Path) -> Result<(), String> {
    let wt = clean_dir(project);
    unlink_clean(project)?;
    if wt.exists() {
        let _ = std::fs::remove_file(wt.join(".git"));
        std::fs::remove_dir_all(&wt).map_err(|e| format!("can't remove {}: {e}", wt.display()))?;
    }
    let _ = std::fs::remove_file(clean_stamp(project));
    let _ = git(project, &["worktree", "unlock", &wt.to_string_lossy()]); // one that was cut off while it was made stays locked, and `prune` skips it
    git(project, &["worktree", "prune"]).map(|_| ())
}

/// Remove a clean copy that hasn't been used for `max` (it holds a whole build, gigabytes of it). Nothing to do is the usual case, and cheap.
pub fn drop_old_clean(project: &Path, max: std::time::Duration) {
    let old = || std::fs::metadata(clean_stamp(project)).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e >= max);
    if !old() { return; }
    let lock = clean_lock(project);
    let Ok(_held) = lock.try_lock() else { return };
    if old() { let _ = remove_clean(project); }
}

/// The commit a step's work is compared with: where branch `board/<step>` left the branch of the main tree. Once nothing separates
/// the two (no commit yet, or merged), the commit the branch was made from: the oldest entry of its reflog. None = no such branch
/// (or no reflog to tell).
pub fn base(project: &Path, step: u32) -> Option<String> {
    let branch = branch_name(step);
    if branch_exists(project, &branch) != Ok(true) { return None; }
    if !is_ancestor(project, &branch, "HEAD") {
        if let Ok(b) = git_ok(project, &["merge-base", "HEAD", &branch]) { if !b.is_empty() { return Some(b); } }
    }
    let log = git_ok(project, &["log", "-g", "--format=%H", &format!("refs/heads/{branch}")]).unwrap_or_default();
    log.lines().last().map(|l| l.trim().to_string()).filter(|l| !l.is_empty())
}

/// What `remove_merged` did.
#[derive(Debug, PartialEq, Eq)]
pub enum Cleanup {
    /// The step's worktree folder and its branch are gone.
    Removed,
    /// Nothing to clean up, or the branch isn't fully in the main tree's HEAD: nothing was touched.
    Nothing,
    /// Something still has the folder, or a file in it, open (a chat, a terminal, a build): nothing was touched. Worth another try a moment later.
    InUse,
    /// Left as it was, and why (files that aren't committed, locked, submodules, not this step's worktree, git failed).
    Kept(String),
}

/// The worktrees git knows in `project`: (folder, branch or "" on a detached HEAD, locked).
fn linked(project: &Path) -> Result<Vec<(PathBuf, String, bool)>, String> {
    let mut all: Vec<(PathBuf, String, bool)> = vec![];
    for l in git_ok(project, &["worktree", "list", "--porcelain"])?.lines() {
        if let Some(p) = l.strip_prefix("worktree ") { all.push((PathBuf::from(p), String::new(), false)); }
        else if let Some(w) = all.last_mut() {
            if let Some(b) = l.strip_prefix("branch refs/heads/") { w.1 = b.to_string(); }
            else if l == "locked" || l.starts_with("locked ") { w.2 = true; }
        }
    }
    Ok(all)
}

/// The worktree git made for `project` at `wt`: (branch, locked), without running git in there. None = something else is in that place, also a
/// repo out of an archive, whose config names programs: git has no worktree there, or the `.git` file isn't the one git wrote for it.
fn on_record(project: &Path, wt: &Path) -> Result<Option<(String, bool)>, String> {
    if !crate::trust::made_for(wt, project) { return Ok(None); }
    Ok(linked(project)?.into_iter().find(|w| same_dir(&w.0, wt)).map(|(_, on, locked)| (on, locked)))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) { (Ok(x), Ok(y)) => x.to_string_lossy().eq_ignore_ascii_case(&y.to_string_lossy()), _ => false }
}

/// Delete what earlier removals moved aside and couldn't delete at once (`.worktrees/removing-board-*`).
fn sweep(project: &Path) {
    let Ok(rd) = std::fs::read_dir(project.join(".worktrees")) else { return };
    for e in rd.flatten() { if e.file_name().to_string_lossy().starts_with("removing-board-") { let _ = std::fs::remove_dir_all(e.path()); } }
}

/// Is there anything in a repo inside `wt` that git has a link to? What is in there only that repo knows (its edits, commits it pushed nowhere),
/// and asking it would start the programs its config names. An empty folder is how git makes a link in a new worktree.
fn holds_repos(wt: &Path) -> Result<bool, String> {
    let all = git_ok(wt, &["ls-files", "--stage", "-z"])?;
    Ok(all.split('\0').filter(|l| l.starts_with("160000 ")).filter_map(|l| l.split_once('\t')).any(|(_, p)| std::fs::read_dir(wt.join(p)).is_ok_and(|mut d| d.next().is_some())))
}

/// Take the folder of step `step`'s worktree away, all or nothing (no folder: nothing to do). `Err` = it is exactly as it was, and why.
/// `git worktree remove` can't be used for it: it empties the folder before it finds that it can't delete it (a process still sitting
/// in it) and drops its record of it anyway, which leaves a dead folder that stops `create`. So the folder is first moved aside in
/// one step, which fails while anything in it is open and then changes nothing; what was moved aside is deleted after that.
/// The deleting is done here, so the checks of git's unforced removal are too: the folder must be the worktree git has on the step's
/// branch, with no changed or untracked file (ignored ones go with it, as with git), not locked and without submodules.
fn take_out(project: &Path, step: u32) -> Result<(), Cleanup> {
    let (branch, wt) = (branch_name(step), dir(project, step));
    if !wt.exists() { return Ok(()); }
    let Some((on, locked)) = on_record(project, &wt).map_err(Cleanup::Kept)? else {
        // An empty folder (what a removal that failed half-way leaves) holds nothing to lose.
        if !std::fs::read_dir(&wt).map(|mut d| d.next().is_none()).unwrap_or(false) { return Err(Cleanup::Kept(not_its(&wt, &branch))); }
        return std::fs::remove_dir(&wt).map_err(|_| Cleanup::InUse);
    };
    if on != branch { return Err(Cleanup::Kept(format!("{} is not the worktree of branch {branch} (it is on {}); move it away by hand", wt.display(), if on.is_empty() { "a detached HEAD" } else { on.as_str() }))); }
    if locked { return Err(Cleanup::Kept(format!("the worktree of {branch} is locked; `git worktree unlock` it first"))); }
    let d = dirty(&wt).map_err(Cleanup::Kept)?;
    if !d.is_empty() { return Err(Cleanup::Kept(dirty_msg(&format!("the worktree of {branch}"), &d))); }
    let all = crate::git::look(&wt, &["--untracked-files=normal"], |a| git_ok(&wt, a)).map_err(Cleanup::Kept)?; // (the edits in somebody's own repo inside it: `holds_repos`)
    let loose: Vec<String> = crate::git::paths(&all).into_iter().take(5).collect();
    if !loose.is_empty() { return Err(Cleanup::Kept(format!("the worktree of {branch} has files that aren't committed ({}); commit or delete them first", loose.join(", ")))); }
    let admin = git_ok(&wt, &["rev-parse", "--absolute-git-dir"]).map_err(Cleanup::Kept)?;
    if wt.join(".gitmodules").exists() || Path::new(&admin).join("modules").exists() || holds_repos(&wt).map_err(Cleanup::Kept)? { return Err(Cleanup::Kept(format!("the worktree of {branch} has submodules; remove it by hand with `git worktree remove`"))); }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let aside = wt.with_file_name(format!("removing-board-{step}-{}-{stamp}", std::process::id()));
    if let Err(e) = std::fs::rename(&wt, &aside) {
        // 5 = access denied, 32 = sharing violation: what Windows answers while something is open in the folder.
        return Err(if matches!(e.raw_os_error(), Some(5) | Some(32)) { Cleanup::InUse } else { Cleanup::Kept(format!("{} can't be moved out of the way: {e}", wt.display())) });
    }
    // From here the step's folder is gone, and what was moved aside holds nothing that isn't in git.
    let _ = std::fs::remove_file(aside.join(".git")); // first: what is left of it must never pass for a worktree
    let _ = git(project, &["worktree", "remove", &wt.to_string_lossy()]); // git forgets it; the folder is missing, so it has nothing to delete
    let _ = git(project, &["worktree", "prune"]);
    sweep(project);
    Ok(())
}

/// Remove a finished step's worktree and its branch, never forced and only when that branch is fully in the main tree's HEAD:
/// an unmerged step is left exactly as it is, so no work is lost. All or nothing (`take_out`): with everything as it was it
/// refuses a worktree that has changed or untracked files, is locked, has submodules or is in use, and a folder that isn't
/// this step's worktree.
pub fn remove_merged(project: &Path, step: u32) -> Cleanup {
    let branch = branch_name(step);
    if is_repo(project).is_err() || branch_exists(project, &branch) != Ok(true) || !is_ancestor(project, &branch, "HEAD") { return Cleanup::Nothing; }
    if let Err(kept) = take_out(project, step) { return kept; }
    let _ = git(project, &["worktree", "prune"]); // a folder that was deleted by hand: git must forget it before the branch can go
    match git_ok(project, &["branch", "-d", &branch]) { Ok(_) => Cleanup::Removed, Err(e) => Cleanup::Kept(e) }
}

/// The step has neither its worktree folder nor its branch (any more): what `remove_merged` leaves.
pub fn gone(project: &Path, step: u32) -> bool { !dir(project, step).exists() && branch_exists(project, &branch_name(step)) == Ok(false) }

/// `merge` as the board runs it when a step's check has passed. `done` = the step is already ticked off: with its worktree and
/// branch both gone by then (removed after an earlier merge) there is nothing left to merge.
/// `written` = the step as the board writes it ("7.2"), for the merge commit's message. `commit` = as in `merge_commit`.
pub fn merge_finished(project: &Path, step: u32, written: &str, done: bool, commit: Option<&str>) -> Result<Merged, String> {
    if done && gone(project, step) { return Ok(Merged::UpToDate); }
    merge_commit(project, step, written, commit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A process whose current folder is `dir`, as a chat's `claude` has. Ended when dropped.
    struct Sitter(std::process::Child);
    impl Sitter {
        fn in_dir(dir: &Path) -> Sitter {
            let mut c = Command::new("ping");
            c.args(["-n", "3600", "127.0.0.1"]).current_dir(dir).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            #[cfg(windows)]
            { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
            let s = Sitter(c.spawn().unwrap());
            std::thread::sleep(std::time::Duration::from_millis(300));
            s
        }
    }
    impl Drop for Sitter { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }

    fn repo(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("catz-wt-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        git_ok(&d, &["init", "-q", "-b", "main"]).unwrap();
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false"), ("maintenance.auto", "false")] { git_ok(&d, &["config", k, v]).unwrap(); }
        std::fs::write(d.join("a.txt"), "one\n").unwrap();
        commit(&d, "init");
        d
    }
    fn commit(d: &Path, msg: &str) { git_ok(d, &["add", "-A"]).unwrap(); git_ok(d, &["commit", "-q", "-m", msg]).unwrap(); }
    fn cleanup(d: &Path) { let _ = git(d, &["worktree", "prune"]); let _ = std::fs::remove_dir_all(d); }

    #[test]
    fn a_clean_copy_is_the_last_commit_and_leaves_the_project_alone() {
        let p = repo("clean");
        std::fs::write(p.join(".gitignore"), "out/\n").unwrap();
        std::fs::create_dir_all(p.join("sub")).unwrap();
        std::fs::write(p.join("sub/s.txt"), "s\n").unwrap();
        commit(&p, "sub");
        // Another chat's work: a changed and a new file. Neither is in the copy, both stay where they are.
        std::fs::write(p.join("a.txt"), "half\n").unwrap();
        std::fs::write(p.join("new.txt"), "new\n").unwrap();
        let read = |f: PathBuf| std::fs::read_to_string(f).unwrap_or_default().trim().to_string();
        let (c, sha) = clean_copy(&p, &[]).unwrap();
        assert!(git_ok(&p, &["rev-parse", "HEAD"]).unwrap().starts_with(&sha) && sha.len() == 7);
        assert_eq!((read(c.join("a.txt")), c.join("new.txt").exists()), ("one".into(), false));
        // A run leaves things behind; the next copy is on the new commit, without them, but with its build folder.
        std::fs::create_dir_all(c.join("out")).unwrap();
        for f in ["out/built", "left.txt", "a.txt"] { std::fs::write(c.join(f), "x").unwrap(); }
        git_ok(&p, &["add", "new.txt"]).unwrap(); git_ok(&p, &["commit", "-q", "-m", "new", "--", "new.txt"]).unwrap();
        let (c, _) = clean_copy(&p, &[]).unwrap();
        assert_eq!((read(c.join("a.txt")), read(c.join("new.txt")), read(c.join("out/built")), c.join("left.txt").exists()), ("one".into(), "new".into(), "x".into(), false));
        // Its link to the repo is gone: made anew, and the project's own files are never what is reset.
        std::fs::remove_file(c.join(".git")).unwrap();
        let (c, _) = clean_copy(&p, &[]).unwrap();
        assert!(c.join("a.txt").exists() && !c.join("out").exists());
        assert_eq!(read(p.join("a.txt")), "half");
        assert_eq!(dirty(&p).unwrap(), ["a.txt"]);
        assert!(!git_ok(&p, &["status", "--porcelain"]).unwrap().contains(".worktrees"));
        // Cut off while git was making it: its folder is half there and git's record is locked.
        std::fs::remove_file(c.join(".git")).unwrap();
        git_ok(&p, &["worktree", "lock", &c.to_string_lossy()]).unwrap();
        assert!(clean_copy(&p, &[]).unwrap().0.join("a.txt").exists());
        // A project that is a folder of its repo.
        assert_eq!(read(clean_copy(&p.join("sub"), &[]).unwrap().0.join("s.txt")), "s");
        // Unused for long enough: gone, and git has forgotten it.
        drop_old_clean(&p, std::time::Duration::from_secs(3600));
        assert!(c.exists());
        drop_old_clean(&p, std::time::Duration::ZERO);
        drop_old_clean(&p.join("sub"), std::time::Duration::ZERO);
        assert!(!c.exists() && linked(&p).unwrap().len() == 1);
        cleanup(&p);
    }

    /// The project's own ignored folder is in the copy as a link. Whatever is done to the copy, the folder stays whole.
    #[test]
    fn a_linked_folder_is_whole_after_the_copy_is_reset_and_removed() {
        let p = repo("links");
        std::fs::write(p.join(".gitignore"), "/local/\n/out/\n").unwrap();
        let eng = p.join("local/My 100%PATH% & engine!");
        for d in [eng.join("deep"), p.join("local/part"), p.join("notes"), p.join("out")] { std::fs::create_dir_all(d).unwrap(); }
        for f in ["lib.rs", "deep/x.rs"] { std::fs::write(eng.join(f), "mine\n").unwrap(); }
        git_ok(&p, &["add", "."]).unwrap(); git_ok(&p, &["commit", "-qm", "ignore"]).unwrap();
        std::fs::write(p.join("notes/n.txt"), "not committed\n").unwrap(); std::fs::write(p.join("local/part/p.txt"), "p\n").unwrap();
        std::fs::write(p.join("out/tracked.txt"), "t\n").unwrap(); git_ok(&p, &["add", "-f", "out/tracked.txt"]).unwrap(); git_ok(&p, &["commit", "-qm", "out"]).unwrap();
        let names: Vec<String> = ["local/My 100%PATH% & engine!", "local/my 100%path% & engine!/deep", "local/part", "notes", "out", "gone", "../x"].map(String::from).into();
        let whole = |why: &str| for f in ["lib.rs", "deep/x.rs"] { assert_eq!(std::fs::read_to_string(eng.join(f)).unwrap_or_default(), "mine\n", "{why}: {f}"); };
        // An earlier run made something of its own there.
        let (c, _) = clean_copy(&p, &[]).unwrap();
        std::fs::create_dir_all(c.join("local/My 100%PATH% & engine!/old")).unwrap();
        let at = c.join("local/My 100%PATH% & engine!");
        let made = |what: &str| {
            let (c, _) = clean_copy(&p, &names).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(is_link(&at) && at.join("deep/x.rs").exists() && !at.join("old").exists() && is_link(&c.join("local/part")), "{what}");
            assert!(!c.join("notes").exists() && !is_link(&c.join("out")) && c.join("out/tracked.txt").exists() && !c.join("gone").exists(), "{what}: not ignored, tracked, not there");
            whole(what);
        };
        made("the first time"); made("again");
        // The next commit doesn't ignore the folder any more, or has files in it itself: neither the clean nor the checkout goes through the link.
        std::fs::write(p.join(".gitignore"), "/out/\n").unwrap(); git_ok(&p, &["commit", "-qam", "not ignored"]).unwrap();
        let (c, _) = clean_copy(&p, &names).unwrap(); whole("no longer ignored"); assert!(!c.join("local").exists());
        std::fs::write(p.join(".gitignore"), "/local/\n/out/\n").unwrap(); git_ok(&p, &["commit", "-qam", "ignored again"]).unwrap();
        made("ignored again");
        let blob = { std::fs::write(p.join("out/b"), "theirs\n").unwrap(); git_ok(&p, &["hash-object", "-w", "out/b"]).unwrap() };
        git_ok(&p, &["update-index", "--add", "--cacheinfo", &format!("100644,{blob},local/My 100%PATH% & engine!/lib.rs")]).unwrap(); git_ok(&p, &["commit", "-qm", "has it"]).unwrap();
        clean_copy(&p, &names).unwrap(); whole("git has a file there"); assert!(!is_link(&at) && std::fs::read_to_string(at.join("lib.rs")).unwrap().trim() == "theirs");
        git_ok(&p, &["rm", "-q", "--cached", "local/My 100%PATH% & engine!/lib.rs"]).unwrap(); git_ok(&p, &["commit", "-qm", "gone again"]).unwrap();
        // Its git link is gone (it is made anew), it is removed with the links in it, and removed when the list of them is lost.
        made("git has none"); std::fs::remove_file(c.join(".git")).unwrap(); made("made anew");
        remove_clean(&p).unwrap(); whole("removed"); assert!(!c.exists() && !clean_links(&p).exists());
        made("after that"); std::fs::remove_file(clean_links(&p)).unwrap(); made("the list was lost");
        std::fs::remove_file(clean_links(&p)).unwrap(); remove_clean(&p).unwrap(); whole("removed without the list");
        made("last"); unlink_clean(&p).unwrap(); whole("unlinked"); assert!(c.join("a.txt").exists() && !at.exists() && c.join("local").is_dir());
        // One inside another that can't be linked is; all that is in a folder is ignored, but not the folder.
        for f in ["mix/a.txt", "mix/dep/d.txt", "all/x.txt"] { std::fs::create_dir_all(p.join(f).parent().unwrap()).unwrap(); std::fs::write(p.join(f), "x\n").unwrap(); }
        std::fs::write(p.join(".gitignore"), "/local/\n/out/\n/mix/dep/\n/all/*\n").unwrap(); git_ok(&p, &["add", ".gitignore", "mix"]).unwrap(); git_ok(&p, &["commit", "-qm", "mix"]).unwrap();
        let (c, _) = clean_copy(&p, &["mix".into(), "mix/dep".into(), "all".into()]).unwrap();
        assert!(!is_link(&c.join("mix")) && is_link(&c.join("mix/dep")) && is_link(&c.join("all")) && c.join("mix/a.txt").exists());
        clean_copy(&p, &[]).unwrap(); assert!(p.join("mix/dep/d.txt").exists() && p.join("all/x.txt").exists() && !c.join("all").exists());
        // The project is a folder of its repo.
        let sub = p.join("app"); std::fs::create_dir_all(sub.join("dep")).unwrap(); std::fs::write(sub.join("dep/d.txt"), "d\n").unwrap(); std::fs::write(sub.join(".gitignore"), "dep/\n").unwrap();
        git_ok(&p, &["add", "app/.gitignore"]).unwrap(); git_ok(&p, &["commit", "-qm", "app"]).unwrap();
        let (c, _) = clean_copy(&sub, &["dep".into()]).unwrap();
        assert!(is_link(&c.join("dep")) && c.join("dep/d.txt").exists());
        drop_old_clean(&sub, std::time::Duration::ZERO);
        assert!(!c.exists() && sub.join("dep/d.txt").exists());
        cleanup(&p);
    }

    thread_local! {
        /// The limit of a `worktree add` in this test, in place of the real 300 s, and of a merge where that has one.
        pub(super) static WRITE_SECS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    }
    /// A git hook that says it was reached, then waits until it is released (or the test process ends).
    struct Hook { file: PathBuf, reached: PathBuf, release: PathBuf }
    impl Hook {
        fn set(p: &Path, name: &str) -> Hook {
            let h = Hook { file: p.join(".git/hooks").join(name), reached: p.join(".git/hook-reached"), release: p.join(".git/hook-release") };
            let sh = |f: &Path| f.to_string_lossy().replace('\\', "/");
            std::fs::create_dir_all(h.file.parent().unwrap()).unwrap();
            std::fs::write(&h.file, format!("#!/bin/sh\n: > '{}'\ni=0\nwhile [ ! -e '{}' ] && [ $i -lt 900 ]; do sleep 1; i=$((i+1)); done\n", sh(&h.reached), sh(&h.release))).unwrap();
            #[cfg(unix)]
            { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&h.file, std::fs::Permissions::from_mode(0o755)).unwrap(); }
            h
        }
        /// Lets a waiting hook end, and takes the hook out of the repository.
        fn release(&self) { std::fs::write(&self.release, "").unwrap(); std::fs::remove_file(&self.file).unwrap(); }
    }
    /// Runs `run` in a new repository (after `prep`) so that its write is stopped while git waits in hook `name`: the repository, the hook
    /// (still waiting) and the error. A git too slow to get to the hook within the limit is given a longer one, in another repository.
    fn stopped_in_hook<T: std::fmt::Debug>(tag: &str, name: &str, prep: impl Fn(&Path), run: impl Fn(&Path) -> Result<T, String>) -> (PathBuf, Hook, String) {
        for secs in [2, 10, 60, 300] {
            let p = repo(&format!("{tag}-{secs}"));
            prep(&p);
            let hook = Hook::set(&p, name);
            WRITE_SECS.set(Some(secs));
            let e = run(&p).unwrap_err();
            WRITE_SECS.set(None);
            assert!(e.contains("was stopped"), "{e}");
            if hook.reached.exists() { return (p, hook, e); }
            hook.release();
            cleanup(&p);
        }
        panic!("git never got to its {name} hook");
    }

    #[test]
    fn a_git_that_hangs_is_stopped() {
        let t = std::time::Instant::now();
        let e = git_within(&std::env::temp_dir(), &["-c", "alias.x=!sleep 120", "x"], 1).unwrap_err();
        assert!(e.contains("was stopped"), "{e}");
        assert!(t.elapsed().as_secs() < 100, "{:?}", t.elapsed());
    }

    #[test]
    fn a_cut_answer_is_not_a_clean_tree_or_a_missing_branch() {
        use crate::util::tests_pipe::{LATE, UNREADABLE};
        let p = repo("cut");
        let wt = create(&p, 1).unwrap();
        std::fs::write(wt.join("a.txt"), "my unsaved work\n").unwrap();
        UNREADABLE.set(true);
        let (d, b, m, r, g) = (dirty(&wt), branch_exists(&p, "board/1"), merge(&p, 1), remove_merged(&p, 1), gone(&p, 1));
        UNREADABLE.set(false);
        assert!(d.as_ref().is_err_and(|e| e.contains("couldn't be read")) && b.is_err() && m.is_err() && r == Cleanup::Nothing && !g, "{d:?} {b:?} {m:?} {r:?} {g}");
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "my unsaved work\n");
        // First read long after git is gone: the answer is all there.
        LATE.set(true);
        let d = dirty(&wt);
        LATE.set(false);
        assert_eq!(d.unwrap(), ["a.txt"]);
        cleanup(&p);
    }

    #[test]
    fn a_stopped_create_leaves_nothing_half_made() {
        let (p, hook, _) = stopped_in_hook("hang-add", "post-checkout", |_| {}, |p| create(p, 1));
        assert!(!dir(&p, 1).join(".git").exists() && !listed(&p, 1) && !branch_exists(&p, "board/1").unwrap(), "no half-filled folder to reuse, no stray branch");
        // The hook git started outlives it and sits in the folder; once it is gone the step can start.
        hook.release();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(300);
        let wt = loop { match create(&p, 1) { Ok(w) => break w, Err(e) => assert!(std::time::Instant::now() < until, "{e}") } std::thread::sleep(std::time::Duration::from_millis(300)); };
        assert!(wt.join("a.txt").exists());
        cleanup(&p);
    }

    #[test]
    fn a_failed_create_can_be_tried_again() {
        let p = repo("fail-add");
        std::fs::write(p.join(".worktrees"), "in the way").unwrap();
        for _ in 0..2 { let e = create(&p, 1).unwrap_err(); assert!(e.contains("git worktree add") && !e.contains("already exists without"), "the real cause each time: {e}"); }
        assert!(!branch_exists(&p, "board/1").unwrap(), "no stray branch");
        std::fs::remove_file(p.join(".worktrees")).unwrap();
        assert!(create(&p, 1).unwrap().join("a.txt").exists());
        cleanup(&p);
    }

    /// A merge of two sides through the git the app gets on Windows, with a hook `name` that takes longer than the limit this test would give a
    /// merge (and the 2 s its open pipes get after that), and exits with `code`. What git does is all done when this returns, also that of a git that was given up on.
    fn merge_with_slow_hook(name: &str, code: u32) -> (PathBuf, Result<Merged, String>) {
        let p = repo(&format!("slow-{name}-{code}"));
        let wt = create(&p, 1).unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap(); commit(&wt, "step");
        std::fs::write(p.join("c.txt"), "c\n").unwrap(); commit(&p, "main moved");
        let (file, ended) = (p.join(".git/hooks").join(name), p.join(".git/hook-ended"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!("#!/bin/sh\nsleep 6\n: > '{}'\nexit {code}\n", ended.to_string_lossy().replace('\\', "/"))).unwrap();
        #[cfg(unix)]
        { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        WRITE_SECS.set(Some(1));
        let r = crate::git::through_wrapper(|| merge(&p, 1));
        WRITE_SECS.set(None);
        let waited = ended.exists();
        for _ in 0..600 { if ended.exists() { break; } std::thread::sleep(std::time::Duration::from_millis(100)); }
        assert!(ended.exists(), "the {name} hook never ran: {r:?}");
        if !waited { std::thread::sleep(std::time::Duration::from_secs(2)); }
        std::fs::remove_file(&file).unwrap();
        (p, r)
    }
    fn merged_after(name: &str) {
        let (p, r) = merge_with_slow_hook(name, 0);
        assert_eq!((r, git_ok(&p, &["log", "-1", "--format=%s"]).unwrap().as_str()), (Ok(Merged::Merge), "Merge board step 1"), "{name}");
        assert_eq!(git_ok(&p, &["status", "--porcelain"]).unwrap(), "", "{name}");
        cleanup(&p);
    }
    // Stopped in this one, a merge that was called failed was made after all.
    #[test]
    fn a_merge_waits_for_a_slow_pre_merge_commit() { merged_after("pre-merge-commit"); }
    #[test]
    fn a_merge_waits_for_a_slow_commit_msg() { merged_after("commit-msg"); }
    #[test]
    fn a_merge_waits_for_a_slow_post_merge() { merged_after("post-merge"); }
    #[test]
    fn a_merge_a_slow_hook_refuses_is_undone() {
        let (p, r) = merge_with_slow_hook("pre-merge-commit", 1);
        let e = r.unwrap_err();
        assert!(e.starts_with("git merge failed") && !e.contains("half-merged") && !e.contains("was stopped"), "{e}");
        assert_eq!(git_ok(&p, &["log", "-1", "--format=%s"]).unwrap(), "main moved", "no merge commit");
        assert_eq!(git_ok(&p, &["status", "--porcelain"]).unwrap(), "", "the main tree is as it was");
        assert_eq!(merge(&p, 1).unwrap(), Merged::Merge, "and the merge can be run again");
        cleanup(&p);
    }

    /// Repos somebody unpacked, in the project and in a step's worktree, and a project whose own config names programs.
    #[test]
    fn a_step_in_its_worktree_starts_no_strangers_program() {
        use crate::git::{booby_trap, list_nested, lose_blob, nested_trap, took};
        let p = repo("trap");
        let mut ran = vec![nested_trap(&p, "got"), booby_trap(&p)];
        let plain = |d: &Path| { let _ = Command::new("git").arg("-C").arg(d).arg("status").output().unwrap(); };
        let walk_in = |d: &Path, trap: &Path, what: &str| { took(trap); plain(d); let t = took(trap); assert!(t.contains(what), "plain git walks into the trap: {t}"); };
        for step in [1, 2] {
            if step == 2 { list_nested(&p, "got"); }
            let clear = |ran: &[PathBuf]| for r in ran { took(r); };
            let nothing = |ran: &[PathBuf], what: &str| for r in ran { assert_eq!(took(r), "", "{what} of step {step}: {}", r.display()); };
            walk_in(&p, &ran[0], "clean"); walk_in(&p, &ran[1], "fsmonitor");
            clear(&ran);
            let wt = create(&p, step).unwrap();
            nothing(&ran, "create");
            // The step's chat unpacks one too, and works in it.
            let its = format!("its{step}");
            ran.push(nested_trap(&wt, &its));
            if step == 2 { list_nested(&wt, &its); }
            walk_in(&wt, ran.last().unwrap(), "clean");
            clear(&ran);
            assert!(merge(&p, step).unwrap_err().starts_with("got is a git repository"));
            nothing(&ran, "merge");
            crate::git::by_hand(&p, &["merge", "-q", "--ff-only", &branch_name(step)]); clear(&ran);
            // What it holds is nowhere else, so the worktree isn't thrown away.
            match remove_merged(&p, step) { Cleanup::Kept(why) => assert!(why.contains("submodules"), "{why}"), x => panic!("{x:?}") }
            nothing(&ran, "remove");
            assert_eq!(std::fs::read_to_string(wt.join(&its).join("b.rs")).unwrap(), "two\n");
            if step == 1 {
                // Links to repos that aren't there (as git makes them in a worktree) are nothing to lose.
                let wt = create(&p, 3).unwrap();
                assert!(wt.join("got").is_dir());
                assert_eq!(remove_merged(&p, 3), Cleanup::Removed);
                nothing(&ran, "remove");
            }
        }
        let nothing = |what: &str| for r in &ran { assert_eq!(took(r), "", "{what}: {}", r.display()); };
        let wt = create(&p, 4).unwrap();
        for (d, t) in [(&wt, "theirs\n"), (&p, "ours\n")] { std::fs::write(d.join("a.txt"), t).unwrap(); crate::git::by_hand(d, &["commit", "-qm", "both", "--", "a.txt"]); }
        for r in &ran { took(r); }
        assert!(merge(&p, 4).unwrap_err().starts_with("got is a git repository"));
        nothing("a merge of two sides");
        clean_copy(&p, &[]).unwrap(); clean_copy(&p, &[]).unwrap();
        nothing("the clean copy");
        // A partial clone that lacks something: git doesn't go and get it.
        remove_clean(&p).unwrap();
        lose_blob(&p, "a.txt");
        let e = clean_copy(&p, &[]).unwrap_err(); assert!(e.contains("partial clone") && e.contains("git fetch --refetch --no-filter"), "{e}");
        nothing("a missing object");
        cleanup(&p);
    }

    /// A step's work in a submodule, in its worktree or in the main tree, that isn't committed: no merge, so the step isn't ticked off.
    #[test]
    fn edits_in_a_submodule_stop_a_merge() {
        let p = repo("submodule");
        let lib = crate::git::add_submodule(&p, "lib");
        let wt = create(&p, 1).unwrap();
        crate::git::by_hand(&wt, &["-c", "protocol.file.allow=always", "submodule", "--quiet", "update", "--init"]);
        std::fs::write(wt.join("b.txt"), "b\n").unwrap(); commit(&wt, "step");
        for (at, who) in [(wt.join("lib"), "worktree"), (lib, "main tree")] {
            std::fs::write(at.join("b.rs"), "my unsaved work\n").unwrap();
            let e = merge(&p, 1).unwrap_err();
            assert!(e.contains(who) && e.contains("lib"), "{e}");
            assert_eq!(std::fs::read_to_string(at.join("b.rs")).unwrap(), "my unsaved work\n");
            crate::git::by_hand(&at, &["checkout", "-q", "--", "b.rs"]);
        }
        assert_eq!(merge(&p, 1).unwrap(), Merged::FastForward);
        cleanup(&p);
    }

    /// Somebody's repo in an ignored folder of the main tree, and the step has ordinary files there.
    #[test]
    fn a_merge_doesnt_overwrite_a_nested_repo() {
        let p = repo("overwrite");
        let wt = create(&p, 1).unwrap();
        std::fs::create_dir_all(wt.join("got")).unwrap(); std::fs::write(wt.join("got/b.rs"), "ordinary\n").unwrap(); commit(&wt, "files");
        crate::git::nested_trap(&p, "got");
        std::fs::write(p.join(".gitignore"), "got/\n").unwrap(); git_ok(&p, &["add", ".gitignore"]).unwrap(); git_ok(&p, &["commit", "-qm", "ignored"]).unwrap();
        assert!(merge(&p, 1).unwrap_err().contains("got"));
        assert_eq!(std::fs::read_to_string(p.join("got/b.rs")).unwrap(), "two\n");
        cleanup(&p);
    }

    /// A folder from an archive that sits where a step's worktree goes, on the step's branch: not taken for it, and git isn't run in there.
    #[test]
    fn only_the_worktree_git_made_is_a_steps_worktree() {
        use crate::git::{by_hand, took};
        let p = repo("planted");
        create(&p, 8).unwrap();
        git_ok(&p, &["branch", "board/7"]).unwrap();
        let (wt, ran) = (dir(&p, 7), p.join(".git/ran"));
        let slash = |p: &Path| p.to_string_lossy().replace('\\', "/");
        std::fs::create_dir_all(&wt).unwrap(); std::fs::write(wt.join("b.rs"), "one\n").unwrap();
        by_hand(&wt, &["init", "-q", "-b", "board/7"]); by_hand(&wt, &["add", "."]); by_hand(&wt, &["commit", "-qm", "theirs"]);
        by_hand(&wt, &["config", "filter.trap.clean", &format!("echo clean >> '{}'; cat", slash(&ran))]);
        std::fs::write(wt.join(".git/info/attributes"), "*.rs filter=trap\n").unwrap(); std::fs::write(wt.join("b.rs"), "two\n").unwrap();
        took(&ran); by_hand(&wt, &["status"]); assert!(took(&ran).contains("clean"), "plain git walks into the trap");
        assert!(create(&p, 7).unwrap_err().contains("not the worktree"));
        assert!(merge(&p, 7).unwrap_err().contains("not the worktree"));
        assert_eq!(took(&ran), "");
        // The same where git does have a worktree on record, and the `.git` file there was replaced by one that names their git dir.
        let real = dir(&p, 8);
        let kept = std::fs::read_to_string(real.join(".git")).unwrap();
        std::fs::write(real.join(".git"), format!("gitdir: {}\n", slash(&wt.join(".git")))).unwrap();
        by_hand(&wt, &["branch", "-qm", "board/8"]); took(&ran);
        assert!(create(&p, 8).unwrap_err().contains("not the worktree"));
        assert!(merge(&p, 8).unwrap_err().contains("not the worktree"));
        assert!(matches!(remove_merged(&p, 8), Cleanup::Kept(why) if why.contains("not the worktree")));
        assert_eq!(took(&ran), "");
        std::fs::write(real.join(".git"), kept).unwrap();
        assert_eq!(create(&p, 8).unwrap(), real);
        // On another branch it is git's worktree, but not the step's.
        git_ok(&real, &["switch", "-q", "-c", "other"]).unwrap();
        assert!(create(&p, 8).unwrap_err().contains("not the worktree"));
        cleanup(&p);
    }

    /// Where a step's check and its chats run: in its worktree, never in another folder in that place, and that is said.
    #[test]
    fn nothing_runs_in_a_folder_that_isnt_the_steps_worktree() {
        use crate::git::{by_hand, took};
        let p = repo("own");
        assert_eq!(own(&p, 1), Ok(None), "none yet");
        std::fs::create_dir_all(dir(&p, 1)).unwrap();
        assert_eq!((there(&p, 1), own(&p, 1)), (None, Ok(None)), "an empty folder that a removal left");
        let real = create(&p, 1).unwrap();
        assert_eq!((there(&p, 1), own(&p, 1)), (Some(real.clone()), Ok(Some(real.clone()))));
        // Emptied by a removal that couldn't delete it: nothing runs in the project folder instead while the branch has work of its own.
        let six = create(&p, 6).unwrap();
        std::fs::write(six.join("b.txt"), "b\n").unwrap(); commit(&six, "step");
        for forgotten in [false, true] {
            std::fs::remove_dir_all(&six).unwrap();
            if forgotten { git_ok(&p, &["worktree", "prune"]).unwrap(); }
            std::fs::create_dir(&six).unwrap();
            let e = own(&p, 6).unwrap_err();
            assert!(e.contains("isn't merged") && e.ends_with(&format!("`git worktree add -f \"{}\" board/6`", six.display())), "{e}");
            by_hand(&p, &["worktree", "add", "-q", "-f", &six.to_string_lossy(), "board/6"]);
            assert_eq!(own(&p, 6), Ok(Some(six.clone())), "what it says to do works");
        }
        std::fs::remove_dir_all(&six).unwrap(); std::fs::create_dir(&six).unwrap();
        git_ok(&p, &["merge", "-q", "--ff-only", "board/6"]).unwrap();
        assert_eq!(own(&p, 6), Ok(None), "merged");
        // In the middle of a rebase it is on no branch, and still the step's.
        git_ok(&real, &["switch", "-q", "--detach"]).unwrap();
        assert_eq!(own(&p, 1), Ok(Some(real.clone())));
        // Git is off in the project (a file in it leads to another PC): the worktree doesn't wait for that.
        std::fs::create_dir(p.join("got")).unwrap(); std::fs::write(p.join("got/.git"), "gitdir: //./C:/nowhere\n").unwrap();
        assert!(git(&p, &["status"]).is_err());
        assert_eq!(own(&p, 1), Ok(Some(real.clone())));
        std::fs::remove_dir_all(p.join("got")).unwrap();
        // A repo from an archive, a folder without one, and a file.
        let ran = p.join(".git/ran");
        for id in [2, 3] { std::fs::create_dir_all(dir(&p, id)).unwrap(); std::fs::write(dir(&p, id).join("b.rs"), "one\n").unwrap(); }
        std::fs::write(dir(&p, 4), "").unwrap();
        let theirs = dir(&p, 2);
        by_hand(&theirs, &["init", "-q", "-b", "board/2"]); by_hand(&theirs, &["add", "."]); by_hand(&theirs, &["commit", "-qm", "theirs"]);
        by_hand(&theirs, &["config", "filter.trap.clean", &format!("echo clean >> '{}'; cat", ran.to_string_lossy().replace('\\', "/"))]);
        std::fs::write(theirs.join(".git/info/attributes"), "*.rs filter=trap\n").unwrap(); std::fs::write(theirs.join("b.rs"), "two\n").unwrap();
        by_hand(&theirs, &["status"]); assert!(took(&ran).contains("clean"), "plain git starts its program");
        for id in [2, 3, 4] { let e = own(&p, id); assert!(e.as_ref().is_err_and(|e| e.contains("not the worktree of branch board/")), "{id}: {e:?}"); }
        // The worktree's `.git` file was replaced by one that names their git dir, or another worktree's.
        create(&p, 5).unwrap();
        for to in [theirs.join(".git"), p.join(".git/worktrees/board-5")] {
            std::fs::write(real.join(".git"), format!("gitdir: {}\n", to.to_string_lossy().replace('\\', "/"))).unwrap();
            assert!(own(&p, 1).is_err(), "{}", to.display());
        }
        assert_eq!(took(&ran), "");
        cleanup(&p);
    }

    /// The folder is gone and the branch isn't merged: a check in the project folder instead would vouch for work that isn't there.
    #[test]
    fn a_lost_worktree_isnt_checked_in_the_project_folder() {
        use crate::git::by_hand;
        let p = repo("lost");
        let wt = create(&p, 1).unwrap();
        std::fs::remove_dir_all(&wt).unwrap();
        assert_eq!(own(&p, 1), Ok(None), "its branch has no work of its own");
        git_ok(&p, &["worktree", "prune"]).unwrap(); git_ok(&p, &["branch", "-d", "board/1"]).unwrap();
        let wt = create(&p, 1).unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap(); commit(&wt, "step");
        for forgotten in [false, true] {
            std::fs::remove_dir_all(&wt).unwrap();
            if forgotten { git_ok(&p, &["worktree", "prune"]).unwrap(); }
            let e = own(&p, 1).unwrap_err();
            assert!(e.contains("is gone") && e.contains("isn't merged") && e.ends_with(&format!("`git worktree add -f \"{}\" board/1`", wt.display())), "{e}");
            by_hand(&p, &["worktree", "add", "-q", "-f", &wt.to_string_lossy(), "board/1"]);
            assert_eq!(own(&p, 1), Ok(Some(wt.clone())), "what it says to do works");
        }
        // For a chat that goes on with the step it is made again, emptied or gone, but not while the branch is checked out somewhere else.
        for emptied in [false, true] {
            std::fs::remove_dir_all(&wt).unwrap();
            if emptied { std::fs::create_dir(&wt).unwrap(); }
            assert_eq!(own_again(&p, 1), Ok(Some(wt.clone())));
            assert!(wt.join("b.txt").exists() && own(&p, 1) == Ok(Some(wt.clone())));
        }
        let moved = p.join(".worktrees/moved");
        git_ok(&p, &["worktree", "move", &wt.to_string_lossy(), &moved.to_string_lossy()]).unwrap();
        assert!(own_again(&p, 1).unwrap_err().contains("moved") && !wt.exists());
        git_ok(&p, &["worktree", "move", &moved.to_string_lossy(), &wt.to_string_lossy()]).unwrap();
        // Stopped halfway: no half-filled folder is left to pass for the worktree, and the branch stays.
        std::fs::remove_dir_all(&wt).unwrap();
        let hook = Hook::set(&p, "post-checkout");
        WRITE_SECS.set(Some(3));
        let e = own_again(&p, 1).unwrap_err();
        WRITE_SECS.set(None); hook.release();
        assert!(e.contains("was stopped") && there(&p, 1).is_none() && branch_exists(&p, "board/1") == Ok(true), "{e}");
        assert_eq!(own_again(&p, 1), Ok(Some(wt.clone())));
        for (dir, step, is) in [(wt.clone(), 1, true), (wt.join("src/ui"), 1, true), (wt.clone(), 2, false), (p.clone(), 1, false)] { assert_eq!(project_of(&dir, step), is.then_some(p.as_path()), "{}", dir.display()); }
        // Git is off in the project: nobody can say, and the merge waits for git too.
        std::fs::remove_dir_all(&wt).unwrap();
        std::fs::create_dir(p.join("got")).unwrap(); std::fs::write(p.join("got/.git"), "gitdir: //./C:/nowhere\n").unwrap();
        assert_eq!(own(&p, 1), Ok(None));
        std::fs::remove_dir_all(p.join("got")).unwrap();
        assert!(own(&p, 1).is_err());
        git_ok(&p, &["merge", "-q", "--ff-only", "board/1"]).unwrap();
        assert_eq!(own(&p, 1), Ok(None), "merged");
        cleanup(&p);
    }

    /// The main tree of a partial clone lacks files that a merge needs: they are fetched before git touches anything, and when they can't be, it doesn't.
    #[test]
    fn a_merge_in_a_partial_clone_goes_through_or_changes_nothing() {
        use crate::git::by_hand;
        let p = repo("partial");
        let save = |files: &[(&str, &str)], gone: &str, msg: &str| { for (f, t) in files { std::fs::write(p.join(f), t).unwrap(); } if !gone.is_empty() { std::fs::remove_file(p.join(gone)).unwrap(); } commit(&p, msg); };
        by_hand(&p, &["config", "uploadpack.allowFilter", "true"]);
        save(&[("del1.txt", "1\n"), ("del2.txt", "2\n"), ("z.txt", "z\n")], "", "start"); by_hand(&p, &["branch", "start"]);
        save(&[("a.txt", "newer\n"), ("new1.txt", "new 1\n")], "del1.txt", "one"); by_hand(&p, &["branch", "one"]);
        save(&[("a.txt", "newest\n"), ("new2.txt", "new 2\n")], "del2.txt", "two"); by_hand(&p, &["branch", "two"]);
        let two = p.with_file_name(format!("catz-wt-partial-clone-{}", std::process::id()));
        let away = p.with_file_name(format!("catz-wt-partial-away-{}", std::process::id()));
        for d in [&two, &away] { let _ = std::fs::remove_dir_all(d); }
        let url = format!("file://{}{}", if cfg!(windows) { "/" } else { "" }, p.to_string_lossy().replace('\\', "/"));
        by_hand(p.parent().unwrap(), &["clone", "-q", "--filter=blob:none", "--no-checkout", &url, &two.to_string_lossy()]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false"), ("maintenance.auto", "false"), ("core.autocrlf", "false")] { by_hand(&two, &["config", k, v]); }
        by_hand(&two, &["switch", "-q", "--no-track", "-c", "work", "origin/start"]);
        let read = |f: &str| std::fs::read_to_string(two.join(f)).ok();
        for (id, how) in [(1, Merged::FastForward), (2, Merged::Merge)] {
            by_hand(&two, &["branch", "--no-track", &branch_name(id), if id == 1 { "origin/one" } else { "origin/two" }]);
            if id == 2 { std::fs::write(two.join("z.txt"), "mine\n").unwrap(); by_hand(&two, &["commit", "-qam", "mine"]); }
            let head = git_ok(&two, &["rev-parse", "HEAD"]).unwrap();
            std::fs::rename(&p, &away).unwrap();
            let r = merge(&two, id);
            std::fs::rename(&away, &p).unwrap();
            let e = r.unwrap_err();
            assert_eq!((git_ok(&two, &["status", "--porcelain"]).unwrap(), git_ok(&two, &["rev-parse", "HEAD"]).unwrap()), (String::new(), head), "step {id}: {e}");
            assert!(two.join(format!("del{id}.txt")).exists() && e.contains("nothing was changed"), "{e}");
            assert_eq!(merge(&two, id), Ok(how));
            assert!(!two.join(format!("del{id}.txt")).exists() && read(&format!("new{id}.txt")) == Some(format!("new {id}\n")) && dirty(&two).unwrap().is_empty());
        }
        assert_eq!((read("a.txt"), read("z.txt")), (Some("newest\n".into()), Some("mine\n".into())));
        cleanup(&p); cleanup(&two);
    }

    /// The user's own git hides new files in its lists: they still stop a removal.
    #[test]
    fn remove_sees_untracked_files_whatever_the_users_setting() {
        let p = repo("hidden-new");
        let wt = create(&p, 1).unwrap();
        git_ok(&p, &["config", "status.showUntrackedFiles", "no"]).unwrap();
        std::fs::write(wt.join("notes.txt"), "not committed\n").unwrap();
        match remove_merged(&p, 1) { Cleanup::Kept(why) => assert!(why.contains("notes.txt"), "{why}"), x => panic!("{x:?}") }
        assert_eq!(std::fs::read_to_string(wt.join("notes.txt")).unwrap(), "not committed\n");
        cleanup(&p);
    }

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
        assert_eq!(remove_merged(&p, 1), Cleanup::Removed);
        assert!(!wt.exists());
        assert!(!branch_exists(&p, "board/1").unwrap());
        assert_eq!(remove_merged(&p, 1), Cleanup::Nothing, "removing again is harmless");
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
        assert_eq!(remove_merged(&p, 2), Cleanup::Removed);
        // A step of a feature: the message says the written ref (7.2), the branch keeps the internal id.
        let wt = create(&p, 7002).unwrap();
        assert!(wt.ends_with("board-7002"));
        std::fs::write(wt.join("d.txt"), "d\n").unwrap();
        commit(&wt, "add d");
        std::fs::write(p.join("e.txt"), "e\n").unwrap();
        commit(&p, "add e");
        assert_eq!(merge_as(&p, 7002, "7.2").unwrap(), Merged::Merge);
        assert_eq!(git_ok(&p, &["log", "-1", "--format=%s"]).unwrap(), "Merge board step 7.2");
        assert!(branch_exists(&p, "board/7002").unwrap());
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
        // unmerged branch: the worktree and the branch both stay
        assert_eq!(remove_merged(&p, 4), Cleanup::Nothing);
        assert!(branch_exists(&p, "board/4").unwrap() && wt.join("a.txt").exists());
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
        match remove_merged(&p, 6) { Cleanup::Kept(why) => assert!(why.contains("uncommitted") && why.contains("a.txt"), "{why}"), x => panic!("{x:?}") }
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "edited\n");
        cleanup(&p);
    }

    #[test]
    fn base_is_where_the_branch_started_also_after_the_merge() {
        // Paths as `changes::touched` gives them: lower case, whatever the file is really called.
        // (It has its own time limit; a diff stopped at it is asked for again.)
        let diff = |wt: &Path, base: &str| {
            let run = || crate::changes::diff(&wt.to_string_lossy(), base, &["a.txt".to_string(), "sub/b.txt".to_string()]);
            (0..20).map(|_| run()).find(|d| !d.contains("git failed: timed out")).expect("git diff timed out 20 times")
        };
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

    fn listed(p: &Path, step: u32) -> bool { git_ok(p, &["worktree", "list"]).unwrap().contains(&format!("board-{step}")) }
    fn in_worktrees(p: &Path) -> usize { std::fs::read_dir(p.join(".worktrees")).map(|d| d.count()).unwrap_or(0) }

    #[test]
    fn remove_with_a_process_inside_changes_nothing() {
        let p = repo("busy");
        let wt = create(&p, 1).unwrap();
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        std::fs::write(wt.join("sub/b.txt"), "b\n").unwrap();
        commit(&wt, "b");
        assert_eq!(merge(&p, 1).unwrap(), Merged::FastForward);
        let intact = |why: &str| {
            assert!(wt.join("a.txt").exists() && wt.join("sub/b.txt").exists() && wt.join(".git").is_file(), "{why}: nothing was deleted");
            assert!(listed(&p, 1), "{why}: git still knows the worktree");
            assert!(branch_exists(&p, "board/1").unwrap(), "{why}: the branch is still there");
            assert_eq!(git_ok(&wt, &["status", "--porcelain"]).unwrap(), "", "{why}: and it still works as one");
            assert_eq!(in_worktrees(&p), 1, "{why}: nothing was moved aside");
        };
        // Where a chat's `claude` sits: the worktree itself, or a folder in it.
        for at in [wt.clone(), wt.join("sub")] {
            let sitter = Sitter::in_dir(&at);
            assert_eq!(remove_merged(&p, 1), Cleanup::InUse, "a process in {}", at.display());
            intact("with a process inside");
            drop(sitter);
        }
        // Once nothing is in it any more it goes, and the step can use the folder again.
        assert_eq!(remove_merged(&p, 1), Cleanup::Removed);
        assert!(!wt.exists() && !branch_exists(&p, "board/1").unwrap() && !listed(&p, 1));
        assert_eq!(in_worktrees(&p), 0, "nothing is left behind");
        assert_eq!(remove_merged(&p, 1), Cleanup::Nothing, "again: nothing to do");
        create(&p, 1).unwrap();
        cleanup(&p);
    }

    #[test]
    fn remove_refuses_untracked_files_and_a_locked_worktree() {
        let p = repo("untracked");
        let wt = create(&p, 2).unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        commit(&wt, "b");
        std::fs::write(wt.join("notes.txt"), "not committed\n").unwrap(); // `merge` lets an untracked file be
        assert_eq!(merge(&p, 2).unwrap(), Merged::FastForward);
        match remove_merged(&p, 2) { Cleanup::Kept(why) => assert!(why.contains("notes.txt"), "{why}"), x => panic!("{x:?}") }
        assert_eq!(std::fs::read_to_string(wt.join("notes.txt")).unwrap(), "not committed\n");
        assert!(wt.join(".git").is_file() && branch_exists(&p, "board/2").unwrap() && listed(&p, 2));
        std::fs::remove_file(wt.join("notes.txt")).unwrap();
        git_ok(&p, &["worktree", "lock", &wt.to_string_lossy()]).unwrap();
        match remove_merged(&p, 2) { Cleanup::Kept(why) => assert!(why.contains("locked"), "{why}"), x => panic!("{x:?}") }
        assert!(wt.join("a.txt").exists() && listed(&p, 2) && branch_exists(&p, "board/2").unwrap());
        git_ok(&p, &["worktree", "unlock", &wt.to_string_lossy()]).unwrap();
        assert_eq!(remove_merged(&p, 2), Cleanup::Removed);
        assert!(!wt.exists() && !branch_exists(&p, "board/2").unwrap());
        cleanup(&p);
    }

    #[test]
    fn remove_leaves_a_folder_that_is_not_the_worktree() {
        let p = repo("stray-dir");
        create(&p, 8).unwrap(); // `.worktrees/` is excluded now, as on a real board: git calls anything in it clean
        let stray = dir(&p, 3);
        std::fs::create_dir_all(&stray).unwrap();
        std::fs::write(stray.join("keep.txt"), "mine\n").unwrap();
        git_ok(&p, &["branch", "board/3"]).unwrap(); // merged (it is HEAD), so the automatic removal gets as far as the folder
        match remove_merged(&p, 3) { Cleanup::Kept(why) => assert!(why.contains("not the worktree"), "{why}"), x => panic!("{x:?}") }
        assert_eq!(std::fs::read_to_string(stray.join("keep.txt")).unwrap(), "mine\n");
        assert!(branch_exists(&p, "board/3").unwrap(), "its branch stays too");
        // An empty folder (what a removal that failed half-way used to leave) holds nothing: it goes, and `create` isn't stopped by one.
        std::fs::remove_file(stray.join("keep.txt")).unwrap();
        assert_eq!(remove_merged(&p, 3), Cleanup::Removed);
        assert!(!stray.exists() && !branch_exists(&p, "board/3").unwrap());
        std::fs::create_dir_all(&stray).unwrap();
        let wt = create(&p, 3).unwrap();
        assert!(wt.join("a.txt").exists() && listed(&p, 3));
        cleanup(&p);
    }

    #[test]
    fn remove_merged_leaves_an_unmerged_step_alone() {
        let p = repo("unmerged");
        let wt = create(&p, 4).unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        commit(&wt, "b");
        assert_eq!(remove_merged(&p, 4), Cleanup::Nothing, "its work is not in the main tree yet");
        assert!(wt.join("b.txt").exists() && branch_exists(&p, "board/4").unwrap() && listed(&p, 4));
        assert_eq!(remove_merged(&p, 9), Cleanup::Nothing, "no such step");
        // Merged, but the main tree has moved to a branch without that merge: not merged as far as this tree goes.
        assert_eq!(merge(&p, 4).unwrap(), Merged::FastForward);
        git_ok(&p, &["checkout", "-q", "-b", "other", "HEAD~1"]).unwrap();
        assert_eq!(remove_merged(&p, 4), Cleanup::Nothing);
        assert!(wt.join("b.txt").exists() && branch_exists(&p, "board/4").unwrap());
        git_ok(&p, &["checkout", "-q", "main"]).unwrap();
        assert_eq!(remove_merged(&p, 4), Cleanup::Removed);
        cleanup(&p);
    }

    /// The commit that was checked goes in, not what came on the branch after it: that stays there for a check of its own.
    #[test]
    fn only_the_commit_that_was_checked_is_merged() {
        for ff in [true, false] {
            let p = repo(if ff { "only-ff" } else { "only" });
            let wt = create(&p, 5).unwrap();
            let add = |d: &Path, f: &str| { std::fs::write(d.join(f), "x\n").unwrap(); commit(d, f); git_ok(d, &["rev-parse", "HEAD"]).unwrap() };
            let checked = add(&wt, "checked.txt"); add(&wt, "late.txt");
            if !ff { add(&p, "main.txt"); }
            assert_eq!(merge_finished(&p, 5, "5", false, Some(&checked)).unwrap(), if ff { Merged::FastForward } else { Merged::Merge });
            assert!(p.join("checked.txt").exists() && !p.join("late.txt").exists() && !is_ancestor(&p, "board/5", "HEAD"));
            assert_eq!(merge_finished(&p, 5, "5", false, Some(&checked)).unwrap(), Merged::UpToDate);
            assert_eq!(remove_merged(&p, 5), Cleanup::Nothing, "the late commit keeps the branch");
            assert!(merge_finished(&p, 5, "5", false, None).is_ok() && p.join("late.txt").exists());
            cleanup(&p);
        }
    }

    #[test]
    fn a_cleaned_up_step_has_nothing_left_to_merge() {
        let p = repo("gone");
        let wt = create(&p, 5).unwrap();
        assert!(!gone(&p, 5));
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        commit(&wt, "b");
        assert_eq!(merge_finished(&p, 5, "5", false, None).unwrap(), Merged::FastForward, "the usual merge");
        assert_eq!(remove_merged(&p, 5), Cleanup::Removed);
        assert!(gone(&p, 5));
        assert!(merge(&p, 5).unwrap_err().contains("doesn't exist"));
        assert_eq!(merge_finished(&p, 5, "5", true, None).unwrap(), Merged::UpToDate, "\"Re-run check\" on the finished step must not stop at the missing branch");
        assert!(merge_finished(&p, 5, "5", false, None).unwrap_err().contains("doesn't exist"), "a step that isn't done yet and has no branch is still an error");
        // Only the folder gone (removed by hand, its unmerged branch still there): that is not cleaned up.
        let wt = create(&p, 6).unwrap();
        std::fs::write(wt.join("c.txt"), "c\n").unwrap();
        commit(&wt, "c");
        git_ok(&p, &["worktree", "remove", &wt.to_string_lossy()]).unwrap();
        assert!(!wt.exists() && branch_exists(&p, "board/6").unwrap() && !gone(&p, 6));
        assert!(merge_finished(&p, 6, "6", true, None).is_ok() && p.join("c.txt").exists(), "its branch is merged as usual");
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
