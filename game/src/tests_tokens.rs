use super::*;

/// tokens_today jumping to u64::MAX and back to 0 must not overflow or panic.
#[test]
fn tokens_today_extremes_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut gv = GameView::new().without_save();
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
    let vals = [0u64, u64::MAX, 0, u64::MAX - 1, 1, u64::MAX, 0];
    for (n, v) in vals.iter().enumerate() {
        let mut snap = demo::world(5, 14);
        snap.ready = true;
        snap.tokens_today = *v;
        for c in snap.chats.iter_mut() { c.tokens_today = Some(*v); }
        for f in 0..3 {
            let raw = egui::RawInput { screen_rect: Some(screen), time: Some((n * 3 + f) as f64 * 0.05), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, screen, None); });
            out.textures_delta.clear();
        }
    }
}

/// Every chat at u64::MAX (sum would overflow) while the world total stays small, then mixed MAX/None/0.
#[test]
fn chat_tokens_max_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut gv = GameView::new().without_save();
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
    for n in 0..6 {
        let mut snap = demo::world(5, 14);
        snap.ready = true;
        snap.tokens_today = if n % 2 == 0 { 5 } else { 0 };
        for (i, c) in snap.chats.iter_mut().enumerate() {
            c.tokens_today = match (n, i % 3) { (0..=2, _) => Some(u64::MAX), (_, 0) => Some(u64::MAX), (_, 1) => None, _ => Some(0) };
        }
        for f in 0..3 {
            let raw = egui::RawInput { screen_rect: Some(screen), time: Some((n * 3 + f) as f64 * 0.05), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, screen, None); });
            out.textures_delta.clear();
        }
    }
}

/// Duplicate project paths and duplicate chat ids (and empty ones) must draw without panic.
#[test]
fn duplicate_paths_and_ids_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut gv = GameView::new().without_save();
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
    for n in 0..4 {
        let mut snap = demo::world(5, 14);
        snap.ready = true;
        let p0 = snap.projects.first().map(|p| p.path.clone()).unwrap_or_default();
        let c0 = snap.chats.first().map(|c| c.id.clone()).unwrap_or_default();
        for p in snap.projects.iter_mut() { p.path = if n == 3 { String::new() } else { p0.clone() }; }
        for c in snap.chats.iter_mut() { c.id = if n == 3 { String::new() } else { c0.clone() }; }
        for f in 0..3 {
            let raw = egui::RawInput { screen_rect: Some(screen), time: Some((n * 3 + f) as f64 * 0.05), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, screen, Some(&c0)); });
            out.textures_delta.clear();
        }
    }
}

/// Project colours that are black, white or fully transparent must draw without panic.
#[test]
fn extreme_project_colours_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut gv = GameView::new().without_save();
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
    let colours = [Color32::BLACK, Color32::WHITE, Color32::TRANSPARENT, Color32::from_rgba_premultiplied(255, 255, 255, 0)];
    for (n, col) in colours.iter().enumerate() {
        let mut snap = demo::world(5, 14);
        snap.ready = true;
        for p in snap.projects.iter_mut() { p.color = *col; }
        for f in 0..3 {
            let raw = egui::RawInput { screen_rect: Some(screen), time: Some((n * 3 + f) as f64 * 0.05), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, screen, None); });
            out.textures_delta.clear();
        }
    }
}
