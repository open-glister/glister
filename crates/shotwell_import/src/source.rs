// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Reading a Shotwell database, from a private copy, as Shotwell's source
//! defines it (src/db/*.vala).

use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use glister_domain::MediaKind;
use rusqlite::{Connection, OpenFlags, Row, types::ValueRef};

/// A row of Shotwell's `PhotoTable` (kind [`MediaKind::Photo`]) or
/// `VideoTable` (kind [`MediaKind::Video`]).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ShotwellSourceId {
    pub kind: MediaKind,
    pub id: i64,
}

/// A `PhotoTable` or `VideoTable` row, with the columns the import uses.
/// Columns one table lacks are `None`.
pub(crate) struct SourceItem {
    pub source: ShotwellSourceId,
    pub filename: PathBuf,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub filesize: Option<i64>,
    /// Unix seconds: the file's wall-clock capture time read in the zone
    /// of the computer that imported it (MetadataDateTime.vala).
    pub exposure_time: Option<i64>,
    pub orientation: Option<i64>,
    pub event_id: Option<i64>,
    pub transformations: Option<String>,
    /// Import time, Unix seconds.
    pub time_created: Option<i64>,
    /// The import the row came in with: the Unix second it started
    /// (`ImportID.generate`, PhotoTable.vala); 0 (`ImportID.INVALID`) or
    /// NULL when unknown.
    pub import_id: Option<i64>,
    pub flags: i64,
    pub rating: i64,
    /// `PhotoFileFormat.serialize()` code.
    pub file_format: Option<i64>,
    pub title: Option<String>,
    pub comment: Option<String>,
    /// Only when `has_gps` is 1, and not at 0, 0.
    pub gps: Option<(f64, f64)>,
    pub clip_duration: Option<Duration>,
    /// The absolute path of the externally edited copy, verbatim.
    pub editable_path: Option<PathBuf>,
}

pub(crate) struct SourceEvent {
    pub id: i64,
    pub name: Option<String>,
    pub key: Option<ShotwellSourceId>,
}

pub(crate) struct SourceTag {
    pub name: String,
    pub members: Vec<ShotwellSourceId>,
}

pub(crate) struct ShotwellLibrary {
    pub items: Vec<SourceItem>,
    pub events: Vec<SourceEvent>,
    pub tags: Vec<SourceTag>,
}

/// Read everything the import needs from the Shotwell database at `path`.
///
/// It is read from a private copy: SQLite opens a database in WAL mode,
/// even read-only, by creating its `-wal` and `-shm` files beside it, and
/// nothing may appear next to Shotwell's library.
pub(crate) fn read(path: &Path) -> Result<ShotwellLibrary, String> {
    let copy = copy_database(path).map_err(|error| format!("cannot copy it: {error}"))?;
    read_copy(&copy.path().join(COPY_NAME)).map_err(|error| error.to_string())
}

/// The copy's file name; its write-ahead log is beside it, as SQLite
/// expects.
const COPY_NAME: &str = "photo.db";

/// A database file's and its write-ahead log's size and modification
/// time, each absent or present.
type DiskState = [Option<(u64, SystemTime)>; 2];

fn disk_state(database: &Path, log: &Path) -> io::Result<DiskState> {
    let state = |path: &Path| match fs::metadata(path) {
        Ok(metadata) => Ok(Some((metadata.len(), metadata.modified()?))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    Ok([state(database)?, state(log)?])
}

/// Copies the database at `path`, with its write-ahead log if any, into a
/// new private folder, removed when the returned value drops. Shotwell
/// may write meanwhile: a copy taken while either file changed is taken
/// again, once.
fn copy_database(path: &Path) -> io::Result<tempfile::TempDir> {
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    let log = PathBuf::from(log);
    for _ in 0..2 {
        let before = disk_state(path, &log)?;
        let folder = tempfile::Builder::new()
            .prefix("glister-shotwell-")
            .tempdir()?;
        let copy = folder.path().join(COPY_NAME);
        fs::copy(path, &copy)?;
        if before[1].is_some() {
            fs::copy(&log, folder.path().join(format!("{COPY_NAME}-wal")))?;
        }
        if disk_state(path, &log)? == before {
            return Ok(folder);
        }
    }
    Err(io::Error::other(
        "it kept changing while it was copied; close Shotwell and try again",
    ))
}

/// Read the copy at `path`, read-only, in one read transaction so the
/// rows are consistent.
fn read_copy(path: &Path) -> rusqlite::Result<ShotwellLibrary> {
    let mut connection = Connection::open_with_flags(
        read_only_uri(path),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let transaction = connection.transaction()?;
    // `editable_id` names the copy an external editor wrote
    // (BackingPhotoTable); -1, matching no row, when there is none. A
    // library where no photo was ever edited externally has no such table.
    let has_backing_photos: bool = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master \
                        WHERE type = 'table' AND name = 'BackingPhotoTable')",
        [],
        |row| row.get(0),
    )?;
    let (editable_path, backing_join) = if has_backing_photos {
        (
            "b.filepath",
            " LEFT JOIN BackingPhotoTable AS b ON b.id = p.editable_id",
        )
    } else {
        ("NULL", "")
    };
    let mut items = read_items(
        &transaction,
        MediaKind::Photo,
        &format!(
            "SELECT p.id, p.filename, p.width, p.height, p.filesize, p.exposure_time, \
                    p.orientation, p.event_id, p.transformations, p.time_created, p.flags, \
                    p.rating, p.file_format, p.title, p.comment, p.has_gps, p.gps_lat, \
                    p.gps_lon, NULL, {editable_path}, p.import_id \
             FROM PhotoTable AS p{backing_join}"
        ),
    )?;
    items.extend(read_items(
        &transaction,
        MediaKind::Video,
        "SELECT id, filename, width, height, filesize, exposure_time, NULL, event_id, \
                NULL, time_created, flags, rating, NULL, title, comment, \
                NULL, NULL, NULL, clip_duration, NULL, import_id \
         FROM VideoTable",
    )?);
    let events = transaction
        .prepare("SELECT id, name, primary_photo_id, primary_source_id FROM EventTable")?
        .query_map([], |row| {
            let primary_photo_id: Option<i64> = row.get(2)?;
            let primary_source_id: Option<String> = row.get(3)?;
            Ok(SourceEvent {
                id: row.get(0)?,
                name: row.get(1)?,
                // EventTable.source_id_upgrade: the source id, else the
                // legacy photo id.
                key: primary_source_id
                    .as_deref()
                    .and_then(parse_source_id)
                    .or_else(|| primary_photo_id.and_then(photo)),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let tags = transaction
        .prepare("SELECT name, photo_id_list FROM TagTable")?
        .query_map([], |row| {
            let list: Option<String> = row.get(1)?;
            Ok(SourceTag {
                name: row.get(0)?,
                members: list.as_deref().map(parse_tag_members).unwrap_or_default(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    transaction.commit()?;
    Ok(ShotwellLibrary {
        items,
        events,
        tags,
    })
}

fn read_items(
    connection: &Connection,
    kind: MediaKind,
    sql: &str,
) -> rusqlite::Result<Vec<SourceItem>> {
    connection
        .prepare(sql)?
        .query_map([], |row| item_from_row(row, kind))?
        .collect()
}

fn item_from_row(row: &Row<'_>, kind: MediaKind) -> rusqlite::Result<SourceItem> {
    // Read as bytes: a Linux file name need not be UTF-8.
    let filename = PathBuf::from(OsStr::from_bytes(row.get_ref(1)?.as_bytes()?));
    let has_gps: Option<i64> = row.get(15)?;
    let latitude: Option<f64> = row.get(16)?;
    let longitude: Option<f64> = row.get(17)?;
    let clip_duration: Option<f64> = row.get(18)?;
    let editable_path = match row.get_ref(19)? {
        ValueRef::Null => None,
        value => Some(PathBuf::from(OsStr::from_bytes(value.as_bytes()?))),
    };
    Ok(SourceItem {
        source: ShotwellSourceId {
            kind,
            id: row.get(0)?,
        },
        filename,
        width: row.get(2)?,
        height: row.get(3)?,
        filesize: row.get(4)?,
        exposure_time: row.get(5)?,
        orientation: row.get(6)?,
        event_id: row.get(7)?,
        transformations: row.get(8)?,
        time_created: row.get(9)?,
        import_id: row.get(20)?,
        flags: row.get::<_, Option<i64>>(10)?.unwrap_or(0),
        rating: row.get::<_, Option<i64>>(11)?.unwrap_or(0),
        file_format: row.get(12)?,
        title: row.get(13)?,
        comment: row.get(14)?,
        // Shotwell also sets `has_gps` for a file with GPS data but no
        // position (gexiv2's `get_gps_info` succeeds on the altitude
        // alone), storing 0, 0: no place. Such rows can be most of a
        // library's `has_gps` rows, their files stating no position.
        gps: (has_gps == Some(1))
            .then(|| latitude.zip(longitude))
            .flatten()
            .filter(|&place| place != (0.0, 0.0)),
        clip_duration: clip_duration
            .filter(|seconds| *seconds > 0.0)
            .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok()),
        editable_path,
    })
}

/// A `file:` URI opening `path` read-only. SQLite decodes `%XX` escapes in
/// URIs, and `?` and `#` would end the path, so those three are escaped.
fn read_only_uri(path: &Path) -> PathBuf {
    let mut uri = b"file:".to_vec();
    for &byte in path.as_os_str().as_bytes() {
        match byte {
            b'%' => uri.extend_from_slice(b"%25"),
            b'?' => uri.extend_from_slice(b"%3f"),
            b'#' => uri.extend_from_slice(b"%23"),
            _ => uri.push(byte),
        }
    }
    uri.extend_from_slice(b"?mode=ro");
    PathBuf::from(OsString::from_vec(uri))
}

fn photo(id: i64) -> Option<ShotwellSourceId> {
    (id > 0).then_some(ShotwellSourceId {
        kind: MediaKind::Photo,
        id,
    })
}

fn hex_id(kind: MediaKind, hex: &str) -> Option<ShotwellSourceId> {
    let id = i64::from_str_radix(hex, 16).ok()?;
    (id > 0).then_some(ShotwellSourceId { kind, id })
}

/// A source id: `thumb` and 16 hex digits for a photo (Photo.vala
/// `get_source_id`), `video-` and 16 hex digits for a video (DataSource.vala).
pub(crate) fn parse_source_id(text: &str) -> Option<ShotwellSourceId> {
    if let Some(hex) = text.strip_prefix("thumb") {
        hex_id(MediaKind::Photo, hex)
    } else if let Some(hex) = text.strip_prefix("video-") {
        hex_id(MediaKind::Video, hex)
    } else {
        None
    }
}

/// `TagTable.photo_id_list`: comma-terminated tokens, each a source id or,
/// from early Shotwell versions, a bare decimal photo id
/// (TagTable.unserialize_source_ids).
pub(crate) fn parse_tag_members(list: &str) -> Vec<ShotwellSourceId> {
    list.split(',')
        .filter_map(|token| {
            if token.starts_with(|c: char| c.is_ascii_digit()) {
                token.parse().ok().and_then(photo)
            } else {
                parse_source_id(token)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo_id(id: i64) -> ShotwellSourceId {
        ShotwellSourceId {
            kind: MediaKind::Photo,
            id,
        }
    }

    #[test]
    fn source_ids_follow_shotwell() {
        assert_eq!(
            parse_source_id("thumb00000000000000ff"),
            Some(photo_id(255))
        );
        assert_eq!(
            parse_source_id("video-0000000000000010"),
            Some(ShotwellSourceId {
                kind: MediaKind::Video,
                id: 16,
            })
        );
        assert_eq!(parse_source_id("event-0000000000000001"), None);
        assert_eq!(parse_source_id("thumbxyz"), None);
    }

    #[test]
    fn tag_lists_read_modern_and_legacy_tokens() {
        assert_eq!(
            parse_tag_members("thumb0000000000000001,12,video-0000000000000002,bogus,,"),
            [
                photo_id(1),
                photo_id(12),
                ShotwellSourceId {
                    kind: MediaKind::Video,
                    id: 2,
                },
            ]
        );
        assert_eq!(parse_tag_members(""), []);
    }

    #[test]
    fn uris_escape_what_sqlite_would_read_as_syntax() {
        assert_eq!(
            read_only_uri(Path::new("/tmp/a%b?c#d/photo.db")),
            PathBuf::from("file:/tmp/a%25b%3fc%23d/photo.db?mode=ro")
        );
    }
}
