// Home view, tree part: paints the `home_layout::Layout` (columns, glowing fibres with moving light, cards, inline
// Allow/Answer on needs-you rows, status-mode columns, gold dashed chat links) and turns clicks and the link drag
// into `HomeAction`s. Never blocks, never touches the backend: the caller applies the actions (`HomeState::apply`
// for view-only ones, backend commands for the rest). Spec: mockups/redesign-7.html.
// Unverified without synthetic input: hover, click, drag from the left dot, Esc cancel (see the tests for the pure parts).
#![allow(dead_code)]
use crate::home_layout::*;
use crate::look::{alpha, semibold, white};
use crate::ui::{BAD, BUSY, DIM, DONE, MAYBE, OK, TEXT, YOU};
use eframe::egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Galley, Key, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui};
use eframe::egui::text::LayoutJob;
use std::sync::Arc;
use std::time::Duration;

/// Colour of the chat links and the drag line.
pub const GOLD: Color32 = Color32::from_rgb(0xe6, 0xbf, 0x5e);
const FIBRE_STEPS: usize = 28;

// ---------- pure helpers (tested)
pub fn status_color(s: Status, failed: bool) -> Color32 {
    if failed { return BAD; }
    match s { Status::Need => YOU, Status::Work => BUSY, Status::Wait => crate::look::CYAN, Status::Done => OK, Status::Planned => MAYBE }
}
pub fn fibre_color(k: FibreKind) -> Color32 {
    match k { FibreKind::Need => YOU, FibreKind::Work => BUSY, FibreKind::Done => OK, FibreKind::Plan => MAYBE, FibreKind::Thread => Color32::from_rgb(0x9a, 0xa3, 0xb8) }
}
/// Resting opacity of a fibre's core line.
fn fibre_core_alpha(k: FibreKind) -> f32 { match k { FibreKind::Need => 0.55, FibreKind::Work => 0.5, FibreKind::Plan => 0.32, FibreKind::Done => 0.26, FibreKind::Thread => 0.14 } }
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

/// Second line of a chat card: project (status mode only), part, model, tokens.
pub fn card_sub(c: &ChatBox, status_mode: bool) -> String {
    let mut v: Vec<String> = vec![];
    if status_mode && !c.project_name.is_empty() { v.push(c.project_name.clone()); }
    if !c.part.is_empty() { v.push(c.part.clone()); }
    if let Some(m) = &c.model { if !m.is_empty() { v.push(m.clone()); } }
    if let Some(t) = c.tokens { if t > 0 { v.push(format!("{} tokens", exact_count(t))); } }
    v.join(" · ")
}

/// "2 need you", "1 working", "4 done", "3 planned" for a project box, in that order; ("quiet", Done) when all zero.
pub fn summary_pieces(p: &ProjectBox) -> Vec<(String, Status)> {
    let mut v = vec![];
    if p.needs > 0 { v.push((format!("{} need you", p.needs), Status::Need)); }
    if p.working > 0 { v.push((format!("{} working", p.working), Status::Work)); }
    if p.waiting > 0 { v.push((format!("{} waiting", p.waiting), Status::Wait)); }
    if p.finished > 0 { v.push((format!("{} done", p.finished), Status::Done)); }
    if p.planned > 0 { v.push((format!("{} planned", p.planned), Status::Planned)); }
    if v.is_empty() { v.push(("quiet".into(), Status::Done)); }
    v
}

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
fn poly(p: &Painter, pts: Vec<Pos2>, stroke: Stroke) { p.add(Shape::line(pts, stroke)); }

/// The small drawn signs of a git badge: changed files, commits to push, commits to pull, in sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark { Dot, Up, Down, Check }
/// Colour of the three git counts (the same in the tree and the popover).
pub const GIT_CHANGED: Color32 = YOU;
pub const GIT_PUSH: Color32 = BUSY;
pub const GIT_PULL: Color32 = MAYBE;
/// A tinted count badge (sign + number, several in one for "diverged") whose right edge is at `right`. Returns its width.
pub fn git_badge(p: &Painter, right: f32, cy: f32, parts: &[(Mark, Option<u32>)], col: Color32) -> f32 {
    let font = semibold(10.0);
    let gs: Vec<Option<Arc<Galley>>> = parts.iter().map(|(_, n)| n.map(|n| p.layout_no_wrap(n.to_string(), font.clone(), col))).collect();
    let w: f32 = 10.0 + gs.iter().map(|g| 8.0 + g.as_ref().map_or(0.0, |g| g.size().x + 2.0)).sum::<f32>() + 5.0 * (parts.len() as f32 - 1.0).max(0.0);
    let r = Rect::from_min_size(pos2(right - w, cy - 7.5), vec2(w, 15.0));
    p.rect_filled(r, 5.0, alpha(col, 0.14));
    let mut x = r.min.x + 5.0;
    let s = Stroke::new(1.3, col);
    for ((m, _), g) in parts.iter().zip(gs) {
        let c = pos2(x + 4.0, cy);
        match m {
            Mark::Dot => { p.circle_filled(c, 2.6, col); }
            Mark::Up => { p.line_segment([pos2(c.x, c.y + 3.5), pos2(c.x, c.y - 3.5)], s); poly(p, vec![pos2(c.x - 2.6, c.y - 0.9), pos2(c.x, c.y - 3.5), pos2(c.x + 2.6, c.y - 0.9)], s); }
            Mark::Down => { p.line_segment([pos2(c.x, c.y - 3.5), pos2(c.x, c.y + 3.5)], s); poly(p, vec![pos2(c.x - 2.6, c.y + 0.9), pos2(c.x, c.y + 3.5), pos2(c.x + 2.6, c.y + 0.9)], s); }
            Mark::Check => { poly(p, vec![pos2(c.x - 3.0, c.y), pos2(c.x - 0.8, c.y + 2.4), pos2(c.x + 3.2, c.y - 2.6)], s); }
        }
        x += 8.0;
        if let Some(g) = g { let gw = g.size().x; p.galley(pos2(x + 2.0, cy - g.size().y / 2.0), g, col); x += gw + 2.0; }
        x += 5.0;
    }
    w
}
/// The badges of a git line, painted right to left from `right`: changed, to push, to pull (one red badge when diverged), or a check. Returns the x left of them.
pub fn git_badges(p: &Painter, right: f32, cy: f32, g: &GitLine) -> f32 {
    let mut x = right;
    if g.ahead > 0 && g.behind > 0 { x -= git_badge(p, x, cy, &[(Mark::Up, Some(g.ahead)), (Mark::Down, Some(g.behind))], BAD) + 4.0; }
    else {
        if g.behind > 0 { x -= git_badge(p, x, cy, &[(Mark::Down, Some(g.behind))], GIT_PULL) + 4.0; }
        if g.ahead > 0 { x -= git_badge(p, x, cy, &[(Mark::Up, Some(g.ahead))], GIT_PUSH) + 4.0; }
    }
    if g.changed > 0 { x -= git_badge(p, x, cy, &[(Mark::Dot, Some(g.changed as u32))], GIT_CHANGED) + 4.0; }
    if g.changed == 0 && g.ahead == 0 && g.behind == 0 { x -= git_badge(p, x, cy, &[(Mark::Check, None)], OK) + 4.0; }
    x
}

fn draw_fibre(p: &Painter, f: &Fibre, phase: f32, time: f32, animate: &mut bool) {
    let col = fibre_color(f.kind);
    let pts = flatten(f, FIBRE_STEPS);
    if f.kind != FibreKind::Thread { poly(p, pts.clone(), Stroke::new(4.5, alpha(col, 0.05))); }
    poly(p, pts.clone(), Stroke::new(if f.kind == FibreKind::Thread { 1.0 } else { 1.4 }, alpha(col, fibre_core_alpha(f.kind))));
    if has_light(f.kind) {
        *animate = true;
        let t = light_t(time, if f.kind == FibreKind::Need { 0.22 } else { 0.32 }, phase);
        // short bright trail ending at the light
        let trail: Vec<Pos2> = (0..=6).map(|i| f.at((t - 0.07 * (6 - i) as f32 / 6.0).max(0.0))).collect();
        for (i, w) in trail.windows(2).enumerate() { p.line_segment([w[0], w[1]], Stroke::new(1.8, alpha(col, 0.15 + 0.7 * (i as f32 + 1.0) / 6.0))); }
        let head = f.at(t);
        p.circle_filled(head, 5.0, alpha(col, 0.12));
        p.circle_filled(head, 2.1, alpha(Color32::WHITE, 0.9));
    }
}

fn draw_dashed(p: &Painter, pts: &[Pos2], col: Color32, width: f32, offset: f32) {
    for (a, b) in dash_segments(pts, 6.0, 4.0, offset) { p.line_segment([a, b], Stroke::new(width, col)); }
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
fn project_menu(ui: &mut Ui, out: &mut Vec<HomeAction>, path: &str, name: &str, _movable: bool) {
    if ui.button("Open folder").clicked() { out.push(HomeAction::OpenFolder(path.to_string())); ui.close(); }
    if ui.button("New chat here").clicked() { out.push(HomeAction::NewChat { project: Some(path.to_string()) }); ui.close(); }
    if ui.button("Add area…").clicked() { out.push(HomeAction::EditArea { project: path.to_string(), path: None }); ui.close(); }
    if ui.button("Rename…").clicked() { out.push(HomeAction::RenameProject { path: path.to_string(), name: name.to_string() }); ui.close(); }
    ui.separator();
    for (label, dir) in [("Move to top", -2), ("Move up", -1), ("Move down", 1), ("Move to bottom", 2)] {
        if ui.button(label).clicked() { out.push(HomeAction::MoveProject { path: path.to_string(), dir }); ui.close(); }
    }
    ui.separator();
    if ui.button("Remove from dashboard").clicked() { out.push(HomeAction::RemoveProject(path.to_string())); ui.close(); }
}

/// Is `area` a real topic of `project` (so it can be renamed / deleted)?
pub fn is_topic(l: &Layout, project: &str, area: &str) -> bool { !area.is_empty() && l.area_names.get(project).is_some_and(|v| v.iter().any(|n| n.eq_ignore_ascii_case(area))) }

// ---------- the painter
/// Paint the layout inside `ui` (allocates `layout.size`; put it in a scroll area) and return what the user did.
/// `st` is only touched for the link drag (`drag_begin/move/end/cancel`); selection etc. is for the caller to `apply`.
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
    let mut animate = false;

    if let Some(id) = st.scroll_to.take() { if let Some(c) = layout.chat(&id) { ui.scroll_to_rect(rr(c.rect).expand2(vec2(0.0, 24.0)), None); } }

    // headers
    for h in &layout.headers {
        let pos = at(h.pos);
        let mut x = pos.x;
        if let Some(s) = h.status { let c = status_color(s, false); p.circle_filled(pos2(x + 4.0, pos.y + 6.0), 3.5, c); x += 14.0; }
        let g = p.layout_no_wrap(h.label.to_uppercase(), semibold(10.5), alpha(DIM, 0.9));
        let w = g.size().x;
        p.galley(pos2(x, pos.y), g, DIM);
        if let Some(n) = h.count { p.text(pos2(x + w + 8.0, pos.y), Align2::LEFT_TOP, n.to_string(), FontId::proportional(10.5), alpha(DIM, 0.6)); }
    }
    if layout.links_hidden > 0 { p.text(at(pos2(layout.size.x - X_P, 12.0)), Align2::RIGHT_TOP, format!("{} link{} hidden (folded)", layout.links_hidden, if layout.links_hidden == 1 { "" } else { "s" }), FontId::proportional(10.5), alpha(DIM, 0.6)); }
    if layout.no_match { p.text(at(pos2(X_P, TOP + 8.0)), Align2::LEFT_TOP, "No chats match the search or filters.", FontId::proportional(13.0), alpha(DIM, 0.8)); }
    if layout.empty { p.text(at(pos2(X_P, TOP + 8.0)), Align2::LEFT_TOP, "No chats yet. Start one from the + button.", FontId::proportional(13.0), alpha(DIM, 0.8)); }

    // fibres
    for f in &layout.fibres { if rr(fibre_bounds(f)).intersects(clip) { let g = Fibre { from: at(f.from), c1: at(f.c1), c2: at(f.c2), to: at(f.to), kind: f.kind }; draw_fibre(&p, &g, fibre_phase(f), time, &mut animate); } }

    // drop target highlight during a drag
    let preview = st.drag_preview(layout);
    let drop_target = preview.as_ref().and_then(|(_, _, t)| t.clone());

    // projects (drag one up/down to reorder)
    let (mut proj_drag, mut proj_drop): (Option<String>, Option<(String, f32)>) = (None, None);
    for pb in &layout.projects {
        let r = rr(pb.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("project", &pb.path)), if status_mode || pb.path.is_empty() { Sense::click() } else { Sense::click_and_drag() }).on_hover_cursor(CursorIcon::PointingHand);
        let hot = pb.needs > 0;
        let top = if hot { YOU } else if pb.working > 0 { BUSY } else { DONE };
        p.rect_filled(r, 12.0, if pb.selected { white(0.08) } else if rsp.hovered() { white(0.055) } else { white(0.035) });
        p.rect_stroke(r, 12.0, Stroke::new(1.0, if pb.selected { alpha(top, 0.7) } else { alpha(top, 0.28) }), StrokeKind::Inside);
        let name = if pb.name.is_empty() { "Other" } else { &pb.name };
        line(&p, r.min.x + 14.0, r.min.y + 20.0, name, semibold(13.5), TEXT, r.width() - 26.0);
        let mut x = r.min.x + 14.0;
        let cy = r.min.y + 40.0;
        for (i, (t, s)) in summary_pieces(pb).iter().enumerate() {
            if i > 0 { x += line(&p, x, cy, " · ", FontId::proportional(10.5), alpha(DIM, 0.6), 20.0); }
            let lim = r.max.x - if pb.path.is_empty() { 10.0 } else { 68.0 };
            if x > lim - 10.0 { break; }
            x += line(&p, x, cy, t, FontId::proportional(10.5), status_color(*s, false), lim - x);
        }
        if !pb.path.is_empty() {
            let ar = rr(add_area_rect(pb.rect));
            let arsp = ui.interact(ar, idb.with(("addarea", &pb.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Add an area to this project");
            let hot = arsp.hovered();
            p.rect_filled(ar, 7.0, alpha(OK, if hot { 0.16 } else { 0.06 }));
            p.rect_stroke(ar, 7.0, Stroke::new(1.0, alpha(OK, if hot { 0.55 } else { 0.28 })), StrokeKind::Inside);
            p.text(ar.center(), Align2::CENTER_CENTER, "+ Area", semibold(10.0), alpha(OK, if hot { 1.0 } else { 0.85 }));
            if arsp.clicked() { if let Some(a) = layout.action_for(&Hit::AddArea(pb.path.clone())) { out.push(a); } }
        }
        if let Some(g) = &pb.git {
            let gr = rr(git_rect(pb.rect));
            let grsp = ui.interact(gr, idb.with(("git", &pb.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Git: files changed, commits to push, commits to pull");
            let open = st.git_pop.as_ref().is_some_and(|x| x.project == pb.path);
            p.line_segment([pos2(r.min.x + 12.0, gr.min.y + 1.0), pos2(r.max.x - 12.0, gr.min.y + 1.0)], Stroke::new(1.0, white(0.07)));
            if grsp.hovered() || open { p.rect_filled(Rect::from_min_max(pos2(gr.min.x + 5.0, gr.min.y + 4.0), pos2(gr.max.x - 5.0, gr.max.y - 3.0)), 6.0, white(if open { 0.08 } else { 0.05 })); }
            let cy = gr.center().y + 1.0;
            let x = git_badges(&p, r.max.x - 10.0, cy, g);
            // branch sign (a line that turns right) + name
            let bc = alpha(DIM, 0.7);
            poly(&p, vec![pos2(r.min.x + 15.0, cy - 5.0), pos2(r.min.x + 15.0, cy + 1.0), pos2(r.min.x + 17.5, cy + 3.0), pos2(r.min.x + 22.0, cy + 3.0)], Stroke::new(1.2, bc));
            let bx = r.min.x + 27.0;
            let name_w = line(&p, bx, cy, &g.branch, FontId::monospace(10.0), alpha(DIM, 0.9), (x - bx - 4.0).max(16.0));
            if !g.upstream && x - bx - name_w > 62.0 { p.text(pos2(x - 2.0, cy), Align2::RIGHT_CENTER, "no remote", FontId::proportional(9.5), alpha(DIM, 0.6)); }
            if grsp.clicked() { if let Some(a) = layout.action_for(&Hit::Git(pb.path.clone())) { out.push(a); } }
            if open { if let Some(gp) = &mut st.git_pop { gp.anchor = gr; } }
        }
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Project(pb.path.clone())) { out.push(a); } }
        if rsp.dragged() { ui.set_cursor_icon(CursorIcon::Grabbing); proj_drag = Some(pb.path.clone()); }
        if rsp.drag_stopped() { proj_drop = ui.input(|i| i.pointer.latest_pos()).map(|q| (pb.path.clone(), q.y - off.y)); }
        if !pb.path.is_empty() { rsp.context_menu(|ui| project_menu(ui, &mut out, &pb.path, &pb.name, true)); }
    }

    if let Some(from) = &proj_drag {
        if let Some((_, ly)) = ui.input(|i| i.pointer.latest_pos()).and_then(|q| layout.project_drop(from, q.y - off.y)) {
            p.line_segment([at(pos2(X_P, ly)), at(pos2(X_P + W_P, ly))], Stroke::new(2.5, GOLD));
        }
    }
    if let Some((from, y)) = proj_drop { if let Some((before, _)) = layout.project_drop(&from, y) { out.push(HomeAction::MoveProjectBefore { path: from, before }); } }

    // areas
    for ab in &layout.areas {
        let r = rr(ab.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("area", &ab.project, &ab.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let c = status_color(ab.status, false);
        p.rect_filled(r, 9.0, if rsp.hovered() { white(0.07) } else { white(0.04) });
        p.rect_stroke(r, 9.0, Stroke::new(1.0, alpha(c, 0.3)), StrokeKind::Inside);
        p.circle_filled(pos2(r.min.x + 10.0, r.center().y), 3.0, c);
        let cnt = ab.count.to_string();
        p.text(pos2(r.max.x - 9.0, r.center().y), Align2::RIGHT_CENTER, &cnt, FontId::proportional(10.5), alpha(DIM, 0.7));
        let tok = if ab.tokens > 0 { p.text(pos2(r.max.x - 9.0 - p.layout_no_wrap(cnt.clone(), FontId::proportional(10.5), DIM).size().x - 8.0, r.center().y), Align2::RIGHT_CENTER, crate::util::fmt_tokens(ab.tokens), FontId::proportional(10.0), alpha(DIM, 0.6)).width() + 8.0 } else { 0.0 };
        line(&p, r.min.x + 20.0, r.center().y, &ab.label, semibold(11.5), TEXT, r.width() - 46.0 - tok);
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

    // gold links under the cards' dots (drawn before cards so the cards stay readable)
    let mut link_pips: Vec<(Rect, &LinkRoute)> = vec![];
    for lk in &layout.links {
        let route = Fibre { from: at(lk.route.from), c1: at(lk.route.c1), c2: at(lk.route.c2), to: at(lk.route.to), kind: lk.route.kind };
        if !fibre_bounds(&route).intersects(clip) { continue; }
        let pts = flatten(&route, FIBRE_STEPS);
        poly(&p, pts.clone(), Stroke::new(5.0, alpha(GOLD, 0.06)));
        draw_dashed(&p, &pts, alpha(GOLD, 0.8), 1.5, 0.0);
        link_pips.push((Rect::from_center_size(route.at(0.5), vec2(26.0, 18.0)), lk));
    }

    // retract / drop-down line above each project's chats
    for bar in &layout.bars {
        let r = rr(bar.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("bar", &bar.key)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if bar.collapsed { "Drop down this project's chats" } else { "Retract this project's chats" });
        let hot = rsp.hovered();
        if bar.collapsed {
            p.rect_filled(r, 9.0, if hot { white(0.07) } else { white(0.035) });
            p.rect_stroke(r, 9.0, Stroke::new(1.0, white(if hot { 0.22 } else { 0.12 })), StrokeKind::Inside);
            p.text(r.center(), Align2::CENTER_CENTER, format!("▾  {} chat{} · drop down", bar.count, if bar.count == 1 { "" } else { "s" }), FontId::proportional(10.5), alpha(DIM, if hot { 1.0 } else { 0.85 }));
        } else {
            let line_r = Rect::from_center_size(r.center(), vec2(r.width(), if hot { 3.5 } else { 2.5 }));
            p.rect_filled(line_r, 2.0, Color32::from_white_alpha(if hot { 70 } else { 26 }));
        }
        if rsp.clicked() { out.push(HomeAction::ToggleArea(bar.key.clone())); }
    }

    // chats
    for cb in &layout.chats {
        let r = rr(cb.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("chat", &cb.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let c = status_color(cb.status, cb.failed);
        let fill = if cb.failed { alpha(c, 0.07) } else { match cb.status { Status::Need => alpha(c, 0.07), Status::Work => alpha(c, 0.05), _ => alpha(c, 0.03) } };
        if cb.selected { crate::look::radial_glow(&p, r.center(), vec2(r.width() * 0.7, r.height() * 1.4), c, 0.10); }
        p.rect_filled(r, 10.0, if rsp.hovered() { fill.gamma_multiply(1.5) } else { fill });
        let is_target = drop_target.as_deref() == Some(cb.id.as_str());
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
        let age_w = line(&p, right - 30.0, ty, &cb.age, FontId::proportional(10.0), alpha(DIM, 0.75), 30.0);
        let _ = age_w;
        // files this chat changed that aren't committed yet, left of its age
        let chg_w = if cb.changed > 0 { git_badge(&p, right - 36.0, ty, &[(Mark::Dot, Some(cb.changed as u32))], GIT_CHANGED) + 6.0 } else { 0.0 };
        let tw = right - 34.0 - (r.min.x + 34.0) - chg_w - if one && (cb.del.is_some() || cb.close.is_some()) { DEL_W + 6.0 } else { 0.0 };
        line(&p, r.min.x + 34.0, ty, &cb.title, semibold(12.0), TEXT, tw.max(20.0));
        let sub = card_sub(cb, status_mode);
        let sub = if cb.failed { if sub.is_empty() { "stopped early (out of tokens?)".to_string() } else { format!("stopped early · {sub}") } } else if cb.wait.is_empty() { sub } else if sub.is_empty() || cb.wait.contains(" · ") { cb.wait.clone() } else { format!("{} · {sub}", cb.wait) };
        let sub_right = right - if cb.del.is_some() || cb.close.is_some() { DEL_W + 6.0 } else { 0.0 };
        if !sub.is_empty() && !one { line(&p, r.min.x + 34.0, r.max.y - 12.0, &sub, FontId::proportional(10.0), if cb.failed || !cb.wait.is_empty() { alpha(c, 0.85) } else { alpha(DIM, 0.8) }, (sub_right - r.min.x - 34.0).max(20.0)); }
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Chat(cb.id.clone())) { out.push(a); } }
        rsp.context_menu(|ui| {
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

    // planned rows
    for pl in &layout.planned {
        let r = rr(pl.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("planned", &pl.project, pl.part_id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        p.rect_filled(r, 10.0, if rsp.hovered() { alpha(MAYBE, 0.07) } else { alpha(MAYBE, 0.03) });
        let o = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
        draw_dashed(&p, &o, alpha(MAYBE, 0.4), 1.0, 0.0);
        p.circle_stroke(pos2(r.min.x + 20.0, r.center().y), 3.4, Stroke::new(1.2, alpha(MAYBE, 0.8)));
        line(&p, r.min.x + 34.0, r.min.y + 13.0, &pl.title, semibold(12.0), alpha(TEXT, 0.8), r.width() - 46.0);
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
                line(&p, r.min.x + 32.0, r.min.y + 13.0, &nb.text, FontId::proportional(11.0), TEXT, w);
                line(&p, r.min.x + 32.0, r.max.y - 12.0, code, FontId::monospace(10.0), alpha(DIM, 0.95), w);
            }
            None => {
                let g = fit(&p, &nb.text, FontId::proportional(11.0), alpha(TEXT, 0.9), w, 2);
                let sz = g.size();
                p.galley(pos2(r.min.x + 32.0, r.center().y - sz.y / 2.0), g, TEXT);
            }
        }
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Now(nb.chat.clone())) { out.push(a); } }
    }

    // folds
    for fb in &layout.folds {
        let r = rr(fb.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("fold", &fb.project)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        p.rect_filled(r, 9.0, if rsp.hovered() { white(0.06) } else { white(0.02) });
        p.rect_stroke(r, 9.0, Stroke::new(1.0, white(if rsp.hovered() { 0.16 } else { 0.08 })), StrokeKind::Inside);
        p.text(r.center(), Align2::CENTER_CENTER, &fb.label, FontId::proportional(10.5), alpha(DIM, if rsp.hovered() { 1.0 } else { 0.85 }));
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Fold(fb.project.clone())) { out.push(a); } }
    }

    // "+ New chat" per project
    for nb in &layout.news {
        let r = rr(nb.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("new", &nb.project)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Start a new chat in this project");
        let hot = rsp.hovered();
        p.rect_filled(r, 9.0, alpha(OK, if hot { 0.16 } else { 0.06 }));
        p.rect_stroke(r, 9.0, Stroke::new(1.0, alpha(OK, if hot { 0.55 } else { 0.28 })), StrokeKind::Inside);
        p.text(r.center(), Align2::CENTER_CENTER, "+ New chat", semibold(10.5), alpha(OK, if hot { 1.0 } else { 0.85 }));
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::New(nb.project.clone())) { out.push(a); } }
    }

    // quiet projects
    if let Some(h) = layout.quiet_head { p.text(at(h), Align2::LEFT_TOP, "QUIET PROJECTS", semibold(10.5), alpha(DIM, 0.75)); }
    for q in &layout.quiet {
        let r = rr(q.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("quiet", &q.project)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        p.rect_filled(r, 12.0, if rsp.hovered() { white(0.07) } else { white(0.035) });
        p.rect_stroke(r, 12.0, Stroke::new(1.0, white(0.1)), StrokeKind::Inside);
        let name = if q.name.is_empty() { "Other" } else { &q.name };
        line(&p, r.min.x + 11.0, r.center().y, name, FontId::proportional(11.0), alpha(TEXT, 0.8), r.width() - 20.0);
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Quiet(q.project.clone())) { out.push(a); } }
        if !q.project.is_empty() { rsp.context_menu(|ui| project_menu(ui, &mut out, &q.project, &q.name, true)); }
    }
    if layout.more_done > 0 { p.text(pos2(resp.rect.max.x - X_P, resp.rect.max.y - 22.0), Align2::RIGHT_BOTTOM, format!("+ {} more planned", layout.more_done), FontId::proportional(10.5), alpha(DIM, 0.7)); }

    // delete ✕ on finished chat cards, after the cards so it sits on top
    for cb in &layout.chats {
        let Some(d) = cb.del else { continue };
        let d = rr(d);
        if !d.intersects(clip) { continue; }
        let rsp = ui.interact(d, idb.with(("del", &cb.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Delete this chat from the dashboard (stops it if it is still open here; the transcript stays on disk)");
        let hot = rsp.hovered();
        if hot { p.rect_filled(d, 6.0, alpha(BAD, 0.18)); }
        p.text(d.center(), Align2::CENTER_CENTER, "×", semibold(13.0), if hot { BAD } else { alpha(DIM, 0.55) });
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Delete(cb.id.clone())) { out.push(a); } }
    }

    // close ✕ on live dashboard chats (stops the process; the chat stays listed)
    for cb in &layout.chats {
        let Some(d) = cb.close else { continue };
        let d = rr(d);
        if !d.intersects(clip) { continue; }
        let rsp = ui.interact(d, idb.with(("close", &cb.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Close this chat (stops its Claude process; type to it again to pick it back up)");
        let hot = rsp.hovered();
        if hot { p.rect_filled(d, 6.0, alpha(BAD, 0.18)); }
        p.text(d.center(), Align2::CENTER_CENTER, "✕", semibold(11.0), if hot { BAD } else { alpha(DIM, 0.55) });
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Close(cb.id.clone())) { out.push(a); } }
    }

    // link pips (remove) after cards so they sit on top
    for (pip, lk) in &link_pips {
        let rsp = ui.interact(*pip, idb.with(("link", &lk.a, &lk.b)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let hot = rsp.hovered();
        p.rect_filled(*pip, 9.0, Color32::from_rgb(0x1a, 0x16, 0x0c));
        p.rect_stroke(*pip, 9.0, Stroke::new(1.0, alpha(GOLD, if hot { 1.0 } else { 0.7 })), StrokeKind::Inside);
        let label = if hot { "×".to_string() } else { format!("{}", lk.budget) };
        p.text(pip.center(), Align2::CENTER_CENTER, label, semibold(10.5), GOLD);
        let rsp = rsp.on_hover_text(format!("Chats talking with each other · {} of {} messages left. Click to remove the link.", lk.budget, lk.max_budget));
        if rsp.clicked() { out.push(HomeAction::RemoveLink { a: lk.a.clone(), b: lk.b.clone() }); }
    }

    // link dots + drag
    for cb in &layout.chats {
        let c_ = at(cb.dot);
        if !rr(cb.rect).intersects(clip) { continue; }
        let drect = Rect::from_center_size(c_, vec2(DOT_R * 2.0, DOT_R * 2.0));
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
        let r = if hot { 5.5 } else { 3.6 };
        if hot { p.circle_filled(c_, 9.0, alpha(GOLD, 0.16)); }
        p.circle_filled(c_, r, if cb.linked || hot { GOLD } else { Color32::from_rgb(0x1a, 0x1d, 0x26) });
        if !(cb.linked || hot) { p.circle_stroke(c_, r, Stroke::new(1.2, white(0.4))); }
    }

    // buttons last: they sit on top of the cards they belong to
    for b in &layout.buttons {
        let r = rr(b.rect);
        if !r.intersects(clip) { continue; }
        let rsp = ui.interact(r, idb.with(("button", &b.chat)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        p.rect_filled(r, 8.0, alpha(YOU, if rsp.hovered() { 0.32 } else { 0.18 }));
        p.rect_stroke(r, 8.0, Stroke::new(1.0, alpha(YOU, 0.7)), StrokeKind::Inside);
        p.text(r.center(), Align2::CENTER_CENTER, if b.kind == ButtonKind::Allow { "Allow" } else { "Answer" }, semibold(11.0), YOU);
        if rsp.clicked() { if let Some(a) = layout.action_for(&Hit::Button(b.chat.clone(), b.kind, b.request_id.clone())) { out.push(a); } }
    }

    // drag line (gold, dashed) from the source dot to the pointer / snapped target
    if let Some((from, to, snapped)) = st.drag_preview(layout) {
        let route = link_route(at(from), at(to), 0);
        let pts = flatten(&route, FIBRE_STEPS);
        poly(&p, pts.clone(), Stroke::new(6.0, alpha(GOLD, 0.08)));
        draw_dashed(&p, &pts, GOLD, 1.8, (time * 20.0) % 10.0);
        p.circle_filled(at(to), if snapped.is_some() { 5.0 } else { 3.5 }, GOLD);
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        animate = true;
    }

    // cancel: Esc, or the button is no longer down (focus lost, released elsewhere)
    if st.drag.is_some() && (ui.input(|i| i.key_pressed(Key::Escape)) || !ui.input(|i| i.pointer.any_down())) { st.drag_cancel(); }

    if animate && ui.is_rect_visible(resp.rect) { ui.ctx().request_repaint_after(Duration::from_millis(50)); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    fn f() -> Fibre { Fibre { from: pos2(0.0, 0.0), c1: pos2(50.0, 0.0), c2: pos2(50.0, 100.0), to: pos2(100.0, 100.0), kind: FibreKind::Work } }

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
        assert!(!has_light(FibreKind::Done) && !has_light(FibreKind::Thread) && !has_light(FibreKind::Plan));
        assert_ne!(status_color(Status::Need, false), status_color(Status::Need, true));
    }

    #[test]
    fn summaries_and_subtitles() {
        let mut pb = ProjectBox { path: "p".into(), name: "P".into(), rect: Rect::ZERO, needs: 2, working: 0, waiting: 0, finished: 4, planned: 1, selected: false, git: None };
        let v: Vec<String> = summary_pieces(&pb).into_iter().map(|x| x.0).collect();
        assert_eq!(v, ["2 need you", "4 done", "1 planned"]);
        pb.needs = 0; pb.finished = 0; pb.planned = 0;
        assert_eq!(summary_pieces(&pb), vec![("quiet".to_string(), Status::Done)]);
        let c = ChatBox { id: "a".into(), project: "p".into(), project_name: "Proj".into(), area: "x".into(), title: "t".into(), part: "ui".into(), status: Status::Work, wait: String::new(), waiting: false, failed: false, del: None, close: None, cwd: String::new(), remote: None, rect: Rect::ZERO, dot: Pos2::ZERO, age: "now".into(), tokens: Some(12_000), model: Some("opus".into()), selected: false, linked: false, changed: 0 };
        assert_eq!(card_sub(&c, false), "ui · opus · 12,000 tokens");
        assert_eq!(card_sub(&c, true), "Proj · ui · opus · 12,000 tokens");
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
                let mut fo = ctx.run_ui(egui::RawInput::default(), |ui| { acts = show(ui, &layout, &mut st); }); fo.textures_delta.clear();
                assert!(acts.is_empty(), "{name} {mode:?}: {acts:?}");
                assert!(st.drag.is_none());
            }
        }
    }
}
