// Toasts and the add-project / rename-project / settings / logs windows.
use super::*;

/// How far the toasts' stack sits above the window's bottom edge: clear of a chat pane's reply box and its Send bar.
const TOAST_BOTTOM: f32 = 140.0;

/// The Settings window's content: four theme swatches wide, and tall enough for the whole General tab.
const SET_W: f32 = 568.0;
const SET_H: f32 = 640.0;
/// A Settings row's height (its controls are 28-34 px high).
const SET_ROW: f32 = 36.0;

/// A Settings group: a line across, then its title.
fn set_section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, LINE));
    ui.add_space(10.0);
    ui.label(RichText::new(title).font(semibold(14.0)).color(TEXT));
    ui.add_space(2.0);
}

/// A Settings row: label left, control(s) right; `tip` shows when you point at the label. `add` runs right to left: the rightmost control first.
fn set_row<R>(ui: &mut egui::Ui, label: impl Into<RichText>, tip: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    row(ui, SET_ROW, |ui| ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let out = add(ui);
        // The label takes the room that is left, so a long one is cut instead of running under the control.
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let r = ui.add(egui::Label::new(label.into().size(13.5)).truncate().selectable(false).sense(Sense::hover()));
            if !tip.is_empty() { r.on_hover_text(tip); }
        });
        out
    }).inner)
}

/// A Settings row with an on/off switch at its right end; the whole row is the click target. True when clicked.
fn set_switch(ui: &mut egui::Ui, on: bool, label: &str, tip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), SET_ROW), Sense::click());
    if ui.is_rect_visible(rect) {
        let (hot, mid, p) = (resp.hovered(), rect.center().y, ui.painter());
        if hot { p.rect_filled(rect.expand2(Vec2::new(8.0, 0.0)), 8.0, white(0.04)); ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
        let track = egui::Rect::from_min_max(egui::pos2(rect.right() - 32.0, mid - 9.0), egui::pos2(rect.right(), mid + 9.0));
        p.with_clip_rect(p.clip_rect().intersect(egui::Rect::from_min_max(rect.min, egui::pos2(track.left() - 8.0, rect.bottom())))).text(egui::pos2(rect.left(), mid), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.5), *TEXT);
        p.rect_filled(track, 9.0, if on { *ACCENT } else { *PANEL3 });
        p.circle_filled(egui::pos2(if on { track.right() - 9.0 } else { track.left() + 9.0 }, mid), 6.5, if on { Color32::WHITE } else { *DIM });
    }
    let clicked = resp.clicked();
    if !tip.is_empty() { resp.on_hover_text(tip); }
    clicked
}

/// Two choices in one box (inside a `set_row`), choice `on` lit. The choice newly clicked; `second_ok` false greys the second one out.
fn set_seg(ui: &mut egui::Ui, names: [&str; 2], tips: [&str; 2], on: usize, second_ok: bool) -> Option<usize> {
    let mut out = None;
    egui::Frame::new().fill(WELL_FILL).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(2)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for i in [1, 0] {
            let r = ui.add_enabled_ui(i == 0 || second_ok, |ui| seg_item(ui, names[i], on == i, None)).inner.on_hover_text(tips[i]);
            if r.clicked() && on != i { out = Some(i); }
        }
    });
    out
}

impl Ui {
    // ---------- toasts & modals ----------
    pub(super) fn toasts(&mut self, ui: &mut egui::Ui) {
        self.shown_toasts.extend(self.b.toasts.lock().unwrap().drain(..));
        self.shown_toasts.retain(|t| t.at.elapsed() < Duration::from_secs(if t.error { 7 } else { 4 }));
        if self.shown_toasts.len() > 3 { let n = self.shown_toasts.len() - 3; self.shown_toasts.drain(..n); } // at most 3 at a time, newest kept
        if self.shown_toasts.is_empty() { return; }
        // Toasts don't move: the next frame they need is the one that drops the oldest.
        let left = self.shown_toasts.iter().map(|t| Duration::from_secs(if t.error { 7 } else { 4 }).saturating_sub(t.at.elapsed())).min().unwrap_or_default();
        ui.ctx().request_repaint_after(left + Duration::from_millis(20));
        // Bottom-right corner, above where a chat's reply box sits (mockups/home-tidy.html), stacked: oldest on top, newest nearest the corner.
        egui::Area::new(egui::Id::unique("toasts")).anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -TOAST_BOTTOM)).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                for (i, t) in self.shown_toasts.iter().enumerate() {
                    if i > 0 { ui.add_space(8.0); }
                    egui::Frame::new().fill(Color32::from_rgba_unmultiplied(30, 34, 45, 245)).stroke(Stroke::new(1.0, if t.error { alpha(BAD, 0.5) } else { LINE2 }))
                        .corner_radius(CornerRadius::same(12)).inner_margin(Margin { left: 10, right: 15, top: 8, bottom: 8 })
                        .shadow(Shadow { offset: [0, 14], blur: 40, spread: 0, color: Color32::from_rgba_unmultiplied(0, 0, 0, 200) }).show(ui, |ui| {
                        ui.set_max_width(440.0);
                        // Not `horizontal`: under the right-aligned stack it would run right to left. Sized, so it never takes the whole height.
                        ui.allocate_ui_with_layout(Vec2::new(440.0, 20.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 9.0;
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                            let (bg, fg, ch) = if t.error { (BAD, Color32::from_rgb(0x2a, 0, 0), "!") } else { (white(0.1), *TEXT, "i") };
                            ui.painter().circle_filled(r.center(), 10.0, bg);
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, ch, bold(11.0), fg);
                            ui.add(egui::Label::new(RichText::new(&t.text).color(TEXT)).wrap()); // a long one wraps inside the 440 px toast
                        });
                    });
                }
            });
        });
    }

    pub(super) fn add_project_window(&mut self, ui: &mut egui::Ui) {
        let Some(ap) = self.add_project.as_mut() else { return };
        let mut open = true;
        let mut done = false;
        egui::Window::new(RichText::new("Add a project").font(semibold(15.0))).collapsible(false).resizable(false).open(&mut open).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
            ui.label(RichText::new("Folder path (created if it does not exist)").size(12.0).color(DIM));
            let rp = ui.add(egui::TextEdit::singleline(&mut ap.path).id_salt("ap_path").hint_text(r"D:\My Game").desired_width(400.0));
            ui.add_space(4.0);
            ui.label(RichText::new("Display name (optional)").size(12.0).color(DIM));
            let rn = ui.add(egui::TextEdit::singleline(&mut ap.name).id_salt("ap_name").desired_width(400.0));
            ui.add_space(8.0);
            ui.label(RichText::new("What is it for? (only used if you create the project files)").size(12.0).color(DIM));
            egui::ComboBox::from_id_salt("ap_kind").width(400.0).selected_text(crate::scaffold::KINDS[ap.kind].0).show_ui(ui, |ui| {
                for (i, k) in crate::scaffold::KINDS.iter().enumerate() { if ui.selectable_label(ap.kind == i, k.0).clicked() { ap.kind = i; ap.model = None; } }
            });
            ui.add_space(4.0);
            ui.label(RichText::new("One line about it (optional)").size(12.0).color(DIM));
            let rd = ui.add(egui::TextEdit::singleline(&mut ap.desc).id_salt("ap_desc").desired_width(400.0));
            ui.add_space(4.0);
            ui.label(RichText::new("Default model").size(12.0).color(DIM));
            let rec = crate::scaffold::KINDS[ap.kind].1;
            let cur = ap.model.clone().unwrap_or_else(|| rec.to_string());
            let cl = crate::models::label(&cur);
            if let (_, Some(v)) = super::model_combo(ui, "ap_model", format!("{cl}{}", if cur == rec { " (suggested)" } else { "" }), &cur, "Default model", Some(400.0)) { ap.model = Some(v); }
            ui.add_space(8.0);
            // Enter only counts from this window's fields (a single-line field drops focus on Enter), not from the composer.
            let ours = [&rp, &rn, &rd].iter().any(|r| r.has_focus() || r.lost_focus());
            let enter = ours && ui.input(|i| i.key_pressed(Key::Enter));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Create project files", Btn::Primary, false).on_hover_text("CLAUDE.md, BOARD.md, rules, codebase-map skill and the default model. Existing files are kept.").clicked() || enter {
                    let model = ap.model.clone().unwrap_or_else(|| rec.to_string());
                    done = self.b.add_project(&ap.path, &ap.name, Some((ap.kind, ap.desc.clone(), model)));
                }
                if button(ui, "Add without files", Btn::Normal, false).on_hover_text("Only add the folder to the dashboard").clicked() {
                    done = self.b.add_project(&ap.path, &ap.name, None);
                }
            });
        });
        if !open || done { self.add_project = None; }
    }

    pub(super) fn rename_project_window(&mut self, ui: &mut egui::Ui) {
        let Some((path, name)) = self.rename_project.as_mut() else { return };
        let mut open = true;
        let mut done = false;
        egui::Window::new(RichText::new("Rename project").font(semibold(15.0))).collapsible(false).resizable(false).open(&mut open).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
            ui.label(RichText::new(path.as_str()).size(12.0).color(DIM));
            ui.add_space(4.0);
            let rn = ui.add(egui::TextEdit::singleline(name).id_salt("rp_name").hint_text(basename(path)).desired_width(400.0));
            ui.label(RichText::new("Leave empty to use the folder name.").size(11.5).color(DIM));
            ui.add_space(8.0);
            let ours = rn.has_focus() || rn.lost_focus();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Save", Btn::Primary, false).clicked() || (ours && ui.input(|i| i.key_pressed(Key::Enter))) {
                    self.b.rename_project(path, name);
                    done = true;
                }
            });
        });
        if !open || done { self.rename_project = None; }
    }

    /// Each of the user's own MCP servers is Auto / On / Off for this project's chats (`mcp.rs`). Auto = on when the project used it lately.
    pub(super) fn project_mcp_window(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let Some((path, edit)) = self.project_mcp.as_mut() else { return };
        let set = edit.get_or_insert_with(|| crate::mcp::set_for(&snap.mcp_set, path));
        let calls = crate::mcp::calls_for(snap.mcp_used.as_deref(), path, &snap.projects.iter().map(|p| p.path.as_str()).collect::<Vec<_>>());
        let mut open = true;
        let mut done = false;
        let name = snap.projects.iter().find(|p| crate::util::norm_path(&p.path) == crate::util::norm_path(path)).map(|p| p.name.clone()).unwrap_or_else(|| basename(path));
        egui::Window::new(RichText::new(format!("MCP servers · {name}")).font(semibold(15.0))).collapsible(false).resizable(false).open(&mut open).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
            ui.label(RichText::new(format!("Your own servers (user config) that chats in this project start. Each runs as its own process in every chat. Auto starts a server when this project's chats used it {} times or more in the last {} days.", crate::mcp::AUTO_MIN_CALLS, crate::mcp::AUTO_DAYS as u32)).size(12.0).color(DIM));
            ui.add_space(6.0);
            if snap.mcp_servers.is_empty() { ui.label(RichText::new("No user MCP servers found in ~/.claude.json.").size(12.5)); }
            egui::Grid::new("mcp_grid").num_columns(3).spacing(Vec2::new(14.0, 8.0)).show(ui, |ui| {
                for s in &snap.mcp_servers {
                    ui.label(RichText::new(s.as_str()).font(semibold(13.0)));
                    ui.horizontal(|ui| {
                        let cur = set.get(s).copied();
                        for (label, v) in [("Auto", None), ("On", Some(true)), ("Off", Some(false))] {
                            if crate::look::seg_item(ui, label, cur == v, None).clicked() { match v { Some(b) => { set.insert(s.clone(), b); } None => { set.remove(s); } } }
                        }
                    });
                    let auto = crate::mcp::auto_on(s, calls.as_ref());
                    let n = calls.as_ref().map(|c| c.get(&crate::mcp::tool_prefix(s)).copied().unwrap_or(0));
                    let why = match (set.get(s), n) {
                        (Some(true), _) => "starts".to_string(),
                        (Some(false), _) => "doesn't start".to_string(),
                        (None, None) => "starts (still counting past use)".to_string(),
                        (None, Some(n)) => format!("{} · {n} call{} in {} days", if auto { "starts" } else { "doesn't start" }, if n == 1 { "" } else { "s" }, crate::mcp::AUTO_DAYS as u32),
                    };
                    ui.label(RichText::new(why).size(11.5).color(if crate::mcp::starts(s, set, calls.as_ref()) { OK } else { *DIM }));
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            ui.label(RichText::new("Project servers (.mcp.json, project config) and claude.ai connectors always load. Open chats keep their servers until closed and started again.").size(11.5).color(DIM));
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Save", Btn::Primary, true).clicked() {
                    // keep only servers that still exist
                    let keep: HashMap<String, bool> = set.iter().filter(|(k, _)| snap.mcp_servers.contains(k)).map(|(k, v)| (k.clone(), *v)).collect();
                    self.b.set_project_mcp(path, keep);
                    done = true;
                }
            });
        });
        if !open || done { self.project_mcp = None; }
    }

    pub(super) fn confirm_pause_all_window(&mut self, ui: &mut egui::Ui) {
        if !self.confirm_pause_all { return; }
        let n = self.b.busy_chat_count();
        let mut open = true;
        let mut yes = false;
        let mut no = false;
        egui::Window::new(RichText::new("Pause all chats?").font(semibold(15.0))).collapsible(false).resizable(false).open(&mut open).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
            ui.label(format!("This stops the current turn of {n} working chat{}. Type to one to carry on.", if n == 1 { "" } else { "s" }));
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Pause all", Btn::Primary, n > 0).clicked() { yes = true; }
                if button(ui, "Cancel", Btn::Normal, true).clicked() { no = true; }
            });
        });
        if yes { self.b.chat_interrupt_all(); }
        if !open || yes || no { self.confirm_pause_all = false; }
    }

    /// The Settings window (••• menu > "Settings…"; `--demo settings|settings-phone|settings-api` draws it open on made-up values).
    pub(super) fn settings_window(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        if let Some(d) = self.demo.as_deref().filter(|d| d.starts_with("settings")) {
            self.settings = Some(match d { "settings-phone" => 1, "settings-api" => 2, _ => 0 });
            self.api_key_tail = Some("demo".into()); // never the real key tail or topic URL in a picture
            self.notify = crate::notify::Settings { enabled: true, url: "https://ntfy.sh/demo-topic".into(), show_names: false, boards: true };
        }
        let Some(mut tab) = self.settings else { return };
        let mut open = true;
        let area = ui.ctx().content_rect().size();
        // One fixed size for every tab: switching tabs never resizes or moves the window. It holds all of General; a lower app window scrolls it.
        let (w, h) = (SET_W.min(area.x - 80.0).max(240.0), SET_H.min(area.y - 130.0).max(120.0));
        let frame = egui::Frame::window(ui.style()).inner_margin(Margin { left: 24, right: 24, top: 16, bottom: 14 });
        // Own title row instead of egui's title bar: its close cross is a ~14 px target; ours is a full-size button.
        egui::Window::new("Settings").id(egui::Id::unique("settings_win")).title_bar(false).collapsible(false).resizable(false).frame(frame).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
            ui.set_width(w);
            row(ui, 34.0, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new("Settings").font(semibold(18.0)));
                ui.add_space(12.0);
                for (i, n) in ["General", "Phone", "API key"].into_iter().enumerate() { if seg_item(ui, n, tab == i, None).clicked() { tab = i; } }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| { if button(ui, "✕", Btn::Ghost, false).on_hover_text("Close").clicked() { open = false; } });
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt(("settings_scroll", tab)).auto_shrink([false, false]).max_height(h).min_scrolled_height(h).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0; // the rows bring their own height
                ui.push_id(("settings_tab", tab), |ui| match tab { 0 => self.settings_general(ui, snap), 1 => self.settings_phone(ui), _ => self.settings_api(ui) });
            });
        });
        self.settings = open.then_some(tab);
    }

    fn settings_general(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        set_section(ui, "Look");
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
            for (i, t) in crate::theme::THEMES.iter().enumerate() {
                if theme_swatch(ui, t, i == crate::theme::current()).clicked() { crate::theme::select(i); self.prefs.theme = t.key.into(); self.prefs.save(); }
            }
        });
        ui.add_space(4.0);
        set_row(ui, "Text size", "The sidebar's text and rows. Also in the ••• menu, and Ctrl + mouse wheel over the sidebar.", |ui| {
            use crate::home_layout::{Dims, SCALE_MAX, SCALE_MIN};
            let sc = self.side_scale_now;
            if ui.add_enabled_ui(sc < SCALE_MAX - 1e-3, |ui| button(ui, "+", Btn::Normal, false)).inner.on_hover_text("Bigger").clicked() { self.set_side_scale = Some(text_size_step(sc, 1)); }
            ui.label(RichText::new(format!("{}%", (Dims::clamp_scale(sc) * 100.0).round() as i32)).size(13.5));
            if ui.add_enabled_ui(sc > SCALE_MIN + 1e-3, |ui| button(ui, "−", Btn::Normal, false)).inner.on_hover_text("Smaller").clicked() { self.set_side_scale = Some(text_size_step(sc, -1)); }
        });

        set_section(ui, "Chats");
        let tips = ["What the whole chat would cost on API credit (every model, cache and advisor call at list price)", "Every token the whole chat used: input, output and cache"];
        if let Some(i) = set_row(ui, "Number beside each chat", "What the sidebar shows at the end of a chat's row", |ui| set_seg(ui, ["Cost", "Tokens"], tips, usize::from(!self.prefs.show_cost), true)) { self.prefs.show_cost = i == 0; self.prefs.save(); }
        if set_switch(ui, self.prefs.hide_done, "Hide closed chats", "Only show chats that are still open") { self.prefs.hide_done = !self.prefs.hide_done; self.prefs.save(); }
        if set_switch(ui, self.condensed, "Condense chats", "Fold every area's chats into one line") { self.set_condensed = Some(!self.condensed); }
        set_row(ui, "Show", "Which projects the sidebar lists", |ui| {
            let cur = self.prefs.project.as_ref().and_then(|p| snap.projects.iter().find(|x| &x.path == p)).map(|p| p.name.clone());
            egui::ComboBox::from_id_salt("set_project").width(180.0).selected_text(cur.unwrap_or_else(|| "All projects".into())).show_ui(ui, |ui| {
                if ui.selectable_label(self.prefs.project.is_none(), "All projects").clicked() { self.prefs.project = None; self.prefs.save(); }
                for p in &snap.projects { if ui.selectable_label(self.prefs.project.as_deref() == Some(p.path.as_str()), &p.name).clicked() { self.prefs.project = Some(p.path.clone()); self.prefs.save(); } }
            });
        });

        set_section(ui, "Water tab");
        if set_switch(ui, self.prefs.water, "Show the Water tab", "Chats get a Water tab beside Code and Console: how much water their tokens took, an estimate from public figures (the tab says how)") { self.prefs.water = !self.prefs.water; self.prefs.save(); }
        let tip = "Multiplies the estimate for fun. ×1 = the estimate.";
        set_row(ui, "Absurdity level", tip, |ui| {
            if button(ui, "Accurate", Btn::Ghost, true).on_hover_text("Back to ×1: the estimate itself").clicked() { self.prefs.water_scale = 1.0; self.prefs.save(); }
            let speed = self.prefs.water_scale * 0.01;
            let v = ui.add(egui::DragValue::new(&mut self.prefs.water_scale).range(super::water::EXAGGERATION).speed(speed).max_decimals(2).prefix("×")).on_hover_text(tip);
            ui.spacing_mut().slider_width = 150.0;
            let s = ui.add(egui::Slider::new(&mut self.prefs.water_scale, super::water::EXAGGERATION).logarithmic(true).show_value(false)).on_hover_text(tip);
            if [v, s].iter().any(|r| r.drag_stopped() || (r.changed() && !r.dragged())) { self.prefs.save(); }
        });

        set_section(ui, "App");
        if set_switch(ui, self.prefs.sound, "Chime when a chat finishes or needs you", "") { self.prefs.sound = !self.prefs.sound; self.prefs.save(); }
        let auto = crate::AUTOSTART_ON.load(std::sync::atomic::Ordering::SeqCst);
        if set_switch(ui, auto, "Start with Windows", "Catz Code starts in the tray when you sign in") &&!crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) {
            if let Err(e) = crate::autostart::set_enabled(!auto) { self.b.toast(format!("Start with Windows: {e}"), true); }
            crate::AUTOSTART_ON.store(crate::autostart::is_enabled(), std::sync::atomic::Ordering::SeqCst);
        }
        if set_switch(ui, self.prefs.public, "Public mode", "For screen sharing: shows a demo instead of your real projects and chats") { self.prefs.public = !self.prefs.public; self.prefs.save(); }
    }

    fn settings_phone(&mut self, ui: &mut egui::Ui) {
        use crate::phone;
        set_section(ui, "Phone remote");
        let passive = crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed); // a shot's copy shows made-up values: it never changes the real settings
        let on = phone::running();
        if set_switch(ui, on, "Phone server", "Lets your phone on the same Wi-Fi see and answer chats") && !passive { if let Err(e) = phone::set_enabled(&self.b, !on) { self.b.toast(e, true); } }
        if on {
            let url = phone::lan_ip().map(|ip| format!("{ip}:{}", phone::PORT)).unwrap_or_else(|| format!("port {}", phone::PORT));
            set_row(ui, RichText::new(format!("● On · {url}")).color(OK), "The address your phone opens", |ui| {
                if button(ui, "Show QR code", Btn::Normal, true).on_hover_text("Opens the pairing page in your browser").clicked() { phone::open_pair_page(phone::PORT); }
            });
        } else if let Some(e) = phone::last_error() { ui.label(RichText::new(e).size(12.5).color(BAD)); }

        set_section(ui, "Phone alerts (ntfy)");
        let before = self.notify.clone();
        if set_switch(ui, self.notify.enabled, "Send alerts to my phone", "A push when a chat needs you") { self.notify.enabled = !self.notify.enabled; }
        let tip = "Where the pushes go, e.g. https://ntfy.sh/my-secret-topic";
        set_row(ui, "ntfy topic URL", tip, |ui| ui.add(egui::TextEdit::singleline(&mut self.notify.url).id_salt("set_ntfy_url").desired_width((ui.available_width() - 140.0).clamp(80.0, 340.0)).hint_text("https://ntfy.sh/…")).on_hover_text(tip));
        if set_switch(ui, self.notify.show_names, "Show project and chat names", "Off: the push only says \"A chat needs you\". Names leave this PC when on.") { self.notify.show_names = !self.notify.show_names; }
        if set_switch(ui, self.notify.boards, "Also alert on dev board problems", "") { self.notify.boards = !self.notify.boards; }
        if self.notify != before && !passive { crate::notify::save(&self.notify); }
    }

    /// The "API key" tab: what jobs and new chats run on, the key, spend and cap. (`Ui::api_key_menu` is the older layout of the same, drawn only by `--demo apikey`.)
    fn settings_api(&mut self, ui: &mut egui::Ui) {
        let has_key = self.api_key_tail.is_some();
        set_section(ui, "Runs on");
        let tip = "The small API calls of this app (chat titles, turn-state check). With the key, a reviewer also decides when a board step is done or needs review, and small helpers write turn notes, stage wrap-ups and commit drafts, sort out failed checks and file chats (they stop at 80% of the cap).";
        if let Some(i) = set_row(ui, "Background jobs", tip, |ui| set_seg(ui, ["Plan (claude -p)", "API key"], [tip; 2], usize::from(crate::anthropic::use_api()), has_key)) {
            if let Err(e) = crate::anthropic::set_use_api(i == 1) { self.b.toast(e, true); }
        }
        let tip = "On API credit, chats use the saved key and bill your Anthropic API credit instead of your plan, until this month's cap below. They show a ◆ marker, cost real credit (a long chat can be several dollars) and don't load claude.ai connectors. A chat's own \"Run on\" menu overrides this.";
        if let Some(i) = set_row(ui, "New chats", tip, |ui| set_seg(ui, ["Plan", "API credit"], [tip; 2], usize::from(self.api_chat_credit), has_key)) {
            match crate::anthropic::set_chats_default_credit(i == 1) { Ok(()) => self.api_chat_credit = i == 1, Err(e) => self.b.toast(e, true) }
        }

        set_section(ui, "Key");
        let saved = match &self.api_key_tail { Some(t) => RichText::new(format!("Saved key ends in …{t}")).color(OK), None => RichText::new("No key saved").color(DIM) };
        set_row(ui, saved, "", |ui| {
            if ui.add_enabled_ui(has_key, |ui| button(ui, "Remove", Btn::Normal, true)).inner.clicked() { crate::anthropic::remove_key(); self.api_key_tail = None; self.b.toast("API key removed", false); }
            if ui.add_enabled_ui(has_key, |ui| button(ui, "Test", Btn::Normal, true)).inner.on_hover_text("One tiny Haiku call (about $0.0001)").clicked() { self.b.api_key_test(); }
        });
        set_row(ui, if has_key { "Replace key" } else { "Add key" }, "Paste an Anthropic API key", |ui| {
            let save = ui.add_enabled_ui(!self.api_key_input.trim().is_empty(), |ui| button(ui, "Save", Btn::Normal, true)).inner.clicked();
            let r = ui.add(egui::TextEdit::singleline(&mut self.api_key_input).id_salt("set_api_key").password(true).desired_width((ui.available_width() - 110.0).clamp(80.0, 280.0)).hint_text("sk-ant-… (paste a key)"));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (save || enter) && !self.api_key_input.trim().is_empty() {
                match crate::anthropic::save_key(&self.api_key_input) { Ok(()) => { self.api_key_tail = crate::anthropic::key_tail(); self.b.toast("API key saved", false); } Err(e) => self.b.toast(e, true) }
                self.api_key_input.clear();
            }
        });

        if self.api_spend.as_ref().is_none_or(|(t, _)| t.elapsed().as_secs() >= 2) {
            let first = self.api_spend.is_none();
            let v = crate::anthropic::spend_summary();
            if first { self.api_cap_input = format!("{:.2}", v.2); self.api_credit_input = crate::anthropic::credit_start().map(|c| format!("{c:.2}")).unwrap_or_default(); }
            self.api_spend = Some((std::time::Instant::now(), v));
        }
        let (spent, calls, cap, credit) = self.api_spend.as_ref().map(|s| s.1).unwrap_or_default();
        set_section(ui, "Spend");
        set_row(ui, "Spent this month", "A local tally from token counts and list prices, UTC months. Calls are refused at the cap.", |ui| {
            ui.label(RichText::new(format!("${spent:.2} of ${cap:.2} · {calls} call{}", if calls == 1 { "" } else { "s" })).size(13.5).color(if spent >= cap { ACCENT } else { DIM }));
        });
        set_row(ui, "Monthly cap", "Calls on the key are refused once this month's spend reaches it", |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.api_cap_input).id_salt("set_api_cap").desired_width(80.0));
            ui.label(RichText::new("$").color(DIM));
            if r.lost_focus() { match self.api_cap_input.trim().trim_start_matches('$').parse::<f64>().map_err(|_| "The cap must be a dollar amount".to_string()).and_then(crate::anthropic::set_cap) { Ok(()) => self.api_spend = None, Err(e) => self.b.toast(e, true) } }
        });
        set_row(ui, "Credit at start", "What your API credit was when you started; used to estimate what is left. Optional.", |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.api_credit_input).id_salt("set_api_credit").desired_width(80.0).hint_text("optional"));
            ui.label(RichText::new("$").color(DIM));
            if r.lost_focus() {
                let t = self.api_credit_input.trim().trim_start_matches('$');
                let v = if t.is_empty() { Ok(None) } else { t.parse::<f64>().map(Some).map_err(|_| "The credit must be a dollar amount".to_string()) };
                match v.and_then(crate::anthropic::set_credit_start) { Ok(()) => self.api_spend = Some((std::time::Instant::now() - std::time::Duration::from_secs(5), self.api_spend.as_ref().map(|s| s.1).unwrap_or_default())), Err(e) => self.b.toast(e, true) }
            }
        });
        if let Some(c) = credit { set_row(ui, "Credit left", "Estimate: the start figure minus this tally", |ui| { ui.label(RichText::new(format!("≈ ${c:.2}")).size(13.5).color(DIM)); }); }
    }

    pub(super) fn logs_window(&mut self, ui: &mut egui::Ui) {
        let Some(bg) = self.logs.clone() else { return };
        let got = self.b.logs.lock().unwrap().clone().filter(|(id, _)| *id == bg).map(|(_, t)| t); // ignore a late reply for another run
        let mut open = true;
        let mut refresh = false;
        let size = ui.ctx().content_rect().size() * 0.7;
        egui::Window::new(format!("Terminal output · {bg}")).id(egui::Id::unique("logs_win")).collapsible(false).open(&mut open)
            .default_size(size).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    if ui.add_enabled(got.is_some(), egui::Button::new("↻ Refresh")).clicked() { refresh = true; }
                    if let Some(t) = &got { if ui.button("Copy").clicked() { ui.ctx().copy_text(t.clone()); } }
                });
                ui.separator();
                match &got {
                    None => { ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("Running claude logs…").color(DIM)); }); }
                    Some(t) => {
                        // Logs are line-oriented: don't wrap, scroll sideways instead; start at the newest lines.
                        egui::Frame::new().fill(Color32::from_rgb(0x07, 0x08, 0x0b)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(ui, |ui| {
                            egui::ScrollArea::both().id_salt(("logs", &bg)).stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(t).family(egui::FontFamily::Monospace).size(12.0).color(TEXT)).extend().selectable(true));
                            });
                        });
                    }
                }
            });
        if refresh { self.b.fetch_logs(&bg); }
        if !open { self.logs = None; }
    }
}
