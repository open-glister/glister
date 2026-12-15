// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Ordered schema migrations. Each advances `PRAGMA user_version` by one,
//! in its own transaction. Never edit, reorder or merge an applied
//! migration: append a new one.
//!
//! Version 1 is the schema the 35 migrations of the alpha built, squashed
//! on 2026-12-06 while the maintainer's library was the only one, its
//! version set from 35 to 1 by hand. The migrations before, and their
//! tests of an upgrade from each version, are in the history before that
//! commit.

use std::path::Path;

use rusqlite::{Connection, Transaction};

use crate::{
    StoreError, StoreResult,
    schema::{
        SCHEMA_V1_SQL, SCHEMA_V2_SQL, SCHEMA_V3_SQL, SCHEMA_V4_SQL, SCHEMA_V5_SQL, SCHEMA_V6_SQL,
        SCHEMA_V7_SQL, SCHEMA_V8_SQL, SCHEMA_V9_SQL, SCHEMA_V10_SQL,
    },
};

struct Migration {
    version: u32,
    description: &'static str,
    sql: &'static str,
    /// What follows the SQL, in the same transaction, where SQL alone
    /// would be hard to read. Like the SQL, it never changes once applied.
    then: Option<fn(&Transaction<'_>) -> rusqlite::Result<()>>,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        description: "the library",
        sql: SCHEMA_V1_SQL,
        then: None,
    },
    Migration {
        version: 2,
        description: "edits made in Glister",
        sql: SCHEMA_V2_SQL,
        then: None,
    },
    Migration {
        version: 3,
        description: "tag suggestions on or off",
        sql: SCHEMA_V3_SQL,
        then: None,
    },
    Migration {
        version: 4,
        description: "nothing kept of where an import came from",
        sql: SCHEMA_V4_SQL,
        then: None,
    },
    Migration {
        version: 5,
        description: "themes of videos, in bytes",
        sql: SCHEMA_V5_SQL,
        then: Some(themes_in_bytes),
    },
    Migration {
        version: 6,
        description: "folders for albums",
        sql: SCHEMA_V6_SQL,
        then: None,
    },
    Migration {
        version: 7,
        description: "a place set by hand goes to the sidecar",
        sql: SCHEMA_V7_SQL,
        then: None,
    },
    Migration {
        version: 8,
        description: "tags and places over the grid's thumbnails",
        sql: SCHEMA_V8_SQL,
        then: None,
    },
    Migration {
        version: 9,
        description: "a closer map of a picture's place",
        sql: SCHEMA_V9_SQL,
        then: None,
    },
    Migration {
        version: 10,
        description: "the quality heavy pictures are made at",
        sql: SCHEMA_V10_SQL,
        then: None,
    },
];

/// Migration 5, after its SQL: each photo's theme in `photo_themes`, 384
/// little-endian f32, goes to `item_themes` as 384 signed bytes, the
/// largest value at 127 or -127; a photo that could not be decoded stays
/// so. A vector without a direction (all zeros, or not numbers) is left
/// out: its photo is described again.
fn themes_in_bytes(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    {
        let mut read = transaction.prepare("SELECT item_id, embedder, vector FROM photo_themes")?;
        let mut write = transaction
            .prepare("INSERT INTO item_themes (item_id, embedder, vectors) VALUES (?1, ?2, ?3)")?;
        let mut rows = read.query([])?;
        while let Some(row) = rows.next()? {
            let (item, embedder): (i64, String) = (row.get(0)?, row.get(1)?);
            let vector: Option<Vec<u8>> = row.get(2)?;
            let bytes = match vector {
                None => None,
                Some(vector) => {
                    let values: Vec<f32> = vector
                        .chunks_exact(4)
                        .map(|value| f32::from_le_bytes([value[0], value[1], value[2], value[3]]))
                        .collect();
                    let largest = values
                        .iter()
                        .fold(0.0_f32, |largest, value| largest.max(value.abs()));
                    if !(largest > 0.0 && largest.is_finite()) {
                        continue;
                    }
                    Some(
                        values
                            .iter()
                            .map(|value| (value / largest * 127.0).round() as i8 as u8)
                            .collect::<Vec<u8>>(),
                    )
                }
            };
            write.execute(rusqlite::params![item, embedder, bytes])?;
        }
    }
    transaction.execute_batch("DROP TABLE photo_themes;")
}

pub(crate) const CURRENT_SCHEMA_VERSION: u32 = 10;

const _: () = {
    assert!(MIGRATIONS.len() == CURRENT_SCHEMA_VERSION as usize);
    let mut index = 0;
    while index < MIGRATIONS.len() {
        assert!(MIGRATIONS[index].version == index as u32 + 1);
        index += 1;
    }
};

/// How many copies [`back_up_before_migrating`] keeps.
const KEPT_BACKUPS: usize = 3;

/// Before a migration upgrades the library in `file`, keeps a copy of it
/// as it is beside it: `library.db.before-v17-<time>-<writer>` when this
/// build brings it to version 17. The newest [`KEPT_BACKUPS`] copies stay.
/// Nothing to do for a new or an up-to-date library.
///
/// The copy is written under a name no one else uses, then renamed to
/// its own, which no one else uses either. It is kept only if it holds the
/// version read here: another process may have migrated the library
/// meanwhile, after making its own copy (connections of one process take
/// turns, see `LibraryStore::from_connection`). If no copy can be made,
/// the library is not upgraded.
pub(crate) fn back_up_before_migrating(connection: &Connection, file: &Path) -> StoreResult<()> {
    let current = user_version(connection)?;
    if current == 0 || current >= CURRENT_SCHEMA_VERSION {
        return Ok(());
    }
    let failed = |detail: String| StoreError::BackupFailed(detail);
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| failed(format!("{} has no usable name", file.display())))?;
    // Unique to this connection: two may open the library at once.
    static CONNECTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let writer = format!(
        "{}-{}",
        std::process::id(),
        CONNECTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let partial = file.with_file_name(format!("{name}.partial-copy-{writer}"));
    let target = partial
        .to_str()
        .ok_or_else(|| failed(format!("{} is not UTF-8", partial.display())))?;
    let _ = std::fs::remove_file(&partial);
    let made = connection
        .execute("VACUUM INTO ?1", [target])
        .and_then(|_| {
            Connection::open_with_flags(&partial, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        })
        .and_then(|copy| copy.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0)))
        .map_err(|error| failed(error.to_string()));
    let kept = match made {
        Ok(version) if version == current => {
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            let copy = file.with_file_name(format!(
                "{name}.before-v{CURRENT_SCHEMA_VERSION}-{time}-{writer}"
            ));
            std::fs::rename(&partial, &copy).map_err(|error| failed(error.to_string()))
        }
        // Migrated meanwhile by a connection that kept its own copy.
        Ok(_) => Ok(()),
        Err(error) => Err(error),
    };
    let _ = std::fs::remove_file(&partial);
    kept?;
    prune_backups(file, &format!("{name}.before-v"));
    Ok(())
}

/// Removes all but the newest [`KEPT_BACKUPS`] copies of `file`, by the
/// time they were kept, then by the version they were kept for (versions
/// started again at 1 once). A copy that cannot be removed stays.
fn prune_backups(file: &Path, prefix: &str) {
    let Some(folder) = file.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut copies: Vec<((u64, u32), std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let mut parts = name.to_str()?.strip_prefix(prefix)?.split('-');
            let version = parts.next()?.parse().ok()?;
            let time = parts.next()?.parse().ok()?;
            Some(((time, version), entry.path()))
        })
        .collect();
    copies.sort_unstable_by_key(|(order, _)| std::cmp::Reverse(*order));
    for (_, old) in copies.into_iter().skip(KEPT_BACKUPS) {
        let _ = std::fs::remove_file(old);
    }
}

pub(crate) fn apply_pending(connection: &mut Connection) -> StoreResult<()> {
    apply_through(connection, CURRENT_SCHEMA_VERSION)
}

/// Apply the migrations up to `target`; tests stop early to build a
/// database as an older build left it.
pub(super) fn apply_through(connection: &mut Connection, target: u32) -> StoreResult<()> {
    let current = user_version(connection)?;
    if current > CURRENT_SCHEMA_VERSION {
        return Err(StoreError::DatabaseAhead {
            current,
            supported: CURRENT_SCHEMA_VERSION,
        });
    }
    if current == 0 && has_tables(connection)? {
        return Err(StoreError::UnversionedDatabaseNotEmpty);
    }
    for migration in MIGRATIONS
        .iter()
        .filter(|m| m.version > current && m.version <= target)
    {
        let failed = |error: rusqlite::Error| StoreError::MigrationFailed {
            version: migration.version,
            description: migration.description,
            detail: error.to_string(),
        };
        // Immediate: it holds the write lock from the start. Another
        // connection (the face scanner's) may have applied it meanwhile.
        let transaction = connection.transaction().map_err(failed)?;
        if user_version(&transaction)? >= migration.version {
            continue;
        }
        transaction.execute_batch(migration.sql).map_err(failed)?;
        if let Some(then) = migration.then {
            then(&transaction).map_err(failed)?;
        }
        transaction
            .pragma_update(None, "user_version", migration.version)
            .map_err(failed)?;
        transaction.commit().map_err(failed)?;
    }
    Ok(())
}

pub(crate) fn user_version(connection: &Connection) -> StoreResult<u32> {
    Ok(connection.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

fn has_tables(connection: &Connection) -> StoreResult<bool> {
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema \
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%')",
        [],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(connection: &Connection) -> Vec<String> {
        let mut statement = connection
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
            .expect("prepare");
        statement
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("tables")
    }

    #[test]
    fn a_fresh_database_gets_every_migration() {
        let mut connection = Connection::open_in_memory().expect("open");

        apply_pending(&mut connection).expect("migrate");

        assert_eq!(user_version(&connection), Ok(CURRENT_SCHEMA_VERSION));
        assert_eq!(
            tables(&connection),
            [
                "album_items",
                "albums",
                "device_marks",
                "duplicate_dismissals",
                "duplicate_keepers",
                "events",
                "face_index",
                "face_rejections",
                "face_scans",
                "face_suggestions",
                "faces",
                "file_moves",
                "file_replacements",
                "item_tags",
                "item_themes",
                "library",
                "media_items",
                "persons",
                "photo_edits",
                "picture_signatures",
                "places",
                "preferences",
                "replaced_files",
                "sidecar_keywords",
                "source_files",
                "sqlite_sequence",
                "tags",
            ]
        );
        let violations: i64 = connection
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .expect("foreign key check");
        assert_eq!(violations, 0);
    }

    #[test]
    fn migrating_twice_changes_nothing() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_pending(&mut connection).expect("first");
        let before = tables(&connection);

        apply_pending(&mut connection).expect("second");

        assert_eq!(tables(&connection), before);
        assert_eq!(user_version(&connection), Ok(CURRENT_SCHEMA_VERSION));
    }

    /// A library at `version` in `dir`, as Glister leaves it (in WAL
    /// mode, which is persistent), with one album.
    fn library_at(dir: &Path, version: u32) -> std::path::PathBuf {
        library_named(dir, "library.db".as_ref(), version)
    }

    /// [`library_at`], in a file named `name`.
    fn library_named(dir: &Path, name: &std::ffi::OsStr, version: u32) -> std::path::PathBuf {
        let file = dir.join(name);
        let mut connection = Connection::open(&file).expect("open");
        connection
            .execute_batch("PRAGMA journal_mode = WAL;")
            .expect("WAL");
        apply_through(&mut connection, version).expect("older version");
        connection
            .execute("INSERT INTO albums (name) VALUES ('kept')", [])
            .expect("album");
        file
    }

    fn version_and_albums(file: &Path) -> (u32, i64) {
        let connection = Connection::open(file).expect("open the copy");
        let albums = connection
            .query_row("SELECT COUNT(*) FROM albums", [], |row| row.get(0))
            .expect("albums");
        (user_version(&connection).expect("version"), albums)
    }

    #[test]
    fn a_library_imported_from_shotwell_upgrades_keeping_nothing_of_it() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 1).expect("version 1");
        // A photo with edits Shotwell's import kept as Shotwell's text, and
        // one rotated in Glister whose date was set there too.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, orientation, edited, file_facts_read) VALUES \
                    (1, 0, X'61', 10, 'image/jpeg', 0, 1, 0, 1), \
                    (2, 0, X'62', 10, 'image/jpeg', 0, 6, 32 | 16 | 1, 1); \
                 INSERT INTO tags (id, name) VALUES (1, 'Sea'); \
                 INSERT INTO item_tags (tag_id, item_id) VALUES (1, 1); \
                 INSERT INTO shotwell_tags (name, path, tag_id) VALUES ('Sea', 'Sea', 1); \
                 INSERT INTO shotwell_item_tags (item_id, name) VALUES (1, 'Sea'); \
                 INSERT INTO shotwell_items (shotwell_kind, shotwell_id, item_id, \
                    shotwell_path, flags, rating, transformations) \
                    VALUES (0, 1, 1, X'2F61', 0, 0, '[adjustments]\nexposure=1\n');",
            )
            .expect("insert");

        let store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        assert!(
            !tables(&store.connection)
                .iter()
                .any(|table| table.starts_with("shotwell"))
        );
        // The store cannot read Shotwell's edits: only the rotation shows.
        let edited: Vec<(i64, String)> = store
            .edited_photos()
            .expect("edits")
            .into_iter()
            .map(|photo| (photo.item.get(), photo.transformations))
            .collect();
        assert_eq!(edited, [(2, String::new())]);
        // Who set the date is no longer told.
        let marks: Vec<i64> = store
            .connection
            .prepare("SELECT edited FROM media_items ORDER BY id")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("rows");
        assert_eq!(marks, [0, 32 | 1]);
        assert_eq!(
            store.tagged_count(glister_domain::TagId::new(1).expect("id")),
            Ok(1)
        );
    }

    #[test]
    fn upgrading_a_library_keeps_a_copy_of_it_as_it_was() {
        let dir = tempfile::tempdir().expect("dir");
        let file = library_at(dir.path(), 1);

        crate::LibraryStore::open(&file).expect("upgrade");

        let kept = copies(dir.path());
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(
            kept[0].starts_with(&format!("library.db.before-v{CURRENT_SCHEMA_VERSION}-")),
            "{kept:?}"
        );
        assert_eq!(version_and_albums(&dir.path().join(&kept[0])), (1, 1));
        assert_eq!(
            version_and_albums(&file),
            (CURRENT_SCHEMA_VERSION, 1),
            "upgraded"
        );

        // Up to date, it is opened as it is.
        crate::LibraryStore::open(&file).expect("open again");
        assert_eq!(copies(dir.path()), kept);
    }

    #[test]
    fn a_library_that_cannot_be_copied_is_not_upgraded() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().expect("dir");
        // Its copy cannot be named after it: its name is not UTF-8.
        let name = std::ffi::OsStr::from_bytes(b"library\xff.db");
        let file = library_named(dir.path(), name, 1);

        let error = crate::LibraryStore::open(&file).err();

        assert!(
            matches!(error, Some(StoreError::BackupFailed(_))),
            "{error:?}"
        );
        assert_eq!(version_and_albums(&file), (1, 1), "left as it was");
    }

    #[test]
    fn the_three_newest_copies_stay() {
        let dir = tempfile::tempdir().expect("dir");
        // Newest by the time they were kept, then by version: versions
        // started again at 1 once.
        let copies = [
            "library.db.before-v9-100-1-0",
            "library.db.before-v10-200-1-0",
            "library.db.before-v2-300-1-0",
            "library.db.before-v3-300-1-0",
            "library.db.before-v4-400-1-0",
        ];
        let others = [
            "library.db",
            "other.db.before-v1-500-1-0",
            "library.db.before-vX-600-1-0",
        ];
        for name in copies.iter().chain(&others) {
            std::fs::write(dir.path().join(name), "").expect("file");
        }

        prune_backups(&dir.path().join("library.db"), "library.db.before-v");

        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .expect("list")
            .flatten()
            .map(|entry| entry.file_name().into_string().expect("UTF-8"))
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "library.db",
                "library.db.before-v2-300-1-0",
                "library.db.before-v3-300-1-0",
                "library.db.before-v4-400-1-0",
                "library.db.before-vX-600-1-0",
                "other.db.before-v1-500-1-0",
            ]
        );
    }

    /// The copies kept beside `dir`'s library, by name.
    fn copies(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .expect("list")
            .flatten()
            .map(|entry| entry.file_name().into_string().expect("UTF-8"))
            .filter(|name| name.contains(".before-") || name.contains(".partial-"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_new_library_needs_no_copy() {
        let dir = tempfile::tempdir().expect("dir");
        crate::LibraryStore::open(dir.path().join("library.db")).expect("create");
        assert!(copies(dir.path()).is_empty());
    }

    #[test]
    fn a_version_2_library_upgrades_with_tag_suggestions_off() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 2).expect("version 2");
        let mut store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        assert_eq!(store.tag_suggestions_enabled(), Ok(false));
        store.set_tag_suggestions_enabled(true).expect("on");
        assert_eq!(store.tag_suggestions_enabled(), Ok(true));
    }

    #[test]
    fn a_version_7_library_upgrades_with_a_bare_grid() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 7).expect("version 7");
        let mut store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        assert_eq!(store.grid_labels(), Ok((false, false)));
        store.set_grid_labels(false, true).expect("places on");
        assert_eq!(store.grid_labels(), Ok((false, true)));
    }

    #[test]
    fn a_version_8_library_upgrades_with_a_map_of_the_whole_world() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 8).expect("version 8");
        connection
            .execute("UPDATE preferences SET grid_places = 1", [])
            .expect("a choice made before");
        let mut store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        assert_eq!(store.grid_labels(), Ok((false, true)));
        assert_eq!(store.place_map_width_km(), Ok(None));
        store.set_place_map_width_km(Some(2000)).expect("closer");
        assert_eq!(store.place_map_width_km(), Ok(Some(2000)));
    }

    #[test]
    fn a_version_9_library_upgrades_with_heavy_pictures_made_at_quality_90() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 9).expect("version 9");
        connection
            .execute("UPDATE preferences SET photo_encoding = 0", [])
            .expect("a choice made before");
        let mut store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        let jpeg = glister_domain::PhotoRescaling {
            encoding: glister_domain::PhotoEncoding::Jpeg,
            ..glister_domain::PhotoRescaling::default()
        };
        assert_eq!(store.photo_rescaling(), Ok(jpeg));
        let finer = glister_domain::PhotoRescaling {
            quality: 95,
            ..jpeg
        };
        store.set_photo_rescaling(finer).expect("finer");
        assert_eq!(store.photo_rescaling(), Ok(finer));
    }

    #[test]
    fn a_version_5_library_upgrades_with_its_albums_at_the_top() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 5).expect("version 5");
        connection
            .execute_batch(
                "INSERT INTO albums (name) VALUES ('kept'); \
                 INSERT INTO albums (name, search_query) VALUES ('smart', 'sea');",
            )
            .expect("albums");
        let mut store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        let albums = store.albums().expect("albums");
        assert_eq!(albums.len(), 2);
        assert!(albums.iter().all(|album| album.folder.is_none()));
        // A folder is a name: never an empty one.
        store
            .place_albums(&[(albums[0].id, Some("Trips".to_owned()))])
            .expect("into a folder");
        let placed = store.albums().expect("albums");
        assert_eq!(placed[1].id, albums[0].id);
        assert_eq!(placed[1].folder.as_deref(), Some("Trips"));
        assert!(
            store
                .place_albums(&[(albums[1].id, Some(String::new()))])
                .is_err()
        );
    }

    #[test]
    fn a_version_6_library_upgrades_with_no_place_written_to_a_sidecar() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 6).expect("version 6");
        // A located item whose date the user changed: its sidecar mirrors
        // its edited values, of which its position, the file's, is none.
        connection
            .execute_batch(
                "INSERT INTO media_items (kind, relative_path, file_size, mime_type, \
                    imported_at_unix, orientation, latitude, longitude, edited, sidecar_mirror, \
                    captured_local, sidecar_captured_local) \
                 VALUES (0, CAST('a.jpg' AS BLOB), 1, 'image/jpeg', 0, 1, 48.86, 2.35, 1, 1, 5, \
                         5);",
            )
            .expect("an item");
        let mut store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        assert_eq!(store.sidecars_due(), Ok(Vec::new()));
        // Set by hand from then on, it is due.
        let id = glister_domain::MediaItemId::new(1).expect("id");
        let place = glister_domain::GeoPoint::new(45.76, 4.84).expect("place");
        store.set_locations(&[id], place).expect("set");
        let due = store.sidecars_due().expect("due");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].wanted.location, Some(place));
        assert_eq!(due[0].written.location, None);
    }

    #[test]
    fn a_version_4_library_upgrades_keeping_the_photos_described() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 4).expect("version 4");
        // A photo described, one that could not be decoded, one whose
        // vector has no direction, and a video.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, orientation, edited, file_facts_read) VALUES \
                    (1, 0, X'61', 10, 'image/jpeg', 0, 1, 0, 1), \
                    (2, 0, X'62', 10, 'image/jpeg', 0, 1, 0, 1), \
                    (3, 0, X'63', 10, 'image/jpeg', 0, 1, 0, 1), \
                    (4, 1, X'64', 10, 'video/mp4', 0, 1, 0, 1); \
                 INSERT INTO photo_themes (item_id, embedder, vector) VALUES \
                    (2, 'one', NULL), (3, 'one', zeroblob(1536));",
            )
            .expect("insert");
        // Unit length: 0.6 and -0.8, then zeros.
        let mut vector = vec![0.0_f32; crate::THEME_VALUES];
        (vector[0], vector[1]) = (0.6, -0.8);
        let stored: Vec<u8> = vector
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        connection
            .execute(
                "INSERT INTO photo_themes (item_id, embedder, vector) VALUES (1, 'one', ?1)",
                [stored],
            )
            .expect("insert a theme");

        let store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        assert!(!tables(&store.connection).contains(&"photo_themes".to_owned()));
        let id = |value| glister_domain::MediaItemId::new(value).expect("id");
        // The same direction, to a byte's precision.
        let mut kept = vec![0_u8; crate::THEME_VALUES];
        (kept[0], kept[1]) = (95, -127_i8 as u8);
        assert_eq!(store.theme_vectors("one"), Ok(vec![(id(1), kept)]));
        // The photo described and the undecodable one are not described
        // again; the one without a direction is, and the video for the
        // first time.
        let pending: Vec<_> = store
            .items_without_theme("one")
            .expect("list")
            .iter()
            .map(|file| file.id)
            .collect();
        assert_eq!(pending, [id(4), id(3)]);
    }

    #[test]
    fn a_database_from_a_newer_build_is_refused() {
        let mut connection = Connection::open_in_memory().expect("open");
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 1)
            .expect("set version");

        assert_eq!(
            apply_pending(&mut connection),
            Err(StoreError::DatabaseAhead {
                current: CURRENT_SCHEMA_VERSION + 1,
                supported: CURRENT_SCHEMA_VERSION,
            })
        );
    }

    #[test]
    fn an_unversioned_database_with_tables_is_refused() {
        let mut connection = Connection::open_in_memory().expect("open");
        connection
            .execute_batch("CREATE TABLE PhotoTable (id INTEGER PRIMARY KEY);")
            .expect("create");

        assert_eq!(
            apply_pending(&mut connection),
            Err(StoreError::UnversionedDatabaseNotEmpty)
        );
    }
}
