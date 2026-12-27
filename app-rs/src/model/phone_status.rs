//! What paired phones tell on their own: notifications, what plays, the battery and "find my phone"'s ringing
//! (the C++ app's handleAppMessage: notification.posted/removed, media.state, phone.battery, phone.find_state).
//! The system's notifications here for a phone's and its battery's alerts go through notify.rs.
//! (A phone's notification.dismiss/reply asked of this one is the Android port's: a computer shares none, as the
//! C++ app's.)

use super::phone::{base64, phone_ask, str_of};
use super::state::{with, State};
use super::types::{PhoneBattery, PhoneMedia, PhoneNotification};
use super::App;
use crate::core_link;
use kompoz::prelude::*;
use serde_json::{json, Value};
use std::cell::RefCell;

struct Status {
    notifications: MutableState<Vec<PhoneNotification>>,
    media: MutableState<PhoneMedia>,
    batteries: MutableState<Vec<PhoneBattery>>,
    online_phones: RefCell<Vec<String>>,
}

thread_local! {
    static STATUS: Status = Status {
        notifications: mutable_state_of(Vec::new()),
        media: mutable_state_of(PhoneMedia::default()),
        batteries: mutable_state_of(Vec::new()),
        online_phones: RefCell::new(Vec::new()),
    };
}

/// The peers changed: a phone that just came online is asked its battery (it tells the changes itself
/// afterwards); an offline phone's battery is old news, its ringing too.
pub(super) fn peers_changed(s: &State) {
    let peers = s.peers.peek();
    let now: Vec<String> = peers.iter().filter(|p| p.paired && p.online && p.platform == "android").map(|p| p.id.clone()).collect();
    STATUS.with(|st| {
        let was = st.online_phones.replace(now.clone());
        for id in now.iter().filter(|id| !was.contains(id)) {
            core_link::send_app_message(id.clone(), "phone.battery_request", json!({}));
        }
        let batteries = st.batteries.peek();
        if batteries.iter().any(|b| !now.contains(&b.peer_id)) {
            st.batteries.set(batteries.into_iter().filter(|b| now.contains(&b.peer_id)).collect());
        }
    })
}

/// A phone's word; false if it isn't one of these.
pub(super) fn handle(_s: &State, peer_id: &str, kind: &str, body: &Value) -> bool {
    STATUS.with(|st| match kind {
        "notification.posted" => {
            let n = PhoneNotification {
                peer_id: peer_id.into(),
                key: str_of(&body["key"]),
                app: str_of(&body["app"]),
                title: str_of(&body["title"]),
                text: str_of(&body["text"]),
                time: body["time"].as_i64().unwrap_or(0),
                can_reply: body["can_reply"].as_bool().unwrap_or(false),
            };
            let mut list = st.notifications.peek();
            // An update of one already shown (a progress bar, a typing message) doesn't pop up again.
            if !list.iter().any(|o| o.peer_id == n.peer_id && o.key == n.key) {
                super::notify::desktop(if n.app.is_empty() { n.title.clone() } else { format!("{}: {}", n.app, n.title) }, n.text.clone());
            }
            list.retain(|o| !(o.peer_id == n.peer_id && o.key == n.key));
            list.insert(0, n);
            list.truncate(100);
            st.notifications.set(list);
            true
        }
        "notification.removed" => {
            let key = str_of(&body["key"]);
            let mut list = st.notifications.peek();
            let before = list.len();
            list.retain(|o| !(o.peer_id == peer_id && o.key == key));
            if list.len() != before {
                st.notifications.set(list);
            }
            true
        }
        "media.state" => {
            let previous = st.media.peek();
            let mut m = PhoneMedia {
                peer_id: peer_id.into(),
                active: body["active"].as_bool().unwrap_or(false),
                app: str_of(&body["app"]),
                title: str_of(&body["title"]),
                artist: str_of(&body["artist"]),
                album: str_of(&body["album"]),
                playing: body["playing"].as_bool().unwrap_or(false),
                position: body["position"].as_i64().unwrap_or(0),
                position_at: body["position_at"].as_i64().unwrap_or(0),
                duration: body["duration"].as_i64().unwrap_or(0),
                can_next: body["can_next"].as_bool().unwrap_or(false),
                can_previous: body["can_previous"].as_bool().unwrap_or(false),
                art: None,
            };
            let art = str_of(&body["art"]);
            if !art.is_empty() {
                m.art = decode_to_image_bitmap(&base64(&art));
            } else if previous.peer_id == m.peer_id && previous.title == m.title && previous.artist == m.artist {
                m.art = previous.art;
            }
            st.media.set(m);
            true
        }
        "phone.battery" | "phone.find_state" => {
            let mut list = st.batteries.peek();
            let i = match list.iter().position(|b| b.peer_id == peer_id) {
                Some(i) => i,
                None => {
                    list.push(PhoneBattery { peer_id: peer_id.into(), level: -1, ..Default::default() });
                    list.len() - 1
                }
            };
            if kind == "phone.battery" {
                list[i].level = body["level"].as_i64().unwrap_or(-1) as i32;
                list[i].charging = body["charging"].as_bool().unwrap_or(false);
                battery_alert(peer_id, list[i].level, list[i].charging);
            } else {
                list[i].ringing = body["ringing"].as_bool().unwrap_or(false);
            }
            st.batteries.set(list);
            true
        }
        _ => false,
    })
}

/// A phone's battery said here: full on the charger, or getting low (20 %, then 10 %); once each until it changes.
fn battery_alert(peer_id: &str, level: i32, charging: bool) {
    thread_local! {
        static ALERTED: std::cell::RefCell<std::collections::HashMap<String, (bool, i32)>> = Default::default();
    }
    if level < 0 {
        return;
    }
    let alerts = super::settings::device_flag(peer_id, "battery_alerts");
    let name = super::state::with(|s| s.peer_name_of(peer_id, ""));
    ALERTED.with(|m| {
        let mut m = m.borrow_mut();
        let first = !m.contains_key(peer_id);
        let a = m.entry(peer_id.to_string()).or_insert((false, 0));
        if first {
            a.0 = charging && level >= 100; // (found full on the charger: nothing to say)
        }
        if !alerts {
            return;
        }
        let tr = crate::i18n::tr;
        let trs = crate::i18n::trs;
        if charging {
            a.1 = 0;
            if level >= 100 && !a.0 {
                a.0 = true;
                super::notify::desktop(trs("{}: pil doldu", &[&name]), tr("Telefonu şarjdan çıkarabilirsiniz."));
            }
            return;
        }
        a.0 = false;
        let percent = level.to_string();
        if level <= 10 && a.1 != 10 {
            a.1 = 10;
            super::notify::desktop(trs("{}: pil %{}", &[&name, &percent]), tr("Pil çok azaldı; telefonu şarj edin."));
        } else if level <= 20 && a.1 == 0 {
            a.1 = 20;
            super::notify::desktop(trs("{}: pil %{}", &[&name, &percent]), tr("Pil azalıyor; telefonu şarj edin."));
        }
    });
}

impl App {
    pub fn phone_notifications(&self) -> Vec<PhoneNotification> {
        STATUS.with(|st| st.notifications.value())
    }
    pub fn dismiss_phone_notification(&self, n: PhoneNotification) {
        core_link::send_app_message(n.peer_id.clone(), "notification.dismiss", json!({ "key": n.key }));
        STATUS.with(|st| {
            let mut list = st.notifications.peek();
            list.retain(|o| !(o.peer_id == n.peer_id && o.key == n.key));
            st.notifications.set(list);
        })
    }
    pub fn dismiss_all_phone_notifications(&self) {
        STATUS.with(|st| {
            for n in st.notifications.peek() {
                core_link::send_app_message(n.peer_id, "notification.dismiss", json!({ "key": n.key }));
            }
            st.notifications.set(Vec::new());
        })
    }
    pub fn reply_phone_notification(&self, n: PhoneNotification, text: &str) {
        if !text.is_empty() {
            core_link::send_app_message_noticed(n.peer_id, "notification.reply", json!({ "key": n.key, "text": text }),
                                                crate::i18n::tr("Yanıt gönderildi"), crate::i18n::tr("Yanıt gönderilemedi: {}"));
        }
    }
    pub fn phone_media(&self) -> PhoneMedia {
        STATUS.with(|st| st.media.value())
    }
    pub fn request_phone_media(&self) {
        with(|s| phone_ask(s, "media.state_request", json!({})))
    }
    pub fn phone_media_control(&self, action: &str) {
        with(|s| phone_ask(s, "media.control", json!({ "action": action })))
    }
    pub fn phone_battery(&self, peer_id: &str) -> PhoneBattery {
        STATUS.with(|st| st.batteries.value().into_iter().find(|b| b.peer_id == peer_id))
            .unwrap_or(PhoneBattery { peer_id: peer_id.into(), level: -1, ..Default::default() })
    }
    pub fn find_phone(&self, peer_id: &str, ring: bool) {
        core_link::send_app_message(peer_id.to_string(), if ring { "phone.find" } else { "phone.find_stop" }, json!({}));
    }
}
