//! DriveCatalog.exe: the window.
//!
//! `--db <file>` opens another catalog. `--self-test` drives the real window with a made-up
//! drive in the temp folder and exits 0/1; the log goes to DRIVECAT_SELFTEST_LOG and, with
//! DRIVECAT_SELFTEST_SHOTS=<folder>, screenshots are saved there.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod selftest;
mod style;
mod work;

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};

use drivecat::{APP_NAME, VERSION, db, volume};
use eframe::egui;

pub static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

struct Gui {
    app: app::App,
    test: Option<selftest::SelfTest>,
}

impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // eframe hands over a root Ui whose style may predate style::apply / a theme switch
        ui.set_style(ctx.global_style());
        self.app.ui(ui);
        if let Some(t) = &mut self.test {
            t.step(&mut self.app, &ctx);
            ctx.request_repaint();
        }
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(t) = &mut self.test {
            t.feed(raw);
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

fn main() {
    volume::quiet_errors();
    let args: Vec<String> = std::env::args().collect();
    let test = args.iter().any(|a| a == "--self-test");
    let mut db_path = args
        .iter()
        .position(|a| a == "--db")
        .and_then(|i| args.get(i + 1))
        .map_or_else(db::default_path, PathBuf::from);
    let test = test.then(|| {
        let t = selftest::SelfTest::setup();
        db_path = t.db();
        t
    });
    let testing = test.is_some();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size([1180.0, 720.0])
        .with_min_inner_size([760.0, 420.0]);
    if let Ok(icon) =
        eframe::icon_data::from_png_bytes(include_bytes!("../../assets/DriveCatalog.png"))
    {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let r = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            style::apply(&cc.egui_ctx);
            let app = app::App::new(&cc.egui_ctx, db_path)?;
            Ok(Box::new(Gui { app, test }))
        }),
    );
    if let Err(e) = r {
        let text = format!("{APP_NAME} {VERSION} could not start:\n{e}");
        selftest::report(&text);
        if !testing {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title(APP_NAME)
                .set_description(text)
                .show();
        }
        std::process::exit(1);
    }
    std::process::exit(EXIT_CODE.load(Ordering::Relaxed));
}
