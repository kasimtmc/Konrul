//! Files on this computer as the screens use them: what kind a file is, opening and showing it, the history's lines,
//! and the search's matching (the C++ app's ui_common.hpp and platform_desktop.cpp).

use crate::i18n::{english, fill, tr};
use crate::model::{human_size, FileRecord};

/// A file's kind by its extension: 0 other, 1 image, 2 video, 3 pdf, 4 document, 5 sheet, 6 slides, 7 archive,
/// 8 audio, 9 code, 10 text, 11 android, 12 program, 13 disc, 14 book.
pub fn file_kind(name: &str) -> i32 {
    let Some((_, ext)) = name.rsplit_once('.') else { return 0 };
    let ext = ext.to_lowercase();
    const TABLE: &[(i32, &[&str])] = &[
        (2, &["mp4", "m4v", "mov", "mkv", "webm", "avi", "3gp", "wmv", "flv", "mpg", "mpeg", "ts"]),
        (1, &["jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif", "avif", "svg", "ico", "raw", "dng", "psd"]),
        (3, &["pdf"]),
        (4, &["doc", "docx", "odt", "rtf", "pages"]),
        (5, &["xls", "xlsx", "ods", "csv", "tsv", "numbers"]),
        (6, &["ppt", "pptx", "odp", "key"]),
        (7, &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab"]),
        (8, &["mp3", "wav", "flac", "ogg", "opus", "m4a", "aac", "wma", "mid", "midi"]),
        (9, &["c", "cc", "cpp", "h", "hpp", "rs", "py", "js", "ts", "tsx", "jsx", "java", "kt", "go", "cs", "php", "rb", "swift",
              "sh", "html", "css", "json", "xml", "yaml", "yml", "toml", "sql", "lua", "dart", "ino"]),
        (10, &["txt", "md", "log", "ini", "cfg", "conf", "srt"]),
        (11, &["apk", "aab", "xapk", "apks"]),
        (12, &["exe", "msi", "msix", "appx", "deb", "rpm", "appimage", "flatpak", "dmg", "pkg", "bat", "cmd", "jar"]),
        (13, &["iso", "img", "vhd", "vhdx", "vmdk", "qcow2"]),
        (14, &["epub", "mobi", "azw3", "djvu", "fb2"]),
    ];
    TABLE.iter().find(|(_, exts)| exts.contains(&ext.as_str())).map_or(0, |(k, _)| *k)
}

/// The kind's own color (as file managers color them), ARGB (a `Long`, as `Color(0xFF…)`).
pub fn file_kind_argb(name: &str) -> i64 {
    let argb: u32 = match file_kind(name) {
        3 => 0xFFE53935,
        4 => 0xFF1E88E5,
        5 => 0xFF43A047,
        6 => 0xFFFB8C00,
        7 => 0xFF8D6E63,
        8 => 0xFF8E24AA,
        9 => 0xFF00897B,
        10 => 0xFF78909C,
        11 => 0xFF7CB342,
        12 => 0xFF546E7A,
        13 => 0xFF6D4C41,
        14 => 0xFFD81B60,
        _ => 0xFF757575,
    };
    argb as i64
}

/// Whether the kind has a color of its own (false: the theme's).
pub fn has_file_kind_color(name: &str) -> bool {
    !matches!(file_kind(name), 0 | 1 | 2)
}

/// Whether the file shows its own picture (an image loaded small).
pub fn shows_own_picture(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| matches!(e.to_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp" | "bmp"))
}

fn fold_case(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'İ' => 'i',
            'I' => 'ı',
            c => c.to_lowercase().next().unwrap_or(c),
        })
        .collect()
}

/// A search's match: case and Turkish's i/ı folded.
pub fn matches_query(label: &str, query: &str) -> bool {
    let (l, q) = (fold_case(label), fold_case(query));
    l.contains(&q) || l.replace('ı', "i").contains(&q.replace('ı', "i"))
}

/// The first http(s) link in a text, or "".
pub fn first_link(text: &str) -> String {
    let at = text.find("https://").or_else(|| text.find("http://"));
    at.map_or(String::new(), |at| text[at..].split(char::is_whitespace).next().unwrap_or("").to_string())
}

/// A history line: "Xiaomi cihazından · 23 Ara 14:05 · 3.4 MB".
pub fn file_line(f: &FileRecord, exists: bool) -> String {
    const MONTHS: [&str; 12] = ["Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara"];
    const MONTHS_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (day, month, hour, minute) = local_time(f.time);
    let when = format!("{day} {} {hour:02}:{minute:02}", if english() { MONTHS_EN } else { MONTHS }[month as usize % 12]);
    let who = if f.peer_name.is_empty() { tr("Bir cihaz") } else { f.peer_name.clone() };
    let line = fill(&tr(if f.incoming { "{} cihazından" } else { "{} cihazına" }), &[who]) + " · " + &when;
    if !exists {
        return line + " · " + &tr(if f.is_uri() { "dosyaya artık erişilemiyor" } else { "dosya artık yok" });
    }
    if f.size > 0 { line + " · " + &human_size(f.size) } else { line }
}

/// "14:05" today, "27.11" another day.
pub fn short_date(ms: i64) -> String {
    let (d, m, h, min) = local_time(ms);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let (nd, nm, _, _) = local_time(now);
    if (d, m) == (nd, nm) && (now - ms).abs() < 86_400_000 * 2 { format!("{h:02}:{min:02}") } else { format!("{d:02}.{:02}", m + 1) }
}

/// (day, month 0–11, hour, minute) of ms since the epoch, in the local time zone.
fn local_time(ms: i64) -> (i32, i32, i32, i32) {
    #[cfg(unix)]
    {
        let t: libc::time_t = (ms / 1000) as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { !libc::localtime_r(&t, &mut tm).is_null() } {
            return (tm.tm_mday, tm.tm_mon, tm.tm_hour, tm.tm_min);
        }
    }
    let s = ms / 1000;
    (1, 0, ((s / 3600) % 24) as i32, ((s / 60) % 60) as i32)
}

/// "2026-11-29 14.05" of ms since the epoch, in the local time zone (UTC where it isn't known).
pub fn local_stamp(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    #[cfg(unix)]
    {
        let t: libc::time_t = secs as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { !libc::localtime_r(&t, &mut tm).is_null() } {
            return format!("{:04}-{:02}-{:02} {:02}.{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min);
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
        // (100 ns steps since 1601)
        let ticks = (secs + 11_644_473_600) as u64 * 10_000_000;
        let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let (mut utc, mut local): (SYSTEMTIME, SYSTEMTIME) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        if unsafe { FileTimeToSystemTime(&ft, &mut utc) != 0 && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0 } {
            return format!("{:04}-{:02}-{:02} {:02}.{:02}", local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute);
        }
    }
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // (days since 1970-01-01 to a civil date: Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}.{:02}", rest / 3600, rest / 60 % 60)
}

/// Moves a file or folder to the trash (gio on Linux, the Recycle Bin on Windows).
pub fn move_to_trash(path: &std::path::Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("gio").arg("trash").arg("--").arg(path).status().is_ok_and(|s| s.success())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW};
        // (a list ended by two NULs)
        let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
        let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16;
        unsafe { SHFileOperationW(&mut op) == 0 && op.fAnyOperationsAborted == 0 }
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = path;
        false
    }
}

/// Text for the clipboard, marked as a password when `sensitive` (the password managers' hint: clipboard managers
/// keep it out of their history), as the C++ app's putOnClipboard.
pub fn text_clip(text: &str, sensitive: bool) -> kompoz::ui::clipboard::ClipEntry {
    use kompoz::ui::clipboard::{ClipEntry, ClipItem};
    let plain = ClipEntry::with_plain_text(text);
    ClipEntry::with_metadata(vec![ClipItem::with_text(text)], plain.clip_metadata().clone().with_sensitive(sensitive))
}

pub fn file_exists(path: &str) -> bool {
    // (Android: a picked document's content:// address, readable still?)
    #[cfg(target_os = "android")]
    if path.starts_with("content://") {
        return crate::android::bridge::call_bool("MainActivity", "uriReadable", &[crate::android::bridge::Arg::Str(path)]);
    }
    std::path::Path::new(path).exists()
}

#[cfg(any(target_os = "linux", windows))]
fn spawn(args: &[&str]) {
    let _ = std::process::Command::new(args[0]).args(&args[1..]).spawn();
}

/// Opens the file in its app.
pub fn open_file(path: &str) {
    if path.is_empty() {
        return;
    }
    #[cfg(target_os = "android")]
    crate::android::bridge::call_void("MainActivity", "openFile", &[crate::android::bridge::Arg::Str(path)]);
    #[cfg(target_os = "linux")]
    spawn(&["xdg-open", path]);
    #[cfg(windows)]
    spawn(&["explorer.exe", path]);
}

/// Shows the file in the file manager, selected (its folder if it is gone).
pub fn show_in_folder(path: &str) {
    if path.is_empty() {
        return;
    }
    let file = std::path::Path::new(path);
    #[cfg(target_os = "android")]
    {
        let _ = file;
        crate::android::bridge::call_void("MainActivity", "showInFolder", &[crate::android::bridge::Arg::Str(path)]);
    }
    #[cfg(target_os = "linux")]
    {
        if file.exists() {
            let mut uri = String::from("file://");
            for b in path.bytes() {
                if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
                    uri.push(b as char);
                } else {
                    uri += &format!("%{b:02X}");
                }
            }
            spawn(&["gdbus", "call", "--session", "--dest", "org.freedesktop.FileManager1", "--object-path",
                    "/org/freedesktop/FileManager1", "--method", "org.freedesktop.FileManager1.ShowItems", &format!("['{uri}']"), ""]);
        } else if let Some(parent) = file.parent() {
            spawn(&["xdg-open", &parent.display().to_string()]);
        }
    }
    #[cfg(windows)]
    spawn(&["explorer.exe", &format!("/select,\"{}\"", file.display())]);
}

/// A phone's share sheet (none on a computer).
pub fn share_with_apps(path: &str) {
    #[cfg(target_os = "android")]
    crate::android::bridge::call_bool("MainActivity", "shareWithApps", &[crate::android::bridge::Arg::Str(path)]);
    #[cfg(not(target_os = "android"))]
    let _ = path;
}

/// Android: files that came, changed or went in the shared storage, told to the media store (gallery, music and file
/// apps see them; gone ones leave it). Nothing elsewhere.
pub fn media_changed(paths: &[String]) {
    #[cfg(target_os = "android")]
    if !paths.is_empty() {
        crate::android::bridge::call_void("MainActivity", "mediaChanged", &[crate::android::bridge::Arg::Strs(paths)]);
    }
    #[cfg(not(target_os = "android"))]
    let _ = paths;
}

/// Android: a copy made for sending (a picked document's, a shared one's: Staging) — its original's address and
/// name, the copy let go. None for a file of its own.
pub fn take_sent_original(path: &str) -> Option<(String, String)> {
    #[cfg(target_os = "android")]
    {
        use crate::android::bridge::{call_string, call_void, Arg};
        let origin = call_string("Staging", "originOf", &[Arg::Str(path)]).filter(|o| !o.is_empty())?;
        call_void("Staging", "release", &[Arg::Str(path)]);
        let (uri, name) = origin.split_once('\n')?;
        return Some((uri.to_string(), name.to_string()));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_folds_turkish_case() {
        assert!(matches_query("İSTANBUL.pdf", "istanbul"));
        assert!(matches_query("Işık.png", "işık") && matches_query("Işık.png", "IŞIK"));
        assert!(matches_query("Şubat Raporu", "şubat"));
        assert!(!matches_query("Rapor.pdf", "zip"));
    }

    #[test]
    fn link_and_kind() {
        assert_eq!(first_link("bak: https://plyground.org/konrul/ güzel"), "https://plyground.org/konrul/");
        assert_eq!(first_link("bağlantı yok"), "");
        assert_eq!(file_kind("Rapor.PDF"), 3);
        assert_eq!(file_kind("Yedek.tar.gz"), 7);
        assert_eq!(file_kind("README"), 0);
        assert!(shows_own_picture("a.JPG") && !shows_own_picture("a.gif"));
    }
}

/// A file:// link's path (its %XX decoded); none for any other link.
pub fn path_of_file_uri(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() + 0 && i + 2 <= bytes.len() - 1 {
            if let Ok(b) = u8::from_str_radix(&rest[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod uri_tests {
    use super::path_of_file_uri;

    #[test]
    fn file_links() {
        assert_eq!(path_of_file_uri("file:///home/k/a%20b.txt").as_deref(), Some("/home/k/a b.txt"));
        assert_eq!(path_of_file_uri("file://localhost/x%C4%B1").as_deref(), Some("/xı"));
        assert_eq!(path_of_file_uri("https://x/y"), None);
        assert_eq!(path_of_file_uri("file:///a%2"), Some("/a%2".into()));
    }
}

/// Whether a device can make a small picture of it (an image or a video).
pub fn phone_previewable(name: &str) -> bool {
    matches!(file_kind(name), 1 | 2)
}

pub fn is_video(name: &str) -> bool {
    file_kind(name) == 2
}

/// "1:05" for a video's length in ms.
pub fn video_length(ms: i64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// The folders from the storage's root to the one shown, for its path bar (a computer's root: its home folder).
pub fn phone_crumbs(d: &crate::model::types::PhoneDir, computer: bool) -> Vec<crate::model::types::PhoneEntry> {
    use crate::model::types::PhoneEntry;
    let root_name = if computer { tr("Ev klasörü") } else { tr("Dahili depolama") };
    let mut out = vec![PhoneEntry { name: root_name, path: d.root.clone(), dir: true, ..Default::default() }];
    if d.root.is_empty() || d.path.len() <= d.root.len() || !d.path.starts_with(&d.root) {
        return out;
    }
    let separator = if d.root.contains('\\') { "\\" } else { "/" };
    let mut at = d.root.clone();
    for name in d.path[d.root.len()..].split(['/', '\\']).filter(|n| !n.is_empty()) {
        at = format!("{at}{separator}{name}");
        out.push(PhoneEntry { name: name.into(), path: at.clone(), dir: true, ..Default::default() });
    }
    out
}

/// What a paste in Files takes from this computer's clipboard: copied text that is paths of files or folders
/// here, one a line, quoted or not (files copied in a file manager: the clipboard's file list, read in phone_files.kr).
pub fn copied_paths(text: &str) -> Vec<String> {
    if text.is_empty() || text.len() > 20000 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for line in text.lines() {
        let mut line = line.trim();
        if line.len() >= 2 && (line.starts_with('"') || line.starts_with('\'')) && line.ends_with(&line[..1]) {
            line = &line[1..line.len() - 1];
        }
        if line.is_empty() {
            continue;
        }
        let path = std::path::Path::new(line);
        if !path.is_absolute() || !path.exists() {
            return Vec::new();
        }
        out.push(line.to_string());
    }
    out
}

/// Dropped files' paths: as given, else their file:// links'.
pub fn dropped_paths(paths: Vec<String>, uris: Vec<String>) -> Vec<String> {
    if !paths.is_empty() {
        return paths;
    }
    uris.iter().filter_map(|u| path_of_file_uri(u)).collect()
}

/// "27.11.2026 14:05" of seconds since the epoch, in the local time zone.
pub fn full_date(seconds: i64) -> String {
    #[cfg(unix)]
    {
        let t: libc::time_t = seconds as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { !libc::localtime_r(&t, &mut tm).is_null() } {
            return format!("{:02}.{:02}.{} {:02}:{:02}", tm.tm_mday, tm.tm_mon + 1, tm.tm_year + 1900, tm.tm_hour, tm.tm_min);
        }
    }
    let (d, m, h, min) = local_time(seconds * 1000);
    format!("{d:02}.{:02} {h:02}:{min:02}", m + 1)
}

/// A device's file's line: "Klasör" or its size, and when it changed.
pub fn phone_entry_line(e: crate::model::types::PhoneEntry) -> String {
    format!("{} · {}", if e.dir { tr("Klasör") } else { human_size(e.size) }, full_date(e.mtime))
}

/// The last part of a path (a Windows one's too).
pub fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

/// The share window's title: "a.jpg gönderilsin" or "3 dosya gönderilsin".
pub fn share_title(files: Vec<String>) -> String {
    if files.len() == 1 {
        fill(&tr("{} gönderilsin"), &[file_name(&files[0])])
    } else {
        fill(&tr("{} dosya gönderilsin"), &[files.len().to_string()])
    }
}

#[cfg(test)]
mod clip_tests {
    #[test]
    fn password_marked() {
        let secret = super::text_clip("gizli", true);
        assert!(secret.clip_metadata().is_sensitive());
        assert_eq!(secret.read_plain_text().as_deref(), Some("gizli"));
        assert!(secret.clip_metadata().has_mime_type("text/plain"));
        assert!(!super::text_clip("açık", false).clip_metadata().is_sensitive());
    }
}
