// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! HEIF and AVIF items (ISO/IEC 23008-12, on ISO/IEC 14496-12 boxes): the
//! primary item's displayed size and the XMP item that describes it.
//!
//! The `meta` box is read whole, if it is at most [`MAX_METADATA_BLOCK`],
//! and parsed in memory; the XMP item's data is read with seeks, bounded
//! the same way. Every read is length-checked: a truncated or hostile file
//! yields missing facts, never a panic, and loops are bounded by the bytes
//! they consume.

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom};

use super::container::{MAX_METADATA_BLOCK, read_up_to};

/// The content type of an XMP item (ISO/IEC 23008-12, A.2.1).
const XMP_CONTENT_TYPE: &[u8] = b"application/rdf+xml";

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct HeifFacts {
    /// The primary item's size as displayed: its `ispe`, then its
    /// transformations in their order (`clap` crops, `irot` turns; `imir`
    /// keeps the size).
    pub(super) size: Option<(u32, u32)>,
    /// The XMP item describing the primary item, else the one describing
    /// no item in particular (the whole file).
    pub(super) xmp: Option<Vec<u8>>,
}

/// Reads the facts of the HEIF or AVIF file in `reader`, from its start.
/// A truncated file keeps what was found before the end.
pub(super) fn scan_heif<R: Read + Seek>(reader: &mut R) -> io::Result<HeifFacts> {
    reader.seek(SeekFrom::Start(0))?;
    let meta = match read_meta(reader) {
        Ok(Some(meta)) => meta,
        Ok(None) => return Ok(HeifFacts::default()),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            return Ok(HeifFacts::default());
        }
        Err(error) => return Err(error),
    };
    let Some(meta) = Meta::parse(&meta) else {
        return Ok(HeifFacts::default());
    };
    // An XMP item that cannot be read (an extent outside the file, a seek
    // or read error) is no XMP: the size stays.
    let xmp = meta
        .xmp_item()
        .and_then(|item| meta.location(item))
        .and_then(|location| meta.item_data(reader, &location).ok().flatten());
    Ok(HeifFacts {
        size: meta.primary_size(),
        xmp,
    })
}

/// The content of the top-level `meta` box, if the file has one of at most
/// [`MAX_METADATA_BLOCK`] bytes. Other boxes (`mdat`) are skipped.
fn read_meta<R: Read + Seek>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    loop {
        let mut header = [0; 8];
        reader.read_exact(&mut header)?;
        let kind = [header[4], header[5], header[6], header[7]];
        let length = match u32::from_be_bytes([header[0], header[1], header[2], header[3]]) {
            // A box up to the end of the file: the last one, never `meta`
            // in practice.
            0 => return Ok(None),
            1 => {
                let mut large = [0; 8];
                reader.read_exact(&mut large)?;
                u64::from_be_bytes(large).checked_sub(16)
            }
            size => u64::from(size).checked_sub(8),
        };
        // A box smaller than its header: corrupt.
        let Some(length) = length else {
            return Ok(None);
        };
        if &kind == b"meta" {
            if length > u64::from(MAX_METADATA_BLOCK) {
                return Ok(None);
            }
            return read_up_to(reader, length);
        }
        let Ok(skip) = i64::try_from(length) else {
            return Ok(None);
        };
        reader.seek(SeekFrom::Current(skip))?;
    }
}

/// Big-endian fields read from a byte slice, each checked against its end.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.array()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.array()?))
    }

    /// An item ID: 32 bits in the box versions that widened it, else 16.
    fn item_id(&mut self, wide: bool) -> Option<u32> {
        if wide {
            self.u32()
        } else {
            self.u16().map(u32::from)
        }
    }

    /// An unsigned integer of `size` bytes, as `iloc` sizes them: 0 (the
    /// field is absent, so 0), 4 or 8.
    fn sized(&mut self, size: u8) -> Option<u64> {
        match size {
            0 => Some(0),
            4 => self.u32().map(u64::from),
            8 => Some(u64::from_be_bytes(self.array()?)),
            _ => None,
        }
    }

    /// A NUL-terminated string, without its NUL.
    fn string(&mut self) -> Option<&'a [u8]> {
        let end = self.0.iter().position(|&byte| byte == 0)?;
        let text = self.bytes(end)?;
        self.bytes(1)?;
        Some(text)
    }
}

/// The boxes laid end to end in `data`, in order, up to the first one that
/// does not fit.
fn boxes(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let mut fields = Fields(rest);
        let size = fields.u32()?;
        let kind = fields.array::<4>()?;
        let (header, size) = match size {
            0 => (8, rest.len() as u64),
            1 => (16, u64::from_be_bytes(fields.array()?)),
            size => (8, u64::from(size)),
        };
        let size = usize::try_from(size).ok()?;
        // `None` too for a box smaller than its header.
        let content = rest.get(header..size)?;
        rest = &rest[size..];
        Some((kind, content))
    })
}

/// The first box of `kind` in `data`.
fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find_map(|(found, content)| (&found == kind).then_some(content))
}

/// A full box's version, flags and the fields after them.
fn full_box(content: &[u8]) -> Option<(u8, u32, Fields<'_>)> {
    let mut fields = Fields(content);
    let header = fields.u32()?;
    Some(((header >> 24) as u8, header & 0x00FF_FFFF, fields))
}

/// Where an item's data lies: in the file (`iloc` construction method 0)
/// or in the `idat` box (method 1), as absolute extents.
struct Location {
    in_idat: bool,
    extents: Vec<(u64, u64)>,
}

/// The `meta` box's children that matter here.
struct Meta<'a> {
    primary: u32,
    iinf: Option<&'a [u8]>,
    iloc: Option<&'a [u8]>,
    iprp: Option<&'a [u8]>,
    iref: Option<&'a [u8]>,
    idat: Option<&'a [u8]>,
}

impl<'a> Meta<'a> {
    /// `meta` is a full box; a file without a primary item has no facts.
    fn parse(meta: &'a [u8]) -> Option<Self> {
        let (_, _, Fields(children)) = full_box(meta)?;
        let (version, _, mut pitm) = full_box(child(children, b"pitm")?)?;
        Some(Self {
            primary: pitm.item_id(version != 0)?,
            iinf: child(children, b"iinf"),
            iloc: child(children, b"iloc"),
            iprp: child(children, b"iprp"),
            iref: child(children, b"iref"),
            idat: child(children, b"idat"),
        })
    }

    /// The primary item's displayed size (see [`HeifFacts::size`]).
    fn primary_size(&self) -> Option<(u32, u32)> {
        let iprp = self.iprp?;
        let properties: Vec<_> = boxes(child(iprp, b"ipco")?).collect();
        let associated: Vec<_> = self
            .associations(iprp)?
            .into_iter()
            // Index 0 is no property.
            .filter_map(|index| properties.get(usize::from(index).checked_sub(1)?))
            .collect();
        let (mut width, mut height) = associated
            .iter()
            .filter(|(kind, _)| kind == b"ispe")
            .find_map(|(_, content)| ispe(content))?;
        for (kind, content) in &associated {
            match kind {
                b"clap" => {
                    if let Some(cropped) = clap(content, (width, height)) {
                        (width, height) = cropped;
                    }
                }
                // The angle, anti-clockwise, in quarter turns.
                b"irot" if content.first().is_some_and(|angle| angle & 1 == 1) => {
                    (width, height) = (height, width);
                }
                _ => {}
            }
        }
        Some((width, height))
    }

    /// The property indices (1-based) associated with the primary item, in
    /// their order, from the `ipma` boxes.
    fn associations(&self, iprp: &[u8]) -> Option<Vec<u16>> {
        boxes(iprp)
            .filter(|(kind, _)| kind == b"ipma")
            .find_map(|(_, content)| {
                let (version, flags, mut fields) = full_box(content)?;
                for _ in 0..fields.u32()? {
                    let item = fields.item_id(version >= 1)?;
                    let count = fields.u8()?;
                    let mut indices = Vec::with_capacity(usize::from(count));
                    for _ in 0..count {
                        // The high bit marks an essential property.
                        indices.push(if flags & 1 == 1 {
                            fields.u16()? & 0x7FFF
                        } else {
                            u16::from(fields.u8()? & 0x7F)
                        });
                    }
                    if item == self.primary {
                        return Some(indices);
                    }
                }
                None
            })
    }

    /// The uncompressed, unprotected XMP item (`mime` type) that describes
    /// the primary item (`cdsc` reference), else the first one that
    /// describes no item.
    fn xmp_item(&self) -> Option<u32> {
        let (version, _, mut fields) = full_box(self.iinf?)?;
        // The entry count: the `infe` boxes that follow are walked instead.
        fields.bytes(if version == 0 { 2 } else { 4 })?;
        let candidates: Vec<u32> = boxes(fields.0)
            .filter(|(kind, _)| kind == b"infe")
            .filter_map(|(_, content)| xmp_info(content))
            .collect();
        let descriptions = self.descriptions();
        let describing: HashSet<u32> = descriptions.iter().map(|&(from, _)| from).collect();
        let describing_primary: HashSet<u32> = descriptions
            .iter()
            .filter(|&&(_, to)| to == self.primary)
            .map(|&(from, _)| from)
            .collect();
        candidates
            .iter()
            .find(|item| describing_primary.contains(item))
            .or_else(|| candidates.iter().find(|item| !describing.contains(item)))
            .copied()
    }

    /// Every `cdsc` reference: the item that describes, the item described.
    fn descriptions(&self) -> Vec<(u32, u32)> {
        let mut descriptions = Vec::new();
        if let Some((version, _, fields)) = self.iref.and_then(full_box) {
            for (_, content) in boxes(fields.0).filter(|(kind, _)| kind == b"cdsc") {
                // A truncated reference keeps the items read before its end.
                let _ = references(content, version != 0, &mut descriptions);
            }
        }
        descriptions
    }

    /// Where `item`'s data lies, from the `iloc` box (ISO/IEC 14496-12,
    /// 8.11.3). Only data in this file is located, and never an extent of
    /// length 0 (the rest of the file).
    fn location(&self, item: u32) -> Option<Location> {
        let (version, _, mut fields) = full_box(self.iloc?)?;
        if version > 2 {
            return None;
        }
        let [offset_size, length_size] = nibbles(fields.u8()?);
        let [base_offset_size, index_size] = nibbles(fields.u8()?);
        // Without lengths, every extent is the rest of the file; and each
        // extent then reads at least 4 bytes, which bounds the loops.
        if length_size == 0 {
            return None;
        }
        let count = if version < 2 {
            u32::from(fields.u16()?)
        } else {
            fields.u32()?
        };
        for _ in 0..count {
            let id = fields.item_id(version == 2)?;
            let method = if version >= 1 { fields.u16()? & 0xF } else { 0 };
            let data_reference = fields.u16()?;
            let base = fields.sized(base_offset_size)?;
            let mut extents = Vec::new();
            for _ in 0..fields.u16()? {
                if version >= 1 {
                    fields.sized(index_size)?;
                }
                let offset = base.checked_add(fields.sized(offset_size)?)?;
                let length = fields.sized(length_size)?;
                if id == item {
                    extents.push((offset, length));
                }
            }
            if id == item {
                let valid = data_reference == 0
                    && method <= 1
                    && extents.iter().all(|&(_, length)| length > 0);
                return valid.then_some(Location {
                    in_idat: method == 1,
                    extents,
                });
            }
        }
        None
    }

    /// An item's data, if it is at most [`MAX_METADATA_BLOCK`] bytes and
    /// all there.
    fn item_data<R: Read + Seek>(
        &self,
        reader: &mut R,
        location: &Location,
    ) -> io::Result<Option<Vec<u8>>> {
        let total = location
            .extents
            .iter()
            .try_fold(0u64, |total, &(_, length)| total.checked_add(length));
        if total.is_none_or(|total| total > u64::from(MAX_METADATA_BLOCK)) {
            return Ok(None);
        }
        let mut data = Vec::new();
        for &(offset, length) in &location.extents {
            let extent = if location.in_idat {
                let idat = |offset: u64, length: u64| {
                    let start = usize::try_from(offset).ok()?;
                    let end = start.checked_add(usize::try_from(length).ok()?)?;
                    self.idat?.get(start..end).map(<[u8]>::to_vec)
                };
                idat(offset, length)
            } else {
                reader.seek(SeekFrom::Start(offset))?;
                read_up_to(reader, length)?
            };
            let Some(extent) = extent else {
                return Ok(None);
            };
            data.extend_from_slice(&extent);
        }
        Ok(Some(data))
    }
}

/// Adds to `pairs` the references of a single item reference box
/// (ISO/IEC 14496-12, 8.11.12), from its item to each item it points to.
fn references(content: &[u8], wide: bool, pairs: &mut Vec<(u32, u32)>) -> Option<()> {
    let mut fields = Fields(content);
    let from = fields.item_id(wide)?;
    for _ in 0..fields.u16()? {
        pairs.push((from, fields.item_id(wide)?));
    }
    Some(())
}

/// The high then the low four bits of `byte`.
fn nibbles(byte: u8) -> [u8; 2] {
    [byte >> 4, byte & 0xF]
}

/// The item ID of an XMP item's `infe` box (version 2 or 3), else `None`.
fn xmp_info(content: &[u8]) -> Option<u32> {
    let (version, _, mut fields) = full_box(content)?;
    if version < 2 {
        return None;
    }
    let item = fields.item_id(version >= 3)?;
    let protection = fields.u16()?;
    let kind = fields.array::<4>()?;
    fields.string()?;
    let content_type = fields.string()?;
    // The content encoding is optional; empty means none.
    let encoded = fields.string().is_some_and(|encoding| !encoding.is_empty());
    (protection == 0 && &kind == b"mime" && content_type == XMP_CONTENT_TYPE && !encoded)
        .then_some(item)
}

/// An `ispe` property: the width and height of the coded image.
fn ispe(content: &[u8]) -> Option<(u32, u32)> {
    let (_, _, mut fields) = full_box(content)?;
    let size = (fields.u32()?, fields.u32()?);
    (size.0 > 0 && size.1 > 0).then_some(size)
}

/// The size a `clap` property (clean aperture, ISO/IEC 14496-12, 12.1.4)
/// crops `size` to: its width and height fractions, rounded to the nearest
/// pixel (encoders write whole pixels). A fraction that rounds to nothing or
/// exceeds the image is invalid: `None`, and the image keeps its size.
fn clap(content: &[u8], (width, height): (u32, u32)) -> Option<(u32, u32)> {
    let mut fields = Fields(content);
    let mut dimension = |limit: u32| -> Option<u32> {
        let numerator = u64::from(fields.u32()?);
        let denominator = u64::from(fields.u32()?);
        if denominator == 0 {
            return None;
        }
        let rounded = u32::try_from((numerator + denominator / 2) / denominator).ok()?;
        (1..=limit).contains(&rounded).then_some(rounded)
    };
    let cropped_width = dimension(width)?;
    let cropped_height = dimension(height)?;
    Some((cropped_width, cropped_height))
}
