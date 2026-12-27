// Git pane (spec `mockups/ui-clean.html` #git and #multi, 2026-12-21).
// Pane header row (`pane_head`): repository ▾ · branch ▾ (switch / new branch; locked while chats work or tracked files aren't committed) ·
// where the branch stands against GitHub · Push / Pull / Merge when that is next · ••• (Merge…, Fetch, Undo last commit). Under
// `HEAD_ROW_W` the pickers and buttons are a row of their own and the sync text sits right of the tabs. Then the merge card when open (pick
// from / into, what goes in and whether it conflicts; another branch is merged in a side copy) and the Changes / History tabs.
// Changes: files ticked under the chat that made them and the commit box (summary with Draft, + Description, Commit N files | Commit and
// push). From `SPLIT_W` that is a `LIST_W` column with the picked file's diff beside it; narrower, a click drops the diff open under the
// file. History: commits newest first, the line where GitHub's copy is, older ones folded; a click drops the commit's patch open under it.
// Nothing changed: the "No local changes" cards.
// The open pane re-reads its repo every few seconds (`Backend::git_watch`). Opened from a project's git badge in the sidebar (`Sel::Git`).
// Draws only: git runs on backend threads (`backend/gitops.rs`).
use super::*;
use crate::git::{Commit, FileInfo, Status};
use crate::home_tree::{GIT_PULL, GIT_PUSH};
use egui::text::{LayoutJob, TextFormat};
use egui::Rect;

#[derive(Default)]
pub struct GitUi {
    /// Files the user ticked or unticked (`tkey`). Without a choice a changed file is ticked and a new one (untracked, or only staged) isn't.
    ticks: HashMap<String, bool>,
    /// Files to tick once git lists them under their own name: (project, path as in `Status.files`, asked for when). Dropped after `AWAIT`.
    awaited: Vec<(String, String, Instant)>,
    /// The changed files of each project when the pane last looked, and when: what is new since can come from a folder that was ticked.
    listed: HashMap<String, (Vec<String>, Instant)>,
    /// Folders (`tkey`) a commit was asked for, and when it was last seen running: a file that shows up in one until `LOOKED` after that can be
    /// made later, so the folder's tick isn't for it. (Still listed after that: the commit was refused.)
    spent: HashMap<String, Instant>,
    /// The file whose diff shows (beside the list, or dropped open under it): (project, path as in `Status.files`). None = all closed.
    pick: Option<(String, String)>,
    /// What the side diff shows while nothing is picked. Kept, so it doesn't jump when the chats change order.
    auto_pick: Option<(String, String)>,
    /// Summary and description of the commit.
    msg: String,
    desc: String,
    /// What the pane itself last put in the two boxes (from the chats). While the boxes still hold exactly that, they follow the ticks.
    auto: Option<(String, String)>,
    /// A commit was asked for: the changed files then, and whether its "Committing…" has shown yet. The boxes are cleared only when it worked.
    committing: Option<(Vec<String>, bool)>,
    /// A draft was asked for: the summary as it was then. The draft fills the box only if nothing was typed meanwhile.
    draft_from: Option<String>,
    /// The History tab is showing (else Changes).
    history: bool,
    /// The commit dropped open in History: (project, sha).
    commit: Option<(String, String)>,
    /// History shows every commit read (else the unpushed ones and `OLDER_SHOWN` more).
    older: bool,
    /// The commit bar shows the description box.
    show_desc: bool,
    /// The branch menu's search / new-branch box.
    branch_q: String,
    /// The merge card is open: (project, from, into).
    merge: Option<(String, String, String)>,
    /// The parsed diff last drawn: (its text, `one_file`, rows). Holds the text itself: a freed one's address can be reused by the next file's.
    rows: Option<(Arc<String>, bool, Arc<Vec<DRow>>)>,
}
/// How long a file is waited for (`GitUi::awaited`): a few reads of the open pane.
const AWAIT: Duration = Duration::from_secs(30);
/// A tick on a folder goes over to its files only while the pane is on screen: after a longer gap they can be made by anyone since.
const LOOKED: Duration = Duration::from_secs(10);
fn tkey(project: &str, path: &str) -> String { format!("{project}\0{path}") }
impl GitUi {
    /// Follow the commit that was asked for: `busy` = git is at work, `drawn` = `files` is the list read after it (`Backend::git_drawn`). The boxes are
    /// cleared when it changed the list. True = git is done, but the list isn't here yet: the pane still counts as busy.
    fn commit_step(&mut self, busy: bool, drawn: bool, files: &[String]) -> bool {
        let Some((before, seen)) = &mut self.committing else { return false };
        if busy { *seen = true; return false; }
        if !*seen { return false; }
        if !drawn { return true; }
        if before != files { self.msg.clear(); self.desc.clear(); self.auto = None; }
        self.committing = None;
        false
    }
    /// Is `st.files[i]` ticked?
    fn on(&self, project: &str, st: &Status, i: usize) -> bool { self.ticks.get(&tkey(project, &st.files[i])).copied().unwrap_or(!st.is_new(i)) }
    fn tick(&mut self, project: &str, path: &str, on: bool) { let k = tkey(project, path); self.spent.remove(&k); self.ticks.insert(k, on); }
    /// Bring the ticks in line with the files that are changed now. A file that got an entry of its own (a chat wrote it, or it was staged)
    /// takes over the tick of the folder it was listed under a moment ago; an awaited one is ticked; a tick of a file that isn't changed any more goes.
    fn follow(&mut self, project: &str, st: &Status) {
        let was = self.listed.get(project).filter(|l| l.1.elapsed() < LOOKED).map(|l| &l.0);
        if was == Some(&st.files) { if let Some(l) = self.listed.get_mut(project) { l.1 = Instant::now(); } } else {
            let ticked: Vec<&String> = was.into_iter().flatten().filter(|d| { let k = tkey(project, d); d.ends_with('/') && self.ticks.get(&k) == Some(&true) && !self.spent.get(&k).is_some_and(|at| at.elapsed() < LOOKED) }).collect();
            let from_folder: Vec<String> = st.files.iter().filter(|f| ticked.iter().any(|d| f.len() > d.len() && f.starts_with(d.as_str())) && !was.is_some_and(|w| w.contains(f))).map(|f| tkey(project, f)).collect();
            for k in from_folder { self.ticks.entry(k).or_insert(true); }
            self.listed.insert(project.to_string(), (st.files.clone(), Instant::now()));
        }
        let ticks = &mut self.ticks;
        self.awaited.retain(|(p, f, at)| { let here = p == project && st.files.contains(f); if here { ticks.insert(tkey(p, f), true); } !here && at.elapsed() < AWAIT });
        let pfx = format!("{project}\0");
        self.ticks.retain(|k, _| match k.strip_prefix(&pfx) { Some(f) => st.files.iter().any(|x| x == f), None => true });
    }
}
/// "2 new files and 1 new folder aren't ticked" (None = every new one is, or there is none). `on` = the ticked indexes of `st.files`, in order.
fn new_left_out(st: &Status, on: &[usize]) -> Option<String> {
    let (dirs, files): (Vec<usize>, Vec<usize>) = (0..st.files.len()).filter(|i| st.is_new(*i) && on.binary_search(i).is_err()).partition(|&i| st.files[i].ends_with('/'));
    let n = dirs.len() + files.len();
    let parts: Vec<String> = [(files.len(), "new file"), (dirs.len(), "new folder")].iter().filter(|p| p.0 > 0).map(|p| plural(p.0, p.1)).collect();
    (n > 0).then(|| format!("{} {} ticked", parts.join(" and "), if n == 1 { "isn't" } else { "aren't" }))
}
/// Repos inside this one that git isn't let into: what the pane says about them.
fn closed_say(st: &Status) -> Option<String> {
    (!st.closed.is_empty()).then(|| format!("Edits inside {} aren't looked at: {} of {} own.", st.closed.join(", "), if st.closed.len() == 1 { "it is a git repository" } else { "they are git repositories" }, if st.closed.len() == 1 { "its" } else { "their" }))
}
/// A button for each of them that a yes opens (`Links.strangers`); from the fourth on they are in a menu. Some = the folder that was clicked.
fn trust_buttons(ui: &mut egui::Ui, project: &str, st: &Status) -> Option<String> {
    let mut hit = None;
    if st.strangers.is_empty() { return None; }
    let tip = |s: &crate::git::Stranger| format!("{}\nGit then looks for changes in there too, and the repository's settings can start programs on this PC. Yes, if you made it or cloned it with git yourself. If it came as a zip or from somebody else, look at its settings first{}", s.folder, if s.config.is_empty() { String::new() } else { format!(": {} (a config.worktree beside it or in the folder its .git file names, and files an [include] names, count too)", s.config) });
    let (first, more) = st.strangers.split_at(st.strangers.len().min(3));
    ui.horizontal_wrapped(|ui| {
        for s in first { if button(ui, &format!("I trust {}", s.name), Btn::Normal, true).on_hover_text(tip(s)).clicked() { hit = Some(s.folder.clone()); } }
        if !more.is_empty() {
            let r = button(ui, &format!("{} more ▾", more.len()), Btn::Ghost, true);
            // (An id of its own: the button's hangs on what is drawn above it, and the menu would close when that changes.)
            let id = ui.scope_id().with(("trust-more", project));
            egui::Popup::menu(&r).id(id).show(|ui| { egui::ScrollArea::vertical().id_salt(("trust-list", project)).max_height(320.0).show(ui, |ui| for s in more { if ui.add(egui::Button::new(format!("I trust {}", s.name)).min_size(Vec2::new(0.0, 30.0))).on_hover_text(tip(s)).clicked() { hit = Some(s.folder.clone()); ui.close(); } }); });
        }
    });
    hit
}
/// The page where a file keeps git off (`git::Far`): its heading, its lines (the last one says what to do), and the repo a yes is offered for (`Far::yes_to`), as the button names it.
/// `step`: the board says it, about the worktree `project` of that step, whose check waits.
pub(super) fn far_say(f: &crate::git::Far, project: &str, step: Option<&str>) -> (&'static str, Vec<String>, Option<String>) {
    if f.file.is_empty() { return ("Git can't look here right now", vec![project.into(), format!("{}. It is tried again by itself.", f.why.trim_end_matches('.'))], None); }
    let rel = |p: &str| crate::code::short_path(p, project).replace('/', "\\");
    let mut lines = vec![project.to_string(), format!("File: {}", rel(&f.file))];
    if !f.to.is_empty() { lines.push(format!("Leads to: {}", f.to)); }
    let yes = (!f.repo.is_empty()).then(|| rel(&f.repo));
    if !f.real.is_empty() { lines.push(format!("Real folder: {}", rel(&f.real))); }
    let why = if f.to.is_empty() { "It could send git to another PC, where Windows signs in with your account." } else { "Git would go there, and Windows would sign in with your account." };
    let (off, back) = match step { None => ("git is off in this whole project".to_string(), "git comes back"), Some(s) => (format!("the check of step {s} waits"), "the check runs") };
    lines.push(format!("{why} So {off}. {}", match &yes {
        Some(n) if !f.real.is_empty() => { let (r, l) = (rel(&f.real), rel(&f.link)); let is = if l == *n { format!("{n} is a link to {r}") } else { format!("{l} is a link, and {n} is really {r}") };
            format!("{is}: a yes counts for that folder. If it is yours and you know this place, say yes: git then goes there, and the settings in {r} can start programs on this PC. If not, take the link {l} away (only the link, not what is in it), and {back} by itself.") }
        Some(n) => format!("If {n} is yours and you know this place, say yes: git then goes there, and the settings in {n} can start programs on this PC. If not, delete {n}, and {back} by itself."),
        None => format!("Take that link away, and {back} by itself."),
    }));
    (if f.to.is_empty() { "A file here can't be checked" } else { "A file here leads to another PC" }, lines, yes.map(|n| if f.real.is_empty() { n } else { tail(&rel(&f.real)) }))
}
/// The end of a path that is too long for a button.
fn tail(p: &str) -> String { let n = p.chars().count(); if n <= 48 { p.into() } else { format!("…{}", p.chars().skip(n - 47).collect::<String>()) } }
/// Changes a commit takes out of the way of a merge or a switch. Not where git is kept out of a repo inside this one: that stops both anyway
/// (`git::stay_out`), and one git can't read stays in the list after every commit.
fn commit_first(s: &Status) -> bool { s.tracked() > 0 && s.closed.is_empty() }
/// Why the branch can't be switched now: a repo inside the project that git is kept out of, chats working in it, tracked files not committed.
fn switch_lock(st: &Status, busy_chats: usize) -> Option<String> {
    let chats = if busy_chats == 1 { "A chat is".to_string() } else { format!("{busy_chats} chats are") };
    if !st.closed.is_empty() {
        let wait = if busy_chats > 0 { format!("{chats} working in this project. Wait until {} finished. Also, ", if busy_chats == 1 { "it has" } else { "they have" }) } else { String::new() };
        return Some(format!("{wait}{} inside this project, and git could start programs named in the settings there. Switch by hand in a terminal.", crate::git::closed_are(&st.closed)));
    }
    let files = if st.tracked() == 1 { "1 file isn't".to_string() } else { format!("{} files aren't", st.tracked()) };
    match (busy_chats, st.tracked()) {
        (0, 0) => None,
        (c, 0) => Some(format!("{chats} working in this project. Switch once {} finished.", if c == 1 { "it has" } else { "they have" })),
        (0, _) => Some(format!("{files} committed. Commit first, then switch.")),
        _ => Some(format!("{chats} working in this project and {files} committed. Switch once they finish, and commit first.")),
    }
}
fn needs_something(s: &Status) -> bool { s.changed() > 0 || s.ahead > 0 || s.behind > 0 || s.gone }
/// Where the branch stands against GitHub in a few words; true = something is in the way (drawn red).
fn sync_say(st: &Status) -> (String, bool) {
    let dv = st.diverged();
    if !st.upstream { ("No remote to push to".into(), false) }
    else if st.gone { ("Branch not on the remote".into(), false) }
    else if dv && commit_first(st) { (format!("Commit first, then merge {} ↓ {} ↑", st.behind, st.ahead), true) }
    else if dv { ("Both sides have new commits".into(), true) }
    else if st.behind > 0 { (format!("{} on GitHub", plural(st.behind as usize, "new commit")), false) }
    else if st.ahead > 0 { (format!("{} not on GitHub", plural(st.ahead as usize, "commit")), false) }
    else { ("Up to date with GitHub".into(), false) }
}
/// The next step's button (label, what it runs, hover); None = nothing to do, or commit first.
fn sync_step(st: &Status) -> Option<(String, GitOp, &'static str)> {
    let dv = st.diverged();
    if !st.upstream || (dv && commit_first(st)) { None }
    else if st.gone { Some(("Push".into(), GitOp::Push, "Put this branch on the remote (never forced)")) }
    else if dv { Some((format!("Merge {} ↓ {} ↑", st.behind, st.ahead), GitOp::Merge, "Merge the remote's commits into yours (undone if they conflict), then push")) }
    else if st.behind > 0 { Some((format!("Pull {} ↓", st.behind), GitOp::Pull, "Fetch, then move the branch forward to the remote's")) }
    else if st.ahead > 0 { Some((format!("Push {} ↑", st.ahead), GitOp::Push, "Send your commits to the remote (never forced)")) }
    else { None }
}
fn plural(n: usize, one: &str) -> String { format!("{n} {one}{}", if n == 1 { "" } else { "s" }) }

/// How many files these entries of `st.files` are: a new folder counts what is in it (once that is read).
fn file_count(st: &Status, info: &HashMap<String, FileInfo>, on: &[usize]) -> usize { on.iter().map(|&i| info.get(&st.files[i]).map_or(1, |f| f.files.max(1) as usize)).sum() }

/// The changed files by the chat that touched them (`changes::group_files`). A new folder is a chat's only when the chat touched the folder
/// itself: the files a chat wrote in it have entries of their own (`git::split_folders`), the folder's entry is what else is in there.
fn groups_of(st: &Status, touched: &[&[String]]) -> Vec<crate::changes::Group> {
    // (`group_files` lowers ASCII letters only, git's list has `Ü` lowered too.)
    if touched.iter().any(|t| t.iter().any(|p| !p.is_ascii())) {
        let low: Vec<Vec<String>> = touched.iter().map(|t| t.iter().map(|p| p.to_lowercase()).collect()).collect();
        if low.iter().zip(touched).any(|(l, t)| l != t) { return groups_of(st, &low.iter().map(Vec::as_slice).collect::<Vec<_>>()); }
    }
    if !st.files.iter().any(|f| f.ends_with('/')) { return crate::changes::group_files(&st.files, &st.prefix, touched); }
    let names: Vec<String> = st.files.iter().map(|f| f.trim_end_matches('/').to_string()).collect();
    crate::changes::group_files(&names, &st.prefix, touched)
}
/// Those of `paths` (see `files_to_tick`) that are only listed as part of a new folder, by the name they will get as an entry of their own.
fn in_folders(st: &Status, project: &str, paths: &[String]) -> Vec<String> {
    let rel = |p: &String| crate::code::short_path(p, project).to_lowercase();
    paths.iter().filter(|p| files_to_tick(st, project, std::slice::from_ref(*p)).is_empty()).map(rel).filter(|r| st.dirty(r)).map(|r| format!("{}{r}", st.prefix)).collect()
}

/// Which of the repo's changed files (indexes into `st.files`) are `paths`: full paths, or relative to `project`, in any case and with
/// either slash. A path outside the project matches nothing, nor does one that has no entry of its own (yet) in a new folder.
pub(super) fn files_to_tick(st: &Status, project: &str, paths: &[String]) -> Vec<usize> {
    let rel: Vec<String> = paths.iter().map(|p| crate::code::short_path(p, project).to_lowercase()).collect();
    groups_of(st, &[&rel]).into_iter().find(|g| g.chat == Some(0)).map(|g| g.files).unwrap_or_default()
}

/// Why the files a chat changed can't be committed from its feed (None = they can). `st` = the git status of the chat's project `project`,
/// `worktree` = the chat works in its own git worktree (`chat_worktree`), so its files are not the ones the Git pane shows.
pub(super) fn commit_block(st: Option<&Status>, project: &str, worktree: bool, paths: &[String]) -> Option<&'static str> {
    match st {
        _ if worktree => Some("This chat works in its own git worktree, which the Git pane doesn't show"),
        None => Some("This chat's folder is not in a git repository"),
        Some(st) if st.far.is_some() => Some("Git is off here: this folder's Git pane says why"),
        Some(st) if st.ask => Some("Git is off here until you say that you trust this folder: open its Git pane"),
        Some(st) if files_to_tick(st, project, paths).is_empty() && !in_folders(st, project, paths).is_empty() => Some("These files are in a new folder and git hasn't listed them. Try again in a moment, or tick the folder in the Git pane"),
        Some(st) if files_to_tick(st, project, paths).is_empty() => Some("Nothing to commit: none of these files has changes any more"),
        Some(_) => None,
    }
}

/// The commit a "Commit" click asks for (`on` = the ticked indexes of `st.files`): when everything git tracks is ticked, staged new files too,
/// all those changes (also renames, a merge) and the ticked untracked files; else exactly the ticked paths.
fn commit_op(msg: &str, st: &Status, on: &[usize]) -> GitOp {
    let msg = msg.trim().to_string();
    let part = |from: usize| -> (Vec<String>, Vec<String>) { let (a, b): (Vec<usize>, Vec<usize>) = (from..st.files.len()).partition(|i| on.binary_search(i).is_ok()); let names = |v: Vec<usize>| v.into_iter().map(|i| st.files[i].clone()).collect(); (names(a), names(b)) };
    if on.iter().filter(|&&i| i < st.tracked()).count() < st.tracked() { let (paths, out) = part(0); return GitOp::CommitPaths { msg, paths, out }; }
    let (new, out) = part(st.known());
    GitOp::Commit { msg, new, out }
}
/// Summary + description as one commit message.
fn full_msg(summary: &str, desc: &str) -> String { if desc.trim().is_empty() { summary.trim().to_string() } else { format!("{}\n\n{}", summary.trim(), desc.trim()) } }

/// One row of a drawn diff.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum DRow { /** a file of a commit */ File(String), /** `@@ … @@` and what follows it */ Hunk(String), Line { sign: char, old: Option<usize>, new: Option<usize>, text: String }, /** anything else git said */ Note(String) }

/// Unified diff text (`git diff` / `git show` / `git::file_diff`'s untracked form) -> rows with old and new line numbers. Pure.
pub(super) fn diff_rows(text: &str) -> Vec<DRow> {
    let mut out = vec![];
    let (mut o, mut n, mut in_hunk) = (0usize, 0usize, false);
    let num = |s: &str| s.trim_start_matches(['-', '+']).split(',').next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(0);
    for l in text.lines() {
        if let Some(rest) = l.strip_prefix("diff --git ") {
            let path = rest.rsplit_once(" b/").map_or(rest, |(_, b)| b);
            out.push(DRow::File(path.to_string())); in_hunk = false; continue;
        }
        if l.starts_with("@@") {
            let mut it = l.split_whitespace().skip(1);
            o = it.next().map_or(0, num); n = it.next().map_or(0, num); in_hunk = true;
            out.push(DRow::Hunk(l.to_string())); continue;
        }
        if !in_hunk {
            if ["index ", "--- ", "+++ ", "new file mode", "deleted file mode", "old mode", "new mode", "similarity", "rename ", "copy "].iter().any(|p| l.starts_with(p)) { continue; }
            // `file_diff`'s untracked file: "new file: x" then "+" lines, numbered from 1.
            if l.starts_with('+') && !l.starts_with("+ ") || l == "+" { in_hunk = true; o = 0; n = 1; } else { out.push(DRow::Note(l.to_string())); continue; }
        }
        if l.starts_with('\\') { continue; }
        let sign = l.chars().next().unwrap_or(' ');
        let text = l.get(1..).unwrap_or("").to_string();
        match sign {
            '+' => { out.push(DRow::Line { sign, old: None, new: (n > 0).then_some(n), text }); n += 1; }
            '-' => { out.push(DRow::Line { sign, old: (o > 0).then_some(o), new: None, text }); o += 1; }
            ' ' => { out.push(DRow::Line { sign, old: Some(o), new: Some(n), text }); o += 1; n += 1; }
            _ => { out.push(DRow::Note(l.to_string())); in_hunk = false; }
        }
    }
    out
}

/// GitHub Desktop's change mark: a small rounded square with a sign (grey = changed; amber only ever means "your turn").
fn mark_icon(p: &egui::Painter, c: egui::Pos2, m: char) {
    let col = match m { 'A' | '?' => OK, 'D' => BAD, _ => *DIM };
    let r = Rect::from_center_size(c, Vec2::splat(11.0));
    p.rect_stroke(r, 2.5, Stroke::new(1.2, col), egui::StrokeKind::Inside);
    match m {
        'A' | '?' => { p.line_segment([c - Vec2::new(2.6, 0.0), c + Vec2::new(2.6, 0.0)], Stroke::new(1.3, col)); p.line_segment([c - Vec2::new(0.0, 2.6), c + Vec2::new(0.0, 2.6)], Stroke::new(1.3, col)); }
        'D' => { p.line_segment([c - Vec2::new(2.6, 0.0), c + Vec2::new(2.6, 0.0)], Stroke::new(1.3, col)); }
        _ => { p.circle_filled(c, 1.9, col); }
    }
}
fn caret(p: &egui::Painter, c: egui::Pos2, col: Color32, up: bool) {
    let (a, b) = (4.0, 2.5);
    let pts = if up { vec![c + Vec2::new(-a, b), c + Vec2::new(a, b), c + Vec2::new(0.0, -b)] } else { vec![c + Vec2::new(-a, -b), c + Vec2::new(a, -b), c + Vec2::new(0.0, b)] };
    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
}
/// One line, cut with "…" to `w`.
pub(super) fn fit(ui: &egui::Ui, t: &str, font: egui::FontId, c: Color32, w: f32) -> Arc<egui::Galley> {
    let mut j = LayoutJob::single_section(t.to_string(), TextFormat { font_id: font, color: c, ..Default::default() });
    j.wrap = egui::text::TextWrapping { max_width: w.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.fonts_mut(|f| f.layout_job(j))
}
/// "src/world/" dim + "erosion.rs" bright, cut from the left when it doesn't fit (the name stays readable).
fn path_job(path: &str, size: f32, bright: Color32, w: f32, ui: &egui::Ui) -> Arc<egui::Galley> {
    let bare = path.trim_end_matches('/');
    let (dir, name) = bare.rsplit_once('/').map_or(("", bare), |(d, n)| (d, n));
    let name = if path.ends_with('/') { format!("{name}/") } else { name.to_string() };
    let mk = |dir: &str| { let mut j = LayoutJob::default(); let f = |c| TextFormat { font_id: egui::FontId::proportional(size), color: c, ..Default::default() }; if !dir.is_empty() { j.append(&format!("{dir}/"), 0.0, f(*DIM)); } j.append(&name, 0.0, f(bright)); ui.fonts_mut(|fo| fo.layout_job(j)) };
    let g = mk(dir);
    if g.size().x <= w || dir.is_empty() { return g; }
    let chars: Vec<char> = dir.chars().collect();
    for cut in 1..chars.len() { let d: String = std::iter::once('…').chain(chars[cut..].iter().copied()).collect(); let g = mk(&d); if g.size().x <= w { return g; } }
    fit(ui, &name, egui::FontId::proportional(size), bright, w)
}

/// What the pane suggests for summary and description: the chats whose ticked files these are (and what each did, from its recap).
fn suggest(chats: &[(String, Option<String>, usize)]) -> (String, String) {
    match chats {
        [] => (String::new(), String::new()),
        [(name, recap, _)] => (name.clone(), recap.clone().unwrap_or_default()),
        many => {
            let names: Vec<&str> = many.iter().map(|c| c.0.as_str()).collect();
            let summary = if names.len() <= 3 { names.join(", ") } else { format!("{}, {} and {} more", names[0], names[1], names.len() - 2) };
            let desc = many.iter().map(|(n, r, k)| match r.as_deref().and_then(|r| r.lines().next()) { Some(l) => format!("- {n}: {l}"), None => format!("- {n} ({})", plural(*k, "file")) }).collect::<Vec<_>>().join("\n");
            (summary, desc)
        }
    }
}

/// A header drop-down (repository, branch): its name, cut with "…" so the button stays within `max_w`, and a ▾.
fn pick_button(ui: &mut egui::Ui, text: &str, font: egui::FontId, max_w: f32, open: bool) -> egui::Response {
    let g = fit(ui, text, font, *TEXT, max_w - 34.0);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 34.0, 30.0), Sense::click());
    let hot = resp.hovered() || open;
    if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let p = ui.painter();
    p.rect(r, 7.0, *PANEL, Stroke::new(1.0, if hot { white(0.28) } else { LINE2 }), egui::StrokeKind::Inside);
    p.galley(egui::pos2(r.left() + 11.0, r.center().y - g.size().y / 2.0), g, *TEXT);
    caret(p, egui::pos2(r.right() - 12.0, r.center().y), *DIM, open);
    resp
}
/// `look::button` at a given size (the commit buttons share one row in halves); a text that doesn't fit is cut.
pub(super) fn sized_button(ui: &mut egui::Ui, text: &str, primary: bool, size: Vec2) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let hot = resp.hovered();
    if hot { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let fg = if primary { *ON_ACCENT } else { *TEXT };
    let g = fit(ui, text, if primary { semibold(13.0) } else { egui::FontId::proportional(13.0) }, fg, size.x - 12.0);
    let p = ui.painter();
    if primary { gradient_rrect(p, r, 8.0, *ACCENT, *ACCENT2); if hot { p.rect_filled(r, 8.0, white(0.10)); } }
    else { p.rect(r, 8.0, white(if hot { 0.10 } else { 0.05 }), Stroke::new(1.0, if hot { white(0.28) } else { LINE2 }), egui::StrokeKind::Inside); }
    p.galley(r.center() - g.size() / 2.0, g, fg);
    resp
}
/// ▸ closed, ▾ open.
fn caret_side(p: &egui::Painter, c: egui::Pos2, col: Color32, open: bool) {
    if open { return caret(p, c, col, false); }
    let (a, b) = (4.0, 2.5);
    p.add(egui::Shape::convex_polygon(vec![c + Vec2::new(-b, -a), c + Vec2::new(-b, a), c + Vec2::new(b, 0.0)], col, Stroke::NONE));
}

const MORE_TIP: &str = "Merge, fetch, undo";
/// From this pane width the pickers, sync text and buttons fit in the pane's header row.
const HEAD_ROW_W: f32 = 720.0;
/// From this pane width the picked file's diff shows beside the list, which is then `LIST_W` wide.
const SPLIT_W: f32 = 800.0;
const LIST_W: f32 = 430.0;
const FILE_H: f32 = 28.0;
/// Tallest a dropped-open diff gets (it scrolls inside).
const DIFF_BOX_H: f32 = 420.0;
/// Pushed commits History shows before "N older".
const OLDER_SHOWN: usize = 12;
const ROW: f32 = 19.0;

/// The merge card under the Git pane's header: "Merge [from ▾] into [into ▾] ⇄", what goes in (commits, conflicts, read on a thread),
/// where it happens, then Cancel / Merge / Merge and push. Some(op) = a merge was asked for. `lock` = why the project folder can't move
/// (only matters when `into` is the current branch: that merge happens right in the folder).
#[allow(clippy::too_many_arguments)]
fn merge_card(ui: &mut egui::Ui, me: &mut Ui, demo: bool, project: &str, st: &Status, branches: &[crate::git::Branch], from: &str, into: &str, lock: Option<&str>, idle: bool, salt: egui::Id) -> Option<GitOp> {
    let mut out = None;
    egui::Frame::new().fill(*PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(8).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let (mut f, mut i) = (from.to_string(), into.to_string());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("Merge").font(semibold(13.0)).color(TEXT));
            egui::ComboBox::from_id_salt(salt.with("merge_from")).selected_text(RichText::new(&f).size(12.5)).width(110.0).show_ui(ui, |ui| {
                for b in branches.iter().filter(|b| b.name != i) { ui.selectable_value(&mut f, b.name.clone(), RichText::new(&b.name).size(12.5)); }
            });
            ui.label(RichText::new("into").size(12.5).color(DIM));
            egui::ComboBox::from_id_salt(salt.with("merge_into")).selected_text(RichText::new(&i).size(12.5)).width(110.0).show_ui(ui, |ui| {
                for b in branches.iter().filter(|b| !b.remote && b.name != f) { ui.selectable_value(&mut i, b.name.clone(), RichText::new(&b.name).size(12.5)); }
            });
            let can_swap = branches.iter().any(|b| b.name == f && !b.remote);
            if ui.add_enabled(can_swap, egui::Button::new(RichText::new("⇄").size(13.0)).frame(false)).on_hover_text("Swap: merge the other way").on_disabled_hover_text("A branch that is only on GitHub can't be merged into").clicked() { std::mem::swap(&mut f, &mut i); }
        });
        if f != from || i != into { me.git.merge = Some((project.to_string(), f.clone(), i.clone())); }
        ui.add_space(8.0);
        let pv: Option<Arc<Result<crate::git::MergePreview, String>>> = if f.is_empty() || i.is_empty() || f == i { None }
            else if demo { Some(Arc::new(Ok(crate::ui::demo::demo_git_preview()))) } else { me.b.git_merge_preview(project, &f, &i, st) };
        let here = i == st.branch;
        let mut ok = false;
        match pv.as_deref() {
            _ if f.is_empty() || i.is_empty() || f == i => { ui.label(RichText::new("Pick two different branches.").size(12.5).color(DIM)); }
            None => { ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("Checking what goes in…").size(12.5).color(DIM)); }); }
            Some(Err(e)) => { ui.label(RichText::new(format!("git: {e}")).size(12.0).color(BAD)); }
            Some(Ok(p)) if p.count == 0 => { ui.label(RichText::new(format!("Nothing to merge: {i} already has everything in {f}.")).size(12.5).color(DIM)); }
            Some(Ok(p)) => {
                let n = plural(p.count, "commit");
                match &p.conflicts {
                    Some(c) if !c.is_empty() => { ui.label(RichText::new(format!("{n} would go in, but {} would conflict: {}", plural(c.len(), "file"), c.iter().take(4).cloned().collect::<Vec<_>>().join(", "))).size(12.5).color(BAD)); }
                    Some(_) => { ui.label(RichText::new(format!("✓ {n} go in · no conflicts")).size(12.5).color(OK)); ok = true; }
                    None => { ui.label(RichText::new(format!("{n} go in (git can't check conflicts first; a conflict undoes it)")).size(12.5).color(DIM)); ok = true; }
                }
                ui.add_space(4.0);
                for s in &p.subjects { ui.add(egui::Label::new(RichText::new(format!("•  {s}")).size(12.0).color(DIM)).truncate()); }
                if p.count > p.subjects.len() { ui.label(RichText::new(format!("   and {} more", p.count - p.subjects.len())).size(11.5).color(DIM2)); }
            }
        }
        ui.add_space(8.0);
        let note = if here { format!("Merges right here in the project folder, on {i}. A conflict undoes it.") } else { format!("Done in a side copy (git worktree): you stay on {}, and the files your chats are editing don't move. A conflict undoes it.", st.branch) };
        ui.label(RichText::new(note).size(11.5).color(DIM2));
        let blocked = if here { lock } else { None };
        if let Some(why) = blocked { ui.label(RichText::new(why.replace("Switch", "Merge")).size(11.5).color(TEXT)); }
        ui.add_space(8.0);
        let can = ok && idle && blocked.is_none();
        let pushable = branches.iter().any(|b| b.name == i && b.upstream);
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
            if pushable && ui.add_enabled_ui(can, |ui| button(ui, "Merge and push", Btn::Primary, true).on_hover_text(format!("Merge, then send {i} to GitHub (never forced)"))).inner.clicked() { out = Some(GitOp::MergeInto { from: f.clone(), into: i.clone(), push: true }); }
            if ui.add_enabled_ui(can, |ui| button(ui, "Merge", if pushable { Btn::Normal } else { Btn::Primary }, true)).inner.clicked() { out = Some(GitOp::MergeInto { from: f.clone(), into: i.clone(), push: false }); }
            if button(ui, "Cancel", Btn::Ghost, true).clicked() { me.git.merge = None; }
        });
    });
    out
}

impl Ui {
    /// The project a Git pane shows: `p` when it is a repo, else the first repo that needs something, else the first repo.
    pub(super) fn git_project(&self, snap: &Snapshot, p: &str) -> String {
        if !p.is_empty() && snap.git.contains_key(p) { return p.to_string(); }
        let first = |f: &dyn Fn(&Status) -> bool| snap.projects.iter().find(|x| snap.git.get(&x.path).is_some_and(f)).map(|x| x.path.clone());
        if matches!(self.demo.as_deref(), Some("git-ask" | "git-far")) { return first(&|s| s.ask).unwrap_or_default(); }
        first(&needs_something).or_else(|| first(&|_| true)).unwrap_or_else(|| p.to_string())
    }

    /// Open the Git pane's Changes on `project` with only `paths` ticked (as "only these" does). Does nothing when none of them is changed any more.
    pub(super) fn git_commit_files(&mut self, project: &str, st: &Status, paths: &[String]) {
        let on = files_to_tick(st, project, paths);
        if on.is_empty() { return; }
        for (i, f) in st.files.iter().enumerate() { self.git.tick(project, f, on.contains(&i)); }
        self.git.listed.remove(project);
        self.git.awaited.retain(|a| a.0 != project);
        self.git.awaited.extend(in_folders(st, project, paths).into_iter().map(|f| (project.to_string(), f, Instant::now())));
        self.git.history = false;
        self.select(Sel::Git(project.to_string()));
    }

    pub(super) fn git_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str) {
        let project = self.git_project(snap, project);
        let demo = self.demo.as_deref().is_some_and(|d| d.starts_with("git"));
        if self.demo.as_deref() == Some("git-history") && self.git.commit.is_none() { self.git.history = true; self.git.commit = Some((project.clone(), "demo0".into())); }
        let pane_w = ui.available_width();
        let Some(st) = snap.git.get(&project).cloned() else {
            self.pane_head(ui, "Git", |_, _| {});
            ui.add_space(24.0);
            ui.vertical_centered(|ui| { ui.label(RichText::new("This project is not in a git repository.").size(13.0).color(DIM)); });
            return;
        };
        if !demo { ui.ctx().request_repaint_after(Duration::from_secs(3)); self.b.git_watch(&project); }
        if st.ask { self.pane_head(ui, "Git", |_, _| {}); return self.git_trust(ui, &project, &st); }
        let now = now_ms();
        let busy = if demo { (self.demo.as_deref() == Some("git-busy")).then(|| crate::backend::busy_say("Pushing…", Duration::from_secs(60))) } else { self.b.git_busy(&project) };
        let drawn = self.git.committing.is_none() || busy.is_some() || self.b.git_drawn(&project, &st);
        let busy = if self.git.commit_step(busy.is_some(), drawn, &st.files) { Some("Committing…") } else { busy };
        let idle = busy.is_none();
        let name = snap.projects.iter().find(|p| p.path == project).map(|p| p.name.clone()).unwrap_or_default();

        // What git says about each file (marks, line counts), and the branch's last commits: the last reads, refreshed on threads.
        let detail = if demo { None } else { self.b.git_detail(&project, &st) };
        let demo_info = if demo { crate::ui::demo::demo_git_info(&st.files) } else { HashMap::new() };
        let info: &HashMap<String, FileInfo> = match &detail { Some(d) => &d.info, None => &demo_info };
        let log: Option<Arc<Vec<Commit>>> = if demo { Some(Arc::new(crate::ui::demo::demo_git_log(now))) } else { self.b.git_log(&project, &st) };

        // Files by the chat that touched them; the newest chat first. Chats in their own worktree changed another checkout.
        let mut chats: Vec<(&SessionView, &[String])> = snap.sessions.iter()
            .filter(|s| project_key(&snap.projects, &s.cwd).as_deref() == Some(project.as_str()) && chat_worktree(&project, &s.cwd, s.board_step).is_none())
            .filter_map(|s| snap.changes.get(&s.session_id).map(|c| (s, c.touched.as_slice()))).collect();
        chats.sort_by(|a, b| b.0.last_ts.partial_cmp(&a.0.last_ts).unwrap_or(std::cmp::Ordering::Equal));
        let touched: Vec<&[String]> = chats.iter().map(|c| c.1).collect();
        let groups = groups_of(&st, &touched);
        let chat_name = |ci: usize| { let s = chats[ci].0; if s.name.trim().is_empty() { "Untitled chat".to_string() } else { s.name.clone() } };
        let working = |ci: usize| chats[ci].0.level == Level::Busy;

        // Keep the tick set to files that are still changed, and the pick on one of them.
        if let Some(new) = self.b.git_undone_take(&project) { self.git.awaited.extend(new.into_iter().map(|f| (project.clone(), f, Instant::now()))); }
        if busy == Some("Committing…") || self.b.git_commits(&project) { let pfx = tkey(&project, ""); for (_, at) in self.git.spent.iter_mut().filter(|(k, _)| k.starts_with(&pfx)) { *at = Instant::now(); } }
        self.git.follow(&project, &st);
        if !self.git.pick.as_ref().is_some_and(|(p, f)| *p == project && st.files.contains(f)) { self.git.pick = None; }
        if self.git.commit.as_ref().is_some_and(|(p, sha)| *p != project || log.as_ref().is_some_and(|l| !l.iter().any(|c| c.sha == *sha))) { self.git.commit = None; }
        let ticked: Vec<usize> = (0..st.files.len()).filter(|&i| self.git.on(&project, &st, i)).collect();
        let new_out = new_left_out(&st, &ticked);

        // The chats behind the ticked files: they fill summary and description while the boxes still hold what the pane put there.
        let mut from: Vec<(String, Option<String>, usize)> = vec![];
        let mut still: Vec<(String, usize)> = vec![];
        for g in &groups {
            let Some(ci) = g.chat else { continue };
            let on: Vec<usize> = g.files.iter().copied().filter(|&i| self.git.on(&project, &st, i)).collect();
            if on.is_empty() { continue; }
            let k = file_count(&st, info, &on);
            from.push((chat_name(ci), chats[ci].0.recap.clone(), k));
            if working(ci) { still.push((chat_name(ci), k)); }
        }
        let sug = suggest(&from);
        let untouched = (self.git.msg.is_empty() && self.git.desc.is_empty()) || self.git.auto.as_ref().is_some_and(|(m, d)| *m == self.git.msg && *d == self.git.desc);
        if untouched && self.git.committing.is_none() && self.git.draft_from.is_none() { self.git.msg = sug.0.clone(); self.git.desc = sug.1.clone(); self.git.auto = Some(sug.clone()); }
        let auto_on = self.git.auto.as_ref().is_some_and(|(m, d)| *m == self.git.msg && *d == self.git.desc && !m.is_empty());

        // Branches (menu + merge card), and why switching is locked: chats working in the project folder, tracked files not committed.
        let branches: Arc<Vec<crate::git::Branch>> = if demo { Arc::new(crate::ui::demo::demo_git_branches(now)) } else { self.b.git_branches(&project, &st).unwrap_or_default() };
        if self.demo.as_deref() == Some("git-merge") && self.git.merge.is_none() { self.git.merge = Some((project.clone(), "master".into(), "release".into())); }
        let busy_chats = snap.sessions.iter().filter(|s| s.level == Level::Busy && project_key(&snap.projects, &s.cwd).as_deref() == Some(project.as_str()) && chat_worktree(&project, &s.cwd, s.board_step).is_none()).count();
        let lock = switch_lock(&st, busy_chats);
        let mut op: Option<GitOp> = None;
        let mut go: Option<String> = None;
        let msg_ok = !self.git.msg.trim().is_empty();
        let salt = ui.scope_id().with(("git", &project));

        // Where the branch stands against GitHub in a few words, and the next step's button when there is one (Pull / Push / Merge; Fetch is in •••).
        let dv = st.diverged();
        let (sync_txt, sync_col): (String, Color32) = match busy { Some(b) => (b.to_string(), *DIM), None => { let (t, bad) = sync_say(&st); (t, if bad { BAD } else { *DIM }) } };
        let checked = if st.upstream && busy.is_none() { format!(", checked {}", crate::git::ago(now, st.fetched)) } else { String::new() };
        let sync = if idle { sync_step(&st) } else { None };
        // `long`: with when GitHub was last asked. A conflict comes first; what doesn't fit is cut and in the hover.
        let sync_line = |ui: &mut egui::Ui, long: bool| {
            let mut j = LayoutJob::default();
            let f = |c| TextFormat { font_id: egui::FontId::proportional(12.5), color: c, ..Default::default() };
            if st.conflicts > 0 { j.append(&format!("{} with conflicts, ", plural(st.conflicts as usize, "file")), 0.0, f(BAD)); }
            j.append(&sync_txt, 0.0, f(sync_col));
            if long { j.append(&checked, 0.0, f(*DIM)); }
            let mut tip = format!("{sync_txt}{checked}");
            if dv && commit_first(&st) { tip += "\nBoth sides have new commits: commit your changes, then merge the remote's in"; }
            ui.add(egui::Label::new(j).truncate().selectable(false)).on_hover_text(tip);
        };

        let undo_ok = !st.gone && log.as_ref().and_then(|l| l.first()).is_some_and(|c| !c.pushed && c.parents == 1);
        let me = &mut *self;

        // •••: the actions you need now and then. A narrow pane has them in its own ••• (`pane_head_menu`), else Git's bar has the button.
        let more = |me: &mut Ui, ui: &mut egui::Ui, op: &mut Option<GitOp>| {
            ui.set_min_width(230.0);
            // (menus are justified: a row fills the width by itself)
            let item = |ui: &mut egui::Ui, t: &str, on: bool, tip: &str| ui.add_enabled(on, egui::Button::new(t).min_size(Vec2::new(0.0, 30.0))).on_hover_text(tip).on_disabled_hover_text(tip).clicked();
            let mtip = if branches.len() < 2 { "This repository has only one branch" } else { "Merge one branch into another (you pick both)" };
            if item(ui, "Merge…", branches.len() >= 2, mtip) {
                let others: Vec<&crate::git::Branch> = branches.iter().filter(|b| !b.remote && !b.current).collect();
                let into = others.iter().find(|b| matches!(b.name.as_str(), "main" | "master" | "develop")).or(others.first()).map(|b| b.name.clone());
                me.git.merge = Some(match into { Some(i) => (project.clone(), st.branch.clone(), i), None => (project.clone(), branches.iter().find(|b| b.remote).map(|b| b.name.clone()).unwrap_or_default(), st.branch.clone()) });
                ui.close();
            }
            let ftip = if st.upstream { "Ask GitHub what's new (changes nothing here)" } else { "This branch tracks no remote branch: nothing to fetch" };
            if item(ui, "Fetch", st.upstream && idle, ftip) { *op = Some(GitOp::Fetch); ui.close(); }
            ui.separator();
            if item(ui, "Undo last commit", undo_ok && idle, if undo_ok { "Undo the newest commit and put its changes back in the list" } else if st.gone { "Can't tell whether the newest commit was pushed: the branch is not on the remote" } else { "Only the newest commit, while it isn't pushed (and not a merge)" }) { *op = Some(GitOp::Undo); ui.close(); }
        };

        // ---- top: repository ▾ · branch ▾ · sync text · its button · ••• (Merge…, Fetch, Undo): in the pane's header row (`wide`), else a row of its own
        // (`dots`: with the •••, when the pane's own menu didn't take its rows).
        let bar = |me: &mut Ui, ui: &mut egui::Ui, wide: bool, dots: bool, op: &mut Option<GitOp>, go: &mut Option<String>| {
            // The header row wraps, and there `available_width` is the whole row: take what is left of it.
            let w = if wide { ui.max_rect().right() - ui.cursor().left() - 1.0 } else { ui.available_width() };
            ui.allocate_ui_with_layout(Vec2::new(w, 30.0), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if dots { let mr = button(ui, "•••", Btn::Ghost, true).on_hover_text(MORE_TIP); egui::Popup::menu(&mr).id(salt.with("more")).show(|ui| more(me, ui, op)); }
                if let Some((label, act, tip)) = &sync {
                    let tw = ui.painter().layout_no_wrap(label.clone(), egui::FontId::proportional(13.0), *TEXT).size().x;
                    if sized_button(ui, label, false, Vec2::new(tw + 26.0, 30.0)).on_hover_text(*tip).clicked() { *op = Some(act.clone()); }
                }
                if !idle { ui.spinner(); }
                if (demo && !idle || me.b.git_can_stop(&project)) && sized_button(ui, "Stop", false, Vec2::new(60.0, 30.0)).on_hover_text("Stop this push, with a git hook or a sign-in it waits for. Your commits stay").clicked() && !demo { me.b.git_stop_push(&project); }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    // The two pickers share what is left; in the header row they leave room for the sync text.
                    let room = ui.available_width() - if wide { 150.0 } else { 0.0 };
                    // Repository: the drop-down lists every repo with what it needs.
                    let rid = salt.with("repo");
                    let rr = pick_button(ui, &name, semibold(13.0), room / 2.0 - 4.0, egui::Popup::is_id_open(ui.ctx(), rid));
                    egui::Popup::menu(&rr).id(rid).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        ui.set_min_width(260.0);
                        ui.label(RichText::new("Repositories").size(11.0).color(DIM));
                        for x in &snap.projects {
                            let Some(g) = snap.git.get(&x.path) else { continue };
                            let mut job = LayoutJob::default();
                            let f = |c: Color32, size: f32| TextFormat { font_id: egui::FontId::proportional(size), color: c, ..Default::default() };
                            job.append(&x.name, 0.0, f(*TEXT, 13.0));
                            if g.changed() > 0 { job.append(&format!("   {}", plural(g.changed(), "file")), 0.0, f(*DIM, 11.5)); }
                            if g.ahead > 0 { job.append(&format!("   ↑{}", g.ahead), 0.0, f(GIT_PUSH, 11.5)); }
                            if g.behind > 0 { job.append(&format!("   ↓{}", g.behind), 0.0, f(GIT_PULL, 11.5)); }
                            if ui.add(egui::Button::new(job).selected(x.path == project).min_size(Vec2::new(ui.available_width(), 26.0))).clicked() { *go = Some(x.path.clone()); ui.close(); }
                        }
                    });
                    let rw = rr.rect.width();
                    rr.on_hover_text(format!("{name}: click to pick another repository"));
                    // Branch: a drop-down to switch or start a branch. Switching is locked while chats work here or tracked files aren't committed
                    // (it would move the files under them); a new branch keeps everything as it is, so it is always offered.
                    let bid = salt.with("branch");
                    let br = pick_button(ui, &st.branch, egui::FontId::proportional(13.0), room - rw - 8.0, egui::Popup::is_id_open(ui.ctx(), bid));
                    egui::Popup::menu(&br).id(bid).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        ui.set_min_width(300.0); ui.set_max_width(380.0);
                        if let Some(why) = &lock {
                            egui::Frame::new().fill(*PANEL2).stroke(Stroke::new(1.0, LINE2)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(why).size(12.0).color(TEXT));
                            });
                            ui.add_space(4.0);
                        }
                        let q = ui.add(egui::TextEdit::singleline(&mut me.git.branch_q).hint_text("Find or make a branch…").desired_width(f32::INFINITY));
                        let enter = q.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let ql = me.git.branch_q.trim().to_lowercase();
                        let hits: Vec<&crate::git::Branch> = branches.iter().filter(|b| ql.is_empty() || b.name.to_lowercase().contains(&ql)).collect();
                        let mut pick: Option<(String, bool)> = None;
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for remote in [false, true] {
                                let part: Vec<&&crate::git::Branch> = hits.iter().filter(|b| b.remote == remote).collect();
                                if part.is_empty() { continue; }
                                ui.add_space(4.0);
                                ui.label(RichText::new(if remote { "ONLY ON GITHUB" } else { "ON THIS PC" }).size(10.5).color(DIM2));
                                for b in part {
                                    let mut job = LayoutJob::default();
                                    let f = |c: Color32, size: f32| TextFormat { font_id: egui::FontId::proportional(size), color: c, ..Default::default() };
                                    job.append(if b.current { "✓  " } else { "    " }, 0.0, f(OK, 13.0));
                                    job.append(&b.name, 0.0, f(*TEXT, 13.0));
                                    job.append(&format!("   {}", crate::git::ago(now, b.at)), 0.0, f(*DIM2, 11.0));
                                    let tip = if b.current { "The branch the project is on" } else if remote { "Make a local branch of it and switch to it" } else { "Switch the project to this branch" };
                                    let r = ui.add_enabled(b.current || lock.is_none(), egui::Button::new(job).selected(b.current).min_size(Vec2::new(ui.available_width(), 26.0))).on_hover_text(tip);
                                    if r.clicked() && !b.current { pick = Some((b.name.clone(), b.remote)); }
                                }
                            }
                        });
                        ui.separator();
                        let name = me.git.branch_q.trim().to_string();
                        let exists = branches.iter().any(|b| b.name == name || (b.remote && b.name.split_once('/').is_some_and(|x| x.1 == name)));
                        if !name.is_empty() && !exists {
                            if ui.add_enabled(idle, egui::Button::new(RichText::new(format!("+  New branch \"{name}\" from {}", st.branch)).size(12.5)).min_size(Vec2::new(ui.available_width(), 26.0))).on_hover_text("Start a branch at the current commit and switch to it; changes that aren't committed stay as they are").clicked() || (enter && idle) { *op = Some(GitOp::NewBranch(name.clone())); me.git.branch_q.clear(); ui.close(); }
                        } else {
                            ui.label(RichText::new(format!("Type a new name above to start a branch from {}", st.branch)).size(11.5).color(DIM2));
                            if enter && lock.is_none() && idle && let [only] = hits.as_slice() && !only.current { pick = Some((only.name.clone(), only.remote)); }
                        }
                        if let Some((n, remote)) = pick && idle { *op = Some(GitOp::Switch(n, remote)); me.git.branch_q.clear(); ui.close(); }
                    });
                    br.on_hover_text(format!("{}, the branch the project is on{}: click to switch or start one", st.branch, if st.upstream { "" } else { " (it tracks no remote branch)" }));
                    if wide { ui.add_space(4.0); sync_line(ui, true); }
                });
            });
        };
        let wide = pane_w >= HEAD_ROW_W;
        let mut picked: Option<GitOp> = None;
        let folded = me.pane_head_menu(ui, "Git", |me, ui| if wide { bar(me, ui, true, true, &mut op, &mut go); }, Some((MORE_TIP, &mut |me, ui| more(me, ui, &mut picked))));
        op = picked.or(op);

        // The merge card and the Changes / History tabs (with the sync text when the header has no room for it).
        egui::Panel::top(salt.with("head")).show_separator_line(true).frame(egui::Frame::new().inner_margin(Margin { left: 12, right: 12, top: 2, bottom: 0 })).show(ui, |ui| {
            if !wide { bar(me, ui, false, !folded, &mut op, &mut go); ui.add_space(2.0); }
            if let Some((_, from, into)) = me.git.merge.clone().filter(|m| m.0 == project) {
                ui.add_space(6.0);
                if let Some(m) = merge_card(ui, me, demo, &project, &st, &branches, &from, &into, lock.as_deref(), idle, salt) { op = Some(m); me.git.merge = None; }
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                for (h, t) in [(false, "Changes"), (true, "History")] {
                    let on = me.git.history == h;
                    let mut j = LayoutJob::default();
                    let f = |c| TextFormat { font_id: egui::FontId::proportional(13.0), color: c, ..Default::default() };
                    j.append(t, 0.0, f(if on { *TEXT } else { *DIM }));
                    if !h && !st.files.is_empty() { j.append(&st.files.len().to_string(), 6.0, f(*DIM)); }
                    let r = ui.add(egui::Button::new(j).frame(false).min_size(Vec2::new(0.0, 32.0)));
                    if on { ui.painter().hline(r.rect.x_range(), r.rect.bottom() + 1.0, Stroke::new(2.0, *TEXT)); }
                    if r.clicked() { me.git.history = h; }
                }
                if !wide { ui.with_layout(Layout::right_to_left(Align::Center), |ui| sync_line(ui, false)); }
            });
        });

        // ---- History, or nothing to commit, or the changed files.
        if me.git.history || st.files.is_empty() {
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
                if me.git.history { me.git_history(ui, &project, &st, log.as_deref(), demo, now, idle, undo_ok, &mut op, salt); } else { me.git_nothing(ui, snap, &project, &st, now, &mut op, &chats); }
            });
            return self.git_apply(&project, &st, demo, op, go);
        }

        // Changes: the list and the commit box; from `SPLIT_W` they are the left column and the picked file's diff (else the first file's) fills the rest.
        let split = pane_w >= SPLIT_W;
        let side: Option<String> = split.then(|| {
            let valid = |p: &Option<(String, String)>| p.as_ref().filter(|(p, f)| *p == project && st.files.contains(f)).map(|x| x.1.clone());
            valid(&me.git.pick).or_else(|| valid(&me.git.auto_pick)).or_else(|| {
                let f = groups.iter().flat_map(|g| &g.files).next().map(|&i| st.files[i].clone())?;
                me.git.auto_pick = Some((project.clone(), f.clone()));
                Some(f)
            })
        }).flatten();
        let mut changes = |me: &mut Ui, ui: &mut egui::Ui| {
            // The commit box, always on screen.
            let n = ticked.len();
            let push_too = st.upstream && st.behind == 0;
            egui::Panel::bottom(salt.with("commit")).show_separator_line(true).frame(egui::Frame::new().inner_margin(Margin::symmetric(12, 10))).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                let w = ui.available_width();
                // A chat still working on files you're about to commit: say so before the click, not after.
                if !still.is_empty() {
                    let t = match still.as_slice() { [(c, _)] => format!("{c} is still working; its files may change."), many => format!("{} chats are still working; their files may change.", many.len()) };
                    let who = still.iter().map(|(c, k)| format!("{c} ({})", plural(*k, "file"))).collect::<Vec<_>>().join(", ");
                    ui.add(egui::Label::new(RichText::new(t).size(12.0).color(DIM)).truncate().selectable(false)).on_hover_text(format!("{who}\nThey may change these files again after you commit. Untick them or wait until they finish"));
                }
                if let Some(t) = closed_say(&st) { ui.add(egui::Label::new(RichText::new(&t).size(12.0).color(DIM)).truncate().selectable(false)).on_hover_text(&t); }
                if let Some(f) = trust_buttons(ui, &project, &st) { me.trust(&project, &f); }
                if let Some(t) = &new_out {
                    ui.add(egui::Label::new(RichText::new(t).size(12.0).color(DIM)).truncate().selectable(false)).on_hover_text("New files are only committed when you tick them, also when git add already ran on them. Ticking a new folder takes everything in it");
                }
                // The summary, with "Draft" inside the box: a summary written from the ticked files' diff (one small call on the API key); only offered when the helpers are on.
                let frame = egui::Frame::new().fill(*PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(8);
                let r = frame.inner_margin(Margin { left: 10, right: 4, top: 3, bottom: 3 }).show(ui, |ui| {
                    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), |ui| {
                        if demo || me.b.extras_flag.load(std::sync::atomic::Ordering::Relaxed) {
                            let drafting = me.b.git_draft_busy(&project);
                            if let Some(d) = me.b.git_draft_take(&project) {
                                if me.git.draft_from.take().is_some_and(|was| was == me.git.msg) { me.git.msg = d; me.git.auto = None; } else { me.b.toast(format!("Draft (not put in, you typed meanwhile): {d}"), false); }
                            }
                            if drafting { ui.ctx().request_repaint_after(Duration::from_millis(300)); }
                            if ui.add_enabled_ui(idle && n > 0 && !drafting, |ui| button(ui, if drafting { "Drafting…" } else { "Draft" }, Btn::Ghost, true).on_hover_text("Write the summary from the ticked files' changes (one small call on your API key). You can edit it before committing").on_disabled_hover_text(if n == 0 { "Tick at least one file" } else { "One moment" })).inner.clicked() {
                                me.git.draft_from = Some(me.git.msg.clone());
                                me.b.git_draft(&project, ticked.iter().map(|&i| st.files[i].clone()).collect(), st.files.clone());
                            }
                        }
                        // A fixed id: Draft coming or going must not take the focus out of the box.
                        ui.add_enabled(idle, egui::TextEdit::singleline(&mut me.git.msg).id(salt.with("summary")).hint_text("Summary (required)").font(egui::FontId::proportional(13.0)).frame(egui::Frame::NONE).desired_width(f32::INFINITY))
                    }).inner
                }).inner;
                if r.changed() { me.git.auto = None; }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let dl = if me.git.show_desc { "− Description" } else if me.git.desc.trim().is_empty() { "+ Description" } else { "+ Description (filled in)" };
                if ui.add(egui::Button::new(RichText::new(dl).size(12.5).color(DIM)).frame(false).min_size(Vec2::new(0.0, 26.0))).on_hover_text(if auto_on { "Drafted from the chats; edit freely" } else { "A longer message under the summary" }).clicked() { me.git.show_desc = !me.git.show_desc; }
                if me.git.show_desc {
                    let d = ui.add_enabled(idle, egui::TextEdit::multiline(&mut me.git.desc).hint_text("Description").desired_rows(3).font(egui::FontId::proportional(12.5)).frame(frame.inner_margin(Margin::symmetric(10, 6))).desired_width(w));
                    if d.changed() { me.git.auto = None; }
                }
                let ok = idle && n > 0 && msg_ok;
                let why = if n == 0 { "Tick at least one file" } else if !idle { "One moment" } else { "Type a summary first" };
                // Commit | Commit and push: one row in halves, so they can't run into each other or anything else.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let size = Vec2::new(if push_too { ((w - 8.0) / 2.0).floor() } else { w }, 34.0);
                    if ui.add_enabled_ui(ok, |ui| sized_button(ui, &format!("Commit {}", plural(file_count(&st, info, &ticked), "file")), !push_too, size).on_hover_text(format!("Commit the ticked files to {}; the rest stays as it is", st.branch)).on_disabled_hover_text(why)).inner.clicked() {
                        op = Some(commit_op(&full_msg(&me.git.msg, &me.git.desc), &st, &ticked));
                    }
                    if push_too && ui.add_enabled_ui(ok, |ui| sized_button(ui, "Commit and push", true, size).on_hover_text(format!("Commit the ticked files to {}, then send it to GitHub (never forced)", st.branch)).on_disabled_hover_text(why)).inner.clicked() {
                        op = Some(GitOp::CommitPush(Box::new(commit_op(&full_msg(&me.git.msg, &me.git.desc), &st, &ticked))));
                    }
                });
                if enter && ok { op = Some(commit_op(&full_msg(&me.git.msg, &me.git.desc), &st, &ticked)); }
            });
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| { egui::ScrollArea::vertical().id_salt(salt.with("check")).auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 12 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let n = ticked.len();
                    let w = ui.available_width();
                    let mut all = n == st.files.len();
                    ui.horizontal(|ui| { let all_label = if all { "All ticked" } else { "Tick all" }; if ui.checkbox(&mut all, RichText::new(all_label).size(12.0).color(DIM)).on_hover_text("Tick or untick every file").changed() {
                        for f in &st.files { me.git.tick(&project, f, all); }
                    } });
                    ui.add_space(4.0);
                            for g in &groups {
                                let busy_chat = g.chat.is_some_and(working);
                                // The chat's row: its tick ticks all its files.
                                let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::hover());
                                let gt = g.files.iter().filter(|&&i| me.git.on(&project, &st, i)).count();
                                let mut gon = gt == g.files.len();
                                let cb = Rect::from_min_size(r.min, Vec2::new(22.0, r.height()));
                                if ui.put(cb, egui::Checkbox::without_text(&mut gon)).on_hover_text("Tick or untick this chat's files").changed() {
                                    for &i in &g.files { me.git.tick(&project, &st.files[i], gon); }
                                }
                                let p = ui.painter();
                                let x = cb.right() + 4.0;
                                let cnt = p.layout_no_wrap(plural(file_count(&st, info, &g.files), "file") + if busy_chat { ", still working" } else { "" }, egui::FontId::proportional(12.0), *DIM);
                                let title = g.chat.map_or("Not from a chat".to_string(), chat_name);
                                // The name gives way first: "4 files, still working" and "only these" keep their room.
                                let tg = fit(ui, &title, semibold(13.0), *TEXT, (r.right() - x - cnt.size().x - 8.0 - 78.0).max(60.0));
                                let tw = tg.size().x;
                                p.galley(egui::pos2(x, r.center().y - tg.size().y / 2.0), tg, *TEXT);
                                p.galley(egui::pos2(x + tw + 8.0, r.center().y - cnt.size().y / 2.0), cnt, *DIM);
                                // "only these" ticks just this group.
                                let only_r = Rect::from_min_max(egui::pos2(r.right() - 74.0, r.top()), r.max);
                                if g.files.len() < st.files.len() && (resp.hovered() || ui.rect_contains_pointer(only_r)) {
                                    let o = ui.interact(only_r, salt.with(("only", g.chat)), Sense::click());
                                    ui.painter().text(egui::pos2(r.right() - 4.0, r.center().y), egui::Align2::RIGHT_CENTER, "only these", egui::FontId::proportional(11.5), if o.hovered() { *ACCENT2 } else { *DIM });
                                    if o.on_hover_text("Tick only this chat's files (the summary follows)").clicked() {
                                        for (i, f) in st.files.iter().enumerate() { me.git.tick(&project, f, g.files.contains(&i)); }
                                    }
                                }
                                for &i in &g.files {
                                    let f = &st.files[i];
                                    let fi = info.get(f).cloned().unwrap_or(FileInfo { mark: '?', ..Default::default() });
                                    let open = if split { side.as_ref() == Some(f) } else { me.git.pick.as_ref().is_some_and(|(p, x)| *p == project && x == f) };
                                    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, FILE_H), Sense::click());
                                    let row = Rect::from_min_max(egui::pos2(r.left() + 22.0, r.top()), r.max);
                                    if open { ui.painter().rect_filled(row, 5.0, PANEL2); } else if resp.hovered() { ui.painter().rect_filled(row, 5.0, PANEL); }
                                    let mut on = me.git.on(&project, &st, i);
                                    let cb = Rect::from_min_size(egui::pos2(row.left() + 4.0, r.top()), Vec2::new(22.0, FILE_H));
                                    if ui.put(cb, egui::Checkbox::without_text(&mut on)).changed() { me.git.tick(&project, f, on); }
                                    mark_icon(ui.painter(), egui::pos2(cb.right() + 9.0, r.center().y), fi.mark);
                                    let x = cb.right() + 22.0;
                                    // Right: +n −n in two columns ("new" for a file git doesn't know yet), then the ▸ when the diff opens under the row.
                                    let xr = r.right() - if split { 8.0 } else { 24.0 };
                                    let mut left = xr;
                                    if fi.add + fi.del > 0 {
                                        let mono = egui::FontId::monospace(11.5);
                                        let d = ui.painter().text(egui::pos2(xr, r.center().y), egui::Align2::RIGHT_CENTER, format!("−{}", fi.del), mono.clone(), BAD);
                                        left = ui.painter().text(egui::pos2((d.left() - 8.0).min(xr - 36.0), r.center().y), egui::Align2::RIGHT_CENTER, format!("+{}", fi.add), mono, OK).left();
                                    } else if fi.mark == '?' && info.contains_key(f) { left = ui.painter().text(egui::pos2(xr, r.center().y), egui::Align2::RIGHT_CENTER, if fi.files > 0 { format!("new, {}", plural(fi.files as usize, "file")) } else { "new".to_string() }, egui::FontId::proportional(12.0), *DIM).left(); }
                                    let shown = f.strip_prefix(st.prefix.as_str()).unwrap_or(f);
                                    let gal = path_job(shown, 13.0, if open { *TEXT } else { alpha(*TEXT, 0.9) }, left - 10.0 - x, ui);
                                    ui.painter().galley(egui::pos2(x, r.center().y - gal.size().y / 2.0), gal, *TEXT);
                                    if !split { caret_side(ui.painter(), egui::pos2(r.right() - 10.0, r.center().y), *DIM, open); }
                                    let tip = match fi.mark { 'A' => "added", 'D' => "deleted", '?' => "new, not tracked yet", _ => "modified" };
                                    let click = if split && open { "" } else if open { "\nClick to hide its changes" } else { "\nClick to show its changes" };
                                    if resp.on_hover_text(format!("{f}\n{tip}{}{click}", if busy_chat { "\nits chat is still working" } else { "" })).clicked() {
                                        me.git.pick = if open && !split { None } else { Some((project.clone(), f.clone())) };
                                    }
                                    // A narrow pane: the open file's diff, right under it.
                                    if open && !split {
                                        let text = if demo { Some(Arc::new(crate::ui::demo::DEMO_DIFF.to_string())) } else { me.b.git_file_diff(&project, f, &st) };
                                        me.diff_box(ui, text, true, r.left() + 22.0, w - 22.0, ("git-inline", project.clone(), f.clone()));
                                    }
                                }
                            }
                });
            }); });
        };
        if split { egui::Panel::left(salt.with("left")).resizable(false).exact_size(LIST_W).show_separator_line(true).frame(egui::Frame::new()).show(ui, |ui| changes(me, ui)); } else { changes(me, ui); }
        if let Some(f) = side {
            let by = groups.iter().find(|g| g.files.iter().any(|&i| st.files[i] == f)).and_then(|g| g.chat).map(chat_name);
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
                let text = if demo { Some(Arc::new(crate::ui::demo::DEMO_DIFF.to_string())) } else { me.b.git_file_diff(&project, &f, &st) };
                me.git_side_diff(ui, f.strip_prefix(st.prefix.as_str()).unwrap_or(&f), info.get(&f), by.as_deref(), text, ("git-side", &project, &f));
            });
        }
        self.git_apply(&project, &st, demo, op, go);
    }

    /// What was clicked in the pane, done after it is drawn: another repository, a git operation (on a thread).
    fn git_apply(&mut self, project: &str, st: &Status, demo: bool, op: Option<GitOp>, go: Option<String>) {
        if let Some(p) = go { self.select(Sel::Git(p)); }
        if let Some(op) = op {
            let commit = matches!(op, GitOp::Commit { .. } | GitOp::CommitPaths { .. } | GitOp::CommitPush(_));
            // (Refused, a board's merge came first: the summary stays.)
            if (demo || self.b.git_run(project, op)) && commit { self.git.spent.extend(st.files.iter().filter(|f| f.ends_with('/')).map(|f| (tkey(project, f), Instant::now()))); if demo { self.git.msg.clear(); self.git.desc.clear(); } else { self.git.committing = Some((st.files.clone(), false)); } }
        }
    }

    /// The right half of a wide pane: the picked file's path, +n −n and whose change it is, then its diff filling the rest.
    fn git_side_diff(&mut self, ui: &mut egui::Ui, path: &str, info: Option<&FileInfo>, by: Option<&str>, text: Option<Arc<String>>, id: impl std::hash::Hash + std::fmt::Debug) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
        let (y, mono) = (r.center().y, egui::FontId::monospace(12.0));
        let counts = info.filter(|i| i.add + i.del > 0).map(|i| (ui.painter().layout_no_wrap(format!("+{}", i.add), mono.clone(), OK), ui.painter().layout_no_wrap(format!("−{}", i.del), mono, BAD)));
        let cw = counts.as_ref().map_or(0.0, |(a, d)| a.size().x + d.size().x + 26.0);
        let g = path_job(path, 13.5, *TEXT, r.width() - 28.0 - cw, ui);
        let mut x = r.left() + 14.0;
        let at = |x: f32, g: &Arc<egui::Galley>| egui::pos2(x, y - g.size().y / 2.0);
        let gw = g.size().x;
        ui.painter().galley(at(x, &g), g, *TEXT);
        x += gw + 12.0;
        if let Some((a, d)) = counts {
            let (aw, dw) = (a.size().x, d.size().x);
            ui.painter().galley(at(x, &a), a, OK);
            ui.painter().galley(at(x + aw + 8.0, &d), d, BAD);
            x += aw + dw + 26.0;
        }
        // Whose change: only when there is room for it beside the path.
        if let Some(by) = by && r.right() - 14.0 - x > 110.0 {
            let g = fit(ui, &format!("changed by {by}"), egui::FontId::proportional(12.5), *DIM, r.right() - 14.0 - x);
            ui.painter().galley(at(r.right() - 14.0 - g.size().x, &g), g, *DIM);
        }
        match text {
            None => { ui.horizontal(|ui| { ui.add_space(14.0); ui.spinner(); ui.label(RichText::new("Reading the diff…").size(12.0).color(DIM)); }); }
            Some(text) => { let rows = self.diff_rows_for(&text, true); diff_view(ui, &rows, id); }
        }
    }

    /// A diff's rows, parsed once per text (`one_file`: no file row, the path is already shown above it).
    fn diff_rows_for(&mut self, text: &Arc<String>, one_file: bool) -> Arc<Vec<DRow>> {
        match &self.git.rows { Some((t, o, r)) if Arc::ptr_eq(t, text) && *o == one_file => r.clone(), _ => { let r: Arc<Vec<DRow>> = Arc::new(diff_rows(text).into_iter().filter(|r| !(one_file && matches!(r, DRow::File(_)))).collect()); self.git.rows = Some((text.clone(), one_file, r.clone())); r } }
    }

    /// A diff in a box `w` wide under a row: at most `DIFF_BOX_H` tall, scrolls inside.
    fn diff_box(&mut self, ui: &mut egui::Ui, text: Option<Arc<String>>, one_file: bool, left: f32, w: f32, id: impl std::hash::Hash + std::fmt::Debug) {
        ui.add_space(2.0);
        match text {
            None => { ui.horizontal(|ui| { ui.add_space(left + 8.0); ui.spinner(); ui.label(RichText::new("Reading the diff…").size(12.0).color(DIM)); }); }
            Some(text) => {
                let rows = self.diff_rows_for(&text, one_file);
                let h = (rows.len() as f32 * ROW + 4.0).clamp(ROW + 4.0, DIFF_BOX_H);
                let dr = Rect::from_min_size(egui::pos2(left, ui.cursor().top()), Vec2::new(w, h));
                ui.allocate_rect(dr, Sense::hover());
                ui.painter().rect_filled(dr, 6.0, Color32::from_rgb(5, 6, 10));
                ui.scope_builder(egui::UiBuilder::new().max_rect(dr.shrink(1.0)), |ui| { ui.set_clip_rect(dr.shrink(1.0)); diff_view(ui, &rows, id); });
                ui.painter().rect_stroke(dr, 6.0, Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
            }
        }
        ui.add_space(6.0);
    }

    /// The History tab: the branch's commits newest first (not pushed ones marked, the line where GitHub's copy is), older pushed ones folded.
    /// A click drops the commit's message and patch open under it.
    #[allow(clippy::too_many_arguments)]
    fn git_history(&mut self, ui: &mut egui::Ui, project: &str, st: &Status, log: Option<&Vec<Commit>>, demo: bool, now: f64, idle: bool, undo_ok: bool, op: &mut Option<GitOp>, salt: egui::Id) {
        egui::ScrollArea::vertical().id_salt(salt.with("tl")).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(8.0);
            let full = ui.max_rect();
            let rail = full.left() + 22.0;
            let body_l = rail + 16.0;
            let seg = |ui: &egui::Ui, r: Rect, col: Color32| ui.painter().vline(rail, r.y_range(), Stroke::new(2.0, col));
            let Some(log) = log else { ui.horizontal(|ui| { ui.add_space(body_l - full.left()); ui.spinner(); ui.label(RichText::new("Reading history…").size(12.0).color(DIM)); }); return };
            if log.is_empty() { ui.horizontal(|ui| { ui.add_space(body_l - full.left()); ui.label(RichText::new("No commits yet").size(12.0).color(DIM)); }); return; }
            let unpushed = log.iter().filter(|c| !c.pushed).count();
            let shown = if self.git.older { log.len() } else { (unpushed + OLDER_SHOWN).min(log.len()) };
            // A branch that isn't on the remote: git can't tell which commits are, so no line and no "only on this PC".
            let tracked = st.upstream && !st.gone;
            let mut github_drawn = !tracked;
            for (i, cm) in log[..shown].iter().map(Some).chain(std::iter::once(None)).enumerate() {
                // The line where GitHub's copy of the branch is: everything below it is on GitHub too.
                if !github_drawn && cm.is_none_or(|c| c.pushed) {
                    github_drawn = true;
                    let (r, _) = ui.allocate_exact_size(Vec2::new(full.width(), 28.0), Sense::hover());
                    seg(ui, Rect::from_min_max(egui::pos2(rail, r.top()), egui::pos2(rail, r.center().y)), alpha(BUSY, 0.6));
                    seg(ui, Rect::from_min_max(egui::pos2(rail, r.center().y), egui::pos2(rail, r.bottom())), LINE2);
                    ui.painter().hline(rail - 8.0..=rail + 8.0, r.center().y, Stroke::new(2.0, OK));
                    let t = if st.behind > 0 { format!("GitHub has {} more", st.behind) } else { "On GitHub up to here".to_string() };
                    let g = ui.painter().layout_no_wrap(t, semibold(11.0), OK);
                    let pr = Rect::from_min_size(egui::pos2(body_l, r.center().y - 10.0), Vec2::new(g.size().x + 16.0, 20.0));
                    ui.painter().rect_filled(pr, 6.0, alpha(OK, 0.12));
                    ui.painter().galley(egui::pos2(pr.left() + 8.0, pr.center().y - g.size().y / 2.0), g, OK);
                    ui.painter().hline(pr.right() + 6.0..=r.right() - 14.0, r.center().y, Stroke::new(1.0, alpha(OK, 0.35)));
                }
                let Some(cm) = cm else { break };
                let only_here = !cm.pushed && tracked;
                let open = self.git.commit.as_ref().is_some_and(|(p, s)| p == project && *s == cm.sha);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(full.width(), 44.0), Sense::click());
                seg(ui, r, if only_here { alpha(BUSY, 0.6) } else { LINE2 });
                let row = Rect::from_min_max(egui::pos2(body_l - 4.0, r.top() + 2.0), egui::pos2(r.right() - 8.0, r.bottom() - 2.0));
                if open { ui.painter().rect_filled(row, 6.0, alpha(BUSY, 0.18)); } else if resp.hovered() { ui.painter().rect_filled(row, 6.0, PANEL); }
                let c = egui::pos2(rail, r.top() + 15.0);
                if only_here { ui.painter().circle_filled(c, 5.5, BUSY); } else { ui.painter().circle_filled(c, 4.5, if open { TEXT } else { DIM2 }); }
                let tw = row.width() - 28.0;
                ui.painter().galley(egui::pos2(body_l + 2.0, r.top() + 6.0), fit(ui, &cm.subject, egui::FontId::proportional(12.5), if only_here || open { *TEXT } else { alpha(*TEXT, 0.75) }, tw), *TEXT);
                let mut job = LayoutJob::default();
                let tf = |c: Color32| TextFormat { font_id: egui::FontId::proportional(11.5), color: c, ..Default::default() };
                job.append(&crate::git::ago(now, cm.at), 0.0, tf(*DIM2));
                if only_here { job.append("  ·  only on this PC", 0.0, tf(BUSY)); }
                let sub = ui.fonts_mut(|f| f.layout_job(job));
                ui.painter().galley(egui::pos2(body_l + 2.0, r.top() + 24.0), sub, *DIM2);
                caret_side(ui.painter(), egui::pos2(row.right() - 10.0, r.top() + 14.0), *DIM, open);
                if resp.on_hover_text(if open { "Click to hide its changes" } else { "Click to see what this commit changed" }).clicked() { self.git.commit = if open { None } else { Some((project.to_string(), cm.sha.clone())) }; }
                // Undo: the newest commit, while it isn't pushed (registered after the row so it gets the click).
                if i == 0 && undo_ok {
                    let ur = Rect::from_min_size(egui::pos2(row.right() - 70.0, r.top() + 20.0), Vec2::new(46.0, 20.0));
                    let u = ui.interact(ur, salt.with("undo"), Sense::click());
                    ui.painter().text(egui::pos2(ur.right() - 4.0, ur.center().y), egui::Align2::RIGHT_CENTER, "Undo", egui::FontId::proportional(11.5), if u.hovered() && idle { *ACCENT2 } else { *DIM });
                    if u.on_hover_text("Undo this commit and put its changes back (only while it isn't pushed)").clicked() && idle { *op = Some(GitOp::Undo); }
                }
                if open {
                    let left = body_l - 4.0;
                    let w = full.right() - 8.0 - left;
                    ui.horizontal(|ui| { ui.add_space(left - full.left() + 4.0); ui.vertical(|ui| {
                        ui.set_width(w - 8.0);
                        ui.label(RichText::new(format!("{} · {}", cm.author, cm.short)).size(11.5).color(DIM));
                        if !cm.body.is_empty() { ui.add(egui::Label::new(RichText::new(&cm.body).size(12.0).color(alpha(*TEXT, 0.85))).wrap()); }
                    }); });
                    let text = if demo { Some(Arc::new(crate::ui::demo::DEMO_DIFF.to_string())) } else { self.b.git_show(project, &cm.sha) };
                    let top = ui.cursor().top();
                    self.diff_box(ui, text, false, left, w, ("git-commit", project.to_string(), cm.sha.clone()));
                    seg(ui, Rect::from_min_max(egui::pos2(rail, top - 4.0), egui::pos2(rail, ui.cursor().top())), if only_here { alpha(BUSY, 0.6) } else { LINE2 });
                }
            }
            if shown < log.len() {
                ui.add_space(6.0);
                ui.horizontal(|ui| { ui.add_space(body_l - full.left() - 4.0); if ui.add(egui::Button::new(RichText::new(format!("▸ {} older", plural(log.len() - shown, "commit"))).size(12.0).color(DIM)).frame(false)).clicked() { self.git.older = true; } });
            }
            ui.add_space(12.0);
        });
    }

    /// A click on "I trust ...". Not in a demo: its folders are made up. (No test: it takes a window; `trust_folder` itself does nothing under PASSIVE.)
    fn trust(&self, project: &str, folder: &str) { if self.demo.is_none() { self.b.trust_folder(project, folder); } }

    /// Git hasn't run in this project: why, and the one click that lets it (`trust`). Where there is no git the board asks (`trust::ASK_HERE`).
    fn git_trust(&mut self, ui: &mut egui::Ui, project: &str, st: &Status) {
        let w = (ui.available_width() - 24.0).min(560.0);
        let pad = ((ui.available_width() - w) / 2.0).max(12.0);
        ui.add_space(28.0);
        ui.horizontal(|ui| { ui.add_space(pad); ui.vertical(|ui| {
            ui.set_width(w);
            if let Some(f) = &st.far {
                let (head, lines, yes) = far_say(f, project, None);
                ui.label(RichText::new(head).font(semibold(20.0)).color(TEXT));
                ui.add_space(4.0);
                for (i, l) in lines.iter().enumerate() { if i == lines.len() - 1 { ui.add_space(6.0); } ui.add(egui::Label::new(RichText::new(l).size(13.0).color(if i == lines.len() - 1 { DIM } else { TEXT })).wrap()); }
                if let Some(name) = yes { ui.add_space(12.0); if button(ui, &format!("I trust {name}"), Btn::Primary, true).on_hover_text(f.yes_to()).clicked() { self.trust(project, f.yes_to()); } }
                return;
            }
            ui.label(RichText::new("Do you trust this folder?").font(semibold(20.0)).color(TEXT));
            ui.add_space(4.0);
            ui.label(RichText::new(project).size(13.0).color(TEXT));
            if !st.prefix.is_empty() { ui.label(RichText::new(format!("Its git repository is the larger one that holds {}", st.prefix)).size(12.5).color(DIM)); }
            if !st.branch.is_empty() { ui.label(RichText::new(format!("Branch {}", st.branch)).size(12.5).color(DIM)); }
            ui.add_space(8.0);
            ui.label(RichText::new("The settings in a project's .git folder can start programs on this PC, so the dashboard doesn't run git here yet: no changes, diffs or branches, and no worktrees for board steps. The checks of its board wait too: each is a command written in its BOARD.md, and runs by itself once you say yes.").size(13.0).color(DIM));
            ui.add_space(4.0);
            ui.label(RichText::new("Yes, if you made it. If it came from somebody else, look first at the Check: lines in its BOARD.md (a clone brings them along), and when it came with a .git folder, as in a zip, at .git/config.").size(13.0).color(DIM));
            ui.add_space(12.0);
            if button(ui, "I trust this folder", Btn::Primary, true).clicked() { self.trust(project, project); }
        }); });
    }

    /// Nothing to commit: like GitHub Desktop's "No local changes", the next useful steps as cards.
    #[allow(clippy::too_many_arguments)]
    fn git_nothing(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str, st: &Status, now: f64, op: &mut Option<GitOp>, chats: &[(&SessionView, &[String])]) {
        let _ = snap;
        let idle = self.b.git_busy(project).is_none() || self.demo.is_some();
        egui::ScrollArea::vertical().id_salt(("git-nothing", project)).auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(28.0);
            let w = (ui.available_width() - 24.0).min(560.0);
            let pad =((ui.available_width() - w) / 2.0).max(12.0);
            ui.horizontal(|ui| { ui.add_space(pad); ui.vertical(|ui| {
                ui.set_width(w);
                ui.label(RichText::new("No local changes").font(semibold(20.0)).color(TEXT));
                ui.add_space(2.0);
                ui.label(RichText::new("Nothing here is waiting to be committed. What you can do next:").size(13.0).color(DIM));
                if let Some(t) = closed_say(st) { ui.label(RichText::new(t).size(12.5).color(TEXT)); }
                if let Some(f) = trust_buttons(ui, project, st) { self.trust(project, &f); }
                ui.add_space(12.0);
                let card = |ui: &mut egui::Ui, title: &str, sub: &str, btn: &str, primary: bool| -> bool {
                    let mut hit = false;
                    egui::Frame::new().fill(*PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(8).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                        ui.set_width(w - 30.0);
                        ui.horizontal(|ui| {
                            let bw = 30.0 + btn.chars().count() as f32 * 7.5;
                            ui.allocate_ui_with_layout(Vec2::new(ui.available_width() - bw - 10.0, 34.0), Layout::top_down(Align::Min), |ui| {
                                ui.label(RichText::new(title).font(semibold(13.5)).color(TEXT));
                                ui.add(egui::Label::new(RichText::new(sub).size(12.0).color(DIM)).wrap());
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| { hit = ui.add_enabled_ui(idle, |ui| button(ui, btn, if primary { Btn::Primary } else { Btn::Normal }, true)).inner.clicked(); });
                        });
                    });
                    ui.add_space(8.0);
                    hit
                };
                let dv = st.diverged();
                if st.upstream && dv && card(ui, "Merge the remote's commits", &format!("You have {} the remote doesn't, and it has {} you don't.", plural(st.ahead as usize, "commit"), st.behind), "Merge", true) { *op = Some(GitOp::Merge); }
                if st.upstream && !dv && st.ahead > 0 && card(ui, &format!("Push {} to the remote", plural(st.ahead as usize, "commit")), "Your commits are only on this PC until they're pushed.", "Push", true) { *op = Some(GitOp::Push); }
                if st.upstream && !dv && st.behind > 0 && card(ui, &format!("Pull {} from the remote", plural(st.behind as usize, "commit")), "Someone (or another PC) pushed work you don't have yet.", "Pull", true) { *op = Some(GitOp::Pull); }
                if st.gone && card(ui, &format!("Push {} to the remote", st.branch), "The branch is not on the remote: it was deleted there, or never pushed. Its commits may be only on this PC.", "Push", true) { *op = Some(GitOp::Push); }
                if st.upstream && !st.gone && st.ahead == 0 && st.behind == 0 && card(ui, "Check the remote for new commits", &format!("Last fetched {}. It's fetched by itself every few minutes too.", crate::git::ago(now, st.fetched)), "Fetch", false) { *op = Some(GitOp::Fetch); }
                if !st.upstream { card(ui, "This branch has no remote", "There is nothing to push to or pull from. Set one up in a terminal (or ask a chat) to sync it.", "", false); }
                if card(ui, "Open the project folder", "Look at the files in Explorer.", "Show in Explorer", false) { self.b.open_folder(project); }
                let busy: Vec<String> = chats.iter().filter(|c| c.0.level == Level::Busy).map(|c| if c.0.name.trim().is_empty() { "Untitled chat".to_string() } else { c.0.name.clone() }).collect();
                if !busy.is_empty() { ui.label(RichText::new(format!("Working here now: {}. Their changes show up here as they're made.", busy.join(", "))).size(12.0).color(BUSY)); }
            }); });
        });
    }
}

/// A diff drawn like an editor: old and new line numbers, tinted added / removed lines, hunk and file headers. Only the visible rows are laid out.
fn diff_view(ui: &mut egui::Ui, rows: &[DRow], salt: impl std::hash::Hash + std::fmt::Debug) {
    let font = egui::FontId::monospace(12.0);
    let cw = ui.fonts_mut(|f| f.glyph_width(&font, 'm'));
    let wide = rows.iter().map(|r| match r { DRow::Line { text, .. } => text.chars().count() + text.matches('\t').count() * 3, DRow::Hunk(t) | DRow::Note(t) | DRow::File(t) => t.chars().count() }).max().unwrap_or(0);
    let num_w = 46.0;
    let gutter = num_w * 2.0;
    let inner = (gutter + 22.0 + wide as f32 * cw + 24.0).max(ui.available_width());
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::both().id_salt(salt).auto_shrink([false, false]).show_rows(ui, ROW, rows.len(), |ui, range| {
        ui.set_min_width(inner);
        for row in &rows[range] {
            let (r, _) = ui.allocate_exact_size(Vec2::new(inner, ROW), Sense::hover());
            let p = ui.painter();
            let y = r.center().y;
            let g = Rect::from_min_max(r.min, egui::pos2(r.left() + gutter, r.bottom()));
            match row {
                DRow::File(path) => { p.rect_filled(r, 0.0, PANEL3); p.text(egui::pos2(r.left() + 12.0, y), egui::Align2::LEFT_CENTER, path, semibold(12.0), *TEXT); }
                DRow::Hunk(t) => { p.rect_filled(r, 0.0, alpha(BUSY, 0.10)); p.rect_filled(g, 0.0, alpha(BUSY, 0.16)); p.text(egui::pos2(r.left() + gutter + 12.0, y), egui::Align2::LEFT_CENTER, t, font.clone(), alpha(BUSY, 0.9)); }
                DRow::Note(t) => { p.text(egui::pos2(r.left() + 12.0, y), egui::Align2::LEFT_CENTER, t, egui::FontId::proportional(12.0), *DIM); }
                DRow::Line { sign, old, new, text } => {
                    let (bg, gbg, fg) = match sign { '+' => (alpha(OK, 0.13), alpha(OK, 0.22), *TEXT), '-' => (alpha(BAD, 0.13), alpha(BAD, 0.22), *TEXT), _ => (Color32::TRANSPARENT, *PANEL, alpha(*TEXT, 0.8)) };
                    p.rect_filled(r, 0.0, bg);
                    p.rect_filled(g, 0.0, gbg);
                    if let Some(n) = old { p.text(egui::pos2(r.left() + num_w - 8.0, y), egui::Align2::RIGHT_CENTER, n.to_string(), font.clone(), *DIM2); }
                    if let Some(n) = new { p.text(egui::pos2(r.left() + gutter - 8.0, y), egui::Align2::RIGHT_CENTER, n.to_string(), font.clone(), *DIM2); }
                    if *sign != ' ' { p.text(egui::pos2(r.left() + gutter + 8.0, y), egui::Align2::LEFT_CENTER, sign.to_string(), font.clone(), if *sign == '+' { OK } else { BAD }); }
                    p.text(egui::pos2(r.left() + gutter + 22.0, y), egui::Align2::LEFT_CENTER, text.replace('\t', "    "), font.clone(), fg);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_rows_number_old_and_new_lines() {
        let rows = diff_rows("diff --git a/x.rs b/x.rs\nindex 1..2 100644\n--- a/x.rs\n+++ b/x.rs\n@@ -10,3 +10,4 @@ fn f() {\n a\n-b\n+c\n+d\n e\n\\ No newline at end of file\n");
        assert_eq!(rows[0], DRow::File("x.rs".into()));
        assert!(matches!(&rows[1], DRow::Hunk(h) if h.starts_with("@@ -10,3")));
        let l = |r: &DRow| match r { DRow::Line { sign, old, new, text } => (*sign, *old, *new, text.clone()), _ => panic!("{r:?}") };
        assert_eq!(l(&rows[2]), (' ', Some(10), Some(10), "a".into()));
        assert_eq!(l(&rows[3]), ('-', Some(11), None, "b".into()));
        assert_eq!(l(&rows[4]), ('+', None, Some(11), "c".into()));
        assert_eq!(l(&rows[5]), ('+', None, Some(12), "d".into()));
        assert_eq!(l(&rows[6]), (' ', Some(12), Some(13), "e".into()));
        assert_eq!(rows.len(), 7);
    }

    #[test]
    fn diff_rows_untracked_file_and_notes() {
        let rows = diff_rows("new file: a.txt\n+one\n+two");
        assert_eq!(rows[0], DRow::Note("new file: a.txt".into()));
        assert!(matches!(&rows[2], DRow::Line { sign: '+', new: Some(2), .. }));
        assert_eq!(diff_rows("No changes."), vec![DRow::Note("No changes.".into())]);
        let folder = diff_rows("new folder, 2 files:\n+ a.md\n+ b.md");
        assert!(folder.iter().all(|r| matches!(r, DRow::Note(_))), "{folder:?}");
    }

    #[test]
    fn files_to_tick_finds_the_turns_files() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let st = Status { files: v(&["readme.md", "src/a.rs", "src/b.rs", "docs/"]), ..Default::default() };
        assert_eq!(files_to_tick(&st, "C:\\P", &v(&["c:/p/src/b.rs", "C:\\P\\Docs\\new.md", "c:/p/gone.rs"])), [2], "one file in a new folder doesn't tick the folder");
        assert_eq!(files_to_tick(&st, "C:\\P", &v(&["C:\\P\\Docs"])), [3], "the folder itself");
        assert_eq!(files_to_tick(&st, "C:\\P", &v(&["src\\A.rs"])), [1], "a relative path");
        assert!(files_to_tick(&st, "C:\\P", &v(&["c:/other/src/a.rs", "c:/p2/readme.md"])).is_empty(), "outside the project");
        assert!(files_to_tick(&st, "C:\\P", &[]).is_empty());
        let block = |st, worktree, p: &str| commit_block(st, "C:\\P", worktree, &v(&[p])).map(|w| w.split(' ').next().unwrap());
        assert_eq!(block(Some(&st), false, "c:/p/src/b.rs"), None);
        assert_eq!(block(Some(&st), true, "c:/p/src/b.rs"), Some("This"), "a worktree chat's files are elsewhere");
        assert_eq!(block(Some(&st), false, "c:/p/gone.rs"), Some("Nothing"));
        assert_eq!(block(Some(&st), false, "c:/p/docs/new.md"), Some("These"), "in a new folder, without an entry of its own yet");
        assert_eq!(block(None, false, "c:/p/src/b.rs"), Some("This"), "no repo");
        assert_eq!(block(Some(&Status { ask: true, ..Default::default() }), false, "c:/p/src/b.rs"), Some("Git"), "not trusted yet: nothing is known");
        let sub = Status { files: v(&["src/a.rs", "app/src/a.rs"]), prefix: "app/".into(), ..Default::default() };
        assert_eq!(files_to_tick(&sub, "C:\\P\\app", &v(&["c:/p/app/src/a.rs"])), [1], "a project in a folder of the repo");
    }

    #[test]
    fn a_file_that_leads_away_is_named_and_its_repo_can_be_trusted() {
        let f = crate::git::Far { file: "C:\\P\\got\\.git\\config".into(), to: r"\\nas\git\inc".into(), repo: "C:\\P\\got".into(), why: "w".into(), ..Default::default() };
        let (head, lines, yes) = far_say(&f, "C:\\P", None);
        assert!(head.contains("another PC") && lines[1] == "File: got\\.git\\config" && lines[2].ends_with(r"\\nas\git\inc") && yes.as_deref() == Some("got"), "{lines:?}");
        assert!(far_say(&crate::git::Far { repo: String::new(), ..f.clone() }, "C:\\P", None).2.is_none(), "a junction: no yes helps");
        let (_, on_board, yes) = far_say(&f, "C:\\P", Some("1.2"));
        assert!(yes.as_deref() == Some("got") && on_board[3].contains("the check of step 1.2 waits. If got is yours") && !on_board[3].contains("project"), "{on_board:?}");
        assert!(far_say(&crate::git::Far { to: String::new(), ..f }, "C:\\P", None).0.contains("can't be checked"));
        let (head, lines, yes) = far_say(&crate::git::Far { why: "git took too long".into(), ..Default::default() }, "C:\\P", None);
        assert!(!head.contains("PC") && lines[1].starts_with("git took too long.") && yes.is_none());
    }

    /// A yes to a repo that a junction leads to is kept for the folder it leads to, so that is the one the page names.
    #[test]
    fn a_yes_through_a_link_names_the_real_folder() {
        let base = std::env::temp_dir().join(format!("catz-far-link-{}", crate::util::new_uuid()));
        let (dir, other) = (base.join("p"), base.join("elsewhere"));
        for d in [&dir, &other] { std::fs::create_dir_all(d).unwrap(); crate::git::by_hand(d, &["init", "-q"]); }
        let c = other.join(".git/config"); std::fs::write(&c, std::fs::read_to_string(&c).unwrap() + "[include]\n\tpath = //./C:/nowhere\n").unwrap();
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(dir.join("got")).arg(&other).output().unwrap().status.success());
        let f = crate::git::far(&dir).unwrap_err();
        let (_, lines, yes) = far_say(&f, &dir.to_string_lossy(), None);
        let real = crate::trust::plain(&std::fs::canonicalize(&other).unwrap()).to_string_lossy().into_owned();
        assert!(lines.contains(&format!("Real folder: {real}")) && lines.last().unwrap().contains(&format!("got is a link to {real}: a yes counts for that folder")) && lines.last().unwrap().contains("take the link got away") && !lines.last().unwrap().contains("delete"), "{lines:?}");
        assert!(yes.is_some_and(|y| y.ends_with("elsewhere") && y.chars().count() <= 48) && f.yes_to() == real && f.repo.ends_with("got"));
        // A folder above it is the link: that one is to be taken away, not the repo itself.
        std::fs::remove_dir(dir.join("got")).unwrap(); std::fs::create_dir(base.join("shared")).unwrap(); std::fs::rename(&other, base.join("shared/tiles")).unwrap();
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(dir.join("libs")).arg(base.join("shared")).output().unwrap().status.success());
        let f = crate::git::far(&dir).unwrap_err(); let (_, lines, _) = far_say(&f, &dir.to_string_lossy(), None);
        assert!(f.link.ends_with("p\\libs") && f.repo.ends_with("libs\\tiles") && f.real.ends_with("shared\\tiles") && lines.last().unwrap().contains("libs is a link, and libs\\tiles is really ") && lines.last().unwrap().contains("take the link libs away"), "{lines:?}");
        std::fs::remove_dir(dir.join("libs")).unwrap(); std::fs::rename(base.join("shared/tiles"), &other).unwrap();
        // One that is no link: its own name, also when the project itself is reached through a link.
        std::fs::rename(&other, dir.join("got")).unwrap();
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(base.join("way")).arg(&dir).output().unwrap().status.success());
        for p in [&dir, &base.join("way")] { let f = crate::git::far(p).unwrap_err(); assert!(f.real.is_empty() && far_say(&f, &p.to_string_lossy(), None).2.as_deref() == Some("got"), "{f:?}"); }
        std::fs::remove_dir(base.join("way")).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn new_files_start_unticked_and_the_line_counts_them() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let st = Status { files: v(&["a.rs", "b.rs", "new.rs", "shots/"]), untracked: 2, ..Default::default() };
        let mut g = GitUi::default();
        let on = |g: &GitUi| (0..4).filter(|&i| g.on("C:/p", &st, i)).collect::<Vec<_>>();
        assert_eq!(on(&g), [0, 1]);
        assert_eq!(new_left_out(&st, &on(&g)).as_deref(), Some("1 new file and 1 new folder aren't ticked"));
        assert_eq!(commit_op(" m ", &st, &on(&g)), GitOp::Commit { msg: "m".into(), new: vec![], out: v(&["new.rs", "shots/"]) }, "every tracked change, nothing new");
        g.tick("C:/p", "new.rs", true);
        assert_eq!(new_left_out(&st, &on(&g)).as_deref(), Some("1 new folder isn't ticked"));
        assert_eq!(commit_op("m", &st, &on(&g)), GitOp::Commit { msg: "m".into(), new: v(&["new.rs"]), out: v(&["shots/"]) });
        g.tick("C:/p", "a.rs", false);
        assert_eq!(commit_op("m", &st, &on(&g)), GitOp::CommitPaths { msg: "m".into(), paths: v(&["b.rs", "new.rs"]), out: v(&["a.rs", "shots/"]) });
        assert_eq!(new_left_out(&st, &[2, 3]), None);
        let squash = Status { files: v(&["a.rs", "theirs.rs", "mine.rs", "new.rs"]), untracked: 1, added: 2, squash: 1, ..Default::default() };
        let g = GitUi::default();
        let on: Vec<usize> = (0..4).filter(|&i| g.on("C:/p", &squash, i)).collect();
        assert_eq!((&on[..], new_left_out(&squash, &on).as_deref()), (&[0, 1][..], Some("2 new files aren't ticked")), "a squash's new file starts ticked");
        assert_eq!(commit_op("m", &squash, &[0, 1, 2]), GitOp::Commit { msg: "m".into(), new: v(&["theirs.rs", "mine.rs"]), out: v(&["new.rs"]) }, "and is named in the commit");
        let only_new = Status { files: v(&["x", "y"]), untracked: 2, ..Default::default() };
        assert_eq!(commit_op("m", &only_new, &[0]), GitOp::Commit { msg: "m".into(), new: v(&["x"]), out: v(&["y"]) });
    }

    /// The list of before the commit is still drawn for a moment after it: the summary goes only once the new one is there.
    #[test]
    fn a_commit_is_over_when_its_list_is_drawn() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let asked = || GitUi { msg: "fix: a".into(), committing: Some((v(&["a", "b"]), false)), ..Default::default() };
        let mut g = asked();
        assert!(!g.commit_step(false, true, &v(&["a", "b"])) && g.committing.is_some(), "not started yet");
        assert!(!g.commit_step(true, true, &v(&["a", "b"])));
        assert!(g.commit_step(false, false, &v(&["a", "b"])) && g.msg == "fix: a", "done, the old list");
        assert!(!g.commit_step(false, true, &v(&["b"])) && g.msg.is_empty() && g.committing.is_none());
        let mut g = asked();
        g.commit_step(true, true, &v(&["a", "b"]));
        assert!(!g.commit_step(false, true, &v(&["a", "b"])) && g.msg == "fix: a" && g.committing.is_none(), "refused: the summary stays");
    }

    #[test]
    fn a_tick_follows_a_file_out_of_its_folder() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let st = |files: &[&str], new: u32| Status { files: v(files), untracked: new, ..Default::default() };
        let on = |g: &GitUi, st: &Status| (0..st.files.len()).filter(|&i| g.on("C:/p", st, i)).collect::<Vec<_>>();
        let mut g = GitUi::default();
        let a = st(&["a.rs", "docs/", "pics/"], 2);
        g.follow("C:/p", &a); g.tick("C:/p", "docs/", true);
        let b = st(&["a.rs", "docs/new.md", "docs/", "pics/1.png", "pics/"], 4);
        g.follow("C:/p", &b);
        assert_eq!(on(&g, &b), [0, 1, 2], "docs/ was ticked, pics/ wasn't");
        g.tick("C:/p", "docs/new.md", false); g.follow("C:/p", &b);
        assert_eq!(on(&g, &b), [0, 2], "unticked by hand");
        let c = st(&["a.rs", "docs/new.md", "docs/other.md", "pics/"], 3);
        g.follow("C:/p", &c);
        assert_eq!(on(&g, &c), [0, 2], "the folder is gone, its other file was ticked with it");
        // Committed: what a chat writes there after that isn't what was ticked. Nor after a while out of sight.
        let long_ago = Instant::now().checked_sub(LOOKED).unwrap();
        for (looked, spent, want) in [(Instant::now(), Some(Instant::now()), vec![0, 2]), (long_ago, None, vec![0, 2]), (Instant::now(), Some(long_ago), vec![0, 1, 2])] {
            let mut g = GitUi::default();
            g.follow("C:/p", &a); g.tick("C:/p", "docs/", true);
            g.listed.get_mut("C:/p").unwrap().1 = looked;
            g.spent.extend(spent.map(|at| (tkey("C:/p", "docs/"), at)));
            g.follow("C:/p", &b);
            assert_eq!(on(&g, &b), want, "the last one: that commit was refused, the folder is still there");
        }
        // A file asked for before git listed it by name (a chat's feed, an undone commit).
        g.awaited.push(("C:/p".into(), "pics/2.png".into(), Instant::now()));
        g.follow("C:/p", &c);
        let d = st(&["a.rs", "pics/2.png", "pics/"], 2);
        g.follow("C:/p", &d);
        assert_eq!((on(&g, &d), g.awaited.len()), (vec![0, 1], 0));
        let s = st(&["src/a.rs", "docs/", "übersicht.md"], 2);
        assert_eq!(in_folders(&s, "C:\\P", &v(&["C:\\P\\src\\a.rs", "C:\\P\\Docs\\New.md", "C:\\P\\gone.rs"])), ["docs/new.md"]);
        assert_eq!(groups_of(&s, &[&v(&["Übersicht.md"])])[0], crate::changes::Group { chat: Some(0), files: vec![2] }, "a capital outside ASCII");
    }

    /// On a real repo: a file a chat only staged starts unticked, is counted in the line, and a plain Commit leaves it out.
    #[test]
    fn a_staged_new_file_starts_unticked() {
        let base = std::env::temp_dir().join(format!("catz-gitview-staged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("shots")).unwrap();
        let dir = base.to_string_lossy().into_owned();
        let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(a).output().unwrap().status.success(), "{a:?}");
        let put = |f: &str, t: &str| std::fs::write(base.join(f), t).unwrap();
        for a in [&["init", "-q"][..], &["config", "user.email", "t@example.com"], &["config", "user.name", "T"], &["config", "commit.gpgsign", "false"]] { git(a); }
        put("a.rs", "1\n"); git(&["add", "-A"]); git(&["commit", "-q", "-m", "first"]);
        put("a.rs", "2\n"); put("pic.png", "x"); put("shots/mine.png", "x"); put("shots/other.png", "x"); git(&["add", "pic.png"]);
        let repo = crate::git::locate(&dir).unwrap();
        let read = || { let mut st = crate::git::status(&dir, &repo).unwrap(); crate::git::split_folders(&dir, &mut st, &["shots/mine.png".to_string()]); st };
        let st = read();
        let g = GitUi::default();
        let on: Vec<usize> = (0..st.files.len()).filter(|&i| g.on(&dir, &st, i)).collect();
        assert_eq!((st.files.clone(), &on[..]), (vec!["a.rs".to_string(), "pic.png".into(), "shots/mine.png".into(), "shots/".into()], &[0][..]));
        assert_eq!(new_left_out(&st, &on).as_deref(), Some("2 new files and 1 new folder aren't ticked"));
        let info = crate::git::details(&dir, &st.files);
        assert_eq!((file_count(&st, &info, &on), file_count(&st, &info, &[1, 2, 3])), (1, 3));
        // The chat's files alone, by its tick ("only these") and from its feed.
        assert_eq!(groups_of(&st, &[&["shots/mine.png".to_string()]])[0], crate::changes::Group { chat: Some(0), files: vec![2] });
        assert_eq!(files_to_tick(&st, &dir, &[format!("{dir}\\Shots\\Mine.png")]), [2]);
        let GitOp::CommitPaths { msg, paths, out } = commit_op("second", &st, &on) else { panic!("the staged file would go along") };
        crate::git::commit_paths(&dir, &msg, &paths, &out).unwrap();
        assert_eq!((read().files, read().added), (st.files[1..].to_vec(), 1));
        // Ticked too, it is an ordinary commit.
        assert_eq!(commit_op("m", &st, &[0, 1]), GitOp::Commit { msg: "m".into(), new: vec!["pic.png".into()], out: vec!["shots/mine.png".into(), "shots/".into()] });
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sync_text_and_button_follow_the_status() {
        let say = |st: &Status| (sync_say(st).0, sync_step(st).map(|(l, op, _)| (l, op)));
        let up = Status { upstream: true, branch: "feat/x".into(), ..Default::default() };
        assert_eq!(say(&Status { gone: true, ..up.clone() }), ("Branch not on the remote".into(), Some(("Push".into(), GitOp::Push))), "deleted on the remote, or never pushed");
        assert_eq!(say(&Status { gone: true, files: vec!["a".into()], ..up.clone() }).1, Some(("Push".into(), GitOp::Push)), "changed files don't block a push");
        assert_eq!(say(&up), ("Up to date with GitHub".into(), None));
        assert_eq!(say(&Status::default()), ("No remote to push to".into(), None));
        assert_eq!(say(&Status { ahead: 2, ..up.clone() }), ("2 commits not on GitHub".into(), Some(("Push 2 ↑".into(), GitOp::Push))));
        assert_eq!(say(&Status { behind: 1, ..up.clone() }), ("1 new commit on GitHub".into(), Some(("Pull 1 ↓".into(), GitOp::Pull))));
        let dv = Status { ahead: 1, behind: 2, ..up };
        assert_eq!(say(&dv), ("Both sides have new commits".into(), Some(("Merge 2 ↓ 1 ↑".into(), GitOp::Merge))));
        assert_eq!(say(&Status { files: vec!["a".into()], untracked: 1, ..dv.clone() }), say(&dv), "a new file left out doesn't block the merge");
        assert_eq!(say(&Status { files: vec!["a".into()], ..dv.clone() }), ("Commit first, then merge 2 ↓ 1 ↑".into(), None));
        assert_eq!(say(&Status { files: vec!["lib".into()], closed: vec!["lib (git can't read it)".into()], ..dv.clone() }), say(&dv), "a commit doesn't help there: the click says why");
    }

    #[test]
    fn the_switch_lock_names_what_really_stands_in_the_way() {
        let say = |files: &[&str], closed: &[&str], chats| switch_lock(&Status { files: files.iter().map(|f| f.to_string()).collect(), closed: closed.iter().map(|f| f.to_string()).collect(), ..Default::default() }, chats);
        assert_eq!(say(&[], &[], 0), None);
        assert_eq!(say(&["a"], &[], 0).unwrap(), "1 file isn't committed. Commit first, then switch.");
        assert_eq!(say(&["a", "b"], &[], 2).unwrap(), "2 chats are working in this project and 2 files aren't committed. Switch once they finish, and commit first.");
        assert_eq!(say(&[], &[], 1).unwrap(), "A chat is working in this project. Switch once it has finished.");
        let e = say(&["lib"], &["lib (git can't read it)"], 1).unwrap(); assert!(e.contains("lib (git can't read it)") && e.contains("by hand") && !e.contains("ommit") && e.starts_with("A chat is working in this project. Wait until it has finished."), "{e}");
        assert!(say(&[], &["got"], 0).unwrap().starts_with("got is a git repository of its own"));
    }

    #[test]
    fn suggestion_follows_the_chats() {
        assert_eq!(suggest(&[]), (String::new(), String::new()));
        assert_eq!(suggest(&[("Wall jump".into(), Some("Added wall jump.".into()), 3)]), ("Wall jump".into(), "Added wall jump.".into()));
        let (s, d) = suggest(&[("A".into(), Some("Did a.\nmore".into()), 1), ("B".into(), None, 2)]);
        assert_eq!(s, "A, B");
        assert_eq!(d, "- A: Did a.\n- B (2 files)");
        assert_eq!(full_msg(" fix: x ", "  "), "fix: x");
        assert_eq!(full_msg("fix: x", "why\n"), "fix: x\n\nwhy");
    }
}
