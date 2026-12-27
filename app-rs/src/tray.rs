//! The tray icon and its panel's helpers (the C++ app's ui_common.hpp and tray_icon.hpp).

use crate::i18n::{fill, tr};
use crate::model::{human_size, PhoneBattery, Transfer};
use kompoz::prelude::*;

/// The tray icon's states: 0 starting, 1 connected, 2 no devices, 3 paused, 4 error, 5 received (a blink).
pub const TRAY_STARTING: i32 = 0;
pub const TRAY_CONNECTED: i32 = 1;
pub const TRAY_NO_DEVICES: i32 = 2;
pub const TRAY_PAUSED: i32 = 3;
pub const TRAY_ERROR: i32 = 4;
pub const TRAY_RECEIVED: i32 = 5;

/// packaging/linux/airlink.svg drawn at 64 px (rsvg-convert -w 64 -h 64).
pub const TRAY_PNG: &[u8] = include_bytes!("../assets/tray-icon.png");

/// Konrul's icon (its windows', and what its notifications show where no icon is installed under its id).
pub fn app_icon() -> ImageBitmap {
    decode_to_image_bitmap(TRAY_PNG).expect("the tray icon's PNG")
}

/// The tray icon in its state's color: the white link mark and the disc's soft edge kept, its blue tinted.
pub fn status_tray_icon(status: i32) -> ImageBitmap {
    let base = decode_to_image_bitmap(TRAY_PNG).expect("the tray icon's PNG");
    let color: [i32; 3] = match status {
        TRAY_CONNECTED => [22, 163, 74],
        TRAY_NO_DEVICES => [217, 119, 6],
        TRAY_PAUSED => [107, 114, 128],
        TRAY_ERROR => [220, 38, 38],
        TRAY_RECEIVED => [147, 51, 234],
        _ => [37, 99, 235],
    };
    let mut rgba = (*base.pixels()).clone();
    for px in rgba.chunks_exact_mut(4) {
        if px[3] == 0 {
            continue;
        }
        let white = ((px[0] as i32 - 37) * 255 / 218).clamp(0, 255);
        for c in 0..3 {
            px[c] = ((color[c] * (255 - white) + 255 * white + 127) / 255) as u8;
        }
    }
    ImageBitmap::from_pixels(base.width(), base.height(), rgba).unwrap_or(base)
}

/// A transfer's line under its device in the tray panel: "3 dosya · 12 MB / 40 MB · %30".
pub fn tray_transfer_line(t: &Transfer) -> String {
    let files = if t.file_count == 1 { tr("1 dosya") } else { fill(&tr("{} dosya"), &[t.file_count.to_string()]) };
    if t.waiting {
        return files + " · " + &tr("onay bekleniyor");
    }
    if t.total <= 0 {
        return files;
    }
    format!("{files} · {} / {} · %{}", human_size(t.done), human_size(t.total), (t.fraction() * 100.0) as i32)
}

/// "%80 · şarj oluyor"; "" when not known.
pub fn battery_text(b: &PhoneBattery) -> String {
    if b.level < 0 {
        return String::new();
    }
    format!("%{}", b.level) + &if b.charging { tr(" · şarj oluyor") } else { String::new() }
}

/// A name's first letters for an avatar ("Ali Veli" → "AV"); "" for a number.
pub fn initials(title: &str) -> String {
    let mut out = String::new();
    for word in title.split(' ').filter(|w| !w.is_empty()) {
        let c = word.chars().next().unwrap();
        if out.is_empty() && (c.is_ascii_digit() || c == '+' || c == '(') {
            return String::new();
        }
        out.push(match c {
            'i' => 'İ',
            'ı' => 'I',
            c => c.to_uppercase().next().unwrap_or(c),
        });
        if out.chars().count() == 2 {
            break;
        }
    }
    out
}

/// The first letter of a name, for an avatar ("?" for none).
pub fn initial(name: &str) -> String {
    name.chars().next().map(String::from).unwrap_or_else(|| "?".into())
}

/// A call's length: "42 sn", "3 dk 07 sn".
pub fn duration(seconds: i64) -> String {
    if seconds < 60 {
        return fill(&tr("{} sn"), &[seconds.to_string()]);
    }
    fill(&tr("{} dk {} sn"), &[(seconds / 60).to_string(), format!("{:02}", seconds % 60)])
}

pub fn call_type_label(t: &str) -> String {
    tr(match t {
        "incoming" => "Gelen",
        "outgoing" => "Giden",
        "missed" => "Cevapsız",
        "rejected" => "Reddedildi",
        _ => "Arama",
    })
}

/// Ms since the epoch.
pub fn now_ms() -> i64 {
    crate::model::state::now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icon_takes_its_color() {
        let blue = status_tray_icon(TRAY_STARTING);
        let green = status_tray_icon(TRAY_CONNECTED);
        assert_eq!((green.width(), green.height()), (64, 64));
        // the disc's blue where the link mark isn't: green there now
        let (b, g) = (blue.pixels(), green.pixels());
        let i = (8 * 64 + 32) * 4;
        assert!(b[i + 3] > 0, "an opaque pixel of the disc");
        assert!(g[i + 1] > g[i + 2], "{:?} is green", &g[i..i + 4]);
    }

    #[test]
    fn initials_of_names() {
        assert_eq!(initials("ali veli"), "AV");
        assert_eq!(initials("ışık"), "I");
        assert_eq!(initials("+90 555"), "");
        assert_eq!(initials("Kasım Atmaca Bey"), "KA");
    }
}

/// A call's route change's body.
pub fn route_body(route: &str) -> String {
    serde_json::json!({ "route": route }).to_string()
}

/// The short answers a ringing call can be turned down with (an SMS).
pub fn quick_replies() -> Vec<String> {
    ["Şu an konuşamıyorum, sonra ararım.", "Toplantıdayım, birazdan dönerim.", "Yoldayım, sonra ararım.", "Mesaj atar mısın?"]
        .iter()
        .map(|t| tr(t))
        .collect()
}

/// A call's route as said.
pub fn route_label(route: &str) -> String {
    match route {
        "speaker" => tr("Hoparlör"),
        "bluetooth" => "Bluetooth".into(),
        "wired" => tr("Kablolu kulaklık"),
        "streaming" => tr("Akış"),
        _ => tr("Ahize"),
    }
}

/// A call's keypad, by rows.
pub fn keypad_rows() -> Vec<Vec<String>> {
    [["1", "2", "3"], ["4", "5", "6"], ["7", "8", "9"], ["*", "0", "#"]].iter().map(|r| r.iter().map(|k| k.to_string()).collect()).collect()
}

/// A call's time since `since` (ms), "04:05" or "1:04:05".
pub fn elapsed(since: i64, now: i64) -> String {
    let s = ((now - since) / 1000).max(0);
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

/// A call's state as said: on hold, dialing, or talking.
pub fn call_state_label(c: crate::model::ActiveCall) -> String {
    if c.held || c.state == "held" {
        tr("Beklemede")
    } else if c.state == "dialing" {
        tr("Aranıyor")
    } else {
        tr("Görüşmede")
    }
}

/// Where Konrul tells the Plasma panel widget how it is (`$XDG_RUNTIME_DIR/airlink.status`, a Flatpak's under its own
/// app folder; a test copy's in its data folder, not to change the real one's).
#[cfg(target_os = "linux")]
fn status_path() -> Option<std::path::PathBuf> {
    if std::env::var_os("KONRUL_TEST").is_some() {
        return std::env::var_os("KONRUL_DATA_DIR").map(|d| std::path::PathBuf::from(d).join("airlink.status"));
    }
    let mut dir = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty())?);
    if let Ok(app) = std::env::var("FLATPAK_ID") {
        if !app.is_empty() {
            dir = dir.join("app").join(app);
            let _ = std::fs::create_dir_all(&dir);
        }
    }
    Some(dir.join("airlink.status"))
}

/// The Plasma panel widget's status (the C++ app's publishStatus): the icon's state ("connected", "nodevices",
/// "paused", "error", "starting"), its tooltip and how many things came, a line each; the widget colors its icon so.
pub fn publish_status(status: &str, tooltip: &str, received: i32) {
    #[cfg(target_os = "linux")]
    if let Some(path) = status_path() {
        let temp = path.with_extension("status.tmp");
        if std::fs::write(&temp, format!("{status}\n{tooltip}\n{received}\n")).is_ok() {
            let _ = std::fs::rename(&temp, &path);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (status, tooltip, received);
}

/// Konrul ends: the widget's status goes (the widget shows Konrul as not running).
pub fn clear_status() {
    #[cfg(target_os = "linux")]
    if let Some(path) = status_path() {
        let _ = std::fs::remove_file(path);
    }
}

/// A phone's ground under the screens, plyGround's (as Sergi's, blurred in the file): deep dark tones (a teal and a warm glow at its edges) for a dark theme, soft
/// blurred colours (pale sky, sea green, a warm sand) for a light one.
pub const GROUND_NIGHT_JPG: &[u8] = include_bytes!("../assets/ground-night.jpg");
pub const GROUND_DAY_JPG: &[u8] = include_bytes!("../assets/ground-day.jpg");

/// The phone's ground for a dark theme or a light one (decoded once).
pub fn phone_ground(dark: bool) -> ImageBitmap {
    thread_local! {
        static NIGHT: std::cell::OnceCell<ImageBitmap> = const { std::cell::OnceCell::new() };
        static DAY: std::cell::OnceCell<ImageBitmap> = const { std::cell::OnceCell::new() };
    }
    let bytes = if dark { GROUND_NIGHT_JPG } else { GROUND_DAY_JPG };
    let get = |cell: &std::cell::OnceCell<ImageBitmap>| cell.get_or_init(|| decode_to_image_bitmap(bytes).expect("the phone's ground picture")).clone();
    if dark { NIGHT.with(get) } else { DAY.with(get) }
}
