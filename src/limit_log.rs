//! Every plan-limit reading Claude gave us, over time (`limit-readings.log` in the data folder): how fast each bar moved and what a
//! prediction came to. The status folder keeps only the newest reading.
//! One text line per reading: `<read at, ms> <limit> <percent> <reset time, ms, or ->`. Lines are appended by the state pass; a line that
//! can't be read is skipped (and kept in the file).

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

/// How long the file keeps a reading.
const KEEP_MS: f64 = 90.0 * 86400e3;
/// How long memory keeps one: the longest window and a day.
const RECENT_MS: f64 = 8.0 * 86400e3;
/// A newer reading that says the same is kept at most this often.
const REPEAT_MS: f64 = 5.0 * 60e3;
/// Old lines are cut from the file this often (and at the first write after a start).
const TRIM_EVERY_MS: f64 = 86400e3;
/// Reset times closer than this are the same reset; a reading this far ahead of the clock was made while the clock was wrong.
const SLACK_MS: f64 = 60e3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which { FiveHour, Week, Fable }

impl Which {
    const ALL: [Which; 3] = [Which::FiveHour, Which::Week, Which::Fable];
    fn name(self) -> &'static str { match self { Which::FiveHour => "five_hour", Which::Week => "seven_day", Which::Fable => "fable" } }
}

/// `at` = when Claude said it (not when we looked), `pct` 0-100 as given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading { pub at: f64, pub which: Which, pub pct: f64, pub resets_at: Option<f64> }

impl Reading {
    /// Rounded to what the file holds (whole ms, tenths of a percent), so one read back equals the one written.
    /// None = it can't be a reading of the running window (its reset was already over when it was made).
    pub fn new(at: f64, which: Which, pct: f64, resets_at: Option<f64>) -> Option<Self> {
        let r = Reading { at: at.round(), which, pct: (pct * 10.0).round() / 10.0, resets_at: resets_at.map(f64::round) };
        (r.at.is_finite() && r.at > 0.0 && r.pct.is_finite() && r.resets_at.is_none_or(|x| x > r.at)).then_some(r)
    }
    fn line(&self) -> String {
        let reset = self.resets_at.map_or("-".into(), |r| format!("{r:.0}"));
        format!("{:.0} {} {} {reset}\n", self.at, self.which.name(), self.pct)
    }
    fn parse(line: &str) -> Option<Self> {
        let p: Vec<&str> = line.split_whitespace().collect();
        let [at, which, pct, reset] = p[..] else { return None };
        let which = Which::ALL.into_iter().find(|w| w.name() == which)?;
        Self::new(at.parse().ok()?, which, pct.parse().ok()?, if reset == "-" { None } else { Some(reset.parse().ok()?) })
    }
    fn same(&self, o: &Reading) -> bool {
        self.pct == o.pct && match (self.resets_at, o.resets_at) { (Some(a), Some(b)) => (a - b).abs() < SLACK_MS, (a, b) => a.is_none() && b.is_none() }
    }
}

/// Used by the state thread only: `record` reads and writes the file.
pub struct LimitLog {
    path: PathBuf,
    /// The last `RECENT_MS` per limit (order of `Which::ALL`), oldest first.
    recent: [Vec<Reading>; 3],
    /// The file was read (or there is none). Until then nothing is written and `recent` holds only what came in since the start.
    loaded: bool,
    /// Taken into `recent`, not in the file yet (it can't be read or written now).
    unsaved: Vec<Reading>,
    trimmed_at: f64,
}

impl LimitLog {
    pub fn new(path: PathBuf) -> Self { LimitLog { path, recent: Default::default(), loaded: false, unsaved: vec![], trimmed_at: 0.0 } }

    /// The last 8 days of one limit, oldest first.
    #[allow(dead_code)] // for the predictions (board step 5.42)
    pub fn recent(&self, which: Which) -> &[Reading] { &self.recent[which as usize] }

    /// Take in what a pass read (from any source, also what was seen before) and write what is new. `passive`: memory only.
    pub fn record(&mut self, mut seen: Vec<Reading>, now: f64, passive: bool) {
        if !self.loaded { self.load(now); }
        seen.sort_by(|a, b| a.at.total_cmp(&b.at));
        for r in seen { if self.add(r, now) && !passive { self.unsaved.push(r); } }
        if passive || !self.loaded || self.unsaved.is_empty() { return; }
        if self.append().is_err() { return; } // tried again by the next pass
        self.unsaved.clear();
        if (now - self.trimmed_at).abs() >= TRIM_EVERY_MS { self.trimmed_at = now; self.trim(now); }
    }

    /// True when `r` says something new: a newer reading with another percent or reset, or the same `REPEAT_MS` later.
    fn add(&mut self, r: Reading, now: f64) -> bool {
        if r.at > now + SLACK_MS { return false; }
        let list = &mut self.recent[r.which as usize];
        list.retain(|x| x.at >= now - RECENT_MS && x.at <= now + SLACK_MS);
        if list.last().is_some_and(|l| r.at <= l.at || (r.same(l) && r.at - l.at < REPEAT_MS)) { return false; }
        list.push(r);
        true
    }

    /// The file's readings go under the ones that came in while it couldn't be read.
    fn load(&mut self, now: f64) {
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(_) => return, // locked: the next pass looks again
        };
        self.loaded = true;
        let early = std::mem::take(&mut self.recent);
        for r in String::from_utf8_lossy(&bytes).lines().filter_map(Reading::parse) {
            let list = &mut self.recent[r.which as usize];
            if r.at >= now - RECENT_MS && r.at <= now + SLACK_MS && list.last().is_none_or(|l| r.at > l.at) { list.push(r); }
        }
        let mut kept = vec![];
        for r in early.into_iter().flatten() { if self.add(r, now) { kept.push(r); } }
        self.unsaved.retain(|r| kept.contains(r));
    }

    fn append(&self) -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new().read(true).append(true).create(true).open(&self.path)?;
        let mut out = String::new();
        // A line cut short (power cut, full disk) must not swallow the next one.
        if f.metadata()?.len() > 0 {
            let mut last = [0u8];
            f.seek(SeekFrom::End(-1))?;
            f.read_exact(&mut last)?;
            if last != *b"\n" { out.push('\n'); }
        }
        for r in &self.unsaved { out += &r.line(); }
        f.write_all(out.as_bytes())
    }

    /// Cut the lines older than `KEEP_MS`. Lines that don't parse stay. A file that can't be read is left alone.
    fn trim(&self, now: f64) {
        let Ok(bytes) = fs::read(&self.path) else { return };
        let old = |l: &[u8]| std::str::from_utf8(l).ok().and_then(Reading::parse).is_some_and(|r| r.at < now - KEEP_MS);
        let kept: Vec<u8> = bytes.split_inclusive(|b| *b == b'\n').filter(|l| !old(l)).flatten().copied().collect();
        if kept.len() < bytes.len() { let _ = crate::util::write_atomic(&self.path, &kept); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW: f64 = 1_798_018_343_015.0;
    const MIN: f64 = 60e3;
    const DAY: f64 = 86400e3;

    struct Dir(PathBuf);
    impl Dir {
        fn new(tag: &str) -> Self { let d = std::env::temp_dir().join(format!("catz-limit-log-{tag}-{}", std::process::id())); let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap(); Dir(d) }
        fn file(&self) -> PathBuf { self.0.join("limit-readings.log") }
        fn text(&self) -> String { fs::read_to_string(self.file()).unwrap_or_default() }
        fn lines(&self) -> Vec<Reading> { self.text().lines().filter_map(Reading::parse).collect() }
    }
    impl Drop for Dir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    fn five(at: f64, pct: f64) -> Reading { Reading::new(at, Which::FiveHour, pct, Some(NOW + 60.0 * MIN)).unwrap() }

    #[test]
    fn new_and_repeated_readings() {
        let d = Dir::new("new");
        let mut l = LimitLog::new(d.file());
        l.record(vec![five(NOW, 4.0), Reading::new(NOW, Which::Fable, 26.04, None).unwrap()], NOW, false);
        assert_eq!(d.text(), format!("{NOW} five_hour 4 {}\n{NOW} fable 26 -\n", NOW + 60.0 * MIN));
        // The same reading looked at again by a later pass, however late: nothing.
        l.record(vec![five(NOW, 4.0)], NOW + 20.0 * MIN, false);
        // A newer one with the same percent: only 5 minutes after the last line. Another percent: at once.
        l.record(vec![five(NOW + 4.0 * MIN, 4.0)], NOW + 4.0 * MIN, false);
        assert_eq!(d.lines().len(), 2);
        l.record(vec![five(NOW + 5.0 * MIN, 4.0)], NOW + 5.0 * MIN, false);
        l.record(vec![five(NOW + 5.5 * MIN, 5.0)], NOW + 6.0 * MIN, false);
        // An older reading (the other source) after a newer one: nothing.
        l.record(vec![five(NOW + 5.2 * MIN, 4.0)], NOW + 6.0 * MIN, false);
        let want = [five(NOW, 4.0), five(NOW + 5.0 * MIN, 4.0), five(NOW + 5.5 * MIN, 5.0)];
        assert_eq!(l.recent(Which::FiveHour), want);
        assert_eq!(d.lines().into_iter().filter(|r| r.which == Which::FiveHour).collect::<Vec<_>>(), want);
        // A restart knows them all and writes none twice.
        let mut l = LimitLog::new(d.file());
        l.record(vec![five(NOW + 5.5 * MIN, 5.0)], NOW + 7.0 * MIN, false);
        assert_eq!((l.recent(Which::FiveHour), d.lines().len()), (&want[..], 4));
    }

    #[test]
    fn a_reset_is_new() {
        let d = Dir::new("reset");
        let mut l = LimitLog::new(d.file());
        let r = |at: f64, reset: f64| Reading::new(at, Which::FiveHour, 4.0, Some(reset));
        l.record(vec![r(NOW, NOW + MIN).unwrap()], NOW, false);
        l.record(vec![r(NOW + 2.0 * MIN, NOW + 300.0 * MIN).unwrap()], NOW + 2.0 * MIN, false); // same percent, new window
        l.record(vec![r(NOW + 3.0 * MIN, NOW + 300.0 * MIN + 900.0).unwrap()], NOW + 3.0 * MIN, false); // the same reset, a hair off
        assert_eq!(d.lines().len(), 2);
        assert!(r(NOW + 2.0 * MIN, NOW + MIN).is_none(), "made after its window was over");
    }

    #[test]
    fn locked_file_is_kept_and_caught_up() {
        let d = Dir::new("locked");
        let old = five(NOW - 10.0 * MIN, 3.0);
        fs::write(d.file(), old.line()).unwrap();
        let held = crate::util::hold_locked(&d.file());
        let mut l = LimitLog::new(d.file());
        l.record(vec![five(NOW - 10.0 * MIN, 3.0)], NOW, false); // already in the file, which we can't know yet
        l.record(vec![five(NOW, 4.0)], NOW, false);
        assert_eq!(l.recent(Which::FiveHour).len(), 2);
        drop(held);
        assert_eq!(d.text(), old.line());
        l.record(vec![], NOW + MIN, false);
        assert_eq!(d.lines(), [old, five(NOW, 4.0)]);
        assert_eq!(l.recent(Which::FiveHour), [old, five(NOW, 4.0)]);
        // Locked again after the start: the line waits.
        let held = crate::util::hold_locked(&d.file());
        l.record(vec![five(NOW + MIN, 5.0)], NOW + MIN, false);
        drop(held);
        assert_eq!(d.lines().len(), 2);
        l.record(vec![], NOW + 2.0 * MIN, false);
        assert_eq!(d.lines().len(), 3);
    }

    #[test]
    fn damaged_lines_are_skipped_and_stay() {
        let d = Dir::new("damaged");
        let mut b = format!("{}garbage\n", five(NOW - 10.0 * MIN, 3.0).line()).into_bytes();
        b.extend(b"\0\0\xff\n1798018 five_ho"); // the last line is cut short
        fs::write(d.file(), &b).unwrap();
        let mut l = LimitLog::new(d.file());
        l.record(vec![five(NOW, 4.0)], NOW, false);
        b.extend(format!("\n{}", five(NOW, 4.0).line()).bytes());
        assert_eq!(fs::read(d.file()).unwrap(), b);
        assert_eq!(l.recent(Which::FiveHour).len(), 2);
    }

    #[test]
    fn old_lines_go_after_90_days() {
        let d = Dir::new("trim");
        let at = |days: f64| Reading::new(NOW - days * DAY, Which::Week, 50.0, None).unwrap();
        fs::write(d.file(), format!("{}{}garbage\n{}", at(91.0).line(), at(89.0).line(), at(2.0).line())).unwrap();
        let mut l = LimitLog::new(d.file());
        l.record(vec![five(NOW, 4.0)], NOW, false);
        assert_eq!(d.text(), format!("{}garbage\n{}{}", at(89.0).line(), at(2.0).line(), five(NOW, 4.0).line()));
        assert_eq!(l.recent(Which::Week), [at(2.0)]); // memory: 8 days
    }

    #[test]
    fn passive_writes_nothing_and_a_wrong_clock_blocks_nothing() {
        let d = Dir::new("passive");
        let mut l = LimitLog::new(d.file());
        l.record(vec![five(NOW, 4.0)], NOW, true);
        assert!(!d.file().exists() && l.recent(Which::FiveHour).len() == 1);
        // Lines from a day when the clock ran ahead don't stand in the way of today's.
        fs::write(d.file(), Reading::new(NOW + 9.0 * DAY, Which::FiveHour, 4.0, None).unwrap().line()).unwrap();
        let mut l = LimitLog::new(d.file());
        l.record(vec![five(NOW, 4.0)], NOW, false);
        assert_eq!((l.recent(Which::FiveHour).len(), d.lines().len()), (1, 2));
    }
}
