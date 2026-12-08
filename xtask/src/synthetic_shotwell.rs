// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `cargo xtask synthetic-shotwell [--library DIR] [--out FILE]`: a Shotwell
//! database describing a generated test library, as Shotwell would after
//! importing it on this computer, so that the whole path
//! `test-library → Shotwell database → glister --import-shotwell → glister`
//! runs without anyone's real pictures.
//!
//! From the library's `manifest.json`: every photo and video, with the
//! dimensions, orientation, capture time, location, title and comment
//! Shotwell reads; events split where more than four hours pass between
//! two shots, as Shotwell does, each imported in one go; a handful of tags;
//! and some favourites, five-star, rejected and hidden items.
//!
//! Some values were then corrected in Shotwell without writing them to the
//! files, as Shotwell does by default: capture times moved (and undated
//! photos dated), places set on photos without one, and titles and
//! comments added or changed.

use std::{
    fs,
    path::{Path, PathBuf},
};

use glister_shotwell_import::{
    flags,
    synthetic::{
        SyntheticEvent, SyntheticPhoto, SyntheticShotwellLibrary, SyntheticTag, SyntheticVideo,
        photo_source_id, video_source_id, write_synthetic_shotwell_db,
    },
};
use jiff::{civil, tz::TimeZone};
use serde::Deserialize;

/// A new event starts after this long without a shot.
const EVENT_GAP_SECONDS: i64 = 4 * 3600;
/// Shotwell imported each file this long after it was taken.
const IMPORT_DELAY_SECONDS: i64 = 24 * 3600;
/// How far the user moved a capture time: a camera clock two hours and a
/// quarter off.
const TIME_CORRECTION_SECONDS: i64 = 2 * 3600 + 15 * 60;
/// Where the user placed photos the camera had not placed.
const PLACED_AT: (f64, f64) = (45.832_622, 6.865_174);
const TAGS: [&str; 5] = [
    "Family",
    "Holidays",
    "Nature",
    "/Places/Coast",
    "/Places/Mountains",
];

#[derive(Deserialize)]
struct Manifest {
    items: Vec<ManifestItem>,
}

#[derive(Deserialize)]
struct ManifestItem {
    path: String,
    kind: String,
    number: u32,
    format: String,
    width: u32,
    height: u32,
    orientation: u16,
    captured: Option<String>,
    file_time: String,
    gps: Option<ManifestGps>,
    title: Option<String>,
    comment: Option<String>,
    duration_ms: Option<u32>,
    bytes: u64,
}

#[derive(Deserialize)]
struct ManifestGps {
    latitude: f64,
    longitude: f64,
}

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let mut library = crate::workspace_root().join("test-library");
    let mut out = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--library" => {
                library = PathBuf::from(args.next().ok_or("--library needs a directory")?);
            }
            "--out" => out = Some(PathBuf::from(args.next().ok_or("--out needs a file")?)),
            other => return Err(format!("synthetic-shotwell: unknown argument `{other}`")),
        }
    }
    // Shotwell records canonical paths.
    let library =
        fs::canonicalize(&library).map_err(|error| format!("{}: {error}", library.display()))?;
    let out = out.unwrap_or_else(|| library.join(".shotwell").join("photo.db"));
    let counts = write(&library, &out)?;
    println!(
        "synthetic-shotwell: {} photos, {} videos, {} events, {} tags at {}",
        counts.photos.len(),
        counts.videos.len(),
        counts.events.len(),
        counts.tags.len(),
        out.display()
    );
    Ok(())
}

/// Writes the Shotwell database of the test library at `library` to
/// `out`, replacing an earlier synthetic one; returns what it holds.
pub(crate) fn write(library: &Path, out: &Path) -> Result<SyntheticShotwellLibrary, String> {
    let manifest_path = library.join("manifest.json");
    let manifest: Manifest = serde_json::from_slice(
        &fs::read(&manifest_path)
            .map_err(|error| format!("{}: {error}", manifest_path.display()))?,
    )
    .map_err(|error| format!("{}: {error}", manifest_path.display()))?;
    let shotwell = build(library, &manifest.items, &TimeZone::system())?;
    prepare_output(out)?;
    write_synthetic_shotwell_db(out, &shotwell)
        .map_err(|error| format!("{}: {error}", out.display()))?;
    Ok(shotwell)
}

/// Removes an earlier synthetic database at `out`; refuses any other file,
/// which may be someone's real Shotwell library.
fn prepare_output(out: &Path) -> Result<(), String> {
    if out.exists() {
        let synthetic =
            rusqlite::Connection::open_with_flags(out, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .and_then(|connection| {
                    connection.query_row(
                        "SELECT COUNT(*) FROM VersionTable WHERE app_version = 'synthetic'",
                        [],
                        |row| row.get::<_, i64>(0),
                    )
                })
                .is_ok_and(|count| count > 0);
        if !synthetic {
            return Err(format!(
                "{} exists and is not a synthetic Shotwell database",
                out.display()
            ));
        }
        fs::remove_file(out).map_err(|error| format!("{}: {error}", out.display()))?;
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    Ok(())
}

/// A manifest time (`2024-07-14T18:30:05`, maybe with fractions and an
/// offset) as Shotwell stores it: the wall-clock time read in the zone of
/// the computer that imported it, as Unix seconds.
fn shotwell_seconds(iso: &str, time_zone: &TimeZone) -> Result<i64, String> {
    let wall_clock: civil::DateTime = iso
        .get(..19)
        .ok_or_else(|| format!("bad time {iso}"))?
        .parse()
        .map_err(|error| format!("bad time {iso}: {error}"))?;
    Ok(wall_clock
        .to_zoned_datetime(time_zone.clone())
        .map_err(|error| format!("{iso}: {error}"))?
        .timestamp()
        .as_second())
}

/// A clip's time from the manifest (`2024-07-14T11:30:05+02:00`): the
/// instant its container states, which Shotwell stores as it is.
fn instant_seconds(iso: &str) -> Result<i64, String> {
    iso.parse::<jiff::Timestamp>()
        .map(jiff::Timestamp::as_second)
        .map_err(|error| format!("bad time {iso}: {error}"))
}

/// What the user typed in Shotwell over the file's `value`, if anything:
/// a new text for one item in `period`, chosen with `salt`.
fn corrected_text(
    value: Option<&str>,
    number: u32,
    salt: u32,
    period: u32,
    text: &str,
) -> Option<String> {
    if one_in(number, salt, period) {
        Some(format!("{text} {number}"))
    } else {
        value.map(str::to_owned)
    }
}

/// A deterministic choice per item and purpose: whether `number` falls in
/// one `period`th of the items.
fn one_in(number: u32, salt: u32, period: u32) -> bool {
    (number.wrapping_mul(2_654_435_761) ^ salt.wrapping_mul(40_503)).is_multiple_of(period)
}

fn build(
    library: &Path,
    items: &[ManifestItem],
    time_zone: &TimeZone,
) -> Result<SyntheticShotwellLibrary, String> {
    // Items in shooting order, with their Shotwell time.
    let mut shots = items
        .iter()
        .map(|item| Ok((shotwell_seconds(&item.file_time, time_zone)?, item)))
        .collect::<Result<Vec<_>, String>>()?;
    shots.sort_by_key(|(time, _)| *time);

    let mut shotwell = SyntheticShotwellLibrary::default();
    let mut tag_members: Vec<Vec<String>> = vec![Vec::new(); TAGS.len()];
    let mut previous = None;
    // Each event was imported in one go, a day after its first shot.
    let mut import_id = 0;
    for (time, item) in shots {
        if previous.is_none_or(|previous| time - previous > EVENT_GAP_SECONDS) {
            import_id = time + IMPORT_DELAY_SECONDS;
            let id = shotwell.events.len() as i64 + 1;
            shotwell.events.push(SyntheticEvent {
                id,
                name: (id % 5 == 0).then(|| format!("Outing {id}")),
                primary_source_id: None,
                primary_photo_id: -1,
            });
        }
        previous = Some(time);
        let event = shotwell
            .events
            .last_mut()
            .expect("an event was just pushed");
        let filename = library.join(&item.path).to_string_lossy().into_owned();
        let title = corrected_text(item.title.as_deref(), item.number, 22, 6, "Title");
        let comment = corrected_text(item.comment.as_deref(), item.number, 23, 7, "Note");
        let source_id = if item.kind == "video" {
            let id = shotwell.videos.len() as i64 + 1;
            let mut exposure_time = item.captured.as_deref().map(instant_seconds).transpose()?;
            if one_in(item.number, 20, 3) {
                exposure_time = exposure_time.map(|time| time + TIME_CORRECTION_SECONDS);
            }
            shotwell.videos.push(SyntheticVideo {
                width: i64::from(item.width),
                height: i64::from(item.height),
                clip_duration: f64::from(item.duration_ms.unwrap_or(0)) / 1000.0,
                filesize: item.bytes as i64,
                exposure_time,
                event_id: event.id,
                time_created: time + IMPORT_DELAY_SECONDS,
                import_id,
                flags: if one_in(item.number, 1, 40) {
                    flags::video::FLAGGED
                } else {
                    0
                },
                title,
                comment,
                ..SyntheticVideo::new(id, filename)
            });
            video_source_id(id)
        } else {
            let id = shotwell.photos.len() as i64 + 1;
            let mut captured = item
                .captured
                .as_deref()
                .map(|captured| shotwell_seconds(captured, time_zone))
                .transpose()?;
            if captured.is_none() && one_in(item.number, 20, 2) {
                // Dated by hand: the day it was taken, at noon.
                captured = Some(time - time.rem_euclid(86_400) + 12 * 3600);
            } else if one_in(item.number, 20, 5) {
                captured = captured.map(|time| time + TIME_CORRECTION_SECONDS);
            }
            let gps = match &item.gps {
                Some(gps) => Some((gps.latitude, gps.longitude)),
                None => one_in(item.number, 21, 4).then_some(PLACED_AT),
            };
            let mut photo_flags = 0;
            let mut rating = 0;
            if one_in(item.number, 1, 40) {
                photo_flags |= flags::photo::FLAGGED;
            }
            if one_in(item.number, 2, 150) {
                rating = flags::RATING_FOUR;
            }
            if one_in(item.number, 3, 100) {
                rating = flags::RATING_REJECTED;
            }
            if one_in(item.number, 4, 300) {
                photo_flags |= flags::photo::HIDDEN;
            }
            shotwell.photos.push(SyntheticPhoto {
                width: i64::from(item.width),
                height: i64::from(item.height),
                filesize: item.bytes as i64,
                // Shotwell writes no time for a photo without one.
                exposure_time: captured,
                orientation: i64::from(item.orientation),
                original_orientation: i64::from(item.orientation),
                event_id: event.id,
                time_created: time + IMPORT_DELAY_SECONDS,
                import_id,
                flags: photo_flags,
                rating,
                file_format: match item.format.as_str() {
                    "png" => 2,
                    "tiff" => 3,
                    _ => 0,
                },
                gps,
                title,
                comment,
                ..SyntheticPhoto::new(id, filename)
            });
            photo_source_id(id)
        };
        event.primary_source_id.get_or_insert(source_id.clone());
        for (index, members) in tag_members.iter_mut().enumerate() {
            if one_in(item.number, 10 + index as u32, 20) {
                members.push(source_id.clone());
            }
        }
    }
    shotwell.tags = TAGS
        .iter()
        .zip(tag_members)
        .enumerate()
        .map(|(index, (name, source_ids))| SyntheticTag {
            id: index as i64 + 1,
            name: (*name).to_owned(),
            source_ids,
        })
        .collect();
    Ok(shotwell)
}
