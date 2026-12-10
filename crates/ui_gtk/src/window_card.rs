// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The frosted card in the middle of the window, which "Export…"
//! ([`crate::export_dialog`]) and "Shrink…" fill in turn: a pane of the
//! window's glass frame ([`crate::glass`]), as a window of its own could
//! not be frosted. It has no title: its action button says what it will
//! do. Esc, Cancel and a click beside the card close it; while it shows,
//! the rest of the window takes neither the keys nor the focus.
//!
//! Its parts are here too: the bar that says a size and, inside it, a
//! smaller one ([`SizeBar`]), and the Cancel and action buttons
//! ([`buttons`]).

use std::{any::Any, cell::RefCell, rc::Rc};

use gtk::{glib, prelude::*};

/// The radius of the card's corners, which its CSS rounds.
pub const CARD_RADIUS: f32 = 16.0;

/// The card, in the window: hidden until [`WindowCard::open`].
pub struct WindowCard {
    /// Covers the window under the card, and closes it when clicked: a
    /// clear pane of the window's glass frame.
    pub scrim: gtk::Box,
    /// The card itself, in the middle of the window: a frosted pane,
    /// rounded by [`CARD_RADIUS`].
    pub card: gtk::Box,
    /// What the card's content needs while it shows, dropped when it
    /// closes; `None` while it is closed.
    kept: RefCell<Option<Rc<dyn Any>>>,
    /// What had the focus when the card opened: it gets it back.
    return_focus: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
}

impl WindowCard {
    /// The card. Its two widgets are for the window's glass frame, the
    /// scrim under the card.
    pub fn new() -> Rc<Self> {
        let scrim = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        scrim.set_visible(false);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("window-card");
        card.add_css_class("small-dialog");
        card.set_halign(gtk::Align::Center);
        card.set_valign(gtk::Align::Center);
        card.set_visible(false);
        let window_card = Rc::new(Self {
            scrim,
            card,
            kept: RefCell::default(),
            return_focus: RefCell::default(),
        });
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(&window_card);
        click.connect_released(move |_, _, _, _| {
            if let Some(card) = weak.upgrade() {
                card.close();
            }
        });
        window_card.scrim.add_controller(click);
        window_card
    }

    /// The box a card's content goes in, for [`Self::open`].
    pub fn content() -> gtk::Box {
        gtk::Box::new(gtk::Orientation::Vertical, 18)
    }

    pub fn is_open(&self) -> bool {
        self.kept.borrow().is_some()
    }

    /// Shows `content` in the card, in place of what it showed, with the
    /// focus on `focus`, a widget of the content. `kept` lives until the
    /// card closes.
    pub fn open(&self, content: &gtk::Box, focus: &impl IsA<gtk::Widget>, kept: Rc<dyn Any>) {
        self.close();
        // In a window too short for the card, its content scrolls.
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .child(content)
            .build();
        self.card.append(&scroller);
        // GTK forgets a widget's size when its children change only while
        // it shows: hidden, the card would keep the size of what it showed
        // last.
        self.card.queue_resize();
        let focused = self.card.root().and_then(|root| root.focus());
        self.return_focus
            .replace(focused.map(|widget| widget.downgrade()));
        self.rest_can_focus(false);
        self.scrim.set_visible(true);
        self.card.set_visible(true);
        focus.grab_focus();
        self.kept.replace(Some(kept));
    }

    /// Closes the card, if it is open: whether it was. The focus returns
    /// where it was.
    pub fn close(&self) -> bool {
        if self.kept.take().is_none() {
            return false;
        }
        self.card.set_visible(false);
        self.scrim.set_visible(false);
        while let Some(child) = self.card.first_child() {
            self.card.remove(&child);
        }
        self.rest_can_focus(true);
        if let Some(widget) = self
            .return_focus
            .take()
            .and_then(|widget| widget.upgrade())
            .filter(WidgetExt::is_drawable)
        {
            widget.grab_focus();
        }
        true
    }

    /// Lets the rest of the window, the other children of the frame the
    /// card floats in, take the focus, or not: not while the card shows.
    fn rest_can_focus(&self, can_focus: bool) {
        let mut sibling = self.card.parent().and_then(|frame| frame.first_child());
        while let Some(widget) = sibling {
            sibling = widget.next_sibling();
            if widget != self.card && widget != self.scrim {
                widget.set_can_focus(can_focus);
            }
        }
    }
}

/// A bar that says a size and, inside it, a smaller one, expected: each
/// written in the bar, the smaller at the left, over its share of the
/// bar, as a size alone. That it is an estimate, the bar's tooltip and
/// its name for assistive technologies say.
pub struct SizeBar {
    /// The bar with its two texts, for a card's content.
    pub widget: gtk::Overlay,
    bar: gtk::ProgressBar,
    part: gtk::Label,
}

impl SizeBar {
    /// A bar whose whole says `whole` ("Originals 12.0 MB").
    pub fn new(whole: &str) -> Self {
        let bar = gtk::ProgressBar::new();
        bar.add_css_class("size-bar");
        let part = gtk::Label::new(None);
        part.set_margin_start(10);
        let whole = gtk::Label::new(Some(whole));
        whole.set_hexpand(true);
        whole.set_halign(gtk::Align::End);
        whole.set_margin_end(10);
        // The card is at least as wide as the two say, side by side.
        let texts = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        texts.append(&part);
        texts.append(&whole);
        let widget = gtk::Overlay::new();
        widget.set_child(Some(&bar));
        widget.add_overlay(&texts);
        widget.set_measure_overlay(&texts, true);
        Self { widget, bar, part }
    }

    /// Writes `size` ("3.0 MB") in the part inside, which takes
    /// `fraction` of the bar. `about` says both sizes in a sentence, and
    /// that the part's is an estimate: the bar's tooltip and its name.
    pub fn show_part(&self, size: &str, fraction: f64, about: &str) {
        self.bar.set_fraction(fraction.clamp(0.0, 1.0));
        self.part.set_label(size);
        self.widget.set_tooltip_text(Some(about));
        self.bar
            .update_property(&[gtk::accessible::Property::Label(about)]);
    }
}

/// A card's buttons, in their row: Cancel, then the one that acts, which
/// says `action`.
pub fn buttons(action: &str) -> (gtk::Box, gtk::Button, gtk::Button) {
    let cancel = gtk::Button::with_label("Cancel");
    let act = gtk::Button::with_label(action);
    act.add_css_class("suggested-action");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_homogeneous(true);
    row.add_css_class("dialog-buttons");
    row.append(&cancel);
    row.append(&act);
    (row, cancel, act)
}
