//! The Code tab of a chat: left the files it edited and the project's tree, right one of them whole, to type in (`editor.rs`). `Desk` holds the
//! open files (one text per file, whichever chat shows it) and what happens when a file changes on disk under unsaved text: both stay, side by
//! side, until the user picks one. No IO here: `backend/files.rs` reads, watches and saves. Also `live_box`, the chat feed's small live view.
use super::*;
use crate::backend::files::{tree_of, unsaved_file, Ask, Disk, Enc, Files, Got, Read, Saved, Tree};
use crate::code::FileSum;
use editor::Editor;
use std::sync::Mutex;

/// View state kept between frames: per chat the file the user picked (none = Claude's) and which list shows, the open files, and how far the live
/// call has been typed out.
#[derive(Clone, Debug, Default)]
pub struct CodeUi { pick: HashMap<String, String>, project: HashSet<String>, typed: HashMap<String, Typed>, /** Folders of the tree that are open. */ unfolded: HashSet<String>,
    real: Arc<Mutex<Desk>>,
    /// Demo and public mode: made-up files, and nothing asks for the disk (`files` is None).
    fake: Option<(String, Arc<Mutex<Desk>>)>,
    files: Option<Arc<Files>> }

/// A text of the last run that was never saved, until its file has been read. `base` = the hash of what it was typed over (None: no file).
#[derive(Debug)]
struct Kept { raw: String, base: Option<u64>, enc: Enc }
/// What the file holds now, while the user has unsaved text over something older. `disk` None = nothing that can be shown (`say`).
#[derive(Debug)]
struct Clash { disk: Option<Arc<Disk>>, there: bool, say: String, ed: Editor }
#[derive(Debug, Default)]
struct Doc { path: String, ed: Option<Editor>, /** The text's base is a file, not "there is none". */ there: bool, /** Why there is no text to show. */ say: Option<String>, kept: Option<Kept>, clash: Option<Clash>,
    /// The text on its way to the disk, and whether Ctrl+S came again meanwhile.
    saving: Option<Arc<Disk>>, again: bool, err: Option<String>, seen: Option<Instant> }
impl Doc {
    fn unsaved(&self) -> bool { self.kept.is_some() || self.ed.as_ref().is_some_and(|e| e.text.dirty()) }
    fn base(&self) -> Option<u64> { self.ed.as_ref().filter(|_| self.there).map(|e| e.text.base().hash) }
}

/// The open files, by normalised path.
#[derive(Debug, Default)]
struct Desk { docs: HashMap<String, Doc>, trees: HashMap<String, Arc<Tree>>, tree_asked: HashMap<String, Instant>, sent: Vec<String>, asked: Option<Instant>, loaded: bool, wrote: (Vec<(String, u64, Option<u64>)>, Option<Instant>) }

const GONE: &str = "This file isn't there (any more).";
impl Desk {
    fn got(&mut self, g: Got) {
        match g {
            Got::Tree(dir, t) => { self.trees.insert(norm_path(&dir), t); }
            Got::Read(p, r) => self.read(&norm_path(&p), r),
            Got::Saved(p, s) => {
                let k = norm_path(&p);
                let Some(d) = self.docs.get_mut(&k) else { return };
                let sent = d.saving.take();
                match s {
                    Saved::Done(hash) => if let (Some(s), Some(e)) = (sent, &mut d.ed) { e.text.saved(Arc::new(Disk { hash, ..(*s).clone() })); (d.there, d.clash, d.err) = (true, None, None); },
                    Saved::Clash(r) => { d.again = false; if let Read::Busy(e) = &r { d.err = Some(e.clone()); } self.read(&k, r); }
                    Saved::Failed(e) => { d.again = false; d.err = Some(e); }
                }
            }
        }
    }
    /// What the file holds now. Unsaved text is never touched here.
    fn read(&mut self, k: &str, r: Read) {
        let Some(d) = self.docs.get_mut(k) else { return };
        let (disk, there) = match r {
            Read::Text(t) => (t, true),
            Read::Gone => (Arc::new(Disk { hash: 0, raw: String::new(), enc: d.ed.as_ref().map_or(Enc::Utf8, |e| e.text.base().enc) }), false),
            Read::Busy(e) => { if d.ed.is_none() { d.say = Some(format!("{e}. Trying again.")); } return; }
            Read::No(e) => {
                if d.ed.as_ref().is_some_and(|e| e.text.dirty()) { let ed = Editor::new("", Arc::new(Disk { hash: 0, raw: String::new(), enc: Enc::Utf8 })); d.clash = Some(Clash { disk: None, there: true, say: e, ed }); } else { (d.ed, d.clash, d.say) = (None, None, Some(e)); }
                return;
            }
        };
        let path = d.path.clone();
        let Some(e) = &mut d.ed else {
            let kept = d.kept.take();
            if kept.is_none() && !there { d.say = Some(GONE.into()); return; }
            let mut e = Editor::new(&path, disk.clone());
            if let Some(k) = kept {
                e.reload(&path, Arc::new(Disk { hash: 0, raw: k.raw, enc: k.enc }));
                e.text.saved(disk.clone());
                if e.text.dirty() && k.base != there.then_some(disk.hash) {
                    // (It stays typed over what it was typed over: that is what is kept for the next restart, too.)
                    e.text.saved(Arc::new(Disk { hash: k.base.unwrap_or(0), raw: disk.raw.clone(), enc: k.enc }));
                    (d.ed, d.there, d.say) = (Some(e), k.base.is_some(), None);
                    d.clash = Some(Clash { ed: Editor::new(&path, disk.clone()), disk: Some(disk), there, say: String::new() });
                    return;
                }
            }
            (d.ed, d.there, d.say) = (Some(e), there, None);
            return;
        };
        if there == d.there && (!there || disk.hash == e.text.base().hash) { if d.clash.take().is_some() && there { e.text.saved(disk); } return; }
        if !e.text.dirty() {
            d.clash = None;
            if there { e.reload(&path, disk); d.there = true; } else { (d.ed, d.say) = (None, Some(GONE.into())); }
        } else if there && e.text.raw() == disk.raw { e.text.saved(disk); (d.there, d.clash) = (true, None); } else {
            // (Its scroll stays when the file changes once more.)
            let ed = match d.clash.take() { Some(mut c) if c.disk.is_some() => { c.ed.reload(&path, disk.clone()); c.ed } _ => Editor::new(&path, disk.clone()) };
            d.clash = Some(Clash { disk: Some(disk), there, say: String::new(), ed });
        }
    }
    /// "Keep mine": the text stays, now typed over what the file holds; Ctrl+S writes it.
    fn keep(&mut self, k: &str) {
        let Some(d) = self.docs.get_mut(k) else { return };
        if let (Some(Clash { disk: Some(disk), there, .. }), Some(e)) = (d.clash.take_if(|c| c.disk.is_some()), &mut d.ed) { e.text.saved(disk); d.there = there; }
    }
    /// "Take Claude's": the file's text comes in as one undo step.
    fn theirs(&mut self, k: &str) {
        let Some(d) = self.docs.get_mut(k) else { return };
        let Some(c) = d.clash.take() else { return };
        match (c.disk, &mut d.ed) { (Some(disk), Some(e)) => { e.reload(&d.path, disk); d.there = c.there; } _ => (d.ed, d.say) = (None, Some(c.say)) }
    }
    /// Ctrl+S: what to write, if there is something and nothing to pick first.
    fn save(&mut self, k: &str) -> Option<Ask> {
        let d = self.docs.get_mut(k)?;
        if d.clash.is_some() { return None; }
        if d.saving.is_some() { d.again = true; return None; }
        let (base, e) = (d.base(), d.ed.as_ref().filter(|e| e.text.dirty())?);
        let s = Arc::new(Disk { hash: 0, raw: e.text.raw(), enc: e.text.base().enc });
        (d.saving, d.again, d.err) = (Some(s.clone()), false, None);
        Some(Ask::Save { path: d.path.clone(), base, raw: s.raw.clone(), enc: s.enc })
    }
    fn unsaved_sig(&self) -> Vec<(String, u64, Option<u64>)> { let mut v: Vec<_> = self.docs.iter().filter(|(_, d)| d.unsaved()).map(|(k, d)| (k.clone(), d.ed.as_ref().map_or(0, |e| e.text.version), d.kept.as_ref().map_or(d.base(), |k| k.base))).collect(); v.sort(); v }
    fn to_json(&self) -> Value {
        json!({ "files": self.docs.values().filter(|d| d.unsaved()).map(|d| { let (raw, base, enc) = match (&d.kept, &d.ed) { (None, Some(e)) => (e.text.raw(), d.base(), e.text.base().enc), (k, _) => k.as_ref().map_or_else(|| (String::new(), None, Enc::Utf8), |k| (k.raw.clone(), k.base, k.enc)) };
            json!({ "path": d.path, "base": base, "enc": Enc::ALL.iter().position(|e| *e == enc), "raw": raw }) }).collect::<Vec<_>>() })
    }
    fn load(&mut self, v: &Value) {
        for f in v["files"].as_array().into_iter().flatten() {
            let (Some(path), Some(raw)) = (f["path"].as_str(), f["raw"].as_str()) else { continue };
            let enc = f["enc"].as_u64().and_then(|i| Enc::ALL.get(i as usize)).copied().unwrap_or(Enc::Utf8);
            self.docs.entry(norm_path(path)).or_insert_with(|| Doc { path: path.into(), kept: Some(Kept { raw: raw.into(), base: f["base"].as_u64(), enc }), ..Default::default() });
        }
    }
}

/// The live call typed out character by character: (tool_use id, characters shown, last frame's time in s).
#[derive(Clone, Debug, Default)]
struct Typed { id: String, shown: f64, t: f64 }

/// Typing speed floor (characters a second) and how far behind Claude the typing may fall (s): it speeds up to stay within that.
const TYPE_CPS: f64 = 90.0;
const TYPE_LAG: f64 = 0.35;

/// Characters shown after `dt` seconds, typing toward `total` (pure).
fn type_step(shown: f64, total: usize, dt: f64) -> f64 {
    let left = (total as f64 - shown).max(0.0);
    (shown + (left / TYPE_LAG).max(TYPE_CPS) * dt.max(0.0)).min(total as f64)
}

/// `code` without its last `hide` characters.
fn cut_tail(code: &str, hide: usize) -> &str {
    if hide == 0 { return code; }
    match code.char_indices().rev().nth(hide - 1) { Some((i, _)) => &code[..i], None => "" }
}

impl CodeUi {
    /// Drop a chat's typing state once its live call is gone (the next call types from the start).
    pub fn forget_typed(&mut self, chat: &str) { self.typed.remove(chat); }

    /// The live call as far as it has been typed out (a copy with the untyped tail cut off). Asks for frames until it has caught up.
    fn typed(&mut self, ui: &egui::Ui, chat: &str, l: &crate::chat::LiveView) -> crate::chat::LiveView {
        let now = ui.input(|i| i.time);
        let t = self.typed.entry(chat.to_string()).or_default();
        // A new call (or MultiEdit's next edit, shorter than what was shown): type from the start, unless the tab opened on a call
        // already well under way, which shows as it is.
        if t.id != l.id || t.shown > l.total as f64 { *t = Typed { id: l.id.clone(), shown: if t.id != l.id && l.total > 400 { l.total as f64 } else { 0.0 }, t: now }; }
        t.shown = type_step(t.shown, l.total, now - t.t);
        t.t = now;
        let hide = l.total - (t.shown as usize).min(l.total);
        let mut v = l.clone();
        if hide > 0 {
            v.code = cut_tail(&l.code, hide).to_string();
            v.lines = l.lines - l.code.matches('\n').count() + v.code.matches('\n').count();
            v.written = None; // still typing: the cursor stays
            ui.ctx().request_repaint();
        }
        v
    }
}

const ROW: f32 = 18.0;

impl CodeUi {
    /// Each frame, before anything is drawn: take what the disk's threads found, keep the files on screen watched, and unsaved text on disk.
    /// `fake` = the demo's name, or "public".
    pub fn tick(&mut self, ctx: &egui::Context, b: &Backend, fake: Option<&str>) {
        if let Some(n) = fake { self.files = None; if self.fake.as_ref().is_none_or(|f| f.0 != n) { self.fake = Some((n.into(), Default::default())); } return; }
        self.fake = None;
        let files = self.files.get_or_insert_with(|| b.files.clone());
        let desk = &mut *self.real.lock().unwrap();
        if !desk.loaded { desk.loaded = true; if let Some(v) = b.unsaved_code.lock().unwrap().take() { desk.load(&v); } }
        for g in files.take() { desk.got(g); }
        for (k, clean) in desk.docs.iter().map(|(k, d)| (k.clone(), d.clash.is_some() && !d.unsaved())).collect::<Vec<_>>() {
            if clean { desk.theirs(&k); } // (typed back to what it was: nothing of the user's is left to pick)
            if desk.docs[&k].again && desk.docs[&k].saving.is_none() { if let Some(a) = desk.save(&k) { files.ask(a); } else { desk.docs.get_mut(&k).unwrap().again = false; } }
        }
        let mut want: Vec<String> = desk.docs.values().filter(|d| d.seen.is_some_and(|t| t.elapsed() < Duration::from_millis(2500))).map(|d| d.path.clone()).collect();
        want.sort();
        if want.is_empty() { desk.sent.clear(); } else if want != desk.sent || desk.asked.is_none_or(|t| t.elapsed() > Duration::from_millis(900)) { files.ask(Ask::Watch(want.clone())); (desk.sent, desk.asked) = (want, Some(Instant::now())); }
        // Files nobody looked at for long make room (never one with unsaved text).
        while desk.docs.len() > 60 { let Some(k) = desk.docs.iter().filter(|(_, d)| !d.unsaved() && d.saving.is_none() && d.seen.is_none_or(|t| t.elapsed().as_secs() > 60)).min_by_key(|(_, d)| d.seen).map(|(k, _)| k.clone()) else { break }; desk.docs.remove(&k); }
        if crate::backend::PASSIVE.load(SeqCst) { return; }
        let sig = desk.unsaved_sig();
        if sig == desk.wrote.0 { return; }
        if desk.wrote.1.is_some_and(|t| t.elapsed() < Duration::from_millis(700)) { ctx.request_repaint_after(Duration::from_millis(300)); return; }
        write_later(unsaved_file(), desk.to_json());
        desk.wrote = (sig, Some(Instant::now()));
    }
}

const LIST_W: f32 = 250.0;
const FILE_H: f32 = 27.0;

/// One row of the two lists: a name, line counts, and the dot where Claude is. A path that doesn't fit loses its first folders, never its name.
fn file_row(ui: &mut egui::Ui, name: &str, indent: f32, color: Color32, on: bool, stats: &[(String, Color32)], dot: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), FILE_H), Sense::click());
    let p = ui.painter();
    if on { p.rect_filled(r, 6.0, PANEL3); } else if resp.hovered() { p.rect_filled(r, 6.0, PANEL2); }
    let mut right = r.right() - 9.0;
    if dot { p.circle_filled(egui::pos2(right - 3.5, r.center().y), 3.5, ACCENT); right -= 15.0; }
    for (s, c) in stats.iter().rev() { right -= p.text(egui::pos2(right, r.center().y), egui::Align2::RIGHT_CENTER, s, egui::FontId::proportional(12.0), *c).width() + 7.0; }
    let (x, font, c) = (r.left() + 9.0 + indent, egui::FontId::proportional(13.5), if on { *TEXT } else { color });
    let (mut rest, mut g) = (name, p.layout_no_wrap(name.to_string(), font.clone(), c));
    while x + g.size().x > right { let Some((_, tail)) = rest.split_once('/') else { break }; rest = tail; g = p.layout_no_wrap(format!("…/{tail}"), font.clone(), c); }
    p.with_clip_rect(egui::Rect::from_min_max(r.min, egui::pos2(right, r.bottom())).intersect(p.clip_rect())).galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, c);
    resp
}
fn words(ui: &egui::Ui, r: egui::Rect, s: &str) { let g = ui.painter().layout(s.to_string(), egui::FontId::proportional(14.0), *DIM, (r.width() - 44.0).max(60.0)); ui.painter_at(r).galley(r.min + Vec2::new(22.0, 8.0), g, *DIM); }

pub fn show(ui: &mut egui::Ui, snap: &Snapshot, st: &mut CodeUi, chat: &str, cwd: &str, live: Option<&crate::chat::LiveView>) {
    let edits = snap.code.get(chat).cloned().unwrap_or_default();
    let full = |p: &str| if std::path::Path::new(p).is_absolute() { p.to_string() } else { format!("{}\\{}", cwd.trim_end_matches(['\\', '/']), p.replace('/', "\\")) };
    let live = live.filter(|l| writes_file(l)).and_then(|l| l.path.as_deref()).map(full);
    let mut files: Vec<FileSum> = crate::code::files(&edits).into_iter().map(|f| FileSum { path: full(&f.path), ..f }).collect();
    // The file being written right now, before the transcript has the call.
    if let Some(p) = &live { if !files.iter().any(|f| norm_path(&f.path) == norm_path(p)) { files.insert(0, FileSum { path: p.clone(), ..Default::default() }); } }
    let busy = st.fake.is_some() || live.is_some() || snap.sessions.iter().any(|s| s.session_id == chat && s.level == Level::Busy);
    let claude = live.clone().or_else(|| files.first().map(|f| f.path.clone()));
    let at = claude.as_deref().filter(|_| busy).map(norm_path);
    let (desk, io) = match &st.fake { Some((name, d)) => { fake_fill(&mut d.lock().unwrap(), name, cwd, &files); if name == "code-project" { for d in ["src", "tests"] { st.unfolded.insert(norm_path(&full(d))); } st.project.insert(chat.into()); } (d.clone(), None) } None => (st.real.clone(), st.files.clone()) };
    let desk = &mut *desk.lock().unwrap();
    ui.ctx().request_repaint_after(Duration::from_secs(1)); // the watch on the file ends without a frame now and then

    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    ui.painter().rect(area, 10.0, PANEL, Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    let split = area.left() + LIST_W.min(area.width() * 0.4);
    ui.painter().vline(split, area.y_range(), Stroke::new(1.0, LINE));

    // ---- the two lists
    let mut picked = None;
    let cur = st.pick.get(chat).cloned().or(claude.clone());
    let cur_key = cur.as_deref().map(norm_path);
    let left = egui::Rect::from_min_max(area.min + Vec2::splat(10.0), egui::pos2(split - 10.0, area.top() + 38.0));
    for (i, label) in [format!("Edited {}", files.len()), "Project".to_string()].into_iter().enumerate() {
        let w = (left.width() - 4.0) / 2.0;
        let r = egui::Rect::from_min_size(left.min + Vec2::new(i as f32 * (w + 4.0), 0.0), Vec2::new(w, 28.0));
        let (on, resp) = (st.project.contains(chat) == (i == 1), ui.interact(r, ui.make_persistent_id(("code-list", chat, i)), Sense::click()));
        if on { ui.painter().rect_filled(r, 7.0, PANEL3); } else if resp.hovered() { ui.painter().rect_filled(r, 7.0, PANEL2); }
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(13.5), if on { *TEXT } else { *DIM });
        if resp.clicked() { if i == 1 { st.project.insert(chat.into()); } else { st.project.remove(chat); } }
    }
    let project = st.project.contains(chat);
    let root = norm_path(cwd);
    if project { if let Some(io) = &io { if desk.tree_asked.get(&root).is_none_or(|t| t.elapsed() > Duration::from_secs(10)) { desk.tree_asked.insert(root.clone(), Instant::now()); io.ask(Ask::Tree(cwd.into())); } } }
    let list = egui::Rect::from_min_max(egui::pos2(area.left() + 6.0, left.bottom() + 8.0), egui::pos2(split - 6.0, area.bottom() - 6.0));
    let unsaved = |p: &str| if desk.docs.get(&norm_path(p)).is_some_and(Doc::unsaved) { " ●" } else { "" };
    ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let say = |ui: &mut egui::Ui, s: &str| { ui.add_space(4.0); ui.label(RichText::new(s).size(13.0).color(DIM2)); };
        let scroll = egui::ScrollArea::vertical().id_salt(("code-files", chat, project)).auto_shrink([false, false]);
        if !project {
            if files.is_empty() { return say(ui, "Nothing yet"); }
            scroll.show_rows(ui, FILE_H, files.len(), |ui, range| for f in &files[range] {
                let k = norm_path(&f.path);
                let stats: Vec<_> = [(f.added > 0).then(|| (format!("+{}", f.added), OK)), (f.removed > 0).then(|| (format!("−{}", f.removed), BAD))].into_iter().flatten().collect();
                let r = file_row(ui, &format!("{}{}", crate::code::short_path(&f.path, cwd), unsaved(&f.path)), 0.0, *DIM, cur_key.as_ref() == Some(&k), &stats, at.as_ref() == Some(&k));
                let failed = if f.failed > 0 { format!("\n{} failed", f.failed) } else { String::new() };
                if r.on_hover_text(format!("{}\n{} edits{failed}", f.path, f.edits.len())).clicked() { picked = Some(f.path.clone()); }
            });
            return;
        }
        let Some(t) = desk.trees.get(&root) else { return say(ui, "Looking…") };
        if let Some(n) = &t.note { say(ui, n); ui.add_space(4.0); }
        if t.nodes.is_empty() { return say(ui, "No files here"); }
        let (mut rows, mut i) = (vec![], 0);
        while let Some(n) = t.nodes.get(i) { let k = norm_path(&full(&n.path)); let open = !n.dir || st.unfolded.contains(&k); i = if open { i + 1 } else { n.end }; rows.push((n, k, open)); }
        scroll.show_rows(ui, FILE_H, rows.len(), |ui, range| for (n, k, open) in &rows[range] {
            // On a folder that is shut the dot says: Claude is somewhere in here.
            let here = at.as_ref().is_some_and(|a| if n.dir { !open && a.strip_prefix(k.as_str()).is_some_and(|r| r.starts_with('\\')) } else { a == k });
            let name = if n.dir { n.name.clone() } else { format!("{}{}", n.name, unsaved(&full(&n.path))) };
            let r = file_row(ui, &name, 14.0 + n.depth as f32 * 14.0, if n.dir { *DIM2 } else { *DIM }, !n.dir && cur_key.as_ref() == Some(k), &[], here);
            if n.dir { let c = egui::pos2(r.rect.left() + 13.0 + n.depth as f32 * 14.0, r.rect.center().y); let v = if *open { [Vec2::new(-3.5, -2.0), Vec2::new(0.0, 2.0), Vec2::new(3.5, -2.0)] } else { [Vec2::new(-2.0, -3.5), Vec2::new(2.0, 0.0), Vec2::new(-2.0, 3.5)] }; ui.painter().line(v.iter().map(|v| c + *v).collect(), Stroke::new(1.3, *DIM2)); }
            if r.clicked() { if !n.dir { picked = Some(full(&n.path)); } else if *open { st.unfolded.remove(k); } else { st.unfolded.insert(k.clone()); } }
        });
    });

    // ---- the file
    let right = egui::Rect::from_min_max(egui::pos2(split + 1.0, area.top() + 1.0), area.max - Vec2::splat(1.0));
    let body = egui::Rect::from_min_max(egui::pos2(right.left(), right.top() + 48.0), right.max);
    if let Some(p) = picked { st.pick.insert(chat.into(), p); ui.ctx().request_repaint(); }
    let (Some(path), Some(k)) = (cur, cur_key) else { return words(ui, body, "No code changes in this chat yet. Files Claude writes or edits show up here; the others are under Project.") };
    if !desk.docs.contains_key(&k) { desk.docs.insert(k.clone(), Doc { path: path.clone(), ..Default::default() }); ui.ctx().request_repaint(); }
    let d = desk.docs.get_mut(&k).unwrap();
    if d.seen.is_none_or(|t| t.elapsed() > Duration::from_millis(2500)) { ui.ctx().request_repaint(); } // (watched from the next frame on)
    d.seen = Some(Instant::now());
    let mut x = right.right() - 14.0;
    if busy && claude.is_some() {
        let follow = !st.pick.contains_key(chat);
        let other = claude.as_deref().filter(|c| norm_path(c) != k).map(|c| format!(" in {}", basename(c))).unwrap_or_default();
        let text = if follow { "● Following Claude".to_string() } else { format!("Back to Claude{other}") };
        let g = ui.painter().layout_no_wrap(text, if follow { egui::FontId::proportional(13.5) } else { semibold(13.5) }, if follow { OK } else { *ON_ACCENT });
        let r = egui::Rect::from_min_size(egui::pos2(x - g.size().x - 26.0, right.top() + 9.0), Vec2::new(g.size().x + 26.0, 30.0));
        if !follow {
            ui.painter().rect_filled(r, 8.0, ACCENT);
            if ui.interact(r, ui.make_persistent_id(("code-follow", chat)), Sense::click()).on_hover_text("Go with Claude from file to file again").clicked() { st.pick.remove(chat); ui.ctx().request_repaint(); }
        }
        ui.painter().galley(egui::pos2(r.left() + 13.0, r.center().y - g.size().y / 2.0), g, OK);
        x = r.left() - 10.0;
    }
    let name = format!("{}{}", crate::code::short_path(&path, cwd), if d.unsaved() { " ●" } else { "" });
    let head = ui.painter_at(egui::Rect::from_min_max(right.min, egui::pos2(x, body.top())));
    let r = head.text(egui::pos2(right.left() + 22.0, right.top() + 24.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), *DIM);
    let (note, c) = match &d.err { Some(e) => (format!("Not saved: {e}"), BAD), None if d.ed.is_some() && !d.there && d.clash.is_none() => (GONE.to_string(), *DIM2), None => (String::new(), *DIM2) };
    let nr = head.text(egui::pos2(r.right() + 14.0, r.center().y), egui::Align2::LEFT_CENTER, &note, egui::FontId::proportional(12.5), c);
    if !note.is_empty() { ui.interact(nr, ui.make_persistent_id(("code-note", chat)), Sense::hover()).on_hover_text(&note); }
    let Some(e) = &mut d.ed else {
        let say = if live.as_deref().map(norm_path).as_ref() == Some(&k) && d.say.as_deref() == Some(GONE) { "Claude is writing this new file. It shows here as soon as it is on disk." } else { d.say.as_deref().unwrap_or("Opening…") };
        return words(ui, body, say);
    };
    let (mut mine, mut settle) = (body, None);
    if let Some(c) = &mut d.clash {
        // The user's text on the left, the file's on the right, each with its button above it.
        let mid = body.center().x.round();
        let top = body.top() + 56.0;
        let what = if c.disk.is_none() { format!("{}. Your text is safe here but can't be saved over it.", c.say) } else if c.there { "Claude changed this file while you had unsaved text. Pick one; until then nothing is saved.".to_string() } else { "This file was deleted while you had unsaved text. Pick one; until then nothing is saved.".to_string() };
        ui.painter_at(body).text(body.min + Vec2::new(22.0, 6.0), egui::Align2::LEFT_CENTER, what, egui::FontId::proportional(12.5), YOU);
        for (i, (x0, x1)) in [(body.left(), mid), (mid, body.right())].into_iter().enumerate() {
            let r = egui::Rect::from_min_max(egui::pos2(x0 + 22.0, body.top() + 18.0), egui::pos2(x1 - 14.0, top - 4.0));
            let label = match (i, c.there) { (0, _) => "Yours", (_, true) => "On disk", _ => "Deleted" };
            ui.painter_at(r).text(r.left_center(), egui::Align2::LEFT_CENTER, label, semibold(13.0), *TEXT);
            if c.disk.is_none() { continue; }
            ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)), |ui| {
                let (text, tip) = if i == 0 { ("Keep mine", "Your text stays; Ctrl+S then writes it over the file") } else { ("Take Claude's", "Your text goes; Ctrl+Z brings it back") };
                if button(ui, text, Btn::Normal, true).on_hover_text(tip).clicked() { settle = Some(i == 0); }
            });
        }
        ui.painter().vline(mid, body.top() + 18.0..=body.bottom(), Stroke::new(1.0, LINE));
        mine = egui::Rect::from_min_max(egui::pos2(body.left(), top), egui::pos2(mid, body.bottom()));
        let other = egui::Rect::from_min_max(egui::pos2(mid + 1.0, top), body.max);
        let id = ui.make_persistent_id(("code-theirs", chat, &k));
        if c.disk.is_some() && c.there { ui.scope_builder(egui::UiBuilder::new().max_rect(other), |ui| editor::show(ui, &mut c.ed, id, true)); }
    }
    let id = ui.make_persistent_id(("code-mine", chat, &k));
    let out = ui.scope_builder(egui::UiBuilder::new().max_rect(mine), |ui| editor::show(ui, e, id, false)).inner;
    if out.edited { d.err = None; st.pick.entry(chat.into()).or_insert(path); }
    match settle { Some(true) => desk.keep(&k), Some(false) => desk.theirs(&k), None => {} }
    if out.save { if let Some(a) = desk.save(&k) { match (&io, a) { (Some(io), a) => io.ask(a), (None, Ask::Save { path, .. }) => desk.got(Got::Saved(path, Saved::Done(1))), _ => {} } } }
    if settle.is_some() || out.save { ui.ctx().request_repaint(); }
}

const DEMO_FILE: &str = "//! Recently used items, newest first.\nuse std::collections::HashSet;\n\npub const LIMIT: usize = 12;\n\npub struct Row { pub id: u64, pub label: String, pub when: f64 }\n\npub fn recent(items: Vec<Item>) -> Vec<Row> {\n    let mut seen = HashSet::new();\n    let mut out = Vec::with_capacity(items.len());\n    for it in items {\n        if it.hidden { continue; }\n        let key = (it.kind, it.name.to_lowercase());\n        if !seen.insert(key) { continue; }\n        out.push(Row { id: it.id, label: it.name.clone(), when: it.ts });\n    }\n    out.sort_by(|a, b| b.when.total_cmp(&a.when));\n    out.truncate(LIMIT);\n    out\n}\n\n// Größe – naïve │ 日本 │ a tab:\t│ a hidden letter:\u{200b}│\n";
/// Demo and public mode: the made-up project of a chat in `cwd`, with a text for each of its files. `CATZ_DEMO_FIND=<words>` opens the find bar on them.
fn fake_fill(desk: &mut Desk, name: &str, cwd: &str, edited: &[FileSum]) {
    let root = norm_path(cwd);
    if desk.trees.contains_key(&root) { return; }
    let mut all: Vec<String> = ["src/main.rs", "src/recent.rs", "src/ui/sidebar.rs", "src/theme.rs", "tests/recent.rs", "Cargo.toml", "README.md"].map(String::from).to_vec();
    for f in edited { let p = crate::code::short_path(&f.path, cwd); if !all.contains(&p) { all.push(p); } }
    for p in &all {
        let raw = match p.rsplit('.').next() { Some("rs") => DEMO_FILE, Some("toml") => "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n", _ => "# Demo project\nShows the items you used last.\n" };
        let disk = |raw: &str, hash| Arc::new(Disk { hash, raw: raw.into(), enc: Enc::Utf8 });
        let path = if std::path::Path::new(p).is_absolute() { p.clone() } else { format!("{}\\{}", cwd.trim_end_matches(['\\', '/']), p.replace('/', "\\")) };
        let k = norm_path(&path);
        let mut e = Editor::new(p, disk(raw, 1));
        if let Some(q) = std::env::var("CATZ_DEMO_FIND").ok().filter(|_| name.starts_with("code")) { e.find_now(&q); }
        desk.docs.insert(k.clone(), Doc { path, ed: Some(e), there: true, ..Default::default() });
        if name == "code-clash" && p == "src/recent.rs" {
            desk.docs.get_mut(&k).unwrap().ed.as_mut().unwrap().text.type_text("// my own note\n");
            desk.read(&k, Read::Text(disk(&raw.replace("LIMIT: usize = 12", "LIMIT: usize = 20").replace("        if it.hidden { continue; }\n", ""), 2)));
        }
    }
    desk.trees.insert(root, Arc::new(Tree { nodes: tree_of(&all), note: None }));
}

/// One editor line of a diff in row `r`: tint, sign at `gutter`, the code after it, and the typing cursor when `cursor`.
#[allow(clippy::too_many_arguments)]
fn code_line(p: &egui::Painter, r: egui::Rect, font: &egui::FontId, gutter: f32, sign: char, text: &str, tint: Option<Color32>, cursor: bool) {
    let y = r.center().y;
    let (fg, sc) = match sign { '-' => (Color32::from_rgb(0xf0, 0xc0, 0xc0), BAD), '+' => (*TEXT, OK), _ => (*DIM, *DIM2) };
    if let Some(c) = tint { p.rect_filled(r, 0.0, c); }
    p.text(egui::pos2(r.left() + gutter, y), egui::Align2::LEFT_CENTER, sign.to_string(), font.clone(), sc);
    let g = p.layout_no_wrap(text.replace('\t', "    "), font.clone(), fg);
    let x = r.left() + gutter + 16.0;
    p.galley(egui::pos2(x, y - g.size().y / 2.0), g.clone(), fg);
    if cursor { p.rect_filled(egui::Rect::from_min_size(egui::pos2(x + g.size().x + 1.0, y - 7.0), Vec2::new(7.0, 14.0)), 0.0, ACCENT); }
}

/// Lines of the live call the chat feed shows (the newest; the Code tab has all of it).
const FEED_LINES: usize = 14;

/// Whether a live call writes a file (what the Code tab and the chat feed stream).
pub fn writes_file(l: &crate::chat::LiveView) -> bool { l.path.is_some() && matches!(l.name.as_str(), "Write" | "Edit" | "MultiEdit" | "NotebookEdit") }

/// The file Claude is writing right now, typed out in a small editor box at the end of the chat feed (the same typing as the
/// Code tab, sharing its state): a header line, then the newest `FEED_LINES` lines with the cursor at the end.
pub fn live_box(ui: &mut egui::Ui, st: &mut CodeUi, chat: &str, cwd: &str, l: &crate::chat::LiveView, w: f32) {
    let v = st.typed(ui, chat, l);
    let numbered = matches!(v.name.as_str(), "Write" | "NotebookEdit");
    let mut rows: Vec<(char, &str, Option<usize>, bool)> = vec![];
    if let Some(old) = &v.old { for t in old.split('\n') { rows.push(('-', t, None, false)); } }
    let n = v.code.split('\n').count();
    for (j, t) in v.code.split('\n').enumerate() { rows.push(('+', t, numbered.then_some(v.first + j), j + 1 == n && v.written.is_none())); }
    let rows = &rows[rows.len().saturating_sub(FEED_LINES)..];
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, ROW * (rows.len() + 1) as f32 + 8.0), Sense::hover());
    let p = ui.painter_at(rect);
    let on = blink(ui, rect); // dot and cursor blink twice a second: frames only at the flips
    p.rect(rect, 8.0, PANEL, Stroke::new(1.0, LINE2), egui::StrokeKind::Inside);
    let head = egui::Rect::from_min_size(rect.min + Vec2::new(1.0, 1.0), Vec2::new(w - 2.0, ROW + 3.0));
    p.rect_filled(head, CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, alpha(BUSY, 0.14));
    let y = head.center().y;
    if on { p.circle_filled(egui::pos2(head.left() + 12.0, y), 3.5, BUSY); }
    let secs = ((now_ms() - v.written.unwrap_or(v.started)) / 1000.0).max(0.0);
    let verb = match (v.name.as_str(), v.written.is_none()) { ("Write", true) => "Writing", (_, true) => "Editing", _ => "Saving" };
    let path = crate::code::short_path(v.path.as_deref().unwrap_or(""), cwd);
    p.text(egui::pos2(head.left() + 24.0, y), egui::Align2::LEFT_CENTER, format!("{verb} {path}  ·  {} lines  ·  {}", v.lines, fmt_dur(secs)), egui::FontId::proportional(11.5), *TEXT);
    let font = egui::FontId::monospace(12.0);
    let gutter = 44.0;
    for (i, (sign, text, num, last)) in rows.iter().enumerate() {
        let r = egui::Rect::from_min_size(egui::pos2(rect.left() + 1.0, head.bottom() + 2.0 + i as f32 * ROW), Vec2::new(w - 2.0, ROW));
        if let Some(n) = num { p.text(egui::pos2(r.left() + 36.0, r.center().y), egui::Align2::RIGHT_CENTER, n.to_string(), font.clone(), *DIM2); }
        code_line(&p, r, &font, gutter, *sign, text, Some(if *sign == '-' { alpha(BAD, 0.12) } else { alpha(OK, 0.10) }), *last && on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_keeps_up_and_cuts_on_char_boundaries() {
        // A small backlog types at the floor speed; a big one catches up within the lag.
        assert!((type_step(0.0, 10, 0.05) - TYPE_CPS * 0.05).abs() < 1e-9);
        assert!(type_step(0.0, 1000, TYPE_LAG) >= 1000.0 * 0.99);
        assert_eq!(type_step(5.0, 10, 10.0), 10.0, "never past what was written");
        assert_eq!(type_step(5.0, 10, -1.0), 5.0);
        assert_eq!(cut_tail("ab\néz", 0), "ab\néz");
        assert_eq!(cut_tail("ab\néz", 2), "ab\n");
        assert_eq!(cut_tail("ab\néz", 9), "");
    }

    fn disk(raw: &str) -> Read { Read::Text(Arc::new(Disk { hash: raw.bytes().fold(7, |h, b| h * 31 % 1_000_003 + b as u64), raw: raw.into(), enc: Enc::Utf8 })) }
    fn open(raw: &str) -> Desk { let mut d = Desk::default(); d.docs.insert("a".into(), Doc { path: "a".into(), ..Default::default() }); d.read("a", disk(raw)); d }
    fn typed(d: &mut Desk, s: &str) { d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.type_text(s); }
    fn raw(d: &Desk) -> String { d.docs["a"].ed.as_ref().unwrap().text.raw() }

    #[test]
    fn a_file_changed_under_the_editor() {
        let mut d = open("one\n");
        d.read("a", disk("two\n")); assert_eq!((raw(&d).as_str(), d.docs["a"].unsaved()), ("two\n", false), "nothing typed: it follows the disk");
        typed(&mut d, "mine "); d.read("a", disk("claude\n"));
        assert_eq!(raw(&d), "mine two\n"); assert_eq!(d.docs["a"].clash.as_ref().unwrap().ed.text.raw(), "claude\n"); assert!(d.save("a").is_none(), "Ctrl+S waits for the choice");
        // Keep mine: saved over what is there now.
        d.keep("a"); let Read::Text(t) = disk("claude\n") else { panic!() };
        assert!(matches!(d.save("a"), Some(Ask::Save { base, raw, .. }) if base == Some(t.hash) && raw == "mine two\n"));
        typed(&mut d, "x"); assert!(d.save("a").is_none()); assert!(d.docs["a"].again); d.got(Got::Saved("a".into(), Saved::Done(5))); assert!(d.docs["a"].unsaved(), "typed on meanwhile"); assert_eq!(d.docs["a"].base(), Some(5));
        // The save finds another text; Take Claude's can be undone.
        assert!(d.save("a").is_some()); d.got(Got::Saved("a".into(), Saved::Clash(disk("later\n")))); assert!(d.docs["a"].clash.is_some());
        let mine = raw(&d); d.theirs("a"); assert_eq!((raw(&d).as_str(), d.docs["a"].unsaved()), ("later\n", false)); assert!(d.docs.get_mut("a").unwrap().ed.as_mut().unwrap().text.undo()); assert_eq!(raw(&d), mine);
        // Deleted: kept, and written as a new file.
        d.read("a", Read::Gone); assert!(d.docs["a"].clash.is_some()); d.keep("a"); assert!(matches!(d.save("a"), Some(Ask::Save { base: None, .. })));
        d.got(Got::Saved("a".into(), Saved::Failed("held".into()))); assert_eq!(d.docs["a"].err.as_deref(), Some("held")); assert!(d.docs["a"].unsaved());
        d.read("a", Read::No("Too big".into())); assert_eq!(raw(&d), mine); d.keep("a"); assert!(d.docs["a"].clash.is_some() && d.save("a").is_none(), "nothing to keep it over");
        let mut d = open("one\n"); d.read("a", Read::Gone); assert_eq!(d.docs["a"].say.as_deref(), Some(GONE));
    }
    #[test]
    fn unsaved_text_survives_a_restart() {
        let mut d = open("one\r\n"); typed(&mut d, "mine "); let v = d.to_json();
        let again = || { let mut n = Desk::default(); n.load(&serde_json::from_str(&v.to_string()).unwrap()); assert_eq!(n.to_json(), v, "also while its file isn't open"); n };
        let mut n = again(); n.read("a", disk("one\r\n")); assert_eq!((raw(&n).as_str(), n.docs["a"].unsaved(), n.docs["a"].clash.is_none()), ("mine one\r\n", true, true)); assert_eq!(n.to_json(), v);
        let mut n = again(); n.read("a", disk("claude")); assert!(n.docs["a"].clash.is_some()); assert_eq!(raw(&n), "mine one\r\n");
        // A clash that isn't settled is still one after the next restart.
        let mut m = Desk::default(); m.load(&n.to_json()); m.read("a", disk("claude")); assert!(m.docs["a"].clash.is_some());
        let mut n = again(); n.read("a", Read::Gone); assert!(n.docs["a"].clash.is_some()); n.theirs("a"); assert!(!n.docs["a"].unsaved());
    }
    /// The tab itself, headless, on made-up files: typing and picking end the following, and the two buttons settle a clash.
    #[test]
    fn the_tab_by_mouse_and_keys() {
        let ctx = egui::Context::default(); let mut fonts = egui::FontDefinitions::default(); let list = fonts.families[&egui::FontFamily::Proportional].clone();
        for f in ["semibold", "bold"] { fonts.families.insert(egui::FontFamily::Name(f.into()), list.clone()); } ctx.set_fonts(fonts);
        let mut snap = Snapshot::default(); snap.code = Arc::new([("c".to_string(), demo_code("C:\\demo"))].into());
        let mut st = CodeUi { fake: Some(("code-clash".into(), Default::default())), ..Default::default() };
        let mut frame = |st: &mut CodeUi, events: Vec<egui::Event>| { let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000.0, 600.0))), events, ..Default::default() }; let mut o = ctx.clone().run_ui(input, |ui| show(ui, &snap, st, "c", "C:\\demo", None)); o.textures_delta.clear(); };
        let mut click = |st: &mut CodeUi, x: f32, y: f32| { let (pos, b) = (egui::pos2(x, y), |pressed| egui::Event::PointerButton { pos: egui::pos2(x, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }); frame(st, vec![egui::Event::PointerMoved(pos)]); frame(st, vec![b(true)]); frame(st, vec![b(false)]); frame(st, vec![egui::Event::Text("q".into())]); };
        let k = norm_path("C:\\demo\\src\\recent.rs"); let desk = |st: &CodeUi| st.fake.as_ref().unwrap().1.clone();
        click(&mut st, 990.0, 5.0); assert!(st.pick.is_empty() && desk(&st).lock().unwrap().docs[&k].clash.is_some());
        click(&mut st, 400.0, 300.0); assert_eq!(st.pick["c"], "C:\\demo\\src\\recent.rs", "typing stays with the file");
        let r = desk(&st).lock().unwrap().docs[&k].clash.as_ref().unwrap().ed.text.raw(); click(&mut st, 800.0, 300.0); assert_eq!(desk(&st).lock().unwrap().docs[&k].clash.as_ref().unwrap().ed.text.raw(), r, "Claude's side is to read");
        let hit = (0..40).any(|i| { click(&mut st, 990.0 - i as f32 * 6.0, 68.0); desk(&st).lock().unwrap().docs[&k].clash.is_none() }); assert!(hit); assert_eq!(desk(&st).lock().unwrap().docs[&k].ed.as_ref().unwrap().text.raw(), r);
        click(&mut st, 100.0, 87.0); assert_eq!(st.pick["c"], "C:\\demo\\src\\ui\\sidebar.rs"); click(&mut st, 180.0, 24.0); assert!(st.project.contains("c"));
    }
}
