use super::*;

/// A second "Resolve" on the same step within this many seconds is a double tap: it starts no second chat.
const RESOLVE_AGAIN_SECS: u64 = 120;

/// What the gate hands to the job worker after a look at a board.
pub(super) enum GateWork {
    /// Run this step's check, then decide.
    Check { project: String, id: u32, command: String },
    /// Carry out what `gate::decide` said. `again` = an earlier try couldn't (`AutoMem::undone_due`).
    Act { project: String, id: u32, action: crate::gate::Action, again: bool },
    /// `Checks: shared`: run this one check for every step the run stands for, then decide for each.
    Run { project: String, run: crate::board::Run },
}

/// One step of a finished shared run: the reviewer's word (the run passed), or what kind of failure it is; `waits` = the failure
/// isn't this step's to deal with.
pub(super) struct RunPart { pub id: u32, pub verdict: Option<crate::gate::Verdict>, pub triage: Option<crate::gate::Triage>, pub waits: bool, /** its own result where the run's isn't: it passed on a clean copy */ pub result: Option<crate::gate::CheckResult>, /** for its fix prompt: other chats' uncommitted files */ pub note: Option<String> }

/// How each step of a failed check stands to the uncommitted files in the project folder (`Backend::board_loose`).
pub(super) type LooseBy = HashMap<u32, crate::gate::Loose>;

/// A failed check's second run, on a clean copy of the last commit.
pub(super) enum Clean {
    /// Not run (no step it could speak for, no repo, git failed), or it says nothing (it couldn't run there, or not to its end).
    No,
    /// "Stop check" was clicked.
    Stopped,
    /// It passed: the result to go on with. The failure came from uncommitted files.
    Passed(crate::gate::CheckResult),
    /// It failed there too, on this commit, with this.
    Failed(String, crate::gate::CheckResult),
    /// It failed there and misses this, which git ignores, so the copy hasn't got it: most likely nothing about the commit. How it ended, and why
    /// the board's `Clean-links:` line doesn't give it (None = no such line names it).
    Lacks { what: String, end: String, unlinked: Option<String> },
}

impl Clean {
    /// The commit it failed on, and how.
    fn failed(&self) -> Option<(&str, &crate::gate::CheckResult)> { if let Clean::Failed(sha, r) = self { Some((sha, r)) } else { None } }
    /// What a step's chat is told with a fix prompt: `Loose::note`, and why the clean copy couldn't tell.
    fn note(&self, l: &crate::gate::Loose) -> Option<String> {
        let mut s = l.note(self.failed())?;
        if let Clean::Lacks { what, end, unlinked } = self {
            let how = unlinked.clone().unwrap_or_else(|| "a line `Clean-links: <folder>` in the notes at the top of BOARD.md links an ignored folder into the copy: tell the user which one it needs".into());
            s += &format!(" A run on a clean copy of the last commit, without those files, most likely couldn't tell more: the copy lacks `{what}`, which git ignores ({how}). Its last output:\n```\n{end}\n```");
        }
        Some(s)
    }
}

/// How the output of a check starts that passed on a clean copy only.
const CLEAN_MARK: &str = "[failed in the project folder";

/// How long a project's clean copy (with its whole build) is kept after its last use.
const CLEAN_KEPT: Duration = Duration::from_secs(3 * 86400);

/// Run a check that failed in `project` once more on a clean copy of the last commit, when `loose` holds a step that can be judged there
/// (blocks for as long as a whole build takes: the check's thread only). `links` = the board's `Clean-links:`, in the copy while the check runs.
#[allow(clippy::too_many_arguments)]
pub(super) fn clean_run(project: &str, command: &str, links: &[String], r: &crate::gate::CheckResult, loose: &LooseBy, limit: Duration, cancel: &std::sync::atomic::AtomicBool, turn: &dyn Fn(bool)) -> Clean {
    let mut others: Vec<&str> = loose.values().filter(|l| l.clean_tells()).flat_map(|l| &l.others).map(String::as_str).collect();
    if others.is_empty() || !crate::gate::clean_worth(r, command, project) { return Clean::No; }
    others.sort(); others.dedup();
    let root = std::path::Path::new(project);
    let lock = crate::worktree::clean_lock(root);
    /// The last clean run of each project: when it ended, its command and commit, the result.
    static LAST: Mutex<Option<HashMap<String, (std::time::Instant, String, String, crate::gate::CheckResult)>>> = Mutex::new(None);
    /// Until when the check that has each project's clean copy may take: past that its thread hangs, and so does whoever waits for it.
    static HELD: Mutex<Option<HashMap<String, std::time::Instant>>> = Mutex::new(None);
    let asked = std::time::Instant::now();
    let mut said = asked;
    // (Another check may hold it for as long as a whole build: "Stop check" works meanwhile.)
    let _held = loop {
        match lock.try_lock() {
            Ok(g) => break g,
            Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) if cancel.load(Ordering::Relaxed) => return Clean::Stopped,
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(200)),
        }
        if said.elapsed() >= Duration::from_secs(5) {
            said = std::time::Instant::now();
            if HELD.lock().unwrap().as_ref().and_then(|h| h.get(project)).is_none_or(|t| said < *t) { turn(false); }
        }
    };
    HELD.lock().unwrap().get_or_insert_default().insert(project.to_string(), std::time::Instant::now() + limit + Duration::from_secs(crate::board::LOST_GRACE_SECS));
    turn(true);
    struct Links<'a>(&'a std::path::Path);
    impl Drop for Links<'_> { fn drop(&mut self) { if let Err(e) = crate::worktree::unlink_clean(self.0) { eprintln!("clean copy: {e}"); } } }
    let _links = Links(root);
    let (dir, sha) = match crate::worktree::clean_copy(root, links) { Ok(c) => c, Err(e) => { eprintln!("clean copy: {e}"); return Clean::No } };
    // Several steps failed at once and waited here for each other: the same command on the same commit stands for all of them.
    let same = LAST.lock().unwrap().get_or_insert_default().get(project).filter(|l| l.0 >= asked && l.1 == command && l.2 == sha).map(|l| l.3.clone());
    let mut c = match same {
        Some(c) => c,
        None => {
            let Some(c) = crate::gate::run_clean(&dir.to_string_lossy(), command, limit, cancel) else { return Clean::Stopped };
            LAST.lock().unwrap().get_or_insert_default().insert(project.to_string(), (std::time::Instant::now(), command.to_string(), sha.clone(), c.clone()));
            c
        }
    };
    if c.passed() {
        c.tail = format!("{CLEAN_MARK}, where other chats' files are not committed ({}{}); passed on a clean copy of the last commit, {sha}]\n{}", others[..others.len().min(12)].join(", "), if others.len() > 12 { ", ..." } else { "" }, c.tail);
        return Clean::Passed(c);
    }
    // (A program that isn't there: most likely one that git ignores, so it says nothing about the commit.)
    if !matches!(c.outcome, crate::gate::Outcome::Exited(_)) || crate::gate::not_found(&c.tail) { return Clean::No; }
    match crate::worktree::clean_lacks(root, &dir, &c.tail) {
        Some(what) => {
            let named = links.iter().find(|l| crate::worktree::within(&what, l));
            let unlinked = named.map(|l| format!("the board's `Clean-links:` line names `{l}`, but it wasn't linked: {}; tell the user", crate::worktree::cant_link(root, &dir, l).ok().flatten().unwrap_or("git gave no answer")));
            let end: Vec<&str> = c.tail.lines().rev().take(40).collect();
            Clean::Lacks { what, end: end.into_iter().rev().collect::<Vec<_>>().join("\n"), unlinked }
        }
        None => {
            // (At the end, which is the part of the output that the chat and the triage get.)
            let live: Vec<&str> = links.iter().map(String::as_str).filter(|l| dir.join(l).exists()).collect();
            if !live.is_empty() { c.tail += &format!("\n[not from the commit but as they are in the project folder now, with work that isn't committed: {}]", live.join(", ")); }
            Clean::Failed(sha, c)
        }
    }
}

/// A chat's `touched` list names `f` (lower case, `/`), itself or by a folder or wildcard of a shell command. These are paths from the project
/// folder: `readme.md` is the one there, not one of that name in any folder as on a `Files:` line.
fn claims(touched: &[String], f: &str) -> bool {
    touched.iter().any(|t| { let t = t.replace('\\', "/").trim_end_matches('/').to_lowercase(); crate::gate::in_scope(if t.contains('/') { f } else { f.split('/').next().unwrap_or(f) }, &[t]) })
}

/// The steps of a failed shared run that passed on the clean copy, and the rest, whose failure it stays.
fn clean_split(steps: &[(u32, f64)], loose: &LooseBy, clean: &Clean) -> (Vec<u32>, Vec<(u32, f64)>) {
    let through = |id: u32| matches!(clean, Clean::Passed(_)) && loose.get(&id).is_some_and(|l| l.clean_tells());
    (steps.iter().map(|s| s.0).filter(|id| through(*id)).collect(), steps.iter().filter(|s| !through(s.0)).copied().collect())
}
/// What each step of a failed shared run gets: the `rest` its share of the failure (`run_parts`) with a word on other chats' files, the
/// `cleared` ones their pass on the clean copy with the reviewer's word (`review`; None = the step isn't this run's any more).
/// Whose failure it is goes by the files the shared run named, not the clean one's: that one may name files only because something git ignores is missing.
fn split_parts(rest: &[u32], cleared: &[u32], owners: &[u32], triage: &HashMap<u32, crate::gate::Triage>, loose: &LooseBy, clean: &Clean, review: impl Fn(u32, &crate::gate::CheckResult) -> Option<Option<crate::gate::Verdict>>) -> Vec<RunPart> {
    let mut per = run_parts(rest, owners, triage);
    for p in &mut per { p.note = loose.get(&p.id).and_then(|l| clean.note(l)); }
    if let Clean::Passed(c) = clean {
        per.extend(cleared.iter().filter_map(|&id| Some(RunPart { id, verdict: review(id, c)?, triage: None, waits: false, result: Some(c.clone()), note: None })));
    }
    per
}

/// One line per answer of the reviewer or the triage call in `board-verdicts.log` (90 days), to see later how good they are.
fn log_verdict(project: &str, step: String, chat: Option<&String>, kind: &str, answer: String, check: &str) {
    if PASSIVE.load(Ordering::Relaxed) { return; }
    let _ = crate::util::log_line(&data_dir().join("board-verdicts.log"), &json!({ "at": now_ms().round(), "project": project, "step": step, "chat": chat, "kind": kind, "answer": answer, "check": check }), 90.0 * 86400e3);
}
fn verdict_word(v: &crate::gate::Verdict) -> String {
    use crate::gate::Verdict as V;
    match v { V::Done => "done".into(), V::Unverified(w) => format!("done, unverified: {w}"), V::Review(w) | V::Doubt(w) => format!("review: {w}"), V::Unavailable(w) => format!("no answer: {w}") }
}
fn triage_word(t: Option<&crate::gate::Triage>) -> String {
    use crate::gate::Triage as T;
    match t { Some(T::Mine) => "mine".into(), Some(T::Other(w)) => format!("other: {w}"), Some(T::Flaky(w)) => format!("flaky: {w}"), None => "no answer".into() }
}

/// What each step of a failed shared run gets: `owners` = the steps the failure went to (`gate::blame`), `triage` = what the triage
/// call made of it for those it was asked about. A failure that is nothing in the code ("flaky": a locked file, the network) is
/// nobody's: every step goes back for one more run, none waits on another and none gets a fix prompt. Else (also when the triage
/// called it a step's own code for one of them) the owners are decided on their triage and the rest wait for them.
pub(super) fn run_parts(ids: &[u32], owners: &[u32], triage: &HashMap<u32, crate::gate::Triage>) -> Vec<RunPart> {
    let mut flaky: Vec<(&u32, &crate::gate::Triage)> = triage.iter().filter(|(_, t)| matches!(t, crate::gate::Triage::Flaky(_))).collect();
    flaky.sort_by_key(|x| *x.0);
    // (Some of it is a step's own code, by the triage's word: that step fixes, and each is decided on its own word.)
    if triage.values().any(|t| *t == crate::gate::Triage::Mine) { flaky.clear(); }
    match flaky.first() {
        Some((_, f)) => ids.iter().map(|id| RunPart { id: *id, verdict: None, triage: Some((*f).clone()), waits: false, result: None, note: None }).collect(),
        None => ids.iter().map(|id| RunPart { id: *id, verdict: None, triage: triage.get(id).cloned(), waits: !owners.contains(id), result: None, note: None }).collect(),
    }
}

/// Where step `step`'s chat runs: its git worktree for a `Worktree: yes` step (made if it isn't there yet), else the project folder.
pub(super) fn step_dir(project: &str, step: &crate::board::Step) -> Result<String, String> {
    if !step.worktree { return Ok(project.to_string()); }
    crate::worktree::create(std::path::Path::new(project), step.id).map(|p| p.to_string_lossy().into_owned())
}

/// Where step `id`'s check runs and its fixes go: the worktree of a `Worktree: yes` step that has one, else the project folder.
/// `board` = what `step_board` says. `Err` = another folder is in the worktree's place (`worktree::own`): nothing runs there, nor in the project instead.
pub(super) fn step_run_dir(project: &str, board: &Result<Option<crate::board::Board>, String>, id: u32) -> Result<String, String> { step_dir_by(project, board, id, crate::worktree::own) }
/// `step_run_dir` for a message to the step's chat (a fix, "Retry"): a worktree that is gone is made again when its branch isn't merged. Not for a chat
/// that ran outside it (`cwd`; None = a new chat, or not known): a "Resolve" chat that was started without one (`resolve_dir`) has its session in the project folder.
fn step_chat_dir(project: &str, board: &Result<Option<crate::board::Board>, String>, id: u32, cwd: Option<&str>) -> Result<String, String> {
    let at = std::path::Path::new(project);
    if cwd.is_some_and(|c| crate::worktree::project_of(std::path::Path::new(c), id).is_none()) && !crate::worktree::dir(at, id).exists() { return Ok(project.to_string()); }
    step_dir_by(project, board, id, crate::worktree::own_again)
}
fn step_dir_by(project: &str, board: &Result<Option<crate::board::Board>, String>, id: u32, find: fn(&std::path::Path, u32) -> Result<Option<PathBuf>, String>) -> Result<String, String> {
    // (No telling: a worktree that is there was made for the step.)
    let own = match board { Ok(b) => b.as_ref().and_then(|b| b.step(id)).is_some_and(|s| s.worktree), Err(_) => true };
    let wt = if own { find(std::path::Path::new(project), id)? } else { None };
    Ok(wt.map_or_else(|| project.to_string(), |w| w.to_string_lossy().into_owned()))
}
/// What is in the place of step `id`'s worktree, for a look at it and not to run anything there.
/// The commit that step `id`'s branch is at (asked in its worktree when it has one: git may be off in the project folder). None = no such branch, or git can't tell.
fn branch_tip(project: &str, id: u32) -> Option<String> {
    git_read(&own_run_dir(project, id).unwrap_or_else(|| project.to_string()), &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{}", crate::worktree::branch_name(id))]).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}
fn own_run_dir(project: &str, id: u32) -> Option<String> { crate::worktree::there(std::path::Path::new(project), id).map(|w| w.to_string_lossy().into_owned()) }
/// Where a "Resolve" chat of `step` runs, and is that its worktree? None is made here: with it gone, what there is lies in the project folder.
fn resolve_dir(project: &str, step: &crate::board::Step) -> Result<(String, bool), String> {
    let at = std::path::Path::new(project);
    let wt = if step.worktree && crate::worktree::dir(at, step.id).exists() { crate::worktree::own(at, step.id)? } else { None };
    Ok(wt.map_or_else(|| (project.to_string(), false), |w| (w.to_string_lossy().into_owned(), true)))
}
/// `gate::run_until` in what `step_run_dir` says.
fn run_there(dir: &Result<String, String>, command: &str, limit: Duration, cancel: &std::sync::atomic::AtomicBool, skip_warnings: bool) -> Option<crate::gate::CheckResult> {
    match dir {
        Ok(d) => crate::gate::run_until(d, command, limit, cancel, skip_warnings),
        Err(why) => Some(crate::gate::CheckResult { outcome: crate::gate::Outcome::NotStarted(why.clone()), tail: String::new(), files: vec![] }),
    }
}

/// A listed chat is on the step: it works, waits for the user, or waits for the usage limit to reset.
pub(super) fn chat_on_it(t: &crate::board::Task) -> bool {
    use crate::board::TaskState as T;
    t.session.is_some() && matches!(t.state, T::Running | T::NeedsYou | T::Paused)
}

/// Step `id` as written in the file ("7.2", "124") when its board isn't at hand: a guess that `Board::step_ref` agrees with on every
/// board with feature headings (ids from 1000 up are feature*1000 + n there); a board without them may number a step 1234 itself.
pub(super) fn sref(id: u32) -> String { if id < 1000 { id.to_string() } else { format!("{}.{}", id / 1000, id % 1000) } }
/// Step `id` as prompts and toasts name it: "7.2 (Quick replies 2/3)" for a step of a feature, the written number alone ("124") for one
/// above every feature heading. The internal id (7002) never shows.
pub(super) fn step_name(board: &crate::board::Board, id: u32) -> String {
    if board.feature_of(id).is_some() && board.step(id).is_some() { format!("{} ({})", board.step_ref(id), board.step_label(id)) } else { board.step_ref(id) }
}
/// Step `id`'s heading with status `mark` as it reads in the file: "`## [x] 2.` (the one under `# Feature 7`)" for step 7.2, "`## [x] 124.`".
pub(super) fn heading_text(board: &crate::board::Board, id: u32, mark: char) -> String {
    match board.feature_of(id) { Some(f) => format!("`## [{mark}] {}.` (the one under `# Feature {}`)", id % 1000, f.num), None => format!("`## [{mark}] {id}.`") }
}

/// The message that sends a step's own chat on from where it stopped (the board's "Retry"; `gate::Action::Resume`).
fn carry_on_text(board: &crate::board::Board, step: &crate::board::Step) -> String {
    let id = step.id;
    let what = if board.feature_of(id).is_some() { format!("{}: {}", board.step_label(id), step.title) } else { step.title.clone() };
    format!("Carry on with board step {} ({what}) from where you stopped. {} {}", board.step_ref(id), done_clause(board, id), crate::board::UNFINISHED)
}

/// The message a "Resolve" chat of a step starts with. Who ticks the step off is said as for any step chat (`done_clause`): the gate
/// looks at a step's newest chat, so a chat that ticks itself off would let the next steps start before its check. `in_wt` = it runs in
/// the step's worktree; a `Worktree: yes` step without one has nothing the gate could merge, so there the chat ticks it off.
fn resolve_text(board: &crate::board::Board, step: &crate::board::Step, project: &str, in_wt: bool) -> String {
    let rel = crate::board::REL_PATH;
    let finish = if step.worktree && !in_wt { format!("When the step is truly done, change its heading in {rel} to {}.", heading_text(board, step.id, 'x')) } else { done_clause(board, step.id) };
    let main = if in_wt { format!("\n\nThe main project folder is {project}; its board file ({rel}) is there, not here.") }
        else if step.worktree { format!("\n\nThis step had a git worktree of its own, which isn't there. If its branch {0} still exists and isn't merged, the step's work is on it, and the step's check is refused while that is so: merge {0} here before you change the heading, or, when the work here replaces it, rename it (`git branch -m {0} old/{0}`).", crate::worktree::branch_name(step.id)) }
        else { String::new() };
    format!("Resolve board step {}: {}\n\n{}\n\n---\nThis step of the project board ({rel}) is stuck or half done, and another chat may still be working on it. \
        Your job is to get it resolved: look at the repo (git status, git log, the files this step names) and check what is really finished. \
        If another chat is editing the same files right now, don't undo its work: finish only what is missing. Complete what is left and verify it. {} {}{main}",
        step_name(board, step.id), step.title, if step.body.is_empty() { "(No details were written for this step.)" } else { &step.body }, finish, crate::board::UNFINISHED)
}

/// The message a "Plan" chat starts with. `exists` = the project has a board already.
fn plan_text(goal: &str, exists: bool) -> String {
    format!("Plan this as steps on the project board, for work that will take several sessions. Don't start the work itself.\n\n{goal}\n\n---\n{}\n{}",
        crate::board::FORMAT,
        if exists { "The board already exists: keep its steps, numbers, statuses and any feature and stage headings exactly as they are, and add the plan as a new `# Feature` after them, its steps numbered from 1. Every new step gets its `Files:` line. The plan's stages are its own, as few as possible: a step with a readable `Files:` line and no `Needs:` line doesn't wait for the stages above it." } else { "Create BOARD.md." })
}

/// What a step's chat is told about finishing: with a check the dashboard marks the step done once it passes, else the chat marks it.
pub(super) fn done_clause(board: &crate::board::Board, id: u32) -> String { done_clause_j(board, id, judge_on()) }
/// `done_clause` with the reviewer on or off (`judge`): with it no chat ticks its own step off, and its last message is what gets read.
pub(super) fn done_clause_j(board: &crate::board::Board, id: u32, judge: bool) -> String {
    let rel = crate::board::REL_PATH;
    let report = if judge { " A reviewer then reads your last message to decide whether the step is done or needs a person to look, so say plainly in it what you did, what you verified and what is left." } else { "" };
    if board.step(id).is_some_and(|s| s.worktree) {
        let b = crate::worktree::branch_name(id);
        let check = board.check_for(id).map(|c| format!("runs `{c}` here, then ")).unwrap_or_default();
        return format!("This folder is a git worktree on branch {b}. When it's finished and verified, commit all of it on this branch (nothing may stay uncommitted) and stop: the dashboard {check}merges {b} into the main tree and marks the step done itself, so don't change its heading in {rel} (the last paragraph is for a step you can't finish).{report}");
    }
    match board.check_for(id) {
        Some(cmd) => format!("When it's finished and verified, stop: the dashboard runs `{cmd}` itself and marks the step done when it passes, so don't change its heading in {rel} (the last paragraph is for a step you can't finish).{report}"),
        None if judge => format!("When it's finished and verified, stop: the dashboard marks the step done itself, so don't change its heading in {rel} (the last paragraph is for a step you can't finish).{report}"),
        None => format!("When it's finished and verified, change its heading in {rel} from `## [~] {}.` to {}.", if board.feature_of(id).is_some() { id % 1000 } else { id }, heading_text(board, id, 'x')),
    }
}

/// The context (tokens) a step chat of board `b` should stay under: its notes' `Context-cap:` line, else `board::DEFAULT_CONTEXT_CAP`; None = `off`.
pub(super) fn step_cap(b: &crate::board::Board) -> Option<u64> { match b.context_cap { Some(0) => None, Some(n) => Some(n), None => Some(crate::board::DEFAULT_CONTEXT_CAP) } }

/// The two notes about its size a step chat can get, each with the limit it is held to (`cap_due`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CapNote { /** past 75% of the cap, high and xhigh steps only: commit and review while there is room (`early_note`) */ Early(u64), /** past the cap: wrap up (`cap_note`) */ Wrap(u64) }
impl CapNote {
    /// The chat-meta key that says a chat got this note.
    fn key(self) -> &'static str { match self { CapNote::Early(_) => "capEarly", CapNote::Wrap(_) => "capTold" } }
}

/// The note step `id`'s chat gets now: its turn is running (`live`: a note sent between turns would start a new one), the context its
/// latest call read is past the board's cap, or 75% of its model's `window` when that is less (or 75% of that limit), it didn't get that note before (`told` = the early one, the wrap-up) and the
/// step isn't done (an old step's chat you talk to again is left alone). After the wrap-up there is no early note any more.
pub(super) fn cap_due(b: &crate::board::Board, id: u32, context: u64, window: Option<u64>, live: bool, told: (bool, bool)) -> Option<CapNote> {
    if told.1 || !live { return None; }
    let cap = crate::chat::size_limit(step_cap(b)?, window);
    let step = b.step(id).filter(|s| s.status != crate::board::Status::Done)?;
    if context > cap { return Some(CapNote::Wrap(cap)); }
    (!told.0 && context > cap / 4 * 3 && matches!(step.effort.as_deref(), Some("high" | "xhigh"))).then_some(CapNote::Early(cap))
}

/// The first note, at 75% of the cap: a chat can't see its own size, and one that hears of it only at the cap mostly skips its code review.
/// Many chats read this much before their first edit: one with nothing to review just goes on.
pub(super) fn early_note(b: &crate::board::Board, id: u32, context: u64, cap: u64) -> String {
    format!("{}this chat (board step {}) is at {}k tokens of context; past {}k it will be told to hand the rest to a new step. Stop adding now: finish the edit under way, commit what passes the checks, and run the code review this step calls for on it now, while there is room to fix what it finds. Then go on with what is left. If nothing is changed yet, or all of it is reviewed already, just carry on and keep the rest small.",
        crate::transcript::DASH_NOTE, step_name(b, id), context.div_ceil(1000), (cap + 500) / 1000)
}

/// The note a step chat past its board's cap gets in its running turn: wrap up, and hand what is left to a new step by `board::UNFINISHED`.
/// The turn reads it at its next tool boundary, which may be after the work is all done: then it adds no step.
pub(super) fn cap_note(b: &crate::board::Board, id: u32, context: u64, cap: u64) -> String {
    format!("{}this chat (board step {}) is at {}k tokens of context, past the {}k allowed for this step's chat, and every further call re-reads all of it. Wrap up now: finish the edit under way, make sure it builds, commit what works, then hand what is left to a new step as the next paragraph says, and stop. A code review this step's effort calls for that hasn't run is work left: name it in the new step with the commit hashes. A real problem you found and aren't fixing gets its own step, as your rules say; this note doesn't change that. List every symptom that is still open, side notes too. If nothing is left, the review included, finish as the step's text says and add no new step. {}",
        crate::transcript::DASH_NOTE, step_name(b, id), context.div_ceil(1000), (cap + 500) / 1000, crate::board::UNFINISHED)
}

/// Step chats that got a note about the cap in this run (with `CapNote::key`), until their chat-meta write lands (a state pass may come first).
static CAP_TOLD: Mutex<Vec<(String, &'static str)>> = Mutex::new(Vec::new());
/// Which notes chat `sid` got: (the early one, the wrap-up).
fn cap_told(sid: &str) -> (bool, bool) {
    let meta = chat_meta(sid);
    let sent = CAP_TOLD.lock().unwrap();
    let got = |n: CapNote| sent.iter().any(|x| x.0 == sid && x.1 == n.key()) || meta.get(n.key()).is_some_and(|v| !v.is_null());
    (got(CapNote::Early(0)), got(CapNote::Wrap(0)))
}

/// What the reviewer is told about the files a step's chat changed (`list` of `n` paths). The list comes from its Edit/Write calls and from what the
/// log, the disk and git show of its shell commands (`code::Parser::touched`), so it is only a lower bound: a script that doesn't name its files,
/// a subagent or an MCP tool (Roblox Studio) changes files it never sees.
pub(super) fn changed_fact(list: &str, n: usize) -> String {
    let note = "edits by shell commands and scripts are seen only in part, those by subagents or MCP tools are not seen, so a file missing here is no sign it wasn't changed";
    if n == 0 { format!("Files its chat changed, with its file tools or through the shell: none seen ({note}).") } else { format!("Files its chat changed at some point, with its file tools or through the shell ({n}; an edit it undid later still counts; {note}): {list}") }
}

/// The step's heading, for the reviewer. With the reviewer on no chat ticks its own step off (`done_clause_j`): [~] is how a finished step looks.
pub(super) fn heading_fact(s: crate::board::Status) -> String {
    use crate::board::Status;
    format!("The step's heading on the board is now {}.", match s { Status::Done => "[x] (its chat ticked it off itself)", Status::Working => "[~], as expected: chats are told to leave it, and the dashboard ticks the step off itself once this review says done", Status::Todo => "[ ] (to do)" })
}

/// What the reviewer is told about the files a step's chat changed outside the step's own (`out`, lower case): which of them belong to
/// another step that isn't done (a collision with that step's work, worked out here from the `Files:` lines) and which belong to nobody.
pub(super) fn scope_facts(board: &crate::board::Board, id: u32, out: &[String]) -> Vec<String> {
    use crate::board::Status;
    let (mut owned, mut free) = (vec![], vec![]);
    for f in out.iter().take(40) {
        let owners: Vec<String> = board.steps.iter().filter(|s| s.id != id && s.status != Status::Done && s.files.as_ref().is_some_and(|fl| crate::gate::in_scope(f, fl)))
            .map(|s| format!("step {} ({}, {})", board.step_ref(s.id), s.title, if s.status == Status::Working { "in progress" } else { "to do" })).collect();
        if owners.is_empty() { free.push(f.clone()); } else { owned.push(format!("{f} -> {}", owners.join(" and "))); }
    }
    let mut v = vec![];
    if !owned.is_empty() { v.push(format!("Changed outside its own files, in files that belong to another step that isn't done: {}", owned.join("; "))); }
    if !free.is_empty() { v.push(format!("Changed outside its own files, in files no open step owns: {}{}", free.join(", "), if out.len() > 40 { " and more" } else { "" })); }
    v
}

/// One commit, as the reviewer hears about it. `files` are relative to the folder git was asked in, lower case (a rename = its old and its new path).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Commit { pub id: String, /** ms */ pub at: f64, pub subject: String, pub files: Vec<String> }

/// What git shows about the folder a step's chat worked in: its state right now and the commits since a moment (newest first).
pub(super) struct GitFacts { dir: std::path::PathBuf, status: crate::git::Status, pub commits: Vec<Commit> }

/// One short git call that only reads. None = it failed.
fn git_read(dir: &str, args: &[&str]) -> Option<String> {
    crate::git::may_run(std::path::Path::new(dir)).ok()?;
    let mut c = std::process::Command::new("git");
    #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
    let no_fetch = crate::git::NO_LAZY_FETCH;
    c.arg("-C").arg(dir).env("GIT_TERMINAL_PROMPT", "0").env(no_fetch.0, no_fetch.1).args(crate::git::SAFE).args(["--no-optional-locks", "-c", "core.quotePath=false"]);
    c.args(args);
    match run_timeout(c, None, crate::git::limit(30)) { Some((true, out, _)) => Some(String::from_utf8_lossy(&out).into_owned()), _ => None }
}
/// The state of `dir`, every untracked file by its own name (a new folder's ignored files, and paths that never existed, must not pass for
/// changed ones), and git's raw answer.
fn git_state(dir: &str) -> Option<(crate::git::Status, String)> {
    let prefix = crate::git::locate(dir)?.prefix;
    let raw = crate::git::look(std::path::Path::new(dir), &["--branch", "--no-renames", "--untracked-files=all", "--", "."], |a| git_read(dir, a).ok_or_else(String::new)).ok()?;
    let mut status = crate::git::parse(&raw);
    status.prefix = prefix;
    Some((status, raw))
}
/// The files in `dir` with uncommitted changes, from there (lower case, `/`).
pub(super) fn uncommitted_in(dir: &str) -> Vec<String> {
    git_state(dir).map(|(s, _)| s.files.iter().filter_map(|f| f.strip_prefix(s.prefix.as_str())).map(String::from).collect()).unwrap_or_default()
}

impl GitFacts {
    /// Asks git (three short calls: the check's thread only). None = there is nothing to go by: `since` (ms) is unknown, no repo, or git failed.
    pub(super) fn read(dir: &str, since: f64) -> Option<GitFacts> {
        if since <= 0.0 { return None; }
        let (status, raw) = git_state(dir)?;
        // (Before the first commit `git log` is an error.)
        let log = if raw.contains("# branch.oid (initial)") { String::new() } else {
            git_read(dir, &["log", &format!("--since={}", (since / 1000.0).floor() as u64), "--no-renames", "--no-color", "--no-show-signature", "--relative", "--name-only", "--format=%x00%h%x00%ct%x00%s"])?
        };
        let commits = crate::git::records(&log).into_iter().filter_map(|[id, at, rest]| {
            // (The subject, then the files.)
            let mut lines = rest.lines();
            let subject = lines.next()?.to_string();
            Some(Commit { id: id.into(), at: at.parse::<f64>().ok()? * 1000.0, subject, files: lines.filter(|l| !l.is_empty()).map(str::to_lowercase).collect() })
        }).filter(|c| !c.files.is_empty()).collect(); // no files: a merge, or a commit elsewhere in the repo
        Some(GitFacts { dir: dir.into(), status, commits })
    }

    /// Whether `path` (as in `ChatChanges`) really changed since `start` (ms): it is in a commit since then, or it has uncommitted changes and
    /// was written after it (one that is gone has no time and counts). Not a path outside the folder, an ignored file or an existing folder.
    pub(super) fn changed(&self, path: &str, start: f64) -> bool {
        let low = path.to_lowercase();
        if low.is_empty() || low.contains(':') || low.starts_with('/') || low.split('/').any(|p| p == "..") { return false; }
        let meta = fs::metadata(self.dir.join(path)).ok();
        if meta.as_ref().is_some_and(|m| m.is_dir()) { return false; }
        // A folder that was deleted or moved away: the files that were in it.
        // `src/*.rs` (from an `rm` or a `sed -i`): the files it names; without a `/` only those right in this folder.
        let wild = meta.is_none() && low.contains('*');
        let hit = |f: &str| f == low || (meta.is_none() && f.strip_prefix(low.as_str()).is_some_and(|r| r.starts_with('/')))
            || (wild && (low.contains('/') || !f.contains('/')) && crate::gate::in_scope(f, std::slice::from_ref(&low)));
        // (Commit times are whole seconds.)
        if self.commits.iter().any(|c| c.at >= (start / 1000.0).floor() * 1000.0 && c.files.iter().any(|f| hit(f))) { return true; }
        // Copied or moved here: the file keeps its old modified time, but not (a copy) its created time.
        let fresh = |m: &fs::Metadata| [m.modified(), m.created()].into_iter().flatten().filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).any(|t| t.as_secs_f64() * 1000.0 >= start);
        match &meta {
            Some(m) => self.status.dirty(&low) && fresh(m),
            // Other wildcards can't be matched here: such a path stays, as without git.
            None => self.status.files.iter().filter_map(|f| f.strip_prefix(self.status.prefix.as_str())).any(|f| hit(f) && fs::metadata(self.dir.join(f)).map_or(true, |m| fresh(&m)))
                || low.contains(['?', '[', '{']),
        }
    }

    /// `ch` without the out-of-scope paths that did not really change (`touched` is partly guessed from shell commands). The step's own files stay.
    pub(super) fn real(&self, ch: &ChatChanges, start: f64) -> ChatChanges {
        let (out_of_scope, dropped): (Vec<String>, Vec<String>) = ch.out_of_scope.iter().cloned().partition(|p| self.changed(p, start));
        ChatChanges { touched: ch.touched.iter().filter(|t| !dropped.contains(t)).cloned().collect(), out_of_scope }
    }

    /// How many of these paths have changes that aren't committed.
    pub(super) fn uncommitted(&self, touched: &[String]) -> usize { touched.iter().filter(|t| self.status.dirty(&t.to_lowercase())).count() }
}

/// What the reviewer is told about the commits made since the step's chat started, those with the step's own files (`own`) first. None = no commits.
pub(super) fn commits_fact(commits: &[Commit], own: Option<&[String]>) -> Option<String> {
    const COMMITS: usize = 10;
    const FILES: usize = 6;
    if commits.is_empty() { return None; }
    let is_own = |f: &String| own.is_some_and(|o| crate::gate::in_scope(f, o));
    let (mine, rest): (Vec<&Commit>, Vec<&Commit>) = commits.iter().partition(|c| c.files.iter().any(is_own));
    let one = |c: &&Commit| {
        let (a, b): (Vec<&String>, Vec<&String>) = c.files.iter().partition(|f| is_own(f));
        let files: Vec<&str> = a.into_iter().chain(b).take(FILES).map(String::as_str).collect();
        format!("{} \"{}\" ({}{})", c.id, clip(&c.subject, 90), files.join(", "), if c.files.len() > FILES { format!(" and {} more", c.files.len() - FILES) } else { String::new() })
    };
    let list: Vec<String> = mine.iter().chain(&rest).take(COMMITS).map(one).collect();
    Some(format!("Commits made in this folder since the step's chat started ({}; other chats' commits may be among them), with their files: {}{}", commits.len(), list.join("; "),
        if commits.len() > COMMITS { format!("; and {} more commits", commits.len() - COMMITS) } else { String::new() }))
}

/// What the reviewer is told where git is off (`trust`): no word about commits must not pass for "nothing was committed".
pub(super) fn git_off_fact(dir: &str) -> Option<String> {
    crate::trust::asks(std::path::Path::new(dir)).then(|| "The dashboard doesn't run git in this folder until the user says that they trust it, so nothing here can show whether the step's work is committed.".into())
        .or_else(|| crate::git::far(std::path::Path::new(dir)).err().map(|f| format!("The dashboard runs no git in this folder, so nothing here can show whether the step's work is committed. {}", f.why)))
}

/// What the reviewer is told when the step's own files (`own`) are Roblox Studio code: named `studio/...`, with no such folder in `dir`.
pub(super) fn studio_fact(own: &[String], dir: &std::path::Path) -> Option<String> {
    let v: Vec<&str> = own.iter().map(String::as_str).filter(|f| *f == "studio" || f.starts_with("studio/")).collect();
    if v.is_empty() || dir.join("studio").is_dir() { return None; }
    Some(format!("Of the step's own files, these are Roblox Studio code: {}. They live in the Studio place, not on disk and not in git, so no fact here can show whether they changed.", v.join(", ")))
}

/// Did a chat change a file in `dir`, or commit there, after `since` (ms)? By the calls in its transcript (`log`) that ended after that, also a
/// background command from before it: what its file tools wrote, what its shell commands name (`rm`, `sed -i`), and what the log, the disk and git show
/// of them (`code::Parser::look`: a commit of older edits too; here: new files git doesn't have yet). Reading and answering is nothing; what
/// subagents and MCP tools change isn't seen, nor what a background command did that was stopped
/// or still runs (a server would have the check run again for ever). May run git.
pub(super) fn new_work(log: &str, since: f64, dir: &str, chat: &str, repos: &mut crate::changes::Repos) -> bool {
    use crate::changes::is_shell;
    let (mut lines, mut calls): (Vec<Value>, HashMap<String, usize>) = (vec![], HashMap::new());
    let mut named: Vec<String> = vec![];
    // The shell commands that did something after `since`: text, folder, PowerShell, and from when to when.
    let mut ran: Vec<(String, String, bool, f64, f64)> = vec![];
    let (mut shells, mut early, mut late) = (crate::changes::Shells::default(), HashSet::<String>::new(), vec![]);
    let mut p = crate::code::Parser::default();
    let blocks = |e: &Value, kind: &str| -> Vec<Value> { e["message"]["content"].as_array().into_iter().flatten().filter(|c| c["type"] == kind).cloned().collect() };
    let shell = |call: &Value, id: &str, from: f64, to: f64| blocks(call, "tool_use").into_iter().find(|c| c["id"] == id && c["name"].as_str().is_some_and(is_shell))
        .map(|c| (c["input"]["command"].as_str().unwrap_or("").to_string(), call["cwd"].as_str().filter(|c| !c.is_empty()).unwrap_or(dir).to_string(), c["name"] == "PowerShell", from, to));
    for l in log.lines().filter(|l| ["\"tool_use\"", "\"tool_result\"", "<task-notification"].iter().any(|k| l.contains(k))) {
        let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
        if e["type"] == "assistant" {
            for c in blocks(&e, "tool_use") { if let Some(id) = c["id"].as_str() { calls.insert(id.into(), lines.len()); shells.call(&e, &c); } }
            lines.push(e);
            continue;
        }
        let at = e["timestamp"].as_str().and_then(crate::util::parse_iso);
        let after = at.is_some_and(|t| t > since);
        // (The word that a command is over may come twice; the first one counts.)
        for mut run in shells.ended(&e) {
            let Some(call) = calls.get(&run.id).map(|i| &lines[*i]).filter(|_| after) else { continue };
            run.start = run.start.max(since);
            ran.extend(shell(call, &run.id, run.start, run.end));
            // Launched before `since` (`p` has the others): what it names it may have changed only now.
            if early.contains(&run.id) { crate::changes::add_touched(&mut named, call, dir); late.push(run); }
        }
        for c in blocks(&e, "tool_result") {
            let Some((id, call)) = c["tool_use_id"].as_str().and_then(|id| Some((id, &lines[*calls.get(id)?]))) else { continue };
            // (What runs on in the background is over later.)
            if shells.result(&e, &c).is_some_and(|r| r.background) && !after { early.insert(id.into()); }
            if !after { continue; }
            let cmd = shell(call, id, since, at.unwrap_or(since));
            // A command that failed can have changed files before that (`rm a.rs && cargo test`); one that was refused never ran.
            // (Whether it did can't always be told, a new file it deleted for one: then once more it is.)
            if c["is_error"] == true && (cmd.is_none() || never_ran(&c)) { continue; }
            crate::changes::add_touched(&mut named, call, dir);
            p.feed(call);
            ran.extend(cmd.map(|x| { let from = call["timestamp"].as_str().and_then(crate::util::parse_iso).unwrap_or(since).max(since); (x.0, x.1, x.2, from, x.4) }));
        }
        if after { p.feed(&e); }
    }
    // (Named from `dir`; what lies elsewhere has a full path. The board is every chat's to write, and no check is about it.)
    let here = |v: &[String]| v.iter().any(|f| f != "board.md" && !f.starts_with('/') && !f.contains(':') && !f.starts_with(".."));
    if here(&named) { return true; }
    if ran.is_empty() { return false; }
    let mut unanswered = false;
    let mut found: Vec<String> = vec![];
    for run in &mut late {
        match repos.more(chat, run, |_| Some(HashSet::new())) { Some(f) => found.extend(f.files.into_iter().map(|f| f.path).chain(f.rest)), None => unanswered = true }
    }
    p.look(chat, repos, Duration::from_secs(5));
    let mut shell = vec![];
    crate::changes::add_shell_paths(&mut shell, &found, dir);
    crate::changes::add_shell_paths(&mut shell, &p.touched, dir);
    if here(&shell) { return true; }
    // A new file that git doesn't have yet (`> notes.md`, a script's output), written while such a command ran that names it or runs a script.
    // (Another chat's shell or the check itself can have written it: that can't be told, and costs one more check.)
    let new = git_read(dir, &["ls-files", "--others", "--exclude-standard", "-z"]);
    unanswered |= new.is_none() || p.open();
    for f in new.iter().flat_map(|l| l.split('\0')).filter(|f| !f.is_empty() && here(&[f.to_lowercase()])) {
        let full = format!("{}/{f}", dir.replace('\\', "/").trim_end_matches('/'));
        let Ok(m) = fs::metadata(&full) else { continue };
        if !m.is_file() { continue; }
        // (A copy keeps the modified time of what it was made from.)
        let made = m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        let hit = |t: f64| ran.iter().any(|(cmd, cwd, ps, from, to)| t >= *from && t <= *to && crate::changes::may_have_written(cmd, cwd, *ps, &full)) && !repos.by_other(chat, &full, t);
        if hit(crate::util::mtime_ms(&m)) || hit(made) { return true; }
    }
    // (git gave no answer, and one of them may have written or committed something: checking once more is cheaper than ticking off work nobody checked.)
    unanswered && ran.iter().any(|(cmd, cwd, ps, ..)| crate::changes::may_write(cmd, cwd, *ps))
}

/// Did the shell command with this failed result never run? By the words Claude Code has for it (a user's no, a rule, a hook, no shell to be had; as seen in
/// real logs, 2026-12). What isn't known counts as run, also one that was cut off: a check too many costs less than work nobody checked.
fn never_ran(result: &Value) -> bool {
    let t = match &result["content"] { Value::String(t) => t.clone(), Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"), _ => String::new() };
    let t = t.trim_start().trim_start_matches("<tool_use_error>").trim_start();
    let first = t.lines().next().unwrap_or("");
    if first.starts_with("Exit code") { return false; }
    ["Permission for this ", "Permission to use ", "The user doesn't want to ", "The user replied instead of approving", "The server-side auto mode classifier gave no verdict", "This is not a judgement against", "Not run:", "Blocked:", "[Tool call skipped", "Error: No such tool", "EUNKNOWN: unknown error, uv_spawn", "The working directory no longer leads"].iter().any(|k| first.starts_with(k))
        || first.contains("is blocked") || first.starts_with("Working directory ") && first.contains("no longer exists")
}

/// When a chat started (ms): `started_at` is set anew each time its process starts again, so the first time in its transcript counts when that is earlier.
pub(super) fn chat_start(started_at: f64, first: Option<f64>) -> Option<f64> {
    [Some(started_at), first].into_iter().flatten().filter(|t| *t > 0.0).min_by(f64::total_cmp)
}

/// The first time (ms) written in a transcript. Reads only its first lines.
pub(super) fn first_stamp(transcript: &std::path::Path) -> Option<f64> {
    use std::io::BufRead;
    let f = std::io::BufReader::new(fs::File::open(transcript).ok()?);
    f.lines().take(200).map_while(Result::ok).find_map(|l| crate::util::parse_iso(serde_json::from_str::<Value>(&l).ok()?["timestamp"].as_str()?))
}

/// What the reviewer said was left unverified in a step it called done, from the step's chat's meta (`board_review` writes it; null = cleared).
pub(super) fn unverified_of(meta: &Value) -> Option<String> { meta["unverified"].as_str().filter(|s| !s.trim().is_empty()).map(String::from) }

/// A step's note for the stage's wrap-up, with what the reviewer called unverified as its last line.
pub(super) fn unverified_note(note: String, what: Option<&str>) -> String {
    let Some(what) = what.map(str::trim).filter(|w| !w.is_empty()) else { return note };
    let note = note.trim_end();
    if note.is_empty() { format!("Unverified: {what}") } else { format!("{note}\nUnverified: {what}") }
}

/// What a stage's wrap-up note is kept under: the project, the stage's step ids and a hash of their titles (a new plan that reuses the
/// numbers after "Clear all" is another stage).
pub(super) fn wrap_id(project: &str, b: &crate::board::Board, i: usize) -> String {
    let titles: String = b.stages.get(i).into_iter().flat_map(|s| s.steps.iter()).filter_map(|id| b.step(*id)).map(|s| s.title.as_str()).collect::<Vec<_>>().join("\n");
    format!("{project}|{}|{:x}", crate::board::stage_key(b, i), reply_key(&titles))
}

/// What the plan limits mean for the boards: nothing. The 90% start pause was turned off (user, 2026-12-15): board steps always start;
/// a chat that really hits a limit still stops and is continued after the reset (`limits_stop_reset`). To bring it back:
/// `crate::board::pause(w(&l.five_hour), w(&l.seven_day))` with `w` = the non-stale `(pct, resets_at)` of a limit.
pub(super) fn limits_pause(_l: &crate::usage::Limits) -> Option<crate::board::Pause> { None }
/// When a step chat that is stopped on the limit now may go on (`board::stop_reset`). A stale reading (its window has reset) doesn't count.
pub(super) fn limits_stop_reset(l: &crate::usage::Limits) -> Option<f64> {
    let w = |l: &Option<crate::usage::Limit>| l.as_ref().filter(|l| !l.stale).map(|l| (l.pct, l.resets_at));
    crate::board::stop_reset(w(&l.five_hour), w(&l.seven_day))
}
/// The board as the gate needs it to act on step `id`. None = the step is gone. Err = it can't be told now (the file is locked, or it is
/// malformed and doesn't show the step): try again later.
pub(super) fn gate_board(project: &str, id: u32) -> Result<Option<crate::board::Board>, String> {
    // (Also when the file isn't there: with the board really gone, the next look forgets the project's gates and what they left undone.)
    let board = crate::board::parse_in(&crate::board::read_file(&crate::board::path_for(project)).map_err(|e| format!("Couldn't read the board: {e}"))?, project);
    if board.step(id).is_some() { return Ok(Some(board)); }
    match board.errors.first() { Some(e) => Err(format!("Board file needs fixing first: {e}")), None => Ok(None) }
}
/// `gate_board` for work that only has to read the step: while the file says nothing about it, `copy` (the snapshot's, the last one that
/// could be read) does. A board that is really gone leaves the snapshot with the next look.
pub(super) fn step_board(project: &str, id: u32, copy: Option<&crate::board::Board>) -> Result<Option<crate::board::Board>, String> {
    gate_board(project, id).or_else(|e| copy.filter(|b| b.step(id).is_some()).map(|b| Some(b.clone())).ok_or(e))
}
/// When a chat's closing reply said "done" (ms), if that is how its last turn ended.
pub(super) fn said_done_at(x: &crate::transcript::Summary) -> Option<f64> {
    (!x.cut_off && x.told_at > 0.0 && matches!(x.told.as_deref().and_then(parse_turn_state), Some(Wait::None))).then_some(x.told_at)
}
/// The board to start steps from: the start marks its step in the file, so only a file that can be read and written will do.
pub(super) fn start_board(project: &str) -> Result<crate::board::Board, String> {
    let b = crate::board::parse_in(&crate::board::read_file(&crate::board::path_for(project)).map_err(|e| format!("Couldn't read the board: {e}"))?, project);
    match b.errors.first() { Some(e) => Err(format!("Board file needs fixing first: {e}")), None => Ok(b) }
}
/// The board to review step `id` by, or what the review comes to without one: None = go by the check alone (the step is gone, or a check
/// passed and there is no reviewer to ask anyway); a step that can't be looked up is never ticked off unread.
pub(super) fn review_board(board: Result<Option<crate::board::Board>, String>, command: &str, judge: bool) -> Result<crate::board::Board, Option<crate::gate::Verdict>> {
    match board {
        Ok(b) => b.ok_or(None),
        Err(_) if !judge && !command.trim().is_empty() => Err(None),
        Err(e) => Err(Some(crate::gate::Verdict::Unavailable(e))),
    }
}
/// Take step `id`'s [x] off again, when it has one.
pub(super) fn reopen_step(project: &str, id: u32) -> Result<(), String> {
    use crate::board::Status;
    if !gate_board(project, id)?.is_some_and(|b| b.step(id).is_some_and(|s| s.status == Status::Done)) { return Ok(()); }
    crate::board::set_status(project, id, Status::Working)
}
/// Mark step `id`, whose chat was started, [~] when it still reads [ ].
pub(super) fn mark_started(project: &str, id: u32) -> Result<(), String> {
    use crate::board::Status;
    if !gate_board(project, id)?.is_some_and(|b| b.step(id).is_some_and(|s| s.status == Status::Todo)) { return Ok(()); }
    crate::board::set_status(project, id, Status::Working)
}
/// Chats of `project` (in the project or their step's worktree) started for a step that's no longer on its board stop counting
/// as that step's chats, so a later step with the same number starts clean. Also catches boards cleared before this existed.
pub(super) fn board_detach(b: &Backend, project: &str) {
    let Ok(raw) = crate::board::read_file(&crate::board::path_for(project)) else { return };
    let board = crate::board::parse(&raw);
    if !board.errors.is_empty() { return; }
    let ids: Vec<String> = b.snapshot.read().unwrap().sessions.iter()
        .filter(|s| !s.board_gone && s.board_step.is_some_and(|id| board.step(id).is_none() && (same_path(&s.cwd, project) || same_path(&s.cwd, &crate::worktree::dir(std::path::Path::new(project), id).to_string_lossy()))))
        .map(|s| s.session_id.clone()).collect();
    chat_meta_set_many(&ids, json!({ "boardGone": true }));
}


/// How long an error stands in a board's file before it is told: chats write the file in several goes.
pub(super) const BOARD_ERROR_AFTER: f64 = 60e3;
/// What the toast of a board that an error stopped says.
pub(super) fn board_stopped_text(name: &str, error: &str) -> String { format!("{name}: the board stands still, nothing starts until its BOARD.md is fixed: {}", clip(error, 300)) }

/// The notices to show now: none while the window is hidden, they wait in `waiting` for it (one per board, the newest), and go when the board is right again.
pub(super) fn says_now(waiting: &mut Vec<(String, String)>, stopped: Vec<(String, String, String)>, broken: &HashSet<String>, visible: bool) -> Vec<String> {
    for (path, name, error) in stopped { waiting.retain(|w| w.0 != path); waiting.push((path, board_stopped_text(&name, &error))); }
    waiting.retain(|w| broken.contains(&w.0));
    if visible { waiting.drain(..).map(|w| w.1).collect() } else { vec![] }
}

/// The errors in the files of the boards that run by themselves: project path -> error -> since when (ms), None = told. Each is told once, also over a
/// restart (the told ones are saved), and forgotten when it is out of the file.
/// `.1` = the boards told of and not right since: they stay marked while a chat turns one error into another.
#[derive(Default)]
pub(super) struct BoardErrors(HashMap<String, HashMap<String, Option<f64>>>, HashSet<String>);
impl BoardErrors {
    /// One look: `now_bad` = the errors of each board that runs by itself (none = it is right), `unread` = boards that can't be read now, which keep
    /// what is known. Gives back what to tell now, one line per board, and whether the told ones changed (then they are saved).
    pub(super) fn look(&mut self, now_bad: &HashMap<&str, &[String]>, unread: &HashSet<String>, now: f64) -> (Vec<(String, String)>, bool) {
        let told = |m: &Self| m.0.values().flat_map(|e| e.values()).filter(|t| t.is_none()).count();
        let before = told(self);
        self.0.retain(|p, known| match now_bad.get(p.as_str()) { Some(errors) => { known.retain(|e, _| errors.contains(e)); !known.is_empty() } None => unread.contains(p) });
        self.1.retain(|p| match now_bad.get(p.as_str()) { Some(errors) => !errors.is_empty(), None => unread.contains(p) });
        let (gone, mut tell) = (told(self) != before, vec![]);
        for (p, errors) in now_bad.iter().filter(|(_, e)| !e.is_empty()) {
            let known = self.0.entry(p.to_string()).or_default();
            let mut due: Vec<&String> = vec![];
            for e in errors.iter() {
                let since = known.entry(e.clone()).or_insert(Some(now));
                if since.is_some_and(|t| now - t >= BOARD_ERROR_AFTER) { *since = None; due.push(e); }
            }
            if let Some(first) = due.first() { self.1.insert(p.to_string()); tell.push((p.to_string(), if due.len() > 1 { format!("{first} (and {} more)", due.len() - 1) } else { first.to_string() })); }
        }
        tell.sort();
        let changed = gone || !tell.is_empty();
        (tell, changed)
    }
    /// `look` at the boards that are `on` (`decide` = false: nothing is told or forgotten), then what to show, what to tell, and whether to save.
    /// `why` = why a board can't be read (`Snapshot::board_why`): one never read since the start has no `Board`, and stands still too.
    pub(super) fn tick(&mut self, boards: &HashMap<String, Arc<crate::board::Board>>, why: &HashMap<String, String>, on: &HashSet<String>, unread: &HashSet<String>, decide: bool, now: f64) -> (HashMap<String, String>, Vec<(String, String)>, bool) {
        let mut bad: HashMap<&str, &[String]> = why.iter().filter(|(p, _)| on.contains(*p)).map(|(p, w)| (p.as_str(), std::slice::from_ref(w))).collect();
        bad.extend(boards.iter().filter(|(p, _)| on.contains(*p)).map(|(p, b)| (p.as_str(), b.errors.as_slice())));
        let (tell, changed) = if decide { self.look(&bad, unread, now) } else { (vec![], false) };
        (bad.iter().filter_map(|(p, e)| Some((p.to_string(), self.shown(p, e)?))).collect(), tell, changed)
    }
    /// What a marked board shows: the first told error that is still in its file, else the first there is.
    pub(super) fn shown(&self, path: &str, errors: &[String]) -> Option<String> {
        if !self.1.contains(path) { return None; }
        let known = self.0.get(path);
        errors.iter().find(|e| known.is_some_and(|k| k.get(*e) == Some(&None))).or(errors.first()).cloned()
    }
    pub(super) fn to_json(&self) -> Value {
        self.0.iter().filter_map(|(p, m)| { let mut t: Vec<&String> = m.iter().filter(|x| x.1.is_none()).map(|x| x.0).collect(); t.sort(); (!t.is_empty()).then(|| (p.clone(), json!(t))) }).collect::<serde_json::Map<String, Value>>().into()
    }
    pub(super) fn from_json(v: &Value) -> Self {
        let told: HashMap<String, HashMap<String, Option<f64>>> = v.as_object().into_iter().flatten().map(|(p, l)| (p.clone(), l.as_array().into_iter().flatten().filter_map(|e| Some((e.as_str()?.to_string(), None))).collect::<HashMap<_, _>>())).filter(|(_, m)| !m.is_empty()).collect();
        let marked = told.keys().cloned().collect();
        BoardErrors(told, marked)
    }
    /// The file, read late: what it says was told is told.
    pub(super) fn merge_under(&mut self, saved: Self) { self.1.extend(saved.1); for (p, m) in saved.0 { self.0.entry(p).or_default().extend(m); } }
}

impl Backend {
    /// Which boards that run by themselves stand still because of an error in their file (`BoardAuto::broken`), and the ones to tell the user now.
    /// A held look and a read-only copy show what was told and decide nothing.
    pub(super) fn board_errors_tick(&self, boards: &HashMap<String, Arc<crate::board::Board>>, why: &HashMap<String, String>, auto: &mut BoardAuto, now: f64, hold: bool) -> Vec<(String, String)> {
        let unread = self.boards.lock().unwrap().unread();
        let decide = !(hold || PASSIVE.load(Ordering::Relaxed) || self.quitting.load(Ordering::Relaxed));
        let (broken, tell, changed) = self.board_errors.lock().unwrap().tick(boards, why, &auto.on, &unread, decide, now);
        auto.broken = broken;
        if changed { self.board_auto_save(); }
        tell
    }

    /// One look at every board (`board::auto_step`): what to show, which steps to start (with mode and model) and which to continue.
    /// Called from the state thread; decides only, the caller hands the work to the job worker.
    #[allow(clippy::type_complexity)]
    pub(super) fn board_auto_tick(&self, boards: &HashMap<String, Arc<crate::board::Board>>, tasks: &HashMap<String, HashMap<u32, crate::board::Task>>, chats: &HashMap<String, HashMap<u32, (String, crate::board::ChatState)>>, sessions: &[SessionView], limits: &crate::usage::Limits, now: f64, hold: bool)
        -> (BoardAuto, Vec<(String, Vec<(u32, Option<String>, Option<String>)>)>, Vec<(String, u32)>, Vec<GateWork>) {
        let (mut starts, mut continues, mut gate_work) = (vec![], vec![], vec![]);
        let pause = limits_pause(limits);
        let over = now < self.board_override.load(Ordering::Relaxed) as f64;
        let on = self.board_auto.lock().unwrap().clone();
        let mut view = BoardAuto { on: on.keys().cloned().collect(), pause: pause.filter(|_| !over), ..Default::default() };
        // A read-only copy (`--shot`) shows the toggle and the pause, and decides nothing. Nor does the held first look after a start
        // (`build_state(true)`): its work is never carried out, so a run it started would hold the check slot for good.
        if hold || PASSIVE.load(Ordering::Relaxed) || self.quitting.load(Ordering::Relaxed) {
            view.checks = self.board_mem.lock().unwrap().iter().filter(|(_, m)| !m.gates.is_empty()).map(|(k, m)| (k.clone(), m.gates.clone())).collect();
            return (view, starts, continues, gate_work);
        }
        // With a reviewer every finished step is gated, not only the ones with a check (two small file reads, before the lock).
        let judge = !boards.is_empty() && judge_on();
        // A board that is there but couldn't be read yet (locked at the start), or whose file is away for a moment (`board::GONE_AFTER`), keeps the gates and the queue loaded for it.
        let unread = self.boards.lock().unwrap().unread();
        // How each step chat that failed ended (before the lock; the summaries `build_state` just made).
        let failed_ends: HashMap<&str, crate::gate::End> = chats.values().flat_map(|c| c.values()).filter(|c| c.1 == crate::board::ChatState::Failed).map(|(sid, _)| {
            let sum = self.transcripts.lock().unwrap().summarize_ttl(sid, 8, 900, Duration::from_secs(20));
            (sid.as_str(), crate::gate::End::of_failed(sum.as_ref().and_then(|x| x.api_error.as_ref())))
        }).collect();
        // Paused checks whose chat has finished: when it said "done", if it did (also before the lock, but for a short look at the gates).
        let paused: Vec<(String, u32)> = self.board_mem.lock().unwrap().iter().flat_map(|(p, m)| m.gates.iter().filter(|(_, g)| matches!(g.phase, crate::board::CheckPhase::Paused(_))).map(move |(id, _)| (p.clone(), *id))).collect();
        let mut done_at: HashMap<String, HashMap<u32, f64>> = HashMap::new();
        for (path, id) in paused {
            let Some((sid, crate::board::ChatState::Finished)) = chats.get(&path).and_then(|c| c.get(&id)) else { continue };
            let sum = self.transcripts.lock().unwrap().summarize_ttl(sid, 8, 900, Duration::from_secs(20));
            if let Some(at) = sum.as_ref().and_then(|x| said_done_at(x)) { done_at.entry(path).or_default().insert(id, at); }
        }
        let low = { let ask = *self.mem_ask.lock().unwrap(); let mut last = self.low_mem.lock().unwrap(); *last = ask(last.is_some()); *last };
        view.low_mem = low;
        // The projects whose checks wait for the user's yes to the folder (it looks at the disk, so before the lock).
        let asks: HashSet<&String> = boards.keys().filter(|p| crate::trust::holds_checks(std::path::Path::new(p))).collect();
        let no_repo: HashSet<&String> = asks.iter().copied().filter(|p| crate::trust::no_repo(std::path::Path::new(p))).collect();
        // And those where a file leads to another PC: a git in the check would go there.
        // Each check waits for the folder it runs in (`step_run_dir`). A worktree is looked at while its step is under way; a check asked for after that waits for a new look.
        let own: HashMap<&String, HashMap<u32, String>> = boards.iter().filter(|(p, _)| !asks.contains(p)).map(|(p, b)| (p, b.steps.iter().filter(|s| s.worktree).filter_map(|s| Some((s.id, own_run_dir(p, s.id)?))).collect())).collect();
        let busy: HashSet<(&String, u32)> = { let mem = self.board_mem.lock().unwrap(); own.iter().filter_map(|(p, o)| Some((*p, o, mem.get(*p)?))).flat_map(|(p, o, m)| o.keys().filter(|id| m.under_way(**id)).map(move |id| (p, *id))).collect() };
        let mut dirs: HashSet<String> = own.keys().map(|p| p.to_string()).collect();
        for (p, o) in &own { dirs.extend(o.iter().filter(|(id, _)| busy.contains(&(*p, **id)) || boards[*p].step(**id).is_some_and(|s| s.status == crate::board::Status::Working)).map(|(_, d)| d.clone())); }
        let looked = self.git_far(&dirs);
        let mut mem = self.board_mem.lock().unwrap();
        mem.retain(|k, _| boards.contains_key(k) || unread.contains(k));
        let (mut gates_changed, mut queue_changed) = (false, false);
        // Shared runs that are well past their usual time (told once): (project, minutes so far, usual seconds).
        let mut slow: Vec<(String, u64, u32)> = vec![];
        // Checks that never reported back (`reclaim_lost_run`, `reclaim_lost_solos`): (project, their steps, those steps as written).
        let mut lost: Vec<(String, Vec<u32>, String)> = vec![];
        // Stages that just finished: (project, stage index), for their wrap-up notes.
        let mut wrap_asks: Vec<(String, usize)> = vec![];
        for (path, b) in boards {
            let Some(t) = tasks.get(path) else { continue };
            let m = mem.entry(path.clone()).or_default();
            m.siblings_busy = sessions.iter().any(|s| s.live && s.level == Level::Busy && same_path(&s.cwd, path));
            m.after_crash = crate::autostart::after_crash();
            m.low_mem = low.is_some();
            m.untrusted = asks.contains(path);
            (m.far, m.unlooked) = Default::default();
            m.main_off = looked.get(path).map(|w| w.is_some());
            if !m.untrusted { for s in &b.steps {
                let at = own.get(path).and_then(|o| o.get(&s.id));
                match looked.get(at.unwrap_or(path)) { None => { m.unlooked.insert(s.id); } Some(Some(why)) => { m.far.insert(s.id, at.map(|_| why.clone())); } Some(None) => {} }
            } }
            m.stop_reset = limits_stop_reset(limits);
            let queue_before = m.saved_queue();
            let look_before = m.saved_look();
            let acts = crate::board::auto_step(m, b, t, on.contains_key(path), pause, over, now);
            queue_changed |= m.saved_queue() != queue_before;
            if on.contains_key(path) && b.errors.is_empty() { let s = m.stuck(b, t, now); if !s.is_empty() { view.stuck.insert(path.clone(), s); } }
            for act in acts {
                match act {
                    crate::board::AutoAct::Start(held) => {
                        let saved = on.get(path).cloned().unwrap_or_default();
                        starts.push((path.clone(), held.into_iter().map(|h| if h.auto { (h.id, saved.0.clone(), saved.1.clone()) } else { (h.id, h.mode, h.model) }).collect()));
                    }
                    crate::board::AutoAct::Continue(id) => continues.push((path.clone(), id)),
                }
            }
            // Chats that just finished: their check runs, or (stopped early) the step is retried one level up; after an API error the same chat goes on.
            let states: HashMap<u32, crate::board::ChatState> = chats.get(path).map(|c| c.iter().map(|(id, x)| (*id, x.1)).collect()).unwrap_or_default();
            let (before, owed_before) = (m.gates.clone(), m.saved_owed());
            let mut looks = done_at.get(path).map(|d| m.paused_again(b, &states, d, judge, now)).unwrap_or_default();
            // What a restart cut short goes on by itself (one whose chat said "done" since is in there already).
            let cut: Vec<_> = m.restarted_again(b, &states, judge, now).into_iter().filter(|c| !looks.iter().any(|l| l.id() == c.id())).collect();
            looks.extend(cut);
            looks.extend(crate::board::gate_look_j(m, b, &states, on.contains_key(path), judge, now));
            for g in looks {
                let id = g.id();
                let Some(step) = b.step(id) else { continue };
                // The step's chat says what the first attempt ran with.
                let sess = chats.get(path).and_then(|c| c.get(&id)).and_then(|c| sessions.iter().find(|s| s.session_id == c.0));
                let (effort, model) = (sess.and_then(|s| s.saved_effort.clone()).or(step.effort.clone()), sess.and_then(|s| s.saved_model.clone()).filter(|x| !x.is_empty()));
                let command = b.check_for(id).unwrap_or("").to_string();
                let ctx = crate::board::GateCtx { effort: effort.as_deref(), model: model.as_deref(), files: step.files.as_deref(), command: &command };
                match g {
                    // `Checks: shared`: the check waits its turn (a step that waits for a fix in another step: until that one is asked for too).
                    crate::board::GateAct::Check { .. } if b.shared_checks && !command.trim().is_empty() => m.shared_ask(id, &ctx, &states, now),
                    crate::board::GateAct::Check { .. } => if m.solo_ask(id, &ctx, now) { gate_work.push(GateWork::Check { project: path.clone(), id, command: command.clone() }); },
                    crate::board::GateAct::Stopped(_) => {
                        let end = chats.get(path).and_then(|c| c.get(&id)).and_then(|c| failed_ends.get(c.0.as_str())).copied().unwrap_or(crate::gate::End::StoppedEarly);
                        let action = m.gate_decide(id, end, None, &ctx, now); gate_work.push(GateWork::Act { project: path.clone(), id, action, again: false }); }
                }
            }
            // What the gate decided and couldn't carry out (BOARD.md was locked or malformed) is tried again.
            for (id, action) in m.undone_due(b, now) { gate_work.push(GateWork::Act { project: path.clone(), id, action, again: true }); }
            // A worktree step that passed while git was off in the project folder: its merge, once git is on there.
            let merges = m.merges_due(b, &states, now);
            if !merges.is_empty() { let path = path.clone(); self.job(move |b| for id in merges { b.board_merge_due(&path, id); }); }
            // The same for a step whose [x] has to come off again.
            let open = m.reopen_due(b, now);
            if !open.is_empty() { let path = path.clone(); self.job(move |b| {
                // (As for `Act`: ticked off by hand or checked again while this waited for the job worker.)
                let open: Vec<u32> = b.board_mem.lock().unwrap().get(&path).map_or(vec![], |m| open.into_iter().filter(|id| m.reopen_stands(*id)).collect());
                b.board_reopen(&path, &open)
            }); }
            // And for a started step whose [~] couldn't be written.
            let marks = m.starts_due(b, &states, now);
            if !marks.is_empty() { let path = path.clone(); self.job(move |b| for id in marks {
                if b.board_mem.lock().unwrap().get(&path).is_some_and(|m| m.start_stands(id)) { b.board_started(&path, id, mark_started(&path, id)); }
            }); }
            if b.errors.is_empty() {
                // A step set back to "to do" has nothing waiting any more. One whose check line was taken out while it waited goes the
                // plain way when something else still has to happen to it (its worktree's merge, the reviewer), else its gate goes.
                m.drop_reset(b);
                for id in m.unchecked_queued(b, &states) {
                    if b.step(id).is_some_and(|s| s.worktree) || judge { m.gate_begin(id, &crate::board::GateCtx { effort: None, model: None, files: None, command: "" }, now); gate_work.push(GateWork::Check { project: path.clone(), id, command: String::new() }); }
                    else { m.gate_reset(id); }
                }
            }
            if b.errors.is_empty() {
                let gone = m.reclaim_lost_solos(now);
                if !gone.is_empty() { let names = gone.iter().map(|i| b.step_ref(*i)).collect::<Vec<_>>().join(", "); lost.push((path.clone(), gone, names)); }
            }
            if b.shared_checks && b.errors.is_empty() {
                // Checks a restart cut short go back in the queue; then the next run, when none is under way.
                m.requeue_restarted(|id| b.check_for(id).is_some(), &states, now);
                let gone = m.reclaim_lost_run(now);
                if !gone.is_empty() { let names = gone.iter().map(|i| b.step_ref(*i)).collect::<Vec<_>>().join(", "); lost.push((path.clone(), gone, names)); }
                let limit = crate::gate::limit(b.check_timeout, crate::gate::usual(&m.pass_secs)).as_secs() as u32;
                if let Some(run) = m.next_run_when_clear(b, &states, limit, now) { gate_work.push(GateWork::Run { project: path.clone(), run }); }
                // Why the queue stands still, when it does: the steps that are fixing a failed check in the project folder.
                let holds = m.fixing_main(b, &states, now);
                if !holds.is_empty() && m.gates.iter().any(|(id, g)| g.phase == crate::board::CheckPhase::Queued && b.step(*id).is_some_and(|s| !s.worktree)) { view.fix_holds.insert(path.clone(), holds); }
            } else if let Some((id, command)) = (!b.shared_checks).then(|| m.next_solo(b, &states, now)).flatten() {
                // Checks that waited for memory or for git to be on in the folder (or whose `Checks: shared` line was taken out): one after the other.
                gate_work.push(GateWork::Check { project: path.clone(), id, command });
            }
            let mut waits = m.git_waits();
            // (No Git pane to ask there: the board does.)
            if no_repo.contains(path) { for w in waits.values_mut() { *w = Some(crate::git::Far::say(crate::trust::ASK_HERE)); } }
            if !waits.is_empty() { view.trust_waits.insert(path.clone(), waits); }
            let usual = crate::gate::usual(&m.pass_secs);
            let steps = m.run_steps();
            if let Some(r) = m.run.as_mut().filter(|_| !steps.is_empty()) {
                let secs = ((now - r.started) / 1000.0).max(0.0) as u64;
                let overdue = crate::gate::overdue(secs, usual);
                if overdue && !r.warned { r.warned = true; slow.push((path.clone(), secs / 60, usual.unwrap_or(0))); }
                view.runs.insert(path.clone(), CheckRun { steps, started: r.started, usual, limit: r.limit_secs, overdue });
            }
            // The checks that run for one step each: every one shows, and can be stopped.
            let solos: Vec<CheckRun> = m.solo_running().into_iter().map(|(id, s)| CheckRun { steps: vec![id], started: s.started, usual: None, limit: s.limit_secs, overdue: false }).collect();
            if !solos.is_empty() { view.solos.insert(path.clone(), solos); }
            gates_changed |= m.gates != before || m.saved_owed() != owed_before;
            queue_changed |= m.saved_look() != look_before;
            for i in m.newly_done(b) { wrap_asks.push((path.clone(), i)); }
            if !m.gates.is_empty() { view.checks.insert(path.clone(), m.gates.clone()); }
            if !m.held.is_empty() { view.held.insert(path.clone(), m.held.iter().map(|h| h.id).collect()); }
            // ("Start now anyway" was pressed: those resets hold nothing any more.)
            let at: HashMap<u32, f64> = m.held.iter().filter(|_| !over).filter_map(|h| h.at.filter(|t| *t > now).map(|t| (h.id, t))).collect();
            if !at.is_empty() { view.held_at.insert(path.clone(), at); }
            let r = m.resume_at();
            if !r.is_empty() { view.resume_at.insert(path.clone(), r); }
        }
        drop(mem);
        self.cap_watch(boards, chats);
        for (path, mins, usual) in slow {
            let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(path);
            let usual = if usual < 60 { "under a minute".to_string() } else { format!("about {} min", usual / 60) };
            self.toast(format!("{name}: the board's check has run {mins} min (usually {usual}); \"Stop check\" on the board stops it"), true);
        }
        for (path, ids, names) in &lost {
            let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
            self.toast(format!("{name}: the board's check for step {} never reported back; \"Re-run check\" runs it again", names), true);
            // As after "Stop check": a step its chat had ticked off is open again, its work unproven, so nothing after it starts.
            let (path, ids) = (path.clone(), ids.clone());
            self.job(move |b| b.board_reopen(&path, &ids));
        }
        gates_changed |= !lost.is_empty();
        if gates_changed { self.board_checks_save(); }
        if queue_changed { self.board_auto_save(); }
        // A wrap-up note for each stage that just finished (helpers on), from the notes on how its steps' chats ended; then what there is to show.
        if self.extras_flag.load(Ordering::Relaxed) {
            for (path, i) in wrap_asks {
                let (Some(b), Some(stage)) = (boards.get(&path), boards.get(&path).and_then(|b| b.stages.get(i))) else { continue };
                let steps: Vec<(String, String, String)> = stage.steps.iter().filter_map(|id| b.step(*id)).map(|st| {
                    let sid = chats.get(&path).and_then(|c| c.get(&st.id)).map(|c| c.0.as_str());
                    let sess = sid.and_then(|id| sessions.iter().find(|s| s.session_id == id));
                    let note = sess.and_then(|s| s.recap.clone()).or_else(|| sess.and_then(|s| self.transcripts.lock().unwrap().summarize_ttl(&s.session_id, 8, 900, Duration::from_secs(20))).and_then(|x| x.reply_end.as_deref().map(|r| clip(r, 700)))).unwrap_or_default();
                    (b.step_ref(st.id), st.title.clone(), unverified_note(note, sid.and_then(|id| unverified_of(&chat_meta(id))).as_deref()))
                }).collect();
                let q = wrap_question(b.intro.lines().next().unwrap_or("").trim_start_matches("Board:").trim(), if stage.title.is_empty() { "(untitled)" } else { &stage.title }, &steps);
                self.extras.lock().unwrap().get_or_queue(ExtraKind::Wrap, &wrap_id(path.as_str(), b, i), reply_key(&q), true, || q.clone());
                self.pump_extras();
            }
        }
        { let x = self.extras.lock().unwrap();
          if x.known.keys().any(|k| k.0 == ExtraKind::Wrap) {
              for (path, b) in boards {
                  let notes: HashMap<String, String> = (0..b.stages.len()).filter(|i| b.stage_done(*i)).filter_map(|i| x.peek(ExtraKind::Wrap, &wrap_id(path, b, i)).map(|t| (crate::board::stage_key(b, i), t.to_string()))).collect();
                  if !notes.is_empty() { view.wraps.insert(path.clone(), notes); }
              }
          } }
        (view, starts, continues, gate_work)
    }

    /// Step chats whose running turn just passed their board's context cap, or 75% of it (`cap_due`), get a note in that turn (`Chat::nudge`),
    /// each note once per chat (chat-meta `capTold`, `capEarly`). Called only by `board_auto_tick` past its PASSIVE check, so a read-only copy never sends. The chat
    /// lock is held only to look and to write the stdin line (a channel send), never across the chat-meta write.
    fn cap_watch(&self, boards: &HashMap<String, Arc<crate::board::Board>>, chats: &HashMap<String, HashMap<u32, (String, crate::board::ChatState)>>) {
        for (path, b) in boards {
            if step_cap(b).is_none() { continue; }
            let Some(steps) = chats.get(path) else { continue };
            for (id, (sid, _)) in steps {
                let Some(c) = self.chats.get(sid) else { continue };
                let look = |g: &crate::chat::Chat, told: (bool, bool)| cap_due(b, *id, g.turn_tokens.context, g.window, g.alive && g.busy && g.turn_tokens.open, told);
                // The chat-meta read only for a chat that is past a limit, and with no chat lock held.
                if look(&c.lock().unwrap(), (false, false)).is_none() { continue; }
                let told = cap_told(sid);
                let sent = {
                    let mut g = c.lock().unwrap();
                    let ctx = g.turn_tokens.context;
                    match look(&g, told) {
                        Some(n) => { let text = match n { CapNote::Early(cap) => early_note(b, *id, ctx, cap), CapNote::Wrap(cap) => cap_note(b, *id, ctx, cap) }; g.nudge(&text).then(|| (g.session_id.clone(), ctx, n)) }
                        None => None,
                    }
                };
                let Some((now_sid, ctx, note)) = sent else { continue };
                let ids: Vec<String> = if &now_sid == sid { vec![now_sid] } else { vec![sid.clone(), now_sid] };
                CAP_TOLD.lock().unwrap().extend(ids.iter().map(|i| (i.clone(), note.key())));
                self.job(move |_| chat_meta_set_many(&ids, json!({ note.key(): ctx })));
                let CapNote::Wrap(cap) = note else { continue }; // the early note asks nothing of the user
                let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
                self.toast(format!("{name}: step {}'s chat passed {}k of context (cap {}k); it was told to wrap up and hand the rest to a new step", b.step_ref(*id), ctx.div_ceil(1000), (cap + 500) / 1000), false);
            }
        }
    }

    /// The limit pause in effect right now, for a start the user just clicked.
    pub(super) fn board_pause_now(&self) -> Option<crate::board::Pause> {
        let snap = self.snapshot.read().unwrap().clone();
        limits_pause(&snap.limits).filter(|_| now_ms() >= self.board_override.load(Ordering::Relaxed) as f64)
    }

    /// Paused on the limit, or (`many`) memory is low: keep these starts for when that ends instead of starting them. False = go ahead.
    /// One step the user starts by hand (not `many`) goes also with little memory: their way out.
    pub(super) fn board_hold(&self, project: &str, ids: &[u32], mode: &Option<String>, model: &Option<String>, many: bool) -> bool {
        if self.board_pause_now().is_none() && !(many && self.low_mem.lock().unwrap().is_some()) { return false; }
        { let mut mem = self.board_mem.lock().unwrap();
          let m = mem.entry(project.to_string()).or_default();
          let at = crate::board::queue_time(self.board_pause_now());
          for id in ids { m.hold(crate::board::Held { id: *id, auto: false, mode: mode.clone(), model: model.clone(), at }); } }
        self.board_auto_save();
        self.poke();
        true
    }

    /// The board's auto-advance toggle. `mode` / `model` = what the stages it starts by itself run with.
    pub fn board_auto_set(&self, project: &str, on: bool, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        { let mut g = self.board_auto.lock().unwrap(); if on { g.insert(project.to_string(), (mode, model)); } else { g.remove(project); } }
        self.board_auto_save();
        self.poke();
    }

    /// "Start now anyway": ignore the limit pause until that limit resets (5 hours if the time isn't known).
    /// With no pause showing, the starts still queued for a reset go now (`board::override_until`).
    pub fn board_start_anyway(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let pause = self.board_pause_now();
        let until = { let mem = self.board_mem.lock().unwrap(); crate::board::override_until(pause, mem.values().flat_map(|m| m.held.iter()), now_ms()) };
        let Some(until) = until else { return };
        // Never shortens a pause that is already being ignored (a second click before the queue went).
        self.board_override.fetch_max(until as u64, Ordering::Relaxed);
        self.poke();
    }

    /// Forget the starts that were waiting for the pause to end.
    pub fn board_unhold(&self, project: &str) {
        if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.held.clear(); }
        self.board_auto_save();
        self.poke();
    }

    /// Start what the gate decided: a check runs on its own thread (the result comes back as a job), the rest is a job.
    pub(super) fn board_gate_run(&self, w: GateWork) {
        match w {
            GateWork::Check { project, id, command } => {
                let me = self.me.clone();
                let cancel = self.board_mem.lock().unwrap().entry(project.clone()).or_default().solo_begin(id, crate::gate::CHECK_TIMEOUT.as_secs() as u32, now_ms());
                std::thread::spawn(move || {
                    // Stopped by the user: the step waits for them. Out of date: nothing, the step has another check or none by now.
                    let told = |b: &Backend| if let Some(m) = b.board_mem.lock().unwrap().get_mut(&project) { m.solo_told(id, &cancel); };
                    let stopped = |b: Arc<Backend>| { told(&b); let (project, cancel) = (project.clone(), cancel.clone()); b.job(move |b| b.board_solo_stopped(&project, id, &cancel)) };
                    let Some((board, dir)) = me.upgrade().map(|b| { let bd = b.board_of(&project, id); let dir = step_run_dir(&project, &bd, id); (bd, dir) }) else { return };
                    if let Some(b) = me.upgrade() { b.board_check_tip(&project, &board, id, &|m| m.solo_is(id, &cancel)); }
                    // No check on a worktree step: nothing to run, it passes (the merge is what follows).
                    let (mut clean, mut note) = (None, None);
                    let mut r = if command.trim().is_empty() && dir.is_ok() { crate::gate::CheckResult { outcome: crate::gate::Outcome::Exited(0), tail: String::new(), files: vec![] } }
                        else {
                            // The board's `Check-timeout:` line, when it has one.
                            let board = board.ok().flatten();
                            let limit = board.as_ref().and_then(|b| b.check_timeout).map(|s| Duration::from_secs(s as u64)).unwrap_or(crate::gate::CHECK_TIMEOUT);
                            let clock = |secs: Duration| if let Some(b) = me.upgrade() { if let Some(m) = b.board_mem.lock().unwrap().get_mut(&project) { m.solo_limit(id, &cancel, secs.as_secs() as u32, now_ms()); } };
                            clock(limit);
                            let Some(mut r) = run_there(&dir, &command, limit, &cancel, false) else { if let Some(b) = me.upgrade() { stopped(b); } return };
                            crate::gate::mark_timeout(&mut r, limit);
                            // It failed among other chats' uncommitted files: once more without them.
                            if !r.passed() {
                                let Some(loose) = me.upgrade().map(|b| b.board_loose(&project, &[id], dir.as_deref().unwrap_or(""))) else { return };
                                let more = limit.max(crate::gate::CLEAN_TIMEOUT);
                                if loose.values().any(|l| l.clean_tells()) { clock(more); }
                                // (Its time counts from when the copy is its own; while it waits for that, it isn't lost.)
                                let turn = |own: bool| if own { clock(more) } else if let Some(b) = me.upgrade() { if let Some(m) = b.board_mem.lock().unwrap().get_mut(&project) { m.solo_waiting(id, &cancel); } };
                                clean = Some(clean_run(&project, &command, board.as_ref().map_or(&[], |b| &b.clean_links), &r, &loose, more, &cancel, &turn));
                                if matches!(clean, Some(Clean::Stopped)) { if let Some(b) = me.upgrade() { stopped(b); } return; }
                                note = loose.get(&id).and_then(|l| clean.as_ref()?.note(l));
                            } else { crate::worktree::drop_old_clean(std::path::Path::new(&project), CLEAN_KEPT); }
                            r
                        };
                    if let Some(Clean::Passed(c)) = &clean { r = c.clone(); }
                    // (Out of date or stopped by now: the reviewer's turn belongs to the check that replaced it.)
                    // One look for a pass and the click on "Stop check": a click after it finds nothing to stop, whatever the reviewer takes.
                    let stands = if r.passed() { me.upgrade().is_some_and(|b| b.board_mem.lock().unwrap().get_mut(&project).is_some_and(|m| m.solo_passed(id, &cancel))) } else { !cancel.load(Ordering::Relaxed) };
                    if !stands { if let Some(b) = me.upgrade() { stopped(b); } return; }
                    // The check passed: the reviewer reads how the chat ended (one blocking call, so here and not on the job worker).
                    let verdict = if r.passed() { me.upgrade().filter(|b| !b.quitting.load(Ordering::Relaxed)).and_then(|b| b.board_review(&project, id, &command, &r)) } else { None };
                    // It failed: whose failure is it (this step's, other work in the repo, or nothing in the code)?
                    let triage = if !r.passed() && !matches!(r.outcome, crate::gate::Outcome::NotStarted(_)) { me.upgrade().filter(|b| !b.quitting.load(Ordering::Relaxed)).and_then(|b| b.board_triage(&project, id, &command, &r, clean.as_ref().and_then(Clean::failed), &cancel)) } else { None };
                    let Some(b) = me.upgrade().filter(|b| !b.quitting.load(Ordering::Relaxed)) else { return };
                    // (Stopped while the failure was being looked into, or out of date.)
                    if cancel.load(Ordering::Relaxed) { stopped(b); return; }
                    told(&b);
                    let (project, cancel) = (project.clone(), cancel.clone());
                    b.job(move |b| {
                        if !b.board_mem.lock().unwrap().get_mut(&project).is_some_and(|m| m.solo_end(id, &cancel)) { return; }
                        b.board_gate_result_n(&project, id, &command, r, verdict, triage, note.as_deref())
                    });
                });
            }
            GateWork::Act { project, id, action, again } => self.job(move |b| {
                // The gate may have moved on while this waited for the job worker ("Re-run check"): the old decision isn't the new check's.
                if again && !b.board_mem.lock().unwrap().get(&project).is_some_and(|m| m.undone_stands(id)) { return; }
                b.board_gate_apply(&project, id, action)
            }),
            GateWork::Run { project, run } => {
                let me = self.me.clone();
                std::thread::spawn(move || {
                    use crate::gate::{Outcome as O, Triage};
                    let ids: Vec<u32> = run.steps.iter().map(|s| s.0).collect();
                    let Some(first) = ids.first().copied() else { return };
                    let t0 = std::time::Instant::now();
                    let limit = Duration::from_secs(run.limit_secs as u64);
                    let Some(dir) = me.upgrade().map(|b| step_run_dir(&project, &b.board_of(&project, first), first)) else { return };
                    // (A worktree step runs alone.)
                    if let Some(b) = me.upgrade() { b.board_check_tip(&project, &b.board_of(&project, first), first, &|m| m.run_covers(run.seq, first)); }
                    let mut r = run_there(&dir, &run.command, limit, &run.cancel, true);
                    if let Some(r) = r.as_mut() { crate::gate::mark_timeout(r, limit); }
                    let secs = t0.elapsed().as_secs() as u32;
                    // It failed among other chats' uncommitted files: once more without them, for the steps whose own work is all committed.
                    let (mut loose, mut clean) = (LooseBy::new(), Clean::No);
                    if let Some(f) = r.as_ref().filter(|r| !r.passed()) {
                        let more = limit.max(crate::gate::CLEAN_TIMEOUT);
                        // (The run goes on, so its clock starts again: `reclaim_lost_run` would take it for lost, and its time is no guide to the usual one.)
                        let Some(l) = me.upgrade().map(|b| { let l = b.board_loose(&project, &ids, dir.as_deref().unwrap_or("")); if l.values().any(|l| l.clean_tells()) { if let Some(x) = b.board_mem.lock().unwrap().get_mut(&project).and_then(|m| m.run.as_mut()).filter(|x| x.seq == run.seq) { x.started = now_ms(); x.limit_secs = more.as_secs() as u32; x.warned = true; } } l }) else { return };
                        loose = l;
                        let links = me.upgrade().and_then(|b| b.board_of_any(&project, &ids)).map(|b| b.clean_links).unwrap_or_default();
                        clean = clean_run(&project, &run.command, &links, f, &loose, more, &run.cancel, &|_| ());
                    } else if r.is_some() { crate::worktree::drop_old_clean(std::path::Path::new(&project), CLEAN_KEPT); }
                    if matches!(clean, Clean::Stopped) { r = None; }
                    let (cleared, rest) = clean_split(&run.steps, &loose, &clean);
                    let Some(b) = me.upgrade() else { return };
                    // It passed: the next run may start at once (the review calls below don't hold it up). A run that failed or was
                    // stopped keeps the slot until every step it stood for is decided (`board_run_result`): the next run must not
                    // start on the broken tree before the fix is known to be under way, nor between two steps going back in the queue.
                    let seq = run.seq;
                    if r.as_ref().is_some_and(|r| r.passed()) { b.board_run_free(&project, seq, Some(secs)); }
                    else { if let Some(m) = b.board_mem.lock().unwrap().get_mut(&project) { m.run_over(seq); } b.poke(); }
                    // Whatever happens below (a call that panics, the app quitting), the slot is not left taken for good.
                    struct Slot { b: Arc<Backend>, project: String, seq: u64, armed: bool }
                    impl Drop for Slot { fn drop(&mut self) { if self.armed { self.b.board_run_free(&self.project, self.seq, None); } } }
                    let mut slot = Slot { b: b.clone(), project: project.clone(), seq, armed: true };
                    if b.quitting.load(Ordering::Relaxed) { return; }
                    let told = || if let Some(m) = b.board_mem.lock().unwrap().get_mut(&project) { m.run_told(seq); };
                    let Some(r) = r else { slot.armed = false; told(); b.job(move |b| b.board_run_stopped(&project, seq, &ids)); return };
                    // Per step: the reviewer's word (passed), or whose failure it is and what kind (failed). `waits` = not this step's to deal with.
                    let mut per: Vec<RunPart> = vec![];
                    if r.passed() {
                        // (The slot is free by now: a step that was started afresh and is in a newer run is not this run's to review.)
                        for id in &ids { if b.board_mem.lock().unwrap().get(&project).is_some_and(|m| m.run_covers(seq, *id)) { per.push(RunPart { id: *id, verdict: b.board_review(&project, *id, &run.command, &r), triage: None, waits: false, result: None, note: None }); } }
                    } else {
                        // The steps that passed on the clean copy are through; the failure is for the rest.
                        if rest.is_empty() { b.board_run_free(&project, seq, None); }
                        let on = clean.failed();
                        let ids: Vec<u32> = rest.iter().map(|s| s.0).collect();
                        let owners = if matches!(r.outcome, O::Exited(_)) { b.board_blame(&project, &rest, &r) } else { ids.clone() };
                        // What kind of failure it is: a run stopped at its time limit says nothing about anybody's code (once more, then it
                        // waits for the user; never a fix prompt); else the triage call is asked about each step the failure went to.
                        let triage: HashMap<u32, Triage> = match &r.outcome {
                            O::TimedOut => ids.iter().map(|id| (*id, Triage::Flaky(format!("timed out after {} minutes", crate::gate::mins(run.limit_secs as u64))))).collect(),
                            O::Exited(_) => owners.iter().filter_map(|id| b.board_triage(&project, *id, &run.command, &r, on, &run.cancel).map(|t| (*id, t))).collect(),
                            O::NotStarted(_) => HashMap::new(),
                        };
                        per = split_parts(&ids, &cleared, &owners, &triage, &loose, &clean, |id, c| {
                            // (A statement of its own: `.lock()...then(|| review)` keeps the lock through the review, which locks it again.)
                            let covers = b.board_mem.lock().unwrap().get(&project).is_some_and(|m| m.run_covers(seq, id));
                            covers.then(|| b.board_review(&project, id, &run.command, c))
                        });
                    }
                    let note = (ids.len() > 1 && !r.passed()).then(|| format!("This check ran once for board steps {} together (their checks share one run), so the failure may come from another of those steps or from how they combine. Fix what is yours; if it is not in your step's work, say so plainly and change nothing.",
                        { let bd = b.board_of_any(&project, &ids); ids.iter().map(|i| bd.as_ref().map_or_else(|| sref(*i), |bd| bd.step_ref(*i))).collect::<Vec<_>>().join(", ") }));
                    slot.armed = false;
                    told();
                    b.job(move |b| b.board_run_result(&project, seq, &run.command, r, per, note));
                });
            }
        }
    }

    /// Step `id`'s check begins: which commit of its branch it speaks for, when it has a worktree of its own. `mine` = the check still is the step's. Runs git: the check's thread only.
    fn board_check_tip(&self, project: &str, board: &Result<Option<crate::board::Board>, String>, id: u32, mine: &dyn Fn(&crate::board::AutoMem) -> bool) {
        if !board.as_ref().ok().and_then(|b| b.as_ref()?.step(id)).is_some_and(|s| s.worktree) { return; }
        let Some(tip) = branch_tip(project, id) else { return };
        if let Some(m) = self.board_mem.lock().unwrap().get_mut(project).filter(|m| mine(m)) { m.check_tip(id, tip); }
    }
    /// Git is on in the project folder again, as far as the last look goes: the merge that step `id` waits for (`AutoMem::merges_due`). Runs on the job worker.
    /// False = its chat is on it, so it wasn't tried.
    fn board_merge_due(&self, project: &str, id: u32) -> bool {
        // (Its gate moved on, or its chat went to work, while this waited for the job worker.)
        let stands = self.board_mem.lock().unwrap().get(project).is_some_and(|m| m.merge_stands(id));
        let at_work = self.snapshot.read().unwrap().board_tasks.get(project).and_then(|t| t.get(&id)).is_some_and(chat_on_it);
        if stands && !at_work { self.board_gate_apply(project, id, crate::gate::Action::Done); }
        if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.merge_tried(id, now_ms()); }
        !(stands && at_work)
    }
    /// Step `step`'s check is wanted again: what waited for its merge isn't what was checked. Runs on the job worker.
    fn board_check_again(&self, project: &str, board: &crate::board::Board, step: &crate::board::Step) {
        let (id, command) = (step.id, board.check_for(step.id).unwrap_or("").to_string());
        let go = { let mut mem = self.board_mem.lock().unwrap(); let Some(m) = mem.get_mut(project) else { return };
            // (A gate that passed starts over: at the level its step had come to.)
            let (effort, model) = m.gates.get(&id).map(|g| (g.attempt.effort.clone(), g.attempt.model.clone())).unwrap_or_default();
            let ctx = crate::board::GateCtx { effort: effort.as_deref(), model: model.as_deref(), files: step.files.as_deref(), command: &command };
            if board.shared_checks && !command.trim().is_empty() { m.gate_queue(id, &ctx, now_ms()); false } else { m.solo_ask(id, &ctx, now_ms()) } };
        self.board_checks_save();
        if go { self.board_gate_run(GateWork::Check { project: project.to_string(), id, command }); }
    }

    /// `Checks: shared`: the run `seq` of `project` is over; `pass_secs` = it passed, in this many seconds (kept for the usual time).
    pub(super) fn board_run_free(&self, project: &str, seq: u64, pass_secs: Option<u32>) {
        if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.run_end(seq, pass_secs); }
        if pass_secs.is_some() { self.board_checks_save(); }
        self.poke();
    }

    /// `Checks: shared`: the user stopped the run that stood for these steps. They wait for "Re-run check". Runs on the job worker.
    pub(super) fn board_run_stopped(&self, project: &str, seq: u64, ids: &[u32]) {
        let mut paused: Vec<u32> = vec![];
        { let mut mem = self.board_mem.lock().unwrap();
          if let Some(m) = mem.get_mut(project) {
              for id in ids { if m.run_covers(seq, *id) { m.gate_pause(*id, crate::board::STOPPED, now_ms()); paused.push(*id); } }
              m.run_end(seq, None);
          } }
        // A step its chat had ticked off is open again: its work is unproven, so nothing after it may start (as after a flaky failure).
        self.board_reopen(project, &paused);
        self.board_checks_save();
        // (None left: the run was ended because it stood for no step any more, `gate_look_j`.)
        if !paused.is_empty() { self.toast("Check stopped".to_string(), false); }
        self.poke();
        self.wake();
    }

    /// The user stopped step `id`'s own check: as `board_run_stopped`. Nothing when `cancel` was set because the step moved on. Runs on the job worker.
    fn board_solo_stopped(&self, project: &str, id: u32, cancel: &Arc<AtomicBool>) {
        { let mut mem = self.board_mem.lock().unwrap();
          let Some(m) = mem.get_mut(project) else { return };
          if !m.solo_end(id, cancel) { return; }
          m.gate_pause(id, crate::board::STOPPED, now_ms()); }
        self.board_reopen(project, &[id]);
        self.board_checks_save();
        self.toast("Check stopped".to_string(), false);
        self.poke();
        self.wake();
    }

    /// `Checks: shared`: a run's command finished. Each step it stood for is decided on its own: a step the failure isn't for waits for
    /// the others (`AutoMem::gate_wait`), the rest go through the gate as after a check of their own. Runs on the job worker.
    pub(super) fn board_run_result(&self, project: &str, seq: u64, command: &str, result: crate::gate::CheckResult, per: Vec<RunPart>, note: Option<String>) {
        for p in per {
            // A step that was started afresh while the run was under way (or is in a newer run by now) is not this result's to decide.
            if !self.board_mem.lock().unwrap().get(project).is_some_and(|m| m.run_covers(seq, p.id)) { continue; }
            let note = [note.as_deref(), p.note.as_deref()].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
            if p.waits {
                if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.set_note(p.id, Some(note.as_str()).filter(|n| !n.is_empty())); m.gate_wait(p.id, result.clone(), now_ms()); }
            } else {
                self.board_gate_result_n(project, p.id, command, p.result.unwrap_or_else(|| result.clone()), p.verdict, p.triage, Some(note.as_str()).filter(|n| !n.is_empty()));
            }
        }
        // Every step is decided (fix prompts sent, steps back in the queue): now the next run may start.
        if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.run_end(seq, None); }
        self.board_checks_save();
        self.poke();
        self.wake();
    }

    /// Whose failure a failed shared run is (`gate::blame`): by each step's `Files:` and the files its chat changed.
    pub(super) fn board_blame(&self, project: &str, steps: &[(u32, f64)], r: &crate::gate::CheckResult) -> Vec<u32> {
        let board = self.board_of_any(project, &steps.iter().map(|s| s.0).collect::<Vec<_>>()).unwrap_or_default();
        let snap = self.snapshot.read().unwrap().clone();
        let touched: Vec<Vec<String>> = steps.iter().map(|(id, _)| snap.board_tasks.get(project).and_then(|t| t.get(id)).and_then(|t| t.session.as_ref()).and_then(|s| snap.changes.get(s)).map(|c| c.touched.iter().map(|f| f.replace('\\', "/").to_ascii_lowercase()).collect()).unwrap_or_default()).collect();
        let covered: Vec<crate::gate::Covered> = steps.iter().zip(&touched).map(|((id, at), t)| crate::gate::Covered { id: *id, files: board.step(*id).and_then(|s| s.files.as_deref()), touched: t, at: *at }).collect();
        crate::gate::blame(r, &covered)
    }

    /// "Stop check": stop the check shown for these steps, a step's own or the shared run (its steps then all wait for "Re-run check").
    /// False = that check is over already: nothing was stopped (`AutoMem::check_stop`).
    pub fn board_check_stop(&self, project: &str, ids: &[u32]) -> bool {
        if PASSIVE.load(Ordering::Relaxed) { return false; }
        self.board_mem.lock().unwrap().get(project).is_some_and(|m| m.check_stop(ids))
    }

    /// How these steps, whose check failed in `dir`, stand to the uncommitted files there. Empty for a worktree: only the step's own chat works in it.
    pub(super) fn board_loose(&self, project: &str, ids: &[u32], dir: &str) -> LooseBy {
        if !same_path(dir, project) { return LooseBy::new(); }
        let dirty = uncommitted_in(dir);
        if dirty.is_empty() { return LooseBy::new(); }
        let board = self.board_of_any(project, ids).unwrap_or_default();
        let snap = self.snapshot.read().unwrap().clone();
        ids.iter().map(|&id| {
            // Every chat the step had (an earlier try may have left work behind).
            let now = snap.board_tasks.get(project).and_then(|t| t.get(&id)).and_then(|t| t.session.as_ref());
            let chats = snap.sessions.iter().filter(|s| s.board_step == Some(id) && !s.board_gone && same_path(&s.cwd, project)).map(|s| &s.session_id).chain(now);
            let touched: Vec<String> = chats.filter_map(|s| snap.changes.get(s)).flat_map(|c| &c.touched).map(|f| f.replace('\\', "/").to_lowercase()).collect();
            let mut l = crate::gate::Loose::of(&dirty, &touched, board.step(id).and_then(|s| s.files.as_deref()));
            // `touched` misses what a chat's scripts wrote. The reviewer is told which files weren't in the clean copy; with no reviewer to
            // read that, only files another chat or another open step is known to have count as others' work. (With one, on purpose, its word
            // is enough: an unclaimed file is mostly another chat's, and holding every such step back would cost more than it saves.)
            if !judge_on() {
                let claimed = |f: &String| board.steps.iter().any(|s| s.id != id && s.status == crate::board::Status::Working && s.files.as_ref().is_some_and(|fl| crate::gate::in_scope(f, fl)))
                    || snap.sessions.iter().filter(|s| s.board_step != Some(id) && same_path(&s.cwd, project)).filter_map(|s| snap.changes.get(&s.session_id)).any(|c| claims(&c.touched, f));
                l.known &= l.others.iter().all(claimed);
            }
            (id, l)
        }).collect()
    }
    /// What a chat is told with step `id`'s failed check when it gets that later than right after the run ("Fix it", a retry): what the run
    /// itself found (other chats' files then, how the clean copy did). After a restart that isn't known: the files there now, and nothing on a clean copy.
    fn loose_note(&self, project: &str, id: u32) -> String {
        let kept = self.board_mem.lock().unwrap().get(project).and_then(|m| m.note(id)).map(String::from);
        kept.or_else(|| {
            let dir = step_run_dir(project, &self.board_of(project, id), id).ok()?;
            self.board_loose(project, &[id], &dir).remove(&id).and_then(|l| crate::gate::Loose { own: vec![], ..l }.note(None)).map(|n| format!("(The dashboard restarted since; this is how the folder is now.) {n}"))
        }).filter(|n| !n.is_empty()).map(|n| format!("\n\n{n}")).unwrap_or_default()
    }

    /// A step's check finished: decide, record it, carry it out. `note` is added to a fix prompt (which steps a shared run stood for, other
    /// chats' uncommitted files). Runs on the job worker.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn board_gate_result_n(&self, project: &str, id: u32, command: &str, result: crate::gate::CheckResult, verdict: Option<crate::gate::Verdict>, triage: Option<crate::gate::Triage>, note: Option<&str>) {
        let files = self.snapshot.read().unwrap().boards.get(project).and_then(|b| b.step(id)).and_then(|s| s.files.clone());
        let failed = !result.passed();
        // Its chat worked on while the check ran: the result is about older work. (Looked up without the lock: it reads files.)
        let from = self.board_mem.lock().unwrap().get(project).and_then(|m| m.checked_from(id));
        let outdated = from.is_some_and(|t| self.board_new_work(project, id, t));
        let action = {
            let mut mem = self.board_mem.lock().unwrap();
            // (Started afresh during that look: the result is nobody's.)
            let Some(m) = mem.get_mut(project).filter(|m| m.gates.contains_key(&id) && m.checked_from(id) == from) else { return };
            if outdated {
                let follow = m.follow_up(id);
                m.gate_outdated(id, !failed, now_ms());
                drop(mem);
                // (Its chat may have ticked it off: nothing after it starts on unchecked work. A follow-up in a step that was through leaves it done, but not when that check failed.)
                if failed || !follow { self.board_reopen(project, &[id]); }
                self.board_checks_save();
                self.board_auto_save();
                self.toast(format!("Board step {}: its chat changed something while the check ran; it is checked again when the chat is done", sref(id)), false);
                self.poke();
                self.wake();
                return;
            }
            m.set_note(id, note.filter(|_| failed));
            m.gate_decide_v(id, crate::gate::End::Finished, Some(result), verdict.as_ref(), triage.as_ref(), &crate::board::GateCtx { effort: None, model: None, files: files.as_deref(), command }, now_ms())
        };
        self.board_checks_save();
        // The reviewer wants a person to look at a step its chat had already ticked off (or its check keeps failing on something flaky):
        // open again, so nothing after it starts.
        let reopen = crate::gate::reopens(&action, verdict.as_ref(), triage.as_ref(), failed);
        let action = match (action, note) { (crate::gate::Action::Fix { prompt }, Some(n)) => crate::gate::Action::Fix { prompt: format!("{prompt}\n\n{n}") }, (a, _) => a };
        self.board_gate_apply(project, id, action);
        if reopen { self.board_reopen(project, &[id]); }
    }

    /// Did step `id`'s chat change a file where its check runs, or commit there, since `since` (`new_work`)? Reads its transcript: the job worker only.
    fn board_new_work(&self, project: &str, id: u32, since: f64) -> bool {
        let snap = self.snapshot.read().unwrap().clone();
        let Some(sid) = snap.board_tasks.get(project).and_then(|t| t.get(&id)).and_then(|t| t.session.clone()) else { return false };
        let Some(path) = self.transcripts.lock().unwrap().find(&sid) else { return false };
        if fs::metadata(&path).is_ok_and(|m| crate::util::mtime_ms(&m) <= since) { return false; }
        let Some(log) = crate::console::read_file_tail(&path, 8 << 20) else { return false };
        let mut repos = crate::changes::Repos::default();
        repos.projects([project.to_string()]);
        // (A file another chat's Edit wrote meanwhile isn't this one's.)
        repos.edits(snap.code.iter().flat_map(|(c, v)| v.iter().filter(|e| crate::code::is_edit_tool(&e.tool) && e.state == crate::code::State::Done).filter_map(move |e| Some((c.as_str(), e.path.as_str(), e.ts_start?, e.ts_end?)))));
        // (A folder that isn't the step's worktree: its check couldn't run, and that is what the step is told.)
        step_run_dir(project, &self.board_of(project, id), id).is_ok_and(|dir| new_work(&log, since, &dir, &sid, &mut repos))
    }

    /// The folder a listed chat runs in.
    fn chat_folder(&self, sid: &str) -> Option<String> { self.snapshot.read().unwrap().sessions.iter().find(|s| s.session_id == sid).map(|s| s.cwd.clone()) }

    /// `step_board` with the snapshot's copy.
    fn board_of(&self, project: &str, id: u32) -> Result<Option<crate::board::Board>, String> {
        let copy = self.snapshot.read().unwrap().boards.get(project).cloned();
        step_board(project, id, copy.as_deref())
    }
    /// The board as any one of these steps finds it.
    fn board_of_any(&self, project: &str, ids: &[u32]) -> Option<crate::board::Board> { ids.iter().find_map(|id| self.board_of(project, *id).ok().flatten()) }

    /// Open these steps again when they are ticked off: their work is unproven, so nothing after them may start. One whose [x] can't be
    /// taken off now (BOARD.md locked or malformed) holds what depends on it, and `board_auto_tick` tries again until it works. Runs on the job worker.
    pub(super) fn board_reopen(&self, project: &str, ids: &[u32]) {
        let before = self.board_owed(project);
        for &id in ids {
            let r = reopen_step(project, id);
            let tell = self.board_mem.lock().unwrap().get_mut(project).and_then(|m| match r { Ok(()) => { m.reopen_over(id); None } Err(e) => m.keep_reopen(id, now_ms()).then_some(e) });
            if let Some(e) = tell { self.toast(format!("Board step {}: {e}. The dashboard keeps trying", sref(id)), true); }
        }
        if self.board_owed(project) != before { self.board_checks_write(); }
        self.poke();
    }

    /// What waits for `project`'s BOARD.md: a change is saved, so a restart knows it too.
    fn board_owed(&self, project: &str) -> crate::board::SavedOwed { self.board_mem.lock().unwrap().get(project).map(|m| m.saved_owed()).unwrap_or_default() }

    /// How writing the [~] of step `id` went, whose chat was started. One that couldn't be written is tried again by `board_auto_tick`
    /// until it is: a step that stays [ ] is never checked. Runs on the job worker.
    fn board_started(&self, project: &str, id: u32, r: Result<(), String>) {
        let before = self.board_owed(project);
        let tell = { let mut mem = self.board_mem.lock().unwrap(); let m = mem.entry(project.to_string()).or_default();
            match r { Ok(()) => { m.start_written(id, now_ms()); None } Err(e) => m.keep_start(id, now_ms()).then_some(e) } };
        if let Some(e) = tell { self.toast(format!("Board step {} is started but still reads \"to do\": {e}. The dashboard keeps trying", sref(id)), true); }
        if self.board_owed(project) != before { self.board_checks_write(); }
        self.poke();
    }

    /// Whose failure a failed check of step `id` is, by one API call (blocks: the check's thread only). None = the helpers are off or it
    /// gave no answer: `gate::decide` goes by its file-name rule, as without a key. An exe that was locked by a running copy is known without
    /// the call, also with the helpers off; it is waited for here, so the run that follows can build it.
    /// `clean` = the commit on whose clean copy the check failed as well; `cancel` = "Stop check" ends the wait.
    pub(super) fn board_triage(&self, project: &str, id: u32, command: &str, r: &crate::gate::CheckResult, clean: Option<(&str, &crate::gate::CheckResult)>, cancel: &AtomicBool) -> Option<crate::gate::Triage> {
        use crate::{board::Status, gate::Outcome};
        if let Some(exe) = crate::gate::locked_exe(r) {
            crate::gate::wait_unlocked(exe, crate::gate::UNLOCK_WAIT, || self.quitting.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed));
            return crate::gate::locked_triage(r);
        }
        if !extras_on() { return None; }
        let board = self.board_of(project, id).ok().flatten()?;
        let step = board.step(id)?;
        let snap = self.snapshot.read().unwrap().clone();
        let sid = snap.board_tasks.get(project).and_then(|t| t.get(&id)).and_then(|t| t.session.clone());
        let list = |v: &[String]| { let mut l = v.iter().take(30).cloned().collect::<Vec<_>>().join(", "); if v.len() > 30 { l += &format!(" and {} more", v.len() - 30); } l };
        let mut facts = vec![];
        if let Some(f) = step.files.as_ref().filter(|f| !f.is_empty()) { facts.push(format!("The step's own files: {}", f.join(", "))); }
        match sid.as_ref().and_then(|s| snap.changes.get(s)) {
            Some(ch) if !ch.touched.is_empty() => facts.push(format!("Files the step's chat changed: {}", list(&ch.touched))),
            Some(_) => facts.push("Files the step's chat changed: none.".to_string()),
            None => {}
        }
        if !r.files.is_empty() { facts.push(format!("Project files the output names: {}", list(&r.files))); }
        let others: Vec<String> = board.steps.iter().filter(|s| s.id != id && s.status == Status::Working).map(|s| format!("step {} ({}){}", board.step_ref(s.id), s.title, s.files.as_ref().filter(|f| !f.is_empty()).map(|f| format!(", files: {}", f.join(", "))).unwrap_or_default())).collect();
        facts.push(if others.is_empty() { "Other steps in progress in this repo: none.".to_string() } else { format!("Other steps in progress in this repo: {}", others.join("; ")) });
        let what = match &r.outcome { Outcome::Exited(c) => format!("exited with code {c}"), Outcome::TimedOut => format!("did not finish within {} minutes and was stopped", crate::gate::timed_out_mins(r)), Outcome::NotStarted(m) => format!("could not start: {m}") };
        if let Some((sha, c)) = clean { let n = c.tail.chars().count(); facts.push(format!("The check also failed on a clean copy of the last commit ({sha}), without anybody's uncommitted files and without the files git ignores (a missing one may be all that failed there). The end of that output: {}", c.tail.chars().skip(n.saturating_sub(1500)).collect::<String>())); }
        let t = ask_triage(&triage_question(step_name(&board, id), &step.title, command, &what, &r.tail, &facts));
        log_verdict(project, board.step_ref(id), sid.as_ref(), "triage", triage_word(t.as_ref()), &what);
        t
    }

    /// The reviewer's word on step `id`, whose chat finished and whose check just passed. Blocks on one API call: the check's thread only.
    /// None = go by the check alone, as without a reviewer: it is off, or it could not be asked and the step has something else that
    /// vouches for it (a real check that passed, a worktree merge, or its own chat's [x]). A step with nothing else is never ticked off unread.
    pub(super) fn board_review(&self, project: &str, id: u32, command: &str, r: &crate::gate::CheckResult) -> Option<crate::gate::Verdict> {
        use crate::{board::Status, gate::Verdict as V};
        let seen = self.board_of(project, id);
        let run = match step_run_dir(project, &seen, id) { Ok(d) => d, Err(why) => return Some(V::Unavailable(why)) };
        let board = match review_board(seen, command, judge_on()) { Ok(b) => b, Err(v) => return v };
        let step = board.step(id)?;
        let vouched = !command.trim().is_empty() || step.worktree || step.status == Status::Done;
        // A follow-up in the chat of a step that was already done (its check ran again, as always): its last message isn't about finishing the step.
        if step.status == Status::Done && self.board_mem.lock().unwrap().get(project).is_some_and(|m| m.follow_up(id)) { return None; }
        // What an earlier review left unverified no longer stands once the step finishes again, read by a reviewer or not.
        let clear = |sid: Option<&String>| if let Some(s) = sid.filter(|s| unverified_of(&chat_meta(s)).is_some()) { chat_meta_set(s, json!({ "unverified": null })); };
        if !judge_on() {
            let snap = self.snapshot.read().unwrap().clone();
            clear(snap.board_tasks.get(project).and_then(|t| t.get(&id)).and_then(|t| t.session.as_ref()));
            return (!vouched).then(|| V::Unavailable("the API key is off".into()));
        }
        // Its gate is gone or no longer running (the step was started afresh, or paused meanwhile): nothing to review, and nothing ticked off unread.
        if !self.board_mem.lock().unwrap().get_mut(project).is_some_and(|m| m.gate_reviewing(id, now_ms())) { return (!vouched).then(|| V::Unavailable("the step changed while it was being checked".into())); }
        self.board_checks_save();
        self.poke();
        self.wake();
        let snap = self.snapshot.read().unwrap().clone();
        let sid = snap.board_tasks.get(project).and_then(|t| t.get(&id)).and_then(|t| t.session.clone());
        clear(sid.as_ref());
        let sum = sid.as_ref().and_then(|s| self.transcripts.lock().unwrap().summarize_ttl(s, 8, 900, Duration::ZERO));
        let mut facts = vec![];
        facts.push(if command.trim().is_empty() { "The step has no check command.".to_string() } else { format!("The check `{command}` was run by the dashboard just now and passed.") });
        // Passed on a clean copy only: what is still uncommitted was not in it.
        if let Some(l) = r.tail.lines().next().filter(|l| l.starts_with(CLEAN_MARK)) { facts.push(format!("How that went: {} Those files were not part of the run; if one of them is this step's work, that work is unchecked.", l.trim_matches(['[', ']']))); }
        // What git shows since the step's first chat started. (A step's chat = as in `build_state`; numbers repeat across projects.)
        let start_of = |s: &SessionView| { let path = self.transcripts.lock().unwrap().find(&s.session_id); chat_start(s.started_at, path.as_deref().and_then(first_stamp)) };
        let starts: Vec<(&SessionView, f64)> = snap.sessions.iter().filter(|s| s.board_step == Some(id) && !s.board_gone && (same_path(&s.cwd, project) || chat_worktree(project, &s.cwd, s.board_step).is_some()))
            .filter_map(|s| Some((s, start_of(s)?))).collect();
        let git = starts.iter().map(|x| x.1).min_by(f64::total_cmp).and_then(|t| GitFacts::read(&run, t));
        // Its chat's paths can be held against git only where that chat worked (not once its worktree is gone).
        let judged = git.as_ref().zip(starts.iter().find(|(s, _)| Some(&s.session_id) == sid.as_ref() && same_path(&s.cwd, &run)).map(|x| x.1));
        let changes = sid.as_ref().and_then(|s| snap.changes.get(s)).map(|ch| judged.map_or_else(|| ch.clone(), |(g, start)| g.real(ch, start)));
        if let Some(ch) = &changes {
            let list = |v: &[String]| { let mut l = v.iter().take(30).cloned().collect::<Vec<_>>().join(", "); if v.len() > 30 { l += &format!(" and {} more", v.len() - 30); } l };
            facts.push(changed_fact(&list(&ch.touched), ch.touched.len()));
            facts.extend(scope_facts(&board, id, &ch.out_of_scope));
        } else { facts.push(changed_fact("", 0)); }
        if let Some(f) = &step.files { facts.push(format!("The step's own files: {}", if f.is_empty() { "none (it edits no files)".to_string() } else { f.join(", ") })); }
        facts.extend(step.files.as_ref().and_then(|f| studio_fact(f, std::path::Path::new(&run))));
        facts.extend(git.as_ref().and_then(|g| commits_fact(&g.commits, step.files.as_deref())));
        facts.extend(git_off_fact(&run));
        // (The snapshot's count still has the dropped paths in it.)
        let uncommitted = sid.as_ref().and_then(|s| snap.uncommitted.get(s)).map(|n| match (judged, &changes) { (Some((g, _)), Some(ch)) => g.uncommitted(&ch.touched), _ => *n });
        if let Some(n) = uncommitted.filter(|n| *n > 0) { facts.push(format!("{n} of the files it changed are not committed yet.")); }
        facts.push(heading_fact(step.status));
        // A follow-up that is already finished still took the leftover work over.
        let follow: Vec<String> = board.steps.iter().filter(|s| s.id != id && s.needs.as_ref().is_some_and(|n| n.contains(&id))).map(|s| format!("{} ({}){}", board.step_ref(s.id), s.title, if s.status == Status::Done { ", already done" } else { "" })).collect();
        facts.push(if follow.is_empty() { "Follow-up steps on the board that need this one: none.".to_string() } else { format!("Follow-up steps on the board that need this one: {}", follow.join("; ")) });
        if self.board_mem.lock().unwrap().get(project).and_then(|m| m.gates.get(&id)).is_some_and(|g| g.attempt.asks > 0) { facts.push("The reviewer objected to this step once before; its chat was asked to finish the step or explain, and the last message is its answer.".to_string()); }
        let told = sum.as_ref().and_then(|s| s.told.as_deref());
        let earlier = sum.as_ref().and_then(|s| Some((s.last_user_prompt.as_deref()?, s.reply_before.as_deref()?)));
        let v = ask_judge(&judge_question(step_name(&board, id), &step.title, &step.body, sum.as_ref().and_then(|s| s.reply_end.as_deref()), told, earlier, &facts));
        log_verdict(project, board.step_ref(id), sid.as_ref(), "review", verdict_word(&v), if command.trim().is_empty() { "no check" } else if r.tail.starts_with(CLEAN_MARK) { "passed on a clean copy" } else { "passed" });
        match v {
            // The chat gets the reviewer's doubt first (`gate::MAX_ASKS`), unless it said itself that it waits on the user.
            V::Review(why) if !told.is_some_and(|t| t.starts_with("reply") || t.starts_with("decision")) => Some(V::Doubt(why)),
            V::Unavailable(why) if vouched => { self.toast(format!("Board step {} was not reviewed ({why}); it goes by its check alone", step_name(&board, id)), true); None }
            // The step is ticked off all the same; what was not verified stays with its chat (chat-meta `unverified`).
            V::Unverified(what) => { if let Some(s) = &sid { chat_meta_set(s, json!({ "unverified": what })); } Some(V::Unverified(what)) }
            v => Some(v),
        }
    }

    /// Stop the automation on a step of `board` for the user, and say so.
    pub(super) fn board_gate_pause(&self, project: &str, board: &crate::board::Board, id: u32, why: &str) {
        if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.gate_pause(id, why, now_ms()); }
        self.board_pause_tell(board, id, why);
    }
    fn board_pause_tell(&self, board: &crate::board::Board, id: u32, why: &str) {
        self.board_checks_save();
        self.toast(format!("Board step {} needs you: {why}", step_name(board, id)), true);
    }

    /// Carry out what `gate::decide` said about step `id` (job worker). What can't be done now (BOARD.md locked or malformed, a retry
    /// whose chat doesn't start) is kept, and `board_auto_tick` hands it out again until it works (`AutoMem::keep_undone`; a retry: `START_TRIES`).
    pub(super) fn board_gate_apply(&self, project: &str, id: u32, action: crate::gate::Action) {
        let before = self.board_owed(project);
        let (at, merged) = self.board_mem.lock().unwrap().get(project).map_or((None, false), |m| m.try_begin(id));
        let left = self.board_gate_try(project, id, action.clone(), merged);
        // (No memory of the project any more: it was removed, there is nothing to carry it out on.)
        let tell = self.board_mem.lock().unwrap().get_mut(project).and_then(|m| { let why = left.as_ref().map(|l| l.1.clone()); m.try_end(id, action, at, left.map(|l| l.0), now_ms()).then_some(why).flatten() });
        if let Some(why) = tell { self.toast(format!("Board step {}: {why}. The dashboard keeps trying", sref(id)), true); }
        if self.board_owed(project) != before { self.board_checks_write(); }
        self.poke();
        self.wake();
    }

    /// One try at `board_gate_apply`'s work. `merged` = an earlier try already merged the step's worktree. Returns what kept it from
    /// being done (and whether the worktree is merged by now); None = done, or nothing left to do.
    fn board_gate_try(&self, project: &str, id: u32, action: crate::gate::Action, merged: bool) -> Option<(bool, String)> {
        use crate::{board::Status, gate::Action as A};
        let board = match gate_board(project, id) { Ok(Some(b)) => b, Ok(None) => return None, Err(e) => return Some((merged, e)) };
        let step = board.step(id)?;
        let chat_dir = |sid: Option<&str>| step_chat_dir(project, &Ok(Some(board.clone())), id, sid.and_then(|s| self.chat_folder(s)).as_deref());
        // The plan limit holds every new start and every message the gate would send: the step waits for the user instead.
        if matches!(action, A::Fix { .. } | A::Ask { .. } | A::Resume | A::Retry { .. }) && self.board_pause_now().is_some() {
            // (A doubt that was never sent isn't used up: "Re-run check" asks the chat then.)
            if matches!(action, A::Ask { .. }) { if let Some(g) = self.board_mem.lock().unwrap().get_mut(project).and_then(|m| m.gates.get_mut(&id)) { g.attempt.asks = g.attempt.asks.saturating_sub(1); } }
            self.board_gate_pause(project, &board, id, "the plan limit is nearly used up; use \"Fix it\" or \"Re-run check\" when it has reset");
            return None;
        }
        match action {
            A::Done => {
                // A worktree step is done once its branch is in the main tree. A conflict (or a tree that can't take the merge) stops here:
                // the step reopens if its chat had marked it [x], so nothing after it starts from a tree without its work.
                let waited = !merged && self.board_mem.lock().unwrap().get(project).is_some_and(|m| m.merge_stands(id));
                let blocked = if (step.worktree || waited) && !merged {
                    // (A finished step whose worktree and branch were removed after its merge has nothing left to merge: "Re-run check" must not reopen it.)
                    self.merging.store(true, Ordering::Relaxed);
                    // Git is off in the project folder, which its check didn't have to wait for: the merge does, and nothing starts from a tree without its work.
                    // The same while the Git pane is at work there. One git at a time: a commit made from the pane during the merge would take its staged files.
                    // (No answer from git yet: as while it is busy. `merges_due` tries again once there is one.)
                    let far = if step.worktree { gitops::git_far_now(project) } else { Some(None) };
                    let off = matches!(far, Some(Some(_)));
                    let hold = if far == Some(None) { self.git_hold(project) } else { None };
                    let Some(hold) = hold else {
                        self.merging.store(false, Ordering::Relaxed);
                        let (new, follow) = self.board_mem.lock().unwrap().get_mut(project).map_or((false, false), |m| (m.merge_wait(id, now_ms()), m.follow_up(id)));
                        if new {
                            // (A busy git is no work for the user.)
                            if off { self.board_pause_tell(&board, id, crate::board::MERGE_WAITS); } else { self.board_checks_save(); self.toast(format!("Step {}: {}", step_name(&board, id), crate::board::MERGE_WAITS), false); }
                            // Once, so a [x] the user makes meanwhile stands. (A follow-up in a step that was through leaves it done, as in `board_gate_result_n`; what depends on it waits all the same, `auto_step`.)
                            if own_run_dir(project, id).is_none() { if step.status == Status::Done && let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.was_through(id); } } // (merged and cleaned up long ago)
                            else if !(follow && step.status == Status::Done) { self.board_reopen(project, &[id]); }
                        }
                        return None;
                    };
                    // It waited for that: only the commit that was checked goes in. (With its `Worktree:` line taken out meanwhile it is checked in the project folder.)
                    let mut checked = None;
                    if waited {
                        let tip = if step.worktree { branch_tip(project, id) } else { None };
                        if !self.board_mem.lock().unwrap().get_mut(project).is_some_and(|m| m.merge_go(id, tip.as_deref())) {
                            self.merging.store(false, Ordering::Relaxed);
                            self.board_check_again(project, &board, step);
                            return None;
                        }
                        checked = tip;
                    }
                    let merge = crate::worktree::merge_finished(std::path::Path::new(project), id, &board.step_ref(id), step.status == Status::Done, checked.as_deref());
                    self.merging.store(false, Ordering::Relaxed);
                    self.git_refresh(project); // (first, as in `git_work`: the pane may have read the merge's files as changed)
                    drop(hold);
                    // (A commit that came on the branch in that moment isn't in: it is checked, and goes in after that.)
                    if merge.as_ref().is_ok_and(|m| !matches!(m, crate::worktree::Merged::Conflict(_))) && checked.is_some() && branch_tip(project, id).is_some_and(|t| Some(t) != checked) {
                        self.board_check_again(project, &board, step);
                        return None;
                    }
                    match merge {
                        Ok(crate::worktree::Merged::Conflict(files)) => Some(format!("merging {} into the main tree conflicts in {}; resolve it (in {} or in the main tree), then use \"Re-run check\"",
                            crate::worktree::branch_name(id), files.join(", "), crate::worktree::dir(std::path::Path::new(project), id).display())),
                        Err(e) => Some(format!("merging {} failed: {e}; fix that, then use \"Re-run check\"", crate::worktree::branch_name(id))),
                        Ok(_) => None,
                    }
                } else { None };
                match blocked {
                    Some(why) => {
                        self.board_gate_pause(project, &board, id, &why);
                        self.board_reopen(project, &[id]);
                    }
                    None => {
                        if step.status != Status::Done { if let Err(e) = crate::board::set_status(project, id, Status::Done) { return Some((step.worktree, e)); } }
                        if step.worktree { self.toast(format!("Step {}: {} merged into the main tree", step_name(&board, id), crate::worktree::branch_name(id)), false); }
                    }
                }
            }
            A::Fix { prompt } | A::Ask { prompt } => {
                // A step its chat had already marked [x] is open again until the check passes and the reviewer agrees. Before the message goes
                // out: a chat seen working on a step that still reads [x] counts as a follow-up, which the reviewer doesn't read.
                if step.status != Status::Working { if let Err(e) = crate::board::set_status(project, id, Status::Working) { return Some((merged, e)); } }
                let session = self.snapshot.read().unwrap().board_tasks.get(project).and_then(|t| t.get(&id)).and_then(|t| t.session.clone());
                match session.map(|sid| chat_dir(Some(&sid)).and_then(|d| self.chat_send_now(Some(&sid), &prompt, &[], Some(&d), None, None, vec![], None, false))) {
                    None => self.board_gate_pause(project, &board, id, "its chat isn't listed any more, so there is nobody to send the fix to"),
                    Some(Err(e)) => self.board_gate_pause(project, &board, id, &format!("the fix could not be sent: {e}")),
                    Some(Ok(_)) => {}
                }
            }
            // An API error ended its turn: the same chat goes on, with what "Retry" on the board would send it.
            A::Resume => {
                let session = self.snapshot.read().unwrap().board_tasks.get(project).and_then(|t| t.get(&id)).and_then(|t| t.session.clone());
                match session.map(|sid| chat_dir(Some(&sid)).and_then(|d| self.chat_send_now(Some(&sid), &carry_on_text(&board, step), &[], Some(&d), None, None, vec![], None, false))) {
                    None => self.board_gate_pause(project, &board, id, "its chat stopped on an API error and isn't listed any more, so there is nobody to tell to carry on"),
                    Some(Err(e)) => self.board_gate_pause(project, &board, id, &format!("its chat stopped on an API error and could not be told to carry on: {e}")),
                    Some(Ok(_)) => {}
                }
            }
            A::Retry { effort, model } => {
                // An earlier try couldn't start it, and meanwhile the user got a chat to work on the step: a second one would double it.
                let again = self.board_mem.lock().unwrap().get(project).is_some_and(|m| m.retry_waits(id));
                let taken = self.snapshot.read().unwrap().board_tasks.get(project).and_then(|t| t.get(&id)).is_some_and(chat_on_it);
                if again && taken { return None; }
                // (Not a start that failed: it doesn't count towards `START_TRIES`.)
                if self.low_mem.lock().unwrap().is_some() { return Some((merged, "the PC is low on memory, so its retry waits".into())); }
                let (mode, auto_model) = self.board_auto.lock().unwrap().get(project).cloned().unwrap_or_default();
                let last = self.board_mem.lock().unwrap().get(project).and_then(|m| m.gates.get(&id)).map(|g| (g.command.clone(), g.result.clone()));
                let extra = match last {
                    Some((cmd, Some(r))) if !r.passed() => format!("An earlier attempt at this step did not pass its check `{cmd}`. Start from what is in the repo (git status, git diff) and don't redo finished work. Last check output:\n```\n{}\n```{}", r.tail, self.loose_note(project, id)),
                    _ => "An earlier attempt at this step stopped early. Start from what is in the repo (git status, git diff) and don't redo finished work.".to_string(),
                };
                if let Err(e) = chat_dir(None).and_then(|_| self.board_start_now_e(project, &board, step, mode, model.or(auto_model), false, Some(effort), Some(&extra))) {
                    let stop = self.board_mem.lock().unwrap().get_mut(project).and_then(|m| m.retry_failed(id, &e));
                    match stop { Some(why) => self.board_gate_pause(project, &board, id, &why), None => return Some((merged, format!("the retry could not be started: {}", clip(&e, 400)))) }
                }
            }
            A::Pause { reason } => {
                let stands = self.board_mem.lock().unwrap().get_mut(project).is_some_and(|m| m.pause_carried_out(id, &reason, now_ms()));
                if stands { self.board_pause_tell(&board, id, &reason); }
            }
            A::WaitForSiblings => {}
            // The failure looked like nothing in the code: the same check once more (the gate is already back to "running").
            A::Recheck => {
                let command = self.board_mem.lock().unwrap().get(project).and_then(|m| m.gates.get(&id)).map(|g| g.command.clone());
                // `Checks: shared`, or checks are held (`AutoMem::solo_waits`): it waits its turn like any other check.
                let queued = command.as_ref().is_some_and(|c| !c.trim().is_empty()) && self.board_mem.lock().unwrap().get_mut(project).is_some_and(|m| {
                    // (Not on a step that is "to do": nothing waits for one, `drop_reset`.)
                    let waits = board.shared_checks || (step.status != Status::Todo && m.solo_waits(id));
                    if waits { m.gate_requeue(id, now_ms()); }
                    waits
                });
                if queued {
                    self.board_checks_save();
                } else if let Some(command) = command { self.board_gate_run(GateWork::Check { project: project.to_string(), id, command }); }
            }
        }
        None
    }

    /// "Re-run check": run step `id`'s check again now, with its fix rounds back (the dev board's and the phone's button).
    #[allow(dead_code)]
    pub fn board_check_rerun(&self, project: &str, id: u32) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let board = match b.board_of(&project, id) { Ok(Some(bd)) => bd, Ok(None) => return, Err(e) => { b.toast(e, true); return } };
            let Some(step) = board.step(id) else { return };
            // It passed and waits for its merge: that looks by itself whether there is something new to check, and a new wait would take off a [x] the user made.
            if step.worktree && b.board_mem.lock().unwrap().get(&project).is_some_and(|m| m.merge_stands(id)) {
                if let Some(m) = b.board_mem.lock().unwrap().get_mut(&project) { m.tries_back(id); }
                if gitops::git_far_now(&project) != Some(None) || b.git_busy(&project).is_some() { b.toast(format!("Step {}: {}", step_name(&board, id), crate::board::MERGE_WAITS), false); }
                else if !b.board_merge_due(&project, id) { b.toast(format!("Step {} passed; its work goes into the main tree once its chat has stopped", step_name(&board, id)), false); }
                return;
            }
            // A worktree step with no check "re-runs" its merge.
            // ...and with a reviewer, a step with no check is read again.
            let Some(command) = board.check_for(id).map(String::from).or_else(|| (step.worktree || judge_on()).then(String::new)) else { b.toast(format!("Step {} has no check", step_name(&board, id)), false); return };
            // `Checks: shared`, or checks are held (`AutoMem::solo_waits`): the check waits its turn (a look at the board starts it).
            let shared = board.shared_checks && !command.trim().is_empty();
            let untrusted = crate::trust::holds_checks(std::path::Path::new(&project));
            let own = own_run_dir(&project, id).filter(|_| step.worktree);
            let far = if untrusted { Some(None) } else { gitops::git_far_now(own.as_deref().unwrap_or(&project)) };
            let now_runs = {
                let mut mem = b.board_mem.lock().unwrap();
                let m = mem.entry(project.clone()).or_default();
                m.untrusted = untrusted; m.unlooked.remove(&id); m.far.remove(&id); // (there may have been no look at this board yet)
                let unsure = far.is_none();
                match far { None => { m.unlooked.insert(id); } Some(Some(why)) => { m.far.insert(id, own.is_some().then_some(why)); } Some(None) => {} }
                if step.status == crate::board::Status::Todo && (shared || !command.trim().is_empty() && m.solo_waits(id)) {
                    drop(mem);
                    // (A step on "to do" isn't kept in the queue.)
                    b.toast(if unsure && !shared { format!("Step {}: git gave no answer in its folder yet, so its check didn't start. Try again in a moment", step_name(&board, id)) } else { format!("Step {} is to do: start it first, its check runs when its chat finishes", step_name(&board, id)) }, false);
                    return;
                }
                let ctx = crate::board::GateCtx { effort: step.effort.as_deref(), model: None, files: step.files.as_deref(), command: &command };
                let go = if shared { m.gate_queue(id, &ctx, now_ms()); false } else { m.solo_ask(id, &ctx, now_ms()) };
                m.tries_back(id);
                go
            };
            b.board_checks_save();
            b.poke();
            if now_runs { b.board_gate_run(GateWork::Check { project, id, command }); }
        });
    }

    /// "Fix it": send the last failed check's output to the step's chat now.
    #[allow(dead_code)]
    pub fn board_check_fix(&self, project: &str, id: u32) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let note = b.loose_note(&project, id);
            let prompt = {
                let mut mem = b.board_mem.lock().unwrap();
                let Some(g) = mem.get_mut(&project).and_then(|m| m.gates.get_mut(&id)) else { return };
                // Its check is running, waits its turn or is being read right now: that result is the one to go by.
                if matches!(g.phase, crate::board::CheckPhase::Running | crate::board::CheckPhase::Queued | crate::board::CheckPhase::Reviewing) { return; }
                let Some(r) = g.result.as_ref().filter(|r| !r.passed()) else { return };
                let p = crate::gate::fix_prompt(&g.command, r, (g.attempt.fixes + 1).min(crate::gate::MAX_FIX_ROUNDS));
                g.attempt.fixes += 1;
                g.phase = crate::board::CheckPhase::Fixing;
                // (From now: a shared board holds its checks until this fix's chat is seen working.)
                g.at = now_ms();
                p + &note
            };
            b.board_checks_save();
            b.board_gate_apply(&project, id, crate::gate::Action::Fix { prompt });
        });
    }

    /// Set a board step's status (the checkbox). One-line edit of the file on the job worker.
    pub fn board_set(&self, project: &str, id: u32, status: crate::board::Status) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let before = b.board_owed(&project);
            let set = crate::board::set_status(&project, id, status);
            // The user's word goes over a [~] that still had to be written.
            if set.is_ok() { if let Some(m) = b.board_mem.lock().unwrap().get_mut(&project) { m.start_over(id); } }
            if let Err(e) = set { b.toast(e, true); }
            // Ticked off by hand: the user has looked, so a pause the reviewer asked for or its chat's early end left is settled, and a retry that still waits to start isn't wanted.
            else if status == crate::board::Status::Done {
                let cleared = b.board_mem.lock().unwrap().get_mut(&project).is_some_and(|m| { m.user_done(id) });
                if cleared { b.board_checks_save(); }
            }
            if b.board_owed(&project) != before { b.board_checks_write(); }
            b.poke();
        });
    }

    /// Take step `id` off the board (its heading and body are removed from BOARD.md).
    pub fn board_delete(&self, project: &str, id: u32) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| { match crate::board::delete_step(&project, id) { Ok(()) => board_detach(b, &project), Err(e) => b.toast(e, true) } b.poke(); });
    }

    /// Take every step (or only the finished ones) off the board.
    pub fn board_clear(&self, project: &str, only_done: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| { match crate::board::clear_steps(&project, only_done) {
            Ok(kept) => {
                board_detach(b, &project);
                if let Some((n, file)) = kept { b.toast(format!("Cleared {n} step{}; a copy is in {}", if n == 1 { "" } else { "s" }, file.display()), false); }
            }
            Err(e) => b.toast(e, true),
        } b.poke(); });
    }

    /// Resolve a step that's stuck or half done: open a new chat that checks what's really finished, completes the rest,
    /// and ticks the step off. Works even while another chat is still on the step (the new chat takes over the step's link).
    pub fn board_resolve(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>) { self.board_resolve_sel(project, id, mode, model, true) }
    /// `select` = open the new chat on the PC (false for the phone: it must not move the PC window's selection).
    pub fn board_resolve_sel(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>, select: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        // Its chat finished and its check or review is under way: the dashboard ticks it off itself (a resolve here only doubled the work).
        let pending = { let snap = self.snapshot.read().unwrap(); snap.board_tasks.get(project).and_then(|t| t.get(&id)).is_some_and(|t| crate::board::check_pending(t.state, snap.board_auto.checks.get(project).and_then(|c| c.get(&id))))
            .then(|| snap.boards.get(project).map_or_else(|| sref(id), |bd| step_name(bd, id))) };
        if let Some(name) = pending { self.toast(format!("Step {name}'s check or review is under way; the dashboard ticks it off when it passes"), false); return; }
        // It passed and waits for its merge: nothing to finish, and a new chat's fresh gate would forget that wait.
        // (Not with its `Worktree:` line taken out meanwhile: nothing is merged then.)
        let own_tree = self.snapshot.read().unwrap().boards.get(project).and_then(|b| b.step(id)).is_none_or(|s| s.worktree);
        if own_tree && self.board_mem.lock().unwrap().get(project).is_some_and(|m| m.merge_stands(id)) {
            let name = self.snapshot.read().unwrap().boards.get(project).map_or_else(|| sref(id), |bd| step_name(bd, id));
            self.toast(format!("Step {name}: {}", crate::board::MERGE_WAITS), false); return;
        }
        // A second tap (PC, phone) soon after the first: one resolve chat per step (three were once started for one step within a minute).
        // Looked at and recorded on the job worker, where taps run in order: only a chat that really started counts.
        static LAST: std::sync::OnceLock<Mutex<HashMap<(String, u32), Instant>>> = std::sync::OnceLock::new();
        let project = project.to_string();
        self.job(move |b| {
            let key = (project.clone(), id);
            let recent = |t: &Instant| t.elapsed() < Duration::from_secs(RESOLVE_AGAIN_SECS);
            let board = match b.board_of(&project, id) { Ok(Some(bd)) => bd, Ok(None) => { b.toast(format!("Step {} isn't on the board any more", sref(id)), true); return } Err(e) => { b.toast(e, true); return } };
            if LAST.get_or_init(Default::default).lock().unwrap().get(&key).is_some_and(recent) { b.toast(format!("A resolve chat for step {} was just started", step_name(&board, id)), false); return; }
            let Some(step) = board.step(id) else { return };
            // A `Worktree: yes` step's work is in its worktree, and that is what gets merged.
            let (dir, in_wt) = match resolve_dir(&project, step) { Ok(x) => x, Err(why) => { b.toast(format!("No resolve chat for step {}: {why}", step_name(&board, id)), true); return } };
            let text = resolve_text(&board, step, &project, in_wt);
            match b.chat_send_now(None, &text, &[], Some(&dir), mode, model, vec![], b.step_agent(&project, step), select) {
                Ok(sid) => {
                    { let mut last = LAST.get_or_init(Default::default).lock().unwrap(); last.retain(|_, t| recent(t)); last.insert(key, Instant::now()); }
                    // Its check and review begin afresh, as for any new chat on a step: what the old chat was asked and tried isn't held against this one.
                    if let Some(m) = b.board_mem.lock().unwrap().get_mut(&project) { m.gate_reset(id); }
                    b.board_checks_save();
                    chat_meta_set(&sid, json!({ "boardStep": id, "boardGone": false }));
                    let remapped = b.phone_remap.lock().unwrap().get(&sid).cloned();
                    if let Some(n) = remapped.as_ref() { chat_meta_set(n, json!({ "boardStep": id, "boardGone": false })); }
                    let stage = board.stage_of(id).and_then(|i| board.stages.get(i)).map(|s| s.title.as_str()).unwrap_or("");
                    b.file_step_chat(&project, step, stage, &sid, remapped.as_deref());
                    if step.status == crate::board::Status::Todo { b.board_started(&project, id, mark_started(&project, id)); }
                }
                Err(e) => b.toast(e, true),
            }
            b.wake();
        });
    }

    /// Start a new chat in `project` that works on board step `id`; marks the step in progress once the chat is running.
    pub fn board_start(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) || self.board_hold(project, &[id], &mode, &model, false) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let board = match gate_board(&project, id) { Ok(Some(bd)) => bd, Ok(None) => { b.toast(format!("Step {} isn't on the board any more", sref(id)), true); return } Err(e) => { b.toast(e, true); return } };
            let Some(step) = board.step(id) else { return };
            // A second tap (PC, phone) while the first start was still on its way: the file already says [~] by now (jobs run in order).
            let busy = b.snapshot.read().unwrap().board_tasks.get(&project).and_then(|t| t.get(&id)).is_some_and(|t| matches!(t.state, crate::board::TaskState::Running | crate::board::TaskState::NeedsYou));
            if step.status != crate::board::Status::Todo || busy { b.toast(format!("Step {} is already started", step_name(&board, id)), false); return; }
            b.board_start_now(&project, &board, step, mode, model, true);
            b.wake();
        });
    }

    /// Start a chat for each of these steps at once (a whole stage: "Start stage"). Steps that aren't "to do" any more are skipped.
    /// While the limit pause is on or memory is low they wait for that to end instead (`board_hold`).
    pub fn board_start_many(&self, project: &str, ids: Vec<u32>, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        // One whose files a started step holds, or one before it in the list, doesn't go in the queue either: it is skipped as in `board_start_job`,
        // which no longer looks at the started ones when the queue goes.
        let ids = if self.low_mem.lock().unwrap().is_none() { ids } else {
            let snap = self.snapshot.read().unwrap().clone();
            let (board, tasks) = (snap.boards.get(project), snap.board_tasks.get(project));
            let mut go: Vec<u32> = vec![];
            for id in ids {
                let active = |y: u32| go.contains(&y) || tasks.and_then(|t| t.get(&y)).is_some_and(|t| matches!(t.state, crate::board::TaskState::Running | crate::board::TaskState::NeedsYou)) || board.and_then(|b| b.step(y)).is_some_and(|s| s.status == crate::board::Status::Working);
                match board.and_then(|b| b.holders_with(id, &active, &|_| false).into_iter().next().map(|h| (b, h))) {
                    Some((b, (y, f))) => self.toast(format!("Step {} waits on {}: {f}", b.step_ref(id), b.step_ref(y)), false),
                    None => go.push(id),
                }
            }
            go
        };
        if self.board_hold(project, &ids, &mode, &model, true) { return; }
        self.board_start_job(project, ids.into_iter().map(|id| (id, mode.clone(), model.clone())).collect(), true);
    }

    /// `board_start` for the phone: the PC's window doesn't go to the new chat.
    pub fn board_start_quiet(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) || self.board_hold(project, &[id], &mode, &model, false) { return; }
        self.board_start_job(project, vec![(id, mode, model)], true);
    }

    /// Start a chat for each `(step, mode, model)`, pause or not. `loud` = say so when the board file can't be used.
    pub(super) fn board_start_job(&self, project: &str, list: Vec<(u32, Option<String>, Option<String>)>, loud: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            let board = match start_board(&project) {
                Ok(bd) => bd,
                Err(e) if loud => { b.toast(e, true); return }
                // Nobody clicked just now, and the automation asks for each start once: it is due again later.
                Err(_) => { if let Some(m) = b.board_mem.lock().unwrap().get_mut(&project) { for (id, mode, model) in list { m.start_again(id, mode, model, now_ms()); } } b.board_auto_save(); return }
            };
            // Not the ones a chat is already on: the heading turns [~] a moment after its chat starts.
            let busy = |id: u32| b.snapshot.read().unwrap().board_tasks.get(&project).and_then(|t| t.get(&id)).is_some_and(|t| matches!(t.state, crate::board::TaskState::Running | crate::board::TaskState::NeedsYou));
            // Two steps that share files never start in the same batch: the one earlier in the list goes, the other waits its turn on the board.
            // A clicked batch ("Start stage", the phone's stage/run, which pick by stage) also skips steps whose files a started step holds;
            // auto starts were already judged on the board, and a "Start anyway" held through a pause must still go.
            let mut started: Vec<u32> = vec![];
            for (id, mode, model) in list {
                let Some(step) = board.step(id).filter(|s| s.status == crate::board::Status::Todo && !busy(s.id)) else { continue };
                let active = |y: u32| started.contains(&y) || (loud && (busy(y) || board.step(y).is_some_and(|s| s.status == crate::board::Status::Working)));
                if let Some((y, f)) = board.holders_with(id, &active, &|_| false).into_iter().next() {
                    if loud { b.toast(format!("Step {} waits on {}: {f}", board.step_ref(id), board.step_ref(y)), false); }
                    continue;
                }
                b.board_start_now(&project, &board, step, mode, model, false);
                started.push(id);
            }
            b.wake();
        });
    }

    /// Carry on with a step whose chat stopped (failed, hit the limit, or finished without marking it done): same chat, so it keeps what it did.
    /// A step whose chat the dashboard no longer lists gets a new one.
    pub fn board_retry(&self, project: &str, id: u32, mode: Option<String>, model: Option<String>) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            // (It only reads the step: a limit continue is sent once, so a locked file must not lose it.)
            let seen = b.board_of(&project, id);
            let session = b.snapshot.read().unwrap().board_tasks.get(&project).and_then(|t| t.get(&id)).and_then(|t| t.session.clone());
            let dir = step_chat_dir(&project, &seen, id, session.as_deref().and_then(|s| b.chat_folder(s)).as_deref());
            let board = match seen { Ok(Some(bd)) => bd, Ok(None) => { b.toast(format!("Step {} isn't on the board any more", sref(id)), true); return } Err(e) => { b.toast(e, true); return } };
            let Some(step) = board.step(id) else { return };
            match session {
                Some(sid) => {
                    match dir.and_then(|d| b.chat_send_now(Some(&sid), &carry_on_text(&board, step), &[], Some(&d), None, None, vec![], None, false)) {
                        Ok(_) if step.status == crate::board::Status::Todo => b.board_started(&project, id, mark_started(&project, id)),
                        Ok(_) => if step.status != crate::board::Status::Working { if let Err(e) = crate::board::set_status(&project, id, crate::board::Status::Working) { b.toast(e, true); } },
                        Err(e) => b.toast(e, true),
                    }
                }
                None => match dir { Ok(_) => b.board_start_now(&project, &board, step, mode, model, false), Err(e) => b.toast(e, true) },
            }
            b.wake();
        });
    }

    /// Start a new chat on one step and mark it in progress. Runs on the job worker; `select` opens the chat.
    pub(super) fn board_start_now(&self, project: &str, board: &crate::board::Board, step: &crate::board::Step, mode: Option<String>, model: Option<String>, select: bool) {
        if let Err(e) = self.board_start_now_e(project, board, step, mode, model, select, None, None) { self.toast(e, true); }
    }

    /// `board_start_now` with an effort that replaces the step's own (the gate's retry one level up) and a note for the chat. Err = why it didn't start (the caller says so).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn board_start_now_e(&self, project: &str, board: &crate::board::Board, step: &crate::board::Step, mode: Option<String>, model: Option<String>, select: bool, effort: Option<String>, extra: Option<&str>) -> Result<(), String> {
        let stage = board.stage_of(step.id).and_then(|i| board.stages.get(i)).map(|s| s.title.as_str()).unwrap_or("");
        let (id, rel) = (step.id, crate::board::REL_PATH);
        let place = board.feature_of(id).map(|f| format!(", step {} under `# Feature {}`", id % 1000, f.num)).unwrap_or_default();
        let text = format!("Board step {}: {}\n\n{}\n\n---\nThis is step {} of the project board ({rel}{place}). Do this step only. {} {}{}",
            step_name(board, id), step.title, if step.body.is_empty() { "(No details were written for this step: work it out from the title and the rest of the board.)" } else { &step.body }, board.step_ref(id), done_clause(board, id), crate::board::UNFINISHED,
            extra.map(|e| format!("\n\n{e}")).unwrap_or_default());
        let gate_retry = effort.is_some();
        // A `Worktree: yes` step runs in its own worktree (made now, or reused); where that can't be done the step doesn't start.
        let dir = step_dir(project, step).map_err(|e| format!("Step {} can't start in a worktree: {e}", step_name(board, id)))?;
        let text = if step.worktree { format!("{text}\n\nThe main project folder is {project}; its board file ({rel}) is there, not here.") } else { text };
        // Only after the chat started: a failed start mustn't leave the step "in progress" with nothing running.
        let sid = self.chat_send_now_e(None, &text, &[], Some(&dir), mode, model, vec![], self.step_agent(project, step), effort.or(step.effort.clone()), select)?;
        // Only the gate's own retry (it passes an effort) continues the gate; any other start begins the step afresh.
        if !gate_retry { if let Some(m) = self.board_mem.lock().unwrap().get_mut(project) { m.gate_reset(id); } self.board_checks_save(); }
        // Link the chat to its step (the board's "Open chat"). If init already remapped the id, tag the new one too.
        chat_meta_set(&sid, json!({ "boardStep": id, "boardGone": false }));
        let remapped = self.phone_remap.lock().unwrap().get(&sid).cloned();
        if let Some(n) = remapped.as_ref() { chat_meta_set(n, json!({ "boardStep": id, "boardGone": false })); }
        self.board_started(project, id, crate::board::set_status(project, id, crate::board::Status::Working));
        // File it: the step's `Area:` line, else the stage title's best match, else General. A step without a line is flagged.
        self.file_step_chat(project, step, stage, &sid, remapped.as_deref());
        Ok(())
    }

    /// The agent a step's new chat runs as: the one picked on the dev board, else the step's `Agent:` line.
    /// A name that isn't one of the project's agents is dropped (the chat starts as plain Claude) rather than failing the start.
    pub(super) fn step_agent(&self, project: &str, step: &crate::board::Step) -> Option<String> {
        let picked = self.board_agent.lock().unwrap().get(&(project.to_string(), step.id)).cloned();
        picked.or(step.agent.clone()).filter(|a| !a.is_empty() && crate::board::agents(project).contains(a))
    }

    /// The agent picked on the dev board for step `id` (None = the step's suggestion, "" = no agent).
    pub fn board_agent(&self, project: &str, id: u32) -> Option<String> { self.board_agent.lock().unwrap().get(&(project.to_string(), id)).cloned() }

    /// Pick the agent step `id` starts with; None goes back to the step's suggestion.
    pub fn board_set_agent(&self, project: &str, id: u32, agent: Option<String>) {
        let mut g = self.board_agent.lock().unwrap();
        match agent { Some(a) => { g.insert((project.to_string(), id), a); } None => { g.remove(&(project.to_string(), id)); } }
    }

    /// Start a new chat that turns `goal` into board steps (it writes the file; it doesn't do the work).
    pub fn board_plan(&self, project: &str, goal: &str, mode: Option<String>, model: Option<String>) { self.board_plan_sel(project, goal, mode, model, true) }
    pub fn board_plan_sel(&self, project: &str, goal: &str, mode: Option<String>, model: Option<String>, select: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let text = plan_text(goal, fs::symlink_metadata(crate::board::path_for(project)).is_ok());
        let project = project.to_string();
        self.job(move |b| {
            let agents = crate::board::agents(&project);
            let text = if agents.is_empty() { format!("{text}\nThis project has no Claude Code agents: write no `Agent:` lines.") }
                else { format!("{text}\nAgents a step can suggest with an `Agent:` line (only these): {}.", agents.join(", ")) };
            if let Err(e) = b.chat_send_now(None, &text, &[], Some(&project), mode, model, vec![], None, select) { b.toast(e, true); }
            b.wake();
        });
    }

    /// "Regroup": a chat that moves the board's not-started steps into as few stages as possible, so they run at the same time.
    pub fn board_regroup(&self, project: &str, mode: Option<String>, model: Option<String>) { self.board_regroup_sel(project, mode, model, true) }
    pub fn board_regroup_sel(&self, project: &str, mode: Option<String>, model: Option<String>, select: bool) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let text = format!("Regroup the open steps of this project's BOARD.md so that steps which can run at the same time share a stage. Don't start the work itself.

Rules: only steps marked [ ] move. An open step never moves into a stage that holds a [x] or [~] step (the board would never start it there): it goes into the stages after the last started one. Steps marked [x] or [~], their stages and their order stay exactly as they are, and so do every step's number, title, text and status, except that each open step gets a correct `Files:` line and `Needs:` line. Read each open step (and enough of the code it points at) to know which files it will edit and which earlier step's result it needs. Write the files as its `Files:` line (only comma-separated paths; replace a `Files:` line that has words or notes in it, and keep those notes on another line) and the steps whose result it uses as its `Needs:` line (only those: sharing files is not a need). Then put every open step in the earliest stage it can run in: later only when it needs the finished result of another open step, or edits a file a step of that stage also edits. Rewrite the `# Stage <n>: <title>` headings of the open part to match (as few stages as possible, numbered on from the last started stage; a board without stage headings gets them for the open part only). Write BOARD.md in one edit after re-reading it. When two steps only collide on one shared file and are otherwise independent, say so in your report instead of splitting them. End with the new stages, and for each one-step stage what it waits on.

---
{}", crate::board::FORMAT);
        let project = project.to_string();
        self.job(move |b| {
            if let Err(e) = b.chat_send_now(None, &text, &[], Some(&project), mode, model, vec![], None, select) { b.toast(e, true); }
            b.wake();
        });
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Triage;

    #[test]
    fn a_limit_stop_goes_by_the_meters_and_holds_no_start() {
        use crate::usage::{Limit, Limits};
        let l = |pct: f64, at: f64| Some(Limit { pct, resets_at: Some(at), stale: false });
        let full = Limits { five_hour: l(100.0, 5.0), seven_day: l(93.0, 50.0), ..Default::default() };
        assert_eq!(limits_stop_reset(&full), Some(5.0));
        assert!(limits_pause(&full).is_none(), "starts are never held");
        // The 5-hour window has reset since: its old reading says nothing.
        let past = Limits { five_hour: Some(Limit { pct: 100.0, resets_at: Some(5.0), stale: true }), ..full.clone() };
        assert_eq!(limits_stop_reset(&past), None);
    }

    #[test]
    fn a_board_that_cannot_be_read_is_not_a_step_that_is_gone() {
        let d = std::env::temp_dir().join(format!("catz-gate-board-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let (p, f) = (d.to_string_lossy().into_owned(), crate::board::path_for(&d.to_string_lossy()));
        // A folder in the file's place: it is there, and reading it fails (as for a locked file).
        fs::create_dir(&f).unwrap();
        assert!(gate_board(&p, 1).is_err());
        fs::remove_dir(&f).unwrap();
        fs::write(&f, "# Board: t\n## [~] 1. a\n").unwrap();
        assert_eq!(gate_board(&p, 1).unwrap().map(|b| b.steps.len()), Some(1));
        assert!(gate_board(&p, 2).unwrap().is_none(), "gone");
        fs::write(&f, "# Board: t\n## [~] 1. a\n## [ ] 1. b\n").unwrap();
        assert!(gate_board(&p, 2).is_err(), "malformed: it may be there once the file is fixed");
        let _ = fs::remove_dir_all(&d);
    }

    /// A project folder whose BOARD.md is there and can't be read (a folder in the file's place), and what the snapshot has of it.
    fn locked(tag: &str, text: &str) -> (std::path::PathBuf, String, crate::board::Board) {
        let d = std::env::temp_dir().join(format!("catz-board-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("BOARD.md")).unwrap();
        let p = d.to_string_lossy().into_owned();
        (d, p, crate::board::parse(text))
    }
    fn unlock(p: &str, text: &str) { let f = crate::board::path_for(p); if f.is_dir() { fs::remove_dir(&f).unwrap(); } fs::write(&f, text).unwrap(); }

    #[test]
    fn retry_goes_by_the_last_board_while_the_file_is_locked() {
        let (d, p, copy) = locked("retry", "# Board: t\n## [~] 1. a\n");
        assert_eq!(step_board(&p, 1, Some(&copy)).unwrap().map(|b| b.steps.len()), Some(1), "the last copy");
        assert!(step_board(&p, 2, Some(&copy)).is_err() && step_board(&p, 1, None).is_err(), "no telling: not a step that is gone");
        unlock(&p, "# Board: t\n## [~] 2. b\n");
        assert!(step_board(&p, 1, Some(&copy)).unwrap().is_none(), "the file can be read: it decides");
        unlock(&p, "# Board: t\n## [~] 2. b\n## [ ] 2. c\n");
        assert!(step_board(&p, 1, Some(&copy)).unwrap().is_some(), "malformed and without the step: the copy");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn start_from_a_locked_board_is_an_error_not_an_empty_board() {
        let (d, p, _) = locked("start", "");
        assert!(start_board(&p).is_err());
        unlock(&p, "# Board: t\n## [ ] 1. a\n## [ ] 1. b\n");
        assert!(start_board(&p).is_err(), "malformed");
        unlock(&p, "# Board: t\n## [ ] 1. a\n");
        assert_eq!(start_board(&p).unwrap().steps.len(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn review_of_a_step_on_a_locked_board_never_ticks_it_off_unread() {
        use crate::gate::Verdict as V;
        let (d, p, copy) = locked("review", "# Board: t\n## [~] 1. a\n");
        assert!(review_board(step_board(&p, 1, Some(&copy)), "", true).is_ok(), "reviewed by the last copy");
        assert!(matches!(review_board(step_board(&p, 1, None), "", true), Err(Some(V::Unavailable(_)))));
        assert!(matches!(review_board(step_board(&p, 1, None), "", false), Err(Some(V::Unavailable(_)))), "no check vouches for it either");
        assert!(matches!(review_board(step_board(&p, 1, None), "cargo test", true), Err(Some(V::Unavailable(_)))));
        assert!(matches!(review_board(step_board(&p, 1, None), "cargo test", false), Err(None)), "no reviewer: the check alone, as always");
        unlock(&p, "# Board: t\n## [~] 2. b\n");
        assert!(matches!(review_board(step_board(&p, 1, Some(&copy)), "", true), Err(None)), "gone from the board");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_locked_board_does_not_move_a_worktree_steps_check_to_the_main_folder() {
        let (d, p, copy) = locked("dir", "# Board: t\n## [~] 1. a\nWorktree: yes\n\n## [~] 2. b\n");
        for a in [&["init", "-q", "-b", "main"][..], &["commit", "-q", "--allow-empty", "-m", "init"]] { crate::git::by_hand(&d, a); }
        let wt = [1, 2].map(|id| Ok(crate::worktree::create(&d, id).unwrap().to_string_lossy().into_owned()));
        let dir = |id: u32, copy: Option<&crate::board::Board>| step_run_dir(&p, &step_board(&p, id, copy), id);
        assert_eq!(dir(1, Some(&copy)), wt[0]);
        assert_eq!(dir(1, None), wt[0], "nothing to go by but the worktree that is there");
        assert_eq!(dir(2, Some(&copy)), Ok(p.clone()), "not a worktree step");
        let _ = fs::remove_dir_all(&d);
    }

    /// A repo somebody unpacked where a step's worktree goes: its check, its fixes and a resolve chat don't run there, nor in the project folder unsaid.
    #[test]
    fn no_check_and_no_chat_runs_in_a_planted_worktree() {
        let d = std::env::temp_dir().join(format!("catz-board-planted-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap();
        let p = d.to_string_lossy().into_owned();
        let init = |d: &std::path::Path| for a in [&["init", "-q", "-b", "board/1"][..], &["commit", "-q", "--allow-empty", "-m", "init"]] { crate::git::by_hand(d, a); };
        init(&d);
        let board = crate::board::parse("# Board: t\n## [~] 1. a\nWorktree: yes\n\n## [~] 2. b\n");
        let seen = Ok(Some(board.clone()));
        let run = |id: u32| run_there(&step_run_dir(&p, &seen, id), "echo ran> ran.txt", Duration::from_secs(60), &Default::default(), false).unwrap();
        let resolve = |id: u32| resolve_dir(&p, board.step(id).unwrap());
        assert_eq!(resolve(1), Ok((p.clone(), false)), "no worktree: what there is lies in the project folder");
        let theirs = crate::worktree::dir(&d, 1);
        fs::create_dir_all(&theirs).unwrap(); init(&theirs);
        let (check, chat) = (run(1).outcome, resolve(1));
        let said = |why: &str| why.contains("board-1") && why.contains("not the worktree");
        assert!(matches!(&check, crate::gate::Outcome::NotStarted(why) if said(why)) && chat.as_ref().is_err_and(|e| said(e)), "the check: {check:?}, the resolve chat: {chat:?}");
        assert!(!theirs.join("ran.txt").exists() && !d.join("ran.txt").exists());
        assert_eq!(resolve(2), Ok((p.clone(), false)));
        assert!(run(2).passed() && d.join("ran.txt").exists(), "a step without a worktree goes as before");
        let _ = fs::remove_dir_all(&d);
    }

    /// The whole way of a step that must open again while BOARD.md is locked: kept, tried again, open.
    #[test]
    fn reopen_on_a_locked_board_is_tried_again_until_the_step_is_open() {
        let text = "# Board: t\n## [x] 1. a\n";
        let (d, p, copy) = locked("reopen", text);
        let mut m = crate::board::AutoMem::default();
        m.gate_begin(1, &crate::board::GateCtx { effort: None, model: None, files: None, command: "" }, 1e3);
        m.gate_pause(1, "the reviewer asks for a look", 2e3);
        assert!(reopen_step(&p, 1).is_err());
        assert!(m.keep_reopen(1, 2e3), "told");
        unlock(&p, text);
        assert_eq!(m.reopen_due(&copy, 1e6), [1]);
        reopen_step(&p, 1).unwrap();
        m.reopen_over(1);
        assert_eq!(fs::read_to_string(crate::board::path_for(&p)).unwrap(), "# Board: t\n## [~] 1. a\n");
        assert!(m.reopen_due(&copy, 1e9).is_empty());
        reopen_step(&p, 1).unwrap(); // open already: nothing to do
        reopen_step(&p, 7).unwrap(); // gone: the same
        let _ = fs::remove_dir_all(&d);
    }

    /// The [~] of a step whose chat was started while BOARD.md couldn't be written: kept, tried again, written once.
    #[test]
    fn a_started_step_on_a_locked_board_is_marked_once_it_can_be() {
        let text = "# Board: t\n## [ ] 1. a\n";
        let (d, p, copy) = locked("started", text);
        let chats = HashMap::from([(1, crate::board::ChatState::Busy)]);
        let mut m = crate::board::AutoMem::default();
        assert!(mark_started(&p, 1).is_err());
        assert!(m.keep_start(1, 1e3), "told");
        unlock(&p, text);
        assert_eq!(m.starts_due(&copy, &chats, 1e6), [1]);
        mark_started(&p, 1).unwrap();
        m.start_written(1, 1e6);
        let read = || fs::read_to_string(crate::board::path_for(&p)).unwrap();
        assert_eq!(read(), "# Board: t\n## [~] 1. a\n");
        assert!(m.starts_due(&copy, &chats, 1e9).is_empty());
        // Its chat ticked it off before the try: that stays. Gone: nothing to do.
        unlock(&p, "# Board: t\n## [x] 1. a\n");
        mark_started(&p, 1).unwrap();
        mark_started(&p, 7).unwrap();
        assert_eq!(read(), "# Board: t\n## [x] 1. a\n");
        let _ = fs::remove_dir_all(&d);
    }

    /// A retry that can't get its worktree: after its last try the step is paused with what git said.
    #[test]
    fn a_retry_that_cannot_start_pauses_with_the_real_error() {
        let (d, p, copy) = locked("retry-start", "# Board: t\n## [~] 1. a\nWorktree: yes\n");
        let mut m = crate::board::AutoMem::default();
        let ctx = crate::board::GateCtx { effort: None, model: None, files: None, command: "" };
        assert!(matches!(m.gate_decide(1, crate::gate::End::StoppedEarly, None, &ctx, 1e3), crate::gate::Action::Retry { .. }));
        let why = (0..crate::board::START_TRIES).find_map(|_| m.retry_failed(1, &step_dir(&p, copy.step(1).unwrap()).unwrap_err())).unwrap();
        m.gate_pause(1, &why, 2e3);
        assert!(matches!(&m.gates[&1].phase, crate::board::CheckPhase::Paused(w) if w.starts_with("the retry could not be started: ") && w.contains("is not the root of a git repository")), "{why}");
        let _ = fs::remove_dir_all(&d);
    }

    /// Only a turn that ended on "done" takes a paused check up again.
    #[test]
    fn a_done_counts_only_when_the_last_turn_ended_on_it() {
        let sum = |told: Option<&str>, cut_off: bool| crate::transcript::Summary { told: told.map(String::from), told_at: if told.is_some() { 5e3 } else { 0.0 }, last_ts: 9e3, cut_off, ..Default::default() };
        assert_eq!(said_done_at(&sum(Some("done"), false)), Some(5e3));
        for (told, cut_off) in [(Some("done"), true), (Some("waiting: the build"), false), (Some("reply: go-ahead to push"), false), (Some("decision: which one"), false), (None, false)] {
            assert_eq!(said_done_at(&sum(told, cut_off)), None, "{told:?} {cut_off}");
        }
    }

    #[test]
    fn a_waiting_retry_leaves_a_step_to_the_chat_that_is_on_it() {
        use crate::board::{Task, TaskState as T};
        let on = |state: T, sid: Option<&str>| chat_on_it(&Task { state, session: sid.map(String::from) });
        assert!(on(T::Running, Some("s")) && on(T::NeedsYou, Some("s")) && on(T::Paused, Some("s")));
        assert!(!on(T::Running, None), "[~] with no chat: nobody works on it");
        assert!(!on(T::Failed, Some("s")) && !on(T::Check, Some("s")), "the chat the retry replaces");
    }

    // ---- what git shows about a step's work ----
    use std::path::{Path, PathBuf};
    /// The commit times of these tests: long ago, and the start of the step's chat between them.
    const OLD: u64 = 1_700_000_000;
    const NEW: u64 = 1_700_200_000;
    const START: f64 = 1_700_100_000_500.0;

    fn git(d: &Path, at: u64, args: &[&str]) {
        let mut c = std::process::Command::new("git");
        c.arg("-C").arg(d).args(args).env("GIT_COMMITTER_DATE", format!("@{at} +0000")).env("GIT_AUTHOR_DATE", format!("@{at} +0000"));
        #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
        let o = c.output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }
    fn write(d: &Path, p: &str) { let f = d.join(p); fs::create_dir_all(f.parent().unwrap()).unwrap(); fs::write(f, format!("{p} {}\n", crate::util::new_uuid())).unwrap(); }
    fn commit(d: &Path, at: u64, msg: &str) { git(d, at, &["add", "-A"]); git(d, at, &["commit", "-q", "-m", msg]); }
    fn repo(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("catz-review-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        git(&d, OLD, &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false"), ("core.autocrlf", "false"), ("maintenance.auto", "false")] { git(&d, OLD, &["config", k, v]); }
        d
    }
    fn strs(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }

    fn bad_board(errors: &[&str]) -> Arc<crate::board::Board> { let mut b = crate::board::parse("# Board: t\n## [ ] 1. a\n"); b.errors = errors.iter().map(|e| e.to_string()).collect(); Arc::new(b) }
    /// Looks at the board "P" with these errors in its file, `at` seconds in: what is told, what the list shows.
    fn error_look(k: &mut BoardErrors, errors: &[&str], at: f64) -> (Vec<String>, Option<String>) {
        let b = bad_board(errors);
        let (tell, _) = k.look(&HashMap::from([("P", b.errors.as_slice())]), &HashSet::new(), at * 1e3);
        (tell.into_iter().map(|t| t.1).collect(), k.shown("P", &b.errors))
    }
    fn nothing() -> (Vec<String>, Option<String>) { (vec![], None) }
    fn shows(tell: &[&str], shown: &str) -> (Vec<String>, Option<String>) { (strs(tell), Some(shown.into())) }

    #[test]
    fn a_board_error_that_stays_is_told_once() {
        let mut k = BoardErrors::default();
        for at in [0.0, 30.0, 59.0] { assert_eq!(error_look(&mut k, &["A"], at), nothing(), "{at} s"); }
        assert_eq!(error_look(&mut k, &["A"], 60.0), shows(&["A"], "A"));
        for at in [62.0, 200.0, 9000.0] { assert_eq!(error_look(&mut k, &["A"], at), shows(&[], "A"), "{at} s"); }
        assert_eq!(error_look(&mut k, &[], 9001.0), nothing(), "right again: gone");
        assert!(k.0.is_empty() && k.to_json() == json!({}));
        // The same mistake made anew is a new one.
        assert_eq!(error_look(&mut k, &["A"], 9002.0), nothing());
        assert_eq!(error_look(&mut k, &["A"], 9062.0), shows(&["A"], "A"));
    }
    #[test]
    fn a_board_error_that_passes_within_the_minute_says_nothing() {
        let mut k = BoardErrors::default();
        // Written in several goes, right in between or another error each time: no single one stays.
        for (at, e) in [(0.0, vec!["A"]), (50.0, vec![]), (55.0, vec!["A"]), (100.0, vec!["B"]), (150.0, vec!["C"]), (200.0, vec![])] { assert_eq!(error_look(&mut k, &e, at), nothing(), "{at} s"); }
    }
    #[test]
    fn a_told_board_error_is_not_told_again_after_a_restart() {
        let mut k = BoardErrors::default();
        error_look(&mut k, &["A"], 0.0); error_look(&mut k, &["A"], 60.0); error_look(&mut k, &["A", "B"], 61.0);
        let saved = k.to_json();
        assert_eq!(saved, json!({ "P": ["A"] }), "only what was told");
        let mut late = BoardErrors::default(); late.merge_under(BoardErrors::from_json(&saved));
        for mut k in [BoardErrors::from_json(&saved), late] {
            assert_eq!(k.shown("P", &strs(&["A"])), Some("A".into()), "shown from the first look");
            // The file can't be read yet: that takes nothing back.
            assert_eq!(k.look(&HashMap::new(), &HashSet::from(["P".to_string()]), 0.0), (vec![], false));
            for at in [0.0, 100.0] { assert_eq!(error_look(&mut k, &["A"], at), shows(&[], "A")); }
            // Its switch is off, or the project is gone: forgotten.
            assert_eq!(k.look(&HashMap::new(), &HashSet::new(), 0.0), (vec![], true));
            assert!(k.0.is_empty());
        }
        for damaged in [json!(null), json!([1]), json!({ "P": 3 })] { assert_eq!(BoardErrors::from_json(&damaged).shown("P", &strs(&["A"])), None); }
    }
    #[test]
    fn a_second_other_board_error_is_told_too() {
        let mut k = BoardErrors::default();
        error_look(&mut k, &["A"], 0.0); error_look(&mut k, &["A"], 60.0);
        assert_eq!(error_look(&mut k, &["B", "A"], 70.0), shows(&[], "A"), "the new one has its own minute");
        assert_eq!(error_look(&mut k, &["B", "A"], 130.0), shows(&["B"], "B"));
        assert_eq!(error_look(&mut k, &["B"], 131.0), shows(&[], "B"));
        // Several at once: one notice.
        error_look(&mut k, &["C", "D", "E"], 200.0);
        assert_eq!(error_look(&mut k, &["C", "D", "E"], 260.0), shows(&["C (and 2 more)"], "C"));
    }
    /// The board of the report: a step that needs one that isn't there. Only a board that runs by itself is told.
    #[test]
    fn only_a_board_that_runs_by_itself_shows_its_error() {
        let (mut k, none) = (BoardErrors::default(), HashSet::new());
        let board = Arc::new(crate::board::parse("# Feature 7: X\n## [ ] 34. a\nNeeds: 0.48\n"));
        assert_eq!(board.errors.len(), 1, "{:?}", board.errors);
        let boards = HashMap::from([("P".to_string(), board.clone()), ("Q".to_string(), board.clone())]);
        let on = HashSet::from(["P".to_string()]);
        let (quiet, says) = ((HashMap::new(), vec![], false), ("P".to_string(), board.errors[0].clone()));
        let fine = HashMap::new();
        assert_eq!(k.tick(&boards, &fine, &on, &none, true, 0.0), quiet);
        assert_eq!(k.tick(&boards, &fine, &on, &none, false, 60e3), quiet, "a held look decides nothing");
        assert_eq!(k.tick(&boards, &fine, &on, &none, true, 61e3), (HashMap::from([says.clone()]), vec![says.clone()], true));
        assert_eq!(k.tick(&boards, &fine, &on, &none, false, 62e3), (HashMap::from([says]), vec![], false), "and shows what was told");
        let says = board_stopped_text("Shop", &board.errors[0]);
        assert!(says.starts_with("Shop: ") && says.contains("Step 7.34 needs") && says.contains("48"), "{says}");
        assert_eq!(k.tick(&boards, &fine, &none, &none, true, 63e3), (HashMap::new(), vec![], true), "switched off");
        // A board that couldn't be read since the start has no `Board`, only the reason: the one told before the restart isn't told again.
        let why = HashMap::from([("P".to_string(), "a link leads to X".to_string()), ("Q".to_string(), "locked".to_string())]);
        for saved in [json!(null), json!({ "P": ["a link leads to X"] })] {
            let (mut k, known) = (BoardErrors::from_json(&saved), saved.is_object());
            let unread = why.keys().cloned().collect();
            assert_eq!(k.tick(&fine_boards(), &why, &on, &unread, true, 0.0).0.len(), known as usize);
            let (shown, tell, _) = k.tick(&fine_boards(), &why, &on, &unread, true, 60e3);
            assert_eq!((shown.len(), shown["P"].as_str(), tell.len()), (1, "a link leads to X", !known as usize));
        }
    }
    fn fine_boards() -> HashMap<String, Arc<crate::board::Board>> { HashMap::new() }
    #[test]
    fn a_board_error_told_to_a_hidden_window_waits_for_it() {
        let (mut w, broken) = (vec![], HashSet::from(["P".to_string()]));
        let stop = |e: &str| vec![("P".to_string(), "Shop".to_string(), e.to_string())];
        assert!(says_now(&mut w, stop("A"), &broken, false).is_empty() && says_now(&mut w, stop("B"), &broken, false).is_empty());
        assert_eq!(says_now(&mut w, vec![], &broken, true), [board_stopped_text("Shop", "B")]);
        assert!(says_now(&mut w, vec![], &broken, true).is_empty(), "once");
        says_now(&mut w, stop("A"), &broken, false);
        assert!(says_now(&mut w, vec![], &HashSet::new(), true).is_empty(), "right again before anybody looked");
    }
    #[test]
    fn a_marked_board_stays_marked_while_its_error_changes() {
        let mut k = BoardErrors::default();
        error_look(&mut k, &["A"], 0.0); error_look(&mut k, &["A"], 60.0);
        assert_eq!(error_look(&mut k, &["A2"], 70.0), shows(&[], "A2"), "still nothing starts");
        assert_eq!(error_look(&mut k, &["A2"], 130.0), shows(&["A2"], "A2"));
        assert_eq!(error_look(&mut k, &[], 131.0), nothing());
        assert_eq!(error_look(&mut k, &["A2"], 132.0), nothing(), "right in between: a new minute");
    }

    /// The project's own config names programs, and so does that of a repo somebody unpacked in it.
    #[test]
    fn a_checks_look_at_git_starts_no_program() {
        use crate::git::{booby_trap, list_nested, lose_blob, nested_trap, took};
        let d = repo("trap");
        let p = d.to_str().unwrap();
        write(&d, "src/a.rs"); commit(&d, NEW, "a");
        let nested = nested_trap(&d, "got");
        list_nested(&d, "got");
        let own = booby_trap(&d);
        write(&d, "src/b.rs");
        took(&nested); took(&own);
        git(&d, NEW, &["status"]);
        assert!(took(&nested).contains("clean") && took(&own).contains("fsmonitor"), "plain git walks into the trap");
        assert_eq!(uncommitted_in(p), ["src/b.rs"]);
        write(&d, "loose.txt"); assert_eq!(git_state(d.join("src").to_str().unwrap()).unwrap().0.files, ["src/b.rs"], "only the project's own folder is read"); fs::remove_file(d.join("loose.txt")).unwrap();
        assert_eq!(GitFacts::read(p, START).unwrap().commits.len(), 3);
        assert_eq!((took(&nested), took(&own)), (String::new(), String::new()));
        // A partial clone that lacks something: git doesn't go and get it.
        lose_blob(&d, "src");
        assert!(GitFacts::read(p, START).is_none());
        assert_eq!((took(&nested), took(&own)), (String::new(), String::new()));
        let _ = fs::remove_dir_all(&d);
    }

    /// A check asks no git where a file leads to another PC, and the reviewer hears why.
    #[test]
    fn a_check_asks_no_git_where_a_file_leads_away() {
        let d = repo("far");
        let p = d.to_str().unwrap();
        write(&d, "src/a.rs"); commit(&d, NEW, "a");
        assert!(GitFacts::read(p, START).is_some() && git_off_fact(p).is_none());
        write(&d, "got/b.rs"); fs::write(d.join("got/.git"), "gitdir: //./C:/nowhere\n").unwrap();
        assert!(git_read(p, &["rev-parse", "HEAD"]).is_none() && GitFacts::read(p, START).is_none() && uncommitted_in(p).is_empty());
        assert!(git_off_fact(p).unwrap().contains("another PC"));
        let _ = fs::remove_dir_all(&d);
    }

    /// A commit's message can hold what looks like another commit.
    #[test]
    fn a_message_makes_no_commit_up() {
        let d = repo("made-up");
        write(&d, "src/a.rs"); commit(&d, NEW, "real\x1eabc1234\x1f9999999999\x1fmade up");
        let g = GitFacts::read(d.to_str().unwrap(), START).unwrap();
        assert!(g.commits.len() == 1 && g.commits[0].at == NEW as f64 * 1000.0 && g.commits[0].subject.starts_with("real") && g.commits[0].files == ["src/a.rs"], "{:?}", g.commits);
        assert!(!g.changed("src/a.rs", (NEW + 100) as f64 * 1000.0));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn git_facts_keep_only_files_that_changed_since_the_chat_started() {
        let d = repo("keep");
        fs::write(d.join(".gitignore"), "*.log\n").unwrap();
        for p in ["src/Own.rs", "src/Old.rs", "src/Clean.rs", "src/Gone.rs", "src/From.rs", "dead/a.rs", "dead/b.rs"] { write(&d, p); }
        commit(&d, OLD, "init");
        write(&d, "src/Old.rs"); commit(&d, OLD + 10, "before the chat");
        write(&d, "src/Committed.rs"); commit(&d, NEW, "since the chat");
        git(&d, NEW, &["mv", "src/From.rs", "src/To.rs"]);
        fs::remove_file(d.join("src/Gone.rs")).unwrap();
        fs::remove_dir_all(d.join("dead")).unwrap();
        for p in ["src/Clean.rs", "fresh/Größe.rs", "fresh/x.log"] { write(&d, p); }
        let g = GitFacts::read(d.to_str().unwrap(), START).unwrap();
        for p in ["src/committed.rs", "src/clean.rs", "src/gone.rs", "src/from.rs", "src/to.rs", "fresh/größe.rs", "dead", "dead/a.rs"] { assert!(g.changed(p, START), "{p} changed"); }
        for (p, why) in [("src/old.rs", "its commit is older than the chat"), ("src/own.rs", "never changed"), ("fresh/x.log", "ignored, in a new folder"), ("fresh/never.rs", "never existed"),
            ("src", "a folder"), ("fresh", "a new folder"), ("../other/x.rs", "outside"), ("c:/other/x.rs", "outside"), ("/tmp/x.rs", "outside")] { assert!(!g.changed(p, START), "{p}: {why}"); }
        // A shell wildcard stands for the files it names; one that can't be matched here is left as it was.
        for p in ["src/cl*.rs", "src/gon*.rs", "dead/*", "src/comm*.rs", "src/{own,clean}.rs"] { assert!(g.changed(p, START), "{p} changed"); }
        for p in ["src/ow*.rs", "src/ol*.rs", "*.rs", "fresh/*.log"] { assert!(!g.changed(p, START), "{p}"); }
        assert!(!g.changed("src/cl*.rs", now_ms() + 60e3), "written before the chat started");
        // Dirty, but last written before the chat started: somebody else's change (a deleted file has no time and still counts).
        let later = now_ms() + 60e3;
        assert!(!g.changed("src/clean.rs", later) && !g.changed("fresh/größe.rs", later) && g.changed("src/gone.rs", later));
        // Only out-of-scope paths are judged: what the step owns stays in the list, whatever git says.
        let ch = ChatChanges { touched: strs(&["src/own.rs", "src/old.rs", "src/clean.rs", "c:/other/x.rs"]), out_of_scope: strs(&["src/old.rs", "src/clean.rs", "c:/other/x.rs"]) };
        assert_eq!(g.real(&ch, START), ChatChanges { touched: strs(&["src/own.rs", "src/clean.rs"]), out_of_scope: strs(&["src/clean.rs"]) });
        assert_eq!(g.uncommitted(&strs(&["src/own.rs", "src/clean.rs", "src/gone.rs", "src/committed.rs", "fresh/x.log"])), 2);
        let _ = fs::remove_dir_all(&d);
    }

    /// A step whose work is committed, a check that another chat's unsaved file breaks, for real: git, a shell and a clean copy.
    #[test]
    fn a_check_broken_by_another_chats_unsaved_file_passes_on_a_clean_copy() {
        let d = repo("clean-run");
        let p = d.to_str().unwrap();
        fs::create_dir_all(d.join("src")).unwrap();
        for f in ["mine", "theirs"] { fs::write(d.join(format!("src/{f}.txt")), "good\n").unwrap(); }
        commit(&d, OLD, "init");
        let check = r#"findstr good src\mine.txt && findstr good src\theirs.txt"#;
        let go = |files: &[&str]| {
            let r = crate::gate::run(p, check, Duration::from_secs(120));
            assert!(!r.passed(), "{r:?}");
            let loose = LooseBy::from([(1, crate::gate::Loose::of(&uncommitted_in(p), &[], Some(&strs(files))))]);
            clean_run(p, check, &[], &r, &loose, Duration::from_secs(120), &AtomicBool::new(false), &|_| ())
        };
        fs::write(d.join("src/theirs.txt"), "half\n").unwrap();
        assert_eq!(uncommitted_in(p), ["src/theirs.txt"]);
        match go(&["src/mine.txt"]) { Clean::Passed(c) => assert!(c.passed() && c.tail.starts_with(CLEAN_MARK) && c.tail.contains("(src/theirs.txt)"), "{c:?}"), _ => panic!("passes without the other chat's file") }
        assert!(matches!(go(&["src/theirs.txt"]), Clean::No), "its own unsaved work: a clean copy can't speak for it");
        // The step's own commit is broken: it fails there too, and the chat hears on which commit.
        fs::write(d.join("src/mine.txt"), "bad\n").unwrap();
        git(&d, NEW, &["commit", "-q", "-m", "mine", "--", "src/mine.txt"]);
        let c = go(&["src/mine.txt"]);
        assert!(c.failed().is_some_and(|(s, r)| s.len() == 7 && r.code() == Some(1)));
        assert_eq!(fs::read_to_string(d.join("src/theirs.txt")).unwrap(), "half\n", "the other chat's file is untouched");
        let stop = clean_run(p, "ping -n 600 127.0.0.1 > nul", &[], &crate::gate::run(p, "exit 1", Duration::from_secs(60)), &LooseBy::from([(1, crate::gate::Loose::of(&strs(&["x"]), &[], Some(&[])))]), Duration::from_secs(120), &AtomicBool::new(true), &|_| ());
        assert!(matches!(stop, Clean::Stopped));
        let _ = fs::remove_dir_all(&d);
    }

    /// `Checks: shared`: step 1 committed its work, step 2 has a broken file it hasn't: the clean copy clears step 1, the failure stays step 2's.
    #[test]
    fn a_failed_shared_run_is_split_by_the_clean_copy() {
        use crate::{board::CheckPhase as P, gate::{Action, End, Loose, Verdict}};
        let d = repo("split");
        let p = d.to_str().unwrap();
        for f in ["one", "two", "three"] { fs::write(d.join(format!("{f}.txt")), "good\n").unwrap(); }
        commit(&d, OLD, "init");
        fs::write(d.join("two.txt"), "half\n").unwrap();
        let check = "findstr good one.txt && findstr good two.txt";
        let b = crate::board::parse(&format!("# Board: t\nChecks: shared\nCheck: {check}\n\n# Stage 1: a\n## [~] 1. one\nFiles: one.txt\n\n## [~] 2. two\nFiles: two.txt\n"));
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        let files = |id: u32| b.step(id).unwrap().files.clone();
        let loose_now = || -> LooseBy { let dirty = uncommitted_in(p); [1, 2].map(|id| (id, Loose::of(&dirty, &[], files(id).as_deref()))).into() };
        let mut m = crate::board::AutoMem::default();
        let ctx = |f: Option<&'static [String]>| crate::board::GateCtx { effort: None, model: None, files: f, command: check };
        for id in [1, 2] { m.gate_queue(id, &ctx(None), id as f64); }
        let run = m.next_run(&b, 600, 1e3).unwrap();
        let go = |loose: &LooseBy| { let r = crate::gate::run(p, check, Duration::from_secs(120)); assert!(!r.passed(), "{r:?}"); let c = clean_run(p, check, &[], &r, loose, Duration::from_secs(120), &AtomicBool::new(false), &|_| ()); (r, c) };
        let loose = loose_now();
        let (r, clean) = go(&loose);
        let (cleared, rest) = clean_split(&run.steps, &loose, &clean);
        assert_eq!((cleared.clone(), rest.iter().map(|s| s.0).collect::<Vec<_>>()), (vec![1], vec![2]));
        let parts = split_parts(&[2], &cleared, &[2], &HashMap::from([(2, Triage::Mine)]), &loose, &clean, |_, c| { assert!(c.passed()); Some(Some(Verdict::Done)) });
        assert_eq!(parts.iter().map(|x| (x.id, x.waits, x.result.as_ref().is_some_and(|r| r.passed()), x.triage.clone())).collect::<Vec<_>>(), [(2, false, false, Some(Triage::Mine)), (1, false, true, None)]);
        for x in parts {
            assert!(m.run_covers(run.seq, x.id));
            let act = m.gate_decide_v(x.id, End::Finished, Some(x.result.unwrap_or_else(|| r.clone())), x.verdict.as_ref(), x.triage.as_ref(), &ctx(None), 2e3);
            assert!(if x.id == 1 { act == Action::Done } else { matches!(act, Action::Fix { .. }) }, "{}: {act:?}", x.id);
        }
        assert_eq!((&m.gates[&1].phase, &m.gates[&2].phase), (&P::Passed, &P::Fixing));
        // A step that was started afresh meanwhile gets nothing of it.
        assert!(split_parts(&[], &cleared, &[], &HashMap::new(), &loose, &clean, |_, _| None).is_empty());
        // The commit is broken as well: nobody is cleared, and the note says so.
        fs::write(d.join("one.txt"), "bad\n").unwrap();
        git(&d, NEW, &["commit", "-q", "-m", "one", "--", "one.txt"]);
        let loose = loose_now();
        let (_, clean) = go(&loose);
        let (cleared, rest) = clean_split(&run.steps, &loose, &clean);
        assert!(cleared.is_empty() && rest.len() == 2);
        let parts = split_parts(&[1, 2], &cleared, &[1], &HashMap::new(), &loose, &clean, |_, _| panic!("nobody to review"));
        assert!(parts[0].note.as_ref().is_some_and(|n| n.contains("two.txt") && n.contains("on a clean copy of the last commit")) && parts[1].waits);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_clean_copy_without_an_ignored_program_says_nothing() {
        let d = repo("no-tool");
        let p = d.to_str().unwrap();
        fs::write(d.join(".gitignore"), "tool.cmd\n").unwrap();
        fs::write(d.join("check.cmd"), "@call .\\tool.cmd\r\n").unwrap();
        commit(&d, OLD, "init");
        fs::write(d.join("tool.cmd"), "@exit /b 1\r\n").unwrap();
        fs::write(d.join("theirs.txt"), "half\n").unwrap();
        let r = crate::gate::run(p, ".\\check.cmd", Duration::from_secs(120));
        assert_eq!(r.code(), Some(1), "{r:?}");
        let loose = LooseBy::from([(1, crate::gate::Loose::of(&uncommitted_in(p), &[], Some(&[])))]);
        assert!(loose[&1].clean_tells());
        assert!(matches!(clean_run(p, ".\\check.cmd", &[], &r, &loose, Duration::from_secs(120), &AtomicBool::new(false), &|_| ()), Clean::No));
        let _ = fs::remove_dir_all(&d);
    }

    /// The check needs a folder git ignores (an engine's source, say). Named on the board it is in the copy while the check runs; not named, the run
    /// there says nothing about the commit, and isn't told as a failure of it.
    #[test]
    fn a_check_that_needs_an_ignored_folder_runs_on_the_clean_copy() {
        let d = repo("ignored-dep");
        let p = d.to_str().unwrap();
        for f in ["game", "local/engine", "docs"] { fs::create_dir_all(d.join(f)).unwrap(); }
        fs::write(d.join(".gitignore"), "/local\ntarget/\n").unwrap();
        fs::write(d.join("game/Cargo.toml"), "[package]\nname = \"game\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\npath = \"lib.rs\"\n[dependencies]\nengine = { path = \"../local/engine\" }\n[workspace]\n").unwrap();
        fs::write(d.join("game/lib.rs"), "pub fn two() -> i32 { engine::one() + 1 }\n").unwrap();
        fs::write(d.join("game/Cargo.lock"), "version = 4\n\n[[package]]\nname = \"engine\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"game\"\nversion = \"0.1.0\"\ndependencies = [\n \"engine\",\n]\n").unwrap();
        fs::write(d.join("local/engine/Cargo.toml"), "[package]\nname = \"engine\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\npath = \"lib.rs\"\n").unwrap();
        fs::write(d.join("local/engine/lib.rs"), "pub fn one() -> i32 { 1 }\n").unwrap();
        commit(&d, OLD, "init");
        // (`metadata` reads every manifest, as each cargo command does first, and builds nothing.)
        let check = "cargo metadata --offline --locked --format-version 1 --manifest-path game/Cargo.toml > nul";
        let ok = crate::gate::run(p, check, Duration::from_secs(300)); assert!(ok.passed(), "{ok:?}");
        let go = |check: &str, links: &[&str]| {
            let r = crate::gate::CheckResult { outcome: crate::gate::Outcome::Exited(1), tail: "theirs".into(), files: vec![] };
            let loose = LooseBy::from([(1, crate::gate::Loose::of(&uncommitted_in(p), &[], Some(&strs(&["game"]))))]);
            assert!(loose[&1].clean_tells());
            let c = clean_run(p, check, &strs(links), &r, &loose, Duration::from_secs(300), &AtomicBool::new(false), &|_| ());
            let n = c.note(&loose[&1]).unwrap();
            assert!(!d.join(".worktrees/check-clean/local/engine").exists() && !d.join(".worktrees/check-clean.links").exists(), "no link is left behind");
            assert!(fs::read_to_string(d.join("local/engine/lib.rs")).unwrap().contains("one()"));
            (c, n)
        };
        fs::write(d.join("docs/theirs.txt"), "half\n").unwrap();
        let (c, n) = go(check, &[]);
        assert!(matches!(&c, Clean::Lacks { what: w, .. } if w.eq_ignore_ascii_case("local/engine/Cargo.toml")) && c.failed().is_none(), "{n}");
        assert!(n.contains("the copy lacks `local/engine/") && n.contains("Clean-links:") && !n.contains("failed on a clean copy"), "{n}");
        assert!(n.contains("failed to load manifest"), "how it ended: {n}");
        assert!(matches!(go(check, &["local/engine"]).0, Clean::Passed(_)));
        // Named, but it can't be linked: the note says why, not to name it.
        fs::write(d.join(".gitignore"), "local/engine/*\n!local/engine/lib.rs\ntarget/\n").unwrap();
        let (_, n) = go(check, &["local/engine"]); assert!(n.contains("names `local/engine`, but it wasn't linked: git doesn't ignore it"), "{n}");
        fs::write(d.join(".gitignore"), "/local\ntarget/\n").unwrap();
        // A failure that names an ignored file and doesn't miss it.
        fs::write(d.join("local/made.txt"), "x").unwrap();
        assert!(matches!(go("echo wrote local/made.txt& echo.& echo.& echo.& echo test two failed& exit 1", &[]).0, Clean::Failed(..)));
        // With the folder there a failure is the commit's, and so is a file that isn't there because nobody committed it.
        let (c, n) = go("type local\\engine\\lib.rs & exit 1", &["local/engine"]);
        assert!(matches!(c, Clean::Failed(..)) && n.contains("as they are in the project folder now, with work that isn't committed: local/engine]"), "{n}");
        let (c, n) = go("echo %CD%\\docs\\theirs.txt is missing& exit 1", &["local/engine"]);
        assert!(matches!(c, Clean::Failed(..)) && n.contains("failed on a clean copy"), "{n}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_chat_claims_what_its_shell_commands_name() {
        let t = strs(&["Src\\*.rs", "docs"]);
        assert!(claims(&t, "src/b.rs") && claims(&t, "docs/x.md") && !claims(&t, "other/b.py"));
        let t = strs(&["README.md", "*.txt", "out/"]);
        assert!(claims(&t, "readme.md") && claims(&t, "a.txt") && claims(&t, "out/x") && !claims(&t, "docs/readme.md") && !claims(&t, "docs/a.txt") && !claims(&t, "docs/out/x"));
    }

    #[test]
    fn verdict_lines_are_kept_for_a_while() {
        let f = std::env::temp_dir().join(format!("catz-verdicts-{}.log", std::process::id()));
        let _ = fs::remove_file(&f);
        let put = |at: f64, a: &str| crate::util::log_line(&f, &json!({ "at": at, "answer": a }), 100.0).unwrap();
        put(1000.0, &verdict_word(&crate::gate::Verdict::Doubt("two\nlines".into())));
        put(1050.0, &triage_word(None));
        let read = || fs::read_to_string(&f).unwrap().lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["answer"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(read(), ["review: two\nlines", "no answer"]);
        // A line cut short by a crash doesn't swallow the next one; the first is over its time.
        { use std::io::Write; fs::OpenOptions::new().append(true).open(&f).unwrap().write_all(b"{\"at\":10").unwrap(); }
        put(1120.0, "mine");
        let t = fs::read_to_string(&f).unwrap();
        assert!(t.lines().count() == 3 && t.contains("no answer") && !t.contains("review") && t.contains("\"mine\"") && t.ends_with("}\n"), "{t}");
        let _ = fs::remove_file(&f);
    }

    #[test]
    fn git_facts_in_a_subfolder_a_new_repo_and_no_repo() {
        let d = repo("sub");
        // No commit yet: everything is new, and git has no log to show.
        write(&d, "App/a.rs");
        let g = GitFacts::read(d.to_str().unwrap(), START).unwrap();
        assert!(g.commits.is_empty() && g.changed("app/a.rs", START));
        commit(&d, OLD, "init");
        // The project is a folder of the repo: paths are named from there, and commits elsewhere in the repo are not its.
        write(&d, "App/a.rs"); commit(&d, NEW, "app");
        write(&d, "Other/b.rs"); commit(&d, NEW + 5, "other");
        write(&d, "App/c.rs");
        let g = GitFacts::read(d.join("App").to_str().unwrap(), START).unwrap();
        assert_eq!(g.commits.iter().map(|c| (c.subject.as_str(), c.at, c.files.clone())).collect::<Vec<_>>(), [("app", NEW as f64 * 1000.0, strs(&["a.rs"]))]);
        assert!(g.changed("a.rs", START) && g.changed("c.rs", START) && !g.changed("b.rs", START));
        // A commit in the very second the chat started counts; one a second earlier doesn't.
        assert_eq!(GitFacts::read(d.to_str().unwrap(), NEW as f64 * 1000.0 + 900.0).unwrap().commits.len(), 2);
        assert_eq!(GitFacts::read(d.to_str().unwrap(), NEW as f64 * 1000.0 + 1000.0).unwrap().commits.len(), 1);
        assert!(GitFacts::read(d.to_str().unwrap(), 0.0).is_none(), "start unknown: nothing to go by");
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        assert!(GitFacts::read(d.to_str().unwrap(), START).is_none(), "no repo");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn commits_fact_names_the_steps_own_first_and_is_capped() {
        let c = |i: usize, files: &[&str]| Commit { id: format!("c{i:02}"), at: 0.0, subject: format!("feat: number {i}"), files: strs(files) };
        assert_eq!(commits_fact(&[], None), None);
        let mut v: Vec<Commit> = (0..20).map(|i| c(i, &["docs/x.md"])).collect();
        v.push(c(20, &["a.rs", "b.rs", "c.rs", "d.rs", "e.rs", "f.rs", "g.rs", "src/own.rs"]));
        let f = commits_fact(&v, Some(&strs(&["src/own.rs"]))).unwrap();
        let at = |s: &str| f.find(s).unwrap_or_else(|| panic!("{s} not in {f}"));
        assert!(f.contains("other chats' commits may be among them") && at("c20 \"feat: number 20\"") < at("c00") && at("src/own.rs") < at("a.rs"), "{f}");
        assert!(!f.contains("g.rs") && f.contains("and 2 more") && !f.contains("c19") && f.contains("and 11 more commits"), "{f}");
        assert!(f.contains("(21;") && !f.contains('\n'), "{f}");
    }

    #[test]
    fn studio_files_are_said_to_be_out_of_gits_sight() {
        let d = std::env::temp_dir().join(format!("catz-studio-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let f = studio_fact(&strs(&["studio/serverscriptservice/waves.luau", "docs/x.md"]), &d).unwrap();
        assert!(f.contains("studio/serverscriptservice/waves.luau") && f.contains("Roblox Studio") && !f.contains("docs/x.md"), "{f}");
        assert_eq!(studio_fact(&strs(&["src/studio/x.rs", "studios/x.rs"]), &d), None);
        fs::create_dir_all(d.join("studio")).unwrap();
        assert_eq!(studio_fact(&strs(&["studio/x.luau"]), &d), None, "a real folder: git and the disk show it");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_chat_starts_at_its_first_transcript_line_not_at_its_last_restart() {
        let f = std::env::temp_dir().join(format!("catz-first-stamp-{}.jsonl", std::process::id()));
        fs::write(&f, "{\"type\":\"session-owner\"}\n{\"type\":\"file-history-snapshot\",\"snapshot\":{\"timestamp\":\"2020-01-01T00:00:00Z\"}}\n{\"type\":\"user\",\"timestamp\":\"2026-12-16T10:00:00.500Z\"}\n{\"type\":\"user\",\"timestamp\":\"2026-12-16T11:00:00Z\"}\n").unwrap();
        let first = first_stamp(&f);
        let _ = fs::remove_file(&f);
        assert_eq!(first, crate::util::parse_iso("2026-12-16T10:00:00.500Z"));
        assert_eq!(first_stamp(&f), None);
        let t = first.unwrap();
        assert_eq!((chat_start(t + 5e6, first), chat_start(t - 5.0, first), chat_start(0.0, first), chat_start(t, None), chat_start(0.0, None)), (Some(t), Some(t - 5.0), Some(t), Some(t), None));
    }

    #[test]
    fn failed_shared_run_parts() {
        let view = |v: Vec<RunPart>| -> Vec<(u32, Option<Triage>, bool)> { v.into_iter().map(|p| (p.id, p.triage, p.waits)).collect() };
        // The failure went to step 2: it is decided (on its triage, when there is one), the others wait for it.
        assert_eq!(view(run_parts(&[1, 2, 3], &[2], &HashMap::new())), [(1, None, true), (2, None, false), (3, None, true)]);
        assert_eq!(view(run_parts(&[1, 2], &[2], &HashMap::from([(2, Triage::Mine)]))), [(1, None, true), (2, Some(Triage::Mine), false)]);
        // Nothing in the code (a locked file): nobody waits on anybody, every step gets the flaky word, so each is run once more and none gets a fix prompt.
        let fl = Triage::Flaky("a locked exe".into());
        assert_eq!(view(run_parts(&[1, 2, 3], &[3], &HashMap::from([(3, fl.clone())]))), [(1, Some(fl.clone()), false), (2, Some(fl.clone()), false), (3, Some(fl.clone()), false)]);
        // Flaky for one, its own code for another: each on its own word (the code error gets its fix), the rest wait.
        assert_eq!(view(run_parts(&[1, 2, 3], &[2, 3], &HashMap::from([(2, Triage::Mine), (3, fl.clone())]))), [(1, None, true), (2, Some(Triage::Mine), false), (3, Some(fl.clone()), false)]);
        // A run stopped at its limit: the same word for every step.
        let t = Triage::Flaky("timed out after 25 minutes".into());
        assert!(view(run_parts(&[4, 5], &[4, 5], &HashMap::from([(4, t.clone()), (5, t.clone())]))).iter().all(|p| p.1 == Some(t.clone()) && !p.2));
    }

    /// A transcript: each call (tool, input) with the second it was made and the one its result came in (0 = none yet); `!` before the tool = it failed, `?` = it was refused, `&` = it runs on in the background.
    #[cfg(windows)]
    fn calls_log(cwd: &str, calls: &[(&str, Value, u32, u32)]) -> String {
        let at = |s: u32| format!("2026-01-05T10:00:{s:02}.000Z");
        let mut out = String::new();
        for (i, (tool, input, from, to)) in calls.iter().enumerate() {
            let id = format!("t{i}");
            out += &format!("{}\n", json!({ "type": "assistant", "cwd": cwd, "timestamp": at(*from), "message": { "role": "assistant", "content": [{ "type": "tool_use", "id": id, "name": tool.trim_start_matches(['!', '?', '&']), "input": input }] } }));
            if *to > 0 { out += &format!("{}\n", json!({ "type": "user", "cwd": cwd, "timestamp": at(*to), "toolUseResult": { "stdout": "", "backgroundTaskId": tool.starts_with('&').then_some("b1") }, "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "content": match tool.as_bytes()[0] { b'!' => "Exit code 1", b'?' => "Permission for this command was denied", _ => "" }, "is_error": tool.starts_with(['!', '?']) }] } })); }
        }
        out
    }

    #[test]
    fn a_refused_command_never_ran() {
        let r = |t: &str| never_ran(&json!({ "content": t })) && never_ran(&json!({ "content": [{ "type": "text", "text": t }] }));
        for t in ["Permission for this command was denied by a rule", "The user doesn't want to proceed with this tool use. The tool use was rejected", "<tool_use_error>Not run: $f follows a pair of backslashes", "<tool_use_error>Blocked: sleep 60 followed by: ls", "Remove-Item on system path 'D:\\x' is blocked. This path is protected", "EUNKNOWN: unknown error, uv_spawn", "Working directory \"D:\\x\" no longer exists, so"] { assert!(r(t), "{t}"); }
        for t in ["Exit code 1\nBlocked: is blocked", "[Tool call interrupted: the session ended before this call's result was recorded", "Command timed out after 2m", "", "something new"] { assert!(!r(t), "{t}"); }
    }

    #[cfg(windows)]
    #[test]
    fn only_a_change_or_a_commit_after_the_checks_begin_is_new_work() {
        let d = std::env::temp_dir().join(format!("catz-new-work-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("src")).unwrap();
        let git = |args: &[&str], at: &str| assert!(std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(args).env("GIT_COMMITTER_DATE", at).current_dir(&d).output().unwrap().status.success(), "{args:?}");
        git(&["init", "-q"], "");
        for (f, at) in [("a.rs", "05"), ("gone.rs", "06"), ("b.rs", "35")] {
            fs::write(d.join("src").join(f), f).unwrap();
            git(&["add", "."], "");
            git(&["commit", "-q", "-m", &format!("feat: {f}")], &format!("2026-01-05T10:00:{at}Z"));
        }
        let dir = d.to_string_lossy().into_owned();
        // The check began at second 20; `gone.rs` was deleted, `a.rs` last written before that.
        let since = crate::util::parse_iso("2026-01-05T10:00:20.000Z").unwrap();
        fs::remove_file(d.join("src/gone.rs")).unwrap();
        fs::File::options().write(true).open(d.join("src/a.rs")).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_millis(since as u64 - 15_000)).unwrap();
        let new = |calls: &[(&str, Value, u32, u32)]| {
            let mut repos = crate::changes::Repos::default();
            repos.projects([dir.clone()]);
            new_work(&calls_log(&dir, calls), since, &dir, "c", &mut repos)
        };
        let file = |f: &str| json!({ "file_path": format!("{dir}\\{f}"), "old_string": "a", "new_string": "b" });
        let sh = |c: &str| json!({ "command": c });
        assert!(!new(&[("Edit", file("src\\a.rs"), 4, 5), ("Bash", sh("git commit -q -m 'feat: a.rs'"), 4, 6)]), "all of it before the check");
        assert!(!new(&[("Read", file("src\\a.rs"), 30, 31), ("Bash", sh("git log -3; cat src/a.rs"), 32, 33)]), "a question");
        assert!(!new(&[("!Edit", file("src\\a.rs"), 30, 31), ("Edit", file("src\\a.rs"), 32, 0)]), "refused, or not done yet");
        assert!(!new(&[("Write", json!({ "file_path": "D:\\Made up\\note.md" }), 30, 31)]), "elsewhere");
        assert!(new(&[("Edit", file("src\\a.rs"), 30, 31)]));
        assert!(new(&[("Bash", sh("rm src/old.rs"), 30, 31)]));
        assert!(new(&[("!Bash", sh("rm src/gone.rs && cargo test"), 30, 31)]), "it failed after the change");
        assert!(!new(&[("?Bash", sh("rm src/a.rs && python fix.py"), 30, 31)]), "refused");
        // What git can't show: a file it never had, one taken out of its list, a pattern, a folder, a copy with its old time.
        for c in ["rm src/new.rs && cargo test", "git rm src/a.rs && cargo test", "rm src/{a,b}.rs && cargo test", "cp -r gen src/gen && cargo test", "cp -p old.rs src/a.rs && cargo test"] { assert!(new(&[("!Bash", sh(c), 30, 31)]), "{c}"); }
        assert!(!new(&[("Edit", file("BOARD.md"), 30, 31)]), "the board");
        assert!(new(&[("Edit", file("src\\b.rs"), 4, 5), ("Bash", sh("git add -A && git commit -q -m 'feat: b.rs'"), 34, 36)]), "a commit of an older edit");
        assert!(!new(&[("Bash", sh("git log -1 --format=%s"), 34, 36)]), "another chat's commit meanwhile");
        // New files git doesn't have yet, written at second 30.
        let put = |f: &str| { fs::write(d.join(f), "x").unwrap(); fs::File::options().write(true).open(d.join(f)).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_millis(since as u64 + 10_000)).unwrap(); };
        put("out.txt");
        assert!(new(&[("Bash", sh("sort list > out.txt"), 29, 31)]) && new(&[("Bash", sh("python make.py"), 29, 31)]) && new(&[("!Bash", sh("python make.py"), 29, 31)]));
        assert!(!new(&[("Bash", sh("sort list > out.txt"), 32, 33)]) && !new(&[("Bash", sh("sort list > out.txt"), 4, 5), ("Bash", sh("cargo test"), 29, 31)]), "not while it ran, or not by it");
        {
            let mut repos = crate::changes::Repos::default();
            repos.projects([dir.clone()]);
            let (file, at) = (format!("{dir}\\out.txt"), since + 10_000.0);
            repos.edits([("other", file.as_str(), at - 500.0, at + 500.0)]);
            assert!(!new_work(&calls_log(&dir, &[("Bash", sh("python make.py"), 29, 31)]), since, &dir, "c", &mut repos), "another chat's Write made it");
        }
        // A command that went to the background before the check began (`over` = when the word came that it is over).
        let bg = |cmd: &str, over: u32, status: &str| {
            let mut repos = crate::changes::Repos::default();
            repos.projects([dir.clone()]);
            let word = json!({ "type": "queue-operation", "operation": "enqueue", "timestamp": format!("2026-01-05T10:00:{over:02}.000Z"), "content": format!("<task-notification>\n<tool-use-id>t0</tool-use-id>\n<status>{status}</status>\n</task-notification>") });
            new_work(&format!("{}{word}\n", calls_log(&dir, &[("&Bash", sh(cmd), 4, 5)])), since, &dir, "c", &mut repos)
        };
        assert!(bg("python make.py", 31, "completed") && bg("sleep 9; rm src/old.rs", 31, "failed") && bg("sleep 9; git commit -qam 'feat: b.rs'", 36, "completed"));
        assert!(!bg("python make.py", 19, "completed") && !bg("cargo test", 31, "completed") && !bg("python make.py", 31, "killed"), "over before the check, wrote nothing, or stopped");
        assert!(!bg("python make.py", 25, "completed"), "over before the file was written");
        fs::remove_file(d.join("out.txt")).unwrap();
        assert!(!new(&[("Bash", sh("python make.py"), 29, 31)]), "it wrote nothing");
        crate::trust::tests::only(&[]);
        assert!(new(&[("!Bash", sh("python make.py"), 29, 31)]) && new(&[("Bash", sh("sort list > o.txt"), 29, 31)]), "no git: what may write counts");
        for c in ["cargo test", "cargo test 2>&1 | tail -20", "cargo test > /dev/null 2>&1", "cargo test > nul"] { assert!(!new(&[("Bash", sh(c), 29, 31)]), "{c}"); }
        assert!(new(&[("Bash", sh("git add -A && git commit -q -m 'feat: b.rs'"), 34, 36)]), "git is off here, so nothing says what the commit holds");
        assert!(!new(&[("Bash", sh("git log -1 --format=%s"), 34, 36)]));
        assert!(git_off_fact(&dir).is_some());
        crate::trust::tests::only(&[&d]); assert_eq!(git_off_fact(&dir), None);
        crate::trust::tests::only(&[]); fs::rename(d.join(".git"), d.join("was-git")).unwrap(); assert_eq!(git_off_fact(&dir), None, "no repo: nothing to say");
        let _ = fs::remove_dir_all(&d);
    }

    /// Checks as they really run (`board_gate_run`: threads, clean copy, "Stop check"), in a process of its own whose home is a temporary
    /// folder: nothing of the user's is read or written, and there is no key and no claude to call.
    #[cfg(windows)]
    #[test]
    fn checks_run_the_whole_way() {
        use std::os::windows::process::CommandExt;
        let home = std::env::temp_dir().join(format!("catz-gate-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "backend::board_ops::tests::checks_in_a_home_of_their_own", "--ignored", "--nocapture"])
            .env("CATZ_GATE_HOME", &home).env("USERPROFILE", &home).env("CLAUDE_BIN", home.join("no-claude.exe")).creation_flags(crate::util::CREATE_NO_WINDOW).output().unwrap();
        let _ = fs::remove_dir_all(&home);
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && text.contains("1 passed") && text.contains("whole way: ok"), "{text}");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "started by checks_run_the_whole_way, with a home of its own"]
    fn checks_in_a_home_of_their_own() {
        use crate::board::{CheckPhase as P, GateCtx};
        let Some(home) = std::env::var_os("CATZ_GATE_HOME").map(PathBuf::from) else { return };
        assert_eq!(crate::util::home(), home);
        // `bad.txt` is step 2's, not committed, and breaks the check of the others. Without it the check needs a folder git ignores.
        let check = "Check: if exist bad.txt (echo bad.txt:1: broke& exit 1) else type dep\\d.txt\nClean-links: dep";
        let project = |name: &str, board: &str| {
            let d = home.join(name);
            fs::create_dir_all(&d).unwrap();
            let git = |args: &[&str]| assert!(std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(args).current_dir(&d).output().unwrap().status.success(), "{args:?}");
            fs::write(d.join("a.txt"), "a").unwrap();
            git(&["init", "-q"]); git(&["add", "a.txt"]); git(&["commit", "-q", "-m", "a"]);
            fs::write(d.join("bad.txt"), "b").unwrap();
            fs::create_dir(d.join("dep")).unwrap(); fs::write(d.join("dep/d.txt"), "fine").unwrap(); fs::write(d.join(".git/info/exclude"), "/dep/\n").unwrap();
            fs::write(d.join("BOARD.md"), board).unwrap();
            d.to_string_lossy().into_owned()
        };
        let one = project("one", &format!("# Board: t\n{check}\n\n# Stage 1: a\n## [~] 1. a\nFiles: a.txt\n\n## [~] 2. b\nFiles: bad.txt\n\n## [~] 3. c\nCheck: ping -n 600 127.0.0.1 > nul\nFiles: c.txt\n\n## [~] 4. d\nCheck: echo no& exit 1\nFiles: d.txt\n\n## [ ] 5. e\nFiles: e.txt\n\n## [ ] 6. f\nFiles: e.txt\n\n## [ ] 7. g\nFiles: d.txt\n\n## [~] 8. h\nCheck: echo fine\nFiles: h.txt\n"));
        let two = project("two", &format!("# Board: t\nChecks: shared\n{check}\n\n# Stage 1: a\n## [~] 1. a\nFiles: a.txt\n\n## [~] 2. b\nFiles: bad.txt\n\n## [x] 3. c\nFiles: c.txt\n"));
        // Its check hangs, and what it left behind (`start /b` in a shell of its own, gone at once) keeps the output open after it is stopped.
        let hung = project("hung", "# Board: t\nChecks: shared\nCheck: cmd /c start /b ping -n 600 127.0.0.1& ping -n 600 127.0.0.1 > nul\n\n# Stage 1: a\n## [~] 1. a\nFiles: a.txt\n");
        fs::write(projects_file(), projects_to_json(&[Project { name: "one".into(), path: one.clone() }, Project { name: "two".into(), path: two.clone() }, Project { name: "hung".into(), path: hung.clone() }]).to_string()).unwrap();
        let b = Backend::new(Arc::new(|| {}));
        let until = |what: &str, f: &dyn Fn() -> bool| { let t = Instant::now(); while !f() { assert!(t.elapsed() < super::super::TEST_WAIT, "{what}: {:?}", b.board_mem.lock().unwrap().iter().map(|(p, m)| (p.clone(), m.gates.clone())).collect::<Vec<_>>()); std::thread::sleep(Duration::from_millis(50)); } };
        // (Until the board is shown: a look that began before the project was listed forgets a check asked for meanwhile.)
        let list = |all: &[Project]| { save_projects(all).unwrap(); until("the new projects are listed", &|| { b.poke(); let s = b.snapshot.read().unwrap(); all.iter().rev().take(2).all(|p| s.boards.contains_key(&p.path)) }); };
        let gate = |p: &str, id: u32| b.board_mem.lock().unwrap().get(p).and_then(|m| m.gates.get(&id).cloned());
        let paused = |p: &str, id: u32, why: &str| gate(p, id).is_some_and(|g| matches!(&g.phase, P::Paused(w) if w.contains(why)));
        let note = |p: &str, id: u32| b.board_mem.lock().unwrap()[p].note(id).unwrap_or_default().to_string();
        let ticked = |p: &str, id: u32| fs::read_to_string(crate::board::path_for(p)).unwrap().contains(&format!("## [x] {id}."));
        until("the boards are read", &|| { let s = b.snapshot.read().unwrap(); [&one, &two, &hung].iter().all(|p| s.boards.contains_key(*p)) });

        // Without `Checks: shared`: the long one shows and can be stopped; the others, begun after it, go on.
        let shown = || b.snapshot.read().unwrap().board_auto.solos.get(&one).map(|v| v.iter().flat_map(|r| r.steps.clone()).collect::<Vec<_>>());
        b.board_check_rerun(&one, 3);
        until("the long check shows", &|| shown() == Some(vec![3]));
        for id in [1, 4] { b.board_check_rerun(&one, id); }
        assert!(!b.board_check_stop(&one, &[2]), "nothing runs for it, so nothing stops");
        assert!(b.board_check_stop(&one, &[3]));
        until("it stops", &|| paused(&one, 3, crate::board::STOPPED));
        assert!(!b.board_check_stop(&one, &[3]), "over already");
        // Failed among step 2's uncommitted files and passed without them: done.
        until("the pass on the clean copy ticks the step off", &|| ticked(&one, 1));
        let g = gate(&one, 1).unwrap();
        assert!(g.phase == P::Passed && g.result.is_some_and(|r| r.passed() && r.tail.starts_with(CLEAN_MARK) && r.tail.contains("bad.txt")));
        // Failed there as well: the fix prompt would say so (it has no chat to go to here).
        until("a failure goes to the step's chat", &|| paused(&one, 4, "nobody to send the fix to"));
        assert!(note(&one, 4).contains("not known to be yours: bad.txt") && note(&one, 4).contains("on a clean copy of the last commit"), "{}", note(&one, 4));
        assert!(!ticked(&one, 3) && !ticked(&one, 4) && b.board_mem.lock().unwrap()[&one].solo_running().is_empty());

        // `Checks: shared`: one run for all. Step 1 is through on the clean copy and so is step 3, which its chat had ticked off (a look at that one's
        // gate while the boards' lock was held once froze every board); the failure stays with step 2, whose file it is.
        { let mut mem = b.board_mem.lock().unwrap(); let m = mem.entry(two.clone()).or_default(); for id in [1, 2, 3] { m.gate_queue(id, &GateCtx { effort: None, model: None, files: None, command: "x" }, now_ms()); } }
        b.poke();
        until("the shared run is split", &|| ticked(&two, 1) && paused(&two, 2, "nobody to send the fix to"));
        assert!([1, 3].iter().all(|id| gate(&two, *id).unwrap().result.unwrap().tail.starts_with(CLEAN_MARK)) && !gate(&two, 2).unwrap().result.unwrap().passed() && !ticked(&two, 2));
        until("the slot is free", &|| b.board_mem.lock().unwrap()[&two].run.is_none());

        // A check that never ends: its limit ends it, and another project's board goes on meanwhile. (Begun here: a board's own limit is a minute at least.)
        let bd = crate::board::parse(&fs::read_to_string(crate::board::path_for(&hung)).unwrap());
        // (Too late to tell on a full PC: once more, with twice the time.)
        let mut limit = 15;
        let t = loop {
            let t = Instant::now();
            let run = { let mut mem = b.board_mem.lock().unwrap(); let m = mem.entry(hung.clone()).or_default(); m.gate_queue(1, &GateCtx { effort: None, model: None, files: None, command: "x" }, now_ms()); m.next_run(&bd, limit, now_ms()).unwrap() };
            b.board_gate_run(GateWork::Run { project: hung.clone(), run });
            b.board_check_rerun(&one, 8);
            until("the other board goes on", &|| ticked(&one, 8));
            let hangs = gate(&hung, 1).unwrap().phase == P::Running;
            if t.elapsed() < Duration::from_secs(limit as u64) { assert!(hangs, "while the check still hangs"); break t; }
            assert!(limit < 240, "the other board waits for the check that hangs");
            // (Asked for until it stops: a stop that comes just as the limit ends the run does nothing.)
            until("it makes room", &|| { b.board_check_stop(&hung, &[1]); paused(&hung, 1, crate::board::STOPPED) && b.board_mem.lock().unwrap()[&hung].run.is_none() });
            b.board_mem.lock().unwrap().get_mut(&hung).unwrap().gate_reset(1);
            crate::board::set_status(&one, 8, crate::board::Status::Working).unwrap();
            limit *= 2;
        };
        until("the limit ends it", &|| gate(&hung, 1).is_some_and(|g| g.result.is_some_and(|r| r.outcome == crate::gate::Outcome::TimedOut)));
        assert!(t.elapsed() >= Duration::from_secs(limit as u64));
        // (Once more, as after any time limit; that run is stopped here.)
        until("it is tried again", &|| b.board_check_stop(&hung, &[1]));
        until("and stops", &|| paused(&hung, 1, crate::board::STOPPED));

        // A step's own check whose thread hangs: given up, its step waits for the user.
        { let mut mem = b.board_mem.lock().unwrap(); let m = mem.get_mut(&one).unwrap(); m.gate_begin(3, &GateCtx { effort: None, model: None, files: None, command: "x" }, now_ms()); m.solo_begin(3, 600, now_ms()); m.solo_lose(3); }
        b.poke();
        until("the lost check is given up", &|| paused(&one, 3, crate::board::LOST));

        // Little memory left: a retry, several starts and the checks wait, a review doesn't. Then the checks run.
        use crate::board::LowMem;
        *b.mem_ask.lock().unwrap() = |_| Some(LowMem { free: 1 << 30, limit: 64 << 30 });
        b.poke();
        until("the boards see it", &|| b.snapshot.read().unwrap().board_auto.low_mem.is_some());
        b.board_gate_apply(&one, 4, crate::gate::Action::Retry { effort: "high".into(), model: None });
        { let mem = b.board_mem.lock().unwrap(); assert!(mem[&one].retry_waits(4) && matches!(&mem[&one].gates[&4].phase, P::Paused(w) if w.contains("nobody"))); }
        b.board_start_many(&one, vec![5, 6, 7], None, None); // (6 shares its file with 5, 7 with a started step)
        assert!(!b.board_hold(&one, &[5], &None, &None, false), "one started by hand goes");
        for id in [2, 4] { b.board_check_rerun(&one, id); }
        b.board_check_rerun(&two, 2);
        b.board_check_rerun(&one, 5);
        let queued = || gate(&one, 5).is_none() && [(&one, 2), (&one, 4), (&two, 2)].iter().all(|(p, id)| gate(p, *id).is_some_and(|g| g.phase == P::Queued));
        until("they wait", &|| queued() && b.snapshot.read().unwrap().board_auto.held.get(&one).is_some_and(|h| h == &[5]));
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(6) { b.poke(); std::thread::sleep(Duration::from_millis(200)); }
        assert!(queued() && b.board_mem.lock().unwrap()[&one].held.iter().map(|h| h.id).eq([5]) && b.snapshot.read().unwrap().board_auto.held.get(&one).is_some_and(|h| h == &[5]));
        b.board_unhold(&one);
        // The second run of a check on a step that is "to do" isn't put in a queue it would be dropped from.
        b.board_mem.lock().unwrap().get_mut(&one).unwrap().gate_begin(5, &GateCtx { effort: None, model: None, files: None, command: "echo fine" }, now_ms());
        b.board_gate_apply(&one, 5, crate::gate::Action::Recheck);
        until("it runs", &|| ticked(&one, 5));
        *b.mem_ask.lock().unwrap() = |_| None;
        b.poke();
        until("they run when there is memory again", &|| [(&one, 2), (&one, 4), (&two, 2)].iter().all(|(p, id)| paused(p, *id, "nobody to send the fix to")));
        assert!(b.snapshot.read().unwrap().board_auto.low_mem.is_none() && !b.board_mem.lock().unwrap()[&one].solo_waits(1));

        // A project listed since then, which nobody trusts yet: its checks wait and the board says so, asked for by hand too. They run after the click.
        let (new, far) = (project("new", "# Board: t\nCheck: echo ran> ran.txt\n\n# Stage 1: a\n## [~] 1. a\nFiles: a.txt\n"), project("far", "# Board: t\nChecks: shared\nCheck: echo ran> ran.txt\n\n# Stage 1: a\n## [~] 1. a\nFiles: a.txt\n"));
        let mut all = load_projects(); all.extend([&new, &far].map(|p| Project { name: "x".into(), path: p.clone() })); list(&all);
        let ran = |p: &str| std::path::Path::new(p).join("ran.txt").exists();
        for p in [&new, &far] { b.board_check_rerun(p, 1); }
        until("the board says why they wait", &|| { b.poke(); let s = b.snapshot.read().unwrap(); [&new, &far].iter().all(|p| s.board_auto.trust_waits.contains_key(*p) && s.board_auto.checks.get(*p).is_some_and(|c| c[&1].phase == P::Queued)) });
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(4) { b.poke(); std::thread::sleep(Duration::from_millis(200)); }
        assert!(!ran(&new) && !ran(&far) && !b.snapshot.read().unwrap().board_auto.trust_waits.contains_key(&one));
        for p in [&new, &far] { b.trust_folder(p, p); }
        until("they run after the click", &|| [&new, &far].iter().all(|p| ran(p) && ticked(p, 1)));
        until("nothing waits any more", &|| b.snapshot.read().unwrap().board_auto.trust_waits.is_empty());

        // One without git, as from a zip, waits for the same yes; the board asks for it itself, as there is no Git pane to do it.
        let zip = home.join("zip"); fs::create_dir(&zip).unwrap(); fs::write(zip.join("BOARD.md"), "# Board: t\nCheck: echo ran> ran.txt\n\n# Stage 1: a\n## [~] 1. a\nFiles: a.txt\n").unwrap();
        let zip = zip.to_string_lossy().into_owned();
        all.push(Project { name: "zip".into(), path: zip.clone() }); list(&all);
        b.board_check_rerun(&zip, 1);
        until("the board asks", &|| { b.poke(); assert!(!ran(&zip), "it ran without a yes"); b.snapshot.read().unwrap().board_auto.trust_waits.get(&zip).is_some_and(|w| w[&1].as_ref().is_some_and(|f| f.why == crate::trust::ASK_HERE)) });
        let t = Instant::now(); while t.elapsed() < Duration::from_secs(4) { b.poke(); std::thread::sleep(Duration::from_millis(200)); }
        assert!(!ran(&zip) && gate(&zip, 1).is_some_and(|g| g.phase == P::Queued));
        b.trust_folder(&zip, &zip);
        until("it runs after the click", &|| ran(&zip) && ticked(&zip, 1));
        until("nothing waits after it", &|| b.snapshot.read().unwrap().board_auto.trust_waits.is_empty());

        // One whose real path Windows can't tell, as on some RAM disks: the same, though git stays off there.
        let ram = home.join("ram"); fs::create_dir(&ram).unwrap(); fs::write(ram.join("BOARD.md"), "# Board: t\nCheck: echo ran> ran.txt\n\n# Stage 1: a\n## [~] 1. a\nFiles: a.txt\n").unwrap();
        crate::trust::tests::NO_REAL.lock().unwrap().push(ram.clone());
        let ram = ram.to_string_lossy().into_owned();
        all.push(Project { name: "ram".into(), path: ram.clone() }); list(&all);
        b.board_check_rerun(&ram, 1);
        until("the board asks there too", &|| { b.poke(); assert!(!ran(&ram), "it ran without a yes"); b.snapshot.read().unwrap().board_auto.trust_waits.get(&ram).is_some_and(|w| w[&1].as_ref().is_some_and(|f| f.why == crate::trust::ASK_HERE)) });
        // Its BOARD.md is away for a moment, at several looks: the check waits on. (On a PC so busy that it was away too long, it is asked for again.)
        let (file, away) = (crate::board::path_for(&ram), home.join("away.md")); let t = Instant::now(); fs::rename(&file, &away).unwrap();
        for _ in 0..3 { let s = b.snapshot.read().unwrap().clone(); until("another look", &|| { b.poke(); !Arc::ptr_eq(&s, &b.snapshot.read().unwrap()) }); }
        let kept = gate(&ram, 1).is_some_and(|g| g.phase == P::Queued) && b.snapshot.read().unwrap().boards.contains_key(&ram);
        fs::rename(&away, &file).unwrap();
        if t.elapsed() < crate::board::GONE_AFTER { assert!(kept, "forgotten"); } else { b.board_check_rerun(&ram, 1); }
        b.trust_folder(&ram, &ram);
        until("it runs there after the click", &|| ran(&ram) && ticked(&ram, 1));
        assert!(crate::trust::check(std::path::Path::new(&ram)).is_err() && !fs::read_to_string(crate::util::data_dir().join("trusted-folders.json")).unwrap().contains("ram"), "git goes by another list");
        until("nothing waits there", &|| b.snapshot.read().unwrap().board_auto.trust_waits.is_empty());

        // A file in a trusted project leads to another PC: its checks wait too, and run when it is gone. (`one` ran all the while.)
        for p in [&new, &far] { fs::remove_file(std::path::Path::new(p).join("ran.txt")).unwrap(); fs::create_dir_all(std::path::Path::new(p).join("got")).unwrap(); }
        let known = b.git_status_of(&new).unwrap(); assert!(!known.ask);
        b.git_out.lock().unwrap().1 = Arc::new(HashMap::from([(new.clone(), known.clone())]));
        // (Git gives no answer: the state from before stays, and where none is known the card says so.)
        // (With a `commondir` only git can say which folder it takes.)
        let common = [&new, &far].map(|p| std::path::Path::new(p).join(".git/commondir")); for c in &common { fs::write(c, ".\n").unwrap(); }
        let (kept, none) = crate::git::without_git(|| (b.git_status_of(&new), b.git_status_of(&far).unwrap()));
        for c in &common { fs::remove_file(c).unwrap(); }
        assert!(kept == Some(known) && none.ask && none.far.is_some_and(|f| f.file.is_empty() && !f.why.is_empty()));
        for p in [&new, &far] { fs::write(std::path::Path::new(p).join("got/.git"), "gitdir: //./C:/nowhere\n").unwrap(); }
        // Steps in worktrees wait for their own folder only: step 1's has such a file and step 2's hasn't, whatever is in the project's (step 3).
        let tree = project("tree", "# Board: t\n\n# Stage 1: a\n## [x] 1. a\nWorktree: yes\nCheck: echo ran> ..\\ran1.txt\nFiles: a.txt\n\n## [~] 2. b\nWorktree: yes\nCheck: echo ran> ..\\ran2.txt\nFiles: b.txt\n\n## [~] 3. c\nCheck: echo ran> .worktrees\\ran3.txt\nFiles: c.txt\n");
        crate::trust::grant(&tree).unwrap();
        let tp = std::path::Path::new(&tree); let trees = [1, 2].map(|id| crate::worktree::create(tp, id).unwrap());
        for d in [tp, &trees[0]] { fs::create_dir(d.join("got")).unwrap(); fs::write(d.join("got/.git"), "gitdir: //./C:/nowhere\n").unwrap(); }
        let mut all = load_projects(); all.push(Project { name: "tree".into(), path: tree.clone() }); list(&all);
        let tree_ran = || [1, 2, 3].map(|n| tp.join(format!(".worktrees/ran{n}.txt")).exists());
        crate::git::look_again();
        let st = b.git_status_of(&new).unwrap(); assert!(st.ask && !st.branch.is_empty() && st.files.is_empty() && st.far.is_some_and(|f| f.file.ends_with("got\\.git") && f.repo.ends_with("got")));
        for p in [&new, &far] { b.board_check_rerun(p, 1); }
        // (Step 1 was done, and its chat got a follow-up.)
        b.board_mem.lock().unwrap().entry(tree.clone()).or_default().restore_look(crate::board::SavedLook { follow: vec![1], ..Default::default() });
        for id in [1, 3, 2] { b.board_check_rerun(&tree, id); }
        until("the board says that they wait", &|| { b.poke(); let s = b.snapshot.read().unwrap(); [&new, &far].iter().all(|p| s.board_auto.trust_waits.contains_key(*p) && s.board_auto.checks.get(*p).is_some_and(|c| c[&1].phase == P::Queued)) });
        let t = Instant::now(); while t.elapsed() < Duration::from_secs(7) { b.poke(); std::thread::sleep(Duration::from_millis(200)); }
        assert!(!ran(&new) && !ran(&far) && !b.snapshot.read().unwrap().board_auto.trust_waits.contains_key(&one));
        until("a clean worktree's check has run and waits for its merge", &|| { b.poke(); tree_ran()[1] && b.snapshot.read().unwrap().board_auto.trust_waits.get(&tree).is_some_and(|w| w.len() == 3) });
        assert_eq!(tree_ran(), [false, true, false], "each by the folder it runs in");
        { let s = b.snapshot.read().unwrap(); let w = &s.board_auto.trust_waits[&tree]; assert!(w.len() == 3 && w[&2].is_none() && w[&3].is_none() && w[&1].as_ref().is_some_and(|w| w.why.contains(r"board-1\got\.git leads to another PC") && !w.why.contains("Git pane")), "{w:?}"); }
        // A worktree whose own `.git` leads somewhere else by now is no worktree of the project's repo.
        let (was, own) = (fs::read(trees[0].join(".git")).unwrap(), trees[0].to_string_lossy().into_owned());
        fs::remove_dir_all(trees[0].join("got")).unwrap(); fs::write(trees[0].join(".git"), "gitdir: //./C:/nowhere\n").unwrap();
        assert!(gitops::git_far_now(&own).flatten().is_some_and(|w| w.why.contains("its .git file") && w.repo.is_empty()));
        // (Nor does a stopped chat of the step go on in there, in a terminal either.)
        let sid = "11111111-2222-4333-8444-777777777777"; chat_meta_set(sid, json!({ "boardStep": 1 }));
        assert!(b.may_resume_in_terminal(sid, &own).unwrap_err().contains("is not the worktree of branch"));
        fs::write(trees[0].join(".git"), was).unwrap(); assert_eq!(b.may_resume_in_terminal(sid, &own), Ok(()));
        until("the worktree's goes when its own file is gone", &|| { b.poke(); tree_ran()[0] }); assert!(!tree_ran()[2]);
        // Both passed; their merge into the project folder waits for that one.
        until("they wait, and the board says so", &|| { b.poke(); let s = b.snapshot.read().unwrap(); s.board_auto.trust_waits.get(&tree).is_some_and(|w| w.len() == 3 && w.values().all(Option::is_none)) && [1, 2].iter().all(|id| paused(&tree, *id, crate::board::MERGE_WAITS)) }); assert!(ticked(&tree, 1) && !ticked(&tree, 2), "a follow-up stays done");
        // The user ticks step 2 off by hand, and commits in its worktree: the [x] stands, and only that step is checked again before its merge.
        b.board_set(&tree, 2, crate::board::Status::Done); until("ticked by hand", &|| ticked(&tree, 2));
        fs::write(trees[1].join("late.txt"), "late").unwrap();
        for a in [&["add", "late.txt"][..], &["commit", "-q", "-m", "late"]] { assert!(std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(a).current_dir(&trees[1]).output().unwrap().status.success()); }
        for n in [1, 2] { fs::remove_file(tp.join(format!(".worktrees/ran{n}.txt"))).unwrap(); }
        // ("Re-run check" and "Resume" on it: it has passed, so nothing runs, and the [x] stays. "Resolve": no chat for finished work.)
        b.toasts.lock().unwrap().clear(); b.board_resolve(&tree, 1, None, None);
        assert!(b.toasts.lock().unwrap().iter().any(|t| !t.error && t.text.contains(crate::board::MERGE_WAITS)));
        b.board_check_rerun(&tree, 2);
        // The commit is noted for a shared run too.
        let share = project("share", "# Board: t\nChecks: shared\nCheck: echo fine\n\n# Stage 1: a\n## [~] 1. a\nWorktree: yes\nFiles: a.txt\n\n## [x] 2. b\nWorktree: yes\nCheck: none\nFiles: b.txt\n");
        crate::trust::grant(&share).unwrap();
        let sp = std::path::Path::new(&share); crate::worktree::create(sp, 1).unwrap();
        fs::create_dir(sp.join("got")).unwrap(); fs::write(sp.join("got/.git"), "gitdir: //./C:/nowhere\n").unwrap();
        let mut all = load_projects(); all.push(Project { name: "share".into(), path: share.clone() }); list(&all);
        // (Step 2 was merged and cleaned up before: it stays done, whatever its chat is asked meanwhile.)
        for id in [1, 2] { b.board_check_rerun(&share, id); }
        until("the shared ones wait for their merge", &|| { b.poke(); [1, 2].iter().all(|id| paused(&share, *id, crate::board::MERGE_WAITS)) });
        until("the finished one counts as such", &|| b.board_mem.lock().unwrap()[&share].follow_up(2)); assert!(ticked(&share, 2) && !b.board_mem.lock().unwrap()[&share].follow_up(1));
        let tip = branch_tip(&share, 1); assert!(tip.is_some() && b.board_owed(&share).gates[0].1.merge == tip);
        let t = Instant::now(); while t.elapsed() < Duration::from_secs(7) { b.poke(); std::thread::sleep(Duration::from_millis(200)); }
        assert!(tree_ran() == [false; 3] && ticked(&tree, 2) && !tp.join("late.txt").exists() && [1, 2].iter().all(|id| paused(&tree, *id, crate::board::MERGE_WAITS)));
        // BOARD.md can't be read when its merge is tried: that is kept beside the wait, and the merge comes all the same.
        { let held = crate::util::hold_locked(&crate::board::path_for(&tree));
          b.board_merge_due(&tree, 1);
          { let mem = b.board_mem.lock().unwrap(); assert!(mem[&tree].undone_stands(1) && mem[&tree].merge_stands(1)); }
          drop(held); }
        for p in [&new, &far, &tree, &share] { fs::remove_dir_all(std::path::Path::new(p).join("got")).unwrap(); }
        until("the shared ones' merge", &|| { b.poke(); [1, 2].iter().all(|id| ticked(&share, *id) && gate(&share, *id).is_some_and(|g| g.phase == P::Passed)) });
        until("the project's too, and the merges", &|| { b.poke(); tree_ran()[2] && [1, 2, 3].iter().all(|id| ticked(&tree, *id) && gate(&tree, *id).is_some_and(|g| g.phase == P::Passed)) });
        until("the late commit is in, checked", &|| tp.join("late.txt").exists()); assert_eq!(tree_ran(), [false, true, true], "only what had changed was checked again");
        until("nothing is left undone", &|| !b.board_mem.lock().unwrap()[&tree].undone_stands(1));
        until("they run when the file is gone", &|| { b.poke(); [&new, &far].iter().all(|p| ran(p)) && b.snapshot.read().unwrap().board_auto.trust_waits.is_empty() });

        // A repo the user knows, in the project and in two steps' worktrees, whose config includes a file on another PC. A yes counts for the very copy it was given for.
        let nas = project("nas", "# Board: t\n\n# Stage 1: a\n## [~] 1. a\nWorktree: yes\nCheck: echo ran> ..\\ran1.txt\nFiles: a.txt\n\n## [~] 2. b\nWorktree: yes\nCheck: echo ran> ..\\ran2.txt\nFiles: b.txt\n");
        crate::trust::grant(&nas).unwrap();
        let np = std::path::Path::new(&nas); let trees = [1, 2].map(|id| crate::worktree::create(np, id).unwrap());
        for d in [np, &trees[0], &trees[1]] {
            let got = d.join("got"); fs::create_dir(&got).unwrap(); crate::git::by_hand(&got, &["init", "-q"]);
            let c = got.join(".git/config"); fs::write(&c, fs::read_to_string(&c).unwrap() + "[include]\n\tpath = //./C:/nowhere\n").unwrap();
        }
        // (A junction to another copy: a yes would count for that one.)
        let (got, kept) = (trees[1].join("got"), trees[1].join("kept")); fs::rename(&got, &kept).unwrap();
        let other = home.join("elsewhere"); fs::create_dir(&other).unwrap(); crate::git::by_hand(&other, &["init", "-q"]); fs::copy(kept.join(".git/config"), other.join(".git/config")).unwrap();
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&got).arg(&other).output().unwrap().status.success());
        fs::rename(&kept, home.join("kept")).unwrap(); crate::git::look_again();
        assert!(gitops::git_far_now(&trees[1].to_string_lossy()).flatten().is_some_and(|f| f.file.ends_with(r"board-2\got\.git\config") && f.repo.is_empty()), "no yes for a place outside the worktree");
        fs::remove_dir(&got).unwrap(); fs::rename(home.join("kept"), &got).unwrap(); crate::git::look_again();
        assert!(gitops::git_far_now(&trees[1].to_string_lossy()).flatten().is_some_and(|f| std::path::Path::new(&f.repo) == got), "its own copy is offered");
        let mut all = load_projects(); all.push(Project { name: "nas".into(), path: nas.clone() }); list(&all);
        let nas_ran = || [1, 2].map(|n| np.join(format!(".worktrees/ran{n}.txt")).exists());
        let repo_of = |id: u32| b.snapshot.read().unwrap().board_auto.trust_waits.get(&nas).and_then(|w| w.get(&id)?.clone()).map(|f| f.repo).filter(|r| !r.is_empty());
        for id in [1, 2] { b.board_check_rerun(&nas, id); }
        until("the board offers a yes for each copy", &|| { b.poke(); [1, 2].iter().all(|id| repo_of(*id).is_some_and(|r| std::path::Path::new(&r) == trees[*id as usize - 1].join("got"))) });
        b.trust_folder(&nas, &np.join("got").to_string_lossy());
        until("git is on in the project", &|| gitops::git_far_now(&nas) == Some(None));
        let t = Instant::now(); while t.elapsed() < Duration::from_secs(7) { b.poke(); std::thread::sleep(Duration::from_millis(200)); }
        assert!(nas_ran() == [false; 2] && [1, 2].iter().all(|id| repo_of(*id).is_some()), "a yes to the project's copy is none to a worktree's");
        b.trust_folder(&nas, &repo_of(1).unwrap());
        until("its check runs after the click", &|| { assert!(repo_of(2).is_some(), "the other step's notice went away"); nas_ran()[0] });
        let t = Instant::now(); while t.elapsed() < Duration::from_secs(7) { b.poke(); std::thread::sleep(Duration::from_millis(200)); }
        assert!(!nas_ran()[1] && repo_of(1).is_none() && repo_of(2).is_some(), "the other step's copy waits for its own yes");
        b.trust_folder(&nas, &repo_of(2).unwrap());
        until("the other one's too", &|| nas_ran()[1]);

        // Another folder where a step's worktree goes: its check runs neither there nor in the project folder, and the step says why. So does one with no check, before its merge.
        let planted = project("planted", "# Board: t\n\n# Stage 1: a\n## [~] 1. a\nWorktree: yes\nCheck: echo ran> ran.txt\nFiles: a.txt\n\n## [~] 2. b\nWorktree: yes\nFiles: b.txt\n");
        crate::trust::grant(&planted).unwrap();
        let at = [1, 2].map(|id| crate::worktree::dir(std::path::Path::new(&planted), id));
        for d in &at { fs::create_dir_all(d).unwrap(); fs::write(d.join("theirs.txt"), "").unwrap(); }
        let mut all = load_projects(); all.push(Project { name: "planted".into(), path: planted.clone() }); list(&all);
        for id in [1, 2] { b.board_check_rerun(&planted, id); }
        until("the board says that it isn't the worktree", &|| { b.poke(); [1, 2].iter().all(|id| paused(&planted, *id, "is not the worktree of branch board/")) });
        assert!(!ran(&planted) && !at[0].join("ran.txt").exists() && !ticked(&planted, 1) && !ticked(&planted, 2));
        // Nor does a message typed into the step's stopped chat start Claude there, or in a folder inside it.
        let typed = |id: &str, dir: &std::path::Path| b.chat_send_now_x(Some(id), "go on", &[], Some(&dir.to_string_lossy()), None, None, vec![], None, None, false, false, true).unwrap_err();
        chat_meta_set("typed-1", json!({ "boardStep": 1 }));
        fs::create_dir(at[0].join("sub")).unwrap();
        for dir in [at[0].clone(), at[0].join("sub")] { let e = typed("typed-1", &dir); assert!(e.contains("is not the worktree of branch board/1"), "{e}"); }

        // The worktree's folder is gone and its branch isn't merged: no check in the project folder, no merge. "Retry" makes the folder again.
        let lost = project("lost", "# Board: t\n\n# Stage 1: a\n## [~] 1. a\nWorktree: yes\nCheck: echo ran> ran.txt\nFiles: a.txt\n");
        crate::trust::grant(&lost).unwrap();
        let lp = std::path::Path::new(&lost); let tree = crate::worktree::create(lp, 1).unwrap();
        fs::write(tree.join("work.txt"), "work").unwrap();
        for a in [&["add", "work.txt"][..], &["commit", "-q", "-m", "work"]] { crate::git::by_hand(&tree, a); }
        fs::remove_dir_all(&tree).unwrap();
        let mut all = load_projects(); all.push(Project { name: "lost".into(), path: lost.clone() }); list(&all);
        until("its board is read", &|| { b.poke(); b.snapshot.read().unwrap().boards.contains_key(&lost) });
        b.board_check_rerun(&lost, 1);
        until("the board says that its work isn't merged", &|| { b.poke(); paused(&lost, 1, "branch board/1 isn't merged") });
        assert!(!ran(&lost) && !lp.join("work.txt").exists() && !ticked(&lost, 1));
        chat_meta_set("typed-2", json!({ "boardStep": 1 }));
        let e = typed("typed-2", &tree); assert!(e.contains("git worktree add"), "{e}");
        assert_eq!(resolve_dir(&lost, gate_board(&lost, 1).unwrap().unwrap().step(1).unwrap()), Ok((lost.clone(), false)), "a resolve chat looks from the project folder");
        let seen = Ok(gate_board(&lost, 1).unwrap());
        assert_eq!(step_chat_dir(&lost, &seen, 1, Some(&lost)), Ok(lost.clone()), "that chat goes on where its session is"); assert!(!tree.exists());
        // (As that chat is told: with the branch out of the way the check runs in the project folder again.)
        crate::git::by_hand(lp, &["branch", "-m", "board/1", "old/board/1"]); assert_eq!(step_run_dir(&lost, &seen, 1), Ok(lost.clone()));
        crate::git::by_hand(lp, &["branch", "-m", "old/board/1", "board/1"]); assert!(step_run_dir(&lost, &seen, 1).is_err());
        b.board_retry(&lost, 1, None, None);
        until("the worktree is back", &|| tree.join("work.txt").exists() && crate::worktree::own(lp, 1) == Ok(Some(tree.clone())));

        // The trust card of a project listed through a junction: of the repo it leads to, and with its place in it.
        let lib = project("lib", "# Board: t\n");
        fs::create_dir(std::path::Path::new(&lib).join("part")).unwrap();
        let link = home.join("link");
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(std::path::Path::new(&lib).join("part")).output().unwrap().status.success());
        let link = link.to_string_lossy().into_owned();
        let st = b.git_status_of(&link).unwrap();
        assert!(st.ask && st.prefix == "part" && !st.branch.is_empty() && st.files.is_empty(), "{st:?}");
        crate::trust::grant(&link).unwrap();
        assert!(!b.git_status_of(&link).unwrap().ask, "after the click");

        // A result that comes after its chat worked on (the state thread is stopped, so the made-up chats stay listed).
        let three = project("three", &format!("# Board: t\n{check}\n\n# Stage 1: a\n## [~] 1. a\nFiles: a.txt\n\n## [x] 2. b\nFiles: b.txt\n\n## [~] 3. c\nFiles: c.txt\n"));
        crate::trust::grant(&three).unwrap();
        b.quitting.store(true, Ordering::Relaxed);
        until("the state thread has ended", &|| b.poke.lock().unwrap().send(()).is_err());
        let since = crate::util::parse_iso("2026-01-05T10:00:20.000Z").unwrap();
        let logs = crate::util::projects_dir().join("three");
        fs::create_dir_all(&logs).unwrap();
        let mut snap = (**b.snapshot.read().unwrap()).clone();
        let mut tasks = HashMap::new();
        for id in [1, 2, 3] {
            let call = if id == 3 { ("Read", json!({ "file_path": format!("{three}\\a.txt") }), 30, 31) } else { ("Write", json!({ "file_path": format!("{three}\\a.txt"), "content": "x" }), 30, 31) };
            fs::write(logs.join(format!("chat-{id}.jsonl")), calls_log(&three, &[call])).unwrap();
            tasks.insert(id, crate::board::Task { state: crate::board::TaskState::Check, session: Some(format!("chat-{id}")) });
        }
        snap.board_tasks = HashMap::from([(three.clone(), tasks)]);
        *b.snapshot.write().unwrap() = Arc::new(snap);
        { let mut mem = b.board_mem.lock().unwrap(); let m = mem.entry(three.clone()).or_default(); for id in [1, 2, 3] { m.gate_begin(id, &GateCtx { effort: None, model: None, files: None, command: "x" }, since); } }
        let result = |code: i32| crate::gate::CheckResult { outcome: crate::gate::Outcome::Exited(code), tail: "a.txt:1: broke".into(), files: vec!["a.txt".into()] };
        // (Step 2 was ticked off by its own chat.)
        for (id, code) in [(1, 1), (2, 0), (3, 0)] { b.board_gate_result_n(&three, id, "x", result(code), None, None, None); }
        for id in [1, 2] { let g = gate(&three, id).unwrap(); assert!(g.phase == P::Fixing && g.result.is_none() && (g.attempt.fixes, g.attempt.asks) == (0, 0) && !ticked(&three, id), "{id}: {g:?}"); }
        assert!(b.board_mem.lock().unwrap()[&three].saved_look().worked == [1, 2]);
        assert!(gate(&three, 3).unwrap().phase == P::Passed && ticked(&three, 3), "a mere question leaves the pass alone");

        // A follow-up in a step that was ticked off isn't the reviewer's: no call for it, and its gate doesn't move on to "reviewing". Any other turn is.
        super::super::reviewer_on_that_sends_nothing(&home);
        until("the reviewer is in use", &super::super::judge_on);
        for (follow, phase) in [(true, P::Running), (false, P::Reviewing)] {
            { let mut mem = b.board_mem.lock().unwrap(); let m = mem.get_mut(&three).unwrap(); m.gate_reset(2); if follow { m.was_through(2); } m.gate_begin(2, &GateCtx { effort: None, model: None, files: None, command: "x" }, now_ms()); }
            crate::board::set_status(&three, 2, crate::board::Status::Done).unwrap();
            assert!(b.board_review(&three, 2, "x", &result(0)).is_none(), "vouched for by its check");
            assert!(gate(&three, 2).unwrap().phase == phase, "follow-up: {follow}");
        }
        println!("whole way: ok");
    }

    /// One git at a time in a project's folder: a step's merge waits for the Git pane's action, without holding up the job worker, and the pane's actions are refused
    /// while the merge runs (in a slow hook its files are staged and there is no `MERGE_HEAD` yet: a commit would take them). In a process of its own, with an empty home.
    #[cfg(windows)]
    #[test]
    fn a_boards_merge_and_the_git_pane_take_turns() {
        use std::os::windows::process::CommandExt;
        let home = std::env::temp_dir().join(format!("catz-turns-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "backend::board_ops::tests::turns_in_a_home_of_their_own", "--ignored", "--nocapture"])
            .env("CATZ_TURNS_HOME", &home).env("USERPROFILE", &home).env("CLAUDE_BIN", home.join("no-claude.exe")).creation_flags(crate::util::CREATE_NO_WINDOW).output().unwrap();
        let _ = fs::remove_dir_all(&home);
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && text.contains("1 passed") && text.contains("both turns: ok"), "{text}");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "started by a_boards_merge_and_the_git_pane_take_turns, with a home of its own"]
    fn turns_in_a_home_of_their_own() {
        let Some(home) = std::env::var_os("CATZ_TURNS_HOME").map(PathBuf::from) else { return };
        assert_eq!(crate::util::home(), home);
        let (d, by_hand) = (home.join("one"), crate::git::by_hand);
        fs::create_dir_all(&d).unwrap();
        let p = d.to_string_lossy().into_owned();
        fs::write(d.join("a.txt"), "a").unwrap();
        by_hand(&d, &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "t"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] { by_hand(&d, &["config", k, v]); }
        by_hand(&d, &["add", "."]); by_hand(&d, &["commit", "-qm", "start"]);
        crate::trust::grant(&p).unwrap();
        let tree = crate::worktree::create(&d, 1).unwrap();
        fs::write(tree.join("b.txt"), "b").unwrap(); by_hand(&tree, &["add", "."]); by_hand(&tree, &["commit", "-qm", "work"]);
        fs::write(d.join("c.txt"), "c").unwrap(); by_hand(&d, &["add", "c.txt"]); by_hand(&d, &["commit", "-qm", "main moved"]);
        // The merge stays in this hook until the test lets it go.
        fs::create_dir_all(d.join(".git/hooks")).unwrap();
        fs::write(d.join(".git/hooks/pre-merge-commit"), "#!/bin/sh\necho x > .git/looking\nfor i in $(seq 600); do [ -e .git/go ] && exit 0; sleep 1; done\nexit 1\n").unwrap();
        fs::write(crate::board::path_for(&p), "# Board: t\n\n# Stage 1: a\n## [~] 1. a\nWorktree: yes\nCheck: echo ran>> ..\\ran.txt\nFiles: b.txt\n").unwrap();
        fs::write(projects_file(), projects_to_json(&[Project { name: "one".into(), path: p.clone() }]).to_string()).unwrap();
        let b = Backend::new(Arc::new(|| {}));
        let until = |what: &str, f: &dyn Fn() -> bool| { let t = Instant::now(); while !f() { assert!(t.elapsed() < super::super::TEST_WAIT, "{what}: {:?}", b.board_mem.lock().unwrap().get(&p).map(|m| m.gates.clone())); b.poke(); std::thread::sleep(Duration::from_millis(50)); } };
        let log = || git_read(&p, &["log", "--format=%s"]).unwrap();
        let said = |what: &str| b.toasts.lock().unwrap().iter().any(|t| t.text.contains(what) && !t.error);
        until("the board is read", &|| b.snapshot.read().unwrap().boards.contains_key(&p));

        // The Git pane is at work: the merge isn't begun, and other jobs go on.
        b.git_busy.lock().unwrap().insert(p.clone(), ("Pushing…", Instant::now()));
        b.board_check_rerun(&p, 1);
        until("the merge waits", &|| { assert!(!d.join(".git/looking").exists(), "it was begun"); b.board_mem.lock().unwrap().get(&p).is_some_and(|m| m.merge_stands(1)) });
        let (tx, rx) = std::sync::mpsc::channel(); b.job(move |_| { let _ = tx.send(()); });
        rx.recv_timeout(super::super::TEST_WAIT).expect("the job worker is free");
        until("the board says so", &|| said(crate::board::MERGE_WAITS)); // (a moment after the wait is set)
        assert!(b.git_busy(&p).is_some_and(|l| l.starts_with("Pushing…")) && !log().contains("Merge board"));

        // What its chat commits meanwhile isn't merged unchecked.
        let runs = || fs::read_to_string(d.join(".worktrees/ran.txt")).unwrap().lines().count();
        assert_eq!(runs(), 1);
        fs::write(tree.join("late.txt"), "late").unwrap(); by_hand(&tree, &["add", "."]); by_hand(&tree, &["commit", "-qm", "late"]);

        // Its turn: now the pane's commit is refused, and says so.
        b.git_busy.lock().unwrap().remove(&p);
        until("the merge is in its hook", &|| d.join(".git/looking").exists());
        assert!(b.git_busy(&p).is_some_and(|l| l.starts_with("Merging…")) && runs() == 2, "{:?}, checked {} times", b.git_busy(&p), runs());
        assert!(!b.git_run(&p, GitOp::CommitPaths { msg: "mine".into(), paths: vec!["b.txt".into()], out: vec![] }));
        assert!(b.git_busy(&p).is_some_and(|l| l.starts_with("Merging…")) && said("Git is still at work"));
        std::thread::sleep(Duration::from_secs(2));
        assert!(log().starts_with("main moved"), "{}", log());
        fs::write(d.join(".git/go"), "").unwrap();
        until("the step is through", &|| fs::read_to_string(crate::board::path_for(&p)).unwrap().contains("## [x] 1."));
        assert!(log().starts_with("Merge board step 1") && !log().contains("mine") && d.join("b.txt").exists() && d.join("late.txt").exists() && b.git_busy(&p).is_none(), "{}", log());
        println!("both turns: ok");
    }

    #[test]
    fn prompts_and_toasts_name_the_written_ref() {
        let b = crate::board::parse("# Board: t\n\n## [ ] 124. Old\nArea: X\n\n# Feature 7: Quick replies\n# Stage 1: A\n## [x] 1. One\nArea: X\n## [~] 2. Two\nArea: X\n## [ ] 10. Ten\nArea: X\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!(step_name(&b, 7002), "7.2 (Quick replies 2/3)");
        assert_eq!(step_name(&b, 7010), "7.10 (Quick replies 3/3)");
        assert_eq!(step_name(&b, 124), "124", "a step above every feature heading has no label");
        assert_eq!(step_name(&b, 9001), "9.1", "a step that isn't on the board still reads as written");
        assert_eq!((sref(7002), sref(124)), ("7.2".to_string(), "124".to_string()));
        // A board without feature headings may number a step 1234 itself: it stays 1234.
        let old = crate::board::parse("# Board: t\n\n## [~] 1234. Big\nArea: X\n");
        assert!(old.errors.is_empty(), "{:?}", old.errors);
        assert_eq!((step_name(&old, 1234), heading_text(&old, 1234, 'x')), ("1234".to_string(), "`## [x] 1234.`".to_string()));
        assert!(done_clause_j(&old, 1234, false).contains("from `## [~] 1234.` to `## [x] 1234.`"));
        assert_eq!(heading_text(&b, 7002, 'x'), "`## [x] 2.` (the one under `# Feature 7`)");
        assert_eq!(heading_text(&b, 124, 'x'), "`## [x] 124.`");
        // Without a reviewer a step with no check ticks itself off: by the heading as it is written in the file, never the internal id.
        let c = done_clause_j(&b, 7002, false);
        assert!(c.contains("from `## [~] 2.` to `## [x] 2.` (the one under `# Feature 7`)") && !c.contains("7002"), "{c}");
        assert!(done_clause_j(&b, 124, false).contains("from `## [~] 124.` to `## [x] 124.`"));
        // The board-guard hook keys on this phrase for steps the dashboard marks done itself.
        assert!(done_clause_j(&b, 7002, true).contains("don't change its heading"));
        // Facts for the reviewer and the triage call name other steps as written too.
        let f = scope_facts(&b, 124, &["src/x.rs".to_string()]);
        assert!(f.iter().all(|l| !l.contains("7002")));
        let q = super::super::judge_question(step_name(&b, 7002), "Two", "", None, None, None, &[]);
        assert!(q.starts_with("Step 7.2 (Quick replies 2/3): Two\n"), "{q}");
        let q = super::super::wrap_question("t", "A", &[(b.step_ref(7001), "One".into(), "Did it.".into())]);
        assert!(q.contains("Step 7.1: One\nDid it."), "{q}");
    }

    #[test]
    fn context_cap_note_fires_once_past_the_cap_in_a_running_turn() {
        let board = |notes: &str| { let b = crate::board::parse(&format!("# Board: t\n{notes}\n\n# Feature 7: Quick replies\n# Stage 1: A\n## [x] 1. One\nArea: X\n## [~] 2. Two\nArea: X\n")); assert!(b.errors.is_empty(), "{:?}", b.errors); b };
        let (dflt, big, off) = (board(""), board("Context-cap: 200k"), board("Context-cap: off"));
        // The cap: the default, the notes line, or none.
        assert_eq!((step_cap(&dflt), step_cap(&big), step_cap(&off)), (Some(crate::board::DEFAULT_CONTEXT_CAP), Some(200_000), None));
        // Past the cap in a running turn, not told yet: fires, with the cap.
        let new = (false, false);
        assert_eq!(cap_due(&dflt, 7002, 250_001, None, true, new), Some(CapNote::Wrap(250_000)));
        assert_eq!(cap_due(&dflt, 7002, 250_000, None, true, new), None, "at the cap is not past it");
        assert_eq!(cap_due(&big, 7002, 180_000, None, true, new), None, "the board's own cap");
        assert_eq!(cap_due(&big, 7002, 200_001, None, true, new), Some(CapNote::Wrap(200_000)));
        assert_eq!(cap_due(&off, 7002, 900_000, None, true, new), None, "Context-cap: off");
        // A model with a small window: 75% of the window when that is under the cap.
        let small = Some(200_000);
        assert_eq!(cap_due(&dflt, 7002, 150_001, small, true, new), Some(CapNote::Wrap(150_000)));
        assert_eq!(cap_due(&dflt, 7002, 150_000, small, true, new), None, "at 75% of the window is not past it");
        assert_eq!(cap_due(&dflt, 7002, 240_000, Some(1_000_000), true, new), None, "a big window leaves the cap alone");
        assert_eq!(cap_due(&off, 7002, 190_000, small, true, new), None, "off stays off");
        // Once per chat; only in a running turn (between turns a note would start a new one); never for a step that is done or gone.
        assert_eq!(cap_due(&dflt, 7002, 260_000, None, true, (false, true)), None, "told before");
        assert_eq!(cap_due(&dflt, 7002, 260_000, None, false, new), None, "no turn running");
        assert_eq!(cap_due(&dflt, 7001, 260_000, None, true, new), None, "a done step's chat you talk to again");
        assert_eq!(cap_due(&dflt, 7009, 260_000, None, true, new), None, "not on the board");
        // The note: the size, the cap, the step as written, the wrap-up and the board's rule for handing on, and no new step when all is done.
        let n = cap_note(&dflt, 7002, 250_001, 250_000);
        assert!(n.contains("board step 7.2 (Quick replies 2/2)") && n.contains("251k tokens") && n.contains("past the 250k") && !n.contains("7002"), "{n}");
        assert!(n.contains("finish the edit under way, make sure it builds, commit what works") && n.contains("If nothing is left, the review included,") && n.contains("add no new step") && n.ends_with(crate::board::UNFINISHED), "{n}");
        assert!(n.contains("hasn't run is work left: name it in the new step with the commit hashes") && n.contains("gets its own step") && n.contains("every symptom that is still open"), "{n}");
    }

    #[test]
    fn high_steps_get_an_early_note_at_three_quarters_of_the_cap() {
        let b = crate::board::parse("# Board: t\nContext-cap: 200k\n\n# Feature 7: Quick replies\n# Stage 1: A\n## [~] 1. One\nEffort: high\nArea: X\n## [~] 2. Two\nEffort: xhigh\nArea: X\n## [~] 3. Three\nEffort: medium\nArea: X\n## [~] 4. Four\nArea: X\n## [x] 5. Five\nEffort: high\nArea: X\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        let new = (false, false);
        for id in [7001, 7002] { assert_eq!(cap_due(&b, id, 150_001, None, true, new), Some(CapNote::Early(200_000))); }
        for id in [7003, 7004, 7005] { assert_eq!(cap_due(&b, id, 150_001, None, true, new), None, "{id}: medium, no effort line, done"); }
        assert_eq!(cap_due(&b, 7001, 150_000, None, true, new), None, "at 75% is not past it");
        assert_eq!(cap_due(&b, 7001, 150_001, None, false, new), None, "no turn running");
        assert_eq!(cap_due(&b, 7001, 180_000, None, true, (true, false)), None, "once");
        assert_eq!(cap_due(&b, 7001, 200_001, None, true, (true, false)), Some(CapNote::Wrap(200_000)), "the wrap-up still comes");
        assert_eq!(cap_due(&b, 7001, 200_001, None, true, new), Some(CapNote::Wrap(200_000)), "straight past both: only the wrap-up");
        assert_eq!(cap_due(&b, 7001, 160_000, None, true, (false, true)), None, "smaller again after a compact: nothing after the wrap-up");
        let n = early_note(&b, 7001, 150_001, 200_000);
        assert!(n.contains("board step 7.1 (Quick replies 1/5)") && n.contains("151k tokens") && n.contains("past 200k") && n.contains("Stop adding") && n.contains("run the code review"), "{n}");
    }

    #[test]
    fn resolve_and_plan_texts_agree_with_the_board_rules() {
        let b = crate::board::parse("# Board: t\nCheck: cargo test\n\n# Feature 7: Quick replies\n# Stage 1: A\n## [~] 1. One\nDo it.\nArea: X\n## [~] 2. Two\nWorktree: yes\nArea: X\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        let t = resolve_text(&b, b.step(7001).unwrap(), "C:/demo", false);
        assert!(t.starts_with("Resolve board step 7.1 (Quick replies 1/2): One\n\nDo it.") && t.contains("the dashboard runs `cargo test` itself") && t.contains("don't change its heading") && !t.contains("C:/demo"), "{t}");
        let t = resolve_text(&b, b.step(7002).unwrap(), "C:/demo", true);
        assert!(t.contains("This folder is a git worktree") && t.ends_with("The main project folder is C:/demo; its board file (BOARD.md) is there, not here."), "{t}");
        let t = resolve_text(&b, b.step(7002).unwrap(), "C:/demo", false);
        assert!(!t.contains("This folder is a git worktree") && t.contains("change its heading in BOARD.md to `## [x] 2.`") && t.contains("merge board/7002 here before you change the heading"), "its worktree is gone: {t}");
        let p = plan_text("Quick replies", true);
        assert!(p.contains("add the plan as a new `# Feature` after them, its steps numbered from 1") && !p.contains("highest step number"), "{p}");
        assert!(plan_text("Quick replies", false).ends_with("Create BOARD.md."));
    }
}
