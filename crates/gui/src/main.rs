#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod app;
mod assistant;
mod format;
mod job;
mod map;
mod settings;
mod theme;

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> eframe::Result {
    settings::load();
    let start = std::env::args_os().skip(1).map(std::path::PathBuf::from).collect();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1360.0, 860.0]).with_min_inner_size([900.0, 560.0]).with_icon(icon),
        ..Default::default()
    };
    eframe::run_native("DirScope", options, Box::new(|cc| Ok(Box::new(app::App::new(cc, start)))))
}
