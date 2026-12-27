//! airlink.exe in Konrul's zip (0.5.6 on): AirLink before 0.5.6 updated a zip install by unpacking the new zip over its
//! folder and starting airlink.exe. This starts konrul.exe beside it with the same arguments; Konrul removes this file
//! once it runs. The C++ app's launcher_windows.c.

#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    let started = std::env::current_exe().ok().and_then(|exe| {
        let konrul = exe.with_file_name("konrul.exe");
        std::process::Command::new(konrul).args(std::env::args_os().skip(1)).spawn().ok()
    });
    if started.is_some() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
}
