// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Container walking: finds the EXIF and XMP blocks of JPEG, PNG, WebP and
//! JPEG XL files, the MPF image index, and checks that appended payloads
//! really exist. HEIF/AVIF items are the `heif` module's.
//!
//! Only metadata segments are read into memory, each bounded by its format
//! (JPEG segments are at most 64 KiB) or by [`MAX_METADATA_BLOCK`]; image
//! data is skipped with seeks.

use std::io::{self, Read, Seek, SeekFrom};

use super::xmp::ContainerItem;

/// XMP packet signature of a JPEG `APP1` segment (XMP part 3, 1.1.3).
const JPEG_XMP_SIGNATURE: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const JPEG_EXIF_SIGNATURE: &[u8] = b"Exif\0\0";
/// Multi-Picture Format `APP2` signature (CIPA DC-007).
const JPEG_MPF_SIGNATURE: &[u8] = b"MPF\0";
/// ISO 21496-1 gain map `APP2` signature, as written by libultrahdr.
const JPEG_ISO_GAIN_MAP_SIGNATURE: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const PNG_XMP_KEYWORD: &[u8] = b"XML:com.adobe.xmp";

/// PNG and WebP metadata chunks and JPEG XL metadata boxes (compressed or
/// not) larger than this are skipped, not read.
pub(super) const MAX_METADATA_BLOCK: u32 = 4 * 1024 * 1024;

/// The JPEG XL container's signature box (ISO/IEC 18181-2, 9.1).
const JXL_CONTAINER_SIGNATURE: &[u8] = b"\0\0\0\x0cJXL \r\n\x87\n";

/// What the segments of a JPEG primary image say before its scan data.
#[derive(Debug, Default)]
pub(super) struct JpegFacts {
    /// TIFF-structured EXIF, without the `Exif\0\0` prefix.
    pub(super) exif: Option<Vec<u8>>,
    pub(super) xmp: Option<Vec<u8>>,
    pub(super) iso_gain_map: bool,
    /// Images after the first in the MPF index, with absolute offsets.
    pub(super) mpf_secondary_images: Vec<FileRange>,
}

#[derive(Debug, Default)]
pub(super) struct PngFacts {
    pub(super) exif: Option<Vec<u8>>,
    pub(super) xmp: Option<Vec<u8>>,
}

/// `length` bytes of a file, from `offset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileRange {
    pub offset: u64,
    pub length: u64,
}

/// A GContainer directory item placed at its physical location.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TrailingItem<'a> {
    pub(super) semantic: &'a str,
    pub(super) offset: u64,
    pub(super) length: u64,
}

/// Walks the JPEG markers up to the first scan. A truncated file keeps
/// what was found before the end.
pub(super) fn scan_jpeg<R: Read + Seek>(reader: &mut R) -> io::Result<JpegFacts> {
    let mut facts = JpegFacts::default();
    tolerate_truncation(walk_jpeg(reader, &mut facts))?;
    Ok(facts)
}

fn tolerate_truncation(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(()),
        other => other,
    }
}

fn walk_jpeg<R: Read + Seek>(reader: &mut R, facts: &mut JpegFacts) -> io::Result<()> {
    let mut soi = [0; 2];
    reader.read_exact(&mut soi)?;
    if soi != [0xFF, 0xD8] {
        return Ok(());
    }
    loop {
        let mut byte = [0; 1];
        reader.read_exact(&mut byte)?;
        if byte[0] != 0xFF {
            // Not a marker: the stream is corrupt; keep what was found.
            return Ok(());
        }
        let mut marker = 0xFF;
        while marker == 0xFF {
            reader.read_exact(&mut byte)?;
            marker = byte[0];
        }
        match marker {
            // Start of scan or end of image: no metadata follows.
            0xDA | 0xD9 => return Ok(()),
            // Standalone markers carry no length.
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let mut length = [0; 2];
        reader.read_exact(&mut length)?;
        let payload_length = u64::from(u16::from_be_bytes(length)).saturating_sub(2);
        let payload_offset = reader.stream_position()?;
        match marker {
            0xE1 | 0xE2 => {
                let mut payload = vec![0; payload_length as usize];
                reader.read_exact(&mut payload)?;
                if marker == 0xE1 {
                    if facts.exif.is_none()
                        && let Some(exif) = payload.strip_prefix(JPEG_EXIF_SIGNATURE)
                    {
                        facts.exif = Some(exif.to_vec());
                    } else if facts.xmp.is_none()
                        && let Some(xmp) = payload.strip_prefix(JPEG_XMP_SIGNATURE)
                    {
                        facts.xmp = Some(xmp.to_vec());
                    }
                } else if let Some(mpf) = payload.strip_prefix(JPEG_MPF_SIGNATURE) {
                    let tiff_offset = payload_offset + JPEG_MPF_SIGNATURE.len() as u64;
                    facts.mpf_secondary_images = mpf_secondary_images(mpf, tiff_offset);
                } else if payload.starts_with(JPEG_ISO_GAIN_MAP_SIGNATURE) {
                    facts.iso_gain_map = true;
                }
            }
            _ => {
                reader.seek(SeekFrom::Start(payload_offset + payload_length))?;
            }
        }
    }
}

/// MPF index (CIPA DC-007 5.2): a TIFF header, an IFD with the `MPEntry`
/// tag (0xB002), and 16-byte entries whose offsets are relative to the TIFF
/// header. Entry 0 is the primary image itself.
fn mpf_secondary_images(tiff: &[u8], tiff_offset: u64) -> Vec<FileRange> {
    const MP_ENTRY: u16 = 0xB002;
    const MP_ENTRY_SIZE: usize = 16;

    let read_u16 = |data: &[u8], at: usize, little: bool| -> Option<u16> {
        let bytes: [u8; 2] = data.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let read_u32 = |data: &[u8], at: usize, little: bool| -> Option<u32> {
        let bytes: [u8; 4] = data.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };

    let parse = || -> Option<Vec<FileRange>> {
        let little = match tiff.get(0..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        let ifd = read_u32(tiff, 4, little)? as usize;
        let count = read_u16(tiff, ifd, little)? as usize;
        let entry = (0..count)
            .map(|index| ifd + 2 + index * 12)
            .find(|&at| read_u16(tiff, at, little) == Some(MP_ENTRY))?;
        let byte_count = read_u32(tiff, entry + 4, little)? as usize;
        let data_offset = read_u32(tiff, entry + 8, little)? as usize;
        let entries = tiff.get(data_offset..data_offset.checked_add(byte_count)?)?;
        Some(
            entries
                .chunks_exact(MP_ENTRY_SIZE)
                .skip(1)
                .filter_map(|entry| {
                    let length = u64::from(read_u32(entry, 4, little)?);
                    let offset = u64::from(read_u32(entry, 8, little)?);
                    (length > 0 && offset > 0).then_some(FileRange {
                        offset: tiff_offset + offset,
                        length,
                    })
                })
                .collect(),
        )
    };
    parse().unwrap_or_default()
}

/// Walks PNG chunks for `eXIf` and the XMP `iTXt` chunk. A truncated file
/// keeps what was found before the end.
pub(super) fn scan_png<R: Read + Seek>(reader: &mut R) -> io::Result<PngFacts> {
    let mut facts = PngFacts::default();
    tolerate_truncation(walk_png(reader, &mut facts))?;
    Ok(facts)
}

fn walk_png<R: Read + Seek>(reader: &mut R, facts: &mut PngFacts) -> io::Result<()> {
    let mut signature = [0; 8];
    reader.read_exact(&mut signature)?;
    if signature != PNG_SIGNATURE {
        return Ok(());
    }
    loop {
        let mut header = [0; 8];
        reader.read_exact(&mut header)?;
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let kind = &header[4..8];
        if kind == b"IEND" {
            return Ok(());
        }
        let wanted =
            (kind == b"eXIf" && facts.exif.is_none()) || (kind == b"iTXt" && facts.xmp.is_none());
        if wanted && length <= MAX_METADATA_BLOCK {
            let mut data = vec![0; length as usize];
            reader.read_exact(&mut data)?;
            if kind == b"eXIf" {
                facts.exif = Some(data);
            } else {
                facts.xmp = png_xmp(&data);
            }
            // Skip the CRC.
            reader.seek(SeekFrom::Current(4))?;
        } else {
            reader.seek(SeekFrom::Current(i64::from(length) + 4))?;
        }
    }
}

/// `iTXt`: keyword, NUL, compression flag, method, language, NUL,
/// translated keyword, NUL, text. Only uncompressed XMP is read.
fn png_xmp(data: &[u8]) -> Option<Vec<u8>> {
    let rest = data.strip_prefix(PNG_XMP_KEYWORD)?.strip_prefix(b"\0")?;
    let (&compressed, rest) = rest.split_first()?;
    if compressed != 0 {
        return None;
    }
    let rest = rest.get(1..)?;
    let language_end = rest.iter().position(|&byte| byte == 0)?;
    let rest = &rest[language_end + 1..];
    let translated_end = rest.iter().position(|&byte| byte == 0)?;
    Some(rest[translated_end + 1..].to_vec())
}

/// The metadata boxes of a JPEG XL container.
#[derive(Debug, Default)]
pub(crate) struct JxlFacts {
    /// The TIFF structure of its `Exif` box.
    pub(crate) exif: Option<Vec<u8>>,
    /// Its `xml ` box: an XMP packet.
    pub(crate) xmp: Option<Vec<u8>>,
}

/// Walks the boxes of a JPEG XL container for its `Exif` box and its `xml `
/// box (XMP), each stored as it is or Brotli-compressed in a `brob` box (as
/// `cjxl` stores both by default), and each the first of its kind. A bare
/// codestream has no boxes, so neither. A truncated file keeps what was
/// found before the end.
pub(crate) fn scan_jxl<R: Read + Seek>(reader: &mut R) -> io::Result<JxlFacts> {
    let mut facts = JxlFacts::default();
    tolerate_truncation(walk_jxl(reader, &mut facts))?;
    Ok(facts)
}

fn walk_jxl<R: Read + Seek>(reader: &mut R, facts: &mut JxlFacts) -> io::Result<()> {
    let mut signature = [0; 12];
    reader.read_exact(&mut signature)?;
    if signature != JXL_CONTAINER_SIGNATURE {
        return Ok(());
    }
    while facts.exif.is_none() || facts.xmp.is_none() {
        let mut header = [0; 8];
        reader.read_exact(&mut header)?;
        let mut kind = [header[4], header[5], header[6], header[7]];
        // ISO/IEC 14496-12 box sizes: 1 means a 64-bit size follows, 0 a box
        // up to the end of the file (the codestream, never metadata).
        let size = match u32::from_be_bytes([header[0], header[1], header[2], header[3]]) {
            0 => return Ok(()),
            1 => {
                let mut large = [0; 8];
                reader.read_exact(&mut large)?;
                u64::from_be_bytes(large).checked_sub(16)
            }
            size => u64::from(size).checked_sub(8),
        };
        let start = reader.stream_position()?;
        let Some((length, end)) = size.and_then(|size| Some((size, start.checked_add(size)?)))
        else {
            // A box smaller than its header, or past any file: corrupt.
            return Ok(());
        };
        // A `brob` box names the type of the box it compresses first.
        let compressed = &kind == b"brob" && length >= 4;
        if compressed {
            reader.read_exact(&mut kind)?;
        }
        let slot = match &kind {
            b"Exif" => Some(&mut facts.exif),
            b"xml " => Some(&mut facts.xmp),
            _ => None,
        };
        if let Some(slot) = slot
            && slot.is_none()
            && length <= u64::from(MAX_METADATA_BLOCK)
        {
            let length = end - reader.stream_position()?;
            let data = read_up_to(reader, length)?.and_then(|data| {
                if compressed {
                    decompress_brotli(&data)
                } else {
                    Some(data)
                }
            });
            *slot = if &kind == b"Exif" {
                data.and_then(jxl_exif)
            } else {
                data
            };
        }
        reader.seek(SeekFrom::Start(end))?;
    }
    Ok(())
}

/// The TIFF structure in an `Exif` box's content: the offset of the TIFF
/// header (usually 0), then the EXIF block.
fn jxl_exif(data: Vec<u8>) -> Option<Vec<u8>> {
    let offset = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
    Some(data.get(offset.checked_add(4)?..)?.to_vec())
}

/// A Brotli stream (RFC 7932) of at most [`MAX_METADATA_BLOCK`] bytes once
/// decompressed, or `None`. Large-window streams (windows up to 1 GiB, an
/// extension the decoder accepts by default) are refused: JPEG XL boxes
/// are RFC 7932 streams, whose windows are at most 16 MiB.
pub(super) fn decompress_brotli(compressed: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = brotli_decompressor::Decompressor::new(compressed, 4096);
    if !decoder.set_parameter(
        brotli_decompressor::BrotliDecoderParameter::BROTLI_DECODER_PARAM_LARGE_WINDOW,
        0,
    ) {
        return None;
    }
    let mut plain = Vec::new();
    decoder
        .take(u64::from(MAX_METADATA_BLOCK) + 1)
        .read_to_end(&mut plain)
        .ok()?;
    (plain.len() <= MAX_METADATA_BLOCK as usize).then_some(plain)
}

/// The metadata chunks of a WebP file.
#[derive(Debug, Default)]
pub(super) struct WebpFacts {
    /// Its `EXIF` chunk: a TIFF structure.
    pub(super) exif: Option<Vec<u8>>,
    /// Its `XMP ` chunk: an XMP packet.
    pub(super) xmp: Option<Vec<u8>>,
}

/// Walks the chunks of a WebP file (RIFF) for its `EXIF` and `XMP ` chunks,
/// each the first of its kind. A truncated file keeps what was found
/// before the end.
pub(super) fn scan_webp<R: Read + Seek>(reader: &mut R) -> io::Result<WebpFacts> {
    let mut facts = WebpFacts::default();
    tolerate_truncation(walk_webp(reader, &mut facts))?;
    Ok(facts)
}

fn walk_webp<R: Read + Seek>(reader: &mut R, facts: &mut WebpFacts) -> io::Result<()> {
    let mut header = [0; 12];
    reader.read_exact(&mut header)?;
    if &header[..4] != b"RIFF" || &header[8..] != b"WEBP" {
        return Ok(());
    }
    while facts.exif.is_none() || facts.xmp.is_none() {
        let mut chunk = [0; 8];
        reader.read_exact(&mut chunk)?;
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let slot = match &chunk[..4] {
            b"EXIF" => Some(&mut facts.exif),
            b"XMP " => Some(&mut facts.xmp),
            _ => None,
        };
        // Chunks are padded to an even size.
        let padding = i64::from(size % 2);
        if let Some(slot) = slot
            && slot.is_none()
            && size <= MAX_METADATA_BLOCK
        {
            *slot = read_up_to(reader, u64::from(size))?;
            reader.seek(SeekFrom::Current(padding))?;
        } else {
            reader.seek(SeekFrom::Current(i64::from(size) + padding))?;
        }
    }
    Ok(())
}

/// The next `length` bytes, or `None` if the file ends before them. Memory
/// grows with the bytes read, never with a length the file claims.
pub(super) fn read_up_to<R: Read>(reader: &mut R, length: u64) -> io::Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    reader.take(length).read_to_end(&mut data)?;
    Ok((data.len() as u64 == length).then_some(data))
}

/// Places GContainer directory items: everything after the primary item is
/// appended to the file in directory order, each item followed by its
/// padding, so the items are located by walking back from the end.
pub(super) fn locate_items(items: &[ContainerItem], file_len: u64) -> Vec<TrailingItem<'_>> {
    let mut located = Vec::new();
    let mut cursor = file_len;
    for item in items.iter().skip(1).rev() {
        let Some(start) = (item.length > 0)
            .then(|| cursor.checked_sub(item.padding)?.checked_sub(item.length))
            .flatten()
        else {
            break;
        };
        located.push(TrailingItem {
            semantic: &item.semantic,
            offset: start,
            length: item.length,
        });
        cursor = start;
    }
    located.reverse();
    located
}

/// Whether a JPEG stream (SOI followed by a marker) starts at `offset`.
pub(super) fn is_jpeg_at<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    length: u64,
) -> io::Result<bool> {
    Ok(length >= 4 && read_at::<_, 3>(reader, offset)? == Some([0xFF, 0xD8, 0xFF]))
}

/// Whether an ISO BMFF file (an `ftyp` box first) starts at `offset`.
pub(super) fn is_mp4_at<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    length: u64,
) -> io::Result<bool> {
    Ok(length >= 8 && read_at::<_, 4>(reader, offset + 4)? == Some(*b"ftyp"))
}

fn read_at<R: Read + Seek, const N: usize>(
    reader: &mut R,
    offset: u64,
) -> io::Result<Option<[u8; N]>> {
    reader.seek(SeekFrom::Start(offset))?;
    let mut bytes = [0; N];
    match reader.read_exact(&mut bytes) {
        Ok(()) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(error),
    }
}
