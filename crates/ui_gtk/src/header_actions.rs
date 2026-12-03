// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A view's actions, centred in the header ([`crate::header::bar`]). The
//! view's controls (Photos or Faces, the thumbnail style and size, the
//! viewer's toggles) are not actions: they sit at the right.
//!
//! Pinned items (the selection count, a group's suggestion) always show.
//! Buttons show in order while they fit; when the window is too narrow,
//! the last ones move to the "More actions" menu, which takes the place of
//! the first of them, so the first buttons, the most used, stay in sight. Nothing is clipped: the minimum width holds
//! the pinned items and the menu; only then does the title shorten. Hidden
//! items take no part.
//!
//! Every button here is as tall as the toggle groups: the stylesheet sizes
//! `.header-actions` and the view's controls once for all of them.

use std::cell::RefCell;

use gtk::{glib, prelude::*, subclass::prelude::*};

/// Space between two items.
const SPACING: i32 = 6;

/// An item of the header's actions.
#[derive(Clone, Debug)]
pub enum HeaderItem {
    /// Always shown.
    Pinned(gtk::Widget),
    /// Shown while it fits, else in the "More actions" menu.
    Button(gtk::Button),
}

impl HeaderItem {
    fn widget(&self) -> &gtk::Widget {
        match self {
            HeaderItem::Pinned(widget) => widget,
            HeaderItem::Button(button) => button.upcast_ref(),
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct HeaderActions {
        pub(super) items: RefCell<Vec<HeaderItem>>,
        pub(super) more: gtk::MenuButton,
        /// The buttons that do not fit, as the menu lists them.
        pub(super) menu: gtk::Box,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for HeaderActions {
        const NAME: &'static str = "GlisterHeaderActions";
        type Type = super::HeaderActions;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("headeractions");
        }
    }

    impl ObjectImpl for HeaderActions {
        fn constructed(&self) {
            self.parent_constructed();
            let actions = self.obj();
            actions.add_css_class("header-actions");
            self.menu.set_orientation(gtk::Orientation::Vertical);
            self.menu.set_spacing(2);
            let popover = gtk::Popover::new();
            popover.set_child(Some(&self.menu));
            self.more.set_popover(Some(&popover));
            self.more.set_icon_name("view-more-symbolic");
            self.more.set_tooltip_text(Some("More actions"));
            self.more.add_css_class("flat");
            self.more.set_valign(gtk::Align::Center);
            let weak = actions.downgrade();
            self.more.set_create_popup_func(move |_| {
                if let Some(actions) = weak.upgrade() {
                    actions.fill_menu();
                }
            });
            self.more.set_parent(&*actions);
        }

        fn dispose(&self) {
            for item in self.items.take() {
                item.widget().unparent();
            }
            self.more.unparent();
        }
    }

    impl WidgetImpl for HeaderActions {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let items = self.items.borrow();
            let shown: Vec<&HeaderItem> = items
                .iter()
                .filter(|item| item.widget().is_visible())
                .collect();
            if orientation == gtk::Orientation::Vertical {
                let (minimum, natural) = shown
                    .iter()
                    .map(|item| item.widget())
                    .chain(std::iter::once(self.more.upcast_ref()))
                    .map(|widget| {
                        let (minimum, natural, _, _) = widget.measure(orientation, -1);
                        (minimum, natural)
                    })
                    .fold((0, 0), |(a, b), (c, d)| (a.max(c), b.max(d)));
                return (minimum, natural, -1, -1);
            }
            let natural = row_width(shown.iter().map(|item| natural_width(item.widget())));
            let mut pinned: Vec<i32> = shown
                .iter()
                .filter(|item| matches!(item, HeaderItem::Pinned(_)))
                .map(|item| natural_width(item.widget()))
                .collect();
            if shown
                .iter()
                .any(|item| matches!(item, HeaderItem::Button(_)))
            {
                pinned.push(natural_width(self.more.upcast_ref()));
            }
            let minimum = row_width(pinned.into_iter()).min(natural);
            (minimum, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let items = self.items.borrow();
            let shown: Vec<&HeaderItem> = items
                .iter()
                .filter(|item| item.widget().is_visible())
                .collect();
            let all = row_width(shown.iter().map(|item| natural_width(item.widget())));
            let mut fits = vec![true; shown.len()];
            if all > width {
                // What is left for the buttons once the pinned items and the
                // menu have their room; the first buttons that fit take it.
                let mut room = width - natural_width(self.more.upcast_ref());
                for item in &shown {
                    if let HeaderItem::Pinned(widget) = item {
                        room -= natural_width(widget) + SPACING;
                    }
                }
                let mut full = false;
                for (index, item) in shown.iter().enumerate() {
                    if let HeaderItem::Button(button) = item {
                        let needed = natural_width(button.upcast_ref()) + SPACING;
                        full |= needed > room;
                        if full {
                            fits[index] = false;
                        } else {
                            room -= needed;
                        }
                    }
                }
            }
            // The menu takes the place of the first button that does not fit.
            let mut row: Vec<&gtk::Widget> = Vec::new();
            let mut collapsed = false;
            for (item, fits) in shown.iter().zip(&fits) {
                item.widget().set_child_visible(*fits);
                if *fits {
                    row.push(item.widget());
                } else if !collapsed {
                    collapsed = true;
                    row.push(self.more.upcast_ref());
                }
            }
            self.more.set_child_visible(collapsed);
            let used = row_width(row.iter().map(|widget| natural_width(widget)));
            let mut x = ((width - used) / 2).max(0);
            for widget in row {
                let child_width = natural_width(widget);
                widget.size_allocate(&gtk::Allocation::new(x, 0, child_width, height), -1);
                x += child_width + SPACING;
            }
        }
    }
}

glib::wrapper! {
    pub struct HeaderActions(ObjectSubclass<imp::HeaderActions>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for HeaderActions {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl HeaderActions {
    /// Shows `items`, in order, in place of the previous ones.
    pub fn set_items(&self, items: Vec<HeaderItem>) {
        let imp = self.imp();
        // An open menu lists the previous items.
        imp.more.popdown();
        for item in imp.items.take() {
            item.widget().unparent();
        }
        for item in &items {
            let widget = item.widget();
            widget.set_valign(gtk::Align::Center);
            widget.insert_before(self, Some(&imp.more));
        }
        imp.items.replace(items);
        self.queue_resize();
    }

    /// Lists the buttons that do not fit, each doing what it does.
    fn fill_menu(&self) {
        let imp = self.imp();
        while let Some(child) = imp.menu.first_child() {
            imp.menu.remove(&child);
        }
        for item in imp.items.borrow().iter() {
            let HeaderItem::Button(button) = item else {
                continue;
            };
            if !button.is_visible() || button.is_child_visible() {
                continue;
            }
            let entry = gtk::Button::with_label(&button.label().unwrap_or_default());
            entry.add_css_class("flat");
            entry.set_tooltip_text(button.tooltip_text().as_deref());
            if let Some(label) = entry.child().and_downcast::<gtk::Label>() {
                label.set_xalign(0.0);
            }
            // Weak: the menu button owns this entry.
            let (more, button) = (imp.more.downgrade(), button.clone());
            entry.connect_clicked(move |_| {
                if let Some(more) = more.upgrade() {
                    more.popdown();
                }
                button.emit_clicked();
            });
            imp.menu.append(&entry);
        }
    }

    /// The "More actions" button, shown while some buttons do not fit.
    #[cfg(test)]
    pub fn more(&self) -> gtk::MenuButton {
        self.imp().more.clone()
    }
}

/// Where a popover for `button` should point: the button, or the "More
/// actions" menu while the button is in it.
pub fn anchor(button: &gtk::Button) -> gtk::Widget {
    match button.parent().and_downcast::<HeaderActions>() {
        Some(actions) if !button.is_child_visible() => actions.imp().more.clone().upcast(),
        _ => button.clone().upcast(),
    }
}

fn natural_width(widget: &gtk::Widget) -> i32 {
    widget.measure(gtk::Orientation::Horizontal, -1).1
}

/// The width of `widths` side by side.
fn row_width(widths: impl Iterator<Item = i32>) -> i32 {
    let (sum, count) = widths.fold((0, 0), |(sum, count), width| (sum + width, count + 1));
    sum + SPACING * (count - 1).max(0)
}
