// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Which items' XMP sidecars need writing.
//!
//! The library database stays the source of truth. Each edited value is
//! mirrored to the item's sidecar, written after the change is committed,
//! off the user interface's thread. An item records what its sidecar was
//! last written with: an item whose edited capture time differs is due.
//! So nothing has to remember to ask for a write, and a change Glister
//! had no time to write (it stopped, or the write failed) is written at
//! the next start.
//!
//! Only edited values go there: a value still equal to the file's own
//! needs no sidecar. Favourites, albums and People are never written.
//!
//! Tags go there as keywords ([`LibraryStore::keywords_due`]) once an
//! item's tags were edited: once their paths differ from those Shotwell
//! gave it (a tag renamed or deleted in Glister counts), or it had none
//! from Shotwell and has some now. Its sidecar then
//! mirrors all of them, and is due whenever they differ from the keywords
//! last written there. Tags no item had edited are never written, and an
//! undone change makes the item's tags Shotwell's again: what Glister
//! wrote comes back out.
//!
//! An item whose capture time is no longer an edit (its change was
//! undone) while its sidecar holds the one Glister wrote is due too: that
//! date comes back out of the sidecar.

use glister_domain::{CaptureTime, MediaItemId, RelativePath};
use rusqlite::{params, types::Type};

use crate::{
    EditedFacts, LibraryStore, StoreResult,
    codec::{captured_from_db, id_from_db, path_from_db},
};

/// What an item's sidecar is due.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SidecarChange {
    /// Writing the item's edited capture time.
    Write(CaptureTime),
    /// Taking out the capture time Glister wrote there: the item no
    /// longer has an edited one.
    Remove(CaptureTime),
}

/// An item whose sidecar does not hold what the library says yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SidecarDue {
    pub id: MediaItemId,
    pub path: RelativePath,
    pub change: SidecarChange,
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
    /// The keywords of its tags; none once they are Shotwell's again.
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

/// The capture time at `index` and the UTC offset after it, which must
/// not be NULL.
fn capture_time(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<CaptureTime> {
    captured_from_db(row, index)?.ok_or_else(|| {
        rusqlite::Error::InvalidColumnType(index, "a capture time".to_owned(), Type::Null)
    })
}

impl LibraryStore {
    /// Every item whose sidecar is due a change, in one query: those with
    /// an edited capture time it does not hold yet, and those without one
    /// whose sidecar holds a capture time Glister wrote. An item waiting to
    /// be read again (after a Shotwell import) waits for it: reading it may
    /// bring an edit back.
    pub fn sidecars_due(&self) -> StoreResult<Vec<SidecarDue>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, relative_path, \
                    edited & ?1 <> 0 AND captured_local IS NOT NULL AS has_edit, \
                    captured_local, captured_utc_offset, \
                    sidecar_captured_local, sidecar_captured_utc_offset \
             FROM media_items \
             WHERE CASE WHEN edited & ?1 <> 0 AND captured_local IS NOT NULL \
                        THEN sidecar_captured_local IS NOT captured_local \
                             OR sidecar_captured_utc_offset IS NOT captured_utc_offset \
                        ELSE sidecar_captured_local IS NOT NULL AND file_facts_read = 1 END \
             ORDER BY id",
        )?;
        let due = statement
            .query_map([EditedFacts::CAPTURE_TIME.bits()], |row| {
                let has_edit: bool = row.get(2)?;
                Ok(SidecarDue {
                    id: id_from_db(row, 0, MediaItemId::new)?,
                    path: path_from_db(row, 1)?,
                    change: if has_edit {
                        SidecarChange::Write(capture_time(row, 3)?)
                    } else {
                        SidecarChange::Remove(capture_time(row, 5)?)
                    },
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(due)
    }

    /// Records that the sidecars of `written` hold these capture times
    /// (`None`: none Glister wrote), in one transaction. An item changed
    /// again meanwhile stays due.
    pub fn record_sidecars(
        &mut self,
        written: &[(MediaItemId, Option<CaptureTime>)],
    ) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut record = transaction.prepare_cached(
                "UPDATE media_items \
                 SET sidecar_captured_local = ?2, sidecar_captured_utc_offset = ?3 \
                 WHERE id = ?1",
            )?;
            for (id, captured) in written {
                record.execute(params![
                    id.get(),
                    captured.map(|captured| captured.local.seconds()),
                    captured
                        .and_then(|captured| captured.utc_offset)
                        .map(|offset| offset.seconds()),
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Every item whose sidecar is due its keywords, with them, in one
    /// query: those whose tags were edited and differ from the keywords
    /// last written, those whose sidecar holds keywords Glister wrote
    /// while their tags are no longer edited, and those claimed for a
    /// write never recorded, which may have replaced the sidecar.
    pub fn keywords_due(&self) -> StoreResult<Vec<KeywordsDue>> {
        let mut statement = self.connection.prepare_cached(
            "WITH RECURSIVE \
             paths (id, path) AS ( \
                 SELECT id, name FROM tags WHERE parent_id IS NULL \
                 UNION ALL \
                 SELECT tags.id, paths.path || '|' || tags.name \
                 FROM tags JOIN paths ON tags.parent_id = paths.id), \
             tagged (item_id, path) AS ( \
                 SELECT item_tags.item_id, paths.path \
                 FROM item_tags JOIN paths ON paths.id = item_tags.tag_id), \
             from_shotwell (item_id, path) AS ( \
                 SELECT shotwell_item_tags.item_id, shotwell_tags.path \
                 FROM shotwell_item_tags JOIN shotwell_tags USING (name)), \
             edited (item_id) AS ( \
                 SELECT item_id FROM (SELECT item_id, path FROM tagged \
                                      EXCEPT SELECT item_id, path FROM from_shotwell) \
                 UNION \
                 SELECT item_id FROM (SELECT item_id, path FROM from_shotwell \
                                      EXCEPT SELECT item_id, path FROM tagged)), \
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
