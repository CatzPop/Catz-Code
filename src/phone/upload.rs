// Phone uploads: files and screenshots picked on the phone, saved under `data_dir()/uploads/` until a message uses them.
// Images go to Claude as image blocks (like the PC's 📎), any other file as its path (Claude reads it from disk).
use super::*;
use base64::Engine;

/// Biggest request `/api/upload` takes (base64 JSON), so a file of about 18 MB.
pub(super) const MAX_UPLOAD_BODY: usize = 25 * 1024 * 1024;
/// An upload body may trickle in for this long (a phone on weak Wi-Fi), instead of `READ_DEADLINE`.
pub(super) const UPLOAD_DEADLINE: Duration = Duration::from_secs(180);
/// Files attached to one message at most.
pub(super) const MAX_FILES: usize = 10;
/// Uploads older than this are removed (the chat that used them has long read them).
const KEEP: Duration = Duration::from_secs(14 * 24 * 3600);

fn dir() -> std::path::PathBuf { data_dir().join("uploads") }

/// A file name safe on disk and in a message: letters, digits, `-_.`, no leading dot, at most 80 chars.
fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
    let s = s.trim_start_matches('.');
    let s = if s.len() > 80 { let ext = s.rsplit_once('.').map(|(_, e)| e).filter(|e| e.len() <= 8).unwrap_or(""); format!("{}.{ext}", &s[..70]) } else { s.to_string() };
    if s.is_empty() || s == "." { "file".into() } else { s }
}

/// An upload id from the phone -> its path; None unless it is a plain name of a file in the uploads folder.
pub(super) fn path_of(id: &str) -> Option<std::path::PathBuf> {
    if id.is_empty() || id.len() > 120 || id.starts_with('.') || id.contains("..") || !id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) { return None; }
    let p = dir().join(id);
    p.is_file().then_some(p)
}

fn prune() {
    let Ok(rd) = std::fs::read_dir(dir()) else { return };
    for e in rd.flatten() {
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age > KEEP);
        if old { let _ = std::fs::remove_file(e.path()); }
    }
}

/// {name, data (base64)}: save one file; answers {file (id for /api/send), name, image}.
pub(super) fn post_upload(v: &Value) -> PostResult {
    if passive() && !crate::backend::PHONE_LIVE.load(Ordering::Relaxed) { return Err(no_tokens("Uploading")); }
    let data = vstr(v, "data").ok_or_else(|| bad("No file data"))?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|_| bad("The file didn't arrive whole, try again"))?;
    if bytes.is_empty() { return Err(bad("That file is empty")); }
    let name = safe_name(vstr(v, "name").unwrap_or("file"));
    let image = crate::attach::is_image_path(std::path::Path::new(&name));
    // Checked now so a broken image fails on the phone at once, not when the message is sent.
    if image { image::load_from_memory(&bytes).map_err(|_| bad(format!("{name} isn't an image the PC can read")))?; }
    std::fs::create_dir_all(dir()).map_err(|e| bad(format!("Couldn't save it on the PC: {e}")))?;
    prune();
    let id = format!("{}-{name}", new_uuid().get(..8).unwrap_or("x"));
    let tmp = dir().join(format!(".{id}.tmp"));
    std::fs::write(&tmp, &bytes).and_then(|_| std::fs::rename(&tmp, dir().join(&id))).map_err(|e| { let _ = std::fs::remove_file(&tmp); bad(format!("Couldn't save it on the PC: {e}")) })?;
    Ok(json!({ "file": id, "name": name, "image": image }))
}

/// The `files` of a send -> (image blocks, text listing the other files). Err on a bad or missing id.
pub(super) fn take(v: &Value, text: &str) -> Result<(Vec<crate::attach::Image>, String), (u16, String)> {
    let Some(list) = v.get("files").and_then(Value::as_array).filter(|a| !a.is_empty()) else { return Ok((vec![], text.to_string())) };
    if list.len() > MAX_FILES { return Err(bad(format!("Attach at most {MAX_FILES} files"))); }
    let (mut images, mut others) = (vec![], vec![]);
    for f in list {
        let p = f.as_str().and_then(path_of).ok_or_else(|| bad("An attached file is gone, attach it again"))?;
        if crate::attach::is_image_path(&p) { images.push(crate::attach::from_file(&p).map_err(bad)?); } else { others.push(p); }
    }
    let mut out = text.trim_end().to_string();
    if !others.is_empty() {
        if !out.is_empty() { out.push_str("\n\n"); }
        out.push_str("Attached from my phone (read them from disk):");
        for p in others { out.push_str(&format!("\n- file `{}`", p.display())); }
    }
    Ok((images, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("Screenshot 2026-12-15 at 10.04.png"), "Screenshot_2026-12-15_at_10.04.png");
        assert_eq!(safe_name("../../evil.txt"), "evil.txt");
        assert_eq!(safe_name("..\\x\\.bashrc"), "bashrc");
        assert_eq!(safe_name(""), "file");
        assert_eq!(safe_name("日本.pdf"), "__.pdf");
        let long = safe_name(&format!("{}.jpeg", "a".repeat(200)));
        assert!(long.len() <= 80 && long.ends_with(".jpeg"));
    }
    #[test]
    fn ids_cannot_leave_the_folder() {
        for id in ["", "..", "../x", "a/b", "a\\b", ".hidden", "x..y", "C:x"] { assert!(path_of(id).is_none(), "{id}"); }
    }
}
