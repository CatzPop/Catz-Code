// Made-up worlds for the standalone runner (examples/demo.rs) and the tests: no app needed.
use crate::look::{BUSY, OK, YOU};
use crate::world::*;
use egui::Color32;

const COLORS: [Color32; 7] = [Color32::from_rgb(0xf5, 0x9e, 0x6c), BUSY, Color32::from_rgb(0x3d, 0xd6, 0xd0), Color32::from_rgb(0xc7, 0x8b, 0xff), YOU, OK, Color32::from_rgb(0xff, 0x7a, 0xb8)];
const NAMES: [&str; 10] = ["Catz Code", "Space shooter", "Website", "Blog", "Roblox obby", "Notes app", "Budget", "Recipes", "Synth", "Bot"];
const ACTS: [&str; 5] = ["Running Edit: a.rs", "Running Bash: ls", "Running Read: x", "Running WebFetch", "Last: done"];

/// A board of `n` steps with the first `done` finished and the next one working.
pub fn board(n: u32, done: u32) -> Board {
    Board { steps: (1..=n).map(|i| Step { id: i, title: format!("Step {i}"), status: if i <= done { StepStatus::Done } else if i == done + 1 { StepStatus::Working } else { StepStatus::Todo } }).collect(), stage: None }
}

/// `projects` projects (each with a 10-step board) and `chats` chats spread over them; every fifth chat needs you.
pub fn world(projects: usize, chats: usize) -> World {
    let now = crate::look::now_ms();
    World {
        ready: true,
        projects: (0..projects).map(|k| Project { name: NAMES[k % NAMES.len()].into(), path: format!("D:/p{k}"), color: COLORS[k % COLORS.len()], board: Some(board(10, 3)) }).collect(),
        chats: (0..chats).map(|i| Chat {
            id: format!("sid-{i}"), name: format!("Chat number {i}"), project: (projects > 0).then(|| i % projects), live: true,
            level: if i % 5 == 4 { Level::You } else { Level::Busy }, label: "working".into(), last_activity: Some(ACTS[i % 5].into()),
            last_ts: now - i as f64 * if i % 5 == 4 { 80_000.0 } else { 60_000.0 }, started_at: now - i as f64 * 60_000.0, context_pct: Some(if i % 3 == 2 { 82.0 + (i % 9) as f64 * 2.0 } else { 30.0 }), tokens_today: None,
        }).collect(),
        five_hour_pct: Some(42.0), week_pct: Some(18.0), tokens_today: 1_234_567,
    }
}
