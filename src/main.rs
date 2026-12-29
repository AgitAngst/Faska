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
mod wic;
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
fn explorer_action(action: faska::shell::ExplorerAction, language: anvil_gpui::Lang) -> i32 {
    use faska::shell::{ExplorerAction, LanguageArg, manage, supported_extensions};
    let language = if language == anvil_gpui::Lang::Ru { LanguageArg::Ru } else { LanguageArg::En };
    let readers = if action == ExplorerAction::Remove {
        Vec::new()
    } else {
        match f3d::Api::discover_readers() {
            Ok(found) => found,
            Err(error) => {
                eprintln!("{error}");
                return 1;
            }
        }
    };
    let enabled = supported_extensions(readers.iter().map(String::as_str));
    match manage(Some(action), language, &enabled) {
        Ok(state) => {
            println!("Explorer command: {} registered extensions", state.installed.len());
            if state.conflicts.is_empty() {
                0
            } else {
                eprintln!("Skipped foreign or changed commands: {}", state.conflicts.join(", "));
                1
            }
        }
        Err(error) => {
            eprintln!("{}: {error}", action.flag());
            1
        }
    }
}

#[cfg(windows)]
fn main() {
    use anvil_gpui::gpui::prelude::*;
    use anvil_gpui::{KitSettings, Lang, ThemeChoice, run, system_language};
    use faska::shell::{LanguageArg, Launch, ThemeArg, parse_args};

    let args = parse_args(std::env::args_os().skip(1));
    for issue in &args.issues {
        eprintln!("{issue}");
    }
    let language = match args.language {
        Some(LanguageArg::Ru) => Lang::Ru,
        Some(LanguageArg::En) => Lang::En,
        None => system_language(),
    };
    let ui = match args.launch() {
        Launch::Bench(files) => std::process::exit(bench::run(&files, 1280, 720)),
        Launch::Explorer(action) => std::process::exit(explorer_action(action, language)),
        Launch::Invalid(_) => std::process::exit(2),
        Launch::Ui(ui) => ui,
    };
    let theme = match ui.theme {
        Some(ThemeArg::Light) => ThemeChoice::Light,
        Some(ThemeArg::Dark) => ThemeChoice::Dark,
        Some(ThemeArg::System) | None => ThemeChoice::System,
    };
    let settings = KitSettings { language, theme, ..KitSettings::default() };
    let initial = ui.open;

    run(app::window_title(settings.language), settings, move |_settings, window, cx| {
        let parent = anvil_gpui::taskbar::window_handle(window).unwrap_or(0);
        let worker = worker::WorkerHandle::spawn(parent);
        cx.new(|cx| app::Viewer::with(worker, window, initial, cx))
    });
}
