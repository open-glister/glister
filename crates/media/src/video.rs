// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Video poster frames and metadata with GStreamer, in process, on the
//! calling (worker) thread.
//!
//! The frame comes from a tenth into the clip, capped at five seconds: the
//! first frame is often black or a fade-in. Rotation tags written by phones
//! are applied (`videoflip video-direction=auto`). `playbin` picks the
//! decoder by rank, so VA-API hardware decoders are used when present.
//! Cancelling a poster ends its waits at once and stops its pipeline.
//!
//! The same frame serves the cached thumbnail (`render_poster`), the
//! viewer, at the video's own size ([`decode_video_poster`]), and a video
//! not yet imported, read where it is ([`decode_video_thumbnail`]).
//!
//! Tag suggestions look at more of a video than its poster
//! ([`video_frames`]): a clip moves on from what it opened on. The strip
//! a video is trimmed on shows it from end to end ([`video_strip`]).

use std::path::Path;
use std::sync::OnceLock;

use gio::prelude::CancellableExtManual;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use crate::metadata::{MetadataError, Orientation};
use crate::thumbnail::{
    self, Picture, PictureFormat, THUMBNAIL_SHORT_EDGE, Thumbnail, ThumbnailError,
};

/// Upper bound on each pipeline state change (open, seek).
const STEP_TIMEOUT: gst::ClockTime = gst::ClockTime::from_seconds(15);
const MAX_POSTER_OFFSET: gst::ClockTime = gst::ClockTime::from_seconds(5);
/// [`video_frames`] takes one frame for each such stretch of a video.
const FRAME_INTERVAL: gst::ClockTime = gst::ClockTime::from_seconds(5);
/// The most frames [`video_frames`] takes of one video: a long one is
/// looked at less often, two minutes or two hours cost the same.
const MAX_FRAMES: u64 = 24;

fn init() -> Result<(), ThumbnailError> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| gst::init().map_err(|error| error.to_string()))
        .clone()
        .map_err(ThumbnailError::Decode)
}

fn error(message: impl std::fmt::Display) -> ThumbnailError {
    ThumbnailError::Decode(message.to_string())
}

/// Extracts one representative frame, oriented and downscaled to the cached
/// thumbnail size.
pub(crate) fn render_poster(
    path: &Path,
    cancellable: &gio::Cancellable,
) -> Result<Thumbnail, ThumbnailError> {
    reduced(&poster_sample(path, cancellable)?)
}

/// The frame of `sample` at the cached thumbnail size.
fn reduced(sample: &gst::Sample) -> Result<Thumbnail, ThumbnailError> {
    let frame = packed(sample)?;
    let (width, height) = thumbnail::fit(frame.width, frame.height, THUMBNAIL_SHORT_EDGE);
    Ok(thumbnail::downscale(&frame, width, height))
}

/// Gives `frame` what the video at `path` shows along its length: one
/// frame for every 5 s of it (`FRAME_INTERVAL`), one at least and 24 at
/// most (`MAX_FRAMES`), each oriented, at the cached thumbnail size, in
/// the video's order. A frame is the keyframe at the middle of its
/// stretch, which costs a third of the exact frame (10 to 36 ms against
/// 75 to 110, hardware decoding, 1080p to 4K), in one pipeline for the
/// whole video. A video that cannot seek gives the frame it opens on.
///
/// Nothing is kept of the frames: whoever asks keeps what it made of
/// them.
pub fn video_frames(
    path: &Path,
    cancellable: &gio::Cancellable,
    mut frame: impl FnMut(Thumbnail),
) -> Result<(), ThumbnailError> {
    let (playbin, sink) = pipeline_for(&uri_of(path)?, None)?;
    run(&playbin, cancellable, |bus| {
        frames_from(&playbin, bus, &sink, &frame_count, &mut |_, sample| {
            frame(reduced(sample)?);
            Ok(())
        })
    })
}

/// Gives `frame` the video at `path` from end to end, for the strip it
/// is trimmed on: `count` equal stretches of it, each with its number
/// (from 0) and the keyframe at its middle, oriented, `height` pixels
/// high, in the video's order. Where keyframes are further apart than
/// the stretches, a stretch that would repeat the frame before it is
/// left out: the frame before it stands for it. A video that cannot seek
/// gives the frame it opens on, as stretch 0.
///
/// The pipeline makes the frames small before it converts them, which
/// is what a frame costs beyond its decoding: 12 frames of a minute of
/// 4K HEVC take 0.8 s, against 3.3 s reduced from the video's own size.
pub fn video_strip(
    path: &Path,
    count: u32,
    height: u32,
    cancellable: &gio::Cancellable,
    mut frame: impl FnMut(u32, Thumbnail),
) -> Result<(), ThumbnailError> {
    let (playbin, sink) = pipeline_for(&uri_of(path)?, Some(height))?;
    run(&playbin, cancellable, |bus| {
        frames_from(
            &playbin,
            bus,
            &sink,
            &|_| u64::from(count),
            &mut |index, sample| {
                frame(index as u32, packed(sample)?);
                Ok(())
            },
        )
    })
}

/// Gives `frame` the keyframe at the middle of each of the `count` equal
/// stretches of the video `playbin` plays, with the stretch's number,
/// leaving out a stretch that falls on the keyframe of the one before.
fn frames_from(
    playbin: &gst::Element,
    bus: &gst::Bus,
    sink: &gst_app::AppSink,
    count: &dyn Fn(gst::ClockTime) -> u64,
    frame: &mut dyn FnMut(usize, &gst::Sample) -> Result<(), ThumbnailError>,
) -> Result<(), ThumbnailError> {
    open(playbin, bus)?;
    let pull = || {
        sink.try_pull_preroll(STEP_TIMEOUT)
            .ok_or_else(|| error("no video frame"))
    };
    let times = playbin
        .query_duration::<gst::ClockTime>()
        .map(|duration| frame_times(duration, count(duration)))
        .unwrap_or_default();
    let mut shown = None;
    for (index, time) in times.into_iter().enumerate() {
        if playbin
            .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, time)
            .is_err()
        {
            break;
        }
        wait_for_preroll(bus)?;
        let sample = pull()?;
        // Where keyframes are far apart, two times fall on one keyframe.
        let keyframe = sample.buffer().and_then(gst::BufferRef::pts);
        if shown.is_some() && keyframe == shown {
            continue;
        }
        shown = keyframe.or(Some(time));
        frame(index, &sample)?;
    }
    if shown.is_none() {
        frame(0, &pull()?)?;
    }
    Ok(())
}

/// How many frames [`video_frames`] takes of a video that lasts
/// `duration`.
fn frame_count(duration: gst::ClockTime) -> u64 {
    (duration.nseconds() / FRAME_INTERVAL.nseconds()).clamp(1, MAX_FRAMES)
}

/// The middle of each of the `count` equal stretches of a video that
/// lasts `duration`.
fn frame_times(duration: gst::ClockTime, count: u64) -> Vec<gst::ClockTime> {
    (0..count)
        .map(|index| {
            gst::ClockTime::from_nseconds(duration.nseconds() * (2 * index + 1) / (2 * count))
        })
        .collect()
}

/// The poster frame `render_poster` makes the thumbnail of, oriented, at
/// the video's own size, for the viewer, in the memory GStreamer filled.
/// Cancelling `cancellable` ends the decode at once.
pub fn decode_video_poster(
    path: &Path,
    cancellable: &gio::Cancellable,
) -> Result<Picture, ThumbnailError> {
    let sample = poster_sample(path, cancellable)?;
    let info = frame_info(&sample)?;
    let buffer = sample
        .buffer_owned()
        .ok_or_else(|| error("frame without buffer"))?;
    let map = buffer
        .into_mapped_buffer_readable()
        .map_err(|_| error("unreadable frame"))?;
    let stride = u32::try_from(info.stride()[0]).map_err(error)?;
    if map.len() < stride as usize * info.height() as usize {
        return Err(error("truncated frame"));
    }
    Ok(Picture {
        width: info.width(),
        height: info.height(),
        stride,
        format: PictureFormat::Rgb8,
        bytes: gio::glib::Bytes::from_owned(map),
    })
}

/// The poster frame of the video at `uri`, about `short_edge` pixels on
/// its short side. Any URI GStreamer reads, a phone's `mtp://` through
/// GIO among them: where the source seeks, only what the frame needs is
/// read, the index and the frames from the keyframe before it, not the
/// whole file.
pub fn decode_video_thumbnail(
    uri: &str,
    cancellable: &gio::Cancellable,
    short_edge: u32,
) -> Result<Thumbnail, ThumbnailError> {
    init()?;
    let frame = packed(&poster_sample_at(uri, cancellable)?)?;
    let (width, height) = thumbnail::fit(frame.width, frame.height, short_edge);
    Ok(thumbnail::downscale(&frame, width, height))
}

/// One representative frame of the video at `path`, RGB, oriented, at its
/// own size.
fn poster_sample(
    path: &Path,
    cancellable: &gio::Cancellable,
) -> Result<gst::Sample, ThumbnailError> {
    poster_sample_at(&uri_of(path)?, cancellable)
}

/// The URI of the video file at `path`, for a pipeline.
fn uri_of(path: &Path) -> Result<gst::glib::GString, ThumbnailError> {
    init()?;
    if !path.is_file() {
        return Err(ThumbnailError::Io(std::io::Error::from(
            std::io::ErrorKind::NotFound,
        )));
    }
    // URIs need an absolute path; callers may pass a relative one.
    gst::glib::filename_to_uri(std::path::absolute(path)?, None).map_err(error)
}

/// [`poster_sample`] of the video at `uri`.
fn poster_sample_at(
    uri: &str,
    cancellable: &gio::Cancellable,
) -> Result<gst::Sample, ThumbnailError> {
    let (playbin, sink) = pipeline_for(uri, None)?;
    poster(&playbin, &sink, cancellable)
}

/// A pipeline, not started, that plays the video at `uri` into the sink
/// returned: RGB frames, oriented, at the video's own size or, given a
/// `height`, that high at the video's proportions.
fn pipeline_for(
    uri: &str,
    height: Option<u32>,
) -> Result<(gst::Element, gst_app::AppSink), ThumbnailError> {
    let mut caps = gst::Caps::builder("video/x-raw")
        .field("format", "RGB")
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1));
    if let Some(height) = height {
        caps = caps.field("height", i32::try_from(height).map_err(error)?);
    }
    let sink = gst_app::AppSink::builder()
        .caps(&caps.build())
        .sync(false)
        .build();
    let video_sink = gst::Bin::new();
    let flip = gst::ElementFactory::make("videoflip")
        .property_from_str("video-direction", "auto")
        .build()
        .map_err(error)?;
    let convert = gst::ElementFactory::make("videoconvert")
        .build()
        .map_err(error)?;
    let scale = gst::ElementFactory::make("videoscale")
        .build()
        .map_err(error)?;
    video_sink
        .add_many([&flip, &scale, &convert, sink.upcast_ref()])
        .map_err(error)?;
    // Scaled first: a frame made small costs little to convert.
    gst::Element::link_many([&flip, &scale, &convert, sink.upcast_ref()]).map_err(error)?;
    let pad = flip
        .static_pad("sink")
        .ok_or_else(|| error("videoflip without sink pad"))?;
    video_sink
        .add_pad(&gst::GhostPad::with_target(&pad).map_err(error)?)
        .map_err(error)?;

    let playbin = gst::ElementFactory::make("playbin")
        .property("uri", uri)
        .property("video-sink", &video_sink)
        .property(
            "audio-sink",
            gst::ElementFactory::make("fakesink")
                .build()
                .map_err(error)?,
        )
        .build()
        .map_err(error)?;
    Ok((playbin, sink))
}

/// Takes the poster frame from `pipeline`, whose video ends in `sink`.
fn poster(
    pipeline: &gst::Element,
    sink: &gst_app::AppSink,
    cancellable: &gio::Cancellable,
) -> Result<gst::Sample, ThumbnailError> {
    run(pipeline, cancellable, |bus| {
        poster_from(pipeline, bus, sink)
    })
}

/// Has `take` use `pipeline`, then stops the pipeline, however it ended.
/// Cancelling `cancellable` ends the wait under way.
fn run<T>(
    pipeline: &gst::Element,
    cancellable: &gio::Cancellable,
    take: impl FnOnce(&gst::Bus) -> Result<T, ThumbnailError>,
) -> Result<T, ThumbnailError> {
    let bus = pipeline
        .bus()
        .ok_or_else(|| error("pipeline without bus"))?;
    // Runs on the cancelling thread (now, if already cancelled); the
    // message wakes the bus wait in progress or the next one.
    let waker = bus.clone();
    let handler = cancellable.connect_cancelled(move |_| {
        let _ = waker.post(gst::message::Application::new(gst::Structure::new_empty(
            "glister-cancelled",
        )));
    });
    let result = take(&bus);
    let _ = pipeline.set_state(gst::State::Null);
    if let Some(handler) = handler {
        cancellable.disconnect_cancelled(handler);
    }
    result
}

fn poster_from(
    playbin: &gst::Element,
    bus: &gst::Bus,
    sink: &gst_app::AppSink,
) -> Result<gst::Sample, ThumbnailError> {
    open(playbin, bus)?;
    if let Some(duration) = playbin.query_duration::<gst::ClockTime>() {
        let target = (duration / 10).min(MAX_POSTER_OFFSET);
        if target > gst::ClockTime::ZERO
            && playbin
                .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, target)
                .is_ok()
        {
            wait_for_preroll(bus)?;
        }
    }
    sink.try_pull_preroll(STEP_TIMEOUT)
        .ok_or_else(|| error("no video frame"))
}

fn frame_info(sample: &gst::Sample) -> Result<gstreamer_video::VideoInfo, ThumbnailError> {
    let caps = sample.caps().ok_or_else(|| error("frame without caps"))?;
    gstreamer_video::VideoInfo::from_caps(caps).map_err(error)
}

/// The RGB frame of `sample`, its rows packed.
fn packed(sample: &gst::Sample) -> Result<Thumbnail, ThumbnailError> {
    let info = frame_info(sample)?;
    let buffer = sample
        .buffer()
        .ok_or_else(|| error("frame without buffer"))?;
    let map = buffer.map_readable().map_err(error)?;
    let (width, height) = (info.width(), info.height());
    let row = width as usize * 3;
    let stride = usize::try_from(info.stride()[0]).map_err(error)?;
    let pixels = map
        .chunks(stride)
        .take(height as usize)
        .flat_map(|line| &line[..row])
        .copied()
        .collect::<Vec<u8>>();
    if pixels.len() != row * height as usize {
        return Err(error("truncated frame"));
    }
    Ok(Thumbnail {
        width,
        height,
        pixels,
    })
}

/// Opens the video: the pipeline paused on a first frame.
fn open(playbin: &gst::Element, bus: &gst::Bus) -> Result<(), ThumbnailError> {
    if playbin.set_state(gst::State::Paused).is_err() {
        // What refused is on the bus.
        return Err(bus
            .pop_filtered(&[gst::MessageType::Error])
            .and_then(|message| match message.view() {
                gst::MessageView::Error(failure) => Some(failed(failure.error())),
                _ => None,
            })
            .unwrap_or_else(|| error("cannot open the video")));
    }
    wait_for_preroll(bus)
}

/// What a pipeline's error says of the video: one it could not open or
/// read (GStreamer's resource errors) is no verdict on it, and may be
/// read another time; any other cannot be decoded.
fn failed(failure: gst::glib::Error) -> ThumbnailError {
    if failure.is::<gst::ResourceError>() {
        ThumbnailError::Io(std::io::Error::other(failure))
    } else {
        error(failure)
    }
}

/// Waits until the pipeline reached `PAUSED` with a frame, failed, or was
/// cancelled.
fn wait_for_preroll(bus: &gst::Bus) -> Result<(), ThumbnailError> {
    match bus.timed_pop_filtered(
        STEP_TIMEOUT,
        &[
            gst::MessageType::AsyncDone,
            gst::MessageType::Error,
            gst::MessageType::Application,
        ],
    ) {
        Some(message) => match message.view() {
            gst::MessageView::Error(failure) => Err(failed(failure.error())),
            gst::MessageView::Application(_) => Err(ThumbnailError::Cancelled),
            _ => Ok(()),
        },
        // Not a verdict on the video: it may be read another time.
        None => Err(ThumbnailError::Io(std::io::ErrorKind::TimedOut.into())),
    }
}

/// What a video's container and streams say about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoMetadata {
    /// Stored frame size, before `orientation`.
    pub width: u32,
    pub height: u32,
    /// How to turn the stored frames to show them upright, from the
    /// container's rotation tag (phones record portrait clips this way).
    pub orientation: Orientation,
    pub duration: Option<std::time::Duration>,
    /// When recording started, in Unix seconds: the container's creation
    /// time (MP4 and QuickTime `mvhd`, Matroska `DateUTC`), as GStreamer
    /// reads it. Cameras without a clock write zero: that is none.
    pub created_unix: Option<i64>,
}

/// Reads a video's size, rotation, duration and creation time with GStreamer's
/// discoverer, on the calling (worker) thread. It prerolls the streams but
/// decodes no more than a frame.
pub fn read_video_metadata(path: &Path) -> Result<VideoMetadata, MetadataError> {
    use gstreamer_pbutils::prelude::*;

    init().map_err(|_| MetadataError::UnsupportedFormat)?;
    if !path.is_file() {
        return Err(MetadataError::Io(std::io::Error::from(
            std::io::ErrorKind::NotFound,
        )));
    }
    let uri = gst::glib::filename_to_uri(std::path::absolute(path)?, None)
        .map_err(|_| MetadataError::UnsupportedFormat)?;
    let discoverer = gstreamer_pbutils::Discoverer::new(STEP_TIMEOUT)
        .map_err(|_| MetadataError::UnsupportedFormat)?;
    let info = discoverer
        .discover_uri(&uri)
        .map_err(|_| MetadataError::UnsupportedFormat)?;
    let stream = info
        .video_streams()
        .into_iter()
        .next()
        .ok_or(MetadataError::UnsupportedFormat)?;
    let orientation = stream
        .tags()
        .or_else(|| info.tags())
        .and_then(|tags| {
            tags.get::<gst::tags::ImageOrientation>()
                .map(|value| orientation_from_tag(value.get()))
        })
        .unwrap_or_default();
    Ok(VideoMetadata {
        width: stream.width(),
        height: stream.height(),
        orientation,
        duration: info
            .duration()
            .filter(|duration| !duration.is_zero())
            .map(|duration| std::time::Duration::from_nanos(duration.nseconds())),
        created_unix: info.tags().and_then(|tags| {
            let created = tags.get::<gst::tags::DateTime>()?.get();
            if !created.has_time() {
                return None;
            }
            let unix = created.to_g_date_time().ok()?.to_unix();
            (unix > 0).then_some(unix)
        }),
    })
}

/// GStreamer's `image-orientation` tag: a clockwise rotation, after a
/// horizontal flip for the `flip-` forms.
fn orientation_from_tag(tag: &str) -> Orientation {
    match tag {
        "rotate-90" => Orientation::Rotate90,
        "rotate-180" => Orientation::Rotate180,
        "rotate-270" => Orientation::Rotate270,
        "flip-rotate-0" => Orientation::FlipHorizontal,
        "flip-rotate-90" => Orientation::Transverse,
        "flip-rotate-180" => Orientation::FlipVertical,
        "flip-rotate-270" => Orientation::Transpose,
        _ => Orientation::Normal,
    }
}

#[cfg(test)]
mod tests {
    use gio::prelude::CancellableExt;

    use super::*;

    /// Encodes two seconds of 320 × 240 test pattern, tagged as turned a
    /// quarter clockwise.
    fn rotated_clip(path: &Path) {
        gst::init().expect("GStreamer");
        let pipeline = gst::parse::launch(&format!(
            "videotestsrc num-buffers=30 ! video/x-raw,width=320,height=240,framerate=15/1 ! \
             taginject tags=\"image-orientation=(string)rotate-90\" ! jpegenc ! qtmux ! \
             filesink location=\"{}\"",
            path.display()
        ))
        .expect("pipeline");
        pipeline.set_state(gst::State::Playing).expect("play");
        let bus = pipeline.bus().expect("bus");
        let message = bus
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(30),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("encoded");
        assert!(matches!(message.view(), gst::MessageView::Eos(_)));
        pipeline.set_state(gst::State::Null).expect("stop");
    }

    #[test]
    fn video_metadata_reads_size_rotation_duration_and_creation_time() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("clip.mov");
        rotated_clip(&path);
        // 2024-07-14 09:30:05 UTC.
        let created = 1_720_949_405;
        let mut bytes = std::fs::read(&path).expect("read");
        crate::synthetic::set_mp4_creation_time(&mut bytes, created).expect("mvhd");
        std::fs::write(&path, bytes).expect("write");

        let metadata = read_video_metadata(&path).expect("metadata");

        assert_eq!(metadata.created_unix, Some(created));
        assert_eq!((metadata.width, metadata.height), (320, 240));
        assert_eq!(metadata.orientation, Orientation::Rotate90);
        assert_eq!(
            metadata.duration.map(|duration| duration.as_millis()),
            Some(2000)
        );
    }

    #[test]
    fn the_viewers_poster_is_upright_at_the_videos_own_size() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("clip.mov");
        rotated_clip(&path);

        let poster = decode_video_poster(&path, &gio::Cancellable::new()).expect("a poster frame");

        // Stored 320 × 240, turned a quarter: shown 240 × 320.
        assert_eq!((poster.width, poster.height), (240, 320));
        assert_eq!(poster.format, PictureFormat::Rgb8);
        assert!(poster.stride >= 240 * 3);
        assert!(poster.bytes.len() >= poster.stride as usize * 320);
    }

    #[test]
    fn a_video_given_by_uri_shows_its_poster_upright_at_the_size_asked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("clip.mov");
        rotated_clip(&path);
        let uri = gio::prelude::FileExt::uri(&gio::File::for_path(&path));

        let thumbnail =
            decode_video_thumbnail(&uri, &gio::Cancellable::new(), 120).expect("a thumbnail");

        // Stored 320 × 240, turned a quarter: 120 on its short side.
        assert_eq!((thumbnail.width, thumbnail.height), (120, 160));
    }

    #[test]
    fn a_video_is_looked_at_every_few_seconds_along_it() {
        let seconds = |duration: gst::ClockTime| -> Vec<f64> {
            frame_times(duration, frame_count(duration))
                .iter()
                .map(|time| time.mseconds() as f64 / 1000.0)
                .collect()
        };
        // A short clip: its middle. Then the middle of each 5 s or so.
        assert_eq!(seconds(gst::ClockTime::from_seconds(3)), [1.5]);
        assert_eq!(seconds(gst::ClockTime::from_seconds(12)), [3.0, 9.0]);
        // A long one: 24 frames, evenly spread.
        let hour = seconds(gst::ClockTime::from_seconds(3600));
        assert_eq!(hour.len(), 24);
        assert_eq!((hour[0], hour[1], hour[23]), (75.0, 225.0, 3525.0));
        assert_eq!(seconds(gst::ClockTime::ZERO), [0.0]);
    }

    #[test]
    fn a_videos_frames_are_upright_and_change_with_it() {
        gst::init().expect("GStreamer");
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("clip.mov");
        // Twelve seconds of a ball moving over black, every frame a
        // keyframe, tagged as turned a quarter clockwise.
        let pipeline = gst::parse::launch(&format!(
            "videotestsrc pattern=ball num-buffers=120 ! \
             video/x-raw,width=320,height=240,framerate=10/1 ! \
             taginject tags=\"image-orientation=(string)rotate-90\" ! jpegenc ! qtmux ! \
             filesink location=\"{}\"",
            path.display()
        ))
        .expect("pipeline");
        pipeline.set_state(gst::State::Playing).expect("play");
        let message = pipeline
            .bus()
            .expect("bus")
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(30),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("encoded");
        assert!(matches!(message.view(), gst::MessageView::Eos(_)));
        pipeline.set_state(gst::State::Null).expect("stop");

        let mut frames = Vec::new();
        video_frames(&path, &gio::Cancellable::new(), |frame| frames.push(frame)).expect("frames");

        // One for each 5 s or so: at 3 s and at 9 s.
        assert_eq!(frames.len(), 2);
        assert!(
            frames
                .iter()
                .all(|frame| (frame.width, frame.height) == (240, 320))
        );
        assert_ne!(frames[0].pixels, frames[1].pixels);

        // The strip it is trimmed on: six stretches, numbered, small.
        let mut strip = Vec::new();
        video_strip(&path, 6, 64, &gio::Cancellable::new(), |index, frame| {
            strip.push((index, frame.width, frame.height));
        })
        .expect("strip");
        assert_eq!(
            strip,
            (0..6).map(|index| (index, 48, 64)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_file_that_is_no_video_has_no_frames() {
        let dir = tempfile::tempdir().expect("temp dir");
        let absent = video_frames(
            &dir.path().join("absent.mp4"),
            &gio::Cancellable::new(),
            |_| {},
        );
        assert!(matches!(absent, Err(ThumbnailError::Io(_))));
        let text = dir.path().join("notes.mp4");
        std::fs::write(&text, b"not a video").expect("write");
        let mut frames = 0;
        let read = video_frames(&text, &gio::Cancellable::new(), |_| frames += 1);
        assert!(matches!(read, Err(ThumbnailError::Decode(_))));
        assert_eq!(frames, 0);
        // One that cannot be read now is not said to be undecodable.
        let locked = dir.path().join("locked.mp4");
        std::fs::write(&locked, b"not read").expect("write");
        std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o000))
            .expect("lock");
        let read = video_frames(&locked, &gio::Cancellable::new(), |_| {});
        assert!(matches!(read, Err(ThumbnailError::Io(_))), "{read:?}");
    }

    #[test]
    fn cancelling_a_poster_stops_its_pipeline_at_once() {
        gst::init().expect("GStreamer");
        // A live source never prerolls: without cancellation, the wait
        // would last its full timeout.
        let pipeline = gst::parse::launch("videotestsrc is-live=true ! appsink name=sink")
            .expect("pipeline")
            .downcast::<gst::Bin>()
            .expect("bin");
        let sink = pipeline
            .by_name("sink")
            .expect("sink")
            .downcast::<gst_app::AppSink>()
            .expect("appsink");
        let cancellable = gio::Cancellable::new();
        let cancel = cancellable.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            cancel.cancel();
        });

        let started = std::time::Instant::now();
        let result = poster(pipeline.upcast_ref(), &sink, &cancellable);

        assert!(matches!(result, Err(ThumbnailError::Cancelled)));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(pipeline.current_state(), gst::State::Null);
        canceller.join().expect("canceller");
    }

    #[test]
    fn a_missing_or_foreign_file_is_an_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert!(matches!(
            read_video_metadata(&dir.path().join("absent.mp4")),
            Err(MetadataError::Io(_))
        ));
        let text = dir.path().join("notes.mp4");
        std::fs::write(&text, b"not a video").expect("write");
        assert!(matches!(
            read_video_metadata(&text),
            Err(MetadataError::UnsupportedFormat)
        ));
    }
}
