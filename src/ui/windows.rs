// Toasts and the add-project / rename-project / settings / logs windows.
use super::*;

/// How far the toasts' stack sits above the window's bottom edge: clear of a chat pane's reply box and its Send bar (`toast_bottom`: of one dragged taller too).
const TOAST_BOTTOM: f32 = 140.0;
/// The toasts' distance to the window's right edge, and the widest a toast's content gets.
const TOAST_RIGHT: f32 = 18.0;
const TOAST_W: f32 = 440.0;
/// A toast's left and right margin and its border.
const TOAST_EDGE: f32 = 27.0;

/// The Settings window's content: four theme swatches wide, and tall enough for the whole General tab.
pub(super) const SET_W: f32 = 568.0;
const SET_H: f32 = 640.0;
/// A Settings row's height (its controls are 28-34 px high).
const SET_ROW: f32 = 36.0;

/// A Settings group: a line across, then its title.
pub(super) fn set_section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, LINE));
    ui.add_space(10.0);
    ui.label(RichText::new(title).font(semibold(14.0)).color(TEXT));
    ui.add_space(2.0);
}

/// A Settings row: label left, control(s) right; `tip` shows when you point at the label. `add` runs right to left: the rightmost control first.
pub(super) fn set_row<R>(ui: &mut egui::Ui, label: impl Into<RichText>, tip: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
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
pub(super) fn set_seg(ui: &mut egui::Ui, names: [&str; 2], tips: [&str; 2], on: usize, second_ok: bool) -> Option<usize> {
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

/// The toasts in the bottom-right corner, `bottom` above the window's edge, stacked: oldest on top, newest nearest the corner
/// (mockups/home-tidy.html). (the toast whose Reopen was clicked, where the stack is).
fn toast_stack(ctx: &egui::Context, toasts: &[Toast], bottom: f32) -> (Option<usize>, egui::Rect) {
    let mut reopen = None;
    let r = egui::Area::new(egui::Id::unique("toasts")).anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-TOAST_RIGHT, -bottom)).order(egui::Order::Foreground).show(ctx, |ui| {
        // Each as wide as its text and button (a long text wraps, left of the button), and the area no wider than the widest: it takes the clicks.
        let font = egui::TextStyle::Body.resolve(ui.style());
        let widths: Vec<(f32, f32)> = toasts.iter().map(|t| {
            let text_w = ui.painter().layout(t.text.clone(), font.clone(), *TEXT, if t.reopen.is_some() { 320.0 } else { TOAST_W - 30.0 }).size().x.ceil() + 1.0;
            (29.0 + text_w + if t.reopen.is_some() { 9.0 + button_width(ui, "Reopen", false) } else { 0.0 }, text_w)
        }).collect();
        ui.set_max_width(widths.iter().map(|w| w.0).fold(0.0, f32::max) + TOAST_EDGE);
        ui.with_layout(Layout::top_down(Align::Max), |ui| {
            for (i, t) in toasts.iter().enumerate() {
                if i > 0 { ui.add_space(8.0); }
                egui::Frame::new().fill(Color32::from_rgba_unmultiplied(30, 34, 45, 245)).stroke(Stroke::new(1.0, if t.error { alpha(BAD, 0.5) } else { LINE2 }))
                    .corner_radius(CornerRadius::same(12)).inner_margin(Margin { left: 10, right: 15, top: 8, bottom: 8 })
                    .shadow(Shadow { offset: [0, 14], blur: 40, spread: 0, color: Color32::from_rgba_unmultiplied(0, 0, 0, 200) }).show(ui, |ui| {
                    ui.set_max_width(TOAST_W);
                    let (w, text_w) = widths[i];
                    // Not `horizontal`: under the right-aligned stack it would run right to left. Sized, so it never takes the whole height.
                    ui.allocate_ui_with_layout(Vec2::new(w, if t.reopen.is_some() { 36.0 } else { 20.0 }), Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 9.0;
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                        let (bg, fg, ch) = if t.error { (BAD, Color32::from_rgb(0x2a, 0, 0), "!") } else { (white(0.1), *TEXT, "i") };
                        ui.painter().circle_filled(r.center(), 10.0, bg);
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, ch, bold(11.0), fg);
                        ui.scope(|ui| { ui.set_max_width(text_w); ui.add(egui::Label::new(RichText::new(&t.text).color(TEXT)).wrap()); });
                        if t.reopen.is_some() && button(ui, "Reopen", Btn::Normal, false).on_hover_text("Start this chat again where it was").clicked() { reopen = Some(i); }
                    });
                });
            }
        });
    });
    // The area was placed by its size of the frame before.
    let (id, size) = (egui::Id::new("toasts_size"), r.response.rect.size());
    let old = ctx.data_mut(|d| { let old = d.get_temp::<Vec2>(id); d.insert_temp(id, size); old });
    if old.is_none_or(|o| (o - size).length() > 0.5) { ctx.request_repaint(); }
    (reopen, r.response.rect)
}

/// How far above the window's bottom edge (`screen`) the toasts sit. `boxes` = the message boxes on screen.
fn toast_bottom(screen: egui::Rect, boxes: &[egui::Rect]) -> f32 {
    let left = screen.right() - TOAST_RIGHT - TOAST_W - TOAST_EDGE;
    let in_the_way = boxes.iter().filter(|b| b.right() > left && screen.bottom() - b.bottom() < TOAST_BOTTOM);
    // At least one toast stays in the window above a box that fills it.
    in_the_way.map(|b| screen.bottom() - b.top() + 12.0).fold(TOAST_BOTTOM, f32::max).min((screen.height() - 90.0).max(TOAST_BOTTOM))
}

#[cfg(test)]
mod toast_tests {
    use super::*;
    fn toast(text: &str, re: bool) -> Toast { Toast { text: text.into(), error: false, at: Instant::now(), reopen: re.then(|| crate::backend::Reopen { id: "a".into(), name: "a".into(), was: None, cut: false }) } }
    /// Where the stack is in a 1200 x 800 window.
    fn rect(toasts: &[Toast]) -> egui::Rect { let ctx = context(); (0..3).map(|_| frame(&ctx, toasts).0).last().unwrap() }
    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); }
        ctx.set_fonts(fonts);
        ctx
    }
    /// One frame: where the stack is, and whether it asks for the next frame at once.
    fn frame(ctx: &egui::Context, toasts: &[Toast]) -> (egui::Rect, bool) {
        let mut out = egui::Rect::NOTHING;
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 800.0))), ..Default::default() };
        let mut fo = ctx.run_ui(input, |ui| out = toast_stack(ui.ctx(), toasts, TOAST_BOTTOM).1);
        fo.textures_delta.clear();
        (out, fo.viewport_output[&egui::ViewportId::ROOT].repaint_delay.is_zero())
    }

    /// The area is placed by its size of the frame before: when a toast comes or goes, the next frame (which puts it right) comes at once,
    /// also in an idle app. A stack that didn't change asks for nothing.
    #[test]
    fn a_stack_that_changed_size_is_put_right_at_once() {
        let ctx = context();
        let (short, long) = ([toast("Check stopped", false)], [toast("Check stopped", false), toast(&"a long message that wraps ".repeat(9), false)]);
        for toasts in [&short[..], &long[..], &short[..]] {
            let mut n = 0;
            let at = loop { let (r, again) = frame(&ctx, toasts); if !again { break r; } n += 1; assert!(n < 100, "never comes to rest"); };
            assert!((at.right() - 1182.0).abs() < 1.5 && (at.bottom() - 660.0).abs() < 1.5, "{at:?}");
        }
    }

    /// A short toast is a small box in the corner, a long one wraps at 440 px, and the Reopen button makes it only as wide as it needs.
    #[test]
    fn a_toast_is_as_wide_as_its_text() {
        let short = rect(&[toast("Check stopped", false)]);
        assert!(short.width() > 80.0 && short.width() < 200.0, "{short:?}");
        assert!((short.right() - 1182.0).abs() < 1.5 && (short.bottom() - 660.0).abs() < 1.5, "{short:?}");
        let words = "a long message that does not fit on one line ".repeat(5);
        let long = rect(&[toast(&words, false)]);
        assert!(long.width() > 400.0 && long.width() < 475.0 && long.height() > short.height() + 20.0, "{long:?}");
        let (re, re_long) = (rect(&[toast("Closed \"Map\"", true)]), rect(&[toast(&words, true)]));
        assert!(re.width() > short.width() && re.width() < 280.0 && re.right() < 1183.5, "{re:?}");
        assert!(re_long.width() < 475.0 && re_long.right() < 1183.5, "{re_long:?}");
        // Two of them: each its own width, the stack as wide as the wider one.
        assert!((rect(&[toast("Check stopped", false), toast(&words, false)]).width() - long.width()).abs() < 1.5);
    }

    /// A message box dragged tall at the window's bottom right pushes the toasts up; one elsewhere, or a low one, doesn't.
    #[test]
    fn toasts_stay_off_a_tall_message_box() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 800.0));
        let b = |x0: f32, y0: f32, x1: f32, y1: f32| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
        assert_eq!(toast_bottom(screen, &[]), TOAST_BOTTOM);
        assert_eq!(toast_bottom(screen, &[b(300.0, 690.0, 1180.0, 786.0)]), TOAST_BOTTOM);
        assert!(toast_bottom(screen, &[b(300.0, 340.0, 1180.0, 786.0)]) > 460.0);
        assert_eq!(toast_bottom(screen, &[b(300.0, 340.0, 700.0, 786.0)]), TOAST_BOTTOM, "a chat on the left");
        assert_eq!(toast_bottom(screen, &[b(300.0, 100.0, 1180.0, 390.0)]), TOAST_BOTTOM, "the upper of two panes");
    }
}

/// At most 3 toasts at a time, newest kept; one with a Reopen button goes only when all of them have one.
fn trim_toasts(v: &mut Vec<Toast>) { while v.len() > 3 { let i = v.iter().position(|t| t.reopen.is_none()).unwrap_or(0); v.remove(i); } }

#[cfg(test)]
#[test]
fn a_reopen_toast_outlives_the_plain_ones() {
    let t = |text: &str, re: bool| Toast { text: text.into(), error: false, at: std::time::Instant::now(), reopen: re.then(|| crate::backend::Reopen { id: "a".into(), name: "a".into(), was: None, cut: false }) };
    let left = |mut v: Vec<Toast>| { trim_toasts(&mut v); v.into_iter().map(|t| t.text).collect::<Vec<_>>() };
    assert_eq!(left(vec![t("closed", true), t("1", false), t("2", false), t("3", false)]), ["closed", "2", "3"]);
    assert_eq!(left(vec![t("a", true), t("b", true), t("c", true), t("d", true)]), ["b", "c", "d"]);
}

impl Ui {
    // ---------- toasts & modals ----------
    pub(super) fn toasts(&mut self, ui: &mut egui::Ui) {
        self.shown_toasts.extend(self.b.toasts.lock().unwrap().drain(..));
        self.shown_toasts.retain(|t| t.at.elapsed() < t.stays());
        trim_toasts(&mut self.shown_toasts);
        if self.shown_toasts.is_empty() { return; }
        // Toasts don't move: the next frame they need is the one that drops the oldest.
        let left = self.shown_toasts.iter().map(|t| t.stays().saturating_sub(t.at.elapsed())).min().unwrap_or_default();
        ui.ctx().request_repaint_after(left + Duration::from_millis(20));
        let bottom = toast_bottom(ui.ctx().content_rect(), &crate::look::open_boxes(ui.ctx()));
        let (reopen, _) = toast_stack(ui.ctx(), &self.shown_toasts, bottom);
        if let Some(r) = reopen.and_then(|i| self.shown_toasts.remove(i).reopen) { self.b.chat_reopen(&r); }
    }

    /// Close a chat: at once when it is idle (the toast can bring it back), after a question when that would cut its work off.
    pub(super) fn close_chat(&mut self, ctx: &egui::Context, id: &str) {
        if self.b.chat_working(id) { self.confirm_close = Some((id.to_string(), ctx.viewport_id())); } else { self.b.chat_close(id); }
    }

    /// "Close <name>?" for a working chat, in the window it was asked in (called in each; the main one stands in for a popped-out one that is gone).
    pub(super) fn confirm_close_window(&mut self, ctx: &egui::Context) {
        let Some((id, at)) = self.confirm_close.clone() else { return };
        // Its session id may have changed since the click; a chat that ended or was deleted needs no question.
        let id = if self.demo.is_some() { id } else { match self.b.running_id(&id) { Some(n) => n, None => { self.confirm_close = None; return; } } };
        let here = ctx.viewport_id();
        let gone = || !self.panes.floats().iter().any(|i| egui::ViewportId::from_hash_of(("catz_float", *i)) == at);
        if here != at && !(here == egui::ViewportId::ROOT && gone()) { return; }
        let name = self.b.snapshot.read().unwrap().sessions.iter().find(|s| s.session_id == id).map(|s| s.name.clone()).filter(|n| !n.trim().is_empty());
        let title = name.map_or("Close this chat?".to_string(), |n| format!("Close \"{}\"?", crate::util::clip(&n, 40)));
        let (mut open, mut yes, mut no) = (true, false, false);
        egui::Window::new(RichText::new(title).font(semibold(15.0))).id(egui::Id::new("confirm_close")).collapsible(false).resizable(false).open(&mut open).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
            ui.label("It is still working. Closing stops it in the middle of its turn.");
            ui.add_space(8.0);
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| { // sized, or it takes the window's whole height
                if button(ui, "Close chat", Btn::Danger, false).clicked() { yes = true; }
                if button(ui, "Keep it open", Btn::Normal, false).clicked() { no = true; }
            });
        });
        if yes { self.b.chat_close(&id); }
        if !open || yes || no { self.confirm_close = None; }
    }

    /// `--demo home-closed`: a search that finds closed chats while they are hidden, the closed toast and the question.
    pub fn demo_closed(&mut self) {
        self.prefs.hide_done = true;
        self.search = "e".into();
        self.confirm_close = Some(("home-demo".into(), egui::ViewportId::ROOT));
        for name in ["Cave noise", "A chat with a long name that needs more than one line in the toast"] {
            self.b.toasts.lock().unwrap().push(Toast { text: crate::backend::closed_text(name), error: false, at: std::time::Instant::now(), reopen: Some(crate::backend::Reopen { id: "home-demo".into(), name: name.into(), was: None, cut: false }) });
        }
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
                ui.push_id(("settings_tab", tab), |ui| match tab { 0 => self.settings_general(ui, snap), 1 => self.settings_phone(ui), _ => self.api_key_menu(ui) }); // the key's tab lives in ui/mod.rs: only that UI file may touch the key (a test checks)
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
        let (sc, mode) = (self.side_scale_now, self.home_mode);
        set_row(ui, "Text size", if mode == crate::home_layout::Mode::Tree { "The sidebar's text and rows. Also in the ••• menu, and Ctrl + mouse wheel over the sidebar." } else { TEXT_SIZE_OFF }, |ui| {
            use crate::home_layout::Dims;
            if ui.add_enabled_ui(text_size_can(sc, 1, mode), |ui| button(ui, "+", Btn::Normal, false)).inner.on_hover_text("Bigger").clicked() { self.set_side_scale = Some(text_size_step(sc, 1)); }
            ui.label(RichText::new(format!("{}%", (Dims::clamp_scale(sc) * 100.0).round() as i32)).size(13.5));
            if ui.add_enabled_ui(text_size_can(sc, -1, mode), |ui| button(ui, "−", Btn::Normal, false)).inner.on_hover_text("Smaller").clicked() { self.set_side_scale = Some(text_size_step(sc, -1)); }
        });

        set_section(ui, "Chats");
        let tips = ["What the whole chat would cost on API credit (every model, cache and advisor call at list price)", "Every token the whole chat used: input, output and cache"];
        if let Some(i) = set_row(ui, "Number beside each chat", "What the sidebar shows at the end of a chat's row", |ui| set_seg(ui, ["Cost", "Tokens"], tips, usize::from(!self.prefs.show_cost), true)) { self.prefs.show_cost = i == 0; self.prefs.save(); }
        if set_switch(ui, self.prefs.hide_done, "Hide closed chats", "Only show chats that are still open") { self.prefs.hide_done = !self.prefs.hide_done; self.prefs.save(); }
        if set_switch(ui, self.prefs.close_idle, "Close idle chats", "Ends the Claude of a chat that said it is done and has been quiet for an hour, with nothing of it still running. The chat stays in the list, and your next message picks it up where it was.") { self.prefs.close_idle = !self.prefs.close_idle; self.prefs.save(); }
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
