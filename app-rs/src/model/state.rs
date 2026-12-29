//! The state the UI reads (its thread's), updated from what the core tells (`handle`), and the first methods
//! ported from app_state.cpp: devices, pairing, transfers, the prompts and the snackbar's notices.

use super::types::*;
use super::App;
use crate::core_link::{self, Incoming, OpResult};
use crate::i18n::tr;
use airlink_core::{Direction, Event};
use kompoz::prelude::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::i18n::trs;

/// The core's error, as the user reads it.
pub(crate) fn clean_error(e: &str) -> String {
    match e {
        "cancelled" => tr("İptal edildi"),
        "cancelled by the other device" => tr("Karşı cihaz iptal etti"),
        _ if e.contains("declined") => tr("Karşı taraf reddetti"),
        _ if e.contains("offline") => tr("Cihaz çevrimdışı"),
        _ if e.contains("not paired") => tr("Cihaz eşleşmemiş"),
        _ => e.to_string(),
    }
}

pub(crate) struct State {
    pub ready: MutableState<bool>,
    /// Sharing paused (the tray's "Paylaşımı duraklat"): the core stopped until it goes on.
    pub paused: MutableState<bool>,
    pub start_error: MutableState<String>,
    pub recent_error: MutableState<bool>,
    pub me: MutableState<DeviceInfo>,
    pub peers: MutableState<Vec<Peer>>,
    pub transfers: MutableState<Vec<Transfer>>,
    pub prompts: MutableState<Vec<Prompt>>,
    pub outgoing: MutableState<Option<OutgoingPairing>>,
    pub received_count: MutableState<i32>,
    /// Folder syncs (folder_sync.rs).
    pub sync_pairs: MutableState<Vec<SyncPair>>,
    /// Other apps the user answered (api.rs).
    pub api_apps: MutableState<Vec<ApiAppEntry>>,
    pub file_history: MutableState<Vec<FileRecord>>,
    pub files_on_disk: MutableState<i32>,
    pub files_grid: MutableState<bool>,
    pub clipboard_history: MutableState<Vec<ClipboardItem>>,
    pub clip: RefCell<ClipState>,
    pub next_id: std::cell::Cell<i64>,
    pub notices: RefCell<Vec<String>>,
    /// Grows with each notice (what the window's snackbars wait on).
    pub notice_count: MutableState<i32>,
    pub aliases: RefCell<BTreeMap<String, String>>,
}

thread_local! {
    /// When the peer list was last looked at (the pump's two-second refresh).
    static PEERS_LOOKED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    pub(crate) static STATE: State = State {
        ready: mutable_state_of(false),
        paused: mutable_state_of(false),
        start_error: mutable_state_of(String::new()),
        recent_error: mutable_state_of(false),
        me: mutable_state_of(DeviceInfo::default()),
        peers: mutable_state_of(Vec::new()),
        transfers: mutable_state_of(Vec::new()),
        prompts: mutable_state_of(Vec::new()),
        outgoing: mutable_state_of(None),
        received_count: mutable_state_of(0),
        sync_pairs: mutable_state_of(Vec::new()),
        api_apps: mutable_state_of(Vec::new()),
        file_history: mutable_state_of(Vec::new()),
        files_on_disk: mutable_state_of(0),
        files_grid: mutable_state_of(false),
        clipboard_history: mutable_state_of(Vec::new()),
        clip: RefCell::new(ClipState::default()),
        next_id: std::cell::Cell::new(1),
        notices: RefCell::new(Vec::new()),
        notice_count: mutable_state_of(0),
        aliases: RefCell::new(BTreeMap::new()),
    };
}

/// The clipboard's share: what came and waits for the screen to put it on the clipboard, and the last text
/// either way (not to be sent back).
#[derive(Default)]
pub(crate) struct ClipState {
    pub incoming: Vec<String>,
    pub last: String,
    pub last_sensitive: bool,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub(crate) fn with<R>(f: impl FnOnce(&State) -> R) -> R {
    STATE.with(f)
}

impl State {
    pub(super) fn setting_path(&self, name: &str) -> Option<PathBuf> {
        let dir = self.me.peek().data_dir;
        (!dir.is_empty()).then(|| PathBuf::from(dir).join(name))
    }

    fn load_aliases(&self) {
        let Some(path) = self.setting_path("device-names.json") else { return };
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(serde_json::Value::Array(list)) = serde_json::from_str(&text) else { return };
        let mut a = self.aliases.borrow_mut();
        for v in list {
            if let (Some(id), Some(name)) = (v["id"].as_str(), v["name"].as_str()) {
                a.insert(id.to_string(), name.to_string());
            }
        }
    }

    fn save_aliases(&self) {
        let Some(path) = self.setting_path("device-names.json") else { return };
        let list: Vec<serde_json::Value> =
            self.aliases.borrow().iter().map(|(id, name)| serde_json::json!({"id": id, "name": name})).collect();
        let _ = std::fs::write(path, serde_json::to_string_pretty(&list).unwrap_or_default() + "\n");
    }

    fn new_id(&self) -> i64 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }

    // The Files tab's list, newest first, in <data dir>/file-history.json.
    fn load_file_history(&self) {
        let Some(path) = self.setting_path("file-history.json") else { return };
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(serde_json::Value::Array(list)) = serde_json::from_str(&text) else { return };
        let records = list
            .iter()
            .map(|f| FileRecord {
                id: self.new_id(),
                peer_id: f["peer_id"].as_str().unwrap_or_default().into(),
                peer_name: f["peer_name"].as_str().unwrap_or_default().into(),
                path: f["path"].as_str().unwrap_or_default().into(),
                size: f["size"].as_i64().unwrap_or(0),
                time: f["time"].as_i64().unwrap_or(0),
                incoming: f["incoming"].as_bool().unwrap_or(false),
                display_name: f["name"].as_str().unwrap_or_default().into(),
            })
            .collect();
        self.file_history.set(records);
    }

    fn save_file_history(&self) {
        let Some(path) = self.setting_path("file-history.json") else { return };
        let list: Vec<serde_json::Value> = self
            .file_history
            .peek()
            .iter()
            .map(|f| {
                let mut v = serde_json::json!({"peer_id": f.peer_id, "peer_name": f.peer_name, "path": f.path, "size": f.size,
                                               "time": f.time, "incoming": f.incoming});
                if !f.display_name.is_empty() {
                    v["name"] = f.display_name.clone().into();
                }
                v
            })
            .collect();
        let temp = path.with_extension("json.tmp");
        if std::fs::write(&temp, serde_json::to_string(&list).unwrap_or_default() + "\n").is_ok() {
            let _ = std::fs::rename(temp, path);
        }
    }

    fn record_files(&self, peer_id: &str, paths: &[String], incoming: bool) {
        if paths.is_empty() {
            return;
        }
        let now = now_ms();
        let name = self.peer_name_of(peer_id, "");
        let mut list = self.file_history.peek();
        for p in paths {
            let size = std::fs::metadata(p).ok().filter(|m| m.is_file()).map_or(0, |m| m.len() as i64);
            let mut record = FileRecord { id: self.new_id(), peer_id: peer_id.into(), peer_name: name.clone(), path: p.clone(), size, time: now, incoming, ..Default::default() };
            // (a copy made for sending, Android's: the original is what the list keeps; the copy goes)
            if !incoming {
                if let Some((uri, original)) = crate::files::take_sent_original(p) {
                    record.path = uri;
                    record.display_name = original;
                }
            }
            list.insert(0, record);
        }
        list.truncate(500);
        self.file_history.set(list);
        self.save_file_history();
    }

    pub(super) fn remember_clipboard(&self, peer_id: &str, text: &str, incoming: bool, sensitive: bool) {
        let mut list = self.clipboard_history.peek();
        list.insert(0, ClipboardItem { id: self.new_id(), peer_id: peer_id.into(), text: text.into(), time: now_ms(), incoming, sensitive });
        list.truncate(100);
        self.clipboard_history.set(list);
    }

    pub fn refresh_peers(&self) {
        let Some(node) = core_link::try_node() else { return };
        let online = node.reachable_trusted_peers();
        let discovered = node.discovered_peers();
        let aliases = self.aliases.borrow();
        let mut list: Vec<Peer> = node
            .trusted_peers()
            .into_iter()
            .map(|p| Peer {
                name: aliases.get(&p.id).cloned().unwrap_or_else(|| p.name.clone()),
                online: online.contains(&p.id) || discovered.iter().any(|d| d.id == p.id),
                device_name: p.name,
                platform: p.platform,
                paired: true,
                auto_accept: p.auto_accept,
                id: p.id,
            })
            .collect();
        for d in discovered {
            if !list.iter().any(|p| p.id == d.id) {
                list.push(Peer { device_name: d.name.clone(), name: d.name, id: d.id, platform: d.platform, paired: false, online: true, auto_accept: false });
            }
        }
        if self.peers.peek() != list {
            self.peers.set(list);
            super::phone_status::peers_changed(self);
            super::phone_audio::peers_changed(self);
            super::remote::drop_gone(self);
            super::desktop_share::drop_gone(self);
            super::settings::check_proximity(self);
            super::device_files::sync_files_peer(self); // (the device shown went offline, or one came)
            super::api::devices_changed(self);
            super::phone_apps::open_pending(); // (a shortcut's app, waiting for the phone)
            let peers = self.peers.peek();
            super::call::peers_changed(&|id| peers.iter().any(|p| p.id == id && p.online));
        }
    }

    pub(super) fn peer_name_of(&self, id: &str, told: &str) -> String {
        if let Some(p) = self.peers.peek().into_iter().find(|p| p.id == id) {
            return p.name;
        }
        if !told.is_empty() { told.to_string() } else { id.chars().take(8).collect() }
    }

    fn update_transfer(&self, id: &str, peer_id: &str, incoming: bool, change: impl FnOnce(&mut Transfer)) {
        let mut list = self.transfers.peek();
        let i = match list.iter().position(|t| t.id == id) {
            Some(i) => i,
            None => {
                list.insert(0, Transfer { id: id.into(), peer_id: peer_id.into(), incoming, ..Default::default() });
                0
            }
        };
        change(&mut list[i]);
        self.transfers.set(list);
        super::api::transfers_changed(self);
    }

    /// An offer asked of the user (in the window, and a notification).
    pub(super) fn ask_offer(&self, prompt: Prompt) {
        super::notify::offer(&prompt);
        let mut list = self.prompts.peek();
        list.push(prompt);
        self.prompts.set(list);
    }

    pub(super) fn remove_prompt(&self, request_id: u64) {
        let mut list = self.prompts.peek();
        list.retain(|p| p.request_id != request_id);
        self.prompts.set(list);
    }

    pub(super) fn notice(&self, text: String) {
        if std::env::var_os("KONRUL_DEBUG").is_some() {
            eprintln!("konrul: notice {text:?}");
        }
        self.notices.borrow_mut().push(text);
        self.notice_count.set(self.notice_count.peek() + 1);
    }
}

/// Starts the state: this device, the saved names, the devices (the UI thread, as the app starts).
pub fn start() {
    with(|s| {
        if !core_link::started() {
            s.start_error.set(tr("Çekirdek başlatılamadı"));
            return;
        }
        let node = core_link::node();
        let i = node.info();
        let cfg = node.config();
        s.me.set(DeviceInfo {
            id: i.id.clone(),
            name: i.name.clone(),
            platform: i.platform.clone(),
            port: i.port as i32,
            download_dir: cfg.download_dir.display().to_string(),
            data_dir: cfg.data_dir.display().to_string(),
        });
        s.load_aliases();
        s.load_file_history();
        if let Some(path) = s.setting_path("files-layout") {
            s.files_grid.set(std::fs::read_to_string(path).is_ok_and(|t| t.trim() == "grid"));
        }
        s.refresh_peers();
        s.ready.set(true);
    });
    super::settings::load();
    // (Explorer's entries, in the UI's language: after the setting's file is read)
    #[cfg(windows)]
    crate::windows_shell::register();
    // (AirLink's names left by an update from before 0.5.6, and the panel widget's launcher)
    #[cfg(target_os = "linux")]
    crate::from_airlink::run();
    with(super::updates::attach);
    with(super::cloud::attach);
    core_link::remote_feedback();
    super::gamepad_rule::tick();
    super::shortcuts::load();
    with(super::folder_sync::load);
    with(super::api::start);
    with(super::advanced::load);
    with(super::phone_audio::load);
    // (started by a phone app's shortcut)
    if let Some((component, label)) = super::phone_apps::phone_app_of(&std::env::args().collect::<Vec<_>>()) {
        super::phone_apps::request_app(component, label);
    }
    super::paste::started();
    // Tests: devices' messages as if they had come (KONRUL_FAKE_MESSAGES: "peer-id kind {json}" lines), to see
    // what they show without the device (a ringing call, one in progress).
    if std::env::var_os("KONRUL_TEST").is_some() {
        // (KONRUL_START_PAUSED: sharing paused at once, to see the paused state and going on again)
        if std::env::var_os("KONRUL_START_PAUSED").is_some() {
            App.set_sharing_paused(true);
        }
        if let Ok(lines) = std::env::var("KONRUL_FAKE_MESSAGES") {
            with(|s| fake_messages(s, &lines));
        }
    }
}

/// Tests' messages as if devices had sent them; a "wait MS" line holds the rest back that long (till a window shows).
fn fake_messages(s: &State, lines: &str) {
    let mut rest = lines.lines();
    while let Some(line) = rest.next() {
        if let Some(ms) = line.trim().strip_prefix("wait ").and_then(|m| m.trim().parse().ok()) {
            core_link::op_in(ms, OpResult::FakeMessages(rest.collect::<Vec<_>>().join("\n")));
            return;
        }
        let mut parts = line.trim().splitn(3, ' ');
        let (Some(peer), Some(kind), body) = (parts.next(), parts.next(), parts.next().unwrap_or("{}")) else { continue };
        let body: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        app_message(s, peer, "", kind, &body);
    }
}

/// What came from the core (the UI thread).
pub fn handle(incoming: Incoming) {
    if std::env::var_os("KONRUL_DEBUG").is_some() {
        eprintln!("konrul: {incoming:?}");
    }
    with(|s| match incoming {
        Incoming::Core(e) => handle_event(s, e),
        Incoming::Op(o) => handle_op(s, o),
    });
}

fn handle_event(s: &State, e: Event) {
    match e {
        Event::PeerDiscovered { .. } | Event::PeerLost { .. } => s.refresh_peers(),
        Event::PairingRequest { request_id, peer, code } => {
            let mut list = s.prompts.peek();
            let peer_name = s.peer_name_of(&peer.id, &peer.name);
            super::notify::pairing(request_id, &peer_name, &code);
            list.push(Prompt { request_id, is_pairing: true, peer_name, code, ..Default::default() });
            s.prompts.set(list);
        }
        Event::FileOffer { request_id, peer, files, total_size, .. } => {
            // Files asked of a device (downloadFromPhone): taken without asking.
            // Files a device said it would put in this computer's folders (files.upload): taken without asking (a
            // paired device's offer waits a moment for that word).
            let tops: Vec<String> = files.iter().map(|f| f.path.split('/').next().unwrap_or_default().to_string()).collect();
            // (and those an app asked for: the API's files.get)
            if super::device_files::pulled(&peer.id, &tops) || super::api::pulled(&peer.id, &tops) {
                if let Some(node) = core_link::try_node() {
                    node.respond(request_id, true);
                }
                return;
            }
            let prompt = Prompt {
                request_id,
                peer_name: s.peer_name_of(&peer.id, &peer.name),
                files: files.into_iter().map(|f| OfferedFile { path: f.path, size: f.size as i64 }).collect(),
                total_size: total_size as i64,
                ..Default::default()
            };
            if super::serve_files::offer_taken(s, &peer.id, &tops, &prompt) {
                return;
            }
            s.ask_offer(prompt);
        }
        Event::RequestCancelled { request_id } => {
            let open = s.prompts.peek().iter().any(|p| p.request_id == request_id);
            s.remove_prompt(request_id);
            super::notify::prompt_gone(request_id);
            if open {
                s.notice(tr("İstek karşı taraftan iptal edildi"));
            }
        }
        Event::PairingCompleted { peer, success } => {
            s.refresh_peers();
            if success {
                s.notice(trs("{} ile eşleşildi", &[&s.peer_name_of(&peer.id, &peer.name)]));
            }
        }
        Event::TransferPending { transfer_id, peer_id, file_count, bytes_total } => {
            s.update_transfer(&transfer_id, &peer_id, false, |t| {
                t.waiting = true;
                t.total = bytes_total as i64;
                t.file_count = file_count as i32;
            });
        }
        Event::TransferProgress { transfer_id, peer_id, direction, bytes_done, bytes_total } => {
            if direction != Direction::Incoming {
                super::serve_files::forwarded(&transfer_id, Some((bytes_done as i64, bytes_total as i64)), false, "");
            }
            s.update_transfer(&transfer_id, &peer_id, direction == Direction::Incoming, |t| {
                t.waiting = false;
                t.done = bytes_done as i64;
                t.total = bytes_total as i64;
            });
        }
        Event::TransferCompleted { transfer_id, peer_id, direction, files } => {
            let incoming = direction == Direction::Incoming;
            let mut files: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
            let n = files.len();
            s.update_transfer(&transfer_id, &peer_id, incoming, |t| {
                t.completed = true;
                t.waiting = false;
                t.done = t.total;
                t.file_count = n as i32;
            });
            // (Android: the media store learns of them, the quiet ones' too: a paste's, an app's, a sync's)
            if incoming {
                crate::files::media_changed(&files);
            }
            // (a paste's files, fetched to go on: nothing said, nothing in the history)
            // (an app's files.get: on to its folder, told to the app)
            if incoming && super::api::take_pulled(s, &peer_id, &transfer_id, &files) {
                return;
            }
            if incoming && super::device_files::take_pulled(s, &peer_id, &files) {
                return;
            }
            // (a copy across devices this device sent for another: that one told)
            if !incoming {
                super::serve_files::forwarded(&transfer_id, None, true, "");
            }
            // (a folder sync's upload: the same)
            if !incoming && super::folder_sync::quiet_upload(&peer_id) {
                return;
            }
            if incoming {
                super::api::received(&transfer_id, &peer_id, &files);
            }
            if incoming {
                files = super::serve_files::place_upload(s, &peer_id, files);
            }
            let count = n.to_string();
            s.notice(if incoming { trs("{} dosya alındı", &[&count]) } else { trs("{} dosya gönderildi", &[&count]) });
            s.record_files(&peer_id, &files, incoming);
            if incoming {
                super::paste::files_came(s, &files);
                super::notify::received(&s.peer_name_of(&peer_id, ""), &files, "", false);
                s.received_count.set(s.received_count.peek() + 1);
            }
        }
        Event::TransferFailed { transfer_id, peer_id, direction, error } => {
            s.recent_error.set(true);
            s.update_transfer(&transfer_id, &peer_id, direction == Direction::Incoming, |t| {
                t.waiting = false;
                t.error = clean_error(&error);
            });
            super::folder_sync::transfer_failed(s, &peer_id, &clean_error(&error));
            if direction != Direction::Incoming {
                super::serve_files::forwarded(&transfer_id, None, false, &clean_error(&error));
            }
        }
        Event::ClipboardReceived { peer, text, sensitive } => {
            {
                let mut c = s.clip.borrow_mut();
                c.incoming.push(text.clone());
                // (now, not when the screen takes it: not to be sent back)
                c.last = text.clone();
                c.last_sensitive = sensitive;
            }
            super::paste::text_came(&text, sensitive);
            s.remember_clipboard(&peer.id, &text, true, sensitive);
            let name = s.peer_name_of(&peer.id, &peer.name);
            s.notice(if sensitive { trs("{} bir şifre gönderdi", &[&name]) } else { trs("{} panosunu paylaştı", &[&name]) });
            super::notify::received(&name, &[], &text, sensitive);
            s.received_count.set(s.received_count.peek() + 1);
        }
        Event::AppMessage { peer, kind, body } => {
            app_message(s, &peer.id, &peer.name, &kind, &body);
        }
        Event::MediaStarted { peer_id, name } => super::screen::media_started(&peer_id, &name),
        Event::MediaStopped { peer_id, name } => {
            super::desktop_view::media_stopped(&peer_id, &name);
            super::screen::media_stopped(s, &peer_id, &name);
        }
    }
}

fn handle_op(s: &State, o: OpResult) {
    match o {
        OpResult::SmsRefresh => super::phone::sms_refresh(s),
        OpResult::UpdateChecked { result, silent } => super::updates::checked(s, result, silent),
        OpResult::UpdateTick => super::updates::tick(s),
        OpResult::ProximityCheck => super::settings::check_proximity(s),
        OpResult::UpdateProgress { done, total } => super::updates::progress(done, total),
        OpResult::UpdateDownloaded { result } => super::updates::downloaded(result),
        OpResult::UpdateApplied { error } => super::updates::applied(error),
        OpResult::MediaFrame { peer, name, width, height, rgba } => {
            if name.starts_with("app:") {
                super::phone_apps::frame(&name, width, height, rgba);
            } else if name == "desktop" {
                super::desktop_view::frame(&peer, &name, width, height, rgba);
            } else {
                super::screen::frame(peer, name, width, height, rgba);
            }
        }
        OpResult::ScreenStartFailed { error } => super::screen::start_failed(s, error),
        OpResult::ScreenWheelFlush => super::screen::wheel_flush(),
        OpResult::Cloud { op, result } => {
            super::cloud::result(op, result);
        }
        OpResult::CloudProgress { op, done, total } => super::cloud::progress(op, done, total),
        OpResult::CloudAuth { op, url } => super::cloud::auth(op, url),
        OpResult::CloudExpire => super::cloud::expire_jobs(),
        OpResult::CloudMounts => super::cloud::mounts_tick(),
        op @ (OpResult::DesktopStarted { .. } | OpResult::DesktopStopped { .. }) => super::desktop_share::op(s, op),
        OpResult::Joined { gateway, error } => super::phone_network::joined(gateway, error),
        OpResult::NetworkOpened { ssid, password, error } => super::computer_network::opened(ssid, password, error),
        OpResult::Connected { error } => {
            super::computer_network::connected(error.clone().map(|e| clean_error(&e)));
            super::phone_network::connected(error.map(|e| clean_error(&e)));
            s.refresh_peers();
        }
        OpResult::PairingStarted { peer_name, code } => {
            s.outgoing.set(Some(OutgoingPairing { pairing: 1, peer_name, code, waiting_for_peer: false }));
        }
        OpResult::PairingConfirmed { paired, .. } => {
            s.outgoing.set(None);
            if !paired {
                s.notice(tr("Eşleşme reddedildi"));
            }
            s.refresh_peers();
        }
        OpResult::ClipboardSent { error } => match error {
            None => s.notice(tr("Pano gönderildi")),
            Some(e) => {
                s.recent_error.set(true);
                s.notice(trs("Pano gönderilemedi: {}", &[&clean_error(&e)]));
            }
        },
        OpResult::CallAudioTick => super::call::audio_tick(),
        OpResult::AppWheelFlush => super::phone_apps::wheel_flush(),
        OpResult::PhoneAppTimeout => super::phone_apps::pending_timeout(),
        OpResult::GameTick => super::remote::game_tick(),
        OpResult::GamepadRuleTick => super::gamepad_rule::tick(),
        OpResult::GamepadRuleDone(ok) => super::gamepad_rule::done(ok),
        OpResult::DesktopAudioFailed => super::desktop_share::audio_failed(s),
        OpResult::Adb(op) => super::advanced::op(s, op),
        OpResult::GameNow(now) => super::remote::game_now(now),
        OpResult::SyncTick => {
            super::folder_sync::tick(s);
            super::api::tick();
        }
        OpResult::HeldOffers => super::serve_files::release_held(s),
        OpResult::Api { connection, app: Some(app), .. } => super::api::connected(connection, app),
        OpResult::Api { connection, line, .. } => super::api::request(s, connection, &line),
        OpResult::StreamRead { device, path, offset, length, reply } => super::api::stream_read(s, device, path, offset, length, reply),
        OpResult::PreviewRead { device, path, sid, start_ms, reply } => super::api::preview_read(s, device, path, sid, start_ms, reply),
        OpResult::ApiClosed { connection } => super::api::closed(connection),
        OpResult::Notice(text) => s.notice(text),
        OpResult::Pasted(id, dir, placed) => super::api::pasted(id, &dir, &placed),
        OpResult::FakeMessages(lines) => fake_messages(s, &lines),
        OpResult::ShortcutPressed { copy } => {
            super::paste::request(if copy { super::paste::Request::Copy(Vec::new()) } else { super::paste::Request::Text });
        }
        OpResult::Failed { what, error } => {
            s.recent_error.set(true);
            let err = clean_error(&error);
            match what {
                "pairing" if s.outgoing.peek().is_some() => {
                    s.outgoing.set(None);
                    s.notice(trs("Eşleşme başarısız: {}", &[&err]));
                    s.refresh_peers();
                }
                "pairing" => s.notice(trs("Eşleşme başlatılamadı: {}", &[&err])),
                _ => {}
            }
        }
    }
}

impl App {
    /// Applies what the core told (the UI thread); false once the core has stopped.
    pub fn handle_news(&self, news: crate::CoreNews) -> bool {
        match news.0 {
            Some(incoming) => {
                handle(incoming);
                true
            }
            None => false,
        }
    }
    /// Applies the news the core has now, without waiting (Android, on the main thread: the UI's loop while it is
    /// shown, AirLinkService's pump every 50 ms with or without it); the state started first if it wasn't (the
    /// service's process, no window yet). False once the core has stopped.
    pub fn pump_news(&self) -> bool {
        self.start();
        for _ in 0..200 {
            match core_link::poll() {
                core_link::Polled::News(incoming) => handle(incoming),
                core_link::Polled::Nothing => break,
                core_link::Polled::Stopped => return false,
            }
        }
        super::permissions::tick();
        with(|s| super::phone_serve::update(s));
        super::remote_phone::tick();
        super::phone_hotspot::tick();
        super::computer_network::tick();
        // (the core tells devices found and lost on the network, not connections made or closed: a device reached
        // only by its connection — mDNS quiet, as on a phone in the background, or over a phone's or computer's own
        // network — would stay shown as it was; the list is looked at again every two seconds, set only if changed)
        PEERS_LOOKED.with(|t| {
            let now = now_ms();
            if now - t.get() >= 2000 {
                t.set(now);
                with(|s| s.refresh_peers());
            }
        });
        #[cfg(target_os = "android")]
        super::transfer_notes::update();
        // (a computer's pairing QR code read by this phone's camera: paired by its address)
        if with(|s| s.ready.peek()) {
            for address in super::share::take_pair_links() {
                self.pair_address(&address);
            }
        }
        true
    }
    /// Starts the state (once, as Home is first composed).
    pub fn start(&self) {
        if !with(|s| s.ready.peek() || s.paused.peek()) {
            start();
        }
    }
    pub fn sharing_paused(&self) -> bool {
        with(|s| s.paused.value())
    }
    /// Sharing paused (the core stopped: no device reaches this computer, nothing goes on with them) or going on
    /// again (the core started again; or, never started, started now).
    pub fn set_sharing_paused(&self, paused: bool) {
        if paused {
            if with(|s| s.paused.peek() || !s.ready.peek()) {
                return;
            }
            with(|s| {
                s.ready.set(false);
                s.paused.set(true);
                let mut list = s.transfers.peek();
                for t in list.iter_mut().filter(|t| !t.completed && t.error.is_empty()) {
                    t.error = tr("Paylaşım duraklatıldı");
                    t.waiting = false;
                }
                s.transfers.set(list);
                s.prompts.set(Vec::new());
                s.outgoing.set(None);
                // (every device offline here: what went on with them ends, as when they go)
                let mut peers = s.peers.peek();
                for p in peers.iter_mut() {
                    p.online = false;
                }
                s.peers.set(peers);
                super::screen::close(s);
                super::remote::drop_gone(s);
                super::desktop_share::drop_gone(s);
                super::phone_status::peers_changed(s);
            });
            super::call::clear();
            super::phone_apps::close_windows();
            super::desktop_view::close(); // (the screens' sound stops with them: pcm_play.rs)
            core_link::pause();
        } else {
            if with(|s| !s.paused.peek()) {
                if with(|s| !s.ready.peek()) {
                    start(); // (a start that failed: tried again)
                }
                return;
            }
            match core_link::resume() {
                Ok(()) => with(|s| {
                    s.paused.set(false);
                    s.start_error.set(String::new());
                    let node = core_link::node();
                    let mut me = s.me.peek();
                    me.port = node.info().port as i32;
                    s.me.set(me);
                    s.refresh_peers();
                    s.ready.set(true);
                }),
                Err(e) => with(|s| s.notice(trs("Paylaşım sürdürülemedi: {}", &[&e]))),
            }
        }
    }
    /// The pairing QR code's link: this computer's address on the network, its port and name
    /// (airlink://pair?a=192.168.1.5:41234&n=cachyPC); empty off any network.
    pub fn pair_link(&self) -> String {
        let me = with(|s| s.me.peek());
        let Some(address) = local_address() else { return String::new() };
        if me.port == 0 {
            return String::new();
        }
        let name: String = me
            .name
            .bytes()
            .map(|c| if c.is_ascii_alphanumeric() || b"-._~".contains(&c) { (c as char).to_string() } else { format!("%{c:02X}") })
            .collect();
        format!("airlink://pair?a={address}:{}&n={name}", me.port)
    }
    pub fn ready(&self) -> bool {
        with(|s| s.ready.value())
    }
    pub fn start_error(&self) -> String {
        with(|s| s.start_error.value())
    }
    pub fn recent_error(&self) -> bool {
        with(|s| s.recent_error.value())
    }
    pub fn me(&self) -> DeviceInfo {
        with(|s| s.me.value())
    }
    pub fn peers(&self) -> Vec<Peer> {
        with(|s| s.peers.value())
    }
    pub fn paired_peers(&self) -> Vec<Peer> {
        self.peers().into_iter().filter(|p| p.paired).collect()
    }
    pub fn nearby_peers(&self) -> Vec<Peer> {
        self.peers().into_iter().filter(|p| !p.paired && p.online).collect()
    }
    pub fn transfers(&self) -> Vec<Transfer> {
        with(|s| s.transfers.value())
    }
    pub fn prompt(&self) -> Option<Prompt> {
        with(|s| s.prompts.value().into_iter().next())
    }
    pub fn outgoing(&self) -> Option<OutgoingPairing> {
        with(|s| s.outgoing.value())
    }
    pub fn received_count(&self) -> i32 {
        with(|s| s.received_count.value())
    }
    pub fn peer_name(&self, id: &str) -> String {
        self.peers().into_iter().find(|p| p.id == id).map_or_else(|| id.chars().take(8).collect(), |p| p.name)
    }
    pub fn notice(&self, text: &str) {
        with(|s| s.notice(text.to_string()))
    }
    pub fn notice_count(&self) -> i32 {
        with(|s| s.notice_count.value())
    }
    pub fn take_notices(&self) -> Vec<String> {
        with(|s| std::mem::take(&mut *s.notices.borrow_mut()))
    }
    pub fn pair(&self, peer_id: &str) {
        core_link::start_pairing(peer_id.to_string());
    }
    pub fn pair_address(&self, address: &str) {
        if !address.is_empty() {
            core_link::start_pairing_address(address.to_string());
        }
    }
    pub fn confirm_outgoing(&self, accept: bool) {
        with(|s| {
            let Some(mut current) = s.outgoing.peek() else { return };
            core_link::confirm_pairing(accept);
            if accept {
                current.waiting_for_peer = true;
                s.outgoing.set(Some(current));
            } else {
                s.outgoing.set(None);
            }
        })
    }
    pub fn respond(&self, request_id: u64, accept: bool) {
        if std::env::var_os("KONRUL_DEBUG").is_some() {
            eprintln!("konrul: respond {request_id:#x} {accept}");
        }
        if request_id & super::api::APP_PROMPT_BIT != 0 {
            return with(|s| super::api::answer_app(s, request_id, accept, 0));
        }
        if let Some(node) = core_link::try_node() {
            node.respond(request_id, accept);
        }
        with(|s| s.remove_prompt(request_id));
        super::notify::prompt_gone(request_id);
    }
    /// An app's question allowed for 30 days (instead of for good).
    pub fn allow_app_for_a_while(&self, request_id: u64) {
        with(|s| super::api::answer_app(s, request_id, true, 30));
    }
    pub fn forget(&self, peer_id: &str) {
        let Some(node) = core_link::try_node() else { return };
        let _ = node.forget_peer(peer_id);
        with(|s| s.refresh_peers());
    }
    pub fn rename_peer(&self, peer_id: &str, name: &str) {
        with(|s| {
            let own = s.peers.peek().into_iter().find(|p| p.id == peer_id).map(|p| p.device_name).unwrap_or_default();
            if name.is_empty() || name == own {
                s.aliases.borrow_mut().remove(peer_id);
            } else {
                s.aliases.borrow_mut().insert(peer_id.to_string(), name.to_string());
            }
            s.save_aliases();
            s.refresh_peers();
        })
    }
    pub fn set_trusted(&self, peer_id: &str, on: bool) {
        let Some(node) = core_link::try_node() else { return };
        if node.set_peer_auto_accept(peer_id, on).unwrap_or(false) {
            with(|s| s.refresh_peers());
        }
    }
    pub fn send_files(&self, peer_id: &str, paths: Vec<String>) {
        core_link::send_files(peer_id.to_string(), paths.iter().map(PathBuf::from).collect());
    }
    pub fn cancel_transfer(&self, transfer_id: &str) {
        let Some(node) = core_link::try_node() else { return };
        if !node.cancel_transfer(transfer_id) {
            self.notice(&tr("Aktarım zaten bitmiş"));
        }
    }
    pub fn file_history(&self) -> Vec<FileRecord> {
        with(|s| {
            s.files_on_disk.value();
            s.file_history.value()
        })
    }
    pub fn forget_file_record(&self, id: i64) {
        with(|s| {
            let mut list = s.file_history.peek();
            list.retain(|f| f.id != id);
            s.file_history.set(list);
            s.save_file_history();
        })
    }
    pub fn delete_file(&self, id: i64) -> bool {
        with(|s| {
            let Some(f) = s.file_history.peek().into_iter().find(|f| f.id == id) else { return false };
            let path = std::path::Path::new(&f.path);
            let r = match std::fs::symlink_metadata(path) {
                Err(_) => Ok(()),
                Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
                Ok(_) => std::fs::remove_file(path),
            };
            if let Err(e) = r {
                s.notice(format!("Dosya silinemedi: {e}"));
                return false;
            }
            s.files_on_disk.set(s.files_on_disk.peek() + 1); // (its card redrawn as deleted)
            true
        })
    }
    pub fn clear_file_history(&self) {
        with(|s| {
            s.file_history.set(Vec::new());
            s.save_file_history();
        })
    }
    pub fn files_grid(&self) -> bool {
        with(|s| s.files_grid.value())
    }
    pub fn set_files_grid(&self, grid: bool) {
        with(|s| {
            s.files_grid.set(grid);
            if let Some(path) = s.setting_path("files-layout") {
                let _ = std::fs::write(path, if grid { "grid" } else { "list" });
            }
        })
    }
    pub fn clipboard_history(&self) -> Vec<ClipboardItem> {
        with(|s| s.clipboard_history.value())
    }
    pub fn remove_clipboard_item(&self, id: i64) {
        with(|s| {
            let mut list = s.clipboard_history.peek();
            list.retain(|i| i.id != id);
            s.clipboard_history.set(list);
        })
    }
    pub fn clear_clipboard_history(&self) {
        with(|s| s.clipboard_history.set(Vec::new()))
    }
    pub fn drop_passwords(&self) {
        with(|s| {
            let mut list = s.clipboard_history.peek();
            if list.iter().any(|i| i.sensitive) {
                list.retain(|i| !i.sensitive);
                s.clipboard_history.set(list);
            }
        })
    }
    pub fn copied_clipboard_item(&self, id: i64) {
        with(|s| {
            let mut list = s.clipboard_history.peek();
            list.retain(|i| !(i.id == id && i.sensitive));
            s.clipboard_history.set(list);
        })
    }
    pub fn send_clipboard(&self, peer_id: &str, text: &str) {
        with(|s| {
            if text.is_empty() {
                s.notice(tr("Pano boş"));
                return;
            }
            // Sent by hand: a password goes, marked so.
            let secret = {
                let c = s.clip.borrow();
                text == c.last && c.last_sensitive
            };
            core_link::send_clipboard(peer_id.into(), text.into(), secret);
            s.remember_clipboard(peer_id, text, false, secret);
        })
    }
    /// Files dropped on a device's card: their paths sent; file:// links taken as paths, others not (yet).
    pub fn send_dropped(&self, peer_id: &str, paths: Vec<String>, uris: Vec<String>) {
        if std::env::var_os("KONRUL_DEBUG").is_some() {
            eprintln!("konrul: dropped {paths:?} {uris:?}");
        }
        let mut files = paths;
        if files.is_empty() {
            files = uris.iter().filter_map(|u| crate::files::path_of_file_uri(u)).collect();
        }
        if files.is_empty() {
            // (a computer's drops come as paths or file:// links; Android's content:// staged first is the Android port's)
            with(|s| s.notice(tr("Bırakılan öğede dosya yok")));
            return;
        }
        self.send_files(peer_id, files);
    }
    pub fn take_incoming_clipboard(&self) -> Vec<String> {
        with(|s| {
            let mut c = s.clip.borrow_mut();
            let list = std::mem::take(&mut c.incoming);
            if let Some(last) = list.last() {
                c.last = last.clone(); // set here: not to be sent back
            }
            list
        })
    }
    pub fn incoming_clipboard_secret(&self) -> bool {
        with(|s| s.clip.borrow().last_sensitive)
    }
    pub fn clear_finished_transfers(&self) {
        with(|s| {
            let mut list = s.transfers.peek();
            list.retain(|t| t.active());
            s.transfers.set(list);
        })
    }
}


/// This computer's address on its network (the one a route out goes from); none off any network.
fn local_address() -> Option<String> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?; // (no packet is sent: only the route is looked up)
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then(|| ip.to_string())
}

/// A device's app message, to the module it is for (the phone's SMS and calls list last).
fn app_message(s: &State, peer_id: &str, peer_name: &str, kind: &str, body: &serde_json::Value) {
    let _ = super::paste::handle(s, peer_id, kind, body)
        || super::api::answer(s, peer_id, kind, body)
        || super::app_relay::handle(s, peer_id, kind, body)
        || super::folder_sync::handle(s, peer_id, kind, body)
        || super::remote_phone::handle(s, peer_id, kind, body)
        || super::phone_audio::handle(peer_id, kind, body)
        || super::phone_serve::handle(s, peer_id, kind, body)
        || super::serve_files::handle(s, peer_id, kind, body)
        || super::device_files::handle(s, peer_id, kind, body)
        || super::phone_apps::handle(kind, body)
        || super::phone_status::handle(s, peer_id, kind, body)
        || super::call::handle(peer_id, kind, body)
        || super::remote::handle(s, peer_id, peer_name, kind, body)
        || super::desktop_view::handle(s, peer_id, kind, body)
        || super::screen::handle(s, peer_id, kind, body)
        || super::desktop_share::handle(s, peer_id, peer_name, kind, body)
        || {
            super::phone::handle(s, peer_id, kind, body);
            true
        };
}
