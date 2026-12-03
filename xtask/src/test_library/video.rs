// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Short H.264/MP4 clips encoded in process with GStreamer, from frames drawn
//! by [`super::draw`].

use std::path::Path;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use super::draw::Canvas;

/// Encodes `frames` RGB pictures of `width` × `height` at `fps` into an MP4
/// at `path`. A vertical white bar sweeps across so every frame differs.
pub(super) fn encode_mp4(path: &Path, base: &Canvas, frames: u32, fps: u32) -> Result<(), String> {
    let (width, height) = (base.width, base.height);
    let location = path.to_str().ok_or("non-UTF-8 output path")?;
    // One encoder thread per clip: clips are encoded in parallel already.
    let description = format!(
        "appsrc name=src format=time ! videoconvert ! \
         x264enc speed-preset=ultrafast threads=1 key-int-max={fps} ! \
         h264parse ! mp4mux ! filesink location=\"{location}\""
    );
    let pipeline = gst::parse::launch(&description)
        .map_err(|error| format!("GStreamer pipeline: {error} (are gst-plugins-ugly installed?)"))?
        .downcast::<gst::Pipeline>()
        .map_err(|_| "not a pipeline")?;
    let source = pipeline
        .by_name("src")
        .and_then(|element| element.downcast::<gst_app::AppSrc>().ok())
        .ok_or("appsrc missing")?;
    source.set_caps(Some(
        &gst::Caps::builder("video/x-raw")
            .field("format", "RGB")
            .field("width", width as i32)
            .field("height", height as i32)
            .field("framerate", gst::Fraction::new(fps as i32, 1))
            .build(),
    ));

    pipeline
        .set_state(gst::State::Playing)
        .map_err(|error| format!("cannot start encoder: {error}"))?;
    let frame_duration = gst::ClockTime::SECOND / u64::from(fps);
    let bar = (width / 24).max(2);
    for index in 0..frames {
        let mut pixels = base.pixels.clone();
        let left = (width - bar) * index / frames.max(1);
        for row in pixels.chunks_exact_mut(width as usize * 3) {
            row[left as usize * 3..(left + bar) as usize * 3].fill(255);
        }
        let mut buffer = gst::Buffer::from_mut_slice(pixels);
        {
            let buffer = buffer.get_mut().ok_or("buffer not writable")?;
            buffer.set_pts(frame_duration * u64::from(index));
            buffer.set_duration(frame_duration);
        }
        source
            .push_buffer(buffer)
            .map_err(|error| format!("push frame: {error}"))?;
    }
    source
        .end_of_stream()
        .map_err(|error| format!("end of stream: {error}"))?;

    let bus = pipeline.bus().ok_or("pipeline without bus")?;
    let result = match bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(60),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    ) {
        Some(message) => match message.view() {
            gst::MessageView::Error(error) => Err(format!("encoding failed: {}", error.error())),
            _ => Ok(()),
        },
        None => Err("encoding timed out".to_owned()),
    };
    let _ = pipeline.set_state(gst::State::Null);
    result
}
