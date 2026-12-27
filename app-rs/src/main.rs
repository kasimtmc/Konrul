//! Konrul's desktop program: the core, then the app (a window and a tray icon).

// (no console window on Windows for a release build)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use kompoz::prelude::*;
use std::process::ExitCode;

fn main() -> ExitCode {
    // (the uninstaller's: Explorer's entries, the menu package and the login start taken away)
    #[cfg(windows)]
    if std::env::args().any(|a| a == "--unregister") {
        konrul::windows_shell::unregister();
        return ExitCode::SUCCESS;
    }
    // One Konrul a session: started again while it runs, this start hands its command line to the running one
    // (its files, its panel, its window) and ends, before its core would take the same ports.
    // (Windows' share sheet: its files as a `--send` launch's)
    #[allow(unused_mut)]
    let mut args: Vec<String> = std::env::args().collect();
    #[cfg(windows)]
    if let Some(files) = konrul::windows_shell::shared_files() {
        args.truncate(1);
        args.push("--send".into());
        args.extend(files);
    }
    konrul::model::share::set_launch_args(args.clone());
    // (a preview, KOMPOZ_PREVIEW=<name>: only that @Preview in a window, without the core or the running Konrul)
    let preview = std::env::var_os("KOMPOZ_PREVIEW").is_some_and(|p| !p.is_empty());
    if !preview && (std::env::var_os("KONRUL_TEST").is_none() || std::env::var_os("KONRUL_SINGLE").is_some()) {
        let launch = SecondInstance {
            args: args.clone(),
            cwd: std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default(),
            activation_token: std::env::var("XDG_ACTIVATION_TOKEN").or_else(|_| std::env::var("DESKTOP_STARTUP_ID")).ok(),
        };
        if kompoz::single_instance::claim(&kompoz::app_id!(), &launch) == kompoz::single_instance::Claim::HandedOver {
            return ExitCode::SUCCESS;
        }
    }
    if preview {
        return App::new(konrul::TITLE).id(kompoz::app_id!()).application(kompozable_lambda!(|app: &ApplicationScope| konrul::Konrul(app.clone())));
    }
    if let Err(e) = konrul::core_link::start() {
        eprintln!("Konrul: the core didn't start: {e:#}");
        return ExitCode::FAILURE;
    }
    let code = App::new(konrul::TITLE)
        .id(kompoz::app_id!())
        // (its notifications' icon from the start, a window shown or not: --background)
        .icon_bytes(konrul::tray::TRAY_PNG)
        .application(kompozable_lambda!(|app: &ApplicationScope| konrul::Konrul(app.clone())));
    // (the drives mounted as folders: unmounted, and mounted again as Konrul next starts)
    konrul::core_link::cloud::shutdown();
    konrul::tray::clear_status();
    konrul::desktop_audio::stop(); // (the computer's sound back as it was)
    konrul::virtual_mic::stop();
    code
}
