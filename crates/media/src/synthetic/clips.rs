// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Synthetic video clips, made with GStreamer's test sources, and the
//! movie metadata phones write, for the tests of re-encoding heavy videos.

use std::path::Path;

use gstreamer as gst;
use gstreamer::prelude::*;

use super::{SyntheticError, encode_error};

/// The frame rate of synthetic clips.
pub const CLIP_RATE: u32 = 30;

/// What a synthetic clip holds.
#[derive(Clone, Copy, Debug)]
pub struct Clip<'a> {
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    /// GStreamer's `image-orientation` (`rotate-90`), written as the
    /// display matrix.
    pub orientation: Option<&'a str>,
    /// Uncompressed 16-bit audio, which only QuickTime keeps; AAC
    /// otherwise.
    pub pcm: bool,
    /// `mp4mux` or `qtmux`.
    pub muxer: &'a str,
}

impl Default for Clip<'_> {
    fn default() -> Self {
        Self {
            width: 320,
            height: 240,
            frames: 60,
            orientation: None,
            pcm: false,
            muxer: "mp4mux",
        }
    }
}

/// Writes `clip` to `path`: a moving test pattern in H.264 at a high
/// bitrate, as phones record, and a stereo tone as long as the video.
pub fn video_clip(path: &Path, clip: &Clip) -> Result<(), SyntheticError> {
    gst::init().map_err(encode_error)?;
    let tags = clip
        .orientation
        .map(|orientation| format!("taginject tags=\"image-orientation=(string){orientation}\" ! "))
        .unwrap_or_default();
    // 1,024 samples a buffer at 48 kHz, as long as the video.
    let audio_buffers = u64::from(clip.frames) * 48_000 / u64::from(CLIP_RATE) / 1024;
    let audio = if clip.pcm {
        "audio/x-raw,format=S16LE,rate=48000,channels=2 ! queue"
    } else {
        "audio/x-raw,rate=48000,channels=2 ! audioconvert ! avenc_aac ! aacparse ! queue"
    };
    let pipeline = gst::parse::launch(&format!(
        "videotestsrc pattern=smpte horizontal-speed=4 num-buffers={frames} ! \
         video/x-raw,width={width},height={height},framerate={CLIP_RATE}/1,format=I420 ! \
         {tags}x264enc pass=quant quantizer=12 speed-preset=ultrafast key-int-max=30 ! \
         h264parse ! queue ! {muxer} name=mux ! filesink location=\"{location}\" \
         audiotestsrc wave=sine freq=440 samplesperbuffer=1024 num-buffers={audio_buffers} ! \
         {audio} ! mux.",
        frames = clip.frames,
        width = clip.width,
        height = clip.height,
        muxer = clip.muxer,
        location = path.display(),
    ))
    .map_err(encode_error)?;
    pipeline
        .set_state(gst::State::Playing)
        .map_err(encode_error)?;
    let bus = pipeline
        .bus()
        .ok_or_else(|| encode_error("pipeline without bus"))?;
    let message = bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(120),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    );
    pipeline.set_state(gst::State::Null).map_err(encode_error)?;
    match message.as_ref().map(|message| message.view()) {
        Some(gst::MessageView::Eos(_)) => Ok(()),
        Some(gst::MessageView::Error(error)) => Err(encode_error(error.error())),
        _ => Err(encode_error("timed out")),
    }
}

/// A box of `kind` holding `content`.
fn mp4_box(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 8);
    out.extend_from_slice(
        &u32::try_from(content.len() + 8)
            .unwrap_or(u32::MAX)
            .to_be_bytes(),
    );
    out.extend_from_slice(kind);
    out.extend_from_slice(content);
    out
}

/// A QuickTime user data text (`©xyz`, `©mak`…): its length, the
/// language (English), then the text.
fn user_text(kind: &[u8; 4], text: &str) -> Vec<u8> {
    let mut content = Vec::new();
    content.extend_from_slice(&u16::try_from(text.len()).unwrap_or(u16::MAX).to_be_bytes());
    content.extend_from_slice(&0x15C7_u16.to_be_bytes());
    content.extend_from_slice(text.as_bytes());
    mp4_box(kind, &content)
}

/// The movie metadata a phone writes: a `udta` with the location
/// (`©xyz`, ISO 6709), make and model, as Android and QuickTime store
/// them, and a `meta` with Apple's `mdta` keys `entries`.
pub fn phone_movie_metadata(
    location: &str,
    make: &str,
    model: &str,
    entries: &[(&str, &str)],
) -> Vec<u8> {
    let mut user = Vec::new();
    user.extend(user_text(b"\xA9xyz", location));
    user.extend(user_text(b"\xA9mak", make));
    user.extend(user_text(b"\xA9mod", model));
    let mut out = mp4_box(b"udta", &user);

    // hdlr: version and flags, pre-defined, `mdta`, reserved, empty name.
    let mut handler = vec![0; 8];
    handler.extend_from_slice(b"mdta");
    handler.extend_from_slice(&[0; 13]);
    let mut keys = vec![0, 0, 0, 0];
    keys.extend_from_slice(
        &u32::try_from(entries.len())
            .unwrap_or_default()
            .to_be_bytes(),
    );
    let mut list = Vec::new();
    for (index, (key, value)) in entries.iter().enumerate() {
        keys.extend(mp4_box(b"mdta", key.as_bytes()));
        // A UTF-8 value (type 1), default locale.
        let mut data = 1_u32.to_be_bytes().to_vec();
        data.extend_from_slice(&[0; 4]);
        data.extend_from_slice(value.as_bytes());
        let number = u32::try_from(index + 1).unwrap_or_default().to_be_bytes();
        list.extend(mp4_box(&number, &mp4_box(b"data", &data)));
    }
    let mut meta = mp4_box(b"hdlr", &handler);
    meta.extend(mp4_box(b"keys", &keys));
    meta.extend(mp4_box(b"ilst", &list));
    out.extend(mp4_box(b"meta", &meta));
    out
}

/// Copies the video `source` to `output`, a QuickTime file, with one more
/// track that reads as Apple's timed metadata (`mebx`), as iPhones
/// record: ffmpeg writes a timecode track, whose sample entry is then
/// renamed. Its samples are not timed metadata: nothing reads them.
#[cfg(test)]
pub(crate) fn with_timed_metadata(source: &Path, output: &Path) {
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(source)
        .args(["-map", "0", "-c", "copy", "-map_metadata", "0"])
        .args(["-timecode", "00:00:00:00", "-f", "mov"])
        .arg(output)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
    let mut bytes = std::fs::read(output).expect("read");
    // The entry follows its table's header: `stsd`, version, count, size.
    let tables: Vec<usize> = bytes
        .windows(4)
        .enumerate()
        .filter(|(_, window)| window == b"stsd")
        .map(|(at, _)| at)
        .collect();
    let mut renamed = 0;
    for table in tables {
        if bytes.get(table + 16..table + 20) == Some(b"tmcd") {
            bytes[table + 16..table + 20].copy_from_slice(b"mebx");
            renamed += 1;
        }
    }
    assert_eq!(renamed, 1, "one timecode track");
    std::fs::write(output, bytes).expect("write");
}
