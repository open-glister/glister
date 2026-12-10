// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Finding places by name: every place's name, folded, in alphabetical
//! order, so the places whose name starts with what was typed are one
//! range of the list, found by a binary search.
//!
//! The index holds no population, so nothing tells a large place from a
//! small one: places come in alphabetical order, the name typed in full
//! first ("Paris" before "Parista"), places of one name by country then
//! region.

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
/// country, then region.
pub(crate) fn sorted(records: &[Record], strings: &Strings) -> Vec<(Box<str>, u32)> {
    let mut names: Vec<(Box<str>, u32)> = records
        .iter()
        .enumerate()
        .map(|(index, record)| (fold(strings.get(record.name)).into(), index as u32))
        .collect();
    let rest = |index: u32| {
        let record = &records[index as usize];
        (
            strings.get(record.country),
            (record.region != crate::NO_REGION).then(|| strings.get(record.region)),
            strings.get(record.name),
        )
    };
    names.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| rest(a.1).cmp(&rest(b.1))));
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
