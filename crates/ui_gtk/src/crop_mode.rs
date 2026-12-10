// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The viewer's crop mode (`docs/editing.html`, mockup C): the photo
//! straightened, uncropped, with a box over it, and a frosted bar under it
//! holding the box's ratio, portrait or landscape, and the straightening.
//!
//! The box opens on the whole photo, or its crop, the ratio Free. Its
//! corners resize it from the opposite corner, keeping its ratio unless
//! Free; a drag inside it moves it. It never leaves the
//! photo, whose corners turn with the straightening: changing the angle,
//! or the ratio, fits the largest box that stays within it. A
//! rule-of-thirds grid shows while dragging. Auto shows what the editor
//! proposes from the photo's pixels (#116, #121): its button, and its key,
//! which also opens the mode on its proposal. Shift + scroll over the photo
//! moves the straightening's slider a step a notch. Apply and Enter store the
//! crop as one step to undo; Cancel and Esc leave the photo as it was.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::{gdk, glib, graphene, prelude::*};

use crate::{
    header::HEADER_HEIGHT,
    notifications::Notifications,
    picture_view::{PictureView, notch_scroller, wheel_notches, whole_notches},
    shortcuts::{self, Command},
    source::{Crop, CropFrame, FractionRect, ItemId, LocalFuture, PhotoEditor},
};

/// Shotwell's straightening range, in degrees either way.
const MAX_DEGREES: f64 = 15.0;

/// The straightening's finest step, in degrees: the slider's, and a wheel
/// notch's.
const ANGLE_STEP: f64 = 0.1;

/// The smallest box side, as a fraction of the photo's height.
const MIN_SIDE: f64 = 0.02;

/// How near a corner, in pixels, a press grabs it.
const CORNER_REACH: f64 = 18.0;

/// A corner handle's arms, and their thickness, in pixels.
const HANDLE_LENGTH: f64 = 16.0;
const HANDLE_WIDTH: f64 = 4.0;

/// Between the photo and the window's edges, the header and the bar.
const MARGIN: f32 = 24.0;

/// The bar's radius, as its CSS draws it.
pub const BAR_RADIUS: f32 = 14.0;

/// The ratios offered: their names, and their widths over their heights
/// in landscape; `None` for Free, and the photo's own for Original.
const RATIOS: [(&str, Ratio); 7] = [
    ("Free", Ratio::Free),
    ("Original", Ratio::Original),
    ("Square", Ratio::Fixed(1.0)),
    ("3:2", Ratio::Fixed(1.5)),
    ("4:3", Ratio::Fixed(4.0 / 3.0)),
    ("16:9", Ratio::Fixed(16.0 / 9.0)),
    ("5:4", Ratio::Fixed(1.25)),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ratio {
    Free,
    Original,
    Fixed(f64),
}

/// A box over the photo straightened, in units of its height: the photo
/// spans 0 to its aspect across, 0 to 1 down.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Rect {
    /// The box `width` × `height` centred on `centre`.
    fn around((x, y): (f64, f64), width: f64, height: f64) -> Self {
        Self {
            left: x - width / 2.0,
            top: y - height / 2.0,
            right: x + width / 2.0,
            bottom: y + height / 2.0,
        }
    }

    fn width(&self) -> f64 {
        self.right - self.left
    }

    fn height(&self) -> f64 {
        self.bottom - self.top
    }

    fn centre(&self) -> (f64, f64) {
        (
            (self.left + self.right) / 2.0,
            (self.top + self.bottom) / 2.0,
        )
    }

    /// Its corners, clockwise from the top left.
    fn corners(&self) -> [(f64, f64); 4] {
        [
            (self.left, self.top),
            (self.right, self.top),
            (self.right, self.bottom),
            (self.left, self.bottom),
        ]
    }

    /// The box `t` of the way from `self` to `to`.
    fn towards(&self, to: &Self, t: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        Self {
            left: mix(self.left, to.left),
            top: mix(self.top, to.top),
            right: mix(self.right, to.right),
            bottom: mix(self.bottom, to.bottom),
        }
    }

    fn moved(&self, dx: f64, dy: f64) -> Self {
        Self {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }
}

/// The photo straightened, as a box must stay within it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Outline {
    /// Its bounding box's width over its height.
    aspect: f64,
    /// The photo's corners, in order around, in a box's units.
    corners: [(f64, f64); 4],
    /// How far a box may stray past them: a pixel, which rounding the box
    /// to whole pixels may take.
    slack: f64,
}

impl Outline {
    fn new(frame: &CropFrame) -> Self {
        Self {
            aspect: frame.aspect,
            corners: frame.corners.map(|(x, y)| (x * frame.aspect, y)),
            slack: 1.0 / frame.pixel_height.max(1.0),
        }
    }

    fn centre(&self) -> (f64, f64) {
        (self.aspect / 2.0, 0.5)
    }

    /// Whether `point` is within the photo, give or take the slack.
    fn holds_point(&self, (x, y): (f64, f64)) -> bool {
        let corners = &self.corners;
        // The corners turn one way or the other as the orientation flips
        // the photo: the inside is on the side their area's sign says.
        let area: f64 = (0..4)
            .map(|i| {
                let (a, b) = (corners[i], corners[(i + 1) % 4]);
                a.0 * b.1 - b.0 * a.1
            })
            .sum();
        let side = area.signum();
        (0..4).all(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let length = dx.hypot(dy).max(f64::EPSILON);
            side * (dx * (y - a.1) - dy * (x - a.0)) / length >= -self.slack
        })
    }

    /// Whether `rect` is a box the crop may keep: large enough, and within
    /// the photo.
    fn holds(&self, rect: &Rect) -> bool {
        rect.width() >= MIN_SIDE - 1e-9
            && rect.height() >= MIN_SIDE - 1e-9
            && rect
                .corners()
                .iter()
                .all(|corner| self.holds_point(*corner))
    }

    /// The largest box `ratio` wide over high centred on `centre`, within
    /// the photo; `None` if even the smallest is not.
    fn largest(&self, ratio: f64, centre: (f64, f64)) -> Option<Rect> {
        let box_of = |height: f64| Rect::around(centre, height * ratio, height);
        let (mut low, mut high) = (0.0, 1.0_f64.min(self.aspect / ratio));
        if self.holds(&box_of(high)) {
            return Some(box_of(high));
        }
        // Containment only grows as the box shrinks around a point inside.
        for _ in 0..40 {
            let middle = (low + high) / 2.0;
            if self.holds(&box_of(middle)) {
                low = middle;
            } else {
                high = middle;
            }
        }
        Some(box_of(low)).filter(|rect| self.holds(rect))
    }

    /// The largest box `ratio` wide over high near `centre`: around it, or
    /// around the photo's centre if that is too small there.
    fn fitted(&self, ratio: f64, centre: (f64, f64)) -> Rect {
        let around_centre = || {
            self.largest(ratio, self.centre())
                .unwrap_or_else(|| Rect::around(self.centre(), MIN_SIDE * ratio, MIN_SIDE))
        };
        match self.largest(ratio, centre) {
            Some(rect) if rect.height() >= 0.5 * around_centre().height() => rect,
            _ => around_centre(),
        }
    }

    /// The furthest box from `from`, which it holds, towards `to`.
    fn furthest(&self, from: &Rect, to: &Rect) -> Rect {
        if self.holds(to) {
            return *to;
        }
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..30 {
            let middle = (low + high) / 2.0;
            if self.holds(&from.towards(to, middle)) {
                low = middle;
            } else {
                high = middle;
            }
        }
        from.towards(to, low)
    }

    /// `from` moved by (`dx`, `dy`), as far as the photo lets it: along
    /// an edge it meets, too.
    fn slid(&self, from: &Rect, dx: f64, dy: f64) -> Rect {
        let across = self.furthest(from, &from.moved(dx, 0.0));
        let down = from.moved(0.0, dy).top - from.top;
        self.furthest(&across, &across.moved(0.0, down))
    }
}

/// Shift + scroll over the photo straightens it as the slider `angle`
/// does, which it moves: its finest step for each whole notch, upwards
/// for its right; `pending` keeps the fraction of a notch a touchpad
/// leaves. Not while the slider waits, as for Auto.
pub(crate) fn straighten_by_notches(
    angle: &gtk::Scale,
    pending: &Cell<f64>,
    held: gdk::ModifierType,
    notches: f64,
) -> glib::Propagation {
    if held & gtk::accelerator_get_default_mod_mask() != gdk::ModifierType::SHIFT_MASK
        || !angle.is_sensitive()
    {
        pending.set(0.0);
        return glib::Propagation::Proceed;
    }
    let whole = whole_notches(pending, notches);
    if whole != 0.0 {
        // In whole steps, which adding tenths would drift from.
        let steps = (angle.value() / ANGLE_STEP).round() - whole;
        angle.set_value(steps * ANGLE_STEP);
    }
    glib::Propagation::Stop
}

/// `start` with its `corner` (clockwise from the top left) dragged to
/// `pointer`, the opposite one staying, `ratio` wide over high if not
/// Free. The corner stays on its side of the opposite one.
fn resized(start: &Rect, corner: usize, pointer: (f64, f64), ratio: Option<f64>) -> Rect {
    let anchor = start.corners()[(corner + 2) % 4];
    let x_sign = if matches!(corner, 1 | 2) { 1.0 } else { -1.0 };
    let y_sign = if matches!(corner, 2 | 3) { 1.0 } else { -1.0 };
    let mut width = (x_sign * (pointer.0 - anchor.0)).max(MIN_SIDE);
    let mut height = (y_sign * (pointer.1 - anchor.1)).max(MIN_SIDE);
    if let Some(ratio) = ratio {
        if width / height > ratio {
            width = height * ratio;
        } else {
            height = width / ratio;
        }
        if width < MIN_SIDE {
            (width, height) = (MIN_SIDE, MIN_SIDE / ratio);
        }
        if height < MIN_SIDE {
            (width, height) = (MIN_SIDE * ratio, MIN_SIDE);
        }
    }
    let (x, y) = (anchor.0 + x_sign * width, anchor.1 + y_sign * height);
    Rect {
        left: anchor.0.min(x),
        top: anchor.1.min(y),
        right: anchor.0.max(x),
        bottom: anchor.1.max(y),
    }
}

/// What a drag holds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    /// A corner, clockwise from the top left.
    Corner(usize),
    /// The whole box.
    Inside,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    grab: Grab,
    /// The box, and where the pointer was in the photo, as it started.
    start: Rect,
    from: (f64, f64),
}

#[derive(Default)]
struct State {
    /// The photo cropped.
    item: Option<ItemId>,
    editor: Option<Rc<dyn PhotoEditor>>,
    opening: Option<glib::JoinHandle<()>>,
    rendering: Option<glib::JoinHandle<()>>,
    /// Auto is working out what to propose: the controls wait for it.
    proposing: Option<glib::JoinHandle<()>>,
    /// Auto was asked for before the photo was open: it runs once it is.
    auto_asked: bool,
    /// Auto's key opened the mode: what Auto proposes is stored at once
    /// and the mode closes, with nothing to confirm (it is undone as any
    /// crop is).
    store_proposal: bool,
    /// The crop as the library holds it, which Cancel keeps.
    initial: Option<Crop>,
    degrees: f64,
    outline: Option<Outline>,
    rect: Option<Rect>,
    /// The photo straightened by the angle shown is shown: the box is
    /// laid over it.
    shown: bool,
    /// The newest picture shown, and the angle it is straightened by.
    picture: Option<(gdk::Texture, f64)>,
    drag: Option<Drag>,
}

/// How the crop mode closed.
pub struct Closed {
    /// Whether a new crop was stored.
    pub applied: bool,
    /// The photo cropped as applied, from the picture shown, while it is
    /// rendered again; `None` if there is none.
    pub picture: Option<gdk::Texture>,
}

type Apply = Box<dyn Fn(ItemId, Crop)>;
type ClosedCallback = Box<dyn Fn(ItemId, Closed)>;

pub struct CropMode {
    /// The box over the picture, to lay over the viewer below its header,
    /// unfrosted.
    pub area: gtk::DrawingArea,
    /// The bar of controls, to lay over the viewer frosted.
    pub bar: gtk::Box,
    picture: PictureView,
    notifications: Notifications,
    ratio: gtk::DropDown,
    landscape: gtk::ToggleButton,
    portrait: gtk::ToggleButton,
    angle: gtk::Scale,
    angle_value: gtk::Label,
    auto: gtk::Button,
    reset: gtk::Button,
    apply: gtk::Button,
    /// The controls are being set: no change of the user's.
    loading: Cell<bool>,
    state: RefCell<State>,
    applied: RefCell<Option<Apply>>,
    closed: RefCell<Option<ClosedCallback>>,
}

impl CropMode {
    /// A crop mode that shows its photo in `picture`.
    pub fn new(picture: &PictureView, notifications: &Notifications) -> Rc<Self> {
        let names: Vec<&str> = RATIOS.iter().map(|(name, _)| *name).collect();
        let ratio = gtk::DropDown::from_strings(&names);
        ratio.set_tooltip_text(Some("Ratio"));
        ratio.update_property(&[gtk::accessible::Property::Label("Ratio")]);
        let landscape = gtk::ToggleButton::with_label("Landscape");
        let portrait = gtk::ToggleButton::with_label("Portrait");
        portrait.set_group(Some(&landscape));
        let orientation = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        orientation.add_css_class("linked");
        orientation.append(&landscape);
        orientation.append(&portrait);

        let straighten = gtk::Label::new(Some("Straighten"));
        let angle = gtk::Scale::with_range(
            gtk::Orientation::Horizontal,
            -MAX_DEGREES,
            MAX_DEGREES,
            ANGLE_STEP,
        );
        angle.set_draw_value(false);
        angle.set_digits(1);
        angle.set_round_digits(1);
        angle.set_has_origin(false);
        angle.set_size_request(220, -1);
        angle.set_tooltip_text(Some("Straighten (Shift+scroll over the photo)"));
        angle.update_relation(&[gtk::accessible::Relation::LabelledBy(&[
            straighten.upcast_ref()
        ])]);
        let angle_value = gtk::Label::new(Some("0.0°"));
        angle_value.set_width_chars(6);
        angle_value.set_xalign(1.0);
        angle_value.add_css_class("numeric");
        angle_value.add_css_class("dim-label");

        let auto = gtk::Button::with_label("Auto");
        auto.set_tooltip_text(Some(&shortcuts::with_key(
            "Straighten the photo; a scanned print is also cropped to its picture",
            Command::AutoCrop,
        )));
        let reset = gtk::Button::with_label("Reset");
        reset.set_tooltip_text(Some("The whole photo, unturned"));
        let cancel = gtk::Button::with_label("Cancel");
        cancel.set_tooltip_text(Some("Leave the photo as it was (Esc)"));
        let apply = gtk::Button::with_label("Apply");
        apply.add_css_class("suggested-action");
        apply.set_tooltip_text(Some("Crop the photo (Enter)"));
        for button in [&landscape, &portrait] {
            button.set_focus_on_click(false);
        }
        for button in [&auto, &reset, &cancel, &apply] {
            button.set_focus_on_click(false);
        }

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        bar.add_css_class("mode-bar");
        for widget in [
            ratio.upcast_ref::<gtk::Widget>(),
            orientation.upcast_ref(),
            straighten.upcast_ref(),
            angle.upcast_ref(),
            angle_value.upcast_ref(),
        ] {
            bar.append(widget);
        }
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        bar.append(&spacer);
        for button in [&auto, &reset, &cancel, &apply] {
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
        area.update_property(&[gtk::accessible::Property::Label("Crop box")]);
        // Holds the keyboard's focus, so that Enter applies.
        area.set_focusable(true);

        let mode = Rc::new(Self {
            area,
            bar,
            picture: picture.clone(),
            notifications: notifications.clone(),
            ratio,
            landscape,
            portrait,
            angle,
            angle_value,
            auto,
            reset,
            apply,
            loading: Cell::new(false),
            state: RefCell::default(),
            applied: RefCell::default(),
            closed: RefCell::default(),
        });
        mode.connect_controls(&cancel);
        mode.connect_area();
        mode
    }

    /// `apply` stores a photo's new crop, as one step to undo.
    pub fn connect_apply(&self, apply: impl Fn(ItemId, Crop) + 'static) {
        self.applied.replace(Some(Box::new(apply)));
    }

    /// `closed` runs with the photo the mode closed on, and how.
    pub fn connect_closed(&self, closed: impl Fn(ItemId, Closed) + 'static) {
        self.closed.replace(Some(Box::new(closed)));
    }

    /// The photo being cropped, if any.
    pub fn item(&self) -> Option<ItemId> {
        self.state.borrow().item
    }

    /// Crops the photo `id`, which `editor` opens.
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
        self.area.queue_draw();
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
        let crop = editor.crop();
        {
            let mut state = self.state.borrow_mut();
            state.editor = Some(editor);
            state.initial = Some(crop);
        }
        self.show(crop);
        self.area.grab_focus();
        if std::mem::take(&mut self.state.borrow_mut().auto_asked) {
            self.propose();
        }
    }

    /// Shows `crop`: its angle, and its box over the photo straightened
    /// by it, the ratio Free.
    fn show(self: &Rc<Self>, crop: Crop) {
        let Some(editor) = self.state.borrow().editor.clone() else {
            return;
        };
        let degrees = crop.degrees.clamp(-MAX_DEGREES, MAX_DEGREES);
        let frame = editor.crop_frame(degrees);
        let outline = Outline::new(&frame);
        let original = frame.original_aspect;
        let rect = crop
            .rect
            .map(|rect| Rect {
                left: rect.x * outline.aspect,
                top: rect.y,
                right: (rect.x + rect.width) * outline.aspect,
                bottom: rect.y + rect.height,
            })
            .filter(|rect| outline.holds(rect))
            .unwrap_or_else(|| {
                // Uncropped, or a box past the photo's corners: the
                // largest of its shape.
                let ratio = crop.rect.map_or(original, |rect| {
                    rect.width * outline.aspect / rect.height.max(f64::EPSILON)
                });
                outline.fitted(ratio, outline.centre())
            });
        {
            let mut state = self.state.borrow_mut();
            state.degrees = degrees;
            state.outline = Some(outline);
            state.rect = Some(rect);
        }
        self.loading.set(true);
        // Free, unconstrained: a ratio is chosen to keep one.
        let tall = match crop.rect {
            None => original < 1.0,
            Some(_) => rect.height() > rect.width(),
        };
        self.ratio.set_selected(0);
        self.portrait.set_active(tall);
        self.landscape.set_active(!tall);
        self.angle.set_value(degrees);
        self.angle_value.set_label(&format_degrees(degrees));
        self.loading.set(false);
        self.set_ready(true);
        self.fit_picture();
        self.area.queue_draw();
        self.render();
    }

    /// Auto, then its proposal stored and the mode closed: what Auto's
    /// key does when it opened the mode itself.
    pub fn auto_and_apply(self: &Rc<Self>) {
        self.state.borrow_mut().store_proposal = true;
        self.auto();
    }

    /// Auto, as its key asks for it: now, or once the photo is open. Not
    /// while it is working already, nor during a drag, which its proposal
    /// would undo.
    pub fn auto(self: &Rc<Self>) {
        {
            let mut state = self.state.borrow_mut();
            if state.editor.is_none() {
                state.auto_asked = state.item.is_some();
                return;
            }
            if state.proposing.is_some() || state.drag.is_some() {
                return;
            }
        }
        self.propose();
    }

    /// Auto: shows what the editor proposes for the photo, for Apply to
    /// store or Cancel to drop. The controls wait for it, so that it
    /// never lands on a change made since.
    fn propose(self: &Rc<Self>) {
        let Some(editor) = self.state.borrow().editor.clone() else {
            return;
        };
        self.set_ready(false);
        let proposal = editor.auto_crop();
        let weak = Rc::downgrade(self);
        let task = glib::spawn_future_local(async move {
            let proposal = proposal.await;
            let Some(mode) = weak.upgrade() else {
                return;
            };
            let store = {
                let mut state = mode.state.borrow_mut();
                state.proposing = None;
                std::mem::take(&mut state.store_proposal)
            };
            mode.set_ready(true);
            let found = proposal.is_some();
            match proposal {
                // A print: its angle and its box.
                Some(crop) if crop.rect.is_some() => mode.show(crop),
                // An angle alone: as if set on the slider, which keeps
                // the ratio and fits the box.
                Some(crop) => mode.angle.set_value(crop.degrees),
                None => mode
                    .notifications
                    .show("Auto found nothing to straighten or crop in this photo."),
            }
            // The proposal is stored if it changes the photo; with none,
            // nothing is: the box the mode opened on is not Auto's.
            match (store, found) {
                (true, true) => mode.apply(),
                (true, false) => mode.cancel(),
                (false, _) => {}
            }
        });
        self.state.borrow_mut().proposing = Some(task);
    }

    /// Applies the crop shown, if it is not the photo's already, then
    /// closes.
    pub fn apply(self: &Rc<Self>) {
        // Not while Auto works: Enter would store the crop it replaces.
        if self.state.borrow().proposing.is_some() {
            return;
        }
        let (id, crop, picture) = {
            let state = self.state.borrow();
            let (Some(id), Some(initial), Some(outline), Some(rect)) =
                (state.item, state.initial, state.outline, state.rect)
            else {
                drop(state);
                self.cancel();
                return;
            };
            let crop = Crop {
                degrees: state.degrees,
                rect: Some(FractionRect {
                    x: rect.left / outline.aspect,
                    y: rect.top,
                    width: rect.width() / outline.aspect,
                    height: rect.height(),
                }),
                stored: initial.stored,
            };
            let picture = state
                .picture
                .as_ref()
                .filter(|(_, degrees)| *degrees == state.degrees)
                .and_then(|(texture, _)| cropped(texture, &rect, outline.aspect));
            (id, crop, picture)
        };
        if !self.changes() {
            self.cancel();
            return;
        }
        if let Some(apply) = self.applied.borrow().as_ref() {
            apply(id, crop);
        }
        self.close(Closed {
            applied: true,
            picture,
        });
    }

    /// Whether the crop shown differs from the photo's.
    fn changes(&self) -> bool {
        let state = self.state.borrow();
        let (Some(initial), Some(outline), Some(rect)) = (state.initial, state.outline, state.rect)
        else {
            return false;
        };
        let kept = initial.rect.unwrap_or(FractionRect::WHOLE);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        !(near(initial.degrees, state.degrees)
            && near(kept.x * outline.aspect, rect.left)
            && near(kept.y, rect.top)
            && near((kept.x + kept.width) * outline.aspect, rect.right)
            && near(kept.y + kept.height, rect.bottom))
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
            if let Some(task) = state.proposing.take() {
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
    /// them, and Apply stores the box shown if it differs from the crop
    /// the photo has now.
    pub fn refresh(self: &Rc<Self>) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(editor) = &state.editor {
                state.initial = Some(editor.crop());
            }
        }
        self.render();
    }

    fn set_ready(&self, ready: bool) {
        for widget in [
            self.ratio.upcast_ref::<gtk::Widget>(),
            self.angle.upcast_ref(),
            self.auto.upcast_ref(),
            self.reset.upcast_ref(),
            self.apply.upcast_ref(),
        ] {
            widget.set_sensitive(ready);
        }
        self.update_orientation();
    }

    /// The ratio chosen, wide over high, `None` for Free.
    fn ratio(&self) -> Option<f64> {
        let state = self.state.borrow();
        let landscape = match RATIOS.get(self.ratio.selected() as usize)?.1 {
            Ratio::Free => return None,
            Ratio::Original => {
                let original = state
                    .editor
                    .as_ref()
                    .map_or(1.0, |editor| editor.crop_frame(0.0).original_aspect);
                original.max(1.0 / original.max(f64::EPSILON))
            }
            Ratio::Fixed(ratio) => ratio,
        };
        Some(if self.portrait.is_active() {
            1.0 / landscape
        } else {
            landscape
        })
    }

    /// Portrait or landscape means nothing for Free and Square, nor
    /// before the photo is open.
    fn update_orientation(&self) {
        let shaped = !matches!(
            RATIOS
                .get(self.ratio.selected() as usize)
                .map(|(_, ratio)| *ratio),
            Some(Ratio::Free | Ratio::Fixed(1.0)) | None
        );
        let ready = self.state.borrow().editor.is_some();
        for button in [&self.landscape, &self.portrait] {
            button.set_sensitive(ready && shaped);
        }
    }

    /// The ratio changed: the largest box of it around the box's centre.
    fn reshape(self: &Rc<Self>) {
        self.update_orientation();
        let Some(ratio) = self.ratio() else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            let (Some(outline), Some(rect)) = (state.outline, state.rect) else {
                return;
            };
            state.rect = Some(outline.fitted(ratio, rect.centre()));
        }
        self.area.queue_draw();
    }

    /// The angle changed: the photo's corners turn, and the largest box
    /// of the ratio fits within them, centred.
    fn straighten(self: &Rc<Self>, degrees: f64) {
        self.angle_value.set_label(&format_degrees(degrees));
        let ratio = self.ratio();
        {
            let mut state = self.state.borrow_mut();
            let (Some(editor), Some(rect)) = (state.editor.clone(), state.rect) else {
                return;
            };
            let ratio = ratio.unwrap_or(rect.width() / rect.height().max(f64::EPSILON));
            let outline = Outline::new(&editor.crop_frame(degrees));
            state.degrees = degrees;
            state.outline = Some(outline);
            state.rect = Some(outline.fitted(ratio, outline.centre()));
        }
        self.area.queue_draw();
        self.render();
    }

    /// The whole photo, unturned, the ratio Free.
    fn reset(self: &Rc<Self>) {
        let original = {
            let mut state = self.state.borrow_mut();
            let Some(editor) = &state.editor else {
                return;
            };
            let original = editor.crop_frame(0.0).original_aspect;
            // Free keeps the box's shape: the photo's, which then fills
            // it unturned.
            state.rect = Some(Rect::around((original / 2.0, 0.5), original, 1.0));
            original
        };
        self.loading.set(true);
        self.ratio.set_selected(0);
        self.portrait.set_active(original < 1.0);
        self.landscape.set_active(original >= 1.0);
        self.angle.set_value(0.0);
        self.loading.set(false);
        self.update_orientation();
        self.straighten(0.0);
    }

    /// Renders the photo straightened by the angle shown, then shows it
    /// at its exact shape, which the box is laid over.
    fn render(self: &Rc<Self>) {
        let mut state = self.state.borrow_mut();
        let Some(editor) = state.editor.clone() else {
            return;
        };
        let degrees = state.degrees;
        let aspect = editor.crop_frame(degrees).aspect;
        let picture = editor.straightened(degrees);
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
                state.shown = true;
                state.picture = Some((texture.clone(), degrees));
            }
            mode.picture.set_aspect(aspect as f32);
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

    /// Where the photo is drawn, in the area's coordinates, once the
    /// picture shown is the photo straightened.
    fn photo_rect(&self) -> Option<graphene::Rect> {
        if !self.state.borrow().shown {
            return None;
        }
        picture_rect(&self.picture, &self.area)
    }

    /// The point (`x`, `y`) of the area, in a box's units.
    fn to_photo(&self, (x, y): (f64, f64)) -> Option<(f64, f64)> {
        let photo = self.photo_rect()?;
        let aspect = self.state.borrow().outline?.aspect;
        Some((
            (x - f64::from(photo.x())) / f64::from(photo.width()).max(1.0) * aspect,
            (y - f64::from(photo.y())) / f64::from(photo.height()).max(1.0),
        ))
    }

    /// The point `(x, y)` of the photo, in the area's coordinates.
    fn to_area(&self, photo: &graphene::Rect, aspect: f64, (x, y): (f64, f64)) -> (f64, f64) {
        (
            f64::from(photo.x()) + x / aspect * f64::from(photo.width()),
            f64::from(photo.y()) + y * f64::from(photo.height()),
        )
    }

    /// What a press at (`x`, `y`) of the area grabs.
    fn grab_at(&self, x: f64, y: f64) -> Option<Grab> {
        let photo = self.photo_rect()?;
        let (outline, rect) = {
            let state = self.state.borrow();
            (state.outline?, state.rect?)
        };
        let corner = rect
            .corners()
            .iter()
            .map(|corner| self.to_area(&photo, outline.aspect, *corner))
            .position(|(cx, cy)| (cx - x).hypot(cy - y) <= CORNER_REACH);
        if let Some(corner) = corner {
            return Some(Grab::Corner(corner));
        }
        let (px, py) = self.to_photo((x, y))?;
        (px > rect.left && px < rect.right && py > rect.top && py < rect.bottom)
            .then_some(Grab::Inside)
    }

    fn connect_controls(self: &Rc<Self>, cancel: &gtk::Button) {
        let weak = Rc::downgrade(self);
        self.ratio.connect_selected_notify(move |_| {
            if let Some(mode) = weak.upgrade()
                && !mode.loading.get()
            {
                mode.reshape();
                // Back to the box once the list has closed, which gives
                // the focus back to the ratio: Enter then applies.
                let area = mode.area.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(area) = area.upgrade()
                        && area.is_visible()
                    {
                        area.grab_focus();
                    }
                });
            }
        });
        let weak = Rc::downgrade(self);
        self.portrait.connect_toggled(move |_| {
            if let Some(mode) = weak.upgrade()
                && !mode.loading.get()
            {
                mode.reshape();
            }
        });
        let weak = Rc::downgrade(self);
        self.angle.connect_value_changed(move |scale| {
            if let Some(mode) = weak.upgrade()
                && !mode.loading.get()
            {
                mode.straighten(scale.value());
            }
        });
        let weak = Rc::downgrade(self);
        self.auto.connect_clicked(move |_| {
            if let Some(mode) = weak.upgrade() {
                mode.propose();
            }
        });
        let weak = Rc::downgrade(self);
        self.reset.connect_clicked(move |_| {
            if let Some(mode) = weak.upgrade() {
                mode.reset();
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
        self.area.set_draw_func(move |_, cairo, width, height| {
            if let Some(mode) = weak.upgrade() {
                mode.draw(cairo, f64::from(width), f64::from(height));
            }
        });
        let weak = Rc::downgrade(self);
        self.area.connect_resize(move |_, _, _| {
            if let Some(mode) = weak.upgrade() {
                mode.fit_picture();
            }
        });

        let pending = Rc::new(Cell::new(0.0));
        let scroll = notch_scroller(&pending);
        let angle = self.angle.downgrade();
        scroll.connect_scroll(move |scroll, _, dy| match angle.upgrade() {
            Some(angle) => straighten_by_notches(
                &angle,
                &pending,
                scroll.current_event_state(),
                wheel_notches(scroll, dy),
            ),
            None => glib::Propagation::Proceed,
        });
        self.area.add_controller(scroll);

        let drag = gtk::GestureDrag::new();
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |gesture, x, y| {
            let Some(mode) = weak.upgrade() else {
                return;
            };
            let grabbed = mode.grab_at(x, y).zip(mode.to_photo((x, y)));
            // Not while Auto works: its proposal would undo the drag.
            let rect = {
                let state = mode.state.borrow();
                state.rect.filter(|_| state.proposing.is_none())
            };
            match grabbed.zip(rect) {
                Some(((grab, from), start)) => {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    mode.state.borrow_mut().drag = Some(Drag { grab, start, from });
                    mode.area.queue_draw();
                }
                None => {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                }
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |gesture, dx, dy| {
            let Some(mode) = weak.upgrade() else {
                return;
            };
            let Some((x, y)) = gesture.start_point() else {
                return;
            };
            mode.dragged((x + dx, y + dy));
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(mode) = weak.upgrade() {
                mode.state.borrow_mut().drag = None;
                mode.area.queue_draw();
            }
        });
        self.area.add_controller(drag);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(mode) = weak.upgrade() else {
                return;
            };
            if mode.state.borrow().drag.is_some() {
                return;
            }
            let cursor = match mode.grab_at(x, y) {
                Some(Grab::Corner(0 | 2)) => Some("nwse-resize"),
                Some(Grab::Corner(_)) => Some("nesw-resize"),
                Some(Grab::Inside) => Some("move"),
                None => None,
            };
            mode.area.set_cursor_from_name(cursor);
        });
        self.area.add_controller(motion);
    }

    /// The pointer dragged to (`x`, `y`) of the area.
    fn dragged(&self, (x, y): (f64, f64)) {
        let Some(pointer) = self.to_photo((x, y)) else {
            return;
        };
        let ratio = self.ratio();
        let mut state = self.state.borrow_mut();
        let (Some(drag), Some(outline), Some(rect)) = (state.drag, state.outline, state.rect)
        else {
            return;
        };
        let next = match drag.grab {
            Grab::Corner(corner) => {
                // Free keeps no ratio.
                outline.furthest(&rect, &resized(&drag.start, corner, pointer, ratio))
            }
            Grab::Inside => {
                let target = drag
                    .start
                    .moved(pointer.0 - drag.from.0, pointer.1 - drag.from.1);
                outline.slid(&rect, target.left - rect.left, target.top - rect.top)
            }
        };
        state.rect = Some(next);
        drop(state);
        self.area.queue_draw();
    }

    fn draw(&self, cairo: &gtk::cairo::Context, width: f64, height: f64) {
        let Some(photo) = self.photo_rect() else {
            return;
        };
        let (outline, rect, dragging) = {
            let state = self.state.borrow();
            let (Some(outline), Some(rect)) = (state.outline, state.rect) else {
                return;
            };
            (outline, rect, state.drag.is_some())
        };
        let (left, top) = self.to_area(&photo, outline.aspect, (rect.left, rect.top));
        let (right, bottom) = self.to_area(&photo, outline.aspect, (rect.right, rect.bottom));
        let (box_width, box_height) = (right - left, bottom - top);

        // What the crop cuts off is veiled.
        cairo.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
        cairo.rectangle(0.0, 0.0, width, height);
        cairo.rectangle(left, top, box_width, box_height);
        cairo.set_source_rgba(0.0, 0.0, 0.0, 0.55);
        let _ = cairo.fill();

        cairo.set_source_rgba(1.0, 1.0, 1.0, 0.9);
        cairo.set_line_width(1.5);
        cairo.rectangle(left, top, box_width, box_height);
        let _ = cairo.stroke();

        if dragging {
            cairo.set_source_rgba(1.0, 1.0, 1.0, 0.5);
            cairo.set_line_width(1.0);
            for third in [1.0 / 3.0, 2.0 / 3.0] {
                cairo.move_to(left + box_width * third, top);
                cairo.line_to(left + box_width * third, bottom);
                cairo.move_to(left, top + box_height * third);
                cairo.line_to(right, top + box_height * third);
            }
            let _ = cairo.stroke();
        }

        // Each corner's handle: two arms along its sides, just outside.
        let arm = HANDLE_LENGTH.min(box_width / 2.0).min(box_height / 2.0);
        let offset = HANDLE_WIDTH / 2.0;
        cairo.set_source_rgb(1.0, 1.0, 1.0);
        cairo.set_line_width(HANDLE_WIDTH);
        cairo.set_line_cap(gtk::cairo::LineCap::Square);
        for (x, y, x_sign, y_sign) in [
            (left - offset, top - offset, 1.0, 1.0),
            (right + offset, top - offset, -1.0, 1.0),
            (right + offset, bottom + offset, -1.0, -1.0),
            (left - offset, bottom + offset, 1.0, -1.0),
        ] {
            cairo.move_to(x + x_sign * arm, y);
            cairo.line_to(x, y);
            cairo.line_to(x, y + y_sign * arm);
        }
        let _ = cairo.stroke();
    }
}

/// Fits `picture` within the room the header and `bar` leave in `area`,
/// laid over it below the header: as a mode shows its photo.
pub(crate) fn fit_picture(picture: &PictureView, area: &gtk::DrawingArea, bar: &gtk::Box) {
    let (width, height) = (area.width() as f32, area.height() as f32);
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let Some(origin) = area.compute_point(picture, &graphene::Point::zero()) else {
        return;
    };
    let (_, bar_height, _, _) = bar.measure(gtk::Orientation::Vertical, -1);
    let below = bar_height as f32 + bar.margin_bottom() as f32;
    picture.set_area(Some(graphene::Rect::new(
        origin.x() + MARGIN,
        origin.y() + MARGIN,
        (width - 2.0 * MARGIN).max(1.0),
        (height - below - 2.0 * MARGIN).max(1.0),
    )));
}

/// Where `picture` draws its picture, in `area`'s coordinates.
pub(crate) fn picture_rect(
    picture: &PictureView,
    area: &gtk::DrawingArea,
) -> Option<graphene::Rect> {
    let origin = picture.compute_point(area, &graphene::Point::zero())?;
    Some(picture.picture_rect().offset_r(origin.x(), origin.y()))
}

/// `degrees` as the bar shows them.
fn format_degrees(degrees: f64) -> String {
    let degrees = (degrees * 10.0).round() / 10.0;
    // No "-0.0°".
    format!("{:.1}°", if degrees == 0.0 { 0.0 } else { degrees })
}

/// `rect` of `texture`, which shows a photo `aspect` wide over high: the
/// crop shown at once while the photo is rendered again.
fn cropped(texture: &gdk::Texture, rect: &Rect, aspect: f64) -> Option<gdk::Texture> {
    let (width, height) = (texture.width(), texture.height());
    let scale_x = f64::from(width) / aspect;
    let scale_y = f64::from(height);
    let side =
        |value: f64, scale: f64, extent: i32| ((value * scale).round() as i32).clamp(0, extent);
    let (left, top) = (
        side(rect.left, scale_x, width),
        side(rect.top, scale_y, height),
    );
    let (right, bottom) = (
        side(rect.right, scale_x, width),
        side(rect.bottom, scale_y, height),
    );
    let (kept_width, kept_height) = (right - left, bottom - top);
    if kept_width <= 0 || kept_height <= 0 {
        return None;
    }
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
    let (bytes, stride) = downloader.download_bytes();
    let (left, top, kept_width, kept_height) = (
        left as usize,
        top as usize,
        kept_width as usize,
        kept_height as usize,
    );
    let mut pixels = Vec::with_capacity(kept_width * kept_height * 4);
    for row in top..top + kept_height {
        let start = row * stride + left * 4;
        pixels.extend_from_slice(bytes.get(start..start + kept_width * 4)?);
    }
    Some(
        gdk::MemoryTexture::new(
            kept_width as i32,
            kept_height as i32,
            gdk::MemoryFormat::R8g8b8a8Premultiplied,
            &glib::Bytes::from_owned(pixels),
            kept_width * 4,
        )
        .upcast(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A photo 1.5 wide over high, unturned.
    fn flat() -> Outline {
        Outline {
            aspect: 1.5,
            corners: [(0.0, 0.0), (1.5, 0.0), (1.5, 1.0), (0.0, 1.0)],
            slack: 0.0,
        }
    }

    /// `flat` turned by `degrees` within its bounding box, scaled to it.
    fn turned(degrees: f64) -> Outline {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (width, height) = (1.5, 1.0);
        let box_width = width * cos.abs() + height * sin.abs();
        let box_height = width * sin.abs() + height * cos.abs();
        let corners = [(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)].map(|(x, y)| {
            let (x, y) = (x - width / 2.0, y - height / 2.0);
            (
                (x * cos - y * sin + box_width / 2.0) / box_height,
                (x * sin + y * cos + box_height / 2.0) / box_height,
            )
        });
        Outline {
            aspect: box_width / box_height,
            corners,
            slack: 0.0,
        }
    }

    #[test]
    fn the_largest_box_of_the_photos_shape_unturned_is_all_of_it() {
        let rect = flat().fitted(1.5, flat().centre());
        assert!((rect.width() - 1.5).abs() < 1e-9 && (rect.height() - 1.0).abs() < 1e-9);
        // A square fills the height.
        let square = flat().fitted(1.0, flat().centre());
        assert!((square.height() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_box_stays_within_the_turned_corners() {
        for degrees in [-15.0, -4.0, 3.0, 15.0] {
            let outline = turned(degrees);
            let rect = outline.fitted(1.5, outline.centre());
            assert!(outline.holds(&rect), "{degrees}");
            // Smaller than the whole photo, and not much.
            assert!(rect.height() < 1.0 && rect.height() > 0.5, "{degrees}");
            // A corner of the bounding box is black: never held.
            assert!(!outline.holds_point((0.001, 0.001)));
        }
    }

    #[test]
    fn a_corner_dragged_out_stops_at_the_photo_and_keeps_its_ratio() {
        let outline = flat();
        let start = Rect::around(outline.centre(), 0.6, 0.4);
        let next = outline.furthest(&start, &resized(&start, 2, (3.0, 3.0), Some(1.5)));
        assert!(outline.holds(&next));
        assert!((next.width() / next.height() - 1.5).abs() < 1e-6);
        // The top left corner stayed.
        assert!((next.left - start.left).abs() < 1e-9 && (next.top - start.top).abs() < 1e-9);
        assert!((next.bottom - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_corner_dragged_past_its_opposite_stops_at_the_smallest_box() {
        let start = Rect::around(flat().centre(), 0.6, 0.4);
        let next = resized(&start, 2, (0.0, 0.0), None);
        assert!((next.width() - MIN_SIDE).abs() < 1e-9);
        assert!((next.left - start.left).abs() < 1e-9);
    }

    #[test]
    fn a_box_moved_against_an_edge_slides_along_it() {
        let outline = flat();
        let start = Rect::around(outline.centre(), 0.6, 0.4);
        let next = outline.slid(&start, 5.0, 0.1);
        assert!((next.right - 1.5).abs() < 1e-6);
        assert!((next.top - (start.top + 0.1)).abs() < 1e-9);
    }

    #[test]
    fn mirrored_corners_hold_the_same_points() {
        let mut mirrored = flat();
        mirrored.corners.reverse();
        assert!(mirrored.holds_point((0.75, 0.5)));
        assert!(!mirrored.holds_point((1.6, 0.5)));
    }

    #[test]
    fn degrees_show_without_a_negative_zero() {
        assert_eq!(format_degrees(-0.01), "0.0°");
        assert_eq!(format_degrees(-2.25), "-2.3°");
    }
}
