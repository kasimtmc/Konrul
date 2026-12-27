//! The natives of Konrul's Kotlin (each `external fun`), exported by their JNI names: the C++ app's
//! platform_android.cpp's `Java_com_plyg_airlink_…`. Those of the parts not ported yet log once and answer as
//! "not ready" (TODO: each with its part, android-port-plan's step 3).

#![allow(non_snake_case)]

use std::collections::HashSet;
use std::sync::Mutex;

use kompoz::platform::android::jni::{Env, JNIEnv, JObject, jboolean, jint, jlong};

use super::bridge;

/// A native whose part isn't ported yet: said once in the log.
fn not_ported(name: &'static str) {
    static SAID: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.get_or_insert_with(HashSet::new).insert(name) {
        bridge::log(&format!("konrul: {name} isn't ported to KompozR yet"));
    }
}

/// A `String` answered to Kotlin.
fn answer(env: *mut JNIEnv, text: &str) -> JObject {
    // SAFETY: the env of the current native call.
    let env = unsafe { Env::from_raw(env) };
    env.new_string(text).map(|s| s.into_object()).unwrap_or(JObject::null())
}

// ---- MainActivity ------------------------------------------------------------------------------------------------

/// The activity created (or, with none, the service restarted: `ensureBackgroundNative`): Kotlin's classes looked
/// up, the activity kept, and the core started with the phone's folders and name (once a process).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativeInit(
    env: *mut JNIEnv,
    _class: JObject,
    activity: JObject,
    files_dir: JObject,
    download_dir: JObject,
    device_name: JObject,
) {
    // SAFETY: the env of this native call (the UI thread's).
    let env = unsafe { Env::from_raw(env) };
    bridge::init(&env);
    bridge::set_activity(&env, activity);
    let files = env.string(files_dir).unwrap_or_default();
    let download = env.string(download_dir).unwrap_or_default();
    let name = env.string(device_name).unwrap_or_default();
    if let Err(e) = crate::core_link::start_on_phone(files.into(), download.into(), name) {
        bridge::log(&format!("konrul: the core didn't start: {e:#}"));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativeDetachActivity(env: *mut JNIEnv, _class: JObject, activity: JObject) {
    // SAFETY: the env of this native call.
    let env = unsafe { Env::from_raw(env) };
    bridge::detach_activity(&env, activity);
}

/// Files KompozR's picker gave, copied by Staging (MainActivity.stagePicked; on the main thread).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativeFilesPicked(env: *mut JNIEnv, _class: JObject, paths: JObject) {
    // SAFETY: the env of this native call.
    let paths = unsafe { Env::from_raw(env) }.strings(paths).unwrap_or_default();
    crate::model::share::picked(paths);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativeShared(env: *mut JNIEnv, _class: JObject, paths: JObject) {
    // SAFETY: the env of this native call (the main thread: Staging's copies, run back on it).
    let env = unsafe { Env::from_raw(env) };
    crate::model::share::shared(env.strings(paths).unwrap_or_default());
}

/// A computer's pairing QR code (`airlink://pair?…`) opened from the camera.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativePairLink(env: *mut JNIEnv, _class: JObject, link: JObject) {
    // SAFETY: the env of this native call.
    let env = unsafe { Env::from_raw(env) };
    crate::model::share::pair_link(&env.string(link).unwrap_or_default());
}

/// AirLinkService's pump (the main thread, every 50 ms): the core's news applied, with a window or without.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativePump(_env: *mut JNIEnv, _class: JObject) {
    crate::app_state().pump_news();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativeAdbPair(env: *mut JNIEnv, _class: JObject, code: JObject) {
    // SAFETY: the env of this native call (the setup notification's reply).
    let env = unsafe { Env::from_raw(env) };
    crate::model::advanced::pair_code(env.string(code).unwrap_or_default());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativeStartHelper(env: *mut JNIEnv, _class: JObject, command: JObject) {
    // SAFETY: the env of this native call (AppStreams' worker thread).
    let env = unsafe { Env::from_raw(env) };
    crate::model::advanced::start_helper(env.string(command).unwrap_or_default());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativeRespond(_env: *mut JNIEnv, _class: JObject, request: jlong, accept: jboolean) {
    // (a request's notification's button, PromptReceiver: on the main thread)
    crate::app_state().respond(request as u64, accept != 0);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativeAllowAppForAWhile(_env: *mut JNIEnv, _class: JObject, request: jlong) {
    // (an app's question's "30 gün izin ver", PromptReceiver: on the main thread)
    crate::app_state().allow_app_for_a_while(request as u64);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_MainActivity_nativeAnswerPassword(_env: *mut JNIEnv, _class: JObject, send: jboolean) {
    // (the password's notification's button: on the main thread)
    crate::app_state().answer_password_send(send != 0);
}

// ---- AirLinkApi (other apps' requests) ---------------------------------------------------------------------------

/// A request of the local API (docs/api/README.md) from the app `uid` (a binder thread): its answer line.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_AirLinkApi_nativeCall(
    env: *mut JNIEnv,
    _class: JObject,
    uid: jint,
    package: JObject,
    label: JObject,
    plyground: jboolean,
    signer: JObject,
    line: JObject,
    timeout_ms: jint,
) -> JObject {
    // SAFETY: the env of this native call.
    let e = unsafe { Env::from_raw(env) };
    let app = crate::api_server::ApiApp {
        id: e.string(package).unwrap_or_default(),
        name: e.string(label).unwrap_or_default(),
        plyground: plyground != 0,
        signer: e.string(signer).unwrap_or_default(),
        ..Default::default()
    };
    let request = e.string(line).unwrap_or_default();
    let reply = crate::api_server::call(app, uid as u32, &request, timeout_ms);
    answer(env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_AirLinkApi_nativeCheck(env: *mut JNIEnv, _class: JObject, device: JObject) -> JObject {
    // SAFETY: the env of this native call (the main thread).
    let device = unsafe { Env::from_raw(env) }.string(device).unwrap_or_default();
    answer(env, &crate::model::api::check(&device))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_AirLinkApi_nativeSend(
    env: *mut JNIEnv,
    _class: JObject,
    device: JObject,
    paths: JObject,
    from_fling: jboolean,
) -> JObject {
    // SAFETY: the env of this native call (the main thread).
    let e = unsafe { Env::from_raw(env) };
    let (device, paths) = (e.string(device).unwrap_or_default(), e.strings(paths).unwrap_or_default());
    answer(env, &crate::model::api::send(&device, &paths, from_fling != 0))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_AirLinkApi_nativeCancel(env: *mut JNIEnv, _class: JObject, transfer: JObject) {
    // SAFETY: the env of this native call (the main thread).
    let transfer = unsafe { Env::from_raw(env) }.string(transfer).unwrap_or_default();
    crate::model::api::cancel(&transfer);
}

// ---- Notifications, SMS ------------------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_AirLinkNotificationListener_nativeBroadcast(env: *mut JNIEnv, _class: JObject, kind: JObject, body: JObject) {
    // SAFETY: the env of this native call (the listener's thread: phone_serve keeps its targets behind a lock).
    let env = unsafe { Env::from_raw(env) };
    crate::model::phone_serve::broadcast(&env.string(kind).unwrap_or_default(), &env.string(body).unwrap_or_default());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_SmsBridge_nativeSendTo(env: *mut JNIEnv, _class: JObject, peer: JObject, kind: JObject, body: JObject) {
    // SAFETY: the env of this native call (any thread).
    let env = unsafe { Env::from_raw(env) };
    let s = |o| env.string(o).unwrap_or_default();
    crate::model::phone_serve::send_to(&s(peer), &s(kind), &s(body));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_SmsBridge_nativeBroadcast(env: *mut JNIEnv, _class: JObject, kind: JObject, body: JObject) {
    // SAFETY: the env of this native call (any thread).
    let env = unsafe { Env::from_raw(env) };
    crate::model::phone_serve::broadcast(&env.string(kind).unwrap_or_default(), &env.string(body).unwrap_or_default());
}

// ---- App streams (advanced mode), screen share, gamepad ----------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_AppStreams_nativeClipboard(env: *mut JNIEnv, _class: JObject, text: JObject, sensitive: jboolean) {
    // SAFETY: the env of this native call (the main thread: AppStreams posts it there).
    let env = unsafe { Env::from_raw(env) };
    crate::model::App.sync_clipboard(&env.string(text).unwrap_or_default(), sensitive != 0);
}

/// A frame of a phone app's stream (advanced mode's AppStreams, its capture thread).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_AppStreams_nativeSendFrame(env: *mut JNIEnv, _class: JObject, peer: JObject, name: JObject, jpeg: JObject) {
    // SAFETY: the env of this native call (any thread: the core's sending is).
    let env = unsafe { Env::from_raw(env) };
    let (peer, name) = (env.string(peer).unwrap_or_default(), env.string(name).unwrap_or_default());
    crate::core_link::send_media(&peer, &name, env.bytes(jpeg).unwrap_or_default());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_AppStreams_nativeStopFrames(env: *mut JNIEnv, _class: JObject, peer: JObject, name: JObject) {
    // SAFETY: the env of this native call.
    let env = unsafe { Env::from_raw(env) };
    crate::core_link::stop_media(&env.string(peer).unwrap_or_default(), &env.string(name).unwrap_or_default());
}

/// A frame of this phone's screen, shared with a computer (ScreenShare's encoder thread).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_ScreenShare_nativeSendFrame(env: *mut JNIEnv, _class: JObject, peer: JObject, frame: JObject) {
    // SAFETY: the env of this native call.
    let env = unsafe { Env::from_raw(env) };
    crate::core_link::send_media(&env.string(peer).unwrap_or_default(), "screen", env.bytes(frame).unwrap_or_default());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_ScreenShare_nativeStopFrames(env: *mut JNIEnv, _class: JObject, peer: JObject) {
    // SAFETY: the env of this native call.
    let env = unsafe { Env::from_raw(env) };
    crate::core_link::stop_media(&env.string(peer).unwrap_or_default(), "screen");
}

/// The shared screen's sound (its media output, PCM: ScreenShare's audio thread).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_ScreenShare_nativeSendAudio(env: *mut JNIEnv, _class: JObject, peer: JObject, pcm: JObject) {
    // SAFETY: the env of this native call.
    let env = unsafe { Env::from_raw(env) };
    crate::core_link::send_media(&env.string(peer).unwrap_or_default(), "screen_audio", env.bytes(pcm).unwrap_or_default());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_ScreenShare_nativeStopAudio(env: *mut JNIEnv, _class: JObject, peer: JObject) {
    // SAFETY: the env of this native call.
    let env = unsafe { Env::from_raw(env) };
    crate::core_link::stop_media(&env.string(peer).unwrap_or_default(), "screen_audio");
}

/// The media sound couldn't be captured (told from ScreenShare's thread: the pump says it).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_ScreenShare_nativeScreenAudioFailed(_env: *mut JNIEnv, _class: JObject) {
    crate::model::phone_serve::screen_audio_failed();
}

/// A piece of the gamepad's microphone (GamepadBridge's recording thread).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_GamepadBridge_nativeSendMic(env: *mut JNIEnv, _class: JObject, peer: JObject, pcm: JObject) {
    // SAFETY: the env of this native call.
    let env = unsafe { Env::from_raw(env) };
    crate::model::mic_sound(&env.string(peer).unwrap_or_default(), &env.bytes(pcm).unwrap_or_default());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_GamepadBridge_nativeMicStopped(env: *mut JNIEnv, _class: JObject, peer: JObject) {
    // SAFETY: the env of this native call.
    let env = unsafe { Env::from_raw(env) };
    crate::core_link::stop_media(&env.string(peer).unwrap_or_default(), "mic_gamepad");
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_PlayerBluetoothAudio_nativeStatus(env: *mut JNIEnv, _class: JObject, status: JObject) {
    // SAFETY: the env of this native call (the main thread: PlayerBluetoothAudio's handler).
    let env = unsafe { Env::from_raw(env) };
    crate::model::App.set_player_audio_status(&env.string(status).unwrap_or_default());
}

// ---- Fling -------------------------------------------------------------------------------------------------------

/// Flung (the sensor's, on the main thread): what is shared, else the copied text.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_FlingDetector_nativeFlung(env: *mut JNIEnv, _class: JObject, clipboard: JObject) {
    // SAFETY: the env of this native call.
    let text = unsafe { Env::from_raw(env) }.string(clipboard).unwrap_or_default();
    crate::app_state().fling(&text);
}

// Background fling (ForegroundContent, on the main thread): each answers the message to show ("" none).

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_ForegroundContent_nativeFlingPendingShare(env: *mut JNIEnv, _class: JObject) -> JObject {
    answer(env, &crate::app_state().fling_pending_share())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_ForegroundContent_nativeFlingFiles(env: *mut JNIEnv, _class: JObject, paths: JObject) -> JObject {
    // SAFETY: the env of this native call.
    let paths = unsafe { Env::from_raw(env) }.strings(paths).unwrap_or_default();
    answer(env, &crate::app_state().fling_files(paths))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_plyg_airlink_ForegroundContent_nativeFlingText(env: *mut JNIEnv, _class: JObject, text: JObject) -> JObject {
    // SAFETY: the env of this native call.
    let text = unsafe { Env::from_raw(env) }.string(text).unwrap_or_default();
    answer(env, &crate::app_state().fling_text(&text))
}
