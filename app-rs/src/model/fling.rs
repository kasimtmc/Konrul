//! Fling (the C++ app's fling, flingFiles, flingText, flingPendingShare, setFlingEnabled, updateFlingListening): the
//! phone flicked towards a computer sends what is shared or copied to the fling target (api.rs's fling_target_of: of
//! the paired computers online that take flings, the last one used, else the only one). Kotlin's FlingDetector
//! listens only while there is a target; ForegroundContent sends what a gallery or plyGround's app shows.
//! A computer has none of this.

use super::state::{with, State};
use super::App;
use crate::i18n::{tr, trs};
use kompoz::prelude::*;
use std::cell::Cell;

#[cfg(target_os = "android")]
use crate::android::bridge::{call_bool, call_void, Arg};

thread_local! {
    static ON: MutableState<bool> = mutable_state_of(kotlin_bool("flingEnabled"));
    static MEDIA: MutableState<bool> = mutable_state_of(false);
    static LISTENING: Cell<bool> = const { Cell::new(false) };
}

fn kotlin_bool(method: &'static str) -> bool {
    #[cfg(target_os = "android")]
    return call_bool("MainActivity", method, &[]);
    #[cfg(not(target_os = "android"))]
    {
        let _ = method;
        false
    }
}

/// Fling's own switch (Settings'): the default for a computer without its own.
pub(super) fn on() -> bool {
    ON.with(|o| o.peek())
}

/// Listening while a computer takes flings (the paired devices or their settings changed).
pub(super) fn update(target: &str) {
    let listen = !target.is_empty();
    if LISTENING.with(|l| l.replace(listen)) != listen {
        #[cfg(target_os = "android")]
        call_void("MainActivity", "setFlingActive", &[Arg::Bool(listen)]);
    }
}

/// The permissions' look (permissions.rs's tick): media access, for a gallery's photo.
pub(super) fn refresh() {
    let media = kotlin_bool("flingMediaGranted");
    MEDIA.with(|m| {
        if m.peek() != media {
            m.set(media);
        }
    });
}

fn target(s: &State) -> String {
    super::api::fling_target(s)
}

fn name_of(s: &State, id: &str) -> String {
    s.peers.peek().iter().find(|p| p.id == id).map(|p| s.peer_name_of(&p.id, &p.name)).unwrap_or_default()
}

impl App {
    pub fn can_fling(&self) -> bool {
        kotlin_bool("flingAvailable")
    }
    pub fn fling_enabled(&self) -> bool {
        ON.with(|o| o.value())
    }
    pub fn fling_media_access(&self) -> bool {
        MEDIA.with(|m| m.value())
    }
    pub fn request_fling_media_access(&self) {
        #[cfg(target_os = "android")]
        call_void("MainActivity", "requestFlingMedia", &[]);
    }
    pub fn set_fling_enabled(&self, on: bool) {
        #[cfg(target_os = "android")]
        call_void("MainActivity", "setFlingEnabled", &[Arg::Bool(on)]);
        ON.with(|o| o.set(on));
        with(super::api::devices_changed); // (the computers without their own setting follow it)
    }
    /// Flung (FlingDetector): what is shared, else the copied text, to the target.
    pub fn fling(&self, clipboard_text: &str) -> bool {
        let (to, name) = with(|s| {
            let to = target(s);
            let name = name_of(s, &to);
            (to, name)
        });
        if to.is_empty() {
            with(|s| s.notice(tr("Fırlatma için çevrimiçi bir bilgisayar yok")));
            return false;
        }
        let files = self.share();
        if !files.is_empty() {
            self.cancel_share();
            let n = files.len();
            self.send_files(&to, files);
            with(|s| s.notice(trs("{} dosya {} cihazına fırlatıldı", &[&n.to_string(), &name])));
            true
        } else if !clipboard_text.is_empty() {
            self.send_clipboard(&to, clipboard_text);
            true
        } else {
            with(|s| s.notice(tr("Gönderilecek bir şey yok: dosya paylaşın ya da metin kopyalayın")));
            false
        }
    }
    pub fn fling_pending_share(&self) -> String {
        let files = self.share();
        if files.is_empty() {
            return String::new();
        }
        self.cancel_share();
        self.fling_files(files)
    }
    /// What a gallery or a plyGround app shows, flung: the note to show.
    pub fn fling_files(&self, paths: Vec<String>) -> String {
        let (to, name) = with(|s| {
            let to = target(s);
            let name = name_of(s, &to);
            (to, name)
        });
        if to.is_empty() {
            return tr("Fırlatma için çevrimiçi bir bilgisayar yok");
        }
        if paths.is_empty() {
            return tr("Gönderilecek dosya okunamadı");
        }
        let message = trs("{} dosya {} cihazına fırlatıldı", &[&paths.len().to_string(), &name]);
        self.send_files(&to, paths);
        with(|s| s.notice(message.clone()));
        message
    }
    pub fn fling_text(&self, text: &str) -> String {
        let (to, name) = with(|s| {
            let to = target(s);
            let name = name_of(s, &to);
            (to, name)
        });
        if to.is_empty() {
            return tr("Fırlatma için çevrimiçi bir bilgisayar yok");
        }
        if text.is_empty() {
            return String::new();
        }
        self.send_clipboard(&to, text);
        trs("Metin {} cihazının panosuna gönderildi", &[&name])
    }
}
