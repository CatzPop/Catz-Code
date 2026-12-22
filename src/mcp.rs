//! Which of the user's own MCP servers (`mcpServers` at the top of `~/.claude.json`, "user" scope) a dashboard chat starts.
//! Every chat used to start all of them (each a node process of 50-125 MB, per chat). Now each server is On, Off or Auto per project
//! (`mcp-servers.json`: project path -> server -> true/false; absent = Auto). Auto = on when the project's transcripts (its own
//! `~/.claude/projects/<folder>` and its board worktrees') called the server at least `AUTO_MIN_CALLS` times in files written in the
//! last `AUTO_DAYS` days, counted by `scan_usage` (own thread, appended bytes only, `mcp-usage.json`). Until the first count is in,
//! Auto = on (the old behaviour). The servers a chat must not start go to `claude` as `deniedMcpServers` in a `--settings` file:
//! unlike `--strict-mcp-config` that keeps the claude.ai connectors, project servers and the chat's own `terminal` server.
use crate::util::{data_dir, home, load_saved, norm_path, now_ms, projects_dir, read_json, read_lines_from, write_atomic, LOAD_TRIES};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Auto turns a server on for a project whose chats called it at least this often in the last `AUTO_DAYS` days.
pub const AUTO_MIN_CALLS: u32 = 10;
pub const AUTO_DAYS: f64 = 30.0;

fn claude_json() -> PathBuf { home().join(".claude.json") }
fn choice_file() -> PathBuf { data_dir().join("mcp-servers.json") }
fn usage_file() -> PathBuf { data_dir().join("mcp-usage.json") }

/// Names of the user-scope servers, sorted. `~/.claude.json` is re-read only when its size or mtime changed (Claude Code rewrites it often).
pub fn user_servers() -> Vec<String> {
    static CACHE: Mutex<Option<((u64, std::time::SystemTime), Vec<String>)>> = Mutex::new(None);
    let p = claude_json();
    let Ok(md) = std::fs::metadata(&p) else { return vec![] };
    let sig = (md.len(), md.modified().unwrap_or(std::time::UNIX_EPOCH));
    let mut c = CACHE.lock().unwrap();
    if let Some((s, v)) = c.as_ref() { if *s == sig { return v.clone(); } }
    // A half-written file (Claude Code mid-save) reads as None: keep the last good list and try again next time.
    let Some(j) = read_json(&p) else { return c.as_ref().map(|x| x.1.clone()).unwrap_or_default() };
    let v = names_of(&j);
    *c = Some((sig, v.clone()));
    v
}

fn names_of(j: &Value) -> Vec<String> {
    let mut v: Vec<String> = j["mcpServers"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
    v.sort_by_key(|s| s.to_lowercase());
    v
}

/// A server's name as it appears in its tools' names (`mcp__<name>__tool`): anything but letters, digits, `_` and `-` becomes `_`.
pub fn tool_prefix(server: &str) -> String { server.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect() }

// ---------- the user's choices ----------
/// Project path (as saved) -> server -> on (true) / off (false). A server not listed is Auto.
pub type Choices = HashMap<String, HashMap<String, bool>>;

/// The saved choices; the last good ones while the file can't be read (a chat started then must not get servers the user turned off).
pub fn load_choices() -> Choices {
    static LAST: Mutex<Option<Choices>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    match load_saved(&choice_file(), 1, true) { // `true`: moving a damaged file aside is up to `save_set`
        Ok(v) => { let c = v.map(|v| choices_from(&v)).unwrap_or_default(); *last = Some(c.clone()); c }
        Err(_) => last.clone().unwrap_or_default(),
    }
}
fn choices_from(v: &Value) -> Choices {
    let mut out = Choices::new();
    for (p, x) in v["projects"].as_object().into_iter().flatten() {
        let m = match x {
            Value::Object(o) => o.iter().filter_map(|(k, b)| Some((k.clone(), b.as_bool()?))).collect(),
            Value::Array(a) => a.iter().filter_map(|s| Some((s.as_str()?.to_string(), true))).collect(), // first version: a list of ticked servers
            _ => HashMap::new(),
        };
        out.insert(p.clone(), m);
    }
    out
}

/// The overrides of `project` (matched without case or trailing slash).
pub fn set_for(choices: &Choices, project: &str) -> HashMap<String, bool> {
    let n = norm_path(project);
    choices.iter().find(|(k, _)| norm_path(k) == n).map(|(_, v)| v.clone()).unwrap_or_default()
}

/// Save one project's overrides (servers left out = Auto). A damaged file is moved aside; one that can't be read now stays as it is (an error).
pub fn save_set(project: &str, set: &HashMap<String, bool>) -> Result<(), String> { save_set_in(&choice_file(), project, set) }
fn save_set_in(f: &Path, project: &str, set: &HashMap<String, bool>) -> Result<(), String> {
    let passive = crate::backend::PASSIVE.load(std::sync::atomic::Ordering::Relaxed);
    let mut all = load_saved(f, LOAD_TRIES, passive).map_err(|e| format!("Couldn't save the MCP servers: {e}"))?.unwrap_or_else(|| json!({}));
    if !all["projects"].is_object() { all["projects"] = json!({}); }
    let m = all["projects"].as_object_mut().unwrap();
    let n = norm_path(project);
    m.retain(|k, _| norm_path(k) != n);
    if !set.is_empty() { m.insert(project.to_string(), json!(set)); }
    write_atomic(f, &serde_json::to_vec_pretty(&all).unwrap_or_default()).map_err(|e| format!("Couldn't save the MCP servers: {e}"))
}

// ---------- what each project used ----------
/// The transcript folder name of a project: its path with every non-alphanumeric character as `-` (Claude Code's own naming).
pub fn folder_of(project: &str) -> String { project.trim_end_matches(['/', '\\']).chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect() }

/// Is transcript folder `folder` the one of project folder `pf` or of a folder inside it (a subfolder, a board worktree)? Folder names
/// can't tell `a\b` from `a-b`, so this can also match a sibling; `calls_for` keeps the deepest project that matches.
fn folder_in(folder: &str, pf: &str) -> bool { let (f, p) = (folder.to_ascii_lowercase(), pf.to_ascii_lowercase()); f == p || f.starts_with(&format!("{p}-")) }

/// Calls per server tool prefix in the transcripts of `project` and the folders inside it (those of a deeper project in `projects`
/// count only there); None = not counted yet (Auto then means on).
pub fn calls_for(used: Option<&HashMap<String, HashMap<String, u32>>>, project: &str, projects: &[&str]) -> Option<HashMap<String, u32>> {
    let used = used?;
    let pf = folder_of(project);
    let others: Vec<String> = projects.iter().map(|p| folder_of(p)).filter(|o| o.len() > pf.len() && folder_in(o, &pf)).collect();
    let mut out: HashMap<String, u32> = HashMap::new();
    for (folder, m) in used {
        if !folder_in(folder, &pf) || others.iter().any(|o| folder_in(folder, o)) { continue; }
        for (s, n) in m { *out.entry(s.clone()).or_default() += n; }
    }
    Some(out)
}

/// Does `server` start in chats of a project with overrides `set` and call counts `calls`?
pub fn starts(server: &str, set: &HashMap<String, bool>, calls: Option<&HashMap<String, u32>>) -> bool {
    set.get(server).copied().unwrap_or_else(|| auto_on(server, calls))
}
/// What Auto decides: on with enough recent calls, and while nothing is counted yet.
pub fn auto_on(server: &str, calls: Option<&HashMap<String, u32>>) -> bool { calls.is_none_or(|c| c.get(&tool_prefix(server)).copied().unwrap_or(0) >= AUTO_MIN_CALLS) }

/// The user servers a chat in `project` must not start. `project` None (a folder outside every project) = none.
pub fn denied(all: &[String], set: &HashMap<String, bool>, calls: Option<&HashMap<String, u32>>, project: Option<&str>) -> Vec<String> {
    if project.is_none() { return vec![]; }
    all.iter().filter(|s| !starts(s, set, calls)).cloned().collect()
}

/// The last `scan_usage` result (None until the first one finished).
static USED: Mutex<Option<HashMap<String, HashMap<String, u32>>>> = Mutex::new(None);
pub fn used() -> Option<HashMap<String, HashMap<String, u32>>> { USED.lock().unwrap().clone() }
/// Count (see `scan_usage`) and keep the result for `used`.
pub fn refresh_usage(save: bool) { let u = scan_usage(save); *USED.lock().unwrap() = Some(u); }

#[derive(Default, Serialize, Deserialize, Clone)]
struct FileUse { off: u64, mtime: f64, calls: HashMap<String, u32> }

/// Count the MCP tool calls of every transcript written in the last `AUTO_DAYS` days, reading only what was appended since the last
/// count (`mcp-usage.json` keeps each file's offset and counts). Returns transcript folder -> server tool prefix -> calls.
/// `save` false (a read-only copy): nothing is written.
pub fn scan_usage(save: bool) -> HashMap<String, HashMap<String, u32>> {
    static FILES: Mutex<Option<HashMap<String, FileUse>>> = Mutex::new(None);
    let mut g = FILES.lock().unwrap();
    let files = g.get_or_insert_with(|| read_json(&usage_file()).and_then(|v| serde_json::from_value(v["files"].clone()).ok()).unwrap_or_default());
    let root = projects_dir();
    let mut found = vec![];
    crate::usage::walk(&root, &mut found);
    let cut = now_ms() - AUTO_DAYS * 86_400_000.0;
    let mut changed = false;
    let mut keep: HashMap<String, FileUse> = HashMap::new();
    for (path, size, mtime) in found {
        if mtime < cut { continue; }
        let key = path.to_string_lossy().into_owned();
        let mut u = files.remove(&key).filter(|u| u.off <= size).unwrap_or_default(); // shorter than counted = rewritten: count again
        if size > u.off {
            let mut calls = std::mem::take(&mut u.calls);
            if let Some(off) = read_lines_from(&path, u.off, size, |text| { count_calls(text, &mut calls); true }) { u.off = off; }
            u.calls = calls;
            changed = true;
        }
        u.mtime = mtime;
        keep.insert(key, u);
    }
    if !files.is_empty() { changed = true; } // files gone or now too old
    *files = keep;
    if changed && save { let _ = write_atomic(&usage_file(), &serde_json::to_vec(&json!({ "files": &*files })).unwrap_or_default()); }
    let mut out: HashMap<String, HashMap<String, u32>> = HashMap::new();
    for (k, u) in files.iter() {
        if u.calls.is_empty() { continue; }
        let Some(folder) = std::path::Path::new(k).strip_prefix(&root).ok().and_then(|r| r.components().next()).map(|c| c.as_os_str().to_string_lossy().into_owned()) else { continue };
        let m = out.entry(folder).or_default();
        for (s, n) in &u.calls { *m.entry(s.clone()).or_default() += n; }
    }
    out
}

/// Add the MCP tool calls in some transcript text: `"type":"tool_use","id":"…","name":"mcp__<server>__…"` (a tool's definition in a
/// tool list has no `tool_use` type, so it doesn't count).
fn count_calls(text: &str, calls: &mut HashMap<String, u32>) {
    const USE: &str = "\"type\":\"tool_use\",\"id\":\"";
    const NAME: &str = "\",\"name\":\"mcp__";
    let mut rest = text;
    while let Some(i) = rest.find(USE) {
        rest = &rest[i + USE.len()..];
        let Some(q) = rest.find('"') else { break };
        if q > 200 { continue; }
        let Some(after) = rest[q..].strip_prefix(NAME) else { continue };
        let Some(e) = after.find("__") else { continue };
        let server = &after[..e];
        if !server.is_empty() && server.len() <= 80 && !server.contains('"') { *calls.entry(server.to_string()).or_default() += 1; }
    }
}

/// The `--settings` file content for a deny list.
pub fn settings_json(denied: &[String]) -> Value { json!({ "deniedMcpServers": denied.iter().map(|s| json!({ "serverName": s })).collect::<Vec<_>>() }) }

/// Write `<data>/mcp/<chat id>.settings.json` (a file: quotes in a command line get mangled). None when nothing is denied.
pub fn write_settings(chat_id: &str, denied: &[String]) -> std::io::Result<Option<PathBuf>> {
    if denied.is_empty() { return Ok(None); }
    let dir = data_dir().join("mcp");
    std::fs::create_dir_all(&dir)?;
    let p = dir.join(format!("{chat_id}.settings.json"));
    write_atomic(&p, &serde_json::to_vec_pretty(&settings_json(denied)).unwrap_or_default())?;
    Ok(Some(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sorted_without_case() {
        let j = json!({ "mcpServers": { "drawio": {}, "Roblox_Studio": {}, "browser": {} }, "projects": { "x": { "mcpServers": { "unreal": {} } } } });
        assert_eq!(names_of(&j), vec!["browser", "drawio", "Roblox_Studio"], "only top-level (user) servers");
        assert!(names_of(&json!({})).is_empty());
        assert_eq!(tool_prefix("claude.ai Gmail"), "claude_ai_Gmail");
    }

    #[test]
    fn locked_choices_are_not_written_over() {
        let d = std::env::temp_dir().join(format!("mcp-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("mcp-servers.json");
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&f).unwrap()).unwrap();
        let on = HashMap::from([("browser".to_string(), true)]);
        save_set_in(&f, "D:\\A", &on).unwrap();
        let held = crate::util::hold_locked(&f);
        assert!(save_set_in(&f, "D:\\B", &on).is_err());
        drop(held);
        assert_eq!(read(), json!({ "projects": { "D:\\A": { "browser": true } } }));
        save_set_in(&f, "D:\\B", &on).unwrap();
        assert_eq!(read(), json!({ "projects": { "D:\\A": { "browser": true }, "D:\\B": { "browser": true } } }));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn counts_only_real_tool_calls() {
        let mut c = HashMap::new();
        let text = concat!(
            r#"{"message":{"content":[{"type":"tool_use","id":"toolu_01","name":"mcp__Roblox_Studio__execute_luau","input":{}}]}}"#, "\n",
            r#"{"message":{"content":[{"type":"tool_use","id":"toolu_02","name":"mcp__browser__browser_click","input":{}},{"type":"tool_use","id":"toolu_03","name":"Bash","input":{}}]}}"#, "\n",
            r#"{"tools":[{"name":"mcp__drawio__start_session","input_schema":{}}]}"#, "\n",
            r#"{"type":"tool_use","id":"toolu_04","name":"mcp__Roblox_Studio__script_read"}"#);
        count_calls(text, &mut c);
        assert_eq!(c.get("Roblox_Studio"), Some(&2));
        assert_eq!(c.get("browser"), Some(&1));
        assert!(!c.contains_key("drawio"), "a tool list entry is not a call");
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn folders_and_worktrees_belong_to_their_project() {
        assert_eq!(folder_of(r"D:\Projects\Claude\dashboard-native\"), "D--Projects-Claude-dashboard-native");
        let pf = folder_of(r"D:\Projects\Claude");
        assert!(folder_in("D--Projects-Claude", &pf) && folder_in("d--projects-claude--worktrees-board-3", &pf) && folder_in("D--Projects-Claude-scripts", &pf));
        assert!(!folder_in("D--Projects-ClaudeX", &pf));
        let one = |n: u32| HashMap::from([("Roblox_Studio".to_string(), n)]);
        let used = HashMap::from([("D--Games-Obby".to_string(), one(8)), ("D--Games-Obby--worktrees-board-2".to_string(), one(4)), ("D--Games-Obby-scripts".to_string(), one(1)),
            ("D--Games-Obby-site".to_string(), one(100)), ("D--Games-Obby-site-api".to_string(), one(50))]);
        let projects = [r"D:\Games\Obby", r"D:\Games\Obby-site"];
        assert_eq!(calls_for(Some(&used), r"D:\Games\Obby", &projects).unwrap().get("Roblox_Studio"), Some(&13), "own + worktree + subfolder, not the deeper project");
        assert_eq!(calls_for(Some(&used), r"D:\Games\Obby-site", &projects).unwrap().get("Roblox_Studio"), Some(&150));
        assert!(calls_for(None, "x", &[]).is_none());
    }

    /// Read-only count over the real transcripts: `cargo test real_usage_scan -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_usage_scan() {
        let t = std::time::Instant::now();
        let u = scan_usage(false);
        let mut v: Vec<_> = u.iter().collect();
        v.sort_by_key(|x| x.0.clone());
        for (f, m) in v { println!("{f}: {m:?}"); }
        println!("{} folders in {:?}", u.len(), t.elapsed());
    }

    #[test]
    fn auto_on_set_and_deny() {
        let all: Vec<String> = ["browser", "drawio", "Roblox_Studio"].map(String::from).into();
        let calls = HashMap::from([("Roblox_Studio".to_string(), AUTO_MIN_CALLS), ("browser".to_string(), AUTO_MIN_CALLS - 1)]);
        let none = HashMap::new();
        assert_eq!(denied(&all, &none, Some(&calls), Some("p")), vec!["browser", "drawio"], "auto: used enough = on");
        assert!(denied(&all, &none, None, Some("p")).is_empty(), "not counted yet: everything starts");
        let set = HashMap::from([("drawio".to_string(), true), ("Roblox_Studio".to_string(), false)]);
        assert_eq!(denied(&all, &set, Some(&calls), Some("p")), vec!["browser", "Roblox_Studio"], "the user's On / Off win over Auto");
        assert!(denied(&all, &set, Some(&calls), None).is_empty(), "no project: nothing denied");
        assert_eq!(settings_json(&["drawio".into()]), json!({ "deniedMcpServers": [{ "serverName": "drawio" }] }));
    }
}
