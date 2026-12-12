//! Model choices: Claude Code's aliases plus the user's own model names (`models.json` in the data folder, `{"custom": [...]}`).
//! A custom name is passed to `claude --model` as typed: a full id (`claude-opus-4-7`), a `[1m]` variant, or a name a proxy knows.
//! `list` serves a cache (never blocks on IO; the file loads on a worker thread the first time); `add` / `remove` save on a worker
//! thread, skipped under backend::PASSIVE. An unparsable file is moved aside, never overwritten.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, OnceLock};

/// (value for `--model`, label). "" = no flag (the project's / account's default).
pub const BUILTIN: [(&str, &str); 6] = [("", "Default model"), ("opus", "Opus"), ("fable", "Fable"), ("sonnet", "Sonnet"), ("haiku", "Haiku"), ("opusplan", "Opus plan, Sonnet build")];

pub fn file() -> PathBuf { crate::util::data_dir().join("models.json") }

fn cache() -> &'static Mutex<Option<Vec<String>>> { static C: OnceLock<Mutex<Option<Vec<String>>>> = OnceLock::new(); C.get_or_init(|| Mutex::new(None)) }

pub fn init() {
    static O: Once = Once::new();
    O.call_once(|| { std::thread::spawn(|| { let v = load(&file()); let mut g = cache().lock().unwrap(); if g.is_none() { *g = Some(v); } }); });
}

/// Custom names from the file. Missing = none; a file that doesn't parse is moved aside.
pub fn load(f: &Path) -> Vec<String> {
    let Ok(s) = std::fs::read_to_string(f) else { return vec![] };
    match serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')) {
        Ok(v) if v["custom"].is_array() || v.get("custom").is_none() => clean(v["custom"].as_array().into_iter().flatten().filter_map(|x| x.as_str())),
        _ => { let _ = std::fs::rename(f, f.with_extension(format!("json.bad-{}", crate::util::now_ms() as u64))); vec![] }
    }
}

fn clean<'a>(it: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for m in it { if let Ok(m) = check(m) { if !out.contains(&m) { out.push(m); } } }
    out
}

/// A model name as `--model` gets it: trimmed, no spaces or shell-ish characters, not a built-in alias.
pub fn check(m: &str) -> Result<String, String> {
    let m = m.trim();
    if m.is_empty() { return Err("Type a model name".into()); }
    if m.len() > 100 { return Err("That name is too long".into()); }
    if m.starts_with('-') || !m.chars().all(|c| c.is_ascii_alphanumeric() || "-._:/@[]".contains(c)) { return Err("Letters, digits and - . _ : / @ [ ] only".into()); }
    if BUILTIN.iter().any(|b| b.0.eq_ignore_ascii_case(m)) { return Err("That one is already in the list".into()); }
    Ok(m.to_string())
}

fn custom() -> Vec<String> { init(); cache().lock().unwrap().clone().unwrap_or_default() }

/// Every choice, built-ins first, then custom names (labelled as typed).
pub fn list() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = BUILTIN.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    v.extend(custom().into_iter().map(|m| (m.clone(), m)));
    v
}

pub fn is_custom(m: &str) -> bool { custom().iter().any(|x| x == m) }

/// A value the pickers, phone and board accept.
pub fn known(m: &str) -> bool { BUILTIN.iter().any(|b| b.0 == m) || is_custom(m) }

/// The list label for a value, or the value itself.
pub fn label(m: &str) -> String { BUILTIN.iter().find(|b| b.0 == m).map_or_else(|| m.to_string(), |b| b.1.to_string()) }

fn update(f: impl FnOnce(&mut Vec<String>)) {
    let snap = { let mut g = cache().lock().unwrap(); let mut cur = g.take().unwrap_or_else(|| load(&file())); f(&mut cur); *g = Some(cur.clone()); cur };
    if !crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::spawn(move || crate::util::write_json(&file(), &json!({ "custom": snap })));
    }
}

/// Add a custom name (no-op if it's there already); returns the cleaned name.
pub fn add(m: &str) -> Result<String, String> {
    let m = check(m)?;
    let n = m.clone();
    update(move |l| if !l.contains(&n) { l.push(n) });
    Ok(m)
}

pub fn remove(m: &str) { let m = m.to_string(); update(move |l| l.retain(|x| *x != m)); }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_names() {
        assert_eq!(check("  claude-opus-4-7 ").unwrap(), "claude-opus-4-7");
        assert!(check("opus[1m]").is_ok() && check("openrouter/qwen3-coder:free").is_ok());
        assert!(check("").is_err() && check("a b").is_err() && check("--foo").is_err() && check("x;rm").is_err() && check("Sonnet").is_err());
    }
    #[test]
    fn load_file() {
        let d = std::env::temp_dir().join(format!("models-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap();
        let f = d.join("models.json");
        assert!(load(&f).is_empty());
        std::fs::write(&f, r#"{"custom":["claude-opus-4-7","claude-opus-4-7","bad name","haiku","x[1m]"]}"#).unwrap();
        assert_eq!(load(&f), ["claude-opus-4-7", "x[1m]"]);
        std::fs::write(&f, "not json").unwrap();
        assert!(load(&f).is_empty() && !f.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
