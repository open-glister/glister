// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The header's search: a search button that reveals the field beside it
//! ([`SearchField::open`], also Ctrl+F) and hides it again ([`SearchField::close`],
//! Esc on the empty field, or the button again). It stays open while it
//! holds a query. When the header is short of room it gives way: the field
//! while it fits, else the button, else nothing, so it adds nothing to the
//! header's minimum width, which is the window's. Opened without room, the
//! field shows in a popover under the button; closing the popover puts it
//! back in place.
//!
//! It brings its own space before it, so it leaves none when it does not
//! show.

use std::cell::Cell;

use gtk::{glib, prelude::*, subclass::prelude::*};

/// The space before the field or the button, as between the header's items.
const GAP: i32 = 10;

/// The space between the field and the button.
const SPACING: i32 = 6;

/// How long typing pauses before the search runs: enough to skip the
/// letters typed in a row, short enough to feel live.
pub(crate) const SEARCH_DELAY_MS: u32 = 150;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SearchField {
        pub(super) entry: gtk::SearchEntry,
        /// Active while the field is open.
        pub(super) button: gtk::ToggleButton,
        /// Holds the field while it is open without room in the header.
        pub(super) popover: gtk::Popover,
        /// Set by [`super::SearchField::open`]: the next layout, which
        /// knows whether the field fits, gives it the keys.
        pub(super) opening: Cell<bool>,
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
                 2019, 2019-07, 2019-07-14, 2019..2021",
            ));
            entry.set_search_delay(SEARCH_DELAY_MS);
            // Its natural width is the mockup's 210 px; it shows from this
            // narrower width on.
            entry.set_width_chars(8);
            entry.set_parent(&*field);

            self.button.set_icon_name("system-search-symbolic");
            crate::header::set_icon_label(&self.button, "Search (Ctrl+F)");
            self.button.add_css_class("flat");
            self.button.set_parent(&*field);
            let weak = field.downgrade();
            self.button.connect_clicked(move |button| {
                if let Some(field) = weak.upgrade() {
                    if button.is_active() {
                        field.imp().opening.set(true);
                    } else if field.imp().entry_shown() {
                        field.close();
                    } else {
                        // Open with a query but out of sight, as after a
                        // click outside its popover: it shows again.
                        field.open();
                    }
                }
            });
            let weak = field.downgrade();
            self.button.connect_toggled(move |_| {
                if let Some(field) = weak.upgrade() {
                    field.queue_resize();
                }
            });
            // A query keeps it open, typed or set.
            let weak = field.downgrade();
            entry.connect_changed(move |entry| {
                if let Some(field) = weak.upgrade()
                    && !entry.text().is_empty()
                {
                    field.imp().button.set_active(true);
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
                    if entry.text().is_empty() {
                        field.imp().button.set_active(false);
                    }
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
            let (button_minimum, button_natural, _, _) = self.button.measure(orientation, for_size);
            let in_place = self.in_place();
            if orientation == gtk::Orientation::Horizontal {
                let entry = if in_place {
                    self.entry.measure(orientation, -1).1 + SPACING
                } else {
                    0
                };
                // Nothing at least: it gives way rather than widen the window.
                (0, GAP + entry + button_natural, -1, -1)
            } else if in_place {
                let (minimum, natural, _, _) = self.entry.measure(orientation, for_size);
                (
                    minimum.max(button_minimum),
                    natural.max(button_natural),
                    -1,
                    -1,
                )
            } else {
                (button_minimum, button_natural, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let natural = |widget: &gtk::Widget| widget.measure(gtk::Orientation::Horizontal, -1);
            let button_width = natural(self.button.upcast_ref()).1;
            let button_shown = width - GAP >= button_width;
            let room = width - GAP - button_width - SPACING;
            let (entry_minimum, entry_natural, _, _) = natural(self.entry.upcast_ref());
            let entry_shown = self.in_place() && button_shown && room >= entry_minimum;
            if self.holds_entry() {
                self.entry.set_child_visible(entry_shown);
            }
            self.button.set_child_visible(button_shown);
            let place = |widget: &gtk::Widget, x: i32, child_width: i32| {
                let (_, natural, _, _) = widget.measure(gtk::Orientation::Vertical, child_width);
                let child_height = natural.min(height);
                widget.size_allocate(
                    &gtk::Allocation::new(
                        x,
                        (height - child_height) / 2,
                        child_width,
                        child_height,
                    ),
                    -1,
                );
            };
            let mut x = GAP;
            if entry_shown {
                let entry_width = room.min(entry_natural);
                place(self.entry.upcast_ref(), x, entry_width);
                x += entry_width + SPACING;
            }
            if button_shown {
                place(self.button.upcast_ref(), x, button_width);
            }
            self.popover.present();
            // Once laid out, the field takes the keys: in place if it
            // fits, else in the popover. Moving it cannot happen during
            // this layout.
            if self.opening.take() {
                let field = self.obj().downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(field) = field.upgrade() {
                        field.give_keys(entry_shown);
                    }
                });
            }
        }
    }

    impl SearchField {
        /// Whether the field is in place, not in the popover.
        pub(super) fn holds_entry(&self) -> bool {
            self.entry.parent().as_ref() == Some(self.obj().upcast_ref())
        }

        /// Whether the field is in sight: in place or in the popover.
        pub(super) fn entry_shown(&self) -> bool {
            self.popover.is_visible() || (self.holds_entry() && self.entry.is_child_visible())
        }

        /// Whether the field is open and in place.
        fn in_place(&self) -> bool {
            self.button.is_active() && self.holds_entry()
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

    /// Opens the field and puts the keys in it.
    pub fn open(&self) {
        let imp = self.imp();
        if imp.button.is_active() && imp.entry.is_child_visible() {
            imp.entry.grab_focus();
            return;
        }
        imp.button.set_active(true);
        imp.opening.set(true);
        self.queue_resize();
    }

    /// The field after its layout: in place if it fits, else in the
    /// popover under the button; either way with the keys.
    fn give_keys(&self, in_place: bool) {
        let imp = self.imp();
        if !in_place && imp.holds_entry() {
            imp.entry.unparent();
            imp.entry.set_child_visible(true);
            imp.popover.set_child(Some(&imp.entry));
            self.queue_resize();
            imp.popover.popup();
        }
        imp.entry.grab_focus();
    }

    /// Closes the field, emptying it. Returns whether it was open.
    pub fn close(&self) -> bool {
        let imp = self.imp();
        let open = imp.button.is_active() || imp.popover.is_visible();
        imp.entry.set_text("");
        imp.popover.popdown();
        imp.button.set_active(false);
        open
    }
}
