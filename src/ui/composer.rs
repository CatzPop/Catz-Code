// Message box, attachments, the folder picker and the git buttons of a chat.
use super::*;

impl Ui {
    /// Message box. `extra` draws into the bottom row (pickers on the new-chat screen).
    /// Returns true when the user pressed Send / Enter with text.
    pub(super) fn composer(&mut self, ui: &mut egui::Ui, key: &str, busy: bool, show_stop: bool, extra: impl FnOnce(&mut egui::Ui)) -> bool {
        let mut send = false;
        let mut stop = false;
        let te_id = egui::Id::unique(("composer", key)); // stable: focus survives cards appearing above; undo stays per session
        let focused = ui.memory(|m| m.has_focus(te_id));
        // Images: pasted while typing here, or dropped anywhere on the window while this composer is showing.
        let (pasted, dropped, hovering) = ui.input(|i| (
            if focused { i.events.iter().filter_map(|e| if let egui::Event::PasteImage(img) = e { Some(img.clone()) } else { None }).collect::<Vec<_>>() } else { vec![] },
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>(),
            !i.raw.hovered_files.is_empty(),
        ));
        // Two panes: files dropped (and the drop highlight) go to the composer of the pane under the pointer.
        let mine = ui.input(|i| i.pointer.hover_pos()).map_or(self.cur_pane == self.panes.last, |p| self.pane_rect.contains(p));
        let (dropped, hovering) = if mine { (dropped, hovering) } else { (vec![], false) };
        for img in pasted {
            let (tx, k, busy) = (self.att_tx.clone(), key.to_string(), self.att_busy.clone());
            busy.fetch_add(1, SeqCst);
            std::thread::spawn(move || { let _ = tx.send((k, crate::attach::from_color_image(&img, "Pasted image"))); busy.fetch_sub(1, SeqCst); });
        }
        if !dropped.is_empty() { self.load_files(key, dropped); }
        while let Ok((k, files)) = self.pick_rx.try_recv() { self.load_files(&k, files); }
        while let Ok((k, r)) = self.att_rx.try_recv() {
            match r { Ok(img) => self.attach.entry(k).or_default().push(img), Err(e) => self.b.toast(e, true) }
        }
        if self.att_busy.load(SeqCst) > 0 { ui.ctx().request_repaint_after(Duration::from_millis(100)); }
        if self.demo.as_deref() == Some("attach") && !self.attach.contains_key(key) {
            // `--shot --demo attach`: two fake attachments, to check the look.
            let fake: Vec<_> = [[220, 60, 60], [60, 140, 230]].iter().filter_map(|c| crate::attach::from_bytes(&crate::attach::test_png(*c), "demo.png").ok()).collect();
            self.attach.insert(key.to_string(), fake);
            self.att_paths.insert(key.to_string(), vec![(r"D:\Projects\demo\src\main.rs".into(), false), (r"D:\Projects\demo\assets".into(), true)]);
        }
        self.attachment_row(ui, key, hovering);
        let mut pick: Option<bool> = None; // Some(true) = folder dialog
        // Typing "/" in a chat lists the dashboard's commands; clicking one fills it in.
        if key != "new" {
            let typed = self.drafts.get(key).cloned().unwrap_or_default();
            if typed.starts_with('/') && !typed.contains(char::is_whitespace) {
                let hits: Vec<_> = CHAT_COMMANDS.iter().filter(|(c, _)| c.starts_with(typed.as_str())).collect();
                if !hits.is_empty() {
                    let mut chosen = None;
                    egui::Frame::new().fill(white(0.04)).stroke(Stroke::new(1.0, LINE2)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (c, d) in hits {
                            let r = ui.horizontal(|ui| { ui.label(RichText::new(*c).font(semibold(13.0)).color(TEXT)); ui.label(RichText::new(*d).size(12.0).color(DIM)); }).response;
                            if ui.interact(r.rect, egui::Id::new(("slash", key, *c)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { chosen = Some(*c); }
                        }
                    });
                    if let Some(c) = chosen { self.drafts.insert(key.to_string(), format!("{c} ")); self.focus_composer = true; }
                    ui.add_space(6.0);
                }
            }
        }
        let text = self.drafts.entry(key.to_string()).or_default();
        // The box's top edge drags to make it taller (one height for every chat, another for the new-chat screen).
        let gk = if key == "new" { "new" } else { "chat" };
        let user_h = crate::look::box_height(ui.ctx(), gk);
        let mut te_h = 0.0;
        let frame = input_frame(focused || hovering, 16, Margin { left: 12, right: 8, top: 8, bottom: 6 }).show(ui, |ui| {
            let te = egui::TextEdit::multiline(text).id(te_id).hint_text(if busy { "Message Claude… (it reads this now and replies without stopping)" } else { "Message Claude…" })
                .desired_rows(2).desired_width(f32::INFINITY).frame(egui::Frame::NONE).min_size(egui::vec2(0.0, user_h.unwrap_or(0.0)))
                .return_key(Some(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, Key::Enter)));
            let r = ui.add(te);
            te_h = r.rect.height();
            if self.focus_composer && self.cur_pane == self.panes.last { r.request_focus(); self.focus_composer = false; }
            if r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift) { send = true; }
            ui.add_space(2.0);
            // The pickers wrap in a narrow pane, and Send moves to its own line when it doesn't fit beside them.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                let r = button(ui, "📎 Attach", Btn::Ghost, false).on_hover_text("Attach files, folders or images. You can also drop them on the window, or paste an image with Ctrl+V.");
                egui::Popup::menu(&r).show(|ui| {
                    ui.set_min_width(150.0);
                    if ui.add(egui::Button::new("Files…").min_size(Vec2::new(ui.available_width(), 30.0))).clicked() { pick = Some(false); ui.close(); }
                    if ui.add(egui::Button::new("Folder…").min_size(Vec2::new(ui.available_width(), 30.0))).clicked() { pick = Some(true); ui.close(); }
                });
                extra(ui);
                // (a wrapping row reports the whole row as available: measure what is left of this line)
                let mut rem = ui.max_rect().right() - ui.cursor().left();
                if rem < 110.0 { ui.end_row(); rem = ui.max_rect().width(); }
                ui.allocate_ui_with_layout(Vec2::new(rem, 30.0), Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Send ➤", Btn::Primary, false).clicked() { send = true; }
                    if show_stop && button(ui, "■ Stop", Btn::Normal, false).clicked() { stop = true; }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        // Busy: Enter sends into the running turn (quick side reply), Ctrl+Enter queues it (the chat view picks the path).
                        let hint = if busy { "Enter to send now · Ctrl+Enter to queue · Shift+Enter for a new line" } else { "Enter to send · Shift+Enter for a new line" };
                        let r = ui.add(egui::Label::new(RichText::new(hint).size(11.5).color(DIM2)).truncate());
                        if busy { r.on_hover_text("Enter: Claude takes it in at its next step and answers you in a line right away, without stopping.\nCtrl+Enter: it waits until this turn ends.\n/now <message>: stops the turn and sends it."); }
                    });
                });
            });
        });
        crate::look::size_grip(ui, gk, frame.response.rect, te_h, true, 36.0, (ui.ctx().content_rect().height() * 0.6).max(80.0));
        if stop && key != "new" { self.b.chat_interrupt(key); }
        if let Some(folder) = pick {
            // Off the UI thread: the dialog is modal. The picks come back through `pick_rx` (images are decoded from there).
            let (tx, k, ctx) = (self.pick_tx.clone(), key.to_string(), ui.ctx().clone());
            std::thread::spawn(move || {
                let d = rfd::FileDialog::new();
                let files = if folder { d.set_title("Attach folders").pick_folders() } else { d.set_title("Attach files").pick_files() }.unwrap_or_default();
                if !files.is_empty() { let _ = tx.send((k, files)); ctx.request_repaint(); }
            });
        }
        let text = self.drafts.get(key).map(|t| t.trim().to_string()).unwrap_or_default();
        let has_images = self.attach.get(key).is_some_and(|a| !a.is_empty()) || self.att_paths.get(key).is_some_and(|a| !a.is_empty());
        if send && self.att_busy.load(SeqCst) > 0 { self.b.toast("Still loading an image, one moment", false); return false; }
        if send && text.is_empty() && !has_images { return false; }
        if send { if let Some(t) = self.drafts.get_mut(key) { *t = t.trim_end_matches('\n').to_string(); } }
        send
    }

    /// Folder dialog off the UI thread (it's modal); the picks come back through `dir_rx` in `poll`.
    pub(super) fn pick_folders(&self, ctx: &egui::Context, target: Option<String>) {
        let (tx, ctx) = (self.dir_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new().set_title("Folders Claude can also use in this chat").pick_folders().unwrap_or_default();
            let picked: Vec<String> = picked.iter().map(|p| p.to_string_lossy().to_string()).collect();
            if !picked.is_empty() { let _ = tx.send((target, picked)); ctx.request_repaint(); }
        });
    }

    pub(super) fn load_files(&mut self, key: &str, files: Vec<std::path::PathBuf>) {
        for f in files {
            // Images go in as real image blocks; any other file or a folder goes in as its path (Claude reads it from disk).
            let dir = f.is_dir(); // one stat per dropped item
            if dir || !crate::attach::is_image_path(&f) {
                let list = self.att_paths.entry(key.to_string()).or_default();
                if !list.iter().any(|(p, _)| p == &f) { list.push((f, dir)); }
                continue;
            }
            let (tx, k, busy) = (self.att_tx.clone(), key.to_string(), self.att_busy.clone());
            busy.fetch_add(1, SeqCst);
            std::thread::spawn(move || { let _ = tx.send((k, crate::attach::from_file(&f))); busy.fetch_sub(1, SeqCst); });
        }
    }

    /// The message text with the attached files and folders listed under it (and taken off the composer).
    pub(super) fn with_paths(&mut self, key: &str, text: String) -> String {
        let Some(list) = self.att_paths.remove(key).filter(|l| !l.is_empty()) else { return text };
        let mut out = text.trim_end().to_string();
        if !out.is_empty() { out.push_str("\n\n"); }
        out.push_str("Attached (read them from disk):");
        for (p, dir) in list { out.push_str(&format!("\n- {} `{}`", if dir { "folder" } else { "file" }, p.display())); }
        out
    }

    /// Thumbnails of the images and chips of the files/folders waiting to be sent, each with a round ✕ to remove it.
    pub(super) fn attachment_row(&mut self, ui: &mut egui::Ui, key: &str, hovering: bool) {
        let list = self.attach.get(key).cloned().unwrap_or_default();
        let paths = self.att_paths.get(key).cloned().unwrap_or_default();
        let loading = self.att_busy.load(SeqCst) > 0;
        if list.is_empty() && paths.is_empty() && !loading && !hovering { return; }
        let mut remove = None;
        let mut remove_path = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            for img in &list {
                let tex = self.thumbs.entry(img.uid).or_insert_with(|| ui.ctx().load_texture(format!("att{}", img.uid), img.thumb.clone(), egui::TextureOptions::LINEAR)).clone();
                let size = Vec2::splat(64.0);
                let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
                let sz = tex.size_vec2();
                let fit = (size.x / sz.x).min(size.y / sz.y);
                let img_rect = egui::Rect::from_center_size(rect.center(), sz * fit);
                ui.painter().rect_filled(rect, CornerRadius::same(8), white(0.04));
                ui.painter().image(tex.id(), img_rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
                resp.on_hover_text(&img.name);
                let c = rect.right_top() + Vec2::new(-9.0, 9.0);
                let xr = ui.interact(egui::Rect::from_center_size(c, Vec2::splat(18.0)), egui::Id::unique(("att_x", img.uid)), Sense::click());
                ui.painter().circle_filled(c, 8.0, if xr.hovered() { BAD } else { Color32::from_black_alpha(200) });
                let d = 3.0;
                ui.painter().line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], Stroke::new(1.5, Color32::WHITE));
                ui.painter().line_segment([c + Vec2::new(d, -d), c + Vec2::new(-d, d)], Stroke::new(1.5, Color32::WHITE));
                if xr.on_hover_text("Remove").clicked() { remove = Some(img.uid); }
            }
            for (i, (p, dir)) in paths.iter().enumerate() {
                let mut name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string());
                if name.chars().count() > 36 { name = format!("{}…", name.chars().take(35).collect::<String>()); }
                let galley = ui.painter().layout_no_wrap(name, egui::FontId::proportional(12.5), *TEXT);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 56.0, 30.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(8), white(0.04));
                ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
                let ic = egui::pos2(rect.left() + 15.0, rect.center().y);
                if *dir { crate::look::folder_icon(ui.painter(), ic, *DIM) } else { crate::look::tool_icon(ui.painter(), ic, "Read", *DIM) }
                ui.painter().galley(egui::pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0), galley, *TEXT);
                resp.on_hover_text(format!("{} {}", if *dir { "Folder" } else { "File" }, p.display()));
                let c = egui::pos2(rect.right() - 14.0, rect.center().y);
                let xr = ui.interact(egui::Rect::from_center_size(c, Vec2::splat(20.0)), egui::Id::unique(("att_px", key, i)), Sense::click());
                ui.painter().circle_filled(c, 8.0, if xr.hovered() { BAD } else { Color32::from_black_alpha(200) });
                let d = 3.0;
                ui.painter().line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], Stroke::new(1.5, Color32::WHITE));
                ui.painter().line_segment([c + Vec2::new(d, -d), c + Vec2::new(-d, d)], Stroke::new(1.5, Color32::WHITE));
                if xr.on_hover_text("Remove").clicked() { remove_path = Some(i); }
            }
            if loading { ui.label(RichText::new("Loading image…").size(11.5).color(DIM)); }
            if hovering { ui.label(RichText::new("Drop files or folders to attach them").size(12.0).color(TEXT)); }
        });
        ui.add_space(6.0);
        if let Some(uid) = remove {
            if let Some(a) = self.attach.get_mut(key) { a.retain(|i| i.uid != uid); }
            self.thumbs.remove(&uid);
        }
        if let Some(i) = remove_path { if let Some(a) = self.att_paths.get_mut(key) { if i < a.len() { a.remove(i); } } }
    }

    /// The "Push to branch…" popup for a chat on branch `cur`: the message to send Claude once its button is clicked.
    pub(super) fn push_branch_body(&mut self, ui: &mut egui::Ui, id: &str, cur: &str) -> Option<String> {
        let mut send = None;
        ui.set_min_width(280.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(RichText::new(format!("Working on branch: {cur}")).font(semibold(12.5)).color(TEXT));
        ui.label(RichText::new("Push to branch:").size(12.0).color(DIM));
        let name = self.push_branch.entry(id.to_string()).or_insert_with(|| if cur.starts_with("detached") { String::new() } else { cur.to_string() });
        let te = ui.add(egui::TextEdit::singleline(name).hint_text("branch name").desired_width(260.0));
        let target = name.trim().to_string();
        let ok = !target.is_empty() && !target.chars().any(|c| c.is_whitespace() || "~^:?*[\\`'\"".contains(c));
        let go = ui.add_enabled(ok, egui::Button::new(format!("Tell Claude to push to {}", if target.is_empty() { "…" } else { &target }))).clicked()
            || (ok && te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        if go {
            send = Some(format!("Push our work to the git branch `{target}`. Commit any uncommitted changes from this session first (one-line conventional commit message). If `{target}` doesn't exist yet, create it from where we are now (currently on `{cur}`). You have my go-ahead to push to `{target}`. Don't merge into the repo's default branch (the one `origin/HEAD` points to), don't touch other branches, and never force-push. No Co-Authored-By trailer and no AI attribution in commit messages. When done, tell me the branch and the commit you pushed."));
            ui.close();
        }
        send
    }

    /// "Push to branch…" and "Push & merge to main": each sends Claude a message asking it to do that git work.
    pub(super) fn git_buttons(&mut self, ui: &mut egui::Ui, id: &str, cwd: &str, cur: &str) {
        let r = button(ui, "⬆ Push to branch…", Btn::Normal, false).on_hover_text(format!("Tell Claude to commit and push this chat's work to a branch (now on {cur})"));
        let mut send = egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.push_branch_body(ui, id, cur)).and_then(|p| p.inner);
        let on_main = on_main(cur);
        // Not inside add_enabled_ui: a scope breaks the wrapped toolbar row and the button runs off the edge.
        if on_main {
            button(ui, "⇪ Push & merge to main", Btn::Ghost, false)
                .on_hover_text(if cur.starts_with("detached") { "No branch is checked out (detached HEAD)".to_string() } else { format!("Already on {cur}. Use Push to branch… to push it.") });
        }
        let r = if on_main { None } else { Some(button(ui, "⇪ Push & merge to main", Btn::Normal, false).on_hover_text(format!("Tell Claude to push {cur} and merge it into main"))) };
        if let Some(r) = r { send = egui::Popup::menu(&r).show(|ui| push_merge_body(ui, cur)).and_then(|p| p.inner).or(send); }
        if let Some(text) = send { self.send_push(id, cwd, &text); }
    }

    /// The one "Push…" popup of a "files changed" line: push to a branch and, on a branch other than main, push and merge.
    pub(super) fn push_body(&mut self, ui: &mut egui::Ui, id: &str, cur: &str) -> Option<String> {
        let send = self.push_branch_body(ui, id, cur);
        if on_main(cur) { return send; }
        ui.separator();
        push_merge_body(ui, cur).or(send)
    }

    /// Send Claude the message of a push popup.
    pub(super) fn send_push(&mut self, id: &str, cwd: &str, text: &str) { self.b.chat_send(Some(id), text, vec![], Some(cwd), None, None, vec![], id); }
}

/// Nothing to merge into main from here: `cur` is main itself, or no branch is checked out.
fn on_main(cur: &str) -> bool { cur == "main" || cur == "master" || cur.starts_with("detached") }

/// The "Push & merge to main" popup for a chat on branch `cur`: the message to send Claude once "Yes" is clicked.
pub(super) fn push_merge_body(ui: &mut egui::Ui, cur: &str) -> Option<String> {
    let mut send = None;
    ui.set_min_width(260.0);
    ui.label(RichText::new(format!("Push {cur} and merge it into main?")).font(semibold(12.5)).color(TEXT));
    ui.label(RichText::new("Claude will commit, push the branch, merge into main and push main. It stops on conflicts.").size(12.0).color(DIM));
    if ui.button("Yes, push and merge").clicked() {
        send = Some(format!("Push the branch `{cur}` and merge it into the repo's default branch (find it with `git symbolic-ref refs/remotes/origin/HEAD`; don't assume `main`): commit any uncommitted changes from this session first (one-line conventional commit message, no Co-Authored-By trailer and no AI attribution), push `{cur}`, then merge `{cur}` into the default branch and push it. You have my go-ahead for these pushes and the merge. If there's a merge conflict, failing check, or the default branch is protected, stop and tell me instead of forcing anything. Never force-push. When done, tell me the merge commit and that the default branch is pushed."));
        ui.close();
    }
    send
}

/// Add = open the folder dialog; Set(main, extras) = the new checked set.
pub(super) enum DirAct { None, Add, Set(String, Vec<String>) }

/// The 📁 folder dropdown: a checkbox per project (plus any other checked folder). `main` is the folder
/// the chat runs in; the other checked ones go to --add-dir. `main_movable` (new chat only): unchecking
/// main hands it to the next checked folder; in a running chat main is fixed.
pub(super) fn folders_combo(ui: &mut egui::Ui, salt: &str, main: &mut String, extras: &[String], projects: &[Project], main_movable: bool) -> DirAct {
    let mut act = DirAct::None;
    let name_of = |p: &str| projects.iter().find(|x| same_dir(&x.path, p)).map(|x| x.name.clone()).unwrap_or_else(|| basename(p));
    let mut text = if main.is_empty() { "📁 Pick a project".to_string() } else { format!("📁 {}", name_of(main)) };
    if !extras.is_empty() { text.push_str(&format!("  +{}", extras.len())); }
    // Rows: every project, then checked folders that aren't projects.
    let mut rows: Vec<(String, String)> = projects.iter().map(|p| (p.path.clone(), p.name.clone())).collect();
    for d in std::iter::once(&*main).chain(extras) { if !d.is_empty() && !rows.iter().any(|r| same_dir(&r.0, d)) { rows.push((d.clone(), basename(d))); } }
    let r = egui::ComboBox::from_id_salt(salt).selected_text(text).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        ui.set_min_width(280.0);
        ui.label(RichText::new("Check every folder Claude should work in").size(11.5).color(DIM));
        for (path, name) in &rows {
            let is_main = !main.is_empty() && same_dir(path, main);
            let mut on = is_main || extras.iter().any(|d| same_dir(d, path));
            // The whole row is the hit target (not just the checkbox and its text); the row is registered first so the checkbox keeps its own click.
            let enabled = !is_main || main_movable;
            let (rect, row) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
            if enabled && row.hovered() { ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill); }
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(4.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
            {
                let ui = &mut child;
                let r = ui.add_enabled(enabled, egui::Checkbox::new(&mut on, RichText::new(name).color(TEXT)));
                if is_main { ui.label(RichText::new("main").size(10.5).color(DIM)); }
                let mut changed = r.on_hover_text(path).changed();
                if row.on_hover_text(path).clicked() { on = !on; changed = true; }
                if changed {
                    let mut list: Vec<String> = extras.to_vec();
                    let mut m = main.clone();
                    if on {
                        if m.is_empty() { m = path.clone(); } else { list.push(path.clone()); }
                    } else if is_main {
                        if list.is_empty() { continue; } // keep at least one folder
                        m = list.remove(0);
                    } else {
                        list.retain(|d| !same_dir(d, path));
                    }
                    *main = m.clone();
                    act = DirAct::Set(m, list);
                }
            }
        }
        ui.separator();
        if ui.add(egui::Button::new("Other folder…").min_size(Vec2::new(ui.available_width(), 30.0))).clicked() { act = DirAct::Add; ui.close(); }
    });
    r.response.on_hover_text("Folders Claude works in. The main one is where the chat runs; the others are added with --add-dir. Changing them restarts an idle chat; the conversation carries on.");
    act
}
