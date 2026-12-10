// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The viewer's Edit card (`docs/editing.html`, mockup B): a frosted card
//! over the bottom of the picture, in place of the filmstrip, with the
//! photo's colour adjustments. Light holds the levels, set on the photo's
//! histogram by their black and white points, and the exposure, contrast,
//! highlights and shadows; Colour the temperature, tint and saturation.
//!
//! Every change shows at once, rendered off the GTK thread
//! ([`PhotoEditor::preview`]), and is stored once the slider rests: each
//! one is a step Ctrl+Z undoes. ✦ Auto sets the levels and opens the shadows
//! from the histogram ([`PhotoEditor::auto`]). Compare
//! shows the photo without any edit while it is held. Revert clears every
//! edit after a confirmation, and can be undone too. Done and Esc close the
//! card: there is nothing to save.
//!
//! The card follows the viewer to another photo, which takes a moment to
//! decode: until then it shows nothing of the photo before, its sliders
//! at rest and its controls dimmed, and takes no change.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::{gdk, glib, prelude::*};

use crate::{
    notifications::Notifications,
    picture_view::PictureView,
    source::{Colours, ItemId, LocalFuture, PhotoEditor},
};

/// How long a slider rests before its value is stored: a drag is one
/// step to undo, not one per value it went past.
const REST: Duration = Duration::from_millis(500);

/// The levels' handles: their half width, which the histogram leaves on
/// each side, and their height, under it.
const HANDLE_HALF_WIDTH: f64 = 7.0;
const HANDLE_HEIGHT: f64 = 11.0;
const HISTOGRAM_HEIGHT: i32 = 52;

/// One of the card's sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slider {
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    Temperature,
    Tint,
    Saturation,
}

/// Every slider's values: 0 is at rest.
const SLIDER_RANGE: (f64, f64) = (-100.0, 100.0);

impl Slider {
    fn label(self) -> &'static str {
        match self {
            Slider::Exposure => "Exposure",
            Slider::Contrast => "Contrast",
            Slider::Highlights => "Highlights",
            Slider::Shadows => "Shadows",
            Slider::Temperature => "Temperature",
            Slider::Tint => "Tint",
            Slider::Saturation => "Saturation",
        }
    }

    fn get(self, colours: &Colours) -> f32 {
        match self {
            Slider::Exposure => colours.exposure,
            Slider::Contrast => colours.contrast,
            Slider::Highlights => colours.highlights,
            Slider::Shadows => colours.shadows,
            Slider::Temperature => colours.temperature,
            Slider::Tint => colours.tint,
            Slider::Saturation => colours.saturation,
        }
    }

    fn set(self, colours: &mut Colours, value: f32) {
        let field = match self {
            Slider::Exposure => &mut colours.exposure,
            Slider::Contrast => &mut colours.contrast,
            Slider::Highlights => &mut colours.highlights,
            Slider::Shadows => &mut colours.shadows,
            Slider::Temperature => &mut colours.temperature,
            Slider::Tint => &mut colours.tint,
            Slider::Saturation => &mut colours.saturation,
        };
        *field = value;
    }
}

/// Which of the levels' handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    Black,
    White,
}

#[derive(Default)]
struct State {
    /// The photo the card is open on.
    item: Option<ItemId>,
    editor: Option<Rc<dyn PhotoEditor>>,
    opening: Option<glib::JoinHandle<()>>,
    /// The colours shown, and those last stored.
    colours: Colours,
    stored: Colours,
    /// Stores the colours shown once the sliders rest.
    commit: Option<glib::SourceId>,
    rendering: Option<glib::JoinHandle<()>>,
    /// The newest preview rendered.
    preview: Option<gdk::Texture>,
    /// Compare is held: the photo is shown without any edit.
    comparing: bool,
    /// The handle being dragged, and where the drag started.
    dragging: Option<(Handle, f64)>,
}

/// Stores colours for a photo.
type Store = Box<dyn Fn(ItemId, Colours)>;
/// Acts on a photo.
type ItemCallback = Box<dyn Fn(ItemId)>;

pub struct EditCard {
    /// The card, to lay over the viewer as a frosted pane.
    pub widget: gtk::Box,
    picture: PictureView,
    notifications: Notifications,
    levels: gtk::DrawingArea,
    sliders: Vec<(Slider, gtk::Scale, gtk::Label)>,
    auto: gtk::Button,
    red_eye: gtk::Button,
    compare: gtk::Button,
    revert: gtk::Button,
    done: gtk::Button,
    /// Sliders are being set to the colours shown: no change of the
    /// user's.
    loading: Cell<bool>,
    state: RefCell<State>,
    store: RefCell<Option<Store>>,
    revert_item: RefCell<Option<ItemCallback>>,
    closed: RefCell<Option<ItemCallback>>,
    red_eye_opened: RefCell<Option<Box<dyn Fn()>>>,
}

impl EditCard {
    /// A card that shows its previews in `picture`.
    pub fn new(picture: &PictureView, notifications: &Notifications) -> Rc<Self> {
        let auto = gtk::Button::with_label("✦ Auto");
        auto.set_tooltip_text(Some("Adjust the levels and shadows automatically"));
        let compare = gtk::Button::with_label("Compare");
        compare.set_tooltip_text(Some("Hold to see the photo without any edit"));
        let revert = gtk::Button::with_label("Revert…");
        revert.set_tooltip_text(Some("Clear every edit of this photo"));
        let done = gtk::Button::with_label("Done");
        done.add_css_class("suggested-action");
        done.set_tooltip_text(Some("Close the card (Esc)"));
        for button in [&auto, &compare, &revert, &done] {
            button.set_focus_on_click(false);
        }

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        // The tabs, and Red-eye after them, which opens its mode.
        let light = gtk::ToggleButton::with_label("Light");
        let colour = gtk::ToggleButton::with_label("Colour");
        colour.set_group(Some(&light));
        light.set_active(true);
        for (tab, page) in [(&light, "light"), (&colour, "colour")] {
            let stack = stack.downgrade();
            tab.connect_toggled(move |tab| {
                if tab.is_active()
                    && let Some(stack) = stack.upgrade()
                {
                    stack.set_visible_child_name(page);
                }
            });
        }
        let red_eye = gtk::Button::with_label("◉ Red-eye");
        red_eye.set_tooltip_text(Some("Click each red eye to fix it"));
        let tabs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        tabs.add_css_class("linked");
        for button in [
            light.upcast_ref::<gtk::Widget>(),
            colour.upcast_ref(),
            red_eye.upcast_ref(),
        ] {
            button.set_focus_on_click(false);
            tabs.append(button);
        }

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top.append(&tabs);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        top.append(&spacer);
        for button in [&auto, &compare, &revert, &done] {
            top.append(button);
        }

        let levels = gtk::DrawingArea::new();
        levels.add_css_class("levels");
        levels.set_content_height(HISTOGRAM_HEIGHT + HANDLE_HEIGHT as i32);
        levels.set_hexpand(true);
        levels.set_focusable(true);
        levels.set_tooltip_text(Some(
            "Drag the black and white points. ← and → move the black point, \
             with Shift the white point.",
        ));
        levels.update_property(&[gtk::accessible::Property::Label("Levels")]);

        let make = |slider: Slider| {
            let (low, high) = SLIDER_RANGE;
            let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, low, high, 1.0);
            scale.set_draw_value(false);
            scale.set_hexpand(true);
            scale.set_size_request(200, -1);
            scale.set_digits(0);
            scale.set_round_digits(0);
            // Centred on rest: no fill from one end.
            scale.set_has_origin(false);
            let value = gtk::Label::new(Some("0"));
            value.set_width_chars(4);
            value.set_xalign(1.0);
            value.add_css_class("numeric");
            value.add_css_class("dim-label");
            (slider, scale, value)
        };
        let sliders: Vec<_> = [
            Slider::Exposure,
            Slider::Contrast,
            Slider::Highlights,
            Slider::Shadows,
            Slider::Temperature,
            Slider::Tint,
            Slider::Saturation,
        ]
        .into_iter()
        .map(make)
        .collect();
        let column = |rows: &[Slider], with_levels: bool| {
            let grid = gtk::Grid::new();
            grid.set_column_spacing(10);
            grid.set_row_spacing(4);
            grid.set_hexpand(true);
            let mut row = 0;
            if with_levels {
                grid.attach(&levels, 0, 0, 3, 1);
                row = 1;
            }
            for wanted in rows {
                let (slider, scale, value) = sliders
                    .iter()
                    .find(|(slider, ..)| slider == wanted)
                    .expect("a slider of the card");
                let label = gtk::Label::new(Some(slider.label()));
                label.set_xalign(0.0);
                scale.update_relation(&[gtk::accessible::Relation::LabelledBy(&[
                    label.upcast_ref()
                ])]);
                grid.attach(&label, 0, row, 1, 1);
                grid.attach(scale, 1, row, 1, 1);
                grid.attach(value, 2, row, 1, 1);
                row += 1;
            }
            grid
        };
        let page = |left: gtk::Grid, right: gtk::Grid| {
            let page = gtk::Box::new(gtk::Orientation::Horizontal, 26);
            page.set_homogeneous(true);
            page.append(&left);
            page.append(&right);
            page
        };
        stack.add_titled(
            &page(
                column(&[Slider::Exposure], true),
                column(
                    &[Slider::Contrast, Slider::Highlights, Slider::Shadows],
                    false,
                ),
            ),
            Some("light"),
            "Light",
        );
        stack.add_titled(
            &page(
                column(&[Slider::Temperature, Slider::Tint], false),
                column(&[Slider::Saturation], false),
            ),
            Some("colour"),
            "Colour",
        );

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 10);
        widget.add_css_class("edit-card");
        widget.append(&top);
        widget.append(&stack);
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::End);
        widget.set_margin_bottom(24);
        widget.set_margin_start(12);
        widget.set_margin_end(12);
        widget.set_visible(false);

        let card = Rc::new(Self {
            widget,
            picture: picture.clone(),
            notifications: notifications.clone(),
            levels,
            sliders,
            auto,
            red_eye,
            compare,
            revert,
            done,
            loading: Cell::new(false),
            state: RefCell::default(),
            store: RefCell::default(),
            revert_item: RefCell::default(),
            closed: RefCell::default(),
            red_eye_opened: RefCell::default(),
        });
        card.connect_controls();
        card
    }

    /// `store` stores the colours of a photo, as one step to undo.
    pub fn connect_store(&self, store: impl Fn(ItemId, Colours) + 'static) {
        self.store.replace(Some(Box::new(store)));
    }

    /// `revert` clears every edit of a photo, once confirmed.
    pub fn connect_revert(&self, revert: impl Fn(ItemId) + 'static) {
        self.revert_item.replace(Some(Box::new(revert)));
    }

    /// `red_eye` opens the red-eye mode on the card's photo.
    pub fn connect_red_eye(&self, red_eye: impl Fn() + 'static) {
        self.red_eye_opened.replace(Some(Box::new(red_eye)));
    }

    /// `closed` runs with the photo the card closed on.
    pub fn connect_closed(&self, closed: impl Fn(ItemId) + 'static) {
        self.closed.replace(Some(Box::new(closed)));
    }

    /// The photo the card is open on, if it is.
    pub fn item(&self) -> Option<ItemId> {
        self.state.borrow().item
    }

    /// The photo's editor, once open: the crop mode uses it too.
    pub fn editor(&self) -> Option<Rc<dyn PhotoEditor>> {
        self.state.borrow().editor.clone()
    }

    /// Shows the colours of the card again, as after the crop mode.
    pub fn refresh(self: &Rc<Self>) {
        self.render();
    }

    /// Opens the card on the photo `id`, which `editor` opens.
    pub fn open(
        self: &Rc<Self>,
        id: ItemId,
        editor: LocalFuture<Result<Rc<dyn PhotoEditor>, String>>,
    ) {
        if self.item() == Some(id) {
            return;
        }
        self.end_session();
        self.state.borrow_mut().item = Some(id);
        // Nothing of the photo before stays while this one is decoded: no
        // histogram, the sliders at rest, and nothing to use.
        self.show_colours();
        self.set_ready(false);
        self.widget.set_visible(true);
        let started = Instant::now();
        let weak = Rc::downgrade(self);
        let task = glib::spawn_future_local(async move {
            let opened = editor.await;
            let Some(card) = weak.upgrade() else {
                return;
            };
            glister_profiler::profile!(
                "edit card: photo opened after {:.1}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            card.state.borrow_mut().opening = None;
            match opened {
                Ok(editor) => card.opened(editor),
                Err(error) => {
                    card.notifications.show(&error);
                    card.close();
                }
            }
        });
        self.state.borrow_mut().opening = Some(task);
    }

    fn opened(self: &Rc<Self>, editor: Rc<dyn PhotoEditor>) {
        let colours = editor.colours();
        {
            let mut state = self.state.borrow_mut();
            state.editor = Some(editor);
            state.colours = colours;
            state.stored = colours;
        }
        self.show_colours();
        self.set_ready(true);
        self.render();
    }

    /// Stores what is not yet, then closes the card.
    pub fn close(self: &Rc<Self>) {
        let Some(id) = self.item() else {
            return;
        };
        self.end_session();
        self.widget.set_visible(false);
        if let Some(closed) = self.closed.borrow().as_ref() {
            closed(id);
        }
    }

    /// Stores what is not yet, and drops the photo.
    fn end_session(&self) {
        self.flush();
        let mut state = self.state.borrow_mut();
        if let Some(task) = state.opening.take() {
            task.abort();
        }
        if let Some(task) = state.rendering.take() {
            task.abort();
        }
        *state = State::default();
    }

    /// Stores the colours shown, if they are not yet.
    pub fn flush(&self) {
        let (id, colours) = {
            let mut state = self.state.borrow_mut();
            if let Some(timer) = state.commit.take() {
                timer.remove();
            }
            if state.editor.is_none() || state.colours == state.stored {
                return;
            }
            state.stored = state.colours;
            let Some(id) = state.item else {
                return;
            };
            (id, state.colours)
        };
        if let Some(store) = self.store.borrow().as_ref() {
            store(id, colours);
        }
    }

    /// The photo's edits changed: the card shows them. Its own (`stored`)
    /// change only replaces the colours shown while no other is waiting
    /// to be stored; any other change, as an undo, always does.
    pub fn reload(self: &Rc<Self>, stored: bool) {
        {
            let mut state = self.state.borrow_mut();
            let Some(editor) = state.editor.clone() else {
                return;
            };
            if stored && (state.colours != state.stored || state.commit.is_some()) {
                return;
            }
            if let Some(timer) = state.commit.take() {
                timer.remove();
            }
            state.colours = editor.colours();
            state.stored = state.colours;
        }
        self.show_colours();
        self.render();
    }

    fn set_ready(&self, ready: bool) {
        for widget in [
            self.auto.upcast_ref::<gtk::Widget>(),
            self.red_eye.upcast_ref(),
            self.compare.upcast_ref(),
            self.revert.upcast_ref(),
            self.levels.upcast_ref(),
        ] {
            widget.set_sensitive(ready);
        }
        for (_, scale, _) in &self.sliders {
            scale.set_sensitive(ready);
        }
    }

    /// Sets the sliders and the levels to the colours shown.
    fn show_colours(&self) {
        let colours = self.state.borrow().colours;
        self.loading.set(true);
        for (slider, scale, value) in &self.sliders {
            let shown = slider.get(&colours);
            scale.set_value(f64::from(shown));
            value.set_label(&format_value(shown));
        }
        self.loading.set(false);
        self.levels.queue_draw();
    }

    /// The colours shown changed: the picture shows them at once, and
    /// they are stored once the sliders rest.
    fn changed(self: &Rc<Self>) {
        self.render();
        let mut state = self.state.borrow_mut();
        if let Some(timer) = state.commit.take() {
            timer.remove();
        }
        let weak = Rc::downgrade(self);
        state.commit = Some(glib::timeout_add_local_once(REST, move || {
            if let Some(card) = weak.upgrade() {
                card.state.borrow_mut().commit = None;
                card.flush();
            }
        }));
    }

    /// Renders the colours shown, then shows them unless Compare is held.
    fn render(self: &Rc<Self>) {
        let mut state = self.state.borrow_mut();
        let Some(editor) = state.editor.clone() else {
            return;
        };
        let preview = editor.preview(state.colours);
        let weak = Rc::downgrade(self);
        let task = glib::spawn_future_local(async move {
            let Some(texture) = preview.await else {
                return;
            };
            let Some(card) = weak.upgrade() else {
                return;
            };
            let comparing = {
                let mut state = card.state.borrow_mut();
                state.rendering = None;
                state.preview = Some(texture.clone());
                state.comparing
            };
            if !comparing {
                card.picture.sharpen(texture, None);
            }
        });
        // The newest replaces the older one, which the editor skips.
        if let Some(older) = state.rendering.replace(task) {
            older.abort();
        }
    }

    fn connect_controls(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.red_eye.connect_clicked(move |_| {
            if let Some(card) = weak.upgrade()
                && let Some(opened) = card.red_eye_opened.borrow().as_ref()
            {
                opened();
            }
        });
        for (slider, scale, value) in &self.sliders {
            let (slider, value) = (*slider, value.clone());
            let weak = Rc::downgrade(self);
            scale.connect_value_changed(move |scale| {
                let Some(card) = weak.upgrade() else {
                    return;
                };
                let shown = scale.value() as f32;
                value.set_label(&format_value(shown));
                if card.loading.get() {
                    return;
                }
                slider.set(&mut card.state.borrow_mut().colours, shown);
                card.changed();
            });
        }

        let weak = Rc::downgrade(self);
        self.auto.connect_clicked(move |_| {
            let Some(card) = weak.upgrade() else {
                return;
            };
            let Some(auto) = card
                .state
                .borrow()
                .editor
                .as_ref()
                .map(|editor| editor.auto())
            else {
                return;
            };
            card.state.borrow_mut().colours = auto;
            card.show_colours();
            card.render();
            card.flush();
        });

        // Shows the original while held. The press is the card's own: the
        // button's click would cancel it.
        let hold = gtk::GestureClick::new();
        hold.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        hold.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Some(card) = weak.upgrade() {
                card.compare(true);
            }
        });
        let weak = Rc::downgrade(self);
        hold.connect_released(move |_, _, _, _| {
            if let Some(card) = weak.upgrade() {
                card.compare(false);
            }
        });
        let weak = Rc::downgrade(self);
        hold.connect_cancel(move |_, _| {
            if let Some(card) = weak.upgrade() {
                card.compare(false);
            }
        });
        self.compare.add_controller(hold);

        let weak = Rc::downgrade(self);
        self.revert.connect_clicked(move |button| {
            if let Some(card) = weak.upgrade() {
                card.ask_to_revert(button.root().and_downcast());
            }
        });

        let weak = Rc::downgrade(self);
        self.done.connect_clicked(move |_| {
            if let Some(card) = weak.upgrade() {
                card.close();
            }
        });

        self.connect_levels();
    }

    fn compare(&self, held: bool) {
        // Drawn pressed while held, as the button's own press would.
        if held {
            self.compare.set_state_flags(gtk::StateFlags::ACTIVE, false);
        } else {
            self.compare.unset_state_flags(gtk::StateFlags::ACTIVE);
        }
        let shown = {
            let mut state = self.state.borrow_mut();
            if state.comparing == held {
                return;
            }
            state.comparing = held;
            let Some(editor) = state.editor.as_ref() else {
                return;
            };
            if held {
                Some(editor.original())
            } else {
                state.preview.clone()
            }
        };
        if let Some(texture) = shown {
            self.picture.sharpen(texture, None);
        }
    }

    fn ask_to_revert(self: &Rc<Self>, parent: Option<gtk::Window>) {
        let dialog = gtk::AlertDialog::builder()
            .message("Revert this photo to its original?")
            .detail(
                "Every edit of this photo is cleared, those made in Shotwell too. \
                 Its file was never changed, and Ctrl+Z brings the edits back.",
            )
            .buttons(["Cancel", "Revert"])
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let confirmed = dialog.choose_future(parent.as_ref()).await == Ok(1);
            let Some(card) = weak.upgrade() else {
                return;
            };
            let Some(id) = card.item().filter(|_| confirmed) else {
                return;
            };
            // Undone by the revert: nothing left to store.
            {
                let mut state = card.state.borrow_mut();
                if let Some(timer) = state.commit.take() {
                    timer.remove();
                }
                state.stored = state.colours;
            }
            if let Some(revert) = card.revert_item.borrow().as_ref() {
                revert(id);
            }
        });
    }

    fn connect_levels(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.levels
            .set_draw_func(move |area, cairo, width, height| {
                if let Some(card) = weak.upgrade() {
                    card.draw_levels(area, cairo, f64::from(width), f64::from(height));
                }
            });

        let drag = gtk::GestureDrag::new();
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |_, x, _| {
            let Some(card) = weak.upgrade() else {
                return;
            };
            let level = card.level_at(x);
            let handle = {
                let mut state = card.state.borrow_mut();
                let colours = state.colours;
                let to_black = (i32::from(level) - i32::from(colours.black)).abs();
                let to_white = (i32::from(level) - i32::from(colours.white)).abs();
                let handle =
                    if to_black < to_white || (to_black == to_white && level <= colours.black) {
                        Handle::Black
                    } else {
                        Handle::White
                    };
                state.dragging = Some((handle, x));
                handle
            };
            card.levels.grab_focus();
            card.move_handle(handle, level);
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |_, offset, _| {
            let Some(card) = weak.upgrade() else {
                return;
            };
            let Some((handle, start)) = card.state.borrow().dragging else {
                return;
            };
            let level = card.level_at(start + offset);
            card.move_handle(handle, level);
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(card) = weak.upgrade() {
                card.state.borrow_mut().dragging = None;
            }
        });
        self.levels.add_controller(drag);

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let step: i32 = match key {
                gdk::Key::Left | gdk::Key::KP_Left => -1,
                gdk::Key::Right | gdk::Key::KP_Right => 1,
                _ => return glib::Propagation::Proceed,
            };
            let Some(card) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let colours = card.state.borrow().colours;
            let (handle, level) = if modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
                (Handle::White, colours.white)
            } else {
                (Handle::Black, colours.black)
            };
            let level = (i32::from(level) + step).clamp(0, 255) as u8;
            card.move_handle(handle, level);
            glib::Propagation::Stop
        });
        self.levels.add_controller(keys);
    }

    /// The level under `x` in the levels.
    fn level_at(&self, x: f64) -> u8 {
        let width = (f64::from(self.levels.width()) - 2.0 * HANDLE_HALF_WIDTH).max(1.0);
        (((x - HANDLE_HALF_WIDTH) / width) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    }

    /// Moves `handle` to `level`, short of the other one.
    fn move_handle(self: &Rc<Self>, handle: Handle, level: u8) {
        {
            let mut state = self.state.borrow_mut();
            if state.editor.is_none() {
                return;
            }
            let colours = &mut state.colours;
            let before = (colours.black, colours.white);
            match handle {
                Handle::Black => colours.black = level.min(colours.white.saturating_sub(1)),
                Handle::White => colours.white = level.max(colours.black.saturating_add(1)),
            }
            if (colours.black, colours.white) == before {
                return;
            }
        }
        self.levels.queue_draw();
        self.changed();
    }

    fn draw_levels(
        &self,
        area: &gtk::DrawingArea,
        cairo: &gtk::cairo::Context,
        width: f64,
        height: f64,
    ) {
        let state = self.state.borrow();
        // The histogram in the card's text colour, the handles in the
        // levels' own: the accent (style.css).
        let colour = area
            .parent()
            .map_or_else(|| area.color(), |card| card.color());
        let (red, green, blue) = (
            f64::from(colour.red()),
            f64::from(colour.green()),
            f64::from(colour.blue()),
        );
        let top = f64::from(HISTOGRAM_HEIGHT);
        let left = HANDLE_HALF_WIDTH;
        let span = (width - 2.0 * HANDLE_HALF_WIDTH).max(1.0);
        let x_of = |level: f64| left + level / 255.0 * span;

        cairo.set_source_rgba(red, green, blue, 0.06);
        cairo.rectangle(left, 0.0, span, top);
        let _ = cairo.fill();

        if let Some(editor) = &state.editor {
            let histogram = editor.histogram();
            // The ends hold the clipped pixels, which would flatten the
            // rest: the tallest level between them sets the scale.
            let tallest = histogram[1..255].iter().copied().max().unwrap_or(0).max(1) as f64;
            cairo.move_to(x_of(0.0), top);
            for (level, count) in histogram.iter().enumerate() {
                let bar = (*count as f64 / tallest).min(1.0) * (top - 2.0);
                cairo.line_to(x_of(level as f64), top - bar);
            }
            cairo.line_to(x_of(255.0), top);
            cairo.close_path();
            cairo.set_source_rgba(red, green, blue, 0.4);
            let _ = cairo.fill();
        }

        // What the levels cut off is veiled.
        let (black, white) = (
            f64::from(state.colours.black),
            f64::from(state.colours.white),
        );
        cairo.set_source_rgba(0.0, 0.0, 0.0, 0.35);
        cairo.rectangle(left, 0.0, x_of(black) - left, top);
        cairo.rectangle(x_of(white), 0.0, left + span - x_of(white), top);
        let _ = cairo.fill();

        // The black and white points' handles, in the accent.
        let accent = area.color();
        cairo.set_source_rgba(
            f64::from(accent.red()),
            f64::from(accent.green()),
            f64::from(accent.blue()),
            f64::from(accent.alpha()),
        );
        for level in [black, white] {
            let x = x_of(level);
            cairo.move_to(x, top);
            cairo.line_to(x + HANDLE_HALF_WIDTH, height - 0.5);
            cairo.line_to(x - HANDLE_HALF_WIDTH, height - 0.5);
            cairo.close_path();
            let _ = cairo.fill();
        }
    }
}

/// A slider's value as the card shows it: whole, as the sliders step.
fn format_value(value: f32) -> String {
    let rounded = value.round();
    // No "-0".
    format!("{}", if rounded == 0.0 { 0.0 } else { rounded })
}
