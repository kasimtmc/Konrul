//! A phone app's shortcut on this computer (the C++ app's makePhoneAppShortcut): in the app menu or on the desktop, it
//! runs `konrul --phone-app COMPONENT LABEL`, which opens that app of the phone in a window of its own.
//! Linux: a .desktop entry (its icon beside the menu's entries). Windows: a .lnk (its icon an .ico holding the PNG).

use crate::i18n::{tr, trs};
use std::path::{Path, PathBuf};

/// The package of "package/.Activity", made safe as a file name.
fn shortcut_id(component: &str) -> String {
    let id: String = component
        .split('/')
        .next()
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    if id.is_empty() { "app".into() } else { id }
}

fn write_file(path: &Path, bytes: &[u8]) -> bool {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, bytes).is_ok()
}

pub fn supported() -> bool {
    cfg!(any(target_os = "linux", windows))
}

/// The host's ~/.local/share and desktop folder (from_airlink's too).
#[cfg(target_os = "linux")]
pub(crate) use imp::{data_home, desktop_dir};

#[cfg(target_os = "linux")]
mod imp {
    use super::*;

    fn home() -> PathBuf {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/tmp".into())
    }

    /// The host's ~/.local/share (a Flatpak's XDG_DATA_HOME is its own, under ~/.var/app).
    pub(crate) fn data_home() -> PathBuf {
        match std::env::var("XDG_DATA_HOME") {
            Ok(d) if !d.is_empty() && std::env::var_os("FLATPAK_ID").is_none() => d.into(),
            _ => home().join(".local/share"),
        }
    }

    /// The desktop folder (XDG_DESKTOP_DIR in user-dirs.dirs: "Masaüstü" in Turkish, and so on).
    pub(crate) fn desktop_dir() -> PathBuf {
        let dirs = std::fs::read_to_string(home().join(".config/user-dirs.dirs")).unwrap_or_default();
        for line in dirs.lines() {
            let Some(v) = line.strip_prefix("XDG_DESKTOP_DIR=") else { continue };
            let v = v.trim_matches('"');
            return match v.strip_prefix("$HOME") {
                Some(rest) => home().join(rest.trim_start_matches('/')),
                None => v.into(),
            };
        }
        home().join("Desktop")
    }

    /// One argument of a .desktop entry's Exec, quoted as its spec says.
    pub(super) fn exec_arg(arg: &str) -> String {
        let mut out = String::from("\"");
        for c in arg.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                out.push('\\');
            }
            if c == '%' {
                out.push('%');
            }
            out.push(c);
        }
        out + "\""
    }

    /// A value on a .desktop line: no line breaks.
    fn entry_value(text: &str) -> String {
        text.replace(['\n', '\r'], " ")
    }

    pub fn make(label: &str, component: &str, icon_png: &[u8], on_desktop: bool) -> Result<(), String> {
        let id = shortcut_id(component);
        let applications = data_home().join("applications");
        // (the icon next to the entries: a folder a Flatpak may write too)
        let icon = applications.join("airlink-icons").join(format!("{id}.png"));
        if !icon_png.is_empty() && !write_file(&icon, icon_png) {
            return Err(tr("Simge kaydedilemedi"));
        }
        let command = match std::env::var("FLATPAK_ID") {
            Ok(app) if !app.is_empty() => format!("flatpak run {app}"),
            _ => match std::env::current_exe() {
                Ok(exe) => exec_arg(&exe.display().to_string()),
                Err(_) => return Err(tr("Konrul'un yeri bulunamadı")),
            },
        };
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName={}\nComment={}\nExec={command} --phone-app {} {}\nIcon={}\nTerminal=false\n\
             Categories=Utility;\nX-AirLink-Component={}\n",
            entry_value(label),
            entry_value(&trs("Telefondaki {}, Konrul ile kendi penceresinde", &[label])),
            exec_arg(component),
            exec_arg(label),
            if icon_png.is_empty() { "airlink".to_string() } else { icon.display().to_string() },
            entry_value(component),
        );
        let file = if on_desktop { desktop_dir() } else { applications.clone() }.join(format!("airlink-{id}.desktop"));
        if !write_file(&file, entry.as_bytes()) {
            return Err(trs("{} yazılamadı", &[&file.display().to_string()]));
        }
        // A desktop's launcher must be executable to be trusted (KDE, GNOME); the menu's are read as they are.
        use std::os::unix::fs::PermissionsExt;
        if let Ok(m) = std::fs::metadata(&file) {
            let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(m.permissions().mode() | 0o111));
        }
        if !on_desktop {
            // (the menus see a new entry at once where they watch the folder; update-desktop-database for the rest)
            std::thread::spawn(move || {
                let _ = std::process::Command::new("update-desktop-database").arg(&applications).status();
            });
        }
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt;

    fn folder(var: &str) -> Option<PathBuf> {
        std::env::var_os(var).map(PathBuf::from)
    }

    pub fn make(label: &str, component: &str, icon_png: &[u8], on_desktop: bool) -> Result<(), String> {
        let id = shortcut_id(component);
        // The icon as an .ico holding the PNG as it is (Vista and later read those).
        let mut ico = String::new();
        if !icon_png.is_empty() {
            if let Some(local) = folder("LOCALAPPDATA") {
                let path = local.join("Konrul").join("app-icons").join(format!("{id}.ico"));
                let mut bytes = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
                bytes.extend_from_slice(&(icon_png.len() as u32).to_le_bytes());
                bytes.extend_from_slice(&22u32.to_le_bytes()); // (the image right after)
                bytes.extend_from_slice(icon_png);
                if write_file(&path, &bytes) {
                    ico = path.display().to_string();
                }
            }
        }
        let name: String = label.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
        let dir = if on_desktop {
            folder("USERPROFILE").map(|h| h.join("Desktop"))
        } else {
            folder("APPDATA").map(|a| a.join("Microsoft\\Windows\\Start Menu\\Programs\\Konrul"))
        };
        let Some(dir) = dir else { return Err(tr("Klasör bulunamadı")) };
        let _ = std::fs::create_dir_all(&dir);
        let link = dir.join(format!("{name}.lnk"));
        let Ok(exe) = std::env::current_exe() else { return Err(tr("Konrul'un yeri bulunamadı")) };
        // (WScript.Shell's CreateShortcut; the values through the environment, never in the script's text)
        let script = "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:KZ_LINK);$s.TargetPath=$env:KZ_EXE;\
                      $s.Arguments=$env:KZ_ARGS;$s.Description=$env:KZ_NAME;if($env:KZ_ICO){$s.IconLocation=$env:KZ_ICO+',0'};$s.Save()";
        let saved = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("KZ_LINK", &link)
            .env("KZ_EXE", &exe)
            .env("KZ_ARGS", format!("--phone-app \"{component}\" \"{name}\""))
            .env("KZ_NAME", &name)
            .env("KZ_ICO", &ico)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status()
            .is_ok_and(|s| s.success());
        if saved && link.exists() { Ok(()) } else { Err(tr("Kısayol kaydedilemedi")) }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    pub fn make(_: &str, _: &str, _: &[u8], _: bool) -> Result<(), String> {
        Err("unsupported".into())
    }
}

/// The shortcut made (Err: what went wrong, to show).
pub fn make(label: &str, component: &str, icon_png: &[u8], on_desktop: bool) -> Result<(), String> {
    imp::make(label, component, icon_png, on_desktop)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn exec_quoting() {
        assert_eq!(super::shortcut_id("com.a.b/.Main"), "com.a.b");
        assert_eq!(super::imp::exec_arg("a \"b\" $c 50%"), "\"a \\\"b\\\" \\$c 50%%\"");
    }
}
