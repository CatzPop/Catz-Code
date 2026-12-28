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
    /// From a `Not-before: 2026-12-28` line (not part of `body`): the step doesn't start before 00:00 local time of that day, as yyyymmdd.
    pub not_before: Option<u32>,
    /// From a strict `Files: src/a.rs, assets/, src/phone.*` line (kept in `body`): the files and folders it edits, lower case with `/`.
    /// None = no line, or a line that isn't only paths (unknown: overlaps every file, and the step keeps the stage rule). `Files: none` = Some(empty).
    pub files: Option<Vec<String>>,
}

/// Steps that can run at the same time. Stages run in file order: one is locked until every stage before it is done.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stage {
    /// From `# Stage 2: Title`. Empty for a step that has no stage heading over it.
    pub title: String,
    /// The `# Feature` it is under. None = above every feature heading (or a board without them).
    pub feature: Option<u32>,
    /// Lines between the stage heading and its first step.
    pub note: String,
    /// Ids of its steps, in file order.
    pub steps: Vec<u32>,
}

/// A plan on the board: `# Feature 7: Quick replies`. Its stages and steps number from 1 again; step `n` of it has the internal id
/// `7 * 1000 + n` (see `step_id`), written "7.2". Steps above every feature heading keep their plain number.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feature {
    pub num: u32,
    pub title: String,
    /// Lines between the feature heading and its first stage or step.
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    /// Text above the first step (plan title and notes), without the leading "# ".
    pub intro: String,
    pub steps: Vec<Step>,
    /// The `# Feature` headings, in file order. Empty = an old-style board: every step id is the number written in its heading.
    pub features: Vec<Feature>,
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
    /// From a `Checks: shared` line in the board's notes: checks take turns (one at a time per project) and one run stands for every step
    /// that waits with the same command. Off = every finished step's check runs at once, by itself.
    pub shared_checks: bool,
    /// From a `Check-timeout: 25m` line in the board's notes: how long one check may run (seconds). None = the default.
    pub check_timeout: Option<u32>,
    /// From a `Clean-links: local/engine, node_modules` line in the board's notes: folders git ignores that are linked into the clean copy while a check runs there.
    pub clean_links: Vec<String>,
    /// From a `Context-cap: 200k` line in the board's notes: the context (tokens) one step should fit in. None = `DEFAULT_CONTEXT_CAP`, Some(0) = `off`.
    pub context_cap: Option<u64>,
    pub raw: String,
}

impl Board {
    pub fn done(&self) -> usize { self.steps.iter().filter(|s| s.status == Status::Done).count() }
}

impl Board {
    pub fn step(&self, id: u32) -> Option<&Step> { self.steps.iter().find(|s| s.id == id) }
    /// Step `id` as written in the file: "7.2" for step 2 of `# Feature 7`, "124" for a step above every feature heading (or on a board without them).
    /// Works for ids that aren't on the board too (error messages).
    pub fn step_ref(&self, id: u32) -> String { if self.features.is_empty() || id < 1000 { id.to_string() } else { format!("{}.{}", id / 1000, id % 1000) } }
    /// The feature step `id` is under. None = above every feature heading.
    pub fn feature_of(&self, id: u32) -> Option<&Feature> { if id < 1000 { return None; } self.features.iter().find(|f| f.num == id / 1000) }
    /// The title of the feature step `id` is under ("Quick replies"). None = no feature, or a feature heading with no title.
    #[allow(dead_code)] // for the board view and phone, which show and plan features
    pub fn feature_title(&self, id: u32) -> Option<&str> { self.feature_of(id).map(|f| f.title.as_str()).filter(|t| !t.is_empty()) }
    /// (k, n): step `id` is the k-th (from 1, file order) of the n steps of its feature, or of the steps above every feature heading.
    pub fn position(&self, id: u32) -> Option<(usize, usize)> {
        self.step(id)?;
        let group = |x: u32| self.feature_of(x).map(|f| f.num);
        let mine = group(id);
        let same: Vec<u32> = self.steps.iter().map(|s| s.id).filter(|x| group(*x) == mine).collect();
        Some((same.iter().position(|x| *x == id)? + 1, same.len()))
    }
    /// "Quick replies 2/5" for a step of a titled feature, "Feature 7 2/5" for an untitled one, "Step 124" for a step outside every feature.
    pub fn step_label(&self, id: u32) -> String {
        match (self.feature_of(id), self.position(id)) {
            (Some(f), Some((k, n))) => format!("{} {k}/{n}", if f.title.is_empty() { format!("Feature {}", f.num) } else { f.title.clone() }),
            _ => format!("Step {}", self.step_ref(id)),
        }
    }
    /// The reverse of `step_ref`: "7.2" -> step 2 of feature 7, "124" -> step 124 (seen from feature `ctx`, a plain number is a step of that
    /// feature; "0.124" is always the unheaded step 124). Also takes "#7.2", "step 7.2". None = no such step on the board.
    pub fn id_for_ref(&self, r: &str, ctx: Option<u32>) -> Option<u32> {
        let r = r.trim().trim_end_matches(['.', ':', ')']);
        let r = r.get(..5).filter(|h| h.eq_ignore_ascii_case("step ")).map_or(r, |_| &r[5..]).trim().trim_start_matches('#');
        let item = match r.split_once('.') { Some((f, n)) => (Some(f.parse().ok()?), n.parse().ok()?), None => (None, r.parse().ok()?) };
        let id = need_id(ctx, item)?;
        self.step(id).map(|s| s.id)
    }
    /// The number a new plan's `# Feature` heading gets: one more than the highest on the board (1 on a board without features).
    #[allow(dead_code)] // for the board view and phone, which show and plan features
    pub fn next_feature(&self) -> u32 { self.features.iter().map(|f| f.num).max().map_or(1, |m| m + 1) }
    /// The number a new step of feature `feature` (None = above every feature heading) gets: one more than the highest written there.
    #[allow(dead_code)] // for the board view and phone, which show and plan features
    pub fn next_step(&self, feature: Option<u32>) -> u32 {
        self.steps.iter().filter(|s| self.feature_of(s.id).map(|f| f.num) == feature).map(|s| if feature.is_some() { s.id % 1000 } else { s.id }).max().map_or(1, |m| m + 1)
    }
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
    /// The to-do step `id` has a `Not-before:` date after `today` (both yyyymmdd): it waits for that day. -> the date.
    pub fn held_until(&self, id: u32, today: u32) -> Option<u32> { self.step(id).filter(|s| s.status == Status::Todo).and_then(|s| s.not_before).filter(|d| *d > today) }
    /// The to-do step `id` is held for the user's word, not for a day: its date is the stand-in `HELD_DATE`, or it has a date to come and
    /// its text starts with "Held:".
    pub fn needs_ok(&self, id: u32, today: u32) -> bool {
        self.held_until(id, today).is_some_and(|d| d == HELD_DATE || self.step(id).is_some_and(|s| s.body.trim_start().get(..5).is_some_and(|h| h.eq_ignore_ascii_case("held:"))))
    }
    /// Everything step `id` needs is done and its date has come: it could start, and (earlier on the board) holds the files it shares.
    fn free_on(&self, id: u32, today: u32) -> bool { self.open_deps(id).is_empty() && self.held_until(id, today).is_none() }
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
    pub fn holders(&self, id: u32, active: impl Fn(u32) -> bool) -> Vec<(u32, String)> { let today = local_today(); self.holders_with(id, &active, &|y| self.free_on(y, today)) }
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
    pub fn tasks(&self, chat: impl Fn(u32) -> Option<(String, ChatState)>) -> std::collections::HashMap<u32, Task> { self.tasks_on(chat, local_today()) }
    /// `tasks` on day `today` (yyyymmdd): a to-do step whose `Not-before:` date is still to come waits, and holds no files.
    pub fn tasks_on(&self, chat: impl Fn(u32) -> Option<(String, ChatState)>, today: u32) -> std::collections::HashMap<u32, Task> {
        let chats: std::collections::HashMap<u32, (String, ChatState)> = self.steps.iter().filter_map(|s| chat(s.id).map(|c| (s.id, c))).collect();
        // A step holds its files while it is [~] or its chat runs / needs you (also in the moment before the heading turns [~]).
        let active = |id: u32| self.step(id).is_some_and(|s| s.status == Status::Working) || chats.get(&id).is_some_and(|c| matches!(c.1, ChatState::Busy | ChatState::NeedsYou));
        let free: std::collections::HashSet<u32> = self.steps.iter().map(|s| s.id).filter(|id| self.free_on(*id, today)).collect();
        self.steps.iter().map(|s| {
            let c = chats.get(&s.id);
            let locked = !free.contains(&s.id) || !self.holders_with(s.id, &active, &|y| free.contains(&y)).is_empty();
            (s.id, Task { state: task_state(s.status, locked, c.map(|x| x.1)), session: c.map(|x| x.0.clone()) })
        }).collect()
    }
}

mod auto;
mod edit;
mod parse;
mod selftest;
pub use auto::*;
pub use edit::*;
pub use parse::*;
pub use selftest::selftest;

/// The context (tokens) a step should fit in when the board has no `Context-cap:` line. Keep in line with FORMAT's "about 250k".
/// (At 150k 19 of 74 step chats built nothing, at 250k 6 of 152, and a finished step cost half: audit of 2026-12-23.)
#[allow(dead_code)] // for the board view and step prompts, which show the cap
pub const DEFAULT_CONTEXT_CAP: u64 = 250_000;

/// The `Not-before:` date that means "not before the user says so" (chats write it on a step that needs a decision).
pub const HELD_DATE: u32 = 2099_01_01;

/// Today's local date as yyyymmdd (what `Not-before:` dates are compared with).
pub fn local_today() -> u32 {
    let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st) };
    st.wYear as u32 * 10_000 + st.wMonth as u32 * 100 + st.wDay as u32
}

/// A yyyymmdd date for a card: "Dec 28", with the year when it isn't `today`'s ("Jan 3 2028").
pub fn date_text(d: u32, today: u32) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (y, m, day) = (d / 10_000, (d / 100 % 100) as usize, d % 100);
    let mon = M.get(m.wrapping_sub(1)).copied().unwrap_or("?");
    if y == today / 10_000 { format!("{mon} {day}") } else { format!("{mon} {day} {y}") }
}

pub fn path_for(project: &str) -> PathBuf { Path::new(project).join(REL_PATH) }
/// Is there a board that can be read?
pub(crate) fn is_there(project: &Path) -> bool { let p = project.join(REL_PATH); near(&p).is_ok() && p.is_file() }
/// The text of a board file. Boards are read before the user said that they trust the folder, so not through a link to another PC.
pub(crate) fn read_file(p: &Path) -> std::io::Result<String> { near(p)?; std::fs::read_to_string(p) }
fn near(p: &Path) -> std::io::Result<()> {
    let home = p.parent().unwrap_or(p);
    let Some(to) = crate::trust::link_out(p, home) else { return Ok(()) };
    // The project folder can be the user's own link to a share. While that is away nothing says so: a passing error (not "not found", which takes the board away).
    if std::fs::canonicalize(home).is_err() { return Err(std::io::ErrorKind::NotConnected.into()); }
    Err(std::io::Error::other(format!("a link leads to {to}, on another PC")))
}

/// The format, as told to Claude when it plans a board or is asked about one.
pub const FORMAT: &str = "The board is the markdown file BOARD.md in the project folder. Format:\n\
# Board: <board name>\n<short notes about the project>\n\n\
# Feature 1: <plan name>\n<short notes about this plan's goal>\n\n\
# Stage 1: <stage title>\n\
## [ ] 1. <step title: plain words, at most about 45 characters; it is the name on the step's card>\n<a few lines a fresh session with no memory of this chat can start from: the goal, the main files, decisions it couldn't work out from the code, how to check it's done.>\nFiles: <the files and folders it edits, comma-separated>\n\n\
## [ ] 2. <another step of this stage>\n...\n\n\
# Stage 2: <next stage title>\n\
## [ ] 3. <step>\n...\n\n\
Optional: when one of the project's Claude Code agents (`.claude/agents/*.md` or `~/.claude/agents/*.md`) fits a step, put `Agent: <its name>` as the first line under that step's heading; the dashboard starts the step's chat as that agent. Use only agents that exist; leave the line out otherwise.\n\n\
Every step has a `Files:` line (any line of its text, not the last): the files and folders it will edit, separated by commas, and nothing else on that line, e.g. `Files: src/board.rs, src/backend.rs, assets/icons/, src/phone.*` (paths from the project folder; a bare name like `ui.rs` means that name in any folder; a folder covers everything in it, `*` matches any characters, case doesn't matter; `Files: none` = it edits no files). The dashboard reads it to decide what may run together: a step with this line waits only for its `Needs:` steps and for unfinished steps whose files overlap its own (a started step holds its files until it is [x]; of two that overlap, the one earlier on the board goes first). Only paths go on that line: a line with words, brackets or notes in it (`ui.rs` if needed, not `look.rs`) can't be read and counts as touching every file, and a step without a readable line waits for every step of the stages before its own. Put notes about files on another line.\n\n\
Every step also has an `Effort: low|medium|high|xhigh` line (any line of its text, not the last): the effort its chat starts with. low = docs/board/config edits, lookups; medium = clear-spec feature; high = multi-file change or debugging; xhigh = bug that survived a fix, or a design decision.\n\n\
Optional: `Check: <shell command>` in the board's notes (above the first step) is the check run for every step; the same line in a step overrides it for that step; `Check: none` skips it. A `Check:` line is always run as a shell command: what to look at or accept goes in words on a line that doesn't start with `Check:` (e.g. `Done when: ...`). `Worktree: yes` on a step runs its chat in its own git worktree. Neither line is part of the step's prompt. For a slow check that builds and runs the project, `Checks: shared` in the notes makes the checks take turns, one run standing for every step that waits with the same command (so put one `Check:` line in the notes, none on the steps), and `Check-timeout: 25m` there sets how long a check may run (without it 10 minutes; a shared check that has passed before gets three times its usual time, up to an hour). A check that fails among other chats' uncommitted files runs again on a clean copy of the last commit, which has nothing git ignores: `Clean-links: local/engine, node_modules` in the notes names the ignored folders it needs (only those: they are links to the real ones, so what a check writes there it writes in the project).

Optional: `Needs: 3, 5` (any line of the step's text, not the last) lists the steps whose finished result this one uses: they must be done before it starts. It is the only way to say that: sharing files is not a need (the `Files:` lines handle that), so a step with a readable `Files:` line and no `Needs:` line can start at once. Without it, a step with no readable `Files:` line waits for every step of the stages before its own; when it really needs only some of them, write the line (`Needs: none` = it can start at once). Ids must exist and not wait on each other.\n\n\
Optional: `Not-before: 2026-12-28` (YYYY-MM-DD, any line of the step's text, not the last) holds the step until 00:00 local time of that day, for work that must wait for a date (measure after a week): until then the board shows it as waiting and doesn't start it, and its stage isn't done. Steps that don't need it are not held up (as with `Needs:`, a step without a readable `Files:` line waits for every step of the stages before its own). It is not part of the step's prompt. A date that can't be read is a board error.\n\n\
Every step ends with `Area: <name>` as its last line (after any `Model:` line): the area of the project its chat is filed under. Use one of the project's existing areas; a new name creates one.\n\n\
Keep it short: about 3-8 lines per step and a few lines of notes. A step is a pointer, not a spec; implementation detail the next session can find in the code or plan itself stays out. \
Status goes in the brackets: [ ] to do, [~] in progress, [x] done. \
Every plan is a feature: a `# Feature <n>: <plan name>` heading (one #; n = the next feature number not used in the file) with its stages and steps under it, numbered from 1 again: its `# Stage 1:`, its `## [ ] 1.`. A board may also have steps above every feature heading (older plans): they keep their plain numbers. \
Feature and step numbers are fixed ids: step numbers are unique within their feature and count on across its stages; never renumber; a new step of a plan gets the next unused number of that feature, a new plan gets a new feature. \
Step 2 of feature 7 is called step 7.2; in a `Needs:` line, `2` is step 2 of the same feature, `6.2` is step 2 of feature 6, and from inside a feature `0.124` is the step 124 above the feature headings. \
Each step must fit in one session of about 250k tokens of context (`Context-cap: 200k` in the board's notes sets another size, `off` none): cut by system or file group, one deliverable per step, and split a step that reads many big files or images.

Stages are how the board saves time: every step of a stage starts at the same moment, each in its own chat, and the next stage starts by itself when all of them are done. A board of one-step stages runs one chat at a time and wastes that. So plan for width, not a list in order:
1. Cut the work into steps that each own their files (by module, screen, system or asset). If two steps would edit the same file, merge them or move the shared part into its own earlier step.
2. Put every step in the earliest stage that hasn't started yet and that it can run in. It goes in a later stage only when it needs the finished result of an earlier step, or edits a file a step of that stage also edits. Being later in the plan, or a different topic, is not a reason.
3. Give each step its exact `Files:` line, and `Needs:` only for the steps whose result it really uses, not the whole stage before it. Use as few stages as you can. A stage with one step is right only when that step really waits on the stage before it or the rest waits on it; say in its text what it waits on.
On a board where work has started, a new step may join only a stage whose steps are all still [ ]; otherwise it goes in a new stage after it. A stage heading is a line starting `# Stage` (one #, never `## [`), a feature heading a line starting `# Feature`. Stages run in file order, also across features. A board without stage headings runs its steps strictly in order, one at a time.";

/// Appended to every dashboard chat's system prompt (`--append-system-prompt`), so "do step 3" works in any chat.
pub fn system_note() -> String {
    format!("This dashboard keeps a task board per project for work that spans several sessions. {FORMAT}\n\
When the user says something like \"do step 3\", \"do step 7.2\" (step 2 under `# Feature 7`) or \"work on board step 3\", read that step in BOARD.md and do it as if its text were their prompt: \
change its heading to [~] when you start. [x] = the work this step still owns is done and verified. \
The step's prompt says who marks it [x]: if it says the dashboard does, leave the heading alone; otherwise change it to [x] yourself when the work is verified. Any leftover work is a new step, and that new step now owns it. \
When asked to plan work that will take several sessions, write the steps to the board instead of giving prompts to paste. {UNFINISHED}")
}

/// What a chat does with a step it can't finish (step prompts and `system_note`). A step left [~] reads as "to check" and stalls auto-advance;
/// [x] written together with the new stage is what starts the next stage early. Keep the wording in line with the Manager's hooks/board-guard.js.
pub const UNFINISHED: &str = "If you can't finish a step and need nothing from the user: commit what works; then, in ONE write to BOARD.md (re-read it right before), add what is left as a new step (next unused number of this step's feature, or of the steps above the feature headings for a step there; a duplicate number blocks the whole board) under a new `# Stage <n>: <title>` heading placed right after this step's stage (in the same feature), written so a fresh chat can start from it, with a `Files:` line listing the files it will still edit and a `Needs: <this step's number as written in its heading>` line (so it doesn't hold up the steps after it); in every other step that isn't [x] yet, whose `Needs:` lists this step and which uses the unfinished part, put the new step's number in its place (otherwise it starts with nothing built; a step that uses only the finished part keeps its line); AND change this step's heading to [x] with a short \"Done:\" / \"Left:\" note. Never mark [x] before the new stage and the changed `Needs:` lines are in the file. Leave it [~] only when you are blocked on a decision only the user can make: then end your message with that one question. Otherwise never end a message with a question mark.";

/// `system_note()` saved under the app's data folder, for `--append-system-prompt-file`. None if it can't be written.
/// `board` = the chat's folder has a BOARD.md: the board note comes first. Every chat gets `backend::working_note` (who else is at work)
/// and `transcript::STATE_NOTE` (how it tells the dashboard what its turn ended on).
pub fn note_file(board: bool) -> Option<PathBuf> {
    let p = crate::util::data_dir().join(if board { "board-note.md" } else { "chat-note.md" });
    let rest = format!("{}\n\n{}", crate::backend::working_note(), crate::transcript::STATE_NOTE);
    let note = if board { format!("{}\n\n{rest}", system_note()) } else { rest };
    if std::fs::read_to_string(&p).ok().as_deref() != Some(note.as_str()) { std::fs::write(&p, &note).ok()?; }
    Some(p)
}

/// Boards of the given projects, re-parsed only when a file's size or mtime changed. Called from the backend's state thread.
#[derive(Default)]
pub struct Cache {
    boards: std::collections::HashMap<String, (Stamp, std::sync::Arc<Board>)>,
    unread: std::collections::HashSet<String>,
    why: std::collections::HashMap<String, String>,
    /// The boards last seen behind a link that isn't followed, and what is said about it: it counts until the file is read again or is gone.
    linked: std::collections::HashMap<String, String>,
    /// The projects without a board file, since the first look that found none.
    missing: std::collections::HashMap<String, std::time::Instant>,
}
/// A board file counts as gone when it is still gone after this long: an editor that saves by delete and create, or a `git switch`, takes it away for a moment.
pub(crate) const GONE_AFTER: std::time::Duration = std::time::Duration::from_secs(10);
/// A file's last change and size; None = the file system doesn't say.
type Stamp = Option<(std::time::SystemTime, u64)>;

impl Cache {
    pub fn load(&mut self, projects: &[String]) -> std::collections::HashMap<String, std::sync::Arc<Board>> {
        self.load_with(projects, &|p| near(p).and_then(|_| std::fs::metadata(p)).map(|m| m.modified().ok().map(|t| (t, m.len()))), &|p| read_file(p), std::time::Instant::now())
    }
    /// The projects whose board is there but couldn't be read even once yet, or whose file may be back in a moment, so `load` leaves them out: what is remembered about them must
    /// be kept.
    pub fn unread(&self) -> std::collections::HashSet<String> { self.unread.clone() }
    /// Why the last `load` couldn't read a project's board, by project: for the board pane. With a copy to go by only when the file is a link that isn't
    /// followed (the copy has it in its `errors` then, so nothing starts from it or offers to change it): anything else passes.
    pub fn why(&self) -> std::collections::HashMap<String, String> { self.why.clone() }
    fn load_with(&mut self, projects: &[String], stat: &dyn Fn(&Path) -> std::io::Result<Stamp>, read: &dyn Fn(&Path) -> std::io::Result<String>, now: std::time::Instant) -> std::collections::HashMap<String, std::sync::Arc<Board>> {
        self.boards.retain(|k, _| projects.contains(k));
        self.missing.retain(|k, _| projects.contains(k));
        self.linked.retain(|k, _| projects.contains(k));
        self.unread.clear();
        self.why.clear();
        let mut out = std::collections::HashMap::new();
        for proj in projects {
            let p = path_for(proj);
            let found = stat(&p); let there = found.is_ok();
            // Only a file that is really gone takes its board with it.
            if found.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
                let since = *self.missing.entry(proj.clone()).or_insert(now);
                if now.duration_since(since) >= GONE_AFTER { self.boards.remove(proj); self.linked.remove(proj); continue }
            } else { self.missing.remove(proj); }
            let mut failed = None;
            let new = match found {
                Ok(stamp) if stamp.is_some() && self.boards.get(proj).is_some_and(|b| b.0 == stamp) => None,
                // Read errors (mid-write, locked, no access, not there for a moment) keep the last good copy until the next tick.
                stamp => stamp.and_then(|stamp| Ok((stamp, std::sync::Arc::new(parse_in(&read(&p)?, proj))))).map_err(|e| failed = Some(e)).ok(),
            };
            if let Some(b) = new { self.boards.insert(proj.clone(), b); }
            match failed {
                None => { self.linked.remove(proj); }
                // (Only `near` makes an error with words of its own.)
                Some(e) if e.get_ref().is_some() => { self.linked.insert(proj.clone(), format!("{e}. To use the board here, put the file itself in the project folder.")); }
                Some(e) if e.kind() != std::io::ErrorKind::NotFound && !self.boards.contains_key(proj) => { self.why.insert(proj.clone(), if there { format!("BOARD.md is there, but it can't be read now: {e}") } else { format!("The project folder can't be looked at now: {e}") }); }
                Some(_) => {}
            }
            if let Some(why) = self.linked.get(proj) {
                self.why.insert(proj.clone(), why.clone());
                if let Some((_, b)) = self.boards.get(proj) { let mut b = (**b).clone(); b.errors.insert(0, why.clone()); out.insert(proj.clone(), std::sync::Arc::new(b)); continue; }
            }
            match self.boards.get(proj) { Some((_, b)) => { out.insert(proj.clone(), b.clone()); } None => { self.unread.insert(proj.clone()); } }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_that_cannot_be_read_is_not_a_board_that_is_gone() {
        use std::io::{Error, ErrorKind as K};
        let (p, none) = (vec!["P".to_string()], Vec::<String>::new());
        let at = |secs: u64| Some((std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs), 1));
        let there = |secs: u64| move |_: &Path| Ok(at(secs));
        let text = |_: &Path| Ok("# Board: t\n## [ ] 1. a\n".to_string());
        let locked = |_: &Path| Err(Error::from(K::PermissionDenied));
        let steps = |m: std::collections::HashMap<String, std::sync::Arc<Board>>| m.get("P").map(|b| b.steps.len());

        let (now, gone) = (std::time::Instant::now(), |_: &Path| Err(Error::from(K::NotFound)));
        let later = |secs: u64| now + std::time::Duration::from_secs(secs);

        let mut c = Cache::default();
        assert_eq!(steps(c.load_with(&p, &there(1), &text, now)), Some(1));
        assert_eq!(steps(c.load_with(&p, &there(2), &locked, now)), Some(1), "read fails: the last copy");
        assert_eq!(steps(c.load_with(&p, &|_| Err(Error::from(K::PermissionDenied)), &text, now)), Some(1), "even its date can't be read: the last copy");
        assert!(c.unread().is_empty(), "there is a copy to go by");
        // Gone for a moment, twice: the last copy. Still gone after `GONE_AFTER`: so is the board, until there is a file again.
        for from in [0, 60] {
            for s in [0, 9] { assert_eq!(steps(c.load_with(&p, &gone, &text, later(from + s))), Some(1), "{s} s"); }
            assert_eq!(steps(c.load_with(&p, &there(3), &text, later(from + 9))), Some(1), "it is back");
        }
        assert_eq!(steps(c.load_with(&p, &gone, &text, later(100))), Some(1));
        for s in [110, 111] { assert_eq!(steps(c.load_with(&p, &gone, &text, later(s))), None, "the file is gone: so is the board"); assert!(c.unread().is_empty()); }
        assert_eq!(steps(c.load_with(&p, &there(4), &text, later(112))), Some(1));
        assert_eq!(steps(c.load_with(&p, &gone, &text, later(113))), Some(1), "a new absence");
        assert!(c.unread().is_empty());

        // The first read after a start fails: no board to show, but not a project without one either.
        for stat_fails in [false, true] {
            let mut c = Cache::default();
            let stat = |_: &Path| if stat_fails { Err(Error::from(K::PermissionDenied)) } else { Ok(at(1)) };
            assert_eq!(steps(c.load_with(&p, &stat, &locked, now)), None);
            assert!(c.unread().contains("P") && c.why()["P"].starts_with(if stat_fails { "The project folder" } else { "BOARD.md is there" }), "stat fails: {stat_fails}");
            assert_eq!(steps(c.load_with(&p, &there(1), &text, now)), Some(1), "read at last");
            assert!(c.unread().is_empty() && c.why().is_empty());
            // With a copy a passing error says nothing, a link does.
            c.load_with(&p, &there(2), &locked, now); assert!(c.why().is_empty());
            let old = c.load_with(&p, &|_| Err(Error::other("a link leads to X")), &text, now)["P"].clone();
            assert!(old.steps.len() == 1 && c.why()["P"].starts_with("a link leads to X. ") && c.unread().is_empty());
            assert_eq!(old.errors, [c.why()["P"].clone()], "nothing starts from the old copy");
            // An error that passes doesn't take that back, only a read does, or the end of the file.
            for kind in [K::NotConnected, K::NotFound] { let b = c.load_with(&p, &|_| Err(Error::from(kind)), &text, now)["P"].clone(); assert_eq!(b.errors, [c.why()["P"].clone()], "{kind:?}"); }
            assert!(c.load_with(&p, &there(1), &text, now)["P"].errors.is_empty() && c.why().is_empty(), "the file itself is back");
            c.load_with(&p, &|_| Err(Error::other("a link leads to X")), &text, now); c.load_with(&p, &gone, &text, now); c.load_with(&p, &gone, &text, later(10)); assert!(c.why().is_empty(), "gone");
        }
        let mut c = Cache::default();
        c.load_with(&p, &there(1), &locked, now);
        c.load_with(&p, &gone, &text, now);
        assert!(c.unread().contains("P") && c.why().is_empty(), "gone at the first looks after a start: it may be back in a moment");
        c.load_with(&p, &gone, &text, later(10));
        assert!(c.unread().is_empty(), "deleted meanwhile");
        c.load_with(&p, &there(1), &locked, now);
        c.load_with(&none, &there(1), &locked, now);
        assert!(c.unread().is_empty(), "the project was removed");
    }

    #[test]
    fn a_project_folder_that_is_away_is_not_a_linked_board() {
        let base = std::env::temp_dir().join(format!("catz-board-away-{}", std::process::id())); let _ = std::fs::remove_dir_all(&base); std::fs::create_dir_all(&base).unwrap();
        let (far, real) = crate::git::tests::behind_far_link(&base);
        let says = |home: &Path| near(&home.join(REL_PATH)).unwrap_err();
        assert!(says(&far).to_string().starts_with("a link leads to "));
        std::fs::remove_dir_all(&real).unwrap();
        assert!(says(&far).kind() == std::io::ErrorKind::NotConnected && says(&far).get_ref().is_none(), "it passes, and takes no board away");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn note_lets_the_step_prompt_decide_who_marks_done() {
        let n = system_note();
        eprintln!("system_note bytes: {}", n.len());
        assert!(n.contains("The step's prompt says who marks it [x]") && n.contains("if it says the dashboard does, leave the heading alone"));
        // The can't-finish split rule and the `<state>`-free board format stay as they were.
        assert!(n.ends_with(UNFINISHED) && n.contains(FORMAT) && !n.contains("<state>"));
    }

    #[test]
    fn handing_off_a_step_repoints_the_steps_that_need_it() {
        // One write: the new stage, the repointed `Needs:` lines, the [x].
        let at = |s: &str| UNFINISHED.find(s).unwrap_or_else(|| panic!("missing: {s}"));
        let (write, add, repoint, tick) = (at("in ONE write to BOARD.md"), at("add what is left as a new step"), at("in every other step that isn't [x] yet, whose `Needs:` lists this step and which uses the unfinished part, put the new step's number in its place"), at("AND change this step's heading to [x]"));
        assert!(write < add && add < repoint && repoint < tick);
        at("Never mark [x] before the new stage and the changed `Needs:` lines are in the file.");
        // What the text asks for, on a board: step 1 handed off to 3. Step 2 starts too early with its old line, waits with the new one.
        let board = |needs: &str| parse(&format!("# Feature 4: F\n\n# Stage 1: A\n## [x] 1. a\nFiles: a.rs\n\n# Stage 2: Rest of a\n## [ ] 3. rest\nNeeds: 1\nFiles: a.rs\n\n# Stage 3: B\n## [ ] 2. b\nNeeds: {needs}\nFiles: b.rs\n"));
        for (needs, want) in [("1", TaskState::Ready), ("3", TaskState::Waiting), ("4.3", TaskState::Waiting)] {
            let b = board(needs);
            assert!(b.errors.is_empty(), "{:?}", b.errors);
            let t = b.tasks(|_| None);
            assert_eq!((t[&4003].state, t[&4002].state), (TaskState::Ready, want), "Needs: {needs}");
        }
    }

    #[test]
    fn format_says_a_check_line_is_a_command_not_prose() {
        assert!(FORMAT.contains("A `Check:` line is always run as a shell command") && FORMAT.contains("on a line that doesn't start with `Check:`"));
        // Why: prose there becomes the step's command; under another word it stays in the prompt.
        let b = parse("## [ ] 1. a\nCheck: the list scrolls\n## [ ] 2. b\nDone when: the list scrolls\n");
        assert_eq!((b.check_for(1), b.check_for(2), b.steps[1].body.as_str()), (Some("the list scrolls"), None, "Done when: the list scrolls"));
    }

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
        // A board already left as bare stage headings still offers Clear all (it shows when `staged`).
        assert!(parse("# Board: x\n\n# Stage 1: A\nnote\n").staged);
        assert_eq!(without_steps("# Board: x\r\n\r\n# Stage 1: A\r\n# Stage 2: B\r\nnote\r\n", false).unwrap(), "# Board: x\r\n");
    }

    #[test]
    fn clearing_done_steps_keeps_a_copy() {
        let root = std::env::temp_dir().join(format!("catz-cleared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, proj) = (root.join("kept"), root.join("My Game"));
        std::fs::create_dir_all(&proj).unwrap();
        let project = proj.to_string_lossy().into_owned();
        let raw = "# Board: x\r\nboard note\r\n\r\n# Feature 2: Fish\r\nfish note\r\n\r\n# Stage 1: A\r\n## [x] 1. one\r\nbody 1\r\n```\r\n# Stage 9: fenced\r\n```\r\n\r\n## [ ] 2. two\r\nbody 2\r\n\r\n# Stage 2: B\r\nstage note\r\n## [x] 3. three\r\nbody 3";
        std::fs::write(path_for(&project), raw).unwrap();
        let (n, file) = edit::clear_steps_to(&dir, &project, true).unwrap().unwrap();
        assert_eq!((n, &file), (2, &dir.join("My Game.md")));
        let d = local_today();
        let first = format!("# Cleared {}-{:02}-{:02} from {project}\n\n# Feature 2: Fish\nfish note\n\n# Stage 1: A\n## [x] 1. one\nbody 1\n```\n# Stage 9: fenced\n```\n\n# Stage 2: B\nstage note\n## [x] 3. three\nbody 3\n\n", d / 10_000, d / 100 % 100, d % 100);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), first);
        let left = std::fs::read_to_string(path_for(&project)).unwrap();
        assert_eq!(parse(&left).steps.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2002]);
        // Nothing finished left: neither file changes. Clear all then adds to the same file.
        assert_eq!(edit::clear_steps_to(&dir, &project, true).unwrap(), None);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), first);
        assert_eq!(edit::clear_steps_to(&dir, &project, false).unwrap().unwrap().0, 1);
        let all = std::fs::read_to_string(&file).unwrap();
        assert!(all.starts_with(&first) && all.ends_with("## [ ] 2. two\nbody 2\n\n"), "{all}");
        // No copy possible (the folder's name is taken by a file): the board stays as it was.
        std::fs::write(path_for(&project), raw).unwrap();
        std::fs::write(root.join("taken"), "").unwrap();
        assert!(edit::clear_steps_to(&root.join("taken"), &project, true).is_err());
        assert_eq!(std::fs::read_to_string(path_for(&project)).unwrap(), raw);
        let _ = std::fs::remove_dir_all(&root);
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
    fn a_finished_chat_whose_check_is_under_way_waits_on_nobody() {
        use {CheckPhase as P, TaskState as T};
        let at = |phase: P| StepCheck { phase, attempt: crate::gate::Attempt::new(None, None), retries: 0, command: String::new(), result: None, at: 0.0 };
        for p in [P::Queued, P::Running, P::Reviewing, P::Fixing, P::Retrying, P::Waiting] { assert!(check_pending(T::Check, Some(&at(p.clone()))), "{p:?}"); }
        // The reviewer stopped it for the user, its check is long passed (a stale gate), or it never had one: the user is wanted.
        for p in [P::Paused("the reviewer says: x".into()), P::Passed] { assert!(!check_pending(T::Check, Some(&at(p.clone()))), "{p:?}"); }
        assert!(!check_pending(T::Check, None));
        // Only a finished chat: a running, failed or limit-hit one is shown as it is, whatever its old gate says.
        for s in [T::Running, T::Failed, T::Paused, T::NeedsYou, T::Done] { assert!(!check_pending(s, Some(&at(P::Queued))), "{s:?}"); }
    }

    #[test]
    fn auto_decisions() { assert!(selftest()); }

    #[test]
    fn format_example_parses_as_stages() {
        // The example Claude is shown must itself be a valid staged board.
        let b = parse(&FORMAT[FORMAT.find("# Board:").unwrap()..]);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert!(b.staged);
        assert_eq!(b.stages.iter().map(|s| s.steps.clone()).collect::<Vec<_>>(), vec![vec![1001, 1002], vec![1003]]);
        assert_eq!((b.step_ref(1002), b.features.len(), b.next_feature()), ("1.2".to_string(), 1, 2));
    }

    const FEATURED: &str = "# Board: App\nNotes.\n\n## [x] 124. Old step\nArea: X\n\n# Stage 9: Old stage\n## [ ] 125. Older\nFiles: docs/\nArea: X\n\n\
# Feature 6: Themes\nTheme notes.\n\n# Stage 1: Base\n## [x] 1. Palette\nArea: X\n## [~] 2. Fonts\nFiles: src/theme.rs\nArea: X\n\n\
# feature 7 - Quick replies\nReply notes.\n## [ ] 1. Store\nNeeds: 6.2\nArea: X\n\n# Stage 2: UI\nUI notes.\n## [ ] 2. Buttons\nNeeds: 1, 0.124\nArea: X\n## [ ] 3. Phone\nNeeds: none\nFiles: src/phone/\nArea: X\n";

    #[test]
    fn features_number_steps_from_1_again() {
        let b = parse(FEATURED);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!(b.steps.iter().map(|s| s.id).collect::<Vec<_>>(), vec![124, 125, 6001, 6002, 7001, 7002, 7003]);
        assert_eq!(b.features.iter().map(|f| (f.num, f.title.as_str(), f.note.as_str())).collect::<Vec<_>>(), vec![(6, "Themes", "Theme notes."), (7, "Quick replies", "Reply notes.")]);
        // The intro stops at the first heading; stage notes stay with their stage, not the feature.
        assert_eq!(b.intro, "Board: App\nNotes.");
        assert_eq!(b.stages.iter().map(|s| (s.title.as_str(), s.feature, s.steps.clone())).collect::<Vec<_>>(),
            vec![("", None, vec![124]), ("Old stage", None, vec![125]), ("Base", Some(6), vec![6001, 6002]), ("", Some(7), vec![7001]), ("UI", Some(7), vec![7002, 7003])]);
        assert_eq!(b.stages[4].note, "UI notes.");
        assert!(b.staged);
        // Needs: a plain number is the same feature, 6.2 another feature, 0.124 an unheaded step.
        assert_eq!((b.needs(7001), b.needs(7002), b.needs(7003)), (vec![6002], vec![7001, 124], vec![]));
        assert_eq!((b.step(7001).unwrap().body.as_str(), b.step(7002).unwrap().body.as_str()), ("", ""));
        // Scheduling is the plain rule: stages in file order across features.
        let t = b.tasks(|_| None);
        assert_eq!([125, 6002, 7001, 7002, 7003].map(|i| t[&i].state), [TaskState::Ready, TaskState::Running, TaskState::Waiting, TaskState::Waiting, TaskState::Ready]);
        // Helpers: written ref, feature title, k/n, label, the reverse.
        assert_eq!([124, 6002, 7003].map(|i| b.step_ref(i)), ["124", "6.2", "7.3"]);
        assert_eq!((b.feature_title(7002), b.feature_title(124), b.feature_of(6001).map(|f| f.num)), (Some("Quick replies"), None, Some(6)));
        assert_eq!([124, 125, 6001, 7002, 7003, 9].map(|i| b.position(i)), [Some((1, 2)), Some((2, 2)), Some((1, 2)), Some((2, 3)), Some((3, 3)), None]);
        assert_eq!([7002, 124].map(|i| b.step_label(i)), ["Quick replies 2/3", "Step 124"]);
        for (r, ctx, want) in [("7.2", None, Some(7002)), ("124", None, Some(124)), ("2", Some(7), Some(7002)), ("0.124", Some(7), Some(124)), ("step 6.1", None, Some(6001)),
            ("#7.3.", Some(6), Some(7003)), ("2", None, None), ("7.9", None, None), ("8.1", None, None), ("x", None, None), ("7.", None, None), ("7.1000", None, None)] {
            assert_eq!(b.id_for_ref(r, ctx), want, "{r} {ctx:?}");
        }
        assert_eq!((b.next_feature(), b.next_step(Some(7)), b.next_step(Some(6)), b.next_step(None), b.next_step(Some(8))), (8, 4, 3, 126, 1));
        // An old board has no features: refs are the plain numbers, ids >= 1000 included.
        let old = parse("## [ ] 1. a\n## [ ] 1234. b\n");
        assert!(old.errors.is_empty() && old.features.is_empty());
        assert_eq!((old.step_ref(1234), old.id_for_ref("1234", None), old.step_label(1234), old.position(1234)), ("1234".to_string(), Some(1234), "Step 1234".to_string(), Some((2, 2))));
    }

    #[test]
    fn feature_headings_and_their_errors() {
        assert_eq!(parse_feature("# Feature 7: Quick replies"), Some((7, "Quick replies".to_string())));
        assert_eq!(parse_feature("# FEATURE 12"), Some((12, String::new())));
        assert_eq!(parse_feature("# Feature 3. Dots"), Some((3, "Dots".to_string())));
        for not in ["# Features of the app", "# Feature flags", "## Feature 2: x", "#Feature 2", "# Feat", "# Feature: x", "# Feature 7b"] { assert_eq!(parse_feature(not), None, "{not}"); }
        for bad in ["# Feature: x", "# Feature One", "# Feature 7b", "# Feature 0: x", "# Feature 99999999999: x", "# Feature 4294967: x"] {
            assert!(!parse(&format!("{bad}\n## [ ] 1. a\n")).errors.is_empty(), "{bad}");
        }
        for ok in ["# Features", "# Feature flags", "# Feature list for later", "# Feature 4294966: x"] { assert!(parse(&format!("{ok}\n## [ ] 1. a\n")).errors.is_empty(), "{ok}"); }
        // Duplicates are per feature: 1 in two features is fine, 1 twice in one feature or a feature heading twice is not.
        assert!(parse("# Feature 1: A\n## [ ] 1. a\n# Feature 2: B\n## [ ] 1. a\n").errors.is_empty());
        let e = parse("# Feature 1: A\n## [ ] 1. a\n## [ ] 1. b\n").errors;
        assert!(e.iter().any(|e| e.contains("Step 1.1 appears twice")), "{e:?}");
        assert!(parse("# Feature 1: A\n## [ ] 1. a\n# Feature 1: B\n## [ ] 2. b\n").errors.iter().any(|e| e.contains("Feature 1 appears twice")));
        // Numbers a feature can't hold, and unheaded numbers that would read as a feature's step.
        assert!(!parse("# Feature 1: A\n## [ ] 1000. a\n").errors.is_empty());
        assert!(!parse("# Feature 1: A\n## [ ] 0. a\n").errors.is_empty());
        assert!(parse("## [ ] 1002. a\n# Feature 1: A\n## [ ] 1. b\n").errors.iter().any(|e| e.contains("1000 or more")));
        // Needs errors name the written ref.
        for (bad, what) in [("# Feature 2: A\n## [ ] 1. a\nNeeds: 9\n", "Step 2.1 needs step 2.9, which isn't on the board"), ("# Feature 2: A\n## [ ] 1. a\nNeeds: 2.1\n", "Step 2.1 needs itself"),
            ("# Feature 2: A\n## [ ] 1. a\nNeeds: 3.1\n# Feature 3: B\n## [ ] 1. b\nNeeds: 2.1\n", "Steps 2.1, 3.1 wait on each other"), ("# Feature 2: A\n## [ ] 1. a\nNeeds: 1000\n", "can't be a step number")] {
            let e = parse(bad).errors;
            assert!(e.iter().any(|e| e.contains(what)), "{bad:?} {e:?}");
        }
        // A feature heading in a code block is text, and one hidden by a block never closed is an error.
        let b = parse("# Feature 1: A\n## [ ] 1. a\n```\n# Feature 2: B\n```\n## [ ] 2. b\n");
        assert!(b.errors.is_empty() && b.features.len() == 1 && b.step(1002).is_some(), "{:?}", b.errors);
        assert!(!parse("# Feature 1: A\n## [ ] 1. a\n```\n# Feature 2: B\n## [ ] 1. b\n").errors.is_empty());
        // A feature heading ends the stage above it: its first steps don't join the last stage of the feature before.
        let b = parse("# Stage 1: A\n## [ ] 1. a\n# Feature 1: F\n## [ ] 1. b\n## [ ] 2. c\n");
        assert_eq!(b.stages.iter().map(|s| s.steps.clone()).collect::<Vec<_>>(), vec![vec![1], vec![1001], vec![1002]]);
        assert!(!parse("# Feature 1: F\n## [ ] 1. b\n").staged);
    }

    #[test]
    fn edits_find_the_step_by_feature_and_number() {
        let out = with_status(FEATURED, 7001, Status::Working).unwrap();
        assert_eq!(out, FEATURED.replace("## [ ] 1. Store", "## [~] 1. Store"));
        let out = with_status(FEATURED, 6001, Status::Todo).unwrap();
        assert_eq!(out, FEATURED.replace("## [x] 1. Palette", "## [ ] 1. Palette"));
        assert!(with_status(FEATURED, 1, Status::Done).is_err() && with_status(FEATURED, 8001, Status::Done).is_err());
        assert_eq!(with_status(&FEATURED.replace('\n', "\r\n"), 7003, Status::Done).unwrap(), FEATURED.replace('\n', "\r\n").replace("## [ ] 3. Phone", "## [x] 3. Phone"));
        // Deleting the last step of a feature stops at the next feature heading.
        let out = without_step(FEATURED, 6002).unwrap();
        assert!(out.contains("## [x] 1. Palette\nArea: X\n# feature 7 - Quick replies\nReply notes.\n## [ ] 1. Store") && !out.contains("Fonts"), "{out}");
        let b = parse(&out);
        assert!(b.errors.iter().all(|e| e.contains("isn't on the board")), "7.1 still needs 6.2: {:?}", b.errors);
        assert_eq!(b.step(7001).map(|s| s.title.as_str()), Some("Store"));
        assert_eq!(without_step(FEATURED, 7002).unwrap(), FEATURED.replace("## [ ] 2. Buttons\nNeeds: 1, 0.124\nArea: X\n", ""));
        // Clearing done steps: Needs lines are written back as they read from their own feature, emptied features and stages go.
        let raw = "# Board: x\n\n## [x] 1. old\nArea: X\n\n# Feature 1: Done plan\nnotes 1\n# Stage 1: S\n## [x] 1. a\nArea: X\n\n\
# Feature 2: Open plan\nnotes 2\n# Stage 1: T\n## [x] 1. b\nArea: X\n## [ ] 2. c\nNeeds: 1, 1.1, 0.1, 3\nArea: X\n## [ ] 3. d\nArea: X\n";
        let out = without_steps(raw, true).unwrap();
        assert_eq!(out, "# Board: x\n\n# Feature 2: Open plan\nnotes 2\n# Stage 1: T\n## [ ] 2. c\nNeeds: 3\nArea: X\n## [ ] 3. d\nArea: X\n");
        let b = parse(&out);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!(b.needs(2002), vec![2003]);
        assert_eq!(without_steps(raw, false).unwrap(), "# Board: x\n");
        // A kept Needs line naming another feature keeps its dotted form.
        let raw = "# Feature 1: A\n## [x] 1. a\n## [ ] 2. b\n# Feature 2: B\n## [ ] 1. c\nNeeds: 1.1, 1.2\n";
        assert!(without_steps(raw, true).unwrap().contains("## [ ] 1. c\nNeeds: 1.2\n"));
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
    fn not_before_line_parses_and_leaves_the_prompt() {
        for (l, v) in [("Not-before: 2026-12-28", Some(Some(20261228))), ("**Not-before:** `2028-02-29`.", Some(Some(20280229))), ("not-BEFORE:2027-01-03", Some(Some(20270103))),
            ("Not-before: 2027-02-29", Some(None)), ("Not-before: 2026-13-01", Some(None)), ("Not-before: 2026-12-00", Some(None)), ("Not-before: Dec 28", Some(None)), ("Not-before: 2026-1-5", Some(None)), ("Not-before:", Some(None)),
            ("Not before 2026-12-28", None), ("A `Not-before: 2026-12-28` line", None)] {
            assert_eq!(parse::not_before_line(l), v, "{l:?}");
        }
        let b = parse("# Feature 1: A\n## [ ] 1. a\nDo it.\nNot-before: 2026-12-28\nArea: X\n## [ ] 2. b\nNot-before: 28/12/2026\nArea: X\n");
        assert_eq!((b.steps[0].not_before, b.steps[0].body.as_str()), (Some(20261228), "Do it."));
        assert_eq!(b.steps[1].not_before, None);
        assert!(b.errors.iter().any(|e| e.contains("Step 1.2 has a Not-before: date that can't be read")), "{:?}", b.errors);
        assert!(with_status(&b.raw, 1001, Status::Working).is_err(), "a bad date blocks the board like a bad Needs: id");
    }

    #[test]
    fn a_held_step_needs_the_users_ok() {
        let b = parse("## [ ] 1. a\nNot-before: 2099-01-01\nDo it.\nArea: X\n\n## [ ] 2. b\nHeld: needs the user's word\nNot-before: 2098-05-01\nArea: X\n\n## [ ] 3. c\nNot-before: 2026-12-28\nMeasure.\nArea: X\n\n## [x] 4. d\nNot-before: 2099-01-01\nDo it.\nArea: X\n\n## [ ] 5. e\nHeld: long ago\nArea: X\n");
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        assert_eq!([1, 2, 3, 4, 5].map(|id| b.needs_ok(id, 20261222)), [true, true, false, false, false]);
    }

    #[test]
    fn a_step_the_board_stopped_on_without_a_chat_is_not_shown_running() {
        use {CheckPhase as P, TaskState as T};
        let at = |phase| StepCheck { phase, attempt: crate::gate::Attempt::new(None, None), retries: 1, command: String::new(), result: None, at: 0.0 };
        let paused = at(P::Paused("the retry could not be started".into()));
        let task = |state, s: Option<&str>| Task { state, session: s.map(str::to_string) };
        assert_eq!(shown_state(&task(T::Running, None), Some(&paused)), T::Check);
        // A chat is on it, nothing stopped it, or it isn't running at all: as it is.
        assert_eq!(shown_state(&task(T::Running, Some("s")), Some(&paused)), T::Running);
        assert_eq!((shown_state(&task(T::Running, None), None), shown_state(&task(T::Running, None), Some(&at(P::Queued)))), (T::Running, T::Running));
        assert_eq!(shown_state(&task(T::Done, None), Some(&paused)), T::Done);
    }

    #[test]
    fn a_step_waits_for_its_not_before_date() {
        // 2 is dated and earlier on the board than 3, which shares its file; 4 needs 2; 5 has no Files: line in the stage after.
        let raw = "# Stage 1: A\n## [ ] 1. a\nFiles: src/a.rs\n## [ ] 2. b\nNot-before: 2026-12-28\nFiles: src/b.rs\n## [ ] 3. c\nFiles: src/b.rs\n## [ ] 4. d\nNeeds: 2\nFiles: src/d.rs\n# Stage 2: B\n## [ ] 5. e\n## [ ] 6. f\nFiles: src/f.rs\n";
        let b = parse(raw);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        let st = |today: u32| { let t = b.tasks_on(|_| None, today); [1, 2, 3, 4, 5, 6].map(|i| t[&i].state) };
        use TaskState::{Ready as R, Waiting as W};
        // Before the day: 2 waits and holds no files (3 goes), 4 waits with it, 5 keeps the stage rule, 6 goes.
        assert_eq!(st(20261227), [R, W, R, W, W, R]);
        assert_eq!(b.held_until(2, 20261227), Some(20261228));
        // From 00:00 of that day: 2 is ready, and the earlier of 2 and 3 (sharing src/b.rs) goes first.
        assert_eq!(st(20261228), [R, R, W, W, W, R]);
        assert_eq!(b.held_until(2, 20261228), None);
        // A started or finished step isn't held by its date; its stage isn't done until it is.
        let done = parse(&with_status(&with_status(&with_status(raw, 1, Status::Done).unwrap(), 3, Status::Done).unwrap(), 4, Status::Done).unwrap());
        assert!(!done.stage_done(0));
        let working = parse(&with_status(raw, 2, Status::Working).unwrap());
        assert_eq!(working.held_until(2, 20261227), None);
        assert_eq!(date_text(20261228, 20261218), "Dec 28");
        assert_eq!(date_text(20270103, 20261218), "Jan 3 2027");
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
        for bad in ["Files: `src/board.rs` (parse, `needs`), `src/backend.rs` (plan prompts).", "Files: Not `ui.rs`", "Files: `look.rs` if needed", "Files: a.rs and b.rs", "Files:", "Files: a.rs,, b.rs", "Files: C:x.rs", "Files: CD:/x.rs", "Files: a:/b:/x.rs", "Files: C:/x.rs if needed", "Files: .", "Files: TBD", "Files: all", "Files: docs, src/a.rs"] {
            assert_eq!(f(bad), Some(None), "{bad}");
        }
        assert_eq!(f("The files: a.rs"), None);
        // A file outside the project, by its drive path.
        assert_eq!(f("Files: src/a.rs, `D:\\Tools\\Notes.md`, e:/shared/"), v(&["src/a.rs", "d:/tools/notes.md", "e:/shared"]));
        // The line stays in the prompt; the first Files line decides.
        let b = parse("## [ ] 1. a\nDo it.\nFiles: src/a.rs\nFiles: src/b.rs\n## [ ] 2. b\nFiles: `x.rs` if needed\n## [ ] 3. c\n");
        assert_eq!((b.steps[0].files.clone(), b.steps[0].body.as_str()), (Some(vec!["src/a.rs".to_string()]), "Do it.\nFiles: src/a.rs\nFiles: src/b.rs"));
        assert_eq!((b.steps[1].files.clone(), b.steps[2].files.clone()), (None, None));
    }

    #[test]
    fn drive_paths_hold_only_their_files() {
        let raw = "## [~] 1. a\nFiles: D:/tools/notes.md, C:/demo/app/src/a.rs\n## [ ] 2. b\nFiles: d:/tools/\n## [ ] 3. c\nFiles: src/a.rs\n## [ ] 4. d\nFiles: src/b.rs\n";
        let b = parse_in(raw, "C:\\Demo\\App");
        assert_eq!(b.steps[0].files, Some(vec!["d:/tools/notes.md".to_string(), "src/a.rs".to_string()]), "the project's own files as relative paths");
        let t = b.tasks(|_| None);
        assert_eq!([2, 3, 4].map(|i| t[&i].state), [TaskState::Waiting, TaskState::Waiting, TaskState::Ready]);
        // The whole project is every file; a sibling folder whose name starts the same is outside.
        let b = parse_in("## [ ] 1. a\nFiles: C:/demo/app/\n## [ ] 2. b\nFiles: C:/demo/app2/x.rs\n", "C:/demo/app/");
        assert_eq!((b.steps[0].files.clone(), b.steps[1].files.clone()), (None, Some(vec!["c:/demo/app2/x.rs".to_string()])));
        // So is a folder the project lies in, and a pattern that reaches into it.
        for (f, all) in [("C:/demo/", true), ("C:/", true), ("C:/demo/*", true), ("C:/demo/app*/src/a.rs", true), ("C:/demo/other/*", false), ("D:/*", false), ("C:/demo/app/*.rs", false)] {
            assert_eq!(parse_in(&format!("## [ ] 1. a\nFiles: {f}\n"), "C:/demo/app").steps[0].files.is_none(), all, "{f}");
        }
    }

    #[test]
    fn file_overlap() {
        for (a, b, want) in [("src/ui.rs", "src/ui.rs", true), ("src", "src/ui.rs", true), ("src/ui", "src/ui.rs", false), ("src/ui.rs", "src/ui.rs.bak", false),
            ("src/phone.*", "src/phone.rs", true), ("src/phone.*", "src/phone.html", true), ("src/phone.*", "src/home.rs", false), ("src/phone.*", "src", true),
            ("*.rs", "src", true), ("assets/*", "src", false), ("src/*/tests", "src/a/tests/x.rs", true), ("src/*", "src/a/b.rs", true),
            ("src/h*", "src/p*", false), ("src/*", "src/a*", true), ("*.rs", "src/a.md", false), ("*.rs", "src/a.rs", true),
            ("ui.rs", "src/ui.rs", true), ("ui.rs", "src/look.rs", false), ("phone.*", "src/phone.rs", true), ("phone.*", "src/home.rs", false), ("ui.rs", "look.rs", false),
            // A bare name is a file of that name, not every file a listed folder might hold (user, 2026-12-21: `README.md` held `server/src/`).
            ("ui.rs", "src", false), ("readme.md", "server/src", false), ("phone.*", "src", false), ("cargo.toml", "server/cargo.toml", true), ("ui.rs", "src/*", true), ("ui.rs", "ui.rs", true)] {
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
