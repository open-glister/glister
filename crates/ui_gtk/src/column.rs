// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A column no wider than a set width, centred in the room it is given.
//!
//! A page of wrapped text in a scroller cannot centre itself: the scroller
//! measures its height for the whole width, then GTK measures its width
//! for that short height, which wrapped text answers with nearly the whole
//! width. Whatever its alignment, the page spans the window (#76). The
//! column breaks that loop: its own width is the room given, and its child
//! gets at most the set width, its height measured for that width.

use gtk::{glib, prelude::*, subclass::prelude::*};

mod imp {
    use std::cell::Cell;

    use super::*;

    #[derive(Default)]
    pub struct Column {
        /// The widest the child is laid out, in pixels.
        pub(super) width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Column {
        const NAME: &'static str = "GlisterColumn";
        type Type = super::Column;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Column {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl Column {
        /// The child's width in `room`: the set width, unless the room or
        /// the child's own minimum says otherwise.
        fn child_width(&self, child: &gtk::Widget, room: i32) -> i32 {
            let minimum = child.measure(gtk::Orientation::Horizontal, -1).0;
            room.min(self.width.get()).max(minimum)
        }
    }

    impl WidgetImpl for Column {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else {
                return (0, 0, -1, -1);
            };
            match orientation {
                gtk::Orientation::Horizontal => {
                    let (minimum, natural, _, _) = child.measure(orientation, -1);
                    (minimum, natural.min(self.width.get()).max(minimum), -1, -1)
                }
                _ => {
                    let width = if for_size < 0 {
                        -1
                    } else {
                        self.child_width(&child, for_size)
                    };
                    let (minimum, natural, _, _) = child.measure(orientation, width);
                    (minimum, natural, -1, -1)
                }
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some(child) = self.obj().first_child() else {
                return;
            };
            let child_width = self.child_width(&child, width);
            let x = ((width - child_width) / 2).max(0);
            child.size_allocate(&gtk::Allocation::new(x, 0, child_width, height), -1);
        }
    }
}

glib::wrapper! {
    pub struct Column(ObjectSubclass<imp::Column>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Column {
    /// A column holding `child`, laid out at most `width` pixels wide.
    pub fn new(child: &impl IsA<gtk::Widget>, width: i32) -> Self {
        let column: Self = glib::Object::new();
        column.imp().width.set(width);
        child.set_parent(&column);
        column
    }
}
