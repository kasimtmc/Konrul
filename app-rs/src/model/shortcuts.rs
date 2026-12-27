//! Konrul's global shortcuts (the C++ app's loadShortcuts, App::setShortcut and platform_desktop's shortcutBackend,
//! shortcutKeys, setShortcutKeys): the paste one ("paste-text": `--paste-text`'s) and the copy one ("copy-files":
//! `--copy-files`'). Plasma keeps them (kglobalaccel, which starts `konrul --paste-text`): given once, the default
//! unless it has keys for them already, then the user's to change there or here. Windows: Konrul keeps them
//! (settings `shortcut-<id>`) and registers them itself (RegisterHotKey, on a thread of its own).

use super::state::with;
use crate::i18n::tr;
use super::App;
use kompoz::prelude::*;
use std::collections::HashMap;

/// The shortcuts and their default keys.
const DEFAULTS: [(&str, &str); 2] = [("paste-text", "Ctrl+Alt+V"), ("copy-files", "Ctrl+Alt+C")];

thread_local! {
    /// Each one's keys now ("Ctrl+Alt+V"; "": none).
    static KEYS: MutableState<HashMap<String, String>> = mutable_state_of(HashMap::new());
}

/// `id`'s keys now ("" if none).
pub(super) fn keys_of(id: &str) -> String {
    KEYS.with(|k| k.peek().get(id).cloned().unwrap_or_default())
}

/// Keys as Konrul writes them: Ctrl, Alt, Shift (in that order) and a key.
#[derive(Clone, Debug, PartialEq)]
struct Combo {
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: String,
}

fn parse_combo(keys: &str) -> Option<Combo> {
    let mut combo = Combo { ctrl: false, alt: false, shift: false, key: String::new() };
    for part in keys.split('+') {
        match part {
            "Ctrl" => combo.ctrl = true,
            "Alt" => combo.alt = true,
            "Shift" => combo.shift = true,
            "" => return None,
            k if combo.key.is_empty() => combo.key = k.to_string(),
            _ => return None,
        }
    }
    let fkey = combo.key.len() > 1 && combo.key.starts_with('F') && combo.key[1..].bytes().all(|b| b.is_ascii_digit());
    (!combo.key.is_empty() && (combo.ctrl || combo.alt || fkey)).then_some(combo)
}

/// A key pressed in the shortcut dialog, as keys ("Ctrl+Alt+V"): a letter, digit or F key, or one of the named, with
/// Ctrl or Alt (an F key alone); "" for anything else.
pub(super) fn combo_name(e: &KeyEvent) -> String {
    let code = e.key.native_key_code();
    let key = if (Key::A.native_key_code()..=Key::Z.native_key_code()).contains(&code) {
        char::from(b'A' + (code - Key::A.native_key_code()) as u8).to_string()
    } else if (Key::Zero.native_key_code()..=Key::Nine.native_key_code()).contains(&code) {
        char::from(b'0' + (code - Key::Zero.native_key_code()) as u8).to_string()
    } else if (Key::F1.native_key_code()..=Key::F12.native_key_code()).contains(&code) {
        format!("F{}", code - Key::F1.native_key_code() + 1)
    } else {
        let named = [
            (Key::Spacebar, "Space"),
            (Key::Delete, "Delete"),
            (Key::MoveHome, "Home"),
            (Key::MoveEnd, "End"),
            (Key::PageUp, "PageUp"),
            (Key::PageDown, "PageDown"),
            (Key::DirectionLeft, "Left"),
            (Key::DirectionRight, "Right"),
            (Key::DirectionUp, "Up"),
            (Key::DirectionDown, "Down"),
        ];
        match named.iter().find(|(k, _)| *k == e.key) {
            Some((_, name)) => name.to_string(),
            None => return String::new(),
        }
    };
    let fkey = key.len() > 1 && key.starts_with('F') && key[1..].bytes().all(|b| b.is_ascii_digit());
    if !e.is_ctrl_pressed() && !e.is_alt_pressed() && !fkey {
        return String::new();
    }
    let mut out = String::new();
    if e.is_ctrl_pressed() {
        out += "Ctrl+";
    }
    if e.is_alt_pressed() {
        out += "Alt+";
    }
    if e.is_shift_pressed() {
        out += "Shift+";
    }
    out + &key
}

/// Where the shortcuts are kept: "kde" (Plasma's kglobalaccel), "app" (Windows: Konrul's), "" (none here).
fn backend() -> &'static str {
    #[cfg(windows)]
    {
        "app"
    }
    #[cfg(target_os = "linux")]
    {
        static KDE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *KDE.get_or_init(|| kde::gdbus(&kde::kga("allMainComponents")).contains('(')) { "kde" } else { "" }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        ""
    }
}

/// `id`'s keys where they are kept.
fn system_keys(id: &str) -> String {
    #[cfg(windows)]
    {
        win::keys(id)
    }
    #[cfg(target_os = "linux")]
    {
        kde::keys(id)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = id;
        String::new()
    }
}

/// `id` given `keys` ("": none) where they are kept: "" or why not ("taken", "bad_keys", "unsupported", "unknown").
fn set_system_keys(id: &str, keys: &str) -> String {
    let combo = if keys.is_empty() {
        None
    } else {
        match parse_combo(keys) {
            Some(c) => Some(c),
            None => return "bad_keys".into(),
        }
    };
    #[cfg(windows)]
    {
        win::set(id, keys, combo.as_ref())
    }
    #[cfg(target_os = "linux")]
    {
        kde::set(id, combo.as_ref())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (id, combo);
        "unsupported".into()
    }
}

/// At start: given to the system where Konrul keeps them (Windows: the keys chosen, else the default); else read from
/// where the system keeps them (Plasma: given once, then the user's).
pub(super) fn load() {
    let backend = backend();
    if backend.is_empty() {
        return;
    }
    let mut now = HashMap::new();
    for (id, fallback) in DEFAULTS {
        let path = |name: String| with(|s| s.setting_path(&name));
        if backend == "app" {
            let keys = path(format!("shortcut-{id}"))
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|t| t.lines().next().unwrap_or_default().to_string())
                .unwrap_or_else(|| fallback.to_string());
            let _ = set_system_keys(id, &keys);
        } else if let Some(marker) = path(format!("shortcut-given-{id}")).filter(|m| !m.exists()) {
            let keys = system_keys(id);
            if set_system_keys(id, if keys.is_empty() { fallback } else { &keys }).is_empty() {
                let _ = std::fs::write(marker, "1");
            }
        }
        now.insert(id.to_string(), system_keys(id));
    }
    KEYS.with(|k| k.set(now));
}

/// What a failed change of keys says.
fn error_text(error: &str) -> String {
    match error {
        "taken" => tr("Bu tuşlar başka bir uygulamada ya da kısayolda kullanılıyor"),
        "bad_keys" => tr("Bu tuşlar kısayol olamaz"),
        _ => tr("Kısayol ayarlanamadı"),
    }
}

impl App {
    pub fn can_set_shortcuts(&self) -> bool {
        !backend().is_empty()
    }
    pub fn shortcut_keys(&self, id: &str) -> String {
        KEYS.with(|k| k.value().get(id).cloned().unwrap_or_default())
    }
    pub fn default_shortcut_keys(&self, id: &str) -> String {
        DEFAULTS.iter().find(|(i, _)| *i == id).map(|(_, k)| k.to_string()).unwrap_or_default()
    }
    /// A key pressed in the shortcut dialog, as keys ("" if it can't be one).
    pub fn key_combo(&self, e: &KeyEvent) -> String {
        combo_name(e)
    }
    /// `id` given `keys` ("": none): "" or what went wrong, to show.
    pub fn set_shortcut(&self, id: &str, keys: &str) -> String {
        let error = set_system_keys(id, keys);
        if error.is_empty() && backend() == "app" {
            if let Some(path) = with(|s| s.setting_path(&format!("shortcut-{id}"))) {
                let _ = std::fs::write(path, keys);
            }
        }
        let now = system_keys(id);
        KEYS.with(|k| {
            let mut map = k.peek();
            map.insert(id.to_string(), now);
            k.set(map);
        });
        if error.is_empty() { error } else { error_text(&error) }
    }
}

#[cfg(target_os = "linux")]
mod kde {
    //! Plasma's kglobalaccel, through gdbus (as the C++ app did): actions of the component whose desktop file runs
    //! Konrul with `--paste-text` / `--copy-files`.

    use super::Combo;

    const COMPONENT: &str = "dev.airlink.AirLink.paste.desktop";
    // Qt's key codes (kglobalaccel's): the key, with its modifiers' bits.
    const SHIFT: i64 = 0x0200_0000;
    const CTRL: i64 = 0x0400_0000;
    const ALT: i64 = 0x0800_0000;
    const META: i64 = 0x1000_0000;
    const NAMED: [(&str, i64); 10] = [
        ("Space", 0x20),
        ("Delete", 0x0100_0007),
        ("Home", 0x0100_0010),
        ("End", 0x0100_0011),
        ("Left", 0x0100_0012),
        ("Up", 0x0100_0013),
        ("Right", 0x0100_0014),
        ("Down", 0x0100_0015),
        ("PageUp", 0x0100_0016),
        ("PageDown", 0x0100_0017),
    ];

    pub(super) fn gdbus(args: &[String]) -> String {
        std::process::Command::new(&args[0])
            .args(&args[1..])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default()
    }

    pub(super) fn kga(method: &str) -> Vec<String> {
        ["gdbus", "call", "--session", "--dest", "org.kde.kglobalaccel", "--object-path", "/kglobalaccel", "--method"]
            .iter()
            .map(|s| s.to_string())
            .chain([format!("org.kde.KGlobalAccel.{method}")])
            .collect()
    }

    /// kglobalaccel's action id for one of Konrul's: [component, action, the names shown].
    fn action_id(id: &str) -> Option<String> {
        let (action, name) = match id {
            "paste-text" => ("pasteText", crate::i18n::tr("Son gelen metni yapıştır")),
            "copy-files" => ("copyFiles", crate::i18n::tr("Seçili dosyaları kopyala")),
            _ => return None,
        };
        Some(format!("['{COMPONENT}','{action}','Konrul','{}']", name.replace('\'', "")))
    }

    fn qt_key(k: &str) -> i64 {
        if k.len() == 1 && k.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            return k.as_bytes()[0] as i64;
        }
        if let Some(n) = k.strip_prefix('F').and_then(|n| n.parse::<i64>().ok()) {
            if (1..=35).contains(&n) {
                return 0x0100_0030 + n - 1;
            }
        }
        NAMED.iter().find(|(name, _)| *name == k).map_or(0, |(_, c)| *c)
    }

    fn qt_name(code: i64) -> String {
        let key = code & 0x01ff_ffff;
        let name = if (b'A' as i64..=b'Z' as i64).contains(&key) || (b'0' as i64..=b'9' as i64).contains(&key) {
            char::from(key as u8).to_string()
        } else if (0x0100_0030..=0x0100_0052).contains(&key) {
            format!("F{}", key - 0x0100_0030 + 1)
        } else {
            match NAMED.iter().find(|(_, c)| *c == key) {
                Some((n, _)) => n.to_string(),
                None => return "?".into(),
            }
        };
        let mut mods = String::new();
        for (bit, m) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+"), (META, "Meta+")] {
            if code & bit != 0 {
                mods += m;
            }
        }
        mods + &name
    }

    /// The first key code in gdbus' print of an a(ai) ("([([201326678, 0, 0, 0],)],)"): 0 if none.
    fn first_code(printed: &str) -> i64 {
        let mut rest = printed;
        while let Some(at) = rest.find("([") {
            rest = &rest[at + 2..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
            if !digits.is_empty() {
                return digits.parse().unwrap_or(0);
            }
        }
        0
    }

    fn current(action: &str) -> i64 {
        let mut a = kga("shortcutKeys");
        a.push(action.to_string());
        first_code(&gdbus(&a))
    }

    pub(super) fn keys(id: &str) -> String {
        let Some(action) = action_id(id) else { return String::new() };
        if super::backend() != "kde" {
            return String::new();
        }
        match current(&action) {
            0 => String::new(),
            code => qt_name(code),
        }
    }

    /// The desktop file Plasma runs the shortcut from (kept if there is one with both actions: install.sh's, or an
    /// earlier Konrul's).
    fn ensure_desktop_file() {
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".local/share")));
        let Some(data) = data else { return };
        let path = data.join("kglobalaccel").join(COMPONENT);
        if std::fs::read_to_string(&path).is_ok_and(|t| t.contains("copyFiles")) {
            return;
        }
        if std::env::var_os("KONRUL_TEST").is_some() {
            return; // (a test copy's program is no one's to run from a shortcut)
        }
        let bin = std::env::var("APPIMAGE")
            .ok()
            .or_else(|| std::env::current_exe().ok().map(|p| p.display().to_string()))
            .unwrap_or_default();
        if bin.is_empty() {
            return;
        }
        let _ = std::fs::create_dir_all(data.join("kglobalaccel"));
        let _ = std::fs::write(
            &path,
            format!(
                "[Desktop Entry]\nType=Application\nName=Konrul\nIcon=airlink\nExec=\"{bin}\"\nNoDisplay=true\nActions=pasteText;copyFiles\n\n\
                 [Desktop Action pasteText]\nName=Paste the text that came last\nName[tr]=Son gelen metni yapıştır\nExec=\"{bin}\" --paste-text\nX-KDE-Shortcuts=Ctrl+Alt+V\n\n\
                 [Desktop Action copyFiles]\nName=Copy the selected files\nName[tr]=Seçili dosyaları kopyala\nExec=\"{bin}\" --copy-files\nX-KDE-Shortcuts=Ctrl+Alt+C\n"
            ),
        );
    }

    pub(super) fn set(id: &str, combo: Option<&Combo>) -> String {
        let Some(action) = action_id(id) else { return "unknown".into() };
        if super::backend() != "kde" {
            return "unsupported".into();
        }
        let mut code = 0;
        if let Some(c) = combo {
            let key = qt_key(&c.key);
            if key == 0 {
                return "bad_keys".into();
            }
            code = key | if c.ctrl { CTRL } else { 0 } | if c.alt { ALT } else { 0 } | if c.shift { SHIFT } else { 0 };
        }
        // (kglobalaccel lets two actions share keys: asked first; the keys this has already are its own)
        if code != 0 && current(&action) != code {
            let mut ask = kga("isGlobalShortcutAvailable");
            ask.push(code.to_string());
            ask.push(COMPONENT.to_string());
            if gdbus(&ask).contains("false") {
                return "taken".into();
            }
        }
        ensure_desktop_file();
        let mut reg = kga("doRegister");
        reg.push(action.clone());
        gdbus(&reg);
        let mut set = kga("setShortcutKeys");
        set.push(action);
        set.push(if code != 0 { format!("[([{code},0,0,0],)]") } else { "@a(ai) []".into() });
        set.push("6".into()); // (SetPresent and NoAutoloading: these keys now, not the ones kept)
        let printed = gdbus(&set);
        if code != 0 && first_code(&printed) != code {
            return "taken".into(); // (another shortcut has them)
        }
        String::new()
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn qt_codes() {
            assert_eq!(super::qt_name(201326678), "Ctrl+Alt+V");
            assert_eq!(super::qt_key("V") | super::CTRL | super::ALT, 201326678);
            assert_eq!(super::qt_name(super::qt_key("F5") | super::SHIFT), "Shift+F5");
            assert_eq!(super::first_code("([([201326659, 0, 0, 0],)],)"), 201326659);
            assert_eq!(super::first_code("([],)"), 0);
        }
    }
}

#[cfg(windows)]
mod win {
    //! RegisterHotKey's, on a thread of its own (a hotkey is the registering thread's): its WM_HOTKEY a paste or copy
    //! asked of the app, changes made there as they are asked for.

    use super::Combo;
    use std::collections::HashMap;
    use std::sync::{mpsc, Mutex, OnceLock};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const CHANGE: u32 = WM_APP + 1;

    struct Change {
        id: i32,
        mods: u32,
        vk: u32,
        done: mpsc::Sender<bool>,
    }

    static THREAD: OnceLock<u32> = OnceLock::new();
    static KEYS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

    fn thread() -> u32 {
        *THREAD.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || unsafe {
                let mut msg: MSG = std::mem::zeroed();
                PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE); // (its queue made)
                let _ = tx.send(GetCurrentThreadId());
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    if msg.message == WM_HOTKEY {
                        let copy = msg.wParam != 1;
                        let _ = crate::core_link::ops().send(crate::core_link::OpResult::ShortcutPressed { copy });
                    } else if msg.message == CHANGE {
                        let change = Box::from_raw(msg.lParam as *mut Change);
                        UnregisterHotKey(std::ptr::null_mut(), change.id);
                        let ok = change.vk == 0 || RegisterHotKey(std::ptr::null_mut(), change.id, change.mods | MOD_NOREPEAT, change.vk) != 0;
                        let _ = change.done.send(ok);
                    }
                }
            });
            rx.recv().unwrap_or(0)
        })
    }

    fn vk(k: &str) -> u32 {
        if k.len() == 1 && k.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            return k.as_bytes()[0] as u32;
        }
        if let Some(n) = k.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
            if (1..=12).contains(&n) {
                return VK_F1 as u32 + n - 1;
            }
        }
        let named = [
            ("Space", VK_SPACE),
            ("Delete", VK_DELETE),
            ("Home", VK_HOME),
            ("End", VK_END),
            ("PageUp", VK_PRIOR),
            ("PageDown", VK_NEXT),
            ("Left", VK_LEFT),
            ("Right", VK_RIGHT),
            ("Up", VK_UP),
            ("Down", VK_DOWN),
        ];
        named.iter().find(|(n, _)| *n == k).map_or(0, |(_, v)| *v as u32)
    }

    pub(super) fn keys(id: &str) -> String {
        KEYS.lock().unwrap().as_ref().and_then(|m| m.get(id).cloned()).unwrap_or_default()
    }

    pub(super) fn set(id: &str, keys: &str, combo: Option<&Combo>) -> String {
        let hotkey = match id {
            "paste-text" => 1,
            "copy-files" => 2,
            _ => return "unknown".into(),
        };
        let code = combo.map_or(0, |c| vk(&c.key));
        if combo.is_some() && code == 0 {
            return "bad_keys".into();
        }
        let mods = combo.map_or(0, |c| {
            (if c.ctrl { MOD_CONTROL } else { 0 }) | (if c.alt { MOD_ALT } else { 0 }) | (if c.shift { MOD_SHIFT } else { 0 })
        });
        let thread = thread();
        if thread == 0 {
            return "unsupported".into();
        }
        let (done, answer) = mpsc::channel();
        let change = Box::into_raw(Box::new(Change { id: hotkey, mods, vk: code, done }));
        if unsafe { PostThreadMessageW(thread, CHANGE, 0, change as isize) } == 0 {
            drop(unsafe { Box::from_raw(change) });
            return "unsupported".into();
        }
        let ok = match answer.recv_timeout(std::time::Duration::from_secs(3)) {
            Ok(ok) => ok,
            Err(_) => return "unsupported".into(),
        };
        let mut map = KEYS.lock().unwrap();
        let map = map.get_or_insert_with(HashMap::new);
        map.insert(id.to_string(), if ok { keys.to_string() } else { String::new() });
        if ok { String::new() } else { "taken".into() }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_combo, Combo};

    #[test]
    fn combos() {
        assert_eq!(parse_combo("Ctrl+Alt+V"), Some(Combo { ctrl: true, alt: true, shift: false, key: "V".into() }));
        assert_eq!(parse_combo("F5").map(|c| c.key), Some("F5".into()));
        assert_eq!(parse_combo("V"), None);
        assert_eq!(parse_combo("Ctrl+"), None);
        assert_eq!(parse_combo("Ctrl+A+B"), None);
    }
}
