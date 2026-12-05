// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! HEIF/AVIF item properties, XMP in WebP, HEIF/AVIF and JPEG XL, and EXIF
//! pointers of TIFF's `IFD` type (#67).
//!
//! The fixtures beside this file are synthetic, made once from a generated
//! gradient or flat colour and an XMP packet (`dc:title` "Synthetic",
//! `photoshop:DateCreated` 2001-02-03T04:05:06):
//!
//! ```sh
//! magick -size 61x37 gradient:red-blue -profile title.xmp clap.heic  # 1,059 bytes
//! magick -size 61x37 xc:red -profile title.xmp x.jpg
//! cjxl x.jpg xmp.jxl                                                 # 589 bytes
//! ffmpeg -noautorotate -i photo.jpg -c:v libjxl -distance 1 ffmpeg.jxl  # 472 bytes
//! ```
//!
//! libheif (1.23, x265) pads `clap.heic` to 64 × 64 and crops it back with a
//! `clap` property; `cjxl` stores the XMP Brotli-compressed (`brob`); for
//! `ffmpeg.jxl`, `photo.jpg` is the WebP format sample turned into a JPEG by
//! ImageMagick, and ffmpeg 8 writes its EXIF IFD pointer with the `IFD` type.

use std::io::Cursor;

use super::*;
use crate::metadata::heif::{HeifFacts, scan_heif};

const CLAP_HEIC: &[u8] = include_bytes!("clap.heic");
const XMP_JXL: &[u8] = include_bytes!("xmp.jxl");
const FFMPEG_JXL: &[u8] = include_bytes!("ffmpeg.jxl");

/// The date the fixtures' XMP states.
fn fixture_date() -> Option<CaptureTime> {
    xmp::parse_date_time("2001-02-03T04:05:06")
}

/// An XMP packet with a title and an `exif:DateTimeOriginal`.
fn packet(title: &str, date: &str) -> Vec<u8> {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:dc="{NS_DC}" xmlns:exif="{NS_EXIF}" exif:DateTimeOriginal="{date}">
        <dc:title><rdf:Alt><rdf:li xml:lang="x-default">{title}</rdf:li></rdf:Alt></dc:title>
        </rdf:Description></rdf:RDF></x:xmpmeta>"#,
        NS_DC = xmp::NS_DC,
        NS_EXIF = xmp::NS_EXIF,
    )
    .into_bytes()
}

fn bx(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
    let mut boxed = ((content.len() + 8) as u32).to_be_bytes().to_vec();
    boxed.extend_from_slice(kind);
    boxed.extend_from_slice(content);
    boxed
}

fn full_box(kind: &[u8; 4], version: u8, content: &[u8]) -> Vec<u8> {
    bx(kind, &[&[version, 0, 0, 0][..], content].concat())
}

fn ispe(width: u32, height: u32) -> Vec<u8> {
    full_box(
        b"ispe",
        0,
        &[width.to_be_bytes(), height.to_be_bytes()].concat(),
    )
}

/// A centred clean aperture of `width` and `height` fractions.
fn clap(width: (u32, u32), height: (u32, u32)) -> Vec<u8> {
    let fields = [width.0, width.1, height.0, height.1, 0, 1, 0, 1];
    bx(b"clap", &fields.map(u32::to_be_bytes).concat())
}

fn irot(quarter_turns: u8) -> Vec<u8> {
    bx(b"irot", &[quarter_turns])
}

/// An image item and the 1-based indices of its properties, in order.
struct Item {
    id: u16,
    kind: [u8; 4],
    properties: Vec<u8>,
}

/// An XMP item, stored in `idat`, and the item it describes (`cdsc`).
struct XmpItem {
    id: u16,
    describes: Option<u16>,
    packet: Vec<u8>,
}

/// A HEIC file whose primary item is the first of `items`. It has no
/// coded data: only its metadata is read.
fn heic(properties: &[Vec<u8>], items: &[Item], xmp_items: &[XmpItem]) -> Vec<u8> {
    let mut infos = Vec::new();
    for item in items {
        let content = [&item.id.to_be_bytes()[..], &[0, 0], &item.kind, b"\0"].concat();
        infos.extend(full_box(b"infe", 2, &content));
    }
    for item in xmp_items {
        let content = [
            &item.id.to_be_bytes()[..],
            &[0, 0],
            b"mime\0application/rdf+xml\0",
        ]
        .concat();
        infos.extend(full_box(b"infe", 2, &content));
    }
    let count = (items.len() + xmp_items.len()) as u16;
    let iinf = full_box(b"iinf", 0, &[&count.to_be_bytes()[..], &infos].concat());

    // Version 1: 4-byte offsets and lengths, no base offset, no index.
    let mut locations = vec![0x44, 0x00];
    locations.extend((xmp_items.len() as u16).to_be_bytes());
    let mut idat = Vec::new();
    let mut references = Vec::new();
    for item in xmp_items {
        locations.extend(item.id.to_be_bytes());
        // Construction method 1 (`idat`), this file, one extent.
        locations.extend([0, 1, 0, 0, 0, 1]);
        locations.extend((idat.len() as u32).to_be_bytes());
        locations.extend((item.packet.len() as u32).to_be_bytes());
        idat.extend(&item.packet);
        if let Some(described) = item.describes {
            let reference = [item.id.to_be_bytes(), 1u16.to_be_bytes()];
            references.extend(bx(
                b"cdsc",
                &[&reference.concat()[..], &described.to_be_bytes()].concat(),
            ));
        }
    }

    let mut associations = (items.len() as u32).to_be_bytes().to_vec();
    for item in items {
        associations.extend(item.id.to_be_bytes());
        associations.push(item.properties.len() as u8);
        associations.extend(&item.properties);
    }
    let iprp = bx(
        b"iprp",
        &[
            bx(b"ipco", &properties.concat()),
            full_box(b"ipma", 0, &associations),
        ]
        .concat(),
    );
    let hdlr = full_box(b"hdlr", 0, &[&[0; 4][..], b"pict", &[0; 13]].concat());
    let meta = full_box(
        b"meta",
        0,
        &[
            hdlr,
            full_box(b"pitm", 0, &items[0].id.to_be_bytes()),
            iinf,
            full_box(b"iloc", 1, &locations),
            full_box(b"iref", 0, &references),
            iprp,
            bx(b"idat", &idat),
        ]
        .concat(),
    );
    [bx(b"ftyp", b"heic\0\0\0\0mif1heic"), meta].concat()
}

fn read(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PhotoMetadata {
    read_photo_metadata(&write_fixture(dir, name, bytes)).expect(name)
}

/// libheif's padding is cropped back, and the XMP item gives the title and,
/// without EXIF, the date.
#[test]
fn a_heic_clean_aperture_crops_its_size_and_its_xmp_is_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let read = read(&dir, "clap.heic", CLAP_HEIC);
    assert_eq!(
        read,
        PhotoMetadata {
            width: 61,
            height: 37,
            captured: fixture_date(),
            title: Some("Synthetic".into()),
            ..bare_metadata(ImageFormat::Heif)
        }
    );
}

/// The primary item's own properties count, in their order: a larger
/// auxiliary image does not, and the clean aperture applies before the
/// quarter turn. The XMP item describing the primary item wins over one
/// describing another item.
#[test]
fn heif_facts_are_the_primary_items() {
    let file = heic(
        &[
            ispe(64, 48),
            clap((61, 1), (37, 1)),
            irot(1),
            ispe(400, 400),
        ],
        &[
            Item {
                id: 1,
                kind: *b"hvc1",
                properties: vec![1, 2, 3],
            },
            Item {
                id: 2,
                kind: *b"hvc1",
                properties: vec![4],
            },
        ],
        &[
            XmpItem {
                id: 3,
                describes: Some(2),
                packet: packet("Gain map", "2010-01-01T00:00:00"),
            },
            XmpItem {
                id: 4,
                describes: Some(1),
                packet: packet("Primary", "2011-01-01T00:00:00"),
            },
        ],
    );
    let dir = tempfile::tempdir().expect("temp dir");
    let read = read(&dir, "a.heic", &file);
    assert_eq!(
        (read.display_size(), read.title.as_deref(), read.captured),
        (
            (37, 61),
            Some("Primary"),
            xmp::parse_date_time("2011-01-01T00:00:00")
        )
    );
}

/// A phone's tiled HEIC: the primary item is a `grid` whose `ispe` is the
/// whole picture, turned by its `irot`; the tiles have their own. An XMP
/// item that describes no item describes the file.
#[test]
fn a_tiled_heic_reads_its_grid_size() {
    let tile = |id| Item {
        id,
        kind: *b"hvc1",
        properties: vec![2],
    };
    let file = heic(
        &[ispe(4032, 3024), ispe(512, 512), irot(3)],
        &[
            Item {
                id: 1,
                kind: *b"grid",
                properties: vec![1, 3],
            },
            tile(2),
            tile(3),
            tile(4),
        ],
        &[XmpItem {
            id: 5,
            describes: None,
            packet: packet("File", "2012-01-01T00:00:00"),
        }],
    );
    assert_eq!(
        scan_heif(&mut Cursor::new(&file)).expect("in memory"),
        HeifFacts {
            size: Some((3024, 4032)),
            xmp: Some(packet("File", "2012-01-01T00:00:00")),
        }
    );
}

/// A clean aperture that rounds to nothing, exceeds the image or divides
/// by zero is ignored; a primary item without `ispe` leaves the size to
/// `imagesize`.
#[test]
fn invalid_heif_properties_keep_the_coded_size() {
    let primary = |properties: Vec<u8>| Item {
        id: 1,
        kind: *b"hvc1",
        properties,
    };
    for invalid in [
        clap((61, 0), (37, 1)),
        clap((65, 1), (37, 1)),
        clap((0, 1), (37, 1)),
        clap((61, 1), (49, 1)),
        bx(b"clap", &[0; 12]),
    ] {
        let file = heic(&[ispe(64, 48), invalid], &[primary(vec![1, 2])], &[]);
        let facts = scan_heif(&mut Cursor::new(&file)).expect("in memory");
        assert_eq!(facts.size, Some((64, 48)));
    }
    let file = heic(&[irot(1)], &[primary(vec![1])], &[]);
    assert_eq!(
        scan_heif(&mut Cursor::new(&file)).expect("in memory").size,
        None
    );
}

/// Every truncation and every single-byte change of a HEIF file yields
/// facts or none, never a panic or an error.
#[test]
fn truncated_or_corrupt_heif_never_panics() {
    let synthetic = heic(
        &[ispe(64, 48), clap((61, 1), (37, 1)), irot(1)],
        &[Item {
            id: 1,
            kind: *b"hvc1",
            properties: vec![1, 2, 3],
        }],
        &[XmpItem {
            id: 2,
            describes: Some(1),
            packet: packet("Primary", "2011-01-01T00:00:00"),
        }],
    );
    for file in [synthetic.as_slice(), CLAP_HEIC] {
        for length in 0..file.len() {
            scan_heif(&mut Cursor::new(&file[..length])).expect("truncated");
        }
        let mut changed = file.to_vec();
        for at in 0..file.len() {
            for byte in [0x00, 0x01, 0x7F, 0x80, 0xFF] {
                changed[at] = byte;
                scan_heif(&mut Cursor::new(&changed)).expect("changed");
            }
            changed[at] = file[at];
        }
    }
}

/// WebP's `XMP ` chunk: the title, and the date only when EXIF has none,
/// as for JPEG.
#[test]
fn a_webp_xmp_chunk_is_read_after_its_exif() {
    let dir = tempfile::tempdir().expect("temp dir");
    let xmp = packet("Beach", "2010-01-01T00:00:00");
    let exif = exif_block(&full_metadata());
    let both = read(
        &dir,
        "both.webp",
        &webp(&[(b"EXIF", &exif), (b"XMP ", &xmp)]),
    );
    assert_eq!(
        (both.captured, both.title.as_deref()),
        (full_metadata().captured, Some("Beach"))
    );
    let alone = read(&dir, "xmp.webp", &webp(&[(b"XMP ", &xmp)]));
    assert_eq!(
        (alone.captured, alone.title.as_deref()),
        (xmp::parse_date_time("2010-01-01T00:00:00"), Some("Beach"))
    );
}

/// JPEG XL's `xml ` box, Brotli-compressed as `cjxl` stores it, or stored
/// as it is.
#[test]
fn a_jpeg_xl_xml_box_is_read_compressed_or_stored() {
    let dir = tempfile::tempdir().expect("temp dir");
    let compressed = read(&dir, "xmp.jxl", XMP_JXL);
    assert_eq!(
        (compressed.captured, compressed.title.as_deref()),
        (fixture_date(), Some("Synthetic"))
    );

    // The format sample, with an `xml ` box after its `ftyp` box.
    let sample = synthetic::format_samples()
        .expect("samples")
        .into_iter()
        .find(|sample| sample.format == ImageFormat::Jxl)
        .expect("JPEG XL sample");
    assert_eq!(&sample.bytes[16..20], b"ftyp");
    let ftyp_size = u32::from_be_bytes(sample.bytes[12..16].try_into().expect("4 bytes"));
    let ftyp_end = 12 + ftyp_size as usize;
    let xmp = packet("Stored", "2010-01-01T00:00:00");
    let stored = [
        &sample.bytes[..ftyp_end],
        &bx(b"xml ", &xmp),
        &sample.bytes[ftyp_end..],
    ]
    .concat();
    let stored = read(&dir, "stored.jxl", &stored);
    // The EXIF date wins.
    assert_eq!(
        (stored.captured, stored.title.as_deref()),
        (Some(synthetic::SAMPLE_CAPTURED), Some("Stored"))
    );
}

/// ffmpeg writes the EXIF IFD pointer with TIFF's `IFD` type; read as the
/// `LONG` it stands for, the date comes back.
#[test]
fn an_ffmpeg_jpeg_xl_keeps_its_date() {
    let dir = tempfile::tempdir().expect("temp dir");
    let read = read(&dir, "ffmpeg.jxl", FFMPEG_JXL);
    assert_eq!(
        (read.format, read.captured),
        (ImageFormat::Jxl, Some(synthetic::SAMPLE_CAPTURED))
    );
}

/// The EXIF block of [`full_metadata`] with its EXIF and GPS pointers
/// given the `IFD` type reads whole; kamadak-exif alone loses both IFDs.
/// Truncations of it never panic.
#[test]
fn ifd_typed_pointers_read_as_longs() {
    let mut block = exif_block(&full_metadata());
    let little = block.starts_with(b"II");
    let u16_at = |block: &[u8], at: usize| {
        let bytes = [block[at], block[at + 1]];
        if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        }
    };
    let ifd0 = {
        let bytes = [block[4], block[5], block[6], block[7]];
        (if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }) as usize
    };
    let mut changed = 0;
    for index in 0..usize::from(u16_at(&block, ifd0)) {
        let entry = ifd0 + 2 + index * 12;
        if matches!(u16_at(&block, entry), 0x8769 | 0x8825) {
            let ifd_type = if little {
                13u16.to_le_bytes()
            } else {
                13u16.to_be_bytes()
            };
            block[entry + 2..entry + 4].copy_from_slice(&ifd_type);
            changed += 1;
        }
    }
    assert_eq!(changed, 2);

    let unaided = exif::Reader::new()
        .continue_on_error(true)
        .read_raw(block.clone())
        .or_else(|error| error.distill_partial_result(|_| {}))
        .expect("IFD0");
    assert!(
        unaided
            .get_field(Tag::DateTimeOriginal, In::PRIMARY)
            .is_none()
    );

    let mut read = bare_metadata(ImageFormat::Jpeg);
    apply_exif(&mut read, &parse_exif(block.clone()).expect("EXIF"));
    assert_eq!(read.captured, full_metadata().captured);
    assert_eq!(
        read.gps,
        parse_exif(exif_block(&full_metadata())).and_then(|exif| gps_position(&exif))
    );
    assert!(read.gps.is_some());

    for length in 0..block.len() {
        let _ = parse_exif(block[..length].to_vec());
    }
}

/// An XMP extent outside any file (an offset the kernel refuses to seek
/// to) is no XMP; the primary item's size is still read.
#[test]
fn an_xmp_extent_outside_the_file_keeps_the_size() {
    let file = heic(
        &[ispe(64, 48), clap((61, 1), (37, 1))],
        &[Item {
            id: 1,
            kind: *b"hvc1",
            properties: vec![1, 2],
        }],
        &[XmpItem {
            id: 2,
            describes: Some(1),
            packet: packet("Primary", "2011-01-01T00:00:00"),
        }],
    );
    // Version 1, 8-byte offsets, 4-byte lengths: item 2 in this file
    // (construction method 0), one extent past `i64::MAX`.
    let mut locations = vec![0x84, 0x00, 0, 1, 0, 2, 0, 0, 0, 0, 0, 1];
    locations.extend((1u64 << 63).to_be_bytes());
    locations.extend(16u32.to_be_bytes());
    let iloc = full_box(b"iloc", 1, &locations);
    let at = file
        .windows(4)
        .position(|window| window == b"iloc")
        .expect("iloc")
        - 4;
    let old_size = u32::from_be_bytes(file[at..at + 4].try_into().expect("4 bytes")) as usize;
    let mut changed = [&file[..at], &iloc, &file[at + old_size..]].concat();
    // The `meta` box follows the 24-byte `ftyp` box.
    assert_eq!(&changed[28..32], b"meta");
    let meta_size = (file.len() - 24 - old_size + iloc.len()) as u32;
    changed[24..28].copy_from_slice(&meta_size.to_be_bytes());

    let dir = tempfile::tempdir().expect("temp dir");
    let read = read(&dir, "far.heic", &changed);
    assert_eq!((read.width, read.height, read.title), (61, 37, None));
}
