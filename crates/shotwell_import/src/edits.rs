// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Shotwell's edits, converted into Glister's as well as they map (#115).
//!
//! Shotwell keeps a photo's edits in `PhotoTable.transformations`, a GLib
//! key file:
//!
//! - `[straighten]` `angle`: degrees clockwise;
//! - `[crop]` `left`, `top`, `right`, `bottom`: the first and last
//!   columns and rows kept, in the pixels of the straightened picture;
//! - `[adjustments]`: `expansion={ black, white }` (0 to 255), and the
//!   sliders `shadows` (0 to 32), `highlights` (-32 to 0), `exposure`,
//!   `contrast`, `temperature`, `tint` and `saturation` (-16 to 16);
//! - `[redeye]`: red-eye fixes.
//!
//! The straightening, the crop and the levels are Glister's as they are.
//! Each slider goes through `SLIDERS`, a table of numbers: Glister's
//! sliders are other tools in other units, and the table gives, for
//! Shotwell's values, those of Glister's sliders that come closest. The
//! numbers were chosen once, by comparing renderings of a synthetic
//! picture (a grey ramp and colour patches). The result is close, not
//! the same. The red-eye fixes are left out, and counted by the import.

use glister_edits::{Adjustments, CropBox, Edits};

/// Shotwell's edits as Glister's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Converted {
    pub edits: Edits,
    /// Whether red-eye fixes were left out.
    pub red_eye_skipped: bool,
    /// What else could not be read, and was left out.
    pub problems: Vec<String>,
}

/// One of Glister's sliders.
#[derive(Clone, Copy)]
enum Slider {
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    Temperature,
    Tint,
    Saturation,
}

/// For each of Shotwell's sliders: the value at the low end of its range,
/// the step between the table's values, and the Glister sliders it moves,
/// each with its value at every step from that low end; in between, the
/// values are joined by straight lines.
type Mapping = (&'static str, f32, f32, &'static [(Slider, [f32; 5])]);

const SLIDERS: [Mapping; 7] = [
    (
        "exposure",
        -16.0,
        8.0,
        &[(Slider::Exposure, [-2.0, -0.92, 0.0, 0.7, 1.26])],
    ),
    (
        "contrast",
        -16.0,
        8.0,
        &[(Slider::Contrast, [-1.0, -0.745, 0.0, 0.58, 0.975])],
    ),
    (
        "shadows",
        0.0,
        8.0,
        &[(Slider::Shadows, [0.0, 0.335, 0.62, 0.865, 1.0])],
    ),
    // Shotwell's Highlights darkens the middle values too.
    (
        "highlights",
        -32.0,
        8.0,
        &[
            (Slider::Highlights, [-1.0, -0.945, -0.605, -0.29, 0.0]),
            (Slider::Shadows, [-1.0, -0.59, -0.35, -0.15, 0.0]),
        ],
    ),
    // Shotwell's Temperature runs from blue to yellow: warmer and greener.
    (
        "temperature",
        -16.0,
        8.0,
        &[
            (Slider::Temperature, [-1.0, -0.715, 0.0, 0.635, 1.0]),
            (Slider::Tint, [0.99, 0.44, 0.0, -0.38, -0.67]),
        ],
    ),
    // Shotwell's positive Tint is green, Glister's magenta.
    (
        "tint",
        -16.0,
        8.0,
        &[(Slider::Tint, [1.0, 0.695, 0.0, -0.52, -0.99])],
    ),
    // Shotwell's lowest Saturation leaves no colour: so does Glister's.
    (
        "saturation",
        -16.0,
        8.0,
        &[(Slider::Saturation, [-1.0, -0.34, 0.0, 0.19, 0.5])],
    ),
];

/// The table's value at Shotwell's `value`, kept in the table's range.
fn mapped(low: f32, step: f32, values: &[f32; 5], value: f32) -> f32 {
    let position = ((value - low) / step).clamp(0.0, 4.0);
    let below = (position as usize).min(3);
    let share = position - below as f32;
    values[below] + (values[below + 1] - values[below]) * share
}

/// The edits in Shotwell's `transformations` text, as Glister's.
pub fn convert(transformations: &str) -> Converted {
    let mut converted = Converted::default();
    let mut adjustments = Adjustments::default();
    let mut crop: [Option<i32>; 4] = [None; 4];
    let mut group = "";
    for line in transformations.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            group = name;
            match group {
                "straighten" | "crop" | "adjustments" => {}
                "redeye" => converted.red_eye_skipped = true,
                other => converted.problems.push(format!("unknown group [{other}]")),
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            converted
                .problems
                .push(format!("not a key and its value: {line}"));
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let mut unreadable = || {
            converted
                .problems
                .push(format!("[{group}] {key} does not read: {value}"));
        };
        match (group, key) {
            ("straighten", "angle") => match value.parse::<f64>() {
                Ok(degrees) if degrees.is_finite() => {
                    converted.edits.straighten_degrees = Some(degrees);
                }
                _ => unreadable(),
            },
            ("crop", "left" | "top" | "right" | "bottom") => {
                let side = ["left", "top", "right", "bottom"]
                    .iter()
                    .position(|name| *name == key)
                    .expect("one of the four");
                match value.parse() {
                    Ok(pixels) => crop[side] = Some(pixels),
                    Err(_) => unreadable(),
                }
            }
            ("adjustments", "expansion") => {
                let points: Option<Vec<i32>> = value
                    .trim_matches(|character| matches!(character, '{' | '}' | ' '))
                    .split(',')
                    .map(|point| point.trim().parse().ok())
                    .collect();
                match points.as_deref() {
                    Some([black, white]) => {
                        adjustments.black_point = *black;
                        adjustments.white_point = *white;
                    }
                    _ => unreadable(),
                }
            }
            ("adjustments", key) => {
                let Some((_, low, step, moved)) = SLIDERS.iter().find(|(name, ..)| *name == key)
                else {
                    continue;
                };
                match value.parse::<f32>() {
                    Ok(value) if value.is_finite() => {
                        for (slider, values) in *moved {
                            let slider = match slider {
                                Slider::Exposure => &mut adjustments.exposure,
                                Slider::Contrast => &mut adjustments.contrast,
                                Slider::Highlights => &mut adjustments.highlights,
                                Slider::Shadows => &mut adjustments.shadows,
                                Slider::Temperature => &mut adjustments.temperature,
                                Slider::Tint => &mut adjustments.tint,
                                Slider::Saturation => &mut adjustments.saturation,
                            };
                            *slider += mapped(*low, *step, values, value);
                        }
                    }
                    _ => unreadable(),
                }
            }
            // The red-eye fixes are left out; other keys say nothing.
            _ => {}
        }
    }
    match crop {
        [Some(left), Some(top), Some(right), Some(bottom)] => {
            converted.edits.crop = Some(CropBox::new(left, top, right, bottom));
        }
        [None, None, None, None] => {}
        _ => converted.problems.push("[crop] lacks a side".to_owned()),
    }
    converted.edits.adjustments = Some(adjustments);
    converted.edits = converted.edits.normalised();
    converted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adjusted(text: &str) -> Adjustments {
        convert(text).edits.adjustments.expect("adjustments")
    }

    #[test]
    fn the_geometry_and_the_levels_are_kept_as_they_are() {
        let converted = convert(
            "[straighten]\nangle=2.5\n\n[crop]\nleft=300\ntop=250\nright=5899\nbottom=3949\n\n\
             [adjustments]\nexpansion={ 16, 235 }\nshadows=0\nhighlights=0\ntemperature=0\n\
             tint=0\nsaturation=0\nexposure=0\ncontrast=0\n",
        );
        assert_eq!(
            converted,
            Converted {
                edits: Edits {
                    straighten_degrees: Some(2.5),
                    crop: Some(CropBox::new(300, 250, 5899, 3949)),
                    adjustments: Some(Adjustments {
                        black_point: 16,
                        white_point: 235,
                        ..Adjustments::default()
                    }),
                    ..Edits::default()
                },
                red_eye_skipped: false,
                problems: Vec::new(),
            }
        );
    }

    #[test]
    fn each_slider_goes_through_the_table() {
        let close = |got: f32, wanted: f32| (got - wanted).abs() < 1e-6;
        // On a value of the table, between two, and beyond its range.
        assert!(close(adjusted("[adjustments]\nexposure=8\n").exposure, 0.7));
        assert!(close(
            adjusted("[adjustments]\nexposure=1.5\n").exposure,
            0.131_25
        ));
        assert!(close(
            adjusted("[adjustments]\nexposure=40\n").exposure,
            1.26
        ));
        assert!(close(adjusted("[adjustments]\nshadows=32\n").shadows, 1.0));
        assert!(close(
            adjusted("[adjustments]\nsaturation=-16\n").saturation,
            -1.0
        ));
        assert!(adjusted("[adjustments]\ntint=4\n").tint < 0.0, "green");
        // Two of Glister's sliders for one of Shotwell's, added to what
        // another gave.
        let both = adjusted("[adjustments]\nshadows=8\nhighlights=-8\n");
        assert!(close(both.highlights, -0.29));
        assert!(close(both.shadows, 0.335 - 0.15));
        let warm = adjusted("[adjustments]\ntemperature=8\n");
        assert!(warm.temperature > 0.0 && warm.tint < 0.0);
    }

    #[test]
    fn sliders_at_rest_are_no_edit() {
        let converted = convert(
            "[adjustments]\nexpansion={ 0, 255 }\nshadows=0\nhighlights=0\ntemperature=0\n\
             tint=0\nsaturation=0\nexposure=0\ncontrast=0\n",
        );
        assert!(converted.edits.is_empty());
        assert!(converted.problems.is_empty());
        assert!(convert("").edits.is_empty());
        assert!(convert("  \n").edits.is_empty());
    }

    #[test]
    fn red_eye_is_left_out_and_said() {
        let converted = convert(
            "[redeye]\nnum_points=1\ncenter0=(120, 340)\nradius0=12\n\n[straighten]\nangle=-1\n",
        );
        assert!(converted.red_eye_skipped);
        assert!(converted.edits.red_eyes.is_empty());
        assert_eq!(converted.edits.straighten_degrees, Some(-1.0));
        assert!(converted.problems.is_empty());
    }

    #[test]
    fn what_does_not_read_is_left_out_and_said() {
        let converted = convert(
            "[crop]\nleft=10.6\ntop=20\nright=29\nbottom=49\n[straighten]\nangle=much\n\
             [adjustments]\nexposure=bright\nexpansion={ 5 }\nshadows=8\n[other]\nkey=1\nnoise\n",
        );
        assert_eq!(converted.edits.crop, None);
        assert_eq!(converted.edits.straighten_degrees, None);
        assert!((adjusted("[adjustments]\nshadows=8\n").shadows - 0.335).abs() < 1e-6);
        assert_eq!(converted.problems.len(), 7, "{:?}", converted.problems);
    }
}
