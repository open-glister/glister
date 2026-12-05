// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Conversions between domain values and their SQLite columns.

use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf, time::Duration};

use glister_domain::{
    CaptureFacts, CaptureModes, CaptureTime, EventId, GeoPoint, LocalDateTime, MediaItem,
    MediaItemId, MediaKind, Orientation, PixelSize, RelativePath, UtcOffset,
};
use rusqlite::{Connection, Row, params, types::Type};

use crate::{EditedFacts, edits::Described};

/// Every `media_items` column but `id`, in the order [`item_from_row`]
/// reads and [`insert_item`] binds them.
macro_rules! item_columns {
    () => {
        "kind, relative_path, file_size, mime_type, captured_local, captured_utc_offset, \
         imported_at_unix, width, height, orientation, video_duration_ms, favourite, \
         trashed_at_unix, title, comment, event_id, camera_make, camera_model, lens, f_number, \
         exposure_time_seconds, iso, focal_length_mm, focal_length_35mm, latitude, longitude, \
         capture_modes, import_batch, hidden"
    };
}
pub(crate) use item_columns;

/// The describing columns, then `edited`, as [`described_from_row`] reads
/// them.
macro_rules! described_columns {
    () => {
        "captured_local, captured_utc_offset, latitude, longitude, title, comment, edited"
    };
}
pub(crate) use described_columns;

pub(crate) const fn kind_to_db(kind: MediaKind) -> i64 {
    match kind {
        MediaKind::Photo => 0,
        MediaKind::Video => 1,
    }
}

pub(crate) fn kind_from_db(row: &Row<'_>, index: usize) -> rusqlite::Result<MediaKind> {
    match row.get::<_, i64>(index)? {
        0 => Ok(MediaKind::Photo),
        1 => Ok(MediaKind::Video),
        value => Err(rusqlite::Error::IntegralValueOutOfRange(index, value)),
    }
}

pub(crate) fn path_to_db(path: &RelativePath) -> &[u8] {
    path.as_path().as_os_str().as_bytes()
}

pub(crate) fn id_from_db<T>(
    row: &Row<'_>,
    index: usize,
    new: fn(i64) -> Option<T>,
) -> rusqlite::Result<T> {
    let value = row.get(index)?;
    new(value).ok_or(rusqlite::Error::IntegralValueOutOfRange(index, value))
}

pub(crate) fn optional_id_from_db<T>(
    row: &Row<'_>,
    index: usize,
    new: fn(i64) -> Option<T>,
) -> rusqlite::Result<Option<T>> {
    row.get::<_, Option<i64>>(index)?
        .map(|value| new(value).ok_or(rusqlite::Error::IntegralValueOutOfRange(index, value)))
        .transpose()
}

pub(crate) fn pixel_size_from_db(
    row: &Row<'_>,
    width_index: usize,
) -> rusqlite::Result<Option<PixelSize>> {
    let width: Option<u32> = row.get(width_index)?;
    let height: Option<u32> = row.get(width_index + 1)?;
    Ok(width
        .zip(height)
        .and_then(|(width, height)| PixelSize::new(width, height)))
}

pub(crate) fn orientation_from_db(row: &Row<'_>, index: usize) -> rusqlite::Result<Orientation> {
    let value: u16 = row.get(index)?;
    Orientation::from_exif(value).ok_or(rusqlite::Error::IntegralValueOutOfRange(
        index,
        value.into(),
    ))
}

/// An orientation column that may hold none.
pub(crate) fn optional_orientation_from_db(
    row: &Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<Orientation>> {
    row.get::<_, Option<u16>>(index)?
        .map(|value| {
            Orientation::from_exif(value).ok_or(rusqlite::Error::IntegralValueOutOfRange(
                index,
                value.into(),
            ))
        })
        .transpose()
}

pub(crate) fn duration_from_db(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<Duration>> {
    row.get::<_, Option<i64>>(index)?
        .map(|millis| {
            u64::try_from(millis)
                .map(Duration::from_millis)
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, millis))
        })
        .transpose()
}

fn u64_from_db(row: &Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(index)?;
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
}

fn duration_to_db(duration: Option<Duration>) -> Option<i64> {
    duration.map(|duration| duration.as_millis() as i64)
}

pub(crate) fn path_from_db(row: &Row<'_>, index: usize) -> rusqlite::Result<RelativePath> {
    let bytes: Vec<u8> = row.get(index)?;
    RelativePath::new(PathBuf::from(OsStr::from_bytes(&bytes))).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            Type::Blob,
            "the stored path is not a plain relative path".into(),
        )
    })
}

/// A capture time stored as `captured_local` at `index` and
/// `captured_utc_offset` after it.
pub(crate) fn captured_from_db(
    row: &Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<CaptureTime>> {
    row.get::<_, Option<i64>>(index)?
        .map(|local| -> rusqlite::Result<CaptureTime> {
            let utc_offset = row
                .get::<_, Option<i32>>(index + 1)?
                .map(|seconds| {
                    UtcOffset::from_seconds(seconds).ok_or(
                        rusqlite::Error::IntegralValueOutOfRange(index + 1, seconds.into()),
                    )
                })
                .transpose()?;
            Ok(CaptureTime {
                local: LocalDateTime::from_seconds(local),
                utc_offset,
            })
        })
        .transpose()
}

/// A location stored as `latitude` at `index` and `longitude` after it.
pub(crate) fn location_from_db(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<GeoPoint>> {
    let latitude: Option<f64> = row.get(index)?;
    let longitude: Option<f64> = row.get(index + 1)?;
    Ok(latitude
        .zip(longitude)
        .and_then(|(latitude, longitude)| GeoPoint::new(latitude, longitude)))
}

/// The [`described_columns!`] selected from `first` on.
pub(crate) fn described_from_row(
    row: &Row<'_>,
    first: usize,
) -> rusqlite::Result<(Described, EditedFacts)> {
    Ok((
        Described {
            captured: captured_from_db(row, first)?,
            location: location_from_db(row, first + 2)?,
            title: row.get(first + 4)?,
            comment: row.get(first + 5)?,
        },
        EditedFacts::from_bits(row.get(first + 6)?),
    ))
}

pub(crate) fn write_described(
    connection: &Connection,
    id: MediaItemId,
    described: &Described,
    edited: EditedFacts,
) -> rusqlite::Result<()> {
    connection
        .prepare_cached(
            "UPDATE media_items SET captured_local = ?2, captured_utc_offset = ?3, \
                latitude = ?4, longitude = ?5, title = ?6, comment = ?7, edited = ?8 \
             WHERE id = ?1",
        )?
        .execute(params![
            id.get(),
            described.captured.map(|captured| captured.local.seconds()),
            described
                .captured
                .and_then(|captured| captured.utc_offset)
                .map(UtcOffset::seconds),
            described.location.map(|location| location.latitude),
            described.location.map(|location| location.longitude),
            described.title,
            described.comment,
            edited.bits(),
        ])?;
    Ok(())
}

/// A whole `media_items` row selected as [`item_columns!`].
pub(crate) fn item_from_row(row: &Row<'_>) -> rusqlite::Result<MediaItem> {
    let path = path_from_db(row, 1)?;
    let captured = captured_from_db(row, 4)?;
    Ok(MediaItem {
        kind: kind_from_db(row, 0)?,
        path,
        file_size: u64_from_db(row, 2)?,
        mime_type: row.get(3)?,
        captured,
        imported_at_unix: row.get(6)?,
        import_batch: row.get(27)?,
        pixel_size: pixel_size_from_db(row, 7)?,
        orientation: orientation_from_db(row, 9)?,
        video_duration: duration_from_db(row, 10)?,
        favourite: row.get(11)?,
        hidden: row.get(28)?,
        trashed_at_unix: row.get(12)?,
        title: row.get(13)?,
        comment: row.get(14)?,
        event: optional_id_from_db(row, 15, EventId::new)?,
        facts: CaptureFacts {
            camera_make: row.get(16)?,
            camera_model: row.get(17)?,
            lens: row.get(18)?,
            f_number: row.get(19)?,
            exposure_time_seconds: row.get(20)?,
            iso: row.get(21)?,
            focal_length_mm: row.get(22)?,
            focal_length_35mm: row.get(23)?,
            location: location_from_db(row, 24)?,
            modes: CaptureModes::from_bits(row.get(26)?),
        },
    })
}

/// Insert `item` as a new row.
pub(crate) fn insert_item(
    connection: &Connection,
    item: &MediaItem,
) -> rusqlite::Result<MediaItemId> {
    let mut statement = connection.prepare_cached(concat!(
        "INSERT INTO media_items (",
        item_columns!(),
        ") VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
         ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29)"
    ))?;
    let facts = &item.facts;
    statement.execute(params![
        kind_to_db(item.kind),
        path_to_db(&item.path),
        item.file_size as i64,
        item.mime_type,
        item.captured.map(|captured| captured.local.seconds()),
        item.captured
            .and_then(|captured| captured.utc_offset)
            .map(UtcOffset::seconds),
        item.imported_at_unix,
        item.pixel_size.map(PixelSize::width),
        item.pixel_size.map(PixelSize::height),
        item.orientation.exif(),
        duration_to_db(item.video_duration),
        item.favourite,
        item.trashed_at_unix,
        item.title,
        item.comment,
        item.event.map(EventId::get),
        facts.camera_make,
        facts.camera_model,
        facts.lens,
        facts.f_number,
        facts.exposure_time_seconds,
        facts.iso,
        facts.focal_length_mm,
        facts.focal_length_35mm,
        facts.location.map(|location| location.latitude),
        facts.location.map(|location| location.longitude),
        facts.modes.bits(),
        item.import_batch,
        item.hidden,
    ])?;
    Ok(MediaItemId::new(connection.last_insert_rowid()).expect("SQLite rowids are positive"))
}
