//! A downloaded release put in place of this copy (the C++ app's platform applyUpdate): the AppImage replaced, the
//! .deb or Arch's package installed through pkexec, the tar.gz's folder refreshed, a Flatpak's bundle handed to the software center, the
//! Windows installer run silently or the zip unpacked over its folder. Then (where it restarts) the new one starts as
//! this one ends. On a thread of its own: pkexec waits for a password.

use crate::i18n::{tr, trs};
use std::path::PathBuf;

/// The release files each kind of install takes, by the end of their names (scripts/release).
pub(super) fn files_for(kind: &str) -> &'static [&'static str] {
    match kind {
        "appimage" => &["-x86_64.AppImage", ".plasmoid"],
        "deb" => &["_amd64.deb"],
        "pacman" => &["-x86_64.pkg.tar.zst"],
        "tar" => &["-linux-x86_64.tar.gz"],
        "flatpak" => &[".flatpak"],
        "windows-installer" => &["-windows-x64-setup.exe"],
        "windows-zip" => &["-windows-x64.zip"],
        "android" => &["-android-arm64.apk"],
        _ => &[],
    }
}

/// Whether Konrul ends after the update is in place (the new one starting as it does).
pub(super) fn restarts(kind: &str) -> bool {
    kind != "flatpak" && kind != "android" && !kind.is_empty()
}

fn ending<'a>(files: &'a [PathBuf], end: &str) -> Option<&'a PathBuf> {
    files.iter().find(|f| f.to_string_lossy().ends_with(end))
}

#[cfg(unix)]
fn run(argv: &[&str]) -> i32 {
    std::process::Command::new(argv[0]).args(&argv[1..]).status().ok().and_then(|s| s.code()).unwrap_or(-1)
}

#[cfg(unix)]
fn has_program(name: &str) -> bool {
    run(&["sh", "-c", &format!("command -v {name} >/dev/null")]) == 0
}

/// `bin` started again (hidden in the tray) once this process has ended: a detached shell waits for this pid (one
/// copy at a time: the new one would hand itself to this one otherwise).
#[cfg(unix)]
fn restart_as(bin: &str) {
    let script = format!("while kill -0 {} 2>/dev/null; do sleep 0.2; done; exec \"$0\" --background", std::process::id());
    let _ = std::process::Command::new("setsid").args(["sh", "-c", &script, bin]).spawn();
}

/// The Plasma panel widget, upgraded where it is installed for this user (or installed: it came with Konrul).
#[cfg(unix)]
fn upgrade_plasmoid(file: Option<&PathBuf>) {
    let Some(file) = file else { return };
    if !has_program("kpackagetool6") {
        return;
    }
    let installed = run(&["kpackagetool6", "--type", "Plasma/Applet", "--show", "dev.airlink.panel"]) == 0;
    run(&["kpackagetool6", "--type", "Plasma/Applet", if installed { "--upgrade" } else { "--install" }, &file.to_string_lossy()]);
}

/// `files` (downloaded) put in place for `kind`: None when done, else why not.
#[cfg(unix)]
pub(super) fn apply(kind: &str, files: &[PathBuf]) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    match kind {
        "appimage" => {
            let image = std::env::var("APPIMAGE").unwrap_or_default();
            let Some(fresh) = ending(files, ".AppImage") else { return Some(tr("AppImage bulunamadı")) };
            if image.is_empty() {
                return Some(tr("AppImage bulunamadı"));
            }
            // Beside it first, then renamed over it (the running one keeps its open file).
            let next = format!("{image}.new");
            if let Err(e) = std::fs::copy(fresh, &next) {
                return Some(trs("{} yazılamadı ({})", &[&next, &e.to_string()]));
            }
            let _ = std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755));
            if let Err(e) = std::fs::rename(&next, &image) {
                return Some(trs("{} değiştirilemedi ({})", &[&image, &e.to_string()]));
            }
            upgrade_plasmoid(ending(files, ".plasmoid"));
            restart_as(&image);
            None
        }
        "deb" => {
            let Some(deb) = ending(files, ".deb") else { return Some(tr(".deb bulunamadı")) };
            if !has_program("pkexec") {
                return Some(tr("pkexec yok: .deb'i elle kurun"));
            }
            let deb = deb.to_string_lossy();
            // apt-get resolves new dependencies; dpkg where there is no apt.
            let code = if has_program("apt-get") {
                run(&["pkexec", "apt-get", "install", "-y", "--allow-downgrades", &deb])
            } else {
                run(&["pkexec", "dpkg", "-i", &deb])
            };
            match code {
                0 => {
                    restart_as("/usr/bin/konrul");
                    None
                }
                126 | 127 => Some(tr("yetki verilmedi")),
                code => Some(trs("paket kurulamadı (çıkış kodu {})", &[&code.to_string()])),
            }
        }
        "pacman" => {
            let Some(package) = ending(files, ".pkg.tar.zst") else { return Some(tr("paket bulunamadı")) };
            if !has_program("pkexec") {
                return Some(tr("pkexec yok: paketi elle kurun"));
            }
            match run(&["pkexec", "pacman", "-U", "--noconfirm", &package.to_string_lossy()]) {
                0 => {
                    restart_as("/usr/bin/konrul");
                    None
                }
                126 | 127 => Some(tr("yetki verilmedi")),
                code => Some(trs("paket kurulamadı (çıkış kodu {})", &[&code.to_string()])),
            }
        }
        "tar" => {
            let bin = std::env::current_exe().unwrap_or_default();
            let (Some(archive), Some(dir)) = (ending(files, ".tar.gz"), bin.parent()) else { return Some(tr("arşiv bulunamadı")) };
            let probe = dir.join(".konrul-write-test");
            if std::fs::write(&probe, b"").is_err() {
                return Some(trs("{} klasörüne yazılamıyor", &[&dir.display().to_string()]));
            }
            let _ = std::fs::remove_file(&probe);
            let unpacked = archive.parent().unwrap_or(dir).join("unpacked");
            let _ = std::fs::create_dir_all(&unpacked);
            if run(&["tar", "-xzf", &archive.to_string_lossy(), "-C", &unpacked.to_string_lossy(), "--strip-components=1"]) != 0 {
                return Some(tr("arşiv açılamadı"));
            }
            // Over the old files (a running binary is replaced, not written into: --remove-destination).
            if run(&["cp", "-a", "--remove-destination", &unpacked.join(".").to_string_lossy(), &dir.to_string_lossy()]) != 0 {
                return Some(trs("{} klasörüne kopyalanamadı", &[&dir.display().to_string()]));
            }
            // The menus, the file managers' entries and the Plasma widget, pointing at it as before.
            run(&["sh", &dir.join("packaging").join("install.sh").to_string_lossy(), &bin.to_string_lossy()]);
            restart_as(&bin.to_string_lossy());
            None
        }
        "flatpak" => {
            // Not replaced from inside its sandbox: the bundle goes to the software center, which installs it over
            // this one.
            let Some(bundle) = ending(files, ".flatpak") else { return Some(tr(".flatpak bulunamadı")) };
            crate::files::open_file(&bundle.to_string_lossy());
            None
        }
        // (Android's installer asks the user; the new version starts in place of this one)
        #[cfg(target_os = "android")]
        "android" => {
            let Some(apk) = ending(files, ".apk") else { return Some(tr(".apk bulunamadı")) };
            let path = apk.to_string_lossy();
            let error = crate::android::bridge::call_string("Updater", "install", &[crate::android::bridge::Arg::Str(&path)])
                .unwrap_or_else(|| "installer failed".into());
            (!error.is_empty()).then_some(error)
        }
        _ => Some(tr("bu kurulum kendini güncelleyemiyor")),
    }
}

#[cfg(windows)]
pub(super) fn apply(kind: &str, files: &[PathBuf]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const DETACHED: u32 = 0x0000_0008 | 0x0800_0000; // DETACHED_PROCESS | CREATE_NO_WINDOW
    let Some(file) = files.first() else { return Some(tr("dosya bulunamadı")) };
    match kind {
        // Silent: it closes this Konrul, installs over it and starts the new one (installer.nsi).
        "windows-installer" => match std::process::Command::new(file).arg("/S").creation_flags(DETACHED).spawn() {
            Ok(_) => None,
            Err(_) => Some(tr("kurulum başlatılamadı")),
        },
        // PowerShell waits for this process, unpacks the zip over its folder and starts it again.
        "windows-zip" => {
            let exe = std::env::current_exe().unwrap_or_default();
            let dir = exe.parent().map(|d| d.to_path_buf()).unwrap_or_default();
            let ps = format!(
                "$p={pid}; while (Get-Process -Id $p -ErrorAction SilentlyContinue) {{ Start-Sleep -Milliseconds 200 }}; \
                 $t=Join-Path $env:TEMP 'konrul-update'; Remove-Item -Recurse -Force $t -ErrorAction SilentlyContinue; \
                 Expand-Archive -Force -LiteralPath '{zip}' -DestinationPath $t; \
                 $s=(Get-ChildItem $t -Directory | Select-Object -First 1).FullName; if (-not $s) {{ $s=$t }}; \
                 Copy-Item -Recurse -Force (Join-Path $s '*') '{dir}'; \
                 Start-Process -FilePath '{exe}' -ArgumentList '--background'",
                pid = std::process::id(),
                zip = file.display(),
                dir = dir.display(),
                exe = dir.join("konrul.exe").display(),
            );
            match std::process::Command::new("powershell")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-Command", &ps])
                .creation_flags(DETACHED)
                .spawn()
            {
                Ok(_) => None,
                Err(_) => Some(tr("güncelleme başlatılamadı")),
            }
        }
        _ => Some(tr("bu kurulum kendini güncelleyemiyor")),
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) fn apply(_kind: &str, _files: &[PathBuf]) -> Option<String> {
    Some(tr("bu kurulum kendini güncelleyemiyor"))
}
