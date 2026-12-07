// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The thumbnails the timeline showed recently, so that scrolling back
//! shows them at once. Sizes come in a few steps, so a tile reuses a
//! thumbnail across small changes of its size.
//!
//! [`forget_all`] empties every cache at once (the timelines' and the
//! viewer's), for when what thumbnails are made from changed under the
//! same items, as when a Shotwell import changes their edits.

use std::cell::Cell;

use gtk::{gdk, prelude::*};
use hashlink::LruCache;

use crate::source::ItemId;

/// Thumbnail sizes, by longer edge in device pixels.
const EDGES: [u32; 3] = [128, 256, 512];

/// How much decoded thumbnail memory the cache keeps. A screenful of the
/// smallest tiles on a 3440 × 1440 display holds about 90 MB of 256-pixel
/// thumbnails; this keeps two to three screens.
const BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// The thumbnail size for a picture whose longer edge shows `pixels`
/// device pixels large: the smallest step that covers it.
pub fn edge_for(pixels: f32) -> u32 {
    EDGES
        .into_iter()
        .find(|&edge| edge as f32 >= pixels)
        .unwrap_or(EDGES[EDGES.len() - 1])
}

thread_local! {
    /// Bumped by [`forget_all`]; each cache empties itself once it sees a
    /// new value. Caches live on the GTK thread only.
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}

/// Empties every thumbnail cache: the next tiles shown ask the source for
/// their thumbnails again. Call it on the GTK thread before the timeline
/// that shows the changed pictures is set.
pub fn forget_all() {
    GENERATION.with(|generation| generation.set(generation.get() + 1));
}

/// How many times [`forget_all`] was called: a view that showed
/// thumbnails of an older generation shows them again.
pub fn generation() -> u64 {
    GENERATION.with(Cell::get)
}

fn texture_bytes(texture: &gdk::Texture) -> usize {
    texture.width() as usize * texture.height() as usize * 4
}

/// Recently shown thumbnails, by item and size, within a memory budget.
pub struct ThumbnailCache {
    entries: LruCache<(ItemId, u32), gdk::Texture>,
    bytes: usize,
    budget: usize,
    /// The [`GENERATION`] the entries were made in.
    generation: u64,
}

impl Default for ThumbnailCache {
    fn default() -> Self {
        Self::with_budget(BUDGET_BYTES)
    }
}

impl ThumbnailCache {
    pub fn with_budget(budget: usize) -> Self {
        Self {
            entries: LruCache::new_unbounded(),
            bytes: 0,
            budget,
            generation: GENERATION.with(Cell::get),
        }
    }

    /// Whether the entries were made before [`forget_all`] was last called.
    fn is_stale(&self) -> bool {
        self.generation != GENERATION.with(Cell::get)
    }

    /// Drops the entries if [`forget_all`] was called since they were made.
    fn refresh(&mut self) {
        if self.is_stale() {
            self.entries.clear();
            self.bytes = 0;
            self.generation = GENERATION.with(Cell::get);
        }
    }

    /// The thumbnail of `id` at `edge`, marked as just used.
    pub fn get(&mut self, id: ItemId, edge: u32) -> Option<gdk::Texture> {
        self.refresh();
        self.entries.get(&(id, edge)).cloned()
    }

    /// The largest thumbnail of `id` kept, whatever its size, marked as
    /// just used. Looks at every thumbnail kept: for a cache of a few
    /// hundred, not the grid's.
    pub fn largest(&mut self, id: ItemId) -> Option<gdk::Texture> {
        self.refresh();
        let edge = self
            .entries
            .iter()
            .filter_map(|(&(of, edge), _)| (of == id).then_some(edge))
            .max()?;
        self.entries.get(&(id, edge)).cloned()
    }

    /// Whether the thumbnail of `id` at `edge` is kept, without marking it
    /// as used.
    pub fn contains(&self, id: ItemId, edge: u32) -> bool {
        !self.is_stale() && self.entries.contains_key(&(id, edge))
    }

    /// Drops the thumbnails of the items `gone` says to, at every size.
    pub fn forget(&mut self, gone: impl Fn(ItemId) -> bool) {
        self.refresh();
        let keys: Vec<(ItemId, u32)> = self
            .entries
            .iter()
            .map(|(key, _)| *key)
            .filter(|(id, _)| gone(*id))
            .collect();
        for key in keys {
            if let Some(texture) = self.entries.remove(&key) {
                self.bytes -= texture_bytes(&texture);
            }
        }
    }

    /// Keep `texture`, dropping the least recently used thumbnails beyond
    /// the budget.
    pub fn insert(&mut self, id: ItemId, edge: u32, texture: gdk::Texture) {
        self.refresh();
        self.bytes += texture_bytes(&texture);
        if let Some(replaced) = self.entries.insert((id, edge), texture) {
            self.bytes -= texture_bytes(&replaced);
        }
        while self.bytes > self.budget {
            let Some((_, evicted)) = self.entries.remove_lru() else {
                break;
            };
            self.bytes -= texture_bytes(&evicted);
        }
    }
}

#[cfg(test)]
mod tests {
    use gtk::glib;

    use super::*;

    fn texture(edge: i32) -> gdk::Texture {
        let bytes = glib::Bytes::from_owned(vec![0u8; (edge * edge * 4) as usize]);
        gdk::MemoryTexture::new(
            edge,
            edge,
            gdk::MemoryFormat::R8g8b8a8Premultiplied,
            &bytes,
            edge as usize * 4,
        )
        .upcast()
    }

    #[test]
    fn sizes_step_up_to_cover_the_tile() {
        assert_eq!(edge_for(90.0), 128);
        assert_eq!(edge_for(128.0), 128);
        assert_eq!(edge_for(129.0), 256);
        assert_eq!(edge_for(2000.0), 512);
    }

    #[test]
    fn forgetting_empties_every_cache() {
        let (mut timeline, mut viewer) = (ThumbnailCache::default(), ThumbnailCache::default());
        timeline.insert(ItemId(1), 128, texture(16));
        viewer.insert(ItemId(1), 512, texture(16));
        forget_all();
        assert!(!timeline.contains(ItemId(1), 128));
        assert!(timeline.get(ItemId(1), 128).is_none());
        assert!(viewer.get(ItemId(1), 512).is_none());
        // Filled again, it keeps what it gets from then on.
        timeline.insert(ItemId(1), 128, texture(16));
        assert!(timeline.get(ItemId(1), 128).is_some());
        assert_eq!(timeline.bytes, 16 * 16 * 4);
    }

    #[test]
    fn the_largest_thumbnail_of_an_item_is_found_whatever_its_size() {
        let mut cache = ThumbnailCache::default();
        assert!(cache.largest(ItemId(1)).is_none());
        // A tile's thumbnail, a pixel over its step, and a smaller one.
        cache.insert(ItemId(1), 128, texture(8));
        cache.insert(ItemId(1), 257, texture(16));
        cache.insert(ItemId(2), 512, texture(32));
        assert_eq!(
            cache.largest(ItemId(1)).map(|found| found.width()),
            Some(16)
        );
        cache.forget(|id| id == ItemId(1));
        assert!(cache.largest(ItemId(1)).is_none());
    }

    #[test]
    fn the_least_recently_used_thumbnails_go_first() {
        // Room for three 16-pixel thumbnails.
        let mut cache = ThumbnailCache::with_budget(3 * 16 * 16 * 4);
        for id in 0..3 {
            cache.insert(ItemId(id), 128, texture(16));
        }
        assert!(cache.get(ItemId(0), 128).is_some());
        cache.insert(ItemId(3), 128, texture(16));
        assert!(cache.get(ItemId(1), 128).is_none());
        assert!(cache.get(ItemId(0), 128).is_some());
        assert!(cache.get(ItemId(3), 128).is_some());
        // Replacing an entry does not count it twice.
        cache.insert(ItemId(3), 128, texture(16));
        assert!(cache.get(ItemId(2), 128).is_some());
        assert!(cache.get(ItemId(0), 128).is_some());
    }
}
