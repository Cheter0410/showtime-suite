//! Showtime Suite: installs, updates and starts the show tools (Show Master,
//! Beamweave and whatever comes next).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod background;
mod batch;
mod catalog;
mod dev;
mod github;
mod migrate;
mod ops;
mod paths;
mod stage;
mod system;
mod ui;
mod ui_kit;

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("showtime-suite {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    migrate::run();
    // In the background: osascript takes a moment.
    std::thread::spawn(system::folder_icons);
    let viewport = egui::ViewportBuilder::default()
        .with_title("Showtime Suite")
        .with_app_id("showtime-suite")
        .with_inner_size([1040.0, 720.0])
        .with_min_inner_size(ui::MIN_SIZE);
    // Where the window was last time.
    let window = ui_kit::window::Keeper::load(
        paths::config_dir().map(|d| d.join("window.txt")),
        ui::MIN_SIZE,
    );
    let mut viewport = window.restore(viewport);
    if let Ok(img) = image::load_from_memory(include_bytes!("../assets/icon.png")) {
        let img = img.to_rgba8();
        let (w, h) = img.dimensions();
        viewport = viewport.with_icon(egui::IconData {
            rgba: img.into_raw(),
            width: w,
            height: h,
        });
    }
    eframe::run_native(
        "Showtime Suite",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(ui::Launcher::new(&cc.egui_ctx, window)))),
    )
}
