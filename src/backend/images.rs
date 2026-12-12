use super::*;

// ---------- Images: ComfyUI jobs and the gallery (`comfy.rs` talks to the server, `images_view.rs` draws) ----------
pub(super) fn images_file() -> PathBuf { data_dir().join("images.json") }
pub(super) fn image_thumb_file(id: u64) -> PathBuf { data_dir().join("image-thumbs").join(format!("{id}.jpg")) }
/// Results kept in the gallery (the files on the share are never deleted).
pub(super) const IMG_KEEP: usize = 60;
pub(super) const IMG_THUMB: u32 = 480;
/// One job may take this long (cold model load + queue) before it is reported as failed.
pub(super) const IMG_LIMIT: Duration = Duration::from_secs(900);

/// One gallery entry in `images.json`; the thumbnail lives in `image-thumbs/<id>.jpg`.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct ImgSaved { id: u64, prompt: String, seed: u64, #[serde(default)] denoise: Option<f32>, #[serde(default)] reference: Option<String>, w: u32, h: u32, secs: f32, path: String }

pub(super) struct ImgReq { pub(super) id: u64, pub(super) prompt: String, pub(super) size: crate::images_view::Size, pub(super) denoise: Option<f32>, pub(super) reference: Option<crate::images_view::RefPick> }

#[derive(Default)]
pub(super) struct ImgState {
    pub(super) jobs: Vec<crate::images_view::Job>,
    pub(super) gallery: Vec<crate::images_view::Item>,
    pub(super) queue: std::collections::VecDeque<ImgReq>,
    /// A worker thread is going through `queue` (one job at a time: the GPU has 8 GB).
    pub(super) running: bool,
    pub(super) next_id: u64,
    pub(super) ver: u64,
    /// What `Snapshot.images` shows; rebuilt by `images_update`.
    pub(super) out: Arc<crate::images_view::Data>,
}

pub(super) fn image_to_color(img: &image::DynamicImage) -> eframe::egui::ColorImage {
    let t = img.thumbnail(IMG_THUMB, IMG_THUMB).to_rgba8();
    eframe::egui::ColorImage::from_rgba_unmultiplied([t.width() as usize, t.height() as usize], t.as_raw())
}

/// A thumbnail as JPEG (small, loads fast); the gallery list does not depend on the server or the share being up.
pub(super) fn image_save_thumb(id: u64, img: &image::DynamicImage) {
    let t = img.thumbnail(IMG_THUMB, IMG_THUMB).to_rgb8();
    let mut out = Vec::new();
    if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut std::io::Cursor::new(&mut out), 85).encode_image(&t).is_err() { return; }
    let f = image_thumb_file(id);
    if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); }
    let _ = write_atomic(&f, &out);
}

/// ComfyUI's error text is a JSON dump: say it in words when it is a known cause, else keep the start of it.
pub(super) fn image_error_text(e: &str) -> String {
    let l = e.to_ascii_lowercase();
    if l.contains("out of memory") || l.contains("outofmemory") { return "The graphics card ran out of memory. Try a smaller size or a smaller reference picture, then run it again.".into(); }
    if l.contains("can't reach") || l.contains("can't find") { return format!("{e}. Is ComfyUI running?"); }
    if e.chars().count() > 400 { format!("{}…", e.chars().take(400).collect::<String>()) } else { e.to_string() }
}

/// One job start to finish on the server (blocks; worker thread only). The picture comes back over HTTP so the share doesn't have to be mounted.
/// `note` shows a line in the job row; `keep_going` false cancels.
pub(super) fn image_job(req: &ImgReq, note: impl Fn(String), keep_going: impl Fn() -> bool) -> Result<crate::images_view::Item, String> {
    use crate::images_view::Size as VSize;
    let base = crate::comfy::base_url();
    let t0 = Instant::now();
    // Also the quick "is it there" check: a dead server fails here in a few seconds instead of after the queue call.
    let ahead = crate::comfy::queue_len(&base)?;
    if ahead > 0 { note(format!("{ahead} ahead on the server")); }
    let keep = |_: Duration| keep_going();
    let (seed, refs) = match &req.reference {
        Some(r) => {
            let p = r.path.as_deref().ok_or("The reference picture has no file to send")?;
            crate::comfy::edit(&base, &req.prompt, std::path::Path::new(p), req.denoise.map_or(crate::comfy::DEFAULT_DENOISE, f64::from), None, "app/edit", IMG_LIMIT, keep)?
        }
        None => {
            let size = match req.size { VSize::Square => crate::comfy::Size::Square, VSize::Wide => crate::comfy::Size::Wide, VSize::Tall => crate::comfy::Size::Tall };
            crate::comfy::generate(&base, &req.prompt, size, None, "app/gen", IMG_LIMIT, keep)?
        }
    };
    let im = refs.first().ok_or("ComfyUI finished without a picture")?;
    let bytes = crate::comfy::fetch_image(&base, im)?;
    let img = image::load_from_memory(&bytes).map_err(|e| format!("The result isn't a picture I can read ({e})"))?;
    image_save_thumb(req.id, &img);
    let reference = req.reference.as_ref().map(|r| r.path.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map_or_else(|| r.name.clone(), |n| n.to_string_lossy().into_owned()));
    Ok(crate::images_view::Item {
        id: req.id, prompt: req.prompt.clone(), seed, denoise: req.reference.is_some().then_some(req.denoise).flatten(), reference,
        size: (img.width(), img.height()), secs: t0.elapsed().as_secs_f32(), path: im.share_path(), preview: Arc::new(image_to_color(&img)),
    })
}


impl Backend {
    /// Change the picture state, publish it to `Snapshot.images` and wake the UI.
    pub(super) fn images_update<R>(&self, f: impl FnOnce(&mut ImgState) -> R) -> R {
        let r = {
            let mut s = self.images.lock().unwrap();
            let r = f(&mut s);
            s.ver += 1;
            s.out = Arc::new(crate::images_view::Data { jobs: s.jobs.clone(), gallery: s.gallery.clone(), ver: s.ver });
            r
        };
        self.poke();
        (self.repaint)();
        r
    }

    /// Read `images.json` and the saved thumbnails once at start (a `--shot` copy only reads).
    pub(super) fn images_load(&self) {
        let saved: Vec<ImgSaved> = read_json(&images_file()).and_then(|v| serde_json::from_value(v["gallery"].clone()).ok()).unwrap_or_default();
        let passive = PASSIVE.load(Ordering::Relaxed);
        let items: Vec<crate::images_view::Item> = saved.into_iter().map(|e| {
            let from_file = fs::read(image_thumb_file(e.id)).ok().and_then(|b| image::load_from_memory(&b).ok());
            let img = from_file.or_else(|| {
                // No thumbnail yet: make it from the result file on the share (not in a `--shot` copy).
                if passive { return None; }
                let img = image::open(&e.path).ok()?;
                image_save_thumb(e.id, &img);
                Some(img)
            });
            let preview = img.map(|i| image_to_color(&i)).unwrap_or_else(|| eframe::egui::ColorImage::filled([2, 2], eframe::egui::Color32::from_gray(40)));
            crate::images_view::Item { id: e.id, prompt: e.prompt, seed: e.seed, denoise: e.denoise, reference: e.reference, size: (e.w, e.h), secs: e.secs, path: e.path, preview: Arc::new(preview) }
        }).collect();
        self.images_update(|s| {
            s.next_id = s.next_id.max(items.iter().map(|i| i.id + 1).max().unwrap_or(0));
            s.gallery.extend(items);
            s.gallery.truncate(IMG_KEEP);
        });
    }

    pub(super) fn images_save(&self) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let list: Vec<ImgSaved> = self.images.lock().unwrap().gallery.iter().map(|i| ImgSaved { id: i.id, prompt: i.prompt.clone(), seed: i.seed, denoise: i.denoise, reference: i.reference.clone(), w: i.size.0, h: i.size.1, secs: i.secs, path: i.path.clone() }).collect();
        if let Ok(s) = serde_json::to_string_pretty(&json!({ "gallery": list })) { let _ = write_atomic(&images_file(), s.as_bytes()); }
    }

    /// Queue a picture job (the Images panel's Run). With a reference picture it is an edit at `denoise`, else text to image.
    /// Jobs run one at a time on a worker thread; an error shows in the job's row and nothing is retried.
    pub fn image_run(&self, prompt: String, size: crate::images_view::Size, denoise: Option<f32>, reference: Option<crate::images_view::RefPick>) {
        if PASSIVE.load(Ordering::Relaxed) { return self.toast("Making pictures is off in a no-tokens run", true); }
        let start = self.images_update(|s| {
            s.jobs.retain(|j| !matches!(j.state, crate::images_view::JobState::Failed(_))); // last time's errors were read by now
            let id = s.next_id; s.next_id += 1;
            s.jobs.push(crate::images_view::Job { id, prompt: prompt.clone(), state: crate::images_view::JobState::Queued, started_ms: now_ms(), progress: None, note: String::new() });
            s.queue.push_back(ImgReq { id, prompt, size, denoise, reference });
            !std::mem::replace(&mut s.running, true)
        });
        if !start { return; }
        let me = self.me.clone();
        std::thread::spawn(move || loop {
            let Some(b) = me.upgrade() else { return };
            if !b.image_next() { return; }
        });
    }

    /// Run the next queued job; false when there is none (the worker then ends) or the app is quitting.
    pub(super) fn image_next(&self) -> bool {
        use crate::images_view::JobState;
        let req = self.images_update(|s| {
            let r = s.queue.pop_front();
            if r.is_none() { s.running = false; }
            r
        });
        let Some(req) = req else { return false };
        if self.quitting.load(Ordering::Relaxed) { self.images_update(|s| { s.queue.clear(); s.running = false; }); return false; }
        let id = req.id;
        self.images_update(|s| if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) { j.state = JobState::Running; j.started_ms = now_ms(); });
        match self.image_work(&req) {
            Ok(item) => {
                self.images_update(|s| {
                    s.jobs.retain(|j| j.id != id);
                    s.gallery.insert(0, item);
                    for old in s.gallery.drain(IMG_KEEP.min(s.gallery.len())..) { let _ = fs::remove_file(image_thumb_file(old.id)); }
                });
                self.images_save();
            }
            Err(e) => {
                let e = image_error_text(&e);
                self.images_update(|s| if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) { j.state = JobState::Failed(e); });
            }
        }
        true
    }

    pub(super) fn image_work(&self, req: &ImgReq) -> Result<crate::images_view::Item, String> {
        let id = req.id;
        image_job(req, |note| self.images_update(|s| if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) { j.note = note; }), || !self.quitting.load(Ordering::Relaxed))
    }
}
