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

/// `# Feature 7: Quick replies` / `# Feature 7` -> (7, title). The number is required (feature numbers are fixed, like step numbers).
/// `# Features` and `# Feature flags` stay text; `# Feature: x`, `# Feature One`, `# Feature 7b` are `feature_error`s.
pub(super) fn parse_feature(line: &str) -> Option<(u32, String)> {
    let head = line.get(..9)?;
    if !head.eq_ignore_ascii_case("# feature") { return None; }
    let rest = &line[9..];
    if !rest.starts_with(char::is_whitespace) { return None; }
    let rest = rest.trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n = digits.parse::<u32>().ok()?;
    let after = &rest[digits.len()..];
    if !(after.is_empty() || after.starts_with(['.', ')', ':', '-', ' ', '\t'])) { return None; }
    Some((n, after.trim_start_matches(['.', ')', ':', '-', ' ', '\t']).trim().to_string()))
}

/// Starts like a feature heading but isn't one `parse_feature` accepts (no number, a number word, `7b`, a number too big). Other words stay text.
pub(super) fn feature_error(line: &str) -> Option<String> {
    let head = line.get(..9)?;
    if !head.eq_ignore_ascii_case("# feature") || parse_feature(line).is_some() { return None; }
    let rest = &line[9..];
    let spaced = rest.starts_with(char::is_whitespace);
    let rest = rest.trim_start();
    let first = rest.chars().next()?;
    if !spaced && !first.is_ascii_punctuation() { return None; }
    let word: String = rest.chars().take_while(|c| c.is_alphabetic()).collect::<String>().to_ascii_lowercase();
    const NUMS: [&str; 10] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
    (first.is_ascii_punctuation() || first.is_ascii_digit() || NUMS.contains(&word.as_str())).then(|| format!("Bad feature heading (write `# Feature 7: Title`): {line}"))
}

/// The internal id of step `n` under `# Feature f` (`f * 1000 + n`), or of an unheaded step `n` (feature None: `n` itself).
/// None when it can't be one: a feature number of 0 or too big, a step number of 0 or over 999 inside a feature.
pub fn step_id(feature: Option<u32>, n: u32) -> Option<u32> {
    match feature {
        None => Some(n),
        Some(f) => (f >= 1 && (1..1000).contains(&n)).then(|| f.checked_mul(1000)?.checked_add(n)).flatten(),
    }
}

/// One item of a `Needs:` line as written: (None, 2) = step 2 of the step's own feature (or an unheaded step, from an unheaded step);
/// (Some(6), 2) = `6.2`, step 2 of feature 6; (Some(0), 124) = `0.124`, the unheaded step 124.
pub(super) type NeedRef = (Option<u32>, u32);

/// A `Needs:` item -> the step id it names, seen from a step under feature `cur` (None = unheaded). None = it can't name a step.
pub(super) fn need_id(cur: Option<u32>, r: NeedRef) -> Option<u32> {
    match r {
        (None, n) => step_id(cur, n),
        (Some(0), n) => Some(n),
        (Some(f), n) => step_id(Some(f), n),
    }
}

/// Step `id` as a `Needs:` item written under feature `cur`: "2" in its own feature, "6.2" for another feature, "124" for an unheaded step
/// from an unheaded one, "0.124" from a feature. `featured` = the board has feature headings (else every id is a plain number).
pub(super) fn need_text(featured: bool, cur: Option<u32>, id: u32) -> String {
    if !featured { return id.to_string(); }
    match (id / 1000, cur) {
        (0, None) => id.to_string(),
        (0, Some(_)) => format!("0.{id}"),
        (f, Some(c)) if f == c => (id % 1000).to_string(),
        (f, _) => format!("{f}.{}", id % 1000),
    }
}

/// `Agent: name` (also `**Agent:** name`, `` `name` ``) -> the agent name. Names are letters, digits, `-`, `_`, `:`, `.`.
pub(super) fn agent_line(line: &str) -> Option<String> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..6)?;
    if !head.eq_ignore_ascii_case("agent:") { return None; }
    let name = l[6..].trim().trim_start_matches(['*', '_']).trim().trim_matches(['`', '*', '_', '"']).trim();
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))).then(|| name.to_string())
}

/// `Needs: 3, 6.2` (also `**Needs:** #3 and #5`, `Needs: none`) -> the items as written (see `NeedRef`). A line that has anything else
/// after `Needs:` isn't a Needs line.
pub(super) fn needs_line(line: &str) -> Option<Vec<NeedRef>> {
    let l = line.trim().trim_start_matches(['*', '_']);
    let head = l.get(..6)?;
    if !head.eq_ignore_ascii_case("needs:") { return None; }
    let rest = l[6..].trim().trim_start_matches(['*', '_']).trim().trim_end_matches(['.', '*', '_']);
    if rest.eq_ignore_ascii_case("none") || rest == "-" { return Some(vec![]); }
    let toks: Vec<&str> = rest.split(|c: char| c == ',' || c == '&' || c.is_whitespace()).filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("and")).collect();
    if toks.is_empty() { return None; }
    let mut out = vec![];
    for t in toks {
        let t = t.trim_start_matches('#');
        let r = match t.split_once('.') { Some((f, n)) => (Some(f.parse::<u32>().ok()?), n.parse::<u32>().ok()?), None => (None, t.parse::<u32>().ok()?) };
        if !out.contains(&r) { out.push(r); }
    }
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

/// `Clean-links: local/engine, node_modules` (also bold, items in backticks) in the board's notes: folders git ignores that a check on the clean copy
/// needs (`worktree::clean_copy`). None = not such a line, or an item that isn't a plain folder in the project (`plain_folder`).
pub(super) fn clean_links_line(line: &str) -> Option<Vec<String>> {
    let l = line.trim().trim_start_matches(['*', '_']);
    if !l.get(..12)?.eq_ignore_ascii_case("clean-links:") { return None; }
    let mut out: Vec<String> = vec![];
    for t in l[12..].trim_start_matches(['*', '_']).trim().split(',') {
        let t = t.trim().trim_matches('`').replace('\\', "/");
        let t = t.trim_start_matches("./").trim_end_matches('/').to_string();
        if !plain_folder(&t) { return None; }
        if !out.iter().any(|o| o.eq_ignore_ascii_case(&t)) { out.push(t); }
    }
    Some(out)
}
/// A folder below the project folder, written plainly: no drive, no way up, no wildcard, and nothing of git's or the dashboard's own.
pub fn plain_folder(p: &str) -> bool {
    p.split('/').all(|c| !c.is_empty() && !c.starts_with(' ') && !c.ends_with(['.', ' ']) && !c.eq_ignore_ascii_case(".git") && !c.eq_ignore_ascii_case(".worktrees"))
        && !p.contains(|c: char| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\\'))
}

/// `Context-cap: 200k` (also `1m`, backticks, bold) in the board's notes: how much context one step should fit in, in tokens. `off` (also `none`, `0`) = Some(0).
/// None = not such a line, or a size that can't be read.
pub(super) fn context_cap_line(line: &str) -> Option<u64> {
    let l = line.trim().trim_start_matches(['*', '_']);
    if !l.get(..12)?.eq_ignore_ascii_case("context-cap:") { return None; }
    let rest = l[12..].trim_start_matches(['*', '_']).trim().trim_matches(['`', '.']).trim().to_ascii_lowercase();
    if ["off", "none", "0"].contains(&rest.as_str()) { return Some(0); }
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: u64 = digits.parse().ok().filter(|n| *n > 0)?;
    match rest[digits.len()..].trim() { "k" => n.checked_mul(1_000), "m" => n.checked_mul(1_000_000), _ => None }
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

/// `Not-before: 2026-12-28` (also `**Not-before:**`, the date in backticks, a `.` at the end). None = not such a line;
/// Some(None) = a date that can't be read (not YYYY-MM-DD, or no such day); Some(Some(yyyymmdd)).
pub(super) fn not_before_line(line: &str) -> Option<Option<u32>> {
    let l = line.trim().trim_start_matches(['*', '_']);
    if !l.get(..11)?.eq_ignore_ascii_case("not-before:") { return None; }
    let v = l[11..].trim().trim_start_matches(['*', '_']).trim().trim_matches(['.', '*', '_', '`']).trim();
    let p: Vec<&str> = v.split('-').collect();
    let num = |s: &str, n: usize| (s.len() == n && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse::<u32>().ok()).flatten();
    let date = match p[..] { [y, m, d] => num(y, 4).zip(num(m, 2)).zip(num(d, 2)).map(|((y, m), d)| (y, m, d)), _ => None };
    Some(date.filter(|&(y, m, d)| {
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let days = match m { 1 | 3 | 5 | 7 | 8 | 10 | 12 => 31, 4 | 6 | 9 | 11 => 30, 2 => if leap { 29 } else { 28 }, _ => 0 };
        y >= 1 && (1..=days).contains(&d)
    }).map(|(y, m, d)| y * 10_000 + m * 100 + d))
}

/// `Files: src/board.rs, assets/, src/phone.*` (also `**Files:**`, items in backticks, a `.` at the end, `Files: none`). None = not a Files line;
/// Some(None) = a Files line that isn't only paths separated by commas (words, brackets, spaces inside an item: "`ui.rs` if needed",
/// "Not `look.rs`"), so nothing on it can be trusted. A file outside the project is a full `X:/` path. Paths come out lower case with `/`, without `./` in front or `/` at the end.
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
        // The one `:` a path can have is its drive's (`D:/notes.md`).
        let b = t.as_bytes();
        let tail = if b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\') { &t[2..] } else { t };
        // A path has a `/`, `.` or `*` in it: a lone word ("TBD", "all", "docs") isn't trusted.
        if t.is_empty() || !tail.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '/' | '\\' | '*' | '+')) || !t.contains(['/', '\\', '.', '*']) { return Some(None); }
        let mut p = t.replace('\\', "/").to_ascii_lowercase();
        while let Some(x) = p.strip_prefix("./") { p = x.to_string(); }
        let p = p.trim_end_matches('/').to_string();
        if p.is_empty() || p == "." { return Some(None); }
        if !out.contains(&p) { out.push(p); }
    }
    Some(Some(out))
}

/// `parse` for the board of `project`: a `Files:` path written in full (`X:/...`) that lies in the project becomes relative like the others,
/// so it meets them. The project folder itself, or one it lies in (`C:/`, `C:/demo/*`), is every file: the list counts as unknown.
pub fn parse_in(raw: &str, project: &str) -> Board {
    let mut b = parse(raw);
    let root = project.replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
    if root.is_empty() { return b; }
    for s in &mut b.steps {
        let Some(files) = &mut s.files else { continue };
        for f in files.iter_mut() { if let Some(r) = f.strip_prefix(root.as_str()).and_then(|r| r.strip_prefix('/')) { *f = r.to_string(); } }
        let inside = format!("{root}/");
        if files.iter().any(|f| f.as_bytes().get(1) == Some(&b':') && (overlap_at(f, &root) || (f.contains('*') && glob(f.as_bytes(), inside.as_bytes(), true)))) { s.files = None; }
    }
    b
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
/// is that name in any folder: it meets a path or pattern naming such a file, not a folder that might hold one (else a root `README.md`
/// holds every step listing a folder). Two patterns are compared by the text before their first `*` (may say yes when they don't really meet: safe side).
pub(crate) fn paths_overlap(a: &str, b: &str) -> bool {
    let anywhere = |x: &str, y: &str| !x.contains('/') && x.contains(['.', '*']) && { let p = format!("*/{x}"); if y.contains('*') { overlap_at(&p, y) } else { glob(p.as_bytes(), y.as_bytes(), false) } };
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
    // (The project's own are read before the user said that they trust the folder: not through a link to another PC.)
    let own = dirs[0].clone();
    let away = |p: &Path| p.starts_with(&own) && crate::trust::link_out(p, Path::new(project)).is_some();
    if away(&dirs[0]) { dirs.clear(); }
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
        let text = if away(&p) { String::new() } else { std::fs::read_to_string(&p).unwrap_or_default() };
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
    // The step being read, the feature it is under, its text lines.
    let mut cur: Option<(Step, Option<u32>, Vec<&str>)> = None;
    // Steps before the first stage or feature heading (all of them in a file without either), then the stages with their note lines
    // (a step under a feature heading but no stage heading of that feature is a stage by itself, like the lead ones).
    let mut lead: Vec<u32> = vec![];
    let mut stages: Vec<(Stage, Vec<&str>)> = vec![];
    // The feature the lines are under, its note lines, and whether a stage heading of it (or of the unheaded part) is open.
    let mut feature: Option<u32> = None;
    let mut feature_notes: Vec<Vec<&str>> = vec![];
    let mut stage_open = false;
    let mut headed = false; // a `# Stage` heading was seen
    let mut big_unheaded: Vec<u32> = vec![]; // unheaded steps numbered 1000 or more
    let mut fenced = false;
    let flush = |cur: &mut Option<(Step, Option<u32>, Vec<&str>)>, b: &mut Board| if let Some((mut s, feat, mut body)) = cur.take() {
        // `Needs: 3, 6.2` anywhere in the text: the steps that must be done first (a plain number is a step of the same feature).
        if let Some((i, n)) = body.iter().enumerate().find_map(|(i, l)| needs_line(l).map(|n| (i, n))) {
            let mut ids = vec![];
            for r in n {
                match need_id(feat, r) {
                    Some(id) => if !ids.contains(&id) { ids.push(id) },
                    None => b.errors.push(format!("Step {} needs {}, which can't be a step number", need_text(feat.is_some() || !b.features.is_empty(), None, s.id), match r { (Some(f), n) => format!("{f}.{n}"), (None, n) => n.to_string() })),
                }
            }
            s.needs = Some(ids); body.remove(i);
        }
        // `Effort: high` anywhere in the text: the effort its chat starts with (left out of the prompt).
        if let Some((i, e)) = body.iter().enumerate().find_map(|(i, l)| effort_line(l).map(|e| (i, e))) { s.effort = e; body.remove(i); }
        // `Check: <command>` and `Worktree: yes` anywhere in the text (left out of the prompt).
        if let Some((i, c)) = body.iter().enumerate().find_map(|(i, l)| check_line(l).map(|c| (i, c))) { s.check = Some(c); body.remove(i); }
        if let Some((i, w)) = body.iter().enumerate().find_map(|(i, l)| worktree_line(l).map(|w| (i, w))) { s.worktree = w; body.remove(i); }
        // `Not-before: 2026-12-28` anywhere in the text: the step doesn't start before that day (left out of the prompt).
        if let Some((i, d)) = body.iter().enumerate().find_map(|(i, l)| not_before_line(l).map(|d| (i, d))) {
            match d { Some(d) => s.not_before = Some(d), None => b.errors.push(format!("Step {} has a Not-before: date that can't be read (write YYYY-MM-DD): {}", need_text(feat.is_some() || !b.features.is_empty(), None, s.id), body[i].trim())) }
            body.remove(i);
        }
        // `Agent: <name>` as the first written line of a step suggests the agent its chat runs as.
        if let Some(i) = body.iter().position(|l| !l.trim().is_empty()) { if let Some(a) = agent_line(body[i]) { s.agent = Some(a); body.remove(i); } }
        // `Area: <name>` as the last written line files the step's chat under that area.
        if let Some(i) = body.iter().rposition(|l| !l.trim().is_empty()) { if let Some(a) = area_line(body[i]) { s.area = Some(a); body.remove(i); } }
        if s.area.is_none() && s.status != Status::Done { b.no_area.push(s.id); }
        // The first `Files:` line decides (it stays in the prompt: the chat should see it too).
        s.files = body.iter().find_map(|l| files_line(l)).flatten();
        s.body = body.join("\n").trim().to_string(); b.steps.push(s);
    };
    let mut hidden_stage = false; // a stage or feature heading inside a code block: an error if that block is never closed
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        fenced = fence_after(line, fenced);
        if fenced && (parse_stage(line).is_some() || parse_feature(line).is_some()) { hidden_stage = true; }
        if !fenced {
            if let Some(title) = parse_stage(line) {
                flush(&mut cur, &mut b);
                stages.push((Stage { title, feature, ..Default::default() }, vec![]));
                stage_open = true;
                headed = true;
                continue;
            }
            if let Some((num, title)) = parse_feature(line) {
                flush(&mut cur, &mut b);
                if step_id(Some(num), 999).is_none() { b.errors.push(format!("Feature numbers go from 1 to 4294966: {line}")); }
                if b.features.iter().any(|f| f.num == num) { b.errors.push(format!("Feature {num} appears twice")); }
                b.features.push(Feature { num, title, note: String::new() });
                feature_notes.push(vec![]);
                feature = Some(num);
                stage_open = false;
                continue;
            }
            if let Some(e) = stage_error(line).or_else(|| feature_error(line)) { b.errors.push(e); }
        }
        match parse_heading(line) {
            Some(Ok((status, n, title))) => {
                flush(&mut cur, &mut b);
                let id = match step_id(feature, n) {
                    Some(id) => id,
                    None => { b.errors.push(format!("Step numbers inside a feature go from 1 to 999: {line}")); n }
                };
                if feature.is_none() && id >= 1000 { big_unheaded.push(id); }
                if b.steps.iter().any(|s| s.id == id) { b.errors.push(format!("Step {} appears twice", need_text(feature.is_some(), None, id))); }
                if !stage_open && feature.is_some() { stages.push((Stage { feature, ..Default::default() }, vec![])); }
                match stages.last_mut() { Some((s, _)) if stage_open || feature.is_some() => s.steps.push(id), _ => lead.push(id) }
                cur = Some((Step { id, status, title, body: String::new(), agent: None, area: None, needs: None, effort: None, check: None, worktree: false, not_before: None, files: None }, feature, vec![]));
            }
            other => {
                if let Some(Err(e)) = other { b.errors.push(e); }
                // A line outside every step is board intro, the note under a stage heading, or the note under a feature heading.
                if let Some((_, _, body)) = cur.as_mut() { body.push(line); }
                else if let (true, Some((_, note))) = (stage_open, stages.last_mut()) { note.push(line); }
                else if let Some(note) = feature_notes.last_mut() { note.push(line); }
                else { intro.push(line); }
            }
        }
    }
    flush(&mut cur, &mut b);
    if fenced && hidden_stage { b.errors.push("A ``` code block is never closed, so the stage or feature headings after it are hidden".into()); }
    for (f, note) in b.features.iter_mut().zip(feature_notes) { f.note = note.join("\n").trim().to_string(); }
    // Above the feature headings a step keeps its plain number; 1000 and up would read as a feature's step.
    if !b.features.is_empty() { for id in big_unheaded { b.errors.push(format!("Step {id} is above the feature headings and numbered 1000 or more: give it a number under 1000 or move it into a feature")); } }
    b.staged = headed;
    b.stages = lead.into_iter().map(|id| Stage { steps: vec![id], ..Default::default() })
        .chain(stages.into_iter().filter(|(s, _)| !s.steps.is_empty()).map(|(mut s, note)| { s.note = note.join("\n").trim().to_string(); s })).collect();
    check_needs(&mut b);
    b.check = intro.iter().find_map(|l| check_line(l));
    b.shared_checks = intro.iter().any(|l| shared_line(l));
    b.check_timeout = intro.iter().find_map(|l| timeout_line(l));
    b.clean_links = intro.iter().find_map(|l| clean_links_line(l)).unwrap_or_default();
    b.context_cap = intro.iter().find_map(|l| context_cap_line(l));
    b.intro = intro.iter().map(|l| l.strip_prefix("# ").unwrap_or(l)).collect::<Vec<_>>().join("\n").trim().to_string();
    b
}

/// `Needs:` errors: a step that isn't on the board, a step that needs itself, steps that wait on each other (counting the default
/// stage rule, so a step can't need one of a later stage that in turn waits on every earlier stage).
pub(super) fn check_needs(b: &mut Board) {
    let mut errs = vec![];
    for s in &b.steps {
        let Some(n) = &s.needs else { continue };
        if n.contains(&s.id) { errs.push(format!("Step {} needs itself", b.step_ref(s.id))); }
        for id in n.iter().filter(|id| **id != s.id && b.step(**id).is_none()) { errs.push(format!("Step {} needs step {}, which isn't on the board", b.step_ref(s.id), b.step_ref(*id))); }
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
    if !cyc.is_empty() { cyc.sort(); errs.push(format!("Steps {} wait on each other (check their Needs: lines)", cyc.iter().map(|i| b.step_ref(*i)).collect::<Vec<_>>().join(", "))); }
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
