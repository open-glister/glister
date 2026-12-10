// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What the crop mode's Auto proposes for a photo (#116, #121), from its
//! pixels alone, small: one of three answers.
//!
//! - A scanned print: one sheet lying on a scanner's plain bed. Its
//!   picture's sides give the angle that levels them and the crop, taken
//!   a little inside them: neither the bed nor the paper's own plain
//!   border shows ([`print`]).
//! - Any other photo: an angle alone, when the edges of what it shows
//!   agree on one across the picture ([`scene`]). No crop is proposed.
//! - Nothing, when neither is clear: a wrong proposal costs more than
//!   none.
//!
//! The scene's rule and its thresholds are those of the research for
//! #116 (the issue's handoff), which measured them on the York Urban
//! photos. The print's were measured for #121 on pictures laid on
//! synthetic beds: even or not, with the sheet's shadow, dust, a lid's
//! shadow, a border or none, and a print running off the scan.

use crate::{MAX_STRAIGHTEN, RgbImage};

/// What Auto proposes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framing {
    /// The straightening, in degrees clockwise.
    pub degrees: f64,
    /// The four corners of a scanned print's picture, in order around, in
    /// the scan's pixels before it is straightened; `None` for an angle
    /// alone.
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

    /// The centre of the pixel `at`.
    fn centre(&self, at: usize) -> (f64, f64) {
        (
            (at % self.width) as f64 + 0.5,
            (at / self.width) as f64 + 0.5,
        )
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

/// The share of the rim that must be ground, and how far from the
/// ground's intensity it may be: a lid's shadow along one side of a scan
/// is not ground.
const RIM_GROUND: f64 = 0.6;
const GROUND_SPREAD: u8 = 10;
/// How far from the ground's intensity a pixel of it may be: as far as
/// this share of the rim is, and a margin, but no further than the last.
/// An even bed is told from a pale sky by little.
const RIM_SPREAD: f64 = 0.9;
const GROUND_MARGIN: u8 = 4;
const NOT_GROUND: u8 = 12;
/// How far a mark reaches from its middle, in pixels, when too thin to
/// count: a sheet's shadow on the bed, dust and scratches.
const THIN: usize = 2;
/// The share of the region a sheet covers at least, the share of its
/// rectangle it fills at least, and the share of it that may lie past
/// that rectangle.
const SHEET_SHARE: f64 = 0.04;
const SHEET_FILLS: f64 = 0.85;
const SHEET_SPILLS: f64 = 0.03;
/// The step between the angles tried for a sheet's sides, in degrees:
/// the crop mode's. They are tried a degree apart first.
const ANGLE_STEP: f64 = 0.1;
const COARSE: i32 = 10;
/// How far inside the sides found the rectangle is taken, in pixels: the
/// pixels along a side are part ground, and a crop shows no border.
const INSIDE: f64 = 1.5;
/// The share of its paper a picture covers at least: a border is narrow.
/// What covers less is a part of the picture, as a window in a dark wall.
const PICTURE_SHARE: f64 = 0.6;
/// How many of a sheet's sides may run off the region: a print pushed
/// into the scanner's corner does by two. What does by three is a part
/// of the picture, as the land under a white sky.
const SIDES_OFF: usize = 2;

/// The sine and cosine of `step` angle steps.
fn turn(step: i32) -> (f64, f64) {
    (f64::from(step) * ANGLE_STEP).to_radians().sin_cos()
}

/// A rectangle in the picture: in axes turned by `step` angle steps,
/// from `low` to `high`, along then across.
#[derive(Clone, Copy)]
struct Sheet {
    step: i32,
    /// The sine and cosine of its angle.
    turn: (f64, f64),
    low: (f64, f64),
    high: (f64, f64),
}

impl Sheet {
    fn new(step: i32, low: (f64, f64), high: (f64, f64)) -> Self {
        Self {
            step,
            turn: turn(step),
            low,
            high,
        }
    }

    /// `point` of the picture, in its axes.
    fn turned(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (sin, cos) = self.turn;
        (x * cos + y * sin, y * cos - x * sin)
    }

    /// Its corners in the picture, in order around.
    fn corners(&self) -> [(f64, f64); 4] {
        let (sin, cos) = self.turn;
        let corner =
            |along: f64, across: f64| (along * cos - across * sin, along * sin + across * cos);
        [
            corner(self.low.0, self.low.1),
            corner(self.high.0, self.low.1),
            corner(self.high.0, self.high.1),
            corner(self.low.0, self.high.1),
        ]
    }

    /// `amount` smaller on every side.
    fn shrunk(&self, amount: f64) -> Self {
        Self {
            low: (self.low.0 + amount, self.low.1 + amount),
            high: (self.high.0 - amount, self.high.1 - amount),
            ..*self
        }
    }

    fn size(&self) -> f64 {
        (self.high.0 - self.low.0) * (self.high.1 - self.low.1)
    }

    /// Whether `point`, in its axes, is in it.
    fn holds(&self, (along, across): (f64, f64)) -> bool {
        along >= self.low.0 && along <= self.high.0 && across >= self.low.1 && across <= self.high.1
    }
}

/// A scanned print: a sheet on the scanner's plain bed, and the picture
/// on that sheet when the paper has a plain border of its own. The crop
/// is the picture, without bed or border, at the angle of its sides.
fn print(grey: &Grey) -> Option<Framing> {
    let scan = Sheet::new(0, (0.0, 0.0), (grey.width as f64, grey.height as f64));
    let paper = sheet(grey, &scan)?;
    // Clear of the marks along the paper's sides, as its shadow.
    let picture = sheet(grey, &paper.shrunk(THIN as f64))
        .filter(|picture| picture.size() >= PICTURE_SHARE * paper.size())
        .unwrap_or(paper);
    Some(Framing {
        // The sides run at the angle found: turned back by it.
        degrees: -f64::from(picture.step) * ANGLE_STEP,
        print: Some(picture.corners()),
    })
}

/// The one rectangle lying on the plain ground of `region`: the region's
/// rim gives the ground, what the ground does not reach from the rim
/// lies on it, and the largest such thing is a sheet when it fills a
/// rectangle. Its angle is the one at which its rows and columns are
/// fullest. The rectangle is taken within the region, and a little
/// inside its sides.
fn sheet(grey: &Grey, region: &Sheet) -> Option<Sheet> {
    let (width, height) = (grey.width, grey.height);
    let inside: Vec<bool> = (0..width * height)
        .map(|at| region.holds(region.turned(grey.centre(at))))
        .collect();
    let on_rim = |at: usize| grey.on_frame(at) || grey.neighbours(at).any(|next| !inside[next]);
    let rim: Vec<usize> = (0..width * height)
        .filter(|at| inside[*at] && on_rim(*at))
        .collect();
    if rim.is_empty() {
        return None;
    }
    // The ground: the median of the rim, which most of it is close to. A
    // pixel is ground when as close to it as nearly all of the rim, and
    // a little more.
    let mut tones: Vec<u8> = rim.iter().map(|at| grey.pixels[*at]).collect();
    tones.sort_unstable();
    let ground = tones[tones.len() / 2];
    let mut spreads: Vec<u8> = tones.iter().map(|tone| tone.abs_diff(ground)).collect();
    spreads.sort_unstable();
    let spread_of = |share: f64| spreads[((spreads.len() - 1) as f64 * share) as usize];
    if spread_of(RIM_GROUND) > GROUND_SPREAD {
        return None;
    }
    let near = spread_of(RIM_SPREAD)
        .saturating_add(GROUND_MARGIN)
        .min(NOT_GROUND);

    // What is not ground, without its thin marks: worn away, then grown
    // back.
    let marks: Vec<bool> = (0..width * height)
        .map(|at| inside[at] && grey.pixels[at].abs_diff(ground) > near)
        .collect();
    let marks = grown(&grown(&marks, width, false), width, true);

    // The ground reached from the rim; what is left lies on it, holes
    // filled.
    let mut outside: Vec<bool> = inside.iter().map(|inside| !inside).collect();
    let mut reached: Vec<usize> = rim.into_iter().filter(|at| !marks[*at]).collect();
    for at in &reached {
        outside[*at] = true;
    }
    while let Some(at) = reached.pop() {
        for next in grey.neighbours(at) {
            if !outside[next] && !marks[next] {
                outside[next] = true;
                reached.push(next);
            }
        }
    }

    // The largest thing on the ground. Another as large makes two prints,
    // unless it runs off the region, as a lid's shadow does.
    let large = SHEET_SHARE * inside.iter().filter(|inside| **inside).count() as f64;
    let mut seen = outside;
    let mut largest: (Vec<usize>, bool) = (Vec::new(), false);
    for start in 0..width * height {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let (mut thing, mut next_up, mut runs_off) = (vec![start], 0, false);
        while next_up < thing.len() {
            let at = thing[next_up];
            next_up += 1;
            runs_off |= on_rim(at);
            for next in grey.neighbours(at) {
                if !seen[next] {
                    seen[next] = true;
                    thing.push(next);
                }
            }
        }
        let smaller = if thing.len() > largest.0.len() {
            std::mem::replace(&mut largest, (thing, runs_off))
        } else {
            (thing, runs_off)
        };
        if !smaller.1 && smaller.0.len() as f64 >= large {
            return None;
        }
    }
    let points: Vec<(f64, f64)> = largest.0.iter().map(|at| grey.centre(*at)).collect();
    if (points.len() as f64) < large {
        return None;
    }
    let mut thing = vec![false; width * height];
    for at in largest.0 {
        thing[at] = true;
    }
    let (rows, columns) = (
        runs(height, width, |row, x| thing[row * width + x]),
        runs(width, height, |column, y| thing[y * width + column]),
    );

    // How full the thing's rows and columns are, in axes turned by each
    // angle: fullest along a rectangle's sides.
    let steps = (MAX_STRAIGHTEN / ANGLE_STEP).round() as i32;
    let fullest = |candidates: &mut dyn Iterator<Item = i32>| {
        candidates
            .map(|step| {
                let (along, across) = profiles(&rows, &columns, step);
                (step, along.fullness() + across.fullness())
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(step, _)| step)
    };
    let coarse = fullest(&mut (-steps..=steps).step_by(COARSE as usize))?;
    let around = (coarse - COARSE + 1).max(-steps)..=(coarse + COARSE - 1).min(steps);
    let step = fullest(&mut around.into_iter())?;
    // Fullest at the widest angle tried: turned further than that.
    if step.abs() == steps {
        return None;
    }

    // Its sides: its outermost columns, then rows, at least half as full
    // as its fullest.
    let (along, across) = profiles(&rows, &columns, step);
    let (left, right) = along.sides()?;
    let (top, bottom) = across.sides()?;
    let mut found = Sheet::new(step, (left, top), (right, bottom));
    let within = points
        .iter()
        .filter(|point| found.holds(found.turned(**point)))
        .count() as f64;
    let size = (right - left) * (bottom - top);
    if size < large
        || within < SHEET_FILLS * size
        || points.len() as f64 - within > SHEET_SPILLS * size
    {
        return None;
    }

    // Within the region: a side with a corner at the region's edge or
    // past it is moved in until it is not.
    let room = region.shrunk(1.0);
    let mut moved = [false; 4];
    loop {
        let mut off = [false; 4];
        for (index, corner) in found.corners().into_iter().enumerate() {
            let (along, across) = region.turned(corner);
            // The corners go around from the first of each side.
            let (side, level) = (if index % 3 == 0 { 0 } else { 1 }, 2 + index / 2);
            off[side] |= along < room.low.0 || along > room.high.0;
            off[level] |= across < room.low.1 || across > room.high.1;
        }
        if off == [false; 4] {
            break;
        }
        for (index, off) in off.into_iter().enumerate() {
            if off {
                moved[index] = true;
                match index {
                    0 => found.low.0 += 0.5,
                    1 => found.high.0 -= 0.5,
                    2 => found.low.1 += 0.5,
                    _ => found.high.1 -= 0.5,
                }
            }
        }
        let size = (found.high.0 - found.low.0) * (found.high.1 - found.low.1);
        if found.high.0 <= found.low.0 || found.high.1 <= found.low.1 || size < large {
            return None;
        }
    }
    (moved.into_iter().filter(|moved| *moved).count() <= SIDES_OFF).then(|| found.shrunk(INSIDE))
}

/// `mask` with `value` grown [`THIN`] pixels each way.
fn grown(mask: &[bool], width: usize, value: bool) -> Vec<bool> {
    let height = mask.len() / width;
    let grown = |near: bool| if near { value } else { !value };
    let along: Vec<bool> = (0..mask.len())
        .map(|at| {
            let (x, row) = (at % width, at - at % width);
            let near = &mask[row + x.saturating_sub(THIN)..row + (x + THIN + 1).min(width)];
            grown(near.contains(&value))
        })
        .collect();
    (0..mask.len())
        .map(|at| {
            let (x, y) = (at % width, at / width);
            let mut near = y.saturating_sub(THIN)..(y + THIN + 1).min(height);
            grown(near.any(|y| along[y * width + x] == value))
        })
        .collect()
}

/// The pixels `from` to `to`, the last left out, of the row or column
/// `line` of the picture.
struct Run {
    line: usize,
    from: usize,
    to: usize,
}

/// The runs of pixels `marked` in each of `lines` rows or columns
/// `length` long.
fn runs(lines: usize, length: usize, marked: impl Fn(usize, usize) -> bool) -> Vec<Run> {
    let mut runs = Vec::new();
    for line in 0..lines {
        let mut from = None;
        for at in 0..=length {
            if at < length && marked(line, at) {
                from.get_or_insert(at);
            } else if let Some(from) = from.take() {
                runs.push(Run { line, from, to: at });
            }
        }
    }
    runs
}

/// How many of a thing's pixels lie in each row or column of turned
/// axes, a pixel wide, the first starting at `start`.
struct Profile {
    start: f64,
    counts: Vec<f64>,
}

impl Profile {
    /// The profile of `spans`: each lays its pixels (the third number)
    /// evenly from its first number to its second.
    fn of(spans: &[(f64, f64, f64)]) -> Self {
        let start = spans
            .iter()
            .map(|span| span.0)
            .fold(f64::INFINITY, f64::min);
        let end = spans.iter().map(|span| span.1).fold(start, f64::max);
        let mut counts = vec![0.0; (end - start) as usize + 1];
        for (low, high, pixels) in spans {
            let (low, high) = (low - start, high - start);
            let each = pixels / (high - low);
            for row in low as usize..=(high as usize).min(counts.len() - 1) {
                let covered = high.min(row as f64 + 1.0) - low.max(row as f64);
                counts[row] += each * covered;
            }
        }
        Self { start, counts }
    }

    /// How full its rows are: the sum of their squares, which the same
    /// pixels in fewer rows make larger.
    fn fullness(&self) -> f64 {
        self.counts.iter().map(|count| count * count).sum()
    }

    /// Its first and last rows at least half as full as the fullest:
    /// where the first starts and the last ends.
    fn sides(&self) -> Option<(f64, f64)> {
        let half = self.counts.iter().copied().fold(0.0, f64::max) / 2.0;
        let full = |count: &f64| *count >= half && half > 0.0;
        let first = self.counts.iter().position(full)?;
        let last = self.counts.iter().rposition(full)?;
        Some((self.start + first as f64, self.start + last as f64 + 1.0))
    }
}

/// The profiles of a thing along, then across, axes turned by `step`
/// angle steps, from its runs in the picture's `rows` and `columns`. A
/// run of a row lies across the turned rows it slopes through, and is as
/// thick as a pixel; so does a run of a column along.
fn profiles(rows: &[Run], columns: &[Run], step: i32) -> (Profile, Profile) {
    let (sin, cos) = turn(step);
    let spans = |runs: &[Run], slope: f64| -> Vec<(f64, f64, f64)> {
        runs.iter()
            .map(|run| {
                let level = (run.line as f64 + 0.5) * cos;
                let (from, to) = (run.from as f64 * slope, run.to as f64 * slope);
                (
                    level + from.min(to) - cos / 2.0,
                    level + from.max(to) + cos / 2.0,
                    (run.to - run.from) as f64,
                )
            })
            .collect()
    };
    (
        Profile::of(&spans(columns, sin)),
        Profile::of(&spans(rows, -sin)),
    )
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
    /// The paper's border around its picture.
    const BORDER: f64 = 20.0;

    /// A 320 × 224 print with a 20 px border around its picture, off the
    /// centre of a 512 × 384 scan, turned by `degrees`; `marked` gives
    /// the intensity of what else the scan shows at a point: of the
    /// scan, then of the paper's own axes.
    fn marked_scan(
        degrees: f64,
        paper: f64,
        bed: f64,
        marked: impl Fn((f64, f64), (f64, f64)) -> Option<f64>,
    ) -> RgbImage {
        picture(512, 384, |x, y| {
            let (u, v) = turned(degrees, PAPER_CENTRE, (x, y));
            if let Some(mark) = marked((x, y), (u, v)) {
                mark
            } else if u.abs() > PAPER.0 / 2.0 || v.abs() > PAPER.1 / 2.0 {
                bed
            } else if u.abs() > PAPER.0 / 2.0 - BORDER || v.abs() > PAPER.1 / 2.0 - BORDER {
                paper
            } else {
                85.0 + 35.0 * (0.05 * u).sin() * (0.07 * v).cos()
            }
        })
    }

    fn scan(degrees: f64, paper: f64, bed: f64) -> RgbImage {
        marked_scan(degrees, paper, bed, |_, _| None)
    }

    /// Checks that `framing` levels the print turned by `degrees` and
    /// crops it to its picture: no corner past the picture's, none more
    /// than three pixels inside them.
    fn assert_picture(framing: Option<Framing>, degrees: f64, case: &str) {
        let found = framing.and_then(|framing| Some((framing.degrees, framing.print?)));
        assert!(found.is_some(), "{case} at {degrees}: {framing:?}");
        let (levelled, corners) = found.expect("checked above");
        assert!(
            (levelled + degrees).abs() < 0.25,
            "{case} at {degrees}: {levelled}"
        );
        for (x, y) in corners {
            let (u, v) = turned(degrees, PAPER_CENTRE, (x, y));
            let inside = (
                PAPER.0 / 2.0 - BORDER - u.abs(),
                PAPER.1 / 2.0 - BORDER - v.abs(),
            );
            assert!(
                (0.0..3.0).contains(&inside.0) && (0.0..3.0).contains(&inside.1),
                "{case} at {degrees}: corner {x} {y}, {inside:?} inside"
            );
        }
    }

    const ANGLES: [f64; 7] = [-12.0, -5.0, -1.0, 0.0, 1.0, 5.0, 12.0];

    #[test]
    fn a_scanned_print_is_cropped_to_its_picture_without_border_and_levelled() {
        // A grey border on a light bed and on a dark one, a white border
        // on a dark bed, and a border the bed's own colour.
        for (paper, bed) in [(180.0, 238.0), (180.0, 25.0), (250.0, 25.0), (238.0, 238.0)] {
            for degrees in ANGLES {
                assert_picture(
                    auto_framing(&scan(degrees, paper, bed)),
                    degrees,
                    &format!("{paper} on {bed}"),
                );
            }
        }
    }

    #[test]
    fn thin_marks_on_the_bed_do_not_move_the_crop() {
        for degrees in ANGLES {
            // The sheet's shadow past two of its sides, a scratch across
            // the bed, and the lid's shadow along the scan's left side.
            let marked = marked_scan(degrees, 244.0, 238.0, |(x, y), (u, v)| {
                let past = (u - PAPER.0 / 2.0, v - PAPER.1 / 2.0);
                let shadow = (0.0..2.0).contains(&past.0) && past.1 < 2.0
                    || (0.0..2.0).contains(&past.1) && past.0 < 2.0;
                let scratch = (x + 2.0 * y - 700.0).abs() < 1.0 && y > 330.0;
                if x < 14.0 {
                    Some(150.0 + 6.0 * x)
                } else {
                    (shadow && u.abs() < 170.0 && v.abs() < 120.0 || scratch).then_some(150.0)
                }
            });
            assert_picture(auto_framing(&marked), degrees, "marked");
        }
    }

    #[test]
    fn a_picture_as_pale_as_the_bed_along_a_side_is_still_found() {
        for degrees in ANGLES {
            // A sky as pale as the bed, over a third of the picture's top.
            let pale = marked_scan(degrees, 238.0, 238.0, |_, (u, v)| {
                (u > 20.0 && u < 20.0 + 86.0 && v < -30.0 && v > -PAPER.1 / 2.0).then_some(238.0)
            });
            assert_picture(auto_framing(&pale), degrees, "pale");
        }
    }

    #[test]
    fn a_light_part_of_a_dark_picture_is_not_taken_for_the_picture() {
        for degrees in [-5.0, 0.0, 5.0] {
            // A window in a dark wall, on a print without a border.
            let window = marked_scan(degrees, 238.0, 238.0, |_, (u, v)| {
                let wall = u.abs() < PAPER.0 / 2.0 - BORDER && v.abs() < PAPER.1 / 2.0 - BORDER;
                wall.then_some(if u.abs() < 60.0 && v.abs() < 40.0 {
                    200.0
                } else {
                    60.0
                })
            });
            assert_picture(auto_framing(&window), degrees, "window");
        }
    }

    #[test]
    fn a_print_running_off_the_scan_is_cropped_to_what_the_scan_shows() {
        let off = picture(512, 384, |x, y| {
            let (u, v) = turned(4.0, (400.0, 190.0), (x, y));
            if u.abs() < 160.0 && v.abs() < 110.0 {
                85.0 + 35.0 * (0.05 * u).sin() * (0.07 * v).cos()
            } else {
                238.0
            }
        });
        let framing = auto_framing(&off).expect("a print");
        assert!((framing.degrees + 4.0).abs() < 0.25, "{}", framing.degrees);
        for (x, y) in framing.print.expect("its corners") {
            // In the scan, and in the print.
            assert!((0.0..512.0).contains(&x) && (0.0..384.0).contains(&y));
            let (u, v) = turned(4.0, (400.0, 190.0), (x, y));
            assert!(
                u > -160.0 && (0.0..3.0).contains(&(110.0 - v.abs())),
                "{u} {v}"
            );
        }
    }

    #[test]
    fn what_is_not_one_print_on_a_plain_bed_is_not_cropped() {
        // Turned further than a straightening goes.
        assert_eq!(auto_framing(&scan(25.0, 180.0, 238.0)), None);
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
        // The land under a white sky, which three sides of it run off.
        let land = picture(512, 384, |x, y| {
            if y > 290.0 + 8.0 * (0.02 * x).sin() {
                80.0 + 30.0 * (0.11 * x).sin() * (0.13 * y).cos()
            } else {
                250.0
            }
        });
        assert_eq!(auto_framing(&land).and_then(|framing| framing.print), None);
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
