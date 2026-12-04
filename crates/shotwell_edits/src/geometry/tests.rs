// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use super::*;

fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> RgbImage {
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    for y in 0..height {
        for x in 0..width {
            pixels.extend_from_slice(&pixel(x, y));
        }
    }
    RgbImage {
        width,
        height,
        pixels,
    }
}

fn at(image: &RgbImage, x: u32, y: u32) -> [u8; 3] {
    let at = (y as usize * image.width as usize + x as usize) * 3;
    [image.pixels[at], image.pixels[at + 1], image.pixels[at + 2]]
}

#[test]
fn box_is_made_as_shotwell_makes_it() {
    assert_eq!(
        CropBox::new(-5, -1, 3, 4),
        CropBox {
            left: 0,
            top: 0,
            right: 3,
            bottom: 4
        }
    );
    assert_eq!(
        CropBox::new(10, 10, 4, 10),
        CropBox {
            left: 10,
            top: 10,
            right: 11,
            bottom: 11
        }
    );
}

#[test]
fn hostile_boxes_do_not_overflow() {
    let largest = CropBox::new(i32::MAX, i32::MAX, 0, 0);
    assert_eq!((largest.right, largest.bottom), (i32::MAX, i32::MAX));
    assert_eq!(largest.region(100, 50), Some((98, 48, 2, 2)));
    let (edits, problems) = crate::Edits::from_shotwell(&format!(
        "[crop]\nleft={max}\ntop={max}\nright={max}\nbottom={max}\n",
        max = i32::MAX
    ));
    assert!(problems.is_empty());
    assert_eq!(edits.geometry_size(100, 50), (2, 2));
}

#[test]
fn crop_region_is_inclusive_and_kept_inside() {
    // Inclusive bounds: 10..=19 is 10 pixels wide.
    assert_eq!(
        CropBox::new(10, 5, 19, 14).region(100, 50),
        Some((10, 5, 10, 10))
    );
    // Past the picture: clamped to its last row and column.
    assert_eq!(CropBox::new(2, 2, 50, 50).region(10, 8), Some((2, 2, 8, 6)));
    // Starting past it: moved back to leave at least 2 × 2.
    assert_eq!(
        CropBox::new(30, 30, 40, 40).region(10, 8),
        Some((8, 6, 2, 2))
    );
    // Too small to crop at all.
    assert_eq!(CropBox::new(0, 0, 1, 1).region(1, 5), None);
}

#[test]
fn crop_copies_the_region() {
    let source = image(6, 4, |x, y| [x as u8, y as u8, 0]);
    let cropped = crop(source, &CropBox::new(1, 2, 3, 3));
    assert_eq!((cropped.width, cropped.height), (3, 2));
    assert_eq!(at(&cropped, 0, 0), [1, 2, 0]);
    assert_eq!(at(&cropped, 2, 1), [3, 3, 0]);
}

#[test]
fn straightened_size_is_the_rounded_bounding_box() {
    // cos 10° = 0.984808, sin 10° = 0.173648:
    // 4000 cos + 3000 sin = 4460.18, 3000 cos + 4000 sin = 3649.02.
    assert_eq!(straightened_size(4000, 3000, 10.0), (4460, 3649));
    assert_eq!(straightened_size(4000, 3000, -10.0), (4460, 3649));
    assert_eq!(straightened_size(100, 50, 90.0), (50, 100));
    assert_eq!(straightened_size(100, 50, 0.0), (100, 50));
}

#[test]
fn quarter_turn_moves_whole_pixels_clockwise() {
    let source = image(4, 2, |x, y| [x as u8, y as u8, 9]);
    let turned = straighten(&source, 90.0);
    assert_eq!((turned.width, turned.height), (2, 4));
    // Clockwise: the bottom-left pixel comes to the top left.
    for y in 0..4 {
        for x in 0..2 {
            assert_eq!(at(&turned, x, y), [y as u8, (1 - x) as u8, 9], "({x}, {y})");
        }
    }
}

#[test]
fn straightening_turns_about_the_centre_on_black() {
    let source = image(200, 100, |_, _| [200, 100, 50]);
    let turned = straighten(&source, 5.0);
    assert_eq!(
        (turned.width, turned.height),
        straightened_size(200, 100, 5.0)
    );
    assert_eq!(
        at(&turned, turned.width / 2, turned.height / 2),
        [200, 100, 50]
    );
    // The corners of the larger canvas lie outside the turned picture.
    assert_eq!(at(&turned, 0, 0), [0, 0, 0]);
    assert_eq!(at(&turned, turned.width - 1, turned.height - 1), [0, 0, 0]);
    // A positive angle turns clockwise: the picture's top-left corner
    // becomes its highest point, 100 sin 5° = 8.7 pixels from the left;
    // its bottom-left corner the leftmost, 99.5 pixels from the top.
    // Turned the other way, both would be at the opposite ends.
    let lit = |x, y| at(&turned, x, y) != [0, 0, 0];
    let top_row: Vec<u32> = (0..turned.width).filter(|&x| lit(x, 0)).collect();
    let left_column: Vec<u32> = (0..turned.height).filter(|&y| lit(0, y)).collect();
    assert!(top_row.iter().all(|x| (5..30).contains(x)), "{top_row:?}");
    assert!(
        left_column.iter().all(|y| (80..110).contains(y)),
        "{left_column:?}"
    );
}

#[test]
fn red_eye_reduces_the_disc() {
    let mut eye = image(11, 11, |_, _| [200, 50, 100]);
    reduce_red_eye(
        &mut eye,
        &RedEye {
            center_x: 5,
            center_y: 5,
            radius: 2,
        },
    );
    // Radius 2: insets 2, 0, 0 from the disc's edge to its centre row.
    let reduced: Vec<(u32, u32)> = (0..11)
        .flat_map(|y| (0..11).map(move |x| (x, y)))
        .filter(|&(x, y)| at(&eye, x, y) == [75, 50, 100])
        .collect();
    let mut expected = vec![(5, 3)];
    for y in 4..=6 {
        expected.extend((3..=7).map(|x| (x, y)));
    }
    expected.push((5, 7));
    assert_eq!(reduced, expected);
    assert_eq!(at(&eye, 0, 0), [200, 50, 100]);
}

#[test]
fn red_eye_off_the_picture_is_harmless() {
    let mut edge = image(4, 4, |_, _| [200, 50, 100]);
    for (x, y) in [(0, 0), (5, 0), (-100, -100), (2, 40), (3, 3)] {
        reduce_red_eye(
            &mut edge,
            &RedEye {
                center_x: x,
                center_y: y,
                radius: 3,
            },
        );
    }
    assert_eq!(at(&edge, 0, 0), [75, 50, 100]);
}

#[test]
fn only_a_quarter_turn_can_be_straightened() {
    assert!(is_straightenable(90.0));
    assert!(is_straightenable(-45.5));
    assert!(!is_straightenable(90.5));
    assert!(!is_straightenable(f64::NAN));
}

#[test]
fn points_follow_the_straightened_pixels() {
    // One white pixel on black, turned by 7°: the brightest pixel of the
    // result is where its centre is mapped to.
    let (width, height, degrees) = (60, 40, 7.0);
    let source = image(width, height, |x, y| {
        if (x, y) == (45, 12) {
            [255, 255, 255]
        } else {
            [0, 0, 0]
        }
    });
    let turned = straighten(&source, degrees);
    let (x, y) = straightened_point(width, height, degrees, (45.5, 12.5));
    let brightest = (0..turned.height)
        .flat_map(|y| (0..turned.width).map(move |x| (x, y)))
        .max_by_key(|&(x, y)| at(&turned, x, y)[0])
        .expect("pixels");
    assert_eq!(brightest, (x.floor() as u32, y.floor() as u32));
    // And back.
    let (back_x, back_y) = unstraightened_point(width, height, degrees, (x, y));
    assert!((back_x - 45.5).abs() < 1e-9 && (back_y - 12.5).abs() < 1e-9);
    assert_eq!(
        straightened_point(width, height, 0.0, (3.0, 4.0)),
        (3.0, 4.0)
    );
}
