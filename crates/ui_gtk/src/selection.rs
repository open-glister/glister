// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The pictures selected in a timeline, as pure data: no GTK, so it is
//! tested on its own.
//!
//! The selection holds item ids, not positions, so it survives a new
//! layout (another width, size or style) and new items (the timeline read
//! again): a selected item stays selected wherever it lands, and one that
//! is gone leaves the selection. Positions come in only to turn a click
//! or a range into ids, from the items shown.
//!
//! - A click selects one item: it becomes the anchor.
//! - Ctrl+click toggles one item: it becomes the anchor.
//! - Shift+click selects from the anchor to the item; with Ctrl, adds that
//!   range. The anchor stays, so a second Shift+click redraws the range.
//!   Shift with a key that moves is a Shift+click where the step lands.
//! - A month (a run of items) is selected like a range, from its first.
//! - A rubber band shows what it covers on top of the selection while it
//!   is dragged, and adds it when released. Without Ctrl, it starts by
//!   clearing the selection.

use std::{collections::HashSet, ops::Range};

use crate::source::{ItemId, TimelineItem};

#[derive(Clone, Debug, Default)]
pub struct Selection {
    selected: HashSet<ItemId>,
    /// Where Shift+click ranges start.
    anchor: Option<ItemId>,
    /// What the rubber band being dragged covers, not yet in `selected`.
    band: HashSet<ItemId>,
}

impl Selection {
    pub fn contains(&self, id: ItemId) -> bool {
        self.selected.contains(&id) || self.band.contains(&id)
    }

    /// How many items are selected, the band's included.
    pub fn len(&self) -> usize {
        self.selected.len() + self.band.difference(&self.selected).count()
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty() && self.band.is_empty()
    }

    /// The selected item, while exactly one is.
    pub fn single(&self) -> Option<ItemId> {
        if self.len() != 1 {
            return None;
        }
        self.selected.iter().chain(&self.band).next().copied()
    }

    /// A click on the item at `index`: only it is selected.
    pub fn select_only(&mut self, items: &[TimelineItem], index: u32) {
        let Some(item) = items.get(index as usize) else {
            return;
        };
        self.selected.clear();
        self.selected.insert(item.id);
        self.anchor = Some(item.id);
    }

    /// A plain click on the item at `index`: only it is selected, unless it
    /// already is the only one selected, which deselects it.
    pub fn click(&mut self, items: &[TimelineItem], index: u32) {
        let Some(item) = items.get(index as usize) else {
            return;
        };
        if self.single() == Some(item.id) {
            self.clear();
            self.anchor = Some(item.id);
        } else {
            self.select_only(items, index);
        }
    }

    /// Ctrl+click on the item at `index`: selects it, or deselects it.
    pub fn toggle(&mut self, items: &[TimelineItem], index: u32) {
        let Some(item) = items.get(index as usize) else {
            return;
        };
        if !self.selected.remove(&item.id) {
            self.selected.insert(item.id);
        }
        self.anchor = Some(item.id);
    }

    /// Shift+click on the item at `index`: the items from the anchor to it,
    /// in place of the selection, or added to it. Without an anchor (none
    /// clicked yet, or gone), the range is the item alone, and it becomes
    /// the anchor.
    pub fn select_to(&mut self, items: &[TimelineItem], index: u32, add: bool) {
        if index as usize >= items.len() {
            return;
        }
        let anchor = self
            .anchor
            .and_then(|anchor| items.iter().position(|item| item.id == anchor))
            .map_or(index, |anchor| anchor as u32);
        self.anchor = Some(items[anchor as usize].id);
        let range = anchor.min(index)..anchor.max(index) + 1;
        if !add {
            self.selected.clear();
        }
        self.add(items, range);
    }

    /// A click on a month's header: its `items`, in place of the selection,
    /// or added to it. Its first item becomes the anchor.
    pub fn select_group(&mut self, items: &[TimelineItem], group: Range<u32>, add: bool) {
        if !add {
            self.selected.clear();
        }
        self.anchor = items.get(group.start as usize).map(|item| item.id);
        self.add(items, group);
    }

    pub fn select_all(&mut self, items: &[TimelineItem]) {
        self.selected.extend(items.iter().map(|item| item.id));
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.band.clear();
        self.anchor = None;
    }

    /// A rubber band starts: it adds to the selection when `add`, else it
    /// replaces it.
    pub fn begin_band(&mut self, add: bool) {
        if !add {
            self.selected.clear();
        }
        self.band.clear();
    }

    /// The rubber band now covers the items at `indices`.
    pub fn set_band(&mut self, items: &[TimelineItem], indices: impl Iterator<Item = u32>) {
        self.band.clear();
        self.band
            .extend(indices.filter_map(|index| items.get(index as usize).map(|item| item.id)));
    }

    /// The rubber band is released: what it covers is selected.
    pub fn end_band(&mut self) {
        self.selected.extend(self.band.drain());
    }

    /// The items are now `items`: those gone leave the selection.
    pub fn retain(&mut self, items: &[TimelineItem]) {
        if self.is_empty() && self.anchor.is_none() {
            return;
        }
        let shown: HashSet<ItemId> = items.iter().map(|item| item.id).collect();
        self.selected.retain(|id| shown.contains(id));
        self.band.retain(|id| shown.contains(id));
        self.anchor = self.anchor.filter(|id| shown.contains(id));
    }

    fn add(&mut self, items: &[TimelineItem], range: Range<u32>) {
        let range = range.start as usize..(range.end as usize).min(items.len());
        if let Some(items) = items.get(range) {
            self.selected.extend(items.iter().map(|item| item.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo::generate_items, source::ItemId};

    /// The indices of the selected items.
    fn selected(selection: &Selection, items: &[TimelineItem]) -> Vec<u32> {
        (0..items.len() as u32)
            .filter(|&index| selection.contains(items[index as usize].id))
            .collect()
    }

    #[test]
    fn a_click_selects_one_and_ctrl_click_toggles() {
        let items = generate_items(10, 1);
        let mut selection = Selection::default();
        selection.select_only(&items, 3);
        assert_eq!(selected(&selection, &items), [3]);
        selection.select_only(&items, 5);
        assert_eq!(selected(&selection, &items), [5]);
        selection.toggle(&items, 2);
        selection.toggle(&items, 7);
        assert_eq!(selected(&selection, &items), [2, 5, 7]);
        selection.toggle(&items, 5);
        assert_eq!(selected(&selection, &items), [2, 7]);
        assert_eq!(selection.len(), 2);
        // A plain click narrows to one; on the only one selected, deselects it.
        selection.click(&items, 7);
        assert_eq!(selected(&selection, &items), [7]);
        selection.click(&items, 7);
        assert!(selection.is_empty());
        selection.click(&items, 7);
        assert_eq!(selected(&selection, &items), [7]);
        selection.clear();
        assert!(selection.is_empty());
    }

    #[test]
    fn shift_click_selects_the_range_from_the_anchor_either_way() {
        let items = generate_items(10, 1);
        let mut selection = Selection::default();
        selection.select_only(&items, 4);
        selection.select_to(&items, 7, false);
        assert_eq!(selected(&selection, &items), [4, 5, 6, 7]);
        // The anchor stays: the next Shift+click redraws the range.
        selection.select_to(&items, 2, false);
        assert_eq!(selected(&selection, &items), [2, 3, 4]);
        // Ctrl+click moves the anchor; Ctrl+Shift+click adds a range.
        selection.toggle(&items, 8);
        selection.select_to(&items, 9, true);
        assert_eq!(selected(&selection, &items), [2, 3, 4, 8, 9]);
        // Without an anchor, Shift+click is a click, and Ctrl+Shift+click
        // adds the item: after Ctrl+A, say.
        let mut fresh = Selection::default();
        fresh.select_to(&items, 6, false);
        assert_eq!(selected(&fresh, &items), [6]);
        let mut fresh = Selection::default();
        fresh.select_all(&items[..3]);
        fresh.select_to(&items, 6, true);
        assert_eq!(selected(&fresh, &items), [0, 1, 2, 6]);
        fresh.select_to(&items, 8, true);
        assert_eq!(selected(&fresh, &items), [0, 1, 2, 6, 7, 8]);
    }

    #[test]
    fn a_header_selects_its_group_and_ctrl_adds_it() {
        let items = generate_items(10, 1);
        let mut selection = Selection::default();
        selection.select_only(&items, 0);
        selection.select_group(&items, 3..6, false);
        assert_eq!(selected(&selection, &items), [3, 4, 5]);
        selection.select_group(&items, 8..10, true);
        assert_eq!(selected(&selection, &items), [3, 4, 5, 8, 9]);
        // The group's first item is the anchor.
        selection.select_to(&items, 6, false);
        assert_eq!(selected(&selection, &items), [6, 7, 8]);
    }

    #[test]
    fn a_rubber_band_shows_what_it_covers_and_adds_it_on_release() {
        let items = generate_items(10, 1);
        let mut selection = Selection::default();
        selection.select_only(&items, 0);
        selection.begin_band(true);
        selection.set_band(&items, 2..5);
        assert_eq!(selected(&selection, &items), [0, 2, 3, 4]);
        // Dragged back: it covers less.
        selection.set_band(&items, 2..3);
        assert_eq!(selected(&selection, &items), [0, 2]);
        selection.set_band(&items, [0, 2, 3].into_iter());
        assert_eq!(selection.len(), 3, "the anchor's item counts once");
        selection.end_band();
        assert_eq!(selected(&selection, &items), [0, 2, 3]);

        // Without Ctrl, a band replaces the selection.
        selection.begin_band(false);
        selection.set_band(&items, 6..8);
        selection.end_band();
        assert_eq!(selected(&selection, &items), [6, 7]);
    }

    #[test]
    fn the_selection_follows_its_items_into_new_ones() {
        let items = generate_items(10, 1);
        let mut selection = Selection::default();
        selection.select_only(&items, 2);
        selection.toggle(&items, 6);
        selection.toggle(&items, 9);
        // Read again: two newer items first, and item 9 is gone.
        let mut new_items = generate_items(2, 2);
        for item in &mut new_items {
            item.id = ItemId(item.id.0 + 1000);
        }
        new_items.extend(items[..9].iter().cloned());
        selection.retain(&new_items);
        assert_eq!(selected(&selection, &new_items), [4, 8]);
        assert_eq!(selection.len(), 2);
        // The anchor (item 9) went with it: Shift+click is a click.
        selection.select_to(&new_items, 5, false);
        assert_eq!(selected(&selection, &new_items), [5]);
    }
}
