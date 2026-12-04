// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Ordered schema migrations. Each advances `PRAGMA user_version` by one,
//! in its own transaction. Never edit, reorder or merge an applied
//! migration: append a new one.

use rusqlite::Connection;

use crate::{
    StoreError, StoreResult,
    schema::{
        SCHEMA_V1_SQL, SCHEMA_V2_SQL, SCHEMA_V3_SQL, SCHEMA_V4_SQL, SCHEMA_V5_SQL, SCHEMA_V6_SQL,
        SCHEMA_V7_SQL, SCHEMA_V8_SQL, SCHEMA_V9_SQL, SCHEMA_V10_SQL, SCHEMA_V11_SQL,
        SCHEMA_V12_SQL, SCHEMA_V13_SQL,
    },
};

struct Migration {
    version: u32,
    description: &'static str,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        description: "initial schema",
        sql: SCHEMA_V1_SQL,
    },
    Migration {
        version: 2,
        description: "file facts and the library root",
        sql: SCHEMA_V2_SQL,
    },
    Migration {
        version: 3,
        description: "people: faces, persons and the face scanner's state",
        sql: SCHEMA_V3_SQL,
    },
    Migration {
        version: 4,
        description: "keep Shotwell import records when an id is reused",
        sql: SCHEMA_V4_SQL,
    },
    Migration {
        version: 5,
        description: "people: hidden people and photos the face worker cannot analyse",
        sql: SCHEMA_V5_SQL,
    },
    Migration {
        version: 6,
        description: "preferences: the viewer's blurred fill",
        sql: SCHEMA_V6_SQL,
    },
    Migration {
        version: 7,
        description: "people: the main face the user chose for a person",
        sql: SCHEMA_V7_SQL,
    },
    Migration {
        version: 8,
        description: "the values the user corrected",
        sql: SCHEMA_V8_SQL,
    },
    Migration {
        version: 9,
        description: "albums: ids never reused, names never empty",
        sql: SCHEMA_V9_SQL,
    },
    Migration {
        version: 10,
        description: "what each item's XMP sidecar holds",
        sql: SCHEMA_V10_SQL,
    },
    Migration {
        version: 11,
        description: "which import brought each item in",
        sql: SCHEMA_V11_SQL,
    },
    Migration {
        version: 12,
        description: "each item's content hash",
        sql: SCHEMA_V12_SQL,
    },
    Migration {
        version: 13,
        description: "the hashes of the files imports read",
        sql: SCHEMA_V13_SQL,
    },
];

pub(crate) const CURRENT_SCHEMA_VERSION: u32 = 13;

const _: () = {
    assert!(MIGRATIONS.len() == CURRENT_SCHEMA_VERSION as usize);
    let mut index = 0;
    while index < MIGRATIONS.len() {
        assert!(MIGRATIONS[index].version == index as u32 + 1);
        index += 1;
    }
};

/// Bring the database to the current schema version.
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
                "events",
                "face_index",
                "face_rejections",
                "face_scans",
                "face_suggestions",
                "faces",
                "item_tags",
                "library",
                "media_items",
                "persons",
                "preferences",
                "shotwell_events",
                "shotwell_items",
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

    #[test]
    fn a_version_1_library_upgrades_and_keeps_its_items() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 1).expect("version 1");
        connection
            .execute_batch(
                "INSERT INTO media_items (kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES (0, X'612E6A7067', 10, 'image/jpeg', 0);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        assert_eq!(user_version(&connection), Ok(CURRENT_SCHEMA_VERSION));
        let unread: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM media_items WHERE file_facts_read = 0",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(unread, 1);
    }

    #[test]
    fn a_version_2_library_upgrades_with_people_off() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 2).expect("version 2");
        connection
            .execute_batch(
                "INSERT INTO media_items (kind, relative_path, file_size, mime_type, \
                    imported_at_unix, file_facts_read) VALUES (0, X'612E6A7067', 10, 'image/jpeg', 0, 1);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");
        apply_pending(&mut connection).expect("again");

        assert_eq!(user_version(&connection), Ok(CURRENT_SCHEMA_VERSION));
        let (items, enabled, next_face_id): (i64, bool, i64) = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM media_items WHERE file_facts_read = 1), \
                        enabled, next_face_id FROM face_index",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("read");
        assert_eq!((items, enabled, next_face_id), (1, false, 1));
        let violations: i64 = connection
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .expect("foreign key check");
        assert_eq!(violations, 0);
    }

    #[test]
    fn a_version_4_library_keeps_its_people_shown_and_its_scans_valid() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 4).expect("version 4");
        connection
            .execute_batch(
                "INSERT INTO media_items (kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES (0, X'612E6A7067', 10, 'image/jpeg', 0);
                 INSERT INTO persons (name) VALUES ('A');
                 INSERT INTO face_scans (item_id, embedder) VALUES (1, 'model');",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let (hidden, failed): (i64, i64) = connection
            .query_row(
                "SELECT (SELECT hidden FROM persons), (SELECT failed FROM face_scans)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("read");
        assert_eq!((hidden, failed), (0, 0));
    }

    #[test]
    fn a_version_5_library_upgrades_with_the_viewer_fill_on() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 5).expect("version 5");

        apply_pending(&mut connection).expect("upgrade");

        let on: bool = connection
            .query_row("SELECT viewer_blurred_fill FROM preferences", [], |row| {
                row.get(0)
            })
            .expect("the preference");
        assert!(on);
    }

    #[test]
    fn a_version_6_library_keeps_its_people_with_automatic_main_faces() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 6).expect("version 6");
        connection
            .execute_batch("INSERT INTO persons (name) VALUES ('A');")
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let main_face: Option<i64> = connection
            .query_row("SELECT main_face_id FROM persons", [], |row| row.get(0))
            .expect("read");
        assert_eq!(main_face, None);
    }

    #[test]
    fn a_version_7_library_remembers_what_shotwell_said() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 7).expect("version 7");
        // 1 is unread: its values are Shotwell's. 2 was read, and 4 is not
        // from Shotwell.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, favourite, trashed_at_unix, captured_local, latitude, \
                    longitude, title, file_facts_read) \
                    VALUES (1, 0, X'61', 10, 'image/jpeg', 0, 1, NULL, 100, 48.85, 2.35, \
                               'Beach', 0), \
                           (2, 0, X'62', 10, 'image/jpeg', 0, 0, 1000, 100, NULL, NULL, \
                               'From the file', 1), \
                           (4, 0, X'64', 10, 'image/jpeg', 0, 0, NULL, 100, NULL, NULL, \
                               NULL, 1);
                 INSERT INTO shotwell_items (shotwell_kind, shotwell_id, item_id, \
                    shotwell_path, flags, rating) \
                    VALUES (0, 1, 1, X'2F61', 0, 5), (0, 2, 2, X'2F62', 0, 0), \
                           (0, 3, NULL, X'2F63', 0, 5);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let marks: Vec<(i64, bool, bool)> = connection
            .prepare(
                "SELECT shotwell_id, favourite, trashed FROM shotwell_items \
                 ORDER BY shotwell_id",
            )
            .expect("prepare")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("read");
        assert_eq!(
            marks,
            [(1, true, false), (2, false, true), (3, false, false)]
        );
        type Values = (
            i64,
            bool,
            Option<i64>,
            Option<f64>,
            Option<f64>,
            Option<String>,
            Option<String>,
        );
        let values: Vec<Values> = connection
            .prepare(
                "SELECT shotwell_id, described, exposure_time, latitude, longitude, title, \
                    comment FROM shotwell_items ORDER BY shotwell_id",
            )
            .expect("prepare")
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("read");
        assert_eq!(
            values,
            [
                (
                    1,
                    true,
                    None,
                    Some(48.85),
                    Some(2.35),
                    Some("Beach".to_owned()),
                    None
                ),
                (2, false, None, None, None, None, None),
                (3, false, None, None, None, None, None),
            ]
        );
        // The file read before is compared with Shotwell's values again.
        let unread: Vec<i64> = connection
            .prepare("SELECT id FROM media_items WHERE file_facts_read = 0 ORDER BY id")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("read");
        assert_eq!(unread, [1, 2]);
    }

    #[test]
    fn a_version_7_library_keeps_its_items_with_nothing_edited() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 7).expect("version 7");
        connection
            .execute_batch(
                "INSERT INTO media_items (kind, relative_path, file_size, mime_type, \
                    imported_at_unix, captured_local, title, file_facts_read) \
                    VALUES (0, X'612E6A7067', 10, 'image/jpeg', 0, 100, 'A', 1);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let (edited, captured, title): (i64, i64, String) = connection
            .query_row(
                "SELECT edited, captured_local, title FROM media_items",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("read");
        assert_eq!((edited, captured, title.as_str()), (0, 100, "A"));
    }

    /// Albums made before version 9 keep their rows and items, and their
    /// ids are not handed out again, from version `from` on.
    fn albums_upgrade_from(from: u32) {
        let mut connection = Connection::open_in_memory().expect("open");
        connection
            .execute_batch("PRAGMA foreign_keys = ON;")
            .expect("foreign keys");
        apply_through(&mut connection, from).expect("old version");
        connection
            .execute_batch(
                "INSERT INTO media_items (kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES (0, X'612E6A7067', 10, 'image/jpeg', 0);
                 INSERT INTO albums (id, name) VALUES (1, 'One'), (2, ''), (3, 'Three');
                 INSERT INTO album_items (album_id, item_id) VALUES (3, 1);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let read = |sql: &str| -> i64 {
            connection
                .query_row(sql, [], |row| row.get(0))
                .expect("read")
        };
        assert_eq!(read("SELECT COUNT(*) FROM albums"), 3);
        let unnamed: String = connection
            .query_row("SELECT name FROM albums WHERE id = 2", [], |row| row.get(0))
            .expect("the unnamed album");
        assert_eq!(unnamed, "Album", "an empty name gets a plain one");
        assert_eq!(
            read("SELECT album_id FROM album_items WHERE item_id = 1"),
            3
        );
        // The deleted album's id is not handed out again.
        connection
            .execute_batch(
                "DELETE FROM albums WHERE id = 3; INSERT INTO albums (name) VALUES ('New');",
            )
            .expect("replace");
        assert_eq!(read("SELECT id FROM albums WHERE name = 'New'"), 4);
        assert_eq!(read("SELECT COUNT(*) FROM album_items"), 0, "cascaded");
        assert!(
            connection
                .execute("INSERT INTO albums (name) VALUES ('')", [])
                .is_err(),
            "an empty name"
        );
        let (parent, index): (String, i64) = connection
            .query_row(
                "SELECT (SELECT \"table\" FROM pragma_foreign_key_list('album_items') \
                         WHERE \"from\" = 'album_id'), \
                        (SELECT COUNT(*) FROM sqlite_schema WHERE name = 'album_items_item')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("schema");
        assert_eq!((parent.as_str(), index), ("albums", 1));
        assert_eq!(read("SELECT COUNT(*) FROM pragma_foreign_key_check"), 0);
    }

    #[test]
    fn a_version_8_library_keeps_its_albums_and_never_reuses_their_ids() {
        albums_upgrade_from(8);
    }

    #[test]
    fn a_version_7_library_keeps_its_albums_through_every_upgrade() {
        albums_upgrade_from(7);
    }

    /// Items with an edited capture time, from version `from` on, are due
    /// in their sidecars once upgraded; the others are not.
    fn sidecars_due_after_upgrade_from(from: u32) {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, from).expect("old version");
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, captured_local, edited) \
                    VALUES (1, 0, X'61', 10, 'image/jpeg', 0, 100, 1), \
                           (2, 0, X'62', 10, 'image/jpeg', 0, 200, 0);",
            )
            .expect("insert");

        let store = crate::LibraryStore::from_connection(connection).expect("upgrade");

        let due: Vec<i64> = store
            .sidecars_due()
            .expect("due")
            .iter()
            .map(|due| due.id.get())
            .collect();
        assert_eq!(due, [1]);
        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
    }

    #[test]
    fn a_version_9_library_has_its_edited_capture_times_due_in_sidecars() {
        sidecars_due_after_upgrade_from(9);
    }

    #[test]
    fn a_version_7_library_upgrades_all_the_way_with_no_sidecar_due() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 7).expect("version 7");
        connection
            .execute_batch(
                "INSERT INTO media_items (kind, relative_path, file_size, mime_type, \
                    imported_at_unix, captured_local) VALUES (0, X'61', 10, 'image/jpeg', 0, 100);",
            )
            .expect("insert");

        let store = crate::LibraryStore::from_connection(connection).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        assert_eq!(store.sidecars_due(), Ok(Vec::new()));
    }

    #[test]
    fn two_connections_opening_an_old_library_at_once_both_succeed() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let path = folder.path().join("library.db");
        // As Glister leaves it: in WAL mode, which is persistent.
        let mut connection = Connection::open(&path).expect("open");
        connection
            .execute_batch("PRAGMA journal_mode = WAL;")
            .expect("WAL");
        apply_through(&mut connection, 1).expect("version 1");
        drop(connection);
        let open = |path: std::path::PathBuf| {
            std::thread::spawn(move || crate::LibraryStore::open(path).map(|_| ()))
        };
        let (first, second) = (open(path.clone()), open(path));
        assert_eq!(first.join().expect("no panic"), Ok(()));
        assert_eq!(second.join().expect("no panic"), Ok(()));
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

    #[test]
    fn a_version_10_library_takes_each_run_of_imports_for_one() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 10).expect("version 10");
        // Two runs: 100 to 1,300 (no gap over 10 minutes), then 5,000.
        // Ids out of import order, as a Shotwell import may leave them.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES
                    (1, 0, X'61', 10, 'image/jpeg', 700),
                    (2, 0, X'62', 10, 'image/jpeg', 100),
                    (3, 0, X'63', 10, 'image/jpeg', 1300),
                    (4, 0, X'64', 10, 'image/jpeg', 5000),
                    (5, 0, X'65', 10, 'image/jpeg', 100);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let batches: Vec<(i64, i64)> = connection
            .prepare("SELECT id, import_batch FROM media_items ORDER BY id")
            .expect("prepare")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("batches");
        assert_eq!(batches, [(1, 100), (2, 100), (3, 100), (4, 5000), (5, 100)]);
    }

    #[test]
    fn a_version_11_library_keeps_its_items_without_a_content_hash() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 11).expect("version 11");
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, import_batch, trashed_at_unix) \
                    VALUES (1, 0, X'61', 10, 'image/jpeg', 100, 100, NULL), \
                           (2, 1, X'62', 20, 'video/mp4', 100, 100, 500);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let rows: Vec<(i64, i64, Option<Vec<u8>>)> = connection
            .prepare("SELECT id, file_size, content_hash FROM media_items ORDER BY id")
            .expect("prepare")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("rows");
        assert_eq!(rows, [(1, 10, None), (2, 20, None)]);
        assert!(
            connection
                .execute(
                    "UPDATE media_items SET content_hash = X'00' WHERE id = 1",
                    []
                )
                .is_err(),
            "a hash is 32 bytes"
        );
        connection
            .execute(
                "UPDATE media_items SET content_hash = zeroblob(32) WHERE id = 1",
                [],
            )
            .expect("a 32-byte hash");
    }

    #[test]
    fn a_version_12_library_keeps_its_items_and_knows_no_source_file() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 12).expect("version 12");
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, import_batch, content_hash) \
                    VALUES (1, 0, X'61', 10, 'image/jpeg', 100, 100, zeroblob(32));",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let (items, sources): (i64, i64) = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM media_items WHERE content_hash IS NOT NULL), \
                        (SELECT COUNT(*) FROM source_files)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("counts");
        assert_eq!((items, sources), (1, 0));
        assert!(
            connection
                .execute(
                    "INSERT INTO source_files VALUES ('file:///a.jpg', 1, 2, X'00')",
                    []
                )
                .is_err(),
            "a hash is 32 bytes"
        );
    }
}
