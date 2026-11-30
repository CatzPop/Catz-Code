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
#[allow(dead_code)]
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
    #[allow(dead_code)]
    pub staged: bool,
    /// Why the file can't be trusted for writes (bad step heading, duplicate number). Empty = fine.
    pub errors: Vec<String>,
    pub raw: String,
}

impl Board {
    pub fn done(&self) -> usize { self.steps.iter().filter(|s| s.status == Status::Done).count() }
    pub fn next_todo(&self) -> Option<&Step> { self.steps.iter().find(|s| s.status == Status::Todo) }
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
    #[allow(dead_code)]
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
    #[allow(dead_code)]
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
## [ ] 1. <step title>\n<a few lines a fresh session with no memory of this chat can start from: the goal, the main files, decisions it couldn't work out from the code, how to check it's done.>\n\n\
## [ ] 2. <next step>\n...\n\n\
Keep it short: about 3-8 lines per step and a few lines of notes. A step is a pointer, not a spec; implementation detail the next session can find in the code or plan itself stays out. \
Status goes in the brackets: [ ] to do, [~] in progress, [x] done. Step numbers are fixed ids: never renumber; a new step gets the next unused number. \
Order steps so each can be done in one session and builds on the ones before.";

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
        assert_eq!(b.next_todo().map(|s| s.id), Some(3));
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
