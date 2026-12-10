// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Photo metadata: the facts the library and the hover card need, read from
//! EXIF, XMP and the container itself, without decoding any pixels.
//!
//! # Reader choice
//!
//! - EXIF: `kamadak-exif`, the mature pure-Rust reader. It reads JPEG, PNG
//!   (`eXIf`), TIFF, HEIF/AVIF and WebP. `gufo` (glycin's own metadata crate)
//!   needs the whole file in memory and has no HEIF support; `nom-exif` adds
//!   video containers we do not need here. WebP's `EXIF` chunk and JPEG
//!   XL's `Exif` box, usually Brotli-compressed (`brob`), are found by the
//!   `container` module, which bounds them.
//!   BMP and GIF carry no EXIF. Directory pointers written with TIFF's
//!   `IFD` type, as ffmpeg writes them, are read as the `LONG` EXIF
//!   requires (`parse_exif`).
//! - XMP: no pure-Rust crate reads XMP from all these containers, so
//!   the `container` module locates the packet (JPEG `APP1`, PNG `iTXt`,
//!   TIFF tag 700, WebP `XMP ` chunk, JPEG XL `xml ` box), the `heif` module
//!   the HEIF/AVIF XMP item, and `roxmltree` parses it namespace-aware:
//!   prefixes vary between writers, namespace URIs do not.
//! - Pixel dimensions: `imagesize` reads them from the container header
//!   (JPEG `SOF`, PNG `IHDR`, TIFF IFD0, JPEG XL codestream), never from
//!   the EXIF `PixelXDimension` that editors leave stale. HEIF/AVIF sizes
//!   are the primary item's, from its properties (`ispe`, cropped by
//!   `clap`, turned by `irot`): `imagesize` takes the largest `ispe` and
//!   ignores `clap`, which encoders add when they pad an image to whole
//!   coding blocks. It remains the fallback for a file whose primary item
//!   states no `ispe`.
//!
//! Files are untrusted input. Every parser is pure Rust and every read is
//! bounded, so a hostile file can at worst yield an error or missing fields.
//!
//! # Capture modes
//!
//! A badge is set only when the file proves it: the mode is declared in the
//! metadata AND the payload it describes is physically present at the place
//! the metadata says. A file rewritten by a naive tool can keep the XMP
//! declaration while dropping the appended gain map or video; such a file
//! gets no badge.
//!
//! Night Sight, Portrait and Screenshot leave no payload to find: they are
//! read from a documented declaration only, or from the file's name
//! ([`capture_modes_from_name`]). Sources: `docs/research/capture-modes.md`.
//!
//! # Known gaps
//!
//! - Ultra HDR and Motion Photo are detected in JPEG only; HEIF gain maps
//!   and motion photos are not. The reference library has no HEIF file.
//! - Extended XMP (JPEG `APP1` continuation packets) is ignored; Ultra HDR and
//!   Motion Photo declarations live in the main packet.
//! - Compressed PNG `iTXt` XMP is ignored (rare; writers store it plain).

pub(crate) mod container;
mod heif;
mod names;
pub(crate) mod xmp;

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use exif::{Exif, In, Tag, Value};

pub use container::FileRange;
use container::JpegFacts;
pub use names::capture_modes_from_name;
use xmp::Xmp;

/// Container format of a photo, as sniffed from its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Jpeg,
    Png,
    Tiff,
    Heif,
    Avif,
    Webp,
    Bmp,
    Gif,
    Jxl,
}

/// EXIF orientation (TIFF tag 274): how stored pixels must be transformed
/// for display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    #[default]
    Normal,
    FlipHorizontal,
    Rotate180,
    FlipVertical,
    Transpose,
    /// Rotate 90° clockwise for display.
    Rotate90,
    Transverse,
    /// Rotate 270° clockwise (90° counter-clockwise) for display.
    Rotate270,
}

impl Orientation {
    /// Maps the EXIF value 1 to 8; anything else is invalid.
    pub fn from_exif(value: u32) -> Option<Self> {
        Some(match value {
            1 => Self::Normal,
            2 => Self::FlipHorizontal,
            3 => Self::Rotate180,
            4 => Self::FlipVertical,
            5 => Self::Transpose,
            6 => Self::Rotate90,
            7 => Self::Transverse,
            8 => Self::Rotate270,
            _ => return None,
        })
    }

    pub fn exif_value(self) -> u16 {
        match self {
            Self::Normal => 1,
            Self::FlipHorizontal => 2,
            Self::Rotate180 => 3,
            Self::FlipVertical => 4,
            Self::Transpose => 5,
            Self::Rotate90 => 6,
            Self::Transverse => 7,
            Self::Rotate270 => 8,
        }
    }

    /// Whether displaying the image swaps its width and height.
    pub fn swaps_dimensions(self) -> bool {
        matches!(
            self,
            Self::Transpose | Self::Rotate90 | Self::Transverse | Self::Rotate270
        )
    }
}

/// Local wall-clock capture time as recorded by the camera, with its UTC
/// offset when the file states one (EXIF `OffsetTimeOriginal`, XMP time
/// zone designator). Without an offset the instant is unknown; it is never
/// guessed from the machine's time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub nanosecond: u32,
    /// Offset from UTC in minutes, east positive.
    pub utc_offset_minutes: Option<i16>,
}

impl CaptureTime {
    /// Validates the calendar fields; cameras write `0000:00:00 00:00:00`
    /// when their clock was never set.
    fn validated(self) -> Option<Self> {
        let valid = (1..=9999).contains(&self.year)
            && (1..=12).contains(&self.month)
            && (1..=31).contains(&self.day)
            && self.hour < 24
            && self.minute < 60
            && self.second < 61
            && self.nanosecond < 1_000_000_000
            && self
                .utc_offset_minutes
                .is_none_or(|offset| (-18 * 60..=18 * 60).contains(&offset));
        valid.then_some(self)
    }
}

/// Exposure time as the exact rational the camera wrote (`1/640` s).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExposureTime {
    pub numerator: u32,
    pub denominator: u32,
}

impl ExposureTime {
    pub fn seconds(self) -> f64 {
        f64::from(self.numerator) / f64::from(self.denominator)
    }
}

/// WGS 84 position in decimal degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpsPosition {
    pub latitude: f64,
    pub longitude: f64,
    /// Metres above sea level (negative below).
    pub altitude_m: Option<f64>,
}

/// Capture modes the file proves (see the module documentation).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureModes {
    /// Ultra HDR: a gain map declared by XMP `hdrgm` or an ISO 21496-1
    /// marker, and found as a secondary JPEG (GContainer directory or MPF).
    pub ultra_hdr: bool,
    /// Google Motion Photo: declared by XMP `GCamera`, with the MP4 found
    /// where the GContainer directory (or legacy `MicroVideoOffset`) puts it.
    pub motion_photo: bool,
    /// Panorama or photo sphere: XMP `GPano:ProjectionType` is present.
    pub panorama: bool,
    /// Night Sight: Google Camera's XMP `GCamera:SpecialTypeID` says
    /// `NIGHT`, or the file has a Pixel Night Sight name (see
    /// [`capture_modes_from_name`]).
    pub night: bool,
    /// Portrait: `GCamera:SpecialTypeID` says `PORTRAIT`, or the file has a
    /// Pixel portrait name.
    pub portrait: bool,
    /// Screenshot: no camera make or model, and the EXIF or XMP
    /// `UserComment` is `Screenshot` (Apple), or the file has a screenshot
    /// name (Android, GNOME).
    pub screenshot: bool,
}

impl CaptureModes {
    /// The modes either of `self` and `other` holds.
    pub fn union(self, other: Self) -> Self {
        Self {
            ultra_hdr: self.ultra_hdr || other.ultra_hdr,
            motion_photo: self.motion_photo || other.motion_photo,
            panorama: self.panorama || other.panorama,
            night: self.night || other.night,
            portrait: self.portrait || other.portrait,
            screenshot: self.screenshot || other.screenshot,
        }
    }
}

/// Everything read from one photo.
#[derive(Clone, Debug, PartialEq)]
pub struct PhotoMetadata {
    pub format: ImageFormat,
    /// Stored pixel dimensions, before orientation. For HEIF/AVIF and JPEG
    /// XL these are already the displayed dimensions (the container's
    /// `clap` and `irot`, the codestream's orientation apply).
    pub width: u32,
    pub height: u32,
    pub orientation: Orientation,
    pub captured: Option<CaptureTime>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub lens: Option<String>,
    pub f_number: Option<f64>,
    pub exposure_time: Option<ExposureTime>,
    pub iso: Option<u32>,
    pub focal_length_mm: Option<f64>,
    pub focal_length_35mm: Option<u16>,
    pub gps: Option<GpsPosition>,
    /// XMP `dc:title` or `photoshop:Headline`, on one line.
    pub title: Option<String>,
    /// EXIF `UserComment`.
    pub comment: Option<String>,
    /// EXIF `ImageDescription`, often a camera's fixed text such as
    /// "OLYMPUS DIGITAL CAMERA" rather than the owner's.
    pub image_description: Option<String>,
    pub capture_modes: CaptureModes,
}

impl PhotoMetadata {
    /// Dimensions as displayed, after applying the orientation.
    pub fn display_size(&self) -> (u32, u32) {
        if self.orientation.swaps_dimensions() {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

#[derive(Debug)]
pub enum MetadataError {
    Io(io::Error),
    /// Not a recognised image container, or its header is truncated.
    UnsupportedFormat,
}

impl std::fmt::Display for MetadataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot read file: {error}"),
            Self::UnsupportedFormat => f.write_str("unsupported or truncated image"),
        }
    }
}

impl std::error::Error for MetadataError {}

impl From<io::Error> for MetadataError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Upper bound on a TIFF read whole for its EXIF: TIFF IFDs may point
/// anywhere in the file, so it is read entirely.
const MAX_TIFF_BYTES: u64 = 512 * 1024 * 1024;

/// What an XMP sidecar states of the values Glister mirrors there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SidecarMetadata {
    /// An XMP date with its time. Darktable's own form of
    /// `exif:DateTimeOriginal` (`2019:08:01 18:28:42`) is not an XMP date:
    /// it is not read.
    pub captured: Option<CaptureTime>,
    /// `dc:title`, in its default language (else its first).
    pub title: Option<String>,
    /// `dc:description`, in its default language (else its first).
    pub description: Option<String>,
    /// `tiff:Orientation`: how a photo is shown, when not as its file
    /// says.
    pub orientation: Option<Orientation>,
    /// A photo's edits made in Glister, as the text the library keeps
    /// (`glister_edits::Edits::to_text`).
    pub edits: Option<String>,
    /// `exif:GPSLatitude` and `exif:GPSLongitude`, in decimal degrees:
    /// where it was taken, when set by hand.
    pub position: Option<(f64, f64)>,
}

/// What the XMP sidecar at `sidecar` (see
/// `glister_metadata_writer::sidecar_path`) states, if it is a regular
/// file (a symbolic link is not followed) holding an XMP packet.
pub fn read_sidecar(sidecar: &Path) -> Option<SidecarMetadata> {
    let metadata = std::fs::symlink_metadata(sidecar).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let mut packet = Vec::new();
    File::open(sidecar)
        .ok()?
        .take(xmp::MAX_PACKET_BYTES as u64 + 1)
        .read_to_end(&mut packet)
        .ok()?;
    let xmp = Xmp::parse(&packet)?;
    Some(SidecarMetadata {
        captured: xmp.sidecar_capture_time(),
        title: xmp.sidecar_title().map(str::to_owned),
        description: xmp.sidecar_description().map(str::to_owned),
        orientation: xmp.sidecar_orientation(),
        edits: xmp.sidecar_edits(),
        position: xmp.sidecar_position(),
    })
}

/// Reads the metadata of one photo. A missing or corrupt EXIF/XMP block is
/// not an error: the affected fields are `None`.
pub fn read_photo_metadata(path: &Path) -> Result<PhotoMetadata, MetadataError> {
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut reader = BufReader::new(file);

    let image_type =
        imagesize::reader_type(&mut reader).map_err(|_| MetadataError::UnsupportedFormat)?;
    let format = image_format(image_type).ok_or(MetadataError::UnsupportedFormat)?;
    // From where `reader_type` left the reader, as `imagesize::reader_size`
    // does: the WebP reader reads its chunk tag from there.
    let size = image_type
        .reader_size(&mut reader)
        .map_err(|_| MetadataError::UnsupportedFormat)?;
    reader.seek(SeekFrom::Start(0))?;
    let mut width = u32::try_from(size.width).map_err(|_| MetadataError::UnsupportedFormat)?;
    let mut height = u32::try_from(size.height).map_err(|_| MetadataError::UnsupportedFormat)?;

    let mut jpeg = JpegFacts::default();
    let (exif, xmp_packet) = match format {
        ImageFormat::Jpeg => {
            jpeg = container::scan_jpeg(&mut reader)?;
            (jpeg.exif.take().and_then(parse_exif), jpeg.xmp.take())
        }
        ImageFormat::Png => {
            let png = container::scan_png(&mut reader)?;
            (png.exif.and_then(parse_exif), png.xmp)
        }
        ImageFormat::Tiff => {
            if file_len > MAX_TIFF_BYTES {
                (None, None)
            } else {
                let mut data = Vec::with_capacity(file_len as usize);
                io::Read::read_to_end(&mut reader, &mut data)?;
                let exif = parse_exif(data);
                let xmp = exif.as_ref().and_then(tiff_xmp);
                (exif, xmp)
            }
        }
        // kamadak-exif would read through the image data, and an EXIF chunk
        // of any size; the container walk seeks and bounds it.
        ImageFormat::Webp => {
            let webp = container::scan_webp(&mut reader)?;
            (webp.exif.and_then(parse_exif), webp.xmp)
        }
        ImageFormat::Heif | ImageFormat::Avif => {
            let heif = heif::scan_heif(&mut reader)?;
            if let Some(size) = heif.size {
                (width, height) = size;
            }
            reader.seek(SeekFrom::Start(0))?;
            let exif = exif::Reader::new()
                .continue_on_error(true)
                .read_from_container(&mut reader)
                .or_else(|error| error.distill_partial_result(|_| {}))
                .ok();
            (exif, heif.xmp)
        }
        ImageFormat::Jxl => {
            let jxl = container::scan_jxl(&mut reader)?;
            (jxl.exif.and_then(parse_exif), jxl.xmp)
        }
        ImageFormat::Bmp | ImageFormat::Gif => (None, None),
    };
    let xmp = xmp_packet.as_deref().and_then(Xmp::parse);

    let mut metadata = PhotoMetadata {
        format,
        width,
        height,
        orientation: Orientation::Normal,
        captured: None,
        camera_make: None,
        camera_model: None,
        lens: None,
        f_number: None,
        exposure_time: None,
        iso: None,
        focal_length_mm: None,
        focal_length_35mm: None,
        gps: None,
        title: None,
        comment: None,
        image_description: None,
        capture_modes: CaptureModes::default(),
    };
    if let Some(exif) = &exif {
        apply_exif(&mut metadata, exif);
    }
    // HEIF/AVIF orientation is the container's `irot`/`imir`, JPEG XL's the
    // codestream's, already folded into the dimensions; the EXIF copy is
    // informative only (ISO 23008-12, ISO/IEC 18181-2).
    if matches!(
        format,
        ImageFormat::Heif | ImageFormat::Avif | ImageFormat::Jxl
    ) {
        metadata.orientation = Orientation::Normal;
    }
    if metadata.captured.is_none() {
        metadata.captured = xmp.as_ref().and_then(Xmp::capture_time);
    }
    metadata.title = xmp.as_ref().and_then(Xmp::title).and_then(one_line);
    // ISO 21496-1 gain maps need no XMP: the APP2 marker and MPF suffice.
    metadata.capture_modes = capture_modes(xmp.as_ref(), &jpeg, format, &mut reader, file_len)?;
    // A camera's own picture is no screenshot, whatever its comment says.
    metadata.capture_modes.screenshot = metadata.camera_make.is_none()
        && metadata.camera_model.is_none()
        && (metadata.comment.as_deref() == Some(SCREENSHOT_COMMENT)
            || xmp
                .as_ref()
                .is_some_and(|xmp| xmp.has_user_comment(SCREENSHOT_COMMENT)));
    Ok(metadata)
}

fn image_format(image_type: imagesize::ImageType) -> Option<ImageFormat> {
    use imagesize::{Compression, ImageType};
    Some(match image_type {
        ImageType::Jpeg => ImageFormat::Jpeg,
        ImageType::Png => ImageFormat::Png,
        ImageType::Tiff => ImageFormat::Tiff,
        ImageType::Heif(Compression::Av1) => ImageFormat::Avif,
        ImageType::Heif(_) => ImageFormat::Heif,
        ImageType::Webp => ImageFormat::Webp,
        ImageType::Bmp => ImageFormat::Bmp,
        ImageType::Gif => ImageFormat::Gif,
        ImageType::Jxl => ImageFormat::Jxl,
        _ => return None,
    })
}

/// The JPEG thumbnail a JPEG's EXIF block holds (its second IFD's), if
/// `head`, the first bytes of the file, holds that block whole; with the
/// orientation the picture is shown in, which the thumbnail shares.
pub(crate) fn exif_thumbnail(head: &[u8]) -> Option<(Vec<u8>, Orientation)> {
    let tiff = container::scan_jpeg(&mut std::io::Cursor::new(head))
        .ok()?
        .exif?;
    let exif = parse_exif(tiff.clone())?;
    let field = |tag| {
        exif.get_field(tag, In::THUMBNAIL)?
            .value
            .get_uint(0)
            .map(|value| value as usize)
    };
    let offset = field(Tag::JPEGInterchangeFormat)?;
    let length = field(Tag::JPEGInterchangeFormatLength)?;
    let jpeg = tiff.get(offset..offset.checked_add(length)?)?.to_vec();
    Some((jpeg, orientation(&exif)))
}

/// The orientation an EXIF block (a TIFF structure) states: `Normal` when
/// it states none or cannot be read.
pub(crate) fn exif_orientation(tiff: Vec<u8>) -> Orientation {
    parse_exif(tiff).map_or(Orientation::Normal, |exif| orientation(&exif))
}

fn orientation(exif: &Exif) -> Orientation {
    exif.get_field(Tag::Orientation, In::PRIMARY)
        .and_then(|field| field.value.get_uint(0))
        .and_then(Orientation::from_exif)
        .unwrap_or_default()
}

fn parse_exif(mut tiff: Vec<u8>) -> Option<Exif> {
    normalise_ifd_pointers(&mut tiff);
    exif::Reader::new()
        .continue_on_error(true)
        .read_raw(tiff)
        .or_else(|error| error.distill_partial_result(|_| {}))
        .ok()
}

/// Gives the EXIF, GPS and Interoperability IFD pointers of IFD0 and the
/// EXIF IFD that use TIFF's `IFD` type (13, Adobe TIFF Technical Note 1) the
/// `LONG` type (4) EXIF requires of them (EXIF 2.32, 4.6.3), which
/// kamadak-exif expects. Both are a 32-bit unsigned count of one, stored in
/// place: only the type changes, never a value. ffmpeg writes the `IFD`
/// type. A malformed structure is left as it is.
fn normalise_ifd_pointers(tiff: &mut [u8]) {
    const EXIF_POINTER: u16 = 0x8769;
    const GPS_POINTER: u16 = 0x8825;
    const INTEROP_POINTER: u16 = 0xA005;
    const TYPE_LONG: u16 = 4;
    const TYPE_IFD: u16 = 13;

    let little = match tiff.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return,
    };
    let read_u16 = |tiff: &[u8], at: usize| -> Option<u16> {
        let bytes = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let read_u32 = |tiff: &[u8], at: usize| -> Option<u32> {
        let bytes = tiff.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let long = if little {
        TYPE_LONG.to_le_bytes()
    } else {
        TYPE_LONG.to_be_bytes()
    };

    // IFD0, then the EXIF IFD it points to: two IFDs at most.
    let mut next = read_u32(tiff, 4);
    for _ in 0..2 {
        let Some(ifd) = next.take().map(|offset| offset as usize) else {
            return;
        };
        let Some(count) = read_u16(tiff, ifd) else {
            return;
        };
        for index in 0..usize::from(count) {
            let entry = ifd.saturating_add(2 + index * 12);
            if entry >= tiff.len() {
                break;
            }
            let (Some(tag), Some(kind), Some(1)) = (
                read_u16(tiff, entry),
                read_u16(tiff, entry + 2),
                read_u32(tiff, entry + 4),
            ) else {
                continue;
            };
            if !matches!(tag, EXIF_POINTER | GPS_POINTER | INTEROP_POINTER) {
                continue;
            }
            if kind == TYPE_IFD {
                tiff[entry + 2..entry + 4].copy_from_slice(&long);
            }
            if tag == EXIF_POINTER && matches!(kind, TYPE_LONG | TYPE_IFD) {
                next = read_u32(tiff, entry + 8);
            }
        }
    }
}

/// TIFF stores its XMP packet in IFD0 tag 700 (XMP part 3, 1.2.2).
fn tiff_xmp(exif: &Exif) -> Option<Vec<u8>> {
    let field = exif.get_field(Tag(exif::Context::Tiff, 700), In::PRIMARY)?;
    match &field.value {
        Value::Byte(bytes) | Value::Undefined(bytes, _) => Some(bytes.clone()),
        _ => None,
    }
}

fn apply_exif(metadata: &mut PhotoMetadata, exif: &Exif) {
    let field = |tag| exif.get_field(tag, In::PRIMARY).map(|field| &field.value);

    metadata.orientation = orientation(exif);
    metadata.captured = capture_time(
        exif,
        Tag::DateTimeOriginal,
        Tag::OffsetTimeOriginal,
        Tag::SubSecTimeOriginal,
    )
    .or_else(|| {
        capture_time(
            exif,
            Tag::DateTimeDigitized,
            Tag::OffsetTimeDigitized,
            Tag::SubSecTimeDigitized,
        )
    });
    metadata.camera_make = field(Tag::Make).and_then(ascii);
    metadata.camera_model = field(Tag::Model).and_then(ascii);
    metadata.lens = field(Tag::LensModel).and_then(ascii);
    metadata.f_number = field(Tag::FNumber).and_then(positive_rational);
    metadata.exposure_time = field(Tag::ExposureTime).and_then(|value| match value {
        Value::Rational(rationals) => rationals
            .first()
            .filter(|rational| rational.num > 0 && rational.denom > 0)
            .map(|rational| ExposureTime {
                numerator: rational.num,
                denominator: rational.denom,
            }),
        _ => None,
    });
    metadata.iso = field(Tag::PhotographicSensitivity)
        .and_then(|value| value.get_uint(0))
        .filter(|&iso| iso > 0);
    metadata.focal_length_mm = field(Tag::FocalLength).and_then(positive_rational);
    metadata.focal_length_35mm = field(Tag::FocalLengthIn35mmFilm)
        .and_then(|value| value.get_uint(0))
        .and_then(|mm| u16::try_from(mm).ok())
        .filter(|&mm| mm > 0);
    metadata.gps = gps_position(exif);
    metadata.comment =
        field(Tag::UserComment).and_then(|value| user_comment(value, exif.little_endian()));
    metadata.image_description = field(Tag::ImageDescription).and_then(ascii);
}

/// A title is one line: Shotwell drops one that spans several.
fn one_line(title: &str) -> Option<String> {
    let title = title.trim();
    (!title.is_empty() && !title.contains(['\n', '\r'])).then(|| title.to_owned())
}

/// EXIF `UserComment` (EXIF 2.32, 4.6.5): an 8-byte character code, then
/// the text. Unicode is UCS-2 in the file's byte order; an undefined code
/// is read as UTF-8, as exiv2 does. JIS is not read. Cameras pad an empty
/// comment with spaces or NULs: that is no comment.
fn user_comment(value: &Value, little_endian: bool) -> Option<String> {
    let Value::Undefined(bytes, _) = value else {
        return None;
    };
    let (code, text) = bytes.split_at_checked(8)?;
    let text = match code {
        b"ASCII\0\0\0" | [0, 0, 0, 0, 0, 0, 0, 0] => String::from_utf8(text.to_vec()).ok()?,
        b"UNICODE\0" => {
            let units = text.chunks_exact(2).map(|pair| {
                let pair = [pair[0], pair[1]];
                if little_endian {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            });
            char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .ok()?
        }
        _ => return None,
    };
    // The text ends at its first NUL, as for the C readers (exiv2).
    let text = text.split('\0').next().unwrap_or_default().trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn capture_time(
    exif: &Exif,
    date_tag: Tag,
    offset_tag: Tag,
    subsec_tag: Tag,
) -> Option<CaptureTime> {
    let Value::Ascii(strings) = &exif.get_field(date_tag, In::PRIMARY)?.value else {
        return None;
    };
    let mut date_time = exif::DateTime::from_ascii(strings.first()?).ok()?;
    if let Some(field) = exif.get_field(offset_tag, In::PRIMARY)
        && let Value::Ascii(strings) = &field.value
        && let Some(offset) = strings.first()
    {
        // A malformed or blank offset leaves the time zone unknown.
        let _ = date_time.parse_offset(offset);
    }
    if let Some(field) = exif.get_field(subsec_tag, In::PRIMARY)
        && let Value::Ascii(strings) = &field.value
        && let Some(subsec) = strings.first()
    {
        let _ = date_time.parse_subsec(subsec);
    }
    CaptureTime {
        year: date_time.year,
        month: date_time.month,
        day: date_time.day,
        hour: date_time.hour,
        minute: date_time.minute,
        second: date_time.second,
        nanosecond: date_time.nanosecond.unwrap_or(0),
        utc_offset_minutes: date_time.offset,
    }
    .validated()
}

fn ascii(value: &Value) -> Option<String> {
    let Value::Ascii(strings) = value else {
        return None;
    };
    let text = String::from_utf8_lossy(strings.first()?);
    // The text ends at its first NUL, as for the C readers (exiv2).
    let text = text.split('\0').next().unwrap_or_default().trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn positive_rational(value: &Value) -> Option<f64> {
    match value {
        Value::Rational(rationals) => rationals
            .first()
            .filter(|rational| rational.denom > 0)
            .map(|rational| rational.to_f64())
            .filter(|&number| number > 0.0),
        _ => None,
    }
}

fn gps_position(exif: &Exif) -> Option<GpsPosition> {
    let field = |tag| exif.get_field(tag, In::PRIMARY).map(|field| &field.value);
    // `V` means the receiver had no fix: the coordinates are meaningless.
    if field(Tag::GPSStatus).and_then(ascii).as_deref() == Some("V") {
        return None;
    }
    let latitude = degrees(field(Tag::GPSLatitude)?)?;
    let longitude = degrees(field(Tag::GPSLongitude)?)?;
    let latitude = match field(Tag::GPSLatitudeRef).and_then(ascii)?.as_str() {
        "N" => latitude,
        "S" => -latitude,
        _ => return None,
    };
    let longitude = match field(Tag::GPSLongitudeRef).and_then(ascii)?.as_str() {
        "E" => longitude,
        "W" => -longitude,
        _ => return None,
    };
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return None;
    }
    let altitude_m = match field(Tag::GPSAltitude) {
        Some(Value::Rational(rationals)) => rationals
            .first()
            .filter(|rational| rational.denom > 0)
            .map(|rational| {
                let below_sea_level =
                    field(Tag::GPSAltitudeRef).and_then(|value| value.get_uint(0)) == Some(1);
                if below_sea_level {
                    -rational.to_f64()
                } else {
                    rational.to_f64()
                }
            }),
        _ => None,
    };
    Some(GpsPosition {
        latitude,
        longitude,
        altitude_m,
    })
}

/// Degrees, minutes and seconds as three rationals.
fn degrees(value: &Value) -> Option<f64> {
    let Value::Rational(parts) = value else {
        return None;
    };
    if parts.len() < 3 || parts.iter().take(3).any(|part| part.denom == 0) {
        return None;
    }
    Some(parts[0].to_f64() + parts[1].to_f64() / 60.0 + parts[2].to_f64() / 3600.0)
}

/// Google's GContainer item semantics and the magic bytes their payloads
/// start with.
const SEMANTIC_GAIN_MAP: &str = "GainMap";
const SEMANTIC_MOTION_PHOTO: &str = "MotionPhoto";

/// The `UserComment` macOS and iOS give their screenshots.
const SCREENSHOT_COMMENT: &str = "Screenshot";

fn capture_modes(
    xmp: Option<&Xmp>,
    jpeg: &JpegFacts,
    format: ImageFormat,
    reader: &mut BufReader<File>,
    file_len: u64,
) -> io::Result<CaptureModes> {
    let mut modes = CaptureModes {
        panorama: xmp.is_some_and(|xmp| xmp.panorama_projection().is_some()),
        night: xmp.is_some_and(|xmp| xmp.has_special_type("NIGHT")),
        portrait: xmp.is_some_and(|xmp| xmp.has_special_type("PORTRAIT")),
        ..CaptureModes::default()
    };
    // Gain maps and motion videos are appended after a JPEG primary image.
    if format != ImageFormat::Jpeg {
        return Ok(modes);
    }
    let items = xmp.map_or_else(Vec::new, |xmp| {
        container::locate_items(xmp.container_items(), file_len)
    });

    if xmp.is_some_and(Xmp::declares_gain_map) || jpeg.iso_gain_map {
        for item in items
            .iter()
            .filter(|item| item.semantic == SEMANTIC_GAIN_MAP)
        {
            if container::is_jpeg_at(reader, item.offset, item.length)? {
                modes.ultra_hdr = true;
                break;
            }
        }
        if !modes.ultra_hdr {
            for image in &jpeg.mpf_secondary_images {
                if image.offset + image.length <= file_len
                    && container::is_jpeg_at(reader, image.offset, image.length)?
                {
                    modes.ultra_hdr = true;
                    break;
                }
            }
        }
    }

    if let Some(xmp) = xmp {
        modes.motion_photo = motion_video(xmp, reader, file_len)?.is_some();
    }
    Ok(modes)
}

/// Where the video of the Motion Photo at `path` lies in it: where its
/// XMP puts it, if an MP4 starts there (see [`CaptureModes::motion_photo`]);
/// `None` for any other file. The file is only read: playing the video
/// reads these bytes in place, never a copy.
pub fn read_motion_video(path: &Path) -> Result<Option<FileRange>, MetadataError> {
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    // Not a JPEG: no segments, so no XMP.
    let jpeg = container::scan_jpeg(&mut reader)?;
    let Some(xmp) = jpeg.xmp.as_deref().and_then(Xmp::parse) else {
        return Ok(None);
    };
    motion_video(&xmp, &mut reader, file_len).map_err(MetadataError::Io)
}

/// The MP4 appended to a JPEG whose XMP is `xmp`: the GContainer
/// directory's `MotionPhoto` item (Motion Photo v1), else the last
/// `MicroVideoOffset` bytes (legacy `MicroVideo`), if an MP4 starts there.
fn motion_video<R: Read + Seek>(
    xmp: &Xmp,
    reader: &mut R,
    file_len: u64,
) -> io::Result<Option<FileRange>> {
    if xmp.declares_motion_photo() {
        for item in container::locate_items(xmp.container_items(), file_len)
            .iter()
            .filter(|item| item.semantic == SEMANTIC_MOTION_PHOTO)
        {
            if container::is_mp4_at(reader, item.offset, item.length)? {
                return Ok(Some(FileRange {
                    offset: item.offset,
                    length: item.length,
                }));
            }
        }
    }
    if let Some(length) = xmp.micro_video_offset()
        && length <= file_len
        && container::is_mp4_at(reader, file_len - length, length)?
    {
        return Ok(Some(FileRange {
            offset: file_len - length,
            length,
        }));
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
