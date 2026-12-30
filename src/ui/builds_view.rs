//! The PC's build queue (`buildq::queue`): the button in the sidebar's header that switches its mode, and the Builds view (what builds, the
//! threads, who waits, what ended today). Spec: `design/buildq-switch/builds.html`.
use super::*;
use crate::buildq::{Job, Queue, MODES as Q_MODES};
use crate::home_layout::HomeAction;

/// A waiting build's row the user is dragging (`buildq::key`).
struct Held(String);
/// The height of a line in the lists.
const LINE_H: f32 = 31.0;
/// The gap between the waiting rows (0 = above the first) that is nearest to `y`, `top` being where the first row starts.
fn gap(y: f32, top: f32, rows: usize) -> usize { ((y - top) / LINE_H).round().clamp(0.0, rows as f32) as usize }

/// The gap a dragged row lands in: projects with priority stay before the others, so a row stays among its own kind. `firsts` = how many of the
/// `rows` have priority (they are on top), `first` = the dragged one does.
fn own_gap(gap: usize, first: bool, firsts: usize, rows: usize) -> usize { if first { gap.min(firsts) } else { gap.clamp(firsts, rows) } }

/// The colour of each running build, on its card and its threads. (Amber is "your turn" only.)
const COLS: [Color32; 4] = [BUSY, MAYBE, OK, PEACH];

fn demo(snap: &Snapshot) -> bool { snap.sessions.first().is_some_and(|s| s.session_id.starts_with("home-")) }

/// A mode's name in the list, on the button, and what it does.
fn mode_text(q: &Queue, m: &str) -> (&'static str, &'static str, String) {
    match m {
        "here" => ("One at a time", "one at a time", "The same, also while you are away".into()),
        "away" => ("Full speed", "full speed", format!("Up to {} at once on the whole processor, also while you work", q.away_builds)),
        "ham" => ("Go ham", "going ham", format!("Up to {} at once on the whole processor, ahead of other background work. The PC can feel slower", q.ham_builds)),
        "paused" => ("Pause", "paused", "New builds wait, also yours and the board checks. Running ones finish".into()),
        _ => ("Automatic", "automatic", format!("One at a time while you use the PC, up to {} when you are away {} minutes. After {} minutes of one build a second may join", q.away_builds, q.away_min, q.long_min)),
    }
}
/// The words of "Clear done" (`done` chats) and of the Builds button that fit in `room` together. The mode goes first, then the words of
/// "Clear done"; a "▾" always stays, or nothing would be left to switch the mode with.
fn words(q: &Queue, done: usize, room: f32, width: impl Fn(&str) -> f32) -> (String, String) {
    let n = if done > 0 { format!(" · {done}") } else { String::new() };
    let mode = if q.off { "off" } else { mode_text(q, &q.mode).1 };
    let short = if q.off || q.mode != "paused" { "Builds ▾" } else { "Paused ▾" };
    let (long, clear) = (format!("Builds: {mode} ▾"), format!("Clear done{n}"));
    [(clear.clone(), long.as_str()), (clear, short), (format!("Clear{n}"), short)].into_iter().find(|(c, b)| width(c) + width(b) <= room).map_or_else(|| (format!("Clear{n}"), "▾".into()), |(c, b)| (c, b.into()))
}

/// In the sidebar's header: draws "Builds: automatic" with its list of modes (not on a PC without the queue). Gives back the words left for
/// "Clear done", and what was clicked.
pub fn head_buttons(ui: &mut egui::Ui, snap: &Snapshot, done: usize) -> (String, Option<HomeAction>) {
    let q = crate::buildq::queue(ui.ctx(), false, demo(snap));
    if !q.there { return (if done > 0 { format!("Clear done · {done}") } else { "Clear done".into() }, None); }
    let (clear, text) = words(&q, done, ui.available_width() - 68.0, |t| button_width(ui, t, true)); // (68: the header's ‹ › and the gaps)
    (clear, mode_button(ui, &q, &text))
}
/// The button in a row of its own, over a sidebar without a header (the Home page).
pub fn head_row(ui: &mut egui::Ui, snap: &Snapshot) -> Option<HomeAction> {
    let q = crate::buildq::queue(ui.ctx(), false, demo(snap));
    if !q.there { return None; }
    row(ui, 30.0, |ui| { ui.add_space(8.0); mode_button(ui, &q, &words(&q, 0, f32::MAX, |_| 0.0).1) })
}

fn mode_button(ui: &mut egui::Ui, q: &Queue, text: &str) -> Option<HomeAction> {
    let r = button(ui, text, Btn::Normal, true);
    let mut act = None;
    egui::Popup::menu(&r).id(egui::Id::new("builds_menu")).align(egui::RectAlign::BOTTOM_START).gap(6.0).show(|ui| {
        ui.set_width(320.0);
        menu_caption(ui, "RUST BUILDS ON THIS PC");
        if q.off { ui.horizontal(|ui| { ui.add_space(10.0); ui.label(RichText::new("The queue is switched off: builds don't wait").size(12.0).color(DIM)); }); }
        for m in Q_MODES {
            let (name, _, what) = mode_text(q, m);
            if mode_row(ui, name, &what, q.mode == m).clicked() { act = Some(HomeAction::BuildMode(m)); ui.close(); }
        }
        ui.separator();
        if menu_row(ui, MenuIcon::Rows, "Show queue and threads", MenuEnd::None).clicked() { act = Some(HomeAction::OpenBuilds); ui.close(); }
    });
    if !egui::Popup::is_id_open(ui.ctx(), egui::Id::new("builds_menu")) { r.on_hover_text("How many Rust builds run at once on this PC, and the queue"); }
    act
}

/// One mode in the list: a tick when it is on, its name, and what it does under it.
fn mode_row(ui: &mut egui::Ui, name: &str, what: &str, on: bool) -> egui::Response {
    let w = ui.available_width();
    let g = ui.painter().layout(what.to_string(), egui::FontId::proportional(11.5), *DIM, w - 42.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, g.size().y + 31.0), Sense::click());
    let hot = resp.hovered() || resp.has_focus();
    if hot { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let p = ui.painter();
    if on || hot { p.rect_filled(rect, 7.0, white(if on { 0.1 } else { 0.06 })); }
    let c = rect.left_top() + Vec2::new(17.0, 15.0);
    if on { p.add(egui::Shape::line(vec![c + Vec2::new(-5.0, 0.0), c + Vec2::new(-1.5, 3.5), c + Vec2::new(5.0, -4.0)], Stroke::new(1.8, *TEXT))); }
    p.text(rect.left_top() + Vec2::new(32.0, 6.0), egui::Align2::LEFT_TOP, name, egui::FontId::proportional(13.0), *TEXT);
    p.galley(rect.left_top() + Vec2::new(32.0, 24.0), g, *DIM);
    resp
}

/// The project a build's folder belongs to: the deepest one around it, else the folder's own name.
fn project_of(snap: &Snapshot, root: &str) -> String {
    use crate::buildq::norm;
    let r = norm(root);
    snap.projects.iter().filter(|p| { let q = norm(&p.path); !q.is_empty() && (r == q || r.strip_prefix(&q).is_some_and(|x| x.starts_with('\\'))) }).max_by_key(|p| p.path.len()).map_or_else(|| basename(root), |p| p.name.clone())
}
/// A project in the "Goes first" list. `within` = it goes first because its folder lies in this project's, which is on.
#[derive(Debug)]
struct First { folder: String, name: String, on: bool, within: Option<String> }
/// The projects "Goes first" lists, by name: a click must not move the rows under the pointer. Also a folder that is on and no project of the app (any more).
fn firsts(snap: &Snapshot, on: &[String]) -> Vec<First> {
    use crate::buildq::norm;
    let mut v: Vec<_> = snap.projects.iter().filter(|p| !p.path.is_empty()).map(|p| (p.path.clone(), p.name.clone())).collect();
    for f in on { if !v.iter().any(|x| norm(&x.0) == norm(f)) { v.push((f.clone(), basename(f))); } }
    v.sort_by_cached_key(|x| (x.1.to_lowercase(), norm(&x.0)));
    let name = |f: &str| v.iter().find(|x| norm(&x.0) == norm(f)).map_or_else(|| basename(f), |x| x.1.clone());
    v.iter().map(|(folder, n)| {
        let me = norm(folder);
        let own = on.iter().any(|f| norm(f) == me);
        First { folder: folder.clone(), name: n.clone(), on: own, within: on.iter().find(|f| !own && me.starts_with(&format!("{}\\", norm(f)))).map(|f| name(f)) }
    }).collect()
}
/// "Goes first: Beyond ▾", with a switch for each project. Gives back the folder that was switched, and to what.
fn first_button(ui: &mut egui::Ui, snap: &Snapshot, on: &[String]) -> Option<(String, bool)> {
    let all = firsts(snap, on);
    let names: Vec<&str> = all.iter().filter(|x| x.on).map(|x| x.name.as_str()).collect();
    let text = match names[..] { [] => "Goes first: no project ▾".into(), [a] => format!("Goes first: {} ▾", crate::util::clip(a, 30)), [a, ..] => format!("Goes first: {} and {} more ▾", crate::util::clip(a, 24), names.len() - 1) };
    let r = button(ui, &text, Btn::Normal, true);
    let (id, mut act) = (egui::Id::new("builds_first"), None);
    egui::Popup::menu(&r).id(id).align(egui::RectAlign::BOTTOM_START).gap(6.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(280.0);
        menu_caption(ui, "THEIR BUILDS GO BEFORE ALL OTHERS");
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| for x in &all {
            let r = ui.push_id(&x.folder, |ui| menu_row(ui, MenuIcon::Folder, &crate::util::clip(&x.name, 28), MenuEnd::Switch(x.on || x.within.is_some()))).inner;
            match &x.within { Some(p) => { r.on_hover_text(format!("Goes first because its folder is inside {p}'s")); } None => if r.clicked() { act = Some((x.folder.clone(), !x.on)); } }
        });
    });
    if !egui::Popup::is_id_open(ui.ctx(), id) { r.on_hover_text(format!("Waiting builds of these projects start before every other project's. A build that runs is not stopped{}", if names.len() > 1 { format!("\n{}", names.join(", ")) } else { String::new() })); }
    act
}
/// Who asked for a build, and the chat a click on it opens (one the app still knows).
fn who(snap: &Snapshot, from: &str, chat: &str) -> (String, Option<String>) {
    match from {
        "check" => ("Board check".into(), None),
        "you" => ("Your terminal".into(), None),
        _ => match snap.sessions.iter().find(|s| s.session_id == chat) { Some(s) => (if s.name.is_empty() { "(untitled chat)".into() } else { s.name.clone() }, Some(chat.into())), None => ("A chat".into(), None) },
    }
}

/// What each thread's box says: (build's number, the part), None = open, for the threads the builds may use. A build that is busy on more
/// threads than it has parts (one part on many threads, tests) has boxes without a new name.
fn boxes(run: &[Job], may: usize) -> Vec<Option<(usize, String)>> {
    let mut v: Vec<_> = run.iter().enumerate().flat_map(|(k, j)| (0..j.used).map(move |i| Some((k, j.now.get(i).or(j.now.first().filter(|_| j.now.len() == 1)).cloned().unwrap_or_default())))).collect();
    v.resize(may.max(v.len()), None);
    v
}

fn dur(ms: f64) -> String { fmt_dur((ms / 1000.0).max(0.0)) }
fn text_in(ui: &mut egui::Ui, rect: egui::Rect, text: RichText, right: bool) {
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(if right { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) }));
    c.add(egui::Label::new(text).truncate().selectable(false));
}
fn caption(ui: &mut egui::Ui, text: &str) { ui.add_space(12.0); ui.label(RichText::new(text).font(semibold(12.0)).color(DIM)); ui.add_space(4.0); }

impl Ui {
    pub(super) fn builds_view(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let q = crate::buildq::queue(ui.ctx(), true, demo(snap));
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let now = now_ms();
        self.pane_head(ui, "Builds", |_, ui| {
            if !q.full || !q.there { return; }
            ui.label(RichText::new(if q.off { "Queue off".into() } else { format!("{} running, {} waiting{}", q.run.len(), q.wait.len(), if q.mode == "paused" { " · paused" } else { "" }) }).size(12.5).color(DIM));
            let w = ui.available_size_before_wrap().x;
            if w >= 230.0 { ui.allocate_ui_with_layout(Vec2::new(w, 30.0), Layout::right_to_left(Align::Center), |ui| { ui.add_space(6.0); ui.label(RichText::new(format!("Processor {}%   {} GB memory free", q.cpu, q.mem)).size(12.5).color(DIM)); }); }
        });
        let mut open = None;
        egui::Frame::new().inner_margin(Margin::symmetric(14, 4)).show(ui, |ui| egui::ScrollArea::vertical().id_salt("builds").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
            let note = |ui: &mut egui::Ui, t: &str| { ui.label(RichText::new(t).size(13.0).color(DIM2)); };
            if !q.full { return note(ui, "Reading the queue…"); }
            if !q.there { return note(ui, "This PC has no build queue."); }
            let w = ui.available_width() - 10.0; // the scroll bar's strip
            if q.off { ui.add_space(12.0); note(ui, "The queue is switched off: builds run at once, and nobody counts them."); }
            else {
            caption(ui, "Building now");
            if q.run.is_empty() { note(ui, "Nothing is building."); }
            let per = if w >= 640.0 { 2 } else { 1 };
            let cw = (w - 10.0 * (per - 1) as f32) / per as f32;
            for (n, pair) in q.run.chunks(per).enumerate() {
                let (all, _) = ui.allocate_exact_size(Vec2::new(w, 84.0), Sense::hover());
                for (i, j) in pair.iter().enumerate() {
                    let r = egui::Rect::from_min_size(all.min + Vec2::new(i as f32 * (cw + 10.0), 0.0), Vec2::new(cw, 78.0));
                    let (name, chat) = who(snap, &j.from, &j.chat);
                    let resp = chat.as_ref().map(|_| ui.interact(r, ui.id().with(("build", j.pid)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open this chat"));
                    ui.painter().rect(r, 8.0, white(if resp.as_ref().is_some_and(|x| x.hovered()) { 0.08 } else { 0.05 }), Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
                    if resp.is_some_and(|x| x.clicked()) { open = chat; }
                    let col = COLS[(n * per + i) % COLS.len()];
                    let ran = now - j.run;
                    let part = if j.last > 0.0 && ran < j.last { Some((ran.max(0.0) / j.last) as f32) } else { None };
                    let line = |y: f32| egui::Rect::from_min_size(r.min + Vec2::new(14.0, y), Vec2::new(cw - 28.0, 22.0));
                    ui.painter().rect_filled(egui::Rect::from_center_size(r.min + Vec2::new(19.0, 20.0), Vec2::splat(9.0)), 2.5, col);
                    let l = line(9.0);
                    text_in(ui, l.with_min_x(l.min.x + 17.0).with_max_x(l.max.x - 48.0), RichText::new(&name).font(semibold(13.5)).color(TEXT), false);
                    if let Some(p) = part { text_in(ui, l, RichText::new(format!("{}%", (p * 100.0) as u32)).size(13.5).color(TEXT), true); }
                    let bar = egui::Rect::from_min_size(r.min + Vec2::new(14.0, 37.0), Vec2::new(cw - 28.0, 5.0));
                    ui.painter().rect_filled(bar, 2.5, white(0.1));
                    if let Some(p) = part { ui.painter().rect_filled(bar.with_max_x(bar.min.x + bar.width() * p), 2.5, col); }
                    let l = line(48.0);
                    let time = match part { Some(_) => format!("{} so far, about {} left", dur(ran), dur(j.last - ran)), None if j.last > 0.0 => format!("{} so far, longer than last time", dur(ran)), None => format!("{} so far", dur(ran)) };
                    let tw = (ui.painter().layout_no_wrap(time.clone(), egui::FontId::proportional(12.5), *DIM).size().x + 4.0).min(l.width());
                    text_in(ui, l, RichText::new(time).size(12.5).color(DIM), true);
                    text_in(ui, l.with_max_x((l.max.x - tw - 10.0).max(l.min.x)), RichText::new(format!("{}  ·  {}", project_of(snap, &j.root), crate::buildq::command(&j.args))).size(12.5).color(DIM), false);
                }
            }

            let used: usize = q.run.iter().map(|j| j.used).sum();
            let may = q.threads - q.kept;
            caption(ui, &format!("Threads: {used} in use, {} open{}", may.saturating_sub(used), if q.kept > 0 { format!(", {} kept free for you", q.kept) } else { String::new() }));
            let all = boxes(&q.run, may);
            let cols = if w >= 720.0 { 8 } else if w >= 380.0 { 4 } else { 2 };
            let bw = (w - 7.0 * (cols - 1) as f32) / cols as f32;
            let rows = q.threads.div_ceil(cols);
            let (area, resp) = ui.allocate_exact_size(Vec2::new(w, rows as f32 * 55.0), Sense::hover());
            resp.on_hover_text("Threads that builds keep busy, and the parts they compile. Windows moves the work between threads: how many are taken counts, not which box");
            for i in 0..q.threads {
                let r = egui::Rect::from_min_size(area.min + Vec2::new((i % cols) as f32 * (bw + 7.0), (i / cols) as f32 * 55.0), Vec2::new(bw, 48.0));
                let (a, b) = match all.get(i) {
                    Some(Some((k, part))) => {
                        ui.painter().rect_filled(r, 7.0, COLS[k % COLS.len()]);
                        ui.painter().rect_filled(r.with_min_x(r.min.x + 4.0), CornerRadius { nw: 3, sw: 3, ne: 7, se: 7 }, Color32::from_gray(26));
                        (RichText::new(who(snap, &q.run[*k].from, &q.run[*k].chat).0).size(11.5).color(DIM), RichText::new(part).size(12.0).monospace().color(TEXT))
                    }
                    Some(None) => { ui.painter().rect(r, 7.0, white(0.03), Stroke::new(1.0, LINE2), egui::StrokeKind::Inside); (RichText::new("Open").size(11.5).color(DIM2), RichText::new("")) }
                    None => { ui.painter().rect_stroke(r, 7.0, Stroke::new(1.0, LINE), egui::StrokeKind::Inside); (RichText::new("Kept free").size(11.5).color(DIM2), RichText::new("for you").size(12.0).color(DIM)) }
                };
                let l = egui::Rect::from_min_size(r.min + Vec2::new(11.0, 5.0), Vec2::new(bw - 16.0, 18.0));
                text_in(ui, l, a, false);
                text_in(ui, l.translate(Vec2::new(0.0, 19.0)), b, false);
            }

            }
            // One line per build: number or tick, who, project, command, time.
            // `grab`: a waiting build's key, its row can be dragged.
            let mut line = |ui: &mut egui::Ui, id: (&str, u64), first: (String, Color32), from: &str, chat: &str, root: &str, args: &str, end: String, tip: &str, grab: Option<String>, first_too: bool| {
                let (r, resp) = ui.allocate_exact_size(Vec2::new(w, LINE_H), Sense::hover());
                let (name, chat) = who(snap, from, chat);
                let args = crate::buildq::command(args);
                let tip = if tip.is_empty() { args.clone() } else { format!("{args}\n{tip}") };
                let resp = if grab.is_some() { ui.interact(r, ui.id().with(id), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::Grab) }
                    else if chat.is_some() { ui.interact(r, ui.id().with(id), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
                let held = grab.as_ref().is_some_and(|k| egui::DragAndDrop::payload::<Held>(ui.ctx()).is_some_and(|h| h.0 == *k));
                if held { ui.painter().rect_filled(r, 5.0, white(0.1)); } else if (chat.is_some() || grab.is_some()) && resp.hovered() { ui.painter().rect_filled(r, 5.0, white(0.05)); }
                if resp.drag_started_by(egui::PointerButton::Primary) { if let Some(k) = grab { egui::DragAndDrop::set_payload(ui.ctx(), Held(k)); } }
                ui.painter().hline(r.x_range(), r.max.y, Stroke::new(1.0, LINE));
                if resp.on_hover_text(tip).clicked() { open = chat; }
                let wide = w >= 560.0;
                let (nw, pw, ew) = if wide { (w * 0.27, 110.0, 110.0) } else { (w - 28.0 - 90.0 - 104.0, 82.0, 100.0) };
                let at = |x: f32, w: f32| egui::Rect::from_min_size(r.min + Vec2::new(x, 0.0), Vec2::new(w.max(0.0), 30.0));
                text_in(ui, at(4.0, 22.0), RichText::new(first.0).size(12.5).color(first.1), false);
                text_in(ui, at(28.0, nw), RichText::new(name).size(13.0).color(TEXT), false);
                text_in(ui, at(28.0 + nw + 8.0, pw), RichText::new(project_of(snap, root)).size(12.5).color(if first_too { *TEXT } else { *DIM }), false);
                let x = 28.0 + nw + pw + 16.0;
                if wide { text_in(ui, at(x, w - x - ew - 8.0), RichText::new(args).size(12.0).monospace().color(DIM), false); }
                text_in(ui, at(w - ew - 2.0, ew), RichText::new(end).size(12.5).color(DIM), true);
            };
            if !q.off { caption(ui, if q.wait.len() > 1 { "Waiting, next one first  ·  drag to change the order" } else { "Waiting, next one first" }); 
                if let Some((f, on)) = first_button(ui, snap, &q.first) { if !demo(snap) { self.b.set_build_first(f, on); } }
                ui.add_space(6.0);
                if q.wait.is_empty() { note(ui, "Nobody is waiting."); }
            }
            let top = ui.cursor().min;
            for (i, j) in q.wait.iter().enumerate() { line(ui, ("wait", j.pid as u64), ((i + 1).to_string(), *DIM), &j.from, &j.chat, &j.root, &j.args, dur(now - j.at), &j.why, Some(crate::buildq::key(j.pid, j.start)), j.first); }
            // A row is being dragged: a line shows where it lands; let go over the list to put it there.
            if let Some(held) = egui::DragAndDrop::payload::<Held>(ui.ctx()) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                let list = egui::Rect::from_min_size(top, Vec2::new(w, q.wait.len() as f32 * LINE_H)).expand2(Vec2::new(0.0, LINE_H));
                let key = |j: &Job| crate::buildq::key(j.pid, j.start);
                let (first, firsts) = (q.wait.iter().any(|j| j.first && key(j) == held.0), q.wait.iter().filter(|j| j.first).count());
                let at = ui.ctx().pointer_latest_pos().filter(|p| list.contains(*p)).map(|p| own_gap(gap(p.y, top.y, q.wait.len()), first, firsts, q.wait.len()));
                if let Some(g) = at { ui.painter().hline(list.x_range(), top.y + g as f32 * LINE_H, Stroke::new(2.0, *TEXT)); }
                if ui.input(|i| i.pointer.primary_released()) {
                    egui::DragAndDrop::clear_payload(ui.ctx());
                    let own = q.wait.iter().filter(|j| j.first == first).map(key).collect();
                    if let Some(v) = at.and_then(|g| crate::buildq::moved(own, &held.0, if first { g } else { g - firsts })) { if !demo(snap) { self.b.set_build_order(crate::buildq::regrouped(&q.plain, &v)); } }
                }
            }
            caption(ui, "Finished today");
            if q.past.is_empty() { note(ui, "No builds yet today."); }
            for (i, p) in q.past.iter().enumerate() {
                let (mark, end) = match p.code { 0 => (("✓".to_string(), *DIM), format!("took {}", dur(p.ran))), -1 => (("–".to_string(), *DIM), if p.ran > 0.0 { "stopped".into() } else { "gave up waiting".into() }), _ => (("✕".to_string(), BAD), format!("failed, {}", dur(p.ran))) };
                line(ui, ("past", (p.end as u64) << 6 | i as u64), mark, &p.from, &p.chat, &p.root, &p.args, end, "", None, false);
            }
            ui.add_space(12.0);
        }));
        if let Some(id) = open { self.pane_open = Some(Sel::Session(id)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boxes_name_what_each_thread_does() {
        let j = |used, now: &[&str]| Job { used, now: now.iter().map(|x| x.to_string()).collect(), ..Default::default() };
        let part = |k: usize, s: &str| Some((k, s.to_string()));
        assert_eq!(boxes(&[j(2, &["naga", "wgpu"]), j(1, &["sim"])], 5), [part(0, "naga"), part(0, "wgpu"), part(1, "sim"), None, None]);
        assert_eq!(boxes(&[j(3, &["app"])], 3), [part(0, "app"), part(0, "app"), part(0, "app")], "one part on several threads");
        assert_eq!(boxes(&[j(3, &["a", "b"])], 3), [part(0, "a"), part(0, "b"), part(0, "")]);
        assert_eq!(boxes(&[j(2, &[])], 2), [part(0, ""), part(0, "")], "tests have no parts");
    }

    #[test]
    fn the_button_shortens_in_a_narrow_sidebar() {
        let q = |mode: &str, off| Queue { mode: mode.into(), off, ..Default::default() };
        let w = |t: &str| t.chars().count() as f32;
        let is = |q: Queue, done, room, clear: &str, builds: &str| assert_eq!(words(&q, done, room, w), (clear.to_string(), builds.to_string()));
        is(q("auto", false), 5, 50.0, "Clear done · 5", "Builds: automatic ▾");
        is(q("auto", false), 5, 24.0, "Clear done · 5", "Builds ▾");
        is(q("paused", false), 12, 18.0, "Clear · 12", "Paused ▾");
        is(q("paused", true), 0, 50.0, "Clear done", "Builds: off ▾");
        is(q("auto", false), 5, 3.0, "Clear · 5", "▾");
    }

    #[test]
    fn a_drop_takes_the_nearest_gap() {
        assert_eq!([gap(100.0, 100.0, 3), gap(114.0, 100.0, 3), gap(117.0, 100.0, 3), gap(60.0, 100.0, 3), gap(400.0, 100.0, 3)], [0, 0, 1, 0, 3]);
    }

    #[test]
    fn a_dragged_row_stays_among_its_own_kind() {
        assert_eq!([own_gap(0, true, 2, 5), own_gap(4, true, 2, 5)], [0, 2]);
        assert_eq!([own_gap(0, false, 2, 5), own_gap(4, false, 2, 5), own_gap(0, false, 0, 5)], [2, 4, 0]);
    }

    #[test]
    fn the_list_of_projects_that_go_first() {
        let s = crate::home_demo::demo_snapshot();
        let mut s = s;
        let mut p = s.projects[0].clone();
        (p.path, p.name) = (r"C:\demo\clipper\tools".into(), "Tools".into());
        s.projects.push(p);
        let on = [r"c:\DEMO\clipper\".to_string(), r"C:\old\gone".into()];
        let v = firsts(&s, &on);
        assert_eq!(v.iter().filter(|x| x.on).map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Clipper", "gone"]);
        assert_eq!(v.iter().filter_map(|x| Some((x.name.as_str(), x.within.as_deref()?))).collect::<Vec<_>>(), [("Tools", "Clipper")], "a folder covers what is in it");
        assert_eq!(v.len(), s.projects.len() + 1);
        let names = |v: Vec<First>| v.into_iter().map(|x| x.name).collect::<Vec<_>>();
        assert_eq!(names(firsts(&s, &[])), names(firsts(&s, &on[..1])), "a click moves no row");
    }

    #[test]
    fn a_build_belongs_to_the_deepest_project_around_it() {
        let mut s = crate::home_demo::demo_snapshot();
        let mut p = s.projects[0].clone();
        (p.path, p.name) = (r"C:\demo\beyond\tools".into(), "Tools".into());
        s.projects.push(p);
        assert_eq!(project_of(&s, "c:/demo/beyond/tools/x"), "Tools");
        assert_eq!(project_of(&s, r"C:\demo\beyond2"), "beyond2");
        assert_eq!(project_of(&s, r"C:\demo\beyond"), "Beyond");
    }
}
