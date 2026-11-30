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
pub struct Step { pub id: u32, pub status: Status, pub title: String, pub body: String }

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
    pub raw: String,
}

impl Board {
    pub fn done(&self) -> usize { self.steps.iter().filter(|s| s.status == Status::Done).count() }
}

impl Board {
    pub fn step(&self, id: u32) -> Option<&Step> { self.steps.iter().find(|s| s.id == id) }
    /// Index of the stage holding step `id`.
    pub fn stage_of(&self, id: u32) -> Option<usize> { self.stages.iter().position(|s| s.steps.contains(&id)) }
    /// Every step of stage `i` is marked done.
    pub fn stage_done(&self, i: usize) -> bool { self.stages.get(i).is_some_and(|s| s.steps.iter().all(|id| self.step(*id).is_some_and(|x| x.status == Status::Done))) }
    /// A stage before `i` still has work left, so `i` shouldn't start yet.
    pub fn stage_locked(&self, i: usize) -> bool { (0..i.min(self.stages.len())).any(|j| !self.stage_done(j)) }
    /// The first stage with work left. None when everything is done (or the board is empty).
    pub fn current_stage(&self) -> Option<usize> { (0..self.stages.len()).find(|&i| !self.stage_done(i)) }
    /// Every step's state. `chat(id)` = the latest chat started for that step: its session id and how it's doing.
    pub fn tasks(&self, chat: impl Fn(u32) -> Option<(String, ChatState)>) -> std::collections::HashMap<u32, Task> {
        self.steps.iter().map(|s| {
            let c = chat(s.id);
            let locked = self.stage_of(s.id).is_some_and(|i| self.stage_locked(i));
            (s.id, Task { state: task_state(s.status, locked, c.as_ref().map(|x| x.1)), session: c.map(|x| x.0) })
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
}

#[derive(Clone, Debug)]
struct Resume { session: String, seen: f64, at: Option<f64>, sent: bool }

/// What the automation remembers about one board while the dashboard runs. Never saved: after a restart nothing starts unasked.
#[derive(Clone, Debug, Default)]
pub struct AutoMem {
    /// `current` holds a reading from this run.
    baseline: bool,
    current: Option<usize>,
    pub held: Vec<Held>,
    /// Limit-stopped steps, by step id.
    resume: std::collections::HashMap<u32, Resume>,
}

impl AutoMem {
    pub fn hold(&mut self, h: Held) { if !self.held.iter().any(|x| x.id == h.id) { self.held.push(h); } }
    /// Steps whose limit-stopped chat will be continued by itself, and about when.
    pub fn resume_at(&self) -> std::collections::HashMap<u32, f64> { self.resume.iter().filter(|(_, r)| !r.sent).filter_map(|(id, r)| r.at.map(|t| (*id, t))).collect() }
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
    let cur = b.current_stage();
    if let (true, true, Some(c), Some(p)) = (mem.baseline, auto, cur, mem.current) {
        // A stage with a failed or to-check task is the user's to sort out first.
        if c > p && !b.stages[c].steps.iter().any(|id| matches!(state(*id), Some(T::Failed | T::Check))) {
            for id in b.stages[c].steps.iter().filter(|id| state(**id) == Some(T::Ready)) { mem.hold(Held { id: *id, auto: true, mode: None, model: None }); }
        }
    }
    mem.current = cur;
    mem.baseline = true;
    mem.held.retain(|h| matches!(state(h.id), Some(T::Ready | T::Waiting)) && (auto || !h.auto));
    let mut acts = vec![];
    // Taken out before they are started: the board file lags a moment behind the chats.
    if (pause.is_none() || overridden) && !mem.held.is_empty() { acts.push(AutoAct::Start(std::mem::take(&mut mem.held))); }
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

/// `--board-selftest`: the decisions above on made-up boards. No chats, no files, no tokens.
pub fn selftest() -> bool {
    use {AutoAct as A, ChatState as C, TaskState as T};
    let mut ok = true;
    let mut check = |name: &str, pass: bool| { println!("{} {name}", if pass { "ok  " } else { "FAIL" }); ok &= pass; };
    let board = |marks: [char; 5]| parse(&format!("# Board: t\n# Stage 1: A\n## [{}] 1. a\n## [{}] 2. b\n# Stage 2: B\n## [{}] 3. c\n## [{}] 4. d\n# Stage 3: C\n## [{}] 5. e\n", marks[0], marks[1], marks[2], marks[3], marks[4]));
    let chats = |list: &'static [(u32, ChatState)]| move |id: u32| list.iter().find(|x| x.0 == id).map(|x| (format!("s{id}"), x.1));
    let ids = |acts: &[A]| -> Vec<u32> { acts.iter().flat_map(|a| match a { A::Start(h) => h.iter().map(|h| h.id).collect(), A::Continue(_) => vec![] }).collect() };
    let (h, now) = (3600e3, 1e12);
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
    let a = auto_step(&mut m, &done, &done_t, true, None, false, now);
    check("stage done -> the next stage starts, every task of it", ids(&a) == [3, 4] && matches!(&a[0], A::Start(h) if h.iter().all(|h| h.auto)));
    check("...and only once, though the tasks still read as ready", auto_step(&mut m, &done, &done_t, true, None, false, now).is_empty());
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
    m.hold(Held { id: 2, auto: false, mode: None, model: None });
    check("a board file with errors starts nothing", !bad.errors.is_empty() && auto_step(&mut m, &bad, &bad.tasks(|_| None), true, None, false, now).is_empty());

    // Auto-pause.
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, hot, false, now);
    check("paused: the advance waits", auto_step(&mut m, &done, &done_t, true, hot, false, now).is_empty() && m.held.len() == 2);
    check("...and goes when the limit has reset", ids(&auto_step(&mut m, &done, &done_t, true, None, false, now + h)) == [3, 4] && m.held.is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now);
    check("\"Start now anyway\" releases it", ids(&auto_step(&mut m, &done, &done_t, true, hot, true, now)) == [3, 4]);
    let mut m = AutoMem::default();
    m.hold(Held { id: 3, auto: false, mode: Some("auto".into()), model: None });
    m.hold(Held { id: 3, auto: false, mode: None, model: None });
    m.hold(Held { id: 5, auto: false, mode: None, model: None });
    check("a start clicked while paused waits", auto_step(&mut m, &done, &done_t, false, hot, false, now).is_empty() && m.held.len() == 2);
    let a = auto_step(&mut m, &done, &done_t, false, None, false, now + h);
    check("...then starts with the mode it was clicked with", ids(&a) == [3, 5] && matches!(&a[0], A::Start(h) if h[0].mode.as_deref() == Some("auto")));
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now);
    m.hold(Held { id: 5, auto: false, mode: None, model: None });
    auto_step(&mut m, &done, &done_t, false, hot, false, now);
    check("toggle switched off while waiting: only the clicked start is kept", m.held.iter().map(|h| h.id).collect::<Vec<_>>() == [5]);
    let started_t = done.tasks(chats(&[(3, C::Busy)]));
    let mut m = AutoMem::default();
    m.hold(Held { id: 3, auto: false, mode: None, model: None });
    check("a waiting start is dropped once the task runs anyway", auto_step(&mut m, &done, &started_t, false, hot, false, now).is_empty() && m.held.is_empty());

    // Auto-continue.
    let lim = board(['x', 'x', '~', '~', ' ']);
    let lim_t = lim.tasks(chats(&[(3, C::LimitHit), (4, C::Failed)]));
    let mut m = AutoMem::default();
    check("limit stop: nothing while the limit is still full", lim_t[&3].state == T::Paused && auto_step(&mut m, &lim, &lim_t, false, hot, false, now).is_empty() && m.resume_at().get(&3) == Some(&(now + h)));
    check("...nor with \"Start now anyway\"", auto_step(&mut m, &lim, &lim_t, false, hot, true, now + 60e3).is_empty());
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

    // Dashboard restart: its chats are gone, so they read as finished.
    let dead_t = lim.tasks(chats(&[(3, C::Finished), (4, C::Finished)]));
    check("restart: a task whose chat died shows as to check", dead_t[&3].state == T::Check && dead_t[&4].state == T::Check);
    let mut m = AutoMem::default();
    check("restart: nothing is started or continued", auto_step(&mut m, &lim, &dead_t, true, None, false, now).is_empty() && auto_step(&mut m, &lim, &dead_t, true, None, false, now + 9.0 * h).is_empty());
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

pub fn parse(raw: &str) -> Board {
    let mut b = Board { raw: raw.to_string(), ..Default::default() };
    let mut intro: Vec<&str> = vec![];
    let mut cur: Option<(Step, Vec<&str>)> = None;
    // Steps before the first stage heading (all of them in a file without stages), then the headed stages with their note lines.
    let mut lead: Vec<u32> = vec![];
    let mut stages: Vec<(Stage, Vec<&str>)> = vec![];
    let flush = |cur: &mut Option<(Step, Vec<&str>)>, b: &mut Board| if let Some((mut s, body)) = cur.take() { s.body = body.join("\n").trim().to_string(); b.steps.push(s); };
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(title) = parse_stage(line) {
            flush(&mut cur, &mut b);
            stages.push((Stage { title, ..Default::default() }, vec![]));
            continue;
        }
        match parse_heading(line) {
            Some(Ok((status, id, title))) => {
                flush(&mut cur, &mut b);
                if b.steps.iter().any(|s| s.id == id) { b.errors.push(format!("Step {id} appears twice")); }
                match stages.last_mut() { Some((s, _)) => s.steps.push(id), None => lead.push(id) }
                cur = Some((Step { id, status, title, body: String::new() }, vec![]));
            }
            other => {
                if let Some(Err(e)) = other { b.errors.push(e); }
                // A line outside every step is board intro, or the note under a stage heading.
                if let Some((_, body)) = cur.as_mut() { body.push(line); } else if let Some((_, note)) = stages.last_mut() { note.push(line); } else { intro.push(line); }
            }
        }
    }
    flush(&mut cur, &mut b);
    b.staged = !stages.is_empty();
    b.stages = lead.into_iter().map(|id| Stage { steps: vec![id], ..Default::default() })
        .chain(stages.into_iter().filter(|(s, _)| !s.steps.is_empty()).map(|(mut s, note)| { s.note = note.join("\n").trim().to_string(); s })).collect();
    b.intro = intro.iter().map(|l| l.strip_prefix("# ").unwrap_or(l)).collect::<Vec<_>>().join("\n").trim().to_string();
    b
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
    let raw = std::fs::read_to_string(&p).map_err(|e| format!("Couldn't read the board: {e}"))?;
    let new = with_status(&raw, id, status)?;
    if new != raw { std::fs::write(&p, new).map_err(|e| format!("Couldn't save the board: {e}"))?; }
    Ok(())
}

/// The format, as told to Claude when it plans a board or is asked about one.
pub const FORMAT: &str = "The board is the markdown file BOARD.md in the project folder. Format:\n\
# Board: <plan name>\n<short notes about the overall goal>\n\n\
# Stage 1: <stage title>\n\
## [ ] 1. <step title>\n<a few lines a fresh session with no memory of this chat can start from: the goal, the main files, decisions it couldn't work out from the code, how to check it's done.>\n\n\
## [ ] 2. <another step of this stage>\n...\n\n\
# Stage 2: <next stage title>\n\
## [ ] 3. <step>\n...\n\n\
Keep it short: about 3-8 lines per step and a few lines of notes. A step is a pointer, not a spec; implementation detail the next session can find in the code or plan itself stays out. \
Status goes in the brackets: [ ] to do, [~] in progress, [x] done. Step numbers are fixed ids, unique in the whole file and counting on across stages: never renumber; a new step gets the next unused number. \
Each step must fit in one session. Stages run in order; the steps of one stage may all run at the same time, in separate sessions. \
So steps in the same stage must not depend on each other and must not edit the same files; a step that needs another's result, or touches the same files, goes in a later stage. \
A stage heading is a line starting `# Stage` (one #, never `## [`); a stage may hold a single step. A board without stage headings runs its steps strictly in order, one at a time.";

/// Appended to every dashboard chat's system prompt (`--append-system-prompt`), so "do step 3" works in any chat.
pub fn system_note() -> String {
    format!("This dashboard keeps a task board per project for work that spans several sessions. {FORMAT}\n\
When the user says something like \"do step 3\" or \"work on board step 3\", read that step in BOARD.md and do it as if its text were their prompt: \
change its heading to [~] when you start and to [x] only when it's finished and verified. \
When asked to plan work that will take several sessions, write the steps to the board instead of giving prompts to paste.")
}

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
}
