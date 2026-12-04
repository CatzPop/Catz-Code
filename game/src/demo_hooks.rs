//! Demo/test-only setters on `GameView` (the demo's flags, tests). Never used by the app.
use crate::{GameView, panel};

impl GameView {
    /// Demo only (`--burn`): burning bright from the start.
    pub fn demo_burn(&mut self) { self.burn.on = true; }
    /// Demo/test: mark a project as a Wonder.
    pub fn demo_wonder(&mut self, path: &str) { self.save.wonders.insert(path.to_string()); }

    /// Demo only (`--stats`): the stats panel open with made-up totals.
    pub fn demo_stats(&mut self) { self.stats_open = true; self.save.chats_done = 42; self.save.steps_done = 17; self.save.best_combo = 6; }
    pub fn demo_lifetime(&mut self, n: u64) { self.save.lifetime = n; }
    /// Demo only (`--combo`): a live streak of `n` fast answers.
    pub fn demo_combo(&mut self, n: u32, t: f32) { for _ in 0..n { self.combo.answered(1.0, t); } }

    /// Never reads or writes the save file (tests, the demo window).
    pub fn without_save(mut self) -> Self { self.save_path = None; self }

    /// Opens a star's upgrade panel with some Matter in hand (the demo's `--panel`).
    pub fn demo_panel(&mut self, path: &str, matter: u64) { self.panel = Some(path.to_string()); self.save.matter = matter; }

    /// Demo only (`--perks`): give a system upgrade levels so their look can be checked.
    pub fn demo_levels(&mut self, path: &str, beacon: u32, observatory: u32, shipyard: u32) {
        self.save.set_level(path, "beacon", beacon); self.save.set_level(path, "observatory", observatory); self.save.set_level(path, "shipyard", shipyard);
        self.save.set_level(path, "relay", beacon.min(10)); self.save.set_level(panel::GLOBAL_KEY, "telescope", beacon.min(10));
    }
}
