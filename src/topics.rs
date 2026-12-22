// Topic tree per project: project -> nested sub-categories -> chats. Pure model plus load/save of `topics.json`.
// A chat's topic is a path string "Parent/Child" kept in chat-meta `topic` (empty = no topic, sits at the project root).
// Structure edits (rename / move / delete) return a `Remap` the caller applies to every chat's stored path, so no chat is lost.
// Callers: skip `save` under backend::PASSIVE; never call from the UI thread (file IO).
#![allow(dead_code)]
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const MAX_NAME: usize = 60;
pub const MAX_DEPTH: usize = 5;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

/// `projects` is keyed by the project key the dashboard already uses (its folder path).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Topics {
    #[serde(default)]
    pub projects: BTreeMap<String, Vec<Node>>,
}

/// The area seed file (`D:\Projects\Manager\areas-seed.json`): `projects` maps a project path to its area names. Other keys are ignored.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Seed {
    #[serde(default)]
    pub projects: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportReport { pub added: usize, pub skipped: usize, pub unknown: Vec<String>, pub bad: Vec<String> }

impl ImportReport {
    pub fn text(&self) -> String {
        let mut s = format!("Areas import: {} added, {} already there", self.added, self.skipped);
        if !self.unknown.is_empty() { s.push_str(&format!("; unknown projects (not created): {}", self.unknown.join(", "))); }
        if !self.bad.is_empty() { s.push_str(&format!("; refused: {}", self.bad.join(" | "))); }
        s
    }
}

/// Parse a seed file's text (BOM tolerated).
pub fn parse_seed(text: &str) -> Result<Seed, String> {
    serde_json::from_str::<Seed>(text.trim_start_matches('\u{feff}')).map_err(|e| format!("Not an areas seed file: {e}"))
}

// ---- `--areas-import <file>`: the file's text is dropped into `areas-inbox/`; the running dashboard applies it (never a direct topics.json write) ----
pub fn inbox_dir(data: &Path) -> std::path::PathBuf { data.join("areas-inbox") }

/// Called by `catz-code.exe --areas-import`: tmp + rename so the poller never sees half a file.
pub fn write_inbox(dir: &Path, text: &str, now_ms: f64) -> std::io::Result<std::path::PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name = format!("{:015}-{}", now_ms as u64, std::process::id());
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, text)?;
    let f = dir.join(format!("{name}.json"));
    std::fs::rename(&tmp, &f)?;
    Ok(f)
}

/// Text of every `.json` file in the inbox, oldest first; each file is deleted whether it was readable or not.
pub fn drain_inbox(dir: &Path) -> Vec<String> {
    let mut files: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|x| x.to_str()) == Some("json")).collect();
    files.sort();
    files.into_iter().filter_map(|f| { let t = std::fs::read_to_string(&f).ok(); let _ = std::fs::remove_file(&f); t }).collect()
}

/// "Rewrite every chat path under `from` to be under `to`" (to == "" = project root).
#[derive(Clone, Debug, PartialEq)]
pub struct Remap { pub from: String, pub to: String }

impl Remap {
    /// New topic path for a chat that currently has `chat_topic` (unchanged when it isn't under `from`).
    pub fn apply(&self, chat_topic: &str) -> String {
        let p = normalize(chat_topic);
        if p == self.from { return self.to.clone(); }
        match p.strip_prefix(&format!("{}/", self.from)) {
            Some(rest) if self.to.is_empty() => rest.to_string(),
            Some(rest) => format!("{}/{}", self.to, rest),
            None => p,
        }
    }
}

/// Canonical path: segments trimmed, empties dropped, joined with '/'.
pub fn normalize(path: &str) -> String {
    path.split('/').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/")
}
fn segs(path: &str) -> Vec<String> { normalize(path).split('/').filter(|s| !s.is_empty()).map(String::from).collect() }

/// Ok(trimmed name) or why it isn't allowed.
pub fn check_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() { return Err("Topic name is empty".into()); }
    if n.contains('/') || n.contains('\\') { return Err("Topic name can't contain / or \\".into()); }
    if n.chars().count() > MAX_NAME { return Err(format!("Topic name is longer than {MAX_NAME} characters")); }
    Ok(n.to_string())
}

fn same(a: &str, b: &str) -> bool { a.to_lowercase() == b.to_lowercase() }
fn find<'a>(list: &'a [Node], name: &str) -> Option<usize> { list.iter().position(|n| same(&n.name, name)) }

fn list_at<'a>(root: &'a mut Vec<Node>, path: &[String]) -> Option<&'a mut Vec<Node>> {
    let mut cur = root;
    for s in path {
        let i = find(cur, s)?;
        cur = &mut cur[i].children;
    }
    Some(cur)
}
fn list_at_ref<'a>(root: &'a [Node], path: &[String]) -> Option<&'a [Node]> {
    let mut cur = root;
    for s in path { cur = &cur[find(cur, s)?].children; }
    Some(cur)
}
fn depth_of(n: &Node) -> usize { 1 + n.children.iter().map(depth_of).max().unwrap_or(0) }

/// Merge `src` into `dst` (same name, case-insensitive: children merge recursively).
fn insert_merge(dst: &mut Vec<Node>, src: Node) {
    match find(dst, &src.name) {
        Some(i) => for c in src.children { insert_merge(&mut dst[i].children, c); },
        None => dst.push(src),
    }
}
fn sort_nodes(v: &mut Vec<Node>) {
    v.sort_by_key(|n| n.name.to_lowercase());
    for n in v { sort_nodes(&mut n.children); }
}

impl Topics {
    pub fn roots(&self, project: &str) -> &[Node] { self.projects.get(project).map(|v| v.as_slice()).unwrap_or(&[]) }

    pub fn exists(&self, project: &str, path: &str) -> bool {
        let p = segs(path);
        !p.is_empty() && list_at_ref(self.roots(project), &p[..p.len() - 1]).is_some_and(|l| find(l, &p[p.len() - 1]).is_some())
    }

    /// Every topic path of the project, depth-first, siblings in name order ("A", "A/B", "C").
    pub fn paths(&self, project: &str) -> Vec<String> {
        fn walk(l: &[Node], pre: &str, out: &mut Vec<String>) {
            for n in l {
                let p = if pre.is_empty() { n.name.clone() } else { format!("{pre}/{}", n.name) };
                out.push(p.clone());
                walk(&n.children, &p, out);
            }
        }
        let mut out = vec![];
        walk(self.roots(project), "", &mut out);
        out
    }

    /// Create `path` and any missing parents; returns the canonical path (existing case kept). Idempotent.
    pub fn add(&mut self, project: &str, path: &str) -> Result<String, String> {
        let p = segs(path);
        if p.is_empty() { return Err("Topic path is empty".into()); }
        if p.len() > MAX_DEPTH { return Err(format!("Topics nest at most {MAX_DEPTH} levels")); }
        let mut names = vec![];
        for s in &p { names.push(check_name(s)?); }
        let mut cur = self.projects.entry(project.to_string()).or_default();
        let mut canon = vec![];
        for n in names {
            let i = match find(cur, &n) {
                Some(i) => i,
                None => { cur.push(Node { name: n.clone(), children: vec![] }); sort_nodes(cur); find(cur, &n).unwrap() }
            };
            canon.push(cur[i].name.clone());
            cur = &mut cur[i].children;
        }
        Ok(canon.join("/"))
    }

    /// Rename the last segment of `path`. Chats follow through the returned Remap.
    pub fn rename(&mut self, project: &str, path: &str, new_name: &str) -> Result<Remap, String> {
        let new_name = check_name(new_name)?;
        let p = segs(path);
        let (last, parent) = p.split_last().ok_or("Topic path is empty")?;
        let root = self.projects.get_mut(project).ok_or("Unknown topic")?;
        let list = list_at(root, parent).ok_or("Unknown topic")?;
        let i = find(list, last).ok_or("Unknown topic")?;
        if let Some(j) = find(list, &new_name) { if j != i { return Err(format!("\"{new_name}\" already exists here")); } }
        list[i].name = new_name.clone();
        sort_nodes(list);
        let from = p.join("/");
        let to = if parent.is_empty() { new_name } else { format!("{}/{}", parent.join("/"), new_name) };
        Ok(Remap { from, to })
    }

    /// Move `path` (with everything under it) below `new_parent` ("" = project root). A same-named sibling there is merged.
    pub fn move_to(&mut self, project: &str, path: &str, new_parent: &str) -> Result<Remap, String> {
        let p = segs(path);
        let np = segs(new_parent);
        let (last, parent) = p.split_last().ok_or("Topic path is empty")?;
        if np.len() >= p.len() && np.iter().zip(&p).all(|(a, b)| same(a, b)) {
            return Err("Can't move a topic into itself".into());
        }
        if parent.len() == np.len() && parent.iter().zip(&np).all(|(a, b)| same(a, b)) { return Ok(Remap { from: p.join("/"), to: p.join("/") }); }
        let root = self.projects.get_mut(project).ok_or("Unknown topic")?;
        // Validate before touching anything.
        let node = {
            let l = list_at(root, parent).ok_or("Unknown topic")?;
            let i = find(l, last).ok_or("Unknown topic")?;
            l[i].clone()
        };
        if list_at(root, &np).is_none() { return Err("Unknown target topic".into()); }
        if np.len() + depth_of(&node) > MAX_DEPTH { return Err(format!("Topics nest at most {MAX_DEPTH} levels")); }
        let l = list_at(root, parent).unwrap();
        let i = find(l, last).unwrap();
        let node = l.remove(i);
        let name = node.name.clone();
        let dst = list_at(root, &np).unwrap();
        insert_merge(dst, node);
        sort_nodes(dst);
        let to = if np.is_empty() { name } else { format!("{}/{}", np.join("/"), name) };
        Ok(Remap { from: p.join("/"), to })
    }

    /// Delete one topic; its sub-topics and chats move up to its parent (merged by name). Never drops a chat.
    pub fn delete(&mut self, project: &str, path: &str) -> Result<Remap, String> {
        let p = segs(path);
        let (last, parent) = p.split_last().ok_or("Topic path is empty")?;
        let root = self.projects.get_mut(project).ok_or("Unknown topic")?;
        let list = list_at(root, parent).ok_or("Unknown topic")?;
        let i = find(list, last).ok_or("Unknown topic")?;
        let node = list.remove(i);
        for c in node.children { insert_merge(list, c); }
        sort_nodes(list);
        if self.projects.get(project).is_some_and(|r| r.is_empty()) { self.projects.remove(project); }
        Ok(Remap { from: p.join("/"), to: parent.join("/") })
    }

    /// Chat paths that no longer name a topic fall back to their nearest existing ancestor ("" = root).
    pub fn resolve(&self, project: &str, chat_topic: &str) -> String {
        let mut p = segs(chat_topic);
        while !p.is_empty() && !self.exists(project, &p.join("/")) { p.pop(); }
        p.join("/")
    }

    /// Topic for a new chat from its title: the best-matching existing topic, or None when nothing fits.
    /// `chats` = (topic path, title) of this project's existing chats; their titles teach each topic its vocabulary.
    pub fn suggest(&self, project: &str, title: &str, chats: &[(&str, &str)]) -> Option<String> {
        let words = tokens(title);
        if words.is_empty() { return None; }
        let mut best: Option<(u32, usize, String)> = None;
        for path in self.paths(project) {
            let parts: Vec<&str> = path.split('/').collect();
            let mut score = 0u32;
            let mut leaf_hit = false;
            for (i, part) in parts.iter().enumerate() {
                let hits = tokens(part).iter().filter(|t| words.contains(t)).count() as u32;
                if i + 1 == parts.len() { leaf_hit = hits > 0; score += hits * 4; } else { score += hits * 2; }
            }
            let mut learned = 0u32;
            for (cp, ct) in chats {
                let cp = normalize(cp);
                if cp == path || cp.starts_with(&format!("{path}/")) {
                    learned += tokens(ct).iter().filter(|t| words.contains(t)).count() as u32;
                }
            }
            score += learned.min(6);
            if !leaf_hit && learned < 2 { continue; }
            let cand = (score, parts.len(), path);
            if best.as_ref().is_none_or(|b| (cand.0, cand.1) > (b.0, b.1)) { best = Some(cand); }
        }
        best.map(|b| b.2)
    }

    /// Area for a chat started for a board step: the step's `Area:` line (true = it had one), else the best `suggest()` match
    /// for the stage title, else "General". Not created here: the caller `add`s it.
    pub fn step_area(&self, project: &str, step_area: Option<&str>, stage_title: &str) -> (String, bool) {
        if let Some(a) = step_area.map(normalize).filter(|a| !a.is_empty()) { return (self.canonical(project, &a).unwrap_or(a), true); }
        (self.suggest(project, stage_title, &[]).unwrap_or_else(|| "General".into()), false)
    }

    /// `path` spelled the way the tree already has it (case-insensitive match), None if it isn't in the tree.
    pub fn canonical(&self, project: &str, path: &str) -> Option<String> {
        let p = segs(path);
        let mut cur = self.roots(project);
        let mut out = vec![];
        for s in &p { let n = &cur[find(cur, s)?]; out.push(n.name.clone()); cur = &n.children; }
        (!out.is_empty()).then(|| out.join("/"))
    }

    /// Add the areas of a seed to the projects it names. Adds only: nothing is renamed, moved or removed.
    /// `known` = the dashboard's project paths; a seed path that matches none is reported, not created.
    pub fn import(&mut self, seed: &Seed, known: &[String]) -> ImportReport {
        let norm = |s: &str| s.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
        let mut r = ImportReport::default();
        for (path, areas) in &seed.projects {
            let Some(key) = known.iter().find(|k| norm(k) == norm(path)) else { r.unknown.push(path.clone()); continue };
            for a in areas {
                if self.canonical(key, a).is_some() { r.skipped += 1; continue; }
                match self.add(key, a) { Ok(_) => r.added += 1, Err(e) => r.bad.push(format!("{path}: {a}: {e}")) }
            }
        }
        r
    }

    /// Read `topics.json`. A damaged file is moved aside; one that can't be read now is marked (`util::set_unread`): no save writes over it.
    pub fn load(file: &Path) -> Topics {
        crate::util::load_or_mark_json(file, crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed), Topics::parse)
    }
    /// None = not a topics file (damaged).
    pub fn parse(v: serde_json::Value) -> Option<Topics> { serde_json::from_value(v).ok() }

    /// The file, read late, and what this run added become one tree. An area in both keeps the file's spelling (the chats and plans saved
    /// before use it); the returned remaps (project, remap) bring what this run stored under its own spelling along.
    pub fn merge_under(&mut self, saved: Topics) -> Vec<(String, Remap)> {
        let mine = std::mem::replace(self, saved);
        for (project, nodes) in &mine.projects {
            let list = self.projects.entry(project.clone()).or_default();
            for n in nodes { insert_merge(list, n.clone()); }
            sort_nodes(list);
        }
        // Deepest first: a parent's remap would change the paths the children's look for.
        mine.projects.keys().flat_map(|p| mine.paths(p).into_iter().rev().map(move |a| (p, a)))
            .filter_map(|(p, from)| { let to = self.canonical(p, &from)?; (to != from).then(|| (p.clone(), Remap { from, to })) }).collect()
    }

    /// Write via per-process temp file + rename.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let s = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::util::write_atomic(file, s.as_bytes())
    }
}

const STOP: &[&str] = &["the", "and", "for", "with", "from", "into", "this", "that", "new", "add", "fix", "use", "make", "chat", "test", "tests"];

/// Lowercase alphanumeric words of 3+ letters, minus filler, with a trailing plural 's' removed.
fn tokens(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 3)
        .map(|w| { let w = w.to_lowercase(); if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") { w[..w.len() - 1].to_string() } else { w } })
        .filter(|w| !STOP.contains(&w.as_str())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    const P: &str = "D:/proj";

    fn tree() -> Topics {
        let mut t = Topics::default();
        for p in ["Game/Empire", "Game/Singularity", "Phone", "Board/Stages"] { t.add(P, p).unwrap(); }
        t
    }

    #[test]
    fn add_builds_parents_and_is_idempotent() {
        let mut t = tree();
        assert_eq!(t.paths(P), ["Board", "Board/Stages", "Game", "Game/Empire", "Game/Singularity", "Phone"]);
        assert_eq!(t.add(P, " game / empire ").unwrap(), "Game/Empire");
        assert_eq!(t.paths(P).len(), 6);
        assert!(t.add(P, "").is_err());
        assert!(t.add(P, "a/b/c/d/e/f").is_err());
        assert!(t.add(P, "a\\b").is_err());
    }

    #[test]
    fn rename_remaps_subtree() {
        let mut t = tree();
        let r = t.rename(P, "Game", "Games").unwrap();
        assert_eq!(r.apply("Game"), "Games");
        assert_eq!(r.apply("Game/Empire"), "Games/Empire");
        assert_eq!(r.apply("Gamer"), "Gamer");
        assert_eq!(r.apply("Phone"), "Phone");
        assert!(t.exists(P, "Games/Empire") && !t.exists(P, "Game"));
        assert!(t.rename(P, "Games", "phone").is_err());
        assert!(t.rename(P, "Nope", "X").is_err());
    }

    #[test]
    fn move_remaps_and_guards() {
        let mut t = tree();
        let r = t.move_to(P, "Game/Empire", "Board").unwrap();
        assert_eq!(r.apply("Game/Empire"), "Board/Empire");
        assert_eq!(r.apply("Game/Singularity"), "Game/Singularity");
        assert!(t.exists(P, "Board/Empire") && !t.exists(P, "Game/Empire"));
        assert!(t.move_to(P, "Game", "Game/Singularity").is_err());
        assert!(t.move_to(P, "Game", "Game").is_err());
        assert!(t.move_to(P, "Phone", "Nope").is_err());
        let r = t.move_to(P, "Board/Empire", "").unwrap();
        assert_eq!(r.apply("Board/Empire"), "Empire");
        assert_eq!(t.move_to(P, "Empire", "").unwrap().apply("Empire"), "Empire");
    }

    #[test]
    fn move_merges_same_name() {
        let mut t = tree();
        t.add(P, "Board/Phone/Layout").unwrap();
        t.add(P, "Phone/Remote").unwrap();
        let r = t.move_to(P, "Phone", "Board").unwrap();
        assert_eq!(r.apply("Phone/Remote"), "Board/Phone/Remote");
        assert!(t.exists(P, "Board/Phone/Layout") && t.exists(P, "Board/Phone/Remote") && !t.exists(P, "Phone"));
    }

    #[test]
    fn move_depth_limit_changes_nothing() {
        let mut t = Topics::default();
        t.add(P, "A/B/C/D").unwrap();
        t.add(P, "X/Y/Z").unwrap();
        let before = t.clone();
        assert!(t.move_to(P, "A", "X/Y/Z").is_err());
        assert_eq!(t, before);
    }

    #[test]
    fn delete_hoists_children_and_chats() {
        let mut t = tree();
        let r = t.delete(P, "Game").unwrap();
        assert_eq!(r.apply("Game"), "");
        assert_eq!(r.apply("Game/Empire"), "Empire");
        assert!(t.exists(P, "Empire") && t.exists(P, "Singularity") && !t.exists(P, "Game"));
        let r = t.delete(P, "Board/Stages").unwrap();
        assert_eq!(r.apply("Board/Stages"), "Board");
        assert!(t.delete(P, "Board/Nope").is_err());
        for p in t.paths(P) { t.delete(P, &p).ok(); }
        t.delete(P, "Phone").ok();
    }

    #[test]
    fn resolve_falls_back_to_ancestor() {
        let t = tree();
        assert_eq!(t.resolve(P, "Game/Empire/Gone"), "Game/Empire");
        assert_eq!(t.resolve(P, "Gone/Deeper"), "");
        assert_eq!(t.resolve(P, ""), "");
    }

    #[test]
    fn suggest_matches_title_and_learns_from_chats() {
        let t = tree();
        assert_eq!(t.suggest(P, "Empire game: tech tree", &[]).as_deref(), Some("Game/Empire"));
        assert_eq!(t.suggest(P, "Phone page layout", &[]).as_deref(), Some("Phone"));
        assert_eq!(t.suggest(P, "Fix the stages parser", &[]).as_deref(), Some("Board/Stages"));
        assert_eq!(t.suggest(P, "Rewrite the updater", &[]), None);
        assert_eq!(t.suggest(P, "", &[]), None);
        let chats = [("Phone", "QR pairing for remote access"), ("Phone", "pairing codes expire")];
        assert_eq!(t.suggest(P, "Pairing flow rework", &chats).as_deref(), Some("Phone"));
        assert_eq!(t.suggest(P, "Pairing flow rework", &[]), None);
        assert_eq!(t.suggest("other", "Empire", &[]), None);
        // the chat's name shares nothing with an area, its first message does: joined text still matches
        assert_eq!(t.suggest(P, "Rewrite the updater Phone page layout", &[]).as_deref(), Some("Phone"));
        assert_eq!(t.suggest(P, "Rewrite the updater run it again", &[]), None);
    }

    #[test]
    fn import_adds_missing_areas_only() {
        let seed = parse_seed("\u{feff}{\"_note\":\"x\",\"projects\":{\"D:\\\\Proj\\\\A\":[\"Phone\",\"phone\",\"Board\"],\"D:\\\\Nowhere\":[\"X\"],\"D:/Proj/B\":[\"Bad/Name/Ok\"]}}").unwrap();
        let known = vec!["D:\\Proj\\A".to_string(), "d:\\proj\\b\\".to_string()];
        let mut t = Topics::default();
        t.add(&known[0], "PHONE").unwrap();
        let r = t.import(&seed, &known);
        assert_eq!((r.added, r.skipped), (2, 2), "{r:?}");   // Board + Bad/Name/Ok added; PHONE and phone already there
        assert_eq!(r.unknown, vec!["D:\\Nowhere".to_string()]);
        assert!(!t.projects.contains_key("D:\\Nowhere"), "unknown projects are not created");
        assert_eq!(t.paths(&known[0]), vec!["Board", "PHONE"], "existing names are never renamed");
        let r2 = t.import(&seed, &known);
        assert_eq!((r2.added, r2.skipped), (0, 4), "second run changes nothing");
        assert!(parse_seed("[1]").is_err());
    }

    #[test]
    fn step_area_line_then_stage_title_then_general() {
        let t = tree();
        assert_eq!(t.step_area(P, Some("phone"), "Anything"), ("Phone".into(), true));
        assert_eq!(t.step_area(P, Some("Brand new"), ""), ("Brand new".into(), true));
        assert_eq!(t.step_area(P, None, "Phone page layout"), ("Phone".into(), false));
        assert_eq!(t.step_area(P, None, "Rewrite the updater"), ("General".into(), false));
    }

    #[test]
    fn locked_file_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("topics-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("topics.json");
        tree().save(&f).unwrap();
        let held = crate::util::hold_locked(&f);
        let mut t = Topics::load(&f);
        t.add(P, "New").unwrap();
        let while_held = t.save(&f);
        drop(held);
        assert!(while_held.is_err() && t.save(&f).is_err());
        assert_eq!(serde_json::from_slice::<Topics>(&std::fs::read(&f).unwrap()).unwrap(), tree());
        // JSON of the wrong shape is damage: kept beside, and a new tree can be saved.
        let f = dir.join("shape.json");
        std::fs::write(&f, r#"{"projects":5}"#).unwrap();
        assert_eq!(Topics::load(&f), Topics::default());
        assert!(!f.exists() && t.save(&f).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Locked at the start, free later (`load_unread_files`).
    #[test]
    fn locked_file_comes_back_with_the_new_areas() {
        let dir = std::env::temp_dir().join(format!("topics-late-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("topics.json");
        tree().save(&f).unwrap();
        let held = crate::util::hold_locked(&f);
        let mut t = Topics::load(&f);
        for p in ["New/Sub", "game/empire/Tech", "game/Extra"] { t.add(P, p).unwrap(); }
        t.add("D:/other", "Own").unwrap();
        assert!(t.save(&f).is_err());
        drop(held);
        let remaps = t.merge_under(crate::util::load_saved_json(&f, 1, false, Topics::parse).unwrap().unwrap());
        crate::util::set_unread(&f, false);
        t.save(&f).unwrap();
        let r = Topics::load(&f);
        assert_eq!(r.paths(P), ["Board", "Board/Stages", "Game", "Game/Empire", "Game/Empire/Tech", "Game/Extra", "Game/Singularity", "New", "New/Sub", "Phone"]);
        assert_eq!(r.paths("D:/other"), ["Own"]);
        // What this run filed under its own spelling follows to the file's.
        let follow = |path: &str| remaps.iter().fold(path.to_string(), |a, (p, m)| { assert_eq!(p, P); m.apply(&a) });
        assert_eq!(["game", "game/empire", "game/empire/Tech", "game/Extra", "New/Sub"].map(follow), ["Game", "Game/Empire", "Game/Empire/Tech", "Game/Extra", "New/Sub"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_round_trip_and_bad_file_kept() {
        let dir = std::env::temp_dir().join(format!("topics-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("topics.json");
        assert_eq!(Topics::load(&f), Topics::default());
        let t = tree();
        t.save(&f).unwrap();
        assert_eq!(Topics::load(&f), t);
        std::fs::write(&f, "{ not json").unwrap();
        assert_eq!(Topics::load(&f), Topics::default());
        assert!(!f.exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains("bad-")).count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
