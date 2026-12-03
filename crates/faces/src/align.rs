// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Five-point alignment to SFace's 112×112 input.
//!
//! A similarity transform (rotation, uniform scale, translation) maps the
//! detected landmarks onto the ArcFace template that OpenCV's
//! `FaceRecognizerSF::alignCrop` uses. In 2-D its least-squares fit is
//! linear, so it has a closed form; it equals Umeyama's estimate whenever
//! that estimate is not a reflection, which faces never need.
//!
//! The crop is sampled from the full-resolution decode so small faces keep
//! their detail. Large faces shrink by 5× and more, so each output pixel
//! averages a k×k grid of bilinear samples over its footprint instead of
//! taking one sample, which would alias.

use glister_media::Thumbnail;

use crate::geometry::Point;

/// Side of the aligned crop, in pixels.
pub const ALIGNED_SIZE: usize = 112;
/// Upper bound on the supersampling grid side. 4×4 bilinear samples per
/// crop pixel keep a large face (500 px and more) from aliasing at about
/// 2 ms; 8×8 cost 9 ms per face for no visible gain at 112 px.
const MAX_SUPERSAMPLING: usize = 4;

/// Landmark positions in the 112×112 crop: eyes, nose tip, mouth corners.
pub const TEMPLATE: [Point; 5] = [
    Point {
        x: 38.2946,
        y: 51.6963,
    },
    Point {
        x: 73.5318,
        y: 51.5014,
    },
    Point {
        x: 56.0252,
        y: 71.7366,
    },
    Point {
        x: 41.5493,
        y: 92.3655,
    },
    Point {
        x: 70.7299,
        y: 92.2041,
    },
];

/// `x' = a·x − b·y + tx`, `y' = b·x + a·y + ty`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Similarity {
    a: f32,
    b: f32,
    tx: f32,
    ty: f32,
}

impl Similarity {
    /// Least-squares similarity taking `from` onto `to`.
    pub fn estimate(from: &[Point; 5], to: &[Point; 5]) -> Similarity {
        let mean = |points: &[Point; 5]| {
            let (x, y) = points
                .iter()
                .fold((0.0, 0.0), |(x, y), p| (x + p.x, y + p.y));
            Point {
                x: x / 5.0,
                y: y / 5.0,
            }
        };
        let (from_mean, to_mean) = (mean(from), mean(to));
        let (mut dot, mut cross, mut norm) = (0.0, 0.0, 0.0);
        for (p, q) in from.iter().zip(to) {
            let (sx, sy) = (p.x - from_mean.x, p.y - from_mean.y);
            let (dx, dy) = (q.x - to_mean.x, q.y - to_mean.y);
            dot += sx * dx + sy * dy;
            cross += sx * dy - sy * dx;
            norm += sx * sx + sy * sy;
        }
        // Five coincident landmarks carry no geometry; the identity keeps
        // the arithmetic finite and the crop is then simply useless.
        let (a, b) = if norm > f32::EPSILON {
            (dot / norm, cross / norm)
        } else {
            (1.0, 0.0)
        };
        Similarity {
            a,
            b,
            tx: to_mean.x - (a * from_mean.x - b * from_mean.y),
            ty: to_mean.y - (b * from_mean.x + a * from_mean.y),
        }
    }

    pub fn apply(&self, p: Point) -> Point {
        Point {
            x: self.a * p.x - self.b * p.y + self.tx,
            y: self.b * p.x + self.a * p.y + self.ty,
        }
    }

    /// Length multiplier from the source to the destination.
    pub fn scale(&self) -> f32 {
        self.a.hypot(self.b)
    }

    fn inverse(&self) -> Similarity {
        let norm = self.a * self.a + self.b * self.b;
        let (a, b) = (self.a / norm, -self.b / norm);
        Similarity {
            a,
            b,
            tx: -(a * self.tx - b * self.ty),
            ty: -(b * self.tx + a * self.ty),
        }
    }
}

/// A face warped onto the template: packed RGB8, [`ALIGNED_SIZE`] square.
#[derive(Clone, Debug, PartialEq)]
pub struct AlignedFace {
    pub pixels: Vec<u8>,
    /// Source-to-crop transform that produced it.
    pub transform: Similarity,
}

/// Warps the face with `landmarks` (pixels of `image`) onto the template.
/// Pixels outside the image are black, as with OpenCV's `warpAffine`.
pub fn align(image: &Thumbnail, landmarks: &[Point; 5]) -> AlignedFace {
    let transform = Similarity::estimate(landmarks, &TEMPLATE);
    let inverse = transform.inverse();
    // Source pixels covered by one crop pixel, rounded up.
    let samples = ((1.0 / transform.scale()).ceil() as usize).clamp(1, MAX_SUPERSAMPLING);
    let step = 1.0 / samples as f32;
    let weight = 1.0 / (samples * samples) as f32;

    let mut pixels = Vec::with_capacity(ALIGNED_SIZE * ALIGNED_SIZE * 3);
    for v in 0..ALIGNED_SIZE {
        for u in 0..ALIGNED_SIZE {
            let mut sum = [0.0_f32; 3];
            for j in 0..samples {
                for i in 0..samples {
                    // Sub-sample centres spread over the pixel's footprint,
                    // centred on the integer position (OpenCV's convention).
                    let point = inverse.apply(Point {
                        x: u as f32 + (i as f32 + 0.5) * step - 0.5,
                        y: v as f32 + (j as f32 + 0.5) * step - 0.5,
                    });
                    let rgb = bilinear(image, point);
                    for (total, channel) in sum.iter_mut().zip(rgb) {
                        *total += channel;
                    }
                }
            }
            pixels.extend(sum.map(|total| (total * weight).round().clamp(0.0, 255.0) as u8));
        }
    }
    AlignedFace { pixels, transform }
}

/// Bilinear RGB sample; pixels outside the image count as black.
fn bilinear(image: &Thumbnail, point: Point) -> [f32; 3] {
    let (x0, y0) = (point.x.floor(), point.y.floor());
    let (fx, fy) = (point.x - x0, point.y - y0);
    let (width, height) = (image.width as i64, image.height as i64);
    let pixel = |x: i64, y: i64| -> [f32; 3] {
        if x < 0 || y < 0 || x >= width || y >= height {
            return [0.0; 3];
        }
        let at = (y * width + x) as usize * 3;
        let rgb = &image.pixels[at..at + 3];
        [f32::from(rgb[0]), f32::from(rgb[1]), f32::from(rgb[2])]
    };
    let (x, y) = (x0 as i64, y0 as i64);
    let (p00, p10, p01, p11) = (
        pixel(x, y),
        pixel(x + 1, y),
        pixel(x, y + 1),
        pixel(x + 1, y + 1),
    );
    std::array::from_fn(|c| {
        let top = p00[c] + (p10[c] - p00[c]) * fx;
        let bottom = p01[c] + (p11[c] - p01[c]) * fx;
        top + (bottom - top) * fy
    })
}

#[cfg(test)]
mod tests {
    use super::{ALIGNED_SIZE, Similarity, TEMPLATE, align};
    use crate::geometry::Point;
    use glister_media::Thumbnail;

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
    }

    #[test]
    fn recovers_an_exact_similarity() {
        // Rotate the template by 30°, scale it by 3 and move it.
        let (sin, cos) = 30.0_f32.to_radians().sin_cos();
        let moved = TEMPLATE.map(|p| Point {
            x: 3.0 * (cos * p.x - sin * p.y) + 400.0,
            y: 3.0 * (sin * p.x + cos * p.y) + 250.0,
        });
        let transform = Similarity::estimate(&moved, &TEMPLATE);
        for (source, target) in moved.iter().zip(TEMPLATE) {
            assert!(close(transform.apply(*source), target));
        }
        assert!((transform.scale() - 1.0 / 3.0).abs() < 1e-5);
        let back = transform.inverse();
        assert!(close(back.apply(TEMPLATE[2]), moved[2]));
    }

    #[test]
    fn identity_alignment_copies_the_crop() {
        // A 112×112 gradient whose landmarks already sit on the template.
        let pixels = (0..ALIGNED_SIZE * ALIGNED_SIZE)
            .flat_map(|i| {
                let (x, y) = (i % ALIGNED_SIZE, i / ALIGNED_SIZE);
                [x as u8, y as u8, 7]
            })
            .collect();
        let image = Thumbnail {
            width: ALIGNED_SIZE as u32,
            height: ALIGNED_SIZE as u32,
            pixels,
        };
        let face = align(&image, &TEMPLATE);
        assert_eq!(face.pixels.len(), image.pixels.len());
        let max_error = face
            .pixels
            .iter()
            .zip(&image.pixels)
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(max_error <= Some(1), "max error {max_error:?}");
    }

    #[test]
    fn degenerate_landmarks_do_not_produce_nan() {
        let transform = Similarity::estimate(&[Point { x: 5.0, y: 5.0 }; 5], &TEMPLATE);
        let point = transform.apply(Point { x: 0.0, y: 0.0 });
        assert!(point.x.is_finite() && point.y.is_finite());
    }
}
