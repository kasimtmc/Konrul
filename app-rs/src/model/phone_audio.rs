//! The phone's sound shared with a computer (the C++ app's Android branches of startCallAudio / stopCallAudio /
//! callAudioOn, setMediaAudioEnabled, setMediaAudioTarget, setAudioAutoConnect, shareCurrentCallAudio,
//! setPauseScreenAudioDuringMusic and applyAudioSettings): the computer it goes to (the one chosen, else fling's
//! target), the call's audio asked of it (call.audio_share: it connects to the phone over Bluetooth), the chosen
//! players' media sound over Bluetooth (Kotlin's PlayerBluetoothAudio; its status from the computer's
//! player.audio.status), and each computer's own settings for them applied when it becomes the target.
//! A computer's own call audio is call.rs'.

use super::state::{with, State};
use super::App;
use crate::core_link;
use crate::i18n::tr;
use kompoz::prelude::*;
use serde_json::json;
use std::cell::RefCell;

thread_local! {
    static AUTO_CONNECT: MutableState<bool> = mutable_state_of(false);
    static PAUSE_DURING_MUSIC: MutableState<bool> = mutable_state_of(true);
    static CALL_ON: MutableState<bool> = mutable_state_of(false);
    static MEDIA_ON: MutableState<bool> = mutable_state_of(false);
    static MEDIA_STATUS: MutableState<String> = mutable_state_of(String::new());
    static TARGET: MutableState<String> = mutable_state_of(String::new());
    /// The computers the call's and the players' sound go to now.
    static CALL_PEER: RefCell<String> = const { RefCell::new(String::new()) };
    static MEDIA_PEER: RefCell<String> = const { RefCell::new(String::new()) };
    /// Whose settings were applied last.
    static SETTINGS_FOR: RefCell<String> = const { RefCell::new(String::new()) };
}

fn kotlin_void(method: &'static str, args: &[ArgOf<'_>]) {
    #[cfg(target_os = "android")]
    {
        use crate::android::bridge::{call_void, Arg};
        let args: Vec<Arg> = args
            .iter()
            .map(|a| match a {
                ArgOf::Str(s) => Arg::Str(s),
                ArgOf::Bool(b) => Arg::Bool(*b),
            })
            .collect();
        call_void("MainActivity", method, &args);
    }
    #[cfg(not(target_os = "android"))]
    let _ = (method, args);
}

// (read only by Android's bridge call)
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
enum ArgOf<'s> {
    Str(&'s str),
    Bool(bool),
}

fn file(s: &State, name: &str) -> Option<std::path::PathBuf> {
    let data = s.me.peek().data_dir;
    (!data.is_empty()).then(|| std::path::PathBuf::from(data).join(name))
}

fn read_flag(s: &State, name: &str) -> Option<bool> {
    let text = std::fs::read_to_string(file(s, name)?).ok()?;
    match text.trim() {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

/// The computer the phone's sound goes to: the one chosen, else fling's target.
fn target(s: &State) -> String {
    let chosen = TARGET.with(|t| t.peek());
    if chosen.is_empty() { super::api::fling_target(s) } else { chosen }
}

fn is_bluetooth_computer(s: &State, peer: &str, need_paired: bool) -> bool {
    s.peers
        .peek()
        .iter()
        .any(|p| p.id == peer && p.online && (!need_paired || p.paired) && (p.platform == "linux" || p.platform == "windows"))
}

/// As the core starts: the saved switches.
pub(super) fn load(s: &State) {
    if crate::is_desktop() {
        return;
    }
    if let Some(on) = read_flag(s, "audio-auto-connect") {
        AUTO_CONNECT.with(|a| a.set(on));
    }
    if let Some(on) = read_flag(s, "pause-screen-audio-during-music") {
        PAUSE_DURING_MUSIC.with(|p| p.set(on));
    }
    kotlin_void("setPauseScreenAudioDuringMusic", &[ArgOf::Bool(PAUSE_DURING_MUSIC.with(|p| p.peek()))]);
}

/// The paired devices changed: a gone target's sound stops (the players' waits while it is still paired).
pub(super) fn peers_changed(s: &State) {
    if crate::is_desktop() {
        return;
    }
    let peers = s.peers.peek();
    let online = |id: &str| peers.iter().any(|p| p.id == id && p.online);
    let media = MEDIA_PEER.with(|m| m.borrow().clone());
    if !media.is_empty() && !online(&media) {
        if peers.iter().any(|p| p.id == media && p.paired) {
            MEDIA_STATUS.with(|m| m.set(tr("Bilgisayarın bağlanması bekleniyor")));
        } else {
            set_media(s, false);
        }
    }
    let call = CALL_PEER.with(|c| c.borrow().clone());
    if !call.is_empty() && !online(&call) {
        CALL_PEER.with(|c| c.borrow_mut().clear());
        CALL_ON.with(|c| c.set(false));
    }
    drop(peers);
    apply_settings(s);
}

/// The target's own settings (Devices' settings of it), applied once it becomes the target.
pub(super) fn apply_settings(s: &State) {
    if crate::is_desktop() {
        return;
    }
    let target = target(s);
    if target.is_empty() || SETTINGS_FOR.with(|f| *f.borrow() == target) {
        return;
    }
    SETTINGS_FOR.with(|f| *f.borrow_mut() = target.clone());
    let own = |key| super::settings::own_flag(&target, key);
    if let Some(on) = own("audio_auto_connect") {
        AUTO_CONNECT.with(|a| a.set(on));
    }
    if let Some(on) = own("call_audio")
        && on != CALL_ON.with(|c| c.peek())
    {
        if on { start_call(s) } else { stop_call() }
    }
    if let Some(on) = own("media_audio")
        && on != MEDIA_ON.with(|m| m.peek())
        && (!on || is_bluetooth_computer(s, &target, false))
    {
        set_media(s, on);
    }
}

/// The settings of a device were saved: applied again if it is the target.
pub(super) fn settings_saved() {
    SETTINGS_FOR.with(|f| f.borrow_mut().clear());
    with(apply_settings);
}

fn start_call(s: &State) {
    let peer = target(s);
    if peer.is_empty() {
        return;
    }
    CALL_ON.with(|c| c.set(true));
    CALL_PEER.with(|c| *c.borrow_mut() = peer.clone());
    if AUTO_CONNECT.with(|a| a.peek()) {
        core_link::send_app_message(peer, "call.audio_share", json!({ "on": true }));
    }
}

fn stop_call() {
    CALL_ON.with(|c| c.set(false));
    let peer = CALL_PEER.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if !peer.is_empty() {
        core_link::send_app_message(peer, "call.audio_share", json!({ "on": false }));
    }
}

fn set_media(s: &State, on: bool) {
    let peer = if on { target(s) } else { MEDIA_PEER.with(|m| m.borrow().clone()) };
    if on && !is_bluetooth_computer(s, &peer, true) {
        s.notice(tr("Bluetooth oynatıcı sesi için çevrimiçi Linux veya Windows bilgisayarı seçin"));
        return;
    }
    MEDIA_ON.with(|m| m.set(on));
    let now = if on { peer } else { String::new() };
    MEDIA_PEER.with(|m| *m.borrow_mut() = now.clone());
    MEDIA_STATUS.with(|m| m.set(if on { tr("Seçili oynatıcıların oynatması bekleniyor") } else { String::new() }));
    kotlin_void("setPlayerAudioTarget", &[ArgOf::Str(&now)]);
}

/// A phone's player.audio.status from the computer its players' sound goes to.
pub(super) fn handle(peer_id: &str, kind: &str, body: &serde_json::Value) -> bool {
    if kind != "player.audio.status" || crate::is_desktop() {
        return false;
    }
    if MEDIA_PEER.with(|m| *m.borrow() == peer_id) {
        App.set_player_audio_status(body["status"].as_str().unwrap_or_default());
    }
    true
}

/// Phone: the call's audio switch (call.rs' on a computer).
pub(super) fn call_on() -> bool {
    CALL_ON.with(|c| c.get())
}

pub(super) fn start_call_audio() {
    with(start_call);
}

pub(super) fn stop_call_audio() {
    stop_call();
}

impl App {
    pub fn audio_auto_connect(&self) -> bool {
        AUTO_CONNECT.with(|a| a.get())
    }

    pub fn set_audio_auto_connect(&self, on: bool) {
        AUTO_CONNECT.with(|a| a.set(on));
        with(|s| {
            if let Some(path) = file(s, "audio-auto-connect") {
                let _ = std::fs::write(path, if on { "1" } else { "0" });
            }
        });
        let peer = CALL_PEER.with(|c| c.borrow().clone());
        if CALL_ON.with(|c| c.peek()) && !peer.is_empty() {
            core_link::send_app_message(peer, "call.audio_share", json!({ "on": on }));
        }
    }

    /// The call in progress' audio to the computer now (without auto connect).
    pub fn share_current_call_audio(&self) {
        let peer = CALL_PEER.with(|c| c.borrow().clone());
        if CALL_ON.with(|c| c.peek()) && !peer.is_empty() {
            core_link::send_app_message(peer, "call.audio_share", json!({ "on": true, "once": true }));
        }
    }

    pub fn set_player_audio_status(&self, status: &str) {
        if MEDIA_ON.with(|m| m.peek()) {
            MEDIA_STATUS.with(|m| m.set(status.to_string()));
        }
    }

    pub fn media_audio_enabled(&self) -> bool {
        MEDIA_ON.with(|m| m.get())
    }

    pub fn media_audio_status(&self) -> String {
        MEDIA_STATUS.with(|m| m.get())
    }

    pub fn media_audio_target(&self) -> String {
        TARGET.with(|t| t.get())
    }

    pub fn set_media_audio_target(&self, peer_id: &str) {
        if MEDIA_ON.with(|m| m.peek()) {
            with(|s| set_media(s, false));
        }
        if CALL_ON.with(|c| c.peek()) {
            stop_call();
        }
        TARGET.with(|t| t.set(peer_id.to_string()));
        SETTINGS_FOR.with(|f| f.borrow_mut().clear());
        with(apply_settings);
    }

    pub fn choose_media_audio_players(&self) {
        kotlin_void("chooseMediaAudioPlayers", &[]);
    }

    /// A computer's players (Devices' settings of it).
    pub fn choose_device_players(&self, peer_id: &str) {
        kotlin_void("chooseDevicePlayers", &[ArgOf::Str(peer_id)]);
    }

    pub fn can_play_media_audio(&self) -> bool {
        !crate::is_desktop()
    }

    pub fn set_media_audio_enabled(&self, on: bool) {
        if !crate::is_desktop() {
            with(|s| set_media(s, on));
        }
    }

    pub fn pause_screen_audio_during_music(&self) -> bool {
        PAUSE_DURING_MUSIC.with(|p| p.get())
    }

    pub fn set_pause_screen_audio_during_music(&self, on: bool) {
        PAUSE_DURING_MUSIC.with(|p| p.set(on));
        with(|s| {
            if let Some(path) = file(s, "pause-screen-audio-during-music") {
                let _ = std::fs::write(path, if on { "1" } else { "0" });
            }
        });
        kotlin_void("setPauseScreenAudioDuringMusic", &[ArgOf::Bool(on)]);
    }
}
