// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A view's actions, centred in the header ([`crate::header::bar`]). The
//! view's controls (Photos or Faces, the thumbnail style and size, the
//! viewer's ⓘ toggle) are not actions: they sit at the right.
//!
//! Pinned items (the selection count, a group's suggestion) always show.
//! Buttons show in order while they fit; when the window is too narrow,
//! the last ones move to the "More actions" menu, which takes the place of
//! the first of them, so the first buttons, the most used, stay in sight.
//! Before any moves, the buttons with a short label ([`FittingLabel`])
//! show it. A group of linked buttons ([`LinkedGroup`]) moves its last
//! buttons first, its first one last, so that it keeps its main action in
//! sight longest; the menu follows what is left of it. Nothing is
//! clipped: the minimum width holds the pinned items, the separators and
//! the menu; only then does the title shorten. Hidden items take no part,
//! and a separator shows only between two items shown, before the menu.
//! A rarely used button can live in the menu only, whatever the width.
//!
//! Every button here is as tall as the toggle groups: the stylesheet sizes
//! `.header-actions` and the view's controls once for all of them.

use std::cell::{Cell, RefCell};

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
    /// Buttons linked as one shape ([`linked`]): the first ones that fit
    /// shown, the others in the menu.
    Group(LinkedGroup),
    /// Sets apart the items that act on different things.
    Separator(gtk::Separator),
    /// Always in the "More actions" menu, never in the row.
    Menu(gtk::Button),
}

impl HeaderItem {
    pub fn widget(&self) -> &gtk::Widget {
        match self {
            HeaderItem::Pinned(widget) => widget,
            HeaderItem::Button(button) | HeaderItem::Menu(button) => button.upcast_ref(),
            HeaderItem::Group(group) => group.upcast_ref(),
            HeaderItem::Separator(separator) => separator.upcast_ref(),
        }
    }

    /// Whether it is a menu-only item that shows.
    fn in_menu_only(&self) -> bool {
        matches!(self, HeaderItem::Menu(_)) && self.widget().is_visible()
    }

    /// Whether it may move to the "More actions" menu.
    fn folds(&self) -> bool {
        matches!(self, HeaderItem::Button(_) | HeaderItem::Group(_))
    }

    /// A separator between the items before it and those after it.
    pub fn separator() -> Self {
        HeaderItem::Separator(gtk::Separator::new(gtk::Orientation::Vertical))
    }
}

/// `buttons` side by side as one group, as GTK links them.
pub fn linked(buttons: &[&gtk::Button]) -> LinkedGroup {
    let group: LinkedGroup = glib::Object::new();
    for button in buttons {
        button.set_parent(&group);
    }
    group
}

mod group {
    use super::*;

    #[derive(Default)]
    pub struct LinkedGroup {
        /// How many of its buttons shown show in the row; `None`, all.
        pub(super) shown: Cell<Option<usize>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LinkedGroup {
        const NAME: &'static str = "GlisterLinkedGroup";
        type Type = super::LinkedGroup;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("box");
        }
    }

    impl ObjectImpl for LinkedGroup {
        fn constructed(&self) {
            self.parent_constructed();
            let group = self.obj();
            group.add_css_class("linked");
            // Its rounded shape clips the buttons shown, however many.
            group.set_overflow(gtk::Overflow::Hidden);
        }

        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for LinkedGroup {
        /// Across, at least its first button, short: the others may go to
        /// the menu.
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let sizes: Vec<(i32, i32)> = self
                .obj()
                .buttons()
                .into_iter()
                .map(|button| {
                    let (minimum, natural, _, _) = button.measure(orientation, -1);
                    (minimum, natural)
                })
                .collect();
            let (minimum, natural) = if orientation == gtk::Orientation::Horizontal {
                let first = sizes.first().map_or(0, |(minimum, _)| *minimum);
                (first, sizes.iter().map(|(_, natural)| natural).sum())
            } else {
                sizes
                    .iter()
                    .fold((0, 0), |(a, b), (c, d)| (a.max(*c), b.max(*d)))
            };
            (minimum, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let buttons = self.obj().buttons();
            let count = self.shown.get().unwrap_or(buttons.len()).min(buttons.len());
            // Their whole labels if they fit, else their short ones.
            let natural: i32 = buttons[..count]
                .iter()
                .map(|button| natural_width(button.upcast_ref()))
                .sum();
            let mut x = 0;
            for (index, button) in buttons.iter().enumerate() {
                let shown = index < count;
                button.set_child_visible(shown);
                if shown {
                    let (minimum, natural_width, _, _) =
                        button.measure(gtk::Orientation::Horizontal, -1);
                    let child = if natural <= width {
                        natural_width
                    } else {
                        minimum
                    };
                    let child = child.min(width - x).max(0);
                    button.size_allocate(&gtk::Allocation::new(x, 0, child, height), baseline);
                    x += child;
                }
            }
        }
    }
}

glib::wrapper! {
    /// Buttons side by side as one shape ([`linked`]). In the header, the
    /// first of them that fit show, the others go to the menu.
    pub struct LinkedGroup(ObjectSubclass<group::LinkedGroup>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl LinkedGroup {
    /// Its buttons shown, in order.
    pub fn buttons(&self) -> Vec<gtk::Button> {
        let mut buttons = Vec::new();
        let mut child = self.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            if current.is_visible()
                && let Ok(button) = current.downcast::<gtk::Button>()
            {
                buttons.push(button);
            }
        }
        buttons
    }

    /// Shows only its first `count` buttons, or all of them.
    fn show_first(&self, count: Option<usize>) {
        self.imp().shown.set(count);
    }

    /// The widths of its buttons, their short labels if `short`.
    fn widths(&self, short: bool) -> Vec<i32> {
        self.buttons()
            .iter()
            .map(|button| {
                let (minimum, natural, _, _) = button.measure(gtk::Orientation::Horizontal, -1);
                if short { minimum } else { natural }
            })
            .collect()
    }
}

/// A button labelled `label`, `icon` before it.
pub fn icon_button(icon: &str, label: &str) -> gtk::Button {
    labelled_icon_button(icon, gtk::Label::new(Some(label)).upcast_ref())
}

/// An [`icon_button`] labelled `short` while `label` does not fit.
pub fn fitting_icon_button(icon: &str, label: &str, short: &str) -> gtk::Button {
    let button = labelled_icon_button(icon, FittingLabel::new(label, short).upcast_ref());
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

fn labelled_icon_button(icon: &str, label: &gtk::Widget) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.append(&gtk::Image::from_icon_name(icon));
    content.append(label);
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button
}

/// A button that opens a menu, labelled `label`, `icon` before it, with a
/// down arrow, as GTK's menu buttons are: it pops its menu up itself
/// ([`crate::share::popup_menu`]), so that it folds as any button does.
pub fn menu_button(icon: Option<&str>, label: &str) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    if let Some(icon) = icon {
        // As far from the label as an [`icon_button`]'s.
        let image = gtk::Image::from_icon_name(icon);
        image.set_margin_end(2);
        content.append(&image);
    }
    content.append(&gtk::Label::new(Some(label)));
    content.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button
}

/// The text of `button`: its label, or that of an [`icon_button`] or a
/// [`menu_button`], whole.
fn text(button: &gtk::Button) -> glib::GString {
    button
        .label()
        .or_else(|| {
            let mut child = button.child()?.first_child();
            while let Some(current) = child {
                if let Some(label) = current.downcast_ref::<gtk::Label>() {
                    return Some(label.label());
                }
                if let Some(label) = current.downcast_ref::<FittingLabel>() {
                    return Some(label.imp().long.label());
                }
                child = current.next_sibling();
            }
            None
        })
        .unwrap_or_default()
}

/// The items to lay out in the row: those shown, each separator only
/// between two others.
fn shown(items: &[HeaderItem]) -> Vec<&HeaderItem> {
    let mut shown: Vec<&HeaderItem> = Vec::new();
    for item in items
        .iter()
        .filter(|item| item.widget().is_visible() && !matches!(item, HeaderItem::Menu(_)))
    {
        if matches!(item, HeaderItem::Separator(_))
            && shown
                .last()
                .is_none_or(|last| matches!(last, HeaderItem::Separator(_)))
        {
            continue;
        }
        shown.push(item);
    }
    if shown
        .last()
        .is_some_and(|last| matches!(last, HeaderItem::Separator(_)))
    {
        shown.pop();
    }
    shown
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
            crate::header::set_icon_label(&self.more, "More actions");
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
            let shown = shown(&items);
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
            let menu_only = items.iter().any(HeaderItem::in_menu_only);
            let more = natural_width(self.more.upcast_ref());
            let natural = row_width(
                shown
                    .iter()
                    .map(|item| natural_width(item.widget()))
                    .chain(menu_only.then_some(more)),
            );
            let mut pinned: Vec<i32> = shown
                .iter()
                .filter(|item| !item.folds())
                .map(|item| natural_width(item.widget()))
                .collect();
            if menu_only || shown.iter().any(|item| item.folds()) {
                pinned.push(more);
            }
            let minimum = row_width(pinned.into_iter()).min(natural);
            (minimum, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let items = self.items.borrow();
            // Separators left out, and menu-only items, stay out of sight.
            for item in items.iter() {
                if matches!(item, HeaderItem::Separator(_) | HeaderItem::Menu(_)) {
                    item.widget().set_child_visible(false);
                }
            }
            let menu_only = items.iter().any(HeaderItem::in_menu_only);
            let shown = shown(&items);
            let more = natural_width(self.more.upcast_ref());
            // Short, the buttons take their minimum width: their short
            // labels.
            let width_of = |item: &HeaderItem, short: bool| {
                let (minimum, natural, _, _) =
                    item.widget().measure(gtk::Orientation::Horizontal, -1);
                match item {
                    // Whole, with every short label.
                    HeaderItem::Group(group) if short => group.widths(true).iter().sum(),
                    _ if short && item.folds() => minimum,
                    _ => natural,
                }
            };
            let all = |short: bool| {
                row_width(
                    shown
                        .iter()
                        .map(|item| width_of(item, short))
                        .chain(menu_only.then_some(more)),
                )
            };
            let mut short = all(false) > width;
            let mut fits = vec![true; shown.len()];
            // How many of a group's first buttons show, when not all.
            let mut part: Vec<Option<usize>> = vec![None; shown.len()];
            // The width of the first `count` buttons of `group`.
            let first = |group: &LinkedGroup, count: usize, short: bool| -> i32 {
                group.widths(short).iter().take(count).sum()
            };
            if all(short) > width {
                // What is left for the buttons once the pinned items, the
                // separators and the menu have their room; the first
                // buttons that fit take it.
                let mut room = width - more;
                for item in shown.iter().filter(|item| !item.folds()) {
                    room -= width_of(item, short) + SPACING;
                }
                let mut full = false;
                for (index, item) in shown.iter().enumerate() {
                    if !item.folds() {
                        continue;
                    }
                    let needed = width_of(item, short) + SPACING;
                    if !full && needed > room {
                        full = true;
                        // A group keeps the first of its buttons that fit.
                        if let HeaderItem::Group(group) = item {
                            let mut used = SPACING;
                            let count = group
                                .widths(short)
                                .iter()
                                .take_while(|width| {
                                    used += **width;
                                    used <= room
                                })
                                .count();
                            if count > 0 {
                                part[index] = Some(count);
                                continue;
                            }
                        }
                    }
                    if full {
                        fits[index] = false;
                    } else {
                        room -= needed;
                    }
                }
                // Those left may have room for their whole labels.
                let kept = row_width(
                    shown
                        .iter()
                        .zip(&fits)
                        .zip(&part)
                        .filter(|((_, fits), _)| **fits)
                        .map(|((item, _), part)| match (item, part) {
                            (HeaderItem::Group(group), Some(count)) => first(group, *count, false),
                            _ => width_of(item, false),
                        })
                        .chain(std::iter::once(more)),
                );
                short &= kept > width;
            }
            // The menu takes the place of the first button that does not
            // fit; a separator after it would set nothing apart.
            let mut row: Vec<(&gtk::Widget, i32)> = Vec::new();
            let mut collapsed = false;
            for ((item, fits), part) in shown.iter().zip(&fits).zip(&part) {
                let fits = *fits && !(collapsed && matches!(item, HeaderItem::Separator(_)));
                item.widget().set_child_visible(fits);
                if let HeaderItem::Group(group) = item {
                    group.show_first(*part);
                }
                if fits {
                    let width = match (item, part) {
                        (HeaderItem::Group(group), Some(count)) => first(group, *count, short),
                        _ => width_of(item, short),
                    };
                    row.push((item.widget(), width));
                    // The menu follows what is left of a group.
                    if part.is_some() && !collapsed {
                        collapsed = true;
                        row.push((self.more.upcast_ref(), more));
                    }
                } else if !collapsed {
                    collapsed = true;
                    row.push((self.more.upcast_ref(), more));
                }
            }
            // Everything fits but a menu-only item: the menu ends the row.
            if menu_only && !collapsed {
                collapsed = true;
                row.push((self.more.upcast_ref(), more));
            }
            self.more.set_child_visible(collapsed);
            let used = row_width(row.iter().map(|(_, width)| *width));
            let mut x = ((width - used) / 2).max(0);
            for (widget, child_width) in row {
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
        // Those the new items moved into a group of theirs stay there.
        for item in imp.items.take() {
            if item.widget().parent().as_ref() == Some(self.upcast_ref()) {
                item.widget().unparent();
            }
        }
        for item in &items {
            let widget = item.widget();
            widget.set_valign(gtk::Align::Center);
            widget.insert_before(self, Some(&imp.more));
        }
        imp.items.replace(items);
        self.queue_resize();
    }

    /// Lists the buttons that do not fit, and the menu-only ones, each
    /// doing what it does.
    fn fill_menu(&self) {
        let imp = self.imp();
        while let Some(child) = imp.menu.first_child() {
            imp.menu.remove(&child);
        }
        let mut folded: Vec<gtk::Button> = Vec::new();
        for item in imp.items.borrow().iter() {
            if !item.widget().is_visible() {
                continue;
            }
            let folded_away = item.folds() && !item.widget().is_child_visible();
            match item {
                HeaderItem::Button(button) if folded_away => folded.push(button.clone()),
                HeaderItem::Menu(button) => folded.push(button.clone()),
                // All of a group moved, or its last buttons.
                HeaderItem::Group(group) => folded.extend(
                    group
                        .buttons()
                        .into_iter()
                        .filter(|button| folded_away || !button.is_child_visible()),
                ),
                _ => {}
            }
        }
        for button in folded {
            let entry = gtk::Button::with_label(&text(&button));
            entry.add_css_class("flat");
            entry.set_tooltip_text(button.tooltip_text().as_deref());
            if let Some(label) = entry.child().and_downcast::<gtk::Label>() {
                label.set_xalign(0.0);
            }
            // Weak: the menu button owns this entry.
            let more = imp.more.downgrade();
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
/// actions" menu while the button, or its group, is in it.
pub fn anchor(button: &gtk::Button) -> gtk::Widget {
    let mut item: gtk::Widget = button.clone().upcast();
    // The button, or the group holding it, moved to the menu.
    let mut moved = !item.is_child_visible();
    while let Some(parent) = item.parent() {
        if let Some(actions) = parent.downcast_ref::<HeaderActions>() {
            if moved {
                return actions.imp().more.clone().upcast();
            }
            break;
        }
        item = parent;
        moved |= !item.is_child_visible();
    }
    button.clone().upcast()
}

mod fitting {
    use super::*;

    #[derive(Default)]
    pub struct FittingLabel {
        pub(super) long: gtk::Label,
        pub(super) short: gtk::Label,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FittingLabel {
        const NAME: &'static str = "GlisterFittingLabel";
        type Type = super::FittingLabel;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for FittingLabel {
        fn constructed(&self) {
            self.parent_constructed();
            self.long.set_parent(&*self.obj());
            self.short.set_parent(&*self.obj());
        }

        fn dispose(&self) {
            self.long.unparent();
            self.short.unparent();
        }
    }

    impl WidgetImpl for FittingLabel {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (long_minimum, long, _, _) = self.long.measure(orientation, -1);
            let (short_minimum, short, _, _) = self.short.measure(orientation, -1);
            if orientation == gtk::Orientation::Horizontal {
                (short, long.max(short), -1, -1)
            } else {
                (long_minimum.max(short_minimum), long.max(short), -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let fits = width >= natural_width(self.long.upcast_ref());
            self.long.set_child_visible(fits);
            self.short.set_child_visible(!fits);
            let shown = if fits { &self.long } else { &self.short };
            shown.allocate(width, height, baseline, None);
        }
    }
}

glib::wrapper! {
    /// A label that shows a shorter text when its own does not fit: its
    /// minimum width is the short text's.
    pub struct FittingLabel(ObjectSubclass<fitting::FittingLabel>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FittingLabel {
    pub fn new(long: &str, short: &str) -> Self {
        let label: Self = glib::Object::new();
        label.imp().long.set_label(long);
        label.imp().short.set_label(short);
        label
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
