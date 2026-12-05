// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Files changed outside Glister: rewritten in place by another program
//! (rotated, retouched, re-saved). The store never touches a file. It
//! lists the files it has read with the size and modification time they
//! had then ([`LibraryStore::read_files`]), for the caller to compare with
//! the disk, and records what the caller saw
//! ([`LibraryStore::record_checked_files`]).
//!
//! A changed file is the same item still: its tags, albums, event, date
//! edits, favourite and hidden marks, title, comment and faces' names
//! stay. What the library knows of the file itself is read again, as a
//! later read of a file is (`crate::file_facts`); what was derived from
//! its bytes is forgotten to be made again, as for a replaced file
//! (`crate::replace`): its content hash, perceptual signature and face
//! scan.

use std::collections::HashMap;

use crate::{
    FileFacts, LibraryStore, StoreResult, StoredFile,
    codec::{id_from_db, path_to_db},
    file_facts::record_facts,
    items::id_array,
    missing::{STORED_FILE_COLUMNS, stored_file},
    replace::forget_looks,
};
use glister_domain::{MediaItemId, RelativePath};
use jiff::tz::TimeZone;

impl LibraryStore {
    /// Every item's file that was read, those in the Trash included, in no
    /// order, with the size and modification time it had then. A file not
    /// read yet holds an import's values, not its own: the indexer reads it
    /// first.
    pub fn read_files(&self) -> StoreResult<Vec<StoredFile>> {
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT {STORED_FILE_COLUMNS} FROM media_items WHERE file_facts_read = 1"
        ))?;
        let files = statement
            .query_map([], stored_file)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(files)
    }

    /// Records, in one transaction, what the caller saw of files the
    /// library had read, each given with its item's path then:
    ///
    /// - `unchanged`: the modification time of a file found as it was
    ///   read, kept where none was known yet;
    /// - `changed`: what a changed file says now, recorded as a later read
    ///   ([`LibraryStore::record_file_facts`]); its content hash,
    ///   perceptual signature and face scan are forgotten.
    ///
    /// An item whose path is no longer the one given (Glister pointed it
    /// at another file meanwhile) is left as it is. Returns the changed
    /// items recorded.
    pub fn record_checked_files(
        &mut self,
        unchanged: &[(MediaItemId, RelativePath, i64)],
        changed: &[(MediaItemId, RelativePath, FileFacts)],
        zone: &TimeZone,
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        let ids: Vec<MediaItemId> = unchanged
            .iter()
            .map(|(id, ..)| *id)
            .chain(changed.iter().map(|(id, ..)| *id))
            .collect();
        let paths: HashMap<MediaItemId, Vec<u8>> = transaction
            .prepare_cached("SELECT id, relative_path FROM media_items WHERE id IN rarray(?1)")?
            .query_map([id_array(&ids)], |row| {
                Ok((id_from_db(row, 0, MediaItemId::new)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let still = |id: &MediaItemId, path: &RelativePath| {
            paths
                .get(id)
                .is_some_and(|stored| stored.as_slice() == path_to_db(path))
        };
        // One statement for the batch: `[[id, time], …]`, integers only.
        let known: Vec<String> = unchanged
            .iter()
            .filter(|(id, path, _)| still(id, path))
            .map(|(id, _, modified)| format!("[{},{modified}]", id.get()))
            .collect();
        transaction.execute(
            "UPDATE media_items SET file_modified_unix = seen.value ->> 1 \
             FROM json_each(?1) AS seen \
             WHERE media_items.id = seen.value ->> 0 AND file_modified_unix IS NULL",
            [format!("[{}]", known.join(","))],
        )?;
        let changed: Vec<(MediaItemId, FileFacts)> = changed
            .iter()
            .filter(|(id, path, _)| still(id, path))
            .map(|(id, _, facts)| (*id, facts.clone()))
            .collect();
        let recorded: Vec<MediaItemId> = changed.iter().map(|(id, _)| *id).collect();
        transaction.execute(
            "UPDATE media_items SET content_hash = NULL WHERE id IN rarray(?1)",
            [id_array(&recorded)],
        )?;
        forget_looks(&transaction, &recorded)?;
        record_facts(&transaction, &changed, zone)?;
        transaction.commit()?;
        Ok(recorded)
    }
}

#[cfg(test)]
mod tests;
