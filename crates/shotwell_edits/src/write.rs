// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Writing edits as the `transformations` text Shotwell stores, which
//! [`crate::parse`] reads back to the same edits: the form Glister keeps
//! its own edits in, so that one reader serves both.
//!
//! The groups and keys are those `PhotoTable.marshall_all_transformations`
//! writes. Decimals are written in their shortest form that reads back to
//! the same value, with a dot whatever the locale.

use std::fmt::Write;

use crate::Edits;

/// `edits` as a `transformations` text; empty for no edit.
pub(crate) fn write(edits: &Edits) -> String {
    let mut text = String::new();
    if let Some(crop) = edits.crop {
        let _ = write!(
            text,
            "[crop]\nleft={}\ntop={}\nright={}\nbottom={}\n\n",
            crop.left, crop.top, crop.right, crop.bottom
        );
    }
    if let Some(degrees) = edits.straighten_degrees {
        let _ = write!(text, "[straighten]\nangle={degrees}\n\n");
    }
    if let Some(a) = edits.adjustments {
        let _ = write!(
            text,
            "[adjustments]\nexpansion={{ {}, {} }}\nshadows={}\nhighlights={}\n\
             temperature={}\ntint={}\nsaturation={}\nexposure={}\ncontrast={}\n\n",
            a.black_point,
            a.white_point,
            a.shadows,
            a.highlights,
            a.temperature,
            a.tint,
            a.saturation,
            a.exposure,
            a.contrast
        );
    }
    if !edits.red_eyes.is_empty() {
        let _ = write!(text, "[redeye]\nnum_points={}\n", edits.red_eyes.len());
        for (index, eye) in edits.red_eyes.iter().enumerate() {
            let _ = write!(
                text,
                "center{index}=({}, {})\nradius{index}={}\n",
                eye.center_x, eye.center_y, eye.radius
            );
        }
        text.push('\n');
    }
    text
}
