//! A paired computer's screen here, controlled by touch (the C++ app's startDesktop, stopDesktop, desktopInput and
//! its desktop.started / desktop.stopped and "desktop" frames): asked with desktop.start, its frames taken and decoded
//! by core_link (media_frames "desktop"), the touches sent back as desktop.input (points as fractions of the screen).
//! Sharing this computer's own screen is desktop_share.rs'.
//! The computer's sound ("desktop_audio") is played by pcm_play.rs while its screen is shown.

use super::state::State;
use super::App;
use crate::core_link;
use crate::i18n::tr;
use kompoz::prelude::*;
use serde_json::{json, Value};

const STREAM: &str = "desktop";

thread_local! {
    static PEER: MutableState<String> = mutable_state_of(String::new());
    /// "asking", "live" or "" (none)
    static STATUS: MutableState<String> = mutable_state_of(String::new());
    static FRAME: MutableState<Option<ImageBitmap>> = mutable_state_of(None);
}

fn peer() -> String {
    PEER.with(|p| p.peek())
}

pub(super) fn close() {
    core_link::stop_media_frames(STREAM);
    crate::pcm_play::stop("desktop_audio");
    PEER.with(|p| p.set(String::new()));
    STATUS.with(|p| p.set(String::new()));
    FRAME.with(|f| f.set(None));
}

fn stop_reason(why: &str) -> String {
    tr(match why {
        "declined" => "Bilgisayarda reddedildi",
        "user" => "Bilgisayarda durduruldu",
        "replaced" => "Başka bir cihaz bilgisayarı kontrol etmeye başladı",
        "unsupported" => "Bu bilgisayar ekranını paylaşamıyor",
        "failed" => "Ekran paylaşılamadı",
        _ => "Bilgisayar ekranı kapandı",
    })
}

/// The computer's word as the viewer; false if it isn't one.
pub(super) fn handle(s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    match kind {
        "desktop.started" => {
            if peer_id == peer() {
                STATUS.with(|st| st.set("live".into()));
            }
        }
        "desktop.stopped" => {
            if peer_id != peer() {
                // (to the sharing side: desktop_share.rs')
                return false;
            }
            let why = body["reason"].as_str().unwrap_or_default();
            if why != "viewer" {
                s.notice(stop_reason(why));
            }
            close();
        }
        _ => return false,
    }
    true
}

/// The computer's screen stream ended: the view closes.
pub(super) fn media_stopped(peer_id: &str, name: &str) {
    if name == STREAM && peer_id == peer() {
        close();
    }
}

/// A decoded frame of the computer's screen.
pub(super) fn frame(peer_id: &str, name: &str, width: i32, height: i32, rgba: Vec<u8>) {
    if name == STREAM && peer_id == peer() {
        if let Some(bitmap) = ImageBitmap::from_pixels(width, height, rgba) {
            FRAME.with(|f| f.set(Some(bitmap)));
            STATUS.with(|st| st.set("live".into()));
        }
    }
}

impl App {
    pub fn desktop_peer(&self) -> String {
        PEER.with(|p| p.value())
    }
    pub fn desktop_status(&self) -> String {
        STATUS.with(|p| p.value())
    }
    pub fn desktop_frame(&self) -> Option<ImageBitmap> {
        FRAME.with(|f| f.value())
    }
    pub fn start_desktop(&self, peer_id: &str) {
        if peer_id.is_empty() || core_link::try_node().is_none() {
            return;
        }
        close();
        PEER.with(|p| p.set(peer_id.to_string()));
        STATUS.with(|st| st.set("asking".into()));
        // Sized for a phone: its screen is about this wide; fewer frames keep it smooth on Wi-Fi.
        core_link::send_app_message(peer_id.to_string(), "desktop.start", json!({ "max_width": 1600, "fps": 15 }));
        core_link::media_frames(peer_id.to_string(), STREAM.into());
        crate::pcm_play::play(peer_id.to_string(), "desktop_audio");
    }
    pub fn stop_desktop(&self) {
        let peer = peer();
        if !peer.is_empty() {
            core_link::send_app_message(peer, "desktop.stop", json!({}));
        }
        close();
    }
    pub fn desktop_input(&self, body_json: &str) {
        let peer = peer();
        if peer.is_empty() {
            return;
        }
        if let Ok(body) = serde_json::from_str::<Value>(body_json) {
            core_link::send_app_message(peer, "desktop.input", body);
        }
    }
}

// ---- The view's input (desktop.input's bodies) --------------------------------------------------------------------

/// Where `p` falls on an image of `iw`×`ih` fitted (ContentScale.Fit) in a box of `bw`×`bh`: fractions of it.
fn fraction(p: Offset, box_: IntSize, iw: i32, ih: i32) -> (f64, f64) {
    let (bw, bh) = (box_.width as f64, box_.height as f64);
    if bw <= 0.0 || bh <= 0.0 || iw <= 0 || ih <= 0 {
        return (0.0, 0.0);
    }
    let scale = (bw / iw as f64).min(bh / ih as f64);
    let (w, h) = (iw as f64 * scale, ih as f64 * scale);
    let (x, y) = ((p.x as f64 - (bw - w) / 2.0) / w, (p.y as f64 - (bh - h) / 2.0) / h);
    ((x.clamp(0.0, 1.0) * 10000.0).round() / 10000.0, (y.clamp(0.0, 1.0) * 10000.0).round() / 10000.0)
}

/// A point on the shown screen: `extra` is more of the body's fields as JSON (",\"down\":true").
pub fn desktop_point(kind: String, p: Offset, box_: IntSize, iw: i32, ih: i32, extra: String) -> String {
    let (x, y) = fraction(p, box_, iw, ih);
    format!("{{\"type\":{},\"x\":{x},\"y\":{y}{extra}}}", json!(kind))
}

pub fn desktop_key(key: String, modifier: String) -> String {
    if modifier.is_empty() {
        json!({ "type": "key", "key": key }).to_string()
    } else {
        json!({ "type": "key", "key": key, "modifiers": [modifier] }).to_string()
    }
}

pub fn desktop_text(text: String) -> String {
    json!({ "type": "text", "text": text }).to_string()
}

/// Wheel notches from a two-finger drag: 40 px a notch, the content following the fingers.
pub fn desktop_scroll(p: Offset, box_: IntSize, iw: i32, ih: i32, pan: Offset) -> String {
    let extra = format!(",\"dx\":{:.2},\"dy\":{:.2}", -pan.x / 40.0, -pan.y / 40.0);
    desktop_point("scroll".into(), p, box_, iw, ih, extra)
}

pub fn desktop_modifiers() -> Vec<String> {
    ["Control", "Alt", "Shift", "Super"].map(String::from).to_vec()
}

pub fn desktop_keys() -> Vec<String> {
    ["Escape", "Tab", "Enter", "Backspace", "Left", "Up", "Down", "Right"].map(String::from).to_vec()
}

#[cfg(test)]
mod tests {
    use kompoz::prelude::*;

    #[test]
    fn points_as_fractions_of_the_fitted_screen() {
        // a 1600×900 screen fitted in 800×900: 450 px tall, from y = 225
        let b = super::desktop_point("click".into(), Offset::new(400.0, 450.0), IntSize::new(800, 900), 1600, 900, String::new());
        assert_eq!(b, r#"{"type":"click","x":0.5,"y":0.5}"#);
        assert_eq!(super::desktop_key("Tab".into(), "Alt".into()), r#"{"key":"Tab","modifiers":["Alt"],"type":"key"}"#);
    }
}
