// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The viewer: one item at a time, at full size, over the whole window,
//! as in mockup B. The frosted header floats over the picture and hides
//! after a second without pointer movement; the filmstrip appears while
//! the pointer is near the bottom edge, and the inspector on the ⓘ
//! button. ← and → move through the items of the view it was opened from.
//!
//! Opening shows the item's thumbnail at once, growing from its tile,
//! then the full-resolution picture replaces it as soon as it is decoded,
//! off the GTK thread, with a copy no larger than the screen, made there
//! too, which is drawn until zoomed past it ([`crate::screen_copy`]). The
//! neighbours are decoded next, so that moving to one shows it at full
//! resolution at once. Only the item and its two neighbours are kept;
//! moving on cancels decodes nobody waits for.
//!
//! The faces mode lays each face's box and name over a photo, to correct
//! them or draw a missed face; it is toggled from the header, or opened
//! directly from a face.
//!
//! The header's centred actions follow the selection's in the grid:
//! rotate and crop, the faces toggle, the heart, then the linked Edit,
//! "Change date…", Share and Add buttons, and Slideshow. The heart marks the
//! item as a favourite or not; its filled or outlined shape says which it
//! is. Its Share menu, and a drag of the fitted picture, share the item
//! ([`crate::share`]), unless it is in the Trash or its original missing.
//! Its Add menu adds the item to an album or gives it a tag, out of the
//! Trash.
//! Delete moves the item to the Trash (the main window does it); the
//! viewer then shows the next one.
//!
//! ✎ Edit opens the Edit card over the bottom of a photo, in place of the
//! filmstrip ([`crate::edit_card`]): the picture shows each change at
//! once, at the size of the screen, and its full picture is decoded again
//! once the card closes. The card follows ← and → to the next photo. On a
//! video, Edit opens its trim row, under its controls, which stay with
//! the header until it closes ([`crate::video_player`]). Ctrl+E does
//! the same. While the card is open, Alt + scroll over the photo turns it
//! a quarter turn a notch, as the rotate buttons do.
//!
//! The ⌗ button beside the rotate buttons opens the crop mode
//! ([`crate::crop_mode`]) on a photo: the header keeps only its title and
//! the window's buttons, and ← and → stay on the photo until Apply,
//! Enter, Cancel or Esc; the Edit card, if open, comes back after. The
//! card's Red-eye opens the red-eye mode ([`crate::red_eye_mode`]) the
//! same way.
//!
//! A video plays as it is shown, under its controls, which come and go
//! with the header ([`crate::video_player`]); leaving it stops it. A
//! Motion Photo plays its clip over the photo from its badge, Space, or
//! while the photo is pressed and held ([`crate::motion_photo`]).
//!
//! An item whose original is missing shows where it was expected instead
//! of a picture ([`MissingOriginal`]); a slideshow skips it.
//!
//! The header's Slideshow, or F5, plays the items full screen from the one
//! shown ([`crate::slideshow`]); it can also open straight into one. Each
//! picture stays [`slideshow::INTERVAL`], then cross-fades into the next
//! once that is decoded; the end loops to the start. The pointer brings up
//! the slideshow's controls instead of the header and filmstrip; Space
//! pauses, ← and → move, and Esc ends it, back to the viewer or, if it
//! opened straight into the slideshow, to where it was opened from.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::{gdk, gio, glib, graphene, prelude::*};

use crate::{
    crop_mode::{self, Closed, CropMode},
    edit_card::EditCard,
    faces_mode::FacesMode,
    format, frame_profile,
    glass::{GlassFrame, Pane},
    header::{
        HEADER_HEIGHT, RotateButtons, bar, icon_button, set_icon_label, view_controls,
        window_controls,
    },
    header_actions::{self, HeaderActions, HeaderItem},
    item_facts::ItemFacts,
    layout::TileStyle,
    missing_original::MissingOriginal,
    motion_photo::{self, MotionPhoto},
    notifications::Notifications,
    people_pages::PeopleContext,
    picture_view::{PictureView, notch_scroller, wheel_notches, whole_notches},
    red_eye_mode::RedEyeMode,
    screen_copy::screen_copy_job,
    selection_actions::{self, Action},
    share::{Share, ShareMenu},
    shortcuts::{self, Command, Scope},
    slideshow::{self, Controls, Slideshow},
    source::{
        Colours, Crop, ItemId, LibrarySource, LocalDateTime, LocalFuture, MediaKind, NoThumbnail,
        PhotoEditor, PlaceMap, StoredEye, TimelineItem, Turn,
    },
    thumbnails::{self, ThumbnailCache},
    tile::Tile,
    timeline_view::TimelineView,
    video_player::VideoPlayback,
};

/// What the viewer says in place of "Faces in this photo" while People
/// is off.
const PEOPLE_OFF: &str = "People is off. Turn it on in Settings to see the faces in a photo.";
/// How long the header stays without pointer movement.
const HEADER_IDLE: Duration = Duration::from_secs(1);

/// How near the bottom edge the pointer brings up the filmstrip.
const FILMSTRIP_ZONE: f64 = 120.0;

/// A filmstrip thumbnail's size, as in the mockup.
const SLOT_WIDTH: i32 = 58;
const SLOT_HEIGHT: i32 = 44;
const SLOT_GAP: i32 = 4;

/// At most this many thumbnails in the filmstrip, the item in the middle.
const MAX_SLOTS: usize = 21;

/// The thumbnail shown until the full picture is decoded: the largest.
const PREVIEW_EDGE: u32 = 512;

/// The long edge of the Edit card's previews when the screen's size is
/// not known.
const EDIT_EDGE: u32 = 2048;

/// A video's controls, above the filmstrip: they do not move when it
/// comes up.
const VIDEO_CONTROLS_MARGIN: i32 = 84;

/// The radii of the frosted panes, as their CSS draws them.
const FILMSTRIP_RADIUS: f32 = 12.0;
const INSPECTOR_RADIUS: f32 = 14.0;
const PILL_RADIUS: f32 = 16.0;

/// The inspector's width, and its distance from the window's edges.
const INSPECTOR_WIDTH: i32 = 300;
const PANE_MARGIN: i32 = 8;

/// Memory for the viewer's own thumbnails: the filmstrip's and the
/// neighbours' previews.
const THUMBNAIL_BUDGET: usize = 48 * 1024 * 1024;

/// What the filmstrip shows.
struct Filmstrip {
    widget: gtk::Box,
    slots: Vec<Tile>,
    /// How many slots are in use, an odd number, the item in the middle.
    count: usize,
}

/// How the viewer opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// On the item, to look through the items.
    Item,
    /// In the faces mode; leaving it closes the viewer.
    Faces,
    /// Playing a slideshow; ending it closes the viewer.
    Slideshow,
}

/// Alt + scroll over the photo turns it while `editing`, the Edit card
/// open: a quarter turn for each whole notch, right downwards, by the
/// header's `left` and `right` buttons, which it clicks; `pending` keeps
/// the fraction of a notch a touchpad leaves.
pub(crate) fn turn_by_notches(
    left: &gtk::Button,
    right: &gtk::Button,
    pending: &Cell<f64>,
    editing: bool,
    held: gdk::ModifierType,
    notches: f64,
) -> glib::Propagation {
    if !editing
        || held & gtk::accelerator_get_default_mod_mask() != gdk::ModifierType::ALT_MASK
        || !right.is_sensitive()
    {
        pending.set(0.0);
        return glib::Propagation::Proceed;
    }
    let whole = whole_notches(pending, notches);
    let button = if whole > 0.0 { right } else { left };
    for _ in 0..whole.abs() as u32 {
        button.emit_clicked();
    }
    glib::Propagation::Stop
}

/// An item's picture at full resolution, and its copy no larger than the
/// screen, if it is larger.
#[derive(Clone)]
struct Decoded {
    full: gdk::Texture,
    screen: Option<gdk::Texture>,
}

/// What a step to another item still has to report under --profile.
struct Pending {
    started: Instant,
    what: &'static str,
}

#[derive(Default)]
struct State {
    open: bool,
    items: Vec<TimelineItem>,
    index: usize,
    /// The way the last step went: +1 or -1.
    direction: isize,
    /// The timeline the viewer was opened from, to close back to it.
    origin: Option<glib::WeakRef<TimelineView>>,
    /// Opened straight into the faces mode: leaving it closes the viewer.
    faces_only: bool,
    /// Full pictures of the item and its neighbours.
    pictures: HashMap<ItemId, Decoded>,
    decoding: HashMap<ItemId, glib::JoinHandle<()>>,
    thumbnail_requests: HashMap<(ItemId, u32), glib::JoinHandle<()>>,
    details: Option<glib::JoinHandle<()>>,
    hide_header: Option<glib::SourceId>,
    /// A popover hangs from the header: it stays shown until it closes.
    header_held: bool,
    /// Tab came after the pointer last moved: the header, while it holds
    /// the focus, holds the keyboard's, not a click's.
    tabbed: bool,
    pointer: Option<(f64, f64)>,
    /// The full picture of the item is still to be reported.
    pending: Option<Pending>,
    /// The slideshow playing, if one is.
    slideshow: Option<Slideshow>,
    /// The items whose original is missing, with where it was expected.
    missing: HashMap<ItemId, PathBuf>,
    /// The item shown was just rotated: its next thumbnail replaces the
    /// picture's, unless the full picture came first, and the fill.
    turned: Option<ItemId>,
}

impl State {
    /// The index `delta` items away from the item shown, if there is one
    /// there; a slideshow loops, so there always is, unless the item is
    /// alone or every other original is missing: it skips the items whose
    /// original is.
    fn neighbour(&self, delta: isize) -> Option<usize> {
        let count = self.items.len();
        if self.slideshow.is_some() && count > 0 {
            // A lone item is not its own neighbour.
            return (1..count as isize).find_map(|step| {
                let index = (self.index as isize + delta * step).rem_euclid(count as isize);
                let index = index as usize;
                (!self.missing.contains_key(&self.items[index].id)).then_some(index)
            });
        }
        self.index
            .checked_add_signed(delta)
            .filter(|index| *index < count)
    }
}

/// Called with the item shown.
type ItemCallback = Box<dyn Fn(TimelineItem)>;

pub struct Viewer {
    /// The viewer, to lay over the window's content; hidden while closed.
    pub widget: GlassFrame,
    source: Rc<dyn LibrarySource>,
    picture: PictureView,
    header: gtk::WindowHandle,
    title: gtk::Label,
    faces_button: gtk::ToggleButton,
    /// In its place while People is off: says so.
    faces_off: gtk::Button,
    info_button: gtk::ToggleButton,
    /// Rotate the photo shown.
    rotate: RotateButtons,
    /// Whether the items shown may be rotated: not in the Trash.
    rotatable: Cell<bool>,
    /// Rotates an item.
    rotate_item: RefCell<Option<RotateItem>>,
    /// Marks the item shown as a favourite, or not.
    heart: gtk::Button,
    /// Opens the Edit card, and the card.
    edit_button: gtk::Button,
    edit_card: Rc<EditCard>,
    /// The crop mode, and what the header hides while it is open.
    crop_mode: Rc<CropMode>,
    red_eye_mode: Rc<RedEyeMode>,
    back_button: gtk::Button,
    header_actions: HeaderActions,
    header_controls: gtk::Box,
    filmstrip: RefCell<Filmstrip>,
    inspector: gtk::Box,
    facts: ItemFacts,
    hint: gtk::Label,
    video: Rc<VideoPlayback>,
    /// A Motion Photo's badge and clip.
    motion: Rc<MotionPhoto>,
    /// Starts a slideshow from the item shown.
    slideshow_button: gtk::Button,
    controls: Controls,
    /// In place of a picture whose original is missing.
    missing: MissingOriginal,
    notifications: Notifications,
    faces: Option<Rc<FacesMode>>,
    /// Whether People is on.
    people_on: Cell<bool>,
    thumbnails: RefCell<ThumbnailCache>,
    state: RefCell<State>,
    /// Called as the viewer starts closing.
    closing: RefCell<Option<Box<dyn Fn()>>>,
    /// Goes back one level: Esc and the back button.
    back: RefCell<Option<Box<dyn Fn()>>>,
    /// Opens "Change date…" for the item shown.
    change_date: RefCell<Option<ItemCallback>>,
    /// The header's Share menu, and whether the items shown may be
    /// shared: not in the Trash.
    share: ShareMenu,
    shareable: Cell<bool>,
    /// Shares the item shown.
    share_item: RefCell<Option<ShareItem>>,
    /// The header's Add menu's button, and what its entries do.
    add_button: gtk::Button,
    add_item: RefCell<Option<AddItem>>,
    /// What a drag of the picture offers for the item shown.
    drag_item: RefCell<Option<DragItem>>,
    /// Marks an item as a favourite, or not.
    favourite: RefCell<Option<FavouriteCallback>>,
}

/// Shares an item as asked.
type ShareItem = Box<dyn Fn(TimelineItem, Share)>;

/// What a drag offers for an item, if anything.
type DragItem = Box<dyn Fn(TimelineItem) -> Option<gdk::ContentProvider>>;

/// Marks an item as a favourite, or no longer.
type FavouriteCallback = Box<dyn Fn(ItemId, bool)>;

/// Opens the chooser `action` asks for, adding an item to an album or
/// giving it a tag, under the anchor given: the chooser, open.
type AddItem = Box<dyn Fn(TimelineItem, Action, &gtk::Widget) -> Option<gtk::Popover>>;

/// The action group of the viewer's Add menu.
const ADD_GROUP: &str = "viewer-add";

/// Rotates an item a quarter turn.
type RotateItem = Box<dyn Fn(TimelineItem, Turn)>;

fn toggle(icon: &str, tooltip: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::new();
    button.set_icon_name(icon);
    set_icon_label(&button, tooltip);
    button.add_css_class("flat");
    button.set_valign(gtk::Align::Center);
    button.set_focus_on_click(false);
    button
}

impl Viewer {
    pub fn new(
        source: Rc<dyn LibrarySource>,
        people: Option<&Rc<PeopleContext>>,
        notifications: &Notifications,
    ) -> Rc<Self> {
        let picture = PictureView::default();

        let back = icon_button("go-previous-symbolic", "Back");
        back.set_focus_on_click(false);
        let title = gtk::Label::new(None);
        title.add_css_class("header-title");
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        // A screen reader names the picture as the header titles it.
        picture.update_relation(&[gtk::accessible::Relation::LabelledBy(&[title.upcast_ref()])]);
        let faces_button = toggle("auth-face-symbolic", "Faces in this photo");
        faces_button.set_visible(false);
        let faces_off = icon_button("auth-face-symbolic", PEOPLE_OFF);
        faces_off.add_css_class("feature-off");
        faces_off.set_focus_on_click(false);
        faces_off.set_visible(false);
        let info_button = toggle("help-about-symbolic", "Information");
        let rotate = RotateButtons::default();
        // The fingers' and the wheel's turns, which the shortcuts' window
        // cannot list.
        for (button, text, command) in [
            (&rotate.left, "Rotate left", Command::RotateLeft),
            (&rotate.right, "Rotate right", Command::RotateRight),
        ] {
            button.set_tooltip_text(Some(&format!(
                "{}, or turn two fingers on the picture – Alt+scroll while editing",
                shortcuts::with_key(text, command)
            )));
        }
        let controls = view_controls();
        controls.append(&info_button);
        let header_controls = controls.clone();
        let heart = gtk::Button::from_icon_name("glister-heart-outline-symbolic");
        heart.add_css_class("flat");
        heart.set_focus_on_click(false);
        let change_date =
            crate::header_actions::icon_button("x-office-calendar-symbolic", "Change date…");
        change_date.set_focus_on_click(false);
        let slideshow_button =
            crate::header_actions::icon_button("media-playback-start-symbolic", "Slideshow");
        slideshow_button.set_tooltip_text(Some("Slideshow (F5)"));
        slideshow_button.set_focus_on_click(false);
        let edit_button = crate::header_actions::icon_button("document-edit-symbolic", "Edit");
        edit_button.set_tooltip_text(Some(&shortcuts::with_key("Edit", Command::Edit)));
        edit_button.set_focus_on_click(false);
        let share = ShareMenu::default();
        let add_button = selection_actions::add_button();
        add_button.set_focus_on_click(false);
        let actions = HeaderActions::default();
        // As the selection's in the grid: rotate and crop, the faces,
        // then the heart.
        actions.set_items(vec![
            HeaderItem::Pinned(rotate.widget.clone().upcast()),
            HeaderItem::Pinned(faces_button.clone().upcast()),
            HeaderItem::Pinned(faces_off.clone().upcast()),
            HeaderItem::Pinned(heart.clone().upcast()),
            HeaderItem::Group(header_actions::linked(&[
                &edit_button,
                &change_date,
                &share.button,
                &add_button,
            ])),
            HeaderItem::Button(slideshow_button.clone()),
        ]);
        let header = bar(
            &[
                window_controls(gtk::PackType::Start).upcast_ref(),
                back.upcast_ref(),
                title.upcast_ref(),
            ],
            &actions,
            &[
                controls.upcast_ref(),
                window_controls(gtk::PackType::End).upcast_ref(),
            ],
        );

        let strip = gtk::Box::new(gtk::Orientation::Horizontal, SLOT_GAP);
        strip.add_css_class("filmstrip");
        strip.set_halign(gtk::Align::Center);
        strip.set_valign(gtk::Align::End);
        strip.set_margin_bottom(14);
        strip.set_visible(false);

        let facts = ItemFacts::new();
        let inspector = gtk::Box::new(gtk::Orientation::Vertical, 0);
        inspector.add_css_class("viewer-inspector");
        inspector.append(&facts.widget);
        inspector.set_size_request(INSPECTOR_WIDTH, -1);
        inspector.set_halign(gtk::Align::End);
        inspector.set_valign(gtk::Align::Start);
        inspector.set_margin_top(HEADER_HEIGHT + PANE_MARGIN);
        inspector.set_margin_end(PANE_MARGIN);
        inspector.set_visible(false);

        let hint = gtk::Label::new(Some(
            "Click a face to correct it. Drag across a face Glister missed to add it.",
        ));
        hint.add_css_class("viewer-pill");
        hint.set_wrap(true);
        hint.set_justify(gtk::Justification::Center);
        hint.set_halign(gtk::Align::Center);
        hint.set_valign(gtk::Align::End);
        hint.set_margin_bottom(24);
        hint.set_can_target(false);
        hint.set_visible(false);

        let video = VideoPlayback::new(Rc::clone(&source), &picture, notifications);
        video.widget.set_margin_bottom(VIDEO_CONTROLS_MARGIN);
        // Where a video's controls would be: a photo has none.
        let motion = MotionPhoto::new(Rc::clone(&source), &picture, notifications);
        motion.widget.set_margin_bottom(VIDEO_CONTROLS_MARGIN);

        let controls = Controls::default();
        let edit_card = EditCard::new(&picture, notifications);
        let crop_mode = CropMode::new(&picture, notifications);
        let red_eye_mode = RedEyeMode::new(&picture, notifications);

        let widget = GlassFrame::new(&picture);
        widget.add_css_class("viewer");
        widget.add_pane(&header, Pane::Frosted { corner_radius: 0.0 });
        // Under the other panes, which may cover it in a narrow window.
        let missing = MissingOriginal::default();
        widget.add_pane(
            &missing.widget,
            Pane::Frosted {
                corner_radius: INSPECTOR_RADIUS,
            },
        );
        for (pane, radius) in [
            (strip.upcast_ref::<gtk::Widget>(), FILMSTRIP_RADIUS),
            (inspector.upcast_ref(), INSPECTOR_RADIUS),
            (hint.upcast_ref(), PILL_RADIUS),
            (video.widget.upcast_ref(), slideshow::CONTROLS_RADIUS),
            (motion.widget.upcast_ref(), motion_photo::BADGE_RADIUS),
            (controls.widget.upcast_ref(), slideshow::CONTROLS_RADIUS),
            (edit_card.widget.upcast_ref(), INSPECTOR_RADIUS),
        ] {
            widget.add_pane(
                pane,
                Pane::Frosted {
                    corner_radius: radius,
                },
            );
        }
        // Over every other pane but their bars, below the header.
        for (area, bar) in [
            (&crop_mode.area, &crop_mode.bar),
            (&red_eye_mode.area, &red_eye_mode.bar),
        ] {
            widget.add_pane(area, Pane::Clear);
            widget.add_pane(
                bar,
                Pane::Frosted {
                    corner_radius: crop_mode::BAR_RADIUS,
                },
            );
        }
        widget.set_visible(false);

        let viewer = Rc::new(Self {
            widget,
            source,
            faces: people.map(|context| FacesMode::new(context, &picture)),
            picture,
            header,
            title,
            faces_button,
            faces_off,
            info_button,
            rotate,
            rotatable: Cell::new(true),
            rotate_item: RefCell::default(),
            heart,
            edit_button,
            edit_card,
            crop_mode,
            red_eye_mode,
            back_button: back.clone(),
            header_actions: actions,
            header_controls,
            filmstrip: RefCell::new(Filmstrip {
                widget: strip,
                slots: Vec::new(),
                count: 0,
            }),
            inspector,
            facts,
            hint,
            video,
            motion,
            slideshow_button,
            controls,
            missing,
            notifications: notifications.clone(),
            people_on: Cell::new(false),
            thumbnails: RefCell::new(ThumbnailCache::with_budget(THUMBNAIL_BUDGET)),
            state: RefCell::default(),
            closing: RefCell::default(),
            back: RefCell::default(),
            change_date: RefCell::default(),
            share,
            shareable: Cell::new(true),
            share_item: RefCell::default(),
            add_button,
            add_item: RefCell::default(),
            drag_item: RefCell::default(),
            favourite: RefCell::default(),
        });
        viewer.connect_sharing();
        viewer.connect_adding();
        viewer.connect_controls(&back);
        viewer.connect_editing();
        viewer.connect_cropping();
        let weak = Rc::downgrade(&viewer);
        viewer.rotate.connect_clicked(move |turn| {
            if let Some(viewer) = weak.upgrade()
                && let Some(item) = viewer.to_rotate()
                && let Some(rotate) = viewer.rotate_item.borrow().as_ref()
            {
                rotate(item, turn);
            }
        });
        // Before the picture pans.
        let pending = Rc::new(Cell::new(0.0));
        let scroll = notch_scroller(&pending);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&viewer);
        scroll.connect_scroll(move |scroll, _, dy| match weak.upgrade() {
            Some(viewer) => turn_by_notches(
                &viewer.rotate.left,
                &viewer.rotate.right,
                &pending,
                viewer.edit_card.item().is_some(),
                scroll.current_event_state(),
                wheel_notches(scroll, dy),
            ),
            None => glib::Propagation::Proceed,
        });
        viewer.picture.add_controller(scroll);
        let weak = Rc::downgrade(&viewer);
        viewer.picture.connect_turn(move |turns| {
            weak.upgrade()
                .is_some_and(|viewer| viewer.turn_by_fingers(turns))
        });
        let weak = Rc::downgrade(&viewer);
        change_date.connect_clicked(move |_| {
            if let Some(viewer) = weak.upgrade()
                && let Some(item) = viewer.current()
                && let Some(change_date) = viewer.change_date.borrow().as_ref()
            {
                change_date(item);
            }
        });
        viewer
    }

    /// `callback` runs as the viewer starts closing.
    pub fn connect_closing(&self, callback: impl Fn() + 'static) {
        self.closing.replace(Some(Box::new(callback)));
    }

    /// `callback` goes back one level, as Esc does.
    pub fn connect_back(&self, callback: impl Fn() + 'static) {
        self.back.replace(Some(Box::new(callback)));
    }

    /// `callback` opens "Change date…" for the item shown.
    pub fn connect_change_date(&self, callback: impl Fn(TimelineItem) + 'static) {
        self.change_date.replace(Some(Box::new(callback)));
    }

    /// `callback` shares the item shown, as its Share menu or a shortcut
    /// asks.
    pub fn connect_share(&self, callback: impl Fn(TimelineItem, Share) + 'static) {
        self.share_item.replace(Some(Box::new(callback)));
    }

    /// `callback` gives what a drag of the picture offers for the item
    /// shown, as it is shown.
    pub fn connect_drag(
        &self,
        callback: impl Fn(TimelineItem) -> Option<gdk::ContentProvider> + 'static,
    ) {
        self.drag_item.replace(Some(Box::new(callback)));
    }

    /// Wires the Share menu and the picture's drag to the item shown; the
    /// menu keeps the header up while open.
    fn connect_sharing(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.share.connect(move |share| {
            if let Some(viewer) = weak.upgrade()
                && let Some(item) = viewer.shown()
                && let Some(share_item) = viewer.share_item.borrow().as_ref()
            {
                share_item(item, share);
            }
        });
        let weak = Rc::downgrade(self);
        self.share.button.connect_clicked(move |_| {
            if let Some(viewer) = weak.upgrade() {
                let menu = viewer.share.popup();
                viewer.keep_header_while(menu.upcast_ref());
            }
        });
        let weak = Rc::downgrade(self);
        self.picture.set_drag_content(move || {
            let viewer = weak.upgrade()?;
            let item = viewer
                .shown()
                .filter(|_| viewer.share.applies(Share::Copy))?;
            viewer.drag_item.borrow().as_ref()?(item)
        });
    }

    /// `callback` opens the chooser the Add menu's `action` asks for, for
    /// the item shown, under the anchor given, and returns it.
    pub fn connect_add(
        &self,
        callback: impl Fn(TimelineItem, Action, &gtk::Widget) -> Option<gtk::Popover> + 'static,
    ) {
        self.add_item.replace(Some(Box::new(callback)));
    }

    /// Wires the Add menu to the item shown; the menu, then the chooser
    /// it opens, keep the header up while open.
    fn connect_adding(self: &Rc<Self>) {
        let group = gio::SimpleActionGroup::new();
        for action in Action::ALL.into_iter().filter(|action| action.adds()) {
            let simple = gio::SimpleAction::new(action.name(), None);
            let weak = Rc::downgrade(self);
            simple.connect_activate(move |_, _| {
                if let Some(viewer) = weak.upgrade() {
                    viewer.add(action);
                }
            });
            group.add_action(&simple);
        }
        let menu = selection_actions::add_menu(ADD_GROUP);
        let weak = Rc::downgrade(self);
        self.add_button.connect_clicked(move |button| {
            if let Some(viewer) = weak.upgrade() {
                let popover = crate::share::popup_menu(menu.upcast_ref(), button);
                popover.insert_action_group(ADD_GROUP, Some(&group));
                viewer.keep_header_while(popover.upcast_ref());
            }
        });
    }

    /// Opens the chooser `action` asks for, for the item shown.
    fn add(self: &Rc<Self>, action: Action) {
        let Some(item) = self.shown() else {
            return;
        };
        let anchor = header_actions::anchor(&self.add_button);
        let chooser = self
            .add_item
            .borrow()
            .as_ref()
            .and_then(|add| add(item, action, &anchor));
        if let Some(chooser) = chooser {
            self.keep_header_while(&chooser);
        }
    }

    /// Whether the header offers to add the items shown to an album or a
    /// tag: not in the Trash.
    pub fn allow_adding(&self, allowed: bool) {
        self.add_button.set_visible(allowed);
    }

    /// Whether the items shown may be shared: not in the Trash.
    pub fn allow_sharing(&self, allowed: bool) {
        self.shareable.set(allowed);
    }

    /// Shares the item shown as `share` says, if it applies: for
    /// shortcuts. Whether it did.
    pub fn share(&self, share: Share) -> bool {
        self.is_open() && self.share.activate(share)
    }

    /// `callback` marks an item as a favourite, or not: the heart and
    /// Ctrl+D ask for it.
    pub fn connect_favourite(&self, callback: impl Fn(ItemId, bool) + 'static) {
        self.favourite.replace(Some(Box::new(callback)));
    }

    /// Sets what rotates an item: the header's two buttons call it with
    /// the photo shown.
    pub fn connect_rotate(&self, callback: impl Fn(TimelineItem, Turn) + 'static) {
        self.rotate_item.replace(Some(Box::new(callback)));
    }

    /// Whether the items shown may be rotated: not in the Trash.
    pub fn allow_rotating(&self, allowed: bool) {
        self.rotatable.set(allowed);
    }

    /// The photo or video shown, if it may be rotated: not one whose
    /// original is missing.
    pub fn to_rotate(&self) -> Option<TimelineItem> {
        if self.mode_item().is_some() {
            return None;
        }
        let state = self.state.borrow();
        state
            .items
            .get(state.index)
            .filter(|item| {
                state.open && self.rotatable.get() && !state.missing.contains_key(&item.id)
            })
            .cloned()
    }

    /// Two fingers turning on the picture ask for `turns` quarter turns,
    /// to the right when positive: the header's buttons, clicked, as
    /// Ctrl+R and Shift+Ctrl+R do. Whether the item shown may be turned:
    /// not in the crop or the red-eye mode, whose picture it is then.
    fn turn_by_fingers(&self, turns: i32) -> bool {
        if self.to_rotate().is_none() || !self.rotate.right.is_sensitive() {
            return false;
        }
        let button = if turns > 0 {
            &self.rotate.right
        } else {
            &self.rotate.left
        };
        for _ in 0..turns.abs() {
            button.emit_clicked();
        }
        glister_profiler::profile!("viewer: {turns} quarter turns by two fingers");
        true
    }

    /// Sets what stores a photo's colours and what clears its edits, as
    /// the Edit card asks: each is one step to undo.
    pub fn connect_edit(
        &self,
        store: impl Fn(ItemId, Colours) + 'static,
        revert: impl Fn(ItemId) + 'static,
    ) {
        self.edit_card.connect_store(store);
        self.edit_card.connect_revert(revert);
    }

    /// Stores what the Edit card shows and has not stored yet, before an
    /// undo.
    pub fn store_edits(&self) {
        self.edit_card.flush();
    }

    /// Opens the Edit card on the photo shown, or the trim row under the
    /// video shown, or closes it. Whether the item may be edited.
    pub fn toggle_editing(self: &Rc<Self>) -> bool {
        // As the header's Edit, hidden then: its key waits too.
        if self.mode_item().is_some() || self.state.borrow().slideshow.is_some() {
            return false;
        }
        if self.edit_card.item().is_some() {
            self.edit_card.close();
            return true;
        }
        match self.to_rotate() {
            Some(item) if matches!(item.kind, MediaKind::Video { .. }) => {
                let open = self.video.toggle_trim();
                self.show_header();
                open
            }
            _ => self.edit_shown(),
        }
    }

    /// Sets what hears a video trimmed: the video, the file it was
    /// trimmed on and what it keeps.
    pub fn connect_trim(&self, trimmed: impl Fn(ItemId, PathBuf, Range<Duration>) + 'static) {
        self.video.connect_trim(trimmed);
    }

    /// Opens the Edit card on the photo shown, if it may be edited, as it
    /// may be rotated: whether it was.
    fn edit_shown(self: &Rc<Self>) -> bool {
        let Some(item) = self
            .to_rotate()
            .filter(|item| item.kind == MediaKind::Photo)
        else {
            return false;
        };
        if self.edit_card.item() == Some(item.id) {
            return true;
        }
        self.faces_button.set_active(false);
        self.set_filmstrip(false);
        self.edit_card
            .open(item.id, self.source.edit(item.id, self.edit_edge()));
        true
    }

    /// The long edge of the pictures an edit shows: the screen's.
    fn edit_edge(&self) -> u32 {
        self.picture
            .screen_size()
            .map_or(EDIT_EDGE, |(width, height)| width.max(height))
    }

    /// Sets what stores a photo's straightening and crop, as the crop
    /// mode applies them: one step to undo.
    pub fn connect_crop(&self, apply: impl Fn(ItemId, Crop) + 'static) {
        self.crop_mode.connect_apply(apply);
    }

    /// Opens the crop mode on the photo shown, if it may be edited, as it
    /// may be rotated: whether it is open.
    pub fn crop_shown(self: &Rc<Self>) -> bool {
        if self.crop_mode.item().is_some() {
            return true;
        }
        let Some(item) = self.to_rotate() else {
            return false;
        };
        let editor = self.mode_editor(item.id);
        self.enter_mode("Crop and straighten");
        self.crop_mode.open(item.id, editor);
        true
    }

    /// Auto's key: in the crop mode, its Auto; else what Auto proposes
    /// for the photo shown is stored at once, through the mode, which
    /// opens for it and closes. Whether there was a photo to crop.
    pub fn auto_crop(self: &Rc<Self>) -> bool {
        let in_mode = self.crop_mode.item().is_some();
        let photo = in_mode
            || self
                .to_rotate()
                .is_some_and(|item| item.kind == MediaKind::Photo);
        if !photo || self.state.borrow().slideshow.is_some() || !self.crop_shown() {
            return false;
        }
        if in_mode {
            self.crop_mode.auto();
        } else {
            self.crop_mode.auto_and_apply();
        }
        true
    }

    /// Sets what stores a photo's red-eye fixes, as the red-eye mode
    /// applies them: one step to undo.
    pub fn connect_red_eyes(&self, apply: impl Fn(ItemId, Vec<StoredEye>) + 'static) {
        self.red_eye_mode.connect_apply(apply);
    }

    /// Opens the red-eye mode on the photo shown, if it may be edited:
    /// whether it is open.
    fn red_eye_shown(self: &Rc<Self>) -> bool {
        if self.red_eye_mode.item().is_some() {
            return true;
        }
        let Some(item) = self.to_rotate() else {
            return false;
        };
        let editor = self.mode_editor(item.id);
        self.enter_mode("Red-eye");
        self.red_eye_mode.open(item.id, editor);
        true
    }

    /// The photo the crop or the red-eye mode is open on.
    fn mode_item(&self) -> Option<ItemId> {
        self.crop_mode.item().or_else(|| self.red_eye_mode.item())
    }

    /// Closes the crop or the red-eye mode, leaving the photo as it was.
    fn cancel_mode(&self) {
        self.crop_mode.cancel();
        self.red_eye_mode.cancel();
    }

    /// The editor of the photo `id`, for a mode: the Edit card's, decoded
    /// already, once what it shows is stored.
    fn mode_editor(&self, id: ItemId) -> LocalFuture<Result<Rc<dyn PhotoEditor>, String>> {
        self.edit_card.flush();
        match self
            .edit_card
            .editor()
            .filter(|_| self.edit_card.item() == Some(id))
        {
            Some(editor) => Box::pin(std::future::ready(Ok(editor))),
            None => self.source.edit(id, self.edit_edge()),
        }
    }

    /// A mode opens: it alone shows over the photo, and the header keeps
    /// only its `title` and the window's buttons.
    fn enter_mode(self: &Rc<Self>, title: &str) {
        self.edit_card.widget.set_visible(false);
        self.faces_button.set_active(false);
        self.info_button.set_active(false);
        self.set_filmstrip(false);
        self.motion.reveal(false);
        self.set_mode_header(Some(title));
    }

    /// The header keeps only `title`, if any, and the window's buttons
    /// while a mode is open.
    fn set_mode_header(&self, title: Option<&str>) {
        for widget in [
            self.back_button.upcast_ref::<gtk::Widget>(),
            self.header_actions.upcast_ref(),
            self.header_controls.upcast_ref(),
        ] {
            widget.set_visible(title.is_none());
        }
        if let Some(title) = title {
            self.title.set_label(title);
        } else if let Some(item) = self.current() {
            self.show_title(&item);
        }
    }

    fn connect_cropping(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.rotate.connect_crop(move || {
            if let Some(viewer) = weak.upgrade() {
                viewer.crop_shown();
            }
        });
        let weak = Rc::downgrade(self);
        self.crop_mode.connect_closed(move |id, closed| {
            if let Some(viewer) = weak.upgrade() {
                viewer.mode_closed(id, closed);
            }
        });
        let weak = Rc::downgrade(self);
        self.red_eye_mode.connect_closed(move |id, closed| {
            if let Some(viewer) = weak.upgrade() {
                viewer.mode_closed(id, closed);
            }
        });
        let weak = Rc::downgrade(self);
        self.edit_card.connect_red_eye(move || {
            if let Some(viewer) = weak.upgrade() {
                viewer.red_eye_shown();
            }
        });
        // Enter applies, unless a control of the bar takes it.
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            if matches!(
                key,
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
            ) && !modifiers.intersects(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SHIFT_MASK,
            ) && let Some(viewer) = weak.upgrade()
            {
                if viewer.crop_mode.item().is_some() {
                    viewer.crop_mode.apply();
                    return glib::Propagation::Stop;
                }
                if viewer.red_eye_mode.item().is_some() {
                    viewer.red_eye_mode.apply();
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        self.widget.add_controller(keys);
    }

    /// The crop or the red-eye mode closed on the photo `id`: the viewer
    /// shows it as applied, or as it was, and the Edit card comes back if
    /// it was open.
    fn mode_closed(self: &Rc<Self>, id: ItemId, closed: Closed) {
        self.set_mode_header(None);
        if !self.is_open() || self.current().is_none_or(|item| item.id != id) {
            return;
        }
        // The keys go to the viewer again, not to a header button.
        self.picture.grab_focus();
        let editing = self.edit_card.item() == Some(id);
        self.edit_card.widget.set_visible(editing);
        match closed.picture {
            // Until the photo is rendered cropped, as the library now has it.
            Some(picture) => {
                let aspect = picture.width() as f32 / picture.height().max(1) as f32;
                if let Some(item) = self
                    .state
                    .borrow_mut()
                    .items
                    .iter_mut()
                    .find(|item| item.id == id)
                {
                    item.aspect_ratio = aspect;
                }
                self.picture.set_aspect(aspect);
                self.picture.sharpen(picture, None);
                if let Some(item) = self.current() {
                    self.show_kind(&item);
                }
            }
            None => {
                self.show_current(
                    Instant::now(),
                    "viewer: mode closed, full resolution",
                    false,
                );
                if editing && !closed.applied {
                    self.edit_card.refresh();
                }
            }
        }
        self.show_header();
    }

    fn connect_editing(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.edit_button.connect_clicked(move |_| {
            if let Some(viewer) = weak.upgrade() {
                viewer.toggle_editing();
            }
        });
        let weak = Rc::downgrade(self);
        self.edit_card.connect_closed(move |id| {
            if let Some(viewer) = weak.upgrade() {
                viewer.redraw(&HashSet::from([id]), "viewer: edited, full resolution");
            }
        });
    }

    /// The photos `ids` were edited: the viewer shows them with their
    /// edits, and the Edit card the edits of its photo; its own
    /// (`by_card`) only while it has no change of its own waiting, as
    /// when it opened before they were stored.
    pub fn edited(self: &Rc<Self>, ids: &HashSet<ItemId>, by_card: bool) {
        if !self.is_open() {
            return;
        }
        if self.edit_card.item().is_some_and(|id| ids.contains(&id)) {
            self.edit_card.reload(by_card);
        }
        if self.crop_mode.item().is_some_and(|id| ids.contains(&id)) {
            self.crop_mode.refresh();
        }
        if self.red_eye_mode.item().is_some_and(|id| ids.contains(&id)) {
            self.red_eye_mode.refresh();
        }
        self.redraw(ids, "viewer: edited, full resolution");
    }

    /// The photos and videos `ids` were rotated: the viewer shows them
    /// turned. The picture shown stays until its turned one is decoded,
    /// then is fitted afresh; a video shown plays again, from its new
    /// file. The Edit card opens again on its photo, turned. The crop or
    /// red-eye mode closes: it maps the photo as it was turned.
    pub fn turned(self: &Rc<Self>, ids: &HashSet<ItemId>) {
        if self.mode_item().is_some_and(|id| ids.contains(&id)) {
            self.cancel_mode();
        }
        {
            let mut state = self.state.borrow_mut();
            if !state.open {
                return;
            }
            for item in &mut state.items {
                if ids.contains(&item.id) {
                    item.aspect_ratio = 1.0 / item.aspect_ratio.max(f32::MIN_POSITIVE);
                }
            }
        }
        if self.edit_card.item().is_some_and(|id| ids.contains(&id)) {
            self.edit_card.close();
            self.edit_shown();
        }
        self.redraw(ids, "viewer: rotated, full resolution");
        self.replay(ids);
    }

    /// The files of the videos `ids` were written again, edited: their
    /// posters are made again, and the one shown plays its new file.
    pub fn replaced(self: &Rc<Self>, ids: &HashSet<ItemId>) {
        if !self.is_open() {
            return;
        }
        self.redraw(ids, "viewer: replaced, full resolution");
        self.replay(ids);
    }

    /// The video shown, if among `ids`, plays again, from its file.
    fn replay(self: &Rc<Self>, ids: &HashSet<ItemId>) {
        let video = {
            let state = self.state.borrow();
            state
                .items
                .get(state.index)
                .filter(|item| {
                    ids.contains(&item.id) && matches!(item.kind, MediaKind::Video { .. })
                })
                .cloned()
        };
        if let Some(video) = video {
            self.video.stop();
            self.show_kind(&video);
        }
    }

    /// The pictures of `ids` changed: those decoded are made again, the
    /// picture shown first, unless the Edit card or the crop mode shows
    /// it; `what` is reported under --profile once it is.
    fn redraw(self: &Rc<Self>, ids: &HashSet<ItemId>, what: &'static str) {
        let shown = {
            let mut guard = self.state.borrow_mut();
            let state = &mut *guard;
            if !state.open {
                return;
            }
            // What was decoded, or is being, shows them as they were.
            state.pictures.retain(|id, _| !ids.contains(id));
            state.decoding.retain(|id, task| {
                let keep = !ids.contains(id);
                if !keep {
                    task.abort();
                }
                keep
            });
            state.thumbnail_requests.retain(|(id, _), task| {
                let keep = !ids.contains(id);
                if !keep {
                    task.abort();
                }
                keep
            });
            // The Edit card and the crop mode show their own previews.
            let shown = state
                .items
                .get(state.index)
                .filter(|item| ids.contains(&item.id) && !self.previews(item.id))
                .cloned();
            state.turned = shown.as_ref().map(|item| item.id);
            if shown.is_some() {
                state.pending = Some(Pending {
                    started: Instant::now(),
                    what,
                });
            }
            shown
        };
        self.thumbnails.borrow_mut().forget(|id| ids.contains(&id));
        let slots: Vec<(ItemId, u32)> = self
            .filmstrip
            .borrow()
            .slots
            .iter()
            .filter_map(|slot| Some((slot.id().filter(|id| ids.contains(id))?, slot.edge())))
            .collect();
        for (id, edge) in slots {
            self.request_thumbnail(id, edge);
        }
        let Some(item) = shown else {
            // A neighbour: decoded again ahead of the next step.
            self.prefetch();
            return;
        };
        self.request_thumbnail(item.id, PREVIEW_EDGE);
        self.decode(item.id);
        // A turned photo offers no Motion Photo clip.
        self.show_kind(&item);
        if self.faces_button.is_active()
            && let Some(faces) = &self.faces
        {
            faces.show(item.id);
        }
    }

    pub fn is_open(&self) -> bool {
        self.state.borrow().open
    }

    /// Whether the Edit card or the crop mode shows its own pictures of
    /// `id`.
    fn previews(&self, id: ItemId) -> bool {
        self.edit_card.item() == Some(id) || self.mode_item() == Some(id)
    }

    /// Asks to mark the item shown as a favourite, or no longer. Whether an
    /// item is shown.
    pub fn toggle_favourite(&self) -> bool {
        let Some(item) = self.current().filter(|_| self.is_open()) else {
            return false;
        };
        if let Some(favourite) = self.favourite.borrow().as_ref() {
            favourite(item.id, !item.favourite);
        }
        true
    }

    /// The item shown, while open.
    pub fn shown(&self) -> Option<TimelineItem> {
        self.current().filter(|_| self.is_open())
    }

    /// What "Add tag…" points at while the viewer is open: the ⓘ button,
    /// whose inspector shows the tags.
    pub fn tag_anchor(&self) -> gtk::Widget {
        self.info_button.clone().upcast()
    }

    /// Keeps the header shown while `popover`, which hangs from it, is
    /// open: hiding the header would take the popover's anchor away.
    pub fn keep_header_while(self: &Rc<Self>, popover: &gtk::Popover) {
        self.state.borrow_mut().header_held = true;
        self.show_header();
        let weak = Rc::downgrade(self);
        popover.connect_closed(move |_| {
            let Some(viewer) = weak.upgrade() else {
                return;
            };
            viewer.state.borrow_mut().header_held = false;
            if viewer.is_open() {
                viewer.show_header();
            }
        });
    }

    /// The tags of the items shown may have changed: the inspector reads
    /// its facts again.
    pub fn tags_changed(self: &Rc<Self>) {
        if self.is_open() {
            self.show_details();
        }
    }

    /// The items `ids` left the view the viewer shows (moved to the Trash,
    /// or out of it): in place of the item shown, it shows the next one,
    /// or the previous at the end, and it closes once none is left. A
    /// slideshow waiting for the next item's picture waits for the new
    /// next one's instead.
    pub fn remove(self: &Rc<Self>, ids: &HashSet<ItemId>) {
        if self.mode_item().is_some_and(|id| ids.contains(&id)) {
            self.cancel_mode();
        }
        let (shown_left, none_left, due) = {
            let mut state = self.state.borrow_mut();
            if !state.open {
                return;
            }
            let index = state.index;
            let before = state.items[..index.min(state.items.len())]
                .iter()
                .filter(|item| ids.contains(&item.id))
                .count();
            let shown_left = state
                .items
                .get(index)
                .is_some_and(|item| ids.contains(&item.id));
            state.items.retain(|item| !ids.contains(&item.id));
            state.index = (index - before).min(state.items.len().saturating_sub(1));
            let due = state
                .slideshow
                .as_ref()
                .is_some_and(|slideshow| slideshow.due);
            (shown_left, state.items.is_empty(), due)
        };
        if none_left {
            self.close();
        } else if shown_left {
            self.show_current(Instant::now(), "viewer: moved, full resolution", false);
        } else {
            self.bind_filmstrip();
            if due {
                // The interval is over already.
                self.advance();
            }
        }
    }

    /// The items `ids` are now favourites, or no longer.
    pub fn set_favourite(&self, ids: &HashSet<ItemId>, favourite: bool) {
        for item in &mut self.state.borrow_mut().items {
            if ids.contains(&item.id) {
                item.favourite = favourite;
            }
        }
        for slot in &self.filmstrip.borrow().slots {
            if slot.id().is_some_and(|id| ids.contains(&id)) {
                slot.set_favourite(favourite);
            }
        }
        if let Some(item) = self.current() {
            self.show_favourite(item.favourite);
        }
    }

    fn show_favourite(&self, favourite: bool) {
        let (icon, tooltip) = if favourite {
            (
                "glister-heart-filled-symbolic",
                "Remove from favourites (Ctrl+D)",
            )
        } else {
            (
                "glister-heart-outline-symbolic",
                "Add to favourites (Ctrl+D)",
            )
        };
        self.heart.set_icon_name(icon);
        set_icon_label(&self.heart, tooltip);
    }

    fn connect_controls(self: &Rc<Self>, back: &gtk::Button) {
        let weak = Rc::downgrade(self);
        back.connect_clicked(move |_| {
            if let Some(viewer) = weak.upgrade()
                && let Some(back) = viewer.back.borrow().as_ref()
            {
                back();
            }
        });
        let weak = Rc::downgrade(self);
        self.heart.connect_clicked(move |_| {
            if let Some(viewer) = weak.upgrade() {
                viewer.toggle_favourite();
            }
        });
        let weak = Rc::downgrade(self);
        self.slideshow_button.connect_clicked(move |_| {
            if let Some(viewer) = weak.upgrade() {
                viewer.start_slideshow();
            }
        });
        for (button, delta) in [(&self.controls.previous, -1), (&self.controls.next, 1)] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(viewer) = weak.upgrade() {
                    viewer.step(delta);
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.controls.pause.connect_clicked(move |_| {
            if let Some(viewer) = weak.upgrade() {
                viewer.toggle_pause();
            }
        });
        // Ends it as Esc does.
        let weak = Rc::downgrade(self);
        self.controls.close.connect_clicked(move |_| {
            if let Some(viewer) = weak.upgrade()
                && let Some(back) = viewer.back.borrow().as_ref()
            {
                back();
            }
        });
        let notifications = self.notifications.clone();
        self.faces_off
            .connect_clicked(move |_| notifications.show(PEOPLE_OFF));
        let weak = Rc::downgrade(self);
        self.faces_button.connect_toggled(move |button| {
            if let Some(viewer) = weak.upgrade() {
                viewer.set_faces(button.is_active());
            }
        });
        let weak = Rc::downgrade(self);
        self.info_button.connect_toggled(move |button| {
            if let Some(viewer) = weak.upgrade() {
                viewer.inspector.set_visible(button.is_active());
                viewer.show_details();
            }
        });
        if let Some(faces) = &self.faces {
            let faces = Rc::downgrade(faces);
            self.picture.connect_box_drawn(move |bounds| {
                if let Some(faces) = faces.upgrade() {
                    faces.drawn(bounds);
                }
            });
        }

        let weak = Rc::downgrade(self);
        let keys = shortcuts::controller(Scope::Viewer, move |command| {
            let Some(viewer) = weak.upgrade() else {
                return false;
            };
            let last = viewer.state.borrow().items.len().saturating_sub(1);
            match command {
                Command::Previous => viewer.step(-1),
                Command::Next => viewer.step(1),
                Command::First => viewer.go_to(0),
                Command::Last => viewer.go_to(last),
                Command::PlayPause => {
                    if viewer.state.borrow().slideshow.is_some() {
                        viewer.toggle_pause();
                    } else if !viewer.video.toggle() && !viewer.motion.toggle() {
                        return false;
                    }
                }
                // The window's and the timeline's own.
                _ => return false,
            }
            true
        });
        self.widget.add_controller(keys);

        // Tab shows the header before GTK moves the focus, so the keyboard
        // reaches its buttons once it has hidden.
        let tab = gtk::EventControllerKey::new();
        tab.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        tab.connect_key_pressed(move |_, key, _, _| {
            if matches!(
                key,
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab
            ) && let Some(viewer) = weak.upgrade()
                && viewer.is_open()
            {
                viewer.state.borrow_mut().tabbed = true;
                viewer.show_header();
            }
            glib::Propagation::Proceed
        });
        self.widget.add_controller(tab);

        // Pressing and holding a Motion Photo plays its clip until
        // released; not while drawing a face's box.
        let hold = gtk::GestureLongPress::new();
        let weak = Rc::downgrade(self);
        hold.connect_pressed(move |_, _, _| {
            if let Some(viewer) = weak.upgrade()
                && !viewer.faces_button.is_active()
            {
                viewer.motion.hold();
            }
        });
        let weak = Rc::downgrade(self);
        hold.connect_end(move |_, _| {
            if let Some(viewer) = weak.upgrade() {
                viewer.motion.release();
            }
        });
        self.picture.add_controller(hold);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(viewer) = weak.upgrade() {
                viewer.pointer_moved(x, y);
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(viewer) = weak.upgrade() {
                viewer.set_filmstrip(false);
            }
        });
        self.widget.add_controller(motion);
    }

    /// Opens `items` at `index`, as `opening` says; from the timeline
    /// `origin`, if any, which it grows from and closes back to. A
    /// slideshow fades in and out in place, as the window goes full screen.
    pub fn open(
        self: &Rc<Self>,
        items: Vec<TimelineItem>,
        index: usize,
        origin: Option<&TimelineView>,
        opening: Opening,
    ) {
        let Some(item) = items.get(index).cloned() else {
            return;
        };
        let started = Instant::now();
        glister_profiler::profile!("viewer: open requested");
        let from = origin.and_then(|view| {
            let (rect, texture) = view.picture_of(item.id)?;
            let origin =
                view.compute_point(&self.picture, &graphene::Point::new(rect.x(), rect.y()))?;
            Some((
                graphene::Rect::new(origin.x(), origin.y(), rect.width(), rect.height()),
                texture,
            ))
        });
        let (from, texture) = from.map_or((None, None), |(rect, texture)| (Some(rect), texture));
        let from = from.filter(|_| opening != Opening::Slideshow);
        {
            let mut state = self.state.borrow_mut();
            state.open = true;
            state.items = items;
            state.index = index;
            state.direction = 1;
            state.origin = origin.map(ObjectExt::downgrade);
            state.faces_only = opening == Opening::Faces;
        }
        if let Some(texture) = texture {
            let edge = texture.width().max(texture.height()) as u32;
            self.thumbnails.borrow_mut().insert(item.id, edge, texture);
        }
        self.widget.set_can_target(true);
        self.widget.set_visible(true);
        self.picture.grab_focus();
        if opening == Opening::Slideshow {
            self.begin_slideshow(true);
        }
        self.show_header();
        self.show_current(started, "viewer: opened, full resolution", true);
        self.picture.open_from(from);
        frame_profile::next_paint(
            &self.widget,
            started,
            "viewer: opened, first frame".to_owned(),
        );
        if opening == Opening::Faces {
            self.faces_button.set_active(true);
        }
    }

    /// Whether the header offers the slideshow, and F5 starts one: not
    /// in the Trash, whose items never play.
    pub fn allow_slideshow(&self, allowed: bool) {
        self.slideshow_button.set_visible(allowed);
    }

    /// Plays the items from the one shown, while the viewer is open and
    /// the slideshow allowed. Whether it started.
    pub fn start_slideshow(self: &Rc<Self>) -> bool {
        let playing = self.state.borrow().slideshow.is_some();
        if !self.is_open() || playing || !self.slideshow_button.is_visible() {
            return false;
        }
        self.begin_slideshow(false);
        self.show_header();
        // The neighbours loop now.
        self.keep_near();
        self.prefetch();
        self.schedule_advance();
        true
    }

    /// The window goes full screen and the screen stays awake; the
    /// header, the filmstrip, the inspector and the faces mode make way.
    /// `alone`: ending it closes the viewer.
    fn begin_slideshow(self: &Rc<Self>, alone: bool) {
        let window = self.widget.root().and_downcast::<gtk::Window>();
        let slideshow = Slideshow::start(window.as_ref(), alone);
        let count = {
            let mut state = self.state.borrow_mut();
            state.slideshow = Some(slideshow);
            state.direction = 1;
            state.items.len()
        };
        self.cancel_mode();
        self.edit_card.close();
        self.faces_button.set_active(false);
        self.info_button.set_active(false);
        self.set_filmstrip(false);
        self.video.stop();
        self.motion.hide();
        self.controls.set_paused(false);
        // Space and the arrows go to the picture, even when the header's
        // button, now hidden, had the focus.
        self.picture.grab_focus();
        glister_profiler::profile!("slideshow: started on {count} items");
    }

    /// Ends the slideshow, if one plays: the window leaves full screen,
    /// and the screen may blank again. Whether one played.
    fn end_slideshow(&self) -> bool {
        let Some(slideshow) = self.state.borrow_mut().slideshow.take() else {
            return false;
        };
        // Dropped out of the state's borrow: leaving full screen may
        // reach back into the viewer.
        drop(slideshow);
        self.controls.widget.set_visible(false);
        true
    }

    /// Pauses the slideshow, or plays it again for a whole interval.
    fn toggle_pause(self: &Rc<Self>) {
        let paused = {
            let mut state = self.state.borrow_mut();
            let Some(slideshow) = state.slideshow.as_mut() else {
                return;
            };
            slideshow.paused = !slideshow.paused;
            slideshow.paused
        };
        self.controls.set_paused(paused);
        self.show_header();
        self.schedule_advance();
    }

    /// Moves on after an interval, unless paused or with a single item;
    /// replaces any wait under way.
    fn schedule_advance(self: &Rc<Self>) {
        let mut state = self.state.borrow_mut();
        let several = state.items.len() > 1;
        let Some(slideshow) = state.slideshow.as_mut() else {
            return;
        };
        slideshow.due = false;
        if let Some(timer) = slideshow.timer.take() {
            timer.remove();
        }
        if slideshow.paused || !several {
            return;
        }
        let weak = Rc::downgrade(self);
        slideshow.timer = Some(glib::timeout_add_local_once(
            slideshow::INTERVAL,
            move || {
                if let Some(viewer) = weak.upgrade() {
                    viewer.advance();
                }
            },
        ));
    }

    /// The interval is over: moves to the next item now if its picture is
    /// decoded, else once it is.
    fn advance(self: &Rc<Self>) {
        let waiting = {
            let mut state = self.state.borrow_mut();
            let Some(slideshow) = state.slideshow.as_mut() else {
                return;
            };
            // It fired: nothing to remove any more.
            slideshow.timer = None;
            let next = state.neighbour(1).and_then(|index| state.items.get(index));
            let waiting = next
                .filter(|item| !state.pictures.contains_key(&item.id))
                .map(|item| item.id);
            if let Some(slideshow) = state.slideshow.as_mut() {
                slideshow.due = waiting.is_some();
            }
            waiting
        };
        match waiting {
            Some(id) => self.decode(id),
            None => self.step(1),
        }
    }

    /// Goes back one level: out of the slideshow or the faces mode, unless
    /// the viewer was opened in it, else closed. Whether the viewer was
    /// open.
    pub fn back(self: &Rc<Self>) -> bool {
        let (open, faces_only, slideshow_alone) = {
            let state = self.state.borrow();
            let alone = state.slideshow.as_ref().map(|slideshow| slideshow.alone);
            (state.open, state.faces_only, alone)
        };
        if !open {
            return false;
        }
        if self.mode_item().is_some() {
            self.cancel_mode();
        } else if self.video.trimming() {
            self.video.end_trim();
        } else if self.edit_card.item().is_some() {
            self.edit_card.close();
        } else if slideshow_alone == Some(false) {
            self.end_slideshow();
            self.show_header();
            if let Some(item) = self.current() {
                self.show_kind(&item);
            }
        } else if self.faces_button.is_active() && !faces_only {
            self.faces_button.set_active(false);
        } else {
            self.close();
        }
        true
    }

    /// Closes the viewer, shrinking the picture back to its tile.
    pub fn close(self: &Rc<Self>) {
        let started = Instant::now();
        let (id, origin) = {
            let mut state = self.state.borrow_mut();
            if !state.open {
                return;
            }
            state.open = false;
            let id = state.items.get(state.index).map(|item| item.id);
            (id, state.origin.take().and_then(|origin| origin.upgrade()))
        };
        // Stores what it has not yet; the viewer, closing, decodes nothing.
        self.cancel_mode();
        self.edit_card.close();
        // Out of full screen, the tile's place is not known yet: the
        // picture fades out in place.
        let in_place = self.end_slideshow();
        self.faces_button.set_active(false);
        self.missing.show(None);
        self.end_hide_timer();
        self.header.set_visible(false);
        self.set_filmstrip(false);
        self.info_button.set_active(false);
        self.video.stop();
        self.motion.hide();
        self.widget.set_cursor(None);
        // Events go to the window's content again at once.
        self.widget.set_can_target(false);
        let to = origin.zip(id).and_then(|(view, id)| {
            view.reveal(id);
            if in_place {
                return None;
            }
            let (rect, _) = view.picture_of(id)?;
            let origin =
                view.compute_point(&self.picture, &graphene::Point::new(rect.x(), rect.y()))?;
            Some(graphene::Rect::new(
                origin.x(),
                origin.y(),
                rect.width(),
                rect.height(),
            ))
        });
        if let Some(closing) = self.closing.borrow().as_ref() {
            closing();
        }
        let weak = Rc::downgrade(self);
        self.picture.close_to(to, move || {
            if let Some(viewer) = weak.upgrade()
                && !viewer.is_open()
            {
                viewer.widget.set_visible(false);
                viewer.forget();
            }
        });
        frame_profile::next_paint(
            &self.widget,
            started,
            "viewer: closed, first frame".to_owned(),
        );
    }

    /// Drops what the viewer held for the items it showed.
    fn forget(&self) {
        let mut state = self.state.borrow_mut();
        state.items = Vec::new();
        state.pictures.clear();
        state.missing.clear();
        for (_, task) in state.decoding.drain() {
            task.abort();
        }
        for (_, task) in state.thumbnail_requests.drain() {
            task.abort();
        }
        if let Some(task) = state.details.take() {
            task.abort();
        }
        state.pending = None;
        drop(state);
        self.picture.show(1.0, None, None);
    }

    /// People was turned on or off.
    pub fn set_people_enabled(self: &Rc<Self>, on: bool) {
        self.people_on.set(on);
        if !on {
            self.faces_button.set_active(false);
        }
        if self.is_open() {
            self.update_faces_button();
        }
    }

    /// The item shown.
    pub fn current(&self) -> Option<TimelineItem> {
        let state = self.state.borrow();
        state.items.get(state.index).cloned()
    }

    /// The items of `changed` now have these times: the viewer shows them,
    /// keeping the order it opened with.
    pub fn dates_changed(self: &Rc<Self>, changed: &[(ItemId, LocalDateTime)]) {
        let times: HashMap<ItemId, LocalDateTime> = changed.iter().copied().collect();
        let mut state = self.state.borrow_mut();
        for item in &mut state.items {
            if let Some(time) = times.get(&item.id) {
                item.captured_at = *time;
            }
        }
        let shown = state.items.get(state.index).cloned();
        drop(state);
        if let Some(item) = shown.filter(|item| times.contains_key(&item.id)) {
            self.show_title(&item);
            self.show_details();
        }
    }

    /// The places of `changed` changed: the inspector shows the new one of
    /// the item shown.
    pub fn places_changed(self: &Rc<Self>, changed: &[ItemId]) {
        let shown = {
            let state = self.state.borrow();
            state.items.get(state.index).map(|item| item.id)
        };
        if shown.is_some_and(|shown| changed.contains(&shown)) {
            self.show_details();
        }
    }

    /// The header's title: when `item` was captured.
    fn show_title(&self, item: &TimelineItem) {
        let captured = item.captured_at.civil();
        self.title.set_label(&format!(
            "{} · {}",
            format::short_date(captured),
            format::time_of_day(captured)
        ));
    }

    /// Moves `delta` items on, if there are any; round, in a slideshow.
    fn step(self: &Rc<Self>, delta: isize) {
        let target = {
            let mut state = self.state.borrow_mut();
            state.direction = delta.signum();
            state.neighbour(delta)
        };
        if let Some(target) = target {
            self.go_to(target);
        }
    }

    fn go_to(self: &Rc<Self>, index: usize) {
        let started = Instant::now();
        {
            let mut state = self.state.borrow_mut();
            if !state.open || index >= state.items.len() || index == state.index {
                return;
            }
            // A mode stays on its photo.
            if self.mode_item().is_some() {
                return;
            }
            if state.direction == 0 {
                state.direction = 1;
            }
            state.index = index;
        }
        let what = if self.state.borrow().slideshow.is_some() {
            "slideshow: moved, full resolution"
        } else {
            "viewer: moved, full resolution"
        };
        self.show_current(started, what, false);
    }

    /// Shows the item at the current index: its full picture if decoded,
    /// else its thumbnail while it is; `opening`, the viewer is opening on
    /// it. A slideshow cross-fades into it, then waits an interval.
    fn show_current(self: &Rc<Self>, started: Instant, what: &'static str, opening: bool) {
        let Some(item) = self.current() else {
            return;
        };
        self.show_title(&item);
        self.show_favourite(item.favourite);
        self.update_faces_button();
        self.show_missing(item.id);
        // The Edit card follows to the next photo, if it may be edited.
        if self.edit_card.item().is_some_and(|id| id != item.id) && !self.edit_shown() {
            self.edit_card.close();
        }

        let playing = self.state.borrow().slideshow.is_some();
        let show = |aspect: f32, texture: Option<gdk::Texture>, screen: Option<gdk::Texture>| {
            if playing && !opening {
                self.picture.cross_fade_to(aspect, texture, screen);
            } else {
                self.picture.show(aspect, texture, screen);
            }
        };
        let full = self.state.borrow().pictures.get(&item.id).cloned();
        let thumbnail = self.best_thumbnail(item.id);
        if thumbnail.is_none() {
            self.request_thumbnail(item.id, PREVIEW_EDGE);
        }
        match full {
            Some(decoded) => {
                show(item.aspect_ratio, Some(decoded.full), decoded.screen);
                self.state.borrow_mut().pending = None;
                frame_profile::next_paint(&self.picture, started, format!("{what}, prefetched,"));
            }
            None => {
                show(item.aspect_ratio, thumbnail.clone(), None);
                self.state.borrow_mut().pending = Some(Pending { started, what });
                self.decode(item.id);
            }
        }
        // Once the picture is shown: a video's frames replace it.
        self.show_kind(&item);
        if let Some(thumbnail) = thumbnail {
            if opening {
                // After the first frame, while the backdrop fades in: the
                // first blur of a session sets up the GPU pipeline, tens
                // of milliseconds.
                let weak = Rc::downgrade(self);
                glib::idle_add_local_once(move || {
                    if let Some(viewer) = weak.upgrade()
                        && viewer
                            .current()
                            .is_some_and(|current| current.id == item.id)
                        && !viewer.picture.has_fill()
                    {
                        viewer.picture.fill_from(&thumbnail);
                    }
                });
            } else {
                self.picture.fill_from(&thumbnail);
            }
        }
        if self.faces_button.is_active()
            && let Some(faces) = &self.faces
        {
            faces.show(item.id);
        }
        self.keep_near();
        if self.state.borrow().pictures.contains_key(&item.id) {
            self.prefetch();
        }
        self.show_details();
        self.bind_filmstrip();
        self.schedule_advance();
    }

    /// Plays `item` if it is a video, or offers its clip if it is a
    /// Motion Photo, outside a slideshow, which shows its poster frame as
    /// a picture, and if its original is not missing; else stops the
    /// video or the clip playing.
    fn show_kind(&self, item: &TimelineItem) {
        let playable = {
            let state = self.state.borrow();
            state.slideshow.is_none() && !state.missing.contains_key(&item.id)
        };
        match item.kind {
            MediaKind::Video { duration } if playable => {
                self.motion.hide();
                self.video
                    .open(item.id, self.source.video(item.id), duration);
            }
            MediaKind::Photo if playable => {
                self.video.stop();
                self.motion.show(item.id);
            }
            _ => {
                self.video.stop();
                self.motion.hide();
            }
        }
    }

    /// How much of the world the inspector's map of a picture's place
    /// shows.
    pub fn set_place_map(&self, shown: PlaceMap) {
        self.facts.set_place_map(shown);
    }

    /// Whether pictures are surrounded by their blurred fill, or by the
    /// plain backdrop.
    pub fn set_blurred(&self, blurred: bool) {
        self.picture.set_blurred(blurred);
        if blurred
            && self.is_open()
            && let Some(thumbnail) = self.current().and_then(|item| self.best_thumbnail(item.id))
        {
            self.picture.fill_from(&thumbnail);
        }
    }

    /// The largest thumbnail of `id` at hand, if any: one asked for, or
    /// the one its tile showed as the viewer opened, whose size is the
    /// picture's own, not always a step of the sizes asked for.
    fn best_thumbnail(&self, id: ItemId) -> Option<gdk::Texture> {
        self.thumbnails.borrow_mut().largest(id)
    }

    /// Decodes the full picture of `id`, and copies it to the screen's
    /// size if larger, unless it is decoded or under way.
    fn decode(self: &Rc<Self>, id: ItemId) {
        let mut state = self.state.borrow_mut();
        if state.pictures.contains_key(&id) || state.decoding.contains_key(&id) {
            return;
        }
        let picture = self.source.picture(id);
        let bounds = self.picture.screen_size();
        let weak = Rc::downgrade(self);
        let task = glib::spawn_future_local(async move {
            let Some(full) = picture.await else {
                if let Some(viewer) = weak.upgrade() {
                    viewer.decoded(id, None);
                }
                return;
            };
            // The neighbours start decoding, in glycin's sandbox, while
            // this picture's copy is made here: started with its decode,
            // they can delay it.
            if let Some(viewer) = weak.upgrade()
                && viewer.current().is_some_and(|current| current.id == id)
            {
                viewer.prefetch();
            }
            let screen = match bounds {
                Some(bounds) => {
                    // Holds the picture weakly: a job still queued once
                    // the viewer moved on keeps no pixels and skips.
                    let job = screen_copy_job(&full, bounds);
                    gio::spawn_blocking(move || {
                        let started = Instant::now();
                        let copy = job();
                        if let Some(copy) = &copy {
                            glister_profiler::profile!(
                                "viewer: {}x{} screen copy made in {:.1}ms",
                                copy.width(),
                                copy.height(),
                                started.elapsed().as_secs_f64() * 1000.0
                            );
                        }
                        copy
                    })
                    .await
                    .ok()
                    .flatten()
                }
                None => None,
            };
            if let Some(viewer) = weak.upgrade() {
                viewer.decoded(id, Some(Decoded { full, screen }));
            }
        });
        state.decoding.insert(id, task);
    }

    fn decoded(self: &Rc<Self>, id: ItemId, decoded: Option<Decoded>) {
        let (current, due) = {
            let mut state = self.state.borrow_mut();
            state.decoding.remove(&id);
            if let Some(decoded) = &decoded {
                state.pictures.insert(id, decoded.clone());
            }
            let next = state.neighbour(1).and_then(|index| state.items.get(index));
            let due = state
                .slideshow
                .as_ref()
                .is_some_and(|slideshow| slideshow.due)
                && next.is_some_and(|item| item.id == id);
            (
                state.items.get(state.index).map(|item| item.id) == Some(id),
                due,
            )
        };
        // The slideshow waited for it; one that failed shows its thumbnail.
        if due {
            self.step(1);
            return;
        }
        if !current {
            return;
        }
        if let Some(decoded) = decoded
            && !self.previews(id)
        {
            self.picture.sharpen(decoded.full, decoded.screen);
            if let Some(pending) = self.state.borrow_mut().pending.take() {
                frame_profile::next_paint(&self.picture, pending.started, pending.what.to_owned());
            }
        }
        self.prefetch();
    }

    /// Decodes the neighbours, the next one in the way of travel first.
    fn prefetch(self: &Rc<Self>) {
        let neighbours: Vec<TimelineItem> = {
            let state = self.state.borrow();
            [state.direction, -state.direction]
                .into_iter()
                .filter_map(|delta| state.items.get(state.neighbour(delta)?))
                .cloned()
                .collect()
        };
        for item in neighbours {
            if self.best_thumbnail(item.id).is_none() {
                self.request_thumbnail(item.id, PREVIEW_EDGE);
            }
            self.decode(item.id);
        }
    }

    /// Lets go of the pictures and decodes of items other than the one
    /// shown and its neighbours.
    fn keep_near(&self) {
        let mut state = self.state.borrow_mut();
        let near: Vec<ItemId> = [Some(state.index), state.neighbour(-1), state.neighbour(1)]
            .into_iter()
            .filter_map(|index| state.items.get(index?).map(|item| item.id))
            .collect();
        state.pictures.retain(|id, _| near.contains(id));
        state.decoding.retain(|id, task| {
            let keep = near.contains(id);
            if !keep {
                task.abort();
            }
            keep
        });
    }

    /// Asks for the thumbnail of `id` at `edge`, unless already asked.
    fn request_thumbnail(self: &Rc<Self>, id: ItemId, edge: u32) {
        let mut state = self.state.borrow_mut();
        if state.thumbnail_requests.contains_key(&(id, edge)) {
            return;
        }
        let thumbnail = self.source.thumbnail(id, edge);
        let weak = Rc::downgrade(self);
        let task = glib::spawn_future_local(async move {
            let thumbnail = thumbnail.await;
            if let Some(viewer) = weak.upgrade() {
                match thumbnail {
                    Ok(texture) => viewer.thumbnail_arrived(id, edge, Some(texture)),
                    Err(NoThumbnail::Missing(path)) => viewer.original_missing(id, edge, path),
                    Err(NoThumbnail::Unavailable) => viewer.thumbnail_arrived(id, edge, None),
                }
            }
        });
        state.thumbnail_requests.insert((id, edge), task);
    }

    /// The original of `id` is missing, expected at `path`: said in place
    /// of its picture and on its filmstrip slot. A slideshow moves past
    /// it, and decodes the neighbour after it instead.
    fn original_missing(self: &Rc<Self>, id: ItemId, edge: u32, path: PathBuf) {
        self.thumbnail_arrived(id, edge, None);
        for slot in &self.filmstrip.borrow().slots {
            if slot.id() == Some(id) {
                slot.set_missing(true);
            }
        }
        let (current, playing, due) = {
            let mut state = self.state.borrow_mut();
            state.missing.insert(id, path);
            let slideshow = state.slideshow.as_ref();
            (
                state.items.get(state.index).map(|item| item.id) == Some(id),
                slideshow.is_some(),
                slideshow.is_some_and(|slideshow| slideshow.due),
            )
        };
        if current {
            // Its controls would lie over the message, and fail.
            self.video.stop();
            self.motion.hide();
            self.show_missing(id);
        }
        if !playing {
            return;
        }
        if current {
            self.step(1);
        } else if due {
            self.advance();
        } else {
            self.keep_near();
            self.prefetch();
        }
    }

    /// Says where the original of `id` was expected, if it is missing;
    /// else hides the message. Only an item whose original is there is
    /// offered to share.
    fn show_missing(&self, id: ItemId) {
        let state = self.state.borrow();
        let missing = state.missing.get(&id);
        self.missing.show(missing.map(PathBuf::as_path));
        let item = state.items.get(state.index).filter(|item| item.id == id);
        self.share
            .update(item, self.shareable.get() && missing.is_none());
        // Photos and videos turn and edit (a video trims); a photo alone
        // crops.
        let turnable = self.rotatable.get() && missing.is_none() && item.is_some();
        let croppable = turnable && item.is_some_and(|item| item.kind == MediaKind::Photo);
        self.rotate.set_sensitive(turnable);
        self.rotate.crop.set_sensitive(croppable);
        self.edit_button.set_sensitive(turnable);
    }

    fn thumbnail_arrived(&self, id: ItemId, edge: u32, texture: Option<gdk::Texture>) {
        self.state
            .borrow_mut()
            .thumbnail_requests
            .remove(&(id, edge));
        let Some(texture) = texture else {
            return;
        };
        self.thumbnails
            .borrow_mut()
            .insert(id, edge, texture.clone());
        let (current, decoded, turned) = {
            let mut state = self.state.borrow_mut();
            let current = state.items.get(state.index).map(|item| item.id) == Some(id);
            let turned = current && edge == PREVIEW_EDGE && state.turned == Some(id);
            if turned {
                state.turned = None;
            }
            (current, state.pictures.contains_key(&id), turned)
        };
        // The picture of an item just rotated shows it as it was.
        let larger = turned
            || self
                .picture
                .texture()
                .is_none_or(|shown| shown.width() < texture.width());
        if current && !decoded && larger && !self.previews(id) {
            self.picture.sharpen(texture.clone(), None);
        }
        if current && (turned || !self.picture.has_fill()) {
            self.picture.fill_from(&texture);
        }
        for slot in &self.filmstrip.borrow().slots {
            if slot.id() == Some(id) && slot.edge() == edge {
                slot.show_thumbnail(Some(texture.clone()));
            }
        }
    }

    /// Turns the faces mode on or off.
    fn set_faces(self: &Rc<Self>, on: bool) {
        if on {
            self.cancel_mode();
            self.edit_card.close();
        }
        self.motion.set_enabled(!on);
        let Some(faces) = &self.faces else {
            return;
        };
        let current = self.current().filter(|_| self.is_open());
        match current {
            Some(item) if on => {
                self.set_filmstrip(false);
                faces.show(item.id);
                self.hint.set_visible(true);
                // Notes go above the hint.
                let (_, natural) = self.hint.preferred_size();
                self.notifications
                    .widget
                    .set_margin_bottom(self.hint.margin_bottom() + natural.height() + 12);
            }
            _ => {
                faces.hide();
                self.hint.set_visible(false);
                self.notifications.widget.set_margin_bottom(24);
                self.state.borrow_mut().faces_only = false;
            }
        }
    }

    fn update_faces_button(&self) {
        let photo = self
            .current()
            .is_some_and(|item| item.kind == MediaKind::Photo);
        let offered = self.faces.is_some() && photo;
        let available = offered && self.people_on.get();
        if !available {
            self.faces_button.set_active(false);
        }
        self.faces_button.set_visible(available);
        self.faces_off.set_visible(offered && !available);
    }

    /// Reads the inspector's facts about the item, while it is shown.
    fn show_details(self: &Rc<Self>) {
        if let Some(task) = self.state.borrow_mut().details.take() {
            task.abort();
        }
        // Nothing of the previous item while this one's facts are read.
        self.facts.widget.set_visible(false);
        let Some(item) = self.current().filter(|_| self.inspector.is_visible()) else {
            return;
        };
        let details = self.source.details(item.id);
        let weak = Rc::downgrade(self);
        let task = glib::spawn_future_local(async move {
            let details = details.await;
            if let (Some(viewer), Some(details)) = (weak.upgrade(), details) {
                viewer.state.borrow_mut().details = None;
                if viewer
                    .current()
                    .is_some_and(|current| current.id == item.id)
                {
                    viewer.facts.show(&item, &details);
                    viewer.facts.widget.set_visible(true);
                }
            }
        });
        self.state.borrow_mut().details = Some(task);
    }

    /// The pointer moved to (`x`, `y`): the header comes back, and the
    /// filmstrip near the bottom edge.
    fn pointer_moved(self: &Rc<Self>, x: f64, y: f64) {
        if !self.is_open() {
            return;
        }
        // GTK repeats the pointer's position when what is under it
        // changes, as when the header hides: that is no movement.
        let moved = self.state.borrow_mut().pointer.replace((x, y)) != Some((x, y));
        if moved {
            self.state.borrow_mut().tabbed = false;
            self.show_header();
        }
        let near_bottom = y > f64::from(self.widget.height()) - FILMSTRIP_ZONE;
        let playing = self.state.borrow().slideshow.is_some();
        let editing =
            self.edit_card.item().is_some() || self.mode_item().is_some() || self.video.trimming();
        self.set_filmstrip(near_bottom && !self.faces_button.is_active() && !playing && !editing);
    }

    /// Shows the header and a video's controls, or a slideshow's
    /// controls, and the pointer, then hides them after a second without
    /// movement, unless the pointer rests on them or the header has the
    /// keyboard's focus.
    fn show_header(self: &Rc<Self>) {
        let playing = self.state.borrow().slideshow.is_some();
        let in_mode = self.mode_item().is_some();
        self.header.set_visible(!playing);
        self.video.reveal(!playing);
        self.motion.reveal(!playing && !in_mode);
        self.controls.widget.set_visible(playing);
        self.widget.set_cursor(None);
        self.end_hide_timer();
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(HEADER_IDLE, move || {
            let Some(viewer) = weak.upgrade() else {
                return;
            };
            viewer.state.borrow_mut().hide_header = None;
            if !viewer.is_open() || viewer.state.borrow().header_held {
                return;
            }
            let pointer = viewer.state.borrow().pointer;
            let over = |pane: &gtk::Widget| {
                pane.is_visible()
                    && pointer
                        .zip(pane.compute_bounds(&viewer.widget))
                        .is_some_and(|((x, y), bounds)| {
                            bounds.contains_point(&graphene::Point::new(x as f32, y as f32))
                        })
            };
            // A mode keeps its header, and the pointer; a trim, its
            // controls.
            let resting = if viewer.mode_item().is_some() || viewer.video.trimming() {
                true
            } else if viewer.controls.widget.is_visible() {
                over(viewer.controls.widget.upcast_ref())
            } else {
                pointer.is_some_and(|(_, y)| y < f64::from(HEADER_HEIGHT))
                    || over(viewer.video.widget.upcast_ref())
                    || over(viewer.motion.widget.upcast_ref())
            };
            // The keyboard's focus only: a click on a header button also
            // focuses it, and must not keep the header.
            let focused = viewer.state.borrow().tabbed
                && viewer
                    .widget
                    .root()
                    .and_then(|root| root.focus())
                    .is_some_and(|focus| focus.is_ancestor(&viewer.header));
            if resting || focused {
                viewer.show_header();
                return;
            }
            viewer.header.set_visible(false);
            viewer.video.reveal(false);
            viewer.motion.reveal(false);
            viewer.controls.widget.set_visible(false);
            viewer.widget.set_cursor_from_name(Some("none"));
        });
        self.state.borrow_mut().hide_header = Some(timer);
    }

    fn end_hide_timer(&self) {
        if let Some(timer) = self.state.borrow_mut().hide_header.take() {
            timer.remove();
        }
    }

    fn set_filmstrip(self: &Rc<Self>, shown: bool) {
        let widget = self.filmstrip.borrow().widget.clone();
        if widget.is_visible() == shown {
            return;
        }
        widget.set_visible(shown);
        if shown {
            self.bind_filmstrip();
        }
    }

    /// Fills the filmstrip with the items around the one shown.
    fn bind_filmstrip(self: &Rc<Self>) {
        let mut filmstrip = self.filmstrip.borrow_mut();
        if !filmstrip.widget.is_visible() {
            return;
        }
        let room = (self.widget.width() - 2 * 40).max(SLOT_WIDTH) / (SLOT_WIDTH + SLOT_GAP);
        // An odd number, the item in the middle.
        let count = ((room as usize).saturating_sub(1) | 1).clamp(1, MAX_SLOTS);
        filmstrip.count = count;
        while filmstrip.slots.len() < count {
            let slot = Tile::default();
            slot.set_size_request(SLOT_WIDTH, SLOT_HEIGHT);
            let click = gtk::GestureClick::new();
            let weak = Rc::downgrade(self);
            let offset = filmstrip.slots.len();
            click.connect_released(move |_, _, _, _| {
                if let Some(viewer) = weak.upgrade() {
                    viewer.slot_clicked(offset);
                }
            });
            slot.add_controller(click);
            filmstrip.widget.append(&slot);
            filmstrip.slots.push(slot);
        }
        let (items, index) = {
            let state = self.state.borrow();
            let half = count / 2;
            let items: Vec<Option<TimelineItem>> = (0..count)
                .map(|slot| {
                    (state.index + slot)
                        .checked_sub(half)
                        .and_then(|index| state.items.get(index).cloned())
                })
                .collect();
            (items, half)
        };
        let edge = thumbnails::edge_for(SLOT_WIDTH as f32 * self.widget.scale_factor() as f32);
        let mut wanted = Vec::new();
        for (slot, (position, item)) in filmstrip.slots.iter().zip(items.iter().enumerate()) {
            slot.set_visible(position < count && item.is_some());
            let Some(item) = item else {
                continue;
            };
            if position == index {
                slot.add_css_class("current");
            } else {
                slot.remove_css_class("current");
            }
            if slot.id() == Some(item.id) && slot.edge() == edge {
                slot.set_favourite(item.favourite);
                continue;
            }
            slot.bind(item, TileStyle::Square);
            slot.want(edge);
            match self.thumbnails.borrow_mut().get(item.id, edge) {
                Some(texture) => slot.show_thumbnail(Some(texture)),
                None => wanted.push(item.id),
            }
        }
        for slot in filmstrip.slots.iter().skip(count) {
            slot.set_visible(false);
        }
        drop(filmstrip);
        for id in wanted {
            self.request_thumbnail(id, edge);
        }
    }

    /// The filmstrip's slot `offset` was clicked: goes to its item.
    fn slot_clicked(self: &Rc<Self>, offset: usize) {
        let half = self.filmstrip.borrow().count / 2;
        let index = self.state.borrow().index;
        if let Some(target) = (index + offset).checked_sub(half) {
            self.state.borrow_mut().direction = if offset > half { 1 } else { -1 };
            self.go_to(target);
        }
    }
}
