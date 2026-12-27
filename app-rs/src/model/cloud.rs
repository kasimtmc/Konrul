//! Cloud drives on the computer (OneDrive, Dropbox, Google Drive), over core_link::cloud (the C++ app's
//! cloud_state.cpp): the connected accounts, each one's open folder, the downloads and uploads and their history,
//! small pictures, and the drives mounted as folders (Linux). `Drives` is a handle onto it, as `drivesState()` gives.

use super::state::{with, State};
use super::App;
use crate::core_link::{self, OpResult};
use crate::i18n::{english, fill, tr};
use kompoz::prelude::*;
use kompoz::runtime::KotlinProperties;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;

#[derive(Clone, PartialEq, Debug, Default, KotlinProperties)]
pub struct CloudAccount {
    /// "<provider>:<user>"
    pub id: String,
    /// onedrive, dropbox, gdrive
    pub provider: String,
    pub name: String,
    pub email: String,
}

#[derive(Clone, PartialEq, Debug, Default, KotlinProperties)]
pub struct CloudEntry {
    pub id: String,
    pub name: String,
    pub folder: bool,
    pub size: i64,
    /// RFC 3339 or empty
    pub modified: String,
    /// a Google document's type, else empty
    pub kind: String,
    /// as the core gave it (a download takes it back)
    pub json: String,
}

#[derive(Clone, PartialEq, Debug, Default, KotlinProperties)]
pub struct CloudFolder {
    /// "" is the drive's root
    pub id: String,
    pub name: String,
}

/// An account's tab: the folder open in it (or a search), its entries and the drive's space.
#[derive(Clone, PartialEq, Debug, KotlinProperties)]
pub struct CloudView {
    /// from the root to the open folder
    pub path: Vec<CloudFolder>,
    pub entries: Vec<CloudEntry>,
    /// non-empty: entries are this search's results
    pub search: String,
    pub loading: bool,
    pub error: String,
    pub used: i64,
    /// 0: unknown
    pub total: i64,
}

impl Default for CloudView {
    fn default() -> Self {
        Self {
            path: vec![CloudFolder::default()],
            entries: Vec::new(),
            search: String::new(),
            loading: false,
            error: String::new(),
            used: 0,
            total: 0,
        }
    }
}

/// A download or upload.
#[derive(Clone, PartialEq, Debug, Default, KotlinProperties)]
pub struct CloudJob {
    pub op: i64,
    pub account_id: String,
    pub name: String,
    pub upload: bool,
    /// a download for this paired device: sent there once it is in
    pub send_to: String,
    pub done: i64,
    pub total: i64,
    pub finished: bool,
    pub error: String,
    /// a finished download's file
    pub path: String,
    /// when it finished or failed (ms): the card goes a few seconds later
    pub ended_at: i64,
}

impl CloudJob {
    pub fn fraction(&self) -> f32 {
        if self.total > 0 {
            (self.done as f64 / self.total as f64) as f32
        } else if self.finished {
            1.0
        } else {
            0.0
        }
    }
    pub fn active(&self) -> bool {
        !self.finished && self.error.is_empty()
    }
}

/// A finished download or upload in an account's history (<data dir>/cloud-history.json).
#[derive(Clone, PartialEq, Debug, Default, KotlinProperties)]
pub struct CloudRecord {
    pub id: i64,
    pub account_id: String,
    pub name: String,
    pub upload: bool,
    pub size: i64,
    /// ms
    pub time: i64,
    /// a download's file on this computer
    pub path: String,
    /// a download that went on to this paired device
    pub send_to: String,
    /// empty: done
    pub error: String,
}

/// How an account's files are shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CloudLayout {
    #[default]
    List,
    Grid,
}

/// How long a finished card stays (it is in the history from then on).
const SHOW_DONE_MS: i64 = 6000;
const SHOW_FAILED_MS: i64 = 15000;
const HISTORY_MAX: usize = 300;
const THUMBNAILS_AT_ONCE: usize = 4;

#[derive(Clone)]
enum Kind {
    Connect,
    Disconnect,
    List,
    Search,
    Quota,
    Download,
    Upload,
    CreateFolder,
    Rename,
    Delete,
    Thumbnail,
    Mount,
    Unmount,
}

#[derive(Clone)]
struct Op {
    kind: Kind,
    account: String,
    /// List: the folder asked for; Upload/CreateFolder/Rename/Delete: the folder to reload; Thumbnail: its key
    folder: String,
}

struct Inner {
    providers: MutableState<Vec<String>>,
    accounts: MutableState<Vec<CloudAccount>>,
    connecting: MutableState<String>,
    connect_op: Cell<u64>,
    mountable: MutableState<bool>,
    mounted: MutableState<BTreeMap<String, String>>,
    mounting: MutableState<BTreeSet<String>>,
    views: MutableState<BTreeMap<String, CloudView>>,
    jobs: MutableState<Vec<CloudJob>>,
    ops: RefCell<HashMap<u64, Op>>,
    /// an account's latest list or search: older answers are dropped
    listing: RefCell<HashMap<String, u64>>,
    download_dir: RefCell<String>,
    cache_dir: RefCell<PathBuf>,
    cache_folders: Cell<u64>,
    history_path: RefCell<Option<PathBuf>>,
    history: MutableState<Vec<CloudRecord>>,
    next_record: Cell<i64>,
    layout_path: RefCell<Option<PathBuf>>,
    layout: MutableState<CloudLayout>,
    thumb_dir: RefCell<String>,
    thumbs: MutableState<HashMap<String, ImageBitmap>>,
    asked: RefCell<HashSet<String>>,
    /// key, account, entry JSON
    thumb_queue: RefCell<VecDeque<(String, String, String)>>,
    thumbs_running: Cell<usize>,
}

thread_local! {
    static D: Inner = Inner {
        providers: mutable_state_of(Vec::new()),
        accounts: mutable_state_of(Vec::new()),
        connecting: mutable_state_of(String::new()),
        connect_op: Cell::new(0),
        mountable: mutable_state_of(false),
        mounted: mutable_state_of(BTreeMap::new()),
        mounting: mutable_state_of(BTreeSet::new()),
        views: mutable_state_of(BTreeMap::new()),
        jobs: mutable_state_of(Vec::new()),
        ops: RefCell::new(HashMap::new()),
        listing: RefCell::new(HashMap::new()),
        download_dir: RefCell::new(String::new()),
        cache_dir: RefCell::new(PathBuf::new()),
        cache_folders: Cell::new(0),
        history_path: RefCell::new(None),
        history: mutable_state_of(Vec::new()),
        next_record: Cell::new(1),
        layout_path: RefCell::new(None),
        layout: mutable_state_of(CloudLayout::List),
        thumb_dir: RefCell::new(String::new()),
        thumbs: mutable_state_of(HashMap::new()),
        asked: RefCell::new(HashSet::new()),
        thumb_queue: RefCell::new(VecDeque::new()),
        thumbs_running: Cell::new(0),
    };
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn entry_from(v: &Value) -> CloudEntry {
    CloudEntry {
        id: str_of(&v["id"]),
        name: str_of(&v["name"]),
        folder: v["folder"].as_bool().unwrap_or(false),
        size: v["size"].as_i64().unwrap_or(0),
        modified: str_of(&v["modified"]),
        kind: str_of(&v["kind"]),
        json: v.to_string(),
    }
}

fn account_from(v: &Value) -> CloudAccount {
    CloudAccount { id: str_of(&v["id"]), provider: str_of(&v["provider"]), name: str_of(&v["name"]), email: str_of(&v["email"]) }
}

/// The core's messages, as people read them.
fn clean(error: &str) -> String {
    if error.contains("error sending request") || error.contains("dns error") {
        return tr("Bağlanılamadı: internet bağlantısını denetleyin");
    }
    error.to_string()
}

fn notice(text: String) {
    with(|s| s.notice(text));
}

fn thumb_key(account: &str, e: &CloudEntry) -> String {
    format!("{account}\n{}\n{}", e.id, e.modified)
}

fn update<T: Clone + 'static>(state: &MutableState<T>, change: impl FnOnce(&mut T)) {
    let mut v = state.peek();
    change(&mut v);
    state.set(v);
}

fn load_state() {
    core_link::cloud::set_english(english());
    let state = core_link::cloud::state();
    D.with(|d| {
        d.providers.set(state["providers"].as_array().into_iter().flatten().map(str_of).collect());
        d.accounts.set(state["accounts"].as_array().into_iter().flatten().map(account_from).collect());
    });
    read_mounts(&state);
}

fn read_mounts(state: &Value) {
    D.with(|d| {
        d.mountable.set(state["mountable"].as_bool().unwrap_or(false));
        let now: BTreeMap<String, String> =
            state["mounted"].as_object().into_iter().flatten().map(|(a, p)| (a.clone(), str_of(p))).collect();
        if now != d.mounted.peek() {
            d.mounted.set(now);
        }
    })
}

fn track(op: u64, what: Op) {
    if op == 0 {
        notice(tr("Bulut sürücüsü işlemi başlatılamadı"));
    } else {
        D.with(|d| d.ops.borrow_mut().insert(op, what));
    }
}

fn edit(account: &str, change: impl FnOnce(&mut CloudView)) {
    D.with(|d| update(&d.views, |all| change(all.entry(account.to_string()).or_default())));
}

fn view_of(account: &str) -> Option<CloudView> {
    D.with(|d| d.views.peek().get(account).cloned())
}

fn searching(account: &str) -> bool {
    view_of(account).is_some_and(|v| !v.search.is_empty())
}

fn open_folder(account: &str) -> String {
    view_of(account).and_then(|v| v.path.last().map(|f| f.id.clone())).unwrap_or_default()
}

fn list(account: &str) {
    let folder = open_folder(account);
    edit(account, |v| {
        v.loading = true;
        v.error.clear();
        v.search.clear();
    });
    let op = core_link::cloud::list(account.to_string(), folder.clone());
    D.with(|d| d.listing.borrow_mut().insert(account.to_string(), op));
    track(op, Op { kind: Kind::List, account: account.to_string(), folder });
    track(core_link::cloud::quota(account.to_string()), Op { kind: Kind::Quota, account: account.to_string(), folder: String::new() });
}

fn update_job(op: u64, change: impl FnOnce(&mut CloudJob)) {
    D.with(|d| {
        update(&d.jobs, |all| {
            if let Some(j) = all.iter_mut().find(|j| j.op == op as i64) {
                change(j);
            }
        })
    });
}

fn start_download(account: &str, entry: &CloudEntry, dir: String, send_to: String) {
    if entry.folder {
        return notice(tr("Klasörler indirilemiyor; içindeki dosyaları seçin"));
    }
    let op = core_link::cloud::download(account.to_string(), entry.json.clone(), dir);
    if op == 0 {
        return notice(tr("İndirme başlatılamadı"));
    }
    D.with(|d| {
        d.ops.borrow_mut().insert(op, Op { kind: Kind::Download, account: account.to_string(), folder: String::new() });
        update(&d.jobs, |all| {
            all.insert(
                0,
                CloudJob { op: op as i64, account_id: account.to_string(), name: entry.name.clone(), send_to, total: entry.size, ..Default::default() },
            )
        });
    });
}

fn next_thumbnails() {
    D.with(|d| {
        while d.thumbs_running.get() < THUMBNAILS_AT_ONCE {
            let Some((key, account, entry)) = d.thumb_queue.borrow_mut().pop_front() else { break };
            let op = core_link::cloud::thumbnail(account.clone(), entry, d.thumb_dir.borrow().clone());
            if op == 0 {
                continue;
            }
            d.ops.borrow_mut().insert(op, Op { kind: Kind::Thumbnail, account, folder: key });
            d.thumbs_running.set(d.thumbs_running.get() + 1);
        }
    })
}

fn thumbnail_done(key: String, value: Option<&Value>) {
    D.with(|d| d.thumbs_running.set(d.thumbs_running.get().saturating_sub(1)));
    if let Some(path) = value.and_then(|v| v.as_str()).filter(|p| !p.is_empty()) {
        if let Some(image) = std::fs::read(path).ok().and_then(|b| decode_to_image_bitmap(&b)) {
            if image.width() > 0 {
                D.with(|d| update(&d.thumbs, |all| _ = all.insert(key, image)));
            }
        }
    }
    next_thumbnails();
}

fn load_history() {
    let Some(path) = D.with(|d| d.history_path.borrow().clone()) else { return };
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let parsed: Value = serde_json::from_str(&text).unwrap_or_default();
    let list = D.with(|d| {
        parsed
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| {
                let id = d.next_record.get();
                d.next_record.set(id + 1);
                CloudRecord {
                    id,
                    account_id: str_of(&r["account"]),
                    name: str_of(&r["name"]),
                    upload: r["upload"].as_bool().unwrap_or(false),
                    size: r["size"].as_i64().unwrap_or(0),
                    time: r["time"].as_i64().unwrap_or(0),
                    path: str_of(&r["path"]),
                    send_to: str_of(&r["send_to"]),
                    error: str_of(&r["error"]),
                }
            })
            .collect::<Vec<_>>()
    });
    D.with(|d| d.history.set(list));
}

fn save_history() {
    let Some(path) = D.with(|d| d.history_path.borrow().clone()) else { return };
    let list: Vec<Value> = D.with(|d| d.history.peek()).iter().map(|r| {
        serde_json::json!({ "account": r.account_id, "name": r.name, "upload": r.upload, "size": r.size, "time": r.time,
                            "path": r.path, "send_to": r.send_to, "error": r.error })
    }).collect();
    let temp = path.with_extension("json.tmp");
    if std::fs::write(&temp, serde_json::to_string(&list).unwrap_or_default() + "\n").is_ok() {
        let _ = std::fs::rename(temp, path);
    }
}

/// A transfer ended: its card shows it a few seconds more, the history keeps it.
fn ended(op: u64) {
    let now = now_ms();
    let record = D.with(|d| {
        let mut record = None;
        update(&d.jobs, |all| {
            if let Some(j) = all.iter_mut().find(|j| j.op == op as i64) {
                j.ended_at = now;
                let id = d.next_record.get();
                d.next_record.set(id + 1);
                record = Some(CloudRecord {
                    id,
                    account_id: j.account_id.clone(),
                    name: j.name.clone(),
                    upload: j.upload,
                    size: j.total.max(j.done),
                    time: now,
                    path: j.path.clone(),
                    send_to: j.send_to.clone(),
                    error: j.error.clone(),
                });
            }
        });
        record
    });
    let Some(record) = record else { return };
    D.with(|d| {
        update(&d.history, |all| {
            all.insert(0, record);
            all.truncate(HISTORY_MAX);
        })
    });
    save_history();
    // (the card goes a little later)
    core_link::op_in(SHOW_FAILED_MS as u64 + 500, OpResult::CloudExpire);
    core_link::op_in(SHOW_DONE_MS as u64 + 500, OpResult::CloudExpire);
}

/// Takes off the cards whose few seconds are over.
pub(super) fn expire_jobs() {
    let now = now_ms();
    let over = |j: &CloudJob| j.ended_at > 0 && now - j.ended_at > if j.error.is_empty() { SHOW_DONE_MS } else { SHOW_FAILED_MS };
    D.with(|d| {
        if d.jobs.peek().iter().any(over) {
            update(&d.jobs, |list| list.retain(|j| !over(j)));
        }
    })
}

/// The core is up: the accounts, the history and the layout.
pub(super) fn attach(s: &State) {
    let me = s.me.peek();
    let data = PathBuf::from(&me.data_dir);
    D.with(|d| {
        *d.download_dir.borrow_mut() = me.download_dir.clone();
        let cache = data.join("cloud-cache");
        let _ = std::fs::remove_dir_all(&cache); // (what an earlier run sent on, or left half-done)
        *d.cache_dir.borrow_mut() = cache;
        *d.thumb_dir.borrow_mut() = data.join("cloud-thumbnails").display().to_string();
        if !me.data_dir.is_empty() {
            *d.history_path.borrow_mut() = Some(data.join("cloud-history.json"));
            *d.layout_path.borrow_mut() = Some(data.join("cloud-layout"));
            let grid = std::fs::read_to_string(data.join("cloud-layout")).is_ok_and(|t| t.trim() == "grid");
            d.layout.set(if grid { CloudLayout::Grid } else { CloudLayout::List });
        }
    });
    load_history();
    load_state();
    // (the drives mounted again as Konrul started come up on their own: looked at now and then)
    core_link::op_in(3000, OpResult::CloudMounts);
}

/// The drives mounted as folders, read again (every 3 s while mounting is possible).
pub(super) fn mounts_tick() {
    if D.with(|d| d.mountable.peek()) {
        read_mounts(&core_link::cloud::state());
        core_link::op_in(3000, OpResult::CloudMounts);
    }
}

pub(super) fn auth(op: u64, url: String) {
    if op == D.with(|d| d.connect_op.get()) {
        crate::files::open_file(&url);
    }
}

pub(super) fn progress(op: u64, done: u64, total: u64) {
    update_job(op, |j| {
        j.done = done as i64;
        j.total = total as i64;
    });
}

/// An operation's end: false when it was not the drives'.
pub(super) fn result(op: u64, result: Result<Value, String>) -> bool {
    let Some(what) = D.with(|d| d.ops.borrow_mut().remove(&op)) else { return false };
    let ok = result.is_ok();
    let (value, err) = match result {
        Ok(v) => (v, String::new()),
        Err(e) => (Value::Null, clean(&e)),
    };
    let account = what.account.clone();
    match what.kind {
        Kind::Connect => {
            if op != D.with(|d| d.connect_op.get()) {
                return true;
            }
            D.with(|d| {
                d.connecting.set(String::new());
                d.connect_op.set(0);
            });
            if ok {
                load_state();
                let a = account_from(&value);
                notice(fill(&tr("{} bağlandı: {}"), &[provider_title(&a.provider), if a.email.is_empty() { a.name } else { a.email }]));
            } else if err != "cancelled" {
                notice(fill(&tr("Bağlanılamadı: {}"), &[err]));
            }
        }
        Kind::Mount | Kind::Unmount => {
            let mounting = matches!(what.kind, Kind::Mount);
            D.with(|d| update(&d.mounting, |m| _ = m.remove(&account)));
            load_state();
            if !ok {
                let text = if mounting { tr("Sürücü bağlanamadı: {}") } else { tr("Sürücü ayrılamadı: {}") };
                notice(fill(&text, &[err]));
            } else if mounting {
                if let Some(folder) = value.as_str().filter(|f| !f.is_empty()) {
                    crate::files::open_file(folder);
                }
                core_link::op_in(3000, OpResult::CloudMounts);
            }
        }
        Kind::Disconnect => {
            load_state();
            D.with(|d| update(&d.views, |all| _ = all.remove(&account)));
            if !ok {
                notice(fill(&tr("Hesap kaldırılamadı: {}"), &[err]));
            }
        }
        Kind::List | Kind::Search => {
            if D.with(|d| d.listing.borrow().get(&account).copied()) != Some(op) {
                return true;
            }
            edit(&account, |v| {
                v.loading = false;
                if ok {
                    v.entries = value.as_array().into_iter().flatten().map(entry_from).collect();
                } else {
                    v.error = err;
                }
            });
        }
        Kind::Quota => {
            if ok {
                edit(&account, |v| {
                    v.used = value["used"].as_i64().unwrap_or(0);
                    v.total = value["total"].as_i64().unwrap_or(0);
                });
            }
        }
        Kind::Download => {
            let path = str_of(&value);
            let mut send_to = String::new();
            update_job(op, |j| {
                if ok {
                    j.finished = true;
                    j.path = path.clone();
                    j.done = j.done.max(j.total);
                } else {
                    j.error = if err == "cancelled" { tr("İptal edildi") } else { err.clone() };
                }
                send_to = j.send_to.clone();
            });
            ended(op);
            if ok && !send_to.is_empty() {
                App.send_files(&send_to, vec![path]);
            } else if ok {
                notice(fill(&tr("İndirildi: {}"), &[crate::files::file_name(&path)]));
            } else if err != "cancelled" {
                notice(fill(&tr("İndirilemedi: {}"), &[err]));
            }
        }
        Kind::Upload => {
            update_job(op, |j| {
                if ok {
                    j.finished = true;
                    j.done = j.done.max(j.total);
                } else {
                    j.error = if err == "cancelled" { tr("İptal edildi") } else { err.clone() };
                }
            });
            ended(op);
            if !ok && err != "cancelled" {
                notice(fill(&tr("Yüklenemedi: {}"), &[err]));
            }
            if ok && open_folder(&account) == what.folder && !searching(&account) {
                list(&account);
            }
        }
        Kind::Thumbnail => thumbnail_done(what.folder, ok.then_some(&value)),
        Kind::CreateFolder | Kind::Rename | Kind::Delete => {
            if !ok {
                let text = match what.kind {
                    Kind::CreateFolder => tr("Klasör oluşturulamadı: {}"),
                    Kind::Rename => tr("Yeniden adlandırılamadı: {}"),
                    _ => tr("Silinemedi: {}"),
                };
                notice(fill(&text, &[err]));
            } else if matches!(what.kind, Kind::Delete) {
                notice(tr("Çöp kutusuna taşındı"));
            }
            if open_folder(&account) == what.folder && !searching(&account) {
                list(&account);
            }
        }
    }
    true
}

pub fn provider_title(provider: &str) -> String {
    match provider {
        "onedrive" => "OneDrive".into(),
        "dropbox" => "Dropbox".into(),
        "gdrive" => "Google Drive".into(),
        _ => provider.into(),
    }
}

/// An image or a video (their small pictures are fetched).
pub fn is_picture(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "heic" | "heif" | "avif")
        || crate::files::is_video(name)
}

/// A drive entry's kind (files.rs's file_kind, a Google document's type first).
pub fn entry_kind(name: &str, google_kind: &str) -> i32 {
    if !google_kind.is_empty() {
        return if google_kind.ends_with(".document") {
            4
        } else if google_kind.ends_with(".spreadsheet") {
            5
        } else if google_kind.ends_with(".presentation") {
            6
        } else if google_kind.ends_with(".drawing") {
            1
        } else {
            0
        };
    }
    crate::files::file_kind(name)
}

pub fn entry_has_kind_color(name: &str, google_kind: &str) -> bool {
    !matches!(entry_kind(name, google_kind), 0 | 1 | 2)
}

pub fn entry_kind_argb(name: &str, google_kind: &str) -> i64 {
    let argb: u32 = match entry_kind(name, google_kind) {
        4 => 0xFF1E88E5,
        5 => 0xFF43A047,
        6 => 0xFFFB8C00,
        1 | 0 if !google_kind.is_empty() => 0xFF757575,
        _ => return crate::files::file_kind_argb(name),
    };
    argb as i64
}

/// "27.11.2026 14:05" in the local time zone, for an RFC 3339 time from a cloud drive ("" stays).
pub fn cloud_date(rfc3339: &str) -> String {
    let b = rfc3339.as_bytes();
    if b.len() < 19 {
        return String::new();
    }
    let num = |r: std::ops::Range<usize>| rfc3339.get(r).and_then(|s| s.parse::<i64>().ok());
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(s)) = (num(0..4), num(5..7), num(8..10), num(11..13), num(14..16), num(17..19))
    else {
        return String::new();
    };
    // days from the civil date (Howard Hinnant's), then the local time of that UTC moment
    let (yy, mm) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * mm + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + h * 3600 + mi * 60 + s;
    crate::files::full_date(secs)
}

/// A drive entry's second line: "3.4 MB · 27.11.2026 14:05", a folder's date alone.
pub fn cloud_entry_line(e: CloudEntry) -> String {
    let date = cloud_date(&e.modified);
    let size = if e.folder {
        String::new()
    } else if !e.kind.is_empty() {
        tr("Google dokümanı")
    } else {
        super::human_size(e.size)
    };
    match (size.is_empty(), date.is_empty()) {
        (true, _) => date,
        (false, true) => size,
        (false, false) => format!("{size} · {date}"),
    }
}

/// "12.3 GB / 15 GB kullanılıyor", or the used space alone when there is no limit.
pub fn quota_text(v: CloudView) -> String {
    if v.used <= 0 && v.total <= 0 {
        return String::new();
    }
    if v.total > 0 {
        fill(&tr("{} / {} kullanılıyor"), &[super::human_size(v.used), super::human_size(v.total)])
    } else {
        fill(&tr("{} kullanılıyor"), &[super::human_size(v.used)])
    }
}

pub fn quota_fraction(v: CloudView) -> f32 {
    if v.total > 0 { (v.used as f64 / v.total as f64) as f32 } else { 0.0 }
}

/// A tab's label: the service, with the account when it has more than one tab.
pub fn cloud_tab_label(all: Vec<CloudAccount>, a: CloudAccount) -> String {
    let same = all.iter().filter(|o| o.provider == a.provider).count();
    if same < 2 {
        return provider_title(&a.provider);
    }
    let who = if a.email.is_empty() { a.name.clone() } else { a.email.split('@').next().unwrap_or_default().to_string() };
    format!("{} · {who}", provider_title(&a.provider))
}

pub fn cloud_job_line(j: CloudJob) -> String {
    if !j.error.is_empty() {
        return j.error;
    }
    if j.finished {
        return if j.upload {
            tr("Yüklendi")
        } else if !j.send_to.is_empty() {
            tr("İndirildi, cihaza gönderiliyor")
        } else {
            tr("İndirildi")
        };
    }
    let mut done = super::human_size(j.done);
    if j.total > 0 {
        done += &format!(" / {}", super::human_size(j.total));
    }
    fill(&if j.upload { tr("Yükleniyor · {}") } else { tr("İndiriliyor · {}") }, &[done])
}

pub fn cloud_record_line(r: CloudRecord, peer_name: String) -> String {
    let what = if !r.error.is_empty() {
        r.error.clone()
    } else if r.upload {
        tr("Yüklendi")
    } else if !r.send_to.is_empty() {
        fill(&tr("{} cihazına gönderildi"), &[peer_name])
    } else {
        tr("İndirildi")
    };
    let size = if r.error.is_empty() && r.size > 0 { format!(" · {}", super::human_size(r.size)) } else { String::new() };
    format!("{what}{size} · {}", crate::files::short_date(r.time))
}

/// The UI's handle onto the drives (the C++ app's `Drives`).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Drives;

pub fn drives_state() -> Drives {
    Drives
}

impl Drives {
    /// This build can sign in to at least one provider.
    pub fn available(&self) -> bool {
        D.with(|d| !d.providers.value().is_empty())
    }
    pub fn providers(&self) -> Vec<String> {
        D.with(|d| d.providers.value())
    }
    pub fn accounts(&self) -> Vec<CloudAccount> {
        D.with(|d| d.accounts.value())
    }
    /// The provider being signed in to (empty: none).
    pub fn connecting(&self) -> String {
        D.with(|d| d.connecting.value())
    }
    /// Drives can be mounted as folders here (Linux, FUSE).
    pub fn mountable(&self) -> bool {
        D.with(|d| d.mountable.value())
    }
    pub fn mounted_at(&self, account_id: &str) -> String {
        D.with(|d| d.mounted.value().get(account_id).cloned().unwrap_or_default())
    }
    pub fn mount_busy(&self, account_id: &str) -> bool {
        D.with(|d| d.mounting.value().contains(account_id))
    }
    pub fn view(&self, account_id: &str) -> CloudView {
        D.with(|d| d.views.value().get(account_id).cloned().unwrap_or_default())
    }
    /// Newest first; a finished one only for a few seconds.
    pub fn jobs(&self) -> Vec<CloudJob> {
        D.with(|d| d.jobs.value())
    }
    pub fn history(&self, account_id: &str) -> Vec<CloudRecord> {
        D.with(|d| d.history.value().into_iter().filter(|r| r.account_id == account_id).collect())
    }
    pub fn layout(&self) -> CloudLayout {
        D.with(|d| d.layout.value())
    }
    /// An image's or a video's small picture once it is in (see request_thumbnail).
    pub fn thumbnail(&self, account_id: &str, entry: CloudEntry) -> Option<ImageBitmap> {
        D.with(|d| d.thumbs.value().get(&thumb_key(account_id, &entry)).cloned())
    }

    pub fn connect(&self, provider: &str) {
        let old = D.with(|d| d.connect_op.get());
        if old != 0 {
            core_link::cloud::cancel(old);
        }
        core_link::cloud::set_english(english()); // (the language may have changed since)
        let op = core_link::cloud::connect(provider.to_string());
        if op == 0 {
            return notice(tr("Giriş başlatılamadı"));
        }
        D.with(|d| {
            d.connect_op.set(op);
            d.ops.borrow_mut().insert(op, Op { kind: Kind::Connect, account: String::new(), folder: String::new() });
            d.connecting.set(provider.to_string());
        });
    }
    pub fn cancel_connect(&self) {
        let op = D.with(|d| d.connect_op.get());
        if op != 0 {
            core_link::cloud::cancel(op);
        }
    }
    pub fn disconnect(&self, account_id: &str) {
        // (its folder in the file manager goes with it)
        if D.with(|d| d.mounted.peek().contains_key(account_id)) {
            core_link::cloud::mount(account_id.to_string(), false);
        }
        track(core_link::cloud::disconnect(account_id.to_string()), Op { kind: Kind::Disconnect, account: account_id.to_string(), folder: String::new() });
    }
    /// Loads the tab the first time it shows.
    pub fn open_root(&self, account_id: &str) {
        if view_of(account_id).is_none() {
            list(account_id);
        }
    }
    pub fn open(&self, account_id: &str, folder: CloudEntry) {
        if !folder.folder {
            return;
        }
        edit(account_id, |v| {
            // (from a search, the folder is opened from the root: its parents aren't known)
            if !v.search.is_empty() {
                v.path.truncate(1);
            }
            v.path.push(CloudFolder { id: folder.id.clone(), name: folder.name.clone() });
            v.entries.clear();
        });
        list(account_id);
    }
    /// To path[index].
    pub fn go_up(&self, account_id: &str, index: i32) {
        edit(account_id, |v| {
            if index >= 0 && (index as usize) < v.path.len() {
                v.path.truncate(index as usize + 1);
            }
            v.entries.clear();
        });
        list(account_id);
    }
    pub fn refresh(&self, account_id: &str) {
        let query = self.view(account_id).search;
        if query.is_empty() { list(account_id) } else { self.search(account_id, &query) }
    }
    /// Mounts the drive as a folder in the file manager (and opens it), or unmounts it.
    pub fn set_mounted(&self, account_id: &str, on: bool) {
        if D.with(|d| d.mounting.peek().contains(account_id)) {
            return;
        }
        let op = core_link::cloud::mount(account_id.to_string(), on);
        if op == 0 {
            return notice(tr("Sürücü bağlanamadı"));
        }
        D.with(|d| {
            update(&d.mounting, |m| _ = m.insert(account_id.to_string()));
            let kind = if on { Kind::Mount } else { Kind::Unmount };
            d.ops.borrow_mut().insert(op, Op { kind, account: account_id.to_string(), folder: String::new() });
        });
    }
    /// "" ends it.
    pub fn search(&self, account_id: &str, query: &str) {
        if query.is_empty() {
            return list(account_id);
        }
        edit(account_id, |v| {
            v.search = query.to_string();
            v.loading = true;
            v.error.clear();
        });
        let op = core_link::cloud::search(account_id.to_string(), query.to_string());
        D.with(|d| d.listing.borrow_mut().insert(account_id.to_string(), op));
        track(op, Op { kind: Kind::Search, account: account_id.to_string(), folder: String::new() });
    }
    pub fn download(&self, account_id: &str, entry: CloudEntry) {
        let dir = D.with(|d| d.download_dir.borrow().clone());
        start_download(account_id, &entry, dir, String::new());
    }
    pub fn send_to_device(&self, account_id: &str, entry: CloudEntry, peer_id: &str) {
        // (a folder of its own per file, so names never clash and each goes when sent)
        let dir = D.with(|d| {
            d.cache_folders.set(d.cache_folders.get() + 1);
            d.cache_dir.borrow().join(d.cache_folders.get().to_string()).display().to_string() + "/"
        });
        start_download(account_id, &entry, dir, peer_id.to_string());
    }
    pub fn upload(&self, account_id: &str, paths: Vec<String>) {
        let folder = open_folder(account_id);
        for path in paths {
            let op = core_link::cloud::upload(account_id.to_string(), folder.clone(), path.clone());
            if op == 0 {
                notice(tr("Yükleme başlatılamadı"));
                continue;
            }
            let p = PathBuf::from(&path);
            // (a folder: all its files, as the core counts its progress)
            let size = if p.is_dir() { dir_size(&p) } else { std::fs::metadata(&p).map_or(0, |m| m.len() as i64) };
            D.with(|d| {
                d.ops.borrow_mut().insert(op, Op { kind: Kind::Upload, account: account_id.to_string(), folder: folder.clone() });
                update(&d.jobs, |all| {
                    all.insert(
                        0,
                        CloudJob {
                            op: op as i64,
                            account_id: account_id.to_string(),
                            name: crate::files::file_name(&path),
                            upload: true,
                            total: size,
                            ..Default::default()
                        },
                    )
                });
            });
        }
    }
    pub fn create_folder(&self, account_id: &str, name: &str) {
        if name.is_empty() {
            return;
        }
        let folder = open_folder(account_id);
        let op = core_link::cloud::create_folder(account_id.to_string(), folder.clone(), name.to_string());
        track(op, Op { kind: Kind::CreateFolder, account: account_id.to_string(), folder });
    }
    pub fn rename(&self, account_id: &str, entry: CloudEntry, name: &str) {
        if name.is_empty() || name == entry.name {
            return;
        }
        let op = core_link::cloud::rename(account_id.to_string(), entry.id.clone(), name.to_string());
        track(op, Op { kind: Kind::Rename, account: account_id.to_string(), folder: open_folder(account_id) });
    }
    /// To the drive's recycle bin.
    pub fn trash(&self, account_id: &str, entry: CloudEntry) {
        let op = core_link::cloud::delete(account_id.to_string(), entry.id.clone());
        track(op, Op { kind: Kind::Delete, account: account_id.to_string(), folder: open_folder(account_id) });
    }
    pub fn cancel_job(&self, op: i64) {
        core_link::cloud::cancel(op as u64);
    }
    pub fn open_job_file(&self, job: CloudJob) {
        crate::files::open_file(&job.path);
    }
    pub fn set_layout(&self, layout: CloudLayout) {
        D.with(|d| {
            d.layout.set(layout);
            if let Some(path) = d.layout_path.borrow().as_ref() {
                let _ = std::fs::write(path, if layout == CloudLayout::Grid { "grid" } else { "list" });
            }
        });
    }
    /// An image or a video: its small picture fetched once.
    pub fn request_thumbnail(&self, account_id: &str, entry: CloudEntry) {
        if entry.folder || !is_picture(&entry.name) || D.with(|d| d.thumb_dir.borrow().is_empty()) {
            return;
        }
        let key = thumb_key(account_id, &entry);
        if !D.with(|d| d.asked.borrow_mut().insert(key.clone())) {
            return;
        }
        D.with(|d| d.thumb_queue.borrow_mut().push_back((key, account_id.to_string(), entry.json.clone())));
        next_thumbnails();
    }
    pub fn forget_record(&self, id: i64) {
        D.with(|d| update(&d.history, |all| all.retain(|r| r.id != id)));
        save_history();
    }
    pub fn clear_history(&self, account_id: &str) {
        D.with(|d| update(&d.history, |all| all.retain(|r| r.account_id != account_id)));
        save_history();
    }
}

fn dir_size(dir: &std::path::Path) -> i64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_symlink() => 0,
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map_or(0, |m| m.len() as i64),
            Err(_) => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_lines() {
        assert_eq!(entry_kind("a.pdf", ""), 3);
        assert_eq!(entry_kind("x", "application/vnd.google-apps.spreadsheet"), 5);
        assert!(is_picture("A.JPG") && is_picture("v.mp4") && !is_picture("a.pdf"));
        let a = |p: &str, e: &str| CloudAccount { id: format!("{p}:{e}"), provider: p.into(), name: String::new(), email: e.into() };
        let all = vec![a("gdrive", "x@y.com"), a("gdrive", "z@y.com"), a("dropbox", "q@y.com")];
        assert_eq!(cloud_tab_label(all.clone(), all[0].clone()), "Google Drive · x");
        assert_eq!(cloud_tab_label(all.clone(), all[2].clone()), "Dropbox");
        assert!(!cloud_date("2026-11-27T13:05:00Z").is_empty());
        assert_eq!(cloud_date("bozuk"), "");
    }
}
