// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Duplicates: copies of one picture (accidental thumbnails, copies
//! resized or recompressed), grouped for the user to keep one and move the
//! others to the Trash.
//!
//! # Copies
//!
//! Two photos out of the Trash are copies when their files hold the same
//! bytes (the same content hash), or when all of these hold:
//!
//! - their perceptual signatures match: no cell differs by more than the
//!   caller's threshold (`glister_media::MAX_CELL_DIFFERENCE`, which says
//!   how it was chosen), or twice it for a thumbnail: a copy without a
//!   capture time and with at most a [`THUMBNAIL_PIXEL_SHARE`]th of the
//!   other's pixels. Other photo managers wrote such thumbnails, small and
//!   heavily compressed, without the picture's metadata; frames of a burst
//!   are neither that small nor undated;
//! - their shapes match: displayed aspect ratios within
//!   [`MAX_ASPECT_DIFFERENCE`], so a crop is not a copy;
//! - if both have a capture time, they are at most
//!   [`MAX_CAPTURE_GAP_SECONDS`] apart: a copy keeps its picture's time or
//!   loses it, while frames of a burst a few seconds apart look alike.
//!
//! Videos take no part, nor items the caller says are missing: a photo
//! whose file is gone must never be the one kept.
//!
//! # Groups
//!
//! The photos are taken in the order they are best kept in
//! ([`preference`]): the items the user chose to keep first, then the most
//! pixels, the largest file, those with a capture time, the oldest import.
//! Each photo not grouped yet gathers the photos not grouped yet that are
//! copies of it, best kept first, leaving out any the user said is not a
//! copy of one gathered: it is kept, they are marked for removal. Every photo marked is a copy of the
//! one kept, never only of another copy, so groups never chain from frame
//! to frame. An item the user chose to keep is never marked.
//!
//! Comparing every pair would take 50,000² / 2 comparisons. Copies' cells
//! differ by at most the threshold, so the means of the four quarters of
//! their grids do too: each photo is filed under those means, in bins twice
//! the threshold wide, and compared only with the photos filed in its bins
//! or in the neighbouring bin a copy could fall in (at most 16 bins).
//! Photos without a capture time, the only ones that can be thumbnails,
//! are filed a second time in bins twice as wide. Exact copies are filed
//! by content hash.
//!
//! # Removal
//!
//! [`LibraryStore::remove_duplicates`] moves exactly the items the caller
//! names to the Trash, each group in the same transaction as what merges
//! into its kept item first (albums, tags, favourite), and never a kept
//! item: a request that names one both ways moves nothing. A group whose
//! kept item is gone or in the Trash is left as it is, so no picture loses
//! its last copy outside the Trash.

use std::collections::{HashMap, HashSet};

use glister_domain::{MediaItem, MediaItemId};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    LibraryStore, StoreError, StoreResult, UnreadFile,
    codec::{id_from_db, kind_from_db, orientation_from_db, path_from_db, pixel_size_from_db},
    items::id_array,
};

/// Bytes in a perceptual signature: a 16 × 16 grid of cells, row by row.
pub const SIGNATURE_BYTES: usize = 256;

/// A photo's perceptual signature (`glister_media::picture_signature`).
pub type PictureSignature = [u8; SIGNATURE_BYTES];

/// Copies' displayed aspect ratios differ by at most this share of the
/// larger: a small thumbnail rounds its sides to whole pixels (a 64 × 43
/// copy of a 3:2 picture is 0.8 % off).
pub const MAX_ASPECT_DIFFERENCE: f32 = 0.02;

/// A thumbnail has at most this fraction of its picture's pixels: a
/// quarter, half the width and height.
pub const THUMBNAIL_PIXEL_SHARE: u64 = 4;

/// Copies with a capture time each are at most this many seconds apart.
pub const MAX_CAPTURE_GAP_SECONDS: i64 = 2;

/// Copies of one picture, as Duplicates lists them.
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateGroup {
    /// The item to keep first, then the copies marked for removal, best
    /// kept first.
    pub items: Vec<(MediaItemId, MediaItem)>,
}

impl DuplicateGroup {
    /// The item to keep: the user's choice, or the one best kept.
    pub fn keep(&self) -> MediaItemId {
        self.items[0].0
    }
}

/// One group's removal: `remove` go to the Trash, after what they hold
/// merged into `keep`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateRemoval {
    pub keep: MediaItemId,
    pub remove: Vec<MediaItemId>,
}

/// What [`LibraryStore::remove_duplicates`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemovedDuplicates {
    /// The items moved to the Trash.
    pub moved: Vec<MediaItemId>,
    /// Kept items that became favourites: a copy moved was one.
    pub favourites: Vec<MediaItemId>,
    /// Kept items that gained a tag from a copy moved.
    pub tagged: Vec<MediaItemId>,
    /// Kept items that joined an album a copy moved was in.
    pub in_albums: Vec<MediaItemId>,
    /// Groups left as they were: their kept item is gone, or in the Trash.
    pub skipped: usize,
}

/// What a copy holds that removing it would lose: the merge moves its
/// albums, tags and favourite mark, not these. Duplicates does not mark
/// such a copy for removal by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unmerged {
    /// Faces the user named.
    NamedFaces,
    /// A title or a comment.
    TitleOrComment,
    /// A capture time or a location the user set.
    EditedDateOrPlace,
}

/// A photo as grouping compares it.
#[derive(Clone, Debug)]
struct Photo {
    id: MediaItemId,
    signature: Option<PictureSignature>,
    content_hash: Option<[u8; 32]>,
    /// Displayed width over height, when the size is known.
    aspect: Option<f32>,
    pixels: u64,
    file_size: u64,
    captured: Option<i64>,
    imported: i64,
    /// The user chose to keep it.
    kept: bool,
}

impl Photo {
    /// Where the timeline shows it: its capture time, else its import.
    fn time(&self) -> i64 {
        self.captured.unwrap_or(self.imported)
    }
}

/// Whether `a` and `b` are copies of one picture (see the module's
/// documentation).
fn copies(a: &Photo, b: &Photo, max_cell_difference: u8) -> bool {
    if a.content_hash.is_some() && a.content_hash == b.content_hash {
        return true;
    }
    let (Some(signature_a), Some(signature_b)) = (&a.signature, &b.signature) else {
        return false;
    };
    let (Some(aspect_a), Some(aspect_b)) = (a.aspect, b.aspect) else {
        return false;
    };
    if (aspect_a - aspect_b).abs() > MAX_ASPECT_DIFFERENCE * aspect_a.max(aspect_b) {
        return false;
    }
    if let (Some(time_a), Some(time_b)) = (a.captured, b.captured)
        && time_a.abs_diff(time_b) > MAX_CAPTURE_GAP_SECONDS.unsigned_abs()
    {
        return false;
    }
    let max_cell_difference = if is_thumbnail(a, b) || is_thumbnail(b, a) {
        max_cell_difference.saturating_mul(2)
    } else {
        max_cell_difference
    };
    signature_a
        .iter()
        .zip(signature_b)
        .all(|(a, b)| a.abs_diff(*b) <= max_cell_difference)
}

/// Whether `small` may be a thumbnail of `large`: undated, with at most a
/// [`THUMBNAIL_PIXEL_SHARE`]th of its pixels.
fn is_thumbnail(small: &Photo, large: &Photo) -> bool {
    small.captured.is_none()
        && small.pixels > 0
        && small.pixels.saturating_mul(THUMBNAIL_PIXEL_SHARE) <= large.pixels
}

/// Whether `a` is better kept than `b`: chosen by the user, then more
/// pixels, a larger file, a capture time, an older import, a smaller id.
fn preference(a: &Photo, b: &Photo) -> std::cmp::Ordering {
    b.kept
        .cmp(&a.kept)
        .then(b.pixels.cmp(&a.pixels))
        .then(b.file_size.cmp(&a.file_size))
        .then(b.captured.is_some().cmp(&a.captured.is_some()))
        .then(a.imported.cmp(&b.imported))
        .then(a.id.cmp(&b.id))
}

/// The mean of each quarter of a signature's grid: top left, top right,
/// bottom left, bottom right.
fn quarters(signature: &PictureSignature) -> [f32; 4] {
    let mut sums = [0_u32; 4];
    for (index, &cell) in signature.iter().enumerate() {
        let (row, column) = (index / 16, index % 16);
        sums[usize::from(row >= 8) * 2 + usize::from(column >= 8)] += u32::from(cell);
    }
    sums.map(|sum| sum as f32 / 64.0)
}

/// The bin `value` is filed in, among bins `width` wide, and the
/// neighbouring bin a value at most `reach` away may be in: with bins at
/// least twice `reach` wide, there is at most one.
fn bins(value: f32, width: f32, reach: f32) -> (i32, Option<i32>) {
    let bin = (value / width).floor();
    let offset = value - bin * width;
    let neighbour = if offset < reach {
        Some(bin as i32 - 1)
    } else if offset >= width - reach {
        Some(bin as i32 + 1)
    } else {
        None
    };
    (bin as i32, neighbour)
}

/// The bins of the means of a signature's quarters ([`quarters`],
/// [`bins`]).
fn filed(signature: &PictureSignature, width: f32, reach: f32) -> [(i32, Option<i32>); 4] {
    quarters(signature).map(|mean| bins(mean, width, reach))
}

/// Every key a copy of a signature filed as `filed` may be filed under:
/// each quarter's bin or its neighbour, at most 16 keys.
fn keys(filed: [(i32, Option<i32>); 4]) -> Vec<[i32; 4]> {
    let mut keys = vec![[0; 4]];
    for (dimension, (bin, neighbour)) in filed.into_iter().enumerate() {
        let mut next = Vec::with_capacity(keys.len() * 2);
        for key in &keys {
            for bin in std::iter::once(bin).chain(neighbour) {
                let mut key = *key;
                key[dimension] = bin;
                next.push(key);
            }
        }
        keys = next;
    }
    keys
}

/// The groups among `photos`, each as indices into it: the kept photo
/// first, then its copies best kept first. Pairs in `dismissed` (smaller
/// id first) are never grouped.
fn group(
    photos: &[Photo],
    dismissed: &HashSet<(MediaItemId, MediaItemId)>,
    max_cell_difference: u8,
) -> Vec<Vec<usize>> {
    let reach = f32::from(max_cell_difference);
    let width = (2.0 * reach).max(1.0);
    // Undated photos, which may be thumbnails, in bins for twice the reach.
    let (wide_reach, wide_width) = (2.0 * reach, 2.0 * width);
    let mut by_bins: HashMap<[i32; 4], Vec<usize>> = HashMap::new();
    let mut undated_by_bins: HashMap<[i32; 4], Vec<usize>> = HashMap::new();
    let mut by_content: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
    for (index, photo) in photos.iter().enumerate() {
        if let Some(signature) = &photo.signature {
            by_bins
                .entry(filed(signature, width, reach).map(|(bin, _)| bin))
                .or_default()
                .push(index);
            if photo.captured.is_none() {
                undated_by_bins
                    .entry(filed(signature, wide_width, wide_reach).map(|(bin, _)| bin))
                    .or_default()
                    .push(index);
            }
        }
        if let Some(hash) = photo.content_hash {
            by_content.entry(hash).or_default().push(index);
        }
    }
    let mut order: Vec<usize> = (0..photos.len()).collect();
    order.sort_by(|&a, &b| preference(&photos[a], &photos[b]));
    let mut rank = vec![0; photos.len()];
    for (position, &index) in order.iter().enumerate() {
        rank[index] = position;
    }
    let mut grouped = vec![false; photos.len()];
    let mut groups = Vec::new();
    for &leader in &order {
        if grouped[leader] {
            continue;
        }
        let kept = &photos[leader];
        let mut found: Vec<usize> = Vec::new();
        if let Some(hash) = &kept.content_hash {
            found.extend(by_content.get(hash).into_iter().flatten());
        }
        if let Some(signature) = &kept.signature {
            for key in keys(filed(signature, width, reach)) {
                found.extend(by_bins.get(&key).into_iter().flatten());
            }
            for key in keys(filed(signature, wide_width, wide_reach)) {
                found.extend(undated_by_bins.get(&key).into_iter().flatten());
            }
        }
        found.sort_unstable();
        found.dedup();
        found.retain(|&other| {
            let copy = &photos[other];
            other != leader
                && !grouped[other]
                && !copy.kept
                && copies(kept, copy, max_cell_difference)
        });
        // Best kept first; none the user said is not a copy of one taken.
        found.sort_by_key(|&other| rank[other]);
        let apart = |a: MediaItemId, b: MediaItemId| dismissed.contains(&(a.min(b), a.max(b)));
        let mut members = vec![leader];
        for other in found {
            if !members
                .iter()
                .any(|&member| apart(photos[member].id, photos[other].id))
            {
                members.push(other);
            }
        }
        if members.len() < 2 {
            continue;
        }
        for &member in &members {
            grouped[member] = true;
        }
        groups.push(members);
    }
    // Newest first, as the timeline shows them.
    groups.sort_by_key(|members| {
        let kept = &photos[members[0]];
        std::cmp::Reverse((kept.time(), kept.id))
    });
    groups
}

/// The ids of `rows`, those `select` lists, which takes them as `?1`.
fn listed(
    transaction: &Transaction<'_>,
    select: &str,
    parameters: impl rusqlite::Params,
) -> StoreResult<Vec<MediaItemId>> {
    let mut statement = transaction.prepare_cached(select)?;
    let ids = statement
        .query_map(parameters, |row| id_from_db(row, 0, MediaItemId::new))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

impl LibraryStore {
    /// Every photo whose perceptual signature has not been looked for,
    /// newest first, so the top of the timeline comes first.
    pub fn photos_without_signature(&self) -> StoreResult<Vec<UnreadFile>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, kind, relative_path FROM media_items AS m \
             WHERE kind = 0 \
               AND NOT EXISTS (SELECT 1 FROM picture_signatures WHERE item_id = m.id) \
             ORDER BY COALESCE(captured_local, imported_at_unix) DESC, id DESC",
        )?;
        let files = statement
            .query_map([], |row| {
                Ok(UnreadFile {
                    id: id_from_db(row, 0, MediaItemId::new)?,
                    kind: kind_from_db(row, 1)?,
                    path: path_from_db(row, 2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(files)
    }

    /// Stores each photo's signature, `None` for one that cannot be
    /// decoded, replacing any stored. An item deleted meanwhile is
    /// skipped.
    pub fn record_signatures(
        &mut self,
        signatures: &[(MediaItemId, Option<PictureSignature>)],
    ) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO picture_signatures (item_id, signature) \
                 SELECT id, ?2 FROM media_items WHERE id = ?1 \
                 ON CONFLICT (item_id) DO UPDATE SET signature = excluded.signature",
            )?;
            for (id, signature) in signatures {
                insert.execute(params![id.get(), signature.as_ref().map(|s| s.as_slice())])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// The groups of copies among the photos out of the Trash, hidden ones
    /// included, but not those in `missing`, newest first. Signatures
    /// match when no cell differs by more than `max_cell_difference`.
    pub fn duplicate_groups(
        &self,
        max_cell_difference: u8,
        missing: &HashSet<MediaItemId>,
    ) -> StoreResult<Vec<DuplicateGroup>> {
        let photos = {
            let mut statement = self.connection.prepare_cached(
                "SELECT m.id, s.signature, m.content_hash, m.width, m.height, m.orientation, \
                        m.file_size, m.captured_local, m.imported_at_unix, \
                        k.item_id IS NOT NULL \
                 FROM media_items AS m \
                 LEFT JOIN picture_signatures AS s ON s.item_id = m.id \
                 LEFT JOIN duplicate_keepers AS k ON k.item_id = m.id \
                 WHERE m.kind = 0 AND m.trashed_at_unix IS NULL \
                   AND (s.signature IS NOT NULL OR m.content_hash IS NOT NULL)",
            )?;
            statement
                .query_map([], |row| {
                    let size = pixel_size_from_db(row, 3)?;
                    let orientation = orientation_from_db(row, 5)?;
                    Ok(Photo {
                        id: id_from_db(row, 0, MediaItemId::new)?,
                        signature: row
                            .get::<_, Option<Vec<u8>>>(1)?
                            .and_then(|bytes| bytes.try_into().ok()),
                        content_hash: row
                            .get::<_, Option<Vec<u8>>>(2)?
                            .and_then(|bytes| bytes.try_into().ok()),
                        aspect: size.map(|size| size.displayed_aspect_ratio(orientation)),
                        pixels: size
                            .map_or(0, |size| u64::from(size.width()) * u64::from(size.height())),
                        file_size: u64::try_from(row.get::<_, i64>(6)?).unwrap_or_default(),
                        captured: row.get(7)?,
                        imported: row.get(8)?,
                        kept: row.get(9)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<Photo>>>()?
                .into_iter()
                .filter(|photo| !missing.contains(&photo.id))
                .collect::<Vec<_>>()
        };
        let dismissed: HashSet<(MediaItemId, MediaItemId)> = {
            let mut statement = self
                .connection
                .prepare_cached("SELECT item_a, item_b FROM duplicate_dismissals")?;
            statement
                .query_map([], |row| {
                    Ok((
                        id_from_db(row, 0, MediaItemId::new)?,
                        id_from_db(row, 1, MediaItemId::new)?,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?
        };
        let groups = group(&photos, &dismissed, max_cell_difference);
        let ids: Vec<MediaItemId> = groups
            .iter()
            .flatten()
            .map(|&index| photos[index].id)
            .collect();
        let mut items: HashMap<MediaItemId, MediaItem> = self.items(&ids)?.into_iter().collect();
        Ok(groups
            .into_iter()
            .map(|members| DuplicateGroup {
                items: members
                    .into_iter()
                    .filter_map(|index| {
                        let id = photos[index].id;
                        Some((id, items.remove(&id)?))
                    })
                    .collect(),
            })
            .filter(|group| group.items.len() > 1)
            .collect())
    }

    /// Those of `items` that hold what [`Self::remove_duplicates`] does
    /// not merge, with the first such thing found.
    pub fn unmerged(&self, items: &[MediaItemId]) -> StoreResult<HashMap<MediaItemId, Unmerged>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, \
                    EXISTS (SELECT 1 FROM faces WHERE item_id = m.id AND assigned_by = 1), \
                    COALESCE(title, '') <> '' OR COALESCE(comment, '') <> '', \
                    edited & 3 <> 0 \
             FROM media_items AS m WHERE id IN rarray(?1)",
        )?;
        let rows = statement
            .query_map([id_array(items)], |row| {
                let id = id_from_db(row, 0, MediaItemId::new)?;
                let unmerged = if row.get(1)? {
                    Some(Unmerged::NamedFaces)
                } else if row.get(2)? {
                    Some(Unmerged::TitleOrComment)
                } else if row.get(3)? {
                    Some(Unmerged::EditedDateOrPlace)
                } else {
                    None
                };
                Ok(unmerged.map(|unmerged| (id, unmerged)))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().flatten().collect())
    }

    /// The user keeps `keep` among `group`, the copies Duplicates showed
    /// with it: it is kept first from now on, and none of the others is.
    pub fn keep_duplicate(&mut self, group: &[MediaItemId], keep: MediaItemId) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "DELETE FROM duplicate_keepers WHERE item_id IN rarray(?1)",
            [id_array(group)],
        )?;
        transaction.execute(
            "INSERT INTO duplicate_keepers (item_id) SELECT id FROM media_items WHERE id = ?1 \
             ON CONFLICT DO NOTHING",
            [keep.get()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// The user says `group` are not copies of each other: no two of them
    /// are grouped again.
    pub fn dismiss_duplicates(&mut self, group: &[MediaItemId]) -> StoreResult<()> {
        self.connection.execute(
            "INSERT INTO duplicate_dismissals (item_a, item_b) \
             SELECT a.id, b.id FROM media_items AS a, media_items AS b \
             WHERE a.id IN rarray(?1) AND b.id IN rarray(?1) AND a.id < b.id \
             ON CONFLICT DO NOTHING",
            [id_array(group)],
        )?;
        Ok(())
    }

    /// Moves to the Trash, as of `now_unix`, exactly the items each of
    /// `removals` names to remove, after merging into its kept item the
    /// albums and tags they are in and their favourite mark; each group in
    /// the one transaction. Items already in the Trash, or gone, are left
    /// out. A group whose kept item is gone or in the Trash is left as it
    /// is. Fails, moving nothing, when an item is named both to keep and to
    /// remove.
    pub fn remove_duplicates(
        &mut self,
        removals: &[DuplicateRemoval],
        now_unix: i64,
    ) -> StoreResult<RemovedDuplicates> {
        let kept: HashSet<MediaItemId> = removals.iter().map(|removal| removal.keep).collect();
        if let Some(both) = removals
            .iter()
            .flat_map(|removal| &removal.remove)
            .find(|item| kept.contains(item))
        {
            return Err(StoreError::KeptAndRemoved(both.get()));
        }
        let mut removed = RemovedDuplicates::default();
        let transaction = self.connection.transaction()?;
        for removal in removals {
            let keep = removal.keep.get();
            let present = transaction
                .query_row(
                    "SELECT 1 FROM media_items WHERE id = ?1 AND trashed_at_unix IS NULL",
                    [keep],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if !present {
                removed.skipped += 1;
                continue;
            }
            let copies = listed(
                &transaction,
                "SELECT id FROM media_items WHERE id IN rarray(?1) AND trashed_at_unix IS NULL",
                [id_array(&removal.remove)],
            )?;
            if copies.is_empty() {
                continue;
            }
            let copies_array = id_array(&copies);
            let tags = listed(
                &transaction,
                "INSERT INTO item_tags (tag_id, item_id) \
                 SELECT DISTINCT tag_id, ?2 FROM item_tags WHERE item_id IN rarray(?1) \
                 ON CONFLICT DO NOTHING RETURNING item_id",
                params![copies_array, keep],
            )?;
            let albums = listed(
                &transaction,
                "INSERT INTO album_items (album_id, item_id) \
                 SELECT DISTINCT album_id, ?2 FROM album_items WHERE item_id IN rarray(?1) \
                 ON CONFLICT DO NOTHING RETURNING item_id",
                params![copies_array, keep],
            )?;
            let favourite = listed(
                &transaction,
                "UPDATE media_items SET favourite = 1 \
                 WHERE id = ?2 AND favourite = 0 \
                   AND EXISTS (SELECT 1 FROM media_items \
                               WHERE id IN rarray(?1) AND favourite = 1) \
                 RETURNING id",
                params![copies_array, keep],
            )?;
            let moved = listed(
                &transaction,
                "UPDATE media_items SET trashed_at_unix = ?2 \
                 WHERE trashed_at_unix IS NULL AND id IN rarray(?1) \
                 RETURNING id",
                params![copies_array, now_unix],
            )?;
            removed.moved.extend(moved);
            removed.favourites.extend(favourite);
            if !tags.is_empty() {
                // Its tags changed: its sidecar mirrors them.
                crate::sidecars::mirror(&transaction, &[removal.keep])?;
                removed.tagged.push(removal.keep);
            }
            if !albums.is_empty() {
                removed.in_albums.push(removal.keep);
            }
        }
        transaction.commit()?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests;
