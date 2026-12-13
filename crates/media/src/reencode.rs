// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Heavy videos re-encoded: one video's picture made HEVC or AV1 in a
//! working folder, everything else carried over untouched, and the result
//! proven sound before anyone replaces the original with it. Nothing here
//! touches the original: [`reencode`] only reads it.
//!
//! # Why ffmpeg
//!
//! Glister plays videos with GStreamer, but re-encodes them with `ffmpeg`
//! and reads them with `ffprobe`, as subprocesses (Debian package
//! `ffmpeg`), for three measured reasons (`docs/research/heavy-videos.md`):
//!
//! - Audio must be copied packet for packet. GStreamer's `qtdemux` drops
//!   the AAC priming packet an MP4 edit list skips (236 packets in, 235
//!   out), so no GStreamer remux can pass the audio gate; ffmpeg's stream
//!   copy keeps every packet and its timestamps.
//! - `qtmux` and `mp4mux` write neither the creation time nor the
//!   location they are given; ffmpeg carries both.
//! - The plan's validated encoder, Vulkan HEVC, exists here only in
//!   ffmpeg (`hevc_vulkan`).
//!
//! # Encoders
//!
//! - HEVC: `hevc_vulkan` at constant quantiser ([`Encoder::HevcVulkan`]),
//!   when the GPU can; `libx265` at a constant rate factor 6 below the
//!   quantiser otherwise (`x265` CRF 22 matched Vulkan QP 28's SSIM with
//!   fewer bytes). `hevc_vaapi` stays excluded, as the plan says.
//! - AV1: `libsvtav1` at constant rate factor, preset 6. The hardware AV1
//!   encoders of this GPU (`av1_vulkan`, `av1_vaapi`, GStreamer's
//!   `vaav1enc`) write frames padded to 1088 or 1082 lines for 1080: the
//!   size gate below would refuse every such result, so none is used.
//!
//! # Steps
//!
//! 1. **Allowlist**, from `ffprobe`: one video stream and no cover
//!    picture; 8-bit YUV, progressive, not HDR (PQ or HLG), which an 8-bit
//!    4:2:0 encode would flatten.
//! 2. **Container**: MP4, if every other stream is audio MP4 holds as it
//!    is (AAC, MP3, AC-3, E-AC-3, Opus, FLAC, ALAC); otherwise the
//!    original's own container if it is QuickTime (HEVC only: ffmpeg puts
//!    AV1 in MP4 alone) or Matroska; otherwise the video is skipped. Audio
//!    is never re-encoded.
//! 3. **Encode** with ffmpeg: every stream mapped but Apple's timed
//!    metadata tracks (`Probe::rewritten`), all but the video copied, the frames kept as stored (no autorotation) with their own
//!    timestamps, scaled (Lanczos) only down to the resolution cap.
//!    An MP4 or QuickTime original with a box at its top that ffmpeg
//!    would not write again, such as an XMP packet, is skipped.
//! 4. **Carry** an MP4 or QuickTime original's movie metadata box for box
//!    (`movie`): creation time, `udta` and `meta` (location `©xyz` or
//!    ISO 6709, make and model), and the display matrix.
//! 5. **Gates**, cheapest first; any failure keeps the original:
//!    - size: it saves at least [`SizeGate::min_saving`] and ends at no
//!      more than [`SizeGate::max_ratio`] of the original (100 MB and
//!      75 %, the plan's);
//!    - streams: the same streams in the same order, the video in the
//!      codec asked at the size expected (which catches padded frames),
//!      the rotation and flip of the display matrix unchanged;
//!    - metadata: each creation time, location, make and model the
//!      original's container states, the same in the result;
//!    - every stream but the video copied packet for packet: the same
//!      number of packets, each payload's SHA-256 equal, the first start
//!      and the last end within one video frame;
//!    - the video: the same number of packets, and its start and end, and
//!      the file's duration, within one video frame;
//!    - a full decode of the result, side by side with the original's: no
//!      decoding error, one frame for each original packet, and each frame
//!      within [`MIN_FRAME_PSNR`] of its original, both scaled to
//!      [`COMPARED_WIDTH`] pixels wide. A frame entirely green or grey, a
//!      band of garbage, a frame out of place: each fails it.
//!
//! # Thresholds
//!
//! Intact results, even at the lowest quality, score 44 dB or more on
//! every frame of a grainy synthetic clip; a band of garbage over 5 % of
//! one frame scores 26.7 dB, a grey frame 15.8 dB and a green frame 4.8 dB.
//! A Vulkan HEVC result whose bytes were damaged in places decoded
//! without a single error, and scored 20 dB: the comparison, not the
//! decoder, is what catches corruption.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use glister_domain::{MAX_VIDEO_RESULT_RATIO, MIN_VIDEO_SAVING_BYTES, VideoCodec, VideoRescaling};
use tempfile::{Builder, TempPath};

pub use crate::shrink::Kept;

pub(crate) mod movie;
pub(crate) mod probe;

use probe::{Packets, Probe, Stream, packets, probe};

/// The lowest PSNR any decoded frame may have against its original, in
/// decibels, on each of Y, U and V.
pub const MIN_FRAME_PSNR: f64 = 30.0;
/// The width both sides of the frame comparison are scaled to, in pixels.
pub const COMPARED_WIDTH: u32 = 320;
/// The start of every temporary file's name in the working folder: what
/// a crash left there can be told and removed.
pub const TEMPORARY_PREFIX: &str = ".glister-reencode-";
/// `libx265`'s constant rate factor is the quantiser less this.
const X265_BELOW_QP: u8 = 6;
/// SVT-AV1's preset: its own balance of speed and efficiency.
const SVT_AV1_PRESET: &str = "6";
/// The share of an item's progress the encode takes; the full decode
/// takes the rest.
const ENCODE_SHARE: f64 = 0.8;
/// How often a running subprocess is checked for a cancel.
const POLL: Duration = Duration::from_millis(50);

/// Given to `ffmpeg` and `ffprobe` before each file they read: whatever
/// the file says, nothing is read but files on this computer, and so
/// nothing over the network, on any version's defaults.
pub(crate) const LOCAL_FILES: [&str; 2] = ["-protocol_whitelist", "file"];

/// The audio codecs MP4 holds as they are, by ffmpeg's names.
pub(crate) const MP4_AUDIO: [&str; 7] = ["aac", "mp3", "ac3", "eac3", "opus", "flac", "alac"];
/// The audio codecs QuickTime holds as they are, by ffmpeg's names.
const MOV_AUDIO: [&str; 18] = [
    "aac",
    "mp3",
    "ac3",
    "eac3",
    "alac",
    "pcm_s16le",
    "pcm_s16be",
    "pcm_s24le",
    "pcm_s24be",
    "pcm_s32le",
    "pcm_s32be",
    "pcm_f32le",
    "pcm_f32be",
    "pcm_u8",
    "pcm_s8",
    "pcm_mulaw",
    "pcm_alaw",
    "adpcm_ima_qt",
];
/// The 8-bit YUV layouts a video may be stored in, by ffmpeg's names.
const EIGHT_BIT_YUV: [&str; 10] = [
    "yuv420p", "yuvj420p", "nv12", "nv21", "yuv422p", "yuvj422p", "yuv444p", "yuvj444p", "yuv411p",
    "yuvj411p",
];
/// The transfer functions of HDR video.
const HDR_TRANSFERS: [&str; 2] = ["smpte2084", "arib-std-b67"];
/// The container tags the metadata gate compares, by the facts they
/// state, as `ffprobe` names them.
const FACTS: [(&str, &[&str]); 4] = [
    (
        "creation time",
        &["creation_time", "com_apple_quicktime_creationdate", "date"],
    ),
    (
        "location",
        &[
            "location",
            "location_eng",
            "com_apple_quicktime_location_ISO6709",
        ],
    ),
    (
        "make",
        &[
            "make",
            "com_apple_quicktime_make",
            "com_android_manufacturer",
        ],
    ),
    (
        "model",
        &["model", "com_apple_quicktime_model", "com_android_model"],
    ),
];

/// What makes the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    /// HEVC on the GPU through Vulkan, at a constant quantiser.
    HevcVulkan,
    /// HEVC on the processor, at a constant rate factor.
    X265,
    /// AV1 on the processor, at a constant rate factor.
    SvtAv1,
}

impl Encoder {
    pub fn codec(self) -> VideoCodec {
        match self {
            Self::HevcVulkan | Self::X265 => VideoCodec::Hevc,
            Self::SvtAv1 => VideoCodec::Av1,
        }
    }

    /// ffmpeg's name of the encoder.
    pub fn name(self) -> &'static str {
        match self {
            Self::HevcVulkan => "hevc_vulkan",
            Self::X265 => "libx265",
            Self::SvtAv1 => "libsvtav1",
        }
    }

    /// ffmpeg's name of the codec it makes.
    fn codec_name(self) -> &'static str {
        match self.codec() {
            VideoCodec::Hevc => "hevc",
            VideoCodec::Av1 => "av1",
        }
    }
}

/// The encoder for `codec` on this computer: Vulkan HEVC when the GPU
/// encodes it, as a short test encode shows once per run.
pub fn encoder_for(codec: VideoCodec) -> Encoder {
    static VULKAN_HEVC: OnceLock<bool> = OnceLock::new();
    match codec {
        VideoCodec::Av1 => Encoder::SvtAv1,
        VideoCodec::Hevc if *VULKAN_HEVC.get_or_init(vulkan_hevc_encodes) => Encoder::HevcVulkan,
        VideoCodec::Hevc => Encoder::X265,
    }
}

/// Whether ffmpeg encodes HEVC through Vulkan here: eight frames of a
/// test pattern.
fn vulkan_hevc_encodes() -> bool {
    Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "quiet",
            "-init_hw_device",
            "vulkan=vk",
            "-filter_hw_device",
            "vk",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=256x144:rate=30",
            "-frames:v",
            "8",
            "-vf",
            "format=nv12,hwupload",
            "-c:v",
            "hevc_vulkan",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The size gate: how much a result must save to be kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SizeGate {
    /// The fewest bytes saved.
    pub min_saving: u64,
    /// The largest result, as a share of the original.
    pub max_ratio: f64,
}

impl SizeGate {
    /// The plan's: 100 MB saved, and no more than 75 % left.
    pub const PLAN: Self = Self {
        min_saving: MIN_VIDEO_SAVING_BYTES,
        max_ratio: MAX_VIDEO_RESULT_RATIO,
    };

    fn passes(self, original: u64, result: u64) -> bool {
        result as f64 <= original as f64 * self.max_ratio
            && original.saturating_sub(result) >= self.min_saving
    }
}

/// One video to re-encode.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    /// The original: only read.
    pub source: &'a Path,
    /// The codec's quality and the resolution cap; the codec is
    /// `encoder`'s.
    pub rescaling: VideoRescaling,
    pub encoder: Encoder,
    pub size_gate: SizeGate,
    /// Where the result is made.
    pub work_dir: &'a Path,
    /// Set to stop: the subprocess under way is killed.
    pub cancel: &'a AtomicBool,
    /// The threads the decoders may use.
    pub threads: usize,
    /// Told how far this video is, from 0 to 1.
    pub progress: &'a dyn Fn(f64),
}

/// A result that passed every gate, in the working folder; removed when
/// dropped.
#[derive(Debug)]
pub struct Reencoded {
    /// Its name ends with its container's extension.
    pub file: TempPath,
    pub size: u64,
    pub original_size: u64,
    /// Its frame size, as stored, which the gates checked.
    pub width: u32,
    pub height: u32,
}

/// A part of an original, in seconds of what plays: from `from`, for
/// `length` or to its end. ffmpeg seeks to it exactly, decoding from the
/// keyframe before, whether it encodes it or compares it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Part {
    pub from: f64,
    pub length: Option<f64>,
}

impl Part {
    /// ffmpeg's options reading only this part of the input that follows.
    pub(crate) fn input_args(self, command: &mut Command) {
        command.arg("-ss").arg(format!("{:.6}", self.from));
        if let Some(length) = self.length {
            command.arg("-t").arg(format!("{length:.6}"));
        }
    }
}

pub(crate) fn failed(what: &str, error: impl std::fmt::Display) -> Kept {
    Kept::Failed(format!("{what} {error}"))
}

/// The containers a result is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Container {
    Mp4,
    QuickTime,
    Matroska,
}

impl Container {
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::QuickTime => "mov",
            Self::Matroska => "mkv",
        }
    }

    /// ffmpeg's name of its muxer.
    fn muxer(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::QuickTime => "mov",
            Self::Matroska => "matroska",
        }
    }
}

/// The original's own container, if a result may be written in it.
fn own_container(source: &Path, probe: &Probe) -> Option<Container> {
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)?;
    match extension.as_str() {
        "mov" | "qt" if probe.is_iso_media() => Some(Container::QuickTime),
        "mkv" if probe.format.split(',').any(|name| name == "matroska") => {
            Some(Container::Matroska)
        }
        _ => None,
    }
}

/// The container the result of `probe`, at `source`, is written in, as
/// the module says.
pub(crate) fn container(source: &Path, probe: &Probe, encoder: Encoder) -> Result<Container, Kept> {
    let mut others = probe.streams.iter().filter(|stream| stream.kind != "video");
    let Some(odd) = others
        .clone()
        .find(|stream| !(stream.kind == "audio" && MP4_AUDIO.contains(&stream.codec.as_str())))
    else {
        return Ok(Container::Mp4);
    };
    match own_container(source, probe) {
        Some(Container::Matroska) => Ok(Container::Matroska),
        Some(Container::QuickTime)
            if encoder.codec() == VideoCodec::Hevc
                && others.all(|stream| {
                    stream.kind != "audio" || MOV_AUDIO.contains(&stream.codec.as_str())
                }) =>
        {
            Ok(Container::QuickTime)
        }
        _ => Err(Kept::Refused(format!(
            "its {} stream ({}) cannot be kept as it is in MP4, nor in its own container",
            odd.kind,
            if odd.codec.is_empty() {
                "unknown"
            } else {
                &odd.codec
            }
        ))),
    }
}

/// The only video stream of `probe`, if it is one Glister re-encodes.
pub(crate) fn allowed_video(probe: &Probe) -> Result<&Stream, Kept> {
    let videos: Vec<&Stream> = probe
        .streams
        .iter()
        .filter(|stream| stream.kind == "video")
        .collect();
    let [video] = videos[..] else {
        return Err(Kept::Refused(format!(
            "it holds {} video streams or pictures",
            videos.len()
        )));
    };
    if video.attached_picture {
        return Err(Kept::Refused("its only picture is a cover".into()));
    }
    if !EIGHT_BIT_YUV.contains(&video.pixel_format.as_str()) {
        return Err(Kept::Refused(format!(
            "its frames are stored as {}, not 8-bit YUV",
            video.pixel_format
        )));
    }
    if HDR_TRANSFERS.contains(&video.transfer.as_str()) {
        return Err(Kept::Refused("it is HDR".into()));
    }
    if !matches!(video.field_order.as_str(), "" | "progressive" | "unknown") {
        return Err(Kept::Refused("it is interlaced".into()));
    }
    if video.width == 0 || video.height == 0 {
        return Err(Kept::Refused("its frame size is unknown".into()));
    }
    Ok(video)
}

/// Runs subprocesses for one video, stopping them once cancelled.
pub(crate) struct Run<'a> {
    cancel: &'a AtomicBool,
}

impl<'a> Run<'a> {
    /// Runs stopped once `cancel` is set.
    pub(crate) fn new(cancel: &'a AtomicBool) -> Self {
        Self { cancel }
    }

    /// Runs `command`, called `name` in messages, giving `on_line` each
    /// line it writes to its output as it comes. Returns what it wrote to
    /// its error output.
    pub(crate) fn lines(
        &self,
        mut command: Command,
        name: &str,
        on_line: &mut dyn FnMut(&str),
    ) -> Result<String, Kept> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Kept::Failed(format!("{name} is not installed (Debian package ffmpeg)"))
            } else {
                failed(&format!("cannot run {name}:"), error)
            }
        })?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let errors = std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut stderr) = stderr {
                let _ = stderr.read_to_string(&mut text);
            }
            text
        });
        let (send, receive) = mpsc::sync_channel::<String>(1024);
        let reader = std::thread::spawn(move || {
            let Some(stdout) = stdout else {
                return;
            };
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else {
                    return;
                };
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        let stop = |child: &mut std::process::Child| {
            // Already gone if it just finished.
            let _ = child.kill();
            let _ = child.wait();
        };
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                stop(&mut child);
                drop(receive);
                let _ = (reader.join(), errors.join());
                return Err(Kept::Cancelled);
            }
            match receive.recv_timeout(POLL) {
                Ok(line) => on_line(&line),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let status = loop {
            if self.cancel.load(Ordering::Relaxed) {
                stop(&mut child);
                let _ = (reader.join(), errors.join());
                return Err(Kept::Cancelled);
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => std::thread::sleep(POLL),
                Err(error) => {
                    stop(&mut child);
                    return Err(failed(&format!("cannot wait for {name}:"), error));
                }
            }
        };
        let _ = reader.join();
        let stderr = errors.join().unwrap_or_default();
        if status.success() {
            return Ok(stderr);
        }
        let last = stderr.lines().rev().find(|line| !line.trim().is_empty());
        Err(Kept::Failed(format!(
            "{name} failed ({status}){}",
            last.map(|line| format!(": {line}")).unwrap_or_default()
        )))
    }
}

/// The share of `total` seconds an ffmpeg progress line reached, if it
/// says.
pub(crate) fn reached(line: &str, total: Option<f64>) -> Option<f64> {
    let micros: f64 = line.strip_prefix("out_time_us=")?.parse().ok()?;
    let total = total.filter(|total| *total > 0.0)?;
    Some((micros / 1e6 / total).clamp(0.0, 1.0))
}

/// Re-encodes `request.source` as the module says.
pub fn reencode(request: &Request) -> Result<Reencoded, Kept> {
    let run = Run {
        cancel: request.cancel,
    };
    let original_size = fs::metadata(request.source)
        .map_err(|error| failed("cannot read it:", error))?
        .len();
    let source = probe(request.source, &run)?.rewritten();
    if source.is_iso_media() {
        let lost = movie::lost_box(request.source)
            .map_err(|error| Kept::Refused(format!("cannot read its boxes: {error}")))?;
        if let Some(lost) = lost {
            return Err(Kept::Refused(format!(
                "its file holds a {lost} box a re-encode would lose"
            )));
        }
    }
    let video = allowed_video(&source)?.clone();
    let container = container(request.source, &source, request.encoder)?;
    let target = request.rescaling.target_size(video.width, video.height);
    (request.progress)(0.0);

    let file = Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .suffix(&format!(".{}", container.extension()))
        .tempfile_in(request.work_dir)
        .map_err(|error| failed("cannot make a working file:", error))?
        .into_temp_path();
    encode(
        request, &run, &source, &video, target, container, None, &file,
    )?;
    if source.is_iso_media() && container != Container::Matroska {
        let scale = f64::from(target.0) / f64::from(video.width);
        movie::carry(request.source, &file, scale)
            .map_err(|error| failed("cannot carry its metadata:", error))?;
    }

    let size = fs::metadata(&file)
        .map_err(|error| failed("cannot read the result:", error))?
        .len();
    if !request.size_gate.passes(original_size, size) {
        return Err(Kept::TooSmall {
            original: original_size,
            result: size,
        });
    }
    let result = probe(&file, &run)?;
    check_streams(&source, &result, request.encoder, target)?;
    check_metadata(&source, &result)?;
    let frames = check_packets(request.source, &file, &source, &result, &video, &run)?;
    check_decode(request, &run, &file, &video, frames, None)?;
    (request.progress)(1.0);
    Ok(Reencoded {
        file,
        size,
        original_size,
        width: target.0,
        height: target.1,
    })
}

/// Encodes `source`, whose video is `video`, into `output` in
/// `container`, its frames `target` in size: only its `part` if given.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode(
    request: &Request,
    run: &Run,
    source: &Probe,
    video: &Stream,
    target: (u32, u32),
    container: Container,
    part: Option<Part>,
    output: &Path,
) -> Result<(), Kept> {
    let threads = request.threads.max(1).to_string();
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-hide_banner", "-nostats", "-v", "error"]);
    command.args(["-progress", "pipe:1", "-y"]);
    if request.encoder == Encoder::HevcVulkan {
        command.args(["-init_hw_device", "vulkan=vk", "-filter_hw_device", "vk"]);
    }
    command.args(LOCAL_FILES);
    command.args(["-threads", &threads, "-noautorotate"]);
    if let Some(part) = part {
        part.input_args(&mut command);
    }
    command.arg("-i").arg(request.source);
    // Every stream, copied as it is but the video; the frames keep their
    // own timestamps, in their own time base (not rounded to a nominal
    // rate), none added or dropped.
    source.map_streams(&mut command);
    command.args(["-c", "copy", "-map_metadata", "0"]);
    command.args(["-fps_mode", "passthrough", "-enc_time_base:v", "demux"]);
    command.args(["-max_muxing_queue_size", "4096"]);
    let mut filters = Vec::new();
    if target != (video.width, video.height) {
        filters.push(format!("scale={}:{}:flags=lanczos", target.0, target.1));
    }
    let qp = request.rescaling.hevc_qp();
    match request.encoder {
        Encoder::HevcVulkan => {
            filters.extend(["format=nv12".to_owned(), "hwupload".to_owned()]);
            command.args(["-c:v", "hevc_vulkan", "-rc_mode", "cqp", "-qp"]);
            command.arg(qp.to_string());
        }
        Encoder::X265 => {
            filters.push("format=yuv420p".to_owned());
            command.args(["-c:v", "libx265", "-preset", "medium", "-crf"]);
            command.arg(qp.saturating_sub(X265_BELOW_QP).to_string());
            command
                .arg("-x265-params")
                .arg(format!("log-level=error:pools={threads}"));
        }
        Encoder::SvtAv1 => {
            filters.push("format=yuv420p".to_owned());
            command.args(["-c:v", "libsvtav1", "-preset", SVT_AV1_PRESET, "-crf"]);
            command.arg(request.rescaling.av1_crf().to_string());
        }
    }
    command.arg("-filter:v").arg(filters.join(","));
    if request.encoder.codec() == VideoCodec::Hevc && container != Container::Matroska {
        // Apple's players need the parameter sets in the sample entry.
        command.args(["-tag:v", "hvc1"]);
    }
    command.args(["-f", container.muxer()]).arg(output);
    let duration = part.map_or(source.duration, |part| {
        part.length
            .or(source.duration.map(|duration| duration - part.from))
    });
    run.lines(command, "ffmpeg", &mut |line| {
        if let Some(done) = reached(line, duration) {
            (request.progress)(done * ENCODE_SHARE);
        }
    })?;
    Ok(())
}

/// The result holds the original's streams, in order: the video in
/// `encoder`'s codec at `target`, turned and flipped as it was, every
/// other one in its codec.
pub(crate) fn check_streams(
    source: &Probe,
    result: &Probe,
    encoder: Encoder,
    target: (u32, u32),
) -> Result<(), Kept> {
    if source.streams.len() != result.streams.len() {
        return Err(Kept::Failed(format!(
            "the result holds {} streams, the original {}",
            result.streams.len(),
            source.streams.len()
        )));
    }
    for (original, made) in source.streams.iter().zip(&result.streams) {
        if original.kind != made.kind {
            return Err(Kept::Failed("its streams changed order".into()));
        }
        if original.kind != "video" {
            if original.codec != made.codec {
                return Err(Kept::Failed(format!(
                    "its {} stream changed codec",
                    original.kind
                )));
            }
            continue;
        }
        if made.codec != encoder.codec_name() {
            return Err(Kept::Failed(format!(
                "the video came out as {}",
                made.codec
            )));
        }
        if (made.width, made.height) != target {
            return Err(Kept::Failed(format!(
                "the video came out {} × {}, not {} × {}",
                made.width, made.height, target.0, target.1
            )));
        }
        let upright = [65536, 0, 0, 65536];
        if original.rotation.unwrap_or(upright) != made.rotation.unwrap_or(upright) {
            return Err(Kept::Failed("its rotation could not be carried".into()));
        }
    }
    Ok(())
}

/// Each creation time, location, make and model the original's container
/// states is the same in the result's.
pub(crate) fn check_metadata(source: &Probe, result: &Probe) -> Result<(), Kept> {
    for (fact, keys) in FACTS {
        for key in keys {
            let Some(value) = source.tags.get(*key) else {
                continue;
            };
            if result.tags.get(*key) != Some(value) {
                return Err(Kept::Failed(format!("its {fact} could not be carried")));
            }
        }
    }
    Ok(())
}

/// The packets of one stream in the original and in the result, each in
/// its own stream's time base: muxers may choose another.
struct Compared<'a> {
    original: (&'a Stream, &'a Packets),
    made: (&'a Stream, &'a Packets),
}

impl Compared<'_> {
    /// The result's first start and last end match the original's within
    /// `frame` seconds.
    fn same_span(&self, frame: f64) -> bool {
        let ((source, original), (result, made)) = (self.original, self.made);
        let close = |one: Option<i64>, other: Option<i64>| match (one, other) {
            (Some(one), Some(other)) => {
                (source.seconds(one) - result.seconds(other)).abs() <= frame
            }
            (None, None) => true,
            _ => false,
        };
        close(original.start, made.start) && close(original.end, made.end)
    }
}

/// Every stream but the video copied packet for packet, and the video's
/// packets as many, over the same time, as the module says. Returns the
/// number of video packets.
fn check_packets(
    source_path: &Path,
    result_path: &Path,
    source: &Probe,
    result: &Probe,
    video: &Stream,
    run: &Run,
) -> Result<u64, Kept> {
    // The streams are the same ones in the same order
    // ([`check_streams`]): each is read where its own file has it.
    let pairs = || source.streams.iter().zip(&result.streams);
    let made_video = pairs()
        .find(|(stream, _)| stream.index == video.index)
        .map(|(_, made)| made)
        .ok_or_else(|| Kept::Failed("the result lost the video".into()))?;
    let original = packets(source_path, video.index, false, run)?;
    let made = packets(result_path, made_video.index, false, run)?;
    if original.count != made.count {
        return Err(Kept::Failed(format!(
            "the video has {} frames, the original {}",
            made.count, original.count
        )));
    }
    // One frame: from the rate, or the original's own span.
    let frame = video.frame_duration().unwrap_or_else(|| {
        let span = original
            .start
            .zip(original.end)
            .map_or(0.0, |(start, end)| video.seconds(end - start));
        span / original.count.max(1) as f64
    });
    let compared = Compared {
        original: (video, &original),
        made: (made_video, &made),
    };
    if !compared.same_span(frame) {
        return Err(Kept::Failed("the video's timing drifted".into()));
    }
    for (stream, made_stream) in pairs().filter(|(stream, _)| stream.kind != "video") {
        let original = packets(source_path, stream.index, true, run)?;
        let made = packets(result_path, made_stream.index, true, run)?;
        if original.count != made.count || original.hashes != made.hashes {
            return Err(Kept::Failed(format!(
                "its {} stream was not copied as it is",
                stream.kind
            )));
        }
        let compared = Compared {
            original: (stream, &original),
            made: (made_stream, &made),
        };
        if !compared.same_span(frame) {
            return Err(Kept::Failed(format!(
                "its {} stream's timing drifted",
                stream.kind
            )));
        }
    }
    let drift = match (source.duration, result.duration) {
        (Some(original), Some(made)) => (original - made).abs(),
        (None, None) => 0.0,
        _ => f64::INFINITY,
    };
    if drift > frame {
        return Err(Kept::Failed("its duration drifted".into()));
    }
    Ok(original.count)
}

/// The PSNR of each plane of one compared frame, from a line of the
/// `psnr` filter's statistics.
fn frame_psnr(line: &str) -> Option<[f64; 3]> {
    let mut planes = [None; 3];
    for field in line.split_whitespace() {
        let Some((key, value)) = field.split_once(':') else {
            continue;
        };
        let plane = match key {
            "psnr_y" => 0,
            "psnr_u" => 1,
            "psnr_v" => 2,
            _ => continue,
        };
        planes[plane] = Some(if value == "inf" {
            f64::INFINITY
        } else {
            value.parse().ok()?
        });
    }
    Some([planes[0]?, planes[1]?, planes[2]?])
}

/// Decodes the result whole, side by side with the original, or its
/// `part`, as the module says: no error, `frames` frames, each close to
/// its original.
pub(crate) fn check_decode(
    request: &Request,
    run: &Run,
    result: &Path,
    video: &Stream,
    frames: u64,
    part: Option<Part>,
) -> Result<(), Kept> {
    let width = COMPARED_WIDTH.min(video.width) / 2 * 2;
    let height = ((f64::from(video.height) * f64::from(width) / f64::from(video.width) / 2.0)
        .round() as u32
        * 2)
    .max(2);
    // Frame n of each side at n seconds: their own time bases differ, and
    // `psnr` pairs frames by time.
    let scaled = format!("scale={width}:{height}:flags=area,settb=1,setpts=N");
    let threads = request.threads.max(1).to_string();
    let mut command = Command::new("ffmpeg");
    command.args([
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-v",
        "error",
        "-xerror",
    ]);
    for (input, part) in [(result, None), (request.source, part)] {
        command.args(LOCAL_FILES);
        command.args(["-threads", &threads, "-noautorotate"]);
        if let Some(part) = part {
            part.input_args(&mut command);
        }
        command.arg("-i").arg(input);
    }
    command.arg("-filter_complex").arg(format!(
        "[0:v:0]{scaled}[made];[1:v:0]{scaled}[original];\
         [made][original]psnr=stats_file=-:eof_action=endall"
    ));
    command.args(["-fps_mode", "passthrough", "-f", "null", "-"]);
    let mut compared = 0_u64;
    let mut worst = f64::INFINITY;
    let mut unreadable = false;
    let errors = run.lines(command, "ffmpeg", &mut |line| {
        if !line.starts_with("n:") {
            return;
        }
        compared += 1;
        match frame_psnr(line) {
            Some(planes) => worst = planes.into_iter().fold(worst, f64::min),
            None => unreadable = true,
        }
        if compared.is_multiple_of(32) {
            let done = compared as f64 / frames.max(1) as f64;
            (request.progress)(ENCODE_SHARE + done.min(1.0) * (1.0 - ENCODE_SHARE));
        }
    })?;
    if let Some(error) = errors.lines().find(|line| !line.trim().is_empty()) {
        return Err(Kept::Failed(format!("decoding it reported: {error}")));
    }
    if unreadable {
        return Err(Kept::Failed(
            "its frame comparison could not be read".into(),
        ));
    }
    if compared != frames {
        return Err(Kept::Failed(format!(
            "it decodes to {compared} frames, the original has {frames}"
        )));
    }
    if worst < MIN_FRAME_PSNR {
        return Err(Kept::Failed(format!(
            "a frame differs from its original ({worst:.1} dB)"
        )));
    }
    Ok(())
}

/// The working folder heavy videos are made in, under the user's cache.
pub fn work_dir() -> std::path::PathBuf {
    gio::glib::user_cache_dir().join("glister").join("reencode")
}

#[cfg(test)]
mod tests;
