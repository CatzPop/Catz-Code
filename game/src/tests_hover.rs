use super::*;

/// Hovering a grid of points over the whole scene (last planet, last star, roster, comms, empty comms) shows tooltips without panic.
#[test]
fn hover_sweep_over_scene_never_panics() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 700.0));
    let mut t = 0.0;
    for (p, c) in [(5, 14), (1, 1), (3, 0), (0, 0), (2, 40)] {
        let mut gv = GameView::new().without_save();
        let mut snap = demo::world(p, c);
        snap.ready = true;
        for gx in 0..24 {
            for gy in 0..14 {
                let pos = Pos2::new(8.0 + gx as f32 * 50.0, 8.0 + gy as f32 * 50.0);
                for _ in 0..2 {
                    t += 0.016;
                    let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(t), ..Default::default() };
                    raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
                    raw.events = vec![egui::Event::PointerMoved(pos)];
                    let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, rect, None); });
                    out.textures_delta.clear();
                }
            }
        }
    }
}
