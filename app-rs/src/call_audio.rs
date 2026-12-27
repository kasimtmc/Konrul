//! A phone call's audio on this computer (the C++ app's call_audio_linux.cpp, call_audio_windows.cpp): the computer as
//! the phone's Bluetooth hands-free unit (HFP), the phone the audio gateway. And the phone's player (Tını) heard
//! here: the computer as its Bluetooth speaker (A2DP), connected while it plays (`player_set_phone`).
//! Linux: PipeWire/WirePlumber owns the SCO transport. Konrul only connects the phone (bluetoothctl) and loops its
//! call source and sink to the desktop's microphone and speakers (pactl's module-loopback) while asked to.
//! Windows: the Rust core's bt_audio (WinRT).
//! Each status is a Turkish text, shown through tr().

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    Off,
    Connecting,
    WaitingForRoute,
    Active,
    Error,
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Phase;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;

    const HFP_GATEWAY: &str = "0000111f-0000-1000-8000-00805f9b34fb";
    const A2DP_SOURCE: &str = "0000110a-0000-1000-8000-00805f9b34fb";

    /// (status, output); arguments passed directly, never through a shell: device names are untrusted.
    fn command(args: &[&str]) -> (i32, String) {
        match Command::new(args[0]).args(&args[1..]).stdin(Stdio::null()).stderr(Stdio::null()).output() {
            Ok(o) => (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string()),
            Err(_) => (-1, String::new()),
        }
    }

    fn valid_address(a: &str) -> bool {
        a.len() == 17 && a.bytes().enumerate().all(|(i, c)| if i % 3 == 2 { c == b':' } else { c.is_ascii_hexdigit() })
    }

    /// The paired Bluetooth phone named `name` that offers `profile` (the only one, if none has that name and
    /// `single` allows it).
    fn phone_address(name: &str, profile: &str, single: bool) -> Option<String> {
        let (status, devices) = command(&["bluetoothctl", "devices", "Paired"]);
        if status != 0 {
            return None;
        }
        let (mut phones, mut matching) = (Vec::new(), Vec::new());
        for line in devices.lines() {
            let Some(rest) = line.strip_prefix("Device ") else { continue };
            let (Some(address), Some(label)) = (rest.get(..17), rest.get(18..)) else { continue };
            if !valid_address(address) {
                continue;
            }
            let (status, info) = command(&["bluetoothctl", "info", address]);
            if status == 0 && info.contains(profile) {
                phones.push(address.to_string());
                if label.trim() == name {
                    matching.push(address.to_string());
                }
            }
        }
        match (matching.len(), phones.len()) {
            (1, _) => matching.pop(),
            (0, 1) if single => phones.pop(),
            _ => None,
        }
    }

    /// The phone's PipeWire node ("sources": its call's sound; "sinks": the microphone's way to it).
    fn bluez_node(kind: &str, address: &str) -> String {
        let (status, list) = command(&["pactl", "list", kind, "short"]);
        if status != 0 {
            return String::new();
        }
        let prefix = format!("{}{}", if kind == "sources" { "bluez_input." } else { "bluez_output." }, address.replace(':', "_"));
        list.lines().filter_map(|l| l.split('\t').nth(1)).find(|n| n.starts_with(&prefix)).unwrap_or_default().to_string()
    }

    fn load_loop(source: &str, sink: &str) -> Option<String> {
        let (status, out) =
            command(&["pactl", "load-module", "module-loopback", &format!("source={source}"), &format!("sink={sink}"), "latency_msec=40"]);
        let id = out.trim().to_string();
        (status == 0 && !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit())).then_some(id)
    }

    fn unload(id: &str) {
        command(&["pactl", "unload-module", id]);
    }

    static STATE: Mutex<(Phase, &'static str)> = Mutex::new((Phase::Off, ""));
    /// A new start (or a stop) ends the bridge running.
    static GENERATION: AtomicU64 = AtomicU64::new(0);

    fn set(phase: Phase, status: &'static str) {
        *STATE.lock().unwrap() = (phase, status);
    }

    fn bridge(generation: u64, phone: String) {
        let stopped = || GENERATION.load(Ordering::SeqCst) != generation;
        let Some(address) = phone_address(&phone, HFP_GATEWAY, true) else { return set(Phase::Error, "Eşleşmiş Bluetooth telefon bulunamadı") };
        if bluez_node("sources", &address).is_empty() || bluez_node("sinks", &address).is_empty() {
            // The phone is the HFP audio gateway. (Connecting every profile could also route its music here: A2DP.)
            command(&["bluetoothctl", "connect", &address, HFP_GATEWAY]);
        }
        if stopped() {
            return;
        }
        set(Phase::WaitingForRoute, "Telefonun Bluetooth görüşme ses yolu bekleniyor");
        let (mut incoming, mut outgoing) = (String::new(), String::new());
        for _ in 0..80 {
            if stopped() {
                return;
            }
            incoming = bluez_node("sources", &address);
            outgoing = bluez_node("sinks", &address);
            if !incoming.is_empty() && !outgoing.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        if stopped() {
            return;
        }
        if incoming.is_empty() || outgoing.is_empty() {
            return set(Phase::Error, "Telefonun HFP ses uçları açılmadı; görüşmede Bluetooth'u seçin");
        }
        let (s1, speaker) = command(&["pactl", "get-default-sink"]);
        let (s2, microphone) = command(&["pactl", "get-default-source"]);
        if s1 != 0 || s2 != 0 {
            return set(Phase::Error, "Bilgisayarın mikrofonu veya hoparlörü bulunamadı");
        }
        let Some(hear) = load_loop(&incoming, speaker.trim()) else { return set(Phase::Error, "Görüşme sesi hoparlöre bağlanamadı") };
        let Some(speak) = load_loop(microphone.trim(), &outgoing) else {
            unload(&hear);
            return set(Phase::Error, "Mikrofon telefona bağlanamadı");
        };
        set(Phase::Active, "Görüşme sesi bilgisayarda");
        while !stopped() {
            std::thread::sleep(Duration::from_millis(500));
            if bluez_node("sources", &address).is_empty() || bluez_node("sinks", &address).is_empty() {
                break;
            }
        }
        unload(&speak);
        unload(&hear);
        if !stopped() {
            set(Phase::Off, "");
        }
    }

    pub fn supported() -> bool {
        command(&["pactl", "info"]).0 == 0
    }

    pub fn start(phone: &str) {
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        set(Phase::Connecting, "Bluetooth telefona bağlanıyor");
        let phone = phone.to_string();
        std::thread::spawn(move || bridge(generation, phone));
    }

    pub fn stop() {
        GENERATION.fetch_add(1, Ordering::SeqCst);
        set(Phase::Off, "");
    }

    pub fn status() -> (Phase, String) {
        let s = STATE.lock().unwrap();
        (s.0, s.1.to_string())
    }

    /// The phone the player's Bluetooth should be connected to ("": none), and its status.
    struct Player {
        desired: String,
        status: &'static str,
        running: bool,
    }
    static PLAYER: Mutex<Player> = Mutex::new(Player { desired: String::new(), status: "", running: false });
    static PLAYER_WAKE: std::sync::Condvar = std::sync::Condvar::new();

    fn run_player() {
        let mut connected = String::new();
        loop {
            let phone = {
                let mut p = PLAYER_WAKE.wait_while(PLAYER.lock().unwrap(), |p| p.desired.is_empty()).unwrap();
                p.status = "Bluetooth medya bağlantısı kuruluyor";
                p.desired.clone()
            };
            let address = phone_address(&phone, A2DP_SOURCE, false);
            if let Some(a) = &address {
                if command(&["bluetoothctl", "--timeout", "6", "connect", a, A2DP_SOURCE]).0 == 0 {
                    connected = a.clone();
                }
            }
            {
                let mut p = PLAYER.lock().unwrap();
                if p.desired == phone {
                    if connected.is_empty() {
                        p.status = if address.is_some() {
                            "Bluetooth medya bağlantısı kurulamadı"
                        } else {
                            "Linux'ta aynı adla eşlenmiş Bluetooth telefon bulunamadı"
                        };
                        // (tried again in a while)
                        drop(PLAYER_WAKE.wait_timeout_while(p, Duration::from_secs(8), |p| p.desired == phone).unwrap());
                    } else {
                        p.status = "Bluetooth medya profili bağlandı";
                        drop(PLAYER_WAKE.wait_while(p, |p| p.desired == phone).unwrap());
                    }
                }
            }
            if !connected.is_empty() {
                command(&["bluetoothctl", "--timeout", "6", "disconnect", &connected, A2DP_SOURCE]);
                connected.clear();
            }
        }
    }

    pub fn player_set_phone(phone: &str) {
        let mut p = PLAYER.lock().unwrap();
        if p.desired == phone {
            return;
        }
        p.desired = phone.to_string();
        p.status = if phone.is_empty() { "" } else { "Bluetooth medya bağlantısı kuruluyor" };
        if !phone.is_empty() && !p.running {
            p.running = true;
            std::thread::spawn(run_player);
        }
        PLAYER_WAKE.notify_all();
    }

    pub fn player_status() -> String {
        PLAYER.lock().unwrap().status.to_string()
    }
}

#[cfg(windows)]
mod imp {
    use super::Phase;
    use airlink_desktop::bt_audio;

    pub fn supported() -> bool {
        bt_audio::call_supported()
    }
    pub fn start(phone: &str) {
        bt_audio::call_start(phone)
    }
    pub fn stop() {
        bt_audio::call_stop()
    }
    pub fn status() -> (Phase, String) {
        let (phase, status) = bt_audio::call_status();
        let phase = match phase {
            bt_audio::CallPhase::Connecting => Phase::Connecting,
            bt_audio::CallPhase::WaitingForRoute => Phase::WaitingForRoute,
            bt_audio::CallPhase::Active => Phase::Active,
            bt_audio::CallPhase::Error => Phase::Error,
            _ => Phase::Off,
        };
        (phase, status)
    }
    pub fn player_set_phone(phone: &str) {
        bt_audio::player_set_phone(phone)
    }
    pub fn player_status() -> String {
        bt_audio::player_status()
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use super::Phase;
    pub fn supported() -> bool {
        false
    }
    pub fn start(_: &str) {}
    pub fn stop() {}
    pub fn status() -> (Phase, String) {
        (Phase::Off, String::new())
    }
    pub fn player_set_phone(_: &str) {}
    pub fn player_status() -> String {
        String::new()
    }
}

/// Whether this computer can take a call's audio (Linux: PulseAudio's or PipeWire's pactl answers).
pub fn supported() -> bool {
    imp::supported()
}

/// Connects to the phone named `phone` (as Bluetooth knows it) and brings its call's audio here, off the UI thread.
pub fn start(phone: &str) {
    imp::start(phone)
}

pub fn stop() {
    imp::stop()
}

/// Where it is, and its status (Turkish).
pub fn status() -> (Phase, String) {
    imp::status()
}

/// The phone (its Bluetooth name) whose player this computer should be the speaker of; "" lets it go.
pub fn player_set_phone(phone: &str) {
    imp::player_set_phone(phone)
}

/// The player's Bluetooth status (Turkish).
pub fn player_status() -> String {
    imp::player_status()
}
