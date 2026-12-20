mod app;
mod bridge;
mod theme;
mod views;

use app::StreamBenchApp;

fn main() -> eframe::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("StreamBench - 流媒体推流压测工具")
            .with_inner_size([1320.0, 820.0])
            .with_min_inner_size([960.0, 620.0]),
        ..Default::default()
    };

    eframe::run_native(
        "StreamBench",
        options,
        Box::new(|cc| {
            theme::setup_cjk_fonts(&cc.egui_ctx);
            theme::apply_gruvbox_theme(&cc.egui_ctx);
            Ok(Box::new(StreamBenchApp::new()))
        }),
    )
}
