// Message box, attachments, the chat's pickers (mode, model, effort, billing, folders) and its push menus.
use super::*;

impl Ui {
    /// Message box. `extra` draws into the bottom row (pickers on the new-chat screen).
    /// Returns true when the user pressed Send / Enter with text.
    pub(super) fn composer(&mut self, ui: &mut egui::Ui, key: &str, busy: bool, show_stop: bool, extra: impl FnOnce(&mut egui::Ui)) -> bool {
        let mut send = false;
        let mut stop = false;
        let te_id = box_id(key);
        // The chat got a new id: the cursor, the undo steps and the keyboard come along from the box it had. An old chat opened again keeps its own.
        for l in self.box_from.values_mut() { l.retain(|old| old != key); }
        if let Some(old) = self.box_from.remove(key) {
            use egui::text_edit::TextEditState;
            let old: Vec<egui::Id> = old.iter().map(|k| box_id(k)).collect();
            let typing = old.iter().copied().find(|o| ui.memory(|m| m.has_focus(*o)));
            let had = typing.is_some();
            let st = typing.into_iter().chain(old.iter().copied()).find_map(|o| TextEditState::load(ui.ctx(), o));
            if let Some(st) = st.filter(|_| had || TextEditState::load(ui.ctx(), te_id).is_none()) { st.store(ui.ctx(), te_id); }
            ui.data_mut(|d| for o in old { d.remove::<TextEditState>(o); });
            if had { ui.memory_mut(|m| m.request_focus(te_id)); }
        }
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
            let (tx, k, busy) = (self.att_tx.clone(), self.box_key(key), self.att_busy.clone());
            busy.fetch_add(1, SeqCst);
            std::thread::spawn(move || { let _ = tx.send((k, crate::attach::from_color_image(&img, "Pasted image"))); busy.fetch_sub(1, SeqCst); });
        }
        if !dropped.is_empty() { self.load_files(key, dropped); }
        while let Ok((k, files)) = self.pick_rx.try_recv() { let k = self.box_now(k); self.load_files(&k, files); }
        while let Ok((k, r)) = self.att_rx.try_recv() {
            match r { Ok(img) => { let k = self.box_now(k); self.attach.entry(k).or_default().push(img); } Err(e) => self.b.toast(e, true) }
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
                    if ui.add(egui::Button::new("Files…").min_size(Vec2::new(0.0, 30.0))).clicked() { pick = Some(false); ui.close(); }
                    if ui.add(egui::Button::new("Folder…").min_size(Vec2::new(0.0, 30.0))).clicked() { pick = Some(true); ui.close(); }
                });
                extra(ui);
                // (a wrapping row reports the whole row as available: measure what is left of this line)
                let mut rem = ui.max_rect().right() - ui.cursor().left();
                if rem < send_room(ui, show_stop) { ui.end_row(); rem = ui.max_rect().width(); }
                ui.allocate_ui_with_layout(Vec2::new(rem, 30.0), Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Send ➤", Btn::Primary, false).clicked() { send = true; }
                    if show_stop && button(ui, "■ Stop", Btn::Normal, false).clicked() { stop = true; }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        // Busy: Enter sends into the running turn (quick side reply), Ctrl+Enter queues it (the chat view picks the path).
                        let hint = if busy { "Enter to send now · Ctrl+Enter to queue · Shift+Enter for a new line" } else { "Enter to send · Shift+Enter for a new line" };
                        // No room: left out instead of "Enter to s…"; the busy one stays, its hover explains the keys.
                        let fits = ui.painter().layout_no_wrap(hint.into(), egui::FontId::proportional(11.5), *DIM2).size().x <= ui.available_width();
                        if !busy && !fits { return; }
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
            let (tx, k, ctx) = (self.pick_tx.clone(), self.box_key(key), ui.ctx().clone());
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
        let (tx, ctx, target) = (self.dir_tx.clone(), ctx.clone(), target.map(|t| self.box_key(&t)));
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
            let (tx, k, busy) = (self.att_tx.clone(), self.box_key(key), self.att_busy.clone());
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

    /// The chat's ⋯ menu rows "Push to branch" and "Push & merge to main": each sends Claude a message asking it to do that git work.
    pub(super) fn git_rows(&mut self, ui: &mut egui::Ui, id: &str, cwd: &str, cur: &str) {
        let mut send = sub_menu(ui, "Push to branch", None, true, |ui| self.push_branch_body(ui, id, cur)).flatten();
        if on_main(cur) {
            ui.add_enabled(false, egui::Button::new("Push & merge to main").min_size(Vec2::new(0.0, 30.0)))
                .on_disabled_hover_text(if cur.starts_with("detached") { "No branch is checked out (detached HEAD)".to_string() } else { format!("Already on {cur}. Use Push to branch to push it.") });
        } else { send = sub_menu(ui, "Push & merge to main", None, true, |ui| push_merge_body(ui, cur)).flatten().or(send); }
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

/// The message box's widget. Stable: focus survives cards appearing above; undo stays per session.
fn box_id(key: &str) -> egui::Id { egui::Id::unique(("composer", key)) }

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

const FOLDERS_HINT: &str = "Folders Claude works in. The main one is where the chat runs; the others are added with --add-dir. Changing them restarts an idle chat; the conversation carries on.";

fn folder_name(projects: &[Project], p: &str) -> String { projects.iter().find(|x| same_dir(&x.path, p)).map(|x| x.name.clone()).unwrap_or_else(|| basename(p)) }

/// The 📁 folder dropdown (`folders_list`).
pub(super) fn folders_combo(ui: &mut egui::Ui, salt: &str, main: &mut String, extras: &[String], projects: &[Project], main_movable: bool) -> DirAct {
    let mut text = if main.is_empty() { "📁 Pick a project".to_string() } else { format!("📁 {}", folder_name(projects, main)) };
    if !extras.is_empty() { text.push_str(&format!("  +{}", extras.len())); }
    let r = egui::ComboBox::from_id_salt(salt).selected_text(text).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| folders_list(ui, main, extras, projects, main_movable));
    r.response.on_hover_text(FOLDERS_HINT);
    r.inner.unwrap_or(DirAct::None)
}

/// The list in a folder picker: a checkbox per project (plus any other checked folder). `main` is the folder
/// the chat runs in; the other checked ones go to --add-dir. `main_movable` (new chat only): unchecking
/// main hands it to the next checked folder; in a running chat main is fixed.
fn folders_list(ui: &mut egui::Ui, main: &mut String, extras: &[String], projects: &[Project], main_movable: bool) -> DirAct {
    let mut act = DirAct::None;
    // Rows: every project, then checked folders that aren't projects.
    let mut rows: Vec<(String, String)> = projects.iter().map(|p| (p.path.clone(), p.name.clone())).collect();
    for d in std::iter::once(&*main).chain(extras) { if !d.is_empty() && !rows.iter().any(|r| same_dir(&r.0, d)) { rows.push((d.clone(), basename(d))); } }
    ui.set_min_width(280.0);
    // While the popup measures itself, "available" is egui's 600 px default: ask only for what the longest name needs.
    let row_w = if ui.is_sizing_pass() { rows.iter().map(|r| ui.painter().layout_no_wrap(r.1.clone(), egui::TextStyle::Button.resolve(ui.style()), *TEXT).size().x + 80.0).fold(280.0, f32::max).min(560.0) } else { ui.available_width() };
    ui.label(RichText::new("Check every folder Claude should work in").size(11.5).color(DIM));
    for (path, name) in &rows {
        let is_main = !main.is_empty() && same_dir(path, main);
        let mut on = is_main || extras.iter().any(|d| same_dir(d, path));
        // The whole row is the hit target (not just the checkbox and its text); the row is registered first so the checkbox keeps its own click.
        let enabled = !is_main || main_movable;
        let (rect, row) = ui.allocate_exact_size(Vec2::new(row_w, 30.0), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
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
    if ui.add(egui::Button::new("Other folder…").min_size(Vec2::new(0.0, 30.0))).clicked() { act = DirAct::Add; ui.close(); }
    act
}

// ---------- the pickers in an open chat's message box
/// What was picked there this frame; `detail` applies it once the composer is drawn.
pub(super) enum ChatPick { Mode(&'static str), Model(String), Effort(&'static str), Billing(&'static str), Dirs(DirAct) }

#[derive(Clone, Copy, Debug, Hash, PartialEq)]
enum Picker { Mode, Model, Effort, Billing, Folders }

/// The chat's own settings as quiet pickers: permission mode, model, effort, plan or API credit, folders.
pub(super) struct ChatPickers<'a> {
    pub id: &'a str,
    /// None = the chat has no process or saved state yet: no mode picker.
    pub mode: Option<String>,
    /// None = the chat isn't in the snapshot yet: only the mode picker.
    pub s: Option<&'a SessionView>,
    /// The model it runs on now, when a process says so.
    pub running_model: Option<String>,
    /// "New chats run on" is API credit.
    pub default_credit: bool,
    pub projects: &'a [Project],
}

const BILLING: [(&str, &str); 3] = [("", "Default (the API key menu's \"New chats run on\")"), ("plan", "Plan"), ("credit", "API credit")];

impl ChatPickers<'_> {
    /// Draws the pickers in the box's bottom row; one menu with a submenu per picker when `narrow`, or when they and Send (+ Stop when
    /// `stop`) don't fit in what is left of the row.
    pub fn show(&self, ui: &mut egui::Ui, narrow: bool, stop: bool) -> Option<ChatPick> {
        let all = [Picker::Mode, Picker::Model, Picker::Effort, Picker::Billing, Picker::Folders];
        let shown: Vec<Picker> = all.into_iter().filter(|p| if *p == Picker::Mode { self.mode.is_some() } else { self.s.is_some() }).collect();
        let mut pick = None;
        // An open list stays: ticking a folder can make the row too long, and folding would close the list under the pointer.
        let fold_id = egui::Id::unique(("chat_pick_fold", self.id));
        let was = ui.data(|d| d.get_temp::<bool>(fold_id)).filter(|_| egui::Popup::is_any_open(ui.ctx()));
        let narrow = narrow || was.unwrap_or_else(|| {
            let gap = ui.spacing().item_spacing.x;
            let need: f32 = shown.iter().map(|p| quiet_picker_w(ui, &self.text(*p)) + gap).sum::<f32>() + if self.credit_mark(false) { text_w(ui, CREDIT, 12.0) + gap } else { 0.0 };
            need + send_room(ui, stop) > ui.max_rect().right() - ui.cursor().left()
        });
        ui.data_mut(|d| d.insert_temp(fold_id, narrow));
        if narrow && self.s.is_some() {
            let mut text = self.text(Picker::Model);
            if self.mode.is_some() { text = format!("{text}, {}", self.text(Picker::Mode).to_lowercase()); }
            let r = quiet_picker(ui, egui::Id::unique(("chat_pick", self.id, "all")), &text, *DIM);
            egui::Popup::menu(&r).show(|ui| {
                ui.set_min_width(230.0);
                for p in shown {
                    let value = RichText::new(self.text(p)).color(*DIM);
                    if let Some(x) = sub_menu(ui, p.name(), Some(value), p.stays_open(), |ui| self.list(ui, p)).flatten() { pick = Some(x); }
                }
            });
            r.on_hover_text("This chat's permissions, model, effort, plan or API credit, and folders");
        } else {
            for p in shown {
                let col = if p == Picker::Billing && self.on_credit() { crate::home_inspector::GOLD } else { *DIM };
                let r = quiet_picker(ui, egui::Id::unique(("chat_pick", self.id, p)), &self.text(p), col);
                let close = if p.stays_open() { egui::PopupCloseBehavior::CloseOnClickOutside } else { egui::PopupCloseBehavior::CloseOnClick };
                if let Some(x) = egui::Popup::menu(&r).close_behavior(close).show(|ui| self.list(ui, p)).and_then(|o| o.inner) { pick = Some(x); }
                r.on_hover_text(p.hint());
            }
        }
        if self.credit_mark(narrow) {
            ui.label(RichText::new(CREDIT).size(12.0).color(crate::home_inspector::GOLD)).on_hover_text("This chat runs on your API key and bills API credit, not your plan");
        }
        pick
    }

    fn on_credit(&self) -> bool { self.s.is_some_and(|s| s.credit) }
    /// The mark that this chat costs real money; a wide row's picker already says it (in gold) unless another choice was just made.
    fn credit_mark(&self, narrow: bool) -> bool { self.on_credit() && (narrow || self.text(Picker::Billing) != CREDIT) }

    /// The model list's picked entry: a saved choice that's in the list as typed (custom names, opusplan), else the alias of the running model.
    fn model(&self) -> (String, String) {
        let saved = self.s.and_then(|s| s.saved_model.clone());
        let cur = self.running_model.clone().or(saved.clone()).unwrap_or_default();
        (saved.filter(|m| !m.is_empty() && crate::models::known(m)).unwrap_or_else(|| crate::models::entry_for(&cur)), cur)
    }

    /// The short words on the picker itself.
    fn text(&self, p: Picker) -> String {
        let Some(s) = self.s.filter(|_| p != Picker::Mode) else {
            return match self.mode.as_deref().unwrap_or_default() { "auto" => "Auto", "manual" => "Ask first", "acceptEdits" => "Edits ok", "plan" => "Plan only", m => m }.to_string();
        };
        match p {
            Picker::Model => {
                let (alias, cur) = self.model();
                let label = if !alias.is_empty() { crate::models::label(&alias) } else if !cur.is_empty() { pretty_model(&cur) } else { default_model_label(&s.cwd) };
                clip(if alias.chars().any(|c| c.is_ascii_digit()) { &label } else { short_model(&label) }, 24)
            }
            Picker::Effort => { let e = s.saved_effort.as_deref().unwrap_or_default(); EFFORTS.iter().find(|x| x.0 == e).map_or("Default effort", |x| x.1).to_string() }
            Picker::Billing => match s.saved_billing.as_deref() { Some("credit") => CREDIT, Some("plan") => "Plan", _ => if self.default_credit { CREDIT } else { "Plan" } }.to_string(),
            _ => { let n = clip(&folder_name(self.projects, &s.cwd), 24); if s.add_dirs.is_empty() { n } else { format!("{n} +{}", s.add_dirs.len()) } }
        }
    }

    /// The choices of one picker; what was clicked, if it changes anything.
    fn list(&self, ui: &mut egui::Ui, p: Picker) -> Option<ChatPick> {
        ui.set_min_width(200.0);
        let choose = |ui: &mut egui::Ui, l: &[(&'static str, &'static str)], cur: &str| { let mut v = None; for (k, t) in l { if pick_row(ui, *k == cur, t) && *k != cur { v = Some(*k); } } v };
        if p == Picker::Mode { return choose(ui, &MODES, self.mode.as_deref()?).map(ChatPick::Mode); }
        let s = self.s?;
        match p {
            Picker::Effort => choose(ui, &EFFORTS, s.saved_effort.as_deref().unwrap_or_default()).map(ChatPick::Effort),
            Picker::Billing => choose(ui, &BILLING, s.saved_billing.as_deref().unwrap_or_default()).map(ChatPick::Billing),
            // These two can be long.
            Picker::Model => egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                let (alias, _) = self.model();
                model_list(ui, &alias, &default_model_label(&s.cwd)).filter(|v| *v != alias).map(ChatPick::Model)
            }).inner,
            _ => egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| match folders_list(ui, &mut s.cwd.clone(), &s.add_dirs, self.projects, false) { DirAct::None => None, a => Some(ChatPick::Dirs(a)) }).inner,
        }
    }
}

impl Picker {
    fn name(self) -> &'static str { match self { Picker::Mode => "Permissions", Picker::Model => "Model", Picker::Effort => "Effort", Picker::Billing => "Run on", Picker::Folders => "Folders" } }
    /// A list with a text field or checkboxes: a click inside doesn't close it.
    fn stays_open(self) -> bool { matches!(self, Picker::Model | Picker::Folders) }
    fn hint(self) -> &'static str {
        match self {
            Picker::Mode => "Permissions for this chat",
            Picker::Model => "Switch this chat's model. A running chat keeps its conversation and uses the new model from your next message.",
            Picker::Effort => "How hard Claude thinks. An idle chat restarts to apply it (the conversation carries on); a busy one uses it from its next start.",
            Picker::Billing => "Plan: your subscription. API credit: this chat uses the saved API key and bills your API credit, until the monthly cap. An idle chat restarts to apply it (the conversation carries on).",
            Picker::Folders => FOLDERS_HINT,
        }
    }
}

/// "Opus 5.6" -> "Opus": the header already names the version. Anything that isn't a name and a version stays as it is.
fn short_model(label: &str) -> &str {
    match label.split_once(' ') { Some((n, v)) if !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.') => n, _ => label }
}

const CREDIT: &str = "API credit";
fn text_w(ui: &egui::Ui, t: &str, size: f32) -> f32 { ui.painter().layout_no_wrap(t.to_string(), egui::FontId::proportional(size), *DIM).size().x }
fn quiet_picker_w(ui: &egui::Ui, text: &str) -> f32 { text_w(ui, text, 13.5) + 32.0 }
/// What the end of the box's bottom row needs: Send, and Stop beside it while Claude works (`look::button`'s fonts and padding).
fn send_room(ui: &egui::Ui, stop: bool) -> f32 {
    let send = ui.painter().layout_no_wrap("Send ➤".into(), semibold(14.0), *DIM).size().x + 28.0;
    (send + if stop { text_w(ui, "■ Stop", 14.0) + 28.0 + ui.spacing().item_spacing.x } else { 0.0 }).max(110.0)
}

/// A picker without fill or border, 30 px high: dim words and a small triangle, lit under the pointer. `id`: stable, so its open list survives rows coming and going around it.
fn quiet_picker(ui: &mut egui::Ui, id: egui::Id, text: &str, color: Color32) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.5), color);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(galley.size().x + 32.0, 30.0), Sense::hover());
    let r = ui.interact(rect, id, Sense::click());
    let lit = r.hovered() || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&r));
    if lit { ui.painter().rect_filled(rect, 7.0, white(0.07)); }
    if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let col = if lit && color == *DIM { *TEXT } else { color };
    ui.painter().galley_with_override_text_color(egui::pos2(rect.left() + 9.0, rect.center().y - galley.size().y / 2.0), galley, col);
    let c = egui::pos2(rect.right() - 12.0, rect.center().y + 1.0);
    ui.painter().add(egui::Shape::convex_polygon(vec![c + Vec2::new(-4.0, -2.0), c + Vec2::new(4.0, -2.0), c + Vec2::new(0.0, 2.5)], alpha(col, 0.7), Stroke::NONE));
    r
}

/// One 30 px entry of a picker's list. (Menus are justified: a row fills the width by itself; asking for the available width would make every menu 600 px wide.)
fn pick_row(ui: &mut egui::Ui, on: bool, text: &str) -> bool { ui.add(egui::Button::selectable(on, text).min_size(Vec2::new(0.0, 30.0))).clicked() }

/// A 30 px menu row that opens a submenu; `value` = the current choice, dim at its right end. `stay`: only a click outside closes it (it holds a text field or checkboxes).
fn sub_menu<R>(ui: &mut egui::Ui, text: &str, value: Option<RichText>, stay: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
    use egui::containers::menu::{MenuConfig, SubMenuButton};
    let close = if stay { egui::PopupCloseBehavior::CloseOnClickOutside } else { egui::PopupCloseBehavior::CloseOnClick };
    ui.push_id(text, |ui| {
        let b = egui::Button::new(text).min_size(Vec2::new(0.0, 30.0));
        let b = match value { Some(v) => b.right_text((v, SubMenuButton::arrow_atom(None))), None => b.right_text(SubMenuButton::arrow_atom(None)) };
        SubMenuButton::from_button(b).config(MenuConfig::new().close_behavior(close)).ui(ui, add).1.map(|p| p.inner)
    }).inner
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_model_drops_only_a_version() {
        for (l, want) in [("Opus 5.6", "Opus"), ("Opus", "Opus"), ("Opus plan, Sonnet build", "Opus plan, Sonnet build"), ("Default model", "Default model"), ("my-proxy 4x", "my-proxy 4x")] { assert_eq!(super::short_model(l), want); }
    }
}
