use super::*;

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
pub(super) fn write_board(p: &std::path::Path, raw: &str, new: &str) -> Result<(), String> {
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
pub fn without_steps(raw: &str, only_done: bool) -> Result<String, String> {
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
    Ok(without_empty_stages(&out))
}

/// Drop every `# Stage` heading that has no step under it, with its stage notes (up to the next stage heading).
pub(super) fn without_empty_stages(raw: &str) -> String {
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

/// Read, clear steps, write. Runs on a backend job (file IO).
pub fn clear_steps(project: &str, only_done: bool) -> Result<(), String> {
    let p = path_for(project);
    let raw = std::fs::read_to_string(&p).map_err(|e| format!("Couldn't read the board: {e}"))?;
    let new = without_steps(&raw, only_done)?;
    if new == raw { return Ok(()); }
    write_board(&p, &raw, &new)
}
