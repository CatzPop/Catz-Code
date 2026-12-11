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
        let pname = snap.projects.iter().find(|p| p.path == project).map(|p| p.name.clone()).unwrap_or_else(|| if project.is_empty() { "a project".into() } else { basename(&project) });
        let mut sent = false;
        let mut dir_act = DirAct::None;
        egui::Panel::bottom("nc_composer").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { left: 22, right: 22, top: 8, bottom: 16 })).show(ui, |ui| {
            let w = ui.available_width().min(860.0);
            let pad = ((ui.available_width() - w) / 2.0).max(0.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    if self.starting {
                        // The send is in flight; take_select switches to the new chat, a failure puts the text back.
                        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::same(12)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| { avatar(ui, 22.0, true); ui.label(RichText::new("Claude is starting").font(semibold(13.0)).color(DIM)); dots(ui); });
                        });
                        ui.add_space(8.0);
                    }
                    let projects = &snap.projects;
                    let (pr, mo, md, da, ef, area) = (&mut project, &mut model, &mut mode, &mut dir_act, &mut effort, &mut area);
                    let nd = self.new_dirs.clone();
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
                        let ml = if mo.is_empty() { dflt.as_str() } else { MODELS.iter().find(|m| m.0 == mo.as_str()).map_or("Default model", |m| m.1) };
                        egui::ComboBox::from_id_salt("nc_model").selected_text(ml).show_ui(ui, |ui| {
                            for (v, l) in MODELS { if ui.selectable_label(mo.as_str() == v, if v.is_empty() { dflt.as_str() } else { l }).clicked() { *mo = v.into(); } }
                        });
                        let dl = MODES.iter().find(|m| m.0 == md.as_str()).map_or("Auto permissions", |m| m.1);
                        egui::ComboBox::from_id_salt("nc_mode").selected_text(dl).show_ui(ui, |ui| {
                            for (v, l) in MODES { if ui.selectable_label(md.as_str() == v, l).clicked() { *md = v.into(); } }
                        });
                        let el = EFFORTS.iter().find(|e| e.0 == ef.as_str() && !e.0.is_empty()).map_or("Effort", |e| e.1.trim_end_matches(" effort"));
                        egui::ComboBox::from_id_salt("nc_effort").selected_text(el).show_ui(ui, |ui| {
                            for (v, l) in EFFORTS { if ui.selectable_label(ef.as_str() == v, l).clicked() { *ef = v.into(); } }
                        });
                    });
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
            let model = Some(self.prefs.model.clone()).filter(|m| !m.is_empty());
            // A model picked for one chat must not carry over to the next new chat (e.g. another project).
            if !self.prefs.model.is_empty() { self.prefs.model.clear(); self.prefs.save(); }
            self.drafts.remove(&key);
            let images = self.attach.remove(&key).unwrap_or_default();
            self.starting = true;
            let area = std::mem::take(&mut self.new_area);
            self.new_pending = Some(area.clone());
            let effort = Some(std::mem::take(&mut self.new_effort)).filter(|e| !e.is_empty());
            self.b.chat_send_area(None, &text, images, Some(&project), Some(self.prefs.mode.clone()), model, self.new_dirs.clone(), effort, area, &key);
        }
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin::symmetric(22, 0))).show(ui, |ui| {
            ui.add_space(((ui.available_height() - 250.0) / 2.0).max(24.0));
            ui.vertical_centered(|ui| {
                logo_widget(ui, 64.0, self.starting);
                ui.add_space(12.0);
                ui.label(RichText::new(format!("What are we working on in {pname}?")).font(semibold(24.0)).color(TEXT));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let text_w = ui.painter().layout_no_wrap(format!("Claude works in {project}"), egui::FontId::proportional(12.5), DIM).size().x + 12.0;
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
                    let widths: f32 = row.iter().map(|s| ui.painter().layout_no_wrap(s.to_string(), egui::FontId::proportional(12.5), DIM).size().x + 26.0).sum::<f32>() + 8.0;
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
        if let Sel::New(p) = &self.sel { if *p != project { self.prefs.new_project = project.clone(); self.prefs.save(); self.sel = Sel::New(project); } }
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
        egui::ScrollArea::vertical().id_salt("usage").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(22, 18)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Token usage").font(bold(21.0)).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if chip(ui, "All tokens", all, None).on_hover_text("Input + output + cache write + cache read").clicked() { self.usage_all = true; }
                        if chip(ui, "Output", !all, None).on_hover_text("Tokens Claude wrote").clicked() { self.usage_all = false; }
                    });
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    if !h.loaded { ui.add(egui::Spinner::new().size(12.0)); }
                    let off = crate::history::local_offset_ms();
                    let note = match h.since {
                        _ if !h.loaded => "Reading your transcripts for the first time…".to_string(),
                        Some(t) => format!("Counted since {}. Claude Code deletes transcripts after about 30 days; Catz Code keeps these totals.", crate::history::fmt_day(t, off)),
                        None => "No usage counted yet.".to_string(),
                    };
                    ui.add(egui::Label::new(RichText::new(note).size(12.0).color(DIM)).wrap()); // wraps in the home view's narrower side panel
                });
                ui.add_space(14.0);
                let gap = 10.0;
                let tw = ((ui.available_width() - gap * 4.0) / 5.0).max(112.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                    for (i, (label, _, bars)) in ranges.iter().enumerate() {
                        let w = total(bars);
                        let note = if all { format!("{} requests", w.requests) } else { format!("{} in · {} requests", fmt_tokens(w.input + w.cache_write + w.cache_read), w.requests) };
                        if range_tile(ui, tw, label, &fmt_tokens(val(&w)), unit, &note, self.usage_range == i).clicked() { self.usage_range = i; }
                    }
                });
                ui.add_space(18.0);
                let (label, per, bars) = ranges[self.usage_range.min(4)];
                caps(ui, &format!("{label} · {} {per}", if all { "all tokens" } else { "output tokens" }), DIM);
                ui.add_space(6.0);
                let data: Vec<(String, String, u64)> = bars.iter().map(|b| (b.label.clone(), format!("{}\n{}{unit} · {} requests", b.tip, fmt_tokens(val(&b.w)), b.w.requests), val(&b.w))).collect();
                bar_chart(ui, egui::Id::unique(("usage-chart", self.usage_range)), &data, 230.0, fmt_tokens);
                ui.add_space(16.0);
                let w = total(bars);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                    let sw = 150.0;
                    stat_tile(ui, sw, "Output", &fmt_tokens(w.output), "written", ACCENT2).on_hover_text("Tokens Claude wrote");
                    stat_tile(ui, sw, "Input", &fmt_tokens(w.input), "new", BUSY).on_hover_text("New, uncached input tokens");
                    stat_tile(ui, sw, "Cache write", &fmt_tokens(w.cache_write), "", PINK).on_hover_text("Input written to the prompt cache");
                    stat_tile(ui, sw, "Cache read", &fmt_tokens(w.cache_read), "", CYAN).on_hover_text("Earlier context read back from the prompt cache each turn");
                    stat_tile(ui, sw, "Requests", &w.requests.to_string(), "", DIM).on_hover_text("Model responses");
                });
            });
        });
    }
}
