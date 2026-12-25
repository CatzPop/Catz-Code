// Demo data for the home view (`--shot --view home --demo home`): a Snapshot at the user's real scale
// (14 projects, 21 chats, one project with 11) built from invented names, so a screenshot shows no real project.
// Never touches real files; nothing here is acted on.
#![allow(dead_code)]
use crate::backend::{Level, LinkView, Project, SessionView, Snapshot, Wait};
use crate::console::{Entry, Shell, State};
use crate::home_layout::{Ask, AskKind};
use crate::plan::{PartState, PartUpdate, Plans};
use crate::topics::Topics;
use std::collections::HashMap;
use std::sync::Arc;

/// "Now" for the demo (ms), so ages are the same every run.
pub const NOW: f64 = 1_800_000_000_000.0;

/// The demo project the first chats belong to (`--demo term` opens its terminals).
pub const DEMO_PROJECT: &str = r"C:\demo\beyond";
const ACTIVE: [(&str, &str); 4] = [("Beyond", r"C:\demo\beyond"), ("Clipper", r"C:\demo\clipper"), ("Homelab", r"C:\demo\homelab"), ("Control Panel", r"C:\demo\control-panel")];
const QUIET: [(&str, &str); 10] = [
    ("Chat Bot", r"C:\demo\chat-bot"), ("Recorder", r"C:\demo\recorder"), ("Town", r"C:\demo\town"), ("Hole", r"C:\demo\hole"), ("Social", r"C:\demo\social"),
    ("Lights", r"C:\demo\lights"), ("Manager", r"C:\demo\manager"), ("Racer", r"C:\demo\racer"), ("TV Box", r"C:\demo\tv-box"), ("Notes", r"C:\demo\notes"),
];

/// (project index, title, level, live, activity line, age in seconds, topic path)
type Row = (usize, &'static str, Level, bool, &'static str, f64, &'static str);
const CHATS: [Row; 21] = [
    // Beyond: 11 chats, 8 running or waiting, 3 finished
    (0, "Cave noise", Level::You, true, "Asked you a question: cellular automata or 3D noise for the caves?", 180.0, "World gen/Caves"),
    (0, "Erosion pass", Level::Busy, true, "Running cargo run --example erosion", 4.0, "World gen/Terrain"),
    (0, "Biome map", Level::Ready, true, "Done: 6 biomes blend at the borders", 86_400.0, "World gen/Biomes"),
    (0, "Wall jump", Level::Busy, true, "Running cargo test movement", 6.0, "Player/Movement"),
    (0, "Inventory UI", Level::Busy, true, "Editing ui/inventory.rs", 9.0, "Player/Inventory"),
    (0, "Recipe format", Level::Busy, true, "Writing data/recipes.ron", 12.0, "Player/Crafting"),
    (0, "Patrol + chase", Level::Busy, true, "Running cargo test ai::", 5.0, "Enemies/AI"),
    (0, "Spawn tables", Level::Done, false, "Finished 1d ago", 90_000.0, "Enemies/Spawning"),
    (0, "HUD bars", Level::Busy, true, "Editing ui/hud.rs", 8.0, "UI/HUD"),
    (0, "Pause menu", Level::Done, false, "Finished 1d ago", 95_000.0, "UI/Menus"),
    (0, "Adaptive music", Level::Busy, true, "Reading audio/mixer.rs", 14.0, "Audio/Music"),
    // Clipper
    (1, "Resume downloads", Level::Busy, true, "Running npm test", 7.0, "Downloader"),
    (1, "ffmpeg queue", Level::You, true, "Needs permission: ffmpeg -hwaccel cuda -i in.mkv -c:v hevc_nvenc out.mkv", 300.0, "Transcode"),
    (1, "Library grid", Level::Busy, true, "Editing src/Library.tsx", 10.0, "Web UI"),
    // Homelab
    (2, "Jellyfin compose", Level::Busy, true, "Running docker compose up -d", 11.0, "Docker"),
    (2, "Restic nightly", Level::Done, false, "Finished 3h ago", 10_800.0, "Backups"),
    (2, "Alert rules", Level::Failed, true, "You've hit your session limit · resets 6:50am", 1_200.0, "Monitoring"),
    // Control Panel
    (3, "Redesign mockups", Level::Busy, true, "Writing mockups/redesign.html", 3.0, "Redesign"),
    (3, "Capture output", Level::Busy, true, "Reading src/transcript.rs", 16.0, "Console"),
    // Finished chats in otherwise quiet projects
    (4, "Slash commands", Level::Done, false, "Finished 2d ago", 172_800.0, ""),
    (13, "Import script", Level::Done, false, "Finished 5h ago", 18_000.0, ""),
];

fn projects() -> Vec<Project> { ACTIVE.iter().chain(QUIET.iter()).map(|(n, p)| Project { name: (*n).into(), path: (*p).into() }).collect() }

fn id_of(i: usize) -> String { format!("home-{i}") }

/// The waits the demo shows: a decision, a permission prompt, a wait on your reply and waits on something else.
fn demo_wait(name: &str, level: Level) -> Wait {
    match (name, level) {
        ("Cave noise", _) => Wait::Decision("cellular automata or 3D noise".into()),
        ("ffmpeg queue", _) => Wait::Ok,
        ("Biome map", _) => Wait::On("PR #12 to merge".into()),
        ("Jellyfin compose", _) => Wait::On("1 background task".into()),
        (_, Level::You) => Wait::Reply(String::new()),
        _ => Wait::None,
    }
}

fn session(i: usize, r: &Row, paths: &[Project]) -> SessionView {
    let (pi, name, level, live, act, ago, _) = *r;
    SessionView {
        session_id: id_of(i), bg_id: None, remote_url: None, kind: "dashboard".into(), name: name.into(), cwd: paths[pi].path.clone(), live, level,
        label: match level { Level::You => "Needs you", Level::Busy => "Working", Level::Ready => "Done", Level::Done => "Closed", Level::Failed => "Limit hit" }.into(),
        wait: demo_wait(name, level),
        last_activity: Some(act.into()), last_ts: NOW - ago * 1000.0, started_at: NOW - (ago + 900.0) * 1000.0,
        tokens_today: Some(((i as u64 * 7919) % 190 * 1000 + 12_000, 20_000)), cost_usd: Some(((i as u64 * 7919) % 190) as f64 * 0.21 + 0.65), tokens_total: Some((i as u64 * 7919) % 190 * 110_000 + 400_000), model: Some(if matches!(name, "Recipe format" | "Restic nightly") { "claude-sonnet-5-6" } else { "claude-opus-5-6" }.into()),
        agents_running: if name == "Inventory UI" { 8 } else { 0 }, context_pct: Some(((i * 13) % 80 + 5) as f64), is_our_chat: true, saved_model: None, saved_effort: None, credit: i % 4 == 1 && live, saved_billing: if i % 4 == 1 { Some("credit".into()) } else { None }, add_dirs: vec![], branch: Some("main".into()), board_step: None, board_gone: false, recap: (i == 0).then(|| "Reworked the hull damage model so shields absorb hits before armour.\ncargo test passes; looked at a screenshot of the damage overlay.\nNot tried by hand: damage while docked.".into()),
    }
}

fn entry(i: usize, cmd: &str, state: State, tail: &str) -> Entry {
    Entry { tool_id: format!("t{i}"), shell: Shell::Bash, command: cmd.into(), description: String::new(), background: false, task_id: None, output_file: None, state, output_tail: tail.into(), live: false, ts_start: None, ts_end: None }
}

/// The full demo: 14 projects (4 with chats running or waiting, 10 quiet), 21 chats, links, topics, plans, console lines.
pub fn demo_snapshot() -> Snapshot {
    let projects = projects();
    let mut sessions: Vec<SessionView> = CHATS.iter().enumerate().map(|(i, r)| session(i, r, &projects)).collect();
    // `CATZ_DEMO_ASK="restart it from the tray"`: "Biome map" (home-2) ended its turn on that ask, with no request pending (the amber box on its Chat tab).
    if let Ok(what) = std::env::var("CATZ_DEMO_ASK") { let s = &mut sessions[2]; s.level = Level::You; s.wait = Wait::Reply(what); s.label = s.wait.label().unwrap_or_default(); }
    let mut topics = Topics::default();
    let mut chat_topics = HashMap::new();
    for (i, r) in CHATS.iter().enumerate() {
        if r.6.is_empty() { continue; }
        let canon = topics.add(&projects[r.0].path, r.6).expect("demo topic");
        chat_topics.insert(id_of(i), canon);
    }
    let by_title = |t: &str| id_of(CHATS.iter().position(|r| r.1 == t).expect("demo chat"));
    let mut plans = Plans::default();
    let beyond = projects[0].path.clone();
    let terrain = plans.add_part(&beyond, "World gen", "Terrain and erosion").unwrap();
    let caves = plans.add_part(&beyond, "World gen", "Caves").unwrap();
    plans.add_part(&beyond, "World gen", "Rivers and lakes").unwrap();
    plans.add_part(&beyond, "World gen", "Ore veins").unwrap();
    plans.add_part(&beyond, "Enemies", "Boss arena").unwrap();
    plans.update_part(&beyond, "World gen", terrain, PartUpdate { state: Some(PartState::Done), chat: Some(Some(by_title("Erosion pass"))), ..Default::default() }).unwrap();
    plans.update_part(&beyond, "World gen", caves, PartUpdate { state: Some(PartState::Doing), chat: Some(Some(by_title("Cave noise"))), ..Default::default() }).unwrap();
    plans.add_part(&projects[1].path, "Transcode", "Hardware presets").unwrap();

    let mut console = HashMap::new();
    console.insert(by_title("Erosion pass"), vec![entry(5, "cargo build --release --example erosion", State::Exited(0), "Finished `release` profile [optimized] target(s) in 41.2s"), entry(1, "cargo run --example erosion", State::Running, "generating 2048² heightmap…\nerosion step 340/1000")]);
    console.insert(by_title("Wall jump"), vec![entry(2, "cargo test movement", State::Running, "test wall_jump ... ok\ntest coyote_time ... running")]);
    console.insert(by_title("Patrol + chase"), vec![entry(3, "cargo test ai::", State::Failed(Some(101)), "test patrol ... ok\ntest chase_lost ... FAILED")]);
    console.insert(by_title("Jellyfin compose"), vec![entry(4, "docker compose up -d", State::Exited(0), "✔ jellyfin  Started")]);
    let last_action: HashMap<String, String> = [("Erosion pass", "Running cargo run --example erosion"), ("Wall jump", "Running cargo test movement"), ("Patrol + chase", "Running cargo test ai::"), ("Jellyfin compose", "Running docker compose up -d")]
        .iter().map(|(t, a)| (by_title(t), (*a).to_string())).collect();

    let mut changes = HashMap::new();
    changes.insert(by_title("Erosion pass"), crate::backend::ChatChanges { touched: vec!["src/world/erosion.rs".into(), "src/world/mod.rs".into(), "assets/noise.png".into()], out_of_scope: vec!["assets/noise.png".into()] });
    // git lines: behind, to push, diverged, changed + to push, in sync, changed only, no remote; "Lights" is not a repo
    let gs = |branch: &str, files: usize, ahead: u32, behind: u32, upstream: bool| crate::git::Status { branch: branch.into(), upstream, gone: false, ask: false, far: None, ahead, behind, files: (0..files).map(|i| format!("src/{}.rs", ["world/erosion", "world/mod", "ui/hud", "ui/inventory", "player/jump", "audio/mixer", "data/recipes", "main", "lib", "util"][i % 10])).collect(), conflicts: 0, untracked: 0, added: 0, squash: 0, fetched: (crate::util::now_ms() - 240_000.0) as u64, prefix: String::new(), closed: vec![], strangers: vec![] };
    let mut git = HashMap::new();
    for (i, s) in [gs("main", 6, 0, 3, true), gs("feat/clips", 0, 4, 0, true), gs("main", 2, 1, 2, true), gs("master", 17, 2, 0, true), gs("main", 0, 0, 0, true), gs("main", 1, 0, 0, true), gs("main", 0, 0, 0, true), gs("main", 9, 0, 0, false), gs("main", 0, 0, 0, true)].into_iter().enumerate() { git.insert(projects[i].path.clone(), s); }
    for i in [10, 11, 12, 13] { git.insert(projects[i].path.clone(), gs("main", 0, 0, if i == 12 { 1 } else { 0 }, true)); }
    let uncommitted: HashMap<String, usize> = [("Erosion pass", 3), ("Inventory UI", 2), ("Spawn tables", 1), ("Library grid", 4), ("Redesign mockups", 6), ("Capture output", 5)].iter().map(|(t, n)| (by_title(t), *n)).collect();
    let mut tokens = crate::backend::TokenTotals::default();
    let w = |n: u64| crate::history::Tokens { input: n / 10, output: n - n / 10, cache_read: 0, cache_write: 0, requests: 3 };
    for (i, r) in CHATS.iter().enumerate() { if let Some(path) = chat_topics.get(&id_of(i)) { let m = tokens.by_area.entry(projects[r.0].path.clone()).or_default(); let t = m.entry(path.clone()).or_default(); t.input += 1_200 * (i as u64 + 1); t.output += 9_000 * (i as u64 + 1); } }
    tokens.by_step.entry(projects[0].path.clone()).or_default().insert(1, w(184_000));
    let link = |a: &str, b: &str, budget: u32| LinkView { a: by_title(a), b: by_title(b), budget, max_budget: 8, queued: 0 };
    Snapshot {
        ready: true, sessions, projects,
        links: vec![link("Inventory UI", "Recipe format", 8), link("Cave noise", "Erosion pass", 5), link("Library grid", "Jellyfin compose", 8)],
        console: Arc::new(console.into_iter().map(|(k, v)| (k, Arc::new(v))).collect()), topics: Arc::new(topics), chat_topics, plans: Arc::new(plans), last_action, changes: Arc::new(changes), git: Arc::new(git), uncommitted, tokens: Arc::new(tokens),
        ..Default::default()
    }
}

/// Real pending requests for the demo's needs-you chats (the limit-hit chat has none).
pub fn demo_asks() -> HashMap<String, Ask> {
    let id = |t: &str| id_of(CHATS.iter().position(|r| r.1 == t).expect("demo chat"));
    [
        (id("Cave noise"), Ask { kind: AskKind::Question, text: "Cellular automata or 3D noise for the caves?".into(), code: None, request_id: Some("req-cave".into()) }),
        (id("ffmpeg queue"), Ask { kind: AskKind::Permission, text: "Wants to run a command".into(), code: Some("ffmpeg -hwaccel cuda -i in.mkv -c:v hevc_nvenc out.mkv".into()), request_id: Some("req-ffmpeg".into()) }),
    ].into_iter().collect()
}

/// `--demo` names for the home view: "home" (full), "home-empty", "home-one" (just the big project), "home-long" (long chat and project names).
pub fn demo_by_name(name: &str) -> Option<(Snapshot, HashMap<String, Ask>)> {
    match name {
        "home" => Some((demo_snapshot(), demo_asks())),
        "home-closed" => {
            let mut s = demo_snapshot();
            for x in s.sessions.iter_mut().filter(|x| !x.live) { x.is_our_chat = false; }
            if let Some(x) = s.sessions.iter_mut().find(|x| x.name == "Spawn tables") { (x.live, x.is_our_chat) = (false, false); x.level = crate::backend::Level::Done; }
            Some((s, demo_asks()))
        }
        "home-empty" => Some((Snapshot { ready: true, ..Default::default() }, HashMap::new())),
        "home-long" => {
            let mut s = demo_snapshot();
            for (from, to) in [("Erosion pass", "Takeover of the erosion working session"), ("Spawn tables", "Spawn tables for every biome and depth"), ("Cave noise", "Cave noise, tunnels and hidden rooms"), ("Library grid", "Library grid with covers and filters")] {
                if let Some(x) = s.sessions.iter_mut().find(|x| x.name == from) { x.name = to.into(); }
            }
            s.projects[2].name = "Homelab and media server".into();
            Some((s, demo_asks()))
        }
        "home-one" => {
            let mut s = demo_snapshot();
            let keep = s.projects[0].clone();
            s.projects = vec![keep];
            s.sessions.retain(|x| crate::backend::project_key(&s.projects, &x.cwd).is_some());
            s.links.retain(|l| s.sessions.iter().any(|x| x.session_id == l.a) && s.sessions.iter().any(|x| x.session_id == l.b));
            Some((s, demo_asks()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_names() {
        assert_eq!(demo_by_name("home").unwrap().0.projects.len(), 14);
        assert!(demo_by_name("home-empty").unwrap().0.sessions.is_empty());
        let one = demo_by_name("home-one").unwrap().0;
        assert_eq!((one.projects.len(), one.sessions.len(), one.links.len()), (1, 11, 2));
        assert!(demo_by_name("nope").is_none());
    }

    #[test]
    fn demo_data_is_consistent() {
        let s = demo_snapshot();
        let ids: std::collections::HashSet<&str> = s.sessions.iter().map(|x| x.session_id.as_str()).collect();
        assert_eq!(ids.len(), s.sessions.len(), "unique ids");
        assert!(s.links.iter().all(|l| ids.contains(l.a.as_str()) && ids.contains(l.b.as_str())));
        assert!(s.chat_topics.keys().all(|k| ids.contains(k.as_str())));
        assert!(s.console.keys().all(|k| ids.contains(k.as_str())));
        assert!(demo_asks().keys().all(|k| ids.contains(k.as_str())));
        // every chat lands in a project
        assert!(s.sessions.iter().all(|x| crate::backend::project_key(&s.projects, &x.cwd).is_some()));
        // plans: 4 planned (todo) parts in Beyond/Clipper
        assert_eq!(s.plans.parts(&s.projects[0].path, "World gen").len(), 4);
    }
}
