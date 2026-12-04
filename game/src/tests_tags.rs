use super::*;

/// Next-step tags never sit under a HUD button, at small and normal sizes (a tag behind a button is unreadable).
#[test]
fn step_tags_clear_of_hud_buttons() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut seen = 0;
    for (w, h) in [(700.0, 500.0), (900.0, 560.0), (1600.0, 900.0)] {
        for projects in 1..=6 {
            let snap = demo::world(projects, 8);
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            let buttons = layout(0, 0, rect).buttons;
            let mut gv = GameView::new().without_save();
            for f in 0..3 {
                let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
                raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
                let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
                out.textures_delta.clear();
            }
            seen += gv.tags_shown.len();
            for t in &gv.tags_shown { for d in &gv.tag_dots { assert!(!t.contains(*d), "{w}x{h} projects={projects}: tag {t:?} covers star {d:?}"); } }
            for t in &gv.tags_shown { for b in &buttons { assert!(!t.intersects(*b), "{w}x{h} projects={projects}: tag {t:?} under button {b:?}"); } }
        }
    }
    assert!(seen > 0, "no tag was ever drawn, the test checks nothing");
}

/// Next-step ring markers (radius up to 7) keep 8px from every HUD button, also at the smallest sizes.
#[test]
fn step_rings_clear_of_hud_buttons() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    for (w, h) in [(900.0, 600.0), (700.0, 500.0)] {
        for projects in 1..=6 {
            let snap = demo::world(projects, 8);
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            let buttons = layout(0, 0, rect).buttons;
            let mut gv = GameView::new().without_save();
            for f in 0..3 {
                let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
                raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
                let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
                out.textures_delta.clear();
            }
            // A ring node pushes a 14x14 caption rect centred on the ring.
            for c in gv.captions.iter().filter(|r| (r.width() - 14.0).abs() < 0.01 && (r.height() - 14.0).abs() < 0.01) {
                for b in &buttons { assert!(!b.expand(15.0).contains(c.center()), "{w}x{h} projects={projects}: ring at {:?} within 15px of button {b:?}", c.center()); }
            }
        }
    }
}

/// A next-step tag never sits on the supply lane of its own system (the nearest star), at 1600x900.
#[test]
fn step_tags_clear_of_own_lane() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let (w, h) = (1600.0, 900.0);
    let mut seen = 0;
    for projects in 1..=6 {
        let snap = demo::world(projects, 8);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        let mut gv = GameView::new().without_save();
        for f in 0..3 {
            let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
            let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
            out.textures_delta.clear();
        }
        for (t, lane) in gv.tags_shown.iter().zip(&gv.tag_lanes) {
            seen += 1;
            for pt in lane { assert!(!t.contains(*pt), "projects={projects}: tag {t:?} sits on its lane at {pt:?}"); }
        }
    }
    assert!(seen > 0, "no tag was ever drawn, the test checks nothing");
}
