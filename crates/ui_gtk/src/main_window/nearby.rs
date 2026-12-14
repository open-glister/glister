// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Nearby: the photos and videos taken within the distance the header's
//! slider chooses of where one picture was taken, newest first, a section
//! per month ([`crate::nearby`]). The library finds them in one query,
//! away from the main loop, whenever the page shows, its distance changes
//! or the timeline does (a place set, items deleted or imported). The page
//! takes them from the timeline, so hidden items never show, as on the
//! timeline. Its title names the picture's place once read: "Near Lyon",
//! or "Nearby" for a place not named.

use std::{collections::HashSet, rc::Rc, time::Instant};

use gtk::glib;

use super::{Navigation, Page};
use crate::{
    frame_profile,
    source::{ItemId, TimelineItem},
};

impl Navigation {
    /// Shows the items taken near `centre`, read again, if its page is
    /// still shown at the same distance when they arrive.
    pub(super) fn show_nearby(self: &Rc<Self>, centre: ItemId, started: Instant) {
        let metres = self.collection.distance.metres();
        let found = self.source.nearby(centre, metres);
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = found.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            if navigation.current.get() != Page::Nearby(centre)
                || navigation.collection.distance.metres() != metres
            {
                return;
            }
            let nearby = match result {
                Ok(nearby) => nearby,
                Err(error) => {
                    navigation.notifications.show(&error);
                    return;
                }
            };
            let title = match &nearby.place {
                Some(place) => format!("Near {place}"),
                None => "Nearby".to_owned(),
            };
            navigation.title.set_label(&title);
            let found: HashSet<ItemId> = nearby.items.into_iter().collect();
            let items: Vec<TimelineItem> = navigation
                .items
                .borrow()
                .iter()
                .filter(|item| !item.hidden && found.contains(&item.id))
                .cloned()
                .collect();
            let count = items.len();
            navigation.collection.show(items);
            glister_profiler::profile!(
                "nearby: {count} items within {metres} m shown in {:.2}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            frame_profile::next_paint(
                &navigation.stack,
                started,
                format!("nearby: {count} items first painted"),
            );
        });
    }
}
