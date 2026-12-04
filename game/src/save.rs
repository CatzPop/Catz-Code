// What the game keeps between runs: one small text file under `~/.claude/dashboard/native/game/` (nothing else there is ours).
// Plain `key value` lines, no extra crates. Writes go to a per-process tmp file then rename; a file we can't parse is moved
// aside (never overwritten), and nothing here panics.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Save {
    /// Matter you can spend.
    pub matter: u64,
    /// Matter earned over all runs (never goes down).
    pub lifetime: u64,
    /// Upgrade levels: project path -> upgrade key -> level.
    pub upgrades: BTreeMap<String, BTreeMap<String, u32>>,
    /// Project paths whose board was completed (Wonders).
    pub wonders: std::collections::BTreeSet<String>,
    /// UTC day (since 1970) each Wonder was lit; missing = unknown (older saves), hidden in the UI.
    pub wonder_days: BTreeMap<String, u64>,
    /// Matter earned per system path (approximate share of each gain); missing = nothing recorded yet (older saves).
    pub earned_by: BTreeMap<String, u64>,
    /// Stats shown in the stats panel.
    pub chats_done: u64,
    pub steps_done: u64,
    pub best_combo: u32,
    /// Daily streak: last UTC day (since 1970) with Matter earned, current and best run of days.
    pub last_day: u64,
    pub streak: u32,
    pub best_streak: u32,
    /// Distinct UTC days with Matter earned.
    pub days_played: u32,
    /// Steps finished on `steps_day` (UTC day) and the best single day.
    pub steps_day: u64,
    pub steps_day_n: u32,
    pub best_steps_day: u32,
    /// Matter earned on `matter_day` (UTC day) and the best single day.
    pub matter_day: u64,
    pub matter_day_n: u64,
    pub best_matter_day: u64,
    /// Chats finished on `chats_day` (UTC day).
    pub chats_day: u64,
    pub chats_day_n: u32,
    /// Steps finished in week `steps_week` (UTC day / 7) and the best single week.
    pub steps_week: u64,
    pub steps_week_n: u32,
    pub best_steps_week: u32,
    /// Raw tokens seen fed to the hole while the game was on screen.
    pub tokens_fed: u64,
    /// Best Matter per minute seen in the HUD rate.
    pub best_rate: u64,
    /// UTC day (since 1970) the best rate was set; 0 = unknown (older saves).
    pub best_rate_day: u64,
    /// Longest a needs-you chat waited before being answered, in whole seconds.
    pub longest_wait: u64,
    /// Matter spent on upgrades over all runs.
    pub spent: u64,
    /// A chat finished between 00:00 and 05:00 (UTC) at least once.
    pub night_owl: bool,
    /// A needs-you chat was answered within `achievements::QUICK_DRAW_SECS` at least once.
    pub quick_draw: bool,
    /// How many needs-you chats were answered that fast, over all runs.
    pub quick_draws: u64,
    /// How many stale (10m+) needs-you chats were finally answered, over all runs.
    pub stale_cleared: u64,
    /// Most needs-you chats answered in one run of the game.
    pub best_answered_run: u64,
    /// Five needs-you chats were answered in one run of the game at least once.
    pub patient: bool,
    /// The needs-you list emptied after 3 or more chats waited at once, at least once.
    pub clean_sweep: bool,
    /// Every system (2 or more) had a live chat at the same moment at least once.
    pub full_house: bool,
    /// Five or more projects were in the world at the same moment at least once.
    pub five_systems: bool,
    /// Held 10k Matter unspent at once at least once.
    pub rich: bool,
}

impl Save {
    pub fn level(&self, path: &str, key: &str) -> u32 { self.upgrades.get(path).and_then(|m| m.get(key)).copied().unwrap_or(0) }
    pub fn set_level(&mut self, path: &str, key: &str, lv: u32) { self.upgrades.entry(path.to_string()).or_default().insert(key.to_string(), lv); }

    pub fn to_text(&self) -> String {
        let mut s = format!("catz-game-save 1\nmatter {}\nlifetime {}\nchats_done {}\nsteps_done {}\nbest_combo {}\nlast_day {}\nstreak {}\nbest_streak {}\nsteps_day {}\nsteps_day_n {}\nbest_steps_day {}\nsteps_week {}\nsteps_week_n {}\nbest_steps_week {}\ndays_played {}\ntokens_fed {}\nbest_rate {}\nbest_rate_day {}\nspent {}\nnight_owl {}\nfull_house {}\nfive_systems {}\nrich {}\nchats_day {}\nchats_day_n {}\nmatter_day {}\nmatter_day_n {}\nbest_matter_day {}\n",self.matter, self.lifetime, self.chats_done, self.steps_done, self.best_combo, self.last_day, self.streak, self.best_streak, self.steps_day, self.steps_day_n, self.best_steps_day, self.steps_week, self.steps_week_n, self.best_steps_week, self.days_played, self.tokens_fed, self.best_rate, self.best_rate_day, self.spent, self.night_owl as u8, self.full_house as u8, self.five_systems as u8, self.rich as u8, self.chats_day, self.chats_day_n, self.matter_day, self.matter_day_n, self.best_matter_day);
        for (path, m) in &self.upgrades {
            for (key, lv) in m { s.push_str(&format!("up {lv} {key} {}\n", path.replace('\n', " "))); }
        }
        s.push_str(&format!("longest_wait {}\nquick_draw {}\nquick_draws {}\npatient {}\n", self.longest_wait, self.quick_draw as u8, self.quick_draws, self.patient as u8));
        s.push_str(&format!("best_answered_run {}\nclean_sweep {}\nstale_cleared {}\n", self.best_answered_run, self.clean_sweep as u8, self.stale_cleared));
        for path in &self.wonders { s.push_str(&format!("wonder {}\n", path.replace('\n', " "))); }
        for (path, day) in &self.wonder_days { s.push_str(&format!("wonder_day {day} {}\n", path.replace('\n', " "))); }
        for (path, n) in &self.earned_by { s.push_str(&format!("earned_by {n} {}\n", path.replace('\n', " "))); }
        s
    }

    /// None when the text isn't a save (wrong header or a broken line).
    pub fn from_text(text: &str) -> Option<Save> {
        let mut lines = text.lines();
        if lines.next()?.trim() != "catz-game-save 1" { return None; }
        let mut out = Save::default();
        for line in lines {
            if line.trim().is_empty() { continue; }
            let mut parts = line.splitn(2, ' ');
            let (k, rest) = (parts.next()?, parts.next()?);
            match k {
                "matter" => out.matter = rest.trim().parse().ok()?,
                "lifetime" => out.lifetime = rest.trim().parse().ok()?,
                "chats_done" => out.chats_done = rest.trim().parse().ok()?,
                "steps_done" => out.steps_done = rest.trim().parse().ok()?,
                "best_combo" => out.best_combo = rest.trim().parse().ok()?,
                "last_day" => out.last_day = rest.trim().parse().ok()?,
                "streak" => out.streak = rest.trim().parse().ok()?,
                "best_streak" => out.best_streak = rest.trim().parse().ok()?,
                "days_played" => out.days_played = rest.trim().parse().ok()?,
                "tokens_fed" => out.tokens_fed = rest.trim().parse().ok()?,
                "best_rate" => out.best_rate = rest.trim().parse().ok()?,
                "best_rate_day" => out.best_rate_day = rest.trim().parse().ok()?,
                "longest_wait" => out.longest_wait = rest.trim().parse().ok()?,
                "spent" => out.spent = rest.trim().parse().ok()?,
                "night_owl" => out.night_owl = rest.trim() == "1",
                "quick_draw" => out.quick_draw = rest.trim() == "1",
                "quick_draws" => out.quick_draws = rest.trim().parse().ok()?,
                "stale_cleared" => out.stale_cleared = rest.trim().parse().ok()?,
                "best_answered_run" => out.best_answered_run = rest.trim().parse().ok()?,
                "patient" => out.patient = rest.trim() == "1",
                "clean_sweep" => out.clean_sweep = rest.trim() == "1",
                "full_house" => out.full_house = rest.trim() == "1",
                "five_systems" => out.five_systems = rest.trim() == "1",
                "rich" => out.rich = rest.trim() == "1",
                "steps_day" => out.steps_day = rest.trim().parse().ok()?,
                "steps_day_n" => out.steps_day_n = rest.trim().parse().ok()?,
                "best_steps_day" => out.best_steps_day = rest.trim().parse().ok()?,
                "matter_day" => out.matter_day = rest.trim().parse().ok()?,
                "matter_day_n" => out.matter_day_n = rest.trim().parse().ok()?,
                "best_matter_day" => out.best_matter_day = rest.trim().parse().ok()?,
                "chats_day" => out.chats_day = rest.trim().parse().ok()?,
                "chats_day_n" => out.chats_day_n = rest.trim().parse().ok()?,
                "steps_week" => out.steps_week = rest.trim().parse().ok()?,
                "steps_week_n" => out.steps_week_n = rest.trim().parse().ok()?,
                "best_steps_week" => out.best_steps_week = rest.trim().parse().ok()?,
                "up" => {
                    let mut f = rest.splitn(3, ' ');
                    let lv: u32 = f.next()?.parse().ok()?;
                    let key = f.next()?;
                    let path = f.next()?;
                    out.set_level(path, key, lv);
                }
                "wonder" => { out.wonders.insert(rest.to_string()); }
                "wonder_day" => {
                    let mut f = rest.splitn(2, ' ');
                    let day: u64 = f.next()?.parse().ok()?;
                    out.wonder_days.insert(f.next()?.to_string(), day);
                }
                "earned_by" => {
                    let mut f = rest.splitn(2, ' ');
                    let n: u64 = f.next()?.parse().ok()?;
                    out.earned_by.insert(f.next()?.to_string(), n);
                }
                _ => {} // newer file with extra keys: keep what we understand
            }
        }
        Some(out)
    }
}

/// `~/.claude/dashboard/native/game/save.txt`, None when the home folder is unknown.
pub fn default_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".claude").join("dashboard").join("native").join("game").join("save.txt"))
}

/// Loads the save; a missing file gives the default, an unreadable one is moved aside to `save.txt.bad-<n>` and gives the default.
pub fn load(path: &Path) -> Save {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => None,
        Err(_) => return Save::default(),
    };
    match text.as_deref().and_then(Save::from_text) {
        Some(s) => s,
        None => {
            let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let mut bad = path.as_os_str().to_owned();
            bad.push(format!(".bad-{n}"));
            let _ = std::fs::rename(path, PathBuf::from(bad));
            Save::default()
        }
    }
}

/// Writes via tmp + rename. Errors are returned for the caller to ignore (a failed save must never stop the game).
pub fn store(path: &Path, save: &Save) -> std::io::Result<()> {
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, save.to_text())?;
    std::fs::rename(&tmp, path).inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("catz-game-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn round_trip() {
        let mut s = Save { matter: 42, lifetime: 1000, chats_done: 5, steps_done: 6, best_combo: 4, last_day: 20_000, streak: 3, best_streak: 5, steps_day: 20_000, steps_day_n: 2, best_steps_day: 9, steps_week: 2900, steps_week_n: 7, best_steps_week: 12, days_played: 4, tokens_fed: 777, best_rate: 55, best_rate_day: 19_990, spent: 31, night_owl: true, full_house: true, five_systems: true, rich: true, chats_day: 20_000, chats_day_n: 3, matter_day: 20_000, matter_day_n: 120, best_matter_day: 900, ..Default::default() };
        s.longest_wait = 95;
        s.quick_draw = true;
        s.patient = true;
        s.clean_sweep = true;
        s.quick_draws = 4;
        s.stale_cleared = 2;
        s.best_answered_run = 6;
        s.set_level("D:/Projects/My App", "beacon", 3);
        s.set_level("D:/Projects/My App", "shipyard", 1);
        s.wonders.insert("D:/Projects/My App".to_string());
        assert_eq!(Save::from_text(&s.to_text()), Some(s.clone()));
        assert_eq!(s.level("D:/Projects/My App", "beacon"), 3);
        assert_eq!(s.level("nope", "beacon"), 0);
    }

    #[test]
    fn store_and_load() {
        let d = dir("store");
        let p = d.join("game").join("save.txt");
        assert_eq!(load(&p), Save::default());
        let s = Save { matter: 7, lifetime: 9, ..Default::default() };
        store(&p, &s).expect("store");
        assert_eq!(load(&p), s);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let d = dir("bad");
        std::fs::create_dir_all(&d).expect("mkdir");
        let p = d.join("save.txt");
        std::fs::write(&p, "garbage\nmatter x").expect("write");
        assert_eq!(load(&p), Save::default());
        assert!(!p.exists());
        let moved = std::fs::read_dir(&d).map(|r| r.filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains(".bad-")).count()).unwrap_or(0);
        assert_eq!(moved, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn non_utf8_file_is_moved_aside() {
        let d = dir("bin");
        std::fs::create_dir_all(&d).expect("mkdir");
        let p = d.join("save.txt");
        std::fs::write(&p, [0xff, 0xfe, 0x00, 0x80]).expect("write");
        assert_eq!(load(&p), Save::default());
        assert!(!p.exists());
        let moved = std::fs::read_dir(&d).map(|r| r.filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains(".bad-")).count()).unwrap_or(0);
        assert_eq!(moved, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn file_with_extra_fields_loads_and_truncated_file_moves_aside() {
        let d = dir("extra");
        std::fs::create_dir_all(&d).expect("mkdir");
        let p = d.join("save.txt");
        std::fs::write(&p, "catz-game-save 1\nmatter 11\nfuture_field 99\nanother thing here\nlifetime 20\n").expect("write");
        let s = load(&p);
        assert_eq!((s.matter, s.lifetime), (11, 20));
        assert!(p.exists(), "a loadable file stays put");
        let full = Save { matter: 5, lifetime: 9, ..Default::default() }.to_text();
        let cut = &full[..full.len() - 4];
        std::fs::write(&p, &cut[..cut.rfind('\n').map(|i| i + 3).unwrap_or(cut.len())]).expect("write");
        assert_eq!(load(&p), Save::default());
        assert!(!p.exists(), "truncated file moved aside");
        let moved = std::fs::read_dir(&d).map(|r| r.filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains(".bad-")).count()).unwrap_or(0);
        assert_eq!(moved, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn minimal_old_save_loads_with_defaults() {
        let s = Save::from_text("catz-game-save 1\nmatter 5\nlifetime 9\n");
        assert_eq!(s, Some(Save { matter: 5, lifetime: 9, ..Default::default() }));
    }

    #[test]
    fn duplicated_key_keeps_last_value() {
        let s = Save::from_text("catz-game-save 1\nmatter 5\nmatter 8\nup 1 beacon p\nup 3 beacon p\nwonder w\nwonder w\n");
        let s = s.expect("parses");
        assert_eq!(s.matter, 8);
        assert_eq!(s.level("p", "beacon"), 3);
        assert_eq!(s.wonders.len(), 1);
    }

    #[test]
    fn unknown_keys_are_ignored_broken_values_reject() {
        assert!(Save::from_text("catz-game-save 1\nfuture 5\nmatter 3\n").is_some_and(|s| s.matter == 3));
        assert!(Save::from_text("catz-game-save 1\nmatter -3\n").is_none());
        assert!(Save::from_text("").is_none());
    }

    #[test]
    fn malformed_lines_reject_and_odd_paths_survive() {
        assert!(Save::from_text("catz-game-save 1\nmatter\n").is_none(), "key without a value");
        assert!(Save::from_text("catz-game-save 1\nup x beacon p\n").is_none(), "non-numeric level");
        assert!(Save::from_text("catz-game-save 1\nup 2 beacon\n").is_none(), "missing path");
        assert!(Save::from_text("catz-game-save 2\nmatter 3\n").is_none(), "unknown version");
        let mut s = Save::default();
        s.set_level("C:/a b/c  d", "beacon", 2);
        s.wonders.insert("C:/with space/x".to_string());
        s.wonder_days.insert("C:/with space/x".to_string(), 20_000);
        s.earned_by.insert("C:/with space/x".to_string(), 42);
        assert_eq!(Save::from_text(&s.to_text()), Some(s));
    }

    #[test]
    fn old_save_without_earned_by_loads() {
        let s = Save::from_text("catz-game-save 1\nmatter 5\n").expect("parses");
        assert!(s.earned_by.is_empty());
        assert!(Save::from_text("catz-game-save 1\nearned_by x D:/p\n").is_none());
    }

    #[test]
    fn old_save_without_wonder_days_loads() {
        let s = Save::from_text("catz-game-save 1\nwonder D:/p\n").expect("parses");
        assert!(s.wonders.contains("D:/p") && s.wonder_days.is_empty());
        assert!(Save::from_text("catz-game-save 1\nwonder_day x D:/p\n").is_none());
    }

    #[test]
    fn negative_nan_and_float_values_reject() {
        for bad in ["-1", "NaN", "nan", "inf", "-inf", "1.5", "1e3", ""] {
            for key in ["matter", "lifetime", "best_rate", "streak", "best_combo", "longest_wait"] {
                assert!(Save::from_text(&format!("catz-game-save 1\n{key} {bad}\n")).is_none(), "{key} {bad:?} must reject");
            }
        }
        assert!(Save::from_text("catz-game-save 1\nup -2 beacon p\n").is_none(), "negative level");
    }

    #[test]
    fn level_defaults_to_zero_and_set_level_overwrites() {
        let mut s = Save::default();
        assert_eq!(s.level("nope", "beacon"), 0);
        s.set_level("p", "beacon", 2);
        s.set_level("p", "beacon", 5);
        assert_eq!((s.level("p", "beacon"), s.level("p", "other"), s.level("q", "beacon")), (5, 0, 0));
    }
}
