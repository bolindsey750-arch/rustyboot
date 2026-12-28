#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod browse;
mod helper;
mod icon_data;
mod pages;
mod platform;
mod theme;

use eframe::egui;

const HELP: &str = "rustyboot - create bootable USB drives

Usage: rustyboot [options] [image.iso]

  --data <folder>    keep settings in this folder
  --help             show this help
";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--helper") && args.len() == 3 {
        return helper::serve(&args[1], &args[2]);
    }
    let mut it = args.into_iter();
    let mut launch = app::Launch::default();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => {
                print!("{HELP}");
                return Ok(());
            }
            "--data" => {
                if let Some(d) = it.next() {
                    // SAFETY: no other threads exist yet.
                    unsafe { std::env::set_var("RUSTYBOOT_DATA", d) };
                }
            }
            "--screenshot" => launch.shot = it.next(),
            "--page" => launch.page = it.next(),
            other => {
                let p = std::path::PathBuf::from(other);
                if p.is_file() {
                    launch.image = Some(std::path::absolute(p)?);
                }
            }
        }
    }
    let icon = egui::IconData { rgba: platform::app_icon(64), width: 64, height: 64 };
    let viewport = egui::ViewportBuilder::default()
        .with_title("rustyboot")
        .with_app_id("rustyboot")
        .with_inner_size([1120.0, 740.0])
        .with_min_inner_size([860.0, 580.0])
        .with_decorations(!cfg!(windows))
        .with_transparent(cfg!(windows))
        .with_drag_and_drop(true)
        .with_icon(icon);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("rustyboot", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, launch))))).map_err(|e| anyhow::anyhow!(e.to_string()))
}
