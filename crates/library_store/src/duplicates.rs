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
//! - their perceptual signatures match, one of them turned by a quarter
//!   turn or more if need be (a copy may be turned otherwise than its
//!   picture): no cell differs by more than the
//!   caller's threshold (`glister_media::MAX_CELL_DIFFERENCE`, which says
//!   how it was chosen), or twice it for a thumbnail: a copy without a
//!   capture time and with at most a [`THUMBNAIL_PIXEL_SHARE`]th of the
//!   other's pixels. Other photo managers wrote such thumbnails, small and
//!   heavily compressed, without the picture's metadata; frames of a burst
//!   are neither that small nor undated;
//! - their shapes match: long side over short side within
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
//! Comparing every pair would take 50,000² / 2 comparisons. A photo with
//! a capture time is compared with those captured at most
//! [`MAX_CAPTURE_GAP_SECONDS`] apart, found by time, and with those without
//! one. Copies' cells differ by at most the threshold, so the means of the
//! four quarters of their grids do too: those without a capture time are
//! filed under those means, in bins four times the threshold wide (twice
//! its doubling for thumbnails), and the others in bins twice as wide; a
//! photo is compared only with those filed in the bins or in the
//! neighbouring bin a copy could fall in (at most 16 bins), for each of its
//! four quarter turns. Exact copies are filed by content hash.
//!
//! # Removal
//!
//! [`LibraryStore::remove_duplicates`] moves exactly the items the caller
//! names to the Trash, each group in the same transaction as what merges
//! into its kept item first (albums, tags, favourite), and never a kept
//! item: a request that names one both ways moves nothing. A group whose
//! kept item is gone or in the Trash is left as it is, so no picture loses
//! its last copy outside the Trash.
//!
//! A copy the user rotated, in Glister or in Shotwell, passes its rotation
//! on: the kept item, unless rotated itself, turns to show the picture as
//! the first such copy showed it. Signatures are of the pictures as their
//! files show them, so this takes each file's own orientation, which the
//! caller reads.
//!
//! The faces the user named or otherwise corrected in a copy move to the
//! kept item, turned as its file shows the picture, in the same
//! transaction ([`glister_faces::people::FaceSet::adopt_user_faces`]).

use std::collections::{HashMap, HashSet};

use glister_domain::{MediaItem, MediaItemId, Orientation, QuarterTurn, RelativePath};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    EditedFacts, LibraryStore, OrientationChanged, StoreError, StoreResult, UnreadFile,
    codec::{id_from_db, kind_from_db, orientation_from_db, path_from_db, pixel_size_from_db},
    items::id_array,
    orientations::photo_states,
};

/// Bytes in a perceptual signature: a 16 × 16 grid of cells, row by row.
pub const SIGNATURE_BYTES: usize = 256;

/// A photo's perceptual signature (`glister_media::picture_signature`).
pub type PictureSignature = [u8; SIGNATURE_BYTES];

/// Copies' shapes, long side over short side, differ by at most this
/// share of the larger: a small thumbnail rounds its sides to whole pixels (a 64 × 43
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
    /// Kept items turned to show as a copy moved, rotated by the user, did.
    pub turned: Vec<OrientationChanged>,
    /// Kept items that took the faces the user named, or otherwise
    /// corrected, in a copy moved.
    pub faces: Vec<MediaItemId>,
    /// Groups left as they were: their kept item is gone, or in the Trash.
    pub skipped: usize,
}

/// What a copy holds that removing it would lose: the merge moves its
/// albums, tags, favourite mark, rotation and faces, not these. Duplicates
/// does not mark such a copy for removal by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unmerged {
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
    /// Long side over short side, when the size is known: the same
    /// whichever way the picture is turned.
    shape: Option<f32>,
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
/// documentation); `turns` are `a`'s signature in its four quarter turns
/// ([`turns`]).
fn copies(a: &Photo, turns: &[PictureSignature], b: &Photo, max_cell_difference: u8) -> bool {
    if a.content_hash.is_some() && a.content_hash == b.content_hash {
        return true;
    }
    let Some(signature_b) = &b.signature else {
        return false;
    };
    let (Some(shape_a), Some(shape_b)) = (a.shape, b.shape) else {
        return false;
    };
    if (shape_a - shape_b).abs() > MAX_ASPECT_DIFFERENCE * shape_a.max(shape_b) {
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
    turns.iter().any(|signature_a| {
        signature_a
            .iter()
            .zip(signature_b)
            .all(|(a, b)| a.abs_diff(*b) <= max_cell_difference)
    })
}

/// `signature` in its four quarter turns, as it is first.
fn turns(signature: &PictureSignature) -> [PictureSignature; 4] {
    std::array::from_fn(|turns| turned(signature, turns as u8))
}

/// The most two signatures' cells differ by.
fn difference(a: &PictureSignature, b: &PictureSignature) -> u8 {
    a.iter()
        .zip(b)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

/// `signature`'s picture turned `turns` quarter turns clockwise: the top
/// row becomes the right column.
fn turned(signature: &PictureSignature, turns: u8) -> PictureSignature {
    let mut turned = *signature;
    for _ in 0..turns % 4 {
        let before = turned;
        for row in 0..16 {
            for column in 0..16 {
                turned[row * 16 + column] = before[(15 - column) * 16 + row];
            }
        }
    }
    turned
}

/// The quarter turns clockwise `copy`'s picture takes to look most like
/// `kept`'s.
fn closest_turn(kept: &PictureSignature, copy: &PictureSignature) -> u8 {
    (0..4)
        .min_by_key(|&turns| difference(kept, &turned(copy, turns)))
        .unwrap_or(0)
}

/// `orientation`, shown turned `turns` quarter turns clockwise.
fn turned_by(orientation: Orientation, turns: u8) -> Orientation {
    (0..turns % 4).fold(orientation, |orientation, _| {
        orientation.turned(QuarterTurn::Clockwise)
    })
}

/// How a photo of a removal is shown, for its kept item to show as it.
struct Looks {
    orientation: Orientation,
    /// Shown in `orientation`: rotated or edited in Glister, or edited in
    /// Shotwell.
    /// Otherwise it shows as its file says.
    by_library: bool,
    path: RelativePath,
    signature: Option<PictureSignature>,
}

/// The quarter turns clockwise `looks` shows its file's picture turned
/// by: none for a photo shown as its file says. `None` when its file's
/// orientation cannot be read, or differs by more than turns (a mirror).
fn library_turns(
    looks: &Looks,
    file_orientation: &dyn Fn(&RelativePath) -> Option<Orientation>,
) -> Option<u8> {
    if !looks.by_library {
        return Some(0);
    }
    let file = file_orientation(&looks.path)?;
    (0..4).find(|&turns| turned_by(file, turns) == looks.orientation)
}

/// The orientation `keep` takes to show its picture as the first of
/// `remove` the user rotated shows it, if `keep` is not rotated itself
/// and they show it otherwise.
fn inherited(
    keep: MediaItemId,
    remove: &[MediaItemId],
    looks: &HashMap<MediaItemId, Looks>,
    file_orientation: &dyn Fn(&RelativePath) -> Option<Orientation>,
) -> Option<Orientation> {
    let kept = looks.get(&keep)?;
    if library_turns(kept, file_orientation)? != 0 {
        return None;
    }
    let (copy, copy_turns) = remove
        .iter()
        .filter_map(|id| looks.get(id))
        .find_map(|copy| {
            let turns = library_turns(copy, file_orientation)?;
            (turns != 0).then_some((copy, turns))
        })?;
    // The kept file's picture is the copy's turned `shift` times.
    let shift = closest_turn(kept.signature.as_ref()?, copy.signature.as_ref()?);
    let turns = (copy_turns + 4 - shift) % 4;
    if turns == 0 {
        return None;
    }
    Some(turned_by(file_orientation(&kept.path)?, turns))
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
    // Undated photos, which may be thumbnails, in bins for twice the reach;
    // dated ones in bins for the reach, for the undated photos to find.
    let (wide_reach, wide_width) = (2.0 * reach, 2.0 * width);
    let mut dated_by_bins: HashMap<[i32; 4], Vec<usize>> = HashMap::new();
    let mut undated_by_bins: HashMap<[i32; 4], Vec<usize>> = HashMap::new();
    let mut by_content: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
    for (index, photo) in photos.iter().enumerate() {
        if let Some(signature) = &photo.signature {
            if photo.captured.is_some() {
                dated_by_bins
                    .entry(filed(signature, width, reach).map(|(bin, _)| bin))
                    .or_default()
                    .push(index);
            } else {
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
    // The dated photos, by capture time.
    let mut by_time: Vec<(i64, usize)> = photos
        .iter()
        .enumerate()
        .filter_map(|(index, photo)| Some((photo.captured?, index)))
        .collect();
    by_time.sort_unstable();
    let by_time_indices: Vec<usize> = by_time.iter().map(|&(_, index)| index).collect();
    let mut order: Vec<usize> = (0..photos.len()).collect();
    order.sort_by(|&a, &b| preference(&photos[a], &photos[b]));
    let mut rank = vec![0; photos.len()];
    for (position, &index) in order.iter().enumerate() {
        rank[index] = position;
    }
    let mut grouped = vec![false; photos.len()];
    let mut seen = vec![usize::MAX; photos.len()];
    let mut groups = Vec::new();
    for &leader in &order {
        if grouped[leader] {
            continue;
        }
        let kept = &photos[leader];
        let kept_turns = kept.signature.as_ref().map(turns);
        let kept_turns = kept_turns.as_ref().map_or(&[][..], |turns| &turns[..]);
        // Each photo filed in several of the bins looked in is compared
        // once: `seen` holds the leader that last looked at it.
        let mut found: Vec<usize> = Vec::new();
        let mut consider = |others: &[usize]| {
            for &other in others {
                if std::mem::replace(&mut seen[other], leader) == leader {
                    continue;
                }
                let copy = &photos[other];
                if other != leader
                    && !grouped[other]
                    && !copy.kept
                    && copies(kept, kept_turns, copy, max_cell_difference)
                {
                    found.push(other);
                }
            }
        };
        if let Some(hash) = &kept.content_hash {
            consider(by_content.get(hash).map_or(&[], Vec::as_slice));
        }
        if let Some(time) = kept.captured {
            let gap = MAX_CAPTURE_GAP_SECONDS;
            let from = by_time.partition_point(|&(other, _)| other < time - gap);
            let to = by_time.partition_point(|&(other, _)| other <= time + gap);
            consider(&by_time_indices[from..to]);
        }
        for signature in kept_turns {
            if kept.captured.is_none() {
                for key in keys(filed(signature, width, reach)) {
                    consider(dated_by_bins.get(&key).map_or(&[], Vec::as_slice));
                }
            }
            for key in keys(filed(signature, wide_width, wide_reach)) {
                consider(undated_by_bins.get(&key).map_or(&[], Vec::as_slice));
            }
        }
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
                "SELECT m.id, s.signature, m.content_hash, m.width, m.height, \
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
                    Ok(Photo {
                        id: id_from_db(row, 0, MediaItemId::new)?,
                        signature: row
                            .get::<_, Option<Vec<u8>>>(1)?
                            .and_then(|bytes| bytes.try_into().ok()),
                        content_hash: row
                            .get::<_, Option<Vec<u8>>>(2)?
                            .and_then(|bytes| bytes.try_into().ok()),
                        shape: size.map(|size| {
                            let (width, height) = (size.width() as f32, size.height() as f32);
                            width.max(height) / width.min(height).max(1.0)
                        }),
                        pixels: size
                            .map_or(0, |size| u64::from(size.width()) * u64::from(size.height())),
                        file_size: u64::try_from(row.get::<_, i64>(5)?).unwrap_or_default(),
                        captured: row.get(6)?,
                        imported: row.get(7)?,
                        kept: row.get(8)?,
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
                    COALESCE(title, '') <> '' OR COALESCE(comment, '') <> '', \
                    edited & 3 <> 0 \
             FROM media_items AS m WHERE id IN rarray(?1)",
        )?;
        let rows = statement
            .query_map([id_array(items)], |row| {
                let id = id_from_db(row, 0, MediaItemId::new)?;
                let unmerged = if row.get(1)? {
                    Some(Unmerged::TitleOrComment)
                } else if row.get(2)? {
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

    /// How each photo among `ids` is shown ([`Looks`]).
    fn looks(&self, ids: &[MediaItemId]) -> StoreResult<HashMap<MediaItemId, Looks>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT m.id, m.orientation, \
                    m.edited & ?2 <> 0 OR EXISTS ( \
                        SELECT 1 FROM shotwell_items s \
                        WHERE s.item_id = m.id AND s.shotwell_kind = 0 \
                          AND trim(s.transformations, char(32, 9, 10, 13)) <> '') \
                    OR EXISTS (SELECT 1 FROM photo_edits g \
                               WHERE g.item_id = m.id AND g.transformations IS NOT NULL), \
                    m.relative_path, p.signature \
             FROM media_items AS m \
             LEFT JOIN picture_signatures AS p ON p.item_id = m.id \
             WHERE m.id IN rarray(?1) AND m.kind = 0",
        )?;
        let looks = statement
            .query_map(
                params![id_array(ids), EditedFacts::ORIENTATION.bits()],
                |row| {
                    Ok((
                        id_from_db(row, 0, MediaItemId::new)?,
                        Looks {
                            orientation: orientation_from_db(row, 1)?,
                            by_library: row.get(2)?,
                            path: path_from_db(row, 3)?,
                            signature: row
                                .get::<_, Option<Vec<u8>>>(4)?
                                .and_then(|bytes| bytes.try_into().ok()),
                        },
                    ))
                },
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(looks)
    }

    /// Moves to the Trash, as of `now_unix`, exactly the items each of
    /// `removals` names to remove, after merging into its kept item the
    /// albums and tags they are in, their favourite mark, the faces the
    /// user corrected, and the rotation of the first the user rotated (see
    /// the module's documentation;
    /// `file_orientation` reads a file's own orientation); each group in
    /// the one transaction. Items already in the Trash, or gone, are left
    /// out. A group whose kept item is gone or in the Trash is left as it
    /// is. Fails, moving nothing, when an item is named both to keep and to
    /// remove.
    pub fn remove_duplicates(
        &mut self,
        removals: &[DuplicateRemoval],
        now_unix: i64,
        file_orientation: &dyn Fn(&RelativePath) -> Option<Orientation>,
    ) -> StoreResult<RemovedDuplicates> {
        let kept: HashSet<MediaItemId> = removals.iter().map(|removal| removal.keep).collect();
        if let Some(both) = removals
            .iter()
            .flat_map(|removal| &removal.remove)
            .find(|item| kept.contains(item))
        {
            return Err(StoreError::KeptAndRemoved(both.get()));
        }
        // Read before the transaction: the files' orientations are read
        // only for the photos rotated, and the kept items they pass it to.
        let all: Vec<MediaItemId> = removals
            .iter()
            .flat_map(|removal| std::iter::once(&removal.keep).chain(&removal.remove))
            .copied()
            .collect();
        let looks = self.looks(&all)?;
        let inherits: HashMap<MediaItemId, Orientation> = removals
            .iter()
            .filter_map(|removal| {
                inherited(removal.keep, &removal.remove, &looks, file_orientation)
                    .map(|orientation| (removal.keep, orientation))
            })
            .collect();
        let mut removed = RemovedDuplicates::default();
        let transaction = self.connection.transaction()?;
        // The face set is read, once, only when a copy has faces.
        let removes: Vec<MediaItemId> = removals
            .iter()
            .flat_map(|removal| &removal.remove)
            .copied()
            .collect();
        let with_faces: HashSet<MediaItemId> = listed(
            &transaction,
            "SELECT DISTINCT item_id FROM faces WHERE item_id IN rarray(?1)",
            [id_array(&removes)],
        )?
        .into_iter()
        .collect();
        let mut faces = if with_faces.is_empty() {
            None
        } else {
            let before = crate::faces::load(&transaction)?;
            Some((before.clone(), before))
        };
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
            if let Some((_, after)) = &mut faces {
                let signature = |id| looks.get(id).and_then(|looks| looks.signature.as_ref());
                let mut adopted = false;
                for copy in moved.iter().filter(|copy| with_faces.contains(copy)) {
                    // The quarter turns that take the copy's file picture
                    // to the kept one's; none for the same bytes.
                    let turns = match (signature(&removal.keep), signature(copy)) {
                        (Some(kept), Some(copy)) => closest_turn(kept, copy),
                        _ => 0,
                    };
                    let into = removal.keep.get() as u64;
                    if !after
                        .adopt_user_faces(copy.get() as u64, into, turns)
                        .is_empty()
                    {
                        adopted = true;
                        // Restored from the Trash, it is scanned again for
                        // the faces it gave away.
                        transaction
                            .execute("DELETE FROM face_scans WHERE item_id = ?1", [copy.get()])?;
                    }
                }
                if adopted {
                    removed.faces.push(removal.keep);
                }
            }
            removed.moved.extend(moved);
            removed.favourites.extend(favourite);
            if let Some(&orientation) = inherits.get(&removal.keep) {
                let mark = EditedFacts::ORIENTATION;
                let before = photo_states(
                    &transaction,
                    &std::rc::Rc::new(vec![rusqlite::types::Value::from(keep)]),
                )?;
                transaction.execute(
                    "UPDATE media_items SET orientation = ?2, edited = edited | ?3 \
                     WHERE id = ?1 AND kind = 0",
                    params![keep, orientation.exif(), mark.bits()],
                )?;
                if let Some(&before) = before.get(&removal.keep) {
                    removed.turned.push(OrientationChanged {
                        before,
                        after: crate::OrientationState {
                            id: removal.keep,
                            orientation,
                            edited: mark,
                        },
                    });
                }
            }
            let turned = inherits.contains_key(&removal.keep);
            if !tags.is_empty() || turned {
                // Its tags or its orientation changed: its sidecar
                // mirrors them.
                crate::sidecars::mirror(&transaction, &[removal.keep])?;
            }
            if !tags.is_empty() {
                removed.tagged.push(removal.keep);
            }
            if !albums.is_empty() {
                removed.in_albums.push(removal.keep);
            }
        }
        if let Some((before, after)) = faces {
            crate::faces::write_faces(&transaction, &before, &after)?;
        }
        transaction.commit()?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests;
