// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Short H.264/MP4 clips encoded in process with GStreamer, from frames drawn
//! by [`super::draw`].

use std::path::Path;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;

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
    // Raw RGB rows are padded to 4 bytes in GStreamer buffers (a 270 px
    // row is 810 bytes, stored in 812): lay frames out as `info` says.
    let info = gst_video::VideoInfo::builder(gst_video::VideoFormat::Rgb, width, height)
        .fps(gst::Fraction::new(fps as i32, 1))
        .build()
        .map_err(|error| format!("video format: {error}"))?;
    let stride = usize::try_from(info.stride()[0]).map_err(|error| error.to_string())?;
    source.set_caps(Some(&info.to_caps().map_err(|error| error.to_string())?));

    pipeline
        .set_state(gst::State::Playing)
        .map_err(|error| format!("cannot start encoder: {error}"))?;
    let frame_duration = gst::ClockTime::SECOND / u64::from(fps);
    let bar = (width / 24).max(2);
    let row_bytes = width as usize * 3;
    for index in 0..frames {
        let mut pixels = vec![0; info.size()];
        let left = (width - bar) * index / frames.max(1);
        for (row, source_row) in pixels
            .chunks_exact_mut(stride)
            .zip(base.pixels.chunks_exact(row_bytes))
        {
            row[..row_bytes].copy_from_slice(source_row);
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

#[cfg(test)]
mod tests {
    use glister_media::{MediaKind, PoolConfig, ThumbnailCache, ThumbnailPool};

    use super::*;
    use crate::test_library::draw;

    /// Portrait clips have rows that are not a multiple of 4 bytes; their
    /// poster must show the picture, not a blank or sheared frame.
    #[test]
    fn portrait_clip_poster_matches_its_picture() {
        gst::init().expect("GStreamer");
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("portrait.mp4");
        let canvas = draw::picture(270, 480, 7, "12", "2024-06-01");
        encode_mp4(&path, &canvas, 30, 15).expect("encode");

        let (pool, results) = ThumbnailPool::new(
            ThumbnailCache::new(dir.path().join("cache")),
            PoolConfig::default(),
        );
        let _ticket = pool.request("clip", &path, MediaKind::Video, 480);
        let poster = results
            .recv_blocking()
            .expect("result")
            .outcome
            .expect("poster");
        assert_eq!((poster.width, poster.height), (270, 480));
        // Compression and the moving bar differ a little; a blank or
        // misaligned frame differs by far more.
        let difference: u64 = poster
            .pixels
            .chunks_exact(4)
            .zip(canvas.pixels.chunks_exact(3))
            .flat_map(|(a, b)| a[..3].iter().zip(b))
            .map(|(&a, &b)| u64::from(a.abs_diff(b)))
            .sum();
        let mean = difference as f64 / canvas.pixels.len() as f64;
        assert!(mean < 12.0, "mean difference {mean:.1}");
    }
}
