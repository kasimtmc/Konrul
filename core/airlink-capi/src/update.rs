//! Updates for the C++ app: airlink_update_check and airlink_update_download, over airlink-update (the latest
//! release on GitHub, and its files checked against SHA256SUMS). What to do with a file (replace the AppImage, run
//! the installer, open the APK...) is the app's: see `airlink_update_*` in airlink.h.

use std::ffi::c_char;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use airlink_update::{check, download};
use anyhow::{Result, anyhow};
use serde::Serialize;
use serde_json::json;

use crate::{AirlinkNode, guard, node_ref, read_str};

/// Runs an operation's work and reports it, also when the work panics (its op would otherwise
/// never get a result, and the app would wait on it for ever).
fn spawn_op<T: Serialize + Send + 'static>(
    n: &AirlinkNode,
    op: u64,
    work: impl std::future::Future<Output = Result<T>> + Send + 'static,
) {
    let shared = n.shared.clone();
    let task = n.rt.spawn(work);
    n.rt.spawn(async move {
        match task.await {
            Ok(res) => shared.op_result(op, res),
            Err(e) => shared.op_result::<T>(op, Err(anyhow!("update task failed: {e}"))),
        }
    });
}

/// # Safety
/// `node` as for `node_ref`.
/// Looks for a newer release. Value: {"version","tag","notes","page","assets":[{"name","url","size"}]}, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn airlink_update_check(node: *mut AirlinkNode) -> u64 {
    let Some(n) = (unsafe { node_ref(node) }) else {
        return 0;
    };
    guard(0, || {
        let op = n.shared.id();
        spawn_op(n, op, check());
        op
    })
}

/// # Safety
/// `node` as for `node_ref`; strings valid C strings.
/// Downloads a release file into `dir`, checked against `sums` (the release's SHA256SUMS URL, or
/// ""): update_progress {"op","done","total"} events; value: the file's path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn airlink_update_download(
    node: *mut AirlinkNode,
    url: *const c_char,
    sums: *const c_char,
    dir: *const c_char,
) -> u64 {
    let (Some(n), Some(url), Some(sums), Some(dir)) = (
        unsafe { node_ref(node) },
        unsafe { read_str(url) },
        unsafe { read_str(sums) },
        unsafe { read_str(dir) },
    ) else {
        return 0;
    };
    guard(0, || {
        let op = n.shared.id();
        let events = n.shared.clone();
        spawn_op(n, op, async move {
            // (at most ten a second, and always the last)
            let last = Mutex::new(Instant::now() - Duration::from_secs(1));
            let progress = move |done: u64, total: u64| {
                let mut last = last.lock().unwrap();
                if done < total && last.elapsed() < Duration::from_millis(100) {
                    return;
                }
                *last = Instant::now();
                events.push(
                    json!({"event": "update_progress", "op": op, "done": done, "total": total}),
                );
            };
            let res = download(&url, &sums, Path::new(&dir), progress).await;
            res.map(|p| p.to_string_lossy().into_owned())
        });
        op
    })
}
