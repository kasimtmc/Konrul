//! A phone's microphone as its gamepad's (the DualSense's) on this computer (the C++ app's platform_desktop
//! virtualMicWrite / virtualMicStop): what a phone allowed to drive this computer sends on the media stream
//! "mic_gamepad" (48 kHz mono s16le) goes to a source of Konrul's own, "DualSense Wireless Controller".
//! Linux: PipeWire/PulseAudio's module-pipe-source, fed through a FIFO; made at the first sound, taken out when the
//! stream or the phone's driving ends (and as Konrul ends). Elsewhere nothing (as the C++ app).

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

const STREAM: &str = "mic_gamepad";

/// The phones whose microphone is listened to (a thread each).
static LISTENING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn listening(peer: &str) -> bool {
    LISTENING.lock().unwrap().as_ref().is_some_and(|l| l.contains(peer))
}

/// Listens to `peer`'s microphone (now allowed to drive this computer).
pub fn listen(peer: &str) {
    if !cfg!(target_os = "linux") {
        return;
    }
    if !LISTENING.lock().unwrap().get_or_insert_with(HashSet::new).insert(peer.to_string()) {
        return;
    }
    let peer = peer.to_string();
    std::thread::spawn(move || {
        while listening(&peer) {
            if let Some(node) = crate::core_link::try_node() {
                while let Some(pcm) = node.take_media(&peer, STREAM) {
                    if pcm.len() % 2 == 0 {
                        imp::write(&pcm);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
}

/// `peer` no longer drives this computer: its microphone not listened to; the source goes when nobody's is.
pub fn stop_listening(peer: &str) {
    let none_left = {
        let mut l = LISTENING.lock().unwrap();
        let set = l.get_or_insert_with(HashSet::new);
        set.remove(peer);
        set.is_empty()
    };
    if none_left {
        stop();
    }
}

/// The source taken out (made again at the next sound).
pub fn stop() {
    imp::stop();
}

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::CString;
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    const SOURCE: &str = "airlink_dualsense_mic";

    struct Mic {
        fd: i32,
        module: String,
        fifo: String,
    }

    static MIC: Mutex<Option<Mic>> = Mutex::new(None);
    /// When making the source last failed (tried again 5 s on, not at every piece).
    static FAILED: Mutex<Option<std::time::Instant>> = Mutex::new(None);

    /// pactl's output, if it went (arguments passed directly, never through a shell).
    fn pactl(args: &[&str]) -> Option<String> {
        let out = Command::new("pactl").args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn open() -> Option<Mic> {
        // One left by a Konrul (or AirLink) that ended without taking it out goes first.
        for line in pactl(&["list", "short", "modules"]).unwrap_or_default().lines() {
            if line.contains(SOURCE) {
                if let Some(index) = line.split('\t').next() {
                    let _ = pactl(&["unload-module", index]);
                }
            }
        }
        let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
        let fifo = format!("{runtime}/airlink-dualsense-mic");
        let c_fifo = CString::new(fifo.clone()).ok()?;
        unsafe {
            libc::unlink(c_fifo.as_ptr());
            if libc::mkfifo(c_fifo.as_ptr(), 0o600) != 0 {
                return None;
            }
        }
        let module = pactl(&["load-module", "module-pipe-source", &format!("source_name={SOURCE}"), &format!("file={fifo}"),
                             "format=s16le", "rate=48000", "channels=1",
                             "source_properties=device.description='DualSense\\ Wireless\\ Controller' device.icon_name=input-gaming"])
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let Some(module) = module else {
            unsafe { libc::unlink(c_fifo.as_ptr()) };
            return None;
        };
        // (non-blocking: a full pipe leaves a piece out rather than waiting)
        let fd = unsafe { libc::open(c_fifo.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        let mic = Mic { fd, module, fifo };
        if fd < 0 {
            close(mic);
            return None;
        }
        Some(mic)
    }

    fn close(mic: Mic) {
        if mic.fd >= 0 {
            unsafe { libc::close(mic.fd) };
        }
        let _ = pactl(&["unload-module", &mic.module]);
        if let Ok(c) = CString::new(mic.fifo) {
            unsafe { libc::unlink(c.as_ptr()) };
        }
    }

    pub fn write(pcm: &[u8]) {
        let mut mic = MIC.lock().unwrap();
        if mic.is_none() {
            let mut failed = FAILED.lock().unwrap();
            if failed.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5)) {
                return;
            }
            *mic = open();
            *failed = if mic.is_none() { Some(std::time::Instant::now()) } else { None };
        }
        if let Some(m) = mic.as_ref() {
            unsafe { libc::write(m.fd, pcm.as_ptr() as *const libc::c_void, pcm.len()) };
        }
    }

    pub fn stop() {
        if let Some(mic) = MIC.lock().unwrap().take() {
            close(mic);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub fn write(_: &[u8]) {}
    pub fn stop() {}
}
