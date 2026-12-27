//! Advanced mode (the C++ app's advancedPair, advancedTest, startHelper, setAdvancedPort and the AdbPair / AdbTest /
//! AdbHelper / SmsWrite ops): the phone pairs with its own wireless debugging (airlink-adb), so a shell user's
//! commands run for it — its helper (AppStreams: phone apps on a display of their own, the clipboard watched in the
//! background) and WRITE_SMS for sms.mark_read. A computer has none of this.
//!
//! Files under data/adb: the key (airlink-adb's), "connect-port" (the Wireless debugging port typed, when mDNS
//! can't find it), "ready" (a shell command ran). (The C++ app's "sms-write" isn't trusted: the grant can go.)

use super::state::{with, State};
use super::App;
use crate::core_link::{self, OpResult};
use crate::i18n::{tr, trs};
use kompoz::prelude::*;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::Mutex;

/// What came back from wireless debugging (on the UI thread).
#[derive(Debug)]
pub enum AdbOp {
    /// The code typed into the setup notification ("code" or "code:pairing port").
    PairCode(String),
    Paired(Result<(), String>),
    /// `id`'s output.
    Tested(Result<String, String>),
    SmsWrite(bool),
}

thread_local! {
    static READY: MutableState<bool> = mutable_state_of(false);
    static STATUS: MutableState<String> = mutable_state_of(String::new());
    static PORT: MutableState<String> = mutable_state_of(String::new());
    static SMS_WRITE_ASKED: Cell<bool> = const { Cell::new(false) };
    static READ_WAITING: RefCell<Vec<(String, Value)>> = const { RefCell::new(Vec::new()) };
}

/// The adb folder and the port, for the helper's start from AppStreams' thread.
static WHERE: Mutex<Option<(PathBuf, u16)>> = Mutex::new(None);

/// "" → 0 (found by mDNS); otherwise 1–65535.
pub fn parse_port(text: &str) -> Option<u16> {
    if text.is_empty() {
        return Some(0);
    }
    text.parse::<u16>().ok().filter(|p| *p != 0)
}

fn adb_dir(s: &State) -> Option<PathBuf> {
    let data = s.me.peek().data_dir;
    (!data.is_empty()).then(|| PathBuf::from(data).join("adb"))
}

fn remember_where(dir: Option<PathBuf>, port: &str) {
    *WHERE.lock().unwrap() = dir.zip(parse_port(port));
}

#[cfg(target_os = "android")]
fn kotlin(class: &'static str, method: &'static str, ok: bool, message: &str) {
    use crate::android::bridge::{call_void, Arg};
    call_void(class, method, &[Arg::Bool(ok), Arg::Str(message)]);
}

#[cfg(not(target_os = "android"))]
fn kotlin(_: &'static str, _: &'static str, _: bool, _: &str) {}

fn watch_clipboard() {
    #[cfg(target_os = "android")]
    crate::android::bridge::call_void("AppStreams", "watchClipboard", &[]);
}

/// Runs `command` as the shell user; its output (or why not) back as `done`'s op.
fn shell(dir: PathBuf, command: String, port: u16, done: fn(Result<String, String>) -> Option<AdbOp>) {
    #[cfg(target_os = "android")]
    {
        let ops = core_link::ops();
        core_link::spawn(async move {
            let result = airlink_adb::shell_at(&dir, &command, (port != 0).then_some(port)).await.map_err(|e| format!("{e:#}"));
            if let Some(op) = done(result) {
                let _ = ops.send(OpResult::Adb(op));
            }
        });
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (dir, command, port);
        let _ = done(Err("not a phone".into()));
    }
}

/// As the core starts: the saved port, and the clipboard watched if advanced mode was set up.
pub(super) fn load(s: &State) {
    if crate::is_desktop() {
        return;
    }
    let Some(dir) = adb_dir(s) else { return };
    let port = std::fs::read_to_string(dir.join("connect-port")).unwrap_or_default().trim().to_string();
    if parse_port(&port).is_some() {
        PORT.with(|p| p.set(port.clone()));
    }
    remember_where(Some(dir.clone()), &port);
    if dir.join("ready").exists() || dir.join("connect-port").exists() {
        watch_clipboard();
    }
}

pub(super) fn op(s: &State, op: AdbOp) {
    let status = |text: String| STATUS.with(|st| st.set(text));
    match op {
        AdbOp::PairCode(code) => pair(s, &code),
        AdbOp::Paired(Ok(())) => {
            status(tr("Eşleşildi, kabuk yetkisi deneniyor…"));
            test_now(s);
        }
        AdbOp::Paired(Err(err)) => {
            status(trs("Eşleşme olmadı: {}", &[&err]));
            kotlin("AdbPairing", "done", false, &err);
        }
        AdbOp::Tested(result) => {
            let shell = result.as_ref().is_ok_and(|out| out.contains("uid=2000"));
            READY.with(|r| r.set(shell));
            if shell && let Some(dir) = adb_dir(s) {
                let _ = std::fs::write(dir.join("ready"), "1");
                watch_clipboard();
            }
            let (text, message) = match &result {
                Ok(out) if shell => {
                    let first = out.split(' ').next().unwrap_or_default();
                    (trs("Hazır: kabuk yetkisiyle çalışıyor ({})", &[first]), tr("Gelişmiş mod hazır"))
                }
                Ok(out) => (trs("Beklenmeyen yanıt: {}", &[out]), out.clone()),
                Err(err) => (trs("Bağlanılamadı: {}", &[err]), err.clone()),
            };
            status(text);
            kotlin("AdbPairing", "done", shell, &message);
        }
        AdbOp::SmsWrite(_) => {
            for (peer, body) in READ_WAITING.with(|w| std::mem::take(&mut *w.borrow_mut())) {
                ask_kotlin(&peer, "sms.mark_read", &body);
            }
        }
    }
}

fn test_now(s: &State) {
    let Some(dir) = adb_dir(s) else { return };
    let port = parse_port(&PORT.with(|p| p.peek())).unwrap_or(0);
    shell(dir, "id".into(), port, |r| Some(AdbOp::Tested(r)));
}

fn pair(s: &State, code: &str) {
    let (pairing, port_text) = code.split_once(':').unwrap_or((code, ""));
    let port = parse_port(port_text);
    let Some(port) = port.filter(|p| !(code.contains(':') && *p == 0)) else {
        STATUS.with(|st| st.set(tr("Eşleme portu 1–65535 arasında olmalı")));
        return kotlin("AdbPairing", "done", false, &tr("Eşleme portu geçersiz"));
    };
    let Some(dir) = adb_dir(s) else { return };
    STATUS.with(|st| st.set(tr("Eşleniyor…")));
    #[cfg(target_os = "android")]
    {
        let ops = core_link::ops();
        let pairing = pairing.to_string();
        core_link::spawn(async move {
            let result = airlink_adb::pair_at(&dir, &pairing, (port != 0).then_some(port)).await.map_err(|e| format!("{e:#}"));
            let _ = ops.send(OpResult::Adb(AdbOp::Paired(result)));
        });
    }
    #[cfg(not(target_os = "android"))]
    let _ = (pairing, port, dir);
}

/// The setup notification's code (Kotlin, any thread).
pub fn pair_code(code: String) {
    let _ = core_link::ops().send(OpResult::Adb(AdbOp::PairCode(code)));
}

/// AppStreams' helper started over wireless debugging (its worker thread); the answer to AppStreams.helperStarted.
pub fn start_helper(command: String) {
    let Some((dir, port)) = WHERE.lock().unwrap().clone() else {
        return kotlin("AppStreams", "helperStarted", false, &tr("Kablosuz hata ayıklama portu geçersiz"));
    };
    #[cfg(target_os = "android")]
    core_link::spawn(async move {
        let result = airlink_adb::shell_at(&dir, &command, (port != 0).then_some(port)).await;
        let message = result.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default();
        kotlin("AppStreams", "helperStarted", result.is_ok(), &message);
    });
    #[cfg(not(target_os = "android"))]
    let _ = (dir, port, command);
}

fn ask_kotlin(peer: &str, kind: &str, body: &Value) {
    #[cfg(target_os = "android")]
    {
        use crate::android::bridge::{call_void, Arg};
        call_void("SmsBridge", "handle", &[Arg::Str(peer), Arg::Str(kind), Arg::Str(&body.to_string())]);
    }
    #[cfg(not(target_os = "android"))]
    let _ = (peer, kind, body);
}

/// sms.mark_read: only the default SMS app may mark messages read, unless Konrul has WRITE_SMS; advanced mode's
/// shell gives it once each run (appops), the marks waiting for it. True when it is held here (otherwise Kotlin's).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(super) fn hold_mark_read(s: &State, peer_id: &str, body: &Value) -> bool {
    let Some(dir) = adb_dir(s) else { return false };
    let Some(port) = parse_port(&PORT.with(|p| p.peek())) else { return false };
    // (once each run: the grant can be taken back, as an update or the system may, so no file says it was given)
    if SMS_WRITE_ASKED.with(|a| a.replace(true)) {
        return false;
    }
    READ_WAITING.with(|w| w.borrow_mut().push((peer_id.to_string(), body.clone())));
    shell(dir, "appops set com.plyg.airlink WRITE_SMS allow".into(), port, |r| Some(AdbOp::SmsWrite(r.is_ok())));
    true
}

impl App {
    pub fn can_use_advanced_mode(&self) -> bool {
        !crate::is_desktop()
    }

    /// Paired, and a shell command ran as the shell user.
    pub fn advanced_ready(&self) -> bool {
        READY.with(|r| r.get())
    }

    pub fn advanced_status(&self) -> String {
        STATUS.with(|s| s.get())
    }

    /// The Wireless debugging TCP port, when mDNS can't find it ("" otherwise).
    pub fn advanced_port(&self) -> String {
        PORT.with(|p| p.get())
    }

    pub fn set_advanced_port(&self, port: &str) {
        PORT.with(|p| p.set(port.to_string()));
        READY.with(|r| r.set(false));
        with(|s| {
            let Some(dir) = adb_dir(s) else { return };
            remember_where(Some(dir.clone()), port);
            let path = dir.join("connect-port");
            if port.is_empty() {
                let _ = std::fs::remove_file(path);
            } else if parse_port(port).is_some() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(path, port);
            }
        });
    }

    pub fn start_advanced_setup(&self) {
        STATUS.with(|s| s.set(tr("Bildirimdeki alana eşleme kodunu yazın…")));
        #[cfg(target_os = "android")]
        crate::android::bridge::call_void("AdbPairing", "start", &[]);
    }

    pub fn advanced_pair(&self, code: &str) {
        with(|s| pair(s, code));
    }

    /// Runs `id` over wireless debugging.
    pub fn advanced_test(&self) {
        if parse_port(&PORT.with(|p| p.peek())).is_none() {
            return STATUS.with(|s| s.set(tr("Kablosuz hata ayıklama portu 1–65535 arasında olmalı")));
        }
        STATUS.with(|s| s.set(tr("Kablosuz hata ayıklamaya bağlanılıyor…")));
        with(test_now);
    }

    pub fn start_helper(&self, command: &str) {
        start_helper(command.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::parse_port;

    #[test]
    fn ports() {
        assert_eq!(parse_port(""), Some(0));
        assert_eq!(parse_port("5555"), Some(5555));
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("70000"), None);
        assert_eq!(parse_port("12a"), None);
    }
}
