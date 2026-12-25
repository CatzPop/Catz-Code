// Home view, right panel: the ask box, tabs Activity / Commands / Console / Plan, "Talking with" and the reply box
// (spec: mockups/redesign-7.html). Reads the Snapshot + `home_layout::Layout`, returns `HomeAction`s; never touches the backend,
// never blocks. The rows it shows are built by pure functions (tested below); `show` only paints them.
// Drafts live in `HomeState::drafts` under "reply:<chat>", "ask:<chat>" and "plan:<project>|<area>".
#![allow(dead_code)]
use crate::backend::{Level, SessionView, Snapshot};
use crate::console::{Entry, Shell, State};
use crate::home_layout::{age_label, derive_ask, open_tip, status_of, turn_lines, Ask, AskKind, HomeAction, HomeState, Layout, Status, Tab};
use crate::look::{self, Btn};
use crate::plan::PartState;
use crate::ui::{BAD, BUSY, DIM, DIM2, OK, PANEL2, PANEL3, TEXT, YOU};
use eframe::egui::{self, Color32, RichText, Stroke};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

pub const GOLD: Color32 = Color32::from_rgb(0xe8, 0xc5, 0x6a);
/// Newest console entries shown, and output lines kept per entry.
pub const MAX_ENTRIES: usize = 12;
pub const TAIL_LINES: usize = 6;

// ---------- pure: what the panel is about
#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    None,
    Chat { id: String, project: String, area: String },
    Area { project: String, area: String },
    Project(String),
}

/// A selected project/area wins (selecting a chat clears them, see `HomeState::apply`); else the selected chat.
pub fn subject(st: &HomeState, l: &Layout) -> Subject {
    if let Some(p) = &st.sel_project {
        return match &st.sel_area { Some(a) => Subject::Area { project: p.clone(), area: a.clone() }, None => Subject::Project(p.clone()) };
    }
    match st.sel_chat.as_ref().and_then(|id| l.chat(id)) {
        Some(c) => Subject::Chat { id: c.id.clone(), project: c.project.clone(), area: c.area.clone() },
        None => Subject::None,
    }
}

impl Subject {
    /// (project, area) whose plan the Plan tab shows. A project alone has no area to plan.
    pub fn plan_key(&self) -> Option<(&str, &str)> {
        match self { Subject::Chat { project, area, .. } | Subject::Area { project, area } => Some((project, area)), _ => None }
    }
}

// ---------- pure: console tab
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone { Run, Ok, Bad, Dim }

#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleRow { pub running: bool, pub command: String, pub state: String, pub tone: Tone, pub background: bool, pub live: bool, pub tail: Vec<String> }

pub fn state_text(s: State) -> (String, Tone) {
    match s {
        State::Running => ("running".into(), Tone::Run),
        State::Exited(0) => ("exited".into(), Tone::Ok),
        State::Exited(c) => (format!("exited {c}"), Tone::Bad),
        State::Failed(Some(c)) => (format!("failed {c}"), Tone::Bad),
        State::Failed(None) => ("failed".into(), Tone::Bad),
        State::Killed => ("stopped".into(), Tone::Dim),
    }
}

pub fn tail_lines(s: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = s.lines().map(|l| l.trim_end()).collect();
    let lines: Vec<&str> = { let mut v = lines; while v.last().is_some_and(|l| l.is_empty()) { v.pop(); } v };
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.to_string()).collect()
}

/// Everything still running first (never cut), then finished ones; each group newest first, finished ones fill up to `MAX_ENTRIES`.
pub fn console_rows(entries: &[Entry]) -> Vec<ConsoleRow> {
    let running = entries.iter().rev().filter(|e| e.is_running());
    let n_run = entries.iter().filter(|e| e.is_running()).count();
    let done = entries.iter().rev().filter(|e| !e.is_running()).take(MAX_ENTRIES.saturating_sub(n_run));
    running.chain(done).map(|e| {
        let (state, tone) = state_text(e.state);
        ConsoleRow { running: e.is_running(), command: if e.command.trim().is_empty() { e.description.clone() } else { e.command.trim().to_string() }, state, tone, background: e.background, live: e.live, tail: tail_lines(&e.output_tail, TAIL_LINES) }
    }).collect()
}

// ---------- pure: commands tab (one terminal-style log)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    /// A command line; the number is how many bytes of it are the prompt.
    Cmd(usize),
    Out, Status(Tone), Gap,
    /// The idle prompt after the last command (drawn with a cursor); not there while a foreground command runs.
    Prompt,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogLine<'a> { pub kind: LogKind, pub text: Cow<'a, str> }

/// How long a finished command took ("41s", "2m 05s"); None when unknown or under a second.
pub fn took(e: &Entry) -> Option<String> {
    let ms = crate::util::parse_iso(e.ts_end.as_deref()?)? - crate::util::parse_iso(e.ts_start.as_deref()?)?;
    let s = (ms / 1000.0).round() as i64;
    (s >= 1).then(|| if s < 60 { format!("{s}s") } else { format!("{}m {:02}s", s / 60, s % 60) })
}

/// The prompt a shell shows in folder `dir`: `dir $ ` (Bash), `PS dir> ` (PowerShell).
pub fn shell_prompt(shell: Shell, dir: &str) -> String {
    match shell { Shell::Bash => format!("{dir} $ "), Shell::PowerShell => format!("PS {dir}> "), Shell::Monitor => "monitor> ".to_string(), Shell::Terminal => format!("{dir} $ ") }
}

/// A chat's commands as one terminal session in the order they ran (oldest first): prompt + command, the output kept for it, a status line,
/// a blank line; then the idle prompt. `dir` is the name the prompts show.
pub fn command_log<'a>(entries: &'a [Entry], dir: &str) -> Vec<LogLine<'a>> {
    let mut v = Vec::new();
    for e in entries {
        let prompt = shell_prompt(e.shell, dir);
        let cmd = if e.command.trim().is_empty() { e.description.trim() } else { e.command.trim() };
        if cmd.is_empty() { v.push(LogLine { kind: LogKind::Cmd(prompt.len()), text: Cow::Owned(prompt.clone()) }); }
        for (i, ln) in cmd.lines().enumerate() { let p = if i == 0 { prompt.as_str() } else { "> " }; v.push(LogLine { kind: LogKind::Cmd(p.len()), text: Cow::Owned(format!("{p}{}", ln.trim_end())) }); }
        for ln in e.output_tail.trim_end().lines() { v.push(LogLine { kind: LogKind::Out, text: Cow::Borrowed(ln.trim_end()) }); }
        let mut s = match e.state {
            State::Running if e.background => if e.live { "running in background, output is live".to_string() } else { "running in background".to_string() },
            State::Running => if e.live { "running, output is live" } else { "running, output shows when it finishes" }.to_string(),
            State::Exited(c) => format!("exit {c}"),
            State::Failed(Some(c)) => format!("failed, exit {c}"),
            State::Failed(None) => "failed".to_string(),
            State::Killed => "stopped".to_string(),
        };
        if !e.is_running() { if e.background { s.push_str(" · background"); } if let Some(t) = took(e) { s.push_str(" · "); s.push_str(&t); } }
        v.push(LogLine { kind: LogKind::Status(state_text(e.state).1), text: Cow::Owned(format!("[{s}]")) });
        v.push(LogLine { kind: LogKind::Gap, text: Cow::Borrowed("") });
    }
    if entries.iter().any(|e| e.is_running() && !e.background) { v.pop(); } else { v.push(LogLine { kind: LogKind::Prompt, text: Cow::Owned(shell_prompt(entries.last().map_or(Shell::Bash, |e| e.shell), dir)) }); }
    v
}

// ---------- pure: "Talking with"
#[derive(Clone, Debug, PartialEq)]
pub struct TalkRow { pub peer: String, pub title: String, pub budget: u32, pub max_budget: u32, pub queued: usize }

pub fn talking_rows(snap: &Snapshot, chat: &str) -> Vec<TalkRow> {
    snap.links.iter().filter(|l| l.a == chat || l.b == chat).map(|l| {
        let peer = if l.a == chat { &l.b } else { &l.a };
        let title = snap.sessions.iter().find(|s| &s.session_id == peer).map(|s| s.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "(chat gone)".into());
        TalkRow { peer: peer.clone(), title, budget: l.budget, max_budget: l.max_budget, queued: l.queued }
    }).collect()
}

// ---------- pure: plan tab
#[derive(Clone, Debug, PartialEq)]
pub struct PlanRow { pub id: u32, pub title: String, pub state: PartState, pub chat: Option<String> }

pub fn plan_rows(snap: &Snapshot, project: &str, area: &str) -> Vec<PlanRow> {
    snap.plans.parts(project, area).iter().map(|p| PlanRow { id: p.id, title: p.title.clone(), state: p.state, chat: p.chat.as_ref().and_then(|c| snap.sessions.iter().find(|s| &s.session_id == c).map(|s| s.name.clone())) }).collect()
}

pub fn can_plan_next(rows: &[PlanRow]) -> bool { rows.iter().any(|r| r.state == PartState::Todo) }

pub fn draft_key_plan(project: &str, area: &str) -> String { format!("plan:{project}|{area}") }

// ---------- pure: activity tab
/// (label, value) facts about one chat, in display order; empty values are left out.
pub fn facts(s: &SessionView, failed: bool, now_ms: f64) -> Vec<(&'static str, String)> {
    let st = status_of(s);
    let mut v = vec![("Status", if failed { "stopped early (out of tokens or an error)".to_string() } else if s.live && s.wait != crate::backend::Wait::None { s.wait.line() } else if s.wait != crate::backend::Wait::None { format!("closed, {}", s.wait.line()) } else { match st { Status::Need => "needs you", Status::Work => "working", _ => "finished" }.to_string() })];
    if s.last_ts > 0.0 { v.push(("Last activity", age_label(now_ms, s.last_ts, st.active()))); }
    if let Some(m) = s.model.as_deref().filter(|m| !m.is_empty()) { v.push(("Model", m.to_string())); }
    if s.credit { v.push(("Runs on", "API credit (billed to your API key, not your plan)".to_string())); }
    if let Some(c) = s.cost_usd { v.push(("Cost at API prices", format!("{} for the whole chat (what it would cost on API credit)", crate::util::fmt_usd(c)))); }
    if let Some(t) = s.tokens_total { v.push(("Tokens", format!("{} for the whole chat (input, output and cache)", crate::util::fmt_tokens(t)))); }
    if let Some(c) = s.context_pct { v.push(("Context", format!("{c:.0}% used"))); }
    if let Some(b) = s.branch.as_deref().filter(|b| !b.is_empty()) { v.push(("Branch", b.to_string())); }
    if s.agents_running > 0 { v.push(("Agents", format!("{} running", s.agents_running))); }
    if s.started_at > 0.0 { v.push(("Started", format!("{} ago", age_label(now_ms, s.started_at, false)))); }
    if !s.cwd.is_empty() { v.push(("Folder", if s.add_dirs.is_empty() { s.cwd.clone() } else { format!("{} + {}", s.cwd, s.add_dirs.join(", ")) })); }
    v
}

/// The chat header's dim facts line: "Project Hole › UI and sound  ·  Opus 5.6  ·  5% ctx  ·  $0.52" (`spend`: `util::chat_spend`;
/// parts that are unknown are left out).
pub fn head_facts(project: &str, area: &str, model: Option<&str>, ctx_pct: Option<f64>, spend: Option<String>) -> String {
    let place = if area.is_empty() || project.is_empty() { project.to_string() } else { format!("{project} › {area}") };
    let model = model.filter(|m| !m.is_empty()).map(crate::util::pretty_model).unwrap_or_default();
    join_facts(&[place, model, ctx_pct.map(|c| format!("{c:.0}% ctx")).unwrap_or_default(), spend.unwrap_or_default()])
}

pub fn join_facts(parts: &[String]) -> String { parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join("  ·  ") }

// ---------- the chat header (also drawn by the chat panel, `ui/chat_view.rs`; spec: mockups/home-tidy.html points 9-10)
/// One row: [grip] dot, title, state pill, the tabs; on the right the dim `facts`, ⋯ and (in a pane) ✕. A narrow pane cuts the facts
/// first, then the title; the tabs are never cut: when they don't fit beside the title they go to a second row.
/// `ctl`: drawn in a pane (can move left / right): a ✕, and the ⋯ menu also holds Pop out / Dock and Move pane left / right.
pub struct Head<'a> { pub dot: Color32, pub title: &'a str, pub state: Option<(String, Color32)>, /** `head_facts` */ pub facts: String, /** more facts for the facts' hover (branch, time, commands, files, folder) */ pub hover: String, pub ctl: Option<(bool, bool)>, /** the pane is popped out into its own window (no grip; the menu docks it) */ pub float: bool, /** the tabs' labels can be dragged out of the row */ pub grab: bool }
/// `tab`: Some(None) = "Chat" clicked, Some(Some(t)) = another tab. `ctl`: the pane's own controls (move, close, pop out, drag).
/// `tab_grab`: a tab's label is held down (the start of a possible drag; Some(None) = "Chat", which is the pane itself).
#[derive(Default)]
pub struct HeadOut { pub tab: Option<Option<Tab>>, pub ctl: crate::home::Ctl, pub tab_grab: Option<Option<Tab>> }

/// The header's and chat row's "$1.24 · Opus 4.7" or "12.4M tokens · Opus 4.7" (`util::chat_spend`), then the model (either part left out when unknown).
pub fn head_info(spend: Option<String>, model: Option<&str>) -> String {
    let mut v = Vec::new();
    if let Some(x) = spend { v.push(x); }
    if let Some(m) = model.filter(|m| !m.is_empty()) { v.push(crate::util::pretty_model(m)); }
    v.join("  ·  ")
}

fn text_w(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 { ui.painter().layout_no_wrap(text.to_string(), font, *TEXT).size().x }

/// `active`: the selected tab; None = "Chat" (the chat panel itself). `menu`: the caller's rows of the ⋯ menu (`menu_row`: Open folder,
/// Copy id, Stop chat), drawn under the pane's own rows.
pub fn chat_head(ui: &mut egui::Ui, h: &Head, active: Option<Tab>, menu: impl FnOnce(&mut egui::Ui)) -> HeadOut {
    let mut o = HeadOut::default();
    egui::Frame::new().fill(Color32::from_rgba_unmultiplied(0, 0, 0, 90)).inner_margin(egui::Margin { left: 16, right: 10, top: 6, bottom: 6 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        const SP: f32 = 6.0;
        // In the dock: the grip (and the title) drag the pane to another place.
        let grip = h.ctl.is_some() && !h.float;
        // What is never cut: grip, dot, state pill, tabs, ⋯ and ✕. What is left goes to the title, then to the facts.
        let tabs_w = std::iter::once("Chat").chain(Tab::shown().into_iter().map(Tab::label)).map(|t| text_w(ui, t, egui::FontId::proportional(13.5)) + 24.0 + 2.0).sum::<f32>() + 8.0 + SP;
        let pill_w = h.state.as_ref().map_or(0.0, |(t, _)| text_w(ui, t, look::semibold(11.5)) + 18.0 + SP);
        let fixed = if grip { 12.0 + SP } else { 0.0 } + 12.0 + SP + pill_w + 30.0 + SP + if h.ctl.is_some() { 30.0 + SP } else { 0.0 } + 4.0;
        let tw = text_w(ui, h.title, look::bold(15.0)) + 4.0;
        let all = ui.available_width();
        let one_row = all - fixed - tabs_w >= tw.min(120.0);
        let title_w = tw.min((all - fixed - if one_row { tabs_w } else { 0.0 }).max(40.0));
        look::row(ui, 30.0, |ui| {
            ui.spacing_mut().item_spacing.x = SP;
            let mut drag = grip && crate::home::drag_grip(ui);
            let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 5.0, h.dot);
            ui.scope(|ui| { ui.set_max_width(title_w); let t = egui::Label::new(RichText::new(h.title).font(look::bold(15.0)).color(TEXT)).truncate(); drag |= if grip { ui.add(t.selectable(false).sense(egui::Sense::drag())).is_pointer_button_down_on() } else { ui.add(t); false }; });
            if let Some((t, c)) = &h.state { look::pill(ui, t, *c, true); }
            if one_row { ui.add_space(8.0); ui.scope(|ui| head_tabs(ui, h, active, &mut o)); }
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if h.ctl.is_some() && head_icon(ui, true).on_hover_text("Close (Esc)").clicked() { o.ctl.close = true; }
                let r = head_icon(ui, false).on_hover_text("More: folder, copy id, stop chat");
                egui::Popup::menu(&r).show(|ui| {
                    ui.set_min_width(200.0);
                    if let Some((l, r)) = h.ctl {
                        if menu_row(ui, if h.float { "Dock back into Catz Code" } else { "Pop out into its own window" }, true) { o.ctl.pop = true; }
                        if !h.float {
                            if menu_row(ui, "Move pane left", l) { o.ctl.mv = -1; }
                            if menu_row(ui, "Move pane right", r) { o.ctl.mv = 1; }
                        }
                        ui.separator();
                    }
                    menu(ui);
                });
                // The facts take what is left and are cut from their end (the label truncates to the room it gets).
                if !h.facts.is_empty() && ui.available_width() > 60.0 {
                    ui.add_space(SP);
                    let r = ui.add(egui::Label::new(RichText::new(&h.facts).size(12.5).color(*DIM2)).truncate());
                    if h.hover.is_empty() { r.on_hover_text(&h.facts); } else { r.on_hover_text(format!("{}\n{}", h.facts, h.hover)); }
                }
            });
            o.ctl.grab = drag;
        });
        if !one_row { ui.horizontal_wrapped(|ui| head_tabs(ui, h, active, &mut o)); }
    });
    o
}

/// The header's tabs: "Chat", then `Tab::shown()`.
fn head_tabs(ui: &mut egui::Ui, h: &Head, active: Option<Tab>, o: &mut HeadOut) {
    ui.spacing_mut().item_spacing.x = 2.0;
    // In a docked pane a tab's label is also a handle: a click shows the tab here; pressed and pulled, it is dragged out and
    // becomes a pane of its own where it is dropped (nothing changes before the drop).
    let grab = h.grab;
    let sense = if grab { egui::Sense::click_and_drag() } else { egui::Sense::click() };
    let r = look::seg_item_sense(ui, "Chat", active.is_none(), None, sense).on_hover_text(if grab { "The chat itself. Drag to move this pane." } else { "The chat itself" });
    if r.clicked() && active.is_some() { o.tab = Some(None); }
    if grab && r.is_pointer_button_down_on() { o.tab_grab = Some(None); }
    for t in Tab::shown() {
        let r = look::seg_item_sense(ui, t.label(), active == Some(t), None, sense);
        let r = if grab { r.on_hover_text("Click to show it here. Drag it onto a pane to dock it there as a pane of its own, or out of the window to pop it out.") } else { r };
        if r.clicked() && active != Some(t) { o.tab = Some(Some(t)); }
        if grab && r.is_pointer_button_down_on() { o.tab_grab = Some(Some(t)); }
    }
}

/// A 30 px header button painted as a shape (glyphs render flat grey): ✕ (`close`) or ⋯.
pub fn head_icon(ui: &mut egui::Ui, close: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let hot = resp.hovered();
    if hot { ui.painter().rect_filled(rect, 7.0, look::white(0.08)); ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let (c, col) = (rect.center(), if hot { *TEXT } else { *DIM });
    if close { for d in [egui::vec2(4.5, 4.5), egui::vec2(4.5, -4.5)] { ui.painter().line_segment([c - d, c + d], Stroke::new(1.5, col)); } }
    else { for i in -1..=1 { ui.painter().circle_filled(c + egui::vec2(i as f32 * 5.0, 0.0), 1.7, col); } }
    resp
}

/// One 30 px row of the header's ⋯ menu (a row that can't be used is greyed, never hidden); true when clicked (the menu closes).
pub fn menu_row(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    // Menus are justified: a row fills the width by itself. Asking for the available width would make the menu 600 px wide.
    let c = ui.add_enabled(enabled, egui::Button::new(text).min_size(egui::vec2(0.0, 30.0))).clicked();
    if c { ui.close(); }
    c
}

/// The header of the inspector for one chat.
fn head_for_chat(ui: &mut egui::Ui, snap: &Snapshot, l: &Layout, st: &HomeState, s: &SessionView, out: &mut Vec<HomeAction>) {
    let (c, proj, area) = l.chat(&s.session_id).map(|c| (Some(c.failed), c.project_name.clone(), c.area.clone())).unwrap_or((None, String::new(), String::new()));
    let failed = c.unwrap_or(false);
    let sc = status_color(status_of(s), failed);
    let state = Some((if failed { "Stopped early".to_string() } else { s.label.clone() }, sc));
    let facts = head_facts(&proj, &area, s.model.as_deref(), s.context_pct, crate::util::chat_spend(s.cost_usd, s.tokens_total));
    let cmds = snap.console.get(&s.session_id).map_or(0, |e| e.len());
    let mut more = Vec::new();
    if let Some(b) = s.branch.as_deref().filter(|b| !b.is_empty()) { more.push(format!("branch: {b}")); }
    if cmds > 0 { more.push(format!("{cmds} cmds")); }
    if !s.cwd.is_empty() { more.push(s.cwd.clone()); }
    let head = Head { dot: sc, title: if s.name.is_empty() { "(untitled chat)" } else { &s.name }, state, facts, hover: join_facts(&more), ctl: None, float: false, grab: true };
    let (id, cwd, alive) = (s.session_id.clone(), s.cwd.clone(), s.is_our_chat && s.live);
    let mut acts = Vec::new();
    let o = chat_head(ui, &head, Some(st.tab), |ui| {
        if menu_row(ui, "Open folder", !cwd.is_empty()) { acts.push(HomeAction::OpenFolder(cwd.clone())); }
        if menu_row(ui, "Copy id", true) { ui.ctx().copy_text(id.clone()); }
        if alive && menu_row(ui, "Stop chat", true) { acts.push(HomeAction::CloseChat(id.clone())); }
    });
    out.extend(acts);
    if let Some(t) = o.tab { out.push(match t { None => HomeAction::OpenChat(s.session_id.clone()), Some(t) => HomeAction::SetTab(t) }); }
    // A tab's label held down: the start of a possible drag (dropped, the tab opens as a pane).
    if let Some(Some(tab)) = o.tab_grab { out.push(HomeAction::TearTab { chat: s.session_id.clone(), tab }); }
}

fn tone_color(t: Tone) -> Color32 { match t { Tone::Run => BUSY, Tone::Ok => OK, Tone::Bad => BAD, Tone::Dim => *DIM2 } }
fn status_color(s: Status, failed: bool) -> Color32 { if failed { return BAD; } match s { Status::Need => YOU, Status::Work => BUSY, Status::Wait => look::CYAN, Status::Done => OK, Status::Planned => *DIM2 } }

// ---------- painting
fn section(ui: &mut egui::Ui, text: &str) { ui.add_space(8.0); look::caps(ui, text, *DIM2); ui.add_space(2.0); }

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(*PANEL2).stroke(Stroke::new(1.0, look::white(0.06))).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| { ui.set_width(ui.available_width()); add(ui); });
}

/// Draw the panel; returns what the user did this frame (state-only actions are NOT applied here, the caller runs `HomeState::apply`).
pub fn show(ui: &mut egui::Ui, snap: &Snapshot, asks: &HashMap<String, Ask>, st: &mut HomeState, l: &Layout, now_ms: f64) -> Vec<HomeAction> { body(ui, snap, asks, st, l, now_ms, true) }

/// One tab of one chat as a pane of its own (docked or popped out, `Sel::Tab`): the tab's body with that chat as the subject and
/// no tab row (the pane has its own header). The inspector's own selection and tab are left as they are.
pub fn show_tab(ui: &mut egui::Ui, snap: &Snapshot, asks: &HashMap<String, Ask>, st: &mut HomeState, l: &Layout, chat: &str, tab: Tab, now_ms: f64) -> Vec<HomeAction> {
    if l.chat(chat).is_none() {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| { ui.label(RichText::new(if snap.sessions.iter().any(|s| s.session_id == chat) { "This chat is hidden by the search or a filter." } else { "This chat is gone." }).color(DIM)); });
        return vec![];
    }
    let saved = (st.sel_chat.replace(chat.to_string()), st.sel_project.take(), st.sel_area.take(), std::mem::replace(&mut st.tab, tab));
    let out = body(ui, snap, asks, st, l, now_ms, false);
    (st.sel_chat, st.sel_project, st.sel_area, st.tab) = saved;
    out
}

fn body(ui: &mut egui::Ui, snap: &Snapshot, asks: &HashMap<String, Ask>, st: &mut HomeState, l: &Layout, now_ms: f64, head: bool) -> Vec<HomeAction> {
    let mut out = Vec::new();
    let sub = subject(st, l);
    // Tabs in a bar across the top, the same bar the chat panel has (`ui.rs` `game_panel`). A chat's tabs start with "Chat": opens it.
    if !head {} else if let Subject::Chat { id, .. } = &sub {
        if let Some(s) = snap.sessions.iter().find(|s| &s.session_id == id) { head_for_chat(ui, snap, l, st, s, &mut out); }
    } else if sub != Subject::None {
        egui::Frame::new().fill(Color32::from_rgba_unmultiplied(0, 0, 0, 90)).inner_margin(egui::Margin { left: 16, right: 10, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                for t in Tab::shown() { if look::seg_item(ui, t.label(), st.tab == t, None).clicked() { out.push(HomeAction::SetTab(t)); } }
            });
        });
    }
    // The terminal fills the rest of the panel and scrolls itself (no panel scrollbar around it).
    if st.tab == Tab::Terminal {
        let project = match &sub { Subject::Chat { project, .. } | Subject::Area { project, .. } | Subject::Project(project) => Some(project.clone()), Subject::None => None };
        if let Some(project) = project {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| { out.extend(crate::ui::terminal_view::show(ui, &mut st.terms, &project, &project_name(snap, &project))); });
            return out;
        }
    }
    // A chat's code changes fill the rest of the panel; the file list and the diff scroll themselves.
    if st.tab == Tab::Code { if let Subject::Chat { id, .. } = &sub {
        let cwd = snap.sessions.iter().find(|s| &s.session_id == id).map(|s| s.cwd.clone()).unwrap_or_default();
        let live = st.code_live.clone();
        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(s) = snap.sessions.iter().find(|s| &s.session_id == id) { if status_of(s) == Status::Need { ask_box(ui, s, asks, st, &mut out); ui.add_space(8.0); } }
            crate::ui::code_view::show(ui, snap, &mut st.code, id, &cwd, live.get(id));
        });
        return out;
    } }
    // The Water tab: the tank fills the rest of the panel; a chat's ask box stays above it. A project or area shows every project's tank.
    if st.tab == Tab::Water && sub != Subject::None {
        let any_working = snap.sessions.iter().any(|s| status_of(s) == Status::Work);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let chat = if let Subject::Chat { id, .. } = &sub { Some(id.as_str()) } else { None };
            let s = chat.and_then(|id| snap.sessions.iter().find(|s| s.session_id == id));
            if let Some(s) = s { if status_of(s) == Status::Need { ask_box(ui, s, asks, st, &mut out); ui.add_space(8.0); } }
            crate::ui::water::show(ui, &mut st.water, chat.map(|id| (id, s.is_some_and(|s| status_of(s) == Status::Work))), any_working);
        });
        return out;
    }
    // A chat's command log also fills the rest of the panel and scrolls itself; the ask box stays above it.
    if st.tab == Tab::Commands { if let Subject::Chat { id, .. } = &sub {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(s) = snap.sessions.iter().find(|s| &s.session_id == id) { if status_of(s) == Status::Need { ask_box(ui, s, asks, st, &mut out); ui.add_space(8.0); } }
            let (title, dir) = l.chat(id).map(|c| (if c.title.is_empty() { "(untitled chat)".to_string() } else { c.title.clone() }, c.project_name.clone())).unwrap_or_default();
            // A chat that runs its commands in its own terminal shows that terminal (live, typing allowed); the others show the parsed log.
            if !crate::ui::terminal_view::show_chat(ui, &mut st.terms, id, &title) { tab_commands(ui, snap, id, &title, &dir); }
        });
        return out;
    } }
    egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
    egui::ScrollArea::vertical().id_salt("home-inspector").auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width());
        match &sub {
            Subject::None => { ui.label(RichText::new("Pick a chat, area or project to see what it is doing.").color(DIM)); }
            Subject::Project(p) => header_project(ui, snap, p),
            Subject::Area { project, area } => header_area(ui, snap, l, project, area),
            Subject::Chat { id, .. } => { if let Some(s) = snap.sessions.iter().find(|s| &s.session_id == id) { ask_box(ui, s, asks, st, &mut out); } }
        }
        if sub != Subject::None {
            ui.add_space(8.0);
            match st.tab {
                Tab::Activity => tab_activity(ui, snap, st, l, &sub, now_ms, &mut out),
                Tab::Commands => { ui.label(RichText::new("The command log shows one chat's shell commands in the order they ran. Pick a chat.").color(DIM)); } // a chat's log is drawn above, full height
                Tab::Console => tab_console(ui, snap, &sub),
                Tab::Code => { ui.label(RichText::new("The Code tab shows what one chat wrote and changed, file by file. Pick a chat.").color(DIM)); } // a chat's is drawn above, full height
                Tab::Plan => tab_plan(ui, snap, st, &sub, &mut out),
                Tab::Terminal => {} // drawn above, full height
                Tab::Water => {} // drawn above, full height
            }
        }
        if let Subject::Chat { id, .. } = &sub {
            talking_with(ui, snap, id, &mut out);
            reply_box(ui, st, l, id, &mut out);
        }
    });
    });
    out
}

// ---------- the Home page: nothing is open (spec: mockups/ui-clean.html #home, notes 1-4)
/// Something to do from the Home page. The caller runs it on the backend; `page` also gets back, as `pressed`, the ones clicked in the last seconds.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PageAct {
    Open(String),
    /// Go on with a chat that stopped early.
    Continue(String),
    /// (project path, step id)
    Start(String, u32),
    Push(String),
    OpenGit(String),
}

impl PageAct {
    pub fn label(&self) -> &'static str { match self { PageAct::Open(_) => "Open", PageAct::Continue(_) => "Continue", PageAct::Start(..) => "Start", PageAct::Push(_) => "Push", PageAct::OpenGit(_) => "Open Git" } }
    /// A second click would do it twice: the button is grey while this is in `pressed`. Opening something again does no harm.
    pub fn once(&self) -> bool { matches!(self, PageAct::Continue(_) | PageAct::Start(..) | PageAct::Push(_)) }
}

/// A chat that is working, or waits on something else: `text` = what it does or waits on.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveRow { pub chat: String, pub title: String, pub project: String, pub text: String, pub age: String }
/// Two lines and a button; `open` = what a click on the row itself does.
#[derive(Clone, Debug, PartialEq)]
pub struct ActRow { pub dot: Option<Color32>, pub title: String, pub sub: String, pub button: PageAct, pub open: Option<PageAct> }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HomePage { /** chats that need you (`turn_lines`), what for in their own words */ pub need: Vec<ActRow>, pub work: Vec<LiveRow>, pub wait: Vec<LiveRow>, pub pick: Vec<ActRow>, pub ready: Vec<ActRow>, pub git: Vec<ActRow> }

fn chat_title(s: &SessionView) -> String { if s.name.is_empty() { "(untitled chat)".into() } else { s.name.clone() } }
fn one_line(t: &str) -> String { t.split_whitespace().collect::<Vec<_>>().join(" ") }
/// "3s", then `age_label`; "" when the time isn't known.
fn age_secs(now_ms: f64, ts_ms: f64) -> String {
    let s = (now_ms - ts_ms) / 1000.0;
    if ts_ms <= 0.0 { String::new() } else if (1.0..60.0).contains(&s) { format!("{}s", s as u32) } else { age_label(now_ms, ts_ms, false) }
}

/// What the Home page lists. Working and waiting chats are sorted by when they started, not by their last activity: that changes
/// every second, and a row would move away under the pointer.
pub fn home_page(snap: &Snapshot, asks: &HashMap<String, Ask>, unseen: &HashSet<String>, closed_boards: &HashSet<String>, now_ms: f64) -> HomePage {
    let mut h = HomePage::default();
    // The words come before the project: a narrow row cuts the end.
    h.need = turn_lines(snap, asks).into_iter().map(|t| {
        let open = PageAct::Open(t.chat);
        let sub = [t.reason, t.words, t.project_name].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        ActRow { dot: Some(YOU), title: if t.title.is_empty() { "(untitled chat)".into() } else { t.title }, sub, button: open.clone(), open: Some(open) }
    }).collect();
    let proj = |s: &SessionView| crate::backend::project_key(&snap.projects, &s.cwd).map(|k| project_name(snap, &k)).unwrap_or_else(|| project_name(snap, &s.cwd));
    let mut live: Vec<&SessionView> = snap.sessions.iter().filter(|s| matches!(status_of(s), Status::Work | Status::Wait)).collect();
    live.sort_by(|a, b| b.started_at.total_cmp(&a.started_at).then_with(|| a.session_id.cmp(&b.session_id)));
    for s in live {
        let row = |text: String| LiveRow { chat: s.session_id.clone(), title: chat_title(s), project: proj(s), text: one_line(&text), age: age_secs(now_ms, s.last_ts) };
        match &s.wait {
            crate::backend::Wait::On(w) if status_of(s) == Status::Wait => h.wait.push(row(if w.is_empty() { "something else".into() } else { w.clone() })),
            _ => h.work.push(row(snap.last_action.get(&s.session_id).or(s.last_activity.as_ref()).cloned().unwrap_or_default())),
        }
    }
    // Stopped early first, then finished and not looked at; the newest on top in both.
    let failed = |s: &SessionView| s.level == Level::Failed || snap.stopped_early.contains(&s.session_id);
    let mut pick: Vec<&SessionView> = snap.sessions.iter().filter(|s| match status_of(s) { Status::Work | Status::Wait => false, st => failed(s) || (st == Status::Done && unseen.contains(&s.session_id)) }).collect();
    pick.sort_by(|a, b| failed(b).cmp(&failed(a)).then_with(|| b.last_ts.total_cmp(&a.last_ts)).then_with(|| a.session_id.cmp(&b.session_id)));
    for s in pick {
        let (id, bad) = (s.session_id.clone(), failed(s));
        let why = if bad {
            // A closed chat's label only says "Closed": what stopped it is in its last line.
            let act = s.last_activity.clone().unwrap_or_default();
            let why = if s.level == Level::Failed && !s.label.is_empty() { s.label.clone() } else { act };
            if why.trim().is_empty() { "stopped early".into() } else { one_line(&why) }
        } else {
            let open = !s.live && s.wait != crate::backend::Wait::None; // closed while it still waited
            let age = match age_label(now_ms, s.last_ts, false).as_str() { "now" => "just now".into(), a => format!("{a} ago") };
            if open { format!("closed {age}, {}", s.wait.line()) } else { format!("finished {age}") }
        };
        // A session that runs somewhere else (a terminal) takes no message from here.
        let button = if bad && (s.is_our_chat || !s.live) { PageAct::Continue(id.clone()) } else { PageAct::Open(id.clone()) };
        h.pick.push(ActRow { dot: Some(if bad { BAD } else { OK }), title: chat_title(s), sub: format!("{} · {why}", proj(s)), button, open: Some(PageAct::Open(id)) });
    }
    for p in snap.projects.iter().filter(|p| !closed_boards.contains(&p.path)) {
        let (Some(b), Some(tasks)) = (snap.boards.get(&p.path), snap.board_tasks.get(&p.path)) else { continue };
        if !b.errors.is_empty() { continue; }
        let held = snap.board_auto.held.get(&p.path);
        for s in b.steps.iter().filter(|s| tasks.get(&s.id).is_some_and(|t| t.state == crate::board::TaskState::Ready) && !held.is_some_and(|h| h.contains(&s.id))) {
            h.ready.push(ActRow { dot: None, title: format!("{}  {}", b.step_ref(s.id), s.title), sub: p.name.clone(), button: PageAct::Start(p.path.clone(), s.id), open: None });
        }
    }
    for p in &snap.projects {
        let Some(g) = snap.git.get(&p.path) else { continue };
        let Some(sub) = git_say(g) else { continue };
        let git = PageAct::OpenGit(p.path.clone());
        h.git.push(ActRow { dot: None, title: p.name.clone(), sub, button: if can_push(g) { PageAct::Push(p.path.clone()) } else { git.clone() }, open: Some(git) });
    }
    h
}

/// Work that is only on this PC: "17 files not committed, 2 commits to push", "branch x has no remote", "branch x is not on the remote"; None = nothing.
fn git_say(g: &crate::git::Status) -> Option<String> {
    if g.ask { return None; } // (nothing is known)
    let n = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let mut v = vec![];
    if g.changed() > 0 { v.push(format!("{} not committed", n(g.changed(), "file"))); }
    if !g.upstream { if !matches!(g.branch.as_str(), "" | "detached") { v.push(format!("branch {} has no remote", g.branch)); } }
    else if g.gone { v.push(format!("branch {} is not on the remote", g.branch)); }
    else if g.diverged() { v.push("both sides have new commits".into()); } else if g.ahead > 0 { v.push(format!("{} to push", n(g.ahead as usize, "commit"))); }
    (!v.is_empty()).then(|| v.join(", "))
}
/// A plain push is all it takes; anything else is sorted out in the Git view.
fn can_push(g: &crate::git::Status) -> bool { g.upstream && g.ahead > 0 && g.behind == 0 && g.files.is_empty() }

/// A section longer than this ends in "Show all" ("Working now" always shows every chat).
const PAGE_ROWS: usize = 8;
const SHORTCUTS: [(&str, &str); 4] = [("Ctrl+N", "new chat"), ("/", "search"), ("J K", "next, previous chat"), ("Esc", "back")];
/// The Home page sits side by side in two columns from this pane width on.
fn two_cols(w: f32) -> bool { w >= 700.0 }

/// Draw the Home page over the whole pane (it brings its own padding); returns what was clicked. `pressed`: the acts clicked in the last
/// seconds, whose buttons are grey if a second click would do it twice. `demo`: the search looks at the snapshot only.
pub fn page(ui: &mut egui::Ui, snap: &Snapshot, asks: &HashMap<String, Ask>, st: &mut HomeState, closed_boards: &HashSet<String>, pressed: &HashSet<PageAct>, demo: bool, now_ms: f64) -> Vec<PageAct> {
    let h = home_page(snap, asks, &st.unseen, closed_boards, now_ms);
    let mut out = vec![];
    let two = two_cols(ui.available_width());
    egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let foot = 26.0;
        let list_h = (ui.available_height() - foot).max(60.0);
        egui::ScrollArea::vertical().id_salt("home-page").auto_shrink([false, false]).max_height(list_h).show(ui, |ui| {
            let (at, w) = (ui.available_rect_before_wrap(), ui.available_width());
            // Fixed ids: the rows and the search box stay the same widgets when the pane goes from one column to two.
            let col = |ui: &mut egui::Ui, id: &str, x: f32, y: f32, w: f32, add: &mut dyn FnMut(&mut egui::Ui)| -> f32 {
                let r = egui::Rect::from_min_max(egui::pos2(x, y), egui::pos2(x + w, at.bottom().max(y)));
                let mut c = ui.new_child(egui::UiBuilder::new().scope_id(egui::Id::unique(("home-col", id))).max_rect(r).layout(egui::Layout::top_down(egui::Align::Min)));
                c.set_width(w);
                add(&mut c);
                let used = c.min_rect();
                ui.advance_cursor_after_rect(used);
                used.bottom()
            };
            let gap = 30.0;
            let left_w = if two { ((w - gap) * 0.56).floor() } else { w };
            let bottom = col(ui, "left", at.left(), at.top(), left_w, &mut |ui| page_left(ui, snap, st, &h, pressed, demo, &mut out));
            let (x, y, w) = if two { (at.left() + left_w + gap, at.top(), w - left_w - gap) } else { (at.left(), bottom + 14.0, w) };
            col(ui, "right", x, y, w, &mut |ui| {
                let mut first = true;
                for (cap, rows) in [("Pick up", &h.pick), ("Ready to start", &h.ready), ("Not on GitHub", &h.git)] {
                    if rows.is_empty() { continue; }
                    if !std::mem::take(&mut first) { ui.add_space(14.0); }
                    page_cap(ui, cap, "");
                    for r in &rows[..shown_rows(ui, cap, rows.len())] { act_row(ui, cap, r, pressed, &mut out); }
                    show_all(ui, cap, rows.len());
                }
            });
        });
        // The shortcuts, as many as fit on the line.
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), foot), egui::Sense::hover());
        let mut x = r.left() + 10.0;
        for (key, what) in SHORTCUTS {
            let g = ui.painter().layout_no_wrap(format!("{key} {what}"), egui::FontId::proportional(12.5), *DIM2);
            if x + g.size().x > r.right() { break; }
            let w = g.size().x;
            ui.painter().galley(egui::pos2(x, r.bottom() - g.size().y), g, *DIM2);
            x += w + 18.0;
        }
    });
    out
}

fn page_left(ui: &mut egui::Ui, snap: &Snapshot, st: &mut HomeState, h: &HomePage, pressed: &HashSet<PageAct>, demo: bool, out: &mut Vec<PageAct>) {
    let chats = |n: usize| format!("{n} chat{}", if n == 1 { "" } else { "s" });
    if !h.need.is_empty() {
        let cap = "Your turn";
        page_cap(ui, cap, &chats(h.need.len()));
        for r in &h.need[..shown_rows(ui, cap, h.need.len())] { act_row(ui, cap, r, pressed, out); }
        show_all(ui, cap, h.need.len());
        ui.add_space(14.0);
    }
    page_cap(ui, "Working now", &if h.work.is_empty() { String::new() } else { chats(h.work.len()) });
    if h.work.is_empty() {
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
        let g = fit(ui, "No chat is working right now.", egui::FontId::proportional(13.0), *DIM, r.width() - 20.0);
        ui.painter().galley(egui::pos2(r.left() + 10.0, r.center().y - g.size().y / 2.0), g, *DIM);
    }
    for r in &h.work { live_row(ui, "Working now", r, false, out); }
    if !h.wait.is_empty() {
        let cap = "Waiting on something else";
        ui.add_space(14.0);
        page_cap(ui, cap, &chats(h.wait.len()));
        for r in &h.wait[..shown_rows(ui, cap, h.wait.len())] { live_row(ui, cap, r, true, out); }
        show_all(ui, cap, h.wait.len());
    }
    ui.add_space(22.0);
    egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 0)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        if let Some(chat) = search_box(ui, snap, st, demo) { out.push(PageAct::Open(chat)); }
    });
}

/// A section's name and, dim, how many there are.
fn page_cap(ui: &mut egui::Ui, text: &str, sub: &str) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::hover());
    let g = fit(ui, text, look::semibold(14.0), *TEXT, r.width() - 20.0);
    let (x, w) = (r.left() + 10.0, g.size().x);
    ui.painter().galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, *TEXT);
    let left = r.right() - 10.0 - (x + w + 8.0);
    if sub.is_empty() || left < 40.0 { return; }
    let g = fit(ui, sub, egui::FontId::proportional(13.0), *DIM, left);
    ui.painter().galley(egui::pos2(x + w + 8.0, r.center().y - g.size().y / 2.0), g, *DIM);
}

fn all_id(sec: &str) -> egui::Id { egui::Id::unique(("home-show-all", sec)) }
/// How many of a section's `n` rows are listed.
fn shown_rows(ui: &egui::Ui, sec: &str, n: usize) -> usize { if ui.data(|d| d.get_temp::<bool>(all_id(sec)).unwrap_or(false)) { n } else { n.min(PAGE_ROWS) } }
/// "Show all 12" / "Show fewer" under a long section.
fn show_all(ui: &mut egui::Ui, sec: &str, n: usize) {
    if n <= PAGE_ROWS { return; }
    let all = shown_rows(ui, sec, n) == n;
    let (_, r) = ui.allocate_space(egui::vec2(ui.available_width(), 30.0));
    let resp = ui.interact(r, all_id(sec).with("row"), egui::Sense::click());
    let col = row_ground(ui, r, &resp, true);
    let g = fit(ui, &if all { "Show fewer".to_string() } else { format!("Show all {n}") }, egui::FontId::proportional(13.0), col, r.width() - 40.0);
    ui.painter().galley(egui::pos2(r.left() + 30.0, r.center().y - g.size().y / 2.0), g, col);
    if resp.clicked() { ui.data_mut(|d| d.insert_temp(all_id(sec), !all)); }
}

/// The hover fill of a row that can be clicked; returns the ink for a dim text on it.
fn row_ground(ui: &egui::Ui, r: egui::Rect, resp: &egui::Response, click: bool) -> Color32 {
    if !click || !(resp.hovered() || resp.has_focus()) { return *DIM; }
    ui.painter().rect_filled(r, 7.0, look::white(0.05));
    if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    *TEXT
}

/// One line, cut with "…" to `w`.
fn fit(ui: &egui::Ui, t: &str, font: egui::FontId, c: Color32, w: f32) -> std::sync::Arc<egui::Galley> {
    let mut j = egui::text::LayoutJob::single_section(t.to_string(), egui::TextFormat { font_id: font, color: c, ..Default::default() });
    j.wrap = egui::text::TextWrapping { max_width: w.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.fonts_mut(|f| f.layout_job(j))
}

/// 34 px: dot, title, project (left out when narrow), what it does or waits on, age. A click opens the chat.
fn live_row(ui: &mut egui::Ui, sec: &str, row: &LiveRow, wait: bool, out: &mut Vec<PageAct>) {
    let (_, r) = ui.allocate_space(egui::vec2(ui.available_width(), 34.0));
    let resp = ui.interact(r, egui::Id::unique(("home-row", sec, &row.chat)), egui::Sense::click());
    if resp.clicked() { out.push(PageAct::Open(row.chat.clone())); }
    if !ui.is_rect_visible(r) { return; }
    row_ground(ui, r, &resp, true);
    ui.painter().circle_filled(egui::pos2(r.left() + 15.0, r.center().y), 5.0, if wait { look::CYAN } else { BUSY });
    let small = egui::FontId::proportional(13.0);
    let put = |x: f32, g: std::sync::Arc<egui::Galley>| -> bool { let cut = g.elided; ui.painter().galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, *DIM); cut };
    let age = fit(ui, &row.age, egui::FontId::proportional(12.5), *DIM2, 40.0);
    put(r.right() - 10.0 - age.size().x, age);
    // The columns have the same width in every row, whatever the texts are.
    let (x, wide) = (r.left() + 30.0, r.width() >= 480.0);
    let w = r.right() - 10.0 - 40.0 - x;
    let title_w = w * if wide { 0.28 } else { 0.45 };
    let mut cut = put(x, fit(ui, &row.title, egui::FontId::proportional(14.0), *TEXT, title_w)) | !wide;
    let mut tx = x + title_w + 10.0;
    if wide {
        let proj_w = w * 0.18;
        cut |= put(tx, fit(ui, &row.project, small.clone(), *DIM, proj_w));
        tx += proj_w + 10.0;
    }
    let (font, ink) = if wait { (small, look::CYAN) } else { (egui::FontId::monospace(12.5), *DIM) };
    cut |= put(tx, fit(ui, &row.text, font, ink, x + w - tx));
    if cut { resp.on_hover_text([&row.title, &row.project, &row.text].into_iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join("\n")); }
}

/// 46 px: dot, title over a dim line, and the button with the next step. A click beside the button does the row's `open`.
fn act_row(ui: &mut egui::Ui, sec: &str, row: &ActRow, pressed: &HashSet<PageAct>, out: &mut Vec<PageAct>) {
    let (_, r) = ui.allocate_space(egui::vec2(ui.available_width(), 46.0));
    let resp = ui.interact(r, egui::Id::unique(("home-row", sec, row.open.as_ref().unwrap_or(&row.button))), if row.open.is_some() { egui::Sense::click() } else { egui::Sense::hover() });
    if resp.clicked() { out.extend(row.open.clone()); }
    row_ground(ui, r, &resp, row.open.is_some());
    // After the row, so it gets the click. Its id is the act itself: when the list moves, or "Open Git" turns into "Push", between press and release, nothing runs.
    let area = egui::Rect::from_min_max(r.min, egui::pos2(r.right() - 10.0, r.bottom()));
    let mut b = ui.new_child(egui::UiBuilder::new().scope_id(egui::Id::unique(("home-btn", sec, &row.button))).max_rect(area).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let off = row.button.once() && pressed.contains(&row.button);
    if off { b.disable(); }
    let btn = look::button(&mut b, row.button.label(), Btn::Normal, false);
    // egui lets a click on a disabled widget through to what is under it: this keeps it from the row.
    if off { ui.interact(btn.rect, egui::Id::unique(("home-btn-off", sec, &row.button)), egui::Sense::click()); }
    if btn.clicked() { out.push(row.button.clone()); }
    if !ui.is_rect_visible(r) { return; }
    ui.painter().circle_filled(egui::pos2(r.left() + 15.0, r.center().y), 5.0, row.dot.unwrap_or(*DIM2));
    let x = r.left() + 30.0;
    let w = btn.rect.left() - 10.0 - x;
    let (t, s) = (fit(ui, &row.title, egui::FontId::proportional(14.0), *TEXT, w), fit(ui, &row.sub, egui::FontId::proportional(12.5), *DIM, w));
    let cut = t.elided || s.elided;
    let y = r.center().y - (t.size().y + s.size().y) / 2.0;
    let mid = y + t.size().y;
    ui.painter().galley(egui::pos2(x, y), t, *TEXT);
    ui.painter().galley(egui::pos2(x, mid), s, *DIM);
    if cut { resp.on_hover_text(format!("{}\n{}", row.title, row.sub)); }
}

fn title_line(ui: &mut egui::Ui, title: &str, sub: &str, dot: Color32) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 4.5, dot);
        ui.label(RichText::new(title).font(look::bold(16.0)).color(TEXT));
    });
    if !sub.is_empty() { ui.label(RichText::new(sub).size(12.0).color(DIM)); }
}

fn header_area(ui: &mut egui::Ui, snap: &Snapshot, l: &Layout, project: &str, area: &str) {
    let name = project_name(snap, project);
    let n = l.chats.iter().filter(|c| c.project == project && c.area == area).count();
    title_line(ui, if area.is_empty() { "Unfiled" } else { area }, &format!("{name} · {n} chat{}", if n == 1 { "" } else { "s" }), GOLD);
}

fn header_project(ui: &mut egui::Ui, snap: &Snapshot, project: &str) { title_line(ui, &project_name(snap, project), "project", GOLD); }

fn project_name(snap: &Snapshot, path: &str) -> String { snap.projects.iter().find(|p| p.path == path).map(|p| p.name.clone()).unwrap_or_else(|| path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()) }

/// The box's amber caption.
fn ask_cap(s: &SessionView, ask: &Ask) -> &'static str { if ask.kind == AskKind::Permission { "NEEDS YOUR OK" } else if matches!(s.wait, crate::backend::Wait::Decision(_)) { "NEEDS A DECISION" } else { "ASKS YOU" } }

/// The frame of the ask box with what the chat needs in its own words; `add` = its buttons.
fn ask_frame(ui: &mut egui::Ui, s: &SessionView, ask: &Ask, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(look::alpha(YOU, 0.08)).stroke(Stroke::new(1.0, look::alpha(YOU, 0.45))).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| { ui.label(RichText::new(ask_cap(s, ask)).font(look::bold(10.5)).color(YOU)); ui.label(RichText::new(&ask.text).font(look::semibold(13.5)).color(TEXT)); });
        if let Some(code) = &ask.code { ui.add_space(3.0); ui.label(RichText::new(crate::util::ask_row(code).0).monospace().size(12.0).color(DIM)); }
        add(ui);
    });
}

/// What the Chat tab says above its reply box; None = nothing. Not while the chat works, not for one that stopped early (its error says so),
/// not when the words aren't known, and not while a request is `pending` (or about to show: the feed loads a moment after the chat is opened): its own card asks there.
pub fn chat_ask(s: &SessionView, asks: &HashMap<String, Ask>, stopped: bool, pending: bool, busy: bool) -> Option<Ask> {
    if status_of(s) != Status::Need || s.level == Level::Failed || stopped || pending || busy { return None; }
    Some(asks.get(&s.session_id).cloned().unwrap_or_else(|| derive_ask(s))).filter(|a| a.request_id.is_none() && (a.kind == AskKind::Permission || !a.words().is_empty()))
}
/// The ask box on the Chat tab: the words alone, the reply box right under it takes the answer.
pub fn chat_ask_box(ui: &mut egui::Ui, s: &SessionView, ask: &Ask) { ask_frame(ui, s, ask, |_| {}); ui.add_space(8.0); }

fn ask_box(ui: &mut egui::Ui, s: &SessionView, asks: &HashMap<String, Ask>, st: &mut HomeState, out: &mut Vec<HomeAction>) {
    if status_of(s) != Status::Need { return; }
    let ask = asks.get(&s.session_id).cloned().unwrap_or_else(|| derive_ask(s));
    let id = s.session_id.clone();
    ui.add_space(8.0);
    ask_frame(ui, s, &ask, |ui| {
        ui.add_space(5.0);
        match ask.kind {
            AskKind::Permission => { ui.horizontal(|ui| {
                // A request cut short above, or one we can't answer: read it in the chat first.
                if !ask.can_allow() { if look::button(ui, "Open", Btn::Primary, true).on_hover_text(open_tip(&ask.request_id)).clicked() { out.push(HomeAction::OpenChat(id.clone())); } }
                else if look::button(ui, "Allow", Btn::Primary, true).clicked() { out.push(HomeAction::Allow { chat: id.clone(), request_id: ask.request_id.clone() }); }
                if ask.request_id.is_some() && look::button(ui, "Deny", Btn::Normal, true).clicked() { out.push(HomeAction::Deny { chat: id.clone(), request_id: ask.request_id.clone() }); }
            }); }
            AskKind::Question => {
                // Only the answer field and its button (the saved prompts are the "Next:" chips above the reply box, `next_chips`:
                // beside "Answer" they looked like answers).
                let key = format!("ask:{id}");
                let h = look::box_height(ui.ctx(), "ask").unwrap_or(0.0);
                let mut answer = None;
                ui.horizontal(|ui| {
                    // The field fills the row and "Answer" is the amber button at its right end (mockup point 11). An empty
                    // answer does nothing on click.
                    let w = (ui.available_width() - 84.0).max(140.0);
                    let text = st.drafts.entry(key.clone()).or_default();
                    let r = ui.add(egui::TextEdit::multiline(text).id_salt(("home-ask", &id)).desired_rows(1).desired_width(w).min_size(egui::vec2(0.0, h)).hint_text("Your answer…"));
                    look::size_grip(ui, "ask", r.rect, r.rect.height(), false, 30.0, 900.0);
                    let btn = egui::Button::new(RichText::new("Answer").font(look::semibold(13.0)).color(Color32::from_rgb(0x1a, 0x12, 0x05))).fill(YOU).min_size(egui::vec2(72.0, 30.0));
                    if ui.add(btn).on_hover_text("Send the answer to the chat").clicked() && !text.trim().is_empty() { let t = std::mem::take(text); answer = Some(t.trim().to_string()); }
                });
                // `Answer` needs a request to answer; a chat whose turn ended on a question has none: there the answer is a message.
                if let Some(t) = answer { out.push(if ask.request_id.is_some() { HomeAction::Answer { chat: id.clone(), request_id: ask.request_id.clone(), text: t } } else { HomeAction::SendReply { chat: id.clone(), text: t } }); }
            }
        }
    });
}

fn tab_activity(ui: &mut egui::Ui, snap: &Snapshot, st: &HomeState, l: &Layout, sub: &Subject, now_ms: f64, out: &mut Vec<HomeAction>) {
    match sub {
        Subject::Chat { id, .. } => {
            let Some(s) = snap.sessions.iter().find(|s| &s.session_id == id) else { return };
            let failed = l.chat(id).is_some_and(|c| c.failed);
            if let Some(a) = snap.last_action.get(id).filter(|a| !a.is_empty()).or(s.last_activity.as_ref()) {
                egui::Frame::new().fill(*PANEL2).corner_radius(7).inner_margin(egui::Margin::symmetric(10, 5)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| { look::caps(ui, "Last action", *DIM2); ui.add(egui::Label::new(RichText::new(a).monospace().size(12.5).color(TEXT)).truncate()).on_hover_text(a); });
                });
                ui.add_space(8.0);
            }
            if let Some(r) = s.recap.as_deref() {
                look::caps(ui, "Last turn", *DIM2);
                ui.add(egui::Label::new(RichText::new(r).size(12.5).color(TEXT)).wrap());
                ui.add_space(8.0);
            }
            let mut f = facts(s, failed, now_ms);
            if let Some(n) = snap.console.get(id).map(|e| e.len()).filter(|n| *n > 0) { f.insert(f.len().min(7), ("Commands", n.to_string())); }
            fact_grid(ui, &f, status_color(status_of(s), failed));
            changed_files(ui, snap, id, st, out);
        }
        Subject::Area { project, area } => {
            for c in l.chats.iter().filter(|c| &c.project == project && &c.area == area) {
                if ui.add(egui::Label::new(RichText::new(format!("●  {}", c.title)).size(13.0).color(status_color(c.status, c.failed))).sense(egui::Sense::click())).clicked() { out.push(HomeAction::SelectChat(c.id.clone())); }
            }
        }
        Subject::Project(p) => {
            if let Some(pb) = l.projects.iter().find(|b| &b.path == p) { ui.label(RichText::new(format!("{} need you · {} working · {} finished · {} planned", pb.needs, pb.working, pb.finished, pb.planned)).size(12.5).color(DIM)); }
            if ui.link("New chat in this project").clicked() { out.push(HomeAction::NewChat { project: Some(p.clone()) }); }
        }
        Subject::None => {}
    }
}

/// Facts as a wrapping grid: a small label over its value, as many cells per row as fit. The "Status" value takes `status`'s colour.
fn fact_grid(ui: &mut egui::Ui, facts: &[(&str, String)], status: Color32) {
    let (gap, avail) = (24.0, ui.available_width());
    let cap = avail.min(340.0); // a long value (the status line) gets a cell of its own, cut with … and shown in full on hover
    let (lf, vf) = (egui::FontId::proportional(11.0), egui::FontId::proportional(12.5));
    let widths: Vec<f32> = facts.iter().map(|(k, v)| text_w(ui, k, lf.clone()).max(text_w(ui, v, vf.clone())).ceil().min(cap) + 2.0).collect();
    let mut i = 0;
    while i < facts.len() {
        let (mut j, mut w) = (i, 0.0);
        while j < facts.len() && (j == i || w + gap + widths[j] <= avail) { w += widths[j] + if j > i { gap } else { 0.0 }; j += 1; }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for k in i..j {
                let (label, value) = &facts[k];
                ui.allocate_ui_with_layout(egui::vec2(widths[k], 34.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add(egui::Label::new(RichText::new(*label).size(11.0).color(DIM2)).truncate());
                    ui.add(egui::Label::new(RichText::new(value).size(12.5).color(if *label == "Status" { status } else { *TEXT })).truncate()).on_hover_text(value);
                });
            }
        });
        ui.add_space(4.0);
        i = j;
    }
}

/// Files the chat changed (project-relative); the ones outside its step's `Files:` in amber. Clicking one (or "Show diff") shows the git diff below.
fn changed_files(ui: &mut egui::Ui, snap: &Snapshot, chat: &str, st: &HomeState, out: &mut Vec<HomeAction>) {
    let Some(c) = snap.changes.get(chat).filter(|c| !c.touched.is_empty()) else { return };
    section(ui, &format!("FILES CHANGED ({})", c.touched.len()));
    let shown = |oos: bool| st.diff.as_ref().is_some_and(|(id, o)| id == chat && *o == oos);
    for p in c.touched.iter().take(40) {
        let oos = c.out_of_scope.contains(p);
        let col = if oos { YOU } else { *TEXT };
        let r = ui.add(egui::Label::new(RichText::new(format!("{}{p}", if oos { "⚠ " } else { "" })).monospace().size(12.0).color(col)).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if oos { "Outside this step's Files: line. Click for its diff." } else { "Click for the diff" });
        if r.clicked() { out.push(HomeAction::ShowDiff { chat: chat.to_string(), out_of_scope: oos }); }
    }
    if c.touched.len() > 40 { ui.label(RichText::new(format!("+{} more", c.touched.len() - 40)).size(11.5).color(DIM2)); }
    ui.horizontal(|ui| {
        if ui.link("Diff of all").clicked() { out.push(HomeAction::ShowDiff { chat: chat.to_string(), out_of_scope: false }); }
        if !c.out_of_scope.is_empty() && ui.link(RichText::new(format!("Diff of the {} out of scope", c.out_of_scope.len())).color(YOU)).clicked() { out.push(HomeAction::ShowDiff { chat: chat.to_string(), out_of_scope: true }); }
    });
    if shown(true) || shown(false) {
        ui.add_space(4.0);
        match &st.diff_text {
            None => { ui.label(RichText::new("Reading the diff…").size(12.0).color(DIM2)); }
            Some(t) => {
                card(ui, |ui| {
                    egui::ScrollArea::both().id_salt("changes-diff").max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                        for (i, ln) in t.lines().take(600).enumerate() {
                            let col = if ln.starts_with("+++") || ln.starts_with("---") || ln.starts_with("diff ") { *DIM } else if ln.starts_with('+') { OK } else if ln.starts_with('-') { BAD } else if ln.starts_with("@@") { BUSY } else { *DIM };
                            ui.push_id(i, |ui| ui.add(egui::Label::new(RichText::new(ln).monospace().size(11.0).color(col)).extend()));
                        }
                    });
                });
            }
        }
    }
}

/// The chat's commands drawn as a terminal session (the Terminal tab's font and colours): only the rows in view are laid out, and it
/// stays at the bottom while new lines come in. Read-only: the cursor after the last prompt is decoration.
fn tab_commands(ui: &mut egui::Ui, snap: &Snapshot, chat: &str, title: &str, dir: &str) {
    use crate::ui::terminal_view::{idx_rgb, FG, FONT_SIZE, PAD};
    let none = Vec::new();
    let lines = command_log(snap.console.get(chat).map_or(&none, |v| v.as_slice()), dir);
    egui::Frame::new().fill(crate::ui::WELL_FILL).corner_radius(6).inner_margin(egui::Margin::same(PAD as i8)).show(ui, |ui| {
        ui.label(RichText::new(format!("{title}  ·  commands this chat ran (read-only)")).size(11.0).color(DIM2));
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        let font = egui::FontId::monospace(FONT_SIZE);
        let cell = ui.painter().layout_no_wrap("M".to_string(), font.clone(), FG).size();
        ui.spacing_mut().interact_size.y = cell.y; // a horizontal row is at least this high: keep rows exactly one text line, as `show_rows` assumes
        let (green, fmt) = (idx_rgb(2), |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() });
        egui::ScrollArea::both().id_salt(("home-cmdlog", chat)).auto_shrink([false, false]).stick_to_bottom(true).show_rows(ui, cell.y, lines.len(), |ui, range| {
            for i in range {
                let l = &lines[i];
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = f32::INFINITY;
                match l.kind {
                    LogKind::Cmd(p) => { let p = p.min(l.text.len()); job.append(&l.text[..p], 0.0, fmt(green)); job.append(&l.text[p..], 0.0, fmt(Color32::WHITE)); }
                    LogKind::Prompt => job.append(&l.text, 0.0, fmt(green)),
                    LogKind::Out => job.append(&l.text, 0.0, fmt(FG)),
                    LogKind::Gap => job.append(" ", 0.0, fmt(FG)),
                    LogKind::Status(t) => job.append(&l.text, 0.0, fmt(match t { Tone::Run => idx_rgb(3), Tone::Bad => idx_rgb(1), Tone::Ok | Tone::Dim => *DIM2 })),
                }
                ui.push_id(i, |ui| ui.horizontal(|ui| {
                    ui.add(egui::Label::new(job).extend());
                    if l.kind == LogKind::Prompt { let (r, _) = ui.allocate_exact_size(egui::vec2(cell.x, cell.y), egui::Sense::hover()); ui.painter().rect_filled(r.shrink2(egui::vec2(0.0, 1.0)), 0.0, FG); }
                }));
            }
        });
    });
}

fn tab_console(ui: &mut egui::Ui, snap: &Snapshot, sub: &Subject) {
    let Subject::Chat { id, .. } = sub else { ui.label(RichText::new("The console shows one chat's shell commands. Pick a chat.").color(DIM)); return };
    let rows = snap.console.get(id).map(|e| console_rows(e)).unwrap_or_default();
    section(ui, "RUNNING NOW");
    if !rows.iter().any(|r| r.running) { ui.label(RichText::new("Nothing running. Programs and commands this chat starts show up here while they run.").size(12.0).color(DIM2)); }
    for (i, r) in rows.iter().enumerate() {
        if !r.running && (i == 0 || rows[i - 1].running) { section(ui, "EARLIER"); }
        ui.push_id(("home-con", i), |ui| card(ui, |ui| {
            if !r.running { ui.multiply_opacity(0.7); }
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").color(tone_color(r.tone)).size(11.0));
                ui.label(RichText::new(&r.state).font(look::semibold(11.5)).color(tone_color(r.tone)));
                if r.background { ui.label(RichText::new("background").size(11.0).color(DIM2)); }
                if r.live { ui.label(RichText::new("live").size(11.0).color(OK)); }
            });
            ui.add(egui::Label::new(RichText::new(&r.command).monospace().size(12.0).color(TEXT)).truncate());
            if !r.tail.is_empty() {
                egui::Frame::new().fill(*PANEL3).corner_radius(5).inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for t in &r.tail { ui.add(egui::Label::new(RichText::new(t).monospace().size(11.0).color(DIM)).truncate()); }
                });
            }
        }));
        ui.add_space(4.0);
    }
}

fn tab_plan(ui: &mut egui::Ui, snap: &Snapshot, st: &mut HomeState, sub: &Subject, out: &mut Vec<HomeAction>) {
    let Some((project, area)) = sub.plan_key() else { ui.label(RichText::new("Pick an area or a chat to see its parts.").color(DIM)); return };
    let (project, area) = (project.to_string(), area.to_string());
    let rows = plan_rows(snap, &project, &area);
    if rows.is_empty() { ui.label(RichText::new("No parts planned for this area yet.").color(DIM)); }
    for r in &rows {
        ui.push_id(("home-part", r.id), |ui| ui.horizontal(|ui| {
            let (glyph, col) = match r.state { PartState::Todo => ("○", *DIM2), PartState::Doing => ("◐", BUSY), PartState::Done => ("●", OK) };
            ui.label(RichText::new(glyph).color(col));
            ui.label(RichText::new(&r.title).size(13.0).color(if r.state == PartState::Done { DIM } else { TEXT }));
            if let Some(c) = &r.chat { ui.label(RichText::new(c).size(11.0).color(DIM2)); }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { if look::tiny_button(ui, "✕").clicked() { out.push(HomeAction::PlanRemovePart { project: project.clone(), area: area.clone(), id: r.id }); } });
        }));
    }
    ui.add_space(6.0);
    let key = draft_key_plan(&project, &area);
    let text = st.drafts.entry(key).or_default();
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(text).id_salt(("home-plan-add", &project, &area)).desired_width(ui.available_width() - 70.0).hint_text("Add a part…"));
        if ui.add_enabled(!text.trim().is_empty(), egui::Button::new("Add")).clicked() { let t = std::mem::take(text); out.push(HomeAction::PlanAddPart { project: project.clone(), area: area.clone(), title: t.trim().to_string() }); }
    });
    ui.add_space(4.0);
    if ui.add_enabled(can_plan_next(&rows), egui::Button::new("Plan next part")).on_hover_text("Queues a prompt in this area's chat; nothing runs by itself").clicked() {
        out.push(HomeAction::PlanNextPart { project, area });
    }
}

fn talking_with(ui: &mut egui::Ui, snap: &Snapshot, chat: &str, out: &mut Vec<HomeAction>) {
    ui.add_space(8.0);
    let rows = talking_rows(snap, chat);
    if rows.is_empty() { ui.horizontal(|ui| { look::caps(ui, "Talking with", *DIM2); ui.label(RichText::new("Not linked. Drag from the dot on a chat's left edge onto another chat.").size(12.0).color(DIM2)); }); return; }
    for r in &rows {
        ui.push_id(("home-talk", &r.peer), |ui| ui.horizontal(|ui| {
            look::caps(ui, "Talking with", *DIM2);
            if ui.add(egui::Label::new(RichText::new(&r.title).size(13.0).color(TEXT)).sense(egui::Sense::click())).clicked() { out.push(HomeAction::SelectChat(r.peer.clone())); }
            let left = if r.budget == 0 { "limit reached".to_string() } else { format!("{}/{} left", r.budget, r.max_budget) };
            ui.label(RichText::new(if r.queued > 0 { format!("{left} · {} queued", r.queued) } else { left }).size(11.0).color(if r.budget == 0 { BAD } else { *DIM2 })).on_hover_text("When you write to either chat, the message budget resets.");
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| { if look::tiny_button(ui, "Unlink").clicked() { out.push(HomeAction::RemoveLink { a: chat.to_string(), b: r.peer.clone() }); } });
        }));
    }
}

fn reply_box(ui: &mut egui::Ui, st: &mut HomeState, l: &Layout, chat: &str, out: &mut Vec<HomeAction>) {
    ui.add_space(8.0);
    let key = format!("reply:{chat}");
    let project = l.chat(chat).map(|c| c.project.clone()).unwrap_or_default();
    let save_row = save_prompt_row(&project, &key);
    let h = look::box_height(ui.ctx(), "reply").unwrap_or(0.0);
    let ctrl_enter = ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command);
    let mut send = None;
    // The "Next:" chips, then one row: label, the box, Send.
    if let Some(t) = next_chips(ui, &project) { st.drafts.insert(key.clone(), t); }
    ui.horizontal(|ui| {
        look::caps(ui, "Reply", *DIM2);
        let w = (ui.available_width() - 160.0).max(120.0);
        let text = st.drafts.entry(key.clone()).or_default();
        let r = ui.add(egui::TextEdit::multiline(text).id_salt(("home-reply", chat)).desired_rows(1).desired_width(w).min_size(egui::vec2(0.0, h)).hint_text("Message this chat…"));
        look::size_grip(ui, "reply", r.rect, r.rect.height(), false, 30.0, 900.0);
        let can = !text.trim().is_empty();
        let clicked = ui.add_enabled(can, egui::Button::new("Send")).on_hover_text("Ctrl+Enter").clicked();
        if can && (clicked || ctrl_enter) { let t = std::mem::take(text); send = Some(t.trim().to_string()); }
    });
    save_row(ui, st);
    if let Some(t) = send { out.push(HomeAction::SendReply { chat: chat.to_string(), text: t }); }
}

// ---------- saved prompts
fn prompts_once() { static O: std::sync::Once = std::sync::Once::new(); O.call_once(crate::prompts::init); }

/// "Next:" and the saved prompts of `project` (the layout's project key, `ChatBox::project`) as a wrap of chips, drawn above a reply
/// box (the chat pane's composer and the inspector's `reply_box`). Nothing at all when there is no project or it has no prompts.
/// Returns the text of the chip clicked (the caller puts it in its box).
pub fn next_chips(ui: &mut egui::Ui, project: &str) -> Option<String> {
    if project.is_empty() { return None; }
    prompts_once();
    let ps = crate::prompts::get(project);
    if ps.is_empty() { return None; }
    let mut hit = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        ui.allocate_ui_with_layout(egui::vec2(0.0, 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| ui.label(RichText::new("Next:").size(12.5).color(*DIM2)));
        for p in &ps {
            let b = egui::Button::new(RichText::new(&p.label).size(12.5).color(DIM)).fill(Color32::TRANSPARENT).stroke(Stroke::new(1.0, look::white(0.1))).corner_radius(14).min_size(egui::vec2(0.0, 30.0));
            if ui.add(b).on_hover_text(&p.text).clicked() { hit = Some(p.text.clone()); }
        }
    });
    ui.add_space(6.0);
    hit
}

/// The "Save as prompt" row, to draw below the box `key` (it needs the box's current text; the label field lives in `drafts["psave:<key>"]`). No IO on this thread.
fn save_prompt_row(project: &str, key: &str) -> impl FnOnce(&mut egui::Ui, &mut HomeState) + use<> {
    let (project, key) = (project.to_string(), key.to_string());
    move |ui: &mut egui::Ui, st: &mut HomeState| {
        let sk = format!("psave:{key}");
        let text = st.drafts.get(&key).map(|t| t.trim().to_string()).unwrap_or_default();
        if let Some(label) = st.drafts.get_mut(&sk) {
            let mut done = None;
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(label).id_salt(("psave", &key)).desired_width(150.0).hint_text("Prompt label…"));
                let ok = !label.trim().is_empty() && !text.is_empty();
                let go = ui.add_enabled(ok, egui::Button::new("Save")).clicked() || (ok && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if go { done = Some(true); }
                if ui.add(egui::Button::new("Cancel").frame(false)).clicked() { done = Some(false); }
            });
            match done {
                Some(true) => { let (label, t, proj) = (st.drafts.get(&sk).cloned().unwrap_or_default(), text, project); if crate::prompts::update(move |p| p.add(&proj, &label, &t)).is_ok() { st.drafts.remove(&sk); } } // else the row stays open: the saved ones can't be read right now
                Some(false) => { st.drafts.remove(&sk); }
                None => {}
            }
        } else if !text.is_empty() && ui.add(egui::Button::new(RichText::new("Save as prompt").size(11.5).color(DIM2)).frame(false)).clicked() { st.drafts.insert(sk, String::new()); }
    }
}

// ---------- chat search (Home page)
fn searcher() -> &'static crate::search::Search { static S: std::sync::OnceLock<crate::search::Search> = std::sync::OnceLock::new(); S.get_or_init(crate::search::Search::start) }

/// Fake hits for `--demo home` (no transcripts read): chats whose name contains the query.
pub fn demo_hits(snap: &Snapshot, q: &str) -> Vec<crate::search::Hit> {
    let q = q.trim().to_lowercase();
    if q.is_empty() { return vec![]; }
    snap.sessions.iter().filter(|s| s.name.to_lowercase().contains(&q)).map(|s| crate::search::Hit { chat_id: s.session_id.clone(), project: s.cwd.clone(), snippet: format!("…{}…", s.name), time: 0.0 }).collect()
}

/// The box and its hits; returns the chat of a clicked hit. `demo`: search the snapshot's names, never the real transcripts (demos, public mode).
fn search_box(ui: &mut egui::Ui, snap: &Snapshot, st: &mut HomeState, demo: bool) -> Option<String> {
    let q = st.drafts.entry("chatsearch".into()).or_default();
    let id = egui::Id::unique("home-chat-search");
    let focused = ui.memory(|m| m.has_focus(id));
    crate::ui::input_frame(focused, 8, egui::Margin::symmetric(12, 9)).show(ui, |ui| ui.add(egui::TextEdit::singleline(q).id(id).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).desired_width(f32::INFINITY).hint_text("Search words said in any chat…")));
    let q = q.clone();
    let hits = if demo { demo_hits(snap, &q) } else {
        let s = searcher();
        if st.drafts.get("chatsearch:sent") != Some(&q) { s.query(&q); st.drafts.insert("chatsearch:sent".into(), q.clone()); }
        let r = s.results();
        if q.trim().is_empty() { vec![] } else if !r.ready && r.hits.is_empty() { ui.label(RichText::new("Indexing chats…").size(11.5).color(DIM2)); return None; } else if r.query == q { r.hits } else { vec![] }
    };
    if q.trim().is_empty() { return None; }
    if hits.is_empty() { ui.label(RichText::new("No chat says that.").size(12.0).color(DIM)); return None; }
    let mut hit = None;
    card(ui, |ui| {
        for h in hits.iter().take(30) {
            let name = snap.sessions.iter().find(|s| s.session_id == h.chat_id).map(|s| s.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "(untitled chat)".into());
            let r = ui.add(egui::Label::new(RichText::new(name).font(look::bold(12.5)).color(TEXT)).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.add(egui::Label::new(RichText::new(&h.snippet).size(11.5).color(DIM)).wrap());
            ui.add_space(4.0);
            if r.clicked() { hit = Some(h.chat_id.clone()); }
        }
    });
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home_demo;
    use crate::home_layout::{build, HomeState};

    fn demo() -> (Snapshot, HashMap<String, Ask>, HomeState, Layout) {
        let (snap, asks) = home_demo::demo_by_name("home").expect("demo");
        let mut st = HomeState::default();
        st.fix_selection(&snap);
        let l = build(&snap, &asks, &st, 1600.0, home_demo::NOW);
        (snap, asks, st, l)
    }

    fn entry(cmd: &str, state: State, tail: &str) -> Entry {
        Entry { tool_id: cmd.into(), shell: crate::console::Shell::Bash, command: cmd.into(), description: String::new(), background: false, task_id: None, output_file: None, state, output_tail: tail.into(), live: false, ts_start: None, ts_end: None }
    }

    fn set(v: &[&str]) -> HashSet<String> { v.iter().map(|s| s.to_string()).collect() }
    fn sess<'a>(snap: &'a mut Snapshot, name: &str) -> &'a mut SessionView { snap.sessions.iter_mut().find(|s| s.name == name).unwrap() }
    fn id_of(snap: &Snapshot, name: &str) -> String { snap.sessions.iter().find(|s| s.name == name).unwrap().session_id.clone() }
    fn page_of(snap: &Snapshot, unseen: &[&str]) -> HomePage { home_page(snap, &home_demo::demo_asks(), &unseen.iter().map(|n| id_of(snap, n)).collect(), &HashSet::new(), home_demo::NOW) }

    #[test]
    fn home_page_lists_every_working_and_waiting_chat() {
        let mut snap = demo().0;
        let h = page_of(&snap, &[]);
        let titles: Vec<&str> = h.work.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Redesign mockups", "Erosion pass", "Patrol + chase", "Wall jump", "Resume downloads", "HUD bars", "Inventory UI", "Library grid", "Recipe format", "Adaptive music", "Capture output"]);
        assert_eq!((h.work[0].project.as_str(), h.work[0].text.as_str(), h.work[0].age.as_str()), ("Control Panel", "Writing mockups/redesign.html", "3s"));
        let w: Vec<_> = h.wait.iter().map(|r| (r.title.as_str(), r.project.as_str(), r.text.as_str(), r.age.as_str())).collect();
        assert_eq!(w, [("Jellyfin compose", "Homelab", "1 background task", "11s"), ("Biome map", "Beyond", "PR #12 to merge", "1d")]);
        // The newest shell command wins over the activity line, on one line; new activity alone doesn't move a row.
        let id = id_of(&snap, "HUD bars");
        snap.last_action.insert(id, "Running a\n  b".into());
        sess(&mut snap, "Capture output").last_ts = home_demo::NOW;
        sess(&mut snap, "Wall jump").last_activity = None;
        let h = page_of(&snap, &[]);
        assert_eq!(h.work.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), titles);
        assert_eq!((h.work[5].text.as_str(), h.work[10].age.as_str(), h.work[3].text.as_str()), ("Running a b", "now", "Running cargo test movement"));
    }

    #[test]
    fn what_a_chat_needs_in_its_own_words() {
        use crate::backend::Wait;
        let mut snap = demo().0;
        let none = HashMap::new();
        let id = id_of(&snap, "Cave noise");
        let need = |snap: &Snapshot| home_page(snap, &none, &HashSet::new(), &HashSet::new(), home_demo::NOW).need.into_iter().find(|r| r.open == Some(PageAct::Open(id.clone()))).map(|r| r.sub);
        for (wait, cap, sub) in [(Wait::Reply("restart it from the tray".into()), "ASKS YOU", "your reply · restart it from the tray · Beyond"), (Wait::Decision("A or B".into()), "NEEDS A DECISION", "decision · A or B · Beyond")] {
            let words = match &wait { Wait::Reply(t) | Wait::Decision(t) => t.clone(), _ => unreachable!() };
            sess(&mut snap, "Cave noise").wait = wait;
            let s = sess(&mut snap, "Cave noise").clone();
            let ask = chat_ask(&s, &none, false, false, false).expect("the Chat tab says it");
            assert_eq!((ask_cap(&s, &ask), ask.text.as_str()), (cap, words.as_str()));
            assert_eq!(need(&snap).as_deref(), Some(sub));
            // its own card asks; it works again; it stopped early
            for (stopped, pending, busy) in [(false, true, false), (false, false, true), (true, false, false)] { assert!(chat_ask(&s, &none, stopped, pending, busy).is_none()); }
        }
        // a request whose card isn't there yet; nothing known
        { let s = sess(&mut snap, "Cave noise").clone(); assert!(chat_ask(&s, &home_demo::demo_asks(), false, false, false).is_none()); }
        { let s = sess(&mut snap, "Cave noise"); s.wait = Wait::Reply(String::new()); s.last_activity = Some("Fixed two things: a and b.".into()); }
        assert!(chat_ask(sess(&mut snap, "Cave noise"), &none, false, false, false).is_none());
        assert_eq!(need(&snap).as_deref(), Some("your reply · Beyond"));
        // done: nothing anywhere
        { let s = sess(&mut snap, "Cave noise"); s.level = Level::Ready; s.wait = Wait::None; }
        assert!(chat_ask(sess(&mut snap, "Cave noise"), &none, false, false, false).is_none() && need(&snap).is_none());
        // the real request wins over the activity line; a chat that stopped early is under "Pick up", not here
        let h = page_of(&snap, &[]);
        assert_eq!(h.need.iter().map(|r| (r.title.as_str(), r.sub.as_str(), r.button.label())).collect::<Vec<_>>(), [("ffmpeg queue", "OK a command · ffmpeg -hwaccel cuda -i in.mkv -c:v hevc_nvenc out.mkv · Clipper", "Open")]);
        // a terminal session's prompt whose activity line only says what it did last
        { let s = sess(&mut snap, "ffmpeg queue"); s.last_activity = Some("Reading src/a.rs".into()); }
        let ask = chat_ask(sess(&mut snap, "ffmpeg queue"), &none, false, false, false).unwrap();
        assert_eq!((ask.kind, ask.text.as_str()), (AskKind::Permission, "Wants to run a tool"));
    }

    #[test]
    fn home_page_picks_up_stopped_chats_first_then_unseen_ones() {
        let mut snap = demo().0;
        let act = |r: &ActRow| (r.title.clone(), r.button.label(), r.sub.clone());
        let row = |t: &str, b: &'static str, s: &str| (t.to_string(), b, s.to_string());
        // Closed while it still waited: not "finished". Seen again as finished below.
        let id = id_of(&snap, "Pause menu");
        let kept = sess(&mut snap, "Pause menu").clone();
        { let s = sess(&mut snap, "Pause menu"); s.live = false; s.level = Level::Done; s.wait = crate::backend::Wait::On("steps 10.8, 10.2".into()); }
        let h = page_of(&snap, &["Pause menu"]);
        assert_eq!(h.pick.iter().find(|r| r.open == Some(PageAct::Open(id.clone()))).unwrap().sub, "Beyond · closed 1d ago, waiting on steps 10.8, 10.2");
        assert_eq!(facts(sess(&mut snap, "Pause menu"), false, home_demo::NOW)[0].1, "closed, waiting on steps 10.8, 10.2");
        *sess(&mut snap, "Pause menu") = kept;
        // The stopped chat is unseen too: one row. A waiting, a working and an unknown chat never get one.
        let mut unseen: HashSet<String> = ["Pause menu", "Alert rules", "Spawn tables", "Biome map", "Erosion pass"].iter().map(|n| id_of(&snap, n)).collect();
        unseen.insert("gone".into());
        let h = home_page(&snap, &home_demo::demo_asks(), &unseen, &HashSet::new(), home_demo::NOW);
        assert_eq!(h.pick.iter().map(act).collect::<Vec<_>>(), [row("Alert rules", "Continue", "Homelab · Limit hit"), row("Spawn tables", "Open", "Beyond · finished 1d ago"), row("Pause menu", "Open", "Beyond · finished 1d ago")]);
        assert!(h.pick.iter().all(|r| matches!(&r.open, Some(PageAct::Open(_)))), "a click on the row opens the chat");
        assert_eq!((h.pick[0].dot, h.pick[1].dot), (Some(BAD), Some(OK)));
        // A closed chat that stopped early (its label only says "Closed") is older than the live one, and still above the unseen.
        let id = id_of(&snap, "Restic nightly");
        snap.stopped_early.insert(id.clone());
        sess(&mut snap, "Restic nightly").last_activity = Some("API Error: overloaded".into());
        sess(&mut snap, "Restic nightly").is_our_chat = false; // closed: nothing holds it, so it can go on here
        let h = page_of(&snap, &["Pause menu"]);
        assert_eq!(h.pick.iter().map(act).collect::<Vec<_>>(), [row("Alert rules", "Continue", "Homelab · Limit hit"), row("Restic nightly", "Continue", "Homelab · API Error: overloaded"), row("Pause menu", "Open", "Beyond · finished 1d ago")]);
        assert_eq!(h.pick[1].button, PageAct::Continue(id));
        // Open in a terminal: a message from here would be refused.
        sess(&mut snap, "Alert rules").is_our_chat = false;
        assert_eq!(page_of(&snap, &[]).pick[0].button.label(), "Open");
    }

    #[test]
    fn home_page_ready_steps_in_project_and_board_order() {
        let mut snap = demo().0;
        assert!(page_of(&snap, &[]).ready.is_empty(), "no boards");
        let paths: Vec<String> = snap.projects.iter().map(|p| p.path.clone()).collect();
        let mut put = |i: usize, raw: &str| { let b = crate::board::parse(raw); snap.board_tasks.insert(paths[i].clone(), b.tasks(|_| None)); snap.boards.insert(paths[i].clone(), std::sync::Arc::new(b)); };
        put(1, "# Board: Clips\n\n## [x] 1. Old\nx\n\n## [ ] 2. Moderation tools\nx\n");
        put(0, "# Board: Game\n\n# Feature 1: Play\n# Stage 1: A\n## [ ] 8. Score and game over\nx\nFiles: a.rs\n\n## [ ] 3. Enemies\nx\nFiles: b.rs\n\n## [~] 4. Running\nx\nFiles: c.rs\n\n## [ ] 5. Waits\nx\nNeeds: 4\nFiles: d.rs\n");
        put(2, "# Board: Bad\n\n## [ ] 1. A\nx\n\n## [ ] 1. B\nx\n");
        let ready = |snap: &Snapshot, closed: &[&str]| home_page(snap, &HashMap::new(), &HashSet::new(), &set(closed), home_demo::NOW).ready.into_iter().map(|r| (r.title, r.sub, r.button)).collect::<Vec<_>>();
        let (a, b, c) = (("1.8  Score and game over".to_string(), "Beyond".to_string(), PageAct::Start(paths[0].clone(), 1008)), ("1.3  Enemies".to_string(), "Beyond".to_string(), PageAct::Start(paths[0].clone(), 1003)), ("2  Moderation tools".to_string(), "Clipper".to_string(), PageAct::Start(paths[1].clone(), 2)));
        assert!(!snap.boards[&paths[2]].errors.is_empty());
        assert_eq!(ready(&snap, &[]), [a.clone(), b.clone(), c.clone()]);
        assert_eq!(ready(&snap, &[&paths[0]]), [c.clone()], "a closed board");
        snap.board_auto.held.insert(paths[0].clone(), vec![1008]);
        assert_eq!(ready(&snap, &[]), [b, c], "a step that starts by itself when the pause ends");
    }

    #[test]
    fn home_page_git_rows_and_the_push_rule() {
        let snap = demo().0;
        let h = page_of(&snap, &[]);
        let rows: Vec<_> = h.git.iter().map(|r| (r.title.as_str(), r.sub.as_str(), r.button.label())).collect();
        assert_eq!(rows, [("Beyond", "6 files not committed", "Open Git"), ("Clipper", "4 commits to push", "Push"), ("Homelab", "2 files not committed, both sides have new commits", "Open Git"),
            ("Control Panel", "17 files not committed, 2 commits to push", "Open Git"), ("Recorder", "1 file not committed", "Open Git"), ("Hole", "9 files not committed, branch main has no remote", "Open Git")]);
        let g = |files: usize, ahead, behind, upstream| crate::git::Status { upstream, ahead, behind, files: vec!["a".into(); files], ..Default::default() };
        for (s, push) in [(g(0, 1, 0, true), true), (g(1, 1, 0, true), false), (g(0, 1, 1, true), false), (g(0, 1, 0, false), false), (g(0, 0, 0, true), false)] { assert_eq!(can_push(&s), push, "{s:?}"); }
        assert_eq!(git_say(&g(0, 1, 0, true)).as_deref(), Some("1 commit to push"));
        assert_eq!(git_say(&g(0, 0, 2, true)), None, "only commits to pull: nothing is at risk here");
        // Git counts no commits to push for a branch without a remote: they are still only here. A detached checkout has no branch to push.
        let local = |files: usize, branch: &str| git_say(&crate::git::Status { branch: branch.into(), ..g(files, 0, 0, false) });
        assert_eq!(local(0, "main").as_deref(), Some("branch main has no remote"));
        assert_eq!(local(2, "main").as_deref(), Some("2 files not committed, branch main has no remote"));
        assert_eq!(local(0, "detached"), None);
        // The remote branch was deleted: git counts nothing there either, and a plain push isn't offered.
        let gone = |files: usize| crate::git::Status { branch: "feat".into(), gone: true, ..g(files, 0, 0, true) };
        assert_eq!(git_say(&gone(0)).as_deref(), Some("branch feat is not on the remote"));
        assert_eq!(git_say(&gone(2)).as_deref(), Some("2 files not committed, branch feat is not on the remote"));
        assert!(!can_push(&gone(0)), "the button is Open Git");
        let mut snap = snap;
        let path = snap.projects[0].path.clone();
        std::sync::Arc::make_mut(&mut snap.git).insert(path, gone(0));
        assert!(page_of(&snap, &[]).git.iter().any(|r| r.sub == "branch feat is not on the remote" && r.button.label() == "Open Git"));
    }

    /// The Home page in a context of its own (no window): each `frame` paints it once.
    struct PageRig { ctx: egui::Context, snap: Snapshot, st: HomeState, pressed: HashSet<PageAct>, size: egui::Vec2 }
    impl PageRig {
        /// `boards`: Beyond gets 10 ready steps, Clipper one.
        fn new(name: &str, w: f32, boards: bool) -> PageRig {
            let ctx = egui::Context::default();
            let mut fonts = egui::FontDefinitions::default();
            let list = fonts.families[&egui::FontFamily::Proportional].clone();
            for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); }
            ctx.set_fonts(fonts);
            let mut snap = home_demo::demo_by_name(name).expect("demo").0;
            if boards {
                let steps: String = (1..=10).map(|i| format!("## [ ] {i}. Step {i}\nx\nFiles: f{i}.rs\n\n")).collect();
                for (i, raw) in [(0, format!("# Board: Game\n\n# Stage 1: A\n{steps}")), (1, "# Board: Clips\n\n## [ ] 2. Moderation tools\nx\n".to_string())] {
                    let (p, b) = (snap.projects[i].path.clone(), crate::board::parse(&raw));
                    snap.board_tasks.insert(p.clone(), b.tasks(|_| None));
                    snap.boards.insert(p, std::sync::Arc::new(b));
                }
            }
            let st = HomeState { unseen: snap.sessions.iter().map(|s| s.session_id.clone()).collect(), ..Default::default() };
            PageRig { ctx, snap, st, pressed: HashSet::new(), size: egui::vec2(w, 2400.0) }
        }
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<PageAct> {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)), events, ..Default::default() };
            let (mut acts, w) = (vec![], self.size.x);
            let mut fo = self.ctx.clone().run_ui(input, |ui| { assert_eq!(ui.available_width(), w); acts = page(ui, &self.snap, &HashMap::new(), &mut self.st, &HashSet::new(), &self.pressed, true, home_demo::NOW); });
            fo.textures_delta.clear();
            acts
        }
        fn button(at: egui::Pos2, pressed: bool) -> egui::Event { egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() } }
        fn click(&mut self, at: egui::Pos2) -> Vec<PageAct> {
            let mut acts = self.frame(vec![egui::Event::PointerMoved(at)]);
            acts.extend(self.frame(vec![PageRig::button(at, true)]));
            acts.extend(self.frame(vec![PageRig::button(at, false)]));
            acts
        }
        fn rect(&self, id: egui::Id) -> egui::Rect { self.ctx.read_response(id).unwrap_or_else(|| panic!("no widget {id:?}")).rect }
        fn row(&self, sec: &str, key: &PageAct) -> egui::Rect { self.rect(egui::Id::unique(("home-row", sec, key))) }
        fn live(&self, sec: &str, name: &str) -> egui::Rect { self.rect(egui::Id::unique(("home-row", sec, &id_of(&self.snap, name)))) }
    }
    /// A point on the row's button / on its text.
    fn on_btn(r: egui::Rect) -> egui::Pos2 { egui::pos2(r.right() - 30.0, r.center().y) }
    fn on_text(r: egui::Rect) -> egui::Pos2 { egui::pos2(r.left() + 60.0, r.center().y) }

    #[test]
    fn page_runs_headless_at_every_width() {
        assert!(!two_cols(699.0) && two_cols(700.0));
        for (name, boards) in [("home", true), ("home-empty", false), ("home-long", false)] {
            for w in [380.0, 690.0, 1200.0] {
                let mut p = PageRig::new(name, w, boards);
                p.pressed.insert(PageAct::Start(home_demo::DEMO_PROJECT.into(), 1));
                for q in ["", "", "a", "no such chat"] {
                    p.st.drafts.insert("chatsearch".into(), q.into());
                    assert!(p.frame(vec![]).is_empty(), "{name} {w} {q:?}");
                }
                if name != "home" { continue; }
                let (l, r) = (p.live("Working now", "Erosion pass"), p.row("Pick up", &PageAct::Open(id_of(&p.snap, "Spawn tables"))));
                assert_eq!((l.height(), r.height()), (34.0, 46.0));
                if w == 1200.0 { assert!(r.left() > l.right() && r.right() <= w && l.width() > r.width(), "{l:?} {r:?}"); } else { assert!(r.top() > l.bottom() && r.left() == l.left(), "{w}: {l:?} {r:?}"); }
            }
        }
    }

    #[test]
    fn page_clicks_do_what_the_row_says() {
        for w in [380.0, 1200.0] {
            let mut p = PageRig::new("home", w, true);
            p.frame(vec![]);
            let id = |p: &PageRig, n: &str| PageAct::Open(id_of(&p.snap, n));
            for (sec, n) in [("Working now", "HUD bars"), ("Waiting on something else", "Biome map")] {
                let (at, want) = (on_btn(p.live(sec, n)), id(&p, n));
                assert_eq!(p.click(at), [want]);
            }
            let cave = id(&p, "Cave noise");
            let r = p.row("Your turn", &cave);
            assert_eq!((p.click(on_btn(r)), p.click(on_text(r))), (vec![cave.clone()], vec![cave]));
            // The stopped chat: its button goes on, the rest of the row opens it.
            let open = id(&p, "Alert rules");
            let go = PageAct::Continue(id_of(&p.snap, "Alert rules"));
            let r = p.row("Pick up", &open);
            assert_eq!((p.click(on_btn(r)), p.click(on_text(r))), (vec![go.clone()], vec![open.clone()]));
            // Clicked a moment ago: grey, and a click on it does not fall through to the row.
            p.pressed.insert(go);
            assert_eq!((p.click(on_btn(r)), p.click(on_text(r))), (vec![], vec![open]));
            // A ready step has nothing to open.
            let start = PageAct::Start(home_demo::DEMO_PROJECT.into(), 3);
            let r = p.row("Ready to start", &start);
            assert_eq!((p.click(on_btn(r)), p.click(on_text(r))), (vec![start], vec![]));
        }
    }

    #[test]
    fn page_moving_rows_never_take_a_click() {
        let mut p = PageRig::new("home", 1200.0, false);
        p.frame(vec![]);
        let clip = p.snap.projects[1].path.clone();
        let at = on_btn(p.row("Not on GitHub", &PageAct::OpenGit(clip.clone())));
        // Pressed on "Push"; before the release a file changed, and the button there now says "Open Git".
        p.frame(vec![egui::Event::PointerMoved(at)]);
        p.frame(vec![PageRig::button(at, true)]);
        let mut g = p.snap.git[&clip].clone();
        g.files.push("a.rs".into());
        std::sync::Arc::make_mut(&mut p.snap.git).insert(clip.clone(), g);
        p.frame(vec![]);
        assert_eq!(p.frame(vec![PageRig::button(at, false)]), []);
        assert_eq!(p.click(at), [PageAct::OpenGit(clip)]);
        // Pressed on a chat's row; it finishes, and the next chat moves up under the pointer.
        let at = on_text(p.live("Working now", "Wall jump"));
        p.frame(vec![egui::Event::PointerMoved(at)]);
        p.frame(vec![PageRig::button(at, true)]);
        sess(&mut p.snap, "Wall jump").level = Level::Ready;
        p.frame(vec![]);
        p.frame(vec![]); // `read_response` is one frame behind
        assert!(p.live("Working now", "Resume downloads").contains(at));
        assert_eq!(p.frame(vec![PageRig::button(at, false)]), []);
        // Pressed on a chat's row; it starts to need you, and "Your turn" grows a row above, which moves the whole list down.
        let at = on_text(p.live("Working now", "Resume downloads"));
        p.frame(vec![egui::Event::PointerMoved(at)]);
        p.frame(vec![PageRig::button(at, true)]);
        sess(&mut p.snap, "Resume downloads").level = Level::You;
        p.frame(vec![]);
        p.frame(vec![]);
        assert_eq!(p.frame(vec![PageRig::button(at, false)]), []);
    }

    #[test]
    fn page_long_sections_show_all_on_a_click() {
        let mut p = PageRig::new("home", 1200.0, true);
        p.frame(vec![]);
        let last = egui::Id::unique(("home-row", "Ready to start", &PageAct::Start(home_demo::DEMO_PROJECT.into(), 10)));
        assert!(p.ctx.read_response(last).is_none(), "11 ready steps: 8 listed");
        let more = all_id("Ready to start").with("row");
        for listed in [true, false] {
            let at = p.rect(more).center();
            assert!(p.click(at).is_empty());
            p.frame(vec![]);
            p.frame(vec![]);
            assert_eq!(p.ctx.read_response(last).is_some(), listed);
        }
        // 11 working chats: always all of them.
        p.live("Working now", "Capture output");
        assert!(p.ctx.read_response(all_id("Working now").with("row")).is_none());
    }

    #[test]
    fn age_secs_words() {
        let n = 1e12;
        assert_eq!([n, n + 9e3, n - 3e3, n - 120e3, n - 86_400e3, 0.0].map(|t| age_secs(n, t)), ["now", "now", "3s", "2m", "1d", ""]);
    }

    #[test]
    fn subject_follows_selection() {
        let (_, _, mut st, l) = demo();
        assert!(matches!(subject(&st, &l), Subject::Chat { .. }));
        let id = st.sel_chat.clone().unwrap();
        st.apply(&HomeAction::SelectArea { project: "p".into(), area: "A".into() });
        assert_eq!(subject(&st, &l), Subject::Area { project: "p".into(), area: "A".into() });
        st.apply(&HomeAction::SelectProject("p".into()));
        assert_eq!(subject(&st, &l), Subject::Project("p".into()));
        st.apply(&HomeAction::SelectChat(id));
        assert!(matches!(subject(&st, &l), Subject::Chat { .. }));
        st.sel_chat = Some("nope".into());
        assert_eq!(subject(&st, &l), Subject::None);
    }

    #[test]
    fn console_rows_running_first_then_newest_capped_with_tail() {
        let mut many: Vec<Entry> = vec![entry("server", State::Running, "listening")];
        many.extend((0..20).map(|i| entry(&format!("cmd {i}"), State::Exited(0), "")));
        let rows = console_rows(&many);
        assert_eq!(rows.len(), MAX_ENTRIES);
        assert!(rows[0].running && rows[0].command == "server", "an old running program stays on top");
        assert_eq!(rows[1].command, "cmd 19");
        assert!(rows[1..].iter().all(|r| !r.running));
        let r = console_rows(&[entry("make", State::Failed(Some(2)), "a\nb\nc\nd\ne\nf\ng\nh\n\n")]);
        assert_eq!(r[0].tail, vec!["c", "d", "e", "f", "g", "h"]);
        assert_eq!((r[0].state.as_str(), r[0].tone), ("failed 2", Tone::Bad));
    }

    #[test]
    fn command_log_is_chronological_with_prompt_output_and_status() {
        let mut bg = entry("npm run dev", State::Running, "ready on :3000\n");
        bg.background = true; bg.live = true;
        let mut ps = entry("Get-ChildItem\n  | Select Name", State::Failed(Some(2)), "a\r\nb\n\n");
        ps.shell = Shell::PowerShell; ps.ts_start = Some("2026-12-12T10:00:00.000Z".into()); ps.ts_end = Some("2026-12-12T10:02:05.400Z".into());
        let e = [entry("ls", State::Exited(0), ""), ps, bg, entry("sleep 9", State::Running, "")];
        let texts: Vec<(LogKind, String)> = command_log(&e, "app").into_iter().map(|l| (l.kind, l.text.into_owned())).collect();
        let want: Vec<(LogKind, &str)> = vec![
            (LogKind::Cmd(6), "app $ ls"), (LogKind::Status(Tone::Ok), "[exit 0]"), (LogKind::Gap, ""),
            (LogKind::Cmd(8), "PS app> Get-ChildItem"), (LogKind::Cmd(2), ">   | Select Name"), (LogKind::Out, "a"), (LogKind::Out, "b"), (LogKind::Status(Tone::Bad), "[failed, exit 2 · 2m 05s]"), (LogKind::Gap, ""),
            (LogKind::Cmd(6), "app $ npm run dev"), (LogKind::Out, "ready on :3000"), (LogKind::Status(Tone::Run), "[running in background, output is live]"), (LogKind::Gap, ""),
            (LogKind::Cmd(6), "app $ sleep 9"), (LogKind::Status(Tone::Run), "[running, output shows when it finishes]"),
        ];
        assert_eq!(texts, want.into_iter().map(|(k, t)| (k, t.to_string())).collect::<Vec<_>>(), "no idle prompt while a foreground command runs");
        let idle = |v: &[Entry]| command_log(v, "app").into_iter().map(|l| (l.kind, l.text.into_owned())).collect::<Vec<_>>();
        assert_eq!(idle(&[]), vec![(LogKind::Prompt, "app $ ".to_string())]);
        let mut d = entry("", State::Killed, ""); d.background = true; d.shell = Shell::PowerShell;
        assert_eq!(idle(&[d]), vec![(LogKind::Cmd(8), "PS app> ".to_string()), (LogKind::Status(Tone::Dim), "[stopped · background]".to_string()), (LogKind::Gap, String::new()), (LogKind::Prompt, "PS app> ".to_string())]);
        assert_eq!(took(&entry("x", State::Exited(0), "")), None);
    }

    #[test]
    fn state_texts() {
        assert_eq!(state_text(State::Running), ("running".to_string(), Tone::Run));
        assert_eq!(state_text(State::Exited(0)).1, Tone::Ok);
        assert_eq!(state_text(State::Exited(1)), ("exited 1".to_string(), Tone::Bad));
        assert_eq!(state_text(State::Killed).1, Tone::Dim);
        assert!(tail_lines("", 3).is_empty());
    }

    #[test]
    fn demo_chats_have_console_links_and_plan() {
        let (snap, _, _, _) = demo();
        assert!(snap.console.values().any(|v| !console_rows(v).is_empty()));
        let l0 = snap.links.first().expect("demo has a link");
        let rows = talking_rows(&snap, &l0.a);
        assert_eq!(rows.len(), snap.links.iter().filter(|l| l.a == l0.a || l.b == l0.a).count());
        assert!(rows.iter().all(|r| r.peer != l0.a));
        assert!(rows.iter().all(|r| r.title != "(chat gone)" && r.max_budget >= r.budget));
        assert!(talking_rows(&snap, "nobody").is_empty());
        let any = snap.plans.projects.iter().flat_map(|(p, m)| m.keys().map(move |a| (p.clone(), a.clone()))).next().expect("demo has plan parts");
        let pr = plan_rows(&snap, &any.0, &any.1);
        assert!(!pr.is_empty());
        assert_eq!(can_plan_next(&pr), pr.iter().any(|r| r.state == PartState::Todo));
        assert!(plan_rows(&snap, "x", "y").is_empty() && !can_plan_next(&[]));
    }

    #[test]
    fn facts_for_demo_chat() {
        let (snap, _, st, _) = demo();
        let s = snap.sessions.iter().find(|s| Some(&s.session_id) == st.sel_chat.as_ref()).unwrap();
        let f = facts(s, false, home_demo::NOW);
        assert_eq!(f[0].0, "Status");
        assert!(f.iter().all(|(_, v)| !v.is_empty()));
    }

    #[test]
    fn plan_key_only_for_chat_and_area() {
        assert_eq!(Subject::Project("p".into()).plan_key(), None);
        assert_eq!(Subject::Area { project: "p".into(), area: "a".into() }.plan_key(), Some(("p", "a")));
        assert_eq!(Subject::None.plan_key(), None);
        assert_eq!(draft_key_plan("p", "a"), "plan:p|a");
    }

    #[test]
    fn head_facts_line() {
        let model = crate::util::pretty_model("claude-opus-4-7");
        assert_eq!(head_facts("Project Hole", "UI and sound", Some("claude-opus-4-7"), Some(5.4), Some("$0.52".into())), format!("Project Hole › UI and sound  ·  {model}  ·  5% ctx  ·  $0.52"));
        // Unknown parts are left out, and no area means no "›".
        assert_eq!(head_facts("Clipper", "", None, None, Some("12.4M tokens".into())), "Clipper  ·  12.4M tokens");
        assert_eq!(head_facts("", "", Some(""), Some(41.6), None), "42% ctx");
        assert_eq!(head_facts("", "", None, None, None), "");
    }
}
