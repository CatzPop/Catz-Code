//! "Do you trust this folder?": the app runs git in a folder only after the user said so once, with the button in the Git pane, or on its board where there is no git or where it is a repo in a step's worktree (`Backend::trust_folder`).
//! A repo's `.git/config` names programs that git starts, and a folder from an archive can bring its own.
//! `check` (with `git::far` in `git::may_run`) stands in front of every git the app starts (`git::git`, `worktree::git_within`, `changes::git_out` and `diff`, `board_ops::git_read`), so no
//! caller can forget it. A board's `Check:` command waits for the same yes, in a folder without git too (`holds_checks`, `AutoMem::untrusted`). A repo inside a trusted one is asked for by itself (`granted`, `git::links`). The list is `trusted-folders.json` in the data folder, by real path, and `trusted-by-name.json` beside it for the folders that have none (`named`). Nothing else writes them: no phone route, no chat, no file in a project.
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Why a git call wasn't made. Boards, diffs and toasts show it as it is.
pub(crate) const OFF: &str = "Git is off in this folder until you say on the PC that you trust it: open its Git pane";

/// The same where no yes turns git on (`named`): no Git pane has anything to ask there.
pub(crate) const NEVER: &str = "Git can't be used in this folder: Windows can't tell its real path, as on some RAM disks and drives without a letter, so the dashboard can't be sure which repository git would work in";

/// Why a board's checks wait in a folder without git. The Git pane has nothing to ask there, so the board shows the button where it finds this text (`board_view`); the phone shows it as it is.
pub(crate) const ASK_HERE: &str = "Its command comes from this folder's BOARD.md, so it runs once you say on the PC that you trust the folder: the button is on its board there.";

/// The trusted folders. `dirs` None = not known: the file is damaged or can't be read now, or there is none yet and the project list can't be read. Then
/// nothing is trusted, and the next look tries again. `saved` = the file has them (or is there already).
struct List { dirs: Option<Vec<PathBuf>>, saved: bool }
static LIST: Mutex<List> = Mutex::new(List { dirs: None, saved: false });
/// The folders without a real path to know them by (`named`), whose board's checks may run. Kept apart, so that no git ever goes by them.
static BY_NAME: Mutex<List> = Mutex::new(List { dirs: None, saved: false });
fn by_name_file() -> PathBuf { crate::util::data_dir().join("trusted-by-name.json") }
fn file() -> PathBuf { crate::util::data_dir().join("trusted-folders.json") }

/// What the file says. Ok(None) = there is none yet, Ok(Some(None)) = it is damaged, Err = it can't be read now: neither must pass for "none yet".
fn saved(file: &Path, tries: u32) -> Result<Option<Option<Vec<PathBuf>>>, String> { crate::util::load_saved_as(file, tries, true, |b| Some(paths(b, |v| Some(v["folders"].as_array()?.iter().filter_map(|f| f.as_str().map(PathBuf::from)).collect())))) }
fn paths(json: &[u8], of: impl Fn(&serde_json::Value) -> Option<Vec<PathBuf>>) -> Option<Vec<PathBuf>> { of(&serde_json::from_slice(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json)).ok()?) }
/// The first start of a version that asks: the projects listed until then count as trusted. (Not those a new install takes over from Claude Code: there is
/// no `projects.json` yet. One whose folder isn't there now, on a drive that is off say, asks later.) None = the list can't be read.
fn first(projects: &Path, tries: u32) -> Option<Vec<PathBuf>> {
    // (One without `projects` lists nothing, as `projects_from` has it.)
    let real = |v: &serde_json::Value| Some(v.as_object()?.get("projects").and_then(|p| p.as_array()).into_iter().flatten().filter_map(|p| std::fs::canonicalize(p["path"].as_str()?).ok()).collect());
    crate::util::load_saved_as(projects, tries, true, |b| paths(b, real)).ok().map(Option::unwrap_or_default)
}
fn write(file: &Path, list: &[PathBuf]) -> Result<(), String> {
    let v = serde_json::json!({ "folders": list.iter().filter_map(|p| p.to_str()).collect::<Vec<_>>() });
    crate::util::write_atomic(file, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes()).map_err(|e| format!("{} can't be written: {e}", file.display()))
}

/// Before anything reads the project list, and before each change to it (`save_projects`): what is listed at the first start is what `first` means, so that
/// has to be known, and in the file, before another project is. Err = it isn't: a later look would take a new project for an old one.
pub(crate) fn settle() -> Result<(), String> {
    settle_in(&mut LIST.lock().unwrap_or_else(|e| e.into_inner()), &file(), &crate::util::data_dir().join("projects.json"), crate::util::LOAD_TRIES, !crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed))
}
/// `save` = not in a second copy of the app.
fn settle_in(l: &mut List, file: &Path, projects: &Path, tries: u32, save: bool) -> Result<(), String> {
    if l.dirs.is_none() { (l.dirs, l.saved) = match saved(file, tries) { Ok(Some(dirs)) => (dirs, true), Ok(None) => (first(projects, tries), false), Err(_) => (None, true) }; }
    if l.saved || !save { return Ok(()); }
    write(file, l.dirs.as_ref().ok_or("the project list can't be read now; try again in a moment")?)?;
    l.saved = true;
    Ok(())
}

/// `dir` as a list has it, and whether that is its real path. Windows can't tell the real path of every folder (some RAM disks, a drive without a letter): one that is there all the same goes by the path it was given with.
/// Such a yes only lets the board's checks run (`holds_checks`, `BY_NAME`). Git stays off: which repo it would use, past a link say, can't be told there.
fn named(dir: &Path) -> std::io::Result<(PathBuf, bool)> {
    // (Looked at twice: the folder can have come back in between.)
    match real(dir) { Err(e) if !passing(&e) && dir.is_dir() => real(dir).map(|d| (d, true)).or_else(|_| Ok((std::path::absolute(dir)?, false))), r => r.map(|d| (d, true)) }
}
/// No access, in use, not ready, or the network: that says nothing about the drive, and a yes by name wouldn't count any more a moment later.
fn passing(e: &std::io::Error) -> bool { matches!(e.raw_os_error(), Some(5 | 21 | 32 | 33 | 51 | 53 | 54 | 55 | 59 | 64 | 65 | 67 | 121 | 1231 | 1232)) }
fn real(dir: &Path) -> std::io::Result<PathBuf> {
    #[cfg(test)] if tests::NO_REAL.lock().unwrap().iter().any(|d| dir.starts_with(d)) { return Err(std::io::ErrorKind::NotFound.into()); }
    std::fs::canonicalize(dir)
}

/// The user's click: git may run in `dir` from now on, or only its board's checks (`named`).
pub(crate) fn grant(dir: &str) -> Result<(), String> {
    let (at, sure) = as_named(dir)?;
    let (file, list) = if sure { (file(), &LIST) } else { (by_name_file(), &BY_NAME) };
    grant_at(&file, &mut list.lock().unwrap_or_else(|e| e.into_inner()), dir, at)
}
fn as_named(dir: &str) -> Result<(PathBuf, bool), String> { named(Path::new(dir)).map_err(|e| format!("{dir} can't be opened: {e}")) }
#[cfg(test)] fn grant_in(file: &Path, known: &mut List, dir: &str) -> Result<(), String> { grant_at(file, known, dir, as_named(dir)?.0) }
fn grant_at(file: &Path, known: &mut List, dir: &str, real: PathBuf) -> Result<(), String> {
    if real.to_str().is_none() { return Err(format!("{dir} has a name that can't be saved")); }
    // (The file first: another copy of the app can have added to it.)
    let mut list = match saved(file, crate::util::LOAD_TRIES)? {
        Some(Some(l)) => l,
        // Damaged: kept beside the new one.
        Some(None) => { std::fs::rename(file, file.with_extension(format!("bad-{}.json", crate::util::now_ms() as u64))).map_err(|e| format!("{} is damaged and can't be replaced: {e}", file.display()))?; known.dirs.clone().unwrap_or_default() }
        None => known.dirs.clone().unwrap_or_default(),
    };
    if !list.contains(&real) { list.push(real); }
    write(file, &list)?;
    *known = List { dirs: Some(list), saved: true };
    Ok(())
}

/// Where a step's worktree is about to be made (`wt`, not there yet): a yes given in an earlier one of that place was about what lay there then. Err = it may still count: make none.
pub(crate) fn forget_in(wt: &Path) -> Result<(), String> {
    // (With no folder yet, by the real path of the nearest one above.)
    let Some((up, real)) = wt.ancestors().find_map(|a| Some((a, std::fs::canonicalize(a).ok()?))) else { return Ok(()) };
    let real = wt.strip_prefix(up).ok().filter(|r| !r.as_os_str().is_empty()).map_or_else(|| real.clone(), |r| real.join(r));
    #[cfg(test)] if std::env::var_os("CATZ_GATE_HOME").is_none() { tests::TRUSTED.with_borrow_mut(|t| if let Some(t) = t { t.retain(|d| !lies_in(d, &real)); }); return Ok(()); }
    if crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) { return Ok(()); }
    forget_under(&file(), &mut LIST.lock().unwrap_or_else(|e| e.into_inner()), &real)
}
fn lies_in(d: &Path, real: &Path) -> bool { let low = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase()); low(d).starts_with(low(real)) }
fn forget_under(file: &Path, known: &mut List, real: &Path) -> Result<(), String> {
    let cut = |l: &mut Vec<PathBuf>| { let n = l.len(); l.retain(|d| !lies_in(d, real)); l.len() != n };
    // (A damaged file trusts nothing, and stays as it is.)
    if let Some(Some(mut l)) = saved(file, crate::util::LOAD_TRIES)? { if cut(&mut l) { write(file, &l)?; } }
    if let Some(l) = &mut known.dirs { cut(l); }
    Ok(())
}

/// May git run in `dir`? Yes in a trusted folder and in the folders in it, but not in a repo of its own in there, unless that is a worktree git made for
/// a trusted folder's repo. When that folder is only a part of its repo: in all of the repo, as git reads that `.git` anyway.
pub(crate) fn check(dir: &Path) -> Result<(), String> {
    let Some(list) = list() else { return Ok(()) };
    match allowed(dir, &list) {
        Ok(true) => Ok(()),
        // (Not after a passing error: it would be the same one, and a share that is off would be waited for twice.)
        Err(e) if !passing(&e) && named(dir).is_ok_and(|(_, sure)| !sure) => Err(NEVER.into()),
        _ => Err(OFF.into()),
    }
}
/// Does git in `dir` wait for the user's yes? Not where there is no repo.
pub(crate) fn asks(dir: &Path) -> bool { check(dir).is_err() && real(dir).is_ok_and(|d| repo_of(&d).is_some()) }
/// Do the checks of the board in the project folder `dir` wait for the user's yes? With git or without: a project from a zip often has no `.git`, and its BOARD.md names commands all the same.
/// Without git, or where it stays off (`named`), the yes has to be to this very folder: one unpacked in a trusted folder is somebody else's all the same, as a repo in there is (`allowed`).
pub(crate) fn holds_checks(dir: &Path) -> bool {
    let Some(list) = list() else { return false };
    // (Not there, or no telling now: held. The board stays for a moment when its folder is away, `board::GONE_AFTER`, and the folder can be back when the check starts.)
    let Ok((at, sure)) = named(dir) else { return true };
    if !sure { !by_name().contains(&at) } else if repo_of(&at).is_some() { check(dir).is_err() } else { !list.contains(&at) }
}
/// No git in `dir` or above it, or none that can be told (`named`): its Git pane can't ask, so the board does (`ASK_HERE`).
pub(crate) fn no_repo(dir: &Path) -> bool {
    let at = named(dir);
    // (Not held while `repo_of` looks at the disk: the UI thread takes this lock.)
    { let mut never = NO_GIT.lock().unwrap_or_else(|e| e.into_inner()); if matches!(at, Ok((_, false))) { never.insert(dir.into()); } else { never.remove(dir); } }
    at.is_ok_and(|(d, sure)| !sure || repo_of(&d).is_none())
}
/// The folders where the last `no_repo` found that git can never run (`NEVER`): the board's button says so, and the UI thread may not look at the disk.
static NO_GIT: Mutex<std::collections::BTreeSet<PathBuf>> = Mutex::new(std::collections::BTreeSet::new());
pub(crate) fn never_git(dir: &Path) -> bool { NO_GIT.lock().unwrap_or_else(|e| e.into_inner()).contains(dir) }
/// Did the user say yes to this very folder, with the Git pane's or the board's button for a repo inside a trusted one (`git::links`)?
pub(crate) fn granted(dir: &Path) -> bool { list().is_some_and(|l| real(dir).is_ok_and(|d| l.contains(&d))) }
/// The trusted folders. None = only in a test that is about something else: git runs everywhere.
fn list() -> Option<Vec<PathBuf>> {
    // (The test with a home of its own goes by the real list, on every thread.)
    #[cfg(test)] if std::env::var_os("CATZ_GATE_HOME").is_none() { return tests::TRUSTED.with_borrow(|t| t.clone()); }
    {
        let mut l = LIST.lock().unwrap_or_else(|e| e.into_inner());
        if l.dirs.is_none() || !l.saved { let _ = settle_in(&mut l, &file(), &crate::util::data_dir().join("projects.json"), 1, !crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed)); }
        Some(l.dirs.clone().unwrap_or_default())
    }
}
fn by_name() -> Vec<PathBuf> {
    #[cfg(test)] if std::env::var_os("CATZ_GATE_HOME").is_none() { return tests::NAMED.with_borrow(|t| t.clone()); }
    let mut l = BY_NAME.lock().unwrap_or_else(|e| e.into_inner());
    // (None yet = an empty one. One that can't be read now or is damaged trusts nothing.)
    if l.dirs.is_none() { *l = match saved(&by_name_file(), 1) { Ok(dirs) => List { dirs: dirs.unwrap_or(Some(vec![])), saved: true }, Err(_) => List { dirs: None, saved: true } }; }
    l.dirs.clone().unwrap_or_default()
}
/// The trusted folders that lie on another PC's share: a link of the user's own can lead there.
fn on_shares() -> Vec<PathBuf> { list().unwrap_or_default().into_iter().filter(|d| plain(d).to_string_lossy().starts_with(r"\\")).collect() }
/// `git::link_away`, but a link to a share the user has a trusted folder on is their own.
pub(crate) fn link_out(p: &Path, home: &Path) -> Option<String> { crate::git::link_away(p, home).filter(|_| !on_shares().iter().any(|h| crate::git::link_away(p, h).is_none())) }
/// Err = its real path can't be told.
fn allowed(dir: &Path, list: &[PathBuf]) -> std::io::Result<bool> {
    let real = real(dir)?;
    for d in real.ancestors() {
        if list.iter().any(|t| t == d) { return Ok(true); }
        if has_git(d) { return Ok(list.iter().any(|t| repo_of(t) == Some(d)) || worktree_of(d, list)); }
    }
    Ok(false)
}
fn has_git(d: &Path) -> bool { std::fs::symlink_metadata(d.join(".git")).is_ok() }
/// The folder whose `.git` git would use in `dir` (a real path: git goes up from where a link leads), looked up without git. None = no repo there:
/// nothing to ask.
pub(crate) fn repo_of(dir: &Path) -> Option<&Path> { dir.ancestors().find(|d| has_git(d)) }
/// A real path as git takes it and a person writes it: `canonicalize` gives `\\?\C:\x`.
pub(crate) fn plain(real: &Path) -> PathBuf {
    let Some(t) = real.to_str() else { return real.into() };
    match (t.get(..8).filter(|p| p.eq_ignore_ascii_case(r"\\?\UNC\")), t.strip_prefix(r"\\?\")) { (Some(_), _) => format!(r"\\{}", &t[8..]).into(), (_, Some(p)) if p.as_bytes().get(1) == Some(&b':') => p.into(), _ => real.into() }
}

/// Is `d` a worktree on record in a trusted folder's repo? Its `.git` file alone says nothing (anybody can write one): the repo has to name `d` too.
fn worktree_of(d: &Path, list: &[PathBuf]) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let text = |p: PathBuf| std::fs::read_to_string(p).ok().map(|t| t.trim().to_string());
    // (A file itself, not a link to one.)
    if !std::fs::symlink_metadata(d.join(".git")).is_ok_and(|m| m.is_file()) { return false; }
    let Some(own) = crate::git::own_dir(d).and_then(|g| real(&g)) else { return false };
    let Some(all) = own.parent().filter(|p| p.file_name().is_some_and(|n| n == "worktrees")).and_then(Path::parent) else { return false };
    // (This first: what the files in there name is only opened in a trusted folder's own git folder.)
    if !list.iter().any(|t| common(t).is_some_and(|c| c == all)) { return false; }
    let back = text(own.join("gitdir")).and_then(|g| real(own.join(g).parent()?));
    back.as_deref() == Some(d) && text(own.join("commondir")).and_then(|c| real(&own.join(c))).as_deref() == Some(all)
}
/// Is `wt` a worktree git made for the repo of `project`? Told from the files, without a git: so also while git is off in the project folder.
pub(crate) fn made_for(wt: &Path, project: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    real(wt).zip(real(project)).is_some_and(|(d, p)| worktree_of(&d, &[p]))
}
/// The git folder that all worktrees of the repo of `t` share.
pub(crate) fn common(t: &Path) -> Option<PathBuf> {
    let own = crate::git::own_dir(repo_of(t)?)?;
    let near = |p: &Path| crate::git::link_away(p, t).is_none();
    if !near(&own.join("commondir")) { return None; }
    let shared = match std::fs::read_to_string(own.join("commondir")) { Ok(c) => crate::util::git_file_dir(&own, &format!("gitdir: {}", c.trim()))?, Err(_) => own };
    if near(&shared) { std::fs::canonicalize(shared).ok() } else { None }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    thread_local! {
        /// The trusted folders of this test's thread. None = it is about something else: git runs everywhere.
        pub(crate) static TRUSTED: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
    }
    thread_local! {
        /// The same for `BY_NAME`.
        pub(super) static NAMED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(vec![]) };
    }
    /// Folders whose real path Windows can't tell, as on some RAM disks (for every thread: each test adds its own).
    pub(crate) static NO_REAL: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);
    /// From here on this test's git runs only in these folders.
    pub(crate) fn only(dirs: &[&Path]) { TRUSTED.set(Some(dirs.iter().map(|d| std::fs::canonicalize(d).unwrap()).collect())); }
    fn folder(tag: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("catz-trust-{tag}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); std::fs::canonicalize(d).unwrap() }

    #[test]
    fn listed_projects_count_at_the_first_start_and_a_later_one_asks() {
        let d = folder("list");
        let (file, projects) = (d.join("trusted-folders.json"), d.join("projects.json"));
        // (As at a start: nothing known yet.)
        let read = |save: bool| { let mut l = List { dirs: None, saved: false }; let r = settle_in(&mut l, &file, &projects, 1, save); (l.dirs, r.is_ok()) };
        assert_eq!(read(false), (Some(vec![]), true), "a new install: what it takes over from Claude Code asks");
        for n in ["old", "new", "later"] { std::fs::create_dir(d.join(n)).unwrap(); }
        let list = |names: &[&str]| std::fs::write(&projects, serde_json::json!({ "projects": names.iter().map(|n| serde_json::json!({ "name": n, "path": d.join(n) })).collect::<Vec<_>>() }).to_string()).unwrap();
        list(&["old", "gone"]);
        // The list can't be written: said before another project is listed, and tried again until it is in the file.
        let mut known = List { dirs: None, saved: false };
        assert!(settle_in(&mut known, &d.join("missing/trusted-folders.json"), &projects, 1, true).is_err());
        assert_eq!(known.dirs, Some(vec![d.join("old")]));
        list(&["old", "new"]);
        settle_in(&mut known, &file, &projects, 1, true).unwrap();
        assert_eq!(read(true).0, Some(vec![d.join("old")]), "added later: not trusted by itself");
        grant_in(&file, &mut known, &d.join("new").to_string_lossy()).unwrap();
        assert_eq!((read(true).0, &known.dirs), (known.dirs.clone(), &Some(vec![d.join("old"), d.join("new")])));
        // Edited by hand with Notepad or PowerShell, which put a mark in front.
        let text = std::fs::read(&file).unwrap(); std::fs::write(&file, [b"\xef\xbb\xbf", &text[..]].concat()).unwrap();
        assert_eq!(read(true).0, known.dirs);
        // Another program has it open: not damaged, and no first start. A click then changes nothing.
        let held = crate::util::hold_locked(&file);
        assert_eq!(read(true), (None, true));
        assert!(grant_in(&file, &mut known, &d.join("later").to_string_lossy()).is_err());
        drop(held);
        assert_eq!(read(true).0, known.dirs);
        // A damaged file trusts nothing (and isn't a first start); a click starts a new list with what is known, and keeps the old file.
        std::fs::write(&file, "{ damaged").unwrap();
        assert_eq!(read(true), (None, true));
        grant_in(&file, &mut known, &d.join("later").to_string_lossy()).unwrap();
        assert_eq!(read(true).0, Some(vec![d.join("old"), d.join("new"), d.join("later")]));
        std::fs::write(&file, "{ damaged").unwrap();
        grant_in(&file, &mut List { dirs: None, saved: true }, &d.join("later").to_string_lossy()).unwrap();
        assert_eq!(read(true).0, Some(vec![d.join("later")]));
        assert!(std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".bad-")));
        std::fs::write(&projects, "{ damaged").unwrap(); std::fs::remove_file(&file).unwrap();
        assert_eq!(read(true), (None, false), "no telling what was listed: no other project is saved now");
        assert!(!file.exists());
        std::fs::write(&projects, "{}").unwrap(); assert_eq!(read(false), (Some(vec![]), true), "a list of nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A step's worktree is made anew in the same place: what was trusted in the one before isn't in this one. The project's own copy, and a neighbour whose name only begins the same, stay.
    #[test]
    fn a_new_worktree_starts_without_the_old_ones_yes() {
        use crate::{git::by_hand, worktree};
        let d = folder("again"); let p = plain(&d).join("p"); std::fs::create_dir(&p).unwrap(); std::fs::write(p.join("a"), "a").unwrap();
        by_hand(&p, &["init", "-q", "-b", "main"]); by_hand(&p, &["add", "."]); by_hand(&p, &["commit", "-qm", "x"]);
        only(&[&p]);
        let (one, ten) = (worktree::create(&p, 1).unwrap(), worktree::create(&p, 10).unwrap());
        let got = [p.join("got"), one.join("got"), ten.join("got")]; for g in &got { std::fs::create_dir(g).unwrap(); }
        only(&[&p, &got[0], &got[1], &got[2]]);
        worktree::create(&p, 1).unwrap(); assert!(granted(&got[1]), "the same worktree, used again");
        for back in [false, true] {
            only(&[&p, &got[0], &got[1], &got[2]]);
            if back { by_hand(&one, &["commit", "-q", "--allow-empty", "-m", "own"]); }
            std::fs::remove_dir_all(&one).unwrap(); by_hand(&p, &["worktree", "prune"]);
            // (`own_again` makes it for the branch that is still there.)
            if back { worktree::own_again(&p, 1).unwrap().unwrap(); } else { by_hand(&p, &["branch", "-D", "board/1"]); worktree::create(&p, 1).unwrap(); }
            std::fs::create_dir(&got[1]).unwrap();
            assert_eq!([0, 1, 2].map(|i| granted(&got[i])), [true, false, true], "back: {back}");
        }
        // In the file, too; one that can't be read now is an error, and a damaged one is left alone.
        let (file, mut known) = (d.join("trusted-folders.json"), List { dirs: Some(vec![]), saved: true });
        for g in [&p, &got[1]] { grant_in(&file, &mut known, &g.to_string_lossy()).unwrap(); }
        let one = std::fs::canonicalize(&one).unwrap();
        let held = crate::util::hold_locked(&file); assert!(forget_under(&file, &mut known, &one).is_err()); drop(held);
        forget_under(&file, &mut known, &one).unwrap();
        let left = Some(vec![std::fs::canonicalize(&p).unwrap()]); assert!(known.dirs == left && saved(&file, 1) == Ok(Some(left)));
        std::fs::write(&file, "{ damaged").unwrap(); forget_under(&file, &mut known, &one).unwrap(); assert_eq!(std::fs::read(&file).unwrap(), b"{ damaged");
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
        off(git::push(&p, &Default::default()).map(|_| String::new())); off(git::pull(&p).map(|_| String::new())); off(git::merge(&p).map(|_| String::new()));
        off(git::merge_preview(&p, "other", "main", 3).map(|_| String::new())); off(git::merge_branch(&p, "other", "main", "main", None)); off(git::merge_branch(&p, "main", "other", "main", None));
        assert!(git::commit_tracked(&p, "m", &[], &[]).is_err() && git::commit_paths(&p, "m", &files, &[]).is_err() && git::switch(&p, "other", false).is_err() && git::new_branch(&p, "n").is_err() && git::undo_last(&p, false).is_err());
        assert!(git::file_diff(&p, "a.rs").contains(OFF) && git::show(&p, "HEAD").contains(OFF));
        assert_eq!(changes::diff(&p, "HEAD", &files), OFF);
        off(worktree::create(&d, 1).map(|_| String::new())); off(worktree::merge_as(&d, 1, "1").map(|_| String::new())); off(worktree::clean_copy(&d, &[]).map(|_| String::new()));
        assert_eq!(worktree::remove_merged(&d, 1), worktree::Cleanup::Nothing);
        assert_eq!(git::took(&ran), "");
        only(&[&d]);
        assert!(git::locate(&p).is_some(), "after the click");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A project from an archive whose own `.git` hides the repo inside it from `git::links`. `twist` makes it so: it gets the project
    /// and its `.git`, and says where the project is after that. Plain git then walks into the trap, and the app starts nothing: nobody said yes to the project.
    fn hidden(tag: &str, twist: impl Fn(&Path, &Path) -> PathBuf) {
        use crate::{changes, git, worktree};
        let base = folder(tag); let base = plain(&base);
        let dir = base.join("p");
        std::fs::create_dir(&dir).unwrap(); std::fs::write(dir.join("a.rs"), "one\n").unwrap();
        git::by_hand(&dir, &["init", "-q", "-b", "main"]); git::by_hand(&dir, &["add", "."]); git::by_hand(&dir, &["commit", "-qm", "x"]); git::by_hand(&dir, &["branch", "other"]);
        let ran = git::nested_trap(&dir, "got"); git::list_nested(&dir, "got");
        std::fs::write(dir.join("a.rs"), "two\n").unwrap();
        let dir = twist(&dir, &dir.join(".git"));
        git::took(&ran);
        std::process::Command::new("git").arg("-C").arg(&dir).args(["-c", "core.fsmonitor=false", "status"]).output().unwrap();
        assert!(git::took(&ran).contains("clean"), "{tag}: plain git walks into the trap");
        only(&[]);
        let (p, files) = (dir.to_string_lossy().into_owned(), vec!["a.rs".to_string()]);
        let repo = git::Repo { common: dir.join(".git"), own: dir.join(".git"), prefix: String::new() };
        assert!(git::locate(&p).is_none() && git::status(&p, &repo).is_none() && git::links(&dir).is_err());
        assert!(git::commit_tracked(&p, "m", &[], &[]).is_err() && git::commit_paths(&p, "m", &files, &[]).is_err() && git::switch(&p, "other", false).is_err() && git::new_branch(&p, "n").is_err());
        assert!(git::merge_branch(&p, "other", "main", "main", None).is_err() && git::pull(&p).is_err() && git::merge(&p).is_err() && git::undo_last(&p, false).is_err());
        assert!(git::file_diff(&p, "a.rs").contains(OFF) && changes::diff(&p, "HEAD", &files) == OFF);
        assert!(worktree::create(&dir, 1).is_err() && worktree::merge_as(&dir, 1, "1").is_err() && worktree::clean_copy(&dir, &[]).is_err());
        assert_eq!(git::took(&ran), "", "{tag}");
        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn nothing_starts_where_the_config_names_another_work_tree() {
        hidden("elsewhere", |dir, git| {
            crate::git::by_hand(dir, &["config", "core.worktree", &dir.to_string_lossy().replace('\\', "/")]);
            let other = dir.with_file_name("other");
            std::fs::create_dir(&other).unwrap(); std::fs::rename(git, other.join(".git")).unwrap();
            other
        });
    }
    #[test]
    fn nothing_starts_where_the_folder_itself_is_the_git_dir() {
        hidden("flat", |dir, git| {
            crate::git::by_hand(dir, &["config", "core.worktree", &dir.to_string_lossy().replace('\\', "/")]);
            for f in std::fs::read_dir(git).unwrap().flatten() { std::fs::rename(f.path(), dir.join(f.file_name())).unwrap(); }
            std::fs::remove_dir(git).unwrap();
            dir.into()
        });
    }
    #[test]
    fn nothing_starts_where_a_link_has_an_odd_mode() {
        hidden("mode", |dir, git| {
            let mut index = std::fs::read(git.join("index")).unwrap();
            let at: Vec<usize> = (0..index.len() - 4).filter(|i| index[*i..i + 4] == [0, 0, 0xE0, 0]).collect();
            assert_eq!(at.len(), 1); index[at[0] + 3] = 1;
            std::fs::write(git.join("index"), index).unwrap();
            dir.into()
        });
    }

    #[test]
    fn checks_wait_without_git_too() {
        let d = folder("nogit"); std::fs::create_dir(d.join("sub")).unwrap();
        only(&[]);
        assert!(holds_checks(&d) && no_repo(&d) && !asks(&d), "the checks wait, and git has nothing to ask");
        std::fs::create_dir(d.join(".git")).unwrap();
        assert!(holds_checks(&d) && asks(&d) && !no_repo(&d) && !no_repo(&d.join("sub")));
        std::fs::remove_dir(d.join(".git")).unwrap();
        only(&[&d]);
        assert!(!holds_checks(&d) && holds_checks(&d.join("sub")), "a project unpacked in a trusted folder asks for itself");
        only(&[&d, &d.join("sub")]);
        assert!(!holds_checks(&d.join("sub")));
        std::fs::create_dir(d.join(".git")).unwrap(); only(&[&d]);
        assert!(!holds_checks(&d.join("sub")), "a part of a trusted repo");
        std::fs::remove_dir(d.join(".git")).unwrap();
        only(&[]);
        assert!(holds_checks(&d.join("missing")), "it can be back when the check starts");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A folder that is there, though Windows can't tell its real path: the checks wait there too, the board asks, and its click counts. Git stays off.
    #[test]
    fn checks_wait_where_the_real_path_cant_be_told() {
        let d = folder("noreal"); let p = plain(&d).join("p"); std::fs::create_dir_all(p.join("sub")).unwrap();
        NO_REAL.lock().unwrap().push(p.clone());
        for git in [false, true] {
            if git { std::fs::create_dir(p.join(".git")).unwrap(); }
            only(&[]); NAMED.take();
            assert!(holds_checks(&p) && no_repo(&p) && never_git(&p) && !asks(&p), "git: {git}");
            let (file, mut known) = (d.join(format!("trusted-{git}.json")), List { dirs: Some(vec![]), saved: true });
            grant_in(&file, &mut known, &p.to_string_lossy()).unwrap();
            assert!(saved(&file, 1) == Ok(Some(known.dirs.clone())));
            assert_eq!(as_named(&p.to_string_lossy()), Ok((p.clone(), false)), "kept apart from the folders git goes by");
            NAMED.set(known.dirs.clone().unwrap());
            assert!(!holds_checks(&p) && holds_checks(&p.join("sub")), "a yes to this very folder");
            assert!(check(&p) == Err(NEVER.into()) && !granted(&p), "no git there");
            assert!(check(&p.join("missing")) == Err(OFF.into()));
            // A `Worktree: yes` step there says why, and sends nobody to a Git pane that has nothing to ask.
            if git { let e = crate::worktree::create(&p, 1).unwrap_err(); assert!(e.contains("real path") && e.contains("Worktree: yes") && !e.contains("Git pane"), "{e}"); }
            assert!(grant_in(&file, &mut known, &p.join("missing").to_string_lossy()).is_err());
        }
        // Its real path can be told again: no word of it any more.
        NO_REAL.lock().unwrap().retain(|q| *q != p);
        assert!(!no_repo(&p) && !never_git(&p) && check(&p) == Err(OFF.into()));
        // Nor does a passing error make a yes that wouldn't count later.
        assert!([5, 32, 53].iter().all(|c| passing(&std::io::Error::from_raw_os_error(*c))) && ![1, 3, 1005].iter().any(|c| passing(&std::io::Error::from_raw_os_error(*c))));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_repo_in_a_trusted_folder_is_not_trusted_but_its_worktrees_are() {
        use crate::git::by_hand;
        let d = folder("where");
        let (a, wt) = (d.join("a"), d.join("wt"));
        std::fs::create_dir_all(a.join("src")).unwrap(); std::fs::write(a.join("src/x"), "x").unwrap();
        by_hand(&a, &["init", "-q", "-b", "main"]); by_hand(&a, &["add", "."]); by_hand(&a, &["commit", "-qm", "x"]);
        by_hand(&a, &["worktree", "add", "-q", &plain(&wt).to_string_lossy()]);
        for n in ["got", "fake", "odd"] { std::fs::create_dir_all(a.join(n).join("in")).unwrap(); }
        by_hand(&a.join("got"), &["init", "-q"]);
        // `.git` files that lead into the trusted repo, but aren't the ones git wrote; one that leads nowhere.
        std::fs::copy(wt.join(".git"), a.join("fake/.git")).unwrap();
        std::fs::write(a.join("odd/.git"), "gitdir: C:nowhere\n").unwrap();
        let ok = |p: &Path, l: &[PathBuf]| allowed(p, l).unwrap_or(false);
        let t = [a.clone()];
        for p in [a.clone(), a.join("src"), a.join(".git"), wt.clone()] { assert!(ok(&p, &t), "{}", p.display()); assert!(!ok(&p, &[]), "{}", p.display()); }
        for p in ["got", "got/in", "fake", "fake/in", "odd", "missing"] { assert!(!ok(&a.join(p), &t), "{p}"); }
        assert!(!ok(&d, &t), "nor what is above it");
        assert!(ok(&a.join("got/in"), &[a.clone(), a.join("got")]));
        // Only a folder in the repo is trusted: git reads the same `.git` for the rest of it, and its worktrees go with it. The other repos in there don't.
        let sub = [a.join("src")];
        assert!(ok(&a.join("src"), &sub) && ok(&wt, &sub) && ok(&a, &sub) && !ok(&a.join("got"), &sub) && !ok(&d, &sub));
        assert_eq!([r"\\?\unc\host\s", r"\\?\GLOBALROOT\Device\x"].map(|p| plain(Path::new(p))), [r"\\host\s", r"\\?\GLOBALROOT\Device\x"].map(PathBuf::from), "a link can hold these: not a folder beside it");
        assert_eq!([r"\\?\C:\x", r"\\?\UNC\host\share\x", r"C:\x"].map(|p| plain(Path::new(p))), [r"C:\x", r"\\host\share\x", r"C:\x"].map(PathBuf::from));
        let _ = std::fs::remove_dir_all(&d);
    }
}
