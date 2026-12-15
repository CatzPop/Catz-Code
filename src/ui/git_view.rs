// Git pane (spec `mockups/git-menu-2.html` #9): a timeline on the left and a checklist on the right.
// Left: repository drop-down, the branch (read only) and one sync button that is whatever comes next (Fetch / Pull / Push / Merge), then the
// branch as a timeline: the top stop is what isn't committed yet (chips per chat), then the commits only on this PC (Undo on the newest),
// the "On GitHub up to here" line with the sync button, then older commits. Clicking a commit shows its message and patch on the right.
// Right, for the uncommitted stop: 1 Pick what goes in (files ticked under the chat that made them, a file's diff opens right under it),
// 2 Say what it is (summary + description, filled from the chats until you type, Draft), 3 Commit (and Push when that is next).
// The open pane re-reads its repo every few seconds (`Backend::git_watch`). Opened from a project's git badge in the sidebar (`Sel::Git`).
// Draws only: git runs on backend threads (`backend/gitops.rs`).
use super::*;
use crate::git::{Commit, FileInfo, Status};
use crate::home_tree::{GIT_CHANGED, GIT_PULL, GIT_PUSH};
use egui::text::{LayoutJob, TextFormat};
use egui::Rect;

#[derive(Default)]
pub struct GitUi {
    /// Files the user unticked (`tkey`); every other changed file is ticked.
    unticked: HashSet<String>,
    /// The file whose diff shows: (project, path as in `Status.files`).
    pick: Option<(String, String)>,
    /// Summary and description of the commit.
    msg: String,
    desc: String,
    /// What the pane itself last put in the two boxes (from the chats). While the boxes still hold exactly that, they follow the ticks.
    auto: Option<(String, String)>,
    /// A commit was asked for: the changed files then, and whether its "Committing…" has shown yet. The boxes are cleared only when it worked.
    committing: Option<(Vec<String>, bool)>,
    /// A draft was asked for: the summary as it was then. The draft fills the box only if nothing was typed meanwhile.
    draft_from: Option<String>,
    /// The History tab is showing (else Changes).
    history: bool,
    /// The commit picked in History: (project, sha).
    commit: Option<(String, String)>,
    /// Narrow pane: the right side is shown in place of the timeline.
    narrow_diff: bool,
    /// The picked file's diff is folded away (a second click on the open file).
    fold: bool,
    /// The parsed diff last drawn: (text pointer, rows).
    rows: Option<(usize, Arc<Vec<DRow>>)>,
}
fn tkey(project: &str, path: &str) -> String { format!("{project}\0{path}") }
fn needs_something(s: &Status) -> bool { s.changed() > 0 || s.ahead > 0 || s.behind > 0 }
fn plural(n: usize, one: &str) -> String { format!("{n} {one}{}", if n == 1 { "" } else { "s" }) }

/// The commit a "Commit" click asks for: every change of the repo when all are picked (also renames), else exactly the picked paths.
pub(super) fn commit_op(msg: &str, paths: Vec<String>, total: usize) -> GitOp {
    if paths.len() == total { GitOp::Commit(msg.trim().to_string()) } else { GitOp::CommitPaths(msg.trim().to_string(), paths) }
}
/// Summary + description as one commit message.
fn full_msg(summary: &str, desc: &str) -> String { if desc.trim().is_empty() { summary.trim().to_string() } else { format!("{}\n\n{}", summary.trim(), desc.trim()) } }

/// One row of a drawn diff.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum DRow { /** a file of a commit */ File(String), /** `@@ … @@` and what follows it */ Hunk(String), Line { sign: char, old: Option<usize>, new: Option<usize>, text: String }, /** anything else git said */ Note(String) }

/// Unified diff text (`git diff` / `git show` / `git::file_diff`'s untracked form) -> rows with old and new line numbers. Pure.
pub(super) fn diff_rows(text: &str) -> Vec<DRow> {
    let mut out = vec![];
    let (mut o, mut n, mut in_hunk) = (0usize, 0usize, false);
    let num = |s: &str| s.trim_start_matches(['-', '+']).split(',').next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(0);
    for l in text.lines() {
        if let Some(rest) = l.strip_prefix("diff --git ") {
            let path = rest.rsplit_once(" b/").map_or(rest, |(_, b)| b);
            out.push(DRow::File(path.to_string())); in_hunk = false; continue;
        }
        if l.starts_with("@@") {
            let mut it = l.split_whitespace().skip(1);
            o = it.next().map_or(0, num); n = it.next().map_or(0, num); in_hunk = true;
            out.push(DRow::Hunk(l.to_string())); continue;
        }
        if !in_hunk {
            if ["index ", "--- ", "+++ ", "new file mode", "deleted file mode", "old mode", "new mode", "similarity", "rename ", "copy "].iter().any(|p| l.starts_with(p)) { continue; }
            // `file_diff`'s untracked file: "new file: x" then "+" lines, numbered from 1.
            if l.starts_with('+') && !l.starts_with("+ ") || l == "+" { in_hunk = true; o = 0; n = 1; } else { out.push(DRow::Note(l.to_string())); continue; }
        }
        if l.starts_with('\\') { continue; }
        let sign = l.chars().next().unwrap_or(' ');
        let text = l.get(1..).unwrap_or("").to_string();
        match sign {
            '+' => { out.push(DRow::Line { sign, old: None, new: (n > 0).then_some(n), text }); n += 1; }
            '-' => { out.push(DRow::Line { sign, old: (o > 0).then_some(o), new: None, text }); o += 1; }
            ' ' => { out.push(DRow::Line { sign, old: Some(o), new: Some(n), text }); o += 1; n += 1; }
            _ => { out.push(DRow::Note(l.to_string())); in_hunk = false; }
        }
    }
    out
}

/// GitHub Desktop's change mark: a small rounded square with a sign.
fn mark_icon(p: &egui::Painter, c: egui::Pos2, m: char) {
    let col = match m { 'A' | '?' => OK, 'D' => BAD, _ => YOU };
    let r = Rect::from_center_size(c, Vec2::splat(11.0));
    p.rect_stroke(r, 2.5, Stroke::new(1.2, col), egui::StrokeKind::Inside);
    match m {
        'A' | '?' => { p.line_segment([c - Vec2::new(2.6, 0.0), c + Vec2::new(2.6, 0.0)], Stroke::new(1.3, col)); p.line_segment([c - Vec2::new(0.0, 2.6), c + Vec2::new(0.0, 2.6)], Stroke::new(1.3, col)); }
        'D' => { p.line_segment([c - Vec2::new(2.6, 0.0), c + Vec2::new(2.6, 0.0)], Stroke::new(1.3, col)); }
        _ => { p.circle_filled(c, 1.9, col); }
    }
}
fn caret(p: &egui::Painter, c: egui::Pos2, col: Color32, up: bool) {
    let (a, b) = (4.0, 2.5);
    let pts = if up { vec![c + Vec2::new(-a, b), c + Vec2::new(a, b), c + Vec2::new(0.0, -b)] } else { vec![c + Vec2::new(-a, -b), c + Vec2::new(a, -b), c + Vec2::new(0.0, b)] };
    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
}
/// One line, cut with "…" to `w`.
fn fit(ui: &egui::Ui, t: &str, font: egui::FontId, c: Color32, w: f32) -> Arc<egui::Galley> {
    let mut j = LayoutJob::single_section(t.to_string(), TextFormat { font_id: font, color: c, ..Default::default() });
    j.wrap = egui::text::TextWrapping { max_width: w.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.fonts_mut(|f| f.layout_job(j))
}
/// "src/world/" dim + "erosion.rs" bright, cut from the left when it doesn't fit (the name stays readable).
fn path_job(path: &str, size: f32, bright: Color32, w: f32, ui: &egui::Ui) -> Arc<egui::Galley> {
    let bare = path.trim_end_matches('/');
    let (dir, name) = bare.rsplit_once('/').map_or(("", bare), |(d, n)| (d, n));
    let name = if path.ends_with('/') { format!("{name}/") } else { name.to_string() };
    let mk = |dir: &str| { let mut j = LayoutJob::default(); let f = |c| TextFormat { font_id: egui::FontId::proportional(size), color: c, ..Default::default() }; if !dir.is_empty() { j.append(&format!("{dir}/"), 0.0, f(DIM)); } j.append(&name, 0.0, f(bright)); ui.fonts_mut(|fo| fo.layout_job(j)) };
    let g = mk(dir);
    if g.size().x <= w || dir.is_empty() { return g; }
    let chars: Vec<char> = dir.chars().collect();
    for cut in 1..chars.len() { let d: String = std::iter::once('…').chain(chars[cut..].iter().copied()).collect(); let g = mk(&d); if g.size().x <= w { return g; } }
    fit(ui, &name, egui::FontId::proportional(size), bright, w)
}

/// What the pane suggests for summary and description: the chats whose ticked files these are (and what each did, from its recap).
fn suggest(chats: &[(String, Option<String>, usize)]) -> (String, String) {
    match chats {
        [] => (String::new(), String::new()),
        [(name, recap, _)] => (name.clone(), recap.clone().unwrap_or_default()),
        many => {
            let names: Vec<&str> = many.iter().map(|c| c.0.as_str()).collect();
            let summary = if names.len() <= 3 { names.join(", ") } else { format!("{}, {} and {} more", names[0], names[1], names.len() - 2) };
            let desc = many.iter().map(|(n, r, k)| match r.as_deref().and_then(|r| r.lines().next()) { Some(l) => format!("- {n}: {l}"), None => format!("- {n} ({})", plural(*k, "file")) }).collect::<Vec<_>>().join("\n");
            (summary, desc)
        }
    }
}

/// Colours of the chats' groups (chips on the timeline, dots in the checklist); files from no chat are grey.
const GROUP_COLS: [Color32; 5] = [BUSY, OK, MAYBE, CYAN, PINK];
/// ▸ closed, ▾ open.
fn caret_side(p: &egui::Painter, c: egui::Pos2, col: Color32, open: bool) {
    if open { return caret(p, c, col, false); }
    let (a, b) = (4.0, 2.5);
    p.add(egui::Shape::convex_polygon(vec![c + Vec2::new(-b, -a), c + Vec2::new(-b, a), c + Vec2::new(b, 0.0)], col, Stroke::NONE));
}
/// A checklist step's title: a numbered dot, the title, a dim note.
fn step_head(ui: &mut egui::Ui, n: usize, title: &str, sub: &str) {
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::hover());
    let p = ui.painter();
    let c = egui::pos2(r.left() + 10.0, r.center().y);
    p.circle_filled(c, 10.0, PANEL3);
    p.text(c, egui::Align2::CENTER_CENTER, n.to_string(), semibold(11.0), TEXT);
    let g = p.layout_no_wrap(title.to_string(), semibold(14.0), TEXT);
    let x = r.left() + 28.0 + g.size().x + 10.0;
    p.galley(egui::pos2(r.left() + 28.0, r.center().y - g.size().y / 2.0), g, TEXT);
    if !sub.is_empty() { let s = fit(ui, sub, egui::FontId::proportional(12.0), DIM, r.right() - x); ui.painter().galley(egui::pos2(x, r.center().y - s.size().y / 2.0), s, DIM); }
    ui.add_space(4.0);
}
/// A step's body, indented under its number with a thin line on the left.
fn indented<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let top = ui.cursor().top();
    let x = ui.max_rect().left() + 10.0;
    let out = ui.horizontal_top(|ui| { ui.add_space(21.0); ui.vertical(add).inner }).inner;
    let bottom = ui.cursor().top();
    ui.painter().vline(x, top..=bottom - 2.0, Stroke::new(1.0, LINE2));
    ui.add_space(12.0);
    out
}

const FILE_H: f32 = 26.0;
const ROW: f32 = 19.0;

impl Ui {
    /// The project a Git pane shows: `p` when it is a repo, else the first repo that needs something, else the first repo.
    pub(super) fn git_project(&self, snap: &Snapshot, p: &str) -> String {
        if !p.is_empty() && snap.git.contains_key(p) { return p.to_string(); }
        let first = |f: &dyn Fn(&Status) -> bool| snap.projects.iter().find(|x| snap.git.get(&x.path).is_some_and(f)).map(|x| x.path.clone());
        first(&needs_something).or_else(|| first(&|_| true)).unwrap_or_else(|| p.to_string())
    }

    pub(super) fn git_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str) {
        let project = self.git_project(snap, project);
        let demo = self.demo.as_deref().is_some_and(|d| d.starts_with("git"));
        if self.demo.as_deref() == Some("git-history") && self.git.commit.is_none() { self.git.history = true; self.git.commit = Some((project.clone(), "demo0".into())); }
        let Some(st) = snap.git.get(&project).cloned() else {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| { ui.label(RichText::new("This project is not in a git repository.").size(13.0).color(DIM)); });
            return;
        };
        if !demo { ui.ctx().request_repaint_after(Duration::from_secs(3)); self.b.git_watch(&project); }
        let now = now_ms();
        let busy = if demo { None } else { self.b.git_busy(&project) };
        let idle = busy.is_none();
        if let Some((before, seen)) = &mut self.git.committing {
            if busy.is_some() { *seen = true; }
            else if *seen { if *before != st.files { self.git.msg.clear(); self.git.desc.clear(); self.git.auto = None; } self.git.committing = None; }
        }
        let name = snap.projects.iter().find(|p| p.path == project).map(|p| p.name.clone()).unwrap_or_default();

        // What git says about each file (marks, line counts), and the branch's last commits: the last reads, refreshed on threads.
        let detail = if demo { None } else { self.b.git_detail(&project, &st) };
        let demo_info = if demo { crate::ui::demo::demo_git_info(&st.files) } else { HashMap::new() };
        let info: &HashMap<String, FileInfo> = match &detail { Some(d) => &d.info, None => &demo_info };
        let log: Option<Arc<Vec<Commit>>> = if demo { Some(Arc::new(crate::ui::demo::demo_git_log(now))) } else { self.b.git_log(&project, &st) };

        // Files by the chat that touched them; the newest chat first. Chats in their own worktree changed another checkout.
        let mut chats: Vec<(&SessionView, &[String])> = snap.sessions.iter()
            .filter(|s| project_key(&snap.projects, &s.cwd).as_deref() == Some(project.as_str()) && chat_worktree(&project, &s.cwd, s.board_step).is_none())
            .filter_map(|s| snap.changes.get(&s.session_id).map(|c| (s, c.touched.as_slice()))).collect();
        chats.sort_by(|a, b| b.0.last_ts.partial_cmp(&a.0.last_ts).unwrap_or(std::cmp::Ordering::Equal));
        let touched: Vec<&[String]> = chats.iter().map(|c| c.1).collect();
        let groups = crate::changes::group_files(&st.files, &st.prefix, &touched);
        let chat_name = |ci: usize| { let s = chats[ci].0; if s.name.trim().is_empty() { "Untitled chat".to_string() } else { s.name.clone() } };
        let working = |ci: usize| chats[ci].0.level == Level::Busy;

        // Keep the tick set to files that are still changed, and the pick on one of them.
        let pfx = format!("{project}\0");
        self.git.unticked.retain(|k| match k.strip_prefix(&pfx) { Some(f) => st.files.iter().any(|x| x == f), None => true });
        if !self.git.pick.as_ref().is_some_and(|(p, f)| *p == project && st.files.contains(f)) { self.git.pick = st.files.first().map(|f| (project.clone(), f.clone())); }
        if !self.git.commit.as_ref().is_some_and(|(p, sha)| *p == project && log.as_ref().is_none_or(|l| l.iter().any(|c| c.sha == *sha))) { self.git.commit = log.as_ref().and_then(|l| l.first()).map(|c| (project.clone(), c.sha.clone())); }
        let ticked = |f: &String| !self.git.unticked.contains(&tkey(&project, f));
        let ticked_all: Vec<String> = st.files.iter().filter(|f| ticked(f)).cloned().collect();

        // The chats behind the ticked files: they fill summary and description while the boxes still hold what the pane put there.
        let mut from: Vec<(String, Option<String>, usize)> = vec![];
        let mut still: Vec<(String, usize)> = vec![];
        for g in &groups {
            let Some(ci) = g.chat else { continue };
            let k = g.files.iter().filter(|&&i| ticked(&st.files[i])).count();
            if k == 0 { continue; }
            from.push((chat_name(ci), chats[ci].0.recap.clone(), k));
            if working(ci) { still.push((chat_name(ci), k)); }
        }
        let sug = suggest(&from);
        let untouched = (self.git.msg.is_empty() && self.git.desc.is_empty()) || self.git.auto.as_ref().is_some_and(|(m, d)| *m == self.git.msg && *d == self.git.desc);
        if untouched && self.git.committing.is_none() && self.git.draft_from.is_none() { self.git.msg = sug.0.clone(); self.git.desc = sug.1.clone(); self.git.auto = Some(sug.clone()); }
        let auto_on = self.git.auto.as_ref().is_some_and(|(m, d)| *m == self.git.msg && *d == self.git.desc && !m.is_empty());

        let mut op: Option<GitOp> = None;
        let mut go: Option<String> = None;
        let msg_ok = !self.git.msg.trim().is_empty();
        let salt = ui.scope_id().with(("git", &project));
        let gcol = |ci: Option<usize>| ci.map_or(DIM, |i| GROUP_COLS[i % GROUP_COLS.len()]);

        // The next sync step: one button that is whatever comes next (Fetch / Pull / Push / Merge).
        let dv = st.diverged();
        let fetched = format!("fetched {}", crate::git::ago(now, st.fetched));
        let (sync_label, sync_sub, sync_act, sync_tip): (String, String, Option<GitOp>, &str) = if let Some(b) = busy { (b.trim_end_matches('…').to_string() + "…", String::new(), None, "Working on it") }
            else if !st.upstream { ("No remote".into(), "nothing to push to".into(), None, "This branch tracks no remote branch") }
            else if dv && st.changed() > 0 { ("Merge".into(), "commit your changes first".into(), None, "Both sides have new commits: commit your changes, then merge the remote's in") }
            else if dv { (format!("Merge {}↓ {}↑", st.behind, st.ahead), "both sides have new commits".into(), Some(GitOp::Merge), "Merge the remote's commits into yours (undone if they conflict), then push") }
            else if st.behind > 0 { (format!("Pull {}↓", st.behind), fetched.clone(), Some(GitOp::Pull), "Fetch, then move the branch forward to the remote's") }
            else if st.ahead > 0 { (format!("Push {}↑", st.ahead), fetched.clone(), Some(GitOp::Push), "Send your commits to the remote (never forced)") }
            else { ("Fetch".into(), fetched.clone(), Some(GitOp::Fetch), "Ask the remote what's new (changes nothing here)") };

        let narrow = ui.available_width() < 600.0;
        let left_w = (ui.available_width() * 0.34).clamp(280.0, 420.0);
        let mut show_left = !narrow || !self.git.narrow_diff;
        let mut show_right = !narrow || self.git.narrow_diff;
        if narrow && self.git.history && self.git.commit.is_none() { show_left = true; show_right = false; }

        // ---- left: repository ▾ · branch · sync, then the timeline (not committed > only here > on GitHub > older)
        let mut left = |me: &mut Self, ui: &mut egui::Ui| {
            egui::Frame::new().inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 8 }).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    // Repository: the drop-down lists every repo with what it needs.
                    let rr = ui.add(egui::Button::new(RichText::new(format!("{name}     ")).font(semibold(13.0)).color(TEXT)).fill(PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(6).min_size(Vec2::new(0.0, 28.0)));
                    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&rr));
                    caret(ui.painter(), egui::pos2(rr.rect.right() - 12.0, rr.rect.center().y), DIM, open);
                    egui::Popup::menu(&rr).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        ui.set_min_width(260.0);
                        ui.label(RichText::new("Repositories").size(11.0).color(DIM));
                        for x in &snap.projects {
                            let Some(g) = snap.git.get(&x.path) else { continue };
                            let mut job = LayoutJob::default();
                            let f = |c: Color32, size: f32| TextFormat { font_id: egui::FontId::proportional(size), color: c, ..Default::default() };
                            job.append(&x.name, 0.0, f(TEXT, 13.0));
                            if g.changed() > 0 { job.append(&format!("   ±{}", g.changed()), 0.0, f(GIT_CHANGED, 11.5)); }
                            if g.ahead > 0 { job.append(&format!("   ↑{}", g.ahead), 0.0, f(GIT_PUSH, 11.5)); }
                            if g.behind > 0 { job.append(&format!("   ↓{}", g.behind), 0.0, f(GIT_PULL, 11.5)); }
                            if ui.add(egui::Button::new(job).selected(x.path == project).min_size(Vec2::new(ui.available_width(), 26.0))).clicked() { go = Some(x.path.clone()); ui.close(); }
                        }
                    });
                    if rr.hovered() { rr.on_hover_text("Pick another repository"); }
                    // Branch: read only (switching branches under running chats would pull the floor from under them).
                    ui.add(egui::Label::new(RichText::new(format!("on {}", st.branch)).size(12.5).color(DIM)).truncate()).on_hover_text(if st.upstream { "The branch the project is on. Chats work on it too, so it is switched in a terminal or by a chat, not here" } else { "The branch the project is on. It tracks no remote branch, so there is nothing to push to or pull from" });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if busy.is_some() { ui.spinner(); }
                        let tip = if st.upstream { "Ask GitHub what's new (changes nothing here)" } else { "This branch tracks no remote branch: nothing to fetch" };
                        let r = ui.add_enabled_ui(st.upstream && idle, |ui| button(ui, "Fetch", Btn::Normal, true).on_hover_text(tip).on_disabled_hover_text(tip)).inner;
                        if r.clicked() { op = Some(GitOp::Fetch); }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if busy.is_some() { sync_label.as_str() } else if st.upstream { fetched.as_str() } else { "no remote: nothing to push to" }).size(11.5).color(DIM2));
                    // A conflict is the one thing louder than the rest.
                    if st.conflicts > 0 { ui.label(RichText::new(format!("· {} with conflicts", plural(st.conflicts as usize, "file"))).size(11.5).color(BAD)); }
                });
            });
            ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, LINE2));

            egui::ScrollArea::vertical().id_salt(salt.with("tl")).auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(10.0);
                let full = ui.max_rect();
                let rail = full.left() + 22.0;
                let body_l = rail + 16.0;
                let body_w = (full.right() - 10.0 - body_l).max(80.0);
                let seg = |ui: &egui::Ui, r: Rect, col: Color32| ui.painter().vline(rail, r.y_range(), Stroke::new(2.0, col));

                // Stop 1: what isn't committed yet. Clicking it shows the checklist on the right.
                let on = !me.git.history;
                let top = ui.cursor().top();
                let card = ui.horizontal(|ui| {
                    ui.add_space(body_l - full.left());
                    egui::Frame::new().fill(if on { PANEL2 } else { PANEL }).stroke(Stroke::new(1.0, if on { alpha(YOU, 0.45) } else { LINE2 })).corner_radius(8).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                        ui.set_width((body_w - 32.0).max(60.0));
                        ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(if st.files.is_empty() { "No changes" } else { "Not committed" }).font(semibold(13.5)).color(TEXT));
                            if !st.files.is_empty() { pill(ui, &plural(st.files.len(), "file"), YOU, true); }
                        });
                        if st.files.is_empty() { ui.label(RichText::new("Nothing is waiting to be committed").size(12.0).color(DIM)); return; }
                        if groups.iter().any(|g| g.chat.is_some()) {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                                for g in &groups {
                                    let t = match g.chat { Some(ci) => { let n = chat_name(ci); let n: String = if n.chars().count() > 18 { n.chars().take(17).chain(std::iter::once('…')).collect() } else { n }; format!("{n} {}", g.files.len()) } None => format!("other {}", g.files.len()) };
                                    pill(ui, &t, gcol(g.chat), g.chat.is_some());
                                }
                            });
                        }
                        if !me.git.msg.trim().is_empty() { ui.add(egui::Label::new(RichText::new(me.git.msg.trim()).size(12.0).color(DIM)).truncate()); }
                        if !still.is_empty() { ui.label(RichText::new(format!("{} still working", plural(still.len(), "chat"))).size(11.5).color(YOU)); }
                        });
                    });
                }).response.rect;
                let card = Rect::from_min_max(egui::pos2(body_l, card.top()), card.max);
                let cr = ui.interact(card, salt.with("stop-nc"), Sense::click());
                if cr.hovered() && !on { ui.painter().rect_stroke(card, 8.0, Stroke::new(1.0, alpha(YOU, 0.3)), egui::StrokeKind::Inside); }
                if cr.on_hover_text("The changes not committed yet: pick files and commit them on the right").clicked() { me.git.history = false; me.git.narrow_diff = true; }
                ui.add_space(8.0);
                let unpushed_col = BUSY;
                seg(ui, Rect::from_min_max(egui::pos2(rail, top + 14.0), egui::pos2(rail, ui.cursor().top())), alpha(YOU, 0.7));
                let c = egui::pos2(rail, top + 14.0);
                ui.painter().circle_filled(c, 7.0, PANE_FILL);
                ui.painter().circle_stroke(c, 6.0, Stroke::new(2.0, YOU));

                let Some(log) = &log else { ui.horizontal(|ui| { ui.add_space(body_l - full.left()); ui.spinner(); ui.label(RichText::new("Reading history…").size(12.0).color(DIM)); }); return };
                if log.is_empty() { ui.horizontal(|ui| { ui.add_space(body_l - full.left()); ui.label(RichText::new("No commits yet").size(12.0).color(DIM)); }); return; }
                let undo_ok = log.first().is_some_and(|c| !c.pushed && c.parents == 1);
                let mut github_drawn = !st.upstream;
                for (i, cm) in log.iter().map(Some).chain(std::iter::once(None)).enumerate() {
                    // The line where GitHub's copy of the branch is: everything below it is on GitHub too.
                    if !github_drawn && cm.is_none_or(|c| c.pushed) {
                        github_drawn = true;
                        let (r, _) = ui.allocate_exact_size(Vec2::new(full.width(), 32.0), Sense::hover());
                        seg(ui, Rect::from_min_max(egui::pos2(rail, r.top()), egui::pos2(rail, r.center().y)), alpha(unpushed_col, 0.6));
                        seg(ui, Rect::from_min_max(egui::pos2(rail, r.center().y), egui::pos2(rail, r.bottom())), LINE2);
                        ui.painter().hline(rail - 8.0..=rail + 8.0, r.center().y, Stroke::new(2.0, OK));
                        let t = if st.behind > 0 { format!("GitHub has {} more", st.behind) } else { "On GitHub up to here".to_string() };
                        let g = ui.painter().layout_no_wrap(t, semibold(11.0), OK);
                        let pr = Rect::from_min_size(egui::pos2(body_l, r.center().y - 10.0), Vec2::new(g.size().x + 16.0, 20.0));
                        ui.painter().rect_filled(pr, 6.0, alpha(OK, 0.12));
                        ui.painter().galley(egui::pos2(pr.left() + 8.0, pr.center().y - g.size().y / 2.0), g, OK);
                        let act = sync_act.clone().filter(|a| !matches!(a, GitOp::Fetch));
                        let bw = if act.is_some() { 30.0 + sync_label.chars().count() as f32 * 7.0 } else { 0.0 };
                        ui.painter().hline(pr.right() + 6.0..=r.right() - 14.0 - bw, r.center().y, Stroke::new(1.0, alpha(OK, 0.35)));
                        if act.is_none() && st.upstream && (st.behind > 0 || st.ahead > 0) { ui.painter().text(egui::pos2(r.right() - 12.0, r.center().y), egui::Align2::RIGHT_CENTER, &sync_sub, egui::FontId::proportional(11.5), DIM); }
                        if let Some(a) = act {
                            let br = Rect::from_min_max(egui::pos2(r.right() - 10.0 - bw, r.top() + 4.0), egui::pos2(r.right() - 10.0, r.bottom() - 4.0));
                            let b = ui.put(br, egui::Button::new(RichText::new(&sync_label).font(semibold(12.0)).color(Color32::WHITE)).fill(ACCENT).corner_radius(6));
                            if b.on_hover_text(sync_tip).clicked() && idle { op = Some(a); }
                        }
                    }
                    let Some(cm) = cm else { break };
                    let only_here = !cm.pushed;
                    let picked = me.git.history && me.git.commit.as_ref().is_some_and(|(_, s)| *s == cm.sha);
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(full.width(), 44.0), Sense::click());
                    let rail_col = if only_here { alpha(unpushed_col, 0.6) } else { LINE2 };
                    seg(ui, r, rail_col);
                    let row = Rect::from_min_max(egui::pos2(body_l - 4.0, r.top() + 2.0), egui::pos2(r.right() - 8.0, r.bottom() - 2.0));
                    if picked { ui.painter().rect_filled(row, 6.0, alpha(BUSY, 0.18)); } else if resp.hovered() { ui.painter().rect_filled(row, 6.0, PANEL); }
                    let c = egui::pos2(rail, r.top() + 15.0);
                    if only_here { ui.painter().circle_filled(c, 5.5, unpushed_col); } else { ui.painter().circle_filled(c, 4.5, if picked { TEXT } else { DIM2 }); }
                    let undo_here = i == 0 && undo_ok;
                    let tw = row.width() - 12.0;
                    ui.painter().galley(egui::pos2(body_l + 2.0, r.top() + 6.0), fit(ui, &cm.subject, egui::FontId::proportional(12.5), if only_here || picked { TEXT } else { alpha(TEXT, 0.7) }, tw), TEXT);
                    let mut job = LayoutJob::default();
                    let tf = |c: Color32| TextFormat { font_id: egui::FontId::proportional(11.5), color: c, ..Default::default() };
                    job.append(&crate::git::ago(now, cm.at), 0.0, tf(DIM2));
                    if only_here && st.upstream { job.append("  ·  only here", 0.0, tf(BUSY)); }
                    let sub = ui.fonts_mut(|f| f.layout_job(job));
                    ui.painter().galley(egui::pos2(body_l + 2.0, r.top() + 24.0), sub, DIM2);
                    let resp = if only_here && st.upstream { resp.on_hover_text("This commit is only on this PC until it's pushed") } else { resp };
                    if resp.clicked() { me.git.history = true; me.git.commit = Some((project.clone(), cm.sha.clone())); me.git.narrow_diff = true; }
                    // Undo: the newest commit, while it isn't pushed (registered after the row so it gets the click).
                    if undo_here {
                        let ur = Rect::from_min_size(egui::pos2(row.right() - 52.0, r.top() + 20.0), Vec2::new(46.0, 20.0));
                        let u = ui.interact(ur, salt.with("undo"), Sense::click());
                        ui.painter().text(egui::pos2(ur.right() - 4.0, ur.center().y), egui::Align2::RIGHT_CENTER, "Undo", egui::FontId::proportional(11.5), if u.hovered() && idle { ACCENT2 } else { DIM });
                        if u.on_hover_text("Undo this commit and put its changes back (only while it isn't pushed)").clicked() && idle { op = Some(GitOp::Undo); }
                    }
                }
                ui.add_space(12.0);
            });
        };
        if show_left && !narrow {
            egui::Panel::left(salt.with("list")).resizable(true).default_size(left_w).size_range(260.0..=520.0).show_separator_line(true).frame(egui::Frame::new()).show(ui, |ui| left(self, ui));
        } else if show_left {
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| left(self, ui));
            show_right = false;
        }

        // ---- right: the picked commit, or the checklist for what isn't committed (1 pick, 2 say, 3 save)
        if show_right && (self.git.history || st.files.is_empty()) {
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| self.git_right(ui, snap, &project, &st, log.as_deref(), narrow, demo, now, &mut op, &chats));
        } else if show_right {
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
                if narrow { ui.horizontal(|ui| { ui.add_space(6.0); if ui.add(egui::Button::new(RichText::new("‹ Timeline").size(12.5).color(DIM)).frame(false)).clicked() { self.git.narrow_diff = false; } }); }
                egui::ScrollArea::vertical().id_salt(salt.with("check")).auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(Margin { left: 20, right: 20, top: 14, bottom: 20 }).show(ui, |ui| {
                        let me = &mut *self;
                        let n = ticked_all.len();
                        let chat_count = groups.iter().filter(|g| g.chat.is_some()).count();
                        // 1. Pick what goes in: files under the chat that made them; a click opens the file's diff under it.
                        let sub = if chat_count > 0 { format!("{} · {}", plural(st.files.len(), "file"), plural(chat_count, "chat")) } else { plural(st.files.len(), "file") };
                        step_head(ui, 1, "Pick what goes in", &sub);
                        indented(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let w = ui.available_width();
                            let mut all = n == st.files.len();
                            ui.horizontal(|ui| { let all_label = if all { "All ticked" } else { "Tick all" }; if ui.checkbox(&mut all, RichText::new(all_label).size(12.0).color(DIM)).on_hover_text("Tick or untick every file").changed() {
                                for f in &st.files { let k = tkey(&project, f); if all { me.git.unticked.remove(&k); } else { me.git.unticked.insert(k); } }
                            } });
                            ui.add_space(4.0);
                            for g in &groups {
                                let busy_chat = g.chat.is_some_and(working);
                                // The chat's row: its tick ticks all its files.
                                let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::hover());
                                let gt = g.files.iter().filter(|&&i| !me.git.unticked.contains(&tkey(&project, &st.files[i]))).count();
                                let mut gon = gt == g.files.len();
                                let cb = Rect::from_min_size(r.min, Vec2::new(22.0, r.height()));
                                if ui.put(cb, egui::Checkbox::without_text(&mut gon)).on_hover_text("Tick or untick this chat's files").changed() {
                                    for &i in &g.files { let k = tkey(&project, &st.files[i]); if gon { me.git.unticked.remove(&k); } else { me.git.unticked.insert(k); } }
                                }
                                let p = ui.painter();
                                let mut x = cb.right() + 6.0;
                                p.circle_filled(egui::pos2(x + 4.0, r.center().y), 4.0, gcol(g.chat));
                                x += 14.0;
                                let title = g.chat.map_or("Not from a chat".to_string(), chat_name);
                                let tg = fit(ui, &title, semibold(13.0), TEXT, (r.right() - x - 200.0).max(60.0));
                                let tw = tg.size().x;
                                p.galley(egui::pos2(x, r.center().y - tg.size().y / 2.0), tg, TEXT);
                                x += tw + 8.0;
                                let cnt = p.layout_no_wrap(plural(g.files.len(), "file"), egui::FontId::proportional(12.0), DIM2);
                                let cw = cnt.size().x;
                                p.galley(egui::pos2(x, r.center().y - cnt.size().y / 2.0), cnt, DIM2);
                                x += cw + 8.0;
                                if busy_chat {
                                    let wg = p.layout_no_wrap("working".into(), egui::FontId::proportional(11.0), BUSY);
                                    let wr = Rect::from_min_size(egui::pos2(x, r.center().y - 9.0), Vec2::new(wg.size().x + 12.0, 18.0));
                                    p.rect_stroke(wr, 5.0, Stroke::new(1.0, alpha(BUSY, 0.5)), egui::StrokeKind::Inside);
                                    p.galley(egui::pos2(wr.left() + 6.0, wr.center().y - wg.size().y / 2.0), wg, BUSY);
                                }
                                // "only these" ticks just this group.
                                let only_r = Rect::from_min_max(egui::pos2(r.right() - 74.0, r.top()), r.max);
                                if g.files.len() < st.files.len() && (resp.hovered() || ui.rect_contains_pointer(only_r)) {
                                    let o = ui.interact(only_r, salt.with(("only", g.chat)), Sense::click());
                                    ui.painter().text(egui::pos2(r.right() - 4.0, r.center().y), egui::Align2::RIGHT_CENTER, "only these", egui::FontId::proportional(11.5), if o.hovered() { ACCENT2 } else { DIM });
                                    if o.on_hover_text("Tick only this chat's files (the summary follows)").clicked() {
                                        for (i, f) in st.files.iter().enumerate() { let k = tkey(&project, f); if g.files.contains(&i) { me.git.unticked.remove(&k); } else { me.git.unticked.insert(k); } }
                                    }
                                }
                                for &i in &g.files {
                                    let f = &st.files[i];
                                    let fi = info.get(f).cloned().unwrap_or(FileInfo { mark: '?', ..Default::default() });
                                    let open = !me.git.fold && me.git.pick.as_ref().is_some_and(|(p, x)| *p == project && x == f);
                                    let k = tkey(&project, f);
                                    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, FILE_H), Sense::click());
                                    let row = Rect::from_min_max(egui::pos2(r.left() + 22.0, r.top()), r.max);
                                    if open { ui.painter().rect_filled(row, 5.0, PANEL2); } else if resp.hovered() { ui.painter().rect_filled(row, 5.0, PANEL); }
                                    let mut on = !me.git.unticked.contains(&k);
                                    let cb = Rect::from_min_size(egui::pos2(row.left() + 4.0, r.top()), Vec2::new(22.0, FILE_H));
                                    if ui.put(cb, egui::Checkbox::without_text(&mut on)).changed() { if on { me.git.unticked.remove(&k); } else { me.git.unticked.insert(k.clone()); } }
                                    mark_icon(ui.painter(), egui::pos2(cb.right() + 9.0, r.center().y), fi.mark);
                                    let x = cb.right() + 22.0;
                                    let counts = if fi.add + fi.del > 0 { format!("+{}  −{}", fi.add, fi.del) } else { String::new() };
                                    let cw = if counts.is_empty() { 0.0 } else { 90.0 };
                                    let shown = f.strip_prefix(st.prefix.as_str()).unwrap_or(f);
                                    let gal = path_job(shown, 12.5, if open { TEXT } else { alpha(TEXT, 0.9) }, r.right() - 24.0 - cw - x, ui);
                                    ui.painter().galley(egui::pos2(x, r.center().y - gal.size().y / 2.0), gal, TEXT);
                                    if fi.add + fi.del > 0 {
                                        let xr = r.right() - 24.0;
                                        let dw = ui.painter().layout_no_wrap(format!("−{}", fi.del), egui::FontId::monospace(11.5), BAD).size().x;
                                        ui.painter().text(egui::pos2(xr, r.center().y), egui::Align2::RIGHT_CENTER, format!("−{}", fi.del), egui::FontId::monospace(11.5), BAD);
                                        ui.painter().text(egui::pos2(xr - dw - 8.0, r.center().y), egui::Align2::RIGHT_CENTER, format!("+{}", fi.add), egui::FontId::monospace(11.5), OK);
                                    }
                                    caret_side(ui.painter(), egui::pos2(r.right() - 10.0, r.center().y), DIM, open);
                                    let tip = match fi.mark { 'A' => "added", 'D' => "deleted", '?' => "new, not tracked yet", _ => "modified" };
                                    if resp.on_hover_text(format!("{f}\n{tip}{}\nClick to {} its changes", if busy_chat { "\nits chat is still working" } else { "" }, if open { "hide" } else { "show" })).clicked() {
                                        if open { me.git.fold = true; } else { me.git.pick = Some((project.clone(), f.clone())); me.git.fold = false; }
                                    }
                                    // The open file's diff, right under it.
                                    if open {
                                        let text = if demo { Some(Arc::new(crate::ui::demo::DEMO_DIFF.to_string())) } else { me.b.git_file_diff(&project, f, &st) };
                                        ui.add_space(2.0);
                                        match text {
                                            None => { ui.horizontal(|ui| { ui.add_space(30.0); ui.spinner(); ui.label(RichText::new("Reading the diff…").size(12.0).color(DIM)); }); }
                                            Some(text) => {
                                                let rows = me.diff_rows_for(&text, true);
                                                let h = (rows.len() as f32 * ROW + 4.0).clamp(ROW + 4.0, 420.0);
                                                let dr = Rect::from_min_size(egui::pos2(r.left() + 22.0, ui.cursor().top()), Vec2::new(w - 22.0, h));
                                                ui.allocate_rect(dr, Sense::hover());
                                                ui.painter().rect_filled(dr, 6.0, Color32::from_rgb(5, 6, 10));
                                                ui.scope_builder(egui::UiBuilder::new().max_rect(dr.shrink(1.0)), |ui| { ui.set_clip_rect(dr.shrink(1.0)); diff_view(ui, &rows, ("git-inline", &project, f)); });
                                                ui.painter().rect_stroke(dr, 6.0, Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
                                            }
                                        }
                                        ui.add_space(6.0);
                                    }
                                }
                            }
                        });

                        // 2. Say what it is: summary + description, filled from the chats until you type.
                        step_head(ui, 2, "Say what it is", if auto_on { "drafted from the chats, edit freely" } else { "" });
                        indented(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            let w = ui.available_width();
                            let boxed = |ui: &mut egui::Ui, te: egui::TextEdit| ui.add_enabled(idle, te.frame(egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(6).inner_margin(Margin::symmetric(8, 6))).desired_width(w - 16.0));
                            let r = boxed(ui, egui::TextEdit::singleline(&mut me.git.msg).hint_text("Summary (required)").font(egui::FontId::proportional(13.0)));
                            if r.changed() { me.git.auto = None; }
                            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let d = boxed(ui, egui::TextEdit::multiline(&mut me.git.desc).hint_text("Description").desired_rows(3).font(egui::FontId::proportional(12.5)));
                            if d.changed() { me.git.auto = None; }
                            // "Draft": a summary written from the ticked files' diff (one small call on the API key); only offered when the helpers are on.
                            if demo || me.b.extras_flag.load(std::sync::atomic::Ordering::Relaxed) {
                                let drafting = me.b.git_draft_busy(&project);
                                if let Some(d) = me.b.git_draft_take(&project) {
                                    if me.git.draft_from.take().is_some_and(|was| was == me.git.msg) { me.git.msg = d; me.git.auto = None; } else { me.b.toast(format!("Draft (not put in, you typed meanwhile): {d}"), false); }
                                }
                                if drafting { ui.ctx().request_repaint_after(Duration::from_millis(300)); }
                                if ui.add_enabled_ui(idle && n > 0 && !drafting, |ui| button(ui, if drafting { "Drafting…" } else { "✦ Draft" }, Btn::Ghost, true).on_hover_text("Write the summary from the ticked files' changes (one small call on your API key). You can edit it before committing").on_disabled_hover_text(if n == 0 { "Tick at least one file" } else { "One moment" })).inner.clicked() {
                                    me.git.draft_from = Some(me.git.msg.clone());
                                    me.b.git_draft(&project, ticked_all.clone());
                                }
                            }
                            // A chat still working on files you're about to commit: say so before the click, not after.
                            if !still.is_empty() {
                                let t = still.iter().map(|(c, k)| format!("{c} ({})", plural(*k, "file"))).collect::<Vec<_>>().join(", ");
                                ui.add(egui::Label::new(RichText::new(format!("Still working: {t}. Their files may change after you commit.")).size(11.5).color(YOU)).wrap()).on_hover_text("These chats are busy and may change these files again after you commit. Untick them or wait until they finish");
                            }
                            if enter && idle && n > 0 && msg_ok { op = Some(commit_op(&full_msg(&me.git.msg, &me.git.desc), ticked_all.clone(), st.files.len())); }
                        });

                        // 3. Save and send.
                        step_head(ui, 3, if matches!(sync_act, Some(GitOp::Push)) { "Save and send" } else { "Save" }, "");
                        ui.horizontal(|ui| {
                            ui.add_space(29.0);
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let label = format!("Commit {} to {}", plural(n, "file"), st.branch);
                            let ok = idle && n > 0 && msg_ok;
                            let bw = (ui.painter().layout_no_wrap(label.clone(), semibold(13.0), TEXT).size().x + 40.0).max(180.0);
                            let clicked = ui.add_enabled_ui(ok, |ui| ui.add_sized(Vec2::new(bw, 32.0), egui::Button::new(RichText::new(&label).font(semibold(13.0)).color(if ok { Color32::WHITE } else { DIM })).fill(if ok { ACCENT } else { PANEL2 }).corner_radius(6))
                                .on_hover_text("Commits the ticked files only; the rest stays as it is").on_disabled_hover_text(if n == 0 { "Tick at least one file" } else if !idle { "One moment" } else { "Type a summary first" })).inner.clicked();
                            if ok && clicked { op = Some(commit_op(&full_msg(&me.git.msg, &me.git.desc), ticked_all.clone(), st.files.len())); }
                            if let Some(GitOp::Push) = sync_act {
                                ui.label(RichText::new("then").size(12.5).color(DIM));
                                if ui.add_enabled_ui(idle, |ui| ui.add_sized(Vec2::new(110.0, 32.0), egui::Button::new(RichText::new(&sync_label).size(13.0).color(TEXT)).fill(PANEL2).stroke(Stroke::new(1.0, LINE2)).corner_radius(6)).on_hover_text(sync_tip)).inner.clicked() { op = Some(GitOp::Push); }
                            }
                        });
                    });
                });
            });
        }

        if let Some(p) = go { self.git.narrow_diff = false; self.select(Sel::Git(p)); }
        if let Some(op) = op {
            if matches!(op, GitOp::Commit(_) | GitOp::CommitPaths(..)) { if demo { self.git.msg.clear(); self.git.desc.clear(); } else { self.git.committing = Some((st.files.clone(), false)); } }
            if !demo { self.b.git_run(&project, op); }
        }
    }

    /// A diff's rows, parsed once per text (`one_file`: no file row, the path is already shown above it).
    fn diff_rows_for(&mut self, text: &Arc<String>, one_file: bool) -> Arc<Vec<DRow>> {
        let key = Arc::as_ptr(text) as usize;
        match &self.git.rows { Some((k, r)) if *k == key => r.clone(), _ => { let r: Arc<Vec<DRow>> = Arc::new(diff_rows(text).into_iter().filter(|r| !(one_file && matches!(r, DRow::File(_)))).collect()); self.git.rows = Some((key, r.clone())); r } }
    }

    /// The right side for a picked commit (its message and patch), or what to do next when nothing is changed.
    #[allow(clippy::too_many_arguments)]
    fn git_right(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str, st: &Status, log: Option<&Vec<Commit>>, narrow: bool, demo: bool, now: f64, op: &mut Option<GitOp>, chats: &[(&SessionView, &[String])]) {
        if narrow {
            ui.horizontal(|ui| { ui.add_space(6.0); if ui.add(egui::Button::new(RichText::new("‹ Timeline").size(12.5).color(DIM)).frame(false)).clicked() { self.git.narrow_diff = false; } });
        }
        if !self.git.history { self.git_nothing(ui, snap, project, st, now, op, chats); return; }
        let Some(c) = log.and_then(|l| l.iter().find(|c| self.git.commit.as_ref().is_some_and(|(_, s)| *s == c.sha))) else { return };
        egui::Frame::new().inner_margin(Margin { left: 16, right: 16, top: 10, bottom: 10 }).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(&c.subject).font(semibold(14.5)).color(TEXT)).wrap());
            ui.label(RichText::new(format!("{} · {} · {}{}", c.author, c.short, crate::git::ago(now, c.at), if !c.pushed && st.upstream { " · only on this PC, not pushed" } else { "" })).size(11.5).color(DIM));
            if !c.body.is_empty() { ui.add_space(4.0); ui.add(egui::Label::new(RichText::new(&c.body).size(12.0).color(alpha(TEXT, 0.85))).wrap()); }
        });
        let text = if demo { Some(Arc::new(crate::ui::demo::DEMO_DIFF.to_string())) } else { self.b.git_show(project, &c.sha) };
        let Some(text) = text else { ui.horizontal(|ui| { ui.add_space(14.0); ui.spinner(); ui.label(RichText::new("Reading the diff…").size(12.0).color(DIM)); }); return };
        let rows = self.diff_rows_for(&text, false);
        diff_view(ui, &rows, ("git-diff", project, Arc::as_ptr(&text) as usize));
    }

    /// Nothing to commit: like GitHub Desktop's "No local changes", the next useful steps as cards.
    #[allow(clippy::too_many_arguments)]
    fn git_nothing(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str, st: &Status, now: f64, op: &mut Option<GitOp>, chats: &[(&SessionView, &[String])]) {
        let _ = snap;
        let idle = self.b.git_busy(project).is_none() || self.demo.is_some();
        egui::ScrollArea::vertical().id_salt(("git-nothing", project)).auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(28.0);
            let w = ui.available_width().min(560.0);
            let pad = ((ui.available_width() - w) / 2.0).max(12.0);
            ui.horizontal(|ui| { ui.add_space(pad); ui.vertical(|ui| {
                ui.set_width(w);
                ui.label(RichText::new("No local changes").font(semibold(20.0)).color(TEXT));
                ui.add_space(2.0);
                ui.label(RichText::new("Nothing here is waiting to be committed. What you can do next:").size(13.0).color(DIM));
                ui.add_space(12.0);
                let card = |ui: &mut egui::Ui, title: &str, sub: &str, btn: &str, primary: bool| -> bool {
                    let mut hit = false;
                    egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(8).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                        ui.set_width(w - 30.0);
                        ui.horizontal(|ui| {
                            let bw = 30.0 + btn.chars().count() as f32 * 7.5;
                            ui.allocate_ui_with_layout(Vec2::new(ui.available_width() - bw - 10.0, 34.0), Layout::top_down(Align::Min), |ui| {
                                ui.label(RichText::new(title).font(semibold(13.5)).color(TEXT));
                                ui.add(egui::Label::new(RichText::new(sub).size(12.0).color(DIM)).wrap());
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| { hit = ui.add_enabled_ui(idle, |ui| button(ui, btn, if primary { Btn::Primary } else { Btn::Normal }, true)).inner.clicked(); });
                        });
                    });
                    ui.add_space(8.0);
                    hit
                };
                let dv = st.diverged();
                if st.upstream && dv && card(ui, "Merge the remote's commits", &format!("You have {} the remote doesn't, and it has {} you don't.", plural(st.ahead as usize, "commit"), st.behind), "Merge", true) { *op = Some(GitOp::Merge); }
                if st.upstream && !dv && st.ahead > 0 && card(ui, &format!("Push {} to the remote", plural(st.ahead as usize, "commit")), "Your commits are only on this PC until they're pushed.", "Push", true) { *op = Some(GitOp::Push); }
                if st.upstream && !dv && st.behind > 0 && card(ui, &format!("Pull {} from the remote", plural(st.behind as usize, "commit")), "Someone (or another PC) pushed work you don't have yet.", "Pull", true) { *op = Some(GitOp::Pull); }
                if st.upstream && st.ahead == 0 && st.behind == 0 && card(ui, "Check the remote for new commits", &format!("Last fetched {}. It's fetched by itself every few minutes too.", crate::git::ago(now, st.fetched)), "Fetch", false) { *op = Some(GitOp::Fetch); }
                if !st.upstream { card(ui, "This branch has no remote", "There is nothing to push to or pull from. Set one up in a terminal (or ask a chat) to sync it.", "", false); }
                if card(ui, "Open the project folder", "Look at the files in Explorer.", "Show in Explorer", false) { self.b.open_folder(project); }
                let busy: Vec<String> = chats.iter().filter(|c| c.0.level == Level::Busy).map(|c| if c.0.name.trim().is_empty() { "Untitled chat".to_string() } else { c.0.name.clone() }).collect();
                if !busy.is_empty() { ui.label(RichText::new(format!("Working here now: {}. Their changes show up on the left as they're made.", busy.join(", "))).size(12.0).color(BUSY)); }
            }); });
        });
    }
}

/// A diff drawn like an editor: old and new line numbers, tinted added / removed lines, hunk and file headers. Only the visible rows are laid out.
fn diff_view(ui: &mut egui::Ui, rows: &[DRow], salt: impl std::hash::Hash + std::fmt::Debug) {
    let font = egui::FontId::monospace(12.0);
    let cw = ui.fonts_mut(|f| f.glyph_width(&font, 'm'));
    let wide = rows.iter().map(|r| match r { DRow::Line { text, .. } => text.chars().count() + text.matches('\t').count() * 3, DRow::Hunk(t) | DRow::Note(t) | DRow::File(t) => t.chars().count() }).max().unwrap_or(0);
    let num_w = 46.0;
    let gutter = num_w * 2.0;
    let inner = (gutter + 22.0 + wide as f32 * cw + 24.0).max(ui.available_width());
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::both().id_salt(salt).auto_shrink([false, false]).show_rows(ui, ROW, rows.len(), |ui, range| {
        ui.set_min_width(inner);
        for row in &rows[range] {
            let (r, _) = ui.allocate_exact_size(Vec2::new(inner, ROW), Sense::hover());
            let p = ui.painter();
            let y = r.center().y;
            let g = Rect::from_min_max(r.min, egui::pos2(r.left() + gutter, r.bottom()));
            match row {
                DRow::File(path) => { p.rect_filled(r, 0.0, PANEL3); p.text(egui::pos2(r.left() + 12.0, y), egui::Align2::LEFT_CENTER, path, semibold(12.0), TEXT); }
                DRow::Hunk(t) => { p.rect_filled(r, 0.0, alpha(BUSY, 0.10)); p.rect_filled(g, 0.0, alpha(BUSY, 0.16)); p.text(egui::pos2(r.left() + gutter + 12.0, y), egui::Align2::LEFT_CENTER, t, font.clone(), alpha(BUSY, 0.9)); }
                DRow::Note(t) => { p.text(egui::pos2(r.left() + 12.0, y), egui::Align2::LEFT_CENTER, t, egui::FontId::proportional(12.0), DIM); }
                DRow::Line { sign, old, new, text } => {
                    let (bg, gbg, fg) = match sign { '+' => (alpha(OK, 0.13), alpha(OK, 0.22), TEXT), '-' => (alpha(BAD, 0.13), alpha(BAD, 0.22), TEXT), _ => (Color32::TRANSPARENT, PANEL, alpha(TEXT, 0.8)) };
                    p.rect_filled(r, 0.0, bg);
                    p.rect_filled(g, 0.0, gbg);
                    if let Some(n) = old { p.text(egui::pos2(r.left() + num_w - 8.0, y), egui::Align2::RIGHT_CENTER, n.to_string(), font.clone(), DIM2); }
                    if let Some(n) = new { p.text(egui::pos2(r.left() + gutter - 8.0, y), egui::Align2::RIGHT_CENTER, n.to_string(), font.clone(), DIM2); }
                    if *sign != ' ' { p.text(egui::pos2(r.left() + gutter + 8.0, y), egui::Align2::LEFT_CENTER, sign.to_string(), font.clone(), if *sign == '+' { OK } else { BAD }); }
                    p.text(egui::pos2(r.left() + gutter + 22.0, y), egui::Align2::LEFT_CENTER, text.replace('\t', "    "), font.clone(), fg);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_rows_number_old_and_new_lines() {
        let rows = diff_rows("diff --git a/x.rs b/x.rs\nindex 1..2 100644\n--- a/x.rs\n+++ b/x.rs\n@@ -10,3 +10,4 @@ fn f() {\n a\n-b\n+c\n+d\n e\n\\ No newline at end of file\n");
        assert_eq!(rows[0], DRow::File("x.rs".into()));
        assert!(matches!(&rows[1], DRow::Hunk(h) if h.starts_with("@@ -10,3")));
        let l = |r: &DRow| match r { DRow::Line { sign, old, new, text } => (*sign, *old, *new, text.clone()), _ => panic!("{r:?}") };
        assert_eq!(l(&rows[2]), (' ', Some(10), Some(10), "a".into()));
        assert_eq!(l(&rows[3]), ('-', Some(11), None, "b".into()));
        assert_eq!(l(&rows[4]), ('+', None, Some(11), "c".into()));
        assert_eq!(l(&rows[5]), ('+', None, Some(12), "d".into()));
        assert_eq!(l(&rows[6]), (' ', Some(12), Some(13), "e".into()));
        assert_eq!(rows.len(), 7);
    }

    #[test]
    fn diff_rows_untracked_file_and_notes() {
        let rows = diff_rows("new file: a.txt\n+one\n+two");
        assert_eq!(rows[0], DRow::Note("new file: a.txt".into()));
        assert!(matches!(&rows[2], DRow::Line { sign: '+', new: Some(2), .. }));
        assert_eq!(diff_rows("No changes."), vec![DRow::Note("No changes.".into())]);
        let folder = diff_rows("new folder, 2 files:\n+ a.md\n+ b.md");
        assert!(folder.iter().all(|r| matches!(r, DRow::Note(_))), "{folder:?}");
    }

    #[test]
    fn suggestion_follows_the_chats() {
        assert_eq!(suggest(&[]), (String::new(), String::new()));
        assert_eq!(suggest(&[("Wall jump".into(), Some("Added wall jump.".into()), 3)]), ("Wall jump".into(), "Added wall jump.".into()));
        let (s, d) = suggest(&[("A".into(), Some("Did a.\nmore".into()), 1), ("B".into(), None, 2)]);
        assert_eq!(s, "A, B");
        assert_eq!(d, "- A: Did a.\n- B (2 files)");
        assert_eq!(full_msg(" fix: x ", "  "), "fix: x");
        assert_eq!(full_msg("fix: x", "why\n"), "fix: x\n\nwhy");
    }
}
