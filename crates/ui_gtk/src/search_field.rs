// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The header's search field, which gives way when the header is short of
//! room: the field while it fits, else a search button, else nothing, so it
//! adds nothing to the header's minimum width, which is the window's. The
//! button and Ctrl+F ([`SearchField::open`]) open the same field in a
//! popover under it; closing the popover puts the field back in place.
//!
//! The field brings its own space before it, so it leaves none when it
//! does not show.

use gtk::{glib, prelude::*, subclass::prelude::*};

/// The space before the field or the button, as between the header's items.
const GAP: i32 = 10;

/// How long typing pauses before the search runs: enough to skip the
/// letters typed in a row, short enough to feel live.
const SEARCH_DELAY_MS: u32 = 150;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SearchField {
        pub(super) entry: gtk::SearchEntry,
        pub(super) button: gtk::Button,
        /// Holds the field while it is opened from the button.
        pub(super) popover: gtk::Popover,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SearchField {
        const NAME: &'static str = "GlisterSearchField";
        type Type = super::SearchField;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for SearchField {
        fn constructed(&self) {
            self.parent_constructed();
            let field = self.obj();
            field.set_valign(gtk::Align::Center);

            let entry = &self.entry;
            entry.set_placeholder_text(Some("Search…"));
            entry.set_tooltip_text(Some(
                "Titles, comments, tags, albums, events, cameras, file names, or a date: \
                 2019, 2019-07, 2019-07-14",
            ));
            entry.set_search_delay(SEARCH_DELAY_MS);
            // Its natural width is the mockup's 210 px; it shows from this
            // narrower width on.
            entry.set_width_chars(8);
            entry.set_parent(&*field);

            self.button.set_icon_name("system-search-symbolic");
            self.button.set_tooltip_text(Some("Search"));
            self.button.add_css_class("flat");
            self.button.set_parent(&*field);
            let weak = field.downgrade();
            self.button.connect_clicked(move |_| {
                if let Some(field) = weak.upgrade() {
                    field.open();
                }
            });

            self.popover.set_parent(&*field);
            let weak = field.downgrade();
            self.popover.connect_closed(move |popover| {
                let Some(field) = weak.upgrade() else {
                    return;
                };
                let entry = &field.imp().entry;
                if popover.child().as_ref() == Some(entry.upcast_ref()) {
                    popover.set_child(None::<&gtk::Widget>);
                    entry.insert_before(&field, Some(&field.imp().button));
                }
            });
        }

        fn dispose(&self) {
            if self.entry.parent().as_ref() == Some(self.obj().upcast_ref()) {
                self.entry.unparent();
            }
            self.button.unparent();
            self.popover.unparent();
        }
    }

    impl WidgetImpl for SearchField {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let shown: &gtk::Widget = if self.holds_entry() {
                self.entry.upcast_ref()
            } else {
                self.button.upcast_ref()
            };
            let (minimum, natural, _, _) = shown.measure(orientation, for_size);
            if orientation == gtk::Orientation::Horizontal {
                // Nothing at least: it gives way rather than widen the window.
                (0, natural + GAP, -1, -1)
            } else {
                let (button_minimum, button_natural, _, _) =
                    self.button.measure(orientation, for_size);
                (
                    minimum.max(button_minimum),
                    natural.max(button_natural),
                    -1,
                    -1,
                )
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let room = width - GAP;
            let widths = |widget: &gtk::Widget| {
                let (minimum, natural, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);
                (minimum, natural)
            };
            let entry_shown = self.holds_entry() && room >= widths(self.entry.upcast_ref()).0;
            let button_natural = widths(self.button.upcast_ref()).1;
            let button_shown = !entry_shown && room >= button_natural;
            if self.holds_entry() {
                self.entry.set_child_visible(entry_shown);
            }
            self.button.set_child_visible(button_shown);
            let place = |widget: &gtk::Widget, child_width: i32| {
                let (_, natural, _, _) = widget.measure(gtk::Orientation::Vertical, child_width);
                let child_height = natural.min(height);
                widget.size_allocate(
                    &gtk::Allocation::new(
                        GAP,
                        (height - child_height) / 2,
                        child_width,
                        child_height,
                    ),
                    -1,
                );
            };
            if entry_shown {
                place(
                    self.entry.upcast_ref(),
                    room.min(widths(self.entry.upcast_ref()).1),
                );
            }
            if button_shown {
                place(self.button.upcast_ref(), button_natural);
            }
            self.popover.present();
        }
    }

    impl SearchField {
        /// Whether the field is in place, not in the popover.
        pub(super) fn holds_entry(&self) -> bool {
            self.entry.parent().as_ref() == Some(self.obj().upcast_ref())
        }
    }
}

glib::wrapper! {
    pub struct SearchField(ObjectSubclass<imp::SearchField>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for SearchField {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl SearchField {
    /// The search field itself.
    pub fn entry(&self) -> gtk::SearchEntry {
        self.imp().entry.clone()
    }

    /// Puts the keys in the field: in place if it shows, else in the
    /// popover under the button.
    pub fn open(&self) {
        let imp = self.imp();
        if imp.holds_entry() && imp.entry.is_child_visible() {
            imp.entry.grab_focus();
            return;
        }
        if imp.holds_entry() {
            imp.entry.unparent();
            imp.entry.set_child_visible(true);
            imp.popover.set_child(Some(&imp.entry));
            self.queue_resize();
        }
        imp.popover.popup();
        imp.entry.grab_focus();
    }

    /// Closes the popover the field was opened in, if it is open; the
    /// field goes back in place. Returns whether it was open.
    pub fn close(&self) -> bool {
        let popover = &self.imp().popover;
        let open = popover.is_visible();
        popover.popdown();
        open
    }
}
