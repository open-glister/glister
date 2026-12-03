// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Writers for synthetic photos, used by `cargo xtask test-library` and by
//! this crate's tests (feature `synthetic`).
//!
//! Each writer embeds a [`PhotoMetadata`] the way cameras do (EXIF, XMP,
//! MPF, appended payloads), so that [`read_photo_metadata`] on the result is
//! a round trip. The pixel `width`/`height`/`format` fields of the metadata
//! are ignored: the pixel buffer defines them.
//!
//! [`read_photo_metadata`]: crate::metadata::read_photo_metadata

use std::io::{Cursor, Write};

use exif::{Context, Field, In, Rational, Tag, Value};
use jpeg_encoder::{ColorType, Encoder};

use crate::metadata::xmp::{NS_CONTAINER, NS_DC, NS_GCAMERA, NS_GPANO, NS_HDRGM, NS_ITEM};
use crate::metadata::{CaptureTime, PhotoMetadata};

/// Quality of synthetic originals: high, with 4:2:0 chroma as phones write.
const ORIGINAL_QUALITY: u8 = 88;

#[derive(Debug)]
pub enum SyntheticError {
    Encode(String),
    /// `capture_modes.motion_photo` and the video argument disagree.
    MotionVideoMismatch,
}

impl std::fmt::Display for SyntheticError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Encode(message) => write!(f, "encoding failed: {message}"),
            Self::MotionVideoMismatch => {
                f.write_str("a Motion Photo needs exactly one MP4 payload")
            }
        }
    }
}

impl std::error::Error for SyntheticError {}

fn encode_error(error: impl std::fmt::Display) -> SyntheticError {
    SyntheticError::Encode(error.to_string())
}

/// A JPEG from RGB8 pixels. `capture_modes.ultra_hdr` appends a gain map
/// (XMP `hdrgm`, GContainer directory and MPF index, as libultrahdr does);
/// `capture_modes.motion_photo` appends `motion_video` (Motion Photo v1).
pub fn jpeg(
    rgb: &[u8],
    width: u16,
    height: u16,
    metadata: &PhotoMetadata,
    motion_video: Option<&[u8]>,
) -> Result<Vec<u8>, SyntheticError> {
    if metadata.capture_modes.motion_photo != motion_video.is_some() {
        return Err(SyntheticError::MotionVideoMismatch);
    }
    let gain_map = if metadata.capture_modes.ultra_hdr {
        Some(gain_map_jpeg(width, height)?)
    } else {
        None
    };

    let mut primary = Vec::new();
    let mut encoder = Encoder::new(&mut primary, ORIGINAL_QUALITY);
    encoder
        .add_exif_metadata(&exif_tiff(metadata, None)?)
        .map_err(encode_error)?;
    if let Some(xmp) = xmp_packet(
        metadata,
        u32::from(width),
        u32::from(height),
        gain_map.as_ref().map(Vec::len),
        motion_video.map(<[u8]>::len),
    ) {
        encoder
            .add_app_segment(
                1,
                [b"http://ns.adobe.com/xap/1.0/\0".as_slice(), xmp.as_bytes()].concat(),
            )
            .map_err(encode_error)?;
    }
    if gain_map.is_some() {
        encoder
            .add_app_segment(2, mpf_segment())
            .map_err(encode_error)?;
    }
    encoder
        .encode(rgb, width, height, ColorType::Rgb)
        .map_err(encode_error)?;

    if let Some(gain_map) = &gain_map {
        patch_mpf(&mut primary, gain_map.len())?;
        primary.extend_from_slice(gain_map);
    }
    if let Some(video) = motion_video {
        primary.extend_from_slice(video);
    }
    Ok(primary)
}

/// A PNG from RGB8 pixels, with EXIF in `eXIf` and XMP in `iTXt`.
pub fn png(
    rgb: &[u8],
    width: u32,
    height: u32,
    metadata: &PhotoMetadata,
) -> Result<Vec<u8>, SyntheticError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(encode_error)?;
    writer
        .write_chunk(png::chunk::ChunkType(*b"eXIf"), &exif_tiff(metadata, None)?)
        .map_err(encode_error)?;
    if let Some(xmp) = xmp_packet(metadata, width, height, None, None) {
        let mut itxt = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        itxt.extend_from_slice(xmp.as_bytes());
        writer
            .write_chunk(png::chunk::ChunkType(*b"iTXt"), &itxt)
            .map_err(encode_error)?;
    }
    writer.write_image_data(rgb).map_err(encode_error)?;
    writer.finish().map_err(encode_error)?;
    Ok(out)
}

/// A baseline RGB TIFF (one Deflate strip) carrying the metadata in its own
/// IFD0, Exif and GPS IFDs, with XMP in tag 700.
pub fn tiff(
    rgb: &[u8],
    width: u32,
    height: u32,
    metadata: &PhotoMetadata,
) -> Result<Vec<u8>, SyntheticError> {
    let mut deflate = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    deflate.write_all(rgb).map_err(encode_error)?;
    let strip = deflate.finish().map_err(encode_error)?;
    exif_tiff(
        metadata,
        Some(TiffImage {
            width,
            height,
            strip: &strip,
            xmp: xmp_packet(metadata, width, height, None, None),
        }),
    )
}

struct TiffImage<'a> {
    width: u32,
    height: u32,
    strip: &'a [u8],
    xmp: Option<String>,
}

/// The TIFF structure EXIF uses, optionally as a whole TIFF image.
fn exif_tiff(
    metadata: &PhotoMetadata,
    image: Option<TiffImage<'_>>,
) -> Result<Vec<u8>, SyntheticError> {
    let field = |tag, value| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    let ascii = |text: &str| Value::Ascii(vec![text.as_bytes().to_vec()]);
    let rational = |number: f64| {
        Value::Rational(vec![Rational {
            num: (number * 100.0).round() as u32,
            denom: 100,
        }])
    };

    let mut fields = vec![
        field(
            Tag::Orientation,
            Value::Short(vec![metadata.orientation.exif_value()]),
        ),
        field(Tag::ExifVersion, Value::Undefined(b"0232".to_vec(), 0)),
    ];
    if let Some(make) = &metadata.camera_make {
        fields.push(field(Tag::Make, ascii(make)));
    }
    if let Some(model) = &metadata.camera_model {
        fields.push(field(Tag::Model, ascii(model)));
    }
    if let Some(lens) = &metadata.lens {
        fields.push(field(Tag::LensModel, ascii(lens)));
    }
    if let Some(comment) = &metadata.comment {
        fields.push(field(Tag::UserComment, user_comment(comment)));
    }
    if let Some(time) = metadata.captured {
        fields.push(field(Tag::DateTimeOriginal, ascii(&exif_date_time(time))));
        if time.nanosecond > 0 {
            let millis = format!("{:03}", time.nanosecond / 1_000_000);
            fields.push(field(Tag::SubSecTimeOriginal, ascii(&millis)));
        }
        if let Some(offset) = time.utc_offset_minutes {
            fields.push(field(Tag::OffsetTimeOriginal, ascii(&offset_text(offset))));
        }
    }
    if let Some(f_number) = metadata.f_number {
        fields.push(field(Tag::FNumber, rational(f_number)));
    }
    if let Some(exposure) = metadata.exposure_time {
        fields.push(field(
            Tag::ExposureTime,
            Value::Rational(vec![Rational {
                num: exposure.numerator,
                denom: exposure.denominator,
            }]),
        ));
    }
    if let Some(iso) = metadata.iso {
        fields.push(field(
            Tag::PhotographicSensitivity,
            Value::Short(vec![iso as u16]),
        ));
    }
    if let Some(focal) = metadata.focal_length_mm {
        fields.push(field(Tag::FocalLength, rational(focal)));
    }
    if let Some(focal) = metadata.focal_length_35mm {
        fields.push(field(Tag::FocalLengthIn35mmFilm, Value::Short(vec![focal])));
    }
    if let Some(gps) = metadata.gps {
        let reference =
            |positive: bool, yes: &str, no: &str| ascii(if positive { yes } else { no });
        fields.extend([
            field(Tag::GPSVersionID, Value::Byte(vec![2, 3, 0, 0])),
            field(
                Tag::GPSLatitudeRef,
                reference(gps.latitude >= 0.0, "N", "S"),
            ),
            field(Tag::GPSLatitude, dms(gps.latitude.abs())),
            field(
                Tag::GPSLongitudeRef,
                reference(gps.longitude >= 0.0, "E", "W"),
            ),
            field(Tag::GPSLongitude, dms(gps.longitude.abs())),
        ]);
        if let Some(altitude) = gps.altitude_m {
            fields.push(field(
                Tag::GPSAltitudeRef,
                Value::Byte(vec![u8::from(altitude < 0.0)]),
            ));
            fields.push(field(Tag::GPSAltitude, rational(altitude.abs())));
        }
    }

    let mut writer = exif::experimental::Writer::new();
    let strips;
    if let Some(image) = &image {
        fields.extend([
            field(Tag::ImageWidth, Value::Long(vec![image.width])),
            field(Tag::ImageLength, Value::Long(vec![image.height])),
            field(Tag::BitsPerSample, Value::Short(vec![8, 8, 8])),
            // Adobe Deflate.
            field(Tag::Compression, Value::Short(vec![8])),
            // RGB.
            field(Tag::PhotometricInterpretation, Value::Short(vec![2])),
            field(Tag::SamplesPerPixel, Value::Short(vec![3])),
            field(Tag::RowsPerStrip, Value::Long(vec![image.height])),
            field(Tag::PlanarConfiguration, Value::Short(vec![1])),
        ]);
        if let Some(xmp) = &image.xmp {
            fields.push(field(
                Tag(Context::Tiff, 700),
                Value::Byte(xmp.as_bytes().to_vec()),
            ));
        }
        strips = [image.strip];
        writer.set_strips(&strips, In::PRIMARY);
    }
    for field in &fields {
        writer.push_field(field);
    }
    let mut out = Cursor::new(Vec::new());
    writer.write(&mut out, false).map_err(encode_error)?;
    Ok(out.into_inner())
}

/// EXIF `UserComment`: ASCII when it can be, else UCS-2, big-endian as
/// the TIFF structures written here are.
fn user_comment(text: &str) -> Value {
    let bytes = if text.is_ascii() {
        [b"ASCII\0\0\0".as_slice(), text.as_bytes()].concat()
    } else {
        let units = text.encode_utf16().flat_map(u16::to_be_bytes);
        b"UNICODE\0".iter().copied().chain(units).collect()
    };
    Value::Undefined(bytes, 0)
}

fn exif_date_time(time: CaptureTime) -> String {
    format!(
        "{:04}:{:02}:{:02} {:02}:{:02}:{:02}",
        time.year, time.month, time.day, time.hour, time.minute, time.second
    )
}

fn offset_text(minutes: i16) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.unsigned_abs();
    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Degrees, minutes and seconds (to 1/10,000 s), as cameras write them.
fn dms(degrees: f64) -> Value {
    let whole = degrees.trunc();
    let minutes = ((degrees - whole) * 60.0).trunc();
    let seconds = ((degrees - whole) * 60.0 - minutes) * 60.0;
    Value::Rational(vec![
        Rational {
            num: whole as u32,
            denom: 1,
        },
        Rational {
            num: minutes as u32,
            denom: 1,
        },
        Rational {
            num: (seconds * 10_000.0).round() as u32,
            denom: 10_000,
        },
    ])
}

/// The primary image's XMP: the title and capture-mode declarations,
/// `None` when there is nothing to declare.
fn xmp_packet(
    metadata: &PhotoMetadata,
    width: u32,
    height: u32,
    gain_map_length: Option<usize>,
    video_length: Option<usize>,
) -> Option<String> {
    let modes = metadata.capture_modes;
    if !modes.panorama
        && gain_map_length.is_none()
        && video_length.is_none()
        && metadata.title.is_none()
    {
        return None;
    }
    let mut attributes = String::new();
    if gain_map_length.is_some() {
        attributes.push_str(" hdrgm:Version=\"1.0\"");
    }
    if video_length.is_some() {
        attributes.push_str(
            " GCamera:MotionPhoto=\"1\" GCamera:MotionPhotoVersion=\"1\" \
             GCamera:MotionPhotoPresentationTimestampUs=\"500000\"",
        );
    }
    if modes.panorama {
        // A partial equirectangular sphere, as Google Camera panoramas are.
        let full_height = width / 2;
        let top = full_height.saturating_sub(height) / 2;
        attributes.push_str(&format!(
            " GPano:ProjectionType=\"equirectangular\" GPano:UsePanoramaViewer=\"True\" \
             GPano:CroppedAreaImageWidthPixels=\"{width}\" \
             GPano:CroppedAreaImageHeightPixels=\"{height}\" \
             GPano:FullPanoWidthPixels=\"{width}\" GPano:FullPanoHeightPixels=\"{full_height}\" \
             GPano:CroppedAreaLeftPixels=\"0\" GPano:CroppedAreaTopPixels=\"{top}\""
        ));
    }
    let mut directory = String::new();
    if let Some(title) = &metadata.title {
        directory.push_str(&format!(
            "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>",
            xml_text(title)
        ));
    }
    if gain_map_length.is_some() || video_length.is_some() {
        let item = |semantic: &str, mime: &str, length: Option<usize>| {
            let length = length
                .map(|length| format!(" Item:Length=\"{length}\" Item:Padding=\"0\""))
                .unwrap_or_default();
            format!(
                "<rdf:li rdf:parseType=\"Resource\"><Container:Item Item:Semantic=\"{semantic}\" \
                 Item:Mime=\"{mime}\"{length}/></rdf:li>"
            )
        };
        directory.push_str("<Container:Directory><rdf:Seq>");
        directory.push_str(&item("Primary", "image/jpeg", None));
        if let Some(length) = gain_map_length {
            directory.push_str(&item("GainMap", "image/jpeg", Some(length)));
        }
        if let Some(length) = video_length {
            directory.push_str(&item("MotionPhoto", "video/mp4", Some(length)));
        }
        directory.push_str("</rdf:Seq></Container:Directory>");
    }
    Some(format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\" xmlns:hdrgm=\"{NS_HDRGM}\" xmlns:GCamera=\"{NS_GCAMERA}\" \
         xmlns:GPano=\"{NS_GPANO}\" xmlns:Container=\"{NS_CONTAINER}\" xmlns:Item=\"{NS_ITEM}\" \
         xmlns:dc=\"{NS_DC}\"\
         {attributes}>{directory}</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n\
         <?xpacket end=\"w\"?>"
    ))
}

/// `text` as XML character data.
fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Seconds from 1904-01-01, the MP4 epoch, to 1970-01-01.
const MP4_EPOCH_TO_UNIX: i64 = 2_082_844_800;

/// Sets an MP4 or QuickTime file's creation and modification times
/// (`moov/mvhd`, ISO 14496-12, 8.2.2) to `unix` seconds, as a camera
/// writes them. Muxers stamp the time they ran, so a synthetic clip gets
/// the time its story needs this way.
pub fn set_mp4_creation_time(file: &mut [u8], unix: i64) -> Result<(), SyntheticError> {
    let missing = || SyntheticError::Encode("no moov/mvhd box".to_owned());
    let moov = find_box(file, b"moov").ok_or_else(missing)?;
    let mvhd = moov.start
        + find_box(&file[moov.clone()], b"mvhd")
            .ok_or_else(missing)?
            .start;
    let seconds = unix + MP4_EPOCH_TO_UNIX;
    // A full box: version and three bytes of flags, then both times.
    let times: Vec<u8> = match file.get(mvhd) {
        Some(0) => u32::try_from(seconds)
            .map_err(encode_error)?
            .to_be_bytes()
            .repeat(2),
        Some(1) => u64::try_from(seconds)
            .map_err(encode_error)?
            .to_be_bytes()
            .repeat(2),
        _ => return Err(missing()),
    };
    file.get_mut(mvhd + 4..mvhd + 4 + times.len())
        .ok_or_else(missing)?
        .copy_from_slice(&times);
    Ok(())
}

/// The content (after the header) of the first box of type `kind` among
/// the boxes that fill `boxes`.
fn find_box(boxes: &[u8], kind: &[u8; 4]) -> Option<std::ops::Range<usize>> {
    let mut start = 0;
    while let Some(header) = boxes.get(start..start + 8) {
        let (size, header_len) = match u32::from_be_bytes(header[..4].try_into().ok()?) {
            // To the end of the file.
            0 => (boxes.len() - start, 8),
            // A 64-bit size follows the type.
            1 => {
                let large = boxes.get(start + 8..start + 16)?;
                (
                    usize::try_from(u64::from_be_bytes(large.try_into().ok()?)).ok()?,
                    16,
                )
            }
            size => (size as usize, 8),
        };
        if size < header_len {
            return None;
        }
        if &header[4..8] == kind {
            return Some(start + header_len..start.saturating_add(size).min(boxes.len()));
        }
        start = start.checked_add(size)?;
    }
    None
}

/// A quarter-resolution grey gain map with its own `hdrgm` metadata.
fn gain_map_jpeg(width: u16, height: u16) -> Result<Vec<u8>, SyntheticError> {
    let (width, height) = ((width / 4).max(1), (height / 4).max(1));
    let pixels: Vec<u8> = (0..usize::from(height))
        .flat_map(|y| (0..usize::from(width)).map(move |x| ((x + y) % 64 + 96) as u8))
        .collect();
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
         xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description \
         xmlns:hdrgm=\"{NS_HDRGM}\" hdrgm:Version=\"1.0\" hdrgm:GainMapMin=\"0\" \
         hdrgm:GainMapMax=\"2\" hdrgm:Gamma=\"1\" hdrgm:OffsetSDR=\"0.015625\" \
         hdrgm:OffsetHDR=\"0.015625\" hdrgm:HDRCapacityMin=\"0\" hdrgm:HDRCapacityMax=\"2\" \
         hdrgm:BaseRenditionIsHDR=\"False\"/></rdf:RDF></x:xmpmeta>"
    );
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, 85);
    encoder
        .add_app_segment(
            1,
            [b"http://ns.adobe.com/xap/1.0/\0".as_slice(), xmp.as_bytes()].concat(),
        )
        .map_err(encode_error)?;
    encoder
        .encode(&pixels, width, height, ColorType::Luma)
        .map_err(encode_error)?;
    Ok(out)
}

/// MPF `APP2` payload (CIPA DC-007): big-endian TIFF header, an index IFD
/// with version, image count and two 16-byte `MPEntry` records. Sizes and the
/// gain map offset are patched once the primary is encoded.
const MPF_ENTRIES_AT: usize = 8 + 2 + 3 * 12 + 4;

fn mpf_segment() -> Vec<u8> {
    let mut data = b"MPF\0MM\0*".to_vec();
    data.extend_from_slice(&8_u32.to_be_bytes());
    data.extend_from_slice(&3_u16.to_be_bytes());
    // MPFVersion, UNDEFINED[4] "0100".
    data.extend_from_slice(&[0xB0, 0x00, 0, 7, 0, 0, 0, 4]);
    data.extend_from_slice(b"0100");
    // NumberOfImages, LONG[1] = 2.
    data.extend_from_slice(&[0xB0, 0x01, 0, 4, 0, 0, 0, 1, 0, 0, 0, 2]);
    // MPEntry, UNDEFINED[32] at MPF_ENTRIES_AT.
    data.extend_from_slice(&[0xB0, 0x02, 0, 7, 0, 0, 0, 32]);
    data.extend_from_slice(&(MPF_ENTRIES_AT as u32).to_be_bytes());
    // No next IFD.
    data.extend_from_slice(&0_u32.to_be_bytes());
    // Primary: baseline MP primary image, representative.
    data.extend_from_slice(&0x2003_0000_u32.to_be_bytes());
    data.extend_from_slice(&[0; 12]);
    // Gain map.
    data.extend_from_slice(&[0; 16]);
    data
}

fn patch_mpf(primary: &mut [u8], gain_map_length: usize) -> Result<(), SyntheticError> {
    let signature = b"MPF\0MM\0*";
    let tiff = primary
        .windows(signature.len())
        .position(|window| window == signature)
        .ok_or_else(|| encode_error("MPF segment missing"))?
        + 4;
    let primary_length = primary.len() as u32;
    let gain_map_offset = primary_length - tiff as u32;
    let entries = tiff + MPF_ENTRIES_AT;
    primary[entries + 4..entries + 8].copy_from_slice(&primary_length.to_be_bytes());
    primary[entries + 20..entries + 24].copy_from_slice(&(gain_map_length as u32).to_be_bytes());
    primary[entries + 24..entries + 28].copy_from_slice(&gain_map_offset.to_be_bytes());
    Ok(())
}
