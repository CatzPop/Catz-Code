//! Images panel (home view's right side): type a prompt, optionally drop one reference picture, pick a size, run,
//! watch the job row and look through the gallery of recent results. Pure drawing + its own input state: it gets a
//! `Data` (jobs + results) and returns `Action`s; the backend that really talks to ComfyUI plugs in later.
//! `--shot --demo images` fills it with fake data (`demo()`).

use crate::look::*;
use crate::ui::{input_frame, ACCENT, ACCENT2, BAD, BUSY, DIM, DIM2, LINE, LINE2, TEXT};
use eframe::egui::{self, load::SizedTexture, Align, Color32, CornerRadius, Key, Layout, Margin, Rect, RichText, Sense, Stroke, Vec2};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{mpsc, Arc};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Size { Square, Wide, Tall }
impl Size {
    pub const ALL: [Size; 3] = [Size::Square, Size::Wide, Size::Tall];
    pub fn label(self) -> &'static str { match self { Size::Square => "Square", Size::Wide => "Wide", Size::Tall => "Tall" } }
    pub fn wh(self) -> (u32, u32) { match self { Size::Square => (1024, 1024), Size::Wide => (1664, 928), Size::Tall => (928, 1664) } }
}

/// The reference picture a run starts from. `image` is the downscaled copy (`attach::from_file`); a gallery result used as reference has only its `path`.
#[derive(Clone)]
pub struct RefPick { pub name: String, pub path: Option<String>, pub image: Option<crate::attach::Image> }

/// What the panel asks for; the caller does it.
#[derive(Clone)]
pub enum Action {
    Run { prompt: String, size: Size, denoise: Option<f32>, reference: Option<RefPick> },
    /// Open this file in its default app.
    Open(String),
}

#[derive(Clone, PartialEq, Debug)]
pub enum JobState { Queued, Running, Failed(String) }

#[derive(Clone, Debug)]
pub struct Job { pub id: u64, pub prompt: String, pub state: JobState, pub started_ms: f64, /** 0..1 when known. */ pub progress: Option<f32>, pub note: String }

#[derive(Clone, Debug)]
pub struct Item {
    pub id: u64, pub prompt: String, pub seed: u64, pub denoise: Option<f32>, pub size: (u32, u32), pub secs: f32,
    /// File name of the picture it was made from (changed pictures only).
    pub reference: Option<String>,
    /// Result file on the share (open / copy path act on it).
    pub path: String,
    /// Decoded once by whoever builds the data; the view only makes a texture of it.
    pub preview: Arc<egui::ColorImage>,
}

/// `ver` changes with every change of jobs or gallery (the backend uses it to know when to repaint).
#[derive(Clone, Default, Debug)]
pub struct Data { pub jobs: Vec<Job>, pub gallery: Vec<Item>, pub ver: u64 }

struct Ref { pick: RefPick, tex: egui::TextureHandle }

pub struct ImgView {
    prompt: String,
    size: Size,
    denoise: f32,
    reference: Option<Ref>,
    /// Gallery result shown big (its id).
    big: Option<u64>,
    error: Option<String>,
    data: Arc<Data>,
    tex: HashMap<u64, egui::TextureHandle>,
    tx: mpsc::Sender<Result<RefPick, String>>,
    rx: mpsc::Receiver<Result<RefPick, String>>,
    busy: Arc<AtomicUsize>,
    demo_set: bool,
}

impl Default for ImgView {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        ImgView { prompt: String::new(), size: Size::Square, denoise: 0.55, reference: None, big: None, error: None, data: Arc::new(Data::default()), tex: HashMap::new(), tx, rx, busy: Default::default(), demo_set: false }
    }
}

impl ImgView {
    pub fn set_data(&mut self, d: Arc<Data>) { self.data = d; }

    /// `--demo images`: swap in the fake jobs and results once.
    /// `with_ref` (`--demo images-ref`) also sets a reference picture (shows the denoise slider) and opens the first result big.
    pub fn use_demo(&mut self, ctx: &egui::Context, with_ref: bool) {
        if self.demo_set { return; }
        self.demo_set = true;
        self.data = Arc::new(demo());
        if self.prompt.is_empty() { self.prompt = "a lighthouse on a cliff at dusk, soft painterly light".into(); }
        if with_ref {
            self.big = self.data.gallery.first().map(|i| i.id);
            if let Some(it) = self.data.gallery.get(2).cloned() { self.set_reference(ctx, RefPick { name: "gen_00043.png".into(), path: Some(it.path.clone()), image: None }, (*it.preview).clone()); }
        }
    }

    /// Load a picture off the UI thread: `path` given, or None to ask with the file dialog first.
    fn load(&self, ctx: &egui::Context, path: Option<std::path::PathBuf>) {
        let (tx, busy, ctx) = (self.tx.clone(), self.busy.clone(), ctx.clone());
        busy.fetch_add(1, SeqCst);
        std::thread::spawn(move || {
            let path = path.or_else(|| rfd::FileDialog::new().add_filter("Pictures", crate::attach::EXTS).pick_file());
            if let Some(p) = path {
                let r = crate::attach::from_file(&p).map(|img| RefPick { name: img.name.clone(), path: Some(p.to_string_lossy().to_string()), image: Some(img) });
                let _ = tx.send(r);
            }
            busy.fetch_sub(1, SeqCst);
            ctx.request_repaint();
        });
    }

    fn set_reference(&mut self, ctx: &egui::Context, pick: RefPick, thumb: egui::ColorImage) {
        let tex = ctx.load_texture(format!("images-ref-{}", pick.name), thumb, egui::TextureOptions::LINEAR);
        self.reference = Some(Ref { pick, tex });
        self.error = None;
    }

    fn texture(&mut self, ctx: &egui::Context, it: &Item) -> egui::TextureHandle {
        self.tex.entry(it.id).or_insert_with(|| ctx.load_texture(format!("images-{}", it.id), (*it.preview).clone(), egui::TextureOptions::LINEAR)).clone()
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> Vec<Action> {
        let mut acts = Vec::new();
        let ctx = ui.ctx().clone();
        let data = self.data.clone();
        // A picture dropped on the window becomes the reference (the first picture of the drop; the rest are ignored).
        let (dropped, hovering) = ui.input(|i| (i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>(), !i.raw.hovered_files.is_empty()));
        if let Some(p) = dropped.iter().find(|p| crate::attach::is_image_path(p)) { self.load(&ctx, Some(p.clone())); }
        else if !dropped.is_empty() { self.error = Some("That isn't a picture I can read (png, jpg, gif, webp, bmp).".into()); }
        while let Ok(r) = self.rx.try_recv() {
            match r {
                Ok(pick) => { let thumb = pick.image.as_ref().map(|i| i.thumb.clone()).unwrap_or_else(|| egui::ColorImage::filled([1, 1], Color32::GRAY)); self.set_reference(&ctx, pick, thumb); }
                Err(e) => self.error = Some(e),
            }
        }
        if self.busy.load(SeqCst) > 0 { ctx.request_repaint_after(std::time::Duration::from_millis(100)); }
        if data.jobs.iter().any(|j| !matches!(j.state, JobState::Failed(_))) { ctx.request_repaint_after(std::time::Duration::from_secs(1)); } // elapsed time ticks

        egui::ScrollArea::vertical().id_salt("images").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(22, 18)).show(ui, |ui| {
                ui.label(RichText::new("Images").font(bold(21.0)).color(TEXT));
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new("Made on your own ComfyUI. Drop a picture to change it instead of starting from nothing.").size(12.0).color(DIM)).wrap());
                ui.add_space(14.0);
                self.prompt_box(ui, &mut acts);
                ui.add_space(12.0);
                self.options(ui, hovering, &mut acts);
                if let Some(e) = self.error.clone() { ui.add_space(6.0); ui.add(egui::Label::new(RichText::new(e).size(12.0).color(BAD)).wrap()); }
                if !data.jobs.is_empty() {
                    ui.add_space(16.0);
                    caps(ui, "In progress", DIM);
                    ui.add_space(6.0);
                    for j in &data.jobs { job_row(ui, j); ui.add_space(6.0); }
                }
                ui.add_space(18.0);
                self.gallery(ui, &data, &mut acts);
            });
        });
        acts
    }

    fn prompt_box(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let id = egui::Id::new("images_prompt");
        let focused = ui.memory(|m| m.has_focus(id));
        let mut enter = false;
        input_frame(focused, 14, Margin { left: 12, right: 10, top: 8, bottom: 8 }).show(ui, |ui| {
            let te = egui::TextEdit::multiline(&mut self.prompt).id(id).hint_text("Describe the picture…  (Enter to run, Shift+Enter for a new line)")
                .desired_rows(3).desired_width(f32::INFINITY).frame(egui::Frame::NONE).return_key(Some(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, Key::Enter)));
            let r = ui.add(te);
            if r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift) { enter = true; }
        });
        if enter { self.run(acts); }
    }

    fn run(&mut self, acts: &mut Vec<Action>) {
        if self.prompt.trim().is_empty() { self.error = Some("Write what the picture should show first.".into()); return; }
        self.error = None;
        let reference = self.reference.as_ref().map(|r| r.pick.clone());
        acts.push(Action::Run { prompt: self.prompt.trim().to_string(), size: self.size, denoise: reference.is_some().then_some(self.denoise), reference });
    }

    /// Drop zone on the left; size, denoise (only with a picture) and Run on the right.
    fn options(&mut self, ui: &mut egui::Ui, hovering: bool, acts: &mut Vec<Action>) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(14.0, 8.0);
            self.drop_zone(ui, hovering);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 8.0);
                caps(ui, "Size", DIM);
                ui.horizontal_wrapped(|ui| {
                    for s in Size::ALL {
                        let (w, h) = s.wh();
                        if chip(ui, s.label(), self.size == s, None).on_hover_text(format!("{w} × {h}")).clicked() { self.size = s; }
                    }
                });
                if self.reference.is_some() {
                    ui.add_space(2.0);
                    caps(ui, "How much to change", DIM);
                    ui.spacing_mut().slider_width = (ui.available_width() - 70.0).clamp(100.0, 260.0);
                    ui.add(egui::Slider::new(&mut self.denoise, 0.2..=1.0).fixed_decimals(2)).on_hover_text("Low keeps the picture almost as it is, high repaints most of it");
                }
                ui.add_space(4.0);
                if button(ui, if self.reference.is_some() { "Change picture" } else { "Make picture" }, Btn::Primary, false).clicked() { self.run(acts); }
            });
        });
    }

    fn drop_zone(&mut self, ui: &mut egui::Ui, hovering: bool) {
        let side = 118.0;
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
        let hot = hovering || resp.hovered();
        let p = ui.painter();
        p.rect_filled(rect, 12.0, if hot { white(0.06) } else { white(0.025) });
        match &self.reference {
            Some(r) => {
                let [w, h] = r.tex.size();
                let fit = fit_in(rect.shrink(4.0), w as f32, h as f32);
                egui::Image::new(SizedTexture::new(r.tex.id(), fit.size())).corner_radius(8.0).paint_at(ui, fit);
                p.rect_stroke(rect, 12.0, Stroke::new(1.0, if hot { alpha(ACCENT, 0.7) } else { LINE2 }), egui::StrokeKind::Inside);
                let x = Rect::from_center_size(rect.right_top() + Vec2::new(-14.0, 14.0), Vec2::splat(22.0));
                let xr = ui.interact(x, egui::Id::new("images-ref-x"), Sense::click());
                p.circle_filled(x.center(), 10.0, Color32::from_black_alpha(if xr.hovered() { 200 } else { 140 }));
                p.text(x.center(), egui::Align2::CENTER_CENTER, "✕", egui::FontId::proportional(11.0), TEXT);
                if xr.on_hover_text("Don't use this picture").clicked() { self.reference = None; }
                else if resp.on_hover_text(format!("{} — click to pick another", r.pick.name)).clicked() { self.load(&ui.ctx().clone(), None); }
            }
            None => {
                let stroke = Stroke::new(1.0, if hot { alpha(ACCENT, 0.8) } else { white(0.22) });
                let pts = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
                p.extend(egui::Shape::dashed_line(&pts, stroke, 5.0, 4.0));
                let c = rect.center();
                let (pc, pw) = (c - Vec2::new(0.0, 14.0), Stroke::new(1.5, if hot { ACCENT2 } else { DIM }));
                p.line_segment([pc - Vec2::new(8.0, 0.0), pc + Vec2::new(8.0, 0.0)], pw);
                p.line_segment([pc - Vec2::new(0.0, 8.0), pc + Vec2::new(0.0, 8.0)], pw);
                p.text(c + Vec2::new(0.0, 14.0), egui::Align2::CENTER_CENTER, "Drop a picture", egui::FontId::proportional(12.0), DIM);
                p.text(c + Vec2::new(0.0, 29.0), egui::Align2::CENTER_CENTER, "or click", egui::FontId::proportional(11.0), DIM2);
                if resp.on_hover_text("A picture to change. Leave empty to start from nothing.").clicked() { self.load(&ui.ctx().clone(), None); }
            }
        }
    }

    fn gallery(&mut self, ui: &mut egui::Ui, data: &Data, acts: &mut Vec<Action>) {
        caps(ui, &format!("Recent pictures · {}", data.gallery.len()), DIM);
        ui.add_space(8.0);
        if data.gallery.is_empty() {
            ui.add(egui::Label::new(RichText::new("Nothing yet. Pictures you make show up here.").size(12.5).color(DIM2)).wrap());
            return;
        }
        if let Some(it) = self.big.and_then(|id| data.gallery.iter().find(|i| i.id == id)).cloned() {
            self.big_view(ui, &it, acts);
            ui.add_space(14.0);
        }
        let gap = 8.0;
        let n = (((ui.available_width() + gap) / (150.0 + gap)) as usize).max(2);
        let cell = ((ui.available_width() - gap * (n - 1) as f32) / n as f32).floor();
        for row in data.gallery.chunks(n) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(gap);
                for it in row {
                    let tex = self.texture(ui.ctx(), it);
                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
                    let on = self.big == Some(it.id);
                    ui.painter().rect_filled(rect, 10.0, white(0.03));
                    let [w, h] = tex.size();
                    let fit = fit_in(rect.shrink(2.0), w as f32, h as f32);
                    egui::Image::new(SizedTexture::new(tex.id(), fit.size())).corner_radius(8.0).paint_at(ui, fit);
                    ui.painter().rect_stroke(rect, 10.0, Stroke::new(if on { 1.5 } else { 1.0 }, if on { ACCENT } else if resp.hovered() { white(0.3) } else { LINE }), egui::StrokeKind::Inside);
                    if resp.on_hover_text(it.prompt.as_str()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { self.big = if on { None } else { Some(it.id) }; }
                }
            });
        }
    }

    fn big_view(&mut self, ui: &mut egui::Ui, it: &Item, acts: &mut Vec<Action>) {
        let tex = self.texture(ui.ctx(), it);
        egui::Frame::new().fill(white(0.03)).stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let [w, h] = tex.size();
            let maxw = ui.available_width();
            let s = (maxw / w as f32).min(520.0 / h as f32);
            let size = Vec2::new(w as f32 * s, h as f32 * s);
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(maxw, size.y), Sense::click());
            let fit = Rect::from_center_size(rect.center(), size);
            egui::Image::new(SizedTexture::new(tex.id(), size)).corner_radius(10.0).paint_at(ui, fit);
            if resp.on_hover_text("Click to close").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { self.big = None; }
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(&it.prompt).size(13.0).color(TEXT)).wrap());
            let mut meta = format!("{} × {} · seed {} · {:.0} s", it.size.0, it.size.1, it.seed, it.secs);
            if let Some(d) = it.denoise { meta.push_str(&format!(" · changed {:.0}%", d * 100.0)); }
            if let Some(r) = &it.reference { meta.push_str(&format!(" · from {r}")); }
            ui.add(egui::Label::new(RichText::new(meta).size(11.5).color(DIM)).wrap());
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                if button(ui, "Use as reference", Btn::Normal, true).on_hover_text("Start the next picture from this one").clicked() {
                    let name = std::path::Path::new(&it.path).file_name().map_or_else(|| "result".to_string(), |n| n.to_string_lossy().to_string());
                    self.set_reference(ui.ctx(), RefPick { name, path: Some(it.path.clone()), image: None }, (*it.preview).clone());
                }
                if button(ui, "Open file", Btn::Normal, true).clicked() { acts.push(Action::Open(it.path.clone())); }
                if button(ui, "Copy path", Btn::Normal, true).clicked() { ui.ctx().copy_text(it.path.clone()); }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| { if button(ui, "Close", Btn::Ghost, true).clicked() { self.big = None; } });
            });
        });
    }
}

/// The largest rect of aspect w:h that fits centred in `r`.
fn fit_in(r: Rect, w: f32, h: f32) -> Rect {
    let s = (r.width() / w.max(1.0)).min(r.height() / h.max(1.0));
    Rect::from_center_size(r.center(), Vec2::new(w * s, h * s))
}

fn fmt_secs(s: f64) -> String { let s = s.max(0.0) as u64; if s >= 60 { format!("{}:{:02}", s / 60, s % 60) } else { format!("{s} s") } }

fn job_row(ui: &mut egui::Ui, j: &Job) {
    let failed = matches!(j.state, JobState::Failed(_));
    egui::Frame::new().fill(white(0.03)).stroke(Stroke::new(1.0, if failed { alpha(BAD, 0.4) } else { LINE })).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            match &j.state {
                JobState::Running => { ui.add(egui::Spinner::new().size(13.0).color(BUSY)); }
                JobState::Queued => { ui.label(RichText::new("◷").size(13.0).color(DIM)); }
                JobState::Failed(_) => { ui.label(RichText::new("✕").size(13.0).color(BAD)); }
            }
            ui.add(egui::Label::new(RichText::new(&j.prompt).size(13.0).color(TEXT)).truncate());
        });
        match &j.state {
            JobState::Failed(e) => { ui.add(egui::Label::new(RichText::new(e).size(12.0).color(BAD)).wrap()); }
            s => {
                ui.add_space(6.0);
                thin_bar(ui, if *s == JobState::Running { j.progress.unwrap_or(0.0) } else { 0.0 }, ACCENT);
                ui.add_space(3.0);
                let elapsed = if *s == JobState::Running { format!(" · {}", fmt_secs((crate::util::now_ms() - j.started_ms) / 1000.0)) } else { String::new() };
                let word = if *s == JobState::Running { "Making the picture" } else { "Waiting for its turn" };
                ui.label(RichText::new(if j.note.is_empty() { format!("{word}{elapsed}") } else { format!("{word}{elapsed} · {}", j.note) }).size(11.5).color(DIM));
            }
        }
    });
}

/// A soft two-colour gradient with a few blobs, as a stand-in picture for the demo.
fn fake_picture(w: usize, h: usize, a: [u8; 3], b: [u8; 3], seed: u32) -> egui::ColorImage {
    let mut px = Vec::with_capacity(w * h);
    let (cx, cy) = (((seed * 37) % 60 + 20) as f32 / 100.0, ((seed * 53) % 40 + 20) as f32 / 100.0);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let t = (fy * 0.8 + fx * 0.2).clamp(0.0, 1.0);
            let d = (((fx - cx).powi(2) + ((fy - cy) * h as f32 / w as f32).powi(2)).sqrt() * 3.2).min(1.0);
            let glow = (1.0 - d).powi(2) * 0.55;
            let mix = |i: usize| ((a[i] as f32 * (1.0 - t) + b[i] as f32 * t) * (1.0 - glow) + 255.0 * glow).min(255.0) as u8;
            px.push(Color32::from_rgb(mix(0), mix(1), mix(2)));
        }
    }
    egui::ColorImage::new([w, h], px)
}

/// `--demo images`: a running job, a failed one, and a dozen results in the three sizes.
pub fn demo() -> Data {
    let now = crate::util::now_ms();
    let jobs = vec![
        Job { id: 1, prompt: "a lighthouse on a cliff at dusk, soft painterly light".into(), state: JobState::Running, started_ms: now - 14_000.0, progress: Some(0.5), note: "step 2 of 4".into() },
        Job { id: 2, prompt: "a paper boat on a puddle after rain".into(), state: JobState::Queued, started_ms: now, progress: None, note: String::new() },
        Job { id: 3, prompt: "the same lighthouse, but in winter".into(), state: JobState::Failed("Couldn't reach truenas:8188. Is ComfyUI running?".into()), started_ms: now - 90_000.0, progress: None, note: String::new() },
    ];
    let prompts = ["a fox asleep in tall grass", "a tiny greenhouse on the moon", "city rooftops in the rain, neon signs", "a paper boat on a puddle", "portrait of an old sailor, warm light", "a cabin in a snowy forest at night",
        "a robot watering plants", "desert road at sunrise", "a cat on a windowsill, morning fog", "mountains reflected in a still lake", "a market street in the evening", "a quiet library with a round window"];
    let colors: [([u8; 3], [u8; 3]); 6] = [([40, 70, 120], [240, 150, 90]), ([30, 90, 80], [200, 220, 140]), ([70, 40, 110], [230, 110, 150]), ([20, 40, 70], [120, 180, 220]), ([110, 60, 40], [240, 200, 120]), ([30, 50, 50], [150, 120, 200])];
    let gallery = prompts.iter().enumerate().map(|(i, p)| {
        let size = match i % 4 { 1 => Size::Wide, 2 => Size::Tall, _ => Size::Square };
        let (w, h) = size.wh();
        let (pw, ph) = (w as usize / 5, h as usize / 5);
        let (a, b) = colors[i % colors.len()];
        Item { id: 100 + i as u64, prompt: p.to_string(), seed: 482_913 + i as u64 * 7919, denoise: (i % 3 == 2).then_some(0.55), reference: (i % 3 == 2).then(|| "gen_00043.png".to_string()), size: (w, h), secs: 9.0 + i as f32,
            path: format!("\\\\TRUENAS\\storage\\ComfyUI\\app\\gen_{:05}.png", 41 + i), preview: Arc::new(fake_picture(pw, ph, a, b, i as u32 + 1)) }
    }).collect();
    Data { jobs, gallery, ver: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_and_demo() {
        assert_eq!(Size::Wide.wh(), (1664, 928));
        let d = demo();
        assert!(d.gallery.len() >= 8 && d.jobs.len() == 3);
        assert!(d.gallery.iter().all(|i| i.preview.size[0] > 0));
    }
    #[test]
    fn fit_keeps_aspect() {
        let r = fit_in(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(100.0)), 200.0, 100.0);
        assert_eq!((r.width(), r.height()), (100.0, 50.0));
    }
}
