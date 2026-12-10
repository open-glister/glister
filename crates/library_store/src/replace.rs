// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Replacing an item's file with another ("Replace with…"), and putting a
//! replaced file back. The item stays the same item: its id, albums, tags,
//! capture time, favourite, hidden state, title, comment, event and faces.
//! The file it had becomes an item of its own in the Trash, linked to it
//! (`replaced_files`), where it waits 30 days as anything trashed does.
//! Restoring that file swaps the two again ([`LibraryStore::put_back`]):
//! the replaced file is the item's once more, and the other one takes its
//! place in the Trash. Doing it twice is doing nothing.
//!
//! What belongs to a file goes with it: its path, size, modification
//! time, type, pixel size, orientation, duration, content hash, capture
//! modes, and its edits (`photo_edits`), in that file's frame. The item's perceptual signature,
//! face scan and themes are forgotten, so Duplicates and People look at the new file;
//! a rescan keeps the names of the faces it finds where they were.
//!
//! Unless the new file is the same picture made again
//! ([`NewPicture::Same`]: shrunk, re-encoded): what was looked at in it
//! still holds, so nothing is forgotten, and its edits stay the item's,
//! restated in the new file's pixels; the old file keeps them as they
//! were, for the day it is put back. The
//! item's capture time stays, marked edited: it is no longer the new
//! file's, which editing tools often strip or rewrite, and the sidecar
//! writer mirrors it.
//!
//! The store never touches a file. The caller journals the replacement
//! first ([`LibraryStore::journal_replacement`]), changes the names, then
//! points the item at its new file in the transaction that forgets the
//! journal's row; a row a crash left is undone at the next start, the
//! caller undoing the names, then [`LibraryStore::forget_replacement`].

use std::time::Duration;

use glister_domain::{
    CaptureModes, ContentHash, MediaItemId, Orientation, PixelSize, RelativePath,
};
use rusqlite::{OptionalExtension, Transaction, params, params_from_iter, types::Value};

use crate::{
    EditedFacts, FileIdentity, LibraryStore, StoreError, StoreResult,
    codec::{id_from_db, orientation_from_db, path_from_db, path_to_db, pixel_size_from_db},
    photo_edits::write_edits,
};

/// The columns of `media_items` that describe its file rather than the
/// item, which go with the file.
const FILE_COLUMNS: &str = "relative_path, file_size, mime_type, width, height, orientation, \
     video_duration_ms, content_hash, capture_modes, file_facts_read, file_modified_unix";

/// The values of [`FILE_COLUMNS`], as stored.
type FileValues = Vec<Value>;

/// What the library keeps of a file that takes an item's place, as read
/// from the file.
#[derive(Clone, Debug, PartialEq)]
pub struct NewFile {
    pub file_size: u64,
    pub mime_type: String,
    pub pixel_size: Option<PixelSize>,
    /// [`Orientation::Normal`] when the file says nothing.
    pub orientation: Orientation,
    pub video_duration: Option<Duration>,
    pub capture_modes: CaptureModes,
    pub content_hash: ContentHash,
    /// Its modification time, in Unix seconds, if known.
    pub modified_unix: Option<i64>,
}

/// What a new file is to the one it replaces.
#[derive(Clone, Copy, Debug)]
pub enum NewPicture {
    /// Another picture.
    Another,
    /// The same picture made again, at the same size or resampled.
    /// `edits` restates the item's edits (as text, never empty) from the
    /// old file's stored pixel size to the new one's; `None` when it
    /// cannot, which refuses the replacement.
    Same {
        edits: fn(&str, PixelSize, PixelSize) -> Option<String>,
    },
}

/// A new file copied in for a replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedFile {
    /// The temporary name it was copied to, before it took its own.
    pub temporary: RelativePath,
    /// Its identity on the disk, at either name.
    pub file: FileIdentity,
}

/// A replacement under way, as journaled: an item's file changing from
/// `from` to `to`, paths relative to the library root, its XMP sidecar
/// following it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    pub item: MediaItemId,
    pub from: RelativePath,
    pub to: RelativePath,
    /// The new file copied in; `None` for a file put back from the Trash,
    /// which is in place already and stays whatever happens.
    pub placed: Option<PlacedFile>,
    /// The sidecar's identity, if the item had one when it began.
    pub sidecar: Option<FileIdentity>,
}

/// A file in the Trash that a replacement took the place of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacedFile {
    /// The replaced file, an item in the Trash, and its path.
    pub file: MediaItemId,
    pub file_path: RelativePath,
    /// The item it was the file of, and the path of the item's file now.
    pub item: MediaItemId,
    pub item_path: RelativePath,
}

fn identity_to_db(identity: Option<FileIdentity>) -> (Option<i64>, Option<i64>) {
    (
        identity.map(|identity| identity.device as i64),
        identity.map(|identity| identity.inode as i64),
    )
}

fn identity_from_db(device: Option<i64>, inode: Option<i64>) -> Option<FileIdentity> {
    Some(FileIdentity {
        device: device? as u64,
        inode: inode? as u64,
    })
}

/// The journal's row for `item`, if it has one.
fn journaled(transaction: &Transaction<'_>, item: MediaItemId) -> StoreResult<Option<Replacement>> {
    Ok(transaction
        .prepare_cached(
            "SELECT item_id, from_path, to_path, temporary_path, device, inode, \
                    sidecar_device, sidecar_inode \
             FROM file_replacements WHERE item_id = ?1",
        )?
        .query_row([item.get()], replacement_from_row)
        .optional()?)
}

fn replacement_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Replacement> {
    let temporary: Option<Vec<u8>> = row.get(3)?;
    let placed = match temporary {
        Some(_) => Some(PlacedFile {
            temporary: path_from_db(row, 3)?,
            file: identity_from_db(row.get(4)?, row.get(5)?).ok_or(
                rusqlite::Error::InvalidColumnType(
                    4,
                    "device".to_owned(),
                    rusqlite::types::Type::Null,
                ),
            )?,
        }),
        None => None,
    };
    Ok(Replacement {
        item: id_from_db(row, 0, MediaItemId::new)?,
        from: path_from_db(row, 1)?,
        to: path_from_db(row, 2)?,
        placed,
        sidecar: identity_from_db(row.get(6)?, row.get(7)?),
    })
}

/// The values of [`FILE_COLUMNS`] of `item`, if it exists.
fn file_values(
    transaction: &Transaction<'_>,
    item: MediaItemId,
) -> StoreResult<Option<FileValues>> {
    Ok(transaction
        .prepare_cached(&format!(
            "SELECT {FILE_COLUMNS} FROM media_items WHERE id = ?1"
        ))?
        .query_row([item.get()], |row| {
            (0..11).map(|index| row.get::<_, Value>(index)).collect()
        })
        .optional()?)
}

/// Sets [`FILE_COLUMNS`] of `item` to `values`.
fn write_file_values(
    transaction: &Transaction<'_>,
    item: MediaItemId,
    values: FileValues,
) -> StoreResult<()> {
    transaction
        .prepare_cached(
            "UPDATE media_items SET relative_path = ?2, file_size = ?3, mime_type = ?4, \
                width = ?5, height = ?6, orientation = ?7, video_duration_ms = ?8, \
                content_hash = ?9, capture_modes = ?10, file_facts_read = ?11, \
                file_modified_unix = ?12 \
             WHERE id = ?1",
        )?
        .execute(params_from_iter(
            std::iter::once(Value::from(item.get())).chain(values),
        ))?;
    Ok(())
}

/// `new` at `path`, as [`FILE_COLUMNS`] stores it: read from the file.
fn new_file_values(path: &RelativePath, new: &NewFile) -> FileValues {
    vec![
        Value::Blob(path_to_db(path).to_vec()),
        Value::Integer(new.file_size as i64),
        Value::Text(new.mime_type.clone()),
        new.pixel_size
            .map_or(Value::Null, |size| Value::Integer(size.width().into())),
        new.pixel_size
            .map_or(Value::Null, |size| Value::Integer(size.height().into())),
        Value::Integer(new.orientation.exif().into()),
        new.video_duration.map_or(Value::Null, |duration| {
            Value::Integer(duration.as_millis() as i64)
        }),
        Value::Blob(new.content_hash.0.to_vec()),
        Value::Integer(new.capture_modes.bits().into()),
        Value::Integer(1),
        new.modified_unix.map_or(Value::Null, Value::Integer),
    ]
}

/// Forgets what was looked at in the files of `items`, now others: their
/// perceptual signatures, face scans and themes, which Duplicates, People
/// and tag suggestions make again.
pub(crate) fn forget_looks(
    transaction: &Transaction<'_>,
    items: &[MediaItemId],
) -> StoreResult<()> {
    let items = crate::items::id_array(items);
    transaction.execute(
        "DELETE FROM picture_signatures WHERE item_id IN rarray(?1)",
        [&items],
    )?;
    transaction.execute(
        "DELETE FROM face_scans WHERE item_id IN rarray(?1)",
        [&items],
    )?;
    transaction.execute(
        "DELETE FROM item_themes WHERE item_id IN rarray(?1)",
        [&items],
    )?;
    Ok(())
}

impl LibraryStore {
    /// Runs `change` in one transaction that a power cut cannot take back:
    /// it is synced to the disk before this returns.
    fn durably<T>(
        &mut self,
        change: impl FnOnce(&Transaction<'_>) -> StoreResult<T>,
    ) -> StoreResult<T> {
        // With WAL, `synchronous = FULL` syncs the log at each commit;
        // the connection's usual NORMAL syncs it only at checkpoints.
        self.connection.pragma_update(None, "synchronous", "FULL")?;
        let done = (|| {
            let transaction = self.connection.transaction()?;
            let value = change(&transaction)?;
            transaction.commit()?;
            Ok(value)
        })();
        // A failed reset leaves the connection syncing more often, which
        // is safe; it must not report a committed change as failed.
        let _ = self.connection.pragma_update(None, "synchronous", "NORMAL");
        done
    }

    /// Records `replacement` before any name changes, durably. An item may
    /// have one replacement under way.
    pub fn journal_replacement(&mut self, replacement: &Replacement) -> StoreResult<()> {
        self.durably(|transaction| {
            let (device, inode) =
                identity_to_db(replacement.placed.as_ref().map(|placed| placed.file));
            let (sidecar_device, sidecar_inode) = identity_to_db(replacement.sidecar);
            transaction.execute(
                "INSERT INTO file_replacements (item_id, from_path, to_path, temporary_path, \
                    device, inode, sidecar_device, sidecar_inode) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    replacement.item.get(),
                    path_to_db(&replacement.from),
                    path_to_db(&replacement.to),
                    replacement
                        .placed
                        .as_ref()
                        .map(|placed| path_to_db(&placed.temporary)),
                    device,
                    inode,
                    sidecar_device,
                    sidecar_inode,
                ],
            )?;
            Ok(())
        })
    }

    /// The replacements journaled and not finished: those a crash
    /// interrupted, once none is running.
    pub fn journaled_replacements(&self) -> StoreResult<Vec<Replacement>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT item_id, from_path, to_path, temporary_path, device, inode, \
                    sidecar_device, sidecar_inode \
             FROM file_replacements ORDER BY item_id",
        )?;
        let replacements = statement
            .query_map([], replacement_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(replacements)
    }

    /// Forgets the replacement of `item`, undone.
    pub fn forget_replacement(&mut self, item: MediaItemId) -> StoreResult<()> {
        self.connection.execute(
            "DELETE FROM file_replacements WHERE item_id = ?1",
            [item.get()],
        )?;
        Ok(())
    }

    /// Points `item` at the new file its journaled replacement put at its
    /// `to` path, holding `new`, and makes the file it had at `from` an
    /// item of its own in the Trash, as of `now_unix`, linked to it; then
    /// forgets the replacement. One transaction, synced. Returns the
    /// replaced file's item.
    ///
    /// Refused, changing nothing, unless the item exists out of the Trash,
    /// at `from`, with that replacement journaled; and when the item's
    /// edits cannot follow the same picture made again.
    pub fn replace_file(
        &mut self,
        item: MediaItemId,
        new: &NewFile,
        picture: NewPicture,
        now_unix: i64,
    ) -> StoreResult<MediaItemId> {
        self.durably(|transaction| {
            let changed = || StoreError::ReplacementChanged(item.get());
            let replacement = journaled(transaction, item)?
                .filter(|replacement| replacement.placed.is_some())
                .ok_or_else(changed)?;
            let current: Option<(Vec<u8>, bool)> = transaction
                .query_row(
                    "SELECT relative_path, trashed_at_unix IS NOT NULL FROM media_items \
                     WHERE id = ?1",
                    [item.get()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if current != Some((path_to_db(&replacement.from).to_vec(), false)) {
                return Err(changed());
            }
            let old = file_values(transaction, item)?.ok_or_else(changed)?;
            let old_frame = frame(transaction, item)?;
            write_file_values(transaction, item, new_file_values(&replacement.to, new))?;
            // A photo rotated in Glister stays as the user turned it: its
            // orientation is the item's, not its file's.
            transaction.execute(
                "UPDATE media_items SET orientation = ?2 \
                 WHERE id = ?1 AND kind = 0 AND edited & ?3 <> 0",
                params![item.get(), old[5], EditedFacts::ORIENTATION.bits()],
            )?;
            // The capture time is the item's, no longer its file's.
            transaction.execute(
                "UPDATE media_items SET edited = edited | ?2 \
                 WHERE id = ?1 AND captured_local IS NOT NULL",
                params![item.get(), EditedFacts::CAPTURE_TIME.bits()],
            )?;
            let file = transaction
                .prepare_cached(&format!(
                    "INSERT INTO media_items (kind, captured_local, captured_utc_offset, \
                        imported_at_unix, import_batch, camera_make, camera_model, lens, \
                        f_number, exposure_time_seconds, iso, focal_length_mm, \
                        focal_length_35mm, latitude, longitude, trashed_at_unix, {FILE_COLUMNS}) \
                     SELECT kind, captured_local, captured_utc_offset, imported_at_unix, \
                        import_batch, camera_make, camera_model, lens, f_number, \
                        exposure_time_seconds, iso, focal_length_mm, focal_length_35mm, \
                        latitude, longitude, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13 \
                     FROM media_items WHERE id = ?1 \
                     RETURNING id"
                ))?
                .query_row(
                    params_from_iter(
                        [Value::from(item.get()), Value::from(now_unix)]
                            .into_iter()
                            .chain(old),
                    ),
                    |row| id_from_db(row, 0, MediaItemId::new),
                )?;
            transaction.execute(
                "INSERT INTO replaced_files (file_id, item_id) VALUES (?1, ?2)",
                params![file.get(), item.get()],
            )?;
            // Its edits are the old file's.
            let edits = edits_of(transaction, item)?;
            swap_edits(transaction, item, file)?;
            match picture {
                NewPicture::Another => forget_looks(transaction, &[item])?,
                NewPicture::Same { edits: restate } => {
                    if let Some(edits) = edits {
                        let restated = restated(&edits, old_frame, new, restate)
                            .ok_or(StoreError::EditsCannotFollow(item.get()))?;
                        write_edits(transaction, item, Some(&restated))?;
                    }
                }
            }
            transaction.execute(
                "DELETE FROM file_replacements WHERE item_id = ?1",
                [item.get()],
            )?;
            Ok(file)
        })
    }

    /// The replaced file `file`, in the Trash, with its item, if it is one.
    pub fn replaced_file(&self, file: MediaItemId) -> StoreResult<Option<ReplacedFile>> {
        Ok(self
            .connection
            .prepare_cached(
                "SELECT r.file_id, f.relative_path, r.item_id, i.relative_path \
                 FROM replaced_files AS r \
                 JOIN media_items AS f ON f.id = r.file_id \
                 JOIN media_items AS i ON i.id = r.item_id \
                 WHERE r.file_id = ?1 AND f.trashed_at_unix IS NOT NULL",
            )?
            .query_row([file.get()], |row| {
                Ok(ReplacedFile {
                    file: id_from_db(row, 0, MediaItemId::new)?,
                    file_path: path_from_db(row, 1)?,
                    item: id_from_db(row, 2, MediaItemId::new)?,
                    item_path: path_from_db(row, 3)?,
                })
            })
            .optional()?)
    }

    /// The replaced files, in no order.
    pub fn replaced_files(&self) -> StoreResult<Vec<MediaItemId>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT file_id FROM replaced_files")?;
        let files = statement
            .query_map([], |row| id_from_db(row, 0, MediaItemId::new))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(files)
    }

    /// Puts the replaced file `file` back as its item's file, and the
    /// file the item has in the Trash in its place, as of `now_unix`, as
    /// journaled: the item's replacement goes from the item's path to
    /// `file`'s. The item leaves the Trash if it was in it: its original
    /// is restored with it. Then forgets the replacement. One
    /// transaction, synced. Returns the item.
    ///
    /// Refused, changing nothing, unless `file` is a replaced file in the
    /// Trash and that replacement is journaled, from the paths they have.
    pub fn put_back(&mut self, file: MediaItemId, now_unix: i64) -> StoreResult<MediaItemId> {
        let replaced = self
            .replaced_file(file)?
            .ok_or(StoreError::ReplacementChanged(file.get()))?;
        let item = replaced.item;
        self.durably(|transaction| {
            let changed = || StoreError::ReplacementChanged(item.get());
            let replacement = journaled(transaction, item)?.ok_or_else(changed)?;
            if replacement.placed.is_some()
                || replacement.from != replaced.item_path
                || replacement.to != replaced.file_path
            {
                return Err(changed());
            }
            let item_values = file_values(transaction, item)?.ok_or_else(changed)?;
            let file_values = file_values(transaction, file)?.ok_or_else(changed)?;
            // SQLite checks a unique column row by row: the two paths
            // change places through an empty one, which no path is.
            transaction.execute(
                "UPDATE media_items SET relative_path = X'' WHERE id = ?1",
                [file.get()],
            )?;
            let turned = item_values[5].clone();
            write_file_values(transaction, item, file_values)?;
            write_file_values(transaction, file, item_values)?;
            // As when its file was replaced: a photo rotated in Glister
            // stays as the user turned it.
            transaction.execute(
                "UPDATE media_items SET orientation = ?2 \
                 WHERE id = ?1 AND kind = 0 AND edited & ?3 <> 0",
                params![item.get(), turned, EditedFacts::ORIENTATION.bits()],
            )?;
            transaction.execute(
                "UPDATE media_items SET trashed_at_unix = ?2 WHERE id = ?1",
                params![file.get(), now_unix],
            )?;
            transaction.execute(
                "UPDATE media_items SET trashed_at_unix = NULL WHERE id = ?1",
                [item.get()],
            )?;
            swap_edits(transaction, item, file)?;
            forget_looks(transaction, &[item, file])?;
            transaction.execute(
                "DELETE FROM file_replacements WHERE item_id = ?1",
                [item.get()],
            )?;
            Ok(item)
        })
    }
}

/// The stored pixel size of `item`'s file, and the orientation the file
/// states: `None` for a photo rotated in Glister, whose orientation is
/// the item's.
type Frame = (Option<PixelSize>, Option<Orientation>);

fn frame(transaction: &Transaction<'_>, item: MediaItemId) -> StoreResult<Frame> {
    Ok(transaction
        .prepare_cached(
            "SELECT width, height, orientation, edited & ?2 <> 0 FROM media_items WHERE id = ?1",
        )?
        .query_row(
            params![item.get(), EditedFacts::ORIENTATION.bits()],
            |row| {
                let rotated: bool = row.get(3)?;
                let orientation = orientation_from_db(row, 2)?;
                Ok((
                    pixel_size_from_db(row, 0)?,
                    (!rotated).then_some(orientation),
                ))
            },
        )?)
}

/// The edits Glister holds for `item`, as text; `None` when it never had
/// any.
fn edits_of(transaction: &Transaction<'_>, item: MediaItemId) -> StoreResult<Option<String>> {
    Ok(transaction
        .prepare_cached("SELECT transformations FROM photo_edits WHERE item_id = ?1")?
        .query_row([item.get()], |row| row.get(0))
        .optional()?
        .flatten())
}

/// `edits`, made on a file of the frame `old`, for `new`, the same
/// picture: as they are when they hold nothing, else as `restate` gives
/// them between the two pixel sizes. `None` when the new file's pixels
/// are not the old one's resampled: stored turned otherwise, or of a size
/// the library does not know.
fn restated(
    edits: &str,
    (old_size, old_orientation): Frame,
    new: &NewFile,
    restate: fn(&str, PixelSize, PixelSize) -> Option<String>,
) -> Option<String> {
    if edits.is_empty() {
        return Some(String::new());
    }
    if old_orientation.is_some_and(|stated| stated != new.orientation) {
        return None;
    }
    restate(edits, old_size?, new.pixel_size?)
}

/// Gives `a`'s edits made in Glister to `b` and `b`'s to `a`. What each
/// one's sidecar holds stays its own: the sidecar goes with the item, not
/// the file, so the writer takes the old file's edits back out of it.
/// Both rows may exist, and the item id is the key: they are taken out,
/// then put back swapped.
fn swap_edits(transaction: &Transaction<'_>, a: MediaItemId, b: MediaItemId) -> StoreResult<()> {
    let rows: Vec<(i64, Option<String>, Option<String>)> = transaction
        .prepare_cached(
            "DELETE FROM photo_edits WHERE item_id IN (?1, ?2) \
             RETURNING item_id, transformations, sidecar_transformations",
        )?
        .query_map(params![a.get(), b.get()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut insert = transaction.prepare_cached(
        "INSERT INTO photo_edits (item_id, transformations, sidecar_transformations) \
         VALUES (?1, ?2, ?3)",
    )?;
    let (mut edits, mut sidecars) = ([None, None], [None, None]);
    for (id, transformations, sidecar) in rows {
        let index = usize::from(id != a.get());
        edits[1 - index] = transformations;
        sidecars[index] = sidecar;
    }
    for ((id, transformations), sidecar) in [a, b].into_iter().zip(edits).zip(sidecars) {
        if transformations.is_some() || sidecar.is_some() {
            insert.execute(params![id.get(), transformations, sidecar])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
