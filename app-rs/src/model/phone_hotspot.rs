//! The phone's own Wi-Fi network (Android's local-only hotspot: a WPA2/WPA3 network whose name and password Android
//! makes up, without internet) for a computer that shares no network with it (the C++ app's openPhoneNetwork and
//! its polling): opened and closed in Kotlin's PhoneNetwork, its state asked every 300 ms while it opens or is open.
//! A computer joins it with phone_network.rs.

use super::types::PhoneNetworkInfo;
use super::App;
use crate::i18n::tr;
use kompoz::prelude::*;
use std::cell::Cell;

thread_local! {
    static NET: MutableState<PhoneNetworkInfo> = mutable_state_of(PhoneNetworkInfo::default());
    static POLLING: Cell<bool> = const { Cell::new(false) };
    static POLLED: Cell<i64> = const { Cell::new(0) };
}

/// Kotlin's "state\tssid\tpassword\terror" (0 closed, 1 opening, 2 open, 3 failed).
fn snapshot() -> String {
    #[cfg(target_os = "android")]
    return crate::android::bridge::call_string("MainActivity", "phoneNetwork", &[]).unwrap_or_default();
    #[cfg(not(target_os = "android"))]
    String::new()
}

fn escape(v: &str) -> String {
    let mut out = String::new();
    for c in v.chars() {
        if matches!(c, '\\' | ';' | ',' | ':' | '"') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn info_of(snapshot: &str) -> PhoneNetworkInfo {
    let mut parts = snapshot.split('\t');
    let state = parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let (ssid, password, error) =
        (parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or_default());
    let mut info = PhoneNetworkInfo { state, ..Default::default() };
    if state == 3 {
        info.error = tr(match error {
            "permission" => "Yakındaki Wi-Fi cihazları izni verilmedi.",
            "location" => "Konum izni verilmedi ya da konum kapalı.",
            "tethering" => "Telefonun kendi hotspot'u açık; önce onu kapatın.",
            "disallowed" => "Bu telefonda hotspot açmaya izin verilmiyor.",
            "channel" => "Uygun bir Wi-Fi kanalı bulunamadı.",
            "busy" => "Ağ zaten açılıyor; biraz bekleyin.",
            _ => "Telefon ağı açamadı.",
        });
    }
    if state == 2 {
        info.qr = format!("WIFI:T:WPA;S:{};P:{};;", escape(&ssid), escape(&password));
        info.ssid = ssid;
        info.password = password;
    }
    info
}

/// The pump's look while the network opens, is open or closes.
pub(super) fn tick() {
    if !POLLING.with(Cell::get) {
        return;
    }
    let now = super::state::now_ms();
    if now - POLLED.with(Cell::get) <= 300 {
        return;
    }
    POLLED.with(|p| p.set(now));
    let info = info_of(&snapshot());
    if info.state == 0 || info.state == 3 {
        POLLING.with(|p| p.set(false));
    }
    NET.with(|n| {
        if n.peek() != info {
            n.set(info);
        }
    });
}

impl App {
    pub fn phone_network(&self) -> PhoneNetworkInfo {
        NET.with(|n| n.value())
    }
    pub fn open_phone_network(&self) {
        NET.with(|n| n.set(PhoneNetworkInfo { state: 1, ..Default::default() }));
        POLLING.with(|p| p.set(true));
        POLLED.with(|p| p.set(0));
        #[cfg(target_os = "android")]
        crate::android::bridge::call_void("MainActivity", "startPhoneNetwork", &[]);
    }
    pub fn close_phone_network(&self) {
        #[cfg(target_os = "android")]
        crate::android::bridge::call_void("MainActivity", "stopPhoneNetwork", &[]);
        POLLING.with(|p| p.set(true)); // (until it says closed)
        POLLED.with(|p| p.set(0));
        NET.with(|n| n.set(PhoneNetworkInfo::default()));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn open_network_and_its_qr() {
        let i = super::info_of("2\tAndroid;X\tp:w\t");
        assert_eq!(i.ssid, "Android;X");
        assert_eq!(i.qr, r"WIFI:T:WPA;S:Android\;X;P:p\:w;;");
        assert_eq!(super::info_of("3\t\t\tbusy").error, "Ağ zaten açılıyor; biraz bekleyin.");
    }
}
