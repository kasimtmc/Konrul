//! This computer's own Wi-Fi network (without internet) for a phone that shares no network with it — the
//! other way round of phone_hotspot.rs and phone_network.rs: the computer opens a WPA2 network with a name
//! and password made up here, shows them and a Wi-Fi QR code; Konrul on the phone joins it for Konrul alone
//! (Android's WifiNetworkSpecifier, the phone's internet left on its own networks) and reaches the computer
//! at the network's gateway.
//!
//! Linux: NetworkManager's access point ("ipv4.method shared": its DHCP server); the Wi-Fi card leaves its own
//! network meanwhile (one card is one network for NetworkManager). Windows: Wi-Fi Direct's legacy access point
//! alone (WiFiDirectAdvertisementPublisher's LegacySettings: a WPA2 network, its own DHCP server, the computer's
//! network kept), not discoverable as a Wi-Fi Direct device and taking no Wi-Fi Direct (WPS) connections.
//!
//! On the phone (Android): the join, asked of Kotlin's ComputerNetwork; once joined, the node's socket is tied
//! to that network (android_setsocknetwork, its port unchanged) and the computer reached at the gateway.

use super::types::{JoinNetworkInfo, PhoneNetworkInfo};
use super::App;
use crate::i18n::{fill, tr};
use kompoz::prelude::*;
use std::cell::Cell;

thread_local! {
    /// This computer's network (desktop): 0 closed, 1 opening, 2 open, 3 failed.
    static NET: MutableState<PhoneNetworkInfo> = mutable_state_of(PhoneNetworkInfo::default());
    static CAN_OPEN: Cell<Option<bool>> = const { Cell::new(None) };
    /// A computer's network joined (Android): 0 none, 1 joining, 2 reaching the computer, 3 joined, 4 failed.
    static JOIN: MutableState<JoinNetworkInfo> = mutable_state_of(JoinNetworkInfo::default());
    static POLLING: Cell<bool> = const { Cell::new(false) };
    static POLLED: Cell<i64> = const { Cell::new(0) };
}

/// NetworkManager's profile of the network (removed on close, and before each open).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const PROFILE: &str = "Konrul network";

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

/// The Wi-Fi QR code's text ("WIFI:T:WPA;S:<name>;P:<password>;;").
pub(super) fn qr_text(ssid: &str, password: &str) -> String {
    format!("WIFI:T:WPA;S:{};P:{};;", escape(ssid), escape(password))
}

/// A Wi-Fi QR code's name and password (the phone reads the computer's code with it).
pub fn parse_qr(text: &str) -> Option<(String, String)> {
    let body = text.strip_prefix("WIFI:")?;
    let (mut ssid, mut password) = (None, String::new());
    let mut field = String::new();
    let mut chars = body.chars();
    let take = |field: &str, ssid: &mut Option<String>, password: &mut String| {
        if let Some(v) = field.strip_prefix("S:") {
            *ssid = Some(v.to_string());
        } else if let Some(v) = field.strip_prefix("P:") {
            *password = v.to_string();
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\\' => field.extend(chars.next()),
            ';' => {
                take(&field, &mut ssid, &mut password);
                field.clear();
            }
            _ => field.push(c),
        }
    }
    take(&field, &mut ssid, &mut password);
    ssid.filter(|s| !s.is_empty()).map(|s| (s, password))
}

/// A name and password made up for one opening: "Konrul-" and four letters, twelve letters and digits (no
/// look-alikes: the password may be typed by hand).
#[cfg_attr(target_os = "android", allow(dead_code))]
fn made_up() -> (String, String) {
    use rand::Rng;
    const LETTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
    const CHARS: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut rng = rand::rng();
    let name: String = (0..4).map(|_| LETTERS[rng.random_range(0..LETTERS.len())] as char).collect();
    let password: String = (0..12).map(|_| CHARS[rng.random_range(0..CHARS.len())] as char).collect();
    (format!("Konrul-{name}"), password)
}

// ---- Linux: NetworkManager ----

#[cfg(target_os = "linux")]
mod nm {
    use std::process::Command;

    fn nmcli(args: &[&str]) -> (i32, String) {
        match Command::new("nmcli").args(args).env("LC_ALL", "C").output() {
            Ok(out) => {
                let mut text = String::from_utf8_lossy(&out.stdout).to_string();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                (out.status.code().unwrap_or(-1), text)
            }
            Err(_) => (-1, String::new()),
        }
    }

    fn last_line(text: &str) -> String {
        let line = text.lines().filter(|l| !l.is_empty()).last().unwrap_or_default();
        line.strip_prefix("Error: ").unwrap_or(line).to_string()
    }

    /// The first Wi-Fi card that can be an access point.
    fn ap_device() -> Option<String> {
        let (status, out) = nmcli(&["-t", "-f", "DEVICE,TYPE", "device"]);
        if status != 0 {
            return None;
        }
        out.lines()
            .filter_map(|l| l.rsplit_once(':'))
            .filter(|(_, kind)| *kind == "wifi")
            .map(|(dev, _)| dev.replace("\\:", ":"))
            .find(|dev| {
                let (s, ap) = nmcli(&["-g", "WIFI-PROPERTIES.AP", "device", "show", dev]);
                s == 0 && ap.trim() == "yes"
            })
    }

    pub(super) fn can_open() -> bool {
        // (asked once at the start: a network left open by a Konrul that ended is closed, useless without it)
        close();
        ap_device().is_some()
    }

    pub(super) fn close() {
        let (status, out) = nmcli(&["-t", "-f", "NAME,UUID", "connection", "show"]);
        if status != 0 {
            return;
        }
        for line in out.lines() {
            if let Some((name, uuid)) = line.rsplit_once(':') {
                if name.replace("\\:", ":") == super::PROFILE {
                    nmcli(&["connection", "delete", "uuid", uuid]);
                }
            }
        }
    }

    /// Opens the network (off the UI thread); why not, if not.
    pub(super) fn open(ssid: &str, password: &str) -> Result<(), String> {
        let Some(device) = ap_device() else {
            return Err("no Wi-Fi card that can be an access point (NetworkManager)".into());
        };
        close();
        // (the password goes on nmcli's command line: it is this network's, made up for this opening, and the
        // network has no internet of its own)
        let (status, out) = nmcli(&[
            "connection", "add", "type", "wifi", "ifname", &device, "con-name", super::PROFILE, "autoconnect", "no",
            "ssid", ssid, "mode", "ap", "802-11-wireless.band", "bg", "ipv4.method", "shared", "ipv6.method",
            "disabled", "wifi-sec.key-mgmt", "wpa-psk", "wifi-sec.proto", "rsn", "wifi-sec.pairwise", "ccmp",
            "wifi-sec.group", "ccmp", "wifi-sec.psk", password,
        ]);
        if status != 0 {
            return Err(last_line(&out));
        }
        let (status, out) = nmcli(&["--wait", "30", "connection", "up", "id", super::PROFILE]);
        if status != 0 {
            close();
            return Err(last_line(&out));
        }
        Ok(())
    }
}

// ---- Windows: Wi-Fi Direct's legacy access point ----

#[cfg(windows)]
mod wfd {
    use std::sync::mpsc;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// The thread holding the publisher: told to stop by dropping (or sending on) this.
    static STOP: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);

    pub(super) fn can_open() -> bool {
        windows::Devices::WiFiDirect::WiFiDirectAdvertisementPublisher::new().is_ok()
    }

    pub(super) fn close() {
        if let Some(stop) = STOP.lock().unwrap().take() {
            let _ = stop.send(());
        }
    }

    pub(super) fn open(ssid: &str, password: &str) -> Result<(), String> {
        close();
        let (ssid, password) = (ssid.to_string(), password.to_string());
        let (started_tx, started_rx) = mpsc::channel::<Result<(), String>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            use windows::core::HSTRING;
            use windows::Devices::WiFiDirect::*;
            use windows::Security::Credentials::PasswordCredential;
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let publisher = (|| -> windows::core::Result<WiFiDirectAdvertisementPublisher> {
                let publisher = WiFiDirectAdvertisementPublisher::new()?;
                let advertisement = publisher.Advertisement()?;
                // (only the legacy access point, a WPA2 network with its password: not discoverable as a Wi-Fi Direct
                // device, and with no connection listener no Wi-Fi Direct device (WPS) can connect)
                advertisement.SetListenStateDiscoverability(WiFiDirectAdvertisementListenStateDiscoverability::None)?;
                let legacy = advertisement.LegacySettings()?;
                legacy.SetIsEnabled(true)?;
                legacy.SetSsid(&HSTRING::from(ssid.as_str()))?;
                let credential = PasswordCredential::new()?;
                credential.SetPassword(&HSTRING::from(password.as_str()))?;
                legacy.SetPassphrase(&credential)?;
                publisher.Start()?;
                Ok(publisher)
            })();
            let publisher = match publisher {
                Ok(p) => p,
                Err(e) => {
                    let _ = started_tx.send(Err(e.message().to_string()));
                    return;
                }
            };
            // (Start is asynchronous: its status says when it is up, or that it was aborted)
            let since = Instant::now();
            loop {
                match publisher.Status() {
                    Ok(WiFiDirectAdvertisementPublisherStatus::Started) => {
                        let _ = started_tx.send(Ok(()));
                        break;
                    }
                    Ok(WiFiDirectAdvertisementPublisherStatus::Aborted) | Err(_) => {
                        let _ = started_tx.send(Err("Wi-Fi Direct could not start".into()));
                        return;
                    }
                    _ if since.elapsed() > Duration::from_secs(10) => {
                        let _ = publisher.Stop();
                        let _ = started_tx.send(Err("Wi-Fi Direct did not start in time".into()));
                        return;
                    }
                    _ => std::thread::sleep(Duration::from_millis(200)),
                }
            }
            // (held until closed or Konrul ends)
            let _ = stop_rx.recv();
            let _ = publisher.Stop();
        });
        *STOP.lock().unwrap() = Some(stop_tx);
        match started_rx.recv() {
            Ok(r) => {
                if r.is_err() {
                    STOP.lock().unwrap().take();
                }
                r
            }
            Err(_) => Err("Wi-Fi Direct stopped".into()),
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod none {
    pub(super) fn can_open() -> bool {
        false
    }
    pub(super) fn close() {}
    pub(super) fn open(_: &str, _: &str) -> Result<(), String> {
        Err("not on this system".into())
    }
}

#[cfg(target_os = "linux")]
use nm as sys;
#[cfg(not(any(target_os = "linux", windows)))]
use none as sys;
#[cfg(windows)]
use wfd as sys;

/// The opening's end (from the background): open, or why not.
pub(super) fn opened(ssid: String, password: String, error: String) {
    NET.with(|n| {
        if n.peek().state != 1 {
            return; // (closed meanwhile)
        }
        n.set(if error.is_empty() {
            PhoneNetworkInfo { state: 2, qr: qr_text(&ssid, &password), ssid, password, error: String::new() }
        } else {
            PhoneNetworkInfo { state: 3, error: fill(&tr("Ağ açılamadı: {}"), &[error]), ..Default::default() }
        });
    });
}

// ---- Android: joining a computer's network ----

/// Kotlin's "state\tgateway\tnetwork handle\terror" (0 none, 1 joining, 2 joined, 3 failed).
fn join_snapshot() -> String {
    #[cfg(target_os = "android")]
    return crate::android::bridge::call_string("MainActivity", "computerNetwork", &[]).unwrap_or_default();
    #[cfg(not(target_os = "android"))]
    String::new()
}

/// The node's socket tied to the network with this handle (0: back to the phone's own networks).
#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
fn tie_socket(handle: u64) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        #[link(name = "android")]
        unsafe extern "C" {
            fn android_setsocknetwork(network: u64, fd: std::ffi::c_int) -> std::ffi::c_int;
        }
        let Some(node) = crate::core_link::try_node() else { return Err("Konrul is not ready".into()) };
        // SAFETY: the node's own open socket; android_setsocknetwork only marks it.
        if unsafe { android_setsocknetwork(handle, node.socket_fd()) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}

fn join_error(why: &str) -> String {
    tr(match why {
        "unavailable" => "Ağ bulunamadı ya da katılma onaylanmadı.",
        "lost" => "Bilgisayarın ağı kapandı.",
        "password" => "Parola en az 8 karakter olmalı.",
        _ => "Ağa katılınamadı.",
    })
}

/// The pump's look while the phone joins or is on a computer's network.
pub(super) fn tick() {
    if !POLLING.with(Cell::get) {
        return;
    }
    let now = super::state::now_ms();
    if now - POLLED.with(Cell::get) <= 300 {
        return;
    }
    POLLED.with(|p| p.set(now));
    let snapshot = join_snapshot();
    let mut parts = snapshot.split('\t');
    let state: i32 = parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let gateway = parts.next().unwrap_or_default().to_string();
    let handle: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let error = parts.next().unwrap_or_default().to_string();
    let shown = JOIN.with(|j| j.peek().state);
    match state {
        2 if shown == 1 => {
            // Joined: the socket over it, the computer at its gateway.
            if let Err(e) = tie_socket(handle) {
                leave_network();
                JOIN.with(|j| j.set(JoinNetworkInfo { state: 4, error: fill(&tr("Ağa katılınamadı: {}"), &[e]) }));
                return;
            }
            if gateway.is_empty() {
                leave_network();
                JOIN.with(|j| j.set(JoinNetworkInfo { state: 4, error: tr("Bilgisayarın adresi alınamadı.") }));
                return;
            }
            JOIN.with(|j| j.set(JoinNetworkInfo { state: 2, error: String::new() }));
            crate::core_link::connect_address(gateway);
        }
        3 if shown != 4 => {
            let _ = tie_socket(0);
            POLLING.with(|p| p.set(false));
            JOIN.with(|j| j.set(JoinNetworkInfo { state: 4, error: join_error(&error) }));
        }
        0 if shown == 2 || shown == 3 => {
            // (the network went away by itself)
            let _ = tie_socket(0);
            POLLING.with(|p| p.set(false));
            JOIN.with(|j| j.set(JoinNetworkInfo { state: 4, error: join_error("lost") }));
        }
        _ => {}
    }
}

/// The computer reached over its network (or not).
pub(super) fn connected(error: Option<String>) {
    JOIN.with(|j| {
        if j.peek().state != 2 {
            return; // (not this join's)
        }
        j.set(match error {
            None => JoinNetworkInfo { state: 3, error: String::new() },
            Some(e) => JoinNetworkInfo { state: 4, error: fill(&tr("Bilgisayara ulaşılamadı: {}"), &[e]) },
        })
    });
}

fn leave_network() {
    let _ = tie_socket(0);
    #[cfg(target_os = "android")]
    crate::android::bridge::call_void("MainActivity", "leaveComputerNetwork", &[]);
}

impl App {
    // (desktop) This computer's network.
    pub fn can_open_computer_network(&self) -> bool {
        if cfg!(target_os = "android") {
            return false;
        }
        CAN_OPEN.with(|c| match c.get() {
            Some(v) => v,
            None => {
                let v = sys::can_open();
                c.set(Some(v));
                v
            }
        })
    }
    pub fn computer_network(&self) -> PhoneNetworkInfo {
        NET.with(|n| n.value())
    }
    pub fn open_computer_network(&self) {
        if NET.with(|n| n.peek().state) == 1 {
            return;
        }
        NET.with(|n| n.set(PhoneNetworkInfo { state: 1, ..Default::default() }));
        let (ssid, password) = made_up();
        crate::core_link::in_background(move || {
            let error = sys::open(&ssid, &password).err().unwrap_or_default();
            crate::core_link::OpResult::NetworkOpened { ssid, password, error }
        });
    }
    pub fn close_computer_network(&self) {
        NET.with(|n| n.set(PhoneNetworkInfo::default()));
        std::thread::spawn(sys::close);
    }

    // (Android) A computer's network joined.
    pub fn computer_join(&self) -> JoinNetworkInfo {
        JOIN.with(|j| j.value())
    }
    pub fn join_computer_network(&self, ssid: &str, password: &str) {
        if ssid.is_empty() {
            return;
        }
        if password.chars().count() < 8 {
            JOIN.with(|j| j.set(JoinNetworkInfo { state: 4, error: join_error("password") }));
            return;
        }
        JOIN.with(|j| j.set(JoinNetworkInfo { state: 1, error: String::new() }));
        POLLING.with(|p| p.set(true));
        POLLED.with(|p| p.set(0));
        #[cfg(target_os = "android")]
        {
            use crate::android::bridge::Arg;
            crate::android::bridge::call_void("MainActivity", "joinComputerNetwork", &[Arg::Str(ssid), Arg::Str(password)]);
        }
    }
    /// A scanned Wi-Fi QR code joined (false: not one).
    pub fn join_computer_network_qr(&self, text: &str) -> bool {
        match parse_qr(text) {
            Some((ssid, password)) => {
                self.join_computer_network(&ssid, &password);
                true
            }
            None => false,
        }
    }
    pub fn leave_computer_network(&self) {
        leave_network();
        POLLING.with(|p| p.set(false));
        JOIN.with(|j| j.set(JoinNetworkInfo::default()));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn qr_both_ways() {
        let text = super::qr_text("Konrul;A", "p:w\\x");
        assert_eq!(text, r"WIFI:T:WPA;S:Konrul\;A;P:p\:w\\x;;");
        assert_eq!(super::parse_qr(&text), Some(("Konrul;A".into(), "p:w\\x".into())));
        assert_eq!(super::parse_qr("WIFI:S:Ev;T:WPA;P:12345678;H:false;;"), Some(("Ev".into(), "12345678".into())));
        assert_eq!(super::parse_qr("konrul://pair"), None);
    }

    #[test]
    fn made_up_names() {
        let (ssid, password) = super::made_up();
        assert!(ssid.starts_with("Konrul-") && ssid.len() == 11);
        assert_eq!(password.len(), 12);
    }
}
