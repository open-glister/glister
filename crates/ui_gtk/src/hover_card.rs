// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The card that appears over a thumbnail after the pointer rests on it:
//! the item's facts ([`ItemFacts`]) in a frosted popover whose arrow points
//! at the thumbnail.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::{gdk, glib, prelude::*};

use crate::{
    glass::GlassPopover,
    item_facts::ItemFacts,
    source::{ItemDetails, ItemId, LibrarySource, PlaceMap, TimelineItem},
};

/// How long the pointer rests on a thumbnail before its card appears.
const HOVER_DELAY: Duration = Duration::from_millis(350);

/// The card's width, as in the mockup.
const CARD_WIDTH: i32 = 270;

/// The radius of the card's corners: its contents' `border-radius` in
/// style.css.
const CARD_RADIUS: f32 = 14.0;

pub struct HoverCard {
    popover: GlassPopover,
    facts: ItemFacts,
    /// The item whose card is shown or about to be.
    pending: Cell<Option<ItemId>>,
    request: RefCell<Option<glib::JoinHandle<()>>>,
}

impl HoverCard {
    /// A card that points at thumbnails of `parent`.
    pub fn new(parent: &impl IsA<gtk::Widget>) -> Rc<Self> {
        let facts = ItemFacts::new();
        facts.widget.add_css_class("hover-card");
        facts.widget.set_size_request(CARD_WIDTH, -1);

        let popover = GlassPopover::new(CARD_RADIUS);
        popover.add_css_class("hover-card-popover");
        popover.set_child(Some(&facts.widget));
        popover.set_autohide(false);
        popover.set_has_arrow(true);
        popover.set_position(gtk::PositionType::Bottom);
        popover.set_can_focus(false);
        popover.set_can_target(false);
        popover.set_parent(parent);

        Rc::new(Self {
            popover,
            facts,
            pending: Cell::new(None),
            request: RefCell::new(None),
        })
    }

    /// Show the card of `item`, whose picture is at `target` in the
    /// parent, once the pointer has rested on it for the hover delay.
    pub fn schedule(
        self: &Rc<Self>,
        source: Rc<dyn LibrarySource>,
        item: TimelineItem,
        target: gdk::Rectangle,
    ) {
        self.dismiss();
        self.pending.set(Some(item.id));
        let started = Instant::now();
        // Asked for as the wait starts, and read meanwhile: the card
        // shows at its delay, not a library read later.
        let details = source.details(item.id);
        let card = Rc::downgrade(self);
        let request = glib::spawn_future_local(async move {
            glib::timeout_future(HOVER_DELAY).await;
            let details = details.await;
            if let (Some(card), Some(details)) = (card.upgrade(), details)
                && card.pending.get() == Some(item.id)
            {
                card.show(&item, &details, target);
                glister_profiler::profile!(
                    "hover card: shown {:.1}ms after the pointer came to rest",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
        });
        self.request.replace(Some(request));
    }

    /// How much of the world the map of a picture's place shows.
    pub fn set_place_map(&self, shown: PlaceMap) {
        self.facts.set_place_map(shown);
    }

    /// The item whose card is shown or about to be.
    pub fn item(&self) -> Option<ItemId> {
        self.pending.get()
    }

    /// Hide the card, and forget any card about to appear.
    pub fn dismiss(&self) {
        self.pending.set(None);
        if let Some(request) = self.request.take() {
            request.abort();
        }
        if self.popover.is_visible() {
            self.popover.popdown();
        }
    }

    /// Place the popover; the parent calls this from its size allocation,
    /// as GTK requires of a popover's parent.
    pub fn present(&self) {
        if self.popover.is_visible() {
            self.popover.present();
        }
    }

    pub fn unparent(&self) {
        self.dismiss();
        self.popover.unparent();
    }

    fn show(&self, item: &TimelineItem, details: &ItemDetails, target: gdk::Rectangle) {
        self.facts.show(item, details);
        if let Some(root) = self.popover.parent().and_then(|parent| parent.root()) {
            self.popover.set_backdrop(&root);
        }
        self.popover.set_pointing_to(Some(&target));
        self.popover.popup();
    }
}
