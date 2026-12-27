//! A device's shared sound played here (the C++ app's playSharedAudio / stopMediaAudio): the media stream's pieces,
//! 48 kHz mono 16-bit little-endian at most 0.2 s each, taken off the UI thread as they come (the core keeps only the
//! newest piece of a stream) and written to an AudioTrack (KompozR's kompoz-audio), until `stop`. A phone's screen
//! ("screen_audio") on a computer, a computer's ("desktop_audio") on a phone.

use crate::core_link;
use kompoz::audio::{AudioAttributes, AudioAttributesBuilder, AudioFormat, AudioFormatBuilder, AudioTrack, AudioTrackBuilder};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static RUN: AtomicU64 = AtomicU64::new(0);
static RUNS: Mutex<Option<HashMap<&'static str, u64>>> = Mutex::new(None);

fn running(name: &str, run: u64) -> bool {
    RUNS.lock().unwrap().as_ref().and_then(|m| m.get(name)).copied() == Some(run)
}

fn track() -> Option<AudioTrack> {
    let rate = 48_000;
    let (mono, pcm16) = (AudioFormat::CHANNEL_OUT_MONO, AudioFormat::ENCODING_PCM_16BIT);
    let format = AudioFormatBuilder().set_sample_rate(rate).set_channel_mask(mono).set_encoding(pcm16).build();
    let attributes = AudioAttributesBuilder()
        .set_usage(AudioAttributes::USAGE_MEDIA)
        .set_content_type(AudioAttributes::CONTENT_TYPE_MUSIC)
        .build();
    // (room for a few pieces: the network's unevenness, not more delay than that)
    let least = AudioTrack::get_min_buffer_size(rate, mono, pcm16).max(9600);
    AudioTrackBuilder()
        .set_audio_attributes(attributes)
        .set_audio_format(format)
        .set_buffer_size_in_bytes(least * 4)
        .set_transfer_mode(AudioTrack::MODE_STREAM)
        .set_stream_name("Konrul")
        .try_build()
        .ok()
}

/// Plays `peer`'s stream `name` (another play of that name takes over).
pub fn play(peer: String, name: &'static str) {
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    RUNS.lock().unwrap().get_or_insert_with(HashMap::new).insert(name, run);
    let Some(node) = core_link::try_node() else { return };
    std::thread::spawn(move || {
        let mut out: Option<AudioTrack> = None;
        while running(name, run) {
            let Some(piece) = node.take_media(&peer, name) else {
                std::thread::sleep(std::time::Duration::from_millis(4));
                continue;
            };
            if piece.is_empty() || piece.len() > 19_200 || piece.len() % 2 != 0 {
                continue;
            }
            if out.is_none() {
                out = track();
                match &out {
                    Some(t) => t.play(),
                    None => {
                        eprintln!("Konrul: no sound output for {name}");
                        return;
                    }
                }
            }
            let samples: Vec<i16> = piece.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            if let Some(t) = &out {
                t.write(&samples, 0, samples.len() as i32);
            }
        }
        if let Some(t) = out {
            t.stop();
            t.release();
        }
    });
}

pub fn stop(name: &'static str) {
    if let Some(m) = RUNS.lock().unwrap().as_mut() {
        m.remove(name);
    }
}
