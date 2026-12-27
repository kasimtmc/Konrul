//! This computer driven by a paired phone (its touchpad, presenter or gamepad screen): the phone asks with
//! remote.start; a trusted one may at once, another is asked about here (RemoteRequestDialog). Its input is played by
//! airlink-remote as it arrives (core_link's event pump); what reaches here is what the app decides on.
//! The game played here (airlink_remote::game: Steam's, its name and cover colours) is told to their gamepads
//! (`gamepad.theme`) as it changes, looked at every 10 seconds while one may drive this computer. Its microphone
//! is its gamepad's here (virtual_mic.rs).

use super::state::State;
use super::types::DesktopRequest;
use super::App;
use crate::core_link;
use crate::i18n::{tr, trs};

fn fill_name(text: &str, name: &str) -> String {
    trs(text, &[name])
}
use kompoz::prelude::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashSet;

thread_local! {
    static ASK: MutableState<Option<DesktopRequest>> = mutable_state_of(None);
    /// The phones let drive this computer (this run), and those already told their gamepad failed.
    static ALLOWED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static FAILED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    /// The game told last (`gamepad.theme`'s body; empty: not looked at yet), and whether it is being looked at.
    static GAME: RefCell<String> = const { RefCell::new(String::new()) };
    static GAME_TICKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Looks at the game played here (off the UI thread: /proc and Steam's files), then again in 10 s while a phone may
/// drive this computer.
pub(super) fn game_tick() {
    if ALLOWED.with(|a| a.borrow().is_empty()) {
        GAME_TICKING.with(|t| t.set(false));
        GAME.with(|g| g.borrow_mut().clear());
        return;
    }
    let ops = core_link::ops();
    core_link::spawn(async move {
        let now = tokio::task::spawn_blocking(|| airlink_remote::game::current().to_string()).await.unwrap_or_default();
        let _ = ops.send(core_link::OpResult::GameNow(now));
    });
}

/// The game played here, looked at: told to the phones if it changed.
pub(super) fn game_now(now: String) {
    if !now.is_empty() && GAME.with(|g| *g.borrow() != now) {
        GAME.with(|g| *g.borrow_mut() = now.clone());
        let body: Value = serde_json::from_str(&now).unwrap_or_else(|_| json!({ "app": 0 }));
        for peer in ALLOWED.with(|a| a.borrow().iter().cloned().collect::<Vec<_>>()) {
            core_link::send_app_message(peer, "gamepad.theme", body.clone());
        }
    }
    core_link::op_in(10_000, core_link::OpResult::GameTick);
}

fn allow(peer_id: &str) {
    ALLOWED.with(|a| a.borrow_mut().insert(peer_id.to_string()));
    FAILED.with(|f| f.borrow_mut().remove(peer_id));
    airlink_remote::allow(peer_id, true); // (its input then plays as it arrives)
    crate::virtual_mic::listen(peer_id); // (its microphone as its gamepad's)
    let gamepad = airlink_remote::available()["gamepad"].as_str().unwrap_or_default().to_string();
    core_link::send_app_message(peer_id.to_string(), "remote.started", json!({ "gamepad": gamepad }));
    // (the game played here: told to it now if known, else once looked at)
    let known = GAME.with(|g| g.borrow().clone());
    if let Ok(body) = serde_json::from_str::<Value>(&known) {
        core_link::send_app_message(peer_id.to_string(), "gamepad.theme", body);
    }
    if !GAME_TICKING.with(|t| t.replace(true)) {
        game_tick();
    }
}

fn decides_here(kind: &str) -> bool {
    kind.starts_with("remote.") && !matches!(kind, "remote.started" | "remote.stopped" | "remote.error")
        || kind.starts_with("gamepad.") && !matches!(kind, "gamepad.rumble" | "gamepad.light" | "gamepad.mute_light" | "gamepad.theme")
}

pub(super) fn handle(s: &State, peer_id: &str, told_name: &str, kind: &str, body: &Value) -> bool {
    if cfg!(target_os = "android") || !decides_here(kind) {
        return false;
    }
    if kind == "remote.start" {
        let trusted = s.peers.peek().iter().any(|p| p.id == peer_id && p.auto_accept);
        if trusted || ALLOWED.with(|a| a.borrow().contains(peer_id)) {
            allow(peer_id);
        } else {
            let peer_name = s.peer_name_of(peer_id, told_name);
            super::notify::desktop(fill_name("{} bu bilgisayarı kumanda olarak kullanmak istiyor", &peer_name), tr("Konrul'da onaylayın"));
            ASK.with(|a| a.set(Some(DesktopRequest { peer_id: peer_id.to_string(), peer_name, options: String::new() })));
        }
        return true;
    }
    if !ALLOWED.with(|a| a.borrow().contains(peer_id)) {
        return true;
    }
    if kind == "remote.stop" {
        ALLOWED.with(|a| a.borrow_mut().remove(peer_id));
        airlink_remote::allow(peer_id, false);
        crate::virtual_mic::stop_listening(peer_id);
    }
    // (input that could not play as it arrived: tried again, and the phone told why once)
    if let Err(error) = airlink_remote::message(peer_id, kind, &body.to_string()) {
        if FAILED.with(|f| f.borrow_mut().insert(peer_id.to_string())) {
            core_link::send_app_message(peer_id.to_string(), "remote.error", json!({ "error": error }));
        }
    }
    true
}

/// Phones gone offline: their virtual devices go too.
pub(super) fn drop_gone(s: &State) {
    let peers = s.peers.peek();
    ALLOWED.with(|a| {
        a.borrow_mut().retain(|id| {
            let online = peers.iter().any(|p| &p.id == id && p.online);
            if !online {
                let _ = airlink_remote::message(id, "remote.stop", "{}");
                airlink_remote::allow(id, false);
                crate::virtual_mic::stop_listening(id);
            }
            online
        })
    });
}

impl App {
    /// A phone (not trusted) asking to drive this computer.
    pub fn remote_request(&self) -> Option<DesktopRequest> {
        ASK.with(|a| a.value())
    }
    pub fn answer_remote(&self, allowed: bool) {
        let Some(ask) = ASK.with(|a| a.peek()) else { return };
        ASK.with(|a| a.set(None));
        if allowed {
            allow(&ask.peer_id);
        } else {
            core_link::send_app_message(ask.peer_id, "remote.stopped", json!({ "reason": "declined" }));
        }
    }
}
