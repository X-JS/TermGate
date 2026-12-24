pub mod app;
pub mod i18n;
pub mod mock;
pub mod state;
pub mod theme;
pub mod tray;
pub mod views;

pub fn run() -> eframe::Result {
    if !tray::acquire_single_instance() {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 880.0])
            .with_min_inner_size([980.0, 640.0])
            .with_maximized(true)
            .with_title("TermGate"),
        ..Default::default()
    };

    eframe::run_native(
        "TermGate",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(app::TermGateApp::new(&cc.egui_ctx)))
        }),
    )
}
