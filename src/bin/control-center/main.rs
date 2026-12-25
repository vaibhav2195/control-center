//! The Control Center window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod curve_editor;
mod link;

use eframe::egui::{Vec2, ViewportBuilder};

fn main() -> eframe::Result {
    let link = match link::Link::open() {
        Ok(Some(link)) => Ok(link),
        Ok(None) => return Ok(()),
        // Shown in the window, since there may be no terminal.
        Err(error) => Err(format!("{error:#}")),
    };
    let viewport = ViewportBuilder::default()
        .with_title("Control Center P15")
        .with_app_id("control-center-p15")
        .with_inner_size(Vec2::new(480.0, 760.0))
        .with_min_inner_size(Vec2::new(400.0, 420.0));
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Control Center P15",
        options,
        Box::new(|cc| {
            let link = link.map(|connect| connect(&cc.egui_ctx));
            Ok(Box::new(app::App::new(&cc.egui_ctx, link)))
        }),
    )
}
