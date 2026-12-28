//! This computer's files, asked by a paired device (the C++ app's inStorage, serveFiles, files.thumb_request,
//! uploads, placeUpload, heldOffers): its home folder, browsed, fetched, renamed, deleted, pasted in and uploaded to
//! from the phone's Konrul — only while its user shares it ("Dosyalarımı eşleşmiş cihazlarla paylaş"). Nothing of
//! Konrul's own outside the home folder is reachable (paths are resolved, links too, and must stay under it).
//! (files.tree is a phone's: folder_sync.rs takes the answer.)
//! Android: the phone's shared storage instead (its "Tüm dosyalara erişim" permission instead of the switch), and
//! files.tree answered (a computer's folder sync); its gallery, music and small pictures are Kotlin's (MediaStore).

use super::state::{now_ms, State};
use super::types::Prompt;
use super::App;
use crate::core_link;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

/// Files a device said it would put in one of this computer's folders (`files.upload`): taken without asking, then
/// moved there.
struct Upload {
    dir: PathBuf,
    names: BTreeSet<String>,
    /// A copy across devices' (another device asked the sender for it): that device and its transfer, told where
    /// the items went (files.relay_placed).
    report: Option<(String, String)>,
}

/// A copy across devices this device sends (files.send_to): `paths` to `to`'s folder, once `to` said it takes them.
struct Forward {
    transfer: String,
    /// The device that asked for it, told of its progress (files.relay).
    asker: String,
    to: String,
    paths: Vec<PathBuf>,
    moved: bool,
    asked_at: i64,
    sent: bool,
    told_at: i64,
}

/// An offer of a paired device held a moment for its `files.upload` (then asked as usual).
struct Held {
    from: String,
    tops: Vec<String>,
    until: i64,
    prompt: Prompt,
}

thread_local! {
    static UPLOADS: RefCell<HashMap<String, Vec<Upload>>> = RefCell::new(HashMap::new());
    static FORWARDS: RefCell<Vec<Forward>> = RefCell::new(Vec::new());
    static HELD: RefCell<Vec<Held>> = RefCell::new(Vec::new());
    /// Each asker's gallery list (made again on its first page).
    static GALLERY: RefCell<HashMap<String, Vec<GalleryItem>>> = RefCell::new(HashMap::new());
}

/// A picture or video of this computer's (its pictures and videos folders).
struct GalleryItem {
    id: i64,
    name: String,
    path: PathBuf,
    album: String,
    size: u64,
    /// ms
    date: i64,
    video: bool,
}

/// The folder shared: the home folder (Android: the shared storage, /storage/emulated/0).
fn root() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        let root = crate::android::bridge::call_string("MainActivity", "storageRoot", &[])
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "/storage/emulated/0".into());
        return std::fs::canonicalize(root).ok();
    }
    #[allow(unreachable_code)]
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    std::fs::canonicalize(home).ok()
}

/// Android's "Tüm dosyalara erişim" (asked now: the user may have just taken it back).
fn files_granted() -> bool {
    #[cfg(target_os = "android")]
    return crate::android::bridge::call_bool("MainActivity", "filesGranted", &[]);
    #[allow(unreachable_code)]
    true
}

/// `path` resolved (links followed; a name that isn't there yet under its folder resolved).
fn resolved(path: &Path) -> Option<PathBuf> {
    if let Ok(p) = std::fs::canonicalize(path) {
        return Some(p);
    }
    let name = path.file_name()?;
    if matches!(Path::new(name).components().next(), Some(Component::ParentDir | Component::CurDir)) {
        return None;
    }
    Some(std::fs::canonicalize(path.parent()?).ok()?.join(name))
}

/// A path from a paired device, if it is in the shared folder ("": the folder itself).
fn in_storage(path: &str) -> Option<PathBuf> {
    let root = root()?;
    let full = if path.is_empty() { root.clone() } else { resolved(Path::new(path))? };
    full.starts_with(&root).then_some(full)
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect()
}

fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// `name` among `dir`'s, a taken one getting " (2)" … (a folder's whole name; a file's before its extension).
fn free_name(dir: &Path, name: &str, folder: bool) -> PathBuf {
    let (stem, ext) = match name.rfind('.') {
        Some(d) if d > 0 && !folder => (&name[..d], &name[d..]),
        _ => (name, ""),
    };
    let mut to = dir.join(name);
    let mut n = 2;
    while to.exists() {
        to = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    to
}

fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_all(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

/// Whether a file is a video by its name (files.thumb's frames: a few more than media_kind's).
pub(super) fn is_video_name(name: &str) -> bool {
    media_kind(name) == 2
        || name.rsplit_once('.').is_some_and(|(_, e)| matches!(e.to_ascii_lowercase().as_str(), "wmv" | "flv" | "ts" | "mts" | "m2ts" | "mpg" | "mpeg"))
}

/// 1: a picture, 2: a video (by its name's extension), 0: neither.
fn media_kind(name: &str) -> u8 {
    let Some((_, ext)) = name.rsplit_once('.') else { return 0 };
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "heic" | "heif" | "avif" => 1,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "3gp" => 2,
        _ => 0,
    }
}

pub(super) fn is_picture(name: &str) -> bool {
    media_kind(name) == 1
}

/// This computer's pictures and videos folders, or its music folder (the user's own, where they are set; Linux:
/// user-dirs.dirs).
fn media_folders(music: bool) -> Vec<PathBuf> {
    let Some(home) = root() else { return Vec::new() };
    let wanted: &[(&str, &str)] =
        if music { &[("XDG_MUSIC_DIR=", "Music")] } else { &[("XDG_PICTURES_DIR=", "Pictures"), ("XDG_VIDEOS_DIR=", "Videos")] };
    #[cfg(target_os = "linux")]
    {
        let dirs = std::fs::read_to_string(home.join(".config/user-dirs.dirs")).unwrap_or_default();
        wanted
            .iter()
            .map(|(key, default)| {
                dirs.lines()
                    .filter_map(|l| l.strip_prefix(key))
                    .map(|v| v.trim_matches('"').replacen("$HOME", &home.display().to_string(), 1))
                    .map(PathBuf::from)
                    .filter(|p| *p != home)
                    .last()
                    .unwrap_or_else(|| home.join(default))
            })
            .collect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        wanted.iter().map(|(_, default)| home.join(default)).collect()
    }
}

/// Every picture and video in the media folders (hidden ones left out), newest first; at most 50 000.
fn scan_media() -> Vec<GalleryItem> {
    use std::hash::{Hash, Hasher};
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for folder in media_folders(false) {
        let mut todo = vec![folder];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let Ok(m) = std::fs::metadata(e.path()) else { continue };
                if m.is_dir() {
                    todo.push(e.path());
                    continue;
                }
                let kind = media_kind(&name);
                if kind == 0 || out.len() >= 50_000 || !seen.insert(e.path()) {
                    continue;
                }
                let mut h = std::collections::hash_map::DefaultHasher::new();
                e.path().hash(&mut h);
                out.push(GalleryItem {
                    id: (h.finish() & 0x3f_ffff_ffff_ffff) as i64,
                    name,
                    album: d.file_name().unwrap_or_default().to_string_lossy().to_string(),
                    path: e.path(),
                    size: m.len(),
                    date: mtime(&m) * 1000,
                    video: kind == 2,
                });
            }
        }
    }
    out.sort_by(|a, b| b.date.cmp(&a.date));
    out
}

/// A device's ask of this computer's files; false if it isn't one.
pub(super) fn handle(s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    if !matches!(
        kind,
        "files.list" | "files.get" | "files.delete" | "files.rename" | "files.mkdir" | "files.copy" | "files.move"
            | "files.upload" | "files.read" | "files.thumb_request" | "gallery.list" | "gallery.thumb_request"
            | "media.list" | "media.thumb" | "files.tree" | "files.search" | "files.preview_read" | "files.preview_stop"
            | "files.send_to" | "files.upload_ready" | "files.upload_refused"
    ) {
        return false;
    }
    // (a phone's gallery, music and small pictures: its MediaStore's, Kotlin's; a computer gets no files.tree)
    let phone = !crate::is_desktop();
    let media = matches!(kind, "files.thumb_request" | "gallery.list" | "gallery.thumb_request" | "media.list" | "media.thumb");
    if (phone && media) || (!phone && kind == "files.tree") {
        return false;
    }
    let peer = peer_id.to_string();
    // (an asker's "req" comes back in the answer: how the API pairs them)
    let req = body.get("req").filter(|r| !r.is_null()).cloned();
    let answer = |k: &'static str, mut v: Value| {
        if let Some(r) = &req {
            v["req"] = r.clone();
        }
        core_link::send_app_message(peer.clone(), k, v)
    };
    let failed = |path: &str, error: &str| {
        // (a copy across devices' files.upload: its sender told, which tells the device that asked)
        if kind == "files.upload"
            && let Some(t) = body["transfer_id"].as_str()
        {
            core_link::send_app_message(peer.clone(), "files.upload_refused", json!({ "transfer_id": t, "error": error }));
            return;
        }
        answer(match kind {
            "files.list" => "files.listing",
            _ => "files.error",
        }, json!({ "path": path, "error": error }))
    };
    if !s.peers.peek().iter().any(|p| p.id == peer_id && p.paired) {
        return true;
    }
    if phone && !files_granted() {
        if kind == "files.tree" {
            answer("files.tree", json!({ "tag": str_of(&body["tag"]), "error": "no_permission" }));
        } else {
            failed(&str_of(&body["path"]), "no_permission");
        }
        return true;
    }
    if !phone && !App.share_files() {
        if kind == "gallery.list" {
            answer("gallery.page", json!({ "offset": 0, "error": "not_shared" }));
        } else if !kind.ends_with("thumb_request") || req.is_some() {
            failed(&str_of(&body["path"]), "not_shared");
        }
        return true;
    }
    let root = root().unwrap_or_default();
    match kind {
        "files.list" => {
            let Some(dir) = in_storage(&str_of(&body["path"])).filter(|d| d.is_dir()) else {
                failed(&str_of(&body["path"]), "not_found");
                return true;
            };
            let mut entries = Vec::new();
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if is_trashed(&e.file_name().to_string_lossy()) {
                    continue; // (in the trash: not shown where it was)
                }
                let Ok(m) = std::fs::metadata(e.path()) else { continue };
                entries.push(json!({
                    "name": e.file_name().to_string_lossy(),
                    "dir": m.is_dir(),
                    "size": if m.is_dir() { 0 } else { m.len() },
                    "mtime": mtime(&m),
                }));
            }
            answer("files.listing", json!({ "path": dir.display().to_string(), "root": root.display().to_string(), "entries": entries }));
        }
        "files.get" => {
            let paths: Vec<PathBuf> = strings(&body["paths"]).iter().filter_map(|p| in_storage(p)).filter(|p| p.exists()).collect();
            if paths.is_empty() {
                failed("", "not_found");
            } else {
                // (the asker's id for it, the API's)
                match body["transfer_id"].as_str().filter(|t| !t.is_empty() && t.len() <= 64) {
                    Some(t) => core_link::send_files_as(peer.clone(), paths, t.to_string()),
                    None => core_link::send_files(peer.clone(), paths),
                }
            }
        }
        "files.search" => {
            let Some(dir) = in_storage(&str_of(&body["path"])).filter(|d| d.is_dir()) else {
                failed(&str_of(&body["path"]), "not_found");
                return true;
            };
            let query = fold(str_of(&body["query"]).trim());
            if query.is_empty() {
                failed(&str_of(&body["path"]), "bad_request");
                return true;
            }
            let hidden = body["hidden"].as_bool().unwrap_or(false);
            let offset = body["offset"].as_u64().unwrap_or(0) as usize;
            let limit = match body["limit"].as_u64().unwrap_or(0) as usize {
                0 => SEARCH_PAGE,
                l => l.min(SEARCH_PAGE),
            };
            let search = search(&peer, dir.clone(), query.clone(), hidden, body["cancel"].as_bool().unwrap_or(false));
            let (entries, total, done, cut) = match &search {
                Some(found) => {
                    let f = found.found.lock().unwrap();
                    (f.0.iter().skip(offset).take(limit).cloned().collect::<Vec<Value>>(), f.0.len(), f.1, f.2)
                }
                None => (Vec::new(), 0, true, false),
            };
            answer("files.found", json!({ "path": dir.display().to_string(), "query": str_of(&body["query"]), "entries": entries,
                                          "offset": offset, "total": total, "done": done, "cut": cut }));
        }
        "files.delete" => {
            let mut parent = String::new();
            for p in strings(&body["paths"]) {
                let Some(full) = in_storage(&p).filter(|f| *f != root) else { continue };
                parent = full.parent().map(|d| d.display().to_string()).unwrap_or_default();
                // (to the trash, not deleted for good: a mistake can be undone)
                match to_trash(&full) {
                    Ok(changed) => crate::files::media_changed(&changed),
                    Err(e) => {
                        failed(&p, &e);
                        return true;
                    }
                }
            }
            answer("files.changed", json!({ "path": parent }));
        }
        "files.rename" | "files.mkdir" => {
            let name = str_of(&body["name"]);
            if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
                failed(&name, "bad_name");
                return true;
            }
            let Some(at) = in_storage(&str_of(&body["path"])) else {
                failed(&str_of(&body["path"]), "not_found");
                return true;
            };
            let dir = if kind == "files.mkdir" { at.clone() } else { at.parent().map(Path::to_path_buf).unwrap_or_default() };
            if kind == "files.rename" && at == root {
                failed(&name, "not_found");
                return true;
            }
            if dir.join(&name).exists() {
                failed(&name, "exists");
                return true;
            }
            let r = if kind == "files.mkdir" { std::fs::create_dir(dir.join(&name)) } else { std::fs::rename(&at, dir.join(&name)) };
            if let Err(e) = r {
                failed(&name, &e.to_string());
                return true;
            }
            if kind == "files.rename" {
                crate::files::media_changed(&[at.display().to_string(), dir.join(&name).display().to_string()]);
            }
            answer("files.changed", json!({ "path": dir.display().to_string() }));
        }
        "files.copy" | "files.move" => {
            // A paste on this computer: the paths into `dir` (a name taken gets " (2)" …).
            let Some(dest) = in_storage(&str_of(&body["dir"])).filter(|d| d.is_dir()) else {
                failed(&str_of(&body["dir"]), "not_found");
                return true;
            };
            let mut changed = BTreeSet::from([dest.display().to_string()]);
            for p in strings(&body["paths"]) {
                let Some(from) = in_storage(&p).filter(|f| *f != root && f.exists()) else { continue };
                if dest.starts_with(&from) {
                    failed(&p, "into_itself");
                    return true;
                }
                let name = from.file_name().unwrap_or_default().to_string_lossy().to_string();
                if kind == "files.move" && dest.join(&name) == from {
                    continue;
                }
                let to = free_name(&dest, &name, from.is_dir());
                let r = if kind == "files.move" {
                    std::fs::rename(&from, &to).or_else(|_| {
                        // (another file system: copied, then gone)
                        copy_all(&from, &to)?;
                        if from.is_dir() { std::fs::remove_dir_all(&from) } else { std::fs::remove_file(&from) }
                    })
                } else {
                    copy_all(&from, &to)
                };
                if kind == "files.move" {
                    changed.insert(from.parent().map(|d| d.display().to_string()).unwrap_or_default());
                }
                if let Err(e) = r {
                    failed(&p, &e.to_string());
                    return true;
                }
                let mut moved = vec![to.display().to_string()];
                if kind == "files.move" {
                    moved.push(from.display().to_string());
                }
                crate::files::media_changed(&moved);
            }
            for d in changed {
                answer("files.changed", json!({ "path": d }));
            }
        }
        "files.upload" => {
            let dir = in_storage(&str_of(&body["dir"]));
            if let (Some(d), true) = (&dir, body["mkdir"].as_bool().unwrap_or(false)) {
                let _ = std::fs::create_dir_all(d);
            }
            let Some(dir) = dir.filter(|d| d.is_dir()) else {
                failed(&str_of(&body["dir"]), "not_found");
                return true;
            };
            let names = strings(&body["names"]).into_iter().collect();
            // (a copy across devices: its sender waits for this word, and the device that asked hears where they went)
            let transfer = body["transfer_id"].as_str().filter(|t| !t.is_empty() && t.len() <= 64).map(String::from);
            let report = transfer.clone().zip(body["report_to"].as_str().filter(|r| !r.is_empty()).map(String::from)).map(|(t, r)| (r, t));
            UPLOADS.with(|u| u.borrow_mut().entry(peer.clone()).or_default().push(Upload { dir, names, report }));
            if let Some(t) = transfer {
                core_link::send_app_message(peer.clone(), "files.upload_ready", json!({ "transfer_id": t }));
            }
            release_held(s);
        }
        "gallery.list" => {
            // A page of 120 (the list made again on the first).
            let offset = body["offset"].as_u64().unwrap_or(0) as usize;
            let page = GALLERY.with(|g| {
                let mut g = g.borrow_mut();
                let list = g.entry(peer.clone()).or_default();
                if offset == 0 || list.is_empty() {
                    *list = scan_media();
                }
                let items: Vec<Value> = list
                    .iter()
                    .skip(offset)
                    .take(120)
                    .map(|i| {
                        json!({ "id": i.id, "name": i.name, "path": i.path.display().to_string(), "album": i.album, "size": i.size,
                                "date": i.date, "duration": 0, "video": i.video })
                    })
                    .collect();
                json!({ "offset": offset, "total": list.len(), "items": items })
            });
            answer("gallery.page", page);
        }
        "gallery.thumb_request" => {
            let id = body["id"].as_i64().unwrap_or(-1);
            let path = GALLERY.with(|g| g.borrow().get(&peer).and_then(|l| l.iter().find(|i| i.id == id && !i.video).map(|i| i.path.clone())));
            if let Some(path) = path {
                thumb(peer.clone(), "gallery.thumb", json!({ "id": id }), path, 256, false);
            }
        }
        "media.list" | "media.thumb" => media_api(peer.clone(), kind, body, req.clone()),
        "files.tree" => {
            // Every file under a folder (a computer's folder sync's view of it): its path in it, size, time.
            let tag = str_of(&body["tag"]);
            let Some(dir) = in_storage(&str_of(&body["path"])).filter(|d| d.is_dir()) else {
                answer("files.tree", json!({ "tag": tag, "error": "not_found" }));
                return true;
            };
            let mut files = Vec::new();
            let mut todo = vec![dir.clone()];
            while let Some(d) = todo.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let Ok(m) = std::fs::metadata(e.path()) else { continue };
                    if m.is_dir() {
                        todo.push(e.path());
                        continue;
                    }
                    if files.len() >= 8000 {
                        answer("files.tree", json!({ "tag": tag, "error": "too_many" }));
                        return true;
                    }
                    let rel = e.path().strip_prefix(&dir).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                    files.push(json!({ "rel": rel, "size": m.len(), "mtime": mtime(&m) }));
                }
            }
            answer("files.tree", json!({ "tag": tag, "path": dir.display().to_string(), "files": files }));
        }
        "files.read" => {
            // A piece of a file (the files API's files.read and files.stream): at most 512 KiB, base64.
            let path = str_of(&body["path"]);
            let Some(full) = in_storage(&path) else {
                failed(&path, "not_found");
                return true;
            };
            let Ok(m) = std::fs::metadata(&full) else {
                failed(&path, "not_found");
                return true;
            };
            if m.is_dir() {
                failed(&path, "is_a_folder");
                return true;
            }
            let offset = body["offset"].as_i64().unwrap_or(0).max(0) as u64;
            let length = body["length"].as_i64().unwrap_or(0).clamp(0, 512 * 1024) as u64;
            let mut bytes = Vec::new();
            if length > 0 && offset < m.len() {
                use std::io::{Read, Seek, SeekFrom};
                let read = std::fs::File::open(&full).and_then(|mut f| {
                    f.seek(SeekFrom::Start(offset))?;
                    f.take(length).read_to_end(&mut bytes)
                });
                if read.is_err() || bytes.is_empty() {
                    failed(&path, "read_failed");
                    return true;
                }
            }
            answer("files.data", json!({ "path": path, "offset": offset, "size": m.len(), "data": base64_encode(&bytes) }));
        }
        "files.preview_read" => {
            // files.stream's preview (model/preview_stream.rs): a video's next bytes, made 720p as they are pulled.
            let path = str_of(&body["path"]);
            let Some(full) = in_storage(&path).filter(|f| f.is_file()) else {
                failed(&path, "not_found");
                return true;
            };
            if media_kind(&full.file_name().unwrap_or_default().to_string_lossy()) != 2 {
                failed(&path, "not_a_video");
                return true;
            }
            let (peer, req) = (peer.clone(), req.clone());
            super::preview_stream::pull(peer_id, body, full, move |k, mut v| {
                if let Some(r) = &req {
                    v["req"] = r.clone();
                }
                core_link::send_app_message(peer.clone(), k, v)
            });
        }
        "files.preview_stop" => super::preview_stream::stop(peer_id, body),
        "files.send_to" => {
            // Another device's ask: these files put into `to`'s folder `dir` by this device (its files.upload, then
            // the files), the asker told how it goes (files.relay).
            let Some(transfer) = body["transfer_id"].as_str().filter(|t| !t.is_empty() && t.len() <= 64).map(String::from) else { return true };
            let tell = |state: &str, error: &str| {
                core_link::send_app_message(peer.clone(), "files.relay", json!({ "transfer_id": transfer, "state": state, "error": error }))
            };
            let to = str_of(&body["to"]);
            let paths: Vec<PathBuf> = strings(&body["paths"]).iter().filter_map(|p| in_storage(p)).filter(|p| p.exists() && *p != root).collect();
            if paths.is_empty() {
                tell("failed", "not_found");
                return true;
            }
            match s.peers.peek().into_iter().find(|p| p.id == to && p.paired) {
                _ if to == peer_id => tell("failed", "bad_request"),
                None => tell("failed", "not_paired"),
                Some(p) if !p.online => tell("failed", "device_offline"),
                Some(_) => {
                    let names: Vec<String> = paths.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().to_string()).collect();
                    FORWARDS.with(|f| {
                        f.borrow_mut().push(Forward { transfer: transfer.clone(), asker: peer.clone(), to: to.clone(), paths, moved: body["move"].as_bool().unwrap_or(false),
                                                      asked_at: now_ms(), sent: false, told_at: 0 })
                    });
                    core_link::send_app_message(to, "files.upload", json!({ "dir": str_of(&body["dir"]), "names": names, "transfer_id": transfer, "report_to": peer.clone() }));
                }
            }
        }
        "files.upload_ready" | "files.upload_refused" => {
            // The receiving device's word on a copy across: its files sent now, or the asker told why not.
            let transfer = str_of(&body["transfer_id"]);
            let Some(i) = FORWARDS.with(|f| f.borrow().iter().position(|w| w.transfer == transfer && w.to == peer_id && !w.sent)) else { return true };
            if kind == "files.upload_refused" {
                let w = FORWARDS.with(|f| f.borrow_mut().remove(i));
                core_link::send_app_message(w.asker, "files.relay", json!({ "transfer_id": transfer, "state": "failed", "error": str_of(&body["error"]) }));
            } else {
                let (paths, asker) = FORWARDS.with(|f| {
                    let mut f = f.borrow_mut();
                    f[i].sent = true;
                    (f[i].paths.clone(), f[i].asker.clone())
                });
                core_link::send_files_as(peer.clone(), paths, transfer.clone());
                core_link::send_app_message(asker, "files.relay", json!({ "transfer_id": transfer, "state": "running", "bytes_done": 0, "bytes_total": 0 }));
            }
        }
        "files.thumb_request" => {
            // A small picture of a picture, a video's frame (a second in), or a song's cover; "" when there is none.
            let path = str_of(&body["path"]);
            let size = body["size"].as_i64().unwrap_or(256).clamp(32, 1024) as i32;
            let key = json!({ "path": path, "size": size });
            if let Some(full) = in_storage(&path).filter(|f| f.is_file()) {
                let name = full.file_name().unwrap_or_default().to_string_lossy().to_string();
                if is_picture(&name) {
                    thumb(peer.clone(), "files.thumb", key, full, size, false);
                } else if is_video_name(&name) {
                    video_thumb(peer.clone(), "files.thumb", key, full, size);
                } else if super::media_info::is_audio(&name) {
                    thumb(peer.clone(), "files.thumb", key, full, size, true);
                }
            }
        }
        _ => {}
    }
    true
}

pub(super) fn base64_encode(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

type Job = Box<dyn FnOnce() + Send>;

/// Work for devices browsing this computer (small pictures, a video's frame, the music list) on up to four worker
/// threads (a slow video not holding the pictures behind it); more than 400 waiting: the newest left out (a device
/// scrolling fast asks again).
static WORK: std::sync::Mutex<(std::collections::VecDeque<Job>, usize)> = std::sync::Mutex::new((std::collections::VecDeque::new(), 0));

fn queue_work(job: Job) {
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
    let mut w = WORK.lock().unwrap();
    if w.0.len() > 400 {
        return;
    }
    w.0.push_back(job);
    if w.1 >= workers {
        return;
    }
    w.1 += 1;
    std::thread::spawn(|| loop {
        let job = {
            let mut w = WORK.lock().unwrap();
            match w.0.pop_front() {
                Some(j) => j,
                None => {
                    w.1 -= 1;
                    return;
                }
            }
        };
        job();
    });
}

/// A small picture of a picture file, or of a song's cover (`cover`): JPEG, base64, `size` px on its longer side at most, made off
/// the UI thread and sent ("" if there is none, for a song).
/// A computer's video's picture for media.thumb: its frame at one second (or its first), JPEG, `size` on its longer
/// side, decoded by the media engine a player here would use; "" when there is none. The platform's engine is made
/// on the UI thread (its maker is the UI thread's), its frame decoder run on the worker.
#[cfg(not(target_os = "android"))]
fn video_thumb(peer: String, kind: &'static str, mut key: Value, full: PathBuf, size: i32) {
    use kompoz::media_engine::engine::{make_playback_engine, EngineConfig};
    use kompoz::media_engine::SeekMode;
    let decoder = make_playback_engine(&EngineConfig::default()).frame_decoder();
    queue_work(Box::new(move || {
        let uri = full.display().to_string();
        let none = std::collections::BTreeMap::new();
        let frame = decoder.and_then(|d| d(&uri, 1000, SeekMode::EXACT, &none).or_else(|| d(&uri, 0, SeekMode::EXACT, &none)));
        let jpeg = frame.and_then(|f| {
            if f.width <= 0 || f.height <= 0 || f.rgba.len() < (f.width * f.height * 4) as usize {
                return None;
            }
            // (its pixels' aspect ratio and then `size`, never larger)
            let (w, h) = (f.display_width(), f.height);
            let image = kompoz::graphics::image::ImageBitmap::from_pixels(f.width, f.height, f.rgba)?;
            let scale = (size as f64 / w.max(h) as f64).min(1.0);
            let (nw, nh) = (((w as f64 * scale).round() as i32).max(1), ((h as f64 * scale).round() as i32).max(1));
            small_jpeg(kompoz::graphics::image::resize_exact(&image, nw, nh))
        });
        key["jpeg"] = jpeg.map(|j| base64_encode(&j)).unwrap_or_default().into();
        core_link::send_app_message(peer, kind, key);
    }));
}

#[cfg(target_os = "android")]
fn video_thumb(peer: String, kind: &'static str, mut key: Value, _full: PathBuf, _size: i32) {
    key["jpeg"] = "".into();
    core_link::send_app_message(peer, kind, key);
}

fn thumb(peer: String, kind: &'static str, mut key: Value, full: PathBuf, size: i32, cover: bool) {
    queue_work(Box::new(move || {
        let bytes = if cover {
            let mut c = Vec::new();
            let _ = super::media_info::read_audio(&full, Some(&mut c));
            if c.is_empty() {
                c = folder_cover(&full);
            }
            c
        } else {
            std::fs::read(&full).unwrap_or_default()
        };
        // (decoded already small, a JPEG by its DCT scaling, and upright as its EXIF says)
        let image = (!bytes.is_empty() && bytes.len() <= 80_000_000)
            .then(|| {
                use kompoz::graphics::image::{decode_image_oriented, ExifOrientationPolicy, ImageRequestSize};
                let mut request = ImageRequestSize::new(size, size, false);
                request.jpeg_dct_scaling = true;
                decode_image_oriented(&bytes, request, ExifOrientationPolicy::RespectPerformant)
            })
            .flatten();
        // (no picture: said at once, "" — not left to time out)
        let Some(mut image) = image else {
            key["jpeg"] = "".into();
            core_link::send_app_message(peer, kind, key);
            return;
        };
        let mut sample = 1;
        while image.width().max(image.height()) / (sample * 2) >= size {
            sample *= 2;
        }
        if sample > 1 {
            image = kompoz::graphics::image::scale_down(&image, sample);
        }
        // (then exactly `size` on its longer side: small enough for Android's 1 MB binder answers)
        let (w, h) = (image.width(), image.height());
        if w.max(h) > size {
            let (nw, nh) = if w >= h { (size, (h * size / w).max(1)) } else { ((w * size / h).max(1), size) };
            image = kompoz::graphics::image::resize_exact(&image, nw, nh);
        }
        key["jpeg"] = small_jpeg(image).map(|j| base64_encode(&j)).unwrap_or_default().into();
        core_link::send_app_message(peer, kind, key);
    }));
}

/// files.search's most results, and the most one answer carries (asked again from `offset` for the rest).
const SEARCH_MOST: usize = 5000;
const SEARCH_PAGE: usize = 2000;

/// A search under a folder, run on a thread of its own: what it found so far (results, done, cut at SEARCH_MOST).
struct Search {
    peer: String,
    dir: PathBuf,
    query: String,
    hidden: bool,
    found: std::sync::Mutex<(Vec<Value>, bool, bool)>,
    stop: std::sync::atomic::AtomicBool,
    /// when it was last asked about (ms): one left alone 30 seconds stops
    asked: std::sync::atomic::AtomicI64,
}

static SEARCHES: std::sync::Mutex<Vec<std::sync::Arc<Search>>> = std::sync::Mutex::new(Vec::new());

/// A name as searches compare it: lower case, Turkish's i, I, İ and ı all one.
fn fold(name: &str) -> String {
    name.chars().flat_map(|c| -> Vec<char> {
        match c {
            'İ' | 'I' | 'ı' => vec!['i'],
            c => c.to_lowercase().collect(),
        }
    }).collect()
}

/// A device's search (the same one asked again, or a new one started); none when `cancel` stops it. A device keeps
/// at most four; one not asked about for 30 seconds stops.
fn search(peer: &str, dir: PathBuf, query: String, hidden: bool, cancel: bool) -> Option<std::sync::Arc<Search>> {
    use std::sync::atomic::Ordering;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let mut all = SEARCHES.lock().unwrap();
    all.retain(|f| {
        let keep = now - f.asked.load(Ordering::Relaxed) < 30_000
            && !(cancel && f.peer == peer && f.dir == dir && f.query == query && f.hidden == hidden);
        if !keep {
            f.stop.store(true, Ordering::Relaxed);
        }
        keep
    });
    if cancel {
        return None;
    }
    if let Some(f) = all.iter().find(|f| f.peer == peer && f.dir == dir && f.query == query && f.hidden == hidden) {
        f.asked.store(now, Ordering::Relaxed);
        return Some(f.clone());
    }
    while all.iter().filter(|f| f.peer == peer).count() >= 4 {
        let oldest = all.iter().enumerate().filter(|(_, f)| f.peer == peer).min_by_key(|(_, f)| f.asked.load(Ordering::Relaxed)).map(|(i, _)| i)?;
        all.remove(oldest).stop.store(true, Ordering::Relaxed);
    }
    let found = std::sync::Arc::new(Search {
        peer: peer.to_string(), dir, query, hidden, found: Default::default(), stop: Default::default(), asked: now.into(),
    });
    all.push(found.clone());
    let run = found.clone();
    std::thread::spawn(move || {
        // (shallow folders first; a link to a folder listed, not gone into)
        let mut queue = std::collections::VecDeque::from([run.dir.clone()]);
        while let Some(d) = queue.pop_front() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                if run.stop.load(Ordering::Relaxed) {
                    return;
                }
                let name = e.file_name().to_string_lossy().to_string();
                if is_trashed(&name) || (name.starts_with('.') && !run.hidden) {
                    continue;
                }
                let Ok(own) = std::fs::symlink_metadata(e.path()) else { continue };
                let link = own.file_type().is_symlink();
                let m = if link { std::fs::metadata(e.path()).unwrap_or(own) } else { own };
                if m.is_dir() && !link {
                    queue.push_back(e.path());
                }
                if fold(&name).contains(&run.query) {
                    let mut f = run.found.lock().unwrap();
                    f.0.push(json!({ "path": e.path().display().to_string(), "name": name, "dir": m.is_dir(),
                                     "size": if m.is_dir() { 0 } else { m.len() }, "mtime": mtime(&m) }));
                    if f.0.len() >= SEARCH_MOST {
                        (f.1, f.2) = (true, true);
                        return;
                    }
                }
            }
        }
        run.found.lock().unwrap().1 = true;
    });
    Some(found)
}

/// A name Android's media store keeps in its trash (or a write not yet done): `.trashed-<expiry>-name`, `.pending-…`.
fn is_trashed(name: &str) -> bool {
    name.starts_with(".trashed-") || name.starts_with(".pending-")
}

/// A file or folder moved to the trash; the paths the media store should look at again. Android: each file marked
/// trashed in the media store, which renames it `.trashed-<30 days on>-name` where it is (Files and Photos show it,
/// restore it, and empty it when it expires; renamed so here if the store won't); a folder keeps its folders. A computer: its trash (gio, the Recycle Bin).
fn to_trash(full: &Path) -> Result<Vec<String>, String> {
    #[cfg(target_os = "android")]
    {
        fn files(at: &Path, out: &mut Vec<PathBuf>) {
            if at.is_dir() {
                for e in std::fs::read_dir(at).into_iter().flatten().flatten() {
                    files(&e.path(), out);
                }
            } else {
                out.push(at.to_path_buf());
            }
        }
        let expires = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) + 30 * 86_400;
        let mut all = Vec::new();
        files(full, &mut all);
        let mut changed = Vec::new();
        for f in all {
            let name = f.file_name().unwrap_or_default().to_string_lossy().to_string();
            if is_trashed(&name) {
                continue;
            }
            // (the media store's own way first; else renamed as it would, and shown to it)
            let path = f.display().to_string();
            if crate::android::bridge::call_bool("MainActivity", "trashFile", &[crate::android::bridge::Arg::Str(&path)]) {
                continue;
            }
            let to = f.with_file_name(format!(".trashed-{expires}-{name}"));
            std::fs::rename(&f, &to).map_err(|e| e.to_string())?;
            changed.push(path);
            changed.push(to.display().to_string());
        }
        Ok(changed)
    }
    #[cfg(not(target_os = "android"))]
    {
        if crate::files::move_to_trash(full) {
            Ok(vec![full.display().to_string()])
        } else {
            Err("trash_failed".into())
        }
    }
}

/// The most a picture's JPEG may be: base64 about 314,000 characters, which an Android app's binder answer still
/// carries (one of ~350,000 didn't arrive).
const MOST_JPEG: usize = 230 * 1024;

/// A picture as JPEG under `MOST_JPEG`: quality 85, then lower down to 45, then three quarters its size and again.
fn small_jpeg(mut image: kompoz::graphics::image::ImageBitmap) -> Option<Vec<u8>> {
    use kompoz::graphics::image::{encode_jpeg, resize_exact};
    loop {
        for quality in [85, 75, 65, 55, 45] {
            let jpeg = encode_jpeg(image.width(), image.height(), &image.pixels(), quality)?;
            if jpeg.len() <= MOST_JPEG {
                return Some(jpeg);
            }
        }
        let (w, h) = (image.width() * 3 / 4, image.height() * 3 / 4);
        if w < 32 || h < 32 {
            return None;
        }
        image = resize_exact(&image, w, h);
    }
}

/// A song without a cover of its own: its folder's picture (cover, folder, front or album, .jpg or .png, any case), as
/// music players show it.
fn folder_cover(song: &std::path::Path) -> Vec<u8> {
    let Some(dir) = song.parent() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Option<(usize, PathBuf)> = None;
    for e in entries.flatten() {
        let path = e.path();
        let (Some(stem), Some(ext)) = (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|s| s.to_str())) else { continue };
        if !matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png") {
            continue;
        }
        let Some(rank) = ["cover", "folder", "front", "album"].iter().position(|n| stem.eq_ignore_ascii_case(n)) else { continue };
        if found.as_ref().is_none_or(|(r, _)| rank < *r) {
            found = Some((rank, path));
        }
    }
    found.and_then(|(_, p)| std::fs::read(p).ok()).unwrap_or_default()
}

/// File sharing turned off: the gallery and music lists devices were paging through go.
pub(super) fn drop_lists() {
    GALLERY.with(|g| g.borrow_mut().clear());
    SONGS.lock().unwrap().lists.clear();
}

/// A song in this computer's music folder (API 5's media.list kind "audio").
#[derive(Clone)]
struct Song {
    id: i64,
    name: String,
    path: PathBuf,
    size: u64,
    date: i64,
    tags: super::media_info::AudioTags,
}

#[derive(Default)]
struct Songs {
    /// by asking device
    lists: HashMap<String, Vec<Song>>,
    /// by path: (mtime, tags)
    tags: HashMap<PathBuf, (i64, super::media_info::AudioTags)>,
}

static SONGS: std::sync::LazyLock<std::sync::Mutex<Songs>> = std::sync::LazyLock::new(Default::default);

/// Every song in the music folder (hidden ones left out; tags read once a change), by artist, album and track.
fn scan_songs() -> Vec<Song> {
    use std::hash::{Hash, Hasher};
    let mut out = Vec::new();
    for folder in media_folders(true) {
        let mut todo = vec![folder];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || out.len() >= 50_000 {
                    continue;
                }
                let Ok(m) = std::fs::metadata(e.path()) else { continue };
                if m.is_dir() {
                    todo.push(e.path());
                    continue;
                }
                if !super::media_info::is_audio(&name) {
                    continue;
                }
                let path = e.path();
                let time = mtime(&m);
                let known = SONGS.lock().unwrap().tags.get(&path).filter(|(t, _)| *t == time).map(|(_, tags)| tags.clone());
                let mut tags = known.unwrap_or_else(|| {
                    let tags = super::media_info::read_audio(&path, None).unwrap_or_default();
                    SONGS.lock().unwrap().tags.insert(path.clone(), (time, tags.clone()));
                    tags
                });
                if tags.title.is_empty() {
                    tags.title = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
                }
                let mut h = std::collections::hash_map::DefaultHasher::new();
                path.hash(&mut h);
                out.push(Song { id: (h.finish() & 0x3f_ffff_ffff_ffff) as i64, name, path, size: m.len(), date: time * 1000, tags });
            }
        }
    }
    let key = |s: &Song| (s.tags.artist.to_lowercase(), s.tags.album.to_lowercase(), s.tags.track, s.tags.title.to_lowercase());
    out.sort_by_key(key);
    out
}

/// API 5's media.list and media.thumb (answered as media.page and media.picture; an error as files.error).
fn media_api(peer: String, kind: &str, body: &Value, req: Option<Value>) {
    let with_req = move |mut v: Value| {
        if let Some(r) = &req {
            v["req"] = r.clone();
        }
        v
    };
    let audio = body["kind"].as_str() == Some("audio");
    if kind == "media.thumb" {
        let id = body["id"].as_i64().unwrap_or(-1);
        let size = body["size"].as_i64().unwrap_or(256).clamp(32, 2048) as i32;
        let path = if audio {
            SONGS.lock().unwrap().lists.get(&peer).and_then(|l| l.iter().find(|s| s.id == id).map(|s| s.path.clone()))
        } else {
            let item = GALLERY.with(|g| g.borrow().get(&peer).and_then(|l| l.iter().find(|i| i.id == id).map(|i| (i.path.clone(), i.video))));
            if let Some((path, true)) = item {
                video_thumb(peer, "media.picture", with_req(json!({ "id": id })), path, size);
                return;
            }
            item.map(|(path, _)| path)
        };
        match path {
            Some(path) => thumb(peer, "media.picture", with_req(json!({ "id": id })), path, size, audio),
            None => core_link::send_app_message(peer, "files.error", with_req(json!({ "path": "", "error": "no_thumb" }))),
        }
        return;
    }
    let offset = body["offset"].as_i64().unwrap_or(0).max(0) as usize;
    if audio {
        // (on the worker: a first look reads every song's tags)
        queue_work(Box::new(move || {
            let mut list = if offset > 0 { SONGS.lock().unwrap().lists.get(&peer).cloned().unwrap_or_default() } else { Vec::new() };
            if offset == 0 || list.is_empty() {
                list = scan_songs();
                SONGS.lock().unwrap().lists.insert(peer.clone(), list.clone());
            }
            let items: Vec<Value> = list
                .iter()
                .skip(offset)
                .take(120)
                .map(|s| {
                    json!({ "id": s.id, "name": s.name, "path": s.path.display().to_string(), "size": s.size, "date": s.date,
                            "title": s.tags.title, "artist": s.tags.artist, "album": s.tags.album, "track": s.tags.track,
                            "duration": s.tags.duration_ms, "sample_rate": s.tags.sample_rate,
                            "bits_per_sample": s.tags.bits_per_sample, "bitrate": s.tags.bitrate })
                })
                .collect();
            core_link::send_app_message(peer, "media.page", with_req(json!({ "offset": offset, "total": list.len(), "items": items })));
        }));
        return;
    }
    let page = GALLERY.with(|g| {
        let mut g = g.borrow_mut();
        let list = g.entry(peer.clone()).or_default();
        if offset == 0 || list.is_empty() {
            *list = scan_media();
        }
        let items: Vec<Value> = list
            .iter()
            .skip(offset)
            .take(120)
            .map(|i| {
                let (w, h) = if i.video { None } else { super::media_info::image_size(&i.path) }.unwrap_or((0, 0));
                // (a video's length: an MP4's or MOV's own, else 0)
                let duration = if i.video { super::media_info::video_duration_ms(&i.path) } else { 0 };
                json!({ "id": i.id, "name": i.name, "path": i.path.display().to_string(), "album": i.album, "size": i.size,
                        "date": i.date, "video": i.video, "width": w, "height": h, "duration": duration })
            })
            .collect();
        json!({ "offset": offset, "total": list.len(), "items": items })
    });
    core_link::send_app_message(peer, "media.page", with_req(page));
}

/// Whether every one of `tops` (an offer's top names) is one a device said it would upload.
fn upload_expected(from: &str, tops: &[String]) -> bool {
    UPLOADS.with(|u| {
        u.borrow().get(from).is_some_and(|list| !tops.is_empty() && tops.iter().all(|t| list.iter().any(|up| up.names.contains(t))))
    })
}

/// An offer: taken now if it is an upload said before; a paired device's held a moment for its word (true: no
/// need to ask now).
pub(super) fn offer_taken(s: &State, from: &str, tops: &[String], prompt: &Prompt) -> bool {
    if upload_expected(from, tops) {
        if let Some(node) = core_link::try_node() {
            node.respond(prompt.request_id, true);
        }
        return true;
    }
    if tops.is_empty() || !s.peers.peek().iter().any(|p| p.id == from && p.paired) {
        return false;
    }
    HELD.with(|h| {
        h.borrow_mut().push(Held { from: from.to_string(), tops: tops.to_vec(), until: now_ms() + 3000, prompt: prompt.clone() })
    });
    core_link::op_in(3100, core_link::OpResult::HeldOffers);
    true
}

/// Held offers: taken once expected, asked once their time is up.
pub(super) fn release_held(s: &State) {
    let now = now_ms();
    let due: Vec<(bool, Prompt)> = HELD.with(|h| {
        let mut out = Vec::new();
        h.borrow_mut().retain(|o| {
            if upload_expected(&o.from, &o.tops) {
                out.push((true, o.prompt.clone()));
                false
            } else if now >= o.until {
                out.push((false, o.prompt.clone()));
                false
            } else {
                true
            }
        });
        out
    });
    for (take, prompt) in due {
        if take {
            if let Some(node) = core_link::try_node() {
                node.respond(prompt.request_id, true);
            }
        } else {
            s.ask_offer(prompt);
        }
    }
}

/// Received files a device said were for one of this computer's folders: moved there (a name taken gets " (2)"
/// …). The paths as they are now.
pub(super) fn place_upload(s: &State, peer_id: &str, files: Vec<String>) -> Vec<String> {
    let base = PathBuf::from(s.me.peek().download_dir);
    UPLOADS.with(|u| {
        let mut all = u.borrow_mut();
        let Some(list) = all.get_mut(peer_id) else { return files };
        let mut changed = BTreeSet::new();
        // What came, by the item sent (a file, or a folder whose files these are): the upload it was for, and its
        // name there.
        let mut tops: HashMap<String, (usize, String)> = HashMap::new();
        let mut out = Vec::new();
        for f in files {
            let from = PathBuf::from(&f);
            let rel = from.strip_prefix(&base).map(Path::to_path_buf).unwrap_or_else(|_| PathBuf::from(from.file_name().unwrap_or_default()));
            let single = rel.components().count() == 1;
            let mut top = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
            let found = list.iter().position(|up| up.names.contains(&if single { super::device_files::sent_name(&top, &up.names) } else { top.clone() }));
            let Some(i) = found else {
                out.push(f);
                continue;
            };
            if single {
                top = super::device_files::sent_name(&top, &list[i].names);
            }
            let (_, name) = tops.entry(top.clone()).or_insert_with(|| {
                let to = free_name(&list[i].dir, &top, !single);
                (i, to.file_name().unwrap_or_default().to_string_lossy().to_string())
            });
            let mut to = list[i].dir.join(&*name);
            for part in rel.components().skip(1) {
                to.push(part.as_os_str());
            }
            if let Some(parent) = to.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::rename(&from, &to).is_err() && copy_all(&from, &to).is_ok() {
                let _ = std::fs::remove_file(&from);
            }
            // (a folder's emptied folders in the download folder go)
            let mut up = from.parent().map(Path::to_path_buf);
            while let Some(d) = up.filter(|d| !single && *d != base && d.starts_with(&base)) {
                if std::fs::remove_dir(&d).is_err() {
                    break;
                }
                up = d.parent().map(Path::to_path_buf);
            }
            if to.exists() {
                changed.insert(list[i].dir.display().to_string());
                out.push(to.display().to_string());
            } else {
                out.push(f);
            }
        }
        // (a copy across devices: the device that asked told where its items are)
        let mut reports: HashMap<usize, Vec<String>> = HashMap::new();
        for (i, name) in tops.values() {
            if list[*i].report.is_some() {
                reports.entry(*i).or_default().push(list[*i].dir.join(name).display().to_string());
            }
        }
        for (i, paths) in reports {
            if let Some((asker, transfer)) = &list[i].report {
                core_link::send_app_message(asker.clone(), "files.relay_placed", json!({ "transfer_id": transfer, "paths": paths }));
            }
        }
        // The items placed: no more expected (an upload with none left is done).
        for (top, (i, _)) in tops {
            list[i].names.remove(&top);
        }
        list.retain(|up| !up.names.is_empty());
        if list.is_empty() {
            all.remove(peer_id);
        }
        for d in changed {
            core_link::send_app_message(peer_id.to_string(), "files.changed", json!({ "path": d }));
        }
        out
    })
}

/// A copy across devices' transfer here went on (`progress`), ended (`done`), or failed (`error`): the asker told
/// (its progress at most twice a second); a move's files here go once they are there.
pub(super) fn forwarded(transfer: &str, progress: Option<(i64, i64)>, done: bool, error: &str) {
    let Some(i) = FORWARDS.with(|f| f.borrow().iter().position(|w| w.transfer == transfer && w.sent)) else { return };
    if let Some((d, t)) = progress {
        let (asker, due) = FORWARDS.with(|f| {
            let mut f = f.borrow_mut();
            let due = now_ms() - f[i].told_at >= 500;
            if due {
                f[i].told_at = now_ms();
            }
            (f[i].asker.clone(), due)
        });
        if due {
            core_link::send_app_message(asker, "files.relay", json!({ "transfer_id": transfer, "state": "running", "bytes_done": d, "bytes_total": t }));
        }
        return;
    }
    let w = FORWARDS.with(|f| f.borrow_mut().remove(i));
    if done && w.moved {
        let mut gone = Vec::new();
        for p in &w.paths {
            let removed = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
            if removed.is_ok() {
                gone.push(p.display().to_string());
            }
        }
        crate::files::media_changed(&gone);
    }
    core_link::send_app_message(w.asker, "files.relay", json!({ "transfer_id": transfer, "state": if done { "done" } else { "failed" }, "error": error }));
}

/// Copies across devices whose receiving device didn't say it takes them in 15 s: failed ("timeout").
pub(super) fn forward_tick() {
    let now = now_ms();
    let late: Vec<Forward> = FORWARDS.with(|f| {
        let mut f = f.borrow_mut();
        let (late, kept): (Vec<Forward>, Vec<Forward>) = f.drain(..).partition(|w| !w.sent && now - w.asked_at >= 15_000);
        *f = kept;
        late
    });
    for w in late {
        core_link::send_app_message(w.asker, "files.relay", json!({ "transfer_id": w.transfer, "state": "failed", "error": "timeout" }));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn search() {
        assert_eq!(super::fold("İstanbul IŞIK ıslak"), "istanbul işik islak");
        let dir = std::env::temp_dir().join(format!("konrul-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["a/b/c", "a/.gizli", "Ilık"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in ["a/b/c/derin-ışık.txt", "a/sığ-IŞIK.md", "a/.gizli/ışık2", "a/.ışıklı", "Ilık/x"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("a"), dir.join("a/b/ışık-bağ")).unwrap();
        let names = |hidden: bool| {
            let found = super::search("p", dir.clone(), super::fold("IŞIK"), hidden, false).unwrap();
            while !found.found.lock().unwrap().1 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let f = found.found.lock().unwrap();
            f.0.iter().map(|e| e["name"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        };
        // (shallow first; the link listed, not gone into; hidden ones only when asked)
        assert_eq!(names(false), ["sığ-IŞIK.md", "ışık-bağ", "derin-ışık.txt"]);
        let with_hidden = names(true);
        assert!(with_hidden.contains(&".ışıklı".to_string()) && with_hidden.contains(&"ışık2".to_string()), "{with_hidden:?}");
        assert!(super::search("p", dir.clone(), super::fold("IŞIK"), true, true).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn base64() {
        assert_eq!(super::base64_encode(b""), "");
        assert_eq!(super::base64_encode(b"f"), "Zg==");
        assert_eq!(super::base64_encode(b"fo"), "Zm8=");
        assert_eq!(super::base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn outside_the_home_folder() {
        assert!(super::in_storage("/etc/passwd").is_none());
        assert!(super::in_storage("").is_some());
        let home = super::root().unwrap();
        assert!(super::in_storage(&home.join("..").display().to_string()).is_none());
        assert!(super::in_storage(&home.join("no-such-konrul-file").display().to_string()).is_some());
    }
}
