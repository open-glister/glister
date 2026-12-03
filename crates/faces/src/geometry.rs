// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Points, boxes and box overlap.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// Axis-aligned box: top-left corner and size.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn area(&self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    fn intersection(&self, other: &Rect) -> f32 {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        (right - left).max(0.0) * (bottom - top).max(0.0)
    }

    /// Intersection over union, 0 when the boxes do not overlap.
    pub fn iou(&self, other: &Rect) -> f32 {
        let intersection = self.intersection(other);
        let union = self.area() + other.area() - intersection;
        if union > 0.0 {
            intersection / union
        } else {
            0.0
        }
    }

    /// Share of the smaller box inside the other: 1 when one box contains
    /// the other, whatever their sizes. Never below [`Rect::iou`].
    pub fn overlap_of_smaller(&self, other: &Rect) -> f32 {
        let smaller = self.area().min(other.area());
        if smaller > 0.0 {
            self.intersection(other) / smaller
        } else {
            0.0
        }
    }

    /// The box with both axes multiplied, e.g. pixels to 0..1 fractions.
    pub fn scaled(&self, sx: f32, sy: f32) -> Rect {
        Rect {
            x: self.x * sx,
            y: self.y * sy,
            width: self.width * sx,
            height: self.height * sy,
        }
    }
}

impl Point {
    pub fn scaled(&self, sx: f32, sy: f32) -> Point {
        Point {
            x: self.x * sx,
            y: self.y * sy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Rect;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn iou_of_identical_disjoint_and_half_overlapping_boxes() {
        let a = rect(0.0, 0.0, 2.0, 2.0);
        assert_eq!(a.iou(&a), 1.0);
        assert_eq!(a.iou(&rect(5.0, 5.0, 1.0, 1.0)), 0.0);
        // Overlap 1×2 = 2, union 4 + 4 − 2 = 6.
        assert!((a.iou(&rect(1.0, 0.0, 2.0, 2.0)) - 1.0 / 3.0).abs() < 1e-6);
        assert_eq!(rect(0.0, 0.0, 0.0, 0.0).iou(&rect(0.0, 0.0, 0.0, 0.0)), 0.0);
    }

    #[test]
    fn overlap_of_smaller_sees_a_box_inside_another() {
        let outer = rect(0.0, 0.0, 10.0, 10.0);
        let inner = rect(2.0, 2.0, 6.0, 6.0);
        assert!(outer.iou(&inner) < 0.5);
        assert_eq!(outer.overlap_of_smaller(&inner), 1.0);
        assert_eq!(inner.overlap_of_smaller(&outer), 1.0);
        // Half of the 2×2 box lies inside.
        assert_eq!(outer.overlap_of_smaller(&rect(9.0, 0.0, 2.0, 2.0)), 0.5);
    }
}
