// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Map: where the timeline's photos and videos were taken
//! ([`crate::photo_map`]), read again whenever the page shows or the
//! timeline changes, so hidden items never show. A marker no closer zoom
//! separates opens its pictures as a page of the timeline layout, newest
//! first, a section per month: "Near Lyon", or "12 photos" where the place
//! index names no town. Back returns to the map as it was left.

use std::{collections::HashSet, rc::Rc, time::Instant};

use gtk::{gio, glib};

use super::{Navigation, Page};
use crate::{
    format, frame_profile, photo_map,
    source::{ItemId, MediaKind, TimelineItem},
};

impl Navigation {
    /// Reads the located items again for the map, which shows those the
    /// timeline shows, grouped away from the main loop; the first time,
    /// it asks for what the map draws.
    pub(super) fn show_map(self: &Rc<Self>, started: Instant) {
        let page = Rc::clone(&self.photo_map);
        if page.wants_atlas() {
            let atlas = self.source.atlas();
            let page = Rc::downgrade(&page);
            glib::spawn_future_local(async move {
                let atlas = atlas.await;
                if let Some(page) = page.upgrade() {
                    page.set_atlas(atlas);
                }
            });
        }
        let reading = page.start_reading();
        let shown: Vec<ItemId> = self
            .items
            .borrow()
            .iter()
            .filter(|item| !item.hidden)
            .map(|item| item.id)
            .collect();
        let located = self.source.located();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = located.await;
            let located = match result {
                Ok(located) => located,
                Err(error) => {
                    if let Some(navigation) = navigation.upgrade() {
                        navigation.notifications.show(&error);
                    }
                    return;
                }
            };
            let Ok(groups) = gio::spawn_blocking(move || photo_map::grouped(located, shown)).await
            else {
                return;
            };
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            let count = groups.len();
            if !navigation.photo_map.show(reading, groups) {
                return;
            }
            glister_profiler::profile!(
                "map: {count} items shown in {:.2}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            frame_profile::next_paint(
                &navigation.stack,
                started,
                format!("map: {count} items first painted"),
            );
        });
    }

    /// Opens the pictures of a marker no closer zoom separates.
    pub(super) fn open_spot(self: &Rc<Self>, spot: photo_map::Spot) {
        let Some(&first) = spot.items.first() else {
            return;
        };
        self.spot.replace(spot);
        self.go(Page::Spot(first));
    }

    /// Shows the spot's pictures the timeline shows, and its title.
    pub(super) fn show_spot(&self, started: Instant) {
        let (items, title) = self.spot_items();
        let count = items.len();
        self.title.set_label(&title);
        self.collection.show(items);
        glister_profiler::profile!(
            "map: spot of {count} items shown in {:.2}ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        frame_profile::next_paint(
            &self.stack,
            started,
            format!("map: spot of {count} items first painted"),
        );
    }

    /// The spot's items the timeline shows, in its order, and the page's
    /// title: the town nearest to them, or how many there are.
    pub(super) fn spot_items(&self) -> (Vec<TimelineItem>, String) {
        let spot = self.spot.borrow();
        let ids: HashSet<ItemId> = spot.items.iter().copied().collect();
        let items: Vec<TimelineItem> = self
            .items
            .borrow()
            .iter()
            .filter(|item| !item.hidden && ids.contains(&item.id))
            .cloned()
            .collect();
        let title = match &spot.town {
            Some(town) => format!("Near {town}"),
            None => {
                let videos = items
                    .iter()
                    .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
                    .count();
                format::photos_and_videos((items.len() - videos) as u32, videos as u32)
            }
        };
        (items, title)
    }
}
