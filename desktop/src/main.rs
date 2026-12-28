mod app;
mod audio;
mod baked;
mod catalog;
mod design;
mod files;
mod latest;
mod look;
mod looks;
mod postfx;
mod prefab;
mod transfer;
mod ui_studio;
mod vfx;
mod workspace;

use eframe::egui;
use std::{
    env,
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn run() -> files::Result<()> {
    let mut args = env::args_os().skip(1);
    let mut root = None;
    let mut list = false;
    let mut gui_smoke = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--workspace") => {
                root = Some(PathBuf::from(
                    args.next().ok_or("--workspace expects a directory")?,
                ));
            }
            Some("--list") => list = true,
            Some("--smoke-gui") => gui_smoke = true,
            Some("--help" | "-h") => {
                println!(
                    "Asset Studio\n  --workspace PATH  project with Assets + ProjectSettings\n  --list            catalog JSON without a display\n  --smoke-gui       open and close after a rendered catalog\n"
                );
                return Ok(());
            }
            _ => return Err(format!("Unknown argument: {}", arg.to_string_lossy())),
        }
    }
    if list {
        let root = root
            .or_else(catalog::find_root)
            .ok_or("Give --workspace PATH, pointing at a Unity project or this repository.")?;
        let root = root.canonicalize().map_err(files::err)?;
        let data = catalog::scan(&root)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&data).map_err(files::err)?
        );
        return Ok(());
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../icons/AssetStudio.png"))
        .map_err(files::err)?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_inner_size([1260.0, 820.0])
            .with_min_inner_size([900.0, 560.0]),
        ..Default::default()
    };
    let tested = Arc::new(AtomicBool::new(false));
    let result = tested.clone();
    eframe::run_native(
        "Asset Studio",
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::StudioApp::new(
                &cc.egui_ctx,
                root,
                gui_smoke.then_some(result),
            )))
        }),
    )
    .map_err(files::err)?;
    if gui_smoke && !tested.load(Ordering::Relaxed) {
        return Err("GUI smoke did not render the catalog.".into());
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Asset Studio: {e}");
            ExitCode::FAILURE
        }
    }
}
