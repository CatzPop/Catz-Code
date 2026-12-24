//! "Do you trust this folder?": the app runs git in a folder only after the user said so once, with the button in the Git pane (`Backend::trust_folder`).
//! A repo's `.git/config` names programs that git starts, and a folder from an archive can bring its own.
//! `check` stands in front of every git the app starts (`git::git`, `worktree::git_within`, `changes::git_out` and `diff`, `board_ops::git_read`), so no
//! caller can forget it. The list is `trusted-folders.json` in the data folder, by real path. Nothing else writes it: no phone route, no chat, no file in a project.
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Why a git call wasn't made. Boards, diffs and toasts show it as it is.
pub(crate) const OFF: &str = "Git is off in this folder until you say on the PC that you trust it: open its Git pane";

/// The trusted folders, once read. None = not read yet, or the file can't be read (then nothing is trusted, and the next look tries again).
static LIST: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);
fn file() -> PathBuf { crate::util::data_dir().join("trusted-folders.json") }

/// What the file says. Ok(None) = there is none yet; Err = it can't be read, which must not pass for that.
fn saved(file: &Path) -> Result<Option<Vec<PathBuf>>, String> {
    let t = match std::fs::read_to_string(file) { Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None), r => r.map_err(|e| e.to_string())? };
    let v: serde_json::Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
    Ok(Some(v["folders"].as_array().ok_or("no list in it")?.iter().filter_map(|f| f.as_str().map(PathBuf::from)).collect()))
}
/// The first start of a version that asks: the projects listed until then count as trusted. (Not those a new install takes over from Claude Code: there is
/// no `projects.json` yet. One whose folder isn't there now, on a drive that is off say, asks later.) None = the list can't be read.
fn first(projects: &Path) -> Option<Vec<PathBuf>> {
    let t = match std::fs::read_to_string(projects) { Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(vec![]), r => r.ok()? };
    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
    Some(v["projects"].as_array()?.iter().filter_map(|p| std::fs::canonicalize(p["path"].as_str()?).ok()).collect())
}
fn read(file: &Path, projects: &Path) -> Option<Vec<PathBuf>> { match saved(file) { Ok(Some(l)) => Some(l), Ok(None) => first(projects), Err(_) => None } }
fn write(file: &Path, list: &[PathBuf]) -> Result<(), String> {
    let v = serde_json::json!({ "folders": list.iter().filter_map(|p| p.to_str()).collect::<Vec<_>>() });
    crate::util::write_atomic(file, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes()).map_err(|e| format!("{} can't be written: {e}", file.display()))
}

/// Called before anything reads or edits the project list: what is listed now is what `first` means. `save` = not in a second copy (`PASSIVE`).
pub(crate) fn start(save: bool) {
    let (file, mut l) = (file(), LIST.lock().unwrap_or_else(|e| e.into_inner()));
    *l = read(&file, &crate::util::data_dir().join("projects.json"));
    if let Some(list) = l.as_ref().filter(|_| save && !file.exists()) { if let Err(e) = write(&file, list) { eprintln!("{e}"); } }
}

/// The user's click: git may run in `dir` from now on.
pub(crate) fn grant(dir: &str) -> Result<(), String> { grant_in(&file(), &mut LIST.lock().unwrap_or_else(|e| e.into_inner()), dir) }
fn grant_in(file: &Path, known: &mut Option<Vec<PathBuf>>, dir: &str) -> Result<(), String> {
    let real = std::fs::canonicalize(dir).map_err(|e| format!("{dir} can't be opened: {e}"))?;
    if real.to_str().is_none() { return Err(format!("{dir} has a name that can't be saved")); }
    // (The file first: another copy of the app can have added to it.)
    let mut list = match saved(file) {
        Ok(l) => l.or_else(|| known.clone()).unwrap_or_default(),
        // Damaged: kept beside the new one, whose list starts anew.
        Err(_) => { std::fs::rename(file, file.with_extension(format!("bad-{}.json", crate::util::now_ms() as u64))).map_err(|e| format!("{} can't be read or replaced: {e}", file.display()))?; vec![] }
    };
    if !list.contains(&real) { list.push(real); }
    write(file, &list)?;
    *known = Some(list);
    Ok(())
}

/// May git run in `dir`? Yes in a trusted folder and in the folders in it, but not in a repo of its own in there, unless that is a worktree git made for
/// a trusted folder's repo.
pub(crate) fn check(dir: &Path) -> Result<(), String> {
    #[cfg(test)] let list = match tests::TRUSTED.with_borrow(|t| t.clone()) { Some(l) => l, None => return Ok(()) };
    #[cfg(not(test))] let list = { let mut l = LIST.lock().unwrap_or_else(|e| e.into_inner()); if l.is_none() { *l = read(&file(), &crate::util::data_dir().join("projects.json")); } l.clone().unwrap_or_default() };
    if allowed(dir, &list) { Ok(()) } else { Err(OFF.into()) }
}
fn allowed(dir: &Path, list: &[PathBuf]) -> bool {
    let Ok(real) = std::fs::canonicalize(dir) else { return false };
    for d in real.ancestors() {
        if list.iter().any(|t| t == d) { return true; }
        if has_git(d) { return worktree_of(d, list); }
    }
    false
}
fn has_git(d: &Path) -> bool { std::fs::symlink_metadata(d.join(".git")).is_ok() }
/// The folder whose `.git` git would use in `dir`, looked up without git. None = no repo there: nothing to ask.
pub(crate) fn repo_of(dir: &Path) -> Option<&Path> { dir.ancestors().find(|d| has_git(d)) }

/// Is `d` a worktree on record in a trusted folder's repo? Its `.git` file alone says nothing (anybody can write one): the repo has to name `d` too.
fn worktree_of(d: &Path, list: &[PathBuf]) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let text = |p: PathBuf| std::fs::read_to_string(p).ok().map(|t| t.trim().to_string());
    if !d.join(".git").is_file() { return false; }
    let Some(own) = crate::git::own_dir(d).and_then(|g| real(&g)) else { return false };
    let Some(all) = own.parent().filter(|p| p.file_name().is_some_and(|n| n == "worktrees")).and_then(Path::parent) else { return false };
    // (This first: what the files in there name is only opened in a trusted folder's own git folder.)
    if !list.iter().any(|t| common(t).is_some_and(|c| c == all)) { return false; }
    let back = text(own.join("gitdir")).and_then(|g| real(own.join(g).parent()?));
    back.as_deref() == Some(d) && text(own.join("commondir")).and_then(|c| real(&own.join(c))).as_deref() == Some(all)
}
/// The git folder that all worktrees of the repo of `t` share.
fn common(t: &Path) -> Option<PathBuf> {
    let own = crate::git::own_dir(repo_of(t)?)?;
    let shared = match std::fs::read_to_string(own.join("commondir")) { Ok(c) => crate::util::git_file_dir(&own, &format!("gitdir: {}", c.trim()))?, Err(_) => own };
    std::fs::canonicalize(shared).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    thread_local! {
        /// The trusted folders of this test's thread. None = it is about something else: git runs everywhere.
        pub(crate) static TRUSTED: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
    }
    /// From here on this test's git runs only in these folders.
    pub(crate) fn only(dirs: &[&Path]) { TRUSTED.set(Some(dirs.iter().map(|d| std::fs::canonicalize(d).unwrap()).collect())); }
    fn folder(tag: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("catz-trust-{tag}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); std::fs::canonicalize(d).unwrap() }

    #[test]
    fn listed_projects_count_at_the_first_start_and_a_later_one_asks() {
        let d = folder("list");
        let (file, projects) = (d.join("trusted-folders.json"), d.join("projects.json"));
        assert_eq!(read(&file, &projects), Some(vec![]), "a new install: what it takes over from Claude Code asks");
        for n in ["old", "new", "later"] { std::fs::create_dir(d.join(n)).unwrap(); }
        let list = |names: &[&str]| std::fs::write(&projects, serde_json::json!({ "projects": names.iter().map(|n| serde_json::json!({ "name": n, "path": d.join(n) })).collect::<Vec<_>>() }).to_string()).unwrap();
        list(&["old", "gone"]);
        let mut known = read(&file, &projects);
        assert_eq!(known, Some(vec![d.join("old")]));
        write(&file, known.as_ref().unwrap()).unwrap();
        list(&["old", "new"]);
        assert_eq!(read(&file, &projects), Some(vec![d.join("old")]), "added later: not trusted by itself");
        grant_in(&file, &mut known, &d.join("new").to_string_lossy()).unwrap();
        assert_eq!((read(&file, &projects), &known), (known.clone(), &Some(vec![d.join("old"), d.join("new")])));
        // A file that can't be read trusts nothing (and isn't a first start); a click starts a new list and keeps the old file.
        std::fs::write(&file, "{ damaged").unwrap();
        assert_eq!(read(&file, &projects), None);
        grant_in(&file, &mut known, &d.join("later").to_string_lossy()).unwrap();
        assert_eq!(read(&file, &projects), Some(vec![d.join("later")]));
        assert!(std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".bad-")));
        std::fs::write(&projects, "{ damaged").unwrap(); std::fs::remove_file(&file).unwrap();
        assert_eq!(read(&file, &projects), None, "no telling what was listed");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// No git at all in a folder the user hasn't said yes to, background or click: its config names programs git starts.
    #[test]
    fn a_folder_that_isnt_trusted_starts_nothing() {
        use crate::{changes, git, worktree};
        let d = std::env::temp_dir().join(format!("catz-trust-trap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); std::fs::write(d.join("a.rs"), "one\n").unwrap();
        git::by_hand(&d, &["init", "-q", "-b", "main"]); git::by_hand(&d, &["add", "."]); git::by_hand(&d, &["commit", "-qm", "x"]); git::by_hand(&d, &["branch", "other"]);
        let ran = git::booby_trap(&d);
        git::by_hand(&d, &["config", "filter.trap.clean", &format!("sh '{}' clean", d.join(".git/trap.sh").to_string_lossy().replace('\\', "/"))]);
        std::fs::write(d.join("a.rs"), "two\n").unwrap();
        let (p, files) = (d.to_string_lossy().into_owned(), vec!["a.rs".to_string()]);
        let repo = git::locate(&p).unwrap();
        git::took(&ran);
        assert!(git::status(&p, &repo).is_some() && git::took(&ran).contains("clean"), "trusted, git's own rules count: the trap works");
        only(&[]);
        let off = |r: Result<String, String>| { let e = r.unwrap_err(); assert!(e.ends_with(OFF), "{e}"); };
        assert!(git::locate(&p).is_none() && git::status(&p, &repo).is_none() && git::branches(&p).is_empty() && git::log(&p, 5, false).is_empty());
        for silent in [true, false] { off(git::fetch(&p, silent).map(|_| String::new())); }
        off(git::push(&p).map(|_| String::new())); off(git::pull(&p).map(|_| String::new())); off(git::merge(&p).map(|_| String::new()));
        off(git::merge_preview(&p, "other", "main", 3).map(|_| String::new())); off(git::merge_branch(&p, "other", "main", "main", false)); off(git::merge_branch(&p, "main", "other", "main", false));
        assert!(git::commit_tracked(&p, "m", &[], &[]).is_err() && git::commit_paths(&p, "m", &files, &[]).is_err() && git::switch(&p, "other", false).is_err() && git::new_branch(&p, "n").is_err() && git::undo_last(&p, false).is_err());
        assert!(git::file_diff(&p, "a.rs").contains(OFF) && git::show(&p, "HEAD").contains(OFF));
        assert_eq!(changes::diff(&p, "HEAD", &files), OFF);
        off(worktree::create(&d, 1).map(|_| String::new())); off(worktree::merge_as(&d, 1, "1").map(|_| String::new())); off(worktree::clean_copy(&d).map(|_| String::new()));
        assert_eq!(worktree::remove_merged(&d, 1), worktree::Cleanup::Nothing);
        assert_eq!(git::took(&ran), "");
        only(&[&d]);
        assert!(git::locate(&p).is_some(), "after the click");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_repo_in_a_trusted_folder_is_not_trusted_but_its_worktrees_are() {
        use crate::git::by_hand;
        let d = folder("where");
        let (a, wt) = (d.join("a"), d.join("wt"));
        std::fs::create_dir_all(a.join("src")).unwrap(); std::fs::write(a.join("src/x"), "x").unwrap();
        by_hand(&a, &["init", "-q", "-b", "main"]); by_hand(&a, &["add", "."]); by_hand(&a, &["commit", "-qm", "x"]);
        // (`dunce`-like: git doesn't take the `\\?\` form.)
        let plain = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/");
        by_hand(&a, &["worktree", "add", "-q", &plain(&wt)]);
        for n in ["got", "fake", "odd"] { std::fs::create_dir_all(a.join(n).join("in")).unwrap(); }
        by_hand(&a.join("got"), &["init", "-q"]);
        // `.git` files that lead into the trusted repo, but aren't the ones git wrote; one that leads nowhere.
        std::fs::copy(wt.join(".git"), a.join("fake/.git")).unwrap();
        std::fs::write(a.join("odd/.git"), "gitdir: C:nowhere\n").unwrap();
        let ok = |p: &Path, l: &[PathBuf]| allowed(p, l);
        let t = [a.clone()];
        for p in [a.clone(), a.join("src"), a.join(".git"), wt.clone()] { assert!(ok(&p, &t), "{}", p.display()); assert!(!ok(&p, &[]), "{}", p.display()); }
        for p in ["got", "got/in", "fake", "fake/in", "odd", "missing"] { assert!(!ok(&a.join(p), &t), "{p}"); }
        assert!(!ok(&d, &t), "nor what is above it");
        assert!(ok(&a.join("got/in"), &[a.clone(), a.join("got")]));
        // Only a folder in the repo is trusted: its worktrees go with it, the rest of the repo doesn't.
        let sub = [a.join("src")];
        assert!(ok(&a.join("src"), &sub) && ok(&wt, &sub) && !ok(&a, &sub));
        let _ = std::fs::remove_dir_all(&d);
    }
}
