//! Matter income rate: lifetime Matter sampled over a sliding window, shown as "+N/min" in the HUD.

/// Window length in scene seconds.
pub const WINDOW: f32 = 300.0;

#[derive(Clone, Debug, Default)]
pub struct Rate {
    samples: Vec<(f32, u64)>,
    gain_t: Option<f32>,
    peak: (u64, u64),
    /// Scene second the "new best rate" toast appeared; `toasted` keeps it to once per session.
    pub toast: Option<f32>,
    pub toasted: bool,
}

/// True when rate `r` beats a real earlier record `prev` (0 = no record yet, so no toast) and nothing was announced yet this session.
pub fn beaten(prev: u64, r: u64, toasted: bool) -> bool { !toasted && prev > 0 && r > prev }

/// Draws the "new best rate" toast pill at `at` (top-left) with fade `a` (0..1).
pub fn draw_toast(p: &egui::Painter, at: egui::Pos2, a: f32, r: u64) {
    use crate::look::{alpha, semibold};
    use crate::paint::text;
    use egui::{Align2, Color32, Rect, Stroke, Vec2};
    let b = Rect::from_min_size(at, Vec2::new(250.0, 24.0));
    p.rect_filled(b, 12.0, alpha(Color32::from_rgb(12, 36, 22), 0.85 * a));
    p.rect_stroke(b, 12.0, Stroke::new(1.0, alpha(Color32::from_rgb(110, 230, 150), 0.8 * a)), egui::StrokeKind::Inside);
    text(p, b.center(), Align2::CENTER_CENTER, &format!("New best rate: +{r}/min"), semibold(11.5), alpha(Color32::from_rgb(150, 245, 180), a));
}

impl Rate {
    /// Record lifetime Matter `life` at scene time `t` (call every frame; stores about one sample a second).
    pub fn sample(&mut self, t: f32, life: u64) {
        if let Some(&(lt, _)) = self.samples.last() {
            if t < lt { self.samples.clear(); self.gain_t = None; } else if t - lt < 1.0 { return; }
            if let Some(&(_, lm)) = self.samples.last() { if life > lm { self.gain_t = Some(t); } }
        }
        self.samples.push((t, life));
        let cut = t - WINDOW;
        let keep = self.samples.iter().position(|s| s.0 >= cut).unwrap_or(0);
        if keep > 1 { self.samples.drain(..keep - 1); }
    }

    /// Scene seconds since Matter last grew (None if no gain seen this run).
    pub fn idle(&self, t: f32) -> Option<f32> { self.gain_t.map(|g| (t - g).max(0.0)) }

    /// Highest per-minute rate seen on `day` while the game was on screen (resets on a new day); 0 if none.
    pub fn peak_today(&mut self, day: u64) -> u64 {
        if self.peak.0 != day { self.peak = (day, 0); }
        if let Some(r) = self.per_min() { if r > self.peak.1 { self.peak.1 = r; } }
        self.peak.1
    }

    /// Matter per minute over the window, None until 20 s of data exist.
    pub fn per_min(&self) -> Option<u64> {
        let (t0, m0) = *self.samples.first()?;
        let (t1, m1) = *self.samples.last()?;
        if t1 - t0 < 20.0 { return None; }
        Some((m1.saturating_sub(m0) as f32 * 60.0 / (t1 - t0)).round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beaten_needs_a_record_and_fires_once() {
        assert!(!beaten(0, 50, false));
        assert!(!beaten(50, 50, false));
        assert!(beaten(50, 51, false));
        assert!(!beaten(50, 99, true));
    }

    #[test]
    fn empty_or_single_sample_earns_nothing() {
        let mut r = Rate::default();
        assert_eq!(r.per_min(), None);
        assert_eq!(r.peak_today(5), 0);
        r.sample(0.0, 500);
        assert_eq!(r.per_min(), None);
        assert_eq!(r.peak_today(5), 0);
        assert_eq!(r.per_min().unwrap_or(0), 0);
    }

    #[test]
    fn needs_data_then_averages() {
        let mut r = Rate::default();
        assert_eq!(r.per_min(), None);
        for i in 0..=60 { r.sample(i as f32, i as u64 * 2); }
        assert_eq!(r.per_min(), Some(120));
    }

    #[test]
    fn peak_today_keeps_max_and_resets_on_a_new_day() {
        let mut r = Rate::default();
        assert_eq!(r.peak_today(5), 0);
        for i in 0..=60 { r.sample(i as f32, i as u64 * 2); }
        assert_eq!(r.peak_today(5), 120);
        for i in 61..=400 { r.sample(i as f32, 120); }
        assert!(r.per_min().unwrap_or(0) < 120);
        assert_eq!(r.peak_today(5), 120);
        assert!(r.peak_today(6) < 120);
    }

    #[test]
    fn window_slides_and_time_reset_clears() {
        let mut r = Rate::default();
        for i in 0..=1000 { r.sample(i as f32, if i < 500 { 0 } else { (i - 500) as u64 }); }
        assert!(r.samples.len() < 320);
        assert_eq!(r.per_min(), Some(60));
        r.sample(0.0, 5);
        assert_eq!(r.per_min(), None);
    }

    #[test]
    fn idle_counts_since_last_gain() {
        let mut r = Rate::default();
        assert_eq!(r.idle(10.0), None);
        for i in 0..=5 { r.sample(i as f32, i as u64); }
        for i in 6..=40 { r.sample(i as f32, 5); }
        assert_eq!(r.idle(45.0), Some(40.0));
    }
}
