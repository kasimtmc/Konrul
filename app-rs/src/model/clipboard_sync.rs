//! This computer's copies sent by themselves to its trusted devices (the C++ app's App::syncClipboard,
//! sendToTrusted, answerPasswordSend): each change of the clipboard (the window's ClipboardChangedEffect) goes to the
//! paired devices online that are trusted and take the clipboard (each one's setting, else Settings'). A copied
//! password (marked sensitive by the app it came from) goes only after a yes, asked in the window and a notification,
//! while "password privacy" is on.

use super::state::{with, State};
use super::App;
use crate::core_link;
use kompoz::prelude::*;
use std::cell::RefCell;

thread_local! {
    static PENDING: MutableState<bool> = mutable_state_of(false);
    static PASSWORD: RefCell<String> = RefCell::new(String::new());
}

fn takes(p: &super::types::Peer) -> bool {
    p.paired && p.online && p.auto_accept && super::settings::device_flag(&p.id, "clipboard")
}

/// `text` to every trusted device that takes the clipboard (remembered in its history).
fn send_to_trusted(s: &State, text: &str, sensitive: bool) {
    for p in s.peers.peek() {
        if takes(&p) {
            core_link::send_clipboard(p.id.clone(), text.to_string(), sensitive);
            s.remember_clipboard(&p.id, text, false, sensitive);
        }
    }
}

impl App {
    /// The clipboard changed to `text` (`sensitive`: a password manager's): sent on, or a password's yes asked.
    pub fn sync_clipboard(&self, text: &str, sensitive: bool) {
        with(|s| {
            {
                let mut c = s.clip.borrow_mut();
                if text.is_empty() || text == c.last || !s.ready.peek() {
                    return;
                }
                c.last = text.to_string();
                c.last_sensitive = sensitive;
            }
            if !s.peers.peek().iter().any(takes) {
                return;
            }
            if sensitive && App.password_privacy() {
                PASSWORD.with(|p| *p.borrow_mut() = text.to_string());
                PENDING.with(|p| p.set(true));
                super::notify::password();
                return;
            }
            send_to_trusted(s, text, sensitive);
        })
    }
    /// A copied password waits for its yes.
    pub fn password_pending(&self) -> bool {
        PENDING.with(|p| p.value())
    }
    /// Its answer (the window's or the notification's; the later one does nothing).
    pub fn answer_password_send(&self, send: bool) {
        if !PENDING.with(|p| p.peek()) {
            return;
        }
        PENDING.with(|p| p.set(false));
        super::notify::password_answered();
        let text = PASSWORD.with(|p| std::mem::take(&mut *p.borrow_mut()));
        if send && !text.is_empty() {
            with(|s| send_to_trusted(s, &text, true));
        }
    }
}
