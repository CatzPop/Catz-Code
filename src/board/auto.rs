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
    let gating = mem.gates.values().any(|g| matches!(g.phase, CheckPhase::Running | CheckPhase::Reviewing | CheckPhase::Waiting));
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

/// What names a stage in the notes kept about it: its step ids. A stage that gets another step is another stage.
pub fn stage_key(b: &Board, i: usize) -> String { b.stages.get(i).map(|s| s.steps.iter().map(|id| id.to_string()).collect::<Vec<_>>().join("-")).unwrap_or_default() }

impl AutoMem {
    /// Stages (indexes) that became finished since the last look: every step [x] and no check, review or fix still under way on any of them.
    /// The first look of a run only records where the board is, so a restart reports nothing for stages that were finished long ago.
    /// A stage of one step is left out: its step's own note says it all (and a board of one-step stages would get a note per step).
    pub fn newly_done(&mut self, b: &Board) -> Vec<usize> {
        if !b.errors.is_empty() { return vec![]; }
        let settled = |i: usize| b.stages[i].steps.iter().all(|id| !self.gates.get(id).is_some_and(|g| !matches!(g.phase, CheckPhase::Passed | CheckPhase::Paused(_))));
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
    /// The check passed (or there is none) and the reviewer is reading how the chat ended.
    Reviewing,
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
    pub fn gate_decide(&mut self, id: u32, end: crate::gate::End, result: Option<crate::gate::CheckResult>, ctx: &GateCtx, now: f64) -> crate::gate::Action { self.gate_decide_v(id, end, result, None, None, ctx, now) }
    /// The reviewer is being asked about step `id` (its check just passed). Only a gate that is still running moves on to it.
    pub fn gate_reviewing(&mut self, id: u32, now: f64) -> bool {
        match self.gates.get_mut(&id).filter(|g| g.phase == CheckPhase::Running) { Some(g) => { g.phase = CheckPhase::Reviewing; g.at = now; true } None => false }
    }
    /// The turn that just ended in step `id`'s chat was a follow-up in a step that was already done: not the reviewer's to judge.
    pub fn follow_up(&self, id: u32) -> bool { self.follow.contains(&id) }
    /// `gate_decide` with the reviewer's word on a passed check (`verdict`) or the triage of a failed one (`triage`); None = not asked.
    #[allow(clippy::too_many_arguments)]
    pub fn gate_decide_v(&mut self, id: u32, end: crate::gate::End, result: Option<crate::gate::CheckResult>, verdict: Option<&crate::gate::Verdict>, triage: Option<&crate::gate::Triage>, ctx: &GateCtx, now: f64) -> crate::gate::Action {
        use crate::gate::Action;
        let siblings_busy = self.siblings_busy;
        let g = self.gate_entry(id, ctx, now);
        let act = crate::gate::decide(&crate::gate::Input { end, result: result.as_ref(), attempt: &g.attempt, files: ctx.files, siblings_busy, command: ctx.command, verdict, triage });
        if result.is_some() { g.result = result; }
        g.attempt.apply(&act);
        g.command = ctx.command.to_string();
        g.at = now;
        g.phase = match &act {
            Action::Done => CheckPhase::Passed,
            Action::Fix { .. } => CheckPhase::Fixing,
            Action::WaitForSiblings => CheckPhase::Waiting,
            Action::Recheck => CheckPhase::Running,
            Action::Retry { .. } => { g.retries += 1; CheckPhase::Retrying }
            Action::Pause { reason } => CheckPhase::Paused(reason.clone()),
        };
        act
    }
    /// Take the gate of step `id` away: a fresh start of the step begins at its own effort with all its fix rounds.
    pub fn gate_reset(&mut self, id: u32) { self.gates.remove(&id); self.fin.remove(&id); self.follow.remove(&id); }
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
pub fn gate_look(mem: &mut AutoMem, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, auto: bool, now: f64) -> Vec<GateAct> { gate_look_j(mem, b, chats, auto, false, now) }
/// `gate_look` with the reviewer on (`judge`): every finished step goes through the gate, one without a check with an empty command
/// (it "passes" at once and the reviewer decides).
pub fn gate_look_j(mem: &mut AutoMem, b: &Board, chats: &std::collections::HashMap<u32, ChatState>, auto: bool, judge: bool, now: f64) -> Vec<GateAct> {
    use ChatState as C;
    let mut acts = vec![];
    if !b.errors.is_empty() { return acts; }
    mem.gates.retain(|id, _| b.step(*id).is_some());
    for s in &b.steps {
        match chats.get(&s.id) {
            Some(C::Busy | C::NeedsYou) => {
                if mem.worked.insert(s.id) { if s.status == Status::Done { mem.follow.insert(s.id); } else { mem.follow.remove(&s.id); } }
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
                if s.status == Status::Todo || mem.gates.get(&s.id).is_some_and(|g| matches!(g.phase, CheckPhase::Running | CheckPhase::Reviewing) || (g.phase == CheckPhase::Passed && s.status == Status::Done)) { continue; }
                match c {
                    // A worktree step always goes through the gate: with no check it passes at once, and the merge is what follows. So does every step when there is a reviewer.
                    C::Finished => if let Some(cmd) = b.check_for(s.id) { acts.push(GateAct::Check { id: s.id, command: cmd.to_string() }); } else if s.worktree || (judge && !mem.follow.contains(&s.id)) { acts.push(GateAct::Check { id: s.id, command: String::new() }); },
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
