//! The local API's files.stream (API 5; the C++ app's apiStreamUrl, serveStream): another device's file over HTTP
//! on 127.0.0.1, for any player. Each address has a long random part, and is short-lived: unused 5 minutes after it
//! was given, or 30 minutes after its last request, it is gone. On Linux and Windows only the app that asked for it
//! (or, on Linux, a program it started) may use it: the connection's process is looked up. A
//! player's requests (byte ranges too) are read from the device with files.read (model/api.rs asks it on the UI
//! thread: `OpResult::StreamRead`), a 512 KiB piece at a time, one piece ahead.

use crate::core_link::{self, OpResult};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;

const CHUNK: i64 = 512 * 1024;

#[derive(Clone)]
struct Stream {
    device: String,
    path: String,
    name: String,
    size: i64,
    used_at: i64,
    made_at: i64,
    /// The app that asked for it (api_server::ApiApp's id).
    owner: String,
    /// `quality: "preview"`: the video made 720p as it is played, by the device (model/preview_stream.rs).
    preview: bool,
}

/// An address nobody used this long after it was given is gone; one unused this long after its last request too.
const FIRST_USE_MS: i64 = 5 * 60 * 1000;
const IDLE_MS: i64 = 30 * 60 * 1000;

struct Streams {
    port: u16,
    by_token: HashMap<String, Stream>,
}

static STREAMS: Mutex<Option<Streams>> = Mutex::new(None);

fn now() -> i64 {
    crate::model::state::now_ms()
}

fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..4)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_i64(now() ^ i);
            format!("{:016x}", h.finish())
        })
        .collect::<String>()[..32]
        .to_string()
}

fn url_part(text: &str) -> String {
    text.bytes()
        .map(|c| if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) { (c as char).to_string() } else { format!("%{c:02X}") })
        .collect()
}

pub fn mime_of(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "wma" => "audio/x-ms-wma",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "3gp" => "video/3gpp",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        "jxl" => "image/jxl",
        "aif" | "aiff" => "audio/aiff",
        "pdf" => "application/pdf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn unbase64(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let (mut out, mut acc, mut bits) = (Vec::with_capacity(text.len() * 3 / 4), 0u32, 0);
    for v in text.bytes().filter_map(value) {
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// The address of `path` on `device` (its `size` known): a new one each time; "" if the server didn't start.
pub fn url(device: &str, path: &str, name: &str, size: i64, owner: &str, preview: bool) -> String {
    let mut guard = STREAMS.lock().unwrap();
    if guard.is_none() {
        let Ok(listener) = std::net::TcpListener::bind("127.0.0.1:0") else { return String::new() };
        let Ok(port) = listener.local_addr().map(|a| a.port()) else { return String::new() };
        let _ = listener.set_nonblocking(true);
        core_link::spawn(async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
            while let Ok((client, _)) = listener.accept().await {
                tokio::spawn(serve(client));
            }
        });
        *guard = Some(Streams { port, by_token: HashMap::new() });
    }
    let streams = guard.as_mut().unwrap();
    let t = now();
    streams.by_token.retain(|_, s| !expired(s, t));
    if streams.by_token.len() >= 512 {
        // (the longest unused goes)
        if let Some(oldest) = streams.by_token.iter().min_by_key(|(_, s)| s.used_at).map(|(t, _)| t.clone()) {
            streams.by_token.remove(&oldest);
        }
    }
    let t = token();
    // (a preview is an MP4 whatever the video was: its name says so)
    let shown = if preview { format!("{}.mp4", name.rsplit_once('.').map_or(name, |(stem, _)| stem)) } else { name.to_string() };
    streams.by_token.insert(t.clone(), Stream { device: device.into(), path: path.into(), name: shown.clone(), size, used_at: 0, made_at: now(), owner: owner.into(), preview });
    format!("http://127.0.0.1:{}/{t}/{}", streams.port, url_part(&shown))
}

/// Whether `path` is a video by its name (files.stream's preview takes only those).
pub fn is_video(path: &str) -> bool {
    mime_of(path).starts_with("video/")
}

fn expired(s: &Stream, now: i64) -> bool {
    if s.used_at == 0 { now - s.made_at > FIRST_USE_MS } else { now - s.used_at > IDLE_MS }
}

/// The app at a connection's other end is the one the address was given to (or, on Linux, a program it started).
/// Android can't tell (another app's TCP connections can't be looked up there): the address's secrecy and short life
/// stand alone.
#[cfg(target_os = "android")]
fn owner_connects(_client: &TcpStream, _owner: &str) -> bool {
    true
}

#[cfg(not(target_os = "android"))]
fn owner_connects(client: &TcpStream, owner: &str) -> bool {
    {
        let Ok(peer) = client.peer_addr() else { return false };
        let Some(pid) = local_tcp_pid(peer.port()) else { return false };
        #[cfg(windows)]
        return crate::api_server::app_of_pid(pid).id == owner;
        #[cfg(not(windows))]
        {
            // (the process, its parent, theirs… up to the session)
            let mut pid = pid;
            for _ in 0..8 {
                if crate::api_server::app_of_pid(pid).id == owner {
                    return true;
                }
                let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
                match status.lines().find_map(|l| l.strip_prefix("PPid:")).and_then(|v| v.trim().parse::<u32>().ok()) {
                    Some(parent) if parent > 1 => pid = parent,
                    _ => return false,
                }
            }
            false
        }
    }
}

/// The process whose TCP socket on 127.0.0.1 has local port `port` (the client of our server).
#[cfg(all(unix, not(target_os = "android")))]
fn local_tcp_pid(port: u16) -> Option<u32> {
    let want = format!(":{port:04X}");
    let mut inode = None;
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let text = std::fs::read_to_string(table).unwrap_or_default();
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() > 9 && cols[1].ends_with(&want) && cols[9] != "0" {
                inode = Some(format!("socket:[{}]", cols[9]));
                break;
            }
        }
        if inode.is_some() {
            break;
        }
    }
    let inode = inode?;
    let me = std::process::id();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if pid == me {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        for fd in fds.flatten() {
            if std::fs::read_link(fd.path()).is_ok_and(|l| l.to_str() == Some(inode.as_str())) {
                return Some(pid);
            }
        }
    }
    None
}

#[cfg(windows)]
fn local_tcp_pid(port: u16) -> Option<u32> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL};
    use windows_sys::Win32::Networking::WinSock::AF_INET;
    let mut size = 0u32;
    unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0) };
    let mut buf = vec![0u8; size as usize + 4096];
    size = buf.len() as u32;
    if unsafe { GetExtendedTcpTable(buf.as_mut_ptr().cast(), &mut size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0) } != 0 {
        return None;
    }
    let table = unsafe { &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID) };
    let rows = unsafe { std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize) };
    rows.iter().find(|r| u16::from_be((r.dwLocalPort & 0xffff) as u16) == port && r.dwOwningPid != std::process::id()).map(|r| r.dwOwningPid)
}

/// `length` bytes of the file at `offset` (fewer at its end), asked of the device; None if it can't give them.
async fn read_chunk(s: &Stream, offset: i64, length: i64) -> Option<Vec<u8>> {
    let (tx, rx) = oneshot::channel();
    core_link::ops().send(OpResult::StreamRead { device: s.device.clone(), path: s.path.clone(), offset, length, reply: tx }).ok()?;
    rx.await.ok().flatten()
}

async fn serve(mut client: TcpStream) {
    let mut request = Vec::new();
    let mut buf = [0u8; 4096];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < 16384 {
        match client.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => request.extend_from_slice(&buf[..n]),
        }
    }
    let request = String::from_utf8_lossy(&request).to_string();
    let first = request.lines().next().unwrap_or_default().to_string();
    let head = first.starts_with("HEAD ");
    if !head && !first.starts_with("GET ") {
        let _ = client.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
        return;
    }
    let target = first.split(' ').nth(1).unwrap_or_default().trim_start_matches('/');
    let token = target.split('/').next().unwrap_or_default();
    let stream = {
        let mut guard = STREAMS.lock().unwrap();
        let t = now();
        guard.as_mut().and_then(|s| {
            s.by_token.retain(|_, st| !expired(st, t));
            s.by_token.get(token).cloned()
        })
    };
    let stream = match stream {
        Some(s) if !owner_connects(&client, &s.owner) => {
            let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
            return;
        }
        Some(s) => {
            if let Some(st) = STREAMS.lock().unwrap().as_mut().and_then(|g| g.by_token.get_mut(token)) {
                st.used_at = now();
            }
            Some(s)
        }
        None => None,
    };
    let Some(stream) = stream else {
        let _ = client.write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
        return;
    };
    if stream.preview {
        return serve_preview(client, stream, token, target, head).await;
    }
    let (mut start, mut end, mut ranged) = (0i64, stream.size - 1, false);
    let range = request.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range:").map(|v| v.trim().to_string()));
    if let Some(spec) = range.as_deref().and_then(|v| v.strip_prefix("bytes=")) {
        let spec = spec.split(',').next().unwrap_or_default();
        let (a, b) = spec.split_once('-').unwrap_or((spec, ""));
        let (a, b) = (a.trim(), b.trim());
        if a.is_empty() && !b.is_empty() {
            start = (stream.size - b.parse::<i64>().unwrap_or(0)).max(0);
        } else {
            start = a.parse().unwrap_or(0);
            if !b.is_empty() {
                end = end.min(b.parse().unwrap_or(end));
            }
        }
        ranged = true;
    }
    if stream.size > 0 && (start >= stream.size || start > end) {
        let out = format!("HTTP/1.1 416 Range Not Satisfiable\r\nConnection: close\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\n\r\n", stream.size);
        let _ = client.write_all(out.as_bytes()).await;
        return;
    }
    let length = if stream.size > 0 { end - start + 1 } else { 0 };
    // (the first piece before the headers: a device that can't give it is a 502, not a cut-off 200)
    let mut chunk = Vec::new();
    if !head && length > 0 {
        match read_chunk(&stream, start, CHUNK.min(length)).await {
            Some(c) => chunk = c,
            None => {
                let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
                return;
            }
        }
    }
    let mut headers = format!(
        "HTTP/1.1 {}\r\nConnection: close\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Length: {length}\r\n",
        if ranged { "206 Partial Content" } else { "200 OK" },
        mime_of(&stream.name)
    );
    if ranged {
        headers += &format!("Content-Range: bytes {start}-{end}/{}\r\n", stream.size);
    }
    headers += "\r\n";
    if client.write_all(headers.as_bytes()).await.is_err() || head || length == 0 {
        return;
    }
    let mut at = start;
    loop {
        let next = at + chunk.len() as i64;
        let more = !chunk.is_empty() && next <= end;
        // (the next piece asked while this one goes)
        let s = stream.clone();
        let ahead = more.then(|| tokio::spawn(async move { read_chunk(&s, next, CHUNK.min(end - next + 1)).await }));
        let sent = chunk.is_empty() || client.write_all(&chunk).await.is_ok();
        let Some(ahead) = ahead else { break };
        let got = ahead.await.ok().flatten();
        let (true, Some(c)) = (sent, got) else { break };
        at = next;
        chunk = c;
    }
}

/// The next piece of preview `sid` (its video from `start_ms`, started by the first pull); empty at its end, None if
/// the device can't give it.
async fn pull(s: &Stream, sid: &str, start_ms: i64) -> Option<Vec<u8>> {
    let (tx, rx) = oneshot::channel();
    core_link::ops()
        .send(OpResult::PreviewRead { device: s.device.clone(), path: s.path.clone(), sid: sid.to_string(), start_ms, reply: tx })
        .ok()?;
    rx.await.ok().flatten()
}

/// A preview's request: a fragmented MP4 of no known length (no ranges), its pieces sent as the device makes them,
/// from the URL's `?start_ms=` (a seek is a new request; the key frame before it is where it begins). Each request
/// is a preview of its own on the device, stopped when the player goes.
async fn serve_preview(mut client: TcpStream, stream: Stream, key: &str, target: &str, head: bool) {
    const HEADERS: &[u8] = b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: video/mp4\r\nAccept-Ranges: none\r\nCache-Control: no-store\r\n\r\n";
    if head {
        let _ = client.write_all(HEADERS).await;
        return;
    }
    let start_ms = target
        .split_once('?')
        .map(|(_, q)| q)
        .unwrap_or_default()
        .split('&')
        .find_map(|kv| kv.strip_prefix("start_ms="))
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0)
        .max(0);
    let sid = token();
    // (the first piece before the headers: a device that can't make it is a 502, not an empty 200)
    let mut piece = match pull(&stream, &sid, start_ms).await {
        Some(p) => p,
        None => {
            core_link::send_app_message(stream.device.clone(), "files.preview_stop", serde_json::json!({ "sid": sid }));
            let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
            return;
        }
    };
    let mut sent_bytes = piece.len();
    let mut why = "the player closed";
    if client.write_all(HEADERS).await.is_ok() {
        while !piece.is_empty() {
            // (the next piece asked while this one goes)
            let (s, id) = (stream.clone(), sid.clone());
            let ahead = tokio::spawn(async move { pull(&s, &id, start_ms).await });
            let sent = client.write_all(&piece).await.is_ok();
            let next = ahead.await.ok().flatten();
            match (sent, next) {
                (true, Some(p)) => {
                    sent_bytes += p.len();
                    piece = p
                }
                (true, None) => {
                    why = "the device failed";
                    break;
                }
                _ => break,
            }
            if piece.is_empty() {
                why = "it ended";
            }
            if let Some(st) = STREAMS.lock().unwrap().as_mut().and_then(|g| g.by_token.get_mut(key)) {
                st.used_at = now();
            }
        }
    }
    let line = format!("konrul: preview {sid} from {start_ms} ms: {sent_bytes} bytes sent, {why}; stop sent");
    #[cfg(target_os = "android")]
    crate::android::bridge::log(&line);
    #[cfg(not(target_os = "android"))]
    eprintln!("{line}");
    core_link::send_app_message(stream.device.clone(), "files.preview_stop", serde_json::json!({ "sid": sid }));
}

#[cfg(test)]
mod tests {
    #[test]
    fn helpers() {
        assert_eq!(super::unbase64("Zm9vYmFy"), b"foobar");
        assert_eq!(super::unbase64("Zm8="), b"fo");
        assert_eq!(super::url_part("şarkı 1.mp3"), "%C5%9Fark%C4%B1%201.mp3");
        assert_eq!(super::mime_of("A.FLAC"), "audio/flac");
    }
}
