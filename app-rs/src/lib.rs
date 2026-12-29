//! Konrul on KompozR (local experiment, branch `kompozr`): the core (`airlink_core::Node`) called directly, its
//! UI in Kotlin's syntax (`src/*.kr`, read by `kompoz_file!`).

use kompoz::prelude::*;

pub mod core_link;
#[cfg(target_os = "android")]
pub mod android;
pub mod api_server;
pub mod api_stream;
pub mod call_audio;
pub mod app_shortcut;
pub mod desktop_audio;
pub mod virtual_mic;
pub mod files;
pub mod gamepad_art;
pub mod pcm_play;
pub mod windows_shell;
#[cfg(target_os = "linux")]
pub mod from_airlink;
pub mod remote_input;
pub mod tray;
pub mod i18n;
pub mod theme;
pub mod model;
pub use i18n::{language_setting, set_language_setting, tr, trf};
pub use theme::{set_system_colors_setting, set_theme_setting, system_colors_setting, theme_label, theme_setting};
pub use model::*;
pub use model::App;
pub use files::*;
pub use gamepad_art::*;
pub use remote_input::*;
pub use files::{open_file, show_in_folder};
pub use tray::*;
// (Kotlin names the clipboard's type; kompoz's prelude doesn't bring it)

/// The app's state (as the C++ app's `appState()`).
pub fn app_state() -> model::App {
    model::App
}

/// What the core told, carried from the background thread to the UI's (`App.apply`).
pub struct CoreNews(pub(crate) Option<core_link::Incoming>);

/// Waits for the core's next news (off the UI thread: `withBackground { waitCore() }`).
pub fn wait_core() -> CoreNews {
    CoreNews(core_link::wait())
}


kompoz_file!("src/icons.kr");
kompoz_file!("src/app.kr");
kompoz_file!("src/home.kr");
kompoz_file!("src/desktop_frame.kr");
kompoz_file!("src/devices.kr");
kompoz_file!("src/common.kr");
kompoz_file!("src/files.kr");
kompoz_file!("src/settings.kr");
kompoz_file!("src/tray_panel.kr");
kompoz_file!("src/messages.kr");
kompoz_file!("src/calls.kr");
kompoz_file!("src/phone_files.kr");
kompoz_file!("src/apps.kr");
kompoz_file!("src/remote.kr");
kompoz_file!("src/screen.kr");
kompoz_file!("src/cloud.kr");

/// A computer (the desktop app), not a phone: Home's tabs, the tray, the windows of a phone's screen and apps.
pub fn is_desktop() -> bool {
    !cfg!(target_os = "android")
}

/// Linux (its Wi-Fi card leaves its own network while it is an access point).
pub fn is_linux() -> bool {
    cfg!(target_os = "linux")
}

/// The app's title.
pub const TITLE: &str = "Konrul";

