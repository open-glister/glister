// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A face crop in a circle. The crop is made off the GTK thread by the
//! [`PeopleSource`]; the avatar asks for it when given a face, keeps it
//! while the face stays the same, and drops the request when given
//! another face or destroyed.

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
    }
}

thread_local! {
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}

/// The crops shown may be out of date (a photo turned): the next
/// [`FaceAvatar::show`] asks for its crop again, even for the same face.
pub fn forget_all() {
    GENERATION.with(|generation| generation.set(generation.get() + 1));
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
        if imp.face.get() == face && imp.generation.replace(generation) == generation {
            return;
        }
        if let Some(task) = imp.task.take() {
            task.abort();
        }
        imp.face.set(face);
        imp.picture.set_paintable(None::<&gtk::gdk::Paintable>);
        let Some(face) = face else {
            return;
        };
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
