// Home view, tree part: paints the `home_layout::Layout` (columns, glowing fibres with moving light, cards, inline
// Allow/Answer on needs-you rows, status-mode columns, grey dashed chat links) and turns clicks and the link drag
// into `HomeAction`s. Never blocks, never touches the backend: the caller applies the actions (`HomeState::apply`
// for view-only ones, backend commands for the rest). Spec: mockups/redesign-7.html.
// Unverified without synthetic input: hover, click, drag from the left dot, Esc cancel (see the tests for the pure parts).
#![allow(dead_code)]
use crate::home_layout::*;
use crate::look::{alpha, semibold, white};
use crate::ui::{BAD, BUSY, DIM, DONE, MAYBE, OK, TEXT, YOU};
use eframe::egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Galley, Key, Painter, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui};
use eframe::egui::text::LayoutJob;
use std::sync::Arc;

/// Colour of what is being dragged (a chat link, a project) and where it would land. Nothing at rest is gold: amber means "your turn".
pub const GOLD: Color32 = Color32::from_rgb(0xe6, 0xbf, 0x5e);
/// Colour of the chat links at rest: rings, message counts, dashes.
pub const LINK: Color32 = Color32::from_rgb(0x9a, 0xa3, 0xb8);
const FIBRE_STEPS: usize = 28;

// ---------- pure helpers (tested)
pub fn status_color(s: Status, failed: bool) -> Color32 {
    if failed { return BAD; }
    match s { Status::Need => YOU, Status::Work => BUSY, Status::Wait => crate::look::CYAN, Status::Done => OK, Status::Planned => MAYBE }
}
pub fn fibre_color(k: FibreKind) -> Color32 {
    match k { FibreKind::Need => YOU, FibreKind::Work => BUSY, FibreKind::Done => OK, FibreKind::Plan => MAYBE, FibreKind::Thread => Color32::from_rgb(0x9a, 0xa3, 0xb8), FibreKind::Fail => BAD }
}
/// Resting opacity of a fibre's core line.
fn fibre_core_alpha(k: FibreKind) -> f32 { match k { FibreKind::Need => 0.7, FibreKind::Work => 0.62, FibreKind::Plan => 0.32, FibreKind::Done => 0.38, FibreKind::Fail => 0.5, FibreKind::Thread => 0.14 } }
/// Fibres with moving light: only the active ones.
pub fn has_light(k: FibreKind) -> bool { matches!(k, FibreKind::Need | FibreKind::Work) }

/// The curve as a polyline of `n` segments.
pub fn flatten(f: &Fibre, n: usize) -> Vec<Pos2> { let n = n.max(1); (0..=n).map(|i| f.at(i as f32 / n as f32)).collect() }

/// Bounding box of the control points (the curve lies inside it).
pub fn fibre_bounds(f: &Fibre) -> Rect { let mut r = Rect::from_two_pos(f.from, f.to); r.extend_with(f.c1); r.extend_with(f.c2); r }

/// Position of the travelling light, 0..1; `phase` offsets it so fibres don't pulse in step.
pub fn light_t(time: f32, speed: f32, phase: f32) -> f32 { (time * speed + phase).rem_euclid(1.0) }

/// Stable per-fibre phase from its end points.
pub fn fibre_phase(f: &Fibre) -> f32 { ((f.from.y * 12.9898 + f.to.y * 78.233 + f.to.x * 3.17).sin() * 43758.547).rem_euclid(1.0) }

/// Cut a polyline into dashes (`dash` on, `gap` off, starting `offset` into the pattern).
pub fn dash_segments(pts: &[Pos2], dash: f32, gap: f32, offset: f32) -> Vec<(Pos2, Pos2)> {
    let mut out = vec![];
    let period = dash + gap;
    if pts.len() < 2 || dash <= 0.0 || period <= 0.0 { return out; }
    let mut pos = offset.rem_euclid(period);
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = (b - a).length();
        if len <= f32::EPSILON { continue; }
        let dir = (b - a) / len;
        let mut d = 0.0;
        while d < len {
            if pos < dash {
                let end = (d + (dash - pos).max(0.01)).min(len); // always advance: a tiny remainder next to a large d would round to no progress
                out.push((a + dir * d, a + dir * end));
                pos = (pos + (end - d)) % period;
                d = end;
            } else {
                let step = (len - d).min((period - pos).max(0.01));
                pos = (pos + step) % period;
                d += step;
            }
        }
    }
    out
}

fn exact_count(t: u64) -> String {
    let s = t.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() { if i > 0 && (s.len() - i) % 3 == 0 { out.push(','); } out.push(ch); }
    out
}

/// Second line of a chat card: project (status mode only), part, model, cost or tokens (`util::chat_spend`).
pub fn card_sub(c: &ChatBox, status_mode: bool) -> String {
    let mut v: Vec<String> = vec![];
    if status_mode && !c.project_name.is_empty() { v.push(c.project_name.clone()); }
    if !c.part.is_empty() { v.push(c.part.clone()); }
    if let Some(m) = &c.model { if !m.is_empty() { v.push(m.clone()); } }
    if let Some(x) = &c.spend { v.push(x.clone()); }
    v.join(" · ")
}

/// "2 need you", "1 working", "4 done", "3 planned" for a project box, in that order; ("quiet", Done) when all zero.
pub fn summary_pieces(p: &ProjectBox) -> Vec<(String, Status)> {
    let mut v = vec![];
    if p.needs > 0 { v.push((format!("{} need you", p.needs), Status::Need)); }
    if p.working > 0 { v.push((format!("{} working", p.working), Status::Work)); }
    if p.waiting > 0 { v.push((format!("{} waiting", p.waiting), Status::Wait)); }
    if p.finished > 0 { v.push((format!("{} done", p.finished), Status::Done)); }
    if p.unseen > 0 { v.push((format!("{} new", p.unseen), Status::Done)); }
    if p.planned > 0 { v.push((format!("{} planned", p.planned), Status::Planned)); }
    if v.is_empty() { v.push(("quiet".into(), Status::Done)); }
    v
}

/// The hover's first line on a project whose board an error stopped.
fn broken_tip(broken: &Option<String>) -> String { broken.as_ref().map(|e| format!("The board stands still, nothing starts until its BOARD.md is fixed: {e}\n")).unwrap_or_default() }

// ---------- painting helpers
fn fit(p: &Painter, text: &str, font: FontId, color: Color32, w: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.to_owned(), font, color, w.max(8.0));
    job.wrap.max_rows = rows.max(1);
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    p.layout_job(job)
}
/// One truncated line, vertically centred on `cy`. Returns its width.
fn line(p: &Painter, x: f32, cy: f32, text: &str, font: FontId, color: Color32, w: f32) -> f32 {
    let g = fit(p, text, font, color, w, 1);
    let sz = g.size();
    p.galley(pos2(x, cy - sz.y / 2.0), g, color);
    sz.x
}
/// A small filled triangle at `at` (its left middle): pointing down = open, right = folded.
fn chevron(p: &Painter, at: Pos2, open: bool, col: Color32, k: f32) {
    let s = 3.5 * k;
    let pts = if open { vec![pos2(at.x, at.y - s * 0.6), pos2(at.x + 2.0 * s, at.y - s * 0.6), pos2(at.x + s, at.y + s * 0.8)] } else { vec![pos2(at.x + s * 0.4, at.y - s), pos2(at.x + s * 0.4, at.y + s), pos2(at.x + s * 1.8, at.y)] };
    p.add(Shape::convex_polygon(pts, col, Stroke::NONE));
}

fn poly(p: &Painter, pts: Vec<Pos2>, stroke: Stroke) { p.add(Shape::line(pts, stroke)); }

/// The small drawn signs of the git words: commits to push, commits to pull, in sync, no remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark { Up, Down, Check, Dash }
/// Colours of the three git counts in the Git pane's project list (the sidebar writes the changed files in the theme's own grey).
pub const GIT_CHANGED: Color32 = LINK;
pub const GIT_PUSH: Color32 = BUSY;
pub const GIT_PULL: Color32 = MAYBE;
/// One git word: a drawn sign and / or a text, in its colour.
type GitWord = (Option<Mark>, String, Color32);
/// A project row's git words, left to right: "6 files" in grey (`short` = "6"), commits to push (blue), to pull (purple), both red when the branch has diverged, or a check when in sync. A branch that isn't on the remote has the push arrow without a number (git can't count its commits); one that tracks no remote is never in sync: a grey dash when nothing else shows (the place to click).
pub fn git_words(g: &GitLine, short: bool) -> Vec<GitWord> {
    if g.ask { return vec![(None, if g.far { "git off" } else { "trust?" }.into(), *DIM)]; }
    let diverged = g.ahead > 0 && g.behind > 0;
    let mut v = vec![];
    if g.changed > 0 { v.push((None, files_word(g.changed, short), *DIM)); }
    if g.ahead > 0 { v.push((Some(Mark::Up), g.ahead.to_string(), if diverged { BAD } else { GIT_PUSH })); }
    else if g.gone { v.push((Some(Mark::Up), String::new(), GIT_PUSH)); }
    if g.behind > 0 { v.push((Some(Mark::Down), g.behind.to_string(), if diverged { BAD } else { GIT_PULL })); }
    if v.is_empty() { v.push(if g.upstream { (Some(Mark::Check), String::new(), OK) } else { (Some(Mark::Dash), String::new(), *DIM) }); }
    v
}
/// The texts of some git words and the width they take together (nothing painted). `k` = the sidebar's size factor (1.0 = the base size).
fn git_galleys(p: &Painter, words: &[GitWord], k: f32) -> (Vec<Arc<Galley>>, f32) {
    let gs: Vec<Arc<Galley>> = words.iter().map(|(m, t, c)| p.layout_no_wrap(t.clone(), if m.is_some() { semibold(10.0 * k) } else { FontId::proportional(10.0 * k) }, *c)).collect();
    let w = words.iter().zip(&gs).map(|((m, _, _), g)| g.size().x + if m.is_some() { 8.0 * k } else { 0.0 }).sum::<f32>() + GIT_GAP * k * (words.len() as f32 - 1.0).max(0.0);
    (gs, w)
}
/// Paint git words whose right edge is at `right`. Returns their width.
fn paint_git(p: &Painter, right: f32, cy: f32, words: &[GitWord], k: f32) -> f32 {
    let (gs, w) = git_galleys(p, words, k);
    let mut x = right - w;
    for ((m, _, col), g) in words.iter().zip(gs) {
        if let Some(m) = m {
            let s = Stroke::new(1.3 * k.sqrt(), *col);
            let v = |dx: f32, dy: f32| pos2(x + (3.5 + dx) * k, cy + dy * k);
            match m {
                Mark::Up => { p.line_segment([v(0.0, 3.5), v(0.0, -3.5)], s); poly(p, vec![v(-2.6, -0.9), v(0.0, -3.5), v(2.6, -0.9)], s); }
                Mark::Down => { p.line_segment([v(0.0, -3.5), v(0.0, 3.5)], s); poly(p, vec![v(-2.6, 0.9), v(0.0, 3.5), v(2.6, 0.9)], s); }
                Mark::Check => { poly(p, vec![v(-3.0, 0.0), v(-0.8, 2.4), v(3.2, -2.6)], s); }
                Mark::Dash => { p.line_segment([v(-3.0, 0.0), v(3.0, 0.0)], s); }
            }
            x += 8.0 * k;
        }
        let sz = g.size();
        p.galley(pos2(x, cy - sz.y / 2.0), g, *col);
        x += sz.x + GIT_GAP * k;
    }
    w
}
/// The API credit sign: a small grey diamond.
fn diamond(p: &Painter, c: Pos2, r: f32) { p.add(Shape::convex_polygon(vec![c + vec2(0.0, -r), c + vec2(r, 0.0), c + vec2(0.0, r), c + vec2(-r, 0.0)], *DIM, Stroke::NONE)); }

fn draw_fibre(p: &Painter, f: &Fibre, phase: f32, time: f32, animate: &mut bool, k: f32) {
    let col = fibre_color(f.kind);
    let pts = flatten(f, FIBRE_STEPS);
    if f.kind != FibreKind::Thread { poly(p, pts.clone(), Stroke::new(4.5 * k, alpha(col, 0.05))); }
    poly(p, pts.clone(), Stroke::new((if f.kind == FibreKind::Thread { 1.0 } else { 1.4 }) * k.sqrt(), alpha(col, fibre_core_alpha(f.kind))));
    if has_light(f.kind) {
        *animate = true;
        let t = light_t(time, if f.kind == FibreKind::Need { 0.22 } else { 0.32 }, phase);
        // short bright trail ending at the light
        let trail: Vec<Pos2> = (0..=6).map(|i| f.at((t - 0.07 * (6 - i) as f32 / 6.0).max(0.0))).collect();
        for (i, w) in trail.windows(2).enumerate() { p.line_segment([w[0], w[1]], Stroke::new(1.8 * k.sqrt(), alpha(col, 0.15 + 0.7 * (i as f32 + 1.0) / 6.0))); }
        let head = f.at(t);
        p.circle_filled(head, 5.0 * k, alpha(col, 0.12));
        p.circle_filled(head, 2.1 * k, alpha(Color32::WHITE, 0.9));
    }
}

fn draw_dashed(p: &Painter, pts: &[Pos2], col: Color32, width: f32, offset: f32) { draw_dashed_k(p, pts, col, width, offset, 1.0) }
fn draw_dashed_k(p: &Painter, pts: &[Pos2], col: Color32, width: f32, offset: f32, k: f32) {
    for (a, b) in dash_segments(pts, 6.0 * k, 4.0 * k, offset) { p.line_segment([a, b], Stroke::new(width, col)); }
}

fn draw_now_icon(p: &Painter, c: Pos2, icon: NowIcon, col: Color32) {
    let s = Stroke::new(1.4, col);
    let v = |x: f32, y: f32| c + vec2(x, y);
    match icon {
        NowIcon::Shell => { p.line_segment([v(-4.0, -3.0), v(-0.8, 0.0)], s); p.line_segment([v(-0.8, 0.0), v(-4.0, 3.0)], s); p.line_segment([v(1.0, 3.2), v(4.6, 3.2)], s); }
        NowIcon::Edit => { p.line_segment([v(-4.0, 4.0), v(3.5, -3.5)], Stroke::new(2.2, col)); p.line_segment([v(-4.5, 4.5), v(-2.5, 4.5)], s); }
        NowIcon::Read => { p.rect_stroke(Rect::from_center_size(c, vec2(7.5, 9.5)), 1.5, s, StrokeKind::Middle); p.line_segment([v(-1.9, -0.8), v(1.9, -0.8)], Stroke::new(1.0, col)); p.line_segment([v(-1.9, 1.6), v(1.9, 1.6)], Stroke::new(1.0, col)); }
        NowIcon::Search => { p.circle_stroke(v(-1.0, -1.0), 3.4, s); p.line_segment([v(1.5, 1.5), v(4.5, 4.5)], s); }
        NowIcon::Ask => { p.text(c, Align2::CENTER_CENTER, "?", semibold(13.0), col); }
        NowIcon::Other => { p.circle_filled(c, 2.6, col); }
    }
}

/// Right-click menu of a project box / quiet chip (same entries as the classic list's project header).
fn project_menu(ui: &mut Ui, out: &mut Vec<HomeAction>, path: &str, name: &str, movable: bool) {
    if ui.button("Open folder").clicked() { out.push(HomeAction::OpenFolder(path.to_string())); ui.close(); }
    if ui.button("New chat here").clicked() { out.push(HomeAction::NewChat { project: Some(path.to_string()) }); ui.close(); }
    if ui.button("Add area…").clicked() { out.push(HomeAction::EditArea { project: path.to_string(), path: None }); ui.close(); }
    if ui.button("Rename…").clicked() { out.push(HomeAction::RenameProject { path: path.to_string(), name: name.to_string() }); ui.close(); }
    if ui.button("MCP servers…").on_hover_text("Which of your own MCP servers this project's chats start (each one is a process per chat)").clicked() { out.push(HomeAction::ProjectMcp(path.to_string())); ui.close(); }
    // a project with no chats is sorted by last use: moving it would show nothing
    if movable {
        ui.separator();
        for (label, dir) in [("Move to top", -2), ("Move up", -1), ("Move down", 1), ("Move to bottom", 2)] {
            if ui.button(label).clicked() { out.push(HomeAction::MoveProject { path: path.to_string(), dir }); ui.close(); }
        }
    }
    ui.separator();
    if ui.button("Remove from dashboard").clicked() { out.push(HomeAction::RemoveProject(path.to_string())); ui.close(); }
}

/// Is `area` a real topic of `project` (so it can be renamed / deleted)?
pub fn is_topic(l: &Layout, project: &str, area: &str) -> bool { !area.is_empty() && l.area_names.get(project).is_some_and(|v| v.iter().any(|n| n.eq_ignore_ascii_case(area))) }

/// Short text on the right of a sidebar chat row: what it waits on ("" = nothing), its colour.
pub fn row_wait(c: &ChatBox) -> (String, Color32) {
    let col = if c.failed { BAD } else { match c.status { Status::Need => YOU, Status::Wait => crate::look::CYAN, _ => alpha(*DIM, 0.9) } };
    (row_wait_text(c), col)
}

/// The word for what a chat does right now (`buildq::Said::word`), None for a chat that doesn't work.
fn row_does(c: &ChatBox, said: &crate::buildq::Said, st: &HomeState) -> Option<String> {
    if c.failed || c.closed { return None; }
    said.word(&c.id, c.status, st.code_live.get(&c.id).is_some_and(|l| matches!(l.name.as_str(), "Write" | "Edit" | "MultiEdit" | "NotebookEdit")))
}

/// A click on a chat's sidebar row opens it; one whose build runs asks for its Console tab, where the build's output is (`Ui::output_tab`).
fn chat_click(layout: &Layout, c: &ChatBox, said: &crate::buildq::Said, st: &HomeState) -> Option<HomeAction> {
    if row_does(c, said, st).is_none() || !said.build(&c.id).is_some_and(|b| b.builds()) { return layout.action_for(&Hit::Chat(c.id.clone())); }
    crate::buildq::ask_output(&c.id);
    Some(HomeAction::OpenChat(c.id.clone()))
}

/// Hover text of a sidebar chat row: all the facts the 19 px row has no room for.
pub fn row_tip(c: &ChatBox) -> String {
    let mut v = vec![c.title.clone()];
    if !c.area.is_empty() { v.push(format!("Area: {}", c.area)); }
    if !c.wait.is_empty() { v.push(c.wait.clone()); }
    if c.agents > 0 { v.push(format!("{} running", row_agents(c))); }
    if c.changed > 0 { v.push(format!("{} it changed, not committed yet", files_word(c.changed, false))); }
    let sub = card_sub(c, false);
    if !sub.is_empty() { v.push(sub); }
    if c.age != "now" { v.push(format!("last active {} ago", c.age)); }
    v.join("\n")
}

/// One text line whose RIGHT end is at `right`. Returns its width.
fn rline(p: &Painter, right: f32, cy: f32, text: &str, font: FontId, color: Color32, w: f32) -> f32 {
    let g = fit(p, text, font, color, w, 1);
    let sz = g.size();
    p.galley(pos2(right - sz.x, cy - sz.y / 2.0), g, color);
    sz.x
}

/// Height of one "Your turn" line and the gap between two of them (times the sidebar's size factor).
pub const TURN_H: f32 = 26.0;
pub const TURN_GAP: f32 = 4.0;
/// Room a line's second row (the chat's own words) adds.
pub const TURN_WORDS_H: f32 = 16.0;

/// The least the lines take when the user drags them short (one line), and the least the tree under them keeps when they are dragged long.
const TURN_MIN: f32 = TURN_H + TURN_GAP;
const TREE_MIN: f32 = 90.0;
/// Height of the drag bar's own strip between the lines and the tree.
const GRIP_H: f32 = 8.0;
/// Key of the dragged height in `look::BoxHeights` (ui-prefs `boxHeights`), kept in the lines' own size: another text size shows as many lines.
const TURN_KEY: &str = "turns";

/// The room the lines may take in a column `avail` tall: what the user dragged out (`user`), else half of it.
fn turn_limit(avail: f32, user: Option<f32>) -> f32 { user.map_or(avail * 0.5, |h| h.clamp(TURN_MIN, (avail - TREE_MIN).max(TURN_MIN))) }

/// What a drag of the bar to `h` keeps, with lines that are `full` tall in all (their words too): never more than there is to show. A drag past
/// lines that fit in half of the column anyway is None = automatic: it changes nothing now, and must not squeeze the tree when more chats wait.
fn turn_drag(h: f32, avail: f32, full: f32) -> Option<f32> { if h >= full && full <= avail * 0.5 { None } else { Some(turn_limit(avail, Some(h.min(full)))) } }

/// Which lines get their second row: from the top, while all the lines together stay under `limit` (`turn_limit`, in the lines' own
/// size). With many chats waiting the rest keep their words in the hover, or the lines would push the tree out of sight.
fn turn_heights(turns: &[TurnLine], limit: f32) -> Vec<f32> {
    let mut all = turns.len() as f32 * (TURN_H + TURN_GAP);
    turns.iter().map(|t| if !t.words.is_empty() && all + TURN_WORDS_H <= limit { all += TURN_WORDS_H; TURN_H + TURN_WORDS_H } else { TURN_H }).collect()
}

/// The tallest the lines together may be (in their own size): all of them while they stay under `limit`. Else just `limit` when the user
/// dragged it out (`user`), or as many as fit in it with the last one cut in its middle, so it shows that there is more to scroll to (never
/// under one line and a half).
fn turn_cap(heights: &[f32], limit: f32, user: bool) -> f32 {
    let (full, pitch) = (heights.iter().map(|h| h + TURN_GAP).sum::<f32>(), TURN_H + TURN_GAP);
    if full <= limit || user { return full.min(limit); }
    // 2 px above the first line; past the limit no line has its second row (`turn_heights`)
    let whole = ((limit - 2.0 - TURN_H / 2.0) / pitch).floor().max(1.0);
    full.min(2.0 + whole * pitch + TURN_H / 2.0)
}

/// The "Your turn" lines on top of the sidebar (mockup `home-tidy.html` point 4): one amber line per chat that waits on you, "YOUR TURN" on
/// the first, then dot, name, "· reason" and its one gold button (Allow answers in place; Answer / Reply / Open open the chat, its reply box
/// focused); under the name, what the chat needs in its own words (`TurnLine::words`; which lines have that row: `turn_heights`). Nothing is drawn (no room taken) when `layout.turns` is empty. A line drops its reason when name + reason don't fit, then cuts the name
/// with …; the "YOUR TURN" label goes (on every line, so the dots stay in one column) once some line would keep under 70 px for its name.
/// A click on the name selects the chat (and scrolls the tree to it). With many chats waiting the lines scroll on their own in the top half of
/// the column (`turn_cap`), or in the height the user dragged out (`turn_grip`); the tree keeps the rest. Unverified without synthetic input: hover, clicks, the wheel, Tab.
pub fn your_turn(ui: &mut Ui, layout: &Layout, st: &mut HomeState) -> Vec<HomeAction> {
    if layout.turns.is_empty() { return vec![]; }
    let k = layout.k();
    let (top, avail) = (ui.cursor().top(), ui.available_height() / k);
    let user = crate::look::box_height(ui.ctx(), TURN_KEY);
    let limit = turn_limit(avail, user);
    let heights = turn_heights(&layout.turns, limit);
    let cap = turn_cap(&heights, limit, user.is_some()) * k + 1.0; // 1 px spare: lines that all fit get no scroll bar from rounding
    let out = ScrollArea::vertical().id_salt("home-turns").auto_shrink([false, true]).max_height(cap).min_scrolled_height(cap).show(ui, |ui| turn_rows(ui, layout, st, &heights)).inner;
    // the ui's item spacing is taken back: under the lines come the bar's strip and the tree's own 8 px top pad
    ui.add_space(-ui.spacing().item_spacing.y);
    let bottom = ui.cursor().top();
    ui.add_space(GRIP_H * k);
    turn_grip(ui, layout, top, bottom, avail);
    out
}

/// The bar between the "Your turn" lines (`top..bottom` on screen) and the tree: drag it to see more or fewer lines, double-click = automatic
/// again. `avail`: the height of the whole column, in the lines' own size. Its strip (`GRIP_H`) is its own, so it covers no row of the tree.
fn turn_grip(ui: &mut Ui, layout: &Layout, top: f32, bottom: f32, avail: f32) {
    let (k, col) = (layout.k(), ui.max_rect());
    let y = bottom + GRIP_H * k / 2.0;
    let strip = Rect::from_min_max(pos2(col.left() + SIDE_X * k, bottom), pos2(col.right() - SIDE_X * k, bottom + GRIP_H * k));
    let r = ui.interact(strip, ui.scope_id().with("home_turn_grip"), Sense::click_and_drag()).on_hover_text_at_pointer("Drag to show more or fewer chats that need you · double-click to reset");
    let hot = r.hovered() || r.dragged();
    if hot { ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical); }
    // at rest a short grey bar, so it can be found; the whole width while the pointer is on it
    let half = if hot { strip.width() / 2.0 } else { 18.0 * k };
    ui.painter().line_segment([pos2(strip.center().x - half, y), pos2(strip.center().x + half, y)], Stroke::new(2.0, if hot { Color32::from_rgba_unmultiplied(120, 170, 255, 140) } else { alpha(*DIM, 0.8) }));
    let mut all = crate::look::box_heights(ui.ctx());
    if r.double_clicked() { all.remove(TURN_KEY); }
    else if let Some(p) = r.interact_pointer_pos().filter(|_| r.dragged()) {
        let full = layout.turns.iter().map(|t| TURN_H + TURN_GAP + if t.words.is_empty() { 0.0 } else { TURN_WORDS_H }).sum();
        match turn_drag((p.y - top) / k - GRIP_H / 2.0, avail, full) { Some(h) => { all.insert(TURN_KEY.into(), h); } None => { all.remove(TURN_KEY); } }
    }
    else { return; }
    crate::look::set_box_heights(ui.ctx(), all); // saved by the app when the pointer is up
}

/// Paint the lines of `your_turn`, all of them, at these heights.
fn turn_rows(ui: &mut Ui, layout: &Layout, st: &mut HomeState, heights: &[f32]) -> Vec<HomeAction> {
    let mut out = vec![];
    let k = layout.k();
    let lines_h: f32 = heights.iter().map(|h| h + TURN_GAP).sum::<f32>() - TURN_GAP;
    // 2 px above, the lines with TURN_GAP between them, 2 px under
    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), (2.0 + lines_h + 2.0) * k), Sense::hover());
    let p = ui.painter_at(all);
    let idb = ui.scope_id().with("home_turn");
    let (fill, edge, ink) = (Color32::from_rgb(0x15, 0x12, 0x0a), Color32::from_rgb(0x3a, 0x2e, 0x12), Color32::from_rgb(0x1a, 0x12, 0x05));
    let (x0, x1) = (all.min.x + SIDE_X * k, all.max.x - SIDE_X * k);
    let (name_font, why_font, btn_font) = (FontId::proportional(12.0 * k), FontId::proportional(11.0 * k), semibold(11.0 * k));
    let lab = p.layout_no_wrap("YOUR TURN".into(), semibold(9.5 * k), YOU);
    let lab_w = lab.size().x + 8.0 * k;
    let btn_w = |t: &TurnLine| p.layout_no_wrap(t.kind.label().into(), btn_font.clone(), ink).size().x + 20.0 * k;
    // room left for the name and the reason on a line, with or without the label
    let room = |t: &TurnLine, label: bool| (x1 - 4.0 * k - btn_w(t) - 8.0 * k) - (x0 + 9.0 * k + if label { lab_w } else { 0.0 } + 14.0 * k);
    let show_lab = layout.turns.iter().all(|t| room(t, true) >= 70.0 * k);
    let mut top = all.min.y + 2.0 * k;
    for (i, t) in layout.turns.iter().enumerate() {
        let r = Rect::from_min_max(pos2(x0, top), pos2(x1, top + heights[i] * k));
        let words = heights[i] > TURN_H;
        top = r.max.y + TURN_GAP * k;
        let cy = r.min.y + TURN_H * k / 2.0; // the first row's middle
        p.rect_filled(r, 8.0 * k, fill);
        p.rect_stroke(r, 8.0 * k, Stroke::new(1.0, edge), StrokeKind::Inside);
        let mut x = r.min.x + 9.0 * k;
        if show_lab { if i == 0 { p.galley(pos2(x, cy - lab.size().y / 2.0), lab.clone(), YOU); } x += lab_w; }
        p.circle_filled(pos2(x + 4.0 * k, cy), 4.0 * k, YOU);
        x += 14.0 * k;
        // the button, right-aligned
        let bw = btn_w(t);
        let br = Rect::from_min_max(pos2(r.max.x - 4.0 * k - bw, cy - 10.0 * k), pos2(r.max.x - 4.0 * k, cy + 10.0 * k));
        let btip = match t.kind {
            TurnKind::Allow => format!("Allow it now (the chat carries on; nothing opens){}", if t.tip.is_empty() { String::new() } else { format!(":\n{}", t.tip) }),
            TurnKind::Answer | TurnKind::Reply => "Open the chat with its reply box ready".into(),
            TurnKind::Open => format!("{}{}", open_tip(&t.request_id), if t.tip.is_empty() { String::new() } else { format!("\n{}", t.tip) }),
        };
        let bsp = ui.interact(br, idb.with(("btn", &t.chat)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        // Allow: the request shows the moment the pointer is on the button, not after the usual delay (the line itself has no room for it)
        let bsp = if t.kind == TurnKind::Allow { if bsp.hovered() || bsp.has_focus() { bsp.show_tooltip_text(btip); } bsp } else { bsp.on_hover_text(btip) };
        p.rect_filled(br, 6.0 * k, if bsp.hovered() { YOU } else { alpha(YOU, 0.88) });
        p.text(br.center(), Align2::CENTER_CENTER, t.kind.label(), btn_font.clone(), ink);
        // the keyboard reaches lines that are scrolled out of sight: never act on one (Allow!) the user can't see
        if bsp.clicked() && ui.clip_rect().contains(br.center()) { out.push(t.action()); }
        // name, then "· reason" when both fit (else the name alone, cut with … when it must be)
        let room = br.min.x - 8.0 * k - x;
        let why = format!("· {}", t.reason);
        let (nw0, ww) = (p.layout_no_wrap(t.title.clone(), name_font.clone(), *TEXT).size().x, p.layout_no_wrap(why.clone(), why_font.clone(), *DIM).size().x);
        let nw = line(&p, x, cy, &t.title, name_font.clone(), *TEXT, room.max(20.0 * k));
        if nw0 + 6.0 * k + ww <= room { line(&p, x + nw + 6.0 * k, cy, &why, why_font.clone(), alpha(*DIM, 0.85), ww + 2.0); }
        // the second row starts at the line's left edge: under a long "YOUR TURN" label the words would lose a third of the width
        let words_w = r.max.x - 8.0 * k - (r.min.x + 9.0 * k);
        if words { line(&p, r.min.x + 9.0 * k, r.min.y + (TURN_H + TURN_WORDS_H / 2.0 - 3.0) * k, &t.words, why_font.clone(), *TEXT, words_w); }
        let nr = Rect::from_min_max(pos2(x - 14.0 * k, r.min.y), pos2(x + nw.max(20.0 * k), r.min.y + TURN_H * k));
        let tip = format!("{} · {}\n{}{}", t.title, t.project_name, t.reason, if t.tip.is_empty() { String::new() } else { format!("\n{}", t.tip) });
        let nsp = ui.interact(nr, idb.with(("name", &t.chat)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&tip);
        let wsp = words.then(|| ui.interact(Rect::from_min_max(pos2(r.min.x, r.min.y + TURN_H * k), r.max), idb.with(("words", &t.chat)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&tip));
        // Tab moved to this line: bring it into sight
        if bsp.gained_focus() || nsp.gained_focus() || wsp.as_ref().is_some_and(|w| w.gained_focus()) { ui.scroll_to_rect(r, None); }
        if nsp.clicked() || wsp.is_some_and(|w| w.clicked()) { st.scroll_to = Some(t.chat.clone()); out.push(HomeAction::SelectChat(t.chat.clone())); }
    }
    out
}

// ---------- the painter
/// Paint the layout inside `ui` (allocates `layout.size`; put it in a scroll area) and return what the user did.
/// `st` is only touched for the link drag (`drag_begin/move/end/cancel`); selection etc. is for the caller to `apply`.
/// Tree mode paints the sidebar outline (project rows, area captions, 19 px chat rows, vines, chips); status mode paints cards in columns.
pub fn show(ui: &mut Ui, layout: &Layout, st: &mut HomeState) -> Vec<HomeAction> {
    let mut out: Vec<HomeAction> = vec![];
    let (resp, p) = ui.allocate_painter(layout.size, Sense::hover());
    let off = resp.rect.min.to_vec2();
    let at = |q: Pos2| q + off;
    let rr = |r: Rect| r.translate(off);
    let clip = ui.clip_rect().expand(40.0);
    let time = ui.input(|i| i.time) as f32;
    let idb = ui.scope_id().with("home_tree");
    let status_mode = layout.mode == Mode::Status;
    let side = !status_mode;
    let k = layout.k();
    let mut animate = false;
    let said = crate::buildq::now();

    if let Some(id) = st.scroll_to.take() { if let Some(c) = layout.chat(&id) { ui.scroll_to_rect(rr(c.rect).expand2(vec2(0.0, 24.0)), None); } }

    // headers (status mode: the three columns)
    for h in &layout.headers {
        let pos = at(h.pos);
        let mut x = pos.x;
        if let Some(s) = h.status { let c = status_color(s, false); p.circle_filled(pos2(x + 4.0, pos.y + 6.0), 3.5, c); x += 14.0; }
        let g = p.layout_no_wrap(h.label.to_uppercase(), semibold(10.5), alpha(*DIM, 0.9));
        let w = g.size().x;
        p.galley(pos2(x, pos.y), g, *DIM);
        if let Some(n) = h.count { p.text(pos2(x + w + 8.0, pos.y), Align2::LEFT_TOP, n.to_string(), FontId::proportional(10.5), alpha(*DIM, 0.6)); }
    }
    let msg_at = if side { pos2(10.0 * k, 10.0 * k) } else { pos2(X_P, 46.0) };
    if layout.no_match { p.text(at(msg_at), Align2::LEFT_TOP, "No chats match the search or filters.", FontId::proportional(if side { 12.0 * k } else { 13.0 }), alpha(*DIM, 0.8)); }
    if layout.empty { p.text(at(msg_at), Align2::LEFT_TOP, "No chats yet. Start one from the + button.", FontId::proportional(if side { 12.0 * k } else { 13.0 }), alpha(*DIM, 0.8)); }

    // fibres: the quiet ones first, so a trunk shared by several vines shows the busiest colour
    let mut fibres: Vec<&Fibre> = layout.fibres.iter().filter(|f| rr(fibre_bounds(f)).intersects(clip)).collect();
    fibres.sort_by_key(|f| match f.kind { FibreKind::Thread | FibreKind::Plan | FibreKind::Done => 0, FibreKind::Fail => 1, FibreKind::Work => 2, FibreKind::Need => 3 });
    for f in fibres { let g = Fibre { from: at(f.from), c1: at(f.c1), c2: at(f.c2), to: at(f.to), kind: f.kind }; draw_fibre(&p, &g, fibre_phase(f), time, &mut animate, k); }

    // drop target highlight during a drag
    let preview = st.drag_preview(layout);
    let drop_target = preview.as_ref().and_then(|(_, _, t)| t.clone());

    // projects (drag one up/down to reorder)
    let (mut proj_drag, mut proj_drop): (Option<String>, Option<(String, f32)>) = (None, None);
    for pb in &layout.projects {
        let r = rr(pb.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("project", &pb.path)), if pb.path.is_empty() || pb.quiet { Sense::click() } else { Sense::click_and_drag() }).on_hover_cursor(CursorIcon::PointingHand);
        let hot = rsp.hovered() || rsp.contains_pointer();
        let cy = r.center().y;
        let top = if pb.broken.is_some() { BAD } else if pb.needs > 0 { YOU } else if pb.working > 0 { BUSY } else if pb.waiting > 0 { crate::look::CYAN } else { DONE };
        // selected: a soft fill (the alert is the "needs you" pill, not an outline)
        if pb.selected || hot { p.rect_filled(r, 6.0 * k, white(if pb.selected { 0.08 } else { 0.045 })); }
        if pb.needs > 0 || pb.broken.is_some() { p.circle_filled(pos2(r.min.x + (TRUNK_X - SIDE_X) * k, cy), 7.0 * k, alpha(top, 0.14)); }
        p.circle_filled(pos2(r.min.x + (TRUNK_X - SIDE_X) * k, cy), 4.0 * k, top);
        // right end: the git words, then ("+ chat" while the pointer is on the row, then) the "needs you" / "working" pills right-aligned before them.
        // The git words stay put on hover: moving them would put "+ chat" under a click meant for them.
        let name = if pb.name.is_empty() { "Other" } else { &pb.name };
        let nx = r.min.x + 22.0 * k;
        let chev_w = if pb.folded || hot { 14.0 * k } else { 0.0 };
        let name_w = p.layout_no_wrap(name.to_string(), semibold(12.5 * k), *TEXT).size().x + 1.0;
        let pill_font = semibold(PPILL_FONT * k);
        let pills_w = |short: bool| -> (Vec<(Arc<Galley>, Color32)>, f32) {
            let gs: Vec<(Arc<Galley>, Color32)> = project_pills(pb, short).into_iter().map(|(t, s, bad)| { let c = status_color(s, bad); (p.layout_no_wrap(t, pill_font.clone(), c), c) }).collect();
            let w = gs.iter().map(|(g, _)| g.size().x + (2.0 * PPILL_PAD + PPILL_GAP) * k).sum();
            (gs, w)
        };
        let new_w = if hot && !pb.path.is_empty() { pb.new_chat_rect().width() + 4.0 * k } else { 0.0 };
        let words = [false, true].map(|short| pb.git.as_ref().map(|g| git_words(g, short)));
        let git_w = [0, 1].map(|i| words[i].as_ref().map_or(0.0, |w| git_galleys(&p, w, k).1 + 5.0 * k));
        let row_end = r.max.x - 5.0 * k;
        // a narrow row: numbers only, so the name shows whole (else keeps ~60 px); narrower still: no pills (the dot keeps the colour, the hover lists the counts)
        // the git words are picked as if the pointer were elsewhere (hovering must not shrink them and slide "+ chat" under it); only the pills give way on hover
        let (room, pws) = (row_end - nx - 6.0 * k, [pills_w(false).1, pills_w(true).1]);
        let git_short = project_fit(room - if pb.folded { 14.0 * k } else { 0.0 }, name_w, 60.0 * k, pws, git_w).1;
        let pill_fit = project_fit(room - new_w - chev_w, name_w, 60.0 * k, pws, [git_w[git_short as usize]; 2]).0;
        let (pills, pw) = pill_fit.map_or((vec![], 0.0), pills_w);
        let mut pills_right = row_end;
        if let Some(w) = &words[git_short as usize] {
            let gr = Rect::from_min_max(pos2(row_end - git_w[git_short as usize] + 5.0 * k, cy - 7.5 * k), pos2(row_end, cy + 7.5 * k)).expand(2.0 * k);
            let grsp = ui.interact(gr, idb.with(("git", &pb.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if pb.git.as_ref().is_some_and(|g| g.far) { "Git is off here. Click to open the Git pane, which says why" } else if pb.git.as_ref().is_some_and(|g| g.ask) { "Git is off here until you say that you trust this folder. Click to open the Git pane" } else if pb.git.as_ref().is_some_and(|g| !g.upstream) { "Git: no remote to push to or pull from, so the commits may be only on this PC. Click to open the Git pane" } else if pb.git.as_ref().is_some_and(|g| g.gone) { "Git: the branch is not on the remote, so its commits may be only on this PC. Click to open the Git pane" } else { "Git: files changed, commits to push, commits to pull. Click to open the Git pane" });
            let open = st.git_open.as_deref() == Some(pb.path.as_str());
            if grsp.hovered() || open { p.rect_filled(gr, 6.0 * k, white(if open { 0.12 } else { 0.08 })); }
            paint_git(&p, row_end, cy, w, k);
            if grsp.clicked() { if let Some(a) = layout.action_for(&Hit::Git(pb.path.clone())) { out.push(a); } }
            pills_right = row_end - git_w[git_short as usize];
        }
        let new_right = pills_right;
        pills_right -= new_w;
        let mut x = pills_right;
        for (g, c) in pills.into_iter().rev() {
            let w = g.size().x + 2.0 * PPILL_PAD * k;
            let pr = Rect::from_min_max(pos2(x - w, cy - 7.5 * k), pos2(x, cy + 7.5 * k));
            p.rect_filled(pr, 7.5 * k, alpha(c, 0.14));
            p.galley(pos2(pr.min.x + PPILL_PAD * k, cy - g.size().y / 2.0), g, c);
            x -= w + PPILL_GAP * k;
        }
        let nw = line(&p, nx, cy, name, semibold(12.5 * k), *TEXT, (pills_right - pw - nx - chev_w - 6.0 * k).max(36.0 * k));
        // ▸ folded (always shown) / ▾ open (while the pointer is on the row): a click on the row folds it
        if pb.folded || hot { chevron(&p, pos2(nx + nw + 6.0 * k, cy), !pb.folded, alpha(*DIM, if pb.folded { 0.9 } else { 0.6 }), k); }
        // "+ chat" shows while the pointer is on the row
        if hot && !pb.path.is_empty() {
            for (rect, label, tip, hit) in [(pb.new_chat_rect_at(new_right - off.x), "+ chat", "Start a new chat in this project", Hit::New(pb.path.clone()))] {
                let br = rr(rect);
                let bsp = ui.interact(br, idb.with(("pill", &pb.path, label)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip);
                let hv = bsp.hovered();
                p.rect_filled(br, 8.0 * k, if hv { Color32::from_rgb(0x1d, 0x3a, 0x30) } else { Color32::from_rgb(0x17, 0x28, 0x24) });
                p.rect_stroke(br, 8.0 * k, Stroke::new(1.0, alpha(OK, if hv { 0.7 } else { 0.4 })), StrokeKind::Inside);
                p.text(br.center(), Align2::CENTER_CENTER, label, semibold(10.0 * k), alpha(OK, if hv { 1.0 } else { 0.9 }));
                if bsp.clicked() { if let Some(a) = layout.action_for(&hit) { out.push(a); } }
            }
        }
        let rsp = if hot { rsp.on_hover_text(format!("{}{}\n{}", broken_tip(&pb.broken), summary_pieces(pb).iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(" · "), pb.path)) } else { rsp };
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Project(pb.path.clone())) { out.push(a); } }
        if rsp.dragged() { ui.set_cursor_icon(CursorIcon::Grabbing); proj_drag = Some(pb.path.clone()); }
        if rsp.drag_stopped() { proj_drop = ui.input(|i| i.pointer.latest_pos()).map(|q| (pb.path.clone(), q.y - off.y)); }
        if !pb.path.is_empty() { rsp.context_menu(|ui| project_menu(ui, &mut out, &pb.path, &pb.name, !pb.quiet)); }
    }

    // "NO CHATS N" caption above the chips of the projects without chats (just a caption: nothing folds)
    if let Some(qb) = &layout.quiet_bar {
        let r = rr(qb.rect);
        if r.intersects(clip) {
            let cy = r.center().y;
            let tw = line(&p, r.min.x + 2.0 * k, cy, "NO CHATS", semibold(9.5 * k), alpha(*DIM, 0.95), r.width() - 30.0 * k);
            let cw = p.text(pos2(r.min.x + (2.0 + 6.0) * k + tw, cy), Align2::LEFT_CENTER, qb.count.to_string(), FontId::proportional(9.5 * k), alpha(*DIM, 0.6)).width();
            let hint = p.layout_no_wrap("click one to start a chat there".into(), FontId::proportional(9.5 * k), alpha(*DIM, 0.55));
            if r.max.x - 2.0 * k - hint.size().x > r.min.x + (2.0 + 6.0 + 12.0) * k + tw + cw { let hw = hint.size(); p.galley(pos2(r.max.x - 2.0 * k - hw.x, cy - hw.y / 2.0), hint, *DIM); }
        }
    }

    if let Some(from) = &proj_drag {
        if let Some((_, ly)) = ui.input(|i| i.pointer.latest_pos()).and_then(|q| layout.project_drop(from, q.y - off.y)) {
            p.line_segment([at(pos2(SIDE_X * k, ly)), at(pos2(layout.size.x - SIDE_X * k, ly))], Stroke::new(2.5, GOLD));
        }
    }
    if let Some((from, y)) = proj_drop { if let Some((before, _)) = layout.project_drop(&from, y) { out.push(HomeAction::MoveProjectBefore { path: from, before }); } }

    // area captions
    for ab in &layout.areas {
        let r = rr(ab.rect);
        if !r.intersects(clip) { continue; }
        let tip = format!("{} · {} chat{}{}", ab.label, ab.count, if ab.count == 1 { "" } else { "s" }, if ab.tokens > 0 { format!(" · {} tokens", crate::util::fmt_tokens(ab.tokens)) } else { String::new() });
        let rsp = ui.interact(r, idb.with(("area", &ab.project, &ab.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip);
        if rsp.hovered() { p.rect_filled(r, 5.0 * k, white(0.05)); }
        // the area's own name, quiet (no capitals, no count: its rows are right under it)
        let tw = line(&p, r.min.x + 2.0 * k, r.center().y, &ab.label, FontId::proportional(10.0 * k), alpha(*DIM, 0.75), r.width() - 20.0 * k);
        if ab.folded || rsp.hovered() { chevron(&p, pos2(r.min.x + (2.0 + 6.0) * k + tw, r.center().y), !ab.folded, alpha(*DIM, if ab.folded { 0.9 } else { 0.6 }), k); }
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Area { project: ab.project.clone(), area: ab.path.clone() }) { out.push(a); } }
        // General ("" path) and areas that only exist through a chat's stored path have no topic to rename or delete.
        if ab.path.is_empty() && !ab.project.is_empty() {
            rsp.context_menu(|ui| {
                ui.menu_button("File all of these under ›", |ui| {
                    for n in layout.area_names.get(&ab.project).into_iter().flatten() {
                        if ui.button(n).clicked() {
                            for cb in layout.chats.iter().filter(|c| c.project == ab.project && c.area.is_empty()) { out.push(HomeAction::SetChatTopic { chat: cb.id.clone(), project: ab.project.clone(), path: n.clone() }); }
                            ui.close();
                        }
                    }
                });
            });
        }
        if is_topic(layout, &ab.project, &ab.path) {
            rsp.context_menu(|ui| {
                if ui.button("Rename…").clicked() { out.push(HomeAction::EditArea { project: ab.project.clone(), path: Some(ab.path.clone()) }); ui.close(); }
                if ui.button("Delete (chats go to General)").clicked() { out.push(HomeAction::TopicDelete { project: ab.project.clone(), path: ab.path.clone() }); ui.close(); }
            });
        }
    }

    // links under the cards' dots (drawn before cards so the cards stay readable)
    let pointer = ui.input(|i| i.pointer.hover_pos());
    // in the sidebar a long route crosses other rows' vines and labels, so it shows only while one of its ends (or its pip) is hovered or selected
    let mut link_pips: Vec<(Rect, &LinkRoute)> = vec![];
    for lk in &layout.links {
        let pip = rr(lk.pip);
        if pip.intersects(clip) { link_pips.push((pip, lk)); }
        let row_hot = |id: &str| layout.chat(id).is_some_and(|c| pointer.is_some_and(|q| rr(c.rect).contains(q))) || st.sel_chat.as_deref() == Some(id);
        let shown = lk.always || pointer.is_some_and(|q| pip.contains(q)) || row_hot(&lk.a) || row_hot(&lk.b);
        if !shown { continue; }
        let route = Fibre { from: at(lk.route.from), c1: at(lk.route.c1), c2: at(lk.route.c2), to: at(lk.route.to), kind: lk.route.kind };
        if !fibre_bounds(&route).intersects(clip) { continue; }
        let pts = flatten(&route, FIBRE_STEPS);
        poly(&p, pts.clone(), Stroke::new(5.0 * k, alpha(LINK, 0.06)));
        draw_dashed_k(&p, &pts, alpha(LINK, 0.8), 1.5 * k.sqrt(), 0.0, k);
    }

    // chats
    for cb in &layout.chats {
        let r = rr(cb.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("chat", &cb.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let c = status_color(cb.status, cb.failed);
        let is_target = drop_target.as_deref() == Some(cb.id.as_str());
        if side {
            // a 19 px row: [dot] name  N agents ........ what it waits on  ●N ◆  spend; the ✕ takes the right end while the pointer is on the row
            let hot = rsp.hovered() || rsp.contains_pointer();
            let fill = if cb.selected { white(0.08) } else if hot { white(0.05) } else if cb.failed { alpha(BAD, 0.07) } else if cb.status == Status::Need { alpha(YOU, 0.09) } else { Color32::TRANSPARENT };
            p.rect_filled(r, 5.0 * k, fill);
            if is_target { p.rect_stroke(r, 5.0 * k, Stroke::new(1.5, GOLD), StrokeKind::Inside); }
            // selected: a 3 px bar in its status colour on the left edge (instead of an outline)
            if cb.selected { p.rect_filled(Rect::from_min_size(r.min, vec2(3.0 * k, r.height())), 1.5 * k, c); }
            let cy = r.center().y;
            let nx = r.min.x + 19.0 * k;
            let mut right = r.max.x - (5.0 + if hot { SIDE_DEL + 3.0 + if cb.del.is_some() || cb.close.is_some() { SIDE_DEL + 3.0 } else { 0.0 } } else { 0.0 }) * k; // the ✕ and "open beside" while hovered
            // measured first, so a narrow row drops the right things: the odd model, then the number, before the name (kept to ~90 px) and the wait words (~40 px) get cut
            let small = FontId::proportional(10.0 * k);
            let small_w = |t: &str| if t.is_empty() { 0.0 } else { p.layout_no_wrap(t.to_string(), small.clone(), *DIM).size().x };
            // what a working chat does ("writing", "building 41%") stands where the others have their model and spend (its hover has those)
            let does = row_does(cb, &said, st);
            let does_col = if said.build(&cb.id).is_some_and(|b| b.place > 0) { alpha(*DIM, 0.85) } else { BUSY };
            // (a chat that waits for its own build: the build's word says it better, and keeps its room on a tight row as the wait words do)
            let own = does.clone().filter(|_| cb.status == Status::Wait);
            let (wait, wc) = match &own { Some(w) => (w.clone(), does_col), None => row_wait(cb) };
            let wait_full = small_w(&wait);
            let wait_min = if wait.is_empty() { 0.0 } else { wait_full.min(40.0 * k) + 7.0 * k };
            let title_font = FontId::proportional(12.0 * k);
            let title_w = p.layout_no_wrap(cb.title.clone(), title_font.clone(), *TEXT).size().x;
            let name_min = title_w.min(90.0 * k);
            let spend_only = cb.spend.as_deref().map(|s| s.strip_suffix(" tokens").unwrap_or(s).to_string()).unwrap_or_default();
            let nums = match &does { _ if own.is_some() => Default::default(), Some(w) => [w.clone(), w.clone(), String::new()], None => [row_spend(cb), spend_only, String::new()] };
            let num_w = |t: &str| if t.is_empty() { 0.0 } else { small_w(t) + 6.0 * k };
            let new_font = semibold(10.0 * k);
            let new_w = if cb.unseen { p.layout_no_wrap("new".into(), new_font.clone(), OK).size().x + 7.0 * k } else { 0.0 };
            let files_w = [false, true].map(|short| if cb.changed > 0 { small_w(&files_word(cb.changed, short)) + 7.0 * k } else { 0.0 });
            let wait_whole = if wait.is_empty() { 0.0 } else { wait_full + 7.0 * k };
            let (files_short, n) = chat_fit(right - nx, title_w, name_min, new_w + if cb.credit { 14.0 * k } else { 0.0 }, files_w, [num_w(&nums[0]), num_w(&nums[1]), 0.0], [wait_whole, wait_min]);
            if !nums[n].is_empty() { right -= rline(&p, right, cy, &nums[n], small.clone(), if does.is_some() { does_col } else { alpha(*DIM, 0.85) }, 100.0 * k) + 6.0 * k; }
            // files this chat changed that aren't committed yet ("3 files", on a tight row "3"; the row's hover says it in full)
            if cb.changed > 0 { right -= rline(&p, right, cy, &files_word(cb.changed, files_short), small.clone(), *DIM, 100.0 * k) + 7.0 * k; }
            if cb.credit {
                // API credit chat: a grey diamond (hover says what it is)
                let c0 = pos2(right - 5.0 * k, cy);
                diamond(&p, c0, 4.0 * k);
                ui.interact(Rect::from_center_size(c0, vec2(12.0, 12.0) * k), idb.with(("credit", &cb.id)), Sense::hover()).on_hover_text("Runs on API credit (billed to your API key, not your plan)");
                right -= 14.0 * k;
            }
            if cb.unseen {
                // finished since the user last looked at it (opening the chat clears it)
                let w = rline(&p, right, cy, "new", new_font, OK, 100.0 * k);
                ui.interact(Rect::from_min_max(pos2(right - w, r.min.y), pos2(right, r.max.y)), idb.with(("unseen", &cb.id)), Sense::hover()).on_hover_text("Finished, not looked at yet");
                right -= new_w;
            }
            // the wait words: all the room the whole name leaves, and when both don't fit, up to ~45% of the row (never less than ~40 px)
            if !wait.is_empty() {
                let room = right - nx - 7.0 * k;
                let ww = rline(&p, right, cy, &wait, small.clone(), wc, (room - title_w).max(room * 0.45).clamp(40.0 * k, wait_full.max(40.0 * k) + 1.0));
                right -= ww + 7.0 * k;
            }
            // "8 agents" (dim) right after the name, when the name still gets its ~90 px beside it
            let agents = row_agents(cb);
            let ag = (!agents.is_empty()).then(|| p.layout_no_wrap(agents, small.clone(), alpha(*DIM, 0.8))).filter(|g| right - nx - g.size().x - 7.0 * k >= name_min);
            let name_room = right - nx - ag.as_ref().map_or(0.0, |g| g.size().x + 7.0 * k);
            let tw = line(&p, nx, cy, &cb.title, title_font, if cb.status == Status::Done && !cb.selected && !hot && !cb.unseen { alpha(*TEXT, 0.62) } else { *TEXT }, name_room.max(20.0 * k));
            if let Some(g) = ag { let sz = g.size(); p.galley(pos2(nx + tw + 7.0 * k, cy - sz.y / 2.0), g, *DIM); }
        } else {
            let fill = if cb.failed { alpha(c, 0.07) } else { match cb.status { Status::Need => alpha(c, 0.07), Status::Work => alpha(c, 0.05), _ => alpha(c, 0.03) } };
            if cb.selected { crate::look::radial_glow(&p, r.center(), vec2(r.width() * 0.7, r.height() * 1.4), c, 0.10); }
            p.rect_filled(r, 10.0, if rsp.hovered() { fill.gamma_multiply(1.5) } else { fill });
            let edge = if is_target { GOLD } else if cb.selected { alpha(c, 0.85) } else { alpha(c, if cb.status.active() || cb.failed { 0.4 } else { 0.25 }) };
            p.rect_stroke(r, 10.0, Stroke::new(if is_target { 2.0 } else { 1.0 }, edge), StrokeKind::Inside);
            let has_btn = layout.buttons.iter().any(|b| b.chat == cb.id && rr(b.rect).intersects(r));
            let right = r.max.x - 10.0 - if has_btn { BTN_W + 8.0 } else { 0.0 };
            // status orb
            let orb = pos2(r.min.x + 20.0, r.center().y);
            if cb.status == Status::Work && !cb.waiting { animate = true; let pulse = 0.5 + 0.5 * (time * 3.0).sin(); p.circle_filled(orb, 6.5 + pulse * 1.5, alpha(c, 0.10 + 0.08 * pulse)); }
            p.circle_filled(orb, 3.6, c);
            let one = r.height() < 30.0;
            let ty = if one { r.center().y } else { r.min.y + 13.0 };
            line(&p, right - 30.0, ty, &cb.age, FontId::proportional(10.0), alpha(*DIM, 0.75), 30.0);
            // files this chat changed that aren't committed yet, left of its age, then "new" (finished, not looked at yet)
            let mut chg_w = if cb.changed > 0 { rline(&p, right - 36.0, ty, &files_word(cb.changed, r.width() < 260.0), FontId::proportional(10.0), *DIM, 60.0) + 6.0 } else { 0.0 };
            if cb.unseen { chg_w += rline(&p, right - 36.0 - chg_w, ty, "new", semibold(10.0), OK, 60.0) + 6.0; }
            // API credit chat: a grey diamond left of them (hover says what it is)
            let cr_w = if cb.credit { 14.0 } else { 0.0 };
            if cb.credit {
                let c0 = pos2(right - 36.0 - chg_w - 7.0, ty);
                diamond(&p, c0, 4.5);
                ui.interact(Rect::from_center_size(c0, vec2(14.0, 14.0)), idb.with(("credit", &cb.id)), Sense::hover()).on_hover_text("Runs on API credit (billed to your API key, not your plan)");
            }
            let tw = right - 34.0 - (r.min.x + 34.0) - chg_w - cr_w - if one && (cb.del.is_some() || cb.close.is_some()) { DEL_W + 6.0 } else { 0.0 };
            line(&p, r.min.x + 34.0, ty, &cb.title, semibold(12.0), *TEXT, tw.max(20.0));
            let sub = card_sub(cb, status_mode);
            let sub = if cb.failed && !cb.closed { if sub.is_empty() { "stopped early (out of tokens?)".to_string() } else { format!("stopped early · {sub}") } } else if cb.wait.is_empty() { sub } else if sub.is_empty() || cb.wait.contains(" · ") { cb.wait.clone() } else { format!("{} · {sub}", cb.wait) };
            let sub_right = right - if cb.del.is_some() || cb.close.is_some() { DEL_W + 6.0 } else { 0.0 };
            if !sub.is_empty() && !one { line(&p, r.min.x + 34.0, r.max.y - 12.0, &sub, FontId::proportional(10.0), if cb.failed || !cb.wait.is_empty() { alpha(c, 0.85) } else { alpha(*DIM, 0.8) }, (sub_right - r.min.x - 34.0).max(20.0)); }
        }
        let rsp = if side { rsp.on_hover_text(match said.build(&cb.id).filter(|_| row_does(cb, &said, st).is_some()) { Some(b) => format!("{}\n{}", row_tip(cb), b.tip(crate::util::now_ms())), None => row_tip(cb) }) } else { rsp };
        if rsp.clicked() { out.extend(if side { chat_click(layout, cb, &said, st) } else { layout.action_for(&Hit::Chat(cb.id.clone())) }); }
        rsp.context_menu(|ui| {
            if ui.button("Open beside").on_hover_text("Open this chat in the second pane, next to what is open").clicked() { out.push(HomeAction::OpenBeside(cb.id.clone())); ui.close(); }
            if !cb.cwd.is_empty() && ui.button("Open folder").clicked() { out.push(HomeAction::OpenFolder(cb.cwd.clone())); ui.close(); }
            if let Some(u) = &cb.remote { if ui.button("Open in claude.ai").clicked() { out.push(HomeAction::OpenUrl(u.clone())); ui.close(); } }
            if !cb.project.is_empty() {
                ui.menu_button("Move to area ›", |ui| {
                    let cur = cb.area.to_lowercase();
                    let mut names: Vec<(String, String)> = vec![("General".into(), String::new())];
                    names.extend(layout.area_names.get(&cb.project).into_iter().flatten().map(|n| (n.clone(), n.clone())));
                    for (label, path) in names {
                        let here = path.to_lowercase() == cur;
                        if ui.button(if here { format!("✓ {label}") } else { label }).clicked() { if !here { out.push(HomeAction::SetChatTopic { chat: cb.id.clone(), project: cb.project.clone(), path }); } ui.close(); }
                    }
                });
            }
            if ui.button("Copy session id").clicked() { ui.ctx().copy_text(cb.id.clone()); ui.close(); }
        });
    }

    // planned cards (status mode)
    for pl in &layout.planned {
        let r = rr(pl.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("planned", &pl.project, pl.part_id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        p.rect_filled(r, 10.0, if rsp.hovered() { alpha(MAYBE, 0.07) } else { alpha(MAYBE, 0.03) });
        let o = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
        draw_dashed(&p, &o, alpha(MAYBE, 0.4), 1.0, 0.0);
        p.circle_stroke(pos2(r.min.x + 20.0, r.center().y), 3.4, Stroke::new(1.2, alpha(MAYBE, 0.8)));
        line(&p, r.min.x + 34.0, r.min.y + 13.0, &pl.title, semibold(12.0), alpha(*TEXT, 0.8), r.width() - 46.0);
        let sub = if status_mode && !pl.project_name.is_empty() { format!("{} · planned", pl.project_name) } else { "planned".to_string() };
        line(&p, r.min.x + 34.0, r.max.y - 12.0, &sub, FontId::proportional(10.0), alpha(MAYBE, 0.8), r.width() - 46.0);
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Planned { project: pl.project.clone(), area: pl.area.clone(), part_id: pl.part_id }) { out.push(a); } }
    }

    // happening-now cards
    for nb in &layout.nows {
        let r = rr(nb.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("now", &nb.chat)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let c = status_color(nb.status, false);
        p.rect_filled(r, 10.0, if rsp.hovered() { alpha(c, 0.12) } else { alpha(c, 0.07) });
        p.rect_stroke(r, 10.0, Stroke::new(1.0, alpha(c, if nb.status == Status::Need { 0.55 } else { 0.35 })), StrokeKind::Inside);
        draw_now_icon(&p, pos2(r.min.x + 17.0, r.center().y), nb.icon, c);
        let has_btn = layout.buttons.iter().any(|b| b.chat == nb.chat && rr(b.rect).intersects(r));
        let w = r.width() - 34.0 - 10.0 - if has_btn { BTN_W + 8.0 } else { 0.0 };
        match nb.ask.as_ref().and_then(|a| a.code.as_ref()) {
            Some(code) => {
                line(&p, r.min.x + 32.0, r.min.y + 13.0, &nb.text, FontId::proportional(11.0), *TEXT, w);
                line(&p, r.min.x + 32.0, r.max.y - 12.0, code, FontId::monospace(10.0), alpha(*DIM, 0.95), w);
            }
            None => {
                let g = fit(&p, &nb.text, FontId::proportional(11.0), alpha(*TEXT, 0.9), w, 2);
                let sz = g.size();
                p.galley(pos2(r.min.x + 32.0, r.center().y - sz.y / 2.0), g, *TEXT);
            }
        }
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Now(nb.chat.clone())) { out.push(a); } }
    }

    // projects with no chats: small chips at the bottom
    for q in &layout.quiet {
        let r = rr(q.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("quiet", &q.project)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!("{}No chats here yet. Click to start a chat in this project; right-click for more.", broken_tip(&q.broken)));
        // a small chip: grey dot + dim name (chip_w leaves 13 px left of the name, 6 px right)
        let hv = rsp.hovered();
        p.rect_filled(r, 6.0 * k, if hv { white(0.07) } else { white(0.025) });
        p.rect_stroke(r, 6.0 * k, Stroke::new(1.0, white(if hv { 0.16 } else { 0.07 })), StrokeKind::Inside);
        p.circle_filled(pos2(r.min.x + 7.0 * k, r.center().y), 2.5 * k, if q.broken.is_some() { BAD } else if hv { alpha(OK, 0.8) } else { Color32::from_rgb(0x3b, 0x41, 0x50) });
        let name = if q.name.is_empty() { "Other" } else { &q.name };
        line(&p, r.min.x + 13.0 * k, r.center().y, name, FontId::proportional(10.5 * k), if q.broken.is_some() { BAD } else if hv { *TEXT } else { alpha(*DIM, 0.9) }, r.width() - 18.0 * k);
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Quiet(q.project.clone())) { out.push(a); } }
        if !q.project.is_empty() { rsp.context_menu(|ui| project_menu(ui, &mut out, &q.project, &q.name, true)); }
    }
    if layout.more_done > 0 { p.text(pos2(resp.rect.max.x - X_P, resp.rect.max.y - 22.0), Align2::RIGHT_BOTTOM, format!("+ {} more planned", layout.more_done), FontId::proportional(10.5), alpha(*DIM, 0.7)); }

    // delete ✕ and close ✕ on chats, after the cards so they sit on top (sidebar rows show them while the pointer is on the row)
    for cb in &layout.chats {
        let (Some(d), del) = (cb.del.or(cb.close), cb.del.is_some()) else { continue };
        let d = rr(d);
        if !d.intersects(clip) { continue; }
        if side && !pointer.is_some_and(|q| rr(cb.rect).contains(q)) { continue; }
        let tip = if del { "Delete this chat from the dashboard (stops it if it is still open here; the transcript stays on disk)" } else { "Close this chat (stops its Claude process; type to it again to pick it back up)" };
        let rsp = ui.interact(d, idb.with((if del { "del" } else { "close" }, &cb.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip);
        let hot = rsp.hovered();
        if hot { p.rect_filled(d, 6.0 * k, alpha(BAD, 0.18)); }
        p.text(d.center(), Align2::CENTER_CENTER, if del { "×" } else { "✕" }, semibold((if del { 13.0 } else { 11.0 }) * k), if hot { BAD } else { alpha(*DIM, if side { 0.8 } else { 0.55 }) });
        if rsp.clicked() { if let Some(a) = layout.action_for(&if del { Hit::Delete(cb.id.clone()) } else { Hit::Close(cb.id.clone()) }) { out.push(a); } }
    }

    // "open beside" on sidebar rows, left of the ✕ while the pointer is on the row (also in the row's right-click menu): the chat opens in the second pane
    if side {
        for cb in &layout.chats {
            let r = rr(cb.rect);
            if !r.intersects(clip) || !pointer.is_some_and(|q| r.contains(q)) { continue; }
            let x = r.max.x - (SIDE_DEL + 3.0 + if cb.del.is_some() || cb.close.is_some() { SIDE_DEL + 3.0 } else { 0.0 }) * k;
            let d = Rect::from_min_size(pos2(x, r.center().y - SIDE_DEL * k / 2.0), vec2(SIDE_DEL * k, SIDE_DEL * k));
            let rsp = ui.interact(d, idb.with(("beside", &cb.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Open beside: this chat in the second pane");
            let hot = rsp.hovered();
            if hot { p.rect_filled(d, 5.0 * k, white(0.12)); }
            // a two-pane glyph, the right pane lit
            let g = Rect::from_center_size(d.center(), vec2(11.0, 9.0) * k);
            let col = if hot { *TEXT } else { alpha(*DIM, 0.85) };
            p.rect_filled(Rect::from_min_max(pos2(g.center().x, g.min.y), g.max), 1.5 * k, alpha(col, 0.55));
            p.rect_stroke(g, 1.5 * k, Stroke::new(1.0, col), StrokeKind::Inside);
            if rsp.clicked() { out.push(HomeAction::OpenBeside(cb.id.clone())); }
        }
    }

    // link pips (remove) after cards so they sit on top
    for (pip, lk) in &link_pips {
        let rsp = ui.interact(*pip, idb.with(("link", &lk.a, &lk.b)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let hot = rsp.hovered();
        p.rect_filled(*pip, 9.0 * k, Color32::from_rgb(0x14, 0x17, 0x1f));
        p.rect_stroke(*pip, 9.0 * k, Stroke::new(1.0, alpha(LINK, if hot { 1.0 } else { 0.7 })), StrokeKind::Inside);
        let label = if hot { "×".to_string() } else { format!("{}", lk.budget) };
        p.text(pip.center(), Align2::CENTER_CENTER, label, semibold((if pip.width() < 20.0 * k { 9.5 } else { 10.5 }) * k), LINK);
        let rsp = rsp.on_hover_text(format!("Chats talking with each other · {} of {} messages left. Click to remove the link.", lk.budget, lk.max_budget));
        if rsp.clicked() { out.push(HomeAction::RemoveLink { a: lk.a.clone(), b: lk.b.clone() }); }
    }

    // link dots + drag (in the sidebar the dot is the chat's status dot)
    for cb in &layout.chats {
        let c_ = at(cb.dot);
        if !rr(cb.rect).intersects(clip) { continue; }
        let drect = Rect::from_center_size(c_, vec2(DOT_R * 2.0, DOT_R * 2.0) * k);
        let dr = ui.interact(drect, idb.with(("dot", &cb.id)), Sense::click_and_drag());
        let dr = dr.on_hover_cursor(CursorIcon::Grab).on_hover_text("Drag to another chat to let them talk");
        if dr.drag_started() { st.drag_begin(layout, cb.dot); }
        if dr.dragged() { if let Some(q) = ui.input(|i| i.pointer.interact_pos()) { st.drag_move(q - off); } }
        if dr.drag_stopped() {
            let q = ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()));
            match q { Some(q) => { if let Some(a) = st.drag_end(layout, q - off) { out.push(a); } } None => st.drag_cancel() }
        }
        let is_src = st.drag.as_ref().is_some_and(|d| d.from == cb.id);
        let hot = dr.hovered() || is_src || drop_target.as_deref() == Some(cb.id.as_str());
        let ring = if st.drag.is_some() { GOLD } else { LINK }; // gold only while a link is being dragged
        if side {
            let col = status_color(cb.status, cb.failed);
            if cb.status == Status::Work && !cb.waiting { animate = true; let pulse = 0.5 + 0.5 * (time * 3.0).sin(); p.circle_filled(c_, (5.5 + pulse * 1.5) * k, alpha(col, 0.10 + 0.08 * pulse)); }
            if hot { p.circle_filled(c_, 8.0 * k, alpha(ring, 0.16)); }
            p.circle_filled(c_, (if hot { 4.4 } else { 3.6 }) * k, col);
            if cb.linked || hot { p.circle_stroke(c_, 5.6 * k, Stroke::new(1.3 * k.sqrt(), if hot { ring } else { LINK })); }
        } else {
            let r = if hot { 5.5 } else { 3.6 };
            if hot { p.circle_filled(c_, 9.0, alpha(ring, 0.16)); }
            p.circle_filled(c_, r, if hot { ring } else if cb.linked { LINK } else { Color32::from_rgb(0x1a, 0x1d, 0x26) });
            if !(cb.linked || hot) { p.circle_stroke(c_, r, Stroke::new(1.2, white(0.4))); }
        }
    }

    // buttons last: they sit on top of the cards they belong to
    for b in &layout.buttons {
        let r = rr(b.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("button", &b.chat)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        p.rect_filled(r, 8.0, alpha(YOU, if rsp.hovered() { 0.32 } else { 0.18 }));
        p.rect_stroke(r, 8.0, Stroke::new(1.0, alpha(YOU, 0.7)), StrokeKind::Inside);
        p.text(r.center(), Align2::CENTER_CENTER, match b.kind { ButtonKind::Allow => "Allow", ButtonKind::Open => "Open", ButtonKind::Answer => "Answer" }, semibold(11.0), YOU);
        // the card has no room for the request: it shows at once on hover
        let rsp = match b.kind {
            ButtonKind::Allow => { if rsp.hovered() || rsp.has_focus() { rsp.show_tooltip_text(format!("Allow it now:\n{}", b.tip)); } rsp }
            ButtonKind::Open => rsp.on_hover_text(format!("{}\n{}", open_tip(&b.request_id), b.tip)),
            ButtonKind::Answer => rsp,
        };
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Button(b.chat.clone(), b.kind, b.request_id.clone())) { out.push(a); } }
    }

    // drag line (gold, dashed) from the source dot to the pointer / snapped target
    if let Some((from, to, snapped)) = st.drag_preview(layout) {
        let route = if side { side_route_k(at(from), at(to), 0, k) } else { link_route(at(from), at(to), 0) };
        let pts = flatten(&route, FIBRE_STEPS);
        poly(&p, pts.clone(), Stroke::new(6.0 * k, alpha(GOLD, 0.08)));
        draw_dashed_k(&p, &pts, GOLD, 1.8 * k.sqrt(), (time * 20.0) % (10.0 * k), k);
        p.circle_filled(at(to), (if snapped.is_some() { 5.0 } else { 3.5 }) * k, GOLD);
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        animate = true;
    }

    // cancel: Esc, or the button is no longer down (focus lost, released elsewhere)
    if st.drag.is_some() && (ui.input(|i| i.key_pressed(Key::Escape)) || !ui.input(|i| i.pointer.any_down())) { st.drag_cancel(); }

    if animate && ui.is_rect_visible(resp.rect) { crate::look::anim_repaint(ui.ctx()); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    fn f() -> Fibre { Fibre { from: pos2(0.0, 0.0), c1: pos2(50.0, 0.0), c2: pos2(50.0, 100.0), to: pos2(100.0, 100.0), kind: FibreKind::Work } }

    #[test]
    fn your_turn_words_never_push_the_tree_out() {
        let t = |words: &str| TurnLine { chat: "c".into(), title: "t".into(), project_name: "p".into(), reason: "your reply".into(), words: words.into(), kind: TurnKind::Reply, request_id: None, tip: String::new() };
        let (one, two) = (TURN_H, TURN_H + TURN_WORDS_H);
        assert_eq!(turn_heights(&[t("a"), t(""), t("b")], 350.0), [two, one, two]);
        // fourteen chats: no line has a second row past half the column
        let h = turn_heights(&vec![t("a"); 14], 450.0);
        assert_eq!((h[0], h[13]), (two, one));
        assert!(h.iter().map(|h| h + TURN_GAP).sum::<f32>() <= 450.0);
        assert!(turn_heights(&vec![t("a"); 14], 150.0).iter().all(|h| *h == one));
    }

    #[test]
    fn many_your_turn_lines_scroll_in_half_the_column() {
        let pitch = TURN_H + TURN_GAP;
        // few chats: every line shows, nothing scrolls
        assert_eq!(turn_cap(&[TURN_H; 3], turn_limit(900.0, None), false), 3.0 * pitch);
        // nineteen chats: at most half the column, and the last line in sight is cut in its middle
        let cap = turn_cap(&[TURN_H; 19], turn_limit(900.0, None), false);
        assert!(cap <= 450.0 && cap > 450.0 - pitch, "{cap}");
        assert_eq!((cap - 2.0) % pitch, TURN_H / 2.0);
        // a very low column still shows a line and a half; one line is never cut
        assert_eq!(turn_cap(&[TURN_H; 19], turn_limit(40.0, None), false), 2.0 + pitch + TURN_H / 2.0);
        assert_eq!(turn_cap(&[TURN_H], turn_limit(40.0, None), false), pitch);
    }

    #[test]
    fn a_dragged_your_turn_height_is_kept_within_the_column() {
        // shorter or longer than half, to the pixel
        for h in [70.0, 555.0] { assert_eq!(turn_cap(&[TURN_H; 19], turn_limit(900.0, Some(h)), true), h); }
        // never under one line, and the tree keeps its least height; also in a column too low for both
        assert_eq!(turn_limit(900.0, Some(1.0)), TURN_MIN);
        assert_eq!(turn_limit(900.0, Some(5000.0)), 900.0 - TREE_MIN);
        assert_eq!(turn_limit(50.0, Some(300.0)), TURN_MIN);
        // pulled past two lines that fit: automatic, not a height that fills the column once many wait; past many lines: all of them
        assert_eq!(turn_drag(800.0, 900.0, 92.0), None);
        assert_eq!(turn_drag(50.0, 900.0, 92.0), Some(50.0));
        assert_eq!(turn_drag(800.0, 900.0, 600.0), Some(600.0));
        // no empty room under a few lines
        assert_eq!(turn_cap(&[TURN_H; 2], turn_limit(900.0, Some(500.0)), true), 2.0 * TURN_MIN);
    }

    #[test]
    fn flatten_hits_ends_and_stays_in_bounds() {
        let pts = flatten(&f(), 20);
        assert_eq!(pts.len(), 21);
        assert!((pts[0] - pos2(0.0, 0.0)).length() < 1e-3 && (pts[20] - pos2(100.0, 100.0)).length() < 1e-3);
        let b = fibre_bounds(&f());
        assert!(pts.iter().all(|p| b.contains(*p)));
        assert_eq!(flatten(&f(), 0).len(), 2);
    }

    #[test]
    fn dashes_terminate_for_any_offset() {
        let pts = [pos2(0.0, 0.0), pos2(700.0, 300.0), pos2(1500.0, 20.0)];
        for i in 0..4000 { let o = i as f32 * 0.0025 + 5.999_999; assert!(dash_segments(&pts, 6.0, 4.0, o).len() < 2000); assert!(dash_segments(&pts, 6.0, 4.0, 10.0 - 1e-6 * i as f32).len() < 2000); }
    }

    #[test]
    fn dashes_cover_expected_length() {
        let pts = [pos2(0.0, 0.0), pos2(100.0, 0.0)];
        let segs = dash_segments(&pts, 6.0, 4.0, 0.0);
        assert_eq!(segs.len(), 10);
        let total: f32 = segs.iter().map(|(a, b)| (*b - *a).length()).sum();
        assert!((total - 60.0).abs() < 1e-3);
        // starting inside a gap shifts the first dash
        let s2 = dash_segments(&pts, 6.0, 4.0, 8.0);
        assert!((s2[0].0.x - 2.0).abs() < 1e-3);
        // dashes continue across a polyline corner and never exceed the total path length
        let bent = [pos2(0.0, 0.0), pos2(5.0, 0.0), pos2(5.0, 20.0)];
        let t: f32 = dash_segments(&bent, 6.0, 4.0, 0.0).iter().map(|(a, b)| (*b - *a).length()).sum();
        assert!(t > 0.0 && t <= 25.0);
        assert!(dash_segments(&pts[..1], 6.0, 4.0, 0.0).is_empty());
        assert!(dash_segments(&pts, 0.0, 4.0, 0.0).is_empty());
    }

    #[test]
    fn light_moves_and_wraps() {
        for k in 0..200 { let t = light_t(k as f32 * 0.37, 0.3, 0.9); assert!((0.0..1.0).contains(&t)); }
        assert!(light_t(1.0, 0.25, 0.0) > light_t(0.0, 0.25, 0.0));
        assert!((0.0..1.0).contains(&light_t(-3.0, 0.5, 0.2)));
        let p = fibre_phase(&f());
        assert!((0.0..1.0).contains(&p));
    }

    #[test]
    fn only_active_fibres_glow() {
        assert!(has_light(FibreKind::Need) && has_light(FibreKind::Work));
        assert!(!has_light(FibreKind::Done) && !has_light(FibreKind::Thread) && !has_light(FibreKind::Plan) && !has_light(FibreKind::Fail));
        assert_ne!(status_color(Status::Need, false), status_color(Status::Need, true));
    }

    #[test]
    fn summaries_and_subtitles() {
        let mut pb = ProjectBox { path: "p".into(), name: "P".into(), rect: Rect::ZERO, bottom: 0.0, needs: 2, working: 0, waiting: 0, finished: 4, planned: 1, unseen: 0, quiet: false, selected: false, folded: false, git: None, broken: None, scale: 1.0 };
        let v: Vec<String> = summary_pieces(&pb).into_iter().map(|x| x.0).collect();
        assert_eq!(v, ["2 need you", "4 done", "1 planned"]);
        pb.needs = 0; pb.finished = 0; pb.planned = 0;
        assert_eq!(summary_pieces(&pb), vec![("quiet".to_string(), Status::Done)]);
        let c = ChatBox { id: "a".into(), project: "p".into(), project_name: "Proj".into(), area: "x".into(), title: "t".into(), part: "ui".into(), status: Status::Work, wait: String::new(), waiting: false, failed: false, del: None, close: None, cwd: String::new(), remote: None, rect: Rect::ZERO, dot: Pos2::ZERO, age: "now".into(), spend: Some("$1.50".into()), model: Some("opus".into()), selected: false, linked: false, changed: 0, credit: false, unseen: false, agents: 0, wait_short: String::new(), closed: false, row_model: None };
        assert_eq!(card_sub(&c, false), "ui · opus · $1.50");
        assert_eq!(card_sub(&c, true), "Proj · ui · opus · $1.50");
    }

    #[test]
    fn git_words_are_grey_and_shrink() {
        let g = |changed, ahead, behind| GitLine { branch: "main".into(), changed, ahead, behind, upstream: true, gone: false, ask: false, far: false };
        let t = |g: &GitLine, short| git_words(g, short).into_iter().map(|w| (w.1, w.2)).collect::<Vec<_>>();
        assert_eq!(t(&g(6, 0, 3), false), [("6 files".to_string(), *DIM), ("3".to_string(), GIT_PULL)]);
        assert_eq!(t(&g(1, 2, 0), false), [("1 file".to_string(), *DIM), ("2".to_string(), GIT_PUSH)]);
        assert_eq!(t(&g(6, 1, 2), true), [("6".to_string(), *DIM), ("1".to_string(), BAD), ("2".to_string(), BAD)]);
        assert_eq!(git_words(&g(0, 0, 0), false)[0].0, Some(Mark::Check));
    }

    #[test]
    fn git_words_of_a_branch_not_on_the_remote() {
        let g = |changed| GitLine { branch: "feat".into(), changed, ahead: 0, behind: 0, upstream: true, gone: true, ask: false, far: false };
        let up = (Some(Mark::Up), String::new(), GIT_PUSH);
        assert_eq!(git_words(&g(0), false), std::slice::from_ref(&up), "to push, not in sync");
        assert_eq!(git_words(&g(6), false), [(None, "6 files".to_string(), *DIM), up]);
        // the row keeps room for the arrow (8 px drawn, 4 px off the right edge)
        let files = GitLine { gone: false, ..g(6) };
        assert!(g(0).zone_w() >= 8.0 + 4.0 && g(6).zone_w() >= files.zone_w() + 8.0 + GIT_GAP);
    }

    /// The red mark on a project whose board an error stopped: a pill on its row, also a narrow one; a project with no chats is a chip that knows it too.
    #[test]
    fn a_board_an_error_stopped_shows_in_the_project_list() {
        let (mut snap, asks) = crate::home_demo::demo_by_name("home").unwrap();
        let st = HomeState::default();
        let before = build(&snap, &asks, &st, 1400.0, 0.0);
        let (row, chip) = (before.projects[0].path.clone(), before.quiet[0].project.clone());
        assert!(before.projects.iter().all(|p| p.broken.is_none()) && before.quiet.iter().all(|q| q.broken.is_none()));
        for p in [&row, &chip] { snap.board_auto.broken.insert(p.clone(), "Step 2 appears twice".into()); }
        let l = build(&snap, &asks, &st, 1400.0, 0.0);
        assert_eq!(l.projects.iter().filter(|p| p.broken.is_some()).map(|p| &p.path).collect::<Vec<_>>(), [&row]);
        assert_eq!(l.quiet.iter().filter(|q| q.broken.is_some()).map(|q| &q.project).collect::<Vec<_>>(), [&chip]);
        for (short, word) in [(false, "board error"), (true, "!")] {
            let first = project_pills(&l.projects[0], short).remove(0);
            assert_eq!((first.0.as_str(), status_color(first.1, first.2)), (word, BAD));
        }
        assert!(broken_tip(&l.projects[0].broken).contains("Step 2 appears twice") && broken_tip(&None).is_empty());
    }
    #[test]
    fn git_words_of_a_folder_that_isnt_trusted() {
        for (far, word) in [(false, "trust?"), (true, "git off")] {
        let w = git_words(&GitLine { branch: "main".into(), changed: 0, ahead: 0, behind: 0, upstream: false, gone: false, ask: true, far }, true);
        assert_eq!(w.iter().map(|w| w.1.as_str()).collect::<Vec<_>>(), [word]);
        }
    }
    #[test]
    fn git_words_of_a_branch_with_no_remote() {
        let g = |changed| GitLine { branch: "local".into(), changed, ahead: 0, behind: 0, upstream: false, gone: false, ask: false, far: false };
        for short in [false, true] {
            let w = git_words(&g(0), short);
            assert!(w.len() == 1 && w.iter().all(|w| w.0.is_some() && w.0 != Some(Mark::Check)), "something to click, but not the in-sync check: {w:?}");
        }
        assert_eq!(git_words(&g(6), false), [(None, "6 files".to_string(), *DIM)]);
    }

    #[test]
    fn narrow_sidebar_with_long_names_paints() {
        let ctx = egui::Context::default();
        let (snap, asks) = crate::home_demo::demo_by_name("home-long").unwrap();
        for (scale, width) in [(1.0, SIDE_W_MIN), (1.2, 210.0), (1.8, SIDE_W_MIN), (1.2, 324.0)] {
            let mut st = HomeState { unseen: snap.sessions.iter().map(|s| s.session_id.clone()).collect(), ..Default::default() };
            let layout = build_dims(&snap, &asks, &st, 1400.0, 0.0, &Dims { scale, width });
            let mut fo = ctx.run_ui(egui::RawInput::default(), |ui| { assert!(show(ui, &layout, &mut st).is_empty()); }); fo.textures_delta.clear();
        }
    }

    #[test]
    fn working_rows_say_what_the_chat_does() {
        let (snap, asks) = crate::home_demo::demo_by_name("home").unwrap();
        let mut st = HomeState::default();
        let l = build(&snap, &asks, &st, 1400.0, 0.0);
        let said = crate::buildq::Said::default();
        let chat = |name: &str| l.chats.iter().find(|c| c.title == name).unwrap();
        for (name, w) in [("Erosion pass", Some("building 41%")), ("Patrol + chase", Some("2nd in line")), ("Wall jump", Some("testing")), ("HUD bars", Some("writing")), ("Adaptive music", Some("reading")), ("Cave noise", None), ("Biome map", None), ("Alert rules", None)] {
            assert_eq!(row_does(chat(name), &said, &st).as_deref(), w, "{name}");
        }
        let live = |name: &str| std::sync::Arc::new(std::collections::HashMap::from([(chat("Adaptive music").id.clone(), crate::chat::LiveView { name: name.into(), ..Default::default() })]));
        st.code_live = live("Edit");
        assert_eq!(row_does(chat("Adaptive music"), &said, &st).as_deref(), Some("writing"), "before its log has it");
        st.code_live = live("Bash");
        assert_eq!(row_does(chat("Adaptive music"), &said, &st).as_deref(), Some("reading"));
        // only a build that runs has output to open
        let _ = crate::buildq::take_output();
        for name in ["Patrol + chase", "Wall jump"] { assert_eq!(chat_click(&l, chat(name), &said, &st), Some(HomeAction::SelectChat(chat(name).id.clone()))); }
        assert_eq!(crate::buildq::take_output(), None);
        assert_eq!(chat_click(&l, chat("Erosion pass"), &said, &st), Some(HomeAction::OpenChat(chat("Erosion pass").id.clone())));
        assert_eq!(crate::buildq::take_output(), Some(chat("Erosion pass").id.clone()));
        assert!(row_tip(chat("Erosion pass")).contains("claude-opus-5-6"), "the model stays in the hover: {}", row_tip(chat("Erosion pass")));
    }

    #[test]
    fn show_runs_headless_on_demo_layout() {
        // paints the demo layouts without a window: catches panics and checks the drag plumbing returns no stray actions
        let ctx = egui::Context::default();
        for name in ["home", "home-empty", "home-one"] {
            let Some((snap, asks)) = crate::home_demo::demo_by_name(name) else { continue };
            for mode in [Mode::Tree, Mode::Status] {
                let mut st = HomeState { mode, ..Default::default() };
                st.fix_selection(&snap);
                let layout = build(&snap, &asks, &st, 1400.0, 0.0);
                let mut acts = vec![];
                let mut fo = ctx.run_ui(egui::RawInput::default(), |ui| { acts = your_turn(ui, &layout, &mut st); acts.extend(show(ui, &layout, &mut st)); }); fo.textures_delta.clear();
                assert!(acts.is_empty(), "{name} {mode:?}: {acts:?}");
                assert!(st.drag.is_none());
            }
        }
    }
}
