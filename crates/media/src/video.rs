// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Video poster frames with GStreamer, in process, on the calling (worker)
//! thread.
//!
//! The frame comes from a tenth into the clip, capped at five seconds: the
//! first frame is often black or a fade-in. Rotation tags written by phones
//! are applied (`videoflip video-direction=auto`). `playbin` picks the
//! decoder by rank, so VA-API hardware decoders are used when present.

use std::path::Path;
use std::sync::OnceLock;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use crate::thumbnail::{self, THUMBNAIL_SHORT_EDGE, Thumbnail, ThumbnailError};

/// Upper bound on each pipeline state change (open, seek).
const STEP_TIMEOUT: gst::ClockTime = gst::ClockTime::from_seconds(15);
const MAX_POSTER_OFFSET: gst::ClockTime = gst::ClockTime::from_seconds(5);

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
pub(crate) fn render_poster(path: &Path) -> Result<Thumbnail, ThumbnailError> {
    init()?;
    if !path.is_file() {
        return Err(ThumbnailError::Io(std::io::Error::from(
            std::io::ErrorKind::NotFound,
        )));
    }
    // URIs need an absolute path; callers may pass a relative one.
    let uri = gst::glib::filename_to_uri(std::path::absolute(path)?, None).map_err(error)?;
    let sink = gst_app::AppSink::builder()
        .caps(
            &gst::Caps::builder("video/x-raw")
                .field("format", "RGB")
                .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                .build(),
        )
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
        .add_many([&flip, &convert, &scale, sink.upcast_ref()])
        .map_err(error)?;
    gst::Element::link_many([&flip, &convert, &scale, sink.upcast_ref()]).map_err(error)?;
    let pad = flip
        .static_pad("sink")
        .ok_or_else(|| error("videoflip without sink pad"))?;
    video_sink
        .add_pad(&gst::GhostPad::with_target(&pad).map_err(error)?)
        .map_err(error)?;

    let playbin = gst::ElementFactory::make("playbin")
        .property("uri", uri.as_str())
        .property("video-sink", &video_sink)
        .property(
            "audio-sink",
            gst::ElementFactory::make("fakesink")
                .build()
                .map_err(error)?,
        )
        .build()
        .map_err(error)?;
    let result = poster_from(&playbin, &sink);
    let _ = playbin.set_state(gst::State::Null);
    let frame = result?;
    let (width, height) = thumbnail::fit(frame.width, frame.height, THUMBNAIL_SHORT_EDGE);
    Ok(thumbnail::downscale(&frame, width, height))
}

fn poster_from(
    playbin: &gst::Element,
    sink: &gst_app::AppSink,
) -> Result<Thumbnail, ThumbnailError> {
    playbin.set_state(gst::State::Paused).map_err(error)?;
    wait_for_preroll(playbin)?;
    if let Some(duration) = playbin.query_duration::<gst::ClockTime>() {
        let target = (duration / 10).min(MAX_POSTER_OFFSET);
        if target > gst::ClockTime::ZERO
            && playbin
                .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, target)
                .is_ok()
        {
            wait_for_preroll(playbin)?;
        }
    }
    let sample = sink
        .try_pull_preroll(STEP_TIMEOUT)
        .ok_or_else(|| error("no video frame"))?;
    let caps = sample.caps().ok_or_else(|| error("frame without caps"))?;
    let info = gstreamer_video::VideoInfo::from_caps(caps).map_err(error)?;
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

/// Waits until the pipeline reached `PAUSED` with a frame, or failed.
fn wait_for_preroll(playbin: &gst::Element) -> Result<(), ThumbnailError> {
    let bus = playbin.bus().ok_or_else(|| error("pipeline without bus"))?;
    match bus.timed_pop_filtered(
        STEP_TIMEOUT,
        &[gst::MessageType::AsyncDone, gst::MessageType::Error],
    ) {
        Some(message) => match message.view() {
            gst::MessageView::Error(failure) => Err(error(failure.error())),
            _ => Ok(()),
        },
        None => Err(error("timed out")),
    }
}
