//! The paired phone's conversations and contacts, asked over app messages (`sms.*`, `contacts.*`) and answered by
//! the phone's Konrul (the C++ app's app_state.cpp: smsAsk, handleAppMessage's sms.* and contacts.results).

use super::state::{with, State};
use super::types::{CallEntry, ContactMatch, SmsMessage, SmsThread};
use super::App;
use crate::core_link;
use crate::i18n::{fill, tr};
use kompoz::prelude::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

struct Phone {
    threads: MutableState<Vec<SmsThread>>,
    open: MutableState<Option<SmsThread>>,
    messages: MutableState<Vec<SmsMessage>>,
    error: MutableState<String>,
    loading: MutableState<bool>,
    pictures: MutableState<HashMap<i64, ImageBitmap>>,
    pictures_asked: RefCell<HashSet<i64>>,
    contact_query: RefCell<String>,
    contact_results: MutableState<Vec<ContactMatch>>,
    // The call log, a page at a time from `calls_offset`, of `calls_peer`.
    calls: MutableState<Vec<CallEntry>>,
    calls_loading: MutableState<bool>,
    calls_more: MutableState<bool>,
    calls_error: MutableState<String>,
    calls_peer: RefCell<String>,
    calls_offset: RefCell<i64>,
    // The phone's contacts, a page at a time, of `contacts_query`.
    contacts: MutableState<Vec<ContactMatch>>,
    contacts_loading: MutableState<bool>,
    contacts_more: MutableState<bool>,
    contacts_error: MutableState<String>,
    contacts_peer: RefCell<String>,
    contacts_query: RefCell<String>,
    contacts_offset: RefCell<i64>,
}

thread_local! {
    static PHONE: Phone = Phone {
        threads: mutable_state_of(Vec::new()),
        open: mutable_state_of(None),
        messages: mutable_state_of(Vec::new()),
        error: mutable_state_of(String::new()),
        loading: mutable_state_of(false),
        pictures: mutable_state_of(HashMap::new()),
        pictures_asked: RefCell::new(HashSet::new()),
        contact_query: RefCell::new(String::new()),
        contact_results: mutable_state_of(Vec::new()),
        calls: mutable_state_of(Vec::new()),
        calls_loading: mutable_state_of(false),
        calls_more: mutable_state_of(false),
        calls_error: mutable_state_of(String::new()),
        calls_peer: RefCell::new(String::new()),
        calls_offset: RefCell::new(0),
        contacts: mutable_state_of(Vec::new()),
        contacts_loading: mutable_state_of(false),
        contacts_more: mutable_state_of(false),
        contacts_error: mutable_state_of(String::new()),
        contacts_peer: RefCell::new(String::new()),
        contacts_query: RefCell::new(String::new()),
        contacts_offset: RefCell::new(0),
    };
}

/// The paired phone online: the one the SMS screens are of ("" if none).
pub(super) fn sms_phone_id(s: &State) -> String {
    s.peers.peek().into_iter().find(|p| p.paired && p.online && p.platform == "android").map(|p| p.id).unwrap_or_default()
}

pub(super) fn phone_ask(s: &State, kind: &'static str, body: Value) {
    let phone = sms_phone_id(s);
    if !phone.is_empty() {
        core_link::send_app_message(phone, kind, body);
    }
}

fn sms_ask(s: &State, kind: &'static str, body: Value) {
    if sms_phone_id(s).is_empty() {
        return;
    }
    PHONE.with(|p| p.loading.set(true));
    phone_ask(s, kind, body);
}

thread_local! {
    /// A call ended: the call log has a new entry (asked again on the next refresh).
    static CALL_LOG_STALE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A call ended (call.state idle): the call log and the conversations asked again in a moment.
pub(super) fn call_ended() {
    CALL_LOG_STALE.with(|c| c.set(true));
    if core_link::started() {
        core_link::sms_refresh_in(1000);
    }
}

/// The open conversation and the list, asked again (a sent or received SMS).
pub(super) fn sms_refresh(s: &State) {
    // (a call that ended: the call log asked again too, if it was shown)
    if CALL_LOG_STALE.with(|c| c.replace(false)) && PHONE.with(|p| !p.calls.peek().is_empty()) {
        App.request_call_log();
    }
    if let Some(open) = PHONE.with(|p| p.open.peek()) {
        sms_ask(s, "sms.thread_request", json!({ "thread_id": open.thread_id }));
    }
    sms_ask(s, "sms.threads_request", json!({}));
}

pub(super) fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

pub(super) fn base64(text: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let (mut out, mut acc, mut bits) = (Vec::with_capacity(text.len() * 3 / 4), 0u32, 0);
    for v in text.bytes().filter_map(val) {
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// What the phone answered (an app message of `kind` from `peer_id`).
fn contacts_of(body: &Value) -> Vec<ContactMatch> {
    body["contacts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| ContactMatch { name: str_of(&c["name"]), number: str_of(&c["number"]), label: str_of(&c["label"]) })
        .collect()
}

pub(super) fn handle(s: &State, peer_id: &str, kind: &str, body: &Value) {
    PHONE.with(|p| match kind {
        "sms.threads" => {
            let list = body["threads"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| SmsThread {
                    thread_id: t["thread_id"].as_i64().unwrap_or(0),
                    address: str_of(&t["address"]),
                    name: str_of(&t["name"]),
                    snippet: str_of(&t["snippet"]),
                    date: t["date"].as_i64().unwrap_or(0),
                    unread: t["unread"].as_i64().unwrap_or(0) as i32,
                })
                .collect();
            p.threads.set(list);
            p.loading.set(false);
            p.error.set(String::new());
        }
        "sms.messages" => {
            let Some(open) = p.open.peek() else { return };
            if open.thread_id != body["thread_id"].as_i64().unwrap_or(-1) {
                return;
            }
            let list = body["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| SmsMessage {
                    id: m["id"].as_i64().unwrap_or(0),
                    body: str_of(&m["body"]),
                    date: m["date"].as_i64().unwrap_or(0),
                    outgoing: m["outgoing"].as_bool().unwrap_or(false),
                    failed: m["failed"].as_bool().unwrap_or(false),
                    pictures: m["pictures"].as_array().into_iter().flatten().filter_map(|x| x["part"].as_i64()).collect(),
                })
                .collect();
            p.messages.set(list);
            p.loading.set(false);
        }
        "sms.part" => {
            let jpeg = str_of(&body["jpeg"]);
            let part = body["part"].as_i64().unwrap_or(0);
            let full = body["full"].as_bool().unwrap_or(false);
            if jpeg.is_empty() {
                if full {
                    s.notice(tr("Fotoğraf telefondan alınamadı"));
                }
            } else if full {
                // Opened as a file of its own (a temporary one, replaced when opened again).
                let path = std::env::temp_dir().join(format!("konrul-mms-{part}.jpg"));
                if std::fs::write(&path, base64(&jpeg)).is_ok() {
                    crate::files::open_file(&path.to_string_lossy());
                }
            } else if let Some(picture) = decode_to_image_bitmap(&base64(&jpeg)) {
                let mut m = p.pictures.peek();
                m.insert(part, picture);
                p.pictures.set(m);
            }
        }
        "sms.sent" => {
            if !body["ok"].as_bool().unwrap_or(false) {
                s.notice(fill(&tr("SMS gönderilemedi: {}"), &[str_of(&body["error"])]));
            }
            core_link::sms_refresh_in(1500); // (the phone records it in the conversation meanwhile)
        }
        "sms.received" => {
            let open = p.open.peek();
            let in_open = open.as_ref().is_some_and(|o| {
                o.thread_id == body["thread_id"].as_i64().unwrap_or(-1) || o.address == str_of(&body["address"])
            });
            if in_open || !p.threads.peek().is_empty() {
                core_link::sms_refresh_in(200);
            }
            // (its notification is the phone's own, shown here as the phone's notifications are)
        }
        "sms.error" => {
            p.loading.set(false);
            let e = str_of(&body["error"]);
            p.error.set(if e == "no_permission" {
                tr("Telefonda Konrul'a SMS izni verilmemiş. Telefondaki Konrul'dan izin verin.")
            } else {
                e
            });
        }
        "contacts.results" => {
            if str_of(&body["query"]) != *p.contact_query.borrow() {
                return;
            }
            p.contact_results.set(contacts_of(body));
        }
        "contacts.page" => {
            if peer_id != *p.contacts_peer.borrow()
                || str_of(&body["query"]) != *p.contacts_query.borrow()
                || body["offset"].as_i64().unwrap_or(-1) != *p.contacts_offset.borrow()
            {
                return;
            }
            p.contacts_loading.set(false);
            if str_of(&body["error"]) == "no_permission" {
                p.contacts_error.set(tr("Telefonda Konrul'a rehber izni verilmemiş."));
                p.contacts_more.set(false);
                return;
            }
            p.contacts_error.set(String::new());
            let mut all = p.contacts.peek();
            all.extend(contacts_of(body));
            p.contacts.set(all);
            *p.contacts_offset.borrow_mut() = body["next_offset"].as_i64().unwrap_or(0);
            p.contacts_more.set(body["has_more"].as_bool().unwrap_or(false));
        }
        "calls.log" => {
            if peer_id != *p.calls_peer.borrow() || body["offset"].as_i64().unwrap_or(-1) != *p.calls_offset.borrow() {
                return;
            }
            let mut all = p.calls.peek();
            all.extend(body["calls"].as_array().into_iter().flatten().map(|c| CallEntry {
                number: str_of(&c["number"]),
                name: str_of(&c["name"]),
                r#type: str_of(&c["type"]),
                date: c["date"].as_i64().unwrap_or(0),
                duration: c["duration"].as_i64().unwrap_or(0),
            }));
            p.calls.set(all);
            *p.calls_offset.borrow_mut() = body["next_offset"].as_i64().unwrap_or(0);
            p.calls_more.set(body["has_more"].as_bool().unwrap_or(false));
            p.calls_loading.set(false);
            p.calls_error.set(String::new());
        }
        "calls.error" => {
            p.calls_loading.set(false);
            p.calls_more.set(false);
            let e = str_of(&body["error"]);
            p.calls_error.set(if e == "no_permission" {
                tr("Telefonda Konrul'a arama izinleri verilmemiş. Telefondaki Konrul'dan izin verin.")
            } else {
                e
            });
        }
        "call.dial_result" => s.notice(if body["ok"].as_bool().unwrap_or(false) {
            fill(&tr("{} telefondan aranıyor"), &[str_of(&body["number"])])
        } else if str_of(&body["error"]) == "no_permission" {
            tr("Telefonda arama izni yok")
        } else {
            tr("Aranamadı")
        }),
        // (the rest: state.rs' app_message asks the other modules first: calls, apps, files, gallery, media, battery…)
        "sms.marked" => {
            // (told once: marking read needs advanced mode on the phone, unless it is the default SMS app)
            thread_local!(static TOLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
            if !body["ok"].as_bool().unwrap_or(false) && !TOLD.with(|t| t.replace(true)) {
                s.notice(tr("Telefonda okundu olarak işaretlenemedi: bunun için telefonda gelişmiş modu açın"));
            }
        }
        _ => {}
    })
}

impl App {
    pub fn call_log(&self) -> Vec<CallEntry> {
        PHONE.with(|p| p.calls.value())
    }
    pub fn call_log_loading(&self) -> bool {
        PHONE.with(|p| p.calls_loading.value())
    }
    pub fn call_log_has_more(&self) -> bool {
        PHONE.with(|p| p.calls_more.value())
    }
    pub fn calls_error(&self) -> String {
        PHONE.with(|p| p.calls_error.value())
    }
    pub fn request_call_log(&self) {
        let phone = with(sms_phone_id);
        PHONE.with(|p| {
            *p.calls_peer.borrow_mut() = phone.clone();
            *p.calls_offset.borrow_mut() = 0;
            p.calls.set(Vec::new());
            p.calls_more.set(false);
            p.calls_error.set(String::new());
            p.calls_loading.set(!phone.is_empty());
        });
        if !phone.is_empty() {
            core_link::send_app_message(phone, "calls.log_request", json!({ "offset": 0 }));
        }
    }
    pub fn load_more_call_log(&self) {
        let (peer, offset) = PHONE.with(|p| {
            if p.calls_peer.borrow().is_empty() || p.calls_loading.peek() || !p.calls_more.peek() {
                return (String::new(), 0);
            }
            p.calls_loading.set(true);
            (p.calls_peer.borrow().clone(), *p.calls_offset.borrow())
        });
        if !peer.is_empty() {
            core_link::send_app_message(peer, "calls.log_request", json!({ "offset": offset }));
        }
    }
    pub fn phone_contacts(&self) -> Vec<ContactMatch> {
        PHONE.with(|p| p.contacts.value())
    }
    pub fn phone_contacts_loading(&self) -> bool {
        PHONE.with(|p| p.contacts_loading.value())
    }
    pub fn phone_contacts_has_more(&self) -> bool {
        PHONE.with(|p| p.contacts_more.value())
    }
    pub fn phone_contacts_error(&self) -> String {
        PHONE.with(|p| p.contacts_error.value())
    }
    pub fn request_contacts(&self, query: &str) {
        let phone = with(sms_phone_id);
        PHONE.with(|p| {
            *p.contacts_query.borrow_mut() = query.to_string();
            *p.contacts_peer.borrow_mut() = phone.clone();
            *p.contacts_offset.borrow_mut() = 0;
            p.contacts.set(Vec::new());
            p.contacts_more.set(false);
            p.contacts_error.set(String::new());
            p.contacts_loading.set(!phone.is_empty());
        });
        if !phone.is_empty() {
            core_link::send_app_message(phone, "contacts.list", json!({ "query": query, "offset": 0 }));
        }
    }
    pub fn load_more_contacts(&self) {
        let (peer, query, offset) = PHONE.with(|p| {
            if p.contacts_peer.borrow().is_empty() || p.contacts_loading.peek() || !p.contacts_more.peek() {
                return (String::new(), String::new(), 0);
            }
            p.contacts_loading.set(true);
            (p.contacts_peer.borrow().clone(), p.contacts_query.borrow().clone(), *p.contacts_offset.borrow())
        });
        if !peer.is_empty() {
            core_link::send_app_message(peer, "contacts.list", json!({ "query": query, "offset": offset }));
        }
    }
    /// Calls a number from the phone (it dials; the call goes on there).
    pub fn dial(&self, number: &str) {
        if !number.is_empty() {
            with(|s| phone_ask(s, "call.dial", json!({ "number": number })));
        }
    }
    pub fn sms_phone(&self) -> String {
        with(|s| {
            s.peers.value();
            sms_phone_id(s)
        })
    }
    pub fn sms_threads(&self) -> Vec<SmsThread> {
        PHONE.with(|p| p.threads.value())
    }
    pub fn sms_open_thread(&self) -> Option<SmsThread> {
        PHONE.with(|p| p.open.value())
    }
    pub fn sms_messages(&self) -> Vec<SmsMessage> {
        PHONE.with(|p| p.messages.value())
    }
    pub fn sms_error(&self) -> String {
        PHONE.with(|p| p.error.value())
    }
    pub fn sms_loading(&self) -> bool {
        PHONE.with(|p| p.loading.value())
    }
    pub fn request_sms_threads(&self) {
        with(|s| sms_ask(s, "sms.threads_request", json!({})))
    }
    pub fn open_sms_thread(&self, thread: SmsThread) {
        with(|s| {
            PHONE.with(|p| {
                p.open.set(Some(thread.clone()));
                // Read here: its badge goes, and the phone marks it read too.
                if thread.unread > 0 {
                    let mut list = p.threads.peek();
                    for t in list.iter_mut().filter(|t| t.thread_id == thread.thread_id) {
                        t.unread = 0;
                    }
                    p.threads.set(list);
                    phone_ask(
                        s,
                        "sms.mark_read",
                        json!({ "thread_id": thread.thread_id, "address": thread.address, "name": thread.name }),
                    );
                }
                p.messages.set(Vec::new());
            });
            sms_ask(s, "sms.thread_request", json!({ "thread_id": thread.thread_id }));
        })
    }
    pub fn close_sms_thread(&self) {
        PHONE.with(|p| {
            p.open.set(None);
            p.messages.set(Vec::new());
        })
    }
    pub fn send_sms(&self, address: &str, text: &str) {
        if address.is_empty() || text.is_empty() {
            return;
        }
        with(|s| sms_ask(s, "sms.send", json!({ "address": address, "text": text })));
        // Shown at once; the phone's own record replaces it when the conversation is asked again.
        PHONE.with(|p| {
            let mut list = p.messages.peek();
            list.push(SmsMessage { id: -1, body: text.into(), date: super::state::now_ms(), outgoing: true, ..Default::default() });
            p.messages.set(list);
        })
    }
    pub fn sms_picture(&self, part: i64) -> Option<ImageBitmap> {
        let got = PHONE.with(|p| p.pictures.value().get(&part).cloned());
        if got.is_none() && PHONE.with(|p| p.pictures_asked.borrow_mut().insert(part)) {
            with(|s| phone_ask(s, "sms.part_request", json!({ "part": part })));
        }
        got
    }
    pub fn open_sms_picture(&self, part: i64) {
        with(|s| phone_ask(s, "sms.part_request", json!({ "part": part, "full": true })))
    }
    pub fn contact_results(&self) -> Vec<ContactMatch> {
        PHONE.with(|p| p.contact_results.value())
    }
    pub fn search_contacts(&self, query: &str) {
        PHONE.with(|p| *p.contact_query.borrow_mut() = query.to_string());
        if query.is_empty() {
            return PHONE.with(|p| p.contact_results.set(Vec::new()));
        }
        with(|s| phone_ask(s, "contacts.search", json!({ "query": query })));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_decodes() {
        assert_eq!(super::base64("S29ucnVs"), b"Konrul");
        assert_eq!(super::base64("S29u\ncnVsIQ=="), b"Konrul!");
    }
}
