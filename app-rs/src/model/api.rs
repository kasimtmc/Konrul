//! Konrul's local API, its answers (the C++ app's apiRequest, apiAccess, askApp, answerApp, apiTransferTold,
//! publishApiTransfers, apiTellReceived, App::apiSendFiles; docs/api/README.md). Requests come from api_server.rs
//! on the UI thread. plyGround's apps may use everything; another app only after the user turned other apps on and
//! allowed it (asked the first time, in the window, the tray panel and a notification); the answer is kept in
//! api-apps.json.
//! files.stream's HTTP server is api_stream.rs'. A send naming no device goes to the fling target (fling_target).

use super::state::{now_ms, with, State};
use super::types::{ApiAppEntry, Prompt, Transfer};
use super::App;
use crate::api_server::{self, ApiApp};
use crate::core_link;
use crate::i18n::{tr, trs};
use kompoz::prelude::{mutable_state_of, MutableState};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};

pub const API_VERSION: i64 = 6;
/// What this Konrul's API can do beyond its version (hello's and status's "features").
const FEATURES: [&str; 7] = ["apps.relay", "apps.local", "files.search", "files.stream.preview", "files.relay", "files.thumb.media", "paste"];
/// An app's question among the prompts (its request id has this bit).
pub const APP_PROMPT_BIT: u64 = 1 << 62;

/// A send an app started: its files (name, size), in the order sent, and its row as last told.
struct Sent {
    device: String,
    files: Vec<(String, i64)>,
    told: String,
    told_at: i64,
}

#[derive(Default)]
struct Api {
    /// Each connection's program (its hello's name, if it said one).
    apps: HashMap<u64, ApiApp>,
    subscribers: BTreeSet<u64>,
    /// The last `paste` id given.
    pastes: u64,
    /// Every transfer's last row (kept a minute after it ended): (json, ended at).
    rows: BTreeMap<String, (Value, i64)>,
    sent: HashMap<String, Sent>,
    /// Every send an app started (its row stays "api" once it ended).
    started: BTreeSet<String>,
    /// Other transfers' rows as last told: (row, when).
    others: HashMap<String, (String, i64)>,
    /// The last files that came ("received" events' bodies).
    received: VecDeque<Value>,
    next_prompt: u64,
    /// Another device's files asked for an app, by the `req` the device answers with.
    asks: HashMap<i64, Ask>,
    next_req: i64,
    /// files.get's: where their files go.
    pulls: Vec<Pull>,
    /// Their transfers (told with origin "api").
    pulled: BTreeSet<String>,
    /// What each other app did lately (Settings' list), by app id: (when, method, device id, path).
    activity: HashMap<String, VecDeque<(i64, String, String, String)>>,
    activity_loaded: bool,
    /// The photos and songs a folder-limited app was shown: (connection, device, kind, id), the only ones whose
    /// pictures it may ask for.
    shown: BTreeSet<(u64, String, String, i64)>,
    /// files.copy / files.move with `to`: one device's files put by it into another's folder, told as transfers.
    across: Vec<Across>,
}

/// A copy or move from one other device (`from`) to another (`to`), done between them (serve_files.rs' files.send_to).
struct Across {
    transfer: String,
    from: String,
    to: String,
    connection: u64,
    name: String,
    files_total: usize,
    moved: bool,
    /// When `from` last said something of it (none yet: when it was asked).
    heard: i64,
    started: bool,
}

struct Ask {
    /// A stream's piece (api_stream.rs) waits here instead of a connection.
    waiter: Option<tokio::sync::oneshot::Sender<Option<Vec<u8>>>>,
    connection: u64,
    id: Value,
    peer: String,
    method: String,
    path: String,
    at: i64,
    /// files.list's page: from `offset`, at most `limit` entries (0: all).
    offset: usize,
    limit: usize,
    /// files.thumb's size: its answer is matched by path and size (two sizes of one picture may be asked at once).
    size: i64,
}

struct Pull {
    peer: String,
    dest: PathBuf,
    transfer: String,
    names: BTreeSet<String>,
    connection: u64,
}

thread_local! {
    static API: RefCell<Api> = RefCell::new(Api::default());
}

/// The scopes an app can ask for, in the order they are shown.
const SCOPES: [&str; 3] = ["basic", "files", "files.write"];

fn scope_of(method: &str) -> &'static str {
    match method {
        "hello" | "status" | "unsubscribe" => "",
        "files.mkdir" | "files.rename" | "files.delete" | "files.copy" | "files.move" | "files.upload" => "files.write",
        m if m.starts_with("files.") || m.starts_with("media.") => "files",
        _ => "basic",
    }
}



fn event(line: Value) {
    let subscribers: Vec<u64> = API.with(|a| a.borrow().subscribers.iter().copied().collect());
    let text = line.to_string();
    for c in subscribers {
        api_server::reply(c, text.clone());
    }
}

fn devices(s: &State) -> Value {
    Value::Array(
        s.peers
            .peek()
            .iter()
            .filter(|p| p.paired)
            .map(|p| {
                json!({ "id": p.id, "name": s.peer_name_of(&p.id, &p.name), "platform": p.platform, "online": p.online,
                        "takes_fling": super::settings::device_flag(&p.id, "fling") })
            })
            .collect(),
    )
}

/// The paired devices changed: told to subscribers.
pub(super) fn devices_changed(s: &State) {
    publish(s);
    // (each sees the devices it may reach)
    let subscribers: Vec<(u64, ApiApp)> = API.with(|a| {
        let a = a.borrow();
        a.subscribers.iter().map(|c| (*c, a.apps.get(c).cloned().unwrap_or_default())).collect()
    });
    for (c, who) in subscribers {
        api_server::reply(c, json!({ "event": "devices", "devices": devices_for(s, &who) }).to_string());
    }
}

/// The paired devices an app may reach (its limits in Settings).
fn devices_for(s: &State, who: &ApiApp) -> Value {
    let allowed = limits_of(s, who).0;
    let Value::Array(all) = devices(s) else { return Value::Array(Vec::new()) };
    Value::Array(all.into_iter().filter(|d| allowed.is_empty() || allowed.iter().any(|a| d["id"].as_str() == Some(a))).collect())
}

/// An app's limits: the devices and folders it may reach (empty: all). plyGround's apps have none.
fn limits_of(s: &State, who: &ApiApp) -> (Vec<String>, Vec<String>) {
    if who.plyground {
        return (Vec::new(), Vec::new());
    }
    s.api_apps.peek().into_iter().find(|e| e.id == who.id).map(|e| (e.devices, e.folders)).unwrap_or_default()
}

/// `path` is one of `folders` or inside one (no "..": a path is taken as written).
fn inside(path: &str, folders: &[String]) -> bool {
    let p = path.replace('\\', "/");
    if p.split('/').any(|part| part == "..") {
        return false;
    }
    folders.iter().any(|f| {
        let f = f.replace('\\', "/");
        let f = f.trim_end_matches('/');
        p == f || p.starts_with(&format!("{f}/"))
    })
}

/// Why a request reaches past the app's limits (a device or folder the user didn't let it), if it does.
fn outside_limits(s: &State, connection: u64, who: &ApiApp, method: &str, params: &Value) -> Option<&'static str> {
    let (devices, folders) = limits_of(s, who);
    let takes_device = method == "send" || method.starts_with("files.") || method.starts_with("media.");
    if takes_device && !devices.is_empty() {
        let device = params["device"].as_str().unwrap_or_default();
        let device = if method == "send" { target(s, device).unwrap_or_default() } else { device.to_string() };
        if !devices.contains(&device) {
            return Some("outside_limits");
        }
        // (files.copy / files.move to another device: that one too)
        if let Some(to) = params["to"].as_str().filter(|t| !t.is_empty())
            && !devices.iter().any(|d| d == to)
        {
            return Some("outside_limits");
        }
    }
    if folders.is_empty() || !(method.starts_with("files.") || method == "media.thumb") {
        return None;
    }
    if method == "media.thumb" {
        let key = (connection, params["device"].as_str().unwrap_or_default().to_string(),
                   params["kind"].as_str().filter(|k| !k.is_empty()).unwrap_or("visual").to_string(), params["id"].as_i64().unwrap_or(-1));
        return (!API.with(|a| a.borrow().shown.contains(&key))).then_some("outside_limits");
    }
    // (the other device's paths it names; files.upload's paths and files.get's dest are this device's)
    let mut paths: Vec<String> = Vec::new();
    if let Some(p) = params["path"].as_str() {
        paths.push(p.to_string());
    }
    if method != "files.upload" {
        paths.extend(params["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from));
    }
    if let Some(d) = params["dir"].as_str() {
        paths.push(d.to_string());
    }
    (paths.is_empty() || paths.iter().any(|p| !inside(p, &folders))).then_some("outside_limits")
}

fn activity_path(s: &State) -> Option<PathBuf> {
    s.setting_path("api-activity.json")
}

fn load_activity(s: &State) {
    if API.with(|a| std::mem::replace(&mut a.borrow_mut().activity_loaded, true)) {
        return;
    }
    let text = activity_path(s).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&text) else { return };
    API.with(|a| {
        let mut a = a.borrow_mut();
        for (id, list) in m {
            let rows = list
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| (r[0].as_i64().unwrap_or(0), r[1].as_str().unwrap_or_default().into(), r[2].as_str().unwrap_or_default().into(), r[3].as_str().unwrap_or_default().into()))
                .collect();
            a.activity.insert(id, rows);
        }
    });
}

/// What another app just did, for Settings' list (its last 50).
fn record(s: &State, id: &str, method: &str, params: &Value) {
    if matches!(method, "subscribe" | "unsubscribe" | "transfers" | "received") {
        return; // (nothing to see)
    }
    if method == "files.search" && (params["offset"].as_u64().unwrap_or(0) > 0 || params["cancel"].as_bool() == Some(true)) {
        return; // (a search's next pages: its first said it)
    }
    load_activity(s);
    let device = if method == "send" { target(s, params["device"].as_str().unwrap_or_default()).unwrap_or_default() } else { params["device"].as_str().unwrap_or_default().to_string() };
    let path = params["path"].as_str().map(String::from)
        .or_else(|| params["paths"].as_array().and_then(|l| l.first()).and_then(Value::as_str).map(|p| {
            let more = params["paths"].as_array().map_or(0, Vec::len);
            if more > 1 { format!("{p} (+{})", more - 1) } else { p.to_string() }
        }))
        .unwrap_or_default();
    let map: serde_json::Map<String, Value> = API.with(|a| {
        let mut a = a.borrow_mut();
        let rows = a.activity.entry(id.to_string()).or_default();
        // (a search asked again and again for its first page: once)
        if !(method == "files.search" && rows.front().is_some_and(|r| r.1 == method && r.3 == path && now_ms() - r.0 < 60_000)) {
            rows.push_front((now_ms(), method.to_string(), device, path));
        }
        rows.truncate(50);
        a.activity.iter().map(|(k, v)| (k.clone(), Value::Array(v.iter().map(|r| json!([r.0, r.1, r.2, r.3])).collect()))).collect()
    });
    if let Some(p) = activity_path(s) {
        let _ = std::fs::write(p, serde_json::to_string(&Value::Object(map)).unwrap_or_default());
    }
}

thread_local! {
    static PUBLISHED: RefCell<String> = const { RefCell::new(String::new()) };
}

/// What plyGround's apps read on the phone (AirLinkApi's provider): the fling target, then a line per paired device
/// (id, name, platform, online, takes flings), tab-separated; told to Kotlin when it changes. A computer: nothing.
pub(super) fn publish(s: &State) {
    if !cfg!(target_os = "android") {
        return;
    }
    let clean = |t: &str| t.replace(['\t', '\n', '\r'], " ");
    let target = fling_target_of(s);
    super::fling::update(&target);
    let mut out = target + "\n";
    for p in s.peers.peek().iter().filter(|p| p.paired) {
        out += &format!(
            "{}\t{}\t{}\t{}\t{}\n",
            clean(&p.id),
            clean(&s.peer_name_of(&p.id, &p.name)),
            clean(&p.platform),
            if p.online { 1 } else { 0 },
            if super::settings::device_flag(&p.id, "fling") { 1 } else { 0 }
        );
    }
    if PUBLISHED.with(|l| *l.borrow() == out) {
        return;
    }
    #[cfg(target_os = "android")]
    crate::android::bridge::call_void("MainActivity", "setApiState", &[crate::android::bridge::Arg::Str(&out)]);
    PUBLISHED.with(|l| *l.borrow_mut() = out);
}

/// A transfer's row to Kotlin's AirLinkApi (its /transfers), tab-separated.
fn publish_transfer(row: &Value) {
    #[cfg(target_os = "android")]
    {
        let f = |k: &str| match &row[k] {
            Value::String(t) => t.replace(['\t', '\n', '\r'], " "),
            v => v.to_string(),
        };
        let line = ["id", "device_id", "name", "files_done", "files_total", "bytes_done", "bytes_total", "state", "error", "direction", "origin"]
            .map(f)
            .join("\t");
        crate::android::bridge::call_void("MainActivity", "setApiTransfer", &[crate::android::bridge::Arg::Str(&line)]);
    }
    #[cfg(not(target_os = "android"))]
    let _ = row;
}

fn load_apps(s: &State) {
    let text = s.setting_path("api-apps.json").and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let list: Vec<ApiAppEntry> = serde_json::from_str::<Value>(&text)
        .unwrap_or_default()
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let id = a["id"].as_str().filter(|i| !i.is_empty())?.to_string();
            let strings = |k: &str| -> Vec<String> { a[k].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect() };
            let mut scopes = strings("scopes");
            if a.get("wanted").is_none() && scopes.iter().any(|s| s == "files") {
                scopes.push("files.write".into()); // (allowed before "files" was split: it changed files too)
            }
            Some(ApiAppEntry {
                id,
                name: a["name"].as_str().unwrap_or_default().into(),
                scopes,
                denied: a["denied"].as_bool().unwrap_or(false),
                off: strings("off"),
                wanted: strings("wanted"),
                purposes: strings("purposes"),
                until: a["until"].as_i64().unwrap_or(0),
                signer: a["signer"].as_str().unwrap_or_default().into(),
                last_used: a["last_used"].as_i64().unwrap_or(0),
                used: a["used"].as_array().into_iter().flatten().map(|v| v.as_i64().unwrap_or(0)).collect(),
                devices: strings("devices"),
                folders: strings("folders"),
            })
        })
        .collect();
    s.api_apps.set(list);
}

fn save_apps(s: &State) {
    let list: Vec<Value> = s
        .api_apps
        .peek()
        .iter()
        .map(|e| json!({ "id": e.id, "name": e.name, "scopes": e.scopes, "denied": e.denied, "off": e.off, "wanted": e.wanted,
                         "purposes": e.purposes, "until": e.until, "signer": e.signer, "last_used": e.last_used, "used": e.used,
                         "devices": e.devices, "folders": e.folders }))
        .collect();
    if let Some(p) = s.setting_path("api-apps.json") {
        let _ = std::fs::write(p, serde_json::to_string_pretty(&list).unwrap_or_default() + "\n");
    }
}

/// Starts the API (once the state knows its data folder).
pub(super) fn start(s: &State) {
    load_apps(s);
    api_server::serve();
    core_link::sync_ticks(); // (asks unanswered end in "timeout": tick)
}

/// "" if the app may use `scopes` now; else why not (asking the user if nobody has yet).
fn access(s: &State, who: &ApiApp, mut scopes: Vec<String>) -> &'static str {
    if who.plyground {
        return "";
    }
    if !App.other_apps() {
        return "apps_disabled";
    }
    if who.id.is_empty() {
        return "not_allowed";
    }
    // (only what its hello said, and why)
    if scopes.iter().any(|sc| !who.purposes.iter().any(|(w, _)| w == sc)) {
        return "undeclared";
    }
    // (another app under its package name now: what the user answered was for that one)
    if !who.signer.is_empty() && s.api_apps.peek().iter().any(|e| e.id == who.id && !e.signer.is_empty() && e.signer != who.signer) {
        let mut list = s.api_apps.peek();
        list.retain(|e| e.id != who.id);
        s.api_apps.set(list);
        save_apps(s);
    }
    expire(s, &who.id);
    if let Some(e) = s.api_apps.peek().iter().find(|a| a.id == who.id) {
        if e.denied {
            return "denied";
        }
        let refused = scopes.iter().any(|sc| e.off.contains(sc));
        scopes.retain(|sc| !e.scopes.contains(sc) && !e.off.contains(sc));
        if scopes.is_empty() && refused {
            return "denied";
        }
    }
    if scopes.is_empty() {
        return "";
    }
    ask(s, who, scopes);
    "asking"
}

/// An allowed app used `scope` now: kept (at most once an hour on disk), for the 60 days and Settings.
fn used(s: &State, id: &str, scope: &str) {
    let now = now_ms();
    let mut list = s.api_apps.peek();
    let Some(e) = list.iter_mut().find(|e| e.id == id) else { return };
    let stale = now - e.last_used > 3600 * 1000;
    e.last_used = now;
    if let Some(i) = e.wanted.iter().position(|w| w == scope) {
        e.used.resize(e.wanted.len(), 0);
        e.used[i] = now;
    }
    s.api_apps.set(list);
    if stale {
        save_apps(s);
    }
}

/// How long an app may go without using Konrul before what it had goes: 60 days.
const IDLE_MS: i64 = 60 * 24 * 3600 * 1000;

/// An app allowed for a while whose while is over, or that hasn't used Konrul for 60 days: what it had goes, and it is
/// asked again.
fn expire(s: &State, id: &str) {
    let now = now_ms();
    let mut list = s.api_apps.peek();
    let Some(e) = list.iter_mut().find(|e| {
        e.id == id && !e.scopes.is_empty() && ((e.until != 0 && e.until <= now) || (e.last_used != 0 && now - e.last_used > IDLE_MS))
    }) else {
        return;
    };
    e.scopes.clear();
    e.until = 0;
    s.api_apps.set(list);
    save_apps(s);
}

/// What a scope lets an app do, in the user's words.
pub fn scope_text(scope: &str) -> String {
    match scope {
        "files" => tr("Eşleşmiş cihazların dosyalarını, fotoğraflarını ve müziklerini görmek, almak ve oynatmak"),
        "files.write" => tr("Eşleşmiş cihazlarda klasör oluşturmak, dosya yüklemek, taşımak, adını değiştirmek ve silmek"),
        _ => tr("Cihazlarınızı görmek, onlara dosya göndermek ve aktarımları izlemek"),
    }
}

/// Each scope asked for and the app's reason: the notification's text.
fn scopes_text(scopes: &[String], purposes: &[String]) -> String {
    scopes
        .iter()
        .zip(purposes)
        .map(|(sc, why)| format!("• {}\n  {}", scope_text(sc), trs("Neden: {}", &[why])))
        .collect::<Vec<_>>()
        .join("\n")
}

fn ask(s: &State, who: &ApiApp, scopes: Vec<String>) {
    let mut all = scopes;
    if let Some(p) = s.prompts.peek().into_iter().find(|p| p.is_app && p.app_id == who.id) {
        if all.iter().all(|sc| p.scopes.contains(sc)) {
            return; // (asked already)
        }
        s.remove_prompt(p.request_id);
        super::notify::prompt_gone(p.request_id);
        for sc in p.scopes {
            if !all.contains(&sc) {
                all.push(sc);
            }
        }
    }
    all.sort_by_key(|sc| SCOPES.iter().position(|k| k == sc));
    let purposes: Vec<String> = all.iter().map(|sc| who.purposes.iter().find(|(w, _)| w == sc).map(|(_, p)| p.clone()).unwrap_or_default()).collect();
    let request_id = APP_PROMPT_BIT | API.with(|a| {
        let mut a = a.borrow_mut();
        a.next_prompt += 1;
        a.next_prompt
    });
    let name = if who.name.is_empty() { who.id.clone() } else { who.name.clone() };
    let prompt = Prompt { request_id, peer_name: name.clone(), is_app: true, app_id: who.id.clone(), scopes: all.clone(), purposes: purposes.clone(),
                          unsafe_place: who.unsafe_place, ..Default::default() };
    let mut text = scopes_text(&all, &purposes);
    if who.unsafe_place {
        text += &format!("\n⚠ {}", tr("Bu uygulama geçici bir klasörden ya da İndirilenler'den çalışıyor; oraya herhangi bir program konabilir."));
    }
    super::notify::app_access(request_id, trs("{} Konrul'u kullanmak istiyor", &[&name]), text);
    let mut list = s.prompts.peek();
    list.push(prompt);
    s.prompts.set(list);
}

/// The user's answer to an app's question: kept, and told to the app's connections ("access"). `days`: allowed for that
/// long (0: for good); declined if not `allow` (not asked again until the app is removed in Settings).
pub(super) fn answer_app(s: &State, request_id: u64, allow: bool, days: i64) {
    let Some(prompt) = s.prompts.peek().into_iter().find(|p| p.request_id == request_id) else { return };
    s.remove_prompt(request_id);
    super::notify::prompt_gone(request_id);
    let mut list = s.api_apps.peek();
    let i = list.iter().position(|a| a.id == prompt.app_id).unwrap_or_else(|| {
        list.push(ApiAppEntry { id: prompt.app_id.clone(), ..Default::default() });
        list.len() - 1
    });
    let e = &mut list[i];
    e.name = prompt.peer_name.clone();
    for (sc, why) in prompt.scopes.iter().zip(&prompt.purposes) {
        match e.wanted.iter().position(|w| w == sc) {
            Some(i) => e.purposes[i] = why.clone(),
            None => {
                e.wanted.push(sc.clone());
                e.purposes.push(why.clone());
            }
        }
    }
    e.signer = API.with(|a| a.borrow().apps.values().find(|w| w.id == prompt.app_id).map(|w| w.signer.clone())).unwrap_or_default();
    if allow {
        e.last_used = now_ms(); // (its 60 days start now)
        e.denied = false;
        for sc in &prompt.scopes {
            if !e.scopes.contains(sc) {
                e.scopes.push(sc.clone());
            }
            e.off.retain(|o| o != sc);
        }
        // (for a while: the shorter of this and what it had; for good only if both are)
        let until = if days > 0 { now_ms() + days * 24 * 3600 * 1000 } else { 0 };
        e.until = if e.scopes.len() == prompt.scopes.len() || e.until == 0 { until } else if until == 0 { e.until } else { e.until.min(until) };
    } else {
        for sc in &prompt.scopes {
            if !e.off.contains(sc) {
                e.off.push(sc.clone());
            }
        }
        e.denied = e.scopes.is_empty(); // (asked for more and refused: what it had stays)
    }
    s.api_apps.set(list);
    save_apps(s);
    tell_access(s, &prompt.app_id, !allow);
}

/// An app the user answered said hello again: Settings shows the reasons it gives now (and its name). If it gives
/// another reason for anything it was allowed, everything it was allowed goes until the user answers again (what it
/// refused stays refused).
fn remember_purposes(s: &State, who: &ApiApp) {
    if who.plyground {
        return;
    }
    let mut list = s.api_apps.peek();
    let Some(e) = list.iter_mut().find(|e| e.id == who.id) else { return };
    let mut changed = false;
    if !who.name.is_empty() && e.name != who.name {
        e.name = who.name.clone();
        changed = true;
    }
    for (sc, why) in &who.purposes {
        if let Some(i) = e.wanted.iter().position(|w| w == sc) {
            if e.purposes.get(i) != Some(why) {
                if e.scopes.contains(sc) {
                    e.scopes.clear(); // (all of it asked again now, with the new reasons)
                    e.until = 0;
                }
                e.purposes[i] = why.clone();
                changed = true;
            }
        }
    }
    if changed {
        s.api_apps.set(list);
        save_apps(s);
    }
}

/// An app's connections hear what it may use now ("access").
fn tell_access(s: &State, app_id: &str, denied: bool) {
    let granted = s.api_apps.peek().into_iter().find(|e| e.id == app_id).map(|e| e.scopes).unwrap_or_default();
    let line = json!({ "event": "access", "granted": granted, "denied": denied }).to_string();
    let connections: Vec<u64> = API.with(|a| a.borrow().apps.iter().filter(|(_, w)| w.id == app_id).map(|(c, _)| *c).collect());
    for c in connections {
        api_server::reply(c, line.clone());
    }
}

/// Every connection now, with its program.
pub(super) fn app_connections() -> Vec<(u64, ApiApp)> {
    API.with(|a| a.borrow().apps.iter().map(|(c, w)| (*c, w.clone())).collect())
}

/// A connection came (its program) or went.
pub(super) fn connected(connection: u64, mut app: ApiApp) {
    API.with(|a| {
        let mut a = a.borrow_mut();
        // (Android's calls come one by one: what its hello said stays)
        if let Some(was) = a.apps.get(&connection).filter(|w| w.id == app.id) {
            if !was.name.is_empty() {
                app.name = was.name.clone();
            }
            app.purposes = was.purposes.clone();
        }
        a.apps.insert(connection, app);
    })
}

pub(super) fn closed(connection: u64) {
    API.with(|a| {
        let mut a = a.borrow_mut();
        a.apps.remove(&connection);
        a.subscribers.remove(&connection);
        a.shown.retain(|k| k.0 != connection);
    });
}

/// One request: {"id": …, "method": …, "params": {…}} → {"id": …, "result": …} or {"id": …, "error": {"code": …}}.
pub(super) fn request(s: &State, connection: u64, line: &str) {
    let request: Value = serde_json::from_str(line).unwrap_or_default();
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request["method"].as_str().unwrap_or_default().to_string();
    let params = &request["params"];
    let result = |v: Value| api_server::reply(connection, json!({ "id": id, "result": v }).to_string());
    let error = |code: &str| api_server::reply(connection, json!({ "id": id, "error": { "code": code } }).to_string());
    if method.is_empty() {
        return error("bad_request");
    }
    // Who asks: plyGround's apps may do everything; another app what the user allowed it.
    let mut who = API.with(|a| a.borrow().apps.get(&connection).cloned()).unwrap_or_default();
    super::app_relay::app_seen(s, connection, &who); // (a plyGround app: messages held for it go to it)
    if method == "hello" {
        if let Some(name) = params["name"].as_str().filter(|n| !n.is_empty() && n.len() <= 80) {
            who.name = name.to_string();
        }
        // What it uses and why: {"scope": "purpose", …}. Another app must say why for each (plyGround's need not).
        let mut purposes: Vec<(String, String)> = Vec::new();
        match &params["scopes"] {
            Value::Object(m) => {
                for (sc, why) in m {
                    let why = why.as_str().unwrap_or_default().trim();
                    if !SCOPES.contains(&sc.as_str()) {
                        return error("unknown_scope");
                    }
                    if why.is_empty() && !who.plyground {
                        return error("purpose_required");
                    }
                    purposes.push((sc.clone(), why.chars().take(300).collect()));
                }
            }
            Value::Array(l) if who.plyground => {
                for sc in l.iter().filter_map(Value::as_str).filter(|sc| SCOPES.contains(sc)) {
                    purposes.push((sc.to_string(), String::new()));
                }
            }
            Value::Null if who.plyground => {}
            _ => return error("purpose_required"),
        }
        if purposes.is_empty() && !who.plyground {
            return error("purpose_required");
        }
        purposes.sort_by_key(|(sc, _)| SCOPES.iter().position(|k| k == sc));
        who.purposes = purposes;
        API.with(|a| a.borrow_mut().apps.insert(connection, who.clone()));
        remember_purposes(s, &who);
        let wanted: Vec<String> = who.purposes.iter().map(|(sc, _)| sc.clone()).collect();
        let why = if wanted.is_empty() { access(s, &who, Vec::new()) } else { access(s, &who, wanted) };
        let granted: Vec<String> = if who.plyground {
            SCOPES.iter().map(|sc| sc.to_string()).collect()
        } else {
            s.api_apps.peek().into_iter().find(|e| e.id == who.id && !e.denied).map(|e| e.scopes).unwrap_or_default()
        };
        let state = match why {
            "" => "granted",
            "apps_disabled" => "disabled",
            w => w,
        };
        return result(json!({ "api_version": API_VERSION, "app": who.name, "plyground": who.plyground, "state": state, "granted": granted,
                            "features": FEATURES }));
    }
    let scope = scope_of(&method);
    if !scope.is_empty() {
        let why = access(s, &who, vec![scope.to_string()]);
        if !why.is_empty() {
            return error(why);
        }
        if !who.plyground {
            if let Some(why) = outside_limits(s, connection, &who, &method, params) {
                return error(why);
            }
            used(s, &who.id, scope);
            record(s, &who.id, &method, params);
        }
    }
    if method == "status" {
        let me = s.me.peek();
        return result(json!({ "api_version": API_VERSION, "ready": core_link::try_node().is_some(), "device_id": me.id,
                              "name": me.name, "platform": me.platform, "fling_target": App.fling_target(), "features": FEATURES }));
    }
    let Some(node) = core_link::try_node() else { return error("not_ready") };
    match method.as_str() {
        "devices" => result(devices_for(s, &who)),
        "transfers" => result(transfer_list()),
        "subscribe" => {
            API.with(|a| a.borrow_mut().subscribers.insert(connection));
            result(json!({}))
        }
        "unsubscribe" => {
            API.with(|a| a.borrow_mut().subscribers.remove(&connection));
            result(json!({}))
        }
        "send" => {
            let paths: Vec<String> = params["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|p| !p.is_empty()).map(String::from).collect();
            if paths.iter().any(|p| !Path::new(p).is_absolute() || !Path::new(p).exists()) {
                return error("read_failed");
            }
            match send_files(s, params["device"].as_str().unwrap_or_default(), &paths) {
                Ok(transfer) => result(json!({ "transfer_id": transfer })),
                Err(code) => error(code),
            }
        }
        "cancel" => {
            let Some(transfer) = params["transfer_id"].as_str().filter(|t| !t.is_empty()) else { return error("bad_request") };
            node.cancel_transfer(transfer);
            result(json!({}))
        }
        "received" => result(Value::Array(API.with(|a| a.borrow().received.iter().cloned().collect()))),
        // ("Konrul'dan yapıştır": what it would paste, of the kinds the app takes, and pasting it into a folder)
        "clip" => {
            let what = super::paste::pastable(&type_list(&params["types"]));
            let names: Vec<String> = what.paths.iter().map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string()).collect();
            result(json!({ "source": what.source, "device_id": what.peer_id, "count": names.len(), "names": names, "cut": what.cut }))
        }
        "paste" => {
            let dir = params["dir"].as_str().unwrap_or_default();
            if dir.is_empty() || !Path::new(dir).is_absolute() || !Path::new(dir).is_dir() {
                return error("bad_request");
            }
            let paste_id = API.with(|a| {
                let mut a = a.borrow_mut();
                a.pastes += 1;
                a.pastes
            });
            match super::paste::paste_into(s, dir, &type_list(&params["types"]), paste_id) {
                Ok(count) => result(json!({ "count": count, "paste_id": paste_id.to_string() })),
                Err(code) => error(code),
            }
        }
        m if m.starts_with("files.") || m.starts_with("media.") => files(s, connection, id.clone(), m, params),
        m @ ("apps.send" | "apps.has") => super::app_relay::request(s, connection, id.clone(), &who, m, params),
        _ => error("unknown_method"),
    }
}

thread_local! {
    /// Fling's priority list (the data dir's fling-order: a phone's), read once; ids, the first one first.
    static FLING_ORDER: std::cell::OnceCell<MutableState<Vec<String>>> = const { std::cell::OnceCell::new() };
}

fn saved_order(s: &State) -> MutableState<Vec<String>> {
    FLING_ORDER.with(|o| {
        o.get_or_init(|| {
            let read = |name| s.setting_path(name).and_then(|p| std::fs::read_to_string(p).ok());
            let mut ids: Vec<String> = match read("fling-order") {
                Some(text) => text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect(),
                // (before the list: the computer last used, the C++ app's fling-target, first)
                None => read("fling-target").map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).into_iter().collect(),
            };
            ids.dedup();
            mutable_state_of(ids)
        })
        .clone()
    })
}

/// The computers a fling may go to: the paired ones (online or not) whose own settings take flings, in the
/// priority list's order, the ones not in it yet after them by name.
fn fling_order_of(s: &State) -> Vec<String> {
    let saved = saved_order(s).peek();
    let mut candidates: Vec<(String, String)> = s
        .peers
        .peek()
        .iter()
        .filter(|p| p.paired && p.platform != "android" && super::settings::device_flag(&p.id, "fling"))
        .map(|p| (p.id.clone(), p.name.to_lowercase()))
        .collect();
    candidates.sort_by_key(|(id, name)| (saved.iter().position(|s| s == id).unwrap_or(usize::MAX), name.clone()));
    candidates.into_iter().map(|(id, _)| id).collect()
}

/// The computer a send naming no device goes to: on a phone, the first of the priority list online; on a computer
/// (no list), the only paired computer online that takes flings (none when there are more).
/// (fling.rs's too)
pub(super) fn fling_target(s: &State) -> String {
    fling_target_of(s)
}

fn fling_target_of(s: &State) -> String {
    let peers = s.peers.peek();
    let online = |id: &String| peers.iter().any(|p| &p.id == id && p.online);
    if !crate::is_desktop() {
        return fling_order_of(s).into_iter().find(online).unwrap_or_default();
    }
    let candidates: Vec<String> = fling_order_of(s).into_iter().filter(online).collect();
    if candidates.len() == 1 { candidates[0].clone() } else { String::new() }
}

impl App {
    /// The fling target (subscribes: it changes as devices come and go, and with their settings).
    pub fn fling_target(&self) -> String {
        with(|s| {
            s.peers.value();
            saved_order(s).value();
            fling_target_of(s)
        })
    }

    /// Fling's priority list (Settings'): the computers that take flings, the first one online getting them.
    pub fn fling_order(&self) -> Vec<String> {
        let _ = self.device_settings(""); // (read again as devices' settings change)
        with(|s| {
            s.peers.value();
            saved_order(s).value();
            fling_order_of(s)
        })
    }

    /// `peer_id` one place up (or down) the priority list.
    pub fn move_fling_device(&self, peer_id: &str, up: bool) {
        with(|s| {
            let mut order = fling_order_of(s);
            let Some(i) = order.iter().position(|id| id == peer_id) else { return };
            let j = if up { i.checked_sub(1) } else { (i + 1 < order.len()).then_some(i + 1) };
            let Some(j) = j else { return };
            order.swap(i, j);
            // (the ones not taking flings now keep their places after these, for when they do again)
            let mut saved = order.clone();
            saved.extend(saved_order(s).peek().into_iter().filter(|id| !order.contains(id)));
            if let Some(p) = s.setting_path("fling-order") {
                let _ = std::fs::write(p, saved.join("\n") + "\n");
            }
            saved_order(s).set(saved);
            publish(s);
        });
    }
}

/// The device a send goes to: the one named (paired, online), else the fling target.
fn target(s: &State, device: &str) -> Result<String, &'static str> {
    if device.is_empty() {
        let t = App.fling_target();
        return if t.is_empty() { Err("no_device") } else { Ok(t) };
    }
    match s.peers.peek().into_iter().find(|p| p.id == device && p.paired) {
        Some(p) if p.online => Ok(p.id),
        Some(_) => Err("device_offline"),
        None => Err("not_paired"),
    }
}

/// An app's send: its transfer's id (followed and told as the transfer goes).
fn send_files(s: &State, device: &str, paths: &[String]) -> Result<String, &'static str> {
    let to = target(s, device)?;
    if paths.is_empty() {
        return Err("read_failed");
    }
    let transfer: String = (0..16).map(|_| format!("{:x}", rand_nibble())).collect();
    // The files as the core sends them: a folder's files by name, depth first, under the folder's own name; links
    // and special files left out.
    fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, i64)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let child = format!("{rel}/{}", e.file_name().to_string_lossy());
            let Ok(t) = e.file_type() else { continue };
            if t.is_symlink() {
                continue;
            }
            if t.is_dir() {
                walk(&e.path(), &child, out);
            } else if t.is_file() {
                out.push((child, e.metadata().map_or(0, |m| m.len() as i64)));
            }
        }
    }
    let mut files = Vec::new();
    for p in paths {
        let path = Path::new(p);
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        if path.is_dir() {
            walk(path, &name, &mut files);
        } else {
            files.push((name, std::fs::metadata(path).map_or(0, |m| m.len() as i64)));
        }
    }
    API.with(|a| {
        let mut a = a.borrow_mut();
        a.sent.insert(transfer.clone(), Sent { device: to.clone(), files, told: String::new(), told_at: 0 });
        a.started.insert(transfer.clone());
    });
    core_link::send_files_as(to, paths.iter().map(PathBuf::from).collect(), transfer.clone());
    Ok(transfer)
}

fn rand_nibble() -> u8 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_i64(now_ms());
    (h.finish() & 15) as u8
}

fn transfer_list() -> Value {
    let now = now_ms();
    API.with(|a| {
        let mut a = a.borrow_mut();
        a.rows.retain(|_, (_, ended)| *ended == 0 || now - *ended <= 60_000);
        Value::Array(a.rows.values().map(|(v, _)| v.clone()).collect())
    })
}

/// A transfer's row: kept, and told to subscribers.
fn told(row: Value) {
    let ended = matches!(row["state"].as_str(), Some("done" | "failed" | "cancelled"));
    let id = row["id"].as_str().unwrap_or_default().to_string();
    API.with(|a| a.borrow_mut().rows.insert(id, (row.clone(), if ended { now_ms() } else { 0 })));
    publish_transfer(&row);
    event(json!({ "event": "transfer", "transfer": row }));
}

fn state_of(t: &Transfer) -> &'static str {
    if t.completed {
        "done"
    } else if !t.error.is_empty() {
        if t.error == tr("İptal edildi") { "cancelled" } else { "failed" }
    } else if t.waiting {
        "queued"
    } else {
        "running"
    }
}

/// The transfers changed: each one's row told (at most four times a second while it runs).
pub(super) fn transfers_changed(s: &State) {
    let now = now_ms();
    let list = s.transfers.peek();
    let mut rows = Vec::new();
    API.with(|a| {
        let mut a = a.borrow_mut();
        let ids: Vec<String> = a.sent.keys().cloned().collect();
        for id in ids {
            let sent = a.sent.get_mut(&id).unwrap();
            let sizes: i64 = sent.files.iter().map(|f| f.1).sum();
            let (mut done, mut total, mut state, mut error) = (0, sizes, "queued", String::new());
            if let Some(t) = list.iter().find(|t| t.id == id) {
                if t.total > 0 {
                    total = t.total;
                }
                done = t.done;
                state = state_of(t);
                if state == "done" {
                    done = total;
                    state = "done";
                } else if state == "queued" && !t.waiting {
                    state = "running";
                }
                error = t.error.clone();
            }
            // The file going now, and how many are done: where the bytes sent fall among the files.
            let at = if total > 0 && sizes > 0 { (done as f64 * sizes as f64 / total as f64) as i64 } else { 0 };
            let mut files_done = 0;
            let mut end = 0;
            for f in &sent.files {
                end += f.1;
                if at < end {
                    break;
                }
                files_done += 1;
            }
            if state == "done" {
                files_done = sent.files.len();
            }
            let name = sent.files.get(files_done.min(sent.files.len().saturating_sub(1))).map(|f| f.0.clone()).unwrap_or_default();
            let ended = matches!(state, "done" | "failed" | "cancelled");
            let row = json!({ "id": id, "device_id": sent.device, "name": name, "files_done": files_done, "files_total": sent.files.len(),
                              "bytes_done": done, "bytes_total": total, "state": state, "error": error, "direction": "outgoing", "origin": "api" });
            let text = row.to_string();
            if text != sent.told && (ended || now - sent.told_at >= 250) {
                sent.told = text;
                sent.told_at = now;
                rows.push(row);
            }
            if ended {
                a.sent.remove(&id);
            }
        }
        for t in &list {
            if a.started.contains(&t.id) {
                continue;
            }
            let state = state_of(t);
            let origin = if a.pulled.contains(&t.id) { "api" } else { "airlink" };
            let row = json!({ "id": t.id, "device_id": t.peer_id, "name": "", "files_done": if t.completed { t.file_count } else { 0 },
                              "files_total": t.file_count, "bytes_done": if t.completed { t.total } else { t.done }, "bytes_total": t.total,
                              "state": state, "error": t.error, "direction": if t.incoming { "incoming" } else { "outgoing" }, "origin": origin });
            let text = row.to_string();
            let ended = matches!(state, "done" | "failed" | "cancelled");
            let (last, at) = a.others.entry(t.id.clone()).or_default();
            if text != *last && (ended || now - *at >= 250) {
                *last = text;
                *at = now;
                rows.push(row);
            }
        }
    });
    for row in rows {
        told(row);
    }
}

/// Files that came from a device (not a fetch's, not a folder sync's): told as "received".
/// An app's `paste` is in: where its files went (a name of their own where the folder had one already), told to the
/// subscribers (`pasted`).
pub(super) fn pasted(paste_id: u64, dir: &str, placed: &[PathBuf]) {
    let paths: Vec<String> = placed.iter().map(|p| p.display().to_string()).collect();
    event(json!({ "event": "pasted", "paste_id": paste_id.to_string(), "dir": dir, "paths": paths }));
}

pub(super) fn received(transfer_id: &str, peer_id: &str, files: &[String]) {
    let body = json!({ "transfer_id": transfer_id, "device_id": peer_id, "paths": files, "at": now_ms() });
    API.with(|a| {
        let mut a = a.borrow_mut();
        a.received.push_back(body.clone());
        while a.received.len() > 50 {
            a.received.pop_front();
        }
    });
    let mut line = body;
    line["event"] = "received".into();
    event(line);
}

fn random_id() -> String {
    (0..16).map(|_| format!("{:x}", rand_nibble())).collect()
}

/// Another device's files for an app (scope "files"): asked of it, answered when it answers (`answer`).
/// `clip`'s and `paste`'s `types`: the kinds an app takes (none: all).
fn type_list(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

fn files(s: &State, connection: u64, id: Value, method: &str, params: &Value) {
    let error = |code: &str| api_server::reply(connection, json!({ "id": id, "error": { "code": code } }).to_string());
    let peer = params["device"].as_str().unwrap_or_default().to_string();
    match s.peers.peek().into_iter().find(|p| p.id == peer && p.paired) {
        None => return error("not_paired"),
        Some(p) if !p.online => return error("device_offline"),
        _ => {}
    }
    let strings = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect() };
    let str_of = |v: &Value| v.as_str().unwrap_or_default().to_string();
    // (files.list's page; an Android app's at most 2000 entries, a binder answer's 1 MB)
    let offset = params["offset"].as_i64().unwrap_or(0).max(0) as usize;
    let most = if connection & api_server::VIRTUAL != 0 { 2000 } else { 0 };
    let limit = match params["limit"].as_i64().unwrap_or(0).max(0) as usize {
        0 => most,
        l if most == 0 => l,
        l => l.min(most),
    };
    let ask = |kind: &'static str, mut body: Value, path: String, method: String| {
        let req = API.with(|a| {
            let mut a = a.borrow_mut();
            a.next_req += 1;
            let req = a.next_req;
            a.asks.insert(req, Ask { waiter: None, connection, id: id.clone(), peer: peer.clone(), method, path, at: now_ms(), offset, limit, size: params["size"].as_i64().unwrap_or(256).clamp(32, 1024) });
            req
        });
        body["req"] = req.into();
        core_link::send_app_message(peer.clone(), kind, body);
    };
    let m = method.to_string();
    match method {
        "files.list" => ask("files.list", json!({ "path": str_of(&params["path"]) }), String::new(), m),
        "files.search" => {
            if str_of(&params["query"]).trim().is_empty() {
                return error("bad_request");
            }
            // (its pages: an Android app's at most 1000 entries, under a binder answer's 1 MB)
            let page = if connection & api_server::VIRTUAL != 0 { if limit == 0 { 1000 } else { limit.min(1000) } } else { limit };
            ask("files.search", json!({ "path": str_of(&params["path"]), "query": str_of(&params["query"]),
                                        "hidden": params["hidden"].as_bool().unwrap_or(false), "cancel": params["cancel"].as_bool().unwrap_or(false),
                                        "offset": offset, "limit": page }), String::new(), m)
        }
        "media.list" | "media.thumb" => {
            let kind = params["kind"].as_str().filter(|k| !k.is_empty()).unwrap_or("visual");
            if !matches!(kind, "visual" | "audio") {
                return error("bad_request");
            }
            if method == "media.list" {
                let offset = params["offset"].as_i64().unwrap_or(0).max(0);
                ask("media.list", json!({ "kind": kind, "offset": offset }), kind.to_string(), m)
            } else {
                let Some(item) = params["id"].as_i64() else { return error("bad_request") };
                let size = params["size"].as_i64().unwrap_or(256).clamp(32, 2048);
                ask("media.thumb", json!({ "kind": kind, "id": item, "size": size }), String::new(), m)
            }
        }
        "files.read" => {
            let path = str_of(&params["path"]);
            if path.is_empty() {
                return error("bad_request");
            }
            let offset = params["offset"].as_i64().unwrap_or(0).max(0);
            // (an Android app's answer goes through a binder call: at most 1 MB, base64 in UTF-16)
            let most = if connection & api_server::VIRTUAL != 0 { 256 * 1024 } else { 512 * 1024 };
            let length = params["length"].as_i64().unwrap_or(most).clamp(0, most);
            ask("files.read", json!({ "path": path, "offset": offset, "length": length }), String::new(), m)
        }
        "files.thumb" => {
            let path = str_of(&params["path"]);
            if path.is_empty() {
                return error("bad_request");
            }
            // (a picture, a video's frame or a song's cover; another file is never answered)
            let name = Path::new(&path).file_name().unwrap_or_default().to_string_lossy().to_string();
            if !(super::serve_files::is_picture(&name) || super::serve_files::is_video_name(&name) || super::media_info::is_audio(&name)) {
                return error("not_a_picture");
            }
            let size = params["size"].as_i64().unwrap_or(256).clamp(32, 1024);
            ask("files.thumb_request", json!({ "path": path, "size": size }), path, m)
        }
        "files.delete" => ask("files.delete", json!({ "paths": strings(&params["paths"]) }), String::new(), m),
        "files.rename" => ask("files.rename", json!({ "path": str_of(&params["path"]), "name": str_of(&params["name"]) }), String::new(), m),
        "files.mkdir" => ask("files.mkdir", json!({ "path": str_of(&params["path"]), "name": str_of(&params["name"]) }), String::new(), m),
        "files.copy" | "files.move" if params["to"].as_str().is_some_and(|t| !t.is_empty() && t != peer) => {
            // Into another device's folder: `device` sends them to `to` itself (its transfer told as "relay").
            let to = str_of(&params["to"]);
            match s.peers.peek().into_iter().find(|p| p.id == to && p.paired) {
                None => return error("not_paired"),
                Some(p) if !p.online => return error("device_offline"),
                _ => {}
            }
            let (paths, dir) = (strings(&params["paths"]), str_of(&params["dir"]));
            if paths.is_empty() || dir.is_empty() {
                return error("bad_request");
            }
            let transfer = random_id();
            let moved = method == "files.move";
            let name = match paths.as_slice() {
                [one] => Path::new(one).file_name().unwrap_or_default().to_string_lossy().to_string(),
                more => trs("{} öğe", &[&more.len().to_string()]),
            };
            API.with(|a| {
                a.borrow_mut().across.push(Across { transfer: transfer.clone(), from: peer.clone(), to: to.clone(), connection, name, files_total: paths.len(),
                                                    moved, heard: now_ms(), started: false })
            });
            core_link::send_app_message(peer.clone(), "files.send_to", json!({ "paths": paths, "to": to, "dir": dir, "move": moved, "transfer_id": transfer }));
            api_server::reply(connection, json!({ "id": id, "result": { "transfer_id": transfer } }).to_string());
            across_told(&transfer, "queued", 0, 0, "");
        }
        "files.copy" => ask("files.copy", json!({ "paths": strings(&params["paths"]), "dir": str_of(&params["dir"]) }), String::new(), m),
        "files.move" => ask("files.move", json!({ "paths": strings(&params["paths"]), "dir": str_of(&params["dir"]) }), String::new(), m),
        "files.get" => {
            // Into `dest`, a folder of this device's: its transfer's id is told at once.
            let dest = PathBuf::from(str_of(&params["dest"]));
            if !dest.is_absolute() {
                return error("bad_request");
            }
            let _ = std::fs::create_dir_all(&dest);
            if !dest.is_dir() {
                return error("write_failed");
            }
            let paths = strings(&params["paths"]);
            let names: BTreeSet<String> = paths.iter().filter_map(|p| Path::new(p).file_name()).map(|n| n.to_string_lossy().to_string()).collect();
            if names.is_empty() {
                return error("bad_request");
            }
            let transfer = random_id();
            API.with(|a| {
                let mut a = a.borrow_mut();
                a.pulled.insert(transfer.clone());
                a.pulls.push(Pull { peer: peer.clone(), dest, transfer: transfer.clone(), names, connection });
            });
            // (answered now; an error later fails the transfer)
            ask("files.get", json!({ "paths": paths, "transfer_id": transfer }), String::new(), format!("files.get:{transfer}"));
            api_server::reply(connection, json!({ "id": id, "result": { "transfer_id": transfer } }).to_string());
        }
        "files.upload" => {
            // This device's files (paths) into the other's folder `dir`; its transfer's id told.
            let paths = strings(&params["paths"]);
            if paths.iter().any(|p| !Path::new(p).is_absolute() || !Path::new(p).exists()) {
                return error("read_failed");
            }
            let dir = str_of(&params["dir"]);
            if paths.is_empty() || dir.is_empty() {
                return error("bad_request");
            }
            let names: Vec<String> = paths.iter().filter_map(|p| Path::new(p).file_name()).map(|n| n.to_string_lossy().to_string()).collect();
            core_link::send_app_message(peer.clone(), "files.upload", json!({ "dir": dir, "names": names }));
            match send_files(s, &peer, &paths) {
                Ok(t) => api_server::reply(connection, json!({ "id": id, "result": { "transfer_id": t } }).to_string()),
                Err(code) => error(code),
            }
        }
        "files.stream" => {
            // (its size first: a file that isn't there is told now). `quality: "preview"`: a computer's video made 720p
            // H.264 and AAC as it plays (api_stream.rs, model/preview_stream.rs); a phone makes none.
            let path = str_of(&params["path"]);
            if path.is_empty() {
                return error("bad_request");
            }
            let preview = match params["quality"].as_str().unwrap_or("original") {
                "original" | "" => false,
                "preview" => true,
                _ => return error("bad_request"),
            };
            if preview {
                if !crate::api_stream::is_video(&path) {
                    return error("not_a_video");
                }
                if s.peers.peek().iter().any(|p| p.id == peer && p.platform == "android") {
                    return error("unsupported");
                }
            }
            ask("files.read", json!({ "path": path, "offset": 0, "length": 0 }), path, if preview { "files.stream:preview".into() } else { m })
        }
        _ => error("unknown_method"),
    }
}

/// A copy across devices' row, told to apps (direction "relay", its `from_device_id` the device the files are on).
fn across_told(transfer: &str, state: &str, done: i64, total: i64, error: &str) {
    let Some(row) = API.with(|a| {
        a.borrow().across.iter().find(|c| c.transfer == transfer).map(|c| {
            json!({ "id": c.transfer, "device_id": c.to, "from_device_id": c.from, "name": c.name, "files_done": if state == "done" { c.files_total } else { 0 },
                    "files_total": c.files_total, "bytes_done": done, "bytes_total": total, "state": state, "error": error, "direction": "relay",
                    "origin": "api", "move": c.moved })
        })
    }) else { return };
    told(row);
}

/// What the devices of a copy across say of it: `from` its progress and end (files.relay), `to` where the files went
/// (files.relay_placed, told as "files.copied").
fn across_answer(peer_id: &str, kind: &str, body: &Value) -> bool {
    if !matches!(kind, "files.relay" | "files.relay_placed") {
        return false;
    }
    let transfer = body["transfer_id"].as_str().unwrap_or_default().to_string();
    let found = API.with(|a| {
        let mut a = a.borrow_mut();
        let c = a.across.iter_mut().find(|c| c.transfer == transfer && if kind == "files.relay" { c.from == peer_id } else { c.to == peer_id })?;
        c.heard = now_ms();
        Some((c.connection, c.from.clone(), c.to.clone()))
    });
    let Some((connection, from, to)) = found else { return true };
    if kind == "files.relay_placed" {
        api_server::reply(connection, json!({ "event": "files.copied", "transfer_id": transfer, "device_id": to, "from_device_id": from,
                                              "paths": body["paths"] }).to_string());
        return true;
    }
    let state = body["state"].as_str().unwrap_or("running");
    let (done, total) = (body["bytes_done"].as_i64().unwrap_or(0), body["bytes_total"].as_i64().unwrap_or(0));
    match state {
        "done" | "failed" => {
            across_told(&transfer, state, if state == "done" { total } else { done }, total, body["error"].as_str().unwrap_or_default());
            API.with(|a| a.borrow_mut().across.retain(|c| c.transfer != transfer));
        }
        _ => {
            API.with(|a| {
                if let Some(c) = a.borrow_mut().across.iter_mut().find(|c| c.transfer == transfer) {
                    c.started = true;
                }
            });
            across_told(&transfer, "running", done, total, "");
        }
    }
    true
}

/// Another device's answer: the API's when its `req` (or, for a small picture, its path) says so.
pub(super) fn answer(s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    if across_answer(peer_id, kind, body) {
        return true;
    }
    if !matches!(kind, "files.listing" | "files.found" | "files.thumb" | "files.changed" | "files.error" | "files.data" | "media.page" | "media.picture") {
        return false;
    }
    let ask = API.with(|a| {
        let mut a = a.borrow_mut();
        let key = if kind == "files.thumb" {
            // (by path, and by size where the answer tells it: an older device's doesn't)
            let size = body["size"].as_i64();
            a.asks
                .iter()
                .filter(|(_, q)| q.peer == peer_id && q.method == "files.thumb" && body["path"].as_str() == Some(q.path.as_str()))
                .filter(|(_, q)| size.is_none_or(|n| n == q.size))
                .min_by_key(|(k, _)| **k)
                .map(|(k, _)| *k)
        } else {
            body["req"].as_i64().filter(|r| a.asks.get(r).is_some_and(|q| q.peer == peer_id))
        };
        key.and_then(|k| a.asks.remove(&k))
    });
    let Some(mut q) = ask else { return false };
    let error = body["error"].as_str().unwrap_or_default();
    if let Some(waiter) = q.waiter.take() {
        let data = (error.is_empty() && kind == "files.data").then(|| crate::api_stream::unbase64(body["data"].as_str().unwrap_or_default()));
        let _ = waiter.send(data);
        return true;
    }
    let reply = |v: Value| api_server::reply(q.connection, v.to_string());
    if let Some(transfer) = q.method.strip_prefix("files.get:") {
        // (only an error answers a files.get)
        API.with(|a| a.borrow_mut().pulls.retain(|p| p.transfer != transfer));
        told(json!({ "id": transfer, "device_id": peer_id, "name": "", "files_done": 0, "files_total": 0, "bytes_done": 0, "bytes_total": 0,
                     "state": "failed", "error": if error.is_empty() { "failed" } else { error }, "direction": "incoming", "origin": "api" }));
        return true;
    }
    if !error.is_empty() {
        // (a phone's Konrul before 0.6.0 says "none" for a file with no small picture)
        let error = if q.method == "files.thumb" && error == "none" { "no_thumb" } else { error };
        reply(json!({ "id": q.id, "error": { "code": error } }));
        return true;
    }
    let value = match kind {
        "files.data" if q.method == "files.stream" || q.method == "files.stream:preview" => {
            let preview = q.method == "files.stream:preview";
            let size = body["size"].as_i64().unwrap_or(0);
            let name = Path::new(&q.path).file_name().unwrap_or_default().to_string_lossy().to_string();
            let owner = API.with(|a| a.borrow().apps.get(&q.connection).map(|w| w.id.clone())).unwrap_or_default();
            let url = crate::api_stream::url(peer_id, &q.path, &name, if preview { 0 } else { size }, &owner, preview);
            if url.is_empty() {
                reply(json!({ "id": q.id, "error": { "code": "failed" } }));
                return true;
            }
            if preview {
                json!({ "url": url, "size": 0, "quality": "preview", "seekable": false })
            } else {
                json!({ "url": url, "size": size, "quality": "original" })
            }
        }
        "files.data" => json!({ "path": body["path"], "offset": body["offset"], "size": body["size"], "data": body["data"] }),
        "media.page" => {
            // (a folder-limited app sees only what is in its folders, and may ask for only those pictures)
            let who = API.with(|a| a.borrow().apps.get(&q.connection).cloned()).unwrap_or_default();
            let folders = limits_of(s, &who).1;
            let items: Vec<Value> = body["items"].as_array().cloned().unwrap_or_default();
            if folders.is_empty() {
                json!({ "offset": body["offset"], "total": body["total"], "items": items })
            } else {
                let kept: Vec<Value> = items.into_iter().filter(|i| inside(i["path"].as_str().unwrap_or_default(), &folders)).collect();
                API.with(|a| {
                    let mut a = a.borrow_mut();
                    for i in &kept {
                        a.shown.insert((q.connection, peer_id.to_string(), q.path.clone(), i["id"].as_i64().unwrap_or(-1)));
                    }
                });
                json!({ "offset": body["offset"], "total": body["total"], "items": kept })
            }
        }
        "media.picture" => {
            if body["jpeg"].as_str().unwrap_or_default().is_empty() {
                reply(json!({ "id": q.id, "error": { "code": "no_thumb" } }));
                return true;
            }
            json!({ "id": body["id"], "image": body["jpeg"] })
        }
        "files.listing" => {
            let all = body["entries"].as_array().cloned().unwrap_or_default();
            let total = all.len();
            let page: Vec<Value> = all.into_iter().skip(q.offset).take(if q.limit == 0 { usize::MAX } else { q.limit }).collect();
            json!({ "path": body["path"], "root": body["root"], "entries": page, "offset": q.offset, "total": total })
        }
        "files.thumb" => {
            if body["jpeg"].as_str().unwrap_or_default().is_empty() {
                reply(json!({ "id": q.id, "error": { "code": "no_thumb" } }));
                return true;
            }
            json!({ "path": body["path"], "image": body["jpeg"] })
        }
        "files.found" => json!({ "path": body["path"], "query": body["query"], "entries": body["entries"], "offset": body["offset"],
                                 "total": body["total"], "done": body["done"], "cut": body["cut"] }),
        _ => json!({ "changed": body["path"] }),
    };
    reply(json!({ "id": q.id, "result": value }));
    true
}

/// Asks unanswered for 20 seconds (a device gone, or one too old to say req) end in "timeout".
pub(super) fn tick() {
    super::app_relay::tick();
    super::serve_files::forward_tick();
    let now = now_ms();
    // (a copy across its sending device never spoke of in 20 s, or went quiet a minute while sending: failed)
    let quiet: Vec<String> = API.with(|a| {
        a.borrow().across.iter().filter(|c| now - c.heard >= if c.started { 60_000 } else { 20_000 }).map(|c| c.transfer.clone()).collect()
    });
    for t in quiet {
        across_told(&t, "failed", 0, 0, "timeout");
        API.with(|a| a.borrow_mut().across.retain(|c| c.transfer != t));
    }
    let gone: Vec<Ask> = API.with(|a| {
        let mut a = a.borrow_mut();
        let keys: Vec<i64> = a.asks.iter().filter(|(_, q)| now - q.at >= 20_000 && !q.method.starts_with("files.get:")).map(|(k, _)| *k).collect();
        keys.into_iter().filter_map(|k| a.asks.remove(&k)).collect()
    });
    for mut q in gone {
        match q.waiter.take() {
            Some(w) => {
                let _ = w.send(None);
            }
            None => api_server::reply(q.connection, json!({ "id": q.id, "error": { "code": "timeout" } }).to_string()),
        }
    }
}

/// A piece of a streamed file, asked of the device for api_stream.rs (its answer, or None, sent back to it).
pub(super) fn stream_read(s: &State, device: String, path: String, offset: i64, length: i64, reply: tokio::sync::oneshot::Sender<Option<Vec<u8>>>) {
    if !s.peers.peek().iter().any(|p| p.id == device && p.paired && p.online) {
        let _ = reply.send(None);
        return;
    }
    let req = API.with(|a| {
        let mut a = a.borrow_mut();
        a.next_req += 1;
        let req = a.next_req;
        a.asks.insert(req, Ask { waiter: Some(reply), connection: 0, id: Value::Null, peer: device.clone(), method: "stream".into(), path: path.clone(), at: now_ms(), offset: 0, limit: 0, size: 0 });
        req
    });
    core_link::send_app_message(device, "files.read", json!({ "path": path, "offset": offset, "length": length, "req": req }));
}

/// A piece of a streamed preview, asked of the device for api_stream.rs (its bytes, empty at its end, or None).
pub(super) fn preview_read(s: &State, device: String, path: String, sid: String, start_ms: i64, reply: tokio::sync::oneshot::Sender<Option<Vec<u8>>>) {
    if !s.peers.peek().iter().any(|p| p.id == device && p.paired && p.online) {
        let _ = reply.send(None);
        return;
    }
    let req = API.with(|a| {
        let mut a = a.borrow_mut();
        a.next_req += 1;
        let req = a.next_req;
        a.asks.insert(req, Ask { waiter: Some(reply), connection: 0, id: Value::Null, peer: device.clone(), method: "preview".into(), path: path.clone(), at: now_ms(), offset: 0, limit: 0, size: 0 });
        req
    });
    core_link::send_app_message(device, "files.preview_read", json!({ "path": path, "sid": sid, "start_ms": start_ms, "req": req }));
}

/// Whether an offer's items (their top names) are all what an app's files.get asked of that device.
pub(super) fn pulled(peer_id: &str, tops: &[String]) -> bool {
    API.with(|a| a.borrow().pulls.iter().any(|p| p.peer == peer_id && !tops.is_empty() && tops.iter().all(|t| p.names.contains(t))))
}

/// Files that came: a files.get's go on to its folder (a name taken there gets " (2)" …), told as "files.got".
/// True if they were one's.
pub(super) fn take_pulled(s: &State, peer_id: &str, transfer_id: &str, files: &[String]) -> bool {
    let base = PathBuf::from(s.me.peek().download_dir);
    let rel_of = |f: &str| -> PathBuf {
        let p = Path::new(f);
        p.strip_prefix(&base).map(Path::to_path_buf).unwrap_or_else(|_| PathBuf::from(p.file_name().unwrap_or_default()))
    };
    let top_of = |rel: &Path| rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
    let pull = API.with(|a| {
        let mut a = a.borrow_mut();
        let i = a.pulls.iter().position(|p| p.peer == peer_id && p.transfer == transfer_id).or_else(|| {
            // (a device that didn't take the id: by the names it sent)
            a.pulls.iter().position(|p| p.peer == peer_id && files.iter().any(|f| p.names.contains(&top_of(&rel_of(f)))))
        })?;
        Some(a.pulls.remove(i))
    });
    let Some(pull) = pull else { return false };
    let mut tops: HashMap<String, String> = HashMap::new(); // as they came: as they are in dest
    let mut placed = BTreeSet::new();
    for f in files {
        let rel = rel_of(f);
        let top = top_of(&rel);
        let folder = rel.components().count() > 1;
        let to = tops
            .entry(top.clone())
            .or_insert_with(|| {
                let (stem, ext) = match top.rfind('.') {
                    Some(d) if d > 0 && !folder => (top[..d].to_string(), top[d..].to_string()),
                    _ => (top.clone(), String::new()),
                };
                let mut name = top.clone();
                let mut n = 2;
                while pull.dest.join(&name).exists() {
                    name = format!("{stem} ({n}){ext}");
                    n += 1;
                }
                name
            })
            .clone();
        let mut target = pull.dest.join(&to);
        for part in rel.components().skip(1) {
            target.push(part.as_os_str());
        }
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::rename(f, &target).is_err() && std::fs::copy(f, &target).is_ok() {
            let _ = std::fs::remove_file(f);
        }
        // (where it is: in dest, or still where it came if it couldn't go there)
        placed.insert(if target.exists() { pull.dest.join(&to) } else { base.join(&top) }.display().to_string());
        // (a folder's emptied folders here go)
        let mut up = Path::new(f).parent().map(Path::to_path_buf);
        while let Some(d) = up.filter(|d| *d != base && d.starts_with(&base)) {
            if std::fs::remove_dir(&d).is_err() {
                break;
            }
            up = d.parent().map(Path::to_path_buf);
        }
    }
    api_server::reply(pull.connection, json!({ "event": "files.got", "transfer_id": pull.transfer, "device_id": peer_id, "paths": placed }).to_string());
    true
}

/// An app's entry changed in Settings: kept.
fn change_app(id: &str, change: impl FnOnce(&mut ApiAppEntry)) {
    with(|s| {
        let mut list = s.api_apps.peek();
        let Some(e) = list.iter_mut().find(|e| e.id == id) else { return };
        change(e);
        s.api_apps.set(list);
        save_apps(s);
    })
}

/// "az önce", "5 dk önce", "3 sa önce", "12 gün önce".
fn ago(at: i64) -> String {
    let secs = ((now_ms() - at) / 1000).max(0);
    if secs < 60 {
        tr("az önce")
    } else if secs < 3600 {
        trs("{} dk önce", &[&(secs / 60).to_string()])
    } else if secs < 86400 {
        trs("{} sa önce", &[&(secs / 3600).to_string()])
    } else {
        trs("{} gün önce", &[&(secs / 86400).to_string()])
    }
}

/// A method in the user's words (Settings' activity list).
fn method_text(method: &str) -> String {
    tr(match method {
        "devices" => "Cihazları gördü",
        "send" => "Dosya gönderdi",
        "cancel" => "Bir aktarımı durdurdu",
        "clip" => "Yapıştırılacaklara baktı",
        "paste" => "Konrul'dan yapıştırdı",
        "files.list" => "Bir klasöre baktı",
        "files.search" => "Dosya aradı",
        "files.thumb" | "media.thumb" => "Bir resmin küçüğünü aldı",
        "files.get" => "Dosya aldı",
        "files.read" => "Bir dosyayı okudu",
        "files.stream" => "Bir dosyayı oynattı",
        "files.mkdir" => "Klasör oluşturdu",
        "files.rename" => "Bir dosyanın adını değiştirdi",
        "files.delete" => "Dosya sildi",
        "files.copy" => "Dosya kopyaladı",
        "files.move" => "Dosya taşıdı",
        "files.upload" => "Dosya yükledi",
        "media.list" => "Fotoğraflara ya da müziklere baktı",
        _ => method,
    })
}

impl App {
    pub fn api_apps(&self) -> Vec<ApiAppEntry> {
        with(|s| s.api_apps.value())
    }

    /// What a scope lets an app do (Settings, the question).
    pub fn api_scope_text(&self, scope: &str) -> String {
        scope_text(scope)
    }

    /// An app allowed for a while: how long it has left ("" if for good).
    pub fn api_app_left(&self, id: &str) -> String {
        let until = with(|s| s.api_apps.peek().into_iter().find(|e| e.id == id).map(|e| e.until).unwrap_or(0));
        if until == 0 || until <= now_ms() {
            return String::new();
        }
        let days = ((until - now_ms()) + 24 * 3600 * 1000 - 1) / (24 * 3600 * 1000);
        trs("{} gün daha izinli, sonra yeniden sorulur", &[&days.to_string()])
    }

    /// When an app last used one of its scopes, in words ("" if never).
    pub fn api_scope_used(&self, id: &str, scope: &str) -> String {
        let at = with(|s| {
            s.api_apps.peek().into_iter().find(|e| e.id == id).and_then(|e| e.wanted.iter().position(|w| w == scope).and_then(|i| e.used.get(i).copied())).unwrap_or(0)
        });
        if at == 0 { String::new() } else { trs("Son kullanım: {}", &[&ago(at)]) }
    }

    /// What an app did lately, newest first: one line each (when, what, which device, which file).
    pub fn api_app_activity(&self, id: &str) -> Vec<String> {
        with(|s| {
            load_activity(s);
            let rows: Vec<(i64, String, String, String)> = API.with(|a| a.borrow().activity.get(id).map(|r| r.iter().cloned().collect()).unwrap_or_default());
            rows.into_iter()
                .map(|(at, method, device, path)| {
                    let mut line = format!("{} · {}", ago(at), method_text(&method));
                    if !device.is_empty() {
                        let name = s.peers.peek().into_iter().find(|p| p.id == device).map(|p| s.peer_name_of(&p.id, &p.name)).unwrap_or(device);
                        line += &format!(" · {name}");
                    }
                    if !path.is_empty() {
                        line += &format!(" · {path}");
                    }
                    line
                })
                .collect()
        })
    }

    /// Settings' limits: let an app reach a device or not (none ticked: all of them).
    pub fn set_api_app_device(&self, id: &str, device: &str, on: bool) {
        change_app(id, |e| {
            e.devices.retain(|d| d != device);
            if on {
                e.devices.push(device.to_string());
            }
        });
    }

    /// Settings' limits: a folder an app's files may come from (none: all), added or taken away.
    pub fn add_api_app_folder(&self, id: &str, folder: &str) {
        let folder = folder.trim().trim_end_matches(['/', '\\']).to_string();
        if folder.is_empty() || !(folder.starts_with('/') || folder.chars().nth(1) == Some(':')) {
            return;
        }
        change_app(id, |e| {
            if !e.folders.contains(&folder) {
                e.folders.push(folder.clone());
            }
        });
    }
    pub fn remove_api_app_folder(&self, id: &str, folder: &str) {
        change_app(id, |e| e.folders.retain(|f| f != folder));
    }

    /// Settings' switch for one thing an app uses: on allows it for good, off takes it away (not asked again).
    pub fn set_api_app_scope(&self, id: &str, scope: &str, on: bool) {
        with(|s| {
            let mut list = s.api_apps.peek();
            let Some(e) = list.iter_mut().find(|e| e.id == id) else { return };
            if on {
                if !e.scopes.iter().any(|x| x == scope) {
                    e.scopes.push(scope.to_string());
                }
                e.off.retain(|o| o != scope);
                e.denied = false;
            } else {
                e.scopes.retain(|x| x != scope);
                if !e.off.iter().any(|x| x == scope) {
                    e.off.push(scope.to_string());
                }
            }
            s.api_apps.set(list);
            save_apps(s);
            tell_access(s, id, !on);
        })
    }

    pub fn forget_api_app(&self, id: &str) {
        with(|s| {
            let mut list = s.api_apps.peek();
            list.retain(|e| e.id != id);
            s.api_apps.set(list);
            save_apps(s);
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scopes() {
        assert_eq!(super::scope_of("hello"), "");
        assert_eq!(super::scope_of("files.list"), "files");
        assert_eq!(super::scope_of("media.list"), "files");
        assert_eq!(super::scope_of("send"), "basic");
        assert_eq!(super::scope_of("files.delete"), "files.write");
        assert_eq!(super::scope_of("files.read"), "files");
    }
}

// ---- Android: plyGround's apps through AirLinkApi (on the main thread) -------------------------------------------

/// Why `device` (empty: the fling target) can't take files now, or "".
pub fn check(device: &str) -> String {
    with(|s| target(s, device).err().unwrap_or_default().to_string())
}

/// An app's send: "error:<why>", else "<transfer id>\n<the note to show for a fling>".
pub fn send(device: &str, paths: &[String], from_fling: bool) -> String {
    with(|s| match send_files(s, device, paths) {
        Err(why) => format!("error:{why}"),
        Ok(transfer) => {
            let mut note = String::new();
            if from_fling {
                let to = target(s, device).unwrap_or_default();
                let name = s.peers.peek().iter().find(|p| p.id == to).map(|p| s.peer_name_of(&p.id, &p.name)).unwrap_or_default();
                note = trs("{} dosya {} cihazına fırlatıldı", &[&paths.len().to_string(), &name]);
                s.notice(note.clone());
            }
            format!("{transfer}\n{note}")
        }
    })
}

pub fn cancel(transfer: &str) {
    if let Some(node) = core_link::try_node() {
        node.cancel_transfer(transfer);
    }
}
