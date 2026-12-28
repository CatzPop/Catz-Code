//! Git state of a project folder for the home tree's git line (mockups/git-designs.html #2): branch, changed files, commits to push / pull.
//! `parse` is pure; everything else runs git and waits: backend threads only, never the UI thread. Every call hides its console window and
//! has a timeout, but for those that commit or push (`NO_LIMIT`). Reading never takes `index.lock` (`--no-optional-locks`), so it can't make a chat's own git command fail.
//! The background calls (`silent`) can't ask for a password in any way; the ones the user clicked may show git's own sign-in window.
use std::path::{Path, PathBuf};
use std::process::Command;
use crate::util::Stop;

/// What `git status` says about one repo. `files` are repo-root-relative, lower case, `/`; an untracked folder is one entry ending in `/`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Status {
    /// Branch name, or "detached".
    pub branch: String,
    /// The branch tracks a remote branch (false = nothing to push to or pull from).
    pub upstream: bool,
    /// `upstream`, but that remote branch isn't there (deleted, or never pushed): git can't count `ahead`, so the commits may be only here.
    pub gone: bool,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<String>,
    /// Files with merge conflicts (also in `files`).
    pub conflicts: u32,
    /// How many of `files` are untracked: the last ones (they don't stop a branch switch).
    pub untracked: u32,
    /// How many of `files` are new but staged (`git add` ran on them): the ones before the untracked. 0 while a merge is being finished:
    /// there the staged new files are the merge's own.
    pub added: u32,
    /// How many of the `added` a `merge --squash` staged (`squashed`): the first ones. A commit names them like any new file, but they start ticked.
    pub squash: u32,
    /// When the remote was last fetched (ms since the epoch, from FETCH_HEAD; 0 = never / unknown).
    pub fetched: u64,
    /// The project folder inside the repo ("" = the repo root; else lower case, ending in `/`).
    pub prefix: String,
    /// Repos inside this one that git isn't let into (`Links.closed`): edits in them aren't in `files`.
    pub closed: Vec<String>,
    /// Those of them the user can say yes to (`Links.strangers`).
    pub strangers: Vec<Stranger>,
    /// The user hasn't said yet that they trust this folder (`trust`): no git ran here. Only `branch` is known, from the file.
    pub ask: bool,
    /// With `ask`: it isn't about trust of the folder, `far` stopped git.
    pub far: Option<Far>,
}
const PANE_SAYS: &str = "; this folder's Git pane says more";
/// Why no git runs in a folder the user trusts (`far`). Only `why` is set: it couldn't be told just now (git was too slow, or didn't start).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Far { /** the file or link that leads away */ pub file: String, /** where to; "" = the file can't be read */ pub to: String, /** the repo it belongs to: a yes to that one lets git run (`trust::granted`). "" = no yes helps */ pub repo: String, /** the folder that `repo` leads to, when a link is on the way there: a yes counts for that one. "" = there is none */ pub real: String, /** that link (the first one): `repo` itself or a folder above it */ pub link: String, /** all of it in words, for errors */ pub why: String }
impl Far {
    /// Only words: no file to name, and no yes helps.
    pub fn say(why: impl Into<String>) -> Far { Far { why: why.into(), ..Default::default() } }
    /// The same for a folder that no Git pane shows (a step's worktree).
    pub fn alone(mut self) -> Far { if let Some(w) = self.why.strip_suffix(PANE_SAYS) { self.why.truncate(w.len()); } self }
    /// The folder a yes is given for ("" = no yes helps).
    pub fn yes_to(&self) -> &str { if self.real.is_empty() { &self.repo } else { &self.real } }
    /// `repo` lies in `root`.
    fn new(file: &Path, to: String, repo: Option<&Path>, root: &Path) -> Far {
        let slash = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.into()).to_string_lossy().replace('/', "\\"); // (`b/c/../next` is `b/next`)
        let file = slash(file);
        let what = if to.is_empty() { format!("{file} can't be read, and it could send git to another PC") } else { format!("{file} leads to another PC or a device ({to}), and git would sign in there with your Windows account") };
        let (real, link) = repo.and_then(|r| {
            let link = r.ancestors().take_while(|a| *a != root).filter(|a| std::fs::symlink_metadata(a).is_ok_and(|m| m.is_symlink())).last()?;
            Some((crate::trust::plain(&std::fs::canonicalize(r).ok()?).to_string_lossy().into_owned(), slash(link)))
        }).unwrap_or_default();
        Far { why: format!("Git is off here: {what}. If you don't know that file, delete the folder it came with{PANE_SAYS}"), file, to, repo: repo.map(slash).unwrap_or_default(), real, link }
    }
}
/// A repo inside the repo that waits for the user's yes: its name in there, its folder, and the config file with the settings git would go by ("" = not found).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Stranger { pub name: String, pub folder: String, pub config: String }
impl Status {
    pub fn changed(&self) -> usize { self.files.len() }
    /// Is `files[i]` a new file or folder (untracked, or staged but in no commit yet) that no merge brought?
    pub fn is_new(&self, i: usize) -> bool { i >= self.known() + self.squash as usize }
    /// How many of `files` are in a commit already (or a merge that is being finished brought them): the first ones.
    pub fn known(&self) -> usize { self.tracked().saturating_sub(self.added as usize) }
    /// How many changed files git tracks, staged new ones too: the ones that stand in the way of a merge or a branch switch.
    pub fn tracked(&self) -> usize { self.files.len().saturating_sub(self.untracked as usize) }
    pub fn diverged(&self) -> bool { self.ahead > 0 && self.behind > 0 }
    #[cfg(test)] pub fn clean(&self) -> bool { self.files.is_empty() && self.ahead == 0 && self.behind == 0 }
    /// Is this project-relative path (lower case, `/`) among the changed files?
    pub fn dirty(&self, rel: &str) -> bool {
        let full = format!("{}{}", self.prefix, rel);
        self.files.iter().any(|f| *f == full || (f.ends_with('/') && full.starts_with(f.as_str())))
    }
}

/// Where a folder's repo keeps its data: the shared git dir (FETCH_HEAD lives there, also for worktrees), this checkout's own (MERGE_HEAD), and
/// the folder's path inside the repo.
#[derive(Clone, Debug, PartialEq)]
pub struct Repo { pub common: PathBuf, pub own: PathBuf, pub prefix: String }
impl Repo {
    /// A merge (or a cherry-pick, a revert, a rebase) stopped here and its commit is still to be made: what it staged belongs to it.
    /// (Not `merge --squash`: its `SQUASH_MSG` can stay behind when the merge is thrown away. See `squashed`.)
    /// (Nor a rebase that stopped to let its commit be edited: that one is made. In a conflict of a `squash` or `fixup` it isn't.)
    fn finishing(&self) -> bool { ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"].iter().any(|f| self.has(f)) || (self.has("REBASE_HEAD") && (!self.has("rebase-merge/amend") || self.has("rebase-merge/current-fixups"))) }
    fn has(&self, f: &str) -> bool { self.own.join(f).exists() }
}

/// A path as `Status.files` has it.
fn low(p: &str) -> String { p.replace('\\', "/").to_lowercase() }

/// One changed path in `git status --porcelain=v2 -z`, by its name on disk. `x` / `y` = staged / not staged (`?` untracked, `u` a conflict).
struct Change { x: char, y: char, path: String, /** a rename's old path */ from: Option<String> }
impl Change {
    fn is(&self, c: char) -> bool { self.x == c || self.y == c }
    /// New and staged: no commit has it yet.
    fn added(&self) -> bool { self.is('A') || self.is('C') }
}
fn changes(out: &str) -> Vec<Change> {
    let mut v = vec![];
    let mut it = out.split('\0');
    while let Some(rec) = it.next() {
        if let Some(p) = rec.strip_prefix("? ") { v.push(Change { x: '?', y: '?', path: p.into(), from: None }); continue; }
        // (`1 XY …` a change, `2 XY …` a rename or copy with the old path as the next record, `u XY …` a conflict)
        let at = match rec.get(..2) { Some("1 ") => 8, Some("2 ") => 9, Some("u ") => 10, _ => continue };
        let from = if at == 9 { it.next().map(String::from) } else { None };
        let mut f = rec.splitn(at + 1, ' ');
        let mut xy = f.nth(1).unwrap_or("").chars();
        let (x, y) = if at == 10 { ('u', 'u') } else { (xy.next().unwrap_or('.'), xy.next().unwrap_or('.')) };
        if let Some(p) = f.nth(at - 2) { v.push(Change { x, y, path: p.into(), from }); }
    }
    v
}

/// The changed paths in such records, by their names on disk.
pub(crate) fn paths(out: &str) -> Vec<String> { changes(out).into_iter().map(|c| c.path).collect() }

/// Parse `git status --porcelain=v2 --branch -z`.
pub fn parse(out: &str) -> Status {
    let mut s = Status::default();
    let (mut counted, mut unborn) = (false, false);
    for rec in out.split('\0').take_while(|r| r.starts_with("# ")) {
        if let Some(h) = rec.strip_prefix("# branch.head ") { s.branch = if h == "(detached)" { "detached".into() } else { h.into() }; }
        else if rec.starts_with("# branch.upstream ") { s.upstream = true; }
        else if rec == "# branch.oid (initial)" { unborn = true; }
        else if let Some(ab) = rec.strip_prefix("# branch.ab ") {
            counted = true;
            for p in ab.split(' ') { if let Some(n) = p.strip_prefix('+') { s.ahead = n.parse().unwrap_or(0); } else if let Some(n) = p.strip_prefix('-') { s.behind = n.parse().unwrap_or(0); } }
        }
    }
    let (mut added, mut untracked) = (vec![], vec![]);
    for c in changes(out) {
        if c.is('u') { s.conflicts += 1; }
        if c.is('?') { &mut untracked } else if c.added() { &mut added } else { &mut s.files }.push(low(&c.path));
    }
    s.added = added.len() as u32; s.untracked = untracked.len() as u32;
    s.files.append(&mut added); s.files.append(&mut untracked);
    s.gone = s.upstream && !counted && !unborn;
    s
}

/// For every git command: a repo's own `.git/config` names programs, and somebody else's (from an archive) must not get to start them. No
/// `core.fsmonitor`, no `gpg.program` for signatures nobody asked to see. A command that prints a patch also gets `PATCH`, one that only reads
/// `NO_LAZY_FETCH`. Not covered: `filter.<name>.clean` of a file git has to compare, `merge.<name>.driver`, the remote's `core.sshCommand` in a fetch.
///
/// A repo inside the repo has a config too, and git runs its own `status` or `diff` in there to see what changed: see `Links`. `diff.submodule`: a
/// moved commit is shown by its number, not by a diff in there. Not covered: a user's own `submodule.recurse` or `push.recurseSubmodules` asks for
/// git to work in there.
///
/// `safe.bareRepository` (the first two; `safe` leaves them out of what can run hooks): a folder with `HEAD`, `config`, `objects` and `refs` right in it isn't taken for a repo (a project in a folder of its repo
/// can have those from an archive); only a `.git` is. Git stops there with an error, so such a project shows as one without git.
pub(crate) const SAFE: [&str; 8] = ["-c", "safe.bareRepository=explicit", "-c", "core.fsmonitor=false", "-c", "log.showSignature=false", "-c", "diff.submodule=short"];
/// `SAFE` for a command that can run the user's hooks. Those get the settings too, and one that works in a bare repo of theirs would fail. So
/// `safe.bareRepository` is only in it where there is a `HEAD` on the way up from `dir`, without which git takes no folder for a repo. (Git goes up
/// from where a link leads.)
pub(crate) fn safe(dir: &Path) -> &'static [&'static str] {
    let head = |p: &Path| p.ancestors().any(|d| std::fs::symlink_metadata(d.join("HEAD")).is_ok());
    if std::fs::canonicalize(dir).map_or(true, |real| head(&real)) || head(dir) { &SAFE } else { &SAFE[2..] }
}
/// For each `status` and `diff` that isn't kept to `Links.ours`: of a repo inside the repo only its commit counts, not the edits in it.
pub(crate) const NESTED: &str = "--ignore-submodules=dirty";
/// The same as a setting, for what takes no such flag. An `ignore = none` in `.gitmodules` undoes it, so it is only a second lock (`stay_out`).
pub(crate) const CALM: [&str; 2] = ["-c", "diff.ignoreSubmodules=dirty"];
/// Git's own rule for the user's submodules in a diff, whatever the user's settings say of all of them (`submodule.<name>.ignore` still counts).
pub(crate) const AS_GIT: &str = "diff.ignoreSubmodules=untracked";
/// Text as it is in the repo, not through a `diff.external` or `diff.<name>.textconv` program.
pub(crate) const PATCH: [&str; 2] = ["--no-ext-diff", "--no-textconv"];
/// An object a partial clone doesn't have is missing, not fetched (which would run `core.sshCommand` or an `ext::` remote).
pub(crate) const NO_LAZY_FETCH: (&str, &str) = ("GIT_NO_LAZY_FETCH", "1");

/// The repos inside a repo that git has a link to (a `160000` entry in the index) and that are there on the disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Links {
    /// Where the outer repo is.
    pub root: PathBuf,
    /// Its git dir, when a git started in `root` wouldn't find it (`Top.named`).
    named: Option<PathBuf>,
    /// Submodules the user's own git made, and repos the user said yes to (`trust::granted`); so is every repo in them. The first: their git dir lies in
    /// this repo's own `.git/modules/<name>`, this repo's config has `submodule.<name>.url` (`git submodule init` writes it, and so do `add`, `update --init` and a clone with them;
    /// `git submodule absorbgitdirs` moves any repo's git dir there without it. So does an `update` without `--init` where `submodule.active` covers the
    /// new one: that can't be told from a stranger's, and the user is asked). Either way git, asked in there, works in that very folder: a `.git` file
    /// can name another one's git dir, and git then goes where the `core.worktree` in there leads. Git may look for changes in these. Paths from
    /// `root`, as git has them.
    pub ours: Vec<String>,
    /// The others: somebody's own repo, or a submodule that holds one ("lib (it holds lib/x)"). Git must not look in there.
    pub closed: Vec<String>,
    /// The repos that keep these closed and that a yes of the user opens, the innermost ones (`lib/x`). Paths from `root`.
    pub strangers: Vec<String>,
    /// The closed ones where git gave no answer: `look` lists them as changed, so that no edits in there are passed over.
    pub unread: Vec<String>,
    /// There is a link at all, also one that isn't checked out: its git dir can still be in `.git/modules/`.
    pub any: bool,
}
impl Links {
    /// For a diff. One with `ignore = all` isn't asked for with `ours`: git would pass over a staged move of it, and `NESTED`, which the rest gets, shows it.
    pub(crate) fn show_hidden(&mut self) { if !self.ours.is_empty() { let h = ignored(self); self.ours.retain(|p| !h.contains(p)); } }
    /// Where `dir` is in the repo (`/`, "" = its root). Both as written, or `dir` leads there through a junction.
    pub(crate) fn at(&self, dir: &Path) -> String {
        let real = std::fs::canonicalize(dir).map(|d| crate::trust::plain(&d)).unwrap_or_default();
        dir.strip_prefix(&self.root).or_else(|_| real.strip_prefix(&self.root)).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default()
    }
}
/// `Links` of the repo `dir` is in. Not by what `.gitmodules` says: that comes with the repo.
pub(crate) fn links(dir: &Path) -> Result<Links, String> { #[cfg(test)] tests::LOOKS.set(tests::LOOKS.get() + 1); may_run(dir)?; links_in(dir) }
/// The root of the repo git takes for `dir`, where `root` is the nearest folder with a `.git`.
/// (Git passes over a `.git` folder that isn't a whole repo and takes the repo further out: then it says which. One with a `commondir`, as a worktree
/// has, is whole only when that leads to the rest.)
/// `core.worktree` can name another folder: git works there, and one started in that folder would find no repo, or another one (`named`).
fn root_git_takes(dir: &Path, root: PathBuf) -> Result<Top, String> {
    let whole = |g: &Path| std::fs::read_to_string(g.join("HEAD")).is_ok_and(|h| h.starts_with("ref: refs/") || (h.trim().len() >= 40 && h.trim().bytes().all(|b| b.is_ascii_hexdigit()))) && !g.join("commondir").exists() && g.join("objects").is_dir() && g.join("refs").is_dir();
    // (A submodule's always names its own folder.)
    let here = |g: &Path| ["config", "config.worktree"].iter().all(|n| std::fs::read(g.join(n)).map_or(true, |b| {
        let t = String::from_utf8_lossy(&b).to_lowercase();
        !t.contains("include") && (!t.contains("worktree") || t.lines().all(|l| { let (k, v) = l.split_once('=').unwrap_or((l, "")); !k.contains("worktree") || k.trim() == "worktreeconfig" || (k.trim() == "worktree" && same(&g.join(v.trim()), &root)) }))
    }));
    if own_dir(&root).is_some_and(|g| whole(&g) && here(&g)) { return Ok(Top { own: own_dir(&root), root, named: None }); }
    let mut c = git_led(dir); c.args(["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir"]);
    let out = run(c, 10)?; let mut l = out.lines().map(|l| PathBuf::from(l.trim()));
    let (Some(top), Some(gd)) = (l.next(), l.next()) else { return Err("git didn't say which folder it works in".into()) };
    let root = if same(&top, &root) { root } else { top };
    Ok(match own_dir(&root) { Some(g) if same(&g, &gd) => Top { own: Some(g), root, named: None }, _ => Top { own: Some(gd.clone()), root, named: Some(gd) } })
}
/// The folder git works in, its git dir, and that one again when a git started in `root` has to be told it.
struct Top { root: PathBuf, own: Option<PathBuf>, named: Option<PathBuf> }
/// `git_led` in `root`, with the git dir `named` when it has to be told.
fn git_in(root: &Path, named: Option<&Path>) -> Git { told(git_led(root), named) }
/// (No `--work-tree`: the `core.worktree` in there says it. The flag would go on to the user's hooks as "the folder you are in", wrong for one that changes it.)
fn told(mut c: Git, named: Option<&Path>) -> Git { if let Some(g) = named { c.arg(format!("--git-dir={}", g.display())); } c }
/// (Also for the user's own submodules in there, which have a `.git` of their own.)
fn links_in(dir: &Path) -> Result<Links, String> {
    let Some(root) = top_of(dir)? else { return Ok(Links::default()) };
    let Top { root, own, named } = root_git_takes(dir, root)?;
    let mut l = Links { root: root.clone(), named: named.clone(), ..Default::default() };
    // Nearly always there is none, and the index shows that without a git: no entry has the mode. (`link`: a part of it lies in another file. `sdir`: a
    // sparse index, where one entry stands for a folder with all that is in it.)
    if let Some(own) = &own {
        match std::fs::read(own.join("index")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(l),
            Ok(b) if !b.windows(5).any(|w| w[..4] == [0, 0, 0xE0, 0] || w == b"link\0" || w == b"sdir\0") => return Ok(l),
            _ => {}
        }
    }
    let mut c = git_in(&root, named.as_deref()); c.args(["ls-files", "--stage", "-z"]);
    let modules = own.and_then(|o| std::fs::canonicalize(o.join("modules")).ok());
    let (list, mut taken) = (run(c, 60)?, None);
    let mut links: Vec<&str> = list.split('\0').filter(|r| r.starts_with("160000 ")).filter_map(|r| r.split_once('\t')).map(|r| r.1).collect();
    links.dedup(); // (a conflict lists it up to three times)
    for p in links {
        l.any = true;
        let sub = root.join(p);
        // (A name that isn't UTF-8 can't be looked up here, but git finds a folder for it.)
        let odd = p.contains('\u{FFFD}');
        if !odd && std::fs::symlink_metadata(sub.join(".git")).is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)) { continue; } // not there, as git leaves it in a new checkout
        let Some(g) = own_dir(&sub).and_then(|g| std::fs::canonicalize(g).ok()).filter(|_| !odd) else { l.closed.push(p.into()); continue };
        let name = modules.as_ref().and_then(|m| g.strip_prefix(m).ok()).map(|n| n.to_string_lossy().replace('\\', "/")).filter(|n| !n.is_empty());
        let granted = crate::trust::granted(&sub);
        let own = match name.filter(|_| !granted).map(|n| taken.get_or_insert_with(|| submodules(&l)).as_ref().map(|t| t.contains(&n))) {
            Some(Err(_)) => { l.closed.push(format!("{p} (git can't read it)")); l.unread.push(p.into()); continue; }
            own => own.is_some_and(|o| o == Ok(true)),
        };
        // (Only now may git read the config in there.)
        if !own && !granted { l.closed.push(p.into()); l.strangers.push(p.into()); continue; }
        // (Git works in there by that repo's own rules for ignored files.)
        match far(&sub).map_err(|f| f.why).and_then(|_| works_in(&sub, &g)).and_then(|here| if here { links_in(&sub).map(Some) } else { Ok(None) }) {
            Ok(Some(s)) => match s.closed.first() { None => l.ours.push(p.into()), Some(x) => { l.closed.push(format!("{p} (it holds {p}/{x})")); l.strangers.extend(s.strangers.iter().map(|x| format!("{p}/{x}"))); } },
            Ok(None) => l.closed.push(format!("{p} (its .git belongs to another folder)")),
            Err(_) => { l.closed.push(format!("{p} (git can't read it)")); l.unread.push(p.into()); }
        }
    }
    Ok(l)
}
fn same(a: &Path, b: &Path) -> bool { matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b) }
/// The names of the submodules the user's git was told to take: `submodule.<name>.url` in the config of the repo, not in `.gitmodules`.
fn submodules(l: &Links) -> Result<std::collections::HashSet<String>, String> {
    let mut c = git_in(&l.root, l.named.as_deref()); c.args(["config", "--local", "-z", "--get-regexp", r"^submodule\..*\.url$"]);
    // (None: it fails without a word.)
    let out = match run(c, 10) { Err(e) if !e.is_empty() => return Err(e), r => r.unwrap_or_default() };
    Ok(out.split('\0').filter_map(|r| r.split_once('\n')?.0.strip_prefix("submodule.")?.strip_suffix(".url").map(String::from)).collect())
}
/// Does git, started in `sub`, work in that folder with the git dir `own` (a real path)?
fn works_in(sub: &Path, own: &Path) -> Result<bool, String> {
    let mut c = git_led(sub); c.args(["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir"]);
    let out = run(c, 10)?;
    let mut at = out.lines().map(|l| Path::new(l.trim()));
    Ok(at.next().is_some_and(|top| same(top, sub)) && at.next().is_some_and(|g| same(g, own)))
}
/// The nearest folder with a `.git`, going up from where `dir` really is, as git does: a junction can lead out of the path as written. As written where
/// both ways end at the same one.
fn top_of(dir: &Path) -> Result<Option<PathBuf>, String> {
    let up = |d: &Path| d.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf);
    let real = std::fs::canonicalize(dir).map_err(|e| format!("{} can't be opened: {e}", dir.display()))?;
    let Some(top) = up(&real) else { return Ok(None) };
    Ok(Some(up(dir).filter(|t| std::fs::canonicalize(t).is_ok_and(|t| t == top)).unwrap_or_else(|| crate::trust::plain(&top))))
}
/// The git dir of the checkout at `d`. None = the text of its `.git` file isn't as git writes it, or names a place `git_file_dir` doesn't open, or a link
/// leads to another PC (this is asked before the user said that they trust the folder, too).
pub(crate) fn own_dir(d: &Path) -> Option<PathBuf> {
    let g = d.join(".git");
    if link_away(&g, d).is_some() { return None; }
    if g.is_dir() { return Some(g); }
    let t = std::fs::read_to_string(g).ok()?;
    let to = t.trim_end_matches(['\n', '\r']).strip_prefix("gitdir: ")?;
    // (`C:x`: a place that depends on where a program was started.)
    let from_there = |p: &PathBuf| p.has_root() || !matches!(p.components().next(), Some(std::path::Component::Prefix(_)));
    (to.trim() == to).then(|| crate::util::git_file_dir(d, &t)).flatten().filter(from_there).filter(|p| link_away(p, d).is_none())
}
/// For a merge or a switch: git may look for changes in every repo inside this one on its way, and no flag stops it. Or it puts other files over the
/// edits in there, which `look` doesn't see. So not where one is somebody's own.
pub(crate) fn stay_out(dir: &Path, what: &str) -> Result<Links, String> {
    let l = links(dir)?;
    match l.closed.as_slice() { [] => Ok(l), v => Err(format!("{} inside this one. A {what} could start programs named in the settings there, or overwrite edits, so do the {what} by hand in a terminal", closed_are(v))) }
}
/// "x is a git repository of its own", for `Links.closed`.
pub(crate) fn closed_are(v: &[String]) -> String { format!("{} {}", v.join(", "), if v.len() == 1 { "is a git repository of its own" } else { "are git repositories of their own" }) }
/// Pathspecs that keep a git command to these links, or leave them out.
pub(crate) fn only(links: &[String]) -> Vec<String> { links.iter().map(|p| format!(":(top,literal){p}")).collect() }
pub(crate) fn but(links: &[String]) -> Vec<String> { links.iter().map(|p| format!(":(top,exclude,literal){p}")).collect() }

/// The records of `git status --porcelain=v2 -z <args>` in `dir`. `run` = git as the caller runs it, with `SAFE`. Git stays out of every repo inside
/// this one, whatever `.gitmodules` says; then the user's own submodules are asked for by name. One with nothing but new files in it is listed as
/// new (it stops no switch, and no commit takes them), one git can't read as changed. `args` can end in `-- .`: only what is in `dir`.
pub(crate) fn look(dir: &Path, args: &[&str], run: impl Fn(&[&str]) -> Result<String, String>) -> Result<String, String> { look_with(links(dir)?, dir, args, run) }
/// `look`, by one who has the `Links` of `dir`.
fn look_with(mut l: Links, dir: &Path, args: &[&str], run: impl Fn(&[&str]) -> Result<String, String>) -> Result<String, String> {
    let (args, scope) = args.split_at(args.iter().position(|a| *a == "--").unwrap_or(args.len()));
    if !scope.is_empty() { let at = format!("{}/", low(&l.at(dir))); for v in [&mut l.ours, &mut l.unread] { v.retain(|p| at.len() < 2 || low(p).starts_with(&at)); } }
    let ask = |calm: &[&str], end: &[&str]| run(&[calm, &["--no-optional-locks", "status", "--porcelain=v2", "-z"], args, end].concat());
    let all = ask(&CALM, &[&[NESTED], scope].concat())?;
    let hidden = std::cell::LazyCell::new(|| ignored(&l));
    let (mut out, mut kept) = (String::new(), std::collections::HashSet::new());
    for r in all.split_terminator('\0') {
        // `1 .M SC.. 160000 160000 160000 <id> <id> <path>`: a link whose commit moved.
        let link = r.starts_with("1 ") && r.get(5..6) == Some("S");
        let path = r.splitn(9, ' ').nth(8).unwrap_or("");
        if link && l.ours.iter().any(|p| p == path) { continue; } // (asked for below)
        // `ignore = all`: git doesn't list the move, unless it is staged. The flag lists it.
        if link && hidden.iter().any(|p| p == path) { if r.get(2..3) != Some(".") { out += &format!("{}.{}\0", &r[..3], &r[4..]); } continue; }
        kept.extend(changes(r).into_iter().map(|c| c.path));
        out += r; out.push('\0');
    }
    for p in l.unread.iter().filter(|p| !kept.contains(*p) && !hidden.contains(p)) { out += &unanswered(p); }
    if !l.ours.is_empty() {
        let of = |links: &[String]| { let specs = only(links); ask(&[], &std::iter::once("--").chain(specs.iter().map(String::as_str)).collect::<Vec<_>>()) };
        for r in at_once_or_each(&l.ours, limit(20), of).split_terminator('\0').filter(|r| r.starts_with("1 ")) {
            let Some(c) = changes(r).pop().filter(|c| !kept.contains(&c.path)) else { continue }; // (one in a conflict, or renamed, is in the list already)
            out += &if r.starts_with("1 .M S..U ") { format!("? {}\0", c.path) } else { format!("{r}\0") };
        }
    }
    Ok(out)
}
/// The record of a submodule git can't read: changed.
fn unanswered(p: &str) -> String { format!("1 .M S.M. 160000 160000 160000 0 0 {p}\0") }
/// What git says of all these submodules. It fails when it can't read one of them, or is too slow: then one by one, and one it can't read counts as
/// changed, so that no work is hidden. After `secs` the rest isn't asked any more (each could take a whole timeout) and counts as changed too.
fn at_once_or_each(links: &[String], secs: u64, of: impl Fn(&[String]) -> Result<String, String>) -> String {
    let from = std::time::Instant::now();
    of(links).unwrap_or_else(|_| links.iter().map(|p| {
        let r = if from.elapsed().as_secs() < secs { of(std::slice::from_ref(p)).ok() } else { None };
        r.unwrap_or_else(|| unanswered(p))
    }).collect())
}
/// The links that `.gitmodules` or the repo's config wants left out of every list (`ignore = all`). Only for what is shown.
fn ignored(l: &Links) -> Vec<String> {
    let (mut path, mut all) = (std::collections::HashMap::new(), std::collections::HashMap::new());
    for from in [&["--file", ".gitmodules"][..], &[]] {
        let mut c = git_in(&l.root, l.named.as_deref());
        c.arg("config").args(from).args(["-z", "--get-regexp", r"^submodule\..*\.(path|ignore)$"]);
        for (k, v) in run_or_none(c).split('\0').filter_map(|r| r.split_once('\n')) {
            if let Some(n) = k.strip_suffix(".ignore") { all.insert(n.to_string(), v == "all"); } else if let Some(n) = k.strip_suffix(".path") { path.insert(n.to_string(), v.to_string()); }
        }
    }
    path.into_iter().filter(|(n, _)| all.get(n) == Some(&true)).map(|(_, p)| p).collect()
}
fn run_or_none(c: Git) -> String { run(c, 10).unwrap_or_default() }

/// Why git may not run in `dir` now: a `.git` in one of the repo's folders sends git to another PC. Windows signs in with the user's account to any host whose
/// path is opened, a folder out of an archive can bring such a file, and no git option stops it. Measured with git 2.55 (a target that doesn't answer):
/// `status`, `ls-files --others` and `clean` follow a `.git/commondir`; in a repo the index has a link to also a `.git` file and an `[include]`; `add` all of
/// them (older gits: `status` the `.git` file too). So this looks before each git the app starts, beside `trust::check`. What is unpacked between
/// the look and git's own is missed.
pub(crate) fn far(dir: &Path) -> Result<(), Far> {
    type All = std::collections::HashMap<PathBuf, std::sync::Arc<std::sync::Mutex<Seen>>>;
    static SEEN: std::sync::Mutex<Option<All>> = std::sync::Mutex::new(None);
    // (A folder that is gone, or in no repo: git says so itself.)
    let Ok(Some(root)) = top_of(dir) else { return Ok(()) };
    let of_root = SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().entry(root.clone()).or_default().clone();
    let mut seen = of_root.lock().unwrap_or_else(|e| e.into_inner());
    // (One poll is several gits in a row.)
    let round = ROUND.load(std::sync::atomic::Ordering::Relaxed);
    if let Some((at, of, r)) = &seen.last { if !cfg!(test) && *of == round && at.elapsed().as_millis() < 1000 { return r.clone(); } }
    let r = match root_git_takes(dir, root) {
        // (Slow now isn't fine. Another error git gives again, before it goes anywhere.)
        Err(e) => if no_word(&e) { Err(Far { why: e, ..Default::default() }) } else { Ok(()) },
        Ok(top) => seen.look(&top).map_or(Ok(()), |((f, to), repo)| Err(if f.as_os_str().is_empty() { Far { why: to, ..Default::default() } } else { Far::new(&f, to, repo.as_deref(), &top.root) }))
    };
    seen.last = Some((std::time::Instant::now(), round, r.clone()));
    r
}
static ROUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The user said yes to a folder: what `far` found a moment ago may not hold.
pub(crate) fn look_again() { ROUND.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
type Stamp = Option<(std::time::SystemTime, u64)>;
fn stamp(p: &Path) -> Stamp { std::fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len()))) }
struct Listed { at: std::time::SystemTime, subs: Vec<PathBuf>, git: bool, /** the junctions in it that lead away, and where to */ out: Vec<(PathBuf, String)> }
/// What `far` knows of a repo's folders. A folder is listed again when its time changed (a new entry does that); all of it when the rules for ignored
/// files changed, and every ten minutes. Git doesn't go into ignored folders (`target`, `node_modules`), it only looks for a `.git` right in them.
/// (Measured with git 2.55 and an address that never answers, which takes 21 s: `clean -ffd` goes where the `.git/commondir` right in an ignored folder leads;
/// `status`, `ls-files --others` and `add` don't, and none of them where one deeper in there does.)
#[derive(Default)]
struct Seen { /** the root all of it is about */ root: PathBuf, last: Option<(std::time::Instant, u64, Result<(), Far>)>, from: Option<std::time::Instant>, dirs: std::collections::HashMap<PathBuf, Listed>, /** folder -> ignored */ asked: std::collections::HashMap<PathBuf, bool>, /** the `.gitignore` files */ rules: std::collections::HashMap<PathBuf, Stamp>, index: Stamp, /** ignored folders with files git tracks in them */ kept: std::collections::HashSet<PathBuf> }
impl Seen {
    /// The first file that leads away, where to, and the repo it is of (None = a junction).
    /// No file at all: git gave no answer, and why.
    fn look(&mut self, top: &Top) -> Option<((PathBuf, String), Option<PathBuf>)> {
        let (root, named) = (top.root.as_path(), top.named.as_deref());
        let own = top.own.clone().unwrap_or_else(|| root.join(".git"));
        let no_answer = |e: String| Some(((PathBuf::new(), e), None));
        if self.root != root || self.from.is_none_or(|f| f.elapsed().as_secs() > 600) || self.rules.iter().any(|(p, s)| stamp(p) != *s) { *self = Seen { root: root.into(), from: Some(std::time::Instant::now()), ..Seen::default() }; }
        // (All worktrees of a repo go by one.)
        self.rules.entry(crate::trust::common(root).filter(|_| named.is_none()).unwrap_or_else(|| own.clone()).join("info/exclude")).or_insert_with_key(|p| stamp(p));
        let index = stamp(&own.join("index"));
        if index.is_none() || index != self.index {
            let mut c = git_in(root, named); c.args(["ls-files", "-z", "-i", "-c", "--exclude-standard"]);
            let list = match run(c, 60) { Err(e) if no_word(&e) => return no_answer(e), r => r.unwrap_or_default() };
            self.kept = list.split('\0').filter(|f| !f.is_empty()).flat_map(|f| Path::new(f).ancestors().skip(1).map(|d| root.join(d)).collect::<Vec<_>>()).collect();
            self.index = index;
        }
        // (A junction can lead back up.)
        let (mut level, mut been) = (vec![root.to_path_buf()], std::collections::HashSet::new());
        while !level.is_empty() {
            let mut next = vec![];
            for d in &level {
                let Some(l) = self.list(d) else { continue };
                let (out, has_git) = (l.out.clone(), l.git); next.extend(l.subs.iter().cloned());
                // (Git doesn't go into one it ignores, and `clean -ffd` into none: it took 65 ms where a folder with the same in it took the 21 s.)
                for j in out {
                    let mut c = git_in(root, named); c.args(["check-ignore", "-q", "--no-index", "--"]).arg(j.0.strip_prefix(root).unwrap_or(&j.0));
                    match if self.kept.contains(&j.0) { Err(String::new()) } else { run(c, 10) } { Ok(_) => {} Err(e) if no_word(&e) => return no_answer(e), Err(_) => return Some((j, None)) }
                }
                if has_git && d != root { if let Some(f) = leads_away(d, root, &own) { return Some((f, Some(d.clone()))); } }
            }
            let new: Vec<&PathBuf> = next.iter().filter(|d| !self.asked.contains_key(*d)).collect();
            if !new.is_empty() {
                // By the rules only (`--no-index`): with the index git goes through all of it for each name.
                let name = |d: &Path| d.strip_prefix(root).unwrap_or(d).to_string_lossy().replace('\\', "/");
                let mut c = git_in(root, named); c.args(["check-ignore", "-z", "--stdin", "--no-index"]);
                // (An error: none is, and all are looked through.)
                let out = run_in(c, Some(new.iter().map(|d| name(d) + "\0").collect()), 60).unwrap_or_default();
                let yes: std::collections::HashSet<&str> = out.split('\0').collect();
                let answers: Vec<(PathBuf, bool)> = new.iter().map(|d| (d.to_path_buf(), yes.contains(name(d).as_str()))).collect();
                self.asked.extend(answers);
            }
            level.clear();
            for d in next {
                if self.asked[&d] && !self.kept.contains(&d) { if std::fs::symlink_metadata(d.join(".git")).is_ok() { if let Some(f) = leads_away(&d, root, &own) { return Some((f, Some(d))); } } }
                else if !std::fs::symlink_metadata(&d).is_ok_and(|m| m.is_symlink()) || std::fs::canonicalize(&d).is_ok_and(|r| !root.starts_with(crate::trust::plain(&r)) && been.insert(r)) { level.push(d); }
            }
        }
        None
    }
    fn list(&mut self, d: &Path) -> Option<&Listed> {
        let at = std::fs::metadata(d).and_then(|m| m.modified()).ok()?;
        if self.dirs.get(d).is_none_or(|l| l.at != at) {
            let mut l = Listed { at, subs: vec![], git: false, out: vec![] };
            for e in std::fs::read_dir(d).ok()?.flatten() {
                let (name, Ok(t)) = (e.file_name(), e.file_type()) else { continue };
                if name.eq_ignore_ascii_case(".git") { l.git = true; continue; }
                if name.eq_ignore_ascii_case(".gitignore") {
                    let s = stamp(&e.path());
                    // (New rules in a folder looked at before: what git said about the folders in it may not hold.)
                    if self.rules.insert(e.path(), s) != Some(s) { self.asked.retain(|p, _| !p.starts_with(d) || p == d); }
                }
                // (Git goes through a junction as through a folder, but not through a symbolic link: one to another PC is left alone. No test has such a
                // link: Windows lets only an administrator make one, or a PC in developer mode.)
                if t.is_symlink() {
                    let Ok(to) = std::fs::read_link(e.path()) else { continue };
                    match away(d, &crate::trust::plain(&to).to_string_lossy(), d) { Some(to) => if is_junction(&e.path()) { l.out.push((e.path(), to)); }, None => if e.path().is_dir() { l.subs.push(e.path()); } }
                } else if t.is_dir() { l.subs.push(e.path()); }
            }
            // One that changed just now can change again within the same tick of the clock.
            if at.elapsed().map_or(true, |a| a.as_secs() < 2) { l.at = std::time::UNIX_EPOCH; }
            self.dirs.insert(d.into(), l);
        }
        self.dirs.get(d)
    }
}
/// `to`, written in a file of folder `from`, when it lies on another PC or a device: not on this PC's drives, `from`'s own share or that of the repo's git dir `own`. A link
/// on the way there counts too.
fn away(from: &Path, to: &str, own: &Path) -> Option<String> { away_by(from, to, own, &mut 0) }
/// `links` = how many it went through so far, in all: links that lead twice through the next would double the work each time.
fn away_by(from: &Path, to: &str, own: &Path, links: &mut u32) -> Option<String> {
    let at = |d: &Path, to: &str| crate::util::git_file_dir(d, &format!("gitdir: {to}"));
    // (`\\?\Volume{..}\`, what a drive mounted in a folder leads to, is a drive of this PC.)
    let mounted = to.get(..11).filter(|v| v.eq_ignore_ascii_case(r"\\?\Volume{")).map(|_| PathBuf::from(to));
    let Some(p) = mounted.or_else(|| at(from, to)).or_else(|| at(own, to)) else { return Some(to.trim().into()) };
    for a in p.ancestors().collect::<Vec<_>>().into_iter().rev().filter(|a| a.parent().is_some()) {
        if let Ok(l) = std::fs::read_link(a) { let l = crate::trust::plain(&l); let l = l.to_string_lossy(); *links += 1; if *links > 60 { return Some(l.into_owned()); } if let Some(to) = away_by(a.parent()?, &l, own, links) { return Some(to); } }
    }
    None
}
/// Where a link on the way to `p` leads, `p` itself included, when that is another PC: for a file in a project that the app opens by itself, or before the user
/// said that they trust the folder. Links are only read here, not followed. `home` = the folder the user chose (the project): it may lie on a share itself.
pub(crate) fn link_away(p: &Path, home: &Path) -> Option<String> { away(p.parent().unwrap_or(p), &p.to_string_lossy(), home) }
/// A link made with `mklink /J`. (It is asked of the entry itself: nothing the link leads to is opened.)
#[cfg(windows)]
fn is_junction(p: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt; use windows_sys::Win32::Storage::FileSystem as fs;
    // (`\\?\`: also a path longer than 260.)
    let p = std::path::absolute(p).map(|p| if p.to_string_lossy().starts_with(r"\\") { p } else { Path::new(&format!(r"\\?\{}", p.display())).into() }).unwrap_or_else(|_| p.into());
    let name: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    unsafe { let mut d: fs::WIN32_FIND_DATAW = std::mem::zeroed(); let h = fs::FindFirstFileW(name.as_ptr(), &mut d); if h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE { return true; } fs::FindClose(h); d.dwReserved0 == 0xA000_0003 }
}
#[cfg(not(windows))]
fn is_junction(_: &Path) -> bool { false }
/// The file of the `.git` in `d` that sends git away, and where to. Not where the user said yes to that very repo.
fn leads_away(d: &Path, root: &Path, own: &Path) -> Option<(PathBuf, String)> {
    if crate::trust::granted(d) { return None; }
    let read = |p: &Path| std::fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).trim_end_matches(['\n', '\r']).to_string());
    let bad = |file: &Path, from: &Path, to: &str| away(from, to, own).map(|to| (file.to_path_buf(), to));
    let link = |p: &Path| bad(p, d, &p.to_string_lossy());
    let g = d.join(".git");
    if let Some(f) = link(&g) { return Some(f); }
    let mut dirs = vec![if g.is_dir() { g } else {
        let t = read(&g)?; let to = t.strip_prefix("gitdir:")?;
        if let Some(f) = bad(&g, d, to) { return Some(f); }
        d.join(to.trim())
    }];
    if let Some(f) = link(&dirs[0].join("commondir")) { return Some(f); }
    if let Some(c) = read(&dirs[0].join("commondir")) {
        if let Some(f) = bad(&dirs[0].join("commondir"), &dirs[0], &c) { return Some(f); }
        dirs.push(dirs[0].join(c.trim()));
    }
    let mut read_already = std::collections::HashSet::new();
    for g in &dirs {
        for n in ["HEAD", "objects", "refs", "packed-refs", "index", "config", "config.worktree", "objects/info/alternates"] { if let Some(f) = link(&g.join(n)) { return Some(f); } }
        // (Each of the stores named there can name more.)
        let (mut stores, mut i) = (vec![g.join("objects")], 0);
        while i < stores.len() {
            let (at, list) = (stores[i].clone(), stores[i].join("info/alternates"));
            i += 1;
            for n in ["info", "pack", "info/alternates"] { if let Some(f) = link(&at.join(n)) { return Some(f); } }
            for l in read(&list).iter().flat_map(|t| t.lines()).filter(|l| !l.is_empty()) {
                // (In quotes git reads `\057` and the like as in C, and never writes such a line for a plain path: what it leads to can't be told from the text.)
                if l.starts_with('"') && l.contains('\\') { return Some((list, l.into())); }
                let l = l.trim_matches('"');
                if let Some(f) = bad(&list, &at, l) { return Some(f); }
                let Ok(next) = std::path::absolute(at.join(l)) else { continue };
                if !stores.contains(&next) { stores.push(next); }
                if stores.len() > 40 { return Some((list, String::new())); }
            }
        }
        for n in ["config", "config.worktree"] { if let Some(f) = settings_away(&g.join(n), root, own, &mut read_already) { return Some(f); } }
    }
    None
}
/// The same for a config file and those it includes, under whatever condition. "" = it can't be told. No file at all: git gave no answer, and why.
fn settings_away(file: &Path, root: &Path, own: &Path, done: &mut std::collections::HashSet<PathBuf>) -> Option<(PathBuf, String)> {
    let low = String::from_utf8_lossy(&std::fs::read(file).ok()?).to_lowercase();
    // (Files that include each other. Git gives up on ten levels; more files than this nobody has.)
    if !done.insert(std::path::absolute(file).ok()?) { return None; } // (as written: what it includes goes by the path it was reached by)
    if done.len() > 40 { return Some((file.into(), String::new())); }
    if !["include", "worktree", "refstorage"].iter().any(|k| low.contains(k)) { return None; }
    let dir = file.parent()?;
    let own_abs = std::path::absolute(own).ok()?;
    let mut c = git_in(root, Some(&own_abs)); c.args(["config", "--file"]).arg(file).args(["--no-includes", "-z", "--get-regexp", r"^(include\.path|includeif\..*\.path|core\.worktree|extensions\.refstorage)$"]);
    // (One that git can't read stops git too, once it has opened what stands before the fault.)
    let out = match run(c, 10) { Err(e) if no_word(&e) => return Some((PathBuf::new(), e)), Err(e) if !e.is_empty() => return Some((file.into(), String::new())), r => r.unwrap_or_default() };
    for (k, v) in out.split('\0').filter_map(|r| r.split_once('\n')) {
        // (`files:///x`: a store of its own for the branches.)
        let v = if k == "extensions.refstorage" { let Some((_, at)) = v.split_once("://") else { continue }; at } else { v };
        // (`~/x`: in the user's own folder. `~name` git doesn't know on Windows.)
        let at = match (v.strip_prefix("~/"), std::env::var_os("USERPROFILE")) { (Some(r), Some(h)) => Path::new(&h).join(r), _ => dir.join(v) };
        if let Some(to) = away(dir, &at.to_string_lossy(), own) { return Some((file.into(), to)); }
        if k == "extensions.refstorage" { for n in ["HEAD", "refs", "packed-refs", "reftable"] { let p = at.join(n); if let Some(to) = away(&at, &p.to_string_lossy(), own) { return Some((p, to)); } } }
        if k.starts_with("include") { if let Some(f) = settings_away(&at, root, own, done) { return Some(f); } }
    }
    None
}

/// A git command, and why it may not run (`may_run`): the runs below then give that as its error.
struct Git { c: Command, off: Option<String> }
impl std::ops::Deref for Git { type Target = Command; fn deref(&self) -> &Command { &self.c } }
impl std::ops::DerefMut for Git { fn deref_mut(&mut self) -> &mut Command { &mut self.c } }
/// Before each git the app starts in a folder: the user trusts it, and nothing in it sends git to another PC.
pub(crate) fn may_run(dir: &Path) -> Result<(), String> { crate::trust::check(dir)?; far(dir).map_err(|f| f.why) }
fn git(dir: &str, silent: bool) -> Git { Git { off: may_run(Path::new(dir)).err(), c: git_free(dir, silent) } }
/// `git` without the question whether the user trusts `dir`: only for a place that a git which was asked about led to.
fn git_led(dir: &Path) -> Git { Git { off: None, c: git_free(&dir.to_string_lossy(), true) } }
/// The same, not `silent`.
fn git_led_loud(dir: &Path) -> Git { Git { off: None, c: git_free(&dir.to_string_lossy(), false) } }
/// The git the app starts: the one in the PATH.
#[cfg(not(test))] pub(crate) fn program() -> &'static str { "git" }
#[cfg(test)] pub(crate) fn program() -> PathBuf { tests::PROGRAM.with_borrow(|p| p.clone().unwrap_or("git".into())) }
fn git_free(dir: &str, silent: bool) -> Command {
    let mut c = Command::new(program());
    #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
    c.arg("-C").arg(dir).env("GIT_TERMINAL_PROMPT", "0").args(if silent { &SAFE } else { safe(Path::new(dir)) });
    if !silent { c.args(CALM); }
    if silent { c.env(NO_LAZY_FETCH.0, NO_LAZY_FETCH.1).args(["-c", "credential.interactive=false"]).env("GCM_INTERACTIVE", "never").env("GIT_ASKPASS", "echo").env("SSH_ASKPASS", "echo").env("SSH_ASKPASS_REQUIRE", "never"); }
    c
}

/// How long a git call may take. On a busy PC git can take longer than the app would wait, and that must not decide a test.
pub(crate) fn limit(secs: u64) -> u64 { if cfg!(test) { 600 } else { secs } }

/// For a git that makes a commit or pushes: it can run the user's hooks, and those take as long as they take. Stopping what we started isn't enough: on Windows
/// the program we start is a small one (`Git\cmd\git.exe`) that starts the real git, which goes on alone. With its index taken away it then commits
/// an empty tree, a merge that was called undone still comes, and a `pre-push` that writes something is cut off by it, after which the push goes
/// out unchecked. Ending the hook too could lose edits it has set aside. So it is waited for, and
/// the Git pane says so (`Backend::git_busy`). Only a push can be stopped, by the user (`push`): the real git first, then its hook.
pub(crate) const NO_LIMIT: u64 = crate::util::NO_LIMIT;

const TOO_SLOW: &str = "git took too long, and may still be working on it. Look again in a moment";
const NO_ANSWER: &str = "git didn't answer (not installed, or it timed out)";
/// Not git's own words: it was too slow or didn't start, and the next time can go well.
fn no_word(e: &str) -> bool { [TOO_SLOW, NO_ANSWER].contains(&e) || e.as_bytes() == crate::util::CUT_SHORT }
/// Run git; Ok(stdout) or Err(what git said, one short text).
fn run(c: Git, secs: u64) -> Result<String, String> { run_in(c, None, secs) }
fn run_in(c: Git, stdin: Option<String>, secs: u64) -> Result<String, String> {
    #[cfg(test)] let short = tests::HOOK_SECS.get().filter(|_| c.get_args().any(|a| a == "commit" || a == "merge" || a == "push"));
    #[cfg(not(test))] let short = None;
    run_by(c, |c| crate::util::run_timeout(c, stdin, if secs == NO_LIMIT { secs } else { short.unwrap_or(limit(secs)) }))
}
fn run_by(c: Git, how: impl FnOnce(Command) -> Option<(bool, Vec<u8>, Vec<u8>)>) -> Result<String, String> {
    if let Some(why) = c.off { return Err(why); }
    let c = c.c;
    #[cfg(test)] if tests::MUTE.get().is_some_and(|m| c.get_args().any(|a| a == m)) { return Err("no answer".into()); }
    match how(c) {
        Some((true, out, _)) => Ok(String::from_utf8_lossy(&out).into_owned()),
        // (See `NO_LIMIT`: it may still finish.)
        Some((false, _, err)) if err == b"timed out" => Err(TOO_SLOW.into()),
        Some((false, _, err)) if err == crate::util::STOPPED => Err(STOPPED.into()),
        Some((false, _, err)) if err == crate::util::NOT_STOPPED => Err(NOT_STOPPED.into()),
        Some((false, out, err)) => { let e = String::from_utf8_lossy(&err); let e = if e.trim().is_empty() { String::from_utf8_lossy(&out).into_owned() } else { e.into_owned() }; Err(e.trim().to_string()) }
        None => Err(NO_ANSWER.into()),
    }
}

/// The repo `dir` is in. None = not a git repo (or no git).
pub fn locate(dir: &str) -> Option<Repo> {
    let mut c = git(dir, true);
    c.args(["rev-parse", "--path-format=absolute", "--git-common-dir", "--git-dir", "--show-prefix"]);
    let out = run(c, 10).ok()?;
    let mut l = out.lines();
    let common = PathBuf::from(l.next()?.trim());
    let own = PathBuf::from(l.next()?.trim());
    Some(Repo { common, own, prefix: l.next().unwrap_or("").trim().replace('\\', "/").to_lowercase() })
}

fn fetched_ms(common: &Path) -> u64 {
    std::fs::metadata(common.join("FETCH_HEAD")).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn look_here(dir: &str, args: &[&str], secs: u64) -> Result<String, String> { look(Path::new(dir), args, |a| { let mut c = git(dir, true); c.args(a); run(c, secs) }) }

/// The repo's state right now. None = git failed (the folder is gone, or it stopped being a repo).
pub fn status(dir: &str, repo: &Repo) -> Option<Status> {
    let l = links(Path::new(dir)).ok()?;
    let mut s = parse(&look_with(l.clone(), Path::new(dir), &["--branch"], |a| { let mut c = git(dir, true); c.args(a); run(c, 20) }).ok()?);
    s.strangers = l.strangers.iter().map(|p| { let f = l.root.join(p); Stranger { name: p.clone(), config: crate::trust::common(&f).map(|g| crate::trust::plain(&g.join("config")).to_string_lossy().into_owned()).unwrap_or_default(), folder: f.to_string_lossy().into_owned() } }).collect();
    s.closed = l.closed;
    s.fetched = fetched_ms(&repo.common);
    s.prefix = repo.prefix.clone();
    if repo.finishing() { s.added = 0; }
    else if s.added > 0 {
        let theirs = squashed(dir, repo);
        let (from, to) = (s.known(), s.tracked());
        let (own, new): (Vec<String>, Vec<String>) = s.files[from..to].iter().cloned().partition(|f| theirs.contains(f));
        s.squash = own.len() as u32;
        s.files.splice(from..to, own.into_iter().chain(new));
    }
    Some(s)
}

/// The staged new files that a `git merge --squash` brought (as in `Status.files`): those staged just as the merged branch has them. `SQUASH_MSG` names
/// that branch's last commit, but it stays behind when the squash is thrown away with `git restore` or `git rm`, so it says nothing about
/// any other staged file. Not known for the
/// squash's: a new file that was edited and staged again since, and those of the second branch of a squash of two.
fn squashed(dir: &str, repo: &Repo) -> std::collections::HashSet<String> {
    let none = Default::default;
    let Ok(text) = std::fs::read(repo.own.join("SQUASH_MSG")) else { return none() };
    let text = String::from_utf8_lossy(&text);
    let Some(tip) = text.lines().find_map(|l| l.strip_prefix("commit ")).filter(|t| t.len() >= 40 && t.bytes().all(|b| b.is_ascii_hexdigit())) else { return none() };
    let staged = |args: &[&str]| { let mut c = git(dir, true); c.args(["--no-optional-locks", "diff", "--cached", "--name-only", "--no-renames", "-z", NESTED]).args(args).arg("--"); run(c, 20).map(|o| o.split('\0').filter(|f| !f.is_empty()).map(low).collect::<std::collections::HashSet<String>>()) };
    // (Asked for by itself: a file of `git add -N` is not among the differences to `tip`.)
    let (Ok(new), Ok(other)) = (staged(&["--diff-filter=A", "HEAD"]), staged(&[tip])) else { return none() };
    new.difference(&other).cloned().collect()
}

/// Every untracked file of the repo by its name on disk (repo-root-relative; a repo in the repo is one entry ending in `/`).
fn untracked_files(dir: &str) -> Result<Vec<String>, String> {
    let mut l = git(dir, true); l.args(["--no-optional-locks", "ls-files", "--others", "--exclude-standard", "--full-name", "-z", "--", ":/"]);
    Ok(run(l, 60)?.split('\0').filter(|f| !f.is_empty()).map(String::from).collect())
}

/// The files of the folder `dir` (paths from it), tracked or new, without the ignored ones and those that are gone from the disk. A repo in the repo is one entry
/// ending in `/`. For the Code tab's tree.
pub(crate) fn listing(dir: &str) -> Result<Vec<String>, String> {
    let ask = |args: &[&str]| -> Result<Vec<String>, String> { let mut l = git(dir, true); l.args(["--no-optional-locks", "ls-files", "-z"]).args(args); Ok(run(l, 60)?.split('\0').filter(|f| !f.is_empty()).map(String::from).collect()) };
    let gone: std::collections::HashSet<String> = ask(&["--deleted"])?.into_iter().collect();
    // `H 100644 <id> 0<tab><path>`: a link to a repo has the mode 160000, and what a sparse checkout left out the tag `S` (`--deleted` passes over it).
    let known = ask(&["--cached", "--stage", "-t"])?.into_iter().filter_map(|r| { let (head, f) = r.split_once('\t')?; (!gone.contains(f) && (!head.starts_with(['S', 's']) || Path::new(dir).join(f).exists())).then(|| if head[1..].starts_with(" 160000 ") { format!("{f}/") } else { f.to_string() }) });
    Ok(known.chain(ask(&["--others", "--exclude-standard"])?).collect())
}

/// An untracked folder is one entry in `Status.files`: give the files in it that chats wrote (`touched`: project-relative) entries of their own,
/// so they can be ticked without the rest. The folder's entry stays, for the other files, if there are any. Asks git only when there is such a file.
pub fn split_folders(dir: &str, st: &mut Status, touched: &[String]) {
    let first = st.tracked();
    let in_folder = |f: &str| st.files[first..].iter().any(|d| d.ends_with('/') && f.len() > d.len() && f.starts_with(d.as_str()));
    let own: std::collections::HashSet<String> = touched.iter().map(|t| format!("{}{}", st.prefix, low(t))).filter(|f| in_folder(f)).collect();
    if own.is_empty() { return; }
    let Ok(all) = untracked_files(dir) else { return };
    let all: Vec<String> = all.iter().map(|f| low(f)).collect();
    let mut out = vec![];
    for d in st.files.split_off(first) {
        if !d.ends_with('/') { out.push(d); continue; }
        let (mine, rest): (Vec<&String>, Vec<&String>) = all.iter().filter(|f| f.starts_with(d.as_str())).partition(|f| own.contains(*f));
        out.extend(mine.iter().map(|f| f.to_string()));
        if mine.is_empty() || !rest.is_empty() { out.push(d); }
    }
    st.untracked = out.len() as u32;
    st.files.append(&mut out);
}

/// No clean-up by git after this command.
const NO_CLEAN_UP: [&str; 4] = ["-c", "gc.auto=0", "-c", "maintenance.auto=false"];
/// Update what is known about the remote (never touches the working tree or the local branch). `silent`: it may not ask for anything.
/// Not of the repos inside this one: git would fetch those with the programs of their own config.
pub fn fetch(dir: &str, silent: bool) -> Result<(), String> {
    let mut c = git(dir, silent);
    c.args(NO_CLEAN_UP).args(["fetch", "--quiet", "--no-recurse-submodules"]);
    c.env_remove(NO_LAZY_FETCH.0); // it talks to the remote anyway, and in a partial clone it may need an object from there
    // (One that may sign in can open the user's browser.)
    if silent { run(c, 90) } else { run_by(c, |c| crate::util::run_own(c, None, limit(90))) }.map(|_| ())
}

/// How closely `entries` (from `Status.files`) name this path, as git prints it: the length of the entry that is it, or of the nearest folder
/// that holds it. None = not at all. A file can have an entry of its own beside its folder's (`split_folders`), and then that one counts.
fn named(f: &str, entries: &[String]) -> Option<usize> { let f = low(f); entries.iter().filter(|p| **p == f || (p.ends_with('/') && f.starts_with(p.as_str()))).map(|p| p.len()).max() }
/// Is this path ticked, with `picked` the ticked entries and `out` the others?
fn ticked(f: &str, picked: &[String], out: &[String]) -> bool { named(f, picked) > named(f, out) }
/// Pathspecs for names on disk, one per NUL: for `--pathspec-from-file`, over stdin (any number of files; git's icase knows only ASCII).
fn specs(names: &[&str]) -> String { names.iter().map(|f| format!(":(top,literal){f}\0")).collect() }

/// Commit every change to the files git tracks (also renames, and a merge being finished) plus `new`, the new paths picked (from
/// `Status.files`). Any other new file stays out, also one made a moment ago. `out` = the untracked paths left unticked. A new file that isn't
/// picked but was staged since stops the commit, as it would go along. Ok = the new commit's short line.
pub fn commit_tracked(dir: &str, msg: &str, new: &[String], out: &[String]) -> Result<String, String> {
    let meanwhile = |f: &str| Err(format!("{f} isn't ticked but was staged meanwhile; look at the list again"));
    let now = locate(dir).and_then(|r| status(dir, &r)).ok_or("git couldn't read the folder's state")?;
    if let Some(f) = now.files[now.known()..now.tracked()].iter().find(|f| !ticked(f, new, out)) { return meanwhile(f); }
    // (`out` once more without rename detection: staged beside a deleted file, a new one can pass for its new name.)
    if !out.is_empty() {
        let mut d = git(dir, true); d.args(["--no-optional-locks", "diff", "--cached", "--name-only", "--diff-filter=A", "--no-renames", "-z", NESTED]);
        if let Some(f) = run(d, 60)?.split('\0').find(|f| !f.is_empty() && named(f, out) > named(f, new)) { return meanwhile(f); }
    }
    let l = links(Path::new(dir))?;
    if l.closed.is_empty() { let mut a = git(dir, false); a.args(["add", "-u"]); run(a, 60)?; }
    else {
        // `add -u` would look in every repo inside this one: the changed files by name.
        let names: String = changes_now(dir)?.iter().filter(|c| !matches!(c.y, '.' | '?')).flat_map(|c| [Some(&c.path), c.from.as_ref().filter(|_| c.y == 'R')]).flatten().map(|p| format!("{p}\0")).collect();
        let mut a = told(git_led_loud(&l.root), l.named.as_deref()); a.args(["update-index", "-z", "--add", "--remove", "--replace", "--stdin"]);
        run_in(a, Some(names), 60)?;
    }
    // (One that is gone by now is skipped.)
    let all = if new.is_empty() { vec![] } else { untracked_files(dir)? };
    let found: Vec<&str> = all.iter().map(String::as_str).filter(|f| ticked(f, new, out)).collect();
    if !found.is_empty() { let mut a = git(dir, false); a.args(["add", "--pathspec-from-file=-", "--pathspec-file-nul"]); run_in(a, Some(specs(&found)), 60)?; }
    something_staged(dir, None)?;
    let mut c = git(dir, false); c.args(["commit", "-m", msg]);
    // Refused (by a hook, say): the new files are as new as before.
    if let Err(e) = run(c, NO_LIMIT) { if !found.is_empty() { let _ = unstage(dir, &found); } return Err(e); }
    let mut l = git(dir, false); l.args(["log", "-1", "--format=%h %s"]);
    Ok(run(l, 10).unwrap_or_default().trim().to_string())
}

/// A commit of nothing prints a `git status`, which looks in every repo inside this one: asked before, where one is somebody's own.
/// Only a merge can be a commit of nothing: a cherry-pick or a revert that ended up empty is refused with that same list.
fn something_staged(dir: &str, index: Option<&Path>) -> Result<(), String> {
    let l = links(Path::new(dir))?;
    if l.closed.is_empty() || locate(dir).is_some_and(|r| r.has("MERGE_HEAD")) { return Ok(()); }
    let mut c = git(dir, true); c.args(["--no-optional-locks", "diff", "--cached", "--name-only", "-z", NESTED]);
    if let Some(i) = index { c.env("GIT_INDEX_FILE", i); }
    if run(c, 60)?.is_empty() { Err(format!("Nothing to commit (edits in {} aren't looked at: a git repository of its own)", l.closed.join(", "))) } else { Ok(()) }
}

/// Every changed path as it is right now, each untracked file by its own name.
fn changes_now(dir: &str) -> Result<Vec<Change>, String> {
    Ok(changes(&look_here(dir, &["--untracked-files=all"], 60)?))
}

/// Pathspec for a path from `Status.files` (repo-root-relative, lower case, `dir/` = a whole untracked folder): from the repo's top,
/// ignoring case (the stored paths are lower case), no wildcards.
fn spec(p: &str) -> String { format!(":(top,icase,literal){p}") }
/// The same for one path, also when its name has letters git's icase doesn't know (`Ü`): then by the name on disk.
fn spec_in(dir: &str, p: &str) -> String {
    let n = p.trim_end_matches('/').split('/').count();
    let real = |c: &Change| (low(&c.path) == p || (p.ends_with('/') && low(&c.path).starts_with(p))).then(|| c.path.split('/').take(n).collect::<Vec<_>>().join("/"));
    if p.is_ascii() { return spec(p); }
    changes_now(dir).ok().and_then(|v| v.iter().find_map(real)).map_or_else(|| spec(p), |f| format!(":(top,literal){f}"))
}

/// The repo's index, locked as git does it (`index.lock`): until this is dropped no other git stages or commits in this checkout. Our process
/// (its id and start time) and the last commit are in the file, so a lock left by an app that was closed in the middle is known for what it is (`free_index`).
struct IndexLock { own: PathBuf, lock: PathBuf }
const LOCK_MARK: &str = "catz-code ";
impl IndexLock {
    fn take(own: &Path) -> Result<IndexLock, String> {
        use std::io::{ErrorKind::{AlreadyExists, PermissionDenied}, Write};
        free_index(own);
        let lock = own.join("index.lock");
        for i in 0.. {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock) {
                Ok(mut f) => {
                    let l = IndexLock { own: own.into(), lock };
                    let mut write = |t: String| f.write_all(t.as_bytes()).map_err(|e| format!("can't lock git's index: {e}"));
                    let me = std::process::id();
                    // (`id@start`: an older build takes that for another git's lock, and leaves it alone.)
                    write(format!("{LOCK_MARK}{me}{}", crate::chathost::process_started(me).map(|s| format!("@{s}")).unwrap_or_default()))?;
                    // Only now: the git that was waited for can have made a commit.
                    write(format!(" {}", head_of(own)?))?;
                    return Ok(l);
                }
                // (Denied: Windows, while the file is being deleted.)
                Err(e) if matches!(e.kind(), AlreadyExists | PermissionDenied) && i < 20 => std::thread::sleep(std::time::Duration::from_millis(250)),
                Err(e) if e.kind() == AlreadyExists => break,
                Err(e) => return Err(format!("can't lock git's index: {e}")),
            }
        }
        Err("another git command is still working in this folder (index.lock); try again when it is done".into())
    }
    /// A copy of the index as it is, to change apart from it.
    fn copy(&self, name: &str) -> Result<OwnIndex, String> {
        let p = self.own.join(format!("catz-index-{name}-{}", std::process::id()));
        let from = self.own.join("index");
        if from.exists() { std::fs::copy(&from, &p).map_err(|e| format!("can't copy git's index: {e}"))?; } // (none before the first `git add`)
        Ok(OwnIndex(p))
    }
    /// Make this copy the index. (Another git may be reading it: then again.)
    fn put(&self, new: &OwnIndex) -> Result<(), String> {
        let to = self.own.join("index");
        for i in 0.. { match std::fs::rename(&new.0, &to) { Err(_) if i < 20 => std::thread::sleep(std::time::Duration::from_millis(100)), r => return r.map_err(|e| e.to_string()) } }
        Ok(())
    }
}
impl Drop for IndexLock { fn drop(&mut self) { let _ = std::fs::remove_file(&self.lock); } }
/// The commit a checkout is on, by its git dir (from `locate`; "" = none yet).
fn head_of(own: &Path) -> Result<String, String> {
    let mut c = git_led(own); c.args(["--git-dir", ".", "for-each-ref", "--count=1"]);
    run(c, 30)?; // (git answers here at all: then no `HEAD` below means there is no commit)
    let mut c = git_led(own); c.args(["--git-dir", ".", "rev-parse", "-q", "--verify", "HEAD"]);
    match run(c, 30) { Ok(h) => Ok(h.trim().to_string()), Err(e) if e.is_empty() => Ok(String::new()), Err(e) => Err(e) }
}
/// Is the app that wrote this lock still running? Its id alone can be another program's by now. One whose start time Windows won't tell is a
/// service or another user's, not the app. `start` None = a lock of an older build, which wrote no time.
fn still_there(pid: u32, start: Option<u64>) -> bool { crate::util::pid_alive(pid) && start.is_none_or(|s| crate::chathost::process_started(pid) == Some(s)) }
/// Bring this index in line with the commit made from it: a hook can have changed the files in it. Paths by name: the work tree isn't looked at.
fn as_committed(own: &Path, index: &Path, was: &str) -> Result<(), String> {
    let _ = std::fs::remove_file(index.with_extension("lock")); // (of a git that was cut off too)
    let mut c = git_led(own); c.args(["--git-dir", ".", "diff-tree", "-r", "-z", "--name-only", "--no-renames", "--no-commit-id", "--ignore-submodules=none"]).args(if was.is_empty() { vec!["--root", "HEAD"] } else { vec![was, "HEAD"] });
    let made = run(c, 60)?;
    let made: std::collections::HashSet<&str> = made.split('\0').filter(|f| !f.is_empty()).collect();
    // (`ita…`: an empty file of `git add -N` would pass for the same empty file in the commit.)
    // Only what differs from it: an entry that is written loses its `--skip-worktree` (a sparse checkout), and the file would pass for deleted.
    let mut c = git_led(own); c.env("GIT_INDEX_FILE", index).args(["--git-dir", ".", "diff-index", "--cached", "--ita-invisible-in-index", "-z", "--raw", "--no-renames", "--ignore-submodules=none", "HEAD"]);
    let out = run(c, 60)?;
    // `:<mode in HEAD> <mode here> <id in HEAD> <id here> <letter>`, then the path; not in HEAD = mode 0, which takes it out here too.
    let mut it = out.split('\0');
    let mut list = String::new();
    while let (Some(what), Some(path)) = (it.next(), it.next()) { let f: Vec<&str> = what.split(' ').collect(); if let ([mode, _, id, _, _], true) = (&f[..], made.contains(path)) { let mode = mode.trim_start_matches(':'); list.push_str(&format!("{mode} {id}\t{path}\0")); } }
    let mut c = git_led(own); c.env("GIT_INDEX_FILE", index).args(["--git-dir", ".", "update-index", "-z", "--index-info"]);
    run_in(c, Some(list), 60).map(|_| ())
}
/// Remove an `index.lock` that a closed app left in this checkout's git dir, and its copies of the index. Another git's lock stays. When its
/// commit was made already, the index it had ready for after that comes first: with the old one the next commit would undo it.
pub fn free_index(own: &Path) {
    let lock = own.join("index.lock");
    if !std::fs::metadata(&lock).is_ok_and(|m| m.len() < 128) { return; } // (nearly always: there is none)
    // One at a time: a lock that was read here as a dead app's must not be somebody's new one when it is removed.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(text) = std::fs::read_to_string(&lock) else { return };
    // (No commit in it: closed before it was written, or an older build. No index for after the commit goes by it then.)
    let Some((who, was)) = text.strip_prefix(LOCK_MARK).map(|t| t.split_once(' ').map_or((t, None), |(w, h)| (w, Some(h)))) else { return };
    let (pid, start) = who.split_once('@').map_or((who, None), |(p, s)| (p, Some(s)));
    let (Ok(pid), Ok(start)) = (pid.parse::<u32>(), start.map(str::parse::<u64>).transpose()) else { return };
    if still_there(pid, start) { return; }
    let after = own.join(format!("catz-index-after-{pid}"));
    if let Some(was) = was.filter(|_| after.exists()) {
        match head_of(own) {
            Ok(h) if h == was => {}
            // (Git too slow: again on the next look. Any other error would come back each time: then the index as it was made ready.)
            Ok(_) => if as_committed(own, &after, was).is_err_and(|e| no_word(&e)) || std::fs::rename(&after, own.join("index")).is_err() { return; },
            Err(_) => return,
        }
    }
    for n in ["commit", "after"] { let _ = std::fs::remove_file(own.join(format!("catz-index-{n}-{pid}"))); let _ = std::fs::remove_file(own.join(format!("catz-index-{n}-{pid}.lock"))); }
    let _ = std::fs::remove_file(&lock);
}
struct OwnIndex(PathBuf);
impl Drop for OwnIndex { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); let _ = std::fs::remove_file(self.0.with_extension("lock")); } }

/// Put these names in the index back to what the last commit has. Waits a moment for another git that is writing the index.
fn unstage(dir: &str, names: &[&str]) -> Result<(), String> {
    for i in 0.. {
        let mut r = git(dir, false); r.args(["reset", "-q", "--pathspec-from-file=-", "--pathspec-file-nul"]);
        match run_in(r, Some(specs(names)), 60) { Err(e) if i < 10 && e.contains("index.lock") => std::thread::sleep(std::time::Duration::from_millis(300)), r => return r.map(|_| ()) }
    }
    Ok(())
}

/// Commit exactly these paths (from `Status.files`) with this message; every other change, staged or not, stays as it was. `out` = the paths
/// left unticked (one can lie in a folder that is ticked). A renamed file goes with its old name. Ok = the new
/// commit's short line.
pub fn commit_paths(dir: &str, msg: &str, paths: &[String], out: &[String]) -> Result<String, String> {
    if paths.is_empty() { return Err("No files picked".into()); }
    let repo = locate(dir).ok_or("git couldn't read the folder's state")?;
    // (Its names count from the root git works in, which isn't always one that a git started there finds the repo from: `Top.named`.)
    let at = Path::new(dir);
    let Top { root: top, named: gd, .. } = root_git_takes(at, top_of(at)?.ok_or("git couldn't read the folder's state")?)?;
    // Not `commit --only`: that takes what is on disk under each name, so a file taken out of git (`rm --cached`) or a renamed one's old name
    // would come back. A copy of the index without what is staged of the others; the real one stays as it is if the commit is refused.
    // Locked all the while: a commit made in between by another chat would be undone by this one.
    let lock = IndexLock::take(&repo.own)?;
    let all = changes_now(dir)?;
    let torn: Vec<&str> = all.iter().filter(|c| c.is('u')).map(|c| c.path.as_str()).collect();
    if repo.has("MERGE_HEAD") || repo.has("CHERRY_PICK_HEAD") { return Err(format!("A merge is being finished, and its commit takes every changed file git tracks: {}tick them all", if torn.is_empty() { String::new() } else { format!("resolve the conflicts in {}, then ", torn.join(", ")) })); }
    if !torn.is_empty() { return Err(format!("Resolve the conflicts first in {}", torn.join(", "))); }
    let (mut gone, mut there, mut staged, mut others): (Vec<&str>, Vec<&str>, Vec<&str>, Vec<&str>) = (vec![], vec![], vec![], vec![]);
    for c in &all {
        // (Taken out of git but still on disk, a file is listed twice under one name: as deleted, ticked, and as new, not ticked.)
        let (yes, no) = (named(&c.path, paths), named(&c.path, out));
        let old = c.from.as_deref().filter(|_| c.is('R'));
        if yes.is_none() || yes < no || (yes == no && c.is('?')) { if !c.is('?') { others.push(&c.path); others.extend(old); } continue; }
        if c.y == 'D' || (c.x == 'D' && c.y == '.') { gone.push(&c.path); }
        // In the index as it is to be. Not read from the disk again: there it can be missing without being deleted (a sparse checkout, or the
        // user told git not to look: `--skip-worktree`, `--assume-unchanged`), and it would go out of the commit.
        else if c.y == '.' { staged.push(&c.path); }
        else { there.push(c.path.trim_end_matches('/')); } // (`/`: a repo in the repo)
        gone.extend(old);
    }
    if gone.is_empty() && there.is_empty() && staged.is_empty() { return Err("None of the ticked files has changes any more".into()); }
    let step = |index: &OwnIndex, args: &[&str], stdin: Option<String>, secs: u64| { let mut c = told(git_led_loud(&top), gd.as_deref()); c.env("GIT_INDEX_FILE", &index.0).args(args); run_in(c, stdin, secs) };
    let list = |names: &[&str]| Some(names.iter().map(|n| format!("{n}\0")).collect::<String>());
    const RESET: [&str; 4] = ["reset", "-q", "--pathspec-from-file=-", "--pathspec-file-nul"];
    let stage = |index: &OwnIndex| -> Result<(), String> {
        if !gone.is_empty() { step(index, &["update-index", "-z", "--force-remove", "--stdin"], list(&gone), 60)?; }
        if !there.is_empty() { step(index, &["update-index", "-z", "--add", "--remove", "--replace", "--stdin"], list(&there), 60)?; }
        Ok(())
    };
    let index = lock.copy("commit")?;
    if !others.is_empty() {
        step(&index, &RESET, Some(specs(&others)), 60)?;
        // A file and a folder of one name: putting back the unticked one took the ticked one out. That one is put in again, as it is staged.
        if !staged.is_empty() {
            const LIST: [&str; 3] = ["ls-files", "--stage", "-z"];
            let kept = step(&index, &LIST, None, 60)?;
            let kept: std::collections::HashSet<&str> = kept.split('\0').filter_map(|r| r.split_once('\t')).map(|r| r.1).collect();
            let lost: std::collections::HashSet<&str> = staged.iter().copied().filter(|f| !kept.contains(f)).collect();
            if !lost.is_empty() {
                let mut a = git_in(&top, gd.as_deref()); a.args(LIST);
                let back: String = run(a, 60)?.split_terminator('\0').filter(|r| r.split_once('\t').is_some_and(|r| lost.contains(r.1))).map(|r| format!("{r}\0")).collect();
                step(&index, &["update-index", "-z", "--index-info"], Some(back), 60)?;
            }
        }
    }
    stage(&index)?;
    // The real index for after the commit: these paths as they are committed, what else is staged stays. Ready before it, for `free_index`.
    let after = lock.copy("after")?;
    stage(&after)?;
    something_staged(dir, Some(&index.0))?;
    // (A clean-up would go by this index, and delete what is staged of the others when that is old enough.)
    step(&index, &[&NO_CLEAN_UP[..], &["commit", "-m", msg]].concat(), None, NO_LIMIT)?;
    let done: Vec<&str> = gone.iter().chain(&there).chain(&staged).copied().collect(); // (as committed: a hook can have changed them)
    step(&after, &RESET, Some(specs(&done)), 60).and_then(|_| lock.put(&after)).map_err(|e| format!("Committed, but git still lists the files as staged: {e}"))?;
    let mut l = git(dir, false); l.args(["log", "-1", "--format=%h %s"]);
    Ok(run(l, 10).unwrap_or_default().trim().to_string())
}

/// What git says about one changed file: `mark` M / A / D (against HEAD) or `?` (untracked), and its added / removed line counts.
/// `files` = how many files an untracked folder holds, without those with an entry of their own (0 = not a folder, or not known).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileInfo { pub mark: char, pub add: u32, pub del: u32, pub files: u32 }

/// `git diff <args>` in `dir`, of `spec` only when there is one: git stays out of the repos inside this one, and then what the user's own submodules
/// among them add to it.
fn diffs(dir: &str, args: &[&str], spec: Option<&str>) -> Vec<Result<String, String>> {
    let mut l = match links(Path::new(dir)) { Ok(l) => l, Err(e) => return vec![Err(e)] };
    l.show_hidden();
    let mut c = git(dir, true); c.args(CALM).args(["--no-optional-locks", "diff", NESTED]).args(args).arg("--").arg(spec.unwrap_or(":/")).args(but(&l.ours));
    let mut v = vec![run(c, 30)];
    // (`spec` names one path, or a new folder, which holds no link.)
    let ours: Vec<String> = l.ours.into_iter().filter(|p| spec.is_none_or(|s| low(s).ends_with(&format!("){}", low(p))))).collect();
    if !ours.is_empty() { let mut c = git(dir, true); c.args(["-c", AS_GIT, "--no-optional-locks", "diff"]).args(args).arg("--").args(only(&ours)); v.push(run(c, 30)); }
    v
}

/// `FileInfo` of each of `files` (a path from `Status.files`; keys are the same strings). A file git doesn't list against HEAD is `?`.
pub fn details(dir: &str, files: &[String]) -> std::collections::HashMap<String, FileInfo> {
    let mut by: std::collections::HashMap<String, FileInfo> = std::collections::HashMap::new();
    let diff = |how: &str| -> Vec<String> { diffs(dir, &["HEAD", how, "-z", "--no-renames"], None).into_iter().flatten().collect() };
    for o in diff("--name-status") {
        let mut it = o.split('\0');
        while let (Some(k), Some(p)) = (it.next(), it.next()) { if let Some(m) = k.chars().next() { by.insert(low(p), FileInfo { mark: if m == 'T' { 'M' } else { m }, ..Default::default() }); } }
    }
    for o in diff("--numstat") {
        for rec in o.split('\0') {
            let mut f = rec.splitn(3, '\t');
            let (Some(a), Some(d), Some(p)) = (f.next(), f.next(), f.next()) else { continue };
            if let Some(e) = by.get_mut(&low(p)) { e.add = a.parse().unwrap_or(0); e.del = d.parse().unwrap_or(0); }
        }
    }
    let mut held: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
    if files.iter().any(|f| f.ends_with('/')) {
        let own: std::collections::HashSet<&str> = files.iter().map(String::as_str).collect();
        for f in untracked_files(dir).unwrap_or_default().iter().map(|f| low(f)).filter(|f| !own.contains(f.as_str())) {
            for d in files.iter().filter(|d| d.ends_with('/') && f.starts_with(d.as_str())) { *held.entry(d).or_default() += 1; }
        }
    }
    files.iter().map(|f| (f.clone(), by.get(f).cloned().unwrap_or(FileInfo { mark: '?', files: held.get(f.as_str()).copied().unwrap_or(0), ..Default::default() }))).collect()
}

const DIFF_LINES: usize = 600;
fn capped(text: &str) -> String { capped_at(text, DIFF_LINES) }
fn capped_at(text: &str, max: usize) -> String {
    let n = text.lines().count();
    if n <= max { return text.to_string(); }
    format!("{}\n… {} more lines", text.lines().take(max).collect::<Vec<_>>().join("\n"), n - max)
}

/// The diff of one changed file (a path from `Status.files`) against HEAD; an untracked file is shown as all added, a folder as a list.
/// Reads only (`--no-optional-locks`). Long diffs are cut at `DIFF_LINES` lines. `files` = the whole list: a folder is shown without the files
/// that have an entry of their own in it (`split_folders`), as its count is.
pub fn diff_in_list(dir: &str, path: &str, files: &[String]) -> String {
    let spec = spec_in(dir, path);
    for r in diffs(dir, &["HEAD", "--no-color", PATCH[0], PATCH[1]], Some(&spec)) {
        match r { Ok(t) if !t.trim().is_empty() => return capped(&t), Err(e) if !e.is_empty() && !e.contains("unknown revision") && !e.contains("bad revision") => return format!("git: {e}"), _ => {} }
    }
    if path.ends_with('/') {
        let own: std::collections::HashSet<&str> = files.iter().map(String::as_str).filter(|f| *f != path).collect();
        // (Named from the project folder, like the list's rows.)
        let prefix = locate(dir).map(|r| r.prefix).unwrap_or_default();
        let shown = |f: &str| if low(f).starts_with(&prefix) { f.splitn(prefix.matches('/').count() + 1, '/').last().unwrap_or(f).to_string() } else { f.to_string() };
        let held: Vec<String> = untracked_files(dir).unwrap_or_default().iter().filter(|f| { let l = low(f); l.starts_with(path) && !own.contains(l.as_str()) }).map(|f| format!("+ {}", shown(f))).collect();
        return if held.is_empty() { "No changes.".into() } else { capped(&format!("new folder, {} files:\n{}", held.len(), held.join("\n"))) };
    }
    let mut c = git(dir, true);
    c.args(["--no-optional-locks", "ls-files", "--others", "--exclude-standard", "-z", "--"]).arg(&spec);
    let Ok(o) = run(c, 30) else { return "No changes.".into() };
    let found: Vec<&str> = o.split('\0').filter(|s| !s.is_empty()).collect();
    match found.as_slice() {
        [] => "No changes.".into(),
        // (A symbolic link: what git keeps of it is where it leads. Not what is in there: that can be on another PC.)
        [one] if std::fs::symlink_metadata(Path::new(dir).join(one)).is_ok_and(|m| m.is_symlink()) => format!("new link: {one}\n+{}", std::fs::read_link(Path::new(dir).join(one)).unwrap_or_default().display()),
        [one] => match std::fs::read(Path::new(dir).join(one)) {
            Ok(b) if b.contains(&0) => format!("new file: {one}\nBinary file, {} bytes", b.len()),
            Ok(b) => { let t = String::from_utf8_lossy(&b[..b.len().min(200_000)]).into_owned(); capped(&format!("new file: {one}\n{}", t.lines().map(|l| format!("+{l}")).collect::<Vec<_>>().join("\n"))) }
            Err(e) => format!("new file: {one}\n{e}"),
        },
        many => capped(&format!("new folder, {} files:\n{}", many.len(), many.iter().map(|f| format!("+ {f}")).collect::<Vec<_>>().join("\n"))),
    }
}

#[cfg(test)] pub fn file_diff(dir: &str, path: &str) -> String { diff_in_list(dir, path, &[]) }

/// What a commit-message draft is written from: the diffs of `paths` (some of `files`, the whole list) against HEAD, at most `max_chars` in all
/// (the rest is named, not shown), and the subjects of the last commits (the repo's own style). Reads only.
pub fn draft_material(dir: &str, paths: &[String], files: &[String], max_chars: usize) -> (String, Vec<String>) {
    let mut text = String::new();
    let mut left_out = vec![];
    for p in paths {
        if text.len() >= max_chars { left_out.push(p.as_str()); continue; }
        let d = diff_in_list(dir, p, files);
        let room = max_chars - text.len();
        let d = if d.len() > room { let mut cut = room; while !d.is_char_boundary(cut) { cut -= 1; } format!("{}\n(cut)", &d[..cut]) } else { d };
        text.push_str(&format!("=== {p}\n{d}\n"));
    }
    if !left_out.is_empty() { text.push_str(&format!("=== also changed, not shown: {}\n", left_out.join(", "))); }
    let mut c = git(dir, true);
    c.args(["--no-optional-locks", "log", "-8", "--format=%s"]);
    let subjects = run(c, 30).map(|o| o.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()).unwrap_or_default();
    (text, subjects)
}

/// Push the current branch to the branch it tracks. Never forces.
/// It waits for a `pre-push` as long as that takes (`NO_LIMIT`), but a server that stopped answering ends it: git gives up on a transfer that has stood
/// still for 10 minutes. (The hook's time isn't in that. Over ssh only the system's own limits end it.) The user can end it too, by `stop`: `STOPPED`.
pub fn push(dir: &str, stop: &Stop) -> Result<(), String> {
    let mut c = git(dir, false); c.args(["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=600", "push"]);
    run_by(c, |c| crate::util::run_stoppable(c, stop)).map(|_| ())
}
/// (Stopped in a hook or a sign-in nothing went out. After that git may have been waiting for no more than the server's last word.)
pub const STOPPED: &str = "the push was stopped. If it was already sending, GitHub may have it: Fetch shows that";
const NOT_STOPPED: &str = "the push couldn't be stopped and may still go out. Fetch shows whether it did";
/// Why `push` didn't work, after what did ("Committed x, but …").
pub fn push_failed(e: &str) -> String { if [STOPPED, NOT_STOPPED].contains(&e) { e.into() } else { format!("the push failed: {}", e.lines().next().unwrap_or("")) } }

/// Fetch, then move the branch forward to the remote's. Fails (changing nothing) when the two have diverged.
pub fn pull(dir: &str) -> Result<(), String> {
    fetch(dir, false)?;
    stay_out(Path::new(dir), "merge")?;
    let mut c = git(dir, false); c.args(["merge", "--ff-only", "@{u}"]);
    run(c, NO_LIMIT).map(|_| ())
}

/// Fetch, then merge the remote branch into the local one (a merge commit). On a conflict the merge is undone and the error says so.
pub fn merge(dir: &str) -> Result<(), String> {
    fetch(dir, false)?;
    merge_here(dir, "@{u}", |e| format!("Merge has conflicts and was undone; merge it by hand or ask a chat. {}", e.lines().next().unwrap_or("")))
}

/// Merge `from` into the branch `dir` is on. One that fails is undone, and `conflict` words what git said.
/// Where both sides moved a submodule git looks for the commits in there, and would fetch one it lacks with the programs of that config. So a real
/// merge in a project with submodules fetches nothing on its way; what a partial clone lacks for it is fetched before. (A fast-forward doesn't look
/// in there.)
fn merge_here(dir: &str, from: &str, conflict: impl Fn(&str) -> String) -> Result<(), String> {
    let l = stay_out(Path::new(dir), "merge")?;
    let mut c = git(dir, false); c.args(["merge", "--no-edit", from]);
    if l.any {
        let holds = |newer: &str, older: &str| { let mut f = git(dir, true); f.args(["merge-base", "--is-ancestor", older, newer]); run(f, 30).is_ok() };
        if !holds(from, "HEAD") && !holds("HEAD", from) { get_files_for_merge(dir, from, false)?; c.env(NO_LAZY_FETCH.0, NO_LAZY_FETCH.1); }
    }
    let Err(e) = run(c, NO_LIMIT) else { return Ok(()) };
    let mut a = git(dir, false); a.args(["merge", "--abort"]);
    // (No merge to undo, yet git can have taken files away before it missed one.)
    if run(a, 30).is_err() && e.contains("lazy fetching disabled") { return Err("The merge stopped: this partial clone lacks a file for it. Look at the list of changes before you commit, and do the merge by hand in a terminal".into()); }
    Err(conflict(&e))
}
/// In a partial clone: have git fetch, from the project's own remote, every file that either side of a merge changed, as it was and as it is. A
/// diff of two commits does that, all at once, and stays out of submodules. `silent`: it may not ask for anything (as in `fetch`).
pub(crate) fn get_files_for_merge(dir: &str, from: &str, silent: bool) -> Result<(), String> {
    let mut k = git(dir, true); k.args(["config", "--get-regexp", r"^(extensions\.partialclone|remote\..*\.promisor)$"]);
    if run_or_none(k).is_empty() { return Ok(()); }
    let failed = |e: String| format!("Couldn't get the files this merge needs from the remote, so nothing was changed. {}", e.lines().find(|l| l.starts_with("fatal")).unwrap_or(&e));
    let get = |a: &str, b: &str| { let mut c = git(dir, silent); c.env_remove(NO_LAZY_FETCH.0).args(NO_CLEAN_UP).args(["diff", "--shortstat", "--no-renames", "--no-relative", "--ignore-submodules=all"]).args(PATCH).args([a, b, "--"]); c };
    // Two branches that were merged into each other have several bases. Git merges those first, from the last one it lists to the first, each merge with bases of its own.
    let (mut todo, mut seen) = (vec![vec![from.to_string(), "HEAD".into()]], std::collections::HashSet::new());
    while let Some(sides) = todo.pop() {
        let mut b = git(dir, true); b.args(["merge-base", "--all"]).args(&sides);
        // (None: it fails without a word, and git refuses such a merge itself.)
        let out = match run(b, 180) { Err(e) if !e.is_empty() => return Err(failed(e)), r => r.unwrap_or_default() };
        let bases: Vec<String> = out.lines().rev().map(String::from).collect();
        for (base, side) in bases.iter().flat_map(|b| sides.iter().map(move |s| (b, s))) {
            if !seen.insert((base.clone(), side.clone())) { continue; }
            if seen.len() > 60 { return Ok(()); } // (a history like that: what is missing then stops the merge)
            run(get(base, side), 180).map_err(failed)?;
        }
        // Several bases: git merges them into one, and that is often the very file an earlier merge of just these made. Git writes it, but where that folder
        // of `.git/objects` was read before (its id says which: by chance) it then takes the file for missing, and stops. So those are fetched too, if they can be.
        if bases.len() > 1 {
            let mut m = git(dir, true); m.args(["rev-list", "--merges", "--parents"]).args(&sides).arg("--not").args(&bases).arg("--");
            for l in run_or_none(m).lines() {
                let ids: Vec<&str> = l.split_whitespace().collect();
                if let [made, first, ..] = ids[..] && ids[1..].iter().all(|p| bases.iter().any(|b| b == p)) { let _ = run(get(first, made), 180); }
            }
        }
        todo.extend((1..bases.len()).map(|i| bases[..=i].iter().rev().cloned().collect()));
    }
    Ok(())
}
/// A branch name that git would read as an option (a cloned repo can bring `--force-create=main`).
fn no_option(name: &str) -> Result<(), String> { if name.starts_with('-') { Err(format!("The branch name \"{name}\" starts with a \"-\", which git reads as an option; rename the branch first")) } else { Ok(()) } }

/// One branch for the Git pane's branch menu and merge card. `remote` = only on the remote (`origin/x`, no local branch of that name);
/// `at` = its newest commit (ms since the epoch); `upstream` = a local branch that tracks a remote one (so it can be pushed).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Branch { pub name: String, pub remote: bool, pub at: u64, pub current: bool, pub upstream: bool }

/// Parse `git for-each-ref --format=BRANCH_FORMAT refs/heads refs/remotes`: local branches (current first, then newest first), then the
/// remote branches no local one has the name of or tracks (newest first). `origin/HEAD` is left out. Pure.
pub fn parse_branches(out: &str) -> Vec<Branch> {
    let (mut local, mut remote, mut tracked) = (vec![], vec![], std::collections::HashSet::new());
    for l in out.lines() {
        let f: Vec<&str> = l.split('\x1f').collect();
        if f.len() < 5 || f[0].ends_with("/HEAD") { continue; }
        let at = f[2].trim().parse::<u64>().unwrap_or(0) * 1000;
        if f[0].starts_with("refs/heads/") {
            if !f[4].is_empty() { tracked.insert(f[4].to_string()); }
            local.push(Branch { name: f[1].into(), remote: false, at, current: f[3] == "*", upstream: !f[4].is_empty() });
        } else if f[0].starts_with("refs/remotes/") { remote.push(Branch { name: f[1].into(), remote: true, at, current: false, upstream: false }); }
    }
    let names: std::collections::HashSet<String> = local.iter().map(|b| b.name.clone()).collect();
    remote.retain(|b| !tracked.contains(&b.name) && !b.name.split_once('/').is_some_and(|(_, n)| names.contains(n)));
    local.sort_by(|a, b| b.current.cmp(&a.current).then(b.at.cmp(&a.at)));
    remote.sort_by(|a, b| b.at.cmp(&a.at));
    local.extend(remote);
    local
}
const BRANCH_FORMAT: &str = "%(refname)%1f%(refname:short)%1f%(committerdate:unix)%1f%(HEAD)%1f%(upstream:short)";

/// Every branch of the repo (see `parse_branches`). Reads only.
pub fn branches(dir: &str) -> Vec<Branch> {
    let mut c = git(dir, true);
    c.args(["--no-optional-locks", "for-each-ref", &format!("--format={BRANCH_FORMAT}"), "refs/heads", "refs/remotes"]);
    run(c, 20).map(|o| parse_branches(&o)).unwrap_or_default()
}

/// Changes to tracked files (staged or not); untracked files don't count. None = git failed.
fn tracked_changes(dir: &str) -> Option<usize> {
    look_here(dir, &["--untracked-files=no"], 20).ok().map(|o| changes(&o).len())
}

/// Switch the project to another branch. `name` from `Branch.name`: a remote-only one (`origin/x`) becomes a local branch `x` that tracks it.
/// Refused while tracked files have changes (they would move along, or block halfway).
pub fn switch(dir: &str, name: &str, remote: bool) -> Result<(), String> {
    no_option(name)?;
    // (First: a submodule git can't read counts as changed, and no commit takes that away.)
    stay_out(Path::new(dir), "switch")?;
    match tracked_changes(dir) { Some(0) => {} Some(n) => return Err(format!("{n} changed file(s) aren't committed; commit them first, then switch")), None => return Err("git couldn't read the folder's state".into()) }
    let mut c = git(dir, false);
    c.args(["switch", "--quiet"]); // (else it ends with a list of the changes, by the `.gitmodules` of the branch it went to)
    if remote { c.args(["--track", name]); } else { c.arg(name); }
    run(c, 60).map(|_| ())
}

/// Start a new branch at the current commit and switch to it; changes that aren't committed stay as they are.
pub fn new_branch(dir: &str, name: &str) -> Result<(), String> {
    let name = name.trim();
    let mut k = git(dir, true); k.args(["check-ref-format", "--branch", name]);
    if name.is_empty() || name.starts_with('-') || run(k, 10).is_err() { return Err(format!("\"{name}\" can't be a branch name")); }
    let mut c = git(dir, false); c.args(["switch", "--quiet", "-c", name]);
    run(c, 30).map(|_| ())
}

/// What merging `from` into `into` would bring: how many commits, the newest subjects (up to `n`), and the files that would conflict
/// (`None` = git couldn't tell, e.g. a git older than 2.38). Reads only (merge-tree writes objects, never a branch or the working tree).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergePreview { pub count: usize, pub subjects: Vec<String>, pub conflicts: Option<Vec<String>> }
pub fn merge_preview(dir: &str, from: &str, into: &str, n: usize) -> Result<MergePreview, String> {
    no_option(from)?; no_option(into)?;
    let range = format!("{into}..{from}");
    let mut c = git(dir, true); c.args(["--no-optional-locks", "rev-list", "--count", &range]);
    let count = run(c, 20)?.trim().parse::<usize>().unwrap_or(0);
    let mut l = git(dir, true); l.args(["--no-optional-locks", "log", &format!("-{n}"), "--format=%s", &range]);
    let subjects = run(l, 20).map(|o| o.lines().map(String::from).collect()).unwrap_or_default();
    let conflicts = if count == 0 { Some(vec![]) } else {
        let mut m = git(dir, true); m.args(["merge-tree", "--write-tree", "--name-only", "--no-messages", into, from]);
        if let Some(why) = m.off { return Err(why); }
        match crate::util::run_timeout(m.c, None, limit(60)) {
            Some((true, _, _)) => Some(vec![]),
            // Exit 1 with nothing on stderr = conflicts: the tree's id, then the conflicted files. Anything else = can't tell.
            Some((false, out, err)) if err.iter().all(u8::is_ascii_whitespace) => {
                let out = String::from_utf8_lossy(&out);
                let mut it = out.lines();
                if it.next().is_some_and(|h| h.len() >= 40 && h.chars().all(|c| c.is_ascii_hexdigit())) { let mut v: Vec<String> = it.take_while(|x| !x.is_empty()).map(String::from).collect(); v.dedup(); Some(v) } else { None }
            }
            _ => None,
        }
    };
    Ok(MergePreview { count, subjects, conflicts })
}

/// Merge branch `from` into branch `into` (a merge commit, or a fast-forward), then push `into` when asked (`push_after`, which can stop that push). `current` = the branch the
/// project is on: `into` == `current` merges right in the project folder; any other `into` is merged in a side copy (a temporary git
/// worktree), so the project folder and the files chats are editing don't move. A conflict undoes the merge. Ok = what happened.
pub fn merge_branch(dir: &str, from: &str, into: &str, current: &str, push_after: Option<&Stop>) -> Result<String, String> {
    if from == into { return Err("Pick two different branches".into()); }
    no_option(from)?; no_option(into)?;
    let conflict = |e: &str| format!("Merging {from} into {into} has conflicts, so it was undone; merge it by hand or ask a chat. {}", e.lines().next().unwrap_or(""));
    let tail = |work: &str| -> String {
        let Some(stop) = push_after else { return format!("Merged {from} into {into}") };
        match push(work, stop) { Ok(_) => format!("Merged {from} into {into} and pushed it"), Err(e) => format!("Merged {from} into {into}, but {}", push_failed(&e)) }
    };
    if into == current {
        return merge_here(dir, from, conflict).map(|_| tail(dir));
    }
    let tmp = std::env::temp_dir().join(format!("catz-merge-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)));
    let t = tmp.to_string_lossy().into_owned();
    let mut w = git(dir, false); w.args(["worktree", "add", "--quiet", &t, into]);
    if let Err(e) = run(w, 300) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(if e.contains("already") { format!("{into} is open in another folder (a worktree), so it can't be merged into from here") } else { format!("Couldn't make a side copy of {into}: {}", e.lines().next().unwrap_or("")) });
    }
    let mut c = git(&t, false); c.args(["merge", "--no-edit", from]);
    let r = match run(c, NO_LIMIT) { Ok(_) => Ok(tail(&t)), Err(e) => { let mut a = git(&t, false); a.args(["merge", "--abort"]); let _ = run(a, 30); Err(conflict(&e)) } };
    // The side copy is ours alone: remove it (forced only if git still finds something in it), then forget it.
    let mut rm = git(dir, false); rm.args(["worktree", "remove", &t]);
    if run(rm, 60).is_err() { let mut f = git(dir, false); f.args(["worktree", "remove", "--force", &t]); let _ = run(f, 60); }
    let _ = std::fs::remove_dir_all(&tmp);
    let mut pr = git(dir, true); pr.args(["worktree", "prune"]); let _ = run(pr, 30);
    r
}

/// One commit of the Git pane's History tab. `at` = commit time (ms since the epoch); `pushed` = the branch's remote has it
/// (false for every commit when the branch tracks no remote).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commit { pub sha: String, pub short: String, pub subject: String, pub body: String, pub author: String, pub at: u64, pub parents: usize, pub pushed: bool }

/// The records of a `git log` whose format has a `%x00` before each of its `N` fields, the commit's id first. A message, a name or a reflog text can hold
/// every other separator, and with it a made-up record; none can hold a NUL. The ids go back to git as arguments, so a record counts only when its id is hex
/// (and `--end-of-options` stands before one in a command).
pub(crate) fn records<const N: usize>(out: &str) -> Vec<[&str; N]> {
    let f: Vec<&str> = out.split('\0').skip(1).collect();
    f.chunks_exact(N).filter_map(|r| r.try_into().ok()).filter(|r: &[&str; N]| !r[0].is_empty() && r[0].bytes().all(|b| b.is_ascii_hexdigit())).collect()
}
const LOG_FORMAT: &str = "%x00%H%x00%h%x00%P%x00%ct%x00%an%x00%s%x00%b";
/// Parse `git log --format=LOG_FORMAT` (see `records`). `pushed` is left false.
pub fn parse_log(out: &str) -> Vec<Commit> {
    records(out).into_iter().map(|[sha, short, parents, at, author, subject, body]| Commit { sha: sha.into(), short: short.into(), parents: parents.split_whitespace().count(), author: author.into(), at: at.parse::<u64>().unwrap_or(0) * 1000, subject: subject.into(), body: body.trim().into(), pushed: false }).collect()
}

/// The commits the branch's remote doesn't have yet (full shas). None = git couldn't tell (no remote branch, or it is gone).
fn unpushed(dir: &str) -> Option<std::collections::HashSet<String>> {
    let mut c = git(dir, true); c.args(["--no-optional-locks", "rev-list", "@{u}..HEAD"]);
    run(c, 20).ok().map(|o| o.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

/// The last `n` commits of the current branch, newest first, each marked pushed or not (`upstream` = the branch tracks a remote). Reads only.
pub fn log(dir: &str, n: usize, upstream: bool) -> Vec<Commit> {
    let mut c = git(dir, true);
    c.args(["--no-optional-locks", "log", &format!("-{n}"), &format!("--format={LOG_FORMAT}")]);
    let mut v = run(c, 30).map(|o| parse_log(&o)).unwrap_or_default();
    if upstream && let Some(mine) = unpushed(dir) { for x in &mut v { x.pushed = !mine.contains(&x.sha); } }
    v
}

/// What one commit changed (the patch, no header), cut at `COMMIT_LINES` lines. Reads only.
pub fn show(dir: &str, sha: &str) -> String {
    let mut c = git(dir, true);
    c.args(["--no-optional-locks", "show", "--no-color", "--format=", "--first-parent"]).args(PATCH).args(["--end-of-options", sha, "--"]);
    match run(c, 30) { Ok(t) if t.trim().is_empty() => "No file changes in this commit.".into(), Ok(t) => capped_at(&t, COMMIT_LINES), Err(e) => format!("git: {e}") }
}
const COMMIT_LINES: usize = 2000;

/// Undo the last commit and keep its changes (`reset --soft HEAD~1`): only for an ordinary commit (one parent) the remote doesn't have yet,
/// so nothing pushed is ever rewritten. Ok = the undone commit's subject and the files that were new in it (as in `Status.files`).
pub fn undo_last(dir: &str, upstream: bool) -> Result<(String, Vec<String>), String> {
    let mut c = git(dir, false); c.args(["log", "-1", &format!("--format={LOG_FORMAT}")]);
    let head = parse_log(&run(c, 20)?).into_iter().next().ok_or("No commit to undo")?;
    if head.parents != 1 { return Err("Only an ordinary commit can be undone here (this one is the first commit or a merge)".into()); }
    if upstream && !unpushed(dir).ok_or("Can't tell whether that commit is pushed (the remote branch is gone?), so it isn't undone")?.contains(&head.sha) { return Err("That commit is already pushed; undoing it here would rewrite the remote's history".into()); }
    let mut n = git(dir, true); n.args(["diff", "HEAD~1", "HEAD", "--name-only", "--diff-filter=A", "--no-renames", "-z", NESTED]);
    let new = run(n, 60)?.split('\0').filter(|f| !f.is_empty()).map(low).collect();
    let mut r = git(dir, false); r.args(["reset", "--soft", "HEAD~1"]);
    run(r, 30)?;
    Ok((head.subject, new))
}

/// "4m ago" for the popover's "Fetched" row.
pub fn ago(now_ms: f64, at_ms: u64) -> String {
    if at_ms == 0 { return "never".into(); }
    let m = ((now_ms - at_ms as f64) / 60_000.0).max(0.0);
    if m < 1.0 { "just now".into() } else if m < 60.0 { format!("{} min ago", m as u32) } else if m < 1440.0 { format!("{} h ago", (m / 60.0) as u32) } else { format!("{} d ago", (m / 1440.0) as u32) }
}

/// For tests: what somebody else's `.git/config` can do. Each program it names writes a line into the file this returns.
#[cfg(test)]
pub(crate) fn booby_trap(dir: &Path) -> PathBuf {
    for (k, v) in [("core.repositoryFormatVersion", "1"), ("extensions.partialClone", "origin"), ("remote.origin.promisor", "true")] { by_hand(dir, &["config", k, v]); }
    arm(dir, &[("core.fsmonitor", "fsmonitor"), ("diff.trap.textconv", "textconv"), ("core.sshCommand", "ssh")])
}
#[cfg(test)]
fn arm(dir: &Path, programs: &[(&str, &str)]) -> PathBuf {
    let (ran, sh) = (dir.join(".git/ran"), dir.join(".git/trap.sh"));
    let slash = |p: &Path| p.to_string_lossy().replace('\\', "/");
    std::fs::write(&sh, format!("#!/bin/sh\necho \"$1\" >> '{}'\n[ \"$1\" != clean ] || cat\n", slash(&ran))).unwrap();
    by_hand(dir, &["config", "remote.origin.url", "ssh://example.invalid/x"]);
    for (k, what) in programs { by_hand(dir, &["config", k, &format!("sh '{}' {what}", slash(&sh))]); }
    std::fs::write(dir.join(".git/info/attributes"), "*.rs diff=trap filter=trap\n").unwrap();
    ran
}
/// For tests: git as the user types it, but for `core.fsmonitor`, and without the maintenance a commit can start, which `lose_blob` can't have: it
/// packs all objects once the ids of two of them start with `17` (git's guess that there are many), so a repo with new ids each run gets packed now
/// and then. To have it at every commit: `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=maintenance.geometric-repack.auto GIT_CONFIG_VALUE_0=-1`. It has to succeed.
#[cfg(test)]
pub(crate) fn by_hand(dir: &Path, args: &[&str]) {
    let o = Command::new("git").arg("-C").arg(dir).args(["-c", "core.fsmonitor=false", "-c", "maintenance.auto=false", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"]).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}
/// For tests: the programs a trap started since the last look.
#[cfg(test)]
pub(crate) fn took(ran: &Path) -> String { let t = std::fs::read_to_string(ran).unwrap_or_default(); remove(ran); t }
/// (Something else on the PC, a virus scanner say, can hold a new file for a moment. Left there, its lines would count again at the next look.)
#[cfg(test)]
fn remove(p: &Path) {
    for _ in 0..250 { match std::fs::remove_file(p) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(std::time::Duration::from_millis(20)), _ => return } }
    panic!("can't remove {}", p.display());
}
/// For tests: somebody else's repo unpacked in `dir/name` and committed there with everything else, so `dir` holds a link to it. Its file
/// `b.rs` was changed since: a git that looks for changes in there starts its programs. Returns the file `took` reads.
#[cfg(test)]
pub(crate) fn nested_trap(dir: &Path, name: &str) -> PathBuf {
    let sub = dir.join(name);
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("b.rs"), "one\n").unwrap();
    by_hand(dir, &["config", "maintenance.auto", "false"]);
    by_hand(&sub, &["init", "-q", "-b", "main"]); by_hand(&sub, &["add", "."]); by_hand(&sub, &["commit", "-qm", "theirs"]);
    by_hand(dir, &["add", name]); by_hand(dir, &["commit", "-qm", "link"]);
    let ran = arm(&sub, &[("core.fsmonitor", "fsmonitor"), ("filter.trap.clean", "clean"), ("diff.external", "external"), ("core.sshCommand", "ssh")]);
    std::fs::write(sub.join("b.rs"), "two\n").unwrap();
    ran
}
/// For tests: `dir`'s own `.gitmodules` names the nested repo and asks for all its changes, which a `-c diff.ignoreSubmodules` doesn't undo.
#[cfg(test)]
pub(crate) fn list_nested(dir: &Path, name: &str) {
    let f = dir.join(".gitmodules");
    // (One is left out of every list, and the name of the other isn't UTF-8.)
    let mut t = std::fs::read(&f).unwrap_or_default();
    t.extend(format!("[submodule \"quiet-{name}\"]\n\tpath = quiet-{name}\n\turl = ./x\n\tignore = all\n[submodule \"g").bytes().chain([0xE9]).chain(format!("t-{name}\"]\n\tpath = {name}\n\turl = ./x\n\tignore = none\n").bytes()));
    std::fs::write(&f, t).unwrap();
    by_hand(dir, &["add", ".gitmodules"]); by_hand(dir, &["commit", "-qm", "modules"]);
}
/// For tests: a submodule `name` in `dir` as `git submodule add` makes it, committed, with the file `b.rs`. Returns its folder.
#[cfg(test)]
pub(crate) fn add_submodule(dir: &Path, name: &str) -> PathBuf {
    let from = dir.join(".git").join(format!("from-{name}"));
    std::fs::create_dir_all(&from).unwrap(); std::fs::write(from.join("b.rs"), "one\n").unwrap();
    by_hand(&from, &["init", "-q", "-b", "main"]); by_hand(&from, &["add", "."]); by_hand(&from, &["commit", "-qm", "lib"]);
    by_hand(dir, &["-c", "protocol.file.allow=always", "submodule", "--quiet", "add", &from.to_string_lossy(), name]);
    by_hand(dir, &["commit", "-qm", "submodule"]);
    dir.join(name)
}
/// For tests: take the blob of `file` in HEAD out of the repo, as in a partial clone.
#[cfg(test)]
pub(crate) fn lose_blob(dir: &Path, file: &str) {
    let o = Command::new("git").arg("-C").arg(dir).args(["-c", "core.fsmonitor=false", "rev-parse", "--verify", &format!("HEAD:{file}")]).output().unwrap();
    assert!(o.status.success(), "git rev-parse HEAD:{file}: {}", String::from_utf8_lossy(&o.stderr));
    let id = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let p = dir.join(".git/objects").join(&id[..2]).join(&id[2..]);
    assert!(p.exists(), "{file} ({id}) is no loose object: git's maintenance packed it, so this repo needs `maintenance.auto=false`");
    // (git makes them read-only, and Windows doesn't delete those)
    let mut perm = std::fs::metadata(&p).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)] perm.set_readonly(false);
    std::fs::set_permissions(&p, perm).unwrap();
    remove(&p);
}

/// What `f` gives on this thread when git doesn't start.
#[cfg(test)]
pub(crate) fn without_git<T>(f: impl FnOnce() -> T) -> T { tests::PROGRAM.set(Some("no-such-git".into())); let r = f(); tests::PROGRAM.set(None); r }
/// What `f` gives on this thread with the git the app gets on Windows (`tests::wrapper`).
#[cfg(test)]
pub(crate) fn through_wrapper<T>(f: impl FnOnce() -> T) -> T { tests::PROGRAM.set(tests::wrapper()); let r = f(); tests::PROGRAM.set(None); r }

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    thread_local! {
        /// The git this test's calls start, in place of the one in the PATH.
        pub(super) static PROGRAM: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
        /// The limit of this test's commits, merges and pushes, where they have one.
        pub(super) static HOOK_SECS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
        /// A call of this test's with this argument gets no answer.
        pub(super) static MUTE: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
        /// How often this test asked for `links`.
        pub(super) static LOOKS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    /// The git the app gets from the PATH on Windows: a program that starts the real one, which outlives it. (In Git Bash the PATH has the real one.)
    pub(super) fn wrapper() -> Option<PathBuf> {
        let o = Command::new("git").arg("--exec-path").output().unwrap();
        Path::new(String::from_utf8_lossy(&o.stdout).trim()).ancestors().map(|d| d.join("cmd/git.exe")).find(|p| p.is_file())
    }

    /// A hook that takes longer than the app would wait. Stopped there, the real git went on without its index and committed an empty tree, and a
    /// merge that was called undone was made after all.
    #[test]
    fn a_slow_hook_is_waited_for() {
        PROGRAM.set(wrapper());
        // (Only the calls this is about: a commit that prepares something may take its time on a busy PC.)
        let short = |call: &dyn Fn() -> Result<String, String>| { HOOK_SECS.set(Some(1)); let r = call(); HOOK_SECS.set(None); r };
        let (base, dir) = repo_of("slow-hook", &["a.txt", "b.txt", "c.txt"]);
        for h in ["pre-commit", "pre-merge-commit"] {
            put(&base, &format!(".git/hooks/{h}"), &format!("#!/bin/sh\nsleep 3\necho x >> '{}/.git/hook-ended'\n", dir.replace('\\', "/")));
            #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(base.join(".git/hooks").join(h), std::fs::Permissions::from_mode(0o755)).unwrap(); }
        }
        // (What a git that was given up on does, it has done a moment after its hook ended.)
        let ended = |n: usize| { for _ in 0..600 { if std::fs::read_to_string(base.join(".git/hook-ended")).is_ok_and(|t| t.lines().count() >= n) { return; } std::thread::sleep(std::time::Duration::from_millis(100)); } panic!("the hook never ran") };
        let tree = || g(&dir, &["ls-tree", "-r", "--name-only", "HEAD"]).lines().map(String::from).collect::<Vec<_>>();
        put(&base, "a.txt", "edited\n"); put(&base, "b.txt", "edited\n");
        let r = short(&|| commit_paths(&dir, "part", &v(&["a.txt"]), &v(&["b.txt"])));
        ended(1);
        if r.is_err() { std::thread::sleep(std::time::Duration::from_secs(2)); }
        assert_eq!((r.is_ok(), tree(), st(&dir).files), (true, v(&["a.txt", "b.txt", "c.txt"]), v(&["b.txt"])), "a partial commit: {r:?}");
        put(&base, "new.txt", "x\n");
        let r = short(&|| commit_tracked(&dir, "all", &v(&["new.txt"]), &[]));
        ended(2);
        if r.is_err() { std::thread::sleep(std::time::Duration::from_secs(2)); }
        assert_eq!((r.is_ok(), tree(), st(&dir).files), (true, v(&["a.txt", "b.txt", "c.txt", "new.txt"]), vec![]), "a commit of everything: {r:?}");
        // Both sides moved: in the project's folder, then in a side copy.
        g(&dir, &["branch", "side", "HEAD~1"]); g(&dir, &["branch", "into", "HEAD~1"]);
        for (at, f) in [("side", "s.txt"), ("into", "i.txt")] { g(&dir, &["switch", "-q", at]); put(&base, f, "x\n"); g(&dir, &["add", f]); g(&dir, &["-c", "core.hooksPath=none", "commit", "-qm", at]); }
        g(&dir, &["switch", "-q", "main"]);
        for (n, into) in [(3, "main"), (4, "into")] {
            let r = short(&|| merge_branch(&dir, "side", into, "main", None));
            ended(n);
            if r.is_err() { std::thread::sleep(std::time::Duration::from_secs(2)); }
            assert_eq!((r.is_ok(), log_of(&dir, into), st(&dir).files), (true, 2, vec![]), "a merge into {into}: {r:?}");
        }
        PROGRAM.set(None);
        let _ = std::fs::remove_dir_all(&base);
    }
    /// A `pre-push` that takes longer than the app would wait. Stopped there, the real git went on: a hook that writes something ended at its next word,
    /// before it could refuse, and the push went out.
    #[test]
    fn a_push_waits_for_a_slow_hook() {
        let (base, dir, d) = small_repo("slow-push");
        by_hand(&base, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        by_hand(&dir, &["remote", "add", "origin", "../remote.git"]); by_hand(&dir, &["push", "-qu", "origin", "main"]);
        put(&dir, "a.rs", "two\n"); by_hand(&dir, &["commit", "-qam", "two"]);
        let hook = |code: u32| {
            put(&dir, ".git/hooks/pre-push", &format!("#!/bin/sh\nfor i in 1 2 3; do echo looking; sleep 1; done\nexit {code}\n"));
            #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(dir.join(".git/hooks/pre-push"), std::fs::Permissions::from_mode(0o755)).unwrap(); }
        };
        let short = || { HOOK_SECS.set(Some(1)); let r = through_wrapper(|| push(&d, &Stop::default())); HOOK_SECS.set(None); r };
        // (`origin/main` moves with a push that went out.)
        let out = || g(&d, &["rev-parse", "origin/main"]) == g(&d, &["rev-parse", "main"]);
        hook(1);
        let r = short();
        if r.as_ref().is_err_and(|e| e == TOO_SLOW) { std::thread::sleep(std::time::Duration::from_secs(5)); }
        assert!(!out(), "the hook refused it, and it went out: {r:?}");
        assert!(r.as_ref().is_err_and(|e| e.contains("failed to push")), "{r:?}");
        hook(0);
        assert_eq!((short(), out()), (Ok(()), true));
        let _ = std::fs::remove_dir_all(&base);
    }
    /// A repo with a commit to push to `remote.git` beside it, and a `pre-push` that lets it go after half a minute of `looking`.
    pub(crate) fn slow_push_repo(tag: &str) -> (PathBuf, PathBuf, String) {
        let (base, dir, d) = small_repo(tag);
        by_hand(&base, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        by_hand(&dir, &["remote", "add", "origin", "../remote.git"]); by_hand(&dir, &["push", "-qu", "origin", "main"]);
        put(&dir, "a.rs", "two\n"); by_hand(&dir, &["commit", "-qam", "two"]);
        put(&dir, ".git/hooks/pre-push", "#!/bin/sh\nfor i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do echo x >> .git/looking; echo looking; sleep 1; done\necho x > .git/looked\nexit 0\n");
        (base, dir, d)
    }
    /// Wait until its hook is at work.
    pub(crate) fn in_the_hook(dir: &Path) {
        for _ in 0..1200 { if dir.join(".git/looking").exists() { return; } std::thread::sleep(std::time::Duration::from_millis(50)); }
        panic!("the hook never ran");
    }
    /// The hook was cut off (it wrote a line every second), and nothing went out: a git that lives sends it as soon as its hook is gone.
    pub(crate) fn never_went_out(base: &Path, dir: &Path) {
        let looks = || std::fs::read_to_string(dir.join(".git/looking")).unwrap().lines().count();
        let n = looks();
        std::thread::sleep(std::time::Duration::from_secs(4));
        assert!(looks() == n && !dir.join(".git/looked").exists(), "the hook went on");
        let last = |at: &str| g(&base.to_string_lossy(), &["--git-dir", at, "log", "-1", "--format=%s", "main"]).trim().to_string();
        assert_eq!((last("remote.git"), last(&dir.join(".git").to_string_lossy())), ("start".into(), "two".into()));
    }
    /// The user stops a push while its `pre-push` runs: with the hook alone cut off, git would send it.
    #[test]
    fn a_stopped_push_sends_nothing() {
        let (base, dir, d) = slow_push_repo("stop-push");
        let stop = Stop::default();
        assert!(!stop.ask(), "nothing runs yet");
        let r = std::thread::scope(|s| {
            let t = s.spawn(|| through_wrapper(|| push(&d, &stop)));
            in_the_hook(&dir);
            assert!(stop.ask() && !stop.ask());
            t.join().unwrap()
        });
        assert_eq!(r, Err(STOPPED.to_string()));
        never_went_out(&base, &dir);
        // The next one goes as ever, and can't be stopped any more when it is over.
        std::fs::remove_file(dir.join(".git/hooks/pre-push")).unwrap();
        let stop = Stop::default();
        assert_eq!((through_wrapper(|| push(&d, &stop)), stop.ask()), (Ok(()), false));
        assert_eq!(g(&d, &["rev-parse", "origin/main"]), g(&d, &["rev-parse", "main"]));
        let _ = std::fs::remove_dir_all(&base);
    }
    /// How many parents a branch's last commit has.
    fn log_of(dir: &str, branch: &str) -> usize { g(dir, &["log", "-1", "--format=%P", branch]).split_whitespace().count() }

    /// A ticked file with a staged change that isn't on the disk because the user told git not to look there: it goes as it is staged.
    #[test]
    fn a_ticked_file_that_isnt_checked_out_stays() {
        for flag in ["--skip-worktree", "--assume-unchanged"] {
            let (base, dir) = repo_of(&format!("flag{flag}"), &["a.txt", "b.txt", "c.txt"]);
            put(&base, "c.txt", "newer\n"); g(&dir, &["commit", "-qam", "newer"]);
            g(&dir, &["update-index", flag, "c.txt"]); std::fs::remove_file(base.join("c.txt")).unwrap();
            undo_last(&dir, false).unwrap();
            put(&base, "a.txt", "edited\n"); put(&base, "b.txt", "edited\n");
            assert_eq!(st(&dir).files, ["a.txt", "b.txt", "c.txt"]);
            commit_paths(&dir, "again", &v(&["b.txt", "c.txt"]), &v(&["a.txt"])).unwrap();
            assert_eq!((last(&dir), g(&dir, &["show", "HEAD:c.txt"]), st(&dir).files), (v(&["b.txt", "c.txt"]), "newer\n".to_string(), v(&["a.txt"])), "{flag}");
            // Unticked, it stays staged.
            undo_last(&dir, false).unwrap();
            commit_paths(&dir, "without", &v(&["b.txt"]), &v(&["a.txt", "c.txt"])).unwrap();
            assert_eq!((last(&dir), g(&dir, &["show", ":c.txt"]), g(&dir, &["show", "HEAD:c.txt"]).lines().count()), (v(&["b.txt"]), "newer\n".to_string(), 3), "{flag}");
            let _ = std::fs::remove_dir_all(&base);
        }
    }

    /// A folder in the place of a file (or the reverse), staged and ticked, the old one not: git can't have both, and the ticked one goes.
    #[test]
    fn a_ticked_file_in_an_unticked_ones_place_goes() {
        for (old, new) in [("a", "a/b"), ("a/b", "a")] {
            let (base, dir) = repo_of(&format!("place{}", old.len()), &[old, "z.txt"]);
            g(&dir, &["rm", "-q", old]); put(&base, new, "another\n"); put(&base, "z.txt", "edited\n"); g(&dir, &["add", "-A"]);
            commit_paths(&dir, "place", &v(&[new, "z.txt"]), &v(&[old])).unwrap();
            assert_eq!((g(&dir, &["ls-tree", "-r", "--name-only", "HEAD"]).lines().collect::<Vec<_>>(), st(&dir).files), (vec![new, "z.txt"], vec![]), "{old} -> {new}");
            let _ = std::fs::remove_dir_all(&base);
        }
    }

    /// Git cleans up after a commit now and then, by the index it is told of: in a partial commit that is a copy without what is staged of the others.
    #[test]
    fn a_partial_commit_cleans_nothing_up() {
        let (base, dir) = repo_of("clean-up", &["a.txt", "b.txt"]);
        for (k, val) in [("maintenance.strategy", "gc"), ("gc.auto", "1"), ("gc.autoDetach", "false"), ("maintenance.autoDetach", "false")] { g(&dir, &["config", k, val]); }
        put(&base, "b.txt", "staged long ago\n"); g(&dir, &["add", "b.txt"]); put(&base, "b.txt", "later\n");
        // Two loose objects in the one folder by which git guesses their number.
        for t in ["x163", "x453"] { put(&base, ".git/loose", t); g(&dir, &["hash-object", "-w", "--no-filters", ".git/loose"]); }
        assert_eq!(std::fs::read_dir(base.join(".git/objects/17")).unwrap().count(), 2);
        let id = g(&dir, &["rev-parse", ":b.txt"]); let id = id.trim();
        let f = base.join(".git/objects").join(&id[..2]).join(&id[2..]);
        let mut perm = std::fs::metadata(&f).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)] perm.set_readonly(false);
        std::fs::set_permissions(&f, perm).unwrap();
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(20 * 86400)).unwrap();
        put(&base, "a.txt", "edited\n");
        commit_paths(&dir, "part", &v(&["a.txt"]), &v(&["b.txt"])).unwrap();
        assert_eq!(g(&dir, &["show", ":b.txt"]), "staged long ago\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_repos_config_starts_no_program() {
        let dir = std::env::temp_dir().join(format!("catz-git-trap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_string_lossy().into_owned();
        let plain = |a: &[&str]| { let _ = Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"]).args(a).output().unwrap(); };
        std::fs::write(dir.join("a.rs"), "one\n").unwrap();
        plain(&["init", "-q"]); plain(&["config", "maintenance.auto", "false"]); plain(&["add", "."]); plain(&["commit", "-qm", "start"]);
        std::fs::write(dir.join("a.rs"), "two\n").unwrap();
        let ran = booby_trap(&dir);
        let took = || { let t = std::fs::read_to_string(&ran).unwrap_or_default(); let _ = std::fs::remove_file(&ran); t };
        // The trap works: plain git walks into it.
        plain(&["status"]); assert!(took().contains("fsmonitor"));
        plain(&["show", "HEAD"]); assert!(took().contains("textconv"));

        let repo = locate(&d).unwrap();
        assert_eq!(status(&d, &repo).unwrap().files, ["a.rs"]);
        assert!(file_diff(&d, "a.rs").contains("+two") && show(&d, "HEAD").contains("+one"));
        assert_eq!((log(&d, 5, false).len(), details(&d, &["a.rs".into()])["a.rs"].add, tracked_changes(&d)), (1, 1, Some(1)));
        assert_eq!(took(), "");
        lose_blob(&dir, "a.rs");
        plain(&["show", "HEAD"]); assert!(took().contains("ssh") || took().contains("example.invalid"));
        assert!(show(&d, "HEAD").starts_with("git: "));
        assert_eq!(took(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A repo with one commit in a new folder of the temp folder.
    fn small_repo(tag: &str) -> (PathBuf, PathBuf, String) {
        let base = std::env::temp_dir().join(format!("catz-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("one");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.rs"), "one\n").unwrap();
        by_hand(&dir, &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] { by_hand(&dir, &["config", k, v]); }
        by_hand(&dir, &["add", "."]); by_hand(&dir, &["commit", "-qm", "start"]);
        let d = dir.to_string_lossy().into_owned();
        (base, dir, d)
    }

    #[test]
    fn a_nested_repos_config_starts_no_program() {
        let (base, dir, d) = small_repo("nested");
        let ran = nested_trap(&dir, "got");
        let plain = |a: &[&str]| { let _ = Command::new("git").arg("-C").arg(&dir).args(a).output().unwrap(); };
        for listed in [false, true] {
            if listed { list_nested(&dir, "got"); }
            std::fs::write(dir.join("a.rs"), format!("{listed}\n")).unwrap();
            // The trap works: plain git walks into it.
            took(&ran);
            plain(&["status"]); let t = took(&ran); assert!(t.contains("clean") && t.contains("fsmonitor"), "{t}");
            plain(&["diff", "HEAD"]); assert!(took(&ran).contains("clean"));

            let nothing = |what: &str| assert_eq!(took(&ran), "", "{what}, listed: {listed}");
            let repo = locate(&d).unwrap();
            assert_eq!(status(&d, &repo).unwrap().files, ["a.rs"]); nothing("status");
            assert_eq!(tracked_changes(&d), Some(1)); nothing("tracked_changes");
            assert_eq!(details(&d, &["a.rs".into()])["a.rs"], FileInfo { mark: 'M', add: 1, del: 1, files: 0 }); nothing("details");
            assert!(file_diff(&d, "a.rs").contains(&format!("+{listed}"))); nothing("file_diff");
            assert_eq!(file_diff(&d, "got"), "No changes."); nothing("file_diff of the nested repo");
            commit_paths(&d, "mine", &["a.rs".into()], &[]).unwrap(); nothing("commit_paths");
            assert!(commit_paths(&d, "again", &["a.rs".into()], &[]).is_err()); nothing("a commit of nothing");
            assert!(show(&d, "HEAD").contains(&format!("+{listed}")) && log(&d, 5, false).len() > 2 && !branches(&d).is_empty()); nothing("history");
            let side = format!("side-{listed}");
            new_branch(&d, &side).unwrap(); nothing("new_branch");
            by_hand(&dir, &["commit", "-q", "--allow-empty", "-m", "there"]); assert!(switch(&d, "main", false).unwrap_err().starts_with("got is a git repository")); nothing("switch");
            by_hand(&dir, &["switch", "-q", "main"]); took(&ran);
            by_hand(&dir, &["commit", "-q", "--allow-empty", "-m", "here"]);
            assert!(merge_branch(&d, &side, "main", "main", None).unwrap_err().starts_with("got is a git repository")); nothing("merge");
            assert_eq!(status(&d, &repo).unwrap().closed, ["got"]);
            std::fs::write(dir.join("a.rs"), format!("{listed} again\n")).unwrap(); commit_tracked(&d, "all", &[], &[]).unwrap(); nothing("commit_tracked");
            assert!(commit_tracked(&d, "none", &[], &[]).unwrap_err().contains("got")); nothing("a commit of nothing at all");
        }
        // The branch switched to is the one that asks for all its changes.
        by_hand(&dir, &["switch", "-qc", "asks"]); by_hand(&dir, &["switch", "-q", "main"]);
        by_hand(&dir, &["rm", "-q", "--cached", ".gitmodules"]); std::fs::remove_file(dir.join(".gitmodules")).unwrap(); by_hand(&dir, &["commit", "-qm", "no modules"]);
        took(&ran);
        plain(&["switch", "asks"]); assert!(took(&ran).contains("clean"));
        by_hand(&dir, &["switch", "-q", "main"]); took(&ran);
        assert!(switch(&d, "asks", false).is_err());
        assert_eq!(took(&ran), "");
        // Its commit moved: that is a change of the project. With `diff.submodule` git shows it by a diff in there.
        let sub = dir.join("got");
        by_hand(&sub, &["-c", "filter.trap.clean=cat", "commit", "-qam", "more"]);
        std::fs::write(sub.join("b.rs"), "three\n").unwrap();
        by_hand(&dir, &["config", "diff.submodule", "diff"]);
        took(&ran);
        plain(&["diff", "HEAD"]); assert!(took(&ran).contains("external"));
        assert_eq!(status(&d, &locate(&d).unwrap()).unwrap().files, ["got"]);
        assert!(file_diff(&d, "got").contains("+Subproject commit"));
        assert_eq!(took(&ran), "");
        // But not where the project's `.gitmodules` says so; the others beside it stay quiet too.
        let mut rans = vec![ran.clone(), nested_trap(&dir, "loud")];
        list_nested(&dir, "loud");
        let modules = std::fs::read(dir.join(".gitmodules")).unwrap();
        std::fs::write(dir.join(".gitmodules"), [&modules[..], b"[submodule \"got\"]\n\tpath = got\n\turl = ./x\n\tignore = all\n"].concat()).unwrap();
        by_hand(&dir, &["add", ".gitmodules"]); by_hand(&dir, &["commit", "-qm", "all"]);
        for r in &rans { took(r); }
        plain(&["status"]); assert!(took(&rans[1]).contains("clean"));
        assert_eq!((status(&d, &locate(&d).unwrap()).unwrap().files.len(), tracked_changes(&d)), (0, Some(0)));
        for r in rans.drain(..) { assert_eq!(took(&r), ""); }
        std::fs::write(dir.join(".gitmodules"), modules).unwrap();
        by_hand(&dir, &["commit", "-qam", "moved"]); took(&ran);
        assert!(show(&d, "HEAD").contains("+Subproject commit"));
        assert_eq!(took(&ran), "");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Uncommitted edits in a submodule the user's own git made count as changes, and stand in the way of a switch and a merge.
    #[test]
    fn edits_in_a_real_submodule_count() {
        let (base, dir, d) = small_repo("submodule");
        let lib = add_submodule(&dir, "Lib");
        by_hand(&dir, &["branch", "side"]);
        std::fs::write(dir.join("a.rs"), "ours\n").unwrap(); by_hand(&dir, &["commit", "-qam", "ours"]);
        let files = || status(&d, &locate(&d).unwrap()).unwrap().files;
        assert!(files().is_empty());
        std::fs::write(lib.join("b.rs"), "my unsaved work\n").unwrap();
        assert_eq!((files(), tracked_changes(&d)), (vec!["lib".to_string()], Some(1)));
        let i = &details(&d, &["lib".into()])["lib"];
        assert_eq!((i.mark, file_diff(&d, "lib").contains("-dirty")), ('M', true));
        assert!(switch(&d, "side", false).unwrap_err().contains("aren't committed"));
        // What the project says about its own submodule goes as before, for a moved commit too.
        by_hand(&dir, &["config", "submodule.Lib.ignore", "dirty"]); assert!(files().is_empty());
        by_hand(&lib, &["commit", "-qam", "more"]); assert_eq!(files(), ["lib"]);
        by_hand(&dir, &["config", "submodule.Lib.ignore", "all"]); assert!(files().is_empty());
        // Its folder gone: not listed either, as the project wants it. Git can't read it: that isn't "no changes", and the rest is still listed.
        std::fs::rename(&lib, base.join("aside")).unwrap(); assert!(files().is_empty()); std::fs::rename(base.join("aside"), &lib).unwrap();
        by_hand(&dir, &["config", "--unset", "submodule.Lib.ignore"]);
        let index = dir.join(".git/modules/Lib/index"); let was = std::fs::read(&index).unwrap();
        std::fs::write(&index, &was[..was.len() / 2]).unwrap(); std::fs::write(dir.join("a.rs"), "edited\n").unwrap();
        assert_eq!(files(), ["a.rs", "lib"]);
        std::fs::write(&index, was).unwrap(); by_hand(&dir, &["checkout", "-q", "--", "a.rs"]);
        commit_tracked(&d, "moved", &[], &[]).unwrap(); assert!(files().is_empty());
        std::fs::write(lib.join("built.o"), "x").unwrap();
        let s = status(&d, &locate(&d).unwrap()).unwrap(); assert_eq!((s.files.clone(), s.tracked()), (vec!["lib".to_string()], 0), "only new files in it: no switch is stopped");
        switch(&d, "side", false).unwrap(); assert_eq!(files(), ["lib"], "its folder stays on the newer commit");
        by_hand(&dir, &["submodule", "--quiet", "update"]); switch(&d, "main", false).unwrap(); by_hand(&dir, &["submodule", "--quiet", "update"]);
        merge_branch(&d, "side", "main", "main", None).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A submodule git can't read counts as changed. When git is slow it isn't asked once more for each: none is hidden, and the list still comes.
    #[test]
    fn slow_submodules_arent_asked_one_by_one() {
        let (links, calls) = (["a", "b", "c"].map(String::from), std::cell::Cell::new(0));
        let of = |v: &[String]| { calls.set(calls.get() + 1); if v.iter().any(|p| p == "b") { Err("timed out".to_string()) } else { Ok(format!("ok {}\0", v.join(" "))) } };
        let changed = |p: &str| format!("1 .M S.M. 160000 160000 160000 0 0 {p}\0");
        assert_eq!(at_once_or_each(&links, 600, of), format!("ok a\0{}ok c\0", changed("b"))); assert_eq!(calls.take(), 4);
        assert_eq!(at_once_or_each(&links, 0, of), ["a", "b", "c"].map(changed).concat()); assert_eq!(calls.take(), 1);
        assert_eq!(at_once_or_each(&links[..1], 0, of), "ok a\0", "slow, but it answered");
    }

    /// Somebody's repo in an ignored folder, and another branch with ordinary files there: git would write over the edits in it.
    #[test]
    fn a_nested_repos_edits_arent_overwritten() {
        let (base, dir, d) = small_repo("overwrite");
        by_hand(&dir, &["switch", "-qc", "files"]);
        std::fs::create_dir_all(dir.join("got")).unwrap(); std::fs::write(dir.join("got/b.rs"), "ordinary\n").unwrap();
        by_hand(&dir, &["add", "."]); by_hand(&dir, &["commit", "-qm", "files"]); by_hand(&dir, &["switch", "-q", "main"]);
        nested_trap(&dir, "got");
        std::fs::write(dir.join(".gitignore"), "got/\n").unwrap(); by_hand(&dir, &["add", ".gitignore"]); by_hand(&dir, &["commit", "-qm", "ignored"]);
        for r in [switch(&d, "files", false), merge_branch(&d, "files", "main", "main", None).map(|_| ())] { assert!(r.unwrap_err().starts_with("got is a git repository of its own inside"), "it says which folder"); }
        assert_eq!(closed_are(&["a".into(), "b".into()]), "a, b are git repositories of their own");
        assert_eq!(std::fs::read_to_string(dir.join("got/b.rs")).unwrap(), "two\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `ignore = none` can be asked for in more places than `.gitmodules` on the disk.
    /// A folder in `base` behind a link that counts as one to another PC, though Windows opens it: more links in a row than `away` follows (60), and no
    /// more than Windows does (63). (A real link to another PC takes an administrator, and `mklink /J` refuses one.) Gives the folder's own path, too.
    pub(crate) fn behind_far_link(base: &Path) -> (PathBuf, PathBuf) {
        let l = base.join("links"); let real = l.join("0/a"); std::fs::create_dir_all(&real).unwrap();
        let win = |p: PathBuf| p.to_string_lossy().replace('/', "\\");
        // (One cmd for all: it is slow to start.)
        let make: String = (1..=61).map(|i| { std::fs::create_dir(l.join(i.to_string())).unwrap(); format!("@mklink /J \"{}\" \"{}\" || exit /b 1\r\n", win(l.join(format!("{i}/a"))), win(l.join(format!("{}/a", i - 1)))) }).collect();
        std::fs::write(base.join("make.cmd"), make).unwrap(); assert!(Command::new("cmd").arg("/c").arg(win(base.join("make.cmd"))).output().unwrap().status.success());
        (l.join("61/a"), real)
    }
    /// What the app reads before the user said that they trust a folder, or by itself, isn't read through a link to another PC.
    #[test]
    fn nothing_is_read_through_a_link_to_another_pc() {
        use crate::{backend::files, board};
        let base = tmp_far("links"); let (far, real) = behind_far_link(&base);
        let s = |p: &Path| p.to_string_lossy().into_owned();
        put(&real, "BOARD.md", "# Board: t\n## [ ] 1. a\n"); put(&real, "a.rs", "one"); put(&real, "g/HEAD", "ref: refs/heads/main\n"); put(&real, ".git/HEAD", "ref: refs/heads/main\n");
        put(&real, ".claude/agents/x.md", "---\nname: catz-test-agent\n---\n");
        assert_eq!(std::fs::read_to_string(far.join("a.rs")).unwrap(), "one", "Windows opens it");
        assert!(link_away(&far.join("a.rs"), &base).is_some() && link_away(&real.join("a.rs"), &base).is_none());
        // The branch: the folder itself, and a `.git` file that names a place behind the link.
        let wt = base.join("wt"); let branch = |to: &Path| { put(&wt, ".git", &format!("gitdir: {}\n", s(to).replace('\\', "/"))); (crate::util::git_branch(&s(&wt)), own_dir(&wt).is_some()) };
        assert_eq!((branch(&real.join("g")), branch(&far.join("g"))), ((Some("main".into()), true), (None, false)));
        assert_eq!((crate::util::git_branch(&s(&real)).as_deref(), crate::util::git_branch(&s(&far))), (Some("main"), None));
        // The board and the project's agents.
        let load = |p: &Path| { let mut c = board::Cache::default(); let v = c.load(&[s(p)]); (v.len(), c.unread().len()) };
        assert_eq!((load(&real), load(&far)), ((1, 0), (0, 1)), "there, but not read");
        assert!(board::set_status(&s(&far), 1, board::Status::Done).unwrap_err().contains("another PC") && std::fs::read_to_string(real.join("BOARD.md")).unwrap().contains("[ ] 1."));
        let agent = |p: &Path| board::agents(&s(p)).contains(&"catz-test-agent".to_string()); assert!(agent(&real) && !agent(&far));
        assert!(board::is_there(&real) && !board::is_there(&far));
        // The Code tab: no look, no read, no save.
        let files::Read::Text(t) = files::read(&real.join("a.rs")) else { panic!() };
        assert!(matches!(files::read(&far.join("a.rs")), files::Read::No(e) if e.contains("another PC")));
        assert!(matches!(files::save(&far.join("a.rs"), Some(t.hash), "two", t.enc), files::Saved::Failed(e) if e.contains("another PC")));
        assert_eq!(std::fs::read_to_string(real.join("a.rs")).unwrap(), "one");
        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn no_git_starts_where_a_file_leads_to_another_pc() {
        use crate::{changes, worktree};
        let base = tmp_far("far");
        // Where the files lead: `//./C:/..` is opened as a device, as `//host/share` is as a network path. Git stops at what stands in there.
        let target = base.join("target"); std::fs::create_dir_all(target.join("objects")).unwrap(); std::fs::create_dir_all(target.join("refs")).unwrap();
        for n in ["config", "inc"] { std::fs::write(target.join(n), "[[ not a config\n").unwrap(); }
        std::fs::write(target.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let slash = |p: &Path| p.to_string_lossy().replace('\\', "/");
        let to = format!("//./{}", slash(&target));
        let dir = base.join("p"); let d = slash(&dir);
        put(&dir, "a.rs", "one\n"); put(&dir, ".gitignore", "ign/\n"); put(&dir, "ign/kept/k", "1\n");
        by_hand(&dir, &["init", "-q", "-b", "main"]); by_hand(&dir, &["add", "."]); by_hand(&dir, &["add", "-f", "ign/kept/k"]); by_hand(&dir, &["commit", "-qm", "x"]);
        let repo = locate(&d).unwrap();
        let fine = |what: &str| assert!(status(&d, &repo).is_some() && locate(&d).is_some(), "{what}: {:?}", far(&dir));
        let refused = |file: &str, what: &str| {
            let f = far(&dir).expect_err(what); let why = f.why;
            assert!(slash(Path::new(&f.file)).ends_with(&format!("p/{file}")) && (f.to.is_empty() || slash(Path::new(&f.to)).contains("/target")) && Path::new(&f.repo).join(".git").exists(), "{what}: {f:?}", f = (&f.file, &f.to, &f.repo));
            assert!(why.contains("another PC") && slash(Path::new(&why)).contains(&format!("p/{file} leads")), "{what}: {why}");
            assert!(locate(&d).is_none() && status(&d, &repo).is_none() && links(&dir).is_err(), "{what}");
            assert!(commit_tracked(&d, "m", &[], &[]).is_err() && switch(&d, "main", false).is_err() && fetch(&d, true).is_err(), "{what}");
            assert_eq!(changes::diff(&d, "HEAD", &["a.rs".into()]), why);
            assert_eq!(worktree::create(&dir, 1).unwrap_err(), why); assert_eq!(worktree::merge_as(&dir, 1, "1").unwrap_err(), why); assert_eq!(worktree::clean_copy(&dir, &[]).unwrap_err(), why);
        };
        let nested = |at: &str| { let s = dir.join(at); put(&s, "f", "1\n"); by_hand(&s, &["init", "-q", "-b", "main"]); by_hand(&s, &["add", "."]); by_hand(&s, &["commit", "-qm", "n"]); s };
        let gone = |at: &str| { let s = dir.join(at); if s.join(".git").is_file() { std::fs::remove_file(s.join(".git")).unwrap(); } remove_tree(&s); };
        fine("clean");
        // Unpacked, at any depth, also where git ignores the folder itself; not deeper in there, where git doesn't go, but where it tracks a file.
        for (at, seen) in [("x", true), ("n/m/x", true), ("ign", true), ("ign/deep", true), ("ign/deep/er", false), ("ign/kept/x", true)] {
            put(&dir, &format!("{at}/.git"), &format!("gitdir: {to}\n"));
            if seen { refused(&format!("{at}/.git"), at); } else { fine(at); }
            std::fs::remove_file(dir.join(at).join(".git")).unwrap();
            fine("removed");
        }
        // The rules changed in place: git goes in there now.
        put(&dir, "ign/deep/er/.git", &format!("gitdir: {to}\n")); put(&dir, ".gitignore", "nothing\n");
        refused("ign/deep/er/.git", "no longer ignored");
        std::fs::remove_file(dir.join("ign/deep/er/.git")).unwrap();
        // A whole repo with one file changed, unpacked and then with a link to it in the index. Plain git opens what it names.
        let plain = |args: &[&str]| { let o = Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap(); String::from_utf8_lossy(&o.stderr).into_owned() };
        for (file, text) in [("commondir", format!("{to}\n")), ("config", format!("[include]\n\tpath = \"{}/\\\n{}/inc\"\n", &to[..3], &to[4..])), ("config", format!("[IncludeIf \"gitdir/i:**\"]\n\tpath = {to}/inc\n")), ("config", "[include]\n\tpath = config\n\tpath = config\n\tpath = more\n\tpath = config\n".into()), ("config", format!("[core]\n\trepositoryformatversion = 1\n[extensions]\n\trefStorage = files://{to}\n"))] {
            for link in [false, true] {
                let s = nested("got");
                if link { by_hand(&dir, &["add", "got"]); }
                put(&s, ".git/more", &format!("[include]\n\tpath = {to}/inc\n"));
                let was = std::fs::read_to_string(s.join(".git").join(file)).unwrap_or_default();
                put(&s, &format!(".git/{file}"), &format!("{was}{text}"));
                if link && file == "commondir" { let e = plain(&["status"]); assert!(e.contains("bad config"), "plain git goes there: {e}"); }
                refused(&format!("got/.git/{}", if text.contains("more") { "more" } else { file }), &format!("{text} {link}"));
                gone("got");
                if link { by_hand(&dir, &["update-index", "--force-remove", "got"]); }
                fine("removed");
            }
        }
        // A `.git` that is no repo, in the project's folder: git works on the repo further out.
        std::fs::create_dir_all(dir.join("part/.git")).unwrap(); put(&dir, "y/.git", &format!("gitdir: {to}\n"));
        assert!(far(&dir.join("part")).unwrap_err().why.contains("y\\.git leads"));
        std::fs::remove_file(dir.join("y/.git")).unwrap(); fine("removed");
        // More ignored folders in one place than a pipe holds the names of.
        put(&dir, "many/.gitignore", "*\n"); for i in 0..6000 { std::fs::create_dir(dir.join(format!("many/a_folder_with_a_long_name_{i}"))).unwrap(); }
        fine("many folders");
        // A store of objects on this PC that names one elsewhere. A yes to the repo lets git run, and only that one.
        let s = nested("got"); put(&base, "mid/info/alternates", &format!("{to}/objects\n")); put(&s, ".git/objects/info/alternates", &format!("{}/mid\n", slash(&base)));
        let f = far(&dir).unwrap_err(); assert!(f.file.ends_with("mid\\info\\alternates") && same(Path::new(&f.repo), &s), "{f:?}");
        crate::trust::tests::only(&[&dir, &s]); fine("the user's yes to it");
        put(&dir, "z/.git", &format!("gitdir: {to}\n")); assert!(far(&dir).unwrap_err().repo.ends_with("\\z")); std::fs::remove_file(dir.join("z/.git")).unwrap();
        crate::trust::tests::only(&[&dir]); assert!(far(&dir).is_err()); gone("got"); crate::trust::tests::TRUSTED.set(None);
        // One settings file by two paths includes two others.
        let link = |at: &Path, to: &str| assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(at.to_string_lossy().replace('/', "\\")).arg(to).output().unwrap().status.success());
        let win = |p: &Path| p.to_string_lossy().replace('/', "\\");
        let s = nested("got"); put(&base, "inc/a/c/one", "[include]\n\tpath = ../next\n"); put(&base, "inc/a/next", "[a]\n\tb = 1\n"); put(&base, "inc/b/next", &format!("[include]\n\tpath = {to}/inc\n")); link(&base.join("inc/b/c"), &win(&base.join("inc/a/c")));
        by_hand(&s, &["config", "--add", "include.path", &slash(&base.join("inc/a/c/one"))]); fine("the harmless one");
        put(&s, ".git/config", &format!("{}[include]\n\tpath = {}\n", std::fs::read_to_string(s.join(".git/config")).unwrap(), slash(&base.join("inc/b/c/one"))));
        assert!(far(&dir).unwrap_err().file.ends_with("b\\next")); gone("got");
        // Git reads a line in quotes as C does: `\057` is a `/`. One in quotes without that is read as it is.
        let s = nested("got"); std::fs::create_dir_all(base.join("fine")).unwrap(); let alt = |t: &str| put(&s, ".git/objects/info/alternates", t);
        alt(&format!("\"{}/fine\"\n", slash(&base))); fine("quoted");
        alt(&format!("\"{}/objects\"\n", to.replace('/', "\\057"))); assert!(far(&dir).unwrap_err().file.ends_with("info\\alternates"), "escaped"); gone("got");
        // More links than it follows in all: that counts as leading away. Git goes through a junction in the project, and no yes helps there.
        let l = base.join("l"); std::fs::create_dir_all(l.join("0")).unwrap();
        // (From the far end: Windows opens what a new link leads to, when it is there.)
        for i in 1..=70 { std::fs::create_dir(l.join(format!("{i}"))).unwrap(); }
        link(&dir.join("j"), &win(&l.join("70/a"))); link(&base.join("linked"), &win(&l.join("70/a")));
        for i in (1..=70).rev() { link(&l.join(format!("{i}/a")), &win(&l.join(format!("{}/a", i - 1)))); }
        assert!(away(&dir, &win(&l.join("70/a")), &dir).is_some() && away(&dir, &win(&l.join("20/a")), &dir).is_none());
        let f = far(&dir).unwrap_err(); assert!(f.file.ends_with("p\\j") && f.repo.is_empty() && !f.to.is_empty(), "{f:?}"); put(&dir, ".git/info/exclude", "/j\n"); fine("an ignored junction");
        // A git that gives no answer about it says nothing; nor does one that can't say what is tracked in there, and that is asked again.
        let mute = |what: &str| { PROGRAM.set(Some("no-such-git".into())); let f = far(&dir); PROGRAM.set(None); assert!(f.is_err_and(|f| f.file.is_empty() && f.why == NO_ANSWER), "{what}"); };
        mute("ignored?");
        let o = Command::new("git").arg("-C").arg(&dir).args(["rev-parse", ":a.rs"]).output().unwrap(); let id = String::from_utf8_lossy(&o.stdout).trim().to_string();
        by_hand(&dir, &["update-index", "--add", "--cacheinfo", &format!("100644,{id},j/f")]); mute("tracked?");
        assert!(far(&dir).unwrap_err().file.ends_with("p\\j"), "ignored, but git tracks a file in it"); by_hand(&dir, &["update-index", "--force-remove", "j/f"]); fine("not tracked");
        put(&dir, ".git/info/exclude", "\n"); std::fs::remove_dir(dir.join("j")).unwrap();
        for v in [r"\\?\Volume{0a1b2c3d-0000-0000-0000-100000000000}\", r"\\?\volume{0a1b2c3d-0000-0000-0000-100000000000}\x"] { assert!(away(&dir, v, &dir).is_none(), "a drive mounted in a folder"); }
        for v in [r"\\?\GLOBALROOT\Device\x", r"\\?\UNC\host\s", r"\\.\Volume{0}\x", r"\??\UNC\host\s", "/??/UNC/host/s", r"C:\??\UNC\host\s"] { assert!(away(&dir, v, &dir).is_some(), "{v}"); }
        // Where a path is longer than 260: a link there still says that it is one, and a folder that it isn't.
        let deep = (0..6).fold(PathBuf::from(format!(r"\\?\{}", win(&dir.join("deep")))), |p, _| p.join("d".repeat(50))); std::fs::create_dir_all(&deep).unwrap();
        let (short, moved) = (dir.join("deep/k"), deep.join("k")); link(&short, &win(&base.join("mid"))); std::fs::rename(format!(r"\\?\{}", win(&short)), &moved).unwrap();
        let plain_path = PathBuf::from(&moved.to_string_lossy()[4..]); assert!(plain_path.as_os_str().len() > 300 && is_junction(&plain_path) && !is_junction(plain_path.parent().unwrap()));
        std::fs::remove_dir(&moved).unwrap(); std::fs::remove_dir_all(format!(r"\\?\{}", win(&dir.join("deep")))).unwrap();
        // A store for the branches on this PC, one file of which is a link elsewhere.
        let s = nested("got"); std::fs::create_dir_all(base.join("store")).unwrap();
        by_hand(&s, &["config", "extensions.refStorage", &format!("files://{}/store", slash(&base))]); fine("a store on this PC");
        // (A link to a file needs a privilege here: a junction by that name reads the same.)
        std::fs::rename(base.join("linked"), base.join("store/packed-refs")).unwrap(); let f = far(&dir).unwrap_err(); assert!(f.file.ends_with("store\\packed-refs") && same(Path::new(&f.repo), &s), "{f:?}"); gone("got");
        // `core.worktree`: git works in the other folder, so that is where to look. A repo further up from there isn't the one.
        let (q, other) = (base.join("q"), base.join("up/other")); put(&q, "k", "1\n"); by_hand(&q, &["init", "-q", "-b", "main"]); std::fs::create_dir_all(&other).unwrap(); by_hand(&base.join("up"), &["init", "-q"]);
        put(&other, "f", "1\n"); by_hand(&q, &["config", "core.worktree", &slash(&other)]); by_hand(&q, &["add", "-A"]); by_hand(&q, &["commit", "-qm", "x"]); put(&other, "f", "2\n");
        assert_eq!(st(&slash(&q)).files, ["f"]);
        put(&q, "in/.git", &format!("gitdir: {to}\n")); assert!(far(&q).is_ok(), "git doesn't go there"); put(&other, "in/.git", &format!("gitdir: {to}\n")); assert!(far(&q).unwrap_err().file.ends_with("other\\in\\.git")); std::fs::remove_dir_all(other.join("in")).unwrap();
        put(&other, "lib/f", "1\n"); by_hand(&other.join("lib"), &["init", "-q"]); by_hand(&other.join("lib"), &["add", "."]); by_hand(&other.join("lib"), &["commit", "-qm", "n"]); by_hand(&q, &["add", "-A"]);
        let l2 = links(&q).unwrap(); assert!(same(&l2.root, &other) && l2.closed == ["lib"] && l2.strangers == ["lib"], "{l2:?}");
        // A commit of all changes there, past that repo; the settings in it are read without the one further up, which can't be.
        put(&other, "f", "3\n"); put(&other, "lib/.git/more", "[a]\n\tb = 1\n"); by_hand(&other.join("lib"), &["config", "include.path", "more"]);
        let up = base.join("up/.git/config"); let was = std::fs::read(&up).unwrap(); std::fs::write(&up, "[[ not a config\n").unwrap(); assert!(far(&q).is_ok(), "{:?}", far(&q)); std::fs::write(&up, was).unwrap();
        by_hand(&q, &["commit", "-qm", "lib"]); put(&other, "f", "4\n"); commit_tracked(&slash(&q), "all", &[], &[]).unwrap();
        let o = Command::new("git").arg("-C").arg(&q).args(["show", "HEAD:f"]).output().unwrap(); assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "4"); assert!(!base.join("up/.git/index").exists());
        // And one of the ticked files only: what is staged beside them stays staged.
        put(&other, "f", "5\n"); put(&other, "g", "1\n"); by_hand(&q, &["add", "-A"]); put(&other, "h", "1\n"); put(&other, "f", "6\n");
        commit_paths(&slash(&q), "some", &["f".into(), "h".into()], &["g".into()]).unwrap();
        let o = Command::new("git").arg("-C").arg(&q).args(["show", "--name-only", "--format=%s", "HEAD"]).output().unwrap(); assert_eq!(String::from_utf8_lossy(&o.stdout).split_whitespace().collect::<Vec<_>>(), ["some", "f", "h"]);
        let left = st(&slash(&q)); assert!(left.files == ["g"] && left.added == 1 && !base.join("up/.git/index").exists(), "{left:?}");
        // A hook that works in a folder further in: its git finds the same root.
        put(&q, ".git/hooks/pre-commit", "#!/bin/sh\nmkdir -p web && cd web && echo made > gen && git add gen\n"); put(&other, "f", "7\n");
        commit_paths(&slash(&q), "hook", &["f".into()], &["g".into()]).unwrap(); std::fs::remove_file(q.join(".git/hooks/pre-commit")).unwrap();
        let o = Command::new("git").arg("-C").arg(&q).args(["show", "--name-only", "--format=%s", "HEAD"]).output().unwrap(); assert_eq!(String::from_utf8_lossy(&o.stdout).split_whitespace().collect::<Vec<_>>(), ["hook", "f", "web/gen"]);
        fine("removed");
        // Git gave no answer: that isn't a yes, and no file is named.
        let s = nested("got"); by_hand(&s, &["config", "include.path", "more"]); PROGRAM.set(Some("no-such-git".into())); let f = far(&dir); PROGRAM.set(None); assert!(f.is_err_and(|f| f.file.is_empty() && f.why == NO_ANSWER)); gone("got");
        std::fs::write(dir.join(".git/commondir"), ".\n").unwrap(); PROGRAM.set(Some("no-such-git".into()));
        let f = far(&dir); PROGRAM.set(None); assert!(f.is_err_and(|f| f.file.is_empty() && f.why == NO_ANSWER)); std::fs::remove_file(dir.join(".git/commondir")).unwrap();
        // Settings that stay on this PC are nobody's business.
        let s = nested("own"); put(&s, ".git/more", "[a]\n\tb = 1\n"); by_hand(&s, &["config", "include.path", "more"]); by_hand(&s, &["config", "core.worktree", ".."]);
        fine("an include of its own");
        remove_tree(&base);
    }
    fn tmp_far(tag: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("catz-git-{tag}-{}", std::process::id())); if d.exists() { remove_tree(&d); } std::fs::create_dir_all(&d).unwrap(); crate::trust::plain(&std::fs::canonicalize(d).unwrap()) }
    fn remove_tree(d: &Path) { for _ in 0..50 { let _ = std::fs::remove_dir_all(d); if !d.exists() { return; } std::thread::sleep(std::time::Duration::from_millis(50)); } panic!("can't remove {}", d.display()); }
    #[test]
    fn no_setting_lets_git_into_a_nested_repo() {
        let (base, dir, d) = small_repo("doors");
        let ran = nested_trap(&dir, "got");
        by_hand(&dir, &["branch", "side"]);
        list_nested(&dir, "got");
        by_hand(&dir, &["branch", "-f", "files", "side"]);
        let plain = |a: &[&str]| { let _ = Command::new("git").arg("-C").arg(&dir).args(a).output().unwrap(); };
        for door in ["disk", "index", "config"] {
            if door == "index" { std::fs::remove_file(dir.join(".gitmodules")).unwrap(); }
            if door == "config" {
                std::fs::write(dir.join(".gitmodules"), "[submodule \"got\"]\n\tpath = got\n[submodule \"zz\"]\n\tpath = zz\n\tignore = all\n").unwrap();
                by_hand(&dir, &["commit", "-qm", "all", "--", ".gitmodules"]);
                by_hand(&dir, &["config", "submodule.got.ignore", "none"]);
            }
            took(&ran); plain(&["-c", "diff.ignoreSubmodules=dirty", "status"]); assert!(took(&ran).contains("clean"), "plain git walks into the trap: {door}");
            let _ = status(&d, &locate(&d).unwrap()).unwrap(); assert_eq!(took(&ran), "", "status: {door}");
            let _ = tracked_changes(&d); let _ = details(&d, &["a.rs".into()]); let _ = file_diff(&d, "got"); assert_eq!(took(&ran), "", "reads: {door}");
            assert!(commit_paths(&d, "x", &["a.rs".into()], &[]).is_err()); assert_eq!(took(&ran), "", "commit_paths: {door}");
            if door != "index" { assert!(commit_tracked(&d, "x", &[], &[]).is_err()); assert_eq!(took(&ran), "", "commit_tracked: {door}"); }
            let _ = merge_branch(&d, "side", "main", "main", None); let _ = switch(&d, "side", false); assert_eq!(took(&ran), "", "merge and switch: {door}");
            by_hand(&dir, &["switch", "-qf", "main"]);
        }
        // A project in a folder of the repo, with a `.git` that git passes over; a rename that is only half staged.
        by_hand(&dir, &["config", "submodule.got.ignore", "none"]);
        std::fs::create_dir_all(dir.join("sub/.git")).unwrap(); std::fs::write(dir.join("sub/old.txt"), "some\nlines\nthat stay\n").unwrap();
        by_hand(&dir, &["add", "sub/old.txt"]); by_hand(&dir, &["commit", "-qm", "sub"]);
        std::fs::rename(dir.join("sub/old.txt"), dir.join("sub/new.txt")).unwrap(); by_hand(&dir, &["add", "-N", "sub/new.txt"]);
        let sub = dir.join("sub").to_string_lossy().into_owned();
        took(&ran); commit_tracked(&sub, "renamed", &["sub/new.txt".into()], &[]).unwrap(); assert!(switch(&sub, "side", false).is_err()); assert_eq!(took(&ran), "");
        let o = Command::new("git").arg("-C").arg(&dir).args(["ls-tree", "-r", "--name-only", "HEAD", "sub"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "sub/new.txt");
        by_hand(&dir, &["config", "--unset", "submodule.got.ignore"]);
        // One inside a real submodule: git would go through that one.
        let lib = add_submodule(&dir, "lib");
        let deep = nested_trap(&lib, "deep"); list_nested(&lib, "deep");
        by_hand(&dir, &["add", "lib"]); by_hand(&dir, &["commit", "-qm", "moved"]);
        took(&ran); took(&deep); plain(&["status"]); assert!(took(&deep).contains("clean"));
        took(&ran); let _ = status(&d, &locate(&d).unwrap()).unwrap(); let _ = details(&d, &["lib".into()]); let _ = file_diff(&d, "lib");
        assert_eq!((took(&ran), took(&deep)), (String::new(), String::new()));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Its git dir lies in `.git/modules/`, as a submodule's does, but the user never took it: a `.git` file that names a real submodule's git dir (git
    /// then works in that one's folder, where a repo nobody looked at can be), and a git dir that `absorbgitdirs` moved there. A yes opens each.
    #[test]
    fn a_strangers_repo_doesnt_pass_for_a_submodule() {
        let (base, dir, d) = small_repo("posing");
        let lib = add_submodule(&dir, "lib");
        assert_eq!(links(&dir).unwrap().ours, ["lib"]);
        let deep = nested_trap(&lib, "deep");
        by_hand(&dir, &["add", "lib"]); by_hand(&dir, &["commit", "-qm", "moved"]);
        let look = || { let s = st(&d); (s.closed, s.strangers.into_iter().map(|s| { assert!(same(Path::new(&s.folder), &dir.join(&s.name)) && Path::new(&s.config).is_file(), "{s:?}"); s.name }).collect::<Vec<_>>()) };
        let plain = |a: &[&str]| { let _ = Command::new("git").arg("-C").arg(&dir).args(a).output().unwrap(); };
        put(&dir, "got/.git", "gitdir: ../.git/modules/lib\n"); by_hand(&dir, &["add", "got"]);
        took(&deep); plain(&["status", "--", "got"]); assert!(took(&deep).contains("clean"), "plain git walks into the trap");
        assert_eq!(look(), (v(&["got (its .git belongs to another folder)", "lib (it holds lib/deep)"]), v(&["lib/deep"])));
        assert_eq!(took(&deep), "");
        put(&dir, "got/.git", "gitdir: C:x\n");
        assert_eq!(look(), (v(&["got", "lib (it holds lib/deep)"]), v(&["lib/deep"])));
        std::fs::remove_dir_all(dir.join("got")).unwrap(); by_hand(&dir, &["rm", "-q", "--cached", "got"]);
        // The user's own git moves it, and nothing in the project's config says that it was taken.
        nested_trap(&dir, "theirs");
        for (k, val) in [("path", "theirs"), ("url", "./x")] { by_hand(&dir, &["config", "-f", ".gitmodules", &format!("submodule.theirs.{k}"), val]); }
        by_hand(&dir, &["add", ".gitmodules"]); by_hand(&dir, &["submodule", "--quiet", "absorbgitdirs", "theirs"]);
        let moved = dir.join(".git/modules/theirs");
        for f in ["config", "trap.sh"] { let t = std::fs::read_to_string(moved.join(f)).unwrap(); assert!(t.contains("theirs/.git/")); std::fs::write(moved.join(f), t.replace("theirs/.git/", ".git/modules/theirs/")).unwrap(); }
        let ran = moved.join("ran");
        plain(&["status"]); assert!(took(&ran).contains("clean"), "plain git walks into the trap");
        took(&deep);
        assert_eq!(look(), (v(&["lib (it holds lib/deep)", "theirs"]), v(&["lib/deep", "theirs"])));
        assert_eq!((took(&ran), took(&deep)), (String::new(), String::new()));
        assert!(!st(&d).files.contains(&"theirs".to_string()));
        assert!(same(Path::new(&st(&d).strangers[1].config), &moved.join("config")), "the file to look at first");
        // After the clicks. A yes to one says nothing about the other.
        crate::trust::tests::only(&[&dir, &dir.join("theirs")]);
        assert_eq!(look(), (v(&["lib (it holds lib/deep)"]), v(&["lib/deep"])));
        assert!(st(&d).files.contains(&"theirs".to_string()), "its edits count now");
        assert_eq!(took(&deep), "");
        crate::trust::tests::only(&[&dir, &dir.join("theirs"), &lib.join("deep")]);
        assert_eq!((look(), links(&dir).unwrap().ours), ((vec![], vec![]), v(&["lib", "theirs"])));
        // A yes to a folder whose `.git` leads elsewhere opens nothing, and no other click is offered.
        crate::trust::tests::only(&[&dir]);
        put(&dir, "got/.git", "gitdir: ../.git/modules/lib\n"); by_hand(&dir, &["add", "got"]);
        crate::trust::tests::only(&[&dir, &dir.join("got")]);
        assert_eq!(look().0[0], "got (its .git belongs to another folder)");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A staged move of a submodule with `ignore = all` is in the list, so its diff is shown; one that only holds a new file has none, as git has it.
    #[test]
    fn diffs_of_submodules_agree_with_the_list() {
        let (base, dir, d) = small_repo("hidden-move");
        let (lib, _) = (add_submodule(&dir, "lib"), add_submodule(&dir, "two"));
        put(&dir, "two/new.txt", "x\n");
        by_hand(&dir, &["config", "submodule.lib.ignore", "all"]);
        put(&lib, "b.rs", "two\n"); by_hand(&lib, &["commit", "-qam", "moved"]); by_hand(&dir, &["add", "-f", "lib"]);
        let s = st(&d); assert_eq!((s.files.clone(), s.untracked), (v(&["lib", "two"]), 1));
        for (k, val) in [("submodule.lib.ignore", "all"), ("diff.ignoreSubmodules", "all")] {
        let _ = Command::new("git").arg("-C").arg(&dir).args(["config", "--unset", "submodule.lib.ignore"]).output(); by_hand(&dir, &["config", k, val]);
        let i = details(&d, &s.files); assert_eq!((i["lib"].mark, i["two"].mark), ('M', '?'));
        assert!(file_diff(&d, "lib").contains("+Subproject commit") && !file_diff(&d, "two").contains("-dirty"));
        let t = crate::changes::diff(&d, "HEAD", &v(&["lib", "two"])); assert!(t.matches("+Subproject commit").count() == 1 && !t.contains("-dirty"), "{k}: {t}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Git took it without a word in the config (`submodule.active` covers it): asked for, not taken for the user's own.
    #[test]
    fn a_submodule_git_didnt_write_down_is_asked_for() {
        let (base, dir, d) = small_repo("unwritten");
        add_submodule(&dir, "lib"); add_submodule(&dir, "two");
        by_hand(&dir, &["config", "submodule.active", "."]); by_hand(&dir, &["config", "--unset", "submodule.two.url"]);
        let l = links(&dir).unwrap();
        assert_eq!((l.ours, l.closed, l.strangers), (v(&["lib"]), v(&["two"]), v(&["two"])));
        crate::trust::tests::only(&[&dir, &dir.join("two")]);
        assert_eq!(links(&dir).unwrap().ours, ["lib", "two"]);
        // Git gives no answer in one: closed, and listed as changed. A merge or a switch mustn't pass over edits in there.
        by_hand(&dir, &["config", "-f", ".git/modules/lib/config", "core.repositoryFormatVersion", "99"]);
        let s = st(&d);
        assert_eq!((s.closed, s.strangers, s.files), (v(&["lib (git can't read it)"]), vec![], v(&["lib"])));
        assert_eq!(tracked_changes(&d), Some(1));
        // No commit takes that entry away, so nothing asks for one: what stands in the way is said instead.
        by_hand(&dir, &["branch", "other"]);
        let e = switch(&d, "other", false).unwrap_err(); assert!(e.contains("lib (git can't read it)") && e.contains("by hand"), "{e}");
        let e = crate::worktree::merge_as(&dir, 1, "1").unwrap_err(); assert!(e.contains("doesn't exist"), "{e}");
        by_hand(&dir, &["branch", "board/1"]);
        let e = crate::worktree::merge_as(&dir, 1, "1").unwrap_err(); assert!(e.contains("the main tree") && e.contains("git can't read lib") && e.contains("by hand"), "{e}");
        // Edits a commit does take come first.
        std::fs::write(dir.join("a.rs"), "edited\n").unwrap();
        let e = crate::worktree::merge_as(&dir, 1, "1").unwrap_err(); assert!(e.contains("the main tree has uncommitted changes (a.rs, lib)"), "{e}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The project's own config gives no answer, so nobody can tell whose the submodules are: closed, listed as changed, and no yes is offered.
    #[test]
    fn a_config_that_gives_no_answer_closes_the_submodules() {
        let (base, dir, d) = small_repo("mute");
        add_submodule(&dir, "lib"); add_submodule(&dir, "two");
        MUTE.set(Some(r"^submodule\..*\.url$"));
        assert!(submodules(&Links { root: dir.clone(), ..Default::default() }).is_err());
        let s = st(&d);
        assert_eq!((s.closed, s.strangers, s.files), (v(&["lib (git can't read it)", "two (git can't read it)"]), vec![], v(&["lib", "two"])));
        MUTE.set(None);
        let s = st(&d); assert_eq!((s.closed, s.files), (vec![], vec![]));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `ignore = all` holds for a submodule git can't read too, and one with a staged commit is in the list once.
    #[test]
    fn an_ignored_submodule_git_cant_read_isnt_listed_twice() {
        let (base, dir, d) = small_repo("ignored");
        let lib = add_submodule(&dir, "lib");
        by_hand(&dir, &["config", "submodule.lib.ignore", "all"]);
        let unread = |on: bool| by_hand(&dir, &["config", "-f", ".git/modules/lib/config", "core.repositoryFormatVersion", if on { "99" } else { "0" }]);
        unread(true);
        let s = st(&d); assert_eq!((s.closed, s.files), (v(&["lib (git can't read it)"]), vec![]));
        unread(false);
        by_hand(&lib, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "more"]); by_hand(&dir, &["add", "-f", "lib"]);
        unread(true);
        assert_eq!(st(&d).files, ["lib"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Each poll of a project looks its submodules up once (that starts several gits).
    #[test]
    fn a_status_looks_the_submodules_up_once() {
        let (base, dir, d) = small_repo("once");
        add_submodule(&dir, "lib");
        let repo = locate(&d).unwrap();
        LOOKS.set(0); status(&d, &repo).unwrap();
        assert_eq!(LOOKS.get(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// With a sparse index a whole folder is one entry, and a link that a switch brought is not in the file by its mode.
    #[test]
    fn a_link_in_a_collapsed_folder_is_found() {
        let (base, dir, d) = small_repo("sparse");
        put(&dir, "keep/k", "k\n"); put(&dir, "away/a", "a\n"); by_hand(&dir, &["add", "."]); by_hand(&dir, &["commit", "-qm", "folders"]);
        by_hand(&dir, &["switch", "-qc", "linked"]);
        nested_trap(&dir, "away/got");
        std::fs::rename(dir.join("away/got"), base.join("aside")).unwrap();
        by_hand(&dir, &["switch", "-qf", "main"]);
        by_hand(&dir, &["sparse-checkout", "set", "--cone", "--sparse-index", "keep"]);
        by_hand(&dir, &["switch", "-q", "linked"]);
        std::fs::create_dir_all(dir.join("away")).unwrap(); std::fs::rename(base.join("aside"), dir.join("away/got")).unwrap();
        let index = std::fs::read(dir.join(".git/index")).unwrap();
        assert!(index.windows(5).any(|w| w == b"sdir\0") && !index.windows(4).any(|w| w == [0, 0, 0xE0, 0]), "the case this is about");
        assert_eq!(links(&dir).unwrap().closed, ["away/got"]);
        assert!(switch(&d, "main", false).unwrap_err().starts_with("away/got is a git repository"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Two ways to have the nested repos overlooked that work with the user's own `.git` around them (board step 34, traps 1 and 2).
    #[test]
    fn a_git_folder_git_passes_over_and_an_empty_cherry_pick() {
        let (base, dir, d) = small_repo("overlooked");
        let ran = nested_trap(&dir, "got"); list_nested(&dir, "got");
        put(&dir, "sub/s.txt", "s\n"); by_hand(&dir, &["add", "sub"]); by_hand(&dir, &["commit", "-qm", "sub"]);
        put(&dir, "sub/.git/HEAD", "ref: refs/heads/main\n"); put(&dir, "sub/.git/commondir", "nowhere\n");
        let sub = dir.join("sub").to_string_lossy().into_owned();
        assert_eq!(links(&dir.join("sub")).unwrap().closed, ["got"]);
        put(&dir, "sub/s.txt", "more\n"); took(&ran);
        commit_tracked(&sub, "s", &[], &[]).unwrap(); assert_eq!(took(&ran), "", "a commit from the folder with that .git");
        // Picked, and already there: it ends as a commit of nothing.
        by_hand(&dir, &["switch", "-qc", "side"]); put(&dir, "a.rs", "picked\n"); by_hand(&dir, &["commit", "-qm", "side", "--", "a.rs"]);
        by_hand(&dir, &["switch", "-q", "main"]); put(&dir, "a.rs", "picked\n"); by_hand(&dir, &["commit", "-qm", "the same", "--", "a.rs"]);
        let plain = |a: &[&str]| { let _ = Command::new("git").arg("-C").arg(&dir).args(a).output().unwrap(); };
        plain(&["cherry-pick", "side"]);
        assert!(dir.join(".git/CHERRY_PICK_HEAD").exists());
        took(&ran); plain(&["commit", "-m", "x"]); assert!(took(&ran).contains("clean"), "plain git walks into the trap");
        assert!(commit_tracked(&d, "x", &[], &[]).unwrap_err().starts_with("Nothing to commit")); assert_eq!(took(&ran), "");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Somebody moved the link on the remote: git would fetch the new commit from inside the nested repo, by itself.
    #[test]
    fn a_fetch_stays_out_of_a_nested_repo() {
        let (base, dir, d) = small_repo("nested-fetch");
        let ran = nested_trap(&dir, "got");
        list_nested(&dir, "got");
        by_hand(&base, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        by_hand(&dir, &["remote", "add", "origin", "../remote.git"]); by_hand(&dir, &["push", "-qu", "origin", "main"]);
        by_hand(&base, &["clone", "-q", "remote.git", "two"]);
        let two = base.join("two");
        by_hand(&two, &["update-index", "--cacheinfo", "160000,1234567890123456789012345678901234567890,got"]);
        by_hand(&two, &["commit", "-qm", "moved"]); by_hand(&two, &["push", "-q"]);
        took(&ran);
        let _ = Command::new("git").arg("-C").arg(&dir).args(["fetch", "-q"]).output().unwrap();
        assert!(took(&ran).contains("ssh"), "plain git walks into the trap");
        by_hand(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let r = fetch(&d, true);
        assert_eq!(took(&ran), "");
        r.unwrap();
        assert_eq!(status(&d, &locate(&d).unwrap()).unwrap().behind, 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_branch_counts_and_paths() {
        let out = "# branch.oid abc\0# branch.head feat/x\0# branch.upstream origin/feat/x\0# branch.ab +2 -3\01 .M N... 100644 100644 100644 a b src/Main.rs\02 R. N... 100644 100644 100644 a b R100 new name.rs\0old name.rs\0u UU N... 100644 100644 100644 100644 a b c both.rs\0? notes/\0";
        let s = parse(out);
        assert_eq!((s.branch.as_str(), s.upstream, s.ahead, s.behind, s.conflicts), ("feat/x", true, 2, 3, 1));
        assert_eq!(s.files, ["src/main.rs", "new name.rs", "both.rs", "notes/"]);
        assert!(s.diverged() && !s.clean());
    }

    #[test]
    fn parses_log_records() {
        let out = "\0aaa\0a1\0p1\x001700000000\0Ann\0fix: one\0body line\n\n\n\0--output=x\0c3\0p1\x001700000000\0Ann\0no id\0\n\0bbb\0b2\0p1 p2\x001700000100\0Bob\0Merge x\0\n";
        let v = parse_log(out);
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].sha.as_str(), v[0].short.as_str(), v[0].parents, v[0].author.as_str(), v[0].at, v[0].subject.as_str(), v[0].body.as_str()), ("aaa", "a1", 1, "Ann", 1_700_000_000_000, "fix: one", "body line"));
        assert_eq!((v[1].parents, v[1].body.as_str()), (2, ""));
    }

    /// A commit message can hold any byte but NUL. One that writes a whole record of the log, with an option as its id, once had `show` write a file.
    #[test]
    fn a_message_gives_git_no_option() {
        let (base, dir) = repo_of("forged-log", &["a.txt"]);
        put(&base, "a.txt", "2\n");
        g(&dir, &["commit", "-qam", "Fix it\n\nwhy\x1e--output=made.bat\x1fabc1234\x1fp\x1fAnn\x1f1700000000\x1fFix typo\x1fb"]);
        let l = log(&dir, 10, false);
        for c in &l { show(&dir, &c.sha); }
        assert!(!base.join("made.bat").exists(), "{l:?}");
        assert_eq!((l.len(), l[0].subject.as_str(), l[0].author.as_str(), l[0].parents), (2, "Fix it", "T", 1));
        assert!(l[0].body.starts_with("why") && l[0].body.ends_with("Fix typo\x1fb") && show(&dir, &l[0].sha).contains("+2"), "{l:?}");
        // The second lock: an option isn't taken for one, wherever it came from.
        assert!(show(&dir, "--output=made.bat").starts_with("git: ") && !base.join("made.bat").exists());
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

    /// Every change, new files too.
    fn commit_all(dir: &str, msg: &str) -> Result<String, String> { let mut a = git(dir, false); a.args(["add", "-A"]); run(a, 60)?; let new = status(dir, &locate(dir).unwrap()).unwrap().files; commit_tracked(dir, msg, &new, &[]) }

    #[test]
    fn new_files_are_last_and_stay_out_unless_picked() {
        let base = std::env::temp_dir().join(format!("catz-git-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("pics")).unwrap();
        let dir = base.to_string_lossy().into_owned();
        let g = |args: &[&str]| { let mut c = git(&dir, true); c.args(args); run(c, 60).unwrap() };
        let put = |f: &str, t: &str| std::fs::write(base.join(f), t).unwrap();
        g(&["init", "-q"]); g(&["config", "user.email", "t@example.com"]); g(&["config", "user.name", "T"]); g(&["config", "commit.gpgsign", "false"]);
        for f in ["m.txt", "old.txt", "z.txt"] { put(f, &format!("{f}\nsome lines\nthat stay\n")); }
        commit_all(&dir, "first").unwrap();
        g(&["mv", "old.txt", "renamed.txt"]);
        put("z.txt", "changed\n"); put("a.txt", "new\n"); put("Picked.txt", "new\n"); put("pics/1.png", "x"); put("Übersicht.md", "new\n");
        let st = status(&dir, &locate(&dir).unwrap()).unwrap();
        let new: Vec<&str> = st.files.iter().enumerate().filter(|(i, _)| st.is_new(*i)).map(|(_, f)| f.as_str()).collect();
        assert_eq!((new, st.files.len()), (vec!["picked.txt", "a.txt", "pics/", "übersicht.md"], 6));
        let (new, out): (Vec<String>, Vec<String>) = (vec!["picked.txt".into(), "übersicht.md".into(), "gone.txt".into()], vec!["a.txt".into(), "pics/".into()]);
        g(&["add", "pics/1.png"]);
        assert!(commit_tracked(&dir, "x", &new, &out).unwrap_err().starts_with("pics/1.png isn't ticked"), "staged since the list was read");
        g(&["reset", "-q", "--", "pics/1.png"]);
        commit_tracked(&dir, "second", &new, &out).unwrap();
        assert_eq!(g(&["ls-tree", "-r", "-z", "--name-only", "HEAD"]).split_terminator('\0').collect::<Vec<_>>(), ["Picked.txt", "m.txt", "renamed.txt", "z.txt", "Übersicht.md"], "the rename is whole, a.txt and pics/ stay out");
        assert_eq!(status(&dir, &locate(&dir).unwrap()).unwrap().files, ["a.txt", "pics/"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Committing a ticked subset: only the ticked paths go (modified, untracked, deleted, mixed case, in a sub-folder project); the rest stays as it was.
    #[test]
    fn commit_only_the_ticked_files() {
        let base = std::env::temp_dir().join(format!("catz-git-subset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/App/Src")).unwrap();
        let repo_dir = base.join("repo").to_string_lossy().into_owned();
        let app = base.join("repo/App").to_string_lossy().into_owned();
        let g = |args: &[&str]| { let mut c = git(&repo_dir, true); c.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args); run(c, 60).unwrap_or_else(|e| panic!("git {args:?}: {e}")) };
        if run({ let mut c = git(&repo_dir, true); c.arg("--version"); c }, 10).is_err() { return; } // no git on this machine
        g(&["init", "-b", "main"]);
        let w = |p: &str, t: &str| std::fs::write(base.join("repo").join(p), t).unwrap();
        for f in ["App/Src/Keep.rs", "App/Src/Edit.rs", "App/Src/Other.rs", "App/gone.txt", "staged.txt"] { w(f, "one\n"); }
        g(&["add", "-A"]); g(&["commit", "-m", "base"]);
        // changes: edit two, delete one, add an untracked file and folder; someone else staged staged.txt
        w("App/Src/Edit.rs", "two\nthree\n"); w("App/Src/Other.rs", "other\n"); w("staged.txt", "staged\n"); g(&["add", "staged.txt"]);
        std::fs::remove_file(base.join("repo/App/gone.txt")).unwrap();
        w("App/New.rs", "new\n"); std::fs::create_dir_all(base.join("repo/App/Docs")).unwrap(); w("App/Docs/a.md", "a\n");
        let repo = locate(&app).unwrap();
        assert_eq!(repo.prefix, "app/");
        let s = status(&app, &repo).unwrap();
        for f in ["app/src/edit.rs", "app/src/other.rs", "app/gone.txt", "app/new.rs", "app/docs/", "staged.txt"] { assert!(s.files.iter().any(|x| x == f), "{f} in {:?}", s.files); }
        // details: marks and counts, keyed by the status path
        let d = details(&app, &s.files);
        assert_eq!((d["app/src/edit.rs"].mark, d["app/src/edit.rs"].add, d["app/src/edit.rs"].del), ('M', 2, 1));
        assert_eq!(d["app/gone.txt"].mark, 'D');
        assert_eq!(d["app/new.rs"].mark, '?');
        // diffs: tracked, untracked file, untracked folder
        assert!(file_diff(&app, "app/src/edit.rs").contains("+three"));
        assert!(file_diff(&app, "app/new.rs").contains("+new"));
        assert!(file_diff(&app, "app/docs/").contains("a.md"));
        // commit: the edited file (lower case path for a mixed-case file), the deletion and the untracked file
        let picked: Vec<String> = ["app/src/edit.rs", "app/gone.txt", "app/new.rs"].iter().map(|s| s.to_string()).collect();
        assert!(commit_paths(&app, "subset", &picked, &[]).unwrap().ends_with("subset"));
        let s = status(&app, &repo).unwrap();
        let mut left = s.files.clone(); left.sort();
        assert_eq!(left, ["app/docs/", "app/src/other.rs", "staged.txt"], "{left:?}");
        let shown = g(&["show", "--name-only", "--format=", "HEAD"]);
        let mut in_commit: Vec<&str> = shown.lines().collect(); in_commit.sort();
        assert_eq!(in_commit, ["App/New.rs", "App/Src/Edit.rs", "App/gone.txt"]);
        assert!(g(&["diff", "--cached", "--name-only"]).contains("staged.txt"), "someone else's staged file stays staged");
        assert!(commit_paths(&app, "x", &[], &[]).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A new repo in the temp folder with one commit of `files`; git in it, a file writer, and its status.
    fn repo_of(tag: &str, files: &[&str]) -> (PathBuf, String) {
        let base = std::env::temp_dir().join(format!("catz-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let dir = base.to_string_lossy().into_owned();
        for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.com"], &["config", "user.name", "T"], &["config", "commit.gpgsign", "false"]] { g(&dir, a); }
        for f in files { put(&base, f, &format!("{f}\nsome lines\nthat stay\n")); }
        g(&dir, &["add", "-A"]); g(&dir, &["commit", "-q", "-m", "first"]);
        (base, dir)
    }
    fn g(dir: &str, args: &[&str]) -> String { let mut c = git(dir, true); c.args(args); run(c, 60).unwrap_or_else(|e| panic!("git {args:?}: {e}")) }
    fn put(base: &Path, f: &str, t: &str) { let p = base.join(f); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap(); }
    fn st(dir: &str) -> Status { status(dir, &locate(dir).unwrap()).unwrap() }
    fn repo_has(dir: &str, f: &str) -> bool { locate(dir).unwrap().has(f) }
    /// The files of the last commit, sorted.
    fn last(dir: &str) -> Vec<String> { let mut v: Vec<String> = g(dir, &["show", "-z", "--no-renames", "--name-only", "--format=", "HEAD"]).split('\0').filter(|f| !f.is_empty()).map(String::from).collect(); v.sort(); v }
    fn v(x: &[&str]) -> Vec<String> { x.iter().map(|s| s.to_string()).collect() }

    /// A chat wrote two files in a new folder that holds others: those two can be ticked alone, and the folder without them.
    #[test]
    fn a_chats_files_in_a_new_folder_stand_alone() {
        let (base, dir) = repo_of("folder", &["App/m.txt", "z.txt"]);
        for i in 0..90 { put(&base, &format!("App/Shots/{i}.png"), "x"); }
        put(&base, "App/Shots/Übersicht.png", "x"); put(&base, "App/Shots/deep/Mine.png", "x"); put(&base, "App/one/only.txt", "x"); put(&base, "App/z.txt", "x");
        let app = format!("{dir}/App");
        let mut s = st(&app);
        assert_eq!((s.files.clone(), s.untracked), (v(&["app/shots/", "app/one/", "app/z.txt"]), 3));
        let whole = s.clone();
        split_folders(&app, &mut s, &v(&["m.txt", "Shots/gone.png", "z.txt"]));
        assert_eq!(s, whole, "nothing of a chat in there");
        split_folders(&app, &mut s, &v(&["shots/deep/mine.png", "shots/Übersicht.png", "one/only.txt"]));
        assert_eq!((s.files.clone(), s.untracked), (v(&["app/shots/deep/mine.png", "app/shots/übersicht.png", "app/shots/", "app/one/only.txt", "app/z.txt"]), 5), "a folder with nothing else in it is gone");
        let d = details(&app, &s.files);
        assert_eq!((d["app/shots/"].files, d["app/shots/"].mark, d["app/one/only.txt"].files), (90, '?', 0));
        let t = diff_in_list(&app, "app/shots/", &s.files);
        assert!(t.starts_with("new folder, 90 files:\n+ Shots/0.png\n") && !t.contains("Mine.png") && !t.contains("bersicht"), "the diff holds what the count says: {t}");
        assert!(file_diff(&app, "app/shots/").contains("92 files") && diff_in_list(&app, "app/shots/deep/mine.png", &s.files).contains("Mine.png"));
        assert!(!draft_material(&app, &v(&["app/shots/"]), &s.files, 90_000).0.contains("Mine.png"), "not ticked, not in the draft");
        commit_tracked(&app, "chat's", &v(&["app/shots/deep/mine.png"]), &v(&["app/shots/übersicht.png", "app/shots/", "app/one/only.txt", "app/z.txt"])).unwrap();
        assert_eq!(last(&dir), ["App/Shots/deep/Mine.png"]);
        // The folder ticked, its file with an entry of its own not: both ways to commit leave that one out.
        put(&base, "z.txt", "edited\n");
        commit_paths(&app, "folder", &v(&["app/shots/"]), &v(&["app/shots/übersicht.png", "app/one/only.txt", "app/z.txt", "z.txt"])).unwrap();
        assert_eq!(last(&dir).len(), 90);
        put(&base, "App/new/a.txt", "x"); put(&base, "App/new/b.txt", "x");
        commit_tracked(&app, "folder", &v(&["app/new/"]), &v(&["app/new/b.txt", "app/shots/übersicht.png", "app/one/", "app/z.txt"])).unwrap();
        assert_eq!(last(&dir), ["App/new/a.txt", "z.txt"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `git add` on a new file doesn't make it one git knows: it counts as new, and stays staged when it isn't picked.
    #[test]
    fn a_staged_new_file_is_still_new() {
        let (base, dir) = repo_of("staged", &["m.txt", "old.txt", "bin.txt"]);
        put(&base, "m.txt", "edited\n"); put(&base, "Staged.txt", "1\n"); put(&base, "intent.txt", "2\n"); put(&base, "free.txt", "3\n");
        g(&dir, &["add", "Staged.txt"]); g(&dir, &["add", "-N", "intent.txt"]); g(&dir, &["mv", "old.txt", "renamed.txt"]); g(&dir, &["rm", "-q", "bin.txt"]);
        put(&base, "Staged.txt", "1\nmore\n");
        let s = st(&dir);
        assert_eq!((s.files.clone(), s.added, s.untracked), (v(&["bin.txt", "m.txt", "renamed.txt", "staged.txt", "intent.txt", "free.txt"]).to_vec(), 2, 1).clone(), "new ones last");
        assert_eq!((s.known(), s.tracked(), s.is_new(2), s.is_new(3), s.is_new(5)), (3, 5, false, true, true));
        assert!(commit_tracked(&dir, "x", &[], &v(&["free.txt"])).unwrap_err().contains("isn't ticked but was staged"), "staged since the list was read");
        // What the pane asks for with nothing new ticked: the edit, the whole rename, the deletion that is staged already.
        commit_paths(&dir, "known", &s.files[..3], &s.files[3..]).unwrap();
        assert_eq!(last(&dir), ["bin.txt", "m.txt", "old.txt", "renamed.txt"]);
        let s = st(&dir);
        assert_eq!((s.files.clone(), s.added), (v(&["staged.txt", "intent.txt", "free.txt"]), 2), "still staged, not committed");
        commit_paths(&dir, "one", &v(&["staged.txt"]), &v(&["intent.txt", "free.txt"])).unwrap();
        assert_eq!((last(&dir), g(&dir, &["show", "HEAD:Staged.txt"])), (v(&["Staged.txt"]), "1\nmore\n".to_string()), "as it is on disk");
        commit_tracked(&dir, "rest", &v(&["intent.txt"]), &v(&["free.txt"])).unwrap();
        assert_eq!((last(&dir), g(&dir, &["show", "HEAD:intent.txt"])), (v(&["intent.txt"]), "2\n".to_string()));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// While a merge is being finished the staged new files are the merge's: they count as known and go along, also in a side checkout.
    #[test]
    fn a_merges_new_files_arent_new() {
        let (base, dir) = repo_of("merging", &["a.txt"]);
        g(&dir, &["switch", "-q", "-c", "feat"]); put(&base, "theirs.txt", "t\n"); put(&base, "a.txt", "feat\n"); g(&dir, &["add", "-A"]); g(&dir, &["commit", "-q", "-m", "feat"]);
        g(&dir, &["switch", "-q", "main"]); put(&base, "a.txt", "main\n"); g(&dir, &["commit", "-q", "-am", "main"]);
        g(&dir, &["branch", "side"]); g(&dir, &["worktree", "add", "-q", "wt", "side"]);
        for d in [dir.clone(), format!("{dir}/wt")] {
            let mut m = git(&d, true); m.args(["merge", "feat"]);
            assert!(run(m, 60).is_err(), "a conflict");
            put(Path::new(&d), "a.txt", "both\n"); put(Path::new(&d), "loose.txt", "x\n"); g(&d, &["add", "a.txt"]);
            let s = st(&d);
            assert_eq!((s.added, s.is_new(s.files.iter().position(|f| f == "theirs.txt").unwrap())), (0, false), "{s:?}");
            let out = s.files[s.known()..].to_vec();
            assert!(out.contains(&"loose.txt".to_string()));
            commit_tracked(&d, "merged", &[], &out).unwrap();
            assert_eq!(g(&d, &["ls-tree", "-r", "--name-only", "HEAD"]).lines().collect::<Vec<_>>(), ["a.txt", "theirs.txt"]);
            assert_eq!(log(&d, 1, false)[0].parents, 2);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The new files a `merge --squash` staged start ticked and go along; the `SQUASH_MSG` it can leave behind says nothing about others.
    #[test]
    fn a_squashs_new_files_arent_new() {
        let (base, dir) = repo_of("squash", &["a.txt", "z.txt"]);
        g(&dir, &["switch", "-q", "-c", "feat"]); put(&base, "Theirs.txt", "t\n"); put(&base, "sub/more.txt", "m\n"); put(&base, "edited.txt", "e\n"); g(&dir, &["add", "-A"]); g(&dir, &["commit", "-q", "-m", "one"]);
        put(&base, "a.txt", "feat\n"); put(&base, "sub/more.txt", "m2\n"); g(&dir, &["commit", "-q", "-am", "commit two"]);
        g(&dir, &["switch", "-q", "main"]); put(&base, "z.txt", "main\n"); g(&dir, &["commit", "-q", "-am", "main"]);
        g(&dir, &["merge", "-q", "--squash", "feat"]);
        put(&base, "mine.txt", "x\n"); put(&base, "intent.txt", "x\n"); put(&base, "loose.txt", "x\n"); put(&base, "edited.txt", "mine\n");
        g(&dir, &["add", "mine.txt", "edited.txt"]); g(&dir, &["add", "-N", "intent.txt"]);
        let s = st(&dir);
        let on = (0..s.files.len()).take_while(|&i| !s.is_new(i)).count();
        let mut known = s.files[..on].to_vec(); known.sort();
        assert_eq!((known, s.known(), s.added, s.untracked), (v(&["a.txt", "sub/more.txt", "theirs.txt"]), 1, 5, 1), "{s:?}");
        commit_paths(&dir, "squashed", &s.files[..on], &s.files[on..]).unwrap();
        assert_eq!(last(&dir), ["Theirs.txt", "a.txt", "sub/more.txt"]);
        // All of git's own ticked, nothing new: the other way to commit takes them too.
        g(&dir, &["reset", "-q", "--hard", "HEAD~1"]); std::fs::remove_file(base.join("loose.txt")).unwrap(); g(&dir, &["merge", "-q", "--squash", "feat"]);
        let s = st(&dir);
        assert_eq!((s.added, s.squash, s.known()), (3, 3, 1), "{s:?}");
        assert!(commit_tracked(&dir, "x", &[], &[]).unwrap_err().contains("staged meanwhile"), "squashed since the list was read");
        // Thrown away: its message is still there, and a file staged after that is new.
        g(&dir, &["restore", "--staged", "--worktree", "."]);
        assert!(repo_has(&dir, "SQUASH_MSG"), "else there is nothing to tell apart");
        put(&base, "mine.txt", "x\n"); g(&dir, &["add", "mine.txt"]);
        assert_eq!((st(&dir).files, st(&dir).added), (v(&["mine.txt"]), 1));
        g(&dir, &["reset", "-q", "--hard"]); g(&dir, &["merge", "-q", "--squash", "feat"]);
        commit_tracked(&dir, "all", &s.files[s.known()..], &[]).unwrap();
        assert_eq!(last(&dir), ["Theirs.txt", "a.txt", "edited.txt", "sub/more.txt"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// What `commit --only` gets wrong: a file taken out of git that stays on disk, a rename in upper / lower case alone, one deleted after its
    /// rename, and a new file under a renamed one's old name.
    #[test]
    fn commit_paths_takes_removals_and_renames_as_they_are() {
        let (base, dir) = repo_of("removals", &["secret.env", "readme.md", "o.txt", "moved.txt", "k.txt", "twice.txt"]);
        g(&dir, &["rm", "-q", "--cached", "secret.env", "twice.txt"]); put(&base, ".gitignore", "secret.env\n"); g(&dir, &["add", ".gitignore"]);
        g(&dir, &["mv", "readme.md", "README.md"]); g(&dir, &["mv", "o.txt", "p.txt"]); std::fs::remove_file(base.join("p.txt")).unwrap();
        g(&dir, &["mv", "moved.txt", "to.txt"]); put(&base, "moved.txt", "another file\n"); put(&base, "k.txt", "edited\n");
        put(&base, "intent.txt", "x"); g(&dir, &["add", "-N", "intent.txt"]); std::fs::remove_file(base.join("intent.txt")).unwrap();
        let s = st(&dir);
        assert_eq!(s.files.iter().filter(|f| *f == "twice.txt").count(), 2, "deleted and new: {s:?}");
        commit_paths(&dir, "known", &s.files[..s.known()], &s.files[s.known()..]).unwrap();
        assert_eq!(g(&dir, &["ls-tree", "-r", "--name-only", "HEAD"]).lines().collect::<Vec<_>>(), ["README.md", "k.txt", "to.txt"]);
        let left = st(&dir);
        assert_eq!((left.known(), left.files[left.tracked()..].to_vec()), (0, v(&["moved.txt", "twice.txt"])), "{left:?}");
        assert!(left.files.contains(&".gitignore".to_string()) && base.join("secret.env").exists());
        assert!(std::fs::read_dir(base.join(".git")).unwrap().flatten().all(|f| !f.file_name().to_string_lossy().starts_with("catz-index")));
        // Before the first commit there is nothing to start from.
        let (b2, d2) = (base.join("unborn"), format!("{dir}/unborn"));
        std::fs::create_dir_all(&b2).unwrap(); g(&d2, &["init", "-q"]);
        for a in [["user.email", "t@example.com"], ["user.name", "T"], ["commit.gpgsign", "false"]] { g(&d2, &["config", a[0], a[1]]); }
        put(&b2, "a.txt", "a"); put(&b2, "b.txt", "b"); g(&d2, &["add", "b.txt"]);
        commit_paths(&d2, "one", &v(&["a.txt"]), &v(&["b.txt"])).unwrap();
        assert_eq!((last(&d2), st(&d2).files, st(&d2).added), (v(&["a.txt"]), v(&["b.txt"]), 1));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Nobody else commits while a partial commit is made (a hook looks for the lock), and a lock that stays is waited for, then said. A staged
    /// executable bit goes along, `git add -N` files too.
    #[test]
    fn a_partial_commit_holds_the_index() {
        let (base, dir) = repo_of("lock", &["a.txt", "b.txt", "run.sh"]);
        g(&dir, &["config", "core.fileMode", "false"]); g(&dir, &["config", "maintenance.auto", "false"]); // (one that still reads the index would keep it from being put in place)
        put(&base, "a.txt", "edited\n"); put(&base, "b.txt", "edited\n"); put(&base, "new.sh", "x\n"); put(&base, "intent.txt", "x\n");
        g(&dir, &["update-index", "--chmod=+x", "run.sh"]); g(&dir, &["add", "--chmod=+x", "new.sh"]); g(&dir, &["add", "-N", "intent.txt"]);
        put(&base, ".git/hooks/pre-commit", "#!/bin/sh\ntest -f .git/index.lock && touch .git/was-locked\n");
        commit_paths(&dir, "scripts", &v(&["a.txt", "run.sh", "new.sh", "intent.txt"]), &v(&["b.txt"])).unwrap();
        assert!(base.join(".git/was-locked").exists() && !base.join(".git/index.lock").exists());
        assert_eq!(last(&dir), ["a.txt", "intent.txt", "new.sh", "run.sh"]);
        assert_eq!(g(&dir, &["ls-tree", "HEAD"]).lines().filter(|l| l.starts_with("100755")).count(), 2);
        assert_eq!(st(&dir).files, ["b.txt"]);
        put(&base, ".git/index.lock", "");
        assert!(commit_paths(&dir, "x", &v(&["b.txt"]), &[]).unwrap_err().contains("another git command"));
        free_index(&base.join(".git"));
        assert!(base.join(".git/index.lock").exists(), "not ours to remove");
        put(&base, ".git/index.lock", &format!("{LOCK_MARK}{} x", std::process::id())); free_index(&base.join(".git"));
        assert!(base.join(".git/index.lock").exists(), "a commit that is still being made");
        // Its process id is another program's by now (here: ours, which started at another time).
        let (me, since) = (std::process::id(), crate::chathost::process_started(std::process::id()).unwrap());
        put(&base, ".git/index.lock", &format!("{LOCK_MARK}{me}@{since} x")); free_index(&base.join(".git"));
        assert!(base.join(".git/index.lock").exists(), "still being made");
        put(&base, ".git/index.lock", &format!("{LOCK_MARK}{me}@{} x", since - 1)); free_index(&base.join(".git"));
        assert!(!base.join(".git/index.lock").exists());
        // What a lock says: us, and the commit there is once it is ours, not the one from before the wait.
        let own = base.join(".git");
        let new = g(&dir, &["commit-tree", "-p", "HEAD", "-m", "meanwhile", "HEAD^{tree}"]);
        put(&base, ".git/index.lock", "");
        let t = { let own = own.clone(); std::thread::spawn(move || { let l = IndexLock::take(&own).unwrap(); let t = std::fs::read_to_string(&l.lock).unwrap(); drop(l); t }) };
        std::thread::sleep(std::time::Duration::from_millis(800));
        put(&base, ".git/refs/heads/main", &new); std::fs::remove_file(own.join("index.lock")).unwrap();
        assert_eq!(t.join().unwrap(), format!("{LOCK_MARK}{me}@{since} {}", new.trim()));
        // An app that was closed in the middle: its process is gone. (`gone` is kept to the end: once it is dropped, Windows can give its id to a new process.)
        let mut gone = std::process::Command::new("git").arg("--version").stdout(std::process::Stdio::null()).spawn().unwrap(); gone.wait().unwrap();
        let pid = gone.id();
        let head = || g(&dir, &["rev-parse", "HEAD"]).trim().to_string();
        put(&base, ".git/index.lock", &format!("{LOCK_MARK}{pid} {}", head())); put(&base, &format!(".git/catz-index-commit-{pid}"), "x");
        commit_paths(&dir, "b", &v(&["b.txt"]), &[]).unwrap();
        assert!(!base.join(format!(".git/catz-index-commit-{pid}")).exists() && !base.join(".git/index.lock").exists() && st(&dir).files.is_empty());
        // Closed between the commit and the index for after it: that index is put in place, or the old one would undo the commit.
        let was = head();
        std::fs::copy(base.join(".git/index"), base.join("old-index")).unwrap();
        put(&base, "a.txt", "third\n"); g(&dir, &["commit", "-q", "-m", "third", "a.txt"]);
        std::fs::rename(base.join(".git/index"), base.join(format!(".git/catz-index-after-{pid}"))).unwrap(); std::fs::rename(base.join("old-index"), base.join(".git/index")).unwrap();
        assert_eq!(st(&dir).files, ["a.txt"], "the old index: the commit's reverse is staged");
        put(&base, ".git/index.lock", &format!("{LOCK_MARK}{pid} {was}")); free_index(&base.join(".git"));
        assert!(st(&dir).files.is_empty() && !base.join(".git/index.lock").exists(), "lock there: {}, index for after it there: {}, process alive: {}", own.join("index.lock").exists(), own.join(format!("catz-index-after-{pid}")).exists(), crate::util::pid_alive(pid));
        // The same with a hook that changed, added and deleted files: the index made ready before it has them as they were.
        let was = head();
        put(&base, "a.txt", "fourth\n"); put(&base, "run.sh", "fourth\n"); g(&dir, &["add", "a.txt", "run.sh"]);
        put(&base, "empty.txt", ""); g(&dir, &["add", "-N", "empty.txt"]);
        g(&dir, &["update-index", "--skip-worktree", "run.sh"]); std::fs::remove_file(base.join("run.sh")).unwrap(); // (as in a sparse checkout)
        std::fs::copy(own.join("index"), own.join(format!("catz-index-after-{pid}"))).unwrap(); std::fs::copy(own.join("index"), base.join("old-index")).unwrap();
        put(&base, "a.txt", "tidied\n"); put(&base, "hook/new.txt", "x\n"); g(&dir, &["rm", "-q", "b.txt"]); g(&dir, &["add", "a.txt", "hook", "empty.txt"]); g(&dir, &["commit", "-q", "--no-verify", "-m", "fourth"]);
        std::fs::rename(base.join("old-index"), own.join("index")).unwrap(); put(&base, &format!(".git/catz-index-after-{pid}.lock"), "");
        assert!(!st(&dir).files.is_empty());
        put(&base, ".git/index.lock", &format!("{LOCK_MARK}{pid}@5 {was}")); free_index(&own);
        assert_eq!((st(&dir).files, own.join("index.lock").exists(), own.join(format!("catz-index-after-{pid}")).exists()), (vec![], false, false));
        assert!(g(&dir, &["ls-files", "-v", "run.sh"]).starts_with("S "));
        // An older build's lock names no commit.
        put(&base, ".git/index.lock", &format!("{LOCK_MARK}{pid}")); free_index(&own);
        assert!(!own.join("index.lock").exists());
        drop(gone);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A refused commit leaves new files as they were, an undone one says which were new, a stopped rebase's new files aren't new, and a merge
    /// can't be committed in part.
    #[test]
    fn refused_undone_and_half_done_commits() {
        let (base, dir) = repo_of("refused", &["a.txt"]);
        put(&base, "a.txt", "edited\n"); put(&base, "docs/a.md", "x"); put(&base, "docs/b.md", "x"); put(&base, ".git/hooks/pre-commit", "#!/bin/sh\nexit 1\n");
        let before = st(&dir);
        assert_eq!(before.files, ["a.txt", "docs/"]);
        assert!(commit_tracked(&dir, "x", &v(&["docs/"]), &[]).is_err() && commit_paths(&dir, "x", &v(&["docs/"]), &v(&["a.txt"])).is_err());
        assert_eq!((st(&dir).files, st(&dir).untracked), (before.files, 1));
        std::fs::remove_file(base.join(".git/hooks/pre-commit")).unwrap();
        commit_tracked(&dir, "docs", &v(&["docs/"]), &[]).unwrap();
        assert_eq!(undo_last(&dir, false).unwrap(), ("docs".to_string(), v(&["docs/a.md", "docs/b.md"])));
        assert_eq!((st(&dir).files, st(&dir).added), (v(&["a.txt", "docs/a.md", "docs/b.md"]), 2));
        g(&dir, &["switch", "-q", "-c", "feat"]); g(&dir, &["commit", "-q", "-am", "feat"]);
        g(&dir, &["switch", "-q", "main"]); put(&base, "a.txt", "main\n"); g(&dir, &["commit", "-q", "-am", "main"]);
        let fails = |a: &[&str]| { let mut c = git(&dir, true); c.args(a); assert!(run(c, 60).is_err(), "{a:?}") };
        fails(&["merge", "feat"]);
        assert!(commit_paths(&dir, "x", &v(&["docs/a.md"]), &v(&["a.txt"])).unwrap_err().starts_with("A merge is being finished"));
        g(&dir, &["merge", "--abort"]); g(&dir, &["switch", "-q", "feat"]);
        fails(&["rebase", "main"]);
        assert_eq!((st(&dir).conflicts, st(&dir).added), (1, 0), "{:?}", st(&dir));
        assert_eq!(commit_paths(&dir, "x", &v(&["docs/a.md"]), &v(&["a.txt"])).unwrap_err(), "Resolve the conflicts first in a.txt");
        g(&dir, &["rebase", "--abort"]);
        g(&dir, &["-c", "sequence.editor=sed -i s/^pick/edit/", "rebase", "-q", "-i", "HEAD~1"]);
        put(&base, "n.txt", "x"); g(&dir, &["add", "n.txt"]);
        assert_eq!((repo_has(&dir, "REBASE_HEAD"), st(&dir).added), (true, 1), "stopped to edit a commit that is made: a new file is new");
        g(&dir, &["rebase", "--abort"]);
        // A fixup that stops on a conflict: x and y change the same line, z (with a new file) is folded into x without y.
        for (t, f) in [("x", "x.txt"), ("y", "y.txt"), ("z", "z.txt"), ("z", "w.txt")] { put(&base, "a.txt", &format!("{t}\n")); put(&base, f, t); g(&dir, &["add", "-A"]); g(&dir, &["commit", "-q", "-m", t]); }
        fails(&["-c", "sequence.editor=sed -i -e 2d -e 3s/^pick/fixup/ -e 4s/^pick/edit/", "rebase", "-q", "-i", "HEAD~4"]);
        assert_eq!((repo_has(&dir, "rebase-merge/amend"), st(&dir).conflicts, st(&dir).added), (true, 1, 0), "{:?}", st(&dir));
        put(&base, "a.txt", "z\n"); g(&dir, &["add", "a.txt"]); g(&dir, &["-c", "core.editor=true", "rebase", "--continue"]);
        put(&base, "n.txt", "x"); g(&dir, &["add", "n.txt"]);
        assert_eq!((repo_has(&dir, "rebase-merge/amend"), st(&dir).files, st(&dir).added), (true, v(&["n.txt"]), 1), "at the edit stop after it");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A tracked file is unticked: names are taken as they are on disk, and any number of them fits.
    #[test]
    fn commit_paths_takes_any_name_and_any_number() {
        let (base, dir) = repo_of("names", &["Übersicht.md", "Ärger/Öl.txt", "left.txt", "we[i]rd.txt", "weird.txt"]);
        for f in ["Übersicht.md", "left.txt", "we[i]rd.txt", "weird.txt"] { put(&base, f, "edited\n"); }
        std::fs::remove_file(base.join("Ärger/Öl.txt")).unwrap();
        let long = "a-rather-long-folder-name-so-that-the-command-line-is-full-soon";
        for i in 0..700 { put(&base, &format!("{long}/file-number-{i}.txt"), "x"); }
        put(&base, "Neu/Ä.txt", "x");
        g(&dir, &["add", long]); // each one an entry of its own
        let (out, picked): (Vec<String>, Vec<String>) = st(&dir).files.into_iter().partition(|f| f == "left.txt" || f == "weird.txt");
        assert_eq!((out.len(), picked.len()), (2, 704));
        assert!(file_diff(&dir, "übersicht.md").contains("+edited") && file_diff(&dir, "neu/").contains("1 files"), "shown by the same names");
        commit_paths(&dir, "many", &picked, &out).unwrap();
        let l = last(&dir);
        assert_eq!(l.len(), 704);
        for f in ["Übersicht.md", "Ärger/Öl.txt", "we[i]rd.txt", "Neu/Ä.txt"] { assert!(l.iter().any(|x| x == f), "{f}"); }
        assert_eq!(st(&dir).files, ["left.txt", "weird.txt"]);
        assert!(commit_paths(&dir, "x", &v(&["gone.txt"]), &[]).unwrap_err().contains("ticked"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A remote branch that was deleted (or never pushed): git still names the upstream but counts nothing, and that must not read as "all pushed".
    #[test]
    fn a_deleted_remote_branch_is_gone_not_pushed() {
        let base = std::env::temp_dir().join(format!("catz-git-gone-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let p = |n: &str| base.join(n).to_string_lossy().into_owned();
        let g = |dir: &str, args: &[&str]| { let mut c = git(dir, true); c.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args); run(c, 60).unwrap_or_else(|e| panic!("git {args:?}: {e}")) };
        let b = p("");
        if run({ let mut c = git(&b, true); c.arg("--version"); c }, 10).is_err() { return; } // no git on this machine
        g(&b, &["init", "--bare", "-b", "main", "remote.git"]);
        g(&b, &["clone", "remote.git", "one"]);
        let one = p("one");
        let repo = locate(&one).expect("a repo");
        let st = || { let s = status(&one, &repo).unwrap(); (s.branch, s.upstream, s.gone, s.ahead) };
        assert_eq!(st(), ("main".into(), true, false, 0), "no commit yet: nothing to lose");
        g(&one, &["commit", "--allow-empty", "-m", "first"]);
        assert_eq!(st(), ("main".into(), true, true, 0), "a clone of an empty repo, never pushed");
        g(&one, &["push", "-u", "origin", "main"]);
        assert_eq!(st(), ("main".into(), true, false, 0));
        g(&one, &["switch", "-c", "feat"]);
        g(&one, &["push", "-u", "origin", "feat"]);
        g(&one, &["commit", "--allow-empty", "-m", "only here"]);
        assert_eq!(st(), ("feat".into(), true, false, 1));
        g(&one, &["push", "origin", "--delete", "feat"]);
        assert_eq!(st(), ("feat".into(), true, true, 0), "the remote branch was deleted");
        g(&one, &["push", "origin", "feat"]);
        assert_eq!(st(), ("feat".into(), true, false, 0), "pushed again");
        let _ = std::fs::remove_dir_all(&base);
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
        // history: the new commit is not pushed, the first is; undo keeps the change, then commit it again
        let l = log(&one, 10, true);
        assert_eq!(l.iter().map(|c| (c.subject.as_str(), c.pushed)).collect::<Vec<_>>(), [("second", false), ("first", true)]);
        assert!(show(&one, &l[0].sha).contains("+2"));
        assert_eq!(undo_last(&one, true).unwrap(), ("second".to_string(), vec![]));
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.ahead, s.changed()), (0, 1));
        assert!(undo_last(&one, true).unwrap_err().contains("first commit"), "the root commit is never undone");
        commit_all(&one, "second").unwrap();
        push(&one, &Stop::default()).unwrap();
        assert!(undo_last(&one, true).unwrap_err().contains("pushed"), "a pushed commit is never undone");
        assert!(status(&one, &repo).unwrap().clean());
        // behind: someone else pushes; known only after a fetch
        g(&b, &["clone", "remote.git", "two"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] { g(&two, &["config", k, v]); }
        std::fs::write(base.join("two/b.txt"), "b\n").unwrap();
        commit_all(&two, "theirs").unwrap();
        push(&two, &Stop::default()).unwrap();
        assert_eq!(status(&one, &repo).unwrap().behind, 0);
        fetch(&one, true).unwrap();
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.ahead, s.behind), (0, 1));
        assert!(s.fetched > 0);
        pull(&one).unwrap();
        assert!(status(&one, &repo).unwrap().clean());
        // diverged without a conflict: pull refuses, merge works
        std::fs::write(base.join("one/c.txt"), "c\n").unwrap(); commit_all(&one, "mine").unwrap();
        std::fs::write(base.join("two/d.txt"), "d\n").unwrap(); commit_all(&two, "theirs 2").unwrap(); push(&two, &Stop::default()).unwrap();
        assert!(pull(&one).is_err());
        assert!(status(&one, &repo).unwrap().diverged());
        merge(&one).unwrap();
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.behind, s.changed()), (0, 0));
        push(&one, &Stop::default()).unwrap();
        // diverged with a conflict: merge is undone, nothing is left half-merged
        std::fs::write(base.join("one/a.txt"), "mine\n").unwrap(); commit_all(&one, "mine 2").unwrap();
        pull(&two).unwrap();
        std::fs::write(base.join("two/a.txt"), "theirs\n").unwrap(); commit_all(&two, "theirs 3").unwrap(); push(&two, &Stop::default()).unwrap();
        let e = merge(&one).unwrap_err();
        assert!(e.contains("undone"), "{e}");
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.conflicts, s.changed(), s.diverged()), (0, 0, true));
        // a project that is a sub-folder of its repo
        std::fs::create_dir_all(base.join("one/Sub")).unwrap();
        assert_eq!(locate(&p("one/Sub")).unwrap().prefix, "sub/");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A cloned repo can bring a branch whose name git would read as an option.
    /// A project in a folder of a larger repo: the user trusts that folder, and git works in the repo's top one too.
    #[test]
    fn a_trusted_folder_of_a_larger_repo_works() {
        let (base, dir, _) = small_repo("part");
        put(&dir, "app/a.txt", "one\n"); put(&dir, "app/b.txt", "one\n"); by_hand(&dir, &["add", "."]); by_hand(&dir, &["commit", "-qm", "app"]);
        let lib = add_submodule(&dir, "app/lib");
        let ran = nested_trap(&dir, "app/got"); list_nested(&dir, "app/got"); took(&ran);
        by_hand(&lib, &["commit", "-q", "--allow-empty", "-m", "more"]);
        let app = dir.join("app");
        crate::trust::tests::only(&[&app]);
        put(&dir, "app/a.txt", "two\n"); put(&dir, "app/b.txt", "two\n");
        // Through a junction from inside somebody else's repo: git goes by where it leads, and so do the links.
        let theirs = base.join("theirs"); std::fs::create_dir(&theirs).unwrap(); by_hand(&theirs, &["init", "-q"]);
        let link = theirs.join("link");
        assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&app).output().unwrap().status.success());
        for p in [&app, &link] {
            let d = p.to_string_lossy().into_owned();
            let s = st(&d);
            assert_eq!((s.files, s.prefix.as_str(), s.closed), (v(&["app/a.txt", "app/b.txt", "app/lib"]), "app/", v(&["app/got"])), "{d}");
            assert_eq!(links(p).unwrap().root.file_name().unwrap(), "one", "{d}");
            let moved = crate::changes::diff(&d, "HEAD", &v(&["lib"])); assert!(moved.contains("+Subproject commit"), "{d}: {moved}");
            assert!(switch(&d, "main", false).is_err());
        }
        let d = app.to_string_lossy().into_owned();
        commit_paths(&d, "a", &v(&["app/a.txt"]), &v(&["app/b.txt", "app/lib"])).unwrap();
        assert_eq!((last(&d), st(&d).files), (v(&["app/a.txt"]), v(&["app/b.txt", "app/lib"])));
        commit_tracked(&d, "b", &[], &[]).unwrap();
        assert!(links(&theirs).is_err() && locate(&theirs.to_string_lossy()).is_none() && locate(&dir.join("app/got").to_string_lossy()).is_none());
        assert_eq!(took(&ran), "");
        std::fs::remove_dir(&link).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_branch_name_is_never_an_option() {
        let (base, dir, d) = small_repo("dash");
        by_hand(&dir, &["commit", "-q", "--allow-empty", "-m", "second"]);
        let out = base.join("out");
        let writes = format!("--output={}", out.to_string_lossy().replace('\\', "/"));
        by_hand(&dir, &["update-ref", "refs/heads/--force-create=main", "HEAD~1"]);
        by_hand(&dir, &["branch", "side", "HEAD~1"]); by_hand(&dir, &["switch", "-q", "side"]);
        let main = g(&d, &["rev-parse", "main"]);
        assert!(branches(&d).iter().any(|b| b.name == "--force-create=main"), "the menu lists it");
        for bad in ["--force-create=main", "-", "-d"] {
            for remote in [false, true] { assert!(switch(&d, bad, remote).unwrap_err().contains("starts with"), "{bad}"); }
            for (from, into) in [(bad, "side"), (bad, "main"), ("side", bad)] {
                assert!(merge_branch(&d, from, into, "side", None).unwrap_err().contains("starts with"), "{from} into {into}");
                assert!(merge_preview(&d, from, into, 5).unwrap_err().contains("starts with"), "{from} into {into}");
            }
        }
        assert!(merge_preview(&d, "main", &writes, 5).is_err());
        assert_eq!((g(&d, &["rev-parse", "main"]), st(&d).branch, std::fs::read_dir(&base).unwrap().count()), (main, "side".to_string(), 1));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Both branches moved a submodule, and it lacks one of the commits: a merge doesn't let git fetch that from in there.
    #[test]
    fn a_merge_fetches_nothing_inside_a_submodule() {
        let (base, dir, d) = small_repo("merge-fetch");
        let lib = add_submodule(&dir, "lib");
        by_hand(&dir, &["switch", "-qc", "side"]);
        by_hand(&dir, &["update-index", "--cacheinfo", "160000,1234567890123456789012345678901234567890,lib"]); by_hand(&dir, &["commit", "-qm", "theirs"]);
        by_hand(&dir, &["switch", "-q", "main"]);
        by_hand(&lib, &["commit", "-q", "--allow-empty", "-m", "more"]); by_hand(&dir, &["commit", "-qam", "ours"]);
        by_hand(&dir, &["config", "branch.main.remote", "."]); by_hand(&dir, &["config", "branch.main.merge", "refs/heads/side"]);
        let ran = base.join("ran");
        for (k, v) in [("core.repositoryFormatVersion", "1"), ("extensions.partialClone", "origin"), ("remote.origin.promisor", "true"), ("remote.origin.url", "ssh://example.invalid/x"), ("core.sshCommand", &format!("echo ssh >> '{}'; false", ran.to_string_lossy().replace('\\', "/")))] { by_hand(&lib, &["config", k, v]); }
        let _ = Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "merge", "--no-edit", "side"]).output().unwrap();
        assert!(took(&ran).contains("ssh"), "plain git walks into the trap");
        by_hand(&dir, &["merge", "--abort"]); took(&ran);
        let head = g(&d, &["rev-parse", "HEAD"]);
        assert!(merge_branch(&d, "side", "main", "main", None).unwrap_err().contains("conflicts")); assert_eq!(took(&ran), "", "merge_branch");
        assert!(merge(&d).unwrap_err().contains("conflicts")); assert_eq!(took(&ran), "", "merge");
        // Not checked out: git finds it in `.git/modules`.
        by_hand(&dir, &["submodule", "--quiet", "deinit", "-f", "lib"]);
        let _ = Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "merge", "--no-edit", "side"]).output().unwrap();
        assert!(took(&ran).contains("ssh"), "plain git walks into the trap there too");
        by_hand(&dir, &["merge", "--abort"]); took(&ran);
        assert!(merge_branch(&d, "side", "main", "main", None).unwrap_err().contains("conflicts")); assert_eq!(took(&ran), "", "not checked out");
        by_hand(&dir, &["switch", "-qc", "elsewhere"]);
        assert!(merge_branch(&d, "side", "main", "elsewhere", None).unwrap_err().contains("conflicts")); assert_eq!(took(&ran), "", "in a side copy");
        assert_eq!((g(&d, &["rev-parse", "main"]), repo_has(&d, "MERGE_HEAD")), (head, false));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The user's own partial clone with a submodule: a merge gets the files it lacks first, and one that can't get them touches nothing.
    #[test]
    fn a_partial_clone_with_a_submodule_merges() {
        let (base, dir, d) = small_repo("partial");
        add_submodule(&dir, "lib");
        by_hand(&dir, &["config", "uploadpack.allowFilter", "true"]);
        for f in ["z.txt", "del.txt", "old.txt"] { std::fs::write(dir.join(f), format!("{f}\n")).unwrap(); by_hand(&dir, &["add", f]); } by_hand(&dir, &["commit", "-qm", "z"]);
        by_hand(&dir, &["branch", "base"]);
        std::fs::write(dir.join("a.rs"), "newer\n").unwrap(); std::fs::write(dir.join("new.txt"), "new\n").unwrap(); by_hand(&dir, &["add", "new.txt"]);
        by_hand(&dir, &["rm", "-q", "del.txt"]); by_hand(&dir, &["mv", "old.txt", "moved.txt"]); by_hand(&dir, &["commit", "-qam", "newer"]);
        by_hand(&base, &["clone", "-q", "--filter=blob:none", "--no-checkout", &format!("file://{}{}", if cfg!(windows) { "/" } else { "" }, d.replace('\\', "/")), "two"]);
        let two = base.join("two"); let t = two.to_string_lossy().into_owned();
        for (k, v) in [("user.name", "t"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] { by_hand(&two, &["config", k, v]); }
        by_hand(&two, &["switch", "-q", "--no-track", "-c", "work", "origin/base"]);
        by_hand(&two, &["-c", "protocol.file.allow=always", "submodule", "--quiet", "update", "--init"]);
        by_hand(&two, &["branch", "mine"]);
        by_hand(&two, &["switch", "-q", "mine"]); std::fs::write(two.join("z.txt"), "mine\n").unwrap(); by_hand(&two, &["commit", "-qam", "mine"]);
        std::fs::rename(&dir, base.join("away")).unwrap();
        let e = merge_branch(&t, "origin/main", "mine", "mine", None).unwrap_err();
        assert!(!e.contains("conflicts") && st(&t).clean() && !repo_has(&t, "MERGE_HEAD") && two.join("del.txt").exists(), "{e}");
        std::fs::rename(base.join("away"), &dir).unwrap();
        merge_branch(&t, "origin/main", "mine", "mine", None).unwrap();
        let read = |f: &str| std::fs::read_to_string(two.join(f)).unwrap_or_default();
        assert_eq!((read("a.rs"), read("z.txt"), read("new.txt"), read("moved.txt"), read("del.txt")), ("newer\n".into(), "mine\n".into(), "new\n".into(), "old.txt\n".into(), String::new()));
        assert!(st(&t).clean());
        by_hand(&two, &["switch", "-q", "work"]);
        merge_branch(&t, "origin/main", "work", "work", None).unwrap();
        assert_eq!(std::fs::read_to_string(two.join("a.rs")).unwrap(), "newer\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A project that is a folder of its repo, with the parts of a git dir unpacked at its top: git would take that for the repo, and start
    /// what its config names. Ours stops there.
    #[test]
    fn a_folder_that_looks_like_a_git_dir_isnt_the_repo() {
        let (base, dir, d) = small_repo("bare");
        let sub = dir.join("sub");
        std::fs::create_dir_all(sub.join("objects")).unwrap(); std::fs::create_dir_all(sub.join("refs")).unwrap();
        std::fs::write(sub.join("HEAD"), "ref: refs/heads/theirs\n").unwrap();
        std::fs::write(sub.join("config"), "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = .\n\tfsmonitor = \"echo fsmonitor >> '../../ran'; false\"\n").unwrap();
        let ran = base.join("ran");
        let s = sub.to_string_lossy().into_owned();
        let o = Command::new("git").arg("-C").arg(&sub).args(["symbolic-ref", "HEAD"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "refs/heads/theirs", "plain git takes it for the repo");
        let _ = Command::new("git").arg("-C").arg(&sub).arg("status").output().unwrap(); assert!(took(&ran).contains("fsmonitor"), "and starts its program");
        let repo = locate(&d).unwrap();
        assert!(locate(&s).is_none() && status(&s, &repo).is_none() && branches(&s).is_empty() && log(&s, 5, false).is_empty() && new_branch(&s, "x").is_err() && push(&s, &Stop::default()).is_err() && fetch(&s, false).is_err());
        let deep = sub.join("deep"); std::fs::create_dir_all(&deep).unwrap(); assert!(new_branch(&deep.to_string_lossy(), "x").is_err(), "from a folder in it too");
        // The project's path is a link to it: git goes up from where that leads.
        let link = base.join("link");
        #[cfg(windows)] { use std::os::windows::process::CommandExt; assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&deep).creation_flags(crate::util::CREATE_NO_WINDOW).output().unwrap().status.success()); }
        #[cfg(unix)] std::os::unix::fs::symlink(&deep, &link).unwrap();
        let l = link.to_string_lossy().into_owned();
        assert!(push(&l, &Stop::default()).unwrap_err().contains("bareRepository") && new_branch(&l, "x").is_err(), "through a link");
        assert_eq!(took(&ran), "");
        assert_eq!(st(&d).branch, "main", "the repo itself goes as before");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// More of a partial clone with a submodule: a branch that is in already needs no remote; two branches merged into each other before (more than one
    /// merge base, and those have a base too); a project in a folder of the repo, with `diff.relative`.
    #[test]
    fn a_partial_clone_gets_every_file_a_merge_needs() {
        let (base, dir, d) = small_repo("partial-more");
        add_submodule(&dir, "lib");
        by_hand(&dir, &["config", "uploadpack.allowFilter", "true"]);
        let text = |edits: &[usize]| (0..40).map(|i| format!("line {i}{}\n", if edits.contains(&i) { " edited" } else { "" })).collect::<String>();
        let save = |edits: &[usize], msg: &str| { std::fs::write(dir.join("c.txt"), text(edits)).unwrap(); by_hand(&dir, &["add", "c.txt"]); by_hand(&dir, &["commit", "-qm", msg]); };
        std::fs::create_dir_all(dir.join("sub")).unwrap(); std::fs::write(dir.join("sub/s.txt"), "s\n").unwrap(); by_hand(&dir, &["add", "sub"]);
        save(&[], "start"); by_hand(&dir, &["branch", "old"]); by_hand(&dir, &["switch", "-qc", "y"]); save(&[30], "y1"); by_hand(&dir, &["tag", "y1"]);
        by_hand(&dir, &["switch", "-q", "main"]); save(&[1], "x1"); by_hand(&dir, &["tag", "x1"]);
        by_hand(&dir, &["merge", "-q", "--no-edit", "y1"]); by_hand(&dir, &["switch", "-q", "y"]); by_hand(&dir, &["merge", "-q", "--no-edit", "x1"]);
        save(&[1, 30, 20], "y2"); by_hand(&dir, &["switch", "-q", "main"]); save(&[1, 30, 10], "x2");
        by_hand(&base, &["clone", "-q", "--filter=blob:none", &format!("file://{}{}", if cfg!(windows) { "/" } else { "" }, d.replace('\\', "/")), "two"]);
        let two = base.join("two"); let t = two.to_string_lossy().into_owned();
        for (k, v) in [("user.name", "t"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false"), ("diff.relative", "true")] { by_hand(&two, &["config", k, v]); }
        std::fs::rename(&dir, base.join("away")).unwrap();
        let r = merge_branch(&t, "origin/old", "main", "main", None);
        std::fs::rename(base.join("away"), &dir).unwrap();
        r.unwrap();
        let sub = two.join("sub").to_string_lossy().into_owned();
        get_files_for_merge(&sub, "origin/y", false).unwrap();
        // What the two merged bases make is what the merge before made. (Not fetched, the merge below stopped now and then: with a commit id that starts like this file's.)
        g(&t, &["cat-file", "-e", "HEAD~1:c.txt"]);
        merge_branch(&sub, "origin/y", "main", "main", None).unwrap();
        assert_eq!(std::fs::read_to_string(two.join("c.txt")).unwrap(), text(&[1, 10, 20, 30]));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A hook that works in a bare repo of the user's goes on working when the app commits or merges.
    #[test]
    fn a_hook_can_use_a_bare_repo() {
        let (base, dir, d) = small_repo("hook-bare");
        by_hand(&base, &["init", "-q", "--bare", "mirror.git"]);
        for h in ["pre-commit", "post-checkout"] {
            let f = dir.join(".git/hooks").join(h);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, format!("#!/bin/sh\nunset GIT_DIR GIT_INDEX_FILE\ncd '{}' && git symbolic-ref HEAD > ../{h}.out\n", base.join("mirror.git").to_string_lossy().replace('\\', "/"))).unwrap();
            #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        }
        std::fs::write(dir.join("a.rs"), "two\n").unwrap();
        commit_tracked(&d, "two", &[], &[]).unwrap();
        new_branch(&d, "side").unwrap();
        for h in ["pre-commit", "post-checkout"] { assert!(std::fs::read_to_string(base.join(format!("{h}.out"))).unwrap().starts_with("refs/heads/"), "{h}"); }
        std::fs::remove_file(base.join("post-checkout.out")).unwrap();
        crate::worktree::create(&dir, 1).unwrap();
        assert!(std::fs::read_to_string(base.join("post-checkout.out")).unwrap().starts_with("refs/heads/"), "a step's worktree");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_branches() {
        let out = "refs/heads/main\x1fmain\x1f100\x1f \x1forigin/main\nrefs/heads/feat\x1ffeat\x1f300\x1f*\x1f\nrefs/heads/old\x1fold\x1f50\x1f \x1f\nrefs/remotes/origin/HEAD\x1forigin\x1f100\x1f \x1f\nrefs/remotes/origin/main\x1forigin/main\x1f100\x1f \x1f\nrefs/remotes/origin/old\x1forigin/old\x1f40\x1f \x1f\nrefs/remotes/origin/release\x1forigin/release\x1f200\x1f \x1f\n";
        let b = parse_branches(out);
        assert_eq!(b.iter().map(|x| (x.name.as_str(), x.remote, x.current, x.upstream)).collect::<Vec<_>>(), [("feat", false, true, false), ("main", false, false, true), ("old", false, false, false), ("origin/release", true, false, false)]);
        assert_eq!(b[0].at, 300_000);
    }

    /// Real git in a temp folder: list branches, switch (refused with changes), new branch, preview and merge into another branch in a side copy.
    #[test]
    fn branches_switch_and_merge_into() {
        let base = std::env::temp_dir().join(format!("catz-git-branch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let p = |n: &str| base.join(n).to_string_lossy().into_owned();
        let b = p("");
        let g = |dir: &str, args: &[&str]| { let mut c = git(dir, true); c.args(args); run(c, 60).unwrap_or_else(|e| panic!("git {args:?}: {e}")) };
        if run({ let mut c = git(&b, true); c.arg("--version"); c }, 10).is_err() { return; }
        g(&b, &["init", "--bare", "-b", "main", "remote.git"]);
        g(&b, &["clone", "remote.git", "one"]);
        let one = p("one");
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] { g(&one, &["config", k, v]); }
        let repo = locate(&one).unwrap();
        std::fs::write(base.join("one/a.txt"), "1\n").unwrap(); commit_all(&one, "first").unwrap();
        g(&one, &["push", "-u", "origin", "main"]);
        // a branch with two commits; the folder stays on it
        new_branch(&one, "feat").unwrap();
        assert!(new_branch(&one, "bad name..").is_err());
        std::fs::write(base.join("one/b.txt"), "b\n").unwrap(); commit_all(&one, "feat 1").unwrap();
        std::fs::write(base.join("one/c.txt"), "c\n").unwrap(); commit_all(&one, "feat 2").unwrap();
        let br = branches(&one);
        assert_eq!(br.iter().map(|x| (x.name.as_str(), x.current, x.upstream)).collect::<Vec<_>>(), [("feat", true, false), ("main", false, true)], "{br:?}");
        let pv = merge_preview(&one, "feat", "main", 10).unwrap();
        assert_eq!((pv.count, pv.subjects.clone()), (2, vec!["feat 2".to_string(), "feat 1".to_string()]));
        assert!(pv.conflicts.as_ref().is_none_or(|c| c.is_empty()), "{pv:?}");
        // merge feat into main in a side copy: the folder stays on feat with its uncommitted change, main moves and is pushed
        std::fs::write(base.join("one/a.txt"), "dirty\n").unwrap();
        let msg = merge_branch(&one, "feat", "main", "feat", Some(&Stop::default())).unwrap();
        assert!(msg.contains("pushed"), "{msg}");
        let s = status(&one, &repo).unwrap();
        assert_eq!((s.branch.as_str(), s.changed()), ("feat", 1));
        assert_eq!(merge_preview(&one, "feat", "main", 10).unwrap().count, 0);
        assert_eq!(g(&b, &["--git-dir", &p("remote.git"), "log", "-1", "--format=%s", "main"]).trim(), "feat 2");
        assert!(!g(&one, &["worktree", "list"]).contains("catz-merge"), "the side copy is gone");
        // switching is refused while a tracked file has changes, works once it is clean
        assert!(switch(&one, "main", false).is_err());
        g(&one, &["checkout", "--", "a.txt"]);
        switch(&one, "main", false).unwrap();
        assert_eq!(status(&one, &repo).unwrap().branch, "main");
        // a conflict: preview names the file, the merge is undone and main is where it was
        g(&one, &["switch", "feat"]);
        std::fs::write(base.join("one/a.txt"), "feat\n").unwrap(); commit_all(&one, "feat a").unwrap();
        g(&one, &["switch", "main"]);
        std::fs::write(base.join("one/a.txt"), "main\n").unwrap(); commit_all(&one, "main a").unwrap();
        if let Some(c) = merge_preview(&one, "feat", "main", 10).unwrap().conflicts { assert_eq!(c, ["a.txt"]); }
        let head = g(&one, &["rev-parse", "main"]);
        assert!(merge_branch(&one, "feat", "main", "main", None).unwrap_err().contains("undone"));
        assert_eq!(g(&one, &["rev-parse", "main"]), head);
        assert_eq!(status(&one, &repo).unwrap().changed(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }
}
