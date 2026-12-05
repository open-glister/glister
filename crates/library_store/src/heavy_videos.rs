// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Heavy videos: how they are re-encoded, as the user set it, and which
//! videos are worth it under that setting. One query reads the videos that
//! could be (out of the Trash, every fact the rule needs known, at least
//! [`MIN_VIDEO_SAVING_BYTES`]); [`VideoRescaling::is_heavy`], the rule,
//! picks among them. The store never touches a file: re-encoding replaces
//! each file through the replacement journal (`crate::replace`).

use std::time::Duration;

use glister_domain::{
    MIN_VIDEO_SAVING_BYTES, MediaItemId, PixelSize, RelativePath, VideoCodec, VideoRescaling,
};
use rusqlite::params;

use crate::{
    LibraryStore, StoreError, StoreResult,
    codec::{duration_from_db, id_from_db, path_from_db},
};

/// A video worth re-encoding, as the library records its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeavyVideo {
    pub id: MediaItemId,
    pub path: RelativePath,
    pub file_size: u64,
    /// Stored, before rotation.
    pub pixel_size: PixelSize,
    pub duration: Duration,
}

impl HeavyVideo {
    /// A guess of the bytes re-encoding it under `rescaling` saves.
    pub fn estimated_saving(&self, rescaling: VideoRescaling) -> u64 {
        let estimate = rescaling.estimated_size(
            self.file_size,
            self.pixel_size.width(),
            self.pixel_size.height(),
            self.duration,
        );
        self.file_size - estimate
    }
}

/// The videos out of the Trash whose facts the rule needs are known and
/// that are large enough to save [`MIN_VIDEO_SAVING_BYTES`], then `$tail`.
/// `?1` is [`MIN_VIDEO_SAVING_BYTES`].
macro_rules! candidates_sql {
    ($tail:literal) => {
        concat!(
            "SELECT id, relative_path, file_size, width, height, video_duration_ms \
             FROM media_items \
             WHERE kind = 1 AND trashed_at_unix IS NULL AND width IS NOT NULL \
               AND video_duration_ms > 0 AND file_size >= ?1 ",
            $tail
        )
    };
}

/// Every candidate, largest file first.
const CANDIDATES_SQL: &str = candidates_sql!("ORDER BY file_size DESC, id");
/// The item `?2`, if a candidate.
const CANDIDATE_SQL: &str = candidates_sql!("AND id = ?2");

/// A row of [`CANDIDATES_SQL`] or [`CANDIDATE_SQL`].
fn video_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HeavyVideo> {
    let (width, height): (u32, u32) = (row.get(3)?, row.get(4)?);
    Ok(HeavyVideo {
        id: id_from_db(row, 0, MediaItemId::new)?,
        path: path_from_db(row, 1)?,
        file_size: u64::try_from(row.get::<_, i64>(2)?).unwrap_or_default(),
        pixel_size: PixelSize::new(width, height).ok_or(
            rusqlite::Error::IntegralValueOutOfRange(3, i64::from(width)),
        )?,
        duration: duration_from_db(row, 5)?.unwrap_or_default(),
    })
}

/// Whether `video` is heavy under `rescaling`: the domain's rule.
fn heavy(rescaling: VideoRescaling, video: &HeavyVideo) -> bool {
    rescaling.is_heavy(
        video.file_size,
        video.pixel_size.width(),
        video.pixel_size.height(),
        video.duration,
    )
}

impl LibraryStore {
    /// How heavy videos are re-encoded: HEVC at quality level 3 (QP 28),
    /// at full size, in a new library.
    pub fn video_rescaling(&self) -> StoreResult<VideoRescaling> {
        let (code, quality, short_side): (u8, u8, u32) = self.connection.query_row(
            "SELECT video_codec, video_quality, video_max_short_side FROM preferences",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let codec = VideoCodec::from_code(code)
            .ok_or_else(|| StoreError::Database(format!("unknown video codec {code}")))?;
        Ok(VideoRescaling {
            codec,
            quality,
            max_short_side: (short_side != 0).then_some(short_side),
        })
    }

    /// Stores `rescaling`, its quality and cap brought to what the
    /// settings offer.
    pub fn set_video_rescaling(&mut self, rescaling: VideoRescaling) -> StoreResult<()> {
        self.connection.execute(
            "UPDATE preferences SET video_codec = ?1, video_quality = ?2, \
             video_max_short_side = ?3",
            params![
                rescaling.codec.code(),
                VideoRescaling::valid_quality(rescaling.quality),
                VideoRescaling::valid_short_side(rescaling.max_short_side).unwrap_or(0)
            ],
        )?;
        Ok(())
    }

    /// The videos out of the Trash worth re-encoding under `rescaling`,
    /// largest file first: the module's rule, from one query.
    pub fn heavy_videos(&self, rescaling: VideoRescaling) -> StoreResult<Vec<HeavyVideo>> {
        let mut statement = self.connection.prepare_cached(CANDIDATES_SQL)?;
        let videos = statement
            .query_map(params![MIN_VIDEO_SAVING_BYTES as i64], video_from_row)?
            .filter(|video| !matches!(video, Ok(video) if !heavy(rescaling, video)))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(videos)
    }

    /// `id` as it is now, if it is worth re-encoding under `rescaling`:
    /// the same rule, for one item.
    pub fn heavy_video(
        &self,
        rescaling: VideoRescaling,
        id: MediaItemId,
    ) -> StoreResult<Option<HeavyVideo>> {
        let mut statement = self.connection.prepare_cached(CANDIDATE_SQL)?;
        let mut rows = statement.query_map(
            params![MIN_VIDEO_SAVING_BYTES as i64, id.get()],
            video_from_row,
        )?;
        Ok(rows
            .next()
            .transpose()?
            .filter(|video| heavy(rescaling, video)))
    }
}

#[cfg(test)]
mod tests;
