// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Duplicates: the groups of copies of one picture
//! ([`LibrarySource::duplicates`]), one per row, their photos side by side
//! with their pixel size, file size, format and file name, and their
//! folder in a tooltip.
//!
//! In each group one photo is kept, the one the library suggests (the
//! most pixels, then the largest file, a capture date, the oldest import)
//! or the one the user chose; the others are marked "Remove", but for a
//! copy holding what the kept photo would not get (a title, an edited date):
//! that one says so and is left unmarked. The user can keep another, mark
//! or unmark a copy, or say the group is "Not duplicates"; the kept photo
//! and "Not duplicates" are stored, the marks only remembered while the
//! window is open.
//!
//! While the page shows, groups found meanwhile do not replace its list:
//! a note offers to show them. So [`DuplicatesPage::marked`] is exactly
//! what the user can see marked: the window moves those, and only those,
//! to the Trash.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gtk::{gio, glib, prelude::*};

use crate::{
    format,
    header_actions::HeaderItem,
    source::{DuplicateGroup, DuplicateItem, DuplicateRemoval, ItemId, LibrarySource},
};

/// The thumbnails' longer side, in logical pixels.
const THUMBNAIL: i32 = 180;

type Choice = Box<dyn Fn(Vec<ItemId>, Option<ItemId>)>;

pub struct DuplicatesPage {
    pub widget: gtk::Stack,
    /// "Move marked to Trash…", in the header.
    pub move_marked: gtk::Button,
    source: Rc<dyn LibrarySource>,
    /// One [`DuplicateGroup`] per row, as shown: the kept photo first.
    store: gio::ListStore,
    summary: gtk::Label,
    /// Says groups were found since the list was shown, with "Show".
    news: gtk::Box,
    news_label: gtk::Label,
    /// Those groups, until shown.
    pending: RefCell<Option<Vec<DuplicateGroup>>>,
    /// The copies the user marked to remove (`true`) or not, in place of
    /// what the page suggests.
    marks: RefCell<HashMap<ItemId, bool>>,
    /// Bumped by each choice of the user, so a read the choice may not
    /// have reached is not shown.
    choices: Cell<u64>,
    /// Choices not stored yet: until they are, no read is shown.
    storing: Cell<usize>,
    /// Called with a group and the photo kept in it, or with `None` when
    /// the user says the group is not duplicates.
    chosen: RefCell<Option<Choice>>,
}

impl DuplicatesPage {
    /// A page whose top `top_inset` pixels lie under the frosted header.
    pub fn new(source: Rc<dyn LibrarySource>, top_inset: i32) -> Rc<Self> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let summary = gtk::Label::new(None);
        summary.add_css_class("duplicates-summary");
        summary.set_xalign(0.0);
        let list = gtk::ListView::new(
            Some(gtk::NoSelection::new(Some(store.clone()))),
            None::<gtk::ListItemFactory>,
        );
        list.add_css_class("duplicates-list");
        list.update_property(&[gtk::accessible::Property::Label("Duplicates")]);
        let rows = gtk::ScrolledWindow::new();
        rows.set_hscrollbar_policy(gtk::PolicyType::Never);
        rows.set_vexpand(true);
        rows.set_child(Some(&list));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&rows);

        let none = gtk::Box::new(gtk::Orientation::Vertical, 6);
        none.add_css_class("empty-page");
        none.set_valign(gtk::Align::Center);
        let title = gtk::Label::new(Some("No duplicates"));
        title.add_css_class("empty-title");
        let hint = gtk::Label::new(Some(
            "Copies of a photo, resized or recompressed, show here once found.",
        ));
        hint.add_css_class("empty-hint");
        none.append(&title);
        none.append(&hint);

        let widget = gtk::Stack::new();
        widget.add_named(&content, Some("groups"));
        widget.add_named(&none, Some("none"));
        widget.set_visible_child_name("none");

        let move_marked = gtk::Button::with_label("Move marked to Trash…");
        move_marked.set_sensitive(false);
        let news_label = gtk::Label::new(None);
        let show_news = gtk::Button::with_label("Show");
        let news = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        news.add_css_class("duplicates-news");
        news.append(&news_label);
        news.append(&show_news);
        news.set_visible(false);
        let page = Rc::new(Self {
            widget,
            move_marked,
            source,
            store,
            summary,
            news,
            news_label,
            pending: RefCell::default(),
            marks: RefCell::default(),
            choices: Cell::new(0),
            storing: Cell::new(0),
            chosen: RefCell::default(),
        });
        list.set_factory(Some(&page.factory()));
        // The summary stays under the header, above the groups.
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        header.set_margin_top(top_inset);
        page.summary.set_hexpand(true);
        header.append(&page.summary);
        header.append(&page.news);
        content.prepend(&header);
        let weak = Rc::downgrade(&page);
        show_news.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade()
                && let Some(groups) = page.pending.take()
            {
                page.show(groups);
            }
        });
        page
    }

    /// The header's items while the page shows.
    pub fn header_items(&self) -> Vec<HeaderItem> {
        vec![HeaderItem::Button(self.move_marked.clone())]
    }

    /// `chosen` is called with a group and the photo the user keeps in it,
    /// or `None` when the user says it is not duplicates. The page shows
    /// the choice at once; [`Self::stored`] says once it is stored.
    pub fn connect_chosen(&self, chosen: impl Fn(Vec<ItemId>, Option<ItemId>) + 'static) {
        self.chosen.replace(Some(Box::new(chosen)));
    }

    /// A choice passed on to [`Self::connect_chosen`] was stored, or
    /// failed: the next read shows what the library holds.
    pub fn stored(&self) {
        self.storing.set(self.storing.get().saturating_sub(1));
    }

    /// The choices made so far: a read started before the next one is
    /// stale once it is made ([`Self::set_groups`]).
    pub fn choices(&self) -> u64 {
        self.choices.get()
    }

    /// Takes `groups`, read when [`Self::choices`] was `choices`, unless
    /// the user chose since or a choice is still being stored; whether it
    /// did. With `replace`, or when they hold the groups shown, they are
    /// shown; otherwise the list stays as the user sees it and a note
    /// offers them.
    pub fn set_groups(&self, groups: Vec<DuplicateGroup>, choices: u64, replace: bool) -> bool {
        if choices != self.choices.get() || self.storing.get() > 0 {
            return false;
        }
        let shown: Vec<Vec<ItemId>> = self.groups().iter().map(ids).collect();
        if replace || shown.is_empty() || groups.iter().map(ids).eq(shown.iter().cloned()) {
            self.show(groups);
            return true;
        }
        // New: kept by none of the groups shown.
        let found = groups
            .iter()
            .filter(|group| {
                let kept = group.items.first().map(|item| item.id);
                !shown.iter().any(|ids| ids.first().copied() == kept)
            })
            .count();
        self.news_label.set_label(&if found > 0 {
            format!("{} found", count(found, "more group", "more groups"))
        } else {
            "The groups changed".to_owned()
        });
        self.news.set_visible(true);
        self.pending.replace(Some(groups));
        true
    }

    /// How many groups the page shows.
    pub fn group_count(&self) -> usize {
        self.store.n_items() as usize
    }

    /// How many groups the library holds, as last read: those offered,
    /// else those shown.
    pub fn found_count(&self) -> usize {
        match &*self.pending.borrow() {
            Some(groups) => groups.len(),
            None => self.group_count(),
        }
    }

    /// What the page shows marked: in each group, the kept photo and the
    /// copies marked "Remove". Groups with none are left out.
    pub fn marked(&self) -> Vec<DuplicateRemoval> {
        self.groups()
            .into_iter()
            .filter_map(|group| {
                let (kept, copies) = group.items.split_first()?;
                let remove: Vec<ItemId> = copies
                    .iter()
                    .filter(|item| self.is_marked(item))
                    .map(|item| item.id)
                    .collect();
                (!remove.is_empty()).then_some(DuplicateRemoval {
                    keep: kept.id,
                    remove,
                })
            })
            .collect()
    }

    /// `moved` went to the Trash: out of their groups, and groups left
    /// with one photo go.
    pub fn moved(&self, moved: &HashSet<ItemId>) {
        let groups = self
            .groups()
            .into_iter()
            .map(|mut group| {
                group.items.retain(|item| !moved.contains(&item.id));
                group
            })
            .collect();
        self.show(groups);
    }

    /// Whether the copy `item` is marked to remove: as the user marked
    /// it, else unless it holds what the kept photo would not get.
    fn is_marked(&self, item: &DuplicateItem) -> bool {
        self.marks
            .borrow()
            .get(&item.id)
            .copied()
            .unwrap_or(item.unmerged.is_none())
    }

    /// The groups shown, in order.
    fn groups(&self) -> Vec<DuplicateGroup> {
        (0..self.store.n_items())
            .filter_map(|position| {
                self.store
                    .item(position)
                    .and_downcast::<glib::BoxedAnyObject>()
            })
            .map(|group| group.borrow::<DuplicateGroup>().clone())
            .collect()
    }

    fn show(&self, mut groups: Vec<DuplicateGroup>) {
        groups.retain(|group| group.items.len() > 1);
        self.pending.take();
        self.news.set_visible(false);
        let objects: Vec<glib::BoxedAnyObject> =
            groups.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.splice(0, self.store.n_items(), &objects);
        self.counts_changed();
    }

    /// The summary, the header's button and the empty page follow the
    /// marks.
    fn counts_changed(&self) {
        let marked: usize = self
            .marked()
            .iter()
            .map(|removal| removal.remove.len())
            .sum();
        let groups = self.group_count();
        self.summary.set_label(&format!(
            "{} · {} marked to remove",
            count(groups, "group of copies", "groups of copies"),
            count(marked, "copy", "copies"),
        ));
        self.move_marked.set_sensitive(marked > 0);
        self.widget
            .set_visible_child_name(if groups == 0 { "none" } else { "groups" });
    }

    /// The user chose: `keep` in the group `shown` holds, or `None`, not
    /// duplicates. Found by the object, not by its row: rows move as
    /// groups go.
    fn choose(&self, shown: &glib::BoxedAnyObject, keep: Option<ItemId>) {
        let Some(position) = self.store.find(shown) else {
            return;
        };
        let object = shown;
        let mut group = object.borrow::<DuplicateGroup>().clone();
        let ids: Vec<ItemId> = group.items.iter().map(|item| item.id).collect();
        match keep {
            Some(keep) => {
                let Some(index) = group.items.iter().position(|item| item.id == keep) else {
                    return;
                };
                if index == 0 {
                    return;
                }
                let kept = group.items.remove(index);
                group.items.insert(0, kept);
                self.marks.borrow_mut().remove(&keep);
                self.store
                    .splice(position, 1, &[glib::BoxedAnyObject::new(group)]);
            }
            None => self.store.remove(position),
        }
        self.choices.set(self.choices.get() + 1);
        self.storing.set(self.storing.get() + 1);
        self.counts_changed();
        if let Some(chosen) = &*self.chosen.borrow() {
            chosen(ids, keep);
        }
    }

    /// The user marked `item` to remove, or unmarked it.
    fn mark(&self, item: ItemId, remove: bool) {
        self.marks.borrow_mut().insert(item, remove);
        self.counts_changed();
    }

    fn factory(self: &Rc<Self>) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let row = gtk::Box::new(gtk::Orientation::Vertical, 6);
            row.add_css_class("duplicate-group");
            item.set_child(Some(&row));
            item.set_activatable(false);
            item.set_focusable(false);
        });
        let page = Rc::downgrade(self);
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (Some(page), Some(row), Some(group)) = (
                page.upgrade(),
                item.child().and_downcast::<gtk::Box>(),
                item.item().and_downcast::<glib::BoxedAnyObject>(),
            ) else {
                return;
            };
            page.fill(&row, &group);
        });
        factory.connect_unbind(|_, item| {
            // Scrolled away: its cards go, and their thumbnails' requests.
            if let Some(row) = item
                .downcast_ref::<gtk::ListItem>()
                .and_then(gtk::ListItem::child)
                .and_downcast::<gtk::Box>()
            {
                clear(&row);
            }
        });
        factory
    }

    /// Fills `row` with the group `shown` holds.
    fn fill(self: &Rc<Self>, row: &gtk::Box, shown: &glib::BoxedAnyObject) {
        clear(row);
        let group = shown.borrow::<DuplicateGroup>().clone();
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let title = gtk::Label::new(Some(&format!("{} copies", group.items.len())));
        title.add_css_class("heading");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        let dismiss = gtk::Button::with_label("Not duplicates");
        dismiss.set_tooltip_text(Some("These are different photos: never group them again"));
        let (page, object) = (Rc::downgrade(self), shown.downgrade());
        dismiss.connect_clicked(move |_| {
            if let (Some(page), Some(shown)) = (page.upgrade(), object.upgrade()) {
                page.choose(&shown, None);
            }
        });
        heading.append(&title);
        heading.append(&dismiss);
        row.append(&heading);

        let cards = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let mut first: Option<gtk::CheckButton> = None;
        for (index, item) in group.items.iter().enumerate() {
            let kept = index == 0;
            let (card, keep, remove) = self.card(item, kept, self.is_marked(item));
            match &first {
                Some(first) => keep.set_group(Some(first)),
                None => first = Some(keep.clone()),
            }
            let (page, object, id) = (Rc::downgrade(self), shown.downgrade(), item.id);
            keep.connect_toggled(move |keep| {
                if let (Some(page), Some(shown)) = (page.upgrade(), object.upgrade())
                    && keep.is_active()
                {
                    page.choose(&shown, Some(id));
                }
            });
            let page = Rc::downgrade(self);
            remove.connect_toggled(move |remove| {
                if let Some(page) = page.upgrade() {
                    page.mark(id, remove.is_active());
                }
            });
            cards.append(&card);
        }
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_vscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_propagate_natural_height(true);
        scroller.set_child(Some(&cards));
        row.append(&scroller);
    }

    /// The card of `item`, `kept` or not, marked to remove or not, with
    /// its "Keep" and "Remove" buttons.
    fn card(
        &self,
        item: &DuplicateItem,
        kept: bool,
        marked: bool,
    ) -> (gtk::Box, gtk::CheckButton, gtk::CheckButton) {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
        card.add_css_class("duplicate-card");
        if kept {
            card.add_css_class("kept");
        }
        if let Some(folder) = item.file.parent() {
            card.set_tooltip_text(Some(&folder.to_string_lossy()));
        }
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_can_shrink(true);
        picture.set_size_request(THUMBNAIL, THUMBNAIL);
        let thumbnail = self.source.thumbnail(item.id, THUMBNAIL as u32 * 2);
        let shown = picture.downgrade();
        let task = glib::spawn_future_local(async move {
            if let (Ok(texture), Some(picture)) = (thumbnail.await, shown.upgrade()) {
                picture.set_paintable(Some(&texture));
            }
        });
        // The request goes with the card.
        let task = RefCell::new(Some(task));
        picture.connect_destroy(move |_| {
            if let Some(task) = task.take() {
                task.abort();
            }
        });
        card.append(&picture);

        let name = gtk::Label::new(Some(
            &item
                .file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ));
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.set_max_width_chars(24);
        let mut facts = Vec::new();
        if let Some((width, height)) = item.pixel_size {
            facts.push(format::pixel_size(width, height));
        }
        facts.push(format::file_size(item.file_size));
        facts.push(item.format.clone());
        let facts = gtk::Label::new(Some(&facts.join(" · ")));
        let unmerged = gtk::Label::new(item.unmerged.as_deref());
        unmerged.add_css_class("duplicate-unmerged");
        unmerged.set_visible(!kept && item.unmerged.is_some());
        facts.add_css_class("card-subtitle");
        card.append(&name);
        card.append(&facts);
        card.append(&unmerged);

        let keep = gtk::CheckButton::with_label("Keep");
        keep.set_active(kept);
        keep.set_widget_name(&format!("keep-{}", item.id.0));
        let remove = gtk::CheckButton::with_label("Remove");
        remove.set_active(!kept && marked);
        remove.set_visible(!kept);
        remove.set_widget_name(&format!("remove-{}", item.id.0));
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        buttons.set_halign(gtk::Align::Center);
        buttons.append(&keep);
        buttons.append(&remove);
        card.append(&buttons);
        (card, keep, remove)
    }
}

/// The ids of `group`'s photos, in order.
fn ids(group: &DuplicateGroup) -> Vec<ItemId> {
    group.items.iter().map(|item| item.id).collect()
}

/// Empties `row`.
fn clear(row: &gtk::Box) {
    while let Some(child) = row.first_child() {
        row.remove(&child);
    }
}

/// "1 copy", "2 copies".
fn count(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}
