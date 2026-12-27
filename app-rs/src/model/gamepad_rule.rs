//! The gamepad as a full DualSense (Linux): games' light bar colour reaches the phone when /dev/uhid and the
//! controller's hidraw are the user's, which a udev rule set up once with the administrator's password does (the C++
//! app's platform_desktop installGamepadRule and gamepadRuleCurrent). Whether it is there is looked at every 10 s, as
//! the C++ app did (the user may set it up by hand meanwhile).

use super::App;
use crate::core_link::{self, OpResult};
use crate::i18n::tr;
use kompoz::prelude::*;

// The rule (app/packaging/linux/udev/70-airlink-gamepad.rules says the same, with more words): /dev/uhid and the
// controller's hidraw for the user, its touchpad's resolution. Its lines as the C++ app wrote them, so a rule it set
// up counts as current.
#[cfg(target_os = "linux")]
const RULE: &[&str] = &[
    "# AirLink: the phone as a full DualSense (light bar, motors). v2",
    "KERNEL==\"uhid\", TAG+=\"uaccess\"",
    "KERNEL==\"hidraw*\", KERNELS==\"*054C:0CE6*\", TAG+=\"uaccess\"",
    "# Its touchpad as a pad about 16 cm wide, so a finger on the phone moves the pointer well (AirLink's controllers' addresses start 02:a1:71).",
    "SUBSYSTEM==\"input\", KERNEL==\"event*\", ATTRS{name}==\"*DualSense Wireless Controller Touchpad\", ATTRS{uniq}==\"02:a1:71:*\", ENV{EVDEV_ABS_00}=\"::12\", ENV{EVDEV_ABS_01}=\"::12\", ENV{EVDEV_ABS_35}=\"::12\", ENV{EVDEV_ABS_36}=\"::12\"",
];
#[cfg(target_os = "linux")]
const RULE_PATH: &str = "/etc/udev/rules.d/70-airlink-gamepad.rules";

thread_local! {
    static FULL: MutableState<bool> = mutable_state_of(false);
    static CURRENT: MutableState<bool> = mutable_state_of(true);
    static STATUS: MutableState<String> = mutable_state_of(String::new());
}

/// Whether the rule can be set up here.
pub fn supported() -> bool {
    cfg!(target_os = "linux")
}

/// Whether the rule written is this one (false: none, or an older one to update).
#[cfg(target_os = "linux")]
fn rule_current() -> bool {
    let text = std::fs::read_to_string(RULE_PATH).unwrap_or_default();
    RULE.iter().all(|line| text.contains(line))
}

/// `printf '%s\n' 'line' … > the file`, then udev told: each line single-quoted for the shell.
#[cfg(target_os = "linux")]
fn install_script() -> String {
    let mut script = String::from("printf '%s\\n'");
    for line in RULE {
        script.push_str(" '");
        script.push_str(&line.replace('\'', "'\\''"));
        script.push('\'');
    }
    script.push_str(" > ");
    script.push_str(RULE_PATH);
    script.push_str(
        " && udevadm control --reload-rules && udevadm trigger --action=change --name-match=uhid \
         && udevadm trigger --action=change --subsystem-match=input",
    );
    script
}

/// Looks again (now, then every 10 s).
pub(super) fn tick() {
    if !supported() {
        return;
    }
    look();
    core_link::op_in(10_000, OpResult::GamepadRuleTick);
}

fn look() {
    #[cfg(target_os = "linux")]
    {
        let full = airlink_remote::available()["full"].as_bool().unwrap_or(false);
        let current = rule_current();
        FULL.with(|f| if f.peek() != full { f.set(full) });
        CURRENT.with(|c| if c.peek() != current { c.set(current) });
    }
}

/// The installer came back.
pub(super) fn done(ok: bool) {
    STATUS.with(|s| s.set(if ok { String::new() } else { tr("Kural kurulamadı") }));
    look();
}

impl App {
    /// Whether the phone's gamepad is made a full DualSense here (/dev/uhid the user's).
    pub fn full_gamepad(&self) -> bool {
        FULL.with(|f| f.value())
    }
    /// Whether the rule set up is this version's (false: an older one, to update).
    pub fn gamepad_rule_current(&self) -> bool {
        CURRENT.with(|c| c.value())
    }
    pub fn gamepad_rule_status(&self) -> String {
        STATUS.with(|s| s.value())
    }
    /// Sets the rule up with the administrator's password (pkexec), off the UI thread.
    pub fn install_gamepad_rule(&self) {
        #[cfg(target_os = "linux")]
        {
            STATUS.with(|s| s.set(tr("Yönetici şifresi bekleniyor…")));
            let ops = core_link::ops();
            core_link::spawn(async move {
                let ok = tokio::task::spawn_blocking(|| {
                    let ok = std::process::Command::new("pkexec")
                        .args(["/bin/sh", "-c", &install_script()])
                        .status()
                        .is_ok_and(|s| s.success());
                    if ok {
                        std::thread::sleep(std::time::Duration::from_millis(500)); // (the access list set)
                    }
                    ok
                })
                .await
                .unwrap_or(false);
                let _ = ops.send(OpResult::GamepadRuleDone(ok));
            });
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn script_writes_every_line() {
        let script = install_script();
        assert!(script.starts_with("printf '%s\\n' '# AirLink: the phone as a full DualSense"));
        assert!(script.contains("'KERNEL==\"uhid\", TAG+=\"uaccess\"'"));
        assert!(script.contains("(AirLink'\\''s controllers'\\'' addresses start 02:a1:71)."));
        assert!(script.contains(" > /etc/udev/rules.d/70-airlink-gamepad.rules && udevadm control --reload-rules"));
        // (the shell gives back the lines themselves)
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &script.split(" > ").next().unwrap().to_string()])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), RULE.join("\n") + "\n");
    }
}
