// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Heavy pictures: how they are shrunk, as the user set it, and which
//! photos are worth it under that setting, in one query
//! ([`LibraryStore::heavy_pictures`]). The rule is
//! [`glister_domain::PhotoRescaling::is_heavy`]'s, which the query states
//! in SQL. The store never touches a file: shrinking replaces each file
//! through the replacement journal (`crate::replace`).

use glister_domain::{
    MIN_HEAVY_BYTES, MediaItemId, PhotoEncoding, PhotoRescaling, PixelSize, RelativePath,
};
use rusqlite::params;

use crate::{
    LibraryStore, StoreError, StoreResult,
    codec::{id_from_db, path_from_db},
};

/// A photo worth shrinking, as the library records its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeavyPicture {
    pub id: MediaItemId,
    pub path: RelativePath,
    pub mime_type: String,
    pub file_size: u64,
    /// Stored, before orientation.
    pub pixel_size: PixelSize,
}

/// The photos out of the Trash that [`PhotoRescaling::is_heavy`] keeps,
/// then `$tail`. `?1` is whether the setting downscales, `?2` its long
/// edge, `?3` [`MIN_HEAVY_BYTES`].
macro_rules! heavy_sql {
    ($tail:literal) => {
        concat!(
            "SELECT id, relative_path, mime_type, file_size, width, height \
             FROM media_items \
             WHERE kind = 0 AND trashed_at_unix IS NULL AND width IS NOT NULL \
               AND file_size >= ?3 \
               AND ((mime_type IN ('image/tiff', 'image/bmp') AND file_size >= width * height) \
                 OR (?1 AND mime_type IN ('image/tiff', 'image/bmp', 'image/jpeg') \
                     AND max(width, height) > ?2)) ",
            $tail
        )
    };
}

/// Every heavy picture, largest file first.
const HEAVY_SQL: &str = heavy_sql!("ORDER BY file_size DESC, id");
/// The item `?4`, if heavy.
const HEAVY_ONE_SQL: &str = heavy_sql!("AND id = ?4");

/// A row of [`HEAVY_SQL`] or [`HEAVY_ONE_SQL`].
fn heavy_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HeavyPicture> {
    let (width, height): (u32, u32) = (row.get(4)?, row.get(5)?);
    Ok(HeavyPicture {
        id: id_from_db(row, 0, MediaItemId::new)?,
        path: path_from_db(row, 1)?,
        mime_type: row.get(2)?,
        file_size: u64::try_from(row.get::<_, i64>(3)?).unwrap_or_default(),
        pixel_size: PixelSize::new(width, height).ok_or(
            rusqlite::Error::IntegralValueOutOfRange(4, i64::from(width)),
        )?,
    })
}

impl LibraryStore {
    /// How heavy pictures are shrunk: JPEG XL lossless, a long edge of
    /// 4,096 pixels and quality 90 in a new library.
    pub fn photo_rescaling(&self) -> StoreResult<PhotoRescaling> {
        let (code, long_edge, quality): (u8, u32, u8) = self.connection.query_row(
            "SELECT photo_encoding, photo_long_edge, photo_quality FROM preferences",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let encoding = PhotoEncoding::from_code(code)
            .ok_or_else(|| StoreError::Database(format!("unknown photo encoding {code}")))?;
        Ok(PhotoRescaling {
            encoding,
            long_edge,
            quality,
        })
    }

    /// Stores `rescaling`, its long edge brought to the nearest step the
    /// setting offers and its quality within it.
    pub fn set_photo_rescaling(&mut self, rescaling: PhotoRescaling) -> StoreResult<()> {
        self.connection.execute(
            "UPDATE preferences SET photo_encoding = ?1, photo_long_edge = ?2, \
                photo_quality = ?3",
            params![
                rescaling.encoding.code(),
                PhotoRescaling::valid_long_edge(rescaling.long_edge),
                PhotoRescaling::valid_quality(rescaling.quality)
            ],
        )?;
        Ok(())
    }

    /// The photos out of the Trash worth shrinking under `rescaling`,
    /// largest file first: the module's rule, in one query.
    pub fn heavy_pictures(&self, rescaling: PhotoRescaling) -> StoreResult<Vec<HeavyPicture>> {
        let mut statement = self.connection.prepare_cached(HEAVY_SQL)?;
        let pictures = statement
            .query_map(
                params![
                    rescaling.encoding.downscales(),
                    rescaling.long_edge,
                    MIN_HEAVY_BYTES as i64
                ],
                heavy_from_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(pictures)
    }

    /// `id` as it is now, if it is worth shrinking under `rescaling`: the
    /// same rule, for one item.
    pub fn heavy_picture(
        &self,
        rescaling: PhotoRescaling,
        id: MediaItemId,
    ) -> StoreResult<Option<HeavyPicture>> {
        let mut statement = self.connection.prepare_cached(HEAVY_ONE_SQL)?;
        let mut rows = statement.query_map(
            params![
                rescaling.encoding.downscales(),
                rescaling.long_edge,
                MIN_HEAVY_BYTES as i64,
                id.get()
            ],
            heavy_from_row,
        )?;
        Ok(rows.next().transpose()?)
    }
}

#[cfg(test)]
mod tests;
