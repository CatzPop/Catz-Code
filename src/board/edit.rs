use super::*;

/// What a line of the file is, read the way `parse` reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mark {
    /// A step heading, with the step's id (worked out from the feature it is under). Counts even inside a ``` block, like in `parse`.
    Step(u32),
    /// A `# Stage` heading (outside ``` blocks).
    Stage,
    /// A `# Feature 7` heading (outside ``` blocks).
    Feature(u32),
    Text,
}

/// Every line of `raw` (with its line end) and what it is. Step headings find their id by the feature heading above them.
pub(super) fn marks(raw: &str) -> Vec<(&str, Mark)> {
    let (mut fenced, mut feature) = (false, None);
    raw.split_inclusive('\n').map(|line| {
        let bare = line.trim_end_matches(['\r', '\n']);
        let was_fenced = fenced;
        fenced = fence_after(bare, fenced);
        let open = !(was_fenced || fenced);
        let m = if let Some(Ok((_, n, _))) = parse_heading(bare) { step_id(feature, n).map_or(Mark::Text, Mark::Step) }
            else if open && parse_stage(bare).is_some() { Mark::Stage }
            else if let Some((f, _)) = parse_feature(bare).filter(|_| open) { feature = Some(f); Mark::Feature(f) }
            else { Mark::Text };
        (line, m)
    }).collect()
}

/// The file text with step `id`'s status changed, touching only that one heading character.
pub fn with_status(raw: &str, id: u32, status: Status) -> Result<String, String> {
    let b = parse(raw);
    if !b.errors.is_empty() { return Err(format!("Board file needs fixing first: {}", b.errors[0])); }
    let mut out = String::with_capacity(raw.len());
    let mut hit = false;
    for (line, m) in marks(raw) {
        if !hit && m == Mark::Step(id) {
            // "## [" is 4 ASCII bytes; the status char after it is checked to be one of ours (ASCII).
            out.push_str("## [");
            out.push(status.as_char());
            out.push_str(&line[5..]);
            hit = true;
        } else { out.push_str(line); }
    }
    if !hit { return Err(format!("Step {} isn't on the board", b.step_ref(id))); }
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
pub(super) fn write_board(p: &std::path::Path, raw: &str, new: &str) -> Result<(), String> {
    if std::fs::read_to_string(p).map_err(|e| format!("Couldn't read the board: {e}"))? != raw { return Err("The board changed while saving; try again".into()); }
    crate::util::write_atomic(p, new.as_bytes()).map_err(|e| format!("Couldn't save the board: {e}"))
}

/// The file text without step `id`: its heading and everything under it up to the next step, stage or feature heading.
/// A stage or feature left with no steps keeps its heading line (it parses as nothing).
pub fn without_step(raw: &str, id: u32) -> Result<String, String> {
    let b = parse(raw);
    if !b.errors.is_empty() { return Err(format!("Board file needs fixing first: {}", b.errors[0])); }
    let (mut out, mut hit, mut skipping) = (String::with_capacity(raw.len()), false, false);
    for (line, m) in marks(raw) {
        if m == Mark::Step(id) && !hit { hit = true; skipping = true; continue; }
        if skipping && m != Mark::Text { skipping = false; }
        if !skipping { out.push_str(line); }
    }
    if !hit { return Err(format!("Step {} isn't on the board", b.step_ref(id))); }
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
pub fn without_steps(raw: &str, only_done: bool) -> Result<String, String> {
    let b = parse(raw);
    if !b.errors.is_empty() { return Err(format!("Board file needs fixing first: {}", b.errors[0])); }
    let gone: Vec<u32> = b.steps.iter().filter(|s| !only_done || s.status == Status::Done).map(|s| s.id).collect();
    let featured = !b.features.is_empty();
    // One pass, not without_step per id: a board checked between removals fails on a kept `Needs:` naming a removed step.
    let (mut out, mut skipping, mut feature) = (String::with_capacity(raw.len()), false, None);
    for (line, m) in marks(raw) {
        let bare = line.trim_end_matches(['\r', '\n']);
        match m {
            Mark::Step(id) => skipping = gone.contains(&id),
            Mark::Stage => skipping = false,
            Mark::Feature(f) => { skipping = false; feature = Some(f); }
            Mark::Text => {}
        }
        if skipping { continue; }
        // A kept step's `Needs:` drops the removed (finished) steps, so the board still parses. The rest are written back as they read
        // from this step's feature ("2", "6.2").
        let ids = needs_line(bare).map(|n| n.into_iter().filter_map(|r| need_id(feature, r)).collect::<Vec<u32>>());
        match ids.filter(|n| n.iter().any(|id| gone.contains(id))) {
            Some(n) => {
                let left: Vec<String> = n.iter().filter(|id| !gone.contains(id)).map(|id| need_text(featured, feature, *id)).collect();
                out.push_str(&format!("Needs: {}", if left.is_empty() { "none".to_string() } else { left.join(", ") }));
                out.push_str(&line[bare.len()..]);
            }
            None => out.push_str(line),
        }
    }
    Ok(without_empty_stages(&out))
}

/// Drop every `# Stage` heading that has no step under it, with its stage notes (up to the next heading), and every `# Feature` heading
/// with no step left under it, with its feature notes.
pub(super) fn without_empty_stages(raw: &str) -> String {
    let all = marks(raw);
    let lines: Vec<&str> = all.iter().map(|x| x.0).collect();
    // (line index, what) of the headings only.
    let heads: Vec<(usize, Mark)> = all.iter().enumerate().filter(|(_, x)| x.1 != Mark::Text).map(|(i, x)| (i, x.1)).collect();
    let mut drop = vec![false; lines.len()];
    for (k, &(i, m)) in heads.iter().enumerate() {
        let empty = match m {
            Mark::Stage => !heads.get(k + 1).is_some_and(|h| matches!(h.1, Mark::Step(_))),
            // No step before the next feature heading (stages in between go by the rule above).
            Mark::Feature(_) => !heads[k + 1..].iter().take_while(|h| !matches!(h.1, Mark::Feature(_))).any(|h| matches!(h.1, Mark::Step(_))),
            _ => false,
        };
        if !empty { continue; }
        let end = heads.get(k + 1).map_or(lines.len(), |h| h.0);
        for d in &mut drop[i..end] { *d = true; }
    }
    let mut out: String = lines.iter().zip(&drop).filter(|(_, d)| !**d).map(|(l, _)| *l).collect();
    // No blank lines piled up at the end.
    let nl = if out.contains("\r\n") { "\r\n" } else { "\n" };
    let keep = out.trim_end().len();
    if keep < out.len() { out.truncate(keep); if !out.is_empty() { out.push_str(nl); } }
    out
}

/// The steps `without_steps` takes off, as they read on the board, each under its feature and stage heading (with their notes), and how many.
fn removed_steps(raw: &str, only_done: bool) -> (String, usize) {
    let gone: Vec<u32> = parse(raw).steps.iter().filter(|s| !only_done || s.status == Status::Done).map(|s| s.id).collect();
    // `feature` and `stage`: heading + notes not written out yet; `at`: where a text line belongs.
    #[derive(PartialEq)]
    enum At { Top, Feature, Stage, Kept, Gone }
    let (mut out, mut n, mut feature, mut stage, mut at) = (String::new(), 0, String::new(), String::new(), At::Top);
    for (line, m) in marks(raw) {
        match m {
            Mark::Feature(_) => { feature.clear(); stage.clear(); at = At::Feature; }
            Mark::Stage => { stage.clear(); at = At::Stage; }
            Mark::Step(id) if gone.contains(&id) => { out.push_str(&std::mem::take(&mut feature)); out.push_str(&std::mem::take(&mut stage)); n += 1; at = At::Gone; }
            Mark::Step(_) => at = At::Kept,
            Mark::Text => {}
        }
        let to = match at { At::Feature => &mut feature, At::Stage => &mut stage, At::Gone => &mut out, At::Top | At::Kept => continue };
        to.push_str(line.trim_end_matches(['\r', '\n']));
        to.push('\n');
    }
    (out, n)
}

/// Where steps cleared off the boards are kept, one file per project folder name.
pub fn cleared_dir() -> PathBuf { crate::util::data_dir().join("cleared-steps") }

/// Add `text` to the project's file in `dir`, under a line with the date and the project's path (two projects can share a folder name).
fn keep_cleared(dir: &Path, project: &str, text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let name = Path::new(project).file_name().map_or_else(|| "project".into(), |n| n.to_string_lossy().into_owned());
    let p = dir.join(format!("{name}.md"));
    let d = local_today();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p)?;
    f.write_all(format!("# Cleared {}-{:02}-{:02} from {project}\n\n{}\n\n", d / 10_000, d / 100 % 100, d % 100, text.trim_end()).as_bytes())?;
    f.sync_all()?;
    Ok(p)
}

/// Read, keep a copy of the steps to clear, clear them, write. Returns how many went and the file that holds them (None: no step was
/// removed). Runs on a backend job (file IO).
pub fn clear_steps(project: &str, only_done: bool) -> Result<Option<(usize, PathBuf)>, String> { clear_steps_to(&cleared_dir(), project, only_done) }

/// `clear_steps` with the folder for the copies. No copy, no clearing; a board that then fails to save leaves a copy too many, never one too few.
pub(super) fn clear_steps_to(dir: &Path, project: &str, only_done: bool) -> Result<Option<(usize, PathBuf)>, String> {
    let p = path_for(project);
    let raw = std::fs::read_to_string(&p).map_err(|e| format!("Couldn't read the board: {e}"))?;
    let new = without_steps(&raw, only_done)?;
    if new == raw { return Ok(None); }
    let (text, n) = removed_steps(&raw, only_done);
    let kept = if n == 0 { None } else { Some((n, keep_cleared(dir, project, &text).map_err(|e| format!("Nothing cleared: couldn't keep a copy of the steps: {e}"))?)) };
    write_board(&p, &raw, &new)?;
    Ok(kept)
}
