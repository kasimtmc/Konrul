//! Konrul's local API (docs/api/README.md), its transport (the C++ app's api_server.cpp): a Unix socket of this
//! user's (Linux) or a named pipe (Windows), each line a JSON request, each answer or event a JSON line back. What
//! comes goes to the UI thread as `OpResult::Api` (model/api.rs answers it); `reply` writes back. Each connection's
//! program is told apart by its executable (or Flatpak id): plyGround's own apps (Sergi, Raf, Tını) by name.
//! A test copy (KONRUL_TEST) listens in its data folder, never on the real address (a running Konrul's).
//! files.stream's HTTP server is api_stream.rs'. Android has no socket (apps are kept from each other's): plyGround's
//! apps come through AirLinkApi's provider (`call`), each calling app a virtual connection whose answers it waits for
//! and whose events it collects (asked for with "events").

use crate::core_link::{self, OpResult};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// The program at a connection's other end.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApiApp {
    /// Its executable's path (or Flatpak id): how the user's answer is kept.
    pub id: String,
    pub name: String,
    /// One of plyGround's own (needs no permission).
    pub plyground: bool,
    /// What its hello said it uses and why: (scope, purpose). Another app may use only these.
    pub purposes: Vec<(String, String)>,
    /// Runs from a place anyone (or any download) can put a program: the question warns.
    pub unsafe_place: bool,
    /// Android: its signing certificate's SHA-256 (hex): another app taking its package name later isn't it.
    pub signer: String,
}

/// Interpreters: a program run by one is told apart by its script (else every script would be the same app).
const INTERPRETERS: &[&str] = &[
    "python", "python2", "python3", "pypy", "pypy3", "node", "nodejs", "bun", "deno", "ruby", "perl", "php", "lua", "luajit", "bash", "sh",
    "dash", "zsh", "fish", "ksh", "tclsh", "wish", "rscript", "julia", "java", "dotnet", "mono", "pwsh", "powershell", "osascript", "electron",
];

fn interpreter(file: &str) -> bool {
    let mut n = file.to_lowercase();
    if let Some(s) = n.strip_suffix(".exe") {
        n = s.to_string();
    }
    if let Some(s) = n.strip_suffix('w') {
        if s == "python" || s == "pythonw" || s.starts_with("python3") {
            n = s.to_string(); // (pythonw)
        }
    }
    // (python3.14, lua5.4, ruby3.3)
    let stem = n.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    INTERPRETERS.contains(&n.as_str()) || INTERPRETERS.contains(&stem)
}

/// What an interpreter runs, from its command line: a script's absolute path ("" if it runs none: -c, -e, a REPL).
/// `cwd` resolves a relative one.
fn script_of(args: &[String], cwd: &std::path::Path) -> String {
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            // (code from the command line or standard input: no script to know it by)
            "-" | "-c" | "-e" | "--eval" | "-p" | "--print" | "-Command" | "-command" => return String::new(),
            "-m" => return args.get(i + 1).map(|m| format!("-m {m}")).unwrap_or_default(),
            "-jar" => return args.get(i + 1).map(|j| absolute(j, cwd)).unwrap_or_default(),
            "-File" | "-file" => return args.get(i + 1).map(|f| absolute(f, cwd)).unwrap_or_default(),
            // (options taking a value)
            "-W" | "-X" | "-cp" | "-classpath" | "--class-path" | "-I" | "-r" | "--require" | "-x" => i += 2,
            "--" => return args.get(i + 1).map(|s| absolute(s, cwd)).unwrap_or_default(),
            s if s.starts_with('-') => i += 1,
            s => return absolute(s, cwd),
        }
    }
    String::new()
}

fn absolute(path: &str, cwd: &std::path::Path) -> String {
    let p = std::path::Path::new(path);
    let full = if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) };
    std::fs::canonicalize(&full).unwrap_or(full).display().to_string()
}

/// A program in a place where anything can land: temporary folders, Downloads, a folder anyone may write to.
fn unsafe_place(path: &str) -> bool {
    let lower = path.to_lowercase().replace('\\', "/");
    if ["/tmp/", "/var/tmp/", "/dev/shm/", "/appdata/local/temp/", "/downloads/", "/indirilenler/", "/i̇ndirilenler/"].iter().any(|d| lower.contains(d)) {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut dir = std::path::Path::new(path).parent();
        while let Some(d) = dir {
            if std::fs::metadata(d).is_ok_and(|m| m.permissions().mode() & 0o002 != 0 && m.permissions().mode() & 0o1000 == 0) {
                return true; // (writable by anyone, without the sticky bit)
            }
            dir = d.parent();
        }
    }
    false
}

static NEXT: AtomicU64 = AtomicU64::new(1);
static CLIENTS: Mutex<Option<HashMap<u64, mpsc::UnboundedSender<String>>>> = Mutex::new(None);

/// plyGround's apps on a computer, by their programs' names: a new app is added here (Android tells them by their
/// signature, a Flatpak by its com.plyg. id, so there it needs nothing).
const PLYGROUND_APPS: &[&str] = &["sergi", "raf", "tini", "tını"];

/// plyGround's own programs on a computer, by name (a program of the user's can't be told apart any better: it could
/// do as much as the user anyway): one of PLYGROUND_APPS, also as plyground-<name> and as cargo's build of it
/// (<name>-<16 hex digits>, its tests'), and any plyground-<name> (an app not listed yet).
fn plyground_program(name: &str) -> bool {
    let mut n = name.to_lowercase();
    if let Some(s) = n.strip_suffix(".exe") {
        n = s.to_string();
    }
    if let Some((stem, hash)) = n.rsplit_once('-') {
        if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            n = stem.to_string();
        }
    }
    match n.strip_prefix("plyground-") {
        Some(rest) => !rest.is_empty(),
        None => PLYGROUND_APPS.contains(&n.as_str()),
    }
}

fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Where the API listens.
pub fn address() -> String {
    if std::env::var_os("KONRUL_TEST").is_some() {
        let dir = crate::model::state::with(|s| s.me.peek().data_dir);
        #[cfg(windows)]
        return format!(r"\\.\pipe\konrul-test-api-{}", base_name(&dir));
        #[cfg(not(windows))]
        return format!("{dir}/api.sock");
    }
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        format!(r"\\.\pipe\airlink-api-{user}")
    }
    #[cfg(not(windows))]
    {
        match std::env::var("XDG_RUNTIME_DIR") {
            Ok(r) if !r.is_empty() => format!("{r}/airlink-api.sock"),
            _ => format!("/tmp/airlink-api-{}.sock", unsafe { libc::getuid() }),
        }
    }
}

/// Starts listening (once).
pub fn serve() {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    *CLIENTS.lock().unwrap() = Some(HashMap::new());
    if cfg!(target_os = "android") {
        return; // (AirLinkApi's provider: call)
    }
    let address = address();
    core_link::spawn(async move {
        if let Err(e) = listen(&address).await {
            eprintln!("Konrul: the API didn't start at {address}: {e:#}");
        }
    });
}

/// Writes a line to a connection (an answer or an event); a gone one is let be.
pub fn reply(connection: u64, line: String) {
    if connection & VIRTUAL != 0 {
        return virtual_reply(connection, line);
    }
    if let Some(tx) = CLIENTS.lock().unwrap().as_ref().and_then(|c| c.get(&connection)) {
        let _ = tx.send(line);
    }
}

/// A connection's lines read, its answers written, until it goes.
async fn client<R, W>(app: ApiApp, read: R, mut write: W)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    if let Some(c) = CLIENTS.lock().unwrap().as_mut() {
        c.insert(id, tx);
    }
    let ops = core_link::ops();
    let _ = ops.send(OpResult::Api { connection: id, app: Some(app), line: String::new() });
    let writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            // (a client that reads nothing for 2 s is let go: Konrul doesn't wait on it)
            let wrote = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                write.write_all(line.as_bytes()).await?;
                write.write_all(b"\n").await?;
                write.flush().await
            })
            .await;
            if !matches!(wrote, Ok(Ok(()))) {
                break;
            }
        }
    });
    let mut lines = BufReader::new(read);
    let mut line = String::new();
    loop {
        line.clear();
        match lines.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) if line.len() > 1 << 20 => break, // (a line a megabyte long isn't a request)
            Ok(_) => {
                let l = line.trim_end_matches(['\n', '\r']);
                if !l.is_empty() {
                    let _ = ops.send(OpResult::Api { connection: id, app: None, line: l.to_string() });
                }
            }
        }
    }
    if let Some(c) = CLIENTS.lock().unwrap().as_mut() {
        c.remove(&id);
    }
    writer.abort();
    let _ = ops.send(OpResult::ApiClosed { connection: id });
}

#[cfg(unix)]
async fn listen(address: &str) -> std::io::Result<()> {
    let _ = std::fs::remove_file(address); // (one Konrul a user: the single-instance claim saw to that)
    // (made 0600, never readable by others even for a moment)
    let was = unsafe { libc::umask(0o177) };
    let bound = tokio::net::UnixListener::bind(address);
    unsafe { libc::umask(was) };
    let listener = bound?;
    loop {
        let (stream, _) = listener.accept().await?;
        let app = socket_app(&stream);
        let (r, w) = stream.into_split();
        tokio::spawn(client(app, r, w));
    }
}

/// The program at the socket's other end (a Flatpak's id, else its executable).
#[cfg(unix)]
fn socket_app(stream: &tokio::net::UnixStream) -> ApiApp {
    let Some(pid) = stream.peer_cred().ok().and_then(|c| c.pid()).filter(|p| *p > 0) else { return ApiApp::default() };
    app_of_pid(pid as u32)
}

/// The program process `pid` runs, as the API tells apps apart (a Flatpak's id, an executable, a script).
#[cfg(unix)]
pub fn app_of_pid(pid: u32) -> ApiApp {
    let proc = format!("/proc/{pid}");
    if let Ok(info) = std::fs::read_to_string(format!("{proc}/root/.flatpak-info")) {
        if let Some(id) = info.lines().find_map(|l| l.strip_prefix("name=")) {
            return ApiApp { id: id.into(), name: id.rsplit('.').next().unwrap_or(id).into(), plyground: id.starts_with("com.plyg."), ..Default::default() };
        }
    }
    let Ok(exe) = std::fs::read_link(format!("{proc}/exe")) else { return ApiApp::default() };
    let path = exe.display().to_string();
    let name = base_name(&path).to_string();
    if interpreter(&name) {
        // (a script: the app is the script, run by this interpreter)
        let args: Vec<String> = std::fs::read(format!("{proc}/cmdline"))
            .unwrap_or_default()
            .split(|b| *b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).to_string())
            .collect();
        let cwd = std::fs::read_link(format!("{proc}/cwd")).unwrap_or_default();
        let script = script_of(&args, &cwd);
        if script.is_empty() {
            return ApiApp::default(); // (no script to tell it by: not_allowed)
        }
        let script_name = base_name(script.trim_start_matches("-m ")).to_string();
        let place = if script.starts_with("-m ") { &path } else { &script };
        return ApiApp {
            plyground: plyground_program(&script_name),
            unsafe_place: unsafe_place(place),
            id: format!("{path} {script}"),
            name: script_name,
            ..Default::default()
        };
    }
    ApiApp { plyground: plyground_program(&name), unsafe_place: unsafe_place(&path), id: path, name, ..Default::default() }
}

#[cfg(windows)]
async fn listen(address: &str) -> std::io::Result<()> {
    use tokio::net::windows::named_pipe::ServerOptions;
    // This user's only (the default security), never from another computer.
    let mut server = ServerOptions::new().first_pipe_instance(true).reject_remote_clients(true).create(address)?;
    loop {
        server.connect().await?;
        let connected = server;
        server = ServerOptions::new().reject_remote_clients(true).create(address)?;
        let app = pipe_app(&connected);
        let (r, w) = tokio::io::split(connected);
        tokio::spawn(client(app, r, w));
    }
}

/// The program at the pipe's other end.
#[cfg(windows)]
fn pipe_app(pipe: &tokio::net::windows::named_pipe::NamedPipeServer) -> ApiApp {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
    let mut pid = 0u32;
    if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle() as _, &mut pid) } == 0 {
        return ApiApp::default();
    }
    app_of_pid(pid)
}

/// The program process `pid` runs, as the API tells apps apart (its .exe).
#[cfg(windows)]
pub fn app_of_pid(pid: u32) -> ApiApp {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return ApiApp::default();
    }
    let mut buf = vec![0u16; 32768];
    let mut size = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut size) } != 0;
    unsafe { CloseHandle(process) };
    if !ok {
        return ApiApp::default();
    }
    let path = String::from_utf16_lossy(&buf[..size as usize]);
    let file = base_name(&path).to_string();
    if interpreter(&file) {
        return ApiApp::default(); // TODO: tell a script apart by its command line on Windows too; until then not_allowed
    }
    let name = file.strip_suffix(".exe").unwrap_or(&file).to_string();
    ApiApp { plyground: plyground_program(&file), unsafe_place: unsafe_place(&path), id: path, name, ..Default::default() }
}

// ---- Android: AirLinkApi's provider ------------------------------------------------------------------------------

/// A virtual connection's id: this bit and the calling app's uid.
pub const VIRTUAL: u64 = 1 << 40;

/// A calling app's answers (by their request's id, as JSON) and events not yet asked for.
#[derive(Default)]
struct Virtual {
    answers: HashMap<String, String>,
    events: std::collections::VecDeque<String>,
    /// Its app's last call (an app that is there keeps asking for `events`).
    last: Option<std::time::Instant>,
}

/// An Android app's connection still there: it called within the last 45 s.
pub fn virtual_alive(connection: u64) -> bool {
    VIRTUALS.lock().unwrap().as_ref().and_then(|a| a.get(&connection)).and_then(|v| v.last).is_some_and(|t| t.elapsed().as_secs() < 45)
}

static VIRTUALS: Mutex<Option<HashMap<u64, Virtual>>> = Mutex::new(None);
static CHANGED: std::sync::Condvar = std::sync::Condvar::new();

fn virtual_reply(connection: u64, line: String) {
    let parsed: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
    let mut all = VIRTUALS.lock().unwrap();
    let v = all.get_or_insert_with(HashMap::new).entry(connection).or_default();
    match parsed.get("id") {
        Some(id) => {
            v.answers.insert(id.to_string(), line);
        }
        None => {
            v.events.push_back(line);
            while v.events.len() > 200 {
                v.events.pop_front();
            }
        }
    }
    CHANGED.notify_all();
}

/// A request of the app `uid` (AirLinkApi.nativeCall, a binder thread): its answer line, waited for up to
/// `timeout_ms` ("events": the events since the last ask, waited for up to params.wait_ms).
pub fn call(app: ApiApp, uid: u32, line: &str, timeout_ms: i32) -> String {
    use std::time::{Duration, Instant};
    let connection = VIRTUAL | uid as u64;
    let request: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
    let id = request.get("id").cloned().unwrap_or(serde_json::Value::Null).to_string();
    let timeout = Duration::from_millis(timeout_ms.max(0) as u64);
    let mut all = VIRTUALS.lock().unwrap();
    all.get_or_insert_with(HashMap::new).entry(connection).or_default().last = Some(Instant::now());
    if request["method"].as_str() == Some("events") {
        let wait = Duration::from_millis(request["params"]["wait_ms"].as_i64().unwrap_or(0).max(0) as u64).min(timeout);
        let until = Instant::now() + wait;
        loop {
            let v = all.get_or_insert_with(HashMap::new).entry(connection).or_default();
            if !v.events.is_empty() || Instant::now() >= until {
                let events: Vec<String> = v.events.drain(..).collect();
                return format!("{{\"id\":{id},\"result\":[{}]}}", events.join(","));
            }
            all = CHANGED.wait_timeout(all, until - Instant::now()).unwrap().0;
        }
    }
    all.get_or_insert_with(HashMap::new).entry(connection).or_default().answers.remove(&id);
    drop(all);
    let ops = core_link::ops();
    let _ = ops.send(OpResult::Api { connection, app: Some(app), line: String::new() });
    let _ = ops.send(OpResult::Api { connection, app: None, line: line.to_string() });
    let until = Instant::now() + timeout;
    let mut all = VIRTUALS.lock().unwrap();
    loop {
        if let Some(answer) = all.as_mut().and_then(|a| a.get_mut(&connection)).and_then(|v| v.answers.remove(&id)) {
            return answer;
        }
        let now = Instant::now();
        if now >= until {
            return format!("{{\"id\":{id},\"error\":{{\"code\":\"timeout\"}}}}");
        }
        all = CHANGED.wait_timeout(all, until - now).unwrap().0;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn interpreters() {
        assert!(super::interpreter("python3.14"));
        assert!(super::interpreter("pythonw.exe"));
        assert!(super::interpreter("node"));
        assert!(!super::interpreter("tini"));
        let cwd = std::path::Path::new("/home/x");
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(super::script_of(&a(&["python3", "-u", "/opt/app/main.py", "--x"]), cwd), "/opt/app/main.py");
        assert_eq!(super::script_of(&a(&["python3", "-c", "print(1)"]), cwd), "");
        assert_eq!(super::script_of(&a(&["python3", "-", "/run/x.sock"]), cwd), "");
        assert_eq!(super::script_of(&a(&["python3", "-m", "backup"]), cwd), "-m backup");
        assert_eq!(super::script_of(&a(&["python3"]), cwd), "");
        assert!(super::unsafe_place("/tmp/x/app"));
        assert!(super::unsafe_place("/home/x/Downloads/app"));
        assert!(!super::unsafe_place("/usr/bin/app"));
    }

    #[test]
    fn plyground_names() {
        assert!(super::plyground_program("raf"));
        assert!(super::plyground_program("Plyground-Tini.exe"));
        assert!(!super::plyground_program("rafx"));
        assert!(super::plyground_program("Sergi.exe"));
        assert!(super::plyground_program("Tını"));
        assert!(super::plyground_program("sergi-0711691057901d8b"));
        assert!(super::plyground_program("plyground-yeni"));
        assert!(!super::plyground_program("plyground-"));
        assert!(!super::plyground_program("firefox-0711691057901d8b"));
        assert!(!super::plyground_program("sergi-cli"));
        assert_eq!(super::base_name("/usr/bin/sergi"), "sergi");
    }
}
