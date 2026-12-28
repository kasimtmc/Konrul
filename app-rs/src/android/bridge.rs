//! Calls into Konrul's own Kotlin (the C++ app's platform_android.cpp's half that calls Java): the classes and their
//! static methods looked up once, on the UI thread, by `MainActivity.nativeInit` (an app's classes are found only
//! with the app's class loader, the UI thread's), then called from any thread: the core's are attached to the VM for
//! the call. The activity (while one is open) for its instance methods.

use std::collections::HashMap;
use std::ffi::CStr;
use std::sync::{Mutex, OnceLock};

use kompoz::platform::android::jni::{Env, Global, JObject, MethodId, Vm, jvalue};

/// A global reference kept across threads (JNI's global references are valid on every thread).
struct Held(Global);
// SAFETY: a global reference may be used and deleted on any thread attached to the VM.
unsafe impl Send for Held {}
// SAFETY: as above; nothing in it is mutated.
unsafe impl Sync for Held {}

struct Bridge {
    vm: Vm,
    classes: HashMap<&'static str, Held>,
    methods: HashMap<(&'static str, &'static str), MethodId>,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();
static ACTIVITY: Mutex<Option<Held>> = Mutex::new(None);

/// Konrul's classes the core calls, by the short name the calls use.
const CLASSES: &[(&str, &CStr)] = &[
    ("MainActivity", c"com/plyg/airlink/MainActivity"),
    ("AirLinkService", c"com/plyg/airlink/AirLinkService"),
    ("AirLinkNotificationListener", c"com/plyg/airlink/AirLinkNotificationListener"),
    ("SmsBridge", c"com/plyg/airlink/SmsBridge"),
    ("Staging", c"com/plyg/airlink/Staging"),
    ("AdbPairing", c"com/plyg/airlink/AdbPairing"),
    ("AppStreams", c"com/plyg/airlink/AppStreams"),
    ("Updater", c"com/plyg/airlink/Updater"),
    ("TransferNotifications", c"com/plyg/airlink/TransferNotifications"),
];

/// Their static methods (class, name, JNI signature): platform_android.cpp's.
const METHODS: &[(&str, &CStr, &CStr)] = &[
    ("AirLinkService", c"onPrompt", c"(Ljava/lang/String;)V"),
    ("AirLinkNotificationListener", c"accessGranted", c"()Z"),
    ("AirLinkNotificationListener", c"openAccessSettings", c"()V"),
    ("AirLinkNotificationListener", c"act", c"(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
    ("SmsBridge", c"handle", c"(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
    ("Staging", c"originOf", c"(Ljava/lang/String;)Ljava/lang/String;"),
    ("Staging", c"release", c"(Ljava/lang/String;)V"),
    ("AdbPairing", c"start", c"()V"),
    ("AdbPairing", c"done", c"(ZLjava/lang/String;)V"),
    ("AppStreams", c"helperStarted", c"(ZLjava/lang/String;)V"),
    ("AppStreams", c"watchClipboard", c"()V"),
    ("Updater", c"install", c"(Ljava/lang/String;)Ljava/lang/String;"),
    ("TransferNotifications", c"show", c"(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;IZ)V"),
    ("TransferNotifications", c"hide", c"(Ljava/lang/String;)V"),
    ("TransferNotifications", c"takeCancelled", c"()[Ljava/lang/String;"),
    ("MainActivity", c"askSendPassword", c"()V"),
    ("MainActivity", c"batteryRestricted", c"()Z"),
    ("MainActivity", c"callsGranted", c"()Z"),
    ("MainActivity", c"chooseDevicePlayers", c"(Ljava/lang/String;)V"),
    ("MainActivity", c"chooseMediaAudioPlayers", c"()V"),
    ("MainActivity", c"clipboardSensitive", c"()Z"),
    ("MainActivity", c"dndAllowed", c"()Z"),
    ("MainActivity", c"filesGranted", c"()Z"),
    ("MainActivity", c"flingAvailable", c"()Z"),
    ("MainActivity", c"flingEnabled", c"()Z"),
    ("MainActivity", c"flingMediaGranted", c"()Z"),
    ("MainActivity", c"mediaChanged", c"([Ljava/lang/String;)V"),
    ("MainActivity", c"stagePicked", c"([Ljava/lang/String;)V"),
    ("MainActivity", c"playBuild", c"()Z"),
    ("MainActivity", c"shownVersion", c"()Ljava/lang/String;"),
    ("MainActivity", c"needsBackgroundAutostartSettings", c"()Z"),
    ("MainActivity", c"notifyReceived", c"(Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;Z)V"),
    ("MainActivity", c"openBackgroundAutostartSettings", c"()V"),
    ("MainActivity", c"openFile", c"(Ljava/lang/String;)V"),
    ("MainActivity", c"openQrScanner", c"()V"),
    ("MainActivity", c"openScreenControlSettings", c"()V"),
    ("MainActivity", c"passwordAnswered", c"()V"),
    ("MainActivity", c"phoneNetwork", c"()Ljava/lang/String;"),
    ("MainActivity", c"playDesktopAudio", c"([B)V"),
    ("MainActivity", c"requestBatteryExemption", c"()V"),
    ("MainActivity", c"requestCallPermissions", c"()V"),
    ("MainActivity", c"requestFilesAccess", c"()V"),
    ("MainActivity", c"requestFlingMedia", c"()V"),
    ("MainActivity", c"requestSmsPermissions", c"()V"),
    ("MainActivity", c"screenControlEnabled", c"()Z"),
    ("MainActivity", c"setApiState", c"(Ljava/lang/String;)V"),
    ("MainActivity", c"setApiTransfer", c"(Ljava/lang/String;)V"),
    ("MainActivity", c"setFlingActive", c"(Z)V"),
    ("MainActivity", c"setFlingEnabled", c"(Z)V"),
    ("MainActivity", c"setPauseScreenAudioDuringMusic", c"(Z)V"),
    ("MainActivity", c"setPlayerAudioTarget", c"(Ljava/lang/String;)V"),
    ("MainActivity", c"setScreenShareAudio", c"(Z)V"),
    ("MainActivity", c"setStartAtBoot", c"(Z)V"),
    ("MainActivity", c"shareWithApps", c"(Ljava/lang/String;)Z"),
    ("MainActivity", c"showInFolder", c"(Ljava/lang/String;)V"),
    ("MainActivity", c"smsGranted", c"()Z"),
    ("MainActivity", c"startAtBoot", c"()Z"),
    ("MainActivity", c"startMic", c"(Ljava/lang/String;)Z"),
    ("MainActivity", c"stopMic", c"()V"),
    ("MainActivity", c"startMotion", c"(Ljava/lang/String;)V"),
    ("MainActivity", c"stopMotion", c"()V"),
    ("MainActivity", c"setLandscape", c"(Z)V"),
    ("MainActivity", c"setDnd", c"(Z)V"),
    ("MainActivity", c"openDndAccess", c"()V"),
    ("MainActivity", c"haptic", c"(I)V"),
    ("MainActivity", c"rumble", c"(II)V"),
    ("MainActivity", c"startPhoneNetwork", c"()V"),
    ("MainActivity", c"stopDesktopAudio", c"()V"),
    ("MainActivity", c"stopPhoneNetwork", c"()V"),
    ("MainActivity", c"stopPhoneScreenForPeer", c"(Ljava/lang/String;)V"),
    ("MainActivity", c"storageRoot", c"()Ljava/lang/String;"),
    ("MainActivity", c"plygroundAppInstalled", c"(Ljava/lang/String;)Z"),
    ("MainActivity", c"trashFile", c"(Ljava/lang/String;)Z"),
    ("MainActivity", c"sendAppMessage", c"(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
    ("MainActivity", c"uriReadable", c"(Ljava/lang/String;)Z"),
    ("MainActivity", c"computerNetwork", c"()Ljava/lang/String;"),
    ("MainActivity", c"joinComputerNetwork", c"(Ljava/lang/String;Ljava/lang/String;)V"),
    ("MainActivity", c"leaveComputerNetwork", c"()V"),
];

/// The classes and methods looked up (once a process; on the UI thread, a native call's `env`). A method missing
/// from the Kotlin is logged and left out: its calls do nothing.
pub fn init(env: &Env<'_>) {
    if BRIDGE.get().is_some() {
        return;
    }
    let Some(vm) = env.vm() else { return };
    let mut classes = HashMap::new();
    let mut methods = HashMap::new();
    for (key, name) in CLASSES {
        let Some(local) = env.find_class(name) else {
            log(&format!("konrul: no class {name:?}"));
            continue;
        };
        for (class, method, signature) in METHODS.iter().filter(|(class, ..)| class == key) {
            match env.static_method(&local, method, signature) {
                Some(id) => {
                    methods.insert((*class, method.to_str().unwrap_or_default()), id);
                }
                None => log(&format!("konrul: no method {key}.{method:?} {signature:?}")),
            }
        }
        if let Some(global) = env.new_global(local.object()) {
            classes.insert(*key, Held(global));
        }
    }
    let _ = BRIDGE.set(Bridge { vm, classes, methods });
}

/// The activity open now (`nativeInit`'s), or none (`nativeDetachActivity`, or `nativeInit` from the service).
pub fn set_activity(env: &Env<'_>, activity: JObject) {
    if activity.is_null() {
        return;
    }
    *ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()) = env.new_global(activity).map(Held);
}

/// The activity closed: forgotten if it is the one kept (a newer one may have come already).
pub fn detach_activity(env: &Env<'_>, activity: JObject) {
    let mut held = ACTIVITY.lock().unwrap_or_else(|e| e.into_inner());
    if held.as_ref().is_some_and(|h| env.same(h.0.object(), activity)) {
        *held = None;
    }
}

/// Whether an activity is open.
pub fn has_activity() -> bool {
    ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// An argument of a call into Kotlin.
pub enum Arg<'s> {
    Str(&'s str),
    Strs(&'s [String]),
    Bytes(&'s [u8]),
    Bool(bool),
    Int(i32),
    Long(i64),
}

/// `f` with the calling thread's env: the UI thread's, or the thread attached for the call (and detached after).
pub fn with_env<R>(f: impl FnOnce(&Env<'static>) -> R) -> Option<R> {
    let vm = BRIDGE.get()?.vm;
    if let Some(env) = vm.env() {
        return Some(f(&env));
    }
    let env = vm.attach()?;
    let result = f(&env);
    vm.detach();
    Some(result)
}

/// Calls `class.name(args)` with `run` (the call of the method's return type).
fn call<R>(
    class: &'static str,
    name: &'static str,
    args: &[Arg<'_>],
    run: impl FnOnce(&Env<'static>, JObject, MethodId, &[jvalue]) -> Option<R>,
) -> Option<R> {
    let bridge = BRIDGE.get()?;
    let id = *bridge.methods.get(&(class, name))?;
    let class = bridge.classes.get(class)?.0.object();
    with_env(|env| {
        // (the arguments' local references, alive for the call)
        let mut locals = Vec::new();
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            values.push(match arg {
                Arg::Bool(b) => jvalue::from(*b),
                Arg::Int(i) => jvalue::from(*i),
                Arg::Long(l) => jvalue::from(*l),
                Arg::Str(s) => {
                    let local = env.new_string(s)?;
                    let value = jvalue::from(local.object());
                    locals.push(local);
                    value
                }
                Arg::Strs(list) => {
                    let local = env.new_strings(list)?;
                    let value = jvalue::from(local.object());
                    locals.push(local);
                    value
                }
                Arg::Bytes(bytes) => {
                    let local = env.new_bytes(bytes)?;
                    let value = jvalue::from(local.object());
                    locals.push(local);
                    value
                }
            });
        }
        run(env, class, id, &values)
    })?
}

/// A static `void` method of Konrul's Kotlin; false if it isn't there or threw.
pub fn call_void(class: &'static str, name: &'static str, args: &[Arg<'_>]) -> bool {
    call(class, name, args, |env, class, id, values| Some(env.call_static_void(class, id, values))).unwrap_or(false)
}

/// A static `boolean` method (false if it isn't there or threw).
pub fn call_bool(class: &'static str, name: &'static str, args: &[Arg<'_>]) -> bool {
    call(class, name, args, |env, class, id, values| Some(env.call_static_boolean(class, id, values))).unwrap_or(false)
}

/// A static method returning a `String` (none for null, a missing method or a throw).
pub fn call_string(class: &'static str, name: &'static str, args: &[Arg<'_>]) -> Option<String> {
    call(class, name, args, |env, class, id, values| {
        let local = env.call_static_object(class, id, values)?;
        env.string(local.object())
    })
}

/// A static method returning a `String[]`.
pub fn call_strings(class: &'static str, name: &'static str, args: &[Arg<'_>]) -> Vec<String> {
    call(class, name, args, |env, class, id, values| {
        let local = env.call_static_object(class, id, values)?;
        env.strings(local.object())
    })
    .unwrap_or_default()
}

/// A line in logcat (tag "kompoz").
pub fn log(line: &str) {
    kompoz::platform::system::log(line);
}
