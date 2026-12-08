// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A face crop in a circle. The crop is made off the GTK thread by the
//! [`PeopleSource`]; the avatar asks for it when given a face, keeps it
//! while the face stays the same, and drops the request when given
//! another face or destroyed. When the crops may be out of date
//! ([`forget_all`]), it asks again by itself: at once if on screen, else
//! when it next is.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::{glib, prelude::*, subclass::prelude::*};

use crate::people_source::{FaceRef, PeopleSource};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FaceAvatar {
        pub(super) picture: gtk::Picture,
        pub(super) face: Cell<Option<FaceRef>>,
        /// The [`super::forget_all`] generation the crop was asked in.
        pub(super) generation: Cell<u64>,
        pub(super) task: RefCell<Option<glib::JoinHandle<()>>>,
        /// Who cuts the crops, once a face was shown.
        pub(super) source: RefCell<Option<Rc<dyn PeopleSource>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FaceAvatar {
        const NAME: &'static str = "GlisterFaceAvatar";
        type Type = super::FaceAvatar;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("faceavatar");
        }
    }

    impl ObjectImpl for FaceAvatar {
        fn constructed(&self) {
            self.parent_constructed();
            let avatar = self.obj();
            // The CSS rounds the corners; the picture is clipped to them.
            avatar.set_overflow(gtk::Overflow::Hidden);
            self.picture.set_content_fit(gtk::ContentFit::Cover);
            self.picture.set_can_shrink(true);
            self.picture.set_parent(&*avatar);
        }

        fn dispose(&self) {
            if let Some(task) = self.task.take() {
                task.abort();
            }
            self.picture.unparent();
        }
    }

    impl WidgetImpl for FaceAvatar {
        /// Its size request alone: the crop, larger for sharpness on
        /// scaled displays, must not widen it.
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.picture.allocate(width, height, baseline, None);
        }

        fn map(&self) {
            self.parent_map();
            // Forgotten while off screen.
            self.obj().show_again();
        }
    }
}

thread_local! {
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}

/// The crops shown may be out of date (a photo turned or edited): the
/// avatars on screen ask for theirs again now, the others when they next
/// are on screen or are given a face, even the same.
pub fn forget_all() {
    GENERATION.with(|generation| generation.set(generation.get() + 1));
    let mut widgets = gtk::Window::list_toplevels();
    while let Some(widget) = widgets.pop() {
        if !widget.is_mapped() {
            continue;
        }
        if let Some(avatar) = widget.downcast_ref::<FaceAvatar>() {
            avatar.show_again();
            continue;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            widgets.push(current);
        }
    }
}

glib::wrapper! {
    pub struct FaceAvatar(ObjectSubclass<imp::FaceAvatar>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FaceAvatar {
    /// An avatar `size` logical pixels wide.
    pub fn new(size: i32) -> Self {
        let avatar: Self = glib::Object::new();
        avatar.set_size_request(size, size);
        avatar.set_halign(gtk::Align::Center);
        avatar
    }

    /// Shows `face`, or nothing. Asks `source` for its crop only when the
    /// face changed, or since [`forget_all`].
    pub fn show(&self, source: &Rc<dyn PeopleSource>, face: Option<FaceRef>) {
        let imp = self.imp();
        let generation = GENERATION.with(Cell::get);
        let same_face = imp.face.get() == face;
        if same_face && imp.generation.get() == generation {
            return;
        }
        imp.generation.set(generation);
        if let Some(task) = imp.task.take() {
            task.abort();
        }
        imp.face.set(face);
        // The same face keeps its crop until the new one comes.
        if !same_face {
            imp.picture.set_paintable(None::<&gtk::gdk::Paintable>);
        }
        let Some(face) = face else {
            return;
        };
        imp.source.replace(Some(Rc::clone(source)));
        let crop = source.face_image(face);
        let weak = self.downgrade();
        imp.task.replace(Some(glib::spawn_future_local(async move {
            let texture = crop.await;
            if let Some(avatar) = weak.upgrade() {
                avatar.imp().picture.set_paintable(texture.as_ref());
                avatar.imp().task.take();
            }
        })));
    }

    /// Asks for the crop of the face shown again, if [`forget_all`] was
    /// called since it was asked for.
    fn show_again(&self) {
        let source = self.imp().source.borrow().clone();
        if let Some(source) = source {
            self.show(&source, self.imp().face.get());
        }
    }

    /// The face shown, if any.
    #[cfg(test)]
    pub fn face(&self) -> Option<FaceRef> {
        self.imp().face.get()
    }

    /// Whether the crop is shown.
    #[cfg(test)]
    pub fn has_crop(&self) -> bool {
        self.imp().picture.paintable().is_some()
    }
}
