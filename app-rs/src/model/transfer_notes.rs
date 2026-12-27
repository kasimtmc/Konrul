//! Android: files going to a paired device as a system notification (the C++ app's updateTransferNotes, Kotlin's
//! TransferNotifications): shown once a transfer has run 1.5 s, kept up to date as its percent changes, its last
//! word as it ends; İptal on it cancels the transfer. Looked at on each pump (android/natives.rs, every 50 ms).

#![cfg(target_os = "android")]

use super::human_size;
use super::state::with;
use crate::android::bridge::{self, Arg};
use crate::i18n::{tr, trs};
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

#[derive(Default)]
struct Note {
    seen_at: Option<Instant>,
    percent: i32,
    shown: bool,
    ended: bool,
}

thread_local! {
    static NOTES: RefCell<HashMap<String, Note>> = RefCell::new(HashMap::new());
}

fn show(id: &str, title: &str, text: &str, percent: i32, ended: bool) {
    bridge::call_void(
        "TransferNotifications",
        "show",
        &[Arg::Str(id), Arg::Str(title), Arg::Str(text), Arg::Int(percent), Arg::Bool(ended)],
    );
}

fn hide(id: &str) {
    bridge::call_void("TransferNotifications", "hide", &[Arg::Str(id)]);
}

pub(super) fn update() {
    for id in bridge::call_strings("TransferNotifications", "takeCancelled", &[]) {
        super::App.cancel_transfer(&id);
    }
    let (list, names) = with(|s| {
        let list = s.transfers.peek();
        let names: HashMap<String, String> = list.iter().map(|t| (t.peer_id.clone(), s.peer_name_of(&t.peer_id, ""))).collect();
        (list, names)
    });
    let now = Instant::now();
    NOTES.with(|notes| {
        let mut notes = notes.borrow_mut();
        for t in list.iter().filter(|t| !t.incoming) {
            let n = notes.entry(t.id.clone()).or_insert_with(|| Note { percent: -2, ..Default::default() });
            let seen = *n.seen_at.get_or_insert(now);
            let name = names.get(&t.peer_id).cloned().unwrap_or_default();
            let files = if t.file_count == 1 { tr("1 dosya") } else { trs("{} dosya", &[&t.file_count.to_string()]) };
            if t.active() {
                if !n.shown && now.duration_since(seen).as_millis() < 1500 {
                    continue;
                }
                let percent = if t.waiting || t.total <= 0 { -1 } else { (t.fraction() * 100.0) as i32 };
                if n.shown && percent == n.percent {
                    continue;
                }
                let text = if t.waiting {
                    tr("Karşı cihazın onayı bekleniyor")
                } else {
                    format!("{files} · {} / {} · %{percent}", human_size(t.done), human_size(t.total))
                };
                show(&t.id, &trs("{} cihazına gönderiliyor", &[&name]), &text, percent, false);
                n.shown = true;
                n.percent = percent;
            } else if n.shown && !n.ended {
                n.ended = true;
                if t.completed {
                    show(&t.id, &trs("{} cihazına gönderildi", &[&name]), &files, 100, true);
                } else if t.error == tr("İptal edildi") {
                    hide(&t.id); // (the user cancelled it: nothing to say)
                } else {
                    show(&t.id, &trs("{} cihazına gönderilemedi", &[&name]), &t.error, -1, true);
                }
            }
        }
        // Transfers gone from the list (cleared): their notifications too.
        notes.retain(|id, n| {
            let present = list.iter().any(|t| &t.id == id);
            if !present && n.shown && !n.ended {
                hide(id);
            }
            present
        });
    });
}
