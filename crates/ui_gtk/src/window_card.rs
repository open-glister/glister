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
//! smaller one ([`SizeBar`], its texts placed by [`SizeTexts`]), and the
//! Cancel and action buttons ([`buttons`]).

use std::{any::Any, cell::RefCell, rc::Rc};

use gtk::{glib, prelude::*, subclass::prelude::*};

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
        // A dialog to a screen reader, named by its action when it opens.
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .accessible_role(gtk::AccessibleRole::Dialog)
            .build();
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
    /// focus on `focus`, a widget of the content, and named as `action`,
    /// its button that says what the card does ("Export 12 Photos").
    /// `kept` lives until the card closes.
    pub fn open(
        &self,
        content: &gtk::Box,
        focus: &impl IsA<gtk::Widget>,
        action: &gtk::Button,
        kept: Rc<dyn Any>,
    ) {
        self.close();
        self.card
            .update_relation(&[gtk::accessible::Relation::LabelledBy(
                &[action.upcast_ref()],
            )]);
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
        self.card
            .reset_relation(gtk::AccessibleRelation::LabelledBy);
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

/// How far the bar's texts keep from its ends, and the smaller size from
/// the end of its part.
const TEXT_INSET: i32 = 10;

/// How far apart the two texts stay at least.
const TEXT_GAP: i32 = 12;

mod texts_imp {
    use std::cell::Cell;

    use gtk::{glib, prelude::*, subclass::prelude::*};

    use super::{TEXT_GAP, TEXT_INSET};

    /// Its children: the part's size, then the whole's.
    #[derive(Default)]
    pub struct SizeTexts {
        /// The part's share of the bar.
        pub(super) fraction: Cell<f64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SizeTexts {
        const NAME: &'static str = "GlisterSizeTexts";
        type Type = super::SizeTexts;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for SizeTexts {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for SizeTexts {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }

        /// Wide enough for the part's size beside a part too narrow to
        /// hold it, clear of the whole's.
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (Some(part), Some(whole)) = (self.obj().first_child(), self.obj().last_child())
            else {
                return (0, 0, -1, -1);
            };
            let (_, part, _, _) = part.measure(orientation, -1);
            let (_, whole, _, _) = whole.measure(orientation, -1);
            let size = if orientation == gtk::Orientation::Horizontal {
                2 * (part + TEXT_INSET) + TEXT_INSET + TEXT_GAP + whole + TEXT_INSET
            } else {
                part.max(whole)
            };
            (size, size, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let texts = self.obj();
            let (Some(part), Some(whole)) = (texts.first_child(), texts.last_child()) else {
                return;
            };
            let (_, part_width, _, _) = part.measure(gtk::Orientation::Horizontal, -1);
            let (_, whole_width, _, _) = whole.measure(gtk::Orientation::Horizontal, -1);
            // The part of the bar, as the progress bar draws it.
            let inside = (self.fraction.get() * f64::from(width)).round() as i32;
            let part_x = if part_width + 2 * TEXT_INSET <= inside {
                TEXT_INSET
            } else {
                inside + TEXT_INSET
            };
            let whole_x = width - TEXT_INSET - whole_width;
            // From the other end where text reads right to left, as the
            // bar fills.
            let place = |child: &gtk::Widget, x: i32, child_width: i32| {
                let x = if texts.direction() == gtk::TextDirection::Rtl {
                    width - x - child_width
                } else {
                    x
                };
                child.size_allocate(&gtk::Allocation::new(x, 0, child_width, height), baseline);
            };
            place(&part, part_x, part_width);
            place(&whole, whole_x, whole_width);
        }
    }
}

glib::wrapper! {
    /// The two texts of a [`SizeBar`], over it: the whole's size at its
    /// end; the part's size in the part, at its start, or just after the
    /// part when it is too narrow to hold it.
    pub struct SizeTexts(ObjectSubclass<texts_imp::SizeTexts>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// A bar that says a size and, inside it, a smaller one, expected: each
/// written in the bar, as a size alone. The smaller is written over its
/// share of the bar, at the left, or just after it when that share is too
/// narrow for it: the bar is always wide enough for that. That it is an
/// estimate, the bar's tooltip and its name for assistive technologies
/// say.
pub struct SizeBar {
    /// The bar with its two texts, for a card's content.
    pub widget: gtk::Overlay,
    bar: gtk::ProgressBar,
    texts: SizeTexts,
    part: gtk::Label,
}

impl SizeBar {
    /// A bar whose whole says `whole` ("Originals 12.0 MB").
    pub fn new(whole: &str) -> Self {
        let bar = gtk::ProgressBar::new();
        bar.add_css_class("size-bar");
        let part = gtk::Label::new(None);
        let whole = gtk::Label::new(Some(whole));
        let texts: SizeTexts = glib::Object::new();
        part.set_parent(&texts);
        whole.set_parent(&texts);
        let widget = gtk::Overlay::new();
        widget.set_child(Some(&bar));
        widget.add_overlay(&texts);
        // The card is at least as wide as its texts ask.
        widget.set_measure_overlay(&texts, true);
        Self {
            widget,
            bar,
            texts,
            part,
        }
    }

    /// Writes `size` ("3.0 MB") for the part inside, which takes
    /// `fraction` of the bar. `about` says both sizes in a sentence, and
    /// that the part's is an estimate: the bar's tooltip and its name.
    pub fn show_part(&self, size: &str, fraction: f64, about: &str) {
        let fraction = fraction.clamp(0.0, 1.0);
        self.bar.set_fraction(fraction);
        self.texts.imp().fraction.set(fraction);
        self.texts.queue_allocate();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A bar of 12.0 MB whose part says 3.0 MB over `fraction` of it, in
    /// a window `width` wide, or as narrow as the bar lets it be: the
    /// bounds of the part's text and of the whole's, and the end of the
    /// part.
    fn bar_shown(
        fraction: f64,
        width: Option<i32>,
    ) -> (gtk::graphene::Rect, gtk::graphene::Rect, f32) {
        crate::style::install();
        let bar = SizeBar::new("Originals 12.0 MB");
        bar.show_part("3.0 MB", fraction, "About 3.0 MB of 12.0 MB.");
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        holder.set_valign(gtk::Align::Start);
        holder.set_halign(if width.is_some() {
            gtk::Align::Fill
        } else {
            gtk::Align::Start
        });
        holder.append(&bar.widget);
        let window = gtk::Window::new();
        window.set_default_size(width.unwrap_or(1), 200);
        window.set_child(Some(&holder));
        window.present();
        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while bar.widget.width() == 0 {
            assert!(std::time::Instant::now() < deadline, "the bar never showed");
            context.iteration(false);
        }
        let bounds = |widget: &gtk::Widget| widget.compute_bounds(&bar.widget).expect("its place");
        let whole = bar.texts.last_child().expect("the whole's text");
        let placed = (
            bounds(bar.part.upcast_ref()),
            bounds(&whole),
            (fraction * f64::from(bar.widget.width())).round() as f32,
        );
        window.destroy();
        placed
    }

    #[gtk::test]
    fn the_parts_size_is_in_its_part_or_just_after_a_narrow_one() {
        let (inset, gap) = (TEXT_INSET as f32, TEXT_GAP as f32);
        // A part wide enough: its size is written in it, at its start.
        let (part, whole, inside) = bar_shown(0.5, Some(500));
        assert_eq!(part.x(), inset);
        assert!(
            part.x() + part.width() + inset <= inside,
            "{part:?} {inside}"
        );
        assert!(part.x() + part.width() + gap <= whole.x());
        assert_eq!(whole.x() + whole.width(), 500.0 - inset);

        // A narrow part: its size is written whole just after it.
        let (part, whole, inside) = bar_shown(0.05, Some(500));
        assert!(inside < part.width());
        assert_eq!(part.x(), inside + inset);
        assert!(part.x() + part.width() + gap <= whole.x());

        // In the narrowest bar, a part just too narrow for its size still
        // leaves it room before the whole's.
        let (part, whole, _) = bar_shown(0.0, None);
        let fraction = f64::from(part.width() + 2.0 * inset - 1.0)
            / f64::from(whole.x() + whole.width() + inset);
        let (part, whole, inside) = bar_shown(fraction, None);
        assert_eq!(part.x(), inside + inset, "just after the part");
        assert!(
            part.x() + part.width() + gap <= whole.x(),
            "{part:?} {whole:?}"
        );
    }
}
