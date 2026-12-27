//! Linux: the app was called AirLink until 0.5.6, its binary `airlink`. An AirLink that updated itself to Konrul left
//! the old names behind (the C++ app's moveFromAirLink): the AppImage's file is renamed Konrul-x86_64.AppImage, the
//! release archive's `airlink` (a link to `konrul`, for the old updater) goes, the .deb's binary is /opt/konrul/konrul;
//! the entries that start the app (menus, file managers, shortcuts, the phone apps' launchers, start at login, the
//! panel widget) are pointed at the new one. And the panel widget's launcher file (the C++ app's recordLauncher).
//! Windows' side is windows_shell's move_from_airlink.

use std::path::{Path, PathBuf};

/// This program as the host starts it: the AppImage's file, else the binary; none in a Flatpak (the host starts it
/// through flatpak).
fn host_binary() -> Option<String> {
    if std::env::var_os("FLATPAK_ID").is_some() {
        return None;
    }
    if let Some(image) = std::env::var("APPIMAGE").ok().filter(|i| !i.is_empty()) {
        return Some(image);
    }
    std::fs::read_link("/proc/self/exe").ok().map(|p| p.display().to_string())
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// Konrul's own start (not a test copy, nor headless): AirLink's names moved, the panel's launcher written.
pub fn run() {
    if std::env::var_os("KONRUL_TEST").is_some() || std::env::var_os("KOMPOZ_HEADLESS").is_some() {
        return;
    }
    move_from_airlink();
    record_launcher();
}

/// The released panel widget starts Konrul with the binary named here (~/.local/state/konrul/launcher; AirLink's,
/// before 0.5.6, under airlink/); a Flatpak's widget finds it through flatpak itself.
fn record_launcher() {
    let Some(bin) = host_binary() else { return };
    let state = std::env::var_os("XDG_STATE_HOME").filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/state"));
    let _ = std::fs::remove_dir_all(state.join("airlink"));
    let dir = state.join("konrul");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("launcher"), format!("{bin}\n"));
}

fn move_from_airlink() {
    let Some(mut bin) = host_binary() else { return };
    let mut olds: Vec<String> = Vec::new();
    let mut shim: Option<PathBuf> = None;
    if let Some(image) = std::env::var("APPIMAGE").ok().filter(|i| !i.is_empty()) {
        let from = PathBuf::from(&image);
        let name = from.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let to = from.with_file_name("Konrul-x86_64.AppImage");
        if name.starts_with("airlink") && !to.exists() && std::fs::rename(&from, &to).is_ok() {
            olds.push(image);
            bin = to.display().to_string();
            // SAFETY: set on the UI thread as the app starts, before the threads that read it (this run's own update
            // writes where it says).
            unsafe { std::env::set_var("APPIMAGE", &bin) };
        }
    } else {
        let dir = Path::new(&bin).parent().map(Path::to_path_buf).unwrap_or_default();
        let link = dir.join("airlink");
        if link.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
            olds.push(link.display().to_string());
            shim = Some(link);
        }
        if bin.starts_with("/opt/konrul/") || bin == "/usr/bin/konrul" {
            olds.push("/opt/airlink/airlink".into());
            olds.push("/usr/bin/airlink".into());
        }
    }
    if olds.is_empty() {
        return;
    }
    let data = crate::app_shortcut::data_home();
    let rewrite_all = |dir: &Path, only_ours: bool| {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if !only_ours || entry.file_name().to_string_lossy().contains("airlink") {
                rewrite(&entry.path(), &olds, &bin);
            }
        }
    };
    rewrite_all(&data.join("applications"), true);
    rewrite_all(&crate::app_shortcut::desktop_dir(), true);
    rewrite_all(&data.join("kio/servicemenus"), true);
    rewrite_all(&data.join("kglobalaccel"), true);
    rewrite_all(&data.join("nautilus/scripts"), false);
    rewrite(&crate::model::settings::autostart_file(), &olds, &bin);
    rewrite(&data.join("plasma/plasmoids/dev.airlink.panel/contents/ui/main.qml"), &olds, &bin);
    if let Some(shim) = shim {
        let _ = std::fs::remove_file(shim);
    }
}

/// A small text file with each old path replaced by `bin` (its permissions stay).
fn rewrite(file: &Path, olds: &[String], bin: &str) {
    let Ok(meta) = std::fs::metadata(file) else { return };
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return;
    }
    let Ok(text) = std::fs::read_to_string(file) else { return };
    let new = replaced(&text, olds, bin);
    if new != text {
        let _ = std::fs::write(file, new);
    }
}

fn replaced(text: &str, olds: &[String], bin: &str) -> String {
    olds.iter().fold(text.to_string(), |t, old| t.replace(old.as_str(), bin))
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths_replaced() {
        let olds = vec!["/opt/airlink/airlink".to_string(), "/usr/bin/airlink".to_string()];
        assert_eq!(
            super::replaced("Exec=/opt/airlink/airlink --send %F\nTryExec=/usr/bin/airlink\n", &olds, "/opt/konrul/konrul"),
            "Exec=/opt/konrul/konrul --send %F\nTryExec=/opt/konrul/konrul\n"
        );
    }
}
