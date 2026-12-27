//! A paired phone's call: ringing, and the one in progress (the C++ app's handleAppMessage: call.ringing,
//! call.status, call.state; App::answerCall, rejectCall, dismissCall, callControl).
//! Its audio on this computer (call_audio.rs; the C++ app's startCallAudio, callAudioOnAnswer, call.audio_share),
//! and the phone's player heard here through Bluetooth (player.audio, setPlayerBluetoothPhone).

use super::phone::str_of;
use super::types::{ActiveCall, IncomingCall};
use super::App;
use crate::core_link;
use kompoz::prelude::*;
use serde_json::{json, Value};
use std::cell::RefCell;

struct Calls {
    incoming: MutableState<Option<IncomingCall>>,
    active: MutableState<Option<ActiveCall>>,
    audio: RefCell<Audio>,
    /// The phone whose call's audio is here ("": none).
    audio_peer: MutableState<String>,
    audio_message: MutableState<String>,
}

#[derive(Default)]
struct Audio {
    supported: Option<bool>,
    /// The phone that shares its calls' audio with this computer each time (its call.audio_share).
    auto_peer: String,
    auto_attempted: bool,
    /// This call only: its audio here once it is answered (answered here).
    on_answer: String,
    ticking: bool,
    ticks: u32,
    next_route_tick: u32,
    /// The phone whose player (Tını) plays and wants this computer as its Bluetooth speaker; told again within 8 s.
    player_peer: String,
    player_name: String,
    player_until: i64,
    player_told: String,
}

thread_local! {
    static CALLS: Calls = Calls {
        incoming: mutable_state_of(None),
        active: mutable_state_of(None),
        audio: RefCell::new(Audio::default()),
        audio_peer: mutable_state_of(String::new()),
        audio_message: mutable_state_of(String::new()),
    };
}

/// Sharing paused: no call is known any more (its audio here stops).
pub(super) fn clear() {
    CALLS.with(|c| {
        c.incoming.set(None);
        c.active.set(None);
        crate::call_audio::stop();
        crate::call_audio::player_set_phone("");
        c.audio_peer.set(String::new());
        let mut a = c.audio.borrow_mut();
        a.player_peer.clear();
        a.player_told.clear();
        a.auto_peer.clear();
        a.auto_attempted = false;
        a.on_answer.clear();
    });
}

fn audio_supported() -> bool {
    CALLS.with(|c| *c.audio.borrow_mut().supported.get_or_insert_with(crate::call_audio::supported))
}

/// The devices changed: a phone sharing its calls' audio that went away stops it.
pub(super) fn peers_changed(online: &dyn Fn(&str) -> bool) {
    let gone = CALLS.with(|c| {
        let mut a = c.audio.borrow_mut();
        let gone = !a.auto_peer.is_empty() && !online(&a.auto_peer);
        if gone {
            a.auto_peer.clear();
            a.auto_attempted = false;
        }
        gone
    });
    if gone {
        crate::call_audio::stop();
        CALLS.with(|c| c.audio_peer.set(String::new()));
    }
}

/// A phone's player.audio (Linux and Windows): its player plays (this computer its Bluetooth speaker), or stopped.
fn player_audio(c: &Calls, peer_id: &str, body: &Value) {
    let (android, name) = super::state::with(|s| {
        (s.peers.peek().iter().any(|p| p.id == peer_id && p.platform == "android"), s.peer_name_of(peer_id, ""))
    });
    if !android || cfg!(not(any(target_os = "linux", windows))) {
        return;
    }
    {
        let mut a = c.audio.borrow_mut();
        if body["playing"].as_bool().unwrap_or(false) {
            if !a.player_peer.is_empty() && a.player_peer != peer_id && now_ms() < a.player_until {
                return; // (another phone's, still playing)
            }
            a.player_peer = peer_id.into();
            a.player_name = name;
            a.player_until = now_ms() + 8000;
        } else if a.player_peer == peer_id {
            a.player_peer.clear();
        }
    }
    start_ticking();
}

fn start_ticking() {
    if CALLS.with(|c| !std::mem::replace(&mut c.audio.borrow_mut().ticking, true)) {
        audio_tick();
    }
}

/// The player's Bluetooth: connected to its phone while it plays (not during a call's audio here), its status told
/// to the phone as it changes. True while there is one.
fn player_tick(c: &Calls) -> bool {
    let call_here = !c.audio_peer.peek().is_empty();
    let (phone, tell) = {
        let mut a = c.audio.borrow_mut();
        if !a.player_peer.is_empty() && now_ms() >= a.player_until {
            a.player_peer.clear();
        }
        let can = !a.player_peer.is_empty() && !call_here;
        let phone = if can { a.player_name.clone() } else { String::new() };
        let mut tell = None;
        if a.player_peer.is_empty() {
            a.player_told.clear();
        } else {
            let status = if can { crate::call_audio::player_status() } else { "Görüşme bitince medya devam edecek".into() };
            let status = crate::i18n::tr(&status);
            if status != a.player_told {
                a.player_told = status.clone();
                tell = Some((a.player_peer.clone(), status));
            }
        }
        (phone, tell)
    };
    crate::call_audio::player_set_phone(&phone);
    if let Some((peer, status)) = tell {
        core_link::send_app_message(peer, "player.audio.status", json!({ "status": status }));
    }
    !c.audio.borrow().player_peer.is_empty()
}

/// While a call's audio is here (or a phone's player wants this computer as its speaker), twice a second: the call's
/// stops with the call (or an error), the phone is asked to route the call to Bluetooth while that is awaited, and
/// its status is shown; the player's Bluetooth follows (player_tick).
pub(super) fn audio_tick() {
    let player = CALLS.with(player_tick);
    let peer = CALLS.with(|c| c.audio_peer.peek());
    if peer.is_empty() {
        if player {
            core_link::op_in(500, core_link::OpResult::CallAudioTick);
        } else {
            CALLS.with(|c| c.audio.borrow_mut().ticking = false);
        }
        return;
    }
    let (phase, status) = crate::call_audio::status();
    let call = CALLS.with(|c| c.active.peek());
    match call {
        Some(call) if call.peer_id == peer && phase != crate::call_audio::Phase::Error => {
            let ask_route = CALLS.with(|c| {
                let mut a = c.audio.borrow_mut();
                a.ticks += 1;
                let due = phase == crate::call_audio::Phase::WaitingForRoute && call.route != "bluetooth" && a.ticks >= a.next_route_tick;
                if due {
                    a.next_route_tick = a.ticks + 4;
                }
                due
            });
            if ask_route {
                core_link::send_app_message(peer, "call.route", json!({ "route": "bluetooth" }));
            }
        }
        Some(_) if phase == crate::call_audio::Phase::Error => CALLS.with(|c| c.audio_peer.set(String::new())),
        _ => {
            crate::call_audio::stop();
            CALLS.with(|c| c.audio_peer.set(String::new()));
        }
    }
    CALLS.with(|c| c.audio_message.set(crate::i18n::tr(&status)));
    core_link::op_in(500, core_link::OpResult::CallAudioTick);
}

/// A phone's call.audio_share: its calls' audio here each time (on), this call's only (once), or no more.
fn audio_share(c: &Calls, peer_id: &str, body: &Value) {
    if body["on"].as_bool().unwrap_or(false) {
        let once = body["once"].as_bool().unwrap_or(false);
        let start = {
            let mut a = c.audio.borrow_mut();
            if !once && a.auto_peer != peer_id {
                a.auto_peer = peer_id.into();
                a.auto_attempted = false;
            }
            let active = c.active.peek().is_some_and(|call| call.peer_id == peer_id && call.state == "active");
            let start = active && c.audio_peer.peek() != peer_id && (once || !a.auto_attempted);
            if start && !once {
                a.auto_attempted = true;
            }
            start
        };
        if start && audio_supported() {
            App.start_call_audio();
        }
    } else {
        {
            let mut a = c.audio.borrow_mut();
            if a.auto_peer == peer_id {
                a.auto_peer.clear();
                a.auto_attempted = false;
            }
        }
        if c.audio_peer.peek() == peer_id {
            App.stop_call_audio();
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A phone's word of a call; false if it isn't one of these.
pub(super) fn handle(peer_id: &str, kind: &str, body: &Value) -> bool {
    CALLS.with(|c| match kind {
        "call.ringing" => {
            let call = IncomingCall { peer_id: peer_id.into(), number: str_of(&body["number"]), name: str_of(&body["name"]) };
            super::notify::desktop(format!("📞 {}", crate::i18n::trs("{} arıyor", &[&call.title()])), super::state::with(|s| s.peer_name_of(peer_id, "")));
            c.incoming.set(Some(call));
            true
        }
        "call.status" => {
            let state = str_of(&body["state"]);
            if state == "ended" {
                c.active.set(None);
                let mut a = c.audio.borrow_mut();
                a.auto_attempted = false;
                a.on_answer.clear();
            }
            if state == "ended" || state == "ringing" || state.is_empty() {
                return true;
            }
            let mut call = ActiveCall {
                peer_id: peer_id.into(),
                number: str_of(&body["number"]),
                name: str_of(&body["name"]),
                state,
                held: body["held"].as_bool().unwrap_or(false),
                can_hold: body["can_hold"].as_bool().unwrap_or(false),
                muted: body["muted"].as_bool().unwrap_or(false),
                route: str_of(&body["route"]),
                routes: body["routes"].as_array().into_iter().flatten().map(str_of).collect(),
                volume: body["volume"].as_i64().unwrap_or(0) as i32,
                volume_max: body["volume_max"].as_i64().unwrap_or(0) as i32,
                since: body["since"].as_i64().unwrap_or(0),
                full_control: body["full_control"].as_bool().unwrap_or(false),
            };
            if call.since == 0 {
                call.since = c.active.peek().map(|p| p.since).filter(|s| *s != 0).unwrap_or_else(now_ms);
            }
            let active = call.state == "active";
            c.active.set(Some(call));
            c.incoming.set(None);
            // (answered here, or a phone that shares every call's audio: its audio here now)
            let start = active && {
                let mut a = c.audio.borrow_mut();
                if a.on_answer == peer_id {
                    a.on_answer.clear();
                    a.auto_attempted = true;
                    true
                } else if a.auto_peer == peer_id && !a.auto_attempted {
                    a.auto_attempted = true;
                    true
                } else {
                    false
                }
            };
            if start && audio_supported() {
                App.start_call_audio();
            }
            true
        }
        "call.state" => {
            c.incoming.set(None); // (answered or hung up)
            if str_of(&body["state"]) == "idle" {
                c.active.set(None);
                c.audio.borrow_mut().auto_attempted = false;
                super::phone::call_ended(); // (the log has a new entry)
            }
            true
        }
        "call.audio_share" => {
            audio_share(c, peer_id, body);
            true
        }
        "player.audio" => {
            player_audio(c, peer_id, body);
            true
        }
        _ => false,
    })
}

impl App {
    pub fn incoming_call(&self) -> Option<IncomingCall> {
        CALLS.with(|c| c.incoming.value())
    }
    pub fn active_call(&self) -> Option<ActiveCall> {
        CALLS.with(|c| c.active.value())
    }
    pub fn answer_call(&self) {
        CALLS.with(|c| {
            if let Some(call) = c.incoming.peek() {
                core_link::send_app_message(call.peer_id, "call.answer", json!({}));
            }
            c.incoming.set(None);
        })
    }
    /// Answered, its audio here once the phone says it is.
    pub fn answer_call_on_computer(&self) {
        CALLS.with(|c| {
            if let Some(call) = c.incoming.peek() {
                c.audio.borrow_mut().on_answer = call.peer_id;
            }
        });
        self.answer_call()
    }
    pub fn can_bridge_call_audio(&self) -> bool {
        audio_supported()
    }
    pub fn call_audio_on(&self) -> bool {
        if !crate::is_desktop() {
            return super::phone_audio::call_on();
        }
        CALLS.with(|c| !c.audio_peer.value().is_empty())
    }
    pub fn call_audio_status(&self) -> String {
        CALLS.with(|c| c.audio_message.value())
    }
    /// The call's audio here: Bluetooth connects to its phone (by the name it has here).
    pub fn start_call_audio(&self) {
        if !crate::is_desktop() {
            return super::phone_audio::start_call_audio();
        }
        let Some(call) = CALLS.with(|c| c.active.peek()) else { return };
        if !audio_supported() {
            return;
        }
        let name = super::state::with(|s| s.peer_name_of(&call.peer_id, ""));
        crate::call_audio::start(&name);
        CALLS.with(|c| {
            c.audio_peer.set(call.peer_id.clone());
            c.audio_message.set(crate::i18n::tr("Bluetooth telefona bağlanıyor"));
            let mut a = c.audio.borrow_mut();
            a.next_route_tick = a.ticks;
        });
        start_ticking();
    }
    /// The call's audio back on the phone (its earpiece, else its speaker).
    pub fn stop_call_audio(&self) {
        if !crate::is_desktop() {
            return super::phone_audio::stop_call_audio();
        }
        crate::call_audio::stop();
        CALLS.with(|c| c.audio_peer.set(String::new()));
        if let Some(call) = CALLS.with(|c| c.active.peek()) {
            let route = if call.routes.iter().any(|r| r == "earpiece") { "earpiece" } else { "speaker" };
            self.call_control("call.route", &json!({ "route": route }).to_string());
        }
    }
    pub fn reject_call(&self) {
        CALLS.with(|c| {
            if let Some(call) = c.incoming.peek() {
                core_link::send_app_message(call.peer_id, "call.reject", json!({}));
            }
            c.incoming.set(None);
        })
    }
    pub fn dismiss_call(&self) {
        CALLS.with(|c| c.incoming.set(None))
    }
    /// A call's control (call.hangup, call.mute, call.hold, call.route, call.volume, call.dtmf), its body JSON.
    pub fn call_control(&self, kind: &str, body_json: &str) {
        let Some(call) = CALLS.with(|c| c.active.peek()) else { return };
        let kind: &'static str = match kind {
            "call.hangup" => "call.hangup",
            "call.mute" => "call.mute",
            "call.hold" => "call.hold",
            "call.route" => "call.route",
            "call.volume" => "call.volume",
            "call.dtmf" => "call.dtmf",
            _ => return,
        };
        core_link::send_app_message(call.peer_id, kind, serde_json::from_str(body_json).unwrap_or(json!({})));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_rings_then_goes_on_then_ends() {
        assert!(handle("p", "call.ringing", &json!({ "number": "+90 555", "name": "" })));
        assert_eq!(CALLS.with(|c| c.incoming.peek()).unwrap().title(), "+90 555");
        handle("p", "call.status", &json!({ "state": "active", "name": "Ali", "routes": ["earpiece", "speaker"], "since": 0 }));
        let call = CALLS.with(|c| c.active.peek()).unwrap();
        assert!(CALLS.with(|c| c.incoming.peek()).is_none());
        assert_eq!((call.title().as_str(), call.routes.len()), ("Ali", 2));
        assert!(call.since > 0);
        handle("p", "call.status", &json!({ "state": "held", "name": "Ali", "since": 0 }));
        assert_eq!(CALLS.with(|c| c.active.peek()).unwrap().since, call.since);
        handle("p", "call.state", &json!({ "state": "idle" }));
        assert!(CALLS.with(|c| c.active.peek()).is_none());
    }
}
