//! The core, started once on a tokio runtime of its own. The UI thread calls it through plain functions; what
//! comes back (the core's events, the results of the operations it started) waits in `wait()`, which the UI calls
//! off its thread.

use airlink_core::{Event, Node, NodeConfig, OutgoingPairing};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use tokio::sync::{broadcast, mpsc};

/// The result of an operation the UI started.
#[derive(Debug)]
pub enum OpResult {
    /// Offers held for a device's files.upload: their time is up.
    HeldOffers,
    /// The local API: a connection came (`app`: its program), or a request line of it.
    Api { connection: u64, app: Option<crate::api_server::ApiApp>, line: String },
    ApiClosed { connection: u64 },
    /// files.stream: a piece of another device's file, its bytes (or None) sent back.
    StreamRead { device: String, path: String, offset: i64, length: i64, reply: tokio::sync::oneshot::Sender<Option<Vec<u8>>> },
    /// files.stream's preview: the next piece of another device's video made 720p (empty at its end), or None.
    PreviewRead { device: String, path: String, sid: String, start_ms: i64, reply: tokio::sync::oneshot::Sender<Option<Vec<u8>>> },
    /// Folder syncs' clock (every 5 s).
    SyncTick,
    /// A call's audio here: its twice-a-second look (model/call.rs audio_tick).
    CallAudioTick,
    /// The wheel's turns over phone apps' windows, sent (model/phone_apps.rs).
    AppWheelFlush,
    /// A shortcut's app still waiting for the phone after 30 s.
    PhoneAppTimeout,
    /// Time to look at the game played here again; and what it is (`gamepad.theme`'s body).
    GameTick,
    GameNow(String),
    GamepadRuleTick,
    GamepadRuleDone(bool),
    DesktopAudioFailed,
    /// Our pairing attempt reached the device: its code to compare.
    PairingStarted { peer_name: String, code: String },
    /// Our side's answer was sent; the other's came: paired or not.
    PairingConfirmed { peer_name: String, paired: bool },
    /// The clipboard went (or didn't).
    ClipboardSent { error: Option<String> },
    /// Something failed (pairing, sending): the text for the snackbar.
    Failed { what: &'static str, error: String },
    /// Work done off the UI thread: what to say (the snackbar's).
    Notice(String),
    /// An app's paste (its id) is in: the folder and where its files went.
    Pasted(u64, String, Vec<std::path::PathBuf>),
    /// Tests: KONRUL_FAKE_MESSAGES' lines after a "wait".
    FakeMessages(String),
    /// One of Konrul's global shortcuts pressed (Windows': its own hotkeys): the copy one or the paste one.
    ShortcutPressed { copy: bool },
    /// A phone's conversations to ask again (a sent or received SMS, recorded on the phone a little later).
    SmsRefresh,
    /// This computer joined (or failed to join) a phone's own Wi-Fi network: Konrul on the phone is at its gateway.
    Joined { gateway: String, error: String },
    /// This computer's own Wi-Fi network opened (or why not).
    NetworkOpened { ssid: String, password: String, error: String },
    /// connect_address reached the device (or not: why).
    Connected { error: Option<String> },
    /// An update check's end: the newer release, none, or why not; `silent`: the automatic one's.
    UpdateChecked { result: Result<Option<airlink_update::Release>, String>, silent: bool },
    /// Time for the automatic update check.
    UpdateTick,
    /// Time to look again whether the watched phone came back (the proximity lock).
    ProximityCheck,
    /// An update's download: its progress, and its file (or why not).
    UpdateProgress { done: u64, total: u64 },
    UpdateDownloaded { result: Result<std::path::PathBuf, String> },
    /// The update put in place (None) or why not.
    UpdateApplied { error: Option<String> },
    /// A shared screen's newest frame, decoded (`peer`'s stream `name`).
    MediaFrame { peer: String, name: String, width: i32, height: i32, rgba: Vec<u8> },
    /// screen.start could not be sent.
    ScreenStartFailed { error: String },
    /// Time to send the scroll wheel's gathered ticks.
    ScreenWheelFlush,
    /// This computer's screen shared with `peer`.
    DesktopStarted { peer: String },
    /// The share ended (`error`: why it could not start or go on).
    DesktopStopped { peer: String, error: Option<String> },
    /// A cloud drive operation's end (its value as JSON, or why not: "cancelled" when cancelled).
    Cloud { op: u64, result: Result<serde_json::Value, String> },
    /// A cloud transfer's progress.
    CloudProgress { op: u64, done: u64, total: u64 },
    /// A cloud sign-in's page, to open in the browser.
    CloudAuth { op: u64, url: String },
    /// Time to take finished cloud transfers' cards off.
    CloudExpire,
    /// Time to read the mounted drives again.
    CloudMounts,
    /// Advanced mode's wireless debugging (model/advanced.rs).
    Adb(crate::model::advanced::AdbOp),
}

/// What `wait()` brings.
#[derive(Debug)]
pub enum Incoming {
    Core(Event),
    Op(OpResult),
}

struct Core {
    rt: tokio::runtime::Runtime,
    /// The running node: replaced as sharing goes on again after a pause (stopped meanwhile).
    node: std::sync::RwLock<Option<Node>>,
    cfg: NodeConfig,
    /// The node's events, forwarded (by `forward`'s task, the running node's) into one channel that lasts.
    events: mpsc::UnboundedSender<Event>,
    forward: Mutex<Option<tokio::task::JoinHandle<()>>>,
    wait: Mutex<(mpsc::UnboundedReceiver<Event>, mpsc::UnboundedReceiver<OpResult>)>,
    ops: mpsc::UnboundedSender<OpResult>,
    outgoing: Mutex<Option<OutgoingPairing>>,
}

static CORE: OnceLock<Core> = OnceLock::new();

/// Starts the core. `KONRUL_DATA_DIR` sets its folder; `KONRUL_TEST` keeps it off the fixed port and unannounced
/// (beside a running Konrul); with it `KONRUL_PORT` gives the port.
pub fn start() -> anyhow::Result<()> {
    let dir = std::env::var_os("KONRUL_DATA_DIR").map(PathBuf::from);
    let cfg = NodeConfig::with_defaults(dir.clone())?;
    start_with(cfg, dir)
}

/// The core on a phone (Android: MainActivity's nativeInit): its data in the app's files, what it receives in
/// `download_dir`, its name the phone's unless one was given in Settings. Once a process (a second call: nothing).
pub fn start_on_phone(data_dir: PathBuf, download_dir: PathBuf, device_name: String) -> anyhow::Result<()> {
    if CORE.get().is_some() {
        return Ok(());
    }
    let mut cfg = NodeConfig::with_defaults(Some(data_dir))?;
    let _ = std::fs::create_dir_all(&download_dir);
    cfg.download_dir = download_dir;
    if !device_name.is_empty() && airlink_core::read_saved_name(&cfg.data_dir).is_none() {
        cfg.device_name = device_name;
    }
    start_with(cfg, None)
}

fn start_with(mut cfg: NodeConfig, dir: Option<PathBuf>) -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    if std::env::var_os("KONRUL_TEST").is_some() {
        // (`KONRUL_PORT`: a fixed one, for two test copies to pair by address)
        cfg.port = std::env::var("KONRUL_PORT").ok().and_then(|p| p.parse().ok());
        cfg.advertise = false;
        // (`KONRUL_NO_BROWSE`: no devices from the network either, for screens that don't move under a script)
        cfg.browse = std::env::var_os("KONRUL_NO_BROWSE").is_none();
        // (what a test copy receives stays in its data folder, never in the user's Downloads)
        if let Some(d) = &dir {
            cfg.download_dir = d.join("received");
        }
    }
    let node = rt.block_on(Node::start(cfg.clone()))?;
    let (ops, ops_rx) = mpsc::unbounded_channel();
    let (events, events_rx) = mpsc::unbounded_channel();
    let wait = Mutex::new((events_rx, ops_rx));
    let _ = CORE.set(Core {
        rt,
        node: std::sync::RwLock::new(Some(node)),
        cfg,
        events,
        forward: Mutex::new(None),
        wait,
        ops,
        outgoing: Mutex::new(None),
    });
    forward();
    on_signal_end();
    Ok(())
}

/// The running node's events into the lasting channel (the task before it stopped).
fn forward() {
    let c = core();
    let Some(node) = try_node() else { return };
    let mut rx = node.subscribe();
    let tx = c.events.clone();
    let task = c.rt.spawn(async move {
        loop {
            match rx.recv().await {
                Ok(e) => {
                    if tx.send(e).is_err() {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    });
    if let Some(old) = c.forward.lock().unwrap().replace(task) {
        old.abort();
    }
}

/// Sharing paused: the node stops (its connections, its port and the network's announcements); nothing reaches
/// this computer until [`resume`].
pub fn pause() {
    let c = core();
    if let Some(task) = c.forward.lock().unwrap().take() {
        task.abort();
    }
    *c.outgoing.lock().unwrap() = None;
    // (taken out, so that the last handle on its socket goes with it: the port free for the next one)
    let Some(node) = c.node.write().unwrap().take() else { return };
    c.rt.block_on(node.shutdown());
    drop(node);
}

/// Sharing goes on: a node of the same settings started again (or why not).
pub fn resume() -> Result<(), String> {
    let c = core();
    let node = c.rt.block_on(Node::start(c.cfg.clone())).map_err(|e| format!("{e:#}"))?;
    *c.node.write().unwrap() = Some(node);
    forward();
    Ok(())
}

/// Ended by a signal (a logout, `kill`, Ctrl+C), Konrul still unmounts its cloud drives: a FUSE folder left behind
/// stays broken ("Transport endpoint is not connected") until it is unmounted by hand.
fn on_signal_end() {
    #[cfg(unix)]
    core().rt.spawn(async {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut term), Ok(mut int), Ok(mut hup)) =
            (signal(SignalKind::terminate()), signal(SignalKind::interrupt()), signal(SignalKind::hangup()))
        else {
            return;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
            _ = hup.recv() => {}
        }
        let _ = tokio::task::spawn_blocking(cloud::shutdown).await;
        std::process::exit(0);
    });
}

pub fn started() -> bool {
    CORE.get().is_some()
}

fn core() -> &'static Core {
    CORE.get().expect("the core is started before the UI")
}

/// The running node; none while sharing is paused.
pub fn try_node() -> Option<Node> {
    core().node.read().unwrap().clone()
}

/// The running node (only while it runs: [`try_node`] where sharing may be paused).
pub fn node() -> Node {
    try_node().expect("Konrul's core runs")
}

/// Blocks until the core tells something or an operation ends; `None` once the core has stopped.
pub fn wait() -> Option<Incoming> {
    let c = core();
    let mut guard = c.wait.lock().unwrap();
    let (events, ops) = &mut *guard;
    c.rt.block_on(async {
        loop {
            tokio::select! {
                e = events.recv() => match e {
                    Some(e) => {
                        // (an allowed phone's touchpad or gamepad input goes to its virtual device now, not after the UI
                        // thread's turn)
                        if matches!(e, airlink_core::Event::AppMessage { .. })
                            && serde_json::to_value(&e).is_ok_and(|v| airlink_remote::play_now(&v))
                        {
                            continue;
                        }
                        return Some(Incoming::Core(e));
                    }
                    None => return None,
                },
                o = ops.recv() => return o.map(Incoming::Op),
            }
        }
    })
}

/// What [`poll`] found.
pub enum Polled {
    News(Incoming),
    Nothing,
    Stopped,
}

/// The core's next news if one is there, without waiting (Android: the main thread's pump, every 50 ms, as the C++
/// app's; a blocking [`wait`] on a thread of the UI's would lose the news that comes after its window closed).
/// Nothing while another thread waits.
pub fn poll() -> Polled {
    use tokio::sync::mpsc::error::TryRecvError;
    let Some(c) = CORE.get() else { return Polled::Nothing };
    let Ok(mut guard) = c.wait.try_lock() else { return Polled::Nothing };
    let (events, ops) = &mut *guard;
    loop {
        match events.try_recv() {
            Ok(e) => {
                if matches!(e, airlink_core::Event::AppMessage { .. })
                    && serde_json::to_value(&e).is_ok_and(|v| airlink_remote::play_now(&v))
                {
                    continue;
                }
                return Polled::News(Incoming::Core(e));
            }
            Err(TryRecvError::Disconnected) => return Polled::Stopped,
            Err(TryRecvError::Empty) => break,
        }
    }
    match ops.try_recv() {
        Ok(o) => Polled::News(Incoming::Op(o)),
        Err(TryRecvError::Disconnected) => Polled::Stopped,
        Err(TryRecvError::Empty) => Polled::Nothing,
    }
}

/// Starts pairing with a device seen on the network; its code comes back as `PairingStarted`.
pub fn start_pairing(peer_id: String) {
    let c = core();
    let Some(node) = try_node() else { return };
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        match node.start_pairing_with(&peer_id).await {
            Ok(p) => {
                let (peer_name, code) = (p.peer().name.clone(), p.code().to_string());
                *core().outgoing.lock().unwrap() = Some(p);
                let _ = ops.send(OpResult::PairingStarted { peer_name, code });
            }
            Err(e) => {
                let _ = ops.send(OpResult::Failed { what: "pairing", error: format!("{e:#}") });
            }
        }
    });
}

/// Starts pairing with an address typed by the user ("192.168.1.5:42424").
pub fn start_pairing_address(address: String) {
    let c = core();
    let Some(node) = try_node() else { return };
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        let r = async {
            let addr: std::net::SocketAddr = address.parse()?;
            node.start_pairing(addr).await
        }
        .await;
        match r {
            Ok(p) => {
                let (peer_name, code) = (p.peer().name.clone(), p.code().to_string());
                *core().outgoing.lock().unwrap() = Some(p);
                let _ = ops.send(OpResult::PairingStarted { peer_name, code });
            }
            Err(e) => {
                let _ = ops.send(OpResult::Failed { what: "pairing", error: format!("{e:#}") });
            }
        }
    });
}

/// Looks for a newer release (off the UI thread).
pub fn check_update(silent: bool) {
    let c = core();
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        let result = airlink_update::check().await.map_err(|e| format!("{e:#}"));
        let _ = ops.send(OpResult::UpdateChecked { result, silent });
    });
}

/// A release file fetched into `dir`, checked against `sums` (its progress told as it comes).
pub fn download_update(url: String, sums: String, dir: std::path::PathBuf) {
    let c = core();
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        let tell = ops.clone();
        // (told at each percent, not each chunk)
        let last = std::sync::atomic::AtomicU64::new(u64::MAX);
        let result = airlink_update::download(&url, &sums, &dir, move |done, total| {
            let step = if total > 0 { done * 100 / total } else { done >> 20 };
            if last.swap(step, std::sync::atomic::Ordering::Relaxed) != step {
                let _ = tell.send(OpResult::UpdateProgress { done, total });
            }
        })
        .await
        .map_err(|e| format!("{e:#}"));
        let _ = ops.send(OpResult::UpdateDownloaded { result });
    });
}

/// The automatic update check's clock: a tick after `first` ms, then every `every` ms.
pub fn update_ticks(first: u64, every: u64) {
    let c = core();
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(first)).await;
        loop {
            if ops.send(OpResult::UpdateTick).is_err() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(every)).await;
        }
    });
}

/// Folder syncs' clock: a tick every 5 s from now on (started once).
pub fn sync_ticks() {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let ops = core().ops.clone();
    core().rt.spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            if ops.send(OpResult::SyncTick).is_err() {
                return;
            }
        }
    });
}

/// Runs `work` off the UI thread; what it brings comes back as an OpResult.
pub fn in_background(work: impl FnOnce() -> OpResult + Send + 'static) {
    let c = core();
    let ops = c.ops.clone();
    c.rt.spawn_blocking(move || {
        let _ = ops.send(work());
    });
}

/// Reaches the device at `address` (an IP, its port the default one) when discovery cannot: a paired one is
/// kept as any other, an unpaired one paired with (its code to compare, as start_pairing_address's).
pub fn connect_address(address: String) {
    let c = core();
    let Some(node) = try_node() else { return };
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        let r = async {
            let addr = address
                .parse::<std::net::SocketAddr>()
                .or_else(|_| address.parse::<std::net::IpAddr>().map(|ip| std::net::SocketAddr::new(ip, airlink_core::DEFAULT_PORT)))?;
            node.connect_address(addr).await
        }
        .await;
        match r {
            Ok((_, Some(p))) => {
                let (peer_name, code) = (p.peer().name.clone(), p.code().to_string());
                *core().outgoing.lock().unwrap() = Some(p);
                let _ = ops.send(OpResult::PairingStarted { peer_name, code });
                let _ = ops.send(OpResult::Connected { error: None });
            }
            Ok((_, None)) => {
                let _ = ops.send(OpResult::Connected { error: None });
            }
            Err(e) => {
                let _ = ops.send(OpResult::Connected { error: Some(format!("{e:#}")) });
            }
        }
    });
}

/// Our answer to our own pairing's code.
pub fn confirm_pairing(accept: bool) {
    let c = core();
    let Some(p) = c.outgoing.lock().unwrap().take() else { return };
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        let peer_name = p.peer().name.clone();
        match p.confirm(accept).await {
            Ok(paired) => {
                let _ = ops.send(OpResult::PairingConfirmed { peer_name, paired });
            }
            Err(e) => {
                let _ = ops.send(OpResult::Failed { what: "pairing", error: format!("{e:#}") });
            }
        }
    });
}

/// Sends files; the transfer shows through the core's events.
pub fn send_files(peer_id: String, paths: Vec<PathBuf>) {
    let c = core();
    let Some(node) = try_node() else { return };
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        if let Err(e) = node.send_files(&peer_id, &paths).await {
            let _ = ops.send(OpResult::Failed { what: "send", error: format!("{e:#}") });
        }
    });
}

/// Sends files as the transfer `transfer_id` (an app's, followed by its id).
pub fn send_files_as(peer_id: String, paths: Vec<PathBuf>, transfer_id: String) {
    let c = core();
    let Some(node) = try_node() else { return };
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        if let Err(e) = node.send_files_as(&peer_id, &paths, &transfer_id).await {
            let _ = ops.send(OpResult::Failed { what: "send", error: format!("{e:#}") });
        }
    });
}

/// Runs a task on the core's runtime.
pub fn spawn(task: impl std::future::Future<Output = ()> + Send + 'static) {
    core().rt.spawn(task);
}

/// Sends clipboard text (a password marked so).
pub fn send_clipboard(peer_id: String, text: String, sensitive: bool) {
    let c = core();
    let Some(node) = try_node() else { return };
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        let r = node.send_clipboard_marked(&peer_id, &text, sensitive).await;
        let _ = ops.send(OpResult::ClipboardSent { error: r.err().map(|e| format!("{e:#}")) });
    });
}

/// What the phones' virtual gamepads hand back (a game's rumble, light bar, mute light), sent to them every 50 ms.
pub fn remote_feedback() {
    let c = core();
    c.rt.spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let out = airlink_remote::poll();
            for m in out.as_array().into_iter().flatten() {
                let (Some(peer), Some(kind)) = (m["peer"].as_str(), m["kind"].as_str()) else { continue };
                let Some(node) = try_node() else { continue };
                let _ = node.send_app_message(peer, kind, m["body"].clone()).await;
            }
        }
    });
}

/// Each stream taken (by its name: "screen", "app:3"…): the run that takes it now.
static MEDIA_RUNS: std::sync::Mutex<Option<std::collections::HashMap<String, u64>>> = std::sync::Mutex::new(None);
static MEDIA_RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn media_running(name: &str, run: u64) -> bool {
    MEDIA_RUNS.lock().unwrap().as_ref().and_then(|m| m.get(name)).copied() == Some(run)
}

/// Takes `peer`'s stream `name` (its newest frame, H.264 in "ALH1" packets or a picture) and decodes it off the UI
/// thread (a decoder each), each frame back as MediaFrame, until stop_media_frames(name) (or another media_frames of
/// that name).
pub fn media_frames(peer: String, name: String) {
    let run = MEDIA_RUN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    MEDIA_RUNS.lock().unwrap().get_or_insert_with(std::collections::HashMap::new).insert(name.clone(), run);
    let c = core();
    let Some(node) = try_node() else { return };
    let ops = c.ops.clone();
    std::thread::spawn(move || {
        let mut decoder = None;
        while media_running(&name, run) {
            if let Some(packet) = node.take_media(&peer, &name) {
                if let Some((width, height, rgba)) = decode_frame(&mut decoder, &packet) {
                    if ops.send(OpResult::MediaFrame { peer: peer.clone(), name: name.clone(), width, height, rgba }).is_err() {
                        return;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    });
}

pub fn stop_media_frames(name: &str) {
    if let Some(m) = MEDIA_RUNS.lock().unwrap().as_mut() {
        m.remove(name);
    }
}

/// A frame as RGBA: an "ALH1" H.264 packet through the stream's decoder (made on its first), else a picture (JPEG).
fn decode_frame(decoder: &mut Option<openh264::decoder::Decoder>, packet: &[u8]) -> Option<(i32, i32, Vec<u8>)> {
    use openh264::formats::YUVSource;
    if let Some(h264) = packet.strip_prefix(b"ALH1") {
        if decoder.is_none() {
            *decoder = openh264::decoder::Decoder::new().ok();
        }
        let image = decoder.as_mut()?.decode(h264).ok().flatten()?;
        let (w, h) = image.dimensions();
        if w == 0 || h == 0 || w > 4096 || h > 4096 {
            return None;
        }
        let mut rgba = vec![0; w * h * 4];
        image.write_rgba8(&mut rgba);
        return Some((w as i32, h as i32, rgba));
    }
    image_rgba(packet)
}

fn image_rgba(bytes: &[u8]) -> Option<(i32, i32, Vec<u8>)> {
    let bitmap = kompoz::prelude::decode_to_image_bitmap(bytes)?;
    Some((bitmap.width(), bitmap.height(), bitmap.pixels().as_ref().clone()))
}

/// Sends `screen.start` to `peer_id`; a failure comes back as ScreenStartFailed.
pub fn start_screen(peer_id: String, body: serde_json::Value) {
    let c = core();
    let Some(node) = try_node() else { return };
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        if let Err(e) = node.send_app_message(&peer_id, "screen.start", body).await {
            let _ = ops.send(OpResult::ScreenStartFailed { error: format!("{e:#}") });
        }
    });
}

/// Where work off the UI thread sends its OpResults.
pub fn ops() -> mpsc::UnboundedSender<OpResult> {
    core().ops.clone()
}

/// An OpResult after `ms`.
pub fn op_in(ms: u64, op: OpResult) {
    let c = core();
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        let _ = ops.send(op);
    });
}

/// Sends an app message to a paired device (`sms.threads_request`, ...); a failure is only logged, as the C++ app's.
pub fn send_app_message(peer_id: String, kind: &'static str, body: serde_json::Value) {
    let c = core();
    let Some(node) = try_node() else { return };
    if std::env::var_os("KONRUL_DEBUG").is_some() {
        let text = body.to_string();
        eprintln!("konrul: send {kind} {}", &text[..text.char_indices().nth(400).map_or(text.len(), |(i, _)| i)]);
    }
    c.rt.spawn(async move {
        if let Err(e) = node.send_app_message(&peer_id, kind, body).await {
            if std::env::var_os("KONRUL_DEBUG").is_some() {
                eprintln!("konrul: {kind} to {peer_id}: {e:#}");
            }
        }
    });
}

/// An app message whose outcome is said (`ok`, or `failed` with the error put for its `{}`), as the C++ app's tracked
/// sends: a notification's reply.
pub fn send_app_message_noticed(peer_id: String, kind: &'static str, body: serde_json::Value, ok: String, failed: String) {
    let c = core();
    let Some(node) = try_node() else { return };
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        let text = match node.send_app_message(&peer_id, kind, body).await {
            Ok(_) => ok,
            Err(e) => failed.replacen("{}", &format!("{e:#}"), 1),
        };
        let _ = ops.send(OpResult::Notice(text));
    });
}

/// [`send_app_message`] with a kind made at run time (Android's Kotlin's; from any thread).
pub fn send_app_message_named(peer_id: String, kind: String, body: serde_json::Value) {
    let c = core();
    let Some(node) = try_node() else { return };
    c.rt.spawn(async move {
        if let Err(e) = node.send_app_message(&peer_id, &kind, body).await {
            if std::env::var_os("KONRUL_DEBUG").is_some() {
                eprintln!("konrul: {kind} to {peer_id}: {e:#}");
            }
        }
    });
}

/// A piece of the media stream `name` to `peer_id` (from any thread).
pub fn send_media(peer_id: &str, name: &str, data: Vec<u8>) {
    let c = core();
    let _enter = c.rt.enter(); // (the media writer task is spawned on the node's runtime)
    if let Some(node) = try_node() {
        let _ = node.send_media(peer_id, name, data);
    }
}

/// The media stream `name` to `peer_id` ends.
pub fn stop_media(peer_id: &str, name: &str) {
    let c = core();
    let _enter = c.rt.enter();
    if let Some(node) = try_node() {
        node.stop_media(peer_id, name);
    }
}

/// Asks the phone's conversations again in `ms` (`OpResult::SmsRefresh`).
pub fn sms_refresh_in(ms: u64) {
    let c = core();
    let ops = c.ops.clone();
    c.rt.spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        let _ = ops.send(OpResult::SmsRefresh);
    });
}

/// This computer's screen, shared with one paired device at a time: frames on
/// the media stream "desktop", the device's desktop.input played here, and the device told how it goes
/// (desktop.started, desktop.stopped).
#[cfg(not(target_os = "android"))]
pub mod desktop {
    use super::{core, OpResult};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    const STREAM: &str = "desktop";

    struct Running {
        peer: String,
        share: airlink_desktop::Share,
    }

    static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

    #[derive(Clone)]
    struct Ctx {
        peer: String,
    }

    impl Ctx {
        /// The share ended (or never started): the device and the app hear why.
        fn finish(&self, reason: &str, error: Option<String>) {
            let c = core();
            if let Some(node) = super::try_node() {
                node.stop_media(&self.peer, STREAM);
            }
            let mut body = json!({ "reason": reason });
            if let Some(e) = &error {
                body["error"] = json!(e);
            }
            let _ = c.ops.send(OpResult::DesktopStopped { peer: self.peer.clone(), error });
            let (Some(node), peer) = (super::try_node(), self.peer.clone()) else { return };
            c.rt.spawn(async move {
                let _ = node.send_app_message(&peer, "desktop.stopped", body).await;
            });
        }
    }

    impl airlink_desktop::Sink for Ctx {
        fn frame(&self, packet: Vec<u8>) {
            let c = core();
            let _enter = c.rt.enter(); // (the media writer task is spawned on the node's runtime)
            if let Some(node) = super::try_node() {
                let _ = node.send_media(&self.peer, STREAM, packet);
            }
        }

        fn ended(&self, reason: &str) {
            let mine = {
                let mut r = RUNNING.lock().unwrap();
                if r.as_ref().is_some_and(|r| r.peer == self.peer) { r.take() } else { None }
            };
            if let Some(old) = mine {
                drop(old);
                self.finish(reason, None);
            }
        }
    }

    pub fn supported() -> bool {
        airlink_desktop::supported()
    }

    /// Starts sharing with `peer` (a share with another device ends). `options`: `{max_width, fps}`.
    pub fn start(peer: String, options: Value) {
        let ctx = Ctx { peer };
        let old = RUNNING.lock().unwrap().take();
        if let Some(old) = old {
            let previous = Ctx { peer: old.peer.clone() };
            drop(old);
            previous.finish("replaced", None);
        }
        let c = core();
        let data_dir = super::node().config().data_dir.clone();
        c.rt.spawn(async move {
            let opts = airlink_desktop::Options {
                data_dir,
                max_width: options["max_width"].as_u64().map_or(1280, |w| w.clamp(320, 1920) as usize),
                fps: options["fps"].as_u64().map_or(12, |f| f.clamp(1, 30) as u32),
            };
            match airlink_desktop::start(opts, Arc::new(ctx.clone())).await {
                Ok(share) => {
                    let (width, height) = share.size();
                    *RUNNING.lock().unwrap() = Some(Running { peer: ctx.peer.clone(), share });
                    let _ = core().ops.send(OpResult::DesktopStarted { peer: ctx.peer.clone() });
                    let body = json!({ "width": width, "height": height });
                    if let Some(node) = super::try_node() {
                        let _ = node.send_app_message(&ctx.peer, "desktop.started", body).await;
                    }
                }
                Err(e) => {
                    let reason = if supported() { "failed" } else { "unsupported" };
                    ctx.finish(reason, Some(format!("{e:#}")));
                }
            }
        });
    }

    /// Ends the share if `peer` (or anyone, when None) has it; the device hears `reason`.
    pub fn stop(peer: Option<&str>, reason: &str) {
        let taken = {
            let mut r = RUNNING.lock().unwrap();
            if r.as_ref().is_some_and(|r| peer.is_none_or(|p| p == r.peer)) { r.take() } else { None }
        };
        if let Some(old) = taken {
            let ctx = Ctx { peer: old.peer.clone() };
            drop(old);
            ctx.finish(reason, None);
        }
    }

    /// Plays a desktop.input body from `peer`, if it has the share.
    pub fn input(peer: &str, body: &str) -> bool {
        let r = RUNNING.lock().unwrap();
        let Some(active) = r.as_ref().filter(|r| r.peer == peer) else { return false };
        match airlink_desktop::Input::parse(body) {
            Ok(i) => {
                active.share.input(i);
                true
            }
            Err(_) => false,
        }
    }
}

/// Cloud drives (airlink-cloud): each operation runs on the core's
/// runtime and ends as OpResult::Cloud; transfers tell CloudProgress, sign-in CloudAuth. Not on Android (the
/// providers' own apps reach their drives there).
pub mod cloud {
    use super::{core, OpResult};
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    #[cfg(not(target_os = "android"))]
    struct Drives {
        cloud: Arc<airlink_cloud::Cloud>,
        mounts: Arc<airlink_mount::Mounts>,
    }
    #[cfg(target_os = "android")]
    struct Drives;

    static DRIVES: OnceLock<Option<Drives>> = OnceLock::new();
    static RUNNING: Mutex<Option<HashMap<u64, tokio::task::AbortHandle>>> = Mutex::new(None);
    static NEXT_OP: AtomicU64 = AtomicU64::new(1);

    #[cfg(not(target_os = "android"))]
    fn drives() -> Option<&'static Drives> {
        DRIVES
            .get_or_init(|| {
                let c = core();
                let data_dir = super::node().config().data_dir.clone();
                let cloud = airlink_cloud::Cloud::new(&data_dir)
                    .map_err(|e| eprintln!("konrul: cloud drives unavailable: {e:#}"))
                    .ok()
                    .map(Arc::new)?;
                let mounts = Arc::new(airlink_mount::Mounts::new(cloud.clone(), c.rt.handle().clone(), &data_dir));
                // (the drives mounted when Konrul last ran, again, off the UI thread)
                if airlink_mount::supported() {
                    let m = mounts.clone();
                    std::thread::spawn(move || m.restore());
                }
                Some(Drives { cloud, mounts })
            })
            .as_ref()
    }

    /// {"providers", "accounts", "mountable", "mounted": {account: folder}}
    pub fn state() -> Value {
        #[cfg(not(target_os = "android"))]
        if let Some(d) = drives() {
            let mounted: serde_json::Map<String, Value> =
                d.mounts.mounted().into_iter().map(|(a, p)| (a, json!(p.to_string_lossy()))).collect();
            return json!({ "providers": d.cloud.providers(), "accounts": d.cloud.accounts(),
                           "mountable": airlink_mount::supported(), "mounted": mounted });
        }
        json!({ "providers": [], "accounts": [], "mountable": false, "mounted": {} })
    }

    pub fn set_english(on: bool) {
        #[cfg(not(target_os = "android"))]
        airlink_cloud::set_english(on);
        #[cfg(target_os = "android")]
        let _ = on;
    }

    /// Runs `work` as a new operation (0: no drives here).
    #[cfg(not(target_os = "android"))]
    fn spawn<T, F>(f: impl FnOnce(Arc<airlink_cloud::Cloud>, u64) -> F) -> u64
    where
        T: serde::Serialize,
        F: std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let Some(d) = drives() else { return 0 };
        let op = NEXT_OP.fetch_add(1, Ordering::SeqCst);
        let work = f(d.cloud.clone(), op);
        let c = core();
        let ops = c.ops.clone();
        // (held while the task is added, so a quick task cannot end before it is listed)
        let mut running = RUNNING.lock().unwrap();
        let task = c.rt.spawn(async move {
            let result = work.await.map(|v| serde_json::to_value(v).unwrap_or(Value::Null)).map_err(|e| format!("{e:#}"));
            RUNNING.lock().unwrap().get_or_insert_with(std::collections::HashMap::new).remove(&op);
            let _ = ops.send(OpResult::Cloud { op, result });
        });
        running.get_or_insert_with(std::collections::HashMap::new).insert(op, task.abort_handle());
        op
    }

    #[cfg(not(target_os = "android"))]
    fn progress(op: u64) -> airlink_cloud::Progress {
        let ops = core().ops.clone();
        let last = Mutex::new(Instant::now() - Duration::from_secs(1));
        Arc::new(move |done, total| {
            let mut last = last.lock().unwrap();
            if done < total && last.elapsed() < Duration::from_millis(100) {
                return;
            }
            *last = Instant::now();
            let _ = ops.send(OpResult::CloudProgress { op, done, total });
        })
    }

    /// Stops a running operation: it ends "cancelled". False if it is not running.
    pub fn cancel(op: u64) -> bool {
        let Some(task) = RUNNING.lock().unwrap().get_or_insert_with(std::collections::HashMap::new).remove(&op) else { return false };
        task.abort();
        let _ = core().ops.send(OpResult::Cloud { op, result: Err("cancelled".into()) });
        true
    }

    #[cfg(not(target_os = "android"))]
    fn entry(json: &str) -> anyhow::Result<airlink_cloud::Entry> {
        Ok(serde_json::from_str(json)?)
    }

    macro_rules! ops {
        ($( $(#[$doc:meta])* fn $name:ident($($arg:ident),*) |$cloud:ident, $op:ident| $body:block )*) => {$(
            $(#[$doc])*
            #[allow(unused_variables)]
            pub fn $name($($arg: String),*) -> u64 {
                #[cfg(not(target_os = "android"))]
                return spawn(|$cloud, $op| async move $body);
                #[cfg(target_os = "android")]
                0
            }
        )*};
    }

    ops! {
        /// Signs in to a provider in the browser (CloudAuth brings the page). Value: the account.
        fn connect(provider) |cloud, op| {
            let p = airlink_cloud::Provider::parse(&provider).ok_or_else(|| anyhow::anyhow!("unknown provider {provider}"))?;
            let ops = core().ops.clone();
            cloud.connect(p, move |url| { let _ = ops.send(OpResult::CloudAuth { op, url }); }).await
        }
        fn disconnect(account) |cloud, op| { tokio::task::spawn_blocking(move || cloud.disconnect(&account)).await? }
        /// A folder's entries ("" is the root).
        fn list(account, folder) |cloud, op| { cloud.list(&account, &folder).await }
        fn search(account, query) |cloud, op| { cloud.search(&account, &query).await }
        /// {"used","total"}
        fn quota(account) |cloud, op| { cloud.quota(&account).await }
        /// An entry (its JSON from a listing) downloaded into `dir`. Value: the file's path.
        fn download(account, entry_json, dir) |cloud, op| {
            let path = cloud.download(&account, &entry(&entry_json)?, &PathBuf::from(dir), progress(op)).await?;
            anyhow::Ok(path.to_string_lossy().into_owned())
        }
        /// A file, or a folder with all it holds, uploaded into `folder`.
        fn upload(account, folder, path) |cloud, op| { cloud.upload(&account, &folder, &PathBuf::from(path), progress(op)).await }
        fn create_folder(account, parent, name) |cloud, op| { cloud.create_folder(&account, &parent, &name).await }
        fn rename(account, id, name) |cloud, op| { cloud.rename(&account, &id, &name).await }
        /// To the drive's recycle bin.
        fn delete(account, id) |cloud, op| { cloud.delete(&account, &id).await }
        /// An image's or video's small picture, cached in `dir`. Value: its file, or null.
        fn thumbnail(account, entry_json, dir) |cloud, op| {
            let path = cloud.thumbnail(&account, &entry(&entry_json)?, &PathBuf::from(dir)).await?;
            anyhow::Ok(path.map(|p| p.to_string_lossy().into_owned()))
        }
    }

    /// Mounts (or unmounts) an account's drive as a folder the file manager shows. Value: the folder, or null.
    pub fn mount(account: String, on: bool) -> u64 {
        #[cfg(not(target_os = "android"))]
        {
            let Some(d) = drives() else { return 0 };
            let op = NEXT_OP.fetch_add(1, Ordering::SeqCst);
            let mounts = d.mounts.clone();
            let ops = core().ops.clone();
            // (fusermount and the sidebars' files: off the runtime's threads)
            std::thread::spawn(move || {
                let result = if on {
                    mounts.mount(&account).map(|p| json!(p.to_string_lossy()))
                } else {
                    mounts.unmount(&account).map(|_| Value::Null)
                };
                let _ = ops.send(OpResult::Cloud { op, result: result.map_err(|e| format!("{e:#}")) });
            });
            op
        }
        #[cfg(target_os = "android")]
        {
            let _ = (account, on);
            0
        }
    }

    /// Unmounts the drives (Konrul ending); they are mounted again as it starts.
    pub fn shutdown() {
        #[cfg(not(target_os = "android"))]
        if let Some(Some(d)) = DRIVES.get() {
            d.mounts.shutdown();
        }
    }
}
