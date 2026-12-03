// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `cargo xtask test-library [--count N] [--out DIR]`: a deterministic
//! synthetic photo and video library for development and measurement, so
//! no one ever needs the maintainer's real pictures.
//!
//! Layout: `Year/Month/Day/GLS_000123.jpg` (photos, numbered oldest first)
//! and `GLS_V00012.mp4` (videos), plus `manifest.json` listing each file
//! with the metadata it was written with (for the synthetic Shotwell
//! database generator and for tests). Each picture shows its number in
//! large digits and its date below, upright once the EXIF orientation is
//! applied.

mod draw;
mod plan;
mod video;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use glister_media::metadata::{CaptureTime, Orientation, PhotoMetadata};
use glister_media::synthetic;
use serde::Serialize;

use plan::{FileFormat, Kind, PlannedItem};

const DEFAULT_COUNT: usize = 50_000;
/// Marks a directory as generated, so regeneration may delete it.
const MARKER: &str = ".glister-test-library";
const MANIFEST: &str = "manifest.json";

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let mut count = DEFAULT_COUNT;
    let mut out = crate::workspace_root().join("test-library");
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--count" => {
                count = args
                    .next()
                    .and_then(|value| value.parse().ok())
                    .filter(|&count| count > 0)
                    .ok_or("--count needs a positive number")?;
            }
            "--out" => out = PathBuf::from(args.next().ok_or("--out needs a directory")?),
            other => return Err(format!("test-library: unknown argument `{other}`")),
        }
    }
    // `--out ""` must not mean the current directory; an absolute path also
    // makes the messages below unambiguous.
    if out.as_os_str().is_empty() {
        return Err("--out needs a directory".to_owned());
    }
    let out = std::path::absolute(&out).map_err(|error| format!("{}: {error}", out.display()))?;
    prepare_output(&out)?;
    gstreamer::init().map_err(|error| format!("GStreamer: {error}"))?;

    let started = Instant::now();
    let items = plan::plan(count);
    let motion_video = motion_video(&out)?;
    let mut folders: Vec<&str> = items
        .iter()
        .filter_map(|item| {
            item.relative_path
                .rsplit_once('/')
                .map(|(folder, _)| folder)
        })
        .collect();
    folders.dedup();
    for folder in folders {
        fs::create_dir_all(out.join(folder)).map_err(|error| format!("{folder}: {error}"))?;
    }

    let sizes = generate(&items, &out, &motion_video)?;
    write_manifest(&out, &items, &sizes)?;

    let elapsed = started.elapsed();
    let photos = items
        .iter()
        .filter(|item| matches!(item.kind, Kind::Photo(_)))
        .count();
    let bytes: u64 = sizes.iter().sum();
    println!(
        "test-library: {photos} photos and {} videos ({:.1} GB) in {:.1} s ({:.0} items/s) at {}",
        items.len() - photos,
        bytes as f64 / 1e9,
        elapsed.as_secs_f64(),
        items.len() as f64 / elapsed.as_secs_f64(),
        out.display()
    );
    Ok(())
}

/// Uses an empty or absent directory, or replaces an earlier generated one.
/// Never deletes a directory this task did not create.
fn prepare_output(out: &Path) -> Result<(), String> {
    if out.join(MARKER).is_file() {
        fs::remove_dir_all(out)
            .map_err(|error| format!("cannot clear {}: {error}", out.display()))?;
    } else {
        let is_empty = match fs::read_dir(out) {
            Ok(mut entries) => entries.next().is_none(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => return Err(format!("{}: {error}", out.display())),
        };
        if !is_empty {
            return Err(format!(
                "{} is not empty and is not a generated test library",
                out.display()
            ));
        }
    }
    fs::create_dir_all(out).map_err(|error| format!("{}: {error}", out.display()))?;
    fs::write(out.join(MARKER), b"").map_err(|error| format!("{}: {error}", out.display()))
}

/// The clip appended to Motion Photos.
fn motion_video(out: &Path) -> Result<Vec<u8>, String> {
    let path = out.join(".motion-photo.mp4");
    let canvas = draw::picture(160, 120, 7, "0", "");
    video::encode_mp4(&path, &canvas, 15, 15)?;
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    fs::remove_file(&path).map_err(|error| error.to_string())?;
    Ok(bytes)
}

/// Writes every item on all cores; returns each file's size.
fn generate(items: &[PlannedItem], out: &Path, motion_video: &[u8]) -> Result<Vec<u64>, String> {
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let sizes: Vec<AtomicUsize> = items.iter().map(|_| AtomicUsize::new(0)).collect();
    let first_error = Mutex::new(None);
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while !failed.load(Ordering::Relaxed) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else { break };
                    match write_item(item, out, motion_video) {
                        Ok(size) => sizes[index].store(size as usize, Ordering::Relaxed),
                        Err(error) => {
                            failed.store(true, Ordering::Relaxed);
                            let mut first = first_error.lock().expect("error lock");
                            first.get_or_insert(format!("{}: {error}", item.relative_path));
                        }
                    }
                    let finished = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if finished.is_multiple_of(5000) {
                        println!(
                            "test-library: {finished}/{} after {:.0} s",
                            items.len(),
                            started.elapsed().as_secs_f64()
                        );
                    }
                }
            });
        }
    });
    if let Some(error) = first_error
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        return Err(error);
    }
    Ok(sizes
        .into_iter()
        .map(|size| size.into_inner() as u64)
        .collect())
}

fn write_item(item: &PlannedItem, out: &Path, motion_video: &[u8]) -> Result<u64, String> {
    let path = out.join(&item.relative_path);
    let caption = date_caption(item);
    match &item.kind {
        Kind::Photo(photo) => {
            let metadata = &photo.metadata;
            let canvas = stored_canvas(metadata, item.seed, &item.number.to_string(), &caption);
            let bytes = match photo.format {
                FileFormat::Jpeg => synthetic::jpeg(
                    &canvas.pixels,
                    to_u16(canvas.width)?,
                    to_u16(canvas.height)?,
                    metadata,
                    metadata.capture_modes.motion_photo.then_some(motion_video),
                ),
                FileFormat::Png => {
                    synthetic::png(&canvas.pixels, canvas.width, canvas.height, metadata)
                }
                FileFormat::Tiff => {
                    synthetic::tiff(&canvas.pixels, canvas.width, canvas.height, metadata)
                }
            }
            .map_err(|error| error.to_string())?;
            fs::write(&path, &bytes).map_err(|error| error.to_string())?;
        }
        Kind::Video(plan) => {
            let canvas = draw::picture(
                plan.width,
                plan.height,
                item.seed,
                &item.number.to_string(),
                &caption,
            );
            video::encode_mp4(&path, &canvas, plan.frames, plan.fps)?;
            // The muxer stamps the time it ran: the clip gets its own.
            let mut bytes = fs::read(&path).map_err(|error| error.to_string())?;
            synthetic::set_mp4_creation_time(&mut bytes, video_instant(item.time))
                .map_err(|error| error.to_string())?;
            fs::write(&path, &bytes).map_err(|error| error.to_string())?;
        }
    }
    let file = fs::File::options()
        .write(true)
        .open(&path)
        .map_err(|error| error.to_string())?;
    file.set_modified(file_time(item))
        .map_err(|error| error.to_string())?;
    Ok(file.metadata().map_err(|error| error.to_string())?.len())
}

fn to_u16(value: u32) -> Result<u16, String> {
    u16::try_from(value).map_err(|_| format!("{value} px is too large for JPEG"))
}

/// The date under the number: the capture date, or dashes when undated.
fn date_caption(item: &PlannedItem) -> String {
    let dated = match &item.kind {
        Kind::Photo(photo) => photo.metadata.captured.is_some(),
        Kind::Video(_) => true,
    };
    if dated {
        let time = item.time;
        format!("{:04}-{:02}-{:02}", time.year, time.month, time.day)
    } else {
        "----------".to_owned()
    }
}

/// Draws the picture upright at its display size, then turns it into the
/// stored pixel order its orientation tag undoes.
fn stored_canvas(metadata: &PhotoMetadata, seed: u64, label: &str, caption: &str) -> draw::Canvas {
    let (width, height) = metadata.display_size();
    let upright = draw::picture(width, height, seed, label, caption);
    match metadata.orientation {
        // Displayed after a quarter turn clockwise: stored a quarter turn
        // counter-clockwise.
        Orientation::Rotate90 => upright.rotated_quarter(false),
        Orientation::Rotate270 => upright.rotated_quarter(true),
        Orientation::Rotate180 => upright.rotated_half_turn(),
        _ => upright,
    }
}

/// When a clip planned at the wall-clock `time` started, in Unix seconds:
/// the clips are recorded in Paris.
fn video_instant(time: CaptureTime) -> i64 {
    plan::days_from_civil(time.year, time.month, time.day) * 86_400
        + i64::from(time.hour) * 3600
        + i64::from(time.minute) * 60
        + i64::from(time.second)
        - i64::from(plan::paris_offset(time)) * 60
}

/// The shot's wall-clock time, as UTC when no offset is known.
fn file_time(item: &PlannedItem) -> SystemTime {
    let time = item.time;
    let offset = match &item.kind {
        Kind::Photo(photo) => photo
            .metadata
            .captured
            .and_then(|time| time.utc_offset_minutes),
        Kind::Video(_) => None,
    };
    let seconds = plan::days_from_civil(time.year, time.month, time.day) * 86_400
        + i64::from(time.hour) * 3600
        + i64::from(time.minute) * 60
        + i64::from(time.second)
        - i64::from(offset.unwrap_or(0)) * 60;
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds.max(0) as u64)
}

#[derive(Serialize)]
struct ManifestGps {
    latitude: f64,
    longitude: f64,
    altitude_m: Option<f64>,
}

/// One file as written. `captured` is ISO 8601 local time with the UTC
/// offset when the file states one (a clip states its instant: it is given
/// with the Paris offset); `file_time` is the local wall-clock time also
/// used for the folder and the file's modification time.
#[derive(Serialize)]
struct ManifestItem<'a> {
    path: &'a str,
    kind: &'static str,
    number: u32,
    event: u32,
    format: &'static str,
    width: u32,
    height: u32,
    orientation: u16,
    captured: Option<String>,
    file_time: String,
    camera_make: Option<&'a str>,
    camera_model: Option<&'a str>,
    lens: Option<&'a str>,
    f_number: Option<f64>,
    exposure_time: Option<String>,
    iso: Option<u32>,
    focal_length_mm: Option<f64>,
    focal_length_35mm: Option<u16>,
    gps: Option<ManifestGps>,
    title: Option<&'a str>,
    comment: Option<&'a str>,
    ultra_hdr: bool,
    motion_photo: bool,
    panorama: bool,
    duration_ms: Option<u32>,
    bytes: u64,
}

fn write_manifest(out: &Path, items: &[PlannedItem], sizes: &[u64]) -> Result<(), String> {
    let photos = items
        .iter()
        .filter(|item| matches!(item.kind, Kind::Photo(_)))
        .count();
    let path = out.join(MANIFEST);
    let file = fs::File::create(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut writer = std::io::BufWriter::new(file);
    let io = |error: std::io::Error| error.to_string();
    write!(
        writer,
        "{{\"version\":1,\"photos\":{photos},\"videos\":{},\"items\":[",
        items.len() - photos
    )
    .map_err(io)?;
    for (index, (item, &bytes)) in items.iter().zip(sizes).enumerate() {
        let record = manifest_item(item, bytes);
        writer
            .write_all(if index == 0 { b"\n" } else { b",\n" })
            .map_err(io)?;
        serde_json::to_writer(&mut writer, &record).map_err(|error| error.to_string())?;
    }
    writer.write_all(b"\n]}\n").map_err(io)?;
    writer.flush().map_err(io)
}

fn manifest_item(item: &PlannedItem, bytes: u64) -> ManifestItem<'_> {
    let file_time = iso_time(CaptureTime {
        nanosecond: 0,
        utc_offset_minutes: None,
        ..item.time
    });
    let mut record = ManifestItem {
        path: &item.relative_path,
        kind: "video",
        number: item.number,
        event: item.event,
        format: "mp4",
        width: 0,
        height: 0,
        orientation: 1,
        captured: None,
        file_time,
        camera_make: None,
        camera_model: None,
        lens: None,
        f_number: None,
        exposure_time: None,
        iso: None,
        focal_length_mm: None,
        focal_length_35mm: None,
        gps: None,
        title: None,
        comment: None,
        ultra_hdr: false,
        motion_photo: false,
        panorama: false,
        duration_ms: None,
        bytes,
    };
    match &item.kind {
        Kind::Video(video) => {
            record.width = video.width;
            record.height = video.height;
            record.duration_ms = Some(video.frames * 1000 / video.fps);
            record.captured = Some(iso_time(CaptureTime {
                nanosecond: 0,
                utc_offset_minutes: Some(plan::paris_offset(item.time)),
                ..item.time
            }));
        }
        Kind::Photo(photo) => {
            let metadata = &photo.metadata;
            record.kind = "photo";
            record.format = match photo.format {
                FileFormat::Jpeg => "jpeg",
                FileFormat::Png => "png",
                FileFormat::Tiff => "tiff",
            };
            record.width = metadata.width;
            record.height = metadata.height;
            record.orientation = metadata.orientation.exif_value();
            record.captured = metadata.captured.map(iso_time);
            record.camera_make = metadata.camera_make.as_deref();
            record.camera_model = metadata.camera_model.as_deref();
            record.lens = metadata.lens.as_deref();
            record.f_number = metadata.f_number;
            record.exposure_time = metadata
                .exposure_time
                .map(|time| format!("{}/{}", time.numerator, time.denominator));
            record.iso = metadata.iso;
            record.focal_length_mm = metadata.focal_length_mm;
            record.focal_length_35mm = metadata.focal_length_35mm;
            record.gps = metadata.gps.map(|gps| ManifestGps {
                latitude: gps.latitude,
                longitude: gps.longitude,
                altitude_m: gps.altitude_m,
            });
            record.title = metadata.title.as_deref();
            record.comment = metadata.comment.as_deref();
            record.ultra_hdr = metadata.capture_modes.ultra_hdr;
            record.motion_photo = metadata.capture_modes.motion_photo;
            record.panorama = metadata.capture_modes.panorama;
        }
    }
    record
}

fn iso_time(time: CaptureTime) -> String {
    let mut text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        time.year, time.month, time.day, time.hour, time.minute, time.second
    );
    if time.nanosecond > 0 {
        text.push_str(&format!(".{:03}", time.nanosecond / 1_000_000));
    }
    if let Some(offset) = time.utc_offset_minutes {
        let sign = if offset < 0 { '-' } else { '+' };
        let offset = offset.unsigned_abs();
        text.push_str(&format!("{sign}{:02}:{:02}", offset / 60, offset % 60));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_output_path_is_refused() {
        let args = ["--out".to_owned(), String::new()];
        assert!(run(&args).is_err());
    }

    #[test]
    fn only_generated_libraries_are_replaced() {
        let dir = tempfile::tempdir().expect("temp dir");
        let foreign = dir.path().join("photos");
        fs::create_dir(&foreign).expect("mkdir");
        fs::write(foreign.join("keep.jpg"), b"").expect("write");
        assert!(prepare_output(&foreign).is_err());
        assert!(foreign.join("keep.jpg").is_file());

        let generated = dir.path().join("generated");
        prepare_output(&generated).expect("new directory");
        fs::write(generated.join("old.jpg"), b"").expect("write");
        prepare_output(&generated).expect("regenerate");
        assert!(!generated.join("old.jpg").exists());
    }
}
