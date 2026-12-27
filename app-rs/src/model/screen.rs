//! A paired phone's screen on this computer (the C++ app's startScreen, screenFrame, screenInput...): asked with
//! screen.start, its frames taken and decoded by core_link (media_frames), touches and Android's buttons sent back as
//! screen.input; the scroll wheel's ticks gathered into a short swipe at most every 200 ms (Android's accessibility
//! gestures cancel each other when they come faster).
//! The screen's sound ("screen_audio") is played by pcm_play.rs while it is shown.
//! A phone's apps in windows of their own (advanced mode) are phone_apps.rs'.

use super::state::State;
use super::App;
use crate::core_link::{self, OpResult};
use crate::i18n::{fill, tr};
use kompoz::prelude::*;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};

#[derive(Default, Clone, Copy)]
struct Wheel {
    x: f64,
    y: f64,
    h: f64,
    v: f64,
}

thread_local! {
    static PEER: MutableState<String> = mutable_state_of(String::new());
    /// "asking", "live" or "" (none)
    static STATUS: MutableState<String> = mutable_state_of(String::new());
    static FRAME: MutableState<Option<ImageBitmap>> = mutable_state_of(None);
    /// The peer this computer closed (its screen.stopped then expected, and quiet).
    static STOP_PEER: RefCell<String> = RefCell::new(String::new());
    static WHEEL: Cell<Option<Wheel>> = Cell::new(None);
    static WHEEL_WAIT: Cell<bool> = Cell::new(false);
}

pub(super) fn close(s: &State) {
    let _ = s;
    core_link::stop_media_frames("screen");
    crate::pcm_play::stop("screen_audio");
    WHEEL.set(None);
    PEER.with(|p| p.set(String::new()));
    STATUS.with(|p| p.set(String::new()));
    FRAME.with(|f| f.set(None));
}

pub(super) fn handle(s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    match kind {
        "screen.started" => {
            if PEER.with(|p| p.peek()) == peer_id {
                STATUS.with(|st| st.set("live".into()));
            }
        }
        "screen.stopped" => {
            let closed_here = STOP_PEER.with(|p| *p.borrow() == peer_id);
            if PEER.with(|p| p.peek()) != peer_id && !closed_here {
                return true;
            }
            STOP_PEER.with(|p| p.borrow_mut().clear());
            match body["reason"].as_str().unwrap_or_default() {
                "declined" => s.notice(tr("Ekran paylaşımı telefonda reddedildi")),
                "user" => s.notice(tr("Ekran paylaşımı telefonda durduruldu")),
                "busy" => s.notice(tr("Telefon başka bir paylaşım isteğiyle meşgul")),
                _ => {}
            }
            if !closed_here || PEER.with(|p| p.peek()) == peer_id {
                close(s);
            }
        }
        _ => return false,
    }
    true
}

/// The phone's screen stream began: live.
pub(super) fn media_started(peer_id: &str, name: &str) {
    if name == "screen" && PEER.with(|p| p.peek()) == peer_id {
        STATUS.with(|st| st.set("live".into()));
    }
}

/// The phone's screen stream ended (its screen.stopped may never come: the phone's app gone): the window closes.
pub(super) fn media_stopped(s: &State, peer_id: &str, name: &str) {
    if name == "mic_gamepad" {
        crate::virtual_mic::stop(); // (a gamepad's microphone off: its source goes until it sounds again)
    }
    if name == "screen" && PEER.with(|p| p.peek()) == peer_id {
        close(s);
    }
}

pub(super) fn frame(peer: String, name: String, width: i32, height: i32, rgba: Vec<u8>) {
    if name != "screen" || PEER.with(|p| p.peek()) != peer {
        return;
    }
    if let Some(bitmap) = ImageBitmap::from_pixels(width, height, rgba) {
        FRAME.with(|f| f.set(Some(bitmap)));
        STATUS.with(|st| st.set("live".into()));
    }
}

pub(super) fn start_failed(s: &State, error: String) {
    close(s);
    s.notice(fill(&tr("Ekran açılamadı: {}"), &[super::state::clean_error(&error)]));
}

/// The wheel's gathered ticks as one short swipe around where it turned.
pub(super) fn wheel_flush() {
    WHEEL_WAIT.set(false);
    let Some(w) = WHEEL.take() else { return };
    let dx = (w.h * 0.12).clamp(-0.42, 0.42);
    let dy = (w.v * 0.12).clamp(-0.42, 0.42);
    let cx = w.x.clamp(0.05 + dx.abs() / 2.0, 0.95 - dx.abs() / 2.0);
    let cy = w.y.clamp(0.05 + dy.abs() / 2.0, 0.95 - dy.abs() / 2.0);
    let body = json!({ "type": "swipe", "x": cx + dx / 2.0, "y": cy + dy / 2.0, "x2": cx - dx / 2.0, "y2": cy - dy / 2.0, "ms": 130 });
    send_input(body);
    WHEEL_WAIT.set(true); // (the next one waits for this gesture to end)
    core_link::op_in(200, OpResult::ScreenWheelFlush);
}

fn send_input(body: Value) {
    let peer = PEER.with(|p| p.peek());
    if !peer.is_empty() {
        core_link::send_app_message(peer, "screen.input", body);
    }
}

/// Where `p` falls on an image of `iw`×`ih` fitted (ContentScale.Fit) in a box of `bw`×`bh`: fractions of it, and
/// whether it is on the image.
fn to_screen(px: f32, py: f32, bw: f32, bh: f32, iw: i32, ih: i32) -> Option<(f64, f64, bool)> {
    if bw <= 0.0 || bh <= 0.0 || iw <= 0 || ih <= 0 {
        return None;
    }
    let scale = (bw as f64 / iw as f64).min(bh as f64 / ih as f64);
    let (w, h) = (iw as f64 * scale, ih as f64 * scale);
    let (left, top) = ((bw as f64 - w) / 2.0, (bh as f64 - h) / 2.0);
    let (x, y) = ((px as f64 - left) / w, (py as f64 - top) / h);
    Some((x, y, (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)))
}

/// A tap or long press on the shown screen, as screen.input's body ("" off the image).
pub fn touch_body(kind: &str, p: Offset, box_: IntSize, iw: i32, ih: i32) -> String {
    match to_screen(p.x, p.y, box_.width as f32, box_.height as f32, iw, ih) {
        Some((x, y, true)) => json!({ "type": kind, "x": round4(x), "y": round4(y) }).to_string(),
        _ => String::new(),
    }
}

/// A drag on the shown screen as a swipe (its ends kept on the screen).
pub fn swipe_body(from: Offset, to: Offset, box_: IntSize, iw: i32, ih: i32) -> String {
    let (bw, bh) = (box_.width as f32, box_.height as f32);
    let (Some((x1, y1, _)), Some((x2, y2, _))) = (to_screen(from.x, from.y, bw, bh, iw, ih), to_screen(to.x, to.y, bw, bh, iw, ih)) else {
        return String::new();
    };
    let c = |v: f64| round4(v.clamp(0.0, 1.0));
    json!({ "type": "swipe", "x": c(x1), "y": c(y1), "x2": c(x2), "y2": c(y2), "ms": 250 }).to_string()
}

fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

/// The wheel turned over the shown screen: true when it was on the image (and the scroll is taken).
pub fn screen_scroll(app: App, p: Offset, box_: IntSize, iw: i32, ih: i32, delta: Offset) -> bool {
    match to_screen(p.x, p.y, box_.width as f32, box_.height as f32, iw, ih) {
        Some((x, y, true)) => {
            app.screen_wheel(x, y, delta.x as f64, delta.y as f64);
            true
        }
        _ => false,
    }
}

impl App {
    pub fn screen_peer(&self) -> String {
        PEER.with(|p| p.value())
    }
    pub fn screen_status(&self) -> String {
        STATUS.with(|p| p.value())
    }
    pub fn screen_frame(&self) -> Option<ImageBitmap> {
        FRAME.with(|f| f.value())
    }
    pub fn start_screen(&self, peer_id: &str) {
        STOP_PEER.with(|p| p.borrow_mut().clear());
        PEER.with(|p| p.set(peer_id.to_string()));
        STATUS.with(|st| st.set("asking".into()));
        FRAME.with(|f| f.set(None));
        core_link::start_screen(peer_id.to_string(), json!({ "quality": 60, "codec": "h264" }));
        core_link::media_frames(peer_id.to_string(), "screen".into());
        crate::pcm_play::play(peer_id.to_string(), "screen_audio");
    }
    pub fn stop_screen(&self) {
        let peer = PEER.with(|p| p.peek());
        if !peer.is_empty() {
            STOP_PEER.with(|p| *p.borrow_mut() = peer.clone());
            core_link::send_app_message(peer, "screen.stop", json!({}));
        }
        super::state::with(close);
    }
    /// A touch or button (screen.input's body as JSON; "" off the image: nothing sent).
    pub fn screen_input(&self, body_json: &str) {
        if let Ok(body) = serde_json::from_str::<Value>(body_json) {
            send_input(body);
        }
    }
    pub fn screen_wheel(&self, x: f64, y: f64, h: f64, v: f64) {
        if PEER.with(|p| p.peek()).is_empty() {
            return;
        }
        let mut w = WHEEL.get().unwrap_or_default();
        (w.x, w.y, w.h, w.v) = (x, y, w.h + h, w.v + v);
        WHEEL.set(Some(w));
        if !WHEEL_WAIT.get() {
            WHEEL_WAIT.set(true);
            core_link::op_in(50, OpResult::ScreenWheelFlush);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::to_screen;

    #[test]
    fn fitted_image() {
        // a 100×200 image in a 200×200 box: 50 px bars left and right
        assert_eq!(to_screen(100.0, 100.0, 200.0, 200.0, 100, 200), Some((0.5, 0.5, true)));
        assert_eq!(to_screen(10.0, 100.0, 200.0, 200.0, 100, 200).map(|r| r.2), Some(false));
    }
}
