//! A phone's permissions (the C++ app's batteryRestricted, notificationAccess, smsAccess, callAccess, screenControl and
//! filesAccess states, and their platform_android calls): looked at now and then, since the user grants them in
//! Android's Settings, away from Konrul. Settings' İzinler cards and the devices' "N izin eksik" line show them. A
//! computer has none of these.

use super::App;
use kompoz::prelude::*;
use std::cell::Cell;

#[derive(Clone, Copy, Default, PartialEq)]
struct Granted {
    battery_restricted: bool,
    notifications: bool,
    sms: bool,
    calls: bool,
    screen_control: bool,
    files: bool,
    autostart_settings: bool,
}

thread_local! {
    static GRANTED: MutableState<Granted> = mutable_state_of(Granted::default());
    static TICKS: Cell<u32> = const { Cell::new(0) };
}

#[cfg(target_os = "android")]
fn ask(class: &'static str, method: &'static str) -> bool {
    crate::android::bridge::call_bool(class, method, &[])
}

#[cfg(target_os = "android")]
fn tell(class: &'static str, method: &'static str) {
    crate::android::bridge::call_void(class, method, &[]);
}

/// Looks again at once (Konrul starting), then every 40th call (the pump's 50 ms: every two seconds).
pub(super) fn tick() {
    let n = TICKS.with(|t| {
        let n = t.get();
        t.set(n.wrapping_add(1));
        n
    });
    if n % 40 == 0 {
        refresh();
        super::fling::refresh();
    }
}

fn refresh() {
    #[cfg(target_os = "android")]
    {
        let now = Granted {
            battery_restricted: ask("MainActivity", "batteryRestricted"),
            notifications: ask("AirLinkNotificationListener", "accessGranted"),
            sms: ask("MainActivity", "smsGranted"),
            calls: ask("MainActivity", "callsGranted"),
            screen_control: ask("MainActivity", "screenControlEnabled"),
            files: ask("MainActivity", "filesGranted"),
            autostart_settings: ask("MainActivity", "needsBackgroundAutostartSettings"),
        };
        GRANTED.with(|g| {
            if g.peek() != now {
                g.set(now);
            }
        });
    }
}

fn granted() -> Granted {
    GRANTED.with(|g| g.value())
}

/// Xiaomi's "start in the background" switch, which Android itself has no call for: its Settings page.
pub fn needs_background_autostart_settings() -> bool {
    granted().autostart_settings
}
pub fn open_background_autostart_settings() {
    #[cfg(target_os = "android")]
    tell("MainActivity", "openBackgroundAutostartSettings");
}
/// Android's battery optimization's exemption asked for (its own dialog).
pub fn request_battery_exemption() {
    #[cfg(target_os = "android")]
    tell("MainActivity", "requestBatteryExemption");
}

impl App {
    pub fn battery_restricted(&self) -> bool {
        granted().battery_restricted
    }
    pub fn can_share_notifications(&self) -> bool {
        !crate::is_desktop()
    }
    pub fn notification_access(&self) -> bool {
        granted().notifications
    }
    pub fn open_notification_access_settings(&self) {
        #[cfg(target_os = "android")]
        tell("AirLinkNotificationListener", "openAccessSettings");
    }
    pub fn can_share_sms(&self) -> bool {
        !crate::is_desktop()
    }
    pub fn sms_access(&self) -> bool {
        granted().sms
    }
    pub fn request_sms_access(&self) {
        #[cfg(target_os = "android")]
        tell("MainActivity", "requestSmsPermissions");
    }
    pub fn can_share_calls(&self) -> bool {
        !crate::is_desktop()
    }
    pub fn call_access(&self) -> bool {
        granted().calls
    }
    pub fn request_call_access(&self) {
        #[cfg(target_os = "android")]
        tell("MainActivity", "requestCallPermissions");
    }
    pub fn can_share_screen(&self) -> bool {
        !crate::is_desktop()
    }
    pub fn screen_control(&self) -> bool {
        granted().screen_control
    }
    pub fn open_screen_control_settings(&self) {
        #[cfg(target_os = "android")]
        tell("MainActivity", "openScreenControlSettings");
    }
    /// A code the phone's QR scanner read: a computer's pairing link pairs with it (true); anything else is said not
    /// to be one, and the scanner goes on.
    pub fn open_pair_code(&self, text: String) -> bool {
        match super::share::pair_address_of(&text) {
            Some(address) => {
                self.pair_address(&address);
                true
            }
            None => {
                super::state::with(|s| s.notice(crate::i18n::tr("Bu bir Konrul eşleştirme kodu değil")));
                false
            }
        }
    }
    /// The QR scanner's texts in English (else Turkish), as the app's language is.
    pub fn english_ui(&self) -> bool {
        crate::i18n::english()
    }
    pub fn files_access(&self) -> bool {
        granted().files
    }
    pub fn request_files_access(&self) {
        #[cfg(target_os = "android")]
        tell("MainActivity", "requestFilesAccess");
    }
}
