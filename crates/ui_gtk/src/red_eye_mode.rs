// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The viewer's red-eye mode (`docs/editing.html`, mockup D), from the
//! Edit card: as in Shotwell, a circle follows the pointer, and a click
//! fixes the eye under it, at once. Each eye fixed is marked by a dashed
//! circle; a click on a mark takes it back. Size, or the scroll wheel
//! over the photo, sets the circle's; Clear
//! takes back every fix of the photo, Shotwell's too. Apply and Enter
//! store the fixes as one step to undo; Cancel and Esc leave the photo as
//! it was.
//!
//! The fixes are kept in the photo's stored pixels, as the library keeps
//! them: an undo under the mode, changing the crop, moves their marks
//! with the photo.

use std::{cell::RefCell, rc::Rc};

use gtk::{gdk, glib, graphene, prelude::*};

use crate::{
    crop_mode::{Closed, fit_picture, picture_rect},
    header::HEADER_HEIGHT,
    notifications::Notifications,
    picture_view::PictureView,
    source::{ItemId, LocalFuture, PhotoEditor, ShownEye, StoredEye},
};

/// The circle's diameter, in pixels of the screen: its range, and the
/// size it starts at.
const SIZES: (f64, f64) = (8.0, 80.0);
const SIZE: f64 = 44.0;
/// How much one notch of the scroll wheel changes the diameter, in
/// pixels of the screen.
const SIZE_STEP: f64 = 4.0;

#[derive(Default)]
struct State {
    /// The photo fixed.
    item: Option<ItemId>,
    editor: Option<Rc<dyn PhotoEditor>>,
    opening: Option<glib::JoinHandle<()>>,
    rendering: Option<glib::JoinHandle<()>>,
    /// The fixes as the library holds them, which Cancel keeps.
    initial: Vec<StoredEye>,
    /// The fixes shown.
    eyes: Vec<StoredEye>,
    /// The newest picture rendered with the fixes shown.
    picture: Option<gdk::Texture>,
    /// Where the pointer is over the area.
    pointer: Option<(f64, f64)>,
}

type Apply = Box<dyn Fn(ItemId, Vec<StoredEye>)>;
type ClosedCallback = Box<dyn Fn(ItemId, Closed)>;

pub struct RedEyeMode {
    /// The circles over the picture, to lay over the viewer below its
    /// header, unfrosted.
    pub area: gtk::DrawingArea,
    /// The bar of controls, to lay over the viewer frosted.
    pub bar: gtk::Box,
    picture: PictureView,
    notifications: Notifications,
    size: gtk::Scale,
    size_value: gtk::Label,
    clear: gtk::Button,
    apply: gtk::Button,
    state: RefCell<State>,
    applied: RefCell<Option<Apply>>,
    closed: RefCell<Option<ClosedCallback>>,
}

impl RedEyeMode {
    /// A red-eye mode that shows its photo in `picture`.
    pub fn new(picture: &PictureView, notifications: &Notifications) -> Rc<Self> {
        let hint = gtk::Label::new(Some("Click each red eye."));
        hint.add_css_class("dim-label");
        let size_label = gtk::Label::new(Some("Size"));
        let size = gtk::Scale::with_range(gtk::Orientation::Horizontal, SIZES.0, SIZES.1, 1.0);
        size.set_draw_value(false);
        size.set_digits(0);
        size.set_round_digits(0);
        size.set_value(SIZE);
        size.set_size_request(160, -1);
        size.update_relation(&[gtk::accessible::Relation::LabelledBy(&[
            size_label.upcast_ref()
        ])]);
        let size_value = gtk::Label::new(Some(&format!("{SIZE}")));
        size_value.set_width_chars(3);
        size_value.set_xalign(1.0);
        size_value.add_css_class("numeric");
        size_value.add_css_class("dim-label");

        let clear = gtk::Button::with_label("Clear");
        clear.set_tooltip_text(Some("Take back every red-eye fix of this photo"));
        let cancel = gtk::Button::with_label("Cancel");
        cancel.set_tooltip_text(Some("Leave the photo as it was (Esc)"));
        let apply = gtk::Button::with_label("Apply");
        apply.add_css_class("suggested-action");
        apply.set_tooltip_text(Some("Keep the fixes (Enter)"));
        for button in [&clear, &cancel, &apply] {
            button.set_focus_on_click(false);
        }

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        bar.add_css_class("mode-bar");
        for widget in [
            hint.upcast_ref::<gtk::Widget>(),
            size_label.upcast_ref(),
            size.upcast_ref(),
            size_value.upcast_ref(),
        ] {
            bar.append(widget);
        }
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        bar.append(&spacer);
        for button in [&clear, &cancel, &apply] {
            bar.append(button);
        }
        bar.set_halign(gtk::Align::Center);
        bar.set_valign(gtk::Align::End);
        bar.set_margin_bottom(24);
        bar.set_margin_start(12);
        bar.set_margin_end(12);
        bar.set_visible(false);

        let area = gtk::DrawingArea::new();
        area.set_margin_top(HEADER_HEIGHT);
        area.set_visible(false);
        area.update_property(&[gtk::accessible::Property::Label("Red eyes")]);
        // Holds the keyboard's focus, so that Enter applies.
        area.set_focusable(true);
        area.set_cursor_from_name(Some("crosshair"));

        let mode = Rc::new(Self {
            area,
            bar,
            picture: picture.clone(),
            notifications: notifications.clone(),
            size,
            size_value,
            clear,
            apply,
            state: RefCell::default(),
            applied: RefCell::default(),
            closed: RefCell::default(),
        });
        mode.connect_controls(&cancel);
        mode.connect_area();
        mode
    }

    /// `apply` stores a photo's red-eye fixes, as one step to undo.
    pub fn connect_apply(&self, apply: impl Fn(ItemId, Vec<StoredEye>) + 'static) {
        self.applied.replace(Some(Box::new(apply)));
    }

    /// `closed` runs with the photo the mode closed on, and how.
    pub fn connect_closed(&self, closed: impl Fn(ItemId, Closed) + 'static) {
        self.closed.replace(Some(Box::new(closed)));
    }

    /// The photo being fixed, if any.
    pub fn item(&self) -> Option<ItemId> {
        self.state.borrow().item
    }

    /// Fixes the photo `id`, which `editor` opens.
    pub fn open(
        self: &Rc<Self>,
        id: ItemId,
        editor: LocalFuture<Result<Rc<dyn PhotoEditor>, String>>,
    ) {
        if self.item().is_some() {
            return;
        }
        self.state.borrow_mut().item = Some(id);
        self.set_ready(false);
        self.area.set_visible(true);
        self.bar.set_visible(true);
        let weak = Rc::downgrade(self);
        let task = glib::spawn_future_local(async move {
            let opened = editor.await;
            let Some(mode) = weak.upgrade() else {
                return;
            };
            mode.state.borrow_mut().opening = None;
            match opened {
                Ok(editor) => mode.opened(editor),
                Err(error) => {
                    mode.notifications.show(&error);
                    mode.cancel();
                }
            }
        });
        self.state.borrow_mut().opening = Some(task);
    }

    fn opened(self: &Rc<Self>, editor: Rc<dyn PhotoEditor>) {
        {
            let mut state = self.state.borrow_mut();
            state.initial = editor.red_eyes();
            state.eyes = state.initial.clone();
            state.editor = Some(editor);
        }
        self.set_ready(true);
        self.fit_picture();
        self.render();
        self.area.grab_focus();
    }

    /// Stores the fixes shown, if they are not the photo's already, then
    /// closes.
    pub fn apply(self: &Rc<Self>) {
        let (id, eyes, picture) = {
            let state = self.state.borrow();
            let Some(id) = state.item.filter(|_| state.eyes != state.initial) else {
                drop(state);
                self.cancel();
                return;
            };
            (id, state.eyes.clone(), state.picture.clone())
        };
        if let Some(apply) = self.applied.borrow().as_ref() {
            apply(id, eyes);
        }
        self.close(Closed {
            applied: true,
            picture,
        });
    }

    /// Leaves the photo as it was, and closes.
    pub fn cancel(self: &Rc<Self>) {
        self.close(Closed {
            applied: false,
            picture: None,
        });
    }

    fn close(self: &Rc<Self>, how: Closed) {
        let id = {
            let mut state = self.state.borrow_mut();
            let Some(id) = state.item else {
                return;
            };
            if let Some(task) = state.opening.take() {
                task.abort();
            }
            if let Some(task) = state.rendering.take() {
                task.abort();
            }
            *state = State::default();
            id
        };
        self.area.set_visible(false);
        self.bar.set_visible(false);
        self.picture.set_area(None);
        if let Some(closed) = self.closed.borrow().as_ref() {
            closed(id, how);
        }
    }

    /// The photo's edits changed under the mode, as an undo: it shows
    /// them, with the fixes made here, or with the photo's own if none
    /// was.
    pub fn refresh(self: &Rc<Self>) {
        {
            let mut state = self.state.borrow_mut();
            let Some(editor) = state.editor.clone() else {
                return;
            };
            let now = editor.red_eyes();
            if state.eyes == state.initial {
                state.eyes = now.clone();
            }
            state.initial = now;
        }
        self.render();
    }

    fn set_ready(&self, ready: bool) {
        let fixed = !self.state.borrow().eyes.is_empty();
        self.clear.set_sensitive(ready && fixed);
        self.apply.set_sensitive(ready);
    }

    /// Renders the photo with the fixes shown, then shows it.
    fn render(self: &Rc<Self>) {
        self.set_ready(true);
        self.area.queue_draw();
        let mut state = self.state.borrow_mut();
        let Some(editor) = state.editor.clone() else {
            return;
        };
        let picture = editor.with_red_eyes(state.eyes.clone());
        let weak = Rc::downgrade(self);
        let task = glib::spawn_future_local(async move {
            let Some(texture) = picture.await else {
                return;
            };
            let Some(mode) = weak.upgrade() else {
                return;
            };
            {
                let mut state = mode.state.borrow_mut();
                state.rendering = None;
                state.picture = Some(texture.clone());
            }
            let aspect = texture.width() as f32 / texture.height().max(1) as f32;
            mode.picture.set_aspect(aspect);
            mode.picture.sharpen(texture, None);
            mode.area.queue_draw();
        });
        if let Some(older) = state.rendering.replace(task) {
            older.abort();
        }
    }

    /// Fits the photo within the room the header and the bar leave.
    fn fit_picture(&self) {
        if self.item().is_some() {
            fit_picture(&self.picture, &self.area, &self.bar);
        }
    }

    /// Where the photo is drawn, in the area's coordinates, once it is
    /// open.
    fn photo_rect(&self) -> Option<graphene::Rect> {
        self.state.borrow().editor.as_ref()?;
        picture_rect(&self.picture, &self.area)
            .filter(|rect| rect.width() > 0.0 && rect.height() > 0.0)
    }

    /// The circle's radius, in pixels of the screen.
    fn radius(&self) -> f64 {
        self.size.value() / 2.0
    }

    /// The fixes shown, with their centres and radii in the area's
    /// coordinates.
    fn circles(&self, photo: &graphene::Rect) -> Vec<(StoredEye, (f64, f64, f64))> {
        let state = self.state.borrow();
        let Some(editor) = &state.editor else {
            return Vec::new();
        };
        let (x, y) = (f64::from(photo.x()), f64::from(photo.y()));
        let (width, height) = (f64::from(photo.width()), f64::from(photo.height()));
        state
            .eyes
            .iter()
            .map(|eye| {
                let shown = editor.shown_eye(*eye);
                (
                    *eye,
                    (
                        x + shown.x * width,
                        y + shown.y * height,
                        shown.radius * height,
                    ),
                )
            })
            .collect()
    }

    /// A click at (`x`, `y`) of the area: takes back the fix marked there,
    /// or fixes the eye there.
    fn clicked(self: &Rc<Self>, x: f64, y: f64) {
        let Some(photo) = self.photo_rect() else {
            return;
        };
        let marked = self
            .circles(&photo)
            .into_iter()
            .find(|(_, (cx, cy, radius))| (cx - x).hypot(cy - y) <= *radius)
            .map(|(eye, _)| eye);
        {
            let mut state = self.state.borrow_mut();
            match marked {
                Some(eye) => state.eyes.retain(|known| *known != eye),
                None => {
                    let (left, top) = (f64::from(photo.x()), f64::from(photo.y()));
                    let (width, height) = (f64::from(photo.width()), f64::from(photo.height()));
                    if x < left || y < top || x > left + width || y > top + height {
                        return;
                    }
                    let Some(editor) = state.editor.clone() else {
                        return;
                    };
                    let eye = editor.stored_eye(ShownEye {
                        x: (x - left) / width,
                        y: (y - top) / height,
                        radius: self.radius() / height,
                    });
                    state.eyes.push(eye);
                }
            }
        }
        self.render();
    }

    /// Takes back every fix of the photo.
    fn clear(self: &Rc<Self>) {
        self.state.borrow_mut().eyes.clear();
        self.render();
    }

    fn connect_controls(self: &Rc<Self>, cancel: &gtk::Button) {
        let weak = Rc::downgrade(self);
        self.size.connect_value_changed(move |scale| {
            if let Some(mode) = weak.upgrade() {
                mode.size_value.set_label(&format!("{}", scale.value()));
                mode.area.queue_draw();
            }
        });
        let weak = Rc::downgrade(self);
        self.clear.connect_clicked(move |_| {
            if let Some(mode) = weak.upgrade() {
                mode.clear();
            }
        });
        let weak = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(mode) = weak.upgrade() {
                mode.cancel();
            }
        });
        let weak = Rc::downgrade(self);
        self.apply.connect_clicked(move |_| {
            if let Some(mode) = weak.upgrade() {
                mode.apply();
            }
        });
    }

    fn connect_area(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.area.set_draw_func(move |_, cairo, _, _| {
            if let Some(mode) = weak.upgrade() {
                mode.draw(cairo);
            }
        });
        let weak = Rc::downgrade(self);
        self.area.connect_resize(move |_, _, _| {
            if let Some(mode) = weak.upgrade() {
                mode.fit_picture();
            }
        });

        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        let weak = Rc::downgrade(self);
        click.connect_released(move |gesture, _, x, y| {
            if let Some(mode) = weak.upgrade() {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                mode.area.grab_focus();
                mode.clicked(x, y);
            }
        });
        self.area.add_controller(click);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(mode) = weak.upgrade() {
                mode.state.borrow_mut().pointer = Some((x, y));
                mode.area.queue_draw();
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(mode) = weak.upgrade() {
                mode.state.borrow_mut().pointer = None;
                mode.area.queue_draw();
            }
        });
        self.area.add_controller(motion);

        // Down shrinks the circle, up grows it; a touchpad's scrolling
        // adds up to whole notches.
        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
        );
        let weak = Rc::downgrade(self);
        scroll.connect_scroll(move |_, _, dy| {
            if let Some(mode) = weak.upgrade() {
                mode.size.set_value(mode.size.value() - dy * SIZE_STEP);
            }
            glib::Propagation::Stop
        });
        self.area.add_controller(scroll);
    }

    fn draw(&self, cairo: &gtk::cairo::Context) {
        let Some(photo) = self.photo_rect() else {
            return;
        };
        // White on a dark edge: seen on any photo.
        let ring = |x: f64, y: f64, radius: f64, dashed: bool| {
            cairo.new_sub_path();
            cairo.arc(x, y, radius, 0.0, std::f64::consts::TAU);
            cairo.set_dash(&[], 0.0);
            cairo.set_line_width(3.0);
            cairo.set_source_rgba(0.0, 0.0, 0.0, 0.45);
            let _ = cairo.stroke_preserve();
            if dashed {
                cairo.set_dash(&[4.0, 3.0], 0.0);
            }
            cairo.set_line_width(1.5);
            cairo.set_source_rgba(1.0, 1.0, 1.0, 0.95);
            let _ = cairo.stroke();
        };
        for (_, (x, y, radius)) in self.circles(&photo) {
            ring(x, y, radius, true);
        }
        let pointer = self.state.borrow().pointer;
        if let Some((x, y)) = pointer
            && photo.contains_point(&graphene::Point::new(x as f32, y as f32))
        {
            ring(x, y, self.radius(), false);
        }
    }
}
