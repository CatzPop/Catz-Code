// Per-project task board: `<project>/BOARD.md`, a plain markdown file that both you (from the
// dashboard) and any Claude session (with ordinary file tools) read and edit.
//
//   # Board: optional plan title / notes
//   ## [ ] 1. Title of the step
//   The full prompt a fresh session needs for this step.
//   ## [~] 2. In progress      ## [x] 3. Done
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    /// Text above the first step (plan title and notes), without the leading "# ".
    pub intro: String,
    pub steps: Vec<Step>,
    /// Why the file can't be trusted for writes (bad step heading, duplicate number). Empty = fine.
    pub errors: Vec<String>,
    pub raw: String,
}

impl Board {
    pub fn done(&self) -> usize { self.steps.iter().filter(|s| s.status == Status::Done).count() }
    pub fn next_todo(&self) -> Option<&Step> { self.steps.iter().find(|s| s.status == Status::Todo) }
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

pub fn parse(raw: &str) -> Board {
    let mut b = Board { raw: raw.to_string(), ..Default::default() };
    let mut intro: Vec<&str> = vec![];
    let mut cur: Option<(Step, Vec<&str>)> = None;
    let flush = |cur: &mut Option<(Step, Vec<&str>)>, b: &mut Board| if let Some((mut s, body)) = cur.take() { s.body = body.join("\n").trim().to_string(); b.steps.push(s); };
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        match parse_heading(line) {
            Some(Ok((status, id, title))) => {
                flush(&mut cur, &mut b);
                if b.steps.iter().any(|s| s.id == id) { b.errors.push(format!("Step {id} appears twice")); }
                cur = Some((Step { id, status, title, body: String::new() }, vec![]));
            }
            Some(Err(e)) => { b.errors.push(e); if let Some((_, body)) = cur.as_mut() { body.push(line); } else { intro.push(line); } }
            None => if let Some((_, body)) = cur.as_mut() { body.push(line); } else { intro.push(line); },
        }
    }
    flush(&mut cur, &mut b);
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
}
