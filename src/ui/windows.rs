// Toasts and the add-project / rename-project / settings / logs windows.
use super::*;

/// How far the toasts' stack sits above the window's bottom edge: clear of a chat pane's reply box and its Send bar.
const TOAST_BOTTOM: f32 = 140.0;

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
        // One fixed size for every tab: switching tabs never resizes or moves the window (a longer tab scrolls).
        let (w, h) = (460.0_f32.min(area.x - 60.0).max(240.0), 500.0_f32.min(area.y - 150.0).max(120.0));
        // Own title row instead of egui's title bar: its close cross is a ~14 px target; ours is a full-size button.
        egui::Window::new("Settings").id(egui::Id::unique("settings_win")).title_bar(false).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ui.ctx(), |ui| {
            ui.set_width(w);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Settings").font(semibold(15.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| { if button(ui, "✕", Btn::Ghost, false).on_hover_text("Close").clicked() { open = false; } });
            });
            ui.horizontal(|ui| { ui.spacing_mut().item_spacing.x = 6.0; for (i, n) in ["General", "Phone", "API key"].into_iter().enumerate() { if seg_item(ui, n, tab == i, None).clicked() { tab = i; } } });
            ui.separator();
            egui::ScrollArea::vertical().id_salt(("settings_scroll", tab)).auto_shrink([false, false]).max_height(h).min_scrolled_height(h).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.push_id(("settings_tab", tab), |ui| match tab { 0 => self.settings_general(ui, snap), 1 => self.settings_phone(ui), _ => self.api_key_menu(ui) });
            });
        });
        self.settings = open.then_some(tab);
    }

    fn settings_general(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let head = |ui: &mut egui::Ui, t: &str| { ui.add_space(4.0); ui.label(RichText::new(t).font(semibold(13.0)).color(TEXT)); };
        let hint = |ui: &mut egui::Ui, t: &str| { ui.label(RichText::new(t).size(11.5).color(DIM)); };
        head(ui, "Theme");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            for (i, t) in crate::theme::THEMES.iter().enumerate() {
                if theme_swatch(ui, t, i == crate::theme::current()).clicked() { crate::theme::select(i); self.prefs.theme = t.key.into(); self.prefs.save(); }
            }
        });
        ui.separator();
        head(ui, "Water Mode");
        if switch(ui, self.prefs.water, "Water tab").on_hover_text("Chats get a Water tab beside Code and Console").clicked() { self.prefs.water = !self.prefs.water; self.prefs.save(); }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Absurdity level").size(12.5));
            let r = ui.add(egui::Slider::new(&mut self.prefs.water_scale, super::water::EXAGGERATION).logarithmic(true).prefix("×")).on_hover_text("Multiplies the estimate for fun. ×1 = the estimate.");
            if r.drag_stopped() || (r.changed() && !r.dragged()) { self.prefs.save(); }
            if button(ui, "Accurate", Btn::Ghost, true).on_hover_text("Back to ×1: the estimate itself").clicked() { self.prefs.water_scale = 1.0; self.prefs.save(); }
        });
        hint(ui, "How much water each chat's tokens took: an estimate from public figures (the tab says how). ×1 = the estimate.");
        ui.separator();
        head(ui, "Chats");
        ui.horizontal(|ui| {
            ui.label(RichText::new("Usage beside each chat").size(12.5));
            if chip(ui, "Cost", self.prefs.show_cost, None).on_hover_text("What the whole chat would cost on API credit (every model, cache and advisor call at list price)").clicked() { self.prefs.show_cost = true; self.prefs.save(); }
            if chip(ui, "Tokens", !self.prefs.show_cost, None).on_hover_text("Every token the whole chat used: input, output and cache").clicked() { self.prefs.show_cost = false; self.prefs.save(); }
        });
        if switch(ui, self.prefs.hide_done, "Hide closed chats").on_hover_text("Only show chats that are still open").clicked() { self.prefs.hide_done = !self.prefs.hide_done; self.prefs.save(); }
        if switch(ui, self.condensed, "Condense chats").on_hover_text("Fold every area's chats into one line").clicked() { self.set_condensed = Some(!self.condensed); }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Show").size(12.5));
            let cur = self.prefs.project.as_ref().and_then(|p| snap.projects.iter().find(|x| &x.path == p)).map(|p| p.name.clone());
            egui::ComboBox::from_id_salt("set_project").width(220.0).selected_text(cur.unwrap_or_else(|| "All projects".into())).show_ui(ui, |ui| {
                if ui.selectable_label(self.prefs.project.is_none(), "All projects").clicked() { self.prefs.project = None; self.prefs.save(); }
                for p in &snap.projects { if ui.selectable_label(self.prefs.project.as_deref() == Some(p.path.as_str()), &p.name).clicked() { self.prefs.project = Some(p.path.clone()); self.prefs.save(); } }
            });
        });
        ui.separator();
        head(ui, "Text size");
        { let mut sc = self.side_scale_now; if crate::home::size_row(ui, &mut sc) { self.set_side_scale = Some(sc); } }
        hint(ui, "The sidebar's text and rows. Also in the ••• menu, and Ctrl + mouse wheel over the sidebar.");
        ui.separator();
        head(ui, "Sound");
        if switch(ui, self.prefs.sound, "Chime when a chat finishes or needs you").clicked() { self.prefs.sound = !self.prefs.sound; self.prefs.save(); }
        ui.separator();
        head(ui, "Start-up");
        let auto = crate::AUTOSTART_ON.load(std::sync::atomic::Ordering::SeqCst);
        if switch(ui, auto, "Start with Windows").on_hover_text("Catz Code starts in the tray when you sign in").clicked() && !crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) {
            if let Err(e) = crate::autostart::set_enabled(!auto) { self.b.toast(format!("Start with Windows: {e}"), true); }
            crate::AUTOSTART_ON.store(crate::autostart::is_enabled(), std::sync::atomic::Ordering::SeqCst);
        }
        ui.separator();
        head(ui, "Screen sharing");
        if switch(ui, self.prefs.public, "Public mode").on_hover_text("Shows a demo instead of your real projects and chats").clicked() { self.prefs.public = !self.prefs.public; self.prefs.save(); }
        hint(ui, "Shows a demo instead of your real projects and chats.");
    }

    fn settings_phone(&mut self, ui: &mut egui::Ui) {
        use crate::phone;
        let head = |ui: &mut egui::Ui, t: &str| { ui.add_space(4.0); ui.label(RichText::new(t).font(semibold(13.0)).color(TEXT)); };
        head(ui, "Phone remote");
        let passive = crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed); // a shot's copy shows made-up values: it never changes the real settings
        let on = phone::running();
        if switch(ui, on, "Phone server").on_hover_text("Lets your phone on the same Wi-Fi see and answer chats").clicked() && !passive { if let Err(e) = phone::set_enabled(&self.b, !on) { self.b.toast(e, true); } }
        if on {
            let url = phone::lan_ip().map(|ip| format!("{ip}:{}", phone::PORT)).unwrap_or_else(|| format!("port {}", phone::PORT));
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("● On · {url}")).size(12.5).color(OK));
                if button(ui, "Show QR code", Btn::Normal, true).on_hover_text("Opens the pairing page in your browser").clicked() { phone::open_pair_page(phone::PORT); }
            });
        } else {
            match phone::last_error() { Some(e) => { ui.label(RichText::new(e).size(12.5).color(BAD)); } None => { ui.label(RichText::new("Off. Your phone on the same Wi-Fi can see and answer chats when it is on.").size(11.5).color(DIM)); } }
        }
        ui.separator();
        head(ui, "Phone alerts (ntfy)");
        let before = self.notify.clone();
        if switch(ui, self.notify.enabled, "Send alerts to my phone").on_hover_text("A push when a chat needs you").clicked() { self.notify.enabled = !self.notify.enabled; }
        ui.label(RichText::new("ntfy topic URL, e.g. https://ntfy.sh/my-secret-topic").size(11.5).color(DIM));
        ui.add(egui::TextEdit::singleline(&mut self.notify.url).id_salt("set_ntfy_url").desired_width(f32::INFINITY).hint_text("https://ntfy.sh/…"));
        if switch(ui, self.notify.show_names, "Show project and chat names").on_hover_text("Off: the push only says \"A chat needs you\". Names leave this PC when on.").clicked() { self.notify.show_names = !self.notify.show_names; }
        if switch(ui, self.notify.boards, "Also alert on dev board problems").clicked() { self.notify.boards = !self.notify.boards; }
        if self.notify != before && !passive { crate::notify::save(&self.notify); }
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
