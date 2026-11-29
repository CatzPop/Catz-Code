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

/// A small solid-colour PNG, for the self-test.
pub fn test_png(rgb: [u8; 3]) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(64, 64, image::Rgb(rgb));
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img).write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
    out
}
