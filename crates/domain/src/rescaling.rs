// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! How heavy pictures are shrunk ("Settings → Rescaling → Photos"), and
//! which pictures are worth it. The settings say how, never when: nothing
//! is shrunk unless the user selects pictures in Heavy pictures and asks.
//!
//! # Which pictures are heavy
//!
//! A photo out of the Trash whose file is at least [`MIN_HEAVY_BYTES`] and
//! whose size is known is heavy when:
//!
//! - it is a TIFF or a BMP stored at one byte per pixel or more
//!   (`file_size >= width × height`): uncompressed or barely compressed,
//!   which JPEG XL lossless makes 15 to 60 % of its size
//!   (`docs/research/heavy-pictures.md`, §1.2); in every mode;
//! - or, in the two downscaling modes, it is a TIFF, a BMP or a JPEG whose
//!   long edge exceeds the setting.
//!
//! A JPEG within the setting is never listed: re-encoding it again would
//! only lose quality. The store's query (`heavy_pictures`) states the same
//! rule in SQL; [`PhotoRescaling::is_heavy`] is its reference.

/// What heavy pictures become.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PhotoEncoding {
    /// JPEG, downscaled to the long edge.
    Jpeg,
    /// Lossy JPEG XL, downscaled to the long edge.
    JpegXl,
    /// JPEG XL lossless, at full size: every pixel kept. The default: it
    /// is the only mode that loses nothing.
    #[default]
    JpegXlLossless,
}

impl PhotoEncoding {
    /// Its number in the library's preferences.
    pub fn code(self) -> u8 {
        match self {
            Self::Jpeg => 0,
            Self::JpegXl => 1,
            Self::JpegXlLossless => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Jpeg,
            1 => Self::JpegXl,
            2 => Self::JpegXlLossless,
            _ => return None,
        })
    }

    /// Whether it downscales to the long edge.
    pub fn downscales(self) -> bool {
        !matches!(self, Self::JpegXlLossless)
    }

    /// The extension of the files it makes.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::JpegXl | Self::JpegXlLossless => "jxl",
        }
    }
}

/// The smallest long edge the setting offers, in pixels.
pub const MIN_LONG_EDGE: u32 = 2048;
/// The largest.
pub const MAX_LONG_EDGE: u32 = 8192;
/// Its steps.
pub const LONG_EDGE_STEP: u32 = 256;
/// The long edge of a new library: a 10 × 15 cm print scanned at 600 dpi
/// (3,543 × 2,362) stays whole, a 50-megapixel photo comes down to about
/// 11 megapixels.
pub const DEFAULT_LONG_EDGE: u32 = 4096;

/// The lowest quality the setting offers, on JPEG's scale.
pub const MIN_PHOTO_QUALITY: u8 = 70;
/// The highest: above it files grow fast for nothing the eye sees, and
/// JPEG XL's 100 is lossless, which is a mode of its own.
pub const MAX_PHOTO_QUALITY: u8 = 99;
/// The quality of a new library: what cameras and scanners save at, and
/// what libjxl calls visually lossless.
pub const DEFAULT_PHOTO_QUALITY: u8 = 90;

/// Below this, a file is not worth listing: a few bytes saved, and one
/// more file other programs see change.
pub const MIN_HEAVY_BYTES: u64 = 1 << 20;

/// How heavy pictures are shrunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PhotoRescaling {
    pub encoding: PhotoEncoding,
    /// The long edge the downscaling modes fit pictures to, in pixels:
    /// [`MIN_LONG_EDGE`] to [`MAX_LONG_EDGE`] in steps of
    /// [`LONG_EDGE_STEP`].
    pub long_edge: u32,
    /// The quality the two lossy modes encode at, on JPEG's scale, which
    /// JPEG XL takes too: [`MIN_PHOTO_QUALITY`] to [`MAX_PHOTO_QUALITY`].
    pub quality: u8,
}

impl Default for PhotoRescaling {
    fn default() -> Self {
        Self {
            encoding: PhotoEncoding::default(),
            long_edge: DEFAULT_LONG_EDGE,
            quality: DEFAULT_PHOTO_QUALITY,
        }
    }
}

/// The picture formats heavy pictures come in, by MIME type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeavyFormat {
    Tiff,
    Bmp,
    Jpeg,
}

impl HeavyFormat {
    pub fn of_mime(mime_type: &str) -> Option<Self> {
        Some(match mime_type {
            "image/tiff" => Self::Tiff,
            "image/bmp" => Self::Bmp,
            "image/jpeg" => Self::Jpeg,
            _ => return None,
        })
    }
}

impl PhotoRescaling {
    /// `long_edge` brought to the nearest step the setting offers.
    pub fn valid_long_edge(long_edge: u32) -> u32 {
        let clamped = long_edge.clamp(MIN_LONG_EDGE, MAX_LONG_EDGE);
        let steps = (clamped - MIN_LONG_EDGE + LONG_EDGE_STEP / 2) / LONG_EDGE_STEP;
        MIN_LONG_EDGE + steps * LONG_EDGE_STEP
    }

    /// `quality` brought within what the setting offers.
    pub fn valid_quality(quality: u8) -> u8 {
        quality.clamp(MIN_PHOTO_QUALITY, MAX_PHOTO_QUALITY)
    }

    /// The size a `width × height` picture is made: fitted to the long
    /// edge in the downscaling modes, never upscaled; the same otherwise.
    pub fn target_size(&self, width: u32, height: u32) -> (u32, u32) {
        let long = width.max(height).max(1);
        if !self.encoding.downscales() || long <= self.long_edge {
            return (width, height);
        }
        let scale = f64::from(self.long_edge) / f64::from(long);
        let side = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
        (side(width), side(height))
    }

    /// Whether a photo of `mime_type`, `file_size` bytes and
    /// `width × height` pixels is worth shrinking: the module's rule.
    pub fn is_heavy(&self, mime_type: &str, file_size: u64, width: u32, height: u32) -> bool {
        let Some(format) = HeavyFormat::of_mime(mime_type) else {
            return false;
        };
        if file_size < MIN_HEAVY_BYTES || width == 0 || height == 0 {
            return false;
        }
        let dense = file_size >= u64::from(width) * u64::from(height);
        let too_large = self.encoding.downscales() && width.max(height) > self.long_edge;
        match format {
            HeavyFormat::Tiff | HeavyFormat::Bmp => dense || too_large,
            HeavyFormat::Jpeg => too_large,
        }
    }

    /// A rough guess of the size a heavy picture is made, for the saving
    /// the confirmation shows: never more than it is. JPEG XL lossless
    /// keeps 60 % (the worst real scan measured, 58.7 %); JPEG and JPEG XL
    /// take about 0.5 and 0.3 bytes per pixel of the picture made
    /// (measured 0.21 to 0.44 on print scans at quality 90 to 95; the
    /// guess does not follow the quality chosen). The real figure comes
    /// from each file.
    pub fn estimated_size(&self, file_size: u64, width: u32, height: u32) -> u64 {
        let (width, height) = self.target_size(width, height);
        let pixels = u64::from(width) * u64::from(height);
        let estimate = match self.encoding {
            PhotoEncoding::JpegXlLossless => file_size / 5 * 3,
            PhotoEncoding::Jpeg => pixels / 2,
            PhotoEncoding::JpegXl => pixels * 3 / 10,
        };
        estimate.min(file_size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rescaling(encoding: PhotoEncoding, long_edge: u32) -> PhotoRescaling {
        PhotoRescaling {
            encoding,
            long_edge,
            ..PhotoRescaling::default()
        }
    }

    #[test]
    fn a_new_library_keeps_every_pixel() {
        let default = PhotoRescaling::default();
        assert_eq!(default.encoding, PhotoEncoding::JpegXlLossless);
        assert_eq!(default.long_edge, 4096);
        for encoding in [
            PhotoEncoding::Jpeg,
            PhotoEncoding::JpegXl,
            PhotoEncoding::JpegXlLossless,
        ] {
            assert_eq!(PhotoEncoding::from_code(encoding.code()), Some(encoding));
        }
        assert_eq!(PhotoEncoding::from_code(3), None);
    }

    #[test]
    fn never_upscales() {
        let jpeg = rescaling(PhotoEncoding::Jpeg, 4096);
        assert_eq!(jpeg.target_size(8000, 6000), (4096, 3072));
        assert_eq!(jpeg.target_size(3000, 6000), (2048, 4096));
        assert_eq!(jpeg.target_size(4096, 100), (4096, 100));
        assert_eq!(jpeg.target_size(1000, 800), (1000, 800));
        let lossless = rescaling(PhotoEncoding::JpegXlLossless, 2048);
        assert_eq!(lossless.target_size(8000, 6000), (8000, 6000));
    }

    #[test]
    fn the_long_edge_takes_the_settings_steps() {
        assert_eq!(PhotoRescaling::valid_long_edge(0), 2048);
        assert_eq!(PhotoRescaling::valid_long_edge(100_000), 8192);
        assert_eq!(PhotoRescaling::valid_long_edge(4096), 4096);
        assert_eq!(PhotoRescaling::valid_long_edge(4200), 4096);
        assert_eq!(PhotoRescaling::valid_long_edge(4300), 4352);
    }

    #[test]
    fn heavy_pictures_follow_the_rule() {
        let lossless = rescaling(PhotoEncoding::JpegXlLossless, 4096);
        let jpeg = rescaling(PhotoEncoding::Jpeg, 4096);
        let mib = 1 << 20;
        // An uncompressed scan: heavy in every mode.
        for mode in [lossless, jpeg] {
            assert!(mode.is_heavy("image/tiff", 3 * 3000 * 2000, 3000, 2000));
            assert!(mode.is_heavy("image/bmp", 3 * 3000 * 2000, 3000, 2000));
        }
        // Compressed below a byte per pixel and within the long edge: not.
        for mode in [lossless, jpeg] {
            assert!(!mode.is_heavy("image/tiff", 3000 * 2000 / 2, 3000, 2000));
        }
        // Larger than the long edge: heavy only when downscaling, JPEGs too.
        assert!(jpeg.is_heavy("image/tiff", 8000 * 6000 / 2, 8000, 6000));
        assert!(jpeg.is_heavy("image/jpeg", 12 * mib, 8000, 6000));
        assert!(!lossless.is_heavy("image/tiff", 8000 * 6000 / 2, 8000, 6000));
        assert!(!lossless.is_heavy("image/jpeg", 12 * mib, 8000, 6000));
        // A JPEG within the long edge, small files, other formats: never.
        assert!(!jpeg.is_heavy("image/jpeg", 12 * mib, 4000, 3000));
        assert!(!jpeg.is_heavy("image/bmp", mib - 1, 1000, 100));
        assert!(!jpeg.is_heavy("image/png", 100 * mib, 9000, 9000));
    }

    #[test]
    fn the_estimate_never_exceeds_the_file() {
        let lossless = rescaling(PhotoEncoding::JpegXlLossless, 4096);
        assert_eq!(lossless.estimated_size(100, 10, 10), 60);
        let jpeg = rescaling(PhotoEncoding::Jpeg, 4096);
        assert_eq!(jpeg.estimated_size(1_000, 8000, 6000), 1_000);
        assert_eq!(
            jpeg.estimated_size(100_000_000, 8000, 6000),
            4096 * 3072 / 2
        );
        let jxl = rescaling(PhotoEncoding::JpegXl, 2048);
        assert_eq!(
            jxl.estimated_size(100_000_000, 8000, 6000),
            2048 * 1536 * 3 / 10
        );
    }
}
