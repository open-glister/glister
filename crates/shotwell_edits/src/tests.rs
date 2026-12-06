// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use super::*;

/// What Shotwell 0.32.15 writes for a photo straightened, cropped and
/// adjusted (`PhotoTable.marshall_all_transformations`).
const EDITED: &str = "[crop]\nleft=10\ntop=20\nright=309\nbottom=219\n\n\
                      [straighten]\nangle=2.5\n\n\
                      [adjustments]\nexpansion={ 12, 240 }\nshadows=0\nhighlights=0\n\
                      temperature=4\ntint=0\nsaturation=-2\nexposure=1.5\ncontrast=0\n\n\
                      [redeye]\nnum_points=2\ncenter0=(100, 120)\nradius0=6\n\
                      center1=(140, 121)\nradius1=5\n";

#[test]
fn reads_every_edit_shotwell_stores() {
    let (edits, problems) = Edits::from_shotwell(EDITED);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        edits,
        Edits {
            red_eyes: vec![
                RedEye {
                    center_x: 100,
                    center_y: 120,
                    radius: 6
                },
                RedEye {
                    center_x: 140,
                    center_y: 121,
                    radius: 5
                },
            ],
            straighten_degrees: Some(2.5),
            crop: Some(CropBox {
                left: 10,
                top: 20,
                right: 309,
                bottom: 219
            }),
            adjustments: Some(Adjustments {
                black_point: 12,
                white_point: 240,
                temperature: 4.0,
                saturation: -2.0,
                exposure: 1.5,
                ..Adjustments::default()
            }),
        }
    );
    assert!(!edits.is_empty());
}

#[test]
fn nothing_to_read_is_no_edit() {
    for text in ["", "  \n", "[adjustments]\n"] {
        let (edits, problems) = Edits::from_shotwell(text);
        assert_eq!(edits, Edits::default(), "{text:?}");
        assert!(problems.is_empty(), "{text:?}");
        assert!(edits.is_empty());
    }
    // Adjustments at rest, as Shotwell stores them after a reset.
    let (edits, problems) = Edits::from_shotwell(
        "[adjustments]\nexpansion={ 0, 255 }\nshadows=0\nhighlights=0\ntemperature=0\n\
         tint=0\nsaturation=0\nexposure=0\ncontrast=0\n",
    );
    assert!(problems.is_empty());
    assert!(edits.adjustments.is_some());
    assert!(edits.is_empty());
    // An uncropped crop.
    let (edits, _) = Edits::from_shotwell("[crop]\nleft=-1\ntop=-1\nright=-1\nbottom=-1\n");
    assert!(edits.is_empty());
}

#[test]
fn malformed_text_is_ignored_and_reported() {
    for text in [
        "garbage",
        "left=1\n[crop]\n",
        "[crop]\nleft=\\q\n",
        "\u{0}\u{1}[[[",
    ] {
        let (edits, problems) = Edits::from_shotwell(text);
        assert_eq!(edits, Edits::default(), "{text:?}");
        assert_eq!(problems.len(), 1, "{text:?}: {problems:?}");
    }
}

#[test]
fn malformed_groups_are_left_out_alone() {
    let (edits, problems) = Edits::from_shotwell(
        "[crop]\nleft=10\ntop=x\nright=20\nbottom=30\n\
         [straighten]\nangle=120\n\
         [redeye]\nnum_points=2\ncenter0=(1, 2)\nradius0=3\ncenter1=nowhere\nradius1=3\n\
         [adjustments]\nexpansion={ 300, 12 }\nexposure=4\n\
         [frames]\nstyle=fancy\n",
    );
    assert_eq!(
        edits,
        Edits {
            adjustments: Some(Adjustments {
                exposure: 4.0,
                ..Adjustments::default()
            }),
            ..Edits::default()
        }
    );
    assert_eq!(problems.len(), 5, "{problems:?}");
    let (edits, problems) =
        Edits::from_shotwell("[crop]\nleft=10\ntop=20\nright=30\n[redeye]\nnum_points=0\n");
    assert_eq!(edits, Edits::default());
    assert_eq!(problems.len(), 2, "{problems:?}");
}

#[test]
fn decimal_commas_read_as_shotwell_reads_them() {
    let (edits, problems) =
        Edits::from_shotwell("[straighten]\nangle=3,5\n[adjustments]\nexposure=-1,5\n");
    assert_eq!(edits.straighten_degrees, Some(3.0));
    assert_eq!(edits.adjustments.map(|a| a.exposure), Some(-1.0));
    assert_eq!(problems.len(), 2, "{problems:?}");
}

#[test]
fn geometry_straightens_then_crops() {
    let source = RgbImage {
        width: 400,
        height: 300,
        pixels: vec![120; 400 * 300 * 3],
    };
    let (edits, _) = Edits::from_shotwell(EDITED);
    let size = edits.geometry_size(400, 300);
    // The crop box's own size, inclusive, inside the straightened frame.
    assert_eq!(size, (300, 200));
    let rendered = edits.apply_geometry(source);
    assert_eq!((rendered.width, rendered.height), size);
    assert_eq!(rendered.pixels.len(), 300 * 200 * 3);

    let (straightened, _) = Edits::from_shotwell("[straighten]\nangle=-10\n");
    assert_eq!(
        straightened.geometry_size(4000, 3000),
        geometry::straightened_size(4000, 3000, 10.0)
    );
    let (cropped_past, _) =
        Edits::from_shotwell("[crop]\nleft=100\ntop=0\nright=9999\nbottom=9999\n");
    assert_eq!(cropped_past.geometry_size(400, 300), (300, 300));
}

#[test]
fn adjustments_apply_to_the_rendered_pixels() {
    let (edits, _) = Edits::from_shotwell("[adjustments]\nexposure=8\n");
    let mut image = RgbImage {
        width: 2,
        height: 1,
        pixels: vec![100, 150, 200, 0, 0, 0],
    };
    edits.apply_adjustments(&mut image);
    assert_eq!(image.pixels, [125, 187, 250, 0, 0, 0]);
}

#[test]
fn fingerprint_follows_what_renders() {
    let (edits, _) = Edits::from_shotwell(EDITED);
    let (same, _) = Edits::from_shotwell(EDITED);
    assert_eq!(edits.fingerprint(), same.fingerprint());
    let (other, _) = Edits::from_shotwell(&EDITED.replace("angle=2.5", "angle=2.6"));
    assert_ne!(edits.fingerprint(), other.fingerprint());
    assert_ne!(Edits::default().fingerprint(), edits.fingerprint());
    // Pinned: a rendered copy keeps its digest across releases unless
    // RENDERING_VERSION changes.
    assert_eq!(
        Edits::default().fingerprint(),
        fnv1a64(&[RENDERING_VERSION])
    );
}

#[test]
fn points_map_through_straightening_and_crop() {
    let (cropped, _) = Edits::from_shotwell("[crop]\nleft=100\ntop=50\nright=299\nbottom=149\n");
    assert_eq!(
        cropped.point_to_geometry(400, 300, (150.0, 75.0)),
        (50.0, 25.0)
    );
    assert_eq!(
        cropped.point_from_geometry(400, 300, (0.0, 0.0)),
        (100.0, 50.0)
    );
    let (edits, _) = Edits::from_shotwell(EDITED);
    for point in [(0.0, 0.0), (123.5, 45.25), (400.0, 300.0)] {
        let there = edits.point_to_geometry(400, 300, point);
        let back = edits.point_from_geometry(400, 300, there);
        assert!(
            (back.0 - point.0).abs() < 1e-9 && (back.1 - point.1).abs() < 1e-9,
            "{point:?} {back:?}"
        );
    }
}

#[test]
fn written_edits_read_back_the_same() {
    let (edited, _) = Edits::from_shotwell(EDITED);
    let cases = [
        Edits::default(),
        edited,
        Edits {
            straighten_degrees: Some(-0.1),
            adjustments: Some(Adjustments {
                shadows: 12.3,
                highlights: -0.7,
                tint: 1.0 / 3.0,
                contrast: -16.0,
                exposure: 0.000_1,
                ..Adjustments::default()
            }),
            ..Edits::default()
        },
        Edits {
            adjustments: Some(Adjustments::default()),
            ..Edits::default()
        },
    ];
    for edits in cases {
        let text = edits.to_shotwell();
        let (read, problems) = Edits::from_shotwell(&text);
        assert!(problems.is_empty(), "{text}: {problems:?}");
        assert_eq!(read, edits, "{text}");
        assert_eq!(read.fingerprint(), edits.fingerprint());
    }
    assert_eq!(Edits::default().to_shotwell(), "");
}
