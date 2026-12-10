// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Heavy pictures shrunk: one TIFF, BMP or JPEG made a smaller JPEG or
//! JPEG XL in a working folder, and proven as good as the settings promise
//! before anyone replaces the original with it. Nothing here touches the
//! original: [`shrink`] only reads it.
//!
//! # Steps
//!
//! 1. **Allowlist** (`inspect`): the file's own structure, read here, must
//!    hold one picture Glister can carry over whole: else it is refused.
//!    glycin silently decodes the first page of a multi-page TIFF and
//!    converts CMYK to RGB, so a pixel comparison alone would approve a
//!    file that lost data (`docs/research/heavy-pictures.md`, §2.1).
//!    - TIFF: one page (no `SubIFDs`, and no second directory but a
//!      reduced copy of the first, which is left behind), greyscale or
//!      RGB, 1 or 3 samples of 8 or 16 bits, unsigned, chunky, no alpha,
//!      no colour map, uncompressed, LZW, Deflate or PackBits; no maker
//!      note. Photoshop's layers are left behind (the flattened picture is
//!      kept). An IPTC block and Photoshop's resources go along in the
//!      rebuilt EXIF. Every other tag must be one
//!      the rebuilt EXIF carries (`TIFF_DESCRIPTIVE`, and EXIF, GPS and
//!      interoperability tags kamadak-exif knows) or a structural one the
//!      new file states itself.
//!    - JPEG: 8-bit, greyscale or YCbCr/RGB, baseline, extended or
//!      progressive; no comment. Other APP segments (extended XMP, IPTC,
//!      makers') are copied as they are into a JPEG and refuse a JPEG XL.
//!      Pictures appended after the image, and their MPF index, are left
//!      behind; a Motion Photo video is refused. A
//!      JFIF physical density goes to a JPEG, and refuses a JPEG XL, which
//!      has no field for it.
//!    - BMP: no embedded, linked or calibrated colour space.
//! 2. **Decode** in a glycin sandbox, as stored (no orientation, no colour
//!    conversion): 8 or 16-bit greyscale or RGB only, which refuses alpha
//!    and floating point.
//! 3. **Resample** to the long edge with Lanczos 3 at the stored depth, in
//!    the downscaling modes, never up.
//! 4. **Encode**: JPEG at the first of [`JPEG_QUALITIES`], 4:4:4 (16-bit
//!    samples rounded to 8), or JPEG XL through `cjxl` at the first of
//!    [`JPEG_XL_DISTANCES`] or 0 (lossless), effort [`JPEG_XL_EFFORT`].
//!    The ICC profile, EXIF and XMP go along unchanged, but for the EXIF's
//!    pixel dimensions and resolution, which follow a downscale. `cjxl`
//!    takes the codestream orientation from that EXIF.
//! 5. **Gates**, cheapest first; any failure keeps the original:
//!    - the result is at most [`MAX_RESULT_RATIO`] of the original;
//!    - the EXIF, XMP and (JPEG) ICC read back from the result are the
//!      bytes given;
//!    - lossless: the result decodes to the very same pixels, format,
//!      size, orientation and ICC profile as the original. A picture
//!      stored turned decodes upright from JPEG XL, whose decoders apply
//!      the codestream orientation: its pixels are then compared with
//!      the original's turned the same way;
//!    - lossy: its lowest SSIMULACRA 2 score over tiles of [`TILE`]
//!      pixels, against the original decoded and resampled the way an
//!      exported copy is (oriented, sRGB, Lanczos 3), is at least
//!      [`MIN_SCORE_JPEG`] or [`MIN_SCORE_JPEG_XL`]. Both sides are
//!      colour-managed to sRGB by glycin, so a lossy JPEG XL's colours
//!      are checked through this score only. A picture that scores
//!      lower is encoded again at the next, finer setting, and gated
//!      again: the settings promise a quality, and a picture harder to
//!      encode (a grainy scan at full size) takes more bytes to keep it.
//!
//! # Thresholds
//!
//! SSIMULACRA 2 runs from 100 (identical) down; its authors place 90 at
//! "visually lossless in a flicker test at 1:1" (typical of `cjxl -d
//! 0.5`), 80 at "very high quality" and 70 at "high quality". The
//! settings aim at 90 (JPEG XL distance 0.5) and about 85 (JPEG quality
//! 90, 4:4:4); the gates sit 5 points below, so a picture passes when its
//! worst tile is still very high quality. A grainy scan the encoder
//! smooths at its first setting scores a little lower on every tile: it
//! is made again at the finer ones, and kept as it is only if none
//! passes or the last saves too little. The minimum is per tile, not over the whole
//! picture, so damage to one area is not averaged away; the tiles also
//! bound the gate's memory on large pictures.

use std::io::{BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fast_image_resize as resize;
use glycin::{Loader, MainContextSelector, MemoryFormat, MemoryFormatSelection};
use jpeg_encoder::{ColorType, Encoder, PixelDensity, PixelDensityUnit, SamplingFactor};
use tempfile::{NamedTempFile, TempPath};

use crate::metadata::container::scan_jxl;
use crate::thumbnail::{Fit, Thumbnail, ThumbnailError, decode_in_sandbox, fit_long_edge};

mod inspect;

use inspect::{Carried, Format};

/// The JPEG qualities heavy pictures are made at: the first, then each
/// next one only for a picture the one before left under the gate.
pub const JPEG_QUALITIES: [u8; 3] = [90, 94, 97];
/// The JPEG XL distances of the lossy mode, likewise: the first is
/// "visually lossless" on most pictures.
pub const JPEG_XL_DISTANCES: [&str; 3] = ["0.5", "0.35", "0.25"];
/// `cjxl`'s effort, its default: 8 and 9 save 1 to 2 % more for 2 to 10
/// times the time (`docs/research/heavy-pictures.md`, §1.3).
pub const JPEG_XL_EFFORT: &str = "7";
/// The largest result kept, as a share of the original: at least 10 %
/// saved.
pub const MAX_RESULT_RATIO: f64 = 0.9;
/// The lowest SSIMULACRA 2 tile score a JPEG may have.
pub const MIN_SCORE_JPEG: f64 = 80.0;
/// The lowest SSIMULACRA 2 tile score a lossy JPEG XL may have.
pub const MIN_SCORE_JPEG_XL: f64 = 85.0;
/// The side of the tiles the perceptual gate scores, in pixels.
pub const TILE: u32 = 1024;
/// The start of every temporary file's name in the working folder: what
/// a crash left there can be told and removed.
pub const TEMPORARY_PREFIX: &str = ".glister-shrink-";
/// How often a running `cjxl` is checked for a cancel.
const POLL: Duration = Duration::from_millis(50);

/// What a heavy picture becomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// JPEG, downscaled to the long edge.
    Jpeg,
    /// Lossy JPEG XL, downscaled to the long edge.
    JpegXl,
    /// Lossless JPEG XL at full size.
    JpegXlLossless,
}

impl Encoding {
    fn downscales(self) -> bool {
        !matches!(self, Self::JpegXlLossless)
    }

    /// The extension of the files it makes.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::JpegXl | Self::JpegXlLossless => "jxl",
        }
    }

    fn min_score(self) -> Option<f64> {
        match self {
            Self::Jpeg => Some(MIN_SCORE_JPEG),
            Self::JpegXl => Some(MIN_SCORE_JPEG_XL),
            Self::JpegXlLossless => None,
        }
    }
}

/// One picture to shrink.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// The original: only read.
    pub source: &'a Path,
    pub encoding: Encoding,
    /// The long edge the downscaling modes fit to, in pixels.
    pub long_edge: u32,
    /// Where the temporary files go: the result, and `cjxl`'s inputs.
    pub work_dir: &'a Path,
    /// Set to stop: checked between steps and while `cjxl` runs.
    pub cancel: &'a AtomicBool,
    /// The threads `cjxl` may use.
    pub threads: usize,
}

/// A result that passed every gate, in the working folder; removed when
/// dropped.
#[derive(Debug)]
pub struct Shrunk {
    /// Its name ends with [`Encoding::extension`].
    pub file: TempPath,
    pub size: u64,
    pub original_size: u64,
    pub width: u32,
    pub height: u32,
    /// The lossy gate's lowest tile score; `None` when lossless.
    pub score: Option<f64>,
}

/// Why the original was kept as it is.
#[derive(Clone, Debug, PartialEq)]
pub enum Kept {
    /// It holds something the result could not carry.
    Refused(String),
    /// Decoding, encoding or a quality gate failed.
    Failed(String),
    /// The result saved less than 10 %.
    TooSmall {
        original: u64,
        result: u64,
    },
    Cancelled,
}

impl std::fmt::Display for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(why) => write!(f, "refused: {why}"),
            Self::Failed(why) => write!(f, "failed: {why}"),
            Self::TooSmall { original, result } => write!(
                f,
                "kept: it would save only {:.0} %",
                100.0 * (1.0 - *result as f64 / (*original).max(1) as f64)
            ),
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}

fn failed(what: &str, error: impl std::fmt::Display) -> Kept {
    Kept::Failed(format!("{what}: {error}"))
}

/// Shrinks `request.source` as the module says.
pub fn shrink(request: &Request) -> Result<Shrunk, Kept> {
    let bytes = std::fs::read(request.source).map_err(|error| failed("cannot read it", error))?;
    let original_size = bytes.len() as u64;
    let format =
        Format::of(&bytes).ok_or_else(|| Kept::Refused("not a TIFF, BMP or JPEG".into()))?;
    if format == Format::Jpeg && !request.encoding.downscales() {
        return Err(Kept::Refused(
            "a JPEG is only shrunk by downscaling it".into(),
        ));
    }
    let carried = inspect::inspect(&bytes, format, request.encoding)?;
    drop(bytes);
    checkpoint(request)?;

    // Each setting in turn, until one passes the gate. The pixels are
    // decoded for each and let go before its gate, which holds two
    // pictures of its own.
    let mut setting = 0;
    let (file, size, (width, height), score) = loop {
        let (stored, _) = decode_native(request.source)?;
        let (width, height) = if request.encoding.downscales() {
            fit_long_edge(stored.width, stored.height, request.long_edge)
        } else {
            (stored.width, stored.height)
        };
        let stored_size = (stored.width, stored.height);
        let image = stored.resampled(width, height);
        let exif = carried.exif_for(stored_size, (width, height))?;
        checkpoint(request)?;
        let file = match request.encoding {
            Encoding::Jpeg => encode_jpeg(
                request,
                &image,
                &carried,
                exif.as_deref(),
                stored_size.0,
                JPEG_QUALITIES[setting],
            )?,
            Encoding::JpegXl => encode_jpeg_xl(
                request,
                &image,
                &carried,
                exif.as_deref(),
                JPEG_XL_DISTANCES[setting],
            )?,
            Encoding::JpegXlLossless => {
                encode_jpeg_xl(request, &image, &carried, exif.as_deref(), "0")?
            }
        };
        drop(image);
        let size = std::fs::metadata(&file)
            .map_err(|error| failed("cannot read the result", error))?
            .len();
        // A finer setting would only make it larger.
        if size as f64 > original_size as f64 * MAX_RESULT_RATIO {
            return Err(Kept::TooSmall {
                original: original_size,
                result: size,
            });
        }
        check_metadata(&file, request.encoding, &carried, exif.as_deref())?;
        checkpoint(request)?;
        let Some(minimum) = request.encoding.min_score() else {
            check_lossless(request.source, &file)?;
            checkpoint(request)?;
            break (file, size, (width, height), None);
        };
        let score = perceptual_score(request, &file)?;
        checkpoint(request)?;
        if score >= minimum {
            break (file, size, (width, height), Some(score));
        }
        setting += 1;
        if setting == JPEG_QUALITIES.len().min(JPEG_XL_DISTANCES.len()) {
            return Err(Kept::Failed(format!(
                "it would lose too much: SSIMULACRA 2 {score:.1}, below {minimum:.0}"
            )));
        }
    };
    Ok(Shrunk {
        file,
        size,
        original_size,
        width,
        height,
        score,
    })
}

fn checkpoint(request: &Request) -> Result<(), Kept> {
    if request.cancel.load(Ordering::Relaxed) {
        Err(Kept::Cancelled)
    } else {
        Ok(())
    }
}

/// Samples as stored: 8 or 16 bits, native byte order for 16.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Samples {
    Eight(Vec<u8>),
    Sixteen(Vec<u16>),
}

/// A picture's stored pixels, rows packed.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Native {
    width: u32,
    height: u32,
    /// 1 (grey) or 3 (RGB).
    channels: u8,
    samples: Samples,
}

/// The ICC profile a decode reports, and the orientation it states
/// (its EXIF value).
struct Stated {
    icc: Option<Vec<u8>>,
    orientation: u16,
}

/// Decodes `path` in a glycin sandbox as stored: no orientation applied,
/// no colour conversion, in its own memory format, which must be one
/// [`Native`] holds.
fn decode_native(path: &Path) -> Result<(Native, Stated), Kept> {
    let mut loader = Loader::new(gio::File::for_path(path));
    loader
        .apply_transformations(false)
        .color_convert_icc_srgb(false)
        .main_context_selector(MainContextSelector::Managed)
        // Any format: glycin would otherwise convert, alpha dropped.
        .accepted_memory_formats(MemoryFormatSelection::all());
    let decode = async {
        let mut image = loader.load().await?;
        let frame = image.next_frame().await?;
        Ok::<_, glycin::Error>((u16::from(image.transformation_orientation()), frame))
    };
    let (orientation, frame) =
        futures_lite::future::block_on(decode).map_err(|error| failed("cannot decode", error))?;
    let (channels, sixteen) = match frame.memory_format() {
        MemoryFormat::G8 => (1, false),
        MemoryFormat::G16 => (1, true),
        MemoryFormat::R8g8b8 => (3, false),
        MemoryFormat::R16g16b16 => (3, true),
        other => {
            return Err(Kept::Refused(format!(
                "its pixels are {other:?}: alpha or floating point"
            )));
        }
    };
    let (width, height) = (frame.width(), frame.height());
    let row = width as usize * usize::from(channels) * if sixteen { 2 } else { 1 };
    let rows = frame
        .buf_slice()
        .chunks(frame.stride() as usize)
        .take(height as usize)
        .flat_map(|line| &line[..row]);
    let samples = if sixteen {
        let bytes: Vec<u8> = rows.copied().collect();
        Samples::Sixteen(
            bytes
                .chunks_exact(2)
                .map(|pair| u16::from_ne_bytes([pair[0], pair[1]]))
                .collect(),
        )
    } else {
        Samples::Eight(rows.copied().collect())
    };
    let icc = frame.details().color_icc_profile().map(<[u8]>::to_vec);
    Ok((
        Native {
            width,
            height,
            channels,
            samples,
        },
        Stated { icc, orientation },
    ))
}

impl Native {
    /// The pixels as EXIF `orientation` (1 to 8) shows them: upright.
    /// Unchanged for 1 and for a value outside that range.
    fn turned(self, orientation: u16) -> Self {
        if !(2..=8).contains(&orientation) {
            return self;
        }
        let (width, height) = (self.width as usize, self.height as usize);
        let channels = usize::from(self.channels);
        let swapped = orientation >= 5;
        let (new_width, new_height) = if swapped {
            (height, width)
        } else {
            (width, height)
        };
        // Where the upright pixel (x, y) is stored.
        let stored = |x: usize, y: usize| match orientation {
            2 => (width - 1 - x, y),
            3 => (width - 1 - x, height - 1 - y),
            4 => (x, height - 1 - y),
            5 => (y, x),
            6 => (y, height - 1 - x),
            7 => (width - 1 - y, height - 1 - x),
            _ => (width - 1 - y, x),
        };
        fn turn<T: Copy>(
            samples: &[T],
            (width, channels): (usize, usize),
            (new_width, new_height): (usize, usize),
            stored: impl Fn(usize, usize) -> (usize, usize),
        ) -> Vec<T> {
            let mut turned = Vec::with_capacity(samples.len());
            for y in 0..new_height {
                for x in 0..new_width {
                    let (from_x, from_y) = stored(x, y);
                    let start = (from_y * width + from_x) * channels;
                    turned.extend_from_slice(&samples[start..start + channels]);
                }
            }
            turned
        }
        let sizes = ((width, channels), (new_width, new_height));
        let samples = match &self.samples {
            Samples::Eight(samples) => Samples::Eight(turn(samples, sizes.0, sizes.1, stored)),
            Samples::Sixteen(samples) => Samples::Sixteen(turn(samples, sizes.0, sizes.1, stored)),
        };
        Self {
            width: new_width as u32,
            height: new_height as u32,
            channels: self.channels,
            samples,
        }
    }

    /// Resampled to `width × height` with Lanczos 3; itself when the size
    /// is unchanged.
    fn resampled(self, width: u32, height: u32) -> Self {
        use resize::pixels::{U8, U8x3, U16, U16x3};
        if (width, height) == (self.width, self.height) {
            return self;
        }
        let options = resize::ResizeOptions::new()
            .resize_alg(resize::ResizeAlg::Convolution(resize::FilterType::Lanczos3));
        let mut resizer = resize::Resizer::new();
        let (source_width, source_height) = (self.width, self.height);
        let pixel_type = match (&self.samples, self.channels) {
            (Samples::Eight(_), 1) => resize::PixelType::U8,
            (Samples::Eight(_), _) => resize::PixelType::U8x3,
            (Samples::Sixteen(_), 1) => resize::PixelType::U16,
            (Samples::Sixteen(_), _) => resize::PixelType::U16x3,
        };
        let mut target = resize::images::Image::new(width, height, pixel_type);
        let resized = match (&self.samples, self.channels) {
            (Samples::Eight(samples), 1) => {
                let pixels: Vec<U8> = samples.iter().map(|&value| U8::new(value)).collect();
                let source =
                    resize::images::ImageRef::from_pixels(source_width, source_height, &pixels);
                source.map(|source| resizer.resize(&source, &mut target, &options))
            }
            (Samples::Eight(samples), _) => {
                let pixels: Vec<U8x3> = samples
                    .chunks_exact(3)
                    .map(|rgb| U8x3::new([rgb[0], rgb[1], rgb[2]]))
                    .collect();
                let source =
                    resize::images::ImageRef::from_pixels(source_width, source_height, &pixels);
                source.map(|source| resizer.resize(&source, &mut target, &options))
            }
            (Samples::Sixteen(samples), 1) => {
                let pixels: Vec<U16> = samples.iter().map(|&value| U16::new(value)).collect();
                let source =
                    resize::images::ImageRef::from_pixels(source_width, source_height, &pixels);
                source.map(|source| resizer.resize(&source, &mut target, &options))
            }
            (Samples::Sixteen(samples), _) => {
                let pixels: Vec<U16x3> = samples
                    .chunks_exact(3)
                    .map(|rgb| U16x3::new([rgb[0], rgb[1], rgb[2]]))
                    .collect();
                let source =
                    resize::images::ImageRef::from_pixels(source_width, source_height, &pixels);
                source.map(|source| resizer.resize(&source, &mut target, &options))
            }
        };
        resized
            .expect("pixel buffer matches its dimensions")
            .expect("same pixel type on both sides");
        let bytes = target.into_vec();
        let samples = match self.samples {
            Samples::Eight(_) => Samples::Eight(bytes),
            Samples::Sixteen(_) => Samples::Sixteen(
                bytes
                    .chunks_exact(2)
                    .map(|pair| u16::from_ne_bytes([pair[0], pair[1]]))
                    .collect(),
            ),
        };
        Self {
            width,
            height,
            channels: self.channels,
            samples,
        }
    }

    /// 8-bit samples, 16-bit ones rounded.
    fn eight_bit(&self) -> std::borrow::Cow<'_, [u8]> {
        match &self.samples {
            Samples::Eight(samples) => std::borrow::Cow::Borrowed(samples),
            Samples::Sixteen(samples) => std::borrow::Cow::Owned(
                samples
                    .iter()
                    .map(|&value| ((u32::from(value) * 255 + 32_767) / 65_535) as u8)
                    .collect(),
            ),
        }
    }

    /// As a binary PGM or PPM (Netpbm): 16-bit samples big-endian.
    fn write_netpbm(&self, out: &mut impl Write) -> std::io::Result<()> {
        let magic = if self.channels == 1 { "P5" } else { "P6" };
        let max = match self.samples {
            Samples::Eight(_) => 255,
            Samples::Sixteen(_) => 65_535,
        };
        write!(out, "{magic}\n{} {}\n{max}\n", self.width, self.height)?;
        match &self.samples {
            Samples::Eight(samples) => out.write_all(samples),
            Samples::Sixteen(samples) => {
                for row in samples.chunks(4096) {
                    let bytes: Vec<u8> = row.iter().flat_map(|value| value.to_be_bytes()).collect();
                    out.write_all(&bytes)?;
                }
                Ok(())
            }
        }
    }
}

/// A new temporary file in the working folder, ending with `suffix`.
fn temporary(request: &Request, suffix: &str) -> Result<NamedTempFile, Kept> {
    tempfile::Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .suffix(suffix)
        .tempfile_in(request.work_dir)
        .map_err(|error| failed("cannot write in the working folder", error))
}

/// A JPEG of `image` at `quality` with what `carried` holds and `exif`.
fn encode_jpeg(
    request: &Request,
    image: &Native,
    carried: &Carried,
    exif: Option<&[u8]>,
    stored_width: u32,
    quality: u8,
) -> Result<TempPath, Kept> {
    let side = |value: u32| u16::try_from(value).map_err(|_| failed("too large", "JPEG"));
    let (width, height) = (side(image.width)?, side(image.height)?);
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, quality);
    encoder.set_sampling_factor(SamplingFactor::R_4_4_4);
    if let Some((unit, x, y)) = carried.density {
        let scale = |value: u16| {
            let scaled = u64::from(value) * u64::from(image.width) / u64::from(stored_width);
            u16::try_from(scaled.max(1)).unwrap_or(u16::MAX)
        };
        let (unit, density) = match unit {
            1 => (PixelDensityUnit::Inches, (scale(x), scale(y))),
            2 => (PixelDensityUnit::Centimeters, (scale(x), scale(y))),
            _ => (PixelDensityUnit::PixelAspectRatio, (x, y)),
        };
        encoder.set_density(PixelDensity { density, unit });
    }
    let encoding = |error| failed("cannot encode the JPEG", error);
    if let Some(icc) = &carried.icc {
        encoder.add_icc_profile(icc).map_err(encoding)?;
    }
    if let Some(exif) = exif {
        encoder.add_exif_metadata(exif).map_err(encoding)?;
    }
    if let Some(xmp) = &carried.xmp {
        let segment = [inspect::JPEG_XMP_SIGNATURE, xmp].concat();
        encoder.add_app_segment(1, segment).map_err(encoding)?;
    }
    for (number, payload) in &carried.segments {
        encoder
            .add_app_segment(*number, payload.clone())
            .map_err(encoding)?;
    }
    let color = if image.channels == 1 {
        ColorType::Luma
    } else {
        ColorType::Rgb
    };
    encoder
        .encode(&image.eight_bit(), width, height, color)
        .map_err(encoding)?;
    let mut file = temporary(request, ".jpg")?;
    file.write_all(&out)
        .and_then(|()| file.flush())
        .map_err(|error| failed("cannot write the result", error))?;
    Ok(file.into_temp_path())
}

/// A JPEG XL of `image` at `distance` (0 is lossless) with what `carried`
/// holds and `exif`, through `cjxl`.
fn encode_jpeg_xl(
    request: &Request,
    image: &Native,
    carried: &Carried,
    exif: Option<&[u8]>,
    distance: &str,
) -> Result<TempPath, Kept> {
    let writing = |error| failed("cannot write cjxl's input", error);
    let pixels = temporary(request, if image.channels == 1 { ".pgm" } else { ".ppm" })?;
    {
        let mut out = BufWriter::new(pixels.as_file());
        image.write_netpbm(&mut out).map_err(writing)?;
        out.flush().map_err(writing)?;
    }
    let mut keep = Vec::new();
    let mut arguments: Vec<std::ffi::OsString> = Vec::new();
    for (key, suffix, data) in [
        ("icc_pathname", ".icc", carried.icc.as_deref()),
        ("exif", ".exif", exif),
        ("xmp", ".xmp", carried.xmp.as_deref()),
    ] {
        let Some(data) = data else { continue };
        let mut file = temporary(request, suffix)?;
        file.write_all(data)
            .and_then(|()| file.flush())
            .map_err(writing)?;
        let mut argument = std::ffi::OsString::from(format!("{key}="));
        argument.push(file.path());
        arguments.extend(["-x".into(), argument]);
        keep.push(file);
    }
    let output = temporary(request, ".jxl")?.into_temp_path();
    let mut command = Command::new("cjxl");
    command
        .arg(pixels.path())
        .arg(&output)
        .args(["-d", distance, "-e", JPEG_XL_EFFORT, "--quiet"])
        // The boxes as they are: many readers skip Brotli-compressed ones.
        .arg("--compress_boxes=0")
        .arg(format!("--num_threads={}", request.threads.max(1)))
        .args(&arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Err(refusal) = run(request, command)? {
        // libjxl reads the colours a profile describes and refuses one it
        // cannot work out, such as some scanners' table-based profiles;
        // a JPEG carries any profile as it is.
        return Err(if carried.icc.is_some() {
            Kept::Refused(
                "JPEG XL cannot store its colour profile; shrink it to JPEG instead".into(),
            )
        } else {
            Kept::Failed(refusal)
        });
    }
    drop((pixels, keep));
    Ok(output)
}

/// Runs `command`, cjxl, to its end, or kills it on a cancel. The inner
/// error is cjxl's own, when it ran and refused the picture: not one of
/// running it (cjxl missing, say).
fn run(request: &Request, mut command: Command) -> Result<Result<(), String>, Kept> {
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Kept::Failed("cjxl is not installed (Debian package libjxl-tools)".into())
        } else {
            failed("cannot run cjxl", error)
        }
    })?;
    let status = loop {
        if request.cancel.load(Ordering::Relaxed) {
            // Already gone if it just finished.
            let _ = child.kill();
            let _ = child.wait();
            return Err(Kept::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(POLL),
            Err(error) => return Err(failed("cannot wait for cjxl", error)),
        }
    };
    if status.success() {
        return Ok(Ok(()));
    }
    let mut message = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut message);
    }
    let last = message.lines().rev().find(|line| !line.trim().is_empty());
    Ok(Err(format!(
        "cjxl failed ({status}){}",
        last.map(|line| format!(": {line}")).unwrap_or_default()
    )))
}

/// The EXIF, XMP and (JPEG) ICC profile read back from `file` are the
/// bytes given.
fn check_metadata(
    file: &Path,
    encoding: Encoding,
    carried: &Carried,
    exif: Option<&[u8]>,
) -> Result<(), Kept> {
    let bytes = std::fs::read(file).map_err(|error| failed("cannot read the result", error))?;
    let (read_exif, read_xmp, read_icc) = match encoding {
        Encoding::Jpeg => {
            let parts = inspect::jpeg_parts(&bytes)
                .map_err(|why| Kept::Failed(format!("the result does not parse: {why}")))?;
            let found = inspect::jpeg_metadata(&bytes, &parts)
                .map_err(|why| Kept::Failed(format!("the result does not parse: {why}")))?;
            (found.exif, found.xmp, Some(found.icc))
        }
        Encoding::JpegXl | Encoding::JpegXlLossless => {
            let found = scan_jxl(&mut Cursor::new(&bytes))
                .map_err(|error| failed("cannot read the result's boxes", error))?;
            (found.exif, found.xmp, None)
        }
    };
    if read_exif.as_deref() != exif {
        return Err(Kept::Failed("its EXIF did not carry over".into()));
    }
    if read_xmp != carried.xmp {
        return Err(Kept::Failed("its XMP did not carry over".into()));
    }
    if let Some(icc) = read_icc
        && icc != carried.icc
    {
        return Err(Kept::Failed("its ICC profile did not carry over".into()));
    }
    Ok(())
}

/// The lossless gate: `result` decodes as `source` does, bit for bit.
fn check_lossless(source: &Path, result: &Path) -> Result<(), Kept> {
    let (original, stated) = decode_native(source)?;
    let (made, made_stated) = decode_native(result)
        .map_err(|kept| Kept::Failed(format!("the result does not decode: {kept}")))?;
    // Stored the same way, or upright where the original is turned.
    let original = if made_stated.orientation == stated.orientation {
        original
    } else if made_stated.orientation == 1 {
        original.turned(stated.orientation)
    } else {
        return Err(Kept::Failed("the result's orientation differs".into()));
    };
    if (made.width, made.height, made.channels)
        != (original.width, original.height, original.channels)
        || std::mem::discriminant(&made.samples) != std::mem::discriminant(&original.samples)
    {
        return Err(Kept::Failed(
            "the result's pixel format or size differs".into(),
        ));
    }
    if made != original {
        return Err(Kept::Failed("the result's pixels differ".into()));
    }
    if stated.icc.is_some() && made_stated.icc != stated.icc {
        return Err(Kept::Failed("the result's ICC profile differs".into()));
    }
    Ok(())
}

/// What the lossy gate measures: the lowest tile score of `result`
/// against the original resampled to the long edge.
fn perceptual_score(request: &Request, result: &Path) -> Result<f64, Kept> {
    let cancellable = gio::Cancellable::new();
    let decoding = |what: &str, error: ThumbnailError| failed(what, error);
    let reference = decode_in_sandbox(
        request.source,
        &cancellable,
        Some(Fit::LongEdge(request.long_edge)),
    )
    .map_err(|error| decoding("cannot decode it again", error))?;
    checkpoint(request)?;
    let made = decode_in_sandbox(result, &cancellable, None)
        .map_err(|error| decoding("the result does not decode", error))?;
    checkpoint(request)?;
    lowest_score(&reference, &made)
}

/// The lowest SSIMULACRA 2 score over the tiles of two sRGB pictures of
/// the same size.
fn lowest_score(reference: &Thumbnail, made: &Thumbnail) -> Result<f64, Kept> {
    use ssimulacra2::{ColorPrimaries, Rgb, TransferCharacteristic};
    if (reference.width, reference.height) != (made.width, made.height) {
        return Err(Kept::Failed(format!(
            "the result is {} × {}, not {} × {}",
            made.width, made.height, reference.width, reference.height
        )));
    }
    let (width, height) = (reference.width, reference.height);
    if width < 8 || height < 8 {
        return Err(Kept::Failed("too small to measure".into()));
    }
    let spans = |length: u32| {
        let count = length.div_ceil(TILE);
        (0..count).map(move |index| (index * length / count, (index + 1) * length / count))
    };
    let mut lowest = f64::INFINITY;
    for (top, bottom) in spans(height) {
        for (left, right) in spans(width) {
            let tile = |image: &Thumbnail| {
                let mut pixels = Vec::with_capacity(((right - left) * (bottom - top)) as usize);
                for y in top..bottom {
                    let row = (y * width) as usize * 3;
                    let line = &image.pixels[row + left as usize * 3..row + right as usize * 3];
                    let unit = |value: u8| f32::from(value) / 255.0;
                    pixels.extend(
                        line.chunks_exact(3)
                            .map(|rgb| [unit(rgb[0]), unit(rgb[1]), unit(rgb[2])]),
                    );
                }
                Rgb::new(
                    pixels,
                    (right - left) as usize,
                    (bottom - top) as usize,
                    TransferCharacteristic::SRGB,
                    ColorPrimaries::BT709,
                )
                .map_err(|error| failed("cannot measure", format!("{error:?}")))
            };
            let score = ssimulacra2::compute_frame_ssimulacra2(tile(reference)?, tile(made)?)
                .map_err(|error| failed("cannot measure", format!("{error:?}")))?;
            lowest = lowest.min(score);
        }
    }
    Ok(lowest)
}

/// The working folder heavy pictures are made in, under the user's cache.
pub fn work_dir() -> PathBuf {
    gio::glib::user_cache_dir().join("glister").join("shrink")
}

#[cfg(test)]
mod tests;
