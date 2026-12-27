//! A paired phone's apps (the C++ app's App::phoneApps, requestPhoneApps and apps.list_result), and each opened in a
//! window of its own (advanced mode: the phone runs it on a display of its own and streams it, H.264, on "app:N";
//! openPhoneApp, apps.event, appInput, appWheel).
//! Shortcuts that open one (app_shortcut.rs): `konrul --phone-app COMPONENT LABEL`, opened once the phone is online.

use super::phone::{phone_ask, sms_phone_id};
use super::state::with;
use super::types::{AppWindow, PhoneApp};
use crate::core_link;
use super::App;
use kompoz::prelude::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;

struct Apps {
    list: MutableState<Vec<PhoneApp>>,
    loading: MutableState<bool>,
    listing: RefCell<String>,
    parts: RefCell<BTreeMap<i64, Vec<PhoneApp>>>,
    windows: MutableState<Vec<AppWindow>>,
    next_session: std::cell::Cell<i32>,
    /// Each window's wheel turns since they were last sent (x, y, h, v).
    wheels: RefCell<BTreeMap<i32, (f64, f64, f64, f64)>>,
}

thread_local! {
    static APPS: Apps = Apps {
        list: mutable_state_of(Vec::new()),
        loading: mutable_state_of(false),
        listing: RefCell::new(String::new()),
        parts: RefCell::new(BTreeMap::new()),
        windows: mutable_state_of(Vec::new()),
        next_session: std::cell::Cell::new(1),
        wheels: RefCell::new(BTreeMap::new()),
    };
}

fn update_window(session: i32, change: impl Fn(&mut AppWindow)) {
    APPS.with(|a| {
        let mut list = a.windows.peek();
        list.iter_mut().filter(|w| w.session == session).for_each(change);
        a.windows.set(list);
    });
}

fn remove_window(session: i32) {
    core_link::stop_media_frames(&format!("app:{session}"));
    APPS.with(|a| {
        let mut list = a.windows.peek();
        list.retain(|w| w.session != session);
        a.windows.set(list);
        a.wheels.borrow_mut().remove(&session);
    });
}

thread_local! {
    /// Apps a shortcut asked for (`--phone-app`), opened once the phone is online (30 s at most).
    static PENDING: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// `--phone-app COMPONENT LABEL` among a start's arguments.
pub(super) fn phone_app_of(args: &[String]) -> Option<(String, String)> {
    let i = args.iter().position(|a| a == "--phone-app")?;
    let component = args.get(i + 1)?.clone();
    Some((component, args.get(i + 2).cloned().unwrap_or_default()))
}

/// A shortcut's app: opened now if the phone is online, else when it comes (the window shown if it doesn't).
pub(super) fn request_app(component: String, label: String) {
    let first = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        p.push((component, label));
        p.len() == 1
    });
    if first {
        core_link::op_in(30_000, core_link::OpResult::PhoneAppTimeout);
    }
    open_pending();
}

/// The apps asked for, opened if the phone is online now (the devices changed, or one was asked for).
pub(super) fn open_pending() {
    if PENDING.with(|p| p.borrow().is_empty()) || with(sms_phone_id).is_empty() {
        return;
    }
    for (component, label) in PENDING.with(|p| std::mem::take(&mut *p.borrow_mut())) {
        let label = if label.is_empty() { component.split('/').next().unwrap_or_default().to_string() } else { label };
        App.open_phone_app(PhoneApp { label, component, ..Default::default() });
    }
}

/// The phone didn't come in 30 seconds: said once, and Konrul's window shown to see why.
pub(super) fn pending_timeout() {
    if PENDING.with(|p| std::mem::take(&mut *p.borrow_mut())).is_empty() {
        return;
    }
    with(|s| s.notice(crate::i18n::tr("Telefon bağlı değil: uygulama açılamadı")));
    super::share::ask_window();
}

/// Sharing paused (or the phone gone): the apps' windows close.
pub(super) fn close_windows() {
    for w in APPS.with(|a| a.windows.peek()) {
        remove_window(w.session);
    }
}

/// An app's newest frame.
pub(super) fn frame(name: &str, width: i32, height: i32, rgba: Vec<u8>) {
    let Some(session) = name.strip_prefix("app:").and_then(|s| s.parse::<i32>().ok()) else { return };
    if let Some(bitmap) = ImageBitmap::from_pixels(width, height, rgba) {
        update_window(session, |w| {
            w.frame = Some(bitmap.clone());
            w.status = "live".into();
        });
    }
}

/// The phone's word of an app's window: opened, closed, or it couldn't be opened.
fn app_event(body: &Value) {
    let session = body["session"].as_i64().unwrap_or(0) as i32;
    match body["event"].as_str().unwrap_or_default() {
        "opened" => update_window(session, |w| w.status = "live".into()),
        "closed" => remove_window(session),
        "error" => {
            let message = super::phone::str_of(&body["message"]);
            with(|s| s.notice(if message.is_empty() { crate::i18n::tr("Uygulama açılamadı") } else { message }));
            remove_window(session);
        }
        _ => {}
    }
}

/// The wheel's turns gathered over a window, sent at most every 50 ms (one message each).
pub(super) fn wheel_flush() {
    let turns = APPS.with(|a| std::mem::take(&mut *a.wheels.borrow_mut()));
    with(|s| {
        for (session, (x, y, h, v)) in turns {
            let r = |n: f64| (n * 10000.0).round() / 10000.0;
            let r2 = |n: f64| (n * 100.0).round() / 100.0;
            phone_ask(s, "apps.input", json!({ "session": session, "cmd": "scroll", "x": r(x), "y": r(y), "v": r2(v), "h": r2(h) }));
        }
    });
}

/// Where `p` falls on a window's image (fitted in `box_`): fractions of it, clamped (a drag may leave the image).
fn on_image(p: Offset, box_: IntSize, iw: i32, ih: i32) -> (f64, f64) {
    let (bw, bh) = (box_.width as f64, box_.height as f64);
    if bw <= 0.0 || bh <= 0.0 || iw <= 0 || ih <= 0 {
        return (0.0, 0.0);
    }
    let scale = (bw / iw as f64).min(bh / ih as f64);
    let (w, h) = (iw as f64 * scale, ih as f64 * scale);
    let x = (p.x as f64 - (bw - w) / 2.0) / w;
    let y = (p.y as f64 - (bh - h) / 2.0) / h;
    let r = |n: f64| (n.clamp(0.0, 1.0) * 10000.0).round() / 10000.0;
    (r(x), r(y))
}

/// A touch on an app's display, as apps.input's body ("down", "move", "up").
pub fn app_touch(action: &str, p: Offset, box_: IntSize, iw: i32, ih: i32) -> String {
    let (x, y) = on_image(p, box_, iw, ih);
    json!({ "cmd": "touch", "action": action, "x": x, "y": y }).to_string()
}

/// Text typed into an app.
pub fn text_body(text: &str) -> String {
    json!({ "cmd": "text", "text": text }).to_string()
}

/// A wheel turn over an app's display (KompozR: down and right positive, Android: up and left).
pub fn app_scroll(app: App, session: i32, p: Offset, box_: IntSize, iw: i32, ih: i32, delta: Offset) {
    let (x, y) = on_image(p, box_, iw, ih);
    app.app_wheel(session, x, y, -delta.x as f64, -delta.y as f64);
}

/// A key pressed over an app's window, as apps.input's body: a character typed (`text`), else Android's KeyEvent code
/// and meta state; "" when it is neither.
pub fn app_key(e: &KeyEvent) -> String {
    let (ctrl, alt, shift) = (e.is_ctrl_pressed(), e.is_alt_pressed(), e.is_shift_pressed());
    let code = e.key.native_key_code();
    let letter = (Key::A.native_key_code()..=Key::Z.native_key_code()).contains(&code);
    let digit = (Key::Zero.native_key_code()..=Key::Nine.native_key_code()).contains(&code);
    // (a character, with neither Ctrl nor Alt or with both (AltGr): typed as text)
    if ctrl == alt && e.utf16_code_point >= 0x20 && e.utf16_code_point != 0x7f {
        if let Some(c) = char::from_u32(e.utf16_code_point as u32) {
            return text_body(&c.to_string());
        }
    }
    let android = if letter {
        29 + (code - Key::A.native_key_code()) as i32 // KEYCODE_A..Z
    } else if digit {
        7 + (code - Key::Zero.native_key_code()) as i32 // KEYCODE_0..9
    } else if (Key::F1.native_key_code()..=Key::F12.native_key_code()).contains(&code) {
        131 + (code - Key::F1.native_key_code()) as i32 // KEYCODE_F1..F12
    } else {
        let named = [
            (Key::Enter, 66),
            (Key::Escape, 4), // (Back)
            (Key::Tab, 61),
            (Key::Backspace, 67),
            (Key::Delete, 112),
            (Key::Spacebar, 62),
            (Key::DirectionLeft, 21),
            (Key::DirectionRight, 22),
            (Key::DirectionUp, 19),
            (Key::DirectionDown, 20),
            (Key::MoveHome, 122),
            (Key::MoveEnd, 123),
            (Key::PageUp, 92),
            (Key::PageDown, 93),
        ];
        match named.iter().find(|(k, _)| *k == e.key) {
            Some((_, c)) => *c,
            None => return String::new(),
        }
    };
    let mut meta = 0;
    if shift {
        meta |= 0x1 | 0x40; // META_SHIFT_ON | META_SHIFT_LEFT_ON
    }
    if ctrl {
        meta |= 0x1000 | 0x2000; // META_CTRL_ON | META_CTRL_LEFT_ON
    }
    if alt {
        meta |= 0x2 | 0x10; // META_ALT_ON | META_ALT_LEFT_ON
    }
    json!({ "cmd": "key", "code": android, "meta": meta }).to_string()
}

/// The phone's answer; false if it isn't one of these. The list comes in numbered parts, in any order:
/// it is shown when all of a listing's are here.
pub(super) fn handle(kind: &str, body: &Value) -> bool {
    if kind == "apps.event" {
        app_event(body);
        return true;
    }
    if kind != "apps.list_result" {
        return false;
    }
    APPS.with(|a| {
        let listing = super::phone::str_of(&body["list"]);
        if *a.listing.borrow() != listing {
            *a.listing.borrow_mut() = listing;
            a.parts.borrow_mut().clear();
        }
        let got = body["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|app| {
                let png = super::phone::str_of(&app["icon"]);
                PhoneApp {
                    label: super::phone::str_of(&app["label"]),
                    component: super::phone::str_of(&app["component"]),
                    icon: decode_to_image_bitmap(&super::phone::base64(&png)),
                    icon_png: png, // (base64, for a shortcut's)
                }
            })
            .collect();
        let parts = body["parts"].as_i64().unwrap_or(1);
        a.parts.borrow_mut().insert(body["part"].as_i64().unwrap_or(0), got);
        if a.parts.borrow().len() as i64 == parts {
            let all: Vec<PhoneApp> = std::mem::take(&mut *a.parts.borrow_mut()).into_values().flatten().collect();
            a.list.set(all);
            a.loading.set(false);
        }
    });
    true
}

impl App {
    pub fn phone_apps(&self) -> Vec<PhoneApp> {
        APPS.with(|a| a.list.value())
    }
    pub fn phone_apps_loading(&self) -> bool {
        APPS.with(|a| a.loading.value())
    }
    pub fn app_windows(&self) -> Vec<AppWindow> {
        APPS.with(|a| a.windows.value())
    }
    /// The app in a window of its own (its window brought up if it has one): the phone asked to run it on a display
    /// of its own, its video taken.
    pub fn open_phone_app(&self, app: PhoneApp) {
        if let Some(w) = APPS.with(|a| a.windows.peek()).into_iter().find(|w| w.component == app.component) {
            return self.show_app_window(w.session);
        }
        let phone = with(sms_phone_id);
        if phone.is_empty() {
            return;
        }
        let session = APPS.with(|a| {
            let session = a.next_session.get();
            a.next_session.set(session + 1);
            let mut list = a.windows.peek();
            list.push(AppWindow { session, label: app.label.clone(), component: app.component.clone(), status: "starting".into(), ..Default::default() });
            a.windows.set(list);
            session
        });
        core_link::media_frames(phone, format!("app:{session}"));
        with(|s| {
            phone_ask(
                s,
                "apps.open",
                json!({ "session": session, "component": app.component, "width": 720, "height": 1560, "dpi": 320, "fps": 24, "quality": 70, "codec": "h264" }),
            )
        });
    }
    pub fn can_make_app_shortcuts(&self) -> bool {
        crate::app_shortcut::supported()
    }
    /// A shortcut that opens the app in its own window: in the app menu, or on the desktop.
    pub fn make_app_shortcut(&self, app: PhoneApp, on_desktop: bool) {
        let icon = super::phone::base64(&app.icon_png);
        let text = match crate::app_shortcut::make(&app.label, &app.component, &icon, on_desktop) {
            Err(e) => crate::i18n::trs("Kısayol oluşturulamadı: {}", &[&e]),
            Ok(()) if on_desktop => crate::i18n::trs("{} masaüstüne eklendi", &[&app.label]),
            Ok(()) => crate::i18n::trs("{} uygulama menüsüne eklendi", &[&app.label]),
        };
        with(|s| s.notice(text));
    }
    pub fn close_app_window(&self, session: i32) {
        with(|s| phone_ask(s, "apps.close", json!({ "session": session })));
        remove_window(session);
    }
    pub fn show_app_window(&self, session: i32) {
        update_window(session, |w| w.front_requests += 1);
    }
    /// apps.input's body (`{"cmd":…}`) for the window's app.
    pub fn app_input(&self, session: i32, body_json: &str) {
        let Ok(Value::Object(mut body)) = serde_json::from_str::<Value>(body_json) else { return };
        body.insert("session".into(), session.into());
        with(|s| phone_ask(s, "apps.input", Value::Object(body)));
    }
    pub fn app_wheel(&self, session: i32, x: f64, y: f64, h: f64, v: f64) {
        let first = APPS.with(|a| {
            let mut wheels = a.wheels.borrow_mut();
            let first = wheels.is_empty();
            let w = wheels.entry(session).or_insert((x, y, 0.0, 0.0));
            *w = (x, y, w.2 + h, w.3 + v);
            first
        });
        if first {
            core_link::op_in(50, core_link::OpResult::AppWheelFlush);
        }
    }
    pub fn request_phone_apps(&self) {
        with(|s| {
            if sms_phone_id(s).is_empty() {
                return;
            }
            APPS.with(|a| a.loading.set(true));
            phone_ask(s, "apps.list", json!({}));
        })
    }
}
