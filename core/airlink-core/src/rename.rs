//! The app was called AirLink until 0.5.6: its folders move to Konrul's names the first time
//! Konrul starts. The data folder (identity, pairings, settings) and the folder received files go
//! to are renamed in place (the same disk: instant); where the new one already exists the old one's
//! entries are moved into it, and an entry of the same name already there stays where it was.

use std::fs;
use std::path::{Path, PathBuf};

/// The data folder: `~/.local/share/konrul` (Linux), `%APPDATA%\Konrul\Konrul\data` (Windows).
pub fn data_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("dev", "Konrul", "Konrul").map(|d| d.data_dir().to_path_buf())
}

/// AirLink's data folder (before 0.5.6).
pub fn old_data_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("dev", "AirLink", "AirLink").map(|d| d.data_dir().to_path_buf())
}

/// The folder for received files: `Downloads/Konrul` (the home folder's when there is no Downloads).
pub fn download_dir() -> PathBuf {
    downloads_parent().join("Konrul")
}

/// AirLink's (before 0.5.6).
pub fn old_download_dir() -> PathBuf {
    downloads_parent().join("AirLink")
}

fn downloads_parent() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| {
            u.download_dir()
                .map(|d| d.to_path_buf())
                .or_else(|| Some(u.home_dir().to_path_buf()))
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Moves `old` to `new`: renamed when `new` isn't there, else merged into it. Returns whether
/// anything moved. An empty `old` left behind is removed (and its empty parents up to `stop`,
/// for Windows' `AirLink\AirLink\data`).
pub fn move_folder(old: &Path, new: &Path, stop: Option<&Path>) -> bool {
    if !old.is_dir() || old == new {
        return false;
    }
    let moved = if !new.exists() {
        if let Some(parent) = new.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::rename(old, new).is_ok() || merge(old, new)
    } else {
        merge(old, new)
    };
    // (the old folder's parents, emptied: Windows' %APPDATA%\AirLink\AirLink)
    let mut dir = Some(old.to_path_buf());
    while let Some(d) = dir {
        if d.exists() && fs::remove_dir(&d).is_err() {
            break;
        }
        // (without `stop`, the old folder only: never Downloads itself)
        dir = d.parent().filter(|p| stop.is_some_and(|s| p.starts_with(s) && *p != s)).map(Path::to_path_buf);
    }
    moved
}

fn merge(old: &Path, new: &Path) -> bool {
    let Ok(entries) = fs::read_dir(old) else { return false };
    let _ = fs::create_dir_all(new);
    let mut moved = false;
    for entry in entries.flatten() {
        let from = entry.path();
        let to = new.join(entry.file_name());
        if !to.exists() {
            moved |= fs::rename(&from, &to).is_ok();
        } else if from.is_dir() && to.is_dir() {
            moved |= merge(&from, &to);
            let _ = fs::remove_dir(&from);
        }
    }
    moved
}

/// In the data folder's histories (received files, cloud downloads), paths under `old` now point
/// under `new`.
pub fn rewrite_paths(data_dir: &Path, old: &Path, new: &Path) {
    // As they are written in JSON (Windows' backslashes doubled), with the separator after them so
    // `AirLinkX` isn't taken for `AirLink`.
    let quote = |p: &Path| {
        let s = serde_json::to_string(&p.to_string_lossy()).unwrap_or_default();
        s.trim_matches('"').to_owned()
    };
    let sep = if cfg!(windows) { "\\\\" } else { "/" };
    let (from, to) = (quote(old) + sep, quote(new) + sep);
    for name in ["file-history.json", "cloud-history.json"] {
        let path = data_dir.join(name);
        let Ok(text) = fs::read_to_string(&path) else { continue };
        if text.contains(&from) {
            let _ = fs::write(&path, text.replace(&from, &to));
        }
    }
}

/// The standard folders, moved from AirLink's names (each start: once they moved, nothing is
/// left to do). `data_dir` is where the data folder is now.
pub fn migrate(data_dir: &Path) {
    if let Some(old) = old_data_dir() {
        let stop = directories::BaseDirs::new().map(|b| b.data_dir().to_path_buf());
        move_folder(&old, data_dir, stop.as_deref());
    }
    let (old, new) = (old_download_dir(), download_dir());
    if move_folder(&old, &new, None) {
        rewrite_paths(data_dir, &old, &new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_when_new_is_missing() {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join("AirLink"), t.path().join("Konrul"));
        fs::create_dir_all(old.join("sub")).unwrap();
        fs::write(old.join("sub/a.txt"), "a").unwrap();
        assert!(move_folder(&old, &new, None));
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(new.join("sub/a.txt")).unwrap(), "a");
    }

    #[test]
    fn merges_and_keeps_conflicts_in_old() {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join("AirLink"), t.path().join("Konrul"));
        fs::create_dir_all(old.join("d")).unwrap();
        fs::create_dir_all(new.join("d")).unwrap();
        fs::write(old.join("same.txt"), "old").unwrap();
        fs::write(new.join("same.txt"), "new").unwrap();
        fs::write(old.join("only-old.txt"), "o").unwrap();
        fs::write(old.join("d/x"), "x").unwrap();
        assert!(move_folder(&old, &new, None));
        assert_eq!(fs::read_to_string(new.join("same.txt")).unwrap(), "new");
        assert_eq!(fs::read_to_string(old.join("same.txt")).unwrap(), "old");
        assert!(new.join("only-old.txt").exists() && new.join("d/x").exists());
        assert!(!old.join("d").exists());
    }

    #[test]
    fn removes_emptied_parents_up_to_stop() {
        let t = tempfile::tempdir().unwrap();
        let old = t.path().join("AirLink/AirLink/data");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("k"), "k").unwrap();
        move_folder(&old, &t.path().join("Konrul/Konrul/data"), Some(t.path()));
        assert!(!t.path().join("AirLink").exists());
        assert!(t.path().join("Konrul/Konrul/data/k").exists());
    }

    #[test]
    fn rewrites_history_paths() {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join("AirLink"), t.path().join("Konrul"));
        let j = |p: &Path| serde_json::to_string(&p.join("a.jpg").to_string_lossy()).unwrap();
        let other = serde_json::to_string(&t.path().join("AirLinkX/b").to_string_lossy()).unwrap();
        fs::write(t.path().join("file-history.json"), format!("[{},{}]", j(&old), other)).unwrap();
        rewrite_paths(t.path(), &old, &new);
        let text = fs::read_to_string(t.path().join("file-history.json")).unwrap();
        assert_eq!(text, format!("[{},{}]", j(&new), other));
    }
}
