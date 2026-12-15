// The new-chat screen and the token usage view.
use super::*;

impl Ui {
    // ---------- new chat ----------
    pub(super) fn new_chat(&mut self, ui: &mut egui::Ui, snap: &Snapshot, project: &str) {
        let key = "new".to_string();
        let mut project = project.to_string();
        let mut model = self.prefs.model.clone();
        let mut mode = self.prefs.mode.clone();
        let mut effort = self.new_effort.clone();
        let mut area = self.new_area.clone();
        let mut terminal = ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::new("nc_terminal"))).unwrap_or(false); // the "visible terminal" switch: off by default, per new chat
        let pname = snap.projects.iter().find(|p| p.path == project).map(|p| p.name.clone()).unwrap_or_else(|| if project.is_empty() { "a project".into() } else { basename(&project) });
        let mut sent = false;
        let mut dir_act = DirAct::None;
        self.pane_head(ui, "New chat", |_, ui| { ui.add(egui::Label::new(RichText::new(&project).family(egui::FontFamily::Monospace).size(11.5).color(DIM2)).truncate()); });
        egui::Panel::bottom("nc_composer").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 22, right: 22, top: 8, bottom: 16 })).show(ui, |ui| {
            let w = ui.available_width().min(860.0);
            let pad = ((ui.available_width() - w) / 2.0).max(0.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    if self.starting {
                        // The send is in flight; take_select switches to the new chat, a failure puts the text back.
                        egui::Frame::new().fill(*PANEL2).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::same(12)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| { avatar(ui, 22.0, true); ui.label(RichText::new("Claude is starting").font(semibold(13.0)).color(DIM)); dots(ui); });
                        });
                        ui.add_space(8.0);
                    }
                    let projects = &snap.projects;
                    let (pr, mo, md, da, ef, area) = (&mut project, &mut model, &mut mode, &mut dir_act, &mut effort, &mut area);
                    let nd = self.new_dirs.clone();
                    let (term_id, tm) = (egui::Id::new("nc_terminal"), &mut terminal);
                    sent = !self.starting && self.composer(ui, &key, false, false, |ui| {
                        *da = folders_combo(ui, "nc_proj", pr, &nd, projects, true);
                        let names: Vec<&str> = snap.topics.roots(pr).iter().map(|n| n.name.as_str()).collect();
                        if !names.is_empty() {
                            let al = if area.is_empty() { "Area: auto".to_string() } else { format!("Area: {area}") };
                            egui::ComboBox::from_id_salt("nc_area").selected_text(al).show_ui(ui, |ui| {
                                if ui.selectable_label(area.is_empty(), "Auto (suggested from the title)").clicked() { area.clear(); }
                                for n in names { if ui.selectable_label(area.eq_ignore_ascii_case(n), n).clicked() { *area = n.to_string(); } }
                            });
                        }
                        let dflt = default_model_label(pr);
                        let ml = if mo.is_empty() { dflt.clone() } else { crate::models::label(mo) };
                        if let (_, Some(v)) = model_combo(ui, "nc_model", ml, mo, &dflt, None) { *mo = v; }
                        let dl = MODES.iter().find(|m| m.0 == md.as_str()).map_or("Auto permissions", |m| m.1);
                        egui::ComboBox::from_id_salt("nc_mode").selected_text(dl).show_ui(ui, |ui| {
                            for (v, l) in MODES { if ui.selectable_label(md.as_str() == v, l).clicked() { *md = v.into(); } }
                        });
                        let el = EFFORTS.iter().find(|e| e.0 == ef.as_str() && !e.0.is_empty()).map_or("Effort", |e| e.1.trim_end_matches(" effort"));
                        egui::ComboBox::from_id_salt("nc_effort").selected_text(el).show_ui(ui, |ui| {
                            for (v, l) in EFFORTS { if ui.selectable_label(ef.as_str() == v, l).clicked() { *ef = v.into(); } }
                        });
                        ui.checkbox(tm, "Run commands in a visible terminal").on_hover_text("Claude's Bash and PowerShell are turned off; its commands run in a terminal you can watch and step into. Kept for this chat when it is resumed.");
                    });
                    ui.ctx().data_mut(|d| d.insert_temp(term_id, terminal));
                });
            });
        });
        self.new_effort = effort;
        self.new_area = area;
        if model != self.prefs.model || mode != self.prefs.mode { self.prefs.model = model; self.prefs.mode = mode; self.prefs.save(); }
        match dir_act {
            DirAct::Add => self.pick_folders(ui.ctx(), None),
            DirAct::Set(main, extras) => { if main != project { self.new_area.clear(); } if main != project && !self.prefs.model.is_empty() { self.prefs.model.clear(); self.prefs.save(); } project = main; self.new_dirs = extras; }
            DirAct::None => {}
        }
        if sent {
            let text = self.drafts.get(&key).cloned().unwrap_or_default();
            let text = self.with_paths(&key, text);
            let model = Some(self.prefs.model.clone()).filter(|m| !m.is_empty());
            // A model picked for one chat must not carry over to the next new chat (e.g. another project).
            if !self.prefs.model.is_empty() { self.prefs.model.clear(); self.prefs.save(); }
            self.drafts.remove(&key);
            let images = self.attach.remove(&key).unwrap_or_default();
            self.starting = true;
            let area = std::mem::take(&mut self.new_area);
            self.new_pending = Some(area.clone());
            let effort = Some(std::mem::take(&mut self.new_effort)).filter(|e| !e.is_empty());
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("nc_terminal"), false));
            self.b.chat_send_area_t(None, &text, images, Some(&project), Some(self.prefs.mode.clone()), model, self.new_dirs.clone(), effort, area, terminal, &key);
        }
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin::symmetric(22, 0))).show(ui, |ui| {
            ui.add_space(((ui.available_height() - 250.0) / 2.0).max(24.0));
            ui.vertical_centered(|ui| {
                logo_widget(ui, 64.0, self.starting);
                ui.add_space(12.0);
                ui.label(RichText::new(format!("What are we working on in {pname}?")).font(semibold(24.0)).color(TEXT));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let text_w = ui.painter().layout_no_wrap(format!("Claude works in {project}"), egui::FontId::proportional(12.5), *DIM).size().x + 12.0;
                    ui.add_space(((ui.available_width() - text_w) / 2.0).max(0.0));
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new("Claude works in").size(12.5).color(DIM));
                    ui.label(RichText::new(if project.is_empty() { "(no folder)" } else { project.as_str() }).family(egui::FontFamily::Monospace).size(12.0).color(TEXT).background_color(white(0.05)));
                });
                if !self.new_dirs.is_empty() {
                    let more = format!("and {}", self.new_dirs.join(", "));
                    ui.add(egui::Label::new(RichText::new(more).family(egui::FontFamily::Monospace).size(11.5).color(DIM)).truncate());
                }
                ui.add_space(18.0);
                // Suggestion pills, two centred rows.
                for row in SUGGEST.chunks(2) {
                    let widths: f32 = row.iter().map(|s| ui.painter().layout_no_wrap(s.to_string(), egui::FontId::proportional(12.5), *DIM).size().x + 26.0).sum::<f32>() + 8.0;
                    ui.horizontal(|ui| {
                        ui.add_space(((ui.available_width() - widths) / 2.0).max(0.0));
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for s in row {
                            if suggestion(ui, s).clicked() && !self.starting {
                                let d = self.drafts.entry(key.clone()).or_default();
                                if d.trim().is_empty() { *d = s.to_string(); }
                                self.focus_composer = true;
                            }
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        });
        let i = self.cur_pane;
        if let Some(Sel::New(p)) = self.panes.views.get(i) { if *p != project { self.prefs.new_project = project.clone(); self.prefs.save(); self.panes.views[i] = Sel::New(project); } }
    }

    // ---------- token usage ----------
    /// Token history: a tile per range (last hour / 24 hours / 7 days / 30 days / 12 months), a bar chart of the picked one, its breakdown.
    pub(super) fn usage_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        use crate::history::{Bar, total};
        use crate::usage::Window;
        let h = &snap.history;
        let all = self.usage_all;
        let val = |w: &Window| if all { w.input + w.output + w.cache_read + w.cache_write } else { w.output };
        let unit = if all { " tokens" } else { " out" };
        let hour: Vec<Bar> = snap.usage.last_hour.iter().enumerate().map(|(i, w)| {
            let m = (11 - i) * 5;
            Bar { label: if m == 0 { "now".into() } else { format!("-{m}m") }, tip: if m == 0 { "Last 5 minutes".into() } else { format!("{m}–{} min ago", m + 5) }, w: w.clone() }
        }).collect();
        let ranges: [(&str, &str, &[Bar]); 5] = [("Last hour", "per 5 minutes", &hour), ("Last 24 hours", "per hour", &h.hours24), ("Last 7 days", "per day", &h.days7), ("Last 30 days", "per day", &h.days30), ("Last 12 months", "per month", &h.months12)];
        // The pane's header row: title, Output / All tokens, how far back the counts go.
        self.pane_head(ui, "Token usage", |me, ui| {
            if chip(ui, "Output", !all, None).on_hover_text("Tokens Claude wrote").clicked() { me.usage_all = false; }
            if chip(ui, "All tokens", all, None).on_hover_text("Input + output + cache write + cache read").clicked() { me.usage_all = true; }
            if !h.loaded { ui.add(egui::Spinner::new().size(12.0)); }
            let off = crate::history::local_offset_ms();
            let note = match h.since {
                _ if !h.loaded => "Reading your transcripts for the first time…".to_string(),
                Some(t) => format!("Counted since {}. Claude Code deletes transcripts after about 30 days; Catz Code keeps these totals.", crate::history::fmt_day(t, off)),
                None => "No usage counted yet.".to_string(),
            };
            ui.add(egui::Label::new(RichText::new(&note).size(12.0).color(DIM)).truncate()).on_hover_text(&note);
        });
        egui::ScrollArea::vertical().id_salt("usage").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(22, 14)).show(ui, |ui| {
                let gap = 10.0;
                let tw = ((ui.available_width() - gap * 4.0 - 2.0) / 5.0).floor().max(112.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                    for (i, (label, _, bars)) in ranges.iter().enumerate() {
                        let w = total(bars);
                        let note = if all { format!("{} requests", w.requests) } else { format!("{} in · {} requests", fmt_tokens(w.input + w.cache_write + w.cache_read), w.requests) };
                        if range_tile(ui, tw, label, &fmt_tokens(val(&w)), unit, &note, self.usage_range == i).clicked() { self.usage_range = i; }
                    }
                });
                ui.add_space(14.0);
                let sel = self.usage_range.min(4);
                let mk = |bars: &[Bar]| -> Vec<(String, String, u64)> { bars.iter().map(|b| (b.label.clone(), format!("{}\n{}{unit} · {} requests", b.tip, fmt_tokens(val(&b.w)), b.w.requests), val(&b.w))).collect() };
                // The height the user dragged the chart to (saved in ui-prefs); tall enough = a second chart, the next longer range.
                let saved = crate::look::box_height(ui.ctx(), "usage").unwrap_or(0.0);
                let two = saved >= 330.0 && sel < 4;
                let one_h = if two { ((saved - 40.0) / 2.0).max(140.0) } else { saved.max(190.0) - 40.0 };
                let top = ui.cursor().top();
                let n = if two { 2 } else { 1 };
                for k in 0..n {
                    let (label, per, bars) = ranges[sel + k];
                    let w = total(bars);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 2.0);
                        caps(ui, &format!("{label} · {} {per}", if all { "all tokens" } else { "output tokens" }), *DIM);
                        for (name, v, col) in [("Output", fmt_tokens(w.output), *ACCENT2), ("Input", fmt_tokens(w.input), BUSY), ("Cache write", fmt_tokens(w.cache_write), PINK), ("Cache read", fmt_tokens(w.cache_read), CYAN), ("Requests", w.requests.to_string(), *DIM)] {
                            ui.label(RichText::new(format!("{name} {v}")).size(11.5).color(col));
                        }
                    });
                    ui.add_space(4.0);
                    bar_chart(ui, egui::Id::unique(("usage-chart", sel + k)), &mk(bars), one_h, fmt_tokens);
                    ui.add_space(10.0);
                }
                let edge = egui::Rect::from_min_max(egui::Pos2::new(ui.min_rect().left(), top), egui::Pos2::new(ui.min_rect().right(), ui.cursor().top() - 6.0));
                crate::look::size_grip(ui, "usage", edge, edge.height(), false, 190.0, 900.0);
            });
        });
    }
}
