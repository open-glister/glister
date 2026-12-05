// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! How heavy videos are re-encoded ("Settings → Rescaling → Videos"), and
//! which videos are worth it. The settings say how, never when: nothing is
//! re-encoded unless the user selects videos in Heavy videos and asks.
//!
//! # Settings
//!
//! - The codec: HEVC (the default) or AV1.
//! - The quality: a level from 0 (smallest files) to 9 (best pictures),
//!   each a constant-quality value of the encoder ([`VideoRescaling::hevc_qp`],
//!   [`VideoRescaling::av1_crf`]). The default is HEVC QP 28, the profile the
//!   plan validated (Aug 2026); level 0 is QP 31, which still loses little:
//!   a quantiser 3 steps above the validated one, about 30 % fewer bytes.
//!   AV1 levels were matched to HEVC's on file size and SSIM
//!   (`docs/research/heavy-videos.md`).
//! - The resolution cap: the short side brought down to 720, 1,080, 1,440
//!   or 2,160 pixels, the aspect ratio kept, never up; or kept as it is.
//!   The short side stays the same whether a phone held the camera upright
//!   or not, so portrait and landscape clips are capped alike.
//!
//! # Which videos are heavy
//!
//! The library does not record a video's codec, so the rule goes by
//! density. A video out of the Trash whose size, duration and frame size
//! are known is heavy when the file its settings would make, guessed at
//! [`BITS_PER_PIXEL_SECOND`] for the quality chosen, saves at least
//! [`MIN_VIDEO_SAVING_BYTES`] and ends at no more than [`MAX_VIDEO_RESULT_RATIO`] of
//! the original: the plan's size gate, on a guess. H.264 phone clips (6 to
//! 9 bits per pixel and second) and Motion JPEG are listed; HEVC phone
//! clips (about 5) are not. Each file's own result decides: the gates keep
//! any original the guess flattered.

use std::time::Duration;

/// The codec heavy videos become.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    /// HEVC (H.265). The default: every current phone, computer and
    /// television plays it.
    #[default]
    Hevc,
    /// AV1: smaller at the same quality, slower to make, and older
    /// devices cannot play it.
    Av1,
}

impl VideoCodec {
    /// Its number in the library's preferences.
    pub fn code(self) -> u8 {
        match self {
            Self::Hevc => 0,
            Self::Av1 => 1,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Hevc,
            1 => Self::Av1,
            _ => return None,
        })
    }
}

/// The quality levels: 0 to this.
pub const MAX_VIDEO_QUALITY: u8 = 9;
/// The level of a new library: HEVC QP 28, the plan's validated profile.
pub const DEFAULT_VIDEO_QUALITY: u8 = 3;
/// The short sides the resolution cap offers, in pixels: 720p, 1080p,
/// 1440p and 4K. Keeping the resolution is the default.
pub const VIDEO_SHORT_SIDES: [u32; 4] = [720, 1080, 1440, 2160];

/// HEVC's quantiser for each level, from 0.
const HEVC_QP: [u8; 10] = [31, 30, 29, 28, 27, 26, 25, 24, 23, 22];
/// SVT-AV1's constant rate factor for each level: the size and SSIM of
/// HEVC's at the same level, on the calibration clip.
const AV1_CRF: [u8; 10] = [35, 33, 32, 30, 29, 28, 27, 26, 25, 24];

/// The plan's size gate: a re-encoded video is kept only if it saves at
/// least this many bytes (100 MB)…
pub const MIN_VIDEO_SAVING_BYTES: u64 = 100_000_000;
/// …and ends at no more than this share of the original.
pub const MAX_VIDEO_RESULT_RATIO: f64 = 0.75;

/// The bits a pixel takes each second at HEVC QP 28, to guess a result's
/// size: about 8 Mbit/s at 1080p and 33 at 4K. Each 6 steps of quantiser
/// halve or double it, as measured on the calibration clip (2.03 and
/// 2.08 times). Only Heavy videos' list and the confirmation's estimate
/// use it.
pub const BITS_PER_PIXEL_SECOND: f64 = 4.0;

/// How heavy videos are re-encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoRescaling {
    pub codec: VideoCodec,
    /// 0 to [`MAX_VIDEO_QUALITY`]: higher keeps more.
    pub quality: u8,
    /// The largest short side kept, one of [`VIDEO_SHORT_SIDES`]; `None`
    /// keeps the resolution.
    pub max_short_side: Option<u32>,
}

impl Default for VideoRescaling {
    fn default() -> Self {
        Self {
            codec: VideoCodec::default(),
            quality: DEFAULT_VIDEO_QUALITY,
            max_short_side: None,
        }
    }
}

impl VideoRescaling {
    /// `quality` brought within the levels.
    pub fn valid_quality(quality: u8) -> u8 {
        quality.min(MAX_VIDEO_QUALITY)
    }

    /// `side` if the cap offers it; otherwise no cap.
    pub fn valid_short_side(side: Option<u32>) -> Option<u32> {
        side.filter(|side| VIDEO_SHORT_SIDES.contains(side))
    }

    /// HEVC's constant quantiser at this quality.
    pub fn hevc_qp(&self) -> u8 {
        HEVC_QP[usize::from(Self::valid_quality(self.quality))]
    }

    /// AV1's constant rate factor at this quality.
    pub fn av1_crf(&self) -> u8 {
        AV1_CRF[usize::from(Self::valid_quality(self.quality))]
    }

    /// The frame size a `width × height` video is made: its short side
    /// brought down to the cap, the aspect ratio kept and both sides even
    /// (4:2:0 needs them so); the same when within the cap, never larger.
    pub fn target_size(&self, width: u32, height: u32) -> (u32, u32) {
        let short = width.min(height);
        let Some(cap) = self.max_short_side else {
            return (width, height);
        };
        if short <= cap || short == 0 {
            return (width, height);
        }
        let scale = f64::from(cap) / f64::from(short);
        let even = |side: u32| {
            let scaled = (f64::from(side) * scale / 2.0).round() as u32 * 2;
            scaled.clamp(2, side)
        };
        (even(width), even(height))
    }

    /// A guess of the size a `width × height` video of `duration` is
    /// made, at [`BITS_PER_PIXEL_SECOND`] for this quality: never more
    /// than `file_size`.
    pub fn estimated_size(
        &self,
        file_size: u64,
        width: u32,
        height: u32,
        duration: Duration,
    ) -> u64 {
        let (width, height) = self.target_size(width, height);
        let steps = 28.0 - f64::from(self.hevc_qp());
        let bits = BITS_PER_PIXEL_SECOND
            * 2f64.powf(steps / 6.0)
            * f64::from(width)
            * f64::from(height)
            * duration.as_secs_f64();
        ((bits / 8.0) as u64).min(file_size)
    }

    /// Whether a video of `file_size` bytes, `width × height` pixels and
    /// `duration` is worth re-encoding: the module's rule.
    pub fn is_heavy(&self, file_size: u64, width: u32, height: u32, duration: Duration) -> bool {
        if width == 0 || height == 0 || duration.is_zero() || file_size < MIN_VIDEO_SAVING_BYTES {
            return false;
        }
        let estimate = self.estimated_size(file_size, width, height, duration);
        file_size - estimate >= MIN_VIDEO_SAVING_BYTES
            && estimate as f64 <= file_size as f64 * MAX_VIDEO_RESULT_RATIO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capped(side: Option<u32>) -> VideoRescaling {
        VideoRescaling {
            max_short_side: side,
            ..VideoRescaling::default()
        }
    }

    #[test]
    fn a_new_library_makes_hevc_at_the_validated_quality_and_size() {
        let default = VideoRescaling::default();
        assert_eq!(default.codec, VideoCodec::Hevc);
        assert_eq!(default.hevc_qp(), 28);
        assert_eq!(default.av1_crf(), 30);
        assert_eq!(default.max_short_side, None);
        for codec in [VideoCodec::Hevc, VideoCodec::Av1] {
            assert_eq!(VideoCodec::from_code(codec.code()), Some(codec));
        }
        assert_eq!(VideoCodec::from_code(2), None);
    }

    #[test]
    fn the_levels_run_from_small_files_to_the_best_pictures() {
        let at = |quality| VideoRescaling {
            quality,
            ..VideoRescaling::default()
        };
        assert_eq!((at(0).hevc_qp(), at(9).hevc_qp()), (31, 22));
        assert_eq!((at(0).av1_crf(), at(9).av1_crf()), (35, 24));
        // Out of range: the best.
        assert_eq!(at(200).hevc_qp(), 22);
        for quality in 1..=MAX_VIDEO_QUALITY {
            assert!(at(quality).hevc_qp() < at(quality - 1).hevc_qp());
            assert!(at(quality).av1_crf() < at(quality - 1).av1_crf());
        }
    }

    #[test]
    fn the_cap_brings_the_short_side_down_and_never_upscales() {
        // Landscape and portrait alike, by the short side.
        assert_eq!(capped(Some(720)).target_size(1920, 1080), (1280, 720));
        assert_eq!(capped(Some(720)).target_size(1080, 1920), (720, 1280));
        assert_eq!(capped(Some(1080)).target_size(3840, 2160), (1920, 1080));
        assert_eq!(capped(Some(1440)).target_size(3840, 2160), (2560, 1440));
        // Even sides, the aspect ratio kept: 4:3 at 720p.
        assert_eq!(capped(Some(720)).target_size(1440, 1080), (960, 720));
        assert_eq!(capped(Some(720)).target_size(1000, 1001), (720, 720));
        // Within the cap, or none: as it is, never larger.
        assert_eq!(capped(Some(2160)).target_size(1920, 1080), (1920, 1080));
        assert_eq!(capped(Some(1080)).target_size(640, 480), (640, 480));
        assert_eq!(capped(None).target_size(3840, 2160), (3840, 2160));
        // Only the offered sides.
        assert_eq!(VideoRescaling::valid_short_side(Some(1000)), None);
        assert_eq!(VideoRescaling::valid_short_side(Some(1080)), Some(1080));
    }

    #[test]
    fn heavy_videos_follow_the_size_gate_on_a_guess() {
        let default = VideoRescaling::default();
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
        let mb = 1_000_000;
        // An H.264 phone clip, 1080p at 17 Mbit/s for 2 minutes (255 MB):
        // HEVC at about 8 Mbit/s saves more than 100 MB.
        assert!(default.is_heavy(255 * mb, 1920, 1080, minutes(2)));
        // An HEVC phone clip, 1080p at 10 Mbit/s for 10 minutes: no.
        assert!(!default.is_heavy(750 * mb, 1920, 1080, minutes(10)));
        // A short H.264 clip saves too little.
        assert!(!default.is_heavy(60 * mb, 1920, 1080, Duration::from_secs(28)));
        // Capped at 720p, the same HEVC clip becomes worth it.
        assert!(capped(Some(720)).is_heavy(750 * mb, 1920, 1080, minutes(10)));
        // Unknown facts: never.
        assert!(!default.is_heavy(255 * mb, 0, 1080, minutes(2)));
        assert!(!default.is_heavy(255 * mb, 1920, 1080, Duration::ZERO));
    }

    #[test]
    fn the_estimate_never_exceeds_the_file_and_follows_the_quality() {
        let default = VideoRescaling::default();
        let second = Duration::from_secs(1);
        // 4 bits per pixel and second at QP 28.
        assert_eq!(
            default.estimated_size(u64::MAX, 1920, 1080, second),
            1920 * 1080 / 2
        );
        assert_eq!(default.estimated_size(1_000, 1920, 1080, second), 1_000);
        // Six steps of quantiser double it.
        let best = VideoRescaling {
            quality: 9,
            ..default
        };
        assert_eq!(
            best.estimated_size(u64::MAX, 1920, 1080, second),
            1920 * 1080
        );
    }
}
