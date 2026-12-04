// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology
//
// The table definitions below are copied verbatim from Shotwell's
// src/db/*.vala (SPDX-FileCopyrightText: 2016 Software Freedom Conservancy
// Inc., SPDX-License-Identifier: LGPL-2.1-or-later).

//! Synthetic Shotwell databases, built with Shotwell's own table
//! definitions, for tests and for generating fake libraries. Never point
//! this at a real Shotwell database: it writes.

use std::path::Path;

use rusqlite::{Connection, params};

/// `DatabaseTable.SCHEMA_VERSION` of the Shotwell source the definitions
/// come from.
pub const SHOTWELL_SCHEMA_VERSION: i64 = 24;

/// Shotwell's `CREATE` statements for the tables the importer reads,
/// as a fresh Shotwell database has them.
const SHOTWELL_DDL: &[&str] = &[
    // VersionTable.vala
    "CREATE TABLE IF NOT EXISTS VersionTable (\
     id INTEGER PRIMARY KEY, \
     schema_version INTEGER, \
     app_version TEXT, \
     user_data TEXT NULL\
     )",
    // PhotoTable.vala
    "CREATE TABLE IF NOT EXISTS PhotoTable (\
     id INTEGER PRIMARY KEY, \
     filename TEXT UNIQUE NOT NULL, \
     width INTEGER, \
     height INTEGER, \
     filesize INTEGER, \
     timestamp INTEGER, \
     exposure_time INTEGER, \
     orientation INTEGER, \
     original_orientation INTEGER, \
     import_id INTEGER, \
     event_id INTEGER, \
     transformations TEXT, \
     md5 TEXT, \
     thumbnail_md5 TEXT, \
     exif_md5 TEXT, \
     time_created INTEGER, \
     flags INTEGER DEFAULT 0, \
     rating INTEGER DEFAULT 0, \
     file_format INTEGER DEFAULT 0, \
     title TEXT, \
     backlinks TEXT, \
     time_reimported INTEGER, \
     editable_id INTEGER DEFAULT -1, \
     metadata_dirty INTEGER DEFAULT 0, \
     developer TEXT, \
     develop_shotwell_id INTEGER DEFAULT -1, \
     develop_camera_id INTEGER DEFAULT -1, \
     develop_embedded_id INTEGER DEFAULT -1, \
     has_gps INTEGER DEFAULT -1, \
     gps_lat REAL, \
     gps_lon REAL, \
     comment TEXT\
     )",
    "CREATE INDEX IF NOT EXISTS PhotoEventIDIndex ON PhotoTable (event_id)",
    // PhotoTable.vala, BackingPhotoTable
    "CREATE TABLE IF NOT EXISTS \
     BackingPhotoTable \
     (\
     id INTEGER PRIMARY KEY, \
     filepath TEXT UNIQUE NOT NULL, \
     timestamp INTEGER, \
     filesize INTEGER, \
     width INTEGER, \
     height INTEGER, \
     original_orientation INTEGER, \
     file_format INTEGER, \
     time_created INTEGER \
     )",
    // VideoTable.vala
    "CREATE TABLE IF NOT EXISTS VideoTable (\
     id INTEGER PRIMARY KEY, \
     filename TEXT UNIQUE NOT NULL, \
     width INTEGER, \
     height INTEGER, \
     clip_duration REAL, \
     is_interpretable INTEGER, \
     filesize INTEGER, \
     timestamp INTEGER, \
     exposure_time INTEGER, \
     import_id INTEGER, \
     event_id INTEGER, \
     md5 TEXT, \
     time_created INTEGER, \
     rating INTEGER DEFAULT 0, \
     title TEXT, \
     backlinks TEXT, \
     time_reimported INTEGER, \
     flags INTEGER DEFAULT 0, \
     comment TEXT \
     )",
    "CREATE INDEX IF NOT EXISTS VideoEventIDIndex ON VideoTable (event_id)",
    // EventTable.vala
    "CREATE TABLE IF NOT EXISTS EventTable (\
     id INTEGER PRIMARY KEY, \
     name TEXT, \
     primary_photo_id INTEGER, \
     time_created INTEGER,\
     primary_source_id TEXT,\
     comment TEXT\
     )",
    // TagTable.vala
    "CREATE TABLE IF NOT EXISTS TagTable (\
     id INTEGER PRIMARY KEY, \
     name TEXT UNIQUE NOT NULL, \
     photo_id_list TEXT, \
     time_created INTEGER\
     )",
];

/// Shotwell's source id of a photo: `thumb` and 16 hex digits.
pub fn photo_source_id(id: i64) -> String {
    format!("thumb{id:016x}")
}

/// Shotwell's source id of a video: `video-` and 16 hex digits.
pub fn video_source_id(id: i64) -> String {
    format!("video-{id:016x}")
}

/// A `PhotoTable` row. Times are Unix seconds, as Shotwell stores them.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntheticPhoto {
    pub id: i64,
    /// Absolute path.
    pub filename: String,
    pub width: i64,
    pub height: i64,
    pub filesize: i64,
    pub exposure_time: Option<i64>,
    pub orientation: i64,
    pub original_orientation: i64,
    /// `-1` for none, as in Shotwell.
    pub event_id: i64,
    pub transformations: Option<String>,
    pub time_created: i64,
    /// The import's id: the Unix second it started.
    pub import_id: i64,
    pub flags: i64,
    pub rating: i64,
    /// `PhotoFileFormat` code: 0 JPEG, 2 PNG, 3 TIFF, 4 BMP, ...
    pub file_format: i64,
    pub title: Option<String>,
    pub comment: Option<String>,
    pub gps: Option<(f64, f64)>,
    /// Absolute path of the copy an external editor wrote, recorded in
    /// `BackingPhotoTable` and referenced by `editable_id`.
    pub editable: Option<String>,
}

impl SyntheticPhoto {
    /// An upright 4000 × 3000 JPEG captured 2024-06-15 12:00:00 UTC, in no
    /// event.
    pub fn new(id: i64, filename: impl Into<String>) -> Self {
        Self {
            id,
            filename: filename.into(),
            width: 4000,
            height: 3000,
            filesize: 3_400_000,
            exposure_time: Some(1_718_452_800),
            orientation: 1,
            original_orientation: 1,
            event_id: -1,
            transformations: None,
            time_created: 1_718_539_200,
            import_id: 1_718_539_200,
            flags: 0,
            rating: 0,
            file_format: 0,
            title: None,
            comment: None,
            gps: None,
            editable: None,
        }
    }
}

/// A `VideoTable` row.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntheticVideo {
    pub id: i64,
    /// Absolute path.
    pub filename: String,
    pub width: i64,
    pub height: i64,
    /// Seconds.
    pub clip_duration: f64,
    pub filesize: i64,
    pub exposure_time: Option<i64>,
    /// `-1` for none, as in Shotwell.
    pub event_id: i64,
    pub time_created: i64,
    /// The import's id: the Unix second it started.
    pub import_id: i64,
    pub flags: i64,
    pub rating: i64,
    pub title: Option<String>,
    pub comment: Option<String>,
}

impl SyntheticVideo {
    /// A 30 s 1920 × 1080 video captured 2024-06-15 12:00:00 UTC, in no
    /// event.
    pub fn new(id: i64, filename: impl Into<String>) -> Self {
        Self {
            id,
            filename: filename.into(),
            width: 1920,
            height: 1080,
            clip_duration: 30.0,
            filesize: 60_000_000,
            exposure_time: Some(1_718_452_800),
            event_id: -1,
            time_created: 1_718_539_200,
            import_id: 1_718_539_200,
            flags: 0,
            rating: 0,
            title: None,
            comment: None,
        }
    }
}

/// An `EventTable` row.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntheticEvent {
    pub id: i64,
    pub name: Option<String>,
    /// [`photo_source_id`] or [`video_source_id`] of the key item.
    pub primary_source_id: Option<String>,
    /// The key photo's id, as Shotwell before source ids recorded it; `-1`
    /// for none.
    pub primary_photo_id: i64,
}

/// A `TagTable` row.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntheticTag {
    pub id: i64,
    pub name: String,
    /// Source ids, or bare photo ids as early Shotwell versions stored them.
    pub source_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SyntheticShotwellLibrary {
    pub photos: Vec<SyntheticPhoto>,
    pub videos: Vec<SyntheticVideo>,
    pub events: Vec<SyntheticEvent>,
    pub tags: Vec<SyntheticTag>,
}

/// Write `library` as a Shotwell database at `path`, created if missing.
pub fn write_synthetic_shotwell_db(
    path: &Path,
    library: &SyntheticShotwellLibrary,
) -> rusqlite::Result<()> {
    let mut connection = Connection::open(path)?;
    let transaction = connection.transaction()?;
    for statement in SHOTWELL_DDL {
        transaction.execute(statement, [])?;
    }
    transaction.execute(
        "INSERT INTO VersionTable (schema_version, app_version) VALUES (?1, 'synthetic')",
        [SHOTWELL_SCHEMA_VERSION],
    )?;
    {
        let mut insert = transaction.prepare(
            "INSERT INTO PhotoTable (id, filename, width, height, filesize, timestamp, \
                exposure_time, orientation, original_orientation, import_id, event_id, \
                transformations, time_created, flags, rating, file_format, title, has_gps, \
                gps_lat, gps_lon, comment, editable_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, \
                ?17, ?18, ?19, ?20, ?21, ?22)",
        )?;
        let mut insert_backing = transaction.prepare(
            "INSERT INTO BackingPhotoTable (filepath, timestamp, filesize, width, height, \
                original_orientation, file_format, time_created) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?2)",
        )?;
        for photo in &library.photos {
            let editable_id = match &photo.editable {
                Some(filepath) => {
                    insert_backing.execute(params![
                        filepath,
                        photo.time_created,
                        photo.filesize,
                        photo.width,
                        photo.height,
                        photo.original_orientation,
                        photo.file_format,
                    ])?;
                    transaction.last_insert_rowid()
                }
                None => -1,
            };
            insert.execute(params![
                photo.id,
                photo.filename,
                photo.width,
                photo.height,
                photo.filesize,
                photo.time_created,
                photo.exposure_time,
                photo.orientation,
                photo.original_orientation,
                photo.import_id,
                photo.event_id,
                photo.transformations,
                photo.time_created,
                photo.flags,
                photo.rating,
                photo.file_format,
                photo.title,
                i64::from(photo.gps.is_some()),
                photo.gps.map(|(latitude, _)| latitude),
                photo.gps.map(|(_, longitude)| longitude),
                photo.comment,
                editable_id,
            ])?;
        }
        let mut insert = transaction.prepare(
            "INSERT INTO VideoTable (id, filename, width, height, clip_duration, \
                is_interpretable, filesize, timestamp, exposure_time, import_id, event_id, \
                time_created, rating, title, flags, comment) \
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        )?;
        for video in &library.videos {
            insert.execute(params![
                video.id,
                video.filename,
                video.width,
                video.height,
                video.clip_duration,
                video.filesize,
                video.time_created,
                video.exposure_time,
                video.import_id,
                video.event_id,
                video.time_created,
                video.rating,
                video.title,
                video.flags,
                video.comment,
            ])?;
        }
        let mut insert = transaction.prepare(
            "INSERT INTO EventTable (id, name, primary_photo_id, time_created, \
                primary_source_id) \
             VALUES (?1, ?2, ?3, 0, ?4)",
        )?;
        for event in &library.events {
            insert.execute(params![
                event.id,
                event.name,
                event.primary_photo_id,
                event.primary_source_id,
            ])?;
        }
        let mut insert = transaction.prepare(
            "INSERT INTO TagTable (id, name, photo_id_list, time_created) VALUES (?1, ?2, ?3, 0)",
        )?;
        for tag in &library.tags {
            // TagTable.serialize_source_ids: each id followed by a comma.
            let list: String = tag.source_ids.iter().map(|id| format!("{id},")).collect();
            insert.execute(params![
                tag.id,
                tag.name,
                (!list.is_empty()).then_some(list)
            ])?;
        }
    }
    transaction.commit()
}
