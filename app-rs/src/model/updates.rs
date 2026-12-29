//! Konrul's own updates, from its GitHub releases (the C++ app's update_state.cpp): looked for 20 s after start and
//! twice a day (or by hand), told in a notice and on Settings' card.
//! "Güncelle" downloads the release's files for this kind of install (checked against its SHA256SUMS) and puts them in
//! place (update_install.rs); a build from the source tree gets the release page.

use super::state::{with, State};
use super::types::UpdateInfo;
use crate::core_link;
use crate::i18n::{fill, tr};
use kompoz::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;

const FIRST_CHECK_MS: u64 = 20_000;
const CHECK_EVERY_MS: u64 = 12 * 3600 * 1000;

struct Inner {
    info: MutableState<UpdateInfo>,
    auto_check: MutableState<bool>,
    checking: RefCell<bool>,
    announced: RefCell<String>,
    /// The available release's files (name, url) and its SHA256SUMS.
    assets: RefCell<Vec<(String, String)>>,
    sums: RefCell<String>,
    /// <data dir>/updates: the files fetched for an install.
    dir: RefCell<PathBuf>,
    /// The urls still to fetch, the files fetched.
    pending: RefCell<Vec<String>>,
    downloaded: RefCell<Vec<PathBuf>>,
}

thread_local! {
    static UPDATES: Inner = Inner {
        info: mutable_state_of(UpdateInfo::default()),
        auto_check: mutable_state_of(true),
        checking: RefCell::new(false),
        announced: RefCell::new(String::new()),
        assets: RefCell::new(Vec::new()),
        sums: RefCell::new(String::new()),
        dir: RefCell::new(PathBuf::new()),
        pending: RefCell::new(Vec::new()),
        downloaded: RefCell::new(Vec::new()),
    };
}

/// How this copy was installed, so how it would update: "appimage", "deb", "pacman" (Arch's package), "tar", "flatpak",
/// "windows-installer",
/// "windows-zip"; "" for a build from the source tree (its release page only).
pub fn update_kind() -> String {
    // A phone: the release's APK through Android's package installer (Updater.kt); Google Play's copy (the play
    // flavor): "store", Play updating it.
    #[cfg(target_os = "android")]
    return if crate::android::bridge::call_bool("MainActivity", "playBuild", &[]) { "store".into() } else { "android".into() };
    #[cfg(not(target_os = "android"))]
    if cfg!(windows) {
        let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default();
        return if dir.join("uninstall.exe").exists() {
            "windows-installer".into()
        } else if dir.join("Cargo.toml").exists() || dir.ends_with("debug") || dir.ends_with("release") {
            String::new()
        } else {
            "windows-zip".into()
        };
    }
    if std::env::var_os("FLATPAK_ID").is_some() {
        return "flatpak".into();
    }
    if std::env::var_os("APPIMAGE").is_some_and(|v| !v.is_empty()) {
        return "appimage".into();
    }
    let bin = std::env::current_exe().unwrap_or_default();
    if bin.starts_with("/opt/konrul/") || bin.starts_with("/opt/airlink/") {
        // (the same files from Arch's package, which pacman keeps a record of)
        let pacman = std::fs::read_dir("/var/lib/pacman/local")
            .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("konrul-")))
            .unwrap_or(false);
        return if pacman { "pacman".into() } else { "deb".into() };
    }
    let dir = bin.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    if dir.join("packaging").join("install.sh").exists() {
        return "tar".into();
    }
    String::new() // (a build from the source tree: cargo's target folder)
}

pub(super) fn attach(s: &State) {
    if let Some(path) = s.setting_path("update-check") {
        if let Ok(saved) = std::fs::read_to_string(path) {
            UPDATES.with(|u| u.auto_check.set(saved.trim() != "0"));
        }
    }
    if let Some(dir) = s.setting_path("updates") {
        let _ = std::fs::remove_dir_all(&dir); // (what an earlier update left)
        UPDATES.with(|u| *u.dir.borrow_mut() = dir);
    }
    let kind = update_kind();
    set(|u| u.can_install = !super::update_install::files_for(&kind).is_empty() && kind != "flatpak");
    core_link::update_ticks(FIRST_CHECK_MS, CHECK_EVERY_MS);
}

fn set(change: impl FnOnce(&mut UpdateInfo)) {
    UPDATES.with(|u| {
        let mut info = u.info.peek();
        change(&mut info);
        u.info.set(info);
    })
}

pub(super) fn tick(_s: &State) {
    let (auto, status) = UPDATES.with(|u| (u.auto_check.peek(), u.info.peek().status));
    if !auto || update_kind() == "store" || UPDATES.with(|u| *u.checking.borrow()) || update_busy_status(&status) {
        return;
    }
    start_check(true);
}

fn start_check(silent: bool) {
    UPDATES.with(|u| *u.checking.borrow_mut() = true);
    let available = UPDATES.with(|u| u.info.peek().status == "available");
    if !silent || !available {
        set(|u| {
            u.status = "checking".into();
            u.error.clear();
        });
    }
    core_link::check_update(silent);
}

pub(super) fn checked(s: &State, result: Result<Option<airlink_update::Release>, String>, silent: bool) {
    UPDATES.with(|u| *u.checking.borrow_mut() = false);
    match result {
        Err(error) => {
            if silent {
                set(|u| u.status = "idle".into());
            } else {
                set(|u| {
                    u.status = "error".into();
                    u.error = error.clone();
                });
                s.notice(fill(&tr("Güncelleme denetlenemedi: {}"), &[error]));
            }
        }
        Ok(None) => {
            set(|u| u.status = "uptodate".into());
            if !silent {
                s.notice(fill(&tr("Konrul güncel ({})"), &[super::settings::app_version()]));
            }
        }
        Ok(Some(release)) => {
            UPDATES.with(|u| {
                *u.sums.borrow_mut() =
                    release.assets.iter().find(|a| a.name == "SHA256SUMS").map(|a| a.url.clone()).unwrap_or_default();
                *u.assets.borrow_mut() =
                    release.assets.iter().filter(|a| a.name != "SHA256SUMS").map(|a| (a.name.clone(), a.url.clone())).collect();
            });
            set(|u| {
                u.status = "available".into();
                u.version = release.version.clone();
                u.page = release.page.clone();
                u.notes = release.notes.clone();
                u.error.clear();
            });
            let new = UPDATES.with(|u| u.announced.replace(release.version.clone()) != release.version);
            if new {
                s.notice(fill(&tr("Konrul {} çıktı: Ayarlar'dan güncelleyebilirsiniz"), &[release.version.clone()]));
                super::notify::update(&release.version);
            }
        }
    }
}

fn update_busy_status(status: &str) -> bool {
    matches!(status, "checking" | "downloading" | "installing")
}

/// Settings' handle onto the updates (the C++ app's `Updates`, as `updatesState()` gives it).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Updates;

pub fn updates_state() -> Updates {
    Updates
}

impl Updates {
    pub fn info(&self) -> UpdateInfo {
        UPDATES.with(|u| u.info.value())
    }
    pub fn auto_check(&self) -> bool {
        UPDATES.with(|u| u.auto_check.value())
    }
    pub fn set_auto_check(&self, on: bool) {
        UPDATES.with(|u| u.auto_check.set(on));
        with(|s| {
            if let Some(path) = s.setting_path("update-check") {
                let _ = std::fs::write(path, if on { "1" } else { "0" });
            }
        });
        if on && !UPDATES.with(|u| *u.checking.borrow()) {
            start_check(true);
        }
    }
    /// Now (a notice says the result).
    pub fn check(&self) {
        if update_kind() == "store" || UPDATES.with(|u| *u.checking.borrow()) {
            return;
        }
        start_check(false);
    }
    /// The available release: its files fetched and put in place for this kind of install (a source build: its
    /// page).
    pub fn install(&self) {
        let info = UPDATES.with(|u| u.info.peek());
        if info.status != "available" {
            return;
        }
        let wanted = super::update_install::files_for(&update_kind());
        let pending: Vec<String> = UPDATES.with(|u| {
            let assets = u.assets.borrow();
            wanted.iter().flat_map(|end| assets.iter().filter(move |(name, _)| name.ends_with(end)).map(|(_, url)| url.clone())).collect()
        });
        if pending.is_empty() {
            if !info.page.is_empty() {
                crate::files::open_file(&info.page);
            }
            if !wanted.is_empty() {
                with(|s| s.notice(tr("Bu sürümde bu kurulum için dosya yok: sürüm sayfası açıldı")));
            }
            return;
        }
        UPDATES.with(|u| {
            let _ = std::fs::remove_dir_all(&*u.dir.borrow());
            *u.pending.borrow_mut() = pending;
            u.downloaded.borrow_mut().clear();
        });
        set(|u| {
            u.status = "downloading".into();
            u.done = 0;
            u.total = 0;
            u.error.clear();
        });
        next_download();
    }
}

/// The card's line: what is going on.
pub fn update_line(u: UpdateInfo) -> String {
    match u.status.as_str() {
        "checking" => tr("Denetleniyor…"),
        "uptodate" => tr("Konrul güncel"),
        "available" => fill(&tr("Konrul {} çıktı"), &[u.version]),
        "downloading" if u.total > 0 => {
            fill(&tr("İndiriliyor · {} / {}"), &[super::human_size(u.done), super::human_size(u.total)])
        }
        "downloading" => tr("İndiriliyor…"),
        "installing" => tr("Kuruluyor… Konrul yeniden başlayacak"),
        "error" => u.error,
        _ => String::new(),
    }
}

pub fn update_fraction(u: UpdateInfo) -> f32 {
    if u.total > 0 { (u.done as f64 / u.total as f64) as f32 } else { 0.0 }
}

/// The button for an available release: this copy updates itself, a Flatpak's bundle goes to the software center, a
/// source build gets the release page.
pub fn update_action() -> String {
    match update_kind().as_str() {
        "" => tr("Sürüm sayfasını aç"),
        "flatpak" => tr("İndir ve aç"),
        _ => tr("Güncelle"),
    }
}

fn fail(error: String) {
    set(|u| {
        u.status = "error".into();
        u.error = error.clone();
    });
    with(|s| s.notice(fill(&tr("Güncellenemedi: {}"), &[error])));
}

/// The next file of the install fetched, or (all here) the install itself on a thread of its own.
fn next_download() {
    let next = UPDATES.with(|u| {
        let mut pending = u.pending.borrow_mut();
        (!pending.is_empty()).then(|| pending.remove(0))
    });
    match next {
        Some(url) => {
            let (sums, dir) = UPDATES.with(|u| (u.sums.borrow().clone(), u.dir.borrow().clone()));
            core_link::download_update(url, sums, dir);
        }
        None => {
            set(|u| u.status = "installing".into());
            let kind = update_kind();
            let files = UPDATES.with(|u| u.downloaded.borrow().clone());
            core_link::in_background(move || core_link::OpResult::UpdateApplied { error: super::update_install::apply(&kind, &files) });
        }
    }
}

/// A download's progress.
pub(super) fn progress(done: u64, total: u64) {
    set(|u| {
        u.done = done as i64;
        u.total = total as i64;
    });
}

/// A file of the install fetched (or why not).
pub(super) fn downloaded(result: Result<PathBuf, String>) {
    match result {
        Err(error) => fail(error),
        Ok(path) => {
            UPDATES.with(|u| u.downloaded.borrow_mut().push(path));
            next_download();
        }
    }
}

/// The install done (or why not): where it restarts, this copy ends and the new one starts.
pub(super) fn applied(error: Option<String>) {
    match error {
        Some(error) => fail(error),
        None if super::update_install::restarts(&update_kind()) => exit_application(),
        None => set(|u| u.status = "available".into()),
    }
}

/// Google Play's copy: Play updates it, Konrul doesn't look for releases.
pub fn store_updates() -> bool {
    update_kind() == "store"
}

pub fn update_busy(u: UpdateInfo) -> bool {
    update_busy_status(&u.status)
}
