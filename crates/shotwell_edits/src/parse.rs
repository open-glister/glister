// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright 2016 Software Freedom Conservancy Inc.
// Copyright (C) 2026 AnnoyingTechnology (Rust port)
//
// Ported from Shotwell 0.32.15 (tag shotwell-0.32.15, commit 8d7659a5):
// src/db/PhotoTable.vala (marshall_all_transformations), src/Photo.vala
// (get_raw_crop, get_raw_straighten, get_raw_redeye_instances),
// src/util/KeyValueMap.vala (get_int, get_float, get_double, get_point) and
// src/ColorTransformation.vala (PixelTransformationBundle.load,
// ExpansionTransformation.from_string). Shotwell is licensed under the GNU
// LGPL, version 2.1 or later.

//! Reading the `transformations` text as Shotwell reads it.
//!
//! Numbers are read as Shotwell reads them. Its decimals go through
//! `g_ascii_strtod`, which takes the longest number the text starts with:
//! a value Shotwell wrote under a locale with a decimal comma ("3,5") reads
//! back as 3, and Shotwell shows the photo that way after a restart. An
//! integer Shotwell writes is always plain digits; anything else is
//! refused here, where `atoi` would read a number from it.
//!
//! Where Shotwell would crash (an assertion, a read outside its tables) or
//! refuse the whole text, the group concerned, or the whole text, is left
//! out and a problem is reported instead. Problems name keys and groups,
//! never the values found, so that they can be logged.

use crate::{
    Edits,
    color::Adjustments,
    geometry::{CropBox, RedEye, is_straightenable},
    keyfile::KeyFile,
};

/// The largest red-eye radius read: Shotwell's tool stays far below.
const MAX_RED_EYE_RADIUS: i32 = 10_000;

/// The edits in `text` and what could not be read of them.
pub(crate) fn parse(text: &str) -> (Edits, Vec<String>) {
    let mut problems = Vec::new();
    let mut edits = Edits::default();
    if text.trim().is_empty() {
        return (edits, problems);
    }
    let file = match KeyFile::parse(text) {
        Ok(file) => file,
        Err(error) => {
            problems.push(format!("not a key file Shotwell can read ({error})"));
            return (edits, problems);
        }
    };
    if let Some(group) = file.group("redeye") {
        match red_eyes(&Values(group)) {
            Ok(eyes) => edits.red_eyes = eyes,
            Err(error) => problems.push(format!("red-eye ignored: {error}")),
        }
    }
    if let Some(group) = file.group("straighten") {
        let values = Values(group);
        match values.double("angle", 0.0, &mut problems) {
            angle if is_straightenable(angle) => edits.straighten_degrees = Some(angle),
            _ => problems.push("straightening ignored: beyond a quarter turn".to_owned()),
        }
    }
    if let Some(group) = file.group("crop") {
        match crop(&Values(group)) {
            Ok(found) => edits.crop = found,
            Err(error) => problems.push(format!("crop ignored: {error}")),
        }
    }
    if let Some(group) = file.group("adjustments") {
        edits.adjustments = Some(adjustments(&Values(group), &mut problems));
    }
    for name in file.group_names() {
        if !matches!(name, "redeye" | "straighten" | "crop" | "adjustments") {
            problems.push("a group Shotwell does not render ignored".to_owned());
        }
    }
    (edits, problems)
}

/// A group's keys, read as `KeyValueMap` reads them.
struct Values<'a>(&'a std::collections::HashMap<String, String>);

impl Values<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// `get_int`, refusing anything but an integer.
    fn int(&self, key: &str) -> Result<Option<i32>, String> {
        self.get(key)
            .map(|value| {
                value
                    .trim()
                    .parse::<i32>()
                    .map_err(|_| format!("{key} is not an integer"))
            })
            .transpose()
    }

    /// `get_double`: `g_ascii_strtod` of the value, `default` without one.
    fn double(&self, key: &str, default: f64, problems: &mut Vec<String>) -> f64 {
        let Some(value) = self.get(key) else {
            return default;
        };
        let (number, whole) = ascii_strtod(value);
        if !whole {
            problems.push(format!("{key} read in part, as Shotwell reads it"));
        }
        number
    }

    /// `get_float`: the same, in single precision.
    fn float(&self, key: &str, problems: &mut Vec<String>) -> f32 {
        self.double(key, 0.0, problems) as f32
    }
}

/// `g_ascii_strtod` without its hexadecimal, infinity and NaN forms: the
/// longest decimal number `text` starts with, after whitespace, 0 if none,
/// and whether that number is all of `text` but surrounding whitespace.
fn ascii_strtod(text: &str) -> (f64, bool) {
    let trimmed = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let bytes = trimmed.as_bytes();
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let mut end = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let whole = digits(end);
    end += whole;
    let mut fraction = 0;
    if bytes.get(end) == Some(&b'.') {
        fraction = digits(end + 1);
        if whole > 0 || fraction > 0 {
            end += 1 + fraction;
        }
    }
    if whole == 0 && fraction == 0 {
        return (0.0, false);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits(end + 1 + sign);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    let number = trimmed[..end].parse().unwrap_or(0.0);
    (number, trimmed[end..].trim().is_empty())
}

/// `get_raw_crop` then `Box(...)`: no crop when a side is -1, as in
/// Shotwell; an error when one is missing or not an integer.
fn crop(values: &Values<'_>) -> Result<Option<CropBox>, String> {
    let side = |key| values.int(key)?.ok_or_else(|| format!("{key} is missing"));
    let (left, top, right, bottom) = (side("left")?, side("top")?, side("right")?, side("bottom")?);
    if [left, top, right, bottom].contains(&-1) {
        return Ok(None);
    }
    Ok(Some(CropBox::new(left, top, right, bottom)))
}

/// `get_raw_redeye_instances`, which asserts a positive count and each
/// point and radius; an error instead.
fn red_eyes(values: &Values<'_>) -> Result<Vec<RedEye>, String> {
    let count = values
        .int("num_points")?
        .filter(|count| *count > 0)
        .ok_or("no positive num_points")?;
    (0..count)
        .map(|index| {
            let center = values
                .get(&format!("center{index}"))
                .and_then(point)
                .ok_or_else(|| format!("center{index} is not a point"))?;
            let radius = values
                .int(&format!("radius{index}"))?
                .filter(|radius| (1..=MAX_RED_EYE_RADIUS).contains(radius))
                .ok_or_else(|| format!("radius{index} is missing or out of range"))?;
            Ok(RedEye {
                center_x: center.0,
                center_y: center.1,
                radius,
            })
        })
        .collect()
}

/// `get_point`: `scanf("(%d, %d)")`.
fn point(text: &str) -> Option<(i32, i32)> {
    let rest = text.strip_prefix('(')?;
    let (x, rest) = scan_int(rest)?;
    let rest = rest.strip_prefix(',')?;
    let (y, _) = scan_int(rest)?;
    Some((x, y))
}

/// `scanf("%d")`: whitespace, an optional sign, digits.
fn scan_int(text: &str) -> Option<(i32, &str)> {
    let text = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let sign = usize::from(text.starts_with(['+', '-']));
    let digits = text[sign..].bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let end = sign + digits;
    Some((text[..end].parse().ok()?, &text[end..]))
}

/// `PixelTransformationBundle.load`.
fn adjustments(values: &Values<'_>, problems: &mut Vec<String>) -> Adjustments {
    let (black_point, white_point) = match values.get("expansion") {
        None | Some("-") => (0, 255),
        Some(encoded) => expansion(encoded).unwrap_or_else(|| {
            problems.push("tone expansion ignored: not two levels from 0 to 255".to_owned());
            (0, 255)
        }),
    };
    Adjustments {
        black_point,
        white_point,
        shadows: values.float("shadows", problems),
        highlights: values.float("highlights", problems),
        temperature: values.float("temperature", problems),
        tint: values.float("tint", problems),
        saturation: values.float("saturation", problems),
        exposure: values.float("exposure", problems),
        contrast: values.float("contrast", problems),
    }
}

/// `ExpansionTransformation.from_string`: every character but digits,
/// dots and spaces becomes a space, then `scanf("%d %d")` must read two
/// numbers (Shotwell asserts it). Points outside 0..255 would make Shotwell
/// write outside its table: refused.
fn expansion(encoded: &str) -> Option<(i32, i32)> {
    let canon: String = encoded
        .chars()
        .map(|c| {
            if c.is_ascii_digit() || c == '.' || c == ' ' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let (black, rest) = scan_int(&canon)?;
    let (white, _) = scan_int(rest)?;
    let valid = 0..=255;
    (valid.contains(&black) && valid.contains(&white)).then_some((black, white))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strtod_takes_the_number_the_text_starts_with() {
        assert_eq!(ascii_strtod("2.5"), (2.5, true));
        assert_eq!(ascii_strtod(" -3 "), (-3.0, true));
        assert_eq!(ascii_strtod("1e+01"), (10.0, true));
        assert_eq!(ascii_strtod(".5"), (0.5, true));
        assert_eq!(ascii_strtod("5."), (5.0, true));
        // Written under a locale with a decimal comma: read as Shotwell
        // reads it back.
        assert_eq!(ascii_strtod("3,5"), (3.0, false));
        assert_eq!(ascii_strtod("-0,5"), (-0.0, false));
        assert_eq!(ascii_strtod("1e"), (1.0, false));
        assert_eq!(ascii_strtod("abc"), (0.0, false));
        assert_eq!(ascii_strtod(""), (0.0, false));
        assert_eq!(ascii_strtod("-"), (0.0, false));
    }

    #[test]
    fn expansion_reads_as_shotwell_scans_it() {
        assert_eq!(expansion("{ 12, 240 }"), Some((12, 240)));
        assert_eq!(expansion("{ 0, 255, 7 }"), Some((0, 255)));
        // The minus sign becomes a space.
        assert_eq!(expansion("{ -3, 200 }"), Some((3, 200)));
        assert_eq!(expansion("{ 12.5, 240 }"), None, "Shotwell asserts here");
        assert_eq!(expansion("{ 12 }"), None);
        assert_eq!(expansion("{ 0, 300 }"), None);
    }

    #[test]
    fn points_read_as_scanf_reads_them() {
        assert_eq!(point("(10, 20)"), Some((10, 20)));
        assert_eq!(point("(10,20)"), Some((10, 20)));
        assert_eq!(point("(-1, 3)"), Some((-1, 3)));
        assert_eq!(point(" (10, 20)"), None);
        assert_eq!(point("(10 20)"), None);
    }
}
