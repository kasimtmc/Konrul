//! The settings the Settings screen switches, each in a small file of the data folder as the C++ app keeps it
//! (`clipboard-auto-send`, `share-files`, ...: "1" or "0").

use super::state::with as with_state;
use super::App;
use crate::i18n::tr;
use kompoz::prelude::*;
use super::types::DeviceSettings;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

struct Flag {
    file: &'static str,
    state: MutableState<bool>,
}

impl Flag {
    fn new(file: &'static str, default: bool) -> Self {
        Self { file, state: mutable_state_of(default) }
    }
}

struct Settings {
    clipboard_auto_send: Flag,
    share_files: Flag,
    battery_alerts: Flag,
    password_privacy: Flag,
    other_apps: Flag,
    proximity_lock: MutableState<bool>,
    proximity_delay: MutableState<i32>,
    /// A device's own settings where they differ from these (`device-settings.json`), and a count of their changes
    /// for what reads them.
    device_overrides: RefCell<BTreeMap<String, BTreeMap<String, bool>>>,
    device_changes: MutableState<i32>,
    /// What's new waits to be shown (once after an update).
    whats_new: MutableState<bool>,
}

thread_local! {
    static SETTINGS: Settings = Settings {
        clipboard_auto_send: Flag::new("clipboard-auto-send", true),
        share_files: Flag::new("share-files", false),
        battery_alerts: Flag::new("battery-alerts", true),
        password_privacy: Flag::new("password-privacy", true),
        other_apps: Flag::new("api-other-apps", false),
        proximity_lock: mutable_state_of(false),
        proximity_delay: mutable_state_of(60),
        device_overrides: RefCell::new(BTreeMap::new()),
        device_changes: mutable_state_of(0),
        whats_new: mutable_state_of(false),
    };
}

fn path(name: &str) -> Option<PathBuf> {
    let dir = with_state(|s| s.me.peek().data_dir);
    (!dir.is_empty()).then(|| PathBuf::from(dir).join(name))
}

pub(super) fn read(name: &str) -> Option<String> {
    std::fs::read_to_string(path(name)?).ok()
}

pub(super) fn write(name: &str, text: &str) {
    if let Some(p) = path(name) {
        let _ = std::fs::write(p, text);
    }
}

fn get(f: impl FnOnce(&Settings) -> &Flag) -> bool {
    SETTINGS.with(|s| f(s).state.value())
}

fn set(f: impl FnOnce(&Settings) -> &Flag, on: bool) {
    SETTINGS.with(|s| {
        let flag = f(s);
        flag.state.set(on);
        write(flag.file, if on { "1" } else { "0" });
    })
}

/// Reads the saved settings (as the state starts, once this device's data folder is known).
pub(crate) fn load() {
    load_device_settings();
    load_whats_new();
    SETTINGS.with(|s| {
        for flag in [&s.clipboard_auto_send, &s.share_files, &s.battery_alerts, &s.password_privacy, &s.other_apps] {
            if let Some(v) = read(flag.file).and_then(|t| t.split_whitespace().next().and_then(|w| w.parse::<i32>().ok())) {
                flag.state.set(v != 0);
            }
        }
        if let Some(t) = read("proximity-lock") {
            let mut words = t.split_whitespace().filter_map(|w| w.parse::<i32>().ok());
            if let Some(on) = words.next() {
                s.proximity_lock.set(on != 0);
                if let Some(d) = words.next().filter(|d| *d >= 10) {
                    s.proximity_delay.set(d);
                }
            }
        }
    });
    if let Some(p) = path("language") {
        crate::i18n::load_language_setting(p);
    }
    if let (Some(theme), Some(colors)) = (path("theme"), path("system-colors")) {
        crate::theme::load_theme_settings(theme, colors);
    }
}

impl App {
    pub fn clipboard_auto_send(&self) -> bool {
        get(|s| &s.clipboard_auto_send)
    }
    pub fn set_clipboard_auto_send(&self, on: bool) {
        set(|s| &s.clipboard_auto_send, on)
    }
    pub fn share_files(&self) -> bool {
        get(|s| &s.share_files)
    }
    pub fn set_share_files(&self, on: bool) {
        set(|s| &s.share_files, on);
        if !on {
            super::serve_files::drop_lists(); // (the lists devices were paging through)
        }
    }
    pub fn battery_alerts(&self) -> bool {
        get(|s| &s.battery_alerts)
    }
    pub fn set_battery_alerts(&self, on: bool) {
        set(|s| &s.battery_alerts, on)
    }
    pub fn password_privacy(&self) -> bool {
        get(|s| &s.password_privacy)
    }
    pub fn set_password_privacy(&self, on: bool) {
        set(|s| &s.password_privacy, on)
    }
    pub fn other_apps(&self) -> bool {
        get(|s| &s.other_apps)
    }
    pub fn set_other_apps(&self, on: bool) {
        set(|s| &s.other_apps, on);
        if !on {
            // (questions waiting go: their apps hear apps_disabled next time)
            with_state(|s| {
                for p in s.prompts.peek().into_iter().filter(|p| p.is_app) {
                    s.remove_prompt(p.request_id);
                    super::notify::prompt_gone(p.request_id);
                }
            });
        }
    }
    pub fn proximity_lock(&self) -> bool {
        SETTINGS.with(|s| s.proximity_lock.value())
    }
    pub fn proximity_delay(&self) -> i32 {
        SETTINGS.with(|s| s.proximity_delay.value())
    }
    pub fn set_proximity_lock(&self, on: bool, delay_seconds: i32) {
        SETTINGS.with(|s| {
            s.proximity_lock.set(on);
            s.proximity_delay.set(delay_seconds.max(10));
            write("proximity-lock", &format!("{} {}", on as i32, s.proximity_delay.peek()));
        });
        PROXIMITY.with(|p| p.set((false, 0))); // (armed again as a phone is seen)
        with_state(check_proximity);
    }
}

// ---- Starting at login (Linux: XDG autostart) --------------------------------------------------

#[cfg(target_os = "linux")]
pub(crate) fn autostart_file() -> PathBuf {
    // (a Flatpak's XDG_CONFIG_HOME is its own, under ~/.var/app: the host's autostart is ~/.config's)
    let config = if std::env::var_os("FLATPAK_ID").is_some() { None } else { std::env::var_os("XDG_CONFIG_HOME") };
    let dir = config.filter(|c| !c.is_empty()).map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
    });
    dir.join("autostart").join("dev.airlink.AirLink.desktop")
}

/// Whether this copy can start at login: not headless, and not a test copy (beside the installed Konrul, whose
/// autostart entry this would take).
pub fn can_start_at_login() -> bool {
    (cfg!(target_os = "linux") || cfg!(windows))
        && std::env::var_os("KOMPOZ_HEADLESS").is_none()
        && std::env::var_os("KONRUL_TEST").is_none()
}

pub fn start_at_login() -> bool {
    #[cfg(target_os = "linux")]
    return autostart_file().exists();
    #[cfg(windows)]
    return crate::windows_shell::start_at_login();
    #[cfg(not(any(target_os = "linux", windows)))]
    false
}

pub fn set_start_at_login(on: bool) {
    if !can_start_at_login() {
        return;
    }
    #[cfg(windows)]
    crate::windows_shell::set_start_at_login(on);
    #[cfg(target_os = "linux")]
    {
        let file = autostart_file();
        if !on {
            let _ = std::fs::remove_file(file);
            return;
        }
        // Inside a Flatpak this binary's path is the sandbox's: the host starts it through flatpak.
        let command = match std::env::var("FLATPAK_ID") {
            Ok(app) if !app.is_empty() => format!("flatpak run {app}"),
            _ => match std::env::current_exe() {
                Ok(exe) => format!("\"{}\"", exe.display()),
                Err(_) => return,
            },
        };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(
            file,
            format!(
                "[Desktop Entry]\nType=Application\nName=Konrul\nComment=Cihazlar arası bağlantı\nExec={command} --background\n\
                 Icon=airlink\nTerminal=false\nX-GNOME-Autostart-enabled=true\nX-KDE-autostart-after=panel\n"
            ),
        );
    }
}

/// The version shown (Settings, What's new): Google Play's rebuild shows its own (0.5.6.1).
pub fn app_version() -> String {
    #[cfg(target_os = "android")]
    if let Some(shown) = crate::android::bridge::call_string("MainActivity", "shownVersion", &[]).filter(|v| !v.is_empty()) {
        return shown;
    }
    release_version()
}

/// The release this copy is (What's new's, its release page's).
pub fn release_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

const DEVICE_KEYS: [&str; 10] = [
    "clipboard", "battery_alerts", "proximity_lock", "audio_auto_connect", "call_audio", "screen_audio",
    "pause_screen_audio", "media_audio", "fling", "advanced",
];

/// What a device follows when it has no setting of its own: Settings' (a phone's own ones: their defaults here,
/// a computer having no such settings).
fn default_flag(key: &str) -> bool {
    let d = DeviceSettings::default();
    match key {
        "clipboard" => get(|s| &s.clipboard_auto_send),
        "battery_alerts" => get(|s| &s.battery_alerts),
        "proximity_lock" => SETTINGS.with(|s| s.proximity_lock.value()),
        "audio_auto_connect" => d.audio_auto_connect,
        "call_audio" => d.call_audio,
        "screen_audio" => d.screen_audio,
        "pause_screen_audio" => d.pause_screen_audio,
        "media_audio" => d.media_audio,
        "fling" => if cfg!(target_os = "android") { super::fling::on() } else { d.fling },
        _ => true,
    }
}

/// A device's own setting `key`, if it has one.
pub(super) fn own_flag(peer_id: &str, key: &str) -> Option<bool> {
    SETTINGS.with(|s| s.device_overrides.borrow().get(peer_id).and_then(|f| f.get(key).copied()))
}

pub(super) fn device_flag(peer_id: &str, key: &str) -> bool {
    let own = SETTINGS.with(|s| s.device_overrides.borrow().get(peer_id).and_then(|f| f.get(key).copied()));
    own.unwrap_or_else(|| default_flag(key))
}

fn load_device_settings() {
    let Some(text) = read("device-settings.json") else { return };
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str(&text) else { return };
    SETTINGS.with(|s| {
        let mut map = s.device_overrides.borrow_mut();
        map.clear();
        for d in list {
            let (Some(id), Some(flags)) = (d["id"].as_str(), d["settings"].as_object()) else { continue };
            let flags: BTreeMap<String, bool> =
                flags.iter().filter_map(|(k, v)| Some((k.clone(), v.as_bool()?))).collect();
            if !flags.is_empty() {
                map.insert(id.to_string(), flags);
            }
        }
    });
}

fn save_device_settings_file() {
    let list: Vec<serde_json::Value> = SETTINGS.with(|s| {
        s.device_overrides
            .borrow()
            .iter()
            .filter(|(_, f)| !f.is_empty())
            .map(|(id, f)| serde_json::json!({ "id": id, "settings": f }))
            .collect()
    });
    let text = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into()) + "\n";
    if let Some(p) = path("device-settings.json") {
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }
}

impl App {
    /// A device's settings: its own where it has them, else Settings'.
    pub fn device_settings(&self, peer_id: &str) -> DeviceSettings {
        SETTINGS.with(|s| s.device_changes.value());  // (read again as they change)
        let f = |k| device_flag(peer_id, k);
        DeviceSettings {
            clipboard: f("clipboard"),
            battery_alerts: f("battery_alerts"),
            proximity_lock: f("proximity_lock"),
            audio_auto_connect: f("audio_auto_connect"),
            call_audio: f("call_audio"),
            screen_audio: f("screen_audio"),
            pause_screen_audio: f("pause_screen_audio"),
            media_audio: f("media_audio"),
            fling: f("fling"),
            advanced: f("advanced"),
        }
    }

    /// Keeps a device's settings, only where they differ from Settings' (the rest go on following it).
    /// What they change at once here: the proximity lock, and what the local API tells (which devices take flings);
    /// a phone's (fling listening, its audio) is the Android port's.
    pub fn save_device_settings(&self, peer_id: &str, d: DeviceSettings) {
        let values = [
            d.clipboard, d.battery_alerts, d.proximity_lock, d.audio_auto_connect, d.call_audio, d.screen_audio,
            d.pause_screen_audio, d.media_audio, d.fling, d.advanced,
        ];
        let flags: BTreeMap<String, bool> = DEVICE_KEYS
            .iter()
            .zip(values)
            .filter(|(k, on)| *on != default_flag(k))
            .map(|(k, on)| (k.to_string(), on))
            .collect();
        SETTINGS.with(|s| {
            let mut map = s.device_overrides.borrow_mut();
            if flags.is_empty() {
                map.remove(peer_id);
            } else {
                map.insert(peer_id.to_string(), flags);
            }
        });
        save_device_settings_file();
        with_state(check_proximity);
        with_state(super::api::devices_changed);
        super::phone_audio::settings_saved();
        SETTINGS.with(|s| s.device_changes.set(s.device_changes.peek() + 1));
    }
}

/// `KONRUL_WHATS_NEW=1` (or the C++ app's `AIRLINK_WHATS_NEW=1`): What's new shown anyway, to check its text.
fn whats_new_forced() -> bool {
    ["KONRUL_WHATS_NEW", "AIRLINK_WHATS_NEW"].iter().any(|k| std::env::var(k).is_ok_and(|v| v == "1"))
}

fn version_parts(v: &str) -> Vec<i64> {
    v.trim().split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

thread_local! {
    /// `seen-version` as this start found it (What's new's: an update from AirLink, before 0.5.6, has its lines too).
    static SEEN_BEFORE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// The version this device last ran (`seen-version`): a newer one now opens What's new once. No record yet: an
/// update from before 0.5.6 if a device was ever paired, else a fresh install, which only records this one.
fn load_whats_new() {
    let seen = read("seen-version").unwrap_or_default();
    SEEN_BEFORE.with(|s| *s.borrow_mut() = seen.trim().to_string());
    let show = if whats_new_forced() {
        true
    } else if seen.trim().is_empty() {
        if path("trusted_peers.json").is_some_and(|p| p.exists()) {
            true
        } else {
            write("seen-version", &release_version());
            false
        }
    } else {
        version_parts(&seen) < version_parts(&release_version())
    };
    // (nothing new to say, an update from 0.6.1 to 0.6.2: no empty card)
    let show = show && !whats_new_items().is_empty();
    SETTINGS.with(|s| s.whats_new.set(show));
}

impl App {
    pub fn whats_new_pending(&self) -> bool {
        SETTINGS.with(|s| s.whats_new.value())
    }
    pub fn dismiss_whats_new(&self) {
        SETTINGS.with(|s| s.whats_new.set(false));
        write("seen-version", &release_version());
    }
}

/// The version What's new's lines are of: shown only in it.
const WHATS_NEW_VERSION: &str = "0.6.2";

#[derive(Clone, Debug, Default, PartialEq, KotlinProperties)]
pub struct WhatsNewItem {
    pub title: String,
    pub text: String,
}

/// This release's lines in What's new; an update from AirLink (before 0.5.6, which made these lines then) has 0.5.6's
/// rename and folders too.
pub fn whats_new_items() -> Vec<WhatsNewItem> {
    if release_version() != WHATS_NEW_VERSION && !whats_new_forced() {
        return Vec::new();
    }
    let item = |title: String, text: String| WhatsNewItem { title, text };
    let mut items = Vec::new();
    let seen = SEEN_BEFORE.with(|s| s.borrow().clone());
    // (an update from before 0.6.1: its theme)
    if whats_new_forced() || seen.is_empty() || version_parts(&seen) < version_parts("0.6.1") {
        items.push(item(tr("Tema"), tr("Ayarlar'da açık, koyu ya da sistemin teması seçiliyor; sistem renkleri duvar kağıdından geliyor. Panel artık koyu masaüstünde açık kalmıyor.")));
    }
    // (an update from before 0.6.0: its lines too)
    if whats_new_forced() || seen.is_empty() || version_parts(&seen) < version_parts("0.6.0") {
        items.push(item(tr("Yeni temel: KompozR"), tr("Konrul artık KompozR ile yapılıyor (Rust için bildirimsel, çapraz platform arayüz ve uygulama çatısı). Eşleştirmeleriniz ve ayarlarınız olduğu gibi duruyor.")));
        items.push(item(tr("plyGround uygulamaları"), tr("Sergi gibi plyGround uygulamaları Konrul'a izin sormadan bağlanıyor; 'Diğer uygulamalar' ayarı yalnızca başka uygulamalar için.")));
        if cfg!(windows) {
            items.push(item("Windows".into(), tr("Konrul ek grafik kütüphanesi olmadan Direct3D ile çiziyor; kurulum klasörü küçüldü.")));
        }
    }
    let from_airlink = whats_new_forced() || seen.is_empty() || version_parts(&seen) < version_parts("0.5.6");
    if from_airlink {
        items.push(item(tr("AirLink artık Konrul"), tr("Uygulamanın adı değişti; eşleştirmeleriniz ve ayarlarınız olduğu gibi duruyor. Konrul, Anka olarak da bilinen, Türk mitolojisinde kahramanı en uzak yerlere taşıyan dev kuştur.")));
        if cfg!(windows) {
            items.push(item(tr("Yeni klasörler"), tr("Gelen dosyalar artık İndirilenler\\Konrul klasöründe; İndirilenler\\AirLink'tekiler oraya taşındı. Konrul, AppData\\Local\\Programs\\Konrul klasörüne kuruldu; verileri AppData\\Roaming\\Konrul'da, bulut sürücüleri kullanıcı klasörünüzdeki Konrul'da.")));
        } else if cfg!(target_os = "android") {
            items.push(item(tr("Yeni klasörler"), tr("Gelen dosyalar artık İndirilenler/Konrul klasöründe; İndirilenler/AirLink'tekiler oraya taşındı.")));
        } else {
            items.push(item(tr("Yeni klasörler"), tr("Gelen dosyalar artık İndirilenler/Konrul klasöründe; İndirilenler/AirLink'tekiler oraya taşındı. Uygulamanın verileri ~/.local/share/konrul'da, program da konrul adıyla kurulu (.deb: /opt/konrul, AppImage: Konrul-x86_64.AppImage).")));
        }
    }
    items
}

pub fn open_release_notes() {
    crate::files::open_file(&format!("https://github.com/kasimtmc/Konrul/releases/tag/v{}", release_version()));
}

thread_local! {
    /// The proximity lock's state: armed (a watched phone was here since the last lock, or since it was turned on),
    /// and since when (ms) none has been.
    static PROXIMITY: std::cell::Cell<(bool, u64)> = const { std::cell::Cell::new((false, 0)) };
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Locks the computer once no watched phone has been online for the chosen time (one was, since the last lock): on
/// each change of the peers, of the settings, and as the time runs out (a check scheduled for then).
pub(super) fn check_proximity(s: &super::state::State) {
    if cfg!(target_os = "android") {
        return;
    }
    let peers = s.peers.peek();
    let watched: Vec<_> = peers.iter().filter(|p| p.paired && p.platform == "android" && device_flag(&p.id, "proximity_lock")).collect();
    if App.sharing_paused() || watched.is_empty() {
        PROXIMITY.with(|p| p.set((p.get().0, 0)));
        return;
    }
    let (armed, gone_at) = PROXIMITY.with(|p| p.get());
    if watched.iter().any(|p| p.online) {
        PROXIMITY.with(|p| p.set((true, 0)));
        return;
    }
    if !armed {
        return;
    }
    let delay = SETTINGS.with(|s| s.proximity_delay.peek()).max(10) as u64 * 1000;
    let now = now_ms();
    if gone_at == 0 {
        PROXIMITY.with(|p| p.set((true, now)));
        crate::core_link::op_in(delay + 200, crate::core_link::OpResult::ProximityCheck);
    } else if now - gone_at >= delay {
        PROXIMITY.with(|p| p.set((false, 0)));
        lock_session();
    }
}

/// The session's own lock (logind tells the desktop's locker; else the desktop's screensaver), on a thread.
/// (A test copy only says it: KONRUL_LOCK=1 locks for real.)
fn lock_session() {
    eprintln!("konrul: the phone went: locking the session");
    if std::env::var_os("KONRUL_TEST").is_some() && std::env::var_os("KONRUL_LOCK").is_none() {
        return;
    }
    std::thread::spawn(|| {
        #[cfg(target_os = "linux")]
        {
            let run = |args: &[&str]| std::process::Command::new(args[0]).args(&args[1..]).status().is_ok_and(|s| s.success());
            if let Ok(id) = std::env::var("XDG_SESSION_ID") {
                if !id.is_empty() && run(&["loginctl", "lock-session", &id]) {
                    return;
                }
            }
            if run(&["loginctl", "lock-session"]) {
                return;
            }
            if run(&["dbus-send", "--session", "--dest=org.freedesktop.ScreenSaver", "--type=method_call", "/org/freedesktop/ScreenSaver",
                     "org.freedesktop.ScreenSaver.Lock"]) {
                return;
            }
            run(&["xdg-screensaver", "lock"]);
        }
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("rundll32.exe").args(["user32.dll,LockWorkStation"]).status();
        }
    });
}
