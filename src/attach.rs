//! Images attached to a chat message: pasted (Ctrl+V), dropped on the window, or picked with the 📎 button.
//! Every image is decoded and re-encoded small (the transcript stores it as one base64 line, and the feed
//! only reads the last few MB of a transcript), then sent as a real image block.

use base64::Engine;
use eframe::egui;
use image::{DynamicImage, GenericImageView, ImageFormat, RgbaImage};
use serde_json::{json, Value};
use std::io::Cursor;
use std::path::Path;

/// Longest side we send. Claude downsizes anything bigger anyway.
const MAX_SIDE: u32 = 1568;
/// A PNG bigger than this is re-done as JPEG.
const PNG_BUDGET: usize = 700 * 1024;
const THUMB: u32 = 96;

#[derive(Clone)]
pub struct Image {
    pub name: String,
    pub media_type: &'static str,
    pub b64: String,
    pub thumb: egui::ColorImage,
    /// Unique per attachment, for its texture.
    pub uid: u64,
}

impl Image { pub fn small(&self) -> Thumb { Thumb { uid: self.uid, img: std::sync::Arc::new(self.thumb.clone()) } } }

pub const EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp"];

pub fn is_image_path(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn from_file(p: &Path) -> Result<Image, String> {
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "image".into());
    let bytes = std::fs::read(p).map_err(|e| format!("Couldn't read {name}: {e}"))?;
    from_bytes(&bytes, &name)
}

pub fn from_bytes(bytes: &[u8], name: &str) -> Result<Image, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("{name} isn't an image I can read ({e})"))?;
    encode(img, name)
}

pub fn from_color_image(c: &egui::ColorImage, name: &str) -> Result<Image, String> {
    let [w, h] = c.size;
    let rgba: Vec<u8> = c.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
    let img = RgbaImage::from_raw(w as u32, h as u32, rgba).ok_or("Pasted image was empty")?;
    encode(DynamicImage::ImageRgba8(img), name)
}

fn encode(img: DynamicImage, name: &str) -> Result<Image, String> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 { return Err("That image is empty".into()); }
    let img = if w.max(h) > MAX_SIDE { img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Lanczos3) } else { img };
    let rgba = img.to_rgba8();
    let has_alpha = rgba.pixels().any(|p| p.0[3] < 255);
    // Screenshots compress well as PNG and stay sharp; photos don't, so those go JPEG.
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).map_err(|e| e.to_string())?;
    let mut media_type = "image/png";
    if out.len() > PNG_BUDGET {
        let rgb = if has_alpha { flatten_on_white(&rgba) } else { DynamicImage::ImageRgba8(rgba.clone()).to_rgb8() };
        let mut j = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut Cursor::new(&mut j), 85).encode_image(&rgb).map_err(|e| e.to_string())?;
        if j.len() < out.len() { out = j; media_type = "image/jpeg"; }
    }
    let t = DynamicImage::ImageRgba8(rgba).thumbnail(THUMB, THUMB).to_rgba8();
    let thumb = egui::ColorImage::from_rgba_unmultiplied([t.width() as usize, t.height() as usize], t.as_raw());
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    Ok(Image {
        name: name.to_string(),
        media_type,
        b64: base64::engine::general_purpose::STANDARD.encode(&out),
        thumb,
        uid: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
    })
}

fn flatten_on_white(rgba: &RgbaImage) -> image::RgbImage {
    image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y).0;
        let a = p[3] as u32;
        let mix = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])])
    })
}

/// The message `content` sent to Claude: a plain string when there are no images (as before),
/// otherwise image blocks followed by the text.
pub fn content(text: &str, images: &[Image]) -> Value {
    if images.is_empty() { return json!(text); }
    let mut blocks: Vec<Value> = images.iter().map(|i| json!({ "type": "image", "source": { "type": "base64", "media_type": i.media_type, "data": i.b64 } })).collect();
    if !text.trim().is_empty() { blocks.push(json!({ "type": "text", "text": text })); }
    json!(blocks)
}

/// The small picture of an image that was sent, for the feed (the image itself is let go). Cheap to clone.
#[derive(Clone, Debug)]
pub struct Thumb { pub uid: u64, pub img: std::sync::Arc<egui::ColorImage> }

/// A message with pictures sent since the app started, by you: when, how the feed words it (`feed_text`), its
/// pictures, and whether it went into a running turn.
#[derive(Clone, Debug)]
pub struct Sent { pub ts: f64, pub text: String, pub thumbs: Vec<Thumb>, pub mid_turn: bool }
/// Those of one chat, oldest first. Shared by the backend and the chat's process, so they outlive a restart of that process.
pub type SentPics = std::sync::Arc<std::sync::Mutex<Vec<Sent>>>;
/// Messages with pictures kept per chat (the oldest go).
pub const SENT_KEPT: usize = 40;

/// A message with `n` pictures as the feed shows it: in the words the transcript's own line has (`transcript.rs`, "[image attached]").
pub fn feed_text(text: &str, n: usize) -> String {
    let (tag, text) = (match n { 0 => return text.trim().to_string(), 1 => "[image attached]".to_string(), n => format!("[{n} images attached]") }, text.trim());
    if text.is_empty() { tag } else { format!("{tag}\n\n{text}") }
}

/// (the feed's note that a message has pictures, the words after it). No such note: ("", all of it).
pub fn split_tag(line: &str) -> (&str, &str) {
    let tag = line.lines().next().unwrap_or("").trim_end();
    if tag == "[image attached]" || (tag.starts_with('[') && tag.ends_with(" images attached]")) { (tag, line[tag.len()..].trim_start()) } else { ("", line) }
}

/// Is the feed's `line` the message sent as `sent` (`feed_text`)? What goes in front of your words (the note on a linked chat) comes after the pictures' note.
pub fn is_message(line: &str, sent: &str) -> bool {
    let ((lt, lw), (st, sw)) = (split_tag(line.trim()), split_tag(sent));
    if st.is_empty() { line.trim().ends_with(sent) } else { lt == st && if sw.is_empty() { lw.is_empty() } else { lw.ends_with(sw) } }
}

/// A small solid-colour PNG, for the self-test.
pub fn test_png(rgb: [u8; 3]) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(64, 64, image::Rgb(rgb));
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img).write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
    out
}
