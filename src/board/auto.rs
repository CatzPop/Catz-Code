use super::*;

/// What a step is doing, once the chat started for it is taken into account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TaskState {
    Done, Running, NeedsYou,
    /// Its chat stopped on an error that isn't the usage limit: waits for a retry.
    Failed,
    /// Its chat finished but the step was never marked done.
    Check,
    /// Its chat hit the usage limit.
    Paused,
    Ready,
    /// To do, in a stage that is still locked.
    Waiting,
}

impl TaskState {
    /// Its name in `board-auto.json` (`SavedLook`).
    pub fn key(self) -> &'static str { match self { Self::Done => "done", Self::Running => "running", Self::NeedsYou => "needsyou", Self::Failed => "failed", Self::Check => "check", Self::Paused => "paused", Self::Ready => "ready", Self::Waiting => "waiting" } }
    pub fn from_key(k: &str) -> Option<Self> { [Self::Done, Self::Running, Self::NeedsYou, Self::Failed, Self::Check, Self::Paused, Self::Ready, Self::Waiting].into_iter().find(|s| s.key() == k) }
}

/// What a restart must not forget about a board (saved in `board-auto.json` next to the queue): the last settled look, so a step that
/// became startable while the dashboard was closed or restarting still starts by itself; and the steps whose chat was seen working, so
/// one that finished meanwhile still gets its check. Sorted by step.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedLook { pub prev: Vec<(u32, TaskState)>, pub worked: Vec<u32>, pub follow: Vec<u32> }

/// How the chat started for a step is doing, as far as the board cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatState { Busy, NeedsYou, Finished, Failed, LimitHit }

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub state: TaskState,
    /// The chat started for it from the board, while the dashboard still lists it.
    pub session: Option<String>,
}

pub fn task_state(status: Status, locked: bool, chat: Option<ChatState>) -> TaskState {
    use {ChatState as C, TaskState as T};
    match (status, chat) {
        (Status::Done, _) => T::Done,
        (_, Some(C::Busy)) => T::Running,
        (_, Some(C::NeedsYou)) => T::NeedsYou,
        (Status::Working, Some(C::LimitHit)) => T::Paused,
        (Status::Working, Some(C::Failed)) => T::Failed,
        (Status::Working, Some(C::Finished)) => T::Check,
        // Marked in progress without a board chat ("do step 3" typed into some chat): nothing to judge it by.
        (Status::Working, None) => T::Running,
        // Back to "to do" (or never started): an old stopped chat doesn't count.
        (Status::Todo, _) => if locked { T::Waiting } else { T::Ready },
    }
}

// ---------- auto-advance, auto-pause, auto-continue ----------
// All of the deciding is here and pure (no clock, no files), so `--board-selftest` can run it without a chat.
// The backend calls `auto_step` once per board after each state rebuild and carries out what it returns.

/// A plan limit at this much or more holds every new board start.
pub const PAUSE_PCT: f64 = 90.0;
/// A limit-stopped chat is continued this long after the reset, so the new window is really open.
pub(super) const RESUME_GRACE_MS: f64 = 90e3;
/// Auto-advance waits until the new current stage has looked the same this long: a chat that marks its step [x] and adds the
/// "rest" stage in two edits would otherwise start the stage after it in between.
pub const ADVANCE_SETTLE_MS: f64 = 30e3;
/// How long a ready step that doesn't start by itself stands before the board offers "Resume" (a start needs a moment to show up as a chat).
pub const STUCK_MS: f64 = 60e3;
/// How long after a limit stop is first seen its reset time may still be picked up from the meters.
pub(super) const RESUME_LATE_MS: f64 = 120e3;

/// Nothing new starts: a plan limit is nearly used up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pause {
    pub pct: f64,
    /// The weekly limit (not the 5-hour one) is the one holding things up.
    pub weekly: bool,
    /// When it resets (ms). None = not known.
    pub until: Option<f64>,
}

/// `(used %, reset time)` of the 5-hour and the weekly limit; None = no reading, or it just reset.
/// With both at 90%+, the one that resets last is the one named.
pub fn pause(five_hour: Option<(f64, Option<f64>)>, weekly: Option<(f64, Option<f64>)>) -> Option<Pause> {
    [(false, five_hour), (true, weekly)].into_iter().filter_map(|(w, l)| l.filter(|l| l.0 >= PAUSE_PCT).map(|l| Pause { pct: l.0, weekly: w, until: l.1 }))
        .max_by(|a, b| a.until.unwrap_or(f64::INFINITY).total_cmp(&b.until.unwrap_or(f64::INFINITY)))
}

/// A limit at this much counts as used up (a chat was stopped by it, it isn't just near it).
pub const FULL_PCT: f64 = 99.0;

/// When a chat that just stopped on the usage limit can go on (ms): the reset of the limit that is really used up, of both the later one.
/// None used up: the 5-hour limit's when it is at `PAUSE_PCT` or more (its reading may lag; if it was the week after all, the chat stops
/// again and is looked at again). A week that is only nearly full is never waited for: that could be days for nothing.
pub fn stop_reset(five_hour: Option<(f64, Option<f64>)>, weekly: Option<(f64, Option<f64>)>) -> Option<f64> {
    [five_hour, weekly].into_iter().flatten().filter(|l| l.0 >= FULL_PCT)
        .max_by(|a, b| a.1.unwrap_or(f64::INFINITY).total_cmp(&b.1.unwrap_or(f64::INFINITY)))
        .or(five_hour.filter(|l| l.0 >= PAUSE_PCT)).and_then(|l| l.1)
}

/// Windows can hand out little more memory: `free` of `limit` bytes. The commit limit (RAM + page file), not free RAM: at its end every
/// allocation fails, and programs that can't take that die, this app too (2026-12-24).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LowMem { pub free: u64, pub limit: u64 }
impl LowMem {
    /// `was` = it was low at the last look: it stays so until a third more than the line is free, so it doesn't flip at every look.
    pub fn of(free: u64, limit: u64, was: bool) -> Option<LowMem> {
        let line = (3u64 << 30).min(limit / 100 * 6);
        (free < if was { line / 3 * 4 } else { line }).then_some(LowMem { free, limit })
    }
    /// What Windows says now. None = enough, or it can't tell.
    pub fn now(was: bool) -> Option<LowMem> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 { return None; }
        Self::of(m.ullAvailPageFile, m.ullTotalPageFile, was)
    }
    /// "less than 3 GB": whole GB, as in the snapshot's hash (`backend/state.rs`), or the shown number would lag behind.
    pub fn words(&self) -> String { format!("less than {} GB", (self.free >> 30) + 1) }
}

/// A step that starts as soon as nothing is paused.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub id: u32,
    /// Queued by auto-advance (starts with the board's saved mode/model), not by a click.
    pub auto: bool,
    pub mode: Option<String>,
    pub model: Option<String>,
    /// Queued for a 5-hour limit: not before this time (ms: its reset). None = as soon as nothing is paused.
    pub at: Option<f64>,
}

/// When a start held for this pause may go: the 5-hour limit's reset. None for the weekly limit or an unknown reset.
pub fn queue_time(pause: Option<Pause>) -> Option<f64> { pause.filter(|p| !p.weekly).and_then(|p| p.until) }

/// "Start now anyway": until when (ms) the limit pause is ignored. A pause that shows: its reset (5 hours from now if the time isn't known).
/// No pause showing (a restart, stale meters) while starts are still queued for a reset: the latest of those resets, so they go now.
/// None = nothing is waiting on a limit.
pub fn override_until<'a>(pause: Option<Pause>, held: impl IntoIterator<Item = &'a Held>, now: f64) -> Option<f64> {
    match pause {
        Some(p) => Some(p.until.unwrap_or(now + crate::usage::FIVE_HOUR_MS)),
        None => held.into_iter().filter_map(|h| h.at).filter(|at| *at > now).max_by(|a, b| a.total_cmp(b)),
    }
}

/// A limit-stopped chat that will be continued at `at`.
#[derive(Clone, Debug, PartialEq)]
pub struct Resume { pub session: String, pub seen: f64, pub at: Option<f64>, pub sent: bool }

/// What the automation remembers about one board while the dashboard runs. Only `gates` (`board-checks.json`), the queue
/// (`held` + the continue times of `resume`) and the last look (`prev`, `worked`, `follow`: `SavedLook`) are saved (`board-auto.json`),
/// and what still waits for BOARD.md (`undone`, `reopen`, `starts`: `SavedOwed`, in `board-checks.json`): the rest is rebuilt by the first look after a restart.
#[derive(Clone, Debug, Default)]
pub struct AutoMem {
    /// `prev` holds a reading from this run, or the one saved before the restart (`restore_look`).
    baseline: bool,
    /// A 5-hour pause was in effect at the last look (the edge that queues the ready steps is its start).
    paused5: bool,
    /// Every step's state at the last settled look.
    prev: std::collections::HashMap<u32, TaskState>,
    pub held: Vec<Held>,
    /// Limit-stopped steps, by step id.
    resume: std::collections::HashMap<u32, Resume>,
    /// Steps that are startable and weren't acted on yet: their ids, and when this set was first seen.
    advance: Option<(Vec<u32>, f64)>,
    /// Steps auto-advance asked to start that still read as ready (memory only): tried once; one whose start didn't take waits for Resume.
    tried: std::collections::HashSet<u32>,
    /// Ready steps that don't start by themselves, and since when (ms, memory only): see `stuck`.
    stood: std::collections::HashMap<u32, f64>,
    /// Steps whose chat was seen working and hasn't been gated since (kept over a restart: a chat that finished while the dashboard was
    /// closed is still checked; one whose check already fired isn't in it, so it isn't checked again).
    worked: std::collections::HashSet<u32>,
    /// Steps that were already [x] when their chat's current turn was first seen working: a follow-up in a finished step's chat.
    /// The reviewer leaves those alone (its last message is about something else, and a "review" would open a finished step again).
    follow: std::collections::HashSet<u32>,
    /// The stages that were finished (and their checks settled) at the last look, by `stage_key`; None before the first look of this run.
    stages_done: Option<Vec<String>>,
    /// Steps whose chat has looked finished since this time (ms), waiting out `GATE_SETTLE_MS`.
    fin: std::collections::HashMap<u32, f64>,
    /// The gate (check + fix rounds + retries) per step. Saved in `board-checks.json` by the backend.
    pub gates: std::collections::HashMap<u32, StepCheck>,
    /// Set by the backend before each look: another chat in this project is working (a failing check may be its doing).
    pub siblings_busy: bool,
    /// Set by the backend before each look (`LowMem`): starts, continues and checks with a command wait until there is memory again.
    pub low_mem: bool,
    /// Set by the backend before each look (`trust::holds_checks`): the user hasn't said yet that they trust this project's folder. So no check with a command
    /// begins (the command comes from its BOARD.md). Starts and reviews don't wait for that.
    pub untrusted: bool,
    /// Set by the backend before each look (`git::far`): the steps whose check would run in a folder (the project's, or the step's worktree) with a file that leads
    /// to another PC, which a git in the check would go to. Those checks wait too. What, for a worktree; None = the project's Git pane says it.
    pub far: std::collections::HashMap<u32, Option<crate::git::Far>>,
    /// Set by the backend before each look: the steps in whose folder nobody has looked yet for such a file (`Backend::git_far`). Their checks wait for that moment, and nothing says so.
    pub unlooked: std::collections::HashSet<u32>,
    /// Set by the backend before each look: is git off in the project folder itself? None = nobody has looked yet. The merge of a worktree step waits for that (`merges`).
    pub main_off: Option<bool>,
    /// Worktree steps that passed while git was off in the project folder: their gate is paused (`MERGE_WAITS`) until their work can be merged. Saved with the gate.
    merges: std::collections::HashMap<u32, MergeWait>,
    /// The commit of a worktree step's branch when its last check began (memory only): what that check speaks for.
    tips: std::collections::HashMap<u32, String>,
    /// Set by the backend before each look: this run of the app was started after a crash. Only such a restart counts against `RESTART_TRIES`.
    pub after_crash: bool,
    /// Steps whose check a crash cut short and that wait in the queue while checks are held (memory only): their try counts once it begins (`check_began`).
    requeued: std::collections::HashSet<u32>,
    /// Set by the backend before each look (`stop_reset`): when a chat that is stopped on the limit now may go on. Holds nothing else back.
    pub stop_reset: Option<f64>,
    /// `Checks: shared`: the one check run of this project that is under way (memory only; a restart puts its steps back in the queue).
    pub run: Option<Run>,
    run_seq: u64,
    /// `Checks: shared`: which run (its `seq`) set a step's gate to `Running`. Gone as soon as the gate is started, queued or reset
    /// again, so an old run's result never lands on a newer gate (`run_covers`).
    ran: std::collections::HashMap<u32, u64>,
    /// When the last check of a step began, or its reviewer started reading (ms, memory only): a "done" its chat said after that is one
    /// nobody has seen (`paused_again`).
    began: std::collections::HashMap<u32, f64>,
    /// When the last check of a step began (ms, memory only), also while its reviewer reads: what its chat changed after that, the check didn't see.
    checked: std::collections::HashMap<u32, f64>,
    /// Steps whose dropped result (`gate_outdated`) was a pass, with their gate's `at` then (memory only): nothing is known to be broken, so no other check waits for them.
    ahead: std::collections::HashMap<u32, f64>,
    /// Checks that run on their own (a board without `Checks: shared`), by step: the latest one started (memory only). Only its result
    /// counts, and one that was replaced or whose gate went is stopped. One whose thread hangs is given up (`reclaim_lost_solos`). (That thread
    /// can't die and leave it "running": in a release build a panic ends the whole app, and after the restart its check runs again, `restarted_again`.)
    solo: std::collections::HashMap<u32, Solo>,
    /// What the chat is told along with the last failed check's output, by step (memory only): the same again for "Fix it" or a retry.
    notes: std::collections::HashMap<u32, String>,
    /// `Checks: shared`: how long the last passing runs took (seconds, newest last, at most `PASS_KEPT`). Saved in `board-checks.json`.
    pub pass_secs: Vec<u32>,
    /// What the gate decided that couldn't be carried out yet (BOARD.md locked or malformed), by step. Saved with its gate.
    undone: std::collections::HashMap<u32, Undone>,
    /// Steps whose [x] has to come off again and couldn't yet: the next try (ms; infinite while one is under way) and the last wait. Saved with its gate.
    reopen: std::collections::HashMap<u32, (f64, f64)>,
    /// Steps whose chat was started and whose [~] couldn't be written yet. Saved in `board-checks.json`.
    starts: std::collections::HashMap<u32, StartMark>,
    /// Steps whose retry couldn't be started: the gate it was decided for (`StepCheck::at`), how often it failed and the first error (memory only: a restart counts afresh).
    start_fails: std::collections::HashMap<u32, (f64, u32, String)>,
}

/// A check that runs for one step alone.
#[derive(Clone, Debug)]
pub struct Solo { /** ms */ pub started: f64, /** seconds */ pub limit_secs: u32, /** set to stop it */ pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>, /** its command passed: nothing left to stop */ pub passed: bool, late: Late }

/// The [~] of a started step that is tried again until it is in the file.
#[derive(Clone, Copy, Debug)]
struct StartMark {
    /// The next try (ms; infinite while one is under way). Written: until when a look may still go by the board from before.
    next: f64,
    /// How long the last wait was (ms).
    wait: f64,
    written: bool,
}

/// A step that passed and whose merge waits. Neither a check that waits its turn nor an undone action: it stands for as long as its gate does (`at`), so when its chat
/// works again, or it is checked again, the wait is over and the new work goes through the gate like any other.
#[derive(Clone, Debug)]
struct MergeWait { /** the commit that was checked; empty = not known, so it is checked again first */ commit: String, at: f64, /** the next try once git is on (ms; infinite while one is under way) */ next: f64 }

/// What the gate still owes one step because BOARD.md couldn't be read or written, or its merge has to wait.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Owed {
    /// The action to carry out, and whether the step's worktree is merged already.
    pub action: Option<(crate::gate::Action, bool)>,
    /// Its [x] has to come off.
    pub reopen: bool,
    /// It passed and waits for its merge: the commit that was checked (`MergeWait`).
    pub merge: Option<String>,
}

/// All that waits for BOARD.md on one board, to save: per step with a gate, and the started steps that still read [ ] (both sorted).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedOwed { pub gates: Vec<(u32, Owed)>, pub starts: Vec<u32> }

/// An action of the gate that is tried again until it works, for as long as its gate stands as it did (`at`).
#[derive(Clone, Debug)]
struct Undone {
    action: crate::gate::Action,
    /// The step's worktree is merged already: only the tick is left (a second merge would trip over a main tree that others changed since).
    merged: bool,
    /// `StepCheck::at` of the gate that decided it.
    at: f64,
    /// The next try (ms); infinite while one is under way.
    next: f64,
    /// How long the last wait was (ms).
    wait: f64,
}

/// The first wait before an undone action is tried again; it doubles up to `UNDONE_MAX_MS`.
pub const UNDONE_MS: f64 = 5e3;
pub const UNDONE_MAX_MS: f64 = 60e3;
/// How often the start of a retry is tried (5, 10 and 20 s apart) before its step is paused for the user.
pub const START_TRIES: u32 = 4;

/// A shared check run under way: one command, run once, standing for every step in `steps`.
#[derive(Clone, Debug)]
pub struct Run {
    /// Tells this run from the next one (the slot is only freed by the run that holds it).
    pub seq: u64,
    /// The steps it stands for, each with the time its check was asked for (ms).
    pub steps: Vec<(u32, f64)>,
    pub command: String,
    /// When the command was started (ms).
    pub started: f64,
    /// How long it may run (seconds).
    pub limit_secs: u32,
    /// Set to stop it ("Stop check").
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Its command has returned and failed; the run keeps the slot until its steps are decided, but is no longer "running" to the user.
    pub over: bool,
    /// The user was told it runs longer than usual.
    pub warned: bool,
    pub late: Late,
}

/// How long a check is past its limit, as far as the looks saw it: a gap between two of them counts for `LOOK_GAP_MS` at most, for the PC may
/// have slept, and its thread with it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Late { ms: f64, last: Option<f64>, /** its thread is through: the result waits for the job worker, which may be busy for long */ told: bool }
const LOOK_GAP_MS: f64 = 30e3;
impl Late {
    /// A look: true = it is past its limit for longer than its thread needs to stop it and decide (`LOST_GRACE_SECS`).
    fn lost(&mut self, started: f64, limit_secs: u32, now: f64) -> bool {
        if self.told || now - started <= limit_secs as f64 * 1000.0 { (self.ms, self.last) = (0.0, None); return false; }
        self.ms += self.last.map_or(0.0, |l| (now - l).clamp(0.0, LOOK_GAP_MS));
        self.last = Some(now);
        self.ms > LOST_GRACE_SECS as f64 * 1000.0
    }
}

/// How long after a fix prompt went out (or a retry was started) its chat is given to show up as working.
pub const FIX_START_MS: f64 = 30e3;
/// How many passing run times are kept per project.
pub const PASS_KEPT: usize = 5;
/// Why a check that a restart cut short is paused (`board-checks.json` is read without the board, so the pause is the same for every
/// board; such a step goes on by itself at the first look: `requeue_restarted`, `AutoMem::restarted_again`).
pub const RESTARTED: &str = "the dashboard restarted while this was waiting";
/// A step that is [x] goes on after a restart (`AutoMem::restarted_again`) when its check was cut short less than this long ago.
pub const RESTART_DONE_MS: f64 = 24.0 * 3600e3;
/// How often a check that was cut short starts again by itself after a crash before it has given a result; then it waits for the user.
/// (The user's own restarts don't count: a long check may see many.)
pub const RESTART_TRIES: u32 = 2;
/// Why the steps of a run the user stopped are paused.
pub const STOPPED: &str = "you stopped its check; use \"Re-run check\" to run it again";
/// A check that never gave a result (`AutoMem::reclaim_lost_run`, `reclaim_lost_solos`).
pub const LOST: &str = "its check never reported back; use \"Re-run check\" to run it again";
/// It passed in its worktree while git was off in the project folder, or the Git pane at work there (`AutoMem::merge_wait`). (Not "merging": `worktree_merge` reads that as a failed merge.)
pub const MERGE_WAITS: &str = "it passed, but git is off or busy in the project folder (its Git pane says why); its work goes into the main tree by itself after that";
/// Its chat stopped early at a fix, and nothing goes on by itself (`gate_look`).
pub const CHAT_ENDED: &str = "its chat stopped early, so nothing was checked again; tell the chat to go on, or use \"Re-run check\"";
/// How long past its time limit a check may take before it counts as lost (seconds).
pub const LOST_GRACE_SECS: u64 = 600;

impl AutoMem {
    pub fn hold(&mut self, h: Held) { if !self.held.iter().any(|x| x.id == h.id) { self.held.push(h); } }
    /// Steps whose limit-stopped chat will be continued by itself, and about when.
    pub fn resume_at(&self) -> std::collections::HashMap<u32, f64> { self.resume.iter().filter(|(_, r)| !r.sent).filter_map(|(id, r)| r.at.map(|t| (*id, t))).collect() }
    /// What survives a restart: the held starts, and the limit-stopped chats that have a continue time (sorted by step). One that was sent is not kept.
    pub fn saved_queue(&self) -> (Vec<Held>, Vec<(u32, Resume)>) {
        let mut r: Vec<(u32, Resume)> = self.resume.iter().filter(|(_, r)| !r.sent && r.at.is_some()).map(|(id, r)| (*id, r.clone())).collect();
        r.sort_by_key(|x| x.0);
        (self.held.clone(), r)
    }
    /// Put a saved queue back (loaded from `board-auto.json`). The first look drops what no longer fits the board.
    pub fn restore_queue(&mut self, held: Vec<Held>, resume: Vec<(u32, Resume)>) {
        for h in held { self.hold(h); }
        for (id, r) in resume { self.resume.entry(id).or_insert(r); }
    }
    /// The last look, to save (empty before this run's first look).
    pub fn saved_look(&self) -> SavedLook {
        let sorted = |s: &std::collections::HashSet<u32>| { let mut v: Vec<u32> = s.iter().copied().collect(); v.sort(); v };
        let mut prev: Vec<(u32, TaskState)> = if self.baseline { self.prev.iter().map(|(id, t)| (*id, *t)).collect() } else { vec![] };
        prev.sort_by_key(|x| x.0);
        SavedLook { prev, worked: sorted(&self.worked), follow: sorted(&self.follow) }
    }
    /// Put the last look back (loaded from `board-auto.json`): the first look after the restart then compares with it as with any
    /// other look, instead of only recording. A 5-hour pause showing at that look counts as already seen (it queued its steps before).
    pub fn restore_look(&mut self, l: SavedLook) {
        if !l.prev.is_empty() { self.prev = l.prev.into_iter().collect(); self.baseline = true; self.paused5 = true; }
        self.worked.extend(l.worked);
        self.follow.extend(l.follow);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AutoAct { Start(Vec<Held>), Continue(u32) }

/// One look at a board. `auto` = its auto-advance toggle; `pause` = what the limits say; `overridden` = "Start now anyway" was pressed.
/// - Auto-advance starts every ready step that has no chat once the board has looked the same for `ADVANCE_SETTLE_MS` (also the ones that
///   were ready before the toggle went on or the dashboard restarted), but none that waits on a check still being decided (`waits_on_check`). The first look of a run just records where the board is.
/// - Held steps (auto-advance, or a start clicked while paused) are returned once, when nothing is paused.
/// - While memory is low (`AutoMem::low_mem`) nothing is started or continued, also not with `overridden`: that is about the limit.
/// - A limit-stopped chat is continued once, after the reset that was showing when it stopped (`AutoMem::stop_reset`); a stop with no such
///   reset waits for the user.
pub fn auto_step(mem: &mut AutoMem, b: &Board, tasks: &std::collections::HashMap<u32, Task>, auto: bool, pause: Option<Pause>, overridden: bool, now: f64) -> Vec<AutoAct> {
    use TaskState as T;
    if !b.errors.is_empty() { return vec![]; }
    let state = |id: u32| tasks.get(&id).map(|t| t.state);
    let now_state: std::collections::HashMap<u32, TaskState> = b.steps.iter().filter_map(|x| state(x.id).map(|t| (x.id, t))).collect();
    let mut settled = true;
    // A step that waits on a check isn't in the startable set, so the set changes and the settle time starts over once the check is through.
    let (deciding, unsettled) = (mem.deciding(), mem.unsettled());
    let by_check = |id: u32| unsettled.iter().any(|g| waits_on_check(b, id, *g));
    let sorted_out = |i: usize| sorted_out(b, tasks, &deciding, i);
    // A tried step that started (or got locked again) is forgotten: if it is ever ready with no chat again, it may be started again.
    // Switching the toggle off and on again tries them all once more.
    mem.tried.retain(|id| auto && now_state.get(id) == Some(&T::Ready));
    if mem.baseline && auto {
        // Startable: to do with every need done and no chat yet (a step whose chat stopped while it was still [ ] is the user's to look at),
        // not queued or tried already, not waiting on a check, and not in a stage with something for the user to sort out first (it is
        // picked up as soon as that is sorted out).
        let cand: Vec<u32> = b.steps.iter().map(|x| x.id).filter(|id| tasks.get(id).is_some_and(|t| t.state == T::Ready && t.session.is_none())
            && !mem.tried.contains(id) && !mem.held.iter().any(|h| h.id == *id)
            && !by_check(*id) && b.stage_of(*id).is_some_and(sorted_out)).collect();
        if !cand.is_empty() {
            // Same set as last look? Else the settle time starts over.
            let since = match &mem.advance { Some((ids, t)) if *ids == cand => *t, _ => { mem.advance = Some((cand.clone(), now)); now } };
            if now - since < ADVANCE_SETTLE_MS { settled = false; }
            else {
                for id in cand { mem.tried.insert(id); mem.hold(Held { id, auto: true, mode: None, model: None, at: queue_time(pause) }); }
            }
        }
    }
    // The 5-hour limit just paused the board: what is ready now waits for the reset (not on the first look after a start, which only records).
    let five = pause.is_some_and(|p| !p.weekly && p.until.is_some());
    if !five { mem.paused5 = false; }
    else if !mem.paused5 {
        mem.paused5 = true;
        if mem.baseline && auto && !overridden && let Some(cur) = b.current_stage().filter(|i| sorted_out(*i)) {
            // (One that waits on a check is queued by the advance above once that check is through.)
            for &id in &b.stages[cur].steps { if state(id) == Some(T::Ready) && !by_check(id) { mem.hold(Held { id, auto: true, mode: None, model: None, at: queue_time(pause) }); } }
        }
    }
    if settled { mem.prev = now_state; mem.advance = None; }
    mem.baseline = true;
    // An auto-held step that got locked again meanwhile (an earlier step reopened, a stage inserted before it, a step took its files) waits its turn.
    mem.held.retain(|h| matches!(state(h.id), Some(T::Ready | T::Waiting)) && (auto || !h.auto) && (!h.auto || state(h.id) != Some(T::Waiting)));
    let mut acts = vec![];
    // Taken out before they are started: the board file lags a moment behind the chats.
    // A start queued for a reset also waits for its time: a reading that went stale or missing (a restart) doesn't release it early.
    let low = mem.low_mem;
    let due = |h: &Held| !low && (overridden || (pause.is_none() && h.at.is_none_or(|at| now >= at)));
    if mem.held.iter().any(due) { let (go, keep) = std::mem::take(&mut mem.held).into_iter().partition(|h| due(h)); mem.held = keep; acts.push(AutoAct::Start(go)); }
    mem.resume.retain(|id, r| tasks.get(id).is_some_and(|t| t.state == T::Paused && t.session.as_deref() == Some(r.session.as_str())));
    let mut stopped: Vec<(u32, &str)> = tasks.iter().filter(|(_, t)| t.state == T::Paused).filter_map(|(id, t)| t.session.as_deref().map(|s| (*id, s))).collect();
    stopped.sort();
    let reset = mem.stop_reset.or(pause.and_then(|p| p.until));
    for (id, session) in stopped {
        let r = mem.resume.entry(id).or_insert_with(|| Resume { session: session.to_string(), seen: now, at: None, sent: false });
        if r.at.is_none() && !r.sent && now - r.seen <= RESUME_LATE_MS { r.at = reset; }
        // "Start now anyway" doesn't hurry these: a chat sent back into a full limit just stops again.
        if !r.sent && !low && pause.is_none() && r.at.is_some_and(|at| now >= at + RESUME_GRACE_MS) { r.sent = true; acts.push(AutoAct::Continue(id)); }
    }
    acts
}

impl AutoMem {
    /// The steps whose check is still being decided: each may yet be reopened, so what depends on it doesn't start (`waits_on_check`).
    fn deciding(&self) -> Vec<u32> { self.gates.iter().filter(|(_, g)| matches!(g.phase, CheckPhase::Running | CheckPhase::Queued | CheckPhase::Reviewing | CheckPhase::Waiting)).map(|(id, _)| *id).chain(self.merges.keys().copied().filter(|id| self.merge_stands(*id))).collect() }
    /// So does one the gate isn't through with because BOARD.md couldn't be written: its [x] still has to come off, or its worktree to be merged.
    fn unsettled(&self) -> Vec<u32> { self.deciding().into_iter().chain(self.undone.keys().copied()).chain(self.reopen.keys().copied()).collect() }
    /// The ready steps that wait for the user's "Resume", in board order: for `STUCK_MS` nothing has been about to start them. One that settles, is queued or
    /// waits on a check starts by itself. What is left: a start that didn't take, an old chat that stopped, a stage with a failed or to-check step.
    /// Asked after each `auto_step` of a board that runs by itself.
    pub fn stuck(&mut self, b: &Board, tasks: &std::collections::HashMap<u32, Task>, now: f64) -> Vec<u32> {
        let (deciding, unsettled) = (self.deciding(), self.unsettled());
        let stands: Vec<u32> = b.steps.iter().map(|x| x.id).filter(|id| tasks.get(id).is_some_and(|t| t.state == TaskState::Ready
            && (t.session.is_some() || self.tried.contains(id) || !b.stage_of(*id).is_some_and(|i| sorted_out(b, tasks, &deciding, i))))
            && !self.held.iter().any(|h| h.id == *id)).collect();
        self.stood.retain(|id, _| stands.contains(id));
        for id in &stands { self.stood.entry(*id).or_insert(now); }
        // (A check only hides it, its time runs on: on a busy board one check follows the other.)
        stands.into_iter().filter(|id| now - self.stood[id] >= STUCK_MS && !unsettled.iter().any(|g| waits_on_check(b, *id, *g))).collect()
    }
}

/// A failed or to-check task in stage `i` is the user's to sort out before the rest of the stage starts; one whose check is still being decided isn't.
fn sorted_out(b: &Board, tasks: &std::collections::HashMap<u32, Task>, deciding: &[u32], i: usize) -> bool {
    !b.stages[i].steps.iter().any(|o| match tasks.get(o).map(|t| t.state) { Some(TaskState::Failed) => true, Some(TaskState::Check) => !deciding.contains(o), _ => false })
}

/// Step `id` may not start while the check of step `g` is still being decided: `g` is the step itself, one it needs, one it shares files
/// with (as in `Board::holders_with`: an unknown list shares every file, two unknown lists go by the stages), or one of an earlier stage.
fn waits_on_check(b: &Board, id: u32, g: u32) -> bool {
    let (Some(x), Some(y)) = (b.step(id), b.step(g)) else { return false };
    id == g || b.needs(id).contains(&g) || b.stage_of(g) < b.stage_of(id)
        || (x.files.is_some() || y.files.is_some()) && overlap(x.files.as_deref(), y.files.as_deref()).is_some()
}

/// What names a stage in the notes kept about it: its step ids. A stage that gets another step is another stage.
pub fn stage_key(b: &Board, i: usize) -> String { b.stages.get(i).map(|s| s.steps.iter().map(|id| id.to_string()).collect::<Vec<_>>().join("-")).unwrap_or_default() }

impl AutoMem {
    /// Stages (indexes) that became finished since the last look: every step [x] and no check, review, fix or merge still to come on any of them.
    /// The first look of a run only records where the board is, so a restart reports nothing for stages that were finished long ago.
    /// A stage of one step is left out: its step's own note says it all (and a board of one-step stages would get a note per step).
    pub fn newly_done(&mut self, b: &Board) -> Vec<usize> {
        if !b.errors.is_empty() { return vec![]; }
        let settled = |i: usize| b.stages[i].steps.iter().all(|id| !self.merge_stands(*id) && !self.gates.get(id).is_some_and(|g| !matches!(g.phase, CheckPhase::Passed | CheckPhase::Paused(_))));
        let now: Vec<(usize, String)> = (0..b.stages.len()).filter(|&i| b.stages[i].steps.len() >= 2 && b.stage_done(i) && settled(i)).map(|i| (i, stage_key(b, i))).collect();
        let out = match &self.stages_done { None => vec![], Some(prev) => now.iter().filter(|(_, k)| !prev.contains(k)).map(|(i, _)| *i).collect() };
        self.stages_done = Some(now.into_iter().map(|x| x.1).collect());
        out
    }
}

// ---------- the gate: what happens when a step's chat finishes ----------
// `gate_look` finds the chats that just finished (pure); the backend runs the check (`gate::run`) and asks `AutoMem::gate_decide`
// (`gate::decide` plus the bookkeeping) what to do with the result.

/// A chat must look finished this long before its check runs (a turn that ends and starts again at once isn't "finished").
pub const GATE_SETTLE_MS: f64 = 10e3;

#[derive(Clone, Debug, PartialEq)]
pub enum CheckPhase {
    /// The check is running.
    Running,
    /// The check waits its turn. `Checks: shared`: one run at a time per project; the next run stands for every step waiting with its command.
    /// Any other board: only while memory is low or git is off in the folder it runs in, and until the checks held for that are through (`AutoMem::next_solo`).
    Queued,
    /// The check passed (or there is none) and the reviewer is reading how the chat ended.
    Reviewing,
    /// The check failed and the fix prompt went to the step's chat.
    Fixing,
    /// The step was started again, one level up, or its chat was told to carry on after an API error (`Attempt::resumes` > 0).
    Retrying,
    /// The failure points outside the step's files: waits for the other chats in the project, then checks again.
    Waiting,
    Passed,
    /// Automation stopped on this step for the user (why).
    Paused(String),
}

impl CheckPhase {
    /// The dashboard still has the step in hand (its check waits or runs, the reviewer reads it, a fix or retry is on it).
    pub fn pending(&self) -> bool { matches!(self, CheckPhase::Queued | CheckPhase::Running | CheckPhase::Reviewing | CheckPhase::Fixing | CheckPhase::Retrying | CheckPhase::Waiting) }
}

/// A step whose chat finished (`TaskState::Check`) while its check or review is still under way: it waits on the dashboard, not the user,
/// so the board doesn't count it as needing the user or offer "Resolve" or "Carry on" on it (a tap there started duplicate chats).
pub fn check_pending(state: TaskState, check: Option<&StepCheck>) -> bool { state == TaskState::Check && check.is_some_and(|c| c.phase.pending()) }

/// The step passed in its worktree and waits for git to be on in the project folder; its merge goes on by itself then (`AutoMem::merge_wait`). Nothing to
/// resolve or run again. (Not with its `Worktree:` line taken out meanwhile: a chat may take it over then, `Backend::board_resolve`.)
pub fn merge_waits(step: Option<&Step>, check: Option<&StepCheck>) -> bool {
    step.is_some_and(|s| s.worktree) && check.is_some_and(|c| matches!(&c.phase, CheckPhase::Paused(w) if w == MERGE_WAITS))
}

/// How a step in the state `shown` (`shown_state`) is drawn: it waits on the dashboard, not the user. `check_pending`, or its merge waits.
pub fn waits_on_dashboard(shown: TaskState, step: Option<&Step>, check: Option<&StepCheck>) -> bool {
    check_pending(shown, check) || shown == TaskState::Check && merge_waits(step, check)
}

/// The state a step is shown in (PC board and phone). A [~] step without a chat counts as running, but when the board stopped on it
/// (its check is paused, its retry didn't start) nobody works on it: it is shown as waiting for the user. Display only: the automation
/// goes by `Task::state`.
pub fn shown_state(task: &Task, check: Option<&StepCheck>) -> TaskState {
    if task.state == TaskState::Running && task.session.is_none() && check.is_some_and(|c| matches!(c.phase, CheckPhase::Paused(_))) { TaskState::Check } else { task.state }
}

impl StepCheck {
    /// Its chat is at work with no failed check behind it (`AutoMem::gate_outdated` dropped the result): the check runs again when the chat is done.
    pub fn runs_again(&self) -> bool { self.phase == CheckPhase::Fixing && self.result.is_none() }
}

/// Where a step stands with its check. `attempt` = the effort/model of the current try and the fix rounds used on it.
#[derive(Clone, Debug, PartialEq)]
pub struct StepCheck {
    pub phase: CheckPhase,
    pub attempt: crate::gate::Attempt,
    /// How many times the step was started again one level up.
    pub retries: u32,
    pub command: String,
    /// The latest check that ran (its output tail and the files it names).
    pub result: Option<crate::gate::CheckResult>,
    /// When the phase last changed (ms).
    pub at: f64,
}

/// A chat that just finished (or just stopped early) and what to do about it.
#[derive(Clone, Debug, PartialEq)]
pub enum GateAct {
    /// Run this step's check, then `AutoMem::gate_decide`.
    Check { id: u32, command: String },
    /// The chat stopped early: `AutoMem::gate_decide` with the end its transcript tells (`End::of_failed`; no check runs).
    Stopped(u32),
}

impl GateAct {
    pub fn id(&self) -> u32 { match self { GateAct::Check { id, .. } | GateAct::Stopped(id) => *id } }
}

/// What `gate_decide` needs to know about the step beyond the check's result.
pub struct GateCtx<'a> {
    /// Effort and model the step's chat runs with (the first attempt starts from these).
    pub effort: Option<&'a str>,
    pub model: Option<&'a str>,
    /// The step's `Files:` (None = unknown).
    pub files: Option<&'a [String]>,
    pub command: &'a str,
}

impl AutoMem {
    fn gate_entry(&mut self, id: u32, ctx: &GateCtx, now: f64) -> &mut StepCheck {
        self.gates.entry(id).or_insert_with(|| StepCheck { phase: CheckPhase::Running, attempt: crate::gate::Attempt::new(ctx.effort, ctx.model), retries: 0, command: ctx.command.to_string(), result: None, at: now })
    }
    /// The backend is about to run the check of step `id`. A step that passed before starts over.
    pub fn gate_begin(&mut self, id: u32, ctx: &GateCtx, now: f64) {
        if self.gates.get(&id).is_some_and(|g| g.phase == CheckPhase::Passed) { self.gates.remove(&id); }
        self.ran.remove(&id);
        let g = self.gate_entry(id, ctx, now);
        g.phase = CheckPhase::Running; g.command = ctx.command.to_string(); g.at = now;
        self.check_began(id, now);
    }
    /// The check of step `id` begins now: its result speaks for what is there now. One that had to wait after a crash uses up its try now.
    pub fn check_began(&mut self, id: u32, now: f64) {
        self.began.insert(id, now);
        self.checked.insert(id, now);
        self.tips.remove(&id);
        if self.requeued.remove(&id) && let Some(g) = self.gates.get_mut(&id) { g.attempt.restarts += 1; }
    }
    /// The user asked for step `id`'s check: it has its fix rounds and its tries after a crash again.
    pub fn tries_back(&mut self, id: u32) {
        self.requeued.remove(&id);
        if let Some(g) = self.gates.get_mut(&id) { g.attempt.fixes = 0; g.attempt.reruns = 0; g.attempt.restarts = 0; }
    }
    /// When the check of step `id` that runs now (or ran last) began (ms). None = not known.
    pub fn checked_from(&self, id: u32) -> Option<f64> { self.checked.get(&id).copied() }
    /// Step `id`'s chat changed something since its check began, so the result says nothing about the step as it is now: no fix round, ask or
    /// tick comes of it, and the check runs again after the chat's next finish, also when that is over already (`gate_look` drops a finish
    /// it sees while the check still runs). Until then it stands as a step whose chat is at a fix, but with no result, an older one neither (`StepCheck::runs_again`). `passed` = that result was a pass.
    pub fn gate_outdated(&mut self, id: u32, passed: bool, now: f64) {
        let Some(g) = self.gates.get_mut(&id) else { return };
        g.phase = CheckPhase::Fixing;
        g.result = None;
        g.attempt.resumes = 0; // (the turn that was checked got to its end)
        g.at = now;
        if passed { self.ahead.insert(id, now); } else { self.ahead.remove(&id); }
        self.ran.remove(&id);
        self.worked.insert(id);
    }
    /// The check finished (`result`), or the chat stopped early (`End::StoppedEarly`, no result): what to do next. Records it.
    pub fn gate_decide(&mut self, id: u32, end: crate::gate::End, result: Option<crate::gate::CheckResult>, ctx: &GateCtx, now: f64) -> crate::gate::Action { self.gate_decide_v(id, end, result, None, None, ctx, now) }
    /// The reviewer is being asked about step `id` (its check just passed). Only a gate that is still running moves on to it.
    pub fn gate_reviewing(&mut self, id: u32, now: f64) -> bool {
        match self.gates.get_mut(&id).filter(|g| g.phase == CheckPhase::Running) { Some(g) => { g.phase = CheckPhase::Reviewing; g.at = now; self.began.insert(id, now); true } None => false }
    }
    /// The turn that just ended in step `id`'s chat was a follow-up in a step that was already done: not the reviewer's to judge.
    pub fn follow_up(&self, id: u32) -> bool { self.follow.contains(&id) }
    /// Step `id` was through before this: what its chat does from now on is a follow-up.
    pub fn was_through(&mut self, id: u32) { self.follow.insert(id); }
    /// `gate_decide` with the reviewer's word on a passed check (`verdict`) or the triage of a failed one (`triage`); None = not asked.
    #[allow(clippy::too_many_arguments)]
    pub fn gate_decide_v(&mut self, id: u32, end: crate::gate::End, result: Option<crate::gate::CheckResult>, verdict: Option<&crate::gate::Verdict>, triage: Option<&crate::gate::Triage>, ctx: &GateCtx, now: f64) -> crate::gate::Action {
        use crate::gate::Action;
        let siblings_busy = self.siblings_busy;
        let g = self.gate_entry(id, ctx, now);
        // Its turn got to the end: an API error after this is the first in a row again.
        if end == crate::gate::End::Finished { g.attempt.resumes = 0; }
        let act = crate::gate::decide(&crate::gate::Input { end, result: result.as_ref(), attempt: &g.attempt, files: ctx.files, siblings_busy, command: ctx.command, verdict, triage });
        if result.is_some() { g.result = result; g.attempt.restarts = 0; }
        g.attempt.apply(&act);
        g.command = ctx.command.to_string();
        g.at = now;
        g.phase = match &act {
            Action::Done => CheckPhase::Passed,
            Action::Fix { .. } | Action::Ask { .. } => CheckPhase::Fixing,
            Action::WaitForSiblings => CheckPhase::Waiting,
            Action::Recheck => CheckPhase::Running,
            Action::Retry { .. } => { g.retries += 1; CheckPhase::Retrying }
            Action::Resume => CheckPhase::Retrying,
            Action::Pause { reason } => CheckPhase::Paused(reason.clone()),
        };
        if act == Action::Recheck { self.check_began(id, now); }
        act
    }
    /// Step `id`'s check is wanted; it waits its turn (`next_run`, `next_solo`). A step that passed before starts over; one whose
    /// check is running or being reviewed right now is left alone.
    pub fn gate_queue(&mut self, id: u32, ctx: &GateCtx, now: f64) {
        if self.gates.get(&id).is_some_and(|g| g.phase == CheckPhase::Passed) { self.gates.remove(&id); }
        if self.gates.get(&id).is_some_and(|g| matches!(g.phase, CheckPhase::Running | CheckPhase::Reviewing)) { return; }
        // A step that waited for another step's fix keeps the time of the failed run: the step that just fixed is the one that "finished last".
        let waited = self.gates.get(&id).filter(|g| g.phase == CheckPhase::Waiting).map(|g| g.at);
        self.ran.remove(&id);
        let g = self.gate_entry(id, ctx, now);
        g.phase = CheckPhase::Queued; g.command = ctx.command.to_string(); g.at = waited.unwrap_or(now);
    }
    /// Step `id`'s check runs again as it is (the gate said so): back in the queue, whatever it was doing.
    pub fn gate_requeue(&mut self, id: u32, now: f64) { self.ran.remove(&id); if let Some(g) = self.gates.get_mut(&id) { g.phase = CheckPhase::Queued; g.at = now; } }
    /// Git is off in the folder where step `id`'s check runs (`untrusted`, `far`), or may be.
    fn folder_off(&self, id: u32) -> bool { self.untrusted || self.far.contains_key(&id) || self.unlooked.contains(&id) }
    /// The check of step `id` that has just begun speaks for this commit of its branch.
    pub fn check_tip(&mut self, id: u32, commit: String) { self.tips.insert(id, commit); }
    /// Step `id` passed in its worktree, but git is off or busy in the project folder, so it can't be merged now. True = it waits from now on (tell the user); false = it did already, or its gate is gone.
    pub fn merge_wait(&mut self, id: u32, now: f64) -> bool {
        if self.merge_stands(id) { return false; }
        let Some(g) = self.gates.get_mut(&id) else { return false };
        // (No result: a chat that works on now is at new work, not at a reviewer's doubt, `runs_again`.)
        g.phase = CheckPhase::Paused(MERGE_WAITS.into()); g.at = now; g.result = None;
        self.merges.insert(id, MergeWait { commit: self.tips.remove(&id).unwrap_or_default(), at: now, next: 0.0 });
        true
    }
    pub fn merge_stands(&self, id: u32) -> bool { self.merges.get(&id).is_some_and(|w| self.gates.get(&id).is_some_and(|g| g.at == w.at)) }
    /// Step `id`'s merge can go, and its branch is at `tip` now. True = that is the commit that was checked: it counts as passed again, and nothing waits. False = it has to be checked again.
    pub fn merge_go(&mut self, id: u32, tip: Option<&str>) -> bool {
        let same = self.merges.remove(&id).is_some_and(|w| tip.is_some_and(|t| !t.is_empty() && t == w.commit));
        if same && let Some(g) = self.gates.get_mut(&id) { g.phase = CheckPhase::Passed; }
        same
    }
    /// A try is over: the next one, if it still waits (BOARD.md was locked, git went off again), comes a moment later.
    pub fn merge_tried(&mut self, id: u32, now: f64) { if let Some(w) = self.merges.get_mut(&id) { w.next = now + UNDONE_MS; } }
    /// The merges to try now, each handed out once: git is on in the project folder as far as the last look goes, and the step's chat isn't at work.
    /// Forgotten: one whose gate moved on, whose step is gone or back on "to do" (its gate goes too).
    pub fn merges_due(&mut self, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, now: f64) -> Vec<u32> {
        if !b.errors.is_empty() { return vec![]; }
        for id in self.merges.keys().copied().collect::<Vec<_>>() {
            let stands = self.merge_stands(id);
            if stands && b.step(id).is_some_and(|s| s.status != Status::Todo) { continue; }
            self.merges.remove(&id);
            if stands { self.gates.remove(&id); }
        }
        if self.untrusted || self.main_off != Some(false) { return vec![]; }
        let mut due: Vec<u32> = self.merges.iter_mut().filter(|(id, w)| now >= w.next && !matches!(chats.get(id), Some(ChatState::Busy | ChatState::NeedsYou))).map(|(id, w)| { w.next = f64::INFINITY; *id }).collect();
        due.sort();
        due
    }
    /// Step `id`'s check doesn't begin now if it has a command: memory is low, or git is off in its folder.
    fn check_held(&self, id: u32) -> bool { self.low_mem || self.folder_off(id) }
    /// A check of step `id` may be wanted soon, or waits or runs: its chat is at work or has just finished, or a restart cut its check short. (Its folder is kept looked at then.)
    pub fn under_way(&self, id: u32) -> bool {
        self.worked.contains(&id) || self.fin.contains_key(&id) || self.gates.get(&id).is_some_and(|g| g.phase.pending() || matches!(&g.phase, CheckPhase::Paused(w) if w == RESTARTED))
    }
    /// The steps whose check, or merge, waits for the user to do something about their folder, and why (`far`).
    pub fn git_waits(&self) -> std::collections::BTreeMap<u32, Option<crate::git::Far>> {
        let held = self.merges.keys().filter(|id| (self.untrusted || self.main_off == Some(true)) && self.merge_stands(**id)).map(|id| (*id, None));
        self.gates.iter().filter(|(id, g)| g.phase == CheckPhase::Queued && (self.untrusted || self.far.contains_key(id))).map(|(id, _)| (*id, self.far.get(id).cloned().flatten())).chain(held).collect()
    }
    /// A board without `Checks: shared`: step `id`'s check, one with a command, has to wait its turn. While it is held (`check_held`), and after that until the checks
    /// held for memory are through: all at once they would fill it again. One that waits for its own folder holds up no other.
    pub fn solo_waits(&self, id: u32) -> bool { self.check_held(id) || self.gates.iter().any(|(i, g)| g.phase == CheckPhase::Queued && !self.folder_off(*i)) }
    /// A board without `Checks: shared` (or a check with no command: a review, a merge): step `id`'s check is wanted. True = it begins now, false = it waits its turn (`next_solo`).
    pub fn solo_ask(&mut self, id: u32, ctx: &GateCtx, now: f64) -> bool {
        let waits = !ctx.command.trim().is_empty() && self.solo_waits(id);
        if waits { self.gate_queue(id, ctx, now); } else { self.gate_begin(id, ctx, now); }
        !waits
    }
    /// A board without `Checks: shared`: the waiting check that begins now, with the command the board has for it now: the one that has
    /// waited longest, one at a time, and none that is held (`check_held`). (Also what is left in the queue when that line is taken out.)
    /// Not for a step whose chat is at work again (it had time for that while the check waited): its turn comes when the chat is through.
    pub fn next_solo(&mut self, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, now: f64) -> Option<(u32, String)> {
        if !b.errors.is_empty() || self.gates.values().any(|g| g.phase == CheckPhase::Running && !g.command.trim().is_empty()) { return None; }
        let (id, _, command) = self.gates.iter().filter(|(id, g)| g.phase == CheckPhase::Queued && !self.check_held(**id) && !matches!(chats.get(id), Some(ChatState::Busy | ChatState::NeedsYou))).filter_map(|(id, g)| Some((*id, g.at, b.check_for(*id)?.to_string())))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))?;
        let g = self.gates.get_mut(&id)?;
        g.phase = CheckPhase::Running; g.command = command.clone(); g.at = now;
        self.check_began(id, now);
        Some((id, command))
    }
    /// `Checks: shared`: a step other than `except` got a failed check to fix (or was started again) and its check will be asked for
    /// again: its chat is working, waits for the user or the limit, has just finished (the look hasn't asked for its check yet), or
    /// the fix went out less than `FIX_START_MS` ago. A step that waits for it must not be checked before it: it would get a run of
    /// its own on the unfixed tree, and the failure with it.
    pub fn fix_under_way(&self, except: Option<u32>, chats: &std::collections::HashMap<u32, ChatState>, now: f64) -> bool {
        self.gates.keys().any(|id| Some(*id) != except && self.fixing(*id, chats, now))
    }
    /// Step `id` is at a fix (or a retry, also one that still waits for its next try to start) whose check will be asked for again (see `fix_under_way`).
    fn fixing(&self, id: u32, chats: &std::collections::HashMap<u32, ChatState>, now: f64) -> bool {
        self.gates.get(&id).is_some_and(|g| matches!(g.phase, CheckPhase::Fixing | CheckPhase::Retrying) && self.ahead.get(&id) != Some(&g.at)
            && (now - g.at < FIX_START_MS || self.retry_waits(id) || match chats.get(&id) {
                Some(ChatState::Busy | ChatState::NeedsYou | ChatState::LimitHit) => true,
                // Just finished: the look asks for its check once it has settled. (A chat that is no longer listed asks for nothing.)
                Some(ChatState::Finished | ChatState::Failed) => self.worked.contains(&id) || self.fin.contains_key(&id),
                None => false,
            }))
    }
    /// The steps that are at a fix in the project folder itself (not in a worktree of their own), lowest first: while there is one, no
    /// check runs in that folder (`next_run_when_clear`).
    pub fn fixing_main(&self, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, now: f64) -> Vec<u32> {
        let mut v: Vec<u32> = self.gates.keys().copied().filter(|id| b.step(*id).is_some_and(|s| !s.worktree) && self.fixing(*id, chats, now)).collect();
        v.sort();
        v
    }
    /// Gates that have nothing left to wait for because their step was set back to "to do": one that waits its turn,
    /// and one a restart cut short. They go (a later start of the step begins afresh).
    pub fn drop_reset(&mut self, b: &Board) {
        let todo = |id: &u32| b.step(*id).is_some_and(|s| s.status == Status::Todo);
        self.gates.retain(|id, g| !(todo(id) && (g.phase == CheckPhase::Queued || matches!(&g.phase, CheckPhase::Paused(w) if w == RESTARTED))));
        self.requeued.retain(|id| self.gates.contains_key(id));
    }
    /// Steps that wait their turn but have no check command any more (its line was taken out), lowest first. (Not while its chat is at work again, as in `next_solo`: what follows may be its merge.)
    pub fn unchecked_queued(&self, b: &Board, chats: &std::collections::HashMap<u32, ChatState>) -> Vec<u32> {
        let mut v: Vec<u32> = self.gates.iter().filter(|(id, g)| g.phase == CheckPhase::Queued && b.step(**id).is_some() && b.check_for(**id).is_none() && !matches!(chats.get(id), Some(ChatState::Busy | ChatState::NeedsYou))).map(|(id, _)| *id).collect();
        v.sort();
        v
    }
    /// `Checks: shared`: the look asked for step `id`'s check (`GateAct::Check` with a command): it joins the queue. Not yet for a step
    /// that waits for the steps a shared failure went to, while one of them is still at it (or the wait is younger than the settle time).
    pub fn shared_ask(&mut self, id: u32, ctx: &GateCtx, chats: &std::collections::HashMap<u32, ChatState>, now: f64) {
        if self.gates.get(&id).is_some_and(|g| g.phase == CheckPhase::Waiting) && (now - self.gates[&id].at < GATE_SETTLE_MS || self.fix_under_way(Some(id), chats, now)) { return; }
        self.gate_queue(id, ctx, now);
    }
    /// `Checks: shared`: steps whose check a restart cut short go back in the queue (`has_check` = the step still has a check command),
    /// once no fix is under way (one of them may have been waiting for it). While they are held they only wait, so no try is used up yet. True = something changed.
    pub fn requeue_restarted(&mut self, has_check: impl Fn(u32) -> bool, chats: &std::collections::HashMap<u32, ChatState>, now: f64) -> bool {
        if self.fix_under_way(None, chats, now) { return false; }
        let (mut any, held) = (false, self.gates.keys().copied().filter(|id| self.check_held(*id)).collect::<std::collections::HashSet<_>>());
        for (id, g) in self.gates.iter_mut() {
            if matches!(&g.phase, CheckPhase::Paused(w) if w == RESTARTED) && has_check(*id) && g.attempt.restarts < RESTART_TRIES {
                if self.after_crash { if held.contains(id) { self.requeued.insert(*id); } else { g.attempt.restarts += 1; } }
                g.phase = CheckPhase::Queued; g.at = now; any = true;
            }
        }
        any
    }
    /// `Checks: shared`: the next run, when none is under way and a step waits: the step that has waited longest, and with it every
    /// other waiting step with the same command in the same folder (a `Worktree: yes` step runs in its own, so alone). They become
    /// `Running`. Only steps waiting right now: a step that asks later waits for the run after this one.
    pub fn next_run(&mut self, b: &Board, limit_secs: u32, now: f64) -> Option<Run> { self.pick_run(b, limit_secs, now, true) }
    /// `next_run`, without the steps whose check is held (`check_held`); `main` = a run in the project folder may start (false: only a worktree step's).
    fn pick_run(&mut self, b: &Board, limit_secs: u32, now: f64, main: bool) -> Option<Run> {
        // (A board file that can't be trusted decides nothing, as in `gate_look`.)
        if self.low_mem || self.run.is_some() || !b.errors.is_empty() { return None; }
        // A step set back to "to do" has nothing to run; the rest run the board's command as it is now (one with no command left is the backend's to sort out).
        self.drop_reset(b);
        for (id, g) in self.gates.iter_mut().filter(|(_, g)| g.phase == CheckPhase::Queued) { if let Some(c) = b.check_for(*id) { g.command = c.to_string(); } }
        let mut queued: Vec<(u32, f64)> = self.gates.iter().filter(|(id, g)| g.phase == CheckPhase::Queued && !self.check_held(**id) && b.check_for(**id).is_some() && b.step(**id).is_some_and(|s| main || s.worktree)).map(|(id, g)| (*id, g.at)).collect();
        queued.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let head = queued.first()?.0;
        let command = self.gates[&head].command.clone();
        let alone = |id: u32| b.step(id).is_some_and(|s| s.worktree);
        let steps: Vec<(u32, f64)> = if alone(head) { vec![queued[0]] } else { queued.into_iter().filter(|(id, _)| !alone(*id) && self.gates[id].command == command).collect() };
        self.run_seq += 1;
        for (id, _) in &steps { if let Some(g) = self.gates.get_mut(id) { g.phase = CheckPhase::Running; g.at = now; } self.ran.insert(*id, self.run_seq); self.check_began(*id, now); }
        let run = Run { seq: self.run_seq, steps, command, started: now, limit_secs, cancel: Default::default(), over: false, warned: false, late: Late::default() };
        self.run = Some(run.clone());
        Some(run)
    }
    /// `next_run`, except that no run starts in the project folder while a step is fixing a failed check there (`fixing_main`): a run on
    /// the tree it is still fixing would fail for the steps in it, and they would be blamed for it. They wait in the queue and run with
    /// the fixed step. A `Worktree: yes` step runs in its own folder and doesn't wait for that.
    pub fn next_run_when_clear(&mut self, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, limit_secs: u32, now: f64) -> Option<Run> {
        let main = self.fixing_main(b, chats, now).is_empty();
        self.pick_run(b, limit_secs, now, main)
    }
    /// The result of run `seq` is still step `id`'s to take: its gate is the one that run started (running, or being reviewed after it),
    /// not one a later start of the step made, nor one another run stands for.
    pub fn run_covers(&self, seq: u64, id: u32) -> bool {
        self.ran.get(&id) == Some(&seq) && self.gates.get(&id).is_some_and(|g| matches!(g.phase, CheckPhase::Running | CheckPhase::Reviewing))
    }
    /// The steps the shared run under way still stands for (`run_covers`): one started afresh, or gone from the board, is not among them.
    pub fn run_steps(&self) -> Vec<u32> { self.run.as_ref().filter(|r| !r.over).map(|r| r.steps.iter().map(|s| s.0).filter(|id| self.run_covers(r.seq, *id)).collect()).unwrap_or_default() }
    /// The command of run `seq` has returned and it failed: it keeps the slot until its steps are decided, but isn't running any more.
    pub fn run_over(&mut self, seq: u64) { if let Some(r) = self.run.as_mut().filter(|r| r.seq == seq) { r.over = true; } }
    /// The run `seq` is over (its command returned or was stopped): the next one may start. `pass_secs` = it passed, in this many seconds.
    pub fn run_end(&mut self, seq: u64, pass_secs: Option<u32>) {
        if self.run.as_ref().is_some_and(|r| r.seq == seq) { self.run = None; }
        if let Some(s) = pass_secs { self.pass_secs.push(s); let n = self.pass_secs.len(); if n > PASS_KEPT { self.pass_secs.drain(..n - PASS_KEPT); } }
    }
    /// `Checks: shared`: a run still holding the slot `LOST_GRACE_SECS` past its time limit has lost its thread (the command is stopped at
    /// the limit and deciding takes a minute or two): its steps wait for the user ("Re-run check") and the slot is free. Their ids.
    pub fn reclaim_lost_run(&mut self, now: f64) -> Vec<u32> {
        if !self.run.as_mut().is_some_and(|r| r.late.lost(r.started, r.limit_secs, now)) { return vec![]; }
        let Some(r) = self.run.as_ref() else { return vec![] };
        r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let seq = r.seq;
        let ids: Vec<u32> = r.steps.iter().map(|s| s.0).filter(|id| self.run_covers(seq, *id)).collect();
        for id in &ids { self.gate_pause(*id, LOST, now); }
        self.run_end(seq, None);
        ids
    }
    /// The same for the checks that run for one step each: such a step would show as running for good, and with little memory the checks
    /// behind it would wait as long (`next_solo`). One that waits for the clean copy says so meanwhile (`solo_waiting`).
    pub fn reclaim_lost_solos(&mut self, now: f64) -> Vec<u32> {
        let mut ids: Vec<u32> = self.solo.iter_mut().filter_map(|(id, s)| s.late.lost(s.started, s.limit_secs, now).then_some(*id)).collect();
        ids.sort();
        for id in &ids { self.solo_drop(*id); }
        ids.retain(|id| self.gates.get(id).is_some_and(|g| matches!(g.phase, CheckPhase::Running | CheckPhase::Reviewing)));
        for id in &ids { self.gate_pause(*id, LOST, now); }
        ids
    }
    /// Its thread is alive: it waits for another check that uses the clean copy.
    pub fn solo_waiting(&mut self, id: u32, cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>) { if self.solo_is(id, cancel) && let Some(s) = self.solo.get_mut(&id) { s.late = Late::default(); } }
    /// Its thread is through and hands the result to the job worker.
    pub fn solo_told(&mut self, id: u32, cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>) { if self.solo_is(id, cancel) && let Some(s) = self.solo.get_mut(&id) { s.late.told = true; } }
    pub fn run_told(&mut self, seq: u64) { if let Some(r) = self.run.as_mut().filter(|r| r.seq == seq) { r.late.told = true; } }
    /// Test: the check of step `id` alone is long over its time and its thread has said nothing since.
    #[cfg(test)]
    pub fn solo_lose(&mut self, id: u32) { if let Some(s) = self.solo.get_mut(&id) { s.started = 1.0; s.late.ms = 1e9; } }
    /// A shared run failed and the failure isn't step `id`'s to deal with: it waits for the steps that got it, then is checked again.
    pub fn gate_wait(&mut self, id: u32, result: crate::gate::CheckResult, now: f64) {
        if let Some(g) = self.gates.get_mut(&id).filter(|g| g.phase == CheckPhase::Running) { g.phase = CheckPhase::Waiting; g.result = Some(result); g.attempt.restarts = 0; g.at = now; }
    }
    /// A check of step `id` alone starts now: what stops it. One that still runs for the step is out of date and is stopped.
    pub fn solo_begin(&mut self, id: u32, limit_secs: u32, now: f64) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.solo_drop(id);
        let cancel = std::sync::Arc::<std::sync::atomic::AtomicBool>::default();
        self.solo.insert(id, Solo { started: now, limit_secs, cancel: cancel.clone(), passed: false, late: Late::default() });
        cancel
    }
    fn solo_drop(&mut self, id: u32) { if let Some(s) = self.solo.remove(&id) { s.cancel.store(true, std::sync::atomic::Ordering::Relaxed); } }
    /// The check that `cancel` stops is still the one step `id` waits for.
    pub fn solo_is(&self, id: u32, cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> bool { self.solo.get(&id).is_some_and(|s| std::sync::Arc::ptr_eq(&s.cancel, cancel)) }
    /// It got its time limit, or goes on with another one (its second run, on the clean copy): its clock starts now.
    pub fn solo_limit(&mut self, id: u32, cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>, limit_secs: u32, now: f64) { if self.solo_is(id, cancel) && let Some(s) = self.solo.get_mut(&id) { s.limit_secs = limit_secs; s.started = now; } }
    /// Its command passed: from now on a click on "Stop check" doesn't throw that away. False = it was stopped, or out of date, before that.
    pub fn solo_passed(&mut self, id: u32, cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> bool {
        let own = self.solo_is(id, cancel) && !cancel.load(std::sync::atomic::Ordering::Relaxed);
        if own && let Some(s) = self.solo.get_mut(&id) { s.passed = true; }
        own
    }
    /// It is over. False = it was out of date: its result is nobody's.
    pub fn solo_end(&mut self, id: u32, cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> bool { let own = self.solo_is(id, cancel) && self.gates.contains_key(&id); if own { self.solo.remove(&id); } own }
    /// The checks that run on their own, the one that has run longest first: the board shows each with its own "Stop check". One that is
    /// being stopped stays listed until it has.
    pub fn solo_running(&self) -> Vec<(u32, &Solo)> {
        let mut v: Vec<(u32, &Solo)> = self.solo.iter().filter(|(id, s)| !s.passed && self.gates.get(id).is_some_and(|g| g.phase == CheckPhase::Running && !g.command.trim().is_empty())).map(|(id, s)| (*id, s)).collect();
        v.sort_by(|a, b| a.1.started.total_cmp(&b.1.started).then(a.0.cmp(&b.0)));
        v
    }
    /// "Stop check" on the check shown for `ids` (one step, or all those of a shared run): the shared run under way when it still stands for any
    /// of them, else the one step's own check. False = that check is over (the click came late): nothing is stopped, whatever else runs by now.
    pub fn check_stop(&self, ids: &[u32]) -> bool {
        if self.run_steps().iter().any(|s| ids.contains(s)) && let Some(r) = &self.run { r.cancel.store(true, std::sync::atomic::Ordering::Relaxed); return true; }
        matches!(ids, [id] if self.solo_stop(*id))
    }
    /// Stop the check that runs for step `id` alone; false = there is none. (Not once it has passed, `solo_passed`: that is no check any more.)
    fn solo_stop(&self, id: u32) -> bool { self.solo.get(&id).filter(|s| !s.passed).map(|s| s.cancel.store(true, std::sync::atomic::Ordering::Relaxed)).is_some() }
    /// What goes with the output of step `id`'s last check (None = nothing: kept as "", for `note`'s None says that nobody knows, as after a restart).
    pub fn set_note(&mut self, id: u32, note: Option<&str>) { self.notes.insert(id, note.unwrap_or("").to_string()); }
    pub fn note(&self, id: u32) -> Option<&str> { self.notes.get(&id).map(String::as_str) }
    /// Take the gate of step `id` away: a fresh start of the step begins at its own effort with all its fix rounds.
    pub fn gate_reset(&mut self, id: u32) { self.solo_drop(id); self.notes.remove(&id); self.gates.remove(&id); self.fin.remove(&id); self.follow.remove(&id); self.ran.remove(&id); self.starts.remove(&id); self.began.remove(&id); self.checked.remove(&id); self.ahead.remove(&id); self.requeued.remove(&id); self.merges.remove(&id); self.tips.remove(&id); }
    /// Stop the automation on step `id` for the user (a failure the gate itself can't judge: the fix couldn't be sent, the retry couldn't start).
    pub fn gate_pause(&mut self, id: u32, why: &str, now: f64) { if let Some(g) = self.gates.get_mut(&id) { g.phase = CheckPhase::Paused(why.to_string()); g.at = now; } }
    /// The steps whose check is paused although their chat has said "done" since (`done_at`: when it said so, ms, per step): checked again,
    /// with their fix rounds back. `gate_look` does that for a chat it sees working on a paused step; this is for a "done" it couldn't
    /// see coming: the turn ended while the check still ran and the pause came after it, or the chat worked while the board didn't have
    /// it as the step's. Each "done" counts once: the check it starts begins after it. Only an open step ([~]). Call it before `gate_look`,
    /// which still has the chats it is about to check itself.
    pub fn paused_again(&mut self, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, done_at: &std::collections::HashMap<u32, f64>, judge: bool, now: f64) -> Vec<GateAct> {
        if !b.errors.is_empty() { return vec![]; }
        let mut acts = vec![];
        for s in b.steps.iter().filter(|s| s.status == Status::Working && chats.get(&s.id) == Some(&ChatState::Finished) && !self.worked.contains(&s.id)) {
            let (Some(done), Some(g)) = (done_at.get(&s.id), self.gates.get_mut(&s.id)) else { continue };
            let CheckPhase::Paused(why) = &g.phase else { continue };
            // (A check the user stopped stays stopped until the chat says so after that.)
            let since = self.began.get(&s.id).copied().filter(|_| why != STOPPED).unwrap_or(g.at);
            if *done <= since || now - done < GATE_SETTLE_MS { continue; }
            let Some(command) = b.check_for(s.id).map(String::from).or_else(|| (s.worktree || judge).then(String::new)) else { continue };
            g.attempt.fixes = 0;
            g.attempt.resumes = 0;
            acts.push(GateAct::Check { id: s.id, command });
        }
        acts
    }
    /// The steps whose check, review or wait a restart cut short (`RESTARTED`) and whose chat has finished: they go on by themselves, with the
    /// fix rounds they had left. Not one set back to "to do", nor a [x] one that was cut short over `RESTART_DONE_MS` ago (a fix prompt would
    /// go to a chat long done with), but for a check that still waits for the user's yes to the folder, however long that takes. On a `Checks: shared` board the steps with a command are `requeue_restarted`'s. Call it before
    /// `gate_look`, which has the chats it saw working itself.
    /// - A step whose last check failed waits on while another chat works in the project: it may have been waiting for just that one (`Waiting`).
    /// - After a crash a command goes again `RESTART_TRIES` times at most: one that brings the app down with it would else do so for ever.
    ///   (One that has to wait first, `solo_waits`, uses up its try when it begins.)
    pub fn restarted_again(&mut self, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, judge: bool, now: f64) -> Vec<GateAct> {
        if !b.errors.is_empty() { return vec![]; }
        let mut acts = vec![];
        for s in b.steps.iter().filter(|s| s.status != Status::Todo && chats.get(&s.id) == Some(&ChatState::Finished) && !self.worked.contains(&s.id)) {
            let (waits, untrusted) = (self.solo_waits(s.id), self.untrusted || self.far.contains_key(&s.id));
            let Some(g) = self.gates.get_mut(&s.id).filter(|g| matches!(&g.phase, CheckPhase::Paused(w) if w == RESTARTED) && (s.status != Status::Done || now - g.at < RESTART_DONE_MS || untrusted && b.check_for(s.id).is_some())) else { continue };
            match b.check_for(s.id) {
                Some(_) if b.shared_checks || g.attempt.restarts >= RESTART_TRIES => {}
                Some(_) if self.siblings_busy && g.result.as_ref().is_some_and(|r| !r.passed()) => g.phase = CheckPhase::Waiting,
                Some(c) => { if self.after_crash { if waits { self.requeued.insert(s.id); } else { g.attempt.restarts += 1; } } acts.push(GateAct::Check { id: s.id, command: c.to_string() }); }
                None => if s.worktree || judge { acts.push(GateAct::Check { id: s.id, command: String::new() }); },
            }
        }
        acts
    }
    /// The gate decided to pause step `id` (`gate_decide` set it so) and that is now carried out. False = a check that began in between, or
    /// its chat at work again, has the step: the old pause isn't written over it.
    pub fn pause_carried_out(&mut self, id: u32, why: &str, now: f64) -> bool {
        let stands = self.gates.get(&id).is_some_and(|g| matches!(g.phase, CheckPhase::Paused(_)));
        if stands { self.gate_pause(id, why, now); }
        stands
    }
    /// The chat of step `id`'s retry couldn't be started (`e`). None = try again (`keep_undone`: what was in the way may pass), Some = that was
    /// the last try: the reason to pause the step with (the first error, and the last one when it differs). A gate that moved on meanwhile isn't paused for an old retry.
    pub fn retry_failed(&mut self, id: u32, e: &str) -> Option<String> {
        let at = self.gates.get(&id)?.at;
        let e = crate::util::clip(e, 400);
        let (n, first) = self.start_fails.remove(&id).filter(|f| f.0 == at).map_or_else(|| (1, e.clone()), |f| (f.1 + 1, f.2));
        if n < START_TRIES { self.start_fails.insert(id, (at, n, first)); return None; }
        Some(if first == e { format!("the retry could not be started: {e}") } else { format!("the retry could not be started: {first} (the last try: {e})") })
    }
    /// A retry of step `id` that couldn't be started waits for its next try, or is at it.
    pub fn retry_waits(&self, id: u32) -> bool { self.undone_stands(id) && matches!(self.undone[&id].action, crate::gate::Action::Retry { .. }) }
    /// `action` for step `id` couldn't be carried out: keep it for `undone_due`. `at` = the gate's `at` when it was tried: a gate that
    /// moved on since has its own next action. True = the first time (tell the user).
    pub fn keep_undone(&mut self, id: u32, action: crate::gate::Action, merged: bool, at: f64, now: f64) -> bool {
        if self.gates.get(&id).is_none_or(|g| g.at != at) { self.undone.remove(&id); return false; }
        let last = self.undone.get(&id).filter(|u| u.at == at).map(|u| u.wait);
        let wait = last.map_or(UNDONE_MS, |w| (w * 2.0).min(UNDONE_MAX_MS));
        self.undone.insert(id, Undone { action, merged, at, next: now + wait, wait });
        last.is_none()
    }
    /// Step `id`'s action was carried out, or there is nothing left to do it to.
    pub fn undone_over(&mut self, id: u32) { self.undone.remove(&id); }
    /// Step `id` has an undone action and its gate still stands as it did when that was decided.
    pub fn undone_stands(&self, id: u32) -> bool { self.undone.get(&id).is_some_and(|u| self.gates.get(&id).is_some_and(|g| g.at == u.at)) }
    /// Step `id`'s worktree was merged by an earlier try of the action that is under way.
    pub fn undone_merged(&self, id: u32) -> bool { self.undone_stands(id) && self.undone[&id].merged }
    /// The backend is about to carry out an action of step `id`'s gate: the gate's `at` (for `try_end`), and whether its worktree is merged already.
    pub fn try_begin(&self, id: u32) -> (Option<f64>, bool) { (self.gates.get(&id).map(|g| g.at), self.undone_merged(id)) }
    /// How that went: `left` = it couldn't be done yet (and whether the worktree is merged by now), None = done or nothing left to do.
    /// True = tell the user that it is tried again.
    pub fn try_end(&mut self, id: u32, action: crate::gate::Action, at: Option<f64>, left: Option<bool>, now: f64) -> bool {
        match (left, at) { (Some(merged), Some(at)) => self.keep_undone(id, action, merged, at, now), _ => { self.undone_over(id); false } }
    }
    /// The user ticked step `id` off: what waited for them to look at it is settled. True = its gate went.
    pub fn user_done(&mut self, id: u32) -> bool {
        self.reopen_over(id);
        let r = matches!(self.gates.get(&id).map(|g| &g.phase), Some(CheckPhase::Paused(w)) if w.starts_with("the reviewer") || w == CHAT_ENDED) || self.retry_waits(id);
        if r { self.gates.remove(&id); }
        r
    }
    /// Step `id`'s [x] couldn't be taken off: `reopen_due` hands it out again. True = tell the user (once, and not when its undone action was told already).
    pub fn keep_reopen(&mut self, id: u32, now: f64) -> bool {
        if !self.gates.contains_key(&id) { return false; }
        let last = self.reopen.get(&id).map(|r| r.1);
        let wait = last.map_or(UNDONE_MS, |w| (w * 2.0).min(UNDONE_MAX_MS));
        self.reopen.insert(id, (now + wait, wait));
        last.is_none() && !self.undone.contains_key(&id)
    }
    /// Step `id` is open again, or needn't be.
    pub fn reopen_over(&mut self, id: u32) { self.reopen.remove(&id); }
    /// Step `id` still has to be opened again: nothing settled it, and it isn't being checked again and didn't pass since.
    pub fn reopen_stands(&self, id: u32) -> bool {
        self.reopen.contains_key(&id) && self.gates.get(&id).is_some_and(|g| !matches!(g.phase, CheckPhase::Queued | CheckPhase::Running | CheckPhase::Reviewing | CheckPhase::Passed))
    }
    /// The steps to try to open again now. Forgotten: one that is gone, and one that is being checked again or passed since.
    /// (Its status isn't asked: `b` may be the copy from before its chat ticked it off.)
    pub fn reopen_due(&mut self, b: &Board, now: f64) -> Vec<u32> {
        if !b.errors.is_empty() { return vec![]; }
        let over: Vec<u32> = self.reopen.keys().copied().filter(|id| b.step(*id).is_none() || !self.reopen_stands(*id)).collect();
        for id in over { self.reopen.remove(&id); }
        let mut due: Vec<u32> = self.reopen.iter_mut().filter(|(_, r)| now >= r.0).map(|(id, r)| { r.0 = f64::INFINITY; *id }).collect();
        due.sort();
        due
    }
    /// Step `id`'s chat was started and its [~] couldn't be written: `starts_due` hands it out again. True = the first time (tell the user).
    pub fn keep_start(&mut self, id: u32, now: f64) -> bool {
        let last = self.starts.get(&id).map(|s| s.wait);
        let wait = last.map_or(UNDONE_MS, |w| (w * 2.0).min(UNDONE_MAX_MS));
        self.starts.insert(id, StartMark { next: now + wait, wait, written: false });
        last.is_none()
    }
    /// Its [~] is in the file. Remembered a moment longer: a look that still has the board from before must not take the step for "to do".
    pub fn start_written(&mut self, id: u32, now: f64) { if let Some(s) = self.starts.get_mut(&id) { s.written = true; s.next = now + UNDONE_MS; } }
    /// The user set step `id`'s status: that stands.
    pub fn start_over(&mut self, id: u32) { self.starts.remove(&id); }
    /// Step `id`'s [~] still has to be written.
    pub fn start_stands(&self, id: u32) -> bool { self.starts.get(&id).is_some_and(|s| !s.written) }
    /// The started steps to try to mark [~] now. Forgotten: one that is gone or isn't "to do" any more. One whose chat isn't listed waits.
    pub fn starts_due(&mut self, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, now: f64) -> Vec<u32> {
        if !b.errors.is_empty() { return vec![]; }
        self.starts.retain(|id, s| b.step(*id).is_some_and(|x| x.status == Status::Todo) && !(s.written && now >= s.next));
        let mut due: Vec<u32> = self.starts.iter_mut().filter(|(id, s)| !s.written && now >= s.next && chats.contains_key(id)).map(|(id, s)| { s.next = f64::INFINITY; *id }).collect();
        due.sort();
        due
    }
    /// What waits for BOARD.md, to save. Not an action whose gate a restart turns into a pause anyway (its check runs, waits or goes again).
    pub fn saved_owed(&self) -> SavedOwed {
        let cut = |id: u32| self.gates.get(&id).is_some_and(|g| matches!(g.phase, CheckPhase::Running | CheckPhase::Queued | CheckPhase::Reviewing | CheckPhase::Waiting));
        let mut ids: Vec<u32> = self.undone.keys().chain(self.reopen.keys()).chain(self.merges.keys()).copied().collect();
        ids.sort();
        ids.dedup();
        let gates = ids.into_iter().map(|id| (id, Owed { action: self.undone.get(&id).filter(|_| self.undone_stands(id) && !cut(id)).map(|u| (u.action.clone(), u.merged)), reopen: self.reopen_stands(id), merge: self.merges.get(&id).filter(|_| self.merge_stands(id)).map(|w| w.commit.clone()) }))
            .filter(|(_, o)| *o != Owed::default()).collect();
        let mut starts: Vec<u32> = self.starts.keys().copied().filter(|id| self.start_stands(*id)).collect();
        starts.sort();
        SavedOwed { gates, starts }
    }
    /// Put that back (after the gates): all of it is due at the first look. What a step without a gate owed is dropped.
    pub fn restore_owed(&mut self, o: SavedOwed) {
        for (id, o) in o.gates {
            let Some(at) = self.gates.get(&id).map(|g| g.at) else { continue };
            if let Some((action, merged)) = o.action { self.undone.insert(id, Undone { action, merged, at, next: 0.0, wait: UNDONE_MS }); }
            if o.reopen { self.reopen.insert(id, (0.0, UNDONE_MS)); }
            // (Saved with the words of an older version, it is the same wait.)
            if o.merge.is_some() && let Some(g) = self.gates.get_mut(&id) { g.phase = CheckPhase::Paused(MERGE_WAITS.into()); }
            if let Some(commit) = o.merge { self.merges.insert(id, MergeWait { commit, at, next: 0.0 }); }
        }
        for id in o.starts { self.starts.entry(id).or_insert(StartMark { next: 0.0, wait: UNDONE_MS, written: false }); }
    }
    /// Gates that were read late go under the ones this run has, each with what it owes.
    pub fn merge_gates(&mut self, saved: AutoMem) {
        let mut owed = saved.saved_owed();
        owed.gates.retain(|(id, _)| !self.gates.contains_key(id));
        for (id, g) in saved.gates { self.gates.entry(id).or_insert(g); }
        self.restore_owed(owed);
    }
    /// A start that `auto_step` handed out couldn't be tried (BOARD.md locked or malformed): auto-advance finds the step again by itself,
    /// a start that was clicked goes back in the queue.
    pub fn start_again(&mut self, id: u32, mode: Option<String>, model: Option<String>, now: f64) {
        if !self.tried.remove(&id) { self.hold(Held { id, auto: false, mode, model, at: Some(now + UNDONE_MS) }); }
    }
    /// The undone actions to try again now, each handed out once per wait. One whose step is gone or back on "to do", or whose gate
    /// changed (checked again, started afresh, paused), is forgotten. A malformed board says nothing about its steps: they wait.
    pub fn undone_due(&mut self, b: &Board, now: f64) -> Vec<(u32, crate::gate::Action)> {
        if !b.errors.is_empty() { return vec![]; }
        let gates = &self.gates;
        self.undone.retain(|id, u| b.step(*id).is_some_and(|s| s.status != Status::Todo) && gates.get(id).is_some_and(|g| g.at == u.at));
        let mut due: Vec<(u32, crate::gate::Action)> = self.undone.iter_mut().filter(|(_, u)| now >= u.next).map(|(id, u)| { u.next = f64::INFINITY; (*id, u.action.clone()) }).collect();
        due.sort_by_key(|d| d.0);
        due
    }
    /// A fresh memory that already holds these gates (loaded from `board-checks.json`).
    pub fn with_gates(gates: std::collections::HashMap<u32, StepCheck>) -> AutoMem { AutoMem { gates, ..Default::default() } }
}

/// One look at the chats of a board's steps. `chats` = how the newest chat of each step is doing. Fires once per chat that was seen working
/// and has looked finished for `GATE_SETTLE_MS`:
/// - finished: its check runs when the step has one (`Check:` line); the step's own chat marking it [x] doesn't skip it;
/// - stopped early (error, not the usage limit): only with `auto` on, and not for a step that is already [x]; else a fix it was at waits for the user;
/// - a failure that waited for the other chats in the project is checked again once none of them is working.
/// A chat already finished when the dashboard started is left alone (but for `AutoMem::restarted_again`); so is a step whose check is running right now.
pub fn gate_look(mem: &mut AutoMem, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, auto: bool, now: f64) -> Vec<GateAct> { gate_look_j(mem, b, chats, auto, false, now) }
/// `gate_look` with the reviewer on (`judge`): every finished step goes through the gate, one without a check with an empty command
/// (it "passes" at once and the reviewer decides).
pub fn gate_look_j(mem: &mut AutoMem, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, auto: bool, judge: bool, now: f64) -> Vec<GateAct> {
    use ChatState as C;
    let mut acts = vec![];
    if !b.errors.is_empty() { return acts; }
    mem.gates.retain(|id, _| b.step(*id).is_some());
    mem.notes.retain(|id, _| b.step(*id).is_some());
    for id in mem.solo.keys().copied().filter(|id| b.step(*id).is_none()).collect::<Vec<_>>() { mem.solo_drop(id); }
    // A shared run whose steps have all left the board or were started afresh: no card could stop it, and its result is nobody's.
    if mem.run_steps().is_empty() && let Some(r) = mem.run.as_ref().filter(|r| !r.over) { r.cancel.store(true, std::sync::atomic::Ordering::Relaxed); }
    for s in &b.steps {
        match chats.get(&s.id) {
            Some(C::Busy | C::NeedsYou) => {
                // (While the gate still has the step in hand, or its merge waits, its [x] isn't proven: a turn then is no follow-up, the reviewer has yet to read the step.)
                let unmerged = mem.merge_stands(s.id);
                if mem.worked.insert(s.id) { if s.status != Status::Done { mem.follow.remove(&s.id); } else if !unmerged && !mem.gates.get(&s.id).is_some_and(|g| g.phase.pending() || matches!(&g.phase, CheckPhase::Paused(w) if w == CHAT_ENDED)) { mem.follow.insert(s.id); } }
                mem.fin.remove(&s.id);
                // The user is working on a step that was paused for them: it gets its fix rounds again.
                if let Some(g) = mem.gates.get_mut(&s.id).filter(|g| matches!(g.phase, CheckPhase::Paused(_))) { g.phase = CheckPhase::Fixing; g.attempt.fixes = 0; g.attempt.resumes = 0; g.at = now; }
                // The wait for its merge is over with that. Ticked off by hand meanwhile: open again, so nothing starts from a main tree without its work.
                if unmerged && s.status == Status::Done && !mem.follow.contains(&s.id) { mem.reopen.insert(s.id, (now, UNDONE_MS)); }
            }
            Some(c @ (C::Finished | C::Failed)) if mem.worked.contains(&s.id) => {
                let since = *mem.fin.entry(s.id).or_insert(now);
                if now - since < GATE_SETTLE_MS { continue; }
                // Started, but its [~] isn't in the file yet: its turn to be checked comes once it is.
                if s.status == Status::Todo && mem.starts.contains_key(&s.id) { continue; }
                mem.worked.remove(&s.id);
                mem.fin.remove(&s.id);
                // Not a step to check: reset to "to do", its check running right now, or one that passed and is done (a follow-up question in its chat).
                if s.status == Status::Todo || mem.gates.get(&s.id).is_some_and(|g| matches!(g.phase, CheckPhase::Running | CheckPhase::Queued | CheckPhase::Reviewing) || (g.phase == CheckPhase::Passed && s.status == Status::Done)) { continue; }
                match c {
                    // A worktree step always goes through the gate: with no check it passes at once, and the merge is what follows. So does every step when there is a reviewer.
                    C::Finished => if let Some(cmd) = b.check_for(s.id) { acts.push(GateAct::Check { id: s.id, command: cmd.to_string() }); } else if s.worktree || (judge && !mem.follow.contains(&s.id)) { acts.push(GateAct::Check { id: s.id, command: String::new() }); }
                        // Nothing follows: a fix or retry that was on it is over, and the step no longer in the dashboard's hands.
                        else if mem.gates.get(&s.id).is_some_and(|g| matches!(g.phase, CheckPhase::Fixing | CheckPhase::Retrying)) { mem.gates.remove(&s.id); },
                    _ => if auto && s.status != Status::Done { acts.push(GateAct::Stopped(s.id)); }
                        // (Not while the gate's own next move still waits for BOARD.md.)
                        else if !mem.undone_stands(s.id) && let Some(g) = mem.gates.get_mut(&s.id).filter(|g| matches!(g.phase, CheckPhase::Fixing | CheckPhase::Retrying)) {
                            // (No "needs you" toast: the app says already that the chat stopped.)
                            g.phase = CheckPhase::Paused(CHAT_ENDED.into()); g.at = now;
                            // Ticked off by its chat before the check passed: open again (`reopen_due`), so nothing starts on it.
                            if s.status == Status::Done && !mem.follow.contains(&s.id) { mem.reopen.insert(s.id, (now, UNDONE_MS)); }
                        },
                }
            }
            // A limit stop is continued later (`auto_step`), the chat is still the step's.
            Some(C::LimitHit) => {}
            _ => { mem.fin.remove(&s.id); }
        }
    }
    if !mem.siblings_busy {
        let mut waiting: Vec<u32> = mem.gates.iter().filter(|(_, g)| g.phase == CheckPhase::Waiting).map(|(id, _)| *id).collect();
        waiting.sort();
        for id in waiting { if let Some(cmd) = b.check_for(id) { acts.push(GateAct::Check { id, command: cmd.to_string() }); } }
    }
    acts
}

#[cfg(test)]
mod shared_tests {
    use super::*;
    use crate::gate::{CheckResult, Outcome};

    const BOARD: &str = "# Board: t\nChecks: shared\nCheck-timeout: 25m\nCheck: cargo test\n\n# Stage 1: a\n## [~] 1. one\nFiles: a.rs\n\n## [~] 2. two\nFiles: b.rs\n\n## [~] 3. three\nCheck: npm test\nFiles: c.rs\n\n## [~] 4. four\nWorktree: yes\nFiles: d.rs\n\n## [ ] 5. five\nNeeds: 1\nFiles: e.rs\n";
    fn ctx(command: &str) -> GateCtx<'_> { GateCtx { effort: None, model: None, files: None, command } }
    fn phase(m: &AutoMem, id: u32) -> CheckPhase { m.gates[&id].phase.clone() }
    fn bad() -> CheckResult { CheckResult { outcome: Outcome::Exited(1), tail: "boom".into(), files: vec![] } }

    #[test]
    fn little_memory_goes_by_the_commit_limit() {
        let gb = |n: f64| (n * (1u64 << 30) as f64) as u64;
        let low = |free: f64, limit: f64, was: bool| LowMem::of(gb(free), gb(limit), was).is_some();
        assert_eq!([0.4, 2.0, 2.9].map(|f| LowMem { free: gb(f), limit: gb(64.0) }.words()), ["less than 1 GB", "less than 3 GB", "less than 3 GB"]);
        assert!(low(2.9, 100.0, false) && !low(3.1, 100.0, false));
        assert!(low(3.9, 100.0, true) && !low(4.1, 100.0, true), "it stays low until there is clearly more");
        assert!(!low(1.5, 18.0, false) && low(1.0, 18.0, false), "a small PC isn't always low");
    }

    #[test]
    fn only_the_latest_check_of_a_step_counts_and_a_stop_is_for_that_step_only() {
        use std::sync::atomic::Ordering::Relaxed;
        let mut m = AutoMem::default();
        for id in [1, 2] { m.gate_begin(id, &ctx("cargo test"), 1e3); }
        let old = m.solo_begin(1, 600, 1e3);
        let two = m.solo_begin(2, 600, 2e3);
        let on = |m: &AutoMem| m.solo_running().iter().map(|s| s.0).collect::<Vec<_>>();
        assert_eq!(on(&m), [1, 2]);
        // Checked again, or started afresh, while the first still runs: that one stops and its result is nobody's.
        m.gate_begin(1, &ctx("cargo test"), 3e3);
        let new = m.solo_begin(1, 600, 3e3);
        assert!(old.load(Relaxed) && !new.load(Relaxed) && !m.solo_end(1, &old) && m.solo_is(1, &new));
        // Its second run, on the clean copy, has a clock of its own.
        m.solo_limit(2, &two, 1800, 9e3);
        assert_eq!(m.solo_running().iter().map(|s| (s.0, s.1.started)).collect::<Vec<_>>(), [(1, 3e3), (2, 9e3)]);
        assert!(m.check_stop(&[1]) && new.load(Relaxed) && !two.load(Relaxed) && on(&m) == [1, 2], "it shows until it has stopped");
        assert!(m.solo_end(1, &new) && !m.solo_end(1, &new));
        // The click came late: that check is over, and the one that still runs is not stopped in its place.
        assert!(!m.check_stop(&[1]) && !two.load(Relaxed));
        assert_eq!(m.solo_running().iter().map(|s| (s.0, s.1.limit_secs)).collect::<Vec<_>>(), [(2, 1800)]);
        m.set_note(2, Some("why"));
        m.gate_reset(2);
        assert!(two.load(Relaxed) && !m.solo_end(2, &two) && on(&m).is_empty() && m.note(2).is_none());
        // A step that left the board: its check stops, nobody could do that any more.
        m.gate_begin(9, &ctx("cargo test"), 1e3);
        let gone = m.solo_begin(9, 600, 1e3);
        gate_look(&mut m, &parse(BOARD), &Default::default(), false, 2e3);
        assert!(gone.load(Relaxed) && !m.solo_end(9, &gone));
        // A step with nothing to run, and one being read by the reviewer, have no check to stop.
        m.gate_begin(3, &ctx(""), 1e3);
        m.solo_begin(3, 600, 1e3);
        m.gate_begin(4, &ctx("cargo test"), 1e3);
        let four = m.solo_begin(4, 600, 1e3);
        assert!(on(&m) == [4] && m.solo_passed(4, &four));
        // It passed: a late click doesn't throw that away, also not before (or without) the reviewer. A fresh start of the step still does.
        assert!(on(&m).is_empty() && !m.check_stop(&[4]));
        assert!(!four.load(Relaxed) && m.gate_reviewing(4, 2e3) && on(&m).is_empty());
        m.gate_begin(4, &ctx("cargo test"), 3e3);
        let next = m.solo_begin(4, 600, 3e3);
        assert!(four.load(Relaxed) && !m.solo_passed(4, &four));
        assert!(m.check_stop(&[4]) && next.load(Relaxed) && !m.solo_passed(4, &next), "the click came first");
        m.set_note(4, None);
        assert_eq!((m.note(4), m.note(3)), (Some(""), None));
    }

    #[test]
    fn a_stop_for_a_shared_run_that_is_over_stops_no_other_one() {
        use std::sync::atomic::Ordering::Relaxed;
        let b = parse(BOARD);
        let mut m = AutoMem::default();
        for id in [1, 2] { m.gate_queue(id, &ctx("cargo test"), 1.0); }
        let r = m.next_run(&b, 600, 2.0).unwrap();
        let first = r.cancel.clone();
        assert!(!m.check_stop(&[3]) && !first.load(Relaxed), "not one of its steps");
        assert!(m.check_stop(&[2]) && first.load(Relaxed), "any of its steps stops it");
        // That run ended while the phone's confirm box was open and the next one began.
        m.run_end(r.seq, None);
        m.gate_queue(3, &ctx("npm test"), 3.0);
        let r = m.next_run(&b, 600, 4.0).unwrap();
        let next = r.cancel.clone();
        assert!(!m.check_stop(&[1]) && !m.check_stop(&[2]) && !next.load(Relaxed));
        // Its command has returned: nothing left to stop.
        m.run_over(r.seq);
        assert!(!m.check_stop(&[3]) && !next.load(Relaxed));
    }

    #[test]
    fn a_shared_run_is_not_a_restarted_steps_and_ends_when_it_stands_for_none() {
        use std::sync::atomic::Ordering::Relaxed;
        let b = parse(BOARD);
        let mut m = AutoMem::default();
        for id in [1, 2] { m.gate_queue(id, &ctx("cargo test"), 1.0); }
        let shared = m.next_run(&b, 600, 2.0).unwrap().cancel;
        // Step 1 was started afresh and has a check of its own by now (`Checks: shared` was taken out).
        m.gate_reset(1);
        m.gate_begin(1, &ctx("cargo test"), 3.0);
        let own = m.solo_begin(1, 600, 3.0);
        assert_eq!(m.run_steps(), [2]);
        assert!(m.check_stop(&[1]) && own.load(Relaxed) && !shared.load(Relaxed));
        gate_look(&mut m, &b, &Default::default(), false, 4.0);
        assert!(!shared.load(Relaxed), "it still stands for step 2");
        // Step 2 leaves the board: nobody could stop the run any more, and the others would wait for it.
        gate_look(&mut m, &parse(&BOARD.replace("## [~] 2. two", "## [~] 12. two")), &Default::default(), false, 5.0);
        assert!(shared.load(Relaxed));
    }

    #[test]
    fn a_stop_for_a_shared_run_finds_it_when_one_of_its_steps_was_restarted() {
        use std::sync::atomic::Ordering::Relaxed;
        let mut m = AutoMem::default();
        for id in [1, 2] { m.gate_queue(id, &ctx("cargo test"), 1.0); }
        let r = m.next_run(&parse(BOARD), 600, 2.0).unwrap();
        m.gate_reset(1);
        m.gate_begin(1, &ctx("cargo test"), 3.0);
        let own = m.solo_begin(1, 600, 3.0);
        // The phone's box said "steps 1, 2".
        assert!(m.check_stop(&[1, 2]) && r.cancel.load(Relaxed) && !own.load(Relaxed));
        // That run is over: the check step 1 has by itself now is another one.
        m.run_end(r.seq, None);
        assert!(!m.check_stop(&[1, 2]) && !own.load(Relaxed));
    }

    /// A step whose check passed and whose [x] couldn't be written: the gate says "passed", so only the kept action gets it ticked off.
    #[test]
    fn an_action_that_could_not_be_carried_out_is_tried_again() {
        use crate::gate::{Action, End};
        let b = parse(BOARD);
        let ok = || Some(CheckResult { outcome: Outcome::Exited(0), tail: String::new(), files: vec![] });
        let passed = || { let mut m = AutoMem::default(); m.gate_begin(1, &ctx("cargo test"), 1e3); assert_eq!(m.gate_decide(1, End::Finished, ok(), &ctx("cargo test"), 2e3), Action::Done); m };
        let mut m = passed();
        assert!(m.undone_due(&b, 1e9).is_empty(), "carried out: nothing left over");
        assert!(m.keep_undone(1, Action::Done, true, 2e3, 3e3), "the first failure is told");
        assert!(m.undone_due(&b, 3e3 + UNDONE_MS - 1.0).is_empty(), "not at once");
        assert_eq!(m.undone_due(&b, 3e3 + UNDONE_MS), [(1, Action::Done)]);
        assert!(m.undone_merged(1), "its worktree isn't merged a second time");
        assert!(m.undone_due(&b, 1e9).is_empty(), "not again while that try is under way");
        assert!(!m.keep_undone(1, Action::Done, true, 2e3, 20e3), "told once");
        assert!(m.undone_due(&b, 20e3 + UNDONE_MS).is_empty(), "the second wait is longer");
        assert_eq!(m.undone_due(&b, 20e3 + 2.0 * UNDONE_MS), [(1, Action::Done)]);
        for i in 0..20 { m.keep_undone(1, Action::Done, true, 2e3, 1e6 * i as f64); }
        assert_eq!(m.undone_due(&b, 19e6 + UNDONE_MAX_MS), [(1, Action::Done)], "never longer than the cap");
        m.undone_over(1);
        assert!(m.undone_due(&b, 1e12).is_empty() && !m.undone_merged(1), "done: over");

        // A malformed board says nothing about its steps: the action waits for the fix.
        let mut m = passed();
        m.keep_undone(1, Action::Done, false, 2e3, 3e3);
        let bad = parse("# Board: t\n## [~] 2. two\n## [ ] 2. again\n");
        assert!(!bad.errors.is_empty() && m.undone_due(&bad, 1e5).is_empty());
        assert_eq!(m.undone_due(&b, 1e5), [(1, Action::Done)]);

        // Forgotten for good: the step is gone, the user put it back on "to do", or its gate moved on.
        for (text, why) in [("# Board: t\n## [~] 2. two\n", "gone from the board"), ("# Board: t\n## [ ] 1. one\n", "back on to do")] {
            let mut m = passed();
            m.keep_undone(1, Action::Done, false, 2e3, 3e3);
            assert!(m.undone_due(&parse(text), 1e5).is_empty() && m.undone_due(&b, 1e9).is_empty(), "{why}");
        }
        let mut m = passed();
        m.keep_undone(1, Action::Done, false, 2e3, 3e3);
        m.gate_begin(1, &ctx("cargo test"), 4e3);
        assert!(m.undone_due(&b, 1e9).is_empty(), "checked again");
        assert!(!m.keep_undone(1, Action::Done, false, 2e3, 5e3) && m.undone_due(&b, 1e9).is_empty(), "a late failure of the old decision isn't kept either");
    }

    /// The two halves of `Backend::board_gate_apply` around a try, over a failed tick, a "Re-run check" meanwhile and a removed gate.
    #[test]
    fn a_try_of_an_action_is_settled_by_the_gate_it_was_decided_for() {
        use crate::gate::{Action, End};
        let b = parse(BOARD);
        let ok = || Some(CheckResult { outcome: Outcome::Exited(0), tail: String::new(), files: vec![] });
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx("cargo test"), 1e3);
        m.gate_decide(1, End::Finished, ok(), &ctx("cargo test"), 2e3);
        // Merged, the tick failed.
        let (at, merged) = m.try_begin(1);
        assert_eq!((at, merged), (Some(2e3), false));
        assert!(m.try_end(1, Action::Done, at, Some(true), 3e3), "told");
        assert_eq!(m.undone_due(&b, 1e5), [(1, Action::Done)]);
        assert!(m.undone_stands(1));
        assert_eq!(m.try_begin(1), (Some(2e3), true), "only the tick is left");
        // The user asks for the check again while that try waits for the job worker: the old "done" isn't the new check's.
        let mut again = m.clone();
        again.gate_begin(1, &ctx("cargo test"), 4e3);
        assert!(!again.undone_stands(1) && again.try_begin(1) == (Some(4e3), false));
        // It works this time.
        assert!(!m.try_end(1, Action::Done, Some(2e3), None, 1e5));
        assert!(!m.undone_stands(1) && m.undone_due(&b, 1e9).is_empty());
        // Its gate is gone: nothing is kept, and nobody is told that it is.
        m.gate_reset(1);
        let (at, _) = m.try_begin(1);
        assert!(!m.try_end(1, Action::Done, at, Some(false), 2e5) && m.undone_due(&b, 1e9).is_empty());
    }

    /// A retry whose chat can't be started: tried again a few times, then paused with the error that was in the way.
    #[test]
    fn a_retry_that_cannot_start_is_tried_again_and_then_pauses_with_its_error() {
        use crate::gate::{Action, End};
        let b = parse(BOARD);
        let e = "Couldn't start Claude: no space\nleft on device";
        let retrying = |now: f64| { let mut m = AutoMem::default(); let a = m.gate_decide(1, End::StoppedEarly, None, &ctx("cargo test"), now); assert!(matches!(a, Action::Retry { .. })); (m, a) };
        // As `Backend::board_gate_apply` does it: a failed try is kept, the look hands it out again.
        let (mut m, act) = retrying(1e3);
        let mut now = 1e3;
        for n in 1..START_TRIES {
            let (at, merged) = m.try_begin(1);
            assert_eq!(m.retry_failed(1, e), None, "try {n}");
            assert_eq!(m.try_end(1, act.clone(), at, Some(merged), now), n == 1, "told once");
            assert!(m.retry_waits(1) && phase(&m, 1) == CheckPhase::Retrying && m.undone_due(&b, now).is_empty());
            let old = std::collections::HashMap::from([(1, ChatState::Failed)]);
            assert_eq!(m.fixing_main(&b, &old, 1e3 + 2.0 * FIX_START_MS), [1], "no other step is checked on its unfixed tree meanwhile");
            now += UNDONE_MAX_MS;
            assert_eq!(m.undone_due(&b, now), [(1, act.clone())]);
        }
        let (at, _) = m.try_begin(1);
        let why = m.retry_failed(1, e).expect("the last try");
        m.gate_pause(1, &why, now);
        assert!(!m.try_end(1, act.clone(), at, None, now));
        assert_eq!(phase(&m, 1), CheckPhase::Paused("the retry could not be started: Couldn't start Claude: no space left on device".into()));
        assert!(!m.retry_waits(1) && m.undone_due(&b, 1e12).is_empty() && m.gates[&1].retries == 1);
        assert!(m.fixing_main(&b, &std::collections::HashMap::new(), now + FIX_START_MS).is_empty(), "paused: the others go on");
        // Another error at the end doesn't hide the first one.
        let (mut m, _) = retrying(1e3);
        for _ in 1..START_TRIES { assert_eq!(m.retry_failed(1, "disk full"), None); }
        assert_eq!(m.retry_failed(1, "no such folder").unwrap(), "the retry could not be started: disk full (the last try: no such folder)");
        // It worked in between, and a later retry fails: that one has all its tries.
        let (mut m, _) = retrying(1e3);
        for _ in 1..START_TRIES { assert_eq!(m.retry_failed(1, e), None); }
        m.gate_begin(1, &ctx("cargo test"), 2e3);
        assert_eq!(m.retry_failed(1, e), None, "another gate: counted afresh, not paused for the old retry");
        assert_eq!(AutoMem::default().retry_failed(1, e), None, "no gate: nothing to pause");
        // BOARD.md locked on the way doesn't use up a try.
        let (mut m, act) = retrying(1e3);
        for i in 0..10 { let (at, merged) = m.try_begin(1); m.try_end(1, act.clone(), at, Some(merged), 1e6 * i as f64); }
        assert_eq!(m.retry_failed(1, e), None);
    }

    #[test]
    fn reopen_is_tried_again_until_it_works() {
        let b = parse("# Board: t\n## [x] 1. one\n");
        let paused = || { let mut m = AutoMem::default(); m.gate_begin(1, &ctx("cargo test"), 1e3); m.gate_pause(1, STOPPED, 2e3); m };
        let mut m = paused();
        assert!(m.keep_reopen(1, 3e3), "told");
        assert!(m.reopen_due(&b, 3e3 + UNDONE_MS - 1.0).is_empty());
        assert_eq!(m.reopen_due(&b, 3e3 + UNDONE_MS), [1]);
        assert!(m.reopen_due(&b, 1e9).is_empty(), "one try at a time");
        assert!(!m.keep_reopen(1, 20e3), "told once");
        assert!(m.reopen_due(&b, 20e3 + UNDONE_MS).is_empty());
        m.gate_pause(1, STOPPED, 21e3); // (its undone pause was carried out meanwhile)
        assert_eq!(m.reopen_due(&parse("# Board: t\n## [~] 1. one\n"), 20e3 + 2.0 * UNDONE_MS), [1], "the copy may be from before its chat ticked it off");
        m.reopen_over(1);
        assert!(m.reopen_due(&b, 1e9).is_empty());
        // Handed out, and settled before the job worker got to it.
        let mut m = paused();
        m.keep_reopen(1, 3e3);
        assert_eq!(m.reopen_due(&b, 1e5), [1]);
        assert!(m.reopen_stands(1));
        let mut by_hand = m.clone();
        by_hand.reopen_over(1);
        assert!(!by_hand.reopen_stands(1), "ticked off by hand");
        m.gate_begin(1, &ctx("cargo test"), 2e5);
        assert!(!m.reopen_stands(1), "checked again");
        let mut m = paused();
        m.keep_reopen(1, 3e3);
        m.gate_begin(1, &ctx("cargo test"), 4e3);
        assert!(m.reopen_due(&b, 1e9).is_empty(), "checked again: the new check decides");
        let mut m = paused();
        m.keep_undone(1, crate::gate::Action::Pause { reason: "x".into() }, false, 2e3, 3e3);
        assert!(!m.keep_reopen(1, 3e3), "its undone action was told already");
        assert!(!AutoMem::default().keep_reopen(1, 3e3), "no gate: nothing kept");
    }

    /// A chat that finishes before the [~] of its step could be written is checked once it is.
    #[test]
    fn a_started_step_that_could_not_be_marked_is_marked_later_and_checked() {
        let board = |c: char| parse(&format!("# Board: t\nCheck: cargo test\n## [{c}] 1. one\n"));
        let (todo, working) = (board(' '), board('~'));
        let chat = |s: ChatState| std::collections::HashMap::from([(1, s)]);
        let mut m = AutoMem::default();
        assert!(m.keep_start(1, 0.0), "told");
        assert!(m.starts_due(&todo, &chat(ChatState::Busy), UNDONE_MS - 1.0).is_empty());
        assert!(m.starts_due(&todo, &Default::default(), 1e5).is_empty(), "no chat listed: it waits");
        assert_eq!(m.starts_due(&todo, &chat(ChatState::Busy), 1e5), [1]);
        assert!(m.starts_due(&todo, &chat(ChatState::Busy), 1e6).is_empty(), "one try at a time");
        assert!(!m.keep_start(1, 1e6), "told once");
        // Its chat finishes meanwhile.
        gate_look(&mut m, &todo, &chat(ChatState::Busy), true, 1e6);
        for t in [2e6, 2e6 + GATE_SETTLE_MS, 3e6] { assert!(gate_look(&mut m, &todo, &chat(ChatState::Finished), true, t).is_empty()); }
        // Written; a look that still has the old board changes nothing.
        m.start_written(1, 3e6);
        assert!(!m.start_stands(1) && m.saved_owed() == SavedOwed::default());
        assert!(gate_look(&mut m, &todo, &chat(ChatState::Finished), true, 3e6 + 1.0).is_empty());
        assert!(m.starts_due(&todo, &chat(ChatState::Finished), 3e6 + 1.0).is_empty());
        assert_eq!(gate_look(&mut m, &working, &chat(ChatState::Finished), true, 3e6 + 2.0), [GateAct::Check { id: 1, command: "cargo test".into() }]);
        assert!(m.starts_due(&working, &chat(ChatState::Finished), 3e6 + 2.0).is_empty() && m.starts.is_empty());
        // Forgotten: ticked off or gone meanwhile, set by hand, started afresh.
        for text in ["# Board: t\n## [x] 1. one\n", "# Board: t\n## [ ] 2. two\n"] {
            let mut m = AutoMem::default();
            m.keep_start(1, 0.0);
            assert!(m.starts_due(&parse(text), &chat(ChatState::Busy), 1e5).is_empty() && !m.start_stands(1));
        }
        for f in [AutoMem::start_over, AutoMem::gate_reset] { let mut m = AutoMem::default(); m.keep_start(1, 0.0); f(&mut m, 1); assert!(!m.start_stands(1)); }
        // Set back to "to do" right after it was written: not held for good.
        let mut m = AutoMem::default();
        m.keep_start(1, 0.0);
        m.start_written(1, 1e3);
        assert!(m.starts_due(&todo, &chat(ChatState::Busy), 1e3 + UNDONE_MS).is_empty() && m.starts.is_empty());
    }

    #[test]
    fn a_step_that_could_not_be_reopened_or_merged_holds_what_depends_on_it() {
        let b = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [x] 1. one\nFiles: a.rs\n\n## [ ] 2. two\nFiles: b.rs\n\n# Stage 2: b\n## [ ] 3. three\nFiles: c.rs\n");
        let started = |acts: Vec<AutoAct>| -> Vec<u32> { acts.into_iter().flat_map(|a| match a { AutoAct::Start(v) => v.into_iter().map(|h| h.id).collect(), AutoAct::Continue(_) => vec![] }).collect() };
        let t = b.tasks(|_| None);
        for undone in [false, true] {
            let mut m = AutoMem::default();
            auto_step(&mut m, &b, &t, true, None, false, 0.0);
            m.gate_begin(1, &ctx("cargo test"), 1.0);
            m.gate_pause(1, STOPPED, 2.0);
            if undone { m.keep_undone(1, crate::gate::Action::Done, false, 2.0, 3.0); } else { m.keep_reopen(1, 3.0); }
            auto_step(&mut m, &b, &t, true, None, false, 1e3);
            assert_eq!(started(auto_step(&mut m, &b, &t, true, None, false, 1e3 + ADVANCE_SETTLE_MS)), [2], "undone: {undone}");
            m.undone_over(1);
            m.reopen_over(1);
            auto_step(&mut m, &b, &t, true, None, false, 100e3);
            assert_eq!(started(auto_step(&mut m, &b, &t, true, None, false, 100e3 + ADVANCE_SETTLE_MS)), [3]);
        }
    }

    #[test]
    fn start_that_could_not_be_tried_comes_again() {
        let b = parse("# Board: t\n## [ ] 1. one\n");
        let t = b.tasks(|_| None);
        let start = |acts: Vec<AutoAct>| match acts.into_iter().next() { Some(AutoAct::Start(v)) => v, _ => vec![] };
        // By auto-advance.
        let mut m = AutoMem::default();
        auto_step(&mut m, &b, &t, true, None, false, 0.0);
        auto_step(&mut m, &b, &t, true, None, false, 1e3);
        let at = 1e3 + ADVANCE_SETTLE_MS;
        assert_eq!(start(auto_step(&mut m, &b, &t, true, None, false, at)).len(), 1);
        m.start_again(1, None, None, at);
        auto_step(&mut m, &b, &t, true, None, false, at + 1e3);
        let h = start(auto_step(&mut m, &b, &t, true, None, false, at + 1e3 + ADVANCE_SETTLE_MS));
        assert!(h.len() == 1 && h[0].auto, "{h:?}");
        // Clicked while a pause held it, auto-advance off.
        let mut m = AutoMem::default();
        auto_step(&mut m, &b, &t, false, None, false, 0.0);
        m.start_again(1, Some("plan".into()), Some("opus".into()), 1e3);
        assert!(auto_step(&mut m, &b, &t, false, None, false, 2e3).is_empty(), "not at once");
        let h = start(auto_step(&mut m, &b, &t, false, None, false, 1e3 + UNDONE_MS));
        assert!(h.len() == 1 && !h[0].auto && h[0].mode.as_deref() == Some("plan") && h[0].model.as_deref() == Some("opus"), "{h:?}");
    }

    #[test]
    fn board_lines() {
        let b = parse(BOARD);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!((b.shared_checks, b.check_timeout, b.check_for(1), b.check_for(3)), (true, Some(25 * 60), Some("cargo test"), Some("npm test")));
        let plain = parse("# Board: t\nCheck: cargo test\n\n## [ ] 1. one\nChecks: shared\nCheck-timeout: 5m\n");
        assert_eq!((plain.shared_checks, plain.check_timeout), (false, None), "only in the notes, not in a step");
        for (line, want) in [("Check-timeout: 25m", Some(1500)), ("**Check-timeout:** `40 min`", Some(2400)), ("check-timeout: 2h", Some(7200)), ("Check-timeout: 12", Some(720)),
            ("Check-timeout: 0", None), ("Check-timeout: 4h", None), ("Check-timeout: soon", None), ("Check-timeout: 5 parsecs", None), ("Check: cargo test", None), ("Check-timeout:", None)] {
            assert_eq!(timeout_line(line), want, "{line}");
        }
        for (line, want) in [("Context-cap: 150k", Some(150_000)), ("**Context-cap:** `200K`", Some(200_000)), ("context-cap: 1m", Some(1_000_000)), ("Context-cap: off", Some(0)), ("Context-cap: none", Some(0)),
            ("Context-cap: 0", Some(0)), ("Context-cap: 150", None), ("Context-cap: 0k", None), ("Context-cap: big", None), ("Context-cap:", None), ("Check-timeout: 25m", None)] {
            assert_eq!(context_cap_line(line), want, "{line}");
        }
        for (line, want) in [("Clean-links: local/engine", Some(vec!["local/engine"])), ("**Clean-links:** `.\\local\\My engine\\`, node_modules, Node_modules/", Some(vec!["local/My engine", "node_modules"])),
            ("Clean-links:", None), ("Clean-links: C:/x", None), ("Clean-links: /x", None), ("Clean-links: a/../../x", None), ("Clean-links: .", None), ("Clean-links: a, .git", None), ("Clean-links: .worktrees/board-1", None), ("Clean-links: .worktrees./x", None),
            ("Clean-links: a/*", None), ("Clean-links: a//b", None), ("Links: a", None)] {
            assert_eq!(clean_links_line(line), want.map(|w| w.into_iter().map(String::from).collect()), "{line}");
        }
        assert_eq!((parse("# Board: t\nClean-links: a\n\n## [ ] 1. one\n").clean_links, parse("# Board: t\n\n## [ ] 1. one\nClean-links: a\n").clean_links), (vec!["a".to_string()], vec![]), "only in the notes");
        assert_eq!((b.context_cap, parse("# Board: t\nContext-cap: 80k\n\n## [ ] 1. one\n").context_cap, parse("# Board: t\n\n## [ ] 1. one\nContext-cap: 80k\n").context_cap), (None, Some(80_000), None), "only in the notes");
        for (line, want) in [("Checks: shared", true), ("**Checks:** `shared`", true), ("checks: SHARED", true), ("Checks: each", false), ("Check: shared", false), ("Checks:", false), ("Some Checks: shared", false)] {
            assert_eq!(shared_line(line), want, "{line}");
        }
    }

    #[test]
    fn a_run_that_never_reports_back_frees_the_slot_after_its_limit() {
        let b = parse(BOARD);
        let mut m = AutoMem::default();
        m.gate_queue(1, &ctx("cargo test"), 10.0);
        m.gate_queue(2, &ctx("cargo test"), 20.0);
        let r = m.next_run(&b, 1500, 100.0).unwrap();
        let limit_ms = (1500 + LOST_GRACE_SECS) as f64 * 1000.0;
        let give_up = |m: &mut AutoMem, from: f64, to: f64| { let mut t = from; while t < to { let v = m.reclaim_lost_run(t); if !v.is_empty() { return Some((v, t)); } t += 5e3; } None };
        assert!(give_up(&mut m, 100.0, 100.0 + limit_ms).is_none() && m.run.is_some(), "not before its limit and the grace");
        let mut told = m.clone();
        told.run_told(r.seq);
        assert!(give_up(&mut told, 100.0 + limit_ms, 100.0 + 9.0 * limit_ms).is_none(), "its result only waits for the job worker");
        m.gate_queue(3, &ctx("cargo test"), 30.0);
        assert_eq!(give_up(&mut m, 100.0 + limit_ms, 2.0 * limit_ms).unwrap().0, vec![1, 2]);
        assert!(m.run.is_none() && r.cancel.load(std::sync::atomic::Ordering::Relaxed));
        assert_eq!([1, 2, 3].map(|id| phase(&m, id)), [CheckPhase::Paused(LOST.into()), CheckPhase::Paused(LOST.into()), CheckPhase::Queued]);
        assert_eq!(m.next_run(&b, 1500, 200.0e6).unwrap().steps, vec![(3, 30.0)], "the next one runs");
        assert!(m.reclaim_lost_run(201.0e6).is_empty());
    }

    /// A step's own check whose thread hangs: with little memory it held up every check behind it, and its step showed as running for good.
    #[test]
    fn a_steps_own_check_that_never_reports_back_is_given_up_too() {
        let b = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [~] 1. one\nFiles: a.rs\n\n## [~] 2. two\nFiles: b.rs\n\n## [~] 3. three\nFiles: c.rs\n");
        let (none, grace) = (std::collections::HashMap::new(), LOST_GRACE_SECS as f64 * 1000.0);
        let mut m = AutoMem { low_mem: true, ..Default::default() };
        for id in [1, 2] { assert!(!m.solo_ask(id, &ctx("cargo test"), id as f64)); }
        m.low_mem = false;
        assert_eq!(m.next_solo(&b, &none, 1e3).unwrap().0, 1);
        let own = m.solo_begin(1, 600, 1e3);
        // (A look every 5 s: when it is given up, if it is.)
        let give_up = |m: &mut AutoMem, from: f64, to: f64| { let mut t = from; while t < to { let v = m.reclaim_lost_solos(t); if !v.is_empty() { return Some((v, t)); } t += 5e3; } None };
        // Its limit is over at 601 s. The PC sleeps before that and once more after it: only what the looks saw counts, its thread slept too.
        assert!(m.reclaim_lost_solos(600e3).is_empty() && give_up(&mut m, 9000e3, 9000e3 + grace / 2.0).is_none());
        assert!(give_up(&mut m, 20000e3, 20000e3 + grace / 3.0).is_none());
        // It waits for the clean copy, then goes on with its second run: this starts again.
        m.solo_waiting(1, &own);
        assert!(give_up(&mut m, 21000e3, 21000e3 + grace).is_none());
        m.solo_limit(1, &own, 600, 22000e3);
        assert!(give_up(&mut m, 22000e3, 22600e3 + grace).is_none() && m.next_solo(&b, &none, 22600e3 + grace).is_none(), "it still holds up the other one");
        // Its result only waits for the job worker: not lost, however long that takes.
        let mut told = m.clone();
        told.solo_told(1, &own);
        assert!(give_up(&mut told, 22600e3 + grace, 40000e3).is_none() && told.solo_end(1, &own));
        assert_eq!(give_up(&mut m, 22600e3 + grace, 40000e3).unwrap().0, vec![1]);
        assert!(phase(&m, 1) == CheckPhase::Paused(LOST.into()) && own.load(std::sync::atomic::Ordering::Relaxed) && m.solo_running().is_empty());
        assert!(!m.solo_passed(1, &own) && !m.solo_end(1, &own), "it comes back after all: its result is nobody's");
        assert_eq!(m.next_solo(&b, &none, 40001e3).unwrap().0, 2, "the next one runs");
        assert!(m.reclaim_lost_solos(40002e3).is_empty());
    }

    #[test]
    fn checks_take_turns_and_one_run_stands_for_the_same_command() {
        let b = parse(BOARD);
        let mut m = AutoMem::default();
        m.gate_queue(2, &ctx("cargo test"), 10.0);
        m.gate_queue(1, &ctx("cargo test"), 20.0);
        m.gate_queue(3, &ctx("npm test"), 30.0);
        m.gate_queue(4, &ctx("cargo test"), 40.0);
        assert!([1, 2, 3, 4].iter().all(|id| phase(&m, *id) == CheckPhase::Queued));
        let r = m.next_run(&b, 1500, 100.0).expect("a run starts");
        assert_eq!((r.steps.clone(), r.command.as_str(), r.limit_secs, r.started), (vec![(2, 10.0), (1, 20.0)], "cargo test", 1500, 100.0), "longest wait first; another command and a worktree step are not in it");
        assert_eq!([1, 2, 3, 4].map(|id| phase(&m, id)), [CheckPhase::Running, CheckPhase::Running, CheckPhase::Queued, CheckPhase::Queued]);
        // One at a time: nothing else starts, and a step that asks now waits for the run after this one.
        assert!(m.next_run(&b, 1500, 101.0).is_none());
        m.gates.remove(&1);
        m.gate_queue(1, &ctx("cargo test"), 102.0);
        assert!(m.next_run(&b, 1500, 103.0).is_none() && phase(&m, 1) == CheckPhase::Queued);
        // A run that isn't the one holding the slot can't free it.
        m.run_end(r.seq + 7, None);
        assert!(m.run.is_some());
        m.run_end(r.seq, Some(480));
        assert!(m.run.is_none() && m.pass_secs == [480]);
        let r2 = m.next_run(&b, 600, 200.0).unwrap();
        assert_eq!((r2.steps.clone(), r2.command.as_str()), (vec![(3, 30.0)], "npm test"));
        assert!(r2.seq != r.seq);
        m.run_end(r2.seq, None);
        let r3 = m.next_run(&b, 600, 300.0).unwrap();
        assert_eq!(r3.steps, vec![(4, 40.0)], "a worktree step runs alone, in its own folder");
        m.run_end(r3.seq, None);
        assert_eq!(m.next_run(&b, 600, 400.0).unwrap().steps, vec![(1, 102.0)]);
    }

    #[test]
    fn queue_rules() {
        let b = parse(BOARD);
        let mut m = AutoMem::default();
        // Running or being reviewed: asking again changes nothing. Passed: starts over.
        m.gate_begin(1, &ctx("cargo test"), 1.0);
        m.gate_queue(1, &ctx("cargo test"), 2.0);
        assert_eq!((phase(&m, 1), m.gates[&1].at), (CheckPhase::Running, 1.0));
        assert!(m.gate_reviewing(1, 3.0));
        m.gate_queue(1, &ctx("cargo test"), 4.0);
        assert_eq!(phase(&m, 1), CheckPhase::Reviewing);
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Passed;
        m.gates.get_mut(&1).unwrap().attempt.fixes = 2;
        m.gate_queue(1, &ctx("cargo test"), 5.0);
        assert_eq!((phase(&m, 1), m.gates[&1].attempt.fixes), (CheckPhase::Queued, 0));
        // The gate's "run it again" puts a running gate back in the queue, fix rounds kept.
        m.gate_begin(2, &ctx("cargo test"), 6.0);
        m.gates.get_mut(&2).unwrap().attempt.fixes = 1;
        m.gate_requeue(2, 7.0);
        assert_eq!((phase(&m, 2), m.gates[&2].attempt.fixes), (CheckPhase::Queued, 1));
        // A step that is no longer on the board is never run.
        m.gate_queue(9, &ctx("cargo test"), 0.5);
        assert_eq!(m.next_run(&b, 600, 8.0).unwrap().steps, vec![(1, 5.0), (2, 7.0)]);
        // Not this step's failure: it waits with the result; only a step of the run can.
        m.gate_wait(1, bad(), 9.0);
        m.gate_wait(9, bad(), 9.0);
        assert_eq!((phase(&m, 1), m.gates[&1].result.clone(), phase(&m, 9)), (CheckPhase::Waiting, Some(bad()), CheckPhase::Queued));
        // The times of the last passing runs: the newest `PASS_KEPT`.
        for s in 1..=8 { m.run_end(0, Some(s * 60)); }
        assert_eq!(m.pass_secs, [240, 300, 360, 420, 480]);
    }

    #[test]
    fn restart_puts_cut_short_checks_back_in_the_queue() {
        let mut m = AutoMem::default();
        for (id, why) in [(1, RESTARTED), (2, "the reviewer says: look"), (3, RESTARTED), (4, STOPPED)] { m.gate_begin(id, &ctx("cargo test"), 1.0); m.gate_pause(id, why, 2.0); }
        let none = std::collections::HashMap::new();
        // Not while a step is still fixing a failed check (one of these may have been waiting for it).
        m.gate_begin(8, &ctx("cargo test"), 1.0);
        m.gates.get_mut(&8).unwrap().phase = CheckPhase::Fixing;
        assert!(!m.requeue_restarted(|_| true, &std::collections::HashMap::from([(8, ChatState::Busy)]), 100e3) && phase(&m, 1) == CheckPhase::Paused(RESTARTED.into()));
        m.gates.remove(&8);
        assert!(m.requeue_restarted(|id| id != 3, &none, 5.0));
        assert_eq!([1, 2, 3, 4].map(|id| phase(&m, id)), [CheckPhase::Queued, CheckPhase::Paused("the reviewer says: look".into()), CheckPhase::Paused(RESTARTED.into()), CheckPhase::Paused(STOPPED.into())], "only a restart's pause, and only with a check to run");
        assert!(m.requeue_restarted(|_| true, &none, 6.0) && phase(&m, 3) == CheckPhase::Queued);
    }

    #[test]
    fn a_waiting_step_is_checked_with_the_step_that_fixes_not_before_it() {
        use ChatState as C;
        let b = parse(BOARD);
        let chats = |one: C| std::collections::HashMap::from([(1u32, one), (2u32, C::Finished)]);
        let mut m = AutoMem::default();
        // Steps 1 and 2 were checked in one run; it failed in step 1's file: 1 fixes (prompt sent at 0), 2 waits.
        for id in [1, 2] { m.gate_begin(id, &ctx("cargo test"), 0.0); }
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Fixing;
        m.gate_wait(2, bad(), 0.0);
        let look = |m: &mut AutoMem, c: &std::collections::HashMap<u32, C>, now: f64| -> Option<Run> {
            m.siblings_busy = c.values().any(|x| *x == C::Busy);
            for act in gate_look(m, &b, c, true, now) { if let GateAct::Check { id, command } = act { m.shared_ask(id, &ctx(&command), c, now); } }
            m.next_run(&b, 600, now)
        };
        // The fix prompt is on its way (chat 1 not working yet), then chat 1 works, then it has just finished: step 2 is never run alone.
        assert!(look(&mut m, &chats(C::Finished), 15e3).is_none(), "the fix's chat gets time to start");
        assert!(look(&mut m, &chats(C::Busy), 20e3).is_none());
        assert!(look(&mut m, &chats(C::Busy), 300e3).is_none());
        assert!(look(&mut m, &chats(C::Finished), 301e3).is_none() && phase(&m, 2) == CheckPhase::Waiting, "chat 1 just finished: its check isn't asked for yet");
        let r = look(&mut m, &chats(C::Finished), 301e3 + GATE_SETTLE_MS).expect("one run for both");
        assert_eq!(r.steps.iter().map(|s| s.0).collect::<Vec<_>>(), [2, 1], "the step that waited keeps the failed run's time");
        // The step that had the fix is paused for the user instead (nobody is at it any more): the waiting step is checked.
        let mut m = AutoMem::default();
        for id in [1, 2] { m.gate_begin(id, &ctx("cargo test"), 0.0); }
        m.gate_pause(1, "the check still fails after the fixes; already at the top effort on Opus", 0.0);
        m.gate_wait(2, bad(), 0.0);
        assert_eq!(look(&mut m, &chats(C::Finished), 60e3).map(|r| r.steps), Some(vec![(2, 0.0)]));
        // While a step fixes, no run starts at all: a step that finished meanwhile would run on the unfixed tree and be blamed.
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx("cargo test"), 0.0);
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Fixing;
        m.gate_queue(2, &ctx("cargo test"), 1.0);
        assert!(m.next_run_when_clear(&b, &chats(C::Busy), 600, 60e3).is_none() && phase(&m, 2) == CheckPhase::Queued);
        m.gate_queue(1, &ctx("cargo test"), 70e3);
        assert_eq!(m.next_run_when_clear(&b, &chats(C::Finished), 600, 70e3).map(|r| r.steps), Some(vec![(2, 1.0), (1, 70e3)]));
        // A step in its own worktree doesn't wait for a fix in the project folder, and a fix in a worktree holds nobody.
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx("cargo test"), 0.0);
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Fixing;
        m.gate_queue(2, &ctx("cargo test"), 1.0);
        m.gate_queue(4, &ctx("cargo test"), 2.0);
        assert_eq!(m.fixing_main(&b, &chats(C::Busy), 60e3), [1]);
        let r = m.next_run_when_clear(&b, &chats(C::Busy), 600, 60e3).expect("the worktree step runs");
        assert_eq!((r.steps.clone(), phase(&m, 2)), (vec![(4, 2.0)], CheckPhase::Queued));
        m.run_end(r.seq, None);
        let mut m = AutoMem::default();
        m.gate_begin(4, &ctx("cargo test"), 0.0);
        m.gates.get_mut(&4).unwrap().phase = CheckPhase::Fixing;
        m.gate_queue(2, &ctx("cargo test"), 1.0);
        let wt = std::collections::HashMap::from([(4u32, C::Busy), (2u32, C::Finished)]);
        assert!(m.fixing_main(&b, &wt, 60e3).is_empty() && m.next_run_when_clear(&b, &wt, 600, 60e3).is_some());
        // A step that waited keeps the failed run's time, so the step that fixed counts as the one that finished last.
        let mut m = AutoMem::default();
        for id in [1, 2] { m.gate_begin(id, &ctx("cargo test"), 0.0); }
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Fixing;
        m.gate_wait(2, bad(), 5.0);
        m.gate_queue(2, &ctx("cargo test"), 99.0);
        m.gate_queue(1, &ctx("cargo test"), 99.0);
        assert_eq!((m.gates[&2].at, m.gates[&1].at), (5.0, 99.0));
        // A fix whose chat is gone or failed holds nobody for ever.
        let mut m = AutoMem::default();
        for id in [1, 2] { m.gate_begin(id, &ctx("cargo test"), 0.0); }
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Fixing;
        m.gate_wait(2, bad(), 0.0);
        assert!(m.fix_under_way(Some(2), &chats(C::Failed), 10e3) && !m.fix_under_way(Some(2), &chats(C::Failed), 40e3) && !m.fix_under_way(Some(1), &chats(C::Busy), 40e3));
        assert!(m.fix_under_way(Some(2), &chats(C::LimitHit), 40e3) && m.fix_under_way(Some(2), &chats(C::NeedsYou), 40e3));
        // Its chat was seen working and is then deleted: nothing is coming from it.
        gate_look(&mut m, &b, &chats(C::Busy), true, 41e3);
        assert!(m.fix_under_way(Some(2), &chats(C::Finished), 42e3), "just finished: its check is about to be asked for");
        assert!(!m.fix_under_way(Some(2), &std::collections::HashMap::from([(2u32, C::Finished)]), 43e3));
    }

    #[test]
    fn stale_results_and_reset_steps() {
        let b = parse(BOARD);
        let mut m = AutoMem::default();
        m.gate_queue(1, &ctx("cargo test"), 1.0);
        m.gate_queue(2, &ctx("cargo test"), 2.0);
        let r = m.next_run(&b, 600, 10.0).unwrap();
        assert!(m.run_covers(r.seq, 1) && m.run_covers(r.seq, 2) && !m.run_covers(r.seq, 3));
        // Step 1 was started afresh during the run and waits again: the old run's result is not its to take.
        m.gate_reset(1);
        m.gate_queue(1, &ctx("cargo test"), 20.0);
        assert!(!m.run_covers(r.seq, 1) && m.run_covers(r.seq, 2));
        // ...also not once a newer run stands for it.
        m.run_end(r.seq, Some(60));
        let r2 = m.next_run(&b, 600, 30.0).unwrap();
        assert!(!m.run_covers(r.seq, 1) && m.run_covers(r2.seq, 1));
        m.run_end(r2.seq, None);
        // ...nor once that newer run is over too, or the step's check was started the plain way.
        assert!(!m.run_covers(r.seq, 1) && m.run_covers(r2.seq, 1));
        m.gate_begin(2, &ctx("cargo test"), 31.0);
        assert!(!m.run_covers(r.seq, 2) && !m.run_covers(r2.seq, 2));
        // A step set back to "to do" is never run (its gate goes, also one a restart paused); one whose check line was taken out is left
        // for the backend. The command is the board's as it is now.
        let todo = parse(&BOARD.replace("## [~] 2. two", "## [ ] 2. two").replace("Check: npm test\n", "Check: none\n").replace("Check: cargo test", "Check: cargo test --all"));
        let mut m = AutoMem::default();
        for id in [1, 2, 3] { m.gate_queue(id, &ctx("cargo test"), id as f64); }
        assert_eq!(m.unchecked_queued(&todo, &Default::default()), [3]);
        assert!(m.unchecked_queued(&todo, &std::collections::HashMap::from([(3, ChatState::Busy)])).is_empty(), "not while its chat works again");
        let r = m.next_run(&todo, 600, 40.0).unwrap();
        assert_eq!((r.steps.clone(), r.command.as_str(), m.gates.contains_key(&2), phase(&m, 3)), (vec![(1, 1.0)], "cargo test --all", false, CheckPhase::Queued));
        m.run_end(r.seq, None);
        m.gate_begin(2, &ctx("cargo test"), 41.0);
        m.gate_pause(2, RESTARTED, 42.0);
        m.drop_reset(&todo);
        assert!(!m.gates.contains_key(&2));
        // A board file with an error decides nothing and drops nothing.
        let mut bad_board = parse(BOARD);
        bad_board.errors.push("Step 1 appears twice".into());
        let mut m = AutoMem::default();
        m.gate_queue(1, &ctx("cargo test"), 1.0);
        assert!(m.next_run(&bad_board, 600, 2.0).is_none() && phase(&m, 1) == CheckPhase::Queued);
        // A run whose command failed keeps the slot but is over.
        let r = m.next_run(&b, 600, 3.0).unwrap();
        m.run_over(r.seq + 1);
        assert!(!m.run.as_ref().unwrap().over);
        m.run_over(r.seq);
        assert!(m.run.as_ref().unwrap().over && m.next_run(&b, 600, 4.0).is_none());
    }

    /// The chat worked on while its check ran and that result was dropped: checked again after its next finish, with nothing counted.
    #[test]
    fn an_outdated_check_runs_again_after_the_chats_next_finish() {
        use crate::gate::{Action, End, Verdict};
        use ChatState as C;
        let b = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [~] 1. one\nFiles: a.rs\n");
        let done = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [x] 1. one\nFiles: a.rs\n");
        let one = |c| std::collections::HashMap::from([(1, c)]);
        let run = || vec![GateAct::Check { id: 1, command: "cargo test".into() }];
        // Its first turn ends and the check begins; `b` = the board while the chat is at the next turn.
        let checking = |b: &Board| {
            let mut m = AutoMem::default();
            for (c, t) in [(C::Busy, 0.0), (C::Finished, 1e3)] { assert!(gate_look(&mut m, b, &one(c), true, t).is_empty()); }
            assert_eq!(gate_look(&mut m, b, &one(C::Finished), true, 1e3 + GATE_SETTLE_MS), run());
            m.gate_begin(1, &ctx("cargo test"), 20e3);
            m
        };
        // It finished again before the result came, which the look dropped.
        let mut m = checking(&b);
        gate_look(&mut m, &b, &one(C::Busy), true, 30e3);
        for t in [40e3, 40e3 + GATE_SETTLE_MS] { assert!(gate_look(&mut m, &b, &one(C::Finished), true, t).is_empty()); }
        assert!(m.gate_reviewing(1, 55e3) && m.checked_from(1) == Some(20e3), "the reviewer's turn doesn't move the check's begin");
        m.gate_outdated(1, true, 60e3);
        assert_eq!((phase(&m, 1), m.gates[&1].attempt.fixes, m.gates[&1].attempt.asks, m.gates[&1].result.is_none()), (CheckPhase::Fixing, 0, 0, true));
        assert!(m.saved_look().worked == [1], "a restart knows it too");
        assert!(gate_look(&mut m, &b, &one(C::Finished), true, 61e3).is_empty());
        assert_eq!(gate_look(&mut m, &b, &one(C::Finished), true, 61e3 + GATE_SETTLE_MS), run());
        // It is still at work when the result comes.
        let mut m = checking(&b);
        gate_look(&mut m, &b, &one(C::Busy), true, 30e3);
        m.gate_outdated(1, true, 60e3);
        for (c, t) in [(C::Busy, 90e3), (C::Finished, 100e3)] { assert!(gate_look(&mut m, &b, &one(c), true, t).is_empty()); }
        assert_eq!(gate_look(&mut m, &b, &one(C::Finished), true, 100e3 + GATE_SETTLE_MS), run());
        // Its chat ends in an error after that: with auto-advance off, or in a step that is done, nothing would follow, so it waits for the user.
        for (b, auto) in [(&b, false), (&done, true)] {
            let mut m = checking(b);
            gate_look(&mut m, b, &one(C::Busy), auto, 30e3);
            m.gate_outdated(1, true, 60e3);
            assert!(m.gates[&1].runs_again());
            for t in [70e3, 70e3 + GATE_SETTLE_MS] { assert!(gate_look(&mut m, b, &one(C::Failed), auto, t).is_empty()); }
            assert_eq!(phase(&m, 1), CheckPhase::Paused(CHAT_ENDED.into()));
            // The user has it go on: checked when it is done.
            gate_look(&mut m, b, &one(C::Busy), auto, 100e3);
            for t in [110e3, 110e3 + GATE_SETTLE_MS] { assert_eq!(gate_look(&mut m, b, &one(C::Finished), auto, t), if t > 110e3 { run() } else { vec![] }); }
        }
        // Its chat had ticked it off at the fix: it is opened again, and what the chat does next is no follow-up, so the reviewer reads it.
        let mut m = checking(&b);
        m.gate_decide(1, End::Finished, Some(bad()), &ctx("cargo test"), 25e3);
        gate_look(&mut m, &done, &one(C::Busy), true, 30e3);
        for t in [70e3, 70e3 + GATE_SETTLE_MS] { assert!(gate_look(&mut m, &done, &one(C::Failed), true, t).is_empty()); }
        assert_eq!(m.reopen_due(&done, 90e3), [1]);
        // Ticked off by hand meanwhile: a question in its chat after that is a follow-up, and the tick stays.
        let mut hand = m.clone();
        assert!(hand.user_done(1) && !hand.gates.contains_key(&1));
        gate_look(&mut hand, &done, &one(C::Busy), true, 100e3);
        for t in [110e3, 110e3 + GATE_SETTLE_MS] { assert!(gate_look(&mut hand, &done, &one(C::Failed), true, t).is_empty()); }
        assert!(hand.follow_up(1) && hand.reopen_due(&done, 130e3).is_empty());
        gate_look(&mut m, &done, &one(C::Busy), true, 100e3);
        assert!(phase(&m, 1) == CheckPhase::Fixing && !m.follow_up(1));
        // The same at any fix; with auto-advance on an open step goes on by itself.
        for auto in [false, true] {
            let mut m = checking(&b);
            m.gate_decide(1, End::Finished, Some(bad()), &ctx("cargo test"), 25e3);
            gate_look(&mut m, &b, &one(C::Busy), auto, 30e3);
            assert!(phase(&m, 1) == CheckPhase::Fixing && !m.gates[&1].runs_again());
            gate_look(&mut m, &b, &one(C::Failed), auto, 70e3);
            assert_eq!(gate_look(&mut m, &b, &one(C::Failed), auto, 70e3 + GATE_SETTLE_MS), if auto { vec![GateAct::Stopped(1)] } else { vec![] });
            assert_eq!(phase(&m, 1) == CheckPhase::Paused(CHAT_ENDED.into()), !auto);
        }
        // A result dropped at a fix round takes the older failure with it.
        let mut m = checking(&b);
        m.gate_decide(1, End::Finished, Some(bad()), &ctx("cargo test"), 25e3);
        m.gate_begin(1, &ctx("cargo test"), 50e3);
        m.gate_outdated(1, true, 60e3);
        assert!(m.gates[&1].runs_again() && m.gates[&1].attempt.fixes == 1);
        // Only a question: the result counts, and the finish after it asks for nothing more.
        let mut m = checking(&b);
        gate_look(&mut m, &b, &one(C::Busy), true, 30e3);
        let ok = Some(CheckResult { outcome: Outcome::Exited(0), tail: String::new(), files: vec![] });
        assert_eq!(m.gate_decide_v(1, End::Finished, ok, Some(&Verdict::Done), None, &ctx("cargo test"), 60e3), Action::Done);
        for t in [70e3, 70e3 + GATE_SETTLE_MS] { assert!(gate_look(&mut m, &done, &one(C::Finished), true, t).is_empty()); }
        // Its chat had ticked it off: what it does before the check is through is no follow-up, so the reviewer still reads it.
        let mut m = checking(&b);
        gate_look(&mut m, &done, &one(C::Busy), true, 30e3);
        m.gate_outdated(1, true, 60e3);
        for t in [70e3, 70e3 + GATE_SETTLE_MS] { gate_look(&mut m, &done, &one(C::Finished), true, t); }
        assert!(!m.follow_up(1));
        // In a shared run only that step's part goes.
        let b = parse(BOARD);
        let mut m = AutoMem::default();
        for id in [1, 2] { m.gate_queue(id, &ctx("cargo test"), id as f64); }
        let r = m.next_run(&b, 600, 10.0).unwrap();
        assert_eq!(m.checked_from(1), Some(10.0));
        m.gate_outdated(1, true, 20.0);
        assert!(!m.run_covers(r.seq, 1) && m.run_covers(r.seq, 2) && phase(&m, 2) == CheckPhase::Running);
        // After a pass the others' checks go on while its chat works; after a failure they wait for it, as for any fix.
        assert!(m.fixing_main(&b, &one(C::Busy), 30.0).is_empty());
        m.gate_outdated(1, false, 40.0);
        assert_eq!(m.fixing_main(&b, &one(C::Busy), 50.0), [1]);
        m.gate_reset(1);
        assert_eq!(m.checked_from(1), None);
    }

    #[test]
    fn a_waiting_check_holds_the_next_stage() {
        // Step 1 is done on the board and step 5 just became ready: nothing starts while 1's check is still in the queue.
        let done = BOARD.replace("## [~] 1. one", "## [x] 1. one");
        let (before, after) = (parse(BOARD), parse(&done));
        let tasks = |b: &Board| b.tasks(|_| None);
        let mut m = AutoMem::default();
        assert!(auto_step(&mut m, &before, &tasks(&before), true, None, false, 0.0).is_empty());
        m.gate_queue(1, &ctx("cargo test"), 1.0);
        for t in [1e3, 40e3, 80e3] { assert!(auto_step(&mut m, &after, &tasks(&after), true, None, false, t).is_empty(), "held at {t}"); }
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Passed;
        assert!(auto_step(&mut m, &after, &tasks(&after), true, None, false, 90e3).is_empty(), "the settle time starts once the check is through");
        assert_eq!(auto_step(&mut m, &after, &tasks(&after), true, None, false, 90e3 + ADVANCE_SETTLE_MS), vec![AutoAct::Start(vec![Held { id: 5, auto: true, mode: None, model: None, at: None }])]);
    }

    /// "Resume" is for steps that won't start by themselves: not while the board settles, a start is on its way or a check is being decided.
    #[test]
    fn only_steps_that_stay_put_are_stuck() {
        let b = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [x] 1. one\nFiles: a.rs\n\n## [ ] 2. two\nFiles: b.rs\n\n## [ ] 3. three\nNeeds: 1\nFiles: c.rs\n");
        let t = b.tasks(|_| None);
        let mut m = AutoMem::default();
        let mut look = |m: &mut AutoMem, t: &std::collections::HashMap<u32, Task>, now: f64| { auto_step(m, &b, t, true, None, false, now); m.stuck(&b, t, now) };
        m.gate_queue(1, &ctx("cargo test"), 0.0);
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Running;
        let none: Vec<u32> = vec![];
        assert_eq!(look(&mut m, &t, 0.0), none);
        assert_eq!(look(&mut m, &t, 1e3), none, "2 settles, 3 waits on the check of 1");
        let went = 1e3 + ADVANCE_SETTLE_MS;
        assert_eq!(look(&mut m, &t, went), none, "2 was just started");
        // Its start didn't take: the user's. 3 still waits on the check, however long that runs.
        assert_eq!(look(&mut m, &t, went + STUCK_MS), [2]);
        assert_eq!(look(&mut m, &t, went + 600e3), [2]);
        // The check is through: 3 settles and starts by itself.
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Passed;
        assert_eq!(look(&mut m, &t, went + 601e3), [2]);
        // The chat of 2 came after all, and stopped with the step still [ ]: a new wait, then the user's again.
        let mut run = t.clone();
        run.get_mut(&2).unwrap().state = TaskState::Running;
        assert_eq!(look(&mut m, &run, went + 602e3), none);
        let mut old = t.clone();
        old.get_mut(&2).unwrap().session = Some("s".into());
        assert_eq!(look(&mut m, &old, went + 603e3), none);
        assert!(look(&mut m, &old, went + 603e3 + STUCK_MS).contains(&2));
        // One whose old chat stopped, held by a check too: not offered ahead of the check, but at once after it.
        let mut m = AutoMem::default();
        let mut old = t.clone();
        old.get_mut(&3).unwrap().session = Some("s".into());
        m.gate_queue(1, &ctx("cargo test"), 0.0);
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Running;
        look(&mut m, &old, 0.0);
        assert!(!look(&mut m, &old, 10.0 * STUCK_MS).contains(&3));
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Passed;
        assert!(look(&mut m, &old, 10.0 * STUCK_MS + 1e3).contains(&3));
        // A stage with a step for the user to sort out: what is ready in it stands still too.
        let mut m = AutoMem::default();
        let mut failed = t.clone();
        failed.get_mut(&2).unwrap().state = TaskState::Failed;
        look(&mut m, &failed, 0.0);
        assert_eq!(look(&mut m, &failed, STUCK_MS), [3]);
    }

    #[test]
    fn a_waiting_check_holds_only_what_depends_on_it() {
        use ChatState as C;
        // Step 1's check waits. 2 (own files) and 3 (no link to 1) could start; 4 shares a file with 1, 5 needs 1, 7 is a stage later.
        let raw = "# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [x] 1. one\nFiles: a.rs\n\n## [ ] 2. two\nFiles: b.rs\n\n## [ ] 3. three\nNeeds: none\nFiles: c.rs\n\n## [ ] 4. four\nFiles: a.rs, d.rs\n\n## [ ] 5. five\nNeeds: 1\nFiles: e.rs\n\n# Stage 2: b\n## [ ] 7. seven\nFiles: g.rs\n";
        let started = |acts: Vec<AutoAct>| -> Vec<u32> { acts.into_iter().flat_map(|a| match a { AutoAct::Start(v) => v.into_iter().map(|h| h.id).collect(), AutoAct::Continue(_) => vec![] }).collect() };
        for phase in [CheckPhase::Queued, CheckPhase::Running, CheckPhase::Reviewing, CheckPhase::Waiting] {
            let (b, mut m) = (parse(raw), AutoMem::default());
            let t = b.tasks(|_| None);
            assert!([2, 3, 4, 5, 7].iter().all(|id| t[id].state == TaskState::Ready));
            auto_step(&mut m, &b, &t, true, None, false, 0.0);
            m.gate_queue(1, &ctx("cargo test"), 1.0);
            m.gates.get_mut(&1).unwrap().phase = phase.clone();
            assert!(auto_step(&mut m, &b, &t, true, None, false, 1e3).is_empty());
            assert_eq!(started(auto_step(&mut m, &b, &t, true, None, false, 1e3 + ADVANCE_SETTLE_MS)), [2, 3], "{phase:?}");
            assert!(auto_step(&mut m, &b, &t, true, None, false, 100e3).is_empty(), "the rest is held");
            m.gates.get_mut(&1).unwrap().phase = CheckPhase::Passed;
            assert!(auto_step(&mut m, &b, &t, true, None, false, 200e3).is_empty(), "the settle time starts once the check is through");
            assert_eq!(started(auto_step(&mut m, &b, &t, true, None, false, 200e3 + ADVANCE_SETTLE_MS)), [4, 5, 7]);
        }
        // The same while step 1 isn't ticked off yet (its chat finished, the dashboard has its check in hand): that isn't the user's to sort out.
        let b = parse(&raw.replace("## [x] 1.", "## [~] 1."));
        let t = b.tasks(|id| (id == 1).then(|| ("s1".to_string(), C::Finished)));
        assert_eq!(t[&1].state, TaskState::Check);
        let mut m = AutoMem::default();
        auto_step(&mut m, &b, &t, true, None, false, 0.0);
        m.gate_queue(1, &ctx("cargo test"), 1.0);
        auto_step(&mut m, &b, &t, true, None, false, 1e3);
        assert_eq!(started(auto_step(&mut m, &b, &t, true, None, false, 1e3 + ADVANCE_SETTLE_MS)), [2, 3]);
        // Once it waits for the user, it holds its stage as before.
        let mut m = AutoMem::default();
        auto_step(&mut m, &b, &t, true, None, false, 0.0);
        m.gate_queue(1, &ctx("cargo test"), 1.0);
        m.gate_pause(1, "why", 2.0);
        auto_step(&mut m, &b, &t, true, None, false, 1e3);
        assert!(!started(auto_step(&mut m, &b, &t, true, None, false, 1e3 + ADVANCE_SETTLE_MS)).contains(&2));
    }

    /// An API error in a step's chat, over and over: the same chat carries on, the count is of errors in a row, and the user starts it afresh.
    #[test]
    fn api_errors_in_a_row_are_counted_until_a_turn_ends_normally() {
        use {crate::gate::{Action, End, MAX_RESUMES}, ChatState as C};
        let b = parse("# Board: t\nCheck: cargo test\n\n## [~] 1. one\nFiles: a.rs\n");
        let one = |c: C| std::collections::HashMap::from([(1u32, c)]);
        let c = ctx("cargo test");
        // The chat works, then looks `end` long enough: what the look says.
        let turn = |m: &mut AutoMem, end: C, now: f64| { gate_look(m, &b, &one(C::Busy), true, now); gate_look(m, &b, &one(end), true, now + 1.0); gate_look(m, &b, &one(end), true, now + 1.0 + GATE_SETTLE_MS) };
        let mut m = AutoMem::default();
        for i in 0..MAX_RESUMES {
            assert_eq!(turn(&mut m, C::Failed, i as f64 * 1e5), [GateAct::Stopped(1)]);
            assert_eq!(m.gate_decide(1, End::ApiError, None, &c, 0.0), Action::Resume);
            assert_eq!((phase(&m, 1), m.gates[&1].retries), (CheckPhase::Retrying, 0), "no level up");
        }
        // It got through once: the next error counts from the start.
        let mut ok = m.clone();
        assert!(matches!(turn(&mut ok, C::Finished, 1e6).as_slice(), [GateAct::Check { .. }]));
        assert!(matches!(ok.gate_decide(1, End::Finished, Some(bad()), &c, 1e6), Action::Fix { .. }));
        assert_eq!(ok.gate_decide(1, End::ApiError, None, &c, 1e6), Action::Resume);
        assert_eq!(ok.gates[&1].attempt.resumes, 1);
        // It didn't: the step waits for the user, whose "Retry" gives it its tries back.
        turn(&mut m, C::Failed, 1e6);
        assert!(matches!(m.gate_decide(1, End::ApiError, None, &c, 1e6), Action::Pause { .. }));
        turn(&mut m, C::Failed, 2e6);
        assert_eq!(m.gate_decide(1, End::ApiError, None, &c, 2e6), Action::Resume);
    }

    /// With no check and no reviewer nothing follows a chat that carried on and finished: the step is the user's to look at, not "in hand".
    #[test]
    fn a_resumed_chat_with_nothing_to_check_leaves_no_gate_behind() {
        use {crate::gate::End, ChatState as C};
        let b = parse("# Board: t\n\n## [~] 1. one\nFiles: a.rs\n");
        let one = |c: C| std::collections::HashMap::from([(1u32, c)]);
        let mut m = AutoMem::default();
        m.gate_decide(1, End::ApiError, None, &ctx(""), 0.0);
        gate_look(&mut m, &b, &one(C::Busy), true, 1.0);
        gate_look(&mut m, &b, &one(C::Finished), true, 2.0);
        assert!(gate_look(&mut m, &b, &one(C::Finished), true, 2.0 + GATE_SETTLE_MS).is_empty());
        assert!(!check_pending(TaskState::Check, m.gates.get(&1)));
    }

    /// A step held by a check that starts and ends within the settle time of another look waits the whole settle time again.
    #[test]
    fn a_check_that_comes_and_goes_restarts_the_settle_time() {
        let b = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [x] 1. one\nFiles: a.rs\n\n# Stage 2: b\n## [ ] 2. two\nFiles: b.rs\n");
        let (t, mut m) = (b.tasks(|_| None), AutoMem::default());
        auto_step(&mut m, &b, &t, true, None, false, 0.0);
        assert!(auto_step(&mut m, &b, &t, true, None, false, 1e3).is_empty(), "settling");
        m.gate_queue(1, &ctx("cargo test"), 2e3);
        assert!(auto_step(&mut m, &b, &t, true, None, false, 3e3).is_empty());
        m.gates.get_mut(&1).unwrap().phase = CheckPhase::Passed;
        assert!(auto_step(&mut m, &b, &t, true, None, false, 35e3).is_empty());
        assert!(auto_step(&mut m, &b, &t, true, None, false, 34e3 + ADVANCE_SETTLE_MS).is_empty());
        assert!(!auto_step(&mut m, &b, &t, true, None, false, 35e3 + ADVANCE_SETTLE_MS).is_empty());
    }

    /// A paused check is taken up again once the step's chat has said "done" after it, also when no look saw that turn working.
    #[test]
    fn a_paused_check_is_taken_up_when_its_chat_ends_with_done() {
        use ChatState as C;
        let b = parse("# Board: t\nCheck: cargo test\n\n## [~] 1. one\nFiles: a.rs\n");
        let one = |c: C| std::collections::HashMap::from([(1u32, c)]);
        let done = |at: f64| std::collections::HashMap::from([(1u32, at)]);
        let check = || vec![GateAct::Check { id: 1, command: "cargo test".into() }];
        let paused = |why: &str| { let mut m = AutoMem::default(); m.gate_begin(1, &ctx("cargo test"), 100e3); m.gate_pause(1, why, 200e3); m.gates.get_mut(&1).unwrap().attempt.fixes = 2; m };
        // Said before the check began (the turn it checked), or not at all: it stays with the user.
        let mut m = paused("why");
        assert!(m.paused_again(&b, &one(C::Finished), &done(90e3), false, 900e3).is_empty());
        assert!(m.paused_again(&b, &one(C::Finished), &Default::default(), false, 900e3).is_empty());
        // Said after the pause: settled first, then checked with its fix rounds back, and only once.
        assert!(m.paused_again(&b, &one(C::Finished), &done(300e3), false, 300e3 + GATE_SETTLE_MS - 1.0).is_empty());
        assert!(m.paused_again(&b, &one(C::Busy), &done(300e3), false, 900e3).is_empty(), "working again");
        assert_eq!(m.paused_again(&b, &one(C::Finished), &done(300e3), false, 900e3), check());
        assert_eq!(m.gates[&1].attempt.fixes, 0);
        m.gate_begin(1, &ctx("cargo test"), 900e3);
        m.gate_pause(1, "why", 950e3);
        assert!(m.paused_again(&b, &one(C::Finished), &done(300e3), false, 2e6).is_empty(), "that one was checked");
        // The turn ended while the check still ran, and the pause came after it. Not when the user stopped that check.
        let late = |m: &mut AutoMem| { gate_look(m, &b, &one(C::Busy), true, 110e3); gate_look(m, &b, &one(C::Finished), true, 120e3); gate_look(m, &b, &one(C::Finished), true, 120e3 + GATE_SETTLE_MS) };
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx("cargo test"), 100e3);
        assert!(late(&mut m).is_empty(), "its check runs");
        m.gate_pause(1, "why", 200e3);
        assert!(gate_look(&mut m, &b, &one(C::Finished), true, 210e3).is_empty());
        assert_eq!(m.paused_again(&b, &one(C::Finished), &done(120e3), false, 210e3), check());
        assert!(paused(STOPPED).paused_again(&b, &one(C::Finished), &done(120e3), false, 210e3).is_empty());
        assert_eq!(paused(STOPPED).paused_again(&b, &one(C::Finished), &done(220e3), false, 900e3), check());
        // ...nor when the reviewer read that "done" before it paused the step; one said while it was reading counts.
        let reviewed = || { let mut m = AutoMem::default(); m.gate_begin(1, &ctx("cargo test"), 100e3); assert!(m.gate_reviewing(1, 150e3)); m.gate_pause(1, "why", 200e3); m };
        assert!(reviewed().paused_again(&b, &one(C::Finished), &done(120e3), false, 210e3).is_empty());
        assert_eq!(reviewed().paused_again(&b, &one(C::Finished), &done(160e3), false, 210e3), check());
        // The pause is carried out a moment after it was decided: not over a check that began in between.
        let mut m = paused("why");
        assert!(m.pause_carried_out(1, "why", 201e3) && phase(&m, 1) == CheckPhase::Paused("why".into()));
        m.gate_begin(1, &ctx("cargo test"), 202e3);
        assert!(!m.pause_carried_out(1, "why", 203e3) && phase(&m, 1) == CheckPhase::Running);
        m.gate_reset(1);
        assert!(!m.pause_carried_out(1, "why", 204e3));
        // After a restart only the time of the pause is known.
        let mut m = AutoMem::with_gates(paused("why").gates);
        assert!(m.paused_again(&b, &one(C::Finished), &done(150e3), false, 900e3).is_empty());
        assert_eq!(m.paused_again(&b, &one(C::Finished), &done(300e3), false, 900e3), check());
        // A turn the look saw is the look's to check, not both.
        let mut m = paused("why");
        m.worked.insert(1);
        assert!(m.paused_again(&b, &one(C::Finished), &done(300e3), false, 900e3).is_empty());
        // No check command: only when there is a reviewer. A step that is ticked off or back on "to do" is left alone.
        let plain = parse("# Board: t\n\n## [~] 1. one\nFiles: a.rs\n");
        assert!(paused("why").paused_again(&plain, &one(C::Finished), &done(300e3), false, 900e3).is_empty());
        assert_eq!(paused("why").paused_again(&plain, &one(C::Finished), &done(300e3), true, 900e3), vec![GateAct::Check { id: 1, command: String::new() }]);
        for box_ in ["[x]", "[ ]"] { assert!(paused("why").paused_again(&parse(&format!("# Board: t\nCheck: cargo test\n\n## {box_} 1. one\nFiles: a.rs\n")), &one(C::Finished), &done(300e3), false, 900e3).is_empty(), "{box_}"); }
    }

    #[test]
    fn what_a_restart_cut_short_goes_on() {
        use ChatState as C;
        let day = RESTART_DONE_MS;
        let look = |head: &str, box_: &str, extra: &str, why: &str, chat: C, judge: bool, now: f64| {
            let b = parse(&format!("# Board: t\n{head}\n## [{box_}] 1. one\n{extra}Files: a.rs\n"));
            let mut m = AutoMem::default();
            m.gate_begin(1, &ctx("cargo test"), 0.0);
            m.gate_pause(1, why, 0.0);
            m.restarted_again(&b, &std::collections::HashMap::from([(1, chat)]), judge, now)
        };
        let run = |c: &str| vec![GateAct::Check { id: 1, command: c.into() }];
        let own = "Check: cargo test\n";
        assert_eq!(look(own, "~", "", RESTARTED, C::Finished, false, 9.0 * day), run("cargo test"), "however long ago");
        for why in [STOPPED, "why"] { assert!(look(own, "~", "", why, C::Finished, true, 1.0).is_empty(), "{why}"); }
        for chat in [C::Busy, C::NeedsYou, C::Failed, C::LimitHit] { assert!(look(own, "~", "", RESTARTED, chat, true, 1.0).is_empty(), "{chat:?}"); }
        // To do: nothing to check. Done: only when that was lately.
        assert!(look(own, " ", "", RESTARTED, C::Finished, true, 1.0).is_empty());
        assert_eq!(look(own, "x", "", RESTARTED, C::Finished, false, day - 1.0), run("cargo test"));
        assert!(look(own, "x", "", RESTARTED, C::Finished, false, day).is_empty());
        // No check: only its review or its merge was cut short.
        assert!(look("", "~", "", RESTARTED, C::Finished, false, 1.0).is_empty());
        assert_eq!(look("", "~", "", RESTARTED, C::Finished, true, 1.0), run(""));
        assert_eq!(look("", "~", "Worktree: yes\n", RESTARTED, C::Finished, false, 1.0), run(""));
        // `Checks: shared`: a step with a command goes back in the queue instead, one that only had its review goes on here.
        assert!(look("Checks: shared\nCheck: cargo test\n", "~", "", RESTARTED, C::Finished, true, 1.0).is_empty());
        assert_eq!(look("Checks: shared\n", "~", "", RESTARTED, C::Finished, true, 1.0), run(""));
        let b = parse("# Board: t\nCheck: cargo test\n\n## [~] 1. one\nFiles: a.rs\n");
        let fin = std::collections::HashMap::from([(1, C::Finished)]);
        // Cut short by crash after crash with no result: it stops. A result, and it may go again.
        let mut m = AutoMem { after_crash: true, ..Default::default() };
        let cut = |m: &mut AutoMem| { m.gate_begin(1, &ctx("cargo test"), 1.0); m.gate_pause(1, RESTARTED, 1.0); m.restarted_again(&b, &fin, false, 1.0).len() };
        assert_eq!([cut(&mut m), cut(&mut m), cut(&mut m), cut(&mut m)], [1, 1, 0, 0]);
        m.gate_decide(1, crate::gate::End::Finished, Some(bad()), &ctx("cargo test"), 2.0);
        assert_eq!(cut(&mut m), 1);
        // The user's own restarts never use it up.
        let mut m = AutoMem::default();
        assert_eq!([0; 5].map(|_| cut(&mut m)), [1; 5]);
        for (after_crash, want) in [(true, [true, true, false]), (false, [true; 3])] {
            let mut m = AutoMem { after_crash, ..Default::default() };
            m.gate_begin(1, &ctx("cargo test"), 1.0);
            assert_eq!([0; 3].map(|_| { m.gate_pause(1, RESTARTED, 1.0); m.requeue_restarted(|_| true, &fin, 1.0) }), want);
        }
        // It had failed and waited for another chat, which still works: it waits on, and is checked when that one is through.
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx("cargo test"), 1.0);
        m.gate_wait(1, bad(), 1.0);
        m.gate_pause(1, RESTARTED, 1.0);
        m.siblings_busy = true;
        assert!(m.restarted_again(&b, &fin, false, 1.0).is_empty() && phase(&m, 1) == CheckPhase::Waiting && gate_look(&mut m, &b, &fin, true, 1.0).is_empty());
        m.siblings_busy = false;
        assert_eq!(gate_look(&mut m, &b, &fin, true, 1.0), run("cargo test"));
        // Its chat was seen working: `gate_look` checks it when it is through.
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx("cargo test"), 0.0);
        m.gate_pause(1, RESTARTED, 0.0);
        m.worked.insert(1);
        assert!(m.restarted_again(&b, &std::collections::HashMap::from([(1, C::Finished)]), true, 1.0).is_empty());
    }

    #[test]
    fn little_memory_holds_starts_and_continues() {
        let b = parse("# Board: t\n## [ ] 1. one\nFiles: a.rs\n\n## [~] 2. two\nFiles: b.rs\n");
        let t = b.tasks(|id| (id == 2).then(|| ("s2".into(), ChatState::LimitHit)));
        let mut m = AutoMem { stop_reset: Some(5e3), ..Default::default() };
        let mut look = |low: bool, over: bool, now: f64| { m.low_mem = low; let a = auto_step(&mut m, &b, &t, true, None, over, now); (a, m.held.len()) };
        look(true, false, 0.0);
        look(true, false, 1e3);
        // The ready step is queued, the limit's reset is over: both wait, "Start now anyway" (which is about the limit) or not.
        for (over, now) in [(false, 200e3), (true, 201e3), (false, 900e3)] { assert_eq!(look(true, over, now), (vec![], 1), "{now}"); }
        // Memory is back: both go, once.
        assert_eq!(look(false, false, 901e3), (vec![AutoAct::Start(vec![Held { id: 1, auto: true, mode: None, model: None, at: None }]), AutoAct::Continue(2)], 0));
        assert_eq!(look(false, false, 902e3), (vec![], 0));
    }

    #[test]
    fn checks_wait_for_memory_and_then_go_one_at_a_time() {
        let head = "# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [~] 1. one\nFiles: a.rs\n\n## [~] 2. two\nFiles: b.rs\n\n## [~] 3. three\nCheck: npm test\nFiles: c.rs\n";
        let b = parse(head);
        let mut m = AutoMem { low_mem: true, ..Default::default() };
        let none = std::collections::HashMap::new();
        for (id, at) in [(2, 1.0), (1, 2.0), (3, 3.0)] { assert!(!m.solo_ask(id, &ctx(b.check_for(id).unwrap()), at)); }
        assert!(m.solo_ask(9, &ctx(""), 3.0), "a review or a merge takes no memory");
        assert!(m.next_solo(&b, &none, 4.0).is_none() && [1, 2, 3].iter().all(|id| phase(&m, *id) == CheckPhase::Queued));
        // Memory is back: the one that waited longest, with the command the board has by now. The review that runs holds nothing up.
        m.low_mem = false;
        let b = parse(&head.replace("Check: cargo test", "Check: cargo check"));
        for c in [ChatState::Busy, ChatState::NeedsYou] {
            let chats = std::collections::HashMap::from([(2, c), (1, ChatState::Finished)]);
            assert_eq!(m.clone().next_solo(&b, &chats, 5.0).unwrap().0, 1, "the chat of step 2 is at work again");
        }
        assert_eq!(m.next_solo(&b, &none, 5.0), Some((2, "cargo check".into())));
        assert_eq!((phase(&m, 2), m.gates[&2].command.as_str(), m.checked_from(2)), (CheckPhase::Running, "cargo check", Some(5.0)));
        assert!(m.next_solo(&b, &none, 6.0).is_none(), "one at a time");
        // One that is asked for meanwhile gets in line; low again: nothing more starts.
        m.gates.remove(&9);
        assert!(!m.solo_ask(9, &ctx("cargo test"), 7.0));
        m.gates.remove(&9);
        m.gate_decide(2, crate::gate::End::Finished, Some(bad()), &ctx("cargo check"), 8.0);
        m.low_mem = true;
        assert!(m.next_solo(&b, &none, 9.0).is_none());
        m.low_mem = false;
        assert!(m.next_solo(&parse("# Board: t\n## [~] 1. a\n## [~] 1. b\n"), &none, 9.0).is_none(), "a board that can't be trusted decides nothing");
        assert_eq!(m.next_solo(&b, &none, 9.0).unwrap().0, 1);
        m.gate_pause(1, STOPPED, 10.0);
        assert_eq!(m.next_solo(&b, &none, 11.0), Some((3, "npm test".into())));
        // None waits any more: as ever, each starts at once.
        assert!(!m.solo_waits(1) && m.solo_ask(1, &ctx("cargo check"), 12.0) && m.solo_ask(2, &ctx("cargo check"), 12.0));
        // `Checks: shared`: no run while memory is low, then one as ever.
        let b = parse(BOARD);
        let mut m = AutoMem { low_mem: true, ..Default::default() };
        for id in [1, 2] { m.gate_queue(id, &ctx("cargo test"), id as f64); }
        assert!(m.next_run(&b, 600, 3.0).is_none() && phase(&m, 1) == CheckPhase::Queued);
        m.low_mem = false;
        assert_eq!(m.next_run(&b, 600, 4.0).unwrap().steps, [(1, 1.0), (2, 2.0)]);
    }

    #[test]
    fn checks_wait_until_the_folder_is_trusted() {
        // (`little_memory_holds_starts_and_continues` has what low memory holds; the yes to a folder holds the commands alone.)
        let one = "Check: cargo test\n\n## [~] 1. one\nFiles: a.rs\n\n## [ ] 2. two\nFiles: b.rs\n";
        let (none, b) = (std::collections::HashMap::new(), parse(&format!("# Board: t\n{one}")));
        let mut m = AutoMem { untrusted: true, ..Default::default() };
        assert!(!m.solo_ask(1, &ctx("cargo test"), 1.0) && m.next_solo(&b, &none, 2.0).is_none() && phase(&m, 1) == CheckPhase::Queued);
        assert!(m.solo_ask(9, &ctx(""), 2.0), "a review runs no command of the project");
        let t = b.tasks(|_| None);
        let mut m2 = AutoMem { untrusted: true, ..Default::default() };
        for now in [0.0, 1e3] { auto_step(&mut m2, &b, &t, true, None, false, now); }
        assert!(!auto_step(&mut m2, &b, &t, true, None, false, 200e3).is_empty(), "starts go on");
        m.untrusted = false;
        assert_eq!(m.next_solo(&b, &none, 3.0), Some((1, "cargo test".into())));
        // A restart days later, on a step its chat ticked off: the check still waits for the yes. (Trusted: that long ago is over.)
        let done = parse(&format!("# Board: t\n{one}").replace("[~]", "[x]"));
        let fin = std::collections::HashMap::from([(1, ChatState::Finished)]);
        m.gate_pause(1, RESTARTED, 0.0);
        let late = RESTART_DONE_MS * 3.0;
        assert!(m.clone().restarted_again(&done, &fin, true, late).is_empty());
        m.untrusted = true;
        let again = m.restarted_again(&done, &fin, true, late);
        assert!(again == [GateAct::Check { id: 1, command: "cargo test".into() }] && !m.solo_ask(1, &ctx("cargo test"), late) && phase(&m, 1) == CheckPhase::Queued);
        let b = parse(&format!("# Board: t\nChecks: shared\n{one}"));
        let mut m = AutoMem { untrusted: true, ..Default::default() };
        m.gate_queue(1, &ctx("cargo test"), 1.0);
        assert!(m.next_run(&b, 600, 2.0).is_none() && phase(&m, 1) == CheckPhase::Queued);
        m.untrusted = false;
        assert_eq!(m.next_run(&b, 600, 3.0).unwrap().steps, [(1, 1.0)]);
    }

    /// Until somebody has looked at the folder a check waits, but one from days ago doesn't come back for that.
    #[test]
    fn checks_wait_for_the_first_look_at_the_folder() {
        let b = parse("# Board: t\nCheck: cargo test\n\n## [x] 1. one\nFiles: a.rs\n");
        let mut m = AutoMem { unlooked: [1].into(), ..Default::default() };
        assert!(!m.solo_ask(1, &ctx("cargo test"), 1.0) && m.next_solo(&b, &std::collections::HashMap::new(), 2.0).is_none());
        m.unlooked.clear();
        assert_eq!(m.next_solo(&b, &std::collections::HashMap::new(), 3.0), Some((1, "cargo test".into())));
        m.unlooked.insert(1); m.gate_pause(1, RESTARTED, 0.0);
        let fin = std::collections::HashMap::from([(1, ChatState::Finished)]);
        assert!(m.under_way(1) && m.restarted_again(&b, &fin, true, RESTART_DONE_MS * 3.0).is_empty());
        // (Looked at by now, as one that was cut short is: with such a file it does come back, to wait on.)
        m.unlooked.clear(); m.far.insert(1, None);
        assert_eq!(m.restarted_again(&b, &fin, true, RESTART_DONE_MS * 3.0).len(), 1);
        // One that is through isn't looked at any more, until its chat works again.
        let mut m = AutoMem::default(); m.gate_begin(1, &ctx("x"), 1.0); assert!(m.under_way(1)); m.gates.get_mut(&1).unwrap().phase = CheckPhase::Passed; assert!(!m.under_way(1));
        gate_look(&mut m, &b, &std::collections::HashMap::from([(1, ChatState::Busy)]), true, 2.0); assert!(m.under_way(1));
    }

    /// A step in its own worktree waits for that folder, the others for the project's: neither holds up the other.
    #[test]
    fn a_check_waits_for_the_folder_it_runs_in() {
        let none = std::collections::HashMap::new();
        for head in ["", "Checks: shared\n"] {
            let b = parse(&format!("# Board: t\n{head}Check: cargo test\n\n## [~] 1. one\nWorktree: yes\nFiles: a.rs\n\n## [~] 2. two\nWorktree: yes\nFiles: b.rs\n\n## [~] 3. three\nFiles: c.rs\n"));
            // The next check that begins, and it is through.
            let next = |m: &mut AutoMem, now: f64| {
                let id = if b.shared_checks { let r = m.next_run(&b, 600, now)?; m.run_end(r.seq, None); assert_eq!(r.steps.len(), 1); r.steps[0].0 } else { m.next_solo(&b, &none, now)?.0 };
                m.gates.remove(&id); Some(id)
            };
            let why = Some(crate::git::Far::say("x leads away"));
            for (far, goes, waits) in [(vec![(1, why.clone())], vec![2, 3], vec![1]), (vec![(3, None)], vec![1, 2], vec![3])] {
                let mut m = AutoMem { far: far.iter().cloned().collect(), ..Default::default() };
                for id in [1, 2, 3] { m.gate_queue(id, &ctx("cargo test"), id as f64); }
                assert!(m.git_waits().into_iter().eq(far.clone()));
                let got: Vec<u32> = std::iter::from_fn(|| next(&mut m, 9.0)).collect();
                assert!(got == goes && waits.iter().all(|id| phase(&m, *id) == CheckPhase::Queued), "{got:?}");
                // It stands there alone: a check asked for now in another folder begins at once.
                if !b.shared_checks { assert!(!m.solo_waits(goes[0]) && m.solo_ask(goes[0], &ctx("cargo test"), 10.0) && !m.solo_ask(waits[0], &ctx("cargo test"), 10.0)); m.gates.remove(&goes[0]); }
                m.far.clear(); assert!(m.git_waits().is_empty());
                assert_eq!(next(&mut m, 11.0), Some(waits[0]));
            }
        }
    }

    /// It passed in its worktree while git is off in the project: a wait of its own, that holds up no check and that no rule for checks or undone actions touches.
    #[test]
    fn a_passed_worktree_step_waits_for_its_merge() {
        use ChatState as C;
        let chat = |c| std::collections::HashMap::from([(1, c)]);
        let (none, fin) = (std::collections::HashMap::new(), chat(C::Finished));
        for (head, check) in [("", "Check: cargo test\n"), ("Checks: shared\n", "Check: cargo test\n"), ("", "")] {
            let text = format!("# Board: t\n{head}{check}\n## [~] 1. one\nWorktree: yes\nFiles: a.rs\n\n## [~] 2. two\nWorktree: yes\nFiles: b.rs\n\n## [ ] 3. three\nFiles: a.rs\n");
            let b = parse(&text);
            let c = b.check_for(1).unwrap_or("").to_string();
            let held = |off| {
                let mut m = AutoMem { main_off: off, ..Default::default() }; m.gate_begin(1, &ctx(&c), 1.0); m.check_tip(1, "c1".into());
                m.gate_decide(1, crate::gate::End::Finished, None, &ctx(&c), 2.0);
                assert!(m.merge_wait(1, 3.0) && !m.merge_wait(1, 4.0), "told, and opened again, once");
                m
            };
            // Nothing runs again and no try is due while git is off, or nobody has looked; the board says why, once it is known.
            for off in [Some(true), None] {
                let mut m = held(off);
                assert!(m.merges_due(&b, &fin, 1e9).is_empty() && m.undone_due(&b, 1e9).is_empty() && m.unchecked_queued(&b, &none).is_empty() && m.next_solo(&b, &none, 5.0).is_none() && m.next_run(&b, 600, 5.0).is_none());
                assert!(phase(&m, 1) == CheckPhase::Paused(MERGE_WAITS.into()) && !m.solo_waits(2) && m.git_waits().into_iter().eq(off.map(|_| (1, None))), "{head}{check}");
                // What shares its files isn't started meanwhile, not even when it was ticked off by hand: its work isn't in the main tree.
                let done = parse(&text.replace("[~] 1.", "[x] 1."));
                let tasks = done.tasks(|_| None);
                for t in [0.0, 1.0, ADVANCE_SETTLE_MS * 2.0] { assert!(auto_step(&mut m, &done, &tasks, true, None, false, t).is_empty()); }
            }
            // Git is on: tried once at a time, not while its chat works, and later again when that didn't do.
            let mut m = held(Some(false));
            for s in [C::Busy, C::NeedsYou] { assert!(m.merges_due(&b, &chat(s), 5.0).is_empty()); }
            assert!(m.merges_due(&b, &none, 5.0) == [1] && m.merges_due(&b, &none, 1e9).is_empty());
            m.merge_tried(1, 6.0);
            assert!(m.merges_due(&b, &none, 7.0).is_empty() && m.merges_due(&b, &none, 6.0 + UNDONE_MS) == [1]);
            // Only the commit that was checked goes in: with another one, or when either isn't known, it is checked again.
            for tip in [Some("c2"), Some(""), None] { let mut m = held(Some(false)); assert!(!m.merge_go(1, tip) && !m.merge_stands(1)); }
            assert!(m.merge_go(1, Some("c1")) && phase(&m, 1) == CheckPhase::Passed && !m.merge_stands(1) && m.merges_due(&b, &none, 1e9).is_empty());
            // Its chat works on: that is new work, checked when the chat is through.
            let mut m = held(Some(false));
            assert!(gate_look(&mut m, &b, &chat(C::Busy), true, 10.0).is_empty() && !m.merge_stands(1) && m.gates[&1].runs_again());
            let turn = |m: &mut AutoMem, b: &Board, t: f64| { gate_look(m, b, &fin, true, t); gate_look(m, b, &fin, true, t + GATE_SETTLE_MS) };
            assert!(m.merges_due(&b, &fin, 1e9).is_empty() && turn(&mut m, &b, 11.0) == [GateAct::Check { id: 1, command: c.clone() }]);
            // Its [x] couldn't be taken off (BOARD.md locked): tried again, until the user ticks it off by hand. That one stays, and so does the wait.
            let mut m = held(Some(true)); m.keep_reopen(1, 4.0);
            assert!(m.reopen_stands(1) && m.reopen_due(&b, 1e9) == [1]);
            m.user_done(1);
            assert!(!m.reopen_stands(1) && m.reopen_due(&b, 1e9).is_empty() && m.merge_stands(1));
            // A restart keeps it, whatever chats are listed, and after a crash it costs no try.
            let saved = m.saved_owed();
            assert_eq!(saved.gates, [(1, Owed { merge: Some("c1".into()), ..Default::default() })]);
            let mut m = AutoMem { after_crash: true, main_off: Some(false), ..AutoMem::with_gates(m.gates.clone()) }; m.restore_owed(saved);
            assert!(m.restarted_again(&b, &fin, true, 5.0).is_empty() && !m.requeue_restarted(|_| true, &none, 5.0) && m.merges_due(&b, &none, 5.0) == [1] && m.gates[&1].attempt.restarts == 0);
            // Set back to "to do": nothing is left of it.
            assert!(m.merges_due(&parse(&text.replace("[~] 1.", "[ ] 1.")), &none, 1e9).is_empty() && !m.gates.contains_key(&1));
        }
    }

    /// A step that waits for its merge and that the user ticked off by hand, and the one that needs it.
    fn ticked_while_its_merge_waits() -> (AutoMem, Board) {
        let b = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [x] 1. one\nWorktree: yes\nFiles: a.rs\n\n## [x] 2. two\nFiles: b.rs\n\n# Stage 2: b\n## [ ] 3. three\nNeeds: 1\nFiles: c.rs\n");
        let mut m = AutoMem { main_off: Some(true), ..Default::default() };
        m.gate_begin(1, &ctx("cargo test"), 1.0); m.check_tip(1, "c1".into());
        m.gate_decide(1, crate::gate::End::Finished, None, &ctx("cargo test"), 2.0);
        assert!(m.merge_wait(1, 3.0)); m.user_done(1);
        (m, b)
    }
    /// Its chat works on: the [x] was for what waited, so the step opens again and what needs it doesn't start meanwhile.
    #[test]
    fn a_step_ticked_while_its_merge_waits_opens_again_when_its_chat_works_on() {
        let busy = std::collections::HashMap::from([(1, ChatState::Busy)]);
        let starts = |m: &mut AutoMem, b: &Board| { let tasks = b.tasks(|_| None); [20.0, 21.0, 21.0 + ADVANCE_SETTLE_MS * 2.0].into_iter().any(|t| !auto_step(m, b, &tasks, true, None, false, t).is_empty()) };
        let (mut m, b) = ticked_while_its_merge_waits();
        assert!(!starts(&mut m, &b));
        gate_look(&mut m, &b, &busy, true, 10.0);
        assert!(m.merges_due(&b, &busy, 11.0).is_empty() && m.reopen_stands(1) && !starts(&mut m, &b) && m.reopen_due(&b, 1e9) == [1]);
        // A follow-up in a step that was through stays one: its earlier work is in the main tree.
        let (mut m, b) = ticked_while_its_merge_waits(); m.follow.insert(1);
        gate_look(&mut m, &b, &busy, true, 10.0);
        assert!(m.follow_up(1) && !m.reopen_stands(1));
    }
    #[test]
    fn new_work_while_the_merge_waits_is_no_follow_up() {
        let (mut m, b) = ticked_while_its_merge_waits();
        gate_look(&mut m, &b, &std::collections::HashMap::from([(1, ChatState::Busy)]), true, 10.0);
        assert!(!m.follow_up(1), "the reviewer has yet to read it");
    }
    #[test]
    fn a_stage_is_not_finished_while_a_merge_waits() {
        let (mut m, b) = ticked_while_its_merge_waits();
        m.stages_done = Some(Default::default());
        assert!(m.newly_done(&b).is_empty());
        assert!(m.merge_go(1, Some("c1")) && m.newly_done(&b) == [0]);
    }
    /// BOARD.md couldn't be read when its merge was tried: `Done` is kept beside the wait. Both survive a restart, and whichever comes first ends the other.
    #[test]
    fn a_done_that_waits_for_the_board_stands_beside_the_merge_wait() {
        use crate::gate::Action;
        let (mut m, b) = ticked_while_its_merge_waits();
        let at = m.try_begin(1).0;
        assert!(m.try_end(1, Action::Done, at, Some(false), 4.0) && m.undone_stands(1) && m.merge_stands(1));
        let saved = m.saved_owed();
        assert_eq!(saved.gates, [(1, Owed { action: Some((Action::Done, false)), reopen: false, merge: Some("c1".into()) })]);
        let mut m = AutoMem { main_off: Some(false), ..AutoMem::with_gates(m.gates.clone()) }; m.restore_owed(saved);
        assert!(m.undone_due(&b, 5.0) == [(1, Action::Done)] && m.merges_due(&b, &Default::default(), 5.0) == [1]);
        let at = m.try_begin(1).0;
        assert!(m.merge_go(1, Some("c1")) && !m.try_end(1, Action::Done, at, None, 6.0) && !m.undone_stands(1) && !m.merge_stands(1));
    }

    #[test]
    fn a_check_that_waits_for_memory_after_a_crash_uses_its_try_when_it_begins() {
        let fin = std::collections::HashMap::from([(1, ChatState::Finished)]);
        for shared in [false, true] {
            let b = parse(&format!("# Board: t\n{}Check: cargo test\n\n## [~] 1. one\nFiles: a.rs\n", if shared { "Checks: shared\n" } else { "" }));
            // What the tick does with a cut-short check: it is asked for, then the next one begins. (true = this one did.)
            let look = |m: &mut AutoMem, low: bool| {
                m.low_mem = low;
                for a in m.restarted_again(&b, &fin, false, 1.0) { assert!(!shared); if m.solo_ask(a.id(), &ctx("cargo test"), 1.0) { return true; } }
                m.drop_reset(&b);
                if shared { m.requeue_restarted(|_| true, &fin, 1.0); m.next_run(&b, 600, 1.0).is_some() } else { m.next_solo(&b, &fin, 1.0).is_some() }
            };
            let mut m = AutoMem { after_crash: true, ..Default::default() };
            m.gate_begin(1, &ctx("cargo test"), 1.0);
            let cut = |m: &mut AutoMem| { m.gate_pause(1, RESTARTED, 1.0); m.run = None; m.requeued.clear(); }; // (what a restart leaves)
            // Restarts while it only waits use up nothing.
            for _ in 0..4 { cut(&mut m); assert!(!look(&mut m, true) && !look(&mut m, true)); assert_eq!((phase(&m, 1), m.gates[&1].attempt.restarts), (CheckPhase::Queued, 0), "{shared}"); }
            assert!(look(&mut m, false) && m.gates[&1].attempt.restarts == 1);
            cut(&mut m);
            assert!(!look(&mut m, true) && look(&mut m, false) && m.gates[&1].attempt.restarts == 2);
            cut(&mut m);
            assert!(!look(&mut m, true) && !look(&mut m, false) && phase(&m, 1) == CheckPhase::Paused(RESTARTED.into()), "twice is enough: {shared}");
            // The user's "Re-run check" gives the tries back, also while it waits.
            m.requeued.insert(1);
            m.gate_queue(1, &ctx("cargo test"), 2.0);
            m.tries_back(1);
            assert!(look(&mut m, false) && m.gates[&1].attempt.restarts == 0);
        }
    }

    #[test]
    fn a_restart_keeps_the_last_look() {
        use ChatState as C;
        const TWO: &str = "# Board: t\nCheck: cargo test\n\n# Stage 1: a\n## [~] 1. one\nFiles: a.rs\n\n# Stage 2: b\n## [ ] 2. two\nNeeds: 1\nFiles: b.rs\n";
        let (before, after) = (parse(TWO), parse(&TWO.replace("## [~] 1. one", "## [x] 1. one")));
        let tasks = |b: &Board| b.tasks(|_| None);
        let busy = std::collections::HashMap::from([(1u32, C::Busy)]);
        let fin = std::collections::HashMap::from([(1u32, C::Finished)]);
        // Before the restart: step 1 works, step 2 waits for its stage.
        let mut m = AutoMem::default();
        assert!(auto_step(&mut m, &before, &tasks(&before), true, None, false, 0.0).is_empty());
        assert!(gate_look(&mut m, &before, &busy, true, 0.0).is_empty());
        let saved = m.saved_look();
        assert_eq!((saved.prev.clone(), saved.worked.clone()), (vec![(1, TaskState::Running), (2, TaskState::Waiting)], vec![1]));
        assert_eq!(TaskState::from_key(TaskState::NeedsYou.key()), Some(TaskState::NeedsYou));
        // While the dashboard was closed, step 1 was ticked off: step 2 starts by itself after the restart (it didn't before).
        let start = |m: &mut AutoMem| { auto_step(m, &after, &tasks(&after), true, None, false, 1e6); auto_step(m, &after, &tasks(&after), true, None, false, 1e6 + ADVANCE_SETTLE_MS) };
        let mut fresh = AutoMem::default();
        assert!(start(&mut fresh).is_empty(), "without the saved look the first look only records");
        let mut m2 = AutoMem::default();
        m2.restore_look(saved.clone());
        assert_eq!(start(&mut m2), vec![AutoAct::Start(vec![Held { id: 2, auto: true, mode: None, model: None, at: None }])]);
        // Step 1's chat finished while the dashboard was closed: its check still runs.
        let check = |m: &mut AutoMem| { gate_look(m, &before, &fin, true, 1e6); gate_look(m, &before, &fin, true, 1e6 + GATE_SETTLE_MS) };
        assert!(check(&mut AutoMem::default()).is_empty());
        let mut m3 = AutoMem::default();
        m3.restore_look(saved);
        assert_eq!(check(&mut m3), vec![GateAct::Check { id: 1, command: "cargo test".into() }]);
        assert!(m3.saved_look().worked.is_empty(), "gated once: not again after the next restart");
        // A 5-hour pause showing at the first look after the restart doesn't queue anything by itself.
        let mut m4 = AutoMem::default();
        m4.restore_look(m.saved_look());
        let hot = Some(Pause { pct: 95.0, weekly: false, until: Some(5e6) });
        let ready = parse(&TWO.replace("## [~] 1. one", "## [x] 1. one"));
        auto_step(&mut m4, &ready, &tasks(&ready), true, hot, false, 1e6);
        assert!(m4.held.iter().all(|h| h.at.is_some()), "held for the reset, if at all");
    }
}
