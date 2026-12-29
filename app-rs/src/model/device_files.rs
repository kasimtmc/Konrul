//! Another device's files and gallery, browsed from here (the C++ app's app_state.cpp: askPhoneDir, filesAsk,
//! syncFilesPeer, takePulled, and handleAppMessage's files.listing, files.thumb, files.changed, files.error,
//! gallery.page, gallery.thumb), and what is done to them: renamed, deleted, new folders, uploads, copied or cut and
//! pasted (on the same device, or fetched and passed on: relays). Folder syncs are folder_sync.rs', this computer's
//! own files served to others serve_files.rs'.

use super::phone::{base64, str_of};
use super::state::{with, State};
use super::types::{DeviceClip, GalleryItem, Peer, PhoneDir, PhoneEntry};
use super::App;
use crate::core_link;
use crate::i18n::{fill, tr};
use kompoz::prelude::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Files asked of a device: their names (as sent), and whether the first is opened once here; a paste's go to
/// `dest`, a folder they wait in to go on (a relay's).
struct Pull {
    peer_id: String,
    names: BTreeSet<String>,
    open: bool,
    dest: String,
    /// A folder sync's download (its next step once in).
    sync: bool,
}

/// A paste from one device to another (or to a folder of this computer's: `to` empty): fetched to `temp`, sent to
/// `to`'s `dir`; a cut's then deleted on `from` once they are in.
pub(super) struct Relay {
    pub from: String,
    pub to: String,
    pub dir: String,
    pub temp: String,
    pub paths: Vec<String>,
    pub cut: bool,
    pub sent: bool,
    /// The paste shortcut's (Ctrl+Alt+V's): on the clipboard and pasted where the focus is, once here.
    pub clip: bool,
    /// An app's `paste` (its id; 0: none): told where the files went.
    pub paste_id: u64,
}

struct Files {
    chosen: MutableState<String>,
    shown: MutableState<String>,
    dir: MutableState<PhoneDir>,
    thumbs: MutableState<HashMap<String, ImageBitmap>>,
    thumbs_asked: RefCell<HashSet<String>>,
    gallery: MutableState<Vec<GalleryItem>>,
    gallery_total: MutableState<i32>,
    gallery_loading: MutableState<bool>,
    gallery_error: MutableState<String>,
    gallery_thumbs: MutableState<HashMap<i64, ImageBitmap>>,
    gallery_asked: RefCell<HashSet<i64>>,
    pulls: RefCell<Vec<Pull>>,
    clip: MutableState<DeviceClip>,
    relays: RefCell<Vec<Relay>>,
    relay_count: std::cell::Cell<u32>,
}

thread_local! {
    static FILES: Files = Files {
        chosen: mutable_state_of(String::new()),
        shown: mutable_state_of(String::new()),
        dir: mutable_state_of(PhoneDir::default()),
        thumbs: mutable_state_of(HashMap::new()),
        thumbs_asked: RefCell::new(HashSet::new()),
        gallery: mutable_state_of(Vec::new()),
        gallery_total: mutable_state_of(-1),
        gallery_loading: mutable_state_of(false),
        gallery_error: mutable_state_of(String::new()),
        gallery_thumbs: mutable_state_of(HashMap::new()),
        gallery_asked: RefCell::new(HashSet::new()),
        pulls: RefCell::new(Vec::new()),
        clip: mutable_state_of(DeviceClip::default()),
        relays: RefCell::new(Vec::new()),
        relay_count: std::cell::Cell::new(0),
    };
}

/// The paired devices online whose files can be browsed: the phones first.
fn file_devices_of(s: &State) -> Vec<Peer> {
    let mut out: Vec<Peer> = s.peers.peek().into_iter().filter(|p| p.paired && p.online).collect();
    out.sort_by_key(|p| p.platform != "android");
    out
}

/// The device shown: the one chosen while it is online, else the first; a change starts its views afresh.
pub(super) fn sync_files_peer(s: &State) {
    let list = file_devices_of(s);
    FILES.with(|f| {
        let chosen = f.chosen.peek();
        let now = list
            .iter()
            .find(|p| p.id == chosen)
            .or(list.first())
            .map(|p| p.id.clone())
            .unwrap_or_default();
        if now == f.shown.peek() {
            return;
        }
        f.shown.set(now);
        f.dir.set(PhoneDir::default());
        f.thumbs.set(HashMap::new());
        f.thumbs_asked.borrow_mut().clear();
        f.gallery.set(Vec::new());
        f.gallery_total.set(-1);
        f.gallery_loading.set(false);
        f.gallery_error.set(String::new());
        f.gallery_thumbs.set(HashMap::new());
        f.gallery_asked.borrow_mut().clear();
    })
}

fn files_ask(s: &State, kind: &'static str, body: Value) {
    sync_files_peer(s);
    let peer = FILES.with(|f| f.shown.peek());
    if !peer.is_empty() {
        core_link::send_app_message(peer, kind, body);
    }
}

fn ask_dir(s: &State, path: &str) {
    sync_files_peer(s);
    let phone = FILES.with(|f| f.shown.peek());
    FILES.with(|f| {
        let mut d = f.dir.peek();
        d.loading = !phone.is_empty();
        d.error = if phone.is_empty() { "no_phone".into() } else { String::new() };
        if d.path != path {
            d.path = path.to_string();
            d.entries.clear();
        }
        f.dir.set(d);
    });
    files_ask(s, "files.list", json!({ "path": path }));
}

/// A received file's name as it was sent: the core saves "a (1).jpg" when "a.jpg" is taken.
pub(super) fn sent_name(name: &str, wanted: &BTreeSet<String>) -> String {
    if wanted.contains(name) {
        return name.into();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(d) => (&name[..d], &name[d..]),
        None => (name, ""),
    };
    if let Some(open) = stem.rfind(" (") {
        let digits = &stem[open + 2..stem.len().saturating_sub(1)];
        if stem.ends_with(')') && !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()) {
            let plain = format!("{}{ext}", &stem[..open]);
            if wanted.contains(&plain) {
                return plain;
            }
        }
    }
    name.into()
}

/// An offer of files asked of `peer_id` (each top name one asked for): taken without asking.
pub(super) fn pulled(peer_id: &str, tops: &[String]) -> bool {
    FILES.with(|f| {
        f.pulls.borrow().iter().any(|p| p.peer_id == peer_id && !tops.is_empty() && tops.iter().all(|t| p.names.contains(t)))
    })
}

/// A received file's place: its path under the download folder (a folder's files are in it), the top of that as
/// asked for (a name taken here got " (2)").
fn place_of(base: &Path, file: &str, names: &BTreeSet<String>) -> (String, PathBuf) {
    let path = Path::new(file);
    let mut rel = path.strip_prefix(base).map(Path::to_path_buf).unwrap_or_else(|_| PathBuf::from(path.file_name().unwrap_or_default()));
    let mut top = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
    if rel.components().count() == 1 {
        top = sent_name(&top, names);
        rel = PathBuf::from(&top);
    }
    (top, rel)
}

/// Files asked of a device came: the ask is done, its first file opened when wanted; a paste's moved to where they
/// wait and passed on. True: a paste's (nothing to tell, nothing in the history).
pub(super) fn take_pulled(s: &State, peer_id: &str, files: &[String]) -> bool {
    let base = PathBuf::from(s.me.peek().download_dir);
    let pull = FILES.with(|f| {
        let mut pulls = f.pulls.borrow_mut();
        let i = pulls.iter().position(|p| p.peer_id == peer_id && files.iter().any(|file| p.names.contains(&place_of(&base, file, &p.names).0)))?;
        Some(pulls.remove(i))
    });
    let Some(pull) = pull else { return false };
    if pull.dest.is_empty() {
        if pull.open {
            if let Some(first) = files.first() {
                crate::files::open_file(first);
            }
        }
        return false;
    }
    for file in files {
        let from = PathBuf::from(file);
        let to = Path::new(&pull.dest).join(place_of(&base, file, &pull.names).1);
        if let Some(parent) = to.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::rename(&from, &to).is_err() && std::fs::copy(&from, &to).is_ok() {
            let _ = std::fs::remove_file(&from);
        }
        // (a folder's emptied folders here go)
        let mut up = from.parent().map(Path::to_path_buf);
        while let Some(dir) = up {
            if dir == base || !dir.starts_with(&base) || std::fs::remove_dir(&dir).is_err() {
                break;
            }
            up = dir.parent().map(Path::to_path_buf);
        }
    }
    if pull.sync {
        super::folder_sync::step(s);
    } else {
        relay_fetched(s, &pull.dest);
    }
    true
}

/// A folder sync's files asked of the phone, to be put in `dest` (a file there replaced).
pub(super) fn pull_for_sync(peer_id: &str, names: BTreeSet<String>, dest: String) {
    FILES.with(|f| f.pulls.borrow_mut().push(Pull { peer_id: peer_id.to_string(), names, open: false, dest, sync: true }));
}

/// `from` (a file or folder) into `dir`, a name taken there getting " (2)" …; moved or copied.
/// Where it went (a name of its own where the folder has one already), or nothing.
pub(super) fn place_into(from: &Path, dir: &Path, moved: bool) -> Option<PathBuf> {
    let name = from.file_name().unwrap_or_default().to_string_lossy().to_string();
    let (stem, ext) = match name.rfind('.') {
        Some(d) if d > 0 && !from.is_dir() => (name[..d].to_string(), name[d..].to_string()),
        _ => (name.clone(), String::new()),
    };
    let mut to = dir.join(&name);
    let mut n = 2;
    while to.exists() {
        to = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    if moved && std::fs::rename(from, &to).is_ok() {
        return Some(to);
    }
    if copy_all(from, &to).is_err() {
        return None;
    }
    if moved {
        let _ = if from.is_dir() { std::fs::remove_dir_all(from) } else { std::fs::remove_file(from) };
    }
    Some(to)
}

fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_all(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

/// A paste's files fetched to `temp`, `paths` of `from`'s, waiting there to go on (a new relay's folder).
pub(super) fn start_relay(s: &State, from: &str, paths: &[String], relay: Relay) {
    let names = paths.iter().map(|p| p.rsplit(['/', '\\']).next().unwrap_or_default().to_string()).collect();
    FILES.with(|f| {
        f.pulls.borrow_mut().push(Pull { peer_id: from.to_string(), names, open: false, dest: relay.temp.clone(), sync: false });
        f.relays.borrow_mut().push(relay);
    });
    let _ = s;
    core_link::send_app_message(from.to_string(), "files.get", json!({ "paths": paths }));
}

/// A new relay's folder (under the data folder's relay/; the ones of a day ago go).
pub(super) fn relay_temp(s: &State) -> Option<String> {
    let data = s.me.peek().data_dir;
    if data.is_empty() {
        return None;
    }
    let root = Path::new(&data).join("relay");
    if let Ok(list) = std::fs::read_dir(&root) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(24 * 3600);
        for d in list.flatten() {
            if d.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < old) {
                let _ = std::fs::remove_dir_all(d.path());
            }
        }
    }
    let n = FILES.with(|f| {
        f.relay_count.set(f.relay_count.get() + 1);
        f.relay_count.get()
    });
    Some(root.join(format!("{}-{n}", super::state::now_ms())).display().to_string())
}

fn peer_online(s: &State, peer_id: &str) -> bool {
    s.peers.peek().iter().any(|p| p.id == peer_id && p.online)
}

/// A paste's files came from where they were: on to the folder they were pasted in.
fn relay_fetched(s: &State, temp: &str) {
    let Some(i) = FILES.with(|f| f.relays.borrow().iter().position(|r| r.temp == temp && !r.sent)) else { return };
    let mut files: Vec<String> = std::fs::read_dir(temp)
        .map(|l| l.flatten().map(|d| d.path().display().to_string()).collect())
        .unwrap_or_default();
    files.sort();
    if files.is_empty() {
        return;
    }
    if FILES.with(|f| f.relays.borrow()[i].clip) {
        FILES.with(|f| f.relays.borrow_mut().remove(i));
        s.notice(fill(&tr("{} öğe yapıştırılıyor…"), &[files.len().to_string()]));
        super::paste::paste_files(files);
        return;
    }
    let (to, dir, from, paths, cut, paste_id) = FILES.with(|f| {
        let r = &f.relays.borrow()[i];
        (r.to.clone(), r.dir.clone(), r.from.clone(), r.paths.clone(), r.cut, r.paste_id)
    });
    if to.is_empty() {
        // (pasted in a folder of this computer's)
        let placed: Vec<PathBuf> = files.iter().filter_map(|f| place_into(Path::new(f), Path::new(&dir), true)).collect();
        let count = placed.len();
        let _ = std::fs::remove_dir_all(temp);
        FILES.with(|f| f.relays.borrow_mut().remove(i));
        if paste_id != 0 {
            super::api::pasted(paste_id, &dir, &placed);
        }
        if cut && count > 0 {
            core_link::send_app_message(from, "files.delete", json!({ "paths": paths }));
        }
        s.notice(if count > 0 { tr("Yapıştırıldı") } else { tr("Yapıştırılamadı") });
        return;
    }
    FILES.with(|f| f.relays.borrow_mut()[i].sent = true);
    let names: Vec<String> = files.iter().map(|f| Path::new(f).file_name().unwrap_or_default().to_string_lossy().to_string()).collect();
    core_link::send_app_message(to.clone(), "files.upload", json!({ "dir": dir, "names": names }));
    core_link::send_files(to, files.iter().map(PathBuf::from).collect());
}

/// A device said a folder changed: a paste sent there is in (its copy here goes; a cut's files are deleted where
/// they were).
fn relay_landed(s: &State, peer_id: &str, dir: &str) {
    let Some(r) = FILES.with(|f| {
        let mut relays = f.relays.borrow_mut();
        let i = relays.iter().position(|r| r.sent && r.to == peer_id && r.dir == dir)?;
        Some(relays.remove(i))
    }) else {
        return;
    };
    if r.cut {
        core_link::send_app_message(r.from, "files.delete", json!({ "paths": r.paths }));
    }
    let _ = std::fs::remove_dir_all(&r.temp);
    s.notice(tr("Yapıştırıldı"));
}

/// The files copied or cut in Konrul's Files (another device's), and when.
pub(super) fn device_clip() -> DeviceClip {
    FILES.with(|f| f.clip.peek())
}
pub(super) fn clear_clip() {
    FILES.with(|f| f.clip.set(DeviceClip::default()));
}
pub(super) fn online(s: &State, peer_id: &str) -> bool {
    peer_online(s, peer_id)
}

fn lower(text: &str) -> String {
    text.to_ascii_lowercase()
}

/// A device's answer; false if it isn't one of these.
pub(super) fn handle(s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    let shown = FILES.with(|f| f.shown.peek());
    match kind {
        "files.listing" => {
            if peer_id != shown {
                return true;
            }
            FILES.with(|f| {
                let mut d = f.dir.peek();
                let error = str_of(&body["error"]);
                if !d.path.is_empty() && d.path != str_of(&body["path"]) && error.is_empty() {
                    return;
                }
                d.loading = false;
                d.error = error;
                if d.error.is_empty() {
                    d.path = str_of(&body["path"]);
                    d.root = str_of(&body["root"]);
                    d.entries = body["entries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|e| PhoneEntry {
                            name: str_of(&e["name"]),
                            path: format!("{}/{}", d.path, str_of(&e["name"])),
                            dir: e["dir"].as_bool().unwrap_or(false),
                            size: e["size"].as_i64().unwrap_or(0),
                            mtime: e["mtime"].as_i64().unwrap_or(0),
                        })
                        .collect();
                    d.entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| lower(&a.name).cmp(&lower(&b.name))));
                }
                f.dir.set(d);
            });
        }
        "files.thumb" => {
            let jpeg = str_of(&body["jpeg"]);
            if !jpeg.is_empty() && peer_id == shown {
                if let Some(picture) = decode_to_image_bitmap(&base64(&jpeg)) {
                    FILES.with(|f| {
                        let mut m = f.thumbs.peek();
                        m.insert(str_of(&body["path"]), picture);
                        f.thumbs.set(m);
                    });
                }
            }
        }
        "files.changed" => {
            relay_landed(s, peer_id, &str_of(&body["path"]));
            let dir = FILES.with(|f| f.dir.peek().path);
            if peer_id == shown && str_of(&body["path"]) == dir {
                ask_dir(s, &dir);
            }
        }
        "files.error" => {
            let error = str_of(&body["error"]);
            let is_shown = peer_id == shown;
            if is_shown {
                FILES.with(|f| {
                    let mut d = f.dir.peek();
                    d.loading = false;
                    if error == "no_permission" || error == "not_shared" {
                        d.error = error.clone();
                    }
                    f.dir.set(d);
                });
            }
            if error == "no_permission" || error == "not_shared" {
            } else if error == "exists" {
                s.notice(fill(&tr("Bu adla bir öğe zaten var: {}"), &[str_of(&body["path"])]));
            } else if error == "bad_name" {
                s.notice(tr("Bu ad kullanılamaz"));
            } else if error == "into_itself" {
                s.notice(tr("Bir klasör kendi içine yapıştırılamaz"));
            } else {
                let name = s.peers.peek().into_iter().find(|p| p.id == peer_id).map(|p| p.name).unwrap_or(peer_id.into());
                s.notice(fill(&tr("{} üzerinde yapılamadı: {}"), &[name, error]));
            }
        }
        "gallery.page" => {
            if peer_id != shown {
                return true;
            }
            FILES.with(|f| {
                f.gallery_loading.set(false);
                let error = str_of(&body["error"]);
                f.gallery_error.set(error.clone());
                if !error.is_empty() {
                    return;
                }
                let offset = body["offset"].as_i64().unwrap_or(0);
                f.gallery_total.set(body["total"].as_i64().unwrap_or(0) as i32);
                let mut list = f.gallery.peek();
                if offset == 0 {
                    list.clear();
                }
                if list.len() as i64 != offset {
                    return; // (a page asked twice)
                }
                list.extend(body["items"].as_array().into_iter().flatten().map(|g| GalleryItem {
                    id: g["id"].as_i64().unwrap_or(0),
                    name: str_of(&g["name"]),
                    path: str_of(&g["path"]),
                    album: str_of(&g["album"]),
                    size: g["size"].as_i64().unwrap_or(0),
                    date: g["date"].as_i64().unwrap_or(0),
                    duration: g["duration"].as_i64().unwrap_or(0),
                    video: g["video"].as_bool().unwrap_or(false),
                }));
                f.gallery.set(list);
            });
        }
        "gallery.thumb" => {
            let jpeg = str_of(&body["jpeg"]);
            if !jpeg.is_empty() && peer_id == shown {
                if let Some(picture) = decode_to_image_bitmap(&base64(&jpeg)) {
                    FILES.with(|f| {
                        let mut m = f.gallery_thumbs.peek();
                        m.insert(body["id"].as_i64().unwrap_or(0), picture);
                        f.gallery_thumbs.set(m);
                    });
                }
            }
        }
        _ => return false,
    }
    true
}

thread_local! {
    /// The views that take the window's Ctrl+V (a phone's folder shown), and how many it has given them.
    static PASTE_KEY_WANTED: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    static PASTE_KEY: MutableState<i32> = mutable_state_of(0);
}

impl App {
    /// The window's Ctrl+V that its focused path left (wherever focus is, or nowhere): taken, and true, while a view
    /// asks for it ([`App::want_paste_key`]); the view sees [`App::paste_key_serial`] grow.
    pub fn window_paste_key(&self) -> bool {
        if PASTE_KEY_WANTED.with(|w| w.get()) <= 0 {
            return false;
        }
        PASTE_KEY.with(|k| k.set(k.peek() + 1));
        true
    }
    pub fn paste_key_serial(&self) -> i32 {
        PASTE_KEY.with(|k| k.value())
    }
    /// A view shown (`on`) or gone that takes the window's Ctrl+V.
    pub fn want_paste_key(&self, on: bool) {
        PASTE_KEY_WANTED.with(|w| w.set(w.get() + if on { 1 } else { -1 }));
    }

    pub fn file_devices(&self) -> Vec<Peer> {
        with(|s| {
            s.peers.value(); // (read: a change shows)
            file_devices_of(s)
        })
    }
    pub fn files_peer(&self) -> String {
        FILES.with(|f| f.shown.value())
    }
    pub fn set_files_peer(&self, peer_id: &str) {
        FILES.with(|f| f.chosen.set(peer_id.to_string()));
        with(sync_files_peer);
    }
    pub fn phone_dir(&self) -> PhoneDir {
        FILES.with(|f| f.dir.value())
    }
    pub fn open_phone_dir(&self, path: &str) {
        with(|s| ask_dir(s, path))
    }
    pub fn refresh_phone_dir(&self) {
        let path = FILES.with(|f| f.dir.peek().path);
        with(|s| ask_dir(s, &path))
    }
    pub fn phone_thumb(&self, path: &str) -> Option<ImageBitmap> {
        let got = FILES.with(|f| f.thumbs.value().get(path).cloned());
        if got.is_none() && FILES.with(|f| f.thumbs_asked.borrow_mut().insert(path.to_string())) {
            with(|s| files_ask(s, "files.thumb_request", json!({ "path": path })));
        }
        got
    }
    /// Files of the shown device, fetched here (into the download folder), the first opened when `open`.
    pub fn download_from_phone(&self, paths: Vec<String>, open: bool) {
        with(|s| {
            sync_files_peer(s);
            let phone = FILES.with(|f| f.shown.peek());
            if phone.is_empty() || paths.is_empty() {
                return;
            }
            let names = paths
                .iter()
                .map(|p| std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
                .collect();
            FILES.with(|f| {
                let mut pulls = f.pulls.borrow_mut();
                pulls.push(Pull { peer_id: phone.clone(), names, open, dest: String::new(), sync: false });
                if pulls.len() > 20 {
                    pulls.remove(0);
                }
            });
            files_ask(s, "files.get", json!({ "paths": paths }));
            s.notice(if paths.len() == 1 { tr("Alınıyor…") } else { fill(&tr("{} öğe alınıyor…"), &[paths.len().to_string()]) });
        })
    }
    pub fn delete_phone_files(&self, paths: Vec<String>) {
        with(|s| files_ask(s, "files.delete", json!({ "paths": paths })));
    }
    pub fn rename_phone_file(&self, path: &str, name: &str) {
        with(|s| files_ask(s, "files.rename", json!({ "path": path, "name": name })));
    }
    pub fn make_phone_folder(&self, name: &str) {
        let dir = FILES.with(|f| f.dir.peek().path);
        with(|s| files_ask(s, "files.mkdir", json!({ "path": dir, "name": name })));
    }
    /// Files of this computer's sent into the folder shown (the device told first where they go).
    pub fn upload_to_phone(&self, paths: Vec<String>) {
        with(|s| {
            sync_files_peer(s);
            let (phone, dir) = FILES.with(|f| (f.shown.peek(), f.dir.peek().path));
            if phone.is_empty() || paths.is_empty() || dir.is_empty() {
                return;
            }
            let names: Vec<String> =
                paths.iter().map(|p| Path::new(p).file_name().unwrap_or_default().to_string_lossy().to_string()).collect();
            files_ask(s, "files.upload", json!({ "dir": dir, "names": names }));
            core_link::send_files(phone, paths.iter().map(PathBuf::from).collect());
        })
    }
    pub fn copy_device_files(&self, paths: Vec<String>, cut: bool) {
        with(|s| {
            sync_files_peer(s);
            let phone = FILES.with(|f| f.shown.peek());
            if paths.is_empty() || phone.is_empty() {
                return;
            }
            let n = paths.len().to_string();
            FILES.with(|f| f.clip.set(DeviceClip { peer_id: phone, paths, cut, at: super::state::now_ms() }));
            s.notice(if cut {
                fill(&tr("{} öğe kesildi: yapıştırmak için bir klasöre gidin"), &[n])
            } else {
                fill(&tr("{} öğe kopyalandı: yapıştırmak için bir klasöre gidin"), &[n])
            });
        })
    }
    pub fn device_clip(&self) -> DeviceClip {
        FILES.with(|f| f.clip.value())
    }
    pub fn clear_device_clip(&self) {
        clear_clip();
    }
    /// What was copied or cut in Files, into the folder shown: moved or copied there by the device itself, or
    /// fetched from the one it is on and passed on.
    pub fn paste_device_files(&self) {
        with(|s| {
            sync_files_peer(s);
            let clip = device_clip();
            let (to, dir) = FILES.with(|f| (f.shown.peek(), f.dir.peek().path));
            if clip.paths.is_empty() || to.is_empty() || dir.is_empty() {
                return;
            }
            if !peer_online(s, &clip.peer_id) {
                s.notice(tr("Kopyalanan dosyaların cihazı bağlı değil"));
                return;
            }
            if clip.peer_id == to {
                let kind = if clip.cut { "files.move" } else { "files.copy" };
                core_link::send_app_message(to, kind, json!({ "paths": clip.paths, "dir": dir }));
            } else {
                let Some(temp) = relay_temp(s) else { return };
                let relay = Relay { from: clip.peer_id.clone(), to, dir, temp, paths: clip.paths.clone(), cut: clip.cut, sent: false, clip: false, paste_id: 0 };
                start_relay(s, &clip.peer_id, &clip.paths, relay);
                s.notice(fill(&tr("{} öğe yapıştırılıyor…"), &[clip.paths.len().to_string()]));
            }
            if clip.cut {
                clear_clip();
            }
        })
    }
    pub fn gallery_items(&self) -> Vec<GalleryItem> {
        FILES.with(|f| f.gallery.value())
    }
    pub fn gallery_total(&self) -> i32 {
        FILES.with(|f| f.gallery_total.value())
    }
    pub fn gallery_loading(&self) -> bool {
        FILES.with(|f| f.gallery_loading.value())
    }
    pub fn gallery_error(&self) -> String {
        FILES.with(|f| f.gallery_error.value())
    }
    pub fn load_gallery(&self, more: bool) {
        with(|s| {
            sync_files_peer(s);
            let (empty, loading, len, total) = FILES.with(|f| {
                (f.shown.peek().is_empty(), f.gallery_loading.peek(), f.gallery.peek().len() as i32, f.gallery_total.peek())
            });
            if empty {
                return FILES.with(|f| f.gallery_error.set("no_phone".into()));
            }
            if more && (loading || len >= total) {
                return;
            }
            FILES.with(|f| f.gallery_loading.set(true));
            files_ask(s, "gallery.list", json!({ "offset": if more { len } else { 0 } }));
        })
    }
    pub fn gallery_thumb(&self, item: GalleryItem) -> Option<ImageBitmap> {
        let got = FILES.with(|f| f.gallery_thumbs.value().get(&item.id).cloned());
        if got.is_none() && FILES.with(|f| f.gallery_asked.borrow_mut().insert(item.id)) {
            with(|s| files_ask(s, "gallery.thumb_request", json!({ "id": item.id, "video": item.video })));
        }
        got
    }
}

#[cfg(test)]
mod tests {
    use super::sent_name;

    #[test]
    fn names_as_sent() {
        let wanted = ["a.jpg".to_string(), "b".to_string()].into_iter().collect();
        assert_eq!(sent_name("a (1).jpg", &wanted), "a.jpg");
        assert_eq!(sent_name("a.jpg", &wanted), "a.jpg");
        assert_eq!(sent_name("b (2)", &wanted), "b");
        assert_eq!(sent_name("c (x).jpg", &wanted), "c (x).jpg");
    }
}
