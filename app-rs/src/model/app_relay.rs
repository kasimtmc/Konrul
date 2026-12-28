//! Messages between plyGround's apps on paired devices (API 6's apps.*): an app hands Konrul a JSON body for an app
//! of the same name or another of plyGround's on a paired device; that device's Konrul gives it to that app's
//! connections as an `apps.message` event, opening the app first if asked to. Konrul knows nothing of what the
//! bodies say. Only plyGround's own apps may send and receive them.
//!
//! Between devices: "apps.relay" {req, from, app, body, open} → "apps.relayed" {req, result}; "apps.has" {req, app}
//! → "apps.had" {req, installed, running}.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use super::state::{now_ms, State};
use crate::{api_server, core_link};

/// The largest body (its JSON text).
const MAX_BODY: usize = 64 * 1024;
/// How long a message waits for its app to connect after Konrul opened it.
const HOLD_MS: i64 = 15_000;
/// How long a device has to answer.
const ANSWER_MS: i64 = 20_000;

struct Asked {
    connection: u64,
    id: Value,
    peer: String,
    at: i64,
}

struct Held {
    app: String,
    line: String,
    until: i64,
}

#[derive(Default)]
struct Relay {
    asked: HashMap<i64, Asked>,
    next: i64,
    held: Vec<Held>,
    /// Where each app's program was last seen (its connection's id: a path, or a Flatpak id), to open it.
    seen: HashMap<String, String>,
    seen_loaded: bool,
}

thread_local! {
    static RELAY: RefCell<Relay> = RefCell::new(Relay::default());
}

/// A plyGround app's short name ("tini", "sergi", "raf"): what apps.* calls it. "" if not one of plyGround's.
pub(super) fn app_name(who: &api_server::ApiApp) -> String {
    if !who.plyground {
        return String::new();
    }
    let id = who.id.to_lowercase();
    if let Some(rest) = id.strip_prefix("com.plyg.") {
        return short(rest);
    }
    short(id.rsplit(['/', '\\']).next().unwrap_or(&id))
}

/// "plyground-tini", "tini-0711691057901d8b", "tini.exe", "tını" → "tini".
fn short(name: &str) -> String {
    let mut n = name.to_lowercase();
    if let Some(s) = n.strip_suffix(".exe") {
        n = s.to_string();
    }
    if let Some((stem, hash)) = n.rsplit_once('-') {
        if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            n = stem.to_string();
        }
    }
    if let Some(rest) = n.strip_prefix("plyground-") {
        n = rest.to_string();
    }
    n.replace('ı', "i")
}

/// A name another device may ask for: plyGround's apps' short names only (letters and digits).
fn valid_app(app: &str) -> bool {
    !app.is_empty() && app.len() <= 40 && app.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn seen_path(s: &State) -> Option<PathBuf> {
    s.setting_path("apps-seen.json")
}

fn load_seen(s: &State) {
    RELAY.with(|r| {
        let mut r = r.borrow_mut();
        if r.seen_loaded {
            return;
        }
        r.seen_loaded = true;
        let text = seen_path(s).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&text) {
            for (k, v) in m {
                if let Some(v) = v.as_str() {
                    r.seen.insert(k, v.to_string());
                }
            }
        }
    });
}

/// A plyGround app's connection asked something: where its program is is kept (to open it later), and messages
/// held for it go to it now.
pub(super) fn app_seen(s: &State, connection: u64, who: &api_server::ApiApp) {
    let name = app_name(who);
    if name.is_empty() {
        return;
    }
    load_seen(s);
    let changed = RELAY.with(|r| {
        let mut r = r.borrow_mut();
        let changed = r.seen.get(&name) != Some(&who.id) && !who.id.is_empty();
        if changed {
            r.seen.insert(name.clone(), who.id.clone());
        }
        changed
    });
    if changed {
        let map: serde_json::Map<String, Value> = RELAY.with(|r| r.borrow().seen.iter().map(|(k, v)| (k.clone(), Value::from(v.clone()))).collect());
        if let Some(p) = seen_path(s) {
            let _ = std::fs::write(p, serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_default() + "\n");
        }
    }
    let now = now_ms();
    let lines: Vec<String> = RELAY.with(|r| {
        let mut r = r.borrow_mut();
        let (mine, rest): (Vec<Held>, Vec<Held>) = std::mem::take(&mut r.held).into_iter().partition(|h| h.app == name && h.until > now);
        r.held = rest;
        mine.into_iter().map(|h| h.line).collect()
    });
    if !lines.is_empty() {
        log(&format!("konrul: {} held apps.message(s) for {name} given to its new connection", lines.len()));
    }
    for line in lines {
        api_server::reply(connection, line);
    }
}

/// apps.send / apps.has from one of plyGround's apps on this device.
pub(super) fn request(s: &State, connection: u64, id: Value, who: &api_server::ApiApp, method: &str, params: &Value) {
    let error = |code: &str| api_server::reply(connection, json!({ "id": id, "error": { "code": code } }).to_string());
    let from = app_name(who);
    if from.is_empty() {
        return error("not_allowed");
    }
    let peer = params["device"].as_str().unwrap_or_default().to_string();
    // (this device: its own id, or none given — an app of this device's, Raf on the phone handing Sergi a file)
    let here = peer.is_empty() || peer == s.me.peek().id;
    if !here {
        match s.peers.peek().into_iter().find(|p| p.id == peer && p.paired) {
            None => return error("not_paired"),
            Some(p) if !p.online => return error("device_offline"),
            _ => {}
        }
    }
    let app = short(params["app"].as_str().unwrap_or_default());
    if !valid_app(&app) {
        return error("bad_request");
    }
    let mut body = match method {
        "apps.send" => {
            let message = params.get("body").cloned().unwrap_or(Value::Null);
            if message.is_null() {
                return error("bad_request");
            }
            if message.to_string().len() > MAX_BODY {
                return error("too_big");
            }
            json!({ "from": from, "app": app, "body": message, "open": params["open"].as_bool().unwrap_or(false) })
        }
        "apps.has" => json!({ "app": app }),
        _ => return error("unknown_method"),
    };
    if here {
        if method == "apps.has" {
            let (installed, running) = has(s, &app);
            let line = json!({ "id": id, "result": { "installed": installed, "running": running } });
            return api_server::reply(connection, line.to_string());
        }
        let me = s.me.peek().id;
        return deliver(s, &me, &body, &|result: &str| {
            let line = match result {
                "ok" => json!({ "id": id, "result": {} }),
                code => json!({ "id": id, "error": { "code": code } }),
            };
            api_server::reply(connection, line.to_string());
        });
    }
    let req = RELAY.with(|r| {
        let mut r = r.borrow_mut();
        r.next += 1;
        let req = r.next;
        r.asked.insert(req, Asked { connection, id: id.clone(), peer: peer.clone(), at: now_ms() });
        req
    });
    body["req"] = req.into();
    core_link::send_app_message(peer, if method == "apps.send" { "apps.relay" } else { "apps.has" }, body);
}

/// Another device's apps.* message (its question, or its answer to ours).
pub(super) fn handle(s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    match kind {
        "apps.relay" => relay_in(s, peer_id, body),
        "apps.has" => {
            let (installed, running) = has(s, &short(body["app"].as_str().unwrap_or_default()));
            core_link::send_app_message(peer_id.to_string(), "apps.had", json!({ "req": body["req"], "installed": installed, "running": running }));
        }
        "apps.relayed" | "apps.had" => {
            let asked = body["req"].as_i64().and_then(|req| {
                RELAY.with(|r| {
                    let mut r = r.borrow_mut();
                    r.asked.get(&req).is_some_and(|a| a.peer == peer_id).then(|| r.asked.remove(&req)).flatten()
                })
            });
            let Some(a) = asked else { return true };
            let line = if kind == "apps.had" {
                json!({ "id": a.id, "result": { "installed": body["installed"].as_bool().unwrap_or(false), "running": body["running"].as_bool().unwrap_or(false) } })
            } else {
                match body["result"].as_str().unwrap_or("failed") {
                    "ok" => json!({ "id": a.id, "result": {} }),
                    code => json!({ "id": a.id, "error": { "code": code } }),
                }
            };
            api_server::reply(a.connection, line.to_string());
        }
        _ => return false,
    }
    true
}

/// plyGround's app `app` on this device: (installed, running).
fn has(s: &State, app: &str) -> (bool, bool) {
    if !valid_app(app) {
        return (false, false);
    }
    let running = !connections(app).is_empty();
    (running || installed(s, app), running)
}

/// Another device's message for an app of this device's.
fn relay_in(s: &State, peer_id: &str, body: &Value) {
    deliver(s, peer_id, body, &|result: &str| {
        core_link::send_app_message(peer_id.to_string(), "apps.relayed", json!({ "req": body["req"], "result": result }))
    });
}

/// A message for an app of this device's (from `peer_id`: another device, or this one): to its connections, else
/// (asked to open it) opened and held for it; `answer` gets "ok" or the error's code.
fn deliver(s: &State, peer_id: &str, body: &Value, answer: &dyn Fn(&str)) {
    let app = short(body["app"].as_str().unwrap_or_default());
    let from = short(body["from"].as_str().unwrap_or_default());
    if !valid_app(&app) || !valid_app(&from) {
        return answer("bad_request");
    }
    // (when a message came, in logcat: how long a wake took to start)
    #[cfg(target_os = "android")]
    crate::android::bridge::log(&format!("konrul: apps.relay for {app} from {from}, open {}", body["open"].as_bool().unwrap_or(false)));
    let message = body.get("body").cloned().unwrap_or(Value::Null);
    if message.to_string().len() > MAX_BODY {
        return answer("too_big");
    }
    let line = json!({ "event": "apps.message", "device": peer_id, "app": from, "body": message }).to_string();
    let to = connections(&app);
    // (Android: asked to open it, its service started with the message even while it runs — an app in the background
    // can't start its own foreground service, and without one Android mutes its sound)
    #[cfg(target_os = "android")]
    if body["open"].as_bool().unwrap_or(false) && installed(s, &app) {
        match open(s, &app, peer_id, &from, &message).as_str() {
            "service" => {
                log(&format!("konrul: apps.message for {app} from {from} on {}: started its service with it", short_id(peer_id)));
                return answer("ok");
            }
            "broadcast" => {
                // (a running app's receiver gets it; one that isn't running may never be started by the broadcast — a
                // phone like Xiaomi's won't — so it is held for the app's first connection too: opened by the user
                // or the sending app, it gets it then)
                if to.is_empty() {
                    log(&format!("konrul: apps.message for {app} from {from} on {}: broadcast, not connected: held 15 s too", short_id(peer_id)));
                    RELAY.with(|r| r.borrow_mut().held.push(Held { app, line, until: now_ms() + HOLD_MS }));
                } else {
                    log(&format!("konrul: apps.message for {app} from {from} on {}: broadcast to the running app", short_id(peer_id)));
                }
                return answer("ok");
            }
            _ => {}
        }
    }
    if !to.is_empty() {
        log(&format!("konrul: apps.message for {app} from {from} on {}: to {} connection(s)", short_id(peer_id), to.len()));
        for c in to {
            api_server::reply(c, line.clone());
        }
        return answer("ok");
    }
    if !installed(s, &app) {
        return answer("app_missing");
    }
    if !body["open"].as_bool().unwrap_or(false) {
        return answer("not_running");
    }
    if open(s, &app, peer_id, &from, &message).is_empty() {
        return answer("app_missing");
    }
    log(&format!("konrul: apps.message for {app} from {from} on {}: not connected, opened it and held the message 15 s", short_id(peer_id)));
    RELAY.with(|r| r.borrow_mut().held.push(Held { app, line, until: now_ms() + HOLD_MS }));
    answer("ok")
}

fn short_id(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// A line in the log (Android's logcat, a computer's stderr).
fn log(line: &str) {
    #[cfg(target_os = "android")]
    crate::android::bridge::log(line);
    #[cfg(not(target_os = "android"))]
    eprintln!("{line}");
}

/// The connections of plyGround's app `app` on this device that are there now.
fn connections(app: &str) -> Vec<u64> {
    super::api::app_connections()
        .into_iter()
        .filter(|(c, who)| app_name(who) == app && (*c & api_server::VIRTUAL == 0 || api_server::virtual_alive(*c)))
        .map(|(c, _)| c)
        .collect()
}

/// plyGround's app `app` is on this device.
fn installed(s: &State, app: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        let _ = s;
        return crate::android::bridge::call_bool("MainActivity", "plygroundAppInstalled", &[crate::android::bridge::Arg::Str(app)]);
    }
    #[allow(unreachable_code)]
    program(s, app).is_some()
}

/// How to start plyGround's app `app` on this computer: where it was last seen, else on PATH.
#[cfg(not(target_os = "android"))]
fn program(s: &State, app: &str) -> Option<std::process::Command> {
    load_seen(s);
    if let Some(id) = RELAY.with(|r| r.borrow().seen.get(app).cloned()) {
        if id.starts_with("com.plyg.") {
            let mut c = std::process::Command::new("flatpak");
            c.args(["run", &id]);
            return Some(c);
        }
        if std::path::Path::new(&id).is_file() {
            return Some(std::process::Command::new(id));
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in [app.to_string(), format!("plyground-{app}")] {
            #[cfg(windows)]
            let name = format!("{name}.exe");
            let p = dir.join(&name);
            if p.is_file() {
                return Some(std::process::Command::new(p));
            }
        }
    }
    None
}

#[cfg(target_os = "android")]
fn program(_s: &State, _app: &str) -> Option<()> {
    None
}

/// Starts plyGround's app `app` (on Android: a broadcast to it carrying the message, which starts its process).
#[cfg(target_os = "android")]
/// How it went: "service", "broadcast", or "" (not installed).
fn open(_s: &State, app: &str, peer_id: &str, from: &str, message: &Value) -> String {
    use crate::android::bridge::{call_string, Arg};
    call_string("MainActivity", "sendAppMessage", &[Arg::Str(app), Arg::Str(peer_id), Arg::Str(from), Arg::Str(&message.to_string())])
        .unwrap_or_default()
}

#[cfg(not(target_os = "android"))]
/// "program" when started, "" when it couldn't be.
fn open(s: &State, app: &str, _peer_id: &str, _from: &str, _message: &Value) -> String {
    let Some(mut command) = program(s, app) else { return String::new() };
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if command.spawn().is_ok() { "program".into() } else { String::new() }
}

/// Unanswered questions end in "timeout"; held messages nobody came for go.
pub(super) fn tick() {
    let now = now_ms();
    // A held message goes to its app's connection once there is one, an older one included: an app that runs as a
    // single instance hands the program Konrul started over to the one already running, which never asks again.
    let given: Vec<(Vec<u64>, String, String)> = RELAY.with(|r| {
        let mut r = r.borrow_mut();
        let mut given = Vec::new();
        r.held.retain(|h| {
            let to = connections(&h.app);
            if to.is_empty() {
                return true;
            }
            given.push((to, h.line.clone(), h.app.clone()));
            false
        });
        given
    });
    for (to, line, app) in given {
        log(&format!("konrul: a held apps.message for {app} given to {} connection(s)", to.len()));
        for c in to {
            api_server::reply(c, line.clone());
        }
    }
    let gone: Vec<Asked> = RELAY.with(|r| {
        let mut r = r.borrow_mut();
        r.held.retain(|h| h.until > now);
        let keys: Vec<i64> = r.asked.iter().filter(|(_, a)| now - a.at >= ANSWER_MS).map(|(k, _)| *k).collect();
        keys.into_iter().filter_map(|k| r.asked.remove(&k)).collect()
    });
    for a in gone {
        api_server::reply(a.connection, json!({ "id": a.id, "error": { "code": "timeout" } }).to_string());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names() {
        assert_eq!(super::short("plyground-tini"), "tini");
        assert_eq!(super::short("tini-0711691057901d8b"), "tini");
        assert_eq!(super::short("Tını"), "tini");
        assert_eq!(super::short("raf.exe"), "raf");
        assert!(!super::valid_app("../x"));
    }
}
