// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Finding places by name: every place's name, folded, in alphabetical
//! order, so the places whose name starts with what was typed are one
//! range of the list, found by a binary search.
//!
//! Places come in alphabetical order, the name typed in full first
//! ("Paris" before "Parista"), and places of one name by population,
//! largest first ("Paris, France" before "Paris, Canada").

use std::cmp::Reverse;

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::index::{Record, Strings};

/// `text` as names are compared: in lower case, without accents, a hyphen
/// as a space ("Saint-Étienne" → "saint etienne").
pub(crate) fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .nfkd()
        .filter(|character| !is_combining_mark(*character))
        .map(|character| if character == '-' { ' ' } else { character })
        .collect()
}

/// Each place's folded name with its record's index, by name, then
/// population (largest first), country and region. Of the places a reader
/// could not tell apart (one name, region and country), only the largest
/// is listed.
pub(crate) fn sorted(records: &[Record], strings: &Strings) -> Vec<(Box<str>, u32)> {
    let mut names: Vec<(Box<str>, u32)> = records
        .iter()
        .enumerate()
        .map(|(index, record)| (fold(strings.get(record.name)).into(), index as u32))
        .collect();
    // The places a reader cannot tell apart side by side, the largest first,
    // to keep that one alone. Each string is stored once, so equal names
    // have equal ids.
    let alike = |index: u32| {
        let record = &records[index as usize];
        [record.name, record.region, record.country]
    };
    let largest_first = |index: u32| (alike(index), Reverse(records[index as usize].population));
    names.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| largest_first(a.1).cmp(&largest_first(b.1)))
    });
    names.dedup_by(|later, kept| alike(later.1) == alike(kept.1));
    // Then the places of one name, mostly one alone, as they are listed.
    let listed = |index: u32| {
        let record = &records[index as usize];
        (
            Reverse(record.population),
            strings.get(record.country),
            (record.region != crate::NO_REGION).then(|| strings.get(record.region)),
            strings.get(record.name),
        )
    };
    for namesakes in names.chunk_by_mut(|a, b| a.0 == b.0) {
        namesakes.sort_unstable_by_key(|&(_, index)| listed(index));
    }
    names
}

/// The records of `names` whose name starts with `folded`, in order.
pub(crate) fn starting_with<'a>(
    names: &'a [(Box<str>, u32)],
    folded: &'a str,
) -> impl Iterator<Item = u32> + 'a {
    let first = names.partition_point(|(name, _)| &**name < folded);
    names[first..]
        .iter()
        .take_while(move |(name, _)| name.starts_with(folded))
        .map(|(_, index)| *index)
}
