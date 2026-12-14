// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The binary place index. Integers and floats are little-endian:
//!
//! | Bytes | Content |
//! |---|---|
//! | 8 | magic `GLPLACES` |
//! | 4 | format version, [`VERSION`] |
//! | 4 | place count `P` |
//! | 4 | string count `S` |
//! | 4 | string byte count `B` |
//! | 28 × `P` | places in k-d tree order: x, y, z on the unit sphere (`f32`), the string ids of name, region (`u32::MAX` for none) and country (`u32`), then the population (`u32`) |
//! | 4 × `S` | end of each string in the string bytes; each starts where the previous ends |
//! | `B` | the strings, UTF-8, each stored once |

use std::collections::HashMap;
use std::io;

use crate::{tree, unit_vector};

const MAGIC: &[u8; 8] = b"GLPLACES";
/// Changes whenever the layout or the tree order does.
const VERSION: u32 = 2;
pub(crate) const HEADER_LEN: usize = 24;
pub(crate) const RECORD_LEN: usize = 28;
/// The region id of a place without one.
pub(crate) const NO_REGION: u32 = u32::MAX;

/// A place to index.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Decimal degrees, WGS 84.
    pub latitude: f64,
    pub longitude: f64,
    pub name: String,
    pub region: Option<String>,
    pub country: String,
    /// The people living there, as GeoNames counts them.
    pub population: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Record {
    pub(crate) point: [f32; 3],
    pub(crate) name: u32,
    pub(crate) region: u32,
    pub(crate) country: u32,
    pub(crate) population: u32,
}

/// The string table of a loaded index.
#[derive(Debug)]
pub(crate) struct Strings {
    ends: Vec<u32>,
    text: String,
}

impl Strings {
    /// The string with this id; `parse` checked every id and boundary.
    pub(crate) fn get(&self, id: u32) -> &str {
        let id = id as usize;
        let start = id.checked_sub(1).map_or(0, |previous| self.ends[previous]);
        &self.text[start as usize..self.ends[id] as usize]
    }
}

/// Builds the index of these places. Positions must be finite.
pub fn build_index(entries: &[Entry]) -> Vec<u8> {
    let mut strings = StringTable::default();
    let mut records: Vec<Record> = entries
        .iter()
        .map(|entry| Record {
            point: unit_vector(entry.latitude, entry.longitude).map(|coordinate| coordinate as f32),
            name: strings.intern(&entry.name),
            region: entry
                .region
                .as_deref()
                .map_or(NO_REGION, |region| strings.intern(region)),
            country: strings.intern(&entry.country),
            population: entry.population,
        })
        .collect();
    tree::arrange(&mut records, 0);
    let StringTable { ends, text, .. } = strings;

    let mut bytes =
        Vec::with_capacity(HEADER_LEN + RECORD_LEN * records.len() + 4 * ends.len() + text.len());
    bytes.extend_from_slice(MAGIC);
    for field in [
        VERSION,
        records.len() as u32,
        ends.len() as u32,
        text.len() as u32,
    ] {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
    for record in &records {
        for coordinate in record.point {
            bytes.extend_from_slice(&coordinate.to_le_bytes());
        }
        for field in [
            record.name,
            record.region,
            record.country,
            record.population,
        ] {
            bytes.extend_from_slice(&field.to_le_bytes());
        }
    }
    for end in ends {
        bytes.extend_from_slice(&end.to_le_bytes());
    }
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

/// Strings being written, each stored once.
#[derive(Default)]
struct StringTable<'a> {
    ids: HashMap<&'a str, u32>,
    ends: Vec<u32>,
    text: String,
}

impl<'a> StringTable<'a> {
    fn intern(&mut self, string: &'a str) -> u32 {
        *self.ids.entry(string).or_insert_with(|| {
            self.text.push_str(string);
            self.ends.push(self.text.len() as u32);
            (self.ends.len() - 1) as u32
        })
    }
}

/// Parses and checks an index written by [`build_index`].
pub(crate) fn parse(bytes: &[u8]) -> io::Result<(Vec<Record>, Strings)> {
    let invalid = |message: &str| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("place index: {message}"),
        )
    };
    let header = bytes
        .get(..HEADER_LEN)
        .ok_or_else(|| invalid("truncated header"))?;
    if &header[..MAGIC.len()] != MAGIC {
        return Err(invalid("not a place index"));
    }
    let field = |position: usize| u32_at(header, MAGIC.len() + 4 * position);
    if field(0) != VERSION {
        return Err(invalid(&format!("unsupported version {}", field(0))));
    }
    let (place_count, string_count) = (field(1) as usize, field(2) as usize);
    let records_len = RECORD_LEN * place_count;
    let ends_len = 4 * string_count;
    if bytes.len() != HEADER_LEN + records_len + ends_len + field(3) as usize {
        return Err(invalid("size does not match the header"));
    }
    let (record_bytes, rest) = bytes[HEADER_LEN..].split_at(records_len);
    let (end_bytes, text_bytes) = rest.split_at(ends_len);

    let text = std::str::from_utf8(text_bytes).map_err(|_| invalid("strings are not UTF-8"))?;
    let ends: Vec<u32> = end_bytes
        .chunks_exact(4)
        .map(|chunk| u32_at(chunk, 0))
        .collect();
    let mut start = 0;
    for &end in &ends {
        if (end as usize) < start || !text.is_char_boundary(end as usize) {
            return Err(invalid("malformed string table"));
        }
        start = end as usize;
    }
    if start != text.len() {
        return Err(invalid("malformed string table"));
    }

    let string_id = |id: u32| (id as usize) < string_count;
    let records = record_bytes
        .chunks_exact(RECORD_LEN)
        .map(|chunk| {
            let float = |position: usize| f32::from_bits(u32_at(chunk, 4 * position));
            let record = Record {
                point: [float(0), float(1), float(2)],
                name: u32_at(chunk, 12),
                region: u32_at(chunk, 16),
                country: u32_at(chunk, 20),
                population: u32_at(chunk, 24),
            };
            let valid = record.point.iter().all(|coordinate| coordinate.is_finite())
                && string_id(record.name)
                && (record.region == NO_REGION || string_id(record.region))
                && string_id(record.country);
            valid
                .then_some(record)
                .ok_or_else(|| invalid("malformed place"))
        })
        .collect::<io::Result<Vec<Record>>>()?;

    let text = text.to_owned();
    Ok((records, Strings { ends, text }))
}

/// The little-endian `u32` at `offset`; callers checked the length.
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}
