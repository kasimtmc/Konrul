//! Pasting on this computer from others' (the C++ app's pasteHere, pasteRemoteClip, takePasteText, pasteKeys,
//! copySelectedFiles, announceCopied, pressCtrl): `konrul --paste-here FOLDER` (a file manager's "Konrul'dan
//! yapıştır"), `--paste-text` (the paste shortcut: another computer's copied files or the text that came last,
//! whichever is newer, pasted where the focus is) and `--copy-files [FILE…]` (the copy shortcut: the file manager's
//! selection, or those files, offered to the paired computers).
//!
//! The clipboard is the window's (app.kr): what to put there and paste is asked of it ([`App::paste_serial`]), the
//! selection's copy too ([`App::copy_serial`]).

use super::device_files::{self, Relay};
use super::state::{now_ms, with, State};
use super::App;
use crate::core_link;
use crate::i18n::{fill, tr};
use kompoz::prelude::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// What a start asked for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Request {
    Here(String),
    Text,
    Copy(Vec<String>),
}

/// What the window puts on the clipboard, then pastes (Ctrl+V where the focus is).
#[derive(Clone, Debug, Default, PartialEq)]
struct Paste {
    text: String,
    secret: bool,
    files: Vec<String>,
}

#[derive(Default)]
struct Pastes {
    /// The text another device sent last, whether a password's, and when.
    text: (String, bool, i64),
    /// The files that came last (their top items), and when.
    received: (Vec<String>, i64),
    /// Another computer's copy shortcut: its peer, its files, when.
    remote: (String, Vec<String>, i64),
    /// What this computer's copy shortcut copied last: what paired devices may get (shared or not).
    offered: HashSet<String>,
    /// When the paste shortcut last pasted (its own Ctrl+V, with its Alt still held, may come back as the shortcut).
    pasted_at: i64,
    /// A start's ask before the core was ready.
    waiting: Vec<Request>,
    paste: Paste,
}

thread_local! {
    static PASTES: RefCell<Pastes> = RefCell::new(Pastes::default());
    static PASTE_SERIAL: MutableState<i32> = mutable_state_of(0);
    static COPY_SERIAL: MutableState<i32> = mutable_state_of(0);
}

/// What `args` (a start's, the program's name left out) ask: a paste or a copy, or nothing.
pub(super) fn request_of(args: &[String], cwd: Option<&Path>) -> Option<Request> {
    for (i, a) in args.iter().enumerate() {
        match a.as_str() {
            "--paste-text" => return Some(Request::Text),
            "--copy-files" => {
                let files = args[i + 1..]
                    .iter()
                    .filter(|f| !f.starts_with("--"))
                    .map(|f| {
                        let f = f.strip_prefix("file://").unwrap_or(f);
                        match cwd {
                            Some(dir) if !Path::new(f).is_absolute() => dir.join(f),
                            _ => PathBuf::from(f),
                        }
                    })
                    .filter_map(|p| std::path::absolute(p).ok())
                    .filter(|p| p.exists())
                    .map(|p| p.display().to_string())
                    .collect();
                return Some(Request::Copy(files));
            }
            "--paste-here" => {
                let dir = args.get(i + 1)?;
                return Some(Request::Here(dir.strip_prefix("file://").unwrap_or(dir).to_string()));
            }
            _ => {}
        }
    }
    None
}

/// A start's ask: done now, or once the core is ready (this start's own).
pub(super) fn request(request: Request) {
    if !with(|s| s.ready.peek()) {
        PASTES.with(|p| p.borrow_mut().waiting.push(request));
        return;
    }
    with(|s| match request {
        Request::Here(dir) => paste_here(s, &dir),
        Request::Text => paste_text(s),
        Request::Copy(files) if files.is_empty() => COPY_SERIAL.with(|c| c.set(c.peek() + 1)),
        Request::Copy(files) => announce_copied(s, &files),
    });
}

/// The core is ready: what this start asked for, and a start's before.
pub(super) fn started() {
    if let Some(r) = request_of(&std::env::args().skip(1).collect::<Vec<_>>(), None) {
        PASTES.with(|p| p.borrow_mut().waiting.insert(0, r));
    }
    for r in PASTES.with(|p| std::mem::take(&mut p.borrow_mut().waiting)) {
        request(r);
    }
}

/// Text came from a device (the clipboard's).
pub(super) fn text_came(text: &str, secret: bool) {
    PASTES.with(|p| p.borrow_mut().text = (text.to_string(), secret, now_ms()));
}

/// Files came (saved paths): their top items under the download folder, for a paste.
pub(super) fn files_came(s: &State, files: &[String]) {
    let base = PathBuf::from(s.me.peek().download_dir);
    let mut tops: Vec<String> = Vec::new();
    for f in files {
        let top = match Path::new(f).strip_prefix(&base).ok().and_then(|r| r.components().next()) {
            Some(first) => base.join(first.as_os_str()).display().to_string(),
            None => f.clone(),
        };
        if !tops.contains(&top) {
            tops.push(top);
        }
    }
    if !tops.is_empty() {
        PASTES.with(|p| p.borrow_mut().received = (tops, now_ms()));
    }
}

/// A device's message of these: another computer's copy shortcut (`files.clip`), or a device asking for what this
/// one's copied (`files.get` of offered files only). False if it isn't one of these.
pub(super) fn handle(s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    match kind {
        "files.clip" => {
            let paths: Vec<String> = body["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect();
            if !paths.is_empty() {
                let n = paths.len().to_string();
                PASTES.with(|p| p.borrow_mut().remote = (peer_id.to_string(), paths, now_ms()));
                s.notice(fill(&tr("{}: {} öğe kopyalandı"), &[s.peer_name_of(peer_id, ""), n]));
            }
            true
        }
        "files.get" => {
            let paths: Vec<String> = body["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect();
            let offered = PASTES.with(|p| !paths.is_empty() && paths.iter().all(|f| p.borrow().offered.contains(f)));
            if !offered {
                return false; // (this computer's shared files: serve_files.rs answers)
            }
            let here: Vec<PathBuf> = paths.iter().map(PathBuf::from).filter(|p| p.exists()).collect();
            if here.is_empty() {
                core_link::send_app_message(peer_id.to_string(), "files.error", json!({ "path": "", "error": "not_found" }));
            } else {
                core_link::send_files(peer_id.to_string(), here);
            }
            true
        }
        _ => false,
    }
}

/// "Konrul'dan yapıştır" in a folder of this computer's: the files copied or cut in Konrul's Files (fetched from their
/// device), or else the files that came last, whichever is newer.
fn paste_here(s: &State, dir: &str) {
    let clip = device_files::device_clip();
    let received_at = PASTES.with(|p| p.borrow().received.1);
    if !clip.paths.is_empty() && clip.at >= received_at {
        if !device_files::online(s, &clip.peer_id) {
            tell(s, &tr("Kopyalanan dosyaların cihazı bağlı değil"), "");
            return;
        }
        let Some(temp) = device_files::relay_temp(s) else { return };
        let relay = Relay { from: clip.peer_id.clone(), to: String::new(), dir: dir.to_string(), temp, paths: clip.paths.clone(), cut: clip.cut, sent: false, clip: false };
        device_files::start_relay(s, &clip.peer_id, &clip.paths, relay);
        s.notice(fill(&tr("{} öğe yapıştırılıyor…"), &[clip.paths.len().to_string()]));
        if clip.cut {
            device_files::clear_clip();
        }
        return;
    }
    let tops: Vec<String> = PASTES.with(|p| p.borrow().received.0.iter().filter(|t| Path::new(t).exists()).cloned().collect());
    if tops.is_empty() {
        tell(s, &tr("Yapıştırılacak bir şey yok"), &tr("Yapıştırılacak bir şey yok: Konrul'da dosya kopyalayın ya da bir dosya alın"));
        return;
    }
    // (copied apart: a large file mustn't hold the window)
    let dir = PathBuf::from(dir);
    let ops = core_link::ops();
    std::thread::spawn(move || {
        let count = tops.iter().filter(|t| device_files::place_into(Path::new(t), &dir, false)).count();
        let text = if count > 0 { fill(&tr("{} öğe yapıştırıldı"), &[count.to_string()]) } else { tr("Yapıştırılamadı") };
        let _ = ops.send(core_link::OpResult::Notice(text));
    });
}

/// The paste shortcut: another computer's copied files, if that copy is newer than the text that came last (fetched,
/// then pasted), else that text.
fn paste_text(s: &State) {
    let (peer, paths, at, text_at) = PASTES.with(|p| {
        let p = p.borrow();
        (p.remote.0.clone(), p.remote.1.clone(), p.remote.2, p.text.2)
    });
    if !paths.is_empty() && at >= text_at {
        if !device_files::online(s, &peer) {
            tell(s, &tr("Kopyalanan dosyaların cihazı bağlı değil"), "");
            return;
        }
        let Some(temp) = device_files::relay_temp(s) else { return };
        let relay = Relay { from: peer.clone(), to: String::new(), dir: String::new(), temp, paths: paths.clone(), cut: false, sent: false, clip: true };
        device_files::start_relay(s, &peer, &paths, relay);
        s.notice(fill(&tr("{} öğe alınıyor…"), &[paths.len().to_string()]));
        return;
    }
    if now_ms() - PASTES.with(|p| p.borrow().pasted_at) < 1500 {
        return;
    }
    let (text, secret, _) = PASTES.with(|p| p.borrow().text.clone());
    if text.is_empty() {
        s.notice(tr("Yapıştırılacak bir şey yok"));
        return;
    }
    s.clip.borrow_mut().last = text.clone(); // (not to be sent back)
    paste(Paste { text, secret, files: Vec::new() });
}

/// Files fetched for the paste shortcut: on the clipboard, then pasted where the focus is.
pub(super) fn paste_files(files: Vec<String>) {
    paste(Paste { text: String::new(), secret: false, files });
}

fn paste(p: Paste) {
    PASTES.with(|ps| {
        let mut ps = ps.borrow_mut();
        ps.pasted_at = now_ms();
        ps.paste = p;
    });
    PASTE_SERIAL.with(|c| c.set(c.peek() + 1));
}

/// The copy shortcut's files: offered to the paired computers online, told where to paste them.
fn announce_copied(s: &State, files: &[String]) {
    if files.is_empty() {
        let text = tr("Kopyalanacak dosya yok: dosya yöneticisinde dosyaları seçip yeniden deneyin");
        tell(s, &text, &text);
        return;
    }
    PASTES.with(|p| p.borrow_mut().offered = files.iter().cloned().collect());
    let mut told = 0;
    for p in s.peers.peek() {
        if p.paired && p.online && p.platform != "android" {
            core_link::send_app_message(p.id.clone(), "files.clip", json!({ "paths": files }));
            told += 1;
        }
    }
    let keys = super::shortcuts::keys_of("paste-text");
    let keys = if keys.is_empty() { "Ctrl+Alt+V".to_string() } else { keys };
    let text = if told > 0 {
        fill(&tr("{} öğe kopyalandı: başka bir bilgisayarda {} ile yapıştırın"), &[files.len().to_string(), keys])
    } else {
        tr("Kopyalandı, ama bağlı başka bir bilgisayar yok")
    };
    tell(s, &text, &text);
}

/// Said in the window, and as a notification (the shortcut's user is in another app): `notified` there, if given.
fn tell(s: &State, text: &str, notified: &str) {
    s.notice(text.to_string());
    super::notify::desktop("Konrul", if notified.is_empty() { text } else { notified });
}

/// Ctrl and `key` pressed where the focus is (a virtual keyboard's), once the shortcut's own keys are let go: on a
/// thread of its own (it waits).
fn press_ctrl(key: &'static str) {
    if std::env::var_os("KOMPOZ_HEADLESS").is_some() {
        return; // (a scripted run's: no keys pressed on the desktop)
    }
    std::thread::spawn(move || {
        // (the virtual keyboard: made at the first press, then kept; a moment for the system to take it in)
        let _ = airlink_remote::message("airlink-paste", "remote.key", r#"{"key":"","down":false}"#);
        std::thread::sleep(std::time::Duration::from_millis(300));
        wait_keys_released();
        let _ = airlink_remote::message("airlink-paste", "remote.key", &json!({ "key": key, "modifiers": ["Control"] }).to_string());
    });
}

/// Until the shortcut's own keys are let go (else Ctrl+V would go as Ctrl+Alt+V): Windows looks (3 s at most), Linux
/// waits a moment.
fn wait_keys_released() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
        for _ in 0..60 {
            let held = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
                .iter()
                .any(|&key| unsafe { GetAsyncKeyState(key as i32) } as u16 & 0x8000 != 0);
            if !held {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    #[cfg(not(windows))]
    std::thread::sleep(std::time::Duration::from_millis(250));
}

impl App {
    /// Grows each time something is to go on the clipboard and be pasted ([`App::paste_now`]).
    pub fn paste_serial(&self) -> i32 {
        PASTE_SERIAL.with(|c| c.value())
    }
    /// The text (`secret`: a password's) or files to put on the clipboard now.
    pub fn paste_text_now(&self) -> String {
        PASTES.with(|p| p.borrow().paste.text.clone())
    }
    pub fn paste_secret_now(&self) -> bool {
        PASTES.with(|p| p.borrow().paste.secret)
    }
    pub fn paste_files_now(&self) -> Vec<String> {
        PASTES.with(|p| p.borrow().paste.files.clone())
    }
    /// They are on the clipboard: Ctrl+V where the focus is.
    pub fn press_paste(&self) {
        press_ctrl("v");
    }
    /// Grows each time the copy shortcut asks for the file manager's selection: Ctrl+C pressed
    /// ([`App::press_copy`]), the clipboard's files then given back ([`App::copied`]).
    pub fn copy_serial(&self) -> i32 {
        COPY_SERIAL.with(|c| c.value())
    }
    pub fn press_copy(&self) {
        press_ctrl("c");
    }
    pub fn copied(&self, files: Vec<String>) {
        with(|s| announce_copied(s, &files));
    }
}

#[cfg(test)]
mod tests {
    use super::{request_of, Request};

    #[test]
    fn requests_among_arguments() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(request_of(&args(&["--paste-text"]), None), Some(Request::Text));
        assert_eq!(request_of(&args(&["--paste-here", "file:///tmp"]), None), Some(Request::Here("/tmp".into())));
        assert_eq!(request_of(&args(&["--copy-files"]), None), Some(Request::Copy(vec![])));
        let dir = std::env::temp_dir();
        let got = request_of(&args(&["--copy-files", &dir.display().to_string(), "/no/such"]), None);
        assert_eq!(got, Some(Request::Copy(vec![dir.display().to_string()])));
        assert_eq!(request_of(&args(&["a.txt"]), None), None);
    }
}
