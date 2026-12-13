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
//! [`video_clip`] writes test-pattern videos with sound, with GStreamer,
//! and [`phone_movie_metadata`] the movie metadata phones add to them.
//!
//! [`read_photo_metadata`]: crate::metadata::read_photo_metadata

use std::io::{Cursor, Write};

mod clips;
#[cfg(test)]
pub(crate) use clips::with_timed_metadata;
pub use clips::{CLIP_RATE, Clip, phone_movie_metadata, video_clip};

use exif::{Context, Field, In, Rational, Tag, Value};
use jpeg_encoder::{ColorType, Encoder};

use crate::export::{exif_date_time, gps_fields, hundredths, offset_text, user_comment, xml_text};
use crate::metadata::xmp::{
    NS_CONTAINER, NS_DC, NS_EXIF, NS_GCAMERA, NS_GPANO, NS_HDRGM, NS_ITEM, SPECIAL_TYPE_PREFIX,
};
use crate::metadata::{CaptureModes, CaptureTime, ImageFormat, Orientation, PhotoMetadata};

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

/// When every [`format_samples`] photo that carries EXIF was taken.
pub const SAMPLE_CAPTURED: CaptureTime = CaptureTime {
    year: 2024,
    month: 7,
    day: 14,
    hour: 18,
    minute: 30,
    second: 5,
    nanosecond: 0,
    utc_offset_minutes: Some(120),
};

/// One photo in a format Glister imports (see [`format_samples`]).
#[derive(Clone, Debug)]
pub struct FormatSample {
    /// The file name's extension.
    pub extension: &'static str,
    pub format: ImageFormat,
    /// Its displayed size: 64 × 128 when it states the quarter turn,
    /// else 128 × 64.
    pub displayed: (u32, u32),
    /// Whether it states [`SAMPLE_CAPTURED`] and the quarter turn: it
    /// carries EXIF.
    pub exif: bool,
    pub bytes: Vec<u8>,
}

/// One small photo in each format Glister imports: 128 × 64 pixels, the
/// left half red and the right half blue, taken at [`SAMPLE_CAPTURED`] and
/// displayed a quarter turn clockwise (red on top) when the format carries
/// EXIF; BMP and GIF carry none.
///
/// JPEG, PNG, TIFF and BMP are written here. The others were made once from
/// the JPEG with ImageMagick 7.1 (libwebp, libheif with x265 and aom) and
/// ffmpeg 8 (libjxl), which turn the EXIF orientation into the HEIF `irot`
/// and the JPEG XL codestream's orientation:
///
/// ```sh
/// magick photo.jpg photo.webp; magick photo.jpg photo.heic
/// magick photo.jpg photo.avif
/// magick photo.jpg \( photo.jpg -negate \) -set delay 50 -loop 0 photo.gif
/// ffmpeg -noautorotate -i photo.jpg -c:v libjxl -distance 1 photo.jxl
/// ```
///
/// The GIF's second frame is the first one's negative, so a decoder that
/// shows it is caught. ffmpeg writes the EXIF directory
/// pointers with the TIFF `IFD` type, which EXIF readers rejected then, so
/// the JPEG XL's `brob` box was replaced by one holding the JPEG's own
/// EXIF block, Brotli-compressed as `cjxl` stores it. (Glister now reads
/// that type; ffmpeg's own output is a metadata test fixture.)
pub fn format_samples() -> Result<Vec<FormatSample>, SyntheticError> {
    let (width, height) = (128, 64);
    let rgb: Vec<u8> = (0..width * height)
        .flat_map(|index| {
            if index % width < width / 2 {
                [220, 30, 30]
            } else {
                [30, 30, 220]
            }
        })
        .collect();
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width,
        height,
        orientation: Orientation::Rotate90,
        captured: Some(SAMPLE_CAPTURED),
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
    let sample = |extension, format, exif, bytes| FormatSample {
        extension,
        format,
        displayed: if exif {
            (height, width)
        } else {
            (width, height)
        },
        exif,
        bytes,
    };
    Ok(vec![
        sample(
            "jpg",
            ImageFormat::Jpeg,
            true,
            jpeg(&rgb, width as u16, height as u16, &metadata, None)?,
        ),
        sample(
            "png",
            ImageFormat::Png,
            true,
            png(&rgb, width, height, &metadata)?,
        ),
        sample(
            "tif",
            ImageFormat::Tiff,
            true,
            tiff(&rgb, width, height, &metadata)?,
        ),
        sample("bmp", ImageFormat::Bmp, false, bmp(&rgb, width, height)),
        sample(
            "webp",
            ImageFormat::Webp,
            true,
            include_bytes!("synthetic/photo.webp").to_vec(),
        ),
        sample(
            "heic",
            ImageFormat::Heif,
            true,
            include_bytes!("synthetic/photo.heic").to_vec(),
        ),
        sample(
            "avif",
            ImageFormat::Avif,
            true,
            include_bytes!("synthetic/photo.avif").to_vec(),
        ),
        sample(
            "jxl",
            ImageFormat::Jxl,
            true,
            include_bytes!("synthetic/photo.jxl").to_vec(),
        ),
        sample(
            "gif",
            ImageFormat::Gif,
            false,
            include_bytes!("synthetic/photo.gif").to_vec(),
        ),
    ])
}

/// An uncompressed 24-bit BMP (`BITMAPINFOHEADER`) from RGB8 pixels.
fn bmp(rgb: &[u8], width: u32, height: u32) -> Vec<u8> {
    const HEADERS: u32 = 14 + 40;
    // Rows are stored bottom-up, in BGR order, padded to 4 bytes.
    let row = (width * 3).next_multiple_of(4);
    let file_size = HEADERS + row * height;
    let mut out = Vec::with_capacity(file_size as usize);
    out.extend_from_slice(b"BM");
    for value in [file_size, 0, HEADERS, 40, width, height] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    // One plane, 24 bits a pixel, then no compression and default fields.
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for line in rgb.chunks_exact(width as usize * 3).rev() {
        for pixel in line.chunks_exact(3) {
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
        out.resize(out.len() + (row - width * 3) as usize, 0);
    }
    out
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
    let rational = hundredths;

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
    if let Some(description) = &metadata.image_description {
        fields.push(field(Tag::ImageDescription, ascii(description)));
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
        fields.extend(
            gps_fields(gps)
                .into_iter()
                .map(|(tag, value)| field(tag, value)),
        );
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
        && !modes.night
        && !modes.portrait
        && !modes.screenshot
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
    // Google Camera's mode list; the screenshot comment as macOS writes it.
    let special_types: Vec<_> = [(modes.night, "NIGHT"), (modes.portrait, "PORTRAIT")]
        .into_iter()
        .filter(|(present, _)| *present)
        .map(|(_, special_type)| format!("<rdf:li>{SPECIAL_TYPE_PREFIX}{special_type}</rdf:li>"))
        .collect();
    if !special_types.is_empty() {
        directory.push_str(&format!(
            "<GCamera:SpecialTypeID><rdf:Bag>{}</rdf:Bag></GCamera:SpecialTypeID>",
            special_types.concat()
        ));
    }
    if modes.screenshot {
        directory.push_str(
            "<exif:UserComment><rdf:Alt><rdf:li xml:lang=\"x-default\">Screenshot</rdf:li>\
             </rdf:Alt></exif:UserComment>",
        );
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
         xmlns:dc=\"{NS_DC}\" xmlns:exif=\"{NS_EXIF}\"\
         {attributes}>{directory}</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n\
         <?xpacket end=\"w\"?>"
    ))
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

/// The segments of a JPEG before its first scan, for tests that check what
/// a file carries: each marker (the byte after `0xFF`) with its payload.
/// Stops at the first scan, or at a malformed segment.
pub fn jpeg_segments(jpeg: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut segments = Vec::new();
    let mut at = 2;
    while let Some(&[0xFF, marker, high, low]) = jpeg.get(at..at + 4) {
        let length = usize::from(u16::from_be_bytes([high, low]));
        let Some(payload) = jpeg.get(at + 4..at + 2 + length) else {
            break;
        };
        segments.push((marker, payload.to_vec()));
        // Start of scan: entropy-coded data follows.
        if marker == 0xDA {
            break;
        }
        at += 2 + length;
    }
    segments
}

/// The tags of the first directory (IFD0) of a TIFF structure, such as an
/// EXIF block, read from its bytes alone.
pub fn ifd0_tags(tiff: &[u8]) -> Vec<u16> {
    let little_endian = tiff.starts_with(b"II");
    let u16_at = |at: usize| {
        tiff.get(at..at + 2).map(|bytes| {
            let bytes = [bytes[0], bytes[1]];
            if little_endian {
                u16::from_le_bytes(bytes)
            } else {
                u16::from_be_bytes(bytes)
            }
        })
    };
    let Some(offset) = tiff.get(4..8).map(|bytes| {
        let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if little_endian {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    }) else {
        return Vec::new();
    };
    let offset = offset as usize;
    let count = u16_at(offset).unwrap_or(0);
    (0..usize::from(count))
        .filter_map(|entry| u16_at(offset + 2 + entry * 12))
        .collect()
}
