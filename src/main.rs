#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod bench;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod f3d;
#[cfg(windows)]
mod render;
#[cfg(windows)]
mod thumbs;
#[cfg(windows)]
mod wgl;
#[cfg(windows)]
mod worker;

#[cfg(windows)]
use faska::{camera, cube, files, inspect, util};

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("Faska requires Windows x64 and an installed F3D 3.5 runtime.");
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
fn main() {
    use anvil_gpui::gpui::prelude::*;
    use anvil_gpui::{KitSettings, Lang, ThemeChoice, run, system_language};
    use std::path::PathBuf;

    let args: Vec<String> = std::env::args().skip(1).collect();

    if let Some(pos) = args.iter().position(|a| a == "--bench") {
        let files: Vec<PathBuf> = args[pos + 1..].iter().map(PathBuf::from).collect();
        if files.is_empty() {
            eprintln!("usage: {} --bench <model> [model...]", env!("CARGO_BIN_NAME"));
            std::process::exit(2);
        }
        std::process::exit(bench::run(&files, 1280, 720));
    }

    let mut settings = KitSettings { language: system_language(), ..KitSettings::default() };
    let mut initial: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ru" => settings.language = Lang::Ru,
            "--en" => settings.language = Lang::En,
            "--light" => settings.theme = ThemeChoice::Light,
            "--dark" => settings.theme = ThemeChoice::Dark,
            "--system" => settings.theme = ThemeChoice::System,
            "--open" => {
                i += 1;
                if let Some(p) = args.get(i) {
                    initial = Some(PathBuf::from(p));
                }
            }
            other => eprintln!("Unknown argument: {other}"),
        }
        i += 1;
    }

    run(app::window_title(settings.language), settings, move |_settings, window, cx| {
        let parent = anvil_gpui::taskbar::window_handle(window).unwrap_or(0);
        let worker = worker::WorkerHandle::spawn(parent);
        cx.new(|cx| app::Viewer::with(worker, window, initial, cx))
    });
}
