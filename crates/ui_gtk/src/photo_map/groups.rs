// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The markers of the map of photos, grouped once for every level of zoom
//! ([`Groups`]): items close at a level share one marker, which counts
//! them, at their mean position. A level is half a zoom
//! ([`glister_places::map::level_at`]), as for the names of the map.
//!
//! The groups are made from the closest level to the widest, each level's
//! from the groups of the level closer: a group splits only into groups of
//! its own items when the map zooms in, and they never move while it
//! pans, as they are places of the map, not of the screen. At each level,
//! from the group holding the most items, each group not taken yet takes
//! those within [`REACH`] pixels of it, itself included: a town takes its
//! stray neighbours before one of them could split it.
//!
//! The items are then ordered so that every group's are together, at every
//! level: a group is a range of them ([`Group::items`]), and whether it
//! splits at a closer level is whether that level has a group of the same
//! range ([`Groups::separates`]).

use std::{collections::HashMap, ops::Range};

use glister_places::map::{level_at, world_pixels, zoom_for};

use crate::{map_view::CLOSEST_METRES_PER_PIXEL, source::ItemId};

/// How near a group takes the others at its level, in pixels.
pub const REACH: f64 = 40.0;

/// The closest level: where the map is as close as it zooms, at the
/// equator. Away from it the closest zoom is wider.
pub fn last_level() -> u8 {
    level_at(zoom_for(CLOSEST_METRES_PER_PIXEL, 0.0))
}

/// A group of items at a level: one marker.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// The mean of its items' points of the map ([`glister_places::map::project`]).
    pub point: (f64, f64),
    /// Its items, among [`Groups::items`].
    start: u32,
    end: u32,
}

impl Group {
    /// How many items it holds.
    pub fn count(&self) -> usize {
        (self.end - self.start) as usize
    }

    fn items(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// What a level gathers: the groups of the level closer, or the items for
/// the closest, each holding `weight` items at `point`, their mean.
#[derive(Clone, Copy, Debug)]
struct Node {
    point: (f64, f64),
    weight: u32,
}

/// The located items, grouped at every level.
#[derive(Debug, Default)]
pub struct Groups {
    /// The items, each group's together, and their points.
    ids: Vec<ItemId>,
    points: Vec<(f64, f64)>,
    /// The groups at each level, from the widest, in the items' order.
    levels: Vec<Vec<Group>>,
    /// The north-west and south-east corners of all the items, if any.
    bounds: Option<((f64, f64), (f64, f64))>,
}

impl Groups {
    /// Groups `items`, each with its point of the map.
    pub fn new(items: Vec<(ItemId, (f64, f64))>) -> Self {
        let last = usize::from(last_level());
        let reach = |level: usize| REACH / world_pixels(level as f64 / 2.0);
        // From the closest level to the widest: each level's groups, and
        // for each of what it gathered, the group that took it.
        let leaves: Vec<Node> = items
            .iter()
            .map(|&(_, point)| Node { point, weight: 1 })
            .collect();
        let mut gathered = vec![gather(&leaves, reach(last))];
        for level in (0..last).rev() {
            let closer = &gathered[gathered.len() - 1].0;
            gathered.push(gather(closer, reach(level)));
        }
        gathered.reverse();

        // From the widest level, each level's groups in the order of the
        // groups that took them, so each group's are together. `rank[i]`
        // is where the group `i` gathered at a level stands in that order.
        let mut levels = Vec::with_capacity(last + 1);
        let mut rank: Vec<u32> = (0..gathered[0].0.len() as u32).collect();
        levels.push(arranged(&gathered[0].0, &rank));
        for level in 1..=last {
            rank = ranks(&gathered[level - 1].1, &rank);
            levels.push(arranged(&gathered[level].0, &rank));
        }
        let rank = ranks(&gathered[last].1, &rank);
        let mut ordered = vec![(ItemId(0), (0.0, 0.0)); items.len()];
        for (item, &at) in items.into_iter().zip(&rank) {
            ordered[at as usize] = item;
        }
        let bounds = bounds(ordered.iter().map(|&(_, point)| point));
        let (ids, points) = ordered.into_iter().unzip();
        Self {
            ids,
            points,
            levels,
            bounds,
        }
    }

    /// How many items are grouped.
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// The groups at `level`, or at the closest for a closer one.
    pub fn at(&self, level: u8) -> &[Group] {
        let level = usize::from(level).min(self.levels.len().saturating_sub(1));
        self.levels.get(level).map_or(&[], Vec::as_slice)
    }

    /// The items of `group`.
    pub fn items(&self, group: &Group) -> &[ItemId] {
        &self.ids[group.items()]
    }

    /// The north-west and south-east corners of `group`'s items, or of
    /// all the items for none: `None` without items.
    pub fn bounds(&self, group: Option<&Group>) -> Option<((f64, f64), (f64, f64))> {
        match group {
            Some(group) => bounds(self.points[group.items()].iter().copied()),
            None => self.bounds,
        }
    }

    /// Whether the items of `group` are in more than one group at
    /// `level`: whether zooming in to it separates them.
    pub fn separates(&self, group: &Group, level: u8) -> bool {
        let groups = self.at(level);
        let holding = groups.partition_point(|other| other.end <= group.start);
        groups
            .get(holding)
            .is_some_and(|other| other.end < group.end)
    }
}

/// The north-west and south-east corners of `points`, if any.
fn bounds(points: impl Iterator<Item = (f64, f64)>) -> Option<((f64, f64), (f64, f64))> {
    points.fold(None, |bounds, (x, y)| match bounds {
        None => Some(((x, y), (x, y))),
        Some(((west, north), (east, south))) => {
            Some(((x.min(west), y.min(north)), (x.max(east), y.max(south))))
        }
    })
}

/// Gathers `nodes` into groups, within `reach` of each other on the map:
/// from the heaviest node, each not taken yet takes those within `reach`
/// of it not taken yet, itself included. The groups, at their nodes' mean,
/// and the group of each node.
fn gather(nodes: &[Node], reach: f64) -> (Vec<Node>, Vec<u32>) {
    let cell = |(x, y): (f64, f64)| ((x / reach).floor() as i64, (y / reach).floor() as i64);
    let mut cells: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        cells
            .entry(cell(node.point))
            .or_default()
            .push(index as u32);
    }
    // A stable sort: the order given among nodes of the same weight.
    let mut seeds: Vec<u32> = (0..nodes.len() as u32).collect();
    seeds.sort_by_key(|&index| std::cmp::Reverse(nodes[index as usize].weight));
    let mut group_of = vec![u32::MAX; nodes.len()];
    let mut groups = Vec::new();
    for seed in seeds {
        if group_of[seed as usize] != u32::MAX {
            continue;
        }
        let group = groups.len() as u32;
        let (x, y) = nodes[seed as usize].point;
        let (column, row) = cell((x, y));
        let (mut sum, mut weight) = ((0.0, 0.0), 0);
        // What is within reach is in the seed's cell or one around it.
        for near in (column - 1..=column + 1)
            .flat_map(|column| (row - 1..=row + 1).map(move |row| (column, row)))
        {
            for &index in cells.get(&near).into_iter().flatten() {
                let node = nodes[index as usize];
                let (dx, dy) = (node.point.0 - x, node.point.1 - y);
                if group_of[index as usize] == u32::MAX && dx * dx + dy * dy <= reach * reach {
                    group_of[index as usize] = group;
                    let mass = f64::from(node.weight);
                    sum = (sum.0 + node.point.0 * mass, sum.1 + node.point.1 * mass);
                    weight += node.weight;
                }
            }
        }
        let mass = f64::from(weight);
        groups.push(Node {
            point: (sum.0 / mass, sum.1 / mass),
            weight,
        });
    }
    (groups, group_of)
}

/// Where each node stands once ordered by the rank of its group, `ranked`
/// giving each group's: in the order given within a group.
fn ranks(group_of: &[u32], ranked: &[u32]) -> Vec<u32> {
    let mut order: Vec<u32> = (0..group_of.len() as u32).collect();
    order.sort_by_key(|&index| ranked[group_of[index as usize] as usize]);
    let mut rank = vec![0; order.len()];
    for (at, index) in order.into_iter().enumerate() {
        rank[index as usize] = at as u32;
    }
    rank
}

/// `nodes` as groups, each at its `rank`, holding the items after those
/// of the groups before it.
fn arranged(nodes: &[Node], rank: &[u32]) -> Vec<Group> {
    let mut ordered = vec![None; nodes.len()];
    for (node, &at) in nodes.iter().zip(rank) {
        ordered[at as usize] = Some(*node);
    }
    let mut start = 0;
    ordered
        .into_iter()
        .flatten()
        .map(|node| {
            let group = Group {
                point: node.point,
                start,
                end: start + node.weight,
            };
            start = group.end;
            group
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A point `dx`, `dy` pixels from `from` at `level`.
    fn beside(from: (f64, f64), (dx, dy): (f64, f64), level: u8) -> (f64, f64) {
        let scale = world_pixels(f64::from(level) / 2.0);
        (from.0 + dx / scale, from.1 + dy / scale)
    }

    /// Each group's items at `level`, sorted, the groups by their first.
    fn grouped(groups: &Groups, level: u8) -> Vec<Vec<u64>> {
        let mut found: Vec<Vec<u64>> = groups
            .at(level)
            .iter()
            .map(|group| {
                let mut ids: Vec<u64> = groups.items(group).iter().map(|id| id.0).collect();
                ids.sort_unstable();
                ids
            })
            .collect();
        found.sort();
        found
    }

    #[test]
    fn close_items_share_a_group_at_their_mean_and_split_closer() {
        let town = (0.52, 0.35);
        let level = 12;
        // Three items 10 pixels apart at level 12, and one 100 pixels away.
        let items = vec![
            (ItemId(1), town),
            (ItemId(2), beside(town, (10.0, 0.0), level)),
            (ItemId(3), beside(town, (0.0, 10.0), level)),
            (ItemId(4), beside(town, (100.0, 0.0), level)),
        ];
        let groups = Groups::new(items.clone());
        assert_eq!(groups.len(), 4);
        assert_eq!(grouped(&groups, level), [vec![1, 2, 3], vec![4]]);
        let three = groups
            .at(level)
            .iter()
            .find(|group| group.count() == 3)
            .expect("three together");
        let mean = (
            (items[0].1.0 + items[1].1.0 + items[2].1.0) / 3.0,
            (items[0].1.1 + items[1].1.1 + items[2].1.1) / 3.0,
        );
        assert!((three.point.0 - mean.0).abs() < 1e-12 && (three.point.1 - mean.1).abs() < 1e-12);
        // Four zooms out, a hundred pixels are six: one group.
        assert_eq!(grouped(&groups, level - 8), [vec![1, 2, 3, 4]]);
        // Four zooms in, ten pixels are 160: each alone.
        assert_eq!(
            grouped(&groups, level + 8),
            [vec![1], vec![2], vec![3], vec![4]]
        );
        // Past the closest level, the closest.
        assert_eq!(groups.at(u8::MAX), groups.at(last_level()));
    }

    #[test]
    fn a_group_splits_only_into_groups_of_its_own_items() {
        // A line of items 30 pixels apart at level 16: at every level,
        // each group's items are a range, and each group at a closer level
        // lies within one group of every wider level.
        let items: Vec<(ItemId, (f64, f64))> = (0..60_u32)
            .map(|index| {
                let point = beside((0.3, 0.3), (30.0 * f64::from(index), 0.0), 16);
                (ItemId(u64::from(index)), point)
            })
            .collect();
        let groups = Groups::new(items);
        for level in 0..=last_level() {
            let at = groups.at(level);
            assert_eq!(at.iter().map(Group::count).sum::<usize>(), 60);
            for pair in at.windows(2) {
                assert_eq!(pair[0].end, pair[1].start, "level {level}");
            }
            for closer in groups.at(level + 1) {
                assert!(
                    at.iter()
                        .any(|wider| wider.start <= closer.start && closer.end <= wider.end),
                    "level {level}"
                );
            }
        }
        // Wide, one group; close, each alone.
        assert_eq!(groups.at(0).len(), 1);
        assert_eq!(groups.at(last_level()).len(), 60);
        let all = &groups.at(0)[0];
        assert!(groups.separates(all, 16));
        assert!(!groups.separates(all, 0));
    }

    #[test]
    fn a_group_that_stays_together_does_not_separate() {
        // Twenty photos at one spot: together at every level.
        let spot = (0.51, 0.31);
        let items = (0..20).map(|index| (ItemId(index), spot)).collect();
        let groups = Groups::new(items);
        let group = &groups.at(10)[0];
        assert_eq!(group.count(), 20);
        assert!(!groups.separates(group, last_level()));
        assert_eq!(groups.bounds(Some(group)), Some((spot, spot)));
    }

    #[test]
    fn the_heaviest_group_takes_its_neighbours_first() {
        // A town of five at one spot, and a stray item 30 pixels east of
        // it at level 12, with another 30 pixels further: the town takes
        // the first, and the second stays alone.
        let town = (0.5, 0.3);
        let mut items: Vec<(ItemId, (f64, f64))> =
            (0..5).map(|index| (ItemId(index), town)).collect();
        items.insert(0, (ItemId(10), beside(town, (30.0, 0.0), 12)));
        items.push((ItemId(11), beside(town, (60.0, 0.0), 12)));
        let groups = Groups::new(items);
        assert_eq!(grouped(&groups, 12), [vec![0, 1, 2, 3, 4, 10], vec![11]]);
    }

    #[test]
    fn no_items_no_groups() {
        let groups = Groups::new(Vec::new());
        assert_eq!(groups.len(), 0);
        assert!(groups.at(0).is_empty() && groups.at(last_level()).is_empty());
        assert_eq!(groups.bounds(None), None);
    }
}
