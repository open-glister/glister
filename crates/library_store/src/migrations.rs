// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Ordered schema migrations. Each advances `PRAGMA user_version` by one,
//! in its own transaction. Never edit, reorder or merge an applied
//! migration: append a new one.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::{
    StoreError, StoreResult,
    schema::{
        SCHEMA_V1_SQL, SCHEMA_V2_SQL, SCHEMA_V3_SQL, SCHEMA_V4_SQL, SCHEMA_V5_SQL, SCHEMA_V6_SQL,
        SCHEMA_V7_SQL, SCHEMA_V8_SQL, SCHEMA_V9_SQL, SCHEMA_V10_SQL, SCHEMA_V11_SQL,
        SCHEMA_V12_SQL, SCHEMA_V13_SQL, SCHEMA_V14_SQL, SCHEMA_V15_SQL, SCHEMA_V16_SQL,
        SCHEMA_V17_SQL, SCHEMA_V18_SQL, SCHEMA_V19_SQL, SCHEMA_V20_SQL, SCHEMA_V21_SQL,
        SCHEMA_V22_SQL, SCHEMA_V23_SQL, SCHEMA_V24_SQL, SCHEMA_V25_SQL, SCHEMA_V26_SQL,
        SCHEMA_V27_SQL, SCHEMA_V28_SQL, SCHEMA_V29_SQL, SCHEMA_V30_SQL, SCHEMA_V31_SQL,
        SCHEMA_V32_SQL, SCHEMA_V33_SQL, SCHEMA_V34_SQL, SCHEMA_V35_SQL,
    },
    shotwell::shotwell_levels,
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
        description: "initial schema",
        sql: SCHEMA_V1_SQL,
        then: None,
    },
    Migration {
        version: 2,
        description: "file facts and the library root",
        sql: SCHEMA_V2_SQL,
        then: None,
    },
    Migration {
        version: 3,
        description: "people: faces, persons and the face scanner's state",
        sql: SCHEMA_V3_SQL,
        then: None,
    },
    Migration {
        version: 4,
        description: "keep Shotwell import records when an id is reused",
        sql: SCHEMA_V4_SQL,
        then: None,
    },
    Migration {
        version: 5,
        description: "people: hidden people and photos the face worker cannot analyse",
        sql: SCHEMA_V5_SQL,
        then: None,
    },
    Migration {
        version: 6,
        description: "preferences: the viewer's blurred fill",
        sql: SCHEMA_V6_SQL,
        then: None,
    },
    Migration {
        version: 7,
        description: "people: the main face the user chose for a person",
        sql: SCHEMA_V7_SQL,
        then: None,
    },
    Migration {
        version: 8,
        description: "the values the user corrected",
        sql: SCHEMA_V8_SQL,
        then: None,
    },
    Migration {
        version: 9,
        description: "albums: ids never reused, names never empty",
        sql: SCHEMA_V9_SQL,
        then: None,
    },
    Migration {
        version: 10,
        description: "what each item's XMP sidecar holds",
        sql: SCHEMA_V10_SQL,
        then: None,
    },
    Migration {
        version: 11,
        description: "which import brought each item in",
        sql: SCHEMA_V11_SQL,
        then: None,
    },
    Migration {
        version: 12,
        description: "each item's content hash",
        sql: SCHEMA_V12_SQL,
        then: None,
    },
    Migration {
        version: 13,
        description: "the hashes of the files imports read",
        sql: SCHEMA_V13_SQL,
        then: None,
    },
    Migration {
        version: 14,
        description: "tags: a tree, the tags from Shotwell, and those written to sidecars",
        sql: SCHEMA_V14_SQL,
        then: Some(shotwell_paths_to_tree),
    },
    Migration {
        version: 15,
        description: "whether exported copies carry tags",
        sql: SCHEMA_V15_SQL,
        then: None,
    },
    Migration {
        version: 16,
        description: "videos from Shotwell read again for their rotation",
        sql: SCHEMA_V16_SQL,
        then: None,
    },
    Migration {
        version: 17,
        description: "keeping the library organised, and the journal of its moves",
        sql: SCHEMA_V17_SQL,
        then: None,
    },
    Migration {
        version: 18,
        description: "preferences: videos playing on hover",
        sql: SCHEMA_V18_SQL,
        then: None,
    },
    Migration {
        version: 19,
        description: "the items by the month and day of their capture",
        sql: SCHEMA_V19_SQL,
        then: None,
    },
    Migration {
        version: 20,
        description: "smart albums: an album's saved search",
        sql: SCHEMA_V20_SQL,
        then: None,
    },
    Migration {
        version: 21,
        description: "hidden items",
        sql: SCHEMA_V21_SQL,
        then: None,
    },
    Migration {
        version: 22,
        description: "preferences: a person's page on their faces",
        sql: SCHEMA_V22_SQL,
        then: None,
    },
    Migration {
        version: 23,
        description: "perceptual signatures, and the user's decisions about duplicates",
        sql: SCHEMA_V23_SQL,
        then: None,
    },
    Migration {
        version: 24,
        description: "replaced files, and the journal of replacements",
        sql: SCHEMA_V24_SQL,
        then: None,
    },
    Migration {
        version: 25,
        description: "preferences: how heavy pictures are shrunk",
        sql: SCHEMA_V25_SQL,
        then: None,
    },
    Migration {
        version: 26,
        description: "preferences: how heavy videos are re-encoded",
        sql: SCHEMA_V26_SQL,
        then: None,
    },
    Migration {
        version: 27,
        description: "each item's file's modification time",
        sql: SCHEMA_V27_SQL,
        then: None,
    },
    Migration {
        version: 28,
        description: "each located item's place name",
        sql: SCHEMA_V28_SQL,
        then: None,
    },
    Migration {
        version: 29,
        description: "sidecars mirroring titles and comments of the items changed from now on",
        sql: SCHEMA_V29_SQL,
        then: None,
    },
    Migration {
        version: 30,
        description: "photos rotated in Glister, and the orientation their sidecars hold",
        sql: SCHEMA_V30_SQL,
        then: None,
    },
    Migration {
        version: 31,
        description: "preferences: how much of the machine background work uses",
        sql: SCHEMA_V31_SQL,
        then: None,
    },
    Migration {
        version: 32,
        description: "what each photo shows, for tag suggestions",
        sql: SCHEMA_V32_SQL,
        then: None,
    },
    Migration {
        version: 33,
        description: "preferences: whether shared copies leave without their location",
        sql: SCHEMA_V33_SQL,
        then: None,
    },
    Migration {
        version: 34,
        description: "preferences: whether exported copies carry no metadata at all",
        sql: SCHEMA_V34_SQL,
        then: None,
    },
    Migration {
        version: 35,
        description: "how far each device folder was imported",
        sql: SCHEMA_V35_SQL,
        then: None,
    },
];

pub(crate) const CURRENT_SCHEMA_VERSION: u32 = 35;

const _: () = {
    assert!(MIGRATIONS.len() == CURRENT_SCHEMA_VERSION as usize);
    let mut index = 0;
    while index < MIGRATIONS.len() {
        assert!(MIGRATIONS[index].version == index as u32 + 1);
        index += 1;
    }
};

/// Bring the database to the current schema version.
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
/// version they were kept for, then by time. A copy that cannot be
/// removed stays.
fn prune_backups(file: &Path, prefix: &str) {
    let Some(folder) = file.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut copies: Vec<((u32, u64), std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let mut parts = name.to_str()?.strip_prefix(prefix)?.split('-');
            let version = parts.next()?.parse().ok()?;
            let time = parts.next()?.parse().ok()?;
            Some(((version, time), entry.path()))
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

/// Migration 14's step: each tag Shotwell named by its path
/// (`/Places/Paris`), imported with that name until now, becomes a tag
/// named after its last level ("Paris"), under a tag for each level above
/// it ("Places" at the top), created where missing. Shorter paths go
/// first, so a tag that is a parent keeps its id. Where a tag of that name
/// sits there already (the flat tag "Places", which Shotwell renames
/// `/Places` once it has children), the two become one: the tag there
/// keeps its id and gains the other's items. Empty levels (`//`) are skipped; a
/// name of slashes alone stays as it is. `shotwell_tags` follows: each
/// Shotwell name, and each level above it, maps to its tag and its path.
fn shotwell_paths_to_tree(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    let mut paths: Vec<(i64, String)> = transaction
        .prepare("SELECT id, name FROM tags WHERE name LIKE '/%' ORDER BY id")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    // A stable sort: same-length paths stay in id order.
    paths.sort_by_key(|(_, path)| shotwell_levels(path).len());
    let mut find = transaction
        .prepare("SELECT id FROM tags WHERE parent_id IS ?1 AND name = ?2 ORDER BY id LIMIT 1")?;
    let mut create = transaction.prepare("INSERT INTO tags (parent_id, name) VALUES (?1, ?2)")?;
    let mut place =
        transaction.prepare("UPDATE tags SET parent_id = ?2, name = ?3 WHERE id = ?1")?;
    let mut map = transaction.prepare(
        "INSERT INTO shotwell_tags (name, path, tag_id) VALUES (?1, ?2, ?3) \
         ON CONFLICT DO UPDATE SET path = excluded.path",
    )?;
    for (id, path) in paths {
        let names = shotwell_levels(&path);
        if names == [path.as_str()] {
            continue;
        }
        let Some((name, above)) = names.split_last() else {
            continue;
        };
        let mut parent: Option<i64> = None;
        for (depth, level) in above.iter().enumerate() {
            let found: Option<i64> = find
                .query_row(params![parent, level], |row| row.get(0))
                .optional()?;
            let tag = match found {
                Some(found) => found,
                None => {
                    create.execute(params![parent, level])?;
                    transaction.last_insert_rowid()
                }
            };
            let levels = &names[..=depth];
            map.execute(params![
                format!("/{}", levels.join("/")),
                levels.join("|"),
                tag
            ])?;
            parent = Some(tag);
        }
        map.execute(params![path, names.join("|"), id])?;
        let existing: Option<i64> = find
            .query_row(params![parent, name], |row| row.get(0))
            .optional()?;
        match existing {
            Some(existing) => merge_tag(transaction, id, existing)?,
            None => {
                place.execute(params![id, parent, name])?;
            }
        }
    }
    Ok(())
}

/// Migration 14: the tag `from`, a path not yet placed (so no tag sits
/// under it), becomes the tag `into`: its items, and the Shotwell names
/// that map to it, join `into`.
fn merge_tag(transaction: &Transaction<'_>, from: i64, into: i64) -> rusqlite::Result<()> {
    transaction.execute(
        "INSERT INTO item_tags (tag_id, item_id) \
         SELECT ?2, item_id FROM item_tags WHERE tag_id = ?1 \
         ON CONFLICT DO NOTHING",
        params![from, into],
    )?;
    transaction.execute(
        "UPDATE shotwell_tags SET tag_id = ?2 WHERE tag_id = ?1",
        params![from, into],
    )?;
    // Its own memberships go with it.
    transaction.execute("DELETE FROM tags WHERE id = ?1", [from])?;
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
                "library",
                "media_items",
                "persons",
                "photo_themes",
                "picture_signatures",
                "places",
                "preferences",
                "replaced_files",
                "shotwell_events",
                "shotwell_item_tags",
                "shotwell_items",
                "shotwell_tags",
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
    fn a_version_14_library_upgrades_with_tags_left_out_of_exports() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 14).expect("version 14");

        apply_pending(&mut connection).expect("upgrade");

        let on: bool = connection
            .query_row("SELECT export_tags FROM preferences", [], |row| row.get(0))
            .expect("the preference");
        assert!(!on);
    }

    #[test]
    fn a_version_33_library_upgrades_with_exports_keeping_their_metadata() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 33).expect("version 33");

        apply_pending(&mut connection).expect("upgrade");

        let on: bool = connection
            .query_row("SELECT remove_all_metadata FROM preferences", [], |row| {
                row.get(0)
            })
            .expect("the preference");
        assert!(!on);
    }

    #[test]
    fn a_version_32_library_upgrades_with_the_location_removed_from_copies() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 32).expect("version 32");

        apply_pending(&mut connection).expect("upgrade");

        let on: bool = connection
            .query_row("SELECT remove_location FROM preferences", [], |row| {
                row.get(0)
            })
            .expect("the preference");
        assert!(on);
    }

    #[test]
    fn a_version_22_library_upgrades_with_every_photo_to_sign_and_no_choice() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 22).expect("version 22");
        connection
            .execute(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES (1, 0, X'61', 10, 'image/jpeg', 0)",
                [],
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let counts: (i64, i64, i64) = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM picture_signatures), \
                        (SELECT COUNT(*) FROM duplicate_keepers), \
                        (SELECT COUNT(*) FROM duplicate_dismissals)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("counts");
        assert_eq!(counts, (0, 0, 0));
        // A signature is 256 bytes, or none for a photo that cannot be read.
        connection
            .execute(
                "INSERT INTO picture_signatures (item_id, signature) VALUES (1, NULL)",
                [],
            )
            .expect("unreadable");
        assert!(
            connection
                .execute(
                    "UPDATE picture_signatures SET signature = X'00' WHERE item_id = 1",
                    [],
                )
                .is_err()
        );
    }

    #[test]
    fn a_version_23_library_upgrades_with_nothing_replaced() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 23).expect("version 23");
        connection
            .execute(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES (1, 0, X'61', 10, 'image/jpeg', 0)",
                [],
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let counts: (i64, i64) = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM replaced_files), \
                        (SELECT COUNT(*) FROM file_replacements)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("counts");
        assert_eq!(counts, (0, 0));
        // An item is never its own replaced file.
        assert!(
            connection
                .execute(
                    "INSERT INTO replaced_files (file_id, item_id) VALUES (1, 1)",
                    [],
                )
                .is_err()
        );
    }

    #[test]
    fn a_version_20_library_hides_what_shotwell_hid() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 20).expect("version 20");
        // From Shotwell: photos 1 (deprecated HIDDEN flag), 2 (rejected),
        // 3 (flagged), and videos 4 (rejected) and 5 (0x01, its trash
        // flag). 6 is not from Shotwell; Shotwell's 7 was deleted here.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES \
                    (1, 0, X'61', 10, 'image/jpeg', 0), (2, 0, X'62', 10, 'image/jpeg', 0), \
                    (3, 0, X'63', 10, 'image/jpeg', 0), (4, 1, X'64', 10, 'video/mp4', 0), \
                    (5, 1, X'65', 10, 'video/mp4', 0), (6, 0, X'66', 10, 'image/jpeg', 0);
                 INSERT INTO shotwell_items (shotwell_kind, shotwell_id, item_id, \
                    shotwell_path, flags, rating) VALUES \
                    (0, 1, 1, X'2F61', 1, 0), (0, 2, 2, X'2F62', 0, -1), \
                    (0, 3, 3, X'2F63', 16, 0), (1, 4, 4, X'2F64', 0, -1), \
                    (1, 5, 5, X'2F65', 1, 0), (0, 7, NULL, X'2F67', 1, 0);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let hidden: Vec<i64> = connection
            .prepare("SELECT id FROM media_items WHERE hidden = 1 ORDER BY id")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        assert_eq!(hidden, [1, 2, 4]);
        let remembered: Vec<i64> = connection
            .prepare("SELECT shotwell_id FROM shotwell_items WHERE hidden = 1 ORDER BY shotwell_id")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        assert_eq!(remembered, [1, 2, 4, 7]);
    }

    #[test]
    fn a_version_19_library_keeps_its_albums_as_made_by_hand() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 19).expect("version 19");
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES (1, 0, X'61', 10, 'image/jpeg', 0);
                 INSERT INTO albums (id, name) VALUES (1, 'Trip');
                 INSERT INTO album_items (album_id, item_id) VALUES (1, 1);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let (query, held): (Option<String>, i64) = connection
            .query_row(
                "SELECT search_query, (SELECT COUNT(*) FROM album_items WHERE album_id = 1) \
                 FROM albums WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("the album");
        assert_eq!((query, held), (None, 1));
        connection
            .execute(
                "INSERT INTO albums (name, search_query) VALUES ('Beach', 'beach 2019')",
                [],
            )
            .expect("a smart album");
        assert!(
            connection
                .execute(
                    "INSERT INTO albums (name, search_query) VALUES ('Empty', '')",
                    []
                )
                .is_err(),
            "a saved search is never empty"
        );
    }

    #[test]
    fn a_version_18_library_upgrades_with_its_items_by_month_and_day() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 18).expect("version 18");
        // 2025-12-04 12:00 and 2025-12-05 12:00 on the wall clock, and an
        // undated item.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, captured_local) VALUES \
                    (1, 0, X'61', 10, 'image/jpeg', 0, 1764849600), \
                    (2, 0, X'62', 10, 'image/jpeg', 0, 1764936000), \
                    (3, 0, X'63', 10, 'image/jpeg', 0, NULL);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let found: Vec<i64> = connection
            .prepare(
                "SELECT id FROM media_items INDEXED BY media_items_month_day \
                 WHERE trashed_at_unix IS NULL AND captured_local IS NOT NULL \
                   AND strftime('%m-%d', captured_local, 'unixepoch') = '12-04'",
            )
            .expect("the index")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("ids");
        assert_eq!(found, [1]);
    }

    #[test]
    fn a_version_17_library_upgrades_with_videos_playing_on_hover() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 17).expect("version 17");

        apply_pending(&mut connection).expect("upgrade");

        let on: bool = connection
            .query_row("SELECT play_videos_on_hover FROM preferences", [], |row| {
                row.get(0)
            })
            .expect("the preference");
        assert!(on);
    }

    #[test]
    fn a_version_21_library_upgrades_with_a_persons_page_on_their_photos() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 21).expect("version 21");

        apply_pending(&mut connection).expect("upgrade");

        let faces: bool = connection
            .query_row("SELECT person_page_faces FROM preferences", [], |row| {
                row.get(0)
            })
            .expect("the preference");
        assert!(!faces);
    }

    #[test]
    fn a_version_24_library_upgrades_keeping_every_pixel_of_heavy_pictures() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 24).expect("version 24");

        apply_pending(&mut connection).expect("upgrade");

        let (encoding, long_edge): (u8, u32) = connection
            .query_row(
                "SELECT photo_encoding, photo_long_edge FROM preferences",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("the preferences");
        assert_eq!((encoding, long_edge), (2, 4096));
        for wrong in [
            "UPDATE preferences SET photo_encoding = 3",
            "UPDATE preferences SET photo_long_edge = 2047",
            "UPDATE preferences SET photo_long_edge = 4100",
            "UPDATE preferences SET photo_long_edge = 8448",
        ] {
            assert!(connection.execute(wrong, []).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_version_25_library_upgrades_re_encoding_videos_as_hevc_at_full_size() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 25).expect("version 25");

        apply_pending(&mut connection).expect("upgrade");

        let (codec, quality, short_side): (u8, u8, u32) = connection
            .query_row(
                "SELECT video_codec, video_quality, video_max_short_side FROM preferences",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("the preferences");
        assert_eq!((codec, quality, short_side), (0, 3, 0));
        for wrong in [
            "UPDATE preferences SET video_codec = 2",
            "UPDATE preferences SET video_quality = 10",
            "UPDATE preferences SET video_quality = -1",
            "UPDATE preferences SET video_max_short_side = 1000",
        ] {
            assert!(connection.execute(wrong, []).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_version_16_library_upgrades_with_its_files_left_alone() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 16).expect("version 16");
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES (1, 0, X'61', 10, 'image/jpeg', 0);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let (organised, moves, items): (bool, i64, i64) = connection
            .query_row(
                "SELECT keep_organised, (SELECT COUNT(*) FROM file_moves), \
                        (SELECT COUNT(*) FROM media_items) FROM preferences",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("state");
        assert_eq!((organised, moves, items), (false, 0, 1));
        assert!(
            connection
                .execute(
                    "INSERT INTO file_moves (item_id, from_path, to_path, device, inode) \
                     VALUES (1, X'61', X'61', 1, 2)",
                    []
                )
                .is_err(),
            "a move goes somewhere else"
        );
        assert!(
            connection
                .execute(
                    "INSERT INTO file_moves (item_id, from_path, to_path, device, inode, \
                        sidecar_device) VALUES (1, X'61', X'62', 1, 2, 3)",
                    []
                )
                .is_err(),
            "a sidecar's identity is whole or absent"
        );
    }

    /// A library at `version` in `dir`, with one album, as an older build
    /// left it.
    fn library_at(dir: &Path, version: u32) -> std::path::PathBuf {
        let file = dir.join("library.db");
        let mut connection = Connection::open(&file).expect("open");
        // As Glister leaves it: in WAL mode, which is persistent.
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
    fn upgrading_a_library_keeps_a_copy_of_it_as_it_was() {
        let dir = tempfile::tempdir().expect("dir");
        let file = library_at(dir.path(), 15);

        crate::LibraryStore::open(&file).expect("upgrade");

        let kept = copies(dir.path());
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(
            kept[0].starts_with(&format!("library.db.before-v{CURRENT_SCHEMA_VERSION}-")),
            "{kept:?}"
        );
        assert_eq!(version_and_albums(&dir.path().join(&kept[0])), (15, 1));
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
    fn an_earlier_copy_for_the_same_upgrade_does_not_stand_for_a_new_one() {
        // A copy from an earlier try, before the library was used again by
        // an older build.
        let dir = tempfile::tempdir().expect("dir");
        let file = library_at(dir.path(), 15);
        let earlier = format!("library.db.before-v{CURRENT_SCHEMA_VERSION}-1-1-0");
        std::fs::write(dir.path().join(&earlier), "earlier").expect("earlier copy");

        crate::LibraryStore::open(&file).expect("upgrade");

        let kept = copies(dir.path());
        assert_eq!(kept.len(), 2, "{kept:?}");
        let new = kept
            .iter()
            .find(|name| **name != earlier)
            .expect("a new copy");
        assert_eq!(version_and_albums(&dir.path().join(new)), (15, 1));
    }

    #[test]
    fn only_the_newest_three_copies_are_kept() {
        let dir = tempfile::tempdir().expect("dir");
        let file = library_at(dir.path(), 15);
        for (version, time) in [(1, 9), (2, 5), (2, 7), (3, 1)] {
            std::fs::write(
                dir.path()
                    .join(format!("library.db.before-v{version}-{time}-1-0")),
                "old",
            )
            .expect("old copy");
        }

        crate::LibraryStore::open(&file).expect("upgrade");

        let kept = copies(dir.path());
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert!(kept.contains(&"library.db.before-v3-1-1-0".to_owned()));
        assert!(kept.contains(&"library.db.before-v2-7-1-0".to_owned()));
        assert!(kept.iter().any(|name| {
            name.starts_with(&format!("library.db.before-v{CURRENT_SCHEMA_VERSION}-"))
        }));
    }

    #[test]
    fn a_new_library_needs_no_copy() {
        let dir = tempfile::tempdir().expect("dir");
        crate::LibraryStore::open(dir.path().join("library.db")).expect("create");
        assert!(copies(dir.path()).is_empty());
    }

    #[test]
    fn two_connections_upgrading_at_once_keep_one_copy_as_it_was() {
        let dir = tempfile::tempdir().expect("dir");
        let file = library_at(dir.path(), 15);
        let open = |path: std::path::PathBuf| {
            std::thread::spawn(move || crate::LibraryStore::open(path).map(|_| ()))
        };
        let (first, second) = (open(file.clone()), open(file.clone()));
        assert_eq!(first.join().expect("no panic"), Ok(()));
        assert_eq!(second.join().expect("no panic"), Ok(()));

        // One copy: they upgrade in turn, and the second finds nothing to
        // do. Another process could still make a second, of the same state.
        let kept = copies(dir.path());
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(version_and_albums(&dir.path().join(&kept[0])), (15, 1));
    }

    #[test]
    fn a_version_15_library_reads_its_shotwell_videos_again() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 15).expect("version 15");
        // 1 is a photo and 2 a video from Shotwell; 3 is a video from
        // elsewhere. All were read.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, file_facts_read) \
                    VALUES (1, 0, X'61', 10, 'image/jpeg', 0, 1), \
                           (2, 1, X'62', 10, 'video/mp4', 0, 1), \
                           (3, 1, X'63', 10, 'video/mp4', 0, 1); \
                 INSERT INTO shotwell_items (shotwell_kind, shotwell_id, item_id, \
                    shotwell_path, flags, rating) \
                    VALUES (0, 1, 1, X'2F61', 0, 0), (1, 1, 2, X'2F62', 0, 0);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let unread: Vec<i64> = connection
            .prepare("SELECT id FROM media_items WHERE file_facts_read = 0 ORDER BY id")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        assert_eq!(unread, [2]);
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

        let store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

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
    fn a_version_28_library_writes_no_title_until_the_user_changes_an_item() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 28).expect("version 28");
        // An edited title and comment, read, on an item whose tags or date
        // the user may have changed before.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, title, comment, edited, file_facts_read) \
                    VALUES (1, 0, X'61', 10, 'image/jpeg', 0, 'Harbour', 'Boats', 12, 1);",
            )
            .expect("insert");

        let store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        assert_eq!(store.sidecars_due(), Ok(Vec::new()));
        assert_eq!(store.keywords_due(), Ok(Vec::new()));
    }

    #[test]
    fn a_version_29_library_upgrades_with_no_photo_rotated_and_no_sidecar_due() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 29).expect("version 29");
        // A photo its file shows turned, read, with an edited title.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, orientation, title, edited, file_facts_read) \
                    VALUES (1, 0, X'61', 10, 'image/jpeg', 0, 6, 'Harbour', 4, 1);",
            )
            .expect("insert");

        let store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

        assert_eq!(store.schema_version(), Ok(CURRENT_SCHEMA_VERSION));
        assert_eq!(store.edited_photos(), Ok(Vec::new()));
        assert_eq!(store.sidecars_due(), Ok(Vec::new()));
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

        let store = crate::LibraryStore::from_connection(connection, None).expect("upgrade");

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

    /// Each tag's path from the top, its levels joined by '/', with its
    /// items and the Shotwell names that map to it, by path.
    fn tag_tree(connection: &Connection) -> Vec<(String, String, String)> {
        connection
            .prepare(
                "WITH RECURSIVE paths (id, path) AS ( \
                     SELECT id, name FROM tags WHERE parent_id IS NULL \
                     UNION ALL \
                     SELECT t.id, p.path || '/' || t.name FROM tags AS t \
                     JOIN paths AS p ON t.parent_id = p.id) \
                 SELECT path, \
                     (SELECT COALESCE(group_concat(item_id, ',' ORDER BY item_id), '') \
                      FROM item_tags WHERE tag_id = id), \
                     (SELECT COALESCE(group_concat(name, ',' ORDER BY name), '') \
                      FROM shotwell_tags WHERE tag_id = id) \
                 FROM paths ORDER BY path",
            )
            .expect("prepare")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("tags")
    }

    #[test]
    fn a_version_13_library_turns_shotwell_paths_into_a_tree_of_tags() {
        let mut connection = Connection::open_in_memory().expect("open");
        connection
            .execute_batch("PRAGMA foreign_keys = ON;")
            .expect("foreign keys");
        apply_through(&mut connection, 13).expect("version 13");
        // "/Places/Paris" comes before its parent, "/Places", which a flat
        // "Places" also names; "/Pets/Cats" has no "/Pets"; "/Odd//Cases/"
        // has empty levels and "/" none; "a/b" is a flat name.
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix) VALUES
                    (1, 0, X'61', 10, 'image/jpeg', 0),
                    (2, 0, X'62', 10, 'image/jpeg', 0),
                    (3, 0, X'63', 10, 'image/jpeg', 0);
                 INSERT INTO tags (id, name) VALUES
                    (1, '/Places/Paris'), (2, 'Places'), (3, '/Places'), (4, '/Pets/Cats'),
                    (5, '/Odd//Cases/'), (6, '/'), (7, 'a/b'), (8, '');
                 INSERT INTO item_tags (tag_id, item_id) VALUES
                    (1, 1), (2, 2), (3, 1), (3, 3), (4, 2), (5, 3), (6, 1), (7, 2), (8, 3);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        let tree = |rows: &[(&str, &str, &str)]| -> Vec<(String, String, String)> {
            rows.iter()
                .map(|(path, items, names)| {
                    ((*path).to_owned(), (*items).to_owned(), (*names).to_owned())
                })
                .collect()
        };
        // Each Shotwell name, and each level above one, maps to its tag.
        assert_eq!(
            tag_tree(&connection),
            tree(&[
                ("/", "1", "/"),
                ("Odd", "", "/Odd"),
                ("Odd/Cases", "3", "/Odd//Cases/"),
                ("Pets", "", "/Pets"),
                ("Pets/Cats", "2", "/Pets/Cats"),
                ("Places", "1,2,3", "/Places,Places"),
                ("Places/Paris", "1", "/Places/Paris"),
                ("Tag 8", "3", ""),
                ("a/b", "2", "a/b"),
            ])
        );
        // Every membership came from Shotwell, and is recorded so: no
        // item's tags differ, by path, from Shotwell's.
        let edited: i64 = connection
            .query_row(
                "WITH RECURSIVE paths (id, path) AS ( \
                     SELECT id, name FROM tags WHERE parent_id IS NULL \
                     UNION ALL \
                     SELECT t.id, p.path || '|' || t.name FROM tags AS t \
                     JOIN paths AS p ON t.parent_id = p.id), \
                 tagged AS (SELECT item_id, path FROM item_tags JOIN paths ON id = tag_id), \
                 shotwell AS (SELECT item_id, path FROM shotwell_item_tags \
                              JOIN shotwell_tags USING (name)) \
                 SELECT COUNT(*) FROM (SELECT * FROM tagged EXCEPT SELECT * FROM shotwell \
                                       UNION ALL \
                                       SELECT * FROM (SELECT * FROM shotwell \
                                                      EXCEPT SELECT * FROM tagged))",
                [],
                |row| row.get(0),
            )
            .expect("edited");
        assert_eq!(edited, 0);
        let id_of = |name: &str| -> i64 {
            connection
                .query_row("SELECT id FROM tags WHERE name = ?1", [name], |row| {
                    row.get(0)
                })
                .expect("id")
        };
        // Tags keep their ids: the flat "Places" took "/Places" in.
        assert_eq!((id_of("Places"), id_of("Paris"), id_of("Cats")), (2, 1, 4));
        assert!(id_of("Pets") > 8, "a missing parent is a new tag");
        // A deleted tag's id is never handed out again, and its sub-tags
        // and memberships go with it.
        connection
            .execute_batch("DELETE FROM tags WHERE id = 2; INSERT INTO tags (name) VALUES ('New');")
            .expect("replace");
        assert!(id_of("New") > id_of("Pets"));
        assert_eq!(
            connection
                .query_row(
                    "SELECT COUNT(*) FROM tags WHERE name IN ('Places', 'Paris')",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .expect("count"),
            0
        );
        assert!(
            connection
                .execute("INSERT INTO tags (name) VALUES ('Odd')", [])
                .is_err(),
            "a name is unique beside its own"
        );
    }

    #[test]
    fn a_version_26_library_upgrades_with_no_modification_time_known() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 26).expect("version 26");
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, file_facts_read) VALUES (1, 0, X'61', 10, 'image/jpeg', 0, 1);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        assert_eq!(user_version(&connection), Ok(CURRENT_SCHEMA_VERSION));
        let row: (i64, Option<i64>) = connection
            .query_row(
                "SELECT file_size, file_modified_unix FROM media_items WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("read");
        assert_eq!(row, (10, None));
    }
    #[test]
    fn a_version_27_library_upgrades_with_its_located_items_to_name() {
        let mut connection = Connection::open_in_memory().expect("open");
        apply_through(&mut connection, 27).expect("version 27");
        connection
            .execute_batch(
                "INSERT INTO media_items (id, kind, relative_path, file_size, mime_type, \
                    imported_at_unix, latitude, longitude) VALUES \
                    (1, 0, X'61', 10, 'image/jpeg', 0, 48.86, 2.35), \
                    (2, 0, X'62', 10, 'image/jpeg', 0, NULL, NULL);",
            )
            .expect("insert");

        apply_pending(&mut connection).expect("upgrade");

        assert_eq!(user_version(&connection), Ok(CURRENT_SCHEMA_VERSION));
        let unnamed: Vec<i64> = connection
            .prepare(
                "SELECT id FROM media_items INDEXED BY media_items_unnamed_place \
                 WHERE place_id IS NULL AND latitude IS NOT NULL",
            )
            .expect("the index")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("ids");
        assert_eq!(unnamed, [1], "only the located item is to name");
        let index: Option<String> = connection
            .query_row("SELECT place_index FROM preferences", [], |row| row.get(0))
            .expect("the preference");
        assert_eq!(index, None);

        // Named, then moved: its place goes.
        connection
            .execute_batch(
                "INSERT INTO places (id, name, region, country, folded) \
                    VALUES (1, 'Paris', 'Île-de-France', 'France', 'paris'); \
                 UPDATE media_items SET place_id = 1 WHERE id = 1; \
                 UPDATE media_items SET latitude = 45.76, longitude = 4.84 WHERE id = 1;",
            )
            .expect("moved");
        let place: Option<i64> = connection
            .query_row("SELECT place_id FROM media_items WHERE id = 1", [], |row| {
                row.get(0)
            })
            .expect("read");
        assert_eq!(place, None);
    }
}
