//! The UI's language: Turkish as written in the code, English from the table (`i18n_table.rs`). As the C++ app's
//! `i18n.cpp`: a setting "system", "tr" or "en", kept in a file of the data folder.

use kompoz::prelude::*;
use kompoz::runtime::kt::object::KtObject;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;

#[path = "i18n_table.rs"]
mod i18n_table;

fn table() -> &'static HashMap<&'static str, &'static str> {
    static T: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    T.get_or_init(|| i18n_table::TABLE.iter().copied().collect())
}

thread_local! {
    static SETTING: MutableState<String> = mutable_state_of("system".to_string());
}
static SETTING_FILE: OnceLock<PathBuf> = OnceLock::new();

fn system_turkish() -> bool {
    static T: OnceLock<bool> = OnceLock::new();
    *T.get_or_init(|| {
        // (the environment's word first, as on Linux; else the system's: Windows' own, Android's locale list)
        let posix = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty() && v != "C" && v != "POSIX");
        match posix {
            Some(v) => v.starts_with("tr"),
            None => kompoz::runtime::environment::system_languages().first().is_some_and(|l| l.starts_with("tr")),
        }
    })
}

/// "system", "tr" or "en".
pub fn language_setting() -> String {
    SETTING.with(|s| s.value())
}

pub fn set_language_setting(value: String) {
    let v = if value == "tr" || value == "en" { value } else { "system".to_string() };
    SETTING.with(|s| s.set(v.clone()));
    if let Some(f) = SETTING_FILE.get() {
        let _ = std::fs::write(f, &v);
    }
}

/// Reads the setting from its file (the UI thread, as the app starts).
pub fn load_language_setting(path: PathBuf) {
    if let Ok(saved) = std::fs::read_to_string(&path) {
        let saved = saved.trim();
        SETTING.with(|s| s.set(if saved == "tr" || saved == "en" { saved.to_string() } else { "system".to_string() }));
    }
    let _ = SETTING_FILE.set(path);
}

/// The language in effect is English.
pub fn english() -> bool {
    let s = language_setting();
    s == "en" || (s == "system" && !system_turkish())
}

/// A Turkish text in the UI's language.
pub fn tr(turkish: &str) -> String {
    if !english() {
        return turkish.to_string();
    }
    table().get(turkish).map_or_else(|| turkish.to_string(), |e| e.to_string())
}

fn text_of(v: &Option<Rc<dyn KtObject>>) -> String {
    let Some(v) = v else { return "null".into() };
    let a = KtObject::as_any(&**v);
    macro_rules! try_as { ($($t:ty),*) => { $( if let Some(x) = a.downcast_ref::<$t>() { return x.to_string(); } )* } }
    if let Some(b) = a.downcast_ref::<bool>() {
        return if *b { "1".into() } else { "0".into() };
    }
    try_as!(String, &'static str, i32, i64, u32, u64, usize, isize, f32, f64, char);
    format!("<{}>", KtObject::kt_class_name(&**v))
}

/// Fills `{}` with the values in order; in English `[one|many]` after a `{}` picks by that value.
/// `turkish` in the app's language, its {}s filled in order.
pub fn trs(turkish: &str, values: &[&str]) -> String {
    fill(&tr(turkish), &values.iter().map(|v| v.to_string()).collect::<Vec<_>>())
}

pub fn fill(pattern: &str, values: &[String]) -> String {
    let mut out = String::new();
    let mut next = 0;
    let mut last = String::new();
    let mut i = 0;
    let b = pattern.as_bytes();
    while i < b.len() {
        if pattern[i..].starts_with("{}") {
            last = values.get(next).cloned().unwrap_or_default();
            next += 1;
            out.push_str(&last);
            i += 2;
        } else if b[i] == b'[' {
            let (bar, close) = (pattern[i..].find('|').map(|x| x + i), pattern[i..].find(']').map(|x| x + i));
            match (bar, close) {
                (Some(bar), Some(close)) if bar < close => {
                    out.push_str(if last == "1" { &pattern[i + 1..bar] } else { &pattern[bar + 1..close] });
                    i = close + 1;
                }
                _ => {
                    out.push('[');
                    i += 1;
                }
            }
        } else {
            let ch = pattern[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Kotlin: `trf(turkish: String, vararg values: Any?): String`
pub fn trf(turkish: &str, values: Vec<Option<Rc<dyn KtObject>>>) -> String {
    let texts: Vec<String> = values.iter().map(text_of).collect();
    fill(&tr(turkish), &texts)
}

#[cfg(test)]
mod tests {
    use super::fill;
    #[test]
    fn plural() {
        assert_eq!(fill("{} [file|files]", &["1".into()]), "1 file");
        assert_eq!(fill("{} [file|files]", &["3".into()]), "3 files");
        assert_eq!(fill("{} cihazına gönderiliyor", &["Pixel".into()]), "Pixel cihazına gönderiliyor");
    }
}
