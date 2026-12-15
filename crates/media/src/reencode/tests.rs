// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Heavy videos re-encoded: the allowlist, the container, each gate, and
//! what carries over, on clips GStreamer's test sources make. Needs
//! `ffmpeg` and `ffprobe` (Debian package ffmpeg). The encodes run on the
//! processor (`libx265`, `libsvtav1`), so the tests pass without a GPU;
//! [`the_gpu_encoder_passes_the_gates_where_there_is_one`] covers Vulkan
//! HEVC where the GPU has it, and says so where it has not.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use crate::synthetic::{Clip, phone_movie_metadata, set_mp4_creation_time, video_clip};

use super::*;

/// 2024-06-01 12:00 UTC.
const CREATED: i64 = 1_717_243_200;
const LOCATION: &str = "+48.8584+002.2945+035.000/";

/// No minimum: synthetic clips are small.
const ANY_SAVING: SizeGate = SizeGate {
    min_saving: 0,
    max_ratio: 0.9,
};

/// Writes `clip` in `dir` as `name`, with the creation time, location,
/// make and model a phone writes.
fn phone_clip(dir: &Path, name: &str, clip: &Clip) -> PathBuf {
    let path = dir.join(name);
    video_clip(&path, clip).expect("clip");
    let mut bytes = fs::read(&path).expect("read clip");
    set_mp4_creation_time(&mut bytes, CREATED).expect("dated");
    fs::write(&path, bytes).expect("write clip");
    movie::append_to_movie(
        &path,
        &phone_movie_metadata(
            LOCATION,
            "Glister",
            "Test Phone",
            &[
                ("com.apple.quicktime.make", "Glister"),
                ("com.apple.quicktime.model", "Test Phone"),
                ("com.apple.quicktime.location.ISO6709", LOCATION),
            ],
        ),
    )
    .expect("metadata");
    path
}

fn request<'a>(
    source: &'a Path,
    encoder: Encoder,
    rescaling: VideoRescaling,
    work_dir: &'a Path,
    cancel: &'a AtomicBool,
    progress: &'a dyn Fn(f64),
) -> Request<'a> {
    Request {
        source,
        rescaling,
        encoder,
        size_gate: ANY_SAVING,
        work_dir,
        cancel,
        threads: 2,
        progress,
    }
}

fn no_progress(_: f64) {}

fn run(cancel: &AtomicBool) -> Run<'_> {
    Run { cancel }
}

/// `source` remuxed by ffmpeg into `output` with `arguments` between the
/// input and the output, for the gates to judge.
fn ffmpeg(source: &Path, before: &[&str], arguments: &[&str], output: &Path) {
    let status = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y"])
        .args(before)
        .arg("-i")
        .arg(source)
        .args(arguments)
        .arg(output)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "ffmpeg {arguments:?}");
}

/// Whether nothing but `keep` is left in `dir`.
fn only(dir: &Path, keep: &[&Path]) -> bool {
    fs::read_dir(dir)
        .expect("listed")
        .all(|entry| keep.contains(&entry.expect("entry").path().as_path()))
}

#[test]
fn hevc_keeps_audio_rotation_and_metadata() {
    let dir = tempfile::tempdir().expect("dir");
    let source = phone_clip(
        dir.path(),
        "phone.mp4",
        &Clip {
            orientation: Some("rotate-90"),
            ..Clip::default()
        },
    );
    let cancel = AtomicBool::new(false);
    let reached = std::cell::Cell::new(0.0_f64);
    let progress = |done: f64| {
        assert!(done >= reached.get(), "progress goes forward");
        reached.set(done);
    };
    let made = reencode(&request(
        &source,
        Encoder::X265,
        VideoRescaling::default(),
        dir.path(),
        &cancel,
        &progress,
    ))
    .expect("re-encoded");
    assert!((reached.get() - 1.0).abs() < f64::EPSILON);
    assert!(made.file.to_string_lossy().ends_with(".mp4"));
    assert!(made.size < made.original_size);

    let checked = run(&cancel);
    let (before, after) = (
        probe(&source, &checked).expect("probe"),
        probe(&made.file, &checked).expect("probe"),
    );
    assert_eq!(after.streams[0].codec, "hevc");
    assert_eq!(
        (after.streams[0].width, after.streams[0].height),
        (320, 240)
    );
    assert_eq!(after.streams[0].rotation, Some([0, 65536, -65536, 0]));
    assert_eq!(after.streams[1].codec, "aac");
    for key in [
        "creation_time",
        "location",
        "make",
        "model",
        "com_apple_quicktime_make",
        "com_apple_quicktime_location_ISO6709",
    ] {
        assert!(before.tags.contains_key(key), "the clip states {key}");
        assert_eq!(before.tags.get(key), after.tags.get(key), "{key} carried");
    }
    assert_eq!(after.tags["creation_time"], "2024-06-01T12:00:00.000000Z");
    let (original, result) = (
        movie::metadata_of(&source).expect("read"),
        movie::metadata_of(&made.file).expect("read"),
    );
    assert_eq!(original, result, "times, matrix and metadata boxes");

    // The audio, packet for packet.
    let hashes = |path: &Path| packets(path, 1, true, &checked).expect("packets");
    assert_eq!(hashes(&source), hashes(&made.file));

    // Dropping the result removes it.
    let file = made.file.to_path_buf();
    drop(made);
    assert!(!file.exists());
}

#[test]
fn apples_timed_metadata_tracks_are_left_out() {
    let dir = tempfile::tempdir().expect("dir");
    let source = dir.path().join("iphone.mov");
    crate::synthetic::with_timed_metadata(
        &phone_clip(dir.path(), "phone.mp4", &Clip::default()),
        &source,
    );
    let cancel = AtomicBool::new(false);
    let checked = run(&cancel);
    let tags = |file: &Path| -> Vec<String> {
        probe(file, &checked)
            .expect("probe")
            .streams
            .into_iter()
            .map(|stream| stream.tag)
            .collect()
    };
    assert_eq!(tags(&source), ["avc1", "mp4a", "mebx"]);
    // AV1 goes in MP4, which holds no stream of an unknown kind.
    for (encoder, video) in [(Encoder::X265, "hvc1"), (Encoder::SvtAv1, "av01")] {
        let made = reencode(&request(
            &source,
            encoder,
            VideoRescaling::default(),
            dir.path(),
            &cancel,
            &no_progress,
        ))
        .expect("re-encoded");
        assert_eq!(tags(&made.file), [video, "mp4a"]);
    }
}

#[test]
fn a_box_a_re_encode_would_lose_skips_the_video() {
    let dir = tempfile::tempdir().expect("dir");
    let source = phone_clip(dir.path(), "phone.mp4", &Clip::default());
    // An XMP packet, at the top of the file.
    let mut bytes = fs::read(&source).expect("read");
    bytes.extend_from_slice(&[0, 0, 0, 24]);
    bytes.extend_from_slice(b"uuid");
    bytes.extend_from_slice(&[0xBE; 16]);
    fs::write(&source, bytes).expect("write");
    let cancel = AtomicBool::new(false);
    let kept = reencode(&request(
        &source,
        Encoder::X265,
        VideoRescaling::default(),
        dir.path(),
        &cancel,
        &no_progress,
    ))
    .expect_err("kept");
    assert!(matches!(kept, Kept::Refused(_)), "{kept}");
    assert!(kept.to_string().contains("uuid"), "{kept}");
    assert!(only(dir.path(), &[&source]));
}

#[test]
fn av1_scales_down_to_the_cap_and_never_up() {
    let dir = tempfile::tempdir().expect("dir");
    let cancel = AtomicBool::new(false);
    let checked = run(&cancel);
    let capped = VideoRescaling {
        codec: VideoCodec::Av1,
        max_short_side: Some(720),
        ..VideoRescaling::default()
    };
    for (width, height, expected) in [(1280, 960, (960, 720)), (320, 240, (320, 240))] {
        let source = phone_clip(
            dir.path(),
            &format!("{width}.mp4"),
            &Clip {
                width,
                height,
                frames: 30,
                ..Clip::default()
            },
        );
        let made = reencode(&request(
            &source,
            Encoder::SvtAv1,
            capped,
            dir.path(),
            &cancel,
            &no_progress,
        ))
        .expect("re-encoded");
        let video = &probe(&made.file, &checked).expect("probe").streams[0];
        assert_eq!(video.codec, "av1");
        assert_eq!((video.width, video.height), expected);
    }
}

#[test]
fn quicktime_pcm_audio_keeps_its_container_for_hevc_only() {
    let dir = tempfile::tempdir().expect("dir");
    let source = phone_clip(
        dir.path(),
        "camera.mov",
        &Clip {
            pcm: true,
            muxer: "qtmux",
            ..Clip::default()
        },
    );
    let cancel = AtomicBool::new(false);
    let checked = run(&cancel);
    let made = reencode(&request(
        &source,
        Encoder::X265,
        VideoRescaling::default(),
        dir.path(),
        &cancel,
        &no_progress,
    ))
    .expect("re-encoded");
    assert!(made.file.to_string_lossy().ends_with(".mov"));
    let result = probe(&made.file, &checked).expect("probe");
    assert_eq!(result.streams[1].codec, "pcm_s16le");
    assert_eq!(
        result.tags.get("location"),
        Some(&LOCATION.to_owned()),
        "location carried"
    );

    // AV1 goes in MP4 only, which keeps no PCM: skipped.
    let av1 = reencode(&request(
        &source,
        Encoder::SvtAv1,
        VideoRescaling {
            codec: VideoCodec::Av1,
            ..VideoRescaling::default()
        },
        dir.path(),
        &cancel,
        &no_progress,
    ));
    assert!(matches!(av1, Err(Kept::Refused(_))), "{av1:?}");
}

#[test]
fn too_little_saved_is_kept_and_cleaned_up() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    let source = phone_clip(dir.path(), "short.mp4", &Clip::default());
    let cancel = AtomicBool::new(false);
    let outcome = reencode(&Request {
        size_gate: SizeGate::PLAN,
        ..request(
            &source,
            Encoder::X265,
            VideoRescaling::default(),
            work.path(),
            &cancel,
            &no_progress,
        )
    });
    assert!(
        matches!(outcome, Err(Kept::TooSmall { original, result }) if result < original),
        "{outcome:?}"
    );
    assert!(only(work.path(), &[]));
}

#[test]
fn a_cancel_stops_the_encode_and_leaves_nothing() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    let source = phone_clip(dir.path(), "clip.mp4", &Clip::default());
    let cancel = AtomicBool::new(false);
    // Cancelled as soon as the encode starts.
    let progress = |_: f64| cancel.store(true, Ordering::Relaxed);
    let outcome = reencode(&request(
        &source,
        Encoder::X265,
        VideoRescaling::default(),
        work.path(),
        &cancel,
        &progress,
    ));
    assert!(matches!(outcome, Err(Kept::Cancelled)), "{outcome:?}");
    assert!(only(work.path(), &[]));
}

/// The audio gate on copies ffmpeg made: passes a copy, fails the audio
/// re-encoded or moved by a fraction of a second.
#[test]
fn the_audio_gate_passes_a_copy_and_fails_any_change() {
    let dir = tempfile::tempdir().expect("dir");
    let source = phone_clip(dir.path(), "clip.mp4", &Clip::default());
    let cancel = AtomicBool::new(false);
    let checked = run(&cancel);
    let original = probe(&source, &checked).expect("probe");
    let video = allowed_video(&original).expect("video").clone();
    let judged = |name: &str, before: &[&str], arguments: &[&str]| {
        let output = dir.path().join(name);
        ffmpeg(&source, before, arguments, &output);
        let result = probe(&output, &checked).expect("probe");
        check_packets(&source, &output, &original, &result, &video, &checked)
    };

    assert_eq!(
        judged("copy.mp4", &[], &["-map", "0", "-c", "copy"]),
        Ok(60)
    );
    let reencoded = judged(
        "aac.mp4",
        &[],
        &["-map", "0", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k"],
    );
    assert!(
        matches!(&reencoded, Err(Kept::Failed(why)) if why.contains("audio")),
        "{reencoded:?}"
    );
    // The same packets, a fifth of a second late: six frames.
    let output = dir.path().join("late.mp4");
    let status = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(&source)
        .args(["-itsoffset", "0.2", "-i"])
        .arg(&source)
        .args(["-map", "0:v", "-map", "1:a", "-c", "copy"])
        .arg(&output)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
    let result = probe(&output, &checked).expect("probe");
    let late = check_packets(&source, &output, &original, &result, &video, &checked);
    assert!(
        matches!(&late, Err(Kept::Failed(why)) if why.contains("audio stream's timing")),
        "{late:?}"
    );
}

/// The decode gate on results ffmpeg made: passes an intact encode, fails
/// one frame painted green or grey, as broken hardware encodes come out.
#[test]
fn the_decode_gate_fails_a_green_or_grey_frame() {
    let dir = tempfile::tempdir().expect("dir");
    let source = phone_clip(dir.path(), "clip.mp4", &Clip::default());
    let cancel = AtomicBool::new(false);
    let checked = run(&cancel);
    let original = probe(&source, &checked).expect("probe");
    let video = allowed_video(&original).expect("video").clone();
    let progress = no_progress;
    let judge = request(
        &source,
        Encoder::X265,
        VideoRescaling::default(),
        dir.path(),
        &cancel,
        &progress,
    );
    let judged = |name: &str, filter: &str| {
        let output = dir.path().join(name);
        ffmpeg(
            &source,
            &[],
            &[
                "-map",
                "0",
                "-c",
                "copy",
                "-c:v",
                "libx265",
                "-crf",
                "20",
                "-x265-params",
                "log-level=error",
                "-vf",
                filter,
            ],
            &output,
        );
        check_decode(&judge, &checked, &output, &video, 60, None)
    };
    assert_eq!(judged("intact.mp4", "null"), Ok(()));
    for (name, colour) in [("green.mp4", "0x00FF00"), ("grey.mp4", "0x808080")] {
        let painted = judged(
            name,
            &format!("drawbox=x=0:y=0:w=iw:h=ih:color={colour}:t=fill:enable='eq(n,30)'"),
        );
        assert!(
            matches!(&painted, Err(Kept::Failed(why)) if why.contains("differs")),
            "{name}: {painted:?}"
        );
    }
    // A frame short.
    let output = dir.path().join("short.mp4");
    ffmpeg(
        &source,
        &[],
        &["-map", "0", "-c", "copy", "-frames:v", "59"],
        &output,
    );
    let short = check_decode(&judge, &checked, &output, &video, 60, None);
    assert!(
        matches!(&short, Err(Kept::Failed(why)) if why.contains("decodes to 59 frames")),
        "{short:?}"
    );
}

#[test]
fn the_gpu_encoder_passes_the_gates_where_there_is_one() {
    if encoder_for(VideoCodec::Hevc) != Encoder::HevcVulkan {
        eprintln!("SKIPPED: no Vulkan HEVC encoder here; libx265 is used instead");
        return;
    }
    let dir = tempfile::tempdir().expect("dir");
    let source = phone_clip(
        dir.path(),
        "phone.mp4",
        &Clip {
            width: 640,
            height: 480,
            orientation: Some("rotate-270"),
            ..Clip::default()
        },
    );
    let cancel = AtomicBool::new(false);
    let made = reencode(&request(
        &source,
        Encoder::HevcVulkan,
        VideoRescaling::default(),
        dir.path(),
        &cancel,
        &no_progress,
    ))
    .expect("re-encoded");
    assert_eq!(
        movie::metadata_of(&source).expect("read"),
        movie::metadata_of(&made.file).expect("read")
    );
}

/// A probed stream.
fn stream(kind: &str, codec: &str) -> Stream {
    Stream {
        kind: kind.to_owned(),
        codec: codec.to_owned(),
        width: 1920,
        height: 1080,
        pixel_format: "yuv420p".to_owned(),
        ..Stream::default()
    }
}

fn probed(format: &str, streams: Vec<Stream>) -> Probe {
    Probe {
        format: format.to_owned(),
        streams,
        ..Probe::default()
    }
}

#[test]
fn the_container_keeps_every_stream_as_it_is_or_the_video_is_skipped() {
    const ISO: &str = "mov,mp4,m4a,3gp,3g2,mj2";
    let mp4 = Path::new("clip.mp4");
    let mov = Path::new("clip.MOV");
    let mkv = Path::new("clip.mkv");
    let video = || stream("video", "h264");
    let with = |format, others: &[(&str, &str)]| {
        let mut streams = vec![video()];
        streams.extend(others.iter().map(|(kind, codec)| stream(kind, codec)));
        probed(format, streams)
    };
    let (hevc, av1) = (Encoder::X265, Encoder::SvtAv1);

    let aac = with(ISO, &[("audio", "aac"), ("audio", "ac3")]);
    assert_eq!(container(mov, &aac, av1), Ok(Container::Mp4));
    let pcm = with(ISO, &[("audio", "pcm_s16le"), ("data", "")]);
    assert_eq!(container(mov, &pcm, hevc), Ok(Container::QuickTime));
    assert!(matches!(container(mov, &pcm, av1), Err(Kept::Refused(_))));
    assert!(matches!(container(mp4, &pcm, hevc), Err(Kept::Refused(_))));
    let dts = with(ISO, &[("audio", "dts")]);
    assert!(matches!(container(mov, &dts, hevc), Err(Kept::Refused(_))));
    let subtitled = with("matroska,webm", &[("audio", "dts"), ("subtitle", "ass")]);
    assert_eq!(container(mkv, &subtitled, av1), Ok(Container::Matroska));
    assert!(matches!(
        container(mp4, &subtitled, av1),
        Err(Kept::Refused(_))
    ));
}

#[test]
fn only_plain_eight_bit_progressive_video_is_re_encoded() {
    assert!(allowed_video(&probed("mp4", vec![stream("video", "h264")])).is_ok());
    let refused = |change: fn(&mut Stream)| {
        let mut video = stream("video", "h264");
        change(&mut video);
        matches!(
            allowed_video(&probed("mp4", vec![video])),
            Err(Kept::Refused(_))
        )
    };
    assert!(refused(|video| video.pixel_format = "yuv420p10le".into()));
    assert!(refused(|video| video.transfer = "smpte2084".into()));
    assert!(refused(|video| video.transfer = "arib-std-b67".into()));
    assert!(refused(|video| video.field_order = "tt".into()));
    assert!(refused(|video| video.attached_picture = true));
    assert!(refused(|video| video.width = 0));
    let two = probed(
        "mp4",
        vec![stream("video", "h264"), stream("video", "h264")],
    );
    assert!(matches!(allowed_video(&two), Err(Kept::Refused(_))));
}

#[test]
fn a_fact_the_result_lost_or_changed_fails_the_metadata_gate() {
    let tagged = |tags: &[(&str, &str)]| Probe {
        tags: tags
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        ..Probe::default()
    };
    let original = tagged(&[
        ("creation_time", "2024-06-01T12:00:00.000000Z"),
        ("com_apple_quicktime_location_ISO6709", LOCATION),
        ("encoder", "Lavf"),
    ]);
    let mut same = original.clone();
    same.tags.insert("encoder".into(), "other".into());
    assert_eq!(check_metadata(&original, &same), Ok(()));
    for key in ["creation_time", "com_apple_quicktime_location_ISO6709"] {
        let mut lost = original.clone();
        lost.tags.remove(key);
        assert!(matches!(
            check_metadata(&original, &lost),
            Err(Kept::Failed(_))
        ));
        let mut changed = original.clone();
        changed.tags.insert(key.to_owned(), "0".into());
        assert!(matches!(
            check_metadata(&original, &changed),
            Err(Kept::Failed(_))
        ));
    }
}

#[test]
fn the_size_gate_needs_both_the_saving_and_the_ratio() {
    const MB: u64 = 1_000_000;
    assert!(SizeGate::PLAN.passes(400 * MB, 300 * MB));
    // 75 % exactly, saving 100 MB.
    assert!(SizeGate::PLAN.passes(400 * MB, 300 * MB));
    assert!(!SizeGate::PLAN.passes(400 * MB, 301 * MB));
    // 50 %, but 90 MB saved.
    assert!(!SizeGate::PLAN.passes(180 * MB, 90 * MB));
}

#[test]
fn psnr_statistics_and_progress_lines_are_read() {
    assert_eq!(
        frame_psnr("n:1 mse_avg:0.5 mse_y:0.4 psnr_avg:51.1 psnr_y:52.0 psnr_u:inf psnr_v:48.5"),
        Some([52.0, f64::INFINITY, 48.5])
    );
    assert_eq!(frame_psnr("n:1 psnr_y:52.0"), None);
    assert_eq!(reached("out_time_us=1500000", Some(3.0)), Some(0.5));
    assert_eq!(reached("out_time_us=N/A", Some(3.0)), None);
    assert_eq!(reached("progress=end", Some(3.0)), None);
}

#[test]
fn a_box_whose_size_is_impossible_is_refused() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("odd.mp4");
    // A 64-bit size smaller than its own 16-byte header, then one that
    // wraps around the end of the file.
    for size in [9_u64, u64::MAX - 7] {
        let mut bytes = b"\0\0\0\x08free\0\0\0\x01free".to_vec();
        bytes.extend(size.to_be_bytes());
        bytes.extend([0; 16]);
        std::fs::write(&file, &bytes).expect("write");
        let read = movie::metadata_of(&file);
        assert!(
            read.is_err_and(|error| error.kind() == std::io::ErrorKind::InvalidData),
            "size {size}"
        );
    }
}
