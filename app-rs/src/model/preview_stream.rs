//! files.stream's `quality: "preview"`, on the computer that has the video: the video made 720p (its shorter side,
//! never larger than it is) H.264 and AAC as fragmented MP4 by KompozR's media transformer, started at the position
//! asked (the key frame before it), and handed to the asking device piece by piece as it pulls them
//! (files.preview_read, answered by files.data; files.preview_stop ends it). The export runs on a thread of its own;
//! what it made waits here, at most BUFFER_MOST bytes (the export waits for the device past that), and a preview
//! nobody pulled for IDLE_MS is stopped. A phone has none (its Konrul has no transformer): it answers "unsupported".

use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

/// What a pull gets at most: as files.read's pieces.
const PIECE: usize = 512 * 1024;
/// What waits for the device at most before the export is held back.
const BUFFER_MOST: usize = 16 * 1024 * 1024;
/// A pull waits this long for the export's next bytes before it says so ("preview_stalled").
const PULL_WAIT_MS: u64 = 15_000;
/// A preview nobody pulled this long is stopped (by its own export, which looks while it writes or waits): a player
/// paused this long opens it again.
const IDLE_MS: i64 = 120_000;
/// A device's previews at once (a seek starts another; the oldest goes past this).
const MOST_PER_DEVICE: usize = 3;
/// The preview's shorter side.
const SHORT_SIDE: i32 = 720;

#[derive(Default)]
struct Out {
    bytes: std::collections::VecDeque<u8>,
    done: bool,
    error: Option<String>,
    stopped: bool,
}

struct Preview {
    out: Mutex<Out>,
    ready: Condvar,
    pulled_at: std::sync::atomic::AtomicI64,
    started_at: i64,
}

impl Preview {
    fn stop(&self) {
        self.out.lock().unwrap_or_else(|e| e.into_inner()).stopped = true;
        self.ready.notify_all();
    }
}

/// The export's stream: each piece kept for the device, waiting while too much is.
struct Writer(Arc<Preview>);

impl std::io::Write for Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut out = self.0.out.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            // (nobody pulling: the device or its player is gone, and its stop may never come)
            if now() - self.0.pulled_at.load(std::sync::atomic::Ordering::Relaxed) > IDLE_MS {
                out.stopped = true;
            }
            if out.stopped || out.bytes.len() < BUFFER_MOST {
                break;
            }
            out = self.0.ready.wait_timeout(out, std::time::Duration::from_secs(2)).unwrap_or_else(|e| e.into_inner()).0;
        }
        if out.stopped {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the preview was stopped"));
        }
        out.bytes.extend(buf);
        drop(out);
        self.0.ready.notify_all();
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

static PREVIEWS: Mutex<Option<HashMap<(String, String), Arc<Preview>>>> = Mutex::new(None);

fn now() -> i64 {
    super::state::now_ms()
}

/// A device's pull of preview `sid` (its `path` from `start_ms`, started by the first): the next bytes, or an error,
/// sent by `answer` (files.data or files.error) off the UI thread.
pub(super) fn pull(peer: &str, body: &Value, full: PathBuf, answer: impl Fn(&'static str, Value) + Send + 'static) {
    let sid = body["sid"].as_str().unwrap_or_default().to_string();
    let path = body["path"].as_str().unwrap_or_default().to_string();
    if sid.is_empty() || sid.len() > 64 {
        answer("files.error", serde_json::json!({ "path": path, "error": "bad_request" }));
        return;
    }
    let start_ms = body["start_ms"].as_i64().unwrap_or(0).max(0);
    let preview = {
        let mut guard = PREVIEWS.lock().unwrap_or_else(|e| e.into_inner());
        let all = guard.get_or_insert_with(HashMap::new);
        let t = now();
        all.retain(|_, p| {
            let idle = t - p.pulled_at.load(std::sync::atomic::Ordering::Relaxed) > IDLE_MS;
            if idle {
                p.stop();
            }
            !idle
        });
        let key = (peer.to_string(), sid.clone());
        match all.get(&key) {
            Some(p) => Some(p.clone()),
            None if cfg!(target_os = "android") => None,
            None => {
                let mine: Vec<(String, String)> = all.keys().filter(|(d, _)| d == peer).cloned().collect();
                if mine.len() >= MOST_PER_DEVICE
                    && let Some(oldest) = mine.iter().min_by_key(|k| all[*k].started_at).cloned()
                    && let Some(p) = all.remove(&oldest)
                {
                    p.stop();
                }
                let p = Arc::new(Preview {
                    out: Mutex::new(Out::default()),
                    ready: Condvar::new(),
                    pulled_at: t.into(),
                    started_at: t,
                });
                all.insert(key, p.clone());
                eprintln!("konrul: preview {sid} for {peer}: {} from {start_ms} ms", full.display());
                start(p.clone(), full, start_ms);
                Some(p)
            }
        }
    };
    let Some(preview) = preview else {
        answer("files.error", serde_json::json!({ "path": path, "error": "unsupported" }));
        return;
    };
    preview.pulled_at.store(now(), std::sync::atomic::Ordering::Relaxed);
    let peer = peer.to_string();
    // (no thread: the pull goes unanswered, its asker's time limit ends it)
    let _ = std::thread::Builder::new().name("konrul-preview-pull".into()).spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(PULL_WAIT_MS);
        let mut out = preview.out.lock().unwrap_or_else(|e| e.into_inner());
        while out.bytes.is_empty() && !out.done && !out.stopped {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            out = preview.ready.wait_timeout(out, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        let n = out.bytes.len().min(PIECE);
        let piece: Vec<u8> = out.bytes.drain(..n).collect();
        let (done, error, stopped) = (out.done && out.bytes.is_empty(), out.error.clone(), out.stopped);
        drop(out);
        preview.ready.notify_all();
        if !piece.is_empty() {
            answer("files.data", serde_json::json!({ "path": path, "data": super::serve_files::base64_encode(&piece), "done": false }));
        } else if let Some(e) = error {
            eprintln!("konrul: preview of {path} for {peer}: {e}");
            answer("files.error", serde_json::json!({ "path": path, "error": "preview_failed" }));
        } else if done || stopped {
            answer("files.data", serde_json::json!({ "path": path, "data": "", "done": true }));
        } else {
            answer("files.error", serde_json::json!({ "path": path, "error": "preview_stalled" }));
        }
        if done || stopped || error_is_end(&preview) {
            forget(&peer, &sid, &preview);
        }
    });
}

fn error_is_end(p: &Preview) -> bool {
    let out = p.out.lock().unwrap_or_else(|e| e.into_inner());
    out.error.is_some() && out.bytes.is_empty()
}

fn forget(peer: &str, sid: &str, p: &Arc<Preview>) {
    let mut guard = PREVIEWS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(all) = guard.as_mut()
        && all.get(&(peer.to_string(), sid.to_string())).is_some_and(|q| Arc::ptr_eq(q, p))
    {
        all.remove(&(peer.to_string(), sid.to_string()));
    }
}

/// A device's files.preview_stop: its preview `sid` ends (the export with it).
pub(super) fn stop(peer: &str, body: &Value) {
    let sid = body["sid"].as_str().unwrap_or_default().to_string();
    let p = PREVIEWS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|all| all.remove(&(peer.to_string(), sid.clone())));
    eprintln!("konrul: preview {sid} for {peer}: stop asked ({})", if p.is_some() { "running" } else { "not running" });
    if let Some(p) = p {
        p.stop();
    }
}

#[cfg(target_os = "android")]
fn start(_p: Arc<Preview>, _full: PathBuf, _start_ms: i64) {}

/// The export of `full` from `start_ms` into `p`, on a thread of its own (the transformer is that thread's).
#[cfg(not(target_os = "android"))]
fn start(p: Arc<Preview>, full: PathBuf, start_ms: i64) {
    use kompoz::media_effect::Presentation;
    use kompoz::media_transformer::{
        ClippingConfiguration, Composition, EditedMediaItem, Effects, ExportException, HdrMode, InAppFragmentedMp4Muxer,
        ListenerFns, MediaItem, Transformer, AUDIO_AAC, VIDEO_H264,
    };
    let fail = |p: &Preview, e: String| {
        let mut out = p.out.lock().unwrap_or_else(|e| e.into_inner());
        out.error = Some(e);
        out.done = true;
        drop(out);
        p.ready.notify_all();
    };
    let q = p.clone();
    let spawned = std::thread::Builder::new().name("konrul-preview".into()).spawn(move || {
        let p = q;
        if !Transformer::is_supported() {
            fail(&p, "this computer can't make a video (no H.264 or AAC encoder)".into());
            return;
        }
        let uri = full.display().to_string();
        let uri_shown = uri.clone();
        // (its size as shown: made smaller only where its shorter side is longer than SHORT_SIDE)
        let shown = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()
            .and_then(|rt| rt.block_on(kompoz::media_engine::probe_media(uri.clone())))
            .and_then(|m| m.video.map(|v| (v.width, v.height)));
        let mut effects = Vec::new();
        if shown.is_none_or(|(w, h)| w.min(h) > SHORT_SIDE) {
            effects.push(Presentation::create_for_short_side(SHORT_SIDE).into());
        }
        let clip = ClippingConfiguration::Builder().set_start_position_ms(start_ms).build();
        let item = MediaItem::Builder().set_uri(uri).set_clipping_configuration(clip).build();
        let edited = EditedMediaItem::Builder(item).set_effects(Effects::new(Vec::new(), effects)).build();
        let composition = Composition::of_item(edited).build_upon().set_hdr_mode(HdrMode::ToneMapHdrToSdrUsingOpenGl).build();
        let ended: std::rc::Rc<std::cell::RefCell<Option<String>>> = Default::default();
        let (on_error, on_done) = (ended.clone(), ended.clone());
        let listener = ListenerFns {
            on_error: Some(Box::new(move |_, _, e: &ExportException| {
                *on_error.borrow_mut() = Some(e.to_string());
            })),
            on_completed: Some(Box::new(move |_, _| {
                on_done.borrow_mut().get_or_insert_default();
            })),
            ..Default::default()
        };
        let transformer = Transformer::Builder()
            .set_video_mime_type(VIDEO_H264)
            .set_audio_mime_type(AUDIO_AAC)
            .set_muxer_factory(InAppFragmentedMp4Muxer::Factory(1_000))
            .add_listener(std::rc::Rc::new(listener))
            .build();
        transformer.start_to_stream(composition, Writer(p.clone()));
        transformer.wait_for_completion();
        let error = ended.borrow().clone().filter(|e| !e.is_empty());
        let stopped = p.out.lock().unwrap_or_else(|e| e.into_inner()).stopped;
        eprintln!("konrul: preview of {uri_shown}: {}", if stopped { "stopped".to_string() } else { error.clone().unwrap_or_else(|| "made".into()) });
        match error {
            Some(e) if !stopped => fail(&p, e),
            _ => {
                p.out.lock().unwrap_or_else(|e| e.into_inner()).done = true;
                p.ready.notify_all();
            }
        }
    });
    if let Err(e) = spawned {
        fail(&p, format!("no thread: {e}"));
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    /// A real export (KONRUL_PREVIEW_TEST_VIDEO, from KONRUL_PREVIEW_TEST_START ms) into KONRUL_PREVIEW_TEST_OUT,
    /// drained as a device would: skipped without the video.
    #[test]
    fn export() {
        let (Some(video), Some(out)) = (std::env::var_os("KONRUL_PREVIEW_TEST_VIDEO"), std::env::var_os("KONRUL_PREVIEW_TEST_OUT")) else {
            return;
        };
        let start_ms = std::env::var("KONRUL_PREVIEW_TEST_START").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let p = std::sync::Arc::new(super::Preview {
            out: std::sync::Mutex::new(super::Out::default()),
            ready: std::sync::Condvar::new(),
            pulled_at: 0.into(),
            started_at: 0,
        });
        // (the app's platform sets it as it starts; a test has none)
        #[cfg(target_os = "linux")]
        if kompoz::media_engine::export::export_platform().is_none() {
            kompoz::media_engine::export::set_export_platform(Some(std::sync::Arc::new(kompoz::media::linux::LinuxExport)));
        }
        let began = std::time::Instant::now();
        super::start(p.clone(), video.into(), start_ms);
        let (mut all, mut first) = (Vec::new(), None);
        loop {
            let mut o = p.out.lock().unwrap();
            while o.bytes.is_empty() && !o.done {
                o = p.ready.wait(o).unwrap();
            }
            if o.bytes.is_empty() {
                assert!(o.error.is_none(), "{:?}", o.error);
                break;
            }
            first.get_or_insert(began.elapsed());
            all.extend(o.bytes.drain(..));
            drop(o);
            p.ready.notify_all();
        }
        eprintln!("preview: {} bytes, first after {:?}, all after {:?}", all.len(), first, began.elapsed());
        std::fs::write(out, &all).unwrap();
    }
}
