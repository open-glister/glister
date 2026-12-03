// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The thumbnails the timeline showed recently, so that scrolling back
//! shows them at once. Sizes come in a few steps, so a tile reuses a
//! thumbnail across small changes of its size.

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

fn texture_bytes(texture: &gdk::Texture) -> usize {
    texture.width() as usize * texture.height() as usize * 4
}

/// Recently shown thumbnails, by item and size, within a memory budget.
pub struct ThumbnailCache {
    entries: LruCache<(ItemId, u32), gdk::Texture>,
    bytes: usize,
    budget: usize,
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
        }
    }

    /// The thumbnail of `id` at `edge`, marked as just used.
    pub fn get(&mut self, id: ItemId, edge: u32) -> Option<gdk::Texture> {
        self.entries.get(&(id, edge)).cloned()
    }

    /// Whether the thumbnail of `id` at `edge` is kept, without marking it
    /// as used.
    pub fn contains(&self, id: ItemId, edge: u32) -> bool {
        self.entries.contains_key(&(id, edge))
    }

    /// Keep `texture`, dropping the least recently used thumbnails beyond
    /// the budget.
    pub fn insert(&mut self, id: ItemId, edge: u32, texture: gdk::Texture) {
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
