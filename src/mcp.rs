//! Which of the user's own MCP servers (`mcpServers` at the top of `~/.claude.json`, "user" scope) a dashboard chat starts.
//! Every chat used to start all of them (each a node process of 50-125 MB, per chat); now a project ticks the ones its chats get
//! (`mcp-servers.json`: project path -> names), all off by default. The rest go to `claude` as `deniedMcpServers` in a `--settings`
//! file: unlike `--strict-mcp-config` that keeps the claude.ai connectors, project servers (`.mcp.json`, per-project `mcpServers`)
//! and the chat's own `terminal` server. Terminal sessions and the desktop app are untouched.
use crate::util::{data_dir, home, norm_path, read_json, write_atomic};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

fn claude_json() -> PathBuf { home().join(".claude.json") }
fn choice_file() -> PathBuf { data_dir().join("mcp-servers.json") }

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

/// Project path (as saved) -> the user servers its chats start.
pub fn load_choices() -> HashMap<String, Vec<String>> {
    let Some(v) = read_json(&choice_file()) else { return HashMap::new() };
    serde_json::from_value(v["projects"].clone()).unwrap_or_default()
}

/// The servers ticked for `project` (matched without case or trailing slash).
pub fn enabled_for(choices: &HashMap<String, Vec<String>>, project: &str) -> Vec<String> {
    let n = norm_path(project);
    choices.iter().find(|(k, _)| norm_path(k) == n).map(|(_, v)| v.clone()).unwrap_or_default()
}

/// Save the ticked servers of one project. Errors are returned as text for a toast; a file that can't be parsed is moved aside, never overwritten.
pub fn set_enabled(project: &str, on: &[String]) -> Result<(), String> {
    let f = choice_file();
    let mut all = match std::fs::read_to_string(&f) {
        Err(_) => json!({ "projects": {} }),
        Ok(s) => match serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')) {
            Ok(v) if v.is_object() => v,
            _ => { let _ = std::fs::rename(&f, f.with_extension(format!("bad-{}.json", crate::util::now_ms() as u64))); json!({ "projects": {} }) }
        },
    };
    if !all["projects"].is_object() { all["projects"] = json!({}); }
    let m = all["projects"].as_object_mut().unwrap();
    let n = norm_path(project);
    m.retain(|k, _| norm_path(k) != n);
    m.insert(project.to_string(), json!(on));
    write_atomic(&f, &serde_json::to_vec_pretty(&all).unwrap_or_default()).map_err(|e| format!("Couldn't save the MCP servers: {e}"))
}

/// The user servers a chat in `project` must not start: all of them minus the ticked ones. `project` None (a folder outside every
/// project) = none denied, there is nothing to pick from.
pub fn denied(all: &[String], enabled: &[String], project: Option<&str>) -> Vec<String> {
    if project.is_none() { return vec![]; }
    all.iter().filter(|s| !enabled.iter().any(|e| e == *s)).cloned().collect()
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
    }

    #[test]
    fn deny_everything_not_ticked() {
        let all: Vec<String> = ["browser", "drawio", "Roblox_Studio"].map(String::from).into();
        let mut ch = HashMap::new();
        ch.insert(r"D:\Games\Obby".to_string(), vec!["Roblox_Studio".to_string()]);
        let on = enabled_for(&ch, "d:/games/obby/");
        assert_eq!(on, vec!["Roblox_Studio"], "path matched without case or trailing slash");
        assert_eq!(denied(&all, &on, Some(r"D:\Games\Obby")), vec!["browser", "drawio"]);
        assert_eq!(denied(&all, &enabled_for(&ch, r"D:\Other"), Some(r"D:\Other")), all, "default: all off");
        assert!(denied(&all, &[], None).is_empty(), "no project: nothing denied");
        assert_eq!(settings_json(&["drawio".into()]), json!({ "deniedMcpServers": [{ "serverName": "drawio" }] }));
    }
}
