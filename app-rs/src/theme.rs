//! The UI's theme: the system's light or dark, or always one of them; and whether its colours come from the system
//! (the wallpaper's, KDE's accent, Android's) or are Material's own. Kept in files of the data folder, as the language.

use kompoz::prelude::*;
use std::path::PathBuf;
use std::sync::OnceLock;

thread_local! {
    static THEME: MutableState<String> = mutable_state_of("system".to_string());
    static SYSTEM_COLORS: MutableState<bool> = mutable_state_of(true);
}
static FILES: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();

fn theme_of(v: &str) -> String {
    if v == "light" || v == "dark" { v.to_string() } else { "system".to_string() }
}

/// "system", "light" or "dark".
pub fn theme_setting() -> String {
    THEME.with(|s| s.value())
}

pub fn set_theme_setting(value: String) {
    let v = theme_of(&value);
    THEME.with(|s| s.set(v.clone()));
    if let Some((f, _)) = FILES.get() {
        let _ = std::fs::write(f, &v);
    }
}

/// The colours from the system where it has them (on by default).
pub fn system_colors_setting() -> bool {
    SYSTEM_COLORS.with(|s| s.value())
}

pub fn set_system_colors_setting(on: bool) {
    SYSTEM_COLORS.with(|s| s.set(on));
    if let Some((_, f)) = FILES.get() {
        let _ = std::fs::write(f, if on { "1" } else { "0" });
    }
}

/// Reads both from their files (the UI thread, as the app starts).
pub fn load_theme_settings(theme: PathBuf, colors: PathBuf) {
    if let Ok(saved) = std::fs::read_to_string(&theme) {
        THEME.with(|s| s.set(theme_of(saved.trim())));
    }
    if let Ok(saved) = std::fs::read_to_string(&colors) {
        SYSTEM_COLORS.with(|s| s.set(saved.trim() != "0"));
    }
    let _ = FILES.set((theme, colors));
}

/// A choice's name in the UI's language ("Açık" is "On" elsewhere, so not through the table).
pub fn theme_label(value: String) -> String {
    let en = crate::i18n::english();
    match value.as_str() {
        "light" => if en { "Light" } else { "Açık" },
        "dark" => if en { "Dark" } else { "Koyu" },
        _ => if en { "Automatic" } else { "Otomatik" },
    }
    .to_string()
}
