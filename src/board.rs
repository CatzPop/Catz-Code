// Per-project task board: `<project>/BOARD.md`, a plain markdown file that both you (from the
// dashboard) and any Claude session (with ordinary file tools) read and edit.
//
//   # Board: optional plan title / notes
//   ## [ ] 1. Title of the step
//   The full prompt a fresh session needs for this step.
//   ## [~] 2. In progress      ## [x] 3. Done
//   # Stage 2: Optional stage heading
//
// Stages group steps that can run at the same time; stages themselves go in order. A file with no
// stage headings has one stage per step (strictly in order).
//
// Step numbers are written in the file (never positional), so "step 2" keeps its meaning when steps
// are inserted. The dashboard never rewrites the file from its parsed copy: status changes are a
// one-character edit of one heading line after a fresh read, and a file that doesn't parse is shown
// as-is and never written.
use std::path::{Path, PathBuf};

pub const REL_PATH: &str = "BOARD.md";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status { Todo, Working, Done }

impl Status {
    fn from_char(c: char) -> Option<Self> { match c { ' ' => Some(Status::Todo), '~' | '/' | '-' => Some(Status::Working), 'x' | 'X' => Some(Status::Done), _ => None } }
    fn as_char(self) -> char { match self { Status::Todo => ' ', Status::Working => '~', Status::Done => 'x' } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub id: u32, pub status: Status, pub title: String, pub body: String,
    /// From an `Agent: <name>` line at the top of the step's text (not part of `body`): the Claude Code agent (`claude --agent`) suggested for its chat.
    pub agent: Option<String>,
    /// From an `Area: <name>` line as the last line of the step's text (not part of `body`): the area its chat is filed under.
    pub area: Option<String>,
    /// From a `Needs: 3, 5` line in the step's text (not part of `body`): the steps that must be done before this one may start.
    /// None = no line = every step of every stage before its own (the plain stage rule). `Needs: none` = Some(empty).
    pub needs: Option<Vec<u32>>,
    /// From an `Effort: low|medium|high|xhigh` line (not part of `body`): the effort its chat starts with. None = no line or any other value (Claude Code's default).
    pub effort: Option<String>,
    /// From a `Check: <shell command>` line (not part of `body`): this step's own check, overriding the board's. `Check: none` is kept as "none" (skip). None = no line.
    pub check: Option<String>,
    /// From a `Worktree: yes` line (not part of `body`): run the step's chat in its own git worktree.
    pub worktree: bool,
    /// From a strict `Files: src/a.rs, assets/, src/phone.*` line (kept in `body`): the files and folders it edits, lower case with `/`.
    /// None = no line, or a line that isn't only paths (unknown: overlaps every file, and the step keeps the stage rule). `Files: none` = Some(empty).
    pub files: Option<Vec<String>>,
}

/// Steps that can run at the same time. Stages run in file order: one is locked until every stage before it is done.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stage {
    /// From `# Stage 2: Title`. Empty for a step that has no stage heading over it.
    pub title: String,
    /// Lines between the stage heading and its first step.
    pub note: String,
    /// Ids of its steps, in file order.
    pub steps: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    /// Text above the first step (plan title and notes), without the leading "# ".
    pub intro: String,
    pub steps: Vec<Step>,
    /// Every step is in exactly one stage. Steps with no stage heading over them are a stage each.
    pub stages: Vec<Stage>,
    /// The file has at least one stage heading.
    pub staged: bool,
    /// Why the file can't be trusted for writes (bad step heading, duplicate number). Empty = fine.
    pub errors: Vec<String>,
    /// Ids of the steps that aren't done and have no `Area:` line (their chats are filed by the stage title, else General).
    pub no_area: Vec<u32>,
    /// From a `Check: <shell command>` line in the board's notes (above the first step): the default check of every step. `Check: none` is kept as "none".
    pub check: Option<String>,
    pub raw: String,
}

impl Board {
    pub fn done(&self) -> usize { self.steps.iter().filter(|s| s.status == Status::Done).count() }
}

impl Board {
    pub fn step(&self, id: u32) -> Option<&Step> { self.steps.iter().find(|s| s.id == id) }
    /// The command to run when step `id` finishes: its own `Check:` line, else the board's. None = no check (no line anywhere, or `Check: none`).
    pub fn check_for(&self, id: u32) -> Option<&str> {
        let c = self.step(id).and_then(|s| s.check.as_deref()).or(self.check.as_deref())?;
        (!c.eq_ignore_ascii_case("none")).then_some(c)
    }
    /// Index of the stage holding step `id`.
    pub fn stage_of(&self, id: u32) -> Option<usize> { self.stages.iter().position(|s| s.steps.contains(&id)) }
    /// Every step of stage `i` is marked done.
    pub fn stage_done(&self, i: usize) -> bool { self.stages.get(i).is_some_and(|s| s.steps.iter().all(|id| self.step(*id).is_some_and(|x| x.status == Status::Done))) }
    /// A stage before `i` still has work left, so `i` shouldn't start yet.
    pub fn stage_locked(&self, i: usize) -> bool { (0..i.min(self.stages.len())).any(|j| !self.stage_done(j)) }
    /// How many not-started stages hold a single step, when there are 3 or more: that part of the board runs one chat at a time.
    pub fn serial_open(&self) -> Option<usize> {
        // A step with a usable `Files:` list doesn't wait on its stage, so it doesn't count.
        let n = self.stages.iter().filter(|s| s.steps.len() == 1 && self.step(s.steps[0]).is_some_and(|x| x.status == Status::Todo && x.files.is_none())).count();
        (n >= 3).then_some(n)
    }
    /// The steps step `id` waits for: its `Needs:` line; else none if it has a usable `Files:` list (it waits only on steps holding its
    /// files, see `holders`); else every step of the stages before its own. Unknown id = none.
    pub fn needs(&self, id: u32) -> Vec<u32> {
        let Some(s) = self.step(id) else { return vec![] };
        match &s.needs {
            Some(n) => n.clone(),
            None if s.files.is_some() => vec![],
            None => self.stage_of(id).map(|i| self.stages[..i].iter().flat_map(|st| st.steps.iter().copied()).collect()).unwrap_or_default(),
        }
    }
    /// The steps of `needs(id)` that aren't done (a step that isn't on the board counts as not done).
    fn open_deps(&self, id: u32) -> Vec<u32> { self.needs(id).into_iter().filter(|n| !self.step(*n).is_some_and(|x| x.status == Status::Done)).collect() }
    /// The to-do step `id` and step Y share files (at least one of them has a usable list; an unknown list overlaps everything; two steps without
    /// lists keep the stage rule), Y isn't done, and Y holds them: it is `active` (started: [~], or its chat runs / needs you), or it comes earlier
    /// on the board and is `free` (everything it needs is done: of two ready steps that overlap the earlier goes first; a step that can't start
    /// yet holds nothing, so holds never deadlock). -> (Y, the shared file).
    pub fn holders_with(&self, id: u32, active: &dyn Fn(u32) -> bool, free: &dyn Fn(u32) -> bool) -> Vec<(u32, String)> {
        let Some(pos) = self.steps.iter().position(|s| s.id == id) else { return vec![] };
        let x = &self.steps[pos];
        if x.status != Status::Todo { return vec![]; }
        self.steps.iter().enumerate().filter(|(_, y)| y.id != id && y.status != Status::Done && (x.files.is_some() || y.files.is_some()))
            .filter_map(|(i, y)| overlap(x.files.as_deref(), y.files.as_deref()).map(|f| (i, y.id, f)))
            .filter(|(i, y, _)| active(*y) || (*i < pos && free(*y))).map(|(_, y, f)| (y, f)).collect()
    }
    /// `holders_with`, with "free" worked out from the board.
    pub fn holders(&self, id: u32, active: impl Fn(u32) -> bool) -> Vec<(u32, String)> { self.holders_with(id, &active, &|y| self.open_deps(y).is_empty()) }
    /// What step `id` waits on: its open needs, then the steps holding its files ([~] counts as started; `tasks` also counts a running chat).
    pub fn open_needs(&self, id: u32) -> Vec<u32> {
        let mut out = self.open_deps(id);
        for (y, _) in self.holders(id, |y| self.step(y).is_some_and(|s| s.status == Status::Working)) { if !out.contains(&y) { out.push(y); } }
        out
    }
    /// `open_needs` as text, with the file each holder shares: "3, 4: src/ui.rs". Empty = nothing.
    pub fn waits_on(&self, id: u32, active: impl Fn(u32) -> bool) -> String {
        self.waits_list(id, active).iter().map(|(y, f)| match f { Some(f) => format!("{y}: {f}"), None => y.to_string() }).collect::<Vec<_>>().join(", ")
    }
    /// `waits_on` as (step, shared files; None for a plain need).
    pub fn waits_list(&self, id: u32, active: impl Fn(u32) -> bool) -> Vec<(u32, Option<String>)> {
        let deps = self.open_deps(id);
        let mut out: Vec<(u32, Option<String>)> = deps.iter().map(|n| (*n, None)).collect();
        for (y, f) in self.holders(id, active) { if !deps.contains(&y) { out.push((y, Some(f))); } }
        out
    }
    /// The `active` test for display: a step marked [~].
    pub fn is_working(&self, y: u32) -> bool { self.step(y).is_some_and(|s| s.status == Status::Working) }
    /// Something step `id` needs is still open, or a step holds its files, so it may not start yet.
    #[cfg(test)]
    pub fn locked(&self, id: u32) -> bool { !self.open_needs(id).is_empty() }
    /// The first stage with work left. None when everything is done (or the board is empty).
    pub fn current_stage(&self) -> Option<usize> { (0..self.stages.len()).find(|&i| !self.stage_done(i)) }
    /// Every step's state. `chat(id)` = the latest chat started for that step: its session id and how it's doing.
    pub fn tasks(&self, chat: impl Fn(u32) -> Option<(String, ChatState)>) -> std::collections::HashMap<u32, Task> {
        let chats: std::collections::HashMap<u32, (String, ChatState)> = self.steps.iter().filter_map(|s| chat(s.id).map(|c| (s.id, c))).collect();
        // A step holds its files while it is [~] or its chat runs / needs you (also in the moment before the heading turns [~]).
        let active = |id: u32| self.step(id).is_some_and(|s| s.status == Status::Working) || chats.get(&id).is_some_and(|c| matches!(c.1, ChatState::Busy | ChatState::NeedsYou));
        let free: std::collections::HashSet<u32> = self.steps.iter().map(|s| s.id).filter(|id| self.open_deps(*id).is_empty()).collect();
        self.steps.iter().map(|s| {
            let c = chats.get(&s.id);
            let locked = !self.open_deps(s.id).is_empty() || !self.holders_with(s.id, &active, &|y| free.contains(&y)).is_empty();
            (s.id, Task { state: task_state(s.status, locked, c.map(|x| x.1)), session: c.map(|x| x.0.clone()) })
        }).collect()
    }
}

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
const RESUME_GRACE_MS: f64 = 90e3;
/// Auto-advance waits until the new current stage has looked the same this long: a chat that marks its step [x] and adds the
/// "rest" stage in two edits would otherwise start the stage after it in between.
pub const ADVANCE_SETTLE_MS: f64 = 30e3;
/// How long after a limit stop is first seen its reset time may still be picked up from the meters.
const RESUME_LATE_MS: f64 = 120e3;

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

/// What the automation remembers about one board while the dashboard runs. Only `gates` (`board-checks.json`) and the queue
/// (`held` + the continue times of `resume`, `board-auto.json`) are saved: the rest is rebuilt by the first look after a restart.
#[derive(Clone, Debug, Default)]
pub struct AutoMem {
    /// `prev` holds a reading from this run.
    baseline: bool,
    /// A 5-hour pause was in effect at the last look (the edge that queues the ready steps is its start).
    paused5: bool,
    /// Every step's state at the last settled look.
    prev: std::collections::HashMap<u32, TaskState>,
    pub held: Vec<Held>,
    /// Limit-stopped steps, by step id.
    resume: std::collections::HashMap<u32, Resume>,
    /// Steps that just became startable and weren't acted on yet: their ids, and when they were first seen.
    advance: Option<(Vec<u32>, f64)>,
    /// Steps whose chat was seen working in this run (so a chat that was already finished at a restart isn't checked again).
    worked: std::collections::HashSet<u32>,
    /// Steps whose chat has looked finished since this time (ms), waiting out `GATE_SETTLE_MS`.
    fin: std::collections::HashMap<u32, f64>,
    /// The gate (check + fix rounds + retries) per step. Saved in `board-checks.json` by the backend.
    pub gates: std::collections::HashMap<u32, StepCheck>,
    /// Set by the backend before each look: another chat in this project is working (a failing check may be its doing).
    pub siblings_busy: bool,
}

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
}

#[derive(Clone, Debug, PartialEq)]
pub enum AutoAct { Start(Vec<Held>), Continue(u32) }

/// One look at a board. `auto` = its auto-advance toggle; `pause` = what the limits say; `overridden` = "Start now anyway" was pressed.
/// - Auto-advance fires on the edge: only when this run saw the current stage move forward. The first look just records where the board is.
/// - Held steps (auto-advance, or a start clicked while paused) are returned once, when nothing is paused.
/// - A limit-stopped chat is continued once, after the reset that was showing when it stopped; a stop with no such reset waits for the user.
pub fn auto_step(mem: &mut AutoMem, b: &Board, tasks: &std::collections::HashMap<u32, Task>, auto: bool, pause: Option<Pause>, overridden: bool, now: f64) -> Vec<AutoAct> {
    use TaskState as T;
    if !b.errors.is_empty() { return vec![]; }
    let state = |id: u32| tasks.get(&id).map(|t| t.state);
    let now_state: std::collections::HashMap<u32, TaskState> = b.steps.iter().filter_map(|x| state(x.id).map(|t| (x.id, t))).collect();
    let mut settled = true;
    // A check is still being decided: the step it belongs to may yet be reopened, so nothing after it starts.
    let gating = mem.gates.values().any(|g| matches!(g.phase, CheckPhase::Running | CheckPhase::Waiting));
    // ...and a start that was about to happen before the check began doesn't count any more: it waits out the settle time again afterwards.
    if gating { settled = false; mem.advance = None; }
    if mem.baseline && auto && !gating {
        // Just startable: to do with every need done now, and waiting at the last look (or new on the board, in a stage that is new as a whole:
        // a step added to a stage that already began is never started by itself).
        let cand: Vec<u32> = b.steps.iter().map(|x| x.id).filter(|id| now_state.get(id) == Some(&T::Ready) && match mem.prev.get(id) {
            Some(p) => *p == T::Waiting,
            None => b.stage_of(*id).is_some_and(|i| b.stages[i].steps.iter().all(|o| o == id || !mem.prev.contains_key(o))),
        }).collect();
        if !cand.is_empty() {
            // Same set as last look? Else the settle time starts over.
            let since = match &mem.advance { Some((ids, t)) if *ids == cand => *t, _ => { mem.advance = Some((cand.clone(), now)); now } };
            if now - since < ADVANCE_SETTLE_MS { settled = false; }
            else {
                for id in cand {
                    // A stage with a failed or to-check task is the user's to sort out first.
                    let sorted_out = b.stage_of(id).is_some_and(|i| !b.stages[i].steps.iter().any(|o| matches!(state(*o), Some(T::Failed | T::Check))));
                    if sorted_out { mem.hold(Held { id, auto: true, mode: None, model: None, at: queue_time(pause) }); }
                }
            }
        }
    }
    // The 5-hour limit just paused the board: what is ready now waits for the reset (not on the first look after a start, which only records).
    let five = pause.is_some_and(|p| !p.weekly && p.until.is_some());
    if !five { mem.paused5 = false; }
    else if !mem.paused5 {
        if !mem.baseline { mem.paused5 = true; }
        else if !gating {
            mem.paused5 = true;
            if auto && !overridden {
                if let Some(cur) = b.current_stage() {
                    for id in b.stages[cur].steps.clone() {
                        let sorted_out = !b.stages[cur].steps.iter().any(|o| matches!(state(*o), Some(T::Failed | T::Check)));
                        if sorted_out && state(id) == Some(T::Ready) { mem.hold(Held { id, auto: true, mode: None, model: None, at: queue_time(pause) }); }
                    }
                }
            }
        }
    }
    if settled { mem.prev = now_state; mem.advance = None; }
    mem.baseline = true;
    // An auto-held step that got locked again meanwhile (an earlier step reopened, a stage inserted before it, a step took its files) waits its turn.
    mem.held.retain(|h| matches!(state(h.id), Some(T::Ready | T::Waiting)) && (auto || !h.auto) && (!h.auto || state(h.id) != Some(T::Waiting)));
    let mut acts = vec![];
    // Taken out before they are started: the board file lags a moment behind the chats.
    // A start queued for a reset also waits for its time: a reading that went stale or missing (a restart) doesn't release it early.
    let due = |h: &Held| overridden || (pause.is_none() && h.at.is_none_or(|at| now >= at));
    if mem.held.iter().any(due) { let (go, keep) = std::mem::take(&mut mem.held).into_iter().partition(|h| due(h)); mem.held = keep; acts.push(AutoAct::Start(go)); }
    mem.resume.retain(|id, r| tasks.get(id).is_some_and(|t| t.state == T::Paused && t.session.as_deref() == Some(r.session.as_str())));
    let mut stopped: Vec<(u32, &str)> = tasks.iter().filter(|(_, t)| t.state == T::Paused).filter_map(|(id, t)| t.session.as_deref().map(|s| (*id, s))).collect();
    stopped.sort();
    for (id, session) in stopped {
        let r = mem.resume.entry(id).or_insert_with(|| Resume { session: session.to_string(), seen: now, at: None, sent: false });
        if r.at.is_none() && !r.sent && now - r.seen <= RESUME_LATE_MS { r.at = pause.and_then(|p| p.until); }
        // "Start now anyway" doesn't hurry these: a chat sent back into a full limit just stops again.
        if !r.sent && pause.is_none() && r.at.is_some_and(|at| now >= at + RESUME_GRACE_MS) { r.sent = true; acts.push(AutoAct::Continue(id)); }
    }
    acts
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
    /// The check failed and the fix prompt went to the step's chat.
    Fixing,
    /// The step was started again, one level up.
    Retrying,
    /// The failure points outside the step's files: waits for the other chats in the project, then checks again.
    Waiting,
    Passed,
    /// Automation stopped on this step for the user (why).
    Paused(String),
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
    /// The chat stopped early: `AutoMem::gate_decide` with `End::StoppedEarly` (no check runs).
    Stopped(u32),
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
        let g = self.gate_entry(id, ctx, now);
        g.phase = CheckPhase::Running; g.command = ctx.command.to_string(); g.at = now;
    }
    /// The check finished (`result`), or the chat stopped early (`End::StoppedEarly`, no result): what to do next. Records it.
    pub fn gate_decide(&mut self, id: u32, end: crate::gate::End, result: Option<crate::gate::CheckResult>, ctx: &GateCtx, now: f64) -> crate::gate::Action {
        use crate::gate::Action;
        let siblings_busy = self.siblings_busy;
        let g = self.gate_entry(id, ctx, now);
        let act = crate::gate::decide(&crate::gate::Input { end, result: result.as_ref(), attempt: &g.attempt, files: ctx.files, siblings_busy, command: ctx.command });
        if result.is_some() { g.result = result; }
        g.attempt.apply(&act);
        g.command = ctx.command.to_string();
        g.at = now;
        g.phase = match &act {
            Action::Done => CheckPhase::Passed,
            Action::Fix { .. } => CheckPhase::Fixing,
            Action::WaitForSiblings => CheckPhase::Waiting,
            Action::Retry { .. } => { g.retries += 1; CheckPhase::Retrying }
            Action::Pause { reason } => CheckPhase::Paused(reason.clone()),
        };
        act
    }
    /// Take the gate of step `id` away: a fresh start of the step begins at its own effort with all its fix rounds.
    pub fn gate_reset(&mut self, id: u32) { self.gates.remove(&id); self.fin.remove(&id); }
    /// Stop the automation on step `id` for the user (a failure the gate itself can't judge: the fix couldn't be sent, the retry couldn't start).
    pub fn gate_pause(&mut self, id: u32, why: &str, now: f64) { if let Some(g) = self.gates.get_mut(&id) { g.phase = CheckPhase::Paused(why.to_string()); g.at = now; } }
    /// A fresh memory that already holds these gates (loaded from `board-checks.json`).
    pub fn with_gates(gates: std::collections::HashMap<u32, StepCheck>) -> AutoMem { AutoMem { gates, ..Default::default() } }
}

/// One look at the chats of a board's steps. `chats` = how the newest chat of each step is doing. Fires once per chat that was seen working
/// and has looked finished for `GATE_SETTLE_MS`:
/// - finished: its check runs when the step has one (`Check:` line); the step's own chat marking it [x] doesn't skip it;
/// - stopped early (error, not the usage limit): only with `auto` on, and not for a step that is already [x];
/// - a failure that waited for the other chats in the project is checked again once none of them is working.
/// A chat already finished when the dashboard started is left alone; so is a step whose check is running right now.
pub fn gate_look(mem: &mut AutoMem, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, auto: bool, now: f64) -> Vec<GateAct> {
    use ChatState as C;
    let mut acts = vec![];
    if !b.errors.is_empty() { return acts; }
    mem.gates.retain(|id, _| b.step(*id).is_some());
    for s in &b.steps {
        match chats.get(&s.id) {
            Some(C::Busy | C::NeedsYou) => {
                mem.worked.insert(s.id);
                mem.fin.remove(&s.id);
                // The user is working on a step that was paused for them: it gets its fix rounds again.
                if let Some(g) = mem.gates.get_mut(&s.id).filter(|g| matches!(g.phase, CheckPhase::Paused(_))) { g.phase = CheckPhase::Fixing; g.attempt.fixes = 0; g.at = now; }
            }
            Some(c @ (C::Finished | C::Failed)) if mem.worked.contains(&s.id) => {
                let since = *mem.fin.entry(s.id).or_insert(now);
                if now - since < GATE_SETTLE_MS { continue; }
                mem.worked.remove(&s.id);
                mem.fin.remove(&s.id);
                // Not a step to check: reset to "to do", its check running right now, or one that passed and is done (a follow-up question in its chat).
                if s.status == Status::Todo || mem.gates.get(&s.id).is_some_and(|g| g.phase == CheckPhase::Running || (g.phase == CheckPhase::Passed && s.status == Status::Done)) { continue; }
                match c {
                    // A worktree step always goes through the gate: with no check it passes at once, and the merge is what follows.
                    C::Finished => if let Some(cmd) = b.check_for(s.id) { acts.push(GateAct::Check { id: s.id, command: cmd.to_string() }); } else if s.worktree { acts.push(GateAct::Check { id: s.id, command: String::new() }); },
                    _ => if auto && s.status != Status::Done { acts.push(GateAct::Stopped(s.id)); },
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

/// `--board-selftest`: the decisions above on made-up boards. No chats, no files, no tokens.
pub fn selftest() -> bool {
    use {AutoAct as A, ChatState as C, TaskState as T};
    let mut ok = true;
    let mut check = |name: &str, pass: bool| { println!("{} {name}", if pass { "ok  " } else { "FAIL" }); ok &= pass; };
    let board = |marks: [char; 5]| parse(&format!("# Board: t\n# Stage 1: A\n## [{}] 1. a\n## [{}] 2. b\n# Stage 2: B\n## [{}] 3. c\n## [{}] 4. d\n# Stage 3: C\n## [{}] 5. e\n", marks[0], marks[1], marks[2], marks[3], marks[4]));
    let chats = |list: &'static [(u32, ChatState)]| move |id: u32| list.iter().find(|x| x.0 == id).map(|x| (format!("s{id}"), x.1));
    let ids = |acts: &[A]| -> Vec<u32> { acts.iter().flat_map(|a| match a { A::Start(h) => h.iter().map(|h| h.id).collect(), A::Continue(_) => vec![] }).collect() };
    let (h, now) = (3600e3, 1e12);
    let s = ADVANCE_SETTLE_MS;
    let hot = Some(Pause { pct: 93.0, weekly: false, until: Some(now + h) });

    // The pause itself.
    check("under 90% is no pause", pause(Some((89.9, Some(now + h))), Some((50.0, None))).is_none() && pause(None, None).is_none());
    check("5-hour at 90% pauses until its reset", pause(Some((90.0, Some(now + h))), Some((40.0, Some(now + 50.0 * h)))) == Some(Pause { pct: 90.0, weekly: false, until: Some(now + h) }));
    check("both high: the later reset counts", pause(Some((95.0, Some(now + h))), Some((91.0, Some(now + 50.0 * h)))) == Some(Pause { pct: 91.0, weekly: true, until: Some(now + 50.0 * h) }));
    check("unknown reset still pauses", pause(Some((99.0, None)), None) == Some(Pause { pct: 99.0, weekly: false, until: None }));

    // Auto-advance.
    let open = board(['x', '~', ' ', ' ', ' ']);
    let open_t = open.tasks(chats(&[(2, C::Busy)]));
    let done = board(['x', 'x', ' ', ' ', ' ']);
    let done_t = done.tasks(|_| None);
    let mut m = AutoMem::default();
    check("first look after a (re)start starts nothing", auto_step(&mut m, &done, &done_t, true, None, false, now).is_empty());
    check("a stage still running starts nothing", auto_step(&mut AutoMem::default(), &open, &open_t, true, None, false, now).is_empty() && { let mut m = AutoMem::default(); auto_step(&mut m, &open, &open_t, true, None, false, now); auto_step(&mut m, &open, &open_t, true, None, false, now).is_empty() });
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    check("stage done -> waits for the board to settle first", auto_step(&mut m, &done, &done_t, true, None, false, now).is_empty() && auto_step(&mut m, &done, &done_t, true, None, false, now + s - 1.0).is_empty());
    let a = auto_step(&mut m, &done, &done_t, true, None, false, now + s);
    check("stage done -> the next stage starts, every task of it", ids(&a) == [3, 4] && matches!(&a[0], A::Start(h) if h.iter().all(|h| h.auto)));
    check("...and only once, though the tasks still read as ready", auto_step(&mut m, &done, &done_t, true, None, false, now + s).is_empty());
    // A chat that can't finish splits: the rest becomes a new stage right after its own, and its step is [x] in the same write.
    let split = parse("# Board: t
# Stage 1: A
## [x] 1. a
## [x] 2. b
Done: x. Left: y.
# Stage 2: Rest of 2
## [ ] 6. b rest
# Stage 3: B
## [ ] 3. c
## [ ] 4. d
");
    let split_t = split.tasks(|_| None);
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    auto_step(&mut m, &split, &split_t, true, None, false, now);
    let a = auto_step(&mut m, &split, &split_t, true, None, false, now + s);
    check("a split into a new stage auto-starts the rest, not the stage after it", split.errors.is_empty() && ids(&a) == [6] && matches!(&a[0], A::Start(h) if h.iter().all(|h| h.auto)));
    check("...and only once", auto_step(&mut m, &split, &split_t, true, None, false, now + s).is_empty());
    // The same split written in two edits: [x] first (the board reads as stage B next), the rest stage a few seconds later.
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    let early = auto_step(&mut m, &done, &done_t, true, None, false, now + 1e3);
    let mid = auto_step(&mut m, &split, &split_t, true, None, false, now + 8e3);
    let a = auto_step(&mut m, &split, &split_t, true, None, false, now + 8e3 + s);
    check("a split written in two edits still starts only the rest", early.is_empty() && mid.is_empty() && ids(&a) == [6]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, false, None, false, now);
    check("toggle off: nothing starts", auto_step(&mut m, &done, &done_t, false, None, false, now).is_empty() && auto_step(&mut m, &done, &done_t, true, None, false, now).is_empty());
    // Step 2 failed: stage 1 isn't done, so the board doesn't move.
    let failed_t = open.tasks(chats(&[(2, C::Failed)]));
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    check("a failed task holds its stage", failed_t[&2].state == T::Failed && auto_step(&mut m, &open, &failed_t, true, None, false, now).is_empty());
    let check_t = open.tasks(chats(&[(2, C::Finished)]));
    check("a to-check task holds its stage", check_t[&2].state == T::Check && auto_step(&mut m, &open, &check_t, true, None, false, now).is_empty());
    // The next stage already has a problem task in it: leave it alone.
    let mixed = board(['x', 'x', '~', ' ', ' ']);
    let mixed_t = mixed.tasks(chats(&[(3, C::Failed)]));
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    check("no advance into a stage with a failed task", auto_step(&mut m, &mixed, &mixed_t, true, None, false, now).is_empty());
    let bad = parse("# Stage 1: A\n## [x] 1. a\n# Stage 2: B\n## [ ] 2. b\n## [ ] 2. c\n");
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    m.hold(Held { id: 2, auto: false, mode: None, model: None, at: None });
    check("a board file with errors starts nothing", !bad.errors.is_empty() && auto_step(&mut m, &bad, &bad.tasks(|_| None), true, None, false, now).is_empty());

    // Needs: a step starts when what it needs is done, not when its whole stage before is.
    let nb = |marks: [char; 3]| parse(&format!("# Stage 1: A
## [{}] 1. a
## [{}] 2. b
# Stage 2: B
## [ ] 3. c
Needs: 1
## [ ] 4. d
## [{}] 5. e
Needs: none
", marks[0], marks[1], marks[2]));
    let (n0, n1) = (nb([' ', '~', ' ']), nb(['x', '~', ' ']));
    let (n0_t, n1_t) = (n0.tasks(chats(&[(2, C::Busy)])), n1.tasks(chats(&[(2, C::Busy)])));
    check("needs: only what has its needs done is ready", [1, 3, 4, 5].map(|i| n0_t[&i].state) == [T::Ready, T::Waiting, T::Waiting, T::Ready]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &n0, &n0_t, true, None, false, now);
    check("needs: nothing moves while nothing finished", auto_step(&mut m, &n0, &n0_t, true, None, false, now + s).is_empty());
    check("needs: step 1 done -> its dependant waits for the board to settle", auto_step(&mut m, &n1, &n1_t, true, None, false, now + s).is_empty());
    let a = auto_step(&mut m, &n1, &n1_t, true, None, false, now + 2.0 * s);
    check("...then starts alone while step 2 still runs, and not the step needing the whole stage", n1_t[&4].state == T::Waiting && ids(&a) == [3] && matches!(&a[0], A::Start(h) if h.iter().all(|h| h.auto)));
    check("...once", auto_step(&mut m, &n1, &n1_t, true, None, false, now + 3.0 * s).is_empty());
    let cyc = parse("# Stage 1: A
## [x] 1. a
## [ ] 2. b
Needs: 3
## [ ] 3. c
Needs: 2
");
    let mut m = AutoMem::default();
    m.hold(Held { id: 2, auto: false, mode: None, model: None, at: None });
    check("needs: a cycle starts nothing and is an error", !cyc.errors.is_empty() && auto_step(&mut m, &cyc, &cyc.tasks(|_| None), true, None, false, now).is_empty());

    // Files: a step with a list waits only on its Needs and on unfinished steps that share its files, not on the stages before it.
    let fb = |marks: [char; 3]| parse(&format!("# Stage 1: A
## [{}] 1. a
Files: src/ui.rs
## [ ] 2. b
Files: src/UI.rs, src/look.rs
## [{}] 3. c
Files: src/phone.rs
# Stage 2: B
## [{}] 4. d
Files: src/phone.*
## [ ] 5. e
Files: assets/
## [ ] 6. f
Files: `ui.rs` if needed
", marks[0], marks[1], marks[2]));
    let f0 = fb(['~', ' ', ' ']);
    let f0_t = f0.tasks(chats(&[(1, C::Busy)]));
    check("files: a started step holds its files, the earlier of two ready ones goes first, others start at once",
        f0.errors.is_empty() && [1, 2, 3, 4, 5, 6].map(|i| f0_t[&i].state) == [T::Running, T::Waiting, T::Ready, T::Waiting, T::Ready, T::Waiting]);
    check("files: a held step says what holds it", f0.waits_on(2, |y| y == 1) == "1: src/ui.rs" && f0.waits_on(4, |_| false) == "3: src/phone.rs" && f0.waits_on(6, |_| false) == "1, 2, 3, 4: src/phone.*, 5: assets");
    let f1 = fb(['x', ' ', ' ']);
    let f1_t = f1.tasks(|_| None);
    let mut m = AutoMem::default();
    auto_step(&mut m, &f0, &f0_t, true, None, false, now);
    auto_step(&mut m, &f1, &f1_t, true, None, false, now);
    let a = auto_step(&mut m, &f1, &f1_t, true, None, false, now + s);
    check("files: the holder done -> the held step starts by itself, alone", ids(&a) == [2]);
    let f2 = fb(['x', '~', ' ']);
    let f2_t = f2.tasks(chats(&[(3, C::Failed)]));
    check("files: a failed step still holds its files", f2_t[&3].state == T::Failed && f2_t[&4].state == T::Waiting);
    let f3 = fb(['x', 'x', ' ']);
    check("files: ...until it is done", f3.tasks(|_| None)[&4].state == T::Ready);

    // Auto-pause.
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now);
    check("paused: the advance waits", auto_step(&mut m, &done, &done_t, true, hot, false, now + s).is_empty() && m.held.len() == 2);
    check("...and goes when the limit has reset", ids(&auto_step(&mut m, &done, &done_t, true, None, false, now + h)) == [3, 4] && m.held.is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now + s);
    check("\"Start now anyway\" releases it", ids(&auto_step(&mut m, &done, &done_t, true, hot, true, now + s)) == [3, 4]);
    let mut m = AutoMem::default();
    m.hold(Held { id: 3, auto: false, mode: Some("auto".into()), model: None, at: None });
    m.hold(Held { id: 3, auto: false, mode: None, model: None, at: None });
    m.hold(Held { id: 5, auto: false, mode: None, model: None, at: None });
    check("a start clicked while paused waits", auto_step(&mut m, &done, &done_t, false, hot, false, now).is_empty() && m.held.len() == 2);
    let a = auto_step(&mut m, &done, &done_t, false, None, false, now + h);
    check("...then starts with the mode it was clicked with", ids(&a) == [3, 5] && matches!(&a[0], A::Start(h) if h[0].mode.as_deref() == Some("auto")));
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now + s);
    check("(auto steps were held)", m.held.len() == 2);
    m.hold(Held { id: 5, auto: false, mode: None, model: None, at: None });
    auto_step(&mut m, &done, &done_t, false, hot, false, now);
    check("toggle switched off while waiting: only the clicked start is kept", m.held.iter().map(|h| h.id).collect::<Vec<_>>() == [5]);
    let started_t = done.tasks(chats(&[(3, C::Busy)]));
    let mut m = AutoMem::default();
    m.hold(Held { id: 3, auto: false, mode: None, model: None, at: None });
    check("a waiting start is dropped once the task runs anyway", auto_step(&mut m, &done, &started_t, false, hot, false, now).is_empty() && m.held.is_empty());

    // Auto-continue.
    let lim = board(['x', 'x', '~', '~', ' ']);
    let lim_t = lim.tasks(chats(&[(3, C::LimitHit), (4, C::Failed)]));
    let mut m = AutoMem::default();
    check("limit stop: nothing while the limit is still full", lim_t[&3].state == T::Paused && auto_step(&mut m, &lim, &lim_t, false, hot, false, now).is_empty() && m.resume_at().get(&3) == Some(&(now + h)));
    check("...nor with \"Start now anyway\"", auto_step(&mut m, &lim, &lim_t, false, hot, true, now + 60e3).is_empty());
    check("...nor with it while no pause shows", auto_step(&mut m, &lim, &lim_t, false, None, true, now + 120e3).is_empty() && m.resume_at().get(&3) == Some(&(now + h)));
    check("...nor right at the reset", auto_step(&mut m, &lim, &lim_t, false, None, false, now + h + 1e3).is_empty());
    check("...nor while the weekly limit holds", auto_step(&mut m, &lim, &lim_t, false, Some(Pause { pct: 95.0, weekly: true, until: Some(now + 9.0 * h) }), false, now + 2.0 * h).is_empty());
    check("after the reset it continues, the failed one doesn't", auto_step(&mut m, &lim, &lim_t, false, None, false, now + 2.0 * h) == [A::Continue(3)]);
    check("...once", auto_step(&mut m, &lim, &lim_t, false, None, false, now + 3.0 * h).is_empty() && m.resume_at().is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &lim, &lim_t, false, None, false, now);
    check("a limit stop with no reset time showing waits for you", m.resume_at().is_empty() && auto_step(&mut m, &lim, &lim_t, false, None, false, now + 9.0 * h).is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &lim, &lim_t, false, None, false, now);
    auto_step(&mut m, &lim, &lim_t, false, hot, false, now + 30e3);
    check("the reset time may show up a moment after the stop", auto_step(&mut m, &lim, &lim_t, false, None, false, now + 2.0 * h) == [A::Continue(3)]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &lim, &lim_t, false, None, false, now);
    auto_step(&mut m, &lim, &lim_t, false, hot, false, now + 2.0 * h);
    check("...but not hours later", auto_step(&mut m, &lim, &lim_t, false, None, false, now + 5.0 * h).is_empty());

    // Dashboard restart. Chats run in hosts that outlive it and are reattached before the first look,
    // so only a chat whose host is really gone reads as finished.
    let dead_t = lim.tasks(chats(&[(3, C::Finished), (4, C::Finished)]));
    check("restart: a task whose host is gone shows as to check", dead_t[&3].state == T::Check && dead_t[&4].state == T::Check);
    let mut m = AutoMem::default();
    check("restart: nothing is started or continued", auto_step(&mut m, &lim, &dead_t, true, None, false, now).is_empty() && auto_step(&mut m, &lim, &dead_t, true, None, false, now + 9.0 * h).is_empty());
    let kept_t = lim.tasks(chats(&[(3, C::Busy), (4, C::NeedsYou)]));
    let mut m = AutoMem::default();
    check("restart: a reattached chat keeps its task running / needing you", kept_t[&3].state == T::Running && kept_t[&4].state == T::NeedsYou);
    check("...and nothing starts beside it", auto_step(&mut m, &lim, &kept_t, true, None, false, now).is_empty() && auto_step(&mut m, &lim, &kept_t, true, None, false, now + h).is_empty());
    let mut m = AutoMem::default();
    check("restart: a reattached limit-stopped chat waits for the reset showing now", auto_step(&mut m, &lim, &lim_t, true, hot, false, now).is_empty() && m.resume_at().get(&3) == Some(&(now + h)));
    check("...then continues in its live host", auto_step(&mut m, &lim, &lim_t, true, None, false, now + 2.0 * h) == [A::Continue(3)]);

    // The limit queue: a 5-hour pause queues what is ready for the reset, and the queue survives a restart.
    let at = now + h;
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, true, None, false, now);
    check("limit queue: a pause that is already on at the first look queues nothing", { let mut f = AutoMem::default(); auto_step(&mut f, &done, &done_t, true, hot, false, now); auto_step(&mut f, &done, &done_t, true, hot, false, now + 1e3); f.held.is_empty() });
    auto_step(&mut m, &done, &done_t, true, hot, false, now + 1e3);
    check("limit queue: a 5-hour pause queues the ready steps for the reset", m.held.iter().map(|x| (x.id, x.at, x.auto)).collect::<Vec<_>>() == [(3, Some(at), true), (4, Some(at), true)]);
    check("...they wait for the reset, though no pause shows (a restart, stale meters)", auto_step(&mut m, &done, &done_t, true, None, false, now + h - 1.0).is_empty() && m.held.len() == 2);
    let (sh, sr) = m.saved_queue();
    let mut m2 = AutoMem::default();
    m2.restore_queue(sh, sr);
    check("...a restart keeps the queue: nothing early, both on time", auto_step(&mut m2, &done, &done_t, true, None, false, now + h - 1.0).is_empty() && ids(&auto_step(&mut m2, &done, &done_t, true, None, false, now + h)) == [3, 4]);
    check("...then they start", ids(&auto_step(&mut m, &done, &done_t, true, None, false, at)) == [3, 4] && m.held.is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, true, None, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now + 1e3);
    check("limit queue: \"Start now anyway\" releases it", ids(&auto_step(&mut m, &done, &done_t, true, hot, true, now + 2e3)) == [3, 4]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, true, None, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now + 1e3);
    let skip = override_until(None, &m.held, now + 2e3);
    check("limit queue: \"Start now anyway\" with no pause showing (a restart, stale meters) skips the reset the starts wait for", skip == Some(at) && ids(&auto_step(&mut m, &done, &done_t, true, None, skip.is_some_and(|t| now + 2e3 < t), now + 2e3)) == [3, 4]);
    check("...a pause that shows is skipped until its reset, or for 5 hours when that isn't known", override_until(hot, &m.held, now) == Some(now + h) && override_until(Some(Pause { pct: 99.0, weekly: false, until: None }), &[], now) == Some(now + 5.0 * h));
    let free = [Held { id: 3, auto: true, mode: None, model: None, at: None }, Held { id: 4, auto: true, mode: None, model: None, at: Some(now - 1.0) }];
    check("...and with nothing waiting on a limit there is nothing to skip", override_until(None, &free, now).is_none() && override_until(None, &[], now).is_none());
    let wk = Some(Pause { pct: 95.0, weekly: true, until: Some(now + 50.0 * h) });
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, true, None, false, now);
    auto_step(&mut m, &done, &done_t, true, wk, false, now + 1e3);
    check("limit queue: the weekly limit queues nothing", m.held.is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, false, None, false, now);
    auto_step(&mut m, &done, &done_t, false, hot, false, now + 1e3);
    check("limit queue: auto-advance off queues nothing", m.held.is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &mixed, &mixed_t, true, None, false, now);
    auto_step(&mut m, &mixed, &mixed_t, true, hot, false, now + 1e3);
    check("limit queue: a stage with a failed task queues nothing", m.held.is_empty());
    let mut m = AutoMem::default();
    m.hold(Held { id: 3, auto: false, mode: Some("auto".into()), model: None, at: queue_time(hot) });
    check("limit queue: a start clicked during the pause waits for the reset too", auto_step(&mut m, &done, &done_t, false, None, false, now + h - 1.0).is_empty() && ids(&auto_step(&mut m, &done, &done_t, false, None, false, now + h)) == [3]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &lim, &lim_t, false, hot, false, now);
    let (sh, sr) = m.saved_queue();
    let mut m2 = AutoMem::default();
    m2.restore_queue(sh, sr);
    check("limit queue: a restart keeps the continue time of a limit-stopped chat", m2.resume_at().get(&3) == Some(&(now + h)) && auto_step(&mut m2, &lim, &lim_t, false, None, false, now + 2.0 * h) == [A::Continue(3)]);
    check("...but not one that was already sent", { let mut m = AutoMem::default(); auto_step(&mut m, &lim, &lim_t, false, hot, false, now); auto_step(&mut m, &lim, &lim_t, false, None, false, now + 2.0 * h); m.saved_queue().1.is_empty() });

    // The gate: a step's check when its chat finishes.
    {
        use crate::gate::{Action as G, CheckResult, End, Outcome};
        let gb = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: A\n## [~] 1. a\nFiles: src/a.rs\n\n## [ ] 2. b\nFiles: src/b.rs\n\n# Stage 2: B\n## [ ] 3. c\nNeeds: 1\nFiles: src/c.rs\n");
        let gb_done = parse(&gb.raw.replace("[~] 1.", "[x] 1."));
        let gb_none = parse(&gb.raw.replace("Check: cargo test", "Check: none"));
        let one = |c: ChatState| std::collections::HashMap::from([(1u32, c)]);
        let (g, files) = (GATE_SETTLE_MS, vec!["src/a.rs".to_string()]);
        let ctx = || GateCtx { effort: Some("medium"), model: Some("sonnet"), files: Some(&files), command: "cargo test" };
        let bad = |f: &[&str]| CheckResult { outcome: Outcome::Exited(101), tail: "boom".into(), files: f.iter().map(|s| s.to_string()).collect() };
        let ok_r = CheckResult { outcome: Outcome::Exited(0), tail: String::new(), files: vec![] };
        let ok_r2 = || CheckResult { outcome: Outcome::Exited(0), tail: String::new(), files: vec![] };
        let run = || vec![GateAct::Check { id: 1, command: "cargo test".into() }];
        check("gate: the board's Check: line is the step's check", gb.check_for(1) == Some("cargo test") && gb_none.check_for(1).is_none());

        let mut m = AutoMem::default();
        check("gate: a chat already finished at a restart isn't checked", gate_look(&mut m, &gb, &one(C::Finished), true, now).is_empty() && gate_look(&mut m, &gb, &one(C::Finished), true, now + 9.0 * h).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        check("gate: a finished chat has to look finished a moment", gate_look(&mut m, &gb, &one(C::Finished), true, now + 1e3).is_empty() && gate_look(&mut m, &gb, &one(C::Finished), true, now + 1e3 + g - 1.0).is_empty());
        check("...then its check runs, once", gate_look(&mut m, &gb, &one(C::Finished), true, now + 1e3 + g) == run() && gate_look(&mut m, &gb, &one(C::Finished), true, now + 2e3 + g).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        gate_look(&mut m, &gb, &one(C::Finished), true, now + 1e3);
        gate_look(&mut m, &gb, &one(C::Busy), true, now + 2e3);
        check("gate: a chat that went on working starts the wait again", gate_look(&mut m, &gb, &one(C::Finished), true, now + 3e3 + g - 1.0).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        gate_look(&mut m, &gb_none, &one(C::Finished), true, now);
        check("gate: `Check: none` runs nothing", gate_look(&mut m, &gb_none, &one(C::Finished), true, now + g).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb_done, &one(C::Busy), true, now);
        gate_look(&mut m, &gb_done, &one(C::Finished), true, now);
        check("gate: a step its chat marked [x] is checked too", gate_look(&mut m, &gb_done, &one(C::Finished), true, now + g) == run());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        gate_look(&mut m, &gb, &one(C::LimitHit), true, now + g);
        check("gate: a limit stop isn't a finish (the chat is continued later)", gate_look(&mut m, &gb, &one(C::LimitHit), true, now + 2.0 * g).is_empty() && { gate_look(&mut m, &gb, &one(C::Busy), true, now + 3.0 * g); gate_look(&mut m, &gb, &one(C::Finished), true, now + 4.0 * g); gate_look(&mut m, &gb, &one(C::Finished), true, now + 5.0 * g) == run() });

        // pass -> done
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        check("gate: a pass marks the step done", m.gates[&1].phase == CheckPhase::Running && m.gate_decide(1, End::Finished, Some(ok_r.clone()), &ctx(), now) == G::Done && m.gates[&1].phase == CheckPhase::Passed);
        m.gate_begin(1, &ctx(), now + h);
        check("...and a later run of the same step starts over", m.gates[&1].phase == CheckPhase::Running && m.gates[&1].attempt.fixes == 0 && m.gates[&1].result.is_none());

        // fail -> fix twice, then one rung up, ... then pause
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        let fix = |m: &mut AutoMem| matches!(m.gate_decide(1, End::Finished, Some(bad(&["src/a.rs"])), &ctx(), now), G::Fix { .. });
        check("gate: a failing check sends the output to the same chat, twice", fix(&mut m) && m.gates[&1].phase == CheckPhase::Fixing && m.gates[&1].attempt.fixes == 1 && fix(&mut m) && m.gates[&1].attempt.fixes == 2);
        let a = m.gate_decide(1, End::Finished, Some(bad(&["src/a.rs"])), &ctx(), now);
        check("...then the step is retried one effort up", a == G::Retry { effort: "high".into(), model: Some("sonnet".into()) } && m.gates[&1].phase == CheckPhase::Retrying && m.gates[&1].retries == 1 && m.gates[&1].attempt.fixes == 0 && m.gates[&1].attempt.effort.as_deref() == Some("high"));
        check("...and the tail of the failure is kept", m.gates[&1].result.as_ref().is_some_and(|r| r.tail == "boom" && r.code() == Some(101)));
        let (mut seen, mut last) = (vec![], G::Done);
        for _ in 0..12 { last = m.gate_decide(1, End::Finished, Some(bad(&["src/a.rs"])), &ctx(), now); if let G::Retry { effort, model } = &last { seen.push((effort.clone(), model.clone())); } if matches!(last, G::Pause { .. }) { break; } }
        check("...up to xhigh, then Opus, then it pauses for you", seen == [("xhigh".to_string(), Some("sonnet".to_string())), ("xhigh".to_string(), Some("opus".to_string()))] && matches!(&last, G::Pause { .. }) && matches!(m.gates[&1].phase, CheckPhase::Paused(_)));
        let mut m2 = AutoMem::default();
        m2.gates = m.gates.clone();
        gate_look(&mut m2, &gb, &one(C::Busy), true, now);
        check("gate: working on a paused step again gives it fix rounds again", m2.gates[&1].phase == CheckPhase::Fixing && m2.gates[&1].attempt.fixes == 0);

        // a sibling chat may have broken the check
        let mut m = AutoMem::default();
        m.siblings_busy = true;
        m.gate_begin(1, &ctx(), now);
        check("gate: a failure in files that aren't the step's waits for the other chats", m.gate_decide(1, End::Finished, Some(bad(&["src/other.rs"])), &ctx(), now) == G::WaitForSiblings && m.gates[&1].phase == CheckPhase::Waiting && m.gates[&1].attempt.fixes == 0);
        check("...nothing runs while they work, and the board doesn't advance", gate_look(&mut m, &gb, &Default::default(), true, now + 9.0 * h).is_empty());
        m.siblings_busy = false;
        check("...the check runs again when they are done", gate_look(&mut m, &gb, &Default::default(), true, now + 9.0 * h) == run());
        m.gate_begin(1, &ctx(), now + 9.0 * h);
        check("...and then it is the step's", matches!(m.gate_decide(1, End::Finished, Some(bad(&["src/other.rs"])), &ctx(), now), G::Fix { .. }));

        // stopped early
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        gate_look(&mut m, &gb, &one(C::Failed), true, now);
        check("gate: a chat that stopped early is retried one level up", gate_look(&mut m, &gb, &one(C::Failed), true, now + g) == [GateAct::Stopped(1)]
            && m.gate_decide(1, End::StoppedEarly, None, &ctx(), now) == G::Retry { effort: "high".into(), model: Some("sonnet".into()) });
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), false, now);
        gate_look(&mut m, &gb, &one(C::Failed), false, now);
        check("...only with auto-advance on", gate_look(&mut m, &gb, &one(C::Failed), false, now + g).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb_done, &one(C::Busy), true, now);
        gate_look(&mut m, &gb_done, &one(C::Failed), true, now);
        check("...and not once the step is marked done", gate_look(&mut m, &gb_done, &one(C::Failed), true, now + g).is_empty());
        let top = GateCtx { effort: Some("xhigh"), model: Some("opus"), files: None, command: "cargo test" };
        check("...at the top it pauses the step", matches!(AutoMem::default().gate_decide(1, End::StoppedEarly, None, &top, now), G::Pause { .. }));
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        check("gate: a check that can't start pauses the step", matches!(m.gate_decide(1, End::Finished, Some(CheckResult { outcome: Outcome::NotStarted("no shell".into()), tail: String::new(), files: vec![] }), &ctx(), now), G::Pause { .. }));
        check("gate: a step that left the board loses its gate", { let mut m = AutoMem::default(); m.gate_begin(9, &ctx(), now); gate_look(&mut m, &gb, &Default::default(), true, now); m.gates.is_empty() });

        // the board waits for a check that is still running
        let mut m = AutoMem::default();
        auto_step(&mut m, &open, &open_t, true, None, false, now);
        m.gate_begin(2, &ctx(), now);
        auto_step(&mut m, &done, &done_t, true, None, false, now + s);
        check("gate: the next stage doesn't start while a check runs", auto_step(&mut m, &done, &done_t, true, None, false, now + 3.0 * s).is_empty());
        m.gate_decide(2, End::Finished, Some(ok_r), &ctx(), now + 3.0 * s);
        auto_step(&mut m, &done, &done_t, true, None, false, now + 3.0 * s);
        check("...it starts once the check passed", ids(&auto_step(&mut m, &done, &done_t, true, None, false, now + 4.0 * s)) == [3, 4]);
        // a step its chat marked [x] whose check then fails: the stage after it must not start in between
        let mut m = AutoMem::default();
        auto_step(&mut m, &open, &open_t, true, None, false, now);
        auto_step(&mut m, &done, &done_t, true, None, false, now + 1e3);
        m.gate_begin(2, &ctx(), now + 2e3);
        auto_step(&mut m, &done, &done_t, true, None, false, now + 3e3);
        m.gate_decide(2, End::Finished, Some(bad(&["src/a.rs"])), &ctx(), now + s + 5e3);
        check("gate: a failed check of a self-marked step doesn't let the next stage start", auto_step(&mut m, &done, &done_t, true, None, false, now + s + 6e3).is_empty());
        // a passed step whose chat is asked something later isn't checked again
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        m.gate_decide(1, End::Finished, Some(ok_r2()), &ctx(), now);
        gate_look(&mut m, &gb_done, &one(C::Busy), true, now + h);
        gate_look(&mut m, &gb_done, &one(C::Finished), true, now + h);
        check("gate: a passed, done step isn't checked again after a follow-up", gate_look(&mut m, &gb_done, &one(C::Finished), true, now + h + g).is_empty());
        check("gate: a fresh start drops the gate", { m.gate_reset(1); m.gates.is_empty() });
        // a worktree step with no check still goes through the gate (it passes at once; the merge follows)
        let wb = parse("# Board: t\n\n# Stage 1: A\n## [~] 1. a\nWorktree: yes\nFiles: src/a.rs\n\n## [~] 2. b\nFiles: src/b.rs\n");
        let two = |c: ChatState| std::collections::HashMap::from([(1u32, c), (2u32, c)]);
        let mut m = AutoMem::default();
        gate_look(&mut m, &wb, &two(C::Busy), true, now);
        gate_look(&mut m, &wb, &two(C::Finished), true, now + 1e3);
        check("gate: a worktree step with no check is gated with an empty command, a plain one isn't", wb.steps[0].worktree && gate_look(&mut m, &wb, &two(C::Finished), true, now + 1e3 + g) == vec![GateAct::Check { id: 1, command: String::new() }]);
    }
    println!("{}", if ok { "board selftest passed" } else { "board selftest FAILED" });
    ok
}

pub fn path_for(project: &str) -> PathBuf { Path::new(project).join(REL_PATH) }

/// `## [x] 12. Title` -> (status, id, title). None if the line isn't a step heading at all;
/// Some(Err) if it starts like one ("## [") but is malformed.
fn parse_heading(line: &str) -> Option<Result<(Status, u32, String), String>> {
    let rest = line.strip_prefix("## [")?;
    let mut it = rest.chars();
    let (Some(c), Some(']')) = (it.next(), it.next()) else { return Some(Err(format!("Bad step heading: {line}"))) };
    let Some(status) = Status::from_char(c) else { return Some(Err(format!("Unknown status [{c}]: {line}"))) };
    let after = it.as_str().trim_start();
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    let Ok(id) = digits.parse::<u32>() else { return Some(Err(format!("Step has no number: {line}"))) };
    let title = after[digits.len()..].trim_start_matches(['.', ')', ':']).trim().to_string();
    Some(Ok((status, id, title)))
}

/// `# Stage 2: Ports` / `# Stage: Ports` / `# Stage 2` -> the title ("" if none). The number is only for the reader: stages go in file order.
fn parse_stage(line: &str) -> Option<String> {
    let head = line.get(..7)?;
    if !head.eq_ignore_ascii_case("# stage") { return None; }
    let rest = line[7..].trim_start();
    if !(rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_digit() || c == ':')) { return None; }
    Some(rest.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['.', ')', ':', '-', ' ']).trim().to_string())
}

/// `# Stage One` / `# Stage - X`: starts like a stage heading but isn't one parse_stage accepts. Other words (`# Stage fright`) stay text.
fn stage_error(line: &str) -> Option<String> {
    let head = line.get(..7)?;
    if !head.eq_ignore_ascii_case("# stage") { return None; }
    let rest = &line[7..];
    let spaced = rest.starts_with(char::is_whitespace);
    let rest = rest.trim_start();
    let first = rest.chars().next()?;
    if !spaced && !first.is_ascii_punctuation() { return None; }
    let word: String = rest.chars().take_while(|c| c.is_alphabetic()).collect::<String>().to_ascii_lowercase();
    const NUMS: [&str; 20] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen", "twenty"];
    if (first.is_ascii_punctuation() && first != ':') || NUMS.contains(&word.as_str()) { Some(format!("Bad stage heading (write `# Stage 2: Title`): {line}")) } else { None }
}

/// `Agent: name` (also `**Agent:** name`, `` `name` ``) -> the agent name. Names are letters, digits, `-`, `_`, `:`, `.`.
fn agent_line(line: &str) -> Option<String> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..6)?;
    if !head.eq_ignore_ascii_case("agent:") { return None; }
    let name = l[6..].trim().trim_start_matches(['*', '_']).trim().trim_matches(['`', '*', '_', '"']).trim();
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))).then(|| name.to_string())
}

/// `Needs: 3, 5` (also `**Needs:** #3 and #5`, `Needs: none`) -> the ids. A line that has anything else after `Needs:` isn't a Needs line.
fn needs_line(line: &str) -> Option<Vec<u32>> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..6)?;
    if !head.eq_ignore_ascii_case("needs:") { return None; }
    let rest = l[6..].trim().trim_start_matches(['*', '_']).trim().trim_end_matches(['.', '*', '_']);
    if rest.eq_ignore_ascii_case("none") || rest == "-" { return Some(vec![]); }
    let toks: Vec<&str> = rest.split(|c: char| c == ',' || c == '&' || c.is_whitespace()).filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("and")).collect();
    if toks.is_empty() { return None; }
    let mut out = vec![];
    for t in toks { let id = t.trim_start_matches('#').parse::<u32>().ok()?; if !out.contains(&id) { out.push(id); } }
    Some(out)
}

/// `Effort: high` (also `**Effort:** high`). None = not an Effort line (nothing or several words after it); Some(None) = an Effort line with a value
/// that isn't low|medium|high|xhigh.
fn effort_line(line: &str) -> Option<Option<String>> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..7)?;
    if !head.eq_ignore_ascii_case("effort:") { return None; }
    let rest = l[7..].trim().trim_start_matches(['*', '_']).trim().trim_matches(['.', '*', '_', '`']).trim();
    if rest.is_empty() || rest.split_whitespace().count() != 1 { return None; }
    let v = rest.to_ascii_lowercase();
    Some(["low", "medium", "high", "xhigh"].contains(&v.as_str()).then_some(v))
}

/// `Check: cargo check && cargo test` (also `**Check:**`, the command in backticks). None = not a Check line or nothing after it.
fn check_line(line: &str) -> Option<String> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..6)?;
    if !head.eq_ignore_ascii_case("check:") { return None; }
    let rest = l[6..].trim_start_matches(['*', '_']).trim();
    let rest = rest.strip_prefix('`').and_then(|r| r.strip_suffix('`')).filter(|r| !r.contains('`')).unwrap_or(rest).trim();
    (!rest.is_empty()).then(|| rest.to_string())
}

/// `Worktree: yes` (also `**Worktree:** yes`). None = not a Worktree line; Some(true) for yes/true, Some(false) for anything else.
fn worktree_line(line: &str) -> Option<bool> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..9)?;
    if !head.eq_ignore_ascii_case("worktree:") { return None; }
    let v = l[9..].trim().trim_start_matches(['*', '_']).trim().trim_matches(['.', '*', '_', '`']).trim().to_ascii_lowercase();
    Some(v == "yes" || v == "true")
}

/// `Files: src/board.rs, assets/, src/phone.*` (also `**Files:**`, items in backticks, a `.` at the end, `Files: none`). None = not a Files line;
/// Some(None) = a Files line that isn't only paths separated by commas (words, brackets, spaces inside an item: "`ui.rs` if needed",
/// "Not `look.rs`"), so nothing on it can be trusted. Paths come out lower case with `/`, without `./` in front or `/` at the end.
pub(crate) fn files_line(line: &str) -> Option<Option<Vec<String>>> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..6)?;
    if !head.eq_ignore_ascii_case("files:") { return None; }
    let rest = l[6..].trim_start_matches(['*', '_']).trim();
    let rest = rest.strip_suffix('.').unwrap_or(rest).trim();
    if rest.eq_ignore_ascii_case("none") || rest == "-" { return Some(Some(vec![])); }
    let mut out = vec![];
    for item in rest.split(',') {
        let t = item.trim();
        let t = t.strip_prefix('`').and_then(|x| x.strip_suffix('`')).unwrap_or(t);
        // A path has a `/`, `.` or `*` in it: a lone word ("TBD", "all", "docs") isn't trusted.
        if t.is_empty() || !t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '/' | '\\' | '*' | '+')) || !t.contains(['/', '\\', '.', '*']) { return Some(None); }
        let mut p = t.replace('\\', "/").to_ascii_lowercase();
        while let Some(x) = p.strip_prefix("./") { p = x.to_string(); }
        let p = p.trim_end_matches('/').to_string();
        if p.is_empty() || p == "." { return Some(None); }
        if !out.contains(&p) { out.push(p); }
    }
    Some(Some(out))
}

/// `*` in a `Files:` path matches any run of characters, `/` included. `prefix` = whether `p` matches some text that starts with `s`.
fn glob(p: &[u8], s: &[u8], prefix: bool) -> bool {
    let (mut pi, mut si, mut star, mut mark) = (0, 0, None, 0);
    while si < s.len() {
        if pi < p.len() && p[pi] != b'*' && p[pi] == s[si] { pi += 1; si += 1; }
        else if pi < p.len() && p[pi] == b'*' { star = Some(pi); mark = si; pi += 1; }
        else if let Some(st) = star { pi = st + 1; mark += 1; si = mark; }
        else { return false; }
    }
    if prefix { return true; }
    while pi < p.len() && p[pi] == b'*' { pi += 1; }
    pi == p.len()
}

/// Two `Files:` paths can name the same file: equal, one is a folder holding the other, or a pattern reaches it. A bare name (no `/`)
/// is that name in any folder. Two patterns are compared by the text before their first `*` (may say yes when they don't really meet: safe side).
pub(crate) fn paths_overlap(a: &str, b: &str) -> bool {
    let anywhere = |x: &str, y: &str| !x.contains('/') && x.contains(['.', '*']) && overlap_at(&format!("*/{x}"), y);
    overlap_at(a, b) || anywhere(a, b) || anywhere(b, a)
}

fn overlap_at(a: &str, b: &str) -> bool {
    let under = |x: &str, dir: &str| x == dir || x.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
    let lit = |p: &str| p[..p.find('*').unwrap_or(p.len())].to_string();
    match (a.contains('*'), b.contains('*')) {
        (false, false) => under(a, b) || under(b, a),
        (true, true) => { let (x, y) = (lit(a), lit(b)); x.starts_with(&y) || y.starts_with(&x) }
        (pa, _) => {
            let (p, l) = if pa { (a, b) } else { (b, a) };
            // The pattern names the file, or a folder it is in, or reaches into `l` when that is a folder (no `.` in its last part).
            let folder = !l.rsplit('/').next().unwrap_or(l).contains('.');
            glob(p.as_bytes(), l.as_bytes(), false) || l.match_indices('/').any(|(i, _)| glob(p.as_bytes(), &l.as_bytes()[..i], false)) || (folder && glob(p.as_bytes(), format!("{l}/").as_bytes(), true))
        }
    }
}

/// The first file two steps' lists share (None = they don't). An unknown list (None) shares every file, except with a step that edits none.
fn overlap(x: Option<&[String]>, y: Option<&[String]>) -> Option<String> {
    match (x, y) {
        (None, None) => Some("any file".into()),
        (Some(xs), None) => xs.first().map(|_| "files not listed".into()),
        (None, Some(ys)) => ys.first().cloned(),
        (Some(xs), Some(ys)) => xs.iter().flat_map(|a| ys.iter().map(move |b| (a, b))).find(|(a, b)| paths_overlap(a, b))
            // Name the more exact of the two: a file over its folder, a plain path over a pattern.
            .map(|(a, b)| if (a.contains('*'), std::cmp::Reverse(a.len())) <= (b.contains('*'), std::cmp::Reverse(b.len())) { a.clone() } else { b.clone() }),
    }
}

/// `Area: name` (also `**Area:** name`) -> the area name.
fn area_line(line: &str) -> Option<String> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..5)?;
    if !head.eq_ignore_ascii_case("area:") { return None; }
    let name = l[5..].trim().trim_start_matches(['*', '_']).trim().trim_matches(['`', '*', '_', '"']).trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Names of the Claude Code agents a chat in `project` can run as: `<project>/.claude/agents/*.md` and `~/.claude/agents/*.md`
/// (the `name:` in the file's front matter, else the file name). Sorted, no duplicates. Small directory reads: backend threads only.
pub fn agents(project: &str) -> Vec<String> {
    let mut dirs = vec![Path::new(project).join(".claude").join("agents")];
    if let Some(h) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) { dirs.push(PathBuf::from(h).join(".claude").join("agents")); }
    let mut out: Vec<String> = dirs.iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()).filter_map(|e| {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("md") { return None; }
        // Called on every state rebuild: a file is only read again when its size or mtime changed.
        type Names = std::collections::HashMap<PathBuf, (Option<std::time::SystemTime>, u64, Option<String>)>;
        static CACHE: std::sync::Mutex<Option<Names>> = std::sync::Mutex::new(None);
        let md = e.metadata().ok();
        let stamp = (md.as_ref().and_then(|m| m.modified().ok()), md.as_ref().map_or(0, |m| m.len()));
        if let Some((t, l, n)) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(&p)) { if (*t, *l) == stamp { return n.clone(); } }
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        let front = text.trim_start().strip_prefix("---").and_then(|r| r.split("\n---").next()).unwrap_or("");
        let name = front.lines().find_map(|l| l.trim().strip_prefix("name:")).map(|n| n.trim().trim_matches(['"', '\'']).to_string()).filter(|n| !n.is_empty())
            .or_else(|| p.file_stem().map(|s| s.to_string_lossy().into_owned()));
        CACHE.lock().unwrap().get_or_insert_default().insert(p, (stamp.0, stamp.1, name.clone()));
        name
    }).collect();
    out.sort_by_key(|a| a.to_lowercase());
    out.dedup();
    out
}

pub fn parse(raw: &str) -> Board {
    let mut b = Board { raw: raw.to_string(), ..Default::default() };
    let mut intro: Vec<&str> = vec![];
    let mut cur: Option<(Step, Vec<&str>)> = None;
    // Steps before the first stage heading (all of them in a file without stages), then the headed stages with their note lines.
    let mut lead: Vec<u32> = vec![];
    let mut stages: Vec<(Stage, Vec<&str>)> = vec![];
    let mut fenced = false;
    let flush = |cur: &mut Option<(Step, Vec<&str>)>, b: &mut Board| if let Some((mut s, mut body)) = cur.take() {
        // `Needs: 3, 5` anywhere in the text: the steps that must be done first.
        if let Some((i, n)) = body.iter().enumerate().find_map(|(i, l)| needs_line(l).map(|n| (i, n))) { s.needs = Some(n); body.remove(i); }
        // `Effort: high` anywhere in the text: the effort its chat starts with (left out of the prompt).
        if let Some((i, e)) = body.iter().enumerate().find_map(|(i, l)| effort_line(l).map(|e| (i, e))) { s.effort = e; body.remove(i); }
        // `Check: <command>` and `Worktree: yes` anywhere in the text (left out of the prompt).
        if let Some((i, c)) = body.iter().enumerate().find_map(|(i, l)| check_line(l).map(|c| (i, c))) { s.check = Some(c); body.remove(i); }
        if let Some((i, w)) = body.iter().enumerate().find_map(|(i, l)| worktree_line(l).map(|w| (i, w))) { s.worktree = w; body.remove(i); }
        // `Agent: <name>` as the first written line of a step suggests the agent its chat runs as.
        if let Some(i) = body.iter().position(|l| !l.trim().is_empty()) { if let Some(a) = agent_line(body[i]) { s.agent = Some(a); body.remove(i); } }
        // `Area: <name>` as the last written line files the step's chat under that area.
        if let Some(i) = body.iter().rposition(|l| !l.trim().is_empty()) { if let Some(a) = area_line(body[i]) { s.area = Some(a); body.remove(i); } }
        if s.area.is_none() && s.status != Status::Done { b.no_area.push(s.id); }
        // The first `Files:` line decides (it stays in the prompt: the chat should see it too).
        s.files = body.iter().find_map(|l| files_line(l)).flatten();
        s.body = body.join("\n").trim().to_string(); b.steps.push(s);
    };
    let mut hidden_stage = false; // a stage heading inside a code block: an error if that block is never closed
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        fenced = fence_after(line, fenced);
        if fenced && parse_stage(line).is_some() { hidden_stage = true; }
        if !fenced {
            if let Some(title) = parse_stage(line) {
                flush(&mut cur, &mut b);
                stages.push((Stage { title, ..Default::default() }, vec![]));
                continue;
            }
            if let Some(e) = stage_error(line) { b.errors.push(e); }
        }
        match parse_heading(line) {
            Some(Ok((status, id, title))) => {
                flush(&mut cur, &mut b);
                if b.steps.iter().any(|s| s.id == id) { b.errors.push(format!("Step {id} appears twice")); }
                match stages.last_mut() { Some((s, _)) => s.steps.push(id), None => lead.push(id) }
                cur = Some((Step { id, status, title, body: String::new(), agent: None, area: None, needs: None, effort: None, check: None, worktree: false, files: None }, vec![]));
            }
            other => {
                if let Some(Err(e)) = other { b.errors.push(e); }
                // A line outside every step is board intro, or the note under a stage heading.
                if let Some((_, body)) = cur.as_mut() { body.push(line); } else if let Some((_, note)) = stages.last_mut() { note.push(line); } else { intro.push(line); }
            }
        }
    }
    flush(&mut cur, &mut b);
    if fenced && hidden_stage { b.errors.push("A ``` code block is never closed, so the stage headings after it are hidden".into()); }
    b.staged = !stages.is_empty();
    b.stages = lead.into_iter().map(|id| Stage { steps: vec![id], ..Default::default() })
        .chain(stages.into_iter().filter(|(s, _)| !s.steps.is_empty()).map(|(mut s, note)| { s.note = note.join("\n").trim().to_string(); s })).collect();
    check_needs(&mut b);
    b.check = intro.iter().find_map(|l| check_line(l));
    b.intro = intro.iter().map(|l| l.strip_prefix("# ").unwrap_or(l)).collect::<Vec<_>>().join("\n").trim().to_string();
    b
}

/// `Needs:` errors: a step that isn't on the board, a step that needs itself, steps that wait on each other (counting the default
/// stage rule, so a step can't need one of a later stage that in turn waits on every earlier stage).
fn check_needs(b: &mut Board) {
    let mut errs = vec![];
    for s in &b.steps {
        let Some(n) = &s.needs else { continue };
        if n.contains(&s.id) { errs.push(format!("Step {} needs itself", s.id)); }
        for id in n.iter().filter(|id| **id != s.id && b.step(**id).is_none()) { errs.push(format!("Step {} needs step {id}, which isn't on the board", s.id)); }
    }
    // Depth-first walk: 1 = on the current path, 2 = finished.
    let mut mark: std::collections::HashMap<u32, u8> = std::collections::HashMap::new();
    let mut cyc: Vec<u32> = vec![];
    fn walk(b: &Board, id: u32, mark: &mut std::collections::HashMap<u32, u8>, path: &mut Vec<u32>, cyc: &mut Vec<u32>) {
        mark.insert(id, 1); path.push(id);
        for n in b.needs(id).into_iter().filter(|n| *n != id && b.step(*n).is_some()) {
            match mark.get(&n) {
                Some(1) => { for x in &path[path.iter().position(|p| *p == n).unwrap_or(0)..] { if !cyc.contains(x) { cyc.push(*x); } } }
                Some(_) => {}
                None => walk(b, n, mark, path, cyc),
            }
        }
        path.pop(); mark.insert(id, 2);
    }
    for s in &b.steps { if !mark.contains_key(&s.id) { walk(b, s.id, &mut mark, &mut vec![], &mut cyc); } }
    if !cyc.is_empty() { cyc.sort(); errs.push(format!("Steps {} wait on each other (check their Needs: lines)", cyc.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", "))); }
    b.errors.extend(errs);
}

/// Whether a ``` code block is open after `line`. Like CommonMark: an opener is ``` (up to 3 spaces in) whose info text has no
/// backtick (so "```cargo test``` first" is inline code, not a fence); a closer is a line of only 3+ backticks.
fn fence_after(line: &str, fenced: bool) -> bool {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 || !t.starts_with("```") { return fenced; }
    let rest = t.trim_start_matches('`');
    if fenced { !rest.trim().is_empty() } else { !rest.contains('`') }
}

/// The file text with step `id`'s status changed, touching only that one heading character.
pub fn with_status(raw: &str, id: u32, status: Status) -> Result<String, String> {
    let b = parse(raw);
    if !b.errors.is_empty() { return Err(format!("Board file needs fixing first: {}", b.errors[0])); }
    let mut out = String::with_capacity(raw.len());
    let mut hit = false;
    for line in raw.split_inclusive('\n') {
        if !hit && matches!(parse_heading(line.trim_end_matches(['\r', '\n'])), Some(Ok((_, i, _))) if i == id) {
            // "## [" is 4 ASCII bytes; the status char after it is checked to be one of ours (ASCII).
            out.push_str("## [");
            out.push(status.as_char());
            out.push_str(&line[5..]);
            hit = true;
        } else { out.push_str(line); }
    }
    if !hit { return Err(format!("Step {id} isn't on the board")); }
    Ok(out)
}

/// Read, change one step's status, write. Runs on a backend job (file IO).
pub fn set_status(project: &str, id: u32, status: Status) -> Result<(), String> {
    let p = path_for(project);
    let mut last = String::new();
    for _ in 0..3 { // a chat writing the board at the same moment: read it again and redo the change on its text
        let raw = std::fs::read_to_string(&p).map_err(|e| format!("Couldn't read the board: {e}"))?;
        let new = with_status(&raw, id, status)?;
        if new == raw { return Ok(()); }
        match write_board(&p, &raw, &new) { Ok(()) => return Ok(()), Err(e) => last = e }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    Err(last)
}

/// Save a changed board: only if the file still holds `raw` (a chat may have edited it since we read it), via temp file + rename
/// so a reader never sees half a board.
fn write_board(p: &std::path::Path, raw: &str, new: &str) -> Result<(), String> {
    if std::fs::read_to_string(p).map_err(|e| format!("Couldn't read the board: {e}"))? != raw { return Err("The board changed while saving; try again".into()); }
    crate::util::write_atomic(p, new.as_bytes()).map_err(|e| format!("Couldn't save the board: {e}"))
}

/// The file text without step `id`: its heading and everything under it up to the next step or stage heading.
/// A stage left with no steps keeps its heading line (it parses as nothing).
pub fn without_step(raw: &str, id: u32) -> Result<String, String> {
    let b = parse(raw);
    if !b.errors.is_empty() { return Err(format!("Board file needs fixing first: {}", b.errors[0])); }
    let (mut out, mut hit, mut skipping, mut fenced) = (String::with_capacity(raw.len()), false, false, false);
    for line in raw.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\r', '\n']);
        let was_fenced = fenced;
        fenced = fence_after(bare, fenced);
        // Like `parse`: a step heading counts even inside a fence, a stage heading doesn't.
        let is_step = matches!(parse_heading(bare), Some(Ok((_, i, _))) if i == id);
        if is_step && !hit { hit = true; skipping = true; continue; }
        if skipping && (matches!(parse_heading(bare), Some(Ok(_))) || (!(was_fenced || fenced) && parse_stage(bare).is_some())) { skipping = false; }
        if !skipping { out.push_str(line); }
    }
    if !hit { return Err(format!("Step {id} isn't on the board")); }
    Ok(out)
}

/// Read, drop one step, write. Runs on a backend job (file IO).
pub fn delete_step(project: &str, id: u32) -> Result<(), String> {
    let p = path_for(project);
    let raw = std::fs::read_to_string(&p).map_err(|e| format!("Couldn't read the board: {e}"))?;
    let new = without_step(&raw, id)?;
    write_board(&p, &raw, &new)
}

/// The file text without every step (`only_done` false) or without the finished ones, and without the stages that are
/// left with no step (heading and stage notes). The `# Board:` title and the notes above the first stage stay.
pub fn without_steps(raw: &str, only_done: bool) -> Result<String, String> { without_steps_ids(raw, only_done).map(|x| x.0) }

/// `without_steps`, plus the ids it removed.
fn without_steps_ids(raw: &str, only_done: bool) -> Result<(String, Vec<u32>), String> {
    let b = parse(raw);
    if !b.errors.is_empty() { return Err(format!("Board file needs fixing first: {}", b.errors[0])); }
    let gone: Vec<u32> = b.steps.iter().filter(|s| !only_done || s.status == Status::Done).map(|s| s.id).collect();
    // One pass, not without_step per id: a board checked between removals fails on a kept `Needs:` naming a removed step.
    let (mut out, mut skipping, mut fenced) = (String::with_capacity(raw.len()), false, false);
    for line in raw.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\r', '\n']);
        let was_fenced = fenced;
        fenced = fence_after(bare, fenced);
        // Like `parse`: a step heading counts even inside a fence, a stage heading doesn't.
        match parse_heading(bare) {
            Some(Ok((_, id, _))) => skipping = gone.contains(&id),
            _ => if skipping && !(was_fenced || fenced) && parse_stage(bare).is_some() { skipping = false },
        }
        if skipping { continue; }
        // A kept step's `Needs:` drops the removed (finished) steps, so the board still parses.
        match needs_line(bare).filter(|n| n.iter().any(|id| gone.contains(id))) {
            Some(n) => {
                let left: Vec<String> = n.iter().filter(|id| !gone.contains(id)).map(|id| id.to_string()).collect();
                out.push_str(&format!("Needs: {}", if left.is_empty() { "none".to_string() } else { left.join(", ") }));
                out.push_str(&line[bare.len()..]);
            }
            None => out.push_str(line),
        }
    }
    Ok((without_empty_stages(&out), gone))
}

/// Drop every `# Stage` heading that has no step under it, with its stage notes (up to the next stage heading).
fn without_empty_stages(raw: &str) -> String {
    let lines: Vec<&str> = raw.split_inclusive('\n').collect();
    let mut fenced = false;
    // (line index, true = stage heading / false = step heading); stage headings only outside fences, like `parse`.
    let mut marks: Vec<(usize, bool)> = vec![];
    for (i, line) in lines.iter().enumerate() {
        let bare = line.trim_end_matches(['\r', '\n']);
        let was_fenced = fenced;
        fenced = fence_after(bare, fenced);
        if matches!(parse_heading(bare), Some(Ok(_))) { marks.push((i, false)); }
        else if !(was_fenced || fenced) && parse_stage(bare).is_some() { marks.push((i, true)); }
    }
    let mut drop = vec![false; lines.len()];
    for (k, &(i, stage)) in marks.iter().enumerate() {
        if !stage || marks.get(k + 1).is_some_and(|m| !m.1) { continue; }
        let end = marks.get(k + 1).map_or(lines.len(), |m| m.0);
        for d in &mut drop[i..end] { *d = true; }
    }
    let mut out: String = lines.iter().zip(&drop).filter(|(_, d)| !**d).map(|(l, _)| *l).collect();
    // No blank lines piled up at the end.
    let nl = if out.contains("\r\n") { "\r\n" } else { "\n" };
    let keep = out.trim_end().len();
    if keep < out.len() { out.truncate(keep); if !out.is_empty() { out.push_str(nl); } }
    out
}

/// Read, clear steps, write. Runs on a backend job (file IO). Returns the ids it removed.
pub fn clear_steps(project: &str, only_done: bool) -> Result<Vec<u32>, String> {
    let p = path_for(project);
    let raw = std::fs::read_to_string(&p).map_err(|e| format!("Couldn't read the board: {e}"))?;
    let (new, gone) = without_steps_ids(&raw, only_done)?;
    if new != raw { write_board(&p, &raw, &new)?; }
    Ok(gone)
}

/// The format, as told to Claude when it plans a board or is asked about one.
pub const FORMAT: &str = "The board is the markdown file BOARD.md in the project folder. Format:\n\
# Board: <plan name>\n<short notes about the overall goal>\n\n\
# Stage 1: <stage title>\n\
## [ ] 1. <step title>\n<a few lines a fresh session with no memory of this chat can start from: the goal, the main files, decisions it couldn't work out from the code, how to check it's done.>\nFiles: <the files and folders it edits, comma-separated>\n\n\
## [ ] 2. <another step of this stage>\n...\n\n\
# Stage 2: <next stage title>\n\
## [ ] 3. <step>\n...\n\n\
Optional: when one of the project's Claude Code agents (`.claude/agents/*.md` or `~/.claude/agents/*.md`) fits a step, put `Agent: <its name>` as the first line under that step's heading; the dashboard starts the step's chat as that agent. Use only agents that exist; leave the line out otherwise.\n\n\
Every step has a `Files:` line (any line of its text, not the last): the files and folders it will edit, separated by commas, and nothing else on that line, e.g. `Files: src/board.rs, src/backend.rs, assets/icons/, src/phone.*` (paths from the project folder; a bare name like `ui.rs` means that name in any folder; a folder covers everything in it, `*` matches any characters, case doesn't matter; `Files: none` = it edits no files). The dashboard reads it to decide what may run together: a step with this line waits only for its `Needs:` steps and for unfinished steps whose files overlap its own (a started step holds its files until it is [x]; of two that overlap, the one earlier on the board goes first). Only paths go on that line: a line with words, brackets or notes in it (`ui.rs` if needed, not `look.rs`) can't be read and counts as touching every file, and a step without a readable line waits for every step of the stages before its own. Put notes about files on another line.\n\n\
Every step also has an `Effort: low|medium|high|xhigh` line (any line of its text, not the last): the effort its chat starts with. low = docs/board/config edits, lookups; medium = clear-spec feature; high = multi-file change or debugging; xhigh = bug that survived a fix, or a design decision.\n\n\
Optional: `Check: <shell command>` in the board's notes (above the first step) is the check run for every step; the same line in a step overrides it for that step; `Check: none` skips it. `Worktree: yes` on a step runs its chat in its own git worktree. Neither line is part of the step's prompt.

Optional: `Needs: 3, 5` (any line of the step's text, not the last) lists the steps whose finished result this one uses: they must be done before it starts. It is the only way to say that: sharing files is not a need (the `Files:` lines handle that), so a step with a readable `Files:` line and no `Needs:` line can start at once. Without it, a step with no readable `Files:` line waits for every step of the stages before its own; when it really needs only some of them, write the line (`Needs: none` = it can start at once). Ids must exist and not wait on each other.\n\n\
Every step ends with `Area: <name>` as its last line (after any `Model:` line): the area of the project its chat is filed under. Use one of the project's existing areas; a new name creates one.\n\n\
Keep it short: about 3-8 lines per step and a few lines of notes. A step is a pointer, not a spec; implementation detail the next session can find in the code or plan itself stays out. \
Status goes in the brackets: [ ] to do, [~] in progress, [x] done. Step numbers are fixed ids, unique in the whole file and counting on across stages: never renumber; a new step gets the next unused number. \
Each step must fit in one session.

Stages are how the board saves time: every step of a stage starts at the same moment, each in its own chat, and the next stage starts by itself when all of them are done. A board of one-step stages runs one chat at a time and wastes that. So plan for width, not a list in order:
1. Cut the work into steps that each own their files (by module, screen, system or asset). If two steps would edit the same file, merge them or move the shared part into its own earlier step.
2. Put every step in the EARLIEST stage it can run in. It goes in a later stage only when it needs the finished result of an earlier step, or edits a file a step of that stage also edits. Being later in the plan, or a different topic, is not a reason.
3. Give each step its exact `Files:` line, and `Needs:` only for the steps whose result it really uses, not the whole stage before it. Use as few stages as you can. A stage with one step is right only when that step really waits on the stage before it or the rest waits on it; say in its text what it waits on.
On a board where work has started, a new step may join only a stage whose steps are all still [ ]; otherwise it goes in a new stage after it (the board never starts a step added to a stage that already began). A stage heading is a line starting `# Stage` (one #, never `## [`). A board without stage headings runs its steps strictly in order, one at a time.";

/// Appended to every dashboard chat's system prompt (`--append-system-prompt`), so "do step 3" works in any chat.
pub fn system_note() -> String {
    format!("This dashboard keeps a task board per project for work that spans several sessions. {FORMAT}\n\
When the user says something like \"do step 3\" or \"work on board step 3\", read that step in BOARD.md and do it as if its text were their prompt: \
change its heading to [~] when you start and to [x] only when it's finished and verified. \
When asked to plan work that will take several sessions, write the steps to the board instead of giving prompts to paste. {UNFINISHED}")
}

/// What a chat does with a step it can't finish (step prompts and `system_note`). A step left [~] reads as "to check" and stalls auto-advance;
/// [x] written together with the new stage is what starts the next stage early. Keep the wording in line with the Manager's hooks/board-guard.js.
pub const UNFINISHED: &str = "If you can't finish a step and need nothing from the user: commit what works; then, in ONE write to BOARD.md (re-read it right before), add what is left as a new step (next unused number; a duplicate number blocks the whole board) under a new `# Stage <n>: <title>` heading placed right after this step's stage, written so a fresh chat can start from it, with a `Files:` line listing the files it will still edit and a `Needs: <this step's number>` line (so it doesn't hold up the steps after it), AND change this step's heading to [x] with a short \"Done:\" / \"Left:\" note. Never mark [x] before the new stage is in the file. Leave it [~] only when you are blocked on a decision only the user can make: then end your message with that one question. Otherwise never end a message with a question mark.";

/// `system_note()` saved under the app's data folder, for `--append-system-prompt-file`. None if it can't be written.
pub fn note_file() -> Option<PathBuf> {
    let p = crate::util::data_dir().join("board-note.md");
    let note = system_note();
    if std::fs::read_to_string(&p).ok().as_deref() != Some(note.as_str()) { std::fs::write(&p, &note).ok()?; }
    Some(p)
}

/// Boards of the given projects, re-parsed only when a file's size or mtime changed. Called from the backend's state thread.
#[derive(Default)]
pub struct Cache(std::collections::HashMap<String, (Option<(std::time::SystemTime, u64)>, std::sync::Arc<Board>)>);

impl Cache {
    pub fn load(&mut self, projects: &[String]) -> std::collections::HashMap<String, std::sync::Arc<Board>> {
        self.0.retain(|k, _| projects.contains(k));
        let mut out = std::collections::HashMap::new();
        for proj in projects {
            let p = path_for(proj);
            let Ok(m) = std::fs::metadata(&p) else { self.0.remove(proj); continue };
            let stamp = m.modified().ok().map(|t| (t, m.len()));
            let fresh = matches!(self.0.get(proj), Some((s, _)) if stamp.is_some() && *s == stamp);
            if !fresh {
                // Read errors (mid-write, locked) keep the last good copy until the next tick.
                let Ok(raw) = std::fs::read_to_string(&p) else { if let Some((_, b)) = self.0.get(proj) { out.insert(proj.clone(), b.clone()); } continue };
                self.0.insert(proj.clone(), (stamp, std::sync::Arc::new(parse(&raw))));
            }
            out.insert(proj.clone(), self.0[proj].1.clone());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# Board: Space game\nA small shooter.\n\n## [x] 1. Set up the project\nMake a window.\n\n## [~] 2) Player ship\nMove with WASD.\nShoot.\n## [ ] 3: Enemies\n";

    #[test]
    fn parses_steps() {
        let b = parse(SAMPLE);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!(b.intro, "Board: Space game\nA small shooter.");
        assert_eq!(b.steps.len(), 3);
        assert_eq!((b.steps[0].id, b.steps[0].status, b.steps[0].title.as_str()), (1, Status::Done, "Set up the project"));
        assert_eq!(b.steps[1].body, "Move with WASD.\nShoot.");
        assert_eq!((b.steps[2].id, b.steps[2].status, b.steps[2].title.as_str(), b.steps[2].body.as_str()), (3, Status::Todo, "Enemies", ""));
        assert_eq!(b.done(), 1);
    }

    #[test]
    fn area_line_is_the_last_line_and_left_out_of_the_prompt() {
        let raw = "## [ ] 1. A\nAgent: x\nFind it.\nModel: Opus\nArea: Dev board\n\n## [ ] 2. B\nDo it.\n**Area:** `Phone`\r\n## [ ] 3. C\nArea: first\nthen text\n## [ ] 4. D\nno line\n## [x] 5. E\nold\n";
        let b = parse(raw);
        let a = |i: usize| (b.steps[i].area.as_deref(), b.steps[i].body.as_str());
        assert_eq!(a(0), (Some("Dev board"), "Find it.\nModel: Opus"));
        assert_eq!(a(1), (Some("Phone"), "Do it."));
        assert_eq!(a(2), (None, "Area: first\nthen text"));
        assert_eq!(a(3), (None, "no line"));
        assert_eq!(b.no_area, vec![3, 4], "open steps without a line are flagged, done ones are not");
    }

    #[test]
    fn agent_line_is_read_and_left_out_of_the_prompt() {
        let raw = "## [ ] 1. A\r\n\r\nAgent: investigator\r\nFind the bug.\r\n## [ ] 2. B\n**Agent:** `code-reviewer`\n## [ ] 3. C\nDo it.\nAgent: late\n## [ ] 4. D\nAgent: two words\n";
        let b = parse(raw);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!((b.steps[0].agent.as_deref(), b.steps[0].body.as_str()), (Some("investigator"), "Find the bug."));
        assert_eq!((b.steps[1].agent.as_deref(), b.steps[1].body.as_str()), (Some("code-reviewer"), ""));
        assert_eq!((b.steps[2].agent.as_deref(), b.steps[2].body.as_str()), (None, "Do it.\nAgent: late"));
        assert_eq!(b.steps[3].agent, None);
        assert_eq!(parse(SAMPLE).steps.iter().filter(|s| s.agent.is_some()).count(), 0);
        assert_eq!(with_status(raw, 1, Status::Done).unwrap(), raw.replacen("## [ ] 1.", "## [x] 1.", 1));
    }

    #[test]
    fn crlf_and_status_edit() {
        let raw = SAMPLE.replace('\n', "\r\n");
        let b = parse(&raw);
        assert_eq!(b.steps[1].body, "Move with WASD.\r\nShoot.".replace('\r', ""));
        let out = with_status(&raw, 3, Status::Done).unwrap();
        assert_eq!(out, raw.replace("## [ ] 3: Enemies", "## [x] 3: Enemies"));
        assert!(out.contains("\r\n## [x] 3"));
        assert!(with_status(&raw, 9, Status::Done).is_err());
    }

    #[test]
    fn delete_step_drops_heading_and_body_only() {
        let raw = "# Board: x\n\n# Stage 1: A\n## [ ] 1. one\nbody 1\n```\n# Stage 7: fake\n```\n\n## [ ] 2. two\nbody 2\n\n# Stage 2: B\n## [ ] 3. three\nbody 3\n";
        let out = without_step(raw, 1).unwrap();
        assert_eq!(out, "# Board: x\n\n# Stage 1: A\n## [ ] 2. two\nbody 2\n\n# Stage 2: B\n## [ ] 3. three\nbody 3\n");
        let out = without_step(raw, 2).unwrap();
        assert!(out.contains("# Stage 2: B\n## [ ] 3. three") && !out.contains("body 2") && out.contains("body 1"));
        assert_eq!(parse(&without_step(raw, 3).unwrap()).steps.len(), 2);
        assert!(without_step(raw, 9).is_err());
        assert!(!without_step(raw, 1).unwrap().contains("fake"));
    }

    #[test]
    fn without_steps_clears_all_or_done() {
        let raw = "# Board: x\n\n# Stage 1: A\n## [x] 1. one\nbody 1\n\n## [ ] 2. two\nbody 2\n\n# Stage 2: B\n## [x] 3. three\nbody 3\n";
        let d = parse(&without_steps(raw, true).unwrap());
        assert_eq!(d.steps.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2]);
        assert!(parse(&without_steps(raw, false).unwrap()).steps.is_empty());
        // Chains of Needs: on finished steps, and a kept step needing a finished one.
        let raw = "# Stage 1: A\n## [x] 1. one\n\n# Stage 2: B\n## [x] 2. two\nNeeds: 1\n\n# Stage 3: C\n## [ ] 3. three\nNeeds: 2\r\n## [ ] 4. four\nNeeds: 1, 3\n";
        let d = parse(&without_steps(raw, true).unwrap());
        assert!(d.errors.is_empty(), "{:?}", d.errors);
        assert_eq!(d.steps.iter().map(|s| (s.id, s.needs.clone())).collect::<Vec<_>>(), vec![(3, Some(vec![])), (4, Some(vec![3]))]);
        let d = parse(&without_steps(raw, false).unwrap());
        assert!(d.errors.is_empty() && d.steps.is_empty());
        // Stages left with no step go, with their notes; the title and board notes stay.
        let raw = "# Board: x\nnotes\n\n# Stage 1: A\nstage A notes\n## [x] 1. one\n\n# Stage 2: B\nstage B notes\n```\n# Stage 9: fenced\n```\n## [ ] 2. two\n\n# Stage 3: C\n## [x] 3. three\n";
        assert_eq!(without_steps(raw, true).unwrap(), "# Board: x\nnotes\n\n# Stage 2: B\nstage B notes\n```\n# Stage 9: fenced\n```\n## [ ] 2. two\n");
        assert_eq!(without_steps(raw, false).unwrap(), "# Board: x\nnotes\n");
        assert_eq!(without_steps("# Board: x\r\n\r\n# Stage 1: A\r\n# Stage 2: B\r\nnote\r\n", false).unwrap(), "# Board: x\r\n");
    }

    #[test]
    fn malformed_is_never_written() {
        for bad in ["## [?] 1. x\n", "## [ ] no number\n", "## [x 1. x\n", "## [ ] 1. a\n## [ ] 1. b\n", "## [", "## [é] 1. x"] {
            let b = parse(bad); // must not panic
            assert!(!b.errors.is_empty(), "{bad:?}");
            assert!(with_status(bad, 1, Status::Done).is_err(), "{bad:?}");
        }
        let empty = parse("");
        assert!(empty.steps.is_empty() && empty.errors.is_empty());
        // Other "## " headings are body text, not errors.
        assert_eq!(parse("## [ ] 1. a\n## Notes\nhi").steps[0].body, "## Notes\nhi");
    }

    #[test]
    fn task_states() {
        use {ChatState as C, TaskState as T};
        let (todo, working, done) = (Status::Todo, Status::Working, Status::Done);
        for (status, locked, chat, want) in [
            (done, false, None, T::Done), (done, true, Some(C::Failed), T::Done), (done, false, Some(C::Busy), T::Done),
            (todo, false, None, T::Ready), (todo, true, None, T::Waiting),
            // The moment between the chat starting and the heading being marked [~].
            (todo, false, Some(C::Busy), T::Running), (todo, true, Some(C::NeedsYou), T::NeedsYou),
            // Set back to "to do" after its chat stopped.
            (todo, false, Some(C::Failed), T::Ready), (todo, false, Some(C::Finished), T::Ready), (todo, true, Some(C::LimitHit), T::Waiting),
            (working, false, Some(C::Busy), T::Running), (working, false, Some(C::NeedsYou), T::NeedsYou),
            (working, false, Some(C::LimitHit), T::Paused), (working, false, Some(C::Failed), T::Failed), (working, false, Some(C::Finished), T::Check),
            // Started by hand: never "check it". A locked stage doesn't change what a started step is doing.
            (working, false, None, T::Running), (working, true, None, T::Running), (working, true, Some(C::Finished), T::Check),
        ] { assert_eq!(task_state(status, locked, chat), want, "{status:?} locked={locked} {chat:?}"); }
        // Step 3 is [~] with a finished chat, 4 is ready in the same stage, 5 waits behind them.
        let t = parse(STAGED).tasks(|id| (id == 3).then(|| ("s3".to_string(), C::Finished)));
        assert_eq!([1, 2, 3, 4, 5].map(|i| t[&i].state), [T::Done, T::Done, T::Check, T::Ready, T::Waiting]);
        assert_eq!((t[&3].session.as_deref(), t[&4].session.as_deref()), (Some("s3"), None));
    }

    #[test]
    fn auto_decisions() { assert!(selftest()); }

    #[test]
    fn format_example_parses_as_stages() {
        // The example Claude is shown must itself be a valid staged board.
        let b = parse(&FORMAT[FORMAT.find("# Board:").unwrap()..]);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert!(b.staged);
        assert_eq!(b.stages.iter().map(|s| s.steps.clone()).collect::<Vec<_>>(), vec![vec![1, 2], vec![3]]);
    }

    #[test]
    fn needs_line_parses_and_leaves_the_prompt() {
        let b = parse("## [ ] 1. A\nDo it.\nNeeds: 3, #5 and 7\nArea: X\n## [ ] 2. B\n**Needs:** none\n## [ ] 3. C\nNeeds: the parser\n## [ ] 4. D\nNeeds: 2\nmore\n");
        assert_eq!(b.steps[0].needs, Some(vec![3, 5, 7]));
        assert_eq!((b.steps[0].body.as_str(), b.steps[0].area.as_deref()), ("Do it.", Some("X")));
        assert_eq!(b.steps[1].needs, Some(vec![]));
        assert_eq!((b.steps[2].needs.clone(), b.steps[2].body.as_str()), (None, "Needs: the parser"));
        assert_eq!((b.steps[3].needs.clone(), b.steps[3].body.as_str()), (Some(vec![2]), "more"));
    }

    #[test]
    fn check_and_worktree_lines() {
        let b = parse("# Board: X
Check: `cargo check && cargo test`

## [ ] 1. A
Do it.
Area: X
## [ ] 2. B
**Check:** cargo build
Worktree: yes
more
## [ ] 3. C
Check: none
Worktree: no
## [ ] 4. D
Check:
");
        assert_eq!(b.check.as_deref(), Some("cargo check && cargo test"));
        assert_eq!((b.check_for(1), b.check_for(2), b.check_for(3)), (Some("cargo check && cargo test"), Some("cargo build"), None));
        assert_eq!((b.steps[0].check.clone(), b.steps[0].worktree, b.steps[0].body.as_str()), (None, false, "Do it."));
        assert_eq!((b.steps[1].worktree, b.steps[1].body.as_str()), (true, "more"));
        assert_eq!((b.steps[2].worktree, b.steps[2].body.as_str()), (false, ""));
        assert_eq!((b.steps[3].check.clone(), b.steps[3].body.as_str()), (None, "Check:"));
        assert_eq!(parse("## [ ] 1. A
Check: x
").check, None);
    }

    #[test]
    fn effort_line_parses_and_leaves_the_prompt() {
        let b = parse("## [ ] 1. A\nDo it.\nEffort: high\nArea: X\n## [ ] 2. B\n**Effort:** XHigh\n## [ ] 3. C\nEffort: huge\nmore\n## [ ] 4. D\nno line\n## [ ] 5. E\nEffort: as little as possible\n");
        assert_eq!((b.steps[0].effort.as_deref(), b.steps[0].body.as_str()), (Some("high"), "Do it."));
        assert_eq!((b.steps[1].effort.as_deref(), b.steps[1].body.as_str()), (Some("xhigh"), ""));
        assert_eq!((b.steps[2].effort.clone(), b.steps[2].body.as_str()), (None, "more"));
        assert_eq!(b.steps[3].effort, None);
        assert_eq!((b.steps[4].effort.clone(), b.steps[4].body.as_str()), (None, "Effort: as little as possible"));
    }

    const NEEDY: &str = "# Stage 1: A\n## [ ] 1. a\n## [ ] 2. b\n# Stage 2: B\n## [ ] 3. c\nNeeds: 1\n## [ ] 4. d\n# Stage 3: C\n## [ ] 5. e\nNeeds: none\n";

    #[test]
    fn needs_default_rule_and_explicit_needs() {
        let b = parse(NEEDY);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        // No line = every step of the stages before; the old stage rule.
        assert_eq!((b.needs(1), b.needs(4), b.needs(3), b.needs(5)), (vec![], vec![1, 2], vec![1], vec![]));
        assert_eq!([1, 2, 3, 4, 5].map(|i| b.locked(i)), [false, false, true, true, false]);
        let b = parse(&with_status(NEEDY, 1, Status::Done).unwrap());
        assert_eq!((b.open_needs(3), b.open_needs(4), b.locked(3), b.locked(4)), (vec![], vec![2], false, true));
        let t = b.tasks(|_| None);
        assert_eq!([3, 4, 5].map(|i| t[&i].state), [TaskState::Ready, TaskState::Waiting, TaskState::Ready]);
        // A board without any Needs line behaves as the stage rule did.
        let b = parse(STAGED);
        for i in 0..b.stages.len() { for id in &b.stages[i].steps { assert_eq!(b.locked(*id), b.stage_locked(i), "step {id}"); } }
    }

    #[test]
    fn needs_errors_are_reported() {
        for (bad, what) in [("## [ ] 1. a\nNeeds: 9\n", "isn't on the board"), ("## [ ] 1. a\nNeeds: 1\n", "itself"),
            ("## [ ] 1. a\nNeeds: 2\n## [ ] 2. b\nNeeds: 1\n", "wait on each other"),
            ("# Stage 1: A\n## [ ] 1. a\nNeeds: 2\n# Stage 2: B\n## [ ] 2. b\n", "wait on each other")] {
            let b = parse(bad);
            assert!(b.errors.iter().any(|e| e.contains(what)), "{bad:?} {:?}", b.errors);
            assert!(with_status(bad, 1, Status::Working).is_err());
            assert!(b.tasks(|_| None).values().all(|t| t.state == TaskState::Waiting), "never ready: {bad:?}");
        }
    }

    #[test]
    fn serial_open_flags_boards_that_run_one_at_a_time() {
        assert_eq!(parse("## [x] 1. a
## [ ] 2. b
## [ ] 3. c
## [ ] 4. d
").serial_open(), Some(3));
        assert_eq!(parse("# Stage 1: A
## [ ] 1. a
# Stage 2: B
## [ ] 2. b
## [ ] 3. c
# Stage 3: C
## [ ] 4. d
").serial_open(), None);
        assert_eq!(parse("## [x] 1. a
## [ ] 2. b
## [ ] 3. c
").serial_open(), None);
    }

    #[test]
    fn no_stage_headings_is_one_stage_per_step() {
        let b = parse(SAMPLE);
        assert!(!b.staged);
        assert_eq!(b.stages.iter().map(|s| s.steps.clone()).collect::<Vec<_>>(), vec![vec![1], vec![2], vec![3]]);
        assert!(b.stages.iter().all(|s| s.title.is_empty()));
        assert!(b.stage_done(0) && !b.stage_done(1));
        assert!(!b.stage_locked(0) && !b.stage_locked(1) && b.stage_locked(2));
        assert_eq!(b.current_stage(), Some(1));
        assert_eq!(b.stage_of(3), Some(2));
    }

    const STAGED: &str = "# Board: Port\nNotes.\n\n## [x] 1. Crate\nSet up.\n\n# Stage 2: Ports\nThese don't share files.\n\n## [x] 2. Sync\nA\n## [~] 3. Score\nB\n## [ ] 4. Export\n\n# stage 3 - Switch over\n## [ ] 5. Remove fallbacks\n# Stage: Empty\n";

    #[test]
    fn parses_stages() {
        let b = parse(STAGED);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert!(b.staged);
        assert_eq!(b.intro, "Board: Port\nNotes.");
        // The step before the first heading is its own stage; a heading with no steps is dropped.
        assert_eq!(b.stages.iter().map(|s| (s.title.as_str(), s.steps.clone())).collect::<Vec<_>>(), vec![("", vec![1]), ("Ports", vec![2, 3, 4]), ("Switch over", vec![5])]);
        assert_eq!(b.stages[1].note, "These don't share files.");
        // The heading ends the step above it instead of joining its prompt.
        assert_eq!(b.step(1).unwrap().body, "Set up.");
        assert_eq!(b.step(4).unwrap().body, "");
        assert_eq!(b.steps.len(), 5);
        assert!(b.stage_done(0) && !b.stage_done(1) && !b.stage_done(2) && !b.stage_done(9));
        assert!(!b.stage_locked(1) && b.stage_locked(2));
        assert_eq!(b.current_stage(), Some(1));
        assert_eq!(b.stage_of(3), Some(1));
        assert_eq!(b.stage_of(9), None);
    }

    #[test]
    fn stage_headings_and_status_edits() {
        // Marking the last open steps of a stage unlocks the next; only those characters change.
        let out = with_status(&with_status(STAGED, 3, Status::Done).unwrap(), 4, Status::Done).unwrap();
        assert_eq!(out, STAGED.replace("## [~] 3.", "## [x] 3.").replace("## [ ] 4.", "## [x] 4."));
        let b = parse(&out);
        assert!(b.stage_done(1) && !b.stage_locked(2));
        assert_eq!(b.current_stage(), Some(2));
        assert_eq!(parse(&with_status(&out, 5, Status::Done).unwrap()).current_stage(), None);
        // Only real stage headings count.
        for not in ["# Stages of the plan", "# Stage fright", "## Stage 2: x", "#Stage 2", "# Sta", "# Stagé"] { assert_eq!(parse_stage(not), None, "{not}"); }
        assert_eq!(parse_stage("# Stage 2: Ports").as_deref(), Some("Ports"));
        assert_eq!(parse_stage("# Stage: Ports").as_deref(), Some("Ports"));
        assert_eq!(parse_stage("# STAGE 12").as_deref(), Some(""));
        assert_eq!(parse("# Board: x\n# Stage 1: A\n## [ ] 1. a\n# Stages of grief\n").steps[0].body, "# Stages of grief");
        assert!(parse("").stages.is_empty() && parse("").current_stage().is_none());
    }

    #[test]
    fn bad_stage_headings_are_errors() {
        for bad in ["# Stage One", "# stage TWENTY: x", "# Stage - X", "# Stage (x)", "# Stage. x"] {
            assert!(!parse(&format!("# Stage 1: A\n## [ ] 1. a\n{bad}\n## [ ] 2. b\n")).errors.is_empty(), "{bad}");
        }
        for ok in ["# Stage fright", "# Stages of the plan", "# Stage 2: x", "# Stage: x", "# Stage", "# Stage twentyone"] {
            assert!(parse(&format!("## [ ] 1. a\n{ok}\n")).errors.is_empty(), "{ok}");
        }
    }

    #[test]
    fn stage_headings_in_fences_are_text() {
        let b = parse("# Stage 1: A\n## [ ] 1. a\n```\n# Stage 2: B\n# Stage One\n```\n## [ ] 2. b\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!(b.stages.len(), 1);
        assert_eq!(b.stages[0].steps, vec![1, 2]);
        assert_eq!(b.step(1).unwrap().body, "```\n# Stage 2: B\n# Stage One\n```");
    }

    #[test]
    fn inline_triple_backticks_dont_hide_later_stages() {
        let b = parse("# Stage 1: A\n## [ ] 1. a\nRun ```cargo test``` first.\nArea: X\n\n# Stage 2: B\n## [ ] 2. b\nArea: X\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!(b.stages.len(), 2);
        assert!(b.stage_locked(1));
        // A fence with an info string still opens a block; a closer may carry trailing spaces.
        let b = parse("# Stage 1: A\n## [ ] 1. a\n```rust\n# Stage 9: no\n```  \nArea: X\n# Stage 2: B\n## [ ] 2. b\nArea: X\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!(b.stages.len(), 2);
        // An unclosed block hiding a stage heading is an error (automation stops) instead of merging the stages.
        let b = parse("# Stage 1: A\n## [ ] 1. a\n```\nArea: X\n# Stage 2: B\n## [ ] 2. b\nArea: X\n");
        assert!(!b.errors.is_empty());
        assert!(with_status("# Stage 1: A\n## [ ] 1. a\n```\n# Stage 2: B\n## [ ] 2. b\n", 1, Status::Working).is_err());
    }

    #[test]
    fn files_line_is_strict() {
        let f = |l: &str| files_line(l);
        let v = |x: &[&str]| Some(Some(x.iter().map(|s| s.to_string()).collect::<Vec<_>>()));
        assert_eq!(f("Files: src/a.rs, `src/B.rs`, assets/, ./src\\Phone.*."), v(&["src/a.rs", "src/b.rs", "assets", "src/phone.*"]));
        assert_eq!(f("**Files:** none"), Some(Some(vec![])));
        assert_eq!(f("Files: src/a.rs,src/a.rs"), v(&["src/a.rs"]));
        // Prose the boards already have: unknown, never a guess at some of its words.
        for bad in ["Files: `src/board.rs` (parse, `needs`), `src/backend.rs` (plan prompts).", "Files: Not `ui.rs`", "Files: `look.rs` if needed", "Files: a.rs and b.rs", "Files:", "Files: a.rs,, b.rs", "Files: C:/x.rs", "Files: .", "Files: TBD", "Files: all", "Files: docs, src/a.rs"] {
            assert_eq!(f(bad), Some(None), "{bad}");
        }
        assert_eq!(f("The files: a.rs"), None);
        // The line stays in the prompt; the first Files line decides.
        let b = parse("## [ ] 1. a\nDo it.\nFiles: src/a.rs\nFiles: src/b.rs\n## [ ] 2. b\nFiles: `x.rs` if needed\n## [ ] 3. c\n");
        assert_eq!((b.steps[0].files.clone(), b.steps[0].body.as_str()), (Some(vec!["src/a.rs".to_string()]), "Do it.\nFiles: src/a.rs\nFiles: src/b.rs"));
        assert_eq!((b.steps[1].files.clone(), b.steps[2].files.clone()), (None, None));
    }

    #[test]
    fn file_overlap() {
        for (a, b, want) in [("src/ui.rs", "src/ui.rs", true), ("src", "src/ui.rs", true), ("src/ui", "src/ui.rs", false), ("src/ui.rs", "src/ui.rs.bak", false),
            ("src/phone.*", "src/phone.rs", true), ("src/phone.*", "src/phone.html", true), ("src/phone.*", "src/home.rs", false), ("src/phone.*", "src", true),
            ("*.rs", "src", true), ("assets/*", "src", false), ("src/*/tests", "src/a/tests/x.rs", true), ("src/*", "src/a/b.rs", true),
            ("src/h*", "src/p*", false), ("src/*", "src/a*", true), ("*.rs", "src/a.md", false), ("*.rs", "src/a.rs", true),
            ("ui.rs", "src/ui.rs", true), ("ui.rs", "src/look.rs", false), ("phone.*", "src/phone.rs", true), ("phone.*", "src/home.rs", false), ("ui.rs", "src", true), ("ui.rs", "look.rs", false)] {
            assert_eq!(paths_overlap(a, b), want, "{a} {b}");
            assert_eq!(paths_overlap(b, a), want, "{b} {a}");
        }
        let s = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(overlap(Some(&s(&["src/ui.rs", "src"])), Some(&s(&["src/look.rs"]))).as_deref(), Some("src/look.rs"), "the file, not its folder");
        assert_eq!(overlap(Some(&s(&["a.rs"])), Some(&s(&["b.rs"]))), None);
        // Unknown overlaps everything, except a step that edits nothing.
        assert!(overlap(Some(&s(&["a.rs"])), None).is_some() && overlap(None, Some(&s(&["a.rs"]))).is_some());
        assert!(overlap(Some(&[]), None).is_none() && overlap(None, Some(&[])).is_none());
        // Case and folders through the parser.
        let b = parse("## [~] 1. a\nFiles: SRC/UI.rs\n## [ ] 2. b\nFiles: src/\n## [ ] 3. c\nFiles: none\n");
        let t = b.tasks(|_| None);
        assert_eq!([2, 3].map(|i| t[&i].state), [TaskState::Waiting, TaskState::Ready]);
        assert_eq!(b.waits_on(2, |y| y == 1), "1: src/ui.rs");
    }

    #[test]
    fn unknown_list_and_no_list_keep_the_stage_rule() {
        // Prose Files lines and no line at all: exactly the stage rule, and steps of one stage still run side by side.
        let raw = "# Stage 1: A\n## [~] 1. a\nFiles: `src/ui.rs` (the panel)\n## [ ] 2. b\nFiles: Not `ui.rs`\n## [ ] 3. c\n# Stage 2: B\n## [ ] 4. d\nFiles: `look.rs` if needed\n";
        let b = parse(raw);
        assert!(b.steps.iter().all(|s| s.files.is_none()));
        let t = b.tasks(|id| (id == 1).then(|| ("s1".to_string(), ChatState::Busy)));
        assert_eq!([1, 2, 3, 4].map(|i| t[&i].state), [TaskState::Running, TaskState::Ready, TaskState::Ready, TaskState::Waiting]);
        for i in 0..b.stages.len() { for id in &b.stages[i].steps { assert_eq!(b.locked(*id), b.stage_locked(i), "step {id}"); } }
        assert_eq!(b.needs(4), vec![1, 2, 3]);
        // An unknown list overlaps every file: a listed step waits for a started one, and an unknown one waits for a started listed step.
        let b = parse("# Stage 1: A\n## [~] 1. a\nFiles: `ui.rs` if needed\n## [ ] 2. b\nFiles: assets/\n## [ ] 3. c\nFiles: none\n# Stage 2: B\n## [ ] 4. d\nFiles: src/x.rs\n");
        let t = b.tasks(|_| None);
        assert_eq!([2, 3, 4].map(|i| t[&i].state), [TaskState::Waiting, TaskState::Ready, TaskState::Waiting]);
        assert_eq!(b.waits_on(2, |y| y == 1), "1: files not listed");
        let b = parse("# Stage 1: A\n## [~] 1. a\nFiles: src/x.rs\n## [ ] 2. b\n");
        assert_eq!(b.tasks(|_| None)[&2].state, TaskState::Waiting);
        assert_eq!(b.waits_on(2, |y| y == 1), "1: src/x.rs");
    }

    #[test]
    fn held_files_and_overlapping_ready_pair() {
        use {ChatState as C, TaskState as T};
        // 1 and 2 share a file and are both free: only the earlier is ready. 3 needs 1's result.
        let raw = "# Stage 1: A\n## [ ] 1. a\nFiles: src/ui.rs\n## [ ] 2. b\nFiles: src/ui.rs, src/x.rs\n# Stage 2: B\n## [ ] 3. c\nNeeds: 1\nFiles: docs/\n## [ ] 4. d\nFiles: src/x.rs\n";
        let b = parse(raw);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        let t = b.tasks(|_| None);
        assert_eq!([1, 2, 3, 4].map(|i| t[&i].state), [T::Ready, T::Waiting, T::Waiting, T::Waiting], "4 shares src/x.rs with 2, which comes first");
        assert_eq!((b.open_needs(2), b.open_needs(3), b.open_needs(4)), (vec![1], vec![1], vec![2]));
        // A chat on a to-do step holds its files before the heading turns [~]; so do [~] steps whatever their chat is doing.
        let t = b.tasks(|id| (id == 2).then(|| ("s2".to_string(), C::NeedsYou)));
        assert_eq!((t[&2].state, t[&1].state), (T::NeedsYou, T::Waiting));
        for chat in [None, Some(C::Busy), Some(C::NeedsYou), Some(C::Failed), Some(C::LimitHit), Some(C::Finished)] {
            let b = parse(&with_status(raw, 1, Status::Working).unwrap());
            let t = b.tasks(|id| (id == 1).then_some(chat).flatten().map(|c| ("s1".to_string(), c)));
            assert_eq!(t[&2].state, T::Waiting, "{chat:?}");
        }
        // A to-do step whose chat stopped holds nothing by being started; done holds nothing at all.
        let b = parse(&with_status(raw, 1, Status::Done).unwrap());
        assert_eq!(b.tasks(|_| None)[&2].state, T::Ready);
        // The batch start check: two overlapping steps never start in one go.
        let b = parse("## [ ] 1. a\nNeeds: none\nFiles: src/a.rs\n## [ ] 2. b\nNeeds: none\nFiles: SRC/A.RS\n");
        assert_eq!(b.holders_with(2, &|y| y == 1, &|_| false), vec![(1, "src/a.rs".to_string())]);
        assert!(b.holders_with(1, &|_| false, &|_| false).is_empty());
    }
}
