// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Media items: the photos and videos the library holds.

use std::{
    path::{Component, Path, PathBuf},
    time::Duration,
};

use crate::{CaptureTime, EventId, LocalDateTime};

/// How long an item stays in the Trash before emptying deletes its file.
pub const TRASH_RETENTION_SECONDS: i64 = 30 * 24 * 3600;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MediaKind {
    Photo,
    Video,
}

/// A path relative to the library root: not empty, and made only of plain
/// names (no root, no `..`), so it can never point outside the root. It is
/// kept normalized, without `.` components or a trailing `/`, so one file
/// has one key: `album/./p.jpg` and `album/p.jpg` are the same path.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RelativePath(PathBuf);

impl RelativePath {
    pub fn new(path: impl Into<PathBuf>) -> Option<Self> {
        let mut normalized = PathBuf::new();
        for component in path.into().components() {
            match component {
                Component::Normal(name) => normalized.push(name),
                Component::CurDir => {}
                Component::RootDir | Component::Prefix(_) | Component::ParentDir => return None,
            }
        }
        (!normalized.as_os_str().is_empty()).then_some(Self(normalized))
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn resolve(&self, library_root: &Path) -> PathBuf {
        library_root.join(&self.0)
    }
}

/// The SHA-256 of a file's bytes: two files with the same hash hold the
/// same content. An import compares it to skip what the library holds.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ContentHash(pub [u8; 32]);

/// Pixel dimensions as stored in the file, before EXIF orientation is
/// applied. Both are at least 1.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PixelSize {
    width: u32,
    height: u32,
}

impl PixelSize {
    pub const fn new(width: u32, height: u32) -> Option<Self> {
        if width > 0 && height > 0 {
            Some(Self { width, height })
        } else {
            None
        }
    }

    pub const fn width(self) -> u32 {
        self.width
    }

    pub const fn height(self) -> u32 {
        self.height
    }

    /// Width over height as the picture is shown, after `orientation`.
    pub fn displayed_aspect_ratio(self, orientation: Orientation) -> f32 {
        let (width, height) = if orientation.swaps_axes() {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        width as f32 / height as f32
    }
}

/// Width over height as shown, after `orientation`; 1 (square) while the
/// size is unknown, so a layout always has a ratio to work with.
pub fn displayed_aspect_ratio(pixel_size: Option<PixelSize>, orientation: Orientation) -> f32 {
    pixel_size.map_or(1.0, |size| size.displayed_aspect_ratio(orientation))
}

/// The EXIF `Orientation` tag: how to turn the stored pixels to show them
/// upright. Discriminants are the EXIF values.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Orientation {
    #[default]
    Normal = 1,
    MirrorHorizontal = 2,
    Rotate180 = 3,
    MirrorVertical = 4,
    /// Mirror horizontally, then rotate 270° clockwise.
    Transpose = 5,
    Rotate90 = 6,
    /// Mirror horizontally, then rotate 90° clockwise.
    Transverse = 7,
    Rotate270 = 8,
}

impl Orientation {
    pub const fn from_exif(value: u16) -> Option<Self> {
        Some(match value {
            1 => Self::Normal,
            2 => Self::MirrorHorizontal,
            3 => Self::Rotate180,
            4 => Self::MirrorVertical,
            5 => Self::Transpose,
            6 => Self::Rotate90,
            7 => Self::Transverse,
            8 => Self::Rotate270,
            _ => return None,
        })
    }

    pub const fn exif(self) -> u16 {
        self as u16
    }

    /// Whether showing the picture upright swaps its width and height.
    pub const fn swaps_axes(self) -> bool {
        matches!(
            self,
            Self::Transpose | Self::Rotate90 | Self::Transverse | Self::Rotate270
        )
    }

    /// The orientation as its parts: whether the picture is mirrored
    /// horizontally first, then how many quarter turns clockwise it takes.
    pub const fn parts(self) -> (bool, u8) {
        match self {
            Self::Normal => (false, 0),
            Self::Rotate90 => (false, 1),
            Self::Rotate180 => (false, 2),
            Self::Rotate270 => (false, 3),
            Self::MirrorHorizontal => (true, 0),
            Self::Transverse => (true, 1),
            Self::MirrorVertical => (true, 2),
            Self::Transpose => (true, 3),
        }
    }

    const fn from_parts(mirrored: bool, quarter_turns: u8) -> Self {
        match (mirrored, quarter_turns % 4) {
            (false, 0) => Self::Normal,
            (false, 1) => Self::Rotate90,
            (false, 2) => Self::Rotate180,
            (false, _) => Self::Rotate270,
            (true, 0) => Self::MirrorHorizontal,
            (true, 1) => Self::Transverse,
            (true, 2) => Self::MirrorVertical,
            (true, _) => Self::Transpose,
        }
    }

    /// The orientation that does this one, then `next`.
    #[must_use]
    pub const fn then(self, next: Self) -> Self {
        let ((mirrored, turns), (next_mirrored, next_turns)) = (self.parts(), next.parts());
        // A mirror after a turn is the opposite turn after the mirror.
        let turns = if next_mirrored { 4 - turns } else { turns };
        Self::from_parts(mirrored != next_mirrored, turns + next_turns)
    }

    /// The orientation that undoes this one.
    #[must_use]
    pub const fn inverse(self) -> Self {
        let (mirrored, turns) = self.parts();
        Self::from_parts(mirrored, if mirrored { turns } else { 4 - turns })
    }

    /// The orientation that shows the picture as this one does, then
    /// turned a quarter turn `turn`'s way. Four turns one way come back to
    /// it; a mirrored picture stays mirrored.
    pub const fn turned(self, turn: QuarterTurn) -> Self {
        match turn {
            QuarterTurn::Clockwise => match self {
                Self::Normal => Self::Rotate90,
                Self::Rotate90 => Self::Rotate180,
                Self::Rotate180 => Self::Rotate270,
                Self::Rotate270 => Self::Normal,
                Self::MirrorHorizontal => Self::Transverse,
                Self::Transverse => Self::MirrorVertical,
                Self::MirrorVertical => Self::Transpose,
                Self::Transpose => Self::MirrorHorizontal,
            },
            QuarterTurn::CounterClockwise => match self {
                Self::Normal => Self::Rotate270,
                Self::Rotate270 => Self::Rotate180,
                Self::Rotate180 => Self::Rotate90,
                Self::Rotate90 => Self::Normal,
                Self::MirrorHorizontal => Self::Transpose,
                Self::Transpose => Self::MirrorVertical,
                Self::MirrorVertical => Self::Transverse,
                Self::Transverse => Self::MirrorHorizontal,
            },
        }
    }
}

/// Which way a picture turns by 90°.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum QuarterTurn {
    /// To the right.
    Clockwise,
    /// To the left.
    CounterClockwise,
}

/// A WGS 84 position in decimal degrees. Both are finite
/// ([`GeoPoint::new`]), so a position always equals itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeoPoint {
    pub latitude: f64,
    pub longitude: f64,
}

impl Eq for GeoPoint {}

impl std::hash::Hash for GeoPoint {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // Adding zero makes -0.0 hash as the 0.0 it equals.
        (self.latitude + 0.0).to_bits().hash(state);
        (self.longitude + 0.0).to_bits().hash(state);
    }
}

impl GeoPoint {
    /// `None` unless both values are finite and within range.
    pub fn new(latitude: f64, longitude: f64) -> Option<Self> {
        ((-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude)).then_some(
            Self {
                latitude,
                longitude,
            },
        )
    }
}

/// Capture modes the file proves, shown as badges on the hover card.
///
/// The bits are stored in the library database: never renumber one, and
/// give a new mode the next free bit.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct CaptureModes(u32);

impl CaptureModes {
    pub const ULTRA_HDR: Self = Self(1 << 0);
    pub const MOTION_PHOTO: Self = Self(1 << 1);
    pub const NIGHT: Self = Self(1 << 2);
    pub const PORTRAIT: Self = Self(1 << 3);
    pub const PANORAMA: Self = Self(1 << 4);
    pub const SCREENSHOT: Self = Self(1 << 5);

    pub const fn empty() -> Self {
        Self(0)
    }

    /// Keeps every bit, including ones a newer build defined.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, modes: Self) -> bool {
        self.0 & modes.0 == modes.0
    }

    pub const fn union(self, modes: Self) -> Self {
        Self(self.0 | modes.0)
    }
}

/// What the camera recorded about the shot, for the hover card and the
/// inspector. Every field is optional: a fact is stored only when the file
/// records it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CaptureFacts {
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens: Option<String>,
    pub f_number: Option<f32>,
    pub exposure_time_seconds: Option<f64>,
    pub iso: Option<u32>,
    pub focal_length_mm: Option<f32>,
    pub focal_length_35mm: Option<u32>,
    pub location: Option<GeoPoint>,
    pub modes: CaptureModes,
}

/// A photo or video file the library owns, with everything Glister knows
/// about it. Its id is the key it is stored under, not part of the value.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaItem {
    pub kind: MediaKind,
    pub path: RelativePath,
    pub file_size: u64,
    /// The file's MIME type, such as `image/jpeg` or `video/mp4`.
    pub mime_type: String,
    pub captured: Option<CaptureTime>,
    /// When the item entered the library, in Unix seconds.
    pub imported_at_unix: i64,
    /// The import that brought the item in, named by the Unix second it
    /// started: items imported together share it.
    pub import_batch: i64,
    pub pixel_size: Option<PixelSize>,
    pub orientation: Orientation,
    pub video_duration: Option<Duration>,
    pub favourite: bool,
    /// Hidden, as screenshots and receipts are: off the timeline and the
    /// views made from it, still found by search, in its albums and tags,
    /// and in Hidden. Like favourites, it stays in the database.
    pub hidden: bool,
    /// When the item was moved to the Trash, in Unix seconds. Emptying the
    /// Trash, by hand or [`TRASH_RETENTION_SECONDS`] later, deletes the file.
    pub trashed_at_unix: Option<i64>,
    pub title: Option<String>,
    pub comment: Option<String>,
    /// The one event the item belongs to, if any.
    pub event: Option<EventId>,
    pub facts: CaptureFacts,
}

impl MediaItem {
    /// See [`displayed_aspect_ratio`].
    pub fn displayed_aspect_ratio(&self) -> f32 {
        displayed_aspect_ratio(self.pixel_size, self.orientation)
    }

    /// Where the item sits in the timeline: its capture time, or, for an
    /// item without one, its import time read as a wall-clock time in UTC.
    /// The library store's timeline index uses the same rule.
    pub fn timeline_time(&self) -> LocalDateTime {
        self.captured.map_or(
            LocalDateTime::from_seconds(self.imported_at_unix),
            |captured| captured.local,
        )
    }

    /// Whether emptying the Trash automatically, at `now_unix`, deletes it.
    pub fn trash_has_expired(&self, now_unix: i64) -> bool {
        self.trashed_at_unix
            .is_some_and(|trashed_at| now_unix - trashed_at >= TRASH_RETENTION_SECONDS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo() -> MediaItem {
        MediaItem {
            kind: MediaKind::Photo,
            path: RelativePath::new("2026/11/28/PXL_1.jpg").expect("path"),
            file_size: 3_400_000,
            mime_type: "image/jpeg".to_owned(),
            captured: None,
            imported_at_unix: 1_800_000_000,
            import_batch: 1_800_000_000,
            pixel_size: PixelSize::new(4080, 3072),
            orientation: Orientation::Normal,
            video_duration: None,
            favourite: false,
            hidden: false,
            trashed_at_unix: None,
            title: None,
            comment: None,
            event: None,
            facts: CaptureFacts::default(),
        }
    }

    #[test]
    fn relative_paths_stay_under_the_root() {
        assert!(RelativePath::new("2026/11/a.jpg").is_some());
        assert!(RelativePath::new("").is_none());
        assert!(RelativePath::new("/2026/a.jpg").is_none());
        assert!(RelativePath::new("2026/../../a.jpg").is_none());
        assert!(RelativePath::new(".").is_none());
    }

    #[test]
    fn relative_paths_are_normalized() {
        let plain = RelativePath::new("album/p.jpg").expect("plain");

        assert_eq!(RelativePath::new("album/./p.jpg"), Some(plain.clone()));
        assert_eq!(RelativePath::new("./album/p.jpg/"), Some(plain.clone()));
        assert_eq!(plain.as_path(), Path::new("album/p.jpg"));
    }

    #[test]
    fn rotation_swaps_the_displayed_aspect_ratio() {
        let mut item = photo();
        assert_eq!(item.displayed_aspect_ratio(), 4080.0 / 3072.0);

        item.orientation = Orientation::Rotate90;
        assert_eq!(item.displayed_aspect_ratio(), 3072.0 / 4080.0);

        item.pixel_size = None;
        assert_eq!(item.displayed_aspect_ratio(), 1.0);
    }

    #[test]
    fn orientation_round_trips_exif_values() {
        for value in 1..=8 {
            let orientation = Orientation::from_exif(value).expect("valid");
            assert_eq!(orientation.exif(), value);
        }
        assert_eq!(Orientation::from_exif(0), None);
        assert_eq!(Orientation::from_exif(9), None);
    }

    #[test]
    fn quarter_turns_compose_as_the_exif_orientations_do() {
        // Each orientation as the 2 × 2 matrix that takes a stored
        // pixel's offset from the centre (x right, y down) to where it
        // shows, written from the EXIF definitions.
        let matrix = |orientation| match orientation {
            Orientation::Normal => [1, 0, 0, 1],
            Orientation::MirrorHorizontal => [-1, 0, 0, 1],
            Orientation::Rotate180 => [-1, 0, 0, -1],
            Orientation::MirrorVertical => [1, 0, 0, -1],
            Orientation::Transpose => [0, 1, 1, 0],
            Orientation::Rotate90 => [0, -1, 1, 0],
            Orientation::Transverse => [0, -1, -1, 0],
            Orientation::Rotate270 => [0, 1, -1, 0],
        };
        let product = |a: [i32; 4], b: [i32; 4]| {
            [
                a[0] * b[0] + a[1] * b[2],
                a[0] * b[1] + a[1] * b[3],
                a[2] * b[0] + a[3] * b[2],
                a[2] * b[1] + a[3] * b[3],
            ]
        };
        for orientation in (1..=8).filter_map(Orientation::from_exif) {
            let right = orientation.turned(QuarterTurn::Clockwise);
            let left = orientation.turned(QuarterTurn::CounterClockwise);
            assert_eq!(
                matrix(right),
                product(matrix(Orientation::Rotate90), matrix(orientation)),
                "{orientation:?} turned right"
            );
            assert_eq!(
                matrix(left),
                product(matrix(Orientation::Rotate270), matrix(orientation)),
                "{orientation:?} turned left"
            );
            assert_eq!(right.turned(QuarterTurn::CounterClockwise), orientation);
            assert_eq!(right, orientation.then(Orientation::Rotate90));
            assert_eq!(orientation.then(orientation.inverse()), Orientation::Normal);
            assert_eq!(orientation.inverse().then(orientation), Orientation::Normal);
            for next in (1..=8).filter_map(Orientation::from_exif) {
                assert_eq!(
                    matrix(orientation.then(next)),
                    product(matrix(next), matrix(orientation)),
                    "{orientation:?} then {next:?}"
                );
            }
            assert_eq!(right.swaps_axes(), !orientation.swaps_axes());
        }
    }

    #[test]
    fn items_without_a_capture_time_sit_at_their_import_time() {
        let mut item = photo();
        assert_eq!(item.timeline_time().seconds(), 1_800_000_000);

        item.captured = Some(CaptureTime {
            local: LocalDateTime::from_seconds(1_700_000_000),
            utc_offset: None,
        });
        assert_eq!(item.timeline_time().seconds(), 1_700_000_000);
    }

    #[test]
    fn the_trash_keeps_items_thirty_days() {
        let mut item = photo();
        assert!(!item.trash_has_expired(i64::MAX));

        item.trashed_at_unix = Some(1_000);
        assert!(!item.trash_has_expired(1_000 + TRASH_RETENTION_SECONDS - 1));
        assert!(item.trash_has_expired(1_000 + TRASH_RETENTION_SECONDS));
    }

    #[test]
    fn capture_modes_combine() {
        let modes = CaptureModes::ULTRA_HDR.union(CaptureModes::MOTION_PHOTO);

        assert!(modes.contains(CaptureModes::ULTRA_HDR));
        assert!(!modes.contains(CaptureModes::NIGHT));
        assert_eq!(CaptureModes::from_bits(modes.bits()), modes);
        assert!(CaptureModes::empty().is_empty());
    }

    #[test]
    fn geo_points_are_range_checked() {
        assert!(GeoPoint::new(48.85, 2.35).is_some());
        assert!(GeoPoint::new(91.0, 0.0).is_none());
        assert!(GeoPoint::new(f64::NAN, 0.0).is_none());
    }
}
