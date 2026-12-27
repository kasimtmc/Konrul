//! The phone driving a paired computer (the C++ app's startRemote … setGamepadMode and the phone's half of its
//! remote.* / gamepad.* messages): remote.kr's RemoteScreen asks with remote.start and, once the computer says
//! remote.started, sends its touchpad's, presenter's and gamepad's input (remote_input.rs). The computer answers with
//! its game's colours (gamepad.theme), its light bar, its rumble and its microphone's mute light. The gamepad mode
//! turns the phone sideways, may silence it (Rahatsız etmeyin) and sends its motion and microphone (Kotlin's
//! GamepadBridge: the microphone's sound comes from its thread, so how loud it is is kept behind an atomic).
//! A computer has none of this (its own half is remote.rs).

use super::state::State;
use super::{App, GameTheme};
use crate::core_link;
use kompoz::prelude::*;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU32, Ordering};

thread_local! {
    static PEER: MutableState<String> = mutable_state_of(String::new());
    /// "asking", "live", "denied", "stopped" or "" (none).
    static STATUS: MutableState<String> = mutable_state_of(String::new());
    static GAMEPAD_ERROR: MutableState<String> = mutable_state_of(String::new());
    /// The light bar's colour (0xRRGGBB), -1 until the game sets one.
    static LIGHT: MutableState<i64> = mutable_state_of(-1);
    static THEME: MutableState<GameTheme> = mutable_state_of(GameTheme::default());
    static MUTE_LIGHT: MutableState<bool> = mutable_state_of(false);
    static MIC: MutableState<bool> = mutable_state_of(false);
    static MIC_LEVEL: MutableState<f32> = mutable_state_of(0.0);
    static DND: MutableState<bool> = mutable_state_of(flag("gamepad-dnd", false));
    static ART: MutableState<bool> = mutable_state_of(flag("gamepad-art", true));
}

/// How loud the microphone is now (its thread's; the pump shows it).
static MIC_LEVEL_NOW: AtomicU32 = AtomicU32::new(0);

fn flag(name: &str, default: bool) -> bool {
    super::settings::read(name).and_then(|t| t.trim().parse::<i32>().ok()).map_or(default, |v| v != 0)
}

#[cfg(target_os = "android")]
mod kotlin {
    pub use crate::android::bridge::{call_bool, call_void, Arg};
}

fn peer() -> String {
    PEER.with(|p| p.peek())
}

/// The computer's word for this phone's remote; false if it isn't one.
pub(super) fn handle(_s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    if crate::is_desktop() || !matches!(kind, "remote.started" | "remote.stopped" | "remote.error") && !matches!(
        kind,
        "gamepad.theme" | "gamepad.mute_light" | "gamepad.light" | "gamepad.rumble"
    ) {
        return false;
    }
    if peer_id != peer() {
        return true;
    }
    let text = |k: &str| body.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    match kind {
        "remote.started" => {
            STATUS.with(|s| s.set("live".into()));
            GAMEPAD_ERROR.with(|e| e.set(text("gamepad")));
        }
        "remote.stopped" => STATUS.with(|s| s.set(if text("reason") == "declined" { "denied" } else { "stopped" }.into())),
        "remote.error" => GAMEPAD_ERROR.with(|e| e.set(text("error"))),
        "gamepad.theme" => {
            let hexes = |k: &str| -> Vec<u32> {
                body.get(k)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c.as_str()?.strip_prefix('#').filter(|h| h.len() == 6).and_then(|h| u32::from_str_radix(h, 16).ok()))
                    .collect()
            };
            let num = |m: &Value, k: &str| m.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let mut t = GameTheme {
                app: body.get("app").and_then(Value::as_i64).unwrap_or(0),
                name: text("name"),
                colors: hexes("colors"),
                grid: hexes("grid"),
                seed: THEME.with(|t| t.peek().seed),
                ..Default::default()
            };
            if let Some(mood) = body.get("mood").filter(|m| !m.is_null()) {
                t.mood = true;
                t.warm = num(mood, "warm");
                t.sat = num(mood, "sat");
                t.contrast = num(mood, "contrast");
                t.angle = num(mood, "angle");
            }
            THEME.with(|s| s.set(t));
        }
        "gamepad.mute_light" => MUTE_LIGHT.with(|m| m.set(body.get("on").and_then(Value::as_bool).unwrap_or(false))),
        "gamepad.light" => {
            let c = |k: &str| body.get(k).and_then(Value::as_i64).unwrap_or(0);
            LIGHT.with(|l| l.set((c("r") << 16) | (c("g") << 8) | c("b")));
        }
        "gamepad.rumble" => {
            let n = |k: &str| body.get(k).and_then(Value::as_i64).unwrap_or(0) as i32;
            rumble(n("strong"), n("weak"));
        }
        _ => {}
    }
    true
}

/// The pump's look at the microphone's level.
pub(super) fn tick() {
    let now = f32::from_bits(MIC_LEVEL_NOW.load(Ordering::Relaxed));
    MIC_LEVEL.with(|l| {
        if l.peek() != now {
            l.set(now);
        }
    });
}

fn rumble(strong: i32, weak: i32) {
    #[cfg(target_os = "android")]
    kotlin::call_void("MainActivity", "rumble", &[kotlin::Arg::Int(strong), kotlin::Arg::Int(weak)]);
    #[cfg(not(target_os = "android"))]
    let _ = (strong, weak);
}

/// A piece of the gamepad's microphone (Kotlin's GamepadBridge, its thread): how loud, and on to the computer.
pub fn mic_sound(peer_id: &str, pcm: &[u8]) {
    // (the piece's RMS, quickly up and slowly down)
    let n = pcm.len() / 2;
    let sum: f64 = pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f64).map(|v| v * v).sum();
    let rms = if n > 0 { ((sum / n as f64).sqrt() / 32768.0) as f32 } else { 0.0 };
    let level = (rms * 6.0).min(1.0);
    let was = f32::from_bits(MIC_LEVEL_NOW.load(Ordering::Relaxed));
    let now = if level > was { level } else { was * 0.8 + level * 0.2 };
    MIC_LEVEL_NOW.store(now.to_bits(), Ordering::Relaxed);
    if !peer_id.is_empty() {
        core_link::send_media(peer_id, "mic_gamepad", pcm.to_vec());
    }
}

impl App {
    pub fn remote_peer(&self) -> String {
        PEER.with(|p| p.value())
    }
    pub fn remote_status(&self) -> String {
        STATUS.with(|s| s.value())
    }
    pub fn remote_gamepad_error(&self) -> String {
        GAMEPAD_ERROR.with(|e| e.value())
    }
    pub fn gamepad_light(&self) -> i64 {
        LIGHT.with(|l| l.value())
    }
    pub fn game_theme(&self) -> GameTheme {
        THEME.with(|t| t.value())
    }
    pub fn start_remote(&self, peer_id: &str) {
        if peer_id.is_empty() || core_link::try_node().is_none() {
            return;
        }
        PEER.with(|p| p.set(peer_id.into()));
        STATUS.with(|s| s.set("asking".into()));
        LIGHT.with(|l| l.set(-1));
        // (no game known: a painting of its own this time)
        THEME.with(|t| t.set(GameTheme { seed: super::state::now_ms(), ..Default::default() }));
        GAMEPAD_ERROR.with(|e| e.set(String::new()));
        core_link::send_app_message(peer_id.into(), "remote.start", json!({}));
    }
    pub fn stop_remote(&self) {
        let peer = peer();
        if !peer.is_empty() {
            core_link::send_app_message(peer, "remote.stop", json!({}));
        }
        self.set_gamepad_mode(false, false);
        PEER.with(|p| p.set(String::new()));
        STATUS.with(|s| s.set(String::new()));
    }
    pub fn remote_send(&self, kind: &str, body_json: &str) {
        let peer = peer();
        if peer.is_empty() || STATUS.with(|s| s.peek()) != "live" {
            return;
        }
        if let Ok(body) = serde_json::from_str::<Value>(body_json) {
            core_link::send_app_message_named(peer, kind.to_string(), body);
        }
    }
    /// A tap felt (0 a tick, 1 a button, 2 a trigger, 3 a stick taken).
    pub fn gamepad_haptic(&self, kind: i32) {
        #[cfg(target_os = "android")]
        kotlin::call_void("MainActivity", "haptic", &[kotlin::Arg::Int(kind)]);
        #[cfg(not(target_os = "android"))]
        let _ = kind;
    }
    pub fn gamepad_dnd(&self) -> bool {
        DND.with(|d| d.value())
    }
    pub fn set_gamepad_dnd(&self, on: bool) {
        #[cfg(target_os = "android")]
        if on && !kotlin::call_bool("MainActivity", "dndAllowed", &[]) {
            kotlin::call_void("MainActivity", "openDndAccess", &[]); // (switched on once allowed, by the user again)
            return;
        }
        DND.with(|d| d.set(on));
        super::settings::write("gamepad-dnd", if on { "1" } else { "0" });
    }
    pub fn gamepad_art_on(&self) -> bool {
        ART.with(|a| a.value())
    }
    pub fn set_gamepad_art_on(&self, on: bool) {
        ART.with(|a| a.set(on));
        super::settings::write("gamepad-art", if on { "1" } else { "0" });
    }
    pub fn gamepad_mic(&self) -> bool {
        MIC.with(|m| m.value())
    }
    pub fn set_gamepad_mic(&self, on: bool) {
        let peer = peer();
        #[cfg(target_os = "android")]
        if on && !peer.is_empty() {
            if !kotlin::call_bool("MainActivity", "startMic", &[kotlin::Arg::Str(&peer)]) {
                return; // (asked for the permission: pressed again once given)
            }
        } else {
            kotlin::call_void("MainActivity", "stopMic", &[]);
            MIC_LEVEL_NOW.store(0f32.to_bits(), Ordering::Relaxed);
        }
        MIC.with(|m| m.set(on && !peer.is_empty()));
    }
    pub fn mic_level(&self) -> f32 {
        MIC_LEVEL.with(|l| l.value())
    }
    pub fn mic_mute_light(&self) -> bool {
        MUTE_LIGHT.with(|m| m.value())
    }
    pub fn mic_sound(&self, peer_id: &str, pcm: Vec<u8>) {
        mic_sound(peer_id, &pcm);
    }
    /// The gamepad screen open or closed: sideways, silenced (if chosen), its motion sent (if on).
    pub fn set_gamepad_mode(&self, on: bool, motion: bool) {
        let peer = peer();
        #[cfg(target_os = "android")]
        {
            use kotlin::{call_void, Arg};
            call_void("MainActivity", "setLandscape", &[Arg::Bool(on)]);
            if DND.with(|d| d.peek()) || !on {
                call_void("MainActivity", "setDnd", &[Arg::Bool(on)]); // (off: only what Konrul turned on is undone)
            }
            if on && motion && !peer.is_empty() {
                call_void("MainActivity", "startMotion", &[Arg::Str(&peer)]);
            } else {
                call_void("MainActivity", "stopMotion", &[]);
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = (motion, &peer);
        if !on {
            rumble(0, 0);
            if MIC.with(|m| m.peek()) {
                self.set_gamepad_mic(false);
            }
        }
    }
}
