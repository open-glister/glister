// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What the crop mode's Auto proposes for a photo (#116), from its pixels
//! alone, small: one of three answers.
//!
//! - A scanned print: one sheet lying on a scanner's plain bed. Its
//!   paper's edges give the crop and the angle that levels them
//!   ([`print`]).
//! - Any other photo: an angle alone, when the edges of what it shows
//!   agree on one across the picture ([`scene`]). No crop is proposed.
//! - Nothing, when neither is clear: a wrong proposal costs more than
//!   none.
//!
//! The rules and their thresholds are those of the research for #116
//! (the issue's handoff), which measured them on synthetic prints and on
//! the York Urban photos.

use crate::{MAX_STRAIGHTEN, RgbImage};

/// What Auto proposes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framing {
    /// The straightening, in degrees clockwise.
    pub degrees: f64,
    /// A scanned print's four corners, in order around, in the picture's
    /// pixels before it is straightened; `None` for an angle alone.
    pub print: Option<[(f64, f64); 4]>,
}

/// The framing Auto proposes for `image`, the photo's stored pixels,
/// scaled down, neither straightened nor cropped; `None` when it has
/// nothing to propose.
pub fn auto_framing(image: &RgbImage) -> Option<Framing> {
    let grey = Grey::of(image)?;
    print(&grey).or_else(|| scene(&grey))
}

/// The picture's intensities, a byte a pixel.
struct Grey {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

/// The smallest side a picture is read at.
const SMALLEST: usize = 32;

impl Grey {
    fn of(image: &RgbImage) -> Option<Self> {
        let (width, height) = (image.width as usize, image.height as usize);
        if width < SMALLEST || height < SMALLEST || image.pixels.len() != width * height * 3 {
            return None;
        }
        let pixels = image
            .pixels
            .chunks_exact(3)
            .map(|pixel| {
                ((54 * u32::from(pixel[0]) + 183 * u32::from(pixel[1]) + 19 * u32::from(pixel[2]))
                    >> 8) as u8
            })
            .collect();
        Some(Self {
            width,
            height,
            pixels,
        })
    }

    fn on_frame(&self, at: usize) -> bool {
        let (x, y) = (at % self.width, at / self.width);
        x == 0 || y == 0 || x == self.width - 1 || y == self.height - 1
    }

    /// The four neighbours of the pixel `at`.
    fn neighbours(&self, at: usize) -> impl Iterator<Item = usize> {
        let (x, y) = (at % self.width, at / self.width);
        [
            (x > 0).then(|| at - 1),
            (x + 1 < self.width).then(|| at + 1),
            (y > 0).then(|| at - self.width),
            (y + 1 < self.height).then(|| at + self.width),
        ]
        .into_iter()
        .flatten()
    }
}

/// How far from the bed's intensity most of the picture's rim may be,
/// and how far a pixel must be not to be bed.
const BED_SPREAD: u8 = 10;
const NOT_BED: u8 = 12;
/// The share of the picture a print covers at least, and the share of
/// its fitted rectangle it fills at least.
const PRINT_SHARE: f64 = 0.04;
const PRINT_FILLS: f64 = 0.97;
/// The step between the angles tried for a print's edges, in degrees:
/// the crop mode's.
const ANGLE_STEP: f64 = 0.1;

/// A scanned print: the picture's rim is a plain bed, and what is not
/// bed is one rectangle clear of the rim. Its angle is the one at which
/// the box around its outline is smallest.
fn print(grey: &Grey) -> Option<Framing> {
    let (width, height) = (grey.width, grey.height);
    // The bed: the median of the rim, which nearly all of it is close to.
    let rim: Vec<u8> = (0..width * height)
        .filter(|at| grey.on_frame(*at))
        .map(|at| grey.pixels[at])
        .collect();
    let share_of = |mut values: Vec<u8>, share: f64| {
        values.sort_unstable();
        values[((values.len() - 1) as f64 * share) as usize]
    };
    let bed = share_of(rim.clone(), 0.5);
    let spread = share_of(rim.iter().map(|value| value.abs_diff(bed)).collect(), 0.95);
    if spread > BED_SPREAD {
        return None;
    }
    let is_bed = |at: usize| grey.pixels[at].abs_diff(bed) <= NOT_BED;

    // The bed reached from the rim; what is left is on it, holes filled.
    let mut outside = vec![false; width * height];
    let mut reached: Vec<usize> = (0..width * height)
        .filter(|at| grey.on_frame(*at) && is_bed(*at))
        .collect();
    for at in &reached {
        outside[*at] = true;
    }
    while let Some(at) = reached.pop() {
        for next in grey.neighbours(at) {
            if !outside[next] && is_bed(next) {
                outside[next] = true;
                reached.push(next);
            }
        }
    }

    // One large thing on the bed, clear of the rim: its outline.
    let mut seen = outside.clone();
    let mut outline: Option<(usize, Vec<(f64, f64)>)> = None;
    for start in 0..width * height {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let (mut area, mut touches, mut edge) = (0, false, Vec::new());
        let mut stack = vec![start];
        while let Some(at) = stack.pop() {
            area += 1;
            touches |= grey.on_frame(at);
            if grey.neighbours(at).any(|next| outside[next]) {
                edge.push(((at % width) as f64 + 0.5, (at / width) as f64 + 0.5));
            }
            for next in grey.neighbours(at) {
                if !seen[next] {
                    seen[next] = true;
                    stack.push(next);
                }
            }
        }
        if area as f64 >= PRINT_SHARE * (width * height) as f64 {
            if touches || outline.is_some() {
                return None;
            }
            outline = Some((area, edge));
        }
    }
    let (area, outline) = outline?;

    // The box around the outline, in axes turned by each angle.
    let steps = (MAX_STRAIGHTEN / ANGLE_STEP).round() as i32;
    let boxed = |step: i32| {
        let (sin, cos) = (f64::from(step) * ANGLE_STEP).to_radians().sin_cos();
        let mut low = (f64::INFINITY, f64::INFINITY);
        let mut high = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (x, y) in &outline {
            let (along, across) = (x * cos + y * sin, y * cos - x * sin);
            low = (low.0.min(along), low.1.min(across));
            high = (high.0.max(along), high.1.max(across));
        }
        (low, high, sin, cos)
    };
    let size = |step: i32| {
        let (low, high, ..) = boxed(step);
        (high.0 - low.0) * (high.1 - low.1)
    };
    let step = (-steps..=steps).min_by(|a, b| size(*a).total_cmp(&size(*b)))?;
    // Smallest at the widest angle tried: turned further than that.
    if step.abs() == steps {
        return None;
    }
    let (low, high, sin, cos) = boxed(step);
    // From the outline's pixel centres to their outer edges.
    let (low, high) = ((low.0 - 0.5, low.1 - 0.5), (high.0 + 0.5, high.1 + 0.5));
    if (area as f64) < PRINT_FILLS * (high.0 - low.0) * (high.1 - low.1) {
        return None;
    }
    let corner = |along: f64, across: f64| (along * cos - across * sin, along * sin + across * cos);
    Some(Framing {
        // The paper's edges run at the angle found: turned back by it.
        degrees: -f64::from(step) * ANGLE_STEP,
        print: Some([
            corner(low.0, low.1),
            corner(high.0, low.1),
            corner(high.0, high.1),
            corner(low.0, high.1),
        ]),
    })
}

/// The width of a bin of edge angles, in degrees, and how many hold the
/// quarter turn an edge's angle is read within.
const BIN: f64 = 0.25;
const BINS: usize = 360;
/// The rim left out, in pixels, and the weakest edge counted (the length
/// of its gradient, in the kernel's units: six levels a pixel).
const RIM: usize = 4;
const WEAKEST_EDGE: f64 = 96.0;
/// The parts of the picture that must agree, of its four quarters, how
/// close to the whole picture's angle, and the smallest angle worth
/// proposing, in degrees.
const QUARTERS_AGREEING: usize = 3;
const AGREEMENT: f64 = 1.5;
const SMALLEST_ANGLE: f64 = 0.75;

/// The picture blurred by a bell a pixel wide (1 4 6 4 1, along then
/// down), its rim as it was: a sharp edge's pixel steps would otherwise
/// vote for their own angles.
fn smoothed(grey: &Grey) -> Vec<f32> {
    let (width, height) = (grey.width, grey.height);
    let blur = |source: &[f32], step: usize, along: usize| {
        let mut blurred = source.to_vec();
        for at in 0..source.len() {
            let position = if step == 1 { at % width } else { at / width };
            if position >= 2 && position + 2 < along {
                blurred[at] = (source[at - 2 * step]
                    + 4.0 * source[at - step]
                    + 6.0 * source[at]
                    + 4.0 * source[at + step]
                    + source[at + 2 * step])
                    / 16.0;
            }
        }
        blurred
    };
    let pixels: Vec<f32> = grey.pixels.iter().map(|value| f32::from(*value)).collect();
    blur(&blur(&pixels, 1, width), width, height)
}

/// An angle alone: the one most of the picture's edges lie at, off the
/// horizontal or the vertical, when at least three of its quarters each
/// find the same.
fn scene(grey: &Grey) -> Option<Framing> {
    let (width, height) = (grey.width, grey.height);
    let smooth = smoothed(grey);
    let at = |x: usize, y: usize| f64::from(smooth[y * width + x]);
    // The whole picture's votes, then each quarter's.
    let mut votes = vec![[0.0_f64; BINS]; 5];
    for y in RIM..height - RIM {
        for x in RIM..width - RIM {
            // Scharr's weights: of the small kernels, the truest angles.
            let across = 3.0 * (at(x + 1, y - 1) - at(x - 1, y - 1))
                + 10.0 * (at(x + 1, y) - at(x - 1, y))
                + 3.0 * (at(x + 1, y + 1) - at(x - 1, y + 1));
            let down = 3.0 * (at(x - 1, y + 1) - at(x - 1, y - 1))
                + 10.0 * (at(x, y + 1) - at(x, y - 1))
                + 3.0 * (at(x + 1, y + 1) - at(x + 1, y - 1));
            let strength = across.hypot(down);
            if strength < WEAKEST_EDGE {
                continue;
            }
            // An edge runs across its gradient: the same angle, a
            // quarter turn apart, and so the same bin.
            let degrees = down.atan2(across).to_degrees().rem_euclid(90.0);
            let bin = ((degrees / BIN) as usize).min(BINS - 1);
            let quarter = 1 + usize::from(x >= width / 2) + 2 * usize::from(y >= height / 2);
            votes[0][bin] += strength;
            votes[quarter][bin] += strength;
        }
    }
    let mut peaks = votes.iter().map(peak);
    let whole = peaks.next()??;
    let agreeing = peaks
        .flatten()
        .filter(|quarter| (quarter - whole).abs() <= AGREEMENT)
        .count();
    (agreeing >= QUARTERS_AGREEING && whole.abs() >= SMALLEST_ANGLE).then_some(Framing {
        // Edges sloping down to the right are levelled by turning back.
        degrees: -whole,
        print: None,
    })
}

/// The angle most votes lie at, from the horizontal or the vertical,
/// within the straightening's range: the votes smoothed over half a
/// degree, around the quarter turn. `None` without votes.
fn peak(votes: &[f64; BINS]) -> Option<f64> {
    // Half a degree is two bins: the bell's weights two bins either way.
    const BELL: [f64; 5] = [0.135, 0.607, 1.0, 0.607, 0.135];
    let smoothed = |bin: usize| -> f64 {
        BELL.iter()
            .enumerate()
            .map(|(offset, weight)| weight * votes[(bin + BINS + offset - 2) % BINS])
            .sum()
    };
    let within = (MAX_STRAIGHTEN / BIN) as usize;
    // Bins 0 to `within` are 0° to 15°; the last `within` are -15° to 0°.
    let best = (0..=within)
        .chain(BINS - within..BINS)
        .max_by(|a, b| smoothed(*a).total_cmp(&smoothed(*b)))?;
    if smoothed(best) <= 0.0 {
        return None;
    }
    // The top of the parabola through the peak and its neighbours.
    let (before, top, after) = (
        smoothed((best + BINS - 1) % BINS),
        smoothed(best),
        smoothed((best + 1) % BINS),
    );
    let curve = before - 2.0 * top + after;
    let shift = if curve < 0.0 {
        (0.5 * (before - after) / curve).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    let degrees = (best as f64 + 0.5 + shift) * BIN;
    Some(if degrees > 45.0 {
        degrees - 90.0
    } else {
        degrees
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that look random, the same at each run.
    struct Noise(u32);

    impl Noise {
        /// From -1 to 1.
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(self.0 >> 8) / f64::from(1 << 23) - 1.0
        }
    }

    /// A picture whose pixel at each point is `intensity` there, with a
    /// little noise: each pixel is the mean of `fine` × `fine` points of
    /// it, as a lens and a sensor smooth an edge.
    fn picture_of(
        width: u32,
        height: u32,
        fine: u32,
        intensity: impl Fn(f64, f64) -> f64,
    ) -> RgbImage {
        let mut noise = Noise(116);
        let mut pixels = Vec::new();
        let within = |index: u32| (f64::from(index) + 0.5) / f64::from(fine);
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for index in 0..fine * fine {
                    sum += intensity(
                        f64::from(x) + within(index % fine),
                        f64::from(y) + within(index / fine),
                    );
                }
                let value = sum / f64::from(fine * fine) + noise.next();
                pixels.extend([value.round().clamp(0.0, 255.0) as u8; 3]);
            }
        }
        RgbImage {
            width,
            height,
            pixels,
        }
    }

    fn picture(width: u32, height: u32, intensity: impl Fn(f64, f64) -> f64) -> RgbImage {
        picture_of(width, height, 3, intensity)
    }

    /// `point` in axes turned by `degrees` clockwise about `centre`.
    fn turned(degrees: f64, centre: (f64, f64), (x, y): (f64, f64)) -> (f64, f64) {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (dx, dy) = (x - centre.0, y - centre.1);
        (dx * cos + dy * sin, dy * cos - dx * sin)
    }

    const PAPER: (f64, f64) = (320.0, 224.0);
    const PAPER_CENTRE: (f64, f64) = (271.0, 190.0);

    /// A 320 × 224 print with a 20 px rim around its picture, off the
    /// centre of a 512 × 384 scan, turned by `degrees`.
    fn scan(degrees: f64, paper: f64, bed: f64) -> RgbImage {
        picture(512, 384, |x, y| {
            let (u, v) = turned(degrees, PAPER_CENTRE, (x, y));
            if u.abs() > PAPER.0 / 2.0 || v.abs() > PAPER.1 / 2.0 {
                bed
            } else if u.abs() > PAPER.0 / 2.0 - 20.0 || v.abs() > PAPER.1 / 2.0 - 20.0 {
                paper
            } else {
                85.0 + 35.0 * (0.05 * u).sin() * (0.07 * v).cos()
            }
        })
    }

    #[test]
    fn a_scanned_print_is_cropped_to_its_paper_and_levelled() {
        for (paper, bed) in [(180.0, 238.0), (180.0, 25.0)] {
            for degrees in [-12.0, -5.0, -1.0, 0.0, 1.0, 5.0, 12.0] {
                let framing = auto_framing(&scan(degrees, paper, bed)).expect("a print");
                assert!(
                    (framing.degrees + degrees).abs() < 0.11,
                    "{degrees} on {bed}: {}",
                    framing.degrees
                );
                // Each corner found is a corner of the paper, within two
                // pixels.
                let corners = framing.print.expect("its corners");
                for (x, y) in corners {
                    let (u, v) = turned(degrees, PAPER_CENTRE, (x, y));
                    assert!(
                        (u.abs() - PAPER.0 / 2.0).abs() < 2.0
                            && (v.abs() - PAPER.1 / 2.0).abs() < 2.0,
                        "{degrees} on {bed}: corner {x} {y}"
                    );
                }
            }
        }
    }

    #[test]
    fn what_is_not_one_print_on_a_plain_bed_is_not_cropped() {
        // Turned further than a straightening goes.
        assert_eq!(auto_framing(&scan(25.0, 180.0, 238.0)), None);
        // A print running off the scan.
        let off = picture(512, 384, |x, y| {
            if x > 200.0 && y > 100.0 && y < 300.0 {
                90.0
            } else {
                238.0
            }
        });
        assert_eq!(auto_framing(&off).and_then(|framing| framing.print), None);
        // Two prints.
        let two = picture(512, 384, |x, y| {
            let inside = |left: f64| x > left && x < left + 150.0 && y > 80.0 && y < 300.0;
            if inside(60.0) || inside(300.0) {
                90.0
            } else {
                238.0
            }
        });
        assert_eq!(auto_framing(&two).and_then(|framing| framing.print), None);
        // A round thing on a plain ground.
        let round = picture(512, 384, |x, y| {
            if (x - 256.0).hypot(y - 192.0) < 120.0 {
                90.0
            } else {
                238.0
            }
        });
        assert_eq!(auto_framing(&round).and_then(|framing| framing.print), None);
        // No plain rim at all.
        let busy = picture(512, 384, |x, y| {
            128.0 + 100.0 * (0.9 * x).sin() * (0.8 * y).cos()
        });
        assert_eq!(auto_framing(&busy).and_then(|framing| framing.print), None);
    }

    /// A wall of windows over a ground of uneven tone, turned by
    /// `degrees`; with `only_left`, the windows stop at the middle.
    fn wall(degrees: f64, only_left: bool) -> RgbImage {
        // Finely: an edge a degree or two off a pixel row otherwise shows
        // as long level steps.
        picture_of(512, 384, 8, |x, y| {
            let ground = 120.0 + 30.0 * (0.013 * x + 0.021 * y).sin();
            if only_left && x > 250.0 {
                return ground;
            }
            let (u, v) = turned(degrees, (256.0, 192.0), (x, y));
            let window = u.rem_euclid(64.0) < 36.0 && v.rem_euclid(56.0) < 30.0;
            if window { 40.0 } else { ground }
        })
    }

    #[test]
    fn a_photo_is_levelled_by_the_edges_its_quarters_agree_on() {
        for degrees in [-6.0, -2.0, 3.0, 9.0] {
            let framing = auto_framing(&wall(degrees, false)).expect("an angle");
            assert_eq!(framing.print, None, "no crop for a photo");
            assert!(
                (framing.degrees + degrees).abs() < 0.3,
                "{degrees}: {}",
                framing.degrees
            );
        }
    }

    #[test]
    fn a_photo_without_agreeing_edges_is_left_alone() {
        // Level already.
        assert_eq!(auto_framing(&wall(0.0, false)), None);
        assert_eq!(auto_framing(&wall(0.4, false)), None);
        // Edges in half of the picture only.
        assert_eq!(auto_framing(&wall(4.0, true)), None);
        // No edge at all, and a picture too small to tell.
        assert_eq!(
            auto_framing(&picture(512, 384, |x, y| 0.2 * x + 0.3 * y)),
            None
        );
        assert_eq!(auto_framing(&picture(20, 20, |_, _| 128.0)), None);
    }
}
