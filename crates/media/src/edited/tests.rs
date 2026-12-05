// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The frames faces live in, pinned against the pixels: a green square is
//! found where the face scanner's decode shows it, and where the mapped box
//! says in the edited picture.

use super::*;
use crate::metadata::{CaptureModes, PhotoMetadata};
use crate::{decode_photo, synthetic};

const ORIENTATIONS: [Orientation; 8] = [
    Orientation::Normal,
    Orientation::FlipHorizontal,
    Orientation::Rotate180,
    Orientation::FlipVertical,
    Orientation::Transpose,
    Orientation::Rotate90,
    Orientation::Transverse,
    Orientation::Rotate270,
];

/// 240 × 160 stored pixels, grey, with a green square at stored x 150 to
/// 189 and y 40 to 79, in a JPEG whose file says `orientation`.
fn photo(path: &Path, orientation: Orientation) {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 240,
        height: 160,
        orientation,
        captured: None,
        camera_make: None,
        camera_model: None,
        lens: None,
        f_number: None,
        exposure_time: None,
        iso: None,
        focal_length_mm: None,
        focal_length_35mm: None,
        gps: None,
        title: None,
        comment: None,
        image_description: None,
        capture_modes: CaptureModes::default(),
    };
    let pixels: Vec<u8> = (0..240 * 160)
        .flat_map(|index| {
            let (x, y) = (index % 240, index / 240);
            if (150..190).contains(&x) && (40..80).contains(&y) {
                [30, 200, 30]
            } else {
                [120, 120, 120]
            }
        })
        .collect();
    let bytes = synthetic::jpeg(&pixels, 240, 160, &metadata, None).expect("encode");
    std::fs::write(path, bytes).expect("write photo");
}

fn is_green(image: &Thumbnail, x: f32, y: f32) -> bool {
    let (x, y) = (x as usize, y as usize);
    let at = (y * image.width as usize + x) * 3;
    let pixel = &image.pixels[at..at + 3];
    pixel[1] > 150 && pixel[0] < 100 && pixel[2] < 100
}

/// The middle of `face` in `image`.
fn middle(image: &Thumbnail, face: Fractions) -> (f32, f32) {
    (
        (face.x + face.width / 2.0) * image.width as f32,
        (face.y + face.height / 2.0) * image.height as f32,
    )
}

#[test]
fn orientations_map_points_both_ways() {
    for orientation in ORIENTATIONS {
        for point in [(0.0, 0.0), (10.5, 3.25), (240.0, 160.0)] {
            let stored = to_stored(orientation, 240, 160, point);
            assert_eq!(
                to_upright(orientation, 240, 160, stored),
                point,
                "{orientation:?}"
            );
        }
    }
}

#[test]
fn face_boxes_follow_the_edits_both_ways() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("photo.jpg");
    // Turned a quarter clockwise by its file; Shotwell shows it turned the
    // other way, straightened and cropped.
    photo(&path, Orientation::Rotate90);
    let edited = Edited::from_shotwell(
        "[straighten]\nangle=4\n[crop]\nleft=20\ntop=10\nright=219\nbottom=149\n",
        Orientation::Rotate270,
    )
    .expect("edits");
    let frames = edited.face_frames(&path).expect("frames");
    assert_eq!(
        frames,
        edited.face_frames_of(240, 160, Orientation::Rotate90)
    );

    // The face scanner's frame: the file's own orientation. Stored
    // (150..190, 40..80) shows at x 160 - 80 to 160 - 40, y 150 to 190.
    let face = Fractions {
        x: 80.0 / 160.0,
        y: 150.0 / 240.0,
        width: 40.0 / 160.0,
        height: 40.0 / 240.0,
    };
    let upright = decode_photo(&path, &gio::Cancellable::new()).expect("decode");
    assert_eq!((upright.width, upright.height), (160, 240));
    let (x, y) = middle(&upright, face);
    assert!(is_green(&upright, x, y));

    // In the edited picture, the box lands on the same square.
    let shown = frames.to_edited(face).expect("inside the crop");
    let picture = edited
        .render(&path, &gio::Cancellable::new(), None)
        .expect("render");
    assert_eq!(
        (picture.width, picture.height),
        edited.displayed_size(240, 160)
    );
    let (x, y) = middle(&picture, shown);
    assert!(is_green(&picture, x, y), "{shown:?}");
    // Straightened, the box around the turned square is a little larger.
    let (width, height) = (
        shown.width * picture.width as f32,
        shown.height * picture.height as f32,
    );
    assert!((40.0..46.0).contains(&width) && (40.0..46.0).contains(&height));

    // Drawn there, it is stored around the original square.
    let stored = frames.to_original(shown).expect("inside the photo");
    let (x, y) = middle(&upright, stored);
    assert!(
        (x - 100.0).abs() < 1.0 && (y - 170.0).abs() < 1.0,
        "{stored:?}"
    );
    assert!(stored.x <= face.x && stored.x + stored.width >= face.x + face.width);

    // A face the crop leaves out is not shown.
    let outside = Fractions {
        x: 0.0,
        y: 0.0,
        width: 0.05,
        height: 0.03,
    };
    assert_eq!(frames.to_edited(outside), None);
}
