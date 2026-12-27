//! Joining a phone's own Wi-Fi network (its local-only hotspot) from this computer when the two share no network
//! (the C++ app's phone_network_desktop.cpp and App::joinPhoneNetwork). The profile is Konrul's own ("AirLink
//! <name>", as the C++ app named it, so either removes the other's), never joined again by itself; the next join
//! or leave removes it, and the computer goes back to its own networks. Linux: NetworkManager (nmcli); Windows: the
//! WLAN API (WlanSetProfile, WlanConnect), the gateway from GetAdaptersAddresses.

use super::types::JoinNetworkInfo;
use super::App;
use crate::core_link::{self, OpResult};
use crate::i18n::{fill, tr};
use kompoz::prelude::*;
use std::process::Command;
use std::time::Duration;

const PROFILE_PREFIX: &str = "AirLink ";

thread_local! {
    static JOIN: MutableState<JoinNetworkInfo> = mutable_state_of(JoinNetworkInfo::default());
    static CAN_JOIN: bool = can_join(); // (asked once: a Wi-Fi adapter rarely comes or goes)
}

/// Runs nmcli (its words in English: LC_ALL=C); its exit status (-1: not run) and output.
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

/// nmcli's terse fields: split on ':' not escaped as "\:".
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.last_mut().unwrap().extend(chars.next()),
            ':' => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out
}

fn wifi_device() -> String {
    if !cfg!(target_os = "linux") {
        return String::new();
    }
    let (status, out) = nmcli(&["-t", "-f", "DEVICE,TYPE", "device"]);
    if status != 0 {
        return String::new();
    }
    out.lines().map(fields).find(|f| f.len() >= 2 && f[1] == "wifi").map(|f| f[0].clone()).unwrap_or_default()
}

fn remove_profiles() {
    let (status, out) = nmcli(&["-t", "-f", "NAME,UUID", "connection", "show"]);
    if status != 0 {
        return;
    }
    for f in out.lines().map(fields) {
        if f.len() >= 2 && f[0].starts_with(PROFILE_PREFIX) {
            nmcli(&["connection", "delete", "uuid", &f[1]]);
        }
    }
}

fn last_line(text: &str) -> String {
    let line = text.lines().filter(|l| !l.is_empty()).last().unwrap_or_default();
    line.strip_prefix("Error: ").unwrap_or(line).to_string()
}

fn can_join() -> bool {
    #[cfg(windows)]
    return win::Wlan::open().is_some();
    #[cfg(not(windows))]
    !wifi_device().is_empty()
}

fn leave() {
    #[cfg(windows)]
    win::leave();
    #[cfg(not(windows))]
    remove_profiles();
}

/// Joins the network (off the UI thread); its gateway, or why not.
fn join(ssid: &str, password: &str) -> (String, String) {
    #[cfg(windows)]
    return win::join(ssid, password);
    #[cfg(not(windows))]
    join_nmcli(ssid, password)
}

#[cfg_attr(windows, allow(dead_code))]
fn join_nmcli(ssid: &str, password: &str) -> (String, String) {
    let device = wifi_device();
    if device.is_empty() {
        return (String::new(), "no Wi-Fi device (NetworkManager)".into());
    }
    remove_profiles();
    // (a network opened a moment ago may not be in the last scan yet)
    nmcli(&["device", "wifi", "rescan", "ifname", &device, "ssid", ssid]);
    std::thread::sleep(Duration::from_secs(3));
    let name = format!("{PROFILE_PREFIX}{ssid}");
    // (the password goes on nmcli's command line: it is the temporary network's, made up by the phone for this
    // connection, and the network has no internet)
    let (status, out) = nmcli(&["--wait", "45", "device", "wifi", "connect", ssid, "password", password, "ifname", &device, "name", &name]);
    if status != 0 {
        remove_profiles();
        return (String::new(), last_line(&out));
    }
    nmcli(&["connection", "modify", "id", &name, "connection.autoconnect", "no"]);
    for _ in 0..30 {
        let (s, gw) = nmcli(&["-g", "IP4.GATEWAY", "device", "show", &device]);
        if let Some(first) = gw.lines().next().filter(|l| s == 0 && !l.is_empty()) {
            return (first.to_string(), String::new());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    (String::new(), "the network gave no address".into())
}

/// The join's end: Konrul on the phone reached at the gateway, or why not.
pub(super) fn joined(gateway: String, error: String) {
    JOIN.with(|j| {
        if gateway.is_empty() {
            j.set(JoinNetworkInfo { state: 4, error: fill(&tr("Ağa katılınamadı: {}"), &[error]) });
        } else {
            j.set(JoinNetworkInfo { state: 2, error: String::new() });
            core_link::connect_address(gateway);
        }
    })
}

/// The phone reached over its network (or not).
pub(super) fn connected(error: Option<String>) {
    JOIN.with(|j| {
        if j.peek().state != 2 {
            return; // (another connect_address's: not a join's)
        }
        j.set(match error {
            None => JoinNetworkInfo { state: 3, error: String::new() },
            Some(e) => JoinNetworkInfo { state: 4, error: fill(&tr("Telefona ulaşılamadı: {}"), &[e]) },
        })
    })
}

impl App {
    pub fn can_join_phone_network(&self) -> bool {
        CAN_JOIN.with(|c| *c)
    }
    pub fn join_network(&self) -> JoinNetworkInfo {
        JOIN.with(|j| j.value())
    }
    pub fn join_phone_network(&self, ssid: &str, password: &str) {
        if ssid.is_empty() {
            return;
        }
        JOIN.with(|j| j.set(JoinNetworkInfo { state: 1, error: String::new() }));
        let (ssid, password) = (ssid.to_string(), password.to_string());
        core_link::in_background(move || {
            let (gateway, error) = join(&ssid, &password);
            OpResult::Joined { gateway, error }
        });
    }
    pub fn leave_phone_network(&self) {
        std::thread::spawn(leave);
        JOIN.with(|j| j.set(JoinNetworkInfo::default()));
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn xml_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Windows' profile: the network by its SSID's bytes, joined only when asked, WPA2 (or WPA3 only) with the password.
#[cfg_attr(not(windows), allow(dead_code))]
fn profile_xml(name: &str, ssid: &str, password: &str, wpa3: bool) -> String {
    let hex: String = ssid.bytes().map(|b| format!("{b:02X}")).collect();
    format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\"><name>{}</name>\
         <SSIDConfig><SSID><hex>{hex}</hex></SSID></SSIDConfig><connectionType>ESS</connectionType>\
         <connectionMode>manual</connectionMode><MSM><security><authEncryption><authentication>{}</authentication>\
         <encryption>AES</encryption><useOneX>false</useOneX></authEncryption><sharedKey><keyType>passPhrase</keyType>\
         <protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey></security></MSM></WLANProfile>",
        xml_escape(name),
        if wpa3 { "WPA3SAE" } else { "WPA2PSK" },
        xml_escape(password)
    )
}

#[cfg(windows)]
mod win {
    use super::{profile_xml, PROFILE_PREFIX};
    use std::ptr::{null, null_mut};
    use std::time::Duration;
    use windows_sys::core::GUID;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS, HANDLE, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, IP_ADAPTER_ADDRESSES_LH};
    use windows_sys::Win32::NetworkManagement::WiFi::*;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The WLAN service's handle and the first Wi-Fi adapter.
    pub(super) struct Wlan {
        handle: HANDLE,
        iface: GUID,
    }

    impl Wlan {
        pub(super) fn open() -> Option<Wlan> {
            unsafe {
                let mut version = 0u32;
                let mut handle: HANDLE = null_mut();
                if WlanOpenHandle(2, null(), &mut version, &mut handle) != ERROR_SUCCESS {
                    return None;
                }
                let mut wlan = Wlan { handle, iface: std::mem::zeroed() };
                let mut list: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
                if WlanEnumInterfaces(handle, null(), &mut list) != ERROR_SUCCESS || list.is_null() {
                    return None; // (Drop closes the handle)
                }
                let found = (*list).dwNumberOfItems > 0;
                if found {
                    wlan.iface = (*list).InterfaceInfo[0].InterfaceGuid;
                }
                WlanFreeMemory(list as _);
                found.then_some(wlan)
            }
        }

        fn remove_profiles(&self) {
            unsafe {
                let mut list: *mut WLAN_PROFILE_INFO_LIST = null_mut();
                if WlanGetProfileList(self.handle, &self.iface, null(), &mut list) != ERROR_SUCCESS || list.is_null() {
                    return;
                }
                let items = std::slice::from_raw_parts((*list).ProfileInfo.as_ptr(), (*list).dwNumberOfItems as usize);
                for p in items {
                    let len = p.strProfileName.iter().position(|&c| c == 0).unwrap_or(p.strProfileName.len());
                    if String::from_utf16_lossy(&p.strProfileName[..len]).starts_with(PROFILE_PREFIX) {
                        WlanDeleteProfile(self.handle, &self.iface, p.strProfileName.as_ptr(), null());
                    }
                }
                WlanFreeMemory(list as _);
            }
        }

        /// Whether the network is in sight, and whether it is WPA3 only.
        fn look_for(&self, ssid: &str) -> Option<bool> {
            unsafe {
                let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = null_mut();
                if WlanGetAvailableNetworkList(self.handle, &self.iface, 0, null(), &mut list) != ERROR_SUCCESS || list.is_null() {
                    return None;
                }
                let nets = std::slice::from_raw_parts((*list).Network.as_ptr(), (*list).dwNumberOfItems as usize);
                let found = nets
                    .iter()
                    .find(|n| n.dot11Ssid.ucSSID.get(..n.dot11Ssid.uSSIDLength as usize) == Some(ssid.as_bytes()))
                    .map(|n| n.dot11DefaultAuthAlgorithm == DOT11_AUTH_ALGO_WPA3_SAE);
                WlanFreeMemory(list as _);
                found
            }
        }

        /// The adapter's IPv4 gateway (None while it has none).
        fn gateway(&self) -> Option<String> {
            let g = &self.iface;
            let name = format!(
                "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
                g.data1, g.data2, g.data3, g.data4[0], g.data4[1], g.data4[2], g.data4[3], g.data4[4], g.data4[5], g.data4[6], g.data4[7]
            );
            unsafe {
                let mut size = 16 * 1024u32;
                let mut buf = vec![0u64; size as usize / 8];
                let mut r = GetAdaptersAddresses(AF_INET as u32, GAA_FLAG_INCLUDE_GATEWAYS, null(), buf.as_mut_ptr() as _, &mut size);
                if r == ERROR_BUFFER_OVERFLOW {
                    buf = vec![0u64; size as usize / 8 + 1];
                    r = GetAdaptersAddresses(AF_INET as u32, GAA_FLAG_INCLUDE_GATEWAYS, null(), buf.as_mut_ptr() as _, &mut size);
                }
                if r != NO_ERROR {
                    return None;
                }
                let mut a = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
                while !a.is_null() {
                    let adapter = std::ffi::CStr::from_ptr((*a).AdapterName as _).to_string_lossy();
                    if adapter.eq_ignore_ascii_case(&name) {
                        let mut gw = (*a).FirstGatewayAddress;
                        while !gw.is_null() {
                            let sa = (*gw).Address.lpSockaddr;
                            if !sa.is_null() && (*sa).sa_family == AF_INET {
                                let ip = std::net::Ipv4Addr::from((*(sa as *const SOCKADDR_IN)).sin_addr.S_un.S_addr.to_ne_bytes());
                                if !ip.is_unspecified() {
                                    return Some(ip.to_string());
                                }
                            }
                            gw = (*gw).Next;
                        }
                    }
                    a = (*a).Next;
                }
                None
            }
        }
    }

    impl Drop for Wlan {
        fn drop(&mut self) {
            unsafe {
                WlanCloseHandle(self.handle, null());
            }
        }
    }

    pub(super) fn join(ssid: &str, password: &str) -> (String, String) {
        let fail = |e: &str| (String::new(), e.to_string());
        let Some(wlan) = Wlan::open() else { return fail("no Wi-Fi adapter") };
        wlan.remove_profiles();
        unsafe {
            WlanScan(wlan.handle, &wlan.iface, null(), null(), null());
        }
        // The network as the adapter sees it: its security (WPA2, or WPA3 only).
        let mut wpa3 = None;
        for _ in 0..16 {
            std::thread::sleep(Duration::from_millis(500));
            wpa3 = wlan.look_for(ssid);
            if wpa3.is_some() {
                break;
            }
        }
        let Some(wpa3) = wpa3 else { return fail("network not found") };
        let name = format!("{PROFILE_PREFIX}{ssid}");
        let xml = wide(&profile_xml(&name, ssid, password, wpa3));
        let name_w = wide(&name);
        unsafe {
            let mut reason = 0u32;
            let set = WlanSetProfile(wlan.handle, &wlan.iface, 0, xml.as_ptr(), null(), 1, null(), &mut reason);
            if set != ERROR_SUCCESS {
                return fail(&format!("profile not accepted ({set}/{reason})"));
            }
            let params = WLAN_CONNECTION_PARAMETERS {
                wlanConnectionMode: wlan_connection_mode_profile,
                strProfile: name_w.as_ptr(),
                pDot11Ssid: null_mut(),
                pDesiredBssidList: null_mut(),
                dot11BssType: dot11_BSS_type_infrastructure,
                dwFlags: 0,
            };
            let c = WlanConnect(wlan.handle, &wlan.iface, &params, null());
            if c != ERROR_SUCCESS {
                wlan.remove_profiles();
                return fail(&format!("cannot connect ({c})"));
            }
        }
        for _ in 0..90 {
            // (45 s: associating, then DHCP)
            std::thread::sleep(Duration::from_millis(500));
            if let Some(gateway) = wlan.gateway() {
                return (gateway, String::new());
            }
        }
        wlan.remove_profiles();
        fail("the network gave no address (wrong password?)")
    }

    pub(super) fn leave() {
        let Some(wlan) = Wlan::open() else { return };
        unsafe {
            WlanDisconnect(wlan.handle, &wlan.iface, null());
        }
        wlan.remove_profiles();
    }
}

#[cfg(test)]
mod tests {
    use super::{fields, last_line, profile_xml};

    #[test]
    fn nmcli_output() {
        assert_eq!(fields(r"AirLink a\:b:1234"), vec!["AirLink a:b", "1234"]);
        assert_eq!(last_line("x\nError: Secrets were required.\n"), "Secrets were required.");
    }

    #[test]
    fn wlan_profile() {
        let xml = profile_xml("AirLink Ağ<1>", "Ağ<1>", "p&'\"w", false);
        assert!(xml.contains("<name>AirLink Ağ&lt;1&gt;</name>"));
        assert!(xml.contains("<hex>41C49F3C313E</hex>"));
        assert!(xml.contains("<authentication>WPA2PSK</authentication>"));
        assert!(xml.contains("<keyMaterial>p&amp;&apos;&quot;w</keyMaterial>"));
        assert!(xml.contains("<connectionMode>manual</connectionMode>"));
        assert!(profile_xml("a", "a", "b", true).contains("WPA3SAE"));
    }
}
