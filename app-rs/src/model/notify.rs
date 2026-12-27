//! The system's notifications (the C++ app's platform::notifyReceived, showDesktopNotification, askFileOffer and
//! notifyUpdate), through KompozR's notifications: the desktop's notification server on Linux, toasts on Windows.
//! What the user presses on one comes back as a NotificationActionEvent (home.kr's NotificationActionHandler) to
//! [`notification_action`].
//! Android: the requests, what was received and the password's question are the C++ app's Kotlin's (AirLinkService's
//! onPrompt, MainActivity's notifyReceived / askSendPassword), whose buttons answer with or without a window
//! (PromptReceiver → nativeRespond, nativeAnswerPassword); the others are KompozR's there too.

use super::state::with;
use super::types::Prompt;
use super::human_size;
use crate::core_link;
use crate::i18n::{tr, trs};
use kompoz::notifications::{Notification, NotificationAction, NotificationActionEvent, NotificationManager, NotificationType};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// What a notification's buttons act on.
enum Target {
    File(String),
    Offer(u64),
    Password,
    /// An app's question (its prompt's request id).
    App(u64),
}

thread_local! {
    /// Konrul's window is the focused one: what arrives is seen there, no notification.
    static FOREGROUND: Cell<bool> = const { Cell::new(false) };
    static NEXT: Cell<i32> = const { Cell::new(1) };
    static TARGETS: RefCell<HashMap<i32, Target>> = RefCell::new(HashMap::new());
}

/// Konrul's window focused or not (home.kr, as LocalWindowInfo says it).
pub fn set_app_foreground(foreground: bool) {
    FOREGROUND.with(|f| f.set(foreground));
}

fn show(title: String, body: String, actions: Vec<NotificationAction>, target: Option<Target>) -> i32 {
    let id = NEXT.with(|n| {
        let id = n.get();
        n.set(id.wrapping_add(1).max(1));
        id
    });
    if std::env::var_os("KONRUL_TEST").is_some() && std::env::var_os("KONRUL_NOTIFY").is_none() {
        return 0; // (test copies stay quiet unless asked)
    }
    let mut n = Notification::new(title, body, NotificationType::Info);
    n.actions = actions;
    if let Some(t) = target {
        TARGETS.with(|m| m.borrow_mut().insert(id, t));
    }
    NotificationManager::default().notify(id, n);
    id
}

/// A notification of the desktop's: a phone's, a request's, a battery's.
pub(super) fn desktop(title: impl Into<String>, body: impl Into<String>) {
    show(title.into(), body.into(), Vec::new(), None);
}

/// Files or a clipboard received, while Konrul's window isn't the focused one: a file's notification opens it or its
/// folder.
pub(super) fn received(from: &str, files: &[String], text: &str, secret: bool) {
    if FOREGROUND.with(Cell::get) {
        return;
    }
    #[cfg(target_os = "android")]
    {
        use crate::android::bridge::{call_void, Arg};
        call_void("MainActivity", "notifyReceived", &[Arg::Str(from), Arg::Strs(files), Arg::Str(text), Arg::Bool(secret)]);
        return;
    }
    #[allow(unreachable_code)]
    let (title, body) = received_text(from, files, text, secret);
    match files.first() {
        Some(first) => {
            show(title, body, vec![NotificationAction("open", tr("Aç")), NotificationAction("folder", tr("Klasörde göster"))],
                 Some(Target::File(first.clone())));
        }
        None => desktop(title, body),
    }
}

/// A file offer asked in a notification too (accepted or declined there, or in the window).
pub(super) fn offer(p: &Prompt) {
    #[cfg(target_os = "android")]
    {
        let files: Vec<_> = p.files.iter().map(|f| serde_json::json!({"path": f.path, "size": f.size})).collect();
        return prompt(serde_json::json!({"event": "file_offer", "request_id": p.request_id,
                                         "peer": {"name": p.peer_name}, "files": files}));
    }
    #[allow(unreachable_code)]
    let title = trs("{} dosya göndermek istiyor", &[&p.peer_name]);
    let text = if p.files.len() == 1 {
        format!("{} · {}", p.files[0].path, human_size(p.total_size))
    } else {
        trs("{} dosya, toplam {}", &[&p.files.len().to_string(), &human_size(p.total_size)])
    };
    show(title, text, vec![NotificationAction("accept", tr("Kabul et")), NotificationAction("reject", tr("Reddet"))],
         Some(Target::Offer(p.request_id)));
}

thread_local! {
    /// The password question's notification (taken back once answered).
    static PASSWORD_ID: Cell<i32> = const { Cell::new(0) };
}

/// A copied password: sent to the trusted devices? (asked in the window too).
pub(super) fn password() {
    #[cfg(target_os = "android")]
    {
        crate::android::bridge::call_void("MainActivity", "askSendPassword", &[]);
        return;
    }
    #[allow(unreachable_code)]
    let id = show(tr("Panoda şifre var"), tr("Güvenilir cihazlarınıza gönderilsin mi?"),
                  vec![NotificationAction("send", tr("Gönder")), NotificationAction("keep", tr("Gönderme"))], Some(Target::Password));
    PASSWORD_ID.with(|p| p.set(id));
}

/// The password's question answered: its notification goes.
pub(super) fn password_answered() {
    #[cfg(target_os = "android")]
    crate::android::bridge::call_void("MainActivity", "passwordAnswered", &[]);
    let id = PASSWORD_ID.with(|p| p.replace(0));
    if id != 0 {
        TARGETS.with(|m| m.borrow_mut().remove(&id));
        NotificationManager::default().cancel(id);
    }
}

/// An app asks to use Konrul: allowed or not (asked in the window and the tray panel too).
pub(super) fn app_access(request_id: u64, title: String, text: String) {
    #[cfg(target_os = "android")]
    {
        return prompt(serde_json::json!({"event": "app_access", "request_id": request_id, "title": title, "text": text,
                                         "peer": {"name": ""}}));
    }
    #[allow(unreachable_code)]
    show(title, text, vec![NotificationAction("accept", tr("Her zaman izin ver")), NotificationAction("accept_while", tr("30 gün izin ver")),
                           NotificationAction("reject", tr("Reddet"))], Some(Target::App(request_id)));
}

/// A prompt answered or gone: its notification goes too.
pub(super) fn prompt_gone(request_id: u64) {
    #[cfg(target_os = "android")]
    prompt(serde_json::json!({"event": "request_answered", "request_id": request_id}));
    let ids: Vec<i32> = TARGETS.with(|m| {
        let mut m = m.borrow_mut();
        let ids: Vec<i32> = m.iter().filter(|(_, t)| matches!(t, Target::App(r) | Target::Offer(r) if *r == request_id)).map(|(i, _)| *i).collect();
        for i in &ids {
            m.remove(i);
        }
        ids
    });
    for id in ids {
        NotificationManager::default().cancel(id);
    }
}

/// A device asks to pair: Android's notification (its code, Kodlar aynı / Reddet); a computer asks in its window.
pub(super) fn pairing(request_id: u64, peer_name: &str, code: &str) {
    #[cfg(target_os = "android")]
    prompt(serde_json::json!({"event": "pairing_request", "request_id": request_id, "peer": {"name": peer_name}, "code": code}));
    #[cfg(not(target_os = "android"))]
    let _ = (request_id, peer_name, code);
}

/// A request's event to AirLinkService.onPrompt (it shows or takes back the notification; none while Konrul is in
/// front).
#[cfg(target_os = "android")]
fn prompt(event: serde_json::Value) {
    if std::env::var_os("KONRUL_TEST").is_some() && std::env::var_os("KONRUL_NOTIFY").is_none() {
        return;
    }
    crate::android::bridge::call_void("AirLinkService", "onPrompt", &[crate::android::bridge::Arg::Str(&event.to_string())]);
}

/// A newer Konrul (the automatic check's).
pub(super) fn update(version: &str) {
    desktop(trs("Konrul {} çıktı", &[version]), tr("Konrul'un Ayarlar'ından güncelleyebilirsiniz."));
}

/// What the user pressed on one of Konrul's notifications (the notification itself: nothing more than it opening
/// the app, which the platform does).
pub fn notification_action(event: NotificationActionEvent) {
    let target = TARGETS.with(|m| m.borrow_mut().remove(&event.notification_id));
    match (target, event.action_id.as_str()) {
        (Some(Target::File(path)), "open") => crate::files::open_file(&path),
        (Some(Target::File(path)), "folder") => crate::files::show_in_folder(&path),
        (Some(Target::Offer(id)), answer @ ("accept" | "reject")) => {
            // (unless it was answered in the window already, or cancelled)
            if with(|s| s.prompts.peek().iter().any(|p| p.request_id == id)) {
                if let Some(node) = core_link::try_node() {
                    node.respond(id, answer == "accept");
                }
                with(|s| s.remove_prompt(id));
            }
        }
        (Some(Target::App(id)), answer @ ("accept" | "reject")) => super::App.respond(id, answer == "accept"),
        (Some(Target::App(id)), "accept_while") => super::App.allow_app_for_a_while(id),
        (Some(Target::Password), answer @ ("send" | "keep")) => super::App.answer_password_send(answer == "send"),
        (Some(t), "") => {
            TARGETS.with(|m| m.borrow_mut().insert(event.notification_id, t)); // (its buttons still to come)
        }
        _ => {}
    }
}

fn received_text(from: &str, files: &[String], text: &str, secret: bool) -> (String, String) {
    if !files.is_empty() {
        let name = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string();
        let title = if files.len() == 1 {
            trs("{} bir dosya gönderdi", &[from])
        } else {
            trs("{} {} dosya gönderdi", &[from, &files.len().to_string()])
        };
        let body = if files.len() > 1 {
            trs("{} ve {} dosya daha", &[&name(&files[0]), &(files.len() - 1).to_string()])
        } else {
            name(&files[0])
        };
        return (title, body);
    }
    if secret {
        return (trs("{} bir şifre gönderdi", &[from]), tr("Panoya kondu (gizli)"));
    }
    let body = if text.chars().count() > 240 { format!("{}…", text.chars().take(240).collect::<String>()) } else { text.to_string() };
    (trs("{} panosunu paylaştı", &[from]), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn received_lines() {
        let files = vec!["/a/b/Rapor.pdf".to_string(), "/a/c.txt".to_string()];
        let (t, b) = received_text("Telefon", &files, "", false);
        assert!(t.contains("Telefon") && t.contains('2'), "{t}");
        assert!(b.starts_with("Rapor.pdf"), "{b}");
        let (_, b) = received_text("Telefon", &files[..1], "", false);
        assert_eq!(b, "Rapor.pdf");
        let long = "x".repeat(300);
        let (_, b) = received_text("Telefon", &[], &long, false);
        assert_eq!(b.chars().count(), 241);
    }
}
