//! The app's state over the core, as the C++ app's `App` (app_state.hpp): the same methods under Rust's names, so
//! the screens' Kotlin moves as it is. `App` is a cheap handle; copies share one state.

pub mod types;
pub mod state;
pub mod settings;
mod phone;
mod device_files;
mod phone_apps;
mod phone_status;
mod call;
pub mod share;
mod phone_network;
mod phone_hotspot;
mod computer_network;
mod updates;
mod remote;
mod gamepad_rule;
mod screen;
mod desktop_share;
mod cloud;
mod notify;
mod transfer_notes;
mod permissions;
pub mod phone_serve;
mod remote_phone;
pub use remote_phone::mic_sound;
pub use permissions::{needs_background_autostart_settings, open_background_autostart_settings, request_battery_exemption};
mod paste;
mod clipboard_sync;
mod serve_files;
mod media_info;
mod preview_stream;
mod folder_sync;
pub mod api;
mod app_relay;
mod fling;
pub mod advanced;
mod phone_audio;
pub mod desktop_view;
pub use desktop_view::{desktop_key, desktop_keys, desktop_modifiers, desktop_point, desktop_scroll, desktop_text};
mod shortcuts;
mod update_install;
pub use notify::{notification_action, set_app_foreground};
pub use cloud::*;
pub use desktop_share::desktop_request_text;
pub use screen::{screen_scroll, swipe_body, touch_body};
pub use phone_apps::{app_key, app_scroll, app_touch, text_body};
pub use updates::*;
pub use settings::{app_version, can_start_at_login, open_release_notes, set_start_at_login, start_at_login, whats_new_items, WhatsNewItem};

pub use types::*;
use kompoz::prelude::*;
use kompoz::runtime::KotlinProperties;

/// The app's state (one per process).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct App;

/// The tray panel's request to show itself where it was clicked.
#[derive(Clone, PartialEq, Debug, Default, KotlinProperties)]
pub struct PanelRequest {
    pub serial: i32,
    pub x: i32,
    pub y: i32,
}

/// A gamepad session's theme (gamepad_art.hpp).
#[derive(Clone, PartialEq, Debug, KotlinProperties)]
pub struct GameTheme {
    pub app: i64,
    pub name: String,
    pub colors: Vec<u32>,
    pub grid: Vec<u32>,
    pub warm: f32,
    pub sat: f32,
    pub contrast: f32,
    pub angle: f32,
    pub mood: bool,
    pub seed: i64,
}

impl Default for GameTheme {
    fn default() -> Self {
        Self { app: 0, name: String::new(), colors: vec![], grid: vec![], warm: 0.0, sat: 0.0, contrast: 0.0, angle: 45.0, mood: false, seed: 0 }
    }
}

impl Transfer {
    pub fn fraction(&self) -> f32 {
        if self.total > 0 { (self.done as f64 / self.total as f64) as f32 } else if self.completed { 1.0 } else { 0.0 }
    }
    pub fn active(&self) -> bool {
        !self.completed && self.error.is_empty()
    }
}

impl FileRecord {
    pub fn name(&self) -> String {
        if !self.display_name.is_empty() {
            return self.display_name.clone();
        }
        self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path).to_string()
    }
    pub fn is_uri(&self) -> bool {
        self.path.starts_with("content://")
    }
}

impl SmsThread {
    pub fn title(&self) -> String {
        if self.name.is_empty() { self.address.clone() } else { self.name.clone() }
    }
}

impl IncomingCall {
    pub fn title(&self) -> String {
        if !self.name.is_empty() { self.name.clone() } else if !self.number.is_empty() { self.number.clone() } else { "Bilinmeyen numara".into() }
    }
}

impl ActiveCall {
    pub fn title(&self) -> String {
        if !self.name.is_empty() { self.name.clone() } else if !self.number.is_empty() { self.number.clone() } else { "Arama".into() }
    }
}

impl CallEntry {
    pub fn title(&self) -> String {
        if self.name.is_empty() { self.number.clone() } else { self.name.clone() }
    }
}

/// A size as people read it: "3.4 MB".
pub fn human_size(bytes: i64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", UNITS[u]) }
}

/// The running transfers and the latest `finished` finished ones.
pub fn recent_transfers(all: &[Transfer], finished: i32) -> Vec<Transfer> {
    let mut done = all.iter().filter(|t| !t.active()).count() as i64;
    let mut out = Vec::new();
    for t in all {
        let keep = t.active() || done <= finished as i64;
        if !t.active() {
            done -= 1;
        }
        if keep {
            out.push(t.clone());
        }
    }
    out
}

/// "14:05" for ms since the epoch, in the local time zone.
pub fn clock_time(ms: i64) -> String {
    #[cfg(unix)]
    {
        let t: libc::time_t = (ms / 1000) as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { !libc::localtime_r(&t, &mut tm).is_null() } {
            return format!("{:02}:{:02}", tm.tm_hour, tm.tm_min);
        }
    }
    let s = ms / 1000;
    format!("{:02}:{:02}", (s / 3600) % 24, (s / 60) % 60)
}

/// Whether the gamepad's udev rule can be set up here (Linux).
pub fn can_install_gamepad_rule() -> bool {
    gamepad_rule::supported()
}

/// A synced folder's line: syncing, what went wrong, or when it last went through.
pub fn sync_line(p: &SyncPair) -> String {
    if p.busy {
        return crate::tr("Eşitleniyor…");
    }
    if !p.status.is_empty() {
        return p.status.clone();
    }
    if p.last == 0 {
        return crate::tr("Henüz eşitlenmedi");
    }
    crate::i18n::fill(&crate::tr("Son eşitleme {}"), &[crate::files::short_date(p.last)])
}
