//! This computer's sound, captured while its screen is shared with the sound on (the C++ app's
//! desktop_audio_capture.cpp): 48 kHz mono s16le, handed on in 100 ms pieces (9600 bytes). The computer itself goes
//! quiet meanwhile (the sound is the viewer's).
//! Linux: a silent sink of Konrul's own (pactl's module-null-sink); the other programs' playback is moved there (looked
//! at every 300 ms: new players too) and its monitor recorded (parec); at the end they go back and the sink goes.
//! Windows: WASAPI's loopback of the default output, which is muted meanwhile (unless it already was).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// 100 ms of 48 kHz, mono, signed 16-bit PCM.
const PACKET_BYTES: usize = 9600;

type OnPacket = Arc<dyn Fn(Vec<u8>) + Send + Sync>;

struct Running {
    stop: Arc<AtomicBool>,
    worker: std::thread::JoinHandle<()>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// Cuts what comes into 100 ms pieces (`None`: that much silence).
struct Packets {
    partial: Vec<u8>,
    on_packet: OnPacket,
}

impl Packets {
    fn new(on_packet: OnPacket) -> Self {
        Packets { partial: Vec::with_capacity(PACKET_BYTES), on_packet }
    }

    fn append(&mut self, mut data: Option<&[u8]>, mut size: usize) {
        while size > 0 {
            let count = size.min(PACKET_BYTES - self.partial.len());
            match data {
                Some(d) => {
                    self.partial.extend_from_slice(&d[..count]);
                    data = Some(&d[count..]);
                }
                None => self.partial.resize(self.partial.len() + count, 0),
            }
            size -= count;
            if self.partial.len() == PACKET_BYTES {
                (self.on_packet)(std::mem::replace(&mut self.partial, Vec::with_capacity(PACKET_BYTES)));
            }
        }
    }
}

/// Starts capturing (a capture already going ends first): each piece to `on_packet` (on a thread of the capture's);
/// `on_failed` once, if the sound could not be captured (not when stopped).
pub fn start(on_packet: impl Fn(Vec<u8>) + Send + Sync + 'static, on_failed: impl FnOnce() + Send + 'static) {
    stop();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let on_packet: OnPacket = Arc::new(on_packet);
    let worker = std::thread::spawn(move || {
        if !imp::run(&flag, Packets::new(on_packet)) && !flag.load(Ordering::SeqCst) {
            on_failed();
        }
    });
    *RUNNING.lock().unwrap() = Some(Running { stop, worker });
}

/// Ends the capture (the computer's sound back as it was), waiting for it.
pub fn stop() {
    let running = RUNNING.lock().unwrap().take();
    if let Some(r) = running {
        r.stop.store(true, Ordering::SeqCst);
        let _ = r.worker.join();
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Packets;
    use serde_json::Value;
    use std::io::Read;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    /// pactl's output, if it went (arguments passed directly, never through a shell).
    fn pactl(args: &[&str]) -> Option<String> {
        let out = Command::new("pactl").args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn json(args: &[&str]) -> Vec<Value> {
        let mut all = vec!["-f", "json"];
        all.extend_from_slice(args);
        pactl(&all).and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok()).unwrap_or_default()
    }

    fn sink_index(name: &str) -> Option<u64> {
        json(&["list", "sinks"]).iter().find(|s| s["name"].as_str() == Some(name)).and_then(|s| s["index"].as_u64())
    }

    /// The silent sink, while it is there: the playback moved to it goes back when it goes.
    struct Route {
        module: String,
        original: String,
        original_index: u64,
        shared: String,
        shared_index: u64,
    }

    impl Route {
        fn create() -> Option<Route> {
            let original = pactl(&["get-default-sink"])?.trim().to_string();
            let original_index = sink_index(&original)?;
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let shared = format!("airlink_share_{nanos}");
            let module = pactl(&["load-module", "module-null-sink", &format!("sink_name={shared}"),
                                 "sink_properties=device.description=Konrul"])?
                .trim()
                .to_string();
            let mut route = Route { module, original, original_index, shared, shared_index: u64::MAX };
            route.shared_index = sink_index(&route.shared)?; // (else Drop unloads it)
            Some(route)
        }

        /// The playback on `from` moved to `to` (Konrul's own staying, when `leave_ours`).
        fn move_streams(&self, from: u64, to: &str, leave_ours: bool) -> bool {
            let Some(text) = pactl(&["-f", "json", "list", "sink-inputs"]) else { return false };
            let Ok(inputs) = serde_json::from_str::<Vec<Value>>(&text) else { return false };
            let me = std::process::id().to_string();
            for input in inputs {
                if input["sink"].as_u64() != Some(from) {
                    continue;
                }
                let props = &input["properties"];
                let app = props["application.name"].as_str().unwrap_or_default();
                if leave_ours && (props["application.process.id"].as_str() == Some(&me) || app == "Konrul" || app == "AirLink") {
                    continue;
                }
                if let Some(index) = input["index"].as_u64() {
                    let _ = pactl(&["move-sink-input", &index.to_string(), to]);
                }
            }
            true
        }

        fn redirect(&self) -> bool {
            self.move_streams(self.original_index, &self.shared, true)
        }
    }

    impl Drop for Route {
        fn drop(&mut self) {
            if self.shared_index != u64::MAX {
                self.move_streams(self.shared_index, &self.original, false);
            }
            let _ = pactl(&["unload-module", &self.module]);
        }
    }

    struct Recorder(Child);

    impl Drop for Recorder {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn run(stop: &AtomicBool, mut packets: Packets) -> bool {
        let Some(route) = Route::create() else { return false };
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let Ok(child) = Command::new("parec")
            .args([&format!("--device={}.monitor", route.shared), "--format=s16le", "--rate=48000", "--channels=1",
                   "--raw", "--latency-msec=50", "--client-name=Konrul", "--stream-name=Ekran paylaşımı sesi"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let mut recorder = Recorder(child);
        let Some(mut out) = recorder.0.stdout.take() else { return false };
        // (what parec records, on a thread of its own: it ends when parec does)
        let reader = std::thread::spawn(move || {
            let mut buf = vec![0u8; 4800];
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                packets.append(Some(&buf[..n]), n);
            }
        });
        let mut ok = true;
        while !stop.load(Ordering::SeqCst) {
            if !route.redirect() || reader.is_finished() {
                ok = false;
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        drop(recorder);
        let _ = reader.join();
        drop(route);
        ok
    }
}

#[cfg(windows)]
mod imp {
    use super::Packets;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;

    /// The output muted while it is captured, unmuted after (if it wasn't already muted).
    struct Muted(Option<IAudioEndpointVolume>);

    impl Drop for Muted {
        fn drop(&mut self) {
            if let Some(endpoint) = &self.0 {
                unsafe {
                    let _ = endpoint.SetMute(false, std::ptr::null());
                }
            }
        }
    }

    unsafe fn capture(stop: &AtomicBool, packets: &mut Packets) -> windows::core::Result<bool> {
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let client: IAudioClient = device.Activate(CLSCTX_INPROC_SERVER, None)?;
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 1,
                nSamplesPerSec: 48000,
                nAvgBytesPerSec: 96000,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
            let reader: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            let endpoint: IAudioEndpointVolume = match device.Activate(CLSCTX_INPROC_SERVER, None) {
                Ok(e) => e,
                Err(e) => {
                    let _ = client.Stop();
                    return Err(e);
                }
            };
            let _muted = if endpoint.GetMute()?.as_bool() {
                Muted(None)
            } else {
                endpoint.SetMute(true, std::ptr::null())?;
                Muted(Some(endpoint))
            };
            let mut ok = true;
            while !stop.load(Ordering::SeqCst) {
                let Ok(pending) = reader.GetNextPacketSize() else { ok = false; break };
                if pending == 0 {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut buffer_flags = 0u32;
                if reader.GetBuffer(&mut data, &mut frames, &mut buffer_flags, None, None).is_err() {
                    ok = false;
                    break;
                }
                let size = frames as usize * 2;
                if buffer_flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    packets.append(None, size);
                } else {
                    packets.append(Some(std::slice::from_raw_parts(data, size)), size);
                }
                if reader.ReleaseBuffer(frames).is_err() {
                    ok = false;
                    break;
                }
            }
            let _ = client.Stop();
            Ok(ok)
        }
    }

    pub fn run(stop: &AtomicBool, mut packets: Packets) -> bool {
        unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return false;
            }
            let ok = capture(stop, &mut packets).unwrap_or(false);
            CoUninitialize();
            ok
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use super::Packets;
    use std::sync::atomic::AtomicBool;
    pub fn run(_: &AtomicBool, _: Packets) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_100_ms() {
        let got = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let sink = got.clone();
        let mut p = Packets::new(Arc::new(move |pkt| sink.lock().unwrap().push(pkt)));
        p.append(Some(&[1u8; 5000]), 5000);
        assert!(got.lock().unwrap().is_empty());
        p.append(None, 5000); // (4600 silence closes the first, 400 left)
        p.append(Some(&[2u8; 9200]), 9200);
        let got = got.lock().unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|g| g.len() == PACKET_BYTES));
        assert_eq!(&got[0][..5000], &[1u8; 5000][..]);
        assert!(got[0][5000..].iter().all(|&b| b == 0));
        assert!(got[1][..400].iter().all(|&b| b == 0));
        assert!(got[1][400..].iter().all(|&b| b == 2));
    }
}
