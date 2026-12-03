// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Capture times.
//!
//! A camera records the wall-clock time it showed when the picture was
//! taken, and only sometimes the offset of that clock from UTC. Glister keeps
//! exactly that: the wall-clock time, plus the offset when the file proves
//! it. The timeline sorts and groups by wall-clock time, which is what the
//! user remembers ("the photo at 14:15"), whatever zone it was taken in.

/// A wall-clock date and time, without a time zone, to the second.
///
/// Stored as the number of seconds from `1970-01-01 00:00:00` to it on the
/// same wall clock, as if both were UTC: the encoding that SQLite's date
/// functions (`strftime(..., 'unixepoch')`) read back as the same calendar
/// date and time. It is not an instant; [`CaptureTime::instant_unix`] gives
/// one when the offset is known.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LocalDateTime(i64);

impl LocalDateTime {
    pub const fn from_seconds(seconds: i64) -> Self {
        Self(seconds)
    }

    pub const fn seconds(self) -> i64 {
        self.0
    }
}

/// An offset from UTC, in seconds east of Greenwich.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct UtcOffset(i32);

impl UtcOffset {
    /// Real offsets lie within ±14 h; anything outside ±24 h is rejected
    /// as corrupt.
    pub const fn from_seconds(seconds: i32) -> Option<Self> {
        if seconds.unsigned_abs() < 24 * 3600 {
            Some(Self(seconds))
        } else {
            None
        }
    }

    pub const fn seconds(self) -> i32 {
        self.0
    }
}

/// When an item was captured: its wall-clock time, and the clock's UTC
/// offset when the file records it (EXIF `OffsetTimeOriginal`, a video
/// container's UTC creation time paired with a known zone, ...).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CaptureTime {
    pub local: LocalDateTime,
    pub utc_offset: Option<UtcOffset>,
}

impl CaptureTime {
    /// The capture instant in Unix seconds, when the offset is known.
    pub fn instant_unix(&self) -> Option<i64> {
        self.utc_offset
            .map(|offset| self.local.seconds() - i64::from(offset.seconds()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_instant_needs_the_offset() {
        // 2026-11-28 14:15:00 on the wall clock.
        let local = LocalDateTime::from_seconds(1_795_875_300);
        let unknown = CaptureTime {
            local,
            utc_offset: None,
        };
        let paris = CaptureTime {
            local,
            utc_offset: UtcOffset::from_seconds(3600),
        };

        assert_eq!(unknown.instant_unix(), None);
        assert_eq!(paris.instant_unix(), Some(1_795_875_300 - 3600));
    }

    #[test]
    fn offsets_beyond_a_day_are_rejected() {
        assert!(UtcOffset::from_seconds(14 * 3600).is_some());
        assert!(UtcOffset::from_seconds(-24 * 3600).is_none());
    }
}
