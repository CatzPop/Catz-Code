// Git pane (mockups/git-compact.html ?only=g2): one repo's state, its changed files grouped by the chat that touched them (a tick each),
// the diff of the picked file, and the commit box. Opened from a project's git badge in the sidebar (`Sel::Git`). Draws only: git runs on
// backend threads (`backend/gitops.rs`: `git_detail`, `git_file_diff`, `git_run`), nothing is pushed without a click.
use super::*;
use crate::git::{FileInfo, Status};
use crate::home_tree::{GIT_CHANGED, GIT_PULL, GIT_PUSH};
use egui::text::{LayoutJob, TextFormat};

#[derive(Default)]
pub struct GitUi {
    /// Files the user unticked (`tkey`); every other changed file is ticked.
    unticked: HashSet<String>,
    /// The file whose diff shows: (project, path as in `Status.files`).
    pick: Option<(String, String)>,
    /// The commit message being typed.
    msg: String,
    /// A commit was asked for: the changed files then, and whether its "Committing…" has shown yet. The message is cleared only when it worked.
    committing: Option<(Vec<String>, bool)>,
    /// A draft was asked for: the message as it was then. The draft fills the box only if nothing was typed meanwhile.
    draft_from: Option<String>,
}
fn tkey(project: &str, path: &str) -> String { format!("{project}\0{path}") }
fn needs_something(s: &Status) -> bool { s.changed() > 0 || s.ahead > 0 || s.behind > 0 }

/// The commit a "Commit" click asks for: every change of the repo when all are picked (also renames), else exactly the picked paths.
pub(super) fn commit_op(msg: &str, paths: Vec<String>, total: usize) -> GitOp {
    if paths.len() == total { GitOp::Commit(msg.trim().to_string()) } else { GitOp::CommitPaths(msg.trim().to_string(), paths) }
}

fn mark_color(m: char) -> Color32 { match m { 'A' => OK, 'D' => BAD, '?' => DIM, _ => YOU } }

impl Ui {
    /// The project a Git pane shows: `p` when it is a repo, else the first repo that needs something, else the first repo.
    pub(super) fn git_project(&self, snap: &Snapshot, p: &str) -> String {
        if !p.is_empty() && snap.git.contains_key(p) { return p.to_string(); }
        let first = |f: &dyn Fn(&Status) -> bool| snap.projects.iter().find(|x| snap.git.get(&x.path).is_some_and(f)).map(|x| x.path.clone());
        first(&needs_something).or_else(|| first(&|_| true)).unwrap_or_else(|| p.to_string())
    }

    pub(super) fn git_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str) {
        let project = self.git_project(snap, project);
        let demo = self.demo.as_deref() == Some("git");
        let Some(st) = snap.git.get(&project).cloned() else {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| { ui.label(RichText::new("This project is not in a git repository.").size(13.0).color(DIM)); });
            return;
        };
        if !demo { ui.ctx().request_repaint_after(Duration::from_secs(5)); }
        let now = now_ms();
        let busy = if demo { None } else { self.b.git_busy(&project) };
        let idle = busy.is_none();
        if let Some((before, seen)) = &mut self.git.committing {
            if busy.is_some() { *seen = true; }
            else if *seen { if *before != st.files { self.git.msg.clear(); } self.git.committing = None; }
        }
        let name = snap.projects.iter().find(|p| p.path == project).map(|p| p.name.clone()).unwrap_or_default();

        // What git says about each file (marks, line counts): the last read, refreshed on a thread.
        let detail = if demo { None } else { self.b.git_detail(&project, &st) };
        let demo_info = if demo { crate::ui::demo::demo_git_info(&st.files) } else { HashMap::new() };
        let info: &HashMap<String, FileInfo> = match &detail { Some(d) => &d.info, None => &demo_info };

        // Files by the chat that touched them; the newest chat first. Chats in their own worktree changed another checkout.
        let mut chats: Vec<(&SessionView, &[String])> = snap.sessions.iter()
            .filter(|s| project_key(&snap.projects, &s.cwd).as_deref() == Some(project.as_str()) && chat_worktree(&project, &s.cwd, s.board_step).is_none())
            .filter_map(|s| snap.changes.get(&s.session_id).map(|c| (s, c.touched.as_slice()))).collect();
        chats.sort_by(|a, b| b.0.last_ts.partial_cmp(&a.0.last_ts).unwrap_or(std::cmp::Ordering::Equal));
        let touched: Vec<&[String]> = chats.iter().map(|c| c.1).collect();
        let groups = crate::changes::group_files(&st.files, &st.prefix, &touched);

        // Keep the tick set to files that are still changed, and the pick on one of them.
        let pfx = format!("{project}\0");
        self.git.unticked.retain(|k| match k.strip_prefix(&pfx) { Some(f) => st.files.iter().any(|x| x == f), None => true });
        if !self.git.pick.as_ref().is_some_and(|(p, f)| *p == project && st.files.contains(f)) { self.git.pick = st.files.first().map(|f| (project.clone(), f.clone())); }
        let ticked_all: Vec<String> = st.files.iter().filter(|f| !self.git.unticked.contains(&tkey(&project, f))).cloned().collect();

        let mut op: Option<GitOp> = None;
        let mut go: Option<String> = None;
        let msg_ok = !self.git.msg.trim().is_empty();

        // Repos that need something (and this one) as tabs.
        egui::Panel::top("git_tabs").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 2 })).show(ui, |ui| {
            egui::ScrollArea::horizontal().id_salt("git_tabs_scroll").auto_shrink([false, true]).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for p in &snap.projects {
                        let Some(g) = snap.git.get(&p.path) else { continue };
                        if p.path != project && !needs_something(g) { continue; }
                        let mut job = LayoutJob::default();
                        let f = |c: Color32, size: f32| TextFormat { font_id: egui::FontId::proportional(size), color: c, ..Default::default() };
                        job.append(&p.name, 0.0, f(TEXT, 12.5));
                        if g.changed() > 0 { job.append(&format!("  ±{}", g.changed()), 0.0, f(GIT_CHANGED, 11.0)); }
                        if g.ahead > 0 { job.append(&format!("  push {}", g.ahead), 0.0, f(GIT_PUSH, 11.0)); }
                        if g.behind > 0 { job.append(&format!("  pull {}", g.behind), 0.0, f(GIT_PULL, 11.0)); }
                        if ui.add(egui::Button::new(job).selected(p.path == project)).clicked() { go = Some(p.path.clone()); }
                    }
                });
            });
        });

        // One row: branch, the counts in words, and the actions that fit.
        egui::Panel::top("git_status").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 12, right: 12, top: 4, bottom: 6 })).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
                ui.label(RichText::new(&name).font(semibold(13.5)).color(TEXT));
                ui.label(RichText::new(&st.branch).monospace().size(11.5).color(ACCENT2));
                let commits = |n: u32| format!("{n} commit{}", if n == 1 { "" } else { "s" });
                let mut bits: Vec<String> = vec![if st.changed() > 0 { format!("{} changed", st.changed()) } else { "nothing changed".into() }];
                if st.upstream { bits.push(if st.ahead > 0 { format!("{} to push", commits(st.ahead)) } else { "nothing to push".into() }); bits.push(if st.behind > 0 { format!("{} to pull", commits(st.behind)) } else { "nothing to pull".into() }); }
                else { bits.push("no remote".into()); }
                ui.label(RichText::new(bits.join(" · ")).size(12.0).color(DIM));
                if st.upstream { ui.label(RichText::new(format!("fetched {}", crate::git::ago(now, st.fetched))).size(11.0).color(DIM2)); }
                if st.conflicts > 0 { ui.label(RichText::new(format!("{} with conflicts", st.conflicts)).size(12.0).color(BAD)); }
                if let Some(b) = busy { ui.spinner(); ui.label(RichText::new(b).size(12.0).color(DIM)); return; }
                let dv = st.diverged();
                if st.upstream && button(ui, "Fetch", Btn::Ghost, true).on_hover_text("Ask the remote what's new (changes nothing here)").clicked() { op = Some(GitOp::Fetch); }
                if st.behind > 0 && !dv && button(ui, &format!("Pull {}", st.behind), Btn::Primary, true).on_hover_text("Fetch, then move the branch forward to the remote's").clicked() { op = Some(GitOp::Pull); }
                if st.ahead > 0 && !dv && button(ui, &format!("Push {}", st.ahead), if st.changed() > 0 { Btn::Normal } else { Btn::Primary }, true).on_hover_text("Send your commits to the remote (never forced)").clicked() { op = Some(GitOp::Push); }
                if dv && ui.add_enabled_ui(st.changed() == 0, |ui| button(ui, "Merge", Btn::Primary, true).on_hover_text("Merge the remote's commits into yours (undone if they conflict)").on_disabled_hover_text("Commit your changes first")).inner.clicked() { op = Some(GitOp::Merge); }
            });
        });

        // Commit box at the bottom: the message and "Commit N files to <branch>".
        egui::Panel::bottom("git_commit").show_separator_line(false).frame(egui::Frame::new().fill(HEAD_FILL).inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 8 })).show(ui, |ui| {
            ui.horizontal(|ui| {
                let n = ticked_all.len();
                let label = format!("Commit {n} file{} to {}", if n == 1 { "" } else { "s" }, st.branch);
                let bw = 30.0 + label.chars().count() as f32 * 7.0;
                // "Draft": a subject written from the ticked files' diff (one small call on the API key); only offered when the helpers are on.
                if !demo && self.b.extras_flag.load(std::sync::atomic::Ordering::Relaxed) {
                    let drafting = self.b.git_draft_busy(&project);
                    if let Some(d) = self.b.git_draft_take(&project) {
                        if self.git.draft_from.take().is_some_and(|was| was == self.git.msg) { self.git.msg = d; } else { self.b.toast(format!("Draft (not put in, you typed meanwhile): {d}"), false); }
                    }
                    if drafting { ui.ctx().request_repaint_after(Duration::from_millis(300)); }
                    if ui.add_enabled_ui(idle && n > 0 && !drafting, |ui| button(ui, if drafting { "Drafting…" } else { "Draft" }, Btn::Ghost, true).on_hover_text("Write a commit message from the ticked files' changes (one small call on your API key). You can edit it before committing").on_disabled_hover_text(if n == 0 { "Tick at least one file" } else { "One moment" })).inner.clicked() {
                        self.git.draft_from = Some(self.git.msg.clone());
                        self.b.git_draft(&project, ticked_all.clone());
                    }
                }
                let r = ui.add_enabled(idle, egui::TextEdit::singleline(&mut self.git.msg).hint_text("Commit message").desired_width((ui.available_width() - bw - 8.0).max(120.0)));
                let ok = idle && n > 0 && msg_ok;
                let clicked = ui.add_enabled_ui(ok, |ui| button(ui, &label, Btn::Primary, false).on_hover_text("Commits the ticked files only; the rest stays as it is").on_disabled_hover_text(if n == 0 { "Tick at least one file" } else { "Type a commit message first" })).inner.clicked();
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ok && (clicked || enter) { op = Some(commit_op(&self.git.msg, ticked_all.clone(), st.files.len())); }
            });
        });

        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin { left: 12, right: 12, top: 2, bottom: 6 })).show(ui, |ui| {
            if st.files.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| { ui.label(RichText::new("No changed files.").size(13.0).color(DIM)); });
                return;
            }
            let total_h = ui.available_height();
            egui::ScrollArea::vertical().id_salt("git_files").max_height((total_h * 0.5).max(110.0)).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for g in &groups {
                    let title = match g.chat { Some(ci) => { let s = chats[ci].0; if s.name.trim().is_empty() { "Untitled chat".to_string() } else { s.name.clone() } } None => "Not from a chat".to_string() };
                    let fcount = format!("{}{} file{}", if g.chat.is_some() { "chat · " } else { "" }, g.files.len(), if g.files.len() == 1 { "" } else { "s" });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let mut all = g.files.iter().all(|i| !self.git.unticked.contains(&tkey(&project, &st.files[*i])));
                        if ui.checkbox(&mut all, "").on_hover_text("Tick or untick every file of this group").changed() {
                            for i in &g.files { let k = tkey(&project, &st.files[*i]); if all { self.git.unticked.remove(&k); } else { self.git.unticked.insert(k); } }
                        }
                        let tw = (ui.available_width() - 140.0).max(60.0);
                        ui.allocate_ui_with_layout(egui::vec2(tw, 18.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(&title).font(semibold(12.5)).color(TEXT)).truncate());
                            ui.label(RichText::new(&fcount).size(11.5).color(DIM));
                        });
                        let mine: Vec<String> = g.files.iter().map(|i| &st.files[*i]).filter(|f| !self.git.unticked.contains(&tkey(&project, f))).cloned().collect();
                        let ok = idle && msg_ok && !mine.is_empty();
                        if ui.add_enabled_ui(ok, |ui| button(ui, "Commit only these", Btn::Ghost, true).on_hover_text("Commit this group's ticked files with the message below").on_disabled_hover_text(if !msg_ok { "Type a commit message first" } else { "Tick a file of this group first" })).inner.clicked() {
                            op = Some(commit_op(&self.git.msg, mine, st.files.len()));
                        }
                    });
                    for &i in &g.files {
                        let f = &st.files[i];
                        let fi = info.get(f).cloned().unwrap_or(FileInfo { mark: '?', ..Default::default() });
                        let picked = self.git.pick.as_ref().is_some_and(|(p, x)| *p == project && x == f);
                        let k = tkey(&project, f);
                        let mut on = !self.git.unticked.contains(&k);
                        let mut clicked = false;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add_space(14.0);
                            if ui.checkbox(&mut on, "").changed() { if on { self.git.unticked.remove(&k); } else { self.git.unticked.insert(k.clone()); } }
                            ui.label(RichText::new(fi.mark.to_string()).monospace().size(11.5).color(mark_color(fi.mark)));
                            let w = (ui.available_width() - 78.0).max(40.0);
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 19.0), Sense::click());
                            if picked || resp.hovered() { ui.painter().rect_filled(rect, 4.0, Color32::from_white_alpha(if picked { 22 } else { 10 })); }
                            let shown = f.strip_prefix(st.prefix.as_str()).unwrap_or(f);
                            ui.painter().with_clip_rect(rect).text(rect.left_center() + egui::vec2(5.0, 0.0), egui::Align2::LEFT_CENTER, shown, egui::FontId::monospace(11.5), if picked { TEXT } else { alpha(TEXT, 0.85) });
                            if resp.on_hover_text(f.as_str()).clicked() { clicked = true; }
                            if fi.add > 0 { ui.label(RichText::new(format!("+{}", fi.add)).monospace().size(10.5).color(OK)); }
                            if fi.del > 0 { ui.label(RichText::new(format!("-{}", fi.del)).monospace().size(10.5).color(BAD)); }
                        });
                        if clicked { self.git.pick = Some((project.clone(), f.clone())); }
                    }
                }
            });
            ui.add_space(4.0);
            ui.separator();
            // The diff of the picked file.
            let Some((_, pick)) = self.git.pick.clone() else { return };
            let fi = info.get(&pick).cloned().unwrap_or_default();
            ui.horizontal(|ui| {
                let shown = pick.strip_prefix(st.prefix.as_str()).unwrap_or(&pick).to_string();
                ui.add(egui::Label::new(RichText::new(shown).monospace().size(12.0).strong().color(TEXT)).truncate());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if fi.del > 0 { ui.label(RichText::new(format!("-{}", fi.del)).monospace().size(11.5).color(BAD)); }
                    if fi.add > 0 { ui.label(RichText::new(format!("+{}", fi.add)).monospace().size(11.5).color(OK)); }
                });
            });
            let text: Option<Arc<String>> = if demo { Some(Arc::new(crate::ui::demo::DEMO_DIFF.to_string())) } else { self.b.git_file_diff(&project, &pick, &st) };
            egui::ScrollArea::both().id_salt("git_diff").auto_shrink([false, false]).show(ui, |ui| {
                let Some(text) = text else { ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("Reading the diff…").size(12.0).color(DIM)); }); return };
                let mut job = LayoutJob::default();
                job.wrap.max_width = f32::INFINITY;
                for l in text.lines() {
                    let c = if l.starts_with("+++") || l.starts_with("---") || l.starts_with("diff ") || l.starts_with("index ") { DIM2 } else if l.starts_with('+') { OK } else if l.starts_with('-') { BAD } else if l.starts_with("@@") { BUSY } else { alpha(TEXT, 0.8) };
                    job.append(l, 0.0, TextFormat { font_id: egui::FontId::monospace(11.0), color: c, ..Default::default() });
                    job.append("\n", 0.0, TextFormat { font_id: egui::FontId::monospace(11.0), color: c, ..Default::default() });
                }
                ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
            });
        });

        if let Some(p) = go { self.select(Sel::Git(p)); }
        if let Some(op) = op {
            if matches!(op, GitOp::Commit(_) | GitOp::CommitPaths(..)) { if demo { self.git.msg.clear(); } else { self.git.committing = Some((st.files.clone(), false)); } }
            if !demo { self.b.git_run(&project, op); }
        }
    }
}
