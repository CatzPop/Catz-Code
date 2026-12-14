use super::*;

/// `## [x] 12. Title` -> (status, id, title). None if the line isn't a step heading at all;
/// Some(Err) if it starts like one ("## [") but is malformed.
pub(super) fn parse_heading(line: &str) -> Option<Result<(Status, u32, String), String>> {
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
pub(super) fn parse_stage(line: &str) -> Option<String> {
    let head = line.get(..7)?;
    if !head.eq_ignore_ascii_case("# stage") { return None; }
    let rest = line[7..].trim_start();
    if !(rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_digit() || c == ':')) { return None; }
    Some(rest.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['.', ')', ':', '-', ' ']).trim().to_string())
}

/// `# Stage One` / `# Stage - X`: starts like a stage heading but isn't one parse_stage accepts. Other words (`# Stage fright`) stay text.
pub(super) fn stage_error(line: &str) -> Option<String> {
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
pub(super) fn agent_line(line: &str) -> Option<String> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..6)?;
    if !head.eq_ignore_ascii_case("agent:") { return None; }
    let name = l[6..].trim().trim_start_matches(['*', '_']).trim().trim_matches(['`', '*', '_', '"']).trim();
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))).then(|| name.to_string())
}

/// `Needs: 3, 5` (also `**Needs:** #3 and #5`, `Needs: none`) -> the ids. A line that has anything else after `Needs:` isn't a Needs line.
pub(super) fn needs_line(line: &str) -> Option<Vec<u32>> {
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
pub(super) fn effort_line(line: &str) -> Option<Option<String>> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..7)?;
    if !head.eq_ignore_ascii_case("effort:") { return None; }
    let rest = l[7..].trim().trim_start_matches(['*', '_']).trim().trim_matches(['.', '*', '_', '`']).trim();
    if rest.is_empty() || rest.split_whitespace().count() != 1 { return None; }
    let v = rest.to_ascii_lowercase();
    Some(["low", "medium", "high", "xhigh"].contains(&v.as_str()).then_some(v))
}

/// `Checks: shared` in the board's notes: the steps' checks take turns, and one run stands for every step waiting with the same command.
pub(super) fn shared_line(line: &str) -> bool {
    let l = line.trim().trim_start_matches(['*', '_']);
    l.get(..7).is_some_and(|h| h.eq_ignore_ascii_case("checks:")) && l[7..].trim_start_matches(['*', '_']).trim().trim_matches('`').trim().eq_ignore_ascii_case("shared")
}

/// `Check-timeout: 25m` (also `25`, `25 min`, `1h`) in the board's notes: how long one check may run, in seconds (1 minute to 3 hours).
/// None = not such a line, or a time that can't be read.
pub(super) fn timeout_line(line: &str) -> Option<u32> {
    let l = line.trim().trim_start_matches(['*', '_']);
    if !l.get(..14)?.eq_ignore_ascii_case("check-timeout:") { return None; }
    let rest = l[14..].trim_start_matches(['*', '_']).trim().trim_matches('`').trim().to_ascii_lowercase();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: u32 = digits.parse().ok()?;
    let mins = match rest[digits.len()..].trim() { "" | "m" | "min" | "mins" | "minute" | "minutes" => n, "h" | "hour" | "hours" => n.checked_mul(60)?, _ => return None };
    (1..=180).contains(&mins).then_some(mins * 60)
}

/// `Check: cargo check && cargo test` (also `**Check:**`, the command in backticks). None = not a Check line or nothing after it.
pub(super) fn check_line(line: &str) -> Option<String> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..6)?;
    if !head.eq_ignore_ascii_case("check:") { return None; }
    let rest = l[6..].trim_start_matches(['*', '_']).trim();
    let rest = rest.strip_prefix('`').and_then(|r| r.strip_suffix('`')).filter(|r| !r.contains('`')).unwrap_or(rest).trim();
    (!rest.is_empty()).then(|| rest.to_string())
}

/// `Worktree: yes` (also `**Worktree:** yes`). None = not a Worktree line; Some(true) for yes/true, Some(false) for anything else.
pub(super) fn worktree_line(line: &str) -> Option<bool> {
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
pub(super) fn glob(p: &[u8], s: &[u8], prefix: bool) -> bool {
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

pub(super) fn overlap_at(a: &str, b: &str) -> bool {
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
pub(super) fn overlap(x: Option<&[String]>, y: Option<&[String]>) -> Option<String> {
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
pub(super) fn area_line(line: &str) -> Option<String> {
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
    b.shared_checks = intro.iter().any(|l| shared_line(l));
    b.check_timeout = intro.iter().find_map(|l| timeout_line(l));
    b.intro = intro.iter().map(|l| l.strip_prefix("# ").unwrap_or(l)).collect::<Vec<_>>().join("\n").trim().to_string();
    b
}

/// `Needs:` errors: a step that isn't on the board, a step that needs itself, steps that wait on each other (counting the default
/// stage rule, so a step can't need one of a later stage that in turn waits on every earlier stage).
pub(super) fn check_needs(b: &mut Board) {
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
pub(super) fn fence_after(line: &str, fenced: bool) -> bool {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 || !t.starts_with("```") { return fenced; }
    let rest = t.trim_start_matches('`');
    if fenced { !rest.trim().is_empty() } else { !rest.contains('`') }
}
