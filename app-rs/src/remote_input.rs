//! The phone as a computer's touchpad and gamepad (the C++ app's remote_input.hpp): its touches turned into the
//! messages the computer plays (remote.* and gamepad.*). remote.kr's screens feed them pointer events.

use crate::model::App;
use kompoz::prelude::*;
use kompoz::runtime::KotlinProperties;
use kompoz::ui::input::{PointerEvent, PointerEventType};
use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

fn now_ms() -> i64 {
    use std::sync::OnceLock;
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as i64
}

fn send(kind: &str, body: serde_json::Value) {
    App.remote_send(kind, &body.to_string());
}

// ---- Touchpad --------------------------------------------------------------------------------------------------
// One finger moves the pointer (faster when it moves faster); a tap clicks, a two-finger tap right-clicks; a tap and
// then a press drags (the left button held while the finger moves); two fingers scroll, the page following them.

#[derive(Default)]
struct TouchpadInput {
    fingers: usize,
    max_fingers: usize,
    gesture_start: i64,
    last_tap: i64,
    moved: f32,
    rest: (f32, f32),
    scroll: (f32, f32),
    dragging: bool,
}

/// A touchpad's state, kept by its screen (remember).
#[derive(Clone, Default)]
pub struct Touchpad(Rc<RefCell<TouchpadInput>>);

impl PartialEq for Touchpad {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

pub fn new_touchpad(_app: App) -> Touchpad {
    Touchpad::default()
}

pub fn touchpad_feed(pad: Touchpad, e: PointerEvent, density: f32) {
    let mut t = pad.0.borrow_mut();
    let now = now_ms();
    let down = e.changes.iter().filter(|c| c.pressed).count();
    if e.r#type == PointerEventType::Press && t.fingers == 0 {
        t.gesture_start = now;
        t.moved = 0.0;
        t.max_fingers = 0;
        // A press soon after a tap: a drag.
        if now - t.last_tap < 280 && !t.dragging {
            t.dragging = true;
            send("remote.button", json!({ "button": "left", "down": true }));
        }
    }
    t.fingers = down;
    t.max_fingers = t.max_fingers.max(down);
    if e.r#type == PointerEventType::Move {
        let (mut dx, mut dy, mut n) = (0f32, 0f32, 0);
        for c in e.changes.iter().filter(|c| c.pressed && c.previous_pressed) {
            dx += c.position.x - c.previous_position.x;
            dy += c.position.y - c.previous_position.y;
            n += 1;
        }
        if n > 0 {
            dx /= n as f32 * density;
            dy /= n as f32 * density;
            t.moved += dx.abs() + dy.abs();
            if down >= 2 {
                // (120 a notch; the page follows the fingers)
                t.scroll.0 += -dx * 6.0;
                t.scroll.1 += -dy * 6.0;
                let (sx, sy) = (t.scroll.0 as i32, t.scroll.1 as i32);
                if sx != 0 || sy != 0 {
                    t.scroll.0 -= sx as f32;
                    t.scroll.1 -= sy as f32;
                    send("remote.scroll", json!({ "dx": sx, "dy": sy }));
                }
            } else {
                let speed = (dx * dx + dy * dy).sqrt();
                let gain = 1.4 + (speed / 6.0).min(2.5);
                t.rest.0 += dx * gain;
                t.rest.1 += dy * gain;
                let (mx, my) = (t.rest.0 as i32, t.rest.1 as i32);
                if mx != 0 || my != 0 {
                    t.rest.0 -= mx as f32;
                    t.rest.1 -= my as f32;
                    send("remote.move", json!({ "dx": mx, "dy": my }));
                }
            }
        }
    }
    // (KompozR has no Cancel, as Compose: a finger taken away from the surface, Exit, ends it too)
    let ended = e.r#type == PointerEventType::Release || e.r#type == PointerEventType::Exit;
    if ended && down == 0 {
        let tap = now - t.gesture_start < 260 && t.moved < 8.0 && e.r#type == PointerEventType::Release;
        if t.dragging {
            t.dragging = false;
            send("remote.button", json!({ "button": "left", "down": false }));
            t.last_tap = 0;
        } else if tap {
            send("remote.click", json!({ "button": if t.max_fingers >= 2 { "right" } else { "left" } }));
            t.last_tap = if t.max_fingers >= 2 { 0 } else { now };
        }
        t.fingers = 0;
    }
}

// ---- Gamepad ---------------------------------------------------------------------------------------------------
// The DualSense's layout across a phone held sideways: L1/L2 and R1/R2 at the top corners, the d-pad and the face
// buttons high on each side, the sticks low between, the touchpad in the middle with Create and Options beside it
// and the PS button under it. Each finger keeps the control it went down on (a stick follows it, the d-pad turns
// with it; a quick second tap on a stick is L3/R3 while it stays).

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PadKind {
    #[default]
    Button,
    Stick,
    Dpad,
    Touchpad,
}

/// A control as drawn (dp from the surface's top left), and whether it is held.
#[derive(Clone, PartialEq, Default, Debug, KotlinProperties)]
pub struct PadControl {
    pub id: String,
    pub label: String,
    pub kind: PadKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub round: bool,
    pub pressed: bool,
    /// A stick's knob, -1..1.
    pub knob_x: f32,
    pub knob_y: f32,
    bit: u32,
}

mod bits {
    pub const CROSS: u32 = 1 << 0;
    pub const CIRCLE: u32 = 1 << 1;
    pub const SQUARE: u32 = 1 << 2;
    pub const TRIANGLE: u32 = 1 << 3;
    pub const L1: u32 = 1 << 4;
    pub const R1: u32 = 1 << 5;
    pub const L2: u32 = 1 << 6;
    pub const R2: u32 = 1 << 7;
    pub const CREATE: u32 = 1 << 8;
    pub const OPTIONS: u32 = 1 << 9;
    pub const PS: u32 = 1 << 10;
    pub const L3: u32 = 1 << 11;
    pub const R3: u32 = 1 << 12;
    pub const UP: u32 = 1 << 13;
    pub const DOWN: u32 = 1 << 14;
    pub const LEFT: u32 = 1 << 15;
    pub const RIGHT: u32 = 1 << 16;
    pub const TOUCHPAD: u32 = 1 << 17;
}

#[derive(Default)]
struct GamepadInput {
    w: f32,
    h: f32,
    controls: Vec<PadControl>,
    owners: BTreeMap<i64, String>,
    last_stick_tap: BTreeMap<String, i64>,
    touches: BTreeMap<i64, (f32, f32)>,
    touch_down: BTreeMap<i64, i64>,
    dpad: u32,
    last_dpad: u32,
    click_until: i64,
    clicking: bool,
    changed: bool,
    touch_changed: bool,
    last_sent: String,
    /// (each kind counted from 1: the computer takes 1 as a new start)
    state_seq: i64,
    touch_seq: i64,
}

/// A gamepad surface's state, kept by its screen (remember); `version` recomposes it as controls are pressed.
#[derive(Clone)]
pub struct Gamepad(Rc<RefCell<GamepadInput>>, MutableState<i32>);

impl PartialEq for Gamepad {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

pub fn new_gamepad(_app: App) -> Gamepad {
    Gamepad(Rc::default(), mutable_state_of(0))
}

impl GamepadInput {
    fn layout(&mut self, w: f32, h: f32) {
        self.w = w;
        self.h = h;
        self.controls.clear();
        let mut add = |id: &str, label: &str, kind: PadKind, cx: f32, cy: f32, bw: f32, bh: f32, round: bool, bit: u32| {
            self.controls.push(PadControl {
                id: id.into(),
                label: label.into(),
                kind,
                x: cx - bw / 2.0,
                y: cy - bh / 2.0,
                w: bw,
                h: bh,
                round,
                bit,
                ..Default::default()
            });
        };
        // (from a DualSense seen from the front, its width across the screen's)
        let face = (w * 0.064).min(h * 0.15);
        let gap = face * 1.08;
        add("l2", "L2", PadKind::Button, w * 0.095, h * 0.075, w * 0.15, h * 0.10, false, bits::L2);
        add("l1", "L1", PadKind::Button, w * 0.095, h * 0.19, w * 0.15, h * 0.09, false, bits::L1);
        add("r2", "R2", PadKind::Button, w * 0.905, h * 0.075, w * 0.15, h * 0.10, false, bits::R2);
        add("r1", "R1", PadKind::Button, w * 0.905, h * 0.19, w * 0.15, h * 0.09, false, bits::R1);
        add("dpad", "", PadKind::Dpad, w * 0.14, h * 0.50, face * 3.1, face * 3.1, false, 0);
        let (fx, fy) = (w * 0.86, h * 0.50);
        add("triangle", "△", PadKind::Button, fx, fy - gap, face, face, true, bits::TRIANGLE);
        add("circle", "○", PadKind::Button, fx + gap, fy, face, face, true, bits::CIRCLE);
        add("cross", "✕", PadKind::Button, fx, fy + gap, face, face, true, bits::CROSS);
        add("square", "□", PadKind::Button, fx - gap, fy, face, face, true, bits::SQUARE);
        let stick = (w * 0.18).min(h * 0.40);
        add("left", "L3", PadKind::Stick, w * 0.30, h * 0.76, stick, stick, true, bits::L3);
        add("right", "R3", PadKind::Stick, w * 0.70, h * 0.76, stick, stick, true, bits::R3);
        add("touchpad", "", PadKind::Touchpad, w * 0.5, h * 0.27, w * 0.43, h * 0.46, false, bits::TOUCHPAD);
        add("create", "Create", PadKind::Button, w * 0.235, h * 0.10, 58.0, 26.0, false, bits::CREATE);
        add("options", "Options", PadKind::Button, w * 0.765, h * 0.10, 62.0, 26.0, false, bits::OPTIONS);
        add("ps", "Home", PadKind::Button, w * 0.5, h * 0.70, 44.0, 44.0, true, bits::PS);
    }

    /// The control under (x, y): sticks and the d-pad reach a little past what is drawn.
    fn at(&self, x: f32, y: f32) -> Option<usize> {
        let mut best = None;
        let mut best_distance = f32::MAX;
        for (i, c) in self.controls.iter().enumerate() {
            let slack = match c.kind {
                PadKind::Stick | PadKind::Dpad => 30.0,
                PadKind::Touchpad => 0.0,
                PadKind::Button => 10.0,
            };
            if x < c.x - slack || x > c.x + c.w + slack || y < c.y - slack || y > c.y + c.h + slack {
                continue;
            }
            let (dx, dy) = (x - (c.x + c.w / 2.0), y - (c.y + c.h / 2.0));
            let d = dx * dx + dy * dy;
            if d < best_distance {
                best = Some(i);
                best_distance = d;
            }
        }
        best
    }

    fn by_id(&self, id: &str) -> Option<usize> {
        self.controls.iter().position(|c| c.id == id)
    }

    fn press(&mut self, pointer: i64, x: f32, y: f32) {
        let Some(i) = self.at(x, y) else {
            self.owners.insert(pointer, String::new()); // (on none: held, as nothing's)
            return;
        };
        let id = self.controls[i].id.clone();
        self.owners.insert(pointer, id.clone());
        let now = now_ms();
        match self.controls[i].kind {
            PadKind::Stick => {
                // (a quick second press: L3 / R3)
                let pressed = now - self.last_stick_tap.get(&id).copied().unwrap_or(0) < 300;
                self.controls[i].pressed = pressed;
                self.last_stick_tap.insert(id, now);
                App.gamepad_haptic(if pressed { 3 } else { 0 }); // (taken: a tick)
            }
            PadKind::Touchpad => {
                self.touch_down.insert(pointer, now);
            }
            kind => {
                self.controls[i].pressed = true;
                // Felt by its kind: the triggers heavier, the d-pad lighter (its turns are felt in move).
                if kind == PadKind::Button {
                    App.gamepad_haptic(if id == "l2" || id == "r2" { 2 } else { 1 });
                }
            }
        }
        self.moved(pointer, x, y);
    }

    fn moved(&mut self, pointer: i64, x: f32, y: f32) {
        let Some(owner) = self.owners.get(&pointer) else { return };
        let Some(i) = self.by_id(owner) else { return };
        let c = &mut self.controls[i];
        let (cx, cy, radius) = (c.x + c.w / 2.0, c.y + c.h / 2.0, c.w / 2.0);
        match c.kind {
            PadKind::Stick => {
                let (mut dx, mut dy) = ((x - cx) / radius, (y - cy) / radius);
                let len = (dx * dx + dy * dy).sqrt();
                if len > 1.0 {
                    dx /= len;
                    dy /= len;
                }
                c.knob_x = dx;
                c.knob_y = dy;
            }
            PadKind::Dpad => {
                let (dx, dy) = (x - cx, y - cy);
                self.dpad = 0;
                if (dx * dx + dy * dy).sqrt() > radius * 0.18 {
                    let angle = dy.atan2(dx).to_degrees(); // 0 right, 90 down
                    if angle > -67.5 && angle < 67.5 {
                        self.dpad |= bits::RIGHT;
                    }
                    if angle > 22.5 && angle < 157.5 {
                        self.dpad |= bits::DOWN;
                    }
                    if !(-112.5..=112.5).contains(&angle) {
                        self.dpad |= bits::LEFT;
                    }
                    if angle > -157.5 && angle < -22.5 {
                        self.dpad |= bits::UP;
                    }
                }
                c.pressed = self.dpad != 0;
                if self.dpad != 0 && self.dpad != self.last_dpad {
                    App.gamepad_haptic(0); // (each new direction)
                }
                self.last_dpad = self.dpad;
            }
            PadKind::Touchpad => {
                // Only inside it: a finger leaving it is lifted there, and touches again coming back.
                let inside = x >= c.x && x <= c.x + c.w && y >= c.y && y <= c.y + c.h;
                if inside {
                    let at = (((x - c.x) / c.w).clamp(0.0, 1.0), ((y - c.y) / c.h).clamp(0.0, 1.0));
                    self.touches.insert(pointer, at);
                } else {
                    self.touches.remove(&pointer);
                    self.touch_down.insert(pointer, 0); // (no click from it)
                }
                self.touch_changed = true;
            }
            PadKind::Button => {}
        }
        self.changed = true;
    }

    fn release(&mut self, pointer: i64) {
        let Some(owner) = self.owners.remove(&pointer) else { return };
        let Some(i) = self.by_id(&owner) else { return };
        let c = &mut self.controls[i];
        match c.kind {
            PadKind::Stick => {
                c.knob_x = 0.0;
                c.knob_y = 0.0;
                c.pressed = false;
            }
            PadKind::Dpad => {
                self.dpad = 0;
                self.last_dpad = 0;
                c.pressed = false;
            }
            PadKind::Touchpad => {
                // A quick tap on it: its press (a click).
                if now_ms() - self.touch_down.get(&pointer).copied().unwrap_or(0) < 220 {
                    self.click_until = now_ms() + 120;
                }
                self.touches.remove(&pointer);
                self.touch_down.remove(&pointer);
                self.touch_changed = true;
            }
            PadKind::Button => c.pressed = false,
        }
        self.changed = true;
    }

    /// What changed, to the computer; true if anything was sent (the surface redrawn).
    fn send(&mut self) -> bool {
        let click = now_ms() < self.click_until;
        if click != self.clicking {
            self.clicking = click;
            self.changed = true;
        }
        if !self.changed {
            return false;
        }
        self.changed = false;
        let axis = |v: f32| ((128.0 + v * 127.0).round() as i32).clamp(0, 255);
        let mut buttons = self.dpad;
        let (mut lx, mut ly, mut rx, mut ry) = (128, 128, 128, 128);
        for c in &self.controls {
            if c.kind == PadKind::Stick && c.id == "left" {
                (lx, ly) = (axis(c.knob_x), axis(c.knob_y));
            }
            if c.kind == PadKind::Stick && c.id == "right" {
                (rx, ry) = (axis(c.knob_x), axis(c.knob_y));
            }
            if c.pressed && c.kind != PadKind::Dpad {
                buttons |= c.bit;
            }
        }
        if self.clicking {
            buttons |= bits::TOUCHPAD;
        }
        let l2 = if buttons & bits::L2 != 0 { 255 } else { 0 };
        let r2 = if buttons & bits::R2 != 0 { 255 } else { 0 };
        let body = format!("\"b\":{buttons},\"lx\":{lx},\"ly\":{ly},\"rx\":{rx},\"ry\":{ry},\"l2\":{l2},\"r2\":{r2}");
        if body != self.last_sent {
            self.last_sent = body.clone();
            // (numbered: messages may arrive out of order, and the computer drops one older than it has)
            self.state_seq += 1;
            App.remote_send("gamepad.state", &format!("{{\"s\":{},{body}}}", self.state_seq));
        }
        if self.touch_changed {
            self.touch_changed = false;
            let t: Vec<_> = self
                .touches
                .iter()
                .map(|(id, (x, y))| json!({ "id": id, "x": (x * 10000.0).round() / 10000.0, "y": (y * 10000.0).round() / 10000.0 }))
                .collect();
            self.touch_seq += 1;
            send("gamepad.touch", json!({ "t": t, "s": self.touch_seq }));
        }
        true
    }
}

impl Gamepad {
    fn sent(&self, any: bool) {
        if any {
            self.1.set(self.1.peek() + 1);
        }
    }
}

/// The controls for a surface this size (dp); read while composing (they change as pressed).
pub fn gamepad_controls(pad: Gamepad, w: f32, h: f32) -> Vec<PadControl> {
    let _ = pad.1.value();
    let mut g = pad.0.borrow_mut();
    if w != g.w || h != g.h {
        g.layout(w, h);
    }
    g.controls.clone()
}

pub fn gamepad_feed(pad: Gamepad, e: PointerEvent, density: f32) {
    let any = {
        let mut g = pad.0.borrow_mut();
        for c in &e.changes {
            let (x, y) = (c.position.x / density, c.position.y / density);
            let held = g.owners.contains_key(&c.id.0);
            // (a finger is the control's it came down on, to the end: one that came down on none never takes one
            // sliding over it, as a stick's or the touchpad's would jump)
            if c.pressed && !held {
                g.press(c.id.0, x, y);
            } else if c.pressed && held {
                g.moved(c.id.0, x, y);
            } else if !c.pressed && held {
                g.release(c.id.0);
            }
        }
        if e.r#type == PointerEventType::Exit {
            let held: Vec<i64> = g.owners.keys().copied().collect();
            for p in held {
                g.release(p);
            }
        }
        g.send()
    };
    pad.sent(any);
}

/// The touchpad's click ends on its own: looked at now and then by the screen.
pub fn gamepad_tick(pad: Gamepad) {
    let any = pad.0.borrow_mut().send();
    pad.sent(any);
}

/// Whether a d-pad direction is held: 0 up, 1 right, 2 down, 3 left.
pub fn dpad_held(pad: Gamepad, direction: i32) -> bool {
    const BITS: [u32; 4] = [bits::UP, bits::RIGHT, bits::DOWN, bits::LEFT];
    (0..4).contains(&direction) && pad.0.borrow().dpad & BITS[direction as usize] != 0
}

pub fn is_face_button(id: String) -> bool {
    matches!(id.as_str(), "triangle" | "circle" | "cross" | "square" | "ps")
}

pub fn dpad_arrow(direction: i32) -> String {
    ["▲", "▶", "▼", "◀"].get(direction as usize).copied().unwrap_or_default().to_string()
}

// ---- The touchpad screen's keys and the gamepad's words ------------------------------------------------------------

/// The keys a tap away under the touchpad (names as airlink-vinput knows them).
pub fn remote_keys() -> Vec<String> {
    ["Escape", "Tab", "Enter", "Backspace", "Left", "Up", "Down", "Right", "Super", "PlayPause", "VolumeDown", "VolumeUp", "Mute"]
        .map(String::from)
        .to_vec()
}

pub fn remote_key_label(key: String) -> String {
    match key.as_str() {
        "Escape" => "Esc",
        "Backspace" => "⌫",
        "Left" => "←",
        "Up" => "↑",
        "Down" => "↓",
        "Right" => "→",
        "Super" => "⊞",
        "PlayPause" => "⏯",
        "VolumeDown" => "🔉",
        "VolumeUp" => "🔊",
        "Mute" => "🔇",
        _ => return key,
    }
    .to_string()
}

pub fn remote_key_body(key: String) -> String {
    json!({ "key": key }).to_string()
}

/// A light bar colour (0xRRGGBB) as the frame shows it: a game's "off" (black) as a faint glow.
pub fn light_bar_argb(rgb: i64) -> i64 {
    if rgb == 0 { 0x33FF_FFFF } else { 0xFF00_0000 | (rgb & 0xFF_FFFF) }
}

/// Why the computer has no gamepad, in words.
pub fn gamepad_problem(error: String) -> String {
    if error.contains("ViGEm") {
        crate::tr("Bilgisayarda ViGEmBus sürücüsü kurulu değil; oyun kumandası için kurun (github.com/nefarius/ViGEmBus).")
    } else if error.contains("uinput") {
        crate::tr("Bilgisayarda /dev/uinput'a yazma izni yok; oyun kumandası kullanılamıyor.")
    } else {
        crate::i18n::trs("Bilgisayarda oyun kumandası açılamadı: {}", &[&error])
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn layout_and_hits() {
        let mut g = super::GamepadInput::default();
        g.layout(800.0, 360.0);
        assert_eq!(g.controls.len(), 15);
        let cross = g.controls.iter().find(|c| c.id == "cross").unwrap().clone();
        let at = g.at(cross.x + cross.w / 2.0, cross.y + cross.h / 2.0).unwrap();
        assert_eq!(g.controls[at].id, "cross");
        assert_eq!(super::light_bar_argb(0), 0x33FF_FFFF);
        assert_eq!(super::light_bar_argb(0x112233), 0xFF11_2233);
    }
}
