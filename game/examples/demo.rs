// The game on its own, with a made-up world (no dashboard needed).
//   cargo run --example demo                                  -> a window with the scene (for a person to look at)
//   cargo run --example demo -- --shot out.png [--size WxH] [--projects N] [--chats N]
//                                                             -> off-screen window, PNG after ~3 s, exits (for checks)
//   --size is in logical points: the PNG is scaled by the display DPI (1600x900 at 1.2 gives 1920x1080).
use eframe::egui;

struct Demo { game: catz_game::GameView, world: catz_game::World, shot: Option<String>, start: std::time::Instant, asked: bool, last: String }

impl eframe::App for Demo {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Fake activity so effects fire: every 2 s each chat burns some tokens.
        let t = self.start.elapsed().as_secs_f32();
        for c in &mut self.world.chats { c.tokens_today = Some((t / 2.0) as u64 * 30_000); }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            let r = ui.max_rect();
            if let Some(a) = self.game.draw(ui, &self.world, r, Some("sid-1")) { self.last = format!("{a:?}"); println!("action: {}", self.last); }
        });
        if let Some(path) = self.shot.clone() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
            if t > 3.0 && !self.asked {
                self.asked = true;
                let ctx2 = ctx.clone();
                ctx.request_screenshot(move |img| {
                    let raw: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    if let Err(e) = image::save_buffer(&path, &raw, img.width() as u32, img.height() as u32, image::ExtendedColorType::Rgba8) { eprintln!("shot: {e}"); }
                    ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                    ctx2.request_repaint();
                });
            }
            if t > 20.0 { eprintln!("shot: timed out"); ctx.send_viewport_cmd(egui::ViewportCommand::Close); }
        }
    }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let shot = arg("--shot");
    let [w, h] = arg("--size").and_then(|s| { let (w, h) = s.split_once('x')?; Some([w.parse().ok()?, h.parse().ok()?]) }).unwrap_or([1600.0f32, 900.0]);
    let projects = arg("--projects").and_then(|s| s.parse().ok()).unwrap_or(5);
    let chats = arg("--chats").and_then(|s| s.parse().ok()).unwrap_or(14);
    let mut vb = egui::ViewportBuilder::default().with_inner_size([w, h]).with_title("Catz Code game (demo)");
    // Checks never pop up over the user: park the window off-screen, not active, not on the taskbar.
    if shot.is_some() { vb = vb.with_active(false).with_taskbar(false).with_position([-32000.0, -32000.0]); }
    let opts = eframe::NativeOptions { viewport: vb, ..Default::default() };
    eframe::run_native("catz-game-demo", opts, Box::new(move |cc| {
        catz_game::look::fonts(&cc.egui_ctx);
        let mut game = catz_game::GameView::new().without_save();
        if args.iter().any(|a| a == "--perks") { game.demo_levels("D:/p0", 6, 8, 8); game.demo_levels("D:/p1", 2, 3, 2); }
        if args.iter().any(|a| a == "--wonders") { game.demo_wonder("D:/p0"); game.demo_wonder("D:/p2"); }
        if args.iter().any(|a| a == "--nebula") { game.demo_lifetime(50_000_000); }
        if args.iter().any(|a| a == "--burn") { game.demo_burn(); }
        if args.iter().any(|a| a == "--stats") { game.demo_stats(); }
        if args.iter().any(|a| a == "--combo") { game.demo_combo(5, 0.0); }
        if args.iter().any(|a| a == "--panel") { game.demo_panel("D:/p1", 20); }
        let mut world = catz_game::demo::world(projects, chats);
        if args.iter().any(|a| a == "--eclipse") { world.week_pct = Some(96.0); world.five_hour_pct = Some(80.0); }
        Ok(Box::new(Demo { game, world, shot, start: std::time::Instant::now(), asked: false, last: String::new() }))
    }))
}
