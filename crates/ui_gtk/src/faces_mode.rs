// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The viewer's faces mode: each face's box and name over the picture, a
//! menu on each box to correct it, and a drag across the picture to add a
//! face the scan missed (issue #57). The scanner then recognises the
//! drawn face like the others.

use std::{cell::Cell, rc::Rc};

use gtk::{glib, prelude::*};

use crate::{
    name_chooser::{self, Choice},
    people_pages::PeopleContext,
    people_source::{FaceBox, FaceInfo, PeopleChange, PersonId},
    picture_view::{Mark, PictureView},
    source::ItemId,
};

/// A correction in a face's menu.
type FaceAction = Box<dyn Fn(&Rc<FacesMode>, &gtk::Button)>;

pub struct FacesMode {
    context: Rc<PeopleContext>,
    view: PictureView,
    /// The photo whose faces are shown, if any.
    item: Cell<Option<ItemId>>,
    /// Bumped by each read, so that an older read arriving late is
    /// dropped.
    reads: Cell<u64>,
}

impl FacesMode {
    pub fn new(context: &Rc<PeopleContext>, view: &PictureView) -> Rc<Self> {
        Rc::new(Self {
            context: Rc::clone(context),
            view: view.clone(),
            item: Cell::new(None),
            reads: Cell::new(0),
        })
    }

    /// Shows the faces of the photo `item`; drags draw new ones.
    pub fn show(self: &Rc<Self>, item: ItemId) {
        glister_profiler::profile!("people: photo faces shown");
        self.item.set(Some(item));
        self.view.set_marks(Vec::new());
        self.view.set_drawing(true);
        self.reload();
    }

    /// Leaves the picture bare.
    pub fn hide(&self) {
        self.item.set(None);
        self.reads.set(self.reads.get() + 1);
        self.view.set_marks(Vec::new());
        self.view.set_drawing(false);
    }

    /// Reads the photo's faces again.
    fn reload(self: &Rc<Self>) {
        let Some(item) = self.item.get() else {
            return;
        };
        let read = self.reads.get() + 1;
        self.reads.set(read);
        let reading = self.context.source.item_faces(item);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let faces = reading.await;
            let Some(mode) = weak.upgrade().filter(|mode| mode.reads.get() == read) else {
                return;
            };
            match faces {
                Ok(faces) => mode.mark(faces),
                Err(error) => mode.context.notifications.show(&error),
            }
        });
    }

    fn mark(self: &Rc<Self>, faces: Vec<FaceInfo>) {
        let marks = faces
            .into_iter()
            .map(|face| {
                let name = match face.person {
                    Some((person, _)) => Some(self.context.name_of(person)),
                    None if face.ignored => Some("Ignored".to_owned()),
                    None => None,
                };
                let frame = gtk::Button::new();
                frame.add_css_class("face-box");
                if face.ignored {
                    frame.add_css_class("ignored");
                }
                crate::header::set_icon_label(&frame, name.as_deref().unwrap_or("Unnamed"));
                let weak = Rc::downgrade(self);
                frame.connect_clicked(move |button| {
                    if let Some(mode) = weak.upgrade() {
                        mode.face_menu(face, button);
                    }
                });
                // The name, under the box: never cut to the box's width.
                let tag = gtk::Label::new(name.as_deref());
                tag.add_css_class("face-box-name");
                tag.set_can_target(false);
                tag.set_visible(name.is_some());
                Mark {
                    bounds: face.face.bounds,
                    frame: frame.upcast(),
                    tag: tag.upcast(),
                }
            })
            .collect();
        self.view.set_marks(marks);
    }

    /// Adds the face drawn at `bounds`.
    pub fn drawn(self: &Rc<Self>, bounds: FaceBox) {
        let Some(item) = self.item.get() else {
            return;
        };
        let weak = Rc::downgrade(self);
        self.context.change(
            PeopleChange::Draw { item, bounds },
            "Face added. Glister recognises it shortly.".to_owned(),
            move |_| {
                if let Some(mode) = weak.upgrade() {
                    mode.reload();
                }
            },
        );
    }

    /// The corrections for `face`, in a popover on its box.
    fn face_menu(self: &Rc<Self>, face: FaceInfo, anchor: &gtk::Button) {
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let popover = gtk::Popover::new();
        popover.set_child(Some(&menu));
        popover.set_parent(anchor);
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        let id = face.face.id;
        let item = |label: &str, act: FaceAction| {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            if let Some(child) = button.child().and_downcast::<gtk::Label>() {
                child.set_xalign(0.0);
            }
            let weak = Rc::downgrade(self);
            let popover = popover.clone();
            let anchor = anchor.clone();
            button.connect_clicked(move |_| {
                popover.popdown();
                if let Some(mode) = weak.upgrade() {
                    act(&mode, &anchor);
                }
            });
            menu.append(&button);
        };
        match face.person {
            Some((person, confirmed)) => {
                let name = self.context.name_of(person);
                if !confirmed {
                    item(
                        &format!("Yes, this is {name}"),
                        Box::new(move |mode, _| mode.assign(face, Choice::Existing(person))),
                    );
                }
                let not_name = name.clone();
                item(
                    &format!("Not {name}"),
                    Box::new(move |mode, _| {
                        mode.correct(
                            PeopleChange::Reject {
                                faces: vec![id],
                                person,
                            },
                            format!("This face is not {not_name}."),
                        );
                    }),
                );
                item(
                    "Someone else…",
                    Box::new(move |mode, anchor| mode.choose(face, anchor, Some(person))),
                );
                let main = self
                    .context
                    .overview
                    .borrow()
                    .person(person)
                    .is_some_and(|p| p.cover_chosen && p.cover.is_some_and(|cover| cover.id == id));
                if main {
                    item(
                        "Use automatic main face",
                        Box::new(move |mode, _| {
                            mode.correct(
                                PeopleChange::MainFace { person, face: None },
                                format!("{name}'s main face is chosen automatically again."),
                            );
                        }),
                    );
                } else {
                    item(
                        "Use as main face",
                        Box::new(move |mode, _| {
                            mode.correct(
                                PeopleChange::MainFace {
                                    person,
                                    face: Some(id),
                                },
                                format!("This face now stands for {name}."),
                            );
                        }),
                    );
                }
            }
            None if !face.ignored => {
                item(
                    "Name…",
                    Box::new(move |mode, anchor| mode.choose(face, anchor, None)),
                );
            }
            None => {}
        }
        if face.ignored {
            item(
                "Restore",
                Box::new(move |mode, _| {
                    mode.correct(
                        PeopleChange::Restore(vec![id]),
                        "The face is back in the groups.".to_owned(),
                    );
                }),
            );
        } else {
            item(
                "Ignore",
                Box::new(move |mode, _| {
                    mode.correct(PeopleChange::Ignore(vec![id]), "Face ignored.".to_owned());
                }),
            );
        }
        item(
            "Not a face",
            Box::new(move |mode, _| {
                mode.correct(
                    PeopleChange::NotAFace(vec![id]),
                    "Marked as not a face.".to_owned(),
                );
            }),
        );
        popover.popup();
    }

    /// Who is `face`? Anyone but `except`, or someone new.
    fn choose(self: &Rc<Self>, face: FaceInfo, anchor: &gtk::Button, except: Option<PersonId>) {
        let weak = Rc::downgrade(self);
        let people = self.context.people_but(except);
        name_chooser::choose_person(anchor, people, true, move |choice: Choice<PersonId>| {
            if let Some(mode) = weak.upgrade() {
                mode.assign(face, choice);
            }
        });
    }

    fn assign(self: &Rc<Self>, face: FaceInfo, choice: Choice<PersonId>) {
        let (change, done) = match choice {
            Choice::Existing(person) => (
                PeopleChange::Assign {
                    faces: vec![face.face.id],
                    person,
                },
                format!("This face is {}.", self.context.name_of(person)),
            ),
            Choice::New(name) => (
                PeopleChange::Name {
                    faces: vec![face.face.id],
                    name: name.clone(),
                },
                format!("Named {name}."),
            ),
        };
        self.correct(change, done);
    }

    fn correct(self: &Rc<Self>, change: PeopleChange, done: String) {
        let weak = Rc::downgrade(self);
        self.context.change(change, done, move |_| {
            if let Some(mode) = weak.upgrade() {
                mode.reload();
            }
        });
    }
}
