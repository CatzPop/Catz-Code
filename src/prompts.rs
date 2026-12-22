//! Saved prompts: `prompts.json` in the data folder, a global list plus one list per project (label, text).
//! `get` serves a cache (never blocks on IO); `init` / `update` do the file work on a worker thread.
//! Writes skip under backend::PASSIVE; an unparsable file is moved aside, never overwritten. While the file can't be read (locked) the
//! cache stays empty and `update` changes nothing.
#![allow(dead_code)]
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prompt { pub label: String, pub text: String }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prompts {
    #[serde(default = "defaults")]
    pub global: Vec<Prompt>,
    /// Keyed by the project key the dashboard uses (its folder path).
    #[serde(default)]
    pub projects: BTreeMap<String, Vec<Prompt>>,
}

impl Default for Prompts { fn default() -> Self { Prompts { global: defaults(), projects: BTreeMap::new() } } }

fn p(label: &str, text: &str) -> Prompt { Prompt { label: label.into(), text: text.into() } }

pub fn defaults() -> Vec<Prompt> {
    vec![
        p("Review the diff", "Review the current git diff for bugs and missed edge cases. Report findings, most severe first. Don't edit anything."),
        p("Release build", "Run the checks, then build the release binary and tell me when it's ready."),
        p("Plan next part", "Plan the next part of this area as board steps: what's done, what's left, and the order to do it in."),
        p("Commit what's done", "Commit what's finished and verified so far, staging only the files you changed."),
    ]
}

impl Prompts {
    /// Global prompts first, then this project's.
    pub fn for_project(&self, project: &str) -> Vec<Prompt> {
        let mut v = self.global.clone();
        if let Some(l) = self.projects.get(project) { v.extend(l.iter().cloned()); }
        v
    }

    /// Add to the project list (`project` empty = global). A blank label or text is refused; the same label replaces the old text.
    pub fn add(&mut self, project: &str, label: &str, text: &str) -> Result<(), String> {
        let (label, text) = (label.trim(), text.trim());
        if label.is_empty() || text.is_empty() { return Err("A prompt needs a label and text".into()); }
        let list = if project.is_empty() { &mut self.global } else { self.projects.entry(project.to_string()).or_default() };
        match list.iter_mut().find(|x| x.label == label) {
            Some(x) => x.text = text.to_string(),
            None => list.push(p(label, text)),
        }
        Ok(())
    }

    pub fn remove(&mut self, project: &str, label: &str) -> bool {
        let list = if project.is_empty() { Some(&mut self.global) } else { self.projects.get_mut(project) };
        let Some(l) = list else { return false };
        let n = l.len();
        l.retain(|x| x.label != label);
        if !project.is_empty() && self.projects.get(project).is_some_and(|l| l.is_empty()) { self.projects.remove(project); }
        n != if project.is_empty() { self.global.len() } else { self.projects.get(project).map_or(0, |l| l.len()) }
    }

    /// Read the file. Missing = defaults; a damaged one is moved aside and defaults returned. Err = it can't be read now: don't save over it.
    pub fn load(file: &Path, tries: u32) -> Result<Prompts, String> {
        Ok(crate::util::load_saved_json(file, tries, passive(), parse)?.unwrap_or_default())
    }

    /// Write via per-process temp file + rename.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let s = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::util::write_atomic(file, s.as_bytes())
    }
}

pub fn file() -> PathBuf { crate::util::data_dir().join("prompts.json") }
fn passive() -> bool { crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed) }
fn parse(v: serde_json::Value) -> Option<Prompts> { serde_json::from_value(v).ok() }

fn cache() -> &'static Mutex<Option<Prompts>> { static C: OnceLock<Mutex<Option<Prompts>>> = OnceLock::new(); C.get_or_init(|| Mutex::new(None)) }

/// Load the file into the cache on a worker thread (call once at start), as soon as it can be read.
pub fn init() {
    std::thread::spawn(|| {
        let v = Prompts::load(&file(), crate::util::LOAD_TRIES).unwrap_or_else(|e| { eprintln!("{e}"); crate::util::load_when_readable(&file(), passive(), parse).unwrap_or_default() });
        cache().lock().unwrap().get_or_insert(v); // an `update` meanwhile read the file itself
    });
}

/// Cached prompts for a project (global + project); defaults until `init` has finished. No IO.
pub fn get(project: &str) -> Vec<Prompt> {
    match cache().lock().unwrap().as_ref() { Some(c) => c.for_project(project), None => Prompts::default().for_project(project) }
}

/// `f` done to the cache (read from `file` first when it's still empty); an error, and nothing changed, when the file can't be read now.
fn changed(cache: &mut Option<Prompts>, file: &Path, f: impl FnOnce(&mut Prompts) -> Result<(), String>) -> Result<Prompts, String> {
    let mut cur = match cache.take() { Some(c) => c, None => Prompts::load(file, 1)? };
    let r = f(&mut cur);
    *cache = Some(cur.clone());
    r.map(|_| cur)
}

/// Change the cache now, then save on a worker thread (skipped under PASSIVE).
pub fn update(f: impl FnOnce(&mut Prompts) -> Result<(), String> + Send + 'static) -> Result<(), String> {
    let snapshot = changed(&mut cache().lock().unwrap(), &file(), f)?;
    if !passive() {
        std::thread::spawn(move || { let _ = snapshot.save(&file()); });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("prompts-test-{}-{n}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d.join("prompts.json") }

    #[test]
    fn defaults_present() {
        let l = Prompts::default().for_project("X");
        assert_eq!(l.iter().map(|x| x.label.as_str()).collect::<Vec<_>>(), ["Review the diff", "Release build", "Plan next part", "Commit what's done"]);
    }
    #[test]
    fn add_remove_per_project() {
        let mut t = Prompts::default();
        t.add("A", " Lint ", "run lint").unwrap();
        t.add("A", "Lint", "run lint hard").unwrap();
        assert!(t.add("A", "", "x").is_err() && t.add("A", "x", "  ").is_err());
        assert_eq!(t.for_project("A").last().unwrap().text, "run lint hard");
        assert_eq!(t.for_project("B").len(), 4);
        assert!(t.remove("A", "Lint") && !t.remove("A", "Lint"));
        assert!(t.projects.is_empty());
        assert!(t.remove("", "Release build") && t.global.len() == 3);
    }
    #[test]
    fn save_load_roundtrip() {
        let f = tmp("rt");
        let mut t = Prompts::default();
        t.add("A", "Lint", "go").unwrap();
        t.save(&f).unwrap();
        assert_eq!(Prompts::load(&f, 1), Ok(t));
    }
    #[test]
    fn missing_file_gives_defaults() { assert_eq!(Prompts::load(&tmp("none"), 1), Ok(Prompts::default())); }
    #[test]
    fn locked_file_is_not_written_over() {
        let f = tmp("locked");
        let mut t = Prompts::default();
        t.add("A", "Lint", "go").unwrap();
        t.save(&f).unwrap();
        // What `update` does: change the cache, save what comes back.
        let update = |cache: &mut Option<Prompts>| changed(cache, &f, |p| p.add("A", "New", "x")).map(|p| p.save(&f).unwrap());
        let mut cache = None;
        let held = crate::util::hold_locked(&f);
        assert!(update(&mut cache).is_err() && cache.is_none());
        drop(held);
        assert_eq!(Prompts::load(&f, 1).unwrap(), t);
        update(&mut cache).unwrap();
        t.add("A", "New", "x").unwrap();
        assert_eq!((Prompts::load(&f, 1).unwrap(), cache), (t.clone(), Some(t)));
    }
    #[test]
    fn bad_file_moved_aside() {
        let f = tmp("bad");
        std::fs::write(&f, "{ not json").unwrap();
        assert_eq!(Prompts::load(&f, 1), Ok(Prompts::default()));
        assert!(!f.exists());
        let n = std::fs::read_dir(f.parent().unwrap()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains(".bad-")).count();
        assert_eq!(n, 1);
    }
}
