// The only place the app talks to the game crate (game/): copies the Snapshot into the game's own `World` types.
// The game lives in its own crate so work on it can't break the app; keep this file the whole boundary.
use crate::backend::{Level, Snapshot};
use crate::board::Status;
use crate::ui::{project_index, PROJECT_COLORS};
use catz_game as g;

pub fn world(snap: &Snapshot) -> g::World {
    let projects = snap.projects.iter().enumerate().map(|(k, p)| g::Project {
        name: p.name.clone(), path: p.path.clone(), color: PROJECT_COLORS[k % PROJECT_COLORS.len()],
        board: snap.boards.get(&p.path).map(|b| g::Board {
            steps: b.steps.iter().map(|s| g::Step { id: s.id, title: s.title.clone(), status: match s.status { Status::Todo => g::StepStatus::Todo, Status::Working => g::StepStatus::Working, Status::Done => g::StepStatus::Done }, ..Default::default() }).collect(),
            stage: b.current_stage().filter(|_| b.staged), ..Default::default()
        }),
        ..Default::default()
    }).collect();
    let chats = snap.sessions.iter().map(|s| g::world::Chat {
        id: s.session_id.clone(), name: s.name.clone(), project: project_index(&snap.projects, &s.cwd), live: s.live,
        level: match s.level { Level::You => g::Level::You, Level::Ready => g::Level::Ready, Level::Busy => g::Level::Busy, Level::Done => g::Level::Done, Level::Failed => g::Level::Failed },
        label: s.label.clone(), last_activity: s.last_activity.clone(), last_ts: s.last_ts, started_at: s.started_at, context_pct: s.context_pct,
        tokens_today: snap.usage.per_session_today.get(&s.session_id).map(|(o, i)| o + i), ..Default::default()
    }).collect();
    let today = &snap.usage.today;
    g::World { ready: snap.ready, projects, chats, five_hour_pct: snap.limits.five_hour.as_ref().map(|l| l.pct), week_pct: snap.limits.seven_day.as_ref().map(|l| l.pct), tokens_today: today.input + today.output + today.cache_write, ..Default::default() }
}
