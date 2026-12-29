//! A phone answering its paired computers (the C++ app's isPhoneRequest → platform::smsRequest, notificationAction
//! and the Kotlin side's nativeBroadcast / nativeSendTo): their asks for its SMS, calls, contacts, media, battery,
//! screen, apps and gallery go to Kotlin's SmsBridge.handle, which answers through [`send_to`] / [`broadcast`]; a
//! notification dismissed or replied to there goes to the notification listener. Kotlin calls those two from any
//! thread, so the devices they reach are kept here, behind a lock, as the pump last saw them. A computer has none.

use super::state::State;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The paired devices online now (the pump's view): who a broadcast reaches.
static ONLINE_PAIRED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn online_paired() -> std::sync::MutexGuard<'static, Vec<String>> {
    ONLINE_PAIRED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The shared screen's sound failed (Kotlin's thread): said by the pump.
static SCREEN_AUDIO_FAILED: AtomicBool = AtomicBool::new(false);

pub fn screen_audio_failed() {
    SCREEN_AUDIO_FAILED.store(true, Ordering::Relaxed);
}

/// What a computer asks of this phone that its Kotlin answers.
fn is_phone_request(kind: &str) -> bool {
    matches!(
        kind,
        "sms.threads_request" | "sms.thread_request" | "sms.send" | "contacts.search" | "contacts.list"
            | "calls.log_request" | "call.answer" | "call.reject" | "call.dial" | "call.hangup" | "call.hold"
            | "call.mute" | "call.route" | "call.volume" | "call.status_request" | "call.dtmf"
            | "media.state_request" | "media.control" | "phone.battery_request" | "phone.find" | "phone.find_stop"
            | "screen.start" | "screen.stop" | "screen.input" | "apps.list" | "apps.open" | "apps.close"
            | "apps.input" | "files.thumb_request" | "gallery.list" | "gallery.thumb_request" | "sms.part_request"
            | "media.list" | "media.thumb" | "sms.mark_read"
    )
}

/// The pump's look at who is online (every pump: cheap, and a broadcast never reaches a gone device for long).
pub(super) fn update(s: &State) {
    if crate::is_desktop() {
        return;
    }
    let now: Vec<String> = s.peers.peek().iter().filter(|p| p.paired && p.online).map(|p| p.id.clone()).collect();
    let gone: Vec<String> = {
        let mut list = online_paired();
        if *list == now {
            Vec::new()
        } else {
            let gone = list.iter().filter(|id| !now.contains(id)).cloned().collect();
            *list = now;
            gone
        }
    };
    // (a computer that went offline: its view of this phone's screen ends)
    #[cfg(target_os = "android")]
    for id in gone {
        crate::android::bridge::call_void("MainActivity", "stopPhoneScreenForPeer", &[crate::android::bridge::Arg::Str(&id)]);
    }
    #[cfg(not(target_os = "android"))]
    let _ = gone;
    if SCREEN_AUDIO_FAILED.swap(false, Ordering::Relaxed) {
        super::App.screen_share_audio_failed();
    }
}

/// A paired computer's ask of this phone; false if it isn't one (or this is a computer).
pub(super) fn handle(s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    #[cfg(not(target_os = "android"))]
    let _ = body;
    if crate::is_desktop() || !(is_phone_request(kind) || kind == "notification.dismiss" || kind == "notification.reply") {
        return false;
    }
    if !s.peers.peek().iter().any(|p| p.id == peer_id && p.paired) {
        return true;
    }
    #[cfg(target_os = "android")]
    {
        use crate::android::bridge::{call_void, Arg};
        let text = |k: &str| body.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        if kind.starts_with("notification.") {
            call_void("AirLinkNotificationListener", "act", &[Arg::Str(kind), Arg::Str(&text("key")), Arg::Str(&text("text"))]);
            return true;
        }
        if kind == "sms.mark_read" && super::advanced::hold_mark_read(s, peer_id, body) {
            return true;
        }
        if kind == "screen.start" {
            // (the viewer's own settings for the screen's sound)
            call_void("MainActivity", "setScreenShareAudio", &[Arg::Bool(super::settings::device_flag(peer_id, "screen_audio"))]);
            call_void("MainActivity", "setPauseScreenAudioDuringMusic",
                      &[Arg::Bool(super::settings::device_flag(peer_id, "pause_screen_audio"))]);
        }
        if kind.starts_with("apps.") && !super::settings::device_flag(peer_id, "advanced") {
            // (advanced mode is off for this computer: its apps don't open)
            if kind == "apps.open" {
                crate::core_link::send_app_message(peer_id.to_string(), "apps.event", serde_json::json!({
                    "session": body.get("session").cloned().unwrap_or(Value::Null),
                    "event": "error",
                    "message": crate::tr("Telefonda bu bilgisayar için gelişmiş mod kapalı"),
                }));
            }
            return true;
        }
        call_void("SmsBridge", "handle", &[Arg::Str(peer_id), Arg::Str(kind), Arg::Str(&body.to_string())]);
    }
    true
}

/// Kotlin's answer or news to one device (from any thread).
pub fn send_to(peer_id: &str, kind: &str, body_json: &str) {
    let Ok(body) = serde_json::from_str::<Value>(body_json) else { return };
    crate::core_link::send_app_message_named(peer_id.to_string(), kind.to_string(), body);
}

/// Kotlin's news (a notification, an SMS, a call, the battery) to every paired device online (from any thread).
pub fn broadcast(kind: &str, body_json: &str) {
    let Ok(body) = serde_json::from_str::<Value>(body_json) else { return };
    let targets = online_paired().clone();
    for id in targets {
        crate::core_link::send_app_message_named(id, kind.to_string(), body.clone());
    }
}
