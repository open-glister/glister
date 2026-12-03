// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A static k-d tree over points of the unit sphere, stored implicitly: in
//! every slice, the median along axis `depth % 3` sits at the middle, the
//! points not above it before, the points not below it after. No links are
//! stored, so the index file holds the places themselves in tree order.

use crate::index::Record;

/// Orders `records` as a tree whose root splits along axis `depth % 3`.
pub(crate) fn arrange(records: &mut [Record], depth: usize) {
    if records.len() < 2 {
        return;
    }
    let axis = depth % 3;
    let middle = records.len() / 2;
    records.select_nth_unstable_by(middle, |a, b| a.point[axis].total_cmp(&b.point[axis]));
    let (before, after) = records.split_at_mut(middle);
    arrange(before, depth + 1);
    arrange(&mut after[1..], depth + 1);
}

/// The record nearest to `query` and its squared distance, if that is
/// below `limit` (a squared distance).
pub(crate) fn nearest(records: &[Record], query: [f32; 3], limit: f32) -> Option<(&Record, f32)> {
    let mut best = (None, limit);
    search(records, 0, query, &mut best);
    let (record, distance) = best;
    record.map(|record| (record, distance))
}

fn search<'a>(
    records: &'a [Record],
    depth: usize,
    query: [f32; 3],
    best: &mut (Option<&'a Record>, f32),
) {
    let middle = records.len() / 2;
    let Some(record) = records.get(middle) else {
        return;
    };
    let distance = squared_distance(record.point, query);
    if distance < best.1 {
        *best = (Some(record), distance);
    }
    let axis = depth % 3;
    let offset = query[axis] - record.point[axis];
    let (before, after) = (&records[..middle], &records[middle + 1..]);
    let (near, far) = if offset < 0.0 {
        (before, after)
    } else {
        (after, before)
    };
    search(near, depth + 1, query, best);
    // The far side lies at least `offset` away along this axis.
    if offset * offset < best.1 {
        search(far, depth + 1, query, best);
    }
}

pub(crate) fn squared_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}
