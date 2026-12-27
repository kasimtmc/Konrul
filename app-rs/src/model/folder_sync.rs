//! Folder syncs (the C++ app's loadSyncs, startSync, syncTreeCame, syncStep, syncTick): a folder of this computer's
//! kept the same as one of the phone's, both ways. While the phone is online each pair is compared about once a
//! minute with what both sides had at the last sync (`seen`): new and changed files go across, files deleted on one
//! side are deleted on the other (here: to the trash), a file changed on both keeps the older copy under a
//! "çakışma" name. Saved in folder-sync.json, as the C++ app's.

use super::state::{now_ms, with, State};
use super::types::SyncPair;
use super::App;
use crate::i18n::{tr, trs};
use crate::core_link;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// A file's (size, unix seconds).
#[derive(Clone, Copy, PartialEq, Debug)]
struct FileAt {
    size: i64,
    time: i64,
}

/// What both sides had at the last sync.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Seen {
    local: FileAt,
    phone: FileAt,
}

#[derive(Clone, PartialEq, Debug)]
enum Action {
    /// Files of the pair's folder `dir` ("" its top) sent to the phone.
    Upload { dir: String, rels: Vec<String> },
    /// Files of the phone's fetched into `dir`.
    Download { dir: String, rels: Vec<String> },
    DeletePhone(Vec<String>),
    DeleteLocal(Vec<String>),
    /// A phone's file kept under its conflict name.
    RenamePhone { rel: String, name: String },
}

struct Run {
    pair_id: String,
    phone: String,
    /// 0: the phone's files asked, 1: acting, 2: the phone's files asked again.
    phase: u8,
    queue: VecDeque<Action>,
    uploading: bool,
    /// The phone folder whose files.changed ends an upload.
    wait_dir: String,
    started_at: i64,
    /// Told when it ends.
    problem: String,
}

#[derive(Default)]
struct Syncs {
    seen: HashMap<String, BTreeMap<String, Seen>>,
    run: Option<Run>,
    checked_at: i64,
    /// A pair's next sync: a minute on, five after a problem.
    next_try: HashMap<String, i64>,
}

thread_local! {
    static SYNCS: RefCell<Syncs> = RefCell::new(Syncs::default());
}

fn skipped(name: &str) -> bool {
    name.starts_with(".airlink") || name.starts_with(".~") || name.starts_with("~$") || name.ends_with(".part")
        || name.ends_with(".crdownload") || name == "desktop.ini" || name == ".DS_Store"
}

fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// Every file under `root` (by its path in it, with "/").
fn local_tree(root: &Path) -> BTreeMap<String, FileAt> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                todo.push(e.path());
                continue;
            }
            if !t.is_file() || skipped(&e.file_name().to_string_lossy()) {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            let rel = e.path().strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            out.insert(rel, FileAt { size: m.len() as i64, time: mtime(&m) });
        }
    }
    out
}

fn rel_dir(rel: &str) -> String {
    rel.rfind('/').map_or(String::new(), |i| rel[..i].to_string())
}

fn rel_name(rel: &str) -> &str {
    rel.rfind('/').map_or(rel, |i| &rel[i + 1..])
}

fn join(a: &str, b: &str) -> String {
    if b.is_empty() { a.to_string() } else { format!("{a}/{b}") }
}

/// "foto (çakışma 2026-11-29 14.05).jpg"
fn conflict_name(name: &str) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(d) if d > 0 => (&name[..d], &name[d..]),
        _ => (name, ""),
    };
    format!("{stem} ({} {}){ext}", tr("çakışma"), crate::files::local_stamp(now_ms()))
}

/// What to do: each side now, as it was at the last sync. (actions, the problem to tell)
fn plan(local: &BTreeMap<String, FileAt>, phone: &BTreeMap<String, FileAt>, seen: &BTreeMap<String, Seen>, local_root: &Path) -> (Vec<Action>, String) {
    let phone_emptied = phone.is_empty() && !seen.is_empty();
    let local_emptied = local.is_empty() && !seen.is_empty();
    let mut uploads: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut downloads: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let (mut delete_phone, mut delete_local, mut rename_phone) = (Vec::new(), Vec::new(), Vec::new());
    let all: BTreeSet<&String> = local.keys().chain(phone.keys()).chain(seen.keys()).collect();
    for rel in all {
        let (l, p, was) = (local.get(rel), phone.get(rel), seen.get(rel));
        let l_changed = l.is_some_and(|l| was.is_none_or(|w| *l != w.local));
        let p_changed = p.is_some_and(|p| was.is_none_or(|w| *p != w.phone));
        match (l, p) {
            (Some(l), Some(p)) => {
                if was.is_none() && l.size == p.size {
                    continue; // (the same file, found on both: kept as it is)
                }
                match (l_changed, p_changed) {
                    (false, false) => {}
                    (true, false) => uploads.entry(rel_dir(rel)).or_default().push(rel.clone()),
                    (false, true) => downloads.entry(rel_dir(rel)).or_default().push(rel.clone()),
                    // Changed on both: the newer goes over, the other kept beside it.
                    _ if l.time >= p.time => {
                        rename_phone.push(Action::RenamePhone { rel: rel.clone(), name: conflict_name(rel_name(rel)) });
                        uploads.entry(rel_dir(rel)).or_default().push(rel.clone());
                    }
                    _ => {
                        let from = local_root.join(rel);
                        let _ = std::fs::rename(&from, from.with_file_name(conflict_name(rel_name(rel))));
                        downloads.entry(rel_dir(rel)).or_default().push(rel.clone());
                    }
                }
            }
            (Some(_), None) => {
                if was.is_some() && !l_changed {
                    if !phone_emptied {
                        delete_local.push(rel.clone()); // gone from the phone
                    }
                } else {
                    uploads.entry(rel_dir(rel)).or_default().push(rel.clone());
                }
            }
            (None, Some(_)) => {
                if was.is_some() && !p_changed {
                    if !local_emptied {
                        delete_phone.push(rel.clone()); // gone from here
                    }
                } else {
                    downloads.entry(rel_dir(rel)).or_default().push(rel.clone());
                }
            }
            (None, None) => {}
        }
    }
    let problem = if phone_emptied {
        tr("Telefondaki klasör boş göründü; bilgisayarda hiçbir şey silinmedi")
    } else if local_emptied {
        tr("Bilgisayardaki klasör boş göründü; telefonda hiçbir şey silinmedi")
    } else {
        String::new()
    };
    let mut q = rename_phone;
    q.extend(uploads.into_iter().map(|(dir, rels)| Action::Upload { dir, rels }));
    q.extend(downloads.into_iter().map(|(dir, rels)| Action::Download { dir, rels }));
    if !delete_phone.is_empty() {
        q.push(Action::DeletePhone(delete_phone));
    }
    if !delete_local.is_empty() {
        q.push(Action::DeleteLocal(delete_local));
    }
    (q, problem)
}

fn pair_of(s: &State, id: &str) -> Option<SyncPair> {
    s.sync_pairs.peek().into_iter().find(|p| p.id == id)
}

fn set_pair(s: &State, id: &str, change: impl FnOnce(&mut SyncPair)) {
    let mut list = s.sync_pairs.peek();
    if let Some(p) = list.iter_mut().find(|p| p.id == id) {
        change(p);
        s.sync_pairs.set(list);
    }
}

/// Reads folder-sync.json (as the state starts).
pub(super) fn load(s: &State) {
    let Some(text) = s.setting_path("folder-sync.json").and_then(|p| std::fs::read_to_string(p).ok()) else { return };
    let parsed: Value = serde_json::from_str(&text).unwrap_or_default();
    let mut pairs = Vec::new();
    SYNCS.with(|y| {
        let mut y = y.borrow_mut();
        for p in parsed["pairs"].as_array().into_iter().flatten() {
            let id = p["id"].as_str().unwrap_or_default().to_string();
            let seen = y.seen.entry(id.clone()).or_default();
            for f in p["seen"].as_array().into_iter().flatten() {
                let v: Vec<i64> = (1..5).map(|i| f[i].as_i64().unwrap_or(0)).collect();
                if let (Some(rel), 5) = (f[0].as_str(), f.as_array().map_or(0, Vec::len)) {
                    seen.insert(rel.to_string(), Seen { local: FileAt { size: v[0], time: v[1] }, phone: FileAt { size: v[2], time: v[3] } });
                }
            }
            pairs.push(SyncPair {
                id,
                local: p["local"].as_str().unwrap_or_default().to_string(),
                phone: p["phone"].as_str().unwrap_or_default().to_string(),
                last: p["last"].as_i64().unwrap_or(0),
                ..Default::default()
            });
        }
    });
    s.sync_pairs.set(pairs);
    core_link::sync_ticks();
}

fn save(s: &State) {
    let Some(path) = s.setting_path("folder-sync.json") else { return };
    let pairs: Vec<Value> = SYNCS.with(|y| {
        let y = y.borrow();
        s.sync_pairs
            .peek()
            .iter()
            .map(|p| {
                let seen: Vec<Value> = y.seen.get(&p.id).into_iter().flatten()
                    .map(|(rel, f)| json!([rel, f.local.size, f.local.time, f.phone.size, f.phone.time]))
                    .collect();
                json!({ "id": p.id, "local": p.local, "phone": p.phone, "last": p.last, "seen": seen })
            })
            .collect()
    });
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, format!("{}\n", json!({ "pairs": pairs }))).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Starts a pair's sync (the phone's files asked first).
fn start(s: &State, id: &str) {
    let phone = super::phone::sms_phone_id(s);
    let Some(pair) = pair_of(s, id) else { return };
    if phone.is_empty() || SYNCS.with(|y| y.borrow().run.is_some()) {
        return;
    }
    SYNCS.with(|y| {
        y.borrow_mut().run = Some(Run {
            pair_id: id.to_string(),
            phone: phone.clone(),
            phase: 0,
            queue: VecDeque::new(),
            uploading: false,
            wait_dir: String::new(),
            started_at: now_ms(),
            problem: String::new(),
        })
    });
    set_pair(s, id, |p| p.busy = true);
    core_link::send_app_message(phone, "files.tree", json!({ "path": pair.phone, "tag": id }));
}

fn end(s: &State, problem: String) {
    let Some(run) = SYNCS.with(|y| y.borrow_mut().run.take()) else { return };
    let told = if problem.is_empty() { run.problem } else { problem };
    SYNCS.with(|y| y.borrow_mut().next_try.insert(run.pair_id.clone(), now_ms() + if told.is_empty() { 60_000 } else { 300_000 }));
    set_pair(s, &run.pair_id, |p| {
        p.busy = false;
        if told.is_empty() {
            p.last = now_ms();
        }
        p.status = told;
    });
    save(s);
}

/// The phone's files of the pair being synced: what to do (phase 0), or what both sides have now (phase 2).
fn tree_came(s: &State, peer_id: &str, body: &Value) {
    let (id, phase) = match SYNCS.with(|y| y.borrow().run.as_ref().map(|r| (r.pair_id.clone(), r.phase, r.phone.clone()))) {
        Some((id, phase, phone)) if phone == peer_id && body["tag"].as_str() == Some(id.as_str()) => (id, phase),
        _ => return,
    };
    let Some(pair) = pair_of(s, &id) else { return end(s, String::new()) };
    match body["error"].as_str().unwrap_or_default() {
        "" => {}
        "no_permission" => return end(s, tr("Telefonda dosya izni yok")),
        "too_many" => return end(s, tr("Telefondaki klasörde çok fazla dosya var (8000'den çok)")),
        _ => return end(s, tr("Telefondaki klasör bulunamadı")),
    }
    let phone: BTreeMap<String, FileAt> = body["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let rel = f["rel"].as_str()?.to_string();
            (!skipped(rel_name(&rel))).then(|| (rel, FileAt { size: f["size"].as_i64().unwrap_or(0), time: f["mtime"].as_i64().unwrap_or(0) }))
        })
        .collect();
    let root = PathBuf::from(&pair.local);
    if !root.is_dir() {
        return end(s, tr("Bilgisayardaki klasör bulunamadı"));
    }
    let local = local_tree(&root);
    if phase == 2 {
        // Both sides as they are now: the next sync compares with this.
        let seen = local
            .iter()
            .filter_map(|(rel, l)| phone.get(rel).filter(|p| p.size == l.size).map(|p| (rel.clone(), Seen { local: *l, phone: *p })))
            .collect();
        SYNCS.with(|y| y.borrow_mut().seen.insert(id, seen));
        return end(s, String::new());
    }
    let seen = SYNCS.with(|y| y.borrow().seen.get(&id).cloned().unwrap_or_default());
    let (actions, problem) = plan(&local, &phone, &seen, &root);
    SYNCS.with(|y| {
        if let Some(r) = y.borrow_mut().run.as_mut() {
            r.problem = problem;
            r.queue = actions.into();
            r.phase = 1;
        }
    });
    step(s);
}

/// The next thing of the sync going on; with nothing left, the phone's files once more.
pub(super) fn step(s: &State) {
    loop {
        let Some((id, phone, next)) = SYNCS.with(|y| {
            let mut y = y.borrow_mut();
            let r = y.run.as_mut().filter(|r| r.phase == 1)?;
            let next = r.queue.pop_front();
            if next.is_none() {
                r.phase = 2;
            }
            Some((r.pair_id.clone(), r.phone.clone(), next))
        }) else {
            return;
        };
        let Some(pair) = pair_of(s, &id) else { return end(s, String::new()) };
        let local = |rel: &str| PathBuf::from(&pair.local).join(rel);
        match next {
            None => {
                core_link::send_app_message(phone, "files.tree", json!({ "path": pair.phone, "tag": id }));
                return;
            }
            Some(Action::Upload { dir, rels }) => {
                let names: Vec<&str> = rels.iter().map(|r| rel_name(r)).collect();
                let to = join(&pair.phone, &dir);
                core_link::send_app_message(phone.clone(), "files.upload", json!({ "dir": to, "names": names, "replace": true, "mkdir": true }));
                SYNCS.with(|y| {
                    if let Some(r) = y.borrow_mut().run.as_mut() {
                        r.uploading = true;
                        r.wait_dir = to;
                    }
                });
                core_link::send_files(phone, rels.iter().map(|r| local(r)).collect());
                return;
            }
            Some(Action::Download { dir, rels }) => {
                let names = rels.iter().map(|r| rel_name(r).to_string()).collect();
                let dest = local(&dir).display().to_string();
                super::device_files::pull_for_sync(&phone, names, dest);
                let paths: Vec<String> = rels.iter().map(|r| join(&pair.phone, r)).collect();
                core_link::send_app_message(phone, "files.get", json!({ "paths": paths }));
                return;
            }
            Some(Action::RenamePhone { rel, name }) => {
                core_link::send_app_message(phone, "files.rename", json!({ "path": join(&pair.phone, &rel), "name": name }));
            }
            Some(Action::DeletePhone(rels)) => {
                let paths: Vec<String> = rels.iter().map(|r| join(&pair.phone, r)).collect();
                core_link::send_app_message(phone, "files.delete", json!({ "paths": paths }));
            }
            Some(Action::DeleteLocal(rels)) => {
                if !rels.iter().all(|r| crate::files::move_to_trash(&local(r))) {
                    SYNCS.with(|y| {
                        if let Some(r) = y.borrow_mut().run.as_mut() {
                            r.problem = tr("Bazı dosyalar çöp kutusuna taşınamadı");
                        }
                    });
                }
            }
        }
    }
}

/// A device's word for a folder sync; false if it isn't one.
pub(super) fn handle(s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    match kind {
        // (on a computer, always the phone's answer: a computer syncs no folder of a computer's)
        "files.tree" if crate::is_desktop() => {
            tree_came(s, peer_id, body);
            true
        }
        "files.changed" => {
            let done = SYNCS.with(|y| {
                let mut y = y.borrow_mut();
                match y.run.as_mut() {
                    Some(r) if r.uploading && r.phone == peer_id && body["path"].as_str() == Some(r.wait_dir.as_str()) => {
                        r.uploading = false;
                        true
                    }
                    _ => false,
                }
            });
            if done {
                step(s);
            }
            false // (the Files screen hears it too)
        }
        _ => false,
    }
}

/// A sent transfer of a sync's upload (nothing said, nothing in the history).
pub(super) fn quiet_upload(peer_id: &str) -> bool {
    SYNCS.with(|y| y.borrow().run.as_ref().is_some_and(|r| r.uploading && r.phone == peer_id))
}

/// A transfer with the syncing phone failed: the sync ends.
pub(super) fn transfer_failed(s: &State, peer_id: &str, error: &str) {
    if SYNCS.with(|y| y.borrow().run.as_ref().is_some_and(|r| r.phone == peer_id)) {
        end(s, trs("Aktarım başarısız: {}", &[error]));
    }
}

/// Now and then: a pair not synced for a minute is, while the phone is online; a sync stuck for a quarter of an
/// hour gives up.
pub(super) fn tick(s: &State) {
    let now = now_ms();
    if let Some(started) = SYNCS.with(|y| y.borrow().run.as_ref().map(|r| r.started_at)) {
        if now - started > 15 * 60 * 1000 {
            end(s, tr("Eşitleme zaman aşımına uğradı"));
        }
        return;
    }
    if now - SYNCS.with(|y| y.borrow().checked_at) < 5000 || super::phone::sms_phone_id(s).is_empty() {
        return;
    }
    SYNCS.with(|y| y.borrow_mut().checked_at = now);
    let due = s.sync_pairs.peek().into_iter().find(|p| now >= SYNCS.with(|y| y.borrow().next_try.get(&p.id).copied().unwrap_or(0)));
    if let Some(p) = due {
        start(s, &p.id);
    }
}

impl App {
    pub fn sync_pairs(&self) -> Vec<SyncPair> {
        with(|s| s.sync_pairs.value())
    }

    pub fn add_sync_pair(&self, local_folder: &str, phone_folder: &str) {
        if local_folder.is_empty() || phone_folder.is_empty() {
            return;
        }
        with(|s| {
            let mut list = s.sync_pairs.peek();
            if list.iter().any(|p| p.local == local_folder && p.phone == phone_folder) {
                return;
            }
            let id = now_ms().to_string();
            list.push(SyncPair { id: id.clone(), local: local_folder.to_string(), phone: phone_folder.to_string(), ..Default::default() });
            s.sync_pairs.set(list);
            save(s);
            core_link::sync_ticks();
            s.notice(tr("Klasör eşitlemesi eklendi; ilk eşitleme başlıyor"));
            start(s, &id);
        })
    }

    pub fn remove_sync_pair(&self, id: &str) {
        with(|s| {
            SYNCS.with(|y| {
                let mut y = y.borrow_mut();
                if y.run.as_ref().is_some_and(|r| r.pair_id == id) {
                    y.run = None;
                }
                y.seen.remove(id);
            });
            let mut list = s.sync_pairs.peek();
            list.retain(|p| p.id != id);
            s.sync_pairs.set(list);
            save(s);
        })
    }

    pub fn sync_now(&self, id: &str) {
        with(|s| start(s, id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(size: i64, time: i64) -> FileAt {
        FileAt { size, time }
    }

    #[test]
    fn plans() {
        let root = Path::new("/nonexistent-konrul");
        let seen: BTreeMap<String, Seen> = [
            ("same.txt", at(1, 10), at(1, 20)),
            ("changed-here.txt", at(1, 10), at(1, 20)),
            ("gone-from-phone.txt", at(1, 10), at(1, 20)),
            ("gone-from-here.txt", at(1, 10), at(1, 20)),
        ]
        .into_iter()
        .map(|(r, l, p)| (r.to_string(), Seen { local: l, phone: p }))
        .collect();
        let local: BTreeMap<String, FileAt> = [("same.txt", at(1, 10)), ("changed-here.txt", at(2, 30)), ("gone-from-phone.txt", at(1, 10)), ("d/new.txt", at(5, 1))]
            .into_iter()
            .map(|(r, f)| (r.to_string(), f))
            .collect();
        let phone: BTreeMap<String, FileAt> = [("same.txt", at(1, 20)), ("changed-here.txt", at(1, 20)), ("gone-from-here.txt", at(1, 20)), ("p.txt", at(3, 1))]
            .into_iter()
            .map(|(r, f)| (r.to_string(), f))
            .collect();
        let (q, problem) = plan(&local, &phone, &seen, root);
        assert_eq!(problem, "");
        assert_eq!(
            q,
            vec![
                Action::Upload { dir: "".into(), rels: vec!["changed-here.txt".into()] },
                Action::Upload { dir: "d".into(), rels: vec!["d/new.txt".into()] },
                Action::Download { dir: "".into(), rels: vec!["p.txt".into()] },
                Action::DeletePhone(vec!["gone-from-here.txt".into()]),
                Action::DeleteLocal(vec!["gone-from-phone.txt".into()]),
            ]
        );
        // An emptied side deletes nothing on the other.
        let (q, problem) = plan(&local, &BTreeMap::new(), &seen, root);
        assert!(!problem.is_empty());
        assert!(q.iter().all(|a| !matches!(a, Action::DeleteLocal(_))));
    }
}
