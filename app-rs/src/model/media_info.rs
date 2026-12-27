//! What a computer's media files say about themselves (the C++ app's media_info.cpp), for its music and gallery as
//! paired devices and plyGround's apps see them: a song's tags, length and cover; a picture's size.
//! MP3 (ID3v2/v1), FLAC, Ogg Vorbis/Opus, MP4/M4A and WAV; pictures JPEG, PNG, GIF, WebP and BMP, from their headers.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Default, Debug, PartialEq)]
pub struct AudioTags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track: i64,
    pub duration_ms: i64,
    /// Hz; 0 when not known
    pub sample_rate: i64,
    /// a lossless file's (FLAC, WAV, ALAC); 0 otherwise
    pub bits_per_sample: i64,
    /// bits a second (a lossy file's own, else its size over its length); 0 when not known
    pub bitrate: i64,
}

fn read_at(f: &mut File, at: i64, n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    if at < 0 || f.seek(SeekFrom::Start(at as u64)).is_err() {
        return out;
    }
    let _ = f.take(n as u64).read_to_end(&mut out);
    out
}

fn be32(p: &[u8]) -> u32 {
    u32::from_be_bytes([p[0], p[1], p[2], p[3]])
}
fn be24(p: &[u8]) -> u32 {
    (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32
}
fn be16(p: &[u8]) -> u32 {
    (p[0] as u32) << 8 | p[1] as u32
}
fn le32(p: &[u8]) -> u32 {
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}
fn le16(p: &[u8]) -> u32 {
    (p[1] as u32) << 8 | p[0] as u32
}
fn be64(p: &[u8]) -> u64 {
    (be32(p) as u64) << 32 | be32(&p[4..]) as u64
}
fn le64(p: &[u8]) -> u64 {
    (le32(&p[4..]) as u64) << 32 | le32(p) as u64
}
fn syncsafe(p: &[u8]) -> u32 {
    (p[0] as u32 & 0x7f) << 21 | (p[1] as u32 & 0x7f) << 14 | (p[2] as u32 & 0x7f) << 7 | (p[3] as u32 & 0x7f)
}

fn latin1(p: &[u8]) -> String {
    p.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect()
}

fn utf16(p: &[u8], big: bool) -> String {
    let units: Vec<u16> = p
        .chunks_exact(2)
        .map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn trimmed(s: &str) -> String {
    s.trim_end_matches([' ', '\0']).trim_start_matches(' ').to_string()
}

/// An ID3v2 text: its encoding byte, then the text.
fn id3_text(p: &[u8]) -> String {
    let Some((&enc, p)) = p.split_first() else { return String::new() };
    match enc {
        0 => trimmed(&latin1(p)),
        3 => trimmed(&String::from_utf8_lossy(&p[..p.iter().position(|&c| c == 0).unwrap_or(p.len())])),
        1 if p.len() >= 2 => trimmed(&utf16(&p[2..], p[0] == 0xfe && p[1] == 0xff)),
        2 => trimmed(&utf16(p, true)),
        _ => String::new(),
    }
}

fn track_of(s: &str) -> i64 {
    s.trim().chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)
}

/// ID3v2's tags (and APIC/PIC cover); the tag's whole size (header included), 0 if none.
fn read_id3v2(d: &[u8], out: &mut AudioTags, mut cover: Option<&mut Vec<u8>>) -> usize {
    if d.len() < 10 || &d[..3] != b"ID3" {
        return 0;
    }
    let major = d[3];
    let footer = d[5] & 0x10 != 0;
    let total = 10 + syncsafe(&d[6..]) as usize + if footer { 10 } else { 0 };
    let end = d.len().min(10 + syncsafe(&d[6..]) as usize);
    let mut pos = 10;
    if d[5] & 0x40 != 0 && major >= 3 && pos + 4 <= end {
        // (an extended header)
        pos += if major == 4 { syncsafe(&d[pos..]) as usize } else { be32(&d[pos..]) as usize + 4 };
    }
    let small = major == 2;
    let head = if small { 6 } else { 10 };
    while pos + head <= end {
        if d[pos] == 0 {
            break; // (padding)
        }
        let id = &d[pos..pos + if small { 3 } else { 4 }];
        let size = if small {
            be24(&d[pos + 3..])
        } else if major == 4 {
            syncsafe(&d[pos + 4..])
        } else {
            be32(&d[pos + 4..])
        } as usize;
        let body = pos + head;
        if size == 0 || body + size > end {
            break;
        }
        let p = &d[body..body + size];
        match id {
            b"TIT2" | b"TT2" => out.title = id3_text(p),
            b"TPE1" | b"TP1" => out.artist = id3_text(p),
            b"TALB" | b"TAL" => out.album = id3_text(p),
            b"TRCK" | b"TRK" => out.track = track_of(&id3_text(p)),
            b"TLEN" if out.duration_ms == 0 => out.duration_ms = id3_text(p).trim().parse().unwrap_or(0),
            b"APIC" | b"PIC" if size > 4 => {
                if let Some(c) = cover.as_deref_mut().filter(|c| c.is_empty()) {
                    let enc = p[0];
                    let mut i = 1;
                    if id == b"PIC" {
                        i += 3; // (a 3-letter format)
                    } else {
                        while i < size && p[i] != 0 {
                            i += 1; // (the MIME type)
                        }
                        i += 1; // (its end mark)
                    }
                    i += 1; // (the picture's kind)
                    let wide = enc == 1 || enc == 2;
                    while i < size {
                        // (the description, to its end mark)
                        if wide {
                            if i + 1 < size && p[i] == 0 && p[i + 1] == 0 {
                                i += 2;
                                break;
                            }
                            i += 2;
                        } else {
                            i += 1;
                            if p[i - 1] == 0 {
                                break;
                            }
                        }
                    }
                    if i < size {
                        *c = p[i..].to_vec();
                    }
                }
            }
            _ => {}
        }
        pos = body + size;
    }
    total
}

/// MPEG audio's length, from the first frame after the tag (Xing/Info/VBRI, else its bitrate), and its sample rate.
fn mp3_duration(f: &mut File, start: i64, file_size: i64) -> (i64, i64) {
    const RATES1: [[i64; 15]; 3] = [
        [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
        [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
        [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
    ];
    const RATES2: [[i64; 15]; 3] = [
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
    ];
    const FREQS: [i64; 3] = [44100, 48000, 32000];
    let d = read_at(f, start, 64 * 1024);
    let mut i = 0;
    while i + 4 < d.len() {
        if d[i] != 0xff || d[i + 1] & 0xe0 != 0xe0 {
            i += 1;
            continue;
        }
        let version = (d[i + 1] >> 3 & 3) as usize; // 0: 2.5, 2: 2, 3: 1
        let layer = (d[i + 1] >> 1 & 3) as usize; // 1: III, 2: II, 3: I
        let (rate_idx, freq_idx) = ((d[i + 2] >> 4) as usize, (d[i + 2] >> 2 & 3) as usize);
        if version == 1 || layer == 0 || rate_idx == 0 || rate_idx == 15 || freq_idx == 3 {
            i += 1;
            continue;
        }
        let mpeg1 = version == 3;
        let kbps = if mpeg1 { RATES1 } else { RATES2 }[layer - 1][rate_idx];
        let freq = FREQS[freq_idx] >> if mpeg1 { 0 } else if version == 2 { 1 } else { 2 };
        let samples: i64 = if layer == 3 { 384 } else if layer == 2 || mpeg1 { 1152 } else { 576 };
        let mono = d[i + 3] >> 6 == 3;
        let side = if mpeg1 { if mono { 17 } else { 32 } } else if mono { 9 } else { 17 };
        let x = i + 4 + side;
        if x + 12 <= d.len() && (&d[x..x + 4] == b"Xing" || &d[x..x + 4] == b"Info") && be32(&d[x + 4..]) & 1 != 0 {
            return (be32(&d[x + 8..]) as i64 * samples * 1000 / freq, freq);
        }
        let v = i + 4 + 32;
        if v + 18 <= d.len() && &d[v..v + 4] == b"VBRI" {
            return (be32(&d[v + 14..]) as i64 * samples * 1000 / freq, freq);
        }
        return (if kbps > 0 { (file_size - start - i as i64) * 8 / kbps } else { 0 }, freq);
    }
    (0, 0)
}

fn read_mp3(f: &mut File, file_size: i64, out: &mut AudioTags, cover: Option<&mut Vec<u8>>) -> bool {
    let head = read_at(f, 0, 10);
    let mut tag_size = 0;
    if head.len() == 10 && &head[..3] == b"ID3" {
        let want = (10 + syncsafe(&head[6..]) as usize).min(if cover.is_some() { 16 << 20 } else { 1 << 20 });
        tag_size = read_id3v2(&read_at(f, 0, want), out, cover);
    }
    if out.title.is_empty() && file_size >= 128 {
        let v1 = read_at(f, file_size - 128, 128);
        if v1.len() == 128 && &v1[..3] == b"TAG" {
            out.title = trimmed(&latin1(&v1[3..33]));
            if out.artist.is_empty() {
                out.artist = trimmed(&latin1(&v1[33..63]));
            }
            if out.album.is_empty() {
                out.album = trimmed(&latin1(&v1[63..93]));
            }
            if out.track == 0 && v1[125] == 0 && v1[126] != 0 {
                out.track = v1[126] as i64;
            }
        }
    }
    let (duration, rate) = mp3_duration(f, tag_size as i64, file_size);
    if out.duration_ms == 0 {
        out.duration_ms = duration;
    }
    out.sample_rate = rate;
    if duration > 0 {
        out.bitrate = (file_size - tag_size as i64) * 8 * 1000 / duration; // (a VBR file's average too)
    }
    true
}

/// Vorbis comments (FLAC's and Ogg's): little-endian lengths, "KEY=value".
fn vorbis_comments(p: &[u8], out: &mut AudioTags) {
    if p.len() < 8 {
        return;
    }
    let mut pos = 4 + le32(p) as usize;
    if pos + 4 > p.len() {
        return;
    }
    let count = le32(&p[pos..]);
    pos += 4;
    for _ in 0..count {
        if pos + 4 > p.len() {
            break;
        }
        let len = le32(&p[pos..]) as usize;
        pos += 4;
        if pos + len > p.len() {
            break;
        }
        let entry = String::from_utf8_lossy(&p[pos..pos + len]).to_string();
        pos += len;
        let Some((key, value)) = entry.split_once('=') else { continue };
        match key.to_ascii_uppercase().as_str() {
            "TITLE" if out.title.is_empty() => out.title = value.into(),
            "ARTIST" if out.artist.is_empty() => out.artist = value.into(),
            "ALBUM" if out.album.is_empty() => out.album = value.into(),
            "TRACKNUMBER" if out.track == 0 => out.track = track_of(value),
            _ => {}
        }
    }
}

fn read_flac(f: &mut File, out: &mut AudioTags, mut cover: Option<&mut Vec<u8>>) -> bool {
    let mut pos = 4i64;
    for _ in 0..64 {
        let h = read_at(f, pos, 4);
        if h.len() < 4 {
            break;
        }
        let last = h[0] & 0x80 != 0;
        let kind = h[0] & 0x7f;
        let len = be24(&h[1..]) as usize;
        pos += 4;
        if kind == 0 && len >= 18 {
            let s = read_at(f, pos, 18);
            if s.len() == 18 {
                let rate = (s[10] as u64) << 12 | (s[11] as u64) << 4 | (s[12] >> 4) as u64;
                let samples = ((s[13] & 0x0f) as u64) << 32 | be32(&s[14..]) as u64;
                if rate > 0 {
                    out.duration_ms = (samples * 1000 / rate) as i64;
                }
                out.sample_rate = rate as i64;
                out.bits_per_sample = (((s[12] & 1) << 4 | s[13] >> 4) + 1) as i64;
            }
        } else if kind == 4 && len < (4 << 20) {
            vorbis_comments(&read_at(f, pos, len), out);
        } else if kind == 6 && len < (16 << 20) {
            if let Some(c) = cover.as_deref_mut().filter(|c| c.is_empty()) {
                let p = read_at(f, pos, len);
                let mut i = 4;
                if i + 4 > p.len() {
                    break;
                }
                i += 4 + be32(&p[i..]) as usize; // (MIME type)
                if i + 4 > p.len() {
                    break;
                }
                i += 4 + be32(&p[i..]) as usize; // (description)
                i += 16; // (width, height, depth, colors)
                if i + 4 > p.len() {
                    break;
                }
                let n = be32(&p[i..]) as usize;
                i += 4;
                if i + n <= p.len() {
                    *c = p[i..i + n].to_vec();
                }
            }
        }
        pos += len as i64;
        if last {
            break;
        }
    }
    true
}

fn find(data: &[u8], mark: &[u8]) -> Option<usize> {
    data.windows(mark.len()).position(|w| w == mark)
}

fn read_ogg(f: &mut File, file_size: i64, out: &mut AudioTags) -> bool {
    // The first pages' payloads, one after another (the comment packet starts right after the id one).
    let raw = read_at(f, 0, 256 * 1024);
    let mut data = Vec::new();
    let mut pos = 0;
    while pos + 27 <= raw.len() && &raw[pos..pos + 4] == b"OggS" {
        let segments = raw[pos + 26] as usize;
        if pos + 27 + segments > raw.len() {
            break;
        }
        let mut len: usize = raw[pos + 27..pos + 27 + segments].iter().map(|&s| s as usize).sum();
        let body = pos + 27 + segments;
        if body + len > raw.len() {
            len = raw.len() - body;
        }
        data.extend_from_slice(&raw[body..body + len]);
        pos = body + len;
    }
    let (mut rate, mut skip) = (0i64, 0i64);
    if let Some(at) = find(&data, b"\x01vorbis").filter(|at| at + 16 <= data.len()) {
        rate = le32(&data[at + 12..]) as i64;
        out.sample_rate = rate;
        if at + 24 <= data.len() {
            out.bitrate = (le32(&data[at + 20..]) as i32).max(0) as i64; // (its nominal one)
        }
    }
    if let Some(at) = find(&data, b"OpusHead").filter(|at| at + 12 <= data.len()) {
        rate = 48000;
        skip = le16(&data[at + 10..]) as i64;
        let input = if at + 16 <= data.len() { le32(&data[at + 12..]) as i64 } else { 0 };
        out.sample_rate = if input > 0 { input } else { 48000 }; // (the rate it was made from)
    }
    if let Some(at) = find(&data, b"\x03vorbis") {
        vorbis_comments(&data[at + 7..], out);
    } else if let Some(at) = find(&data, b"OpusTags") {
        vorbis_comments(&data[at + 8..], out);
    }
    if rate > 0 {
        // (the last page's granule position: the samples so far)
        let from = (file_size - 65536).max(0);
        let tail = read_at(f, from, (file_size - from) as usize);
        if tail.len() >= 14 {
            for i in (0..=tail.len() - 14).rev() {
                if &tail[i..i + 4] == b"OggS" {
                    let granule = le64(&tail[i + 6..]) as i64;
                    if granule > skip {
                        out.duration_ms = (granule - skip) * 1000 / rate;
                    }
                    break;
                }
            }
        }
    }
    true
}

/// MP4/M4A: moov's mvhd (length) and udta/meta/ilst (tags, cover).
fn mp4_atoms(p: &[u8], out: &mut AudioTags, cover: &mut Option<&mut Vec<u8>>, depth: u32) {
    let n = p.len();
    let mut pos = 0;
    while pos + 8 <= n && depth < 8 {
        let mut size = be32(&p[pos..]) as u64;
        let mut head = 8;
        if size == 1 && pos + 16 <= n {
            size = be64(&p[pos + 8..]);
            head = 16;
        } else if size == 0 {
            size = (n - pos) as u64;
        }
        if size < head as u64 || pos as u64 + size > n as u64 {
            break;
        }
        let size = size as usize;
        let kind = &p[pos + 4..pos + 8];
        let body = &p[pos + head..pos + size];
        let len = body.len();
        match kind {
            b"moov" | b"udta" | b"ilst" | b"trak" | b"mdia" | b"minf" | b"stbl" => mp4_atoms(body, out, cover, depth + 1),
            // (the sound's first entry: its rate; ALAC's own box: its bits and a rate past 16 bits)
            b"stsd" if len >= 8 + 36 && out.sample_rate == 0 => {
                let entry = &body[8..];
                let fmt = &entry[4..8];
                if fmt == b"mp4a" || fmt == b"alac" || fmt == b"fLaC" || fmt == b"Opus" {
                    out.sample_rate = (be32(&entry[32..]) >> 16) as i64;
                    if fmt == b"alac" && entry.len() >= 36 + 8 + 28 && &entry[40..44] == b"alac" {
                        let a = &entry[44..];
                        out.bits_per_sample = a[9] as i64;
                        out.sample_rate = be32(&a[24..]) as i64;
                    }
                }
            }
            b"meta" if len > 4 => mp4_atoms(&body[4..], out, cover, depth + 1),
            b"mvhd" if len >= 20 => {
                if body[0] == 1 && len >= 32 {
                    let scale = be32(&body[20..]) as u64;
                    if scale > 0 {
                        out.duration_ms = (be64(&body[24..]) * 1000 / scale) as i64;
                    }
                } else {
                    let scale = be32(&body[12..]) as u64;
                    if scale > 0 {
                        out.duration_ms = (be32(&body[16..]) as u64 * 1000 / scale) as i64;
                    }
                }
            }
            _ if len >= 16 && &body[4..8] == b"data" => {
                let data_len = (be32(body) as usize).min(len);
                if data_len >= 16 {
                    let v = &body[16..data_len];
                    let text = || String::from_utf8_lossy(v).to_string();
                    match kind {
                        b"\xa9nam" => out.title = text(),
                        b"\xa9ART" => out.artist = text(),
                        b"aART" if out.artist.is_empty() => out.artist = text(),
                        b"\xa9alb" => out.album = text(),
                        b"trkn" if v.len() >= 4 => out.track = be16(&v[2..]) as i64,
                        b"covr" => {
                            if let Some(c) = cover.as_deref_mut().filter(|c| c.is_empty()) {
                                *c = v.to_vec();
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        pos += size;
    }
}

fn read_mp4(f: &mut File, file_size: i64, out: &mut AudioTags, mut cover: Option<&mut Vec<u8>>) -> bool {
    let mut pos = 0i64;
    while pos + 8 <= file_size {
        let h = read_at(f, pos, 16);
        if h.len() < 8 {
            return false;
        }
        let mut size = be32(&h) as u64;
        if size == 1 && h.len() == 16 {
            size = be64(&h[8..]);
        } else if size == 0 {
            size = (file_size - pos) as u64;
        }
        if size < 8 {
            return false;
        }
        if &h[4..8] == b"moov" {
            if size > 64 << 20 {
                return false;
            }
            let moov = read_at(f, pos, size as usize);
            mp4_atoms(&moov, out, &mut cover, 0);
            return true;
        }
        pos += size as i64;
    }
    false
}

/// An MP4 or QuickTime video's length in milliseconds (its moov's mvhd), 0 when it can't be told (another
/// container, or a moov past 64 MiB).
pub fn video_duration_ms(path: &Path) -> i64 {
    let Ok(mut f) = File::open(path) else { return 0 };
    let size = f.metadata().map(|m| m.len() as i64).unwrap_or(0);
    let head = read_at(&mut f, 0, 12);
    if head.len() < 12 || &head[4..8] != b"ftyp" {
        return 0;
    }
    let mut out = AudioTags::default();
    if read_mp4(&mut f, size, &mut out, None) { out.duration_ms.max(0) } else { 0 }
}

/// By its name's extension: mp3, flac, ogg, opus, m4a, aac, wav, wma, …
pub fn is_audio(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "mp3" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wav" | "wma" | "alac" | "aiff" | "aif" | "ape" | "wv")
}

/// A song's tags (and, if `cover` is given, its embedded picture's bytes); None if it isn't one it can read.
/// A tag it lacks stays empty.
pub fn read_audio(path: &Path, mut cover: Option<&mut Vec<u8>>) -> Option<AudioTags> {
    let mut f = File::open(path).ok()?;
    let size = f.metadata().ok()?.len() as i64;
    if size < 16 {
        return None;
    }
    let head = read_at(&mut f, 0, 12);
    if head.len() < 12 {
        return None;
    }
    let mut out = AudioTags::default();
    let ok = if &head[..4] == b"fLaC" {
        read_flac(&mut f, &mut out, cover.as_deref_mut())
    } else if &head[..4] == b"OggS" {
        read_ogg(&mut f, size, &mut out)
    } else if &head[4..8] == b"ftyp" {
        read_mp4(&mut f, size, &mut out, cover.as_deref_mut())
    } else if &head[..3] == b"ID3" || (head[0] == 0xff && head[1] & 0xe0 == 0xe0) {
        read_mp3(&mut f, size, &mut out, cover.as_deref_mut())
    } else if &head[..4] == b"RIFF" && &head[8..12] == b"WAVE" {
        let d = read_at(&mut f, 12, 4096); // (fmt's byte rate; data's size)
        let (mut byte_rate, mut i) = (0i64, 0);
        while i + 8 <= d.len() {
            let len = le32(&d[i + 4..]) as usize;
            if &d[i..i + 4] == b"fmt " && i + 24 <= d.len() {
                out.sample_rate = le32(&d[i + 12..]) as i64;
                byte_rate = le32(&d[i + 16..]) as i64;
                out.bits_per_sample = le16(&d[i + 22..]) as i64;
                out.bitrate = byte_rate * 8;
            }
            if &d[i..i + 4] == b"data" {
                if byte_rate > 0 {
                    out.duration_ms = len as i64 * 1000 / byte_rate;
                }
                break;
            }
            i += 8 + len + (len & 1);
        }
        true
    } else {
        is_audio(&path.file_name().unwrap_or_default().to_string_lossy())
    };
    for s in [&mut out.title, &mut out.artist, &mut out.album] {
        *s = trimmed(s);
    }
    if out.bitrate == 0 && out.duration_ms > 0 {
        out.bitrate = size * 8 * 1000 / out.duration_ms;
    }
    ok.then_some(out)
}

/// A picture's stored width and height (JPEG, PNG, GIF, WebP, BMP), from its header only.
pub fn image_size(path: &Path) -> Option<(u32, u32)> {
    let mut f = File::open(path).ok()?;
    let d = read_at(&mut f, 0, 32);
    if d.len() < 26 {
        return None;
    }
    let (mut w, mut h) = (0u32, 0u32);
    if &d[..4] == b"\x89PNG" {
        (w, h) = (be32(&d[16..]), be32(&d[20..]));
    } else if &d[..4] == b"GIF8" {
        (w, h) = (le16(&d[6..]), le16(&d[8..]));
    } else if &d[..2] == b"BM" {
        (w, h) = (le32(&d[18..]), (le32(&d[22..]) as i32).unsigned_abs());
    } else if &d[..4] == b"RIFF" && &d[8..12] == b"WEBP" {
        if d.len() < 30 {
            return None;
        }
        match &d[12..16] {
            b"VP8 " => (w, h) = (le16(&d[26..]) & 0x3fff, le16(&d[28..]) & 0x3fff),
            b"VP8L" => {
                w = 1 + (d[21] as u32 | (d[22] as u32 & 0x3f) << 8);
                h = 1 + ((d[22] >> 6) as u32 | (d[23] as u32) << 2 | (d[24] as u32 & 0x0f) << 10);
            }
            b"VP8X" => {
                w = 1 + (d[24] as u32 | (d[25] as u32) << 8 | (d[26] as u32) << 16);
                h = 1 + (d[27] as u32 | (d[28] as u32) << 8 | (d[29] as u32) << 16);
            }
            _ => {}
        }
    } else if d[0] == 0xff && d[1] == 0xd8 {
        let mut pos = 2i64;
        for _ in 0..512 {
            let m = read_at(&mut f, pos, 9);
            if m.len() < 4 || m[0] != 0xff {
                return None;
            }
            let t = m[1];
            if t == 0xff {
                pos += 1; // (fill)
                continue;
            }
            if t == 0xd8 || (0xd0..=0xd7).contains(&t) || t == 0x01 {
                pos += 2;
                continue;
            }
            if (0xc0..=0xcf).contains(&t) && t != 0xc4 && t != 0xc8 && t != 0xcc {
                if m.len() < 9 {
                    return None;
                }
                (h, w) = (be16(&m[5..]), be16(&m[7..]));
                break;
            }
            if t == 0xd9 || t == 0xda {
                return None;
            }
            pos += 2 + be16(&m[2..]) as i64;
        }
    }
    (w > 0 && h > 0).then_some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(id: &[u8], text: &[u8]) -> Vec<u8> {
        let mut f = id.to_vec();
        f.extend_from_slice(&((text.len() + 1) as u32).to_be_bytes());
        f.extend_from_slice(&[0, 0, 3]);
        f.extend_from_slice(text);
        f
    }

    #[test]
    fn id3_and_png() {
        let dir = std::env::temp_dir().join(format!("konrul-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // An ID3v2.3 tag (UTF-8 texts), then an MPEG-1 layer III frame (128 kbps, 44.1 kHz) and silence.
        let mut frames = frame(b"TIT2", "Şarkı".as_bytes());
        frames.extend(frame(b"TPE1", b"Sanatci"));
        frames.extend(frame(b"TRCK", b"7/12"));
        let mut mp3 = b"ID3\x03\x00\x00".to_vec();
        let n = frames.len() as u32;
        mp3.extend_from_slice(&[(n >> 21 & 0x7f) as u8, (n >> 14 & 0x7f) as u8, (n >> 7 & 0x7f) as u8, (n & 0x7f) as u8]);
        mp3.extend(frames);
        mp3.extend_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        mp3.resize(mp3.len() + 16000, 0);
        let song = dir.join("a.mp3");
        std::fs::write(&song, &mp3).unwrap();
        let tags = read_audio(&song, None).unwrap();
        assert_eq!((tags.title.as_str(), tags.artist.as_str(), tags.track), ("Şarkı", "Sanatci", 7));
        assert!((900..=1100).contains(&tags.duration_ms), "{}", tags.duration_ms);
        assert_eq!((tags.sample_rate, tags.bits_per_sample), (44100, 0));
        assert!((120_000..=140_000).contains(&tags.bitrate), "{}", tags.bitrate);
        // A WAV: 48 kHz, 24-bit stereo, one second.
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
        wav.extend_from_slice(&48000u32.to_le_bytes());
        wav.extend_from_slice(&(48000u32 * 6).to_le_bytes());
        wav.extend_from_slice(&[6, 0, 24, 0]);
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(48000u32 * 6).to_le_bytes());
        wav.resize(wav.len() + 48000 * 6, 0);
        let w = dir.join("w.wav");
        std::fs::write(&w, &wav).unwrap();
        let tags = read_audio(&w, None).unwrap();
        assert_eq!((tags.sample_rate, tags.bits_per_sample, tags.bitrate, tags.duration_ms), (48000, 24, 48000 * 6 * 8, 1000));
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let pic = dir.join("p.png");
        std::fs::write(&pic, &png).unwrap();
        assert_eq!(image_size(&pic), Some((640, 480)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
