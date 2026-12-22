// Plan per area: the parts of an area (a topic path in a project), each todo / doing / done and the chat working on it.
// Pure model + `plans.json` (tmp + rename, no write under PASSIVE). "Plan next part" only builds the prompt text here; the
// backend sends it to the area's chat when the user clicks, nothing runs by itself.
#![allow(dead_code)]
use crate::topics::{Remap, normalize};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const MAX_TITLE: usize = 120;
pub const MAX_PARTS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PartState { Todo, Doing, Done }

impl PartState {
    pub fn as_str(self) -> &'static str { match self { PartState::Todo => "todo", PartState::Doing => "doing", PartState::Done => "done" } }
    pub fn parse(s: &str) -> Option<PartState> { match s { "todo" => Some(PartState::Todo), "doing" => Some(PartState::Doing), "done" => Some(PartState::Done), _ => None } }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub id: u32,
    pub title: String,
    pub state: PartState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
}

/// What `update_part` changes (None = leave). `chat: Some(None)` clears the chat.
#[derive(Clone, Debug, Default)]
pub struct PartUpdate { pub title: Option<String>, pub state: Option<PartState>, pub chat: Option<Option<String>> }

/// project key -> area (topic path, "" = whole project) -> parts in order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plans {
    #[serde(default)]
    pub projects: BTreeMap<String, BTreeMap<String, Vec<Part>>>,
    #[serde(default)]
    pub next_id: u32,
}

impl Plans {
    pub fn parts(&self, project: &str, area: &str) -> &[Part] {
        self.projects.get(project).and_then(|m| m.get(&normalize(area))).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn add_part(&mut self, project: &str, area: &str, title: &str) -> Result<u32, String> {
        let title = clean_title(title)?;
        let list = self.projects.entry(project.to_string()).or_default().entry(normalize(area)).or_default();
        if list.len() >= MAX_PARTS { return Err(format!("An area holds at most {MAX_PARTS} parts")); }
        self.next_id += 1;
        let id = self.next_id;
        list.push(Part { id, title, state: PartState::Todo, chat: None });
        Ok(id)
    }

    pub fn update_part(&mut self, project: &str, area: &str, id: u32, u: PartUpdate) -> Result<(), String> {
        let title = match &u.title { Some(t) => Some(clean_title(t)?), None => None };
        let p = self.projects.get_mut(project).and_then(|m| m.get_mut(&normalize(area))).and_then(|l| l.iter_mut().find(|p| p.id == id)).ok_or("No such part")?;
        if let Some(t) = title { p.title = t; }
        if let Some(s) = u.state { p.state = s; }
        if let Some(c) = u.chat { p.chat = c.filter(|c| !c.is_empty()); }
        Ok(())
    }

    pub fn remove_part(&mut self, project: &str, area: &str, id: u32) -> bool {
        let area = normalize(area);
        let Some(m) = self.projects.get_mut(project) else { return false };
        let Some(l) = m.get_mut(&area) else { return false };
        let n = l.len();
        l.retain(|p| p.id != id);
        let removed = l.len() != n;
        if l.is_empty() { m.remove(&area); }
        if m.is_empty() { self.projects.remove(project); }
        removed
    }

    /// First part still to do in the area.
    pub fn next_todo(&self, project: &str, area: &str) -> Option<&Part> { self.parts(project, area).iter().find(|p| p.state == PartState::Todo) }

    /// A topic was renamed / moved / deleted: its areas follow (parts of a deleted topic land in its parent, merged after any parts already there).
    pub fn remap(&mut self, project: &str, r: &Remap) {
        let Some(m) = self.projects.get_mut(project) else { return };
        let old: Vec<String> = m.keys().cloned().collect();
        let mut moved: Vec<(String, Vec<Part>)> = vec![];
        for a in old {
            let to = r.apply(&a);
            if to != a { if let Some(v) = m.remove(&a) { moved.push((to, v)); } }
        }
        for (to, v) in moved { m.entry(to).or_default().extend(v); }
    }

    /// A chat's session id changed.
    pub fn rename_chat(&mut self, old: &str, new: &str) {
        for p in self.projects.values_mut().flat_map(|m| m.values_mut()).flatten() { if p.chat.as_deref() == Some(old) { p.chat = Some(new.to_string()); } }
    }

    /// A damaged file is moved aside; one that can't be read now is marked (`util::set_unread`): no save writes over it.
    pub fn load(file: &Path) -> Plans {
        crate::util::load_or_mark_json(file, crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed), Plans::parse)
    }
    /// None = not a plans file (damaged).
    pub fn parse(v: serde_json::Value) -> Option<Plans> {
        let mut p: Plans = serde_json::from_value(v).ok()?;
        p.next_id = p.next_id.max(p.ids().max().unwrap_or(0));
        Some(p)
    }
    fn ids(&self) -> impl Iterator<Item = u32> + '_ { self.projects.values().flat_map(|m| m.values()).flatten().map(|x| x.id) }

    /// The file, read late, goes under what this run made: its parts come first in their area. Where ids clash the file's part gets a
    /// fresh one: this run's ids may be in use (a click on its way), the file's were never shown. No part is dropped, also above `MAX_PARTS`.
    pub fn merge_under(&mut self, saved: Plans) {
        let mine: std::collections::HashSet<u32> = self.ids().collect();
        self.next_id = self.next_id.max(saved.next_id);
        for (project, areas) in saved.projects {
            for (area, mut parts) in areas {
                for p in parts.iter_mut().filter(|p| mine.contains(&p.id)) { self.next_id += 1; p.id = self.next_id; }
                let list = self.projects.entry(project.clone()).or_default().entry(area).or_default();
                parts.append(list);
                *list = parts;
            }
        }
    }

    /// tmp + rename; `passive` (selftests, `--shot` copies) never writes.
    pub fn save(&self, file: &Path, passive: bool) {
        if passive { return; }
        if let Ok(s) = serde_json::to_string_pretty(self) { let _ = crate::util::write_atomic(file, s.as_bytes()); }
    }
}

fn clean_title(t: &str) -> Result<String, String> {
    let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() { return Err("A part needs a title".into()); }
    if t.chars().count() > MAX_TITLE { return Err(format!("Keep a part title under {MAX_TITLE} characters")); }
    Ok(t)
}

/// The prompt "Plan next part" sends to the area's chat: plan only, no work until the user agrees.
pub fn next_part_prompt(area: &str, parts: &[Part], target: &Part) -> String {
    let area = if normalize(area).is_empty() { "this project".to_string() } else { format!("the area \"{}\"", normalize(area)) };
    let list: String = parts.iter().map(|p| format!("- [{}] {}\n", match p.state { PartState::Done => "x", PartState::Doing => "~", PartState::Todo => " " }, p.title)).collect();
    format!("Plan the next part of {area}: \"{}\".\nAll parts so far:\n{list}\nWrite a short plan for that part (files, steps, how to check it). Don't start the work until I say so.", target.title)
}

#[cfg(test)]
mod tests {
    use super::*;
    const P: &str = "D:/proj";

    #[test]
    fn add_update_remove() {
        let mut s = Plans::default();
        let a = s.add_part(P, "UI/Home", "  Tree   columns ").unwrap();
        let b = s.add_part(P, "UI//Home/", "Inspector").unwrap();
        assert_eq!(s.parts(P, "UI/Home").iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Tree columns", "Inspector"]);
        assert_ne!(a, b);
        assert_eq!(s.next_todo(P, "UI/Home").unwrap().id, a);
        s.update_part(P, "UI/Home", a, PartUpdate { state: Some(PartState::Done), chat: Some(Some("c1".into())), ..Default::default() }).unwrap();
        assert_eq!(s.next_todo(P, "UI/Home").unwrap().id, b);
        assert_eq!(s.parts(P, "UI/Home")[0].chat.as_deref(), Some("c1"));
        s.update_part(P, "UI/Home", a, PartUpdate { chat: Some(None), title: Some("Tree".into()), ..Default::default() }).unwrap();
        assert!(s.parts(P, "UI/Home")[0].chat.is_none());
        assert!(s.update_part(P, "UI/Home", 999, PartUpdate::default()).is_err());
        assert!(s.add_part(P, "UI", "   ").is_err());
        assert!(s.add_part(P, "UI", &"x".repeat(MAX_TITLE + 1)).is_err());
        assert!(s.remove_part(P, "UI/Home", a) && !s.remove_part(P, "UI/Home", a));
        assert!(s.remove_part(P, "UI/Home", b));
        assert!(s.projects.is_empty());
    }

    #[test]
    fn remap_follows_topics_and_merges() {
        let mut s = Plans::default();
        s.add_part(P, "UI", "one").unwrap();
        s.add_part(P, "UI/Home", "two").unwrap();
        s.add_part(P, "Backend", "three").unwrap();
        s.remap(P, &Remap { from: "UI".into(), to: "Front".into() });
        assert_eq!(s.parts(P, "Front")[0].title, "one");
        assert_eq!(s.parts(P, "Front/Home")[0].title, "two");
        assert!(s.parts(P, "UI").is_empty());
        // delete "Front/Home": its parts land in "Front" after the ones already there
        s.remap(P, &Remap { from: "Front/Home".into(), to: "Front".into() });
        assert_eq!(s.parts(P, "Front").iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        // to the project root
        s.remap(P, &Remap { from: "Backend".into(), to: String::new() });
        assert_eq!(s.parts(P, "")[0].title, "three");
    }

    #[test]
    fn chat_rename_and_prompt() {
        let mut s = Plans::default();
        let id = s.add_part(P, "A", "first").unwrap();
        s.add_part(P, "A", "second").unwrap();
        s.update_part(P, "A", id, PartUpdate { state: Some(PartState::Done), chat: Some(Some("old".into())), ..Default::default() }).unwrap();
        s.rename_chat("old", "new");
        assert_eq!(s.parts(P, "A")[0].chat.as_deref(), Some("new"));
        let t = s.next_todo(P, "A").unwrap().clone();
        let p = next_part_prompt("A", s.parts(P, "A"), &t);
        assert!(p.contains("\"second\"") && p.contains("- [x] first") && p.contains("- [ ] second") && p.contains("Don't start"));
    }

    #[test]
    fn locked_file_is_not_written_over() {
        let d = std::env::temp_dir().join(format!("plan-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("plans.json");
        let mut s = Plans::default();
        s.add_part(P, "A", "x").unwrap();
        s.save(&f, false);
        let held = crate::util::hold_locked(&f);
        let mut l = Plans::load(&f);
        l.add_part(P, "A", "new").unwrap();
        l.save(&f, false);
        drop(held);
        l.save(&f, false);
        assert_eq!(serde_json::from_slice::<Plans>(&std::fs::read(&f).unwrap()).unwrap(), s);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Locked at the start, free later (`load_unread_files`).
    #[test]
    fn locked_file_comes_back_under_the_new_parts() {
        let d = std::env::temp_dir().join(format!("plan-late-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("plans.json");
        let mut s = Plans::default();
        for (a, t) in [("A", "old 1"), ("A", "old 2"), ("B", "old 3")] { s.add_part(P, a, t).unwrap(); }
        s.save(&f, false);
        let held = crate::util::hold_locked(&f);
        let mut l = Plans::load(&f);
        let new = l.add_part(P, "A", "new").unwrap();
        l.add_part("D:/other", "", "own").unwrap();
        l.save(&f, false);
        drop(held);
        l.merge_under(crate::util::load_saved_json(&f, 1, false, Plans::parse).unwrap().unwrap());
        crate::util::set_unread(&f, false);
        l.save(&f, false);
        let mut r = Plans::load(&f);
        let titles = |r: &Plans, p: &str, a: &str| r.parts(p, a).iter().map(|x| x.title.clone()).collect::<Vec<_>>();
        assert_eq!((titles(&r, P, "A"), titles(&r, P, "B"), titles(&r, "D:/other", "")), (vec!["old 1".into(), "old 2".into(), "new".to_string()], vec!["old 3".to_string()], vec!["own".to_string()]));
        assert_eq!(r.parts(P, "A")[2].id, new, "this run's id stays");
        let next = r.add_part(P, "A", "later").unwrap();
        let ids: Vec<u32> = r.ids().collect();
        assert_eq!((ids.iter().collect::<std::collections::HashSet<_>>().len(), ids.iter().max()), (6, Some(&next)), "{ids:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn save_load_and_bad_file() {
        let d = std::env::temp_dir().join(format!("plan-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("plans.json");
        let mut s = Plans::default();
        s.add_part(P, "A", "x").unwrap();
        s.save(&f, true);
        assert!(!f.exists(), "passive must not write");
        s.save(&f, false);
        let l = Plans::load(&f);
        assert_eq!(l, s);
        std::fs::write(&f, "{ not json").unwrap();
        assert_eq!(Plans::load(&f), Plans::default());
        assert!(!f.exists(), "bad file moved aside");
        let _ = std::fs::remove_dir_all(&d);
    }
}
