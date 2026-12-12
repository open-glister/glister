// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The allowlist of [`super`]: what a heavy picture holds, read from its
//! own structure, and the metadata its smaller copy carries.

use std::io::Cursor;
use std::ops::Range;

use exif::{Context, Field, In, Rational, Tag, Value};

use super::{Encoding, Kept};

/// XMP packet signature of a JPEG `APP1` segment (XMP part 3, 1.1.3).
pub(super) const JPEG_XMP_SIGNATURE: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const JPEG_EXIF_SIGNATURE: &[u8] = b"Exif\0\0";
/// ICC.1:2022, B.4.
const JPEG_ICC_SIGNATURE: &[u8] = b"ICC_PROFILE\0";

/// TIFF tags Glister carries over, in the new file's EXIF IFD0:
/// `DocumentName`, `ImageDescription`, `Make`, `Model`, `Orientation`,
/// `XResolution`, `YResolution`, `PageName`, `ResolutionUnit`, `Software`,
/// `DateTime`, `Artist`, `HostComputer`, `Copyright`.
const TIFF_DESCRIPTIVE: [u16; 14] = [
    269, 270, 271, 272, 274, 282, 283, 285, 296, 305, 306, 315, 316, 33432,
];
const TIFF_XMP: u16 = 700;
const TIFF_ICC: u16 = 34675;
/// EXIF's `MakerNote`: its offsets point into the file it came from.
const MAKER_NOTE: u16 = 0x927C;

/// The formats heavy pictures come in, by their first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Tiff,
    Bmp,
    Jpeg,
}

impl Format {
    pub(super) fn of(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
            Some(Self::Tiff)
        } else if bytes.starts_with(b"BM") {
            Some(Self::Bmp)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else {
            None
        }
    }
}

/// The EXIF a new file gets.
#[derive(Clone, Debug)]
pub(super) enum Exif {
    /// A TIFF's tags, or a resolution: written anew.
    Fields {
        fields: Vec<Field>,
        little_endian: bool,
    },
    /// A JPEG's own EXIF block, carried as it is.
    Block(Vec<u8>),
}

/// What the new file carries of the original.
#[derive(Clone, Debug, Default)]
pub(super) struct Carried {
    pub(super) exif: Option<Exif>,
    pub(super) xmp: Option<Vec<u8>>,
    pub(super) icc: Option<Vec<u8>>,
    /// A JPEG's JFIF density (units, x, y), for a new JPEG.
    pub(super) density: Option<(u8, u16, u16)>,
    /// A JPEG's other APP segments (marker number, payload), copied as
    /// they are into a new JPEG.
    pub(super) segments: Vec<(u8, Vec<u8>)>,
}

fn refused(why: impl Into<String>) -> Kept {
    Kept::Refused(why.into())
}

/// Reads what `bytes`, a picture in `format`, holds, and what of it a new
/// file in `encoding` carries; refuses what it could not.
pub(super) fn inspect(bytes: &[u8], format: Format, encoding: Encoding) -> Result<Carried, Kept> {
    match format {
        Format::Tiff => inspect_tiff(bytes),
        Format::Bmp => inspect_bmp(bytes),
        Format::Jpeg => inspect_jpeg(bytes, encoding),
    }
}

impl Carried {
    /// The EXIF block of a new file of `target` pixels made from `stored`
    /// ones: pixel dimensions set, resolution scaled along.
    pub(super) fn exif_for(
        &self,
        stored: (u32, u32),
        target: (u32, u32),
    ) -> Result<Option<Vec<u8>>, Kept> {
        match &self.exif {
            None => Ok(None),
            Some(Exif::Block(block)) => {
                let mut block = block.clone();
                if stored != target {
                    patch_block(&mut block, stored, target)
                        .map_err(|why| refused(format!("its EXIF block is malformed: {why}")))?;
                }
                Ok(Some(block))
            }
            Some(Exif::Fields {
                fields,
                little_endian,
            }) => {
                let fields: Vec<Field> = fields
                    .iter()
                    .map(|field| {
                        let mut field = field.clone();
                        field.value = match (field.tag, &field.value) {
                            (Tag::PixelXDimension, _) => Value::Long(vec![target.0]),
                            (Tag::PixelYDimension, _) => Value::Long(vec![target.1]),
                            (Tag::XResolution, Value::Rational(values)) => Value::Rational(
                                values
                                    .iter()
                                    .map(|r| scaled(*r, target.0, stored.0))
                                    .collect(),
                            ),
                            (Tag::YResolution, Value::Rational(values)) => Value::Rational(
                                values
                                    .iter()
                                    .map(|r| scaled(*r, target.1, stored.1))
                                    .collect(),
                            ),
                            (_, value) => value.clone(),
                        };
                        field
                    })
                    .collect();
                let mut writer = exif::experimental::Writer::new();
                for field in &fields {
                    writer.push_field(field);
                }
                let mut out = Cursor::new(Vec::new());
                writer
                    .write(&mut out, *little_endian)
                    .map_err(|error| refused(format!("its EXIF cannot be rewritten: {error}")))?;
                Ok(Some(out.into_inner()))
            }
        }
    }
}

/// `value × numerator / denominator`, exact when it fits, else to a
/// thousandth.
fn scaled(value: Rational, numerator: u32, denominator: u32) -> Rational {
    let num = u64::from(value.num) * u64::from(numerator);
    let denom = u64::from(value.denom) * u64::from(denominator);
    let divisor = gcd(num, denom).max(1);
    match (u32::try_from(num / divisor), u32::try_from(denom / divisor)) {
        (Ok(num), Ok(denom)) => Rational { num, denom },
        _ => Rational {
            num: (num as f64 / denom.max(1) as f64 * 1000.0).round() as u32,
            denom: 1000,
        },
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// A resolution, as an EXIF IFD0 states it.
fn resolution_fields(x: Rational, y: Rational, unit: u16) -> Vec<Field> {
    let field = |tag, value| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    vec![
        field(Tag::XResolution, Value::Rational(vec![x])),
        field(Tag::YResolution, Value::Rational(vec![y])),
        field(Tag::ResolutionUnit, Value::Short(vec![unit])),
    ]
}

// TIFF.

/// Every value of an unsigned integer field, or `None` when it is not one.
fn uints(field: &Field) -> Option<Vec<u32>> {
    Some(field.value.iter_uint()?.collect())
}

/// Checks that the unsigned values of `field` are all in `allowed`.
fn only(field: &Field, allowed: &[u32], what: &str) -> Result<(), Kept> {
    match uints(field) {
        Some(values) if !values.is_empty() && values.iter().all(|v| allowed.contains(v)) => Ok(()),
        _ => Err(refused(what.to_owned())),
    }
}

fn inspect_tiff(bytes: &[u8]) -> Result<Carried, Kept> {
    let parsed = exif::Reader::new()
        .read_raw(bytes.to_vec())
        .map_err(|error| refused(format!("its TIFF structure cannot be read: {error}")))?;
    let mut carried = Carried::default();
    let mut kept: Vec<Field> = Vec::new();
    let mut photometric = None;
    let mut samples_per_pixel = 1;
    // A later page that is a reduced copy of the first (`NewSubfileType`
    // bit 0), as scanning programs add for previews, is left behind: any
    // viewer makes its own.
    let reduced: Vec<In> = parsed
        .fields()
        .filter(|field| {
            field.ifd_num != In::PRIMARY
                && field.tag == Tag(Context::Tiff, 254)
                && uints(field).is_some_and(|values| values.first().is_some_and(|v| v & 1 == 1))
        })
        .map(|field| field.ifd_num)
        .collect();
    for field in parsed.fields() {
        if field.ifd_num != In::PRIMARY {
            if reduced.contains(&field.ifd_num) {
                continue;
            }
            return Err(refused("it holds more than one page"));
        }
        if matches!(field.value, Value::Unknown(..)) {
            return Err(refused(format!(
                "its tag {} has a type Glister cannot copy",
                field.tag.number()
            )));
        }
        let Tag(context, number) = field.tag;
        match context {
            Context::Tiff => match number {
                254 => only(field, &[0], "it holds a reduced or extra page")?,
                255 => only(field, &[1], "it holds a reduced or extra page")?,
                // Size, strips, tiles, rows: the new file states its own.
                256 | 257 | 273 | 278 | 279 | 322 | 323 | 324 | 325 => {}
                258 => only(field, &[8, 16], "its samples are not 8 or 16 bits")?,
                259 => only(
                    field,
                    &[1, 5, 8, 32946, 32773],
                    "its compression is not none, LZW, Deflate or PackBits",
                )?,
                262 => {
                    only(field, &[1, 2], "it is not greyscale or RGB")?;
                    photometric = uints(field).and_then(|values| values.first().copied());
                }
                266 => only(field, &[1], "its bits are stored in reverse order")?,
                // Checked with the photometric interpretation, below.
                277 => {
                    samples_per_pixel = uints(field).and_then(|v| v.first().copied()).unwrap_or(0);
                }
                // MinSampleValue, MaxSampleValue: statistics of the pixels.
                280 | 281 => {}
                284 => only(field, &[1], "its samples are stored in planes")?,
                317 => only(field, &[1, 2], "it uses a floating-point predictor")?,
                320 => return Err(refused("it has a colour map")),
                330 => return Err(refused("it holds sub-images")),
                338 => return Err(refused("it has an alpha or extra channel")),
                339 => only(field, &[1], "its samples are not unsigned integers")?,
                // IPTC and Photoshop's resources (captions, keywords, print
                // settings): IFD0 tags, which the result's EXIF carries as
                // they are.
                33723 | 34377 => kept.push(field.clone()),
                // Photoshop's layers: an editing copy beside the flattened
                // picture, which is what every viewer shows. Left behind; the
                // original stays in the Trash for 30 days.
                37724 => {}
                TIFF_XMP => carried.xmp = Some(bytes_of(field)?),
                TIFF_ICC => carried.icc = Some(bytes_of(field)?),
                274 => {
                    only(
                        field,
                        &[1, 2, 3, 4, 5, 6, 7, 8],
                        "its orientation is invalid",
                    )?;
                    kept.push(field.clone());
                }
                number if TIFF_DESCRIPTIVE.contains(&number) => kept.push(field.clone()),
                // An EXIF tag stored in IFD0, as some scanners do: moved to
                // the EXIF IFD.
                number if Tag(Context::Exif, number).description().is_some() => {
                    if number == MAKER_NOTE {
                        return Err(refused("it holds a maker note"));
                    }
                    kept.push(Field {
                        tag: Tag(Context::Exif, number),
                        ifd_num: In::PRIMARY,
                        value: field.value.clone(),
                    });
                }
                number => {
                    return Err(refused(format!(
                        "it holds TIFF tag {number}, which Glister cannot carry"
                    )));
                }
            },
            Context::Exif if number == MAKER_NOTE => {
                return Err(refused("it holds a maker note"));
            }
            Context::Exif | Context::Gps | Context::Interop => {
                if field.tag.description().is_none() {
                    return Err(refused(format!(
                        "it holds EXIF tag {number}, which Glister cannot carry"
                    )));
                }
                kept.push(field.clone());
            }
            _ => {
                return Err(refused(format!(
                    "it holds tag {number}, which Glister cannot carry"
                )));
            }
        }
    }
    match photometric {
        Some(1) if samples_per_pixel == 1 => {}
        Some(2) if samples_per_pixel == 3 => {}
        _ => return Err(refused("it is not greyscale or RGB")),
    }
    // A tag stated twice with different values, or moved from IFD0 and
    // also in the EXIF IFD with another value: which one holds cannot be
    // told. The same number repeated, as some writers do, is kept once.
    let mut unique: Vec<Field> = Vec::with_capacity(kept.len());
    for field in kept {
        if let Some(other) = unique.iter().find(|other| other.tag == field.tag) {
            if uints(other).is_some_and(|values| Some(values) == uints(&field)) {
                continue;
            }
            return Err(refused(format!(
                "it states tag {} twice",
                field.tag.number()
            )));
        }
        unique.push(field);
    }
    if !unique.is_empty() {
        carried.exif = Some(Exif::Fields {
            fields: unique,
            little_endian: parsed.little_endian(),
        });
    }
    Ok(carried)
}

fn bytes_of(field: &Field) -> Result<Vec<u8>, Kept> {
    match &field.value {
        Value::Byte(bytes) | Value::Undefined(bytes, _) => Ok(bytes.clone()),
        _ => Err(refused(format!(
            "its tag {} is not stored as bytes",
            field.tag.number()
        ))),
    }
}

// BMP.

/// `LCS_sRGB` and `LCS_WINDOWS_COLOR_SPACE` (MS-WMF 2.1.1.14): sRGB.
const BMP_SRGB: [u32; 2] = [0x7352_4742, 0x5769_6E20];

fn inspect_bmp(bytes: &[u8]) -> Result<Carried, Kept> {
    let u32_at = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let header = u32_at(14).ok_or_else(|| refused("its BMP header is truncated"))?;
    // BITMAPV4HEADER and later state a colour space.
    if header >= 108 {
        let space = u32_at(14 + 56).ok_or_else(|| refused("its BMP header is truncated"))?;
        if !BMP_SRGB.contains(&space) {
            return Err(refused("it states a colour space other than sRGB"));
        }
    }
    let mut carried = Carried::default();
    // BITMAPINFOHEADER's pixels per metre, when stated.
    if header >= 40 {
        let (x, y) = (u32_at(14 + 24).unwrap_or(0), u32_at(14 + 28).unwrap_or(0));
        if x > 0 && y > 0 {
            let per_cm = |value: u32| Rational {
                num: value,
                denom: 100,
            };
            carried.exif = Some(Exif::Fields {
                fields: resolution_fields(per_cm(x), per_cm(y), 3),
                little_endian: true,
            });
        }
    }
    Ok(carried)
}

// JPEG.

/// The markers of a JPEG: its segments and where its image ends.
#[derive(Debug)]
pub(super) struct JpegParts {
    /// Each marker segment's marker and payload.
    segments: Vec<(u8, Range<usize>)>,
    /// The frame's marker, sample precision and component count.
    frame: Option<(u8, u8, u8)>,
    /// Just past the end-of-image marker.
    end: usize,
}

/// Walks every marker of `bytes` to the end of the image, entropy-coded
/// data skipped.
pub(super) fn jpeg_parts(bytes: &[u8]) -> Result<JpegParts, String> {
    let mut parts = JpegParts {
        segments: Vec::new(),
        frame: None,
        end: 0,
    };
    let mut at = 2;
    loop {
        if bytes.get(at) != Some(&0xFF) {
            return Err("a marker is missing".into());
        }
        while bytes.get(at) == Some(&0xFF) {
            at += 1;
        }
        let marker = *bytes.get(at).ok_or("it is truncated")?;
        at += 1;
        match marker {
            0xD9 => {
                parts.end = at;
                return Ok(parts);
            }
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let length = bytes
            .get(at..at + 2)
            .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
            .ok_or("it is truncated")?;
        let payload = at + 2..at + length.max(2);
        if payload.end > bytes.len() {
            return Err("it is truncated".into());
        }
        let content = &bytes[payload.clone()];
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            if parts.frame.is_some() || content.len() < 6 {
                return Err("its frame header is invalid".into());
            }
            parts.frame = Some((marker, content[0], content[5]));
        }
        parts.segments.push((marker, payload.clone()));
        at = payload.end;
        if marker == 0xDA {
            // Entropy-coded data: up to the next marker other than a
            // stuffed byte or a restart.
            loop {
                match bytes.get(at..at + 2) {
                    None => return Err("it is truncated".into()),
                    Some(&[0xFF, next]) if next != 0 && !(0xD0..=0xD7).contains(&next) => break,
                    _ => at += 1,
                }
            }
        }
    }
}

/// The metadata of a JPEG: EXIF, XMP and its ICC profile, reassembled.
#[derive(Debug, Default)]
pub(super) struct JpegMetadata {
    pub(super) exif: Option<Vec<u8>>,
    pub(super) xmp: Option<Vec<u8>>,
    pub(super) icc: Option<Vec<u8>>,
}

pub(super) fn jpeg_metadata(bytes: &[u8], parts: &JpegParts) -> Result<JpegMetadata, String> {
    let mut found = JpegMetadata::default();
    let mut chunks: Vec<(u8, u8, &[u8])> = Vec::new();
    for (marker, range) in &parts.segments {
        let payload = &bytes[range.clone()];
        match marker {
            0xE1 => {
                if let Some(exif) = payload.strip_prefix(JPEG_EXIF_SIGNATURE) {
                    if found.exif.replace(exif.to_vec()).is_some() {
                        return Err("it has two EXIF blocks".into());
                    }
                } else if let Some(xmp) = payload.strip_prefix(JPEG_XMP_SIGNATURE)
                    && found.xmp.replace(xmp.to_vec()).is_some()
                {
                    return Err("it has two XMP packets".into());
                }
            }
            0xE2 => {
                if let Some(chunk) = payload.strip_prefix(JPEG_ICC_SIGNATURE) {
                    match chunk {
                        [sequence, count, data @ ..] => chunks.push((*sequence, *count, data)),
                        _ => return Err("its ICC profile is truncated".into()),
                    }
                }
            }
            _ => {}
        }
    }
    if !chunks.is_empty() {
        chunks.sort_by_key(|(sequence, _, _)| *sequence);
        let count = chunks[0].1;
        let in_order = chunks
            .iter()
            .enumerate()
            .all(|(index, (sequence, total, _))| {
                usize::from(*sequence) == index + 1 && *total == count
            });
        if !in_order || chunks.len() != usize::from(count) {
            return Err("its ICC profile's chunks are inconsistent".into());
        }
        found.icc = Some(
            chunks
                .iter()
                .flat_map(|(_, _, data)| *data)
                .copied()
                .collect(),
        );
    }
    Ok(found)
}

fn inspect_jpeg(bytes: &[u8], encoding: Encoding) -> Result<Carried, Kept> {
    let parts = jpeg_parts(bytes).map_err(|why| refused(format!("its JPEG structure: {why}")))?;
    match parts.frame {
        Some((0xC0..=0xC2, 8, 1 | 3)) => {}
        Some((0xC0..=0xC2, _, 4)) => return Err(refused("it is CMYK")),
        Some((0xC0..=0xC2, 8, _)) => return Err(refused("it has an unusual number of channels")),
        Some((0xC0..=0xC2, _, _)) => return Err(refused("its samples are not 8 bits")),
        _ => return Err(refused("it uses an unusual JPEG coding")),
    }
    // After the image: a Motion Photo's video is refused, as shrinking
    // would lose it. Anything else (a camera's preview or multi-picture
    // copy, a gain map, a maker's trailer) is left behind: the new file is
    // the picture, and the original stays in the Trash for 30 days.
    if bytes[parts.end..]
        .windows(4)
        .any(|window| window == b"ftyp")
    {
        return Err(refused("it carries a Motion Photo video"));
    }
    let mut density = None;
    let mut segments = Vec::new();
    for (marker, range) in &parts.segments {
        let payload = &bytes[range.clone()];
        match marker {
            0xE0 if payload.starts_with(b"JFIF\0") => {
                if payload.len() < 12 {
                    return Err(refused("its JFIF header is truncated"));
                }
                let at = |i: usize| u16::from_be_bytes([payload[i], payload[i + 1]]);
                density = Some((payload[7], at(8), at(10)));
            }
            // A JFIF extension: a thumbnail only.
            0xE0 if payload.starts_with(b"JFXX\0") => {}
            0xE1 if payload.starts_with(JPEG_EXIF_SIGNATURE)
                || payload.starts_with(JPEG_XMP_SIGNATURE) => {}
            0xE2 if payload.starts_with(JPEG_ICC_SIGNATURE) => {}
            // The index of pictures appended after this one, which are left
            // behind.
            0xE2 if payload.starts_with(b"MPF\0") => {}
            // Adobe's colour transform: how the pixels were coded.
            0xEE if payload.starts_with(b"Adobe") => {}
            // Extended XMP, IPTC and Photoshop's resources, and any maker's
            // segment: copied as they are into a new JPEG. JPEG XL holds
            // none of them, nor a JPEG another APP0: left behind, as what
            // follows the image is. They are not the picture (a depth map,
            // a thermal camera's readings, debug dumps, keywords XMP also
            // states), and the original stays in the Trash for 30 days.
            0xE1..=0xEF if encoding == Encoding::Jpeg => {
                segments.push((marker - 0xE0, payload.to_vec()));
            }
            0xE0..=0xEF => {}
            0xFE => return Err(refused("it holds a comment, which cannot be carried")),
            _ => {}
        }
    }
    let found = jpeg_metadata(bytes, &parts).map_err(refused)?;
    let mut carried = Carried {
        xmp: found.xmp,
        icc: found.icc,
        segments,
        ..Carried::default()
    };
    let states_resolution = match &found.exif {
        Some(block) => {
            let parsed = exif::Reader::new()
                .read_raw(block.clone())
                .map_err(|error| refused(format!("its EXIF cannot be read: {error}")))?;
            parsed.get_field(Tag::XResolution, In::PRIMARY).is_some()
        }
        None => false,
    };
    carried.exif = found.exif.map(Exif::Block);
    match (encoding, density) {
        (Encoding::Jpeg, _) => carried.density = density,
        // JPEG XL has no density: the EXIF states it, or a new EXIF does.
        (_, Some((unit @ 1..=2, x, y))) if x > 0 && y > 0 => {
            if carried.exif.is_none() {
                let rational = |value: u16| Rational {
                    num: u32::from(value),
                    denom: 1,
                };
                let unit = if unit == 1 { 2 } else { 3 };
                carried.exif = Some(Exif::Fields {
                    fields: resolution_fields(rational(x), rational(y), unit),
                    little_endian: false,
                });
            } else if !states_resolution {
                return Err(refused(
                    "its JFIF header states a resolution its EXIF does not",
                ));
            }
        }
        _ => {}
    }
    Ok(carried)
}

/// Sets a JPEG's own EXIF block's pixel dimensions to `target` and scales
/// its resolution from `stored`, in place.
fn patch_block(block: &mut [u8], stored: (u32, u32), target: (u32, u32)) -> Result<(), String> {
    let little = match block.get(0..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return Err("no TIFF header".into()),
    };
    let read16 = |block: &[u8], at: usize| {
        block.get(at..at + 2).map(|b| {
            let b = [b[0], b[1]];
            if little {
                u16::from_le_bytes(b)
            } else {
                u16::from_be_bytes(b)
            }
        })
    };
    let read32 = |block: &[u8], at: usize| {
        block.get(at..at + 4).map(|b| {
            let b = [b[0], b[1], b[2], b[3]];
            if little {
                u32::from_le_bytes(b)
            } else {
                u32::from_be_bytes(b)
            }
        })
    };
    let write32 = |block: &mut [u8], at: usize, value: u32| {
        let bytes = if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        };
        block[at..at + 4].copy_from_slice(&bytes);
    };
    let truncated = || "truncated".to_owned();
    // The entries of the IFD at `offset`: (tag, type, value field offset).
    let entries = |block: &[u8], offset: usize| -> Result<Vec<(u16, u16, usize)>, String> {
        let count = read16(block, offset).ok_or_else(truncated)?;
        (0..usize::from(count))
            .map(|index| {
                let entry = offset + 2 + index * 12;
                let tag = read16(block, entry).ok_or_else(truncated)?;
                let kind = read16(block, entry + 2).ok_or_else(truncated)?;
                read32(block, entry + 8).ok_or_else(truncated)?;
                Ok((tag, kind, entry + 8))
            })
            .collect()
    };
    let ifd0 = read32(block, 4).ok_or_else(truncated)? as usize;
    for (tag, kind, value) in entries(block, ifd0)? {
        let ratio = match tag {
            282 => (target.0, stored.0),
            283 => (target.1, stored.1),
            0x8769 => {
                let exif = read32(block, value).ok_or_else(truncated)? as usize;
                for (tag, kind, value) in entries(block, exif)? {
                    let size = match tag {
                        0xA002 => target.0,
                        0xA003 => target.1,
                        _ => continue,
                    };
                    match kind {
                        // SHORT, left-justified in the value field.
                        3 => {
                            let size = u16::try_from(size).map_err(|_| "too large".to_owned())?;
                            let bytes = if little {
                                size.to_le_bytes()
                            } else {
                                size.to_be_bytes()
                            };
                            block[value..value + 2].copy_from_slice(&bytes);
                        }
                        4 => write32(block, value, size),
                        _ => return Err("a pixel dimension has an odd type".into()),
                    }
                }
                continue;
            }
            _ => continue,
        };
        // One rational, stored after the header: a count of 0 with an
        // offset of 0 would have the header itself patched.
        if kind != 5 || read32(block, value - 4) != Some(1) {
            return Err("a resolution is not one rational".into());
        }
        let at = read32(block, value).ok_or_else(truncated)? as usize;
        if at < 8 {
            return Err("a resolution is stored in the header".into());
        }
        let num = read32(block, at).ok_or_else(truncated)?;
        let denom = read32(block, at + 4).ok_or_else(truncated)?;
        let new = scaled(Rational { num, denom }, ratio.0, ratio.1);
        write32(block, at, new.num);
        write32(block, at + 4, new.denom);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::patch_block;

    /// A little-endian EXIF block of one entry: XResolution as `count`
    /// rationals at `offset`, then one rational (72/1) at byte 26.
    fn block(count: u32, offset: u32) -> Vec<u8> {
        let mut block = b"II\x2A\0\x08\0\0\0".to_vec();
        block.extend(1_u16.to_le_bytes());
        block.extend(282_u16.to_le_bytes());
        block.extend(5_u16.to_le_bytes());
        block.extend(count.to_le_bytes());
        block.extend(offset.to_le_bytes());
        block.extend(0_u32.to_le_bytes());
        block.extend(72_u32.to_le_bytes());
        block.extend(1_u32.to_le_bytes());
        block
    }

    #[test]
    fn a_resolution_is_scaled_where_it_is_stored_and_never_in_the_header() {
        let mut good = block(1, 26);
        patch_block(&mut good, (4000, 3000), (2000, 1500)).expect("patched");
        assert_eq!(good[26..34], [36, 0, 0, 0, 1, 0, 0, 0]);

        // No rational at all, its offset left at 0: the header's bytes.
        for (count, offset) in [(0, 0), (1, 0), (2, 26)] {
            let mut odd = block(count, offset);
            let before = odd.clone();
            assert!(patch_block(&mut odd, (4000, 3000), (2000, 1500)).is_err());
            assert_eq!(odd, before, "count {count} at {offset}");
        }
    }
}
