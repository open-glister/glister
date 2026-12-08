// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A picture's rows shared between the machine's threads.

/// Below this many bytes, one thread: starting others costs more.
const SMALL: usize = 1 << 19;

/// Runs `work` on `pixels`, rows of `row_bytes` bytes, cut into bands of
/// whole rows, one per thread: each gets its band and its first row's
/// index.
pub(crate) fn for_each_band(
    pixels: &mut [u8],
    row_bytes: usize,
    work: impl Fn(&mut [u8], usize) + Sync,
) {
    if row_bytes == 0 || pixels.is_empty() {
        return;
    }
    let rows = pixels.len() / row_bytes;
    let threads = if pixels.len() < SMALL {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(1, std::num::NonZero::get)
            .min(rows)
    };
    if threads <= 1 {
        work(pixels, 0);
        return;
    }
    let band_rows = rows.div_ceil(threads);
    std::thread::scope(|scope| {
        for (index, band) in pixels.chunks_mut(band_rows * row_bytes).enumerate() {
            let work = &work;
            scope.spawn(move || work(band, index * band_rows));
        }
    });
}
