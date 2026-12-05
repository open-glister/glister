// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Capture modes a file's name states, in the exact forms the programs
//! that write them use, each tied to what the metadata says of the camera.
//! A name alone proves nothing: a Pixel name counts only on a photo whose
//! EXIF make is `Google`, a screenshot name only on an image without a
//! camera make or model. Sources: `docs/research/capture-modes.md`.

use std::ffi::OsStr;

use super::{CaptureModes, PhotoMetadata};

/// The EXIF make of Pixel phones.
const PIXEL_MAKE: &str = "Google";

/// GNOME Shell's screenshot names: `Screenshot from %s` (GNOME 42 to 44),
/// `Screenshot From %s` (later), and the French translation.
const GNOME_SCREENSHOT_PREFIXES: [&str; 3] = [
    "Screenshot from ",
    "Screenshot From ",
    "Capture d\u{2019}écran du ",
];

/// The capture modes the name `name`, the file's name in the library,
/// states for a photo whose metadata is `metadata`:
///
/// - Night Sight and Portrait: a Pixel name (Google Camera 7.5 and later),
///   `PXL_YYYYMMDD_HHMMSSmmm`, then dot-separated upper-case tags, one of
///   them `NIGHT`, or `PORTRAIT` or `PORTRAIT-NN`, then `.jpg`, such as
///   `PXL_20200820_143015285.NIGHT.jpg`;
/// - Screenshot: Android's `Screenshot_YYYYMMDD-HHMMSS[-display-N]` in
///   PNG, JPEG or WebP, or GNOME Shell's
///   `Screenshot from YYYY-MM-DD HH-MM-SS[-N].png`.
///
/// Any other name, a near miss included, states nothing.
pub fn capture_modes_from_name(name: &OsStr, metadata: &PhotoMetadata) -> CaptureModes {
    let Some(name) = name.to_str() else {
        return CaptureModes::default();
    };
    let pixel_tags = if metadata.camera_make.as_deref() == Some(PIXEL_MAKE) {
        pixel_tags(name).unwrap_or_default()
    } else {
        Vec::new()
    };
    let no_camera = metadata.camera_make.is_none() && metadata.camera_model.is_none();
    CaptureModes {
        night: pixel_tags.contains(&"NIGHT"),
        portrait: pixel_tags.iter().any(|tag| is_portrait_tag(tag)),
        screenshot: no_camera && (is_android_screenshot(name) || is_gnome_screenshot(name)),
        ..CaptureModes::default()
    }
}

/// The tags of a Pixel name, `PXL_20200820_143019420.PORTRAIT-01.COVER.jpg`
/// giving `PORTRAIT-01` and `COVER`; `None` for any other name.
fn pixel_tags(name: &str) -> Option<Vec<&str>> {
    let (stem, extension) = name.rsplit_once('.')?;
    if !(extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg")) {
        return None;
    }
    let rest = stem.strip_prefix("PXL_")?;
    let rest = strip_pattern(rest, "########_#########")?;
    let tags: Vec<&str> = rest.strip_prefix('.')?.split('.').collect();
    tags.iter()
        .all(|tag| {
            !tag.is_empty()
                && tag.bytes().all(|byte| {
                    byte.is_ascii_uppercase()
                        || byte.is_ascii_digit()
                        || byte == b'-'
                        || byte == b'_'
                })
        })
        .then_some(tags)
}

/// `PORTRAIT`, or `PORTRAIT-01` and `PORTRAIT-02` for the two pictures of
/// one portrait shot.
fn is_portrait_tag(tag: &str) -> bool {
    tag == "PORTRAIT"
        || tag
            .strip_prefix("PORTRAIT-")
            .and_then(|number| strip_pattern(number, "##"))
            == Some("")
}

/// Android's System UI: `Screenshot_20201215-090626.png`, or
/// `Screenshot_20201215-090626-display-1.png` on a connected display.
fn is_android_screenshot(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("Screenshot_")
        .and_then(|rest| strip_pattern(rest, "########-######"))
    else {
        return false;
    };
    let rest = rest
        .strip_prefix("-display-")
        .and_then(strip_number)
        .unwrap_or(rest);
    rest.strip_prefix('.').is_some_and(|extension| {
        ["png", "jpg", "webp"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// GNOME Shell: `Screenshot From 2017-05-21 12-24-03.png`, with `-1`,
/// `-2`… before the extension when that name was taken.
fn is_gnome_screenshot(name: &str) -> bool {
    let Some(rest) = GNOME_SCREENSHOT_PREFIXES
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .and_then(|rest| strip_pattern(rest, "####-##-## ##-##-##"))
    else {
        return false;
    };
    let rest = rest
        .strip_prefix('-')
        .and_then(strip_number)
        .unwrap_or(rest);
    rest.strip_prefix('.')
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
}

/// What follows `pattern` at the start of `text`, where `#` in the pattern
/// stands for one ASCII digit and any other character for itself.
fn strip_pattern<'a>(text: &'a str, pattern: &str) -> Option<&'a str> {
    let head = text.get(..pattern.len())?;
    head.bytes()
        .zip(pattern.bytes())
        .all(|(byte, expected)| {
            if expected == b'#' {
                byte.is_ascii_digit()
            } else {
                byte == expected
            }
        })
        .then(|| &text[pattern.len()..])
}

/// What follows one or more ASCII digits at the start of `text`.
fn strip_number(text: &str) -> Option<&str> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0).then(|| &text[digits..])
}
