//! What Konrul is started with (the C++ app's platform_desktop handleLaunch and App::share, shareTo, cancelShare): files
//! handed to it (a file manager's "Konrul ile gönder", the command line) and which device gets them, the Plasma
//! widget's `--panel X Y`, `--background` (a login start: no window). Started again while it runs, the new process
//! hands its command line to this one (main.rs's claim) and ends: [`App::second_launch`].
//! A paste or copy asked for (`--paste-here FOLDER`, `--paste-text`, `--copy-files`) goes to [`super::paste`].
//! `--phone-app COMPONENT LABEL` (a phone app's shortcut) goes to [`super::phone_apps`].
//! Android: what other apps share with Konrul (MainActivity's share intents, copied by Staging) comes as
//! [`shared`]; an `airlink://pair?a=…` link (a computer's QR code read by the camera) as [`pair_link`].

use super::{App, PanelRequest};
use kompoz::prelude::*;
use std::path::Path;

/// This start's command line as main took it (Windows' share sheet's files made a `--send` launch's), else the
/// process's.
static LAUNCH: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

pub fn set_launch_args(args: Vec<String>) {
    let _ = LAUNCH.set(args);
}

fn launch_args() -> Vec<String> {
    LAUNCH.get().cloned().unwrap_or_else(|| std::env::args().collect())
}

thread_local! {
    static SHARE: MutableState<Vec<String>> = mutable_state_of(shared_files(launch_args().into_iter().skip(1).collect(), None));
    static PANEL: MutableState<PanelRequest> = mutable_state_of(panel_of(&std::env::args().collect::<Vec<_>>(), 1));
    /// How many times the window was asked for by a later start.
    static SHOW: MutableState<i32> = mutable_state_of(0);
}

/// `--panel X Y` among `args`: the panel asked for at that point (0 0: where the tray puts it).
fn panel_of(args: &[String], serial: i32) -> PanelRequest {
    match args.iter().position(|a| a == "--panel") {
        Some(i) => {
            let at = |k: usize| args.get(i + k).and_then(|v| v.parse().ok()).unwrap_or(0);
            PanelRequest { serial, x: at(1), y: at(2) }
        }
        None => PanelRequest::default(),
    }
}

/// The files among a start's arguments (absolute, against `cwd` where given; existing; file:// links taken), its
/// options left out.
fn shared_files(args: Vec<String>, cwd: Option<&Path>) -> Vec<String> {
    let mut files = Vec::new();
    if args.iter().any(|a| a == "--copy-files") {
        return files; // (the copy shortcut's: offered, not sent)
    }
    let mut skip = 0;
    for arg in args {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        match arg.as_str() {
            "--phone-app" => skip = 2, // (its component and label)
            "--panel" => skip = 2,     // (its point)
            "--paste-here" => skip = 1, // (its folder)
            _ => {
                let arg = arg.strip_prefix("file://").unwrap_or(&arg).to_string(); // (%U from some file managers)
                if arg.starts_with("--") {
                    continue;
                }
                let joined = match cwd {
                    Some(dir) if !Path::new(&arg).is_absolute() => dir.join(&arg),
                    _ => Path::new(&arg).to_path_buf(),
                };
                if let Ok(path) = std::path::absolute(&joined) {
                    if path.exists() {
                        files.push(path.display().to_string());
                    }
                }
            }
        }
    }
    files
}

/// Files shared with Konrul from another app (Android; the main thread): which device gets them is asked (ShareDialog).
pub fn shared(files: Vec<String>) {
    if files.is_empty() {
        return;
    }
    SHARE.with(|s| {
        let mut list = s.peek();
        list.extend(files);
        s.set(list);
    });
}

static PAIR_LINKS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// An `airlink://pair?a=ADDRESS:PORT&n=NAME` link opened: paired with that address once the state is ready.
pub fn pair_link(link: &str) {
    if let Some(address) = pair_address_of(link) {
        PAIR_LINKS.lock().unwrap_or_else(|e| e.into_inner()).push(address);
    }
}

/// The ADDRESS:PORT of an `airlink://pair?a=ADDRESS:PORT&n=NAME` link (a computer's pairing QR code).
pub fn pair_address_of(link: &str) -> Option<String> {
    let query = link.trim().strip_prefix("airlink://pair?")?;
    query.split('&').find_map(|kv| kv.strip_prefix("a=")).filter(|a| !a.is_empty()).map(str::to_string)
}

thread_local! {
    /// The devices picked files wait for (the phone's: copied off the main thread first), in order.
    static PICKED_FOR: std::cell::RefCell<std::collections::VecDeque<String>> = std::cell::RefCell::new(Default::default());
}

/// The picked files, copied (MainActivity.nativeFilesPicked, on the main thread): sent to the device they were for.
pub fn picked(paths: Vec<String>) {
    let Some(peer) = PICKED_FOR.with(|p| p.borrow_mut().pop_front()) else { return };
    if paths.is_empty() {
        super::state::with(|s| s.notice(crate::i18n::tr("Gönderilecek dosya okunamadı")));
    } else {
        App.send_files(&peer, paths);
    }
}

pub(super) fn take_pair_links() -> Vec<String> {
    std::mem::take(&mut *PAIR_LINKS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Konrul's window asked for (as a later plain start does).
pub(super) fn ask_window() {
    SHOW.with(|s| s.set(s.peek() + 1));
}

impl App {
    pub fn share(&self) -> Vec<String> {
        SHARE.with(|s| s.value())
    }
    pub fn share_to(&self, peer_id: &str) {
        let paths = SHARE.with(|s| {
            let paths = s.peek();
            s.set(Vec::new());
            paths
        });
        if !paths.is_empty() {
            self.send_files(peer_id, paths);
        }
    }
    /// Files chosen in the picker (FileKit's), sent to a device: a phone's content:// ones copied first (Staging),
    /// as Android's documents can't be read by path.
    pub fn send_picked(&self, peer_id: &str, files: Vec<String>) {
        if files.is_empty() {
            return;
        }
        #[cfg(target_os = "android")]
        if files.iter().any(|f| f.starts_with("content://")) {
            PICKED_FOR.with(|p| p.borrow_mut().push_back(peer_id.to_string()));
            if !crate::android::bridge::call_void("MainActivity", "stagePicked", &[crate::android::bridge::Arg::Strs(&files)]) {
                picked(Vec::new()); // (the copy couldn't be asked for: the peer taken back, the notice shown)
            }
            return;
        }
        self.send_files(peer_id, files);
    }
    pub fn cancel_share(&self) {
        SHARE.with(|s| s.set(Vec::new()))
    }

    /// Started with `--background` (at login): the window stays closed, the tray icon is there.
    pub fn background_launch(&self) -> bool {
        std::env::args().any(|a| a == "--background")
    }
    /// The tray panel asked for at a point: `konrul --panel X Y` (the Plasma panel widget's click), this start's or a
    /// later one's.
    pub fn panel_request(&self) -> PanelRequest {
        PANEL.with(|p| p.value())
    }
    /// Grows each time a later start asks for the window.
    pub fn show_request(&self) -> i32 {
        SHOW.with(|s| s.value())
    }
    /// Konrul started again while it runs (its menu entry, a shortcut, a file manager's "Konrul ile gönder", the
    /// Plasma widget): the new start's files to send, its panel, or else its window.
    pub fn second_launch(&self, args: Vec<String>, cwd: String) {
        let cwd = (!cwd.is_empty()).then(|| Path::new(&cwd).to_path_buf());
        if let Some(r) = super::paste::request_of(&args[1.min(args.len())..], cwd.as_deref()) {
            super::paste::request(r);
            return;
        }
        if let Some((component, label)) = super::phone_apps::phone_app_of(&args) {
            super::phone_apps::request_app(component, label);
            return;
        }
        let files = shared_files(args.iter().skip(1).cloned().collect(), cwd.as_deref());
        if !files.is_empty() {
            SHARE.with(|s| {
                let mut list = s.peek();
                list.extend(files);
                s.set(list);
            });
            return;
        }
        if args.iter().any(|a| a == "--panel") {
            let serial = PANEL.with(|p| p.peek().serial) + 1;
            PANEL.with(|p| p.set(panel_of(&args, serial)));
            return;
        }
        if args.iter().any(|a| a == "--background") {
            return; // (a login start while it runs already)
        }
        SHOW.with(|s| s.set(s.peek() + 1));
    }
}

#[cfg(test)]
mod tests {
    use super::shared_files;

    #[test]
    fn files_among_arguments() {
        let dir = std::env::temp_dir();
        let here = dir.display().to_string();
        let got = shared_files(vec!["--send".into(), format!("file://{here}"), "--panel".into(), "0".into(), "0".into(), "/no/such".into()], None);
        assert_eq!(got, vec![here.clone()]);
        // (a later start's relative name, against the directory it was started in)
        let parent = dir.parent().unwrap_or(&dir);
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(shared_files(vec![name], Some(parent)), vec![parent.join(dir.file_name().unwrap()).display().to_string()]);
    }
}

#[cfg(test)]
mod pair_link_tests {
    #[test]
    fn address_of_a_pairing_link() {
        super::pair_link("airlink://pair?a=192.168.1.5:41234&n=cachyPC");
        super::pair_link("airlink://pair?n=only-a-name");
        super::pair_link("https://example.com/?a=1.2.3.4:5");
        assert_eq!(super::take_pair_links(), vec!["192.168.1.5:41234".to_string()]);
        assert!(super::take_pair_links().is_empty());
    }
}
