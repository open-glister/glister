// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Which items' XMP sidecars need writing.
//!
//! The library database stays the source of truth. Each edited value is
//! mirrored to the item's sidecar, written after the change is committed,
//! off the user interface's thread. An item records what its sidecar was
//! last written with: an item whose values differ is due. So nothing has
//! to remember to ask for a write, and a change Glister had no time to
//! write (it stopped, or the write failed) is written at the next start.
//!
//! Only edited values go there: a value still equal to the file's own
//! needs no sidecar. Favourites, albums and People are never written.
//!
//! An edited capture time is always mirrored, and so is the orientation of
//! a photo rotated in Glister (`tiff:Orientation`). The other values are
//! mirrored once the user changed the item in Glister: its date, its
//! place, its orientation or its tags (`media_items.sidecar_mirror`, set by
//! those changes and never cleared). Its sidecar then holds its edited
//! position (`exif:GPSLatitude`, `exif:GPSLongitude`), title (`dc:title`)
//! and comment (`dc:description`) too, and the keywords of all its tags. An
//! item the user did not change gets nothing more: no sidecar is written
//! for the many values an import brought.
//!
//! Tags go there as keywords ([`LibraryStore::keywords_due`]) for those
//! items. Its sidecar mirrors all of them, and is due whenever they
//! differ from the keywords last written there.
//!
//! A photo's edits (`photo_edits`) are always mirrored, as their text:
//! the writer states them in the sidecar. Those of a replaced file in the
//! Trash are not: it has no sidecar, the item's kept it.
//!
//! A value no longer to mirror (its change was undone) while the sidecar
//! holds the one Glister wrote is due too: that value comes back out of
//! the sidecar.

use glister_domain::{CaptureTime, GeoPoint, MediaItemId, Orientation, PixelSize, RelativePath};
use rusqlite::{Connection, params};

use crate::{
    EditedFacts, LibraryStore, StoreResult,
    codec::{
        captured_from_db, id_from_db, location_from_db, optional_orientation_from_db, path_from_db,
        pixel_size_from_db,
    },
    items::id_array,
};

/// The values of an item its sidecar mirrors besides its keywords, each
/// `None` where there is none to hold.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct SidecarValues {
    pub captured: Option<CaptureTime>,
    pub title: Option<String>,
    pub comment: Option<String>,
    /// The orientation of a photo rotated in Glister.
    pub orientation: Option<Orientation>,
    /// The edits of a photo edited in Glister, as their text; `None`
    /// once reverted or undone.
    pub transformations: Option<String>,
    /// Where it was taken, when set by hand.
    pub location: Option<GeoPoint>,
}

/// An item whose sidecar does not hold what the library says yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SidecarDue {
    pub id: MediaItemId,
    pub path: RelativePath,
    /// Its stored pixel size, which its edits are stated in.
    pub pixel_size: Option<PixelSize>,
    /// What its sidecar is to hold of Glister's.
    pub wanted: SidecarValues,
    /// What Glister last wrote there, to take back out where no longer
    /// wanted.
    pub written: SidecarValues,
}

/// Keywords for a sidecar: the names of an item's tags (`dc:subject`) and
/// their paths from the top, levels joined by `|` (`lr:hierarchicalSubject`),
/// each sorted.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct SidecarKeywords {
    pub names: Vec<String>,
    pub paths: Vec<String>,
}

/// An item whose sidecar does not hold the keywords of its tags yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeywordsDue {
    pub id: MediaItemId,
    pub path: RelativePath,
    /// The keywords of its tags; none while its sidecar mirrors nothing.
    pub wanted: SidecarKeywords,
    /// The keywords Glister added to the sidecar by its last write, or
    /// claimed before a write it did not record, which only it takes out
    /// again.
    pub added: SidecarKeywords,
}

/// The keywords a sidecar holds of Glister's once written.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeywordsWritten {
    pub id: MediaItemId,
    /// The keywords written, all of them Glister's to keep there.
    pub wanted: SidecarKeywords,
    /// Those it put there, and alone takes out again.
    pub added: SidecarKeywords,
}

/// `sidecar_keywords.property` of a tag's name (`dc:subject`)...
const KEYWORD_NAME: i64 = 0;
/// ...and of its path (`lr:hierarchicalSubject`).
const KEYWORD_PATH: i64 = 1;

impl LibraryStore {
    /// Every item whose sidecar is due a change, in one query: those with
    /// an edited value to mirror that it does not hold yet, and those
    /// whose sidecar holds a value Glister wrote that is no longer to
    /// mirror. A value no longer to mirror on an item waiting to be read
    /// waits for it: reading it may bring an edit back.
    pub fn sidecars_due(&self) -> StoreResult<Vec<SidecarDue>> {
        let mut statement = self.connection.prepare_cached(
            "WITH mirror AS ( \
                 SELECT id, relative_path, \
                     CASE WHEN edited & ?1 <> 0 AND captured_local IS NOT NULL \
                          THEN captured_local \
                          WHEN file_facts_read = 0 THEN sidecar_captured_local END \
                         AS wanted_local, \
                     CASE WHEN edited & ?1 <> 0 AND captured_local IS NOT NULL \
                          THEN captured_utc_offset \
                          WHEN file_facts_read = 0 THEN sidecar_captured_utc_offset END \
                         AS wanted_offset, \
                     CASE WHEN sidecar_mirror = 1 AND edited & ?2 <> 0 THEN NULLIF(title, '') \
                          WHEN file_facts_read = 0 THEN sidecar_title END AS wanted_title, \
                     CASE WHEN sidecar_mirror = 1 AND edited & ?3 <> 0 THEN NULLIF(comment, '') \
                          WHEN file_facts_read = 0 THEN sidecar_comment END AS wanted_comment, \
                     CASE WHEN edited & ?4 <> 0 THEN orientation \
                          WHEN file_facts_read = 0 THEN sidecar_orientation END \
                         AS wanted_orientation, \
                     CASE WHEN id IN (SELECT file_id FROM replaced_files) \
                          THEN g.sidecar_transformations \
                          ELSE NULLIF(g.transformations, '') END AS wanted_transformations, \
                     CASE WHEN sidecar_mirror = 1 AND edited & ?5 <> 0 THEN latitude \
                          WHEN file_facts_read = 0 THEN sidecar_latitude END AS wanted_latitude, \
                     CASE WHEN sidecar_mirror = 1 AND edited & ?5 <> 0 THEN longitude \
                          WHEN file_facts_read = 0 THEN sidecar_longitude END \
                         AS wanted_longitude, \
                     sidecar_captured_local, sidecar_captured_utc_offset, \
                     sidecar_title, sidecar_comment, sidecar_orientation, \
                     g.sidecar_transformations, sidecar_latitude, sidecar_longitude, \
                     width, height \
                 FROM media_items LEFT JOIN photo_edits g ON g.item_id = id) \
             SELECT id, relative_path, wanted_local, wanted_offset, wanted_title, \
                    wanted_comment, wanted_orientation, wanted_transformations, \
                    wanted_latitude, wanted_longitude, \
                    sidecar_captured_local, sidecar_captured_utc_offset, \
                    sidecar_title, sidecar_comment, sidecar_orientation, \
                    sidecar_transformations, sidecar_latitude, sidecar_longitude, \
                    width, height \
             FROM mirror \
             WHERE wanted_local IS NOT sidecar_captured_local \
                OR wanted_offset IS NOT sidecar_captured_utc_offset \
                OR wanted_title IS NOT sidecar_title \
                OR wanted_comment IS NOT sidecar_comment \
                OR wanted_orientation IS NOT sidecar_orientation \
                OR wanted_transformations IS NOT sidecar_transformations \
                OR wanted_latitude IS NOT sidecar_latitude \
                OR wanted_longitude IS NOT sidecar_longitude \
             ORDER BY id",
        )?;
        let due = statement
            .query_map(
                [
                    EditedFacts::CAPTURE_TIME.bits(),
                    EditedFacts::TITLE.bits(),
                    EditedFacts::COMMENT.bits(),
                    EditedFacts::ORIENTATION.bits(),
                    EditedFacts::LOCATION.bits(),
                ],
                |row| {
                    let values = |first: usize| -> rusqlite::Result<SidecarValues> {
                        Ok(SidecarValues {
                            captured: captured_from_db(row, first)?,
                            title: row.get(first + 2)?,
                            comment: row.get(first + 3)?,
                            orientation: optional_orientation_from_db(row, first + 4)?,
                            transformations: row.get(first + 5)?,
                            location: location_from_db(row, first + 6)?,
                        })
                    };
                    Ok(SidecarDue {
                        id: id_from_db(row, 0, MediaItemId::new)?,
                        path: path_from_db(row, 1)?,
                        pixel_size: pixel_size_from_db(row, 18)?,
                        wanted: values(2)?,
                        written: values(10)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(due)
    }

    /// Records that the sidecars of `written` hold these values of
    /// Glister's, in one transaction. An item changed again meanwhile
    /// stays due.
    pub fn record_sidecars(&mut self, written: &[(MediaItemId, SidecarValues)]) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut record = transaction.prepare_cached(
                "UPDATE media_items \
                 SET sidecar_captured_local = ?2, sidecar_captured_utc_offset = ?3, \
                     sidecar_title = ?4, sidecar_comment = ?5, sidecar_orientation = ?6, \
                     sidecar_latitude = ?7, sidecar_longitude = ?8 \
                 WHERE id = ?1",
            )?;
            let mut record_edits = transaction.prepare_cached(
                "UPDATE photo_edits SET sidecar_transformations = ?2 WHERE item_id = ?1",
            )?;
            for (id, values) in written {
                record_edits.execute(params![id.get(), values.transformations])?;
                record.execute(params![
                    id.get(),
                    values.captured.map(|captured| captured.local.seconds()),
                    values
                        .captured
                        .and_then(|captured| captured.utc_offset)
                        .map(|offset| offset.seconds()),
                    values.title,
                    values.comment,
                    values.orientation.map(Orientation::exif),
                    values.location.map(|location| location.latitude),
                    values.location.map(|location| location.longitude),
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Every item whose sidecar is due its keywords, with them, in one
    /// query: those the user changed in Glister, with tags that differ
    /// from the keywords last written, those whose sidecar holds keywords
    /// Glister wrote while that is true no more, and those claimed for a
    /// write never recorded, which may have replaced the sidecar.
    pub fn keywords_due(&self) -> StoreResult<Vec<KeywordsDue>> {
        let mut statement = self.connection.prepare_cached(
            "WITH RECURSIVE \
             paths (id, path) AS ( \
                 SELECT id, name FROM tags WHERE parent_id IS NULL \
                 UNION ALL \
                 SELECT tags.id, paths.path || '|' || tags.name \
                 FROM tags JOIN paths ON tags.parent_id = paths.id), \
             edited (item_id) AS ( \
                 SELECT id FROM media_items WHERE sidecar_mirror = 1), \
             wanted (item_id, property, value) AS MATERIALIZED ( \
                 SELECT item_tags.item_id, ?1, tags.name \
                 FROM edited JOIN item_tags USING (item_id) \
                      JOIN tags ON tags.id = item_tags.tag_id \
                 UNION \
                 SELECT item_tags.item_id, ?2, paths.path \
                 FROM edited JOIN item_tags USING (item_id) \
                      JOIN paths ON paths.id = item_tags.tag_id), \
             due (item_id) AS ( \
                 SELECT item_id FROM (SELECT item_id, property, value FROM wanted \
                                      EXCEPT SELECT item_id, property, value FROM sidecar_keywords \
                                             WHERE written = 1) \
                 UNION \
                 SELECT item_id FROM (SELECT item_id, property, value FROM sidecar_keywords \
                                      WHERE written = 1 \
                                      EXCEPT SELECT item_id, property, value FROM wanted) \
                 UNION \
                 SELECT item_id FROM sidecar_keywords WHERE written = 0) \
             SELECT due.item_id, media_items.relative_path, \
                    keywords.property, keywords.value, keywords.added \
             FROM due \
             JOIN media_items ON media_items.id = due.item_id \
             JOIN (SELECT item_id, property, value, NULL AS added FROM wanted \
                   UNION ALL \
                   SELECT item_id, property, value, added FROM sidecar_keywords) AS keywords \
               ON keywords.item_id = due.item_id \
             ORDER BY due.item_id, keywords.property, keywords.value",
        )?;
        let mut rows = statement.query([KEYWORD_NAME, KEYWORD_PATH])?;
        let mut due: Vec<KeywordsDue> = Vec::new();
        while let Some(row) = rows.next()? {
            let id = id_from_db(row, 0, MediaItemId::new)?;
            if due.last().is_none_or(|item| item.id != id) {
                due.push(KeywordsDue {
                    id,
                    path: path_from_db(row, 1)?,
                    wanted: SidecarKeywords::default(),
                    added: SidecarKeywords::default(),
                });
            }
            let property: i64 = row.get(2)?;
            let value: String = row.get(3)?;
            // NULL: wanted; 1: added by Glister; 0: there already.
            let added: Option<bool> = row.get(4)?;
            let Some(item) = due.last_mut() else {
                continue;
            };
            let keywords = match added {
                None => &mut item.wanted,
                Some(true) => &mut item.added,
                Some(false) => continue,
            };
            if property == KEYWORD_NAME {
                keywords.names.push(value);
            } else {
                keywords.paths.push(value);
            }
        }
        Ok(due)
    }

    /// Records the keywords the sidecars of `written` hold of Glister's,
    /// in one transaction. An item changed again meanwhile stays due; one
    /// deleted meanwhile is skipped.
    pub fn record_sidecar_keywords(&mut self, written: &[KeywordsWritten]) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut forget =
                transaction.prepare_cached("DELETE FROM sidecar_keywords WHERE item_id = ?1")?;
            let mut record = transaction.prepare_cached(
                "INSERT INTO sidecar_keywords (item_id, property, value, added, written) \
                 SELECT ?1, ?2, ?3, ?4, 1 WHERE EXISTS (SELECT 1 FROM media_items WHERE id = ?1) \
                 ON CONFLICT DO NOTHING",
            )?;
            for item in written {
                forget.execute([item.id.get()])?;
                for (property, values, added) in [
                    (KEYWORD_NAME, &item.wanted.names, &item.added.names),
                    (KEYWORD_PATH, &item.wanted.paths, &item.added.paths),
                ] {
                    for value in values {
                        record.execute(params![
                            item.id.get(),
                            property,
                            value,
                            added.contains(value)
                        ])?;
                    }
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Records, before the sidecar of `id` is written, that the keywords
    /// `added` will be Glister's there, in one transaction. The item stays
    /// due until [`Self::record_sidecar_keywords`] records the write.
    pub fn claim_sidecar_keywords(
        &mut self,
        id: MediaItemId,
        added: &SidecarKeywords,
    ) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut claim = transaction.prepare_cached(
                "INSERT INTO sidecar_keywords (item_id, property, value, added, written) \
                 SELECT ?1, ?2, ?3, 1, 0 WHERE EXISTS (SELECT 1 FROM media_items WHERE id = ?1) \
                 ON CONFLICT DO UPDATE SET added = 1",
            )?;
            for (property, values) in [(KEYWORD_NAME, &added.names), (KEYWORD_PATH, &added.paths)] {
                for value in values {
                    claim.execute(params![id.get(), property, value])?;
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }
}

/// Marks `items` as changed by the user in Glister: from now on their
/// sidecars mirror all their edited values and tags. One statement,
/// however many items.
pub(crate) fn mirror(connection: &Connection, items: &[MediaItemId]) -> rusqlite::Result<()> {
    connection
        .prepare_cached(
            "UPDATE media_items SET sidecar_mirror = 1 \
             WHERE id IN rarray(?1) AND sidecar_mirror = 0",
        )?
        .execute([id_array(items)])?;
    Ok(())
}
