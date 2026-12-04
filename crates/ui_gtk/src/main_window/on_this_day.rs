// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! On this day: the photos and videos captured on today's month and day
//! in earlier years, newest first, a section per year. "Today" is this
//! computer's date; capture times are read on the camera's wall clock, as
//! everywhere. On 28 February of a year without a 29th, those of 29
//! February come too ([`crate::source::LibrarySource::on_this_day`]).
//!
//! The library finds them in one indexed query, read again when the
//! timeline changes (a date set, items deleted or imported) and when the
//! day changes ([`DayWatch`]): at midnight, or on resume once it has
//! passed. The page and the sidebar's count take them from the timeline,
//! so items in the Trash, hidden and undated items never show; missing
//! originals do, as in every view. The row shows only on days with some.

use std::{cell::RefCell, rc::Rc};

use gtk::{glib, prelude::*};

use super::{Navigation, Page};
use crate::{
    days::{self, DayWatch},
    source::TimelineItem,
};

/// Reads the day again for `navigation` whenever it may have changed,
/// while `window` is open.
pub(super) fn follow_days(window: &gtk::ApplicationWindow, navigation: &Rc<Navigation>) {
    let navigation = Rc::downgrade(navigation);
    // Without it, the day is read again only with the timeline.
    let watch = DayWatch::new(move || {
        if let Some(navigation) = navigation.upgrade() {
            navigation.read_on_this_day();
        }
    })
    .ok();
    let watch = RefCell::new(watch);
    window.connect_destroy(move |_| {
        watch.take();
    });
}

impl Navigation {
    /// The timeline's items captured on this day in earlier years, as
    /// last read, in its order; hidden ones stay out, as on the timeline.
    pub(super) fn on_this_day_items(&self) -> Vec<TimelineItem> {
        let found = self.on_this_day.borrow();
        self.items
            .borrow()
            .iter()
            .filter(|item| !item.hidden && found.contains(&item.id))
            .cloned()
            .collect()
    }

    /// Reads the items of today again, away from the main loop; the
    /// sidebar's count and the page follow.
    pub(super) fn read_on_this_day(self: &Rc<Self>) {
        let reading = self.source.on_this_day(days::today());
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = reading.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(found) => {
                    navigation.on_this_day.replace(found.into_iter().collect());
                    navigation
                        .sidebar
                        .set_on_this_day_count(navigation.on_this_day_items().len());
                    if navigation.current.get() == Page::OnThisDay {
                        navigation.refresh_collection();
                    }
                }
                Err(error) => navigation.notifications.show(&error),
            }
        });
    }
}
