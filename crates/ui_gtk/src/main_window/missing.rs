// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Items whose original is missing, moved or deleted outside Glister.
//! They stay in the library: their tiles and the viewer say so. When the
//! window comes back to the front, the timelines ask again for the
//! thumbnails they had none of, so a file put back meanwhile shows.

use std::rc::Rc;

use gtk::prelude::*;

use super::Navigation;

/// Follows the window's return to the front for `navigation`.
pub(super) fn follow(window: &gtk::ApplicationWindow, navigation: &Rc<Navigation>) {
    let navigation = Rc::downgrade(navigation);
    window.connect_is_active_notify(move |window| {
        if let Some(navigation) = navigation.upgrade()
            && window.is_active()
        {
            navigation.photos.ask_again();
            navigation.collection.timeline.ask_again();
        }
    });
}
