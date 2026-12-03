// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The faces in one photo: each face's box over the picture, to correct
//! it, and a drag across the picture to add a face the scan missed
//! (issue #57). The scanner then recognises the drawn face like the
//! others.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::{glib, graphene, prelude::*};

use crate::{
    name_chooser::{self, Choice},
    people_pages::PeopleContext,
    people_source::{FaceBox, FaceInfo, PeopleChange, PersonId},
    source::ItemId,
};

/// The picture's longer edge, in logical pixels.
const PICTURE_EDGE: u32 = 1600;

/// Between a face's box and its name, in logical pixels.
const TAG_GAP: f32 = 4.0;

/// A drawn box smaller than this, in logical pixels, is a slip.
const SMALLEST_BOX: f64 = 16.0;

/// A correction in a face's menu.
type FaceAction = Box<dyn Fn(&Rc<PhotoFaces>, &gtk::Button)>;

/// A face over the photo: its box, and its name.
struct FaceShown {
    face: FaceInfo,
    frame: gtk::Button,
    tag: gtk::Label,
}

struct PhotoFaces {
    context: Rc<PeopleContext>,
    item: ItemId,
    overlay: gtk::Overlay,
    boxes: gtk::Fixed,
    drawing: gtk::DrawingArea,
    /// Width over height, once the picture arrived.
    aspect: Cell<Option<f32>>,
    faces: RefCell<Vec<FaceShown>>,
    /// The box being drawn: start and current corner.
    drag: Cell<Option<(f64, f64, f64, f64)>>,
}

/// The rectangle a picture of `aspect` takes when fitted, centred, in a
/// `width` by `height` area.
fn fitted(width: f32, height: f32, aspect: f32) -> graphene::Rect {
    if width / height > aspect {
        let shown = height * aspect;
        graphene::Rect::new((width - shown) / 2.0, 0.0, shown, height)
    } else {
        let shown = width / aspect;
        graphene::Rect::new(0.0, (height - shown) / 2.0, width, shown)
    }
}

/// The box from (`x0`, `y0`) to (`x1`, `y1`) in the area, as fractions of
/// `picture`, cut to it.
fn face_box(picture: &graphene::Rect, (x0, y0, x1, y1): (f64, f64, f64, f64)) -> FaceBox {
    let fraction =
        |value: f64, start: f32, size: f32| ((value as f32 - start) / size).clamp(0.0, 1.0);
    let (left, right) = (
        fraction(x0.min(x1), picture.x(), picture.width()),
        fraction(x0.max(x1), picture.x(), picture.width()),
    );
    let (top, bottom) = (
        fraction(y0.min(y1), picture.y(), picture.height()),
        fraction(y0.max(y1), picture.y(), picture.height()),
    );
    FaceBox {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// Opens the faces of the photo `item` in a window over `parent`.
pub fn open(context: &Rc<PeopleContext>, parent: Option<&gtk::Window>, item: ItemId) {
    glister_profiler::profile!("people: photo faces opened");
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_can_shrink(true);
    let drawing = gtk::DrawingArea::new();
    drawing.set_can_target(false);
    let boxes = gtk::Fixed::new();
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&picture));
    overlay.add_overlay(&drawing);
    overlay.add_overlay(&boxes);
    overlay.set_vexpand(true);
    overlay.add_css_class("photo-faces");

    let hint = gtk::Label::new(Some(
        "Click a face to correct it. Drag across a face Glister missed to add it.",
    ));
    hint.add_css_class("card-subtitle");
    hint.set_wrap(true);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.add_css_class("photo-faces-page");
    content.append(&overlay);
    content.append(&hint);

    let window = gtk::Window::builder()
        .title("Faces in this photo")
        .modal(true)
        .destroy_with_parent(true)
        .default_width(1000)
        .default_height(760)
        .child(&content)
        .build();
    window.set_transient_for(parent);
    let escape = gtk::ShortcutController::new();
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::NamedAction::new("window.close")),
    ));
    window.add_controller(escape);

    let dialog = Rc::new(PhotoFaces {
        context: Rc::clone(context),
        item,
        overlay: overlay.clone(),
        boxes,
        drawing: drawing.clone(),
        aspect: Cell::new(None),
        faces: RefCell::default(),
        drag: Cell::new(None),
    });

    let weak = Rc::downgrade(&dialog);
    drawing.set_draw_func(move |_, cairo, _, _| {
        if let Some((x0, y0, x1, y1)) = weak.upgrade().and_then(|dialog| dialog.drag.get()) {
            // Over the photo: white on a dark edge reads on any picture.
            cairo.rectangle(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
            cairo.set_source_rgba(0.0, 0.0, 0.0, 0.6);
            cairo.set_line_width(4.0);
            let _ = cairo.stroke_preserve();
            cairo.set_source_rgba(1.0, 1.0, 1.0, 0.95);
            cairo.set_line_width(2.0);
            let _ = cairo.stroke();
        }
    });
    let weak = Rc::downgrade(&dialog);
    drawing.connect_resize(move |_, _, _| {
        if let Some(dialog) = weak.upgrade() {
            dialog.place();
        }
    });

    let drag = gtk::GestureDrag::new();
    let weak = Rc::downgrade(&dialog);
    drag.connect_drag_begin(move |gesture, x, y| match weak.upgrade() {
        Some(dialog) if dialog.aspect.get().is_some() => dialog.drag.set(Some((x, y, x, y))),
        _ => {
            gesture.set_state(gtk::EventSequenceState::Denied);
        }
    });
    let weak = Rc::downgrade(&dialog);
    drag.connect_drag_update(move |_, dx, dy| {
        if let Some(dialog) = weak.upgrade()
            && let Some((x0, y0, _, _)) = dialog.drag.get()
        {
            dialog.drag.set(Some((x0, y0, x0 + dx, y0 + dy)));
            dialog.drawing.queue_draw();
        }
    });
    let weak = Rc::downgrade(&dialog);
    drag.connect_drag_end(move |_, _, _| {
        if let Some(dialog) = weak.upgrade() {
            dialog.drawn();
        }
    });
    overlay.add_controller(drag);

    let scale = window.scale_factor().max(1) as u32;
    let loading = context.source.picture(item, PICTURE_EDGE * scale);
    let weak = Rc::downgrade(&dialog);
    glib::spawn_future_local(async move {
        let texture = loading.await;
        let Some(dialog) = weak.upgrade() else {
            return;
        };
        match texture {
            Some(texture) => {
                dialog.aspect.set(Some(
                    texture.width() as f32 / texture.height().max(1) as f32,
                ));
                picture.set_paintable(Some(&texture));
                dialog.place();
            }
            None => dialog
                .context
                .notifications
                .show("This photo cannot be read."),
        }
    });
    dialog.reload();
    // The window owns the dialog's state; destroying it frees the state.
    let owned = RefCell::new(Some(dialog));
    window.connect_destroy(move |_| {
        owned.take();
    });
    window.present();
}

impl PhotoFaces {
    /// Where the picture is in the overlay.
    fn picture_rect(&self) -> Option<graphene::Rect> {
        let (width, height) = (self.overlay.width() as f32, self.overlay.height() as f32);
        (width > 0.0 && height > 0.0)
            .then_some(())
            .and(self.aspect.get())
            .map(|aspect| fitted(width, height, aspect))
    }

    /// Reads the photo's faces again.
    fn reload(self: &Rc<Self>) {
        let reading = self.context.source.item_faces(self.item);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let faces = reading.await;
            let Some(dialog) = weak.upgrade() else {
                return;
            };
            match faces {
                Ok(faces) => dialog.show(faces),
                Err(error) => dialog.context.notifications.show(&error),
            }
        });
    }

    fn show(self: &Rc<Self>, faces: Vec<FaceInfo>) {
        for shown in self.faces.take() {
            self.boxes.remove(&shown.frame);
            self.boxes.remove(&shown.tag);
        }
        let mut shown = Vec::with_capacity(faces.len());
        for face in faces {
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
            frame.set_tooltip_text(Some(name.as_deref().unwrap_or("Unnamed")));
            let weak = Rc::downgrade(self);
            frame.connect_clicked(move |button| {
                if let Some(dialog) = weak.upgrade() {
                    dialog.face_menu(face, button);
                }
            });
            // The name, under the box: never cut to the box's width.
            let tag = gtk::Label::new(name.as_deref());
            tag.add_css_class("face-box-name");
            tag.set_can_target(false);
            self.boxes.put(&frame, 0.0, 0.0);
            self.boxes.put(&tag, 0.0, 0.0);
            shown.push(FaceShown { face, frame, tag });
        }
        self.faces.replace(shown);
        self.place();
    }

    /// Puts each face's box over its face, and its name under it.
    fn place(&self) {
        let picture = self.picture_rect();
        for shown in self.faces.borrow().iter() {
            let Some(picture) = picture else {
                shown.frame.set_visible(false);
                shown.tag.set_visible(false);
                continue;
            };
            let bounds = shown.face.face.bounds;
            let left = picture.x() + bounds.x * picture.width();
            let top = picture.y() + bounds.y * picture.height();
            let width = (bounds.width * picture.width()).max(1.0);
            let height = (bounds.height * picture.height()).max(1.0);
            shown.frame.set_size_request(width as i32, height as i32);
            self.boxes
                .move_(&shown.frame, f64::from(left), f64::from(top));
            shown.frame.set_visible(true);
            // Shown first: a hidden widget measures nothing.
            shown.tag.set_visible(!shown.tag.label().is_empty());
            let (_, tag_width, _, _) = shown.tag.measure(gtk::Orientation::Horizontal, -1);
            self.boxes.move_(
                &shown.tag,
                f64::from(left + width / 2.0) - f64::from(tag_width) / 2.0,
                f64::from(top + height + TAG_GAP),
            );
        }
    }

    /// The drag ended: adds the face drawn, unless it was a slip.
    fn drawn(self: &Rc<Self>) {
        let corners = self.drag.take();
        self.drawing.queue_draw();
        let (Some((x0, y0, x1, y1)), Some(picture)) = (corners, self.picture_rect()) else {
            return;
        };
        if (x1 - x0).abs() < SMALLEST_BOX || (y1 - y0).abs() < SMALLEST_BOX {
            return;
        }
        let bounds = face_box(&picture, (x0, y0, x1, y1));
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return;
        }
        let weak = Rc::downgrade(self);
        self.context.change(
            PeopleChange::Draw {
                item: self.item,
                bounds,
            },
            "Face added. Glister recognises it shortly.".to_owned(),
            move |_| {
                if let Some(dialog) = weak.upgrade() {
                    dialog.reload();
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
                if let Some(dialog) = weak.upgrade() {
                    act(&dialog, &anchor);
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
                        Box::new(move |dialog, _| dialog.assign(face, Choice::Person(person))),
                    );
                }
                let not_name = name.clone();
                item(
                    &format!("Not {name}"),
                    Box::new(move |dialog, _| {
                        dialog.correct(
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
                    Box::new(move |dialog, anchor| dialog.choose(face, anchor, Some(person))),
                );
            }
            None if !face.ignored => {
                item(
                    "Name…",
                    Box::new(move |dialog, anchor| dialog.choose(face, anchor, None)),
                );
            }
            None => {}
        }
        if face.ignored {
            item(
                "Restore",
                Box::new(move |dialog, _| {
                    dialog.correct(
                        PeopleChange::Restore(vec![id]),
                        "The face is back in the groups.".to_owned(),
                    );
                }),
            );
        } else {
            item(
                "Ignore",
                Box::new(move |dialog, _| {
                    dialog.correct(PeopleChange::Ignore(vec![id]), "Face ignored.".to_owned());
                }),
            );
        }
        item(
            "Not a face",
            Box::new(move |dialog, _| {
                dialog.correct(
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
        name_chooser::choose(anchor, people, true, move |choice: Choice| {
            if let Some(dialog) = weak.upgrade() {
                dialog.assign(face, choice);
            }
        });
    }

    fn assign(self: &Rc<Self>, face: FaceInfo, choice: Choice) {
        let (change, done) = match choice {
            Choice::Person(person) => (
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
            if let Some(dialog) = weak.upgrade() {
                dialog.reload();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawn_box_is_a_fraction_of_the_fitted_picture() {
        // A 2:1 picture in a square area: bands above and below.
        let picture = fitted(400.0, 400.0, 2.0);
        assert_eq!(
            (picture.x(), picture.y(), picture.width(), picture.height()),
            (0.0, 100.0, 400.0, 200.0)
        );
        // Drawn right to left, and past the picture's bottom edge.
        let drawn = face_box(&picture, (300.0, 150.0, 100.0, 390.0));
        assert_eq!(
            drawn,
            FaceBox {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.75
            }
        );
    }
}
