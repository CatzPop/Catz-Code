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
