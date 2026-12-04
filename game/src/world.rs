// What the game is given each frame: a plain copy of the dashboard's state (projects, chats, boards, usage).
// The app fills this in (src/game_bridge.rs at the repo root); the game never sees the app's own types.
// Every struct is Default and the bridge fills them with `..Default::default()`: adding a field is safe (the app leaves it
// at its default until the bridge sets it); renaming or removing one breaks the app's build.
use egui::Color32;

/// How a chat is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Level { You, Ready, Busy, #[default] Done, Failed }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StepStatus { #[default] Todo, Working, Done }

#[derive(Clone, Debug, Default)]
pub struct Step { pub id: u32, pub title: String, pub status: StepStatus }

/// A project's BOARD.md.
#[derive(Clone, Debug, Default)]
pub struct Board {
    pub steps: Vec<Step>,
    /// Index of the first unfinished stage, when the board has stage headings.
    pub stage: Option<usize>,
}

impl Board {
    pub fn done(&self) -> usize { self.steps.iter().filter(|s| s.status == StepStatus::Done).count() }
}

#[derive(Clone, Debug, Default)]
pub struct Project {
    pub name: String,
    /// Folder path (also what `GameAction::Board` hands back).
    pub path: String,
    /// The project's colour in the app.
    pub color: Color32,
    pub board: Option<Board>,
}

#[derive(Clone, Debug, Default)]
pub struct Chat {
    /// Session id (what `GameAction::Chat` hands back).
    pub id: String,
    pub name: String,
    /// Index into `World::projects`; None = in no known project.
    pub project: Option<usize>,
    /// The chat's process is running.
    pub live: bool,
    pub level: Level,
    /// Short status text ("working", "needs you", ...).
    pub label: String,
    /// What it did last ("Running Edit: a.rs", ...).
    pub last_activity: Option<String>,
    /// Unix ms of the last activity / of the start.
    pub last_ts: f64,
    pub started_at: f64,
    /// Context window used, 0..100.
    pub context_pct: Option<f64>,
    /// Tokens this chat used today (output + input).
    pub tokens_today: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct World {
    /// False until the app has loaded its first real state (don't score or fire effects before that).
    pub ready: bool,
    pub projects: Vec<Project>,
    pub chats: Vec<Chat>,
    /// Plan limits used, 0..100.
    pub five_hour_pct: Option<f64>,
    pub week_pct: Option<f64>,
    /// Tokens used today across all chats.
    pub tokens_today: u64,
}
