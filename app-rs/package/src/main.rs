//! Konrul's release packaging (was app/packaging/windows/package.py and windows-installer.sh's Python):
//!   konrul-package windows-zip [BUILD] [OUT]   the portable zip from build-windows.sh's folder (default
//!                                               target/windows-dist, BUILD/Konrul-Windows.zip)
//!   konrul-package zip-add ZIP NAME FILE        FILE into ZIP as NAME, unless it has NAME already
//!   konrul-package unzip ZIP DIR                ZIP's files under DIR, each checked against its CRC
//!   konrul-package zip ZIP DIR NAME…            DIR's files and folders NAME… into ZIP (the Plasma widget)
//!   konrul-package licenses DIR                 the notices a release ships, into DIR/licenses: OpenH264's (its
//!                                               patent license) and KompozR's (Apache-2.0: LICENSE and NOTICE, from
//!                                               the KompozR Cargo builds against: the tag's checkout or a [patch]'s)
//!   konrul-package sha1 FILE                    FILE's SHA-1 in capitals (the installer finds the certificate by it)
//!
//! KompozR's Konrul needs nothing beside konrul.exe to draw: Direct3D 11 on the GPU, else WARP (VMs, Remote Desktop
//! sessions), its fonts inside the program; konrul.exe links only Windows' own DLLs (app-rs/build.rs).
//!
//! The zips are plain ones (deflated, UTF-8 names, no ZIP64: every file is well under 4 GB), written and read here
//! with flate2 and crc32fast.

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type Result<T> = std::result::Result<T, String>;

/// The repository's root (this crate is app-rs/package).
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap_or_else(|_| PathBuf::from("."))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("windows-zip") => windows_zip(args.get(1).map(PathBuf::from), args.get(2).map(PathBuf::from)),
        Some("zip-add") if args.len() == 4 => zip_add(Path::new(&args[1]), &args[2], Path::new(&args[3])),
        Some("unzip") if args.len() == 3 => unzip(Path::new(&args[1]), Path::new(&args[2])),
        Some("zip") if args.len() >= 4 => zip_dir(Path::new(&args[1]), Path::new(&args[2]), &args[3..]),
        Some("licenses") if args.len() == 2 => licenses(Path::new(&args[1])),
        Some("sha1") if args.len() == 2 => std::fs::read(&args[1])
            .map(|data| println!("{}", sha1_hex(&data)))
            .map_err(|e| format!("{}: {e}", args[1])),
        _ => Err("usage: konrul-package windows-zip [BUILD] [OUT] | zip-add ZIP NAME FILE | unzip ZIP DIR | \
                  zip ZIP DIR NAME… | licenses DIR | sha1 FILE"
            .into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("konrul-package: {e}");
            ExitCode::FAILURE
        }
    }
}

// ---- the Windows zip --------------------------------------------------------------------------------------------

fn windows_zip(build: Option<PathBuf>, out: Option<PathBuf>) -> Result<()> {
    let root = root();
    let build = build.unwrap_or_else(|| root.join("target/windows-dist"));
    for file in ["konrul.exe", "konrul_shell.dll", "airlink.exe"] {
        if !build.join(file).is_file() {
            return Err(format!("build konrul.exe, konrul_shell.dll and airlink.exe (the launcher) first: {}", build.display()));
        }
    }
    // (a release names it with its version: dist/Konrul-0.6.0-windows-x64.zip)
    let out = out.unwrap_or_else(|| build.join("Konrul-Windows.zip"));
    let windows = root.join("app/packaging/windows");
    let mut files: Vec<(String, PathBuf)> = vec![
        ("Konrul/konrul.exe".into(), build.join("konrul.exe")),
        // AirLink's updater (before 0.5.6) starts airlink.exe after unpacking: a launcher of konrul.exe.
        ("Konrul/airlink.exe".into(), build.join("airlink.exe")),
        // Windows 11's new right-click menu: the shell extension and its sparse package's manifest.
        ("Konrul/konrul_shell.dll".into(), build.join("konrul_shell.dll")),
        ("Konrul/shell/AppxManifest.xml".into(), windows.join("shell/AppxManifest.xml")),
        // Signed with Konrul's own certificate (CN=AirLink) by the release workflow; the installer asks to trust it.
        ("Konrul/shell/konrul-sign.cer".into(), windows.join("shell/konrul-sign.cer")),
    ];
    if build.join("konrul-shell.msix").is_file() {
        files.push(("Konrul/shell/konrul-shell.msix".into(), build.join("konrul-shell.msix")));
    }
    // (OpenH264's and KompozR's notices: build-windows.sh puts them there)
    for (name, path) in tree(&build.join("licenses"))? {
        files.push((format!("Konrul/licenses/{name}"), path));
    }
    files.push(("Konrul/LICENSE.txt".into(), root.join("LICENSE")));
    for name in ["diagnose.cmd", "install-package.cmd", "uninstall-package.cmd", "diagnose-package.cmd"] {
        files.push((format!("Konrul/{name}"), windows.join(name)));
    }
    // The packaged install (call audio needs package identity): manifest and logos.
    for (name, path) in tree(&windows.join("appx"))? {
        files.push((format!("Konrul/{name}"), path));
    }
    // (the test steps are a local document, not in the repository: only where they are)
    if root.join("docs/windows-test.md").is_file() {
        files.push(("Konrul/TEST.md".into(), root.join("docs/windows-test.md")));
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut zip = ZipWriter::default();
    for (name, path) in &files {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        zip.add(name, &data, modified(path), mode(path))?;
    }
    std::fs::write(&out, zip.finish()).map_err(|e| format!("{}: {e}", out.display()))?;
    // (read back whole, every file's CRC checked)
    read_zip(&std::fs::read(&out).map_err(|e| e.to_string())?)?.iter().try_for_each(|e| e.data().map(drop))?;
    println!("{}", out.display());
    Ok(())
}

/// The files under `dir` (none if it isn't there), as (their path from `dir` with `/`, their path), sorted.
fn tree(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_dir() {
                walk(base, &path, out)?;
            } else if path.is_file() {
                let name = path.strip_prefix(base).map_err(|e| e.to_string())?;
                let name = name.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
                out.push((name, path));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    out.sort();
    Ok(out)
}

/// A file's modification time as seconds since 1970 (none: 1980, zip's first day).
fn modified(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(315_532_800, |d| d.as_secs())
}

// ---- zip-add and unzip ------------------------------------------------------------------------------------------

fn zip_add(zip_path: &Path, name: &str, file: &Path) -> Result<()> {
    let bytes = std::fs::read(zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let entries = read_zip(&bytes)?;
    if entries.iter().any(|e| e.name == name) {
        return Ok(());
    }
    let mut zip = ZipWriter::default();
    for e in &entries {
        zip.add_raw(e)?;
    }
    let data = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    zip.add(name, &data, modified(file), mode(file))?;
    std::fs::write(zip_path, zip.finish()).map_err(|e| format!("{}: {e}", zip_path.display()))
}

fn unzip(zip_path: &Path, dir: &Path) -> Result<()> {
    let bytes = std::fs::read(zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    for e in read_zip(&bytes)? {
        if e.name.ends_with('/') {
            continue;
        }
        // (only names inside DIR: no absolute paths, no "..")
        let relative = Path::new(&e.name);
        if e.name.starts_with('/') || relative.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(format!("unsafe name in the zip: {}", e.name));
        }
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&path, e.data()?).map_err(|e| format!("{}: {e}", path.display()))?;
        // (a Unix mode where the zip has one: a script stays executable)
        if e.made_by >> 8 == 3 && e.external >> 16 & 0o777 != 0 {
            use std::os::unix::fs::PermissionsExt;
            let permissions = std::fs::Permissions::from_mode(e.external >> 16 & 0o777);
            std::fs::set_permissions(&path, permissions).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(())
}

fn zip_dir(zip_path: &Path, dir: &Path, names: &[String]) -> Result<()> {
    let mut zip = ZipWriter::default();
    for name in names {
        let path = dir.join(name);
        let files = if path.is_dir() {
            tree(&path)?.into_iter().map(|(inner, p)| (format!("{name}/{inner}"), p)).collect()
        } else {
            vec![(name.clone(), path)]
        };
        for (name, path) in files {
            let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            zip.add(&name, &data, modified(&path), mode(&path))?;
        }
    }
    std::fs::write(zip_path, zip.finish()).map_err(|e| format!("{}: {e}", zip_path.display()))
}

// ---- the notices ------------------------------------------------------------------------------------------------

fn licenses(dir: &Path) -> Result<()> {
    let root = root();
    let out = dir.join("licenses");
    std::fs::create_dir_all(out.join("KompozR")).map_err(|e| format!("{}: {e}", out.display()))?;
    copy(&root.join("app/packaging/licenses/OpenH264.txt"), &out.join("OpenH264.txt"))?;
    // (the icons: coolicons' bulk-round, app-rs/src/icons.kr)
    copy(&root.join("app/packaging/licenses/coolicons.txt"), &out.join("coolicons.txt"))?;
    // (cargo metadata: offline where the crates are here, else fetching them)
    let metadata = |offline: bool| {
        let mut cargo = std::process::Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        cargo.current_dir(&root).args(["metadata", "--format-version", "1", "--locked"]);
        if offline {
            cargo.arg("--offline");
        }
        cargo.stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success()).map(|o| o.stdout)
    };
    let json = metadata(true).or_else(|| metadata(false)).ok_or("cargo metadata failed")?;
    let json: serde_json::Value = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
    let manifest = json["packages"]
        .as_array()
        .and_then(|p| p.iter().find(|p| p["name"] == "kompoz"))
        .and_then(|p| p["manifest_path"].as_str())
        .ok_or("no kompoz among Cargo's packages")?;
    // (crates/core/kompoz/Cargo.toml: the repository three folders up)
    let kompozr = Path::new(manifest).ancestors().nth(4).ok_or("kompoz's manifest isn't in a repository")?;
    for file in ["LICENSE", "NOTICE"] {
        copy(&kompozr.join(file), &out.join("KompozR").join(file))?;
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    std::fs::copy(from, to).map(drop).map_err(|e| format!("{}: {e}", from.display()))
}

/// SHA-1 (FIPS 180-4), in capital hex: only a certificate's thumbprint, nothing secret.
fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5A82_7999),
                20..40 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(wi);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().map(|x| format!("{x:08X}")).collect()
}

// ---- the zip format ---------------------------------------------------------------------------------------------

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;
/// General purpose flag bit 11: the name is UTF-8.
const UTF8: u16 = 1 << 11;

/// An entry as stored: its compressed bytes and what describes them.
struct Entry {
    name: String,
    method: u16,
    time: u16,
    date: u16,
    crc: u32,
    size: u32,
    /// "Version made by" and the external attributes: 3 (Unix) with the file's mode in the high 16 bits, as Python's
    /// zipfile and Info-ZIP write it (a script stays executable unpacked: the Plasma widget's launch.sh).
    made_by: u16,
    external: u32,
    raw: Vec<u8>,
}

impl Entry {
    /// Its bytes, checked against its size and CRC.
    fn data(&self) -> Result<Vec<u8>> {
        let data = match self.method {
            STORED => self.raw.clone(),
            DEFLATED => {
                let mut out = Vec::with_capacity(self.size as usize);
                DeflateDecoder::new(&self.raw[..]).read_to_end(&mut out).map_err(|e| format!("{}: {e}", self.name))?;
                out
            }
            m => return Err(format!("{}: compression method {m} isn't read here", self.name)),
        };
        if data.len() != self.size as usize || crc32fast::hash(&data) != self.crc {
            return Err(format!("corrupt entry: {}", self.name));
        }
        Ok(data)
    }
}

/// `secs` since 1970 moved by this machine's offset from UTC then (zip's times are local, as Python's zipfile and
/// Windows read them).
fn local(secs: u64) -> u64 {
    let t = secs as libc::time_t;
    // SAFETY: localtime_r fills the struct given; a zeroed tm is a valid one.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return secs;
    }
    (secs as i64 + tm.tm_gmtoff).max(0) as u64
}

/// A file's Unix mode (a regular file's type bits included), 0o100644 where it can't be read.
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).map_or(0o100_644, |m| m.permissions().mode())
}

/// MS-DOS's time and date of `secs` since 1970 (as they are, no time zone; zip's range starts in 1980).
fn dos_time(secs: u64) -> (u16, u16) {
    let secs = secs.max(315_532_800);
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let time = (((rest / 3600) << 11) | ((rest % 3600 / 60) << 5) | ((rest % 60) / 2)) as u16;
    // (days since 1970 to a civil date: Howard Hinnant's algorithm)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let date = (((year - 1980).clamp(0, 127) as u16) << 9) | ((month as u16) << 5) | day as u16;
    (time, date)
}

#[derive(Default)]
struct ZipWriter {
    out: Vec<u8>,
    central: Vec<u8>,
    count: u16,
}

fn u16le(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn u32le(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

impl ZipWriter {
    /// A file, deflated (stored where that is no smaller).
    fn add(&mut self, name: &str, data: &[u8], modified: u64, mode: u32) -> Result<()> {
        let size = u32::try_from(data.len()).map_err(|_| format!("{name}: over 4 GB"))?;
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(6));
        encoder.write_all(data).map_err(|e| e.to_string())?;
        let deflated = encoder.finish().map_err(|e| e.to_string())?;
        let (method, raw) = if deflated.len() < data.len() { (DEFLATED, deflated) } else { (STORED, data.to_vec()) };
        let (time, date) = dos_time(local(modified));
        let crc = crc32fast::hash(data);
        self.add_raw(&Entry { name: name.into(), method, time, date, crc, size, made_by: 3 << 8 | 20, external: mode << 16, raw })
    }

    /// An entry as it is (another zip's).
    fn add_raw(&mut self, e: &Entry) -> Result<()> {
        let offset = u32::try_from(self.out.len()).map_err(|_| "the zip would be over 4 GB".to_string())?;
        let compressed = u32::try_from(e.raw.len()).map_err(|_| format!("{}: over 4 GB", e.name))?;
        self.count = self.count.checked_add(1).ok_or("too many files for a zip without ZIP64")?;
        let name = e.name.as_bytes();
        // (the local header)
        let o = &mut self.out;
        u32le(o, LOCAL);
        u16le(o, 20);
        u16le(o, UTF8);
        u16le(o, e.method);
        u16le(o, e.time);
        u16le(o, e.date);
        u32le(o, e.crc);
        u32le(o, compressed);
        u32le(o, e.size);
        u16le(o, name.len() as u16);
        u16le(o, 0);
        o.extend_from_slice(name);
        o.extend_from_slice(&e.raw);
        // (the central directory's)
        let c = &mut self.central;
        u32le(c, CENTRAL);
        u16le(c, e.made_by);
        u16le(c, 20);
        u16le(c, UTF8);
        u16le(c, e.method);
        u16le(c, e.time);
        u16le(c, e.date);
        u32le(c, e.crc);
        u32le(c, compressed);
        u32le(c, e.size);
        u16le(c, name.len() as u16);
        u16le(c, 0); // (extra)
        u16le(c, 0); // (comment)
        u16le(c, 0); // (disk)
        u16le(c, 0); // (internal attributes)
        u32le(c, e.external);
        u32le(c, offset);
        c.extend_from_slice(name);
        Ok(())
    }

    fn finish(mut self) -> Vec<u8> {
        let offset = self.out.len() as u32;
        let size = self.central.len() as u32;
        self.out.append(&mut self.central);
        let o = &mut self.out;
        u32le(o, END);
        u16le(o, 0);
        u16le(o, 0);
        u16le(o, self.count);
        u16le(o, self.count);
        u32le(o, size);
        u32le(o, offset);
        u16le(o, 0);
        self.out
    }
}

fn le16(b: &[u8], at: usize) -> Result<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| "truncated zip".to_string())
}

fn le32(b: &[u8], at: usize) -> Result<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| "truncated zip".to_string())
}

/// A zip's entries (by its central directory).
fn read_zip(b: &[u8]) -> Result<Vec<Entry>> {
    // (the end record: the last 22 bytes, or before a comment of up to 64 KB)
    let lowest = b.len().saturating_sub(22 + 65_535);
    let end = (lowest..=b.len().saturating_sub(22)).rev().find(|&i| le32(b, i).ok() == Some(END)).ok_or("not a zip")?;
    let count = le16(b, end + 10)? as usize;
    let mut at = le32(b, end + 16)? as usize;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if le32(b, at)? != CENTRAL {
            return Err("bad central directory".into());
        }
        let made_by = le16(b, at + 4)?;
        let flags = le16(b, at + 8)?;
        let method = le16(b, at + 10)?;
        let (time, date) = (le16(b, at + 12)?, le16(b, at + 14)?);
        let crc = le32(b, at + 16)?;
        let compressed = le32(b, at + 20)? as usize;
        let size = le32(b, at + 24)?;
        let (name_len, extra_len, comment_len) = (le16(b, at + 28)? as usize, le16(b, at + 30)? as usize, le16(b, at + 32)? as usize);
        let external = le32(b, at + 38)?;
        let local = le32(b, at + 42)? as usize;
        let name_bytes = b.get(at + 46..at + 46 + name_len).ok_or("truncated zip")?;
        let name = if flags & UTF8 != 0 { String::from_utf8_lossy(name_bytes).into_owned() } else { name_bytes.iter().map(|&c| c as char).collect() };
        at += 46 + name_len + extra_len + comment_len;
        if le32(b, local)? != LOCAL {
            return Err(format!("{name}: bad local header"));
        }
        let start = local + 30 + le16(b, local + 26)? as usize + le16(b, local + 28)? as usize;
        let raw = b.get(start..start + compressed).ok_or("truncated zip")?.to_vec();
        entries.push(Entry { name, method, time, date, crc, size, made_by, external, raw });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_and_read_back() {
        let mut zip = ZipWriter::default();
        zip.add("Konrul/a.txt", b"hello hello hello hello", 1_766_620_800, 0o100_755).unwrap();
        zip.add("Konrul/şu.bin", &[1, 2, 3], 0, 0o100_644).unwrap();
        let bytes = zip.finish();
        let entries = read_zip(&bytes).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].data().unwrap(), b"hello hello hello hello");
        assert_eq!(entries[0].external >> 16, 0o100_755);
        assert_eq!(entries[1].name, "Konrul/şu.bin");
        assert_eq!(entries[1].method, STORED);
        assert_eq!(entries[1].data().unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn sha1() {
        assert_eq!(sha1_hex(b"abc"), "A9993E364706816ABA3E25717850C26C9CD0D89D");
        assert_eq!(sha1_hex(b""), "DA39A3EE5E6B4B0D3255BFEF95601890AFD80709");
        assert_eq!(sha1_hex(&[b'a'; 1000]), "291E9A6C66994949B57BA5E650361E98FC36B1BA");
    }

    #[test]
    fn dos_dates() {
        // 2025-12-25 00:00:00 UTC
        let (time, date) = dos_time(1_766_620_800);
        assert_eq!(time, 0);
        assert_eq!(date, ((2025 - 1980) << 9) | (12 << 5) | 25);
        assert_eq!(dos_time(0).1, (1 << 5) | 1); // (1980-01-01)
    }
}
