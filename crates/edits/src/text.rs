// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The text the library and the sidecar keep a photo's edits as: a first
//! line naming the form, then one `key=value` line per edit.
//!
//! ```text
//! glister-edits 2
//! red-eye=120 340 12
//! straighten=2.5
//! crop=300 250 5899 3949
//! levels=10 245
//! exposure=0.5
//! ```
//!
//! The first line tells these edits from the text of another form or
//! version (Shotwell's units, which Glister held until #115), which is
//! read as no edit at all rather than misread.

use std::fmt::Write as _;
use std::str::FromStr;

use crate::{Adjustments, CropBox, Edits, RedEye};

const HEADER: &str = "glister-edits 2";

pub(crate) fn write(edits: &Edits) -> String {
    if edits.is_empty() {
        return String::new();
    }
    let mut text = format!("{HEADER}\n");
    for eye in &edits.red_eyes {
        let _ = writeln!(
            text,
            "red-eye={} {} {}",
            eye.center_x, eye.center_y, eye.radius
        );
    }
    if let Some(degrees) = edits.straighten_degrees {
        let _ = writeln!(text, "straighten={degrees}");
    }
    if let Some(crop) = edits.crop {
        let _ = writeln!(
            text,
            "crop={} {} {} {}",
            crop.left, crop.top, crop.right, crop.bottom
        );
    }
    if let Some(adjustments) = edits.adjustments {
        let rest = Adjustments::default();
        if (adjustments.black_point, adjustments.white_point)
            != (rest.black_point, rest.white_point)
        {
            let _ = writeln!(
                text,
                "levels={} {}",
                adjustments.black_point, adjustments.white_point
            );
        }
        for (name, value) in sliders(&adjustments) {
            if value != 0.0 {
                let _ = writeln!(text, "{name}={value}");
            }
        }
    }
    text
}

fn sliders(adjustments: &Adjustments) -> [(&'static str, f32); 7] {
    [
        ("exposure", adjustments.exposure),
        ("contrast", adjustments.contrast),
        ("highlights", adjustments.highlights),
        ("shadows", adjustments.shadows),
        ("temperature", adjustments.temperature),
        ("tint", adjustments.tint),
        ("saturation", adjustments.saturation),
    ]
}

/// `text` as numbers separated by spaces; `None` unless every one reads.
fn numbers<T: FromStr, const N: usize>(text: &str) -> Option<[T; N]> {
    let numbers: Vec<T> = text
        .split_ascii_whitespace()
        .map(|number| number.parse().ok())
        .collect::<Option<_>>()?;
    numbers.try_into().ok()
}

pub(crate) fn parse(text: &str) -> Edits {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(HEADER) {
        return Edits::default();
    }
    let mut edits = Edits::default();
    let mut adjustments = Adjustments::default();
    for line in lines {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "red-eye" => {
                if let Some([center_x, center_y, radius]) = numbers(value) {
                    edits.red_eyes.push(RedEye {
                        center_x,
                        center_y,
                        radius,
                    });
                }
            }
            "straighten" => edits.straighten_degrees = value.parse().ok(),
            "crop" => {
                edits.crop = numbers(value)
                    .map(|[left, top, right, bottom]| CropBox::new(left, top, right, bottom));
            }
            "levels" => {
                if let Some([black, white]) = numbers(value) {
                    adjustments.black_point = black;
                    adjustments.white_point = white;
                }
            }
            key => {
                let slider = match key {
                    "exposure" => &mut adjustments.exposure,
                    "contrast" => &mut adjustments.contrast,
                    "highlights" => &mut adjustments.highlights,
                    "shadows" => &mut adjustments.shadows,
                    "temperature" => &mut adjustments.temperature,
                    "tint" => &mut adjustments.tint,
                    "saturation" => &mut adjustments.saturation,
                    _ => continue,
                };
                if let Ok(number) = value.parse() {
                    *slider = number;
                }
            }
        }
    }
    edits.adjustments = Some(adjustments);
    edits.normalised()
}
