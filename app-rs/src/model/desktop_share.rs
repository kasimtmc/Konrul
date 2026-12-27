//! This computer's screen shared with a paired device that asks (desktop.start): a trusted one at once, another
//! asked about here (DesktopRequestDialog); while it watches, DesktopShareBar says so and stops it. The share itself
//! is core_link::desktop's. With the sound on (DesktopShareBar's switch), the computer's sound goes to the viewer too
//! (desktop_audio.rs: the media stream "desktop_audio").

use super::state::State;
use super::types::DesktopRequest;
use super::App;
use crate::core_link::{self, OpResult};
use crate::i18n::{fill, tr};
use kompoz::prelude::*;
use serde_json::{json, Value};

thread_local! {
    static ASK: MutableState<Option<DesktopRequest>> = mutable_state_of(None);
    static VIEWER: MutableState<String> = mutable_state_of(String::new());
    /// The sound on (asked), and who it goes to now (empty: not captured).
    static AUDIO: MutableState<bool> = mutable_state_of(false);
    static AUDIO_TO: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

const AUDIO_STREAM: &str = "desktop_audio";

/// The sound captured for the viewer if it is asked, else not.
fn update_audio() {
    let viewer = VIEWER.with(|v| v.peek());
    let target = if AUDIO.with(|a| a.peek()) { viewer } else { String::new() };
    if AUDIO_TO.with(|t| *t.borrow() == target) {
        return;
    }
    stop_audio();
    if target.is_empty() {
        return;
    }
    AUDIO_TO.with(|t| *t.borrow_mut() = target.clone());
    let ops = core_link::ops();
    crate::desktop_audio::start(move |pcm| core_link::send_media(&target, AUDIO_STREAM, pcm), move || {
        let _ = ops.send(OpResult::DesktopAudioFailed);
    });
}

fn stop_audio() {
    let to = AUDIO_TO.with(|t| std::mem::take(&mut *t.borrow_mut()));
    if !to.is_empty() {
        crate::desktop_audio::stop();
        core_link::stop_media(&to, AUDIO_STREAM);
    }
}

/// The share ended: its sound too (off for the next one).
fn ended() {
    VIEWER.with(|v| v.set(String::new()));
    AUDIO.with(|a| a.set(false));
    stop_audio();
}

/// The sound could not be captured.
pub(super) fn audio_failed(s: &State) {
    AUDIO.with(|a| a.set(false));
    stop_audio();
    s.notice(tr("Bilgisayarın ses çıkışı yakalanamadı"));
}

fn supported() -> bool {
    #[cfg(not(target_os = "android"))]
    return core_link::desktop::supported();
    #[cfg(target_os = "android")]
    false
}

fn start(peer_id: &str, options: &str) {
    #[cfg(not(target_os = "android"))]
    core_link::desktop::start(peer_id.to_string(), serde_json::from_str(options).unwrap_or(Value::Null));
    #[cfg(target_os = "android")]
    let _ = (peer_id, options);
}

fn stop(peer_id: Option<&str>, reason: &str) {
    #[cfg(not(target_os = "android"))]
    core_link::desktop::stop(peer_id, reason);
    #[cfg(target_os = "android")]
    let _ = (peer_id, reason);
}

pub(super) fn handle(s: &State, peer_id: &str, told_name: &str, kind: &str, body: &Value) -> bool {
    match kind {
        "desktop.start" => {
            if !supported() {
                core_link::send_app_message(peer_id.to_string(), "desktop.stopped", json!({ "reason": "unsupported" }));
            } else if VIEWER.with(|v| v.peek()) == peer_id {
                start(peer_id, &body.to_string());
            } else {
                let request = DesktopRequest { peer_id: peer_id.to_string(), peer_name: s.peer_name_of(peer_id, told_name), options: body.to_string() };
                ASK.with(|a| a.set(Some(request)));
                let trusted = s.peers.peek().iter().any(|p| p.id == peer_id && p.auto_accept);
                if trusted {
                    App.answer_desktop(true); // (a trusted device: no question)
                } else {
                    let name = s.peer_name_of(peer_id, told_name);
                    super::notify::desktop(crate::i18n::trs("{} bu bilgisayarı kontrol etmek istiyor", &[&name]),
                                           crate::i18n::tr("Konrul'da onaylayın"));
                }
            }
        }
        "desktop.stop" => {
            if ASK.with(|a| a.peek()).is_some_and(|r| r.peer_id == peer_id) {
                ASK.with(|a| a.set(None));
            }
            stop(Some(peer_id), "viewer");
        }
        "desktop.input" => {
            #[cfg(not(target_os = "android"))]
            core_link::desktop::input(peer_id, &body.to_string());
        }
        _ => return false,
    }
    true
}

pub(super) fn op(s: &State, op: OpResult) {
    match op {
        OpResult::DesktopStarted { peer } => {
            VIEWER.with(|v| v.set(peer.clone()));
            update_audio();
            s.notice(fill(&tr("Ekran {} ile paylaşılıyor"), &[s.peer_name_of(&peer, "")]));
        }
        OpResult::DesktopStopped { peer, error } => {
            if VIEWER.with(|v| v.peek()) == peer {
                ended();
            }
            if let Some(e) = error.filter(|e| !e.is_empty()) {
                s.notice(fill(&tr("Ekran paylaşılamadı: {}"), &[e]));
            }
        }
        _ => {}
    }
}

/// The viewer went offline: the share ends.
pub(super) fn drop_gone(s: &State) {
    let viewer = VIEWER.with(|v| v.peek());
    if !viewer.is_empty() && !s.peers.peek().iter().any(|p| p.id == viewer && p.online) {
        stop(Some(&viewer), "viewer_lost");
        ended();
    }
}

/// The request's text (Linux's desktop also asks which screen, the first time).
pub fn desktop_request_text() -> String {
    let mut text = tr("Ekranınızı görecek, fare ve klavyeyi kullanabilecek. İstediğiniz zaman buradan durdurabilirsiniz.");
    if cfg!(target_os = "linux") {
        text += &tr("\n\nMasaüstü ilk seferde hangi ekranın paylaşılacağını da soracak.");
    }
    text
}

impl App {
    pub fn desktop_request(&self) -> Option<DesktopRequest> {
        ASK.with(|a| a.value())
    }
    pub fn desktop_viewer(&self) -> String {
        VIEWER.with(|v| v.value())
    }
    pub fn can_share_desktop(&self) -> bool {
        supported()
    }
    pub fn answer_desktop(&self, accept: bool) {
        let Some(request) = ASK.with(|a| a.peek()) else { return };
        ASK.with(|a| a.set(None));
        if accept {
            start(&request.peer_id, &request.options);
        } else {
            core_link::send_app_message(request.peer_id, "desktop.stopped", json!({ "reason": "declined" }));
        }
    }
    pub fn end_desktop_share(&self) {
        stop(None, "user");
        ended();
    }
    /// The computer's sound going to the viewer too.
    pub fn screen_share_audio(&self) -> bool {
        AUDIO.with(|a| a.value())
    }
    pub fn set_screen_share_audio(&self, on: bool) {
        AUDIO.with(|a| a.set(on));
        // (a phone: its own screen's sound, captured by Kotlin's ScreenShare)
        #[cfg(target_os = "android")]
        crate::android::bridge::call_void("MainActivity", "setScreenShareAudio", &[crate::android::bridge::Arg::Bool(on)]);
        #[cfg(not(target_os = "android"))]
        update_audio();
    }
    /// A phone's media sound couldn't be captured for its shared screen: the switch goes off.
    pub fn screen_share_audio_failed(&self) {
        AUDIO.with(|a| a.set(false));
        super::state::with(|s| s.notice(crate::tr("Ekran paylaşımı için medya sesi alınamadı")));
    }
}
