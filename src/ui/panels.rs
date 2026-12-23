// The new-chat screen and the token usage view.
use super::*;
use crate::history::Part;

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
    /// The plan limits, then the tokens of a range (last hour / 24 hours / 7 days / 30 days / 12 months): a bar chart, and where they went by project and model.
    pub(super) fn usage_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        use crate::history::{amount, total, Bar, Split};
        let h = &snap.history;
        let hour: Vec<Bar> = snap.usage.last_hour.iter().enumerate().map(|(i, w)| {
            let m = (11 - i) * 5;
            Bar { label: if m == 0 { "now".into() } else { format!("-{m}m") }, tip: if m == 0 { "Last 5 minutes".into() } else { format!("{m}–{} min ago", m + 5) }, w: w.clone() }
        }).collect();
        let ranges: [(&str, &str, &[Bar], &Split); 5] = [("Hour", "per 5 minutes", &hour, &snap.usage.last_hour_by), ("24 hours", "per hour", &h.hours24, &h.hours24_by), ("7 days", "per day", &h.days7, &h.days7_by), ("30 days", "per day", &h.days30, &h.days30_by), ("12 months", "per month", &h.months12, &h.months12_by)];
        // The pane's header row: title, Output / All tokens, how far back the counts go (under the lists when the pane is narrow).
        let note = match h.since {
            _ if !h.loaded => "Reading your transcripts for the first time…".to_string(),
            Some(t) => format!("Counted since {}", crate::history::fmt_day(t, crate::history::local_offset_ms())),
            None => "No usage counted yet".to_string(),
        };
        let note_label = |ui: &mut egui::Ui| { ui.add(egui::Label::new(RichText::new(&note).size(12.5).color(DIM2)).truncate()).on_hover_text("Claude Code deletes transcripts after about 30 days; Catz Code keeps these totals."); };
        let mut noted = false;
        self.pane_head(ui, "Usage", |me, ui| {
            ui.add_space(4.0);
            if seg_item(ui, "Output", !me.usage_all, None).on_hover_text("Tokens Claude wrote").clicked() { me.usage_all = false; }
            if seg_item(ui, "All tokens", me.usage_all, None).on_hover_text("Input + output + cache write + cache read").clicked() { me.usage_all = true; }
            if !h.loaded { ui.add(egui::Spinner::new().size(12.0)); }
            let w = ui.available_size_before_wrap().x;
            noted = w >= 190.0;
            if noted { ui.allocate_ui_with_layout(Vec2::new(w, 30.0), Layout::right_to_left(Align::Center), |ui| { ui.add_space(6.0); note_label(ui); }); }
        });
        let all = self.usage_all;
        let sel = self.usage_range.min(4);
        egui::ScrollArea::vertical().id_salt("usage").auto_shrink([false, false]).show(ui, |ui| {
            let (pane_h, top) = (ui.available_height(), ui.cursor().top());
            ui.spacing_mut().item_spacing.y = 0.0;
            let narrow = ui.available_width() < 700.0;
            let side = if narrow { 14 } else { 24 };
            egui::Frame::new().inner_margin(Margin { left: side, right: side, top: 14, bottom: 16 }).show(ui, |ui| self.usage_limits(ui, snap));
            ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, LINE));
            egui::Frame::new().inner_margin(Margin { left: side, right: side, top: 14, bottom: 14 }).show(ui, |ui| {
                // The range switch, each with its total; what the chart shows stands right of it, or under it when there is no room.
                let sums = ranges.map(|r| total(r.2));
                let caption = format!("{} {}, {} requests", if all { "All tokens" } else { "Output tokens" }, ranges[sel].1, group_digits(sums[sel].requests));
                let (full, y) = (ui.max_rect(), ui.cursor().top());
                let mut end = 0.0;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    for (i, r) in ranges.iter().enumerate() {
                        let resp = range_item(ui, r.0, &fmt_tokens(amount(&sums[i], all)), sel == i, narrow).on_hover_text(kinds(&sums[i]));
                        if resp.clicked() { self.usage_range = i; }
                        end = resp.rect.right();
                    }
                });
                let cap = ui.painter().layout_no_wrap(caption, egui::FontId::proportional(13.0), *DIM);
                if ui.cursor().top() - y < 40.0 && end + 24.0 + cap.size().x <= full.right() { ui.painter().galley(egui::pos2(full.right() - cap.size().x, y + (36.0 - cap.size().y) / 2.0), cap, *DIM); }
                else { ui.add_space(8.0); ui.add(egui::Label::new(RichText::new(cap.text()).size(13.0).color(DIM)).truncate()); }
                ui.add_space(14.0);

                let (by_project, by_model) = self.usage_split(snap, sel, all, ranges[sel].3);
                // The chart takes the height the lists leave, and never less than it needs to be read (then the pane scrolls).
                let two = ui.available_width() >= 560.0;
                let list_h = |n: usize| 30.0 + 32.0 * n.max(1) as f32;
                let lists = if two { list_h(by_project.len()).max(list_h(by_model.len())) } else { list_h(by_project.len()) + 18.0 + list_h(by_model.len()) };
                let foot = if noted { 0.0 } else { 34.0 };
                let chart_h = (pane_h - (ui.cursor().top() - top) - 22.0 - lists - foot - 16.0).max(if narrow { 200.0 } else { 260.0 });
                let bars: Vec<(String, String, u64)> = ranges[sel].2.iter().map(|b| (b.label.clone(), format!("{}\n{}", b.tip, kinds(&b.w)), amount(&b.w, all))).collect();
                bar_chart(ui, egui::Id::unique(("usage-chart", sel)), &bars, chart_h, fmt_tokens);
                ui.add_space(22.0);
                if two {
                    let gap = 44.0;
                    let w = (ui.available_width() - gap) / 2.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), lists), Sense::hover());
                    for (x, title, rows) in [(r.left(), "By project", &by_project), (r.left() + w + gap, "By model", &by_model)] {
                        let at = egui::Rect::from_min_size(egui::pos2(x, r.top()), Vec2::new(w, lists));
                        split_list(&mut ui.new_child(egui::UiBuilder::new().max_rect(at)), title, rows, all);
                    }
                } else {
                    split_list(ui, "By project", &by_project, all);
                    ui.add_space(18.0);
                    split_list(ui, "By model", &by_model, all);
                }
                if !noted { ui.add_space(16.0); note_label(ui); }
            });
        });
    }

    /// The plan limits side by side, under each other in a narrow pane: percent used, a white tick for the time gone by, what is left, the reset.
    fn usage_limits(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let none = snap.limits.five_hour.is_none() && snap.limits.seven_day.is_none();
        let items: Vec<_> = plan_limits(snap).into_iter().enumerate().filter(|(i, (_, l))| l.is_some() || *i == 2 || (none && *i == 0)).collect();
        let (gap, full) = (44.0, ui.available_width());
        let side_by_side = full >= items.len() as f32 * 270.0 + gap * (items.len() - 1) as f32;
        let w = if side_by_side { (full - gap * (items.len() - 1) as f32) / items.len() as f32 } else { full };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(full, if side_by_side { 58.0 } else { 58.0 * items.len() as f32 + 12.0 * (items.len() - 1) as f32 }), Sense::hover());
        for (k, (i, (name, l))) in items.into_iter().enumerate() {
            let at = rect.min + if side_by_side { Vec2::new(k as f32 * (w + gap), 0.0) } else { Vec2::new(0.0, k as f32 * 70.0) };
            let r = egui::Rect::from_min_size(at, Vec2::new(w, 58.0));
            let resp = ui.interact(r, ui.scope_id().with(("usage-limit", i)), Sense::hover());
            let p = ui.painter().clone();
            let mut head = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(at, Vec2::new(w - 50.0, 22.0))).layout(Layout::left_to_right(Align::Center)));
            head.spacing_mut().item_spacing.x = 8.0;
            let title = if none && i == 0 { "Plan limits" } else { name };
            head.add(egui::Label::new(RichText::new(title).font(semibold(14.0)).color(TEXT)).selectable(false));
            if i == 2 { self.fable_refresh(&mut head, snap); }
            let bar = egui::Rect::from_min_size(at + Vec2::new(0.0, 29.0), Vec2::new(w, 6.0));
            p.rect_filled(bar, 3.0, white(0.09));
            let (left, col, reset, tip) = match l {
                Some((l, x)) => {
                    p.text(egui::pos2(r.right(), at.y + 11.0), egui::Align2::RIGHT_CENTER, format!("{}%", x.pct), semibold(14.0), *TEXT);
                    if x.pct > 0 { p.rect_filled(egui::Rect::from_min_size(bar.min, Vec2::new((w * x.pct as f32 / 100.0).max(6.0), 6.0)), 3.0, bar_color(l.pct)); }
                    if let Some(e) = x.even { p.rect_filled(egui::Rect::from_center_size(egui::pos2(bar.left() + (w - 2.0) * e as f32 + 1.0, bar.center().y), Vec2::new(2.0, 12.0)), 0.0, Color32::WHITE); }
                    let (line, col) = x.line();
                    (line, col, x.reset, x.tip)
                }
                None if i == 2 => { let (msg, col) = fable_missing(snap); (msg, col, String::new(), fable_tip(snap)) }
                None => ("Waiting for a session to report…".to_string(), *DIM, String::new(), NO_LIMITS_TIP.to_string()),
            };
            let g = p.layout_no_wrap(reset, egui::FontId::proportional(13.0), *DIM);
            let (gw, y) = (g.size().x, at.y + 41.0);
            p.galley(egui::pos2(r.right() - gw, y), g, *DIM);
            one_line(ui, egui::pos2(r.left(), y), w - gw - 12.0, &left, 13.0, col);
            resp.on_hover_text(tip);
        }
    }

    /// The rows by project and by model of a range. Adding up a year by project is too slow for every frame, so the rows are kept
    /// until the counts, the range or the project list change; the last hour is small and lives outside `history`, so it isn't kept.
    fn usage_split(&mut self, snap: &Snapshot, range: usize, all: bool, split: &crate::history::Split) -> (Arc<Vec<Part>>, Arc<Vec<Part>>) {
        let make = || (Arc::new(split.by_project(&snap.projects, all)), Arc::new(split.by_model(all)));
        if range == 0 { return make(); }
        use std::hash::{Hash, Hasher};
        let mut s = std::collections::hash_map::DefaultHasher::new();
        for p in &snap.projects { p.path.hash(&mut s); p.name.hash(&mut s); }
        let key = (range, all, s.finish());
        if let Some(k) = self.usage_rows.as_ref().filter(|k| k.key == key && Arc::ptr_eq(&k.history, &snap.history)) { return k.rows.clone(); }
        let rows = make();
        self.usage_rows = Some(UsageRows { history: snap.history.clone(), key, rows: rows.clone() });
        rows
    }
}

/// `Ui::usage_split`'s kept rows (by project, by model) and what they were made from: the counts, (range, all tokens, project list).
pub(super) struct UsageRows { history: Arc<crate::history::TokenHistory>, key: (usize, bool, u64), rows: (Arc<Vec<Part>>, Arc<Vec<Part>>) }

/// Every kind of token in some totals, a line each (hover texts).
fn kinds(w: &crate::usage::Window) -> String {
    format!("Output {}\nInput {}\nCache write {}\nCache read {}\n{} requests", fmt_tokens(w.output), fmt_tokens(w.input), fmt_tokens(w.cache_write), fmt_tokens(w.cache_read), group_digits(w.requests))
}

/// "1,478".
fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() { if i > 0 && (s.len() - i) % 3 == 0 { o.push(','); } o.push(c); }
    o
}

/// One range of the switch: its name and total.
fn range_item(ui: &mut egui::Ui, name: &str, value: &str, on: bool, narrow: bool) -> egui::Response {
    let pad = if narrow { 10.0 } else { 14.0 };
    let name = ui.painter().layout_no_wrap(name.to_string(), egui::FontId::proportional(14.0), Color32::PLACEHOLDER);
    let value = ui.painter().layout_no_wrap(value.to_string(), semibold(14.0), Color32::PLACEHOLDER);
    let (rect, r) = ui.allocate_exact_size(Vec2::new(pad * 2.0 + name.size().x + 8.0 + value.size().x, 36.0), Sense::click());
    let p = ui.painter();
    if on { p.rect_filled(rect, 8.0, PANEL3); } else if r.hovered() { p.rect_filled(rect, 8.0, white(0.04)); }
    let col = if on || r.hovered() { *TEXT } else { *DIM };
    let x = rect.left() + pad;
    let vx = x + name.size().x + 8.0;
    p.galley(egui::pos2(x, rect.center().y - name.size().y / 2.0), name, col);
    p.galley(egui::pos2(vx, rect.center().y - value.size().y / 2.0), value, col);
    if r.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    r
}

/// Text on one line at `at`, cut with an ellipsis when wider than `w`.
fn one_line(ui: &egui::Ui, at: egui::Pos2, w: f32, text: &str, size: f32, col: Color32) {
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat { font_id: egui::FontId::proportional(size), color: col, ..Default::default() });
    job.wrap = egui::text::TextWrapping { max_width: w.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(at, g, col);
}

/// "By project" / "By model": a 30 px title, then 32 px rows of name, bar (against the biggest row) and amount.
fn split_list(ui: &mut egui::Ui, title: &str, rows: &[Part], all: bool) {
    use crate::history::amount;
    let w = ui.available_width();
    ui.spacing_mut().item_spacing.y = 0.0;
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::hover());
    ui.painter().text(r.left_top() + Vec2::new(0.0, 2.0), egui::Align2::LEFT_TOP, title, semibold(14.0), *TEXT);
    let max = rows.iter().map(|p| amount(&p.w, all)).max().unwrap_or(0).max(1) as f32;
    let name_w = (w * 0.3).clamp(100.0, 180.0);
    if rows.is_empty() { let (r, _) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::hover()); one_line(ui, r.left_top() + Vec2::new(0.0, 7.0), w, "Nothing counted in this range", 13.0, *DIM2); }
    for part in rows {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::hover());
        if !ui.is_rect_visible(r) { continue; }
        let n = amount(&part.w, all);
        one_line(ui, r.left_top() + Vec2::new(0.0, 6.0), name_w - 10.0, &part.name, 14.0, *TEXT);
        let bar = egui::Rect::from_min_max(egui::pos2(r.left() + name_w, r.center().y - 3.0), egui::pos2(r.right() - 60.0, r.center().y + 3.0));
        let p = ui.painter();
        p.rect_filled(bar, 3.0, white(0.09));
        p.rect_filled(egui::Rect::from_min_size(bar.min, Vec2::new((bar.width() * n as f32 / max).max(6.0), 6.0)), 3.0, alpha(*ACCENT, 0.72));
        p.text(egui::pos2(r.right(), r.center().y), egui::Align2::RIGHT_CENTER, fmt_tokens(n), egui::FontId::proportional(13.5), *DIM);
        resp.on_hover_text(format!("{}\n{}", part.project.as_ref().unwrap_or(&part.name), kinds(&part.w)));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn digits_are_grouped() {
        for (n, s) in [(0, "0"), (999, "999"), (1478, "1,478"), (1_000_000, "1,000,000")] { assert_eq!(super::group_digits(n), s); }
    }

    #[test]
    fn spans_are_no_finer_than_a_prediction() {
        use super::super::span_words;
        let (m, h) = (60e3, 3600e3);
        for (a, b, s) in [(18.0 * m, 44.0 * m, "20–45 min"), (1.0 * m, 3.0 * m, "~5 min"), (57.0 * m, 2.4 * h, "1–2.5 h"), (1.9 * h, 2.1 * h, "~2 h"), (9.6 * h, 14.2 * h, "10–14 h"), (30.0 * h, 80.0 * h, "1.5–3.5 d")] { assert_eq!(span_words(a, Some(b)), s); }
        for (a, s) in [(0.0, "5 min"), (58.0 * m, "55 min"), (1.9 * h, "1.5 h"), (47.0 * h, "1.5 d")] { assert_eq!(span_words(a, None), s); }
    }

    // Limit texts: tokens left when counted, the clock when not, a warning when it fills up before the reset, "Limit reached" over 100%.
    #[test]
    fn limit_words() {
        use super::super::{limit_info, Limit, Outlook, DIM, WEEK_MS, YOU};
        let (now, h) = (1e12, 3600e3);
        let with = |o: Option<Outlook>, pct: f64, gone: f64, n: Option<u64>| limit_info(&Limit { pct, resets_at: Some(now + WEEK_MS * (1.0 - gone)), stale: false }, o, WEEK_MS, now, "", n);
        let at = |pct: f64, gone: f64, n: Option<u64>| with(None, pct, gone, n);
        assert_eq!(at(50.0, 0.6, Some(1_000_000)).left, "About 1.0M tokens left");
        assert_eq!(at(26.0, 0.74, None).left, "Well under the clock");
        assert_eq!(at(70.0, 0.74, None).left, "Under the clock");
        // One line for the usage view and the phone: a "full" that is likely, or may come soon, is yellow.
        let full = Some(Outlook::Full(now + h, now + 2.4 * h));
        assert_eq!(with(full, 80.0, 0.5, Some(1_000_000)).line(), ("About 250k tokens left, full in 1–2.5 h".into(), YOU));
        assert_eq!(with(Some(Outlook::MayFill(now + 1.9 * h)), 80.0, 0.5, None).line(), ("Ahead of the clock, may fill in 1.5 h+".into(), YOU));
        assert_eq!(with(Some(Outlook::MayFill(now + 40.0 * h)), 60.0, 0.5, None).line(), ("Ahead of the clock, may fill in 1.5 d+".into(), *DIM));
        // 95% early in the window warns.
        let l = Limit { pct: 95.0, resets_at: Some(now + WEEK_MS - 18.0 * h), stale: false };
        let x = limit_info(&l, crate::usage::forecast(&l, crate::limit_log::Which::Week, &[], now), WEEK_MS, now, "", None);
        assert!(x.line().0.contains("fill in") && x.line().1 == YOU, "{:?}", x.line());
        assert_eq!(with(Some(Outlook::TooEarly), 80.0, 0.5, None).line(), ("Ahead of the clock, too early to tell".into(), *DIM));
        let x = with(Some(Outlook::AtReset(34.6, 60.0)), 26.0, 0.74, None);
        assert_eq!(x.line(), ("Well under the clock".into(), *DIM));
        assert!(x.tip.ends_with(": 35–60% when it resets."), "{}", x.tip);
        let x = with(full, 102.0, 0.5, Some(1_000_000));
        assert_eq!((x.line(), x.pct), (("Limit reached".into(), super::super::BAD), 100));
        let x = limit_info(&Limit { pct: 0.0, resets_at: None, stale: true }, full, WEEK_MS, now, "", Some(5));
        assert!(x.ahead.is_none());
        assert_eq!((x.left.as_str(), x.reset.as_str()), ("", "just reset"));
    }
}
