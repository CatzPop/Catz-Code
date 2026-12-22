//! Model choices: Claude Code's aliases, every other model Claude Code itself offers, and the user's own model names (`models.json` in
//! the data folder, `{"custom": [...]}`). Claude Code's list comes from `fetch` (its `initialize` answer: no prompt, no tokens, no API key),
//! run by the backend at start and a few times a day, and is kept in `models-claude.json` so a start shows it at once.
//! A custom name is passed to `claude --model` as typed: a full id (`claude-opus-4-7`), a `[1m]` variant, or a name a proxy knows.
//! `list` serves a cache (never blocks on IO; the file loads on a worker thread the first time); `add` / `remove` save on a worker
//! thread, skipped under backend::PASSIVE. An unparsable file is moved aside, never overwritten; while `models.json` can't be read (locked)
//! `add` / `remove` change nothing.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, OnceLock};

/// (value for `--model`, label). "" = no flag (the project's / account's default).
pub const BUILTIN: [(&str, &str); 6] = [("", "Default model"), ("opus", "Opus"), ("fable", "Fable"), ("sonnet", "Sonnet"), ("haiku", "Haiku"), ("opusplan", "Opus plan, Sonnet build")];

pub fn file() -> PathBuf { crate::util::data_dir().join("models.json") }
fn claude_file() -> PathBuf { crate::util::data_dir().join("models-claude.json") }

/// One model Claude Code offers: `v` for `--model` (an alias or a full id), its label ("Opus 5.6") and the full id it runs.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Offered { pub v: String, pub label: String, pub id: String }

fn offered_cache() -> &'static Mutex<Vec<Offered>> { static C: Mutex<Vec<Offered>> = Mutex::new(vec![]); &C }
fn offered() -> Vec<Offered> { init(); offered_cache().lock().unwrap().clone() }

fn cache() -> &'static Mutex<Option<Vec<String>>> { static C: OnceLock<Mutex<Option<Vec<String>>>> = OnceLock::new(); C.get_or_init(|| Mutex::new(None)) }

pub fn init() {
    static O: Once = Once::new();
    O.call_once(|| { std::thread::spawn(|| {
        { let o = load_offered(&claude_file()); let mut g = offered_cache().lock().unwrap(); if g.is_empty() { *g = o; } }
        let v = load(&file(), crate::util::LOAD_TRIES).unwrap_or_else(|e| { eprintln!("{e}"); crate::util::load_when_readable(&file(), passive(), parse_custom).unwrap_or_default() });
        cache().lock().unwrap().get_or_insert(v); // an `update` meanwhile read the file itself
    }); });
}

/// The saved list. Missing = none; a file that doesn't parse is moved aside. One that can't be read may be written over: `fetch` gets the
/// whole list from Claude Code again.
fn load_offered(f: &Path) -> Vec<Offered> {
    let Ok(s) = std::fs::read_to_string(f) else { return vec![] };
    serde_json::from_str(&s).unwrap_or_else(|_| { let _ = std::fs::rename(f, f.with_extension(format!("json.bad-{}", crate::util::now_ms() as u64))); vec![] })
}

/// The models in Claude Code's stream-json output (the answer to `initialize`). Only these three fields are taken: the same answer also
/// holds account details. Empty = no usable list. "default" is left out (the app's own "" entry).
fn parse_offered(out: &str) -> Vec<Offered> {
    let mut l: Vec<Offered> = vec![];
    let answer = out.lines().filter_map(|x| serde_json::from_str::<Value>(x).ok()).find(|v| v["type"] == "control_response" && v["response"]["response"]["models"].is_array());
    for m in answer.iter().flat_map(|a| a["response"]["response"]["models"].as_array().into_iter().flatten()) {
        let Some(v) = m["value"].as_str().filter(|v| *v != "default").and_then(|v| check_chars(v).ok()) else { continue };
        if l.iter().any(|x| x.v == v) { continue; }
        let label = m["displayName"].as_str().map(str::trim).filter(|d| !d.is_empty()).map_or_else(|| crate::util::pretty_model(&v), |d| crate::util::clip(d, 60));
        let id = m["resolvedModel"].as_str().unwrap_or(&v).to_string();
        l.push(Offered { v, label, id });
    }
    l
}

/// Ask Claude Code which models it offers and take over its list. No message is sent, so it costs nothing. Blocking (starts a process): own
/// thread only, never under PASSIVE. None = no usable answer (the old list stays), else (the list changed, labels of models not seen before).
pub fn fetch() -> Option<(bool, Vec<String>)> {
    init();
    let new = ask_claude()?;
    let old = std::mem::replace(&mut *offered_cache().lock().unwrap(), new.clone());
    if old == new { return Some((false, vec![])); }
    crate::util::write_json(&claude_file(), &json!(new));
    Some((true, unseen(&old, &new)))
}

fn ask_claude() -> Option<Vec<Offered>> {
    let mut c = crate::util::claude_cmd();
    c.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--no-session-persistence", "--strict-mcp-config", "--setting-sources", ""]).current_dir(crate::util::data_dir());
    let ask = json!({ "type": "control_request", "request_id": "models", "request": { "subtype": "initialize" } });
    let (_, out, _) = crate::util::run_timeout(c, Some(format!("{ask}\n")), 60)?;
    let new = parse_offered(&String::from_utf8_lossy(&out));
    (!new.is_empty()).then_some(new)
}

/// Labels of models in `new` that `old` didn't have; none when there was no list yet (the first fetch isn't news).
fn unseen(old: &[Offered], new: &[Offered]) -> Vec<String> {
    let mut l: Vec<String> = vec![];
    if !old.is_empty() { for n in new { if !old.iter().any(|o| o.id == n.id) && !l.contains(&n.label) { l.push(n.label.clone()); } } }
    l
}

fn passive() -> bool { crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) }
/// Custom names from the file. Missing = none; a damaged one is moved aside. Err = it can't be read now: don't save over it.
pub fn load(f: &Path, tries: u32) -> Result<Vec<String>, String> { Ok(crate::util::load_saved_json(f, tries, passive(), parse_custom)?.unwrap_or_default()) }
fn parse_custom(v: Value) -> Option<Vec<String>> {
    (v["custom"].is_array() || v.get("custom").is_none()).then(|| clean(v["custom"].as_array().into_iter().flatten().filter_map(|x| x.as_str())))
}

fn clean<'a>(it: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for m in it { if let Ok(m) = check(m) { if !out.contains(&m) { out.push(m); } } }
    out
}

/// A model name as `--model` gets it: trimmed, no spaces or shell-ish characters, not a built-in alias.
pub fn check(m: &str) -> Result<String, String> {
    let m = check_chars(m)?;
    if BUILTIN.iter().any(|b| b.0.eq_ignore_ascii_case(&m)) { return Err("That one is already in the list".into()); }
    Ok(m)
}

fn check_chars(m: &str) -> Result<String, String> {
    let m = m.trim();
    if m.is_empty() { return Err("Type a model name".into()); }
    if m.len() > 100 { return Err("That name is too long".into()); }
    if m.starts_with('-') || !m.chars().all(|c| c.is_ascii_alphanumeric() || "-._:/@[]".contains(c)) { return Err("Letters, digits and - . _ : / @ [ ] only".into()); }
    Ok(m.to_string())
}

fn custom() -> Vec<String> { init(); cache().lock().unwrap().clone().unwrap_or_default() }

/// Every choice: built-ins (with the version Claude Code runs for them, "Opus 5.6"), Claude Code's other models, then custom names (as typed).
pub fn list() -> Vec<(String, String)> { merge(&offered(), &custom()) }

fn merge(offered: &[Offered], custom: &[String]) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = BUILTIN.iter().map(|(a, _)| (a.to_string(), label_in(offered, a))).collect();
    for (m, l) in offered.iter().map(|o| (&o.v, &o.label)).chain(custom.iter().map(|m| (m, m))) { if !v.iter().any(|x| x.0 == *m) { v.push((m.clone(), l.clone())); } }
    v
}

/// One of the user's own names (removable), not one Claude Code offers by itself.
pub fn is_custom(m: &str) -> bool { custom().iter().any(|x| x == m) && !is_offered(m) }
fn is_offered(m: &str) -> bool { init(); offered_cache().lock().unwrap().iter().any(|o| o.v == m) }

/// A value the pickers, phone and board accept.
pub fn known(m: &str) -> bool { BUILTIN.iter().any(|b| b.0 == m) || is_offered(m) || custom().iter().any(|x| x == m) }

/// The list label for a value, or the value itself.
pub fn label(m: &str) -> String { label_in(&offered(), m) }
fn label_in(offered: &[Offered], m: &str) -> String {
    offered.iter().find(|o| o.v == m).map(|o| o.label.clone()).unwrap_or_else(|| BUILTIN.iter().find(|b| b.0 == m).map_or_else(|| m.to_string(), |b| b.1.to_string()))
}

/// The list entry for the model a chat runs ("claude-opus-5-6" -> "opus"); "" if none. With Claude Code's list only an entry that runs
/// that very model counts (an older Opus isn't "Opus 5.6"); without it, the alias in the name.
pub fn entry_for(running: &str) -> String { entry_in(&offered(), running) }
fn entry_in(offered: &[Offered], running: &str) -> String {
    let low = running.to_lowercase();
    let bare = low.trim_end_matches("[1m]");
    if bare.is_empty() { return String::new(); }
    if let Some(o) = offered.iter().find(|o| o.v == bare || o.id.trim_end_matches("[1m]") == bare) { return o.v.clone(); }
    if !offered.is_empty() && bare.starts_with("claude-") { return String::new(); }
    BUILTIN.iter().map(|x| x.0).find(|a| !a.is_empty() && low.contains(a)).unwrap_or("").to_string()
}

/// `f` done to the cache (read from `file` first when it's still empty); an error, and nothing changed, when the file can't be read now.
fn changed(cache: &mut Option<Vec<String>>, file: &Path, f: impl FnOnce(&mut Vec<String>)) -> Result<Vec<String>, String> {
    let mut cur = match cache.take() { Some(c) => c, None => load(file, 1)? };
    f(&mut cur);
    *cache = Some(cur.clone());
    Ok(cur)
}

fn update(f: impl FnOnce(&mut Vec<String>)) -> Result<(), String> {
    let snap = changed(&mut cache().lock().unwrap(), &file(), f)?;
    if !passive() { std::thread::spawn(move || crate::util::write_json(&file(), &json!({ "custom": snap }))); }
    Ok(())
}

/// Add a custom name (no-op if it's there already); returns the cleaned name.
pub fn add(m: &str) -> Result<String, String> {
    let m = check(m)?;
    if is_offered(&m) { return Ok(m); }
    let n = m.clone();
    update(move |l| if !l.contains(&n) { l.push(n) })?;
    Ok(m)
}

pub fn remove(m: &str) { let m = m.to_string(); if let Err(e) = update(move |l| l.retain(|x| *x != m)) { eprintln!("{e}"); } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_names() {
        assert_eq!(check("  claude-opus-4-7 ").unwrap(), "claude-opus-4-7");
        assert!(check("opus[1m]").is_ok() && check("openrouter/qwen3-coder:free").is_ok());
        assert!(check("").is_err() && check("a b").is_err() && check("--foo").is_err() && check("x;rm").is_err() && check("Sonnet").is_err());
    }
    fn off(v: &str, label: &str, id: &str) -> Offered { Offered { v: v.into(), label: label.into(), id: id.into() } }
    #[test]
    fn offered_models() {
        let out = concat!(r#"{"type":"system","subtype":"x"}"#, "\n", r#"{"type":"control_response","response":{"subtype":"success","request_id":"models","response":{"account":{"email":"x"},"models":[
            {"value":"default","resolvedModel":"claude-opus-9-1","displayName":"Default"},{"value":"opus","resolvedModel":"claude-opus-9-1","displayName":"Opus 9.1"},
            {"value":"claude-opus-9","resolvedModel":"claude-opus-9","displayName":"Opus 9","overflow":true},{"value":"claude-sonnet-9"},{"value":"--bad"},{"value":"a b"},{"nope":1}]}}}"#);
        let out = out.replace(",\n            ", ",").replace("[\n            ", "[");
        let l = parse_offered(&out);
        assert_eq!(l, [off("opus", "Opus 9.1", "claude-opus-9-1"), off("claude-opus-9", "Opus 9", "claude-opus-9"), off("claude-sonnet-9", "Sonnet 9", "claude-sonnet-9")]);
        assert!(parse_offered("not json\n{}").is_empty());
        // Aliases keep their place and get the version; a custom name Claude Code offers too is listed once.
        let m = merge(&l, &["claude-opus-9".into(), "mine".into()]);
        assert_eq!(m.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["", "opus", "fable", "sonnet", "haiku", "opusplan", "claude-opus-9", "claude-sonnet-9", "mine"]);
        assert_eq!((m[1].1.as_str(), m[2].1.as_str(), m[6].1.as_str()), ("Opus 9.1", "Fable", "Opus 9"));
        // The running model's entry.
        for (run, want) in [("claude-opus-9-1", "opus"), ("claude-opus-9-1[1m]", "opus"), ("claude-opus-9", "claude-opus-9"), ("claude-opus-4-1", ""), ("opus", "opus"), ("haiku", "haiku"), ("", "")] { assert_eq!(entry_in(&l, run), want, "{run}"); }
        assert_eq!(entry_in(&[], "claude-opus-4-1"), "opus");
        // News: only models the last list didn't have, and nothing on the first fetch.
        assert!(unseen(&[], &l).is_empty() && unseen(&l, &l).is_empty());
        let mut n = l.clone(); n[0] = off("opus", "Opus 9.2", "claude-opus-9-2"); n.push(off("claude-opus-9-1", "Opus 9.1", "claude-opus-9-1"));
        assert_eq!(unseen(&l, &n), ["Opus 9.2"]);
    }
    /// Starts the real `claude` (no message, no tokens, nothing written): `cargo test offered_live -- --ignored --nocapture`.
    #[test] #[ignore]
    fn offered_live() {
        let l = ask_claude().expect("claude gave no model list");
        for o in &l { println!("{} = {} ({})", o.v, o.label, o.id); }
        assert!(l.iter().any(|o| o.v == "opus" && o.id.starts_with("claude-opus-")));
    }
    #[test]
    fn load_file() {
        let d = std::env::temp_dir().join(format!("models-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap();
        let f = d.join("models.json");
        assert!(load(&f, 1).unwrap().is_empty());
        std::fs::write(&f, r#"{"custom":["claude-opus-4-7","claude-opus-4-7","bad name","haiku","x[1m]"]}"#).unwrap();
        assert_eq!(load(&f, 1).unwrap(), ["claude-opus-4-7", "x[1m]"]);
        // Locked: an edit stops, and works on the whole list once the file is free.
        let edit = |cache: &mut Option<Vec<String>>| changed(cache, &f, |l| l.push("new".into())).map(|l| crate::util::write_json(&f, &json!({ "custom": l })));
        let mut cache = None;
        let held = crate::util::hold_locked(&f);
        assert!(edit(&mut cache).is_err() && cache.is_none());
        drop(held);
        assert_eq!(load(&f, 1).unwrap(), ["claude-opus-4-7", "x[1m]"]);
        edit(&mut cache).unwrap();
        assert_eq!(load(&f, 1).unwrap(), ["claude-opus-4-7", "x[1m]", "new"]);
        std::fs::write(&f, "not json").unwrap();
        assert!(load(&f, 1).unwrap().is_empty() && !f.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
