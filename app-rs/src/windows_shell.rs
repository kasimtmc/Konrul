//! Windows' Explorer (the C++ app's registerShell, registerShellPackage, unregisterShell and its Windows
//! start-at-login): "Konrul ile gönder" on files and folders and "Konrul'dan yapıştır" on a folder or the desktop's
//! empty space (the classic menu, HKCU), Konrul in "Send to", and Windows 11's new menu, which shows only a package's
//! commands: the sparse package (shell\konrul-shell.msix signed, else shell\AppxManifest.xml in Developer Mode) gives
//! the install folder that identity, for konrul_shell.dll's commands. All per user: no administrator.
//!
//! The registry is written each start (kept pointing at this .exe); the slower parts (a PowerShell run each: the Send
//! To shortcut, the package) only when the folder or the version changed (HKCU\Software\Konrul's ShellPackage and
//! ShellLinks stamps), on a thread.

#![cfg(windows)]

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyValueW, RegDeleteTreeW, RegDeleteValueW, RegGetValueW, RegSetValueExW,
};

const KONRUL_KEY: &str = "Software\\Konrul";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// The value the login start keeps (AirLink's name: the C++ app's, which this one replaces in place).
const RUN_VALUE: &str = "AirLink";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_string(root: HKEY, key: &str, name: Option<&str>, value: &str) {
    let (key, value) = (wide(key), wide(value));
    let name = name.map(wide);
    let mut h: HKEY = std::ptr::null_mut();
    // SAFETY: valid NUL-terminated strings and an out pointer; the key closed after.
    unsafe {
        if RegCreateKeyExW(root, key.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE, std::ptr::null(), &mut h, std::ptr::null_mut())
            != ERROR_SUCCESS
        {
            return;
        }
        RegSetValueExW(
            h,
            name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
            0,
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        );
        RegCloseKey(h);
    }
}

fn get_string(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buffer = vec![0u16; 2048];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: the buffer's size in bytes is given.
    let r = unsafe {
        RegGetValueW(root, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size)
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buffer[..len.min(buffer.len())]))
}

fn delete_tree(root: HKEY, key: &str) {
    let key = wide(key);
    // SAFETY: a NUL-terminated key name.
    unsafe { RegDeleteTreeW(root, key.as_ptr()) };
}

fn delete_value(key: &str, name: &str) {
    let (key, name) = (wide(key), wide(name));
    // SAFETY: NUL-terminated names.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
}

fn exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// Windows' build (the registry's: GetVersionEx and VerifyVersionInfo give an unmanifested program an older one).
fn windows_build() -> u32 {
    get_string(HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", "CurrentBuildNumber")
        .and_then(|b| b.trim().parse().ok())
        .unwrap_or(0)
}

/// A hidden PowerShell's script, waited for: whether it succeeded.
fn power_shell(script: &str) -> bool {
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success())
}

/// A PowerShell single-quoted string ('' is a quote).
fn quoted(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "''"))
}

/// The classic menu's entries, pointing at this .exe (each start: cheap).
fn register_menus(exe: &Path) {
    let exe_text = exe.display().to_string();
    let send = crate::i18n::tr("Konrul ile gönder");
    for kind in ["*", "Directory"] {
        let key = format!("Software\\Classes\\{kind}\\shell\\AirLink");
        set_string(HKEY_CURRENT_USER, &key, None, &send);
        set_string(HKEY_CURRENT_USER, &key, Some("Icon"), &format!("{exe_text},0"));
        set_string(HKEY_CURRENT_USER, &format!("{key}\\command"), None, &format!("\"{exe_text}\" --send \"%1\""));
    }
    // (on a folder's or the desktop's empty space, %V: the folder shown; and on a folder)
    let paste = crate::i18n::tr("Konrul'dan yapıştır");
    for (kind, arg) in [("Directory\\Background", "%V"), ("DesktopBackground", "%V"), ("Directory", "%1")] {
        let key = format!("Software\\Classes\\{kind}\\shell\\AirLinkPaste");
        set_string(HKEY_CURRENT_USER, &key, None, &paste);
        set_string(HKEY_CURRENT_USER, &key, Some("Icon"), &format!("{exe_text},0"));
        set_string(HKEY_CURRENT_USER, &format!("{key}\\command"), None, &format!("\"{exe_text}\" --paste-here \"{arg}\""));
    }
}

/// Konrul in Send To (all the selected files to one launch); AirLink's old shortcut goes.
fn register_send_to(exe: &Path) -> bool {
    let description = crate::i18n::tr("Konrul ile gönder").replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference='Stop'; $d=[Environment]::GetFolderPath('SendTo'); \
         Remove-Item -LiteralPath (Join-Path $d 'AirLink.lnk') -ErrorAction SilentlyContinue; \
         $s=(New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $d 'Konrul.lnk')); \
         $s.TargetPath={exe}; $s.Arguments='--send'; $s.Description='{description}'; $s.IconLocation={exe}+',0'; $s.Save()",
        exe = quoted(exe)
    );
    power_shell(&script)
}

/// Windows 11's new menu: the sparse package registered for this folder (the signed one where its certificate is
/// trusted, which the installer asks; else the manifest, which Windows takes in Developer Mode only).
fn register_package(dir: &Path) -> bool {
    let (msix, manifest) = (dir.join("shell").join("konrul-shell.msix"), dir.join("shell").join("AppxManifest.xml"));
    let remove = "$ErrorActionPreference='Stop'; Get-AppxPackage com.plyg.AirLink.Shell | Remove-AppxPackage; ";
    let external = quoted(dir);
    if msix.is_file()
        && power_shell(&format!("{remove}Add-AppxPackage -Path {} -ExternalLocation {external} -ForceUpdateFromAnyVersion", quoted(&msix)))
    {
        return true;
    }
    manifest.is_file()
        && power_shell(&format!(
            "{remove}Add-AppxPackage -Register {} -ExternalLocation {external} -ForceUpdateFromAnyVersion",
            quoted(&manifest)
        ))
}

/// The app was called AirLink until 0.5.6 (airlink.exe in Programs\AirLink; the C++ app's moveFromAirLink): the zip's
/// airlink.exe, which started this one for AirLink's updater, and AirLink's shell extension left beside it go; the
/// phone apps' icons move to Konrul's folder; once (HKCU\Software\Konrul's FromAirLink), the phone apps' shortcuts
/// AirLink made (the Start menu's AirLink folder, the desktop) are pointed at this .exe and their icons' new folder,
/// the Start menu's moved to a Konrul folder, and AirLink's registry key goes.
fn move_from_airlink(exe: &Path, dir: &Path) {
    // (airlink.exe has ended by now, or soon)
    let launcher = dir.join("airlink.exe");
    for _ in 0..20 {
        if !launcher.exists() || std::fs::remove_file(&launcher).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // (Explorer may hold the shell extension loaded: then it goes at the next restart, where Windows lets it)
    for name in ["airlink_shell.dll", "airlink_shell.old"] {
        let dll = dir.join(name);
        if dll.exists() && std::fs::remove_file(&dll).is_err() {
            let path = wide(&dll.display().to_string());
            // SAFETY: a NUL-terminated path; no new name (deleted at the restart).
            unsafe { MoveFileExW(path.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let (old, new) = (local.join("AirLink").join("app-icons"), local.join("Konrul").join("app-icons"));
        if old.is_dir() && !new.exists() {
            let _ = std::fs::create_dir_all(local.join("Konrul"));
            if std::fs::rename(&old, &new).is_ok() {
                let _ = std::fs::remove_dir(local.join("AirLink")); // (when empty)
            }
        }
    }
    if get_string(HKEY_CURRENT_USER, KONRUL_KEY, "FromAirLink").as_deref() == Some("1") {
        return;
    }
    // (a link whose target is airlink.exe: written again at $to, pointing at this .exe)
    let script = format!(
        "$w=New-Object -ComObject WScript.Shell; $exe={exe}; \
         function Fix($link, $to) {{ $s=$w.CreateShortcut($link); \
           if ([IO.Path]::GetFileName($s.TargetPath) -ine 'airlink.exe') {{ return }}; \
           if ($to -ne $link) {{ New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null; Copy-Item -LiteralPath $link $to -Force; $s=$w.CreateShortcut($to) }}; \
           $s.TargetPath=$exe; $s.IconLocation=$s.IconLocation.Replace('\\AirLink\\app-icons\\', '\\Konrul\\app-icons\\'); $s.Save(); \
           if ($to -ne $link) {{ Remove-Item -LiteralPath $link }} }}; \
         $p=[Environment]::GetFolderPath('Programs'); $old=Join-Path $p 'AirLink'; \
         if (Test-Path -LiteralPath $old) {{ Get-ChildItem -LiteralPath $old -Filter *.lnk | ForEach-Object {{ Fix $_.FullName (Join-Path (Join-Path $p 'Konrul') $_.Name) }}; \
           if (-not (Get-ChildItem -LiteralPath $old -Force)) {{ Remove-Item -LiteralPath $old }} }}; \
         Get-ChildItem -LiteralPath ([Environment]::GetFolderPath('Desktop')) -Filter *.lnk | ForEach-Object {{ Fix $_.FullName $_.FullName }}",
        exe = quoted(exe)
    );
    if power_shell(&script) {
        // (the shell package's stamp; the installer's own went with it)
        delete_tree(HKEY_CURRENT_USER, "Software\\AirLink");
        set_string(HKEY_CURRENT_USER, KONRUL_KEY, Some("FromAirLink"), "1");
    }
}

/// At the start of the installed Konrul (not a test copy, nor headless): Explorer's entries kept pointing at it.
pub fn register() {
    if std::env::var_os("KONRUL_TEST").is_some() || std::env::var_os("KOMPOZ_HEADLESS").is_some() {
        return;
    }
    let Some(exe) = exe() else { return };
    let Some(dir) = exe.parent().map(Path::to_path_buf) else { return };
    register_menus(&exe);
    if start_at_login() {
        set_start_at_login(true); // (kept pointing at this .exe)
    }
    let stamp = format!("{}|{}", dir.display(), crate::model::settings::release_version());
    std::thread::spawn(move || {
        move_from_airlink(&exe, &dir);
        if get_string(HKEY_CURRENT_USER, KONRUL_KEY, "ShellLinks").as_deref() != Some(stamp.as_str()) && register_send_to(&exe) {
            set_string(HKEY_CURRENT_USER, KONRUL_KEY, Some("ShellLinks"), &stamp);
        }
        // (the new menu: Windows 11, with konrul_shell.dll beside the .exe)
        let wanted = windows_build() >= 22000 && dir.join("konrul_shell.dll").is_file();
        if wanted
            && get_string(HKEY_CURRENT_USER, KONRUL_KEY, "ShellPackage").as_deref() != Some(stamp.as_str())
            && register_package(&dir)
        {
            set_string(HKEY_CURRENT_USER, KONRUL_KEY, Some("ShellPackage"), &stamp);
        }
    });
}

/// `konrul --unregister` (the uninstaller's): Explorer's entries, the package and the login start taken away.
pub fn unregister() {
    power_shell("Get-AppxPackage com.plyg.AirLink.Shell | Remove-AppxPackage");
    for name in ["ShellPackage", "ShellLinks"] {
        delete_value(KONRUL_KEY, name);
    }
    delete_value("Software\\AirLink", "ShellPackage");
    for kind in ["*", "Directory"] {
        delete_tree(HKEY_CURRENT_USER, &format!("Software\\Classes\\{kind}\\shell\\AirLink"));
    }
    for kind in ["Directory\\Background", "DesktopBackground", "Directory"] {
        delete_tree(HKEY_CURRENT_USER, &format!("Software\\Classes\\{kind}\\shell\\AirLinkPaste"));
    }
    power_shell(
        "$d=[Environment]::GetFolderPath('SendTo'); foreach ($n in 'Konrul.lnk','AirLink.lnk') { \
         Remove-Item -LiteralPath (Join-Path $d $n) -ErrorAction SilentlyContinue }",
    );
    set_start_at_login(false);
}

// ---- Windows' share sheet ---------------------------------------------------------------------------------------

/// A launch by Windows' share sheet (the sparse package's share target, "Konrul" among the apps to share to): the
/// shared files' paths, Windows told the share is done. None for any other launch (or one without the package's
/// identity, where there is nothing to ask). Items without a path of their own (virtual ones) are left out.
pub fn shared_files() -> Option<Vec<String>> {
    use windows::ApplicationModel::Activation::{ActivationKind, ShareTargetActivatedEventArgs};
    use windows::ApplicationModel::AppInstance;
    use windows::ApplicationModel::DataTransfer::StandardDataFormats;
    use windows::core::Interface;
    let args = AppInstance::GetActivatedEventArgs().ok()?;
    if args.Kind().ok()? != ActivationKind::ShareTarget {
        return None;
    }
    let operation = args.cast::<ShareTargetActivatedEventArgs>().ok()?.ShareOperation().ok()?;
    let mut paths = Vec::new();
    if let Ok(data) = operation.Data() {
        if StandardDataFormats::StorageItems().and_then(|f| data.Contains(&f)).unwrap_or(false) {
            if let Ok(items) = data.GetStorageItemsAsync().and_then(|a| a.join()) {
                for item in items {
                    if let Ok(path) = item.Path() {
                        if !path.is_empty() {
                            paths.push(path.to_string());
                        }
                    }
                }
            }
        }
    }
    let _ = operation.ReportCompleted();
    Some(paths)
}

// ---- Starting at login (HKCU's Run key) --------------------------------------------------------------------------

pub fn start_at_login() -> bool {
    get_string(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE).is_some()
}

pub fn set_start_at_login(on: bool) {
    match exe() {
        Some(exe) if on => set_string(HKEY_CURRENT_USER, RUN_KEY, Some(RUN_VALUE), &format!("\"{}\" --background", exe.display())),
        _ => {
            let (key, name) = (wide(RUN_KEY), wide(RUN_VALUE));
            let mut h: HKEY = std::ptr::null_mut();
            // SAFETY: NUL-terminated names; the key closed after.
            unsafe {
                if RegCreateKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE, std::ptr::null(), &mut h, std::ptr::null_mut())
                    == ERROR_SUCCESS
                {
                    RegDeleteValueW(h, name.as_ptr());
                    RegCloseKey(h);
                }
            }
        }
    }
}
